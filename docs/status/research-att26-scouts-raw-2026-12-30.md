---
title: "Скауты ресёрча ATT-26 целиком (ResearchB1..ResearchB6)"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Скауты ресёрча ATT-26 — целиком, без переписывания

Read-only выходы шести скаутов (HEAD 307d1864, 2026-12-30; agent://ResearchB1..B6), записаны дословно программной копией read agent:// без редактуры.

## ResearchB1 (agent://ResearchB1)

# Block 1 — Post-audit @ `307d1864` (verified `git log` HEAD `307d1864`; read-only, no edits/builds)

## (1) Subcompose / BoxWithConstraints / uncached measure in lazy items

| Site | Scope | Cached? | Risk |
|---|---|---|---|
| `SubcomposeLayout` literal | rg `android/core/chat-ui`+`agent-app`: **0 hits** | — | Only indirect via `BoxWithConstraints` (foundation impl subcomposes) |
| `ToolContainer.kt:429` `BoxWithConstraints` → `rememberToolHeaderLayout:540-654` measures title/pills/`\|`/task/warning/input at `:567-578,583-606` | **Lazy item** (`StandaloneToolCard`/`DigestToolRow`, dispatch `AgentChatScreen.kt:1775-1836`) | **NO — misnamed `remember*`, no `remember{}` inside; remeasures every recomposition** | **High**: every streaming tick recomposes header → ~6-10 `measure()`/card |
| `ToolContainer.kt:663-720` `ToolHeader.measure:699` | Lazy item | Yes (`remember(inputText,…,measurer,density):669-674`) | Low |
| `ChatTurnFooter.kt:245` `BoxWithConstraints`, measures `:258,263-268` outside any `remember` | **Lazy item** (`TurnFooter`, `AgentChatScreen:1836`) | **NO** | **High if footer recomposes**: time+≤4 segments per recomposition; mitigated only by summary stability |
| `TurnDigest.kt:673` `BoxWithConstraints` in `digestGroupSummaryText`, measures `:702-728` | **Lazy item** (`TurnDigestHeaderRow:562ff`) | Yes — `remember(entries,entryLabels,spec,availablePx):676-679` | Medium: `BoxWithConstraints` re-subcomposes on width change (rotation/scrollbar) |
| `ChatToolCards.kt:1244` `StartTruncatingPathText` BoxWithConstraints + binary-search measures `:1257ff` | Lazy item (tool card bodies) | Yes — `remember(path,maxWidthPx,style):1247` | Low/med (first-compose cost only) |
| `ChatToolCards.kt:2187` `collapsedOutputOverflow`: measures **every line** of `outputFullText` | Lazy item (generic tool card) | Yes — `remember(outputFullText,…):2178-2183`, but uncapped line count | **Medium**: huge outputs → O(lines) first compose inside lazy item |
| `ChatToolCards.kt:2790` grep gutter, `:3114` line-number gutter (`remember:3109-3125`), `:3184` | Lazy item (expanded bodies only) | Yes (`remember(lineCount,measurer,density)`) | Low |
| `ChatTimelineComponents.kt:163` user-bubble `BoxWithConstraints` | Lazy item (`TimelineMessage`) | n/a (no measure) | Low-med: pure subcompose overhead ×N bubbles |
| `ContextUsedPopup.kt:312`, `AgentChatScreen.kt:825` TopBar meter, `FullViewSheet.kt:322,348` (dialog) | **Not lazy items** (popup/topbar/dialog) | Yes (`remember` `:322/:348` digit/candidates) | None for feed jank |

Fix priority: wrap `ToolContainer:540` body in `remember(totalWidthPx,title,…,expanded)` and footer measures in `remember(orderedKeys,segmentsByKey,…)`. Existing test anchors: `ChatTurnFooterMetricsTest`, `ComposerPanelTest` (unit, `src/test`).

## (2) Foundation version + `LazyLayoutCacheWindow`

- `android/gradle/libs.versions.toml:4` `composeBom="2026.12.00"`; `:35-37` foundation unversioned via BOM. In-repo mapping evidence: `AragentTheme.kt:347-350` “Available since Compose 1.13 (BOM 2026.12.00)” ⇒ **foundation 1.13.x**.
- Wiring (only site in `android/`): `AgentChatScreen.kt:1594-1596` `val feedCacheWindow = remember { LazyLayoutCacheWindow(ahead=150.dp, behind=100.dp) }`, `:1597-1599` passed as `LazyColumn(cacheWindow=…)` — **correct placement for 1.13** (stable `LazyColumn` param; pre-1.13 it belonged on `rememberLazyListState`). No `isNonScrollCachingEnabled` ⇒ default (non-scroll retention off).
- Policy math risk: fixed `150.dp` ahead is **below the 1.13 default** (clamped 10–50% of viewport ≈ up to ~400dp on phones) → less prefetch headroom during fast flings at 90–120Hz; `behind=100.dp` retains ~1 short row behind. `remember{}` no keys is safe (Dp values immutable). Other `LazyColumn`s (`FullViewSheet.kt:410`, `ModelPickerSheet.kt:401`, `AgentSheets.kt:1463`) use defaults — inconsistent but harmless. Recommendation: fractions (`aheadFraction=0.5f, behindFraction=0.2f`) or raise ahead to ≥50% viewport if fling jank observed; measure before/after (no build done here).

## (3) FullViewSheet swipe-down

**Premise false: it is not a `ModalBottomSheet`.** `FullViewSheet.kt:103-127` renders `FullScreenDialog` → `Templates.kt:59-74` `Dialog(usePlatformDefaultWidth=false)` + full-size `Surface`. No `SheetState`, `skipPartiallyExpanded`, `confirmValueChange`, or drag handling anywhere in the file. Swipe-down therefore cannot dismiss: code body is `LazyColumn:410` inside optional `horizontalScroll:405-409`; markdown body `verticalScroll:213-220` (`FullViewActiveBody`). Neither has a `NestedScrollConnection` to a sheet; overscroll at edges goes nowhere. Dismiss = header × (`Templates.kt:113-124`) / back / outside-click (unreachable, full-size). Real sheets exist elsewhere (`AgentSheets.kt:727-729,1419,1454,1875`, `ModelPickerSheet.kt:318-320`, all `skipPartiallyExpanded=true`) — if the complaint came from those, inner `LazyColumn`s there *do* compete with sheet drag (no `nestedScroll` chaining observed), but that is not FullView.

## (4) ComposerPanel / ChatComposerCore draft sync

Dual-source design: VM `state.input` is truth (`AgentChatViewModel.kt:808-810` plain copy); local `TextFieldValue` in `ChatComposerCore.kt:199-215` (`remember{}` **not keyed** by session/draft, `syncedDraft`, `SideEffect` clamps `selection.end.coerceIn(0,draft.length)`, `composition=null`).

- **Quote `> …` (cursor jump, confirmed mechanism)**: `quoteMessageInput` prepends (`MessageActionBar.kt:125-133`, cap `:114-121`) via VM `quoteMessage:2041-2047`. `SideEffect:208-214` keeps the *old absolute* offset → cursor lands inside the inserted quote prefix (off by quote length); IME composition killed.
- **`@` insertion**: `replaceAtToken:654-655` = `draft[0,atIndex)+"@"+path+" "` computed from whole-draft `atToken:646-652` (last `@`, whitespace-free tail), ignoring cursor. Text after cursor *within* the token is discarded; post-insert cursor = clamped old end (mid-path), not after trailing space.
- **Slash**: select → `onDraftChange("")` (`:302-306`) — safe (clamp→0). Slash detection `slashQuery:640-642` requires whole draft `/query`.
- **Session-switch restore**: `DraftStore.kt:12-23` in-memory map only (lost on process death); saved at `:758,1631,1952,2475,2630`, restored `input=draftForOpen.first:1650`. Since `fieldValue` is unkeyed, restore flows through the same clamp path → cursor = old-session offset clamped into new draft (mid-text surprise). IME-hide effect `:218-232` then parks cursor at end on next keyboard close.
- **Overwrite risk**: low for plain typing (`onValueChange:354-357` mirrors immediately, VM never transforms), but external replace sets `composition=null` — can drop/dupe IME composing text (e.g. CJK). Optimistic send `:175-187` (clear→`onSend`→restore on false) relies on synchronous main-thread VM reads (`AgentChatScreen:2288-2289` re-`updateInput(text)` before `sendMessage()`).
- **DraftStore**: overwrite-on-save only, no length bound; `saveCurrent` no-ops when `sessionId` blank (`DraftStore.kt:16-17`).

## (5) ChatTurnFooter tokens / TPS / false Interrupted

- **↑in clean?** Segments: `in`=ArrowUpward/`tokensIn`, `out`=ArrowDownward, `cache`=FloppyDisk/`cacheRead`, `speed` (`ChatTurnFooter.kt:193-240`; keys `:109-126`). Value = `messagePromptTokens(tokensIn)=tokensIn.coerceAtLeast(0)` (`ChatTimelineComponents.kt:583-585`) — **no subtraction anywhere** (rg `tokensIn-cacheRead`: 0 hits). Separate sums upstream: `ProtocolEventDecoder.kt:293-295`, `TimelineProjector.kt:841-843`. So ↑in shows engine-reported `input_tokens` verbatim; disjointness from `cache_read_tokens` is delegated to engine/protocol invariant (`total=input+cache`), host does not derive it. If a provider fold ever reports inclusive `prompt_tokens`, ↑in double-counts vs cache segment — engine-side risk, not fixable host-side without violating invariant.
- **TPS**: `turnFooterRate = tokensOut*1000/requestDurationMs` (`ChatTurnFooter.kt:98-109`), where `requestDurationMs` = **sum of per-request stream durations** (local sum `TimelineProjector.kt:1224`; engine `durationMs` verbatim `:1252`) — *not* wall-clock turn elapsed (excludes tool/TTFT gaps). **Final-only**: footer row exists only for settled turns (`ChatModels.kt:325-…` summary null while active; projector zeroes `tokensPerSecond=null:845` for streaming composites). No live TPS in footer.
- **False `Interrupted/Прервано`**: footer renders **no badge** (`ChatTurnFooter.kt:158-164` doc; outcome only picks timestamp `:76-84` — non-Completed ⇒ *start* time, mimicking “unfinished”). String `R.string.interrupted` has **zero main usages**. Static repro both paths: (a) engine-authoritative: `crates/aragent-engine/src/ports/folds.rs:497-518` marks any seen-user, unfinished turn `status="interrupted"` on *every* fold (incl. live mid-turn snapshots); host accepts verbatim when `status!="open"` (`TimelineProjector.kt:1244-1271`) → mid-turn/settled-looking footer with `Interrupted`; (b) local fallback: cancel-notice text prefixed `"interrupted: …"` (`TimelineProjector.kt:281-292`) → `hasInterrupted:1214-1220` → `localOutcome` precedence Failed>Interrupted>Cancelled (`:1283-1295`) mislabels plain cancels. Cancel notices render nothing (`AgentChatScreen.kt:2505-2506` returns early) — harm today is wrong timestamp + wrong stored outcome, worsened if a badge is reintroduced.

## (6) Legacy bugs verdicts

| Bug | Verdict | Evidence |
|---|---|---|
| (×)=DENY ApprovalSheet | **OPEN** | × `AgentSheets.kt:483-486` → `onDismiss` wired `AgentChatScreen.kt:2203` `viewModel::dismissApproval` → `AskCoordinator.kt:232-233` `respondApproval(DENY)` (blank reason, no confirm). Inconsistent with swipe-to-minimize `AgentSheets.kt:418,456-458` |
| Ask overwrite | **OPEN** | `onAskRequested:140-167` unconditionally `copy(ask=new)`; no queue (cf. approvals `enqueueApproval:38-68`) and **no cancel sent for overwritten id** — engine gate orphaned; `askGeneration++` only fences late responses |
| Ghost ask(cancelled=true) | **OPEN** | `cancelAskWithoutCard:190-201` fires/cancels for empty (`:168-175`) & malformed (`:180-188`) asks even when a valid ask is pending (`suppressOutcome` only silences outcome `:323-329`) |
| Running tools on disconnect | **OPEN** | `disconnect():757-782` & `onCleared:785-794` copy only flags/sessionInfo; `timeline` untouched ⇒ `tool.running` spinners persist until resync rebuild. Ask/approval also not nulled in disconnect copy |
| Missing 15s fence in AskCoordinator | **OPEN** | No `withTimeout` in `AskCoordinator.kt`; `respondAsk:278-291`/`launchAskResponse:293-358`/`respondApproval:202-230` unbounded `sendRequest`; hung transport leaks `inFlightAsk*` (`finally:353-357` never runs). Cf. VM probe `SESSION_STATUS_PROBE_TIMEOUT_MS=5_000:3916` |
| Raw Rewind dialog | **OPEN (debt)** | Raw `AlertDialog:319` (`AgentChatScreen.kt`), icon-only confirm/dismiss `IconButton`s `:437-462`, preview raw `Text+verticalScroll:404-411`; functional (modes/preview `:265-317`) but bypasses `FullScreenDialog`/PromptCard shells |
| Missed `user.message` increment | **FIXED** (live paths) | Non-running send `+1:2106`; journaled else-branch `+1:3245` (covers queued steer — deliberately not counted at send `:2074-2088`, abort-dropped never journaled); failure restore `-1:2232` guarded for queued (`:2228-2231`). Residual: `sessionStats==null ⇒ ?.copy` silently no-ops everywhere |
| Unglued showSnackbar | **FIXED** | Copy: `rememberClipboardCopy` launches then `afterCopy` (`Templates.kt:186-199` → `AgentChatScreen:295`); fork/quote/rewind `scope.launch{showSnackbar}` `:300-307,443-445`; host attached `:526`. Residual: fire-and-forget launches serialize in `SnackbarHostState` (delayed, not lost) |

## (7a) Steer mini-bar + Todo/status + steer-mode distinction

Current pieces: queued steers render as full-width chips *inside* composer (`ChatComposerCore.kt:323-342,760-790`); `TodoFloatingBar` sits above banners (`AgentChatScreen.kt:1927-1945`, gated running+active-todo); banners/approval/ask stack `:1955-2260` just above `ComposerPanel:2260` (frame: editor/divider/status `ComposerPanel.kt:68-76`).

Cleanest design (host-side only, engine untouched):
1. Add `steerBar` slot to `ComposerPanel` (new param above `editorRow`, inside frame so border/IME padding inherited) **or** render in screen `Column` immediately before `ComposerPanel:2260` next to `TodoFloatingBar` — prefer Panel slot: one surface, no extra padding math, `animateContentSize` already on `:70`.
2. Collapsed row (`state.queuedPrompts` from VM `:397`, drained `2395-2410`): single line `»` glyph + first prompt ellipsized + `+N` badge + chevron; height = touch target. Expanded: reuse `QueuedPromptChip` list verbatim.
3. **× drop-without-editing requires VM change**: today × → `dropQueuedPrompt:2303-2393` restores text into draft (`input=restoredDraft(…):2342`, `ChatStateReducer.kt:133`) + attachments. Add `restoreToDraft:Boolean=true` param; mini-bar × (and a “clear all” in expanded header) passes `false` — keep `queue.drop` RPC and the already-journaled no-restore branch (`:2356-2370`) as-is. Abort-reconcile path (`reconcileQueuedPromptsAfterCancel:2395ff`) still restores — document distinction.
4. Index-based `onDropQueued(Int)` (`ChatComposerCore` param, mapped→promptId at `AgentChatScreen:2293-2295`) is fragile under async removal; switch mini-bar to promptId-keyed callback directly (VM already keys by promptId).
5. Steer-mode distinction: today only icon semantics change (`streaming→steer_message:488-492`) and placeholder already switches (`AgentChatScreen:1290-1294` `composer_placeholder_follow_up`). Add: Panel border → `primary` tinted when `state.running && input.isNotBlank()` (border param `ComposerPanel.kt:59-66`), send-button container → `primaryContainer` (colors `:456-462`), and a `»` leading glyph in placeholder when streaming. Keep `composerAction:131-140` logic unchanged.
Risks: Panel height animation + IME (`imePadding:57`) — mini-bar inside frame shifts editor on expand; mitigate `AnimatedVisibility` with `expandVertically` already used for strips (`:221-224`). Todo bar + steer bar stacking order: Todo (task state) above Steer (queue state) above banners — all gated, watch total chrome height on small screens.

## (7b) Three header badges in digest group header

Existing: failed only — `digestFailedCountLabel:454-458` (`×N`, excludes benign skips) rendered as `SoftErrorBadge` after summary `Text(weight(1f))` (`TurnDigest.kt:577,636-640`). Per-tool warning exists as `presentation.warnings.badgeCount` (`DetailsFacts.kt:142-200`, `ReadWritePresentation.kt:58-66`) shown per-card `⚠ N` (`ChatToolCards.kt:2259`, `ToolContainer.kt:921` via `warningWidthPx:618`). Classification primitives ready: `ToolStatusKind:326-334`, `isDenied():247-248`, `isBenignSkip():253-268` (cancelled/canceled/aborted/interrupted + text heuristics). `TurnDigest:66-87` has **no** warning/skipped aggregates; `buildTurnDigest` loop (`:309-415`) already computes `benignSkip/denied` per tool (`:313-324`) and explicitly excludes them from fail buckets (`:387,404`…).

Design:
1. Extend `TurnDigest` with `warningCount`, `skippedCount` (pure, testable in existing digest tests); accumulate in the same loop: `warningCount += presentation?.warnings?.badgeCount ?: 0` (only when presentation built — gate matches `:326-333`; note presentations skipped for denied/benign-settled tools, acceptable since warnings are details-derived), `skippedCount += if (benignSkip || denied) 1 else 0`. Failed reuses `digestFailedCountLabel` logic on kinds (keep excluding benign; spec says skipped=cancelled+denied neutral — denied already excluded from Failed `toolStatusKind:331`).
2. Render in `TurnDigestHeaderRow` Row **as siblings after the weighted summary** (same slot as current badge `:636ff`, before chevron `:643ff`): `[⊘] N` error color, `[⚠] N` warning color (`LocalStatusColors`), `[»] N` `onSurfaceVariant`. Zero ⇒ not composed (no placeholder).
3. **Width reservation**: because summary is `Modifier.weight(1f):628` and badges are unweighted siblings, Row measures badges first and the `BoxWithConstraints:673` inside `digestGroupSummaryText` receives the reduced width automatically — `selectDigestGroups/+K` (`:144-203`, overflow measure `:715-723`) needs **no change**. Do *not* put badges inside the measured summary `Text`; if ever moved inside, subtract measured badge widths from `availablePx:675` in `buildDigestGroupSummaryText`.
4. A11y: add semantics `contentDescription` per badge (failed/warning/skipped counts) — header currently merges via `stateDescription` only (`:615-618`).
Risks: warning presentations exist only for tools whose spec builds them (`needsPresentationForDigest:326`) — count may under-report vs per-card ⚠ for running tools; acceptable if documented (“settled tools”). Benign-skip text heuristic (`ChatModels:262-268`) may misclassify — skipped badge inherits that fuzziness; denied is exact via errorCode.

**Boundaries**: all (7a)/(7b) work is host (`agent-app`/`chat-ui`) only; no engine/port changes needed (`queue.drop` RPC and `ToolRun` fields already exist). (5)/(6) residual fixes likewise host-side except the folds-vs-live “interrupted” semantics (`folds.rs:497-518`), which is an engine contract decision.

## ResearchB2 (agent://ResearchB2)

# Block 2 Report — AppConfig inventory, YOLO/rails policy, eval tokenizer

HEAD verified: `307d1864` (git log). **No `AppConfig` type and no `deny_patterns` exist anywhere in tree** (grep, 0 hits) — both are proposed-new. Existing config surfaces: `EngineConfig` (`engine.rs:154`), `SubagentConfig` (`engine.rs:74`), `PolicyConfig` (`policy.rs:584`), `RouterConfig` (`aragent-android/router.rs:27`).

**Key architectural constraint:** `SessionActor.config: EngineConfig` is cloned at session open (`session_actor.rs:247`), `AppHost.config` is immutable (`app_host.rs:129`), latches are per-actor. Today *every* config change applies only to the next session. "Safe-live-apply" below therefore requires plumbing a host-shared `Arc<RwLock<AppConfig>>` read per turn/step/call — the classification is about KV-safety, not current plumbing.

## 1. Constants inventory → AppConfig

Classes: **K** = KV-sensitive/session-latched (must freeze at session start alongside `LatchedBands`/`RosterLatch`), **L** = safe live-apply (next call/turn/step).

Latch sites found:
- `LatchedBands` (`context_build.rs:48`, fields `set/frozen_hash/stable_hash/dynamic_hash`): built once in `turn_context_blocks` (`session_actor.rs:1718-1757`, first turn; cancelled turn leaves it `None`); `refresh_dynamic` only at compaction/rewind (`context_build.rs:66-69`, `session_actor.rs:696-697`), `refresh_volatile` per turn = model line only (`context_build.rs:73-77`). Frozen/Stable contents: base prompt, SYSTEM.md, workspace block (context files ≤caps, append prompt, skills index) (`context_build.rs:190-230`).
- `RosterLatch` (`domain.rs:228-235`): built in `build_model_request` (`turn_loop.rs:905-925`), rebuilt **only on model change**; keyed by `model`, includes `fingerprint` (`domain.rs:190`) + cached `tools_tokens`.

### Class K — latch at session start (with actor snapshot, next to `LatchedBands`/`RosterLatch`)

| file:line | current | proposed AppConfig field |
|---|---|---|
| `engine.rs:174-181,210-217` | `system_prompt` (include_str), `append_system_prompt`, `context_files=true`, `default_workspace` | `system_prompt`, `append_system_prompt`, `context_files` — Frozen/Stable bands |
| `context_build.rs:13-15` | `MAX_CONTEXT_FILES=8`, `MAX_CONTEXT_FILE_BYTES=16KiB`, `MAX_CONTEXT_TOTAL_BYTES=64KiB` | `context_files`, `context_file_bytes`, `context_total_bytes` (truncation changes Stable block bytes) |
| `workspace.rs:33-34` (android) | `MAX_ANCESTOR_DIRS=16`, `MAX_EXTERNAL_CONTEXT_FILES=24` | same bucket (feeds Stable workspace block) |
| `skills.rs:31,35,39` | `SKILL_INDEX_MAX_BYTES=4KiB`, descr `512`, content `256KiB` | `skills_index_bytes` etc. (Stable skills index; content cap is skill-read only → could be L, keep together) |
| `context_build.rs:95` | memory band cap `4KiB` | `memory_index_bytes` (Dynamic band — refreshes only at compaction boundary anyway) |
| `engine.rs:193,215`; `turn_loop.rs:912` | `edit_mode=Replace` → `roster_definitions(registry, edit_mode)` | `edit_mode` — **must invalidate `RosterLatch`** on change (today latch keys only on model) |
| `compaction.rs:25,28` via `engine.rs:186-189,220-221` | `COMPACTION_THRESHOLD_PERCENT=85`, `KEEP_RECENT_TOKENS=20_000` | `compaction_threshold_percent`, `compaction_keep_recent_tokens` (summary insertion = KV break; latch per session) |
| `engine.rs:197,200` | `snapshot_cap_bytes` (default 8MiB `ports.rs:55`), `enforce_seen_lines=false` | session-latched (store sized at actor open, `session_actor.rs:240-249`) — not KV, but not live without store resize |
| `domain.rs:245-253`; `protocol.rs:324-327` | attachments `4 / 2MiB / 255 / 16MiB`, reported in `SessionLimits::current()` at open | **keep const** (protocol contract clients cache at open); expose read-only |

### Class L — safe live-apply

| area | file:line → value | proposed field |
|---|---|---|
| Steps/retries | `engine.rs:155-156,204-205` `max_steps=50`, `stream_retries=2`; `turn_loop.rs:89` `MAX_RETRY_SLEEP=60s`, `:171` backoff `500ms<<min(attempt-1,4)+jitter`, `:92` `MAX_EXACT_CYCLE_INJECTIONS=2`, `:38` reminder lead `2` | `max_steps`, `stream_retries`, `retry_sleep_cap`, `retry_backoff_base_ms` (consumed per-request in `consume_attempt`, `turn_loop.rs:930+`) |
| Compaction call params | `compaction.rs:31` input `256KiB`, `:48` fallback window `128k`, `:52` cooldown `60s`, `:54` max output `4096`, `:57` overflow retries `2` | `compaction_*` (take effect at next compaction = Dynamic boundary) |
| Read-only concurrency | `engine.rs:262,217` `MAX_CONCURRENT_READ_ONLY_TOOLS=4` (clamp 1..=8), read at `turn_loop.rs:1814` | `read_only_window` |
| Subagents | `tools/task.rs:19` depth `2`, `:22` concurrent `4`, `:26` explorer `25`, `:30` reviewer `35`; `engine.rs:99-103` multiplier `1.5`, semaphore `Reject`; `app_host.rs:59,61,1611` finish wait `300s`, shutdown `5s`, progress `120B` | host-scoped L: semaphore built once (`app_host.rs:181-184`) — live change needs semaphore swap, applies to new spawns only |
| Checkpoints | no threshold const; per-turn create `session_actor.rs:741-743`, ref `ports.rs:1667-1684` | `checkpoint_per_turn: bool` (next turn) |
| Tool output caps | `engine.rs:206-207` `max_output_bytes=262144`, `max_text_bytes=1MiB` → `ToolLimits` (`ports.rs:905-913`), per-`ToolContext` | `max_output_bytes`, `max_text_bytes` (next tool call) |
| Edit budgets | `tools/edit.rs:20` batch `100`; `hashline/budget.rs:11,13,15` `200_000`/`24MiB`/`16MiB`; `hashline/snapshot.rs:22,24,26,29` `4MiB`/`256`/`4`/`8MiB`; `hashline/parser.rs:18,69,71` `100_000`; `edit_core/patch.rs:31` `100` files; `replace.rs:392-398` fuzzy `0.95/0.8/0.97/0.08/0.4` | `edit_*` (per-call validation; error text changes only) |
| Tool defaults | `find.rs:21-34`, `grep.rs:19-23`, `glob.rs:17-18`, `ast_grep.rs:15,19`, `git.rs:17-19`, `session_search.rs:19-22`, `web_search.rs:16-17`, `web_fetch.rs:16-18`, `ast_edit.rs:24-25` (16 ops/64 paths) | `tool_defaults.*` (arg-overridable per call anyway) |
| Timeouts | `engine.rs:233,241,249-255` grace `1s`, status `2s`, update interval `100ms`, cap `64KiB`; `engine.rs:265-266` eval `30s/3600s` (clamp `args.rs:253`); `tools/bash.rs:51` bash default `300s` (inline schema); `workspace_manager.rs:39` shell `300_000ms` (baked at bundle build `shell.rs:47` → next bundle) | `timeouts.*` |
| Queues/buffers | `engine.rs:257` followups `8`; `hooks.rs:204` stream sessions `64`; `ports/history.rs:22` prompt records `512`; `ports.rs:1039` nested depth `8`, `:1866` inline artifact `8MiB`, `:502` whole-file `4MiB`; `repetition.rs:14-19,259` exact-cycle bytes | `queues.*` (admission next call) |
| Rendering | `diff.rs:133-134,267-268` `120×200`/`400×500`; `output_sink.rs:74` marker | keep const (cosmetic) or `diff_*` |
| Android host | `bridge.rs:35,45,57,63,366,393` event chan `1024`/reserve `64`/budget `4MiB`+`4MiB`/parcel `512KiB`/`384KiB`; `log.rs:42-46` `512/2MiB/4/20MiB/20`; `artifacts.rs:51,55` `32MiB/256MiB`; `store/journal.rs:543` `500_000`; `store/search.rs:25-33`; `router.rs:183,187,192,763,769-774` cache TTL `300s`/1024/16, models `4MiB`, SSE `64MiB`, conn `10s`, list `30s`; `web_fetch.rs:37-38` `60s/5`; `web_search.rs:34-35` `60s/4MiB`; `eval_kernel/kernel.rs:40,42,48` `8MiB/4KiB/256`; `output.rs:17` `8000`; `port.rs:76-77` `32/16MiB`; `memory_store.rs:46-51` recall `20/50`, learned `2000/400`; `file_search.rs:57-78`; `approval.rs:19` pending `4`; `ask.rs:18` pending `1` | all L-host (built at `Bridge::new`/queue construction; live = rebuild or atomic swaps) |

## 2. `aragent-android/src/policy.rs` — LOC, tokenizer, YOLO edit points

**LOC: 2221 total.** Production `1-1384` (1385 lines incl. header), tests `1386-2221` (`#[cfg(test)]` at `:1384`).

### Hardcoded floors (all must become mode-aware)

Single choke point needed: `BashAwarePolicy` stores no mode today (`set_permission_mode` `:155-158` delegates only). Add `mode: RwLock<PermissionMode>` + helper: `floor(inner, hard) = if mode==Yolo { deny_patterns_only(inner) } else { inner.restrictive(min(hard, Ask)) }` — hard Deny→Ask in Accept/Prompt, `inner` Deny (ReadOnly/user matrix) still wins via `restrictive` (Deny>Ask>Allow, `engine/policy.rs:20-25`).

| site | current floor | removal |
|---|---|---|
| `:25-48` `evaluate_eval_code` | empty→Deny `:27`; scan deny→Deny `:32`; `eval_protected_write`→Ask `:38`; prompt tier→Ask `:41-45` | all via `floor()`; empty = Allow under Yolo (tool arg validation errors downstream) |
| `:50-61` `evaluate_eval` | missing `code`→Deny `:52`; `language != "py"`→Deny `:57` | `floor()`/Ask |
| `:63-95` `evaluate_bash_command` | empty→Deny `:65`; `bash_git_action` Deny `:71-73` (reset--hard, force-push main/all/mirror, `forced_push_action:275`, `bash_git_action:340`); pi-shell `Forbidden`→Deny, `Prompt`→Ask `:79-84`; `bash_protected_write`→Ask `:88` | `floor()` — **note pi-shell `Forbidden` set is large** (`pi-shell/policy.rs:881-1013` RAW_RULES: fork bomb, kill-9 1, mkfs, dd-device, shutdown, `rm --no-preserve-root`, root-recursive `:1023`; AST `:955-1095`): mapping Forbidden→Allow under Yolo is the substantive behavior change, flag for user sign-off |
| `:99-151` `git_guard_action`/`apply_git_guard` | reset--hard Deny, force-push Deny/Ask | `floor()` |
| `:172-186` `evaluate` | missing bash `command`→Deny | `floor()` |
| `:190-201` `evaluate_subjects_parsed_known` | `protected_write(subjects)` seeds Ask `:197` | seed only if not Yolo |
| engine `policy.rs:524-532` `protected_write`, `:763-766` hooks-dir Ask seed in `ToolPolicy`, `:589-597` default-Allow doc, `:600-626` `action_for_known` unknown→Deny | unknown-tool Deny: live path registry-gated before policy (comment `:578-588`), safe to Allow under Yolo; keep Deny for non-Yolo. `protected_write` interplay: engine fires on `FsWrite` subjects only — bash/eval are `Exec`, hence duplicated shell/eval scans (`:36-38` comment, `bash_protected_write:377-414`, `eval_protected_write:416-443`, any protected Str + write ident/mode anywhere, not call-scoped). Under Yolo-free these three sites (engine seed + 2 scans) all gate on the same `floor()` |

`deny_patterns` (new, user-supplied tool/path/command globs) checked **first**, before matrix and floors, in both `ToolPolicy::evaluate*` and `BashAwarePolicy::evaluate*` — the only remaining Deny source under Yolo. Tests pinning floors must flip: `policy.rs:1594` `bash_and_eval_protected_writes_force_ask_under_yolo`, `:1400` `destructive_bash_is_denied_even_when_matrix_allows`, engine `policy.rs:1056` hooks-dir-under-yolo.

### Python tokenizer coverage (`tokenize:963-1060`, `scan_string:655-961`, `Tok:460-475`)

Tokenized: idents (numbers→`Ident`), single/triple strings with 1-2 char `r/b/f/t/u` prefixes, escapes (`\n\t\r`, octal, `\x\u\U`, `\N{...}` limited name table `:477-527` → unresolved = dynamic), comments dropped, backslash-newline removed, `Newline` tokens only at bracket depth 0. `normalize_paren_callees:1068-1135` collapses `(os.system)(...)`, `(os).system(...)` (not after expression-ending token).

`scan_eval_tokens:1287-1380` — Deny: `shell_rm_rf_rootish:1227-1285` (`rm`+r/f flags ≤10 tokens+rootish), deletion calls (`rmtree`, `os.remove`, `*.unlink`) with single rootish Str arg. Prompt: `os.system/popen(`, `os.exec*/spawn*/posix_spawn*`, any `subprocess.*`, `pty.spawn(`, dynamic-arg deletion, bare/`builtins.`-receiver `eval/exec/compile`, any `__import__`. Not covered (documented `:445-460`): f-string field interiors are opaque (whole string unresolved), adjacent-literal concat not reconstructed, `getattr(os,"system")` indirection, `from subprocess import run; run(...)` (callee `run` unflagged).

## 3. `HostRamProfile` removal + retained bundle

Current chain: `RamProfile.kt:13-19` (`ActivityManager.totalMem`, 0=unknown) → `AgentService.kt:66-77` → `jni.rs:96-138` (`total_mem_mb: jlong` → `u64`, invalid→0) → `Bridge::new(total_mem_mb)` `bridge.rs:1385-1392` → `HostRamProfile::from_total_mem_mb:1290-1296` (≥8GiB HIGH else LOW, consts `:1247-1262`, struct `:1266-1307`). Consumers: `snapshot_cap_bytes` (8MiB LOW/24MiB HIGH), `read_only_window` (2/4), semaphore Reject/Queue (`:1300-1306`), `WorkspaceManager` cache cap (2/4, `bridge.rs:~1425`), tokio threads (2/16 vs 4/32, `bridge.rs:~1465`). Tests `bridge.rs:570-595`, `RamProfileTest.kt`.

**Removal design:** delete `HostRamProfile`+tier consts (`bridge.rs:1244-1307`), `total_mem_mb` param end-to-end (jni.rs:103,137-138; `AgentNative.kt:22,53`; `AgentService.kt:66`; `RamProfile.kt`+test). Replace with explicit `AppConfig` fields {`snapshot_cap_bytes`, `max_cached_workspaces`, `worker_threads`, `max_blocking_threads`, `read_only_window`, `subagent_semaphore_policy`} set by user setting in Kotlin prefs, defaulting to today's LOW-safe values (2 ws / 8MiB / 2+16 threads / window 2 / Reject) — preserves current unknown-device behavior, makes tier visible/chosen instead of detected. Engine side unchanged (`EngineConfig` already carries three of six fields).

**Retained first bundle:** `bridge.rs:1430-1433` `initial = manager.initial_bundle()?` (`workspace_manager.rs:191-199`, builds first `WorkspaceBundle` incl. `PiShellAdapter`→`Arc<pi_shell::Shell>`, `shell.rs:38,72-85`), clones `workspace/shell/file_search` into immutable `AppHost` fields (`app_host.rs:103-107`) + `set_git(initial.git)`; resolver installed right after supersedes per-session (`app_host.rs:444-460,1321-1357` — fallback used only when resolver `None`). Manager cache holds the *same Arcs* (`clone_bundle`, `workspace_manager.rs:45-52`), so retention cost = first `PiShellAdapter` (persistent shell cwd/env/functions) + workspace pin forever, defeating LRU eviction (`workspace_manager.rs:273-280`); evicted eval kernels still dispose (`:314-323`), shell has no dispose hook. Note `eval_kernel` is *not* cloned into fallback (bridge comment `:1420-1423`), so runner-side state (`runners/runner.py:527-551` = `_MANAGED_ENV_KEYS`/`_apply_request_runtime` per-request cwd+env on the retained kernel process — assignment's line range has shifted; MIME bundle code is `_mime_bundle:323-363`) is per-bundle, not pinned by fallback.

**Recommendation:** in `Bridge::new`, skip `initial_bundle()` entirely — pass `UnavailableShell` (`ports.rs:1042`)/probe fallbacks to `new_with_extra` and don't `set_git` from initial; Bridge construction is synchronous before `BRIDGE` is installed (`jni.rs:139-142`), so no request can race the resolver install. Keep `initial_bundle()` API for CLI/no-resolver hosts (`aragent-cli/main.rs` caller). Generic-engine alternative if fallback must stay: make AppHost fallback fields `Mutex<Option<…>>` like `git` (`app_host.rs:115-122`) + `clear_fallback_ports()` called by bridge after `set_workspace_resolver`.

**Risks:** (1) Yolo-free removes pi-shell Forbidden denies incl. `rm -rf /`-class — irreversible tool execution, user must accept explicitly; deny_patterns becomes sole guardrail. (2) Live-apply needs shared-config plumbing through `SessionActor`/`AppHost` — medium refactor, keep session-latch for K class regardless. (3) Dropping RAM detect defaults big devices to LOW until user opts up — safe direction.

## ResearchB3 (agent://ResearchB3)

# Block 3 — Edit format pipeline (read-only evidence)

HEAD verified: `307d1864` (`git://log?limit=20`, matches brief).

## 1. Is `apply_patch` in the active roster when `edit_mode == Hashline`? — YES, always

- Registry is mode-independent: `default_registry()` unconditionally includes `ApplyPatchTool` (4th entry) — `crates/aragent-engine/src/tools/mod.rs:63-68` (`Arc::new(EditTool), Arc::new(ApplyPatchTool)`), full list `mod.rs:60-86`.
- The only roster construction site is `roster_definitions()` — `crates/aragent-engine/src/turn_loop.rs:44-80`. It mutates **only** the `edit` definition: non-Hashline → strips `input` property + truncates description at `:52-66`; Hashline → strips `old/new/edits` and replaces description with `"Apply a hashline {input} payload…"` at `:68-79`. It never removes any tool, never touches `apply_patch`.
- `EditMode::ApplyPatch` (`edit_core/mod.rs:44-52`) is documented as keeping "the `apply_patch` tool the entry point" (`edit_core/mod.rs:9-12`) but gates nothing in the roster; the mode only selects which `edit` schema keys are advertised and which form `execute_hashline` accepts (`tools/edit.rs:470-478` rejects `{input}` outside Hashline and itself suggests `apply_patch`).
- `apply_patch` execution has no mode gate at all: `execute_patch_text` (`tools/apply_patch.rs:166ff`) proceeds regardless of `ctx.edit_settings.mode`. Its schema is `{input}|{patch}`, `additionalProperties: false` (`apply_patch.rs:86-95`).
- Latch sites that consume `roster_definitions`: per-turn latch `turn_loop.rs:906-918` (rebuild only on model change), session-open estimate `session_actor.rs:1238`, `app_host.rs:1282`.

**Consequence for design:** `apply_patch` is a safe always-available fallback format in every mode — the alternative-format hint (§3c) can suggest it without any roster/schema change (no KV-cache/prolog change).

## 2. What `edit` returns in Hashline mode

### Success (`hashline_success`, `tools/edit.rs:570-617`)

- `ToolExecution::success(content, false).with_details(...)` where `content` = per-file segments joined by `\n\n` (`edit.rs:617`).
- Each segment = header + numbered diff + warnings: `hashline_header` (`edit.rs:562-568`) emits `[path#NEWTAG]` from `PreparedFile.new_tag`, `[path] deleted` for deletes, bare `[path]` when no tag.
- **The fresh hash present is a whole-file tag, not per-line/touched-range hashes.** Tags are `xxh32(normalize(text),0) & 0xffff`, 4 uppercase hex (`edit_core/hashline/hash.rs:34-44`, `compute_file_hash`); there is no per-line hash in this grammar (snapshot.rs:4-9: "A tag is `xxh32(normalized full text) & 0xffff`"). So a follow-up edit chains solely on the returned whole-file `[path#new_tag]` header — proven by test `hashline_form_succeeds_and_chains_with_new_tag` (`edit.rs:1206-1235`): asserts content contains `[a.txt#{new_tag}]` and `-1|one`/`+1|ONE`, snapshot head hash updated, second PUT chains with no re-read.
- Diff lines are `{space|-}{line}|{text}` with ±2 context around changes, capped 400 lines / 500 chars/line (`diff.rs:222-273`, format at `diff.rs:257-259`).
- `details` = `EditHashlineDetails` (`details.rs:308-335`): `path, diff, perFileResults[{path,diff,op,isError,errorText,firstChangedLine,warnings,warningsTruncated}]` (`details.rs:283-306`), `applied, failed:[], mode:"hashline", warnings?, warningsTruncated?, rolledBack?, notRolledBack?`. **No hash/tag field in details** — the new tag lives only in the content header string (and in the published `SnapshotStore`, `edit.rs:534-536` `publish_prepared_files`).
- Commit failure path (`hashline_commit_failure`, `edit.rs:620-663`) returns `ToolExecution::failed` with `EditHashlineDetails{failed, rolledBack, notRolledBack}` and content advising re-read.

### Hash miss / prepare failure — **no per-line fresh hashes, and no details**

- `execute_hashline` maps prepare failure straight to `Err`: `.map_err(|failure| failure.error)?` (`edit.rs:492-495`) — so the model gets an `ApiError`, **not** a `ToolExecution` with structured details.
- The error is built by `stale_tag_error` (`edit_core/hashline/mod.rs:538-553`): `"…stale hashline tag: expected {tag}, actual {live_tag}; re-read … [{path}#{live_tag}]…"` + donor `mismatch_message` (`hashline/mismatch.rs:52-83`), which adds ±`MISMATCH_CONTEXT=2` (`mismatch.rs:8`) anchored context rows `*LINE:TEXT` (`mismatch.rs:19-47`). Recognized-vs-foreign variants at `mismatch.rs:56-72`.
- So on miss the model *does* receive (a) the current **whole-file** tag `#{live_tag}` twice, and (b) plain `LINE:TEXT` context ±2 around anchor lines — but no structured fields, no refreshed window beyond ±2, and the anchor line numbers refer to operations it attempted, not to where its PUTs landed.

### `read` side (what mints the tags edits consume)

- In Hashline mode `read_one` (`tools/read.rs:933-977`) reads whole file, computes whole-file tag, emits `format_header(path, tag)` = `[path#TAG]` (`edit_core/hashline/snapshot.rs:513-515`), records `PendingSnapshot` (line_map for seen-lines). Summarize/outline variants emit the header but **no snapshot** (`read.rs:941-959`) — "a later edit must re-read for a fresh tag".

## 3. Minimal design

### 3a. `edit.model_overrides` latched at session start, before `RosterLatch`

No `model_overrides` exists today (grep: zero hits in engine). Minimal, cache-safe shape:

- **Schema (engine-internal, host-supplied):** add to `EngineConfig` next to `edit_mode` (`engine.rs:181-183`): `pub edit_model_overrides: std::collections::BTreeMap<String, EditMode>` (default empty, `engine.rs:214` area). Host owns model-id strings; engine stays portable (pure data, no fs).
- **Latch point:** resolve once per session — in `session_actor` at open / first `latched_breakdown` (`session_actor.rs:1238`) — into an actor field `edit_mode_latched: EditMode` beside `roster_latch` (`session_actor.rs:213`). Resolution: `overrides.get(current_model).copied().unwrap_or(config.edit_mode)`, frozen for the session (model switches mid-session do **not** re-latch; document this — it's what makes roster fingerprint stable).
- **Consumption (3 sites, replace `self.config.edit_mode`):** `turn_loop.rs:908` `roster_definitions(&self.registry, latched)`, `session_actor.rs:1238`, `app_host.rs:1282`; and execution side `tool_scheduler.rs:485` (`mode: self.config.edit_mode` in `ToolContext` construction) must use the same latched value or schema/runtime diverge (the exact trap `turn_loop.rs:48-51` guards).
- Optionally record it on `RosterLatch` (`domain.rs:228-236`: `model, tools, fingerprint, tools_tokens`) as `edit_mode: EditMode` for auditability — one field, no fingerprint change (fingerprint is over `tools` only, `turn_loop.rs:911`).
- **Risk:** per-model override keyed by exact model string silently misses on host-side model-alias renames → falls back to `config.edit_mode` (safe default, never inferred — preserves `edit_core/mod.rs:7-12` invariant). Do not key by substring/prefix.

### 3b. Post-edit / post-miss hash refresh ±N lines

Constraint: no per-line hashes exist (§2); refresh = re-emit the whole-file header + a numbered window so the model can pick new anchors without a `read`.

- **Post-edit:** in `hashline_success` (`edit.rs:570-617`) append, per file, a `refreshed` segment: header `[path#{new_tag}]` (already computed) + lines ` {n}|{text}` (`diff.rs:258` format) for `first_changed_line-5 ..= last_changed_line+5` (use `PerFileDetails.first_changed_line`; last line from `numbered_diff` ops — cheapest: track max `new_line_pos` in `hashline_success` loop) taken from `PreparedFile.after` (already in memory, `edit_core/mod.rs:84-93` — zero extra reads, engine-portable). Add structured mirror: new optional fields on `EditHashlineDetails` (`details.rs:308`) `refresh?: [{path, tag, startLine, lines:["{n}|{text}",…]}]` — or simpler, content-only (model reads content; host UI parses `details.diff` already). Recommend content-only first cut: no schema churn, no journal bloat beyond the existing diff cap discipline (cap window at the `diff.rs:266-273` limits).
- **Post-miss:** widen `MISMATCH_CONTEXT` usage on the error path only: `stale_tag_error` (`hashline/mod.rs:538-553`) already sends ±2 via `format_anchored_context` (`mismatch.rs:19-47`). Raise to ±5 for the *error message* (separate const, e.g. reuse param) and include the anchored lines the model attempted. Better: convert the miss from bare `Err` (`edit.rs:494`) to `ToolExecution::failed(...)` with the same message in `content` + minimal `EditHashlineDetails{mode:"hashline", perFileResults:[{path,isError:true,errorText}]}` — mirrors commit-failure shape (`edit.rs:648-663`), gives host/UI a parseable result, and lets §3c count failures in one place.
- **Risk:** window text duplicates diff/context the model already has (token cost) — keep N=5 and cap total refreshed lines (e.g. ≤40/file) like `cap_warning_list` (`read.rs`, used `edit.rs:546-550`).

### 3c. Alternative-format hint after N Hashline errors, no KV-cache reset

- **Counter:** per-session, beside existing per-session `ToolContext` handles `snapshots` (`ports.rs:940`) / `hashline_registers` (`ports.rs:963`): add `hashline_failures: Arc<std::sync::atomic::AtomicUsize>` (or reuse actor field `session_actor.rs:229` snapshots neighbor). Increment on prepare/miss failures in `execute_hashline` (`edit.rs:464-495`) and on `ToolExecution::failed` hashline results; reset to 0 on success.
- **Hint:** at threshold (suggest `N=3` consecutive), append one line to the *error message only*: e.g. `"3rd Hashline failure this session — consider apply_patch ({input} envelope) for this edit; it is available in every edit mode."` Safe because `apply_patch` is always rostered (§1) and its description/schema never change.
- **No cache reset:** roster fingerprint (`turn_loop.rs:911-918`) and system prompt untouched; hint rides in tool-result content (ephemeral per-turn), exactly like existing corrective strings (`INVALID_FORM_ERROR` `edit.rs:22-24`, mode-gate message `edit.rs:471-476`). Never mutate `roster_definitions` output post-latch.
- **Risk:** hint must not suggest Replace-form `edit {path,edits}` in Hashline mode (schema keys stripped, `turn_loop.rs:68-79`) — suggest only `apply_patch`, or re-read+retry. One-shot per streak (don't repeat every subsequent failure; re-arm on next success).

## 4. Invalid tool-argument-key handling: engine vs omp-ts

| Aspect | aragent-engine (HEAD `307d1864`) | omp-ts (`~/omp-ts-latest`) |
|---|---|---|
| Unknown **tool name** | Bare error: `unknown tool: {name}` — `tools/mod.rs:131` (`prepare_call_with`), `engine.rs:401` (`prepare_depth0_call`), `ports.rs:2632` (`ensure_known_tool`). No suggestion. Tests pin the prefix (`tools/mod.rs:236`). | `suggestToolNames` (`packages/agent/src/agent-loop.ts:3342-3380`): trailing segment after last `__` or `_` (min len 3, `agent-loop.ts:3320-3323`), candidates incl. `customWireName` + host fallback names ranked last; capped at 3 (`:3322`). `formatToolNotFoundMessage` (`:3383-3396`): "Did you mean X?" / "Closest available: …". Advisory only — "never selects a tool" (`:3338` comment). Used at `agent-loop.ts:3543, 4046`. |
| Unknown **argument key** | Hard reject, **no drop, no execution**: `ensure_only_keys` (`args.rs:466-484`) → `unknown argument: {key} (accepted: a, b, c)` naming first offender. Called from `prepare_call` path (`tools/mod.rs:120-136`) and per-tool (e.g. `edit.rs:40`, nested `edits[i]` at `edit.rs:98-100`). Edit additionally collapses bad key *combinations* to one-line `INVALID_FORM_ERROR` (`edit.rs:22-24`). No nearest-key suggestion anywhere (grep: no Levenshtein/did-you-mean in engine args path). | **Stray-drop is the default**: `validateToolArguments` (`packages/ai/src/utils/validation.ts:2014ff`) runs coercion passes; `coerceArgsFromIssues` deletes `unrecognized` keys (`validation.ts:1611-1616`). Dropped keys are recorded in `droppedRootKeys` and restored **only** for `keepUnknownRootKeys` tools (`validation.ts:2121-2126`, `restoreDroppedRootKeys:1700ff`). Lenient opt-in via `lenientArgValidation` (`packages/agent/src/tool-arguments.ts:23-46`): keeps unknown root keys, and on schema mismatch hands the tool raw args minus `__parseError/__rawJson` sentinels. In coding-agent tools only `ask/glob/todo/yield` set it (grep `lenientArgValidation` in `coding-agent/src/tools/`) — **`edit`/`apply_patch` are strict**, so unknown keys are silently dropped-then-validated there. |
| Nearest-key help | None. Accepted-key list only (`args.rs:475-479`). | None either — no nearest/edit-distance key match. On root `required`/`unrecognized` failure it lists **all** parameters: `Expected parameters: …` via `formatToolParameters` (`validation.ts:2162-2173, 2197-2211`) and echoes truncated received args (`validation.ts:2154-2177`, cap 256 chars/field `:1985-1995`). Plus repairs engine lacks: double-encoded key unwrap (`validation.ts:2052-2060`), single-string-field adoption for single-arg tools like `edit` (`validation.ts:2090-2097`). |
| Philosophy | Fail-closed: reject with accepted-list; model retries. Consistent with closed schemas everywhere (`additionalProperties:false`, e.g. `edit.rs:149`, `apply_patch.rs:93`). | Fail-repairing: normalize/coerce/drop first, error only as last resort; explicit lenient escape hatch for tools that own their refusal. |

**Recommended engine-side delta (minimal, no stray-drop):**

1. **Nearest-key in `ensure_only_keys`** (`args.rs:466-484`): when offender found, compute nearest accepted key (Levenshtein ≤2 or prefix match) and append `" (did you mean \`{nearest}\`?)"` — still `Err`, still no execution, prefix of message unchanged. Pure function over `allowed` slice; unit-testable beside existing `ensure_only_keys_tests` (`args.rs:427ff`).
2. **Tool-name suggestion**: port `suggestToolNames` trailing-segment logic (`agent-loop.ts:3342-3380`) into `prepare_call_with` (`tools/mod.rs:131`) / `ensure_known_tool` (`ports.rs:2632`), candidates = registry names (engine has no `customWireName`/fallback transport — omit). Append `" — did you mean {x}?"` after the pinned `unknown tool: {name}` prefix. Advisory string only; never auto-select (explicit-mode invariant, `edit_core/mod.rs:7-12`).
3. **Explicitly reject** omp-ts's default drop-repair and single-string adoption for this engine: silent key adoption changes call semantics (violates "prepare failures apply nothing", `edit.rs:117-118`) and would diverge journal/replay. If a future lenient tool is wanted, mirror `keepUnknownRootKeys` as an explicit per-tool opt-in at `prepare_call_with` (`tools/mod.rs:120-136`), not a global default.

## Engine-vs-host boundaries & risks (summary)

- All three designs are engine-pure (no `std::fs`, no new deps): config data (`engine.rs:183`), in-memory text windows (`PreparedFile.after`), error-string appends. Host supplies only `edit_model_overrides` map via `EngineConfig`; host must use exact model ids (§3a risk).
- Main correctness risk is **schema/runtime divergence** if latched mode (§3a) isn't threaded to *all* consumers (`turn_loop.rs:908`, `session_actor.rs:1238`, `app_host.rs:1282`, `tool_scheduler.rs:485`) — one missed site re-creates the Hashline trap.
- §3b/3c add tool-result bytes every failure/success in Hashline mode: keep caps (window lines, one-shot hint) to protect the 512 KiB event-budget discipline already enforced via `cap_warning_list` (`edit.rs:546-550`).
- Rejected ideas respected: no schema_repair stray-drop (§4.3), no per-turn pruning, no roster mutation after latch (§3c).

## ResearchB4 (agent://ResearchB4)

# Block 4 — Evidence Report (HEAD verified `307d1864`)

## 1. `generation_ms` / TPS

### Metric source map (current tree)

| Source | Where | Status |
|---|---|---|
| llama.cpp `timings.predicted_ms` / `predicted_n` | nowhere — `grep predicted_ms|eval_duration|timings` in `crates/aragent-engine/src`, `crates/aragent-android/src/router*` = **0 hits** | absent; parse opportunistically (below) |
| Ollama `eval_duration`/`eval_count`/`prompt_eval_*` (ns/counts, native API) | nowhere | absent; OpenAI-compat exposure via 9Router gateway **[INFERENCE — unverified on wire]**, opportunistic parse only |
| Provider usage tokens | `crates/aragent-android/src/router/sse/usage.rs:108` `parse_usage` (sets `ttft_ms:None, duration_ms:None` at `:327-328`) | present |
| Engine TTFT | `crates/aragent-engine/src/turn_loop.rs:1326-1330` (first-delta stamp in collector `:496-509`) | present |
| Engine stream duration | `turn_loop.rs:1331-1334` `attempt_started_at.elapsed()` | present — **includes TTFT**, which is why footer TPS is polluted |
| Footer TPS today | `android/core/chat-ui/.../ChatTurnFooter.kt:96-106` `tokensOut*1000/requestDurationMs`; `requestDurationMs` = summed `usage.durationMs` (`AgentChatViewModel.kt:313`, folds `ports/folds.rs:45`) | present, wrong denominator for pure decode speed |

### `decode_ms` algorithm (engine-side, drop-proof)

Measure in `DeltaCollector::callback` (`turn_loop.rs:481-620`), **before** `sink.emit` — bridge overflow (`bridge.rs:285-316`, `domain.rs:1995-2006` `bridge.overflow`) drops events downstream and must not corrupt the metric.

- Per-attempt state alongside `first_delta_at` (`turn_loop.rs:354`): `decode_last: Mutex<Option<Instant>>`, `decode_span_ms_sum: Mutex<u64>`, reset in `begin_attempt` (`:616-660`) exactly like `first_delta_at=None` (`:646-649`).
- On every content delta — existing `has_content` gate (`:496-504`) already covers `Text|Reasoning|ToolArguments{non-empty}` — compute `gap = now - decode_last`; accumulate `min(gap, 250ms)` (same 250 ms idiom as pi-shell post-exit idle, §2). Reasoning included: collector `Reasoning` arm (`:551-574`) and accumulator already de-cumulates suffix-only (`sse/accumulator.rs:446-465`), so cumulative hosts don't double-count.
- Burst/diffusion protection: sum-of-capped-gaps (not `last-first`) ⇒ buffered bursts add ~0; a single diffusion block ⇒ sum = 0 ⇒ stamp `None` (footer already nulls rate on `duration<=0`, `ChatTurnFooter.kt:101-102`) — never fabricate infinite TPS. Long network stalls capped at 250 ms/gap.
- `generation_ms = sum` if ≥2 distinct delta instants and sum ≥1 ms, else `None`.
- Thread out via `ResponseReceipt` (`turn_loop.rs:297-304`, built `:1068-1075` next to `first_delta_at: collector.first_delta()`), stamp at `:1326-1334` only `if usage.generation_ms.is_none()` — native provider value (below) wins, engine measurement is fallback.

### Native-field plumbing (host side, opportunistic)

`framing.rs:475` recognizes only `choices`/`usage`; `parse_sse_data` (`:460-516`) and `parse_completion_json` (`:526-573`) are the two extraction points. Add `native_generation_ms: Option<u64>` to `StreamChunk` (`sse.rs:26-42`): read root-or-`usage` `timings.predicted_ms` (llama.cpp, final/non-streaming frame) else `eval_duration/1e6` (Ollama ns→ms) if present; merge in accumulator like usage (`accumulator.rs:137,443-449`); set `ModelUsage.generation_ms` in `parse_usage` (`usage.rs:297-332`). Zero risk when gateway strips them: field stays `None`, engine fallback applies. **Boundary: engine field + measurement portable; native parse is Android-router host code only.**

### Minimal protocol diff spec

Field home: **`ModelUsage.generation_ms`** (precedent: `duration_ms` lives there, `domain.rs:1613-1618`; `TurnSummary.usage` at `domain.rs:1315-1316` carries it automatically — a top-level `TurnSummary.generation_ms` would need extra fold surgery in `ports/folds.rs` `turn_index:76ff` for no benefit).

1. `domain.rs` `ModelUsage` (~`:1618`, after `duration_ms`): `#[serde(default, skip_serializing_if="Option::is_none")] pub generation_ms: Option<u64>` + comment (decode-span semantics, native-or-measured). Optionally mirror on `SessionStats` (`:1360-1363`).
2. `ports/folds.rs:8-52` `add_usage`: add `generation_ms.is_none()` to early-return guard (`:16-24`) and `add(&mut slot.generation_ms, usage.generation_ms)` after `:45` (sum semantics like duration). `has_token_counts` (`domain.rs:1633ff`) untouched — timing-only records stay non-token.
3. `turn_loop.rs`: collector state + receipt + stamp (§above).
4. Router: `sse.rs`/`framing.rs`/`accumulator.rs`/`usage.rs` (§above).
5. `scripts/gen-protocol-dto.py:39-51` parses `protocol.rs`+`domain.rs` → `ProtocolDtos.kt` (header `:1-4` GENERATED, do-not-edit; `--check` drift gate `:716-733`). Regen auto-emits `ModelUsage.generationMs` (`ProtocolDtos.kt:147-165` region). **Never hand-edit the .kt.**
6. Hand-written Kotlin: `UiTurnSummary` (`AgentChatViewModel.kt:278-322`, mapping `:313`), `ChatTurnSummary.generationMs` (`ChatTurnFooter.kt:59-72`), footer prefers it: `turnFooterRate(tokensOut, summary.generationMs ?: summary.requestDurationMs)` (`:96-106,228`).

## 2. pi-shell drain — verdict: **already bounded; no hang; deadline correctly placed in pi-shell**

Call chain: Android `shell.run(...)` (`aragent-android/src/shell.rs:325`) → `Shell::run` (`pi-shell/src/shell.rs:274-296`) → `run_shell_session` → `run_shell_command_once` (merged-pipe path Android uses).

- `run_string().await` returns when the foreground shell finishes — `sleep 60 >&2 &` backgrounds, so it returns promptly. Grandchild holds pipe write-ends (`params` fds set `:1468-1475`, dropped `:1483`) but that only delays reader EOF, not `run_string`.
- Post-exit drain loop (`:1547-1575`, mirrored in streams path `:1671-1722`): `POST_EXIT_IDLE=250ms` (reset on activity `:1569`), **`POST_EXIT_MAX=2s` hard cap (`:1548`, never reset)**, then `reader_cancel.cancel()` + 250 ms shutdown timeout + `reader_handle.abort()` (`:1577-1585`). Comment at `:1544-1546` states exactly this scenario.
- Worst case `shell.run` returns ≈2.25 s after command exit (250 ms typical for silent grandchild); Android `drain.await` (`aragent-android/src/shell.rs:328-334`) then completes because pi-shell drops the `tx` sender when readers abort — collector (`:293-302`) ends on channel close.
- **Deadline belongs where it is** (pi-shell, post-`run_string`): an Android-side timeout at `:328` would abort the collector task, lose the capped tail (`bounded.finish()` `:348`), and mask the real owner. If hardening is wanted, only add a defensive `tokio::time::timeout` around `drain.await` that still returns partial `bounded` — but it should never fire. Note the 2 s cap is per-command-segment, not per-`run` (segmented chains loop `:1400-1431`). No code change needed here **[INFERENCE: existing tests `persistent_session.rs`/`process_tree_kill.rs` cover paths; a `sleep 60 >&2 &` regression test is the only worthwhile add]**.

## 3. `session.rewind_preview` (G2), respond idempotency (G3), pending-gate schema

### G2 exact format (already implemented, unchanged spec)

- Params: `{"session_id": string, "seq": u64}` (`protocol.rs:174-182`, `deny_unknown_fields`). Dispatch `app_host.rs:600-605`.
- Result: `{"session_id", "seq", "diff": string, "truncated": bool}` (`protocol.rs:351-356`). `diff` = raw unified-diff text from git port with `base=refs/aragent/checkpoints/<sid>/<seq>`, `head=None, staged=false, paths=[], context=None`, materialization probed at `64KiB+4` (`app_host.rs:927-942`); truncated to 65536 bytes on char boundary (`protocol.rs:9-25`), `truncated=true` iff anything dropped. Empty diff (no file changes) → `diff:"", truncated:false`. No modes/file-list/text fields — by design.
- Validation precedes diffing: active session via actor `RewindTracker::validate(seq)`, inactive via `ports::rewind_target` (`app_host.rs:908-926`) — stale/rewound seq errors instead of diffing orphans. Pinned by test `engine/tests/mod.rs:319-388`.

### G3 idempotency verdicts: **safe, not idempotent-success**

- Engine: `approval.respond` (`app_host.rs:693-706`) / `ask.respond` (`:707-713`) delegate to host `PendingGate::respond` (`android/approval.rs:136-151`): lock, `pending.remove(request_id)`, send on oneshot. **Exactly one caller wins; second call → `ErrorCode::NotFound`** ("approval/ask request not found"). No double-decision possible (oneshot + remove under one lock). Race with cancel-wait removal (`approval.rs:177`) documented `:43-48`: whichever removes first wins, loser sees NotFound.
- Kotlin already treats NotFound as resolved on both paths: approval `AskCoordinator.kt:212`, ask `:326` (`ok || code=="NotFound"`), behind `approvalSubmitting`/`askSubmitting` double-tap guards (`:205,281`) and optimistic clear (`:289`). `UnavailableAskPort::respond` always NotFound (`ports.rs:2200-2206`) — same shape.
- Recommendation: keep NotFound-on-second-respond as the contract (Kotlin depends on it); do **not** make it Ok-success — that would resurrect stale cards the `NotFound` branch exists to clear.

### Minimal pending-gate schema

Gate state lives **host-side** (`PendingGate.pending: Mutex<HashMap<...>>`, `approval.rs:57-62`; retained prompt per entry `:49-55`); engine ports have no query method (`ports.rs:2148-2185`: `request/respond/set_foreground` only). `SessionStatusResult` (`protocol.rs:363-369`) and actor `SessionStatusView` (`engine.rs:277-283`) carry only `running/turn_id`.

Minimal, boundary-clean design:

1. `ports.rs`: add defaulted trait methods `fn pending_approvals(&self) -> Vec<ApprovalPrompt>` / `fn pending_ask(&self) -> Option<AskPrompt>` (default empty/`None` — non-breaking for other hosts; snapshots from `PendingEntry.prompt`'s retained `AgentEvent`).
2. `domain.rs`: new portable `PendingGateView { kind: "approval"|"ask", request_id, session_id, call_id, prompt: AgentEvent }` reusing `ApprovalRequested` (`:1879-1902`) / `AskRequested` (`:1906-1915`) payloads verbatim — zero new field shapes.
3. `protocol.rs:363-369`: `#[serde(default, skip_serializing_if="Vec::is_empty")] pub pending_gates: Vec<PendingGateView>` on `SessionStatusResult`; fill in `app_host.rs:614-660` from the two ports, filtered to `params.session_id`. Also add same field to `SessionSnapshot` (`domain.rs:809-838`) for `session.open` — but note `session.open` closes the active actor first (`app_host.rs:471-483`), whose cancel drains gate entries, so open-time value is normally empty; **status probe is the reliable surface**. Determinism risk: `HashMap` iteration is unordered (`approval.rs:161-168` re-emit) — sort by `request_id` in the view builder, or accept order-unspecified in spec.

## 4. Signatures, `ContextMasked`, spill, eviction

### Current serialization truth

- `thought_signature` exists **only on tool calls**: `ToolCall.thought_signature` (`domain.rs:173-176`), captured `framing.rs:326-342`, accumulated `accumulator.rs:346-347`, journaled via `AssistantMessageData.tool_calls`, replayed verbatim as `extra_content.google.thought_signature` (`router.rs:1681-1683`).
- **Thinking text has no signature field**: `Message.reasoning: String` (`domain.rs:401-408`) replayed as bare `reasoning_content` (`router.rs:1665-1666`). So the HTTP 400 "Invalid Signature" surface is precisely: a tool-call signature surviving while its companion reasoning is altered/removed (or vice versa). They must be cleared **together or not at all**.

### `EventKind::ContextMasked` design (new, analogous to `ContextCompacted` `domain.rs:712-728`)

```
#[serde(rename="session.context_masked")]
ContextMasked { masked_until_seq: u64, #[serde(default,skip…is_zero)] tokens_before: u64, tokens_after: u64, #[serde(default,skip…)] model: Option<String> }
```

- Fold arm in `ports/history.rs:200-295` `apply_history_event` beside `ContextCompacted` (`:248-275`): for every entry `seq <= masked_until_seq`: `message.reasoning.clear()` **and** `tool_calls.iter_mut().for_each(|c| c.thought_signature=None)`. Text/tool-calls/ids untouched (call/result pairing survives). Later mask supersedes earlier (fold applies max boundary naturally since clearing is idempotent). Because live actor folds through the same fn (`session_actor.rs:1330`), live + reopen replay mask identically with **one** implementation; the router stays faithful (no boundary knowledge needed at wire layer — correct boundary).
- Journal stays durable-original: mask is a fold projection, so rewind truncating past the mask event restores unmasked replay for free.
- **shake → soft strictly at threshold**: today there are no tiers — one trigger at 85% (`compaction.rs:25`, cross-multiplied check `:438-450`, `bypass_threshold` for reactive overflow) → summarizer compaction. Proposed tiers:
  - *shake* (pre-threshold, projection-only, never journaled): existing `superseded_read_results` collapse (`compaction.rs:483-490`, marker `:181ff`) — already projection-only by construction. Extend shake with request-time reasoning/signature stripping for old entries **only inside the summarizer-input assembly**, never in actor history.
  - *soft* (=`ContextMasked`, journaled): fires at the existing threshold check (`:438-450`) **instead of** summarizing first. Boundary from existing `find_compaction_cut` (`:159-176`, call site `:464-465`): mask everything before `cut_idx`, keep the `keep_recent` tail (20 000 tok default `:27`, clamped `window/4` `:456-459`) fully signed. `tokens_after` = chars/4 estimate like `ContextCompacted` (`domain.rs:710-711` precedent). Escalate to today's `ContextCompacted` only if post-mask estimate still ≥ threshold or no cut exists. Anti-loop: `dropped_has_real` guard analogue (`compaction.rs:470-476`) — don't journal a mask that clears nothing.
- Risk: providers other than Gemini ignore `extra_content` — clearing is a no-op for them; masking costs KV-cache prefix stability (mutated prefix) — that's precisely why it's soft-tier-at-threshold, not per-request shake, in history.

### Spill mid-size outputs

Today `bound_output` spills only when elision/clamping occurred (`output_sink.rs:103-150,210`, inline budget 50 KiB `:20-32`); mid-size non-elided output (≤50 KiB, no clamp) stays inline, and artifact-read path passes `spill_allowed=false` to prevent recursion (`:103-106`). Minimal change: in `bound_output_text`, set `needs_spill = spill_allowed && (clamped_any || text.len() > SPILL_FLOOR)` with e.g. `SPILL_FLOOR=8KiB` new `OutputLimits` field — full original goes to `ArtifactStore::put` (`:260-273`), inline keeps head 60%/tail 25% (`:155-210`) + `artifact://<id>:raw:1-N` footer. Store failure already degrades to elided inline (`:274`). **Do not spill the compaction summary itself**: it is journaled inline (`compaction.rs:676-686`, bounded by 4096-token summarizer output `:54`) — journal is the source of truth; an artifact-only summary would add a loss path for zero gain.

### LRU eviction protection

**No LRU exists today**: `FsArtifactStore` rejects puts past the 256 MiB whole-store budget, never evicts (`artifacts.rs:52-55,187-188`); only `dispose_session` (session delete, `app_host.rs:493-500`) removes a session dir (`artifacts.rs:321ff`). Active-summary artifacts therefore cannot be evicted under current policy — state this in spec as the protection mechanism. If LRU is ever introduced: exempt ids referenced by the latest `ContextCompacted` (journal scan at `put` time, host-side), and add a `pin` bit to `ArtifactMeta` (`ports.rs:1870-1876`, currently only `content_type`) — engine-portable, host-enforced. Until then, budget-reject is strictly safer than eviction for correctness.

---

**Risks/notes for synthesis:** (a) native timing fields unverified through 9Router — opportunistic parse, engine fallback covers absence; (b) `generation_ms` on `ModelUsage` not top-level `TurnSummary` — deliberate, precedent-consistent; (c) pi-shell drain needs no change, only a regression test; (d) G3 NotFound-on-replay is load-bearing for Kotlin — keep; (e) pending-gate-on-open is normally empty by construction (actor close) — status probe is the real surface; (f) mask-at-fold must clear reasoning+signatures atomically per entry or not at all.

## ResearchB5 (agent://ResearchB5)

# Block 5 — Shadow Git checkpoints + Unified Hooks/TTSR design (read-only)

HEAD verified `307d1864` (`git://log?limit=20`). No edits/builds run.

---

## 1. Primitive inventory (existing, reusable)

### 1a. `pi-vcs` (`crates/pi-vcs/src/git/mutate.rs`, `diff.rs`, `lib.rs`)

| Primitive | Evidence | Reuse for shadow |
|---|---|---|
| `Repo::create_checkpoint(session,turn_seq)->token` / `restore_checkpoint(token)` facade | `crates/pi-vcs/src/lib.rs:127-141`; impl `mutate.rs:400-431` (`create_checkpoint` 401-410, `restore_checkpoint` 420-431) | Semantics to mirror, **not** storage: today writes loose ref `refs/aragent/checkpoints/<session>/<seq>` (`mutate.rs:31-32,1225-1228,1271-1273`) into the *user's* `.git/common_dir` |
| `capture_worktree_tree` — tracked-only tree from real index, refreshed from worktree, index read-only, rejects unmerged entries, skips gitlinks | `mutate.rs:1296-1335` (stage via `stage_one` 1108-1140, `write_index_tree` 1170-1206) | Core algorithm; shadow variant replaces "tracked set" with "walk-minus-exclusions set" |
| `capture_worktree_tree_oid` (no ref write) | `mutate.rs:395-399` | Diff-scope computation + loop-guard token |
| `restore_index_paths(root,repo,index,files)` — materializes blobs, symlink-safe (`reject_checkout_symlink_ancestors` 1595-1614, `remove_checkout_path` 1617-1627), exec bit 0o755/0o644 | `mutate.rs:1533-1593` | Direct reuse, with `files`=diff-scope (see §2) |
| `remove_checkpoint_extras` — deletes worktree files in real index but absent from checkpoint tree; untracked untouched | `mutate.rs:1337-1372` | **Do not reuse as-is** — in shadow there is no real index; scope deletions to diff∩(was-in-shadow-tree) only |
| `read_tree(treeish, index_path: Option<&Path>)` — write index to *alternate* path | `mutate.rs:459-472` | Shadow index file without touching user's `.git/index` |
| `write_tree(index_path)` | `mutate.rs:474-486` | Shadow tree build from shadow index |
| `stage_files` / `collect_stage_paths` / `is_ignored` / `load_ignore_patterns` (root `.gitignore` + `.git/info/exclude` only) | `mutate.rs:95-125,1088-1106,1664-1701` | Walk+ignore skeleton; nested `.gitignore` handling must be added (current loader is root-only — known gap) |
| `walk_files` — skips root `.git` and nested repos (`is_nested_repo` 1629-1631 checks `path.join(".git")`) | `mutate.rs:1641-1662` | Reuse verbatim for shadow walk |
| `diff_text(DiffOptions{base,head,files,cached,max_output_bytes})`, `diff_tree`, `changed_files`, `numstat` | `diff.rs:33-89`; types `types.rs:133-148` | Diff-scoped restore + checkpoint diff preview |
| `gix::init(worktree_root)` + alternates wiring (`detach_git_dir`) | `mutate.rs:906-995` (init at 959) | Precedent for creating a fresh repo dir + `objects/info/alternates` chaining |
| `GitRepo::discover` / `discover_info` (pure fs walk, `.git` pointer files, commondir, reftable detect) | `git/mod.rs:1-10` doc; `open.rs:23-48` (`gix()` rejects reftable, thread-local handle) | Shadow repo is *discovered-by-path*, never discovered by walking workspace |
| Loose-ref write `write_loose_ref(common_dir, token, Target::Object(tree))` | `mutate.rs:1271-1273,2353ff` | Shadow refs under shadow gitdir |
| Commit hooks runner (process-group, `PipeDrain`, 500 ms EOF grace, timeout) | `mutate.rs:34-38,743-880` (`run_commit_hook`) | Precedent for host-side shell-hook execution safety (deadline + group kill + bounded pipes) — engine must not do this itself |

Deps: `gix 0.91` features `index, worktree-mutation, status, excludes, dirwalk` (`Cargo.toml:256-269`); `pi-vcs/Cargo.toml:12-18` = `gix, gix-fs, pi-sys, thiserror, tokio` only, **MIT** (`pi-vcs/Cargo.toml:4`) — donor-clean.

### 1b. Engine port (`crates/aragent-engine/src/ports.rs`)

`GitPort` trait `ports.rs:1782-1817`: `repo_info, status, diff, log, read_blob, tracked_and_changed_files, files_for_scope (default Unavailable), create_checkpoint(CheckpointRef), restore_checkpoint(CheckpointRef), write_tree(session_id)->String (default UnsupportedCapability)`. Plain types only, no gix crossing (`ports.rs:1779-1781`); `CheckpointRef{session_id,turn_seq}` + `ref_name()` at `ports.rs:1671-1690`. `UnavailableGitPort` `ports.rs:1823-1856`.

Checkpoint call sites (already non-fatal, keep this contract):
- Create: `session_actor.rs:741-744` — `let _ = git.create_checkpoint(...)` before turn, comment 734-740 "absence must never fail the turn"; invoked `session_actor.rs:1807`.
- Restore: `session_actor.rs:750-761` — warn-log only (`rewind.checkpoint_restore_failed`), never errors rewind; invoked at `session_actor.rs:720` after `hooks.reset_session` (693) and hashline clear.
- `write_tree` loop-guard token: Android supplements tracked OID with FNV-1a over sorted non-ignored untracked `(path,size,mtime_ns)` (`aragent-android/src/git.rs:368-406`) precisely because tracked-only capture misses bash-created files.

### 1c. Android adapter (`crates/aragent-android/src/git.rs`)

`AndroidGitPort{root, git_bin, release_gix_after_op, repo: OnceLock<Repo>, op_lock}` (`git.rs:36-65`); builder precedent `with_release_gix_after_op` sharing `op_lock` (`git.rs:77-96`); all ops via `spawn_blocking` + per-repo mutex + gix-handle release (`git.rs:130-165`); path-free error mapping `map_vcs_error` (`git.rs:532-560`); rev/path validation (`git.rs:506-530`). Constructed once per workspace at `workspace_manager.rs:80` with only `root` — **no app-data path today**. App `filesDir` is known at JNI init (`jni.rs:121-126`, `log.rs:76-77` `FILES_DIR` OnceLock) but never passed to `AndroidGitPort`.

Current limitation (mot)== whole checkpoint feature silently no-ops outside a real git repo (`require_repo` `git.rs:114-118`), pollutes user `.git` with `refs/aragent/*`, and captures tracked files only.

---

## 2. Shadow Git design

### 2.1 Storage layout (host-owned, engine sees only `CheckpointRef`)

```
<app_data>/checkpoints/<workspace_hash>/
  gitdir/            # shadow GIT_DIR (own objects/, refs/, config bare-ish)
    objects/  refs/aragent/checkpoints/<session>/<seq> -> tree OID (loose ref)
    index.shadow     # own index file (GIT_INDEX_FILE equivalent via index.set_path)
    HEAD             # detached at empty/unborn; never read by user git
    config           # core.repositoryformatversion, extensions.objectFormat=sha1
  meta.json          # {workspace_root_canonical, created_at, format_version}
```

- `workspace_hash` = hex SHA-256 (engine already depends on `sha2` `aragent-engine/Cargo.toml:15`, but hashing is **host-side**; pass root `PathBuf` in, digest in Android crate) of canonicalized workspace root string. Collision bound: store `meta.json` root and verify on open; mismatch ⇒ rename aside `.stale-<ts>` and re-init (never merge).
- No `.git` created/renamed in workspace; shadow gitdir rooted outside workspace ⇒ safe even when workspace is read-only/shared. `gix::init`-equivalent: create dirs + minimal `config`/`HEAD` manually in host code (avoid `gix::init(root)` which writes `<root>/.git` — cf. `mutate.rs:959` usage context) then open with `open_options()`-style env isolation (`open.rs:55-83`: deny `GIT_*` location overrides).
- Alternates: **none** — shadow objects are self-contained (deliberate: restore must work after user runs `git gc`/rebase). Cost: duplicating blobs per workspace; bounded by exclusions + `max_file_mb` (§2.3) and checkpoint GC (§2.6).

### 2.2 `GitPort` extension sketch (engine types only, additive + defaulted)

```rust
// ports.rs — new, all with Unavailable-defaults so existing impls compile
pub struct ShadowCheckpointRequest { pub checkpoint: CheckpointRef,
    pub excludes: Vec<String>,        // glob-ish, host compiles
    pub max_file_mb: u32 }
pub struct ShadowRestoreReport { pub restored: Vec<String>, pub removed: Vec<String>,
    pub skipped_excluded: Vec<String>, pub skipped_too_large: Vec<String> }
pub trait GitPort {
  async fn shadow_create(&self, req: &ShadowCheckpointRequest) -> Result<ShadowRestoreReport>;
  async fn shadow_restore(&self, checkpoint: &CheckpointRef) -> Result<ShadowRestoreReport>;
  async fn shadow_list(&self, session_id: &str) -> Result<Vec<CheckpointRef>>; // default []
  async fn shadow_prune(&self, keep_per_session: usize) -> Result<u32>;         // default 0
}
```

Keep existing `create_checkpoint/restore_checkpoint` for real-repo fast path; engine `session_actor.rs:741-761` switches to `shadow_*` when `repo_info()==None` **or** always (preferred: always — uniform semantics, no user-`.git` writes). Non-fatal contract preserved: `session_actor` keeps `let _ =` / warn-only.

### 2.3 Capture algorithm (host: `pi-vcs::ShadowRepo` in new `git/shadow.rs`, called from `AndroidGitPort`)

1. Open/create shadow gitdir (§2.1); open via gix with `index_path = gitdir/index.shadow`.
2. **Universe**: if real repo discovered → candidate set = real-index tracked ∪ untracked-non-ignored (fixes today's untracked blind spot, cf. `git.rs:368-406` workaround). If no repo → walk (`walk_files` `mutate.rs:1641`) skipping `.git/` dir itself and any path containing a `.git` entry (nested repo boundary, `is_nested_repo` `mutate.rs:1629`).
3. **Hard exclusions (never captured, even if tracked)** — checked before staging:
   - any path component `.git` (root or nested);
   - `.env`, `.env.*` (except `.env.example`/`.env.sample` — templates are safe and often tracked);
   - `.aragent-tmp/**` (host temp, `workspace.rs:28`);
   - symlinks to outside root (record as symlink blob only if target resolves inside; else skip+report);
   - files `> max_file_mb` (default 4 MiB, mirroring `MAX_BLOB_BYTES` `git.rs:30`; skip+report, never truncate silently);
   - binary sniff: NUL in first 8 KiB ⇒ skip unless already tracked-em… — recommend: capture tracked binaries, skip untracked binaries >1 MiB.
4. **`.gitignore`**: root + `info/exclude` via reuse (`load_ignore_patterns` `mutate.rs:1664`), **plus** per-directory `.gitignore` stack collected during walk (new code; root-only loader is the known gap). Negation `!` handled by `is_ignored` (`mutate.rs:1680-1700`). Hard exclusions win over negation.
5. Stage each survivor via `stage_one` logic (`mutate.rs:1108`) into shadow index; `write_index_tree` (`mutate.rs:1170`); write loose ref `refs/aragent/checkpoints/<session>/<seq>` in shadow gitdir. Real `.git/index` and `HEAD` untouched (same guarantee as `lib.rs:130-134`).
6. Failure ⇒ return `Err` to port; engine treats as non-fatal (§2.2). Partial blobs are harmless (unreferenced objects).

### 2.4 Diff-scoped restore (the safety-critical change)

Current `restore_checkpoint` deletes every real-index path absent from tree (`remove_checkpoint_extras` `mutate.rs:1337`). Shadow restore must **not** do this. Algorithm:

1. Capture current tree OID into a throwaway (no ref) using §2.3 universe rules (`capture_worktree_tree_oid` precedent `mutate.rs:395`).
2. `changed = diff_paths(checkpoint_tree, current_tree)` via index-entry set symmetric difference + OID compare (pure index math on shadow indexes; reuse `index_from_tree` as in `mutate.rs:425-430`).
3. `scope = changed − hard_excluded − too_large`. **Untracked files never in scope** (they were never captured, and current-capture universe excludes untracked-not-in-shadow-tree for restore purposes — track "shadow-known paths" = checkpoint tree ∪ current shadow index paths).
4. Materialize `scope` from checkpoint via `restore_index_paths(..., files=scope)` (`mutate.rs:1533` already filters by `path_matches`); deletions only for paths in scope that exist in current shadow tree but absent in checkpoint.
5. `.env*` in scope ⇒ skipped + listed in report; restore can never wipe a credential file created after checkpoint.

### 2.5 Rollback

- Before restore step 4, capture a **safety checkpoint** `refs/aragent/checkpoints/<session>/rollback-<seq>-<ts>` of current state; if restore errors midway, auto-restore safety tree (same diff-scope routine) and return original error. π precedent: `WorktreeAddClaim` RAII unwind (`mutate.rs:1848-1905`) — apply same "armed until success" pattern host-side.
- All-or-nothing per-file via `remove_checkout_path` atomicity (`mutate.rs:1617`); write to temp sibling + rename where fs permits (host `atomic_write.rs` precedent).

### 2.6 GC / lifecycle

`shadow_prune(keep_per_session=20)`: list refs by prefix, delete loose refs beyond N newest `(session,seq)`; unreachable objects left for eventual `gix gc` — **not** run implicitly (cost on Termux); prune is ref-only, filesystem reclamation via host maintenance task. Session delete ⇒ prune that session's refs (hook from host session-delete path, not engine).

### 2.7 Engine/host split (shadow)

| Concern | Engine (`aragent-engine`) | Host (`pi-vcs` + `aragent-android`) |
|---|---|---|
| Types | `CheckpointRef`, `ShadowCheckpointRequest/Report` plain structs (`ports.rs`) | gix `ObjectId`, index/tree ops |
| When | `session_actor.rs:1807` create, `:720` restore; non-fatal | spawn_blocking + op_lock (`git.rs:130-165`) |
| Paths | **none** (never sees `<app_data>` or shadow gitdir) | owns `<app_data>/checkpoints/<hash>/`, `filesDir` from `jni.rs:121` |
| Exclusions policy values | carries `excludes`/`max_file_mb` config | enforces hard-exclusion floor (cannot be overridden by config) |
| Errors | warn-log (`session_actor.rs:754-760`) | path-free `ApiError` mapping (`git.rs:532`) |

New constructor: `AndroidGitPort::new(root).with_shadow_dir(app_data.join("checkpoints"))` following `with_release_gix_after_op` builder (`git.rs:77-96`, must share `op_lock`). Wired at `workspace_manager.rs:80`.

---

## 3. Hooks — current semantics (ground truth)

`crates/aragent-engine/src/hooks.rs` (1201 lines incl. tests; prod ~510).

**Layers** (module doc `hooks.rs:1-26`, traits 45-75):
- **L0 `ObserverHook`** (`hooks.rs:50-55`): `on_turn_start/on_turn_end/on_tool_result`, no-op defaults, cannot veto.
- **L1 `MutatorHook`** (`hooks.rs:61-65`): `before_model_call(&mut BeforeModelCall{request})` (113-118), `before_tool_call(&mut BeforeToolCall{arguments,subjects})` (121-131), `after_tool_call(&mut AfterToolCall{execution})` (146-155). Registration order, each sees prior revisions (`hooks.rs:57-60`).
- **L2 `GateHook`** (`hooks.rs:69-74`): `before_tool_call(&ToolGateEvent)->HookDecision{Continue|Block{reason}}` (36-42) on **post-mutation** args with recomputed subjects (`run_gates` `hooks.rs:363-390`); first Block wins, later gates skipped. `before_tool_call` = mutators then gates (`hooks.rs:392-395`); split API `run_before_mutators`/`run_gates` (349-390) for parallel `Shared` batches.
- **L3 `StreamRule`** (`hooks.rs:157-179`): `{name, matcher_digest: Option<String>, matcher_entries: Vec<String>, injection, repeat_gap: Option<u32>}`; equality match only (`stream_rule_matches` `hooks.rs:502-516`); `None`=once/session, `Some(gap)`=again after `gap` completed turns (`SessionStreamState::eligible` `hooks.rs:196-204`, `Some(0)`→1); state in-memory/pipeline-scoped, ≤64 sessions FIFO eviction (`hooks.rs:185,206-241`); `on_turn_end` advances counter (`hooks.rs:314-327`); `reset_session` clears (`hooks.rs:484-492`).

**Call sites:**
- Tool gates/mutators: sequential `tool_scheduler.rs:137-150` (inside `execute_call`, pre-validation) and parallel path `tool_scheduler.rs:645-660`; gated by `has_tool_hooks()` (`hooks.rs:299-303`) to skip hot path.
- `after_tool_call`+`on_tool_result`: `session_actor.rs:2018-2035` (before journal append), nested `tool_scheduler.rs:782`.
- `on_turn_start`: `session_actor.rs:1808-1812` (after checkpoint 1807). `before_model_call`: `session_actor.rs:1860-1864` per step. `on_turn_end`: `session_actor.rs:1487-1493` in `finish_turn`.
- **TTSR**: streaming `check_buffer` per delta on accumulated text buffer (`turn_loop.rs:517-528` for text; reasoning/tool-args analogous), final-response projection `check_response` (`turn_loop.rs:440-465`: text, reasoning, per-tool `matcher_digest/matcher_entries` from registry). Match ⇒ cancel child stream (`note_stream_matches` `turn_loop.rs:363-380`), retry attempt, journal `ttsr_injection` (`domain.rs:735,1970-1974`; engine test `ttsr.rs:48-106`).
- **Re-arm**: `reset_session` called on rewind (`session_actor.rs:693`) and after successful compaction (`compaction.rs:705`).
- **Installation**: code-only. `AppHost::set_hooks(Arc<HookPipeline>)` (`app_host.rs:221-226`), snapshot at session open (`app_host.rs:228-234`), default empty pipeline (`app_host.rs:211`). **No config-file loading exists anywhere in engine** (grep: no `hooks.json`/`PreToolUse` outside policy-protection of `.aragent/hooks/**` writes: `policy.rs:494-543` `is_protected_path`/`protected_write`, `ports.rs:2503-2506` Ask floor). Subagents inherit snapshot (`app_host.rs:1572` comment; test `subagents.rs:784-797`).

**Portability**: engine prod has zero `std::fs` (only hit is test code `edit_core/hashline/snapshot.rs:609-619`); `hooks.rs:24-26` "std + domain/ports only"; `aragent-engine/Cargo.toml:12-22` deps = serde/tokio/sha2/etc, no fs/git/http crates. File reads go through `Workspace` port (`ports.rs:513-600`: `read_text/read_whole/probe_literal_path`), precedent: context files `.aragent/RULES.md` etc loaded via workspace at `context_build.rs:334-397`.

---

## 4. Unified hooks design

### 4.1 Two sources, one pipeline (no engine fs)

**Agent hooks (existing, unchanged):** host builds `HookPipeline` in Rust, calls `set_hooks` (`app_host.rs:221`). This remains the trusted, code-level surface.

**Project hooks (new):** declarative file `.aragent/hooks/hooks.json` in workspace, loaded **by host** (Android crate) via `Workspace::read_text` equivalent at session open, parsed to engine-owned config types, compiled into `GateHook`/`MutatorHook`/`ObserverHook` adapters + `StreamRule`s, then `set_hooks`. Engine only receives the compiled pipeline — preserving the std::fs ban structurally, not by convention.

### 4.2 File schema (v1, declarative-first, shell optional & host-gated)

```jsonc
{
  "version": 1,
  "hooks": [
    { "event": "PreToolUse",  "matcher": { "tool": ["write","edit","bash"] },
      "action": { "type": "deny_glob", "paths": ["**/.env*"] } },
    { "event": "PreToolUse",  "matcher": { "tool": "bash" },
      "action": { "type": "inject", "text": "…" } },
    { "event": "PostToolUse", "matcher": { "tool": ["write","edit"] },
      "action": { "type": "shell", "command": ".aragent/hooks/after.sh",
                  "timeout_ms": 5000, "on_error": "warn" } },
    { "event": "Stop",        "action": { "type": "inject", "text": "…" } },
    { "event": "PreCompact",  "action": { "type": "shell", "command": "…", "on_error": "ignore" } },
    { "event": "StreamRule",  "name": "no-apology",
      "matcher_entries": ["As an AI language model"],
      "injection": "…", "repeat_gap": null }
  ]
}
```

Action types v1 (declarative, engine-compilable without I/O): `allow | deny | deny_glob | ask | inject | rewrite_args{splice} `. `shell` is the **only** imperative action and is host-executed (§4.4).

### 4.3 Event mapping to existing pipeline

| Project event | Engine seam | Evidence / new work |
|---|---|---|
| `PreToolUse` | `GateHook::before_tool_call` (deny/ask) + `MutatorHook::before_tool_call` (inject/rewrite) | `hooks.rs:61-74,349-395`; new `FileGateHook` adapter in host crate implementing `GateHook` over parsed rules — zero engine change |
| `PostToolUse` | `ObserverHook::on_tool_result` (shell observe) / `MutatorHook::after_tool_call` (rewrite result) | `hooks.rs:50-65`; call sites `session_actor.rs:2018-2035` |
| `Stop` | `ObserverHook::on_turn_end` | `hooks.rs:54,314-327`; site `session_actor.rs:1487` |
| `PreCompact` | **new**: `ObserverHook::on_pre_compact` (default no-op) fired at top of `compact_history` | Site: `compaction.rs:391-399` (after single-flight/cooldown gates, before cut-finding 464); must run under existing `CompactionGuard` (553) so shell timeout can't wedge compaction — bounded by its own timeout, errors swallowed per `on_error` |
| `StreamRule` | existing `StreamRule` + `add_stream_rule` | `hooks.rs:157-179,281-291`; compiler maps JSON → struct 1:1 |

Ordering guarantee: project hooks register **after** agent hooks (agent = trusted override), documented + tested; `add_stream_rule` replace-by-name semantics (`hooks.rs:281-291`) let agent rules shadow project rules of same name.

### 4.4 Shell actions — host execution only

Shell hooks execute through host `Shell` port (`ports.rs:1482-1520` `exec(command, timeout, cancel)`), **never** engine-side `std::process`. Host builds command string, passes JSON payload on stdin-equivalent (argv-visible; payload = `{session_id,turn_id,tool,arguments}` serialized by host adapter, secrets already redacted by existing journal pipeline — cf. `session_actor.rs:2046-2064` journal shape). Exit-code contract: `0`=allow/continue, `2`=block with stderr as reason (PreToolUse only), other/`on_error` per rule (`warn|ignore|block`). Timeout mandatory (default 5 s, cap 30 s), `CancelSignal` threaded from turn cancel. Reuse safety posture from `run_commit_hook` (`mutate.rs:743-880`): process-group kill + bounded output — host `PiShellAdapter` already provides timeouts/caps via `ShellOutput` (`ports.rs:1484-1489`).

File writes to `.aragent/hooks/**` already force `Ask` (`policy.rs:494-543`, `ports.rs:2503-2506`) — keep: editing project hooks is a prompt, executing them is not separately prompted unless rule `action.type=shell` and trust below says otherwise.

### 4.5 Semantics requested in brief — concrete mechanisms

1. **Soft mode with in-flight reservation.** Add engine field to `HookPipeline`: `soft_mode: AtomicBool` (default off). When on, `GateHook` Block decisions from *project-file* gates are downgraded: call proceeds, but a reservation counter (`in_flight_soft_blocks: AtomicUsize`, incremented at downgrade, decremented in `on_tool_result`/`after_tool_call`) is tracked; at ≥3 concurrent reservations or same-tool repeat within turn, mode auto-escalates to hard for remainder of turn (log `hook.soft_escalated`). Rationale: prevents a bad project hook from deadlocking a turn mid-flight while still bounding damage. Engine-side state only — no I/O. (Analogous precedent: `cross_turn_warning_pending` soft-warning flag `session_actor.rs:286-292`.)
2. **Double reminder on untouched target file.** `MutatorHook` adapter (host-compiled) tracks `(session, tool, canonical_path)` of `read` calls via `on_tool_result`; on `write/edit` to a path never read this session, first call ⇒ inject reminder into `AfterToolCall.execution.content` (append system-interrupt line, precedent `TOOL_LOOP_REDIRECT` `repetition.rs:24-27`); second identical untouched write ⇒ `Block` ("read the file first"). State: bounded `HashMap` in adapter, cleared on `reset_session`-equivalent (see 3). Canonicalization reuses `policy::normalize_subject_path` (`policy.rs:497`).
3. **Re-arm on compact.** Already exists: `reset_session` at `compaction.rs:705` + rewind `session_actor.rs:693`. Project-hook adapter state (read-set, soft reservations, fired stream rules) resets through the same call — implement adapter reset by registering internal `ObserverHook` whose `on_turn_end` is *not* used; instead pipeline gains `reset_session` fan-out to a new optional `SessionResetter` trait object list (default no-op). Also re-arm stream rules fired pre-compact (existing behavior — keep, document).
4. **Hash-based ask trust.** When `PreToolUse` action=`ask` resolves `AllowAlways` (existing `ApprovalDecision::AllowAlways{patterns}` `ports.rs:2139-2143`; pattern keys `policy.rs:545-560`), host additionally stores `sha256(hooks.json bytes + canonical_path)` → allow-always record. Subsequent sessions: if file hash unchanged, remembered pattern applies without prompting; any edit to `hooks.json` invalidates (hash mismatch ⇒ re-prompt). Storage: host-side (AndroidSharedPreferences/files under app_data), engine sees only `allow_always_matches` (`ports.rs:2606-2607`) — no engine fs. Protected-path Ask floor (`policy.rs:516-520`) is **never** covered by hash trust.
5. **Per-session emergency toggle.** `HookPipeline::set_enabled(bool)` (engine, `AtomicBool`): when false, `run_gates` returns Continue, mutators/observers skipped, stream checks return empty — but `reset_session`/counters still update so re-enable is consistent. Exposed via protocol command `hooks.set_enabled{session_id,enabled}` (host→engine, no fs). Default enabled. Toggle state is session-scoped because pipeline is snapshotted per actor (`app_host.rs:228`, `session_actor.rs:379`).

### 4.6 Engine/host boundary (hooks)

| Item | Engine | Host |
|---|---|---|
| Pipeline, layers, L3 state, soft-mode counters, emergency toggle | ✅ `hooks.rs` (+ `AtomicBool` fields) | — |
| `hooks.json` discovery/parse/hash | types only (`HookFileConfig` serde structs in engine — serde already dep) | reads file via `Workspace` port, computes SHA-256, compiles adapters |
| Shell execution | — | `Shell::exec` (`ports.rs:1482`), timeouts, group-kill |
| Ask trust store | `ApprovalPort` decisions only (`ports.rs:2150-2155`) | hash-keyed persistence in app-private storage |
| `PreCompact` firing point | `compaction.rs:391` call into pipeline | shell action execution |

---

## 5. Risks

1. **Shadow storage growth** on Termux: full-tree blobs per turn, no pack/gc initially. Mitigations: `max_file_mb`, hard exclusions, `shadow_prune` ref-GC (§2.6), dedup is free (identical content = identical blob OID, `stage_one` hashes). Residual: many-turn sessions with large binaries — recommend host-side size telemetry before enabling by default.
2. **Restore/data-loss**: diff-scoped design (§2.4) is the mitigation; the critical invariant — untracked and `.env*` never deleted — needs a dedicated test matrix (untracked created post-checkpoint, `.env` edited post-checkpoint, tracked file deleted post-checkpoint, symlink swap). Existing `remove_checkpoint_extras` behavior must **not** leak into shadow path.
3. **Nested-repo/submodule confusion**: walk-based capture will happily ingest a nested repo's files if `.git` marker check is bypassed by a symlinked dir. `walk_files` uses dirent file_type (`mutate.rs:1648-1661`) — shadow walk must `symlink_metadata` every dir component, mirroring `reject_checkout_symlink_ancestors` (`mutate.rs:1595`).
4. **Workspace identity**: `workspace_hash` from canonical root breaks if user moves workspace (`mv proj proj2`) — shadow history orphaned (acceptable: checkpoints are session-scoped anyway); `meta.json` check prevents cross-workspace bleed.
5. **Project-hook supply chain**: `hooks.json` + shell actions = arbitrary code exec on session open. Existing `.aragent/hooks/**` write-Ask (`policy.rs:516`) protects *writing*, not *loading from a cloned repo*. Require: trust prompt on first shell-hook use per workspace (hash-trust §4.5.4 covers re-runs), declarative-only (no `shell`) until trusted. Never execute shell hooks from paths outside workspace root.
6. **Hook ordering surprises**: project `PreToolUse` deny vs agent mutator rewrite — order is registration order (`hooks.rs:349-390`); document agent-first/project-second and test the composition, since `run_before_mutators`→`run_gates` split means a project mutator runs *before* an agent gate even if registered later. Acceptable if documented; flag in `hooks.json` schema docs.
7. **TTSR false positives on compaction re-arm**: after `reset_session` (`compaction.rs:705`), a stream rule whose injection text appears in the summary can immediately re-fire next turn. Pre-existing behavior; note in schema docs (`repeat_gap` recommended for project rules).
8. **Performance**: shadow capture walks whole workspace per turn (status-quo already hashes untracked `git.rs:368-406` per `write_tree` call). On large trees this is O(files) per turn — mitigated by exclusions; consider mtime/size pre-filter against shadow index stat cache (future optimization, not v1).

## 6. Implementation order (suggested)

1. `pi-vcs`: `ShadowRepo` (capture/restore/prune) + unit tests on tempdir, no Android changes. Reuses `stage_one`/`write_index_tree`/`restore_index_paths`/`walk_files`.
2. Engine: `GitPort::shadow_*` defaulted methods + request/report types; `session_actor` switches create/restore to shadow with fallback to legacy when `Unavailable`.
3. Android: `with_shadow_dir` builder + `workspace_manager.rs:80` wiring from `filesDir`.
4. Engine: `HookPipeline` — `enabled` toggle, soft-mode counters, `on_pre_compact` observer method, `SessionResetter` fan-out.
5. Host: `hooks.json` loader/compiler (declarative actions first), then shell actions behind hash-trust prompt.

## ResearchB6 (agent://ResearchB6)

# Block 6 — EmbeddingPort contour, URL search, `<1B` local models (read-only)

Verified `HEAD 307d1864` (`git://log`).

## 1. Current-state map

| File | Role today |
|---|---|
| `crates/aragent-android/src/memory_store.rs:44` | `SCHEMA_VERSION=2`; `:133-144` dormant `memory_embeddings(memory_id TEXT FK ON DELETE CASCADE, model TEXT, dim INTEGER>0, embedding BLOB, created_at INTEGER, PK(memory_id,model))` + model index. Created in `initialize():716` (v0/v1→v2/repair paths, `:741ff`). Header `:1-9` explicitly says embeddings machinery was *not* ported — table preserved verbatim from donor. No reader/writer of embeddings anywhere (grep: only deletes below). |
| `memory_store.rs:374` `add()`, `:440` `recall()`, `:545` `update_visible()`, `:596` `delete_visible()` | Recall is FTS5-only: `query_tokens():958` (≤16 deduped alphanumeric tokens) → `fts_query():977` (`"tok"* OR …`) → `bm25(memories_fts)` ordered in one Immediate transaction (`:440-500`), then `access_count` bump. Scope gate `filter_clause():946` (global ∪ own project cwd). |
| `memory_store.rs:587,604` | `update_visible`/`delete_visible` already `DELETE FROM memory_embeddings WHERE memory_id=?` — invalidation hook exists, unused. |
| `memory_store.rs:1196` `impl MemoryPort for SqliteMemoryPort`, `:1244` `recall()` | Async shell over `run_blocking` (`spawn_blocking`, lazy `open_store`). `retain()` calls `store.add(dedupe:true)` and discards returned records. |
| `crates/aragent-engine/src/ports.rs:2326` `MemoryPort`, `:2386` `UnavailableMemoryPort`, `:2437` `WebFetchRequest{url,ranges,raw}`, `:2460` `WebFetchPort`, `:1715` `SessionSearchPort`, `:928` `ToolContext` (fields `memory:935`, `web_fetch:934`, `session_search:947`) | No `EmbeddingPort` anywhere in tree (grep: zero hits). Ports pattern is uniform: `#[async_trait] trait + Unavailable* default`. |
| `crates/aragent-engine/src/tools/web_fetch.rs:30,71,105,240,268` | Tool schema = `{url}` only. `parse_fetch_target` peels `:raw/:N-M/:-N` selectors; host fetch → `render_fetch_body():268`: explicit ranges → `slice_read_ranges`, else `preview_lines():240` = **blind first 300 lines**. No query, no ranking. Output bounded by `output_sink::bound_output`. |
| `crates/aragent-android/src/web_fetch.rs:368-426` | `GatewayWebFetch`: per-hop SSRF resolve+pin (`build_hop_client:312`, fresh reqwest client/redirect), `read_body_guarded:352` (4 MiB via `web_search::read_bounded_body:602`), `html_to_markdown:415` only when `!raw && is_html`. Conversion `eval_kernel/output.rs:39` is regex strip (script/style dropped, `[text](href)` kept, tags stripped) — headings survive only as plain lines. |
| `crates/aragent-engine/src/tools/session_search.rs:24,102` + host `crates/aragent-android/src/store/search.rs:135,86` | Substring (not lexical-ranked) scan: case-insensitive `make_snippet` (±60 chars, unicode fold map), caps 8 MiB line / 500k lines / 512 sessions. Text extracted only from `user.message/assistant.message/tool.result/session.compacted` (`search.rs:71`). |
| `crates/aragent-android/src/router.rs:26-118,139,263-278,340,1084` | `RouterConfig{base_url,api_key,allow_remote_api_url}`: loopback-only rail by default, root-path only, `with_loopback_optional_key:53` (empty key OK, Ollama-style), `with_remote_api_url:61`. `join_endpoint:139` dedups `/v1` prefix; `request():267` sets Bearer; endpoints `/v1/chat/completions`, `/v1/models`. TLS via `router/tls.rs:53,65` (`remote_client_builder`/`loopback_client_builder`, rustls+ring, webpki-roots). |
| `crates/aragent-android/src/bridge.rs:1438,1441,1445,1455,1479` | Composition root: `GatewayWebSearch(router_url,api_key)`, `GatewayWebFetch::new()`, `SqliteMemoryPort(user_context_dir)`, `RouterModelGateway(RouterConfig::new(router_url,api_key))`, then `host.set_memory(memory)` (`app_host.rs:334`, `Mutex<Option<…>>` field `:114`, snapshotted into `SessionPorts:1434` → actor `:1973`). CLI mirror: `aragent-cli/src/main.rs:140,187`. |
| Engine purity | `aragent-engine/Cargo.toml`: no reqwest/rusqlite/HTTP/SQLite; `grep std::fs` in engine src hits only test code (`edit_core/hashline/snapshot.rs:609`). Android crate (`aragent-android/Cargo.toml:11,36`): `crate-type=["cdylib","rlib"]`, `rusqlite 0.33 bundled`, reqwest already present (`Cargo.toml:285` workspace, `rustls-no-provider`). |

## 2. EmbeddingPort — trait, storage, hybrid recall (no schema change)

**Engine (`ports.rs`, next to `MemoryPort:2326` — pure types only, HTTP-free):**

```rust
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum EmbedKind { Document, Query }          // task-prefix logic stays host-side

#[derive(Debug,Clone)]
pub struct EmbeddingInfo { pub id: String, pub dim: usize, pub max_input_chars: usize }

#[async_trait]
pub trait EmbeddingPort: Send + Sync {
    fn info(&self) -> &EmbeddingInfo;
    async fn embed(&self, texts: &[String], kind: EmbedKind,
                   cancel: CancelSignal) -> Result<Vec<Vec<f32>>>; // each L2-normalized, len==dim, finite
}
pub struct UnavailableEmbeddingPort; // Err(Unavailable) — mirror :2386/:2469
```

**Storage — minimal diff = zero DDL.** Reuse `memory_embeddings:133` as-is; `dim`/`model` columns already key model swaps. Add only methods in `memory_store.rs`:

- `put_embedding(id, model, &[f32])`: validate finite + `len==dim>0`, L2-normalize (don't trust server), encode `f32::to_le_bytes` concat → `INSERT … ON CONFLICT(memory_id,model) DO UPDATE`. Normalization inside store (not only client) makes the invariant local.
- `load_visible_embeddings(cwd, model, cap_rows)`: `JOIN memories` on `filter_clause():946` + `consolidated_into IS NULL` + TTL predicate copied from `recall`, `WHERE model=?`, hard cap (e.g. 1024 rows / 8 MiB BLOB total — refuse beyond, fall back to FTS).
- Update/delete invalidation already in place (`:587,:604`); `add` dedupe-touch path (`:374`) must also refresh-or-keep: keep (body unchanged).

**Hybrid recall (inside `MemoryStore::recall:440`, still one transaction):**

1. Lexical branch unchanged → ranked ids (bm25).
2. Vector branch (only if `query_vec: Option<&[f32]>` supplied by port layer): decode BLOBs `chunks_exact(4)`, dot product = cosine (both normalized — no division, no per-row norm), pure-Rust loop, ~`dim×rows` mults (768×1024 ≈ 0.8M — trivial; no SIMD dep needed).
3. Fuse RRF `k=60`: `1/(60+rank_lex)+1/(60+rank_vec)`, dedupe by id, truncate to `limit`, then existing access-count bump.

**Wiring without touching `ToolContext`/`AppHost` plumbing:** encapsulate in android crate — `SqliteMemoryPort::new_with_embeddings(agent_dir, Option<Arc<dyn EmbeddingPort>>)` (old `new()` delegates `None`; `bridge.rs:1445` passes the configured port). `recall()` embeds query async *before* `run_blocking:1244`; `retain()` embeds newly added records after commit (capture ids from `add()` return — currently discarded at `:1219ff`), best-effort: embedding failure never fails retain. Lazy backfill: rows missing current `model` are embedded on first recall miss, bounded per call. Phase-2 (session_search reuse) would add `AppHost::set_embeddings` mirroring `set_memory:334` + `SessionPorts` field — not needed for memory MVP.

## 3. Direct `/v1/embeddings` client (bypass 9Router) — android only

New `crates/aragent-android/src/embeddings.rs` (`pub mod embeddings;` in `lib.rs:8-23` list), impl of engine trait:

- Own `EmbeddingsConfig{base_url, api_key, model, allow_remote: bool, timeout}` validated with the same rail as `router.rs:87` (loopback-only unless `allow_remote`, no creds/query/fragment/dot-segments) — copy the validator or extract `validate_base_url` to `pub(crate)` in `router.rs`; reuse `join_endpoint:139` → `POST /v1/embeddings {model, input:[…]}` (OpenAI shape serves OpenAI-direct, Ollama ≥0.1.32, llama-server alike).
- Transport: `tls::loopback_client_builder()` (`tls.rs:65`, no-proxy) or `remote_client_builder()` when `allow_remote`; Bearer header pattern from `router.rs:267`; cancellation/timeout via `tokio::select!`+`wait_cancelled` as in `web_search.rs:130ff`; bounded body via `read_bounded_body:602` with key redaction. Parse `{data:[{index,embedding}]}` defensively (sort by index, count==requested, dim stable vs `EmbeddingInfo`, all finite — re-normalize client-side regardless).
- Composition: `bridge.rs:1384` `Bridge::new(...)` gains embedding params (JNI `jni.rs:102ff` grows two strings, or a small `BridgeConfig` struct — prefer struct to avoid arg-order fragility). Default `Disabled` → `UnavailableEmbeddingPort`; memory keeps FTS-only behavior bit-identical.

## 4. Lexical passages ranker for one-shot `web_fetch`

Current flow loses everything past line 300 (`preview_lines:240`) regardless of relevance. **Insertion point: engine tool layer, `render_fetch_body:268`, in the no-ranges/no-tail/non-raw branch only** — pure text function, no HTTP, selectors/raw/read-path (`internal_url.rs:965` `HttpUrlHandler`) untouched.

- Schema: add optional `query` to tool (`web_fetch.rs:54`) and `query: Option<String>` to `WebFetchRequest:2437` (host ignores it; keeps `WebFetchPort` stable for other hosts — or apply ranking purely engine-side from tool args, which is cleaner: host returns full text as today).
- Algorithm (single pass over ≤4 MiB body, no allocs beyond candidates): split into passages on blank lines (merge to 200–2000 chars); tokenize with same rules as `query_tokens:958`; score BM25-lite (tf·idf with doc-length norm — idf computed over the fetched doc itself, zero deps); query-less fallback when `query` absent: heading-line (`#…`) proximity + length-band + link-density/boilerplate penalty (short-line runs, `[]()` density), i.e. “densest body passages,” preserving original line numbers in output (`123|text` format already used by `render_numbered_ranges:250`).
- Reuse snippet windowing pattern from `store/search.rs:86` for the ±context around top hits. Output top-N passages in *document order* (ranking for selection, order for comprehension), capped by existing `bound_output`; record chosen ranges in `WebFetchDetails.notes`.

## 5. LiteRT / loopback extension (`<1B` on-device)

Same `EmbeddingPort` trait; backend chosen by android-side config enum in `embeddings.rs`:

```rust
pub enum EmbeddingBackendConfig {
    Disabled,
    OpenAiCompat { base_url: String, api_key: String, model: String, allow_remote: bool },
    Loopback    { base_url: String, model: String },              // Ollama / llama-server, empty key (router.rs:53 pattern)
    LiteRt      { socket_path: PathBuf, model_id: String, dim: usize }, // host-owned, never tool-arg
}
```

- `EmbedKind::Query/Document` exists precisely for EmbeddingGemma-class models needing task prefixes (`search_query:`/`search_document:`/mean-pooling instructions) — prefixing is the LiteRT adapter's job, engine sees only kind.
- **LiteRT must not be linked into the cdylib.** Adapter speaks length-prefixed JSON/f32 over a Unix socket to a Kotlin-owned LiteRT service (or loopback HTTP) in the app process; feature-gate the socket client `#[cfg(feature="litert")]`, stub returns `Unavailable` otherwise. Model file path resolved by host from app-private files (same rule as `memory.db` path, `memory_store.rs:18`), dim/model recorded per row so swapping EmbeddingGemma-2 (768d) ↔ nomic-embed ↔ hosted model coexists via `model` PK.
- Loopback servers reuse §3 client verbatim with `Loopback` config — no new code path.

## 6. ELF-safety argument

New code is pure Rust (`f32` dot/RRF/tokenizer) compiled into the existing `cdylib` (`aragent-android/Cargo.toml:11`): no new `.so`, no `dlopen`, no `sqlite3_auto_extension` registration at `Connection::open` (the sqlite-vec route — rejected: loadable extension would need its own 16 KiB-aligned `.so` and C ABI surface inside the bundled-SQLite connection). `rusqlite/bundled:36` and reqwest+rustls-no-provider+ring (`Cargo.toml:285`) are already linked; embeddings client reuses both. LiteRT `.so` (donor alignment uncontrolled) stays out-of-process behind the socket adapter. Engine stays portable: trait + types only, zero new deps (`aragent-engine/Cargo.toml` untouched).

## 7. Risks / boundaries

- **Exfiltration (top risk):** hosted `/v1/embeddings` sends memory body+context off-device. Bodies are already secret-redacted at write (`normalize_learned_text:1028`) but remain semantically sensitive → default `Disabled`, hosted endpoints require explicit `allow_remote` opt-in; loopback/on-device are the safe defaults.
- **Staleness:** model change orphans rows by design (`model` in PK); `update_visible:587` deletion already correct; backfill must be bounded so first recall after a model swap doesn't embed the whole bank synchronously.
- **Recall regression:** RRF fusion must never *drop* lexical hits below current behavior when vectors absent/degraded — vector branch is additive-only, FTS path byte-identical when `embedding_port=None`.
- **Passages:** selection-without-order would break citations — emit document order + line numbers; never apply ranking when user gave explicit `:N-M`/`:raw` selectors.
- **License:** all proposed code is first-party Rust; no donor code, no new crates (cosine/RRF/BM25-lite hand-rolled, ~150 lines), satisfying MIT/Apache/BSD/ISC/Unlicense-only constraint trivially.
