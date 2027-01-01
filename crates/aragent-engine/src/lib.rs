//! Minimal, portable core for the `aragent-engine` vertical slice.
//!
//! This crate contains only domain types, ports, the session actor/engine and
//! the JSON protocol types. It does not know Android, JNI, HTTP, SQLite or the
//! legacy `aragent`/`pi-agent` crates.
#![cfg_attr(
	test,
	allow(clippy::unwrap_used, clippy::expect_used, reason = "tests assert on known-good fixtures")
)]

// Internal modules are crate-private; the public surface is the root
// re-exports below plus `protocol` (the one module path external
// crates name directly, e.g. `aragent_engine::protocol::parse_id_only`
// from the Android JNI bridge).
pub(crate) mod app_host;
pub(crate) mod args;
pub(crate) mod compaction;
pub(crate) mod config;
pub mod config_meta;
pub(crate) mod context_build;
pub(crate) mod details;
pub(crate) mod diff;
pub(crate) mod domain;
pub(crate) mod edit_core;
pub(crate) mod engine;
pub(crate) mod hooks;
pub(crate) mod internal_url;
pub(crate) mod output_sink;
pub(crate) mod skills;
pub(crate) mod syntax_check;
pub mod text_safety;
pub use skills::{
	ParsedSkill, SKILL_INDEX_MAX_BYTES, Skill, SkillContent, SkillSnapshot, compare_skill_order,
	open_skill, parse_skill_document, resolve_skill_uri, split_frontmatter,
};
pub(crate) mod policy;
pub(crate) mod ports;
pub mod protocol;
pub(crate) mod queue;
pub(crate) mod repetition;
pub mod secrets;
pub(crate) mod session_actor;
pub(crate) mod todo;
pub(crate) mod tool_scheduler;
pub(crate) mod tools;
pub(crate) mod turn_loop;

pub use args::floor_char_boundary;
pub use config::{
	AppConfig, AppConfigPatch, ConfigProvenance, ConfigReloadReport, ConfigWarning, ParsedConfig,
	PermissionsParseFailure, default_deny_commands, default_protected_paths, diff_configs,
	mark_edited, parse_config_text, render_commented_template, sanitize_project_patch,
	union_add_only_lists,
};
pub use domain::*;
pub use edit_core::{EditMode, EditSettings};
pub use engine::{
	AppHost, EngineConfig, LatchedConfig, SubagentConfig, SubagentRoleBudget, SubagentRoleOverrides,
};
pub use hooks::{
	AfterToolCall, BeforeModelCall, BeforeToolCall, GateHook, HookAction, HookDecision, HookEntry,
	HookFileConfig, HookMatcher, HookPipeline, HookWarning, PreCompactEvent, ProjectHooks,
	ProjectHooksLoad, ProjectHooksLoader, SessionResetter, StreamRule, StreamRuleMatch,
	ToolGateEvent, ToolMatcher, ToolResultEvent, TurnEndEvent, TurnStartEvent, hook_trust_hash,
	local_script_paths, parse_hook_file,
};
pub use policy::{
	CallSubject, PermissionMode, PolicyAction, PolicyConfig, ToolPolicy, call_subjects,
	deny_command_matches, hooks_dir_write, is_configured_protected_path, is_protected_path,
	protected_write, protected_write_with,
};
pub use ports::*;
pub use text_safety::{
	events_contain_external_content, external_content_write_block, is_external_content_tool_name,
	is_external_invisible_control, strip_external_invisible, strip_external_invisible_owned,
	tool_result_is_external_content,
};
pub use tools::SubagentSemaphorePolicy;
