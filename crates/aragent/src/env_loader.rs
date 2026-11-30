//! OMP-style `.env` loader.
//!
//! Loads `KEY=VALUE` pairs from `agent_dir/.env` then `cwd/.env` without
//! overwriting already-set process environment variables. Returns loaded key
//! names only — never values — so callers can log without leaking secrets.

use std::env;
use std::fs;
use std::path::Path;

/// Strict shell-identifier shape matching OMP `isValidEnvName`.
fn is_valid_env_name(name: &str) -> bool {
	let mut chars = name.chars();
	match chars.next() {
		Some(c) if c.is_ascii_alphabetic() || c == '_' => {},
		_ => return false,
	}
	chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_safe_env_value(value: &str) -> bool {
	!value.contains('\0')
}

/// Unescape common sequences inside double-quoted dotenv values.
fn unescape_double_quoted(raw: &str) -> String {
	let mut out = String::with_capacity(raw.len());
	let mut chars = raw.chars();
	while let Some(c) = chars.next() {
		if c == '\\' {
			match chars.next() {
				Some('n') => out.push('\n'),
				Some('r') => out.push('\r'),
				Some('t') => out.push('\t'),
				Some(other) => {
					out.push('\\');
					out.push(other);
				},
				None => out.push('\\'),
			}
		} else {
			out.push(c);
		}
	}
	out
}

/// Parse one dotenv line with Bun/OMP-compatible semantics: optional `export`
/// prefix, `#` comments, and single/double/backtick quoting.
fn parse_env_line(line: &str) -> Option<(String, String)> {
	let trimmed = line.trim();
	if trimmed.is_empty() || trimmed.starts_with('#') {
		return None;
	}
	let eq = trimmed.find('=')?;
	let mut key = trimmed[..eq].trim();
	if let Some(rest) = key.strip_prefix("export")
		&& rest.starts_with([' ', '\t'])
	{
		key = rest.trim();
	}
	if !is_valid_env_name(key) {
		return None;
	}
	let raw = trimmed[eq + 1..].trim_start_matches([' ', '\t']);
	let value = match raw.chars().next() {
		Some(quote @ ('"' | '\'' | '`')) => {
			let bytes = raw.as_bytes();
			let mut close = None;
			let mut i = 1;
			while i < bytes.len() {
				if bytes[i] == quote as u8 {
					let escaped = i > 0 && bytes[i - 1] == b'\\';
					if !escaped {
						close = Some(i);
						break;
					}
				}
				i += 1;
			}
			let inner = match close {
				Some(end) => &raw[1..end],
				None => &raw[1..],
			};
			if quote == '"' {
				unescape_double_quoted(inner)
			} else {
				inner.to_string()
			}
		},
		_ => {
			// Inline `#` comments require whitespace before `#` (OMP/Bun).
			let end = raw
				.find(" #")
				.or_else(|| raw.find("\t#"))
				.unwrap_or(raw.len());
			raw[..end].trim_end().to_string()
		},
	};
	if !is_safe_env_value(&value) {
		return None;
	}
	Some((key.to_string(), value))
}

fn parse_env_file(path: &Path) -> Vec<(String, String)> {
	let Ok(content) = fs::read_to_string(path) else {
		return Vec::new();
	};
	let mut pairs = Vec::new();
	for line in content.lines() {
		if let Some((key, value)) = parse_env_line(line) {
			pairs.push((key, value));
		}
	}
	pairs
}

/// Load `.env` layers from `agent_dir/.env` then `cwd/.env`.
///
/// Already-set process env vars are never overwritten. Returns the names of
/// keys that were newly set (values are never returned).
#[must_use]
pub fn load_dotenv_layers(cwd: &Path, agent_dir: &Path) -> Vec<String> {
	let mut loaded = Vec::new();
	for path in [agent_dir.join(".env"), cwd.join(".env")] {
		for (key, value) in parse_env_file(&path) {
			if env::var_os(&key).is_some() {
				continue;
			}
			// SAFETY: caller owns process startup; keys are validated identifiers.
			unsafe { env::set_var(&key, &value) };
			if !loaded.iter().any(|existing| existing == &key) {
				loaded.push(key);
			}
		}
	}
	loaded
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Write as _;
	use std::sync::atomic::{AtomicU32, Ordering};

	static COUNTER: AtomicU32 = AtomicU32::new(0);

	fn temp_dir() -> std::path::PathBuf {
		let unique =
			format!("aragent-env-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
		let dir = env::temp_dir().join(unique);
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn write(path: &Path, text: &str) {
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent).expect("mkdir");
		}
		let mut file = fs::File::create(path).expect("create");
		file.write_all(text.as_bytes()).expect("write");
	}

	#[test]
	fn parse_supports_export_quotes_comments_and_escapes() {
		assert_eq!(
			parse_env_line("export EXPORTED=value"),
			Some(("EXPORTED".into(), "value".into()))
		);
		assert_eq!(
			parse_env_line("COMMENTED=secret # trailing"),
			Some(("COMMENTED".into(), "secret".into()))
		);
		assert_eq!(
			parse_env_line(r#"QUOTED_HASH="keep # this""#),
			Some(("QUOTED_HASH".into(), "keep # this".into()))
		);
		assert_eq!(
			parse_env_line(r#"ESCAPED="line\nnext\tend""#),
			Some(("ESCAPED".into(), "line\nnext\tend".into()))
		);
		assert_eq!(parse_env_line("# comment"), None);
		assert_eq!(parse_env_line("1BAD=value"), None);
		assert_eq!(parse_env_line("NO_EQUALS"), None);
	}

	#[test]
	fn load_skips_already_set_and_returns_key_names_only() {
		let _guard = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let agent = dir.join("agent");
		let cwd = dir.join("cwd");
		write(&agent.join(".env"), "ARAGENT_ENV_LOADER_A=from-agent\nARAGENT_ENV_LOADER_B=agent-b\n");
		write(&cwd.join(".env"), "ARAGENT_ENV_LOADER_B=cwd-b\nARAGENT_ENV_LOADER_C=from-cwd\n");

		let previous_a = env::var_os("ARAGENT_ENV_LOADER_A");
		let previous_b = env::var_os("ARAGENT_ENV_LOADER_B");
		let previous_c = env::var_os("ARAGENT_ENV_LOADER_C");
		unsafe {
			env::set_var("ARAGENT_ENV_LOADER_A", "preexisting");
			env::remove_var("ARAGENT_ENV_LOADER_B");
			env::remove_var("ARAGENT_ENV_LOADER_C");
		}

		let loaded = load_dotenv_layers(&cwd, &agent);
		assert_eq!(loaded, ["ARAGENT_ENV_LOADER_B", "ARAGENT_ENV_LOADER_C"]);
		assert_eq!(env::var("ARAGENT_ENV_LOADER_A").as_deref(), Ok("preexisting"));
		assert_eq!(env::var("ARAGENT_ENV_LOADER_B").as_deref(), Ok("agent-b"));
		assert_eq!(env::var("ARAGENT_ENV_LOADER_C").as_deref(), Ok("from-cwd"));

		unsafe {
			match previous_a {
				Some(value) => env::set_var("ARAGENT_ENV_LOADER_A", value),
				None => env::remove_var("ARAGENT_ENV_LOADER_A"),
			}
			match previous_b {
				Some(value) => env::set_var("ARAGENT_ENV_LOADER_B", value),
				None => env::remove_var("ARAGENT_ENV_LOADER_B"),
			}
			match previous_c {
				Some(value) => env::set_var("ARAGENT_ENV_LOADER_C", value),
				None => env::remove_var("ARAGENT_ENV_LOADER_C"),
			}
		}
		fs::remove_dir_all(dir).ok();
	}
}
