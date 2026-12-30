use super::{builders::history_entries, *};
pub(super) use crate::{
	domain::{MessageRole, ModelInfo, ModelResponse, SessionHeader, SessionSummary},
	hooks::{GateHook, MutatorHook, ObserverHook, ToolGateEvent},
	ports::ShellOutput,
};

pub(super) struct MemoryWriter {
	pub(super) events: Arc<Mutex<Vec<JournalEvent>>>,
	pub(super) seq:    u64,
}

impl MemoryWriter {
	fn append_stamped(&mut self, seq: u64, ts: u64, kind: EventKind) -> Result<JournalEvent> {
		self.seq = seq;
		let event = JournalEvent { seq, event_id: unique_id("ev"), ts, kind };
		self.events.lock().expect("events").push(event.clone());
		Ok(event)
	}
}

#[async_trait::async_trait]
impl SessionWriter for MemoryWriter {
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent> {
		let seq = self.seq + 1;
		let ts = crate::domain::now_ms();
		self.append_stamped(seq, ts, kind)
	}

	async fn append_prepared(
		&mut self,
		prepare: Box<dyn FnOnce(u64, u64) -> EventKind + Send>,
	) -> Result<JournalEvent> {
		let seq = self.seq + 1;
		let ts = crate::domain::now_ms();
		self.append_stamped(seq, ts, prepare(seq, ts))
	}

	async fn flush(&mut self) -> Result<()> {
		Ok(())
	}

	async fn truncate_before(&mut self, seq: u64) -> Result<crate::ports::RewoundJournal> {
		let mut events = self.events.lock().expect("events");
		let (keep, text, prompt_id) = crate::ports::rewind_target(&events, seq)?;
		let kept: Vec<JournalEvent> = events[..keep].to_vec();
		events.truncate(keep);
		self.seq = kept.last().map_or(0, |event| event.seq);
		Ok(crate::ports::RewoundJournal { events: kept, text, prompt_id })
	}
}

#[derive(Default)]
pub(super) struct MemorySessionLog {
	pub(super) sessions: Arc<Mutex<HashMap<String, (SessionHeader, Arc<Mutex<Vec<JournalEvent>>>)>>>,
	pub(super) created:           Arc<Mutex<Vec<String>>>,
	pub(super) created_workspace: Arc<Mutex<HashMap<String, String>>>,
	pub(super) deleted:           Arc<Mutex<Vec<String>>>,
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
				id:                header.session_id.clone(),
				created_at:        header.created_at,
				workspace:         header.workspace.clone(),
				title:             None,
				last_activity_at:  None,
				file_size_bytes:   None,
				message_count:     None,
				model:             None,
				pinned:            false,
				archived:          false,
				fork_of:           None,
				parent_session_id: header.parent_session_id.clone(),
				last_turn_status:  None,
				corrupt:           false,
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
		self
			.created
			.lock()
			.expect("created")
			.push(session_id.to_string());
		self
			.created_workspace
			.lock()
			.expect("created_workspace")
			.insert(session_id.to_string(), workspace.to_string());
		Ok(header)
	}

	async fn create_child(
		&self,
		session_id: &str,
		workspace: &str,
		parent_session_id: &str,
	) -> Result<SessionHeader> {
		let mut header = SessionHeader::new(session_id, workspace);
		header.parent_session_id = Some(parent_session_id.to_string());
		self
			.sessions
			.lock()
			.expect("sessions")
			.insert(session_id.to_string(), (header.clone(), Arc::new(Mutex::new(Vec::new()))));
		self
			.created
			.lock()
			.expect("created")
			.push(session_id.to_string());
		self
			.created_workspace
			.lock()
			.expect("created_workspace")
			.insert(session_id.to_string(), workspace.to_string());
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
			corrupt: false,
		})
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
		let removed = self.sessions.lock().expect("sessions").remove(session_id);
		if removed.is_some() {
			self
				.deleted
				.lock()
				.expect("deleted")
				.push(session_id.to_string());
		}
		removed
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

/// Owned snapshot of one `ModelRequest` as the gateway saw it, for
/// test assertions on what the turn loop actually sent.
#[derive(Debug, Clone)]
pub(super) struct RecordedRequest {
	pub(super) model:             String,
	pub(super) messages:          Vec<Message>,
	pub(super) system_messages:   Vec<Message>,
	pub(super) tool_names:        Vec<String>,
	pub(super) thinking_level:    Option<String>,
	pub(super) max_output_tokens: Option<u64>,
}

/// One scripted gateway step for [`ScriptedModel::with_script`]:
/// emit deltas then succeed, fail before/after the first delta, or
/// stall until the stream is cancelled.
pub(super) enum ScriptStep {
	Deltas { deltas: Vec<ModelDelta>, response: ModelResponse },
	DeltasThenStall { deltas: Vec<ModelDelta> },
	FailBefore(ApiError),
	FailAfter { deltas: Vec<ModelDelta>, error: ApiError },
	Stall,
}

pub(super) struct ScriptedModel {
	pub(super) responses: Mutex<std::collections::VecDeque<ModelResponse>>,
	pub(super) requests:  Arc<Mutex<Vec<Vec<Message>>>>,
	pub(super) recorded:  Arc<Mutex<Vec<RecordedRequest>>>,
	pub(super) script:    Mutex<std::collections::VecDeque<ScriptStep>>,
}

impl ScriptedModel {
	pub(super) fn with_script(steps: Vec<ScriptStep>) -> Self {
		Self {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(steps.into()),
		}
	}
}

#[async_trait::async_trait]
impl ModelGateway for ScriptedModel {
	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		let messages = request.materialized_messages();
		self
			.requests
			.lock()
			.expect("requests")
			.push(messages.clone());
		self
			.recorded
			.lock()
			.expect("recorded")
			.push(RecordedRequest {
				model: request.model.clone(),
				messages,
				system_messages: request.system_messages.clone(),
				tool_names: request.tools.iter().map(|tool| tool.name.clone()).collect(),
				thinking_level: request.thinking_level.clone(),
				max_output_tokens: request.max_output_tokens,
			});
		let step = self.script.lock().expect("script").pop_front();
		match step {
			Some(ScriptStep::Deltas { deltas, response }) => {
				for delta in deltas {
					on_delta(delta);
				}
				Ok(response)
			},
			Some(ScriptStep::FailBefore(error)) => Err(error),
			Some(ScriptStep::FailAfter { deltas, error }) => {
				for delta in deltas {
					on_delta(delta);
				}
				Err(error)
			},
			Some(ScriptStep::DeltasThenStall { deltas }) => {
				for delta in deltas {
					on_delta(delta);
				}
				let mut cancel = cancel;
				crate::ports::wait_cancelled(&mut cancel).await;
				Err(ApiError::new(ErrorCode::Cancelled, "scripted stall cancelled"))
			},
			Some(ScriptStep::Stall) => {
				let mut cancel = cancel;
				crate::ports::wait_cancelled(&mut cancel).await;
				Err(ApiError::new(ErrorCode::Cancelled, "scripted stall cancelled"))
			},
			None => Ok(self
				.responses
				.lock()
				.expect("responses")
				.pop_front()
				.unwrap_or(ModelResponse {
					text:          String::new(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})),
		}
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

#[derive(Default)]
pub(super) struct MemoryWorkspace {
	pub(super) files:          Mutex<HashMap<String, String>>,
	pub(super) external:       Vec<(String, String)>,
	pub(super) write_failures: Arc<Mutex<std::collections::HashSet<String>>>,
	pub(super) removed_files:  Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Workspace for MemoryWorkspace {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String> {
		let text = self
			.files
			.lock()
			.expect("files")
			.get(path)
			.cloned()
			.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
		// Same 1-based window semantics as the production Android
		// workspace (shared helper): offset 1 = first line,
		// negative = tail, 0 / negative+limit / limit 0 = error.
		crate::ports::slice_read_text(&text, offset, limit)
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		if self.write_failures.lock().expect("failures").contains(path) {
			return Err(ApiError::internal("injected write failure"));
		}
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

	async fn external_context_files(&self) -> Vec<(String, String)> {
		self.external.clone()
	}

	fn temp_dir(&self) -> Option<&std::path::Path> {
		Some(std::path::Path::new(".aragent-tmp"))
	}

	async fn remove_file(&self, rel: &str) -> Result<()> {
		self
			.removed_files
			.lock()
			.expect("removed")
			.push(rel.to_string());
		self.files.lock().expect("files").remove(rel);
		Ok(())
	}
}

#[tokio::test]
async fn memory_workspace_matches_production_read_windows() {
	let mut files = HashMap::new();
	files.insert("lines.txt".to_string(), "a\r\n\r\nb\nc\n".to_string());
	let workspace = MemoryWorkspace {
		files:          Mutex::new(files),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	};
	// 1-based, byte-faithful (CRLF + trailing newline survive).
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(1), None)
			.await
			.expect("offset 1"),
		"a\r\n\r\nb\nc\n"
	);
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(2), Some(2))
			.await
			.expect("window"),
		"\r\nb\n"
	);
	// Negative without limit = tail; clamped to the whole file.
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(-2), None)
			.await
			.expect("tail"),
		"b\nc\n"
	);
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(-99), None)
			.await
			.expect("tail clamp"),
		"a\r\n\r\nb\nc\n"
	);
	// Invalid windows error instead of silently reinterpreting.
	for (offset, limit) in [(Some(0), None), (Some(-1), Some(1)), (Some(1), Some(0))] {
		assert!(
			workspace
				.read_text("lines.txt", offset, limit)
				.await
				.is_err(),
			"offset={offset:?} limit={limit:?}"
		);
	}
	// Beyond EOF mirrors the production message.
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(5), None)
			.await
			.expect("beyond EOF"),
		"Line 5 is beyond end of file (4 lines total). Use :1 to read from the start, or :4 to read \
		 the last line."
	);
}

pub(super) struct MemoryShell;

#[async_trait::async_trait]
impl Shell for MemoryShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    String::new(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}
}

/// Shell double that reports two progress chunks through the
/// streaming port and returns the same text as final output.
pub(super) struct ProgressShell;

#[async_trait::async_trait]
impl Shell for ProgressShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    "hello".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}

	async fn exec_with_progress(
		&self,
		_command: &str,
		_cwd: Option<&str>,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		if let Some(on_progress) = on_progress {
			on_progress("hel".to_string());
			on_progress("lo".to_string());
		}
		Ok(ShellOutput {
			stdout:    "hello".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}
}

/// In-memory [`FileSearch`] double for execute tests: a deliberately tiny
/// glob/substring matcher over a fixed file map (the real walker, regex
/// and tree-sitter semantics live in the android adapter).
#[derive(Default)]
pub(super) struct MemoryFileSearch {
	pub(super) files: Mutex<HashMap<String, String>>,
}

pub(super) fn memory_glob_match(pattern: &str, path: &str) -> bool {
	// Tiny recursive matcher supporting `**`, `*` and `?` for tests.
	if pattern.is_empty() {
		return path.is_empty();
	}
	if let Some(rest) = pattern.strip_prefix("**/") {
		return memory_glob_match(rest, path)
			|| path
				.split_once('/')
				.is_some_and(|(_, tail)| memory_glob_match(pattern, tail));
	}
	if pattern == "**" {
		return true;
	}
	if let Some(rest) = pattern.strip_prefix('*') {
		if rest.is_empty() {
			return !path.contains('/');
		}
		return (0..=path.len()).any(|end| {
			path.is_char_boundary(end)
				&& !path[..end].contains('/')
				&& memory_glob_match(rest, &path[end..])
		});
	}
	let mut chars = pattern.chars();
	match chars.next() {
		Some('?') => {
			!path.is_empty()
				&& path.chars().next().is_some_and(|c| c != '/')
				&& path
					.char_indices()
					.nth(1)
					.is_some_and(|(i, _)| memory_glob_match(chars.as_str(), &path[i..]))
		},
		Some(expected) => {
			path.starts_with(expected)
				&& memory_glob_match(chars.as_str(), &path[expected.len_utf8()..])
		},
		None => path.is_empty(),
	}
}

#[async_trait::async_trait]
impl FileSearch for MemoryFileSearch {
	async fn list_files(
		&self,
		pattern: Option<&str>,
		sub_path: Option<&str>,
		_hidden: bool,
		_gitignore: bool,
		limit: usize,
		_cancel: CancelSignal,
	) -> Result<GlobOutput> {
		let prefix = sub_path.filter(|path| !path.is_empty());
		let mut paths: Vec<String> = self
			.files
			.lock()
			.expect("files")
			.keys()
			.filter(|path| prefix.is_none_or(|base| path.starts_with(base)))
			.cloned()
			.collect();
		paths.sort();
		if let Some(pattern) = pattern {
			paths.retain(|path| {
				let relative = prefix
					.and_then(|base| {
						path
							.strip_prefix(base)
							.and_then(|rest| rest.strip_prefix('/'))
					})
					.unwrap_or(path.as_str());
				memory_glob_match(pattern, relative)
			});
		}
		paths.truncate(limit);
		Ok(GlobOutput { paths })
	}

	async fn grep_text(&self, request: &GrepRequest, _cancel: CancelSignal) -> Result<GrepOutput> {
		let files = self.files.lock().expect("files");
		let mut paths: Vec<&String> = files.keys().collect();
		paths.sort();
		let mut output = String::new();
		let mut matches = 0usize;
		let mut matching_files = 0usize;
		let mut files_searched = 0usize;
		let mut remaining_skip = request.skip;
		for path in paths {
			if matches >= request.limit {
				break;
			}
			if request
				.sub_path
				.as_deref()
				.is_some_and(|base| !path.starts_with(base))
			{
				continue;
			}
			files_searched += 1;
			let text = &files[path];
			let lines: Vec<&str> = text.lines().collect();
			let mut matched_indexes: Vec<usize> = Vec::new();
			for (index, line) in lines.iter().enumerate() {
				let matched = if request.case_sensitive {
					line.contains(request.pattern.as_str())
				} else {
					line
						.to_lowercase()
						.contains(&request.pattern.to_lowercase())
				};
				if matched {
					matched_indexes.push(index);
				}
			}
			if matched_indexes.is_empty() {
				continue;
			}
			matching_files += 1;
			if remaining_skip > 0 {
				remaining_skip -= 1;
				continue;
			}
			for &index in &matched_indexes {
				if matches >= request.limit {
					break;
				}
				let start = index.saturating_sub(request.context);
				let end = (index + request.context + 1).min(lines.len());
				for ctx_index in start..end {
					let marker = if ctx_index == index { ':' } else { '-' };
					output.push_str(&format!(
						"{path}:{}{marker} {}\n",
						ctx_index + 1,
						lines[ctx_index].trim()
					));
					if ctx_index == index {
						matches += 1;
					}
				}
			}
		}
		Ok(GrepOutput {
			text: if matches == 0 {
				String::new()
			} else {
				output.trim_end_matches('\n').to_string()
			},
			matches,
			matching_files,
			files_searched,
			..GrepOutput::default()
		})
	}

	async fn ast_grep_text(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		limit: usize,
		_cancel: CancelSignal,
	) -> Result<AstGrepOutput> {
		let files = self.files.lock().expect("files");
		let mut paths: Vec<&String> = files.keys().collect();
		paths.sort();
		let mut hits: Vec<String> = Vec::new();
		let mut files_searched = 0usize;
		for path in paths {
			if sub_path.is_some_and(|base| !path.starts_with(base)) {
				continue;
			}
			files_searched += 1;
			for (index, line) in files[path].lines().enumerate() {
				if line.contains(pat) {
					hits.push(format!("{path}:\n*{}|{}", index + 1, line.trim()));
				}
			}
		}
		let total_matches = hits.len();
		let visible: Vec<String> = hits.into_iter().skip(skip).take(limit).collect();
		let matches_returned = visible.len();
		Ok(AstGrepOutput {
			text: visible.join("\n"),
			total_matches,
			matches_returned,
			files_searched,
			limit_reached: total_matches > skip.saturating_add(limit),
			..AstGrepOutput::default()
		})
	}

	// Test double only: literal pat->out replacement stands in for the
	// host's tree-sitter rewrite (real semantics live in the android
	// adapter over pi_ast::ops::rewrite_source).
	async fn ast_edit_preview(
		&self,
		ops: &[(String, String)],
		paths: &[String],
		_cancel: CancelSignal,
	) -> Result<crate::ports::AstEditPreview> {
		let files = self.files.lock().expect("files");
		let mut preview = crate::ports::AstEditPreview { files_searched: 0, ..Default::default() };
		for path in files.keys().cloned().collect::<Vec<_>>() {
			if !paths
				.iter()
				.any(|p| path == *p || path.starts_with(&format!("{p}/")))
			{
				continue;
			}
			preview.files_searched += 1;
			let before = files[&path].clone();
			let mut after = before.clone();
			let mut replacements = 0u32;
			for (pat, out) in ops {
				let count = after.matches(pat.as_str()).count() as u32;
				replacements += count;
				after = after.replace(pat.as_str(), out);
			}
			if after != before {
				preview.files.push(crate::ports::AstEditFilePreview {
					path: path.clone(),
					before_hash: stable_text_hash(&before),
					before,
					after,
					replacements,
				});
			}
		}
		preview.files.sort_by(|a, b| a.path.cmp(&b.path));
		Ok(preview)
	}
}

pub(super) struct AllowPolicy;

impl Policy for AllowPolicy {
	fn evaluate(&self, _tool: &str, _args: &serde_json::Value) -> crate::policy::PolicyAction {
		crate::policy::PolicyAction::Allow
	}
}

pub(super) struct AllowApproval;

#[async_trait::async_trait]
impl ApprovalPort for AllowApproval {
	async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		ApprovalDecision::Allow
	}

	fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

pub(super) struct RecordingSink {
	pub(super) events: Arc<Mutex<Vec<AgentEvent>>>,
}

impl EventSink for RecordingSink {
	fn emit(&self, event: AgentEvent) {
		self.events.lock().expect("events").push(event);
	}
}

pub(super) struct RecordingShell {
	pub(super) commands: Arc<Mutex<Vec<(String, Option<String>, Option<Duration>)>>>,
}

#[async_trait::async_trait]
impl Shell for RecordingShell {
	async fn exec(
		&self,
		command: &str,
		timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		self.record(command, None, timeout);
		Ok(Self::ok_output())
	}

	async fn exec_with_progress(
		&self,
		command: &str,
		cwd: Option<&str>,
		timeout: Option<Duration>,
		_cancel: CancelSignal,
		_on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		self.record(command, cwd, timeout);
		Ok(Self::ok_output())
	}
}

impl RecordingShell {
	pub(super) fn record(&self, command: &str, cwd: Option<&str>, timeout: Option<Duration>) {
		self.commands.lock().expect("commands").push((
			command.to_string(),
			cwd.map(str::to_string),
			timeout,
		));
	}

	pub(super) fn ok_output() -> ShellOutput {
		ShellOutput {
			stdout:    "ok".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		}
	}
}

/// Shell double returning one canned outcome (bash/eval notice tests).
pub(super) struct CannedShell {
	pub(super) stdout:    &'static str,
	pub(super) exit_code: Option<i32>,
	pub(super) timed_out: bool,
}

#[async_trait::async_trait]
impl Shell for CannedShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    self.stdout.to_string(),
			stderr:    String::new(),
			exit_code: self.exit_code,
			truncated: false,
			timed_out: self.timed_out,
			cancelled: false,
		})
	}
}

/// Shell double that flips the turn cancel signal mid-exec and
/// errors, mirroring a user cancel during a running eval cell.
pub(super) struct CancelFlipShell {
	pub(super) flip: watch::Sender<bool>,
}

#[async_trait::async_trait]
impl Shell for CancelFlipShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		let _ = self.flip.send(true);
		Err(ApiError::cancelled())
	}
}

pub(super) struct RecordingWebSearch {
	pub(super) limits: Arc<Mutex<Vec<usize>>>,
}

#[async_trait::async_trait]
impl WebSearchPort for RecordingWebSearch {
	async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
		self.limits.lock().expect("limits").push(request.limit);
		Ok("results".to_string())
	}
}

/// Session-scoped policy keyed by tool name, for xd:// gate tests.
pub(super) struct NamedPolicy(pub(super) &'static str, pub(super) PolicyAction);

impl Policy for NamedPolicy {
	fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
		if tool == self.0 {
			self.1
		} else {
			PolicyAction::Allow
		}
	}
}

/// Approval port that records every prompt and answers from a
/// shared, test-switchable decision.
pub(super) struct RecordingApproval {
	pub(super) prompts:  Arc<Mutex<Vec<ApprovalPrompt>>>,
	pub(super) decision: Arc<Mutex<ApprovalDecision>>,
}

#[async_trait::async_trait]
impl ApprovalPort for RecordingApproval {
	async fn request(&self, prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		let decision = self.decision.lock().expect("decision").clone();
		self.prompts.lock().expect("prompts").push(prompt);
		decision
	}

	fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

#[derive(Default)]
pub(super) struct FakeEvalKernel {
	pub(super) disposed_sessions: Arc<Mutex<Vec<String>>>,
	pub(super) dispose_all_calls: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl EvalKernelPort for FakeEvalKernel {
	async fn eval_python(
		&self,
		_request: crate::ports::EvalKernelRequest,
	) -> Result<crate::ports::EvalKernelOutcome> {
		Ok(crate::ports::EvalKernelOutcome {
			output:     String::new(),
			exit_code:  Some(0),
			timed_out:  false,
			cancelled:  false,
			truncated:  false,
			persistent: false,
		})
	}

	async fn dispose_session(&self, session_id: &str) {
		self
			.disposed_sessions
			.lock()
			.expect("disposed")
			.push(session_id.to_string());
	}

	async fn dispose_all(&self) {
		*self.dispose_all_calls.lock().expect("dispose_all") += 1;
	}
}

pub(super) fn clone_fake_bundle(bundle: &WorkspaceBundle) -> WorkspaceBundle {
	WorkspaceBundle {
		workspace_id:   bundle.workspace_id.clone(),
		workspace:      Arc::clone(&bundle.workspace),
		shell:          Arc::clone(&bundle.shell),
		file_search:    Arc::clone(&bundle.file_search),
		eval_kernel:    bundle.eval_kernel.clone(),
		git:            Arc::clone(&bundle.git),
		artifact_store: Arc::clone(&bundle.artifact_store),
		internal_urls:  Arc::clone(&bundle.internal_urls),
	}
}

/// Bundle whose workspace/file_search both expose `marker.txt`
/// containing `marker`, so a `read` tool call proves which bundle
/// the actor was built from.
pub(super) fn fake_bundle(id: &str, marker: &str) -> WorkspaceBundle {
	let mut files: HashMap<String, String> = HashMap::new();
	files.insert("marker.txt".to_string(), marker.to_string());
	WorkspaceBundle {
		workspace_id:   id.to_string(),
		workspace:      Arc::new(MemoryWorkspace {
			files:          Mutex::new(files.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		}),
		shell:          Arc::new(MemoryShell),
		file_search:    Arc::new(MemoryFileSearch { files: Mutex::new(files) }),
		eval_kernel:    Some(Arc::new(FakeEvalKernel::default())),
		git:            Arc::new(UnavailableGitPort),
		artifact_store: Arc::new(UnavailableArtifactStore),
		internal_urls:  Arc::new(InternalUrlRouter::new()),
	}
}

pub(super) struct FakeResolver {
	pub(super) bundles:           HashMap<String, WorkspaceBundle>,
	pub(super) default_id:        String,
	pub(super) resolve_calls:     Arc<Mutex<Vec<String>>>,
	pub(super) disposed_sessions: Arc<Mutex<Vec<String>>>,
	pub(super) dispose_all_calls: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl WorkspaceResolver for FakeResolver {
	async fn peek_bundle(&self, workspace_id: &str) -> Option<WorkspaceBundle> {
		self
			.resolve_calls
			.lock()
			.expect("resolve calls")
			.push(workspace_id.to_string());
		self.bundles.get(workspace_id).map(clone_fake_bundle)
	}

	async fn resolve(&self, requested: &str) -> Result<WorkspaceBundle> {
		self
			.resolve_calls
			.lock()
			.expect("resolve calls")
			.push(requested.to_string());
		let id = if requested.is_empty() || requested == "default" {
			self.default_id.as_str()
		} else {
			requested
		};
		self
			.bundles
			.get(id)
			.map(clone_fake_bundle)
			.ok_or_else(|| ApiError::invalid_request("unsupported workspace"))
	}

	async fn dispose_session(&self, session_id: &str) {
		self
			.disposed_sessions
			.lock()
			.expect("disposed")
			.push(session_id.to_string());
	}

	async fn dispose_all(&self) {
		*self.dispose_all_calls.lock().expect("dispose_all") += 1;
	}
}

pub(super) fn fake_resolver() -> Arc<FakeResolver> {
	let mut bundles: HashMap<String, WorkspaceBundle> = HashMap::new();
	for id in ["/ws/default", "/ws/a", "/ws/b"] {
		bundles.insert(id.to_string(), fake_bundle(id, &format!("marker:{id}")));
	}
	Arc::new(FakeResolver {
		bundles,
		default_id: "/ws/default".to_string(),
		resolve_calls: Arc::new(Mutex::new(Vec::new())),
		disposed_sessions: Arc::new(Mutex::new(Vec::new())),
		dispose_all_calls: Arc::new(Mutex::new(0)),
	})
}

pub(super) struct DeltaStep {
	pub(super) deltas:   Vec<ModelDelta>,
	pub(super) response: ModelResponse,
}

pub(super) fn text_response(text: &str) -> ModelResponse {
	ModelResponse {
		text:          text.to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	}
}

pub(super) struct CompactionScriptModel {
	pub(super) calls:    Arc<Mutex<Vec<(String, Option<u64>, String)>>>,
	pub(super) outcomes: Mutex<std::collections::VecDeque<Result<ModelResponse, ApiError>>>,
}

#[async_trait::async_trait]
impl ModelGateway for CompactionScriptModel {
	async fn stream(
		&self,
		request: ModelRequest,
		_cancel: CancelSignal,
		_on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		let prompt = request
			.messages
			.last()
			.map(|message| message.text.clone())
			.unwrap_or_default();
		self.calls.lock().expect("calls").push((
			request.model.clone(),
			request.max_output_tokens,
			prompt,
		));
		self
			.outcomes
			.lock()
			.expect("outcomes")
			.pop_front()
			.unwrap_or_else(|| {
				Ok(ModelResponse {
					text:          "default summary".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})
			})
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

pub(super) fn compaction_test_actor(
	model: Arc<dyn ModelGateway>,
	config: EngineConfig,
	writer_events: Arc<Mutex<Vec<JournalEvent>>>,
) -> SessionActor {
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: writer_events, seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage {
			used_tokens:       900,
			window:            Some(1000),
			percent:           Some(90),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         None,
		}),
		Vec::new(),
		model,
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		config,
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	)
}
