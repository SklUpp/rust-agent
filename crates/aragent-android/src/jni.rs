//! JNI surface for `dev.aragent.agent.AgentNative` (`libaragent_android.so`).

use std::{
	panic::{AssertUnwindSafe, catch_unwind},
	sync::{Arc, Mutex, Once},
};

use jni::{
	Env, EnvUnowned,
	errors::{Result as JniResult, ThrowRuntimeExAndDefault},
	objects::{JObject, JString},
};
use serde_json::json;

use crate::Bridge;

static BRIDGE: Mutex<Option<Arc<Bridge>>> = Mutex::new(None);

/// Empty drain payload in the current wire format (see
/// [`crate::bridge::EventBatch`]); also the panic/no-bridge fallback.
const EMPTY_EVENT_BATCH_JSON: &str = r#"{"events":[],"hasMore":false}"#;

/// Installs (once) a panic hook that mirrors every panic to logcat via
/// [`log_error`], chaining the previously installed hook. Runtime init
/// may run more than once, hence the [`Once`] guard.
static PANIC_HOOK: Once = Once::new();

fn install_panic_hook() {
	PANIC_HOOK.call_once(|| {
		let previous = std::panic::take_hook();
		std::panic::set_hook(Box::new(move |info| {
			log_error(&format!("[aragent-android] panic: {info}"));
			previous(info);
		}));
	});
}

/// Log message hygiene: logcat/stderr lines are single-line, so every
/// control character (NUL, CR/LF from a multi-line panic payload, tab,
/// DEL/C1) collapses to a space before the text reaches `CString` or
/// stderr — a forged newline in a panic detail can never spoof extra
/// log lines. Printable characters (including non-ASCII) pass through.
fn sanitize_log_message(message: &str) -> String {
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

fn error_json(message: &str) -> String {
	json!({"ok": false, "error": message}).to_string()
}

fn protocol_error_json(id: &str, message: &str) -> String {
	json!({
		"v": 1,
		"id": id,
		"ok": false,
		"error": {"code": "Internal", "message": message},
	})
	.to_string()
}

fn ok_json() -> String {
	json!({"ok": true}).to_string()
}

fn string_arg(env: &mut Env<'_>, value: &JString<'_>) -> std::result::Result<String, String> {
	value
		.try_to_string(env)
		.map_err(|_| "invalid JNI string argument".to_string())
}

fn respond<'local>(
	unowned: &mut EnvUnowned<'local>,
	panic_response: String,
	run: impl FnOnce(&mut Env<'local>) -> String,
) -> JString<'local> {
	unowned
		.with_env(|env| -> JniResult<JString<'local>> {
			let text = catch_unwind(AssertUnwindSafe(|| run(env))).unwrap_or(panic_response);
			env.new_string(text)
		})
		.resolve::<ThrowRuntimeExAndDefault>()
}

fn respond_void(unowned: &mut EnvUnowned<'_>, run: impl FnOnce()) {
	unowned
		.with_env(|_env| -> JniResult<()> {
			if let Err(payload) = catch_unwind(AssertUnwindSafe(run)) {
				// A panic must not cross the JNI boundary. The panic hook
				// installed at runtime init already mirrored it to logcat;
				// log the swallowed payload here too (covers panics before
				// init, where no hook is installed yet).
				let detail = payload
					.downcast_ref::<&str>()
					.map(|text| (*text).to_string())
					.or_else(|| payload.downcast_ref::<String>().cloned())
					.unwrap_or_else(|| "unknown panic payload".to_string());
				log_error(&format!(
					"[aragent-android] panic in void JNI operation swallowed: {detail}"
				));
			}
			Ok(())
		})
		.resolve::<ThrowRuntimeExAndDefault>();
}

fn bridge() -> Option<Arc<Bridge>> {
	BRIDGE
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.clone()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeInitRuntime<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
	workspace_dir: JString<'local>,
	router_url: JString<'local>,
	api_key: JString<'local>,
) -> JString<'local> {
	install_panic_hook();
	respond(&mut env, error_json("internal panic"), |env| {
		let (Ok(sessions_dir), Ok(workspace_dir), Ok(router_url), Ok(api_key)) = (
			string_arg(env, &sessions_dir),
			string_arg(env, &workspace_dir),
			string_arg(env, &router_url),
			string_arg(env, &api_key),
		) else {
			return error_json("invalid init argument");
		};
		let mut guard = BRIDGE
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		if guard.is_some() {
			return error_json("runtime already initialized");
		}
		match Bridge::new(sessions_dir, workspace_dir, router_url, api_key) {
			Ok(bridge) => {
				*guard = Some(Arc::new(bridge));
				ok_json()
			},
			Err(error) => error_json(&error.message),
		}
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeRequest<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	raw: JString<'local>,
) -> JString<'local> {
	respond(&mut env, protocol_error_json("", "internal panic"), |env| {
		let Ok(raw) = string_arg(env, &raw) else {
			return protocol_error_json("", "invalid request argument");
		};
		let id = aragent_engine::protocol::parse_id_only(&raw);
		let Some(bridge) = bridge() else {
			return protocol_error_json(&id, "runtime is not initialized");
		};
		bridge.request(&raw)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeDrainEvents<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) -> JString<'local> {
	respond(&mut env, EMPTY_EVENT_BATCH_JSON.to_string(), |_env| {
		let Some(bridge) = bridge() else {
			return EMPTY_EVENT_BATCH_JSON.to_string();
		};
		let batch = bridge.events();
		json!({ "events": batch.events, "hasMore": batch.has_more }).to_string()
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeSetForeground<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	active: jni::sys::jboolean,
) {
	respond_void(&mut env, || {
		if let Some(bridge) = bridge() {
			bridge.set_foreground(active);
		}
	});
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeShutdown<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) {
	respond_void(&mut env, || {
		let bridge = BRIDGE
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take();
		if let Some(bridge) = bridge {
			bridge.shutdown();
		}
	});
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
