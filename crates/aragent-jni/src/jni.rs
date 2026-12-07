//! `dev.aragent.core.nativebridge.AragentJni` native methods.
//!
//! Every entry returns through [`catch_envelope`], so no Rust panic crosses the
//! JNI boundary and every failure is a redacted `{"ok":false,...}` envelope.
//! Blocking bridge calls (init, command dispatch, shutdown) run on the calling
//! Kotlin thread; frame delivery runs on the RPC host's worker threads and
//! attaches them to the JVM per callback.

use std::{
	panic::{AssertUnwindSafe, catch_unwind},
	sync::{Arc, LazyLock, Mutex, mpsc},
	thread,
};

use aragent::{auth::error::redact, rpc::session::FrameSink};
use jni::{
	Env, EnvUnowned,
	errors::{Result as JniResult, ThrowRuntimeExAndDefault},
	jni_sig, jni_str,
	objects::{JObject, JString, JValue},
	refs::{Global, Reference},
	vm::JavaVM,
};

use crate::bridge::{self, Bridge};

static BRIDGE: LazyLock<Bridge> = LazyLock::new(Bridge::new);

fn bridge() -> &'static Bridge {
	&BRIDGE
}

/// A `FrameSink` that forwards each JSON frame to Kotlin's `onFrame` on one
/// ordered worker thread.
///
/// `onFrame` runs Kotlin code that may call back into `getState`/`sendCommand`;
/// running it on the caller thread would execute it while the JNI entry holds
/// `Bridge`'s mutex. The queue makes delivery ordered and reentrancy-safe, and
/// joins on drop so shutdown drains without losing the tail.
struct JniFrameSink {
	sender: Mutex<Option<mpsc::Sender<String>>>,
	worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl JniFrameSink {
	fn new(vm: JavaVM, sink: Global<JObject<'static>>) -> Self {
		let (sender, receiver) = mpsc::channel::<String>();
		let worker = thread::Builder::new()
			.name("aragent-jni-frames".to_string())
			.spawn(move || {
				while let Ok(json) = receiver.recv() {
					match catch_unwind(AssertUnwindSafe(|| deliver(&vm, &sink, &json))) {
						Ok(Ok(())) => {},
						Ok(Err(error)) => eprintln!(
							"aragent-jni: frame delivery failed: {}",
							redact(&error.to_string())
						),
						Err(payload) => {
							eprintln!("aragent-jni: {}", bridge::panic_json(payload.as_ref()));
						},
					}
				}
			})
			.expect("spawn aragent-jni frame worker");
		Self { sender: Mutex::new(Some(sender)), worker: Mutex::new(Some(worker)) }
	}
}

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

impl FrameSink for JniFrameSink {
	fn send(&self, frame: serde_json::Value) {
		let json = frame.to_string();
		let sender = self
			.sender
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		if let Some(sender) = sender
			&& let Err(error) = sender.send(json)
		{
			eprintln!("aragent-jni: frame worker stopped: {}", redact(&error.to_string()));
		}
	}
}

impl Drop for JniFrameSink {
	fn drop(&mut self) {
		// Close the queue first so the worker can drain and exit, then join.
		self
			.sender
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take();
		if let Some(worker) = self
			.worker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take()
		{
			let _ = worker.join();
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
		let sink = Arc::new(JniFrameSink::new(vm, global));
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
