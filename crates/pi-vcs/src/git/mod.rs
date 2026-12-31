//! Git backend: gitoxide-powered repository operations.
//!
//! A git-CLI fallback is reserved for credential-bound network transfers
//! (push/fetch/clone) and reftable repositories, which no in-process
//! implementation can read yet.
//!
//! Repository discovery is a pure filesystem walk (no subprocess, no gix open):
//! it mirrors the battle-tested TypeScript walk it replaces — `.git` pointer
//! files, `commondir` indirection, reftable detection — and is cheap enough for
//! synchronous render paths.

mod cli;
mod diff;
mod mutate;
mod open;
mod patch;
mod read;
pub mod shadow;
use std::{
	ffi::OsStr,
	path::{Path, PathBuf},
	sync::Mutex,
};

pub use cli::{COMMAND_TIMEOUT, NETWORK_TIMEOUT, OUTPUT_LIMIT_BYTES, SYNC_TIMEOUT, clone};
pub use mutate::detach_git_dir;
pub use patch::{join_patches, validate_hunk_selections};
pub use shadow::{
	ShadowCapture, ShadowDiffPreview, ShadowLimits, ShadowPruneReport, ShadowRepo,
	ShadowRestoreReport, ShadowWorktreePreview,
};

use crate::{
	error::{Error, Result},
	types::{GitRepoInfo, LinkedWorktree},
};

/// Environment variable pinning the git executable used by CLI-backed
/// operations. Must name an absolute executable path.
pub const GIT_BIN_ENV: &str = "PI_GIT_BIN";

/// An opened git repository.
///
/// Construction is filesystem-only; the gitoxide handle is opened lazily on
/// first object/index access and shared across threads.
pub struct GitRepo {
	info:           GitRepoInfo,
	/// Absolute executable path used for CLI-backed operations. `None` when
	/// neither an explicit pin nor the environment profile resolved one; such
	/// operations fail with [`Error::Unavailable`] instead of spawning a bare
	/// `git` through `PATH`.
	git_bin:        Option<PathBuf>,
	/// Lazily opened gitoxide repository. `None` until an operation needs
	/// object database, index, or config access. Never populated for reftable
	/// repositories (operations route through the CLI fallback instead).
	/// Behind a mutex (audit A17) so hosts can release the retained
	/// handle between serialized operations; `OnceLock` could not be
	/// taken through `Arc`.
	pub(crate) gix: Mutex<Option<gix::ThreadSafeRepository>>,
}

impl std::fmt::Debug for GitRepo {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("GitRepo")
			.field("info", &self.info)
			.field("git_bin", &self.git_bin)
			.finish_non_exhaustive()
	}
}

impl GitRepo {
	/// Discover the repository containing `dir` by walking toward the root.
	///
	/// Returns `Ok(None)` when `dir` is outside any git repository, or when a
	/// `.git` pointer file is unreadable due to permissions (matching the
	/// historical wrapper, which treated that as "not a repo" rather than an
	/// error).
	pub fn discover(dir: &Path) -> Result<Option<Self>> {
		Self::discover_with_git_bin(dir, None)
	}

	/// Like [`GitRepo::discover`], pinning an explicit git executable.
	///
	/// `git_bin` must be an absolute executable path; it overrides environment
	/// profile resolution ([`GIT_BIN_ENV`], `$PREFIX/bin/git`, then absolute
	/// host `PATH` entries). Pass `None` to resolve from that environment
	/// profile. A bare `git` is never resolved at spawn time.
	pub fn discover_with_git_bin(dir: &Path, git_bin: Option<PathBuf>) -> Result<Option<Self>> {
		let Some(info) = discover_info(dir)? else {
			return Ok(None);
		};
		let git_bin = resolve_git_bin(git_bin)?;
		Ok(Some(Self { info, git_bin, gix: Mutex::new(None) }))
	}

	/// Like [`GitRepo::discover`], but errors with [`Error::NotARepository`]
	/// when `dir` is outside any repository.
	pub fn require(dir: &Path) -> Result<Self> {
		Self::require_with_git_bin(dir, None)
	}

	/// Like [`GitRepo::require`], pinning an explicit git executable.
	pub fn require_with_git_bin(dir: &Path, git_bin: Option<PathBuf>) -> Result<Self> {
		Self::discover_with_git_bin(dir, git_bin)?
			.ok_or_else(|| Error::NotARepository { path: dir.to_owned() })
	}

	/// Resolved absolute git executable for CLI-backed operations, if any.
	pub fn git_bin(&self) -> Option<&Path> {
		self.git_bin.as_deref()
	}

	/// Resolved repository metadata.
	pub const fn info(&self) -> &GitRepoInfo {
		&self.info
	}

	/// Checkout root (may be a linked worktree root).
	pub fn root(&self) -> &Path {
		&self.info.repo_root
	}

	/// Primary checkout root, or the shared common dir for bare-repo worktrees.
	pub fn primary_root(&self) -> PathBuf {
		if self
			.info
			.common_dir
			.file_name()
			.is_some_and(|name| name == ".git")
		{
			return self
				.info
				.common_dir
				.parent()
				.unwrap_or(&self.info.common_dir)
				.to_owned();
		}
		if self.is_linked_worktree() {
			return self.info.common_dir.clone();
		}
		self.info.repo_root.clone()
	}

	/// Linked-worktree metadata, or `None` for the primary checkout.
	pub fn linked_worktree(&self) -> Option<LinkedWorktree> {
		if !self.is_linked_worktree() {
			return None;
		}
		Some(LinkedWorktree {
			root:         self.info.repo_root.clone(),
			primary_root: self.primary_root(),
		})
	}

	/// Whether this checkout is a linked worktree sharing a primary repo's
	/// metadata through a `commondir` pointer file.
	pub fn is_linked_worktree(&self) -> bool {
		self.info.git_dir != self.info.common_dir && self.info.git_dir.join("commondir").is_file()
	}

	/// Whether refs live in the reftable format. Operations on such repos fall
	/// back to the git CLI for ref access.
	pub const fn is_reftable(&self) -> bool {
		self.info.is_reftable
	}

	/// Path of `dir` relative to the checkout root with a trailing slash —
	/// `git rev-parse --show-prefix` equivalent. Empty for the root itself;
	/// `None` when `dir` is outside the checkout.
	pub fn prefix_of(&self, dir: &Path) -> Option<String> {
		relative_prefix(&self.info.repo_root, dir)
	}
}
/// Discover repository metadata for `dir` without opening gitoxide.
pub fn discover_info(dir: &Path) -> Result<Option<GitRepoInfo>> {
	let mut current = std::path::absolute(dir)?;
	loop {
		let git_entry = current.join(".git");
		if let Some(entry) = entry_type(&git_entry) {
			match resolve_info(&current, &git_entry, entry) {
				Ok(Some(info)) => return Ok(Some(info)),
				Ok(None) => {},
				Err(err)
					if entry == EntryType::File
						&& err.kind() == std::io::ErrorKind::PermissionDenied =>
				{
					return Ok(None);
				},
				Err(err) => return Err(err.into()),
			}
		}
		if !current.pop() {
			return Ok(None);
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryType {
	Directory,
	File,
}

fn entry_type(path: &Path) -> Option<EntryType> {
	let meta = std::fs::metadata(path).ok()?;
	if meta.is_dir() {
		Some(EntryType::Directory)
	} else if meta.is_file() {
		Some(EntryType::File)
	} else {
		None
	}
}

fn resolve_info(
	repo_root: &Path,
	git_entry: &Path,
	entry: EntryType,
) -> std::io::Result<Option<GitRepoInfo>> {
	let git_dir = match entry {
		EntryType::Directory => git_entry.to_owned(),
		EntryType::File => {
			let content = std::fs::read_to_string(git_entry)?;
			let Some(target) = parse_gitdir_pointer(&content) else {
				return Ok(None);
			};
			let resolved = normalize_path(&git_entry.parent().unwrap_or(repo_root).join(target));
			if entry_type(&resolved) != Some(EntryType::Directory) {
				return Ok(None);
			}
			resolved
		},
	};
	let common_dir = resolve_common_dir(&git_dir);
	let is_reftable =
		read_optional(&common_dir.join("config")).is_some_and(|config| config_has_reftable(&config));
	Ok(Some(GitRepoInfo {
		repo_root: repo_root.to_owned(),
		git_entry_path: git_entry.to_owned(),
		head_path: git_dir.join("HEAD"),
		git_dir,
		common_dir,
		is_reftable,
	}))
}

/// Parse the `gitdir: <path>` pointer written into linked-worktree `.git`
/// files.
fn parse_gitdir_pointer(content: &str) -> Option<&str> {
	let rest = content.trim().strip_prefix("gitdir:")?;
	let target = rest.trim();
	(!target.is_empty()).then_some(target)
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
	match read_optional(&git_dir.join("commondir")) {
		Some(content) => {
			let relative = content.trim();
			if relative.is_empty() {
				git_dir.to_owned()
			} else {
				normalize_path(&git_dir.join(relative))
			}
		},
		None => git_dir.to_owned(),
	}
}

fn read_optional(path: &Path) -> Option<String> {
	std::fs::read_to_string(path).ok()
}

/// Lexically normalize `.`/`..` segments without touching the filesystem, so
/// relative `gitdir`/`commondir` pointers resolve the same way git does.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
	let mut out = PathBuf::new();
	for component in path.components() {
		match component {
			std::path::Component::CurDir => {},
			std::path::Component::ParentDir => {
				if !out.pop() {
					out.push(component);
				}
			},
			other => out.push(other),
		}
	}
	out
}
/// Return `dir` relative to `root` with a trailing slash.
pub(crate) fn relative_prefix(root: &Path, dir: &Path) -> Option<String> {
	let absolute = std::path::absolute(dir).ok()?;
	let relative = absolute.strip_prefix(root).ok()?;
	if relative.as_os_str().is_empty() {
		return Some(String::new());
	}
	let mut prefix = relative
		.to_string_lossy()
		.replace(std::path::MAIN_SEPARATOR, "/");
	prefix.push('/');
	Some(prefix)
}

/// Resolve the git executable to an absolute path without ever returning a
/// bare `git` name.
///
/// Precedence: explicit `git_bin`, [`GIT_BIN_ENV`], `$PREFIX/bin/git`, then
/// absolute entries of the platform environment profile's `PATH`. Explicit
/// pins and environment pins must point at an existing executable; profile
/// probing skips anything else.
pub fn resolve_git_bin(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
	if let Some(path) = explicit {
		return validate_configured_git_bin(path, "git_bin").map(Some);
	}
	let env_bin = std::env::var_os(GIT_BIN_ENV);
	let profile = pi_sys::env::platform_env(pi_sys::utf8_env_vars());
	let prefix = profile
		.get("PREFIX")
		.map(|value| OsStr::new(value.as_str()));
	let path_var = profile.get("PATH").map(|value| OsStr::new(value.as_str()));
	resolve_git_bin_from(env_bin.as_deref(), prefix, path_var)
}

fn resolve_git_bin_from(
	env_bin: Option<&OsStr>,
	prefix: Option<&OsStr>,
	path_var: Option<&OsStr>,
) -> Result<Option<PathBuf>> {
	if let Some(raw) = env_bin.filter(|value| !value.is_empty()) {
		return validate_configured_git_bin(PathBuf::from(raw), GIT_BIN_ENV).map(Some);
	}
	if let Some(prefix) = prefix.filter(|value| !value.is_empty()) {
		let prefix = Path::new(prefix);
		if prefix.is_absolute() {
			let candidate = prefix.join("bin").join(git_executable_name());
			if is_executable_file(&candidate) {
				return Ok(Some(candidate));
			}
		}
	}
	let Some(path_var) = path_var else {
		return Ok(None);
	};
	for dir in std::env::split_paths(path_var).filter(|dir| dir.is_absolute()) {
		let candidate = dir.join(git_executable_name());
		if is_executable_file(&candidate) {
			return Ok(Some(candidate));
		}
	}
	Ok(None)
}

fn validate_configured_git_bin(path: PathBuf, source: &str) -> Result<PathBuf> {
	if path.as_os_str().is_empty() || !path.is_absolute() {
		return Err(Error::backend(
			"git binary",
			format!("{source} must be an absolute path, got {}", path.display()),
		));
	}
	if !is_executable_file(&path) {
		return Err(Error::backend(
			"git binary",
			format!("{source} is not an executable file: {}", path.display()),
		));
	}
	Ok(path)
}

#[cfg(windows)]
const fn git_executable_name() -> &'static str {
	"git.exe"
}
#[cfg(not(windows))]
const fn git_executable_name() -> &'static str {
	"git"
}

fn is_executable_file(path: &Path) -> bool {
	let Ok(metadata) = std::fs::metadata(path) else {
		return false;
	};
	if !metadata.is_file() {
		return false;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		metadata.permissions().mode() & 0o111 != 0
	}
	#[cfg(not(unix))]
	{
		true
	}
}

/// Whether a git config file selects the reftable ref storage.
///
/// Minimal INI scan of `[extensions] refstorage`, honoring quoted values and
/// `;`/`#` comments outside quotes — enough to classify a repo without a full
/// config parser (reftable repos never reach gitoxide, so its parser is not
/// available for them by construction).
fn config_has_reftable(content: &str) -> bool {
	let mut in_extensions = false;
	for line in content.lines() {
		let line = strip_config_comment(line);
		let line = line.trim();
		if let Some(section) = line
			.strip_prefix('[')
			.and_then(|rest| rest.strip_suffix(']'))
		{
			in_extensions = section.trim().eq_ignore_ascii_case("extensions");
			continue;
		}
		if !in_extensions {
			continue;
		}
		let Some((key, value)) = line.split_once('=') else {
			continue;
		};
		if !key.trim().eq_ignore_ascii_case("refstorage") {
			continue;
		}
		let mut value = value.trim();
		if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
			value = value[1..value.len() - 1].trim();
		}
		let value = value.to_ascii_lowercase();
		if value == "reftable" || value.starts_with("reftable:") {
			return true;
		}
	}
	false
}

/// Truncate a config line at the first `;`/`#` outside double quotes.
fn strip_config_comment(line: &str) -> &str {
	let mut in_quotes = false;
	for (index, ch) in line.char_indices() {
		match ch {
			'"' => in_quotes = !in_quotes,
			';' | '#' if !in_quotes => return &line[..index],
			_ => {},
		}
	}
	line
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn reftable_detection_honors_quotes_and_comments() {
		assert!(config_has_reftable("[extensions]\n\trefStorage = reftable\n"));
		assert!(config_has_reftable("[extensions]\nrefstorage = \"reftable\" ; comment\n"));
		assert!(!config_has_reftable("[extensions]\nrefstorage = files\n"));
		assert!(!config_has_reftable("[core]\nrefstorage = reftable\n"));
		assert!(!config_has_reftable("[extensions]\n# refstorage = reftable\n"));
	}

	#[test]
	fn gitdir_pointer_parsing() {
		assert_eq!(
			parse_gitdir_pointer("gitdir: /a/b/.git/worktrees/x\n"),
			Some("/a/b/.git/worktrees/x")
		);
		assert_eq!(parse_gitdir_pointer("gitdir:../relative"), Some("../relative"));
		assert_eq!(parse_gitdir_pointer("not a pointer"), None);
		assert_eq!(parse_gitdir_pointer("gitdir:   "), None);
	}

	#[test]
	fn git_bin_resolution_requires_absolute_pins_and_absolute_profile_dirs() {
		assert!(resolve_git_bin_from(Some(OsStr::new("git")), None, None).is_err());

		let temp = tempfile::tempdir().unwrap();
		let bin_dir = temp.path().join("bin");
		std::fs::create_dir_all(&bin_dir).unwrap();
		let fake = bin_dir.join(git_executable_name());
		std::fs::write(&fake, b"#!/bin/sh\n").unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
		}

		let path_var = std::env::join_paths([bin_dir.as_path()]).unwrap();
		assert_eq!(
			resolve_git_bin_from(None, None, Some(path_var.as_os_str())).unwrap(),
			Some(fake.clone())
		);
		assert_eq!(
			resolve_git_bin_from(None, Some(temp.path().as_os_str()), None).unwrap(),
			Some(fake.clone())
		);
		assert_eq!(
			resolve_git_bin_from(Some(fake.as_os_str()), Some(temp.path().as_os_str()), None).unwrap(),
			Some(fake.clone())
		);

		// Relative PATH entries are ignored rather than resolved against cwd.
		let relative_only = std::env::join_paths([Path::new("bin")]).unwrap();
		assert_eq!(resolve_git_bin_from(None, None, Some(relative_only.as_os_str())).unwrap(), None);
		// Relative PREFIX is ignored rather than resolved against cwd.
		assert_eq!(resolve_git_bin_from(None, Some(OsStr::new(".")), None).unwrap(), None);
		assert_eq!(resolve_git_bin_from(None, None, None).unwrap(), None);
	}
}
