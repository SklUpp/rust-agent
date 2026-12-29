---
title: "Scout report (verbatim): QA Block 3 omp-ts-latest live-eval RPC trajectory tests"
kind: archive
status: superseded
superseded_by: "docs/status/qa-eval-architecture-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the QA/eval architecture audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report - QA Block 3 (verbatim, agent ScoutQaBlock3)

Source: read-only scout output, 2026-12-29. Synthesized:
`docs/status/qa-eval-architecture-audit-2026-12-29.md` (pending Block 2).

# `omp-ts-latest` — Testing / Verification / Eval-Gate Mechanisms

**Scope searched:** `packages/coding-agent/test/**`, `packages/ai/src/providers/mock.ts`, `packages/coding-agent/src/modes/rpc/**`, `packages/coding-agent/src/task/**`, `packages/coding-agent/src/config/settings.ts`, `packages/coding-agent/src/session/session-tools.ts`, `scripts/ci-test-ts.ts`, `scripts/edit_benchmark_common.py`, `packages/typescript-edit-benchmark/**`, `sdk/{rust,go,python}/omp-rpc/**`, `.github/workflows/ci.yml`. LOC = total lines from reader footers.

## NOT FOUND (explicit absences)

| Mechanism | Evidence |
|---|---|
| VCR cassettes / record-replay HTTP fixtures | **NOT FOUND.** Grep `cassette\|VCR\|record.*replay` across `test/`, `src/`, `scripts/`, `docs/` → only hit is glyph name `packages/coding-agent/src/utils/nerd-font-glyphs.txt:4591` (`md-cassette`). No cassette files, no replay proxy. |
| Named "Chaos" / "FakeSSE" module | **NOT FOUND as named mechanism.** Chaos is emergent from `MockModel.delayMs/throw/stopReason` (below), not a chaos harness. |
| "Trajectory tests" as a named suite in coding-agent | **NOT FOUND.** Grep `trajectory` in coding-agent tests → only Antigravity/Devin proto/session-store hits (`packages/coding-agent/src/session/agy-session-store.ts:48,87`). Trajectory/regression coverage = the named regression files in §3. |
| Zero-agent / reference-check live-run gate | **NOT FOUND as a test gate.** Grep `zero-agent\|zero_agent\|reference.*check\|clean.*worktree` → no live-run gate; only release preflight (`scripts/release.ts:325`, §4) and session-listing "0-turn" comment (`packages/coding-agent/src/session/session-listing.ts:82`). |

---

## 1. RPC / NDJSON Headless Automation (`--mode rpc`)

**Server entry:** `omp-ts-latest/packages/coding-agent/src/modes/rpc/rpc-mode.ts:1-13` (3589 LOC) — "Headless operation with JSON stdin/stdout protocol… Commands: JSON objects with `type`… Extension UI requests are emitted, client responds with `extension_ui_response`." CLI guard: `packages/coding-agent/src/main.ts:353` (`--no-ui requires --mode rpc or --mode rpc-ui`).

**Wire conformance (deterministic drift gate):**
- `packages/coding-agent/test/rpc-wire/generated.test.ts:1-9` — asserts committed schema bundle + generated clients byte-equal a fresh `bun run gen:rpc` (`generateRpcArtifacts()` from `scripts/gen-rpc`).
- `packages/coding-agent/test/rpc-wire/conformance.types.ts:1-13,95-123` (319 LOC) — type-only `Outbound<Server,Wire>`/`Inbound` checks: every server key on wire, every wire-required key always sent, leaf/literal/enum fits; open unions pinned by discriminator set. Checked by `bun check`. **TS-locked mechanism** (see §6).

**No-LLM subprocess fixture (lifecycle without credentials):**
- `packages/coding-agent/test/fixtures/mock-rpc-agent.ts:1-10` (~210 LOC) — "stand-in for the coding-agent RPC mode. Emits the `ready` frame immediately, echoes each inbound command… without booting the full agent runtime (which requires provider credentials)." Env-driven failure injection: `MOCK_RPC_PID_FILE`, `MOCK_RPC_IGNORE_SIGTERM=1`, `MOCK_RPC_EXIT_BEFORE_READY` + `MOCK_RPC_EXIT_STDERR`, `MOCK_RPC_V2=1` protocol-v2 toggle.
- Consumed by `rpc-client.start.test.ts`, `rpc-client.restart.test.ts`, `rpc-frame.test.ts`, `rpc-malformed-input.test.ts`, `rpc-stdin-lock.test.ts` (in `test/` root listing).

**Real RPC dispatch + scripted model (steer/followUp/abort):**
- Fixture: `packages/coding-agent/test/fixtures/queued-message-rpc-agent.ts:16-86` — real `runRpcMode(session)` + real queues; only external model scripted via `createMockModel` (`packages/ai/src/providers/mock.ts:253`). First-call scripts keyed by `QUEUED_RPC_SCRIPT`: `hold` (streams `delayMs:600_000` until abort), `until-steer` (`live.wait(signal)` then answers without taking it), `internal-steer` (queues agent-attributed steer via `session.sendCustomMessage(...,{deliverAs:"steer"})`), `live-steer` (`(await live.claim(signal))?.accept()` — Codex `response.steer` emulation), `paused-job` (`AsyncJobManager` holds run open).
- Test: `packages/coding-agent/test/rpc-queued-message.test.ts:1-140` (593 LOC) — spawns fixture via `RpcClient({command:[execPath, fixture], env:{PI_CODING_AGENT_DIR, QUEUED_RPC_SCRIPT}})` (`:25-33`), waits `turn_start` past initial steering poll (`:40-58`), asserts: `followUp`/`steer` queueing, `removeQueuedMessage` validation + `{removed, images}` restore payload + transport-limit image drop (`fitRemoveQueuedMessageResponse`), `clear_context` while busy → `session_busy` leaving queued input intact (`:98-104`), settlement publish on clear with paused job (`:106-119`). In-process contract twin: `test/agent-session-queued-steer-delivery.test.ts:2-5,76-119` (steer at yield boundary must force next iteration; `pause` tool abort-while-waiting).

**Ask / approval roundtrips over RPC:**
- `packages/coding-agent/test/rpc-extension-ui.test.ts:1-143` (1085 LOC) — in-process dialog harness (`pendingRequests` map + `respond()` resolving `extension_ui_response`, `:20-42`); subprocess harness `spawnChild` with isolated `HOME/XDG_*/PI_CODING_AGENT_DIR/CI/PI_TEST_RUNTIME` env (`:51-73`); `spawnRuntime` writes a fixture importing real `createAgentSession`+`runRpcMode` with `globalThis.fetch = async()=>{throw}` offline guard (`:76-98`); `rpcClient` auto-answers `extension_ui_request` frames and correlates by `${type}:${id}` (`:113-143`). Covers `askDialog`, `form`, `select`, `input`, timeout→cancelled semantics.
- `packages/coding-agent/test/rpc-input-hooks.test.ts`, `rpc-btw.test.ts`, `rpc-goal.test.ts`, `rpc-plan.test.ts`, `rpc-host-tools.test.ts`, `rpc-host-uris.test.ts`, `rpc-fork.test.ts`, `rpc-progress-events.test.ts` (all under `test/`) — per-feature spawned-fixture tests (`test/fixtures/{btw,goal,fork,progress-events,input-hook}-rpc-agent.ts`).

## 2. Deterministic No-LLM Model & Fake SSE (the "Chaos/Fake SSE" substitute)

**Scripted OpenAI-compatible server (real `omp --mode rpc`, no real model):**
- `packages/coding-agent/test/rpc-wire/fake-openai-server.ts:1-23` (158 LOC) — doc contract: `bun test/rpc-wire/fake-openai-server.ts <agentDir>` listens on free loopback port, writes `<agentDir>/models.yml` declaring provider `fake` (`fake-model`, `auth:none`, `api:openai-completions`), prints `READY <port>`, serves until stdin closes. Start omp with `PI_CODING_AGENT_DIR=<agentDir> --model fake/fake-model`.
- Scripting by last message (`:26-148`): tool-result → `tool said: <text>`; `echo_host` → host-tool call (or `bash` fallback when mounted as command); `read_uri <url>` / `write_uri <url> [json]` / `run_command <line>` → tool calls; else `pong`. SSE path emits `data: {chat.completion.chunk}\n\n…data: [DONE]\n\n` (`content-type:text/event-stream`); non-stream returns full completion body. Fixed usage `{prompt_tokens:10, completion_tokens:5}`.
- Cross-language consumers (proof of portability): Rust `sdk/rust/omp-rpc/tests/smoke.rs:219-231,263-281` (spawns via `bun …/fake-openai-server.ts`, asserts `READY ` banner, `fake/fake-model`, host-tool + host-URI roundtrips, 1.2 MiB prompt echo); Go `sdk/go/omp-rpc/smoke_test.go:209,229,281` (same banner/model/host-tools assertions).

**In-process mock model (unit/integration determinism):**
- `packages/ai/src/providers/mock.ts:253` (541 LOC) — `createMockModel()` / `MockModel` / `streamMock` / `registerMockApi`. `MockResponse.delayMs` (`:110`), `throw`, `stopReason:"aborted"|"error"`, `usage`, `responseStatus/Headers`.
- `runMock` (`:307-455`): pulls handler per call (queue `responses[]` → `extras` → `fallback`, missing handler = `ValidationError` fail); `delayMs` sleeps abortably — abort during delay → terminal `aborted` error (`:360-367`); `throw` → terminal `error` (`:369-378`); emits `start → text/thinking/toolcall deltas → done|error` stream events with merged usage (`:395-455`); `sleep()` rejects on `AbortSignal` with reason preserved (`:520-541`). Recorded `model.calls[]` for assertions. This is the sole chaos/abort/delay mechanism — deterministic, no network, no wall-clock flakiness beyond explicit delays (tests use `delayMs:60_000` + abort, or `vi.useFakeTimers` + `helpers/fake-clock`).

## 3. Trajectory / Regression Tests

**Streaming-output truncation:** `packages/coding-agent/test/streaming-output.test.ts:1-123` (841 LOC) — imports `OutputSink/TailBuffer/truncateHead/truncateTail/truncate*Bytes` from `tools/streaming-output`; spill-to-tempfile sink (`spillingSink`, artifact read-back), throttled `onChunk` collection, UTF-8-boundary byte truncation cases (`a😀b`@4B→`b`), env save/restore in `afterEach` (`PI_FORCE_IMAGE_PROTOCOL` etc.). Pure-function + sink — highly portable.

**Task/subagents — salvage on cancel + Semaphore:**
- Salvage contract: `packages/coding-agent/test/task/task-guards.test.ts:11-25` (299 LOC) — "A cancelled/aborted child that produced no completed output salvages its last assistant text into a `[cancelled after N req, …]` summary instead of '(no output)'." Impl: `packages/coding-agent/src/task/executor.ts:1719` (`captureSalvage`/`lastAssistantSalvageText` on monitor), `:3666-3715` (`finalizeRunResult`: when `done.aborted||signal.aborted||runtimeLimitExceeded` and no raw output, synthesizes `[cancelled after ${requests} req, ${tokens} tok — last activity: "${snippet}"]`); executor impl 6809 LOC total. Model-facing hint template: `src/task/structured-subagent.ts:39,1050` (`salvaged-child-hint.md`).
- Merge-failure salvage: `packages/coding-agent/test/task/failed-child-artifact.test.ts:1-34,68-115` (165 LOC) — child exits 0 + writes artifact, isolation merge throws (`.git` removed) → parent still gets `exitCode:0`, `outputPath`, `agent://<id>` resolvable artifact; two-child call errors only if a child failed this way.
- Semaphore: `packages/coding-agent/src/task/parallel.ts:140-230` — counting semaphore, `max<=0` = unbounded; `acquire(signal)` removes aborted waiter from queue (no slot leak, `:161-185`); `resize(max)` admits queued waiters / drains in-flight without replacing instance (`:203-215`). Spawn wiring: `src/task/index.ts:855,859-860,1118-1128` (`#getSpawnSemaphore()` resizes shared instance); per-provider: `src/task/provider-concurrency.ts:52,63` (`getProviderSemaphore`, map of `Semaphore`s). Tests spy on `Semaphore.prototype.acquire/release` in `test/task/task-spawn.test.ts:103,551`.

**TTSR repeat-mode:** `packages/coding-agent/test/ttsr-repeat-mode.test.ts:1-147` (147 LOC) — `TtsrManager({repeatMode,repeatGap})` + per-rule frontmatter override via `buildRuleFromMarkdown` (`:10-22`); fired-pattern assertions `1111` (always) / `1000` (once) / `1001` (after-gap:3) over 4 probe turns (`:98-109`); coordinator harness streams `message_update` deltas in agent-loop order and asserts the retry scheduled by its own interrupt is never re-interrupted (`:112-147`, both `retryTaskFirst` orderings). Impl: `src/session/ttsr-coordinator.ts`, `src/export/ttsr.ts`.

**Approval per-segment:** `packages/coding-agent/test/tools/approval.test.ts:712-830` (1086 LOC) — "opts into per-segment allows for literal `&&` chains, including quoted arguments" (`cmp … && rm -f …` allowed only under compound opt-in, `:712-724`); env-assignment allowlist per segment (`GOWORK`/`CARGO_TARGET_DIR` allowed, `LD_PRELOAD` denied — `:766-795`); unmatched-segment fallback to standalone policy (`:796-812`); ordered rules per segment, deny > prompt despite unmatched (`:820-830`). Impl: `src/tools/bash.ts:379-382,487-488,965,1044` (`segmentRule.approval` allow/deny/prompt resolution); dialog rendering `src/ui/overlays/panels/approval-dialog.tsx:110,140,524` (per-segment `✓/?` lines).

**Settings live-reload keep-last-good:** `packages/coding-agent/src/config/settings.ts:179-180` (`PersistedReloadMode = "strict"|"keep-last-good"`), `:1657-1665` (`startWatching()`: stat-poll `config.yml`+project+`--config` overlays through symlinks, debounced keep-last-good reload), `:1732` (`#reloadFromWatch` → `#exclusive("keep-last-good",…)`), `:1876-1901,1916` (`#reloadPersistedLayers`: per-layer `Promise.allSettled`, failed layer keeps previous values, quarantined-global handling), `:1989-2010` (`#keepReadableValues`: per-key last-good when on-disk value unreadable by this build, preserving prompt cache). Tests: `test/config/settings-reload.test.ts:146,161` (malformed global/project layer moved aside → last-good values live, flush recreates merged file…

**KV-cache stability (`session-tools.ts`):** `packages/coding-agent/src/session/session-tools.ts:141-147` (3671 LOC) — `goal` tool declared standby-only because declaring mid-session "re-writes Anthropic's cached prompt (issue #19826)"; `:175-183` host contract `forcedSeq()`/`headFoldAllowed(modelKey,foldedAtSeq)` (fold allowed only cold/no-reply/forced) + `onHeadFolded` clears inherited cache key when bytes changed; `:278` resumed-transcript warm head retained. Test: `packages/coding-agent/test/agent-session-tool-rebuild-skip.test.ts:38-40,131-203` (1303 LOC) — invariant: byte-identical MCP reconnect must not rebuild system prompt (rebuild stub counts calls; `cached` usage `{input:10,cacheWrite:100}` holds implicit head changes once a reply exists; asserts …

## 4. Live-Run Isolation & Eval/Bench Harnesses

**Runner-level env scrubbing + chunking:** `scripts/ci-test-ts.ts` — `SCRUBBED_ENV_PREFIXES=["AWS_","GOOGLE_CLOUD_","TERN_"]` + `SCRUBBED_ENV_NAMES` (`:611-627`); `buildChildEnv()` strips credentials/cloud/host-terminal vars + clears `GITHUB_ACTIONS` (`:717ff`); bucket classification (singleton/ui/runtime/native by path+content markers), timing-history balanced chunking, per-chunk watchdog + stuck-process snapshot, Bun-crash retry (max 3, excl. SIGKILL/OOM), shared parallelism budget, junit timing parse, `SLOW_TEST_SECONDS=5` warnings. Modes: `all|local|local-ts|workspace|native|coding-agent-{singleton,ui,runtime,native,heavy}`.

**Fixture-repo preparation:** `test/task/failed-child-artifact.test.ts:28-34` (`git init -q`, seed `README.md`, commit with `-c user.email=t@t`); real isolation lifecycle `packages/coding-agent/src/task/isolation-runner.ts:11-20,154-156,502` (1037 LOC) — `prepareIsolationContext` (resolve git root once) → `runIsolatedSubprocess` (COW worktree, baseline capture) → `mergeIsolatedChanges` (apply-back / branch rescue `rescueTaskBranch` keeps branch with commits past `baseSha`).

**Live-model bench (real models on RPC wire):** `scripts/edit_benchmark_common.py:630-833,844-956` (956 LOC) — `MODELS` = OpenRouter live list (`:33-41`); per-model workspace `tempdir/<variant>-benchmark-<ts>/<model_slug>` (`:851-865`), `test.rs` seeded with `INITIAL_CONTENT`; `RpcClient(executable, model, cwd=workspace, env, tools, no_skills/no_rules/no_session, startup_timeout=30, request_timeout=120)` (`:755-769`); turn loop: prompt→`wait_for_idle`, timeout→`abort()`+sleep+retry, file reset to `INITIAL_CONTENT` on retry (`:793-800`), success = exact `EXPECTED_CONTENT` match, token stats via `get_session_stats()`. `asyncio.to_thread` per model (parallel). Summarizer: `scripts/eval-bench-runs.ts:1-40` parses markdown bench reports → table/md/csv/json. In-pr…

**Clean-worktree gate (release only):** `scripts/release.ts:325-332` (592 LOC) — `git status --porcelain` must be empty + branch must be `main`, else exit before touching files.

**Spawn isolation pattern (reused everywhere):** temp `HOME`/`XDG_*/PI_CODING_AGENT_DIR`, `PI_TEST_RUNTIME=1` (no OS keychain), `TempDir.createSync`/`removeWithRetries` teardown — e.g. `test/rpc-extension-ui.test.ts:51-73`, `test/streaming-output.test.ts:30-41`, Rust smoke `sdk/rust/omp-rpc/tests/smoke.rs:214-231,180-197` (temp agent dir per-PID, `PI_CODING_AGENT_DIR`+`PI_EDIT_VARIANT=sloppy`, drop-client → process-group-empty within 3s assertion, `remove_dir_all`).

## 5. CI Wiring

- `package.json:74-110` (188 LOC): `test` → `bun scripts/ci-test-ts.ts local`; `ci:test:ts` → `… all`; per-bucket `ci:test:coding-agent:{singleton,ui,runtime,native,heavy}`, `ci:test:ts:{workspace,native}`, `ci:test:smoke` (`--version && --help && stats --help && --smoke-test`), `test:py` → `pytest sdk/python/omp-rpc/tests`.
- `.github/workflows/ci.yml:104-110` (1533 LOC): `OMP_TEST_TIMEOUT:"120"` per-test ceiling; jobs at `:600-722`: `test_coding_agent_native` (sharded `OMP_TEST_SHARD` matrix 1/3 on PRs), `test_workspace`, `test_coding_agent_singleton` (serial, global-state), `test_ts_native`, `test_coding_agent_ui` (concurrency 2), `test_coding_agent_runtime`, `test_smoke`, `install_methods` — all gated on `native_addons` success, sequential within job (parallelism across jobs).

## 6. Portability to Rust/Android (`rust-agent`)

**Directly portable (protocol/algorithm level):**
- Fake OpenAI SSE server contract (`fake-openai-server.ts`): scripted replies keyed by last message, `READY <port>` banner, `models.yml` provider injection, stdin-close lifecycle. Already consumed from Rust — port as a `tokio`/std loopback stub in `rust-agent` test support; no TS dependency.
- `MockModel` abstraction (`mock.ts:253`): handler queue + fallback, abortable `delayMs`, `throw`→error event, `stopReason`, recorded calls, usage merge. Rust equivalent: `MockStreamFn` trait/struct in engine tests — `rust-agent` already has analogous scripted transports (`crates/aragent-engine/src/engine/tests.rs`).
- NDJSON RPC subprocess lifecycle: `ready` frame, id-correlated `response`/`prompt_result`, `extension_ui_request/response` roundtrip, stdin-close teardown, process-group reap (`smoke.rs:180-197`). Docking points already present: `crates/aragent-engine/src/queue.rs:72,137-142` (steer/followUp enqueue + journal-on-deliver), `turn_loop.rs:485,780,836` (`absorb_steers` forces next model call), `session_actor.rs:704-753` (mid-turn steer drop/journal) — the TS queue invariants (§1) map 1:1 onto new Rust RPC-seam tests.
- Semaphore-with-abortable-queue + in-place `resize` (`parallel.ts:140-230`): portable; note `tokio::sync::Semaphore` lacks resize and waiter-removal — must implement (or use permit-count + condvar); resize must preserve waiter identity/order in Rust impl.
- Salvage-on-cancel (`executor.ts:3666-3715` + `failed-child-artifact`): capture last assistant text → synthesized summary + `<id>.md` artifact + `agent://` resolvability. Portable pattern; Rust task executor needs the capture hook.
- Settings keep-last-good (`settings.ts:1876-2010`): per-layer settle → trial-validate → commit, per-key readable-value retention. Pure algorithm, portable to Rust config reload (Android: `SharedPreferences`/file watch via polling `stat`).
- Streaming-output truncation/spill (`streaming-output.test.ts`): pure byte/line/UTF-8 functions + spill sink — portable to `pi-*` crates.
- Env scrubbing + per-run temp `HOME`/agent-dir + fixture `git init` seed (`ci-test-ts.ts:611`, `failed-child-artifact:28`): portable harness hygiene; on Android use app-private `filesDir` + `$PREFIX/tmp` equivalents, never `/tmp` assumptions.
- Approval per-segment logic (`bash.ts:379ff`, `approval.test.ts:712ff`): algorithm portable, but shell-family quirks (pwsh/cmd legacy fallback, quoted `&&`) need Rust parser parity tests; test cases themselves are portable fixtures.

**TS/Bun-locked (reimplement, don't port literally):**
- `rpc-wire/conformance.types.ts` type-level drift detection and `gen:rpc` artifact equality — Rust needs serde-schema golden files + generated DTO compile checks instead (`sdk/rust/omp-rpc` already does protocol-v2 assert in smoke).
- Bun test runner machinery in `ci-test-ts.ts` (bun junit, GC knobs `BUN_JSC_*`, crash-retry on Bun GC faults, `Bun.serve/spawn/$`) — concepts (chunking, watchdog, env scrub) portable; implementation is Bun-specific. Rust equivalent: `nextest` + existing `.config/nextest.toml`.
- `createMockModel` handler signature `(context, options.liveSteering)` — live-steer claim semantics tie to pi-ai provider options; Rust side needs its own steer-claim seam if live-steering providers are supported.
- TTSR coordinator/manager and session-tools cache-fold logic are wired to `pi-agent-core` event shapes and Anthropic prompt-cache breakpoints (`session-tools.ts:175-183,278`) — invariants portable (don't rebuild prompt on byte-identical tool catalog), code not.
- In-process benchmark client (`in-process-client.ts`) bypasses RPC entirely via `AgentSession` — TS-only; Rust bench should go through the real NDJSON seam (as `edit_benchmark_common.py` does) to test the wire.
- `Settings.isolated()` global-singleton test isolation, `TempDir`/`removeWithRetries` from `@oh-my-pi/pi-utils`, fake-timer helpers — replace with Rust tempdir + explicit env construction.

**Suggested rust-agent docking order:** (1) fake-SSE stub + NDJSON smoke mirroring `smoke.rs` against `aragent-engine` queue/turn_loop semantics; (2) `MockModel`-style scripted stream in engine tests incl. abort-during-delay; (3) salvage-on-cancel + artifact resolvability tests; (4) keep-last-good settings reload; (5) env-scrubbed chunked runner via nextest.

Note: scout output's own long lines (settings-reload paragraph, KV-cache paragraph, live-bench paragraph) were delivery-truncated in places; facts above are verbatim as delivered, truncation points marked with `…` where the raw agent output was cut.
