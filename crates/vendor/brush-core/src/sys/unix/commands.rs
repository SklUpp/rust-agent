//! Command execution utilities.

pub use std::os::unix::process::{CommandExt, ExitStatusExt};

use command_fds::{CommandFdExt, FdMapping};

use crate::{ShellFd, error, openfiles};

/// Extension trait for injecting file descriptors into commands.
pub trait CommandFdInjectionExt {
	/// Injects the given open files as file descriptors into the command.
	///
	/// # Arguments
	///
	/// * `open_files` - A mapping of child file descriptors to open files.
	fn inject_fds(
		&mut self,
		open_files: impl Iterator<Item = (ShellFd, openfiles::OpenFile)>,
	) -> Result<(), error::Error>;
}

impl CommandFdInjectionExt for std::process::Command {
	fn inject_fds(
		&mut self,
		open_files: impl Iterator<Item = (ShellFd, openfiles::OpenFile)>,
	) -> Result<(), error::Error> {
		let fd_mappings: Vec<FdMapping> = open_files
			.map(|(child_fd, open_file)| -> Result<FdMapping, error::Error> {
				let parent_fd = open_file.try_clone_to_owned()?;
				Ok(FdMapping { child_fd, parent_fd })
			})
			.collect::<Result<Vec<_>, _>>()?;

		self
			.fd_mappings(fd_mappings)
			.map_err(|_e| error::ErrorKind::ChildCreationFailure)?;

		Ok(())
	}
}

/// Extension trait for arranging for commands to take the foreground.
pub trait CommandFgControlExt {
	/// Arranges for the command to take the foreground when it is executed.
	fn take_foreground(&mut self);
	/// Arranges for the command to become a session leader when it is executed.
	fn lead_session(&mut self);
	/// Arms `PR_SET_PDEATHSIG(SIGKILL)` in the forked child so the
	/// command dies with the harness even when it is not a session
	/// leader (no-op off Linux/Android).
	fn arm_pdeathsig(&mut self);
}

impl CommandFgControlExt for std::process::Command {
	fn take_foreground(&mut self) {
		// Capture the parent pid before `pre_exec`: reading it from the
		// forked child would race a parent that dies between fork and
		// `prctl` (the child would record the reaper as its parent).
		let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
		// SAFETY:
		// This arranges for a provided function to run in the context of
		// the forked process before it exec's the target command. In general,
		// rust can't guarantee safety of code running in such a context.
		unsafe {
			self.pre_exec(pre_exec_take_foreground(parent_pid));
		}
	}

	fn lead_session(&mut self) {
		let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
		// SAFETY:
		// This arranges for a provided function to run in the context of
		// the forked process before it exec's the target command. In general,
		// rust can't guarantee safety of code running in such a context.
		unsafe {
			self.pre_exec(pre_exec_lead_session(parent_pid));
		}
	}

	fn arm_pdeathsig(&mut self) {
		let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
		// SAFETY:
		// Async-signal-safe `prctl`/`getppid` only; runs in the forked
		// child before exec.
		unsafe {
			self.pre_exec(pre_exec_pdeathsig(parent_pid));
		}
	}
}

/// Extension trait for detaching commands from the parent's controlling terminal.
pub trait CommandSessionExt {
	/// Arranges for the command to run in a new POSIX session with no controlling terminal.
	fn detach_session(&mut self);
	/// Like [`CommandSessionExt::detach_session`], but additionally double-forks
	/// so the spawned process reparents to init (PID 1) and leaves the caller's
	/// descendant tree.
	fn detach_session_reparent(&mut self);
}

impl CommandSessionExt for std::process::Command {
	fn detach_session(&mut self) {
		// SAFETY:
		// This arranges for a provided function to run in the forked child
		// before exec. `setsid(2)` is async-signal-safe.
		unsafe {
			self.pre_exec(pre_exec_detach_session);
		}
	}

	fn detach_session_reparent(&mut self) {
		// SAFETY:
		// This arranges for a provided function to run in the forked child before
		// exec. Only async-signal-safe calls (`setsid`, `fork`, `_exit`) are used.
		unsafe {
			self.pre_exec(pre_exec_detach_session_reparent);
		}
	}
}

/// Die with the spawning harness parent: a shell started as a new
/// session leader would otherwise survive host death as an orphan
/// (the agent's persistent shell carries no PDEATHSIG through setsid).
/// Only async-signal-safe libc calls run in this forked child.
#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn set_pdeathsig(parent_pid: i32) -> Result<(), std::io::Error> {
	if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) < 0 {
		return Err(std::io::Error::last_os_error());
	}
	// Race: the parent may have died before `prctl` took effect. The
	// expected parent pid was captured before the fork, so a reparent
	// (to init or a subreaper) is visible here.
	if libc::getppid() != parent_pid {
		libc::_exit(128 + libc::SIGKILL);
	}
	Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
unsafe fn set_pdeathsig(_parent_pid: i32) -> Result<(), std::io::Error> {
	Ok(())
}

fn pre_exec_pdeathsig(parent_pid: i32) -> impl FnMut() -> Result<(), std::io::Error> {
	move || {
		// SAFETY: async-signal-safe calls only; forked child context.
		unsafe { set_pdeathsig(parent_pid) }
	}
}

fn pre_exec_take_foreground(parent_pid: i32) -> impl FnMut() -> Result<(), std::io::Error> {
	use crate::sys;

	move || {
		// SAFETY: async-signal-safe calls only; forked child context.
		unsafe { set_pdeathsig(parent_pid)? };
		sys::terminal::move_self_to_foreground()?;
		Ok(())
	}
}

fn pre_exec_lead_session(parent_pid: i32) -> impl FnMut() -> Result<(), std::io::Error> {
	move || {
		// SAFETY: async-signal-safe calls only; forked child context.
		unsafe { set_pdeathsig(parent_pid)? };
		if let Err(e) = nix::unistd::setsid() {
			return Err(std::io::Error::other(format!("failed to become session leader: {e}")));
		}

		#[cfg(not(target_os = "macos"))]
		let control = libc::TIOCSCTTY;
		#[cfg(target_os = "macos")]
		let control: u64 = libc::TIOCSCTTY.into();

		// SAFETY:
		// This is calling a libc function to set the controlling terminal.
		let result = unsafe { libc::ioctl(0, control, 0) };
		if result != 0 {
			return Err(std::io::Error::other("failed to set controlling terminal"));
		}

		Ok(())
	}
}

fn pre_exec_detach_session() -> Result<(), std::io::Error> {
	match nix::unistd::setsid() {
		Ok(_) | Err(nix::errno::Errno::EPERM) => Ok(()),
		Err(errno) => Err(std::io::Error::from_raw_os_error(errno as i32)),
	}
}

fn pre_exec_detach_session_reparent() -> Result<(), std::io::Error> {
	// New session first: drop any controlling terminal. Ignore EPERM, which means
	// the child is already a session leader from an outer policy.
	match nix::unistd::setsid() {
		Ok(_) | Err(nix::errno::Errno::EPERM) => {},
		Err(errno) => return Err(std::io::Error::from_raw_os_error(errno as i32)),
	}

	// Double-fork: the intermediate child — the pid the parent's spawn machinery
	// tracks — exits immediately, so the grandchild that goes on to `exec` the
	// operand reparents to init (PID 1) and is no longer a descendant of the
	// shell. This is what lets `nohup cmd &` survive the host's descendant-walk
	// teardown without relying on an external `setsid(1)` binary.
	//
	// SAFETY: the post-`fork` child here is single-threaded, and only
	// async-signal-safe primitives (`fork`, `_exit`) run before `exec`.
	let pid = unsafe { libc::fork() };
	if pid < 0 {
		return Err(std::io::Error::last_os_error());
	}
	if pid > 0 {
		// Intermediate parent: exit now to orphan the grandchild. `_exit` avoids
		// running atexit handlers or flushing inherited buffers in the fork.
		// SAFETY: this post-fork intermediate child must terminate without
		// running destructors or touching inherited buffered state.
		unsafe { libc::_exit(0) };
	}
	Ok(())
}
