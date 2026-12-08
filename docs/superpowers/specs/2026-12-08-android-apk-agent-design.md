# Android APK Agent Design Spec

**Date:** 2026-12-08  
**Status:** Approved for planning (ratified in [`docs/agent-architecture-decisions.md`](../../agent-architecture-decisions.md) as temporary priority pivot; [`specs/product/SCOPE_LATEST.yaml`](../../../specs/product/SCOPE_LATEST.yaml) & [`specs/release-plan.yaml`](../../../specs/release-plan.yaml) updated)
**Target:** Android (`arm64-v8a`, `minSdk 26`, `targetSdk 34+`), built in GitHub Actions CI  

## 0. Document Relationships & Normative Mapping

This specification defines a **temporary product-focus pivot** onto a standalone Android APK agent while keeping the core `aragent` Rust runtime (`R0–R8`, `R11`) intact:

- **Normative docs & scope alignment:**
  - **D02 & [`specs/product/SCOPE_LATEST.yaml`](../../../specs/product/SCOPE_LATEST.yaml) (`ANDROID-APK` temporary priority):** Ratified temporary pivot prioritizing Android GUI/APK delivery ahead of universal multi-platform polish, while keeping core crates free of Android/JNI coupling so Linux/Termux CLI/TUI/headless stay valid.
  - **D05 & D30 (OpenAI-compatible API, external gateway):** `crates/aragent` core still speaks only OpenAI-compatible HTTP and never launches a gateway itself; the **Android host app** starts `:router` (`CLIProxyAPI` behind `router-android/` C-ABI) as a separate OS process bound with `BIND_IMPORTANT` to `AgentForegroundService`.
  - **D03, D37, D56, D62 (Single contract & single active client):** Compose UI talks to the runtime exclusively via `RpcMode`/`RpcSession` JSON frames with one controlling client per session.
  - **D04 & D50 (Standard Yolo default & background denial of interactive gates):** Android keeps the standard `ApprovalMode::default()` (`Yolo`), while any active or incoming interactive `ask`/approval gate (from explicit `always-ask` mode, `Prompt` bash policy, or `ask` tool calls) immediately fails closed with `DeniedUnattended` when `MainActivity` moves to the background (no notification buttons and no auto-approve timer).
  - **D20, D27, D69 (Trust, secret boundary & redaction):** SAF-imported folders start untrusted (D20); `:router` shares the app UID so process separation is fault isolation, not a D27 OS sandbox; WebView must never display or log management secrets (D69).
  - **D32 & D97 (SQLite `SessionStore` v7):** Uses existing `SessionStore` v7 (`sessions.db`) unchanged; per-session SQLite DB refactor waits until post-APK.
  - **D71 & D83 (Packaging & licenses):** Adds `.so` + APK artifacts alongside existing Termux/Linux binaries and extends `cargo-deny`/`cargo-about` CI to audit MIT-licensed `CLIProxyAPI`, Go modules, and bundled `management.html`.
  - **Journal [`docs/agent-omp-discussion-2026-11-29.md`](../../agent-omp-discussion-2026-11-29.md):** Aligns with no automatic endpoint retry (`:77`, single retry only after confirmed overflow compaction), no auto-run on startup (`:101`), explicit `PI_CONFIG_DIR` (no automatic personal `~/.omp` import), and scopes `russh` v1 to read/exec with SFTP/mount as follow-up (`:136`).
- **Plan & state links:** [`docs/agent-preliminary-implementation-plan.md`](../../agent-preliminary-implementation-plan.md), [`docs/agent-work-handoff.md`](../../agent-work-handoff.md), [`specs/release-plan.yaml`](../../../specs/release-plan.yaml), [`specs/state.yaml`](../../../specs/state.yaml).
- **Research foundations (historical evidence, not rewritten):** [`04-android-sdk-kernel`](../../research-2026-11-27-04-android-sdk-kernel.md), [`06-9router-fork-sync`](../../research-2026-11-27-06-9router-fork-sync.md), [`9router-integration`](../../9router-integration-research-2026-11-05.md), [`13-unified-domain3-providers-sec`](../../research-2026-11-27-13-unified-domain3-providers-sec.md), [`15-unified-domain5-frontends-ops`](../../research-2026-11-27-15-unified-domain5-frontends-ops.md), [`16-unified-domain6-platform-pkg`](../../research-2026-11-27-16-unified-domain6-platform-pkg.md), [`22-multi-os-containment`](../../research-2026-11-27-22-multi-os-containment.md), [`23-agent-containment-architecture`](../../research-2026-11-27-23-agent-containment-architecture.md).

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
- **`crates/pi-agent` & `crates/pi-builtins`** (existing): Add `russh` (`default-features = false, features = ["ring"]`) SSH transport in `crates/pi-agent/src/tools/ssh.rs`, reusing the workspace `ring` backend (never `aws-lc-rs`/`cmake`) and replacing external `ssh` binary calls for `ssh://` reads and remote command execution. Under `targetSdk 34+` W^X and **pure-Rust APK v1 (`useLegacyPackaging = false`)**, external `$SHELL`/`sh` and `git` CLI fallbacks (`tools/mod.rs` background `bash`, `hooks.rs`, `pi-vcs` clone/fetch/push/reftable, `pi-iso` `Rcopy` dirty-seeding) fail closed with typed `unavailable` errors; interactive shell uses in-process `brush-core` + `pi-builtins` (`crates/pi-shell`), and `pi-builtins/src/grep.rs` disables PCRE2 JIT on `target_os = "android"` to avoid hardened `execmem`/DCL crashes. No Android/JNI imports.
- **`crates/aragent`** (existing): Headless runtime, `rpc::{mode,session,input,frame}`, `dirs`, `session_store`, `auth::known_secrets`, `trust`. Extract a channel-backed `RpcHost` pump from `RpcMode` (`rpc/mode.rs`) without duplicating dispatch. No Android/JNI imports.
- **`crates/aragent-jni`** (new workspace member, `crate-type = ["cdylib", "rlib"]`):
  - Pure-Rust bridge module (`bridge.rs`) testable on host Linux (`rlib`) without Android JVM.
  - JNI entry points (`jni.rs`, `#[cfg(target_os = "android")]`) exposing `initRuntime`, `sendCommand`, `getState`, `getMessages`, `cancelTurn`, `shutdownRuntime`, and pushing `FrameSink` JSON frames to Kotlin with `catch_unwind` safety.

### 3.2 Embedded Go Router (`router-android/`)
- **`router-android/`**: Minimal Go wrapper module pinned to upstream `CLIProxyAPI` v8 `sdk/cliproxy` (zero-patch upstream policy where possible), exposing C-ABI lifecycle functions (`StartRouter`, `StopRouter`, `RouterStatus`), Android Bionic DNS/CA bootstrap, and pre-bundled control-panel HTML (`management.html`).

### 3.3 Android Gradle Project (`android/`)
- **`:app`**: Application class, `MainActivity`, navigation host, `packaging.jniLibs.useLegacyPackaging = false` (no external binaries extracted for `execve`), `res/` (including `network_security_config.xml` permitting cleartext HTTP strictly for `127.0.0.1`/`localhost`), manifest (`specialUse` foreground service + `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`, `:router` process declaration, `INTERNET` permission).
- **`:core:native`**: Kotlin wrappers for `libaragent.so` & `librouter.so` JNI calls, `AgentForegroundService`, `RouterService`, service binding, notification controls (`Stop`).
- **`:core:data`**: Typed Kotlin DTOs for `aragent` RPC commands/frames (`prompt`, `steer`, `follow_up`, `abort`, `extension_ui_request/response`, `get_state`, `get_messages`), SAF import/export repository, per-install router key generation/storage.
- **`:feature:chat`**: Compose chat stream (text, thinking blocks, collapsible tool call cards, `approval` and `ask` modal prompts, abort/steer controls).
- **`:feature:projects`**: Workspace list under `<filesDir>/workspaces/`, Android SAF (`OpenDocumentTree`) import/export, `pi-vcs` git status & diff viewer.
- **`:feature:sessions`**: SQLite session list, switch/resume, fork, and model/endpoint selector populated from `:router`.
- **`:feature:router`**: Dedicated `WebView` screen for `http://127.0.0.1:<port>/management.html` with `shouldOverrideUrlLoading` restricted to `127.0.0.1`/`localhost` (external `https://` OAuth URLs open in Chrome Custom Tabs). Management auth uses write-only/non-displayed header or loopback session exchange (never persisted in DOM/query strings or logs, per **D69**).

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
5. **End-to-end Logcat observability (`Aragent*` tags):**
   - App/UI/Repo/Web (`AragentLog` in `:core:data`): `AragentApp` (`UncaughtExceptionHandler`, `MainActivity`, `AgentConnection`), `AragentRepo` (`AgentRepository`, `WorkspaceSafRepository`, `RouterKeyStore`), `AragentUI` (ViewModels), `AragentWeb` (`WebView` resource/HTTP/render-process/console errors); unit-test-safe when `android.util.Log` is unmocked.
   - Services/IPC (`NativeLog` in `:core:native`): `AragentSvc` across `AgentForegroundService`, `RouterService`, `RouterClient`, `AragentJni`, `RouterJni`.
   - Rust JNI/RPC (`crates/aragent-jni/src/logcat.rs`): NDK `liblog` `__android_log_write` + process-wide panic hook under `AragentJni`/`AragentRpc` (skips high-frequency `*_update` deltas, redacts credentials via `aragent::auth::error::redact`, strips `\0`, truncates at 3500B).
   - Go Router/C ABI (`router-android/log*.go`, `jni_android.c`): CGO `-llog` `__android_log_write` + `logrus`/`gin`/stdlib `log` hook under `AragentRouter` with Bearer/management/cookie/`sk-` redaction.
---

## 6. CI & Verification Strategy

All Android and host builds/tests run in `.github/workflows/`:

1. **Host Rust tests (`ubuntu-24.04`):**
   - `cargo nextest run --locked -p pi-agent -p aragent -p aragent-jni -p pi-vcs`
   - `russh` integration tests run against an in-process Rust test SSH server (testing auth, host-key rejection, file read/exec, timeout, cancellation).
   - `aragent-jni` pure-Rust bridge tests validate command dispatch, `FrameSink` backpressure/rebind snapshot, and shutdown cleanup without JVM.
2. **Android native build (`aarch64-linux-android`):**
   - NDK `r27c` (`API 24+`) builds `libaragent.so` with 16 KB ELF page alignment (`RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`, `cargo build --profile ci -p aragent-jni --target aarch64-linux-android`).
   - Go toolchain (`>= 1.26`, required by `CLIProxyAPI` v8 `go.mod`, verifying Go `c-shared` `LOAD` alignment per `golang/go#68754`) + NDK `clang` builds `librouter.so` (`CGO_ENABLED=1 GOOS=android GOARCH=arm64 CGO_LDFLAGS="-Wl,-z,max-page-size=16384" -buildmode=c-shared`).
   - CI runs `llvm-readelf -l` to assert `0x4000` (16 KB) `PT_LOAD` alignment on every `.so` placed into `android/core/native/src/main/jniLibs/arm64-v8a/`.
3. **Android Gradle build, license gate (D83) & unit tests:**
   - `./gradlew testDebugUnitTest assembleDebug` (ViewModels, RPC serialization, router URL guard).
   - Extend `.github/workflows/standalone-runtime.yml` `license-notices` (`cargo-deny` + `cargo-about`) to audit MIT-licensed `CLIProxyAPI` + Go stdlib and bundled `management.html`, verify `THIRD-PARTY-NOTICES.txt` parity, and package `LICENSE`/`THIRD-PARTY-NOTICES.txt` into APK assets.
   - Verify Android-specific inherited checks on device/emulator: disabled PCRE2 JIT (`pi-builtins/src/grep.rs`), `find -newerB` (`pi-builtins/src/find.rs`), FGS `specialUse` manifest/API branch, `BIND_IMPORTANT` `:router` survival during Chrome Custom Tabs OAuth, and 16 KB page-size load.
   - Upload `app-debug.apk`, `app-debug.apk.sha256`, and `COMMIT_SHA.txt`.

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
