//! OMP-style `.env` loader.
//!
//! Collects `KEY=VALUE` pairs from `agent_dir/.env` then `cwd/.env`. Applying
//! them to the process environment is intentionally `unsafe` and reserved for
//! single-threaded startup before any worker threads exist.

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

/// Earliest whitespace-prefixed `#` (` ` or `\t`) starts an inline comment.
fn strip_inline_comment(raw: &str) -> &str {
	let space = raw.find(" #");
	let tab = raw.find("\t#");
	let end = match (space, tab) {
		(Some(a), Some(b)) => a.min(b),
		(Some(a), None) => a,
		(None, Some(b)) => b,
		(None, None) => raw.len(),
	};
	raw[..end].trim_end()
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
		_ => strip_inline_comment(raw).to_string(),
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

/// Collect dotenv entries from `agent_dir/.env` then `cwd/.env`.
///
/// Later files may redefine a key; duplicates keep the first occurrence (agent
/// layer wins). Does **not** read or mutate process environment.
/// Values stay private — public API only returns key names via
/// [`load_dotenv_layers`].
fn collect_dotenv_entries(cwd: &Path, agent_dir: &Path) -> Vec<(String, String)> {
	let mut seen = std::collections::HashSet::new();
	let mut entries = Vec::new();
	for path in [agent_dir.join(".env"), cwd.join(".env")] {
		for (key, value) in parse_env_file(&path) {
			if seen.insert(key.clone()) {
				entries.push((key, value));
			}
		}
	}
	entries
}

/// Load `.env` layers from `agent_dir/.env` then `cwd/.env` into the process
/// environment. Already-set process env vars are never overwritten. Returns
/// the names of keys that were newly set (values are never returned).
///
/// # Safety
///
/// Must be called during single-threaded process startup, before any other
/// threads (Tokio workers, rayon pools, etc.) may read or write the
/// environment. Callers must not invoke this after the runtime has spawned
/// concurrent work.
#[must_use]
pub unsafe fn load_dotenv_layers(cwd: &Path, agent_dir: &Path) -> Vec<String> {
	let mut loaded = Vec::new();
	for (key, value) in collect_dotenv_entries(cwd, agent_dir) {
		if env::var_os(&key).is_some() {
			continue;
		}
		// SAFETY: caller upholds the single-threaded startup contract above;
		// keys are validated identifiers and values contain no NULs.
		unsafe { env::set_var(&key, &value) };
		loaded.push(key);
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
		let unique = format!(
			"aragent-env-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		);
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
			parse_env_line("TABBED=value\t# comment # more"),
			Some(("TABBED".into(), "value".into()))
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
	fn collect_skips_duplicates_agent_wins_without_mutating_env() {
		let dir = temp_dir();
		let agent = dir.join("agent");
		let cwd = dir.join("cwd");
		write(
			&agent.join(".env"),
			"ARAGENT_ENV_LOADER_A=from-agent\nARAGENT_ENV_LOADER_B=agent-b\n",
		);
		write(
			&cwd.join(".env"),
			"ARAGENT_ENV_LOADER_B=cwd-b\nARAGENT_ENV_LOADER_C=from-cwd\n",
		);

		let entries = collect_dotenv_entries(&cwd, &agent);
		assert_eq!(
			entries,
			[
				("ARAGENT_ENV_LOADER_A".into(), "from-agent".into()),
				("ARAGENT_ENV_LOADER_B".into(), "agent-b".into()),
				("ARAGENT_ENV_LOADER_C".into(), "from-cwd".into()),
			]
		);
		fs::remove_dir_all(dir).ok();
	}
}
