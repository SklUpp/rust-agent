---
title: "CPA v8.1.38 update and router token/model refresh work (2026-12-27)"
kind: status
status: active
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
  - **No patch content changes required**; all 6 patch hunks sit on
    unchanged upstream context. `pluginhost` v2 binary wire is
    additive and is build-tagged out on `GOOS=android`; ABI version
    remains 1; SchemaVersion is 12 → 16 (additive opt-ins).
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
