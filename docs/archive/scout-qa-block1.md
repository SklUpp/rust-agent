---
title: "Scout report (verbatim): QA Block 1 evalgate/verification/roster-probe/security"
kind: archive
status: superseded
superseded_by: "docs/status/qa-eval-architecture-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the QA/eval architecture audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report - QA Block 1 (verbatim, agent ScoutQaBlock1)

Source: read-only scout output, 2026-12-29. Synthesized:
`docs/status/qa-eval-architecture-audit-2026-12-29.md` (pending Blocks 2-3).

# Testing / verification / eval-gate / model-probing — read-only evidence

Prefixes: `blyzer:~/tmp/omp2-blyzer/`, `src:~/tmp/omp2-src/`, `agent:~/rust-agent/` (HEAD baseline per assignment; worktree not relied on). LOCs measured per file below.

## omp2-src parity — headline

- `src:crates/observability/src/metrics.rs` present, **365 LOC**, identical LOC to blyzer (same header/instruments) → **parity**.
- `src:crates/{evalgate,verification,roster-probe,security,ci,ci-delegated}/src/lib.rs` → **NOT FOUND** (glob skipped-missing; blyzer-only crates). No equivalents under other names found in `src:crates/` listing.

---

## 1. evalgate (`blyzer:crates/evalgate/`, pure gate, ADR 0061)

**Structure/LOC:** `src/lib.rs:33`, `gate.rs:990`, `rows.rs:247`, `split.rs:133`, `stats.rs:135`, `digest.rs:204`, `prng.rs:27` (crate src ≈1,769 LOC); `tests/evalgate.rs:683` + golden vectors (`tests/golden/ratchet-c308970263.json`, `generate.ts`). Deps (`Cargo.toml:12-15`): `omp-core, serde, serde_json, thiserror` only. Crate is pure: `lib.rs:9-11` "no I/O, no clock, no randomness of its own. Caller supplies seed, rows, priced cost"; rules port OMPv1 `ratchet.ts@c308970263` (`lib.rs:13-14`), pinned bit-for-bit by golden tests (`tests/evalgate.rs:1,22-23 GOLDEN`).

**Public API:** re-exports (`lib.rs:22-33`): `FlowState, Goal, Stop, Round, Best, Decision, Reason, GateOutcome, GateError, PlanError, Variant, Warning, Progress, DEFAULT_PLATEAU`; `Row, CaseMeans, paired`; `Split, split_cases, DEFAULT_TEST_FRACTION, MIN_SPLIT_CASES`; `Verdict, Direction, PairedDelta, SplitSummary, mean_and_half, paired_delta, t_critical, T_CRITICAL[30], NORMAL_CRITICAL=1.96`; `Mulberry32`; `files_digest, plan_digest, FileEntry, PlanInput, PriceOverride`. Host side (outside crate): `driver/src/evalgate_host.rs:1925`, `driver/src/evalgate_store.rs:799`.

**Task format (no-LLM deterministic rows):** runner rows from `results.jsonl`/`errors.jsonl` (`rows.rs:14-24 Row{prompt_id, rep, truncated, metrics:Vec<(Str,f64)>}`; `Row::parse(value,&Value, cost_usd:Option<f64>) rows.rs:54`). Every numeric top-level field except `rep`/`cost_usd` is a metric; `grade` bool/number → `score`, object → per-key metrics; `status=="truncated"` excludes grade (`rows.rs:47-52,74-107`). `CaseMeans::from_rows rows.rs:172` averages reps per case.

**Split / anti-overfit:** `split_cases(cases:(id,tag), test_fraction, seed) split.rs:73`; stratified by primary tag, Fisher-Yates via `Mulberry32` (`prng.rs:14,20`), JS UTF-16 order (`split.rs:100-105`); `DEFAULT_TEST_FRACTION=0.4 split.rs:12`, `MIN_SPLIT_CASES=4 split.rs:14`; frozen after baseline (`gate.rs:632-636,638-653 baseline_gated→SplitError::Frozen`). Holdout isolation enforced in gate, not worktree: any trace `<id>_rep<k>.json` for a test case → `GateError::TestTrace gate.rs:468-471,803-810`; unprovable names → `UnverifiableTrace gate.rs:814` (`trace_case gate.rs:975-985` rejects path separators).

**Worktree isolation/reset:** **NOT FOUND in evalgate crate** (pure, no I/O). Host-side substitute: state stored outside project tree/sandbox, keyed by SHA-256 of canonical project path + flow name (`evalgate_store.rs:3-9,209-257 validate_flow_name/flow_dir/project_key`); per-round snapshots in store-owned `rounds/` (`evalgate_store.rs:319-358 snapshot_round/load_round_snapshot`, `StoreError::SnapshotTampered:105` — "later edits to workspace results file do not reach it").

**Anti-test-edit protection:** digests bind approvals to exact bytes (`digest.rs:1-6,32 files_digest` length-framed SHA-256, order-independent; `digest.rs:115 plan_digest` canonical plan incl. prices); host stages `inputs|grader|plan` frozen after approval (`evalgate_host.rs:913` stale status, `:723-761 stage_digest/files_stage_read/plan_stage_digest`, test "frozen inputs cannot be re-approved" `:1718`); model cannot supply verdicts — `Request`/`GoalArgs`/`StopArgs`/`PriceArgs` all `deny_unknown_fields` (`evalgate_host.rs:382,443,455,464`), approval evidenced only by user answer journaled via `AskRoute` to the host-issued question (`:7-12,541ff`); runner-written `cost_usd` ignored, host reprices rows (`rows.rs:50-52`; `evalgate_host.rs score_lines/row_cost/usage_cost`).

**Graders / verdicts:** no LLM judge in crate — grader = caller-supplied numeric metrics against `Goal{target, direction, hold:guardrails, directions} gate.rs:189-270`. Verdicts: `Decision::{Baseline,Keep,Revert,Rerun} gate.rs:106-115`; `Reason::{Baseline,ErroredOnlyRerun,GuardrailRegressed,TargetRegressed,Keep,OverfitSuspect,TestUpTrainFlat,NoChangeOutsideNoise}` (`gate.rs:119-139`, decision map `:143-153`); `Verdict::{Up,Down,Flat} stats.rs:43`. Literal `Pass/Fail/Unverified` → **NOT FOUND** (mapping: Keep≈Pass, Revert≈Fail, Rerun≈inconclusive/unverified).

**pass@k / pass^k:** **NOT FOUND** anywhere in evalgate/verification/roster-probe/probe.rs (grep `pass@|pass^` empty). Mechanism present instead: reps-per-case means + paired noise-aware deltas.

**Statistics / thresholds:** `mean_and_half stats.rs:90` = mean ± `t(n-1)·sqrt(var/n)` (sample var, slice-order sums); `paired_delta stats.rs:116`: Up iff oriented gain−half>0, Down iff gain+half<0 else Flat; `paused() rows.rs:225-245` over cases both sides measured. Keep iff target **Up on train AND test** and no guardrail Down (`gate.rs:936-949` precedence: GuardrailRegressed > TargetRegressed > Keep > OverfitSuspect(train-only→Revert) > TestUpTrainFlat(→Rerun) > NoChange). Release/climb caps: `DEFAULT_PLATEAU=3 gate.rs:16`, `Stop::new(plateau>=2, rounds:Option<NonZeroU32>) gate.rs:278-296`, `MIN_MEASURED=2 gate.rs:20` (guardrail with <2 measured cases → `UnmeasuredGuardrail/UnpairedGuardrail` errors, never silent-pass `gate.rs:857-868,921-932`); `reps` ma…

**Cost/token/step accounting:** cost is a first-class metric: `COST_METRIC="cost_usd" gate.rs:18`, always appended in `Goal::metrics() gate.rs:259-270`; host prices model+judge usage per row (`evalgate_host.rs row_cost`), non-finite → `RowError::NonFiniteCost rows.rs:110-113`. Token/step accounting **NOT in evalgate** (see §5 metrics). `Direction::default_for`: `cost_usd`/`latency_s` lower-better, else higher (`stats.rs:17,31-38`).

**Failure taxonomy:** `GateError gate.rs:430-560` (NoGoal/NoReps/NoSplit/OutOfSequence/DuplicateSlot/Incomplete/BaselineErrored/TestTrace/UnverifiableTrace/NoTargetMetric/UnmeasuredGuardrail/NoBest/MissingReference/UnpairedGuardrail — refused round records nothing); `PlanError gate.rs:189ff` (HoldIncludesTarget/ZeroReps/RepsShrink/PlateauTooSmall/ZeroRounds); `RowError rows.rs:27` (MissingPromptId/NonFiniteCost/InvalidRep); `SplitError split.rs:43` (incl. Frozen). Rerun-of-last-variant replaces round in place (`gate.rs:690-710`).

> **Portability:** pure core (`FlowState::gate gate.rs:691`, `split_cases`, `paired_delta`) ports trivially to rust-agent — needs only `serde/thiserror`-equivalent + a `Str`/hash shim; host store/host-approval layer is the larger lift (needs owner-data dir + ask-journal analog).

## 2. verification (`blyzer:crates/verification/`, 100+40 LOC)

Stub. `src/lib.rs:13-68`: `VerificationIR{id, context_id, verified:bool, checks:HashMap<String,bool>}`, `new/add_check/finalize/is_verified`; `finalize: verified = checks.values().all()` — **vacuously true with zero checks** (`lib.rs:34-36`). `VerificationManager{Arc<RwLock<HashMap>>}` with `register/get/verify_all/count_verified` (`lib.rs:45-68`). `src/ir.rs:7-20 CheckResult{passed,failed(name,reason)}` is **orphaned — no `mod ir` in lib.rs** (grep empty), so not even compiled. Deps: `anyhow, serde, tokio(full)`.

Absent (NOT FOUND): static/dynamic scope split, proof-of-work, criteria binding to git tree/diff, syntax/build checks, failure behavior beyond `all()` — no `Command`, no git, no tree hash anywhere in crate. README claims "Independence record / Readiness review" (`README.md`) — unimplemented.

> **Portability:** nothing to port; shape (`id+context_id+checks→verified`) is reusable only as a DTO; real binding (tree/diff hash, check commands) must be built new in rust-agent.

## 3. roster-probe (`blyzer:crates/roster-probe/`, 94 LOC) — NOT model probing

Presence-proof tool: `NAME="roster_probe" lib.rs:17`, `register_probe(registry)->Result<(),RegistryError> lib.rs:69-94` registers hidden `Tool` with empty `Params{}` (`lib.rs:22`), empty `Payload`, uninhabited `Update`, `call()` returns `futures::stream::empty()` (`lib.rs:41-55`), `Effects::empty(), Confinement::Host`. Depends on `omp-envd, omp-tools, omp-tool, omp-con, omp-ext` (Cargo.toml) — heaviest deps of the set. Test `tests/presence.rs:59LOC`: `compose_registry_contains_the_probe` asserts live identity after `SelectedRoster::production().with_extension(register_probe)` and that `builtin_tool_identities()` excludes it; README's exit proof is `git diff --stat ..HEAD -- crates/envd` must be empty.

Live-model-on-wire probing lives elsewhere: `blyzer:crates/ai/src/discovery/probe.rs:1634` — `DiscoveryProbe::probe_model(wire_model, &dyn DiscoveryHttpClient, CancellationToken) probe.rs:111` and `probe() probe.rs:154` over injected `DiscoveryHttpClient` trait (`probe.rs:57-63`, no cross-origin redirect with credentials); `ProbeHttpRequest{deadline} probe.rs:32-40` with secrets redacted in `Debug`. Capability evidence is metadata-only: `discovered_capabilities probe.rs:549-596` (vision modality, reasoning `Availability::Native(ReasoningCapabilities{VISIBLE})/Unsupported` from `supports_reasoning` evidence, Ollama `capabilities:["thinking","vision"]` test `probe.rs:1208,1237`); limits/pricing/cache-pricing fields (`cache_read_input_token_cost probe.rs:817-82…

Fake-transport harness (Chaos/Fake-SSE analog): `discovery/probe/characterization.rs:465` — `Recorded` fake `DiscoveryHttpClient` (`:23-42`) replays scripted routes, logs requests, snapshots full normalized rows + request sequence through public `probe/probe_model` (`:100,111`).

> **Portability:** roster-probe pattern (extension registers a no-op tool, absence from production identities asserted) ports conceptually to rust-agent's `ToolRegistry ports.rs:1292`/`Tool` trait `ports.rs:1113`, but the crate's omp-envd/omp-tools coupling does not; `DiscoveryProbe`'s injected-transport + deadline + secret-redaction shape ports to rust-agent provider probing, its capability-evidence mapping needs rust-agent's `ModelInfo domain.rs:1350` (has `reasoning:Option<bool>:1364`, `thinking_levels:1370`, `cost.cache_read/cache_write:1414-1416` docking fields already).

## 4. security (`blyzer:crates/security/`, 97+43 LOC)

Stub. `src/lib.rs:13-60`: `AcpArgVector{command,args,allowed}`, `AcpGate{allowed_commands,allowed_args: Arc<RwLock<HashSet<String>>>}`, `allows(): command∈set && (args empty-set || all args∈set)` (`lib.rs:53-62`). `src/gate.rs:8-22 ValidationResult{allowed,reason}` + `validate_vector` — **also orphaned** (no `mod gate` in lib.rs). Tests cover only known/unknown command + exact arg match (`lib.rs:64-96`). Deps: `anyhow, serde, tokio(full)`.

NOT FOUND in this crate: prompt/command **injection** tests, sandbox escape, path traversal/`../`/symlink escape, policy-bypass fuzzing, secret-leak scanning (no such tests or harnesses present). Real adjacent protections live outside: evalgate store path validation (`evalgate_store.rs:364 ensure_relative`, `:433 files_stage_read` no symlink follow into dirs), `ci/src/route.rs` userinfo rejection (`route.rs:3-6 MAX_URL_LEN=4096` etc.), roster-probe `Confinement::Host`.

> **Portability:** `AcpGate` allowlist is trivially portable but near-zero value; rust-agent already has policy machinery (`policy.rs:434 ToolPolicy`, `hooks.rs:394 before_tool_call`) — port only the exact-match `command+args` gate idea if a provider-command allowlist is needed.

## 5. ci / ci-delegated / observability-metrics

**ci (`blyzer:crates/ci/` ≈1,660 LOC: lib54 error195 host152 op135 provider135 route523 run384 status82):** pure contract, no I/O (`lib.rs:19-21`). `CiHost` trait (`host.rs:25`, unboxed futures), `CiOp::{Status,Artifacts,LogStream,Cancel,RerunFailed,RerunJob,Trigger,PlayManual}` with `mutates()` fixed in contract so adapters can't relabel writes (`op.rs:58-98`, pinned in doctest `lib.rs:12-33`), `Capabilities::allows` ceiling (`provider.rs:42ff`), `route(url)->CiRoute` rejecting userinfo (`route.rs:3-6`), `CiStatus::is_terminal status.rs:55`. No test/command execution of its own — it's a pipeline-status contract.

**ci-delegated (≈378 LOC: lib49 router231 gate76 error22):** `Delegated<H,G>` one-pointer router (`router.rs:37-58`); writes gated only after registered-capability check (`adapter_for router.rs:96-110`: `!allows→NotCapable`, `mutates&&!permit→NotApproved {op,provider}`); `ApprovalGate::{PermitAll,DenyAll,GateFn} gate.rs:17-76` — gate receives router-selected op, cannot reclassify (`gate.rs:3-6`). Case-insensitive ASCII host registry (`router.rs:80-95 resolve`).

**observability metrics only (`blyzer/src:crates/observability/src/metrics.rs:365`, parity in src):** 9 OTel instruments (`metrics.rs:48-59`: token-usage histogram, `chat.cost.estimated_usd`, runs, steps, chat calls/duration, tool calls/duration, errors); `record_chat_usage(event:&ChatUsageMetric{provider,model,usage{input,output,total,cached_input,cache_write,reasoning_output},usage_accuracy,cost_usd} metrics.rs:127-168)` (positive-only buckets) and `record_run(summary:&RunSummary{step_count, chats.by_stop_reason, tools.by_name{ok,error,skipped,blocked,timeout,aborted}, errors.by_type}, coverage) metrics.rs:171-221`. This is the token/cost/step accounting evalgate lacks.

> **Portability:** ci-delegated's capabilities-ceiling→approval-gate ordering and `mutates()`-in-contract pattern port directly onto rust-agent tool/policy hooks; metrics instrument set maps 1:1 onto rust-agent `ModelUsage domain.rs:1471-1480` (input/output/cache_read/cache_write tokens) — add reasoning-output bucket + positive-only recording.

## rust-agent current state (docking)

Grep `evalgate|VerificationIR|roster_probe|probe_model|pass@k|paired_delta` in `agent:crates/` → **no matches**; none of these mechanisms exist yet. Docking points: `domain.rs:1350 ModelInfo`, `:1408 ModelCost`, `:1420 ModelRequest{tools, thinking_level, max_output_tokens`, `:1471 ModelUsage`; `ports.rs:1113 Tool`, `:1292 ToolRegistry`; `hooks.rs:111 BeforeModelCall`, `:394 before_tool_call`; `policy.rs:434 ToolPolicy`; only command execution analog is `aragent-android/src/eval_kernel/kernel.rs:182 Command::new` (no cargo/build verification harness found).

**Suggested order:** (1) evalgate pure core + host-priced `cost_usd` rows (deterministic, golden-testable, no LLM); (2) verification rebuilt properly on top — bind `VerificationIR` checks to git tree/diff digest + phase-1 write_tree OID work, fix vacuous-true `finalize`; (3) Fake-transport probe characterization (`Recorded` client) before any live-model probe; (4) roster-extension presence test pattern for new tools.

Note: scout output's own long lines (evalgate stats/cost paragraphs, roster-probe capability paragraph) were delivery-truncated in places; facts above are verbatim as delivered, truncation points marked with `…` where the raw agent output was cut.
