---
title: "Android APK Agent Design Spec"
kind: architecture
status: active
date: 2026-12-08
updated: 2026-12-09
domain: android
---

# Android APK Agent Design Spec

**Date:** 2026-12-08  
**Status:** Active implementation on `feat/android-apk` (see [`docs/agent-work-handoff.md`](../status/handoff.md) for current CI/code snapshot; `Phase 1–10B` landed).
**Target:** Android (`arm64-v8a`, `minSdk 26`, active `targetSdk = 28` + `jniLibs.useLegacyPackaging = true` with `targetSdk 34+` W^X pure-Rust profile deferred per Q3), built in GitHub Actions CI (`compileSdk 37`)
## 0. Document Relationships & Normative Mapping

This specification defines a **temporary product-focus pivot** onto a standalone Android APK agent while keeping the core `aragent` Rust runtime (`R0–R8`, `R11`) intact:

- **Normative docs & scope alignment:**
  - **D02 & [`specs/product/SCOPE_LATEST.yaml`](../../specs/product/SCOPE_LATEST.yaml) (`ANDROID-APK` temporary priority):** Ratified temporary pivot prioritizing Android GUI/APK delivery ahead of universal multi-platform polish, while keeping core crates free of Android/JNI coupling so Linux/Termux CLI/TUI/headless stay valid.
  - **D05 & D30 (OpenAI-compatible API, external gateway):** `crates/aragent` core still speaks only OpenAI-compatible HTTP and never launches a gateway itself; the **Android host app** starts `:router` (`CLIProxyAPI` behind `router-android/` C-ABI) as a separate OS process bound with `BIND_IMPORTANT` to `AgentForegroundService`.
  - **D03, D37, D56, D62 (Single contract & single active client):** Compose UI talks to the runtime exclusively via `RpcMode`/`RpcSession` JSON frames with one controlling client per session.
  - **D04 & D50 (Standard Yolo default & background denial of interactive gates):** Android keeps the standard `ApprovalMode::default()` (`Yolo`), while any active or incoming interactive `ask`/approval gate (from explicit `always-ask` mode, `Prompt` bash policy, or `ask` tool calls) immediately fails closed with `DeniedUnattended` when `MainActivity` moves to the background (no notification buttons and no auto-approve timer).
  - **D20, D27, D69 (Trust, secret boundary & redaction):** SAF-imported folders start untrusted (D20); `:router` shares the app UID so process separation is fault isolation, not a D27 OS sandbox; WebView must never display or log management secrets (D69).
  - **D32 & D97 (SQLite `SessionStore` v7):** Uses existing `SessionStore` v7 (`sessions.db`) unchanged; per-session SQLite DB refactor waits until post-APK.
  - **D71 & D83 (Packaging & licenses):** Adds `.so` + APK artifacts alongside existing Termux/Linux binaries and extends `cargo-deny`/`cargo-about` CI to audit MIT-licensed `CLIProxyAPI`, Go modules, and bundled `management.html`.
  - **Journal [`docs/agent-omp-discussion-2026-11-29.md`](../decisions/omp-discussion-2026-11-29.md):** Aligns with no automatic endpoint retry (`:77`, single retry only after confirmed overflow compaction), no auto-run on startup (`:101`), explicit `PI_CONFIG_DIR` (no automatic personal `~/.omp` import), and scopes `russh` v1 to read/exec with SFTP/mount as follow-up (`:136`).
- **Plan & state links:** [`docs/agent-preliminary-implementation-plan.md`](../status/implementation-plan.md), [`docs/agent-work-handoff.md`](../status/handoff.md), [`specs/release-plan.yaml`](../../specs/release-plan.yaml), [`specs/state.yaml`](../../specs/state.yaml).
- **Research foundations (historical evidence, not rewritten):** [`04-android-sdk-kernel`](../archive/research-2026-11-27-04-android-sdk-kernel.md), [`06-9router-fork-sync`](../archive/research-2026-11-27-06-9router-fork-sync.md), [`9router-integration`](../archive/9router-integration-research-2026-11-05.md), [`13-unified-domain3-providers-sec`](../archive/research-2026-11-27-13-unified-domain3-providers-sec.md), [`15-unified-domain5-frontends-ops`](../archive/research-2026-11-27-15-unified-domain5-frontends-ops.md), [`16-unified-domain6-platform-pkg`](../archive/research-2026-11-27-16-unified-domain6-platform-pkg.md), [`22-multi-os-containment`](../archive/research-2026-11-27-22-multi-os-containment.md), [`23-agent-containment-architecture`](../archive/research-2026-11-27-23-agent-containment-architecture.md).

## 1. Scope & Product Boundary

Temporary shift from universal multi-platform runtime polish to an Android-first coding agent packaged as a standalone APK:

- **Primary use case:** AI-assisted coding on Android using local app-private workspaces (`git` via pure-Rust `pi-vcs`/`gix`, AST/search/shell via `pi-ast`/`pi-shell`/`pi-builtins`) and remote hosts via pure-Rust `russh`.
- **LLM connectivity:** OpenAI-compatible inference routed through an embedded Go proxy router (`CLIProxyAPI` as the v1 backend, isolated behind `router-android/`'s C-ABI lifecycle so another OpenAI-compat router such as `9router`/`9routerx` can replace it later once Bionic/upstream parity is verified, without touching Kotlin or Rust). Because `CLIProxyAPI` lacks a universal `/v1/search` endpoint, APK `web_search` uses `aragent`'s existing `SearxngConfig` / `duckduckgo_free` fallback (`crates/pi-agent/src/tools/web_search.rs`).
- **UI split:**
  - **Agent UI:** Native Kotlin + Jetpack Compose (Material 3).
  - **Router UI:** `WebView` dedicated exclusively to the embedded router dashboard (`http://127.0.0.1:<port>`), with OAuth flows handed off to Chrome Custom Tabs.
- **Deferred (explicitly after APK agent delivery):** Refactoring `aragent` session storage from a single shared SQLite database to **one SQLite database file per session** (and any associated session-index/migration tooling). Initial APK builds use the existing `SessionStore` v7 unchanged.

---

## 2. Process & Component Architecture

The APK runs two isolated Android processes under one package:

```mermaid
flowchart LR
    subgraph App["Process: app (Main)"]
        UI["MainActivity (Compose UI)"]
        RWeb["RouterWebViewScreen (WebView 127.0.0.1 only)"]
        Svc["AgentForegroundService (specialUse)"]
        JNI["libaragent.so (crates/aragent-jni)"]
        Core["aragent::rpc::session + pi-agent + russh"]
        UI <--> Svc
        Svc <--> JNI
        JNI <--> Core
        RWeb -- "HTTP (loopback + token)" --> RouterNet
        RWeb -- "OAuth URL" --> CT["Chrome Custom Tabs"]
    end

    subgraph Router["Process: :router (android:process=':router')"]
        RSvc["RouterService"]
        RSo["librouter.so (Go c-shared)"]
        RouterNet["127.0.0.1:<port> HTTP + OAuth Callback"]
        RSvc --> RSo
        RSo --> RouterNet
    end

    Core -- "OpenAI-compat HTTP (127.0.0.1, api_key)" --> RouterNet
    CT -- "Loopback OAuth redirect" --> RouterNet
```

### 2.1 Main Process (`app`)
- **`AgentForegroundService` (`specialUse`):** Owns the lifetime of the Tokio runtime, `libaragent.so`, `SessionStore`, `Supervisor` subagents, and active turns. Uses `foregroundServiceType="specialUse"` (with `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`) on API 34+ (`Build.VERSION.SDK_INT >= 34` branch, falling back cleanly on API 26–33) instead of `dataSync` so Android 15 (`targetSdk 35`) does not kill long sessions after its 6-hour/24h `dataSync` cap. Manifest declares `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_SPECIAL_USE`, `POST_NOTIFICATIONS` (API 33+), and `android:exported="false"`. Screen rotation or `MainActivity` recreation does not interrupt running turns or drop streams.
- **`MainActivity`:** Hosts Jetpack Compose navigation and binds to `AgentForegroundService` (started only from foreground `MainActivity` per Android 12+ FGS limits). On rebind, requests `get_state` + `get_messages` snapshot from `RpcMode`/`RpcSession` while enforcing **D56** single controlling client.
- **`libaragent.so` (`crates/aragent-jni`):** Thin `cdylib` JNI adapter over `crates/aragent/src/rpc/{mode.rs,session.rs,input.rs,frame.rs}` (`RpcMode` command dispatch extracted into a transport-neutral `RpcHost`/channel pump, `RpcSession`, `FrameSink`, `ExtensionUiBridge` in `rpc/input.rs`, and `rpc/frame.rs` chunking/size ceilings). No duplicated agent loop or command `match` table: commands enter as RPC JSON frames and events exit via a non-blocking Kotlin `FrameSink` callback. Every JNI boundary wraps calls in `std::panic::catch_unwind` and routes native errors/panics through `auth::error::redact` (D72), since `crates/aragent/src/crash_handler.rs` is disabled on Android.

### 2.2 Isolated Router Process (`:router`)
- **`RouterService` (`android:process=":router"`, `android:exported="false"`):** Bound from `AgentForegroundService` with `BIND_IMPORTANT` (preventing Android from killing `:router` while Chrome Custom Tabs is in the foreground during OAuth), loading `librouter.so` via `System.loadLibrary("router")` without `execve` (compatible with `targetSdk 34+` W^X).
- **`librouter.so` (Go `-buildmode=c-shared`):** Thin C-exported wrapper (`StartRouter(configJson)`, `StopRouter()`, `RouterStatus()`) embedding `CLIProxyAPI` via `github.com/router-for-me/CLIProxyAPI/v8/sdk/cliproxy` (`sdk/api`) rather than `internal/`.
- **Fault isolation (not a D27 security sandbox):** A crash or restart in `:router` does not bring down `AgentForegroundService`, active `SessionStore` writes, or UI state. Because `android:isolatedProcess` has no network or disk access, `:router` runs under the same UID; therefore `:router` stores its own state strictly in `<filesDir>/router/`, never opens `sessions.db`/`agent.db`, and must be treated as fault/crash isolation only.

---

## 3. Modular Repository Layout

Keep clean crate and Gradle module boundaries so host builds/tests remain fast and decoupled from Android-only glue:

### 3.1 Rust Workspace (`Cargo.toml`)
- **`crates/pi-agent` & `crates/pi-builtins`** (existing): Add `russh` (`default-features = false, features = ["ring"]`) SSH transport in `crates/pi-agent/src/tools/ssh.rs` (reusing workspace `ring`), pure-Rust `snapcompact` visual compaction (`crates/pi-agent/src/snapcompact.rs`, `image 0.25` + bundled bitmap fonts), `pi-ast/android-grammars`, `syntect` gated behind `tui`, and embedded `eval` runtime integration (PEP 738 CPython `3.14.11` `libaragent_py.so` + `python314.zip` and QuickJS-NG `v0.18.0` `libaragent_qjs.so` + `runner_qjs.js`). Active Android profile targets **`targetSdk = 28` + `jniLibs.useLegacyPackaging = true` + `requestLegacyExternalStorage = true`** (deferring `targetSdk 34+` W^X restriction); interactive shell uses in-process `brush-core` + `pi-builtins` (`crates/pi-shell`), and `pi-builtins/src/grep.rs` disables PCRE2 JIT on `target_os = "android"` to avoid hardened `execmem`/DCL crashes. No Android/JNI imports.
- **`crates/aragent`** (existing): Headless runtime, `rpc::{mode,session,input,frame,auth}`, `dirs`, `session_store`, `auth::{known_secrets,mcp_oauth}`, `roles`, `trust`. Extract a channel-backed `RpcHost` pump from `RpcMode` (`rpc/mode.rs`) without duplicating dispatch. No Android/JNI imports.
- **`crates/aragent-jni`** (workspace member, `crate-type = ["cdylib", "rlib"]`):
  - Pure-Rust bridge module (`bridge.rs`) testable on host Linux (`rlib`) without Android JVM.
  - JNI entry points (`jni.rs`, `#[cfg(target_os = "android")]`) exposing `initRuntime`, `sendCommand`, `getState`, `getMessages`, `cancelTurn`, `shutdownRuntime`, `getSettingsCatalog`, `setSetting`, `runBlobGc`, `moveSession`, `exportSessionZip`, pushing `FrameSink` JSON frames to Kotlin with `catch_unwind` safety, and persisting rotating `<logDir>/aragent.log` + Bionic `pipe`/`dup2` `stderr` capture (`logcat.rs`).

### 3.2 Embedded Go Router (`router-android/`)
- **`router-android/`**: Go `1.26.10` wrapper module built against upstream `CLIProxyAPI` `v8.1.17` with reproducible patches in `router-android/patches/cpa/0001..0005` applied by `router-android/scripts/prepare-cpa.sh` into gitignored `.cpa-src/`. Exposes C-ABI lifecycle functions (`StartRouter`, `StopRouter`, `RouterStatus`), Android Bionic DNS/CA bootstrap (`ca_android.go`, keeping `PreferGo` disabled via `ApplyAndroidRuntimeTuning()`), out-of-process `pluginhost` C shim (`plugin_shim_android_arm64` embedded via `//go:embed` with 16 KB `PT_LOAD` alignment and pipe `stderr` forwarding), `ConfigureLogging(cfg)` -> `<stateDir>/logs/main.log`, and pinned `assets/management.html` (`v1.29.5`).

### 3.3 Android Gradle Project (`android/`)
- **`:app`**: Application class, `MainActivity`, navigation host, `targetSdk = 28`, `packaging.jniLibs.useLegacyPackaging = true`, `res/` (including `network_security_config.xml` permitting cleartext HTTP strictly for `127.0.0.1`/`localhost`), manifest (`specialUse` foreground service + `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`, `requestLegacyExternalStorage = true`, `INTERNET` permission), and `AgentSettingsSheet` (`Config`, `Inspector`, `Diagnostics` with `Runtime` / `Logs` viewer).
- **`:core:native`**: Kotlin wrappers for `libaragent.so` & `librouter.so` JNI calls, `AgentForegroundService`, `RouterService` (`android:process=":router"`), `NativeLog` (`native.log` / `router-svc.log`), service binding, notification controls (`Stop`).
- **`:core:data`**: Typed Kotlin DTOs for `aragent` RPC commands/frames (`prompt`, `steer`, `follow_up`, `abort`, `fork`, `get_session_tree`, `get_inspector`, `mcp_login`, `mcp_logout`, `extension_ui_request/response`, `get_state`, `get_messages`), `WorkspaceFileIndex`, `AragentLog` (1000-line ring + rotating `app.log`), `LogSnapshotRepository`, SAF import/export repository, per-install router key generation/storage (no Compose dependency).
- **`:feature:chat`**: Compose chat stream (text, GFM markdown/tables, thinking blocks, collapsible tool call cards, `SessionTreeSheet`, `SubagentsHubSheet`, `AtFileAutocompleteBar`, `!cmd`/`!!cmd`/`!!!cmd`, `approval` and `ask` modal prompts, abort/steer controls).
- **`:feature:projects`**: Workspace list under `<filesDir>/workspaces/`, Android SAF (`OpenDocumentTree`) import/export, `pi-vcs` git status & diff viewer.
- **`:feature:sessions`**: SQLite session list, switch/resume, fork, search/pin, SAF `.zip` export, and model/endpoint selector populated from `:router`.
- **`:feature:router`**: Dedicated `WebView` screen for `http://127.0.0.1:<port>/management.html` with `RouterUrlGuard` restricted to `127.0.0.1`/`localhost` (external `https://` OAuth URLs open in Chrome Custom Tabs) and `PANEL_MOBILE_PATCH_JS` keeping bounded `100dvh` / `[class*="LogsPage-module__logPanel___"]` scrolling for `#/logs`. Management auth uses write-only/non-displayed header + `aragent_mgmt_session` loopback cookie (never persisted in DOM/query strings or logs, per **D69**).

---

## 4. Storage, Environment & Bionic Adaptation

### 4.1 Directory Layout (`crates/aragent/src/dirs.rs`)
Before calling `initRuntime` in `libaragent.so`, Kotlin sets process env vars:
- `HOME = <filesDir>/home`
- `PI_CONFIG_DIR = <filesDir>/aragent` (explicit override disables `~/.omp` fallback/migration)
- `TMPDIR = <cacheDir>/tmp`

Project workspaces live under `<filesDir>/workspaces/<project>` so `pi-vcs` (`gix`), `pi-ast`, and `pi-shell` (`brush-core` + `pi-builtins`) get app-private POSIX semantics (`flock`, permissions, symlinks, no FUSE latency). External device folders are imported/exported explicitly via Android Storage Access Framework (`OpenDocumentTree`); imported trees start **untrusted** (D20 — no automatic project hooks/LSP/MCP launch) and lose symlinks/exec bits across SAF boundaries.

- **Socket & Durability Bounds:** Startup asserts `<cacheDir>/tmp/omp-broker-<uid>/<hash>/broker.sock` ≤ 104 bytes (`process_broker/protocol.rs`); durable SQLite (`sessions.db`, `agent.db`), `flock` leases, and SSH keys remain strictly in `<filesDir>` (never `cacheDir` or SAF/FUSE).
- **Phantom Process Killer Budget:** Bound concurrent spawned child processes (LSP, MCP stdio, background tasks) via `SpawnRegistry` and process-group reaping (`pgid` kill) so total app-UID processes remain safely below Android's ~32-process limit.

### 4.2 Go Router Bionic Bootstrap (`:router`)
- **DNS:** With `CGO_ENABLED=1`, Go's `GOOS=android` stdlib (`net/conf.go`) already routes DNS through Bionic `getaddrinfo` / `netd` (honoring Android Private DNS and VPN). Keep the default cgo resolver as primary; `ConnectivityManager` (`LinkProperties.dnsServers`) serves only as an optional fallback if `cgo` DNS ever fails.
- **TLS:** Go `:router` loads system/user CA roots from `/system/etc/security/cacerts` and `/apex/com.android.conscrypt/cacerts` (API 34+) with embedded Mozilla root fallback. Direct Rust HTTP (`fetch`/`web_search` via `crates/pi-agent/src/tls.rs`) stays on `webpki-roots` in v1 without a JNI `X509TrustManager` verifier.
- **Hardened & offline defaults:**
  - Bind API & management strictly to `127.0.0.1` (never `0.0.0.0`).
  - **Retry alignment (`discussion:77`):** Enforce `request-retry: 0` in `:router` and disable automatic endpoint retry in `aragent`/`pi-agent` (`model.requestTimeout.maxRetries = 0` and HTTP transport retries = 0 for router endpoints), keeping only the single automatic retry after confirmed overflow compaction plus manual user retry.
  - **Single OAuth refresh owner & D27:** `:router` owns upstream provider OAuth refresh exclusively and stores its state in `<filesDir>/router/`. `aragent`'s `agent.db` holds **zero** upstream OAuth grants for router-backed providers (only the loopback client `api_key`) to prevent cross-process one-time refresh-token races. Generate random per-install `api_key` and non-empty `remote-management.secret-key` (empty disables `/v0/management` & `/v8/management` with `404`), and register `api_key`, `secret-key`, and any master/router keys visible to `aragent` in `auth::known_secrets` plus canonical-path D27 denylist for `<filesDir>/router/`.
  - Set `remote-management.disable-auto-update-panel: true` and bundle a pinned `management.html` in the APK so `:router` never auto-downloads panel assets from GitHub at runtime.
  - **OAuth callback ports:** `CLIProxyAPI` providers expect fixed localhost callback ports (`1455` Codex, `8085` Gemini, `54545` Claude, `51121` Antigravity, etc.); `:router` enables loopback `callbackForwarder` on `127.0.0.1` (or v8 `StartSIWCBind` where supported) with PKCE/`state` validation and verifies no `0.0.0.0` listener exposure (`CLIProxyAPI#3463`).

### 4.3 Remote Access via `russh`
- `crates/pi-agent/src/tools/ssh.rs` uses pure-Rust `russh` (`tokio`) instead of spawning `/usr/bin/ssh`, removing any `execve` dependency for remote coding workflows (`ssh://` reads + remote exec in v1; SFTP transfer / mount from `agent-omp-discussion-2026-11-29.md:136` is a follow-up slice).
- Private keys and `known_hosts` live in `<filesDir>/aragent/ssh` (`0700`/`0600`), isolated from `:router` config dir.
- Strict host-key verification uses `russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path}` against `<filesDir>/aragent/ssh/known_hosts` (unknown or changed host keys fail closed unless explicitly trusted by the user).

---

## 5. Data Flow & Error Handling

1. **Startup:** `MainActivity` starts `AgentForegroundService` (`app`), which binds `RouterService` (`:router`) with `BIND_IMPORTANT`. Once `:router` reports `RouterStatus::Ready(port)` and `libaragent.so` initializes `RpcSession` pointing at `http://127.0.0.1:<port>/v1`, UI enables chat and model selection.
2. **Turn execution:** Compose sends `prompt` JSON → Kotlin JNI → `RpcSession` → `PiAgentRunner` → `:router` (`127.0.0.1`) → upstream provider. Streamed frames (`message_update`, `tool_execution_*`) flow back via `FrameSink` JNI callback → Kotlin `SharedFlow` → Compose `StateFlow`.
3. **Interactive gates & Android default policy:** Android keeps the standard `ApprovalMode::default()` (`Yolo` in `crates/aragent/src/approve.rs`) unless overridden to `always-ask` / `write` or triggered by `Prompt` bash policy / `ask` tools. When an interactive gate fires, `Approvals`/`RpcApprovalInput` and `RpcAskChannel` emit `extension_ui_request` via `ExtensionUiBridge` → Compose renders modal dialog → user choice returns `extension_ui_response` via JNI. As soon as `MainActivity` is backgrounded (no active foreground UI client), any pending or incoming `extension_ui_request` fails closed immediately with `DeniedUnattended` (no notification action buttons and no auto-approve timer, per **D04/D50**).
4. **Error isolation:**
   - `:router` crash/unreachable → `aragent` surfaces explicit endpoint error without corrupting SQLite; UI shows `:router` status & restart action.
   - Network/OAuth failure → `:router` returns structured HTTP error; no automatic blind retry at router layer.
   - `russh` failure → tool returns typed error to model (`ToolResult { is_error: true }`), session continues.
5. **End-to-end Logcat & rotating file observability (`Aragent*` tags + `LogsViewerPane`):**
   - App/UI/Repo/Web (`AragentLog` in `:core:data`): `AragentApp` (`UncaughtExceptionHandler`, `MainActivity`, `AgentConnection`), `AragentRepo` (`AgentRepository`, `WorkspaceSafRepository`, `RouterKeyStore`), `AragentUI` (ViewModels), `AragentWeb` (`WebView` resource/HTTP/render-process/console errors); unit-test-safe when `android.util.Log` is unmocked; maintains a 1000-line in-memory ring buffer + rotating `<filesDir>/logs/app.log` (1 MiB -> `.1`).
   - Services/IPC (`NativeLog` in `:core:native`): `AragentSvc` across `AgentForegroundService` (`native.log`), `RouterService` (`router-svc.log` in isolated `:router` process), `RouterClient`, `AragentJni`, `RouterJni`.
   - Rust JNI/RPC (`crates/aragent-jni/src/logcat.rs`): NDK `liblog` `__android_log_write` + process-wide panic hook under `AragentJni`/`AragentRpc`, rotating `<logDir>/aragent.log` (1 MiB -> `.1`), and Android `pipe`/`dup2` `stderr` redirector (`AragentStderr`) — redacting credentials via `aragent::auth::error::redact`, stripping `\0`, truncating at 3500B.
   - Go Router/C ABI (`router-android/log*.go`, `sdk/cliproxy/logging.go`, `jni_android.c`): `ConfigureLogging(cfg)` -> `<stateDir>/logs/main.log` (feeding CPA `/v0/management/logs` & `/v8/management/observability/logs`) + CGO `-llog` `logrusLogcatHook` under `AragentRouter` with Bearer/management/cookie/`sk-` redaction and plugin shim pipe `stderr` forwarding.
   - In-app viewer (`LogSnapshotRepository` + `DiagnosticsPane` `LogsViewerPane` in `AgentSettingsSheet.kt`): merges all 5 rotating log sources with source/level filters, search, auto-refresh, copy/share, and clear.
---

## 6. CI & Verification Strategy

All Android and host builds/tests run in `.github/workflows/android-apk.yml` (7 jobs) and `.github/workflows/docs-lint.yml`:

1. **Host Rust tests (`rust-host-tests`, `ubuntu-24.04`):**
   - `cargo nextest run --no-fail-fast --locked -p pi-builtins -p pi-agent -p aragent -p aragent-jni -p pi-vcs -p pi-iso`
   - `russh` integration tests run against an in-process Rust test SSH server (testing auth, host-key rejection, file read/exec, timeout, cancellation).
   - `aragent-jni` pure-Rust bridge tests validate command dispatch, `FrameSink` backpressure/rebind snapshot, `logDir` resolution/rotation, and shutdown cleanup without JVM.
2. **Android native builds (`build-aragent-lib`, `router-android`, `build-native-eval` for `aarch64-linux-android`):**
   - NDK `r27c` (`API 24+`) builds `libaragent.so` with `[profile.android-apk]` and 16 KB ELF page alignment (`RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`).
   - `router-android`: runs `./router-android/scripts/prepare-cpa.sh`, runs `go test ./...`, rebuilds `plugin_shim_android_arm64` with NDK `clang`, builds `librouter.so` (`Go 1.26.10`, `-trimpath -buildmode=c-shared -ldflags="-s -w -checklinkname=0"`, `CGO_LDFLAGS="-Wl,-z,max-page-size=16384"`), and verifies 16 KB `PT_LOAD` alignment on both `librouter.so` and `plugin_shim_android_arm64`.
   - `build-native-eval`: stages PEP 738 CPython `3.14.11` (`libpython3.14.so` + `python314.zip`), compiles `libaragent_py.so` and QuickJS-NG `v0.18.0` `libaragent_qjs.so`, and verifies 16 KB `PT_LOAD` alignment via `.github/scripts/check-16kb-elf.sh`.
3. **Android Gradle build, license gate (D83) & unit tests (`android-unit-tests`, `license-audit`, `build-android-apk`):**
   - `android-unit-tests`: `./gradlew --no-daemon --build-cache --stacktrace testDebugUnitTest` (ViewModels, RPC serialization, `AragentLog`/`LogSnapshotRepository`, `RouterUrlGuard`).
   - `license-audit` (D83, empty waiver lists): `cargo deny check`, `cargo about generate`, bundled CPython/QuickJS licenses, `prepare-cpa.sh` + `go mod download && go mod verify && go list -deps -json .` (checking `LICEN*`/`COPYING*`/`NOTICE*` on every Go module), `management.html` sha256 pin, and `THIRD-PARTY-NOTICES.apk.txt`.
   - `build-android-apk`: stages all `.so` + `python314.zip` + `THIRD-PARTY-NOTICES.apk.txt`, assembles debug + R8 release APKs, checks required APK entries, writes `.sha256` + `COMMIT_SHA.txt`, and logs APK size breakdown.
4. **Docs lint (`.github/workflows/docs-lint.yml`):** validates YAML frontmatter, `docs/` directory layout, and zero broken Markdown/spec links on every commit.

---

## 7. Explicit Non-Goals / Deferred Items

- **Per-session SQLite files:** Refactoring `session_store.rs` from a shared DB to one SQLite DB per session is deferred until after the Android APK agent is working.
- **Play Store `MANAGE_EXTERNAL_STORAGE`:** Not used; workspace exchange uses SAF.
- **Native device automation tools (Accessibility/notifications/camera):** Out of scope for this coding-focused phase.
- **Universal CLI `v0.2.0` release closure (`R12`), `fastproot`/LKL, R3 kernel sandbox:** Unchanged baseline, resumed after Android APK milestone.

---

## 8. Post-v1 Roadmap & Untouched Ecosystem Trends (Research Notes)

Potential agent improvements identified in the 2025–2026 ecosystem that `rust-agent` has not yet adopted (candidates for post-v1 evaluation):

- **Deferred / Dynamic Tool Loading (`Tool Search`):** Load MCP and rarely used tool JSON schemas on demand instead of injecting all schemas into every prompt prefix (cuts token usage and stabilizes prompt-cache prefixes; `foreign_session.rs` only imports Codex `tool_search_*` history today).
- **Per-Turn Shadow-Git File Checkpointing:** Content-addressed workspace snapshots per AI turn (separate from main `.git` and from `aragent`'s conversation-only `checkpoint`/`rewind`) enabling 1-tap file undo on mobile without dirtying `git status`.
- **Static SCIP Symbol Index Ingestion:** Pre-built/incremental SCIP indexes alongside `pi-ast` PageRank RepoMap for compiler-accurate navigation on Android without burning Phantom Process Killer slots/RAM on live `rust-analyzer`/`tsserver` daemons.
- **MCP Client Elicitation (URL mode SEP-1036) & Sampling:** Supporting `elicitation/create` URL flows and `sampling/createMessage` in `aragent` (`vendor/rmcp` already carries the protocol types; currently only ACP `elicitation.form` is wired).
- **Speculative Fast-Apply / Two-Tier Edit Model & Hybrid On-Device SLM:** Delegating lazy patch merging (`// ... existing code ...`), session titles, compaction summaries, or voice cleanup to a small local SLM (`llama.cpp`/AICore) or fast-apply endpoint to cut mobile latency and token cost.
- **Mobile-Native Ergonomics & Remote Build Offload:** Notification-action approvals (`Deny/Allow/Always`), offline voice-to-code + barge-in TTS, hunk-level mobile diff cards, in-app `localhost` dev preview, and A2A/remote dev-box offload for heavy builds (`cargo test`/Docker) that phones cannot run locally.
