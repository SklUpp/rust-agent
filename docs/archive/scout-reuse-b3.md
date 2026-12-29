---
title: "Scout report (verbatim): Reuse Block 3 VFS Policy Hooks Security Gate"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Reuse B3 (verbatim, agent ScoutReuseB3)

Source: read-only scout output, 2026-12-29. Distilled:
`docs/status/reuse-first-donor-audit-2026-12-29.md` §2–§3 (P1-3).
Note: two long lines in the agent output were truncated by the delivery
layer (marked […]); the full transcript lives at `history://ScoutReuseB3`.

## Full scout output

### 0. Locations & license gate (D83)

| Donor | Verified path | License evidence | Verdict |
|---|---|---|---|
| blyzer (Rust) | `~/tmp/omp-blyzer3` **NOT FOUND**; actual: `~/tmp/omp2-blyzer/` | `tmp/omp2-blyzer/LICENSE:1` MIT (Zechen/Bölük/Stencil 2025-26) | **MIT pass** |
| OMP TS | `~/omp-ts-latest/` exists | `omp-ts-latest/LICENSE:1` MIT | **MIT pass** |
| Legacy in-repo | `crates/pi-agent/`, `crates/aragent/` (frozen) | `LICENSE:1` MIT | **MIT pass** |
| Target repo gate | `deny.toml:24-47` allow-list, `unused-allowed-license="deny"` :28 | — | all donors pass D83 on license text |

License is **not** the blocker anywhere; **dependency portability is**:
blyzer crates pull the `omp-*` internal graph
(`crates/tools/Cargo.toml:42-46`, `crates/contract/Cargo.toml:18-25`,
`crates/driver/Cargo.toml:34` hyper.workspace) → wholesale import violates
engine invariant. Only pure-type/logic extraction is admissible.

**PR 4.4 normative spec** (rust-agent): `docs/status/unified-continuation-plan.md:154-161`
— Claude-compatible `hooks.json`; silent `exit 0` = no objection (normal
Policy/Approval continues); project/agent hooks **cannot** return `allow`;
any write/edit under `.aragent/hooks/` requires explicit Approval **with
diff, even under YOLO**. PR 4.4 def `:610-617`. Status: still stopped
(`:810-811,942`).

**Current baseline (rust-agent HEAD):**
- `internal_url.rs` — **1160 LOC**; `RESERVED_SCHEMES` = artifact/git/http/
  https/memory/skill only (~:24); handlers: Artifact, `SkillUrlHandler:510`,
  `GitUrlHandler:560`, Http; **memory:// handler NOT FOUND, history:// NOT FOUND**.
- `tools/read.rs` — **1700 LOC**; `;` batching + inline selectors (`:51-68`),
  literal-colon probe deferred (`:61-68`).
- `policy.rs` — **230 LOC**; `PolicyConfig{default, overrides}` (~:31),
  default YOLO-Allow (~:44); `Policy::evaluate(tool, _args)` **ignores args**.
- `hooks.rs` — **1136 LOC**; `HookDecision::{Continue, Block}` **only**
  (`hooks.rs:39-48`) — no `Allow` variant exists by construction.
- Android policy: `aragent-android/src/policy.rs` (**1579 LOC**)
  `BashAwarePolicy` — argument-dependent **only for bash/eval** (`:73-83`);
  hard `Forbidden` deny unoverridable (`:57-64`).
- Eval kernel: `languages.rs:1-18` Python-only; `EvalLanguage::Py` sole
  variant (`types.rs:11-14`); `runner.py` **776 LOC**.

### 1. VFS routing

**A = blyzer:**
- Scheme enum `read/resolver.rs:183-225` (**1574 LOC** file): 20 variants —
  File/Http/Artifact/**History**/Agent/Local/**Memory**/Mcp/Skill/Rule/Omp/
  Issue/Pr/Ssh/Security/Vault/Job/Attachment/Conflict/Adw/Unknown.
  **No `Git` variant NOT FOUND in enum** (rust-agent already has GitUrlHandler — ahead here).
- `Resolve` trait `resolver.rs:260-386` (read/read_query/**list:330**/path/
  complete/read_fetch/walk_fetch); `ResolverTable::list:919-950` bounded
  deterministic listing = empty-scheme self-discovery: bare `ssh://` lists
  hosts, bare `vault://` lists roots (`read.rs:73-75`).
- `classify_target read.rs:709-741` → `TargetClass::{Web,File,Internal,Foreign,Local}`.
- Selector split `read/selector.rs` (**1096 LOC**): `parse_uri:627`,
  `split_uri_selector:697-733` with SSH port-authority guard `:706-708`;
  `percent_encode_member_delimiters:586-593` (`:`→`%3A`);
  literal-preferring splits `split_path_and_selector_preferring_literal:476`,
  `split_delimited_targets_preferring_literal:565` (**existing literal file wins**);
  `;`/`,` batching `:521,532`.
- `:outline` selector **NOT FOUND** in blyzer: variants None/Raw/Conflicts/
  Image/Lines/Symbol (`selector.rs:20-55`).

**B = OMP TS / legacy:**
- TS `packages/utils/src/read-selector.ts` (**206 LOC**):
  `splitInternalUrlSel:107-148`, guard `:117`; TS
  `packages/coding-agent/src/tools/read-selector.ts` (**107 LOC**):
  `ParsedSelector` incl. `tail` `:-N` — rust-agent parity already.
- TS router `packages/coding-agent/src/internal-urls/router.ts` (**547 LOC**),
  20+ protocols `:107-128`; `describe()` self-discovery `:93-106`.
- Legacy `crates/pi-agent/src/tools/internal_urls.rs` (**1349 LOC**):
  `RESERVED_SCHEMES[10]:53-54`; history://+security:// per-session mounts only (`:46-62`).

**C = current:** missing vs donors: (a) `list`/describe discovery for bare
`scheme://`, (b) memory/history handlers, (c) literal-file `:` probe,
(d) portAuthority (moot until ssh://), (e) `%3A` member encoding.

**Recommendation: C + selective fragments.** Keep current router; add
(1) `list` capability modeled on blyzer bounds, (2) TS portAuthority
one-liner preemptively, (3) blyzer literal-preferring probe closing
`read.rs:61-68`. Reject 20-variant dense enum and protocol-per-file sprawl.
**PR4.4 verdict: COMPATIBLE** (read-side only).

### 2. Policy model — `(scheme,path,capability)`

**No donor has a single `(scheme,path,capability)` struct NOT FOUND.** Split:

**A = blyzer:**
- Capability strings `crates/envd/src/policy.rs` (**2113 LOC**):
  `CAPABILITIES:34-50` (`env.exec`, `env.fs.read/write`, `env.doc.read/write`,
  `env.search`, `env.net`, …), `CONTROL_CAPABILITIES:53-55`
  (`policy.write`, `approvals.decide` — operator-grant only); authority ops
  `omp.policy.*` gated by capability+phase `policy.rs:881-935`.
- Argument-dependent effects: `crates/proto/proto/omp/policy/v1/policy.proto`
  (**208 LOC**): `DocEffects{read, write_globs}:118-122`, `ExecEffects`,
  `BashIr{reads/writes/net: PathRef}:100-110`. Mapping `envd/policy.rs:116-163`.
- Read-tool `ARGUMENT_SCOPED_EFFECTS=true` (`read.rs:816`), `invocation_effects`
  judged over **all** split candidates (`target_candidates:736-748`).
- Hook-side filter `When{names, targets}` `contract/src/hooks.rs:151-163`.
- `DelegatedPolicy{sandbox, network, approval}` `contract/src/delegated/policy.rs` (**87 LOC**).

**B = legacy/TS:** android `BashAwarePolicy` is the only in-tree arg-aware
policy (bash/eval only). TS equivalent NOT FOUND as typed policy.

**C = current engine:** tool-name-only matrix; `evaluate` drops args —
precisely the PR4.4 blocker noted in-repo.

**Recommendation: B-extend (evolve C), borrow A's vocabulary.** Minimal
`CallSubject{scheme, path, capability}` derived at engine seam; rules:
default matrix unchanged; **hard rule first**: path under `.aragent/hooks/**`
on write/edit/apply_patch ⇒ `Ask` (never Allow, incl. YOLO); adopt blyzer
candidate-judging for `;`/`,` lists. Reject wholesale envd policy (2113 LOC +
deps). **PR4.4 verdict: COMPATIBLE — this enrichment is the gate's prerequisite.**
Risk: medium (trait signature ripple to android 1579 LOC); mitigate with
defaulted `evaluate_subject` + legacy fallback. […delivery truncated…]

### 3. Hooks gate — allow-bypass ban, hooks-dir protection, `hooks.json`

**A = blyzer (two layers):**
- Contract `crates/contract/src/hooks.rs` (**2189 LOC**):
  `HookDecision::{Allow,Deny,Modify,Defer,RequireApproval}` `:72-92`;
  `is_legal_in(phase):102-110` — **Allow legal only in Review/Approval
  phases, never Precheck**; `OnFailure::{Defer,Deny}:138-146`.
- Runner `crates/driver/src/plugin_hooks.rs` (**1752 LOC**): Claude
  `hooks/hooks.json` subprocess; exit 0 = JSON-or-text context, **exit 2
  blocks with stderr reason**, other exits non-blocking (`:19-23`);
  **operator pre-approval: "an unapproved hook is never registered" `:54-57`**;
  permission mapping `:1429-1443` — "`deny` blocks; **`allow`, `ask`, `defer`
  leave the call to omp's own approval policy**" → Allow becomes `Defer`.

**B = legacy pi-agent (the cautionary donor):**
- `crates/pi-agent/src/hooks.rs` (**1331 LOC**): `HookConfig::from_json:160-180`,
  fail_closed rules, argv-vs-`sh -c`. ⚠️ **Allow exists and bypasses**:
  `PreToolUseDecision.allowed` `:315-317`, set `Some("allow") => allowed=true`
  `:456`; `PermissionDecision::Allow` `:330-334,548-560`; consumer
  `crates/aragent/src/approve.rs:777` — `Allow if !forced_prompt => return Ok(())` (skips matrix).
- Loader `crates/aragent/src/config.rs`: `discover_hooks:1654-1700`,
  script hooks `<cwd>/.aragent/hooks/{pre,post}/<tool>` `:1693`,
  `script_hooks:4684-4734` (direct argv, sorted, project-local check).
- TS: `hooks.json`/`permissionDecision` **NOT FOUND** under `omp-ts-latest/packages/**` (grep 0; parent re-verified).

**C = current engine:** `HookDecision` has no Allow → allow-ban **already
structural**; policy runs after gates unconditionally. Missing: subprocess
`hooks.json` loader and `.aragent/hooks/` Ask+diff guard (NOT FOUND).

**Recommendation: A-mapping + B-mechanics, neither wholesale.** Port legacy
loader/runner skeleton onto `HookPipeline` with blyzer's downgrade table:
hook `allow`→`Continue`, `ask`→policy re-check, `deny`→`Block`.
**Explicitly delete** `PermissionDecision::Allow` path and `approve.rs:777`
bypass semantics. Add registration trust: project `.aragent/hooks/**`
scripts load only after Approval. **PR4.4 verdict: COMPATIBLE only with the
downgrade mapping.** Verbatim legacy ≠ compatible; verbatim blyzer contract
≠ portable but its *semantics* are the gate. […delivery truncated…]

### 4. Runner (JS/Python eval + hook execution)

- **A = blyzer:** Python-only. `crates/envd/src/eval/process.rs:75`
  `EXTERNAL_RUNNER_SOURCE`; **qjs/QuickJS/JS runner NOT FOUND** in envd/tools eval.
- **B = legacy:** `crates/pi-agent/src/eval/runners/runner_qjs.js` (**407 LOC**)
  — persistent QuickJS kernel, NDJSON protocol identical in shape to current
  Python runner; depends only on QuickJS `std`/`os`. Sole JS donor.
- **C = current:** Py-only staging; `BashAwarePolicy::evaluate_eval` hard-denies
  `language != "py"` (`policy.rs:46-52`) — relax behind gate.

**Recommendation: B (legacy qjs), gated.** Add `EvalLanguage::Js` + staging
mirror; sequence AFTER §2+§3. **PR4.4 verdict: COMPATIBLE if sequenced.**
