//! `dev.aragent.core.nativebridge.AragentJni` native methods.
//!
//! Every entry returns through [`catch_envelope`], so no Rust panic crosses the
//! JNI boundary and every failure is a redacted `{"ok":false,...}` envelope.
//! Blocking bridge calls (init, command dispatch, shutdown) run on the calling
//! Kotlin thread; frame delivery runs on one ordered sink worker that attaches
//! itself to the JVM per callback, so `onFrame` may call back into the bridge.

use std::{
	panic::{AssertUnwindSafe, catch_unwind},
	sync::{Arc, LazyLock},
};

use aragent::auth::error::redact;
use jni::{
	Env, EnvUnowned,
	errors::{Result as JniResult, ThrowRuntimeExAndDefault},
	jni_sig, jni_str,
	objects::{JObject, JString, JValue},
	refs::{Global, Reference},
	vm::JavaVM,
};

use crate::{
	bridge::{self, Bridge, QueuedFrameSink},
	logcat,
};

static BRIDGE: LazyLock<Bridge> = LazyLock::new(Bridge::new);

fn bridge() -> &'static Bridge {
	&BRIDGE
}

/// Deliver one queued frame to Kotlin. Runs on the sink worker thread.
fn deliver(vm: &JavaVM, sink: &Global<JObject<'static>>, json: &str) -> JniResult<()> {
	vm.attach_current_thread(|env| -> JniResult<()> {
		let text = env.new_string(json)?;
		env.call_method(
			sink,
			jni_str!("onFrame"),
			jni_sig!("(Ljava/lang/String;)V"),
			&[JValue::Object(&text)],
		)?;
		Ok(())
	})
}

/// Resolve a string-returning native call: run the body, catch panics, and
/// convert the envelope into a Java string. `new_string` itself is inside the
/// `with_env` closure so its failure is reported through the same policy.
fn respond<'local>(
	unowned: &mut EnvUnowned<'local>,
	run: impl FnOnce(&mut Env<'local>) -> String,
) -> JString<'local> {
	unowned
		.with_env(|env| -> JniResult<JString<'local>> {
			let text = bridge::catch_envelope(|| run(env));
			env.new_string(text)
		})
		.resolve::<ThrowRuntimeExAndDefault>()
}

/// Resolve a `void` native call, swallowing (and logging) a Rust panic.
fn respond_void(unowned: &mut EnvUnowned<'_>, op: &str, run: impl FnOnce()) {
	unowned
		.with_env(|_env| -> JniResult<()> {
			if let Err(payload) = catch_unwind(AssertUnwindSafe(run)) {
				logcat::error(
					"AragentJni",
					&format!("{op} panic: {}", bridge::panic_json(payload.as_ref())),
				);
			}
			Ok(())
		})
		.resolve::<ThrowRuntimeExAndDefault>();
}

fn config_text(env: &mut Env<'_>, config: &JString<'_>) -> String {
	match config.try_to_string(env) {
		Ok(text) => text,
		Err(error) => bridge::error_json(error),
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_initRuntime<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	config: JString<'local>,
	sink: JObject<'local>,
) -> JString<'local> {
	logcat::install_panic_hook();
	respond(&mut env, |env| {
		let config_json = config_text(env, &config);
		if sink.is_null() {
			logcat::error("AragentJni", "initRuntime called with null FrameSink");
			return bridge::error_json("FrameSink must not be null");
		}
		let (global, vm) = match (env.new_global_ref(&sink), env.get_java_vm()) {
			(Ok(global), Ok(vm)) => (global, vm),
			(Err(error), _) | (_, Err(error)) => {
				logcat::error("AragentJni", &format!("initRuntime JNI setup failed: {error}"));
				return bridge::error_json(error);
			},
		};
		let sink = Arc::new(QueuedFrameSink::new(move |json| {
			match catch_unwind(AssertUnwindSafe(|| deliver(&vm, &global, &json))) {
				Ok(Ok(())) => {},
				Ok(Err(error)) => logcat::error(
					"AragentJni",
					&format!("frame delivery failed: {}", redact(&error.to_string())),
				),
				Err(payload) => logcat::error(
					"AragentJni",
					&format!("frame delivery panic: {}", bridge::panic_json(payload.as_ref())),
				),
			}
		}));
		bridge().init_runtime(&config_json, sink)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_sendCommand<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	command: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let command_json = config_text(env, &command);
		bridge().send_command(&command_json)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_getState<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) -> JString<'local> {
	respond(&mut env, |_env| bridge().get_state())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_getMessages<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) -> JString<'local> {
	respond(&mut env, |_env| bridge().get_messages())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_setForegroundActive<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	active: jni::sys::jboolean,
) {
	respond_void(&mut env, "setForegroundActive", move || {
		bridge().set_foreground_active(active);
	});
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_cancelTurn<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) -> JString<'local> {
	respond(&mut env, |_env| bridge().cancel_turn())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_listSessions<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let dir = config_text(env, &sessions_dir);
		bridge().list_sessions(&dir)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_deleteSession<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
	session_id: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let dir = config_text(env, &sessions_dir);
		let id = config_text(env, &session_id);
		bridge().delete_session(&dir, &id)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_getSettingsCatalog<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	workspace_dir: JString<'local>,
	config_dir: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let workspace = config_text(env, &workspace_dir);
		let config = config_text(env, &config_dir);
		bridge().get_settings_catalog(&workspace, &config)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_setSetting<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	workspace_dir: JString<'local>,
	config_dir: JString<'local>,
	path: JString<'local>,
	value_json: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let workspace = config_text(env, &workspace_dir);
		let config = config_text(env, &config_dir);
		let path = config_text(env, &path);
		let value = config_text(env, &value_json);
		bridge().set_setting(&workspace, &config, &path, &value)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_runBlobGc<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
	apply: jni::sys::jboolean,
) -> JString<'local> {
	respond(&mut env, |env| {
		let dir = config_text(env, &sessions_dir);
		bridge().run_blob_gc(&dir, apply != 0)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_moveSession<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
	session_id: JString<'local>,
	target_cwd: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let dir = config_text(env, &sessions_dir);
		let id = config_text(env, &session_id);
		let cwd = config_text(env, &target_cwd);
		bridge().move_session(&dir, &id, &cwd)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_exportSessionZip<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
	sessions_dir: JString<'local>,
	session_id: JString<'local>,
	output_path: JString<'local>,
) -> JString<'local> {
	respond(&mut env, |env| {
		let dir = config_text(env, &sessions_dir);
		let id = config_text(env, &session_id);
		let output = config_text(env, &output_path);
		bridge().export_session_zip(&dir, &id, &output)
	})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_shutdownRuntime<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) {
	respond_void(&mut env, "shutdownRuntime", || bridge().shutdown_runtime());
}
