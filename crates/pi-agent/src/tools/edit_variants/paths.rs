//! Path resolution shared by the non-hashline edit engines.
//!
//! Mirrors upstream `resolveEditPath`: authored paths resolve against the
//! session cwd; when a path that must exist is missing, a unique workspace
//! suffix match is used. Internal URL schemes are refused unless a mounted
//! [`InternalUrlRouter`] can handle them and the handler is writable (see
//! [`resolve_edit_path_with_router`]). Engines call the router-aware variant;
//! [`resolve_edit_path`] remains the filesystem-only wrapper.

use std::{
	collections::HashSet,
	path::{Path, PathBuf},
};

use tokio_util::sync::CancellationToken;

use crate::tool::ToolError;
use crate::tools::internal_urls::{self, InternalUrlRouter, UrlScope};

pub use crate::state::lexical_normalize;

/// Internal schemes the TypeScript `edit` tool routes through
/// `InternalUrlRouter` / `resolvePlanPath`.

const INTERNAL_SCHEMES: [&str; 9] = [
	"agent://",
	"artifact://",
	"skill://",
	"rule://",
	"security://",
	"local://",
	"mcp://",
	"ssh://",
	"vault://",
];

/// Directories skipped by the workspace suffix search.
const SKIP_DIRS: [&str; 8] = [".git", "node_modules", "target", ".venv", "venv", "dist", "build", ".cache"];
const SUFFIX_SEARCH_MAX_FILES: usize = 5000;

/// Scheme of a path when it is one of the internal URLs a host must route.
pub fn internal_url_scheme(path: &str) -> Option<&'static str> {
	let normalized = normalize_local_scheme(path.trim());
	INTERNAL_SCHEMES
		.iter()
		.copied()
		.find(|prefix| normalized.starts_with(prefix))
}

/// Refuse an internal URL before any filesystem call.
pub fn ensure_no_internal_scheme(path: &str) -> Result<(), ToolError> {
	if let Some(prefix) = internal_url_scheme(path) {
		return Err(ToolError::ExecutionFailed(format!(
			"Path \"{path}\" uses internal scheme \"{prefix}\" and must be resolved through the proper protocol handler, not as a filesystem path."
		)));
	}
	Ok(())
}

/// `local:/x` collapses to `local://x` under Node's path handling; match it so
/// the scheme check cannot be bypassed by one slash.
fn normalize_local_scheme(path: &str) -> String {
	if let Some(rest) = path.strip_prefix("local:/")
		&& !rest.starts_with('/')
	{
		return format!("local://{rest}");
	}
	path.to_string()
}

/// Expand a leading `~` to `$HOME` and strip wrapping quotes.
pub fn expand_path(raw: &str) -> String {
	let trimmed = raw.trim();
	let unquoted = if trimmed.len() > 1
		&& ((trimmed.starts_with('"') && trimmed.ends_with('"'))
			|| (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
	{
		&trimmed[1..trimmed.len() - 1]
	} else {
		trimmed
	};
	if unquoted == "~" {
		return home_dir().to_string_lossy().into_owned();
	}
	if let Some(rest) = unquoted.strip_prefix("~/") {
		return home_dir().join(rest).to_string_lossy().into_owned();
	}
	unquoted.to_string()
}

fn home_dir() -> PathBuf {
	std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Resolve `path` against `cwd` and normalize `.`/`..` lexically.
pub fn resolve_to_cwd(path: &str, cwd: &Path) -> PathBuf {
	let expanded = expand_path(path);
	let candidate = Path::new(&expanded);
	let joined = if candidate.is_absolute() { candidate.to_path_buf() } else { cwd.join(candidate) };
	lexical_normalize(&joined)
}

/// Resolved edit target: a filesystem path, or a writable internal URL that
/// must be applied through [`InternalUrlRouter::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditPath {
	Filesystem {
		absolute: PathBuf,
		display:  String,
	},
	/// Writable internal URL with no local backing file.
	Internal {
		url: String,
	},
}

impl EditPath {
	/// Authored or resolved display path for messages and details.
	pub fn display(&self) -> &str {
		match self {
			Self::Filesystem { display, .. } => display,
			Self::Internal { url } => url,
		}
	}
}

/// Read the text behind a writable internal URL through its handler.
pub async fn read_internal_url(
	url: &str,
	cwd: &Path,
	token: &CancellationToken,
	router: &InternalUrlRouter,
	scope: Option<&UrlScope>,
) -> Result<String, ToolError> {
	let default_scope = UrlScope::default();
	let scope = scope.unwrap_or(&default_scope);
	router
		.resolve(url, &scope.resolve_context(cwd, token))
		.await
		.map(|resource| resource.content)
		.map_err(|message| ToolError::ExecutionFailed(format!("Failed to read {url}: {message}")))
}

/// Write text to a writable internal URL through its handler.
pub async fn write_internal_url(
	url: &str,
	content: &str,
	cwd: &Path,
	token: &CancellationToken,
	router: &InternalUrlRouter,
	scope: Option<&UrlScope>,
) -> Result<(), ToolError> {
	let default_scope = UrlScope::default();
	let scope = scope.unwrap_or(&default_scope);
	router
		.write(url, content, &scope.write_context(cwd, token))
		.await
		.map_err(|message| ToolError::ExecutionFailed(format!("Failed to write {url}: {message}")))
}

/// Resolve the authored path for an edit call (filesystem only).
///
/// Thin wrapper over [`resolve_edit_path_with_router`] with no router mounted:
/// internal schemes keep the refuse error. `must_exist` mirrors upstream:
/// create paths are not suffix-searched. Returns `(absolute, display)`.
pub async fn resolve_edit_path(
	authored: &str,
	cwd: &Path,
	must_exist: bool,
	token: &CancellationToken,
) -> Result<(PathBuf, String), ToolError> {
	match resolve_edit_path_with_router(authored, cwd, must_exist, token, None, None).await? {
		EditPath::Filesystem { absolute, display } => Ok((absolute, display)),
		EditPath::Internal { url } => Err(ToolError::ExecutionFailed(format!(
			"Path \"{url}\" uses an internal scheme and must be resolved through the proper protocol handler, not as a filesystem path."
		))),
	}
}

/// Resolve an edit path, optionally routing writable internal URLs.
///
/// When `authored` is an internal scheme:
/// - `router` missing → same refuse error as [`ensure_no_internal_scheme`]
/// - router present but `!can_handle` → refuse / unknown protocol
/// - handler not writable → read-only error
/// - writable with `source_path` → [`EditPath::Filesystem`]
/// - writable without backing file → [`EditPath::Internal`]
pub async fn resolve_edit_path_with_router(
	authored: &str,
	cwd: &Path,
	must_exist: bool,
	token: &CancellationToken,
	router: Option<&InternalUrlRouter>,
	scope: Option<&UrlScope>,
) -> Result<EditPath, ToolError> {
	if authored.trim().is_empty() {
		return Err(ToolError::InvalidArguments("path must not be empty".to_string()));
	}
	if let Some(prefix) = internal_url_scheme(authored) {
		let Some(router) = router else {
			return Err(ToolError::ExecutionFailed(format!(
				"Path \"{authored}\" uses internal scheme \"{prefix}\" and must be resolved through the proper protocol handler, not as a filesystem path."
			)));
		};
		if !router.can_handle(authored) {
			let scheme = internal_urls::scheme_of(authored).unwrap_or_else(|| {
				prefix.trim_end_matches("://").to_string()
			});
			return Err(ToolError::ExecutionFailed(internal_urls::unknown_protocol_error(
				&scheme,
				&router.schemes(),
			)));
		}
		let default_scope = UrlScope::default();
		let scope = scope.unwrap_or(&default_scope);
		let resource = router
			.resolve(authored, &scope.resolve_context(cwd, token))
			.await
			.map_err(ToolError::ExecutionFailed)?;
		if !resource.writable {
			let scheme = internal_urls::scheme_of(authored).unwrap_or_else(|| {
				prefix.trim_end_matches("://").to_string()
			});
			return Err(ToolError::ExecutionFailed(internal_urls::read_only_error(&scheme)));
		}
		if let Some(absolute) = resource.source_path {
			return Ok(EditPath::Filesystem {
				absolute,
				display: authored.trim().to_string(),
			});
		}
		return Ok(EditPath::Internal {
			url: authored.trim().to_string(),
		});
	}

	let absolute = resolve_to_cwd(authored, cwd);
	if !must_exist || tokio::fs::metadata(&absolute).await.is_ok() {
		return Ok(EditPath::Filesystem {
			absolute,
			display: authored.trim().to_string(),
		});
	}
	if token.is_cancelled() {
		return Err(ToolError::Aborted("edit cancelled".to_string()));
	}
	if let Some(relative) = unique_workspace_suffix(authored, cwd, token).await? {
		let absolute = resolve_to_cwd(&relative, cwd);
		return Ok(EditPath::Filesystem {
			absolute,
			display: relative,
		});
	}
	Ok(EditPath::Filesystem {
		absolute,
		display: authored.trim().to_string(),
	})
}

/// Find a single workspace file whose path ends with the authored suffix.
async fn unique_workspace_suffix(
	authored: &str,
	cwd: &Path,
	token: &CancellationToken,
) -> Result<Option<String>, ToolError> {
	let suffix = expand_path(authored).replace('\\', "/");
	let suffix = suffix.trim_start_matches("./").to_string();
	if suffix.is_empty() || Path::new(&suffix).is_absolute() {
		return Ok(None);
	}
	let root = cwd.to_path_buf();
	let search_token = token.clone();
	let found = tokio::task::spawn_blocking(move || walk_suffix(&root, &suffix, &search_token))
		.await
		.map_err(|err| ToolError::ExecutionFailed(format!("workspace suffix search failed: {err}")))?;
	Ok(found)
}

fn walk_suffix(root: &Path, suffix: &str, token: &CancellationToken) -> Option<String> {
	let mut stack = vec![root.to_path_buf()];
	let mut seen = HashSet::new();
	let mut files = 0usize;
	let mut found: Option<String> = None;
	while let Some(dir) = stack.pop() {
		if token.is_cancelled() || files >= SUFFIX_SEARCH_MAX_FILES {
			break;
		}
		let Ok(entries) = std::fs::read_dir(&dir) else { continue };
		for entry in entries.flatten() {
			if token.is_cancelled() {
				break;
			}
			let path = entry.path();
			let Ok(file_type) = entry.file_type() else { continue };
			if file_type.is_dir() {
				let name = entry.file_name();
				let name = name.to_string_lossy().to_string();
				if SKIP_DIRS.contains(&name.as_str()) || name.starts_with('.') {
					continue;
				}
				stack.push(path);
				continue;
			}
			if !file_type.is_file() {
				continue;
			}
			files += 1;
			let Ok(relative) = path.strip_prefix(root) else { continue };
			let relative = relative.to_string_lossy().replace('\\', "/");
			if relative.ends_with(suffix) {
				if !seen.insert(relative.clone()) || found.is_some() {
					// A second match makes the suffix ambiguous.
					return None;
				}
				found = Some(relative);
			}
		}
	}
	found
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn internal_schemes_are_refused() {
		assert!(ensure_no_internal_scheme("artifact://out").is_err());
		assert!(ensure_no_internal_scheme("local:/tmp/x").is_err());
		assert!(ensure_no_internal_scheme("ssh://host/file").is_err());
		assert!(ensure_no_internal_scheme("src/main.rs").is_ok());
	}

	#[test]
	fn lexical_resolution() {
		let cwd = Path::new("/work/tree");
		assert_eq!(resolve_to_cwd("./a/../b.rs", cwd), PathBuf::from("/work/tree/b.rs"));
		assert_eq!(resolve_to_cwd("/abs/x.rs", cwd), PathBuf::from("/abs/x.rs"));
	}
}
