---
title: "Scout report (verbatim): Sync Chat 3 R&D audit at HEAD cf13a46c"
kind: archive
status: superseded
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "verbatim scout evidence; stale sync snapshot, open tails carried into the unified plan"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Sync Chat 3 (verbatim, agent ScoutSyncChat3)

Source: read-only scout output, 2026-12-29, HEAD cf13a46c. Distilled brief:
`docs/status/sync-brief-chat3-rnd-2026-12-29.md`.

## Full scout output

### §1 What actually merged to main (PR 4.0–4.5 scope)

- **ArtifactStore**: port `ports.rs:1780`, cap constant
  `MAX_INLINE_ARTIFACT_BYTES=8MiB` (`ports.rs:1732`); Android impl
  `artifacts.rs:56` FsArtifactStore — bounded-raw reject + ranged hint
  (`:264-265`), id reseed (`:9-18`). Tool read side parses `artifact://<id>`
  (`tools/read.rs:706,1615`).
- **InternalUrlRouter**: trait `internal_url.rs:349`; reserved schemes
  `[artifact,git,http,https,memory,skill]` (`internal_url.rs:41`); register
  forbids reserved (`:394-399`), mount_builtin only reserved (`:410-415`).
  Mounting `app_host.rs:946-977`: skill unconditional; artifact/git/http(s)
  only if bundle host didn't provide its own (host precedence). Android
  bundle wiring `workspace_manager.rs:82-83`.
- **Handlers present**: `ArtifactUrlHandler` (`internal_url.rs:488`),
  `SkillUrlHandler:516` (snapshot), `GitUrlHandler:566`, `HttpUrlHandler:694`.
  `git://info|status|log|diff|show/<rev>:<path>` implemented (`:557-676`).
  Blob via `GitPort::read_blob` (`ports.rs:1669`, android `git.rs:357/229`, 4 MiB cap).
- **`memory://`**: reserved scheme but **no handler mounted** — stub;
  resolver exists only at `memory_store.rs:1497` (file namespace).
- **MemoryStore**: `memory_store.rs:293`; FTS update trigger
  `memories_fts_au` present (`:125`, verified in DDL); WAL + synchronous FULL (`:338-345`).
- **session_search/export**: just shipped — `tools/session_search.rs`,
  port `ports.rs:1590`, android `store/search.rs:273`, wiring `bridge.rs:1282`.
- **read.summarize**: `tools/read.rs:265-303` → `pi_ast::summary::summarize_code`
  (`pi-ast/src/summary.rs:163`).
- **web_fetch/find** in default registry (`tools/mod.rs:84-85`).
- **NOT FOUND** in active stack: `AgentRole`, `SkillStore` (trait),
  `settings.catalog`/`settings.set`, `displays[]` as settings surface,
  `TaskTool`, `history://`, `agent://` — all exist only in LEGACY
  (`crates/pi-agent` supervisor/subagent_lifecycle, `crates/aragent` runtime).

### §2 VFS seams & OutputSink

- Working schemes: `artifact://` (ranges `:743-762`), `git://` (all verbs),
  `skill://` (snapshot `:516`), `http(s)://` (host-side SSRF `:694+`).
  `memory://` reserved-but-unmounted stub. `xd://resolve|reject` does NOT go
  through router — direct device dispatch in write tool (`write.rs:17,467-474`).
- **No unified `OutputSink → artifact://` seam in active stack**: zero
  `artifact_store.put` calls from tools; android eval explicitly dropped it
  (`eval_kernel/output.rs:6` cites pi-agent trim). LEGACY pi-agent has
  OutputSink with spill at threshold (`crates/pi-agent/src/eval/output.rs:159-205`).
  Current truncation seam is `truncate_head` (`args.rs:294`) used by
  grep/glob/find. A2 conflict stands: text cap 1 MiB (`engine.rs:106`,
  `MAX_TOOL_TEXT_BYTES` at `engine.rs:105`) vs Binder admission 384 KiB
  (`domain.rs:642`, `bridge.rs:391`).
- **Policy/Hooks canonicalization readiness**: `Policy::evaluate(tool, args)`
  (`ports.rs:2260`); engine impl ignores args (YOLO default, `policy.rs:39-44`);
  android arg-aware policy exists at host (see Chat2 §3 #2). HookPipeline
  events carry raw `Value` (`hooks.rs:141-148`) — no `(scheme, path, capability)`
  tuple anywhere. Path extraction today is ad-hoc per tool.
- `session_search` was shipped over JSONL journals; `history://` exists only
  in LEGACY pi-agent (`internal_urls.rs` reserved list). No code conflict
  today, but two competing seams for the same job — decide canonically.

### §3 Determinism & sidecar_outbox

- Prefix stability: reminder injected into a *copy* of first user message;
  original system blocks unchanged, "never journaled, keeps system blocks
  byte-stable" (`context_build.rs:24-41`). No `<system-reminder>` deletion
  path found. Model is fixed per actor at open (`session_actor.rs:107`);
  no mid-session model switch in engine (host/VM-side thinking selection).
  Compaction by design alters prefix (`compaction.rs:171-174`).
- KV-cache risk: system blocks rebuilt every turn (`context_build.rs:120`)
  — no mitigation in code.
- `pi-vcs::write_tree` (`git/mutate.rs:477`) NOT exposed via GitPort
  (only read_blob + checkpoints) — criteria.json stamping seam absent.
- Events present: `SessionRewound` (`domain.rs:1697`, emit
  `session_actor.rs:536`), `ApprovalRequested`. NOT FOUND: ApprovalDenied
  event, fork event (fork is RPC `app_host.rs:398`), error-streak events,
  `sidecar_outbox`, Quarantine Autolearn.
- MemoryStore provenance: columns `session_id, origin, actor, source`
  (`memory_store.rs:57-71,265-267`); `branch_epoch`/`source_seq` NOT FOUND.

### §4 PR 4.7a readiness & PR 4.4 gaps

- 4.7a: ArtifactStore done; per-actor registry NOT done (shared singleton
  `tools/mod.rs:93-96`, field exists in actor); Semaphore NOT FOUND in
  engine (LEGACY pi-agent only); `AgentRole`/`TaskTool` NOT FOUND active.
- PR 4.4 Security Gate: `.aragent/hooks/` Ask+diff protection NOT FOUND;
  hooks Allow-ban: `HookDecision` has only Continue/Block (`hooks.rs:36-40`)
  — structurally banned already; `set_hooks` exists (`app_host.rs:151`,
  snapshot per actor) but `.aragent/hooks` loader absent; `libaragent_qjs.so`
  built in CI (`android-apk.yml:460-536`) but absent from tree jniLibs —
  binary-only artifact, no source runner wired; active runner is python only
  (`eval_kernel/runners/runner.py`).

### §5 Git, D83, CPA

- gix 0.91 (`Cargo.toml:270`, lock 0.91.0). 40/64-hex SHA pin at clone:
  `git/cli.rs:573-587` — enforced. Android pins git binary via env
  (`git.rs:28-29,418-426`); bare `Command::new("git")` only in pi-vcs tests.
- `libaragent_git.so` + `libaragent_git_https.so` + Mbed TLS in CI:
  `android-apk.yml:540-608`; versions pinned in `versions.env` (git 2.98.0,
  mbedtls 3.6.8).
- `router-android/go.mod:5` CPA v8.1.38 with `replace ./\.cpa-src`; moego
  indirect (`go.mod:18`). Patches `patches/cpa/0001..0007` all present;
  0006 = passthrough of `input_modalities`/`thinking` in model_registry.go.
