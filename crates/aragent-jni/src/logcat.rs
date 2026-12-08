//! Android logcat writer and panic hook for `aragent-jni`.
//!
//! Uses Android NDK `liblog` (`__android_log_write`) directly on Android targets
//! and falls back to `stderr` for warnings/errors on host test targets without
//! adding external crate dependencies. All messages pass through credential
//! redaction, strip embedded NUL bytes, and truncate safely for logcat buffers.

use std::sync::Once;

use aragent::auth::error::redact;

const MAX_LOG_BYTES: usize = 3500;
static PANIC_HOOK: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Level {
	Debug = 3,
	Info = 4,
	Warn = 5,
	Error = 6,
	Fatal = 7,
}

#[cfg(not(target_os = "android"))]
impl Level {
	const fn label(self) -> &'static str {
		match self {
			Self::Debug => "D",
			Self::Info => "I",
			Self::Warn => "W",
			Self::Error => "E",
			Self::Fatal => "F",
		}
	}
}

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
	use super::{MAX_LOG_BYTES, sanitize};

	#[test]
	fn sanitize_redacts_secrets_strips_nul_and_truncates() {
		let raw = format!(
			"Bearer tok-secret sk-abcdefgh123456\0{}",
			"x".repeat(MAX_LOG_BYTES + 200)
		);
		let clean = sanitize(&raw);
		assert!(!clean.contains("tok-secret"));
		assert!(!clean.contains("sk-abcdefgh123456"));
		assert!(!clean.contains('\0'));
		assert!(clean.ends_with("...(truncated)"));
	}
}
