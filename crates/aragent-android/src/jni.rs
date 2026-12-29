//! JNI surface for `dev.aragent.agent.AgentNative` (`libaragent_android.so`).

use std::{
	panic::{AssertUnwindSafe, catch_unwind},
	path::{Path, PathBuf},
	sync::{Arc, Mutex, Once},
};

use jni::{
	Env, EnvUnowned,
	errors::{Result as JniResult, ThrowRuntimeExAndDefault},
	objects::{JObject, JString},
};
use serde_json::json;

use crate::{Bridge, log::log_error};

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
			// The dump path must never double-panic: guard both writes.
			let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
				crate::log::write_panic_dump(info);
			}));
			let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
				log_error(&format!("[aragent-android] panic: {info}"));
			}));
			previous(info);
		}));
	});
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
	total_mem_mb: jni::sys::jlong,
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
		// Kotlin passes `<filesDir>/<configDir>/sessions` (agent-app:
		// `filesDir/agent/sessions`; frozen app: `filesDir/aragent/sessions`),
		// so the app `filesDir` is the sessions dir's grandparent.
		let files_dir = Path::new(&sessions_dir)
			.parent()
			.and_then(Path::parent)
			.filter(|dir| !dir.as_os_str().is_empty())
			.map(Path::to_path_buf)
			.or_else(|| {
				Path::new(&sessions_dir)
					.parent()
					.filter(|dir| !dir.as_os_str().is_empty())
					.map(Path::to_path_buf)
			})
			.unwrap_or_else(|| PathBuf::from("."));
		crate::log::init(files_dir);
		let total_mem_mb = u64::try_from(total_mem_mb).unwrap_or(0);
		match Bridge::new(sessions_dir, workspace_dir, router_url, api_key, total_mem_mb) {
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
pub extern "system" fn Java_dev_aragent_agent_AgentNative_nativeSetVerbose<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	on: jni::sys::jboolean,
) {
	respond_void(&mut env, || {
		crate::log::set_verbose(on);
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

// Characterization tests (Wave 3 re-review): the three pure wire
// helpers need no JNI env — pin their exact JSON shapes (key order
// follows json! insertion order) so a refactor cannot drift the
// Kotlin-side parsers that consume them.
#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ok_json_shape() {
		assert_eq!(ok_json(), r#"{"ok":true}"#);
	}

	#[test]
	fn error_json_shape_and_escaping() {
		assert_eq!(error_json("boom"), r#"{"ok":false,"error":"boom"}"#);
		// Quotes/control chars are escaped by serde json!, never raw.
		assert_eq!(error_json("a\"b\nc"), r#"{"ok":false,"error":"a\"b\nc"}"#);
	}

	#[test]
	fn protocol_error_json_shape() {
		assert_eq!(
			protocol_error_json("req-1", "nope"),
			r#"{"v":1,"id":"req-1","ok":false,"error":{"code":"Internal","message":"nope"}}"#
		);
	}

	#[test]
	fn empty_batch_fallback_matches_drain_wire_format() {
		// EMPTY_EVENT_BATCH_JSON is the panic/no-bridge fallback: it
		// must stay a valid EventBatch envelope for the Kotlin parser.
		let parsed: serde_json::Value =
			serde_json::from_str(EMPTY_EVENT_BATCH_JSON).expect("valid json");
		assert_eq!(parsed["events"], serde_json::json!([]));
		assert_eq!(parsed["hasMore"], false);
	}
}
