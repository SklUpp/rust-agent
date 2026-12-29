---
title: "Scout report (verbatim): Reuse Block 4 settings SkillStore memory export Rich Display"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Reuse B4 (verbatim, agent ScoutReuseB4)

Source: read-only scout output, 2026-12-29. Distilled:
`docs/status/reuse-first-donor-audit-2026-12-29.md` §2, §4.

## Full scout output

Donors verified: Rust donor at `~/tmp/omp2-blyzer`. TS donor
`~/omp-ts-latest` exists. All claims `path:line`; LOC = file total.

### License / portability constants

| Source | Evidence | Verdict |
|---|---|---|
| blyzer (Rust) | `tmp/omp2-blyzer/Cargo.toml:8 license="MIT"`; `LICENSE:1` MIT | PASS D83 |
| OMP TS | `omp-ts-latest/LICENSE:1` MIT | PASS D83 |
| rust-agent gate | `deny.toml:33-48` broader than brief (0BSD/BSL/CC0/CDLA/Unicode/Zlib) | Note drift |
| engine deps | `crates/aragent-engine/Cargo.toml:14-24`: async-trait, base64, serde(_json), similar, tokio, tracing, uuid, pi-ast, xxhash-rust | Clean baseline |
| blyzer `omp-con` deps | `crates/con/Cargo.toml:17-24`: flume, linkme, omp-core, parking_lot, strum | FAIL as dep; port code only |
| blyzer driver/envd/tools | imports `omp_envd`, `omp_ext`, `omp_tools` | FAIL engine portability → ideas-only |

### 1. Settings catalog/set (PR 4.6 unlock) — **B**

**Current rust-agent:** engine has NO catalog (`grep settings` in app_host.rs
→ NOT FOUND). Shipping contract legacy/JNI-only:
- `crates/aragent-jni/src/bridge.rs:351-381` — `get_settings_catalog` →
  `{"settings":[...]}`, credentials redacted; `set_setting`: JSON `null` deletes.
- `crates/aragent/src/config_cmd.rs` (~3,400 LOC + snapshot JSON): schema
  generated from TS `SETTINGS_SCHEMA` (`config_cmd.rs:3-10`), layered
  global → project → overlays (`:12-16`), writes global-only under advisory
  lock (`:17-21`). Full upstream schema incl. unread keys (`UNSUPPORTED_SETTINGS :29`).

**Blyzer design:**
- Typed registry: `crates/con/src/spec.rs:20-46 VarFlags`,
  `:61-72 ValidateHook/ChangeHook`, `:90-123 VarSpec{name,desc,ty,default,
  min,max,flags,hint,on_change,validate,meta}`.
- Scopes/layers: `crates/con/src/layers.rs:33-62 Origin` — engagement >
  session > class > inherited > **project > archive** > default.
- Files: `crates/driver/src/cfg.rs:1-30` user `<profile>/config.cfg` +
  project `.omp/config.cfg`, caps 256 KiB project / 4 MiB user (`cfg.rs:44-47`);
  `cfg.rs` = 1,004 LOC.
- CLI scopes: `crates/app/src/cli.rs:2268-2278 ConfigScope::{Global, Project}`;
  MCP scopes `:2281-2288` Global/Project/Root(`.mcp.json`).
- **Live-reload: NOT FOUND in blyzer con** — reload = re-running
  `exec_configs` (`driver/src/settings.rs:247-260`); `on_change`+NOTIFY is hook only.

**TS donor:** `packages/coding-agent/src/config/settings.ts` (5,097 LOC);
live-reload `settings.ts:1653-1678 startWatching()` stat-poll debounced
keep-last-good (parent-verified actual fn at `:1666`).

**Verdict B:** engine `settings` module = static `&[SettingDef]` table in
VarSpec shape + legacy bridge JSON contract. Live-reload host re-fetch
(Android already does — `AppNavHost.kt:201,356`); engine watcher = C.
Reject: `config_cmd` monolith, full `omp-con`, TS registry effect-graph.

### 2. SkillStore + import — **B engine / C donor-cascade**

- Engine: `crates/aragent-engine/src/skills.rs` (~530 LOC): `SkillSnapshot`,
  4 KiB-capped prompt index (`:20`), frontmatter parse, canonical containment;
  `skill://` mounted `app_host.rs:946-952`. No SkillStore type (blyzer grep → NOT FOUND).
- Host scanner: `crates/aragent-android/src/skills.rs` (~250 LOC): workspace
  ancestors `.omp/skills/**/SKILL.md` + `<configDir>/skills/**` (`:3-13`).
- Legacy full store: `crates/aragent/src/skills.rs` (~1,900 LOC per scout;
  parent-verified 1713): cascade native → claude(80) → agents(70) → codex(70) (`:12-17`).
- Blyzer: `crates/driver/src/discovery/skills.rs` (2,142 LOC): 9+ sources;
  `v1_import/locate.rs:108,210` `.mcp.json`; `discovery/rules.rs:7-10,200-246`
  AGENTS.md/CLAUDE.md walk-up. Deps disqualify engine port.
- `.mcp.json` import in rust-agent: NOT FOUND in engine/android skills path.

**Verdict B:** keep engine snapshot; opt-in extra roots as host-scanner enum
from legacy `:12-17`. C: blyzer plugin/marketplace discovery.

### 3. `memory://` handler — **B**

- Engine: `memory` reserved-but-unmounted (`internal_url.rs:41`, `:282`
  selectors=Lines); no `MemoryUrlHandler` (NOT FOUND) → unknown-protocol.
  `MemoryPort` trait exists (`ports.rs:2108-2153`).
- Android: `SqliteMemoryPort` injected (`bridge.rs:1249-1253`); but
  `resolve_memory_root` (`memory_store.rs:1493-1496`) handles **file
  namespace only** — "`memory://<id>` row rendering is host MemoryPort territory".
- Legacy: `crates/aragent/src/memory_protocol.rs` full handler (SQLite FTS5,
  rusqlite banned in engine).
- Blyzer: `crates/envd/src/tool_url/memory.rs` (229 LOC): bounded read-only
  projection, `MAX_RECORDS=100`, `MAX_BYTES=1MiB` (`:14-15`).

**Verdict B:** ~100-LOC engine `MemoryUrlHandler` over existing `MemoryPort`.

### 4. Session export (Markdown/JSONL) — **A patterned / B zip / C HTML**

- Engine tool exists: `tools/session_search.rs:144-215` (`markdown|jsonl`
  `:131-142`), delegates `SessionSearchPort::export` (`ports.rs:1584-1634`).
- Android impl: `store/search.rs:228-293 export_sync` (wired `bridge.rs:1215`).
- Legacy zip: `crates/aragent/src/session_export.rs` (~170 LOC per scout;
  parent-verified 202): `session.json` + `transcript.jsonl` + artifacts + CAS blobs (`:26-71`).
- Blyzer: `crates/app/src/render_cmd.rs` (896 LOC) + HTML export (`:86-108`).

**Verdict A:** already follows target pattern — extend, don't port.

### 5. Rich Display `displays[]` — **B**

- **Engine: NOT FOUND.** No `displays` in details/domain/protocol tool-result
  path. `details` opaque `Value` — channel exists, payload doesn't.
- Blyzer: `crates/tools/src/render/misc.rs:476-500 browser_output` → TUI `<fact>` rows.
- Local Android eval (closest): `EvalDisplayOutput{Image,Json,Markdown,Status}`;
  bounded collector `eval_kernel/port.rs:68-137` (32 outputs / 16 MiB) — but
  flattened to **text** at settle (`port.rs:154-193`).
- Blob CAS: `store/blob.rs` (648 LOC): 1 KiB inline threshold (`:19-21`), 256 MiB budget.

**Verdict B:** bounded `details.displays[] {kind,mime,text|blob_sha}` from host
collector + blob CAS, rendered by MD3 UI. C: blyzer El/TUI renderer.

### 6. Frozen Android L11b screens — LEGACY

| Screen | Evidence | Monochrome MD3 relevance |
|---|---|---|
| `ProjectsPaneLayout` | `android/feature/projects/.../ProjectsPaneLayout.kt:3-14` (14 LOC enum) + test | Concept A: reimplement via window-size-class; obsolete as code |
| `SessionTreeSheet` | `android/feature/chat/.../ChatSheets.kt:268` (file 1,545 LOC), `buildSessionTreeRows:259-266` | B: tree-flatten/active-path logic portable; UI rebuild |
| Export UI | `SessionsViewModel.kt:197-223 exportZip`, `SessionExport.kt:3-17` SAF, `SessionsScreen.kt:704` HTML export | B: SAF flow reusable; HTML C |
| `LogsViewerPane` | `android/app/.../AgentSettingsSheet.kt:1031` (file 2,235 LOC), 3s poll + expansion keys `:1043-1083` | B: filter/expansion-key logic; C direct copy |
| Settings sheet | `AgentSettingsSheet.kt:327,362 parseCatalogSettings`; `AppNavHost.kt:201,234,356` | Legacy catalog consumer exists; UI rebuild on engine catalog (B) |

All donor code MIT — every C verdict is portability, not license.
