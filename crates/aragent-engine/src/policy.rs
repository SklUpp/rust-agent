use std::{collections::HashMap, sync::RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ports::Policy;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyAction {
	#[default]
	Allow,
	Ask,
	Deny,
}

impl PolicyAction {
	/// Lattice rank for subject folding: `Deny > Ask > Allow`.
	#[must_use]
	pub fn rank(self) -> u8 {
		match self {
			Self::Deny => 0,
			Self::Ask => 1,
			Self::Allow => 2,
		}
	}

	/// Most restrictive of two actions.
	#[must_use]
	pub fn restrictive(self, other: Self) -> Self {
		if self.rank() <= other.rank() {
			self
		} else {
			other
		}
	}
}

/// Capability a tool call exercises, for subject-based policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
	FsRead,
	FsWrite,
	Exec,
	Net,
	VcsRead,
	VcsWrite,
	Memory,
	Mcp,
	Meta,
}

/// One policy subject extracted from a tool call: the capability it
/// exercises against an optional canonical (scheme-stripped,
/// lexically normalized) path. Batched calls (`;` path lists) yield
/// one subject per candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSubject {
	pub tool:           String,
	pub scheme:         Option<String>,
	pub canonical_path: Option<String>,
	pub capability:     Capability,
}

fn subject(
	tool: &str,
	scheme: Option<String>,
	canonical_path: Option<String>,
	capability: Capability,
) -> CallSubject {
	CallSubject { tool: tool.to_string(), scheme, canonical_path, capability }
}

/// Lexical normalization for subject paths: `.` dropped, `..` pops the
/// previous normal component (retained at the root), empty components
/// skipped. No filesystem access.
fn normalize_subject_path(path: &str) -> String {
	let mut out: Vec<&str> = Vec::new();
	for component in path.split('/') {
		match component {
			"" | "." => {},
			".." => {
				if matches!(out.last(), Some(last) if *last != "..") {
					out.pop();
				} else {
					out.push(component);
				}
			},
			normal => out.push(normal),
		}
	}
	out.join("/")
}

fn split_scheme(raw: &str) -> (Option<String>, &str) {
	match raw.split_once("://") {
		Some((scheme, rest)) if !scheme.is_empty() && !scheme.contains('/') => {
			(Some(scheme.to_lowercase()), rest)
		},
		_ => (None, raw),
	}
}

fn path_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
	args.get(key).and_then(Value::as_str)
}

/// Capability for a path-bearing tool given its scheme.
fn path_capability(tool: &str, scheme: Option<&str>) -> Capability {
	match scheme {
		Some("http") | Some("https") => Capability::Net,
		Some("memory") => Capability::Memory,
		Some("git") => Capability::VcsRead,
		Some("mcp") => Capability::Mcp,
		Some(_) => {
			if matches!(tool, "write" | "edit" | "apply_patch" | "ast_edit") {
				Capability::FsWrite
			} else {
				Capability::FsRead
			}
		},
		None => {
			if matches!(tool, "write" | "edit" | "apply_patch" | "ast_edit") {
				Capability::FsWrite
			} else {
				Capability::FsRead
			}
		},
	}
}

fn batch_subjects(tool: &str, raw_path: &str) -> Vec<CallSubject> {
	raw_path
		.split(';')
		.map(str::trim)
		.filter(|candidate| !candidate.is_empty())
		.map(|candidate| {
			let (scheme, rest) = split_scheme(candidate);
			let capability = path_capability(tool, scheme.as_deref());
			subject(tool, scheme, Some(normalize_subject_path(rest)), capability)
		})
		.collect()
}

/// Extracts policy subjects from a raw tool call. Pure and total:
/// unknown tools yield one `Meta` subject; `;`-batched path lists
/// yield one subject per candidate so a single dangerous entry
/// cannot hide behind safe ones.
#[must_use]
pub fn call_subjects(tool: &str, args: &Value) -> Vec<CallSubject> {
	match tool {
		"bash" | "eval" => vec![subject(tool, None, None, Capability::Exec)],
		"read" | "write" | "edit" => match path_str(args, "path") {
			Some(raw) => {
				let subjects = batch_subjects(tool, raw);
				if subjects.is_empty() {
					vec![subject(tool, None, None, Capability::Meta)]
				} else {
					subjects
				}
			},
			None => vec![subject(tool, None, None, Capability::Meta)],
		},
		"glob" | "grep" | "ast_grep" | "find" => {
			let raw = path_str(args, "path")
				.or_else(|| path_str(args, "pattern"))
				.unwrap_or(".");
			batch_subjects(tool, raw)
		},
		"web_fetch" => {
			let url = path_str(args, "url").unwrap_or("");
			let (scheme, rest) = split_scheme(url);
			vec![subject(tool, scheme, Some(normalize_subject_path(rest)), Capability::Net)]
		},
		"web_search" => vec![subject(tool, None, None, Capability::Net)],
		"git" => {
			let verb = [path_str(args, "operation"), path_str(args, "command")]
				.into_iter()
				.flatten()
				.collect::<Vec<_>>()
				.join(" ");
			let write = ["push", "commit", "checkout", "merge", "rebase", "reset", "add", "apply"]
				.contains(&verb.split([' ', ';']).next().unwrap_or_default());
			let capability = if write {
				Capability::VcsWrite
			} else {
				Capability::VcsRead
			};
			vec![subject(tool, None, None, capability)]
		},
		"retain" | "recall" | "reflect" | "memory_edit" | "session_search" | "session_export" => {
			vec![subject(tool, Some("memory".to_string()), None, Capability::Memory)]
		},
		_ => vec![subject(
			tool,
			None,
			path_str(args, "path").map(normalize_subject_path),
			Capability::Meta,
		)],
	}
}

/// Hard gate (above YOLO and any user matrix): a filesystem write
/// whose canonical path contains a `.aragent/hooks` segment pair
/// always requires explicit approval.
#[must_use]
pub fn hooks_dir_write(subjects: &[CallSubject]) -> bool {
	subjects.iter().any(|subject| {
		subject.capability == Capability::FsWrite
			&& subject.canonical_path.as_deref().is_some_and(|path| {
				let parts: Vec<&str> = path.split('/').collect();
				parts.windows(2).any(|pair| pair == [".aragent", "hooks"])
			})
	})
}

// "Known" means registered in the shared tool registry
// (`crate::tools::shared_registry`): the matrix `default` applies
// to registered tools, and only those, unless an explicit
// `overrides` entry names the tool. Unknown names without an
// override deny (fail closed) — the engine registry gate rejects
// unknown tools before policy on the live path, but direct
// `evaluate` callers (tests, host wrappers) must never see an
// unknown tool silently allowed by a permissive default.

/// Approval matrix: one `default` action for every known tool, plus
/// per-tool `overrides` that win over it. Serialized as
/// `{"default": ..., "overrides": {...}}`; a missing field falls
/// back to the YOLO default (allow, no overrides).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PolicyConfig {
	pub default:   PolicyAction,
	pub overrides: HashMap<String, PolicyAction>,
}

impl Default for PolicyConfig {
	fn default() -> Self {
		// YOLO by default (user decision 2026-12-22): every known tool
		// is allowed without an approval prompt. Hard denies stay
		// outside this matrix (BashAwarePolicy Forbidden verdicts,
		// malformed args, unknown tools); an explicit override or a
		// non-Allow default can still re-enable Ask/Deny per tool.
		Self { default: PolicyAction::Allow, overrides: HashMap::new() }
	}
}

impl PolicyConfig {
	/// Effective action for `tool` under this snapshot: an explicit
	/// override wins, known tools fall back to `default`, and
	/// unknown tools without an override deny.
	#[must_use]
	pub fn action_for(&self, tool: &str) -> PolicyAction {
		if let Some(action) = self.overrides.get(tool) {
			return *action;
		}
		if crate::tools::shared_registry().by_name(tool).is_some() {
			self.default
		} else {
			PolicyAction::Deny
		}
	}
}

/// Live policy handle: the config sits behind an `RwLock` so hosts
/// can retune the matrix at runtime (`set_override` /
/// `remove_override` / `replace_config`) while `evaluate` snapshots
/// the effective action under a brief read lock.
#[derive(Debug)]
pub struct ToolPolicy {
	config: RwLock<PolicyConfig>,
}

impl Clone for ToolPolicy {
	fn clone(&self) -> Self {
		Self::new(self.config())
	}
}

impl ToolPolicy {
	#[must_use]
	pub fn new(config: PolicyConfig) -> Self {
		Self { config: RwLock::new(config) }
	}

	/// Owned snapshot of the current config; mutating the returned
	/// value does not affect the live policy.
	#[must_use]
	pub fn config(&self) -> PolicyConfig {
		self
			.config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// Pin one tool's action, overriding `default` until removed.
	pub fn set_override(&self, tool: impl Into<String>, action: PolicyAction) {
		self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.insert(tool.into(), action);
	}

	/// Drop one tool's override, returning it to the `default`
	/// action (or the unknown-tool deny when no default applies).
	pub fn remove_override(&self, tool: &str) -> Option<PolicyAction> {
		self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.remove(tool)
	}

	/// Replace the whole matrix atomically.
	pub fn replace_config(&self, config: PolicyConfig) {
		*self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = config;
	}
}

impl Policy for ToolPolicy {
	fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
		// Snapshot under the read lock; the guard is dropped at the
		// end of this statement-expression scope (never held across
		// an await — `evaluate` is synchronous).
		let config = self
			.config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		config.action_for(tool)
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	fn config_with(tool: &str, action: PolicyAction) -> PolicyConfig {
		let mut config = PolicyConfig::default();
		config.overrides.insert(tool.to_string(), action);
		config
	}

	#[test]
	fn default_allows_known_tools_and_denies_unknown() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		for definition in crate::tools::shared_registry().definitions() {
			assert_eq!(
				policy.evaluate(&definition.name, &json!({})),
				PolicyAction::Allow,
				"{}",
				definition.name
			);
		}
		assert_eq!(policy.evaluate("unknown", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("", &json!({})), PolicyAction::Deny);
	}

	#[test]
	fn override_wins_over_default_in_both_directions() {
		let allow_default = ToolPolicy::new(config_with("bash", PolicyAction::Ask));
		assert_eq!(allow_default.evaluate("bash", &json!({})), PolicyAction::Ask);
		assert_eq!(allow_default.evaluate("read", &json!({})), PolicyAction::Allow);

		let deny_default = ToolPolicy::new(PolicyConfig {
			default:   PolicyAction::Deny,
			overrides: HashMap::from([("read".to_string(), PolicyAction::Allow)]),
		});
		assert_eq!(deny_default.evaluate("read", &json!({})), PolicyAction::Allow);
		assert_eq!(deny_default.evaluate("bash", &json!({})), PolicyAction::Deny);
		// Unknown tools deny even under an Allow default, but an
		// explicit override for the name is honored.
		assert_eq!(
			ToolPolicy::new(PolicyConfig::default()).evaluate("custom", &json!({})),
			PolicyAction::Deny
		);
		assert_eq!(
			ToolPolicy::new(config_with("custom", PolicyAction::Allow)).evaluate("custom", &json!({})),
			PolicyAction::Allow
		);
	}

	#[test]
	fn setters_retune_live_policy_and_config_snapshots_are_owned() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		policy.set_override("write", PolicyAction::Deny);
		assert_eq!(policy.evaluate("write", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.config().overrides["write"], PolicyAction::Deny);

		assert_eq!(policy.remove_override("write"), Some(PolicyAction::Deny));
		assert_eq!(policy.remove_override("write"), None);
		assert_eq!(policy.evaluate("write", &json!({})), PolicyAction::Allow);

		// The snapshot is owned: mutating it must not leak back.
		let mut snapshot = policy.config();
		snapshot
			.overrides
			.insert("read".to_string(), PolicyAction::Deny);
		assert_eq!(policy.evaluate("read", &json!({})), PolicyAction::Allow);

		policy
			.replace_config(PolicyConfig { default: PolicyAction::Deny, overrides: HashMap::new() });
		assert_eq!(policy.evaluate("read", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.config().default, PolicyAction::Deny);
	}

	#[test]
	fn config_serializes_as_default_plus_overrides_and_parses_defaults() {
		let config = config_with("bash", PolicyAction::Ask);
		let value = serde_json::to_value(&config).expect("serialize");
		assert_eq!(value["default"], "allow");
		assert_eq!(value["overrides"]["bash"], "ask");

		let parsed: PolicyConfig =
			serde_json::from_str(r#"{"default":"deny","overrides":{"read":"allow"}}"#).expect("parse");
		assert_eq!(parsed.default, PolicyAction::Deny);
		assert_eq!(parsed.overrides["read"], PolicyAction::Allow);

		let empty: PolicyConfig = serde_json::from_str("{}").expect("empty object parses");
		assert_eq!(empty, PolicyConfig::default());
	}

	#[test]
	fn call_subjects_extracts_batches_schemes_and_capabilities() {
		let subjects = call_subjects(
			"read",
			&json!({"path": "src/a.txt; https://example.com/x; artifact://3:raw"}),
		);
		assert_eq!(subjects.len(), 3, "one subject per batch candidate: {subjects:?}");
		assert_eq!(subjects[0].capability, Capability::FsRead);
		assert_eq!(subjects[0].canonical_path.as_deref(), Some("src/a.txt"));
		assert_eq!(subjects[1].scheme.as_deref(), Some("https"));
		assert_eq!(subjects[1].capability, Capability::Net);
		assert_eq!(subjects[2].scheme.as_deref(), Some("artifact"));

		let write = call_subjects("write", &json!({"path": "./sub/../.aragent/hooks/x.sh"}));
		assert_eq!(write[0].capability, Capability::FsWrite);
		assert_eq!(
			write[0].canonical_path.as_deref(),
			Some(".aragent/hooks/x.sh"),
			"lexical normalization resolves . and .."
		);
		assert!(hooks_dir_write(&write));

		let git_read = call_subjects("git", &json!({"command": "log --oneline"}));
		assert_eq!(git_read[0].capability, Capability::VcsRead, "read verbs stay VcsRead");
		let git_write = call_subjects("git", &json!({"command": "push origin main"}));
		assert_eq!(git_write[0].capability, Capability::VcsWrite, "push is a write");
		let git_op = call_subjects("git", &json!({"operation": "status"}));
		assert_eq!(git_op[0].capability, Capability::VcsRead);

		let exec = call_subjects("bash", &json!({"command": "ls"}));
		assert_eq!(exec[0].capability, Capability::Exec);
		let meta = call_subjects("todo", &json!({"op": "view"}));
		assert_eq!(meta[0].capability, Capability::Meta);
	}

	#[test]
	fn hooks_dir_rule_forces_ask_under_yolo_and_deny_still_wins() {
		// Default YOLO ToolPolicy: hooks-dir write must Ask, not Allow.
		let policy = ToolPolicy::new(PolicyConfig::default());
		let subjects = call_subjects("write", &json!({"path": ".aragent/hooks/pre.json"}));
		assert_eq!(policy.evaluate_subjects(&subjects, &json!({})), PolicyAction::Ask);
		// A subdir write also trips; a read of the same tree does not.
		let nested = call_subjects("edit", &json!({"path": "proj/.aragent/hooks/x"}));
		assert_eq!(policy.evaluate_subjects(&nested, &json!({})), PolicyAction::Ask);
		let read = call_subjects("read", &json!({"path": ".aragent/hooks/pre.json"}));
		assert_eq!(policy.evaluate_subjects(&read, &json!({})), PolicyAction::Allow);
		// Explicit Deny matrix still beats the Ask floor (lattice fold).
		let deny = ToolPolicy::new(config_with("write", PolicyAction::Deny));
		assert_eq!(deny.evaluate_subjects(&subjects, &json!({})), PolicyAction::Deny);
	}
}
