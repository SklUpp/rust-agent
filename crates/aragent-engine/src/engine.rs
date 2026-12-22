use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
	domain::{
		AgentEvent, ApiError, AssistantMessageData, ErrorCode, EventKind, JournalEvent, Message,
		ModelDelta, ModelRequest, Result, SessionSnapshot, ToolCall, ToolResultData,
		TurnFinishedData, TurnStatus, UserMessageData, unique_id, validate_session_id,
	},
	policy::PolicyAction,
	ports::{
		ApprovalDecision, ApprovalPort, ApprovalPrompt, CancelSignal, DeltaCallback, EventSink,
		ModelGateway, OpenedSession, Policy, SessionLog, SessionWriter, Shell, Workspace,
		ensure_known_tool, history_from_events, interrupted_tool_calls, interrupted_turns,
		is_cancelled, sanitize_history, tool_definitions, tool_result_text,
	},
	protocol::{
		ApprovalRespondParams, SessionCreateParams, SessionDeleteParams, SessionForkParams,
		SessionOpenParams, SessionRenameParams, TurnCancelParams, TurnPromptParams, invalid_method,
		parse_params,
	},
};

/// Tunables shared by the engine and host adapters.
#[derive(Debug, Clone)]
pub struct EngineConfig {
	pub max_steps: usize,
	pub max_output_bytes: usize,
	pub max_text_bytes: usize,
	pub default_workspace: String,
	pub system_prompt: String,
}

impl Default for EngineConfig {
	fn default() -> Self {
		Self {
			max_steps:         8,
			max_output_bytes:  262_144,
			max_text_bytes:    1_048_576,
			default_workspace: "default".to_string(),
			system_prompt:     "You are a coding agent. Use the provided tools to inspect and modify files inside the workspace; never invent tool results.".to_string(),
		}
	}
}

type CancelSlot = Arc<Mutex<Option<watch::Sender<bool>>>>;

const SHUTDOWN_TURN_GRACE: Duration = Duration::from_secs(1);

fn signal_cancel(cancel_slot: &CancelSlot) {
	if let Some(cancel) = cancel_slot
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.as_ref()
	{
		let _ = cancel.send(true);
	}
}

enum ActorCommand {
	Prompt { input: TurnPromptInput, reply: oneshot::Sender<Result<(String, Option<u64>)>> },
	Rename { title: String, reply: oneshot::Sender<Result<()>> },
	Shutdown { reply: oneshot::Sender<()> },
}

enum TurnInterrupt {
	Finished(Result<()>),
	Shutdown,
}

struct TurnPromptInput {
	prompt_id: String,
	text: String,
	model: String,
}

#[derive(Clone)]
struct PromptRecord {
	text: String,
	turn_id: String,
	seq: Option<u64>,
}

struct ActiveSession {
	session_id: String,
	tx: mpsc::Sender<ActorCommand>,
	join: tokio::task::JoinHandle<()>,
	cancel_slot: CancelSlot,
}

/// One active session actor. It is the only owner of the writable journal
/// writer, so switching or deleting a session deterministically releases the
/// sidecar lock.
struct SessionActor {
	session_id: String,
	writer: Box<dyn SessionWriter>,
	history: Vec<Message>,
	prompt_records: HashMap<String, PromptRecord>,
	model: Arc<dyn ModelGateway>,
	workspace: Arc<dyn Workspace>,
	shell: Arc<dyn Shell>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	sink: Arc<dyn EventSink>,
	config: EngineConfig,
	running: Arc<AtomicBool>,
	cancel_slot: CancelSlot,
}

impl SessionActor {
	fn new(
		session_id: String,
		writer: Box<dyn SessionWriter>,
		history: Vec<Message>,
		prompt_records: HashMap<String, PromptRecord>,
		model: Arc<dyn ModelGateway>,
		workspace: Arc<dyn Workspace>,
		shell: Arc<dyn Shell>,
		policy: Arc<dyn Policy>,
		approval: Arc<dyn ApprovalPort>,
		sink: Arc<dyn EventSink>,
		config: EngineConfig,
		running: Arc<AtomicBool>,
		cancel_slot: CancelSlot,
	) -> Self {
		Self {
			session_id,
			writer,
			history,
			prompt_records,
			model,
			workspace,
			shell,
			policy,
			approval,
			sink,
			config,
			running,
			cancel_slot,
		}
	}

	async fn run(mut self, mut rx: mpsc::Receiver<ActorCommand>) {
		while let Some(command) = rx.recv().await {
			match command {
				ActorCommand::Shutdown { reply } => {
					let _ = reply.send(());
					break;
				},
				ActorCommand::Rename { title, reply } => {
					// Adapted from legacy title_change append (crates/aragent/src/rpc/session.rs:4015-4038, kept in place): the durable entry replays in order, so the latest rename wins in listings.
					let result = self
						.append_event(EventKind::SessionRenamed { title })
						.await
						.map(|_| ());
					let _ = reply.send(result);
				},
				ActorCommand::Prompt { input, reply } => {
					let existing = self.prompt_records.get(&input.prompt_id).map(|record| {
						if record.text == input.text {
							Ok((record.turn_id.clone(), record.seq))
						} else {
							Err(ApiError::conflict("prompt_id already used with different text"))
						}
					});
					if let Some(result) = existing {
						let _ = reply.send(result);
						continue;
					}
					if let Err(error) = validate_prompt(&input, self.config.max_text_bytes) {
						let _ = reply.send(Err(error));
						continue;
					}
					let turn_id = unique_id("t");
					self.running.store(true, Ordering::SeqCst);
					let append = self
						.append_event(EventKind::UserMessage {
							turn_id: turn_id.clone(),
							data: UserMessageData {
								text: input.text.clone(),
								prompt_id: Some(input.prompt_id.clone()),
							},
						})
						.await;
					let user_seq = match append {
						Ok(event) => Some(event.seq),
						Err(error) => {
							self.running.store(false, Ordering::SeqCst);
							let _ = reply.send(Err(error));
							continue;
						},
					};
					self.prompt_records.insert(
						input.prompt_id.clone(),
						PromptRecord {
							text: input.text.clone(),
							turn_id: turn_id.clone(),
							seq: user_seq,
						},
					);
					let (cancel_tx, cancel_rx) = watch::channel(false);
					*self.lock_cancel_slot() = Some(cancel_tx);
					let _ = reply.send(Ok((turn_id.clone(), user_seq)));
					self.emit(AgentEvent::TurnStarted {
						session_id: self.session_id.clone(),
						turn_id: turn_id.clone(),
					});
					let outcome = self
						.run_turn_interactive(&input, &turn_id, cancel_rx, &mut rx)
						.await;
					match outcome {
						TurnInterrupt::Finished(result) => {
							if let Err(error) = result {
								let _ = self
									.finish_turn(&turn_id, TurnStatus::Failed, Some(error), None)
									.await;
							}
							*self.lock_cancel_slot() = None;
							self.running.store(false, Ordering::SeqCst);
						},
						TurnInterrupt::Shutdown => {
							*self.lock_cancel_slot() = None;
							self.running.store(false, Ordering::SeqCst);
							break;
						},
					}
				},
			}
		}
	}

	async fn run_turn_interactive(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		cancel: CancelSignal,
		rx: &mut mpsc::Receiver<ActorCommand>,
	) -> TurnInterrupt {
		let records = self.prompt_records.clone();
		let cancel_slot = self.cancel_slot.clone();
		let turn = self.run_turn(input, turn_id, cancel);
		tokio::pin!(turn);
		loop {
			tokio::select! {
				result = &mut turn => return TurnInterrupt::Finished(result),
				command = rx.recv() => {
					match command {
						Some(ActorCommand::Prompt { input, reply }) => {
							let response = match records.get(&input.prompt_id) {
								Some(record) if record.text == input.text => Ok((record.turn_id.clone(), record.seq)),
								Some(_) => Err(ApiError::conflict("prompt_id already used with different text")),
								None => Err(ApiError::conflict("a turn is already running")),
							};
							let _ = reply.send(response);
						},
						Some(ActorCommand::Rename { reply, .. }) => {
							let _ = reply.send(Err(ApiError::conflict("a turn is already running")));
						},
						Some(ActorCommand::Shutdown { reply }) => {
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							let _ = reply.send(());
							return TurnInterrupt::Shutdown;
						},
						None => {
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							return TurnInterrupt::Shutdown;
						},
					}
				},
			}
		}
	}

	fn lock_cancel_slot(&self) -> std::sync::MutexGuard<'_, Option<watch::Sender<bool>>> {
		self
			.cancel_slot
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn emit(&self, event: AgentEvent) {
		self.sink.emit(event);
	}

	async fn append_event(&mut self, kind: EventKind) -> Result<JournalEvent> {
		let event = self.writer.append(kind).await?;
		self.apply_history(&event);
		self.emit_journal_event(&event);
		Ok(event)
	}

	fn apply_history(&mut self, event: &JournalEvent) {
		match &event.kind {
			EventKind::UserMessage { data, .. } => {
				self.history.push(Message::user(data.text.clone()));
			},
			EventKind::AssistantMessage { data, .. } => {
				self
					.history
					.push(Message::assistant(data.text.clone(), data.tool_calls.clone()));
			},
			EventKind::ToolResult { data, .. } => {
				self
					.history
					.push(Message::tool(data.call_id.clone(), tool_result_text(data)));
			},
			EventKind::TurnFinished { .. } => {},
			// Non-message journal kinds are folded out of history (cf. omp2 fold ignoring unknown kinds, ~/tmp/omp2-blyzer/crates/session/src/fold.rs:23-36).
			EventKind::SessionRenamed { .. } => {},
		}
	}

	fn emit_journal_event(&self, event: &JournalEvent) {
		if let Some(live) = project_journal_event(&self.session_id, event) {
			self.emit(live);
		}
	}

	async fn finish_turn(
		&mut self,
		turn_id: &str,
		status: TurnStatus,
		error: Option<ApiError>,
		reason: Option<String>,
	) -> Result<()> {
		self
			.append_event(EventKind::TurnFinished {
				turn_id: turn_id.to_string(),
				data: TurnFinishedData { status, error, reason },
			})
			.await
			.map(|_| ())
	}

	async fn run_turn(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		cancel: CancelSignal,
	) -> Result<()> {
		let max_steps = self.config.max_steps.max(1);
		let mut steps = 0usize;
		loop {
			if is_cancelled(&cancel) {
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
			if steps >= max_steps {
				return self
					.finish_turn(turn_id, TurnStatus::Failed, None, Some("max_steps".to_string()))
					.await;
			}
			steps += 1;

			let mut messages = Vec::new();
			if !self.config.system_prompt.trim().is_empty() {
				messages.push(Message::system(self.config.system_prompt.clone()));
			}
			messages.extend(sanitize_history(&self.history));
			let request =
				ModelRequest { model: input.model.clone(), messages, tools: tool_definitions() };
			let on_delta: DeltaCallback = {
				let sink = self.sink.clone();
				let session_id = self.session_id.clone();
				let turn_id = turn_id.to_string();
				Arc::new(move |delta: ModelDelta| match delta {
					ModelDelta::Text(text) => {
						if !text.is_empty() {
							sink.emit(AgentEvent::AssistantDelta {
								session_id: session_id.clone(),
								turn_id: turn_id.clone(),
								text,
							});
						}
					},
					ModelDelta::Reasoning(text) => {
						if !text.is_empty() {
							sink.emit(AgentEvent::AssistantReasoningDelta {
								session_id: session_id.clone(),
								turn_id: turn_id.clone(),
								text,
							});
						}
					},
				})
			};
			let response = match self.model.stream(request, cancel.clone(), on_delta).await {
				Ok(response) => response,
				Err(error) => {
					if is_cancelled(&cancel) || error.code == ErrorCode::Cancelled {
						return self
							.finish_turn(
								turn_id,
								TurnStatus::Cancelled,
								None,
								Some("cancelled".to_string()),
							)
							.await;
					}
					return self
						.finish_turn(turn_id, TurnStatus::Failed, Some(error), None)
						.await;
				},
			};
			if is_cancelled(&cancel) {
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}

			let assistant_data = AssistantMessageData {
				text: response.text,
				tool_calls: response.tool_calls,
				reasoning: response.reasoning,
				usage: response.usage,
				model: Some(input.model.clone()),
			};
			if assistant_data.text.trim().is_empty()
				&& assistant_data.reasoning.trim().is_empty()
				&& assistant_data.tool_calls.is_empty()
			{
				return self
					.finish_turn(turn_id, TurnStatus::Completed, None, None)
					.await;
			}
			self
				.append_event(EventKind::AssistantMessage {
					turn_id: turn_id.to_string(),
					data: assistant_data.clone(),
				})
				.await?;

			if assistant_data.tool_calls.is_empty() {
				return self
					.finish_turn(turn_id, TurnStatus::Completed, None, None)
					.await;
			}

			let mut cancelled = false;
			for call in &assistant_data.tool_calls {
				if cancelled || is_cancelled(&cancel) {
					cancelled = true;
					self
						.append_tool_result(turn_id, call, &ToolExecution::failed(ApiError::cancelled()))
						.await?;
					continue;
				}

				let execution = self.execute_call(call, &cancel, &mut cancelled).await?;
				self.append_tool_result(turn_id, call, &execution).await?;
			}

			if cancelled || is_cancelled(&cancel) {
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
		}
	}

	async fn append_tool_result(
		&mut self,
		turn_id: &str,
		call: &ToolCall,
		execution: &ToolExecution,
	) -> Result<()> {
		self
			.append_event(EventKind::ToolResult {
				turn_id: turn_id.to_string(),
				data: ToolResultData {
					call_id: call.id.clone(),
					ok: execution.ok,
					content: execution.content.clone(),
					error: execution.error.clone(),
					truncated: execution.truncated,
					edit_context_before: execution.edit_context_before.clone(),
					edit_context_after: execution.edit_context_after.clone(),
				},
			})
			.await
			.map(|_| ())
	}

	async fn execute_call(
		&mut self,
		call: &ToolCall,
		cancel: &CancelSignal,
		cancelled: &mut bool,
	) -> Result<ToolExecution> {
		if call.id.trim().is_empty() {
			return Ok(ToolExecution::failed(ApiError::invalid_request("missing tool call id")));
		}
		if let Err(error) = validate_tool_arguments(&call.name, &call.arguments, &self.config) {
			return Ok(ToolExecution::failed(error));
		}
		let action = self.policy.evaluate(&call.name, &call.arguments);
		match action {
			PolicyAction::Deny => {
				return Ok(ToolExecution::failed(ApiError::new(
					ErrorCode::Denied,
					"tool denied by policy",
				)));
			},
			PolicyAction::Ask => {
				let prompt = ApprovalPrompt {
					session_id: self.session_id.clone(),
					call_id: call.id.clone(),
					tool: call.name.clone(),
					summary: summarize_tool(&call.name, &call.arguments),
				};
				match self.approval.request(prompt, cancel.clone()).await {
					ApprovalDecision::Allow => {},
					ApprovalDecision::Deny => {
						return Ok(ToolExecution::failed(ApiError::new(
							ErrorCode::Denied,
							"approval denied",
						)));
					},
					ApprovalDecision::Cancelled => {
						*cancelled = true;
						return Ok(ToolExecution::failed(ApiError::cancelled()));
					},
				}
			},
			PolicyAction::Allow => {},
		}

		self.emit(AgentEvent::ToolStarted {
			session_id: self.session_id.clone(),
			call_id: call.id.clone(),
			name: call.name.clone(),
		});
		let execution = match self.execute_tool(&call.name, &call.arguments, cancel).await {
			Ok(execution) => execution,
			Err(error) => {
				if is_cancelled(cancel) || error.code == ErrorCode::Cancelled {
					*cancelled = true;
					ToolExecution::failed(ApiError::cancelled())
				} else {
					ToolExecution::failed(error)
				}
			},
		};
		if is_cancelled(cancel) && execution.ok {
			*cancelled = true;
			return Ok(ToolExecution::failed(ApiError::cancelled()));
		}
		Ok(execution)
	}

	async fn execute_tool(
		&mut self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
	) -> Result<ToolExecution> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let max = self.config.max_output_bytes;
		match name {
			"read" => {
				let path = required_nonempty_str(args, "path")?;
				let offset = optional_usize(args, "offset")?;
				let limit = optional_usize(args, "limit")?;
				let text = self.workspace.read_text(path, offset, limit).await?;
				let (content, truncated) = truncate_text(&text, max);
				Ok(ToolExecution::success(content, truncated))
			},
			"write" => {
				let path = required_nonempty_str(args, "path")?;
				let content = required_str(args, "content")?;
				self.workspace.write_text(path, content).await?;
				Ok(ToolExecution::success("ok".to_string(), false))
			},
			"edit" => {
				let path = required_nonempty_str(args, "path")?;
				let old = required_nonempty_str(args, "old")?;
				let new = required_str(args, "new")?;
				let pre_edit = self.workspace.read_text(path, None, None).await?;
				self.workspace.edit_text(path, old, new).await?;
				let (edit_context_before, edit_context_after) = edit_context(&pre_edit, old);
				Ok(ToolExecution::success("ok".to_string(), false)
					.with_edit_context(edit_context_before, edit_context_after))
			},
			"bash" => {
				let command = required_nonempty_str(args, "command")?;
				let output = self.shell.exec(command, cancel.clone()).await?;
				if is_cancelled(cancel) {
					return Err(ApiError::cancelled());
				}
				let combined = combine_output(&output);
				let (content, truncated) = truncate_text(&combined, max);
				let mut execution = ToolExecution {
					ok: true,
					content: Some(content),
					error: None,
					truncated,
					edit_context_before: None,
					edit_context_after: None,
				};
				execution.truncated = execution.truncated || output.truncated;
				if output.timed_out {
					execution.ok = false;
					execution.error = Some(ApiError::new(ErrorCode::Timeout, "command timed out"));
				} else if output.exit_code != Some(0) {
					execution.ok = false;
					execution.error = Some(ApiError::new(
						ErrorCode::CommandFailed,
						format!("command exited with {:?}", output.exit_code),
					));
				}
				Ok(execution)
			},
			_ => Err(ApiError::invalid_request(format!("unknown tool: {name}"))),
		}
	}
}

struct ToolExecution {
	ok: bool,
	content: Option<String>,
	error: Option<ApiError>,
	truncated: bool,
	edit_context_before: Option<String>,
	edit_context_after: Option<String>,
}

impl ToolExecution {
	fn success(content: String, truncated: bool) -> Self {
		Self {
			ok: true,
			content: Some(content),
			error: None,
			truncated,
			edit_context_before: None,
			edit_context_after: None,
		}
	}

	fn with_edit_context(mut self, before: Option<String>, after: Option<String>) -> Self {
		self.edit_context_before = before;
		self.edit_context_after = after;
		self
	}

	fn failed(error: ApiError) -> Self {
		Self {
			ok: false,
			content: None,
			error: Some(error),
			truncated: false,
			edit_context_before: None,
			edit_context_after: None,
		}
	}
}

fn edit_context(text: &str, old: &str) -> (Option<String>, Option<String>) {
	let Some(start) = text.find(old) else {
		return (None, None);
	};
	let end = start + old.len();
	let mut lines: Vec<&str> = text.split('\n').collect();
	if text.ends_with('\n') {
		lines.pop();
	}
	let start_line = text[..start].bytes().filter(|byte| *byte == b'\n').count();
	let before_start = start_line.saturating_sub(3);
	let before = lines.get(before_start..start_line).unwrap_or(&[]);
	let mut after_line = text[..end].bytes().filter(|byte| *byte == b'\n').count();
	if !old.ends_with('\n') {
		after_line += 1;
	}
	let mut after_end = after_line.saturating_add(3).min(lines.len());
	let mut extra = 0;
	while extra < 4 && after_end < lines.len() && is_closing_only_line(lines[after_end]) {
		after_end += 1;
		extra += 1;
	}
	let after = if after_line < lines.len() {
		&lines[after_line..after_end]
	} else {
		&[]
	};
	let context_before = (!before.is_empty()).then(|| before.join("\n"));
	let context_after = (!after.is_empty()).then(|| after.join("\n"));
	(context_before, context_after)
}

fn is_closing_only_line(line: &str) -> bool {
	let trimmed = line.trim();
	!trimmed.is_empty()
		&& trimmed
			.chars()
			.all(|character| matches!(character, '}' | ']' | ')' | ';' | ','))
}

// Borrowed/adapted from crates/aragent/src/rpc/session.rs:4008-4013 (legacy aragent, kept in place).
fn clean_title(name: &str) -> String {
	let cleaned = name.trim().replace(['\r', '\n'], " ");
	let truncated: String = cleaned.chars().take(200).collect();
	truncated.trim().to_string()
}
fn validate_prompt(input: &TurnPromptInput, max_text_bytes: usize) -> Result<()> {
	if input.prompt_id.trim().is_empty() {
		return Err(ApiError::invalid_request("prompt_id must not be empty"));
	}
	if input.prompt_id.len() > max_text_bytes {
		return Err(ApiError::invalid_request("prompt_id exceeds maximum size"));
	}
	if input.text.trim().is_empty() {
		return Err(ApiError::invalid_request("prompt text must not be empty"));
	}
	if input.text.len() > max_text_bytes {
		return Err(ApiError::invalid_request("prompt text exceeds maximum size"));
	}
	if input.model.trim().is_empty() {
		return Err(ApiError::invalid_request("model must not be empty"));
	}
	if input.model.len() > max_text_bytes {
		return Err(ApiError::invalid_request("model exceeds maximum size"));
	}
	Ok(())
}

fn validate_tool_arguments(name: &str, args: &Value, config: &EngineConfig) -> Result<()> {
	ensure_known_tool(name)?;
	if !args.is_object() {
		return Err(ApiError::invalid_request("tool arguments must be an object"));
	}
	match name {
		"read" => {
			ensure_only_keys(args, &["path", "offset", "limit"])?;
			let _ = required_nonempty_str(args, "path")?;
			let _ = optional_usize(args, "offset")?;
			if optional_usize(args, "limit")? == Some(0) {
				return Err(ApiError::invalid_request("limit must be at least 1"));
			}
		},
		"write" => {
			ensure_only_keys(args, &["path", "content"])?;
			let _ = required_nonempty_str(args, "path")?;
			let content = required_str(args, "content")?;
			if content.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("file content exceeds maximum size"));
			}
		},
		"edit" => {
			ensure_only_keys(args, &["path", "old", "new"])?;
			let _ = required_nonempty_str(args, "path")?;
			let old = required_nonempty_str(args, "old")?;
			let new = required_str(args, "new")?;
			if old.len() > config.max_text_bytes || new.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("edit text exceeds maximum size"));
			}
		},
		"bash" => {
			ensure_only_keys(args, &["command"])?;
			let _ = required_nonempty_str(args, "command")?;
		},
		_ => return Err(ApiError::invalid_request(format!("unknown tool: {name}"))),
	}
	Ok(())
}

fn ensure_only_keys(args: &Value, allowed: &[&str]) -> Result<()> {
	if let Some(object) = args.as_object() {
		for key in object.keys() {
			if !allowed.contains(&key.as_str()) {
				return Err(ApiError::invalid_request(format!("unknown argument: {key}")));
			}
		}
	}
	Ok(())
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	args
		.get(key)
		.and_then(Value::as_str)
		.ok_or_else(|| ApiError::invalid_request(format!("missing string argument: {key}")))
}

fn required_nonempty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	let value = required_str(args, key)?;
	if value.trim().is_empty() {
		return Err(ApiError::invalid_request(format!("argument must not be empty: {key}")));
	}
	Ok(value)
}

fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => {
			let number = value.as_u64().ok_or_else(|| {
				ApiError::invalid_request(format!("{key} must be a non-negative integer"))
			})?;
			usize::try_from(number)
				.map(Some)
				.map_err(|_| ApiError::invalid_request(format!("{key} is out of range")))
		},
	}
}

fn truncate_text(text: &str, max: usize) -> (String, bool) {
	if text.len() <= max {
		return (text.to_string(), false);
	}
	let mut end = max;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	let mut output = String::with_capacity(end + 16);
	output.push_str(&text[..end]);
	output.push_str("\n… [truncated]");
	(output, true)
}

fn combine_output(output: &crate::ports::ShellOutput) -> String {
	let mut combined = String::new();
	if !output.stdout.is_empty() {
		combined.push_str(&output.stdout);
	}
	if !output.stderr.is_empty() {
		if !combined.is_empty() && !combined.ends_with('\n') {
			combined.push('\n');
		}
		combined.push_str(&output.stderr);
	}
	combined
}

fn summarize_tool(name: &str, args: &Value) -> String {
	let raw = match name {
		"read" => format!("read {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"write" => format!("write {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"edit" => format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"bash" => format!("bash {}", args.get("command").and_then(Value::as_str).unwrap_or("?")),
		_ => name.to_string(),
	};
	let (text, _) = truncate_text(&raw, 160);
	text
}

/// Application service: owns session lifecycle and dispatches protocol commands.
pub struct AppHost {
	store: Arc<dyn SessionLog>,
	model: Arc<dyn ModelGateway>,
	workspace: Arc<dyn Workspace>,
	shell: Arc<dyn Shell>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	sink: Arc<dyn EventSink>,
	config: EngineConfig,
	active: tokio::sync::Mutex<Option<ActiveSession>>,
	prompt_gate: tokio::sync::Mutex<()>,
	lifecycle_gate: tokio::sync::Mutex<()>,
}

impl AppHost {
	#[allow(clippy::too_many_arguments, reason = "explicit port injection for tests and hosts")]
	pub fn new(
		store: Arc<dyn SessionLog>,
		model: Arc<dyn ModelGateway>,
		workspace: Arc<dyn Workspace>,
		shell: Arc<dyn Shell>,
		policy: Arc<dyn Policy>,
		approval: Arc<dyn ApprovalPort>,
		sink: Arc<dyn EventSink>,
		config: EngineConfig,
	) -> Arc<Self> {
		Arc::new(Self {
			store,
			model,
			workspace,
			shell,
			policy,
			approval,
			sink,
			config,
			active: tokio::sync::Mutex::new(None),
			prompt_gate: tokio::sync::Mutex::new(()),
			lifecycle_gate: tokio::sync::Mutex::new(()),
		})
	}

	pub async fn execute(&self, method: &str, params: Value) -> Result<Value> {
		match method {
			"session.list" => {
				let sessions = self.store.list().await?;
				Ok(json!({"sessions": sessions}))
			},
			"session.create" => {
				let params: SessionCreateParams = parse_params(params)?;
				let workspace = params
					.workspace
					.unwrap_or_else(|| self.config.default_workspace.clone());
				if workspace != self.config.default_workspace {
					return Err(ApiError::invalid_request("unsupported workspace"));
				}
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let session_id = unique_id("s");
				self.store.create(&session_id, &workspace).await?;
				let snapshot = self.open_session(&session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"session.open" => {
				let params: SessionOpenParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let snapshot = self.open_session(&params.session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"session.delete" => {
				let params: SessionDeleteParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				let was_active = self.close_active_if(&params.session_id).await;
				match self.store.delete(&params.session_id).await {
					Ok(()) => Ok(json!({"deleted": true})),
					Err(error) => {
						if was_active && error.code == ErrorCode::Conflict {
							let _ = self.open_session(&params.session_id).await;
						}
						Err(error)
					},
				}
			},
			"session.rename" => {
				let params: SessionRenameParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				// Adapted from legacy set_session_name (crates/aragent/src/rpc/session.rs:1910-1922, kept in place): an empty cleaned title is rejected.
				let title = clean_title(&params.title);
				if title.is_empty() {
					return Err(ApiError::invalid_request("title must not be empty"));
				}
				let title = self.rename_session(&params.session_id, title).await?;
				Ok(json!({"session_id": params.session_id, "title": title}))
			},
			"session.fork" => {
				let params: SessionForkParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				// Snapshot-copy the source journal first (it may be the active session, even mid-turn): fork never mutates the source, and a failed copy leaves the live session untouched (legacy fork flushes, copies, then switches: crates/aragent/src/rpc/session.rs:1828-1830,1900).
				let new_session_id = unique_id("s");
				self
					.store
					.fork(&params.session_id, &new_session_id, params.at_seq)
					.await?;
				self.close_active().await;
				let snapshot = self.open_session(&new_session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"turn.prompt" => {
				let params: TurnPromptParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let (turn_id, user_seq) = self.prompt(params).await?;
				Ok(match user_seq {
					Some(seq) => json!({"turn_id": turn_id, "seq": seq}),
					None => json!({"turn_id": turn_id}),
				})
			},
			"turn.cancel" => {
				let params: TurnCancelParams = parse_params(params)?;
				self.cancel_active(params.session_id.as_deref()).await?;
				Ok(json!({}))
			},
			"approval.respond" => {
				let params: ApprovalRespondParams = parse_params(params)?;
				self.approval.respond(&params.request_id, params.allow)?;
				Ok(json!({}))
			},
			"models.list" => {
				let models = self.model.list_models().await?;
				Ok(json!({"models": models}))
			},
			other => Err(invalid_method(other)),
		}
	}

	pub async fn shutdown(&self) {
		let _lifecycle = self.lifecycle_gate.lock().await;
		self.close_active().await;
	}

	async fn prompt(&self, params: TurnPromptParams) -> Result<(String, Option<u64>)> {
		let _gate = self.prompt_gate.lock().await;
		let tx = {
			let guard = self.active.lock().await;
			let Some(active) = guard.as_ref() else {
				return Err(ApiError::new(ErrorCode::NotFound, "no active session"));
			};
			if active.session_id != params.session_id {
				return Err(ApiError::conflict("session is not active"));
			}
			active.tx.clone()
		};
		let (reply_tx, reply_rx) = oneshot::channel();
		if tx
			.send(ActorCommand::Prompt {
				input: TurnPromptInput {
					prompt_id: params.prompt_id,
					text: params.text,
					model: params.model,
				},
				reply: reply_tx,
			})
			.await
			.is_err()
		{
			return Err(ApiError::conflict("session actor is not running"));
		}
		match reply_rx.await {
			Ok(result) => result,
			Err(_) => Err(ApiError::internal("session actor dropped reply")),
		}
	}

	async fn rename_session(&self, session_id: &str, title: String) -> Result<String> {
		let _lifecycle = self.lifecycle_gate.lock().await;
		let tx = {
			let guard = self.active.lock().await;
			guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
				.map(|active| active.tx.clone())
		};
		if let Some(tx) = tx {
			// The actor owns the writer of the active session; it rejects the rename while a turn is running.
			let (reply_tx, reply_rx) = oneshot::channel();
			if tx
				.send(ActorCommand::Rename { title: title.clone(), reply: reply_tx })
				.await
				.is_err()
			{
				return Err(ApiError::conflict("session actor is not running"));
			}
			match reply_rx.await {
				Ok(result) => result?,
				Err(_) => return Err(ApiError::internal("session actor dropped reply")),
			}
		} else {
			let mut opened = self.store.open_writer(session_id).await?;
			let event = opened
				.writer
				.append(EventKind::SessionRenamed { title: title.clone() })
				.await?;
			if let Some(live) = project_journal_event(session_id, &event) {
				self.sink.emit(live);
			}
		}
		Ok(title)
	}

	async fn cancel_active(&self, session_id: Option<&str>) -> Result<()> {
		let guard = self.active.lock().await;
		let Some(active) = guard.as_ref() else {
			return Ok(());
		};
		if let Some(requested) = session_id
			&& requested != active.session_id
		{
			return Err(ApiError::conflict("session is not active"));
		}
		if let Some(cancel) = active
			.cancel_slot
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.as_ref()
		{
			let _ = cancel.send(true);
		}
		Ok(())
	}

	async fn close_active(&self) {
		let active = self.active.lock().await.take();
		if let Some(active) = active {
			close_active_session(active).await;
		}
	}

	async fn close_active_if(&self, session_id: &str) -> bool {
		let active = {
			let mut guard = self.active.lock().await;
			if guard
				.as_ref()
				.is_some_and(|active| active.session_id == session_id)
			{
				guard.take()
			} else {
				None
			}
		};
		if let Some(active) = active {
			close_active_session(active).await;
			true
		} else {
			false
		}
	}

	async fn open_session(&self, session_id: &str) -> Result<SessionSnapshot> {
		let opened = self.store.open_writer(session_id).await?;
		let OpenedSession { header, events, writer } = opened;
		let history = history_from_events(&events);
		let prompt_records = prompt_records_from_events(&events);
		let interrupted_calls = interrupted_tool_calls(&events);
		let interrupted_turns = interrupted_turns(&events);
		// A fork prefix cut at `forked_from_seq` leaves its last turn/tool
		// call unfinished by construction, not by interruption. Suppress those
		// markers in forked sessions (initiating event seq <= boundary);
		// genuinely interrupted markers in non-forked sessions are unchanged.
		let (interrupted_calls, interrupted_turns) = match header.forked_from_seq {
			Some(boundary) => {
				let mut turn_seq: HashMap<&str, u64> = HashMap::new();
				let mut call_seq: HashMap<&str, u64> = HashMap::new();
				for event in &events {
					match &event.kind {
						EventKind::UserMessage { turn_id, .. } => {
							turn_seq.entry(turn_id.as_str()).or_insert(event.seq);
						},
						EventKind::AssistantMessage { data, .. } => {
							for call in &data.tool_calls {
								call_seq.entry(call.id.as_str()).or_insert(event.seq);
							}
						},
						_ => {},
					}
				}
				(
					interrupted_calls
						.into_iter()
						.filter(|id| call_seq.get(id.as_str()).is_none_or(|seq| *seq > boundary))
						.collect(),
					interrupted_turns
						.into_iter()
						.filter(|id| turn_seq.get(id.as_str()).is_none_or(|seq| *seq > boundary))
						.collect(),
				)
			},
			None => (interrupted_calls, interrupted_turns),
		};
		let snapshot = SessionSnapshot { header, events, interrupted_calls, interrupted_turns };
		let (tx, rx) = mpsc::channel(16);
		let running = Arc::new(AtomicBool::new(false));
		let cancel_slot: CancelSlot = Arc::new(Mutex::new(None));
		let actor = SessionActor::new(
			session_id.to_string(),
			writer,
			history,
			prompt_records,
			self.model.clone(),
			self.workspace.clone(),
			self.shell.clone(),
			self.policy.clone(),
			self.approval.clone(),
			self.sink.clone(),
			self.config.clone(),
			running,
			cancel_slot.clone(),
		);
		let join = tokio::spawn(actor.run(rx));
		let active = ActiveSession { session_id: session_id.to_string(), tx, join, cancel_slot };
		*self.active.lock().await = Some(active);
		Ok(snapshot)
	}
}

fn project_journal_event(session_id: &str, event: &JournalEvent) -> Option<AgentEvent> {
	match &event.kind {
		EventKind::UserMessage { .. } => None,
		EventKind::AssistantMessage { turn_id, data } => Some(AgentEvent::AssistantMessage {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			turn_id: turn_id.clone(),
			text: data.text.clone(),
			tool_calls: data.tool_calls.clone(),
			reasoning: data.reasoning.clone(),
			usage: data.usage.clone(),
			model: data.model.clone(),
		}),
		EventKind::ToolResult { data, .. } => Some(AgentEvent::ToolResult {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			call_id: data.call_id.clone(),
			ok: data.ok,
			content: data.content.clone(),
			error: data.error.clone(),
			truncated: data.truncated,
			edit_context_before: data.edit_context_before.clone(),
			edit_context_after: data.edit_context_after.clone(),
		}),
		EventKind::TurnFinished { turn_id, data } => Some(AgentEvent::TurnFinished {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			turn_id: turn_id.clone(),
			status: data.status,
			error: data.error.clone(),
			reason: data.reason.clone(),
		}),
		EventKind::SessionRenamed { title } => Some(AgentEvent::SessionRenamed {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			title: title.clone(),
		}),
	}
}

async fn close_active_session(active: ActiveSession) {
	signal_cancel(&active.cancel_slot);
	let (reply_tx, reply_rx) = oneshot::channel();
	if active
		.tx
		.send(ActorCommand::Shutdown { reply: reply_tx })
		.await
		.is_ok()
	{
		let _ = reply_rx.await;
	}
	let _ = active.join.await;
}

fn prompt_records_from_events(events: &[JournalEvent]) -> HashMap<String, PromptRecord> {
	let mut records = HashMap::new();
	for event in events {
		if let EventKind::UserMessage { turn_id, data } = &event.kind
			&& let Some(prompt_id) = &data.prompt_id
		{
			records.insert(
				prompt_id.clone(),
				PromptRecord {
					text: data.text.clone(),
					turn_id: turn_id.clone(),
					seq: Some(event.seq),
				},
			);
		}
	}
	records
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn tool_argument_validation_rejects_unknown_and_malformed_args() {
		let config = EngineConfig::default();
		assert!(validate_tool_arguments("read", &json!({"path": "a"}), &config).is_ok());
		assert!(validate_tool_arguments("read", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("read", &json!({"path": "a", "unknown": true}), &config).is_err()
		);
		assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 0}), &config).is_err());
		assert!(validate_tool_arguments("write", &json!({"path": "a"}), &config).is_err());
		assert!(validate_tool_arguments("bash", &json!({"command": "printf hi"}), &config).is_ok());
		assert!(validate_tool_arguments("unknown", &json!({}), &config).is_err());
	}

	#[test]
	fn edit_context_extracts_three_lines_and_extends_closing_brackets() {
		let text = "zero\none\ntwo\nthree\nOLD\nfive\nsix\nseven\neight";
		let (before, after) = edit_context(text, "OLD");
		assert_eq!(before.as_deref(), Some("one\ntwo\nthree"));
		assert_eq!(after.as_deref(), Some("five\nsix\nseven"));

		let closing =
			"head1\nhead2\nhead3\nOLD\nafter1\nafter2\nafter3\n}\n]\n);\n;\n,\nafter_extra_stop\n}";
		let (before, after) = edit_context(closing, "OLD");
		assert_eq!(before.as_deref(), Some("head1\nhead2\nhead3"));
		assert_eq!(after.as_deref(), Some("after1\nafter2\nafter3\n}\n]\n);\n;"));

		let stopped = "first\nOLD\na\nb\nc\nnot-closing\n}";
		let (before, after) = edit_context(stopped, "OLD");
		assert_eq!(before.as_deref(), Some("first"));
		assert_eq!(after.as_deref(), Some("a\nb\nc"));

		let crlf = "one\r\nOLD\r\ntwo\r\n";
		let (before, after) = edit_context(crlf, "OLD");
		assert_eq!(before.as_deref(), Some("one\r"));
		assert_eq!(after.as_deref(), Some("two\r"));

		let multiline = "a\nold1\nold2\nb\n";
		let (before, after) = edit_context(multiline, "old1\nold2\n");
		assert_eq!(before.as_deref(), Some("a"));
		assert_eq!(after.as_deref(), Some("b"));

		let (before, after) = edit_context("OLD\nlast", "OLD");
		assert!(before.is_none());
		assert_eq!(after.as_deref(), Some("last"));

		let (before, after) = edit_context("first\nOLD", "OLD");
		assert_eq!(before.as_deref(), Some("first"));
		assert!(after.is_none());
	}

	use crate::domain::{MessageRole, ModelInfo, ModelResponse, SessionHeader, SessionSummary};
	use crate::ports::ShellOutput;

	struct MemoryWriter {
		events: Arc<Mutex<Vec<JournalEvent>>>,
		seq: u64,
	}

	#[async_trait::async_trait]
	impl SessionWriter for MemoryWriter {
		async fn append(&mut self, kind: EventKind) -> Result<JournalEvent> {
			self.seq += 1;
			let event = JournalEvent {
				seq: self.seq,
				event_id: unique_id("ev"),
				ts: crate::domain::now_ms(),
				kind,
			};
			self.events.lock().expect("events").push(event.clone());
			Ok(event)
		}

		async fn flush(&mut self) -> Result<()> {
			Ok(())
		}
	}

	#[derive(Default)]
	struct MemorySessionLog {
		sessions: Arc<Mutex<HashMap<String, (SessionHeader, Arc<Mutex<Vec<JournalEvent>>>)>>>,
	}

	#[async_trait::async_trait]
	impl SessionLog for MemorySessionLog {
		async fn list(&self) -> Result<Vec<SessionSummary>> {
			Ok(self
				.sessions
				.lock()
				.expect("sessions")
				.values()
				.map(|(header, _)| SessionSummary {
					id: header.session_id.clone(),
					created_at: header.created_at,
					workspace: header.workspace.clone(),
					title: None,
					last_activity_at: None,
					file_size_bytes: None,
					message_count: None,
					model: None,
				})
				.collect())
		}

		async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
			let header = SessionHeader::new(session_id, workspace);
			self
				.sessions
				.lock()
				.expect("sessions")
				.insert(session_id.to_string(), (header.clone(), Arc::new(Mutex::new(Vec::new()))));
			Ok(header)
		}

		async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
			let (header, events) = {
				let sessions = self.sessions.lock().expect("sessions");
				let (header, events) = sessions
					.get(session_id)
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
				(header.clone(), Arc::clone(events))
			};
			let snapshot = events.lock().expect("events").clone();
			let seq = snapshot.len() as u64;
			Ok(OpenedSession {
				header,
				events: snapshot,
				writer: Box::new(MemoryWriter { events, seq }),
			})
		}

		async fn delete(&self, session_id: &str) -> Result<()> {
			self
				.sessions
				.lock()
				.expect("sessions")
				.remove(session_id)
				.map(|_| ())
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))
		}

		async fn fork(
			&self,
			source_session_id: &str,
			new_session_id: &str,
			at_seq: Option<u64>,
		) -> Result<SessionHeader> {
			let (header, events) = {
				let sessions = self.sessions.lock().expect("sessions");
				let (header, events) = sessions
					.get(source_session_id)
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
				(header.clone(), Arc::clone(events))
			};
			let prefix: Vec<JournalEvent> = events
				.lock()
				.expect("events")
				.iter()
				.filter(|event| at_seq.is_none_or(|seq| event.seq <= seq))
				.cloned()
				.collect();
			let last_seq = prefix.last().map_or(0, |event| event.seq);
			let header = SessionHeader::forked(
				new_session_id,
				header.workspace.clone(),
				source_session_id,
				last_seq,
			);
			self
				.sessions
				.lock()
				.expect("sessions")
				.insert(new_session_id.to_string(), (header.clone(), Arc::new(Mutex::new(prefix))));
			Ok(header)
		}
	}

	struct ScriptedModel {
		responses: Mutex<std::collections::VecDeque<ModelResponse>>,
		requests: Arc<Mutex<Vec<ModelRequest>>>,
	}

	#[async_trait::async_trait]
	impl ModelGateway for ScriptedModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self.requests.lock().expect("requests").push(request);
			Ok(self
				.responses
				.lock()
				.expect("responses")
				.pop_front()
				.unwrap_or(ModelResponse {
					text: String::new(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
				}))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	#[derive(Default)]
	struct MemoryWorkspace {
		files: Mutex<HashMap<String, String>>,
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<usize>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			if offset.is_none() && limit.is_none() {
				return Ok(text);
			}
			Ok(text
				.lines()
				.skip(offset.unwrap_or(0))
				.take(limit.unwrap_or(usize::MAX))
				.collect::<Vec<_>>()
				.join("\n"))
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files")
				.insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
			let mut text = {
				self
					.files
					.lock()
					.expect("files")
					.get(path)
					.cloned()
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?
			};
			if text.matches(old).count() != 1 {
				return Err(ApiError::invalid_request("expected exactly one match"));
			}
			text = text.replacen(old, new, 1);
			self
				.files
				.lock()
				.expect("files")
				.insert(path.to_string(), text);
			Ok(())
		}
	}

	struct MemoryShell;

	#[async_trait::async_trait]
	impl Shell for MemoryShell {
		async fn exec(&self, _command: &str, _cancel: CancelSignal) -> Result<ShellOutput> {
			Ok(ShellOutput {
				stdout: String::new(),
				stderr: String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
			})
		}
	}

	struct AllowPolicy;

	impl Policy for AllowPolicy {
		fn evaluate(&self, _tool: &str, _args: &serde_json::Value) -> crate::policy::PolicyAction {
			crate::policy::PolicyAction::Allow
		}
	}

	struct AllowApproval;

	#[async_trait::async_trait]
	impl ApprovalPort for AllowApproval {
		async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			ApprovalDecision::Allow
		}

		fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}

	struct RecordingSink {
		events: Arc<Mutex<Vec<AgentEvent>>>,
	}

	impl EventSink for RecordingSink {
		fn emit(&self, event: AgentEvent) {
			self.events.lock().expect("events").push(event);
		}
	}

	async fn wait_for_completed(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
		for _ in 0..200 {
			let completed = events
				.lock()
				.expect("events")
				.iter()
				.filter(|event| match event {
					AgentEvent::TurnFinished { status, .. } => *status == TurnStatus::Completed,
					_ => false,
				})
				.count();
			if completed >= count {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		panic!("timed out waiting for {count} completed turns");
	}

	#[tokio::test]
	async fn empty_stop_response_completes_and_next_prompt_is_not_blocked() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
		});
		responses.push_back(ModelResponse {
			text: "ok".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		let first_prompt = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("first prompt");
		assert_eq!(first_prompt["seq"], json!(1));
		wait_for_completed(&sink_events, 1).await;
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "again", "model": "m"}),
			)
			.await
			.expect("second prompt");
		wait_for_completed(&sink_events, 2).await;
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 2);
		let second_messages = &recorded[1].messages;
		assert!(
			second_messages
				.iter()
				.any(|message| message.role == MessageRole::User && message.text == "hello")
		);
		assert!(
			second_messages
				.iter()
				.any(|message| message.role == MessageRole::User && message.text == "again")
		);
		assert!(
			second_messages
				.iter()
				.all(|message| !(message.role == MessageRole::Assistant
					&& message.tool_calls.is_empty()
					&& message.text.trim().is_empty()))
		);
		host.shutdown().await;
	}

	#[test]
	fn project_journal_event_passes_ts_reasoning_and_usage() {
		use crate::domain::ModelUsage;

		let usage = ModelUsage {
			input_tokens: Some(10),
			output_tokens: Some(5),
			cache_read_tokens: Some(2),
			cache_write_tokens: Some(1),
		};
		let event = JournalEvent {
			seq: 2,
			event_id: "ev-2".to_string(),
			ts: 1234,
			kind: EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data: AssistantMessageData {
					text: "answer".to_string(),
					tool_calls: Vec::new(),
					reasoning: "thinking".to_string(),
					usage: Some(usage.clone()),
					model: Some("m-1".to_string()),
				},
			},
		};
		match project_journal_event("s-1", &event) {
			Some(AgentEvent::AssistantMessage {
				session_id,
				seq,
				ts,
				turn_id,
				text,
				reasoning,
				usage: projected_usage,
				model,
				..
			}) => {
				assert_eq!(session_id, "s-1");
				assert_eq!(seq, 2);
				assert_eq!(ts, 1234);
				assert_eq!(turn_id, "t-1");
				assert_eq!(text, "answer");
				assert_eq!(reasoning, "thinking");
				assert_eq!(projected_usage, Some(usage));
				assert_eq!(model.as_deref(), Some("m-1"));
			},
			other => panic!("unexpected projection: {other:?}"),
		}

		let tool_event = JournalEvent {
			seq: 3,
			event_id: "ev-3".to_string(),
			ts: 1235,
			kind: EventKind::ToolResult {
				turn_id: "t-1".to_string(),
				data: ToolResultData {
					call_id: "call-1".to_string(),
					ok: true,
					content: Some("ok".to_string()),
					error: None,
					truncated: false,
					edit_context_before: Some("before".to_string()),
					edit_context_after: Some("after".to_string()),
				},
			},
		};
		match project_journal_event("s-1", &tool_event) {
			Some(AgentEvent::ToolResult {
				seq, ts, edit_context_before, edit_context_after, ..
			}) => {
				assert_eq!(seq, 3);
				assert_eq!(ts, 1235);
				assert_eq!(edit_context_before.as_deref(), Some("before"));
				assert_eq!(edit_context_after.as_deref(), Some("after"));
			},
			other => panic!("unexpected projection: {other:?}"),
		}

		let finished_event = JournalEvent {
			seq: 4,
			event_id: "ev-4".to_string(),
			ts: 1236,
			kind: EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
			},
		};
		match project_journal_event("s-1", &finished_event) {
			Some(AgentEvent::TurnFinished { seq, ts, .. }) => {
				assert_eq!(seq, 4);
				assert_eq!(ts, 1236);
			},
			other => panic!("unexpected projection: {other:?}"),
		}
	}

	fn test_host(
		store: Arc<MemorySessionLog>,
		sink_events: Arc<Mutex<Vec<AgentEvent>>>,
		texts: &[&str],
	) -> Arc<AppHost> {
		let mut responses = std::collections::VecDeque::new();
		for text in texts {
			responses.push_back(ModelResponse {
				text: (*text).to_string(),
				tool_calls: Vec::new(),
				reasoning: String::new(),
				usage: None,
			});
		}
		AppHost::new(
			store,
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: sink_events }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		)
	}

	fn stored_events(store: &MemorySessionLog, session_id: &str) -> Vec<JournalEvent> {
		let sessions = store.sessions.lock().expect("sessions");
		let (_, events) = sessions.get(session_id).expect("stored session");
		events.lock().expect("events").clone()
	}

	async fn create_and_prompt(host: &AppHost, text: &str, model: &str) -> String {
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": text, "model": model}),
			)
			.await
			.expect("prompt");
		session_id
	}

	#[tokio::test]
	async fn per_turn_model_is_stamped_in_journal_and_live_event() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let session_id = create_and_prompt(&host, "hello", "m-stamp").await;
		wait_for_completed(&sink_events, 1).await;

		let events = stored_events(&store, &session_id);
		let stamped = events.iter().any(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("m-stamp"),
			_ => false,
		});
		assert!(stamped, "assistant journal entry must carry the per-turn model");
		let live = sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| match event {
				AgentEvent::AssistantMessage { model, .. } => model.as_deref() == Some("m-stamp"),
				_ => false,
			});
		assert!(live, "live assistant.message must carry the per-turn model");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rename_appends_journal_entry_and_rejects_empty_title() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let session_id = create_and_prompt(&host, "hello", "m").await;
		wait_for_completed(&sink_events, 1).await;

		let renamed = host
			.execute("session.rename", json!({"session_id": session_id, "title": "  My\nTitle  "}))
			.await
			.expect("rename active");
		assert_eq!(renamed["title"], "My Title");

		let error = host
			.execute("session.rename", json!({"session_id": session_id, "title": "   "}))
			.await
			.expect_err("empty title must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest);

		host
			.execute("session.rename", json!({"session_id": session_id, "title": "Second"}))
			.await
			.expect("rename again");

		let events = stored_events(&store, &session_id);
		let titles: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::SessionRenamed { title } => Some(title.as_str()),
				_ => None,
			})
			.collect();
		assert_eq!(titles, vec!["My Title", "Second"]);
		assert_eq!(history_from_events(&events).len(), 2);
		let live = sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| match event {
				AgentEvent::SessionRenamed { title, .. } => title == "My Title",
				_ => false,
			});
		assert!(live, "live session.renamed must be emitted");

		// Inactive path: after shutdown the rename appends through a fresh writer.
		host.shutdown().await;
		host
			.execute("session.rename", json!({"session_id": session_id, "title": "Third"}))
			.await
			.expect("rename inactive");
		let events = stored_events(&store, &session_id);
		assert!(
			matches!(events.last().map(|event| &event.kind), Some(EventKind::SessionRenamed { title }) if title.as_str() == "Third")
		);
	}

	#[tokio::test]
	async fn fork_via_wire_copies_prefix_or_all_and_activates() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let source_id = create_and_prompt(&host, "hello", "m").await;
		wait_for_completed(&sink_events, 1).await;

		let forked = host
			.execute("session.fork", json!({"session_id": source_id, "at_seq": 1}))
			.await
			.expect("fork prefix");
		assert_eq!(
			forked["session"]["header"]["parent_session_id"].as_str(),
			Some(source_id.as_str())
		);
		assert_eq!(forked["session"]["header"]["forked_from_seq"], 1);
		assert_eq!(
			forked["session"]["events"]
				.as_array()
				.expect("events")
				.len(),
			1
		);
		assert_eq!(
			forked["session"]["interrupted_turns"]
				.as_array()
				.expect("interrupted turns")
				.len(),
			0
		);
		assert_eq!(
			forked["session"]["interrupted_calls"]
				.as_array()
				.expect("interrupted calls")
				.len(),
			0
		);

		let forked_all = host
			.execute("session.fork", json!({"session_id": source_id}))
			.await
			.expect("fork all");
		assert_eq!(forked_all["session"]["header"]["forked_from_seq"], 3);
		assert_eq!(
			forked_all["session"]["events"]
				.as_array()
				.expect("events")
				.len(),
			3
		);

		assert_eq!(stored_events(&store, &source_id).len(), 3);
		host.shutdown().await;
	}
}
