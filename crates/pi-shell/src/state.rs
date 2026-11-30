//! Read-only snapshot of a persistent [`Shell`] session.
//!
//! The host needs the effective working directory and exported environment
//! when it starts an asynchronous process that should continue the same
//! logical shell state. Reading the host process environment (`std::env`) is
//! not equivalent: it misses `cd` and `export` performed inside the session.
//! A short-locked cache mirrors the session state so callers can snapshot it
//! while a command owns the session mutex.

use std::collections::HashMap;

use brush_core::variables::ShellValue;

use crate::shell::{Shell, ShellSessionCore};

/// Effective state of a materialized persistent shell session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellStateSnapshot {
	/// The session's current working directory.
	pub cwd: String,
	/// Variables exported to child processes. Non-string shell values
	/// (arrays, dynamic values) have no single child-process string form and
	/// are omitted.
	pub env: HashMap<String, String>,
}

impl ShellStateSnapshot {
	/// Capture the current cwd and exported environment from a live core.
	pub(crate) fn capture(core: &ShellSessionCore) -> Self {
		let cwd = core.shell.working_dir().to_string_lossy().into_owned();
		let env: HashMap<String, String> = core
			.shell
			.env()
			.iter_exported()
			.filter_map(|(name, variable)| match variable.value() {
				ShellValue::String(value) => Some((name.clone(), value.clone())),
				_ => None,
			})
			.collect();
		Self { cwd, env }
	}
}

pub(crate) type StateCache = std::sync::Mutex<Option<ShellStateSnapshot>>;

/// Read the cached snapshot under a short lock; never held across an await.
pub(crate) fn cached_snapshot(cache: &StateCache) -> Option<ShellStateSnapshot> {
	cache.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
}

/// Replace the cached snapshot under a short lock.
pub(crate) fn store_snapshot(cache: &StateCache, value: Option<ShellStateSnapshot>) {
	*cache.lock().unwrap_or_else(|poison| poison.into_inner()) = value;
}

impl Shell {
	/// Snapshot the session's working directory and exported environment.
	///
	/// Returns the cached state (updated before and after each persistent run)
	/// so a caller does not queue behind a running command. Falls back to the
	/// live core only when no cache has been established yet.
	pub async fn snapshot_state(&self) -> Option<ShellStateSnapshot> {
		if let Some(cached) = cached_snapshot(&self.state_cache) {
			return Some(cached);
		}
		let guard = self.session.lock().await;
		guard.as_ref().map(ShellStateSnapshot::capture)
	}

	/// Non-blocking variant of [`Shell::snapshot_state`].
	///
	/// Reads the same short-locked cache first, so it succeeds for parallel
	/// bash children even while a foreground command holds the session mutex.
	pub fn try_snapshot_state(&self) -> Option<ShellStateSnapshot> {
		if let Some(cached) = cached_snapshot(&self.state_cache) {
			return Some(cached);
		}
		let guard = self.session.try_lock().ok()?;
		guard.as_ref().map(ShellStateSnapshot::capture)
	}
}
