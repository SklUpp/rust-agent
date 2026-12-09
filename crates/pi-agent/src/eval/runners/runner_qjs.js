// Persistent JavaScript kernel for arag eval (QuickJS fallback, no node:vm).
//
// Protocol: one JSON request per stdin line ({id,code,cwd,env,silent,storeHistory}
// or {type:"exit"}); JSON frames on stdout. QuickJS exposes the same primitives
// the Node runner gets from node:vm by evaluating cells indirectly in the global
// scope, so top-level `var` bindings survive across cells; async cells publish
// their declarations on `globalThis` because their wrapper has function scope.
//
// This runner intentionally depends only on QuickJS `std`/`os`:
// - frames and console output go through `std.out.puts` / `std.err.puts`;
// - stdin is read line-by-line with `std.in.getline()`;
// - cwd changes use `os.getcwd()`/`os.chdir()`;
// - top-level let/const/class are demoted to var, static imports are rewritten
//   to `__omp_import__` (dynamic `import()`).
//
// `--std` (passed by the kernel argv) installs the engine's `std`/`os` module
// namespaces as globals. Classic QuickJS registers them as "std"/"os" while
// quickjs-ng registers "qjs:std"/"qjs:os", but both preludes set the same
// globalThis.std/os, so a static import would bind the runner to one fork.
const std = globalThis.std;
const os = globalThis.os;
if (!std || !os) throw new Error("QuickJS runner requires --std");

const emitRaw = text => {
	std.out.puts(text);
	std.out.flush();
};
const emitErrRaw = text => {
	std.err.puts(text);
	std.err.flush();
};

const globalEval = eval;
let CURRENT_RUN = null;
let executionCount = 0;
let displayCount = 0;
let silent = false;

// QuickJS classic returns `[value, errno]` from `os.getcwd()`; quickjs-ng
// returns the string directly. Accept both so the runner works on either.
function currentCwd() {
	try {
		const value = os.getcwd();
		if (typeof value === "string") return value;
		if (Array.isArray(value) && typeof value[0] === "string") return value[0];
	} catch {
		// Fall through to the process default below.
	}
	return ".";
}

function changeCwd(target) {
	const next = String(target);
	const result = os.chdir(next);
	if (typeof result === "number" && result < 0) {
		const detail = typeof std.strerror === "function" ? std.strerror(-result) : String(result);
		throw new Error(`chdir ${next}: ${detail}`);
	}
	return currentCwd();
}

function ambientEnvironment() {
	if (typeof std.getenviron === "function") {
		try {
			return std.getenviron() || {};
		} catch {
			// An unavailable environment is not fatal for eval.
		}
	}
	return {};
}

let ambientEnv = ambientEnvironment();
let managedEnv = {};
let cwd = currentCwd();

function environmentValue(name) {
	if (Object.prototype.hasOwnProperty.call(managedEnv, name)) return managedEnv[name];
	if (Object.prototype.hasOwnProperty.call(ambientEnv, name)) return ambientEnv[name];
	if (typeof std.getenv === "function") {
		const value = std.getenv(name);
		if (value !== undefined && value !== null) return value;
	}
	return undefined;
}

function mergeEnvironment() {
	return Object.assign({}, ambientEnv, managedEnv);
}

function frame(value) {
	emitRaw(`${JSON.stringify(value)}\n`);
}

function chunk(text, channel = "stdout") {
	if (!CURRENT_RUN || typeof text !== "string" || text.length === 0) return;
	frame({ type: channel, id: CURRENT_RUN, data: text });
}

function status(op, extra = {}) {
	if (!CURRENT_RUN) return;
	frame({ type: "display", id: CURRENT_RUN, bundle: { "application/x-omp-status": { op, ...extra } } });
}

function toJsonSafe(value) {
	if (typeof value === "bigint") return `${value}n`;
	if (typeof value === "function") return `[Function ${value.name || "anonymous"}]`;
	if (typeof value === "undefined") return null;
	try {
		return JSON.parse(
			JSON.stringify(value, (_key, inner) => {
				if (typeof inner === "bigint") return `${inner}n`;
				if (typeof inner === "function") return `[Function ${inner.name || "anonymous"}]`;
				return inner;
			}),
		);
	} catch {
		return String(value);
	}
}

function normalizeBundle(value) {
	if (value && typeof value === "object" && !Array.isArray(value)) {
		if (value.data && typeof value.data === "object") return value.data;
		const keys = Object.keys(value);
		if (keys.some(key => key.includes("/") || key === "text" || key === "html" || key === "json")) {
			return value;
		}
	}
	return { "application/json": toJsonSafe(value) };
}

function display(value) {
	if (!CURRENT_RUN) return;
	displayCount += 1;
	frame({ type: "display", id: CURRENT_RUN, bundle: { data: normalizeBundle(value) } });
}

function safeInspect(value) {
	try {
		return typeof value === "string" ? value : JSON.stringify(value);
	} catch {
		return String(value);
	}
}

function makeConsole() {
	const write = channel => (...args) => {
		chunk(`${args.map(value => safeInspect(value)).join(" ")}\n`, channel);
	};
	const timers = new Map();
	const counts = new Map();
	return {
		log: write("stdout"),
		info: write("stdout"),
		debug: write("stdout"),
		warn: write("stderr"),
		error: write("stderr"),
		dir: value => write("stdout")(value),
		trace: (...args) => write("stdout")(`Trace: ${args.map(safeInspect).join(" ")}`),
		assert: (condition, ...args) => {
			if (!condition) write("stderr")("Assertion failed:", ...args);
		},
		group: (...args) => write("stdout")(...args),
		groupCollapsed: (...args) => write("stdout")(...args),
		groupEnd: () => {},
		table: value => write("stdout")(value),
		time: label => timers.set(String(label ?? "default"), Date.now()),
		timeLog: label => {
			const key = String(label ?? "default");
			const start = timers.get(key);
			if (start !== undefined) write("stdout")(`${key}: ${Date.now() - start}ms`);
		},
		timeEnd: label => {
			const key = String(label ?? "default");
			const start = timers.get(key);
			if (start !== undefined) {
				timers.delete(key);
				write("stdout")(`${key}: ${Date.now() - start}ms`);
			}
		},
		count: label => {
			const key = String(label ?? "default");
			const next = (counts.get(key) ?? 0) + 1;
			counts.set(key, next);
			write("stdout")(`${key}: ${next}`);
		},
		countReset: label => counts.delete(String(label ?? "default")),
	};
}

const consoleFacade = makeConsole();
const processFacade = {
	env: mergeEnvironment(),
	cwd: () => cwd,
	chdir: target => {
		cwd = changeCwd(target);
	},
	stdout: { write: text => chunk(String(text)) },
	stderr: { write: text => chunk(String(text), "stderr") },
	platform: typeof os.platform === "string" ? os.platform : "quickjs",
	arch: "unknown",
	version: "quickjs",
	versions: {},
	exitCode: 0,
	exit: code => {
		if (typeof std.exit === "function") std.exit(Number(code) || 0);
	},
};

function importModule(specifier) {
	const spec = String(specifier);
	const target =
		spec.startsWith(".") || spec.startsWith("/")
			? `${cwd}/${spec}`
			: spec;
	return import(target);
}

function rewriteStaticImports(source) {
	let index = 0;
	let found = false;
	const sourceWithoutImports = source
		.replace(
			/^[ \t]*import\s+(?:([\w$]+)\s*,?\s*)?(?:\*\s+as\s+([\w$]+)|\{([^}]*)\})?\s*from\s*(['"])([^'"]+)\4;?[ \t]*$/gm,
			(_match, defaultName, namespace, named, _quote, specifier) => {
				found = true;
				index += 1;
				const binding = `__omp_m${index}`;
				const parts = [`const ${binding} = await __omp_import__(${JSON.stringify(specifier)});`];
				if (defaultName) parts.push(`const ${defaultName} = ${binding}.default;`);
				if (namespace) parts.push(`const ${namespace} = ${binding};`);
				if (named && named.trim()) {
					parts.push(`const {${named.replace(/\s+as\s+/g, ": ")}} = ${binding};`);
				}
				return parts.join(" ");
			},
		)
		.replace(/^[ \t]*import\s*(['"])([^'"]+)\1;?[ \t]*$/gm, (_match, _quote, specifier) => {
			found = true;
			return `await __omp_import__(${JSON.stringify(specifier)});`;
		});
	return { source: sourceWithoutImports, found };
}

function demoteTopLevelDeclarations(source) {
	return source
		.replace(/^(const|let)\s+/gm, "var ")
		.replace(/^class\s+([A-Za-z_$][\w$]*)/gm, "var $1 = class $1");
}

function topLevelBindings(source) {
	const names = new Set();
	for (const match of source.matchAll(
		/^(?:var|let|const|class|async\s+function|function)\s+([A-Za-z_$][\w$]*)/gm,
	)) {
		names.add(match[1]);
	}
	for (const match of source.matchAll(/^import\s+(?:([\w$]+)\s*,?\s*)?(?:\*\s+as\s+([\w$]+)|\{([^}]*)\})?/gm)) {
		if (match[1]) names.add(match[1]);
		if (match[2]) names.add(match[2]);
		if (match[3]) {
			for (const part of match[3].split(",")) {
				const name = part.trim().split(/\s+as\s+/).pop();
				if (name && /^[A-Za-z_$][\w$]*$/.test(name)) names.add(name);
			}
		}
	}
	return [...names];
}

function splitFinalExpression(source) {
	const lines = source.replace(/\s+$/u, "").split("\n");
	for (let index = lines.length - 1; index >= 0; index -= 1) {
		const line = lines[index].trim();
		if (!line || line.startsWith("//") || line.startsWith("/*") || line.startsWith("*")) continue;
		if (
			/^(?:var|let|const|class|function|async|if|for|while|switch|try|catch|finally|return|throw|import|export|await)\b/.test(
				line,
			)
		) {
			return { body: source, expression: null };
		}
		if (line.startsWith("}") || line.endsWith("{")) return { body: source, expression: null };
		const expression = line.replace(/;\s*$/, "");
		return { body: lines.slice(0, index).join("\n"), expression };
	}
	return { body: source, expression: null };
}

const helpers = {
	display,
	log: message => status("log", { message: String(message) }),
	phase: title => status("phase", { title: String(title) }),
	status,
	env: (key, fallback) => {
		const value = environmentValue(String(key));
		return value === undefined ? fallback : value;
	},
	print: (...args) => consoleFacade.log(...args),
};

// Timers exist only in builds whose `os` module provides them; exporting an
// undefined global keeps feature detection honest (classic QuickJS has no
// intervals).
const timerApi = {};
for (const name of ["setTimeout", "clearTimeout", "setInterval", "clearInterval"]) {
	if (typeof os[name] === "function") timerApi[name] = os[name];
}

Object.assign(globalThis, {
	console: consoleFacade,
	process: processFacade,
	__omp_import__: importModule,
	...helpers,
	...timerApi,
});

async function execute(request) {
	CURRENT_RUN = request.id;
	silent = Boolean(request.silent);
	displayCount = 0;
	managedEnv = request.env ?? {};
	ambientEnv = ambientEnvironment();
	cwd = changeCwd(String(request.cwd || cwd));
	processFacade.env = mergeEnvironment();
	executionCount += 1;

	const source = String(request.code ?? "");
	const names = new Set(topLevelBindings(source));
	const rewritten = rewriteStaticImports(source);
	const demoted = demoteTopLevelDeclarations(rewritten.source);
	for (const name of topLevelBindings(demoted)) names.add(name);
	const { body, expression } = splitFinalExpression(demoted);
	const needsAsync = rewritten.found || /\bawait\b/.test(body) || expression !== null;

	let scriptSource;
	if (needsAsync) {
		const publish = [...names].map(name => `globalThis[${JSON.stringify(name)}] = ${name};`).join(" ");
		const valueLine = expression === null ? "" : `const __omp_last__ = (${expression});`;
		scriptSource = `(async () => {\n${body}\n;${valueLine}\n${publish}\nreturn ${expression === null ? "undefined" : "__omp_last__"};\n})()`;
	} else {
		scriptSource = expression === null ? body : `${body}\n;(${expression})`;
	}

	let value;
	try {
		value = globalEval(scriptSource);
		if (value && typeof value.then === "function") value = await value;
	} catch (error) {
		frame({
			type: "error",
			id: request.id,
			ename: error && error.name ? String(error.name) : "Error",
			evalue: error && error.message ? String(error.message) : String(error),
			traceback: error && error.stack ? String(error.stack).split("\n") : [],
		});
		frame({ type: "done", id: request.id, status: "error", executionCount });
		CURRENT_RUN = null;
		return;
	}

	if (!silent && displayCount === 0 && value !== undefined && value !== null) {
		try {
			display(value);
		} catch {
			// Auto-display is best-effort; execution succeeded regardless.
		}
	}
	frame({ type: "done", id: request.id, status: "ok", executionCount });
	CURRENT_RUN = null;
}

async function main() {
	while (true) {
		const line = std.in.getline();
		if (line === null || line === undefined) break;
		const trimmed = String(line).trim();
		if (!trimmed) continue;
		let request;
		try {
			request = JSON.parse(trimmed);
		} catch {
			continue;
		}
		if (request.type === "exit") break;
		try {
			await execute(request);
		} catch (error) {
			frame({
				type: "error",
				id: request.id,
				ename: "KernelError",
				evalue: error && error.message ? String(error.message) : String(error),
				traceback: [],
			});
			frame({ type: "done", id: request.id, status: "error", executionCount });
			CURRENT_RUN = null;
		}
	}
	if (typeof std.exit === "function") std.exit(0);
}

main().catch(error => {
	emitErrRaw(`QuickJS runner failed: ${error && error.message ? error.message : error}\n`);
	if (typeof std.exit === "function") std.exit(1);
});
