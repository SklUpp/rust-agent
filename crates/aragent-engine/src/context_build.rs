use std::sync::Arc;

use crate::{
	domain::{Message, MessageRole, civil_from_days, now_ms},
	engine::{EngineConfig, SessionActor},
	ports::{COMPACTION_SUMMARY_PREFIX, COMPACTION_SUMMARY_UNAVAILABLE, CancelSignal, Workspace},
};
/// Context-file assembly caps (minimal-adapter decisions, no TS equivalent
/// bound exists upstream; these only guard prompt size): at most 8 files,
/// 16 KiB per file, 64 KiB of context-file content per request.
pub(crate) const MAX_CONTEXT_FILES: usize = 8;
pub(crate) const MAX_CONTEXT_FILE_BYTES: usize = 16 * 1024;
const MAX_CONTEXT_TOTAL_BYTES: usize = 64 * 1024;

fn current_date_ymd() -> String {
	// The crate's shared clock helper (`domain::now_ms`, the same one
	// journal timestamps use) instead of a direct `SystemTime::now()`
	// here, so date derivation has a single time source.
	let days = (now_ms() / 86_400_000) as i64;
	let (year, month, day) = civil_from_days(days);
	format!("{year:04}-{month:02}-{day:02}")
}

/// Prepends the deterministic date/cwd reminder to a copy of the first user
/// message (OMP TS `date-cwd-reminder.ts` behavior): never journaled, keeps
/// the system blocks byte-stable across steps of a turn.
pub(crate) fn prepended_first_user(history: &[Message], cwd: &str) -> Option<(usize, Message)> {
	// First *real* user message: a folded compaction summary (or its
	// unavailable marker) is also role `User` at the head, but the
	// date/workspace reminder belongs on the user's own first prompt,
	// not on the synthetic summary copy.
	let index = history.iter().position(|message| {
		message.role == MessageRole::User
			&& !message.text.starts_with(COMPACTION_SUMMARY_PREFIX)
			&& message.text != COMPACTION_SUMMARY_UNAVAILABLE
	})?;
	let mut message = history[index].clone();
	message.text =
		format!("Date (UTC): {}\nWorkspace: {}\n\n{}", current_date_ymd(), cwd, message.text);
	Some((index, message))
}

pub(crate) fn prepend_date_cwd(history: &mut [Message], cwd: &str) {
	if let Some((index, message)) = prepended_first_user(history, cwd) {
		history[index] = message;
	}
}

fn truncate_context_bytes(text: &str, max: usize) -> String {
	if text.len() <= max {
		return text.to_string();
	}
	let mut end = max;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	format!("{}[...truncated]", &text[..end])
}

fn context_paragraphs(text: &str) -> Vec<String> {
	// Fence-aware block split (OMP parity): blank lines inside ``` fences
	// do not split blocks; blocks compare trim-only, not whitespace-joined.
	let mut blocks: Vec<String> = Vec::new();
	let mut current: Vec<&str> = Vec::new();
	let mut in_fence = false;
	for line in text.lines() {
		if line.trim_start().starts_with("```") {
			in_fence = !in_fence;
		}
		if line.trim().is_empty() && !in_fence {
			if !current.is_empty() {
				blocks.push(current.join("\n"));
				current.clear();
			}
		} else {
			current.push(line);
		}
	}
	if !current.is_empty() {
		blocks.push(current.join("\n"));
	}
	blocks
		.into_iter()
		.map(|block| block.trim().to_string())
		.filter(|block| !block.is_empty())
		.collect()
}

impl SessionActor {
	async fn read_context_file(
		workspace: &Arc<dyn Workspace>,
		path: &str,
		cancel: &CancelSignal,
	) -> Option<String> {
		match workspace
			.read_text_cancelled(path, None, None, cancel.clone())
			.await
		{
			Ok(content) if !content.trim().is_empty() => Some(content),
			_ => None,
		}
	}

	/// Builds the ordered system blocks for one turn (adapted observable
	/// behavior from OMP TS `system-prompt.ts` build order, narrowed to the
	/// workspace port): base block, then one workspace block holding cwd,
	/// model, context files and the append prompt. A non-blank config
	/// prompt wins and the workspace `.omp/SYSTEM.md` is added as a
	/// customization block after it; a blank config prompt falls through to
	/// base block (existing host/test semantics). Out-of-workspace context
	/// files come from the host adapter (`external_context_files` port):
	/// user-level files first (least authoritative), then ancestor
	/// AGENTS.md-family files farthest → nearest, then this workspace's own
	/// files — cumulative per OMP depth semantics
	/// (`system-prompt.ts:451-490` depth sort, closer last; legacy ancestor
	/// walk `crates/aragent/src/prompts.rs:572-601`), with paragraph
	/// containment dedupe below keeping the nearest restatement. The host
	/// supplies the skill index (name + description only, hidden skills
	/// excluded, already capped at [`crate::SKILL_INDEX_MAX_BYTES`]) and an
	/// optional memory index (capped here at the same 4 KiB); both default to
	/// empty for hosts with no skills/memory wiring.
	pub(crate) async fn build_context_blocks(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
		cancel: &CancelSignal,
		skills_index: &str,
		memory_index: &str,
	) -> Vec<String> {
		let system_prompt = config.system_prompt.clone();
		let context_files = config.context_files;
		let append_config = config.append_system_prompt.clone();
		let workspace_name = workspace_name.to_string();
		let mut blocks = Vec::new();
		let config_blank = system_prompt.trim().is_empty();
		let base = if !config_blank {
			Some(system_prompt)
		} else {
			Self::read_context_file(&workspace, ".omp/SYSTEM.md", cancel).await
		};
		if let Some(base) = base {
			blocks.push(base);
		}
		// OMP parity: a workspace SYSTEM.md customizes the base prompt
		// rather than replacing it, so it is added as its own block when
		// the config prompt is in use (blank-config fallback keeps the
		// existing host/test semantics above).
		if !config_blank {
			if let Some(custom) = Self::read_context_file(&workspace, ".omp/SYSTEM.md", cancel).await {
				if !custom.trim().is_empty() {
					blocks.push(custom);
				}
			}
		}
		let mut files: Vec<(String, String)> = Vec::new();
		if context_files {
			// Host-resolved external chain (user-level, then ancestors
			// far → near); blank contents render as absent.
			for (path, content) in workspace.external_context_files().await {
				if !content.trim().is_empty() {
					files.push((path, content));
				}
			}
			let pairs =
				[(".aragent/RULES.md", ".omp/RULES.md"), (".aragent/AGENTS.md", ".omp/AGENTS.md")];
			for (first, second) in pairs {
				if let Some(content) = Self::read_context_file(&workspace, first, cancel).await {
					files.push((first.to_string(), content));
				} else if let Some(content) = Self::read_context_file(&workspace, second, cancel).await
				{
					files.push((second.to_string(), content));
				}
			}
			if let Some(content) = Self::read_context_file(&workspace, "AGENTS.md", cancel).await {
				files.push(("AGENTS.md".to_string(), content));
			}
			for extra in ["CLAUDE.md", "GEMINI.md"] {
				if let Some(content) = Self::read_context_file(&workspace, extra, cancel).await {
					files.push((extra.to_string(), content));
				}
			}
			// Dedupe by paragraph containment: an earlier (less
			// authoritative) file whose paragraphs all reappear in a
			// later file is dropped (legacy `dedupe_context_files`).
			let paragraphs: Vec<Vec<String>> = files
				.iter()
				.map(|(_, content)| context_paragraphs(content))
				.collect();
			let mut kept: Vec<(String, String)> = Vec::new();
			for (index, (path, content)) in files.into_iter().enumerate() {
				let mine = &paragraphs[index];
				let contained = !mine.is_empty()
					&& paragraphs.iter().skip(index + 1).any(|later| {
						later.len() >= mine.len()
							&& later
								.windows(mine.len())
								.any(|window| window == mine.as_slice())
					});
				if !contained {
					kept.push((path, content));
				}
			}
			// Caps keep the most authoritative tail (list order is
			// least → most authoritative): drop from the front to fit the
			// file count, then spend the byte budget from the tail back.
			// When caps do not bind (the common case) output is unchanged.
			if kept.len() > MAX_CONTEXT_FILES {
				kept.drain(..kept.len() - MAX_CONTEXT_FILES);
			}
			let mut total = 0usize;
			let mut chosen: Vec<(String, String)> = Vec::new();
			for (path, content) in kept.into_iter().rev() {
				let text = truncate_context_bytes(&content, MAX_CONTEXT_FILE_BYTES);
				if total + text.len() > MAX_CONTEXT_TOTAL_BYTES {
					break;
				}
				total += text.len();
				chosen.push((path, text));
			}
			chosen.reverse();
			files = chosen;
		}
		let mut append = match &append_config {
			Some(value) if !value.trim().is_empty() => Some(value.clone()),
			_ => None,
		};
		if append.is_none() {
			append = Self::read_context_file(&workspace, ".aragent/APPEND_SYSTEM.md", cancel).await;
		}
		if append.is_none() {
			append = Self::read_context_file(&workspace, ".omp/APPEND_SYSTEM.md", cancel).await;
		}
		let skills_index = skills_index.trim();
		let capped_memory = truncate_context_bytes(memory_index.trim(), 4 * 1024);
		let memory_index = capped_memory
			.strip_suffix("[...truncated]")
			.unwrap_or(capped_memory.as_str())
			.trim_end();
		if !blocks.is_empty()
			|| !files.is_empty()
			|| append.is_some()
			|| !skills_index.is_empty()
			|| !memory_index.is_empty()
		{
			let mut block = format!("## Workspace\n- workspace: {}", workspace_name);
			if !files.is_empty() {
				block.push_str(
					"\n\nThe following project context files are part of the workspace instructions \
					 and MUST be followed:",
				);
			}
			if !model.trim().is_empty() {
				block.push_str(&format!("\n- Model: {}", model.trim()));
			}
			for (path, content) in &files {
				block.push_str(&format!("\n<file path=\"{}\">\n{}\n</file>", path, content.trim()));
			}
			if let Some(append) = &append {
				block.push_str("\n\n");
				block.push_str(append.trim());
			}
			if !skills_index.is_empty() {
				block.push_str("\n\nAvailable skills (read one with skill://<name>):\n");
				block.push_str(skills_index);
			}
			if !memory_index.is_empty() {
				block.push_str("\n\n## Memory\n");
				block.push_str(memory_index);
			}
			blocks.push(block);
		}
		blocks
	}
}

// Characterization tests (Wave 3): pin the pure helpers — reminder
// placement rules (compaction-summary skip), char-boundary truncate,
// fence-aware paragraph split — before any god-file split touches
// this module.
#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::Message;

	fn msg(role: MessageRole, text: &str) -> Message {
		Message {
			role,
			text: text.to_string(),
			reasoning: String::new(),
			attachments: Vec::new(),
			tool_calls: Vec::new(),
			tool_call_id: None,
			name: None,
		}
	}

	#[test]
	fn prepended_first_user_skips_compaction_summary() {
		let history = vec![
			msg(MessageRole::User, COMPACTION_SUMMARY_PREFIX),
			msg(MessageRole::Assistant, "earlier answer"),
			msg(MessageRole::User, "the real prompt"),
		];
		let (index, message) = prepended_first_user(&history, "/ws").expect("real user msg");
		assert_eq!(index, 2);
		assert!(message.text.starts_with("Date (UTC): "));
		assert!(message.text.contains("\nWorkspace: /ws\n\n"));
		assert!(message.text.ends_with("the real prompt"));
		// Pure: the input history is untouched.
		assert_eq!(history[2].text, "the real prompt");
	}

	#[test]
	fn prepended_first_user_handles_unavailable_marker_and_absence() {
		let unavailable = vec![msg(MessageRole::User, COMPACTION_SUMMARY_UNAVAILABLE)];
		assert!(prepended_first_user(&unavailable, "/ws").is_none());
		assert!(prepended_first_user(&[], "/ws").is_none());
		let only_assistant = vec![msg(MessageRole::Assistant, "hi")];
		assert!(prepended_first_user(&only_assistant, "/ws").is_none());
	}

	#[test]
	fn truncate_context_bytes_respects_char_boundary() {
		assert_eq!(truncate_context_bytes("abc", 8), "abc");
		// 3-byte '€' straddling the cut: walk back to the boundary.
		let text = "ab€cd";
		let out = truncate_context_bytes(text, 4);
		assert!(out.ends_with("[...truncated]"));
		assert!(text[..out.len() - "[...truncated]".len()].eq("ab"));
	}

	#[test]
	fn context_paragraphs_respect_fences() {
		// The blank line inside the fence must NOT split the block;
		// the blank lines after the closing fence split normally.
		let text = "one\n\n```\n\ninside fence\n\n```\n\ntwo\n\nthree";
		let blocks = context_paragraphs(text);
		assert_eq!(blocks.len(), 4);
		assert_eq!(blocks[0], "one");
		assert!(blocks[1].contains("inside fence"));
		assert_eq!(blocks[2], "two");
		assert_eq!(blocks[3], "three");
	}
}
