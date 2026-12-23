//! RPC mode: the NDJSON command loop, turn pump and event-to-frame bridge.
//!
//! The transport is line-oriented and serial: one command is handled at a time,
//! while bash runs in the background (so `abort_bash` can overtake it) and turns
//! are pumped by a dedicated thread that continues with queued messages. All
//! stdout writes go through one [`Output`] writer, so frames from the command
//! loop, the turn pump and the extension-UI roundtrip keep their order.

use std::{
	os::unix::process::CommandExt,
	path::Path,
	process::{Command, Stdio},
	sync::{Arc, Mutex, MutexGuard, atomic::{AtomicBool, AtomicU64, Ordering}},
	thread,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use pi_agent::CancellationToken;
use serde_json::{json, Value};

use crate::{
	agent::{Event as AgentEvent, RunRequest},
	deadline::{self, Deadline},
	session::canonical_stop_reason,
};

use super::{
	auth::{AuthBridge, LOGIN_IN_PROGRESS},
	event_wire,
	frame::{MAX_RPC_FRAME_BYTES, MAX_RPC_REASSEMBLED_BYTES},
	host_tools::HostToolBridge,
	host_uris::{self, HostUriBridge},
	input::{ExtensionUiBridge, Inbound, Output, RpcInput, ShutdownCoordinator},
	messages::{self, MessageSnapshot},
	session::{
		AUTO_SUMMARY_ACTION, ActiveTurn, FrameSink, PreparedTurn, Prerequisite, QueueKind,
		RpcLaunch, RpcSession, SteeringMessage, TurnAdvance, TurnInput, TurnOutcome,
	},
	subagents::{self, SubagentRegistry},
	types::{
		InterruptMode, RpcCommand, RpcControlFrame, RpcQueueName, RpcResponse,
		SUPPORTED_PROTOCOL_VERSIONS, StreamingBehavior, SubagentSubscriptionLevel,
	},
};

use pi_agent::{
	StreamBlockKind, supervisor::SubagentObserver, tools::internal_urls::InternalUrlRouter,
};

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.unwrap_or_default()
		.as_millis() as u64
}

/// Response data for `negotiate_protocol`, or the rejection message for a
/// version this build cannot serve. The writer flips its encoder once the
/// success response is written.
fn negotiate_protocol_data(protocol_version: i64) -> std::result::Result<Value, String> {
	u8::try_from(protocol_version)
		.ok()
		.filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(version))
		.map_or_else(
			|| Err(format!("Unsupported protocol version: {protocol_version}")),
			|version| Ok(json!({ "protocolVersion": version })),
		)
}

/// TS `tool_execution_end` carries one result payload plus `isError`; it has no
/// separate error string. The native event synthesizes `error` from the same
/// result text, so emitting both would duplicate it on the wire. Keep a
/// genuinely distinct error as one extra line, drop a redundant one.
fn tool_end_text(result: &str, error: Option<&str>) -> String {
	let Some(error) = error.filter(|error| !error.is_empty()) else {
		return result.to_string();
	};
	if result.is_empty() {
		return error.to_string();
	}
	if result == error {
		return result.to_string();
	}
	format!("{result}\n{error}")
}

/// Fallback metadata for frames that carry no provider identity themselves.
#[derive(Debug, Clone, Default)]
struct Meta {
	api:      Option<String>,
	provider: Option<String>,
	model:    Option<String>,
}

/// Translates runner events into the wire event stream, preserving upstream
/// order: `message_start`, `message_update`*, `message_end`, `tool_execution_*`,
/// `turn_end`.
#[derive(Default)]
struct EventFrames {
	/// Streamed content blocks in first-occurrence order (TS
	/// `AssistantMessage.content`): a kind flip opens a new block, so the
	/// snapshot order matches the finalized message for any provider order.
	blocks:        Vec<(StreamBlockKind, String)>,
	turn_open:     bool,
	/// Whether an assistant `message_end` already reached the host. A retry
	/// after that frame would deliver a second end for the same prompt.
	message_ended: bool,
	/// Whether any tool frame was emitted. Tool frames are replay-unsafe for the
	/// same reason committed text is: nothing on the wire retracts them.
	saw_tool:           bool,
	message_started_at: Option<Instant>,
}

impl EventFrames {
	/// Append a delta, opening a new block when the kind flips.
	fn append(&mut self, kind: StreamBlockKind, delta: &str) {
		match self.blocks.last_mut() {
			Some((current, text)) if *current == kind => text.push_str(delta),
			_ => self.blocks.push((kind, delta.to_string())),
		}
	}

	/// Streamed answer text across all text blocks.
	fn text(&self) -> String {
		self
			.blocks
			.iter()
			.filter(|(kind, _)| *kind == StreamBlockKind::Text)
			.map(|(_, text)| text.as_str())
			.collect()
	}

	/// Current streamed content in block order; reasoning and answer never merge.
	fn content_blocks(&self) -> Vec<Value> {
		self
			.blocks
			.iter()
			.map(|(kind, text)| match kind {
				StreamBlockKind::Thinking => json!({ "type": "thinking", "thinking": text }),
				StreamBlockKind::Text => json!({ "type": "text", "text": text }),
				StreamBlockKind::Redacted => json!({ "type": "redactedThinking", "data": text }),
			})
			.collect()
	}

	/// Upstream `#hasReplayUnsafeOutput` veto: a retry re-streams the turn from
	/// `message_start`, so it is only safe while nothing user-visible was
	/// emitted. Whitespace-only deltas stay replayable (thinking-only partials),
	/// matching `turn-recovery.ts`.
	fn replay_safe(&self) -> bool {
		self.text().trim().is_empty() && !self.saw_tool
	}
}

impl EventFrames {
	fn emit(
		&mut self,
		event: &AgentEvent,
		sink: &dyn FrameSink,
		meta: &Meta,
		session: &mut RpcSession,
	) {
		match event {
			AgentEvent::MessageStart { role } => {
				if role != "assistant" {
					return;
				}
				// A new assistant message opens a new content list (TS new
				// `output.content`), so a retried stream cannot inherit stale blocks.
				self.blocks.clear();
				self.message_started_at.get_or_insert_with(Instant::now);
				if !self.turn_open {
					// Client visibility for a recovered interrupted stream:
					// metadata only (length + short preview), never executable
					// content. The fragment is surfaced for visibility only and
					// is NOT delivered to the model; the host already owns the
					// session database, so no new secret crosses the wire.
					// Absent stays omitted so older hosts keep parsing.
					let mut frame = json!({ "type": "turn_start" });
					if let Some(fragment) = session.interrupted_fragment.as_deref() {
						let preview: String = fragment.chars().take(240).collect();
						frame["recoveredFragment"] = json!({
							"chars": fragment.chars().count(),
							"preview": preview,
							"note": "interrupted assistant fragment recovered from the durable draft; surfaced for visibility only, not delivered to the model, not replayed, no tool calls",
						});
					}
					sink.send(frame);
					self.turn_open = true;
				}
				sink.send(json!({
					"type": "message_start",
					"message": {
						"role": "assistant",
						"content": [],
						"timestamp": now_ms(),
					},
				}));
			},
			AgentEvent::MessageUpdate { delta } => {
				self.append(StreamBlockKind::Text, delta);
				sink.send(json!({
					"type": "message_update",
					"message": {
						"role": "assistant",
						"content": self.content_blocks(),
						"timestamp": now_ms(),
					},
					"assistantMessageEvent": { "type": "text_delta", "delta": delta },
				}));
			},
			AgentEvent::ThinkingUpdate { delta } => {
				self.append(StreamBlockKind::Thinking, delta);
				sink.send(json!({
					"type": "message_update",
					"message": {
						"role": "assistant",
						"content": self.content_blocks(),
						"timestamp": now_ms(),
					},
					"assistantMessageEvent": { "type": "thinking_delta", "delta": delta },
				}));
			},
			AgentEvent::MessageEnd { message, stop_reason, api, provider, model } => {
				self.message_ended = true;
				let usage = crate::session::reported_usage(message);
				let elapsed = self.message_started_at.take().map(|started| started.elapsed());
				let duration_ms = elapsed
					.map(|value| value.as_millis() as u64)
					.filter(|ms| *ms > 0);
				let tokens_per_second = elapsed.and_then(|value| {
					let output = usage.as_ref().map(|item| item.output).unwrap_or(0);
					let secs = value.as_secs_f64();
					(output > 0 && secs > 0.0).then(|| (output as f64 / secs * 10.0).round() / 10.0)
				});
				session.tokens_per_second = tokens_per_second;
				let mut wire_message = json!({
					"role": "assistant",
					"content": self.content_blocks(),
					"api": api.as_deref().or(meta.api.as_deref()),
					"provider": provider.as_deref().or(meta.provider.as_deref()),
					"model": model.as_deref().or(meta.model.as_deref()),
					"stopReason": stop_reason.as_deref().map(canonical_stop_reason),
					"usage": usage,
					"timestamp": now_ms(),
				});
				if let Some(ms) = duration_ms {
					wire_message["durationMs"] = json!(ms);
				}
				if let Some(tps) = tokens_per_second {
					wire_message["tokensPerSecond"] = json!(tps);
				}
				sink.send(json!({
					"type": "message_end",
					"message": wire_message,
				}));
			},
			AgentEvent::ToolStart { id, tool, args } => {
				self.saw_tool = true;
				sink.send(event_wire::tool_start(&id, &tool, &args));
			},
			AgentEvent::ToolUpdate { id, tool, args, partial } => {
				sink.send(event_wire::tool_update(&id, &tool, &args, &partial));
			},
			AgentEvent::ToolEnd { id, tool, result, error, images, details } => {
				self.saw_tool = true;
				let is_error = error.is_some();
				let content = tool_end_text(result.as_str(), error.as_deref());
				sink.send(event_wire::tool_end(
					&id,
					&tool,
					&content,
					&images,
					details.as_ref(),
					is_error,
				));
				self.message_started_at = Some(Instant::now());
			},
			AgentEvent::TurnEnd { tool_results, .. } => {
				let (message, results) = session.last_turn_wire(tool_results.len());
				sink.send(json!({
					"type": "turn_end",
					"message": message.unwrap_or(Value::Null),
					"toolResults": results,
				}));
				self.blocks.clear();
				self.turn_open = false;
			},
			// TS `emitInputMessages`: an accepted steering message reaches the host
			// as a normal user-message pair, so "accepted into the queue" and
			// "actually injected" are distinguishable from the wire alone.
			AgentEvent::UserSteer { parts } => {
				for frame in event_wire::user_message_pair(parts, event_wire::now_ms()) {
					sink.send(frame);
				}
			},
			AgentEvent::AgentEnd { .. } => {},
		}
	}
}

/// `bash` result payload, matching `BashResult` field-for-field.
fn bash_payload(result: &BashResult, excluded_from_context: bool) -> Value {
	let mut value = json!({
		"output": result.output,
		"cancelled": result.cancelled,
		"truncated": result.truncated,
		"totalLines": result.total_lines,
		"totalBytes": result.total_bytes,
		"outputLines": result.output_lines,
		"outputBytes": result.output_bytes,
		"excludedFromContext": excluded_from_context,
	});
	if let Some(code) = result.exit_code {
		value["exitCode"] = json!(code);
	}
	value
}

/// One finished `bash` run. `output` is the combined stream in arrival order.
struct BashResult {
	output:       String,
	exit_code:    Option<i32>,
	cancelled:    bool,
	truncated:    bool,
	total_lines:  usize,
	total_bytes:  usize,
	output_lines: usize,
	output_bytes: usize,
}

fn count_lines(text: &str) -> usize {
	if text.is_empty() {
		return 0;
	}
	text.lines().count() + usize::from(text.ends_with('\n'))
}

const MAX_BASH_OUTPUT_BYTES: usize = 1024 * 1024;

struct BashCapture {
	kept:        Vec<u8>,
	total_bytes: usize,
	total_lines: usize,
	truncated:   bool,
}

fn read_capped(mut stdout: std::process::ChildStdout) -> BashCapture {
	use std::io::Read;
	let mut kept = Vec::new();
	let mut total_bytes = 0usize;
	let mut newlines = 0usize;
	let mut last_newline = true;
	let mut chunk = [0u8; 8192];
	loop {
		let read = match stdout.read(&mut chunk) {
			Ok(0) => break,
			Ok(read) => read,
			Err(_) => break,
		};
		total_bytes += read;
		for byte in &chunk[..read] {
			if *byte == b'\n' {
				newlines += 1;
				last_newline = true;
			} else {
				last_newline = false;
			}
		}
		if kept.len() < MAX_BASH_OUTPUT_BYTES {
			let room = MAX_BASH_OUTPUT_BYTES - kept.len();
			kept.extend_from_slice(&chunk[..read.min(room)]);
		}
	}
	let total_lines = newlines + usize::from(!last_newline && total_bytes > 0);
	BashCapture {
		truncated: total_bytes > kept.len(),
		kept,
		total_bytes,
		total_lines,
	}
}

/// Run a shell command, killing it when the token is cancelled.
fn exec_bash(command: &str, cwd: &Path, token: &CancellationToken) -> BashResult {
	let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_string());
	// `{ ... } 2>&1` merges stderr into the same pipe, so ordering is preserved
	// without a second reader thread.
	let script = format!("{{ {command}\n}} 2>&1");
	let mut child = match Command::new(&shell)
		.arg("-c")
		.arg(script)
		.current_dir(cwd)
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		// Own process group so `abort_bash` kills the whole pipeline, not just
		// the shell that `Command::kill` reaches.
		.process_group(0)
		.spawn()
	{
		Ok(child) => child,
		Err(err) => {
			let message = format!("cannot start {shell}: {err}");
			return BashResult {
				output: message.clone(),
				exit_code: None,
				cancelled: false,
				truncated: false,
				total_lines: 1,
				total_bytes: message.len(),
				output_lines: 1,
				output_bytes: message.len(),
			};
		},
	};
	let child_pid = child.id();
	let stdout = child.stdout.take();
	let reader = stdout.map(|stdout| thread::spawn(move || read_capped(stdout)));
	let mut cancelled = false;
	let status = loop {
		match child.try_wait() {
			Ok(Some(status)) => break Some(status),
			Ok(None) => {},
			Err(_) => break None,
		}
		if token.is_cancelled() {
			cancelled = true;
			// Targets the group created by `process_group(0)`; the shared
			// primitive also refuses the harness's own process group.
			if let Ok(pgid) = i32::try_from(child_pid) {
				let _ = pi_agent::kill_process_group(pgid, pi_agent::KILL_SIGNAL);
			}
			let _ = child.kill();
			break child.wait().ok();
		}
		thread::sleep(Duration::from_millis(15));
	};
	let capture = reader
		.and_then(|handle| handle.join().ok())
		.unwrap_or(BashCapture {
			kept:        Vec::new(),
			total_bytes: 0,
			total_lines: 0,
			truncated:   false,
		});
	let output = String::from_utf8_lossy(&capture.kept).into_owned();
	BashResult {
		output_lines: count_lines(&output),
		output_bytes: capture.kept.len(),
		total_lines: capture.total_lines,
		total_bytes: capture.total_bytes,
		truncated: capture.truncated,
		output,
		exit_code: status.and_then(|status| status.code()),
		cancelled,
	}
}

/// One authoritative admission surface: liveness, cancellation token,
/// shutdown, generation and an `abort_and_prompt` replacement.
///
/// A single mutex (never separate atomics) so the command thread's admission
/// decisions and the worker's boundary commit cannot interleave: a replacement
/// can never appear after EOF, never be lost to a later abort, and a new turn
/// can never take a token that a stale abort is about to cancel.
#[derive(Default)]
struct RunState {
	/// Sticky shutdown: set at EOF/read error, never cleared.
	closed:      bool,
	/// Cancels the live turn and its queued drain.
	aborted:     bool,
	/// A run is live: a turn executes, or queued work may still run. This is the
	/// only admission source for commands (`stream`).
	running:     bool,
	/// Bumped by every `begin_run`; a worker only acts while its own generation
	/// still owns the run.
	generation:  u64,
	/// Cancellation token of the turn currently executing.
	token:       Option<CancellationToken>,
	/// Explicit replacement installed by `abort_and_prompt`.
	replacement: Option<TurnInput>,
}

/// What the run does at a turn boundary.
enum Boundary {
	/// Run this queued turn.
	Turn(TurnInput),
	/// Run this input instead; the cancelled queue dies with the old run.
	Replacement(TurnInput),
	/// The run is over: `agent_end` was already emitted by the same critical
	/// section that closed admission.
	End,
	/// A newer run owns the transport: emit nothing and touch nothing (an old
	/// worker must not clear the queue of the run that replaced it).
	Superseded,
}

#[derive(Default)]
struct RunControl {
	state: Mutex<RunState>,
}

impl RunControl {
	fn lock(&self) -> MutexGuard<'_, RunState> {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn aborted(&self) -> bool {
		self.lock().aborted
	}

	fn closed(&self) -> bool {
		self.lock().closed
	}

	/// Admission: is a run live? The only source commands route on.
	fn stream(&self) -> bool {
		self.lock().running
	}

	/// Reserve a new run. Refuses after shutdown, so a command that arrives at or
	/// after EOF never resurrects the transport.
	fn begin_run(&self) -> Result<u64, ()> {
		let (generation, stale) = {
			let mut state = self.lock();
			if state.closed {
				return Err(());
			}
			state.generation = state.generation.wrapping_add(1);
			state.running = true;
			state.aborted = false;
			state.replacement = None;
			(state.generation, state.token.take())
		};
		if let Some(token) = stale {
			token.cancel();
		}
		Ok(generation)
	}

	/// Install the current turn's token for the run `generation` owns. A stale
	/// offer (superseded run, aborted or closed) is cancelled instead of adopted,
	/// so an abort can never be lost to a late install.
	fn install_token(&self, generation: u64, token: CancellationToken) -> bool {
		let accepted = {
			let mut state = self.lock();
			let live = state.generation == generation
				&& state.running
				&& !state.closed
				&& !state.aborted;
			if live {
				state.token = Some(token.clone());
			}
			live
		};
		if !accepted {
			token.cancel();
		}
		accepted
	}

	/// Release a run whose first turn never started (an invalid prompt or image
	/// rejected during preparation). Only the owning generation is released: a
	/// newer run or a shutdown is never disturbed, so a failed command cannot
	/// leave a phantom live run that blocks the next prompt.
	fn abandon_run(&self, generation: u64) -> bool {
		let token = {
			let mut state = self.lock();
			if state.closed || state.generation != generation || !state.running {
				return false;
			}
			state.running = false;
			state.aborted = false;
			state.replacement = None;
			state.token.take()
		};
		if let Some(token) = token {
			token.cancel();
		}
		true
	}

	/// Plain abort: cancel the live turn and drop everything pending with it.
	/// Returns whether a run was live. The token is captured here, so the caller
	/// must not cancel anything afterwards (a replacement may already own a new
	/// scope).
	fn abort(&self) -> bool {
		let token = {
			let mut state = self.lock();
			if !state.running {
				return false;
			}
			state.aborted = true;
			state.replacement = None;
			state.token.take()
		};
		if let Some(token) = token {
			token.cancel();
		}
		true
	}

	/// `abort_and_prompt`: retire the current token and make `input` the next
	/// thing this run executes, in one critical section. `Err(input)` means no run
	/// is live, so the caller starts a fresh one instead of losing the prompt.
	fn replace(&self, input: TurnInput) -> Result<(), TurnInput> {
		let token = {
			let mut state = self.lock();
			if !state.running || state.closed {
				return Err(input);
			}
			state.aborted = true;
			state.replacement = Some(input);
			state.token.take()
		};
		if let Some(token) = token {
			token.cancel();
		}
		Ok(())
	}

	/// Queue a follow-up only while the run is live, in one critical section with
	/// the drain that consumes the queue: an acknowledged follow-up can therefore
	/// never fall between `next_queued` and the boundary commit.
	fn admit_follow_up(
		&self,
		input: TurnInput,
		queue: impl FnOnce(TurnInput),
	) -> Result<(), TurnInput> {
		let state = self.lock();
		if !state.running || state.closed || state.aborted {
			return Err(input);
		}
		queue(input);
		Ok(())
	}

	/// Sticky shutdown: outranks any replacement and is never cleared.
	fn close(&self) {
		let token = {
			let mut state = self.lock();
			state.closed = true;
			state.aborted = true;
			state.running = false;
			state.replacement = None;
			state.token.take()
		};
		if let Some(token) = token {
			token.cancel();
		}
	}

	/// Turn boundary commit. The drain, the terminal `agent_end` and the queue
	/// clear all run inside this critical section, so: a queued follow-up cannot
	/// slip past the drain, a replacement published before the commit is executed,
	/// the cancelled queue is gone *before* admission reopens (a follow-up admitted
	/// after `running = false` can never be wiped by the worker that just ended),
	/// and a later command is admitted as a fresh run instead of vanishing into a
	/// dead worker.
	///
	/// `clear_queue` receives the state from inside this lock: callers read
	/// `running` there instead of calling a `RunControl` accessor, which would
	/// re-lock the same mutex and deadlock.
	fn boundary(
		&self,
		generation: u64,
		drain: impl FnOnce() -> Option<TurnInput>,
		emit_end: impl FnOnce(),
		clear_queue: impl FnOnce(&RunState),
	) -> Boundary {
		let mut state = self.lock();
		if state.generation != generation {
			// A newer run owns the transport: this worker emits nothing and
			// releases nothing.
			return Boundary::Superseded;
		}
		let end = |state: &mut RunState| {
			state.running = false;
			state.token = None;
			state.replacement = None;
		};
		if state.closed {
			emit_end();
			clear_queue(&state);
			end(&mut state);
			return Boundary::End;
		}
		if let Some(input) = state.replacement.take() {
			// The aborted run's queued follow-ups die with it, before admission
			// reopens.
			clear_queue(&state);
			state.aborted = false;
			return Boundary::Replacement(input);
		}
		if state.aborted {
			emit_end();
			clear_queue(&state);
			end(&mut state);
			return Boundary::End;
		}
		match drain() {
			Some(input) => Boundary::Turn(input),
			None => {
				emit_end();
				clear_queue(&state);
				end(&mut state);
				Boundary::End
			},
		}
	}
}

/// Client id used by the stdin/stdout transport.
pub const RPC_STDIO_CLIENT: &str = "rpc-stdio";

/// The stdio transport: NDJSON frames in, frames out through [`Output`].
///
/// All session state and dispatch live in [`RpcHost`]; this wrapper only wires
/// the process streams to it, so an in-process transport gets the same command
/// table, frame ceilings and shutdown semantics.
pub struct RpcMode;

impl RpcMode {
	/// Announce the transport bounds, open the session and drive stdin until
	/// EOF.
	///
	/// The `ready` frame is written by [`RpcHost::start`], through the same
	/// [`Output`] writer as every later frame, so a caller must never write to
	/// stdout itself: two writers would race the negotiated protocol state and
	/// frame order.
	pub fn run(
		launch: RpcLaunch,
		mut reader: impl std::io::BufRead,
		writer: impl std::io::Write + Send + 'static,
	) -> crate::Result<()> {
		let output = Arc::new(Output::spawn(writer));
		let sink: Arc<dyn FrameSink> = output.clone();
		let mut host = RpcHost::start(launch, sink, RPC_STDIO_CLIENT)?;
		let read_error = {
			let mut input = RpcInput::new(&mut reader);
			loop {
				match input.next() {
					Ok(None) => break None,
					// Upstream logs a malformed line and keeps reading.
					Ok(Some(Err(error))) => eprintln!("warning: {error}"),
					Ok(Some(Ok(inbound))) => {
						// The stdio id is claimed at start; a rejection is impossible.
						let _ = host.handle_inbound(RPC_STDIO_CLIENT, inbound);
					},
					Err(error) => break Some(error),
				}
			}
		};
		host.finish();
		let flush_error = output.finish();
		read_error
			.map(|error| crate::Error::new(format!("RPC input read failed: {error}")))
			.or_else(|| flush_error.map(crate::Error::new))
			.map_or(Ok(()), Err)
	}
}

/// One controlling client per session (D56).
#[derive(Default)]
struct ClientClaim {
	owner: Option<String>,
}

struct AdvisorPump {
	stop:   Arc<AtomicBool>,
	handle: Option<thread::JoinHandle<()>>,
}

/// Transport-neutral RPC pump: the session, credential store, approval/ask
/// bridge, turn control and every command. No stdin, stdout or JNI knowledge.
///
/// In-process transports call [`RpcHost::send_command`] with JSON frames and
/// receive events on the [`FrameSink`] they supplied at start; [`RpcMode`]
/// does exactly that with stdin lines.
pub struct RpcHost {
	session:  Arc<Mutex<RpcSession>>,
	/// Process credential store: provider list, login and the resolver the
	/// session resolves every request key through.
	auth:     Arc<AuthBridge>,
	sink:     Arc<dyn FrameSink>,
	active:   Arc<ActiveTurn>,
	ui:       Arc<ExtensionUiBridge>,
	shutdown: ShutdownCoordinator,
	/// Shutdown, abort and replacement as one locked state.
	control:  Arc<RunControl>,
	/// Bumped by session/branch transitions and new turns; an in-flight bash
	/// result is only recorded while its captured epoch still matches.
	bash_epoch: Arc<AtomicU64>,
	registry: Arc<SubagentRegistry>,
	/// Supervisor-agnostic handle handed to the runner through
	/// `RunRequest.subagent_observer`; the runner subscribes it once per
	/// supervisor. Forwards nothing after the registry is detached on close.
	observer: Arc<dyn SubagentObserver>,
	client:   Mutex<ClientClaim>,
	advisor:  AdvisorPump,
}

impl RpcHost {
	/// Open the session and announce the transport bounds. `client_id` becomes
	/// the single controlling client; a later attach from another id is refused
	/// by [`Self::claim_client`] (D56).
	pub fn start(
		launch: RpcLaunch,
		sink: Arc<dyn FrameSink>,
		client_id: impl Into<String>,
	) -> crate::Result<Self> {
		// The extension-UI bridge exists before the approval surface, so every
		// permission prompt is an `extension_ui_request` answered by the host
		// instead of a read of the process terminal.
		let ui = Arc::new(ExtensionUiBridge::new(Arc::clone(&sink)));
		// The credential store is opened before the session and before `ready`:
		// a missing, unreadable or unmigratable `agent.db` is a real startup
		// failure, never a degraded mode that silently resolves another key. A
		// fresh database is created here and opens with zero rows.
		let auth = Arc::new(
			AuthBridge::open(launch.agent_db.clone(), Arc::clone(&sink), Arc::clone(&ui))
				.map_err(|error| crate::Error::with_source("auth database unavailable", error))?,
		);
		let approval_input: crate::approve::ApprovalInput = Arc::new(Mutex::new(Box::new(
			super::input::RpcApprovalInput::new(Arc::clone(&ui), None),
		)));
		let mut approvals = crate::approve::Approvals::new(
			launch.approval_mode,
			launch.allow.iter().cloned(),
		)
		.with_bash_policy(launch.config.bash_policy())
		.with_router_state_dir(launch.config.router_state_dir.clone())
		.with_agent_db(Some(launch.agent_db.clone()))
		.with_sessions_root(launch.store_options.dir.clone())
		.with_home(std::env::var_os("HOME").map(std::path::PathBuf::from))
		.with_path_cwd(Some(launch.cwd.clone()))
		.with_input(Some(approval_input));
		approvals.set_ask(Some(Arc::new(super::input::RpcAskChannel::new(
			Arc::clone(&ui),
		))));
		let host_tools = Arc::new(HostToolBridge::new(Arc::clone(&sink)));
		let host_uris = Arc::new(HostUriBridge::new(Arc::clone(&sink)));
		// One router for the whole session: the bridge mounts the host schemes it
		// validated, and the runner resolves them through the same handle.
		// D20: `ssh://` project config follows a live trust verdict per cwd.
		let internal_urls = Arc::new(InternalUrlRouter::with_ssh_trust_policy(Arc::new(
			crate::trust::workspace_is_trusted,
		)));
		host_uris.bind(Arc::clone(&internal_urls));
		let registry = Arc::new(SubagentRegistry::new());
		let observer = registry.observer(Arc::clone(&sink));
		let mut session = RpcSession::open(
			launch,
			approvals,
			host_tools,
			host_uris,
			internal_urls,
			Arc::clone(&observer),
			auth.resolver(),
		)?;
		let (wake_tx, wake_rx) = std::sync::mpsc::channel();
		session.set_advisor_wake(wake_tx);
		let session = Arc::new(Mutex::new(session));
		sink.send(super::types::ready_frame(
			MAX_RPC_FRAME_BYTES,
			MAX_RPC_REASSEMBLED_BYTES,
		));
		let stop = Arc::new(AtomicBool::new(false));
		let pump_stop = Arc::clone(&stop);
		let pump_session = Arc::clone(&session);
		let pump_sink = Arc::clone(&sink);
		let pump = thread::Builder::new()
			.name("omp-rpc-advisor".to_string())
			.spawn(move || {
				loop {
					match wake_rx.recv_timeout(Duration::from_millis(250)) {
						Ok(()) => {},
						Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
							if pump_stop.load(Ordering::SeqCst) {
								break;
							}
							continue;
						},
						Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
					}
					let cards = {
						let mut session = pump_session
							.lock()
							.unwrap_or_else(std::sync::PoisonError::into_inner);
						session.take_advisor_cards()
					};
					for (content, details) in cards {
						for frame in event_wire::advisor_card_frames(
							&content,
							&details,
							event_wire::now_ms(),
						) {
							pump_sink.send(frame);
						}
					}
				}
			})
			.expect("spawn rpc advisor thread");
		Ok(Self {
			session,
			auth,
			sink,
			active: Arc::new(ActiveTurn::default()),
			ui,
			shutdown: ShutdownCoordinator::new(),
			control: Arc::new(RunControl::default()),
			bash_epoch: Arc::new(AtomicU64::new(0)),
			registry,
			observer,
			client: Mutex::new(ClientClaim { owner: Some(client_id.into()) }),
			advisor: AdvisorPump { stop, handle: Some(pump) },
		})
	}

	/// Attach `client_id` as the controlling client. The same id may rebind
	/// (Android activity/service rebind); a different id is refused while the
	/// current one is attached.
	pub fn claim_client(&self, client_id: &str) -> std::result::Result<(), Prerequisite> {
		let mut claim = self.client.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		match claim.owner.as_deref() {
			Some(owner) if owner == client_id => Ok(()),
			Some(_) => Err(Prerequisite::new(
				"busy",
				"another client already controls this session",
			)),
			None => {
				claim.owner = Some(client_id.to_string());
				Ok(())
			},
		}
	}

	/// The attached controlling client, if any.
	#[must_use]
	pub fn controlling_client(&self) -> Option<String> {
		self.client
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.owner
			.clone()
	}

	/// The shared approval/ask bridge. In-process transports use it to surface
	/// and cancel dialogs on the same channel as the frame sink.
	#[must_use]
	pub fn extension_ui(&self) -> Arc<ExtensionUiBridge> {
		Arc::clone(&self.ui)
	}

	fn require_client(&self, client_id: &str) -> std::result::Result<(), Prerequisite> {
		self.claim_client(client_id)
	}

	/// Dispatch one inbound frame (control or command) for the controlling
	/// client. The response, if synchronous, is written to the sink.
	pub fn handle_inbound(
		&mut self,
		client_id: &str,
		inbound: Inbound,
	) -> std::result::Result<(), Prerequisite> {
		self.require_client(client_id)?;
		match inbound {
			Inbound::Control(control) => self.handle_control(control),
			Inbound::Command(value) => self.handle_value(value),
		}
		Ok(())
	}

	/// Dispatch one in-process JSON command frame (`prompt`, `steer`, `abort`,
	/// `get_state`, ...) exactly as a stdin line would be dispatched.
	pub fn send_command(
		&mut self,
		client_id: &str,
		value: Value,
	) -> std::result::Result<(), Prerequisite> {
		self.require_client(client_id)?;
		self.handle_value(value);
		Ok(())
	}

	/// `get_state` payload for a rebind: the same value a `get_state` command
	/// returns, without consuming a command id.
	pub fn state_json(
		&self,
		client_id: &str,
	) -> std::result::Result<Value, Prerequisite> {
		self.require_client(client_id)?;
		let session = self.lock_session();
		let system_prompt = session.prompts.system.clone().map(|prompt| vec![prompt]);
		serde_json::to_value(session.state(system_prompt)).map_err(|error| {
			Prerequisite::new("internal", format!("cannot serialize session state: {error}"))
		})
	}

	/// `get_messages` payload for a rebind.
	pub fn messages_json(
		&self,
		client_id: &str,
	) -> std::result::Result<Value, Prerequisite> {
		self.require_client(client_id)?;
		Ok(json!({ "messages": self.lock_session().wire_messages().to_vec() }))
	}

	/// Abort the live turn and fail every pending approval/ask dialog closed.
	pub fn cancel_turn(
		&mut self,
		client_id: &str,
	) -> std::result::Result<(), Prerequisite> {
		self.require_client(client_id)?;
		self.control.abort();
		self.auth.cancel_login();
		self.ui.cancel_all();
		Ok(())
	}

	/// Foreground UI state (`3b`). When `false`, every pending and incoming
	/// approval/ask dialog fails closed immediately; a later `true` only affects
	/// new requests, never resurrects denied ones.
	pub fn set_foreground_active(&self, active: bool) {
		self.ui.set_foreground_active(active);
	}

	fn handle_control(&mut self, control: RpcControlFrame) {
		match control {
			RpcControlFrame::ExtensionUi(response) => {
				self.ui.handle(response);
			},
			RpcControlFrame::HostToolResult(frame) => {
				let bridge = Arc::clone(&self.lock_session().host_tools);
				bridge.handle_result(frame);
			},
			RpcControlFrame::HostToolUpdate(frame) => {
				let bridge = Arc::clone(&self.lock_session().host_tools);
				bridge.handle_update(frame);
			},
			RpcControlFrame::HostUriResult(frame) => {
				let bridge = Arc::clone(&self.lock_session().host_uris);
				bridge.handle_result(frame);
			},
		}
	}

	fn handle_value(&mut self, value: Value) {
		let command: RpcCommand = match serde_json::from_value(value) {
			Ok(command) => command,
			Err(err) => {
				self.sink.send(
					RpcResponse::error(None, "unknown", format!("Invalid RPC command: {err}"))
						.into_value(),
				);
				return;
			},
		};
		if let Some(response) = self.handle_command(command) {
			self.sink.send(response.into_value());
		}
	}

	/// Observer handle for `RunRequest.subagent_observer`. The runner subscribes
	/// it once, right after its lazily built supervisor exists; the handle is
	/// supervisor-agnostic so a replacement supervisor can reuse it.
	#[must_use]
	pub fn subagent_observer(&self) -> Arc<dyn SubagentObserver> {
		Arc::clone(&self.observer)
	}

	/// Sticky transport shutdown: cancel live work, fail dialogs closed, drain
	/// background threads and close the session scope. Idempotent enough to call
	/// once at EOF or from `shutdownRuntime`.
	pub fn finish(&mut self) {
		// Stop the advisor-card producer first: it writes through the same sink,
		// so no card may race the teardown frames below.
		self.advisor.stop.store(true, Ordering::SeqCst);
		if let Some(handle) = self.advisor.handle.take() {
			let _ = handle.join();
		}
		// Sticky shutdown first: it outranks an `abort_and_prompt` replacement, so
		// a worker draining the last turn can never start one after EOF.
		// `close()` is the authoritative stop: it cancels the live token and the
		// queued drain, so no separate `ActiveTurn::abort` exists any more.
		self.control.close();
		// Auth teardown before the UI bridge: cancelling a live login withdraws its
		// prompts, and joining the worker keeps a callback from firing into a
		// transport that is already finishing. A worker that outlives the bound is
		// left with a fired token, never with a pending write.
		self.auth.cancel_login();
		let _ = self.auth.shutdown(Duration::from_secs(5));
		// Background first: pending dialogs fail with `DeniedUnattended` and the
		// host is told why, then `cancel_all` is a no-op safety net.
		self.ui.set_foreground_active(false);
		self.ui.cancel_all();
		self.active.abort_bash();
		// Closed: stop forwarding subagent events and drop live snapshots.
		self.registry.detach();
		self.registry.clear();
		{
			let session = self.lock_session();
			session.host_tools.close("RPC session closed");
			session.host_uris.close("RPC session closed");
			session.host_uris.clear_schemes();
		}
		{
			let mut session = self.lock_session();
			session.is_streaming = false;
		}
		self.shutdown.drain();
		// Advisor settle at EOF: all turns are joined above, so wait once for the
		// final review, publish every late card through the normal wire format,
		// then dispose. No card may be lost to transport exit.
		let (runner, scope) = {
			let session = self.lock_session();
			(
				Arc::clone(&session.runner),
				session.advisor_scope(),
			)
		};
		let (session_id, session_file) = scope;
		runner.advisor_prepare_headless_drain(
			session_id.as_deref(),
			session_file.as_deref(),
		);
		runner.advisor_wait_catchup(
			session_id.as_deref(),
			session_file.as_deref(),
			Duration::from_secs(30),
		);
		// Stop every deferred producer before taking the final cards; a card
		// routed after the take would otherwise be lost at transport exit.
		runner.advisor_dispose(session_id.as_deref(), session_file.as_deref());
		let cards = {
			let mut session = self.lock_session();
			session.take_advisor_cards()
		};
		for (content, details) in cards {
			for frame in event_wire::advisor_card_frames(
				&content,
				&details,
				event_wire::now_ms(),
			) {
				self.sink.send(frame);
			}
		}
		// EOF ends this RPC session's durable writer lease, even when runner is
		// process-scoped and reused by a later transport session.
		runner.close_session(session_id.as_deref(), session_file.as_deref());
	}

	fn lock_session(&self) -> MutexGuard<'_, RpcSession> {
		self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	// --------------------------------------------------------------- command --

	/// Handle one command. `None` means the response is sent asynchronously.
	fn handle_command(&mut self, command: RpcCommand) -> Option<RpcResponse> {
		let id = command.id().map(str::to_string);
		let id_ref = id.as_deref();
		let kind = command.kind();
		let ok = || RpcResponse::success(id_ref, kind);
		let ok_data = |data: Value| RpcResponse::success_data(id_ref, kind, data);
		let err = |message: String| RpcResponse::error(id_ref, kind, message);
		let prereq = |prerequisite: Prerequisite| {
			RpcResponse::error_code(id_ref, kind, prerequisite.message, prerequisite.code)
		};

		match command {
			RpcCommand::NegotiateProtocol { protocol_version, .. } => {
				match negotiate_protocol_data(protocol_version) {
					Ok(data) => Some(ok_data(data)),
					Err(message) => Some(err(message)),
				}
			},

			RpcCommand::Prompt { message, images, streaming_behavior, .. } => {
				let input = TurnInput {
					text:         self.expand_skill(&message),
					images:       images.unwrap_or_default(),
					continuation: false,
				};
				Some(self.prompt(input, streaming_behavior, id))
			},
			RpcCommand::Steer { message, images, .. } => {
				let input = TurnInput { text: message, images: images.unwrap_or_default(), continuation: false };
				Some(self.steer(input, id))
			},
			RpcCommand::FollowUp { message, images, .. } => {
				let input = TurnInput { text: message, images: images.unwrap_or_default(), continuation: false };
				Some(self.follow_up(input, id))
			},
			RpcCommand::Btw { question, .. } => {
				if self.control.stream() {
					return Some(err(
						"Cannot ask a side question while a response is streaming".to_string(),
					));
				}
				// The side turn needs a provider key; a login worker owns the
				// credential store while it awaits host prompts.
				if self.auth.is_logging_in() {
					return Some(RpcResponse::error_code(
						id_ref,
						kind,
						"Cannot ask a side question while a login owns the credential store",
						LOGIN_IN_PROGRESS,
					));
				}
				Some(match self.lock_session().btw(question) {
					Ok(data) => ok_data(data),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::Abort { .. } => {
				// Cancelled inside the run lock; nothing here touches `ActiveTurn`, or a
				// replacement's fresh scope could be cancelled by a stale abort.
				self.control.abort();
				// A live login belongs to this run: cancel it (which also withdraws
				// its prompt requests) before the UI bridge does.
				self.auth.cancel_login();
				self.ui.cancel_all();
				Some(ok())
			},
			RpcCommand::AbortAndPrompt { message, images, .. } => {
				let input = TurnInput { text: self.expand_skill(&message), images: images.unwrap_or_default(), continuation: false };
				// Admission and the replacement are one transition: if the run already
				// ended, this prompt starts a fresh run instead of being lost.
				match self.control.replace(input) {
					Ok(()) => {
						self.auth.cancel_login();
						self.ui.cancel_all();
						Some(ok())
					},
					Err(input) => {
						let response = ok();
						self.start_turn(input, id);
						Some(response)
					},
				}
			},
			RpcCommand::NewSession { parent_session, .. } => {
				self.bash_epoch.fetch_add(1, Ordering::SeqCst);
				if self.control.stream() {
					return Some(err(
						"Cannot start a new session while a response is streaming".to_string(),
					));
				}
				let mut guard = self.lock_session();
				let outcome = guard.new_session(parent_session.as_deref());
				let goal_frames = if outcome.is_ok() {
					guard.reconcile_goal_mode()
				} else {
					Vec::new()
				};
				drop(guard);
				Some(match outcome {
					Ok(()) => {
						// A new session must not surface the previous session's
						// agents: live snapshots drop and their ids go stale, so
						// late events for them are ignored. The observer handle
						// stays attached for the next supervisor's subscription.
						self.registry.clear();
						for frame in goal_frames {
							self.sink.send(frame);
						}
						ok_data(json!({ "cancelled": false }))
					},
					Err(error) => err(error.to_string()),
				})
			},

			RpcCommand::GetState { .. } => {
				let session = self.lock_session();
				let system_prompt = session.prompts.system.clone().map(|prompt| vec![prompt]);
				Some(ok_data(
					serde_json::to_value(session.state(system_prompt)).unwrap_or(Value::Null),
				))
			},
			RpcCommand::SetFastMode { enabled, .. } => {
				let supported = self.lock_session().set_fast_mode(enabled);
				if enabled && !supported {
					return Some(err(
						"Fast mode is unavailable for the current model.".to_string(),
					));
				}
				let session = self.lock_session();
				Some(ok_data(json!({
					"enabled": session.fast_mode_enabled(),
					"active": session.fast_mode_active(),
				})))
			},
			RpcCommand::GetAvailableCommands { .. } => {
				let session = self.lock_session();
				// TS lists every reachable skill (hidden included); only the
				// `enableSkillCommands` setting can suppress the surface.
				let commands = if session.skill_options.enable_skill_commands {
					session
						.skill_snapshot
						.entries()
						.into_iter()
						.map(|entry| {
							let skill = entry.skill;
							json!({
								"name": format!("skill:{}", skill.name),
								"description": skill.description,
								"source": "skill",
							})
						})
						.collect::<Vec<Value>>()
				} else {
					Vec::new()
				};
				Some(ok_data(json!({ "commands": commands })))
			},
			RpcCommand::SetTodos { phases, .. } => {
				self.lock_session().set_todos(phases);
				let phases = self.lock_session().todo_phases.clone();
				Some(ok_data(json!({ "todoPhases": phases })))
			},
			RpcCommand::SetHostTools { tools, .. } => {
				let bridge = Arc::clone(&self.lock_session().host_tools);
				Some(match bridge.set_tools(tools) {
					Err(error) => err(error),
					// Mounted by `RpcSession::request` into the next turn's
					// registry (`RunRequest.extra_tools`), so the response is the
					// upstream one: the accepted names.
					Ok(adapters) => ok_data(json!({
						"toolNames": adapters
							.iter()
							.map(|adapter| adapter.name().to_string())
							.collect::<Vec<String>>(),
					})),
				})
			},
			RpcCommand::SetHostUriSchemes { schemes, .. } => {
				let bridge = Arc::clone(&self.lock_session().host_uris);
				Some(match bridge.set_schemes(&schemes) {
					Err(error) => err(error),
					// The session's router is mounted for its lifetime, so the
					// validated set is live: report it instead of a prerequisite.
					Ok(schemes) => ok_data(host_uris::schemes_payload(&schemes)),
				})
			},
			RpcCommand::SetSubagentSubscription { level, .. } => {
				self.lock_session().subagent_level = level;
				self.registry.set_subscription_level(level);
				Some(ok_data(json!({ "level": level.as_str() })))
			},
			RpcCommand::GetSubagents { .. } => {
				if self.registry.subscription_level() == SubagentSubscriptionLevel::Off {
					return Some(ok_data(json!({ "subagents": [] })));
				}
				Some(ok_data(self.registry.snapshots_wire()))
			},
			RpcCommand::GetSubagentMessages { subagent_id, session_file, from_byte, .. } => {
				Some(self.subagent_messages(
					id_ref,
					subagent_id.as_deref(),
					session_file.as_deref(),
					from_byte,
				))
			},

			RpcCommand::SetModel { provider, model_id, .. } => {
				let result = self.lock_session().set_model(&provider, &model_id);
				Some(match result {
					Err(error) => err(error.to_string()),
					Ok(()) => match self.lock_session().model_object() {
						Some(model) => ok_data(model),
						None => err(format!("Model not found: {provider}/{model_id}")),
					},
				})
			},
			RpcCommand::CycleModel { .. } => {
				Some(match self.lock_session().cycle_model() {
					Some(model) => ok_data(model),
					None => ok(),
				})
			},
			RpcCommand::GetAvailableModels { .. } => {
				let models = self.lock_session().available_models();
				Some(ok_data(json!({ "models": models })))
			},

			RpcCommand::SetThinkingLevel { level, .. } => {
				Some(match self.lock_session().set_thinking_level(&level) {
					Ok(()) => ok(),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::CycleThinkingLevel { .. } => {
				Some(match self.lock_session().cycle_thinking_level() {
					Ok(level) => ok_data(level),
					Err(error) => err(error.to_string()),
				})
			},

			RpcCommand::SetSteeringMode { mode, .. } => {
				self.lock_session().steering_mode = mode;
				Some(ok_data(Value::Null))
			},
			RpcCommand::SetFollowUpMode { mode, .. } => {
				self.lock_session().follow_up_mode = mode;
				Some(ok_data(Value::Null))
			},
			RpcCommand::SetInterruptMode { mode, .. } => {
				self.lock_session().interrupt_mode = mode;
				Some(ok_data(Value::Null))
			},
			RpcCommand::GetContextBreakdown { .. } => {
				Some(ok_data(self.lock_session().context_breakdown()))
			},
			RpcCommand::GetQueue { .. } => {
				let (steering, follow_up) = self.lock_session().queue_snapshot();
				Some(ok_data(json!({ "steering": steering, "followUp": follow_up })))
			},
			RpcCommand::RemoveQueued { queue, index, .. } => {
				let kind = match queue {
					RpcQueueName::Steering => QueueKind::Steering,
					RpcQueueName::FollowUp => QueueKind::FollowUp,
				};
				let mut guard = self.lock_session();
				let removed = guard.remove_queued(kind, index);
				let (steering, follow_up) = guard.queue_snapshot();
				drop(guard);
				Some(ok_data(json!({
					"removed": removed,
					"steering": steering,
					"followUp": follow_up,
				})))
			},

			RpcCommand::Compact { custom_instructions, .. } => {
				if self.control.stream() {
					return Some(err(
						"Cannot compact while a response is streaming".to_string(),
					));
				}
				// Summarising runs on this thread and asks the store for a key. A
				// login worker owns the store while it awaits host prompts, so this
				// must be rejected up front instead of blocking stdin.
				if self.auth.is_logging_in() {
					return Some(RpcResponse::error_code(
						id_ref,
						kind,
						"Cannot compact while a login owns the credential store",
						LOGIN_IN_PROGRESS,
					));
				}
				Some(match self.lock_session().compact(custom_instructions) {
					Err(error) => err(error.to_string()),
					Ok(result) => ok_data(result),
				})
			},
			// Both settings are policy the native turn loop owns: the flag is
			// forwarded on `RunRequest` (parent seam) and the loop emits
			// `auto_compaction_start/end` / `auto_retry_start/end`, which RPC
			// relays. RPC never runs a second compaction or retry loop.
			RpcCommand::SetAutoCompaction { enabled, .. } => {
				self.lock_session().auto_compaction = enabled;
				Some(ok())
			},

			RpcCommand::SetAutoRetry { enabled, .. } => {
				self.lock_session().auto_retry = enabled;
				Some(ok())
			},
			RpcCommand::AbortRetry { .. } => {
				if let Some(token) = self.lock_session().retry_abort.take() {
					token.cancel();
				}
				Some(ok())
			},

			RpcCommand::Bash { command, exclude_from_context, .. } => {
				self.spawn_bash(command, id, exclude_from_context);
				None
			},
			RpcCommand::AbortBash { .. } => {
				self.active.abort_bash();
				Some(ok())
			},

			RpcCommand::GetSessionStats { .. } => Some(ok_data(self.lock_session().stats())),
			RpcCommand::GetAdvisorStatus { .. } => {
				let status = self.lock_session().advisor_status();
				Some(ok_data(json!({
					"configured": status.is_some(),
					"status": status,
				})))
			},
			RpcCommand::ExportHtml { output_path, .. } => {
				Some(match self.lock_session().export_html(output_path.as_deref()) {
					Ok(path) => ok_data(json!({ "path": path })),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::SwitchSession { session_path, .. } => {
				self.bash_epoch.fetch_add(1, Ordering::SeqCst);
				if self.control.stream() {
					return Some(err(
						"Cannot switch sessions while a response is streaming".to_string(),
					));
				}
				let mut guard = self.lock_session();
				let outcome = guard.switch_session(Path::new(&session_path));
				let goal_frames = if outcome.is_ok() {
					guard.reconcile_goal_mode()
				} else {
					Vec::new()
				};
				drop(guard);
				for frame in goal_frames {
					self.sink.send(frame);
				}
				Some(match outcome {
					Ok(()) => ok_data(json!({ "cancelled": false })),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::Fork { session_path, entry_id, name, .. } => {
				self.bash_epoch.fetch_add(1, Ordering::SeqCst);
				if self.control.stream() {
					return Some(err(
						"Cannot fork a session while a response is streaming".to_string(),
					));
				}
				let mut guard = self.lock_session();
				let outcome = guard.fork(
					session_path.as_deref().map(Path::new),
					entry_id.as_deref(),
					name.as_deref(),
				);
				let goal_frames = if outcome.is_ok() {
					guard.reconcile_goal_mode()
				} else {
					Vec::new()
				};
				drop(guard);
				for frame in goal_frames {
					self.sink.send(frame);
				}
				Some(match outcome {
					Ok(data) => ok_data(data),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::Branch { entry_id, .. } => {
				self.bash_epoch.fetch_add(1, Ordering::SeqCst);
				// The run, not the session flag, decides: the whole worker (queued
				// drain and closing `agent_end` included) stays reserved.
				Some(if self.control.stream() {
					prereq(Prerequisite::new(
						"busy",
						"cannot branch while a turn is streaming: abort it first",
					))
				} else {
					let mut guard = self.lock_session();
					let outcome = guard.branch(&entry_id);
					let goal_frames = if outcome.is_ok() {
						guard.reconcile_goal_mode()
					} else {
						Vec::new()
					};
					drop(guard);
					for frame in goal_frames {
						self.sink.send(frame);
					}
					match outcome {
						Ok(result) => ok_data(result),
						Err(prerequisite) => prereq(prerequisite),
					}
				})
			},
			RpcCommand::GetBranchMessages { .. } => {
				let messages = self.lock_session().branch_messages();
				Some(ok_data(json!({ "messages": messages })))
			},
			RpcCommand::GetSessionTree { .. } => Some(ok_data(self.lock_session().session_tree())),
			RpcCommand::GetInspector { .. } => Some(ok_data(self.lock_session().inspector())),
			RpcCommand::McpLogin { server_name, .. } => {
				let (cwd, agent_dir, enable_project_config, extra) = {
					let session = self.lock_session();
					(
						session.cwd.clone(),
						session.skill_options.agent_dir.clone(),
						session.config.mcp.enable_project_config(),
						session.mcp_servers.clone(),
					)
				};
				self.auth.mcp_login(
					id.as_deref(),
					&server_name,
					&cwd,
					agent_dir.as_deref(),
					enable_project_config,
					&extra,
				)
			},
			RpcCommand::McpLogout { server_name, .. } => {
				let (cwd, agent_dir, enable_project_config, extra) = {
					let session = self.lock_session();
					(
						session.cwd.clone(),
						session.skill_options.agent_dir.clone(),
						session.config.mcp.enable_project_config(),
						session.mcp_servers.clone(),
					)
				};
				Some(self.auth.mcp_logout(
					id.as_deref(),
					&server_name,
					&cwd,
					agent_dir.as_deref(),
					enable_project_config,
					&extra,
				))
			},
			RpcCommand::GetLastAssistantText { .. } => {
				let text = self.lock_session().last_assistant_text().map(str::to_string);
				Some(ok_data(json!({ "text": text })))
			},
			RpcCommand::SetSessionName { name, .. } => {
				let trimmed = name.trim();
				if trimmed.is_empty() {
					return Some(err("Session name cannot be empty".to_string()));
				}
				Some(match self.lock_session().set_session_name(trimmed) {
					Ok(()) => ok(),
					Err(error) => err(error.to_string()),
				})
			},
			RpcCommand::Handoff { custom_instructions, .. } => {
				if self.control.stream() {
					return Some(err(
						"Cannot hand off while a response is in progress".to_string(),
					));
				}
				// Same store-ownership hazard as `compact`: the summarise turn
				// resolves its key synchronously on this thread.
				if self.auth.is_logging_in() {
					return Some(RpcResponse::error_code(
						id_ref,
						kind,
						"Cannot hand off while a login owns the credential store",
						LOGIN_IN_PROGRESS,
					));
				}
				Some(match self.lock_session().handoff(custom_instructions) {
					Err(error) => err(error.to_string()),
					Ok(Some(saved_path)) => ok_data(json!({ "savedPath": saved_path })),
					Ok(None) => ok(),
				})
			},

			RpcCommand::GetMessages { .. } => {
				let messages = self.lock_session().wire_messages().to_vec();
				Some(ok_data(json!({ "messages": messages })))
			},
			RpcCommand::GetMessagesPage { cursor, limit, .. } => {
				Some(self.messages_page(id_ref, cursor.as_deref(), limit))
			},

			RpcCommand::GetLoginProviders { .. } => self.auth.providers(id_ref),
			RpcCommand::Login { provider_id, .. } => self.auth.login(id_ref, &provider_id),
		}
	}

	// --------------------------------------------------------------- prompts --

	fn expand_skill(&self, text: &str) -> String {
		let session = self.lock_session();
		match session.expand_skill_command(text) {
			Ok(expanded) => expanded,
			Err(error) => {
				eprintln!("warning: cannot load skill: {error}");
				text.to_string()
			},
		}
	}

	fn prompt(
		&mut self,
		input: TurnInput,
		behavior: Option<StreamingBehavior>,
		prompt_id: Option<String>,
	) -> RpcResponse {
		// Admission, not the live token: a run that is still draining is live even
		// between two of its turns.
		if self.control.stream() {
			return match behavior.unwrap_or(StreamingBehavior::Steer) {
				StreamingBehavior::Steer => self.steer(input, prompt_id),
				StreamingBehavior::FollowUp => self.follow_up(input, prompt_id),
			};
		}
		let response = RpcResponse::success(prompt_id.as_deref(), "prompt");
		self.start_turn(input, prompt_id);
		response
	}

	fn steer(&mut self, input: TurnInput, prompt_id: Option<String>) -> RpcResponse {
		let id_ref = prompt_id.as_deref();
		if !self.control.stream() {
			let response = RpcResponse::success(prompt_id.as_deref(), "steer");
			self.start_turn(input, prompt_id);
			return response;
		}
		let message = SteeringMessage { text: input.text.clone(), images: input.images.clone() };
		let validation = self.lock_session().validate_steering_images(&input.images);
		if let Err(prerequisite) = validation {
			return RpcResponse::error_code(
				id_ref,
				"steer",
				prerequisite.message,
				prerequisite.code,
			);
		}
		// Snapshot under a short-lived guard: a `match` on the guard's field would
		// keep the session locked while `queue_live` needs it again.
		let interrupt_mode = self.lock_session().interrupt_mode;
		match interrupt_mode {
			InterruptMode::Wait => {
				self.queue_live(input);
				RpcResponse::success(id_ref, "steer")
			},
			InterruptMode::Immediate => match self.active.steer(&message) {
				Ok(()) => RpcResponse::success(id_ref, "steer"),
				// The run is live but the current turn's channel is momentarily
				// absent (between two queued turns): queue it for the next turn
				// instead of starting a second worker.
				Err(prerequisite) if prerequisite.code == "not_streaming" => {
					self.queue_live(input);
					RpcResponse::success(id_ref, "steer")
				},
				Err(prerequisite) => {
					RpcResponse::error_code(id_ref, "steer", prerequisite.message, prerequisite.code)
				},
			},
		}
	}

	fn follow_up(&mut self, input: TurnInput, prompt_id: Option<String>) -> RpcResponse {
		let id_ref = prompt_id.as_deref();
		let response = RpcResponse::success(id_ref, "follow_up");
		// Admission and the append are one critical section with the worker's
		// drain, so an acknowledged follow-up is never stranded.
		match self
			.control
			.admit_follow_up(input, |input| {
				self.lock_session().queue_follow_up(input);
			})
		{
			Ok(()) => response,
			Err(input) => {
				self.start_turn(input, prompt_id);
				response
			},
		}
	}

	/// Queue into the live run; a run that ended in the meantime starts fresh.
	fn queue_live(&mut self, input: TurnInput) {
		if self
			.control
			.admit_follow_up(input.clone(), |input| {
				self.lock_session().queue_steering(input);
			})
			.is_err()
		{
			self.start_turn(input, None);
		}
	}

	// ------------------------------------------------------------------ turns --

	fn start_turn(&mut self, first: TurnInput, prompt_id: Option<String>) {
		// A prompt arriving after a `!cmd` started makes that result stale: it
		// must not be inserted into the new turn's transcript mid-flight.
		self.bash_epoch.fetch_add(1, Ordering::SeqCst);
		// Reserve the run on the command thread, before the worker exists:
		// `steer`/`abort` sent right after this `prompt` must see a live turn, the
		// prompt entry is journaled in command order, and an invalid prompt is
		// answered before `agent_start`. The reservation lasts the whole run —
		// queued drain and the closing `agent_end` included.
		let session = Arc::clone(&self.session);
		let sink: Arc<dyn FrameSink> = self.sink.clone();
		let active = Arc::clone(&self.active);
		let control = Arc::clone(&self.control);
		let auth = Arc::clone(&self.auth);
		// A new run owns the scope: admission opens here, once, and the worker never
		// resets it. `begin_run` refuses after shutdown, so a prompt arriving at or
		// after EOF cannot resurrect the transport.
		let generation = match self.control.begin_run() {
			Ok(generation) => generation,
			Err(()) => {
				sink.send(
					RpcResponse::error(
						prompt_id.as_deref(),
						"prompt",
						"the session is shutting down".to_string(),
					)
					.into_value(),
				);
				return;
			},
		};
		let prepared = {
			let mut guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			guard.prepare_turn(&first)
		};
		let (request, prepared) = match prepared {
			Ok(pair) => pair,
			Err(error) => {
				// No worker exists for this run: release the reservation so the next
				// prompt is admitted instead of hitting a phantom busy run. The
				// rollback is generation-guarded, so a shutdown or a newer run that
				// landed meanwhile is never disturbed. The session guard is already
				// released here, keeping the run -> session lock order.
				self.control.abandon_run(generation);
				sink.send(
					RpcResponse::error(prompt_id.as_deref(), "prompt", error.to_string())
						.into_value(),
				);
				return;
			},
		};
		let steer = {
			let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			guard.steer.clone()
		};
		active.begin(generation, prepared.token.clone(), steer);
		// The reservation's token is the run's cancellation authority until the
		// worker installs the next turn's token.
		let _ = control.install_token(generation, prepared.token.clone());
		let handle = thread::Builder::new()
			.name("omp-rpc-turn".to_string())
			.spawn(move || {
				let mut next = Some((first, prompt_id, Some((request, prepared))));
				sink.send(json!({ "type": "agent_start" }));
				while let Some((input, prompt_id, ready)) = next {
					let outcome = run_turn(
						&session,
						&sink,
						&active,
						&control,
						generation,
						input,
						prompt_id.clone(),
						ready,
					);
					if let Some(error) = &outcome.error {
						sink.send(
							RpcResponse::error(prompt_id.as_deref(), "prompt", error.clone())
								.into_value(),
						);
					}
					if outcome.error.is_none() && !outcome.aborted {
						maybe_auto_compact(&session, &sink, &auth);
					}
					// Turn boundary, committed inside the run lock: the queue drain and
					// the terminal `agent_end` are one critical section, so a queued
					// follow-up cannot slip past and a command arriving after the commit
					// is admitted as a fresh run instead of vanishing here.
					next = match control.boundary(
						generation,
						|| {
							let mut guard = session
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							match guard.next_queued() {
								TurnAdvance::Run(input) => Some(input),
								TurnAdvance::Idle => None,
							}
						},
						|| {
							let messages = session
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.wire_messages()
								.to_vec();
							sink.send(json!({
								"type": "agent_end",
								"messages": messages,
								"willContinue": false,
							}));
						},
						// Inside the commit, before admission reopens: a follow-up
						// admitted right after the release is never wiped here. The
						// state argument is the locked one; never re-lock `control`.
						|_| {
							session
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.queued
								.clear();
						},
					) {
						Boundary::Turn(input) => Some((input, None, None)),
						Boundary::Replacement(replacement) => Some((replacement, None, None)),
						// A newer run owns the queue and the surface: leave both alone.
						Boundary::End | Boundary::Superseded => None,
					};
				}
				// `agent_end` and admission release already happened inside the boundary
				// commit; this only releases the steering surface, and only if this
				// generation still owns it (a newer run may have taken over).
				let _ = active.end_if(generation);
			})
			.expect("spawn rpc turn thread");
		self.shutdown.track(handle);
	}

	// ------------------------------------------------------------------- bash --

	fn spawn_bash(
		&mut self,
		command: String,
		id: Option<String>,
		exclude_from_context: Option<bool>,
	) {
		let (bash_id, token) = self.active.register_bash();
		let turn_active = self.control.stream();
		let origin = {
			let session = self.lock_session();
			BashOrigin {
				session_id: session.session_id(),
				leaf_id: session.store.leaf_id().map(str::to_string),
				epoch: self.bash_epoch.load(Ordering::SeqCst),
				turn_active,
			}
		};
		let cwd = self.lock_session().cwd.clone();
		let sink: Arc<dyn FrameSink> = self.sink.clone();
		let active = Arc::clone(&self.active);
		let session = Arc::clone(&self.session);
		let control = Arc::clone(&self.control);
		let bash_epoch = Arc::clone(&self.bash_epoch);
		let handle = thread::Builder::new()
			.name("omp-rpc-bash".to_string())
			.spawn(move || {
				let result = exec_bash(&command, &cwd, &token);
				active.clear_bash(bash_id);
				// `!cmd` (explicit false) joins the conversation; `!!cmd` and the
				// legacy absent flag stay out of LLM context.
				let excluded = exclude_from_context != Some(false);
				let mut included = false;
				if !excluded {
					// Never take the control lock while holding the session lock:
					// the turn boundary commits in the opposite order.
					let streaming = control.stream();
					let mut guard = session
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					let allowed = origin.record_allowed(
						&guard.session_id(),
						guard.store.leaf_id(),
						bash_epoch.load(Ordering::SeqCst),
						streaming,
					);
					if allowed {
						match guard.record_bash_execution(
							&command,
							&result.output,
							result.exit_code,
							result.cancelled,
							result.truncated,
						) {
							Ok(()) => included = true,
							Err(error) => {
								eprintln!("warning: cannot record bash result: {error}")
							},
						}
					} else {
						eprintln!(
							"warning: bash result for {} belongs to a previous session/branch; not added to context",
							origin.session_id
						);
					}
				}
				sink.send(
					RpcResponse::success_data(
						id.as_deref(),
						"bash",
						bash_payload(&result, excluded || !included),
					)
					.into_value(),
				);
			})
			.expect("spawn rpc bash thread");
		self.shutdown.track(handle);
	}

	// --------------------------------------------------------------- messages --

	fn messages_page(
		&mut self,
		id: Option<&str>,
		cursor: Option<&str>,
		limit: Option<i64>,
	) -> RpcResponse {
		if self.control.stream() || self.lock_session().is_compacting {
			return RpcResponse::error_code(
				id,
				"get_messages_page",
				"Cannot page messages while the session is streaming or compacting",
				"session_busy",
			);
		}
		let session = self.lock_session();
		let snapshot = MessageSnapshot {
			session_id:    session.session_id(),
			leaf_id:       session.store.leaf_id().map(str::to_string),
			message_count: session.wire_messages().len(),
		};
		match messages::page_messages(session.wire_messages(), &snapshot, (cursor, limit)) {
			Ok(page) => RpcResponse::success_data(id, "get_messages_page", page.to_wire()),
			Err(error) => match error.code {
				Some(code) => RpcResponse::error_code(
					id,
					"get_messages_page",
					error.message,
					code.as_str(),
				),
				None => RpcResponse::error(id, "get_messages_page", error.message),
			},
		}
	}

	fn subagent_messages(
		&self,
		id: Option<&str>,
		subagent_id: Option<&str>,
		session_file: Option<&str>,
		from_byte: Option<i64>,
	) -> RpcResponse {
		let from_byte = from_byte.unwrap_or(0).max(0);
		let file = match self.registry.resolve_session_file(subagent_id, session_file) {
			Ok(file) => file,
			Err(error) => return RpcResponse::error(id, "get_subagent_messages", error),
		};
		match subagents::read_transcript(&file, from_byte) {
			Ok(slice) => RpcResponse::success_data(id, "get_subagent_messages", slice.to_wire()),
			Err(error) => RpcResponse::error(id, "get_subagent_messages", error),
		}
	}
}

/// Session/branch identity captured when a bash command starts. A result is
/// only appended while the originating session, leaf and transition epoch still
/// match and no prompt turn is active (interleaved runs would move the leaf or
/// reorder the transcript).
struct BashOrigin {
	session_id:  String,
	leaf_id:     Option<String>,
	epoch:       u64,
	turn_active: bool,
}

impl BashOrigin {
	fn record_allowed(
		&self,
		current_session_id: &str,
		current_leaf_id: Option<&str>,
		current_epoch: u64,
		streaming: bool,
	) -> bool {
		!self.turn_active
			&& !streaming
			&& self.epoch == current_epoch
			&& self.session_id == current_session_id
			&& self.leaf_id.as_deref() == current_leaf_id
	}
}

/// Post-turn auto-compaction against persisted context usage.
///
/// Threshold resolution is the donor's (`compaction.ts` `shouldCompact` +
/// `resolveThresholdTokens`): a fixed `thresholdTokens` wins, a positive
/// `thresholdPercent` is next, and the legacy `-1`/absent sentinel falls back
/// to the context window minus the effective reserve.
///
/// A configured local `shake`/`soft` order runs first (the persisted branch is
/// rewritten in place); the model summary `RpcSession::compact` runs when the
/// order names a summarizer-class method the local engine cannot execute or
/// when the local pass had nothing to shrink. `start` names the configured
/// action, `end` names the action that committed, so a fallback is visible
/// instead of being reported as the method that was only attempted.
fn maybe_auto_compact(
	session: &Arc<Mutex<RpcSession>>,
	sink: &Arc<dyn FrameSink>,
	auth: &Arc<AuthBridge>,
) {
	// A login worker owns the credential store while it awaits host prompts, so the
	// summarise turn would block on it with nothing to cancel. Skip this boundary
	// silently — before any `auto_compaction_start` frame — and let the next turn
	// re-check the threshold.
	if auth.is_logging_in() {
		return;
	}
	let (enabled, busy, should_compact) = {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let compaction = &guard.config.compaction;
		let should_compact = guard.context_usage().is_some_and(|usage| {
			let tokens = usage["tokens"].as_u64().unwrap_or(0) as usize;
			let window = usage["contextWindow"].as_u64().unwrap_or(0) as usize;
			compaction.should_compact(tokens, window)
		});
		(guard.auto_compaction, guard.is_compacting, should_compact)
	};
	if !enabled || busy || !should_compact {
		return;
	}
	let action = {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.auto_compaction_action()
	};
	sink.send(json!({
		"type": "auto_compaction_start",
		"reason": "threshold",
		"action": action,
	}));
	let outcome = {
		let mut guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.auto_compact(false, None)
	};
	match outcome.result {
		Ok(value) => sink.send(json!({
			"type": "auto_compaction_end",
			"action": outcome.action,
			"result": value,
			"aborted": false,
			"willRetry": false,
			"errorMessage": null,
		})),
		Err(error) => sink.send(json!({
			"type": "auto_compaction_end",
			"action": outcome.action,
			"result": null,
			"aborted": false,
			"willRetry": false,
			"errorMessage": error.to_string(),
		})),
	}
}

/// Whether a stream-failure message is transient enough to retry.
///
/// Mirrors upstream `isRetryableError` (`turn-recovery.ts`): only provider
/// transport/limit failures retry. Permanent failures — auth/account, request
/// validation, model or image rejection, context overflow (compaction owns it),
/// the user's own max-time budget, and interrupts — are reported, never retried.
/// Unknown text is treated as permanent, like upstream's default-deny
/// [`AIError::retriable`]; transient kinds come from the shared
/// [`pi_agent::provider::error_flags`] classifier.
fn is_retryable_stream_error(error: &str) -> bool {
	let lower = error.to_ascii_lowercase();
	const PERMANENT: [&str; 14] = [
		"unauthorized",
		"forbidden",
		"authentication",
		"api key",
		"permission",
		"invalid_request",
		"invalid request",
		"context length",
		"context window",
		"context overflow",
		"does not support",
		"not found",
		"interrupted",
		"dialog stream closed unexpectedly",
	];
	if error == crate::deadline::TIMEOUT_MESSAGE || PERMANENT.iter().any(|needle| lower.contains(needle)) {
		return false;
	}
	let flags = pi_agent::provider::error_flags::classify_message(error);
	pi_agent::provider::error_flags::retriable(flags, false)
}

/// One pumped turn: prepare, stream frames, persist, then announce the end.
fn run_turn(
	session: &Arc<Mutex<RpcSession>>,
	sink: &Arc<dyn FrameSink>,
	active: &Arc<ActiveTurn>,
	control: &Arc<RunControl>,
	generation: u64,
	input: TurnInput,
	_prompt_id: Option<String>,
	ready: Option<(RunRequest, PreparedTurn)>,
) -> TurnOutcome {
	// The first turn arrives already prepared (and reserved) from the command
	// thread; a queued turn is prepared here under the run's existing guard.
	let prepared = match ready {
		Some(pair) => Ok(pair),
		None => {
			// Decide before taking the session guard: the run lock is never held
			// while acquiring the session lock, which is the only nesting order used
			// in this module.
			// An aborted or shutting-down run drops queued turns before they are
			// prepared, so such a prompt is never journaled as a stray user message.
			if control.aborted() || control.closed() {
				return TurnOutcome { aborted: true, ..TurnOutcome::default() };
			}
			let mut guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			guard.prepare_turn(&input)
		},
	};
	let (mut request, mut prepared) = match prepared {
		Ok(pair) => pair,
		Err(error) => {
			return TurnOutcome { error: Some(error.to_string()), ..TurnOutcome::default() };
		},
	};
	let (meta, steer) = {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		(
			Meta {
				api:      guard.model_selector(),
				provider: guard.provider.clone(),
				model:    guard.model.clone(),
			},
			guard.steer.clone(),
		)
	};
	// Cloned because a retry re-registers the same steering hook on its own token.
	active.begin(generation, prepared.token.clone(), steer.clone());

	let runner = {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		Arc::clone(&guard.runner)
	};
	let mut outcome = TurnOutcome::default();
	let mut capture_tool_calls = 0usize;
	let turn_started_in_goal = {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.goal.has_goal()
	};
	let mut attempt = 0u32;
	// One compaction-and-retry per turn for a provider context overflow.
	let mut overflow_retried = false;
	const MAX_RETRY_ATTEMPTS: u32 = 3;
	loop {
		let auto_retry = {
			let guard = session
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			guard.auto_retry
		};
		// Hand this turn's token to the run. A stale offer (the run was superseded,
		// aborted or closed while we prepared) is cancelled by `install_token`
		// instead of adopted, so a fresh provider request can never start for a run
		// that no longer owns the transport.
		let owns_run = control.install_token(generation, prepared.token.clone());
		// Never reach the provider for a cancelled run: a replacement cleared the
		// abort inside the lock, but shutdown and a plain abort must stop here even
		// when they landed while this turn was being prepared.
		if !owns_run || control.aborted() || control.closed() || prepared.token.is_cancelled() {
			outcome.aborted = true;
			let mut guard = session
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			if let Err(error) = guard.finish_turn(&mut prepared, &outcome) {
				outcome.error.get_or_insert(error.to_string());
			}
			for frame in guard.finish_goal_turn() {
				sink.send(frame);
			}
			return outcome;
		}
		// Provider failures do not surface here: `runner.run` only rejects setup
		// (model plan, MCP discovery, provider construction), which is permanent
		// and must never be retried. The turn's own failures arrive as stream
		// `Err` items, which is what the retry policy classifies.
		let attempt_started = Instant::now();
		let (attempt_error, message_ended, replay_safe, from_stream) = match runner.run(&request) {
			Err(error) => (Some(error.to_string()), false, false, false),
			Ok(events) => {
				let max_time = {
					let guard = session
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					guard.max_time
				};
				let deadline = Deadline::new(max_time);
				let started = prepared.started;
				let mut frames = EventFrames {
					message_started_at: Some(attempt_started),
					..Default::default()
				};
				let result = deadline::drive(
					events,
					deadline,
					|| started.elapsed(),
					|event| {
						{
							let mut guard = session
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							if matches!(event, AgentEvent::ToolEnd { .. }) {
								capture_tool_calls += 1;
							}
							guard.observe_event(&mut prepared, event);
							frames.emit(event, sink.as_ref(), &meta, &mut guard);
							// Goal accounting/persistence produced by this event lands
							// after the event frame, so ordering is deterministic.
							for frame in guard.goal_frames() {
								sink.send(frame);
							}
							// Advisor cards: one persisted `custom_message` per card,
							// then the TS custom message pair on the wire.
							for (content, details) in guard.take_advisor_cards() {
								for frame in event_wire::advisor_card_frames(
									&content,
									&details,
									event_wire::now_ms(),
								) {
									sink.send(frame);
								}
							}
						}
						Ok(())
					},
				);
				(
					result.err().map(|error| error.to_string()),
					frames.message_ended,
					frames.replay_safe(),
					true,
				)
			},
		};
		// Cards that settled just after the last stream event still belong to
		// this turn: persist and emit them before the turn closes.
		{
			let mut guard = session
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			for (content, details) in guard.take_advisor_cards() {
				for frame in event_wire::advisor_card_frames(
					&content,
					&details,
					event_wire::now_ms(),
				) {
					sink.send(frame);
				}
			}
		}
		let Some(error) = attempt_error else {
			if attempt > 0 {
				sink.send(json!({
					"type": "auto_retry_end",
					"success": true,
					"attempt": attempt,
				}));
			}
			break;
		};
		// One compaction-and-retry per turn for a provider context overflow: the
		// request itself has to shrink before it can succeed, so the transient
		// backoff loop below cannot answer it. Replaying is only safe when the
		// failed attempt emitted nothing the host saw (no assistant `message_end`,
		// no non-whitespace delta, no tool frame) — the same `#hasReplayUnsafeOutput`
		// gate the transient path uses.
		if !overflow_retried
			&& from_stream
			&& !message_ended
			&& replay_safe
			&& !control.aborted()
			&& !control.closed()
			&& pi_agent::provider::error_flags::has_token_context_overflow_evidence(&error)
		{
			let armed = {
				let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
				guard.auto_compaction_armed()
			};
			if armed {
				overflow_retried = true;
				sink.send(json!({
					"type": "auto_compaction_start",
					"reason": "overflow",
					"action": AUTO_SUMMARY_ACTION,
				}));
				let compacted = {
					let mut guard = session
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					guard.auto_compact(true, Some(prepared.token.clone()))
				};
				match compacted.result {
					Ok(value) => {
						sink.send(json!({
							"type": "auto_compaction_end",
							"action": compacted.action,
							"result": value,
							"aborted": false,
							"willRetry": true,
							"errorMessage": null,
						}));
						// Rebuild the request from the compacted context: the failed
						// attempt still carries the oversized history. The retried
						// assistant message hangs under the compaction entry, which now
						// heads the branch.
						let rebuilt = {
							let guard = session
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							guard.request(
								input.text.clone(),
								request.parts.clone(),
								input.continuation,
							)
						};
						match rebuilt {
							Ok(mut rebuilt) => {
								let parent = {
									let guard = session
										.lock()
										.unwrap_or_else(std::sync::PoisonError::into_inner);
									guard.branch_parent_id()
								};
								let retry_token = CancellationToken::new();
								rebuilt.cancellation_token = Some(retry_token.clone());
								rebuilt.turn_ack = Some(Arc::clone(&prepared.turn_ack));
								prepared.parent_id = parent;
								prepared.reset_for_retry(&input, &rebuilt.parts);
								prepared.token = retry_token.clone();
								request = rebuilt;
								active.begin(generation, retry_token.clone(), steer.clone());
								if !control.install_token(generation, retry_token) {
									// The run was aborted or superseded while compacting.
									outcome.aborted = true;
									break;
								}
								continue;
							},
							Err(rebuild_error) => {
								outcome.error = Some(format!(
									"{error}; cannot rebuild the request after compaction: \
									 {rebuild_error}"
								));
								break;
							},
						}
					},
					Err(compact_error) => {
						sink.send(json!({
							"type": "auto_compaction_end",
							"action": compacted.action,
							"result": null,
							"aborted": false,
							"willRetry": false,
							"errorMessage": compact_error.to_string(),
						}));
						// Retrying the same oversized request would fail identically:
						// report the overflow plus why recovery could not run.
						outcome.error = Some(format!(
							"{error}; automatic compaction failed: {compact_error}"
						));
						break;
					},
				}
			}
		}
		// Retry only a classified transient provider failure from the stream,
		// while nothing user-visible was emitted: no assistant `message_end`, no
		// non-whitespace delta, no tool frame. The wire has no frame that
		// retracts any of those, so a retry would duplicate them for the same
		// prompt (upstream `#hasReplayUnsafeOutput`). `reset_for_retry` keeps the
		// user entry.
		if auto_retry
			&& from_stream
			&& !message_ended
			&& replay_safe
			&& is_retryable_stream_error(&error)
			&& attempt < MAX_RETRY_ATTEMPTS
			&& !control.aborted()
			&& !control.closed()
		{
			attempt += 1;
			let delay_ms = 1000u64 << (attempt - 1).min(3);
			sink.send(json!({
				"type": "auto_retry_start",
				"attempt": attempt,
				"maxAttempts": MAX_RETRY_ATTEMPTS,
				"delayMs": delay_ms,
				"errorMessage": error,
			}));
			let token = CancellationToken::new();
			{
				let mut guard = session
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				guard.retry_abort = Some(token.clone());
			}
			let mut cancelled = false;
			for _ in 0..delay_ms.div_ceil(50) {
				if token.is_cancelled() || control.aborted() || control.closed() {
					cancelled = true;
					break;
				}
				thread::sleep(Duration::from_millis(50));
			}
			{
				let mut guard = session
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				guard.retry_abort = None;
			}
			if cancelled {
				sink.send(json!({
					"type": "auto_retry_end",
					"success": false,
					"attempt": attempt,
					"finalError": error,
				}));
				outcome.error = Some(error);
				break;
			}
			prepared.reset_for_retry(&input, &request.parts);
			// Give each retry its own token, re-registered so `abort` still reaches it.
			let retry_token = CancellationToken::new();
			request.cancellation_token = Some(retry_token.clone());
			prepared.token = retry_token.clone();
			active.begin(generation, retry_token.clone(), steer.clone());
			if !control.install_token(generation, retry_token) {
				// The run was aborted or superseded during the backoff.
				outcome.aborted = true;
				break;
			}
			continue;
		}
		if attempt > 0 {
			sink.send(json!({
				"type": "auto_retry_end",
				"success": false,
				"attempt": attempt,
				"finalError": error,
			}));
		}
		outcome.error = Some(error);
		break;
	}
	// Keep a local abort from the retry path: a superseded run may be neither
	// aborted nor closed yet must still not compact or continue.
	outcome.aborted = outcome.aborted || control.aborted() || control.closed();
	{
		let mut guard = session
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		if let Some(error) = guard.take_plan_yolo_commit_error() {
			if let Some(id) = guard.record_plan_yolo_commit_failure(&error) {
				prepared.parent_id = Some(id);
			}
			outcome.error.get_or_insert(error);
		}
		let finish_error = guard.finish_turn(&mut prepared, &outcome).err().map(|error| error.to_string());
		if let Some(error) = finish_error {
			outcome.error.get_or_insert(error);
		}
		// Drain goal persistence and complete-exit after the turn settles, so a
		// goal tool call cannot lose its `goal_updated`/terminal metric.
		for frame in guard.finish_goal_turn() {
			sink.send(frame);
		}
	}
	// TS `AutoLearnController` auto-continue arm: one isolated capture run after
	// a substantive successful top-level turn. The source journal never sees it.
	let capture = if outcome.error.is_none() && !outcome.aborted {
		let guard = session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let (manage, learn) = guard.autolearn_tool_presence();
		let goal_now = guard.goal.has_goal();
		let plan_active = guard
			.plan_yolo
			.as_ref()
			.is_some_and(|shared| shared.is_armed());
		crate::autolearn::should_capture_turn(
			&guard.config,
			capture_tool_calls,
			false,
			plan_active,
			turn_started_in_goal,
			goal_now,
			manage || learn,
		)
		.then(|| guard.autolearn_capture_request())
	} else {
		None
	};
	if let Some(result) = capture {
		let result = result.and_then(|request| {
			let stream = runner.run(&request)?;
			for event in stream {
				event?;
			}
			Ok(())
		});
		if let Err(error) = result {
			eprintln!("warning: auto-learn capture failed: {error}");
		}
	}
	outcome
}

#[cfg(test)]
mod tool_end_text_tests {
	use super::tool_end_text;

	#[test]
	fn error_appears_once_and_distinct_context_survives() {
		assert_eq!(
			tool_end_text("read failed: no such file", Some("read failed: no such file")),
			"read failed: no such file"
		);
		assert_eq!(
			tool_end_text("exit code 1", Some("command not found: nope")),
			"exit code 1\ncommand not found: nope"
		);
		assert_eq!(
			tool_end_text("context: denied", Some("denied")),
			"context: denied\ndenied"
		);
	}
}

#[cfg(test)]
mod retry_policy_tests {
	use super::is_retryable_stream_error;

	#[test]
	fn transient_provider_failures_retry() {
		for error in [
			"pi-agent run failed: 503 Service Unavailable",
			"pi-agent run failed: 429 rate limit exceeded",
			"pi-agent run failed: connection reset by peer",
			"pi-agent run failed: stream ended before completion",
		] {
			assert!(is_retryable_stream_error(error), "{error} should retry");
		}
	}

	#[test]
	fn thinking_loop_failures_retry() {
		let error = pi_agent::provider::thinking_loop::thinking_loop_error_message(
			"8 near-identical segments within the last 24",
		);
		assert!(is_retryable_stream_error(&error), "{error} should retry");
	}

	#[test]
	fn permanent_failures_never_retry() {
		for error in [
			"pi-agent run failed: 401 Unauthorized: invalid api key",
			"pi-agent run failed: 403 Forbidden",
			"pi-agent run failed: 400 invalid_request_error",
			"pi-agent run failed: context length exceeded",
			"pi-agent run failed: model does not support image input",
			crate::deadline::TIMEOUT_MESSAGE,
			"interrupted",
			"pi-agent run failed: something nobody classified",
		] {
			assert!(!is_retryable_stream_error(error), "{error} must not retry");
		}
	}
}

#[cfg(test)]
mod bash_origin_tests {
	use super::BashOrigin;

	fn sample_origin() -> BashOrigin {
		BashOrigin {
			session_id:  "session-a".to_string(),
			leaf_id:     Some("leaf-a".to_string()),
			epoch:       7,
			turn_active: false,
		}
	}

	#[test]
	fn bash_result_is_recorded_only_in_its_originating_session_and_branch() {
		let origin = sample_origin();
		assert!(origin.record_allowed("session-a", Some("leaf-a"), 7, false));

		// NewSession/SwitchSession/Fork produce a different session id.
		assert!(!origin.record_allowed("session-b", Some("leaf-a"), 7, false));
		assert!(!origin.record_allowed("session-b", Some("leaf-b"), 8, false));

		// Branch moves the leaf; a transition epoch bump alone is also enough.
		assert!(!origin.record_allowed("session-a", Some("leaf-b"), 7, false));
		assert!(!origin.record_allowed("session-a", Some("leaf-a"), 8, false));

		// A prompt started after the bash command, or one that was already live.
		assert!(!origin.record_allowed("session-a", Some("leaf-a"), 7, true));
		let started_during_turn = BashOrigin { turn_active: true, ..sample_origin() };
		assert!(!started_during_turn.record_allowed("session-a", Some("leaf-a"), 7, false));
	}
}

#[cfg(test)]
mod run_control_tests {
	use super::{Boundary, RunControl};
	use crate::rpc::session::TurnInput;
	use pi_agent::CancellationToken;

	fn input(text: &str) -> TurnInput {
		TurnInput { text: text.to_string(), images: Vec::new(), continuation: false }
	}

	#[test]
	fn begin_run_refuses_after_close() {
		let control = RunControl::default();
		control.close();
		assert!(control.begin_run().is_err(), "EOF is sticky: no new run");
		assert!(!control.stream());
	}

	#[test]
	fn abort_cancels_the_installed_token() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		let token = CancellationToken::new();
		assert!(control.install_token(generation, token.clone()));
		assert!(control.abort());
		assert!(token.is_cancelled(), "the live turn's token is cancelled");
	}

	#[test]
	fn a_token_installed_after_abort_is_cancelled_instead_of_adopted() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		assert!(control.abort());
		let late = CancellationToken::new();
		assert!(!control.install_token(generation, late.clone()));
		assert!(late.is_cancelled(), "an abort that raced the provider request still cancels it");
	}

	#[test]
	fn begin_run_retires_the_previous_token() {
		let control = RunControl::default();
		let first = control.begin_run().expect("first");
		let token = CancellationToken::new();
		assert!(control.install_token(first, token.clone()));
		let _second = control.begin_run().expect("replacement run");
		assert!(token.is_cancelled(), "a superseded run cannot keep its token");
	}

	#[test]
	fn a_superseded_worker_neither_drains_nor_ends_the_run() {
		let control = RunControl::default();
		let stale = control.begin_run().expect("old run");
		let _current = control.begin_run().expect("new run");
		let mut drained = false;
		let mut emitted = false;
		let mut cleared = false;
		let boundary = control.boundary(
			stale,
			|| {
				drained = true;
				Some(input("queued"))
			},
			|| emitted = true,
			|_| cleared = true,
		);
		assert!(matches!(boundary, Boundary::Superseded));
		assert!(!drained, "a stale worker must not consume the new run's queue");
		assert!(!emitted, "a stale worker must not emit agent_end");
		assert!(!cleared, "a stale worker must not clear the new run's queue");
		assert!(control.stream(), "the new run is still live");
	}

	#[test]
	fn a_replacement_runs_next_and_keeps_the_run_live() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		let token = CancellationToken::new();
		assert!(control.install_token(generation, token.clone()));
		assert!(control.replace(input("next")).is_ok());
		assert!(token.is_cancelled(), "the replaced turn is cancelled");
		let mut drained = false;
		let mut cleared = false;
		let boundary = control.boundary(
			generation,
			|| {
				drained = true;
				None
			},
			|| {},
			|_| cleared = true,
		);
		assert!(matches!(boundary, Boundary::Replacement(_)), "the replacement wins");
		if let Boundary::Replacement(next) = boundary {
			assert_eq!(next.text, "next");
		}
		assert!(!drained, "a replacement does not wait for the queue drain");
		assert!(cleared, "the aborted run's queue dies with it");
		assert!(control.stream(), "the replacement keeps the run live");
	}

	#[test]
	fn close_outranks_a_pending_replacement() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		assert!(control.replace(input("next")).is_ok());
		control.close();
		let mut emitted = false;
		let boundary =
			control.boundary(generation, || Some(input("queued")), || emitted = true, |_| {});
		assert!(matches!(boundary, Boundary::End));
		assert!(emitted, "shutdown still ends the run exactly once");
		assert!(!control.stream());
		assert!(control.replace(input("after eof")).is_err(), "nothing may be replaced after EOF");
	}

	#[test]
	fn a_queued_follow_up_cannot_slip_past_the_run_end() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		let mut queued = Vec::new();
		assert!(
			control
				.admit_follow_up(input("queued"), |input| {
					queued.push(input);
				})
				.is_ok()
		);
		assert!(matches!(
			control.boundary(generation, || queued.pop(), || {}, |_| {}),
			Boundary::Turn(_)
		));
		assert!(matches!(
			control.boundary(generation, || queued.pop(), || {}, |_| {}),
			Boundary::End
		));
		assert!(
			control
				.admit_follow_up(input("late"), |input| {
					queued.push(input);
				})
				.is_err(),
			"after the run ends a command starts a fresh run instead of queueing into a dead worker"
		);
	}

	#[test]
	fn a_follow_up_racing_the_commit_is_decided_after_the_release() {
		use std::sync::{Arc, mpsc};
		use std::time::Duration;

		let control = Arc::new(RunControl::default());
		let generation = control.begin_run().expect("run");
		// The participant is started from inside the commit, so its admission attempt
		// can only run once that lock is released: it must see the finished run and be
		// refused instead of being queued into a worker that already ended.
		let (go_tx, go_rx) = mpsc::channel::<()>();
		let (done_tx, done_rx) = mpsc::channel::<bool>();
		let participant = {
			let control = Arc::clone(&control);
			std::thread::spawn(move || {
				go_rx.recv().expect("commit signalled");
				let mut queue = Vec::new();
				let admitted = control
					.admit_follow_up(input("racing follow-up"), |input| {
						queue.push(input);
					})
					.is_ok();
				done_tx.send(admitted).expect("report admission");
				queue
			})
		};
		let boundary = control.boundary(
			generation,
			|| None,
			|| {},
			|_| {
				go_tx.send(()).expect("start the participant");
			},
		);
		assert!(matches!(boundary, Boundary::End));
		let admitted = done_rx
			.recv_timeout(Duration::from_secs(10))
			.expect("participant finished");
		assert!(!admitted, "a follow-up that races the commit is refused");
		assert!(participant.join().expect("participant thread").is_empty(), "nothing was queued");
		assert!(!control.stream(), "the run is over");
	}

	#[test]
	fn an_old_worker_never_clears_the_new_runs_queue() {
		let control = RunControl::default();
		let stale = control.begin_run().expect("old run");
		let _current = control.begin_run().expect("new run");
		let mut queue = Vec::new();
		assert!(
			control
				.admit_follow_up(input("new run follow-up"), |input| {
					queue.push(input);
				})
				.is_ok()
		);
		let mut cleared = false;
		let boundary = control.boundary(
			stale,
			|| None,
			|| {},
			|_| {
				cleared = true;
				queue.clear();
			},
		);
		assert!(matches!(boundary, Boundary::Superseded));
		assert!(!cleared, "the stale worker must not clear the new run's queue");
		assert_eq!(queue.len(), 1, "the admitted follow-up survives the old worker");
		assert!(control.stream(), "the new run is still live");
	}

	#[test]
	fn a_failed_prompt_does_not_leave_the_run_busy() {
		let control = RunControl::default();
		let failed = control.begin_run().expect("reserve the run");
		// Preparation failed (invalid prompt or image): no worker will ever exist.
		assert!(control.abandon_run(failed));
		assert!(!control.stream(), "no phantom live run blocks the next prompt");
		let next = control.begin_run().expect("the next prompt is admitted");
		assert_ne!(next, failed);
		assert!(control.stream());
	}

	#[test]
	fn abandon_run_never_disturbs_a_newer_generation() {
		let control = RunControl::default();
		let stale = control.begin_run().expect("old run");
		let _current = control.begin_run().expect("new run");
		assert!(!control.abandon_run(stale));
		assert!(control.stream(), "the newer run stays live");
	}

	#[test]
	fn abandon_run_never_resurrects_a_closed_transport() {
		let control = RunControl::default();
		let generation = control.begin_run().expect("run");
		control.close();
		assert!(!control.abandon_run(generation));
		assert!(!control.stream());
		assert!(control.begin_run().is_err());
	}
}

#[cfg(test)]
mod auto_compaction_action_tests {
	use super::*;
	use crate::config::CompactionConfig;

	fn action(order: Option<&[&str]>) -> &'static str {
		let compaction = CompactionConfig {
			method_order: order
				.map(|names| names.iter().map(|name| (*name).to_string()).collect()),
			..CompactionConfig::default()
		};
		crate::rpc::session::auto_compaction_action_for(&compaction)
	}

	#[test]
	fn frames_name_the_action_the_boundary_will_run() {
		// Unset order keeps the legacy context-full summary payload.
		assert_eq!(action(None), AUTO_SUMMARY_ACTION);
		assert_eq!(action(Some(&["shake"])), "shake");
		assert_eq!(action(Some(&["soft", "shake"])), "soft");
		// Summarizer-class entries still need the model summary, even when a
		// later local method is configured; only a first-position local method
		// names the action.
		assert_eq!(action(Some(&["handoff", "shake"])), AUTO_SUMMARY_ACTION);
		assert_eq!(action(Some(&["remote", "snapcompact", "handoff"])), AUTO_SUMMARY_ACTION);
		// Unknown names are filtered, so the first runnable method still names
		// the action that will run.
		assert_eq!(action(Some(&["snapcompact", "soft"])), "snapcompact");
		assert_eq!(action(Some(&[])), AUTO_SUMMARY_ACTION);
		assert_eq!(AUTO_SUMMARY_ACTION, "context-full");
	}
}

#[cfg(test)]
mod negotiate_protocol_tests {
	use super::*;

	#[test]
	fn negotiation_accepts_every_supported_version() {
		for version in SUPPORTED_PROTOCOL_VERSIONS {
			let data = negotiate_protocol_data(i64::from(version)).expect("supported version");
			assert_eq!(data, json!({ "protocolVersion": version }));
		}
	}

	#[test]
	fn negotiation_rejects_versions_outside_the_supported_set() {
		for version in [0_i64, 3, -1] {
			let error = negotiate_protocol_data(version).expect_err("unsupported version");
			assert_eq!(error, format!("Unsupported protocol version: {version}"));
		}
	}
}

#[cfg(test)]
mod host_tests {
	use std::{
		io::BufRead,
		path::PathBuf,
		sync::{Arc, Mutex},
		time::{Duration, Instant},
	};

	use futures::executor::block_on;
	use pi_agent::{
		CancellationToken,
		supervisor::SubagentObserver,
		tools::ask::{AskChannel, AskOutcome, AskQuestion},
	};
	use serde_json::{Value, json};

	use super::{RpcHost, RPC_STDIO_CLIENT};
	use crate::{
		agent::{AgentRunner, EventStream, RunRequest},
		approve::ApprovalMode,
		catalog::Catalog,
		config::Config,
		prompts::Prompts,
		rpc::{
			auth::CredentialResolver,
			input::{DENIED_UNATTENDED, RpcApprovalInput, RpcAskChannel},
			session::{FrameSink, RpcLaunch},
		},
		session::SessionOptions,
		skills::{LoadOptions, SkillSnapshot},
	};

	const CLIENT: &str = RPC_STDIO_CLIENT;

	struct NoopRunner;

	impl AgentRunner for NoopRunner {
		fn run(&self, _request: &RunRequest) -> crate::Result<EventStream> {
			Err(crate::Error::new("test runner never streams"))
		}
	}

	struct NoopObserver;

	impl SubagentObserver for NoopObserver {
		fn observe(&self, _event: &pi_agent::supervisor::SubagentEvent) {}
	}

	struct NoopResolver;

	impl CredentialResolver for NoopResolver {
		fn api_key(
			&self,
			_provider: &str,
			_session_id: Option<&str>,
			_cancel: &crate::auth::http::Cancel,
		) -> std::result::Result<Option<String>, crate::auth::error::AuthError> {
			Ok(None)
		}

		fn peek_api_key(
			&self,
			_provider: &str,
		) -> std::result::Result<Option<String>, crate::auth::error::AuthError> {
			Ok(None)
		}
	}

	#[derive(Default)]
	struct CaptureSink(Mutex<Vec<Value>>);

	impl CaptureSink {
		fn frames(&self) -> Vec<Value> {
			self.0.lock().expect("capture sink").clone()
		}

		fn wait_for(&self, predicate: impl Fn(&Value) -> bool) -> Value {
			let deadline = Instant::now() + Duration::from_secs(2);
			loop {
				if let Some(frame) = self.frames().iter().find(|frame| predicate(frame)) {
					return frame.clone();
				}
				assert!(Instant::now() < deadline, "frame never arrived");
				std::thread::sleep(Duration::from_millis(10));
			}
		}
	}

	impl FrameSink for CaptureSink {
		fn send(&self, frame: Value) {
			self.0.lock().expect("capture sink").push(frame);
		}
	}

	fn wait_until(mut condition: impl FnMut() -> bool) {
		let deadline = Instant::now() + Duration::from_secs(2);
		while !condition() {
			assert!(Instant::now() < deadline, "condition never became true");
			std::thread::sleep(Duration::from_millis(10));
		}
	}

	fn test_host() -> (RpcHost, Arc<CaptureSink>, PathBuf) {
		test_host_with_runner(Arc::new(NoopRunner))
	}

	fn test_host_with_runner(runner: Arc<dyn AgentRunner>) -> (RpcHost, Arc<CaptureSink>, PathBuf) {
		let dir = std::env::temp_dir().join(format!(
			"aragent-rpc-host-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("temp dir");
		let sink = Arc::new(CaptureSink::default());
		let launch = RpcLaunch {
			runner,
			config: Config::default(),
			cwd: dir.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(dir.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: dir.join("agent.db"),
			approval_mode: ApprovalMode::AlwaysAsk,
			allow: Vec::new(),
			model: Some("local/mock-model".to_string()),
			provider: Some("local".to_string()),
			api_key: Some("sk-test".to_string()),
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 4,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: false,
				cwd: dir.clone(),
				model: None,
				provider: None,
				dir: None,
				id: None,
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: Some(Arc::new(|_| true)),
		};
		let host = RpcHost::start(launch, sink.clone(), CLIENT).expect("host starts");
		(host, sink, dir)
	}

	fn response(sink: &CaptureSink, id: &str) -> Value {
		sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == id)
	}

	#[test]
	fn host_dispatches_commands_and_serves_rebind_snapshots() {
		let (mut host, sink, dir) = test_host();
		// The host announces its transport bounds before any command.
		assert_eq!(sink.frames()[0]["type"], "ready");

		// D56: one controlling client, same-id rebind stays idempotent.
		assert_eq!(host.controlling_client().as_deref(), Some(CLIENT));
		assert!(host.claim_client(CLIENT).is_ok());
		let refusal = host.claim_client("other-client").expect_err("second client refused");
		assert_eq!(refusal.code, "busy");

		host.send_command(
			CLIENT,
			json!({ "type": "negotiate_protocol", "id": "n1", "protocolVersion": 2 }),
		)
		.expect("negotiate");
		let negotiated = response(&sink, "n1");
		assert_eq!(negotiated["success"], true);
		assert_eq!(negotiated["data"]["protocolVersion"], 2);

		host.send_command(CLIENT, json!({ "type": "get_state", "id": "s1" }))
			.expect("get_state");
		let state = response(&sink, "s1");
		assert_eq!(state["success"], true);
		assert_eq!(state["data"]["isStreaming"], false);
		assert!(state["data"]["sessionId"].is_string());

		host.send_command(CLIENT, json!({ "type": "get_messages", "id": "m1" }))
			.expect("get_messages");
		let messages = response(&sink, "m1");
		assert_eq!(messages["success"], true);
		assert!(messages["data"]["messages"].is_array());

		// Rebind snapshot helpers return the same payloads without a command id,
		// and stay gated to the controlling client.
		let rebound_state = host.state_json(CLIENT).expect("state snapshot");
		assert_eq!(rebound_state["sessionId"], state["data"]["sessionId"]);
		let rebound_messages = host.messages_json(CLIENT).expect("messages snapshot");
		assert_eq!(rebound_messages["messages"], messages["data"]["messages"]);
		assert_eq!(
			host.state_json("other-client")
				.expect_err("foreign snapshot refused")
				.code,
			"busy"
		);

		for (command, id, message) in [
			("prompt", "p1", "hello"),
			("steer", "t1", "hello"),
			("follow_up", "f1", "hello"),
		] {
			host.send_command(
				CLIENT,
				json!({ "type": command, "id": id, "message": message }),
			)
			.expect("prompt entry");
			// The worker may emit its own error frame for the same id before the
			// command thread's success response: wait for the acknowledgement.
			let response = sink.wait_for(|frame| {
				frame["type"] == "response" && frame["id"] == id && frame["success"] == true
			});
			assert_eq!(response["success"], true, "{command} response: {response}");
			assert_eq!(response["command"], command);
		}

		host.send_command(CLIENT, json!({ "type": "abort", "id": "a1" }))
			.expect("abort");
		assert_eq!(response(&sink, "a1")["success"], true);

		host.finish();
		drop(host);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn background_transition_denies_dialogs_with_denied_unattended() {
		let (mut host, sink, dir) = test_host();
		let ui = Arc::clone(&host.ui);
		// A dialog already on screen is failed as soon as the UI backgrounds.
		let pending = {
			let ui = Arc::clone(&ui);
			std::thread::spawn(move || {
				ui.request(
					json!({ "method": "confirm", "title": "Approve", "message": "go?" }),
					Some(Duration::from_secs(30)),
				)
			})
		};
		wait_until(|| ui.pending_dialogs() == 1);
		let started = Instant::now();
		host.set_foreground_active(false);
		assert!(pending.join().expect("dialog thread").is_none());
		assert!(started.elapsed() < Duration::from_secs(1), "pending dialog denied instantly");

		// The host was told why, with no dialog payload.
		let denial = sink.wait_for(|frame| {
			frame["method"] == "cancel" && frame["reason"] == DENIED_UNATTENDED
		});
		assert!(denial["targetId"].is_string(), "deny frame names the dialog");
		assert!(denial.get("title").is_none() && denial.get("options").is_none());

		// An incoming request is denied before a dialog can be shown.
		let started = Instant::now();
		assert!(
			ui.request(json!({ "method": "confirm", "title": "x" }), Some(Duration::from_secs(30)))
				.is_none()
		);
		assert!(started.elapsed() < Duration::from_secs(1), "incoming dialog denied instantly");
		assert_eq!(ui.pending_dialogs(), 0);

		// The approval gate surfaces the typed reason through the tool error path.
		let mut approval = RpcApprovalInput::new(Arc::clone(&ui), None);
		let error = approval.fill_buf().expect_err("approval denied");
		assert_eq!(error.to_string(), DENIED_UNATTENDED);

		// The ask gate fails closed without emitting a select/editor dialog.
		let ask = RpcAskChannel::new(Arc::clone(&ui));
		let question = AskQuestion {
			id: "q1".to_string(),
			question: "Ship it?".to_string(),
			header: None,
			options: Vec::new(),
			multi: false,
			recommended: None,
		};
		let outcome = block_on(ask.ask(&[question], CancellationToken::new()));
		assert_eq!(outcome, AskOutcome::Cancelled);
		assert!(
			!sink
				.frames()
				.iter()
				.any(|frame| frame["method"] == "select" || frame["method"] == "editor"),
			"no ask dialog reaches a backgrounded host"
		);

		// Foreground again: new dialogs flow, the denied one stays denied.
		host.set_foreground_active(true);
		assert!(ui.foreground_active());
		let answered = {
			let ui = Arc::clone(&ui);
			std::thread::spawn(move || {
				ui.request(json!({ "method": "confirm", "title": "again" }), Some(Duration::from_secs(5)))
			})
		};
		let request = sink.wait_for(|frame| {
			frame["method"] == "confirm" && frame["title"] == "again"
		});
		let id = request["id"].as_str().expect("dialog id").to_string();
		assert!(ui.handle(crate::rpc::types::RpcExtensionUiResponse {
			id,
			value: None,
			confirmed: Some(true),
			cancelled: false,
			timed_out: None,
		}));
		assert_eq!(answered.join().expect("dialog thread").expect("answer").confirmed, Some(true));

		host.finish();
		drop(host);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn switching_sessions_does_not_append_an_in_flight_bash_result() {
		let (mut host, sink, dir) = test_host();
		host.send_command(
			CLIENT,
			json!({
				"type": "bash",
				"id": "bash-in-flight",
				"command": "sleep 1; echo stale-bash-output",
				"excludeFromContext": false,
			}),
		)
		.expect("start bash");
		// The command is captured before this transition; its completion lands
		// after the new session owns the transcript and must be dropped.
		host.send_command(CLIENT, json!({ "type": "new_session", "id": "new-1" }))
			.expect("new session");
		let _ = sink.wait_for(|frame| {
			frame["type"] == json!("response") && frame["id"] == json!("bash-in-flight")
		});
		let messages = host.messages_json(CLIENT).expect("messages");
		assert!(
			!messages.to_string().contains("stale-bash-output"),
			"a stale bash result must not join the new session: {messages}"
		);
		host.finish();
		drop(host);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn writerless_host_still_sends_every_frame_through_the_sink() {
		// Guards the transport-neutral claim: no stdout handle is involved; the
		// injected sink receives ready, responses and the denial frame.
		let (mut host, sink, dir) = test_host();
		host.set_foreground_active(false);
		let _ = host.send_command(CLIENT, json!({ "type": "get_state", "id": "z1" }));
		assert_eq!(response(&sink, "z1")["success"], true);
		host.finish();
		drop(host);
		let _ = std::fs::remove_dir_all(&dir);
	}

	struct TimedUsageRunner;

	impl AgentRunner for TimedUsageRunner {
		fn run(&self, _request: &RunRequest) -> crate::Result<EventStream> {
			let mut msg = pi_agent::Message::assistant("ok");
			msg.usage = Some(pi_agent::TokenUsage {
				input:        10,
				output:       40,
				total_tokens: 50,
				..Default::default()
			});
			let end_msg = msg.clone();
			let iter = [
				Ok(crate::agent::Event::MessageStart { role: "assistant".to_string() }),
				Ok(crate::agent::Event::MessageUpdate { delta: "ok".to_string() }),
			]
			.into_iter()
			.chain(std::iter::once_with(move || {
				std::thread::sleep(Duration::from_millis(5));
				Ok(crate::agent::Event::message_end(msg))
			}))
			.chain([
				Ok(crate::agent::Event::turn_end(end_msg.clone(), Vec::new(), "stop")),
				Ok(crate::agent::Event::agent_end(vec![end_msg])),
			]);
			Ok(Box::new(iter))
		}
	}

	#[test]
	fn message_end_includes_duration_and_tokens_per_second() {
		let (mut host, sink, dir) = test_host_with_runner(Arc::new(TimedUsageRunner));
		host.send_command(CLIENT, json!({ "type": "prompt", "id": "p1", "message": "hi" }))
			.expect("prompt");
		assert_eq!(response(&sink, "p1")["success"], true);
		let msg_end = sink.wait_for(|frame| frame["type"] == "message_end");
		assert!(msg_end["message"]["durationMs"].as_u64().is_some_and(|ms| ms > 0), "{msg_end}");
		assert!(
			msg_end["message"]["tokensPerSecond"].as_f64().is_some_and(|tps| tps > 0.0),
			"{msg_end}"
		);
		let _ = sink.wait_for(|frame| frame["type"] == "agent_end");
		let state = host.state_json(CLIENT).expect("state");
		assert!(state["tokensPerSecond"].as_f64().is_some_and(|tps| tps > 0.0), "{state}");
		host.finish();
		drop(host);
		let _ = std::fs::remove_dir_all(&dir);
	}
}
