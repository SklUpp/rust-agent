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
	if input.contains('\n') {
		return input.to_string();
	}
	fs::read_to_string(input).unwrap_or_else(|_| input.to_string())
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
	resolve_with_share_dirs(cli_system, cli_append, cwd, &dirs::share_dirs(), personality_preset)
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
	assemble_with_share_dirs(cli_system, cli_append, cwd, &dirs::share_dirs(), personality_preset)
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
	let assembly =
		assemble_with_share_dirs(cli_system, cli_append, cwd, share_dirs, personality_preset);
	let mut files = Vec::new();
	// Keep PERSONALITY.md visible as a context file for existing callers.
	collect_personality_files(cwd, &mut files);
	files.extend(assembly.context_files);
	Ok(Prompts {
		system: Some(assembly.base_system),
		append: assembly.append_system,
		personality: assembly.personality,
		files,
	})
}

fn assemble_with_share_dirs(
	cli_system: Option<&str>,
	cli_append: Option<&str>,
	cwd: &Path,
	share_dirs: &[PathBuf],
	personality_preset: Option<&str>,
) -> PromptAssembly {
	let aragent = dirs::project_aragent_dir(cwd);
	let omp = dirs::project_config_dir(cwd);
	let agent = dirs::agent_dir();
	let legacy_agent = dirs::legacy_agent_dir().filter(|dir| *dir != agent);

	let base_system = match cli_system {
		Some(input) => resolve_input(input),
		None => {
			let mut candidates =
				vec![aragent.join("SYSTEM.md"), omp.join("SYSTEM.md"), agent.join("SYSTEM.md")];
			candidates.extend(legacy_agent.as_ref().map(|dir| dir.join("SYSTEM.md")));
			candidates.extend(share_dirs.iter().map(|dir| dir.join("system-prompt.md")));
			first_file(candidates).unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.to_string())
		},
	};

	let append_system = match cli_append {
		Some(input) => Some(resolve_input(input)),
		None => first_file(
			[
				Some(aragent.join("APPEND_SYSTEM.md")),
				Some(omp.join("APPEND_SYSTEM.md")),
				Some(agent.join("APPEND_SYSTEM.md")),
				legacy_agent
					.as_ref()
					.map(|dir| dir.join("APPEND_SYSTEM.md")),
			]
			.into_iter()
			.flatten(),
		),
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

fn collect_personality_files(cwd: &Path, files: &mut Vec<ContextFile>) {
	let aragent = dirs::project_aragent_dir(cwd);
	let omp = dirs::project_config_dir(cwd);
	let agent = dirs::agent_dir();
	let legacy_agent = dirs::legacy_agent_dir().filter(|dir| *dir != agent);
	if push_context_file(files, aragent.join("PERSONALITY.md")) {
		return;
	}
	if push_context_file(files, omp.join("PERSONALITY.md")) {
		return;
	}
	let current_user = agent.join("PERSONALITY.md");
	let user = if current_user.is_file() {
		current_user
	} else {
		legacy_agent.map_or(current_user, |dir| dir.join("PERSONALITY.md"))
	};
	push_context_file(files, user);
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
		assert!(
			prompts.files.iter().any(|f| f.content == "omp agents"),
			".omp/AGENTS.md must load"
		);

		fs::remove_dir_all(dir).ok();
	}

	#[test]
	fn personality_override_beats_preset() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let dir = temp_dir();
		let _isolated = IsolatedEnv::new(&dir);
		let work = dir.join("work");
		write(&work.join(".aragent/PERSONALITY.md"), "custom voice");

		let assembly = assemble_with_share_dirs(None, None, &work, &[], Some("friendly"));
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

		let assembly = assemble_with_share_dirs(None, None, &work, &[], Some("pragmatic"));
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
}
