use std::{
	fs,
	io::{Read, Write},
	path::{Component, Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
};

use async_trait::async_trait;
use mini_agent::{ApiError, ErrorCode, Result, Workspace};

const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;
const FILE_MODE: u32 = 0o600;

pub struct AppPrivateWorkspace {
	root: PathBuf,
}

impl AppPrivateWorkspace {
	pub fn new(root: PathBuf) -> Result<Self> {
		fs::create_dir_all(&root).map_err(io_error)?;
		set_dir_mode(&root);
		let root = fs::canonicalize(&root).map_err(io_error)?;
		Ok(Self { root })
	}

	#[must_use]
	pub fn root(&self) -> &Path {
		&self.root
	}

	fn relative(path: &str) -> Result<PathBuf> {
		if path.is_empty() || path.contains('\0') {
			return Err(ApiError::invalid_request("invalid workspace path"));
		}
		let candidate = Path::new(path);
		if candidate.is_absolute() {
			return Err(ApiError::invalid_request("absolute paths are not allowed"));
		}
		let mut relative = PathBuf::new();
		for component in candidate.components() {
			match component {
				Component::Normal(part) => relative.push(part),
				Component::CurDir => {},
				Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
					return Err(ApiError::invalid_request("path must stay inside the workspace"));
				},
			}
		}
		if relative.as_os_str().is_empty() {
			return Err(ApiError::invalid_request("invalid workspace path"));
		}
		Ok(relative)
	}

	fn resolve_existing(&self, path: &str) -> Result<PathBuf> {
		let relative = Self::relative(path)?;
		let joined = self.root.join(relative);
		let canonical = fs::canonicalize(&joined).map_err(|error| {
			if error.kind() == std::io::ErrorKind::NotFound {
				ApiError::new(ErrorCode::NotFound, "file not found")
			} else {
				io_error(error)
			}
		})?;
		if !canonical.starts_with(&self.root) {
			return Err(ApiError::invalid_request("path escapes the workspace"));
		}
		if !canonical.is_file() {
			return Err(ApiError::invalid_request("path is not a regular file"));
		}
		Ok(canonical)
	}

	fn resolve_parent(&self, path: &str) -> Result<(PathBuf, String)> {
		let relative = Self::relative(path)?;
		let Some(file_name) = relative.file_name().and_then(|name| name.to_str()) else {
			return Err(ApiError::invalid_request("invalid file name"));
		};
		let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
		let mut current = self.root.clone();
		for component in parent_relative.components() {
			let Component::Normal(part) = component else {
				return Err(ApiError::invalid_request("invalid parent path"));
			};
			current.push(part);
			match fs::symlink_metadata(&current) {
				Ok(metadata) => {
					if metadata.file_type().is_symlink() {
						let canonical = fs::canonicalize(&current).map_err(io_error)?;
						if !canonical.starts_with(&self.root) {
							return Err(ApiError::invalid_request("path escapes the workspace"));
						}
						current = canonical;
					} else if !metadata.is_dir() {
						return Err(ApiError::invalid_request("parent is not a directory"));
					} else {
						let canonical = fs::canonicalize(&current).map_err(io_error)?;
						if !canonical.starts_with(&self.root) {
							return Err(ApiError::invalid_request("path escapes the workspace"));
						}
						current = canonical;
					}
				},
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
					fs::create_dir(&current).map_err(io_error)?;
					set_dir_mode(&current);
					let canonical = fs::canonicalize(&current).map_err(io_error)?;
					if !canonical.starts_with(&self.root) {
						return Err(ApiError::invalid_request("path escapes the workspace"));
					}
					current = canonical;
				},
				Err(error) => return Err(io_error(error)),
			}
		}
		Ok((current, file_name.to_string()))
	}

	fn resolve_new_file(&self, path: &str) -> Result<PathBuf> {
		let (parent, file_name) = self.resolve_parent(path)?;
		let target = parent.join(&file_name);
		match fs::symlink_metadata(&target) {
			Ok(metadata) => {
				if metadata.file_type().is_symlink() || !metadata.is_file() {
					return Err(ApiError::invalid_request("target is not a regular file"));
				}
			},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		Ok(target)
	}
}

#[async_trait]
impl Workspace for AppPrivateWorkspace {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<usize>,
		limit: Option<usize>,
	) -> Result<String> {
		let target = self.resolve_existing(path)?;
		let text = read_bounded(&target, "file is too large to read")?;
		if offset.is_none() && limit.is_none() {
			return Ok(text);
		}
		let skip = offset.unwrap_or(0);
		let take = limit.unwrap_or(usize::MAX);
		let selected = text.lines().skip(skip).take(take).collect::<Vec<_>>().join("\n");
		Ok(selected)
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		let target = self.resolve_new_file(path)?;
		write_atomic(&self.root, &target, content.as_bytes()).await
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		if old.is_empty() {
			return Err(ApiError::invalid_request("old text must not be empty"));
		}
		let target = self.resolve_existing(path)?;
		let text = read_bounded(&target, "file is too large to edit")?;
		let matches = text.matches(old).count();
		if matches != 1 {
			return Err(ApiError::invalid_request(format!(
				"expected exactly one match, found {matches}"
			)));
		}
		let replaced = text.replacen(old, new, 1);
		write_atomic(&self.root, &target, replaced.as_bytes()).await
	}
}

/// Read a file with a hard cap of `MAX_READ_BYTES`, rejecting files that grow
/// past the cap instead of reading them unboundedly into memory.
fn read_bounded(target: &Path, too_large_message: &str) -> Result<String> {
	let file = fs::File::open(target).map_err(io_error)?;
	let mut reader = file.take(MAX_READ_BYTES + 1);
	let mut bytes = Vec::new();
	reader.read_to_end(&mut bytes).map_err(|error| {
		if error.kind() == std::io::ErrorKind::InvalidData {
			ApiError::invalid_request("file is not valid UTF-8")
		} else {
			io_error(error)
		}
	})?;
	if bytes.len() as u64 > MAX_READ_BYTES {
		return Err(ApiError::invalid_request(too_large_message));
	}
	String::from_utf8(bytes).map_err(|_| ApiError::invalid_request("file is not valid UTF-8"))
}

// Atomic-write helpers adapted from `crates/pi-agent/src/tools/mod.rs`
// (`write_atomic_with_mode` / `write_atomic_sync` and their guards), keeping
// the same exclusive-temp, fsync, mode-before-rename, and cancellation-safe
// commit semantics.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Guard that removes a temporary file on drop unless disarmed.
struct TempFileGuard {
	path: Option<PathBuf>,
}

impl TempFileGuard {
	fn new(path: PathBuf) -> Self {
		Self { path: Some(path) }
	}

	fn disarm(&mut self) {
		self.path = None;
	}
}

impl Drop for TempFileGuard {
	fn drop(&mut self) {
		if let Some(path) = self.path.take() {
			let _ = std::fs::remove_file(path);
		}
	}
}

#[derive(Default)]
struct CommitState {
	cancelled: bool,
	committed: bool,
}

fn set_dir_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		mode.map(std::fs::Permissions::from_mode)
	}
	#[cfg(not(unix))]
	{
		let _ = mode;
		None
	}
}

fn create_exclusive_temp(
	target: &Path,
	existing_permissions: &Option<std::fs::Permissions>,
) -> std::io::Result<(PathBuf, std::fs::File)> {
	let dir = target
		.parent()
		.filter(|p| !p.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));

	#[cfg(unix)]
	let mode = match existing_permissions {
		Some(perms) => {
			use std::os::unix::fs::PermissionsExt;
			perms.mode() & 0o777
		},
		None => 0o600,
	};

	for _ in 0..64 {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(0, |d| d.as_nanos() as u64);
		let tag = nanos
			.wrapping_mul(0x517c_c1b7_2722_0a95)
			.wrapping_add(TEMP_COUNTER.fetch_add(1, Ordering::Relaxed))
			.wrapping_add((std::process::id() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
		let path = dir.join(format!(".mini-{tag:016x}.tmp"));

		let mut options = std::fs::OpenOptions::new();
		options.write(true).create_new(true);

		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(mode);
		}

		match options.open(&path) {
			Ok(file) => return Ok((path, file)),
			Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
			Err(err) => return Err(err),
		}
	}
	Err(std::io::Error::new(
		std::io::ErrorKind::AlreadyExists,
		"could not allocate a unique temporary file",
	))
}

fn write_atomic_sync(
	real_target: &Path,
	bytes: &[u8],
	cancelled: &AtomicBool,
	commit_state: &Arc<Mutex<CommitState>>,
	permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
	if cancelled.load(Ordering::SeqCst) {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}

	let (temp_path, mut temp_file) = create_exclusive_temp(real_target, &permissions)?;
	let mut guard = TempFileGuard::new(temp_path.clone());

	for chunk in bytes.chunks(64 * 1024) {
		if cancelled.load(Ordering::SeqCst) {
			return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
		}
		temp_file.write_all(chunk)?;
	}
	temp_file.flush()?;
	temp_file.sync_all()?;

	if cancelled.load(Ordering::SeqCst) {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}

	if let Some(perms) = permissions {
		std::fs::set_permissions(&temp_path, perms)?;
	}

	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
	}
	#[cfg(not(unix))]
	let _ = path;
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_root() -> PathBuf {
		std::env::temp_dir().join(format!("mini-workspace-{}", mini_agent::unique_id("t")))
	}

	#[test]
	fn rejects_parent_and_absolute_paths() {
		assert!(AppPrivateWorkspace::relative("../secret").is_err());
		assert!(AppPrivateWorkspace::relative("/etc/passwd").is_err());
		assert!(AppPrivateWorkspace::relative("a/./b").is_ok());
	}
}
