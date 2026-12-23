//! Prompt resolution from files.
//!
//! System / append precedence (CLI first):
//! `--system-prompt` > `<cwd>/.aragent/SYSTEM.md` > `<cwd>/.omp/SYSTEM.md`
//! > `~/.aragent/agent/SYSTEM.md` > legacy `~/.omp/agent/SYSTEM.md`
//! > `share/aragent/system-prompt.md` > bundled default.
//! `APPEND_SYSTEM.md` is additive on the same roots.
//!
//! Personality: `.aragent/PERSONALITY.md` > `.omp/PERSONALITY.md` >
//! `agent_dir/PERSONALITY.md` > bundled preset (`default`/`friendly`/`pragmatic`).
//!
//! `AGENTS.md` is discovered along `cwd` ancestors (filesystem root → cwd,
//! closer files last). `CLAUDE.md`/`GEMINI.md` are NOT auto-loaded.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{Result, dirs};

/// Bundled default system prompt, used when no CLI or file prompt exists.
const DEFAULT_SYSTEM_PROMPT: &str = include_str!("../prompts/system-prompt.md");

const PERSONALITY_DEFAULT: &str = include_str!("../prompts/personalities/default.md");
const PERSONALITY_FRIENDLY: &str = include_str!("../prompts/personalities/friendly.md");
const PERSONALITY_PRAGMATIC: &str = include_str!("../prompts/personalities/pragmatic.md");

/// Bundled personality presets keyed by setting name (OMP `PERSONALITY_SPECS`).
pub const PERSONALITY_SPECS: &[(&str, &str)] = &[
	("default", PERSONALITY_DEFAULT),
	("friendly", PERSONALITY_FRIENDLY),
	("pragmatic", PERSONALITY_PRAGMATIC),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextFile {
	pub path: PathBuf,
	pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompts {
	/// Fully resolved system prompt, if any source provided one.
	pub system: Option<String>,
	/// Additive append-system prompt.
	pub append: Option<String>,
	/// Resolved personality text (file override or preset).
	pub personality: Option<String>,
	/// `PERSONALITY.md` / `RULES.md` / `AGENTS.md` contents, project first.
	pub files: Vec<ContextFile>,
}

/// Structured prompt blocks for Wave 2 runtime assembly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptAssembly {
	pub base_system: String,
	pub append_system: Option<String>,
	pub personality: Option<String>,
	pub context_files: Vec<ContextFile>,
}

/// CLI prompt input: a literal when it contains a newline, otherwise file
/// contents when readable, otherwise the literal string.
#[must_use]
pub fn resolve_input(input: &str) -> String {
	resolve_input_within(input, None)
}

/// [`resolve_input`] with a trust boundary for `@path` includes.
///
/// Interactive prompt input passes `None` (unrestricted). Project-configured
/// `systemPrompt` / `appendSystemPrompt` values pass the workspace root so a
/// repository-supplied prompt cannot read files outside the project.
#[must_use]
pub fn resolve_input_within(input: &str, allowed_root: Option<&Path>) -> String {
	if input.contains('\n') {
		let mut stack = Vec::new();
		return expand_at_imports(input, Path::new("."), 0, &mut stack, allowed_root);
	}
	// A bounded caller resolves a relative candidate against its trust root and
	// must never read outside it: `systemPrompt: "../secret.txt"` is literal
	// text, not a file read, so a project config cannot exfiltrate files.
	let candidate = match allowed_root {
		Some(root) if Path::new(input).is_relative() => root.join(input),
		_ => PathBuf::from(input),
	};
	let readable = allowed_root.is_none_or(|root| import_within_root(&candidate, root));
	if readable && let Ok(content) = fs::read_to_string(&candidate) {
		let base = candidate.parent().unwrap_or_else(|| Path::new("."));
		// Seed the stack with the source file so a file that includes itself
		// (directly or through a cycle) terminates immediately.
		let mut stack = vec![candidate.clone()];
		return expand_at_imports(&content, base, 0, &mut stack, allowed_root);
	}
	let mut stack = Vec::new();
	expand_at_imports(input, Path::new("."), 0, &mut stack, allowed_root)
}

/// Maximum include depth for `@path` imports (donor `at-imports.ts`).
const MAX_AT_IMPORT_DEPTH: usize = 5;

/// Expand line-level `@path` includes in a prompt body.
///
/// A line whose first non-space token is `@path` (and `path` resolves to a
/// readable file) is replaced by that file's contents, recursively. Fenced code
/// blocks are preserved verbatim, unreadable tokens stay untouched verbatim,
/// depth is capped, and a file already on the include stack is skipped so a
/// cycle cannot hang the loader.
fn expand_at_imports(
	text: &str,
	base: &Path,
	depth: usize,
	stack: &mut Vec<PathBuf>,
	allowed_root: Option<&Path>,
) -> String {
	if depth >= MAX_AT_IMPORT_DEPTH {
		return text.to_string();
	}
	let mut out = String::with_capacity(text.len());
	let mut fence: Option<Fence> = None;
	for (index, line) in text.split('\n').enumerate() {
		if index > 0 {
			out.push('\n');
		}
		if let Some(opening) = Fence::toggle(&fence, line) {
			fence = opening;
			out.push_str(line);
			continue;
		}
		if fence.is_some() {
			out.push_str(line);
			continue;
		}
		let Some((target, trailing)) = at_import_target(line.trim_start()) else {
			out.push_str(line);
			continue;
		};
		let path = resolve_import_path(target, base);
		let import = path
			.as_deref()
			.filter(|path| !stack.iter().any(|seen| seen == path))
			// Workspace context files are untrusted content: never let a repo
			// `@path` escape its trust boundary (absolute, `~`, or `../`).
			.filter(|path| allowed_root.is_none_or(|root| import_within_root(path, root)))
			.and_then(|path| {
				fs::read_to_string(path)
					.ok()
					.map(|content| (path.to_path_buf(), content))
			});
		match import {
			Some((path, content)) => {
				stack.push(path.clone());
				let nested_base = path.parent().unwrap_or(base);
				let expanded = expand_at_imports(
					content.trim_end_matches('\n'),
					nested_base,
					depth + 1,
					stack,
					allowed_root,
				);
				stack.pop();
				out.push_str(&expanded);
				// Never drop prose that followed the include token.
				if !trailing.is_empty() {
					out.push('\n');
					out.push_str(trailing);
				}
			},
			None => out.push_str(line),
		}
	}
	out
}

/// An open fenced code block: fence character and opening run length.
#[derive(Debug, Clone, Copy)]
struct Fence {
	ch: char,
	len: usize,
}

impl Fence {
	/// Toggle fence state when `line` starts with a ```` ``` ```` or `~~~` run.
	/// A closing fence must use the same character and be at least as long as
	/// the opening run (CommonMark).
	fn toggle(current: &Option<Fence>, line: &str) -> Option<Option<Fence>> {
		let trimmed = line.trim_start();
		let ch = trimmed
			.chars()
			.next()
			.filter(|ch| *ch == '`' || *ch == '~')?;
		let len = trimmed
			.chars()
			.take_while(|candidate| *candidate == ch)
			.count();
		if len < 3 {
			return None;
		}
		match current {
			Some(open) if open.ch == ch && len >= open.len => Some(None),
			Some(_) => None,
			None => Some(Some(Fence { ch, len })),
		}
	}
}

/// Split a line-level `@path` token from any prose that follows it.
fn at_import_target(line: &str) -> Option<(&str, &str)> {
	let rest = line.strip_prefix('@')?;
	let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
	let target = &rest[..end];
	if target.is_empty() || target.starts_with('@') {
		return None;
	}
	let trailing = rest[end..].trim_start();
	Some((target, trailing))
}

/// Canonical containment check for a discovered context file's imports.
///
/// Both sides are canonicalized so symlinks and `..` cannot smuggle an outside
/// path in. A non-existent target (nothing to read) or uncanonicalizable root
/// fails closed.
fn import_within_root(path: &Path, root: &Path) -> bool {
	let Ok(root) = fs::canonicalize(root) else {
		return false;
	};
	let Ok(target) = fs::canonicalize(path) else {
		return false;
	};
	target.starts_with(&root)
}

fn resolve_import_path(target: &str, base: &Path) -> Option<PathBuf> {
	if let Some(rest) = target.strip_prefix("~/") {
		return dirs::home_dir().map(|home| home.join(rest));
	}
	let path = Path::new(target);
	Some(if path.is_absolute() {
		path.to_path_buf()
	} else {
		base.join(path)
	})
}

/// Drop context files whose normalized paragraph run is fully contained in a
/// more authoritative (later) file. Mirrors the donor's paragraph containment
/// dedupe: a closer AGENTS.md that restates an ancestor keeps only one copy.
fn dedupe_context_files(files: Vec<ContextFile>) -> Vec<ContextFile> {
	let blocks: Vec<Vec<String>> = files.iter().map(|file| paragraphs(&file.content)).collect();
	let mut dropped = vec![false; files.len()];
	// Authority order is `[global -> ancestor -> cwd -> user]`. Only a later
	// (higher-authority) file may supersede an earlier one; an ancestor must
	// never drop a closer restatement.
	for index in 0..files.len() {
		if blocks[index].is_empty() {
			continue;
		}
		for other in (index + 1)..files.len() {
			if dropped[other] || blocks[other].is_empty() {
				continue;
			}
			if contains_paragraphs(&blocks[other], &blocks[index]) {
				dropped[index] = true;
				break;
			}
		}
	}
	files
		.into_iter()
		.enumerate()
		.filter(|(index, _)| !dropped[*index])
		.map(|(_, file)| file)
		.collect()
}

fn paragraphs(text: &str) -> Vec<String> {
	text
		.split("\n\n")
		.map(|block| block.split_whitespace().collect::<Vec<_>>().join(" "))
		.filter(|block| !block.is_empty())
		.collect()
}

fn contains_paragraphs(haystack: &[String], needle: &[String]) -> bool {
	needle.is_empty()
		|| haystack.len() >= needle.len()
			&& haystack
				.windows(needle.len())
				.any(|window| window == needle)
}

pub fn resolve(cli_system: Option<&str>, cli_append: Option<&str>, cwd: &Path) -> Result<Prompts> {
	resolve_with_personality(cli_system, cli_append, cwd, None)
}

/// Like [`resolve`], but applies a bundled personality preset when no
/// `PERSONALITY.md` override exists (`"none"` disables the preset).
pub fn resolve_with_personality(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	personality_preset: Option<&str>,
) -> Result<Prompts> {
	resolve_with_personality_bounded(cli_system, cli_append, cwd, personality_preset, None)
}

/// [`resolve_with_personality`] with a trust boundary for the configured
/// `systemPrompt` / `appendSystemPrompt` inputs.
///
/// Project-config callers pass `Some(cwd)` so a repository-provided prompt
/// cannot `@`-include `/etc/...`, `~/...`, or `../` files outside the project.
/// Discovered `SYSTEM.md` / `APPEND_SYSTEM.md` files are always bounded to
/// their own trust root regardless of this value.
pub fn resolve_with_personality_bounded(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	personality_preset: Option<&str>,
	input_import_root: Option<&Path>,
) -> Result<Prompts> {
	resolve_with_personality_bounded_split(
		cli_system,
		cli_append,
		cwd,
		personality_preset,
		input_import_root,
		input_import_root,
	)
}

/// [`resolve_with_personality`] with independent trust boundaries for
/// `systemPrompt` and `appendSystemPrompt` when one comes from a project
/// config layer and the other from an operator/user config.
pub fn resolve_with_personality_bounded_split(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	personality_preset: Option<&str>,
	system_import_root: Option<&Path>,
	append_import_root: Option<&Path>,
) -> Result<Prompts> {
	resolve_with_share_dirs_bounded(
		cli_system,
		cli_append,
		cwd,
		&dirs::share_dirs(),
		personality_preset,
		system_import_root,
		append_import_root,
	)
}

/// Assemble prompt blocks with an optional personality preset name.
///
/// `personality_preset` selects a bundled preset when no PERSONALITY.md
/// override exists (`"none"` / unknown → no personality block).
#[must_use]
pub fn assemble(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	personality_preset: Option<&str>,
) -> PromptAssembly {
	assemble_with_share_dirs(
		cli_system,
		cli_append,
		cwd,
		&dirs::share_dirs(),
		personality_preset,
		None,
		None,
	)
}

/// `resolve` with explicit share roots, so tests never depend on installed
/// executable-relative or `/usr/share` prompt files.
fn resolve_with_share_dirs(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	share_dirs: &[PathBuf],
	personality_preset: Option<&str>,
) -> Result<Prompts> {
	resolve_with_share_dirs_bounded(
		cli_system,
		cli_append,
		cwd,
		share_dirs,
		personality_preset,
		None,
		None,
	)
}

fn resolve_with_share_dirs_bounded(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	share_dirs: &[PathBuf],
	personality_preset: Option<&str>,
	system_import_root: Option<&Path>,
	append_import_root: Option<&Path>,
) -> Result<Prompts> {
	let assembly = assemble_with_share_dirs(
		cli_system,
		cli_append,
		cwd,
		share_dirs,
		personality_preset,
		system_import_root,
		append_import_root,
	);
	// `# Personality` slot). A custom system prompt owns its own shape and gets
	// no injected block, matching the donor's custom-prompt template.
	let mut system = assembly.base_system;
	if system == DEFAULT_SYSTEM_PROMPT
		&& let Some(personality) = assembly
			.personality
			.as_deref()
			.filter(|text| !text.trim().is_empty())
	{
		system.push_str("\n\n# Personality\n");
		system.push_str(personality.trim());
		system.push('\n');
	}
	let mut files = assembly.context_files;
	// Trust boundary per discovered file: user/global files may include from
	// the agent dir; everything else is confined to the session cwd.
	let agent_roots: Vec<PathBuf> = [Some(dirs::agent_dir()), dirs::legacy_agent_dir()]
		.into_iter()
		.flatten()
		.collect();
	for file in &mut files {
		let base = file.path.parent().unwrap_or_else(|| Path::new("."));
		let root = agent_roots
			.iter()
			.find(|root| file.path.starts_with(root))
			.cloned()
			.unwrap_or_else(|| cwd.to_path_buf());
		let mut stack = vec![file.path.clone()];
		file.content = expand_at_imports(&file.content, base, 0, &mut stack, Some(&root));
	}
	Ok(Prompts {
		system: Some(system),
		append: assembly.append_system,
		personality: assembly.personality,
		files: dedupe_context_files(files),
	})
}

fn assemble_with_share_dirs(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	share_dirs: &[PathBuf],
	personality_preset: Option<&str>,
	system_import_root: Option<&Path>,
	append_import_root: Option<&Path>,
) -> PromptAssembly {
	let aragent = dirs::project_aragent_dir(cwd);
	let omp = dirs::project_config_dir(cwd);
	let agent = dirs::agent_dir();
	let legacy_agent = dirs::legacy_agent_dir().filter(|dir| *dir != agent);

	let base_system = match cli_system {
		Some(input) => resolve_input_within(input, system_import_root),
		None => {
			// Trust root is tagged at the candidate's origin: a project file is
			// bounded to `cwd` even when `cwd` itself lives inside the agent dir.
			let mut candidates: Vec<(PathBuf, PathBuf)> = vec![
				(aragent.join("SYSTEM.md"), cwd.to_path_buf()),
				(omp.join("SYSTEM.md"), cwd.to_path_buf()),
				(agent.join("SYSTEM.md"), agent.clone()),
			];
			if let Some(dir) = legacy_agent.as_ref() {
				candidates.push((dir.join("SYSTEM.md"), dir.clone()));
			}
			candidates.extend(
				share_dirs
					.iter()
					.map(|dir| (dir.join("system-prompt.md"), dir.clone())),
			);
			first_prompt_file(candidates).unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.to_string())
		},
	};

	let append_system = match cli_append {
		Some(input) => Some(resolve_input_within(input, append_import_root)),
		None => first_prompt_file_opt({
			let mut candidates: Vec<(PathBuf, PathBuf)> = vec![
				(aragent.join("APPEND_SYSTEM.md"), cwd.to_path_buf()),
				(omp.join("APPEND_SYSTEM.md"), cwd.to_path_buf()),
				(agent.join("APPEND_SYSTEM.md"), agent.clone()),
			];
			if let Some(dir) = legacy_agent.as_ref() {
				candidates.push((dir.join("APPEND_SYSTEM.md"), dir.clone()));
			}
			candidates
		}),
	};

	let personality =
		resolve_personality(&aragent, &omp, &agent, legacy_agent.as_deref(), personality_preset);

	let mut context_files = Vec::new();
	// Project RULES.md: .aragent wins over .omp.
	if !push_context_file(&mut context_files, aragent.join("RULES.md")) {
		push_context_file(&mut context_files, omp.join("RULES.md"));
	}

	// Project AGENTS.md under `.aragent` / `.omp` (explicit; not ancestor walk).
	let mut seen_agents = std::collections::HashSet::new();
	if push_context_file(&mut context_files, aragent.join("AGENTS.md")) {
		seen_agents.insert(aragent.join("AGENTS.md"));
	} else if push_context_file(&mut context_files, omp.join("AGENTS.md")) {
		seen_agents.insert(omp.join("AGENTS.md"));
	}

	// Ancestor-chain AGENTS.md (root → cwd; closer last / more authoritative).
	for file in discover_agents_md(cwd) {
		if seen_agents.insert(file.path.clone()) {
			context_files.push(file);
		}
	}
	// User-level RULES.md / AGENTS.md after project files.
	for name in ["RULES.md", "AGENTS.md"] {
		let current_user = agent.join(name);
		let user = if current_user.is_file() {
			current_user
		} else {
			legacy_agent
				.as_ref()
				.map_or(current_user, |dir| dir.join(name))
		};
		push_context_file(&mut context_files, user);
	}

	PromptAssembly { base_system, append_system, personality, context_files }
}

fn resolve_personality(
	aragent: &Path,
	omp: &Path,
	agent: &Path,
	legacy_agent: Option<&Path>,
	preset: Option<&str>,
) -> Option<String> {
	let mut candidates = vec![
		aragent.join("PERSONALITY.md"),
		omp.join("PERSONALITY.md"),
		agent.join("PERSONALITY.md"),
	];
	if let Some(dir) = legacy_agent {
		candidates.push(dir.join("PERSONALITY.md"));
	}
	if let Some(content) = first_file(candidates) {
		return Some(content);
	}
	let name = preset?;
	if name == "none" {
		return None;
	}
	PERSONALITY_SPECS
		.iter()
		.find(|(key, _)| *key == name)
		.map(|(_, body)| (*body).to_string())
}

/// Walk from filesystem root down to `cwd`, collecting `AGENTS.md` on each
/// ancestor (including hidden path components like `.private` / `.omp`).
#[must_use]
pub fn discover_agents_md(cwd: &Path) -> Vec<ContextFile> {
	let cwd = cwd.to_path_buf();
	let mut chain = Vec::new();
	let mut current = cwd.clone();
	loop {
		chain.push(current.clone());
		match current.parent() {
			Some(parent) if parent != current.as_path() => current = parent.to_path_buf(),
			_ => break,
		}
	}
	chain.reverse(); // root → cwd

	let mut scored = Vec::new();
	let total = chain.len();
	for (index, dir) in chain.iter().enumerate() {
		// Ancestor walk only — do not skip hidden path components (`.private`,
		// `.omp`, …). We never scan children of those dirs.
		let path = dir.join("AGENTS.md");
		if let Ok(content) = fs::read_to_string(&path)
			&& !content.trim().is_empty()
		{
			let depth = total.saturating_sub(index + 1);
			scored.push((depth, ContextFile { path, content }));
		}
	}
	// Farther (higher depth) first so closer-to-cwd is last / more prominent.
	scored.sort_by(|a, b| b.0.cmp(&a.0));
	scored.into_iter().map(|(_, file)| file).collect()
}

fn push_context_file(files: &mut Vec<ContextFile>, path: PathBuf) -> bool {
	if let Ok(content) = fs::read_to_string(&path)
		&& !content.trim().is_empty()
	{
		files.push(ContextFile { path, content });
		return true;
	}
	false
}

/// Read the first readable, non-empty configured `(path, trust_root)` candidate
/// and expand its `@path` includes inside that origin-tagged root.
fn first_prompt_file(candidates: impl IntoIterator<Item = (PathBuf, PathBuf)>) -> Option<String> {
	for (path, root) in candidates {
		if let Ok(content) = fs::read_to_string(&path) {
			if content.trim().is_empty() {
				continue;
			}
			let base = path.parent().unwrap_or_else(|| Path::new("."));
			let mut stack = vec![path.clone()];
			return Some(expand_at_imports(&content, base, 0, &mut stack, Some(&root)));
		}
	}
	None
}

/// [`first_prompt_file`] for the append-prompt slot's `Option` result.
fn first_prompt_file_opt(
	candidates: impl IntoIterator<Item = (PathBuf, PathBuf)>,
) -> Option<String> {
	first_prompt_file(candidates)
}

/// First readable non-empty file among `candidates`.
fn first_file(candidates: impl IntoIterator<Item = PathBuf>) -> Option<String> {
	for path in candidates {
		if let Ok(content) = fs::read_to_string(&path)
			&& !content.trim().is_empty()
		{
			return Some(content);
		}
	}
	None
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::env;
	use std::io::Write as _;
	use std::sync::atomic::{AtomicU32, Ordering};

	static COUNTER: AtomicU32 = AtomicU32::new(0);

	fn temp_dir() -> PathBuf {
		let unique = format!(
			"aragent-prompts-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		);
		let dir = env::temp_dir().join(unique);
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn write(path: &Path, text: &str) {
		fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
		let mut file = fs::File::create(path).expect("create");
		file.write_all(text.as_bytes()).expect("write");
	}

	/// Isolates the env-derived agent roots; restores them on drop.
	struct IsolatedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);

	impl IsolatedEnv {
		fn new(root: &Path) -> Self {
			let keys = [
				"PI_CONFIG_DIR",
				"PI_CODING_AGENT_DIR",
				"ARAGENT_PROFILE",
				"OMP_PROFILE",
				"PI_PROFILE",
			];
			let saved: Vec<_> = keys
				.into_iter()
				.map(|key| (key, env::var_os(key)))
				.collect();
			// SAFETY: guarded by TEST_ENV_LOCK for the test's lifetime.
			unsafe {
				env::set_var("PI_CONFIG_DIR", root.join("config"));
				env::set_var("PI_CODING_AGENT_DIR", root.join("config/agent"));
				for key in ["ARAGENT_PROFILE", "OMP_PROFILE", "PI_PROFILE"] {
					env::remove_var(key);
				}
			}
			Self(saved)
		}
	}

	impl Drop for IsolatedEnv {
		fn drop(&mut self) {
			// SAFETY: guarded by TEST_ENV_LOCK for the test's lifetime.
			unsafe {
				for (key, value) in self.0.drain(..) {
					match value {
						Some(value) => env::set_var(key, value),
						None => env::remove_var(key),
					}
				}
			}
		}
	}

	#[test]
	fn cli_input_with_newline_is_literal() {
		assert_eq!(resolve_input("line one\nline two"), "line one\nline two");
	}

	#[test]
	fn cli_input_reads_existing_file_else_literal() {
		let dir = temp_dir();
		let path = dir.join("prompt.md");
		write(&path, "from file");
		assert_eq!(resolve_input(path.to_str().expect("utf8")), "from file");
		assert_eq!(resolve_input("not a file"), "not a file");
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn aragent_system_beats_omp_and_append_is_additive() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join(".aragent/SYSTEM.md"), "aragent system");
		write(&work.join(".omp/SYSTEM.md"), "omp system");
		write(&dir.join("config/agent/APPEND_SYSTEM.md"), "append tail");
		write(&work.join("AGENTS.md"), "cwd agents");

		let prompts = resolve_with_share_dirs(None, None, &work, &[], None).expect("resolve");
		assert_eq!(prompts.system.as_deref(), Some("aragent system"));
		assert_eq!(prompts.append.as_deref(), Some("append tail"));
		assert!(
			prompts
				.files
				.iter()
				.any(|file| file.content == "cwd agents"),
			"ancestor AGENTS.md must load"
		);

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn agents_md_walks_ancestors_closer_last() {
		let dir = temp_dir();
		let nested = dir.join("a/b/c");
		write(&dir.join("AGENTS.md"), "root agents");
		write(&dir.join("a/b/AGENTS.md"), "mid agents");
		write(&nested.join("AGENTS.md"), "leaf agents");

		let files = discover_agents_md(&nested);
		let contents: Vec<&str> = files.iter().map(|f| f.content.as_str()).collect();
		assert_eq!(contents, ["root agents", "mid agents", "leaf agents"]);

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn agents_md_keeps_hidden_ancestors_and_project_omp() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let nested = dir.join(".private/project");
		write(&dir.join(".private/AGENTS.md"), "hidden agents");
		write(&nested.join(".omp/AGENTS.md"), "omp agents");

		let files = discover_agents_md(&nested);
		assert!(
			files.iter().any(|f| f.content == "hidden agents"),
			"hidden ancestor AGENTS.md must load"
		);

		let prompts = resolve_with_share_dirs(None, None, &nested, &[], None).expect("resolve");
		assert!(prompts.files.iter().any(|f| f.content == "omp agents"), ".omp/AGENTS.md must load");

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn personality_override_beats_preset() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join(".aragent/PERSONALITY.md"), "custom voice");

		let assembly = assemble_with_share_dirs(None, None, &work, &[], Some("friendly"), None, None);
		assert_eq!(assembly.personality.as_deref(), Some("custom voice"));

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn personality_preset_fills_when_no_override() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		fs::create_dir_all(&work).expect("mkdir");

		let assembly = assemble_with_share_dirs(None, None, &work, &[], Some("pragmatic"), None, None);
		assert_eq!(assembly.personality.as_deref(), Some(PERSONALITY_PRAGMATIC));

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn bundled_default_fills_prompt_when_no_files_exist() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);

		let prompts =
			resolve_with_share_dirs(None, None, &dir.join("work"), &[], None).expect("resolve");
		assert_eq!(prompts.system.as_deref(), Some(DEFAULT_SYSTEM_PROMPT));
		assert_eq!(prompts.append, None);

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn project_agent_share_and_cli_prompts_override_bundled_default() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		let agent = dir.join("config/agent");
		let shares = [dir.join("share")];

		let project = work.join(".aragent/SYSTEM.md");
		write(&project, "project system");
		assert_eq!(
			resolve_with_share_dirs(None, None, &work, &shares, None)
				.expect("resolve")
				.system
				.as_deref(),
			Some("project system")
		);
		fs::remove_file(&project).expect("remove project system");

		let omp = work.join(".omp/SYSTEM.md");
		write(&omp, "omp system");
		assert_eq!(
			resolve_with_share_dirs(None, None, &work, &shares, None)
				.expect("resolve")
				.system
				.as_deref(),
			Some("omp system")
		);
		fs::remove_file(&omp).expect("remove omp system");

		let agent_system = agent.join("SYSTEM.md");
		write(&agent_system, "agent system");
		assert_eq!(
			resolve_with_share_dirs(None, None, &work, &shares, None)
				.expect("resolve")
				.system
				.as_deref(),
			Some("agent system")
		);
		fs::remove_file(&agent_system).expect("remove agent system");

		write(&dir.join("share/system-prompt.md"), "share system");
		assert_eq!(
			resolve_with_share_dirs(None, None, &work, &shares, None)
				.expect("resolve")
				.system
				.as_deref(),
			Some("share system")
		);

		assert_eq!(
			resolve_with_share_dirs(Some("cli system"), None, &work, &shares, None)
				.expect("resolve")
				.system
				.as_deref(),
			Some("cli system")
		);

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn personality_specs_cover_known_presets() {
		assert!(PERSONALITY_SPECS.iter().any(|(k, _)| *k == "default"));
		assert!(PERSONALITY_SPECS.iter().any(|(k, _)| *k == "friendly"));
		assert!(PERSONALITY_SPECS.iter().any(|(k, _)| *k == "pragmatic"));
	}
	#[test]
	fn at_imports_expand_relative_to_the_importing_file() {
		let dir = temp_dir();
		write(&dir.join("inner.md"), "inner body\n");
		write(&dir.join("main.md"), "head\n@inner.md\ntail\n");
		let expanded = resolve_input(dir.join("main.md").to_str().expect("utf8"));
		assert_eq!(expanded, "head\ninner body\ntail\n");
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn at_imports_skip_cycles_and_preserve_fences() {
		let dir = temp_dir();
		write(&dir.join("a.md"), "a start\n@b.md\n");
		write(&dir.join("b.md"), "b start\n@a.md\n");
		write(&dir.join("fenced.md"), "```\n@b.md\n```\n");
		let a = resolve_input(dir.join("a.md").to_str().expect("utf8"));
		assert!(a.contains("a start"));
		assert!(a.contains("b start"));
		assert_eq!(a.matches("a start").count(), 1, "cycle must not recurse forever");
		let fenced = resolve_input(dir.join("fenced.md").to_str().expect("utf8"));
		assert_eq!(fenced, "```\n@b.md\n```\n");
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn context_dedupe_drops_a_contained_restatement() {
		let ancestor = ContextFile {
			path: PathBuf::from("/repo/AGENTS.md"),
			content: "Style: tabs.\n\nTests: run them.".to_string(),
		};
		let closer = ContextFile {
			path: PathBuf::from("/repo/pkg/AGENTS.md"),
			content: "Style: tabs.\n\nTests: run them.".to_string(),
		};
		let extra = ContextFile {
			path: PathBuf::from("/repo/EXTRA.md"),
			content: "unique paragraph".to_string(),
		};
		let deduped = dedupe_context_files(vec![ancestor, closer, extra]);
		assert_eq!(deduped.len(), 2, "identical restatement keeps the closer copy");
		assert!(
			deduped
				.iter()
				.any(|file| file.path.ends_with("pkg/AGENTS.md"))
		);
		assert!(
			!deduped
				.iter()
				.any(|file| file.path == PathBuf::from("/repo/AGENTS.md"))
		);
	}

	#[test]
	fn personality_renders_inside_the_default_system_prompt_only() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join("AGENTS.md"), "project rules");
		let resolved =
			resolve_with_share_dirs(None, None, &work, &[], Some("friendly")).expect("resolve");
		let system = resolved.system.expect("system");
		assert!(system.contains("# Personality"), "default prompt carries the block");
		assert!(
			system.contains(resolved.personality.as_deref().expect("preset").trim()),
			"preset body is rendered"
		);
		assert!(
			!resolved
				.files
				.iter()
				.any(|file| file.path.ends_with("PERSONALITY.md")),
			"personality is no longer duplicated as a context file"
		);

		let custom =
			resolve_with_share_dirs(Some("my custom prompt"), None, &work, &[], Some("friendly"))
				.expect("resolve");
		let custom_system = custom.system.expect("system");
		assert_eq!(custom_system, "my custom prompt", "custom prompt keeps its shape");
		fs::remove_dir_all(dir).ok();
	}
	#[test]
	fn at_import_keeps_trailing_prose_and_tilde_fences() {
		let dir = temp_dir();
		write(&dir.join("rules.md"), "rule body");
		write(&dir.join("prompt.md"), "@rules.md and also run tests\n~~~\n@rules.md\n~~~\n");
		let expanded = resolve_input(dir.join("prompt.md").to_str().expect("utf8"));
		assert_eq!(
			expanded, "rule body\nand also run tests\n~~~\n@rules.md\n~~~\n",
			"trailing prose survives expansion and tilde-fenced imports stay verbatim"
		);
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn context_dedupe_never_lets_an_ancestor_drop_a_closer_file() {
		// (a) A closer subset survives even when an earlier ancestor is its
		// superset: dropping is only ever performed by a *later* file.
		let ancestor_superset = ContextFile {
			path: PathBuf::from("/repo/AGENTS.md"),
			content: "rule a\n\nrule b\n\nrule c".to_string(),
		};
		let intervening_rule =
			ContextFile { path: PathBuf::from("/repo/intervening.md"), content: "rule a".to_string() };
		let closer_subset = ContextFile {
			path: PathBuf::from("/repo/pkg/AGENTS.md"),
			content: "rule a\n\nrule b".to_string(),
		};
		let deduped = dedupe_context_files(vec![
			ancestor_superset.clone(),
			intervening_rule,
			closer_subset.clone(),
		]);
		assert!(
			deduped.iter().any(|file| file.path == closer_subset.path),
			"an earlier ancestor superset must never drop the closer restatement"
		);
		assert!(
			deduped
				.iter()
				.any(|file| file.path == ancestor_superset.path)
		);
		assert_eq!(deduped.len(), 2, "only the contained intervening rule is dropped");

		// (b) A later superset legitimately drops the earlier subset.
		let ancestor_subset =
			ContextFile { path: PathBuf::from("/repo/AGENTS.md"), content: "global only".to_string() };
		let later_superset = ContextFile {
			path: PathBuf::from("/repo/pkg/AGENTS.md"),
			content: "global only\n\npackage extra".to_string(),
		};
		let deduped = dedupe_context_files(vec![ancestor_subset, later_superset.clone()]);
		assert_eq!(deduped.len(), 1, "the earlier subset is superseded");
		assert_eq!(deduped[0].path, later_superset.path);
	}

	#[test]
	fn discovered_context_imports_cannot_escape_the_workspace() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		let secret = dir.join("secret.txt");
		write(&secret, "TOP-SECRET");
		write(&work.join(".aragent/AGENTS.md"), &format!("@../../secret.txt\n@{}", secret.display()));
		let resolved =
			resolve_with_share_dirs(None, None, &work, &[], Some("none")).expect("resolve");
		let agents = resolved
			.files
			.iter()
			.find(|file| file.path.ends_with("AGENTS.md"))
			.expect("AGENTS.md is discovered");
		assert!(
			!agents.content.contains("TOP-SECRET"),
			"relative `../../` and absolute escapes are both blocked"
		);
		assert!(agents.content.contains("@../../secret.txt"), "out-of-bounds token stays literal");
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn discovered_context_files_expand_their_own_imports() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		let aragent = work.join(".aragent");
		write(&aragent.join("extra.md"), "imported rules");
		write(&aragent.join("AGENTS.md"), "local rules\n@extra.md\n");
		let resolved =
			resolve_with_share_dirs(None, None, &work, &[], Some("none")).expect("resolve");
		let agents = resolved
			.files
			.iter()
			.find(|file| file.path.ends_with("AGENTS.md"))
			.expect("AGENTS.md is discovered");
		assert!(agents.content.contains("imported rules"));
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn project_configured_prompts_are_bounded_to_the_workspace() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join("allowed.md"), "allowed body");
		write(&dir.join("secret.txt"), "TOP-SECRET");
		let system = work.join("system.md");
		write(&system, "@allowed.md\n@../secret.txt");
		let resolved = resolve_with_personality_bounded(
			Some(system.to_str().expect("utf8")),
			None,
			&work,
			Some("none"),
			Some(&work),
		)
		.expect("resolve");
		let system = resolved.system.expect("system prompt");
		assert!(system.contains("allowed body"), "in-workspace imports still expand");
		assert!(!system.contains("TOP-SECRET"), "a project prompt cannot read outside the workspace");
		assert!(system.contains("@../secret.txt"), "out-of-bounds token stays literal");

		let append = work.join("append.md");
		write(&append, "@../secret.txt");
		let resolved = resolve_with_personality_bounded(
			None,
			Some(append.to_str().expect("utf8")),
			&work,
			Some("none"),
			Some(&work),
		)
		.expect("resolve");
		assert!(
			!resolved
				.append
				.expect("append prompt")
				.contains("TOP-SECRET")
		);
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn configured_prompt_paths_cannot_escape_the_workspace() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join("prompt.md"), "IN-ROOT");
		write(&dir.join("secret.txt"), "TOP-SECRET");

		// A relative path is resolved against the trust root and rejected when it
		// escapes: the value stays literal, the file is never read.
		let relative = resolve_with_personality_bounded(
			Some("../secret.txt"),
			None,
			&work,
			Some("none"),
			Some(&work),
		)
		.expect("resolve");
		let system = relative.system.expect("system prompt");
		assert_eq!(system, "../secret.txt", "an escaping relative prompt path is literal");
		assert!(!system.contains("TOP-SECRET"));

		// An absolute path outside the root is likewise never read.
		let secret = dir.join("secret.txt");
		let absolute = resolve_with_personality_bounded(
			Some(&secret.display().to_string()),
			None,
			&work,
			Some("none"),
			Some(&work),
		)
		.expect("resolve");
		assert!(
			!absolute
				.system
				.expect("system prompt")
				.contains("TOP-SECRET")
		);

		// In-root relative reads still work.
		let inside = resolve_with_personality_bounded(
			Some("prompt.md"),
			None,
			&work,
			Some("none"),
			Some(&work),
		)
		.expect("resolve");
		assert_eq!(inside.system.expect("system prompt"), "IN-ROOT");
		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn project_system_prompt_trust_root_beats_agent_dir_when_cwd_is_nested() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		// The isolated agent dir is `<dir>/config/agent`; put the project cwd
		// inside it so a naive `path.starts_with(agent_dir)` root would widen the
		// project file's trust boundary.
		let agent_dir = dir.join("config/agent");
		let cwd = agent_dir.join("work");
		write(&agent_dir.join("secret.txt"), "AGENT-SECRET");
		write(&cwd.join(".aragent/SYSTEM.md"), "@../../secret.txt");
		let resolved = resolve_with_share_dirs(None, None, &cwd, &[], Some("none")).expect("resolve");
		let system = resolved.system.expect("system prompt");
		assert!(
			!system.contains("AGENT-SECRET"),
			"a project SYSTEM.md is bounded to cwd, not to the enclosing agent dir"
		);
		assert!(system.contains("@../../secret.txt"), "the out-of-root token stays literal");
		fs::remove_dir_all(dir).ok();
	}
}
