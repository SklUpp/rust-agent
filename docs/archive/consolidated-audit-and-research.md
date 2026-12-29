---
title: "Consolidated audit and research handoff (2026-12-25)"
kind: archive
status: superseded
date: 2026-12-25
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "decisions D1-D4 extracted to decisions and D2/D3 briefs; forward plan is the unified plan"
domain: cross-platform
---

# Consolidated audit and research handoff
> **SUPERSEDED (2026-12-27, archived):** decisions D1/D2/D3/D4 extracted to `docs/decisions/architecture-decisions.md` and the D2/D3 briefs; execution recorded in `docs/archive/deferred-implementation-plan.md` (for which §10 below was the authoritative input); forward plan is `docs/status/unified-continuation-plan.md`. §3 is a 2026-12-25 historical snapshot. Do not use as current state.


User decisions (2026-12-25, final correction):
- **D1 legacy:** **B+** — extract `:core:router-bridge` from agent-app
  canonical sources, rewrite `RouterClient` from `MainLooper + Thread.sleep`
  to `HandlerThread` (`quitSafely()` in `unbind()`) + `CompletableDeferred`,
  move `aragent_py_launcher.c`/CI staging paths, delete `build-aragent-lib`,
  keep `RouterJni` keep-rules. Frozen legacy does **not** block
  `:core:ui`/`:core:chat-ui` cleanup. Later mine useful legacy pieces.
- **D4 unknown fields:** **strict v1** — `#[serde(deny_unknown_fields)]` on
  all `*Params` + envelope, close remaining tool schemas (`additionalProperties:false`;
  at decision time 8/13 were open; current registry has 14 tools, all closed
  and covered by `tools/mod.rs` tests), remove default `Tool::validate -> Ok(())`,
  list accepted keys in errors, add registry test; never copy OMP
  drop-and-proceed.
- **D2 eval magics (2026-12-26):** **A final** — full Deny on Android at
  host policy and runner dispatch (`!cmd`, `%%bash`, `%%writefile`, `%pip`,
  `%run`, `%load`), explicit `bash` hint reachable on host deny,
  token-aware `_magic_line_indices`, tabular rules; no approval modes.
- **D3 `read.offset` (2026-12-26):** **C final** — compatibility bridge in
  active contour (frozen pi-agent untouched): strictly 1-based, `0` is an
  error, negative without limit means tail, inline selectors
  (`path:N`, `path:N-M`, `path:N-`, `path:-N`), selector/args conflicts
  error; schema/MemoryWorkspace/ToolPresentation/prelude synchronized.
- **C1c/C1d/C1b-2 decisions (2026-12-26):** C1c canonical path + strict
  root allowlist, default/empty create stores canonical header, old
  `"default"` open rejected, backend-only, bounded 3–4 bundle LRU cache,
  close-then-fail. C1d `reasoning_effort`+`max_completion_tokens` only
  when Some, bounded trimmed non-empty ≤64 `Option<String>` without
  control chars, provider 400 non-retry verified, per-prompt fields
  copied to steer/queue, legacy `btw` excluded. `similar` edge approved
  as separate C1b-2b package with goldens.
- **Old sessions:** no backward compatibility required; bump journal header
  version without migrators. Remove `replayTimeline`, bare-array fallback in
  `parseEventBatch`, `corrupt: Option<bool>`, heavy
  `salvage_journal`/`heal_header_file` (keep only torn-tail recovery), and
  double `EvalBackendId` parsing.
- **Growth points:** do not cut `prelude.py`; split into `prelude_core.py`
  (always loaded) + `prelude_bridge.py` (only when `PI_TOOL_BRIDGE_URL` is
  present). Keep `EvalLanguage` (for `qjs`), `ChatTimelineItem.BashResult`,
  shared `:core:ui` primitives, and `pi-shell::minimizer` behind its Cargo
  feature.
- **Process/gates:** Gate 0 + light validation + reviewer gate; no full
  local gradle builds/test suites; light checks allowed: `git diff --check`,
  `rustfmt --check`, limited-thread `cargo check`/`clippy` (`-j1`,
  `CARGO_BUILD_JOBS=1`) and `rust-analyzer`, `ktlint`, `detekt`, `py_compile`;
  scouts deliver two research passes; review exact range before push; new
  dependencies require explicit approval (`pi-ast` and `similar` already
  exist in workspace).

Single entry point for the planner: current-batch review and security audit,
double-pass OMP TS research for open decisions, legacy split-brain audit, and
the deferred global research backlog. English work artifact; chat reports are
in Russian.

## 1. Inputs and verification status

- **Current batch review (`RevDeferredBatch1`):** APPROVE for the 58-file
  working-tree batch after PASS 1 (compile/API) and PASS 2 (behavior/edges)
  fixes. Commits pushed on `main`: `f9626330f5` (engine),
  `058727dea8` (pi-shell), `7269cef38c` (aragent-android),
  `583bc56ce6` (Android UI), `f590c2a211` (docs).
- **Wave A/B follow-up (2026-12-25):** A2 `41abe62b`, A4 `135a974e`, A6
  `5b724aec`/`3adfceac`/`78456e91`, A3 `26bc6df4`/`b1cd1745`, A7
  `e7f2b302`/`348b5742`/`fc2f80f7`, L8 `84589c6a`/`42803c9a`, L11a
  `7b881a78`, C1a Kotlin `5d59f7f2`/`fdca5863`, CI lint
  `cecc7ba6`/`967a04d7`/`86a0dd3e`; reviewer verdicts A0/A3/A7/L8/CI
  APPROVE, L11a/C1a Kotlin APPROVE-WITH-NITS, B1 `687d4fc3` and L10a
  `70fa3d5a` APPROVE-WITH-NITS, SSE test fix `2aa2022f` APPROVE, L10a
  compile fix `5d5685dc` APPROVE. Pushed batch `fdca5863` failed one
  host test (`51816560080`), fixed `2aa2022f`; `008b561d` failed
  Android compile (`ToolPresentation.kt:80`), fixed `5d5685dc`.
  Exact-SHA `5d5685dc`: Aragent CI `51818832610` success, Android APK
  `51818832613` success; APK verified at
  `~/apk/agent-5d5685dc/agent-app-release.apk` (54,733,542 B, sha256
  `a6530a959f6febab6d6f4fac6b6f481801eb08f619815a8fc0909acaef817412`).
  Next C1a Rust P1 + L9a now approved locally and ready to push:
  C1a `4e8f6c29` (`RevWaveC1aRust` APPROVE), L9a
  `85acf16a`/`69fdac0b`/`3fddddd6` (`RevWaveCL9a` APPROVE-WITH-NITS,
  formatter binary-unit P1 + locale tests fixed); exact-SHA `fb7d0838`:
  Aragent CI `51822719423` success (fmt/clippy included), Android APK
  `51822719413` success, APK verified `~/apk/agent-fb7d0838/`
  (54,736,350 B, sha256
  `cdc0b013ec30b199144c7c825e75946387d0dc274983675cbb8f44e242391ffd`).
  L9b `56637637` (`RevWaveCL9b` APPROVE) pushed in `83f7addd`:
  Aragent CI `51824098674`, Android APK `51824098709`, docs-lint
  `51824098654` all success.
  C1b-1 `4f31493b`/`6d921196`/`776e194c` (`RevWaveC1b1` APPROVE after P0
  manual `ToolPolicy::Clone` snapshot, unused re-export/KDoc trim):
  `PolicyConfig { default, overrides }` under `RwLock`, unknown-tool Deny
  preserved; `Todo*` → `todo.rs`, `StagedAstEdit*` → `tools/ast_edit.rs`,
  `ToolProgressBuffer` engine-local, dead `ToolContext` fields removed;
  `HistoryEntry { seq, parent_seq, message }`; single
  `SESSION_HEADER_VERSION = 2` (v1 display-only/rejected); `lib.rs` modules
  `pub(crate)`. Residual: `ModelRequest.messages` stays materialized
  `Cow<[Message]>` per step (deferred conversion). L10b Slice A
  `a509e167`/`7dbb6484` (`RevWaveCL10b` APPROVE after icon-mapping test
  coverage): pure `ToolRendererRegistry` drives card/digest/context
  classification with generic fallback, exact lowercase lookup and
  preserved `xd://`/uppercase; content synthesis and legacy `feature/chat`
  untouched. Two-pass C1c/C1d scouts re-surveyed at `776e194c`; decisions
  approved 2026-12-26 and recorded in deferred plan/decision briefs
  (D2=A final, D3=C final). Exact-SHA `7cf35f6b`
  (C1b-1 + L10b + docs): Aragent CI `51826045879` success, Android APK
  `51826045909` success, docs-lint `51826045865` success; APK
  `~/apk/agent-7cf35f6b/agent-app-release.apk` 54,737,514 B, sha256
  `d2c217809219002ee67ddf311c35edaa864027c68bd1731f581dae493e4df42f`
  (sidecar matched; native libs + `python314.zip` present).
  Pushed and verified through `8e36be0b`: C1c
  `ec7ba5f6`/`76521891` (`RevWaveC1cWorkspace` APPROVE after unclosed trait
  brace fix; canonical path + strict allowlist, canonical header on create,
  legacy `"default"` rejected on open, bounded 4-bundle LRU, bundle actor
  wiring, backend-only); C1b-2b similar diff `abacbb53`/`85362732`/
  `9e8d257b` (`RevWaveC1b2Similar` APPROVE-WITH-NITS, fixed lock edge and
  comment; bounded Myers with golden tests); D2 final tabular rules
  `8a2125ec` (`RevWaveD2Final` APPROVE; identical Rust/Python tables, hint
  and token-aware behavior preserved); C1d ModelSeams `ca4527dc`
  (`RevWaveC1dSeams` APPROVE-WITH-NITS: complete_oneshot, typed prompt
  fields/validation/queue propagation, wire fields only when Some, 400
  non-retry, DTO regen; btw excluded); diff hunk ellipsis `ced693d5`/
  `3c861e24` (`RevWaveDiffEllipsis` APPROVE after fixes); journal
  durability `54a24a4f`/`8e36be0b` (`RevWaveJournalFlush` APPROVE-WITH-
  NITS→APPROVE: await Tokio AsyncWriteExt::flush so acknowledged appends
  are visible and errors roll back; fixes intermittent store tests).
  Intermediate CI failures (`517ced05`/`5f5579ba`/`3c861e24`) were the
  diff golden + fixture borrow and store test visibility; exact-SHA
  `8e36be0b`: Aragent CI `51913980432` success; Android APK
  `51913980479` success on attempt 2 (attempt 1 only known flaky
  `task_process_kill::sigkill_after_admission...`); APK verified
  54,801,098 B sha256
  `650c39931adf7300b50d7b68f538bd0eba43414bf57e1e02343dbdaae686d889`.
  Pushed and verified through `492f340d` (C1b-2a/C8/L11a/C4 + docs):
  Aragent CI `51916108447` success, Android APK `51916108458` success,
  docs-lint `51916108495` success; APK `~/apk/agent-492f340d/` verified
  (54,802,462 B, sha256
  `f44fa5fd8c300b6807917ca897947642de21d46733d5267de77398ec7754d916`,
  sidecar matched). Reviewed locally, next push: C6 `8fbea7c5`
  (`RevWaveC6` APPROVE: stripe shape moved to core.ui, unused tinted
  tokens removed, Router busy warning, exact token reads, legacy compat
  intact); C8 eval-kernel dead items `06e25083` (`RevWaveC8EvalDead`
  APPROVE: dead result fields/UnknownLanguage removed, KernelFrame kept,
  frozen pi-agent untouched); C2 Typed IPC `46661fb1` + fix `3b69663a`
  (`RevWaveC2` REQUEST-CHANGES→APPROVE after P0 zero-field object, P1
  test type args, P2 tolerant `TimelineItemListSerializer` skipping
  unknown snapshot rows + regression; residuals live-event→C3, legacy
  alias tolerance, silent skip). C3 thin ViewModel `369de2b1` + fixes
  `a471a60c`/`242c61b7` (`RevWaveC3` REQUEST-CHANGES→APPROVE-WITH-NITS:
  RouterSessionController/ProtocolEventDecoder/ChatStateReducer/
  TimelineProjector/ChatScrollPolicy extracted with public API parity;
  import + test-timestamp fixes; nits unused applyModels, log tag,
  device QA). Pushed batch 2026-12-26 (`822561b1`..`242c61b7`); later
  pushed green through `67afa32c` (CI `51965494154`, APK `51965494132`).
  Container planner `PlanChatContainers` implemented through `171dadd7`
  (see `chat-containers-unification.md` §2); remaining gaps/open
  questions are tracked there and in `deferred-implementation-plan.md`.
- **Gate 0 status:** closed at `443716d25db911ce93e9f0d581aea82e102c0a12`
  (Aragent CI `51802684050` success, Android APK `51802683994` success,
  APK verified `~/apk/agent-443716d2/`, 54,756,642 B, sha256
  `6b820da95d60acfe8122f8ca3ee30f8434d68c009b38858d6c2b1f577d4f5aa3`).
- **Validation policy update:** local formatter checks only Rust (`rustfmt
  --check` touched `.rs`) plus static checks; linters (`clippy`, `ktlint`,
  `detekt`, Android lint) run in CI (report-only rollout in `agent-ci.yml`).
- **Security audit (`SecurityAuditBatch`):** completed 2026-12-25; findings
  and fix status in §6. Findings 1/3 fixed (`38458edb`, `ad00b524`), finding
  2 accepted documented fail-closed residual.
- **Overflow follow-up:** committed `6ae3f62619` (read-only `session.status`)
  and `7f33e820b9` (UI resync/status probe); review APPROVE-WITH-NITS with
  Wave A residuals recorded in §6/§10.
- **Plan:** `docs/status/deferred-implementation-plan.md` authored by
  PlannerGlobalPlan and self-reviewed; corrections applied after two
  REQUEST-CHANGES passes; final verdict APPROVE.
- **Overflow non-blocking nits (Wave A):** bound probe RPC timeout while
  holding `sessionBusy`; return explicit active/match flag from engine for
  mismatch vs idle; tighten liveness to post-`applyEvents` accepted events.
- **OMP TS research (double pass each):** upstream
  `https://github.com/can1357/oh-my-pi` pinned at
  `3766207235cff9469925705895436938820722e6` (2026-12-25; historical
  audit pin; official `v19.8.14` tag is `b5d5c078…`, see
  `omp-hashline-reuse-decision.md`). Every scout
  independently re-fetched and re-verified its area in pass 2. Local
  `~/omp-work` is `8cff3d483ccfa4255595e89eed3664e3761f5422`,
  branch `feat/rust-agent-termux-bionic` (2026-12-09): **historical only**,
  older than current upstream; do not use it as current OMP behavior.
- **Legacy split-brain audit (`LegacyStackAudit`, double pass):** local
  modules, Gradle gating, CI paths, duplication; see §4.
- **Self-audit (`audit-code` checklist, parent):** supply-chain: no new
  packages; secrets: no secrets in diff (`git diff --check` clean, static
  grep); scope: edits confined to assigned packages; tests added for contract
  changes (todo target validation, bash cwd wrapper, grep diagnostics, ask
  bounds, bridge overflow markers, shell dead state, minimizer feature gate,
  table/scroll helpers, ViewModel overflow helpers); types/safety: typed
  contracts where practical, remaining stringly-typed debt is tracked in
  `review-registry.md`; SOLID: OCP/God-ViewModel items were addressed by
  C1b-1/C1b-2a/C3/C5/C6/C7 (see `deferred-implementation-plan.md`); residual
  stringly-typed/Compaction items remain open. No local cargo/gradle/kotlinc;
  CI is first compiler.

## 2. Decision brief for the user (options, pros/cons, recommendations)

### D1. Legacy Android stack — DECIDED: B+ (plus future useful extraction)

User choice: first option (B+), later extract useful parts from legacy; rely on
the external architecture proposal as direction. Evidence: legacy (`:app`,
`:core:native`, `:core:data`, `:feature:*`, 70 main
`.kt` files) is already gated behind `-PincludeLegacy=true`
(`android/settings.gradle.kts:27-41`); default build includes only
`:agent-app`, `:core:ui`, `:core:chat-ui`, `:core:router-ui`, `:core:json`.
No default-active module depends on a legacy-only module. Two active hazards:
(1) the five router-bridge files copied into `:agent-app` under
`dev.aragent.core.nativebridge` — `NativeLog`, `RouterIpc`, `RouterJni` are
identical, `RouterService` is near-identical, and `RouterClient` **diverged**
(`:agent-app` copy has `@Volatile closed` + `@Synchronized unbind` fixes that
legacy lacks); (2) `android/app/src/main/cpp/aragent_py_launcher.c` and
`android/app/src/main/jniLibs|assets` staging paths are still used by
`:agent-app` CI, and the `build-aragent-lib` job in `android-apk.yml:160-228`
is orphaned.

| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **A. Freeze legacy (status quo)** | Zero migration risk; legacy still builds on demand; matches prior user decision | 70 `.kt` files rot silently; duplicate FQCNs drift; shared `core/*` must stay legacy-compatible | Keep as posture |
| **B+ Freeze + extract router bridge, fix RouterClient, record compatibility rule** | Removes duplicate router bridge/FQCN hazard; rewrites canonical `RouterClient` away from `MainLooper + Thread.sleep + runBlocking` to `HandlerThread + CompletableDeferred`; moves C launcher/CI paths; deletes orphan job; explicitly records that frozen legacy does **not** block L9 cleanup of `core:ui/chat-ui` | Low-medium mechanical risk: preserve package/FQCN, canonical agent-app semantics, `RouterJni` keep-rule, verify legacy compile | **Recommended (B+)** |
| **C. Extract shared data layer (`:core:data`)** | One RPC/log/credentials layer | High risk: rewires deliberately independent app/protocol stack; days + device E2E | Not recommended |
| **D. Remove legacy entirely** | ~70 files and 6 modules gone; simpler CI | Drops `feature:projects`/`feature:sessions` (no agent-app replacement yet); parity/fallback loss | Blocked on product parity decision |

### D2. Eval shell magics on Android/Termux — APPROVED Option A (final, 2026-12-26)

User asked to work out the best option and provide a separate, more detailed
options brief (essence/goal + variants). **Decision record (2026-12-26):**
Option A approved; the deliberation and table below are a pre-decision
snapshot — see `docs/status/eval-magics-decision-brief.md` §6 for the final
record. Evidence: Android already hard-denies `!cmd`, `%%bash`, `%%writefile`, `%pip`,
`%run`, `%load` in both host `BashAwarePolicy` (`policy.rs`) and embedded
runner dispatch (runner raises); YOLO cannot override deny. Desktop/pi-agent
matches upstream whole-tool `exec` tier (`classify_tool` default Exec;
`bash.patterns` explicitly not applied to eval), no per-cell vet. Upstream
OMP has no sandbox; `!`/`%%bash`/`%pip`/`%run`/`%load`/`%%writefile` are live
under whole-tool `exec` approval, and upstream documents that `bash.patterns`
does not gate eval (#8838). Termux has `$PREFIX/bin/bash` but no `/bin/bash`;
pi-agent runner still hardcodes `/bin/bash`. Pass-2 narrowed recommendation:
host-side extraction of shell text from the lossy tokenizer is risky; keep
Deny for `%pip`, `%load`, `%run`, `%%writefile` for now; optionally downgrade
only `!cmd`/`%%bash` Deny→Ask (whole-cell approval) and enable runner
execution with `shutil.which`/`$PREFIX/bin/bash` bash resolution, plus port
upstream token-aware `_magic_line_indices` to fix both local raw-line
scanners (correctness, not bypass). Desktop policy needs no change; runner
snapshot lag is separate.

| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **A. Keep full Deny on Android + explicit model hint** | Fails closed; every shell action goes through vetted `bash` tool with `ContainedRoot`/`BashPolicy`; minimal risk; clear runner error tells model to use `bash` | Parity/compat: `%pip`/`%load` skill snippets error; inconsistent with Ask-approved `subprocess.*` | **Recommended** |
| **B. Scoped allow via whole-cell Ask for `!cmd`/`%%bash` only** | Removes worst inconsistency; reuses existing Ask tier; small 2-site change; fails closed in headless/deny | Opens a second shell entry on the fragile tokenizer; needs runner bash path fix and token-aware scanner before it is safe | Not now; revisit only with demand |
| **C. Full upstream parity** | Zero compat friction | Reopens #8838 class on Android; needs pip bootstrap/tree-kill + per-magic scanner; `/bin/bash`/Termux gap; larger attack surface | Not recommended |
| **D. Policy-translate all magics (`BashPolicy`)** | Upstream-compatible common cases; shell text vetted wherever it appears | Highest complexity/risk: lost quoting in host tokenizer, recursive `%load` scan + cwd in sync policy, `%pip` installer hardening | Defer until L2b research |

If A is chosen, still port upstream token-aware `_magic_line_indices` to both
local runners (removes false-positive corruption inside multiline strings;
correctness, not bypass) and keep explicit "use the bash tool instead" errors.

### D3. `read.offset` base — APPROVED Option C (final, 2026-12-26)

User asked to explain the essence/goal and provide options separately.
**Decision record (2026-12-26):** Option C approved; the deliberation and
table below are a pre-decision snapshot — see
`docs/status/read-offset-decision-brief.md` §6 for the final record. Evidence: upstream
OMP schema is path-only with inline 1-based selectors
(`packages/coding-agent/src/tools/read.ts:1004-1006`; `line-ranges.ts:17,23,29`
refuses `:0`); legacy `offset`/`limit` args are translated as **1-based**
(`read.ts:1098-1128`; `offset:0` refused; negative offset without limit =
tail; tests in `test/read-range-arguments.test.ts`). Local engine schema
declares `offset minimum:0` but production `workspace.rs:274-278` skips
`offset-1` (1-based; 0 = first line), while `MemoryWorkspace`
(`engine.rs:3092-3100`) skips `offset` (0-based). Local pi-agent schema is
path-only and **ignores** `offset/limit` silently (widens a ranged request to
whole-file head). Android UI/prelude assume 1-based.

| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **A. Keep current** | No change | pi-agent silently ignores ranges; schema/impl/test-double contradiction persists; upstream divergence | No |
| **B. Full upstream path-only schema** | Exact parity; one grammar | Breaking: engine schema consumers, UI `ToolPresentation`, prelude, host models emitting offset/limit must migrate; `offset:0` callers break | No for this release |
| **C. Compatibility bridge (active contour only)** | Upstream-observable semantics (1-based; refuse 0/non-integer; negative no-limit tail; refusal names selector); sync schema `ReadTool`, `MemoryWorkspace`, `ToolPresentation`; accept inline `path:10-20` selector as compatible alias; non-breaking for well-formed callers | `offset:0`-as-first-line callers now error (upstream-identical); leave frozen pi-agent out of scope | **Recommended (C, active engine/Android contour only)** |

### D4. Unknown-field strictness (`deny_unknown_fields`) — DECIDED: option 1 strict v1

User choice: strict v1. Evidence: upstream OMP ArkType wire schemas are closed
(`additionalProperties:false` via `closeDeclaredObjects`, `wire.ts:478-494`);
validation **drops** unknown fields on closed schemas and proceeds
(`validation.ts:1611-1621`), preserves unknown root fields on open schemas
(`:1695,1744`), with opt-in `keepUnknownRootKeys`/lenient tools
(`tool-arguments.ts:32-50`). Local engine tools already **reject** unknown
args (`ensure_only_keys`, all 13 tools at that time) but only 5/13 advertise
`additionalProperties:false` (historical snapshot; strict v1 landed in B1
for all 14 current tools, see `tools/mod.rs` tests); local pi-agent's path-only `read` has no arg
validation and silently ignores extras. Local `protocol.rs` v1 `*Params` are
**lenient** (no `deny_unknown_fields`), so `sessionId` typo on
`turn.cancel`/`queue.*` becomes `None` and targets the active session. The
engine protocol serves the in-process same-APK JNI bridge; no out-of-tree
client is evidenced (so v2 negotiation would be disproportionate).

| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **1. Strict v1 breaking** (`deny_unknown_fields` on all `*Params` + envelope; close all 13 tool schemas) | Kills silent typo→wrong-target bugs; advertised schema equals runtime; clean errors; matches tool-arg strictness | Any extra-field sender (none evidenced) breaks; no forward-compat for additive fields | **Recommended for protocol v1 + tool schemas** |
| **2. Stay lenient v1** | Additive evolution; matches upstream open-schema preserve | Silent misdirection on targeted methods; tool schemas lie for 8/13 tools | No |
| **3. v2 strict + lenient v1 parser** | Compat if external clients exist; clean end state | Two parsers; new negotiation plumbing in JNI bridge/Kotlin for same-APK lockstep protocol | Fallback only if external client appears |
| **4. Copy upstream drop-and-proceed tool repair** | Model retry tolerance | Silent data loss class upstream itself had to patch (#16317); dangerous for effectful tools | No |

Also recommended regardless: close the 8 missing tool schemas
(`additionalProperties:false`), remove/override the permissive default
`Tool::validate -> Ok(())` in `ports.rs:640-642`, list accepted keys in the
unknown-argument error (pi-agent `reject_unknown` pattern), and add a registry
test asserting every tool schema is closed and rejects unknown keys; do not
touch frozen pi-agent for this decision. **Implemented (B1 `687d4fc3`,
`RevWaveB1` APPROVE-WITH-NITS):** all 14 registry tools advertise closed
schemas and reject unknown keys; `apply_patch` added later (`58c0cef6`).

## 3. Current batch (historical snapshot 2026-12-25; later pushed through `67afa32c`)

Commits (local `main`, not yet pushed): `f9626330f5` engine, `058727dea8`
pi-shell, `7269cef38c` aragent-android runtime, `583bc56ce6` Android UI,
`f590c2a211` docs. Key resolved findings:

- Engine: rewind validation via shared `RewindTracker` (full journal rebuild,
  session reopen targets, seq 0 rejected); compaction guard no raw pointer,
  unconditional flag reset, actor-owned cooldown; sanitize no fabricated seqs;
  todo done/drop/rm require explicit target; bash cwd subshell wrapper;
  single-pass truncate; folds/diff/domain/context hardening; tool arg fixes
  (ask bounds, eval timeout/shell fallback, write nested, ast_edit depth-0,
  think/web_search shared concurrency); L3b test updates.
- pi-shell: cancel lost-wakeup/compare-exchange; policy quoted/wrapper/`/..`
  bypass fixes; shell env fallback gating; output buffer reuse; lowercase `x`
  dead state; minimizer feature-off const + fixture gate.
- aragent-android: non-blocking `ChannelSink` with counted overflow marker;
  shared `PendingGate`; approvals/ask emit outside lock; sanitized log sink;
  store temp/atomic fixes; eval magics hard-denied (host + runner); runner
  encoding/bash resolution/`_magic_who`; dead eval session/types trimmed;
  router SSE single parse path + TTL/invalidation for caches; web_search
  loopback/control-char hardening.
- Android UI: ModelPicker async prefs + `prefsLoaded` scroll gate; TableBlock
  expand affordance outside `SelectionContainer`; markdown heading/bullet
  fixes; footer click gating; Router WebView cleanup; edge-to-edge/service
  strings; regex hoisting/formatter cache; tool presentation grep/truncation.
- Fold batch (already pushed): `4025660b` + `6366c9ae`; CI green.
- **Overflow + read-only status RPC follow-up (review APPROVE-WITH-NITS,
  committed locally):** `6ae3f62619` adds `session.status` params + actor
  status command + handler/test; `7f33e820b9` adds Kotlin marker stripping,
  pending resync, idle/busy handling, `sessionBusy` serialization, in-flight
  turn RPC fence, stale-running bounded probe via `session.status`, reset
  paths and tests; `ProtocolDtos.kt` regenerated for `SessionStatusParams`.
  Non-blocking nits recorded for later: bound probe timeout, explicit
  active/match flag, post-`applyEvents` liveness predicate.
- **Security audit fixes (verified by SecurityAuditBatch, committed locally):**
  `crates/aragent-engine/src/domain.rs` escape-cost mismatch + regression
  test; `crates/aragent-android/src/eval_kernel/session.rs` test-only
  `retained_count` restored. Low control-event drop recorded as accepted
  fail-closed residual in §6 (Wave A priority/reserved-capacity follow-up).

## 4. Legacy stack audit (double pass, condensed)

- Gating and dependency graph confirmed: legacy 70 `.kt` files; no active
  dependency on legacy-only modules; legacy tests never run in CI.
- Pass 2 corrections: `RouterClient.kt` copies are **not** verbatim (agent-app
  has `closed`/`@Synchronized` fixes); `RouterService.kt` differs by a
  comment; `NativeLog`, `RouterIpc`, `RouterJni` identical.
- Canonical for extraction is the **agent-app** `RouterClient`, preserving
  package `dev.aragent.core.nativebridge`. New router library needs
  `RouterJni` keep-rule; legacy remainder keeps `AragentJni`/`FrameSink`.
  Delete agent-app copies in the same commit as dependency add.
- Must move `android/app/src/main/cpp/aragent_py_launcher.c` and update CI
  staging paths (`agent-ci.yml:321-322,442,461,469`,
  `android-apk.yml:292-293,413,432,438`); delete orphan
  `android-apk.yml:160-228` `build-aragent-lib`.
- `~/omp-work` is unrelated to the Android split-brain (only one comment and
  repo metadata references).

## 5. Deferred global research backlog

Recorded in `docs/archive/large-work-plan.md` §"Global research backlog":
before L4–L11 start, run a fresh scout pass against pinned upstream OMP TS
current commit + local code, record ADR/options, never reuse old reports.
Corrected dependency order from peer review (LLM/domain types before generated
DTOs; UI parser before design-system unification; L6 independent):

- **Wave A — forgotten system tails (small risk, high value):**
  trim remaining dead `eval_kernel/runners/prelude.py` code (verify what
  remains after `7269cef38c`), move `eval_kernel/kernel.rs` frame channel to
  bounded channel + correct reader/stderr_drain/sweeper teardown, move sync
  `std::fs` (`store::{create,delete,fork}`, `workspace::write_text`,
  `resolve_new_file`, `stage_runner`) to `spawn_blocking`, and close **L6**
  (typed `cwd` in Shell request; independent of L5).
- **Wave B — implement user decisions D1/D3/D4:**
  Rust package: D3 read offset/selector bridge + D4 protocol/tool strictness
  in one pass over `protocol.rs`, `read.rs`, `workspace.rs`, schemas/tests.
  Android/CI package: D1 **B+** router-bridge extraction with `RouterClient`
  rewrite (`HandlerThread + CompletableDeferred`), C launcher move, CI cleanup;
  record that frozen legacy does not block L9.
- **Wave C — large refactors (corrected graph):**
  **L5a** (domain.rs enums/newtypes, move todo/ast_edit out of ports.rs,
  clean ToolContext/PolicyConfig) → **L4** (typed `*Result`/event DTO
  codegen into `ProtocolDtos.kt`) → **L7** (extract RouterController and
  ProtocolEventDecoder from `AgentChatViewModel.kt`). UI side: **L8**
  (`@Immutable`, remove double `buildToolPresentation`, etc.) → **L10a**
  (replace hand-written `ToolJsonParser` with kotlinx.serialization) →
  **L9** (design-system unification, no legacy compatibility constraint) +
  **L10b** (tool presentation registry).
- **L11b legacy split-brain** depends on D1 and the §4 inventory; do not merge
  stacks before deciding, and do not delete legacy until projects/sessions
  parity is decided.

## 6. Independent security audit (`SecurityAuditBatch`)

Static review of the uncommitted batch trust boundaries completed 2026-12-25;
all audited areas below. Findings:

1. **Medium — availability regression in snapshot parcel-budget accounting
   (fixed, pending verification/commit).**
   `crates/aragent-engine/src/domain.rs` mixed exact serialized cost
   (`json_serialized_utf16_units`) with a raw-string delta helper
   (`json_string_utf16_units`) that charged generic controls
   `\u{8}`/`\u{c}` as 6 UTF-16 units although serde writes two-char `\b`/`\f`
   escapes (2 units). Halving a string could over-subtract 3x, saturate the
   tracked cost to 0, and skip phase (d) structural elision, leaving a
   >393,216-byte snapshot that can exceed Binder reply budget and make a
   session unopenable until journal repair. **Fix applied:** helper now maps
   `'\u{8}' | '\u{c}'` to 2 (docs updated); added assertions and regression
   test `snapshot_elision_bounds_control_char_mix` (mixed BS/quotes over
   budget → elide → `<= SNAPSHOT_PARCEL_BUDGET_BYTES`). Static check only; no
   local cargo.
2. **Low — bounded bridge channel drops interactive control events under
   backlog (accepted residual, deferred).**
   `crates/aragent-android/src/bridge.rs` `ChannelSink::emit` uses
   `try_send` and drops any event when the 1024-slot channel is full,
   including `ApprovalRequested`/`AskRequested`/`TurnFinished`. No bypass to
   Allow was found (fail-closed); dropped approval/ask leaves `PendingGate`
   pending until respond/background/cancel, and dropped `TurnFinished` is now
   covered by the `bridge.overflow` marker + UI resync/status probe.
   **Future fix:** reserve capacity/priority lane for control events or
   separate control emission from droppable deltas; record in Wave A.
3. **Compile regression — removed `SessionRegistry::retained_count` still
   referenced by tests (fixed, pending verification/commit).**
   `crates/aragent-android/src/eval_kernel/session.rs` had removed
   `retained_count` while `port.rs:515,522,561,562` tests still call it.
   **Fix applied:** restored `#[cfg(test)] pub fn retained_count(&self,
   owner: Option<&str>) -> usize` counting slots by `slot.key.owner`.

Audited areas with no findings:
- JNI/panic/log hygiene (`jni.rs`, `log.rs`, `store/blob.rs`).
- Approval/ask gates (`approval.rs`, `ask.rs`): fail-closed, no deadlock, no
  approval bypass.
- Eval kernel runner/prelude/policy and `tools/eval.rs`: shell/process/file
  magics disabled at dispatch and denied by policy; no path traversal in
  prelude changes; staging temp+rename.
- pi-shell policy/shell/process/cancel: wrapper/quoting/root hardening,
  `/proc` field indexing, cancel race; POSIX `$env` fallback.
- store journal/blob/meta: temp-name uniqueness/cleanup, synthetic-meta
  filtering.
- Router/SSE/web_search: typed streaming deserializers, bounded attachment
  cache, loopback-only URLs with strict TLS; no framing/SSRF bypass.
- Android Router/WebView/UI: WebView disposal, URL guard, regex/prefs changes
  introduce no WebView navigation/injection issue.

Status: findings 1 and 3 **CLOSED** after independent verification
(`SecurityAuditBatch` confirmed helper/test correctness and restored
`retained_count`; static only, no build). Finding 2 is an **accepted
documented residual** (fail-closed; future reserved/priority control-event
path in Wave A). Minor note: `bridge.rs` `parcel_cost` still counts BS/FF as
6 units (conservative overestimate; never breaks the Binder cap) — domain
helper comment now states this explicitly.

## 7. Remaining known items in review registry

`docs/status/review-registry.md` remains the full ledger. Structural/deferred
items not closed by the current batch are mainly L4–L11 (typed IPC/protocol
strictness, core boundary/OCP, typed cwd, God-ViewModel/UI logic, Compose
stability, design-system unification, tool presentation registry/JSON parser,
legacy split-brain). Explicitly **do not drop** these four earlier-audit tails
from Wave A / review ledger:

1. **Eval warm-start dead weight:** residual dead `prelude.py` parsed on every
   per-call eval (verify after `7269cef38c` trimmed 173 lines; remove what
   remains only if genuinely unused).
2. **Eval kernel lifecycle:** `mpsc::unbounded_channel` for frames (OOM risk);
   `reader`/`stderr_drain` not aborted in `shutdown()`; `ensure_sweeper` never
   stops on `dispose_all()`.
3. **Tokio worker blocking:** synchronous `std::fs` in `store::{create,delete,
   fork}`, `workspace::write_text`, `resolve_new_file`, and `stage_runner` on
   the 2-thread Tokio runtime; move to `spawn_blocking`/blocking executor.
4. **RouterClient deadlock/freeze:** `Handler(Looper.getMainLooper())` +
   `Thread.sleep(50)` + `runBlocking`; rewrite during D1 extraction (canonical
   agent-app copy) to `HandlerThread` + `CompletableDeferred`; legacy copy
   lacks `@Volatile closed`/`@Synchronized unbind()`.

Other follow-ups: overflow delta review findings above; `formatSessionTime`
cached `DateTimeFormatter`; table/scroll edge cases; web/SSE hardening
verification; pi-agent runner snapshot lag and `read` range bridge (if D3
active contour leaves frozen pi-agent untouched, document the residual
silent-ignore risk).

## 8. Planner handoff

Planner: consume this file together with
`docs/status/review-registry.md`, `docs/archive/large-work-plan.md`,
`docs/architecture/minimal-agent-router-implementation.md` §14, and verify
current `git log`/tree state. **§10 is authoritative for the latest
user-confirmed wave sequence, temporary baselines, and the six extension
seams; reconcile this section with §10 on any conflict.** Produce a sequenced
implementation plan with this order and gates:

- **Gate 0 (hard blocker, do not start L4–L11 before it passes):** resolve
  remaining §6 security audit verification (fixes applied); commit; push the
  local commits (`f9626330f5`, `058727dea8`, `7269cef38c`, `583bc56ce6`,
  `f590c2a211`, `6ae3f62619`, `7f33e820b9`, plus security fixes) and wait for
  green exact-SHA CI, Android APK build/download/verification, and §14
  recording. Five primary commits + follow-ups have not yet seen a compiler;
  treat as unverified until CI green.
- **Decisions already given:** D1 = **B+** (freeze + extract router bridge
  with fixed RouterClient; later mine useful legacy pieces; follow external
  architecture proposal direction); D4 = **strict v1** (protocol
  `deny_unknown_fields` + close advertised schemas + accepted-key errors).
  D2 (eval magics) and D3 (`read.offset`) were deferred at the time; both
  briefs were produced and **resolved 2026-12-26: D2=A final, D3=C final**
  (`eval-magics-decision-brief.md` §6, `read-offset-decision-brief.md` §6).
- **Wave A:** forgotten system tails (§5/§7), including control-event
  priority/reserved capacity residual from §6; plus independent L6 typed cwd.
- **Wave B:** Rust D4 strict-v1 package now (protocol deny_unknown_fields,
  closed tool schemas, accepted-key errors); D3 read offset only after its
  separate brief/decision. Android/CI D1 B+ package.
- **Wave C:** corrected refactor graph **L5a → L4 → L7**; UI **L8 → L10a →
  L9 + L10b**.
- Keep each package with explicit file ownership, light-validation rules
  (no local cargo/gradle/kotlinc), double-pass own diff, independent reviewer
  gate, exact-range approval, and `review-registry.md`/§14 updates; run a
  fresh scout pass (two-pass research) before each deferred stream.

## 9. External architecture proposal (unverified input for planner)

A second external agent proposed a broader target architecture; it saw only
~50-70% of the code (mostly Rust crates and Kotlin UI). **Treat every item as
a hypothesis to validate against the current tree; do not schedule a rewrite
blindly and do not add new dependencies/crates without user approval.**

Highlights:
- Keep the three-process Android topology (`:ui` agent-app, `:server`
  AgentService + JNI/Rust host, `:router` Go service) and extract only
  duplication: `:core:router-bridge` (canonical `RouterClient` on
  `HandlerThread + CompletableDeferred`), `aragent-protocol` crate with
  typed `*Params`/`*Result`/events/enums, and `:core:protocol` generated
  Kotlin DTOs.
- Rust: typed tool adapter (`TypedTool`/`TypedToolAdapter` with
  `serde(deny_unknown_fields)` + generated JSON Schema), `PolicyConfig`
  default+overrides, slimmer `ToolContext`, typed `ShellExecRequest { cwd }`,
  merge `history`/`history_seqs`, route fork/rewind/rename through the actor,
  `spawn_blocking` for sync FS, single-pass SSE, bounded eval-kernel channel +
  teardown, minimal Android prelude, `JsonlSessionWriter` direct serialize.
- UI: thin `AgentChatViewModel` + `RouterSessionController`,
  `ProtocolEventDecoder`, pure `ChatStateReducer`, `TimelineProjector`,
  `@Immutable` models, `ToolRendererRegistry`, unified AMOLED design system;
  finish `SimpleDateFormat`/formatter caching and remove dead legacy tokens
  from active screens.
- Proposed OSS swaps to evaluate (new dependency/license/size check required):
  tree-sitter-python via existing `pi-ast` for eval policy tokenizer;
  `similar`/`imara-diff` for LCS diff (`similar = "3.1.0"` already appears in
  workspace `Cargo.toml:314`, verify actual use); `tempfile`; `schemars`;
  `eventsource-stream`; `tracing`/`tracing-android`; `typeshare`/UniFFI;
  `kotlinx.collections.immutable`; `datastore-preferences`; `org.jetbrains:markdown`
  (or Coil 3 for remote images).

Parent spot-checks already contradict parts of the proposal:
- `PendingGate` and non-blocking `ChannelSink`/`bridge.overflow` are **already
  implemented** in this batch; don't re-plan them as greenfield.
- `prelude.py` was trimmed by 173 lines in `7269cef38c` but is still 560 lines
  (not yet a ~2 KB minimal prelude); exact dead code needs a fresh audit.
- `RouterClient` still has `Handler(Looper.getMainLooper())` and
  `Thread.sleep(50)` (confirmed in `agent-app/.../nativebridge/RouterClient.kt`);
  fix is valid.
- `pi-ast` is already a dependency of `aragent-android` with
  `android-grammars` (`crates/aragent-android/Cargo.toml`); `policy.rs` is
  still 1534 lines with its own Python tokenizer; AST migration needs an
  explicit capability/grammar-size check.
- `crates/aragent-protocol` does not exist yet; `protocol.rs` is inside
  `aragent-engine`; moving it is part of the Wave C L5a/L4 sequencing, not a
  prerequisite done elsewhere.
- `crates/pi-agent` is the frozen/desktop parity stack; do not let the
  proposal pull frozen legacy/desktop code into active refactors without a
  decision.
- The proposal's ordering (router bridge, FS off hot threads, prelude/minimizer,
  protocol/TypedTool/policy/cwd, OSS parser swaps, UI split) aligns with
  Waves A-C but **must be reconciled with §5 corrected graph**: L5a domain
  typing before L4 DTO generation, L8 before L9, and the hard Gate 0
  (security audit + current batch CI/APK) before any Wave A work.

## 10. User-confirmed plan corrections (2026-12-25)

This section supersedes conflicting wording above; planner must reconcile
its plan with these settled choices.

### 10.1 Wave sequence

- **Gate 0 (hard blocker):** push local commits, wait for green exact-SHA CI
  and APK build/download/verification, record §14. No Wave A/B/C before green.
- **Wave A — system tails/reliability:** finish `bridge.overflow` /
  `session.status` follow-ups (priority/reserved capacity for
  `ApprovalRequested`/`AskRequested`/`TurnFinished`, probe timeout, explicit
  active/match flag, liveness only for accepted events) and remove duplicate
  `bridge.rs#parcel_cost` in favor of the engine function; split `prelude.py`
  into `prelude_core.py` (~always loaded) + `prelude_bridge.py` (only with
  `PI_TOOL_BRIDGE_URL`) — do not delete it; bounded frame channel + teardown
  for `eval_kernel/kernel.rs` reader/stderr_drain/sweeper; move sync `std::fs`
  (`store::{create,delete,fork}`, `workspace::resolve_new_file`,
  `stage_runner`) to `spawn_blocking`; close L6 typed cwd in Shell.
- **Wave B — decisions + bridge extraction:** Rust D4 pack (§2 D4); Android/CI
  D1 B+ pack (router bridge extraction, RouterClient rewrite, launcher/CI
  moves, `build-aragent-lib` removal); D2/D3 only after separate briefs are
  approved.
- **Wave C — structural refactor:** Rust/IPC order
  **L5a → L4 → L7** (domain.rs typing/HistoryEntry parent_seq/header bump
  without migrators, private todo/ast_edit types out of ports.rs, slimmer
  ToolContext, PolicyConfig default+overrides under RwLock, TypedTool,
  `similar` diff, pi-ast policy tokenizer; then typed `*Result`/event DTOs and
  expanded `gen-protocol-dto.py`; then strip AgentChatViewModel into
  RouterSessionController, ProtocolEventDecoder, ChatStateReducer,
  TimelineProjector). UI order **L8 → L10a → L9 + L10b** (no parallel
  `chat-ui` edits): `@Immutable`, remove double `buildToolPresentation`,
  sync main-thread reads; replace `ToolJsonParser` with
  `kotlinx.serialization.json` (keep ~30-line partial-string helper only);
  unify design system (`Local*Tokens`, `AragentMenuItem`, `LeftStripe` +
  `stripeAwareShape`, neutral AMOLED, no colored container fills) and
  `ToolRendererRegistry` with universal fallback. **L11b** legacy feature
  closure after D1 and feature migration.
- **Legacy migration boundary for L11b:** mine only UI/local domain helpers
  (`WorkspaceSafRepository`, `ProjectsPaneLayout`, `WorkspaceFileIndex`,
  `SessionTreeSheet`, ZIP/HTML export, `LogsViewerPane`, `/slash`/`/btw`/
  `!bash`), **not** old RPC `:core:data`, `AgentConnection`, or pi-agent.

### 10.2 Six extension seams for future feature migration

Design these into Wave C so future modules (projects, sessions tree,
settings, inspector, subagents, `/slash`, `!bash`, logs) are additive, not
core rewrites:

1. **Multi-workspace in aragent-android:** replace single hardcoded
   `workspace_dir` in `Bridge::new` with `WorkspaceManager` caching
   `ContainedRoot`/`Workspace`/`FileSearch`/`Shell` by canonical path;
   `session.create(workspace)` and `session.open` switch project without
   process restart.
2. **Dynamic tools in router.rs:** drop `TOOLS_JSON` cache keyed by
   `std::ptr::eq` against a static `&'static [ToolDefinition]`; use registry
   generation tags (unblocks MCP/plugins).
3. **Optional capability ports on AppHost:** add future `SubagentPort`,
   `McpPort`, `MemoryPort`, `ArtifactPort`, `SettingsPort` via
   `set_eval_kernel(Option<Arc<...>>)`-style attachment without growing
   ToolContext.
4. **Extensible ModelGateway:** optional `thinking_level`/`max_output_tokens`
   in `ModelRequest` and a shared stateless `complete_oneshot()` for
   compaction, `/btw`, and eval `completion()`.
5. **UI shell/settings ownership:** detach `AgentRuntime` from a single
   `AgentChatViewModel` into a process-level owner; replace screen booleans
   (`sessionsOpen`, `providerOpen`) with sealed `AppDestination` (Navigation
   Compose scaffold + deep links); consolidate SharedPreferences into async
   DataStore except secrets in Keystore.
6. **Legacy transfer boundary:** only UI/local domain helpers per §10.1; keep
   old RPC layer and pi-agent out of active contour.

