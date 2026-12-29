---
title: "Scout report (verbatim): QA Block 2 deterministic harnesses fake providers chaos"
kind: archive
status: superseded
superseded_by: "docs/status/qa-eval-architecture-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the QA/eval architecture audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report - QA Block 2 (verbatim, agent ScoutQaBlock2)

Source: read-only scout output, 2026-12-29. Synthesized:
`docs/status/qa-eval-architecture-audit-2026-12-29.md`.

**Short forms.** `src:` = `~/tmp/omp2-src`; `blyzer:` = `~/tmp/omp2-blyzer`; `ra:` = `~/rust-agent`. LOC = total file lines observed. **Donor rule:** shared mechanism → prefer `src` (smaller or identical); blyzer-unique → `blyzer`.

## 1. No-LLM deterministic multi-turn harness (fake/scripted gateway + fake SSE)

| Mechanism | Evidence | Donor |
|---|---|---|
| `ScriptedInference`: queue `VecDeque<Vec<ChatEvent>>`, records every `ChatRequest`, `pop_front().expect("one script per inference request")` | `src:crates/agent/tests/support/mod.rs:309-385` (struct `:309`, `chat` ~`:330`); helpers `streaming/text_script/empty_script/tool_script` `:343-385`; file **385 LOC**. Blyzer copy **434 LOC** (adds `empty_request()` for watcher tests `:412-434`) | **`src`** (385 < 434) |
| Same primitive, minimal copy for e2e joined spine | `src:crates/e2e/src/support/scripted.rs:18-58` (**58 LOC**), `scripted_stream` wraps `Started(ResponseMeta{scripted/e2e})` | `src` — cleanest template, but lacks `tool_script` helpers |
| Per-file failure doubles implementing the same `Inference` trait | `src:crates/agent/tests/failure.rs:41` `HandshakeFailure` (err before stream), `:66` `MidStreamFailure` (Started+TextDelta then Err), `:92` `HarmonyFailure` (typed `RecoveryRecord` in receipt); **396 LOC** | `src` |
| Multi-turn usage: sequential scripts drive tool rounds, steering, subagent settle | `src:crates/agent/tests/turn.rs:430` `tool_call_round_settles…second_inference`, `:673` steering, `:900` settled subagent job; **1228 LOC** vs blyzer **1755 LOC** | **`src`** |
| Fake SSE at wire level: `CassetteTransport`/`CassetteAttempt{status,headers,body:CassetteBodyAction,frames,terminal}` where `terminal = Complete \| Disconnect \| Stall \| Error(Box<Error>)`; `CassetteReplayDriver::from_capture` rebuilds attempts from real captured SSE | `src:crates/ai/src/transport/cassette.rs:56-84` (enums/struct), `:266` `CassetteTransport`, `:369` `Service` impl; **1270 LOC, byte-identical LOC in blyzer**; tests `src:crates/ai/src/transport/tests.rs` **1494 LOC** | `src` (equal size, earlier) |
| `NOT FOUND`: named *Chaos* / *FakeSse* / wiremock-style HTTP fake in either tree (grep over `crates/`) | — | CassetteTransport **is** the chaos/fake-SSE mechanism |

**Docking (ra):** `ra:crates/aragent-engine/src/ports.rs:1933` `ModelGateway::stream(ModelRequest, CancelSignal, DeltaCallback) -> ModelResponse` is the seam. Existing `ra:…/engine/tests.rs:484-510` `ScriptedModel` is a *response-only* queue — it ignores `on_delta`/cancel and has no error scripting (ad-hoc `EmitThenFail` at `:2367`). Port = upgrade that stub to scripted *delta sequences + terminal outcome* (Ok-response / Err / stall-then-ok), mirroring `ScriptedInference`. Raw `CassetteAttempt` frames only map if a test target sits below the gateway; at gateway level, collapse frames → outcome kinds.

## 2. `turn_loop` retries: 429/5xx, H2 reset, stall, break before/after first delta, truncated tools

OMP's loop is `Kernel::run_turn`; retry policy lives in the AI layer, not the kernel:

- **Pre-commit-only replay:** `src:crates/ai/src/layer/retry.rs:147-183` — `TransportRetryService` retries `SameRoute/SameRouteLimited` **only if `!error.committed`** and body evidence is `RetryDecision::Allow`; full-jitter backoff with `retry_after` as floor (`:186-200`). File **756 LOC, identical in blyzer**.
- **Break-after-first-delta test:** `retry.rs:735` `committed_transient_failure_is_never_replayed` — "only replay-safe before output becomes visible; once committed… surface instead of duplicating streamed output" (`:737-739`, asserts `calls==1`). **Break-before-delta:** `:592` `fail_then_success_retains_prior_attempt_once`, `:617` missing/one-shot body evidence suppresses retry. Supporting: jitter cap `:398`, context-overflow fail-fast `:557`.
- **429/5xx classification → `RetryAction`:** `src:crates/ai/src/codec/openai_chat.rs:2693-2721` (429→`RateLimited/SameRoute{30s}`, 5xx→`SameRoute`), `anthropic.rs:3157,3218`, `bedrock.rs:2403-2414`. `RetryAction`/`committed` flag: `src:crates/ai/src/error.rs:511,646`.
- **H2 reset + stall, only before commit:** `src:crates/ai/src/recovery/repetition.rs:594` `h2_reset_and_stalls_only_recover_before_commit` (`NGHTTP2_REFUSED_STREAM`→`Http2Reset`, no-event→`FirstEventStall`, committed→`None`); stall-at-wire via `CassetteTerminal::Stall` (`cassette.rs:66-68`).
- **Truncated tool calls:** `src:crates/ai/src/codec/anthropic.rs:2600,2634` `accepts_truncated_tool_delta` (EOF-accepted truncated tool delta), `:2629` `truncated_before_output`; test asserts `truncated.committed` at `:4769` on fixture `stream.truncated_tool.sse` (`:4761`). Rejection sentinel: `src:crates/ai/src/recovery/tools.rs:2071`.

**Donor:** `src` throughout (retry/repetition/cassette LOC identical in blyzer — take the earlier tree).

## 3. Repetition / loop guards

`src:crates/ai/src/recovery/repetition.rs` (**778 LOC, identical in blyzer**): `AttemptRepetitionGuard` `:157`, `CrossTurnLoopGuard` `:333`. Tests: `:610` `committed_loops_surface_and_gated_loops_may_retry` (Gated→`RetryEligible`, Committed→`SurfaceCommitted`), `:633` multi-unit cycle, `:648` long exact cycle across 23-byte deltas, `:675` `semantic_json_order_does_not_hide_cross_turn_loop`, `:690` intent-metadata exclusion. Wiring: `recover.rs:209-210,1454` + cross-turn integration `src:crates/ai/src/session/mod.rs:81`; exact-cycle integration test `recover.rs:1445`.

**Donor:** `src` (equal). Port note: ra has no equivalent guard module found in `turn_loop.rs` — this is new-mechanism port, tested at guard-unit level, no gateway fake needed.

## 4. Conformance / invariant suites

- **AI conformance:** `src:crates/ai/tests/conformance.rs` (**1278 LOC**; blyzer 1283 — take `src`): cassette real-decoder replay `:688`, first-frame failure evidence `:733`, immutable session forks `:543`, quota rotation `:1063`, single-flight auth refresh `:1114`, stale-plan rejection `:1151`.
- **Appendix A (rewind/fork/compaction-adjacent laws):** `src:crates/session/tests/appendix_a.rs` (**206 LOC, identical in blyzer**): `checkpoint_survives_to_fork:48`, `plan_mode_restriction_is_gone_after_rewind:67`, `turn_counter_is_derived_after_rewind:83`, `dynamically_registered_tool_roster_is_rederived_per_branch:96`, `save_from_abandoned_branch_never_returns:113`, `live_and_restored_state_read_the_same_entries:189`. Plus `rewind.rs` (**244 LOC**) and `replay_law.rs` (**670 LOC**).
- **Compaction:** `src:crates/agent/tests/compaction.rs` (**697 LOC**), local `FakeInference:32`, threshold/hook/manual cases `:182-654`.
- **BandHash / prefix stability:** `src:crates/e2e/tests/p5_prefix_stability.rs` (**93 LOC**): `:54` volatile change preserves Frozen/Stable/Dynamic band hashes, `:79` dynamic change preserves Frozen/Stable — this *is* the double-render determinism pattern (render twice, compare `[BandHash;4]`, `src:crates/agent/src/prompt/slots.rs:16`). Corroborated by `prompt_golden.rs:505-525` (volatile band only changes). `prefix_stable_bytes` exists only as telemetry: `src:crates/observability/src/firehose.rs:163,760` — **no standalone gate test found** beyond P5.
- **Parallel + steer + cancel:** `turn.rs:624` concurrent independent calls, `:523` scoped abort labels siblings in call order, `:741` cancellation settles streamed call with synthetic result, `:848` interrupt journals no false completion; `cancel.rs` **78 LOC**; e2e `p2_cancel_matrix.rs` **117 LOC** (`src`).
- **Subagents:** `turn.rs:900` settled background job delivered as follow-up turn; **blyzer-unique** `crates/agent/tests/delegated.rs` (**1310 LOC**, own `Scripted:199` executor fake) — hung-process kill `:958`, cancel-kills-ignoring-cli `:1070`, drop-kills-session `:1128`.
- **WireRoster latch (blyzer-unique):** `blyzer:crates/agent/src/roster.rs:103-179` (**278 LOC**) latches roster on first request per session (ADR 0024), re-lowered per caps key; denial checks `dispatch.rs:1503`. Tests: `blyzer:crates/agent/tests/runtime_flags.rs:419` `session_tool_withholding_is_latched_at_the_first_request`, `roster_restrictions.rs:409` per-request snapshot (**613 LOC**). **Absent in `src` → donor: `blyzer` only.**
- **`ContinuityLost`:** mechanism at `src:crates/envd/src/mcp/mod.rs:521,537` (enum `:849`). **No dedicated conformance test found** in agent/ai/session suites searched.
- **Blyzer-unique stream coalescing:** `blyzer:crates/agent/tests/stream_coalescing.rs` (**249 LOC**): burst deltas commit as one append `:54`, silent-window commit `:209` — paired with `src/directors/stream_rules.rs` proptests (below).

## 5. Property / fuzz / crash-recovery / leak tests

- **proptest present** (`src:Cargo.toml:186` `proptest = "1.11.0"`): journal torn-tail law `src:crates/journal/tests/journal.rs:38-72` (**208 LOC**; truncates at *every byte offset*, asserts recovered prefix + `recovered_tail_bytes`), `journal/tests/sse.rs:5-30`, core round-trips (`core/src/cow_bytes.rs:1632`, `tests/{encoding,hex,base_n}.rs`). **Blyzer-unique additions:** stream-rules proptests `blyzer:crates/agent/src/directors/stream_rules.rs:1775,1836`, envd admission `:1711`.
- **Fuzz targets: NOT FOUND** in either tree — no `fuzz/` dirs, no `fuzz_target!`/`cargo-fuzz` config (glob + grep). Port proptest, not fuzz.
- **Torn-write:** journal proptest above + `scan` tolerates torn tail without truncating (`journal/tests/journal.rs:183-208`); `src:crates/journal/src/lib.rs:164-185` `torn_len` recovery. Crash-resume e2e: `src:crates/e2e/tests/p6_crash_resume.rs` (**415 LOC**): real process, `killpg(SIGKILL):344`, asserts committed prefix survives / no invented completion `:359,389`.
- **Lock/race:** `journal/tests/journal.rs:169` `second_writer_is_refused_while_the_first_is_open` (typed `JournalError::Locked`), `:152` cross-process refusal via ignored subprocess helper `:141`; lock lifts on drop.
- **Process-leak guard:** `src:crates/e2e/src/support/process.rs:80-84` — `kill_on_drop(true)` + `process_group(0)`, `Drop` kills tree, `wait_process_group_dead` helper; **174 LOC** (blyzer 228 with extra `owned_groups.rs` — take `src`). **`setsid`** appears only in production spawn code (`src:crates/envd/src/docserver/dap_protocol.rs:177-180`, pre-exec + `kill_on_drop:171`), **not** in e2e harness (uses `process_group(0)`). **Explicit fd-count leak test (`/proc/self/fd`): NOT FOUND** in either tree.

## 6. Eval gate + live-model-on-wire (blyzer-unique)

- **Deterministic eval gate:** `blyzer:crates/evalgate/tests/evalgate.rs` (**683 LOC**) — pure-offline ratchet pinned to upstream golden vectors `ratchet-c308970263.json`: mulberry32 vectors `:248`, seeded split determinism `:263`, bit-identical results across runs `:664`. No LLM in the loop. Donor: `blyzer` only (crate absent in `src`).
- **Live-wire decoding (offline fixtures):** `fixtures/llm-oracle/` consumed by `transport_framing.rs` (SSE/NDJSON/Connect/WebSocket/Bedrock bins) and `vendor_schema_drift.rs:60` in both trees.
- **Live network test:** `blyzer:crates/ai/tests/tiny_artifact_live.rs` (**122 LOC**) — `#[ignore]` + `LIVE_TINY_MODEL_TESTS=1` gate (`:55-61`), downloads 229 MB, verifies length+SHA-256. This is artifact-fetch proof, **not chat inference**; a gated live-chat probe is **NOT FOUND** in either tree.

## Donor summary

| Mechanism | Compact donor |
|---|---|
| Scripted gateway, turn/failure/compaction tests, e2e process harness, journal torn/lock, P5, conformance | **`src`** |
| Retry layer, repetition guards, CassetteTransport | `src` = blyzer (identical LOC) — take `src` |
| WireRoster latch, delegated-executor suite, stream coalescing, evalgate, tiny-live | **`blyzer` only** |
| Fuzz targets, fd-leak test, live-chat probe, named Chaos fake | **NOT FOUND** in either — do not port; use proptest + cassette semantics |

**First port actions for ra:** (1) extend `ScriptedModel` (`engine/tests.rs:484`) with delta-scripts + terminal-error/stall outcomes keyed off `committed = first on_delta fired`; (2) unit-port `retry.rs` committed-gate table (429/5xx/H2/stall × before/after delta) against that fake; (3) port journal proptest torn-offset + second-writer-lock patterns to the session writer.
