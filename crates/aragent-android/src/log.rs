//! Shared log sink for the JNI bridge and store diagnostics.
//!
//! Unconditional (not behind the android-only `jni` module) so host
//! builds compile: `store::blob` logs through here on every target.

/// Log message hygiene: logcat/stderr lines are single-line, so every
/// control character (NUL, CR/LF from a multi-line panic payload, tab,
/// DEL/C1) collapses to a space before the text reaches `CString` or
/// stderr — a forged newline in a panic detail can never spoof extra
/// log lines. Printable characters (including non-ASCII) pass through.
pub(crate) fn sanitize_log_message(message: &str) -> String {
	message
		.chars()
		.map(|c| if c.is_control() { ' ' } else { c })
		.collect()
}

/// Log one error line: Android logcat (`__android_log_write`, tag
/// `aragent`, `ANDROID_LOG_ERROR`) on Android, stderr elsewhere. Mirrors
/// the `emit_platform` shim in `aragent-jni`'s logcat module.
#[cfg(target_os = "android")]
pub(crate) fn log_error(message: &str) {
	use std::ffi::{CString, c_char, c_int};

	#[link(name = "log")]
	unsafe extern "C" {
		// SAFETY: `__android_log_write` is part of Android NDK `liblog`
		// (API >= 3) and takes valid NUL-terminated C strings.
		fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
	}

	let safe_text = sanitize_log_message(message);
	let Ok(tag) = CString::new("aragent") else {
		return;
	};
	let Ok(text) = CString::new(safe_text) else {
		return;
	};
	// SAFETY: `tag` and `text` are valid NUL-terminated `CString`s alive
	// across the synchronous `__android_log_write` call. Priority 6 is
	// `ANDROID_LOG_ERROR`.
	unsafe {
		let _ = __android_log_write(6, tag.as_ptr(), text.as_ptr());
	}
}

#[cfg(not(target_os = "android"))]
pub(crate) fn log_error(message: &str) {
	eprintln!("[aragent-android] {}", sanitize_log_message(message));
}

#[cfg(test)]
mod tests {
	use super::sanitize_log_message;

	#[test]
	fn sanitize_replaces_control_chars_with_spaces() {
		assert_eq!(sanitize_log_message("a\nb\rc\u{0}d\te\u{7f}f"), "a b c d e f");
		assert_eq!(sanitize_log_message("plain text 123"), "plain text 123");
		assert_eq!(sanitize_log_message("café"), "café");
	}
}
