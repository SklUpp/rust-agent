//! Android logcat writer, rotating log file, and panic/stderr capture for
//! `aragent-jni`.
//!
//! Uses Android NDK `liblog` (`__android_log_write`) directly on Android targets
//! and falls back to `stderr` for warnings/errors on host test targets without
//! adding external crate dependencies. Every message also lands in a
//! size-capped rotating file (`<logDir>/aragent.log`, rotated to
//! `aragent.log.1` at 1 MiB) once [`init_log_file`] registers a directory.
//!
//! On Android [`install_stderr_redirect`] replaces process stderr with a pipe so
//! `eprintln!` output from `aragent` and `pi-agent` reaches logcat and the file
//! instead of `/dev/null`. All messages pass through credential redaction,
//! strip embedded NUL bytes, and truncate safely for logcat buffers.

use std::{
	fs::{self, File, OpenOptions},
	io::{self, Write},
	path::{Path, PathBuf},
	sync::{Mutex, Once, OnceLock},
	time::{SystemTime, UNIX_EPOCH},
};

use aragent::auth::error::redact;

const MAX_LOG_BYTES: usize = 3500;
/// Cap for `<logDir>/aragent.log` before it rotates to `aragent.log.1`.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
static PANIC_HOOK: Once = Once::new();
static LOG_FILE: OnceLock<Mutex<Option<LogFile>>> = OnceLock::new();
#[cfg(target_os = "android")]
static STDERR_REDIRECT: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Level {
	Debug = 3,
	Info = 4,
	Warn = 5,
	Error = 6,
	Fatal = 7,
}

impl Level {
	const fn label(self) -> &'static str {
		match self {
			Self::Debug => "DEBUG",
			Self::Info => "INFO",
			Self::Warn => "WARN",
			Self::Error => "ERROR",
			Self::Fatal => "FATAL",
		}
	}
}

/// Open (or create) `<log_dir>/aragent.log` for appending and register it as
/// the destination for every subsequent [`write`]. Rotates an oversized file
/// first so a long-running process starts a fresh segment.
pub fn init_log_file(log_dir: &Path) -> io::Result<()> {
	fs::create_dir_all(log_dir)?;
	let log = LogFile::open(log_dir)?;
	let slot = LOG_FILE.get_or_init(|| Mutex::new(None));
	*slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(log);
	Ok(())
}

/// Redirect process stderr into logcat and the rotating file once.
///
/// Android apps have stderr wired to `/dev/null`, which silently drops the
/// `eprintln!("warning: ...")` diagnostics emitted by `aragent` and
/// `pi-agent`. A pipe plus `dup2` puts those lines back through [`write`] as
/// `Warn` under the `AragentStderr` tag. The thread lives for the process
/// lifetime; this is a no-op on host targets.
#[cfg(target_os = "android")]
pub fn install_stderr_redirect() {
	use std::{ffi::c_int, io::BufRead, os::fd::{AsRawFd, FromRawFd}, thread};

	// bionic (Android's libc) exports these; declaring them here keeps the
	// Android-only build free of a `libc` crate dependency.
	unsafe extern "C" {
		fn pipe(fds: *mut c_int) -> c_int;
		fn dup2(old_fd: c_int, new_fd: c_int) -> c_int;
	}

	STDERR_REDIRECT.call_once(|| {
		let mut fds = [0_i32; 2];
		// SAFETY: `fds` points at two valid `c_int` slots for `pipe(2)`.
		if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
			return;
		}
		// SAFETY: `pipe` initialized both slots; each fd is wrapped exactly once.
		let read_end = unsafe { File::from_raw_fd(fds[0]) };
		let write_end = unsafe { File::from_raw_fd(fds[1]) };
		// SAFETY: `write_end` is an open descriptor; `dup2` makes stderr fd 2
		// share it atomically while leaving `write_end` valid.
		if unsafe { dup2(write_end.as_raw_fd(), 2) } < 0 {
			return;
		}
		// fd 2 now owns a duplicate of the write end; close the original so EOF
		// only happens when the process itself exits.
		drop(write_end);
		let _ = thread::Builder::new().name("aragent-stderr".to_string()).spawn(move || {
			let mut reader = io::BufReader::new(read_end);
			let mut line = Vec::new();
			loop {
				line.clear();
				match reader.read_until(b'\n', &mut line) {
					Ok(0) => break,
					Ok(_) => {
						let text = String::from_utf8_lossy(&line);
						let text = text.trim_end_matches(['\n', '\r']);
						if !text.trim().is_empty() {
							warn("AragentStderr", text);
						}
					},
					Err(error) if error.kind() == io::ErrorKind::Interrupted => {},
					Err(_) => break,
				}
			}
		});
	});
}

#[cfg(not(target_os = "android"))]
pub fn install_stderr_redirect() {}

/// Register a process-wide panic hook once so background thread panics (for
/// example inside Tokio workers) also reach Android logcat before abort/unwind.
pub fn install_panic_hook() {
	PANIC_HOOK.call_once(|| {
		let previous = std::panic::take_hook();
		std::panic::set_hook(Box::new(move |info| {
			let location = info.location().map_or_else(
				|| "<unknown>".to_string(),
				|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()),
			);
			let payload = info
				.payload()
				.downcast_ref::<&str>()
				.copied()
				.or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
				.unwrap_or("non-string panic payload");
			write(Level::Fatal, "AragentJni", &format!("rust panic at {location}: {payload}"));
			previous(info);
		}));
	});
}

pub fn debug(tag: &str, message: &str) {
	write(Level::Debug, tag, message);
}

pub fn info(tag: &str, message: &str) {
	write(Level::Info, tag, message);
}

pub fn warn(tag: &str, message: &str) {
	write(Level::Warn, tag, message);
}

pub fn error(tag: &str, message: &str) {
	write(Level::Error, tag, message);
}

pub fn write(level: Level, tag: &str, message: &str) {
	let safe = sanitize(message);
	emit_platform(level, tag, &safe);
	append_file(level, tag, &safe);
}

fn sanitize(message: &str) -> String {
	let redacted = redact(message);
	let mut truncated = truncate_utf8(&redacted, MAX_LOG_BYTES).to_string();
	if truncated.len() < redacted.len() {
		truncated.push_str("...(truncated)");
	}
	truncated.replace('\0', "?")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
	if s.len() <= max_bytes {
		return s;
	}
	let mut idx = max_bytes;
	while idx > 0 && !s.is_char_boundary(idx) {
		idx -= 1;
	}
	&s[..idx]
}

/// Append one redacted, timestamped line to the registered log file, rotating
/// at [`MAX_FILE_BYTES`]. A missing/unwritable file never panics: file logging
/// is best-effort and must not recurse into [`warn`].
fn append_file(level: Level, tag: &str, message: &str) {
	let Some(slot) = LOG_FILE.get() else {
		return;
	};
	let mut guard = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(log) = guard.as_mut() else {
		return;
	};
	append_line(log, level, tag, message);
}

/// Format one line, rotate the segment when needed, and append it. Split from
/// [`append_file`] so host tests can exercise writing/rotation without the
/// process-global file slot.
fn append_line(log: &mut LogFile, level: Level, tag: &str, message: &str) {
	let line = format!(
		"[{}] [{}] [{}] {}\n",
		timestamp(),
		level.label(),
		tag.replace(['\n', '\r'], " "),
		message.replace(['\n', '\r'], " "),
	);
	if log.size.saturating_add(line.len() as u64) > MAX_FILE_BYTES {
		let _ = log.rotate();
	}
	if log.file.write_all(line.as_bytes()).is_ok() {
		log.size = log.size.saturating_add(line.len() as u64);
	}
}

/// `[YYYY-MM-DD HH:MM:SS.mmm]` in UTC, derived from the system clock without a
/// date-time crate.
fn timestamp() -> String {
	let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
	let secs = elapsed.as_secs();
	let millis = elapsed.subsec_millis();
	let days = (secs / 86_400) as i64;
	let second_of_day = secs % 86_400;
	let (year, month, day) = civil_from_days(days);
	format!(
		"{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{millis:03}",
		second_of_day / 3_600,
		(second_of_day % 3_600) / 60,
		second_of_day % 60,
	)
}

/// Howard Hinnant's `civil_from_days`: convert days since 1970-01-01 to a
/// proleptic Gregorian `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
	let z = days + 719_468;
	let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
	let doe = (z - era * 146_097) as u64;
	let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
	let year = yoe as i64 + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
	let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
	(if month <= 2 { year + 1 } else { year }, month, day)
}

struct LogFile {
	dir:  PathBuf,
	file: File,
	size: u64,
}

impl LogFile {
	fn open(dir: &Path) -> io::Result<Self> {
		let path = dir.join("aragent.log");
		if fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_FILE_BYTES) {
			Self::rotate_file(dir)?;
		}
		let file = OpenOptions::new().create(true).append(true).open(&path)?;
		let size = file.metadata()?.len();
		Ok(Self { dir: dir.to_path_buf(), file, size })
	}

	fn rotate(&mut self) -> io::Result<()> {
		Self::rotate_file(&self.dir)?;
		self.file = OpenOptions::new()
			.create(true)
			.append(true)
			.open(self.dir.join("aragent.log"))?;
		self.size = 0;
		Ok(())
	}

	fn rotate_file(dir: &Path) -> io::Result<()> {
		let path = dir.join("aragent.log");
		let rotated = dir.join("aragent.log.1");
		match fs::remove_file(&rotated) {
			Ok(()) => {},
			Err(error) if error.kind() == io::ErrorKind::NotFound => {},
			Err(error) => return Err(error),
		}
		fs::rename(path, rotated)
	}
}

#[cfg(target_os = "android")]
fn emit_platform(level: Level, tag: &str, message: &str) {
	use std::ffi::{CString, c_char, c_int};

	#[link(name = "log")]
	unsafe extern "C" {
		// SAFETY: `__android_log_write` is part of Android NDK `liblog` (API >= 3)
		// and takes valid NUL-terminated C strings for tag and text.
		fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
	}

	let safe_tag = tag.replace('\0', "?");
	let Ok(c_tag) = CString::new(safe_tag) else {
		return;
	};
	let Ok(c_msg) = CString::new(message) else {
		return;
	};
	// SAFETY: `c_tag` and `c_msg` are valid NUL-terminated `CString` instances
	// alive across the synchronous `__android_log_write` call.
	unsafe {
		let _ = __android_log_write(level as c_int, c_tag.as_ptr(), c_msg.as_ptr());
	}
}

#[cfg(not(target_os = "android"))]
fn emit_platform(level: Level, tag: &str, message: &str) {
	if matches!(level, Level::Warn | Level::Error | Level::Fatal)
		|| std::env::var_os("ARAGENT_LOGCAT").is_some()
	{
		eprintln!("[{tag}/{}] {message}", level.label());
	}
}

#[cfg(test)]
mod tests {
	use super::{LogFile, MAX_FILE_BYTES, MAX_LOG_BYTES, sanitize, timestamp, truncate_utf8};

	#[test]
	fn sanitize_redacts_secrets_strips_nul_and_truncates() {
		let raw = format!(
			"Bearer tok-secret sk-abcdefgh123456 \0{}",
			"log line ".repeat(500)
		);
		let clean = sanitize(&raw);
		assert!(!clean.contains("tok-secret"));
		assert!(!clean.contains("sk-abcdefgh123456"));
		assert!(!clean.contains('\0'));
		assert!(clean.ends_with("...(truncated)"));
	}

	#[test]
	fn append_line_writes_redacted_timestamped_lines_and_rotates() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-logcat-write-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("temp log dir");
		let path = dir.join("aragent.log");
		let mut log = LogFile::open(&dir).expect("open log");

		super::append_line(
			&mut log,
			super::Level::Warn,
			"FileTest",
			&sanitize("Bearer tok-secret sk-abcdefgh123456"),
		);
		let text = std::fs::read_to_string(&path).expect("read log");
		let line = text.lines().next().expect("one line");
		assert!(line.starts_with('['), "{line}");
		assert!(line.contains("[WARN] [FileTest]"), "{line}");
		assert!(!line.contains("tok-secret"), "{line}");
		assert!(!line.contains("sk-abcdefgh123456"), "{line}");

		// 3500-byte payloads: 400 writes pass the 1 MiB cap and rotate once.
		for _ in 0..400 {
			super::append_line(&mut log, super::Level::Info, "Rotate", &"x".repeat(3_500));
		}
		assert!(dir.join("aragent.log.1").exists());
		drop(log);
		let size = std::fs::metadata(&path).map_or(0, |meta| meta.len());
		assert!(size > 0 && size < MAX_FILE_BYTES, "current segment is {size} bytes");
		let rotated = std::fs::read_to_string(dir.join("aragent.log.1")).expect("rotated log");
		assert!(rotated.contains("[WARN] [FileTest]"), "first line survived rotation");
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn timestamp_is_utc_millisecond_line_prefix() {
		let text = timestamp();
		assert_eq!(text.len(), 23, "{text}");
		assert_eq!(&text[4..5], "-");
		assert_eq!(&text[7..8], "-");
		assert_eq!(&text[10..11], " ");
		assert_eq!(&text[13..14], ":");
		assert_eq!(&text[16..17], ":");
		assert_eq!(&text[19..20], ".");
		assert!(text.chars().filter(char::is_ascii_digit).count() >= 17, "{text}");
	}

	#[test]
	fn oversized_file_rotates_to_dot_one_on_open() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-logcat-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("temp log dir");
		let path = dir.join("aragent.log");
		std::fs::write(&path, vec![b'x'; MAX_FILE_BYTES as usize + 1]).expect("seed log");
		let log = LogFile::open(&dir).expect("open log");
		assert_eq!(log.size, 0);
		assert!(dir.join("aragent.log.1").exists());
		assert_eq!(truncate_utf8("short", MAX_LOG_BYTES), "short");
		let _ = std::fs::remove_dir_all(&dir);
	}
}
