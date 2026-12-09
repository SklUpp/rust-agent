---
title: "Android APK Coding Agent Implementation Plan (`e15`)"
kind: architecture
status: active
date: 2026-12-08
updated: 2026-12-08
domain: android
---

# Android APK Coding Agent Implementation Plan (`e15`)

**Date:** 2026-12-08  
**Spec:** [`docs/superpowers/specs/2026-12-08-android-apk-agent-design.md`](android-apk-agent-design.md) (approved with decisions `1a, 2a, 3b, 4a`)  
**Target Branch & Layout:** Dedicated branch `feat/android-apk` (branched from `feat/standalone-runtime`), isolated subdirectories `android/` (Gradle multi-module Kotlin/Compose), `router-android/` (Go `1.26+` c-shared wrapper), and `crates/aragent-jni/` (Rust `cdylib`/`rlib` workspace crate).

---

## 0. Architectural Guardrails & UI Policy

- **Branch & Directory Isolation:** Keep `feat/standalone-runtime` untouched for Linux/Termux CLI (`R0–R12`). All Android APK implementation lands on `feat/android-apk`. Core Rust crates (`crates/pi-agent`, `crates/aragent`, `crates/pi-builtins`, `crates/pi-vcs`, `crates/pi-iso`) never import Android/JNI APIs.
- **Official Kotlin & Material 3 Only (Minimal Custom UI):**
  - Use AGP `9.x` (built-in Kotlin, `org.jetbrains.kotlin.plugin.compose`), Compose BOM `2026.12.00`, and standard AndroidX / Material 3 components (`Scaffold`, `NavigationBar` / `NavigationRail`, `TopAppBar`, `LazyColumn`, `ElevatedCard`, `OutlinedCard`, `ListItem`, `OutlinedTextField`, `AlertDialog`, `FilterChip`, `CircularProgressIndicator`, `SelectionContainer`, `FontFamily.Monospace`).
  - Use `MaterialTheme` with `dynamicDarkColorScheme` / `dynamicLightColorScheme` on API 31+ (`lightColorScheme` / `darkColorScheme` fallback on API 26–30) and `enableEdgeToEdge()`.
  - Zero third-party custom chat bubble, custom Canvas/drawing, or external UI frameworks.
- **Ratified Constraints (`1a, 2a, 3b, 4a`):**
  - `2a`: Pure-Rust v1 (`packaging.jniLibs.useLegacyPackaging = false`). No external `git`/`sh` binaries in `nativeLibraryDir`. Disable PCRE2 JIT on `target_os = "android"` (`crates/pi-builtins/src/grep.rs`).
  - `3b (updated)`: Android keeps standard `ApprovalMode::default()` (`Yolo`), while any active or incoming interactive `ask`/approval gate immediately fails closed with `DeniedUnattended` when `MainActivity` moves to the background (no notification action buttons, no auto-approve timer).
  - `4a`: Host app launches `RouterService` (`:router`) and binds it from `AgentForegroundService` with `BIND_IMPORTANT`. Go `:router` uses `CGO_ENABLED=1` `netd` DNS + system/user CAs; direct Rust `fetch`/`web_search` uses `webpki-roots` in v1.

---

## Phase 0 — Branch & Workspace Setup

### Task 0.1: Create `feat/android-apk` branch and epic capsule
- **Files:** `specs/epics/e15-android-apk-agent/epic.yaml` (new)
- **Steps:**
  1. Create branch `feat/android-apk` from current `feat/standalone-runtime` HEAD (`git branch feat/android-apk` or worktree).
  2. Create `specs/epics/e15-android-apk-agent/epic.yaml` tracking Phases 1–5 against `specs/release-plan.yaml`.
- **Verification:** `git rev-parse --verify feat/android-apk` exits `0`.

---

## Phase 1 — Rust Core & Pure-Rust Android Adaptations

### Task 1.1: Disable PCRE2 JIT on Android (`crates/pi-builtins`)
- **Files:** `crates/pi-builtins/src/grep.rs`
- **Steps:**
  1. Update `pcre2_jit_enabled` (`crates/pi-builtins/src/grep.rs:28-33`) from `!cfg!(target_os = "macos")` to `!cfg!(any(target_os = "macos", target_os = "android"))` (keeping `OMP_PCRE2_JIT=1` explicit override behavior).
  2. Add unit test verifying default JIT state and explicit override semantics.
- **Verification:** `cargo nextest run --locked -p pi-builtins`

### Task 1.2: Pure-Rust `russh` Transport (`crates/pi-agent`)
- **Files:** `Cargo.toml`, `crates/pi-agent/Cargo.toml`, `crates/pi-agent/src/tools/ssh.rs`, `crates/pi-agent/tests/ssh_russh.rs` (new)
- **Steps:**
  1. Add `russh = { version = "0.63", default-features = false, features = ["ring"] }` to `[workspace.dependencies]` in `Cargo.toml` and `crates/pi-agent/Cargo.toml` (verifying `cargo deny check` accepts MIT/Apache-2.0 transitive deps with zero `aws-lc-rs`/`cmake`).
  2. Replace `tokio::process::Command::new("ssh")` in `crates/pi-agent/src/tools/ssh.rs` with `russh::client` (`ClientHandler` overriding `check_server_key` with `russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path}` against `<PI_CONFIG_DIR>/ssh/known_hosts` with `0700`/`0600` permissions; fail closed on unknown/changed keys unless explicitly trusted).
  3. Support `ssh://` bounded text reads (`SSH_TEXT_MAX_BYTES = 1 MiB`), one-level directory listings, and bounded remote command execution via `session.channel_open_session()` + `channel.exec(true, ...)`, respecting `SSH_TIMEOUT` (30 s) and `CancellationToken`, preserving D20 project trust check (`with_ssh_trust_policy`).
  4. Write `crates/pi-agent/tests/ssh_russh.rs` spinning up an in-process `russh::server` to test key auth, strict `known_hosts` rejection/learning, read cap, remote exec, timeout, and cancellation.
- **Verification:** `cargo nextest run --locked -p pi-agent --test ssh_russh`

### Task 1.3: Pure-Rust W^X Fallbacks & Android Policy Defaults (`crates/pi-agent`, `crates/aragent`)
- **Files:** `crates/pi-agent/src/tools/mod.rs`, `crates/pi-agent/src/hooks.rs`, `crates/pi-vcs/src/git/cli.rs`, `crates/pi-iso/src/rcopy.rs`, `crates/aragent/src/approve.rs`, `crates/aragent/src/config.rs`, `crates/aragent/src/runtime.rs`
- **Steps:**
  1. Ensure external `sh`/`git` CLI fallbacks (`tools/mod.rs` background `bash` when `$SHELL`/`sh` is unavailable, `hooks.rs`, `pi-vcs` CLI network/reftable ops, `pi-iso` `Rcopy` dirty-seeding) surface explicit typed `unavailable` errors on Android when no external binary exists, never panicking or hanging.
  2. Add D27 canonical-path denial enforcement in `aragent` tool path checks covering `agent.db`, `sessions.db` (+ `-wal`/`-shm`), `<filesDir>/aragent/ssh`, and configured `<filesDir>/router/` directory (symlink/alias-aware via canonicalization).
  3. Support disabling automatic endpoint retries in `aragent` config/HTTP client for router-backed endpoints (`model.requestTimeout.maxRetries = 0` + transport retry = 0, leaving only overflow-compaction single retry).
  4. Ensure `RpcLaunch` / Android entrypoint explicitly forces `ApprovalMode::AlwaysAsk` (or explicit `Ask` gate) rather than inheriting `ApprovalMode::default() == Yolo`, and keeps `agent.db` free of upstream OAuth rows for router-backed providers.
- **Verification:** `cargo nextest run --locked -p pi-agent -p aragent -p pi-vcs -p pi-iso`

### Task 1.4: Transport-Neutral `RpcHost` Extraction (`crates/aragent`)
- **Files:** `crates/aragent/src/rpc/mod.rs`, `crates/aragent/src/rpc/mode.rs`, `crates/aragent/src/rpc/input.rs`, `crates/aragent/src/rpc/types.rs`
- **Steps:**
  1. Extract the session setup, `AuthBridge`, `Approvals`, `ExtensionUiBridge`, `ActiveTurn`, `RunControl`, `handle_command`, `handle_control`, and `finish()` lifecycle out of `RpcMode::run(reader, writer)` (`crates/aragent/src/rpc/mode.rs:687-1020`) into a transport-neutral `RpcHost` struct so stdin JSONL (`RpcMode::run`) and JNI (`crates/aragent-jni`) share 100% of command dispatch, `rpc/frame.rs` chunking/size ceilings, and `D56` single-client enforcement.
  2. Add `set_foreground_active(bool)` on `RpcHost` / `RpcApprovalInput` / `RpcAskChannel`: when `false`, any active or incoming `extension_ui_request` approval/ask gate fails closed immediately with `DeniedUnattended` (implementing `3b` cleanly).
  3. Add unit tests verifying `RpcHost` command dispatch (`negotiate_protocol`, `prompt`, `steer`, `follow_up`, `abort`, `get_state`, `get_messages`), rebind snapshot retrieval, and instant `DeniedUnattended` on background transition.
- **Verification:** `cargo nextest run --locked -p aragent --lib rpc`

---

## Phase 2 — Rust JNI Crate (`crates/aragent-jni`)

### Task 2.1: Pure-Rust Bridge (`bridge.rs`) & Android JNI (`jni.rs`)
- **Files:** `Cargo.toml`, `crates/aragent-jni/Cargo.toml` (new), `crates/aragent-jni/src/lib.rs`, `crates/aragent-jni/src/bridge.rs`, `crates/aragent-jni/src/jni.rs`, `crates/aragent-jni/tests/bridge_smoke.rs`
- **Steps:**
  1. Add `"crates/aragent-jni"` to root `Cargo.toml` `[workspace.members]`, configured with `crate-type = ["cdylib", "rlib"]`.
  2. Implement `bridge.rs` (pure Rust, zero Android dependencies) wrapping `RpcHost` + a Tokio multi-thread runtime (`initRuntime(configJson, frameSink)`, `sendCommand(commandJson)`, `getState()`, `getMessages()`, `setForegroundActive(bool)`, `cancelTurn()`, `shutdownRuntime()`), verifying `TMPDIR` broker socket `sun_path <= 104` bytes at startup and registering `api_key` + `managementSecret` in `auth::known_secrets`.
  3. Implement `jni.rs` (`#[cfg(target_os = "android")]` using `jni` crate) wrapping every `extern "system" fn` in `std::panic::catch_unwind`, routing errors/panics through `auth::error::redact`, and pushing `FrameSink` JSON strings via `JavaVM` `AttachCurrentThread` + `GlobalRef` callback.
  4. Write host-runnable tests in `crates/aragent-jni/tests/bridge_smoke.rs` covering init, command round-trip, `FrameSink` event delivery, `getState`/`getMessages` rebind snapshot, `setForegroundActive(false)` fail-closed denial, and clean shutdown.
- **Verification:** `cargo nextest run --locked -p aragent-jni`

---

## Phase 3 — Embedded Go Proxy Router (`router-android/`)

### Task 3.1: Go `1.26+` C-Shared Wrapper over `CLIProxyAPI` v8
- **Files:** `router-android/go.mod`, `router-android/go.sum`, `router-android/router.go`, `router-android/ca_android.go`, `router-android/router_test.go`, `router-android/assets/management.html`
- **Steps:**
  1. Initialize `router-android/go.mod` (`go 1.26.0`, pinning `github.com/router-for-me/CLIProxyAPI/v8@v8.1.17` MIT).
  2. Bundle pinned `management.html` via `//go:embed assets/management.html` with `remote-management.disable-auto-update-panel: true`.
  3. Implement `ca_android.go` loading `/system/etc/security/cacerts` and `/apex/com.android.conscrypt/cacerts` into a root `x509.CertPool` (with embedded root fallback) and assigning it to HTTP transport, while keeping `CGO_ENABLED=1` `netd` DNS as primary (optional fallback DNS list parameter if `cgo` lookup fails).
  4. Implement `router.go` exporting `StartRouter(configJson *C.char) *C.char`, `StopRouter() C.int`, `RouterStatus() *C.char`, `FreeCString(s *C.char)` using `cliproxy.NewBuilder().WithConfig(cfg)...Build()`:
     - Enforce `127.0.0.1` bind only (never `0.0.0.0`).
     - Enforce `request-retry: 0`, non-empty `remote-management.secret-key`, and `<filesDir>/router/` state path.
     - Enable loopback OAuth `callbackForwarder` (`1455`, `8085`, `54545`, `51121`) strictly on `127.0.0.1`.
  5. Write `router_test.go` verifying config validation (rejecting `0.0.0.0` or empty `secret-key`), loopback serving, offline `management.html`, and idempotent `Start`/`Stop`.
- **Verification:** `(cd router-android && go test ./...)`

---

## Phase 4 — Official Kotlin / Jetpack Compose Android Project (`android/`)

### Task 4.1: Gradle Multi-Module Skeleton & Version Catalog
- **Files:** `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties`, `android/gradle/libs.versions.toml`, `android/app/src/main/res/xml/network_security_config.xml`, `android/app/src/main/AndroidManifest.xml`
- **Steps:**
  1. Configure `libs.versions.toml` using official dependencies only: AGP `9.x`, Kotlin `2.3+`/`2.5+` (`org.jetbrains.kotlin.plugin.compose`), Compose BOM `2026.12.00`, `material3`, `material-icons-extended`, `navigation-compose`, `activity-compose`, `lifecycle-viewmodel-compose`, `lifecycle-runtime-compose`, `androidx.browser:browser`, `androidx.webkit:webkit`, `kotlinx-serialization-json`, `kotlinx-coroutines-android`, JUnit + `kotlinx-coroutines-test`.
  2. Configure `android/app/build.gradle.kts` with `arm64-v8a` ABI filter, `minSdk = 26`, `targetSdk = 35`, `compileSdk = 35` (or `36`), `packaging.jniLibs.useLegacyPackaging = false`.
  3. Add `network_security_config.xml` (`cleartextTrafficPermitted="false"` default; `"true"` strictly for `127.0.0.1` & `localhost`) and `AndroidManifest.xml` (`INTERNET`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_SPECIAL_USE`, `POST_NOTIFICATIONS`, `AgentForegroundService` with `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`, `RouterService` `android:process=":router"`, both `android:exported="false"`).

### Task 4.2: `:core:native` (JNI Wrappers & Services)
- **Files:** `android/core/native/build.gradle.kts`, `AragentJni.kt`, `RouterJni.kt`, `AgentForegroundService.kt`, `RouterService.kt`
- **Steps:**
  1. `AragentJni` loads `libaragent.so`, sets `HOME`, `PI_CONFIG_DIR`, `TMPDIR` before `initRuntime`, and emits incoming `FrameSink` JSON strings into a `MutableSharedFlow<String>` (non-blocking `tryEmit` with buffered replay/drop-oldest safety).
  2. `RouterJni` loads `librouter.so` inside `RouterService` (`:router` process).
  3. `AgentForegroundService` branches `startForeground` on `Build.VERSION.SDK_INT >= 34` (`FOREGROUND_SERVICE_TYPE_SPECIAL_USE`) vs API 26–33, binds `RouterService` using `Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT`, exposes binder API (`sendCommand`, `getState`, `getMessages`, `setForegroundActive`, `cancelTurn`), and provides a minimal Stop notification action.

### Task 4.3: `:core:data` (Typed RPC DTOs, Key Storage & SAF)
- **Files:** `android/core/data/build.gradle.kts`, `RpcModels.kt`, `AgentRepository.kt`, `WorkspaceSafRepository.kt`, `RouterKeyStore.kt`
- **Steps:**
  1. Define `@Serializable` Kotlin DTOs for `RpcCommand` / `RpcFrame` (`prompt`, `steer`, `follow_up`, `abort`, `get_state`, `get_messages`, `extension_ui_request`, `extension_ui_response`, streaming deltas, tool execution cards).
  2. Implement `RouterKeyStore` generating per-install `api_key` and `remote-management.secret-key` (stored in app-private storage, never exposed in logs or DOM).
  3. Implement `WorkspaceSafRepository` copying files via `DocumentFile` / `ContentResolver` (`OpenDocumentTree`) into `<filesDir>/workspaces/<project>` and exporting diffs back cleanly.
  4. Write JVM unit tests for RPC JSON round-trip serialization, `extension_ui_request/response` mapping, and router URL allowlist validation.

### Task 4.4: Feature Modules (`:feature:chat`, `:feature:projects`, `:feature:sessions`, `:feature:router`)
- **Files:** Kotlin Compose screens + `ViewModel`s under `android/feature/{chat,projects,sessions,router}/`
- **Steps:**
  1. **`:feature:chat`**: `LazyColumn` of official `MaterialTheme` `ElevatedCard`/`OutlinedCard` message & collapsible tool cards, `SelectionContainer` + `FontFamily.Monospace` output, `LinearProgressIndicator` for active turn, `AlertDialog` for `approval`/`ask` modal prompts, `OutlinedTextField` + `FilledIconButton` (Send/Steer/Abort).
  2. **`:feature:projects`**: `LazyColumn` + `ListItem` workspace picker, SAF import/export launch (`ActivityResultContracts.OpenDocumentTree`), `pi-vcs` git status + `FontFamily.Monospace` diff viewer.
  3. **`:feature:sessions`**: `LazyColumn` + `ListItem` SQLite session list, New/Resume/Fork actions, `ExposedDropdownMenuBox` model/endpoint selector fed from `:router`.
  4. **`:feature:router`**: `AndroidView` wrapping `WebView` with `shouldOverrideUrlLoading` strictly permitting `127.0.0.1`/`localhost` (launching external `https://` OAuth URLs via `CustomTabsIntent.Builder().build().launchUrl(...)`), passing management auth non-displayably via headers/session exchange (`D69`).
  5. Write JVM unit tests for `ChatViewModel` (rebind snapshot + stream delta + `extension_ui_request` state) and `RouterUrlGuard`.

### Task 4.5: `:app` Navigation Shell & Lifecycle Integration
- **Files:** `android/app/src/main/kotlin/.../MainActivity.kt`, `AppNavHost.kt`
- **Steps:**
  1. Official Material 3 `Scaffold` with `TopAppBar` + `NavigationBar` (compact) / `NavigationRail` (medium/expanded) switching between `Chat`, `Projects`, `Sessions`, `Router`.
  2. `DefaultLifecycleObserver` (`ProcessLifecycleOwner` / `MainActivity` `onStart`/`onStop`) notifies `AgentForegroundService.setForegroundActive(true/false)` so backgrounded approval prompts immediately return `DeniedUnattended` (`3b`).
  3. Request `POST_NOTIFICATIONS` on API 33+ before starting `AgentForegroundService` from `MainActivity`.
- **Verification (local/CI):** `./gradlew testDebugUnitTest assembleDebug`

---

## Phase 5 — GitHub Actions CI (`android-apk.yml`) & `D83` License Gate

### Task 5.1: Dedicated Android APK CI Workflow
- **Files:** `.github/workflows/android-apk.yml` (new)
- **Steps:**
  1. Trigger on `feat/android-apk` pushes/PRs and `workflow_dispatch`.
  2. **Job `rust-host-tests`:** `cargo nextest run --locked -p pi-agent -p aragent -p aragent-jni -p pi-vcs -p pi-builtins`.
  3. **Job `build-native-libs`:**
     - Install NDK `r27c` (`ANDROID_API=24`), Rust `nightly-2026-08-08` (`aarch64-linux-android`), and Go `1.26+`.
     - Build `libaragent.so` (`RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`, `cargo build --profile ci --locked -p aragent-jni --target aarch64-linux-android`).
     - Build `librouter.so` (`CGO_ENABLED=1 GOOS=android GOARCH=arm64 CC=...clang CGO_LDFLAGS="-Wl,-z,max-page-size=16384" go build -buildmode=c-shared`).
     - Run `llvm-readelf -l` on both `.so` files and fail CI unless every `PT_LOAD` segment has `Align 0x4000` (16 KB).
  4. **Job `license-audit` (`D83`):** Run `cargo deny check`, `cargo about generate`, and Go dependency license check (`go-licenses` / module manifest check) covering `CLIProxyAPI` (MIT) + bundled `management.html`, generating `THIRD-PARTY-NOTICES.apk.txt`.
  5. **Job `build-android-apk`:** Place verified `.so` files into `android/core/native/src/main/jniLibs/arm64-v8a/` and `THIRD-PARTY-NOTICES.apk.txt` into `android/app/src/main/assets/`, run `./gradlew testDebugUnitTest assembleDebug`, generate `.sha256` + `COMMIT_SHA.txt`, and upload APK artifact.

---

## Execution Order Summary

1. **Task 0.1** (branch `feat/android-apk` + epic `e15` capsule)
2. **Tasks 1.1 → 1.2 → 1.3 → 1.4** (Rust core: PCRE2 JIT fix, `russh`, W^X/D27/retry/Ask defaults, `RpcHost` seam)
3. **Task 2.1** (`crates/aragent-jni`) and **Task 3.1** (`router-android/`) in parallel once `RpcHost` settles
4. **Tasks 4.1 → 4.2 → 4.3 → 4.4 → 4.5** (`android/` Gradle multi-module app with official Material 3 components)
5. **Task 5.1** (`.github/workflows/android-apk.yml` end-to-end verification)
