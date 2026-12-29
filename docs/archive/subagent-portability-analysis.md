---
title: "Subagents portability / ordering analysis (Wave 4, 2026-12-27)"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "portability analysis superseded by the Phase 5 / PR 4.7a design carried in the unified plan"
domain: core
---

# Subagents portability and scheduling (research only)

Source report: `~/tmp/scout-subagent-portability-2026-12-27.md`
(`ScoutSubagentPortability`, read-only). No code changed.

## Findings

- **Wave 4 scope:** Subagents + `ArtifactStore` is PR 4.7, after
  CPA thinking metadata (4.1), `web_fetch` (4.2), Skills (4.3), Rich
  Display/ArtifactStore viewer (4.4), Python NDJSON bridge (4.5),
  MCP client (4.6), Memory (4.8).
- **OMP TS:** executor uses in-process pooled worker/thread execution
  (Bun/Node thread model), not portable to Android bionic; the
  concept maps to a tokio task per child. Protocol: params, events,
  results, artifact storage, per-role tool policy, semaphore,
  soft-budget/depth guards. 36 fork tests (`packages/coding-agent/
  test/task/`) are behavioral inventories, not portable as-is.
- **Rust `pi-agent` closure is a trap:** `tokio(full)`, `reqwest`,
  `russh`, `rmcp 3.9`, `rusqlite` bundled SQLite, `portable-pty`,
  `pi-shell`, `pi-walker`, `pi-iso`, `pi-vcs`, `image`, `pi-ast`
  with `full-grammars` (~54 grammars). Depending on `crates/pi-agent`
  from `aragent-engine` violates the portable-engine boundary and
  would drag the entire closure into the APK.
- **Reuse-First Gate verdict for subagents:** port only small pure
  algorithms + tests from OMP TS (`parallel.ts` semaphore,
  `canSpawnAtDepth`, output-ID allocation, `ArtifactManager` logic,
  soft-budget policy, read-only policy); reject wholesale
  executor/supervisor/index (Bun session stack / legacy Rust
  supervisor+SQLite+MCP+PTY closure is incompatible by seam/platform
  cost). Orchestration core must be written against our actor/port
  seams; it has no donor-shaped counterpart. This rejection requires
  explicit user agreement at scheduling time per Gate rule 3.

## Recommendation: **(B) pull forward only a critical slice**

Do **not** run all of PR 4.7 ahead of 4.1–4.6: full subagents depend
on CPA thinking metadata, `web_fetch`, Skills, Python bridge, scoped
MCP, and artifact viewer; scheduling all of 4.7 first would stall or
land a hollow shell.

Proposed slice **"PR 4.7a: ArtifactStore port + read-only TaskTool
core"**, after Wave 2 closure:

1. **ArtifactStore port** — engine trait + android impl over
   BlobStore/atomic_write + `read` `artifact://` branch + journaling
   spill (~350–450 LOC incl. tests ported from `artifacts.ts`
   semantics: atomicity, reseed, sanitize, range reads).
2. **AgentRole config** — pure data `{Main, Explorer, Worker,
   Reviewer}` with fixed defaults (tool classes, max_steps 15/20,
   model slot default/fast) in `EngineConfig` (`fast_model:
   Option<String>`) + existing settings plumbing (~100 LOC).
3. **SubagentHost port + child-actor factory** — new `SubagentPort`
   in `ToolContext` (model gateway, policy, approval, hooks, filtered
   registry, fresh todo/ast/hashline state, suppressed sink, shared
   parent `CancelSignal`); child `SessionActor` with ephemeral
   `SessionWriter`, seeded `[system(role), user(assignment)]`, runs
   `run_turn` to completion, returns final text + usage in
   `ToolExecution` details.
4. **TaskTool (read-only roles only)** — schema
   `{agent: "explorer"|"reviewer", task: string}` (flat, no batch/
   isolation/effort/outputSchema), `Exclusive`, `tokio::Semaphore(2)`,
   depth guard by removing `task` from child filtered registry,
   soft step cap via role `max_steps`, read-only subset (`read,
   glob, grep, ast_grep, think, web_search` minus `web_fetch` until
   4.2, plus `todo`), progress via `ToolProgress`.
5. **Per-actor registry refactor** — `SessionActor` gains
   `registry: Arc<ToolRegistry>` defaulting to `shared_registry()`;
   per-registry `tool_definitions()` used by
   `build_model_request` (~150 LOC; existing tests pin parent
   definitions byte-identical).

Estimated slice: ~900–1,400 LOC new + ~300 LOC tests. No protocol/DTO
change, no Kotlin/Binder budget impact. Blocked/deferred: worker role
writes/bash and shared-shell concurrency (Wave 3 fastproot shell
budget), batch `tasks[]`, async/background jobs, persisted revive,
IRC/hub messaging, structured `outputSchema`/`yield`, Agent Hub UI
(new ephemeral `subagent.*` events + DTO regen + Kotlin), Python
`agent()` prelude (4.5), child `web_fetch` (4.2), child Skills (4.3),
child MCP (4.6), rich displays/artifact viewer beyond text (4.4),
child memory (4.8), per-role thinking-level/effort (4.1).

Risks: child approvals surface under parent session/call ids until
Hub linkage (include role/agent in prompt summary); token/cost bounded
by role max_steps + semaphore 2 + shared cancel (no soft-budget
forced-yield in slice); registry refactor must preserve pinned parent
definitions; upstream executor drift (3,649 → ~6,800 lines) means
re-verify imported small algorithms at implementation time.

This is a scheduling recommendation, not an approved plan change; the
user must accept the slice and the Gate clause-3 rejection before
coding.

## Appendix: scout evidence details (tmp §0, §2.4, §3)

- **Identity corrections:** official OMP `v19.8.14` tag =
  `b5d5c0788df0edc83b960a1765eae2158de9b53e`; the `3766207235…`
  cited as "official 19.8.14" in older plan text is a different
  catalog-PR merge commit (see `omp-ts-version-diff-2026-12-27.md` §2;
  parent-owned plan citations to fix when next touched). `~/omp-work`
  is an older fork: its `task/executor.ts` is 3,649 lines ("main
  thread") vs upstream ~6,800 lines (pooled home-thread) — fork line
  anchors do not transfer verbatim; concepts and module boundaries do.
  License MIT, three holders (Mario Zechner, Can Bölük, Stencil Labs).
- **ArtifactManager specifics (§2.4):** `session/artifacts.ts` (~190
  lines, pure `node:fs/promises`) — sequential numeric IDs
  (`${id}.${sanitizedToolType}.log`, sanitize `[^A-Za-z0-9_-]` → `_`,
  cap 64), lazy dir create, one-time reseed scan on (re)open, atomic
  verified write (stage temp → byte-count verify → rename). The parent
  instance is adopted by all subagents (one ID space for the tree);
  zero coupling to executor/sessions/tools. Spill is separate
  (`output-meta.ts` `spillLargeResultToArtifact`, threshold + notice
  slack, `[raw output: artifact://N]` footer). `AgentOutputManager`
  (`task/output-manager.ts`) is a different small pure allocator
  (`Anna`, `Anna-2`, nested `Anna.Bob`) for `agent://` resolution.
- **Protocol defaults deliberately not adopted:** fork settings
  `task.maxConcurrency` default 32, `task.maxRecursionDepth` default 2
  (`-1` = unlimited) — our plan tightens both (depth ≤1, parallelism
  ≤2), so the semaphore *algorithm* ports, not the defaults. Soft
  request budgets `{scout:100, sonic:100, default:200}` with
  forced-yield at 1.5×; output caps `MAX_OUTPUT_BYTES` 500_000 /
  `MAX_OUTPUT_LINES` 5000.
- **Seam anchors (§3):** `ValidatedCall` `ports.rs:1085-1126`;
  `ToolInvoker` (`MAX_NESTED_DEPTH=8`) is the template, not the
  mechanism (TaskTool runs a whole turn loop, not a nested single
  call). Child actor must override fresh todo/ast/hashline state —
  sharing staged ast_edit previews or hashline registers with the
  parent corrupts both. Child sink stays suppressed: `AgentEvent` has
  15 variants and no `subagent.*` (new variants = protocol change +
  DTO regen + Kotlin exhaustive-when, deferred to full 4.7). Deadlock
  check: the parent holds `&mut SessionActor` while awaiting
  `TaskTool::execute(ctx,…)`, but `ctx` is an owned clone — building a
  new child actor inside the tool future cannot borrow-conflict; the
  approval round-trip re-enters the host mid-turn (same situation as
  the nested invoker).
- **Sequencing:** ArtifactStore is a predecessor, not a dependent — it
  also unblocks PR 4.2 (`web_fetch` 4 MiB cap spill) and PR 4.4 (rich
  display / artifact viewer). Slice integration: journaling-path spill
  on `ToolLimits.max_output_bytes` + `read` `artifact://` branch.
