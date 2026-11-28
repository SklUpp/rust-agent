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
	os::unix::fs::MetadataExt,
};

/// Stable inode identity (`st_dev`, `st_ino`) within a mounted filesystem.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryId {
	pub dev: u64,
	pub ino: u64,
}

impl EntryId {
	/// Read inode identity directly from an already-open file descriptor (`fstat`).
	pub fn from_file(file: &File) -> io::Result<Self> {
		#[cfg(unix)]
		{
			let meta = file.metadata()?;
			Ok(Self { dev: meta.dev(), ino: meta.ino() })
		}
		#[cfg(not(unix))]
		{
			let _ = file;
			unsupported()
		}
	}

	/// Read inode identity from a path without following a trailing symlink (`lstat`).
	pub fn from_path_nofollow(path: &Path) -> io::Result<Self> {
		#[cfg(unix)]
		{
			let meta = std::fs::symlink_metadata(path)?;
			Ok(Self { dev: meta.dev(), ino: meta.ino() })
		}
		#[cfg(not(unix))]
		{
			let _ = path;
			unsupported()
		}
	}
}

#[cfg(not(unix))]
fn unsupported<T>() -> io::Result<T> {
	Err(io::Error::new(
		io::ErrorKind::Unsupported,
		"anchored directory handles require Unix",
	))
}

#[cfg(unix)]
fn os_cstr(name: &OsStr) -> io::Result<CString> {
	CString::new(name.as_bytes()).map_err(|_| {
		io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL byte")
	})
}

#[cfg(unix)]
#[allow(
	clippy::unnecessary_cast,
	reason = "libc::dev_t and ino_t integer widths vary across Unix targets"
)]
const fn entry_id_from_stat(st: &libc::stat) -> EntryId {
	EntryId { dev: st.st_dev as u64, ino: st.st_ino as u64 }
}

/// An open directory handle pinning one directory inode.
///
/// Child operations use `*at` syscalls with `O_NOFOLLOW | O_DIRECTORY` on Unix
/// so an ancestor or intermediate component cannot be swapped for a symlink
/// between validation and use. Platforms without `*at` handle primitives fail
/// closed with `io::ErrorKind::Unsupported`.
pub struct OwnedDir {
	#[cfg(unix)]
	fd: OwnedFd,
	#[cfg(not(unix))]
	_private: (),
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
			let _ = path;
			unsupported()
		}
	}

	/// Read this pinned directory handle's own inode identity (`fstat`).
	pub fn id(&self) -> io::Result<EntryId> {
		#[cfg(unix)]
		{
			// SAFETY: `libc::stat` is plain old data and `self.fd` is an open directory fd.
			let mut st: libc::stat = unsafe { std::mem::zeroed() };
			// SAFETY: `self.fd` is valid and `st` is writable.
			let rc = unsafe { libc::fstat(self.fd.as_raw_fd(), &raw mut st) };
			if rc < 0 {
				return Err(io::Error::last_os_error());
			}
			Ok(entry_id_from_stat(&st))
		}
		#[cfg(not(unix))]
		{
			unsupported()
		}
	}

	#[cfg(unix)]
	fn fstatat_raw(&self, name: &OsStr) -> io::Result<libc::stat> {
		let c_name = os_cstr(name)?;
		// SAFETY: `libc::stat` is plain old data.
		let mut st: libc::stat = unsafe { std::mem::zeroed() };
		// SAFETY: `self.fd` is an open directory fd, `c_name` is NUL-terminated, and `st` is writable.
		let rc = unsafe {
			libc::fstatat(
				self.fd.as_raw_fd(),
				c_name.as_ptr(),
				&raw mut st,
				libc::AT_SYMLINK_NOFOLLOW,
			)
		};
		if rc < 0 {
			return Err(io::Error::last_os_error());
		}
		Ok(st)
	}

	/// Read inode identity of a direct child `name` without following symlinks (`fstatat`).
	pub fn stat_nofollow(&self, name: &OsStr) -> io::Result<EntryId> {
		#[cfg(unix)]
		{
			Ok(entry_id_from_stat(&self.fstatat_raw(name)?))
		}
		#[cfg(not(unix))]
		{
			let _ = name;
			unsupported()
		}
	}

	/// Read inode identity of a direct child symlink `name`, failing if it is not a symlink.
	pub fn stat_nofollow_symlink(&self, name: &OsStr) -> io::Result<EntryId> {
		#[cfg(unix)]
		{
			let st = self.fstatat_raw(name)?;
			if (st.st_mode & libc::S_IFMT) != libc::S_IFLNK {
				return Err(io::Error::other("expected symlink after creation"));
			}
			Ok(entry_id_from_stat(&st))
		}
		#[cfg(not(unix))]
		{
			let _ = name;
			unsupported()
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
			let _ = name;
			unsupported()
		}
	}

	/// Create child directory `name` if absent and open it without following symlinks.
	/// Returns `(dir, created)` where `created` is `true` only when this call created it.
	pub fn mkdir_and_open(&self, name: &OsStr) -> io::Result<(Self, bool)> {
		#[cfg(unix)]
		{
			let c_name = os_cstr(name)?;
			// SAFETY: `self.fd` is an open directory fd and `c_name` is NUL-terminated.
			let rc = unsafe { libc::mkdirat(self.fd.as_raw_fd(), c_name.as_ptr(), 0o777) };
			let created = if rc < 0 {
				let err = io::Error::last_os_error();
				if err.kind() != io::ErrorKind::AlreadyExists {
					return Err(err);
				}
				false
			} else {
				true
			};
			let dir = self.open_dir_nofollow(name)?;
			Ok((dir, created))
		}
		#[cfg(not(unix))]
		{
			let _ = name;
			unsupported()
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
			let _ = name;
			unsupported()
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
			let _ = (src, name);
			unsupported()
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
			unsupported()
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
			let _ = name;
			unsupported()
		}
	}

	/// Verify `(dev, ino)` via `fstatat` on this pinned directory handle immediately before calling
	/// `unlinkat`. This shrinks the race window and guarantees the parent handle is pinned, though
	/// POSIX `unlinkat` provides no kernel inode-CAS against an intervening same-directory swap.
	pub fn unlink_file_if_id(&self, name: &OsStr, expected: EntryId) -> io::Result<()> {
		#[cfg(unix)]
		{
			if self.stat_nofollow(name)? != expected {
				return Err(io::Error::other("directory entry identity changed before unlink"));
			}
			self.unlink_file(name)
		}
		#[cfg(not(unix))]
		{
			let _ = (name, expected);
			unsupported()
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
			let _ = name;
			unsupported()
		}
	}

	/// Verify `(dev, ino)` via `fstatat` on this pinned directory handle immediately before calling
	/// `unlinkat(AT_REMOVEDIR)`. Same POSIX non-CAS caveat as [`Self::unlink_file_if_id`].
	pub fn rmdir_if_id(&self, name: &OsStr, expected: EntryId) -> io::Result<()> {
		#[cfg(unix)]
		{
			if self.stat_nofollow(name)? != expected {
				return Err(io::Error::other("directory identity changed before rmdir"));
			}
			self.rmdir(name)
		}
		#[cfg(not(unix))]
		{
			let _ = (name, expected);
			unsupported()
		}
	}
}
