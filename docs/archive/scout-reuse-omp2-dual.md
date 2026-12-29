---
title: "Scout report (verbatim): omp2-src vs omp2-blyzer dual-repo research"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — omp2 dual repo (verbatim, agent ScoutReuseB0B1 revived)

Source: revived scout output, 2026-12-29. Distilled into
`docs/status/reuse-first-donor-audit-2026-12-29.md` dual-repo subsection.

## Full scout output

### Identity

| | `~/tmp/omp2-src` | `~/tmp/omp2-blyzer` |
|---|---|---|
| Remote (`.git/config`) | `github.com/can1357/oh-my-pi.git` | `github.com/blyzer/oh-my-pi.git` |
| Branch / SHA | `omp2` / `2f92f3b5aa20…` | `omp2` / `c2ebfb06edba…` |
| Workspace | `Cargo.toml:2 members=["crates/*"]`, **46 crates**, `version="0.1.0"` (`:8`), `license="MIT"` (`:10`) | members `crates/*`, **72 crates** (src set + adw, billing, ci, ci-delegated, context, evalgate, exec-microvm/reapi/ssh, forge-delegated, producer, roster-probe, security, verification…), `version="2.0.0"`, `license="MIT"` |
| LICENSE | MIT, **only** "Copyright (c) 2026 Stencil Labs, Inc." (1.0 KB) | MIT, adds "Mario Zechner 2025" + "Can Bölük 2025-2026" (1.1 KB) |
| `deny.toml` exceptions | MPL-2.0 → `bitmaps, im, option-ext, sized-chunks`; **WTFPL → terminfo@0.9.0** | MPL-2.0 → same four **+ uluru@3.1.0**; **bzip2-1.0.6 → libbz2-rs-sys@0.2.6** |
| Forbidden scan (lock grep) | No `aws-lc-rs`/`openssl`/`openssl-sys`, no GPL/AGPL/LGPL license fields — **same as blyzer** | (previous audit: same result; `openssl-probe` only) |

**Relationship:** blyzer is a **fork of can1357/oh-my-pi `omp2`, later and larger** —
src is an earlier upstream snapshot (v0.1.0/46 crates); blyzer (v2.0.0/72 crates)
is a crate superset with fork deltas (contract-crate extraction, `adw://`,
Claude plugin hooks, TLS transport, roster latch, serve gateway auth).
[INFERENCE] from remotes + superset + version; shallow clones prevent ancestry proof.

### Per-element (SAME / DIFF / ONLY-IN-ONE; `src` = omp2-src, `blyzer` = omp2-blyzer)

**(1) Streaming output — SAME core, DIFF scale.** `DispatchPolicy` defaults
identical 64 KiB / 8 MiB / 512 B / tail=0: src `agent/src/dispatch.rs:82-170`
vs blyzer `agent/src/dispatch.rs:80-127`. `OutputStream` src `:819` vs blyzer
`:946`; `artifact_projection` src `:3158` vs blyzer `:3592`; `clamp_text`
src `:3290` vs blyzer `:3729`; `utf8_prefix` src `:3339` vs blyzer `:3773`
(10 LOC each); `SpilledOutput` src `jobs.rs:929-938` vs blyzer `:2602-2611`
(identical fields); `bounded_output` src `:943-965` vs blyzer `:2613-2637`;
`truncate_middle` **same line** `directors/advisor.rs:1119` in both. DIFF:
`dispatch.rs` 3593 vs 4527 LOC, `jobs.rs` 1176 vs 3262 LOC (blyzer growth is
elsewhere). **Better donor: src** (identical logic, ~900–2000 fewer LOC).

**(2) Subagents — SAME; previous NOT FOUNDs confirmed in both.** Prompt files
identical sets: `agent/prompts/roles/{designer,init,librarian,reviewer,scout,
security-reviewer,task}.md` + `subagent/system.md` (both). Role enum: src local
`agent/src/registry.rs:121 SessionRole`; blyzer **moved** — `registry.rs:9`
imports `SessionRole` (from `omp-contract`). `Semaphore` as subagent gate:
**NOT FOUND in either** (tokio `Semaphore` only in envd browser_relay/docserver/
vcs-lock both; blyzer adds `rpc/src/tls.rs:28,154`). `max_steps` as subagent
cap: **NOT FOUND in either** (only `ai/src/recovery/json.rs:32,42` =128, both;
src proto `toolhost.proto:812`, blyzer proto: NOT FOUND). Real controls SAME:
`TaskSettings` src `driver/src/subagent/settings.rs:440-495` vs blyzer
`:446-485` — `max_recursion_depth=2`, `max_concurrency=32`,
`soft_request_budget=200`. Depth guard SAME: `SpawnRequest` src `spawn.rs:602`
vs blyzer `:701`, `max_depth` src `:482` vs blyzer `:581`. `TaskTool` type name:
**NOT FOUND in either** (contract is `SpawnRequest` + `JobKind::Subagent`, src
`jobs.rs:41`). ID allocator SAME, relocated: src `approvals.rs:464,834 AtomicU64
next_id` / `hooks.rs:707,863`; blyzer `contract/src/approvals.rs:586,1081` /
`contract/src/hooks.rs:1217,1272`.

**(3) VFS — DIFF (blyzer +Adw); no `crates/vfs` in either** (lives in
`crates/tools/src/read/{resolver,selector,mutation}.rs`). Scheme enum: src
`resolver.rs:188-232` (**20 variants**, file 1452 LOC) vs blyzer
`resolver.rs:181-228` (**21, +`Adw`** before `Unknown`, file 1574 LOC).
`Resolve::list`/`ResourceList` SAME: src `:335,382,865` vs blyzer `:330,407,919`;
completion SAME src `:357,909` vs blyzer `:352,963`. **`:outline` selector
NOT FOUND in both** (literal grep hits only markit docx `outlineLvl`).
`memory://`/`history://`: scheme variants + minting SAME (src
`tools/src/memory.rs:549`, `shell_uri.rs:180`, `path.rs:232`; blyzer
`memory.rs:567`, `shell_uri.rs:180`, `path.rs:250`); **no dedicated
MemoryResolver/HistoryResolver impl in either** (`impl Resolve` = Conflict/
NoResolver/TestResolver both, +`RemoteResolver` blyzer-only `resolver.rs:1499`).
**Better donor: src** (canonical 20-variant scheme; blyzer only if `adw://` needed).

**(4) Policy/Hooks — SAME decision core; hooks.json ONLY-IN-BLYZER.**
`HookDecision`/`is_legal_in` verbatim: src `agent/src/hooks.rs:87-118` (file
1480 LOC) vs blyzer `contract/src/hooks.rs:87-118` (file 2189 LOC); DIFF =
extraction to `omp-contract` (blyzer `agent/src/lib.rs:35` re-export).
`plugin_hooks` term: **NOT FOUND in either**; nearest equivalent
ONLY-IN-BLYZER: `ext/src/claude_hooks.rs:610-613` unsupported events
downgraded to `PluginDiagnostic::UnsupportedHookEvent` (+`:707-731
HookHandlerGap`). `hooks.json` loader **ONLY-IN-BLYZER**: `ext/src/claude_hooks.rs:1`,
`claude_plugin.rs:298,601` (src `crates/ext/src/` has 9 files vs blyzer 16:
+claude_hooks, claude_plugin, credential_grant, plugin_command, scheme, scope,
workspace_trust). **qjs/JS runner NOT FOUND in both** (qjs/quickjs/rquickjs/
boa/deno grep: no matches either tree) — "blyzer Python-only" label unverified.

**(5) Settings/skills — SAME con; skills DIFF.** `VarSpec` src
`con/src/spec.rs:81` vs blyzer `:95`; `DynamicVarSpec` src `con/src/ctx.rs:159`
vs blyzer `:276`; driver `Settings` src `driver/src/settings.rs:198` vs blyzer
`:197`. **`SkillStore` type name NOT FOUND in both** — actual types
`SkillLevel/SkillSource/Skill`: src `driver/src/discovery/skills.rs:33,41,54`
(1452 LOC) vs blyzer `:36,44,57` (2142 LOC). Discovery DIFF: same precedence
core; blyzer adds Agent Plugins + marketplace `installed_plugins.json` sources
(`skills.rs:3-10,26-29` imports `omp_ext::claude_plugin`) — **ONLY-IN-BLYZER**.
`memory://` handler: see (3), SAME.

**(6) Composite — mostly SAME or NOT FOUND in both.** "sticky": **NOT FOUND in
both**; equivalent prompt slots SAME (src `agent/src/prompt/slots.rs:284` vs
blyzer `:233`, blyzer re-exports `omp_contract::slots :25`). Roster latch
**ONLY-IN-BLYZER**: `agent/src/roster.rs:1-63` (src has only `projection.rs:33`
roster read, same in blyzer). `DeferredRegistry`: **NOT FOUND in both**;
`ToolSearch` = Anthropic codec server-tool + envd adapter only, SAME (src
`ai/src/codec/anthropic.rs:328`, `envd/src/lib.rs:62` vs blyzer `:333`, `:118`).
SQLite outbox: **NOT FOUND in both** (only tui emoji `outbox_tray`). Circuit
breaker SAME: envd `ControlRestartBreaker` src `worker.rs:3618,4242` vs blyzer
`:3864,4606`; MCP burst-breaker doc src `envd/src/mcp/manager.rs:1507` vs
blyzer `:1580`. MCP `rmcp`: **NOT FOUND in both** — hand-rolled in both.
Transports: SAME base UDS+named-pipes `rpc/src/uds.rs:13,88` (6.1 KB both) +
TCP gRPC daemon (src `app/src/daemon.rs:367` bearer-token vs blyzer `:557`);
DIFF blyzer adds TLS-TCP (`rpc/src/tls.rs` 19.7 KB vs src 1.6 KB stub;
`Transport::TlsTcp daemon.rs:574-579`) and gateway auth
(`serve/src/{policy_layer,session,identity,gateway_tokens}.rs` ONLY-IN-BLYZER;
src `serve/src/` = 4 files vs blyzer 10). **WSS/SSE transports NOT FOUND in
either** (only `SidebandFailureLayer::WebSocket` failure strings, src
`app/src/chat_voice.rs:1497` vs blyzer `:1505`). SSH russh **SAME**:
`russh 0.63, default-features=false, features=["ring","rsa"]` + `russh-sftp 2.4` —
src `Cargo.toml:204-205` = blyzer `:229-230`.

### Previous-audit claims that change

1. Subagent `Semaphore`/`max_steps` NOT FOUND — confirmed, tree-invariant.
2. Role enum NOT FOUND in blyzer — resolved as relocation to `omp-contract`.
3. `:outline` NOT FOUND — stands for both trees.
4. Hooks: qjs NOT FOUND in both; fork delta is blyzer-only `hooks.json`/
   Claude-plugin loading in `crates/ext`, plus agent→contract extraction of
   identical `HookDecision`.
5. MCP hand-rolled — extends to src (`rmcp` absent in both).
6. `memory://` handler: no dedicated resolver in *either* tree.
7. `DeferredRegistry`, SQLite outbox, sticky, WSS/SSE: NOT FOUND in both.
8. Streaming donor changes: src carries identical core at fewer LOC — prefer omp2-src for (1).

### Better donor per element

| Element | Verdict |
|---|---|
| (1) Streaming/spill | **omp2-src** (identical, smaller) |
| (2) Subagents | SAME — src if a local `SessionRole` definition is wanted |
| (3) VFS/schemes | **omp2-src** (canonical 20 variants) unless `adw://` required |
| (4) Hooks core | SAME logic; **blyzer only** for `hooks.json` Claude-plugin loader |
| (5) Settings/skills | SAME con; src smaller skills discovery; **blyzer only** for plugin/marketplace skill sources |
| (6) Transports/roster | **blyzer only** for TLS-TCP, gateway auth, roster latch; base UDS/TCP SAME; rest NOT FOUND in both |
