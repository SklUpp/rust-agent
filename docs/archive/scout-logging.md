---
title: "Logging dossier — rust-agent (scout, 2026-12-28)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "root scout dossier moved into the docs corpus; logging diagnostics shipped in PR-L and are tracked in the unified plan"
domain: runtime
---

# Logging dossier — rust-agent (read-only scout)

Path shorthand: `AA/`=android/agent-app/src/main/kotlin/dev/aragent/agent/, `RB/`=android/core/router-bridge/src/main/kotlin/dev/aragent/core/nativebridge/, `NT/`=android/core/native/src/main/kotlin/dev/aragent/core/nativebridge/, `DT/`=android/core/data/src/main/kotlin/dev/aragent/core/data/, `RU/`=android/core/router-ui/src/main/kotlin/dev/aragent/core/routerui/, `EA/`=crates/aragent-android/src/, `EE/`=crates/aragent-engine/src/.

## 1. NativeLog + Kotlin logging

**NativeLog definition** — `RB/NativeLog.kt:19` (`object NativeLog`), tag `AragentSvc` `RB/NativeLog.kt:20`. API: `init(File)` `:34`, `d(String)` `:44`, `i(String)` `:46`, `w(String,Throwable?)` `:48`, `e(String,Throwable?)` `:50` (no `v`/`wtf`). Format: UTC `yyyy-MM-dd HH:mm:ss.SSS` timestamp + `[LEVEL] [AragentSvc] message` (newlines→space), stack appended via `Log.getStackTraceString` `RB/NativeLog.kt:52-55`; logcat via `Log.println(priority,TAG,body)` `:62`, `RuntimeException` swallowed for JVM tests `:61-64`. Rotation: `MAX_LOG_BYTES=1MiB` `:22`, single `.1` segment `:23`, `rotateIfNeeded` deletes old `.1` + renames `:77-79`. Thread-safety: `lock=Any()` `:25`, `synchronized(lock)` around persist in `emit` and in `init` `:35-41`; `@Volatile logFile`. Callers of `init`: `NT/AgentForegroundService.kt:147` → `File(filesDir,"logs/native.log")`; `RB/RouterService.kt:30` → `File(filesDir,"logs/router-svc.log")`.

**AragentLog** (second custom logger) — `DT/log/AragentLog.kt:21` object; tags `TAG_APP/REPO/UI/WEB` `:22-25`; API `init(File)` `:49`, `recentLines` `:60`, `clearLog` `:65`, `d/i/w/e(tag,…)` `:75/:77/:79/:81`, `redact` `:83`, `installUncaughtExceptionHandler` `:91`. Sinks: in-memory ring `RING_CAPACITY=1000` `:31,:43`, rotating `<logsDir>/app.log` 1MiB/`.1` `:28,:30,:126-127`, logcat `Log.println` `:110`. Thread-safety: `lock` `:42`, synchronized emit/ring/persist `:102-107`. Redaction regexes (bearer, `sk-`, apiKey/managementSecret JSON) `:33-36`. **No production caller of `AragentLog.init(` or `installUncaughtExceptionHandler()` found** in agent-app/core main sources (grep: only test callers `DT/log/AragentLogTest.kt:32,40,69,81,98`); `AA/AragentApplication.kt:15-17` only lazily constructs the runtime.

**Per-file usage counts** (main sources; `Log.`=android.util.Log, NL=NativeLog, AL=AragentLog):

| File | Logger | Count | Anchor lines |
|---|---|---|---|
| AA/AgentChatViewModel.kt | Log | 9 | 1483,1745,1797,1811,1926,1935,2495,2594,2596 |
| AA/AgentService.kt | Log | 10 | 60,62,64,69,80,87,93,100,164,198 |
| AA/AgentPreferences.kt | Log | 2 | 56,72 |
| AA/AskCoordinator.kt | Log | 1 | 319 (guard comment 314) |
| AA/ProtocolEventDecoder.kt | Log | 2 | 269,274 |
| AA/RouterCredentials.kt | Log | 3 | 56,105,115 |
| core/chat-ui ModelPickerSheet.kt | Log | 3 | 225,253,269 |
| AA/AndroidAgentRuntime.kt | NL | 4 | 165,172,288,295 |
| AA/GitProvisioning.kt | NL | 9 | 138,144,149,168,192,202,205,222,241 |
| AA/PythonProvisioning.kt | NL | 8 | 67,101,105,122,134,137,154,195 |
| NT/AgentForegroundService.kt | NL | 11 (+init:147) | 47,103,123,126,148,155,169,174,183,204,210 |
| NT/AragentJni.kt | NL | 9 | 49,96,104,106,123,135,138,155,195 |
| RB/RouterClient.kt | NL | 10 | 65,71,79,88,102,112,144,149,171,181 |
| RB/RouterJni.kt | NL | 5 | 19,22,28,30,38 |
| RB/RouterService.kt | NL | 12 (+init:30) | 31,37,41,45,56,62,67,75,79,87,96,104 |
| DT/rpc/AgentRepository.kt | AL | 26 | 74,76,85,107,118,120,124,128,132,140,142,146,154,162,165,168,173,175,178,181,189,192,199,202,204,223 |
| DT/workspace/WorkspaceSafRepository.kt | AL | 6 | 88,106,120,137,140,150 |
| DT/router/RouterKeyStore.kt | AL | 4 | 43,54,56,59 |

`println(`: only `Log.println` at `RB/NativeLog.kt:62` and `DT/log/AragentLog.kt:110`; no Kotlin `println/print` in main, no Timber anywhere in android/agent-app|core (grep zero; test-only Python-string literals e.g. chat-ui `ToolPresentationTest.kt:563` excluded). `android.util.Log` imports where counted above (e.g. `AA/AgentChatViewModel.kt:3`).

## 2. Rust logging

**Dependencies:** root `Cargo.toml:240-386` `[workspace.dependencies]` contains **no** `tracing`, `tracing-subscriber`, `log`, or `env_logger` entry (only unrelated `zune-jpeg … features=["log"]` `Cargo.toml:386`). `crates/aragent-engine/Cargo.toml:10-20`: no logging dep. `crates/aragent-android/Cargo.toml:14-37`: no logging dep (android-only `jni.workspace` `:35`). `Cargo.lock` resolved (transitive, unused directly): `env_logger 0.11.12` `Cargo.lock:1825-1826`, `log 0.4.34` `:4444-4445`, `tracing 0.1.44` `:7673-7674`, `tracing-core` `:7695`; **no `tracing-subscriber` package in Cargo.lock** (grep zero). `deny.toml`: sections are `[graph]` `:6`, `[advisories]` `:11`, `[licenses]` `:28`, `[sources]` `:76` — no logging-crate bans/allows (grep `tracing|env_logger` zero in deny.toml; only `Cargo.toml:386` hit above).

**Macro usage in `EE/**` + `EA/**`:** `tracing::`/`info!`/`warn!`/`error!`/`debug!`/`trace!`/`log::` (log crate): **zero** (grep proved; only hits are internal module `crate::log::log_error` `EA/jni.rs:15`, `EA/store/blob.rs:273`). `eprintln!`: `EE/engine.rs:925` (`[rewind] checkpoint restore failed`), `EE/engine.rs:961` (`[queued] user message journal failed`), `EA/log.rs:49` (host-only `log_error` fallback). `println!`: only test string literals `EE/tools/apply_patch.rs:453,482,503`. Custom sink `EA/log.rs:21-50`: `sanitize_log_message` (control chars→space `:11-16`); Android: `__android_log_write` prio 6 tag `aragent` `:24-44`; host: `eprintln!` `:49`. Missing-blob diagnostic via sink `EA/store/blob.rs:271-273`.

**Panic handling** — `EA/jni.rs`: import `catch_unwind` `:4`; `install_panic_hook` `:28-36` (Once guard `:26`, chains previous hook `:30`, mirrors to `log_error` `:32`), invoked at init; `respond()` wraps calls in `catch_unwind(...).unwrap_or(panic_response)` `:69` (fallback = error JSON `{"ok":false,…}` `:38-40` / empty batch `:21`), JNI failures surface via `ThrowRuntimeExAndDefault` `:72` (**not** converted to a Java exception with message — panic becomes the fallback string; only `resolve` may throw RuntimeException on JNI error); `respond_void` catches unwind `:78`, logs swallowed payload `:84-90`, returns `Ok(())` `:92` (no exception propagated).

## 3. CPA/router logs

Kotlin config: `RU/RouterConfigs.kt:52-53` — `"logging-to-file": true`, `"logs-max-total-size-mb": 5` (envelope `stateDir` absolute `File` `:61`). Go enforcement: `router-android/router.go:781` `cfg.LoggingToFile = true`; `:810-812` clamps `LogsMaxTotalSizeMB` to 5 if `<=0 || >5`. Dir anchoring: `WRITABLE_PATH` set to stateDir before `ConfigureLogging` `router.go:816-820` (comment: `ResolveLogDirectory` anchors `main.log` + management endpoints at `<stateDir>/logs`); stateDir=`File(filesDir,"router")` `AA/AndroidAgentRuntime.kt:148` and `:356`; `<stateDir>/logs` created `router.go:832` (`prepareStateDir` `:828-838`). CPA patch: logrus→`<logDir>/main.log`, lumberjack rotation, cleaner bounded by `LogsMaxTotalSizeMB` `router-android/patches/cpa/0005-sdk-logging.patch:11-16`. Logcat mirror: `ensureRouterLogcatHook()` after configure `router.go:821`; hook in `router-android/log.go:18-23`, Android writer `__android_log_write` `router-android/log_android.go:25-33`.

Plugin shim: stderr pipe capped 64KiB/4KiB lines `router-android/patches/cpa/0001-android-pluginhost.patch:45-46`; drained and forwarded via `logrus Warnf("plugin shim stderr: …")` `:183` → same main.log+logcat pipeline; shim binary stderr `fprintf(stderr,…)` `:1384-1436`. Shim extraction kept out of `/data/local/tmp` via `TMPDIR=<stateDir>/tmp` `router.go:854-857` (dir created `:833`). cpa-opencode-go plugin: binary extracted to `<pluginsDir>/android/arm64/<file>` `router-android/opencode_plugin.go:71-73,:92-95`; pluginsDir default `<stateDir>/plugins` `router.go:782-784`; **no dedicated plugin log file/env found** in router-android (grep) — its output reaches logs only via the shim stderr forwarding above.

## 4. Manifest / FileProvider

`android/agent-app/src/main/AndroidManifest.xml:1-33` (whole file): **no `<provider>` / FileProvider entry** — only MainActivity (`:16-25`) and `AgentService` (`:27-32`, `:server` process). `res/xml/` contains only `network_security_config.xml` (glob, referenced `AndroidManifest.xml:12`); **no file_paths.xml exists**, hence no `<files-path>/<cache-path>/<external-path>` entries anywhere under `android/agent-app/src/main` (grep `FileProvider|grantUriPermissions` zero).

## 5. Silently swallowed errors (no Log/NativeLog in the catch)

**AA/AndroidAgentRuntime.kt** — `runCatching{unbindService}` discarded `:196,:206` (disconnect/binding-died), `:441` (handleConnectionLost), `:463`; teardown `catch(Throwable)` returns `Result.failure` unlogged `:249-266` with inner discards `:252,:253,:256-259,:260,:262`; `catch(_:Throwable){}` empty `:312-313` (setForeground), `:452-453` (stopClientQuietly, comment `:444-445`); cleanupLocked discards `:462,:467,:472`; `request` `RemoteException`→`handleConnectionLost`+error JSON unlogged `:274-276`, `Throwable`→error JSON `:277-279`; `drainEvents` non-TooLarge `RemoteException`→lost+empty `:286-292`, `Throwable` non-TooLarge→empty `:293-297`; `routerStatus/startRouter/stopRouter` `catch(Throwable)`→`routerUnavailable()` `:342-345,:372-375,:386-389`; `isRouterFailurePayload` parse `getOrNull`→true `:431-433`; null-proxy `?:` early returns error/empty `:271,:283,:306`. Logged group: `NativeLog.w` at `:165,:172,:288,:295` only.

**AA/AgentService.kt** — silent: `runCatching{deviceTotalMemMb}.getOrDefault(0L)` `:66`; `isInitSuccess` parse failure→false `:204-206`. All other catches log `Log.e` (`:60,62,64,69,80,87,93,100,164,198`).

**AA/AgentChatViewModel.kt** — silent: `runCatching{openSessionInternal}` `:1008`, `runCatching{rewindController.drain}` `:1009` (finally block); `catch(Exception)`→error-JSON payload only (no Log) `:1245-1254` (send), `:1397-1405` (queue.drop); response parse `getOrElse{invalidRuntimeResponse()}` `:2774-2775`. Logged group: catches log at `:1483,:1745,:1926`; malformed-payload drop logs `:1795-1797` (+overflow `:1811`); `CancellationException` catches rethrow (`:1243,1395,1480,1742,1923`).

**AA/ProtocolEventDecoder.kt** — silent: `decodeAgentEvent` decode failure→null `:182`; `resultOrNull` decode failure→null `:264-266`. Logged: `responseError` `Log.e` `:269,:274`. (`?:` at `:156,:211,:235` are null-value handling, not exception swallowing.)

**RB/RouterClient.kt** — silent: `runCatching{unbindService}` `:113`; `awaitBind` timeout→false `:194-195`; closed/not-connected early `return null` paths `:138,:145,:151,:162` (two do log `:144,:149`). Logged group: `NativeLog` at `:65,71,79,88,102,112,171,181`; `RemoteException` catch logs `:170-173`; `CancellationException` rethrown `:177-179`.

## Pass 2
All anchors above re-verified by re-reading ranges or single-file greps (NativeLog/AragentLog constants `:20-127` grep-confirmed; catch bodies read at AA/AndroidAgentRuntime.kt:145-475, AA/AgentService.kt:55-210, AA/AgentChatViewModel.kt:1000-1015/1235-1412/1475-1495/1738-1945/2774, AA/ProtocolEventDecoder.kt:170-280, RB/RouterClient.kt:99-203; EA/jni.rs:1-113; router.go:760-883; Cargo.lock:1825/4444/7673). Could NOT verify: (1) a dedicated cpa-opencode-go plugin log *file* — none found in router-android sources/patches (only shim-stderr forwarding, patch 0001:183); marked as absence-of-evidence above. (2) `tracing-subscriber` absence asserted from a single grep over Cargo.lock (zero hits) — verified, but transitive deps of vendored path crates were out of scope.
