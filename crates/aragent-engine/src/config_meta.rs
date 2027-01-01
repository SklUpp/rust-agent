//! Declarative metadata for every `AppConfig` key: scope (when a
//! change takes effect), project-file policy (what a cloned
//! repository may set), and the hint shown in generated templates
//! and UIs. The parser walks this registry, so a key without a row
//! here is unreachable from `config.toml` — and a field without a
//! row fails the coverage test in `config.rs`.

/// When a config change becomes effective.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyScope {
	/// Applies to the next tool call / turn step without reopening
	/// the session. Stored behind a shared lock and re-read per use.
	Live,
	/// Applies immediately when the user switches models (including
	/// per-model `edit.model_overrides`): no UI pending badge.
	OnModelSwitch,
	/// Prefix-breaking change deferred until the nearest compaction
	/// or rewind boundary; read from the latched snapshot until then.
	AtCompaction,
	/// Latched at session open (KV-cache sensitive): applies from
	/// the next session only.
	NextSession,
	/// Host ports are built once at process/host construction and
	/// never rebuilt by a config reload: applies only after a
	/// process restart (not merely the next session).
	Restart,
}

/// What `<workspace>/.aragent/config.toml` may do with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectPolicy {
	/// Project file may set the key freely.
	Allow,
	/// Project file may only append to the global list; it can
	/// never remove or replace entries.
	AddOnly,
	/// Project file may not set the key at all; attempts are cut
	/// with a `ConfigWarning`.
	Forbid,
}

/// One config key: dotted TOML path, scope, project policy, hints.
#[derive(Debug, Clone, Copy)]
pub struct ConfigKeyMeta {
	/// Dotted path, e.g. `tools.disabled`.
	pub key:                 &'static str,
	/// Owning TOML section, e.g. `tools`.
	pub section:             &'static str,
	pub scope:               ApplyScope,
	pub project_policy:      ProjectPolicy,
	/// What the knob controls (one line).
	pub hint_what:           &'static str,
	/// Recommended setting / trade-off (one line).
	pub hint_recommendation: &'static str,
}

const fn key(
	key: &'static str,
	section: &'static str,
	scope: ApplyScope,
	project_policy: ProjectPolicy,
	hint_what: &'static str,
	hint_recommendation: &'static str,
) -> ConfigKeyMeta {
	ConfigKeyMeta { key, section, scope, project_policy, hint_what, hint_recommendation }
}

use ApplyScope::{AtCompaction, Live, NextSession, OnModelSwitch, Restart};
use ProjectPolicy::{AddOnly, Allow, Forbid};

/// Every `AppConfig` key, grouped by section. Order matters only
/// for template rendering; parsing is order-independent.
pub static CONFIG_META: &[ConfigKeyMeta] = &[
	key(
		"permissions.mode",
		"permissions",
		Live,
		Forbid,
		"Preset permission matrix: yolo, accept, prompt, readonly.",
		"yolo allows everything except deny_commands; accept asks before writes and commands.",
	),
	key(
		"permissions.tool_overrides",
		"permissions",
		Live,
		Forbid,
		"Per-tool action overrides: { bash = \"ask\" }.",
		"Use for one-off exceptions; disabled tools belong in tools.disabled instead.",
	),
	key(
		"permissions.deny_commands",
		"permissions",
		Live,
		AddOnly,
		"Command prefixes always denied in bash/eval, matched on token boundaries.",
		"Empty list disables the guard entirely; projects may only add entries.",
	),
	key(
		"permissions.protected_paths",
		"permissions",
		Live,
		AddOnly,
		"Glob paths whose writes are protected (Ask outside yolo).",
		"Projects may only add paths; removing protection requires the global file.",
	),
	key(
		"tools.disabled",
		"tools",
		AtCompaction,
		AddOnly,
		"Tool names removed from the model roster at session start.",
		"Saves prefix tokens and stops useless calls; unknown names warn with a suggestion.",
	),
	key(
		"tools.bash_timeout_secs",
		"tools",
		Live,
		Allow,
		"Default bash timeout in seconds when the model omits timeout.",
		"300 covers most builds; raise for long test suites on slow devices.",
	),
	key(
		"tools.eval_timeout_secs",
		"tools",
		Live,
		Allow,
		"Default eval timeout in seconds when the model omits timeout.",
		"30 is enough for snippets; raise only for batch computations.",
	),
	key(
		"tools.git_bin",
		"tools",
		NextSession,
		Forbid,
		"Explicit git binary path for the host git port.",
		"Leave unset to use the bundled git; projects must not redirect it. Applies after app \
		 restart.",
	),
	key(
		"execution.max_steps",
		"execution",
		Live,
		Allow,
		"Tool/model steps per turn before the turn fails.",
		"100 suits long investigations; lower to bound runaway loops.",
	),
	key(
		"execution.stream_retries",
		"execution",
		Live,
		Allow,
		"Retries of a failed model stream before the turn fails.",
		"5 absorbs transient provider errors; values above 10 rarely help.",
	),
	key(
		"execution.read_only_window",
		"execution",
		Live,
		Allow,
		"Max concurrent read-only tool calls in one batch.",
		"4 balances speed and memory on phones; 1..=8.",
	),
	key(
		"execution.retry_sleep_cap_secs",
		"execution",
		Live,
		Allow,
		"Upper bound of a single retry sleep between stream attempts.",
		"Keep near 60 so a wedged provider cannot stall a turn for minutes.",
	),
	key(
		"execution.retry_on_thinking_only",
		"execution",
		Live,
		Allow,
		"Allow one retry after a stream cutoff that emitted only thinking deltas.",
		"true saves transient thinking-only cutoffs once; false fails fast on the first.",
	),
	key(
		"execution.preserve_and_continue",
		"execution",
		NextSession,
		Allow,
		"Reserved gate for preserve-and-continue after a malformed-function cutoff.",
		"false until a malformed-function continuation branch exists; cap is 3 per prompt.",
	),
	key(
		"execution.wrap_up_enabled",
		"execution",
		Live,
		Allow,
		"Give the model one final tools-disabled wrap-up step at max_steps.",
		"true salvages a meaningful summary instead of an abrupt step-limit failure.",
	),
	key(
		"execution.thinking_level",
		"execution",
		Live,
		Allow,
		"Default reasoning level name forwarded to the model (None = provider default).",
		"Model-specific strings; leave unset unless your provider names levels.",
	),
	key(
		"subagents.max_depth",
		"subagents",
		NextSession,
		Allow,
		"How deep subagents may nest (0 = no task tool for children).",
		"2 keeps recursion bounded; 0 disables delegation entirely.",
	),
	key(
		"subagents.max_concurrent",
		"subagents",
		Live,
		Allow,
		"Max simultaneously running subagents; overflow waits (Queue).",
		"4 fits phone memory; raising it trades RAM for parallelism.",
	),
	key(
		"subagents.explorer_steps",
		"subagents",
		NextSession,
		Allow,
		"Soft step budget for explorer subagents.",
		"40 covers most read-only sweeps.",
	),
	key(
		"subagents.reviewer_steps",
		"subagents",
		NextSession,
		Allow,
		"Soft step budget for reviewer subagents.",
		"50 leaves room for a full diff review pass.",
	),
	key(
		"subagents.finish_timeout_secs",
		"subagents",
		NextSession,
		Allow,
		"Wall-clock budget for one subagent spawn before it is abandoned.",
		"300 matches one long build; the child keeps running detached.",
	),
	key(
		"compaction.threshold_percent",
		"compaction",
		NextSession,
		Allow,
		"Context percent at which history auto-compacts.",
		"85 leaves a 15% reserve; lower values compact earlier and cheaper.",
	),
	key(
		"compaction.keep_recent_tokens",
		"compaction",
		NextSession,
		Allow,
		"Estimated tokens of recent history kept verbatim across compaction.",
		"20000 keeps the working tail readable after summarization.",
	),
	key(
		"compaction.max_output_tokens",
		"compaction",
		NextSession,
		Allow,
		"Output reserve subtracted from the usable context window.",
		"4096 matches typical completion caps.",
	),
	key(
		"compaction.fast_model",
		"compaction",
		Live,
		Forbid,
		"Model used for compaction summaries instead of the turn model.",
		"A small fast model cuts compaction cost; projects must not redirect spend.",
	),
	key(
		"compaction.shake_enabled",
		"compaction",
		AtCompaction,
		Allow,
		"Mask heavy old tool results into pinned artifacts at compaction before summarizing.",
		"Enabled by default; refresh applies at the next compaction/rewind boundary.",
	),
	key(
		"compaction.shake_min_tool_tokens",
		"compaction",
		AtCompaction,
		Allow,
		"Minimum estimated tokens of a tool result eligible for masking/spill.",
		"2000 skips small outputs; lower values mask more aggressively.",
	),
	key(
		"compaction.progress_guard_percent",
		"compaction",
		AtCompaction,
		Allow,
		"Compaction must shrink context below this percent of its before size or cool down.",
		"80 requires a 20% reduction; stops repeated no-progress compactions.",
	),
	key(
		"compaction.http413_headroom_percent",
		"compaction",
		AtCompaction,
		Allow,
		"Window headroom reserved under triggers/overflow retries for reply and prompt.",
		"10 leaves 10% free so a 413 retry has room for the summarizer reply.",
	),
	key(
		"edit.mode",
		"edit",
		AtCompaction,
		Allow,
		"Edit payload style: replace, apply_patch, or hashline.",
		"replace is the safe default; hashline needs seen-line tracking.",
	),
	key(
		"edit.model_overrides",
		"edit",
		OnModelSwitch,
		Allow,
		"Per-model edit mode overrides keyed by exact model ID (table model = mode).",
		"Applied when the user switches to that model; exact IDs only, never inferred.",
	),
	key(
		"edit.hashline_post_context_lines",
		"edit",
		Live,
		Allow,
		"Lines of post-edit context shown around new hashline tags and stale-tag misses.",
		"5 gives enough anchoring context; capped at 40 lines per file.",
	),
	key(
		"edit.hashline_fallback_after",
		"edit",
		Live,
		Allow,
		"Consecutive hashline failures before a one-time apply_patch hint.",
		"3 keeps noisy retries quiet while still suggesting the fallback format.",
	),
	key(
		"edit.enforce_seen_lines",
		"edit",
		NextSession,
		Allow,
		"Hashline edits must target lines recorded as seen this session.",
		"True prevents blind edits at the cost of occasional retries.",
	),
	key(
		"edit.syntax_check",
		"edit",
		Live,
		Allow,
		"Run the syntax checker after edits and report breakage.",
		"Keep true; it is cheap insurance against broken files.",
	),
	key(
		"context.context_files",
		"context",
		AtCompaction,
		Allow,
		"Load project context files (AGENTS.md et al.) into the prompt.",
		"Disable only for benchmark runs; files carry project rules.",
	),
	key(
		"context.max_file_bytes",
		"context",
		AtCompaction,
		Allow,
		"Per-file byte cap for loaded context files.",
		"16384 keeps one huge file from eating the prompt.",
	),
	key(
		"context.max_total_bytes",
		"context",
		AtCompaction,
		Allow,
		"Total byte cap across all loaded context files.",
		"65536 bounds the whole context-files block.",
	),
	key(
		"context.skills_index_bytes",
		"context",
		AtCompaction,
		Allow,
		"Byte cap for the available-skills index in the prompt.",
		"4096 fits ~40 skill names; raise with large skill libraries.",
	),
	key(
		"context.memory_index_bytes",
		"context",
		AtCompaction,
		Allow,
		"Byte cap for the passive memory index in the prompt.",
		"4096 keeps recalled-memory headers compact.",
	),
	key(
		"context.append_system_prompt",
		"context",
		AtCompaction,
		Forbid,
		"Extra system prompt text appended after the built-in prompt.",
		"Global only: a repository must not inject system-level instructions.",
	),
	key(
		"checkpoints.per_turn",
		"checkpoints",
		Live,
		Allow,
		"Write a git checkpoint after every turn.",
		"Enables rewind; disable on CLI batch runs to save disk.",
	),
	key(
		"checkpoints.max_file_mb",
		"checkpoints",
		NextSession,
		Allow,
		"Maximum file size captured in a shadow checkpoint, in MiB (0 excludes non-empty files).",
		"4 keeps snapshots small; tracked files above the cap are skipped and never truncated. \
		 Applies after app restart.",
	),
	key(
		"checkpoints.max_turns_per_session",
		"checkpoints",
		NextSession,
		Allow,
		"Maximum shadow checkpoints retained per session before pruning.",
		"50 bounds disk growth while keeping a deep rewind window. Applies after app restart.",
	),
	key(
		"checkpoints.excludes",
		"checkpoints",
		NextSession,
		AddOnly,
		"Extra gitignore-style paths excluded from shadow checkpoints.",
		"Projects may only add entries on top of the hard exclusion floor. Applies after app \
		 restart.",
	),
	key(
		"memory.enabled",
		"memory",
		AtCompaction,
		Allow,
		"Passive memory index injection and memory tools.",
		"False also removes the memory index from the prompt.",
	),
	key(
		"memory.recall_limit",
		"memory",
		Live,
		Allow,
		"Max hits returned by one memory recall.",
		"20 is a good default; larger values flood the result.",
	),
	key(
		"memory.allow_from_external_content",
		"memory",
		Live,
		Forbid,
		"Allow memory writes (retain, memory_edit update) in sessions that contain external content.",
		"False (default) blocks memory writes after web_fetch/web_search/MCP output reaches the \
		 model; projects may not enable it. Applies live.",
	),
	key(
		"embeddings.backend",
		"embeddings",
		Restart,
		Forbid,
		"Embedding backend: disabled, loopback, or openai_compat.",
		"disabled keeps lexical FTS5 recall; loopback targets a local server.",
	),
	key(
		"embeddings.base_url",
		"embeddings",
		Restart,
		Forbid,
		"Base URL for the embedding backend.",
		"\"\" means unset; loopback accepts local hosts only.",
	),
	key(
		"embeddings.model",
		"embeddings",
		Restart,
		Forbid,
		"Embedding model name keying stored vectors.",
		"\"\" means unset; switching the model starts a new vector space.",
	),
	key(
		"embeddings.allow_remote",
		"embeddings",
		Restart,
		Forbid,
		"Allow openai_compat embeddings to reach a non-loopback host.",
		"false keeps vectors local; enable only for a trusted remote provider.",
	),
	key(
		"web.search_fallback_ddg",
		"web",
		Restart,
		Allow,
		"Fall back to DuckDuckGo when the primary search provider fails.",
		"Keep true for resilience; disable for strict provider-only setups.",
	),
	key(
		"web.fetch_allow_local",
		"web",
		Restart,
		Forbid,
		"Allow web_fetch to reach loopback/private addresses.",
		"False blocks SSRF to a local router; projects must not enable it.",
	),
	key(
		"discovery.skills",
		"discovery",
		AtCompaction,
		Allow,
		"Skill discovery: index skills and resolve skill:// reads.",
		"False removes both the index and skill:// URL reads.",
	),
	key(
		"discovery.project_config",
		"discovery",
		Live,
		Forbid,
		"Honor <workspace>/.aragent/config.toml.",
		"Global kill-switch for project config; projects cannot set it.",
	),
	key(
		"hooks.enabled",
		"hooks",
		Live,
		Allow,
		"Master kill-switch for all hook layers (agent + project).",
		"True by default; hooks.set_enabled toggles the active session live.",
	),
	key(
		"hooks.trust",
		"hooks",
		NextSession,
		Forbid,
		"Project hooks trust mode: ask (full-file SHA-256 trust required) or all.",
		"ask blocks an untrusted .aragent/hooks/hooks.json wholesale, even in yolo.",
	),
	key(
		"hooks.soft_mode",
		"hooks",
		NextSession,
		Allow,
		"Downgrade project hook blocks to a one-shot tail hint.",
		"Off by default; hints append to tool results or the message tail, never messages[0].",
	),
	key(
		"hooks.soft_double_remind",
		"hooks",
		NextSession,
		Forbid,
		"Re-remind once when a soft-mode hook's target file stays untouched.",
		"Off by default; at most two reminders per target/rule per turn, reset each turn.",
	),
	key(
		"hooks.shell_timeout_ms",
		"hooks",
		NextSession,
		Allow,
		"Default timeout for shell hook actions in milliseconds (cap 30000).",
		"5000 bounds hook latency; per-action timeout_ms may only tighten it.",
	),
	key(
		"mcp.max_schema_tokens",
		"mcp",
		NextSession,
		Forbid,
		"Maximum estimated tokens per exposed MCP tool schema (0 = unlimited).",
		"MCP config is loaded by the host from config.toml/.mcp.json; projects must not widen it.",
	),
	key(
		"mcp.allow_tools",
		"mcp",
		NextSession,
		Forbid,
		"Raw MCP tool names to expose (empty means all except deny_tools).",
		"Explicit allowlists keep the model roster small; config changes re-trust servers.",
	),
	key(
		"mcp.deny_tools",
		"mcp",
		NextSession,
		Forbid,
		"Raw MCP tool names never to expose or call.",
		"Deny lists remove dangerous tools even if the server advertises them.",
	),
	key(
		"mcp.allow_local",
		"mcp",
		NextSession,
		Forbid,
		"Allow loopback MCP endpoints (SSRF policy opt-in).",
		"Off by default; only for local dev servers, with router ports still blocked.",
	),
	key(
		"mcp.servers",
		"mcp",
		NextSession,
		Forbid,
		"Per-server MCP tables ([mcp.servers.<id>]).",
		"Prefer [mcp_servers.<id>] or workspace .mcp.json; servers require explicit trust.",
	),
	key(
		"mcp_servers.servers",
		"mcp_servers",
		NextSession,
		Forbid,
		"Dynamic per-server MCP tables ([mcp_servers.<id>]).",
		"Server entries are parsed by the MCP config loader and require explicit trust.",
	),
];

/// All meta rows for one section, in registry order.
pub fn section_meta(section: &str) -> impl Iterator<Item = &'static ConfigKeyMeta> {
	CONFIG_META
		.iter()
		.filter(move |meta| meta.section == section)
}

/// Meta row for a dotted key, when registered.
pub fn key_meta(key: &str) -> Option<&'static ConfigKeyMeta> {
	CONFIG_META.iter().find(|meta| meta.key == key)
}

/// Whether `key` is a registered config key.
pub fn is_known_key(key: &str) -> bool {
	key_meta(key).is_some()
}

/// Every registered section name.
pub fn known_sections() -> impl Iterator<Item = &'static str> {
	let mut seen: Vec<&'static str> = Vec::new();
	for meta in CONFIG_META {
		if !seen.contains(&meta.section) {
			seen.push(meta.section);
		}
	}
	seen.into_iter()
}
