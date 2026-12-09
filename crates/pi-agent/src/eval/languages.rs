//! Per-language scripts, argv, init snippets, and availability resolution.

use std::{
	collections::HashMap,
	io,
	path::{Path, PathBuf},
	sync::{LazyLock, Mutex},
	time::Duration,
};

use tokio_util::sync::CancellationToken;

use super::{
	env::{self, InterpreterRuntime},
	probe::{probe_candidates, CandidateProbe, ProbeCandidate},
	types::{EvalError, EvalLanguage},
	util,
};

pub(crate) const PY_RUNNER: &str = include_str!("runners/runner.py");
pub(crate) const PY_PRELUDE: &str = include_str!("runners/prelude.py");
pub(crate) const RB_RUNNER: &str = include_str!("runners/runner.rb");
pub(crate) const RB_PRELUDE: &str = include_str!("runners/prelude.rb");
pub(crate) const JL_RUNNER: &str = include_str!("runners/runner.jl");
pub(crate) const JL_PRELUDE: &str = include_str!("runners/prelude.jl");
pub(crate) const JS_RUNNER: &str = include_str!("runners/runner.js");
/// QuickJS fallback: same wire protocol without `node:vm`/`require`.
pub(crate) const JS_QJS_RUNNER: &str = include_str!("runners/runner_qjs.js");

pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const JULIA_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
pub(crate) const INTERRUPT_ESCALATION: Duration = Duration::from_secs(5);

/// JavaScript runtime family behind one resolved program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsEngine {
	Bun,
	Node,
	Deno,
	QuickJs,
}

/// Classify a resolved program by file name. Android ships the bundled QuickJS
/// executable as `libaragent_qjs.so` so the native library directory's exec
/// permission applies; desktop installs use plain `qjs`.
pub(crate) fn js_engine(program: &Path) -> JsEngine {
	let name = program
		.file_name()
		.and_then(|name| name.to_str())
		.unwrap_or_default()
		.to_ascii_lowercase();
	if name == "qjs" || name == "qjs.exe" || name.starts_with("libaragent_qjs") {
		JsEngine::QuickJs
	} else if name == "deno" || name == "deno.exe" {
		JsEngine::Deno
	} else if name == "node" || name == "node.exe" {
		JsEngine::Node
	} else {
		JsEngine::Bun
	}
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScriptAssets {
	pub runner: &'static str,
	pub prelude: &'static str,
	pub extension: &'static str,
}

pub(crate) fn assets(language: EvalLanguage, program: &Path) -> ScriptAssets {
	match language {
		EvalLanguage::Py => ScriptAssets { runner: PY_RUNNER, prelude: PY_PRELUDE, extension: "py" },
		EvalLanguage::Rb => ScriptAssets { runner: RB_RUNNER, prelude: RB_PRELUDE, extension: "rb" },
		EvalLanguage::Jl => ScriptAssets { runner: JL_RUNNER, prelude: JL_PRELUDE, extension: "jl" },
		EvalLanguage::Js => match js_engine(program) {
			JsEngine::QuickJs => ScriptAssets { runner: JS_QJS_RUNNER, prelude: "", extension: "js" },
			// Deno only treats `.cjs` as CommonJS, which the Node-compatible
			// runner needs for its `require("node:*")` imports.
			JsEngine::Deno => ScriptAssets { runner: JS_RUNNER, prelude: "", extension: "cjs" },
			JsEngine::Bun | JsEngine::Node => {
				ScriptAssets { runner: JS_RUNNER, prelude: "", extension: "js" }
			},
		},
	}
}

pub(crate) fn startup_timeout(language: EvalLanguage) -> Duration {
	match language {
		EvalLanguage::Jl => JULIA_STARTUP_TIMEOUT,
		_ => STARTUP_TIMEOUT,
	}
}

fn temp_root() -> PathBuf {
	std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from)
}

/// Stage a runner script under the temp dir, keyed by content hash.
pub(crate) fn stage_runner(language: EvalLanguage, program: &Path) -> io::Result<PathBuf> {
	let assets = assets(language, program);
	let hash = xxhash_rust::xxh64::xxh64(assets.runner.as_bytes(), 0);
	let dir = temp_root().join(format!("omp-{}-runner", language.token()));
	std::fs::create_dir_all(&dir)?;
	let path = dir.join(format!("runner-{hash:016x}.{}", assets.extension));
	if !path.is_file() {
		std::fs::write(&path, assets.runner)?;
	}
	Ok(path)
}

/// Spawn argv for one language, given the resolved interpreter and staged script.
pub(crate) fn argv(language: EvalLanguage, program: &Path, script: &Path) -> Vec<String> {
	let engine = js_engine(program);
	let program = program.display().to_string();
	let script = script.display().to_string();
	match language {
		EvalLanguage::Py => vec![program, "-u".to_string(), script],
		EvalLanguage::Rb => vec![program, script],
		EvalLanguage::Jl => vec![
			program,
			"--startup-file=no".to_string(),
			"--history-file=no".to_string(),
			"--color=no".to_string(),
			"--project=@.".to_string(),
			script,
		],
		EvalLanguage::Js => match engine {
			// `--std` exposes QuickJS's std/os namespaces to the runner and to
			// cells; `-m` loads the runner as an ES module for stable parsing.
			JsEngine::QuickJs => {
				vec![program, "--std".to_string(), "-m".to_string(), script]
			},
			// Deno needs an explicit subcommand and permissions, and the staged
			// runner uses CommonJS `require("node:*")` imports.
			JsEngine::Deno => vec![
				program,
				"run".to_string(),
				"-A".to_string(),
				"--quiet".to_string(),
				"--no-config".to_string(),
				script,
			],
			JsEngine::Bun | JsEngine::Node => vec![program, script],
		},
	}
}

/// Runtime init cell executed once after spawn.
pub(crate) fn init_script(language: EvalLanguage, cwd: &Path) -> String {
	let literal = serde_json::to_string(&cwd.display().to_string()).unwrap_or_else(|_| "\".\"".to_string());
	match language {
		EvalLanguage::Py => format!(
			"import os, sys\n__omp_cwd = {literal}\nos.chdir(__omp_cwd)\n\
			 if __omp_cwd not in sys.path:\n    sys.path.insert(0, __omp_cwd)"
		),
		EvalLanguage::Rb => format!(
			"__omp_init_cwd = {literal}\nDir.chdir(__omp_init_cwd) rescue nil\n\
			 $LOAD_PATH.delete(__omp_init_cwd)\n$LOAD_PATH.unshift(__omp_init_cwd)"
		),
		EvalLanguage::Jl => {
			let encoded = util::base64_encode(cwd.display().to_string().as_bytes());
			format!(
				"__omp_init_cwd = String(Base64.base64decode(\"{encoded}\"))\n\
				 try cd(__omp_init_cwd) catch; end\n\
				 if !(__omp_init_cwd in LOAD_PATH); pushfirst!(LOAD_PATH, __omp_init_cwd); end"
			)
		},
		EvalLanguage::Js => format!("process.chdir({literal});"),
	}
}

pub(crate) fn exit_payload(language: EvalLanguage) -> &'static str {
	match language {
		EvalLanguage::Jl => "exit",
		_ => "{\"type\":\"exit\"}",
	}
}

/// Message shown when the interpreter is genuinely absent.
pub(crate) fn missing_runtime_message(language: EvalLanguage) -> String {
	match language {
		EvalLanguage::Py => "Python executable not found on PATH".to_string(),
		EvalLanguage::Js => {
			"JavaScript runtime not found on PATH. eval js requires Bun, Node, Deno, or QuickJS \
			 (`qjs`/`libaragent_qjs.so`)."
				.to_string()
		},
		EvalLanguage::Rb => "Ruby executable not found on PATH".to_string(),
		EvalLanguage::Jl => {
			"Julia executable not found on PATH. Please install Julia (https://julialang.org/).".to_string()
		},
	}
}

static AVAILABILITY: LazyLock<Mutex<HashMap<String, InterpreterRuntime>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

fn cache_key(language: EvalLanguage, cwd: &Path, interpreter: Option<&str>) -> String {
	format!(
		"{}\0{}\0{}",
		language.token(),
		cwd.display(),
		interpreter.unwrap_or("")
	)
}

/// Throwaway readiness probe for one candidate interpreter.
type ProbeFn = fn(&Path) -> Vec<String>;

/// Discovery result for one backend: candidates in priority order, plus how
/// their readiness is proven (`None` means only the kernel handshake can).
struct Discovery {
	candidates: Vec<InterpreterRuntime>,
	probe: Option<ProbeFn>,
}

/// Candidate runtimes, filtered env included, in priority order.
fn discovery(
	language: EvalLanguage,
	cwd: &Path,
	base_env: &HashMap<String, String>,
	interpreter: Option<&str>,
) -> Discovery {
	let base = env::filter_env(language, base_env);
	let (candidates, probe): (Vec<InterpreterRuntime>, Option<ProbeFn>) = match language {
		EvalLanguage::Py => (
			env::enumerate_python(cwd, &base, interpreter),
			Some(probe_python as ProbeFn),
		),
		EvalLanguage::Rb => (
			env::enumerate_binary(cwd, &base, "ruby", interpreter),
			Some(probe_ruby as ProbeFn),
		),
		// Bun/Node/Deno keep the Node-compatible runner; QuickJS uses the
		// `std`/`os` runner. Probe order decides which runtime a cell gets.
		EvalLanguage::Js => (env::enumerate_js(&base), Some(probe_js as ProbeFn)),
		// Julia boots its whole sysimage whatever the argv, so discovery only
		// validates paths here and the kernel handshake proves readiness.
		EvalLanguage::Jl => (
			match interpreter {
				Some(interpreter) => {
					let program = env::resolve_explicit_path(interpreter, cwd, &base);
					vec![InterpreterRuntime::new(program, base)]
				},
				None => env::which_all("julia", &base)
					.into_iter()
					.map(|program| InterpreterRuntime::new(program, base.clone()))
					.collect(),
			},
			None,
		),
	};
	Discovery { candidates, probe }
}

fn probe_python(program: &Path) -> Vec<String> {
	vec![program.display().to_string(), "-c".to_string(), "import sys;sys.exit(0)".to_string()]
}

fn probe_ruby(program: &Path) -> Vec<String> {
	vec![program.display().to_string(), "-e".to_string(), "exit 0".to_string()]
}

fn probe_js(program: &Path) -> Vec<String> {
	// Bun, Node, and Deno all answer `--version`. Classic QuickJS may not, but
	// every build accepts `-e` and exits after evaluating it.
	if js_engine(program) == JsEngine::QuickJs {
		vec![program.display().to_string(), "-e".to_string(), String::new()]
	} else {
		vec![program.display().to_string(), "--version".to_string()]
	}
}

/// How discovery proved an interpreter.
#[derive(Debug)]
pub(crate) enum RuntimeResolution {
	/// A bounded throwaway probe exited 0.
	Probed(InterpreterRuntime),
	/// Candidates in priority order; the caller starts the real kernel for each
	/// and caches the first one whose handshake succeeds.
	Handshake(Vec<InterpreterRuntime>),
}

/// Interpreter already proven for this (language, cwd, interpreter) triple.
pub(crate) fn cached_runtime(
	language: EvalLanguage,
	cwd: &Path,
	interpreter: Option<&str>,
) -> Option<InterpreterRuntime> {
	let key = cache_key(language, cwd, interpreter);
	AVAILABILITY
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.get(&key)
		.cloned()
}

/// Record a runtime proven by a successful kernel handshake.
pub(crate) fn remember_runtime(
	language: EvalLanguage,
	cwd: &Path,
	interpreter: Option<&str>,
	runtime: &InterpreterRuntime,
) {
	let key = cache_key(language, cwd, interpreter);
	AVAILABILITY
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.insert(key, runtime.clone());
}

/// Resolve a runtime, caching successes per (language, cwd, interpreter).
/// Failures are never cached so a mid-session install is picked up.
pub(crate) async fn resolve_runtime(
	language: EvalLanguage,
	cwd: &Path,
	base_env: &HashMap<String, String>,
	interpreter: Option<&str>,
	cancellation: &CancellationToken,
	timeout_ms: Option<u64>,
) -> Result<RuntimeResolution, EvalError> {
	// Julia readiness is the kernel handshake itself, so it never takes the
	// cached shortcut here: the caller decides between reusing a live kernel and
	// booting a bounded replacement (`cell_timeout_ms`).
	if language != EvalLanguage::Jl
		&& let Some(runtime) = cached_runtime(language, cwd, interpreter)
	{
		return Ok(RuntimeResolution::Probed(runtime));
	}
	let Discovery { candidates, probe } = discovery(language, cwd, base_env, interpreter);
	if candidates.is_empty() {
		// A proven interpreter outlives PATH changes; the caller still decides
		// whether to reuse its live kernel or boot a bounded replacement.
		if let Some(runtime) = cached_runtime(language, cwd, interpreter) {
			return Ok(RuntimeResolution::Handshake(vec![runtime]));
		}
		return Err(EvalError::Unavailable(missing_runtime_message(language)));
	}
	let Some(probe) = probe else {
		return Ok(RuntimeResolution::Handshake(candidates));
	};
	let probes: Vec<ProbeCandidate> = candidates
		.iter()
		.map(|runtime| ProbeCandidate {
			command: probe(&runtime.program),
			env: runtime.env.clone(),
			label: runtime.label.clone(),
		})
		.collect();
	match probe_candidates(&probes, cwd, cancellation, timeout_ms).await {
		CandidateProbe::Ok(index) => {
			let runtime = candidates[index].clone();
			remember_runtime(language, cwd, interpreter, &runtime);
			Ok(RuntimeResolution::Probed(runtime))
		},
		CandidateProbe::Aborted => Err(EvalError::Aborted(format!(
			"{} availability probe was cancelled",
			language.display_name()
		))),
		CandidateProbe::Failed(failures) => Err(EvalError::Unavailable(format!(
			"No working {} interpreter found. Tried: {}",
			language.display_name(),
			failures.join("; ")
		))),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn runners_are_staged_and_reused() {
		let python = Path::new("/usr/bin/python3");
		let first = stage_runner(EvalLanguage::Py, python).expect("stage py");
		let second = stage_runner(EvalLanguage::Py, python).expect("stage py again");
		assert_eq!(first, second);
		assert!(first.is_file());
	}

	#[test]
	fn js_assets_follow_the_resolved_engine() {
		let bun = assets(EvalLanguage::Js, Path::new("/usr/bin/bun"));
		assert_eq!(bun.runner, JS_RUNNER);
		assert_eq!(bun.extension, "js");

		let node = assets(EvalLanguage::Js, Path::new("/usr/bin/node"));
		assert_eq!(node.runner, JS_RUNNER);

		let deno = assets(EvalLanguage::Js, Path::new("/usr/bin/deno"));
		assert_eq!(deno.runner, JS_RUNNER);
		assert_eq!(deno.extension, "cjs", "Deno needs CommonJS for node: builtins");

		let qjs = assets(EvalLanguage::Js, Path::new("/usr/bin/qjs"));
		assert_eq!(qjs.runner, JS_QJS_RUNNER);
		let android = assets(EvalLanguage::Js, Path::new("/data/app/lib/libaragent_qjs.so"));
		assert_eq!(android.runner, JS_QJS_RUNNER);
	}

	#[test]
	fn js_argv_matches_each_engine() {
		let script = Path::new("/tmp/runner.js");
		assert_eq!(
			argv(EvalLanguage::Js, Path::new("/bin/bun"), script),
			vec!["/bin/bun".to_string(), "/tmp/runner.js".to_string()]
		);
		assert_eq!(
			argv(EvalLanguage::Js, Path::new("/bin/node"), script),
			vec!["/bin/node".to_string(), "/tmp/runner.js".to_string()]
		);
		let deno = argv(EvalLanguage::Js, Path::new("/bin/deno"), script);
		assert_eq!(deno[0], "/bin/deno");
		assert_eq!(deno[1], "run");
		assert_eq!(deno[2], "-A");
		assert_eq!(deno[3], "--quiet");
		let qjs = argv(EvalLanguage::Js, Path::new("/bin/qjs"), Path::new("/tmp/runner-1.js"));
		assert_eq!(
			qjs,
			vec![
				"/bin/qjs".to_string(),
				"--std".to_string(),
				"-m".to_string(),
				"/tmp/runner-1.js".to_string()
			]
		);
	}

	#[test]
	fn quickjs_runner_uses_std_and_os_without_node_vm() {
		assert!(JS_QJS_RUNNER.contains("std.in.getline"));
		assert!(JS_QJS_RUNNER.contains("std.out.puts"));
		assert!(JS_QJS_RUNNER.contains("os.chdir"));
		// Classic QuickJS and quickjs-ng register system modules under different
		// names, so the runner must use the globals installed by `--std`.
		assert!(JS_QJS_RUNNER.contains("globalThis.std"));
		assert!(!JS_QJS_RUNNER.contains("import * as std"));
		assert!(!JS_QJS_RUNNER.contains("require(\"node:vm\")"));
		assert!(!JS_QJS_RUNNER.contains("createRequire"));
	}

	#[test]
	fn python_home_is_available_to_bundled_interpreter() {
		let env = HashMap::from([
			("PATH".to_string(), "/data/app/lib".to_string()),
			("PYTHONHOME".to_string(), "/data/python".to_string()),
			("PYTHONPATH".to_string(), "/data/python/lib".to_string()),
			("LD_LIBRARY_PATH".to_string(), "/data/app/lib".to_string()),
		]);
		let filtered = env::filter_env(EvalLanguage::Py, &env);
		assert_eq!(filtered.get("PYTHONHOME").map(String::as_str), Some("/data/python"));
		assert_eq!(filtered.get("PYTHONPATH").map(String::as_str), Some("/data/python/lib"));
		assert_eq!(filtered.get("LD_LIBRARY_PATH").map(String::as_str), Some("/data/app/lib"));
	}

	#[test]
	fn julia_init_base64_round_trips_path() {
		let script = init_script(EvalLanguage::Jl, Path::new("/tmp/a b"));
		assert!(script.contains(&util::base64_encode(b"/tmp/a b")));
	}

	#[tokio::test]
	async fn missing_julia_has_actionable_prerequisite() {
		let cancellation = CancellationToken::new();
		let base = HashMap::from([("PATH".to_string(), "/nonexistent".to_string())]);
		let error = resolve_runtime(
			EvalLanguage::Jl,
			Path::new("."),
			&base,
			None,
			&cancellation,
			Some(1000),
		)
		.await
		.expect_err("no julia");
		assert!(error.to_string().contains("install Julia"));
	}
}
