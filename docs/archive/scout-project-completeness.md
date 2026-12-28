---
title: "Scout: полнота проекта и карта расширения возможностей"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "снапшот полноты на 2026-12-28; карта E1-E12 свёрнута в Блоки 1-4"
domain: core
---

# Scout dossier 2/2 — Project completeness audit + capability extension map (`~/rust-agent`)

Method: read-only. Tools used: `read`/`grep`/`glob`/`codegraph_explore` (no bash/git, no builds/tests run). Sizes are sampling estimates from glob listings + last-line numbers shown by `read`/`codegraph_explore` — stated per row, not exact `wc -l`. Developer brief states HEAD `~650a861d`, PR-D packages 1–9 implemented, CI pending; that HEAD was **not** independently verified (no git tool) — see Drift D1. Markdown-doc anchors cite `file:line` where the reader showed numbers, otherwise `file §section` (line not re-verified in pass 2, parent must not treat those as line-exact).

Frozen zones (apply to every proposal below): `android/feature/*`, `android/app`, `:core:data`, `:core:native`, `crates/pi-agent` — `docs/status/unified-continuation-plan.md §Mandatory working mode.8`; legacy stack opt-in only — `Cargo.toml:17-22` (`default-members = [aragent-engine, aragent-android]`, legacy separated 2026-12-24), `android/settings.gradle.kts` (`includeLegacy` block gates `:app`, `:core:native`, `:core:data`, `feature/*`). Proposals touching a frozen zone are marked ⚠FROZEN.

## 1. Module inventory

### 1.1 Android (Gradle modules, `android/settings.gradle.kts`)

| Module | Responsibility | Key files (anchors) | Size (method) |
|---|---|---|---|
| `:agent-app` | Current app: shell, chat VM, `:server` service host, router session, diagnostics UI, prefs | `AgentChatViewModel.kt:329-333,568-570,2888-2895`; `AndroidAgentRuntime.kt:87-93,318-330`; `DiagnosticsExporter.kt:27` | ~33 kt files (glob); VM ~2,900 lines (companion at `:2887`) |
| `:core:ui` | Theme/tokens, markdown, code highlight, icons, shared components | `AragentTheme.kt:79,425-462`; `Tokens.kt:13-66`; `MetaDivider.kt:19` | 16 kt files (glob) |
| `:core:chat-ui` | Timeline cards, tool presentation, digest, footer, status bar, model picker | `ToolPresentation.kt:515-538,3332-3391`; `TurnDigest.kt:53-75,160-172`; `ChatTurnFooter.kt:121-152`; `ModelPickerSheet.kt:200` | 12 kt files (glob); `ToolPresentation.kt` ≥3,393 lines, `ChatToolCards.kt` ≥3,264 lines (codegraph last-symbol lines) |
| `:core:router-ui` | Router tab UI state + screens | `RouterModels.kt:10-30`; `RouterScreen.kt` (glob) | 6 kt files (glob) |
| `:core:diagnostics` | NDJSON logging, redaction, flight recorder, rotation | `DiagLog.kt`, `LogRedactor.kt`, `FlightRecorder.kt`, `NdjsonWriter.kt` (glob) | 6 kt files (glob); 4 test files (glob) |
| `:core:router-bridge` | Messenger IPC to `:router` process + JNI to `librouter.so` | `RouterClient.kt:122-135,194-208`; `RouterJni.kt:26-52`; `RouterService.kt:28-59`; `RouterIpc.kt:4-16` | 5 kt files (glob) |
| `:core:json` | Shared JSON accessors | `JsonAccessors.kt` (glob) | 1 kt file (glob) |
| ⚠FROZEN `:core:data`, `:core:native`, `:app`, `:feature/{chat,sessions,projects,router}` | Legacy stack, opt-in via `-PincludeLegacy=true` only | `RpcModels.kt:49-178`; `AppNavHost.kt:108-118`; legacy `AragentJni.kt` (glob) | data ~10 kt, feature chat 9 / sessions 4 / projects 4 / router 1 (glob counts) |

### 1.2 Rust workspace (`Cargo.toml:2-16` members, `:17-22` default-members)

| Crate | Responsibility | Key anchors | Portability |
|---|---|---|---|
| `aragent-engine` (default) | Portable core: ports, protocol, domain, actor, turn loop, 15 tools, edit_core/hashline | `lib.rs:1-5,30-37`; `ports.rs:1077-1122` (`Tool`), `ports.rs` 3,092 lines total (read footer); `protocol.rs:34-46,54-65,90-91`; `tools/mod.rs` registry (15 tools, read §tools/mod.rs) | Zero Android/JNI/HTTP/SQLite deps by charter — `lib.rs:1-5`, `docs/status/unified-continuation-plan.md §I.1` |
| `aragent-android` (default) | L3 adapters: workspace/store/JNI bridge/eval kernel/router client/shell/git/web_search | `eval_kernel/languages.rs:1-7`; `router.rs` (grep hits `:2283-2432` are test stubs); `bridge.rs`, `jni.rs` (glob) | Android-only by design (host side of ports) |
| ⚠FROZEN `pi-agent` | Legacy donor: providers, MCP, subagents, eval, LSP — read-only reference | `crates/pi-agent/src/eval/tool.rs:677`, `tools/ast_edit.rs:178-207` (codegraph); never an engine dep (`unified-continuation-plan.md §Mandatory.8`) | Not portable into engine |
| `aragent` (legacy, opt-in) | `arag` CLI/TUI, ACP, RPC, SQLite sessions, memory, skills, MCP, doctor | `memory_store.rs:516` (`MemoryStore`); `runtime.rs:6132,6919` (MCP registry); `acp/session.rs:896,901-944` | Legacy; separated from default build `Cargo.toml:17-22` |
| `aragent-jni` | Legacy JNI bridge + smoke tests | `tests/e2e_agent.rs:471` (`#[ignore]` live smoke) | Legacy |
| Donor crates `pi-{ast,builtins,shell,vcs,walker,iso,grep-pattern,sys}`, `vendor/{brush-core,rmcp}` | Clean reusable modules (tree-sitter ast, shell policy, gix vcs, walker, brush shell, rmcp MCP SDK) | `Cargo.toml:6-15,24-26` (patch overrides); `pi-vcs/src/git/mod.rs` (glob) | Reuse-First Gate order A/B — `unified-continuation-plan.md §II` |

### 1.3 Go router (`router-android/`)

| Piece | Contract | Anchors |
|---|---|---|
| Go router host (`librouter.so`, c-shared) | Start/stop/status JSON payloads; CPA (CLIProxyAPI) lifecycle, OAuth callback ports, OpenCode key via env | `router.go:236-295` (`startRouterPayload`, stale-key restart), `:143-150` (status payload fields); `cabi.go` (glob) |
| Kotlin bridge | UI process never links `librouter.so` directly; `:router` service process owns JNI | `RouterService.kt:28-59`; `RouterIji/RouterJni.kt:10-23` (`System.loadLibrary("router")`); `RouterIpc.kt:4-16` (Messenger `what` codes 1/2/3) |
| Engine-facing contract | Engine talks HTTP to router (`RouterConfig` base URL + key, `/v1/models`, SSE) — adapter in `aragent-android/src/router.rs`; UI talks Messenger IPC only | `crates/aragent-android/src/router.rs:2288` (`RouterConfig::new(format!("http://{stub.addr}"), "key")` in tests) |

## 2. Current seam UI ↔ backend (one full path)

| Hop | File:function (anchor) | Note |
|---|---|---|
| 1. Composer input → VM state | `AgentChatViewModel.kt:568-570` (`updateInput` → `_state.update{copy(input=text)}`); state holder `:329-333` | Draft/prefs also in VM (`DraftStore.kt`, glob) |
| 2. VM → runtime seam | `AgentRuntime.kt:12-16` (`request(raw:String):String`, `drainEvents():EventBatch`); impl `AndroidAgentRuntime.kt:318-330` (AIDL `proxy.request(raw)`, `RemoteException` → `errorResponse`) | Raw JSON string across Binder; no typed DTO on this hop (DTOs are for responses/events) |
| 3. `:server` process → JNI bridge → engine | `AndroidAgentRuntime.kt:87-93` (host doc: "never links `libaragent_android.so` in the UI process"); Rust side `aragent_engine::protocol::parse_id_only` named in `lib.rs:12-16` | Process split UI / `:server` / `:router` — `unified-continuation-plan.md §I.2` |
| 4. Engine parse + dispatch | `protocol.rs:34-46` (`parse_command`, version check), `:48-51` (`parse_params<T>`), `:54-65` (`encode_response`) | Wire version `PROTOCOL_VERSION` (`protocol.rs:38`) |
| 5. Tool validation/execution | `ports.rs:1077-1122` (`trait Tool`: `validate`/`prepare` parse-once/`execute`); registry `tools/mod.rs` (`default_registry`, 15 tools) | Parse-once `ParsedArgs` — `ports.rs:1110-1116` |
| 6. Events back | `protocol.rs:90-91` (`encode_event`, `WireEvent{v,kind:"event",event}`); Kotlin drain `AndroidAgentRuntime.kt:332+` (`drainEvents`) | Poll-based drain (VM poll constants `AgentChatViewModel.kt:2888-2891`: 120 ms active / 400 ms idle / 1000 ms background) |
| 7. Event decode → timeline state | `ProtocolEventDecoder.kt` (exists, glob; test `ProtocolEventDecoderTest.kt`, glob); `ChatStateReducer.kt` (glob, 15 `Tool` callers per codegraph) | **UI-side aggregation hotspot** (see §3) |
| 8. Presentation build | `ToolPresentation.kt:515-538` (`ToolPresentation` data class), `:3332-3391` (`detailsFactsOf`); `ToolRendererRegistry.kt:47,74` (`ToolSpec` facets) | Header/facts/diff built in Kotlin from `details` JSON |
| 9. Digest/grouping + footer render | `TurnDigest.kt:53-75` (digest DTO), `:160-172` (`summarizeTurnDigest*`); `ChatTurnFooter.kt:121-152` (time/duration/outcome, `showMetrics=true` hardcoded `:150`) | Both pure-Kotlin aggregations over `List<ToolRun>`/`ChatTurnSummary` |

DTO definition/generation: single source = Rust `protocol.rs` + `domain.rs` structs; `scripts/gen-protocol-dto.py:1-27` parses them (declaration order = output order) and emits `android/agent-app/.../ProtocolDtos.kt`; `--check` exits 1 on drift (CI-enforced per `unified-continuation-plan.md §Mandatory.3`). `session.list`/`models.list` intentionally have no typed params (`gen-protocol-dto.py:10-13`).

UI-side aggregation hotspots (backend work done in UI): `ToolPresentation.kt` (≥3,393 ln), `ChatToolCards.kt` (≥3,264 ln), `AgentChatViewModel.kt` (~2,900 ln: state + polling + session/rewind/quote logic), `TurnDigest.kt` (digest math `:160+`), `ChatTurnFooter.kt` (metric segment keys + duration math `:137-152`), `TimelineProjector.kt`/`ChatStateReducer.kt` (agent-app, glob).

## 3. Subsystem completeness + test posture

Status key: **done** = code + tests present; **partial** = code present, named pieces missing; **stub/absent** = no engine-impl (legacy-only counts as absent for the shipped stack).

| Area | Status | Code anchor | Test anchor | Drift / gap |
|---|---|---|---|---|
| Engine tools (15 builtin) | done | `tools/mod.rs` registry: read,write,edit,apply_patch,bash,glob,grep,ast_grep,todo,think,web_search,ask,ast_edit,eval,git | Inline `#[cfg(test)]` (`lib.rs:8`); `tools/mod.rs` tests §mod tests | Registry is exactly 15 — no `task`/`find`/`web_fetch`/MCP/memory/skill tools (see Extension map) |
| Edit / hashline | done | `edit_core/hashline/{snapshot,parser,apply,...}.rs` (glob); `ports.rs:40,47` (`SnapshotStore` re-export, 8 MiB cap) | `crates/pi-agent/tests/hashline_contract.rs`, `apply_patch_corpus.rs` (legacy-side); engine inline tests | Seen-line wiring shipped PR 2.5 — `docs/status/scout-vfs-integration.md §1.1` |
| AST (grep/edit/map) | partial | `tools/ast_grep.rs`, `tools/ast_edit.rs` (glob); `StagingStore` `ast_edit.rs:16,69-170` (per VFS dossier §1.2) | Legacy `pi-ast` tests (glob `crates/pi-ast/src/{map,block}.rs`) | `RepoMap`/semantic `find` not in engine registry (PR 4.2, planned) |
| Shell / eval | partial | `tools/bash.rs`, `tools/eval.rs` (glob); android eval kernel Python-only `eval_kernel/languages.rs:1-7` ("Py only… one variant") | CI `build-native-qjs` job `.github/workflows/android-apk.yml:460`; `crates/pi-agent/tests/eval_persistent.rs` (legacy) | Bidirectional NDJSON TTB (Python `@tool`) is PR 4.4 planned — `unified-continuation-plan.md:610` (grep anchor) |
| Git | partial | `tools/git.rs` + `GitPort` `ports.rs:1551-1572` (per VFS dossier §1.2); local impl over `pi-vcs` | `crates/aragent/tests/worktree_cmd.rs` (legacy CLI) | Network git via native ELF deferred — `deferred-implementation-plan.md §PR 2.5 update` (doc §anchor); undo-log outside Git deferred (same) |
| Memory / skills | absent (engine) / legacy-only | Engine: `context_build.rs:119-121` ("no skills source exists in the engine host crates… legacy `crates/aragent` skills code is not wired"); legacy `aragent/src/memory_store.rs:516`, `skills.rs` (glob) | `crates/aragent/tests/memory_cli.rs`, `local_learning.rs` (legacy) | PR 4.3/PR 4.5 planned — `unified-continuation-plan.md:600,619` |
| MCP | absent (engine) / legacy-only | Engine: no `rmcp`/MCP hits in `aragent-engine/src` (grep §3 pass); legacy `aragent/src/runtime.rs:6132,6919`, vendor `crates/vendor/rmcp` | `crates/aragent/tests/mcp_integration.rs`, `mcp_filesystem_smoke.rs` (legacy); ~46 vendor rmcp tests (glob) | Track B planned (≤3 servers) — `unified-continuation-plan.md §Track B` |
| Subagents / TaskTool | absent (engine) | No `task` tool in registry (`tools/mod.rs`); design ready: `docs/status/subagent-portability-analysis.md §Recommendation` (ArtifactStore + read-only TaskTool slice, ~900–1,400 LOC est.) | Legacy `crates/pi-agent/tests/delegation.rs`, `task_isolation_acceptance.rs` ⚠FROZEN donor only | PR 4.0/4.7a planned — `unified-continuation-plan.md:561` |
| Diagnostics / logging | done (PR-L) | `:core:diagnostics` (`DiagLog/LogRedactor/FlightRecorder/NdjsonWriter`, glob); `DiagnosticsExporter.kt:27`, `DiagnosticsZipWriter.kt:23-41`; router log passthrough per `master-plan-pr-l-pr-d-2026-12-28.md §III.5` (doc anchor) | `core/diagnostics/src/test/.../{DiagLog,LogRedactor,FlightRecorder,NdjsonWriter}Test.kt` (glob); `DiagnosticsExporterTest.kt` (glob) | Rust `tracing` NDJSON subscriber in `aragent-android/src/log.rs` claimed by PR-L §II.2 (doc anchor) — not re-verified line-by-line in this pass |
| Android UI chat | partial | `:core:chat-ui` + `:agent-app` (see §1.1); PR-D packages 1–9 per developer brief | `chat-ui` 15 test files, `agent-app` 28 test files (glob) | Remaining mockup gaps listed in `docs/status/pr-d-mockup-audit-2026-12-28.md §Остающиеся расхождения` — but see Drift D4: audit predates packages, parts already fixed |
| Settings / models / ask | partial | `ModelPickerSheet.kt:200`; `AskCoordinator.kt:25`; `AgentPreferences.kt` (glob); **no** `settings.catalog`/`settings.set`/`aragent://session` anywhere in engine/android (grep: no matches) | `ModelPickerLogicTest.kt`, `AskCoordinatorTest.kt`, `AgentPreferencesTest.kt` (glob) | Catalog-driven settings = PR 4.6 planned — `unified-continuation-plan.md:629` |
| Router / Go | done | `router.go:236-295`; `RouterJni.kt:26-52`; `RouterService.kt:92-106` | `router_test.go` (45.8 KB file, root listing); CI `go test ./...` `android-apk.yml:235,240` | — |
| Protocol / DTO | done | `protocol.rs:34-91`; `scripts/gen-protocol-dto.py:1-27` | `ProtocolDtosTest.kt`, `ProtocolEventDecoderTest.kt` (glob); `--check` in local gate (`unified-continuation-plan.md §Mandatory.3`) | Hand-written legacy DTOs also exist ⚠FROZEN `:core:data/.../RpcModels.kt:49-178` — duplication risk only if legacy re-enabled |
| CI / release | partial | Single CI `.github/workflows/android-apk.yml` (jobs `:35,77,118,149,194,615,1057,1116,1182`) + `docs-lint.yml` (glob) | — | e14 release qualification `in_progress` (`specs/release-plan.yaml` e14, doc anchor); PR-D CI pending per developer brief |

Test posture (counts = file counts from glob, **not run**):

| Surface | Runner | Evidence |
|---|---|---|
| Rust host (engine+android) | `cargo nextest` matrix | `android-apk.yml:67-77,113-116` |
| Rust lint | rustfmt + clippy gating | `android-apk.yml:118-147` |
| Go router | `go test ./...` + targeted metadata test | `android-apk.yml:235,240` |
| Kotlin unit (JVM) | Gradle `:test` per-module matrix | `android-apk.yml:1116-1179`; ~56 test files total (glob: agent-app 28, chat-ui 15, ui 5, diagnostics 4, router-ui 1, data 1⚠, json 1, feature/router 1⚠) |
| Kotlin lint | ktlint+detekt (baseline file `.github/detekt-baseline.xml`) | `android-apk.yml:149-192` |
| Rust legacy suites | file presence only (not in default CI matrix): `crates/aragent/tests/` ~43 files, `crates/pi-agent/tests/` ~36 + `utok/tests/` 6 (glob) | Opt-in `-p` builds only (`Cargo.toml:17-22`) |

`#[ignore]`/flaky: exactly one `#[ignore]` found — `crates/aragent-jni/tests/e2e_agent.rs:471` (live 9Router smoke, env-gated). No `@Ignore` in Android tests found (grep over `crates;android;router-android` returned only `Disabled*` enums/comments, e.g. `bash.rs:193,426` `timeoutDisabled` field — false positives). No `[flaky]` markers found; the word "flaky" appears only in test fixture strings (`memory_store.rs:2658-2667`).

Coverage gaps vs risk: (a) **90 Hz UI** — `FrameMetricsMonitor.kt` + `RamProfileTest.kt` exist (glob), but **zero** `androidTest`/instrumentation files in glob and `specs/state.yaml §handoff` records "Device/screenshot verification not performed" — jank claims are JVM-test-only. (b) **Engine correctness** — strong inline+nextest posture, but live-device gates for e10/e11 remain open (`specs/release-plan.yaml` e10/e11 `gates: live_device_proof`, doc anchor). (c) **Security** — redaction/doctor/trust-store suites exist in legacy tests (`trust_store.rs`, `security_scan_contract.rs`, glob); engine-side policy tests are inline only, no dedicated `tests/` dir in `aragent-engine` (glob: none).

### Done-vs-claimed drift (explicit)

| # | Claim (source) | Code reality | Verdict |
|---|---|---|---|
| D1 | `specs/state.yaml:5-6` "head: 9c7badd, branch feat/android-apk", `next_skill: release-branch` | Developer brief: HEAD `~650a861d`, PR-D packages 1–9 done, CI pending | **Stale** — state.yaml not updated for PR-L/PR-D line |
| D2 | `docs/status/deferred-implementation-plan.md §PR 2.4/2.5 update`: "final review + exact-SHA CI pending… run-id не записан" | `unified-continuation-plan.md:16-27`: PR 2.4/2.5 CLOSED, verified CI `52121037351`/`52253693488` (18 jobs) | **Superseded** — deferred doc is the older snapshot; unified plan wins per `docs/README.md:52` (forward-plan pointer) |
| D3 | `master-plan-pr-l-pr-d-2026-12-28.md §III.3`: "`detailsFactsOf` (`ToolPresentation.kt:3137`)" + regex `grepSkippedCount` at `:1321-1323` to remove | Code: `detailsFactsOf` at `ToolPresentation.kt:3332-3391`, already field-based (`exitCode`/`timedOut`/`failedIndex` …) | **Anchor stale** (line moved ~+195); regex-removal item needs re-check at current lines before work |
| D4 | `pr-d-mockup-audit-2026-12-28.md §Остающиеся расхождения`: "Нет отдельного `--err-surface`", "Лишняя ступень `surfaceContainer`" | Code: `errSurface` exists `AragentTheme.kt:79,180,210,238`; ladder comment `:431-433` + `surfaceContainerLow == surfaceContainer == #17171C` at `:461-462` (alias, same color) | **Audit partially stale** — err-surface landed (Package 9); extra step neutralized by alias but MD3 role still present |
| D5 | `README.md §Observed verification`: CI text mentions merged workflows, run `45956391946` | `unified-continuation-plan.md:16-27` cites newer runs `52121037351`, `52253693488` | **README older** — both agree former `agent-ci.yml` merged 2026-12-27 |
| D6 | `specs/release-plan.yaml`: e02–e09, e12, e13 `status: done` | Same file: e01, e10, e11, e14, e15 `in_progress`; e10/e11 gated on live-device proof | **"Done" = CI-green only** for e02–e09 by that file's own notes; device proof explicitly still pending — do not read as device-verified |
| D7 | `docs/README.md` status table: `file-icons-research.md` — "код не начат" | `FileIcons.kt` present in `:core:ui` (glob) + `FileIconsTest.kt` (glob) | **Stale** — icons implemented after research snapshot |
| D8 | Phase 2 (PR 4.0–4.6) in `unified-continuation-plan.md:559-642` reads as roadmap | Verified absent in engine: no TaskTool/ArtifactStore/web_fetch/find/MCP/memory/skills/settings.catalog (§3 table) | **Plan, not implementation** — no drift, but must not be cited as done |
| D9 | `docs/README.md:15-19`: "Код и тесты — единственный источник фактического состояния" | Consistent with D1–D7 above | Use code anchors in this dossier over plan prose |

## 4. Logic misplacement + redistribution recommendation

### 4.1 Misplacement findings

| Logic piece | Current file:line | Why misplaced | Severity | Proposed home | Migration risk / first step |
|---|---|---|---|---|---|
| Tool header/facts/diff building (`detailsFactsOf`, collapsed input, diff lines) | `ToolPresentation.kt:515-538,3332-3391` | UI re-derives backend semantics (exit codes, failedIndex, xd-device shapes) from raw `details` JSON; every engine `details` change silently breaks Kotlin | High | Engine emits typed `facts[]`/`header` hints in `details` (port already returns `ToolExecution::with_details` `ports.rs:1049`); Kotlin only formats | Additive field first; Kotlin falls back to current parser 1 release |
| Turn digest aggregation (counts, fixed-error matching, changed files) | `TurnDigest.kt:53-75,160-172` | Backend turn semantics (what counts as "fixed", changed-file set) recomputed in UI; diverges from engine `turn_summaries` fold (`ports.rs:33-36` re-exports) | High | Engine `session.stats`/`turn_summaries` fold already exists — extend payload, UI renders | Ship stats v2 field; delete Kotlin classifier after parity test |
| Footer metrics (duration, token segments, cache/rate) | `ChatTurnFooter.kt:137-152` (`finishedAt-startedAt`, `showMetrics=true` hardcoded) | Wall-clock math + outcome labels in composable; cache-token semantics decided UI-side (cf. `cache-tokens-audit-2026-12-28.md` in `docs/status/`, glob) | Medium | Engine turn summary carries `durationMs`+usage segments; UI formats only | Add fields to existing summary DTO (regen via `gen-protocol-dto.py:1-27`) |
| Ask / model / settings state | `AskCoordinator.kt:25`; `ModelPickerSheet.kt:200`; `AgentPreferences.kt` (glob); no `settings.catalog` (grep no-match) | Settings live in DataStore/UI prefs with no engine catalog — engine defaults and UI prefs can drift (PR 4.6 exists precisely for this) | Medium | Engine `settings.catalog`/`settings.set` RPC (planned `unified-continuation-plan.md:629`); UI keeps only presentation prefs | Catalog read-only slice first |
| Diagnostics export (zip assembly, redaction at pack time) | `DiagnosticsExporter.kt:27`; `DiagnosticsZipWriter.kt:23-41`; `AgentDiagnosticsScreen.kt:224` | Mostly correctly placed (Android files/processes), **but** merge-timeline semantics duplicated with `:core:diagnostics` writer | Low | Keep in `:core:diagnostics` consumer (`agent-app`); single redactor (`LogRedactor`, glob) already single-sourced | No move; add parity test exporter vs writer |
| Theme/token logic (ladder, errSurface, radii) | `AragentTheme.kt:431-462`; `Tokens.kt:13-66` | Correctly UI-side; risk is drift vs mockup rules, not placement | Low | Stay; Package 9 aliasing (`:461-462`) is the smell — collapse role when a free MD3 slot exists | Token-only change, screenshot-verified |
| Command/tool dispatch (raw JSON string over Binder) | `AgentRuntime.kt:12-16`; `AndroidAgentRuntime.kt:318-330` | Untyped `String` hop means VM string-builds commands that engine re-parses; DTO gen (`gen-protocol-dto.py`) covers responses, not requests | Medium | Typed request DTOs from same generator (extend script input to command enums) | ⚠ touches `:server` bridge only, not frozen zones; Binder budget watch (512 KiB, `unified-continuation-plan.md §I.4`) |
| Error mapping / localization of engine errors | `AndroidAgentRuntime.kt:322-330` (collapses `RemoteException`→"server connection lost", `Throwable`→"runtime request failed"); engine codes in `protocol.rs:54-65` (`ApiError.code`) | UI shows generic strings; engine `ErrorCode` lost at hop 2 — user cannot distinguish auth/rate-limit/validation | High | Pass `ApiError` through `errorResponse` payload; map code→string resource in UI (pattern exists: `RouterErrorCodes` `RouterModels.kt:24-30`) | Additive: include code in existing error JSON |
| Event aggregation (timeline rows, tool upsert, todo coalescing) | `ChatStateReducer.kt`, `TimelineProjector.kt` (glob; 15 `Tool` callers, codegraph) | Mirrors engine journal folds (`ports.rs:33-36` `project_timeline`); two implementations of same projection | Medium | Engine fold is source of truth for persisted replay; UI reducer only for live deltas — document split, add replay-parity test | Test-first; no code move in slice 1 |
| Router status parsing (UI) | `android/core/router-ui/.../RouterStatusParser.kt` (glob) + `RouterSessionController.kt` (glob) | Go payload parsed twice (bridge + UI models `RouterModels.kt:32-37`) | Low | Single parser in `:core:router-bridge`, UI consumes `RouterStatusSnapshot` | Mechanical dedup |

### 4.2 Target split

- **Engine (pure, headless-testable):** tool semantics + typed `details.facts[]` (§4.1 row 1), turn stats/digest payloads (row 2/3), settings catalog (row 4), error codes (row 8), ArtifactStore/OutputSink ports (Extension E1). All behind existing ports (`ports.rs:1077-1122` Tool, `Workspace` `ports.rs:484-620` per VFS dossier).
- **Android host/bridge (`aragent-android` + `:core:router-bridge` + `agent-app` runtime classes):** process/filesystem/SQLite/JNI adapters only. `AndroidAgentRuntime.kt:87-93` already states the rule — keep it.
- **UI (typed-state → pixels only):** format `facts[]`, render digest/footer from engine payloads, map error codes → `strings.xml`. Deletes the `detailsFactsOf` field-name knowledge (`ToolPresentation.kt:3353-3389`).

### 4.3 What NOT to move (evidence)

- Theme/tokens/fonts/icons stay UI — no backend consumer exists; `AragentTheme.kt:431-462` is presentation by definition.
- Diagnostics zip/redaction stays Android host — it needs `filesDir`, process memory, FileProvider (`DiagnosticsExporter.kt:27` takes `Context`); engine must stay Android-free (`lib.rs:1-5`).
- Router Go lifecycle stays in `:router` process — isolating `librouter.so` load failure from UI is the design (`RouterService.kt:52-58` catch → `ERROR_LIBRARY`); moving into engine would couple engine to Go/CPA.
- Legacy `MemoryStore`/MCP/skills in `crates/aragent` (`memory_store.rs:516`, `runtime.rs:6132`) must **not** be depended on by engine — Reuse-First clause: port clean modules behind ports, reject wholesale closure (`unified-continuation-plan.md §II`, `subagent-portability-analysis.md §Findings`).

## 5. Capability extension map (ranked value/effort/risk)

Ranking: value ÷ (effort×risk). "First slice" = smallest shippable step. ⚠FROZEN marks slices touching frozen zones.

| # | Capability | Current anchor | Missing piece | First slice | Value/Effort/Risk |
|---|---|---|---|---|---|
| E1 | **ArtifactStore + OutputSink + read-only TaskTool (PR 4.0/4.7a)** | Absent in registry (`tools/mod.rs`); ready design `subagent-portability-analysis.md §Recommendation` (~900–1,400 LOC est.); `StagingStore ast_edit.rs:69-170` is the in-engine precedent for a bounded store | `ArtifactStore` port + `artifact://` read branch + `AgentRole` + per-actor registry + `TaskTool{explorer,reviewer}` semaphore-2 | ArtifactStore port + spill for bash/eval overflow only (no subagents yet); prove with engine tests | **High** — unblocks E2/E3/E5; risk contained (ephemeral writer, no protocol change per design doc) |
| E2 | **Typed tool facts in engine `details`** (§4.1 row 1) | Kotlin re-parse `ToolPresentation.kt:3332-3391`; engine `with_details` `ports.rs:1049` | `facts: [{kind,text,icon?}]` emitted by each tool | Emit for bash/eval/git only; Kotlin prefers typed facts, falls back to parser | **High/Low** — pure additive, deletes fragile Kotlin field knowledge |
| E3 | **VFS internal-URL router in engine** | Donor core `crates/pi-agent/src/tools/internal_urls.rs:49-50,67-90,218-245,355-365` ⚠FROZEN as dep (port code, don't depend); verdict `scout-vfs-integration.md §2` (TerminalUrl/Handler core portable, cut ssh/mcp handlers); selector grammar upstream `read-selector.ts:107-195` (per dossier §3.2) | `InternalUrl`/`ProtocolHandler`/`InternalUrlRouter` in engine behind `Workspace` port (`ports.rs:484-620`); `path:sel` collision rules | Read-only `artifact://` + `local://` handlers; mutating tools refuse selectors (dossier §3.2 step 5) | **High/Med** — unblocks skill/memory/git URLs; collision risk is the main hazard |
| E4 | **Engine error-code passthrough + localized mapping** (§4.1 row 8) | Collapse at `AndroidAgentRuntime.kt:322-330`; pattern `RouterErrorCodes RouterModels.kt:24-30` | `ApiError.code` in Binder error payload | Include code field; map 6 common codes to strings; others generic+code shown in diagnostics | **High/Low** — smallest UX-trust win available |
| E5 | **`web_fetch` + `find` tools (PR 4.2)** | Absent in registry; plan `unified-continuation-plan.md:587` (SSRF post-DNS, 4 MiB cap, spill to E1) | HTML→markdown in host, SSRF guard, `GitPort` cascade + `pi-walker` | `web_fetch` read-only via existing `router/tls.rs` adapter (glob), spill reuses E1 | Med-High/Med — needs E1 for spill |
| E6 | **`settings.catalog` RPC + catalog Settings UI (PR 4.6)** | No catalog (grep no-match §3); prefs in `AgentPreferences.kt` (glob) | Engine catalog struct + `settings.set` + live reload; Global/Project scopes | Read-only catalog endpoint + Settings screen renders it; writes follow | Med/Med — ⚠ UI part in `agent-app` (not frozen), keep out of `android/app` |
| E7 | **Skills store + explicit import (PR 4.3)** | Legacy `crates/aragent/src/skills.rs` (glob); engine explicitly unwired `context_build.rs:119-121` | `SkillStore` port, `skill://` handler (E3), ≤4 KiB index budget | Read-only skill listing in context build; import UI later | Med/Med — depends E3 for `skill://` |
| E8 | **Memory store port (PR 4.5)** | Legacy `memory_store.rs:516`; plan `unified-continuation-plan.md:619` (FTS5, **must add missing `facts_au` trigger** — plan's own warning) | Engine `MemoryPort`, `memory://` handler (E3), session_search over journal | Port store + `retain/recall` tools in android crate; no embeddings v1 | Med/High — trigger bug + FTS5 rusqlite dep in host only |
| E9 | **Python bidirectional TTB + hooks on qjs (PR 4.4)** | Kernel Py-only `eval_kernel/languages.rs:1-7`; plan `:610` | NDJSON `tool_call/tool_result` loop via `ActorToolInvoker` (`ports.rs:976-977`); hooks.json execution with Security Gate | Python `@tool` round-trip for one builtin tool | Med/High — security gate is the risk, gate first |
| E10 | **MCP client in android host (Track B)** | Vendor `rmcp` present (`Cargo.toml:24-26` patch); legacy registry `runtime.rs:6132` | `McpPort` in engine + rmcp impl in `aragent-android`, ≤3 servers, scoped tools | One stdio server, read-only tools, approval-gated | Med/High — supply-chain + prompt-injection surface; D83 audit per server |
| E11 | **PR-D remaining visual gaps** | List: `pr-d-mockup-audit-2026-12-28.md §Остающиеся расхождения` (behavior) — **re-verify against D4** before scheduling; code today `ChatToolCards.kt`, `TurnDigest.kt:427-443` | Per audit: tool icons per-tool, read/glob/grep bodies, live spinner, footer SVG arrows, FullTextDialog (Package 1 decided: single ↗ in header) | Package-1 items only (decided in audit §Package 1): one ↗ button, dialog stack layout | Med/Low per item — batch by package, screenshot-verify (device proof currently absent, §3) |
| E12 | **Device verification harness** | Gap §3: no `androidTest`, "Device/screenshot verification not performed" (`specs/state.yaml §handoff`) | One instrumentation smoke (launch, send prompt via fake runtime, screenshot timeline) + FrameMetrics budget assert | JVM-only frame-budget test using existing `FrameMetricsMonitor.kt` (glob) first; device later | **High/Low** — cheapest risk reduction for 90 Hz claims |

Frozen-zone conflicts: E3/E7/E8 port *code patterns* from ⚠FROZEN `pi-agent`/`aragent` — allowed as clean-room port behind ports (`unified-continuation-plan.md §II` order B), forbidden as crate dependency. E6/E11 must land in `agent-app`/`:core:chat-ui`, never `android/app`/`feature/*`. No extension item requires editing ⚠FROZEN `:core:data`/`:core:native` — legacy DTOs there stay frozen duplicates until legacy is deleted by owner decision.

## 6. Risks / blockers (anchored only)

| Risk | Anchor | Consequence |
|---|---|---|
| Stale status docs mislead scheduling | D1–D5 (§3): `specs/state.yaml:5-6`, deferred-plan vs unified-plan CI claims | Next agent works from wrong HEAD/CI picture; re-sync state.yaml first |
| Live-device proof gates open for e10/e11 (+e01 R0.4 Termux run pending) | `specs/release-plan.yaml` e01/e10/e11 notes+gates (doc anchor); `release-plan.yaml:5-8` ordering rules quoted in read | e14 (0.2.0) cannot close; durable-runtime claims stay CI-only |
| PR-D audit partially stale (D4) | `AragentTheme.kt:79,180,210,238,461-462` vs audit "no err-surface" | Scheduling E11 from audit verbatim would re-do landed Package 9 work |
| Kotlin↔engine `details` contract is stringly-typed | `ToolPresentation.kt:3353-3389` field names (`wallTimeMs`, `failedIndex`, xd-shapes) | Silent UI breakage on any tool `details` rename; E2 mitigates |
| Untyped Binder request hop loses error codes | `AgentRuntime.kt:12-16`; `AndroidAgentRuntime.kt:322-330` | Misdiagnosed failures; E4 mitigates |
| Memory FTS5 trigger defect carried in plan | `unified-continuation-plan.md:619` ("must add missing `facts_au` trigger") | E8 must fix before port, not after |
| Hooks/TTSR bypass surface | Security Gate `unified-continuation-plan.md §I.6` (hooks cannot return `allow`; `.aragent/hooks/` writes always Approval+diff) | E9 blocked until gate implemented in engine `HookPipeline` (`hooks.rs`, glob) |
| Legacy stack is compile-weight without CI cover | `Cargo.toml:17-22` default-members excludes legacy; `crates/aragent/tests/` ~43 files not in nextest matrix (`android-apk.yml:70,116` default crates) | Legacy tests rot silently; either add opt-in CI leg or accept donor-only status explicitly |
| 90 Hz / RAM claims rest on JVM tests only | §3 test posture (no instrumentation glob hits); budgets `unified-continuation-plan.md §I.3-4` | E12 first slice is the cheapest honest evidence available |
