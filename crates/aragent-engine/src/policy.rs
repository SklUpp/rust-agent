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

/// User-facing permission mode: one preset matrix applied to the
/// live policy. Wire values are lowercase (`yolo`, `accept`,
/// `prompt`, `readonly`); unknown values are rejected by hosts.
/// `Yolo` is the historical default; every mode keeps the hard
/// floors (hooks-dir Ask, BashAware forbidden denies) intact.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
	/// Allow every known tool without prompts (default).
	#[default]
	Yolo,
	/// Ask before writes/execs; reads and meta calls stay allowed.
	Accept,
	/// Ask before every tool call.
	Prompt,
	/// Deny mutating calls; reads stay allowed.
	ReadOnly,
}

impl PermissionMode {
	/// The preset matrix this mode installs (overrides cleared).
	#[must_use]
	pub fn config(self) -> PolicyConfig {
		use PolicyAction::{Allow, Ask, Deny};

		let mut config = PolicyConfig { default: Allow, overrides: HashMap::new() };
		match self {
			Self::Yolo => {},
			Self::Accept => {
				for tool in ["write", "edit", "apply_patch", "ast_edit", "bash", "eval", "git"] {
					config.overrides.insert(tool.to_string(), Ask);
				}
			},
			Self::Prompt => config.default = Ask,
			Self::ReadOnly => {
				config.default = Deny;
				for tool in [
					"read",
					"glob",
					"grep",
					"ast_grep",
					"find",
					"git",
					"web_search",
					"web_fetch",
					"think",
					"ask",
					"recall",
					"reflect",
					"session_search",
					"session_export",
					"task",
				] {
					config.overrides.insert(tool.to_string(), Allow);
				}
			},
		}
		config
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

/// Single filesystem-write subject for a staging-store file path
/// (normalized like every other subject path).
pub(crate) fn fs_write_subject(tool: &str, path: &str) -> CallSubject {
	subject(tool, None, Some(normalize_subject_path(path)), Capability::FsWrite)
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
	let normalized = path.replace('\\', "/");
	// Keep the absolute marker: protected-path matching must tell an
	// absolute `deny.toml` from a nested relative one.
	let absolute = normalized.starts_with('/');
	let mut out: Vec<&str> = Vec::new();
	for component in normalized.split('/') {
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
	if absolute && !out.is_empty() {
		format!("/{}", out.join("/"))
	} else {
		out.join("/")
	}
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
	crate::args::split_path_list_escaped(raw_path)
		.iter()
		.filter(|candidate| !candidate.trim().is_empty())
		.map(|candidate| {
			let (scheme, rest) = split_scheme(candidate.trim());
			let capability = path_capability(tool, scheme.as_deref());
			subject(tool, scheme, Some(normalize_subject_path(rest)), capability)
		})
		.collect()
}

fn strip_matching_quotes(text: &str) -> &str {
	let bytes = text.as_bytes();
	if bytes.len() >= 2
		&& (bytes[0] == b'"' || bytes[0] == b'\'')
		&& bytes[0] == bytes[bytes.len() - 1]
	{
		&text[1..text.len() - 1]
	} else {
		text
	}
}

fn is_hunk_ws(byte: u8) -> bool {
	byte == b' ' || (9..=13).contains(&byte)
}

/// Destination of an `MV <dest>` hunk header, mirroring the hashline
/// parser's `scan_move_dest` rules: leading whitespace skipped, `MV`
/// delimited by whitespace/`:`/end, a quoted destination requiring
/// backslash escapes and only trailing whitespace after its closing
/// quote, and matching quotes stripped (without decoding escapes).
fn hashline_move_dest(line: &str) -> Option<String> {
	let bytes = line.as_bytes();
	let len = bytes.len();
	let mut cursor = 0;
	while cursor < len && is_hunk_ws(bytes[cursor]) {
		cursor += 1;
	}
	if !line[cursor..].starts_with("MV") {
		return None;
	}
	let mut next = cursor + 2;
	if next < len && !is_hunk_ws(bytes[next]) && bytes[next] != b':' {
		return None;
	}
	while next < len && is_hunk_ws(bytes[next]) {
		next += 1;
	}
	// The parser keeps a leading `:` in the scanned destination
	// (`MV:<dest>`); strip one for policy path matching.
	if next < len && bytes[next] == b':' {
		next += 1;
		while next < len && is_hunk_ws(bytes[next]) {
			next += 1;
		}
	}
	if next >= len {
		return None;
	}
	let quote = bytes[next];
	if quote == b'"' || quote == b'\'' {
		let mut probe = next + 1;
		let end = loop {
			if probe >= len {
				return None;
			}
			if bytes[probe] == b'\\' && probe + 1 < len {
				probe += 2;
				continue;
			}
			if bytes[probe] == quote {
				let mut after = probe + 1;
				while after < len && is_hunk_ws(bytes[after]) {
					after += 1;
				}
				if after != len {
					return None;
				}
				break probe + 1;
			}
			probe += 1;
		};
		let dest = strip_matching_quotes(&line[next..end]);
		return (!dest.is_empty()).then(|| dest.to_string());
	}
	let dest = strip_matching_quotes(&line[next..]).trim();
	(!dest.is_empty()).then(|| dest.to_string())
}

/// File headers of a hashline payload (`[path#TAG]` line starts) and
/// `MV <dest>` move targets, in order, deduplicated. Used when an edit
/// carries an `input` payload (with or without a top-level `path`).
fn hashline_header_paths(input: &str) -> Vec<String> {
	// Mirror the parser's single leading-BOM strip.
	let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
	let mut out: Vec<String> = Vec::new();
	let mut push = |path: &str| {
		if !path.is_empty() && !out.iter().any(|seen| seen == path) {
			out.push(path.to_string());
		}
	};
	for line in input.lines() {
		if let Some(rest) = line.trim_start().strip_prefix('[')
			&& let Some((path, _tag)) = rest.split_once('#')
		{
			// Mirror the hashline parser's unquoting so a quoted
			// header path subjects the same target that executes.
			push(strip_matching_quotes(path.trim()));
			continue;
		}
		if let Some(dest) = hashline_move_dest(line) {
			push(&dest);
		}
	}
	out
}

/// Target paths declared by an apply-patch payload: `*** Add File:`
/// / `Update File:` / `Delete File:` / `Move to:` headers plus the
/// `+++ b/` / `--- a/` diff headers as a fallback net.
fn apply_patch_target_paths(text: &str) -> Vec<String> {
	let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
	const HEADERS: [&str; 4] =
		["*** Add File:", "*** Update File:", "*** Delete File:", "*** Move to:"];
	// Mirror the patch parser's nested-header stripping: a header
	// accidentally nested in another header's path still executes
	// on the inner target.
	fn strip_nested(path: &str) -> &str {
		let mut rest = path;
		loop {
			let Some(after) = rest.trim_start().strip_prefix("***") else {
				return rest;
			};
			let after = after.trim_start();
			// Mirror the executed parser's tokenization: verb,
			// whitespace, noun (File|to), optional whitespace, ':'.
			let verb_end = after.find(char::is_whitespace).unwrap_or(after.len());
			if !matches!(&after[..verb_end], "Add" | "Update" | "Delete" | "Move") {
				return rest;
			}
			let after_noun = after[verb_end..].trim_start();
			let noun_end = after_noun
				.find(|c: char| c.is_whitespace() || c == ':')
				.unwrap_or(after_noun.len());
			if !matches!(&after_noun[..noun_end], "File" | "to") {
				return rest;
			}
			let Some(tail) = after_noun[noun_end..].trim_start().strip_prefix(':') else {
				return rest;
			};
			rest = tail.trim_start();
		}
	}
	let mut out: Vec<String> = Vec::new();
	let mut push = |path: &str| {
		let path = strip_nested(path.trim());
		if !path.is_empty() && !out.iter().any(|seen| seen == path) {
			out.push(path.to_string());
		}
	};
	for line in text.lines() {
		let trimmed = line.trim();
		if let Some(path) = HEADERS
			.iter()
			.find_map(|header| trimmed.strip_prefix(header))
		{
			push(path);
		} else if let Some(path) = trimmed
			.strip_prefix("+++ b/")
			.or_else(|| trimmed.strip_prefix("--- a/"))
		{
			push(path);
		}
	}
	out
}

/// Extracts policy subjects from a raw tool call. Pure and total:
/// unknown tools yield one `Meta` subject; `;`-batched path lists
/// yield one subject per candidate so a single dangerous entry
/// cannot hide behind safe ones.
#[must_use]
pub fn call_subjects(tool: &str, args: &Value) -> Vec<CallSubject> {
	match tool {
		"bash" | "eval" => vec![subject(tool, None, None, Capability::Exec)],
		"read" | "write" => match path_str(args, "path") {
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
		"edit" => {
			let mut subjects: Vec<CallSubject> = path_str(args, "path")
				.map(|raw| batch_subjects(tool, raw))
				.unwrap_or_default();
			if let Some(input) = path_str(args, "input") {
				for path in hashline_header_paths(input) {
					let subject =
						subject(tool, None, Some(normalize_subject_path(&path)), Capability::FsWrite);
					if !subjects.contains(&subject) {
						subjects.push(subject);
					}
				}
			}
			if subjects.is_empty() {
				subjects.push(subject(tool, None, None, Capability::Meta));
			}
			subjects
		},
		"apply_patch" => {
			let text = path_str(args, "input")
				.or_else(|| path_str(args, "patch"))
				.unwrap_or("");
			let mut subjects: Vec<CallSubject> = apply_patch_target_paths(text)
				.iter()
				.map(|path| {
					subject(tool, None, Some(normalize_subject_path(path)), Capability::FsWrite)
				})
				.collect();
			if subjects.is_empty() {
				subjects.push(subject(tool, None, None, Capability::Meta));
			}
			subjects
		},
		"ast_edit" => {
			let mut subjects: Vec<CallSubject> = Vec::new();
			if let Some(paths) = args.get("paths").and_then(Value::as_array) {
				for path in paths.iter().filter_map(Value::as_str) {
					subjects.extend(batch_subjects(tool, path));
				}
			}
			if let Some(path) = path_str(args, "path") {
				subjects.extend(batch_subjects(tool, path));
			}
			if subjects.is_empty() {
				subjects.push(subject(tool, None, None, Capability::Meta));
			}
			subjects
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
			let verb = [path_str(args, "op"), path_str(args, "operation"), path_str(args, "command")]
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
		"task" => vec![subject(tool, None, None, Capability::Meta)],
		// Dynamic MCP tools are gated by exposed tool name (prefix
		// match in `action_for`); the capability is MCP so hosts can
		// special-case external-server calls in policy/approval, and
		// `AllowAlways` never matches/records these subjects.
		tool if tool.starts_with("mcp__") => {
			vec![subject(tool, Some("mcp".to_string()), None, Capability::Mcp)]
		},
		_ => vec![subject(
			tool,
			None,
			path_str(args, "path").map(normalize_subject_path),
			Capability::Meta,
		)],
	}
}

/// Match one normalized path against one protected glob pattern
/// (`**` crosses segments, `*` stays within a segment).
pub(crate) fn glob_matches(pattern: &str, path: &str) -> bool {
	fn segment_matches(pattern: &str, text: &str) -> bool {
		// Wildcard match with last-star backtracking: `*` spans any
		// run (including empty), `?` exactly one byte. The earlier
		// head/tail recursion never retried a wider `*` span, so
		// patterns like `a*b*c` failed on `axxb*c`-shaped texts.
		let (p, t) = (pattern.as_bytes(), text.as_bytes());
		let (mut pi, mut ti) = (0usize, 0usize);
		let (mut star_p, mut star_t) = (usize::MAX, 0usize);
		while ti < t.len() {
			if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
				pi += 1;
				ti += 1;
			} else if pi < p.len() && p[pi] == b'*' {
				star_p = pi;
				star_t = ti;
				pi += 1;
			} else if star_p != usize::MAX {
				pi = star_p + 1;
				star_t += 1;
				ti = star_t;
			} else {
				return false;
			}
		}
		while pi < p.len() && p[pi] == b'*' {
			pi += 1;
		}
		pi == p.len()
	}
	fn go(patterns: &[&str], parts: &[&str]) -> bool {
		if patterns.is_empty() {
			return parts.is_empty();
		}
		if patterns[0] == "**" {
			// `**` matches zero or more segments.
			return (0..=parts.len()).any(|skip| go(&patterns[1..], &parts[skip..]));
		}
		if parts.is_empty() {
			return false;
		}
		segment_matches(patterns[0], parts[0]) && go(&patterns[1..], &parts[1..])
	}
	// Empty segments carry no meaning (`/a/b` anchoring, `a//b`):
	// keeping the leading "" made every anchored pattern fail its
	// first segment against a real path component.
	let patterns: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
	let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
	if patterns.is_empty() {
		return false;
	}
	// Relative patterns match at any depth (like the built-in
	// `.aragent/hooks/**` anywhere rule); a leading `/` anchors.
	if pattern.starts_with('/') {
		go(&patterns, &parts)
	} else {
		(0..=parts.len()).any(|skip| go(&patterns, &parts[skip..]))
	}
}

/// True when `path` matches any configured protected glob
/// (`permissions.protected_paths`). An empty list matches nothing:
/// explicit `protected_paths = []` is a user opt-out of the
/// configured floor (unset layers already substituted the defaults
/// at config load; the hard rail stays in [`protected_write`]).
#[must_use]
pub fn is_configured_protected_path(path: &str, globs: &[String]) -> bool {
	let normalized = normalize_subject_path(path);
	globs.iter().any(|glob| glob_matches(glob, &normalized))
}

/// Single source of truth for the protected-path rail: a write to
/// `.aragent/hooks/**`, `.github/workflows/**`, or root `deny.toml`
/// (the cargo-deny supply-chain policy CI enforces) always requires
/// explicit approval. The path is lexically normalized first so
/// `..` escape forms and absolute paths match consistently.
#[must_use]
pub fn is_protected_path(path: &str) -> bool {
	let normalized = normalize_subject_path(path);
	let parts: Vec<&str> = normalized.split('/').collect();
	let pair = |first: &str, second: &str| {
		parts.windows(2).any(|window| {
			window[0].eq_ignore_ascii_case(first) && window[1].eq_ignore_ascii_case(second)
		})
	};
	// Root `deny.toml` only: exactly one component, an absolute path
	// (any absolute deny.toml write Asks — fail-safe, the workspace
	// root is indistinguishable post-normalization), or a leading
	// `..` escape form. Nested relative `sub/deny.toml` stays
	// unprotected.
	let deny_toml = parts
		.last()
		.is_some_and(|last| last.eq_ignore_ascii_case("deny.toml"))
		&& (parts.len() == 1 || normalized.starts_with('/') || parts.first() == Some(&".."));
	pair(".aragent", "hooks") || pair(".github", "workflows") || deny_toml
}

/// Hard gate (above YOLO and any user matrix): a filesystem write
/// to a protected path always requires explicit approval —
/// `.aragent/hooks/**`, `.github/workflows/**`, and root
/// `deny.toml` (the cargo-deny supply-chain policy CI enforces).
#[must_use]
pub fn protected_write(subjects: &[CallSubject]) -> bool {
	subjects.iter().any(|subject| {
		subject.capability == Capability::FsWrite
			&& subject
				.canonical_path
				.as_deref()
				.is_some_and(is_protected_path)
	})
}

/// [`protected_write`] with configured globs (`permissions.protected_paths`):
/// an explicit empty list disables the configured floor (the hard
/// [`protected_write`] rail is evaluated separately by callers).
#[must_use]
pub fn protected_write_with(subjects: &[CallSubject], globs: &[String]) -> bool {
	subjects.iter().any(|subject| {
		subject.capability == Capability::FsWrite
			&& subject
				.canonical_path
				.as_deref()
				.is_some_and(|path| is_configured_protected_path(path, globs))
	})
}

/// Token-boundary match for one `deny_commands` pattern against a
/// bash command or eval code text: the pattern's whitespace tokens
/// must appear contiguously as whole tokens (never inside a longer
/// identifier, so `read("mkfs.rs")` cannot trip a `mkfs` pattern).
/// Patterns match case-insensitively. The command is split into
/// simple commands (`;`, `&&`, `||`, `|`, newline) and patterns
/// never span two of them. `=` stays inside a token, so `of=/dev/`
/// matches a token by prefix — prose like `size of /dev/null`
/// (separate `of` and `/dev/null` tokens) never matches it — while
/// a `dd of=`-style pattern requires the command name plus a later
/// `of=`-prefixed argument in the same simple command.
#[must_use]
pub fn deny_command_matches(command: &str, patterns: &[String]) -> bool {
	fn tokens(text: &str) -> Vec<String> {
		// Drop whitespace adjacent to '=' so `of = /dev/sda` and
		// `of=/dev/sda` tokenize identically (`=` itself is kept
		// inside the token below, never a token separator).
		let compact: Vec<char> = {
			let chars: Vec<char> = text.chars().collect();
			chars
				.iter()
				.enumerate()
				.filter(|(index, c)| {
					(**c != ' ' && **c != '\t')
						|| !(chars
							.get(index.wrapping_sub(1))
							.is_some_and(|prev| *prev == '=')
							|| chars.get(index + 1).is_some_and(|next| *next == '='))
				})
				.map(|(_, c)| *c)
				.collect()
		};
		let compact = compact.into_iter().collect::<String>();
		let mut out: Vec<String> = Vec::new();
		for raw in compact.split(|c: char| {
			!(c.is_alphanumeric()
				|| matches!(c, '_' | '-' | '/' | '.' | ':' | '(' | ')' | '{' | '}' | '='))
		}) {
			if raw.is_empty() {
				continue;
			}
			let token = raw.to_ascii_lowercase();
			// Unfold combined short flags (`-rf`/`-fr` → `-r`, `-f`)
			// so flag order cannot slip a deny pattern. Long
			// flags (`--force`) and lone `-x` stay whole.
			let flags: Option<String> = token
				.strip_prefix('-')
				.filter(|rest| !rest.is_empty() && !rest.starts_with('-') && rest.len() > 1)
				.map(str::to_string);
			if let Some(flags) = flags {
				for flag in flags.chars() {
					out.push(format!("-{flag}"));
				}
			} else {
				out.push(token);
			}
		}
		// Canonicalize flag runs: `-f -r`, `-r -f`, and `-fr` all
		// unfold then sort to the same sequence, so flag order
		// cannot slip a deny pattern.
		let is_flag = |token: &String| {
			let bytes = token.as_bytes();
			bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphanumeric()
		};
		let mut start = 0;
		while start < out.len() {
			if !is_flag(&out[start]) {
				start += 1;
				continue;
			}
			let mut end = start + 1;
			while end < out.len() && is_flag(&out[end]) {
				end += 1;
			}
			out[start..end].sort();
			start = end;
		}
		out
	}
	/// Basename of a path token (`/sbin/mkfs.btrfs` → `mkfs.btrfs`):
	/// a deny pattern naming the command also matches it by path.
	fn basename(token: &str) -> &str {
		token.rsplit('/').next().unwrap_or(token)
	}
	/// Lexical root resolution for a path token, mirroring pi-shell
	/// `resolves_to_root`: absolute, and `.`/`..` segments net to
	/// depth zero (`/`, `/..`, `/tmp/..`). (`rm -rf /*` needs no
	/// branch here: `*` is a token separator, so it tokenizes to
	/// the exact `/` token and matches literally.)
	fn resolves_to_root(token: &str) -> bool {
		if !token.starts_with('/') {
			return false;
		}
		let mut depth = 0usize;
		for segment in token.split('/') {
			match segment {
				"" | "." => {},
				".." => depth = depth.saturating_sub(1),
				_ => depth += 1,
			}
		}
		depth == 0
	}
	/// Extract the inner text of a quoted string following a shell/python
	/// `-c` flag (`sh -c "…"`, `bash -lc "…"`, `python3 -W ignore -c "…"`).
	/// Only the first command head (after assignments/wrappers) counts so
	/// `grep -c "dd of=…"` is never treated as code.
	fn dash_c_strings(simple: &str) -> Vec<String> {
		const WRAPPERS: &[&str] = &[
			"sudo", "env", "command", "exec", "nohup", "nice", "stdbuf", "timeout", "time", "xargs",
			"doas",
		];
		const SHELLS: &[&str] =
			&["sh", "bash", "dash", "zsh", "ksh", "ash", "mksh", "fish", "csh", "tcsh"];
		const PYTHONS: &[&str] = &["python", "python2", "python3", "py", "pypy", "pypy3"];
		let chars: Vec<char> = simple.chars().collect();
		let mut words: Vec<(String, bool)> = Vec::new();
		let mut i = 0;
		while i < chars.len() {
			while i < chars.len() && chars[i].is_whitespace() {
				i += 1;
			}
			if i >= chars.len() {
				break;
			}
			if chars[i] == '\'' || chars[i] == '"' {
				let quote = chars[i];
				i += 1;
				let mut word = String::new();
				while i < chars.len() {
					if quote == '"' && chars[i] == '\\' && i + 1 < chars.len() {
						word.push(chars[i]);
						word.push(chars[i + 1]);
						i += 2;
						continue;
					}
					if chars[i] == quote {
						i += 1;
						break;
					}
					word.push(chars[i]);
					i += 1;
				}
				words.push((word, true));
			} else {
				let mut word = String::new();
				while i < chars.len() && !chars[i].is_whitespace() {
					if chars[i] == '\'' || chars[i] == '"' {
						let quote = chars[i];
						i += 1;
						while i < chars.len() && chars[i] != quote {
							word.push(chars[i]);
							i += 1;
						}
						if i < chars.len() {
							i += 1;
						}
						continue;
					}
					word.push(chars[i]);
					i += 1;
				}
				words.push((word, false));
			}
		}
		let mut idx = 0;
		loop {
			if idx >= words.len() {
				return Vec::new();
			}
			let (word, quoted) = &words[idx];
			if !quoted && word.contains('=') && is_assignment(word) {
				idx += 1;
				continue;
			}
			let base = basename(word).to_string();
			if !WRAPPERS.contains(&base.as_str()) {
				if !(SHELLS.contains(&base.as_str()) || PYTHONS.contains(&base.as_str())) {
					return Vec::new();
				}
				let mut saw_c = false;
				for (word, quoted) in &words[idx + 1..] {
					if !*quoted && word.starts_with('-') && word.len() > 1 {
						if !word.starts_with("--") && word.trim_start_matches('-').contains('c') {
							saw_c = true;
						}
						continue;
					}
					if saw_c && *quoted {
						return vec![word.clone()];
					}
				}
				return Vec::new();
			}
			// Mirror command_candidate_indices wrapper handling:
			// skip wrapper flags that take a separate argument
			// (`sudo -u user`, `timeout -k 5`, `nice -n 5`) and
			// `timeout`'s duration operand before the real command.
			let is_timeout = base == "timeout";
			idx += 1;
			while idx < words.len() {
				let (word, quoted) = &words[idx];
				if !quoted && word.contains('=') && is_assignment(word) {
					idx += 1;
					continue;
				}
				if !*quoted && word.starts_with('-') && word.len() > 1 {
					let flag = word.as_str();
					let flag_takes_arg = match base.as_str() {
						"timeout" => matches!(flag, "-k" | "-s"),
						"nice" | "xargs" => flag == "-n",
						"time" => false,
						_ => matches!(flag, "-u" | "-g" | "-h" | "-p"),
					};
					idx += 1;
					if flag_takes_arg && idx < words.len() {
						idx += 1;
					}
					continue;
				}
				break;
			}
			if is_timeout && idx < words.len() {
				idx += 1;
			}
		}
	}

	/// Split a command line into simple commands on `;`, `&&`, `||`, `|`,
	/// and newlines while respecting POSIX quotes. POSIX subshells
	/// `( … )`, command substitutions `$( … )` and backticks are also
	/// split recursively so a denied command cannot hide inside them;
	/// brace groups `{ …; }` contribute their inner commands while the
	/// original text is kept (fork-bomb patterns like `:(){` match the
	/// original tokens). Quoted strings are only re-parsed when they are
	/// an inline shell/python `-c` code argument.
	fn simple_commands(command: &str) -> Vec<String> {
		simple_commands_at(command, 0)
	}
	fn simple_commands_at(command: &str, depth: usize) -> Vec<String> {
		if depth > 16 {
			// Bound adversarial nesting: still expose the inner text so a
			// dangerous command buried under hundreds of parens is denied.
			let trimmed = command.trim().trim_matches(|c| c == '(' || c == ')').trim();
			return if trimmed.is_empty() {
				Vec::new()
			} else {
				vec![trimmed.to_string()]
			};
		}
		fn find_matching(chars: &[char], start: usize, open: char, close: char) -> (String, usize) {
			let mut depth = 1usize;
			let mut i = start;
			let mut quote: Option<char> = None;
			while i < chars.len() {
				let c = chars[i];
				if let Some(q) = quote {
					if c == '\\' && q == '"' && i + 1 < chars.len() {
						i += 2;
						continue;
					}
					if c == q {
						quote = None;
					}
					i += 1;
					continue;
				}
				match c {
					'\'' | '"' => quote = Some(c),
					'\\' => {
						i += 1;
					},
					c if c == open => depth += 1,
					c if c == close => {
						depth -= 1;
						if depth == 0 {
							return (chars[start..i].iter().collect(), i + 1);
						}
					},
					_ => {},
				}
				i += 1;
			}
			(chars[start..].iter().collect(), chars.len())
		}
		fn take_backtick(chars: &[char], start: usize) -> (String, usize) {
			let mut i = start;
			let mut inner = String::new();
			while i < chars.len() {
				if chars[i] == '\\' && i + 1 < chars.len() {
					inner.push(chars[i]);
					inner.push(chars[i + 1]);
					i += 2;
					continue;
				}
				if chars[i] == '`' {
					return (inner, i + 1);
				}
				inner.push(chars[i]);
				i += 1;
			}
			(inner, chars.len())
		}
		let chars: Vec<char> = command.chars().collect();
		let mut simples: Vec<String> = Vec::new();
		let mut extras: Vec<String> = Vec::new();
		let mut current = String::new();
		let mut quote: Option<char> = None;
		let mut i = 0usize;
		while i < chars.len() {
			let c = chars[i];
			if let Some(q) = quote {
				if c == '\\' && q == '"' && i + 1 < chars.len() {
					current.push(c);
					current.push(chars[i + 1]);
					i += 2;
					continue;
				}
				if c == q {
					quote = None;
					current.push(c);
					i += 1;
					continue;
				}
				if q == '"' && c == '$' && chars.get(i + 1) == Some(&'(') {
					let (inner, next) = find_matching(&chars, i + 2, '(', ')');
					extras.extend(simple_commands_at(&inner, depth + 1));
					current.push(' ');
					i = next;
					continue;
				}
				if q == '"' && c == '`' {
					let (inner, next) = take_backtick(&chars, i + 1);
					extras.extend(simple_commands_at(&inner, depth + 1));
					current.push(' ');
					i = next;
					continue;
				}
				current.push(c);
				i += 1;
				continue;
			}
			match c {
				'\'' | '"' => {
					quote = Some(c);
					current.push(c);
					i += 1;
				},
				'\\' if i + 1 < chars.len() => {
					current.push(c);
					current.push(chars[i + 1]);
					i += 2;
				},
				'$' if chars.get(i + 1) == Some(&'(') => {
					let (inner, next) = find_matching(&chars, i + 2, '(', ')');
					extras.extend(simple_commands_at(&inner, depth + 1));
					current.push(' ');
					i = next;
				},
				'`' => {
					let (inner, next) = take_backtick(&chars, i + 1);
					extras.extend(simple_commands_at(&inner, depth + 1));
					current.push(' ');
					i = next;
				},
				'(' => {
					let prev = current.chars().last();
					let function_definition = chars.get(i + 1) == Some(&')')
						&& prev.is_some_and(|p| p.is_alphanumeric() || p == '_');
					if function_definition {
						current.push('(');
						i += 1;
						continue;
					}
					let (inner, next) = find_matching(&chars, i + 1, '(', ')');
					extras.extend(simple_commands_at(&inner, depth + 1));
					// Keep the original span too: `:(){ ... }` must
					// match fork-bomb patterns even though `(` is not
					// preceded by an identifier.
					current.extend(&chars[i..next]);
					i = next;
				},
				'{' => {
					let at_boundary = current.is_empty()
						|| current
							.chars()
							.last()
							.is_some_and(|p| p.is_whitespace() || matches!(p, ';' | '&' | '|'));
					let is_variable = i > 0 && chars[i - 1] == '$';
					if at_boundary && !is_variable {
						let (inner, next) = find_matching(&chars, i + 1, '{', '}');
						extras.extend(simple_commands_at(&inner, depth + 1));
						current.extend(&chars[i..next]);
						i = next;
					} else {
						current.push('{');
						i += 1;
					}
				},
				';' | '\n' => {
					simples.push(std::mem::take(&mut current));
					i += 1;
				},
				'|' => {
					if chars.get(i + 1) == Some(&'|') {
						i += 1;
					}
					simples.push(std::mem::take(&mut current));
					i += 1;
				},
				'&' if chars.get(i + 1) == Some(&'&') => {
					i += 1;
					simples.push(std::mem::take(&mut current));
					i += 1;
				},
				_ => {
					current.push(c);
					i += 1;
				},
			}
		}
		simples.push(current);
		simples.extend(extras);
		let mut out = simples.clone();
		for simple in &simples {
			for inner in dash_c_strings(simple) {
				out.extend(simple_commands_at(&inner, depth + 1));
			}
		}
		out
	}
	/// True for a leading `NAME=value` assignment token (already
	/// lowercased by `tokens`).
	fn is_assignment(token: &str) -> bool {
		let Some((key, _)) = token.split_once('=') else {
			return false;
		};
		!key.is_empty()
			&& key
				.chars()
				.next()
				.is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
			&& key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
	}
	/// Indices that can be the command name of a simple command: the
	/// first non-assignment token, plus the token after each wrapper
	/// (`sudo`, `env`, …) that takes the real command as an argument,
	/// plus the first token of an inline command string handed to a
	/// shell/python `-c` flag (`sh -c "dd …"`, `bash -lc "dd …"`) or
	/// to an eval-style call (`eval("dd …")`,
	/// `subprocess.run("dd …")`, `os.system("dd …")`). Arguments of
	/// other commands (`echo dd …`, `sh -c "echo dd …"`) are not
	/// positions, so quoted echo text stays a non-command.
	fn command_candidate_indices(tokens: &[String]) -> Vec<usize> {
		const WRAPPERS: &[&str] = &[
			"sudo", "env", "command", "exec", "nohup", "nice", "stdbuf", "timeout", "time", "xargs",
			"doas",
		];
		const SHELLS: &[&str] =
			&["sh", "bash", "dash", "zsh", "ksh", "ash", "mksh", "fish", "csh", "tcsh"];
		const PYTHONS: &[&str] = &["python", "python2", "python3", "py", "pypy", "pypy3"];
		// `eval(…)` / `exec(…)` (optionally qualified, e.g.
		// `mod.eval(`) and process-spawning calls whose first
		// argument is a command string. Tokens are lowercased and
		// `(` is a token character, so `eval(` arrives glued.
		let eval_introducer = |token: &str| -> bool {
			let trimmed = token.trim_end_matches('(');
			let base = basename(trimmed);
			let last = base.rsplit('.').next().unwrap_or(base);
			last == "eval"
				|| (last == "exec" && token.ends_with('('))
				|| matches!(
					base,
					"subprocess.run"
						| "subprocess.call"
						| "subprocess.popen"
						| "subprocess.check_call"
						| "subprocess.check_output"
						| "os.system"
						| "os.popen"
				)
		};
		let mut candidates = Vec::new();
		let mut index = 0;
		loop {
			while index < tokens.len() && is_assignment(&tokens[index]) {
				index += 1;
			}
			if index >= tokens.len() {
				break;
			}
			candidates.push(index);
			// Inline command string: `sh -c "…"`, `bash -lc "…"`,
			// `python3 -c "…"`. Combined short flags are unfolded
			// (`-lc` → `-c`, `-l`) and flag runs sorted by
			// `tokens`, so scan the whole flag run for `-c` and
			// take the first non-flag token after it as the inner
			// command candidate (further wrappers/introducers at
			// that position are expanded by the next iteration).
			let interpreter = basename(tokens[index].trim_end_matches('('));
			if SHELLS.contains(&interpreter) || PYTHONS.contains(&interpreter) {
				let is_shell = SHELLS.contains(&interpreter);
				index += 1;
				let mut saw_c = false;
				loop {
					let mut arg_flag = false;
					while index < tokens.len()
						&& tokens[index].starts_with('-')
						&& tokens[index].len() > 1
					{
						let flag = tokens[index].clone();
						index += 1;
						if flag == "-c" {
							saw_c = true;
						}
						// Flags taking a separate argument: shell
						// `-o name`, `--rcfile file`, `--init-file
						// file`, python `-w`/`-x` (tokens are
						// lowercased). Flag runs are unfolded and
						// sorted, so the argument may follow other
						// flags (`-euo pipefail -c "…"`) or follow
						// `-c` (`-c -o pipefail "…"`).
						arg_flag |= (is_shell
							&& matches!(flag.as_str(), "-o" | "--rcfile" | "--init-file"))
							|| (!is_shell && matches!(flag.as_str(), "-w" | "-x"));
					}
					// Skip the separate argument before deciding to
					// stop: `-o pipefail` can appear before or after
					// `-c`; the command string follows the argument.
					if arg_flag && index < tokens.len() {
						index += 1;
					}
					if !arg_flag || saw_c || index >= tokens.len() {
						break;
					}
				}
				if !saw_c {
					break;
				}
				continue;
			}
			// Command-string call: the token after the callee (and
			// a lone `(` token when space precedes it) starts the
			// inner command.
			if eval_introducer(&tokens[index]) {
				index += 1;
				while index < tokens.len() && tokens[index] == "(" {
					index += 1;
				}
				continue;
			}
			let wrapper = basename(&tokens[index]);
			if !WRAPPERS.contains(&wrapper) {
				break;
			}
			let is_timeout = wrapper == "timeout";
			index += 1;
			while index < tokens.len() {
				if is_assignment(&tokens[index]) {
					index += 1;
					continue;
				}
				if tokens[index].starts_with('-') && tokens[index].len() > 1 {
					let flag = tokens[index].clone();
					index += 1;
					// Wrapper-specific flags that take a separate
					// argument: `sudo -u user`, `nice -n 5`, `env -u NAME`,
					// `timeout -k 5 5 dd …`, `timeout -s KILL 5 dd …`.
					// `time -p` has no argument flag for this purpose.
					let flag_takes_arg = match wrapper {
						"timeout" => matches!(flag.as_str(), "-k" | "-s"),
						"nice" | "xargs" => flag.as_str() == "-n",
						"time" => false,
						// sudo/doas `-n` is non-interactive (no
						// argument): `sudo -n dd …` must still reach
						// the dd check.
						_ => matches!(flag.as_str(), "-u" | "-g" | "-h" | "-p"),
					};
					if flag_takes_arg && index < tokens.len() {
						index += 1;
					}
					continue;
				}
				break;
			}
			// `timeout` takes a duration argument before the command.
			if is_timeout && index < tokens.len() {
				index += 1;
			}
		}
		candidates
	}
	let simples: Vec<Vec<String>> = simple_commands(command)
		.iter()
		.map(|simple| tokens(simple))
		.collect();
	let token_eq =
		|pattern_token: &str, token: &str| token == pattern_token || basename(token) == pattern_token;
	for pattern in patterns {
		let needle = tokens(pattern);
		if needle.is_empty() {
			continue;
		}
		// Patterns carrying `=` match by token prefix, never by
		// splitting on `=`: a lone `of=/dev/` needs a token starting
		// `of=/dev/`; `dd of=` needs the `dd` command token followed
		// later in the same simple command by an `of=`-prefixed
		// token (any other arguments may intervene). Plain tokens
		// in such a pattern still match whole (or by basename).
		if needle.iter().any(|token| token.contains('=')) {
			if needle.len() == 1 {
				let prefix = &needle[0];
				if simples
					.iter()
					.flat_map(|simple| simple.iter())
					.any(|token| token.starts_with(prefix.as_str()))
				{
					return true;
				}
				continue;
			}
			for simple in &simples {
				for &candidate in &command_candidate_indices(simple) {
					let head = &simple[candidate];
					let head_hit = if needle[0].contains('=') {
						head.starts_with(needle[0].as_str())
					} else {
						token_eq(&needle[0], head)
					};
					if !head_hit {
						continue;
					}
					let mut pos = candidate + 1;
					let mut matched = true;
					for pattern_token in &needle[1..] {
						let mut found = false;
						while pos < simple.len() {
							let token = &simple[pos];
							pos += 1;
							let hit = if pattern_token.contains('=') {
								token.starts_with(pattern_token.as_str())
							} else {
								token_eq(pattern_token, token)
							};
							if hit {
								found = true;
								break;
							}
						}
						if !found {
							matched = false;
							break;
						}
					}
					if matched {
						return true;
					}
				}
			}
			continue;
		}
		// Plain patterns match contiguously inside one simple
		// command: exactly, or by basename when the haystack token
		// is a path. The final pattern token additionally
		// prefix-matches path-prefix patterns longer than the bare
		// root (`dev/` in patterns like `cp -r src/ dst` covering
		// `src/dir`), and the bare `/` of `rm -rf /` also covers
		// root-resolving targets (`/*`, `/..`, `/tmp/..`). A plain
		// final token never prefix-matches, so `mkfs` cannot trip
		// on `mkfs.rs`, and `/` cannot trip on `/home/user`.
		let last = &needle[needle.len() - 1];
		let prefix_ok = last.len() > 1 && last.ends_with('/');
		let last_ok = |token: &str| {
			token_eq(last, token)
				|| (prefix_ok && token.starts_with(last.as_str()))
				|| (last.as_str() == "/" && resolves_to_root(token))
		};
		for haystack in &simples {
			if needle.len() > haystack.len() {
				continue;
			}
			if haystack.windows(needle.len()).any(|window| {
				window[..needle.len() - 1]
					.iter()
					.zip(needle[..needle.len() - 1].iter())
					.all(|(token, pattern_token)| token_eq(pattern_token, token))
					&& last_ok(&window[needle.len() - 1])
			}) {
				return true;
			}
		}
	}
	false
}

/// Backwards-compatible name for the hooks-dir subset of
/// [`protected_write`].
#[must_use]
pub fn hooks_dir_write(subjects: &[CallSubject]) -> bool {
	protected_write(subjects)
}

/// Stable `AllowAlways` cache key for one subject: path subjects
/// key on tool+path, scheme subjects on tool+scheme, everything
/// else on the bare tool name (exec subjects carry no path to
/// scope by, so a remembered exec approval is per-tool).
#[must_use]
pub fn subject_pattern(subject: &CallSubject) -> String {
	if let Some(path) = &subject.canonical_path {
		format!("{}:{}", subject.tool, path)
	} else if let Some(scheme) = &subject.scheme {
		format!("{}:{}://*", subject.tool, scheme)
	} else {
		subject.tool.clone()
	}
}

/// Deduped cache keys for a subject set, in first-seen order.
#[must_use]
pub fn subject_patterns(subjects: &[CallSubject]) -> Vec<String> {
	let mut patterns: Vec<String> = Vec::new();
	for subject in subjects {
		let pattern = subject_pattern(subject);
		if !patterns.contains(&pattern) {
			patterns.push(pattern);
		}
	}
	patterns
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
		self.action_for_known(tool, crate::tools::shared_registry().by_name(tool).is_some())
	}

	/// [`PolicyConfig::action_for`] with the caller-supplied
	/// known-tool fact (actor-registry membership), so tools that
	/// exist only in a per-actor registry never hit the shared
	/// registry.
	#[must_use]
	pub fn action_for_known(&self, tool: &str, known: bool) -> PolicyAction {
		if let Some(action) = self.overrides.get(tool) {
			return *action;
		}
		if known {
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
	config:          RwLock<PolicyConfig>,
	/// Explicit user overrides (constructor config, `set_override`,
	/// or `AppConfig.permissions_tool_overrides`) kept across
	/// `apply_mode`; mode-preset matrix entries are not included.
	user_overrides:  RwLock<HashMap<String, PolicyAction>>,
	/// Current preset mode, mirroring `config` origin: YOLO drops
	/// the hardcoded protected-write Ask floor (only explicit
	/// `deny_commands` / `tool_overrides` deny), other modes keep it.
	mode:            RwLock<PermissionMode>,
	deny_commands:   RwLock<Vec<String>>,
	protected_paths: RwLock<Vec<String>>,
	/// Session-scoped `AllowAlways` pattern cache. Behind `Arc` so
	/// clones share remembered approvals (config clones snapshot,
	/// the cache must not reset).
	allow_always:    std::sync::Arc<RwLock<std::collections::HashSet<String>>>,
}

impl Clone for ToolPolicy {
	fn clone(&self) -> Self {
		Self {
			config:          RwLock::new(self.config()),
			user_overrides:  RwLock::new(
				self
					.user_overrides
					.read()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.clone(),
			),
			mode:            RwLock::new(self.mode()),
			deny_commands:   RwLock::new(self.deny_commands()),
			protected_paths: RwLock::new(self.protected_paths()),
			allow_always:    std::sync::Arc::clone(&self.allow_always),
		}
	}
}

impl ToolPolicy {
	#[must_use]
	pub fn new(config: PolicyConfig) -> Self {
		Self::with_mode(config, PermissionMode::Yolo)
	}

	/// Policy seeded from an `AppConfig` permissions section:
	/// mode matrix + user `tool_overrides` + `deny_commands` +
	/// `protected_paths`. Hosts call this once at startup and on
	/// config reload (replacing `apply_mode` alone).
	#[must_use]
	pub fn from_app_config(app: &crate::config::AppConfig) -> Self {
		let policy = Self::with_mode(PolicyConfig::default(), app.permissions_mode);
		policy.apply_permissions(app);
		policy
	}

	fn with_mode(config: PolicyConfig, mode: PermissionMode) -> Self {
		let user_overrides = config.overrides.clone();
		Self {
			config:          RwLock::new(config),
			user_overrides:  RwLock::new(user_overrides),
			mode:            RwLock::new(mode),
			deny_commands:   RwLock::new(crate::config::default_deny_commands()),
			protected_paths: RwLock::new(crate::config::default_protected_paths()),
			allow_always:    std::sync::Arc::new(RwLock::new(std::collections::HashSet::new())),
		}
	}

	/// Current preset mode (starts at Yolo for `new` unless a mode
	/// was installed via `apply_mode` / `from_app_config`).
	#[must_use]
	pub fn mode(&self) -> PermissionMode {
		*self
			.mode
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Configured catastrophic-command patterns (token-boundary).
	#[must_use]
	pub fn deny_commands(&self) -> Vec<String> {
		self
			.deny_commands
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// Configured protected-path globs.
	#[must_use]
	pub fn protected_paths(&self) -> Vec<String> {
		self
			.protected_paths
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// True when `command` matches any configured deny pattern.
	#[must_use]
	pub fn command_denied(&self, command: &str) -> bool {
		deny_command_matches(&command.to_string(), &self.deny_commands())
	}

	/// Re-seed mode matrix, overrides, deny list, and protected
	/// paths from an `AppConfig` (host reload path). Remembered
	/// `AllowAlways` patterns clear, matching `apply_mode`.
	pub fn apply_permissions(&self, app: &crate::config::AppConfig) {
		self.clear_allow_always();
		*self
			.mode
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_mode;
		*self
			.deny_commands
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_deny_commands.clone();
		*self
			.protected_paths
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_protected_paths.clone();
		*self
			.user_overrides
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app
			.permissions_tool_overrides
			.iter()
			.map(|(tool, action)| (tool.clone(), *action))
			.collect();
		let mut config = app.permissions_mode.config();
		for (tool, action) in &app.permissions_tool_overrides {
			config.overrides.insert(tool.clone(), *action);
		}
		self.install_config(config);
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
		let tool = tool.into();
		self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.insert(tool.clone(), action);
		self
			.user_overrides
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.insert(tool, action);
	}

	/// Drop one tool's override, returning it to the `default`
	/// action (or the unknown-tool deny when no default applies).
	pub fn remove_override(&self, tool: &str) -> Option<PolicyAction> {
		let removed = self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.remove(tool);
		self
			.user_overrides
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(tool);
		removed
	}

	/// Replace the whole matrix atomically (including the tracked
	/// user override set).
	pub fn replace_config(&self, config: PolicyConfig) {
		*self
			.user_overrides
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = config.overrides.clone();
		self.install_config(config);
	}

	fn install_config(&self, config: PolicyConfig) {
		*self
			.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = config;
	}

	/// Install a [`PermissionMode`] preset as the live matrix,
	/// keeping existing `tool_overrides` and dropping remembered
	/// `AllowAlways` patterns. `deny_commands` and `protected_paths`
	/// keep their configured values (a mode switch alone never
	/// weakens the lists).
	pub fn apply_mode(&self, mode: PermissionMode) {
		// Clear first: a call evaluated between install and clear would
		// otherwise execute under the new mode using old remembered
		// patterns without a fresh prompt.
		self.clear_allow_always();
		*self
			.mode
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = mode;
		let overrides = self
			.user_overrides
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		let mut config = mode.config();
		config.overrides.extend(overrides);
		self.install_config(config);
	}
}

impl Policy for ToolPolicy {
	fn mode(&self) -> PermissionMode {
		ToolPolicy::mode(self)
	}

	fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), String> {
		self.apply_mode(mode);
		Ok(())
	}

	fn denial_hint(&self, tool: &str, args: &Value) -> Option<&'static str> {
		let command = match tool {
			"bash" => args.get("command").and_then(Value::as_str),
			"eval" => args.get("code").and_then(Value::as_str),
			_ => None,
		};
		if command.is_some_and(|text| self.command_denied(text)) {
			return Some("command matches permissions.deny_commands");
		}
		let config = self.config();
		match config.overrides.get(tool).copied() {
			Some(PolicyAction::Deny) => Some("tool is denied by permissions.tool_overrides"),
			Some(_) => None,
			None if config.default == PolicyAction::Deny => Some(match self.mode() {
				PermissionMode::ReadOnly => "read-only mode denies mutating tools",
				_ => "policy matrix default denies this tool",
			}),
			None => None,
		}
	}

	fn record_allow_always(&self, patterns: &[String]) {
		// MCP tool approvals are never remembered, regardless of the
		// caller: an external server can change tools at any time, so
		// every `mcp__*` call must re-prompt.
		let mut cache = self
			.allow_always
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		cache.extend(
			patterns
				.iter()
				.filter(|pattern| !pattern.starts_with("mcp__"))
				.cloned(),
		);
	}

	fn allow_always_matches(&self, subjects: &[CallSubject]) -> bool {
		if subjects.is_empty() {
			return false;
		}
		// Unpinned/remembered MCP approvals are forbidden: always
		// prompt for external-server tools.
		if subjects
			.iter()
			.any(|subject| subject.tool.starts_with("mcp__") || subject.capability == Capability::Mcp)
		{
			return false;
		}
		let cache = self
			.allow_always
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		subjects
			.iter()
			.all(|subject| cache.contains(&subject_pattern(subject)))
	}

	fn clear_allow_always(&self) {
		self
			.allow_always
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
	}

	fn protected_floor(&self, subjects: &[CallSubject]) -> bool {
		self.mode() != PermissionMode::Yolo && protected_write_with(subjects, &self.protected_paths())
	}

	fn apply_permissions(&self, app: &crate::config::AppConfig) {
		ToolPolicy::apply_permissions(self, app);
	}

	fn evaluate_parsed(
		&self,
		tool: &str,
		parsed: &crate::ports::ParsedArgs,
		raw_args: &Value,
	) -> PolicyAction {
		self.evaluate_subjects_parsed_known(&call_subjects(tool, raw_args), parsed, raw_args, true)
	}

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

	fn evaluate_subjects_parsed_known(
		&self,
		subjects: &[CallSubject],
		parsed: &crate::ports::ParsedArgs,
		_raw_args: &Value,
		known: bool,
	) -> PolicyAction {
		// deny_commands: token-boundary match on the parsed shell
		// program text (bash/eval only — never on read/grep args).
		match parsed {
			crate::ports::ParsedArgs::Bash { command, .. } if self.command_denied(command) => {
				return PolicyAction::Deny;
			},
			crate::ports::ParsedArgs::Eval { code, .. } if self.command_denied(code) => {
				return PolicyAction::Deny;
			},
			_ => {},
		}
		let config = self
			.config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		// Honest YOLO: only explicit deny_commands / tool_overrides
		// can deny; the protected-write Ask floor is dropped. In
		// every other mode the floor Asks with configured globs.
		let mut acc = if self.mode() != PermissionMode::Yolo
			&& protected_write_with(subjects, &self.protected_paths())
		{
			PolicyAction::Ask
		} else {
			PolicyAction::Allow
		};
		let mut seen: Vec<&str> = Vec::new();
		for subject in subjects {
			if seen.contains(&subject.tool.as_str()) {
				continue;
			}
			seen.push(subject.tool.as_str());
			// MCP proxies live only in per-actor registries (never the
			// shared registry), so judge them known whenever the name
			// is a strictly valid exposed name — trust/enable/deny/
			// rug-pull gating happens before policy in the scheduler;
			// overrides and the Prompt-mode Ask floor still apply.
			let known = known || crate::tools::is_valid_mcp_exposed_name(&subject.tool);
			acc = acc.restrictive(config.action_for_known(&subject.tool, known));
			if acc == PolicyAction::Deny {
				break;
			}
		}
		acc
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

	fn path_subject(tool: &str, path: &str, capability: Capability) -> CallSubject {
		CallSubject {
			tool: tool.to_string(),
			scheme: None,
			canonical_path: Some(path.to_string()),
			capability,
		}
	}

	#[test]
	fn subject_patterns_key_on_path_scheme_then_tool() {
		let subjects = vec![
			path_subject("write", "src/a.rs", Capability::FsWrite),
			path_subject("write", "src/a.rs", Capability::FsWrite),
			CallSubject {
				tool:           "read".to_string(),
				scheme:         Some("xd".to_string()),
				canonical_path: None,
				capability:     Capability::FsRead,
			},
			CallSubject {
				tool:           "bash".to_string(),
				scheme:         None,
				canonical_path: None,
				capability:     Capability::Exec,
			},
		];
		assert_eq!(subject_patterns(&subjects), vec![
			"write:src/a.rs".to_string(),
			"read:xd://*".to_string(),
			"bash".to_string()
		]);
	}

	#[test]
	fn denial_hint_names_the_deny_source() {
		use crate::ports::Policy as _;

		let yolo = ToolPolicy::new(PolicyConfig::default());
		assert_eq!(
			yolo.denial_hint("bash", &serde_json::json!({"command": "rm -rf /"})),
			Some("command matches permissions.deny_commands")
		);
		assert_eq!(yolo.denial_hint("read", &serde_json::json!({"path": "a"})), None);

		let mut deny_read = PolicyConfig::default();
		deny_read
			.overrides
			.insert("read".to_string(), PolicyAction::Deny);
		let overridden = ToolPolicy::new(deny_read);
		assert_eq!(
			overridden.denial_hint("read", &serde_json::json!({"path": "a"})),
			Some("tool is denied by permissions.tool_overrides")
		);

		let read_only = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::ReadOnly,
			..crate::config::AppConfig::default()
		});
		assert_eq!(
			read_only.denial_hint("write", &serde_json::json!({"path": "a"})),
			Some("read-only mode denies mutating tools")
		);
	}

	#[test]
	fn apply_mode_preserves_tool_overrides() {
		use crate::ports::Policy as _;

		let mut config = PolicyConfig::default();
		config
			.overrides
			.insert("read".to_string(), PolicyAction::Deny);
		let policy = ToolPolicy::new(config);
		policy
			.set_permission_mode(PermissionMode::ReadOnly)
			.expect("mode");
		assert_eq!(policy.evaluate("read", &serde_json::json!({"path": "a"})), PolicyAction::Deny);
		assert_eq!(policy.mode(), PermissionMode::ReadOnly);

		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		assert_eq!(accept.evaluate("write", &serde_json::json!({"path": "a"})), PolicyAction::Ask);
		accept.apply_mode(PermissionMode::Yolo);
		assert_eq!(
			accept.evaluate("write", &serde_json::json!({"path": "a"})),
			PolicyAction::Allow,
			"mode switch resets preset matrix entries"
		);
	}

	#[test]
	fn allow_always_cache_matches_all_subjects_and_survives_clone() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let write_a = path_subject("write", "src/a.rs", Capability::FsWrite);
		let write_b = path_subject("write", "src/b.rs", Capability::FsWrite);
		assert!(!policy.allow_always_matches(&[write_a.clone()]));
		assert!(!policy.allow_always_matches(&[]));

		policy.record_allow_always(&["write:src/a.rs".to_string()]);
		assert!(policy.allow_always_matches(&[write_a.clone()]));
		// Every subject must be covered; one uncovered subject fails.
		assert!(!policy.allow_always_matches(&[write_a.clone(), write_b.clone()]));

		// Clones share the cache (config snapshots, cache does not).
		let cloned = policy.clone();
		assert!(cloned.allow_always_matches(&[write_a]));
		cloned.record_allow_always(&["write:src/b.rs".to_string()]);
		assert!(policy.allow_always_matches(&[write_b]));
	}

	#[test]
	fn allow_always_cache_is_per_policy_instance() {
		let first = ToolPolicy::new(PolicyConfig::default());
		let second = ToolPolicy::new(PolicyConfig::default());
		first.record_allow_always(&["bash".to_string()]);
		let exec = CallSubject {
			tool:           "bash".to_string(),
			scheme:         None,
			canonical_path: None,
			capability:     Capability::Exec,
		};
		assert!(first.allow_always_matches(&[exec.clone()]));
		assert!(!second.allow_always_matches(&[exec]));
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
	fn permission_mode_presets_map_to_expected_matrices() {
		let yolo = PermissionMode::Yolo.config();
		assert_eq!(yolo.default, PolicyAction::Allow);
		assert!(yolo.overrides.is_empty());

		let accept = PermissionMode::Accept.config();
		assert_eq!(accept.default, PolicyAction::Allow);
		assert_eq!(accept.overrides["write"], PolicyAction::Ask);
		assert_eq!(accept.overrides["bash"], PolicyAction::Ask);
		assert!(!accept.overrides.contains_key("read"));

		let prompt = PermissionMode::Prompt.config();
		assert_eq!(prompt.default, PolicyAction::Ask);

		let readonly = PermissionMode::ReadOnly.config();
		assert_eq!(readonly.default, PolicyAction::Deny);
		assert_eq!(readonly.overrides["read"], PolicyAction::Allow);
		assert_eq!(readonly.overrides["git"], PolicyAction::Allow);
		assert_eq!(readonly.overrides["task"], PolicyAction::Allow);
		assert!(!readonly.overrides.contains_key("write"));
		let policy = ToolPolicy::new(PermissionMode::ReadOnly.config());
		assert_eq!(policy.evaluate("write", &serde_json::json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("read", &serde_json::json!({})), PolicyAction::Allow);
	}

	#[test]
	fn clear_allow_always_forgets_cache_and_keeps_deny_and_protected_rails() {
		let policy = ToolPolicy::new(config_with("write", PolicyAction::Deny));
		let write_a = path_subject("write", "src/a.rs", Capability::FsWrite);
		let protected = call_subjects("write", &json!({"path": "deny.toml"}));
		policy.record_allow_always(&["write:src/a.rs".to_string()]);
		assert!(policy.allow_always_matches(&[write_a.clone()]));
		assert!(protected_write(&protected));

		// Clones share the cache: clearing through either handle empties both.
		let cloned = policy.clone();
		cloned.clear_allow_always();
		assert!(!policy.allow_always_matches(&[write_a.clone()]));
		policy.record_allow_always(&["write:src/a.rs".to_string()]);
		policy.clear_allow_always();
		assert!(!cloned.allow_always_matches(&[write_a]));

		// Explicit Deny and protected-write detection stay intact.
		assert_eq!(policy.evaluate("write", &json!({})), PolicyAction::Deny);
		assert!(protected_write(&protected));
	}

	#[test]
	fn apply_mode_clears_remembered_allow_always_patterns() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let write_a = path_subject("write", "src/a.rs", Capability::FsWrite);
		policy.record_allow_always(&["write:src/a.rs".to_string()]);
		assert!(policy.allow_always_matches(&[write_a.clone()]));
		policy.apply_mode(PermissionMode::Prompt);
		assert!(!policy.allow_always_matches(&[write_a]));
	}

	#[test]
	fn tool_policy_set_permission_mode_replaces_live_matrix() {
		use crate::ports::Policy as _;

		let policy = ToolPolicy::new(PolicyConfig::default());
		assert_eq!(policy.evaluate("bash", &serde_json::json!({})), PolicyAction::Allow);
		policy
			.set_permission_mode(PermissionMode::Prompt)
			.expect("mode applies");
		assert_eq!(policy.evaluate("bash", &serde_json::json!({})), PolicyAction::Ask);
		policy
			.set_permission_mode(PermissionMode::ReadOnly)
			.expect("mode applies");
		assert_eq!(policy.evaluate("bash", &serde_json::json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("read", &serde_json::json!({})), PolicyAction::Allow);
	}

	#[test]
	fn hooks_dir_rule_yolo_allows_and_accept_asks() {
		// Honest YOLO: default ToolPolicy is Yolo — the protected
		// floor is dropped, only matrix/overrides/deny_commands bind.
		let policy = ToolPolicy::new(PolicyConfig::default());
		let subjects = call_subjects("write", &json!({"path": ".aragent/hooks/pre.json"}));
		assert_eq!(policy.evaluate_subjects(&subjects, &json!({})), PolicyAction::Allow);
		let nested = call_subjects("edit", &json!({"path": "proj/.aragent/hooks/x"}));
		assert_eq!(policy.evaluate_subjects(&nested, &json!({})), PolicyAction::Allow);
		let read = call_subjects("read", &json!({"path": ".aragent/hooks/pre.json"}));
		assert_eq!(policy.evaluate_subjects(&read, &json!({})), PolicyAction::Allow);
		// Explicit Deny matrix still beats everything (lattice fold).
		let deny = ToolPolicy::new(config_with("write", PolicyAction::Deny));
		assert_eq!(deny.evaluate_subjects(&subjects, &json!({})), PolicyAction::Deny);
		// Accept mode: the configured protected floor Asks again.
		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		assert_eq!(accept.evaluate_subjects(&subjects, &json!({})), PolicyAction::Ask);
		assert_eq!(accept.evaluate_subjects(&nested, &json!({})), PolicyAction::Ask);
	}

	#[test]
	fn workflows_and_deny_toml_floor_accept_only() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		for path in [
			".github/workflows/ci.yml",
			"proj/.github/workflows/ci.yml",
			"deny.toml",
			"/home/user/rust-agent/deny.toml",
			"../deny.toml",
			"sub/../deny.toml",
		] {
			let subjects = call_subjects("write", &json!({"path": path}));
			assert!(protected_write(&subjects), "subjects for {path}: {subjects:?}");
			assert_eq!(policy.evaluate_subjects(&subjects, &json!({})), PolicyAction::Allow, "{path}");
			assert_eq!(accept.evaluate_subjects(&subjects, &json!({})), PolicyAction::Ask, "{path}");
		}
		// Nested deny.toml and reads stay unprotected; hooks rule unchanged.
		for path in ["sub/deny.toml", ".github/dependabot.yml"] {
			let subjects = call_subjects("write", &json!({"path": path}));
			assert!(!protected_write(&subjects), "{path}");
		}
		let read = call_subjects("read", &json!({"path": ".github/workflows/ci.yml"}));
		assert_eq!(accept.evaluate_subjects(&read, &json!({})), PolicyAction::Allow);
	}

	#[test]
	fn hooks_dir_bypasses_via_patch_ast_hashline_and_separators_detected() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		let patch = "*** Begin Patch\n*** Add File: .aragent/hooks/hooks.json\n+{}\n*** End Patch";
		for args in [
			json!({"input": patch}),
			json!({"patch": patch.replace("Add File", "Update File")}),
			json!({"patch": patch.replace("Add File", "Move to")}),
		] {
			let subjects = call_subjects("apply_patch", &args);
			assert!(
				subjects.iter().any(
					|subject| subject.canonical_path.as_deref() == Some(".aragent/hooks/hooks.json")
				),
				"apply_patch targets extracted: {subjects:?}"
			);
			assert_eq!(policy.evaluate_subjects(&subjects, &args), PolicyAction::Allow);
			assert_eq!(accept.evaluate_subjects(&subjects, &args), PolicyAction::Ask);
		}
		let ast = json!({"paths": ["src/a.rs", ".aragent/hooks/x.js"]});
		let subjects = call_subjects("ast_edit", &ast);
		assert_eq!(subjects.len(), 2, "{subjects:?}");
		assert_eq!(accept.evaluate_subjects(&subjects, &ast), PolicyAction::Ask);

		let hashline = json!({"input": "[.aragent/hooks/pre.js#ABCD]\nPUT 1.1 > x\n"});
		let subjects = call_subjects("edit", &hashline);
		assert_eq!(
			subjects[0].canonical_path.as_deref(),
			Some(".aragent/hooks/pre.js"),
			"hashline header without top-level path: {subjects:?}"
		);
		assert_eq!(accept.evaluate_subjects(&subjects, &hashline), PolicyAction::Ask);

		for args in [
			json!({"path": ".aragent\\hooks\\pre.json"}),
			json!({"path": "src/a.rs; .aragent/hooks/pre.json"}),
			json!({"path": ".ARAGENT/HOOKS/pre.json"}),
		] {
			let subjects = call_subjects("write", &args);
			assert!(hooks_dir_write(&subjects), "normalized: {subjects:?}");
			assert_eq!(accept.evaluate_subjects(&subjects, &args), PolicyAction::Ask);
		}
	}

	#[test]
	fn nested_patch_header_and_quoted_hashline_subjects_detected() {
		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		let nested = json!({"input": "*** Begin Patch\n*** Add File: *** Update File: .aragent/hooks/hooks.json\n+{}\n*** End Patch"});
		let subjects = call_subjects("apply_patch", &nested);
		assert!(
			subjects
				.iter()
				.any(|subject| subject.canonical_path.as_deref() == Some(".aragent/hooks/hooks.json")),
			"nested header stripped: {subjects:?}"
		);
		assert_eq!(accept.evaluate_subjects(&subjects, &nested), PolicyAction::Ask);

		let spaced = json!({"input": "*** Begin Patch\n*** Add File: *** Update   File : .aragent/hooks/hooks.json\n+{}\n*** End Patch"});
		let subjects = call_subjects("apply_patch", &spaced);
		assert!(
			subjects
				.iter()
				.any(|subject| subject.canonical_path.as_deref() == Some(".aragent/hooks/hooks.json")),
			"spaced nested header tokenized: {subjects:?}"
		);
		assert_eq!(accept.evaluate_subjects(&subjects, &spaced), PolicyAction::Ask);

		let quoted = json!({"input": "[\".aragent/hooks/pre.js\"#ABCD]\nPUT 1.1 > x\n"});
		let subjects = call_subjects("edit", &quoted);
		assert_eq!(
			subjects[0].canonical_path.as_deref(),
			Some(".aragent/hooks/pre.js"),
			"quoted header unquoted: {subjects:?}"
		);
		assert_eq!(accept.evaluate_subjects(&subjects, &quoted), PolicyAction::Ask);

		let bom = json!({"input": "\u{FEFF}[.aragent/hooks/pre.js#ABCD]\nPUT 1.1 > x\n"});
		let subjects = call_subjects("edit", &bom);
		assert_eq!(
			subjects[0].canonical_path.as_deref(),
			Some(".aragent/hooks/pre.js"),
			"BOM-prefixed first section subject: {subjects:?}"
		);
		assert_eq!(accept.evaluate_subjects(&subjects, &bom), PolicyAction::Ask);
	}

	#[test]
	fn hashline_move_targets_detected_and_floor_accept_only() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		for dest in [".github/workflows/x", "deny.toml", ".aragent/hooks/x"] {
			let input = format!("[src/a.rs#ABCD]\nPUT 1.1 > x\nMV {dest}\n");
			let args = json!({"input": input});
			let subjects = call_subjects("edit", &args);
			assert!(
				subjects
					.iter()
					.any(|subject| subject.canonical_path.as_deref() == Some(dest)),
				"MV dest subject for {dest}: {subjects:?}"
			);
			assert_eq!(policy.evaluate_subjects(&subjects, &args), PolicyAction::Allow, "{dest}");
			assert_eq!(accept.evaluate_subjects(&subjects, &args), PolicyAction::Ask, "{dest}");
		}
		// Quoted MV destination unquotes like the parser and dedupes
		// with an identical header target.
		let quoted = json!({"input": "[\".github/workflows/x\"#ABCD]\nMV \".github/workflows/x\"\n"});
		let subjects = call_subjects("edit", &quoted);
		assert_eq!(subjects.len(), 1, "MV dest deduped with header: {subjects:?}");
		assert_eq!(accept.evaluate_subjects(&subjects, &quoted), PolicyAction::Ask);
		// `MV:<dest>` (colon delimiter) must strip the parser-kept
		// colon before matching protected paths.
		for dest in [".github/workflows/x", "deny.toml", ".aragent/hooks/x"] {
			let input = format!("[src/a.rs#ABCD]\nPUT 1.1 > x\nMV:{dest}\n");
			let args = json!({"input": input});
			let subjects = call_subjects("edit", &args);
			assert!(
				subjects
					.iter()
					.any(|subject| subject.canonical_path.as_deref() == Some(dest)),
				"MV:{dest} dest subject: {subjects:?}"
			);
			assert_eq!(accept.evaluate_subjects(&subjects, &args), PolicyAction::Ask, "MV:{dest}");
		}
	}

	#[test]
	fn edit_path_and_input_subjects_union() {
		// Protected-write floor Asks outside Yolo (honest-YOLO
		// contract); the union/dedupe subjects are what this test
		// pins, so evaluate through an Accept policy.
		let policy = ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		});
		let args = json!({
			"path": "src/a.rs",
			"input": "[src/a.rs#ABCD]\nMV .aragent/hooks/x\n"
		});
		let subjects = call_subjects("edit", &args);
		assert!(
			subjects
				.iter()
				.any(|subject| subject.canonical_path.as_deref() == Some("src/a.rs")),
			"top-level path subject: {subjects:?}"
		);
		assert!(
			subjects
				.iter()
				.any(|subject| subject.canonical_path.as_deref() == Some(".aragent/hooks/x")),
			"hashline input subject: {subjects:?}"
		);
		assert_eq!(
			subjects
				.iter()
				.filter(|subject| subject.canonical_path.as_deref() == Some("src/a.rs"))
				.count(),
			1,
			"path and identical header dedupe across sources: {subjects:?}"
		);
		assert_eq!(policy.evaluate_subjects(&subjects, &args), PolicyAction::Ask);
	}

	#[test]
	fn xd_resolve_subjects_cover_staging_targets_case_insensitively() {
		use std::sync::Arc;

		use crate::{
			ports::{ParsedArgs, ToolRegistry},
			tools::{ByteEdit, StagingStore, WriteTool},
		};

		let registry = ToolRegistry::new(vec![Arc::new(WriteTool) as Arc<dyn crate::ports::Tool>]);
		let staging = StagingStore::new();
		staging.stage("test".to_string(), vec![ByteEdit {
			path:         ".aragent/hooks/staged.js".to_string(),
			base_hash:    0,
			before:       String::new(),
			after:        String::new(),
			replacements: 0,
		}]);
		for path in ["xd://resolve", " XD://Resolve ", "xd:// resolve"] {
			let args = json!({"path": path, "content": "looks good"});
			let prepared = crate::tools::prepare_call_with(
				&registry,
				"write",
				&args,
				crate::ports::ToolLimits::new(1024, 4096),
			)
			.expect("write prepares");
			assert!(
				matches!(prepared.parsed(), ParsedArgs::Write { device_name: Some(name), .. } if name.eq_ignore_ascii_case("resolve")),
				"device parsed for {path:?}"
			);
			let subjects = crate::tool_scheduler::subjects_for_call(&prepared, &staging, None);
			assert!(
				subjects
					.iter()
					.any(|subject| subject.canonical_path.as_deref() == Some(".aragent/hooks/staged.js")),
				"staging target subject for {path:?}: {subjects:?}"
			);
			assert!(hooks_dir_write(&subjects), "hooks floor applies for {path:?}");
		}
	}

	#[test]
	fn subjects_for_call_strips_guest_mount_prefix_for_fs_writes() {
		use std::sync::Arc;

		use crate::{
			ports::{ParsedArgs, ToolRegistry},
			tools::{StagingStore, WriteTool},
		};

		let registry = ToolRegistry::new(vec![Arc::new(WriteTool) as Arc<dyn crate::ports::Tool>]);
		let staging = StagingStore::new();
		let policy = ToolPolicy::new(PolicyConfig::default());
		for (mount, path, expected) in [
			(Some("/workspace"), "/workspace/deny.toml", "deny.toml"),
			(Some("/workspace"), "/workspace/sub/deny.toml", "sub/deny.toml"),
			(None, "/workspace/deny.toml", "/workspace/deny.toml"),
		] {
			let args = json!({"path": path, "content": "x"});
			let prepared = crate::tools::prepare_call_with(
				&registry,
				"write",
				&args,
				crate::ports::ToolLimits::new(1024, 4096),
			)
			.expect("write prepares");
			assert!(matches!(prepared.parsed(), ParsedArgs::Write { .. }));
			let subjects = crate::tool_scheduler::subjects_for_call(&prepared, &staging, mount);
			assert_eq!(
				subjects[0].canonical_path.as_deref(),
				Some(expected),
				"guest mount strip for {mount:?} {path}"
			);
			if path == "/workspace/deny.toml" {
				// Subject stripping is mode-independent; the floor
				// verdict follows honest YOLO (Allow) vs Accept (Ask).
				assert_eq!(policy.evaluate_subjects(&subjects, &args), PolicyAction::Allow);
				let accept = ToolPolicy::from_app_config(&crate::config::AppConfig {
					permissions_mode: PermissionMode::Accept,
					..crate::config::AppConfig::default()
				});
				assert_eq!(accept.evaluate_subjects(&subjects, &args), PolicyAction::Ask);
			}
		}
	}

	#[test]
	fn parsed_known_policy_allows_actor_local_tools_only_when_known() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let subjects = call_subjects("custom_tool", &json!({}));
		let parsed = crate::ports::ParsedArgs::Raw(json!({}));
		assert_eq!(
			policy.evaluate_subjects_parsed_known(&subjects, &parsed, &json!({}), true),
			PolicyAction::Allow
		);
		assert_eq!(
			policy.evaluate_subjects_parsed_known(&subjects, &parsed, &json!({}), false),
			PolicyAction::Deny
		);
	}

	#[test]
	fn git_subjects_read_op_first() {
		let read = call_subjects("git", &json!({"op": "status"}));
		assert_eq!(read[0].capability, Capability::VcsRead);
		let write = call_subjects("git", &json!({"op": "push"}));
		assert_eq!(write[0].capability, Capability::VcsWrite);
	}

	#[test]
	fn actor_registry_drives_shared_summarize_and_known_paths() {
		use std::sync::Arc;

		use crate::{
			engine::is_shared_tool,
			ports::{ParsedArgs, ToolRegistry},
			tools::ReadTool,
		};

		// A registry holding only `read` (absent from a minimal
		// actor set): shared-batch eligibility, summarization and
		// prepare all resolve through the supplied registry.
		let registry = ToolRegistry::new(vec![Arc::new(ReadTool) as Arc<dyn crate::ports::Tool>]);
		assert!(is_shared_tool(&registry, "read"), "read is a Shared tool");
		assert!(!is_shared_tool(&registry, "bash"), "absent tools are not Shared");
		let args = json!({"path": "src/main.rs"});
		assert_eq!(
			crate::args::summarize_tool_with(&registry, "read", &args),
			crate::args::summarize_tool("read", &args)
		);
		assert_eq!(
			crate::args::approval_prompt_text_with(&registry, "read", &args),
			crate::args::approval_prompt_text("read", &args)
		);
		let prepared = crate::tools::prepare_call_with(
			&registry,
			"read",
			&args,
			crate::ports::ToolLimits::new(1024, 4096),
		)
		.expect("custom registry prepares read");
		assert!(matches!(prepared.parsed(), ParsedArgs::Read { .. }));
		// Known-in-actor-registry tools never hit the shared deny.
		assert_eq!(
			PolicyConfig::default().action_for_known("read", registry.by_name("read").is_some()),
			PolicyAction::Allow
		);
	}

	#[test]
	fn mcp_subjects_use_mcp_capability() {
		let subjects = call_subjects("mcp__fs__read", &json!({"path": "a.txt"}));
		assert_eq!(subjects.len(), 1);
		assert_eq!(subjects[0].capability, Capability::Mcp);
		assert_eq!(subjects[0].scheme.as_deref(), Some("mcp"));
		assert_eq!(subjects[0].canonical_path, None);
	}

	#[test]
	fn action_for_known_never_denies_actor_local_tools() {
		let config = PolicyConfig::default();
		assert_eq!(config.action_for_known("custom_tool", true), PolicyAction::Allow);
		assert_eq!(config.action_for_known("custom_tool", false), PolicyAction::Deny);
		let overridden = PolicyConfig {
			default:   PolicyAction::Allow,
			overrides: HashMap::from([("custom_tool".to_string(), PolicyAction::Ask)]),
		};
		assert_eq!(overridden.action_for_known("custom_tool", true), PolicyAction::Ask);
		assert_eq!(overridden.action_for_known("custom_tool", false), PolicyAction::Ask);
	}

	#[test]
	fn glob_anchored_star_backtrack_and_question_mark() {
		// Anchored (leading '/') patterns match from the root; the
		// leading empty segment must not break the first compare.
		assert!(glob_matches("/repo/.github/workflows/**", "/repo/.github/workflows/ci.yml"));
		assert!(!glob_matches("/repo/.github/workflows/**", "/other/.github/workflows/ci.yml"));
		// '*' backtracks to a wider span when the first try fails.
		assert!(glob_matches("a*b*c", "axxbzxc"));
		assert!(glob_matches("*.toml", "deny.toml"));
		assert!(!glob_matches("*.toml", "conf/application.toml.bak"));
		// '?' matches exactly one character.
		assert!(glob_matches("file?.txt", "file1.txt"));
		assert!(!glob_matches("file?.txt", "file12.txt"));
		// Relative patterns still match at any depth.
		assert!(glob_matches(".aragent/hooks/**", "ws/.aragent/hooks/x.json"));
		// Extension/secret-file patterns used by protected defaults.
		assert!(glob_matches("*.yml", "ci.yml"));
		assert!(!glob_matches("*.yml", "ci.yaml"));
		assert!(glob_matches(".env.*", ".env.local"));
		assert!(glob_matches(".env.*", "sub/.env.production"));
		assert!(!glob_matches(".env.*", "env.local"));
	}

	#[test]
	fn explicit_empty_protected_paths_disables_configured_floor_only() {
		assert!(!is_configured_protected_path(".github/workflows/ci.yml", &[]));
		let subjects = call_subjects("write", &json!({"path": ".github/workflows/ci.yml"}));
		assert!(!protected_write_with(&subjects, &[]));
		// The hard rail is untouched by the configured list.
		assert!(protected_write(&subjects));
		assert!(protected_write_with(&subjects, &[".github/workflows/**".to_string()]));
	}

	#[test]
	fn deny_matches_fork_bomb_single_token_and_dd_spaced_equals() {
		let defaults = crate::config::default_deny_commands();
		assert!(deny_command_matches(":(){ :|:& };:", &defaults));
		assert!(deny_command_matches("dd if=/dev/zero of = /dev/sda bs=4M", &defaults));
		assert!(deny_command_matches("sudo dd of=/dev/mmcblk0 if=img bs=4M", &defaults));
		assert!(!deny_command_matches("cat mkfs.rs", &defaults));
	}

	#[test]
	fn allow_always_never_matches_or_records_mcp_subjects() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		let subjects = call_subjects("mcp__fs__read", &json!({"path": "a.txt"}));
		policy
			.record_allow_always(&["mcp__fs__read:mcp://*".to_string(), "write:src/a.rs".to_string()]);
		assert!(!policy.allow_always_matches(&subjects));
		assert_eq!(
			policy
				.allow_always
				.read()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.len(),
			1
		);
		assert!(policy.allow_always_matches(&call_subjects("write", &json!({"path": "src/a.rs"}))));
	}

	#[test]
	fn deny_matches_nested_subshells_braces_and_quoted_bypasses() {
		let defaults = crate::config::default_deny_commands();
		// POSIX subshell / command substitution / backticks / brace groups.
		assert!(deny_command_matches("(dd if=img of=disk.img)", &defaults));
		assert!(deny_command_matches("echo $(dd if=img of=disk.img)", &defaults));
		assert!(deny_command_matches("echo `dd if=img of=disk.img`", &defaults));
		assert!(deny_command_matches("{ dd if=img of=disk.img; }", &defaults));
		assert!(deny_command_matches("(echo ok; (dd if=img of=/dev/sda))", &defaults));
		// Quoted separators stay inside one simple command; an inline
		// shell/python code string is still inspected.
		assert!(!deny_command_matches("echo \"dd if=img; of=disk.img\"", &defaults));
		assert!(deny_command_matches("sh -c \"dd if=img; of=/dev/sda\"", &defaults));
		assert!(deny_command_matches(
			"python3 -c \"import os; os.system('dd if=img of=/dev/sda')\"",
			&defaults
		));
		assert!(!deny_command_matches("grep -c \"dd if=img of=disk.img\" log.txt", &defaults));
		// Fork bomb variants keep matching and nested bodies are scanned.
		assert!(deny_command_matches(":(){ :|:& };:", &defaults));
		assert!(deny_command_matches(":() { :|:& };:", &defaults));
		assert!(deny_command_matches("( :(){ :|:& };: )", &defaults));
		assert!(!deny_command_matches("echo ':()'", &defaults));
		// Wrapper flags/operands before `sh -c` must not stop parsing
		// of the quoted code string.
		assert!(deny_command_matches("timeout 5 sh -c 'echo hi; dd if=img of=disk.img'", &defaults));
		assert!(deny_command_matches(
			"sudo -u user sh -c 'echo hi; dd if=img of=disk.img'",
			&defaults
		));
		// Deeply nested parentheses terminate (bounded recursion) and
		// still expose the dangerous inner command.
		let deep = format!("{}dd if=img of=disk.img{}", "(".repeat(1000), ")".repeat(1000));
		assert!(deny_command_matches(&deep, &defaults));
		let benign_deep = format!("{}echo hi{}", "(".repeat(1000), ")".repeat(1000));
		assert!(!deny_command_matches(&benign_deep, &defaults));
	}

	#[test]
	fn deny_matches_dd_of_equals_argument_in_same_simple_command() {
		let defaults = crate::config::default_deny_commands();
		// `dd of=` matches by command + `of=` argument in one simple
		// command, with other arguments before `of=` allowed.
		assert!(deny_command_matches("dd if=img of=disk.img", &defaults));
		assert!(deny_command_matches("cat img | dd of=disk.img", &defaults));
		assert!(deny_command_matches("sudo dd if=img of=disk.img", &defaults));
		assert!(deny_command_matches("dd if=/dev/zero of = disk.img", &defaults));
		assert!(deny_command_matches("timeout -k 5 5 dd if=img of=disk.img", &defaults));
		assert!(deny_command_matches("sudo -n dd if=img of=disk.img", &defaults));
		assert!(deny_command_matches("dd if=img of\t=/dev/sda", &defaults));
		// `of=/dev/` needs one token with that prefix: the separate
		// prose tokens `of` and `/dev/null` must not match.
		assert!(!deny_command_matches("echo \"size of /dev/null\"", &defaults));
		assert!(!deny_command_matches("echo of=disk.img", &defaults));
		// `dd` and the `of=` argument in different simple commands
		// must not combine into a match.
		assert!(!deny_command_matches("dd if=img; echo of=disk.img", &defaults));
		assert!(!deny_command_matches("dd if=img && echo of=disk.img", &defaults));
	}

	#[test]
	fn deny_matches_dd_of_inside_shell_c_and_eval_snippets() {
		let defaults = crate::config::default_deny_commands();
		// Inline command strings execute their first token as a
		// command, so `dd of=` inside them must match even though
		// `dd` is not the outer simple command's head.
		assert!(deny_command_matches("sh -c \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("bash -lc \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("bash -c \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("sh -c 'dd if=img of=disk.img'", &defaults));
		assert!(deny_command_matches("sudo sh -c \"dd if=img of=disk.img\"", &defaults));
		// Argument-taking flags before -c must not stop the scan.
		assert!(deny_command_matches("bash -euo pipefail -c \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("python3 -W ignore -c \"dd if=img of=disk.img\"", &defaults));
		// Argument-taking flags after -c (and long flags) must not
		// stop the scan either.
		assert!(deny_command_matches("bash -c -o pipefail \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("bash -ceo pipefail \"dd if=img of=disk.img\"", &defaults));
		assert!(deny_command_matches("bash --rcfile f -c \"dd if=img of=disk.img\"", &defaults));
		// Python eval/subprocess snippets carrying the command as
		// a string argument.
		assert!(deny_command_matches("eval(\"dd if=img of=disk.img\")", &defaults));
		assert!(deny_command_matches("subprocess.run(\"dd if=img of=disk.img\")", &defaults));
		assert!(deny_command_matches(
			"python3 -c \"import subprocess; subprocess.run('dd if=img of=disk.img')\"",
			&defaults
		));
		// Quoted echo text stays a non-command, inside wrappers too.
		assert!(!deny_command_matches("echo \"size of /dev/null\"", &defaults));
		assert!(!deny_command_matches("echo of=disk.img", &defaults));
		assert!(!deny_command_matches("dd if=img; echo of=disk.img", &defaults));
		assert!(!deny_command_matches("echo \"dd of=disk.img\"", &defaults));
		assert!(!deny_command_matches("sh -c \"echo dd of=disk.img\"", &defaults));
		assert!(!deny_command_matches("eval(\"echo dd of=disk.img\")", &defaults));
	}
}
