//! Process-group signalling and spawn configuration.
//!
//! One shared primitive for every child process the agent, shell, and VCS
//! layers spawn. Android/Termux safe: plain `kill(2)`/`getpgrp(2)`, no pidfd.

/// POSIX `SIGTERM` / polite-termination sentinel.
pub const TERM_SIGNAL: i32 = 15;

/// POSIX `SIGKILL` / hard-termination sentinel.
pub const KILL_SIGNAL: i32 = 9;

/// Whether `pgid` is the calling process's own process group.
///
/// Signalling the harness's own group would take the harness down with the
/// targets, so every process-group kill refuses it.
#[cfg(unix)]
#[must_use]
pub fn is_self_process_group(pgid: i32) -> bool {
	// SAFETY: `getpgrp` takes no arguments and touches no caller memory.
	let self_pgid = unsafe { libc::getpgrp() };
	self_pgid > 0 && self_pgid == pgid
}

/// Process groups are not exposed on Windows; nothing can be "self".
#[cfg(not(unix))]
#[must_use]
pub const fn is_self_process_group(_pgid: i32) -> bool {
	false
}

/// Send `signal` to the process group `pgid`.
///
/// Returns `false` for non-positive pgids, for the harness's own group, and on
/// platforms without process groups.
#[cfg(unix)]
#[must_use]
pub fn kill_process_group(pgid: i32, signal: i32) -> bool {
	if pgid <= 0 || is_self_process_group(pgid) {
		return false;
	}
	// SAFETY: `kill` takes integers by value and does not access caller memory.
	// A negative pid is the POSIX process-group form.
	unsafe { libc::kill(-pgid, signal) == 0 }
}

/// Process groups are not exposed on Windows.
#[cfg(not(unix))]
#[must_use]
pub const fn kill_process_group(_pgid: i32, _signal: i32) -> bool {
	false
}

/// Parent-death handler for a child spawned through the process-group
/// helpers below: `PR_SET_PDEATHSIG(SIGKILL)` so a non-detached child
/// cannot outlive its harness parent, plus the fork/`prctl` race check
/// — if the parent already died before `prctl`, `getppid` has moved
/// and the child kills itself instead of running orphaned.
#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
fn parent_death_pre_exec(parent_pid: i32) -> impl FnMut() -> std::io::Result<()> {
	move || {
		// SAFETY: `prctl` takes integer arguments by value; `SIGKILL` is
		// passed as the parent-death signal.
		if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) } < 0
		{
			return Err(std::io::Error::last_os_error());
		}
		// SAFETY: `getppid`/`getpid`/`kill` take integer arguments and
		// touch no caller memory.
		if unsafe { libc::getppid() } != parent_pid {
			unsafe {
				libc::kill(libc::getpid(), libc::SIGKILL);
			}
		}
		Ok(())
	}
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
fn configure_parent_death_std(cmd: &mut std::process::Command) {
	use std::os::unix::process::CommandExt as _;
	let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
	// SAFETY: the closure only calls integer syscalls in the child
	// before exec and captures the parent pid by value.
	unsafe {
		cmd.pre_exec(parent_death_pre_exec(parent_pid));
	}
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
fn configure_parent_death_tokio(cmd: &mut tokio::process::Command) {
	let parent_pid = i32::try_from(std::process::id()).unwrap_or(-1);
	// SAFETY: the closure only calls integer syscalls in the child
	// before exec and captures the parent pid by value.
	unsafe {
		cmd.pre_exec(parent_death_pre_exec(parent_pid));
	}
}

/// Put a std child into its own process group, so a group signal reaches
/// everything it spawns and never the harness. On Linux/Android the
/// child also gets `PR_SET_PDEATHSIG(SIGKILL)`: these helpers serve
/// non-detached spawns (detached/`detach_reparent` launches use their
/// own spawn path and are unchanged), so the child dies with its
/// parent instead of leaking as an orphan.
#[cfg(unix)]
pub fn configure_new_process_group_std(cmd: &mut std::process::Command) {
	use std::os::unix::process::CommandExt as _;
	cmd.process_group(0);
	#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
	configure_parent_death_std(cmd);
}

/// No process groups on this platform.
#[cfg(not(unix))]
pub const fn configure_new_process_group_std(_cmd: &mut std::process::Command) {}

/// Tokio counterpart of [`configure_new_process_group_std`].
#[cfg(unix)]
pub fn configure_new_process_group_tokio(cmd: &mut tokio::process::Command) {
	cmd.process_group(0);
	#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
	configure_parent_death_tokio(cmd);
}

/// No process groups on this platform.
#[cfg(not(unix))]
pub const fn configure_new_process_group_tokio(_cmd: &mut tokio::process::Command) {}

/// Retain at most `cap` bytes from `chunk`, flagging truncation once.
#[cfg(unix)]
fn retain_capped(retained: &mut Vec<u8>, truncated: &mut bool, chunk: &[u8], cap: usize) {
	if *truncated {
		return;
	}
	let remaining = cap.saturating_sub(retained.len());
	let take = chunk.len().min(remaining);
	retained.extend_from_slice(&chunk[..take]);
	if take < chunk.len() {
		*truncated = true;
	}
}

/// Incremental, deadline-friendly drain of a child's stdout/stderr pipes.
///
/// On Unix the caller's thread polls both descriptors non-blocking, so a
/// descendant that escaped the process group and holds a pipe open cannot pin
/// a helper thread or an FD: when the caller stops polling, both
/// [`std::process::ChildStdout`] and [`std::process::ChildStderr`] drop
/// immediately.
#[cfg(unix)]
pub struct PipeDrain {
	stdout:            Option<std::process::ChildStdout>,
	stderr:            Option<std::process::ChildStderr>,
	stdout_buf:        Vec<u8>,
	stderr_buf:        Vec<u8>,
	stdout_truncated:  bool,
	stderr_truncated:  bool,
	cap:               usize,
	eof:               bool,
}

#[cfg(unix)]
impl PipeDrain {
	/// Put both pipes in non-blocking mode.
	pub fn new(
		stdout: std::process::ChildStdout,
		stderr: std::process::ChildStderr,
		cap: usize,
	) -> std::io::Result<Self> {
		use std::os::fd::AsRawFd as _;

		set_nonblocking(stdout.as_raw_fd())?;
		set_nonblocking(stderr.as_raw_fd())?;
		Ok(Self {
			stdout:           Some(stdout),
			stderr:           Some(stderr),
			stdout_buf:       Vec::new(),
			stderr_buf:       Vec::new(),
			stdout_truncated: false,
			stderr_truncated: false,
			cap,
			eof:              false,
		})
	}

	/// Drain whatever is available, waiting at most `slice`. Returns `true` when
	/// both pipes reached EOF.
	pub fn poll(&mut self, slice: std::time::Duration) -> std::io::Result<bool> {
		use std::os::fd::AsRawFd as _;

		if self.eof {
			return Ok(true);
		}
		let mut fds = [libc::pollfd { fd: -1, events: libc::POLLIN, revents: 0 }; 2];
		let mut count = 0usize;
		let mut stdout_index = None;
		let mut stderr_index = None;
		if let Some(stdout) = &self.stdout {
			fds[count].fd = stdout.as_raw_fd();
			stdout_index = Some(count);
			count += 1;
		}
		if let Some(stderr) = &self.stderr {
			fds[count].fd = stderr.as_raw_fd();
			stderr_index = Some(count);
			count += 1;
		}
		let timeout_ms = i32::try_from(slice.as_millis()).unwrap_or(i32::MAX);
		// SAFETY: `fds` holds `count` initialized `pollfd` entries and `poll` only
		// writes their `revents` fields.
		let ready = unsafe { libc::poll(fds.as_mut_ptr(), count as libc::nfds_t, timeout_ms) };
		if ready < 0 {
			let err = std::io::Error::last_os_error();
			if err.kind() == std::io::ErrorKind::Interrupted {
				return Ok(false);
			}
			return Err(err);
		}
		if ready > 0 {
			if let Some(index) = stdout_index
				&& fds[index].revents != 0
			{
				if self.stdout.is_some()
					&& drain_stream(
						&mut self.stdout,
						&mut self.stdout_buf,
						&mut self.stdout_truncated,
						self.cap,
					)?
				{
					self.stdout = None;
				}
			}
			if let Some(index) = stderr_index
				&& fds[index].revents != 0
			{
				if self.stderr.is_some()
					&& drain_stream(
						&mut self.stderr,
						&mut self.stderr_buf,
						&mut self.stderr_truncated,
						self.cap,
					)?
				{
					self.stderr = None;
				}
			}
		}
		self.eof = self.stdout.is_none() && self.stderr.is_none();
		Ok(self.eof)
	}

	/// Whether both pipes reached EOF.
	#[must_use]
	pub const fn is_eof(&self) -> bool {
		self.eof
	}

	/// Consume the drain, yielding `(stdout, stderr, stdout_truncated, stderr_truncated)`.
	#[must_use]
	pub fn into_buffers(self) -> (Vec<u8>, Vec<u8>, bool, bool) {
		(self.stdout_buf, self.stderr_buf, self.stdout_truncated, self.stderr_truncated)
	}
}

#[cfg(unix)]
fn set_nonblocking(fd: i32) -> std::io::Result<()> {
	// SAFETY: `fd` is an open descriptor owned by the caller's `ChildStdout`/
	// `ChildStderr`; `F_GETFL`/`F_SETFL` only read and update its flags.
	let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
	if flags < 0 {
		return Err(std::io::Error::last_os_error());
	}
	// SAFETY: same open descriptor as above; `F_SETFL` only replaces the flag
	// word and does not access caller memory.
	if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
		return Err(std::io::Error::last_os_error());
	}
	Ok(())
}

/// Drain one non-blocking stream. Returns `true` when EOF was reached.
#[cfg(unix)]
fn drain_stream(
	stream: &mut Option<impl std::io::Read>,
	retained: &mut Vec<u8>,
	truncated: &mut bool,
	cap: usize,
) -> std::io::Result<bool> {
	let Some(stream) = stream else {
		return Ok(true);
	};
	let mut buf = [0u8; 8192];
	// Bound reads per poll so a hook flooding a pipe cannot keep the caller
	// inside this function past its deadline checks.
	let mut budget: usize = 256 * 1024;
	loop {
		if budget == 0 {
			return Ok(false);
		}
		match std::io::Read::read(stream, &mut buf) {
			Ok(0) => return Ok(true),
			Ok(n) => {
				budget = budget.saturating_sub(n);
				retain_capped(retained, truncated, &buf[..n], cap);
			},
			Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {},
			Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
			Err(err) => return Err(err),
		}
	}
}

/// Fallback drain for platforms without `poll(2)`: each pipe is read on a
/// worker thread and delivered over a channel, bounded by the caller's slices.
#[cfg(not(unix))]
pub struct PipeDrain {
	receiver:         std::sync::mpsc::Receiver<PipeEvent>,
	stdout_buf:       Vec<u8>,
	stderr_buf:       Vec<u8>,
	stdout_truncated: bool,
	stderr_truncated: bool,
	stdout_eof:       bool,
	stderr_eof:       bool,
	cancelled:        std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(not(unix))]
enum PipeEvent {
	Data(u8, Vec<u8>),
	Truncated(u8),
	Eof(u8),
	Error(std::io::Error),
}

#[cfg(not(unix))]
impl PipeDrain {
	pub fn new(
		stdout: std::process::ChildStdout,
		stderr: std::process::ChildStderr,
		cap: usize,
	) -> std::io::Result<Self> {
		use std::io::Read as _;

		let (sender, receiver) = std::sync::mpsc::sync_channel(8);
		let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
		let streams: [(u8, Box<dyn std::io::Read + Send>); 2] =
			[(0, Box::new(stdout)), (1, Box::new(stderr))];
		for (tag, mut stream) in streams {
			let sender = sender.clone();
			let cancelled = std::sync::Arc::clone(&cancelled);
			std::thread::spawn(move || {
				let mut buf = [0u8; 8192];
				let mut retained = 0usize;
				let mut truncated = false;
				loop {
					// A dropped drain must stop the reader even after the cap is
					// reached, where no `send` would observe receiver closure.
					if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
						return;
					}
					match stream.read(&mut buf) {
						Ok(0) => {
							let _ = sender.send(PipeEvent::Eof(tag));
							return;
						},
						Ok(n) => {
							// Past the retained cap: keep draining so the writer
							// never blocks on a full pipe, but send no payload.
							if retained >= cap {
								if !truncated {
									truncated = true;
									if sender.send(PipeEvent::Truncated(tag)).is_err() {
										return;
									}
								}
								continue;
							}
							let take = n.min(cap - retained);
							retained += take;
							if sender.send(PipeEvent::Data(tag, buf[..take].to_vec())).is_err() {
								return;
							}
							if take < n && !truncated {
								truncated = true;
								let _ = sender.send(PipeEvent::Truncated(tag));
							}
						},
						Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {},
						Err(err) => {
							let _ = sender.send(PipeEvent::Error(err));
							return;
						},
					}
				}
			});
		}
		drop(sender);
		Ok(Self {
			receiver,
			stdout_buf: Vec::new(),
			stderr_buf: Vec::new(),
			stdout_truncated: false,
			stderr_truncated: false,
			stdout_eof: false,
			stderr_eof: false,
			cancelled,
		})
	}

	pub fn poll(&mut self, slice: std::time::Duration) -> std::io::Result<bool> {
		let deadline = std::time::Instant::now() + slice;
		while !self.is_eof() {
			let remaining = deadline.saturating_duration_since(std::time::Instant::now());
			if remaining.is_zero() {
				break;
			}
			match self.receiver.recv_timeout(remaining) {
				Ok(PipeEvent::Data(0, chunk)) => self.stdout_buf.extend_from_slice(&chunk),
				Ok(PipeEvent::Data(_, chunk)) => self.stderr_buf.extend_from_slice(&chunk),
				Ok(PipeEvent::Truncated(0)) => self.stdout_truncated = true,
				Ok(PipeEvent::Truncated(_)) => self.stderr_truncated = true,
				Ok(PipeEvent::Eof(0)) => self.stdout_eof = true,
				Ok(PipeEvent::Eof(_)) => self.stderr_eof = true,
				Ok(PipeEvent::Error(err)) => return Err(err),
				Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
				Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
					// A worker died before reporting EOF: treat the stream as closed
					// instead of spinning until the caller's deadline.
					self.stdout_eof = true;
					self.stderr_eof = true;
				},
			}
		}
		Ok(self.is_eof())
	}

	#[must_use]
	pub const fn is_eof(&self) -> bool {
		self.stdout_eof && self.stderr_eof
	}

	#[must_use]
	pub fn into_buffers(mut self) -> (Vec<u8>, Vec<u8>, bool, bool) {
		self.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
		(
			std::mem::take(&mut self.stdout_buf),
			std::mem::take(&mut self.stderr_buf),
			self.stdout_truncated,
			self.stderr_truncated,
		)
	}
}

/// ponytail: `Drop` only flags cancellation; an idle reader blocked in `read`
/// on Windows anonymous pipes without overlapped I/O wakes only when the writer
/// produces data or closes. Such an escaped writer pins the thread, but the
/// reader still stops on its next byte and never buffers past `cap`.
#[cfg(not(unix))]
impl Drop for PipeDrain {
	fn drop(&mut self) {
		self.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
	}
}

/// Drain both pipes until EOF or `deadline`, retaining at most `cap` bytes per
/// stream. Returns `(stdout, stderr, timed_out)`. On Unix the pipes are dropped
/// before returning even on timeout, so no reader thread or FD is leaked.
pub fn drain_pipes_bounded(
	stdout: std::process::ChildStdout,
	stderr: std::process::ChildStderr,
	deadline: std::time::Instant,
	cap: usize,
) -> std::io::Result<(Vec<u8>, Vec<u8>, bool)> {
	let mut drain = PipeDrain::new(stdout, stderr, cap)?;
	while !drain.is_eof() {
		let remaining = deadline.saturating_duration_since(std::time::Instant::now());
		if remaining.is_zero() {
			let (stdout, stderr, _, _) = drain.into_buffers();
			return Ok((stdout, stderr, true));
		}
		drain.poll(remaining.min(std::time::Duration::from_millis(50)))?;
	}
	let (stdout, stderr, _, _) = drain.into_buffers();
	Ok((stdout, stderr, false))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
	use std::{
		process::Stdio,
		sync::mpsc,
		time::{Duration, Instant},
	};

	use super::configure_new_process_group_std;

	/// `PR_SET_PDEATHSIG` on Linux fires when the *thread* that created
	/// the child exits (prctl(2): the parent is the creating thread),
	/// not only when the whole parent process exits. Spawn `sleep` from
	/// a short-lived thread through the process-group helper: the child
	/// must stay alive while that thread lives and die by `SIGKILL` once
	/// the thread exits, even though this test process keeps running.
	/// This is the hazard behind never spawning long-lived children
	/// from ephemeral `spawn_blocking` threads.
	#[test]
	fn pdeathsig_kills_child_when_creating_thread_exits() {
		let (pid_tx, pid_rx) = mpsc::channel::<i32>();
		let (die_tx, die_rx) = mpsc::channel::<()>();
		let creator = std::thread::spawn(move || {
			let mut cmd = std::process::Command::new("sleep");
			cmd.arg("30")
				.stdin(Stdio::null())
				.stdout(Stdio::null())
				.stderr(Stdio::null());
			configure_new_process_group_std(&mut cmd);
			let child = cmd.spawn().expect("spawn sleep child");
			let pid = i32::try_from(child.id()).expect("child pid fits i32");
			// Dropping the handle neither waits nor kills; the test
			// reaps the child itself via `waitpid`.
			drop(child);
			pid_tx.send(pid).expect("report child pid");
			// Stay alive until the test confirms the child is running.
			let _ = die_rx.recv();
		});

		let pid = pid_rx
			.recv_timeout(Duration::from_secs(5))
			.expect("creator thread reported the child pid");
		assert!(child_still_running(pid), "child must live while its creator thread lives");

		die_tx.send(()).expect("release the creator thread");
		creator.join().expect("creator thread panicked");

		let status = wait_for_exit(pid, Duration::from_secs(5));
		assert!(
			libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGKILL,
			"child must die by SIGKILL when its creator thread exits, wait status {status:#x}"
		);
	}

	/// `WNOHANG` probe: true while the child has neither exited nor been
	/// reaped. Never reaps a running child.
	fn child_still_running(pid: i32) -> bool {
		let mut status: libc::c_int = 0;
		// SAFETY: `pid` is our child; `waitpid` only writes the status word.
		let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
		if waited == 0 {
			return true;
		}
		// It exited here: reap it so the caller reports the true state.
		if waited < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
			return child_still_running(pid);
		}
		false
	}

	/// Poll until `pid` exits (bounded by `bound`), returning its wait
	/// status. On timeout the child is killed and reaped before panicking.
	fn wait_for_exit(pid: i32, bound: Duration) -> libc::c_int {
		let deadline = Instant::now() + bound;
		loop {
			let mut status: libc::c_int = 0;
			// SAFETY: `pid` is our child; `waitpid` only writes the status word.
			let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
			if waited == pid {
				return status;
			}
			if waited < 0 {
				let err = std::io::Error::last_os_error();
				if err.kind() == std::io::ErrorKind::Interrupted {
					continue;
				}
				panic!("waitpid({pid}) failed: {err}");
			}
			if Instant::now() >= deadline {
				// SAFETY: plain integer arguments, no memory touched.
				unsafe {
					libc::kill(pid, libc::SIGKILL);
					let mut reap: libc::c_int = 0;
					libc::waitpid(pid, &mut reap, 0);
				}
				panic!("child {pid} survived its creator thread for {bound:?}");
			}
			std::thread::sleep(Duration::from_millis(10));
		}
	}
}
