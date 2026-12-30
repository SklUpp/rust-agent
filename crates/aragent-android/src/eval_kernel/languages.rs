//! Per-language scripts, argv, and init snippets (Python only).
//!
//! Trimmed from `crates/pi-agent/src/eval/languages.rs`: one variant, no
//! discovery/probing (the host pins `resolved_python3`), and the staged
//! runner path is keyed by a deterministic FNV-1a content hash instead of
//! `xxh64` (no extra dependency); an existing file with different content
//! is rewritten, so a hash collision can never serve a stale runner.

use std::{
	io,
	path::{Path, PathBuf},
	time::{Duration, SystemTime},
};

use super::types::EvalLanguage;

pub(crate) const PY_RUNNER: &str = include_str!("runners/runner.py");
pub(crate) const PY_PRELUDE_CORE: &str = include_str!("runners/prelude_core.py");

pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
pub(crate) const INTERRUPT_ESCALATION: Duration = Duration::from_secs(5);

/// Best-effort age bound for sweeping leftover files under `.aragent-tmp`.
const STALE_TMP_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScriptAssets {
	pub runner:       &'static str,
	/// Always executed at startup (display/local helpers).
	pub prelude_core: &'static str,
	pub extension:    &'static str,
}

pub(crate) fn assets(_language: EvalLanguage, _program: &Path) -> ScriptAssets {
	ScriptAssets { runner: PY_RUNNER, prelude_core: PY_PRELUDE_CORE, extension: "py" }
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
	let root = staging_root
		.map(Path::to_path_buf)
		.unwrap_or_else(temp_root);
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
		let staged = std::fs::write(&tmp, assets.runner).and_then(|()| std::fs::rename(&tmp, &path));
		if staged.is_err() {
			let _ = std::fs::remove_file(&tmp);
		}
		staged?;
	}
	delete_stale_runners(&dir, &path, assets.extension);
	sweep_stale_tmp_files(&root, &path);
	Ok(path)
}

/// Remove staged runner files for other content hashes once the current
/// runner is in place; concurrent kernels staged the same version share the
/// current file, and older hashes are dead weight.
fn delete_stale_runners(dir: &Path, current: &Path, extension: &str) {
	let Some(current_name) = current.file_name() else {
		return;
	};
	let Ok(entries) = std::fs::read_dir(dir) else {
		return;
	};
	let suffix = format!(".{extension}");
	for entry in entries.flatten() {
		if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
			continue;
		}
		let name = entry.file_name();
		if name == current_name {
			continue;
		}
		let Some(name) = name.to_str() else {
			continue;
		};
		if name.starts_with("runner-") && name.ends_with(&suffix) {
			let _ = std::fs::remove_file(entry.path());
		}
	}
}

/// Best-effort recursive sweep of regular files older than 24 h under the
/// staging root (`.aragent-tmp`), never following symlinks and never
/// touching the freshly staged runner.
fn sweep_stale_tmp_files(root: &Path, keep: &Path) {
	// The staging root itself must be a real directory: a symlinked
	// root (planted by a cloned workspace) would make the sweep delete
	// files outside the workspace.
	if !std::fs::symlink_metadata(root)
		.is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
	{
		return;
	}
	const MAX_DEPTH: usize = 8;
	fn descend(dir: &Path, keep: &Path, now: SystemTime, depth: usize) {
		let Ok(entries) = std::fs::read_dir(dir) else {
			return;
		};
		for entry in entries.flatten() {
			let Ok(kind) = entry.file_type() else {
				continue;
			};
			if kind.is_symlink() {
				continue;
			}
			let path = entry.path();
			if kind.is_dir() {
				if depth < MAX_DEPTH {
					descend(&path, keep, now, depth + 1);
				}
				continue;
			}
			if !kind.is_file() || path == keep {
				continue;
			}
			let Some(modified) = entry.metadata().ok().and_then(|meta| meta.modified().ok()) else {
				continue;
			};
			let Some(age) = now.duration_since(modified).ok() else {
				continue;
			};
			if age >= STALE_TMP_MAX_AGE {
				let _ = std::fs::remove_file(&path);
			}
		}
	}
	descend(root, keep, SystemTime::now(), 0);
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
		"import os, sys\n__omp_cwd = {literal}\nos.chdir(__omp_cwd)\nif __omp_cwd not in \
		 sys.path:\n    sys.path.insert(0, __omp_cwd)"
	)
}

pub(crate) fn exit_payload(_language: EvalLanguage) -> &'static str {
	"{\"type\":\"exit\"}"
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn stage_runner_sweeps_stale_runners_and_old_tmp_files() {
		let root =
			std::env::temp_dir().join(format!("aragent-langs-{}", aragent_engine::unique_id("t")));
		let runner_dir = root.join("omp-py-runner");
		let nested = root.join("nested");
		std::fs::create_dir_all(&runner_dir).expect("runner dir");
		std::fs::create_dir_all(&nested).expect("nested dir");
		let stale_runner = runner_dir.join("runner-0000000000000000.py");
		let old_nested = nested.join("old.tmp");
		let fresh = root.join("fresh.tmp");
		std::fs::write(&stale_runner, "stale").expect("stale runner");
		std::fs::write(&old_nested, "old").expect("old nested");
		std::fs::write(&fresh, "fresh").expect("fresh");
		let aged = SystemTime::now() - Duration::from_secs(25 * 60 * 60);
		for path in [&old_nested, &stale_runner] {
			let file = std::fs::OpenOptions::new()
				.write(true)
				.open(path)
				.expect("open age");
			file.set_modified(aged).expect("age file");
		}
		let current =
			stage_runner(EvalLanguage::Py, Path::new("python3"), Some(&root)).expect("stage");
		assert!(current.is_file(), "current runner staged");
		assert!(!stale_runner.exists(), "stale hash runner removed after staging");
		assert!(!old_nested.exists(), ">24h nested tmp file swept");
		assert!(fresh.exists(), "fresh tmp file kept");
		let _ = std::fs::remove_dir_all(&root);
	}

	#[test]
	fn core_prelude_defines_endpoint_free_helpers_only() {
		let assets = assets(EvalLanguage::Py, Path::new("python3"));
		for name in [
			"def display",
			"def env",
			"def read",
			"def write",
			"def parallel",
			"def pipeline",
			"def log",
			"def phase",
		] {
			assert!(assets.prelude_core.contains(name), "core prelude missing `{name}`");
		}
		// Removed dead surfaces must stay gone (Q4): no output reader,
		// no bridge stubs, no env-injected scheme roots.
		for name in ["def output", "def _apply_query", "def _bridge_call", "PI_EVAL_LOCAL_ROOTS"] {
			assert!(!assets.prelude_core.contains(name), "core prelude still defines `{name}`");
		}
	}
}
