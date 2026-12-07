# Android APK Agent Design Spec

**Date:** 2026-12-08  
**Status:** Proposed for review  
**Target:** Android (`arm64-v8a`, `minSdk 26`, `targetSdk 34+`), built in GitHub Actions CI  

## 1. Scope & Product Boundary

Temporary shift from universal multi-platform runtime polish to an Android-first coding agent packaged as a standalone APK:

- **Primary use case:** AI-assisted coding on Android using local app-private workspaces (`git` via `pi-vcs`, AST/search/shell via `pi-ast`/`pi-shell`/`pi-builtins`) and remote hosts via pure-Rust `russh`.
- **LLM connectivity:** OpenAI-compatible inference routed through an embedded Go proxy router (`CLIProxyAPI` as the v1 backend, isolated behind `router-android/`'s C-ABI lifecycle so `9routerx` can replace it later without touching Kotlin or Rust).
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
        Svc["AgentForegroundService (dataSync)"]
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
- **`AgentForegroundService` (`dataSync`):** Owns the lifetime of the Tokio runtime, `libaragent.so`, `SessionStore`, `Supervisor` subagents, and active turns. Screen rotation or `MainActivity` recreation does not interrupt running turns or drop streams.
- **`MainActivity`:** Hosts Jetpack Compose navigation and binds to `AgentForegroundService`. On rebind, requests the current session snapshot + recent transcript tail from `RpcSession`.
- **`libaragent.so` (`crates/aragent-jni`):** Thin `cdylib` JNI adapter over `crates/aragent/src/rpc/session.rs` (`RpcSession`, `FrameSink`, `ExtensionUiBridge`). No duplicated agent loop or custom protocol: commands enter as RPC JSON frames and events exit via a registered Kotlin `FrameSink` callback.

### 2.2 Isolated Router Process (`:router`)
- **`RouterService` (`android:process=":router"`):** Loads `librouter.so` via `System.loadLibrary("router")` without `execve` (compatible with `targetSdk 34+` W^X).
- **`librouter.so` (Go `-buildmode=c-shared`):** Thin C-exported wrapper (`StartRouter(configJson)`, `StopRouter()`, `RouterStatus()`) around `CLIProxyAPI`.
- **Android isolation:** A crash or restart in `:router` does not bring down `AgentForegroundService`, active `SessionStore` writes, or UI state.

---

## 3. Modular Repository Layout

Keep clean crate and Gradle module boundaries so host builds/tests remain fast and decoupled from Android-only glue:

### 3.1 Rust Workspace (`Cargo.toml`)
- **`crates/pi-agent`** (existing): Add `russh`-based SSH transport in `crates/pi-agent/src/tools/ssh.rs` (replacing reliance on external `ssh` binary for `ssh://` reads and remote command execution). No Android/JNI imports.
- **`crates/aragent`** (existing): Headless runtime, `rpc::session`, `dirs`, `session_store`, `auth::known_secrets`. No Android/JNI imports.
- **`crates/aragent-jni`** (new workspace member, `crate-type = ["cdylib", "rlib"]`):
  - Pure-Rust bridge module (`bridge.rs`) testable on host Linux (`rlib`) without Android JVM.
  - JNI entry points (`jni.rs`, `#[cfg(target_os = "android")]`) exposing `initRuntime`, `sendCommand`, `cancelTurn`, `shutdownRuntime`, and pushing `FrameSink` JSON frames to Kotlin.

### 3.2 Embedded Go Router (`router-android/`)
- **`router-android/`**: Minimal Go wrapper module pinned to upstream `CLIProxyAPI` (zero-patch upstream policy where possible), exposing C-ABI lifecycle functions (`StartRouter`, `StopRouter`, `RouterStatus`) and Android Bionic DNS/CA bootstrap.

### 3.3 Android Gradle Project (`android/`)
- **`:app`**: Application class, `MainActivity`, navigation host, `res/`, manifest (`dataSync` foreground service, `:router` process declaration, `INTERNET` permission).
- **`:core:native`**: Kotlin wrappers for `libaragent.so` & `librouter.so` JNI calls, `AgentForegroundService`, `RouterService`, service binding, notification controls (`Stop`).
- **`:core:data`**: Typed Kotlin DTOs for `aragent` RPC commands/frames (`prompt`, `steer`, `follow_up`, `abort`, `extension_ui_request/response`, `get_state`, `get_messages`), SAF import/export repository, per-install router key generation/storage.
- **`:feature:chat`**: Compose chat stream (text, thinking blocks, collapsible tool call cards, `approval` and `ask` modal prompts, abort/steer controls).
- **`:feature:projects`**: Workspace list under `<filesDir>/workspaces/`, Android SAF (`OpenDocumentTree`) import/export, `pi-vcs` git status & diff viewer.
- **`:feature:sessions`**: SQLite session list, switch/resume, fork, and model/endpoint selector populated from `:router`.
- **`:feature:router`**: Dedicated `WebView` screen for `http://127.0.0.1:<port>` with loopback-only navigation guard, auth header injection, and Custom Tabs handoff for OAuth URLs.

---

## 4. Storage, Environment & Bionic Adaptation

### 4.1 Directory Layout (`crates/aragent/src/dirs.rs`)
Before calling `initRuntime` in `libaragent.so`, Kotlin sets process env vars:
- `HOME = <filesDir>/home`
- `PI_CONFIG_DIR = <filesDir>/aragent` (explicit override disables `~/.omp` fallback/migration)
- `TMPDIR = <cacheDir>/tmp`

Project workspaces live under `<filesDir>/workspaces/<project>` so `pi-vcs` (`gix`), `pi-ast`, and `pi-shell` (`brush-core` + `pi-builtins`) get full POSIX semantics (`flock`, permissions, symlinks, no FUSE latency). External device folders are imported/exported explicitly via Android Storage Access Framework (`OpenDocumentTree`).

### 4.2 Go Router Bionic Bootstrap (`:router`)
- **DNS:** Android lacks `/etc/resolv.conf`. Kotlin queries active DNS servers from `ConnectivityManager` (`LinkProperties.dnsServers`) and passes them into `StartRouter` (plus refresh callback on network change) so Go configures a custom `net.DefaultResolver`.
- **TLS:** Load system CA roots from `/system/etc/security/cacerts` and `/apex/com.android.conscrypt/cacerts` with embedded Mozilla root fallback.
- **Hardened defaults:** Always bind `127.0.0.1` (never `0.0.0.0`), enforce `request-retry: 0` (single retry owner stays in `pi-agent`), generate a random per-install `api_key` passed to `aragent` and registered in `auth::known_secrets`.

### 4.3 Remote Access via `russh`
- `crates/pi-agent/src/tools/ssh.rs` uses pure-Rust `russh` (`tokio`) instead of spawning `/usr/bin/ssh`, removing any `execve` dependency for remote coding workflows.
- Private keys and `known_hosts` live in `<filesDir>/aragent/ssh` (`0700`/`0600`).
- Strict host-key verification against `known_hosts` is preserved (unknown host fails closed unless explicitly trusted by the user).

---

## 5. Data Flow & Error Handling

1. **Startup:** `MainActivity` starts `RouterService` (`:router`) and `AgentForegroundService` (`app`). Once `:router` reports `RouterStatus::Ready(port)` and `libaragent.so` initializes `RpcSession` pointing at `http://127.0.0.1:<port>/v1`, UI enables chat and model selection.
2. **Turn execution:** Compose sends `prompt` JSON → Kotlin JNI → `RpcSession` → `PiAgentRunner` → `:router` (`127.0.0.1`) → upstream provider. Streamed frames (`message_update`, `tool_execution_*`) flow back via `FrameSink` JNI callback → Kotlin `SharedFlow` → Compose `StateFlow`.
3. **Interactive gates:** `ToolApprover` / `AskChannel` emits `extension_ui_request` via `ExtensionUiBridge` → Compose renders modal dialog → user choice returns `extension_ui_response` via JNI. If UI is backgrounded, the request stays pending until the user returns or cancels.
4. **Error isolation:**
   - `:router` crash/unreachable → `aragent` surfaces explicit endpoint error without corrupting SQLite; UI shows `:router` status & restart action.
   - Network/OAuth failure → `:router` returns structured HTTP error; no automatic blind retry at router layer.
   - `russh` failure → tool returns typed error to model (`ToolResult { is_error: true }`), session continues.

---

## 6. CI & Verification Strategy

All Android and host builds/tests run in `.github/workflows/`:

1. **Host Rust tests (`ubuntu-24.04`):**
   - `cargo nextest run --locked -p pi-agent -p aragent -p aragent-jni -p pi-vcs`
   - `russh` integration tests run against an in-process Rust test SSH server (testing auth, host-key rejection, file read/exec, timeout, cancellation).
   - `aragent-jni` pure-Rust bridge tests validate command dispatch, `FrameSink` backpressure/rebind snapshot, and shutdown cleanup without JVM.
2. **Android native build (`aarch64-linux-android`):**
   - NDK `r27c` (`API 24+`) builds `libaragent.so` (`cargo build --profile ci -p aragent-jni --target aarch64-linux-android`).
   - Go toolchain + NDK `clang` builds `librouter.so` (`CGO_ENABLED=1 GOOS=android GOARCH=arm64 -buildmode=c-shared`).
   - Both `.so` artifacts placed into `android/core/native/src/main/jniLibs/arm64-v8a/` (owned by `:core:native` and merged into `:app` by Gradle).
3. **Android Gradle build & unit tests:**
   - `./gradlew testDebugUnitTest assembleDebug` (ViewModels, RPC serialization, router URL guard).
   - Upload `app-debug.apk`, `app-debug.apk.sha256`, and `COMMIT_SHA.txt`.

---

## 7. Explicit Non-Goals / Deferred Items

- **Per-session SQLite files:** Refactoring `session_store.rs` from a shared DB to one SQLite DB per session is deferred until after the Android APK agent is working.
- **Play Store `MANAGE_EXTERNAL_STORAGE`:** Not used; workspace exchange uses SAF.
- **Native device automation tools (Accessibility/notifications/camera):** Out of scope for this coding-focused phase.
