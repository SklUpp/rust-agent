//! Environment filtering for kernel cells.
//!
//! Trimmed from `crates/pi-agent/src/eval/env.rs` to the Python allowlist.
//! Interpreter discovery/enumeration is intentionally absent: the Android
//! host reuses the stage-1 `resolved_python3` from `shell.rs` instead of
//! probing. The kernel process env is built by [`kernel_env`], mirroring
//! the `PiShellAdapter` session env (workspace `HOME`/`TMPDIR`, forwarded
//! bundled-Python vars, host `PATH`) after the secret filter.

use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::LazyLock,
};

use regex::Regex;

/// Names that never leak into eval cells, independent of allow prefixes.
pub const SECRET_PATTERN: &str =
	r"(?i)API[_-]?KEY|APIKEY|SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIAL|ACCESS[_-]?KEY|PRIVATE[_-]?KEY";

/// Provider/session credentials explicitly denylisted by every backend.
const SHARED_DENY: &[&str] = &[
	"OPENAI_API_KEY",
	"ANTHROPIC_API_KEY",
	"GOOGLE_API_KEY",
	"GEMINI_API_KEY",
	"OPENROUTER_API_KEY",
	"PERPLEXITY_API_KEY",
	"PERPLEXITY_COOKIES",
	"EXA_API_KEY",
	"AZURE_OPENAI_API_KEY",
	"MISTRAL_API_KEY",
	"PI_API_KEY",
	"PI_TOKEN",
	"PI_PASSWORD",
	"PI_SESSION",
	"PI_TOOL_BRIDGE_TOKEN",
];

const COMMON_ALLOW: &[&str] = &[
	"PATH",
	"HOME",
	"USER",
	"USERNAME",
	"LOGNAME",
	"SHELL",
	"LANG",
	"LC_ALL",
	"LC_CTYPE",
	"LC_MESSAGES",
	"TERM",
	"TERM_PROGRAM",
	"TERM_PROGRAM_VERSION",
	"TMPDIR",
	"TEMP",
	"TMP",
	"XDG_CACHE_HOME",
	"XDG_CONFIG_HOME",
	"XDG_DATA_HOME",
	"XDG_RUNTIME_DIR",
	"SSH_CONNECTION",
	"SSH_CLIENT",
	"SSH_TTY",
	"LD_LIBRARY_PATH",
	"DYLD_LIBRARY_PATH",
	"TZ",
	"SYSTEMROOT",
	"WINDIR",
	"COMSPEC",
	"PATHEXT",
];

const PY_ALLOW: &[&str] =
	&["CONDA_PREFIX", "CONDA_DEFAULT_ENV", "VIRTUAL_ENV", "PYTHONHOME", "PYTHONPATH"];

static SECRET_REGEX: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(SECRET_PATTERN).expect("secret pattern is valid"));

fn secret_regex() -> &'static Regex {
	&SECRET_REGEX
}

/// Prefixes admitted after the secret check (Python backend).
const PY_PREFIXES: &[&str] = &["LC_", "XDG_", "PI_"];

/// Filter an ambient environment for a Python cell.
///
/// Denylist wins, allowlist preserves the original key spelling, then
/// `SECRET_PATTERN` rejects secret-shaped names even under an allow
/// prefix, and finally allow prefixes admit version-manager layout variables.
pub fn filter_env(env: &HashMap<String, String>) -> HashMap<String, String> {
	let allow: HashSet<&str> = COMMON_ALLOW.iter().chain(PY_ALLOW).copied().collect();
	let deny: HashSet<&str> = SHARED_DENY.iter().copied().collect();
	let regex = secret_regex();

	let mut filtered = HashMap::new();
	for (key, value) in env {
		if deny.contains(key.as_str()) {
			continue;
		}
		if key == "PATH" || allow.contains(key.as_str()) {
			filtered.insert(key.clone(), value.clone());
			continue;
		}
		if regex.is_match(key) {
			continue;
		}
		if PY_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
			filtered.insert(key.clone(), value.clone());
		}
	}
	filtered
}

/// Kernel process environment for one workspace: the filtered host env
/// with `HOME`/`TMPDIR` pinned inside the workspace, mirroring
/// `PiShellAdapter::new`'s session env. Host-provided bundled-Python vars
/// (`PYTHONHOME`/`PYTHONPATH`/`LD_LIBRARY_PATH`) and `PATH` survive the
/// filter; API keys and other host secrets never cross.
pub fn kernel_env(workspace: &Path, tmp_dir: &Path) -> HashMap<String, String> {
	let host_env: HashMap<String, String> = std::env::vars_os()
		.map(|(key, value)| {
			(key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())
		})
		.collect();
	let mut env = filter_env(&host_env);
	env.insert("HOME".to_string(), workspace.to_string_lossy().into_owned());
	env.insert("TMPDIR".to_string(), tmp_dir.to_string_lossy().into_owned());
	env
}

/// Candidate runtime for the Python kernel: resolved program plus the
/// filtered env it spawns with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterpreterRuntime {
	pub program: PathBuf,
	pub env:     HashMap<String, String>,
	/// Label used in prerequisite errors.
	pub label:   String,
}

impl InterpreterRuntime {
	pub fn new(program: PathBuf, env: HashMap<String, String>) -> Self {
		let label = program.display().to_string();
		Self { program, env, label }
	}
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
	fn secrets_never_cross_even_under_pi_prefix() {
		let filtered = filter_env(&env(&[
			("PATH", "/bin"),
			("PI_API_KEY", "secret"),
			("PI_TOOL_BRIDGE_TOKEN", "secret"),
			("PI_DEBUG", "1"),
			("OPENAI_API_KEY", "secret"),
			("CUSTOM_TOKEN", "secret"),
			("VIRTUAL_ENV", "/venv"),
		]));
		assert_eq!(filtered.get("PATH").map(String::as_str), Some("/bin"));
		assert_eq!(filtered.get("PI_DEBUG").map(String::as_str), Some("1"));
		assert_eq!(filtered.get("VIRTUAL_ENV").map(String::as_str), Some("/venv"));
		assert!(!filtered.contains_key("PI_API_KEY"));
		assert!(!filtered.contains_key("PI_TOOL_BRIDGE_TOKEN"));
		assert!(!filtered.contains_key("OPENAI_API_KEY"));
		assert!(!filtered.contains_key("CUSTOM_TOKEN"));
	}

	#[test]
	fn ssh_agent_credentials_never_cross_into_eval_cells() {
		let filtered = filter_env(&env(&[
			("PATH", "/bin"),
			("SSH_AUTH_SOCK", "/tmp/ssh-agent.sock"),
			("SSH_AGENT_PID", "4242"),
		]));
		assert_eq!(filtered.get("PATH").map(String::as_str), Some("/bin"));
		assert!(!filtered.contains_key("SSH_AUTH_SOCK"));
		assert!(!filtered.contains_key("SSH_AGENT_PID"));
	}

	#[test]
	fn python_receives_home_paths_and_loader_overrides() {
		let py = filter_env(&env(&[
			("PATH", "/bin"),
			("PYTHONHOME", "/android/python"),
			("PYTHONPATH", "/src:/lib/python3.13"),
			("LD_LIBRARY_PATH", "/android/lib"),
			("LD_PRELOAD", "/lib/incompatible.so"),
		]));
		assert_eq!(py.get("PYTHONHOME").map(String::as_str), Some("/android/python"));
		assert_eq!(py.get("PYTHONPATH").map(String::as_str), Some("/src:/lib/python3.13"));
		assert_eq!(py.get("LD_LIBRARY_PATH").map(String::as_str), Some("/android/lib"));
		// The loader hook stays out of Python cells (JS-only upstream).
		assert!(!py.contains_key("LD_PRELOAD"));
	}

	#[test]
	fn kernel_env_pins_home_and_tmpdir_inside_workspace() {
		let env = kernel_env(Path::new("/ws"), Path::new("/ws/.aragent-tmp"));
		assert_eq!(env.get("HOME").map(String::as_str), Some("/ws"));
		assert_eq!(env.get("TMPDIR").map(String::as_str), Some("/ws/.aragent-tmp"));
		assert!(!env.contains_key("OPENAI_API_KEY"));
	}
}
