//! Persistent subprocess kernel: NDJSON framing, cancellation, shutdown.
//!
//! One kernel owns one interpreter process. Runners dup their original stdout
//! for the protocol channel and repoint fd 1/2 at capture pipes, so user output
//! cannot spoof a frame; unparseable lines on the protocol channel are surfaced
//! as cell output instead of being dropped.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	process::Stdio,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};

use pi_shell::process::{KILL_SIGNAL, TERM_SIGNAL};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	process::{Child, ChildStdin, Command},
	sync::{Mutex as AsyncMutex, mpsc},
	task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use super::{
	env::InterpreterRuntime,
	languages,
	output::render_display_bundle,
	types::{
		EvalError, EvalLanguage, KernelError, KernelExecuteOptions, KernelExecuteResult, KernelFrame,
		KernelStatus,
	},
	util,
};

/// Hard cap for one protocol line before it is discarded.
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Retained runner stderr for diagnostics.
const STDERR_TAIL_BYTES: usize = 4 * 1024;
/// Bounded frame queue between the stdout reader task and `execute`.
/// When full the reader suspends, so backpressure reaches the child's
/// stdout pipe instead of buffering without bound; frames are never
/// dropped. Runner capture chunks are at most 64KiB, so 256 frames
/// bound queued output to roughly 16MiB.
const FRAME_CHANNEL_CAPACITY: usize = 256;

enum KernelEvent {
	Frame(KernelFrame),
	/// Non-protocol line written to the protocol fd by a child. Surfaced as
	/// cell output instead of being silently dropped.
	Raw(String),
	/// Dropped >cap protocol line; `approx_bytes` = retained +
	/// drained bytes. Emitted at most once per line.
	OversizedFrame {
		approx_bytes: usize,
	},
	Closed,
}

/// Spawn configuration shared by all languages.
pub struct KernelSpawn {
	pub language:    EvalLanguage,
	pub runtime:     InterpreterRuntime,
	pub cwd:         PathBuf,
	/// App-private directory the runner script is staged into
	/// (the workspace `.aragent-tmp`). Required on Android, where
	/// the host temp dir is not writable from the app process.
	pub staging_dir: PathBuf,
	/// Bridge/session env merged over the filtered runtime env.
	pub extra_env:   HashMap<String, String>,
}

pub struct Kernel {
	pub language:       EvalLanguage,
	pub id:             String,
	stdin:              AsyncMutex<ChildStdin>,
	child:              AsyncMutex<Child>,
	frames:             AsyncMutex<mpsc::Receiver<KernelEvent>>,
	alive:              AtomicBool,
	shutdown_confirmed: AtomicBool,
	/// Serializes `shutdown()`: concurrent callers queue here instead of
	/// racing the teardown, and repeat callers after completion return
	/// at once. Held for the whole procedure, so a dropped shutdown
	/// future frees it and a retry redoes the (idempotent) steps.
	shutdown_lock:      AsyncMutex<()>,
	/// Set once the runner emits its protocol `started` frame. Startup failure
	/// text uses it to say whether the interpreter reached runner code at all.
	started_seen:       AtomicBool,
	execution:          AsyncMutex<()>,
	reader:             Mutex<Option<JoinHandle<()>>>,
	stderr_drain:       Mutex<Option<JoinHandle<()>>>,
	stderr_tail:        Arc<Mutex<String>>,
	pid:                Option<u32>,
	interrupt_grace:    Duration,
}

impl Kernel {
	pub fn is_alive(&self) -> bool {
		self.alive.load(Ordering::SeqCst)
	}

	pub fn pid(&self) -> Option<u32> {
		self.pid
	}

	fn stderr_text(&self) -> String {
		self
			.stderr_tail
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}

	/// Spawn the interpreter, run the language init cell, then its prelude.
	pub async fn start(
		spawn: KernelSpawn,
		cancellation: CancellationToken,
	) -> Result<Self, EvalError> {
		let timeout = languages::startup_timeout(spawn.language);
		Self::start_with_timeout(spawn, cancellation, timeout).await
	}

	/// Startup with an explicit per-stage deadline. Callers that already own a
	/// total budget (a bounded cell) pass its remainder here so cold boot is
	/// not cut short by the default stage cap; the caller's outer timeout stays
	/// authoritative.
	pub async fn start_with_timeout(
		spawn: KernelSpawn,
		cancellation: CancellationToken,
		timeout: Duration,
	) -> Result<Self, EvalError> {
		let staging_language = spawn.language;
		let staging_program = spawn.runtime.program.clone();
		let staging_root = spawn.staging_dir.clone();
		let script = tokio::task::spawn_blocking(move || {
			languages::stage_runner(staging_language, &staging_program, Some(&staging_root))
		})
		.await
		.map_err(|error| {
			EvalError::Kernel(format!("runner staging blocking task failed: {error}"))
		})??;
		let argv = languages::argv(spawn.language, &spawn.runtime.program, &script);
		let env = build_child_env(&spawn.runtime.env, &spawn.extra_env);
		// Startup cells get the merged env as their payload env: the
		// runner strips managed keys missing from it, so an empty
		// payload would remove managed keys from the child before
		// the prelude ran.
		let kernel = Self::spawn_process(spawn.language, &argv, &spawn.cwd, env.clone())?;

		let init = languages::init_script(spawn.language, &spawn.cwd);
		kernel
			.run_startup("init", &init, &env, timeout, &cancellation)
			.await?;
		let assets = languages::assets(spawn.language, &spawn.runtime.program);
		if !assets.prelude_core.is_empty() {
			kernel
				.run_startup(
					&format!("{} core prelude", spawn.language.display_name()),
					assets.prelude_core,
					&env,
					timeout,
					&cancellation,
				)
				.await?;
		}
		Ok(kernel)
	}

	/// Wire a child process into a protocol kernel without running init/prelude.
	fn spawn_process(
		language: EvalLanguage,
		argv: &[String],
		cwd: &Path,
		env: HashMap<String, String>,
	) -> Result<Self, EvalError> {
		let Some(program) = argv.first() else {
			return Err(EvalError::Kernel("empty kernel argv".to_string()));
		};
		let mut command = Command::new(program);
		command
			.args(&argv[1..])
			.current_dir(cwd)
			.env_clear()
			.envs(&env)
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.kill_on_drop(true);
		#[cfg(unix)]
		{
			// Capture the parent pid before `pre_exec`: reading it from
			// the forked child would race a parent that dies between
			// fork and `prctl` (the child would record the reaper as
			// its parent and never notice).
			#[cfg(any(target_os = "linux", target_os = "android"))]
			let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
			// SAFETY: `setsid` + `PR_SET_PDEATHSIG(SIGKILL)` are
			// async-signal-safe syscalls in the forked child before exec;
			// they cannot affect the host. The kernel dies with the
			// harness process instead of lingering as an orphan.
			unsafe {
				command.pre_exec(move || {
					#[cfg(any(target_os = "linux", target_os = "android"))]
					{
						if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0)
							< 0
						{
							return Err(std::io::Error::last_os_error());
						}
						if libc::getppid() != parent_pid {
							libc::_exit(128 + libc::SIGKILL);
						}
					}
					libc::setsid();
					Ok(())
				});
			}
		}
		let mut child = command.spawn()?;
		let pid = child.id();
		let stdin = child
			.stdin
			.take()
			.ok_or_else(|| EvalError::Kernel("kernel stdin was not captured".to_string()))?;
		let stdout = child
			.stdout
			.take()
			.ok_or_else(|| EvalError::Kernel("kernel stdout was not captured".to_string()))?;
		let stderr = child
			.stderr
			.take()
			.ok_or_else(|| EvalError::Kernel("kernel stderr was not captured".to_string()))?;

		let (frames_tx, frames_rx) = mpsc::channel(FRAME_CHANNEL_CAPACITY);
		let reader = tokio::spawn(read_frames(stdout, frames_tx));
		let stderr_tail = Arc::new(Mutex::new(String::new()));
		let stderr_drain = tokio::spawn(drain_stderr(stderr, Arc::clone(&stderr_tail)));

		Ok(Self {
			language,
			id: util::random_token(),
			stdin: AsyncMutex::new(stdin),
			child: AsyncMutex::new(child),
			frames: AsyncMutex::new(frames_rx),
			alive: AtomicBool::new(true),
			shutdown_confirmed: AtomicBool::new(false),
			shutdown_lock: AsyncMutex::new(()),
			started_seen: AtomicBool::new(false),
			execution: AsyncMutex::new(()),
			reader: Mutex::new(Some(reader)),
			stderr_drain: Mutex::new(Some(stderr_drain)),
			stderr_tail,
			pid,
			interrupt_grace: languages::INTERRUPT_ESCALATION,
		})
	}

	/// Run one startup cell with `env` as its payload env. The caller
	/// passes the merged child env so managed keys survive in the
	/// runner for prelude code; an empty env would make the runner
	/// strip them before execution.
	async fn run_startup(
		&self,
		label: &str,
		code: &str,
		env: &HashMap<String, String>,
		timeout: Duration,
		cancellation: &CancellationToken,
	) -> Result<(), EvalError> {
		self.started_seen.store(false, Ordering::SeqCst);
		let token = CancellationToken::new();
		let (combined, task) = combine(cancellation.clone(), token.clone());
		let _combined_task = AbortOnDrop(task);
		// Provenance for the failure below: the flag is stored before `cancel`,
		// so a failure observed after the deadline is attributable to the timer
		// instead of to the caller's cancellation.
		let deadline_fired = Arc::new(AtomicBool::new(false));
		let _timer = AbortOnDrop({
			let deadline_fired = Arc::clone(&deadline_fired);
			tokio::spawn(async move {
				tokio::time::sleep(timeout).await;
				deadline_fired.store(true, Ordering::SeqCst);
				token.cancel();
			})
		});
		let result = self
			.execute(code, KernelExecuteOptions {
				run_id: format!("{}-{label}", self.id),
				cwd: Path::new("."),
				env,
				silent: true,
				store_history: false,
				cancellation: combined,
				on_chunk: None,
				on_display: None,
			})
			.await;
		// Read once, right after the cell settles: a later timer tick cannot
		// relabel an already observed failure. Caller cancellation wins so an
		// external abort never reads as a deadline.
		let deadline =
			(deadline_fired.load(Ordering::SeqCst) && !cancellation.is_cancelled()).then_some(timeout);
		let runner_started = self.started_seen.load(Ordering::SeqCst);
		match result {
			Ok(result) if result.status == KernelStatus::Ok && !result.cancelled => Ok(()),
			Ok(result) => {
				let reason = result
					.error
					.map_or_else(|| "kernel startup was cancelled".to_string(), |error| error.value);
				let stderr = self.stderr_text();
				self.shutdown().await;
				Err(EvalError::Kernel(startup_failure(
					label,
					&reason,
					&stderr,
					deadline,
					runner_started,
				)))
			},
			Err(error) => {
				self.shutdown().await;
				Err(startup_error(label, error, &self.stderr_text(), deadline, runner_started))
			},
		}
	}

	/// Execute one cell. Concurrent callers serialize; one cell at a time.
	pub async fn execute(
		&self,
		code: &str,
		mut options: KernelExecuteOptions<'_>,
	) -> Result<KernelExecuteResult, EvalError> {
		let _guard = self.execution.lock().await;
		if !self.is_alive() {
			return Err(EvalError::Kernel(format!(
				"{} kernel is not running{}",
				self.language.display_name(),
				self.stderr_suffix()
			)));
		}
		if options.cancellation.is_cancelled() {
			return Ok(cancelled_result(true));
		}

		let payload = self.build_payload(code, &options);
		if payload.len() > MAX_FRAME_BYTES {
			return Err(EvalError::InvalidArguments(format!(
				"cell payload exceeds {MAX_FRAME_BYTES} bytes"
			)));
		}
		{
			let mut stdin = self.stdin.lock().await;
			stdin.write_all(payload.as_bytes()).await?;
			stdin.write_all(b"\n").await?;
			stdin.flush().await?;
		}

		let done = Arc::new(AtomicBool::new(false));
		// RAII owner of the SIGKILL escalation task: dropping the guard
		// (normal return or a dropped `execute` future) flags `done`
		// and aborts the sleep, so a stale escalation can never fire
		// at a PGID the kernel has since exited and the OS reused.
		let mut _escalation: Option<EscalationGuard> = None;
		let mut interrupt_sent = false;
		let mut status = KernelStatus::Ok;
		let mut error = None;
		let mut cancelled = false;
		let mut truncated = false;

		let mut frames = self.frames.lock().await;
		loop {
			if options.cancellation.is_cancelled() && !interrupt_sent {
				interrupt_sent = true;
				cancelled = true;
				self.interrupt();
				_escalation =
					Some(spawn_escalation(self.pid, Arc::clone(&done), self.interrupt_escalation()));
			}
			let event = tokio::select! {
				event = frames.recv() => event,
				() = options.cancellation.cancelled(), if !interrupt_sent => {
					interrupt_sent = true;
					cancelled = true;
					self.interrupt();
					_escalation = Some(spawn_escalation(
						self.pid,
						Arc::clone(&done),
						self.interrupt_escalation(),
					));
					continue;
				},
			};
			match event {
				None | Some(KernelEvent::Closed) => {
					done.store(true, Ordering::SeqCst);
					self.alive.store(false, Ordering::SeqCst);
					return Ok(KernelExecuteResult {
						status: KernelStatus::Error,
						error: Some(KernelError {
							name:      "KernelExited".to_string(),
							value:     format!(
								"{} kernel exited unexpectedly{}",
								self.language.display_name(),
								self.stderr_suffix()
							),
							traceback: Vec::new(),
						}),
						cancelled: true,
						timed_out: false,
						kernel_killed: true,
						truncated,
					});
				},
				Some(KernelEvent::OversizedFrame { approx_bytes }) => {
					// Name the drop; the cell still completes at done.
					truncated = true;
					if let Some(on_chunk) = options.on_chunk.as_mut() {
						on_chunk(&format!(
							"[eval frame exceeds 8 MiB cap; dropped (~{approx_bytes} bytes)]\n"
						));
					}
				},
				Some(KernelEvent::Raw(text)) => {
					if let Some(on_chunk) = options.on_chunk.as_mut()
						&& !text.is_empty()
					{
						on_chunk(&text);
					}
				},
				Some(KernelEvent::Frame(frame)) => {
					if frame.id.as_deref() != Some(options.run_id.as_str()) {
						continue;
					}
					match frame.kind.as_str() {
						"started" => {
							self.started_seen.store(true, Ordering::SeqCst);
						},
						"stdout" | "stderr" => {
							if let (Some(chunk), Some(on_chunk)) =
								(frame.data.as_deref(), options.on_chunk.as_mut())
								&& !chunk.is_empty()
							{
								on_chunk(chunk);
							}
						},
						"display" | "result" => {
							let Some(bundle) = frame.bundle.as_ref() else {
								continue;
							};
							let rendered = render_display_bundle(bundle);
							if !rendered.text.is_empty()
								&& let Some(on_chunk) = options.on_chunk.as_mut()
							{
								on_chunk(&rendered.text);
							}
							if let Some(on_display) = options.on_display.as_mut() {
								for output in rendered.outputs {
									on_display(output);
								}
							}
						},
						"error" => {
							status = KernelStatus::Error;
							let traceback = frame.traceback.unwrap_or_default();
							let name = frame.ename.unwrap_or_else(|| "Error".to_string());
							let value = frame.evalue.unwrap_or_default();
							let message = if traceback.is_empty() {
								format!("{name}: {value}\n")
							} else {
								format!("{}\n", traceback.join("\n"))
							};
							if let Some(on_chunk) = options.on_chunk.as_mut() {
								on_chunk(&message);
							}
							error = Some(KernelError { name, value, traceback });
						},
						"done" => {
							done.store(true, Ordering::SeqCst);
							if frame.status.as_deref() == Some("error") && status == KernelStatus::Ok {
								status = KernelStatus::Error;
							}
							if frame.cancelled.unwrap_or(false) {
								cancelled = true;
							}
							return Ok(KernelExecuteResult {
								status,
								error,
								cancelled,
								timed_out: false,
								kernel_killed: false,
								truncated,
							});
						},
						_ => {},
					}
				},
			}
		}
	}

	fn interrupt_escalation(&self) -> Duration {
		self.interrupt_grace
	}

	fn stderr_suffix(&self) -> String {
		let stderr = self.stderr_text();
		let text = stderr.trim();
		if text.is_empty() {
			String::new()
		} else {
			format!(": {text}")
		}
	}

	fn build_payload(&self, code: &str, options: &KernelExecuteOptions<'_>) -> String {
		let cwd = options.cwd.display().to_string();
		serde_json::json!({
			"id": options.run_id,
			"code": code,
			"cwd": cwd,
			"env": options.env,
			"silent": options.silent,
			"storeHistory": options.store_history && !options.silent,
		})
		.to_string()
	}

	/// Deliver SIGINT to the runner so user code sees `KeyboardInterrupt`.
	pub fn interrupt(&self) {
		#[cfg(unix)]
		if let Some(pid) = self.pid.filter(|pid| *pid > 1) {
			// SAFETY: signal a child we spawned.
			unsafe {
				libc::kill(pid as i32, libc::SIGINT);
			}
		}
	}

	/// Graceful exit with SIGTERM/SIGKILL escalation and a group sweep,
	/// then the reader/stderr tasks are aborted and joined. Serialized
	/// and idempotent: concurrent callers wait for the first teardown
	/// to finish, repeat callers return at once, and a caller whose
	/// future was dropped mid-teardown may simply call again (every
	/// step tolerates repetition). Frames still queued when teardown
	/// reaches the reader are discarded with it; `execute` after
	/// shutdown fails on the `alive` gate before touching them.
	pub async fn shutdown(&self) {
		let _teardown = self.shutdown_lock.lock().await;
		if self.shutdown_confirmed.load(Ordering::SeqCst) {
			return;
		}
		self.alive.store(false, Ordering::SeqCst);
		let grace = languages::SHUTDOWN_GRACE;
		// Graceful stage, bounded as one unit: the stdin lock can be held by a
		// write stuck on a kernel that stopped draining its pipe. Expiring it
		// only skips the courtesy exit payload — the escalation below always
		// runs, so a stalled kernel is still killed and reaped.
		let graceful = async {
			let mut stdin = self.stdin.lock().await;
			let _ = stdin
				.write_all(languages::exit_payload(self.language).as_bytes())
				.await;
			let _ = stdin.write_all(b"\n").await;
			let _ = stdin.flush().await;
			let _ = stdin.shutdown().await;
		};
		let _ = tokio::time::timeout(grace, graceful).await;
		{
			let mut child = self.child.lock().await;
			if tokio::time::timeout(grace, child.wait()).await.is_err() {
				signal_group(self.pid, TERM_SIGNAL);
				if tokio::time::timeout(grace, child.wait()).await.is_ok() {
					signal_group(self.pid, KILL_SIGNAL);
				} else {
					let _ = child.start_kill();
					signal_group(self.pid, KILL_SIGNAL);
					let _ = tokio::time::timeout(grace, child.wait()).await;
				}
			}
		}
		// The child is dead or past the last escalation bound, so its
		// pipes are closed or abandoned: aborting ends a reader blocked
		// on a full frame channel or a stderr drain blocked on read
		// instead of leaving either task parked until `Drop`.
		abort_and_join(&self.reader, grace).await;
		abort_and_join(&self.stderr_drain, grace).await;
		self.shutdown_confirmed.store(true, Ordering::SeqCst);
	}

	/// Total owned time for diagnostics/tests.
	pub fn stderr_tail(&self) -> String {
		self.stderr_text()
	}
}

impl Drop for Kernel {
	fn drop(&mut self) {
		if let Some(reader) = self
			.reader
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.take()
		{
			reader.abort();
		}
		if let Some(drain) = self
			.stderr_drain
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.take()
		{
			drain.abort();
		}
		// Best-effort group sweep: Drop cannot await a graceful exit.
		signal_group(self.pid, KILL_SIGNAL);
	}
}

fn cancelled_result(timed_out: bool) -> KernelExecuteResult {
	KernelExecuteResult {
		status: KernelStatus::Error,
		error: None,
		cancelled: true,
		timed_out,
		kernel_killed: false,
		truncated: false,
	}
}

/// Startup failure text: keeps the underlying reason, names an expired deadline
/// explicitly with whether the runner had started, and appends the bounded
/// runner stderr tail exactly once.
fn startup_failure(
	label: &str,
	reason: &str,
	stderr: &str,
	deadline: Option<Duration>,
	runner_started: bool,
) -> String {
	let mut message = match deadline {
		Some(timeout) => format!(
			"{label} timed out after {timeout:?} ({}): {reason}",
			if runner_started {
				"runner started"
			} else {
				"no runner frame"
			}
		),
		None => format!("{label} failed: {reason}"),
	};
	let stderr = stderr.trim();
	if !stderr.is_empty() && !message.contains(stderr) {
		message.push('\n');
		message.push_str(stderr);
	}
	message
}

/// Same context for errors that never reached a result frame, preserving the
/// error kind. Only runner stderr is added; argv and environment stay out.
fn startup_error(
	label: &str,
	error: EvalError,
	stderr: &str,
	deadline: Option<Duration>,
	runner_started: bool,
) -> EvalError {
	match error {
		EvalError::Kernel(reason) => {
			EvalError::Kernel(startup_failure(label, &reason, stderr, deadline, runner_started))
		},
		EvalError::Io(error) => {
			let kind = error.kind();
			let message = startup_failure(label, &error.to_string(), stderr, deadline, runner_started);
			EvalError::Io(std::io::Error::new(kind, message))
		},
		other => other,
	}
}

/// Aborts its task when dropped, including when the surrounding startup future
/// is dropped mid-flight: a bounded helper never outlives its owner.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
	fn drop(&mut self) {
		self.0.abort();
	}
}

/// Abort the task in `slot` (if any) and join it within `bound`. The
/// slot is emptied before awaiting so a repeat call — or `Drop` —
/// finds nothing; on timeout the abort has still been requested and
/// the task ends at its next cancellation point, but the join is not
/// waited out (callers are themselves bounded by `bound`).
async fn abort_and_join(slot: &Mutex<Option<JoinHandle<()>>>, bound: Duration) {
	let handle = slot
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.take();
	let Some(handle) = handle else { return };
	handle.abort();
	let _ = tokio::time::timeout(bound, handle).await;
}

fn combine(
	external: CancellationToken,
	idle: CancellationToken,
) -> (CancellationToken, JoinHandle<()>) {
	let combined = CancellationToken::new();
	let target = combined.clone();
	let task = tokio::spawn(async move {
		tokio::select! {
			() = external.cancelled() => {},
			() = idle.cancelled() => {},
		}
		target.cancel();
	});
	(combined, task)
}

/// RAII owner of one pending SIGKILL escalation: on drop it flags
/// `done` (`Release`) and aborts the sleeping task via the nested
/// [`AbortOnDrop`] (dropped after `Drop::drop` runs), so the
/// escalation is cancelled the moment its `execute` future settles
/// or is dropped — before the kernel's PGID can be reused.
struct EscalationGuard {
	task: AbortOnDrop,
	done: Arc<AtomicBool>,
}

impl Drop for EscalationGuard {
	fn drop(&mut self) {
		self.done.store(true, Ordering::Release);
		// Also aborts again when the field drops; `abort` is idempotent.
		self.task.0.abort();
	}
}

fn spawn_escalation(pid: Option<u32>, done: Arc<AtomicBool>, after: Duration) -> EscalationGuard {
	let task_done = Arc::clone(&done);
	let task = tokio::spawn(async move {
		tokio::time::sleep(after).await;
		if task_done.load(Ordering::SeqCst) {
			return;
		}
		signal_group(pid, KILL_SIGNAL);
	});
	EscalationGuard { task: AbortOnDrop(task), done }
}

fn signal_group(pid: Option<u32>, signal: i32) {
	if let Some(group) = pid
		.filter(|pid| *pid > 1)
		.and_then(|pid| i32::try_from(pid).ok())
	{
		// 0/1 are rejected because they would signal our own group or
		// everything; the shared primitive also refuses our own group.
		let _ = pi_shell::process::kill_process_group(group, signal);
	}
}

/// Append at most up to `cap` total bytes.
fn append_capped(dst: &mut Vec<u8>, src: &[u8], cap: usize) {
	let room = cap.saturating_sub(dst.len());
	if room == 0 {
		return;
	}
	dst.extend_from_slice(&src[..src.len().min(room)]);
}

async fn read_frames(stdout: tokio::process::ChildStdout, sender: mpsc::Sender<KernelEvent>) {
	// Consume the pipe in bounded chunks and only
	// retain up to MAX_FRAME_BYTES + 1 per line. A single unbounded
	// line from the child (e.g. print("x" * 200_000_000)) must never
	// buffer fully into RAM before the cap is checked; the rest of an
	// oversized line is drained (bounded chunk at a time) and dropped.
	let mut reader = BufReader::new(stdout);
	let mut line = Vec::new();
	let mut oversized = false;
	loop {
		line.clear();
		oversized = false;
		// Current line total (retained + drained) for the drop event.
		let mut line_total: usize = 0;
		// Accumulate one line, chunk by chunk, never past the cap.
		loop {
			let chunk = match reader.fill_buf().await {
				Ok(bytes) if !bytes.is_empty() => bytes.to_vec(),
				Ok(_) | Err(_) => break,
			};
			let consumed = chunk.len();
			if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
				line_total += pos + 1;
				if !oversized {
					append_capped(&mut line, &chunk[..=pos], MAX_FRAME_BYTES + 1);
				}
				reader.consume(pos + 1);
				break;
			}
			line_total += consumed;
			if !oversized {
				append_capped(&mut line, &chunk, MAX_FRAME_BYTES + 1);
				if line.len() > MAX_FRAME_BYTES {
					oversized = true;
					line.clear();
				}
			}
			reader.consume(consumed);
			if consumed == 0 {
				break;
			}
		}
		if oversized || line.len() > MAX_FRAME_BYTES {
			// Surface the drop once; release the cap-sized buffer.
			let approx_bytes = line_total.max(line.len());
			line.clear();
			line.shrink_to_fit();
			if sender
				.send(KernelEvent::OversizedFrame { approx_bytes })
				.await
				.is_err()
			{
				break;
			}
			continue;
		}
		if line.is_empty() {
			break;
		}
		let text = String::from_utf8_lossy(&line);
		if text.trim().is_empty() {
			continue;
		}
		// Bounded send: a full queue suspends the reader (backpressure
		// to the child's pipe) rather than dropping the frame. A send
		// error means the receiver is gone (kernel dropped), so stop.
		match serde_json::from_str::<KernelFrame>(text.trim()) {
			Ok(frame) => {
				if sender.send(KernelEvent::Frame(frame)).await.is_err() {
					break;
				}
			},
			Err(_) => {
				if sender
					.send(KernelEvent::Raw(text.into_owned()))
					.await
					.is_err()
				{
					break;
				}
			},
		}
	}
	let _ = sender.send(KernelEvent::Closed).await;
}

async fn drain_stderr(stderr: tokio::process::ChildStderr, tail: Arc<Mutex<String>>) {
	use tokio::io::AsyncReadExt as _;
	let mut reader = BufReader::new(stderr);
	let mut buffer = [0u8; 1024];
	loop {
		match reader.read(&mut buffer).await {
			Ok(0) | Err(_) => break,
			Ok(read) => {
				let text = String::from_utf8_lossy(&buffer[..read]);
				let mut tail = tail.lock().unwrap_or_else(|poison| poison.into_inner());
				tail.push_str(&text);
				if tail.len() > STDERR_TAIL_BYTES {
					let keep = tail.len() - STDERR_TAIL_BYTES;
					let cut = tail
						.char_indices()
						.find(|(index, _)| *index >= keep)
						.map_or(tail.len(), |(index, _)| index);
					tail.drain(..cut);
				}
			},
		}
	}
}

/// Merged env for one child spawn: the filtered runtime env with
/// `extra_env` (host-provided vars) applied over it, then the
/// interpreter pins. The child itself is spawned with
/// `.env_clear().envs(&env)` (see `spawn_process`), so nothing outside
/// this map reaches it.
fn build_child_env(
	runtime_env: &HashMap<String, String>,
	extra_env: &HashMap<String, String>,
) -> HashMap<String, String> {
	let mut env = runtime_env.clone();
	env.extend(extra_env.clone());
	env.insert("PYTHONUNBUFFERED".to_string(), "1".to_string());
	env.insert("PYTHONIOENCODING".to_string(), "utf-8".to_string());
	env
}

#[cfg(test)]
mod tests {
	use std::time::Instant;

	use super::*;
	fn test_env() -> HashMap<String, String> {
		std::env::vars_os()
			.map(|(key, value)| {
				(key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())
			})
			.collect()
	}

	const FAKE_WIRE: &str = r#"trap '' INT
while IFS= read -r line; do
  case "$line" in
    *'"id":"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"stdout","id":"%s","data":"ready"}\n' "$id"
      ;;
  esac
done"#;

	const FAKE_WIRE_RAW: &str = r#"trap '' INT
while IFS= read -r line; do
  case "$line" in
    *'"id":"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf 'garbage-line\n'
      printf '{"type":"done","id":"%s","status":"ok"}\n' "$id"
      ;;
  esac
done"#;

	/// Emits one >8 MiB line, then valid stdout + done.
	const FAKE_WIRE_OVERSIZED: &str = r#"trap '' INT
while IFS= read -r line; do
  case "$line" in
    *'"id":"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      head -c 9000000 /dev/zero | tr '\0' 'x'
      printf '\n'
      printf '{"type":"stdout","id":"%s","data":"after-oversize"}\n' "$id"
      printf '{"type":"done","id":"%s","status":"ok"}\n' "$id"
      ;;
  esac
done"#;

	#[cfg(unix)]
	#[tokio::test]
	async fn oversized_frame_is_dropped_and_following_frames_parse() {
		let env = test_env();
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_WIRE_OVERSIZED.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn");
		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-oversize".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  CancellationToken::new(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute")
		};
		assert_eq!(result.status, KernelStatus::Ok, "done frame was recognized: {result:?}");
		assert!(result.truncated, "oversized drop must flag truncated: {result:?}");
		assert!(sink.contains("after-oversize"), "frame after oversize lost: {sink:?}");
		assert_eq!(
			sink.matches("eval frame exceeds 8 MiB cap").count(),
			1,
			"drop note must surface exactly once: {sink:?}"
		);
		kernel.shutdown().await;
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn oversized_frame_surfaces_drop_note() {
		let env = test_env();
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_WIRE_OVERSIZED.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn");
		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-oversize-note".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  CancellationToken::new(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute")
		};
		assert!(result.truncated, "oversized drop must flag truncated: {result:?}");
		assert!(
			sink.contains("[eval frame exceeds 8 MiB cap; dropped (~9"),
			"drop note missing or approx size wrong: {sink:?}"
		);
		kernel.shutdown().await;
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn non_protocol_lines_surface_as_cell_output() {
		let env = test_env();
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_WIRE_RAW.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn");
		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-raw".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  CancellationToken::new(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute")
		};
		assert_eq!(result.status, KernelStatus::Ok, "done frame was recognized: {result:?}");
		assert!(sink.contains("garbage-line"), "raw line was dropped: {sink:?}");
		kernel.shutdown().await;
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn fake_wire_cancel_escalates_and_reports_kernel_killed() {
		let env = test_env();
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_WIRE.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn");
		kernel.interrupt_grace = Duration::from_millis(200);

		let cancellation = CancellationToken::new();
		let trigger = cancellation.clone();
		tokio::spawn(async move {
			tokio::time::sleep(Duration::from_millis(150)).await;
			trigger.cancel();
		});
		let started = Instant::now();
		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-1".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  cancellation.clone(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute")
		};
		assert!(sink.contains("ready"), "wire output was captured: {sink:?}");
		assert!(result.cancelled || result.kernel_killed);
		assert!(started.elapsed() < Duration::from_secs(2), "escalation was bounded");
		assert!(!kernel.is_alive() || result.kernel_killed);
	}

	/// A kernel that stopped draining its stdin must not stall exit teardown:
	/// the graceful write stage is bounded, and the SIGTERM/SIGKILL escalation
	/// still runs, so the process is killed and reaped instead of leaked.
	#[cfg(unix)]
	#[tokio::test]
	async fn shutdown_bounds_a_stalled_stdin_stage_and_still_kills() {
		let env = test_env();
		let kernel = Arc::new(
			Kernel::spawn_process(
				EvalLanguage::Py,
				&["sh".to_string(), "-c".to_string(), "exec sleep 30".to_string()],
				Path::new("."),
				env,
			)
			.expect("stalled kernel spawn"),
		);
		let pid = kernel.pid().expect("kernel pid");
		// Wedge the write path the way a non-draining pipe does: the stdin
		// writer stays locked for longer than the graceful bound. The holder
		// reports readiness itself, so nothing depends on task scheduling.
		let (locked, lock_held) = tokio::sync::oneshot::channel();
		let hold = {
			let kernel = Arc::clone(&kernel);
			tokio::spawn(async move {
				let _guard = kernel.stdin.lock().await;
				let _ = locked.send(());
				tokio::time::sleep(Duration::from_secs(30)).await;
			})
		};
		lock_held.await.expect("stdin lock was acquired");
		let started = Instant::now();
		tokio::time::timeout(Duration::from_secs(5), kernel.shutdown())
			.await
			.expect("shutdown waited on the stalled write");
		assert!(started.elapsed() < Duration::from_secs(5), "graceful stage was bounded");
		assert!(!kernel.is_alive(), "kernel was retired");
		assert!(!pid_alive(pid), "stalled kernel survived teardown");
		hold.abort();
	}

	/// A full bounded queue must park the reader on send (backpressure
	/// to the child's stdout pipe), never drop or reorder frames, and
	/// the parked frames must all arrive once the consumer drains.
	#[cfg(unix)]
	#[tokio::test]
	async fn bounded_reader_backpressures_without_losing_frames() {
		let script = r##"i=0; while [ $i -lt 6 ]; do printf '{"type":"stdout","id":"r","data":"%s"}\n' "$i"; i=$((i + 1)); done; exec sleep 30"##;
		let mut child = tokio::process::Command::new("sh")
			.args(["-c", script])
			.stdout(std::process::Stdio::piped())
			.spawn()
			.expect("frame emitter spawn");
		let stdout = child.stdout.take().expect("stdout piped");
		let (tx, mut rx) = mpsc::channel(2);
		let probe = tx.clone();
		let reader = tokio::spawn(read_frames(stdout, tx));
		let deadline = Instant::now() + Duration::from_secs(5);
		while probe.capacity() > 0 {
			assert!(Instant::now() < deadline, "reader never filled the bounded queue");
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		assert!(!reader.is_finished(), "reader finished despite a full queue and a live pipe");
		for expected in 0..6 {
			let wanted = expected.to_string();
			let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
				.await
				.expect("frame arrives")
				.expect("channel open");
			match event {
				KernelEvent::Frame(frame) => {
					assert_eq!(frame.data.as_deref(), Some(wanted.as_str()), "frame order changed");
				},
				_ => panic!("unexpected non-frame event while expecting {wanted}"),
			}
		}
		child.start_kill().expect("kill emitter");
		let _ = child.wait().await;
		let closed = tokio::time::timeout(Duration::from_secs(5), rx.recv())
			.await
			.expect("closed arrives")
			.expect("channel open");
		assert!(matches!(closed, KernelEvent::Closed), "EOF did not close the stream");
		tokio::time::timeout(Duration::from_secs(5), reader)
			.await
			.expect("reader join hung")
			.expect("reader task");
	}

	/// Floods the protocol pipe past the bounded queue (reader parks on
	/// send), writes runner stderr (drain parks on read), then sleeps:
	/// shutdown must still kill the child, abort and join both tasks,
	/// and stay a prompt no-op on repeat/concurrent calls.
	#[cfg(unix)]
	#[tokio::test]
	async fn shutdown_aborts_reader_and_stderr_and_tolerates_repeats() {
		const FLOOD: &str = r##"printf 'runner-err\n' >&2; i=0; while [ $i -lt 1000 ]; do printf '{"type":"stdout","id":"x","data":"%s"}\n' "$i"; i=$((i + 1)); done; exec sleep 30"##;
		let kernel = Arc::new(
			Kernel::spawn_process(
				EvalLanguage::Py,
				&["sh".to_string(), "-c".to_string(), FLOOD.to_string()],
				Path::new("."),
				test_env(),
			)
			.expect("flood kernel spawn"),
		);
		let pid = kernel.pid().expect("kernel pid");
		let deadline = std::time::Instant::now() + Duration::from_secs(5);
		while !kernel.stderr_tail().contains("runner-err") {
			assert!(std::time::Instant::now() < deadline, "stderr drain never observed runner-err");
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		tokio::time::timeout(Duration::from_secs(10), kernel.shutdown())
			.await
			.expect("shutdown hung on a blocked reader or stderr drain");
		assert!(!kernel.is_alive(), "kernel was not retired");
		assert!(!pid_alive(pid), "flood kernel survived teardown");
		assert!(kernel.stderr_tail().contains("runner-err"), "stderr drain never ran");
		let reader_taken = kernel
			.reader
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.is_none();
		let drain_taken = kernel
			.stderr_drain
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.is_none();
		assert!(reader_taken, "reader task was not taken by shutdown");
		assert!(drain_taken, "stderr drain task was not taken by shutdown");
		let first = Arc::clone(&kernel);
		let second = Arc::clone(&kernel);
		tokio::time::timeout(Duration::from_secs(5), async move {
			tokio::join!(first.shutdown(), second.shutdown());
		})
		.await
		.expect("repeat/concurrent shutdown hung");
		let env = HashMap::new();
		let error = kernel
			.execute("ignored", KernelExecuteOptions {
				run_id:        "after-shutdown".to_string(),
				cwd:           Path::new("."),
				env:           &env,
				silent:        false,
				store_history: false,
				cancellation:  CancellationToken::new(),
				on_chunk:      None,
				on_display:    None,
			})
			.await
			.expect_err("execute after shutdown must fail deterministically");
		assert!(error.to_string().contains("not running"), "{error}");
	}

	/// Blocks until killed and ignores SIGINT, so only the startup deadline's
	/// escalation can end it.
	const FAKE_SILENT: &str = r#"trap '' INT
while :; do sleep 0.05; done"#;

	/// Consumes one payload, then exits cleanly: EOF with no deadline involved.
	const FAKE_EXIT_AFTER_REQUEST: &str = r#"read line
exit 0"#;

	/// Emits the protocol `started` frame, then hangs until killed.
	const FAKE_STARTED_THEN_SILENT: &str = r#"trap '' INT
while IFS= read -r line; do
  case "$line" in
    *'"id":"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"started","id":"%s"}\n' "$id"
      ;;
  esac
done"#;

	#[cfg(unix)]
	fn fake_kernel(script: &str) -> Kernel {
		let env = test_env();
		Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), script.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn")
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn startup_deadline_names_timeout_and_keeps_reason() {
		let mut kernel = fake_kernel(FAKE_SILENT);
		kernel.interrupt_grace = Duration::from_millis(200);
		let started = Instant::now();
		let error = kernel
			.run_startup(
				"init",
				"ignored",
				&HashMap::new(),
				Duration::from_millis(300),
				&CancellationToken::new(),
			)
			.await
			.expect_err("deadline expiry fails startup");
		let message = error.to_string();
		assert!(
			message.contains("init timed out after 300ms"),
			"deadline provenance missing: {message}"
		);
		assert!(message.contains("no runner frame"), "started-frame provenance missing: {message}");
		assert!(
			message.contains("exited unexpectedly"),
			"underlying EOF reason was dropped: {message}"
		);
		assert!(started.elapsed() < Duration::from_secs(3), "deadline path was unbounded");
		assert!(!kernel.is_alive(), "timed-out kernel survived");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn external_cancel_is_never_reported_as_deadline() {
		let mut kernel = fake_kernel(FAKE_SILENT);
		kernel.interrupt_grace = Duration::from_millis(200);
		let cancellation = CancellationToken::new();
		let trigger = cancellation.clone();
		tokio::spawn(async move {
			tokio::time::sleep(Duration::from_millis(100)).await;
			trigger.cancel();
		});
		let started = Instant::now();
		let error = kernel
			.run_startup("init", "ignored", &HashMap::new(), Duration::from_secs(60), &cancellation)
			.await
			.expect_err("caller cancellation fails startup");
		let message = error.to_string();
		assert!(
			!message.contains("timed out"),
			"external cancel was blamed on the deadline: {message}"
		);
		assert!(message.contains("init failed"), "startup label missing: {message}");
		assert!(started.elapsed() < Duration::from_secs(5), "cancel path was slow");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn early_exit_without_deadline_keeps_unexpected_eof_wording() {
		let kernel = fake_kernel(FAKE_EXIT_AFTER_REQUEST);
		let error = kernel
			.run_startup(
				"init",
				"ignored",
				&HashMap::new(),
				Duration::from_secs(60),
				&CancellationToken::new(),
			)
			.await
			.expect_err("early exit fails startup");
		let message = error.to_string();
		assert!(!message.contains("timed out"), "early exit was blamed on the deadline: {message}");
		assert!(message.contains("init failed"), "startup label missing: {message}");
		assert!(message.contains("exited unexpectedly"), "EOF wording changed: {message}");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn deadline_reports_that_the_runner_had_started() {
		let mut kernel = fake_kernel(FAKE_STARTED_THEN_SILENT);
		kernel.interrupt_grace = Duration::from_millis(200);
		let error = kernel
			.run_startup(
				"init",
				"ignored",
				&HashMap::new(),
				Duration::from_secs(1),
				&CancellationToken::new(),
			)
			.await
			.expect_err("deadline expiry fails startup");
		let message = error.to_string();
		assert!(message.contains("timed out after 1s"), "{message}");
		assert!(message.contains("runner started"), "started frame was not observed: {message}");
		assert!(!message.contains("no runner frame"), "{message}");
	}

	#[test]
	fn startup_failure_appends_stderr_once_and_keeps_io_kind() {
		let message =
			startup_failure("init", "Python kernel exited unexpectedly: boom", "boom\n", None, false);
		assert_eq!(message.matches("boom").count(), 1, "stderr was duplicated: {message}");
		let message = startup_failure(
			"init",
			"write failed",
			"trace\n",
			Some(Duration::from_millis(300)),
			false,
		);
		assert!(
			message.starts_with("init timed out after 300ms (no runner frame): write failed"),
			"{message}"
		);
		assert!(message.ends_with("\ntrace"), "{message}");
		let error = startup_error(
			"init",
			EvalError::Io(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "boom")),
			"trace\n",
			None,
			false,
		);
		assert!(matches!(&error, EvalError::Io(io) if io.kind() == std::io::ErrorKind::BrokenPipe));
		let text = error.to_string();
		assert!(text.contains("init failed: boom") && text.contains("trace"), "{text}");
	}

	#[test]
	fn extra_env_merges_over_runtime_env_and_pins_python() {
		let runtime: HashMap<String, String> = HashMap::from([
			("PATH".to_string(), "/bin".to_string()),
			("ARAGENT_TEST_EXTRA".to_string(), "runtime".to_string()),
		]);
		let extra: HashMap<String, String> =
			HashMap::from([("ARAGENT_TEST_EXTRA".to_string(), "extra".to_string())]);
		let env = build_child_env(&runtime, &extra);
		// extra_env wins over any runtime copy: it is the host's
		// explicit propagation channel.
		assert_eq!(env.get("ARAGENT_TEST_EXTRA").map(String::as_str), Some("extra"));
		assert_eq!(env.get("PATH").map(String::as_str), Some("/bin"));
		assert_eq!(env.get("PYTHONUNBUFFERED").map(String::as_str), Some("1"));
	}

	/// Echoes `$ARAGENT_TEST_EXTRA` from the child process env back as
	/// a stdout frame, so the test observes the env the child really got.
	/// Builtins only (no `sed`): the spawned env carries no `PATH`, so
	/// external commands would not resolve.
	const FAKE_ENV_ECHO: &str = r#"trap '' INT
while IFS= read -r line; do
  case "$line" in
    *'"id":"'*)
      rest=${line#*'"id":"'}
      id=${rest%%'"'*}
      printf '{"type":"stdout","id":"%s","data":"extra=%s secret=%s"}\n' "$id" "$ARAGENT_TEST_EXTRA" "${OPENAI_API_KEY:-unset}"
      printf '{"type":"done","id":"%s","status":"ok"}\n' "$id"
      ;;
  esac
done"#;

	#[cfg(unix)]
	#[tokio::test]
	async fn extra_env_reaches_child_process_env() {
		let runtime: HashMap<String, String> = HashMap::new();
		let extra: HashMap<String, String> =
			HashMap::from([("ARAGENT_TEST_EXTRA".to_string(), "extra-value".to_string())]);
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_ENV_ECHO.to_string()],
			Path::new("."),
			build_child_env(&runtime, &extra),
		)
		.expect("fake kernel spawn");
		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-env".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  CancellationToken::new(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute")
		};
		assert_eq!(result.status, KernelStatus::Ok, "{result:?}");
		assert!(sink.contains("extra=extra-value"), "extra_env did not reach the child: {sink:?}");
		// env_clear semantics: host secrets never cross unless the
		// merged map carries them; the map built here does not.
		assert!(sink.contains("secret=unset"), "unmerged env leaked to child: {sink:?}");
		kernel.shutdown().await;
	}

	fn probe_temp_dir() -> PathBuf {
		let dir =
			std::env::temp_dir().join(format!("omp-eval-kernel-probe-{}", util::random_token()));
		std::fs::create_dir_all(&dir).expect("probe temp dir");
		dir
	}

	/// The startup payload env is what the runner applies before cell
	/// code runs: with the merged env a managed key is visible in the
	/// child during startup (prelude time); with an empty payload the
	/// runner strips the managed key, which the control run observes.
	#[tokio::test]
	async fn startup_payload_env_reaches_runner_before_prelude() {
		let Some(python) = crate::shell::resolve_python3() else {
			return;
		};
		let dir = probe_temp_dir();
		let marker = dir.join("startup-env.txt");
		let script =
			languages::stage_runner(EvalLanguage::Py, &python, Some(&dir)).expect("stage runner");
		let argv = languages::argv(EvalLanguage::Py, &python, &script);
		let merged = build_child_env(
			&HashMap::new(),
			&HashMap::from([(
				"PI_SESSION_FILE".to_string(),
				"/tmp/aragent-session.jsonl".to_string(),
			)]),
		);
		let kernel = Kernel::spawn_process(EvalLanguage::Py, &argv, &dir, merged.clone())
			.expect("python kernel spawn");
		let probe = format!(
			"import os\nopen({:?}, 'w').write(os.environ.get('PI_SESSION_FILE', 'MISSING'))",
			marker.display().to_string()
		);
		kernel
			.run_startup("probe", &probe, &merged, Duration::from_secs(10), &CancellationToken::new())
			.await
			.expect("startup probe with merged env");
		assert_eq!(
			std::fs::read_to_string(&marker).expect("startup marker"),
			"/tmp/aragent-session.jsonl",
			"managed key was not visible during startup execution"
		);
		kernel
			.run_startup(
				"probe-empty",
				&probe,
				&HashMap::new(),
				Duration::from_secs(10),
				&CancellationToken::new(),
			)
			.await
			.expect("startup probe with empty env");
		assert_eq!(
			std::fs::read_to_string(&marker).expect("startup marker"),
			"MISSING",
			"control run: empty startup payload env must strip the managed key"
		);
		kernel.shutdown().await;
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn escalation_guard_drop_flags_done_and_cancels_pending_sigkill() {
		let done = Arc::new(AtomicBool::new(false));
		let guard = spawn_escalation(None, Arc::clone(&done), Duration::from_secs(60));
		assert!(!done.load(Ordering::SeqCst));
		drop(guard);
		assert!(done.load(Ordering::SeqCst), "guard drop must flag done");
	}

	/// `PR_SET_PDEATHSIG` fires when the creating *thread* dies, and
	/// Tokio blocking threads exit after ~10s idle. The kernel is
	/// spawned from the async task (a long-lived runtime worker) —
	/// never from `spawn_blocking` — so churning the blocking pool and
	/// idling past its keep-alive must not kill it: it stays alive and
	/// still executes a cell afterwards.
	#[cfg(all(unix, target_os = "linux"))]
	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn kernel_survives_blocking_pool_idle_past_keep_alive() {
		let env = test_env();
		let mut kernel = Kernel::spawn_process(
			EvalLanguage::Py,
			&["sh".to_string(), "-c".to_string(), FAKE_WIRE_RAW.to_string()],
			Path::new("."),
			env,
		)
		.expect("fake kernel spawn");
		let pid = kernel.pid().expect("kernel pid");

		// Churn the blocking pool with a compute task spawned from this
		// tokio task, then idle past the 10s blocking-thread keep-alive.
		tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(200)))
			.await
			.expect("blocking compute task");
		tokio::time::sleep(Duration::from_secs(11)).await;

		assert!(kernel.is_alive(), "kernel died when an idle blocking thread exited");
		assert!(pid_alive(pid), "kernel pid {pid} gone after blocking-pool idle");

		let mut sink = String::new();
		let env = HashMap::new();
		let result = {
			let on_chunk = |chunk: &str| sink.push_str(chunk);
			kernel
				.execute("ignored", KernelExecuteOptions {
					run_id:        "run-survive".to_string(),
					cwd:           Path::new("."),
					env:           &env,
					silent:        false,
					store_history: false,
					cancellation:  CancellationToken::new(),
					on_chunk:      Some(Box::new(on_chunk)),
					on_display:    None,
				})
				.await
				.expect("execute after blocking-pool idle")
		};
		assert_eq!(result.status, KernelStatus::Ok, "{result:?}");
		assert!(sink.contains("garbage-line"), "kernel stopped answering: {sink:?}");
		kernel.shutdown().await;
	}

	/// Signal-0 existence probe: after the reap the pid is gone.
	#[cfg(unix)]
	fn pid_alive(pid: u32) -> bool {
		// SAFETY: signal 0 delivers nothing; it only asks whether the pid exists.
		unsafe { libc::kill(pid as i32, 0) == 0 }
	}
}
