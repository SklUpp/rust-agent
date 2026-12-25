//! Per-language scripts, argv, and init snippets (Python only).
//!
//! Trimmed from `crates/pi-agent/src/eval/languages.rs`: one variant, no
//! discovery/probing (the host pins `resolved_python3`), and the staged
//! runner path is keyed by a deterministic FNV-1a content hash instead of
//! `xxh64` (no extra dependency); an existing file with different content
//! is rewritten, so a hash collision can never serve a stale runner.

use std::{
	collections::HashMap,
	io,
	path::{Path, PathBuf},
	time::Duration,
};

use super::types::EvalLanguage;

pub(crate) const PY_RUNNER: &str = include_str!("runners/runner.py");
pub(crate) const PY_PRELUDE_CORE: &str = include_str!("runners/prelude_core.py");
pub(crate) const PY_PRELUDE_BRIDGE: &str = include_str!("runners/prelude_bridge.py");

/// Child env var whose presence gates the bridge prelude at kernel
/// startup (runtime decision, evaluated per spawn from the merged
/// child env; see `kernel.rs`). The host propagates it through
/// `KernelSpawn::extra_env` (see `port.rs`); the runner's per-cell
/// env allowlist (`_MANAGED_ENV_KEYS` in `runner.py`) already admits
/// it, so no runner change is needed.
pub(crate) const BRIDGE_URL_ENV: &str = "PI_TOOL_BRIDGE_URL";

/// Whether the bridge prelude should load for a child env: the bridge
/// URL is present and non-blank. Blank values count as absent (a host
/// that exports an empty URL has no endpoint to call).
pub(crate) fn bridge_prelude_enabled(env: &HashMap<String, String>) -> bool {
	env.get(BRIDGE_URL_ENV)
		.is_some_and(|value| !value.trim().is_empty())
}

pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
pub(crate) const INTERRUPT_ESCALATION: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScriptAssets {
	pub runner: &'static str,
	/// Always executed at startup (display/local helpers + bridge
	/// unavailable-fallbacks, so no helper name is ever missing).
	pub prelude_core: &'static str,
	/// Executed at startup only when [`bridge_prelude_enabled`] holds
	/// for the merged child env; rebinds the core fallbacks in place.
	pub prelude_bridge: &'static str,
	pub extension: &'static str,
}

pub(crate) fn assets(_language: EvalLanguage, _program: &Path) -> ScriptAssets {
	ScriptAssets {
		runner: PY_RUNNER,
		prelude_core: PY_PRELUDE_CORE,
		prelude_bridge: PY_PRELUDE_BRIDGE,
		extension: "py",
	}
}

pub(crate) fn startup_timeout(_language: EvalLanguage) -> Duration {
	STARTUP_TIMEOUT
}

/// Host fallback staging root. The Android app process never sets
/// `TMPDIR`, so callers on-device must pass an explicit app-private
/// root (the port passes its workspace `.aragent-tmp`); this stays
/// for host-side tests/workers that set TMPDIR themselves.
fn temp_root() -> PathBuf {
	std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from)
}

/// Deterministic FNV-1a hash of the runner content (staging key only).
fn runner_hash(content: &str) -> u64 {
	let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
	for byte in content.bytes() {
		hash ^= u64::from(byte);
		hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
	}
	hash
}

/// Stage the runner script under `staging_root`, keyed by content
/// hash. `None` falls back to the host temp root.
/// Synchronous filesystem staging: async-runtime callers must run this
/// via `tokio::task::spawn_blocking` (see `Kernel::start_with_timeout`).
pub(crate) fn stage_runner(
	_language: EvalLanguage,
	_program: &Path,
	staging_root: Option<&Path>,
) -> io::Result<PathBuf> {
	let assets = assets(EvalLanguage::Py, _program);
	let hash = runner_hash(assets.runner);
	let root = staging_root.map(Path::to_path_buf).unwrap_or_else(temp_root);
	let dir = root.join("omp-py-runner");
	std::fs::create_dir_all(&dir)?;
	let path = dir.join(format!("runner-{hash:016x}.{}", assets.extension));
	let stale = match std::fs::read_to_string(&path) {
		Ok(existing) => existing != assets.runner,
		Err(_) => true,
	};
	if stale {
		// Write to a unique sibling temp, then rename: parallel
		// per-call kernels must never read a partially written runner.
		let tmp = dir.join(format!(
			".runner-{hash:016x}.{}-{}",
			assets.extension,
			aragent_engine::unique_id("stage")
		));
		let staged = std::fs::write(&tmp, assets.runner)
			.and_then(|()| std::fs::rename(&tmp, &path));
		if staged.is_err() {
			let _ = std::fs::remove_file(&tmp);
		}
		staged?;
	}
	Ok(path)
}

/// Spawn argv for the Python kernel: `python3 -u <staged runner>`.
pub(crate) fn argv(_language: EvalLanguage, program: &Path, script: &Path) -> Vec<String> {
	vec![program.display().to_string(), "-u".to_string(), script.display().to_string()]
}

/// Runtime init cell executed once after spawn.
pub(crate) fn init_script(_language: EvalLanguage, cwd: &Path) -> String {
	let literal =
		serde_json::to_string(&cwd.display().to_string()).unwrap_or_else(|_| "\".\"".to_string());
	format!(
		"import os, sys\n__omp_cwd = {literal}\nos.chdir(__omp_cwd)\n\
		 if __omp_cwd not in sys.path:\n    sys.path.insert(0, __omp_cwd)"
	)
}

pub(crate) fn exit_payload(_language: EvalLanguage) -> &'static str {
	"{\"type\":\"exit\"}"
}

#[cfg(test)]
mod tests {
	use super::*;

	fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
		pairs
			.iter()
			.map(|(key, value)| ((*key).to_string(), (*value).to_string()))
			.collect()
	}

	#[test]
	fn bridge_prelude_gates_on_non_blank_url() {
		assert!(!bridge_prelude_enabled(&env(&[])));
		assert!(!bridge_prelude_enabled(&env(&[(BRIDGE_URL_ENV, "")])));
		assert!(!bridge_prelude_enabled(&env(&[(BRIDGE_URL_ENV, "  ")])));
		assert!(bridge_prelude_enabled(&env(&[(BRIDGE_URL_ENV, "http://127.0.0.1:9/bridge")])));
	}

	#[test]
	fn core_and_bridge_define_their_contracted_helpers() {
		let assets = assets(EvalLanguage::Py, Path::new("python3"));
		// Dependency-based split contract: endpoint-free local helpers
		// live in core so cold cells keep them without the bridge env
		// var; bridge-dependent names live in the bridge prelude.
		for name in [
			"def display",
			"def env",
			"def read",
			"def write",
			"def output",
			"def parallel",
			"def pipeline",
			"def log",
			"def phase",
		] {
			assert!(assets.prelude_core.contains(name), "core prelude missing `{name}`");
		}
		for name in [
			"def _bridge_call",
			"def _concurrency_limit",
			"class _Budget",
			"def completion",
			"def agent",
			"tool = _ToolProxy()",
			"budget = _Budget()",
		] {
			assert!(assets.prelude_bridge.contains(name), "bridge prelude missing `{name}`");
			// Core carries unavailable-fallbacks under the same names so
			// cold cells get the stub errors, never NameError. (Which
			// definitions actually *load* is covered behaviorally by the
			// kernel bridge-gating tests.)
			assert!(assets.prelude_core.contains(name), "core fallback missing `{name}`");
		}
	}
}
