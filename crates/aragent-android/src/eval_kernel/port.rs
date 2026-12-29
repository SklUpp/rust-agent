//! Android [`EvalKernelPort`] implementation over the extracted kernel.
//!
//! Session mode is the default (Q4): one kernel per
//! `(interpreter, session, cwd)` is retained in a
//! [`SessionRegistry`] until the session is deleted
//! ([`EvalKernelPort::dispose_session`]) or the cell asks for
//! `reset`. `ARAGENT_EVAL_SESSION=0/false/no/off` selects per-call
//! mode (fresh kernel per cell, always shut down, no state persists).
//!
//! The interpreter is resolved from the app-private bundled Python
//! (`PYTHONHOME` / `libaragent_py.so`, never probed through the shared
//! shell adapter). A missing interpreter surfaces as
//! `ErrorCode::NotFound`, which the engine's eval tool treats as
//! "fall back to the legacy shell path" unless guest isolation forbids it.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{
		Arc, LazyLock, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};

use aragent_engine::{
	ApiError, ErrorCode, EvalKernelOutcome, EvalKernelPort, EvalKernelRequest, Result, is_cancelled,
	wait_cancelled,
};
use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{
	env::{InterpreterRuntime, kernel_env},
	kernel::{Kernel, KernelSpawn},
	output::{dimension_note, format_display_outputs_for_text},
	session::{KernelKey, SessionRegistry, normalize_cwd},
	types::{EvalDisplayOutput, EvalError, EvalLanguage, KernelExecuteOptions, KernelStatus},
	util,
};
/// Parse an `ARAGENT_EVAL_SESSION` value: session mode is enabled by
/// default (Q4) — unset, empty, or any value other than an explicit
/// disable (`0`/`false`/`no`/`off`, any case, trimmed) enables it.
#[must_use]
pub fn parse_eval_session_env(value: Option<&str>) -> bool {
	!matches!(
		value
			.map(|value| value.trim().to_ascii_lowercase())
			.as_deref(),
		Some("0" | "false" | "no" | "off")
	)
}

/// Whether session mode is enabled, parsed once from
/// `ARAGENT_EVAL_SESSION` for the life of the process.
#[must_use]
pub fn eval_session_enabled() -> bool {
	static ENABLED: LazyLock<bool> = LazyLock::new(|| {
		parse_eval_session_env(std::env::var("ARAGENT_EVAL_SESSION").ok().as_deref())
	});
	*ENABLED
}

/// Bounded tail collector for streamed cell output: keeps the most
/// recent `cap` bytes and remembers that anything was dropped.
/// Display outputs are collected separately and formatted once at
/// settle time (upstream numbering: JSON displays count from 1 in
/// arrival order, images get their own 1-based index).
struct CellCollector {
	cap:   usize,
	inner: Mutex<Collected>,
}

/// Displays are bounded independently of the text cap.
const MAX_DISPLAY_OUTPUTS: usize = 32;
const MAX_DISPLAY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Collected {
	text:             String,
	truncated:        bool,
	displays:         Vec<EvalDisplayOutput>,
	displays_bytes:   usize,
	/// Non-Status outputs admitted under the count cap.
	budgeted_outputs: usize,
}

/// Retained-size cost for the display budget; Status always admitted.
fn display_cost(output: &EvalDisplayOutput) -> usize {
	match output {
		EvalDisplayOutput::Image { data, .. } => data.len(),
		EvalDisplayOutput::Json(value) => {
			serde_json::to_string(value).map_or(usize::MAX, |s| s.len())
		},
		EvalDisplayOutput::Markdown { text } => text.as_deref().map_or(0, str::len),
		EvalDisplayOutput::Status(_) => 0,
	}
}

impl CellCollector {
	fn new(cap: usize) -> Self {
		Self { cap: cap.max(1), inner: Mutex::new(Collected::default()) }
	}

	fn push(&self, chunk: &str) {
		if chunk.is_empty() {
			return;
		}
		let mut guard = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		guard.text.push_str(chunk);
		self.trim(&mut guard);
	}

	fn push_display(&self, output: EvalDisplayOutput) {
		let mut guard = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		// Bound count/bytes; rejections mark truncated.
		if matches!(output, EvalDisplayOutput::Status(_)) {
			guard.displays.push(output);
			return;
		}
		let cost = display_cost(&output);
		if guard.budgeted_outputs >= MAX_DISPLAY_OUTPUTS
			|| guard.displays_bytes.saturating_add(cost) > MAX_DISPLAY_BYTES
		{
			guard.truncated = true;
			return;
		}
		guard.budgeted_outputs += 1;
		guard.displays_bytes += cost;
		guard.displays.push(output);
	}

	fn trim(&self, guard: &mut Collected) {
		if guard.text.len() > self.cap {
			let start = guard.text.len() - self.cap;
			let mut cut = start;
			while cut < guard.text.len() && !guard.text.is_char_boundary(cut) {
				cut += 1;
			}
			guard.text.drain(..cut);
			guard.truncated = true;
		}
	}

	/// Streamed text plus formatted display outputs. With display
	/// parts present the upstream join shape applies (trimmed
	/// stdout, blank line, displays); with none, the raw streamed
	/// text is returned untouched so kernel output matches the
	/// legacy shell eval byte-for-byte (trailing newline included,
	/// see EvalTool's exit annotation expectations).
	fn text(&self) -> String {
		let guard = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		let display_text = format_display_outputs_for_text(&guard.displays);
		let mut image_notes: Vec<String> = Vec::new();
		let mut image_index = 0usize;
		for output in &guard.displays {
			if let EvalDisplayOutput::Image { data, mime_type } = output {
				image_index += 1;
				if let Some(note) = dimension_note(image_index, mime_type, data) {
					image_notes.push(note);
				}
			}
		}
		let image_text = image_notes.join("\n");
		let visible = match (display_text.is_empty(), image_text.is_empty()) {
			(false, false) => format!("{display_text}\n\n{image_text}"),
			(false, true) => display_text,
			(true, false) => image_text,
			(true, true) => String::new(),
		};
		if visible.is_empty() {
			return guard.text.clone();
		}
		let trimmed = guard.text.trim();
		match (trimmed.is_empty(), visible.is_empty()) {
			(false, false) => format!("{trimmed}\n\n{visible}"),
			(false, true) => trimmed.to_string(),
			(true, false) => visible,
			(true, true) => guard.text.clone(),
		}
	}

	fn truncated(&self) -> bool {
		self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.truncated
	}
}

fn map_eval_error(error: EvalError) -> ApiError {
	match error {
		EvalError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
			ApiError::new(ErrorCode::NotFound, "bundled python3 unavailable in this build")
		},
		EvalError::InvalidArguments(message) => {
			ApiError::new(ErrorCode::InvalidRequest, format!("invalid eval arguments: {message}"))
		},
		other => ApiError::internal(format!("eval kernel failed: {other}")),
	}
}

/// Live idle sweeper: cancelling `stop` ends the loop after the
/// current eviction pass; `task` is its join handle.
struct Sweeper {
	stop: CancellationToken,
	task: JoinHandle<()>,
}

/// [`EvalKernelPort`] backed by the extracted Python kernel.
pub struct AndroidEvalKernel {
	python:       Option<PathBuf>,
	workspace:    PathBuf,
	tmp_dir:      PathBuf,
	session_mode: bool,
	registry:     Arc<SessionRegistry>,
	sweeper:      Mutex<Option<Sweeper>>,
}

impl AndroidEvalKernel {
	/// Port with the env-selected mode (see [`eval_session_enabled`]).
	pub fn new(python: Option<PathBuf>, workspace: PathBuf) -> Self {
		Self::new_with_mode(python, workspace, eval_session_enabled())
	}

	pub fn new_with_mode(python: Option<PathBuf>, workspace: PathBuf, session_mode: bool) -> Self {
		let tmp_dir = workspace.join(crate::workspace::TEMP_DIR_NAME);
		Self {
			python,
			workspace,
			tmp_dir,
			session_mode,
			registry: Arc::new(SessionRegistry::new()),
			sweeper: Mutex::new(None),
		}
	}

	/// Start the idle sweeper once, from inside the runtime (first
	/// session-mode eval). Construction happens synchronously in
	/// Bridge::new before the runtime exists, so spawning there would
	/// panic; retained kernels also cannot exist before the first
	/// eval, so a lazy start loses nothing. After [`stop_sweeper`]
	/// (via `dispose_all`) the next eval starts a fresh sweeper.
	fn ensure_sweeper(&self) {
		if !self.session_mode {
			return;
		}
		let mut slot = self
			.sweeper
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		if slot.is_some() {
			return;
		}
		let stop = CancellationToken::new();
		let sweep_stop = stop.clone();
		let sweep_registry = Arc::clone(&self.registry);
		let task = tokio::spawn(async move {
			let mut tick = tokio::time::interval(Duration::from_secs(300));
			loop {
				tokio::select! {
					() = sweep_stop.cancelled() => break,
					_ = tick.tick() => {
						sweep_registry.evict_idle(Duration::from_secs(1800)).await;
					},
				}
			}
		});
		*slot = Some(Sweeper { stop, task });
	}

	/// Stop the idle sweeper, if running: cancel its loop and join it.
	/// Cancellation is cooperative — an eviction pass already running
	/// finishes its (internally bounded) kernel shutdowns first, so
	/// no teardown is abandoned mid-flight. The bounded join is a
	/// backstop: on timeout the task is aborted and joined again, so
	/// `dispose_all` cannot hang on the sweeper. Idempotent.
	async fn stop_sweeper(&self) {
		let sweeper = self
			.sweeper
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.take();
		let Some(Sweeper { stop, mut task }) = sweeper else {
			return;
		};
		stop.cancel();
		if tokio::time::timeout(Duration::from_secs(10), &mut task)
			.await
			.is_err()
		{
			task.abort();
			let _ = task.await;
		}
	}

	fn runtime(&self) -> Result<InterpreterRuntime> {
		let python = self.python.clone().ok_or_else(|| {
			ApiError::new(ErrorCode::NotFound, "bundled python3 unavailable in this build")
		})?;
		Ok(InterpreterRuntime::new(python, kernel_env(&self.workspace, &self.tmp_dir)))
	}
}

#[async_trait]
impl EvalKernelPort for AndroidEvalKernel {
	async fn eval_python(&self, request: EvalKernelRequest) -> Result<EvalKernelOutcome> {
		let started = Instant::now();
		let runtime = self.runtime()?;
		let cell_env = cell_payload_env(&runtime);
		let cwd = if request.cwd.as_os_str().is_empty() {
			self.workspace.clone()
		} else {
			request.cwd.clone()
		};
		let token = CancellationToken::new();
		let timed_out = Arc::new(AtomicBool::new(false));
		let mut watchers = Vec::new();
		{
			let token = token.clone();
			let mut cancel = request.cancel.clone();
			watchers.push(tokio::spawn(async move {
				wait_cancelled(&mut cancel).await;
				token.cancel();
			}));
		}
		if request.timeout_ms > 0 {
			let token = token.clone();
			let timed_out = Arc::clone(&timed_out);
			watchers.push(tokio::spawn(async move {
				tokio::time::sleep(Duration::from_millis(request.timeout_ms)).await;
				timed_out.store(true, Ordering::SeqCst);
				token.cancel();
			}));
		}
		// Remaining caller budget for kernel startup stages (Q4): cold
		// boot must not be cut by the default per-stage cap when the
		// caller already granted a bounded cell budget; the outer
		// watcher above stays authoritative.
		let startup_timeout = (request.timeout_ms > 0).then(|| {
			Duration::from_millis(request.timeout_ms)
				.saturating_sub(started.elapsed())
				.max(Duration::from_millis(1))
		});
		let outcome = if self.session_mode {
			self
				.eval_session(&request, runtime, &cell_env, &cwd, token, &timed_out, startup_timeout)
				.await
		} else {
			self
				.eval_per_call(&request, runtime, &cell_env, &cwd, token, &timed_out, startup_timeout)
				.await
		};
		for watcher in &watchers {
			watcher.abort();
		}
		let outcome = match outcome {
			Ok(outcome) => outcome,
			Err(error) => {
				// Cancel paths below startup normally settle as a cancelled
				// outcome carrying partial output; this fallback covers
				// errors with no collector reachable. Report the
				// cancellation itself, after timeout.
				if !timed_out.load(Ordering::SeqCst) && is_cancelled(&request.cancel) {
					return Err(ApiError::cancelled());
				}
				return Err(error);
			},
		};
		if outcome.cancelled {
			return Ok(outcome);
		}
		if !outcome.timed_out && is_cancelled(&request.cancel) {
			let mut outcome = outcome;
			outcome.cancelled = true;
			outcome.exit_code = None;
			return Ok(outcome);
		}
		Ok(outcome)
	}

	async fn dispose_session(&self, session_id: &str) {
		if self.session_mode {
			self.registry.dispose_owner(Some(session_id)).await;
		}
	}

	async fn dispose_all(&self) {
		// Stop the sweeper first so no idle eviction races the drain
		// below; both halves are idempotent, so repeat calls are no-ops
		// and a later eval can start a fresh sweeper.
		self.stop_sweeper().await;
		if self.session_mode {
			self.registry.dispose_all().await;
		}
	}
}

impl AndroidEvalKernel {
	async fn eval_per_call(
		&self,
		request: &EvalKernelRequest,
		runtime: InterpreterRuntime,
		cell_env: &HashMap<String, String>,
		cwd: &Path,
		token: CancellationToken,
		timed_out: &AtomicBool,
		startup_timeout: Option<Duration>,
	) -> Result<EvalKernelOutcome> {
		let spawn = KernelSpawn {
			language: EvalLanguage::Py,
			runtime,
			cwd: cwd.to_path_buf(),
			staging_dir: self.tmp_dir.clone(),
			extra_env: HashMap::new(),
		};
		let started = match startup_timeout {
			Some(timeout) => Kernel::start_with_timeout(spawn, token.clone(), timeout).await,
			None => Kernel::start(spawn, token.clone()).await,
		};
		let kernel = match started {
			Ok(kernel) => kernel,
			Err(error) => {
				if timed_out.load(Ordering::SeqCst) {
					return Ok(timeout_outcome(String::new(), false, false));
				}
				if token.is_cancelled() {
					return Ok(cancelled_outcome(String::new(), false, false));
				}
				return Err(map_eval_error(error));
			},
		};
		let outcome = execute_on(&kernel, request, cwd, cell_env, token, timed_out, false).await;
		kernel.shutdown().await;
		outcome
	}

	async fn eval_session(
		&self,
		request: &EvalKernelRequest,
		runtime: InterpreterRuntime,
		cell_env: &HashMap<String, String>,
		cwd: &Path,
		token: CancellationToken,
		timed_out: &AtomicBool,
		startup_timeout: Option<Duration>,
	) -> Result<EvalKernelOutcome> {
		let key = KernelKey {
			language:    EvalLanguage::Py,
			owner:       Some(request.session_id.clone()),
			session_id:  request.session_id.clone(),
			cwd:         normalize_cwd(cwd),
			interpreter: Some(runtime.program.display().to_string()),
		};
		self.ensure_sweeper();
		// One RAII lease spans boot and execution, bound to the
		// exact slot the kernel lives in: idle eviction can neither
		// orphan the boot nor shut the kernel down mid-cell, and
		// dropping this future (turn cancelled past grace) releases
		// the lease via Drop instead of leaking the counter.
		let (kernel, _lease) = match self
			.registry
			.acquire(
				&self.tmp_dir,
				key,
				runtime,
				HashMap::new(),
				request.reset,
				token.clone(),
				startup_timeout,
			)
			.await
		{
			Ok(pair) => pair,
			Err(error) => {
				if timed_out.load(Ordering::SeqCst) {
					return Ok(timeout_outcome(String::new(), true, false));
				}
				if token.is_cancelled() {
					return Ok(cancelled_outcome(String::new(), true, false));
				}
				return Err(map_eval_error(error));
			},
		};
		execute_on(&kernel, request, cwd, cell_env, token, timed_out, true).await
	}
}

fn timeout_outcome(output: String, persistent: bool, truncated: bool) -> EvalKernelOutcome {
	EvalKernelOutcome {
		output,
		exit_code: None,
		timed_out: true,
		cancelled: false,
		truncated,
		persistent,
	}
}

fn cancelled_outcome(output: String, persistent: bool, truncated: bool) -> EvalKernelOutcome {
	EvalKernelOutcome {
		output,
		exit_code: None,
		timed_out: false,
		cancelled: true,
		truncated,
		persistent,
	}
}

/// Per-request payload environment: the kernel's filtered runtime env
/// (`kernel_env` output, secrets already stripped) so the runner never
/// strips managed keys from a persistent kernel on a narrower payload.
fn cell_payload_env(runtime: &InterpreterRuntime) -> HashMap<String, String> {
	runtime.env.clone()
}

async fn execute_on(
	kernel: &Kernel,
	request: &EvalKernelRequest,
	cwd: &Path,
	cell_env: &HashMap<String, String>,
	token: CancellationToken,
	timed_out: &AtomicBool,
	persistent: bool,
) -> Result<EvalKernelOutcome> {
	let collector = Arc::new(CellCollector::new(request.max_output_bytes));
	let chunk_collector = Arc::clone(&collector);
	let display_collector = Arc::clone(&collector);
	let result = match kernel
		.execute(&request.code, KernelExecuteOptions {
			run_id: util::random_token(),
			cwd,
			env: cell_env,
			silent: false,
			store_history: true,
			cancellation: token.clone(),
			on_chunk: Some(Box::new(move |chunk: &str| chunk_collector.push(chunk))),
			on_display: Some(Box::new(move |output: EvalDisplayOutput| {
				display_collector.push_display(output);
			})),
		})
		.await
	{
		Ok(result) => result,
		Err(error) => {
			if timed_out.load(Ordering::SeqCst) {
				return Ok(timeout_outcome(collector.text(), persistent, collector.truncated()));
			}
			if token.is_cancelled() {
				return Ok(cancelled_outcome(collector.text(), persistent, collector.truncated()));
			}
			return Err(map_eval_error(error));
		},
	};
	if timed_out.load(Ordering::SeqCst) {
		return Ok(timeout_outcome(
			collector.text(),
			persistent,
			collector.truncated() || result.truncated,
		));
	}
	if result.kernel_killed
		&& let Some(error) = &result.error
	{
		collector.push(&format!("{}\n", error.value));
	}
	if token.is_cancelled() {
		return Ok(cancelled_outcome(
			collector.text(),
			persistent,
			collector.truncated() || result.truncated,
		));
	}
	let exit_code = match result.status {
		KernelStatus::Ok => Some(0),
		KernelStatus::Error => Some(1),
	};
	Ok(EvalKernelOutcome {
		output: collector.text(),
		exit_code,
		timed_out: false,
		cancelled: false,
		// Reader drops surface here, not only in the note text.
		truncated: collector.truncated() || result.truncated,
		persistent,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn test_request(
		code: &str,
		session_id: &str,
		reset: bool,
		timeout_ms: u64,
		cwd: PathBuf,
	) -> (EvalKernelRequest, tokio::sync::watch::Sender<bool>) {
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		(
			EvalKernelRequest {
				code: code.to_string(),
				session_id: session_id.to_string(),
				reset,
				timeout_ms,
				cwd,
				max_output_bytes: 64 * 1024,
				cancel: cancel_rx,
			},
			cancel_tx,
		)
	}

	fn temp_workspace() -> PathBuf {
		let dir = std::env::temp_dir().join(format!("omp-eval-kernel-test-{}", util::random_token()));
		std::fs::create_dir_all(&dir).expect("temp workspace");
		dir
	}

	#[test]
	fn session_env_parsing() {
		// Q4 default: unset/empty/enable values keep session mode on.
		assert!(parse_eval_session_env(None));
		assert!(parse_eval_session_env(Some("")));
		assert!(parse_eval_session_env(Some("1")));
		assert!(parse_eval_session_env(Some(" true ")));
		assert!(parse_eval_session_env(Some("YES")));
		assert!(parse_eval_session_env(Some("on")));
		// Explicit disables only.
		assert!(!parse_eval_session_env(Some("0")));
		assert!(!parse_eval_session_env(Some("false")));
		assert!(!parse_eval_session_env(Some(" No ")));
		assert!(!parse_eval_session_env(Some("OFF")));
	}

	#[test]
	fn collector_keeps_tail_and_marks_truncation() {
		let collector = CellCollector::new(4);
		collector.push("abcd");
		assert!(!collector.truncated());
		collector.push("ef");
		assert!(collector.truncated());
		assert_eq!(collector.text(), "cdef");
	}

	fn display_count(collector: &CellCollector) -> usize {
		collector
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.displays
			.len()
	}

	#[test]
	fn cell_collector_caps_display_count_and_bytes() {
		let collector = CellCollector::new(1024);
		for index in 0..(MAX_DISPLAY_OUTPUTS + 3) {
			collector.push_display(EvalDisplayOutput::Json(serde_json::json!(index)));
		}
		assert_eq!(display_count(&collector), MAX_DISPLAY_OUTPUTS);
		assert!(collector.truncated(), "dropped displays must mark truncation");
		// Byte budget: one oversized image is refused whole, not retained.
		let cell = CellCollector::new(1024);
		cell.push_display(EvalDisplayOutput::Image {
			data:      "x".repeat(MAX_DISPLAY_BYTES + 1),
			mime_type: "image/png".to_string(),
		});
		assert_eq!(display_count(&cell), 0);
		assert!(cell.truncated());
	}

	#[test]
	fn cell_collector_marks_truncated_on_display_overflow() {
		let collector = CellCollector::new(1024);
		// Two 10 MiB images: the second would exceed the 16 MiB budget.
		for _ in 0..2 {
			collector.push_display(EvalDisplayOutput::Image {
				data:      "x".repeat(10 * 1024 * 1024),
				mime_type: "image/png".to_string(),
			});
		}
		assert_eq!(display_count(&collector), 1);
		assert!(collector.truncated());
		// Status pings are zero-cost and always admitted, even at the cap.
		collector.push_display(EvalDisplayOutput::Status(
			crate::eval_kernel::types::EvalStatusEvent {
				op:     "progress".to_string(),
				fields: serde_json::Map::new(),
			},
		));
		assert_eq!(display_count(&collector), 2);
	}

	#[tokio::test]
	async fn per_call_hello_error_and_no_persistence() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), false);
		let (request, _cancel_tx) =
			test_request("x = 5\nprint(1 + 1)", "s1", false, 10_000, workspace.clone());
		let outcome = port.eval_python(request).await.expect("hello cell");
		assert_eq!(outcome.exit_code, Some(0));
		assert!(outcome.output.contains('2'), "{}", outcome.output);
		assert!(!outcome.persistent);

		// Per-call kernels share nothing: `x` from the previous cell is gone.
		let (request, _cancel_tx) = test_request("print(x)", "s1", false, 10_000, workspace.clone());
		let outcome = port.eval_python(request).await.expect("stateless cell");
		assert_eq!(outcome.exit_code, Some(1));
		assert!(outcome.output.contains("NameError"), "{}", outcome.output);
	}

	#[tokio::test]
	async fn session_mode_reuse_reset_and_dispose() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), true);
		let run = |code: &str, reset: bool| {
			let (request, tx) = test_request(code, "sA", reset, 10_000, workspace.clone());
			let port = &port;
			async move {
				let outcome = port.eval_python(request).await.expect("session cell");
				drop(tx);
				outcome
			}
		};
		let outcome = run("x = 41", false).await;
		assert_eq!(outcome.exit_code, Some(0));
		assert!(outcome.persistent);
		let outcome = run("print(x + 1)", false).await;
		assert_eq!(outcome.exit_code, Some(0));
		assert!(outcome.output.contains("42"), "{}", outcome.output);
		assert_eq!(port.registry.retained_count(Some("sA")), 1);

		let outcome = run("print(x)", true).await;
		assert_eq!(outcome.exit_code, Some(1));
		assert!(outcome.output.contains("NameError"), "{}", outcome.output);

		port.dispose_session("sA").await;
		assert_eq!(port.registry.retained_count(Some("sA")), 0);
	}

	#[tokio::test]
	async fn session_owners_are_isolated_under_concurrency() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = Arc::new(AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), true));
		let exercise = {
			let port = Arc::clone(&port);
			let workspace = workspace.clone();
			tokio::spawn(async move {
				let (request, _tx) =
					test_request("who = 'alpha'", "owner-a", false, 10_000, workspace.clone());
				port.eval_python(request).await.expect("set alpha");
				let (request, _tx) = test_request("print(who)", "owner-a", false, 10_000, workspace);
				port.eval_python(request).await.expect("read alpha")
			})
		};
		let exercise_b = {
			let port = Arc::clone(&port);
			let workspace = workspace.clone();
			tokio::spawn(async move {
				let (request, _tx) =
					test_request("who = 'beta'", "owner-b", false, 10_000, workspace.clone());
				port.eval_python(request).await.expect("set beta");
				let (request, _tx) = test_request("print(who)", "owner-b", false, 10_000, workspace);
				port.eval_python(request).await.expect("read beta")
			})
		};
		let (a, b) = tokio::join!(exercise, exercise_b);
		let a = a.expect("owner-a task");
		let b = b.expect("owner-b task");
		assert!(a.output.contains("alpha"), "{}", a.output);
		assert!(b.output.contains("beta"), "{}", b.output);
		port.dispose_session("owner-a").await;
		port.dispose_session("owner-b").await;
		assert_eq!(port.registry.retained_count(Some("owner-a")), 0);
		assert_eq!(port.registry.retained_count(Some("owner-b")), 0);
	}

	#[tokio::test]
	async fn timeout_reports_timed_out() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), false);
		// Marker proves the cell actually started before the deadline;
		// a startup stall returns an empty timeout outcome instead.
		let (request, _tx) = test_request(
			"import sys, time\nprint('CELL_STARTED', flush=True)\ntime.sleep(30)",
			"s1",
			false,
			15_000,
			workspace.clone(),
		);
		let outcome = port.eval_python(request).await.expect("timeout outcome");
		assert!(outcome.timed_out, "{outcome:?}");
		assert_eq!(outcome.exit_code, None);
		assert!(outcome.output.contains("CELL_STARTED"), "cell started: {outcome:?}");
	}

	#[tokio::test]
	async fn cancel_reports_cancelled() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), false);
		// The cell proves it started by writing a marker file, then
		// sleeps. Cancellation flips only after the marker appears,
		// so the Cancelled assertion cannot pass on a boot-time
		// cancel (port maps boot cancel to Cancelled too).
		let marker = workspace.join("cell-started.marker");
		let code = format!(
			"import time\nopen({marker:?}, 'w').write('started')\ntime.sleep(30)",
			marker = marker.display().to_string(),
		);
		let (request, cancel_tx) = test_request(&code, "s1", false, 0, workspace.clone());
		let marker_for_flip = marker.clone();
		let flip = tokio::spawn(async move {
			let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
			while tokio::time::Instant::now() < deadline {
				if marker_for_flip.exists() {
					break;
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
			let _ = cancel_tx.send(true);
		});
		let outcome = port.eval_python(request).await.expect("cancelled outcome");
		assert!(outcome.cancelled, "{outcome:?}");
		assert_eq!(outcome.exit_code, None);
		assert!(!outcome.timed_out);
		assert!(marker.exists(), "cell started before cancellation");
		flip.abort();
	}

	#[tokio::test]
	async fn user_cell_env_carries_home_and_tmpdir() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(Some(python), workspace.clone(), true);
		let (request, _cancel_tx) = test_request(
			"import os\nprint('HOME=' + os.environ.get('HOME', ''))\nprint('TMPDIR=' + \
			 os.environ.get('TMPDIR', ''))",
			"env-session",
			false,
			10_000,
			workspace.clone(),
		);
		let outcome = port.eval_python(request).await.expect("env cell");
		assert_eq!(outcome.exit_code, Some(0), "{}", outcome.output);
		let tmp_dir = workspace.join(crate::workspace::TEMP_DIR_NAME);
		assert!(
			outcome
				.output
				.contains(&format!("HOME={}", workspace.display())),
			"{}",
			outcome.output
		);
		assert!(
			outcome
				.output
				.contains(&format!("TMPDIR={}", tmp_dir.display())),
			"{}",
			outcome.output
		);
		port.dispose_all().await;
	}

	#[test]
	fn cell_payload_env_carries_filtered_runtime_home_and_tmpdir() {
		let workspace = PathBuf::from("/ws");
		let tmp_dir = workspace.join(".aragent-tmp");
		let runtime =
			InterpreterRuntime::new(PathBuf::from("/python"), kernel_env(&workspace, &tmp_dir));
		let cell_env = cell_payload_env(&runtime);
		assert_eq!(cell_env.get("HOME").map(String::as_str), Some("/ws"));
		assert_eq!(cell_env.get("TMPDIR").map(String::as_str), Some("/ws/.aragent-tmp"));
	}

	#[tokio::test]
	async fn missing_python_is_not_found() {
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(None, workspace.clone(), false);
		let (request, _tx) = test_request("print(1)", "s1", false, 10_000, workspace);
		let error = port.eval_python(request).await.expect_err("no interpreter");
		assert_eq!(error.code, ErrorCode::NotFound);
	}

	#[tokio::test]
	async fn dispose_all_stops_sweeper_repeatedly_and_allows_restart() {
		let workspace = temp_workspace();
		let port = AndroidEvalKernel::new_with_mode(None, workspace.clone(), true);
		let sweeper_live = |port: &AndroidEvalKernel| {
			port
				.sweeper
				.lock()
				.unwrap_or_else(|poison| poison.into_inner())
				.is_some()
		};
		assert!(!sweeper_live(&port), "sweeper started before first eval");
		port.ensure_sweeper();
		port.ensure_sweeper();
		assert!(sweeper_live(&port), "sweeper did not start");
		port.dispose_all().await;
		assert!(!sweeper_live(&port), "dispose_all left the sweeper running");
		port.dispose_all().await;
		assert!(!sweeper_live(&port), "repeat dispose_all restarted the sweeper");
		port.ensure_sweeper();
		assert!(sweeper_live(&port), "sweeper did not restart after dispose_all");
		port.dispose_all().await;
		assert!(!sweeper_live(&port), "second dispose_all left the sweeper running");
		// Per-call mode never starts a sweeper; dispose stays a no-op.
		let per_call = AndroidEvalKernel::new_with_mode(None, workspace, false);
		per_call.ensure_sweeper();
		assert!(!sweeper_live(&per_call), "per-call mode started a sweeper");
		per_call.dispose_all().await;
		per_call.dispose_all().await;
	}
}
