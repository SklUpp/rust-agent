---
title: "Subagents portability / ordering analysis (Wave 4, 2026-12-27)"
kind: status
status: active
date: 2026-12-27
updated: 2026-12-27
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
