//! Child-process environment policy.
//!
//! Agents, hooks, and VCS subprocesses inherit an explicit platform allowlist
//! instead of the ambient environment, so provider credentials and host
//! sockets cannot leak into arbitrary child scripts.

use std::{collections::HashMap, ffi::OsStr};

/// Environment variables an agent context inherits from the host.
///
/// This is an allowlist, not a blocklist: provider credentials and every other
/// ambient variable stay out unless a caller sets them explicitly (for example
/// a per-call tool override). `PREFIX` and the `TMP*` names cover Termux;
/// `LC_*` is matched by prefix below, with the two common names also listed so
/// the table reads as the complete set of inherited keys.
///
/// Loader and runtime startup keys (`LD_PRELOAD`, `LD_LIBRARY_PATH`,
/// `NODE_OPTIONS`) are executable configuration, not a safe sandbox: they are
/// inherited because Termux toolchains need them to start, and a caller that
/// trusts a different environment can still set an explicit profile.
///
/// `SSH_AUTH_SOCK` is deliberately absent: it is a credential capability, not
/// platform or toolchain state.
pub const AGENT_ENV_ALLOWLIST: &[&str] = &[
	// Platform and terminal basics.
	"PATH", "HOME", "PREFIX", "TMPDIR", "TMP", "TEMP", "LANG", "TERM", "SHELL", "TZ", "USER",
	"LOGNAME",
	// Character locale (the `LC_` prefix covers every other locale variable).
	"LC_ALL", "LC_CTYPE",
	// Language/toolchain roots and package-manager state.
	"VIRTUAL_ENV", "CONDA_PREFIX", "CONDA_DEFAULT_ENV", "PYTHONPATH", "JAVA_HOME", "CARGO_HOME",
	"RUSTUP_HOME", "GOPATH", "GEM_HOME", "GEM_PATH", "BUNDLE_PATH", "BUN_INSTALL",
	// Named XDG directories only; no XDG_* prefix matching.
	"XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR",
	// Explicit agent/tool configuration.
	"PI_MAX_AST_FILES",
	// Executable startup configuration (see the safety note above).
	"LD_PRELOAD", "LD_LIBRARY_PATH", "NODE_OPTIONS",
];

/// Whether a host environment variable is safe for an agent subprocess.
#[must_use]
pub fn is_inherited_env(name: &str) -> bool {
	name.starts_with("LC_") || AGENT_ENV_ALLOWLIST.contains(&name)
}

/// UTF-8 view of the process environment. Non-UTF-8 names/values are dropped
/// instead of panicking like [`std::env::vars`], so Termux/exotic locale
/// environments cannot abort a spawn.
#[must_use]
pub fn utf8_env_vars() -> Vec<(String, String)> {
	std::env::vars_os()
		.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
		.collect()
}

/// Filter host variables down to the platform allowlist.
///
/// Pure over its iterator so callers and tests never mutate the process-global
/// environment. Non-UTF-8 names or values are dropped: tools receive a
/// `HashMap<String, String>` and an unrepresentable variable is not silently
/// reinterpreted.
pub fn platform_env<I, K, V>(vars: I) -> HashMap<String, String>
where
	I: IntoIterator<Item = (K, V)>,
	K: AsRef<OsStr>,
	V: AsRef<OsStr>,
{
	vars
		.into_iter()
		.filter_map(|(name, value)| {
			let name = name.as_ref().to_str()?;
			if !is_inherited_env(name) {
				return None;
			}
			Some((name.to_string(), value.as_ref().to_str()?.to_string()))
		})
		.collect()
}

/// Environment handed to a spawned child.
#[derive(Debug, Clone)]
pub enum EnvProfile {
	/// Only [`AGENT_ENV_ALLOWLIST`] plus `LC_*` keys survive from the host.
	StrictAllowlist,
	/// Exactly these pairs; the ambient environment is cleared.
	Explicit(Vec<(String, String)>),
}

impl EnvProfile {
	/// Clear the ambient environment, then apply this profile to a std child.
	pub fn apply_std(&self, cmd: &mut std::process::Command) {
		cmd.env_clear();
		match self {
			Self::StrictAllowlist => {
				cmd.envs(platform_env(utf8_env_vars()));
			},
			Self::Explicit(pairs) => {
				cmd.envs(pairs.iter().map(|(name, value)| (name, value)));
			},
		}
	}

	/// Tokio counterpart of [`Self::apply_std`].
	pub fn apply_tokio(&self, cmd: &mut tokio::process::Command) {
		cmd.env_clear();
		match self {
			Self::StrictAllowlist => {
				cmd.envs(platform_env(utf8_env_vars()));
			},
			Self::Explicit(pairs) => {
				cmd.envs(pairs.iter().map(|(name, value)| (name, value)));
			},
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn allowlist_shape_is_stable() {
		assert_eq!(AGENT_ENV_ALLOWLIST.len(), 35);
		assert!(!AGENT_ENV_ALLOWLIST.contains(&"SSH_AUTH_SOCK"));
		assert!(is_inherited_env("LC_MESSAGES"));
		assert!(is_inherited_env("PATH"));
		assert!(!is_inherited_env("OPENAI_API_KEY"));
		assert!(!is_inherited_env("XDG_UNRELATED"));
	}

	#[test]
	fn platform_env_drops_credentials_and_keeps_locale() {
		let env = platform_env([
			("PATH", "/usr/bin"),
			("LC_ALL", "C"),
			("OPENAI_API_KEY", "sk-secret"),
			("SSH_AUTH_SOCK", "/tmp/agent.sock"),
		]);
		assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
		assert_eq!(env.get("LC_ALL").map(String::as_str), Some("C"));
		assert!(!env.contains_key("OPENAI_API_KEY"));
		assert!(!env.contains_key("SSH_AUTH_SOCK"));
	}
}
