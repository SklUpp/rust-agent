---
title: "Scout report (verbatim): Reuse Block 2 subagents and per-actor ToolRegistry"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Reuse B2 (verbatim, agent ScoutReuseB2)

Source: read-only scout output, 2026-12-29. Distilled:
`docs/status/reuse-first-donor-audit-2026-12-29.md` §2–§3 (P1-1).

## Full scout output

**Donor locations verified:** `~/tmp/omp-blyzer3` **NOT FOUND** → actual:
`~/tmp/omp2-blyzer`. OMP TS: `~/omp-ts-latest` ✓. Licence: blyzer MIT +
workspace `Cargo.toml:8 license="MIT"`; OMP TS MIT → **D83 PASS** both.
Portability is the problem, not licence.

**Engine targets today (the gap P1-1 must close):**
- `session_actor.rs:112` — `registry: Arc<ports::ToolRegistry>` field exists,
  but `:223` hardcodes `Arc::new(crate::tools::default_registry())` in `new()`.
- `tools/mod.rs:37-62` — `default_registry()` (23 tools) + `shared_registry()`
  LazyLock singleton; `prepare_call_with(registry,…)` `:71-86` accepts a
  registry, `prepare_call` `:88+` forces shared.
- `ports.rs:1280-1304` — `ToolRegistry { tools: Vec<Arc<dyn Tool>> }`, only
  `new/by_name/definitions`. **No filter/subset — NOT FOUND.**
  `tool_definitions()` `:2288-2293` and `ensure_known_tool()` `:2295-2301`
  hardwire `shared_registry()`.
- `engine.rs:295-308` — depth-0 path uses **shared**, bypassing actor field.
- `tool_scheduler.rs:401-402` nested path uses `&self.registry`, but
  `ActorToolInvoker::invoke` (~`:530`) calls `prepare_call` = **shared again**.
  Per-actor filtering today silently ignored on 2 of 3 dispatch paths.
- `ports.rs:975` `MAX_NESTED_DEPTH = 8`; `ToolContext :885-933` carries
  `depth`, `cancel` (watch), `progress`. No spawn-depth/budget field.
- `domain.rs:1593-1594` `AgentEvent::ToolUpdate` exists for progress.

### 1. Roles explorer/reviewer/worker — **B** (~40–70 LOC data)
No Rust role enum in blyzer — NOT FOUND. Roles are prompt frontmatter:
`crates/agent/prompts/roles/scout.md:1-8` (read-only),
`reviewer.md:1-7` (`spawns: scout`; `lsp` not in engine registry — drop),
`task.md:1-3` (worker FULL). TS same origin:
`packages/coding-agent/src/task/agents.ts:13-63`,
`types.ts:297-310 AgentDefinition`.
Blyzer wiring cfg-script-driven (`driver/src/subagent/settings.rs:602-645`
`seeded_child_ctx`, `spawn.rs:1249-1285`) — that machinery **C** wholesale.
Engine shape: static role table (name → allowlist → spawnable roles) ~30 LOC.

### 2. Registry filtering / per-actor ToolRegistry — **A** algorithm / **C** cfg machinery (~50–80 LOC)
Blyzer has **no** `ToolRegistry::filter` — NOT FOUND; filtering emerges from
convar/cfg layers. Clean algorithm legacy in-repo:
`crates/pi-agent/src/tools/task.rs:3480-3510` `READ_ONLY_TOOL_NAMES` +
`is_read_only_agent` (fail-closed). Engine change: `ToolRegistry::subset()`
(~25 LOC, unknown → error), thread `&self.registry` into `prepare_depth0_call`
(`engine.rs:295`) and `ActorToolInvoker` (`tool_scheduler.rs:~530`), add
`tool_definitions_for(registry)`. `shared_registry()` survives as host/test default.

### 3. Semaphore concurrency — **A** via OMP TS (~60–90 LOC) / **C** via blyzer job-board
OMP TS `packages/coding-agent/src/task/parallel.ts:138-195` `Semaphore`
(file 220 LOC): abort-aware `acquire` removes waiter on abort (`:154-176`),
`release` admits next waiter under lowered ceiling (`:178-187`). Blyzer has
**no Semaphore type — NOT FOUND**; admission-counting reject:
`spawn.rs:840-872 admit_batch`, default `max_concurrency = 32`
(`settings.rs:448-450,484`). Engine: `tokio::sync::Semaphore` raced with
`wait_cancelled`; choose queue (OMP) vs reject (blyzer) deliberately —
recommend reject for a `task` tool call on 4 GiB.

### 4. Depth guard — **A** (~20–40 LOC)
OMP TS `types.ts:291-293 canSpawnAtDepth`; blyzer `settings.rs:536-540
at_recursion_limit`, `task_withheld:545-548` (withhold task tool at limit),
default `max_recursion_depth = 2` (`settings.rs:484`). Engine: separate
`MAX_SPAWN_DEPTH = 2` (distinct from `MAX_NESTED_DEPTH=8`).

### 5. max_steps / budget — **B** (~30 LOC, deferred to 4.7b)
Blyzer subagent path has **no max_steps — NOT FOUND**. Equivalent:
`settings.rs:454,487 soft_request_budget = 200` + hard `max_runtime_ms`
(`:452,486`). Engine: `RunControl`-lite idea only.

### 6. Cancellation propagation — **A** legacy algorithm / **B** blyzer token tree (~40 LOC)
Blyzer `CancellationToken` tree (`spawn.rs:355`) needs tokio-util (not in
engine) — B/C. Legacy portable algorithm (~25 LOC):
`task.rs:3094-3118 await_finalize_with_parent_cancel` — biased `select!`:
parent-cancel checked BEFORE first poll; once cancelled keep polling same
pinned future. Adapt to watch Receiver<bool>. Child watch-forward ~15 LOC.

### 7. State isolation — **A** pattern / **C** blyzer machinery
Blyzer isolation heavy (EnvClient worktree `spawn.rs:99-101`, seed-child
inheritance `settings.rs:591-596`) — C. Engine seam already right:
`SessionActor::new` fresh state stores, ports as Arc clones
(`tool_scheduler.rs:341-380`). Child = new SessionActor + cloned port Arcs +
fresh stores + filtered registry; never share parent's todo/staging/snapshot Arcs.

### 8. ToolProgress format — **A** reuse engine, **B** blyzer shape (~40 LOC)
Engine complete (`ToolProgressBuffer tool_scheduler.rs:32-36`).
Blyzer `Update { id, status }` (`tools/task.rs:177-184`) status-only — weaker.
Map child ToolUpdate into parent ToolProgress with `[child-id]` prefix.

### 9. Result return + ID allocation — **B** (~80–120 LOC)
Blyzer `ChildResult { id, agent, text, …, error? }` (`tools/task.rs:228-260`),
`Payload::Settled|Started :288-308`. Detached delivery **C** for 4.7a;
foreground `Settled` is the shape. Legacy envelope
`task.rs:3120+ task_result_envelope` (usage element BEFORE `<output>`),
`usage_element:3160`, salvage cap-500 `format_salvage_snippet:2145`.
ID allocator: blyzer `normalize_id spawn.rs:1526-1538` + `allocate_id
:1540-1562` (~35 LOC) — A with engine uuid fallback. TS `output-manager.ts:30-143`
fs-seeding **C**; case-insensitive `-2` suffix **B**.

### Portability verdicts
Blyzer `crates/driver` (spawn.rs 2,298 LOC etc.): deps hyper, reqwest,
rusqlite, tonic/prost, omp-ssh/envd/proto — **C whole crate**.
Blyzer `crates/tools` (pyo3, rusqlite…): **C whole crate**; `task.rs` types B.
`SubagentSpawner` trait seam clean but flume+omp types — **B** engine analogue.
OMP TS `parallel.ts` (220 LOC, zero deps): **A**. `canSpawnAtDepth`/
`AgentDefinition`: **A**. `output-manager.ts`: B/C. `executor.ts` skipped per brief.
Legacy `task.rs` (6,499 LOC): **C whole file**; algorithms A/B.

Engine dep ceiling `crates/aragent-engine/Cargo.toml:11-21` fits all without
new deps (tokio Semaphore/watch already available; no tokio-util, no flume).

### Minimum 4.7a landing list (est. ~200–280 LOC + tests)
1. `ports.rs`: `ToolRegistry::subset()` fail-closed (~25) + `tool_definitions_for` (~10).
2. `session_actor.rs:112,223`: `new()` takes `registry: Arc<ToolRegistry>` param.
3. `engine.rs:295` + `tool_scheduler.rs:~530`: actor registry, not shared.
4. Role table + `MAX_SPAWN_DEPTH=2` withholding.
5. Subagent runner skeleton: Semaphore reject-over-limit, child watch-cancel
   forwarding, legacy biased-select finalize, foreground `Settled` envelope
   usage-first. Detached/hub = 4.7b+ (C for now).

**NOT FOUND:** blyzer Rust role enum; blyzer `Semaphore` type; blyzer
subagent `max_steps`; blyzer `ToolRegistry::filter`.
