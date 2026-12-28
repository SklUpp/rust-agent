---
title: "Scout 5/5: qjs и HookPipeline против Security Gate"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "разведка qjs/hooks; PR 4.4 на стопе до Security Gate — решения в unified-плане"
domain: core
---

# Scout Dossier 5/5 — qjs + HookPipeline vs Security Gate

Scope: read-only, two passes (collect, then re-verify anchors). HEAD per parent snapshot `542b14e62ea` on `main` (not re-verified here — no git tool in this scout). Sources hierarchy: `docs/status/unified-continuation-plan.md` §I.6 Security Gate (`:154-161`) and PR 4.4 definition (`:610-617`) are the requirement; code below is measured against them.

**Headline:** The `qjs` binary is built, packaged into the APK, and symlinked on-device — but it is **unreachable from the `eval` tool** (three independent breaks). `HookPipeline` (L0–L3) is genuinely implemented and tested in `aragent-engine`, but **no pipeline is registered on Android** (empty/no-op in production), the subprocess `hooks.json` layer does not exist in engine/Android, and two of the four Security Gate rules are missing.

---

## Table 1 — qjs chain: CI build → artifact → JNI → eval dispatch

| # | Stage | Status | Anchor |
|---|-------|--------|--------|
| 1 | CI job `build-native-qjs` exists, pins QuickJS-ng `v0.18.0` tarball URL, NDK/CMake arm64-v8a, `-pie`, 16 KB max-page-size, `FLEXIBLE_PAGE_SIZES=ON` | ✅ Implemented | `.github/workflows/android-apk.yml:460-467` (job/env), `:511-527` (cmake `qjs_exe`) |
| 2 | Build renames PIE executable `qjs` → `libaragent_qjs.so`, strips, 16 KB-checks, `chmod 0755` | ✅ Implemented | `.github/workflows/android-apk.yml:528-531` |
| 3 | Artifact `android-native-qjs` uploaded with `if-no-files-found: error` | ✅ Implemented | `.github/workflows/android-apk.yml:532-537` |
| 4 | `agent-apk` job `needs: build-native-qjs`, downloads artifact, copies into `jniLibs/arm64-v8a/libaragent_qjs.so`, `chmod 0755` | ✅ Implemented | `.github/workflows/android-apk.yml:1246`, `:1345-1349`, `:1373`, `:1388` |
| 5 | APK contents verified: `lib/arm64-v8a/libaragent_qjs.so` required entry, fail if missing | ✅ Implemented | `.github/workflows/android-apk.yml:1406` (verify loop `:1398-1419`) |
| 6 | On-device provisioning symlinks `filesDir/bin/qjs` → `nativeLibraryDir/libaragent_qjs.so`, prepends `filesDir/bin` to `PATH` | ✅ Implemented (both app variants) | `android/agent-app/src/main/kotlin/dev/aragent/agent/PythonProvisioning.kt:182-185`, called at `AgentService.kt:61`; duplicate in frozen app `android/core/native/src/main/kotlin/dev/aragent/core/nativebridge/AragentJni.kt:185` |
| 7 | JNI registration / loading of qjs | ❌ **BREAK — by design, not a bug per se:** `libaragent_qjs.so` is a PIE *executable*, never `System.loadLibrary`-ed. Only `aragent_android` is loaded (`AgentNative.kt:5,13`); JNI exports are `nativeInitRuntime/nativeRequest/nativeDrainEvents/nativeSetForeground/nativeShutdown` only | `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentNative.kt:5-13`; `crates/aragent-android/src/jni.rs:112,165,183,197,210` |
| 8 | Rust-side qjs resolution (analog of `resolve_bundled_python3`) | ❌ **BREAK:** only Python is resolved — `libaragent_py.so` from `$PYTHONHOME/bin` or host `PATH` dirs; no qjs candidate anywhere in `crates/aragent-android/src` | `crates/aragent-android/src/shell.rs:145-158,186-193`; `crates/aragent-android/src/workspace_manager.rs:72-74` (bundle wires `AndroidEvalKernel::new(resolve_bundled_python3(), …)` only) |
| 9 | Android eval kernel language support | ❌ **BREAK:** `EvalLanguage` has exactly one variant `Py` (`serde rename "py"`); `languages.rs` ignores its `_language` param and always returns Python runner/prelude/`"-u"` argv | `crates/aragent-android/src/eval_kernel/types.rs:12-18`; `crates/aragent-android/src/eval_kernel/languages.rs:1-7,27-28,59-61` |
| 10 | QuickJS runner script in Android crate | ❌ **BREAK:** no `runner_qjs.js` in `crates/aragent-android/src/eval_kernel/runners/` (only `runner.py`, `prelude_core.py`, `test_transform_cell.py`); the donor runner exists only in legacy `pi-agent` | `crates/pi-agent/src/eval/runners/runner_qjs.js` (glob); `crates/aragent-android/src/eval_kernel/mod.rs:3-13` ("pi-agent bridge/host/probe/runtime/tool layers are not copied") |
| 11 | Engine port trait (`EvalKernelPort`) | ❌ **BREAK:** trait has only `eval_python(&EvalKernelRequest)`; request struct has **no language field** | `crates/aragent-engine/src/ports.rs:1384-1393,1413-1414` |
| 12 | Engine `eval` tool dispatch | ❌ **BREAK:** schema `language.enum == ["py"]`, description "Only language py is available in this host"; parser rejects `language != "py"` with "js/rb/jl are not wired in this host"; dispatch calls only `port.eval_python(...)` | `crates/aragent-engine/src/tools/eval.rs:34,42,101-103,69-98,132-153` |
| 13 | Android policy gate for eval | ❌ **BREAK (defense-in-depth, would deny even if 8–12 fixed):** `evaluate_eval` returns `Deny` for any `language != Some("py")` | `crates/aragent-android/src/policy.rs:42-53` |
| 14 | Legacy donor full chain (contrast) | ✅ Exists in `pi-agent` only: `JS_QJS_RUNNER = include_str!("runners/runner_qjs.js")`, `JsEngine::QuickJs` classification by `libaragent_qjs` name, argv `[program, "--std", "-m", script]`, JS candidate probing `bun/node/deno/qjs/libaragent_qjs.so` | `crates/pi-agent/src/eval/languages.rs:27-28,37-53,129-133`; `crates/pi-agent/src/eval/env.rs:322-331` |

**Chain verdict:** CI → artifact → APK → on-device symlink is complete and verified end-to-end. The chain breaks at the Rust layer: nothing resolves `qjs`, no JS language variant, no runner script, no port method, and the tool schema + policy both hard-reject non-`py`. The symlinked `filesDir/bin/qjs` is currently dead weight (only reachable if a `bash` cell invoked `qjs` by name via the shared shell).

---

## Table 2 — HookPipeline stages

Requirement (module doc): `crates/aragent-engine/src/hooks.rs:1-24`. Registry struct at `hooks.rs:188`, `impl HookPipeline` at `hooks.rs:254`, registration methods `add_observer/add_mutator/add_gate/add_stream_rule` at `hooks.rs:259-277`.

| Stage | Implemented? | Anchor (definition) | Anchor (call site) | Tests |
|-------|--------------|---------------------|--------------------|-------|
| L0 Observer (`on_turn_start/end`, `on_tool_result`) | ✅ Trait + ordered dispatch | `hooks.rs:43-50` (trait, no-op defaults) | Dispatched via pipeline methods `hooks.rs:298-320` | `observers_run_in_registration_order` `hooks.rs:653` |
| L1 Mutator `before_model_call` | ✅ | `hooks.rs:52-58` | `engine.rs:1746` | `ModelMutator` fixture `hooks.rs:590-600` |
| L1 Mutator `before_tool_call` (sequential) | ✅ All mutators in order, each sees prior revisions; runs **before** validation/policy | `hooks.rs:336-338` (`run_before_mutators`), composition `:365-368` | `engine.rs:1911-1919` (`has_tool_hooks()` gate, hot-path skip `hooks.rs:282-287`) | `mutators_run_before_gates_and_first_block_wins` `hooks.rs:694` |
| L1 Mutator `before_tool_call` (parallel `Shared`) | ✅ Split mutator/gate passes | `hooks.rs:333-340` | `turn_loop.rs:995-1004` | `run_before_mutators_then_run_gates_preserves_ordering` `hooks.rs:761` |
| L1 Mutator `after_tool_call` | ✅ Rewrites settled execution pre-journal | `hooks.rs:55-57` | `engine.rs:1852` | `AppendContentMutator` fixture |
| L2 Gate (`GateHook`, first `Block` wins, later gates not consulted) | ✅ Generic mechanism only — `HookDecision` has exactly `Continue`/`Block{reason}` | `hooks.rs:39-48,70-74,341-363` | Sequential: `engine.rs:1919-1945` (Block → `ErrorCode::Denied` after `ToolStarted`); parallel: `turn_loop.rs:1047-1059` | `hooks.rs:694,737`; integration `hook_pipeline_mutates_blocks_and_observes_tool_calls` `engine.rs:10395` |
| L3 Stream rules (TTSR skeleton, once-per-session / `repeat_gap`, ≤64 sessions retained, in-memory only) | ✅ Implemented, explicitly **not journaled** in this module | `hooks.rs:123-140,188-200,385-430`; `reset_buffer` is documented no-op, `reset_session` clears L3 state | `turn_loop.rs:180,264` (`check_stream_rules`) | Stream-rule tests in `hooks.rs:615-650` region |
| Empty pipeline = no-op (`Continue` everywhere) | ✅ By construction | `hooks.rs:20-22` | — | `pipeline_is_send_and_sync` `hooks.rs:647` |
| Production registration on Android | ❌ **None.** `AppHost` defaults to `HookPipeline::default()`; `set_hooks` exists but is never called from `crates/aragent-android` (grep: no matches) | `engine.rs:603,2662` (defaults), `:2670-2675` (`set_hooks`) | Android bridge wires only `BashAwarePolicy` + `ApprovalQueue`, then `set_git`/`set_workspace_resolver` — no `set_hooks` | — |

So in the shipped Android app the pipeline is an empty, no-op seam: L0–L3 machinery is real and unit/integration-tested in the engine, but zero observers/mutators/gates/rules are ever registered.

---

## Table 3 — Security Gate rules: enforced where / missing

Spec: `docs/status/unified-continuation-plan.md:154-161` (§I.6). Related enforcement machinery that *does* exist (Policy/Approval, not hooks) is listed so PR 4.4 doesn't rebuild it.

| Gate rule (spec) | Enforced? | Where / gap |
|------------------|-----------|-------------|
| Hook format Claude-Code-compatible `hooks.json` (subprocess JSON, stdin/stdout) | ❌ Missing in engine/Android. Only legacy donor `crates/pi-agent/src/hooks.rs:1-13,160-180` (`HookConfig::from_json`, exit 0/2/other semantics, `fail_closed` `:111,439-496`, argv vs `sh -c` `:85-95`) — not depended on by `aragent-android` (`eval_kernel/mod.rs:3-13`) | PR 4.4 must port/adapt this layer onto `HookPipeline` |
| Silent `exit 0` = "no objection", continue normal Policy/Approval | ⚠️ Structurally true for in-process hooks (default gate returns `Continue`, `hooks.rs:70-74`; engine evaluates Policy *after* hooks, `engine.rs:1964`, `turn_loop.rs:1063`), but **no subprocess exit-0 parsing exists** in engine/Android | Missing with the row above |
| Project/agent-authored hooks **cannot** return `allow` to bypass Approval/hard-deny | ✅ Enforced for in-process `GateHook` by type: decision enum has no `Allow` variant (`hooks.rs:39-48`), and Policy `Deny`/`Ask` is evaluated unconditionally after gates (`engine.rs:1966-1998`, `turn_loop.rs:1069-1095`). ⚠️ Vacuous for `hooks.json` until a loader exists — the future adapter must map hook replies to `Block`/`Continue` only, never to Policy `Allow` | — |
| Any write/edit under `.aragent/hooks/` always requires explicit Approval **with diff**, even under YOLO | ❌ **Missing.** No path-sensitive rule found in engine/Android policy (grep for `.aragent/hooks`/`hooks.json` in `aragent-engine/src` + `aragent-android/src`: no matches). Default `PolicyConfig` is YOLO-Allow for all known tools (`crates/aragent-engine/src/policy.rs:36-44`), `ToolPolicy::evaluate` is tool-name-only (`policy.rs:128-135`), and `BashAwarePolicy` passes non-`bash`/non-`eval` tools straight to the matrix (`crates/aragent-android/src/policy.rs:69-76`) — so a `write` to `.aragent/hooks/*` is Allowed under default config today | **Blocker for PR 4.4** |
| argv policy — bash destructive commands (hard deny beats YOLO/matrix) | ✅ `pi-shell` precedence `Forbidden > Prompt > Allow` across every command incl. substitutions/wrappers (`crates/pi-shell/src/policy.rs:12-24,40-46`); Android maps `Forbidden → Deny` unconditionally (`crates/aragent-android/src/policy.rs:58-63`); wired in `bridge.rs:796-798` | Test `destructive_bash_is_denied_even_when_matrix_allows` `policy.rs:1041` |
| argv policy — bash *Prompt* tier must ask even if matrix auto-approves | ❌ **Downgraded on Android:** `BashAwarePolicy` maps `Prompt \| Allow → inner` (matrix), i.e. pi-shell's "`Prompt`: must ask, even if the matrix would auto-approve" (`pi-shell/policy.rs:42-44`) becomes YOLO-Allow under the default matrix. Comment at `policy.rs:64-66` acknowledges deferring to matrix | Flag for PR 4.4; arguably a pre-existing gap independent of hooks |
| argv policy — eval (Python) token vetting | ✅ `BashAwarePolicy::evaluate_eval_code` (`policy.rs:23-40`): empty→Deny; `scan_eval_tokens` (`policy.rs:944-1028`) Deny = root-ish `rmtree`/`os.remove`/`unlink` + shell `rm -rf` of root-ish literal; Prompt→Ask = `os.system/popen/exec*/spawn*`/`subprocess.*`/`pty.spawn`/dynamic `eval/exec/compile/__import__`/dynamic deletion. Fail-closed on missing `code` (`policy.rs:42-53`). Documented limits: f-string fields, adjacent-literal concat, `getattr` indirection not reconstructed (`policy.rs:115-125`) — dynamic-prompt tier is the stated backstop | Tests from `policy.rs:1030-1143` (`eval_policy` helper `:1143`) |
| Approval gate (Ask → interactive prompt → execute/deny/cancel) | ✅ `PolicyAction::Ask` → `execute_after_approval` via `ApprovalPort` (`engine.rs:1985-1999,2023-2063`); parallel path `turn_loop.rs:1088-1095`; Android `ApprovalQueue` wired `bridge.rs:799-801` | `engine.rs` approval tests |
| Deny lists — eval cell environment secrets | ✅ `SECRET_PATTERN` regex + `SHARED_DENY` provider keys + allowlists (`crates/aragent-android/src/eval_kernel/env.rs:17-37`), `kernel_env` pins workspace `HOME`/`TMPDIR` (`env.rs:44-60` region, `port.rs:279`) | `env.rs` tests (`python_receives_home_paths_and_loader_overrides`) |
| Sandbox for eval subprocess | ⚠️ **No sandbox.** Kernel spawn is `Command::new(program).env_clear().envs(filtered)` with workspace cwd (`kernel.rs:177-185`) — env filtering only, no seccomp/namespaces/fastproot. Sole isolation-adjacent guard: when `guest_mount` is active the shell fallback is forbidden and a kernel is required (`tools/eval.rs:131,160-166`) | Explicit non-sandbox comment at `crates/aragent-android/src/shell.rs:264` |
| Unknown-tool fail-closed | ✅ `PolicyConfig::action_for` Denies unknown tools even under Allow default (`policy.rs:52-62`), tested `default_allows_known_tools_and_denies_unknown` | — |

---

## Verdict: NOT ready for PR 4.4 implementation; ready for PR 4.4 *planning* with the blockers below scoped in

PR 4.4 as specced (`unified-continuation-plan.md:610-617`: bidirectional NDJSON TTB in `runner.py` via `ActorToolInvoker`, plus executing user `hooks.json` on `libaragent_py.so` **and** `libaragent_qjs.so`/`runner_qjs.js` with strict Security Gate) cannot start as a small wiring task — the qjs half is a port, and the hooks half is a new layer. Planning (estimates, sequencing, security design) can proceed now; implementation should not be green-lit until blockers B1–B4 are designed.

### Blockers

- **B1 — qjs dispatch chain absent (3 independent breaks).** Engine tool schema/parser hard-reject `js` (`tools/eval.rs:42,101-103`); `EvalKernelPort`/`EvalKernelRequest` have no language concept (`ports.rs:1384-1414`); Android kernel is Py-only with no `runner_qjs.js` (`types.rs:12-18`, `languages.rs:1-7`). Fix requires: language field on `EvalKernelRequest` (breaking trait change), `Js` variant + `runner_qjs.js` staging + `--std -m` argv ported from `pi-agent/src/eval/languages.rs:129-133`, qjs resolution in `shell.rs`/`workspace_manager.rs` analogous to `resolve_bundled_python3`, session-registry keying by language, and a JS argv/code policy (today `policy.rs:44-48` Denies all non-`py` eval — correct fail-closed default, but PR 4.4 must replace it with real JS vetting, not just flip it).
- **B2 — `hooks.json` subprocess layer does not exist in engine/Android.** Only the legacy `pi-agent/src/hooks.rs` donor has it. PR 4.4 must adapt it to sit behind `HookPipeline`'s L2 (`GateHook`): hook exit 0 → `Continue` (never Policy-Allow), exit 2 → `Block{reason}`, failure → `fail_closed` rule decides. The type-level guarantee (`HookDecision` has no Allow variant, `hooks.rs:39-48`) makes this enforceable if the adapter is disciplined.
- **B3 — `.aragent/hooks/` write-protection missing.** No path-based Ask+diff rule exists; default Policy is YOLO-Allow by tool name only (`aragent-engine/src/policy.rs:36-44,128-135`; `aragent-android/src/policy.rs:69-76`). Must be added (policy wrapper or `prepare` stage) *before* any hooks.json execution ships, per spec `:158-161`.
- **B4 — No `GateHook` registered in production Android.** `set_hooks` is never called from `crates/aragent-android` (grep: no matches); pipeline defaults empty at `engine.rs:603,2662`. PR 4.4 planning must decide where the Policy/Approval-backed gate lives (engine-side adapter vs Android-side `GateHook` impl wrapping `BashAwarePolicy`) — currently Policy enforcement is entirely outside the hook pipeline, which is fine today but means "hooks with Security Gate" needs an explicit composition decision.

### Non-blocking flags for the plan

- Bash Prompt-tier downgrade in `BashAwarePolicy` (`policy.rs:58-66` vs `pi-shell/policy.rs:42-44`) — decide whether PR 4.4 fixes or explicitly inherits this.
- qjs binary currently ships in every APK and is symlinked on-device with no consumer — harmless but worth noting in the plan (either wire it per B1 or accept the dead weight explicitly).
- Eval subprocess has env-filtering only, no sandbox (`kernel.rs:177-185`, `shell.rs:264`) — PR 4.4's TTB (`tool_call`/`tool_result` loop) widens the eval→host trust boundary; the plan should state the intended isolation story rather than inherit the shell-fallback guard (`tools/eval.rs:160-166`) silently.
- Good news for estimating: HookPipeline L0–L3 core, Policy/Approval enforcement points (sequential `engine.rs:1911-1999`, parallel `turn_loop.rs:995-1095`), Python eval token vetting, and the qjs CI/APK packaging are all done and tested — PR 4.4 is port + glue + gate, not greenfield.