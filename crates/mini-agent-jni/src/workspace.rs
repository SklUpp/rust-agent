use std::{
	fs,
	io::Write,
	path::{Component, Path, PathBuf},
};

use async_trait::async_trait;
use mini_agent::{ApiError, ErrorCode, Result, Workspace, unique_id};

const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;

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
		let metadata = fs::metadata(&target).map_err(io_error)?;
		if metadata.len() > MAX_READ_BYTES {
			return Err(ApiError::invalid_request("file is too large to read"));
		}
		let text = fs::read_to_string(&target).map_err(|error| {
			if error.kind() == std::io::ErrorKind::InvalidData {
				ApiError::invalid_request("file is not valid UTF-8")
			} else {
				io_error(error)
			}
		})?;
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
		write_atomic(&target, content)
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		if old.is_empty() {
			return Err(ApiError::invalid_request("old text must not be empty"));
		}
		let target = self.resolve_existing(path)?;
		let metadata = fs::metadata(&target).map_err(io_error)?;
		if metadata.len() > MAX_READ_BYTES {
			return Err(ApiError::invalid_request("file is too large to edit"));
		}
		let text = fs::read_to_string(&target).map_err(io_error)?;
		let matches = text.matches(old).count();
		if matches != 1 {
			return Err(ApiError::invalid_request(format!(
				"expected exactly one match, found {matches}"
			)));
		}
		let replaced = text.replacen(old, new, 1);
		write_atomic(&target, &replaced)
	}
}

fn write_atomic(target: &Path, content: &str) -> Result<()> {
	let parent = target
		.parent()
		.ok_or_else(|| ApiError::internal("target has no parent directory"))?;
	let temp_path = parent.join(format!(".mini-tmp-{}", unique_id("w")));
	let mut file = fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&temp_path)
		.map_err(io_error)?;
	let result = (|| -> Result<()> {
		file.write_all(content.as_bytes()).map_err(io_error)?;
		file.sync_all().map_err(io_error)?;
		set_file_mode(&temp_path);
		fs::rename(&temp_path, target).map_err(io_error)?;
		if let Ok(directory) = fs::File::open(parent) {
			let _ = directory.sync_all();
		}
		Ok(())
	})();
	if result.is_err() {
		let _ = fs::remove_file(&temp_path);
	}
	result
}

fn io_error(error: std::io::Error) -> ApiError {
	ApiError::internal(format!("workspace error: {error}"))
}

fn set_dir_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
	}
	#[cfg(not(unix))]
	let _ = path;
}

fn set_file_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
	}
	#[cfg(not(unix))]
	let _ = path;
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rejects_parent_and_absolute_paths() {
		assert!(AppPrivateWorkspace::relative("../secret").is_err());
		assert!(AppPrivateWorkspace::relative("/etc/passwd").is_err());
		assert!(AppPrivateWorkspace::relative("a/./b").is_ok());
	}
}
