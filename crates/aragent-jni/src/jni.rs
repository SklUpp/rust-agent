//! `dev.aragent.core.nativebridge.AragentJni` native methods.
//!
//! Every entry returns through [`catch_envelope`], so no Rust panic crosses the
//! JNI boundary and every failure is a redacted `{"ok":false,...}` envelope.
//! Blocking bridge calls (init, command dispatch, shutdown) run on the calling
//! Kotlin thread; frame delivery runs on the RPC host's worker threads and
//! attaches them to the JVM per callback.

use std::{
	panic::{AssertUnwindSafe, catch_unwind},
	sync::{Arc, LazyLock},
};

use aragent::{auth::error::redact, rpc::session::FrameSink};
use jni::{
	Env, EnvUnowned,
	errors::{Result as JniResult, ThrowRuntimeExAndDefault},
	jni_sig, jni_str,
	objects::{JObject, JString, JValue},
	refs::Reference,
};

use crate::bridge::{self, Bridge};

static BRIDGE: LazyLock<Bridge> = LazyLock::new(Bridge::new);

fn bridge() -> &'static Bridge {
	&BRIDGE
}

/// A `FrameSink` that forwards each JSON frame to Kotlin's `onFrame`.
struct JniFrameSink {
	vm:   jni::JavaVM,
	sink: jni::refs::Global<JObject<'static>>,
}

impl FrameSink for JniFrameSink {
	fn send(&self, frame: serde_json::Value) {
		let json = frame.to_string();
		let result = catch_unwind(AssertUnwindSafe(|| {
			self.vm.attach_current_thread(|env| -> JniResult<()> {
				let text = env.new_string(&json)?;
				env.call_method(
					&self.sink,
					jni_str!("onFrame"),
					jni_sig!("(Ljava/lang/String;)V"),
					&[JValue::Object(&text)],
				)?;
				Ok(())
			})
		}));
		match result {
			Ok(Ok(())) => {},
			Ok(Err(error)) => eprintln!("aragent-jni: frame delivery failed: {}", redact(&error.to_string())),
			Err(payload) => eprintln!("aragent-jni: {}", bridge::panic_json(payload.as_ref())),
		}
	}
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
fn respond_void(unowned: &mut EnvUnowned<'_>, run: impl FnOnce()) {
	unowned
		.with_env(|_env| -> JniResult<()> {
			if let Err(payload) = catch_unwind(AssertUnwindSafe(run)) {
				eprintln!("aragent-jni: {}", bridge::panic_json(payload.as_ref()));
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
	respond(&mut env, |env| {
		let config_json = config_text(env, &config);
		if sink.is_null() {
			return bridge::error_json("FrameSink must not be null");
		}
		let (global, vm) = match (env.new_global_ref(&sink), env.get_java_vm()) {
			(Ok(global), Ok(vm)) => (global, vm),
			(Err(error), _) | (_, Err(error)) => return bridge::error_json(error),
		};
		let sink = Arc::new(JniFrameSink { vm, sink: global });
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
	let active = active != 0;
	respond_void(&mut env, move || bridge().set_foreground_active(active));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_cancelTurn<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) -> JString<'local> {
	respond(&mut env, |_env| bridge().cancel_turn())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_nativebridge_AragentJni_shutdownRuntime<'local>(
	mut env: EnvUnowned<'local>,
	_this: JObject<'local>,
) {
	respond_void(&mut env, || bridge().shutdown_runtime());
}
