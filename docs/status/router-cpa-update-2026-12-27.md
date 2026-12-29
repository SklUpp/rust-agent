---
title: "CPA v8.1.38 update and router token/model refresh work (2026-12-27)"
kind: status
status: historical
date: 2026-12-27
updated: 2026-12-27
domain: router
---

# CPA v8.1.38 update, model fetch and token accounting (2026-12-27)

Worktree status: **in progress — review CHANGES open, not committed,
not pushed, no local Go/Gradle build run (Termux policy).** Code and
CI remain fact.

## 1. CPA source update

- Upstream CLIProxyAPI moved `v8.1.17` → **`v8.1.38`**.
  `router-android/go.mod` now requires
  `github.com/router-for-me/CLIProxyAPI/v8 v8.1.38`; `go.sum`
  checksums updated. The only upstream Go-module dependency change
  is `github.com/MoeForge/moego v0.1.0-alpha.5` →
  `v0.1.0-alpha.6`; the indirect pin and `go.sum` were updated to
  match.
- `router-android/scripts/prepare-cpa.sh` comment updated to
  v8.1.38. Patching v8.1.38 with all six Android patches
  (`0001..0006`) succeeded cleanly; patched source is materialized
  in the ignored `router-android/.cpa-src/` (not committed).
- Independent scout report (`~/tmp/scout-cpa-update-2026-12-27.md`)
  verified against clean v8.1.17/v8.1.38 trees:
  - **Patch content needed one correction**: all six patch hunks sat
    on unchanged upstream context, but the scout claim that the
    `pluginhost` v2 native loader is build-tagged out on
    `GOOS=android` was wrong (`android` satisfies `linux`). Commit
    `fef1e586` adds an `android` exclusion to
    `0001-android-pluginhost.patch`, keeping `loader_v2_native.go`
    out of the Android build (matching the patched `loader_unix.go`
    exclusion); ABI version remains 1; SchemaVersion is 12 → 16
    (additive opt-ins).
  - Models registry: `convertModelToMap("openai")` is **unchanged**
    and still emits only id/object/owned_by/created/type/
    display_name/version/description/context_length/
    max_context_length/max_completion_tokens/supported_parameters.
    No `cost`/`pricing`/`thinking`/`reasoning`/`modalities` fields
    exist anywhere in registry ModelInfo, pluginapi ModelInfo, or
    the conversion. The `0006-models-metadata-passthrough.patch`
    remains the place to add lowercase passthrough fields; the
    Thinking UI still depends on this work (PR 4.1).
  - Management auth `/v0/management/*` context unchanged; the local
    password patch remains dormant for this embedder (it uses
    `RemoteManagement.SecretKey`).
  - Streaming usage types (`usage.Detail`, `TokenBreakdown`,
    `TokenAccountingSchemaVersion = 2`) are unchanged; smoke test
    still required for attribution behavior.
- Remaining required for CPA update: rebuild plugin `.so` + shim,
  android/arm64 compile, smoke test (not possible locally on Termux;
  CI pending). `router-android/.cpa-src/` is ignored and regenerated
  by `scripts/prepare-cpa.sh`.

## 2. Router model fetch and token accounting

Worktree changes in `crates/aragent-android/src/router/sse/usage.rs`,
`crates/aragent-android/src/router/sse.rs`,
`android/agent-app/src/main/kotlin/dev/aragent/agent/
{RouterSessionController.kt,AgentChatViewModel.kt,
ProtocolEventDecoder.kt}` plus tests. Scope:

- Model-list refresh (manual + background poll) with bounded retry
  while the router catalog is not ready, preserving a previously
  loaded model list/selection on empty/failed refreshes; retry job
  is generation-fenced and cancelled on router stop/invalidate.
- Token usage normalization from SSE/Responses payloads: first-positive
  output/reasoning handling; cache-read/cache-write/cache-creation
  subtraction from input to avoid double counting; Responses
  `input_tokens_details` detection including `cache_creation_tokens`;
  accumulator merge compatibility; context percentage recomputed
  from snapshot and `applyModelOptions`; context update published on
  session open.

**Review status (`RevRouterFresh`): CHANGES — both P2 findings
addressed in worktree; independent re-review pending:**

1. `AgentChatViewModel.kt:1583-1590` (`start()`): fixed — empty-success
   result now schedules the bounded retry without calling
   `applyModelOptions(emptyList())`, so a lagging reconnect no longer
   wipes a previously loaded model list/selection or publishes
   `NO_MODELS_ERROR` prematurely. Non-empty results apply normally.
2. `RouterSessionController.kt` (`modelGeneration`): fixed — model
   retry now uses its own generation, bumped only on
   `invalidate()`/`startRouter()`/`stopRouter()`; `openProviders()` and
   `closeProviders()` still fence router status polling via
   `routerGeneration` but no longer cancel the model retry.
   `scheduleModelRefreshRetry()` guards `connected` (late
   `routerStartSettled` after disconnect does not start a loop).
   `RouterSessionControllerTest` updated: provider navigation keeps
   retry alive, `invalidate()` cancels + clears loading, and
   exhaustion with preloaded models preserves selection instead of
   surfacing `NO_MODELS_ERROR`.

Non-blocking nits from `RevRouterFresh` were also addressed in the
worktree: manual `refreshModels()` now supersedes a live retry and
owns `modelsLoading`; `scheduleModelRefreshRetry()` is ignored while
a manual fetch is active; `cancelModelRetry()` does not clear a
manual job's loading flag; `scheduleModelRefreshRetry()` returns
early when disconnected. Tests updated: exact attempt bound (12),
preloaded-model exhaustion preserves selection, disconnected guard,
post-fetch generation fence, and manual-refresh loading ownership.

PASS 1 compile/API reported clean; PASS 2 usage math reported
correct; ktlint on touched Kotlin files exit 0, `git diff --check`
exit 0. Still not run locally: cargo test/clippy, Gradle unit tests,
detekt, Go build/tidy; `rustfmt --check` on touched Rust files ran
(`usage.rs` clean; `sse.rs` has pre-existing diffs, new test lines
clean). Next: independent re-review of the fixed delta, CI, and
commit/push (review-before-push gate still requires an APPROVE verdict
for the exact range).

## 3. Additional scout evidence (upstream diff detail)

Method caveat from the scout (`~/tmp/scout-cpa-update-2026-12-27.md`):
no shell was available, so claims come from direct read/grep of clean
v8.1.17 / v8.1.38 / patched trees (patch-hunk context lines
byte-identical, patched tree contains post-hunk results) — **not** a
performed `patch --dry-run` or build. Exact commands for the main agent
are in the tmp report §6.

- Go directive identical (`go 1.26.10`); the only `go.mod` change is
  moego alpha.5 → alpha.6, used only inside CPA (`pluginabi`,
  `model_registry` imports) — router-android/plugin do not import it
  (scout-time: `router-android/go.mod` still pinned alpha.5 `// indirect`
  against a `replace => ./.cpa-src` at alpha.6, so a tidy is required
  for reproducibility).
- Pluginhost v1 seam byte-identical: `pluginClient`/`pluginLoader`
  (`abi.go:11-19`), `hostCallbackInstance`, shadow-load helpers
  (`acquireShadowPluginLoad`/`…FallbackLoad`/`shadowPluginBaseDir` —
  the exact functions `loader_android.go` calls) retained. The new v2
  binary wire's native loader is build-tagged
  `windows || (cgo && (linux||darwin||freebsd))` — true for
  `GOOS=android` (android implies the `linux` tag), which failed the
  Android pluginhost build until `fef1e586` added `&& !android` to
  the tag in `0001`; the pure-Go v2 files compile unused (new compile
  surface only).
- `pluginapi` additions are additive `Capabilities` SessionBinding*
  opt-ins; every type the plugin uses is identical old↔new (`ModelInfo`,
  `ThinkingSupport`, `ProviderExecutor`, `AuthProvider`,
  `ModelProvider`, `ModelRegistrar`, `QuotaProvider`,
  `ExecutorRequest`, `ExecutorStreamChunk`).
- Registry nuance: `ThinkingSupport` gained `Modes []string`
  (`json:"modes,omitempty"`, registry `:157-158`) but pluginapi
  `ThinkingSupport` has no `Modes` in either version; `UnmarshalJSON`
  dropped the `support_configuration_update` aux field. Codex catalog
  `input_modalities` growth feeds only the `client_version` codex
  branch, not the OpenAI handler.
- Config: every key router-android touches (`Port`, `Host`,
  `RemoteManagement.*`, `Pprof.Enable`, `TLS.Enable`,
  `Discovery.Enabled`, `RequestRetry`, `AuthDir`, `LoggingToFile`,
  `Plugins.*`, `LogsMaxTotalSizeMB`) is present in v8.1.38 with unchanged
  type; `config.example.yaml` grew 93.9KB → 97.8KB (new keys not
  enumerated). Management: `docs/management-api-v8.md` grew, but
  router-android only prefix-proxies `/v0/management/` and injects the
  secret — no per-endpoint coupling; `api-key-usage` handler is not new.
- Usage internals moved (new `upstream_usage_test.go`;
  `stream_bridge.go`/`handlers.go` grew) — executor usage attribution
  may change; covered by the smoke test required in §1.
