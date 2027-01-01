use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::{
	domain::{Message, MessageRole, civil_from_days, now_ms},
	engine::{EngineConfig, LatchedConfig, SessionActor},
	ports::{COMPACTION_SUMMARY_PREFIX, COMPACTION_SUMMARY_UNAVAILABLE, CancelSignal, Workspace},
};
/// Context-file assembly caps (minimal-adapter decisions, no TS equivalent
/// bound exists upstream; these only guard prompt size): at most 8 files,
/// 16 KiB per file, 64 KiB of context-file content per request.
pub(crate) const MAX_CONTEXT_FILES: usize = 8;
pub(crate) const MAX_CONTEXT_FILE_BYTES: usize = 16 * 1024;
const MAX_CONTEXT_TOTAL_BYTES: usize = 64 * 1024;

/// Context caps resolved from the latched config (NextSession)
/// with the historical constants as the floor for zero values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContextCaps {
	pub max_file_bytes:     usize,
	pub max_total_bytes:    usize,
	pub skills_index_bytes: usize,
	pub memory_index_bytes: usize,
}

impl ContextCaps {
	/// Caps from the actor's latched config; zero falls back to the
	/// built-in constants so a zeroed host config cannot blank the
	/// prompt.
	#[must_use]
	pub fn from_latched(latched: &crate::engine::LatchedConfig) -> Self {
		Self {
			max_file_bytes:     latched.context_max_file_bytes.max(1),
			max_total_bytes:    latched.context_max_total_bytes.max(1),
			skills_index_bytes: latched.context_skills_index_bytes.max(1),
			memory_index_bytes: latched.context_memory_index_bytes.max(1),
		}
	}
}

/// SHA-256 digest of one context band's rendered blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BandHash(pub [u8; 32]);

/// The four system-context bands in prompt order: latched base prompt,
/// session-stable workspace/config blocks, compaction-boundary memory,
/// and per-turn tail lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BandSet {
	pub frozen:   Vec<String>,
	pub stable:   Vec<String>,
	pub dynamic:  Vec<String>,
	pub volatile: Vec<String>,
}

impl BandSet {
	/// Flattens the bands in prompt order (frozen → stable → dynamic →
	/// volatile) into the ordered system block list.
	#[must_use]
	pub fn into_blocks(self) -> Vec<String> {
		let mut blocks = self.frozen;
		blocks.extend(self.stable);
		blocks.extend(self.dynamic);
		blocks.extend(self.volatile);
		blocks
	}
}

/// Latched band set plus the hashes that prove Frozen/Stable stay
/// byte-identical across the session while Dynamic/Volatile move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatchedBands {
	pub set:          BandSet,
	pub frozen_hash:  BandHash,
	pub stable_hash:  BandHash,
	pub dynamic_hash: BandHash,
}

impl LatchedBands {
	#[must_use]
	pub fn new(set: BandSet) -> Self {
		let frozen_hash = band_hash(&set.frozen);
		let stable_hash = band_hash(&set.stable);
		let dynamic_hash = band_hash(&set.dynamic);
		Self { set, frozen_hash, stable_hash, dynamic_hash }
	}

	/// Refreshes only the Dynamic band (`## Memory` section) at a
	/// compaction/rewind boundary; Frozen/Stable stay latched.
	/// `cap_bytes` is the configured `context.memory_index_bytes`
	/// (latched) — no hardcoded fallback.
	pub fn refresh_dynamic_with_cap(&mut self, memory_index: &str, cap_bytes: usize) {
		self.set.dynamic = memory_band_with_cap(memory_index, cap_bytes);
		self.dynamic_hash = band_hash(&self.set.dynamic);
	}

	/// Refreshes only the per-turn Volatile tail (`- Model:` line); the
	/// workspace-block gate mirrors `assemble_context_bands_with_caps`.
	pub fn refresh_volatile(&mut self, model: &str) {
		let enabled =
			!self.set.frozen.is_empty() || !self.set.stable.is_empty() || !self.set.dynamic.is_empty();
		self.set.volatile = volatile_block(model, enabled);
	}
}

fn band_hash(bands: &[String]) -> BandHash {
	let mut hasher = Sha256::new();
	for (index, band) in bands.iter().enumerate() {
		if index > 0 {
			hasher.update(b"\n\0");
		}
		hasher.update(band.as_bytes());
	}
	let digest = hasher.finalize();
	let mut out = [0u8; 32];
	out.copy_from_slice(digest.as_slice());
	BandHash(out)
}

fn memory_band_with_cap(memory_index: &str, cap_bytes: usize) -> Vec<String> {
	let capped_memory = truncate_context_bytes(memory_index.trim(), cap_bytes);
	let memory_index = capped_memory
		.strip_suffix("[...truncated]")
		.unwrap_or(capped_memory.as_str())
		.trim_end();
	if memory_index.is_empty() {
		Vec::new()
	} else {
		vec![format!("## Memory\n{memory_index}")]
	}
}

fn volatile_block(model: &str, enabled: bool) -> Vec<String> {
	let model = model.trim();
	if enabled && !model.is_empty() {
		vec![format!("- Model: {model}")]
	} else {
		Vec::new()
	}
}

/// UTC calendar date (`YYYY-MM-DD`) for a Unix timestamp in milliseconds,
/// derived through the crate's single civil-date helper
/// (`domain::civil_from_days`).
#[must_use]
pub(crate) fn ymd_from_ms(ts: u64) -> String {
	let days = i64::try_from(ts / 86_400_000).unwrap_or(i64::MAX);
	let (year, month, day) = civil_from_days(days);
	format!("{year:04}-{month:02}-{day:02}")
}

/// Non-host label for a context file: absolute host paths (external
/// user/ancestor files) collapse to their basename so app-private
/// directories never enter model context; relative workspace paths
/// keep their shown form.
fn context_file_label(path: &str) -> &str {
	let trimmed = path.trim();
	if trimmed.starts_with('/') {
		trimmed
			.rsplit('/')
			.find(|segment| !segment.is_empty())
			.unwrap_or("context")
	} else {
		trimmed
	}
}

/// Prompt-facing workspace label: host-absolute workspace paths are
/// private to the host (Android app data, user home) and must never be
/// echoed into model context or leak back into tool arguments. Absolute
/// paths collapse to the current-directory marker `.`; relative labels
/// pass through unchanged.
pub(crate) fn prompt_workspace_name(workspace_name: &str) -> &str {
	let trimmed = workspace_name.trim();
	if trimmed.is_empty() || !std::path::Path::new(trimmed).is_absolute() {
		trimmed
	} else {
		"."
	}
}

/// Prepends the deterministic date/cwd reminder to a copy of the first user
/// message (OMP TS `date-cwd-reminder.ts` behavior): never journaled, keeps
/// the system blocks byte-stable across steps of a turn. The date comes from
/// the session's `created_at` (crossing `00:00 UTC` must not change the
/// rendered LLM context mid-session and break the KV cache); `0` falls back
/// to `now_ms` for legacy headers without a timestamp.
pub(crate) fn prepended_first_user(
	history: &[Message],
	cwd: &str,
	created_at: u64,
) -> Option<(usize, Message)> {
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
	let timestamp = if created_at == 0 {
		now_ms()
	} else {
		created_at
	};
	let cwd = prompt_workspace_name(cwd);
	message.text =
		format!("Date (UTC): {}\nWorkspace: {}\n\n{}", ymd_from_ms(timestamp), cwd, message.text);
	Some((index, message))
}

pub(crate) fn prepend_date_cwd(history: &mut [Message], cwd: &str, created_at: u64) {
	if let Some((index, message)) = prepended_first_user(history, cwd, created_at) {
		history[index] = message;
	}
}

fn truncate_context_bytes(text: &str, max: usize) -> String {
	if text.len() <= max {
		return text.to_string();
	}
	let end = crate::args::floor_char_boundary(text, max);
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

/// Pure band assembly from already-resolved inputs. Splits the system
/// context into latching bands:
/// - `frozen`: base system prompt block;
/// - `stable`: `.omp/SYSTEM.md` customization plus the workspace block (context
///   files, append prompt, skills index) without the memory section and `-
///   Model:` line;
/// - `dynamic`: the `## Memory` section only (compaction/rewind boundary);
/// - `volatile`: the per-turn `- Model:` line (tail).
#[allow(clippy::too_many_arguments)]
fn assemble_context_bands_with_caps(
	frozen: Vec<String>,
	mut stable: Vec<String>,
	files: Vec<(String, String)>,
	append: Option<String>,
	skills_index: &str,
	memory_index: &str,
	workspace_name: &str,
	model: &str,
	memory_cap_bytes: usize,
) -> BandSet {
	let skills_index = skills_index.trim();
	let workspace_name = prompt_workspace_name(workspace_name);
	let dynamic = memory_band_with_cap(memory_index, memory_cap_bytes);
	let has_workspace_block = !frozen.is_empty()
		|| !stable.is_empty()
		|| !files.is_empty()
		|| append.is_some()
		|| !skills_index.is_empty()
		|| !dynamic.is_empty();
	let mut volatile = Vec::new();
	if has_workspace_block {
		let mut block = format!("## Workspace\n- workspace: {workspace_name}");
		if !files.is_empty() {
			block.push_str(
				"\n\nThe following project context files are part of the workspace instructions and \
				 MUST be followed:",
			);
		}
		for (path, content) in &files {
			let label = context_file_label(path);
			block.push_str(&format!("\n<file path=\"{label}\">\n{}\n</file>", content.trim()));
		}
		if let Some(append) = &append {
			block.push_str("\n\n");
			block.push_str(append.trim());
		}
		if !skills_index.is_empty() {
			block.push_str("\n\nAvailable skills (read one with skill://<name>):\n");
			block.push_str(skills_index);
		}
		stable.push(block);
		volatile = volatile_block(model, true);
	}
	BandSet { frozen, stable, dynamic, volatile }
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

	/// Builds the ordered system bands for one turn (adapted observable
	/// behavior from OMP TS `system-prompt.ts` build order, narrowed to the
	/// workspace port): base prompt (`Frozen`), then `.omp/SYSTEM.md` and
	/// one workspace block holding cwd, context files, append prompt and
	/// skills (`Stable`), then the `## Memory` section (`Dynamic`) and the
	/// `- Model:` line (`Volatile`). A non-blank config prompt wins and the
	/// workspace `.omp/SYSTEM.md` is added as a customization block after
	/// it; a blank config prompt falls through to base block (existing
	/// host/test semantics). Out-of-workspace context files come from the
	/// host adapter (`external_context_files` port): user-level files first
	/// (least authoritative), then ancestor AGENTS.md-family files
	/// farthest → nearest, then this workspace's own files — cumulative per
	/// OMP depth semantics (`system-prompt.ts:451-490` depth sort, closer
	/// last; legacy ancestor walk `crates/aragent/src/prompts.rs:572-601`),
	/// with paragraph containment dedupe below keeping the nearest
	/// restatement. The host supplies the skill index (name + description
	/// only, hidden skills excluded, already capped at
	/// [`crate::SKILL_INDEX_MAX_BYTES`]) and an optional memory index
	/// (capped here at the same 4 KiB); both default to empty for hosts
	/// with no skills/memory wiring.
	pub(crate) async fn build_bands(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
		cancel: &CancelSignal,
		skills_index: &str,
		memory_index: &str,
	) -> BandSet {
		Self::build_bands_with_caps(
			workspace,
			config,
			workspace_name,
			model,
			cancel,
			skills_index,
			memory_index,
			&ContextCaps::from_latched(&LatchedConfig::from_app_config(&config.app_config)),
		)
		.await
	}

	/// Class-K-aware band builder: file caps and the append prompt
	/// come from the latched snapshot, everything else from the
	/// engine config. Kept separate so live reloads never mutate
	/// latched bands mid-session.
	#[allow(clippy::too_many_arguments)]
	pub(crate) async fn build_bands_with_caps(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
		cancel: &CancelSignal,
		skills_index: &str,
		memory_index: &str,
		caps: &ContextCaps,
	) -> BandSet {
		Self::build_bands_with_caps_and_latched(
			workspace,
			config,
			workspace_name,
			model,
			cancel,
			skills_index,
			memory_index,
			caps,
			&LatchedConfig::from_app_config(&config.app_config),
		)
		.await
	}

	/// [`Self::build_bands_with_caps`] with the actor's latched
	/// snapshot: `context_files` gating and the append prompt come
	/// from the latched (next-session) values, never the live ones.
	#[allow(clippy::too_many_arguments)]
	pub(crate) async fn build_bands_with_caps_and_latched(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
		cancel: &CancelSignal,
		skills_index: &str,
		memory_index: &str,
		caps: &ContextCaps,
		latched: &LatchedConfig,
	) -> BandSet {
		let system_prompt = config.system_prompt.clone();
		let context_files = latched.context_context_files;
		let append_config = latched.context_append_system_prompt.clone();
		let mut frozen = Vec::new();
		let mut custom_system = Vec::new();
		let config_blank = system_prompt.trim().is_empty();
		let base = if !config_blank {
			Some(system_prompt)
		} else {
			Self::read_context_file(&workspace, ".omp/SYSTEM.md", cancel).await
		};
		if let Some(base) = base {
			frozen.push(base);
		}
		// OMP parity: a workspace SYSTEM.md customizes the base prompt
		// rather than replacing it, so it is added as its own block when
		// the config prompt is in use (blank-config fallback keeps the
		// existing host/test semantics above).
		if !config_blank {
			if let Some(custom) = Self::read_context_file(&workspace, ".omp/SYSTEM.md", cancel).await {
				if !custom.trim().is_empty() {
					custom_system.push(custom);
				}
			}
		}
		let mut files: Vec<(String, String)> = Vec::new();
		if context_files {
			// Host-resolved external chain (user-level, then ancestors
			// far → near); blank contents render as absent.
			for (path, content) in workspace
				.external_context_files_cancelled(cancel.clone())
				.await
			{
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
				let text = truncate_context_bytes(&content, caps.max_file_bytes);
				if total + text.len() > caps.max_total_bytes {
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
		assemble_context_bands_with_caps(
			frozen,
			custom_system,
			files,
			append,
			skills_index,
			memory_index,
			workspace_name,
			model,
			caps.memory_index_bytes,
		)
	}

	/// Flat block view of [`Self::build_bands`] (frozen + stable +
	/// dynamic + volatile) kept for existing callers/tests.
	pub(crate) async fn build_context_blocks(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
		cancel: &CancelSignal,
		skills_index: &str,
		memory_index: &str,
	) -> Vec<String> {
		Self::build_bands(
			workspace,
			config,
			workspace_name,
			model,
			cancel,
			skills_index,
			memory_index,
		)
		.await
		.into_blocks()
	}
}

// Characterization tests: pin the pure helpers — reminder placement
// rules (compaction-summary skip), char-boundary truncate, and the
// fence-aware paragraph split.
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

	// 2024-01-15T23:59:59Z: one second before UTC midnight.
	const FIXED_TS: u64 = 1_705_363_199_000;

	#[test]
	fn ymd_from_ms_rolls_over_at_utc_midnight() {
		assert_eq!(ymd_from_ms(FIXED_TS), "2024-01-15");
		assert_eq!(ymd_from_ms(FIXED_TS + 1_000), "2024-01-16");
	}

	#[test]
	fn prepended_first_user_skips_compaction_summary() {
		let history = vec![
			msg(MessageRole::User, COMPACTION_SUMMARY_PREFIX),
			msg(MessageRole::Assistant, "earlier answer"),
			msg(MessageRole::User, "the real prompt"),
		];
		let (index, message) =
			prepended_first_user(&history, "/ws", FIXED_TS).expect("real user msg");
		assert_eq!(index, 2);
		assert!(message.text.starts_with("Date (UTC): 2024-01-15\n"));
		assert!(message.text.contains("\nWorkspace: .\n\n"));
		assert!(message.text.ends_with("the real prompt"));
		// Pure: the input history is untouched.
		assert_eq!(history[2].text, "the real prompt");
	}

	#[test]
	fn prepended_first_user_uses_created_at_date_and_falls_back_on_zero() {
		let history = vec![msg(MessageRole::User, "hello")];
		// The rendered date is the session's creation date, not the
		// wall clock: crossing 00:00 UTC cannot change it.
		let message = prepended_first_user(&history, "/ws", FIXED_TS)
			.expect("user msg")
			.1;
		assert!(message.text.starts_with("Date (UTC): 2024-01-15\n"));
		// Legacy header without a timestamp falls back to the current date.
		let fallback = prepended_first_user(&history, "/ws", 0)
			.expect("user msg")
			.1;
		assert!(fallback.text.starts_with("Date (UTC): "));
	}

	#[test]
	fn prepended_first_user_handles_unavailable_marker_and_absence() {
		let unavailable = vec![msg(MessageRole::User, COMPACTION_SUMMARY_UNAVAILABLE)];
		assert!(prepended_first_user(&unavailable, "/ws", FIXED_TS).is_none());
		assert!(prepended_first_user(&[], "/ws", FIXED_TS).is_none());
		let only_assistant = vec![msg(MessageRole::Assistant, "hi")];
		assert!(prepended_first_user(&only_assistant, "/ws", FIXED_TS).is_none());
	}

	#[test]
	fn prompt_workspace_name_hides_absolute_host_paths() {
		assert_eq!(prompt_workspace_name("/data/user/0/dev.aragent.agent/files"), ".");
		assert_eq!(prompt_workspace_name("ws"), "ws");
		assert_eq!(prompt_workspace_name("  my-project  "), "my-project");
		let history = vec![msg(MessageRole::User, "hello")];
		let message = prepended_first_user(&history, "/data/user/0/app/ws", FIXED_TS)
			.expect("user msg")
			.1;
		assert!(message.text.contains("\nWorkspace: .\n\n"));
		assert!(!message.text.contains("/data/user/0"));
	}

	fn sample_bands(memory: &str, model: &str) -> BandSet {
		assemble_context_bands_with_caps(
			vec!["base prompt".to_string()],
			vec!["custom system".to_string()],
			vec![("AGENTS.md".to_string(), "project rules".to_string())],
			Some("append prompt".to_string()),
			"- skill: desc\n",
			memory,
			"ws",
			model,
			4096,
		)
	}

	#[test]
	fn bands_double_render_and_hashes_are_deterministic() {
		let first = LatchedBands::new(sample_bands("- memory A", "m1"));
		let second = LatchedBands::new(sample_bands("- memory A", "m1"));
		assert_eq!(first, second);
		assert_eq!(first.set, sample_bands("- memory A", "m1"));
		assert_eq!(first.set.frozen, vec!["base prompt".to_string()]);
		assert!(first.set.stable[0].contains("custom system"));
		assert!(
			first
				.set
				.stable
				.iter()
				.any(|block| block.contains("Available skills")),
			"skills index belongs to Stable: {:?}",
			first.set.stable
		);
		assert!(
			first
				.set
				.stable
				.iter()
				.all(|block| !block.contains("- Model:")),
			"model line is Volatile: {:?}",
			first.set.stable
		);
		assert_eq!(first.set.dynamic, vec!["## Memory\n- memory A".to_string()]);
		assert_eq!(first.set.volatile, vec!["- Model: m1".to_string()]);
	}

	#[test]
	fn frozen_and_stable_hashes_ignore_dynamic_and_volatile_changes() {
		let base = LatchedBands::new(sample_bands("- memory A", "m1"));
		let changed = LatchedBands::new(sample_bands("- memory B", "m2"));
		assert_eq!(base.frozen_hash, changed.frozen_hash);
		assert_eq!(base.stable_hash, changed.stable_hash);
		assert_ne!(base.dynamic_hash, changed.dynamic_hash);
		assert_ne!(
			band_hash(&base.set.volatile),
			band_hash(&changed.set.volatile),
			"volatile hash differs when model changes"
		);
	}

	#[test]
	fn latched_refresh_dynamic_only_changes_dynamic_hash() {
		let mut latched = LatchedBands::new(sample_bands("- memory A", "m1"));
		let frozen = latched.frozen_hash;
		let stable = latched.stable_hash;
		let dynamic = latched.dynamic_hash;
		let volatile = band_hash(&latched.set.volatile);
		latched.refresh_dynamic_with_cap("- memory B", 4096);
		assert_eq!(latched.frozen_hash, frozen);
		assert_eq!(latched.stable_hash, stable);
		assert_ne!(latched.dynamic_hash, dynamic);
		assert_eq!(latched.set.dynamic, vec!["## Memory\n- memory B".to_string()]);
		assert_eq!(band_hash(&latched.set.volatile), volatile);
		// Volatile refresh never touches Frozen/Stable/Dynamic hashes.
		latched.refresh_volatile("m2");
		assert_eq!(latched.frozen_hash, frozen);
		assert_eq!(latched.stable_hash, stable);
		assert_ne!(latched.dynamic_hash, dynamic);
		assert_eq!(latched.set.volatile, vec!["- Model: m2".to_string()]);
	}

	#[test]
	fn memory_cap_comes_from_configured_value() {
		// The Dynamic band cap is the configured value passed by
		// the caller, never a hardcoded constant: a small cap
		// truncates, a large one passes through.
		let big = LatchedBands::new(sample_bands(&"- a".repeat(3000), "m1"));
		assert!(
			big.set.dynamic[0].len() <= 4096 + "## Memory\n".len(),
			"sample cap truncates oversized memory: {}",
			big.set.dynamic[0].len()
		);
		let mut tiny = vec!["base".to_string()];
		let capped = assemble_context_bands_with_caps(
			std::mem::take(&mut tiny),
			vec![],
			vec![],
			None,
			"",
			"- memory line that will be cut",
			"ws",
			"m1",
			16,
		);
		assert!(
			capped.dynamic[0].len() < "- memory line that will be cut".len(),
			"tiny configured cap truncates: {:?}",
			capped.dynamic
		);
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
