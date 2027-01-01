//! Host-side project hooks loader: reads `.aragent/hooks/hooks.json`
//! through the `Workspace` port, verifies full-file SHA-256 trust from a
//! separate local-state file (never `config.toml`), and returns visible
//! warnings for untrusted/broken hooks.

use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
};

use aragent_engine::{
	AppConfig, BoundedFile, ErrorCode, HookFileConfig, HookWarning, ProjectHooksLoad,
	ProjectHooksLoader, Workspace, hook_trust_hash, local_script_paths, parse_hook_file,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub const HOOKS_JSON_PATH: &str = ".aragent/hooks/hooks.json";
const LOCAL_STATE_FILE: &str = "hooks_trust.json";

/// Trust records keyed by workspace root, stored next to (but never in)
/// `config.toml` under `<config_root>/local_state/hooks_trust.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustState {
	#[serde(default)]
	workspaces: BTreeMap<String, String>,
}

/// Host adapter for project hooks loading and SHA-256 trust checks.
pub struct LocalProjectHooksLoader {
	local_state: PathBuf,
	/// Serializes trust read-modify-write across concurrent
	/// load/record/clear callers sharing this loader instance.
	trust_lock:  std::sync::Mutex<()>,
}

impl LocalProjectHooksLoader {
	/// `config_root` is the host's user config directory; trust lives in
	/// `<config_root>/local_state/hooks_trust.json`.
	#[must_use]
	pub fn new(config_root: &Path) -> Self {
		Self { local_state: config_root.join("local_state"), trust_lock: std::sync::Mutex::new(()) }
	}

	fn trust_path(&self) -> PathBuf {
		self.local_state.join(LOCAL_STATE_FILE)
	}

	/// Caller MUST hold [`Self::trust_lock`].
	fn read_trust_unlocked(&self) -> TrustState {
		std::fs::read_to_string(self.trust_path())
			.ok()
			.and_then(|text| serde_json::from_str(&text).ok())
			.unwrap_or_default()
	}

	/// Caller MUST hold [`Self::trust_lock`].
	fn write_trust_unlocked(&self, state: &TrustState) -> Result<(), String> {
		std::fs::create_dir_all(&self.local_state).map_err(|error| error.to_string())?;
		let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
		crate::config_store::write_atomic(&self.trust_path(), &text)
	}

	/// Persist a full-file SHA-256 trust hash for `workspace_key`.
	pub fn record_trust(&self, workspace_key: &str, hash: &str) -> Result<(), String> {
		let _guard = self
			.trust_lock
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let mut state = self.read_trust_unlocked();
		state
			.workspaces
			.insert(workspace_key.to_string(), hash.to_string());
		self.write_trust_unlocked(&state)
	}

	/// Caller MUST hold [`Self::trust_lock`].
	fn clear_trust_unlocked(&self, workspace_key: &str) -> Result<(), String> {
		let mut state = self.read_trust_unlocked();
		if state.workspaces.remove(workspace_key).is_some() {
			self.write_trust_unlocked(&state)?;
		}
		Ok(())
	}

	/// Drop a trust record (SHA-256 mismatch resets trust).
	pub fn clear_trust(&self, workspace_key: &str) -> Result<(), String> {
		let _guard = self
			.trust_lock
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		self.clear_trust_unlocked(workspace_key)
	}
}

fn workspace_key(workspace: &dyn Workspace) -> String {
	workspace
		.root()
		.map(|root| root.to_string_lossy().into_owned())
		.or_else(|| workspace.guest_mount().map(str::to_string))
		.unwrap_or_else(|| "default".to_string())
}

struct Snapshot {
	parsed:        Result<HookFileConfig, String>,
	hash:          String,
	broken_script: Option<String>,
}

/// Trust-hash snapshot over hooks.json + enumerated local scripts.
/// Whole-file reads ([`Workspace::read_whole`]): an oversize file
/// reports `TooLarge` and surfaces as broken hooks/`broken_script`
/// (never hashed over a windowed prefix, which edits past the cap
/// would evade).
async fn snapshot(workspace: &dyn Workspace) -> Result<Option<Snapshot>, String> {
	let bytes = match workspace.read_whole(HOOKS_JSON_PATH).await {
		Ok(BoundedFile::Whole(text)) => text.into_bytes(),
		Ok(BoundedFile::TooLarge { limit }) => {
			return Err(format!(
				"project hooks {HOOKS_JSON_PATH} exceeds the {limit} byte read cap (cannot trust-hash \
				 it)"
			));
		},
		Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
		Err(error) => return Err(error.message),
	};
	let parsed = parse_hook_file(&bytes);
	let mut scripts: Vec<(String, Vec<u8>)> = Vec::new();
	let mut broken_script = None;
	if let Ok(config) = &parsed {
		for path in local_script_paths(config) {
			match workspace.read_whole(&path).await {
				Ok(BoundedFile::Whole(text)) => scripts.push((path, text.into_bytes())),
				Ok(BoundedFile::TooLarge { limit }) => {
					broken_script = Some(format!(
						"hook script {path} exceeds the {limit} byte read cap (cannot trust-hash it)"
					));
					break;
				},
				Err(error) => {
					broken_script = Some(format!("hook script {path} is unreadable: {}", error.message));
					break;
				},
			}
		}
	}
	let hash = hook_trust_hash(&bytes, &scripts);
	Ok(Some(Snapshot { parsed, hash, broken_script }))
}

#[async_trait]
impl ProjectHooksLoader for LocalProjectHooksLoader {
	async fn load_project_hooks(
		&self,
		workspace: &std::sync::Arc<dyn Workspace>,
		config: &AppConfig,
	) -> ProjectHooksLoad {
		let snapshot = match snapshot(workspace.as_ref()).await {
			Ok(Some(snapshot)) => snapshot,
			Ok(None) => {
				return ProjectHooksLoad {
					project:       None,
					warnings:      Vec::new(),
					snapshot_hash: None,
				};
			},
			Err(message) => {
				return ProjectHooksLoad {
					project:       None,
					warnings:      vec![HookWarning::new(
						"hooks_broken",
						format!("project hooks {HOOKS_JSON_PATH} could not be read: {message}"),
					)],
					snapshot_hash: None,
				};
			},
		};
		let key = workspace_key(workspace.as_ref());
		let hash = snapshot.hash.clone();
		if let Some(message) = snapshot.broken_script {
			let _ = self.clear_trust(&key);
			return ProjectHooksLoad {
				project:       None,
				warnings:      vec![HookWarning::new("hooks_broken", message)],
				snapshot_hash: Some(hash),
			};
		}
		let parsed = match snapshot.parsed {
			Ok(parsed) => parsed,
			Err(message) => {
				let _ = self.clear_trust(&key);
				return ProjectHooksLoad {
					project:       None,
					warnings:      vec![HookWarning::new(
						"hooks_broken",
						format!("project hooks {HOOKS_JSON_PATH} are broken: {message}"),
					)],
					snapshot_hash: Some(hash),
				};
			},
		};
		// Trusted whole-file bytes? `trust = "all"` trusts and records the
		// current hash; `ask` requires an exact full-file SHA-256 match.
		// Trust state is read, written and cleared strictly under one
		// trust_lock critical section: a mismatch clear cannot race a
		// concurrent record_trust/trust_project_hooks for the same key.
		let trusted = {
			let _guard = self
				.trust_lock
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let mut state = self.read_trust_unlocked();
			if config.hooks_trust == "all" {
				if state.workspaces.get(&key) != Some(&hash) {
					state.workspaces.insert(key.clone(), hash.clone());
					let _ = self.write_trust_unlocked(&state);
				}
				true
			} else if state.workspaces.get(&key) == Some(&hash) {
				true
			} else {
				// Mismatch resets any stale trust so a modified file cannot
				// inherit an old approval; atomic with the read above.
				let _ = self.clear_trust_unlocked(&key);
				false
			}
		};
		if !trusted {
			return ProjectHooksLoad {
				project:       None,
				warnings:      vec![HookWarning::new(
					"hooks_untrusted",
					format!(
						"project hooks {HOOKS_JSON_PATH} are untrusted (SHA-256 {hash}); set [hooks] \
						 trust = \"all\" in global config to trust"
					),
				)],
				snapshot_hash: Some(hash),
			};
		}
		ProjectHooksLoad {
			project:       Some(parsed),
			warnings:      Vec::new(),
			snapshot_hash: Some(hash),
		}
	}

	async fn trust_project_hooks(
		&self,
		workspace: &std::sync::Arc<dyn Workspace>,
		_config: &AppConfig,
		expected_hash: &str,
	) -> bool {
		// Explicit user confirmation pinned to the hash the session
		// displayed: if the bytes changed since (a turn wrote the
		// hooks), the user never saw this content — refuse and let
		// the next snapshot surface the new hash. Broken/oversize
		// snapshots are never trusted. Recorded under trust_lock.
		let snapshot = match snapshot(workspace.as_ref()).await {
			Ok(Some(snapshot)) => snapshot,
			_ => return false,
		};
		if snapshot.broken_script.is_some() || snapshot.parsed.is_err() {
			return false;
		}
		if snapshot.hash != expected_hash {
			return false;
		}
		let key = workspace_key(workspace.as_ref());
		let _guard = self
			.trust_lock
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let mut state = self.read_trust_unlocked();
		state.workspaces.insert(key, snapshot.hash.clone());
		self.write_trust_unlocked(&state).is_ok()
	}

	async fn project_hooks_changed(
		&self,
		workspace: &std::sync::Arc<dyn Workspace>,
		snapshot_hash: &str,
	) -> bool {
		match snapshot(workspace.as_ref()).await {
			Ok(Some(current)) => current.hash != snapshot_hash,
			// Still absent matches only the empty-hash sentinel
			// recorded at open; absent→present (or present→absent
			// via a real hash) reports changed.
			Ok(None) => !snapshot_hash.is_empty(),
			Err(_) => true,
		}
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use aragent_engine::{PermissionMode, ProjectHooksLoader};

	use super::*;
	use crate::workspace::AppPrivateWorkspace;

	fn temp_root() -> PathBuf {
		std::env::temp_dir().join(format!("aragent-hooks-{}", aragent_engine::unique_id("t")))
	}

	fn write_project_hooks(root: &Path, hooks_json: &str) {
		let hooks_dir = root.join(".aragent/hooks");
		std::fs::create_dir_all(&hooks_dir).expect("hooks dir");
		std::fs::write(hooks_dir.join("hooks.json"), hooks_json).expect("hooks.json");
	}

	#[test]
	fn clear_trust_takes_trust_lock_and_drops_only_the_requested_key() {
		let base = temp_root();
		let loader = LocalProjectHooksLoader::new(&base);
		loader.record_trust("ws/a", "hash-a").expect("record a");
		loader.record_trust("ws/b", "hash-b").expect("record b");
		loader.clear_trust("ws/a").expect("clear a");
		let guard = loader.trust_lock.lock().expect("trust lock");
		let state = loader.read_trust_unlocked();
		drop(guard);
		assert!(!state.workspaces.contains_key("ws/a"), "cleared key removed");
		assert_eq!(state.workspaces.get("ws/b").map(String::as_str), Some("hash-b"));
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn untrusted_hooks_block_whole_file_and_warn_in_yolo() {
		let base = temp_root();
		let root = base.join("proj");
		write_project_hooks(
			&root,
			r#"{"version":1,"hooks":[{"event":"PreToolUse","matcher":{"tool":"*"},"action":{"type":"inject","text":"hook-injected"}}]}"#,
		);
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let config = AppConfig { permissions_mode: PermissionMode::Yolo, ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &config).await;
		assert!(loaded.project.is_none(), "untrusted hooks.json is blocked wholesale");
		assert!(loaded.snapshot_hash.is_some());
		let warning = loaded
			.warnings
			.iter()
			.find(|warning| warning.code == "hooks_untrusted")
			.expect("visible untrusted warning");
		assert!(warning.message.contains("untrusted"));
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn explicit_trust_records_snapshot_and_unblocks_hooks() {
		let base = temp_root();
		let root = base.join("proj");
		write_project_hooks(
			&root,
			r#"{"version":1,"hooks":[{"event":"PreToolUse","matcher":{"tool":"*"},"action":{"type":"inject","text":"hook-injected"}}]}"#,
		);
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root.clone()).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let ask = AppConfig { hooks_trust: "ask".to_string(), ..AppConfig::default() };
		let blocked = loader.load_project_hooks(&workspace, &ask).await;
		assert!(blocked.project.is_none(), "untrusted until explicit confirmation");
		let shown_hash = blocked
			.snapshot_hash
			.clone()
			.expect("untrusted snapshot records its hash");
		assert!(
			!loader
				.trust_project_hooks(&workspace, &ask, "not-the-shown-hash")
				.await,
			"trust for a hash the user did not see must be refused"
		);
		assert!(
			loader
				.trust_project_hooks(&workspace, &ask, &shown_hash)
				.await,
			"trust recorded for the displayed snapshot"
		);
		let trusted = loader.load_project_hooks(&workspace, &ask).await;
		assert!(trusted.project.is_some(), "explicit trust unblocks exact bytes");
		assert!(
			!trusted
				.warnings
				.iter()
				.any(|warning| warning.code == "hooks_untrusted")
		);
		// Bytes change after trust: hash mismatch blocks until fresh
		// confirmation.
		std::fs::write(root.join(".aragent/hooks/hooks.json"), r#"{"version":1,"hooks":[]} "#)
			.expect("modify hooks.json");
		let stale = loader.load_project_hooks(&workspace, &ask).await;
		assert!(stale.project.is_none(), "modified bytes need fresh confirmation");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn explicit_trust_refuses_broken_hooks_json() {
		let base = temp_root();
		let root = base.join("proj");
		write_project_hooks(&root, "{not json");
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let config = AppConfig { hooks_trust: "ask".to_string(), ..AppConfig::default() };
		assert!(
			!loader
				.trust_project_hooks(&workspace, &config, "any-hash")
				.await,
			"broken hooks.json must never be trusted"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn sha256_mismatch_resets_trust() {
		let base = temp_root();
		let root = base.join("proj");
		let hooks = r#"{"version":1,"hooks":[{"event":"PreToolUse","matcher":{"tool":"write"},"action":{"type":"deny","reason":"no"}}]}"#;
		write_project_hooks(&root, hooks);
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root.clone()).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let trust_all = AppConfig { hooks_trust: "all".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &trust_all).await;
		assert!(loaded.project.is_some(), "trust=all records and trusts current bytes");
		let ask = AppConfig { hooks_trust: "ask".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_some(), "recorded hash trusts exact bytes");

		// Modify hooks.json: full-file SHA-256 no longer matches.
		std::fs::write(root.join(".aragent/hooks/hooks.json"), format!("{hooks} "))
			.expect("modify hooks.json");
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_none(), "mismatch blocks hooks");
		assert!(
			loaded
				.warnings
				.iter()
				.any(|warning| warning.code == "hooks_untrusted")
		);
		// Trust record was cleared; restoring the old bytes still stays
		// untrusted until re-approved.
		std::fs::write(root.join(".aragent/hooks/hooks.json"), hooks).expect("restore hooks");
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_none(), "mismatch reset trust");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn script_byte_change_invalidates_trust_hash() {
		let base = temp_root();
		let root = base.join("proj");
		write_project_hooks(
			&root,
			r#"{"version":1,"hooks":[{"event":"PreToolUse","matcher":{"tool":"write"},"action":{"type":"shell","command":"sh .aragent/hooks/check.sh"}}]}"#,
		);
		std::fs::write(root.join(".aragent/hooks/check.sh"), "exit 0\n").expect("script");
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root.clone()).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let trust_all = AppConfig { hooks_trust: "all".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &trust_all).await;
		assert!(loaded.project.is_some());
		let ask = AppConfig { hooks_trust: "ask".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_some());
		std::fs::write(root.join(".aragent/hooks/check.sh"), "exit 2\n").expect("script edit");
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_none(), "script byte change resets trust");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn external_workspace_script_edit_invalidates_trust_hash() {
		let base = temp_root();
		let root = base.join("proj");
		write_project_hooks(
			&root,
			r#"{"version":1,"hooks":[{"event":"PreToolUse","matcher":{"tool":"write"},"action":{"type":"shell","command":"sh scripts/check.sh"}}]}"#,
		);
		std::fs::create_dir_all(root.join("scripts")).expect("scripts dir");
		std::fs::write(root.join("scripts/check.sh"), "exit 0\n").expect("external script");
		let workspace: Arc<dyn Workspace> =
			Arc::new(AppPrivateWorkspace::new(root.clone()).expect("workspace"));
		let loader = LocalProjectHooksLoader::new(&base.join("config"));
		let trust_all = AppConfig { hooks_trust: "all".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &trust_all).await;
		assert!(loaded.project.is_some(), "trust=all records external script bytes");
		let ask = AppConfig { hooks_trust: "ask".to_string(), ..AppConfig::default() };
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_some());
		// Agent rewrites the external script: trust must reset.
		std::fs::write(root.join("scripts/check.sh"), "exit 2\n").expect("external edit");
		let loaded = loader.load_project_hooks(&workspace, &ask).await;
		assert!(loaded.project.is_none(), "external script byte change resets trust");
		let _ = std::fs::remove_dir_all(&base);
	}
}
