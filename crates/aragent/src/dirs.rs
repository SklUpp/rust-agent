//! Filesystem locations shared with the TypeScript runtime.
//!
//! The user storage root moved from `~/.omp` to `~/.aragent`. Project-owned
//! aragent resources live under `<cwd>/.aragent`; selected categories still
//! discover from `<cwd>/.omp` (skills/rules/commands/prompts/MCP/AGENTS.md)
//! with `.aragent` taking priority.
//!
//! Dual-read: without an explicit storage override, the legacy `~/.omp` root
//! and its XDG `*/omp` counterpart stay readable through
//! [`legacy_config_root`], [`legacy_agent_dir`], [`legacy_root_subdir`] and
//! [`legacy_agent_subdir`]. A profile-derived `PI_CODING_AGENT_DIR` is not an
//! explicit override. Nothing is ever written there.

use std::env;
use std::path::{Path, PathBuf};

/// Legacy project-local discovery directory name (`<cwd>/.omp`).
pub const PROJECT_CONFIG_DIR_NAME: &str = ".omp";

/// Project-owned aragent directory name (`<cwd>/.aragent`).
pub const ARAGENT_PROJECT_DIR_NAME: &str = ".aragent";

/// User storage root directory name (`~/.aragent`).
pub const CONFIG_DIR_NAME: &str = ".aragent";

/// Legacy user storage root directory name (`~/.omp`), read-only.
pub const LEGACY_CONFIG_DIR_NAME: &str = ".omp";

/// XDG application directory name for the current root.
pub const XDG_APP_DIR_NAME: &str = "aragent";

/// XDG application directory name for the legacy root, read-only.
pub const XDG_LEGACY_APP_DIR_NAME: &str = "omp";

/// Marker written into the new user root after a successful copy-only
/// migration from `~/.omp`.
pub const MIGRATION_MARKER: &str = ".migrated-from-omp-v1";

/// Canonical config filename first, legacy YAML fallback second.
pub const MAIN_CONFIG_FILENAMES: [&str; 2] = ["config.yml", "config.yaml"];

fn env_path(key: &str) -> Option<PathBuf> {
	env::var_os(key)
		.map(PathBuf::from)
		.filter(|path| !path.as_os_str().is_empty())
}

#[must_use]
pub fn home_dir() -> Option<PathBuf> {
	env_path("HOME").or_else(|| env_path("USERPROFILE"))
}

/// An explicit storage-root override disables implicit migration and every
/// legacy `~/.omp` read fallback.
///
/// `profile::activate(Some(name))` writes `PI_CODING_AGENT_DIR` for the profile
/// it just selected; that value is derived, not a user override, so named
/// profiles keep their legacy read fallbacks and startup migration.
#[must_use]
pub fn explicit_storage_override() -> bool {
	if env_path("PI_CONFIG_DIR").is_some() {
		return true;
	}
	let Some(dir) = env_path("PI_CODING_AGENT_DIR") else {
		return false;
	};
	!is_profile_derived(&dir, &base_config_root())
}

/// `$PI_CONFIG_DIR` else `~/.aragent`, before profile relocation.
#[must_use]
pub fn base_config_root() -> PathBuf {
	env_path("PI_CONFIG_DIR").unwrap_or_else(|| {
		home_dir().map_or_else(|| PathBuf::from(CONFIG_DIR_NAME), |home| home.join(CONFIG_DIR_NAME))
	})
}

/// Legacy `~/.omp` config root while no explicit override is set.
///
/// Profile-aware: a named profile resolves to `<legacy>/profiles/<name>`.
#[must_use]
pub fn legacy_config_root() -> Option<PathBuf> {
	if explicit_storage_override() {
		return None;
	}
	let base = home_dir()?.join(LEGACY_CONFIG_DIR_NAME);
	Some(match crate::profile::active_from_env() {
		Some(profile) => profile_config_root(&base, &profile),
		None => base,
	})
}

/// Config root for a named profile: `<base>/profiles/<name>` (`dirs.ts`).
#[must_use]
pub fn profile_config_root(base: &Path, profile: &str) -> PathBuf {
	base.join("profiles").join(profile)
}

/// Agent directory for a named profile: `<base>/profiles/<name>/agent`.
#[must_use]
pub fn profile_agent_dir(profile: &str) -> PathBuf {
	profile_agent_dir_in(&base_config_root(), profile)
}

fn profile_agent_dir_in(base: &Path, profile: &str) -> PathBuf {
	profile_config_root(base, profile).join("agent")
}

/// Active config root: the profile root when a profile is selected, else the
/// base root. Mirrors `getConfigRootDir()`.
#[must_use]
pub fn config_root() -> PathBuf {
	let base = base_config_root();
	match crate::profile::active_from_env() {
		Some(profile) => profile_config_root(&base, &profile),
		None => base,
	}
}

/// `$PI_CODING_AGENT_DIR` else `<config root>/agent` (`dirs.ts:567-570`). A
/// named profile always derives its own agent dir and ignores the explicit
/// override, matching `DirResolver`. In default mode a value that is merely a
/// profile-derived path inherited from a parent `setProfile` (it equals
/// `<base>/profiles/<PI_PROFILE>/agent`) is also ignored, so an explicit
/// `OMP_PROFILE=""` really selects the default agent dir.
#[must_use]
pub fn agent_dir() -> PathBuf {
	agent_dir_from(
		crate::profile::active_from_env().as_deref(),
		env_path("PI_CODING_AGENT_DIR").as_deref(),
	)
}

fn agent_dir_from(profile: Option<&str>, override_dir: Option<&Path>) -> PathBuf {
	let base = base_config_root();
	if let Some(profile) = profile {
		return profile_agent_dir_in(&base, profile);
	}
	match override_dir {
		Some(dir) if !is_profile_derived(dir, &base) => dir.to_path_buf(),
		_ => base.join("agent"),
	}
}

/// `resolvePreProfileAgentDir`: a `PI_CODING_AGENT_DIR` equal to the agent dir
/// of the (bypassed) `PI_PROFILE` is profile-derived, not a user override.
fn is_profile_derived(dir: &Path, base: &Path) -> bool {
	crate::profile::PROFILE_ENV_KEYS
		.iter()
		.find_map(|key| {
			let raw = env::var(key).ok()?;
			let profile = crate::profile::normalize(Some(raw.as_str()))
				.ok()
				.flatten()?;
			(profile_agent_dir_in(base, &profile) == dir).then_some(())
		})
		.is_some()
}

/// Legacy `~/.omp` agent directory while no explicit override is set.
#[must_use]
pub fn legacy_agent_dir() -> Option<PathBuf> {
	if explicit_storage_override() {
		return None;
	}
	let base = home_dir()?.join(LEGACY_CONFIG_DIR_NAME);
	Some(match crate::profile::active_from_env() {
		Some(profile) => profile_agent_dir_in(&base, &profile),
		None => base.join("agent"),
	})
}

/// XDG category for an agent subdirectory (`dirs.ts` `XdgCategory`). Only the
/// categories consumed by the headless runtime exist here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentDirCategory {
	Data,
	State,
	Cache,
}

impl AgentDirCategory {
	fn env_var(self) -> &'static str {
		match self {
			Self::Data => "XDG_DATA_HOME",
			Self::State => "XDG_STATE_HOME",
			Self::Cache => "XDG_CACHE_HOME",
		}
	}

	/// `$XDG_*_HOME` when set to a non-empty value.
	#[must_use]
	pub fn xdg_home(self) -> Option<PathBuf> {
		env_path(self.env_var())
	}
}

/// `rootSubdir(name, category)` (`dirs.ts`): a sibling of `agent/` under the
/// config root, or flat under `$XDG_*_HOME/aragent` when the XDG pin applies.
#[must_use]
pub fn root_subdir(name: &str, category: AgentDirCategory) -> PathBuf {
	xdg_agent_root(category)
		.unwrap_or_else(config_root)
		.join(name)
}

/// Read-only legacy counterpart of [`root_subdir`]: the XDG `$XDG_*/omp/<name>`
/// pin when it exists, else `<legacy config root>/<name>`. `None` under an
/// explicit storage override.
#[must_use]
pub fn legacy_root_subdir(name: &str, category: AgentDirCategory) -> Option<PathBuf> {
	if explicit_storage_override() {
		return None;
	}
	xdg_legacy_agent_root(category)
		.or_else(legacy_config_root)
		.map(|root| root.join(name))
}

/// Agent subdirectory honoring the DirResolver XDG redirect. Mirrors
/// `agentSubdir(undefined, subdir, category)`: without an XDG redirect the path
/// is `<agent dir>/<subdir>`; with one it is flat under `$XDG_*_HOME/aragent`.
#[must_use]
pub fn agent_subdir(subdir: &str, category: AgentDirCategory) -> PathBuf {
	agent_category_root(category).join(subdir)
}

/// Read-only legacy agent subdirectory: the XDG `$XDG_*/omp/<subdir>` pin when
/// it exists, else `<legacy agent dir>/<subdir>`. `None` under an explicit
/// storage override.
#[must_use]
pub fn legacy_agent_subdir(subdir: &str, category: AgentDirCategory) -> Option<PathBuf> {
	if explicit_storage_override() {
		return None;
	}
	if let Some(root) = xdg_legacy_agent_root(category) {
		return Some(root.join(subdir));
	}
	legacy_agent_dir().map(|dir| dir.join(subdir))
}

/// Agent-managed worktrees root (`getWorktreesDir()` default,
/// `packages/utils/src/dirs.ts`): `rootSubdir("wt", "data")`, i.e. the XDG data
/// root when `arag config init-xdg` migrated it, else `<config root>/wt`.
///
/// `OMP_WORKTREE_DIR` and the `worktree.base` setting are applied by
/// [`crate::worktree_cmd::resolve_base`], which calls this only as the fallback.
#[must_use]
pub fn worktrees_root() -> PathBuf {
	xdg_agent_root(AgentDirCategory::Data)
		.unwrap_or_else(config_root)
		.join("wt")
}

fn agent_category_root(category: AgentDirCategory) -> PathBuf {
	xdg_agent_root(category).unwrap_or_else(agent_dir)
}

/// Whether the XDG layout applies: Linux, Android and macOS. Windows and the
/// BSDs keep the `~/.aragent` default. `arag config init-xdg` gates on the same
/// predicate so the directories it creates are the ones this module resolves.
#[must_use]
pub const fn xdg_supported() -> bool {
	cfg!(any(target_os = "linux", target_os = "android", target_os = "macos"))
}

/// `DirResolver` XDG pin rules: Linux, Android, and macOS only, only when the
/// agent dir is its default (no explicit `PI_CODING_AGENT_DIR` override), and —
/// for a named profile — only when that category already contains
/// `aragent/profiles/<name>`.
/// The base `arag` root is never consulted for a named profile, so a profile
/// cannot silently move to XDG once the base app dir appears.
///
/// The runtime root is write-only-new: this helper never returns the legacy
/// `omp` directory, so no mutation can land there. Read fallbacks use
/// [`xdg_legacy_agent_root`].
fn xdg_agent_root(category: AgentDirCategory) -> Option<PathBuf> {
	if !xdg_supported() {
		return None;
	}
	let base = base_config_root();
	let profile = crate::profile::active_from_env();
	let profile_name = profile.as_deref();
	let default_agent = match profile_name {
		Some(name) => profile_agent_dir_in(&base, name),
		None => base.join("agent"),
	};
	let override_dir = env_path("PI_CODING_AGENT_DIR");
	// `PI_CONFIG_DIR` changes the base root but does not disable the XDG pin;
	// only an explicit (non-profile-derived) `PI_CODING_AGENT_DIR` does.
	if override_dir.is_some()
		&& !is_profile_derived_override(profile_name, &base, override_dir.as_deref())
	{
		return None;
	}
	if agent_dir_from(profile_name, override_dir.as_deref()) != default_agent {
		return None;
	}
	xdg_pin(env_path(category.env_var()).as_deref(), profile_name, Path::exists)
}

/// Legacy XDG `omp` app root, read-only. Same pin preconditions as
/// [`xdg_agent_root`]; `None` under an explicit storage override.
fn xdg_legacy_agent_root(category: AgentDirCategory) -> Option<PathBuf> {
	if !xdg_supported() || explicit_storage_override() {
		return None;
	}
	let base = base_config_root();
	let profile_name = crate::profile::active_from_env();
	let profile = profile_name.as_deref();
	let default_agent = match profile {
		Some(name) => profile_agent_dir_in(&base, name),
		None => base.join("agent"),
	};
	if agent_dir_from(profile, env_path("PI_CODING_AGENT_DIR").as_deref()) != default_agent {
		return None;
	}
	xdg_pin_named(
		env_path(category.env_var()).as_deref(),
		profile,
		XDG_LEGACY_APP_DIR_NAME,
		Path::exists,
	)
}

fn is_profile_derived_override(
	profile: Option<&str>,
	base: &Path,
	override_dir: Option<&Path>,
) -> bool {
	match (profile, override_dir) {
		(Some(profile), Some(dir)) => profile_agent_dir_in(base, profile) == dir,
		_ => false,
	}
}

/// Resolve the XDG app root for one category: `$XDG_*/aragent` for the default
/// profile, `$XDG_*/aragent/profiles/<name>` for a named one, and only when that
/// exact directory exists. The base app root is never consulted for a named
/// profile, so a profile's location cannot change once the base appears.
fn xdg_pin(
	env_root: Option<&Path>,
	profile: Option<&str>,
	exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
	xdg_pin_named(env_root, profile, XDG_APP_DIR_NAME, exists)
}

fn xdg_pin_named(
	env_root: Option<&Path>,
	profile: Option<&str>,
	app: &str,
	exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
	let app_root = env_root?.join(app);
	let candidate = match profile {
		Some(name) => app_root.join("profiles").join(name),
		None => app_root,
	};
	exists(&candidate).then_some(candidate)
}

/// Project-local legacy discovery directory (`<cwd>/.omp`).
#[must_use]
pub fn project_config_dir(cwd: &Path) -> PathBuf {
	cwd.join(PROJECT_CONFIG_DIR_NAME)
}

/// Project-owned aragent directory (`<cwd>/.aragent`).
#[must_use]
pub fn project_aragent_dir(cwd: &Path) -> PathBuf {
	cwd.join(ARAGENT_PROJECT_DIR_NAME)
}

/// Shared install data directories, most specific first.
///
/// `$ARAGENT_SHARE_DIR`, `$PREFIX/share/aragent` (Termux/nix prefixes),
/// `<exe>/../share/aragent`, `~/.local/share/aragent`,
/// `/usr/local/share/aragent`, `/usr/share/aragent`; then the legacy
/// `$OMP_SHARE_DIR` and `share/omp` paths as read-only fallbacks.
#[must_use]
pub fn share_dirs() -> Vec<PathBuf> {
	let mut dirs: Vec<PathBuf> = Vec::new();
	let mut push = |path: PathBuf| {
		if !dirs.contains(&path) {
			dirs.push(path);
		}
	};
	if let Some(dir) = env_path("ARAGENT_SHARE_DIR") {
		push(dir);
	}
	let prefix = env_path("PREFIX");
	if let Some(prefix) = &prefix {
		push(prefix.join("share").join(XDG_APP_DIR_NAME));
	}
	if let Ok(exe) = env::current_exe()
		&& let Some(bin) = exe.parent()
		&& let Some(prefix) = bin.parent()
	{
		push(prefix.join("share").join(XDG_APP_DIR_NAME));
	}
	if let Some(home) = home_dir() {
		push(home.join(".local/share").join(XDG_APP_DIR_NAME));
	}
	push(PathBuf::from("/usr/local/share").join(XDG_APP_DIR_NAME));
	push(PathBuf::from("/usr/share").join(XDG_APP_DIR_NAME));

	if let Some(dir) = env_path("OMP_SHARE_DIR") {
		push(dir);
	}
	if let Some(prefix) = &prefix {
		push(prefix.join("share").join(XDG_LEGACY_APP_DIR_NAME));
	}
	if let Ok(exe) = env::current_exe()
		&& let Some(bin) = exe.parent()
		&& let Some(prefix) = bin.parent()
	{
		push(prefix.join("share").join(XDG_LEGACY_APP_DIR_NAME));
	}
	if let Some(home) = home_dir() {
		push(home.join(".local/share").join(XDG_LEGACY_APP_DIR_NAME));
	}
	push(PathBuf::from("/usr/local/share").join(XDG_LEGACY_APP_DIR_NAME));
	push(PathBuf::from("/usr/share").join(XDG_LEGACY_APP_DIR_NAME));
	dirs
}

/// Make `path` absolute against `base` without requiring it to exist.
#[must_use]
pub fn absolute(base: &Path, path: &Path) -> PathBuf {
	if path.is_absolute() {
		path.to_path_buf()
	} else {
		base.join(path)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn filenames_match_typescript() {
		assert_eq!(PROJECT_CONFIG_DIR_NAME, ".omp");
		assert_eq!(ARAGENT_PROJECT_DIR_NAME, ".aragent");
		assert_eq!(CONFIG_DIR_NAME, ".aragent");
		assert_eq!(MAIN_CONFIG_FILENAMES, ["config.yml", "config.yaml"]);
		assert_eq!(project_config_dir(Path::new("/work")), PathBuf::from("/work/.omp"));
		assert_eq!(project_aragent_dir(Path::new("/work")), PathBuf::from("/work/.aragent"));
	}

	#[test]
	fn relative_paths_resolve_against_base() {
		assert_eq!(absolute(Path::new("/work"), Path::new("sub/x")), PathBuf::from("/work/sub/x"));
		assert_eq!(absolute(Path::new("/work"), Path::new("/abs")), PathBuf::from("/abs"));
	}

	#[test]
	fn profile_layout_nests_under_the_config_root() {
		let base = Path::new("/home/u/.aragent");
		assert_eq!(
			profile_config_root(base, "work"),
			PathBuf::from("/home/u/.aragent/profiles/work")
		);
		assert_eq!(
			profile_config_root(base, "work").join("agent"),
			PathBuf::from("/home/u/.aragent/profiles/work/agent")
		);
	}

	fn pin(env: Option<&str>, profile: Option<&str>, existing: &[&str]) -> Option<PathBuf> {
		let existing: Vec<PathBuf> = existing.iter().map(PathBuf::from).collect();
		xdg_pin(env.map(Path::new), profile, |path| existing.iter().any(|item| item == path))
	}

	#[test]
	fn xdg_pin_requires_the_category_directory_to_exist() {
		assert_eq!(pin(None, None, &[]), None, "an unset variable never redirects");
		assert_eq!(pin(Some("/xdg"), None, &["/xdg/aragent"]), Some(PathBuf::from("/xdg/aragent")));
		assert_eq!(pin(Some("/xdg"), None, &[]), None, "no migrated app root yet");
	}

	#[test]
	fn xdg_pin_never_uses_the_base_app_root_for_a_named_profile() {
		assert_eq!(
			pin(Some("/xdg"), Some("work"), &["/xdg/aragent", "/xdg/aragent/profiles/work"]),
			Some(PathBuf::from("/xdg/aragent/profiles/work"))
		);
		assert_eq!(
			pin(Some("/xdg"), Some("work"), &["/xdg/aragent"]),
			None,
			"the base app root is not consulted for a named profile"
		);
		assert_eq!(pin(Some("/xdg"), Some("work"), &[]), None);
	}

	#[test]
	fn legacy_roots_are_profile_aware_and_override_disabled() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let home = env::temp_dir().join(format!("aragent-dirs-legacy-{}", std::process::id()));
		let keys = [
			"HOME",
			"PI_CONFIG_DIR",
			"PI_CODING_AGENT_DIR",
			"ARAGENT_PROFILE",
			"OMP_PROFILE",
			"PI_PROFILE",
			"XDG_DATA_HOME",
			"XDG_STATE_HOME",
			"XDG_CACHE_HOME",
		];
		let saved = keys.map(env::var_os);
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::set_var("HOME", &home);
			for key in &keys[1..] {
				env::remove_var(*key);
			}
		}
		let plain = (legacy_config_root(), legacy_agent_dir());
		let plain_security = legacy_root_subdir("security", AgentDirCategory::State);
		unsafe { env::set_var("ARAGENT_PROFILE", "work") };
		let profiled = (legacy_config_root(), legacy_agent_dir());
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe { env::set_var("PI_CONFIG_DIR", home.join("explicit")) };
		let overridden = (legacy_config_root(), legacy_agent_dir());
		unsafe {
			for (key, value) in keys.into_iter().zip(saved) {
				match value {
					Some(value) => env::set_var(key, value),
					None => env::remove_var(key),
				}
			}
		}
		assert_eq!(plain.0, Some(home.join(".omp")));
		assert_eq!(plain.1, Some(home.join(".omp/agent")));
		assert_eq!(plain_security, Some(home.join(".omp/security")));
		assert_eq!(profiled.0, Some(home.join(".omp/profiles/work")));
		assert_eq!(profiled.1, Some(home.join(".omp/profiles/work/agent")));
		assert_eq!(overridden, (None, None), "an explicit override disables legacy reads");
	}

	#[test]
	fn profile_activation_is_not_an_explicit_storage_override() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let home = env::temp_dir().join(format!("aragent-dirs-profile-{}", std::process::id()));
		let keys = [
			"HOME",
			"PI_CONFIG_DIR",
			"PI_CODING_AGENT_DIR",
			"ARAGENT_PROFILE",
			"OMP_PROFILE",
			"PI_PROFILE",
		];
		let saved = keys.map(env::var_os);
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::set_var("HOME", &home);
			for key in &keys[1..] {
				env::remove_var(*key);
			}
		}
		crate::profile::activate(Some("work"));
		let derived_override = env::var("PI_CODING_AGENT_DIR").ok();
		let override_with_profile = explicit_storage_override();
		let legacy = legacy_agent_dir();
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::set_var("PI_CONFIG_DIR", home.join("explicit"));
		}
		let override_with_config_dir = explicit_storage_override();
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::remove_var("PI_CONFIG_DIR");
			env::set_var("PI_CODING_AGENT_DIR", home.join("custom-agent"));
		}
		let override_with_custom_agent_dir = explicit_storage_override();
		unsafe {
			for (key, value) in keys.into_iter().zip(saved) {
				match value {
					Some(value) => env::set_var(key, value),
					None => env::remove_var(key),
				}
			}
		}
		assert_eq!(
			derived_override,
			Some(
				home
					.join(".aragent/profiles/work/agent")
					.display()
					.to_string()
			)
		);
		assert!(
			!override_with_profile,
			"the profile's own agent dir is derived, not a user override"
		);
		assert_eq!(legacy, Some(home.join(".omp/profiles/work/agent")));
		assert!(override_with_config_dir, "PI_CONFIG_DIR is always authoritative");
		assert!(
			override_with_custom_agent_dir,
			"a user-supplied PI_CODING_AGENT_DIR stays authoritative even with an active profile"
		);
	}

	#[test]
	fn legacy_xdg_pin_uses_the_omp_name() {
		let existing = [PathBuf::from("/xdg/omp")];
		assert_eq!(
			xdg_pin_named(Some(Path::new("/xdg")), None, XDG_LEGACY_APP_DIR_NAME, |path| {
				existing.iter().any(|item| item == path)
			}),
			Some(PathBuf::from("/xdg/omp"))
		);
	}

	#[test]
	fn xdg_agent_root_reads_only_its_own_category_variable() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let home = env::temp_dir().join(format!("aragent-dirs-xdg-category-{}", std::process::id()));
		let keys = [
			"HOME",
			"PI_CONFIG_DIR",
			"PI_CODING_AGENT_DIR",
			"ARAGENT_PROFILE",
			"OMP_PROFILE",
			"PI_PROFILE",
			"XDG_CONFIG_HOME",
			"XDG_DATA_HOME",
			"XDG_STATE_HOME",
			"XDG_CACHE_HOME",
		];
		let saved = keys.map(env::var_os);
		let config_home = home.join("config");
		let state_home = home.join("state");
		let _ = std::fs::remove_dir_all(&home);
		// `init-xdg` creates `$XDG_*_HOME/aragent`; only an existing dir pins.
		std::fs::create_dir_all(config_home.join(XDG_APP_DIR_NAME)).expect("config app dir");
		std::fs::create_dir_all(state_home.join(XDG_APP_DIR_NAME)).expect("state app dir");
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::set_var("HOME", &home);
			for key in &keys[1..] {
				env::remove_var(*key);
			}
			env::set_var("XDG_CONFIG_HOME", &config_home);
			env::set_var("XDG_STATE_HOME", &state_home);
		}
		let supported = xdg_supported();
		let state_root = xdg_agent_root(AgentDirCategory::State);
		// `XDG_CONFIG_HOME` is not an agent category, and unset
		// `XDG_DATA_HOME`/`XDG_CACHE_HOME` never pin.
		let data_root = xdg_agent_root(AgentDirCategory::Data);
		let cache_root = xdg_agent_root(AgentDirCategory::Cache);
		let subdir = root_subdir("sessions", AgentDirCategory::State);
		let fallback_subdir = config_root().join("sessions");
		// Only the existing `$XDG_STATE_HOME/aragent` pins; `init-xdg` is what
		// creates it. Removing it restores the config-root fallback.
		let _ = std::fs::remove_dir_all(state_home.join(XDG_APP_DIR_NAME));
		let missing_state_root = xdg_agent_root(AgentDirCategory::State);
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			for (key, value) in keys.into_iter().zip(saved) {
				match value {
					Some(value) => env::set_var(key, value),
					None => env::remove_var(key),
				}
			}
		}
		let _ = std::fs::remove_dir_all(&home);
		if supported {
			assert_eq!(state_root, Some(state_home.join(XDG_APP_DIR_NAME)));
			assert_eq!(subdir, state_home.join(XDG_APP_DIR_NAME).join("sessions"));
		} else {
			assert_eq!(state_root, None, "off XDG targets nothing pins");
			assert_eq!(subdir, fallback_subdir);
		}
		assert_eq!(data_root, None, "an unset XDG_DATA_HOME never pins");
		assert_eq!(cache_root, None, "an unset XDG_CACHE_HOME never pins");
		assert_eq!(missing_state_root, None, "an absent $XDG_STATE_HOME/aragent never pins");
		assert_ne!(
			state_root,
			Some(config_home.join(XDG_APP_DIR_NAME)),
			"XDG_CONFIG_HOME is not an agent category"
		);
	}

	#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
	#[test]
	fn xdg_roots_resolve_to_the_directories_init_xdg_creates() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let home = env::temp_dir().join(format!("aragent-dirs-xdg-{}", std::process::id()));
		let keys = [
			"HOME",
			"PI_CONFIG_DIR",
			"PI_CODING_AGENT_DIR",
			"ARAGENT_PROFILE",
			"OMP_PROFILE",
			"PI_PROFILE",
			"XDG_DATA_HOME",
			"XDG_STATE_HOME",
			"XDG_CACHE_HOME",
		];
		let saved = keys.map(env::var_os);
		let data = home.join("data");
		let state = home.join("state");
		let cache = home.join("cache");
		let _ = std::fs::remove_dir_all(&home);
		for dir in [&data, &state, &cache] {
			std::fs::create_dir_all(dir.join(XDG_APP_DIR_NAME)).expect("xdg app dir");
		}
		std::fs::create_dir_all(data.join(XDG_LEGACY_APP_DIR_NAME)).expect("legacy xdg app dir");
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe {
			env::set_var("HOME", &home);
			for key in &keys[1..] {
				env::remove_var(*key);
			}
			env::set_var("XDG_DATA_HOME", &data);
			env::set_var("XDG_STATE_HOME", &state);
			env::set_var("XDG_CACHE_HOME", &cache);
		}
		let roots = [
			xdg_agent_root(AgentDirCategory::Data),
			xdg_agent_root(AgentDirCategory::State),
			xdg_agent_root(AgentDirCategory::Cache),
		];
		let legacy = [
			xdg_legacy_agent_root(AgentDirCategory::Data),
			xdg_legacy_agent_root(AgentDirCategory::State),
			xdg_legacy_agent_root(AgentDirCategory::Cache),
		];
		let subdir = root_subdir("sessions", AgentDirCategory::Data);
		let worktrees = worktrees_root();
		unsafe {
			for (key, value) in keys.into_iter().zip(saved) {
				match value {
					Some(value) => env::set_var(key, value),
					None => env::remove_var(key),
				}
			}
		}
		let _ = std::fs::remove_dir_all(&home);
		// `arag config init-xdg` creates `$XDG_*_HOME/aragent` for these three.
		assert_eq!(roots[0], Some(data.join(XDG_APP_DIR_NAME)));
		assert_eq!(roots[1], Some(state.join(XDG_APP_DIR_NAME)));
		assert_eq!(roots[2], Some(cache.join(XDG_APP_DIR_NAME)));
		assert_eq!(legacy[0], Some(data.join(XDG_LEGACY_APP_DIR_NAME)));
		assert_eq!(legacy[1], None, "no `$XDG_STATE_HOME/omp` migration");
		assert_eq!(legacy[2], None, "no `$XDG_CACHE_HOME/omp` migration");
		assert_eq!(subdir, data.join(XDG_APP_DIR_NAME).join("sessions"));
		assert_eq!(worktrees, data.join(XDG_APP_DIR_NAME).join("wt"));
	}
}
