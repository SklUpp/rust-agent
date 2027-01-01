//! Unified contained-path resolution for the app-private workspace root.
//!
//! One implementation of the lexical check -> realpath -> recheck sequence
//! (OMP TS `contained-path.ts`), parameterized by the two axes the legacy
//! adapters differed on:
//! - [`AbsPath`]: how a leading `/` is treated (`Reject` for the workspace file
//!   APIs, `StripLeadingSlash` for file search, which accepts absolute-looking
//!   args as workspace-relative).
//! - [`Missing`]: whether a nonexistent tail is an error (`Fail`) or is
//!   returned joined under the deepest existing contained ancestor (`Ok`,
//!   file-search semantics; callers word their own not-found error).
//!
//! Lexical/escape wording is identical to both legacy surfaces
//! (`invalid workspace path`, `absolute paths are not allowed`,
//! `path must stay inside the workspace`, `path escapes the workspace`).
//! The remaining failures stay unworded ([`ContainError::NotFound`] /
//! [`ContainError::Io`]) so each surface keeps its own message via
//! [`ContainError::into_api_error`] (workspace wording) or a local map
//! (file-search wording).

use std::{
	fs, io,
	path::{Component, Path, PathBuf},
};

use aragent_engine::{ApiError, ErrorCode};

/// How an absolute input path is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbsPath {
	/// Any absolute path is rejected (`absolute paths are not allowed`).
	Reject,
	/// Leading `/`s are trimmed and the remainder is taken as
	/// workspace-relative; a bare `/` (nothing after the trim) is rejected
	/// with the same `absolute paths are not allowed` message.
	StripLeadingSlash,
}

/// How a path whose tail does not exist is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
	/// The full path must exist (canonicalize it: `NotFound` when missing).
	Fail,
	/// Return the joined path under the deepest existing ancestor that
	/// canonicalizes inside the root, so not-yet-created tails still get a
	/// contained path (and a symlinked parent escaping the root is still
	/// rejected, unlike the legacy lexical join).
	Ok,
}

/// Containment failure before surface wording is applied.
#[derive(Debug)]
pub enum ContainError {
	/// Lexical/escape rejection; the `ApiError` is already final wording.
	Api(ApiError),
	/// The path (or its canonical form) does not exist.
	NotFound,
	/// An underlying io failure (canonicalize, mkdir).
	Io(io::Error),
}

impl ContainError {
	/// Workspace-surface wording: `file not found` / `io error: …`.
	pub fn into_api_error(self) -> ApiError {
		match self {
			ContainError::Api(error) => error,
			ContainError::NotFound => ApiError::new(ErrorCode::NotFound, "file not found"),
			ContainError::Io(error) => crate::io_error(error),
		}
	}
}

fn invalid(message: &str) -> ContainError {
	ContainError::Api(ApiError::invalid_request(message.to_string()))
}

fn validate_guest_mount(mount: &str) -> io::Result<String> {
	fn invalid_mount(message: &'static str) -> io::Error {
		io::Error::new(io::ErrorKind::InvalidInput, message)
	}
	if mount.contains('\0') || !mount.starts_with('/') {
		return Err(invalid_mount("guest mount must be a non-empty absolute POSIX path"));
	}
	if mount.contains("//") {
		return Err(invalid_mount("guest mount must not contain empty components"));
	}
	let normalized = mount.trim_end_matches('/');
	if normalized.is_empty() {
		return Err(invalid_mount("guest mount must not be the filesystem root"));
	}
	if normalized
		.split('/')
		.skip(1)
		.any(|part| part.is_empty() || part == "." || part == "..")
	{
		return Err(invalid_mount("guest mount must not contain empty, `.` or `..` components"));
	}
	Ok(normalized.to_string())
}

/// A workspace root canonicalized once at construction; every resolution
/// rechecks containment against this canonical root.
#[derive(Clone, Debug)]
pub struct ContainedRoot {
	root:        PathBuf,
	guest_mount: Option<String>,
}

impl ContainedRoot {
	pub fn new(root: &Path) -> io::Result<Self> {
		Ok(Self { root: fs::canonicalize(root)?, guest_mount: None })
	}

	/// Construct with an optional POSIX guest mount (e.g. `/workspace`)
	/// that absolute guest paths are translated from. `None` preserves
	/// the legacy absolute-path handling exactly.
	pub fn with_guest_mount(root: &Path, guest_mount: Option<&str>) -> io::Result<Self> {
		let root = fs::canonicalize(root)?;
		let guest_mount = guest_mount.map(validate_guest_mount).transpose()?;
		Ok(Self { root, guest_mount })
	}

	pub fn guest_mount(&self) -> Option<&str> {
		self.guest_mount.as_deref()
	}

	pub fn root(&self) -> &Path {
		&self.root
	}

	/// Root-relative remainder of an absolute guest path under the
	/// configured mount, if it matches. Exact mount and trailing-slash
	/// forms map to the empty remainder (the root itself).
	fn guest_relative<'a>(&self, path: &'a str) -> Option<&'a str> {
		let mount = self.guest_mount.as_deref()?;
		if !Path::new(path).is_absolute() {
			return None;
		}
		let rest = path.strip_prefix(mount)?;
		if rest.is_empty() {
			Some("")
		} else if rest.starts_with('/') {
			Some(rest.trim_start_matches('/'))
		} else {
			None
		}
	}

	/// Pure lexical normalization to a root-relative path: `CurDir`
	/// components drop out, `Normal` components accumulate, parents and
	/// roots are rejected. When an absolute path matches the configured
	/// guest mount, its remainder under the mount is the relative path.
	/// The result may be empty (input `.`/`./`, or the guest mount
	/// itself), which callers interpret (workspace file APIs reject it,
	/// search resolves it to the root).
	pub fn lexical_relative(&self, path: &str, abs: AbsPath) -> Result<PathBuf, ContainError> {
		if path.is_empty() || path.contains('\0') {
			return Err(invalid("invalid workspace path"));
		}
		let candidate = if let Some(rest) = self.guest_relative(path) {
			rest
		} else {
			match abs {
				AbsPath::Reject => {
					if Path::new(path).is_absolute() {
						return Err(invalid("absolute paths are not allowed"));
					}
					path
				},
				AbsPath::StripLeadingSlash => {
					let stripped = path.trim_start_matches('/');
					if stripped.is_empty() {
						return Err(invalid("absolute paths are not allowed"));
					}
					stripped
				},
			}
		};
		let mut relative = PathBuf::new();
		for component in Path::new(candidate).components() {
			match component {
				Component::Normal(part) => relative.push(part),
				Component::CurDir => {},
				Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
					return Err(invalid("path must stay inside the workspace"));
				},
			}
		}
		Ok(relative)
	}

	/// Resolve `path` under the root: lexical check, then realpath of the
	/// path (or, for [`Missing::Ok`], of its deepest existing ancestor)
	/// with a containment recheck. [`Missing::Fail`] requires the full
	/// path to exist.
	pub fn relative(
		&self,
		path: &str,
		abs: AbsPath,
		missing: Missing,
	) -> Result<PathBuf, ContainError> {
		let relative = self.lexical_relative(path, abs)?;
		self.resolve_relative(&relative, missing)
	}

	/// The path must exist and stay inside the root. File-vs-directory
	/// checks stay with the caller (surface-specific messages).
	pub fn resolve_existing(&self, path: &str, abs: AbsPath) -> Result<PathBuf, ContainError> {
		self.relative(path, abs, Missing::Fail)
	}

	/// File-search sub-path resolution: `None`/blank is the root itself,
	/// a missing tail returns the contained joined path ([`Missing::Ok`]).
	pub fn resolve_sub(&self, sub: Option<&str>, abs: AbsPath) -> Result<PathBuf, ContainError> {
		let Some(sub) = sub.filter(|value| !value.trim().is_empty()) else {
			return Ok(self.root.clone());
		};
		// Models sometimes echo the host workspace root as an absolute
		// path even though prompts only carry a relative label. Treat an
		// absolute path under the canonical workspace root as relative
		// (same rule `resolve_cwd` applies) instead of stripping the
		// leading slash and looking for a nonexistent nested tree.
		if abs == AbsPath::StripLeadingSlash
			&& let Ok(rest) = Path::new(sub).strip_prefix(&self.root)
		{
			if rest.as_os_str().is_empty() {
				return Ok(self.root.clone());
			}
			if let Some(relative) = rest.to_str() {
				return self.relative(relative, AbsPath::Reject, Missing::Ok);
			}
		}
		self.relative(sub, abs, Missing::Ok)
	}

	/// Resolve `path`'s parent for a new-file write, creating missing
	/// parent directories one level at a time and rechecking canonical
	/// containment at every existing/created level. Non-guest absolute
	/// paths are rejected ([`AbsPath::Reject`]); absolute paths under a
	/// configured `guest_mount` translate to contained relative paths.
	/// Returns `(parent, file_name)`.
	pub fn resolve_parent_create(&self, path: &str) -> Result<(PathBuf, String), ContainError> {
		let relative = self.lexical_relative(path, AbsPath::Reject)?;
		if relative.as_os_str().is_empty() {
			return Err(invalid("invalid workspace path"));
		}
		let Some(file_name) = relative.file_name().and_then(|name| name.to_str()) else {
			return Err(invalid("invalid file name"));
		};
		let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
		let mut current = self.root.clone();
		for component in parent_relative.components() {
			let Component::Normal(part) = component else {
				return Err(invalid("invalid parent path"));
			};
			current.push(part);
			match fs::symlink_metadata(&current) {
				Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
					let canonical = fs::canonicalize(&current).map_err(ContainError::Io)?;
					if !canonical.starts_with(&self.root) {
						return Err(invalid("path escapes the workspace"));
					}
					current = canonical;
				},
				Ok(_) => return Err(invalid("parent is not a directory")),
				Err(error) if error.kind() == io::ErrorKind::NotFound => {
					fs::create_dir(&current).map_err(ContainError::Io)?;
					set_dir_mode(&current);
					let canonical = fs::canonicalize(&current).map_err(ContainError::Io)?;
					if !canonical.starts_with(&self.root) {
						return Err(invalid("path escapes the workspace"));
					}
					current = canonical;
				},
				Err(error) => return Err(ContainError::Io(error)),
			}
		}
		Ok((current, file_name.to_string()))
	}

	/// Resolve a `bash` `cwd` argument to a canonical directory inside
	/// the root. An absolute cwd must already be inside the root (it is
	/// canonicalized and rechecked, never used as-is); a guest-mount
	/// absolute cwd resolves through its contained relative path
	/// instead. A relative cwd resolves against the root with
	/// [`AbsPath::Reject`] lexical rules. Escapes are rejected, never
	/// clamped to the root.
	pub fn resolve_cwd(&self, cwd: &str) -> Result<PathBuf, ContainError> {
		if cwd.is_empty() || cwd.contains('\0') {
			return Err(invalid("invalid workspace path"));
		}
		let canonical = if Path::new(cwd).is_absolute() {
			if self.guest_relative(cwd).is_some() {
				let relative = self.lexical_relative(cwd, AbsPath::Reject)?;
				self.resolve_relative(&relative, Missing::Fail)?
			} else {
				fs::canonicalize(cwd).map_err(|error| {
					if error.kind() == io::ErrorKind::NotFound {
						ContainError::NotFound
					} else {
						ContainError::Io(error)
					}
				})?
			}
		} else {
			self.resolve_existing(cwd, AbsPath::Reject)?
		};
		if !canonical.starts_with(&self.root) {
			return Err(invalid("path escapes the workspace"));
		}
		if !canonical.is_dir() {
			return Err(invalid("path is not a directory"));
		}
		Ok(canonical)
	}

	fn resolve_relative(&self, relative: &Path, missing: Missing) -> Result<PathBuf, ContainError> {
		if relative.as_os_str().is_empty() {
			return Ok(self.root.clone());
		}
		// Realpath the deepest existing ancestor, recheck containment,
		// then re-append the not-yet-existing tail (`Missing::Ok`) or
		// fail (`Missing::Fail`, tail non-empty).
		let mut ancestor = self.root.join(relative);
		let mut tail: Vec<std::ffi::OsString> = Vec::new();
		loop {
			match fs::canonicalize(&ancestor) {
				Ok(canonical) => {
					if !canonical.starts_with(&self.root) {
						return Err(invalid("path escapes the workspace"));
					}
					if !tail.is_empty() && missing == Missing::Fail {
						return Err(ContainError::NotFound);
					}
					let mut resolved = canonical;
					for part in tail.iter().rev() {
						resolved.push(part);
					}
					return Ok(resolved);
				},
				Err(error)
					if error.kind() == io::ErrorKind::NotFound
						|| (error.kind() == io::ErrorKind::NotADirectory && missing == Missing::Ok) =>
				{
					if ancestor == self.root {
						return Err(ContainError::NotFound);
					}
					match ancestor.file_name() {
						Some(name) => {
							tail.push(name.to_os_string());
							ancestor.pop();
						},
						// The root itself vanished; nothing contained to join.
						None => return Err(ContainError::NotFound),
					}
				},
				Err(error) => return Err(ContainError::Io(error)),
			}
		}
	}
}

/// Created workspace dirs are private (`0o700`), matching the mode every
/// other app-private dir gets in `AppPrivateWorkspace::with_user_context_dir`.
pub(crate) fn set_dir_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
	}
	#[cfg(not(unix))]
	let _ = path;
}

#[cfg(test)]
mod tests {
	use aragent_engine::{FileSearch as _, Workspace as _};

	use super::*;
	use crate::{file_search::WalkerFileSearch, workspace::AppPrivateWorkspace};

	fn temp_root() -> PathBuf {
		std::env::temp_dir().join(format!("aragent-paths-{}", aragent_engine::unique_id("t")))
	}

	fn contained(root: &Path) -> ContainedRoot {
		fs::create_dir_all(root).expect("mkdir");
		ContainedRoot::new(root).expect("contained")
	}

	fn contained_with_guest_mount(root: &Path, guest_mount: Option<&str>) -> ContainedRoot {
		fs::create_dir_all(root).expect("mkdir");
		ContainedRoot::with_guest_mount(root, guest_mount).expect("contained")
	}

	fn api_message(error: ContainError) -> (ErrorCode, String) {
		let error = error.into_api_error();
		(error.code, error.message)
	}

	#[test]
	fn lexical_modes_and_rejections() {
		let root = temp_root();
		let contained = contained(&root);
		// Reject mode: absolute rejected, parents rejected, `.` segments dropped.
		assert_eq!(
			api_message(
				contained
					.lexical_relative("/etc/passwd", AbsPath::Reject)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "absolute paths are not allowed".to_string())
		);
		assert_eq!(
			api_message(
				contained
					.lexical_relative("../secret", AbsPath::Reject)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "path must stay inside the workspace".to_string())
		);
		assert_eq!(
			contained
				.lexical_relative("a/./b", AbsPath::Reject)
				.expect("curdir"),
			PathBuf::from("a/b")
		);
		assert!(
			contained
				.lexical_relative(".", AbsPath::Reject)
				.expect("dot")
				.as_os_str()
				.is_empty(),
			"bare dot normalizes to empty (caller decides)"
		);
		assert_eq!(
			api_message(contained.lexical_relative("", AbsPath::Reject).unwrap_err()),
			(ErrorCode::InvalidRequest, "invalid workspace path".to_string())
		);
		// Strip mode: leading slashes trimmed, bare slash still the absolute error.
		assert_eq!(
			contained
				.lexical_relative("/sub", AbsPath::StripLeadingSlash)
				.expect("strip"),
			PathBuf::from("sub")
		);
		assert_eq!(
			api_message(
				contained
					.lexical_relative("/", AbsPath::StripLeadingSlash)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "absolute paths are not allowed".to_string())
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn resolve_existing_requires_existing_contained_path() {
		let root = temp_root();
		let contained = contained(&root);
		fs::write(root.join("a.txt"), "x").expect("write");
		assert_eq!(
			contained
				.resolve_existing("a.txt", AbsPath::Reject)
				.expect("exists"),
			fs::canonicalize(root.join("a.txt")).expect("canonical")
		);
		assert!(matches!(
			contained.resolve_existing("missing.txt", AbsPath::Reject),
			Err(ContainError::NotFound)
		));
		assert_eq!(
			api_message(
				contained
					.resolve_existing("missing.txt", AbsPath::Reject)
					.unwrap_err()
			),
			(ErrorCode::NotFound, "file not found".to_string())
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[cfg(unix)]
	#[test]
	fn symlink_escape_rejected_in_both_missing_modes() {
		let root = temp_root();
		let outside = temp_root();
		let contained = contained(&root);
		fs::create_dir_all(&outside).expect("outside");
		fs::write(outside.join("secret.txt"), "secret").expect("outside file");
		std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
		for missing in [Missing::Fail, Missing::Ok] {
			assert_eq!(
				api_message(
					contained
						.relative("link/secret.txt", AbsPath::Reject, missing)
						.unwrap_err()
				),
				(ErrorCode::InvalidRequest, "path escapes the workspace".to_string()),
				"missing={missing:?}"
			);
		}
		// Missing tail under an escaping symlink is rejected too (the
		// legacy search join returned it unchecked; callers then failed
		// on existence, so this only tightens the error kind).
		assert_eq!(
			api_message(
				contained
					.relative("link/new.txt", AbsPath::Reject, Missing::Ok)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "path escapes the workspace".to_string())
		);
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&outside);
	}

	#[test]
	fn resolve_sub_blank_missing_and_existing() {
		let root = temp_root();
		let contained = contained(&root);
		fs::create_dir_all(root.join("sub")).expect("sub");
		fs::write(root.join("sub").join("f.txt"), "y").expect("file");
		let canonical_root = fs::canonicalize(&root).expect("canonical root");
		assert_eq!(
			contained
				.resolve_sub(None, AbsPath::StripLeadingSlash)
				.expect("none"),
			canonical_root
		);
		assert_eq!(
			contained
				.resolve_sub(Some("  "), AbsPath::StripLeadingSlash)
				.expect("blank"),
			canonical_root
		);
		assert_eq!(
			contained
				.resolve_sub(Some("."), AbsPath::StripLeadingSlash)
				.expect("dot"),
			canonical_root
		);
		assert_eq!(
			contained
				.resolve_sub(Some("sub/f.txt"), AbsPath::StripLeadingSlash)
				.expect("file"),
			fs::canonicalize(root.join("sub/f.txt")).expect("canonical")
		);
		// Missing tail: joined under the canonical existing ancestor.
		assert_eq!(
			contained
				.resolve_sub(Some("/nope/deep.txt"), AbsPath::StripLeadingSlash)
				.expect("missing"),
			canonical_root.join("nope/deep.txt")
		);
		// Absolute host path under the workspace root maps to the same
		// contained path as its relative form (subagent glob echo).
		let absolute_file = root.join("sub/f.txt");
		assert_eq!(
			contained
				.resolve_sub(Some(absolute_file.to_str().expect("utf8")), AbsPath::StripLeadingSlash)
				.expect("root absolute"),
			fs::canonicalize(root.join("sub/f.txt")).expect("canonical")
		);
		assert_eq!(
			contained
				.resolve_sub(Some(root.to_str().expect("utf8")), AbsPath::StripLeadingSlash)
				.expect("root itself"),
			canonical_root
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn resolve_parent_create_makes_dirs_and_checks_file_parents() {
		let root = temp_root();
		let contained = contained(&root);
		let canonical_root = fs::canonicalize(&root).expect("canonical root");
		let (parent, name) = contained
			.resolve_parent_create("a/b/c.txt")
			.expect("create parents");
		assert_eq!(parent, canonical_root.join("a/b"));
		assert_eq!(name, "c.txt");
		assert!(parent.is_dir(), "parents created");
		fs::write(root.join("plain.txt"), "x").expect("plain");
		assert_eq!(
			api_message(
				contained
					.resolve_parent_create("plain.txt/x.txt")
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "parent is not a directory".to_string())
		);
		assert_eq!(
			api_message(contained.resolve_parent_create("../x.txt").unwrap_err()),
			(ErrorCode::InvalidRequest, "path must stay inside the workspace".to_string())
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[cfg(unix)]
	#[test]
	fn resolve_parent_create_rejects_symlink_escape() {
		let root = temp_root();
		let outside = temp_root();
		let contained = contained(&root);
		fs::create_dir_all(&outside).expect("outside");
		std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
		assert_eq!(
			api_message(
				contained
					.resolve_parent_create("link/escape.txt")
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "path escapes the workspace".to_string())
		);
		assert!(!outside.join("escape.txt").exists());
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&outside);
	}

	#[test]
	fn resolve_cwd_clamps_absolute_and_relative() {
		let root = temp_root();
		let contained = contained(&root);
		fs::create_dir_all(root.join("sub")).expect("sub");
		let canonical_root = fs::canonicalize(&root).expect("canonical root");
		// Absolute inside, and relative against the root, both resolve.
		assert_eq!(
			contained
				.resolve_cwd(&canonical_root.join("sub").to_string_lossy())
				.expect("abs in"),
			canonical_root.join("sub")
		);
		assert_eq!(contained.resolve_cwd("sub").expect("rel"), canonical_root.join("sub"));
		assert_eq!(contained.resolve_cwd(".").expect("root"), canonical_root);
		// Absolute outside: rejected, never clamped to the root.
		let outside = std::env::temp_dir();
		assert_eq!(
			api_message(
				contained
					.resolve_cwd(&outside.to_string_lossy())
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "path escapes the workspace".to_string())
		);
		// Relative escape and missing dirs keep the workspace wording.
		assert_eq!(
			api_message(contained.resolve_cwd("../outside").unwrap_err()),
			(ErrorCode::InvalidRequest, "path must stay inside the workspace".to_string())
		);
		assert!(matches!(contained.resolve_cwd("missing"), Err(ContainError::NotFound)));
		// A regular file is not a cwd.
		fs::write(root.join("f.txt"), "x").expect("file");
		assert_eq!(
			api_message(contained.resolve_cwd("f.txt").unwrap_err()),
			(ErrorCode::InvalidRequest, "path is not a directory".to_string())
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn cross_surface_parity_modulo_abs_mode() {
		let root = temp_root();
		fs::create_dir_all(root.join("sub")).expect("sub");
		fs::write(root.join("sub").join("f.txt"), "y").expect("file");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let search = WalkerFileSearch::new(root.clone()).expect("search");
		let (_tx, cancel) = tokio::sync::watch::channel(false);

		// Same input, same error from both surfaces where the legacy
		// surfaces agreed (lexical parent escape).
		let read_error = workspace
			.read_text("../secret", None, None)
			.await
			.expect_err("read");
		let search_error = search
			.list_files(None, Some("../secret"), true, true, 10, cancel.clone())
			.await
			.expect_err("search");
		assert_eq!(
			(&read_error.code, &read_error.message),
			(&search_error.code, &search_error.message),
			"parent escape parity: {read_error:?} vs {search_error:?}"
		);

		// Abs mode is the intended difference: workspace rejects an
		// absolute path outright; search treats it as workspace-relative
		// (and then words its own not-found for the missing tail).
		let read_abs = workspace
			.read_text("/etc/passwd", None, None)
			.await
			.expect_err("read abs");
		assert_eq!(
			(read_abs.code, read_abs.message.as_str()),
			(ErrorCode::InvalidRequest, "absolute paths are not allowed")
		);
		let search_abs = search
			.list_files(None, Some("/etc/passwd"), true, true, 10, cancel.clone())
			.await
			.expect_err("search abs missing");
		assert_eq!(
			(search_abs.code, search_abs.message.as_str()),
			(ErrorCode::NotFound, "Path not found: /etc/passwd")
		);
		let listed = search
			.list_files(None, Some("/sub"), true, true, 10, cancel)
			.await
			.expect("search absolute sub")
			.paths;
		assert_eq!(listed, vec!["sub/f.txt".to_string()]);
		let _ = fs::remove_dir_all(&root);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn cross_surface_symlink_escape_parity() {
		let root = temp_root();
		let outside = temp_root();
		fs::create_dir_all(&root).expect("root");
		fs::create_dir_all(&outside).expect("outside");
		fs::write(outside.join("secret.txt"), "secret").expect("outside file");
		std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let search = WalkerFileSearch::new(root.clone()).expect("search");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let read_error = workspace
			.read_text("link/secret.txt", None, None)
			.await
			.expect_err("read");
		let search_error = search
			.list_files(None, Some("link/secret.txt"), true, true, 10, cancel)
			.await
			.expect_err("search");
		assert_eq!(
			(&read_error.code, &read_error.message),
			(&search_error.code, &search_error.message),
			"symlink escape parity: {read_error:?} vs {search_error:?}"
		);
		assert_eq!(read_error.message, "path escapes the workspace");
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&outside);
	}

	#[test]
	fn vanished_root_resolves_not_found_instead_of_escape() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let contained = ContainedRoot::new(&root).expect("contained");
		fs::remove_dir_all(&root).expect("remove root");
		assert!(matches!(
			contained.resolve_existing("f.txt", AbsPath::Reject),
			Err(ContainError::NotFound)
		));
		assert!(matches!(
			contained.relative("f.txt", AbsPath::Reject, Missing::Ok),
			Err(ContainError::NotFound)
		));
	}

	#[test]
	fn enotdir_is_io_in_fail_mode_and_tail_in_ok_mode() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		fs::write(root.join("plain.txt"), "x").expect("plain file");
		let contained = ContainedRoot::new(&root).expect("contained");
		assert!(matches!(
			contained.resolve_existing("plain.txt/x", AbsPath::Reject),
			Err(ContainError::Io(_))
		));
		assert_eq!(
			contained
				.relative("plain.txt/x", AbsPath::Reject, Missing::Ok)
				.expect("ok-mode tail"),
			root
				.canonicalize()
				.expect("canonical root")
				.join("plain.txt/x")
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn guest_mount_default_none_and_validation() {
		let root = temp_root();
		let contained = contained(&root);
		assert_eq!(contained.guest_mount(), None);
		assert_eq!(contained_with_guest_mount(&root, None).guest_mount(), None);
		// Trailing slashes normalize away.
		assert_eq!(
			contained_with_guest_mount(&root, Some("/workspace/")).guest_mount(),
			Some("/workspace")
		);
		// Legacy default: absolute guest paths still rejected.
		assert_eq!(
			api_message(
				contained
					.lexical_relative("/workspace/a", AbsPath::Reject)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "absolute paths are not allowed".to_string())
		);
		for mount in ["workspace", "/", "/a/../b", "//workspace", "/a//b", "/workspace//"] {
			let error = ContainedRoot::with_guest_mount(&root, Some(mount)).unwrap_err();
			assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "mount={mount:?}");
		}
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn guest_mount_lexical_translation() {
		let root = temp_root();
		let contained = contained_with_guest_mount(&root, Some("/workspace"));
		assert_eq!(contained.guest_mount(), Some("/workspace"));
		for abs in [AbsPath::Reject, AbsPath::StripLeadingSlash] {
			assert!(
				contained
					.lexical_relative("/workspace", abs)
					.expect("mount root")
					.as_os_str()
					.is_empty(),
				"abs={abs:?}"
			);
			assert!(
				contained
					.lexical_relative("/workspace/", abs)
					.expect("mount slash")
					.as_os_str()
					.is_empty(),
				"abs={abs:?}"
			);
			assert_eq!(
				contained
					.lexical_relative("/workspace/a/b.txt", abs)
					.expect("nested"),
				PathBuf::from("a/b.txt")
			);
		}
		assert_eq!(
			api_message(
				contained
					.lexical_relative("/workspace/../x", AbsPath::Reject)
					.unwrap_err()
			),
			(ErrorCode::InvalidRequest, "path must stay inside the workspace".to_string())
		);
		// Non-matching absolutes keep legacy wording in Reject mode...
		for path in ["/other", "/workspace2/x"] {
			assert_eq!(
				api_message(
					contained
						.lexical_relative(path, AbsPath::Reject)
						.unwrap_err()
				),
				(ErrorCode::InvalidRequest, "absolute paths are not allowed".to_string()),
				"path={path:?}"
			);
		}
		// ...and legacy stripping in StripLeadingSlash mode.
		assert_eq!(
			contained
				.lexical_relative("/other/x", AbsPath::StripLeadingSlash)
				.expect("strip non-match"),
			PathBuf::from("other/x")
		);
		assert_eq!(
			contained
				.lexical_relative("/workspace2/x", AbsPath::StripLeadingSlash)
				.expect("strip prefix"),
			PathBuf::from("workspace2/x")
		);
		// Relative paths unchanged.
		assert_eq!(
			contained
				.lexical_relative("a/b.txt", AbsPath::Reject)
				.expect("relative"),
			PathBuf::from("a/b.txt")
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn guest_mount_resolve_existing_and_parent_create() {
		let root = temp_root();
		let contained = contained_with_guest_mount(&root, Some("/workspace"));
		fs::write(root.join("file.txt"), "x").expect("file");
		let canonical_root = fs::canonicalize(&root).expect("canonical root");
		assert_eq!(
			contained
				.resolve_existing("/workspace/file.txt", AbsPath::Reject)
				.expect("exists"),
			canonical_root.join("file.txt")
		);
		let (parent, name) = contained
			.resolve_parent_create("/workspace/dir/new.txt")
			.expect("create parents");
		assert_eq!(parent, canonical_root.join("dir"));
		assert_eq!(name, "new.txt");
		assert!(parent.is_dir(), "parents created");
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn guest_mount_resolve_cwd() {
		let root = temp_root();
		let contained = contained_with_guest_mount(&root, Some("/workspace"));
		fs::create_dir_all(root.join("sub")).expect("sub");
		let canonical_root = fs::canonicalize(&root).expect("canonical root");
		assert_eq!(
			contained.resolve_cwd("/workspace/sub").expect("guest sub"),
			canonical_root.join("sub")
		);
		assert_eq!(contained.resolve_cwd("/workspace").expect("guest root"), canonical_root);
		assert_eq!(
			contained
				.resolve_cwd("/workspace/")
				.expect("guest root slash"),
			canonical_root
		);
		assert_eq!(
			api_message(contained.resolve_cwd("/workspace/../x").unwrap_err()),
			(ErrorCode::InvalidRequest, "path must stay inside the workspace".to_string())
		);
		assert!(matches!(contained.resolve_cwd("/workspace/missing"), Err(ContainError::NotFound)));
		// Non-matching absolute host path inside root still works.
		assert_eq!(
			contained
				.resolve_cwd(&canonical_root.join("sub").to_string_lossy())
				.expect("host abs"),
			canonical_root.join("sub")
		);
		assert_eq!(contained.resolve_cwd("sub").expect("relative"), canonical_root.join("sub"));
		let _ = fs::remove_dir_all(&root);
	}

	#[cfg(unix)]
	#[test]
	fn guest_mount_resolve_cwd_rejects_symlink_escape() {
		let root = temp_root();
		let outside = temp_root();
		let contained = contained_with_guest_mount(&root, Some("/workspace"));
		fs::create_dir_all(&outside).expect("outside");
		std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
		assert_eq!(
			api_message(contained.resolve_cwd("/workspace/link").unwrap_err()),
			(ErrorCode::InvalidRequest, "path escapes the workspace".to_string())
		);
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&outside);
	}
}
