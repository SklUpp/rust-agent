//! Directory-handle-anchored filesystem operations (`O_DIRECTORY | O_NOFOLLOW` on Unix).

use std::{
	ffi::OsStr,
	fs::File,
	io,
	path::Path,
};
#[cfg(unix)]
use std::{
	ffi::CString,
	os::fd::{AsRawFd, FromRawFd, OwnedFd},
	os::unix::ffi::OsStrExt,
};

#[cfg(unix)]
fn os_cstr(name: &OsStr) -> io::Result<CString> {
	CString::new(name.as_bytes()).map_err(|_| {
		io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL byte")
	})
}

/// An open directory handle pinning one directory inode.
///
/// Child operations use `*at` syscalls with `O_NOFOLLOW | O_DIRECTORY` on Unix
/// so an ancestor or intermediate component cannot be swapped for a symlink
/// between validation and use.
pub struct OwnedDir {
	#[cfg(unix)]
	fd: OwnedFd,
	#[cfg(not(unix))]
	root: std::path::PathBuf,
}

impl OwnedDir {
	/// Open an existing directory (following a pre-existing symlink only at `path` itself)
	/// and pin its directory descriptor.
	pub fn open_root(path: &Path) -> io::Result<Self> {
		#[cfg(unix)]
		{
			let c_path = os_cstr(path.as_os_str())?;
			// SAFETY: `c_path` is NUL-terminated; `O_DIRECTORY` restricts the fd to directories.
			let fd = unsafe {
				libc::open(
					c_path.as_ptr(),
					libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
				)
			};
			if fd < 0 {
				return Err(io::Error::last_os_error());
			}
			// SAFETY: `open` returned a valid, uniquely owned file descriptor.
			Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(fd) } })
		}
		#[cfg(not(unix))]
		{
			if !path.is_dir() {
				return Err(io::Error::new(io::ErrorKind::NotFound, "not a directory"));
			}
			Ok(Self { root: path.to_path_buf() })
		}
	}

	/// Open a direct child directory without following symlinks.
	pub fn open_dir_nofollow(&self, name: &OsStr) -> io::Result<Self> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd and `c_name` is NUL-terminated.
			let fd = unsafe {
				libc::openat(
					self.fd.as_raw_fd(),
					c_name.as_ptr(),
					libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
				)
			};
			if fd < 0 {
				return Err(io::Error::last_os_error());
			}
			// SAFETY: `openat` returned a valid, uniquely owned file descriptor.
			Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(fd) } })
		}
		#[cfg(not(unix))]
		{
			let child = self.root.join(name);
			let meta = std::fs::symlink_metadata(&child)?;
			if !meta.file_type().is_dir() {
				return Err(io::Error::new(io::ErrorKind::Other, "not a real directory"));
			}
			Ok(Self { root: child })
		}
	}

	/// Create child directory `name` if absent and open it without following symlinks.
	pub fn mkdir_and_open(&self, name: &OsStr) -> io::Result<Self> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd and `c_name` is NUL-terminated.
			let rc = unsafe { libc::mkdirat(self.fd.as_raw_fd(), c_name.as_ptr(), 0o777) };
			if rc < 0 {
				let err = io::Error::last_os_error();
				if err.kind() != io::ErrorKind::AlreadyExists {
					return Err(err);
				}
			}
			self.open_dir_nofollow(name)
		}
		#[cfg(not(unix))]
		{
			let child = self.root.join(name);
			match std::fs::create_dir(&child) {
				Ok(()) => {},
				Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {},
				Err(err) => return Err(err),
			}
			self.open_dir_nofollow(name)
		}
	}

	/// Atomically create a new regular file `name` (`O_CREAT | O_EXCL | O_NOFOLLOW`).
	pub fn open_create_new(&self, name: &OsStr) -> io::Result<File> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd, `c_name` is NUL-terminated, and
			// `O_CREAT | O_EXCL | O_NOFOLLOW` fails if `name` already exists or is a symlink.
			let fd = unsafe {
				libc::openat(
					self.fd.as_raw_fd(),
					c_name.as_ptr(),
					libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
					0o666_u32,
				)
			};
			if fd < 0 {
				return Err(io::Error::last_os_error());
			}
			// SAFETY: `openat` returned a valid, uniquely owned file descriptor.
			Ok(unsafe { File::from_raw_fd(fd) })
		}
		#[cfg(not(unix))]
		{
			std::fs::OpenOptions::new()
				.write(true)
				.create_new(true)
				.open(self.root.join(name))
		}
	}

	/// Hard-link `src` into this directory as `name` without overwriting or following symlinks.
	pub fn link_from_path(&self, src: &Path, name: &OsStr) -> io::Result<()> {
		#[cfg(unix)]
		{
			let c_src = os_cstr(src.as_os_str())?;
			let c_name = os_cstr(name)?;
			// SAFETY: `c_src` and `c_name` are NUL-terminated; `self.fd` is an open directory fd.
			let rc = unsafe {
				libc::linkat(
					libc::AT_FDCWD,
					c_src.as_ptr(),
					self.fd.as_raw_fd(),
					c_name.as_ptr(),
					0,
				)
			};
			if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
		}
		#[cfg(not(unix))]
		{
			std::fs::hard_link(src, self.root.join(name))
		}
	}

	/// Create a symlink `name -> target` anchored in this directory.
	pub fn symlink_at(&self, target: &Path, name: &OsStr) -> io::Result<()> {
		#[cfg(unix)]
		{
			let c_target = os_cstr(target.as_os_str())?;
			let c_name = os_cstr(name)?;
			// SAFETY: `c_target` and `c_name` are NUL-terminated; `self.fd` is an open directory fd.
			let rc = unsafe {
				libc::symlinkat(c_target.as_ptr(), self.fd.as_raw_fd(), c_name.as_ptr())
			};
			if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
		}
		#[cfg(not(unix))]
		{
			let _ = (target, name);
			Err(io::Error::new(
				io::ErrorKind::Unsupported,
				"symlink staging unsupported on this platform",
			))
		}
	}

	/// Unlink a direct non-directory child `name` anchored in this directory.
	pub fn unlink_file(&self, name: &OsStr) -> io::Result<()> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd and `c_name` is NUL-terminated.
			let rc = unsafe { libc::unlinkat(self.fd.as_raw_fd(), c_name.as_ptr(), 0) };
			if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
		}
		#[cfg(not(unix))]
		{
			std::fs::remove_file(self.root.join(name))
		}
	}

	/// Remove an empty direct child directory `name` anchored in this directory.
	pub fn rmdir(&self, name: &OsStr) -> io::Result<()> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd and `c_name` is NUL-terminated.
			let rc =
				unsafe { libc::unlinkat(self.fd.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR) };
			if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
		}
		#[cfg(not(unix))]
		{
			std::fs::remove_dir(self.root.join(name))
		}
	}
}
