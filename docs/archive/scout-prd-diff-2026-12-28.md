---
title: "Scout 1/5: дифф-аудит PR-D пакетов 1-9 против мокапа (HEAD 542b14e6)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/archive/pr-d-mockup-audit-2026-12-28.md"
archived_reason: "дифф-аудит PR-D закрыт пакетами 1-9 и Cards+Cleanup"
domain: core
---

# PR-D packages 1–9 vs final mockup — diff-audit at HEAD `542b14e6`

Sources, in priority order: `docs/status/pr-d-hybrid-monochrome-mockup.html` (mockup) >
`docs/status/pr-d-interface-rules.md` (rules) > `docs/specs/chat-ui-design-system.md` >
addendum V > prior audit `docs/status/pr-d-mockup-audit-2026-12-28.md` (partially stale, D4).
Owner package decisions 1–9 are recorded in the audit doc under «Намеренные override владельца»
and treated as requirements. Rules §«Как пользоваться» (`pr-d-interface-rules.md:8-14`): the mockup
prescribes behaviour/hierarchy/patterns, **not values** — hex/dp/fonts are taken from the app theme
keeping compactness and ratios. Value-only divergences are therefore marked INTENTIONAL unless a
package-9 decision explicitly adopted the value.

File shorthand: `CTC` = `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatToolCards.kt`,
`TP` = same dir `ToolPresentation.kt`, `TD` = `TurnDigest.kt`, `CTF` = `ChatTurnFooter.kt`,
`CSB` = `ChatStatusBar.kt`, `CC` = `ChatComposerCore.kt`, `CTLC` = `ChatTimelineComponents.kt`,
`ATH` = `android/core/ui/src/main/kotlin/dev/aragent/core/ui/AragentTheme.kt`, `RC` = same dir
`RichContent.kt`, `BC` = `BlockContainers.kt`, `MD` = `MetaDivider.kt`, `AI` = `AragentIcons.kt`,
`AS` = `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentSheets.kt`.
Anchors were re-verified in a second pass (Pass 2); lines cited are from the current tree.

## Pass-2 stale-claim corrections (audit D4)

| Stale claim in prior audit / snapshot | Current tree |
|---|---|
| CI red: `AgentSheets.kt:684 mutableIntStateOf unresolved` | **Stale for this tree**: import present `AS:62` (`import androidx.compose.runtime.mutableIntStateOf`), use at `AS:684-685`. Whether the recorded CI run predates the import cannot be confirmed without a build (out of scope); in-tree the symbol resolves. |
| Audit blockquote «Реализовано пакетами 1–9…» implies all remaining bullets closed | **Overstated**: several bullets are only PARTIAL/NOT-DONE below (thinking part dividers, group-header icons, TopBar ctx-pill, status-bar diagnostics button, todo-float, todo counter icons, AST-grep warn in slot3, Graphite/Light `surfaceContainer` step, chat link colour). |
| `ChatTurnFooter.kt` comment «cost/premium stay in expanded details» (`CTF:299`) and «In/out use text arrows» (`CTF:264`) | **Stale comments**: cost/premium segments removed (`CTF:108-111,323`), arrows are vectors (`CTF:273,279`). Dead data fields remain (`CTF:69-71`). |
| `ToolPresentation.kt:21` comment «Eval duration facts show above this wall time» | **Stale comment**: threshold is now `0L` (`TP:23`), i.e. always show (package 3). |
| `BC:79-81` comment «corners round at 8dp» | **Stale comment**: `BlockOutputShape = RoundedCornerShape(6.dp)` (`BC:81`). |
| `ChatToolCards.kt:1130-1133` / `OutputBlockSlot` doc «slot paints `surfaceContainerHigh`» | **Stale comments**: actual fill is `surfaceContainerLowest` / `errSurface` (`CTC:1471-1476`). |

## Package 1 — External / FullTextDialog (owner: audit «Пакет 1 External»)

| Item | Mockup expectation (html/rules line) | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| One ↗ button in header of expanded block | rules «Одна кнопка полного просмотра на блок, в шапке, только у раскрытого блока. Она не лежит поверх содержимого» (`pr-d-interface-rules.md`, Блок инструмента); html `.tool-item.is-open > .u-row .ext-btn` (`pr-d-hybrid-monochrome-mockup.html:1538-1539`) | ↗ one in expanded header; body overlay badge explicitly **not touched** | `CTC:1150` `UnifiedBlockCard(headerExternalAction=…)`, rendered only when `expanded` in header row; caller passes it at `CTC:2542` (`headerExternalAction = if (expanded) { showOutputFull = true }`) | DONE (per owner) | Per-slot overlay viewer still exists (`onViewerClick` in `OutputBlockSlot` `CTC:1453`, `BlockViewerButton` in `BC`), but owner explicitly kept it — not a defect. |
| Pair dialog: stacked Input top, 1dp line, Output on `surfaceContainerLow`, no `1/3` counter | rules «Ввод и вывод тоже две вкладки» superseded by owner | Stacked pair for non-markdown; markdown pairs stay tabs | `CTC:699` `FullTextDialog`; pair stack branch with `HorizontalDivider` and Output `background = surfaceContainerLow` in `CTC:699-1030` range; `subtitle = null` when `pairLines != null` (no position counter); call site `stackedPair = !inputMarkdown` | DONE | — |
| Copy section: output copy-menu Input/Output **or** long-tap section with toast | rules «Копируется содержимое текущей вкладки» | Both affordances | `CTC:1013` `FullTextCopyMenu` (dropdown Input/Output); `FullTextSection` `combinedClickable(onLongClick = copy + hint)` in `CTC:1067-1125` range | DONE | — |
| File tabs: MT3 underline style, 48dp touch zone | rules «Несколько файлов открываются вкладками с позицией вида `1/3`» (`1/3` dropped by owner for pairs only) | MT3-style underline tabs, 48dp zone | `CTC:968` `FullTextTabStrip`: custom `Row`+`clickable`, 3dp underline `Box`, `heightIn(min = touchTarget)` — visually MT3-like but **not** Material3 `TabRow`; position subtitle still shown for file tabs (`CTC:689`) | PARTIAL | Custom strip instead of MT3 `TabRow`; behaviour matches, component does not. |
| Dialog title wraps fully (no one-line truncation) | rules «В заголовке полный путь или название» | Wrap fully | `FullScreenDialog(…, wrapTitle = true)` inside `CTC:699` dialog | DONE | — |
| Wrap toggle button remains | — (extra vs mockup) | Explicitly kept by owner | Wrap `IconButton` + `wrap` state in `CTC:699` dialog header actions | INTENTIONAL | — |

## Package 2 — Body rail & divider (owner: audit «Пакет 2»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| No nested vertical rail inside tool bodies; rail only for thinking & action group | rules «Внутри блока инструмента нет вертикальных линий. Боковая полоса только у размышления и группы действий» | Remove 2dp body rail from all tools | `ToolExecutionCard` passes `bodyRailColor = null` (`CTC:2542` call); rail code path remains in `UnifiedBlockCard` `CTC:1150` but unused by tools; thinking rail `CTLC:591` `pulsingVerticalStripeRail`; group rail `TD:372` `digestGroupStripe` | DONE | Dead `bodyRailColor` branch in `UnifiedBlockCard` (harmless). |
| 1dp horizontal divider between input and output, full body width | rules «Ввод и вывод разделяет одна тонкая горизонтальная линия на всю ширину» | `HorizontalDivider` full width | `HorizontalDivider(color = outlineVariant)` between `expandedInput`/`expandedOutput` inside `CTC:1150` `UnifiedBlockCard` body column | DONE | — |
| Output on L1, input without fill | html `.io-output` L1; rules «У вывода нет рамки» | Output `surfaceContainerLowest`, input transparent | `CTC:1476` `surfaceContainerLowest`; `BC:89-95` `blockRoleUsesContainerFill` (only Output paints) | DONE | — |

## Package 3 — Headers (owner: audit «Пакет 3»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| One brightness: name/argument/facts/icon all primary; dimming only pending | rules «В однострочнике инструмента имя, аргумент, связка, счётчики и значок одной яркости… `in` курсивом» | `one_primary` | `containerColor = onSurface` (pending → `onSurfaceVariant.copy(alpha=0.6)`) and `titleColor` in `CTC:1651` `ToolExecutionCard`; `syntax.title = onSurface` (`ToolSyntaxColors.kt:38`); caller `factsColor = onSurface`, `headerIconTint = titleColor` (`CTC:2542` call) | DONE | `UnifiedBlockCard` default facts colour is still `onSurfaceVariant`, overridden by the tool caller — thinking/tool defaults differ if a new caller forgets. |
| Error: red name + red icon, duration in slot3, no red pill | html Bash error (`:1999-2003`), Git push error `×1` (`:2084-2088`); rules «Ошибка отличается значком и поверхностью вывода» | As described; duration set, no red pill | `failed -> titleColor = error` in `CTC:1651`; `bashCardSlotText` `CTC:401-410` (`×1   <duration>` plain text in facts slot, not a pill) | DONE | Bash keeps `×1` text in slot3 (Git exempted by package 4 — see below); no err-pill anywhere. |
| Italic `in` token | rules (above); html `.kw-in` (`:332`, glob/grep args `:2354`) | Italic `in` | `OneLinePreviewText` builds `SpanStyle(fontStyle = Italic)` around `in` (`CTC:1355` area, `IN_JOINER_LEN` at `CTC:682`) | DONE | Only in collapsed preview; expanded header hides the argument by design (rules: «аргумент в шапке скрывается» when open) — consistent. |
| Tool icons per mockup, except AST grep & Eval keep current | html: folder glob, `</>` ast_grep, play eval, globe web, help-circle ask (`:1631,1805,1973,2148`) | Mockup icons except AST grep/Eval | `CTC:3769-3786` `toolIconFor`: Folder/Globe(Language)/HelpOutline/GitBranch; registry `ToolRendererRegistry.kt:163` glob=Folder, `ast_grep`→search-list (Search icon), `eval`→Code, `ask`→Help, `web_search`→Globe | DONE (per owner exception) | AST grep shows magnifier, Eval shows code brackets — explicitly accepted. |
| MD3 type scale kept | html px sizes (values not prescribed) | `md3_scale` | `ATH` Typography (MD3 scale) | INTENTIONAL | — |
| Eval duration always shown incl. 12ms | audit remaining: «Eval: длительность ≤200ms скрыта» | Always | `TP:23` `EVAL_DURATION_FACT_MIN_MS = 0L`; gates `TP:3304`, `TP:3373` (`duration > 0`) | DONE | Stale comment at `TP:21` only. |

## Package 4 — Tool bodies (owner: audit «Пакет 4»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| Read: no `NL` fact in single header; ranges always & everywhere; multi rows left as-is | rules «Read: всегда показывает число файлов… строка открывает свой файл»; html Read `:1599-1630` area, list-row `:2340` with `.path-range` | Per mockup, but multi rows keep current rendering; ranges always | Single: `factsText = null` for read (`CTC:1651` card logic); `formatReadTarget` with `:start-end,…` ranges `TP:271-289`; multi header `[doc] N` (`CTC:2615` area); multi body rows show `"$line ${lineCountLabel(length)}"` (`CTC:2335` area) | PARTIAL | Multi-read rows are static `Text` with file icon — **not clickable**, no per-row open (owner accepted current multi rendering; mockup/rules clickability remains unimplemented). Ranges themselves are present in target strings. |
| Glob: continuous path flow, warn-stat in slot3, `.out-warn` line | rules «Glob: пути сплошным компактным потоком»; html `.glob-list` flow spans (`:2353`) | Per mockup | Header count token (`TP:1353` glob branch); warn line helper `CTC:369-375` `globWarnLine` rendered under body with divider + italic warning text (`CTC:2490` area, generic-text branch) | PARTIAL | Body is still plain `primaryText` (one path per line as the engine emits it) — **not** a flowing span stream; warn appears only when `detailsFailed`/text contains «truncated», and shows lines-shown count, not engine warn-stat. |
| Grep: per-file L2 accordions with ring icon | html Grep expanded (`:1727-1731`); rules «блоки по файлам с подсветкой» | Accordions per file; better occurrence icon | `CTC:3102` `GrepGroupsView`: header row `background(surfaceContainerLow)`, `RoundedCornerShape(6.dp)`, `MatchRing` icon+count, `ChevronGlyph`, clickable toggle; first group open by default (`groupIndex == 0`); highlight amber 0.22 + SemiBold (`CTC:3115`) | DONE | Single-group header hidden when file == search path (deliberate dedupe). |
| AST grep: warn/ring in slot3, `.out-warn` with meta (QA freeze lifted) | html AST grep (`:1805-1809`) | Per mockup, freeze lifted | `TP:1416-1435` ast_grep header branch adds skipped/limit Meta tokens; `GrepGroupsView` trailer meta rendering exists but caller passes `previewGrepTrailer` which **filters out** `meta:` lines (`CTC:382-384`) | PARTIAL | (1) Skip/limit tokens are plain slot3 text — no MatchRing facts icon (facts icon set only for canonical `grep`, `CTC:2542` call); limit token is `grepSkippedLabel(0).substringBefore(" ")` i.e. effectively empty/garbled. (2) `meta:` warn lines are dropped from inline preview, visible only in full-text dialog — mockup shows `.out-warn` inline. |
| Write: line-count icon+counter (no diff sign), numbered body lines, multi accordions | rules «Write: число записанных строк без знака диффа»; html Write template (`:2344`) | Per mockup | Single: facts = `lineCountLabel(writeLineCount)` (`CTC:1651` card logic); body numbered rows (`CTC:2425` area, gutter `iconLg*2`); header extra `[doc] N` + count for multi (`CTC:2630` area) | PARTIAL | Multi-write body (`CTC:2020` area) renders all files expanded flat with dividers — **no per-file accordions/chevrons**; per-file content has no line numbers (single-write only). |
| AST edit: static `···`, gap also in simple & multi edit; signs kept in rows | html AST edit (`:1868-1872`) «··· ONLY for gap > 2 lines»; rules «Многоточие только при разрыве… больше двух строк» | Static `···`; signs stay; gaps in simple+multi too | `CTC:3482-3492` static `···` text, comment «no expand handler wired»; `foldContext = !tool.running` in both single (`CTC:2275`) and multi (`CTC:2246`) branches; sign column `+/-/space` in `DiffLinesView` (`CTC:3545+`) | DONE | Standalone engine `…` rows still render as hairline (`isDiffEllipsisRow`, `CTC:426`/render at `CTC:3545` area) — a second, different gap glyph survives for embedded-diff folds. |
| Git: slot3 empty, no `×1`; error styled like others | html Git (`:2067-2071`) slot3 empty; Git push error `×1` (`:2084`) via red name | Per mockup **without** `×1` | `TP:1439-1445` git branch: only `op` token, comment states slot3 empty | DONE | Generic facts path may still append settled duration (package-3 behaviour) for git — accepted by owner («ошибка оформляется как везде»). |
| Todo: compact `✓`/`○`, done dimmed+struck, active bold | html Todo (`:2104-2108`); rules «выполненные пункты отмечены и приглушены» | Per mockup | `TodoStatusIcon` `CTC:3225+`: `✓` green / `○` / `!` / `—` text marks; row rendering `CTC:3045-3085` area: done = success colour + `LineThrough`, in-progress `SemiBold` | PARTIAL | Top counter line still uses vector icons + numbers (Bolt/Clock/Check, `CTC:2950-3020` area) instead of compact `✓/○` marks; audit bullet «счётчики/фазы/квадратные иконки вместо компактных» only half-closed. |
| Ask in feed: question/options, selected by tone, slot3 empty | html Ask resolved (`:2127-2131`); rules «выбранный выделен тоном» | Per mockup | Selected row: `surfaceContainerLow` bg + `SemiBold` (`CTC:2130-2170` area); hints muted via `askHintSet` | PARTIAL | Slot3 still shows status glyph `✓/×/…` (`askSlotStatus` `CTC:392-395`, wired as `factsText` for ask) — mockup Ask slot3 is empty. Single mono block otherwise matches. |
| Web search: title + full URL (no snippet) | html Web (`:2148`); rules «заголовок и адрес» | Per mockup | `CTC:2455-2485` area: title `labelMedium`, URL mono below; `WebSource` carries snippet (`TP:508,2890`) but it is not rendered | DONE | — |

## Package 5 — Live states (owner: audit «Пакет 5»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| Running tool: spinner instead of icon | html live group spinner (`:2245-2252`), running Bash (`:2301-2305`) | Spinner replaces icon | `headerSpinner` in `UnifiedBlockCard` (`CTC:1150`, `CircularProgressIndicator` when set); caller `headerSpinner = tool.running` (`CTC:2542` call) | DONE | — |
| No ticking live elapsed (duration only after finish) | html live footer shows growing time (`:2337`) — superseded | Ticking elapsed **not** needed | Settled-only duration facts (`TP:3296-3304`); no ticker wired in card header | DONE (UI) | Dead code tail: `runningElapsedLabel`/`runningElapsedTickEnabled`/`toolPillLabel`/`TimePill`/`LocalTickerMs` remain (`CTC:202-330`) with no header call sites found. |
| Thinking live: spinner in header + rail pulse | html `.thinking-block.is-live` (`:2231`, CSS `:510`) | Spinner + pulse | `CTLC:605` `headerSpinner = active`; `CTLC:591` `pulsingVerticalStripeRail(active = active)` | DONE | — |
| Thinking text muted italic in both states | html `.thinking` (`:496-543`) | Muted italic both states | `CTLC:652` area `ThinkingText`: italic + `onSurfaceVariant.copy(alpha=0.75)` | DONE | — |
| Thinking: no separate icon; parts without divider lines | audit remaining: «иконка Psychology, яркий активный текст, разделители частей» | No icon, no part dividers | No `headerIcon` passed (`CTLC:560-640` `ThinkingBlock`) — icon gone. **But** `partsBody` still inserts `HorizontalDivider` between parts (`CTLC:578-585` area) | PARTIAL | **Part divider lines remain** — direct leftover vs package-5 decision and mockup. |
| Staged: keep current amber chip with stripe | html live staged monochrome pill, no yellow bar (`:2262-2266`) | Keep amber chip (deviation accepted) | `DiffStatsText` staged branch (`CTC:1520-1550` area): `surfaceContainerLow` fill + 3dp warning `verticalStripeRail` | INTENTIONAL | — |

## Package 6 — Turn footer & group header (owner: audit «Пакет 6»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| Token arrows as vectors (SVG style) | html footer stats with SVG arrows (`:2328,2334` area) | Vectors | `CTF:273` `ArrowUpward`, `CTF:279` `ArrowDownward` in `TurnMetricsRow` | DONE | Stale comment «In/out use text arrows» at `CTF:264`. |
| Rate stays; generation speed only, no fabrication without request duration | rules footer metrics | Keep rate, guard it | `CTF:301-315`: rate only if `requestDurationMs > 100` and `tokensOut > 0`, over summed request durations | DONE | — |
| Cost/premium removed from UI entirely | html footer has no cost | Remove fully | `CTF:108-111` `turnFooterDetailSegmentKeys = emptyList()`; no cost segments built | DONE (UI) | Dead fields `cost`/`premiumRequests` in `ChatTurnSummary` (`CTF:69-71`) and stale comment `CTF:299`. |
| Time & duration stay left | rules «Футер… время до секунд, длительность хода» | Left, as now | `CTF:127-145`: finish time if completed else start time; duration next to time via `MetaDivider` | DONE | — |
| Footer on any turn completion (text/tool/thinking), not only `hasAssistant` | rules «Прерванный ход и ход, кончившийся действием, тоже получают футер» | Show always | `CTF:91` comment + `CTF:148-150` `showMetrics = true`; collapsed keys have no `hasAssistant` gate (`CTF:88-106`) | DONE | — |
| Unknown tokens as `…` | rules «Неизвестные токены помечаются `…`» | (follow-up already claimed) | Placeholder string in `TurnMetricsRow` (`CTF:257` area, `chat_metrics_placeholder`) | DONE | — |
| Live duration ticking for running turn | html live footer `12s` growing (`:2337`); audit remaining bullet | Not explicitly waived in package 6 | Duration requires `finishedAt` (`CTF:140-145`); running turn shows start time only | NOT-DONE | Running footer has no live elapsed (distinct from tool-level ticking waived in package 5). |
| Cache-read segment with icon | — (extra vs mockup) | Q-CACHE override kept | `CTF:288-297` `FloppyDisk` + value segment | INTENTIONAL | — |
| Group header: file/clock vector icons | html `.group-hdr-left` with SVG clock/file stats (`:1612-1621,2252`) | Vector icons for files/clock | `TD:428-510` `TurnDigestHeaderRow`: text segments only (`turnDigestHeaderSegments` `TD:86-105`), chevron glyph; **no file/clock icons anywhere in header row** | NOT-DONE | Icon segments absent; processed-files/duration are plain text facts. |
| Warn (failed count) only when group collapsed | rules «Свёрнутая показывает ещё ошибки и предупреждения» | Collapsed only | `TD:490` area: `failedLabel = if (expanded) null else digestFailedCountLabel(tools)` (`×N`, `TD:329-332`) | DONE | — |
| Failed group paints whole header red | html group error state | As now (red header) | `TD:498-505` area: `digestNameColor = error` for all segments when `Failed`; stripe stays list colour | DONE | Only text is red; group stripe is not error-coloured (matches «как сейчас» note in code `TD:455-460`). |

## Package 7 — Shell (owner: audit «Пакет 7», fully per mockup)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| TopBar: L0 background + bottom divider, menu icon, title/subtitle, ctx-pill right; «ctx in status bar» cancelled | html topbar area (`:1554-1565` controls; rules «процент контекста с уровнями предупреждения») | Fully per mockup; ctx moves to TopBar | `AppNavHost.kt:793-880` `AragentTopBar`: `containerColor = surfaceContainer` (not L0), title = route + workspace/model subtitle, settings `Tune` action; **no menu icon, no ctx-pill** | NOT-DONE | TopBar not rebuilt: wrong surface token, no ctx pill/warning levels, no bottom divider treatment, no chats-menu icon (drawer opened from elsewhere). |
| Composer: filled L2, radius 24, no border | html `.composer { border-radius: 24px }` (`:1511`); rules bottom composer | Per mockup | `CC:181` `RoundedCornerShape(24.dp)`; container/border colours `surfaceContainerLow` + transparent borders (`CC:185-192`) | DONE | — |
| Send: 30px circle, text colour, up arrow; stop neutral L3 | html `.send-btn` (`:1524-1533` area, send icon `:2385-2390`) | Per mockup | `CC` send button: `containerColor = onSurface`, `ArrowUpward` icon (size = `touchTarget` token, i.e. 48dp class, not 30dp); stop = `surfaceContainerHigh` fill but **error-red content colour** | PARTIAL | Button is 48dp touch target (acceptable per rules «зону касания расширять невидимо», visual circle token-sized); stop glyph tinted red instead of neutral. |
| Status bar: 24px, left model + Auto, right diagnostics button | html `.status-bar` (`:2393-2400`): model trigger, `Auto`, diagnostics icon button right | Per mockup | `CSB:63` `ChatStatusBarMinHeight = 24.dp`; model + `Auto` left (`CSB:218-228`); `trailing` slot exists but caller passes none (`AgentChatScreen.kt:455-475`) | PARTIAL | **Diagnostics button absent**; status indicator (dot/check/spinner slot `CSB:72,155-185`) is extra vs mockup. |
| ctx percent leaves status bar (moves to TopBar pill) | package-7 decision above | Cancelled old agreement | ctx text still rendered in status bar (`CSB:228-248`, warning/error thresholds `CSB:76-79`) | NOT-DONE | Direct leftover of the cancelled agreement; also see TopBar row. |
| Todo-float: flat 30px L1 strip, no chevron | html `.todo-floating` (`:2376-2380`): text + `3/4`, no chevron | Per mockup | `AgentChatScreen.kt:1813+` `TodoFloatingBar`: `surfaceContainerLow` (L2), row `heightIn(min = 40.dp)`, expandable with `ChevronGlyph` IconButton when `items.size > 1` | NOT-DONE | Height, surface step and chevron all retained; expandable list is extra behaviour not in mockup/decision. |

## Package 8 — Sheets, menus, code/table (owner: audit «Пакет 8»)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| Ask sheet: keep MD3, remove waiting time, add question count | html Ask sheet (`:2405` area) has round + waiting stats — superseded | Remove wait time from Ask list; add count | Count: `AS` AskCard header `ask_questions_count` (`AS:762` area). Wait: `WaitingAgeTag` **not** called inside `AskCard` header; still used in approval rows and folded ask strip (`AS:329`, `AS:385`, `AS:464`) | PARTIAL | Waiting-age tag still shown on folded Ask row in timeline (`AS:385`); only the sheet card itself is clean. |
| Ask sheet: horizontally scrollable numbered question tabs, tap jumps | — (owner addition) | Add tabs | `AS:683-686` state (`activeQuestionIndex`, `questionTabState`); tab row with `horizontalScroll`, numbered chips `1 ✓`, tap → `jumpToQuestion` (`AS:712`, `AS:800-840` area); import `AS:62` present (see Pass-2 correction) | PARTIAL | Active tab syncs only on tap — manual scrolling of the question list does not update `activeQuestionIndex`; jump uses fixed `ASK_QUESTION_SCROLL_STEP_PX` estimate rather than item offsets, so landing position is approximate for variable-height questions. Tabs render only when `questions.size > 1`. |
| Models sheet: modality vectors, ctx, monochrome star/check | html Models sheet (`:2410` area): reasoning/vision SVG stats, `1.0M`, star/check | Vectors + monochrome | `ModelPickerSheet.kt:449-510`: badges are text (`◆` reasoning, vision label, ctx text `ModelPickerSheet.kt:456-463`); star `Icons.Filled/Outlined.Star` tinted `onSurfaceVariant` (`:492-497`); selected check `CheckCircle` tinted `onSurface` (`:480-485`) | PARTIAL | Modality still **text glyphs**, not vector icons; star/check monochrome part is DONE. Uses Material icons, not `AragentIcons`. |
| Diagnostics: keep current panel, mockup 4 elements as reference | html «DIAGNOSTICS (EXACTLY 4 ELEMENTS)» (`:2418`) | Keep current | `AgentDiagnosticsScreen.kt:59-94` exists as bespoke screen (outside focus-file list; not line-audited here) | INTENTIONAL | Not verified element-by-element (out of assigned focus files). |
| Context menu: keep current (Copy input/output + Open full) | html mockup two-item menu (audit remaining bullet) | Keep current | `CTC:2680` area dropdown: Copy input / Copy output / Open full (3 items) | INTENTIONAL | — |
| Code-card & table: L1 radius 6, headers L2 | audit remaining: «поверхности L4/L2 и радиусы 14dp вместо L1/L2 и 6px» | Per mockup | `RC:582-620` `CodeBlockCard`: body `surfaceContainerLowest`, `RoundedCornerShape(6.dp)`, header strip `height(28.dp)` on `surfaceContainerLow`; `RC:248-249` table `surfaceContainerLowest` + 6dp, header `surfaceContainerLow` (`RC:233`) | DONE | Blockquote surface still `surfaceContainer` (`RC:177`) — see package 9. |

## Package 9 — Token values (owner: audit «Пакет 9» + уточнения)

| Item | Mockup expectation | Owner decision | Code anchor | Verdict | Remaining tail |
|---|---|---|---|---|---|
| Remove extra `surfaceContainer` step; remap usages to L2/L3 | html ladder L0–L4 (`:431-435` comment mirrors it) | Remove step | `ATH:460-465` AMOLED: `surfaceContainerLowest=#0E0E11` (L1), `Low=#17171C`, `surfaceContainer=#17171C` (same as Low — step collapsed), `High=#212128`, `Highest=#2C2C36`. Graphite `ATH:483-487`: `surfaceContainer=#1E222B` still distinct between Low `#1E2128` and High `#282C35`. Light `ATH:519-523`: `surfaceContainer=#F5F5F5` still distinct above Lowest `#F2F2F2`, below Low `#E8E8E8` | PARTIAL | Extra step eliminated only in AMOLED; Graphite and Light keep a fifth surface step. |
| (usages of the removed step) | — | Remap to L2/L3 | Remaining `surfaceContainer` usages: `RC:177` blockquote, `Components.kt:568`, `StatusComponents.kt:181,290`, `CC:332` queued chip, `AgentSheets.kt:1924`, `AgentChatScreen.kt:1052` | PARTIAL | In Graphite/Light these paint the leftover intermediate step; in AMOLED they silently paint L2. |
| `--err-surface` added per theme, wired to failed output | html Bash error semantic red surface (`:1999`) | Add per theme | `ATH:79` token; values `ATH:180` `#1A0E10`, `ATH:210` `#FDF0F1`, `ATH:238` `#211316`; wired `CTC:1471-1474` | DONE | Failed branch additionally draws a 1dp error border overlay around the slot (`CTC:2198`) — mockup/rules differentiate by surface+icon only («У вывода нет рамки»). |
| `muted`/`disabled` tokens added; ad-hoc alpha folded into them | html `--text-muted/--text-disabled` | Add tokens, fold alpha | Tokens exist: `ATH:77-78`, values `ATH:178-179`, `ATH:208-209`, `ATH:234-236` area (Graphite). Chat surfaces still use `onSurfaceVariant.copy(alpha=…)` (e.g. thinking `CTLC:652`, pending alpha60) | PARTIAL | Tokens defined but essentially unwired in chat-ui; ad-hoc alpha remains the live mechanism. |
| Outline derived from mockup alpha tokens; MetaDivider padding 7dp | html divider alpha `.12`/`.26` | Derive outline from alpha tokens; padding 7dp (уточнение) | `MD:22` padding `7.dp` DONE; line alpha `0.28f` (`MD:25`). Theme outlines remain opaque hex (`ATH:464-465` `#343442/#24242E`) with comment «opaque equivalents» | PARTIAL | Outline still opaque (Q-PAL override in audit: hairline-alpha replaced by opaque `outline/outlineVariant` — INTENTIONAL per Q-PAL, contradicts the package-9 уточнение; two owner decisions conflict, Q-PAL behaviour is what shipped). |
| Chat monochrome: heading/link/inlineCode/statusLine/code without coloured tokens; theme primary stays for MD3 controls | rules «Монохром… Цвет только по смыслу»; audit values bullet «Синий primary против монохрома» | Monochrome in chat | Extended tokens monochrome: `ATH:183-186` (heading/link/inlineCode/codeBlock = primary text ramp), status line ramp in `ATH:193-200` area; code highlight monochrome `RC:595-600` | PARTIAL | Links in chat still use `colorScheme.primary` (blue `#8AB4F8` in AMOLED): `RC:90` and table rows `RC:355`; code Wrap-active tint also primary (`RC:645`). Inline-code bg is `surfaceContainerHigh` (L3) not L1/L2 (`RC:88`). |
| Body caps kept; duration format OMP `4m12s`; output radius 6dp | html `4m 12s`/`120s` (values not prescribed) | Keep caps; OMP duration; radius 6dp | `Formatters.kt:44-68` `formatDuration` → `30m15s` shape; `BC:81` `BlockOutputShape = 6.dp`; caps unchanged (`LocalBlockMaxHeight` usage) | DONE / INTENTIONAL | — |

## Audit «remaining» bullets not covered by packages 1–9 decisions (stale-check)

| Bullet (audit «Остающиеся расхождения (поведение/структура)») | Code anchor now | Verdict | Tail |
|---|---|---|---|
| Empty-state texts («Совпадений не найдено» etc. vs generic `No output`) | `strings.xml:107-111` (EN) / `values-ru:107-111`: `No output`, `Working…`, `No matches found`, `Reading file…`, `Stopped by user`; wired in no-output branch `CTC:2095-2115` area | PARTIAL | Specific texts exist only for grep-empty, read-running and ask-cancelled; glob-empty/other tools fall back to generic `tool_no_output`. |
| Bash error without err-pill | `CTC:401-410` plain `×1   <duration>` facts text | INTENTIONAL | Package 3 explicitly: duration in slot3, no red pill. |
| FullTextDialog: one-line truncated title; custom tabs vs MT3 underline; extra wrap button | Title wrap `CTC:699`; tabs `CTC:968`; wrap kept | DONE / PARTIAL / INTENTIONAL | See package 1 rows. |
| Context menu wider than mockup two items | `CTC:2680` area (3 items) | INTENTIONAL | Package 8 keeps current menu. |
| Group header without file/clock icons and warn badge | `TD:428-510` | NOT-DONE (icons) / DONE (warn collapsed-only) | See package 6. |
| TopBar/status-bar/composer/todo-float geometry | `AppNavHost.kt:793`, `CSB:63`, `CC:181`, `AgentChatScreen.kt:1813` | Mixed | See package 7 rows. |
| Ask/Models/Diagnostics sheets: text buttons & coloured badges vs icon monochrome | `AS:616` AskSheet (MD3 kept), `ModelPickerSheet.kt:449-510` | PARTIAL / INTENTIONAL | See package 8. |
| Code-card/table L4/L2 + 14dp radii vs L1/L2 + 6px | `RC:609-620`, `RC:248-249` | DONE | See package 8. |
| Q-GREP-ICON follow-up (ring-with-dot before grep count in facts slot) | `AI:715` `MatchRing`; `CTC:2542` call `factsIcon = MatchRing` for grep; detekt suppressed per audit | DONE | AST grep does not get the ring (package 4 partial above). |
| Follow-up: `$ ` pseudo-prompt stripped from Bash/shell headers | `CTC:431-436` `stripCommandPseudoPrompt`, applied to collapsed/expanded text in `CTC:1651` card; kept for incoming outputs | DONE | — |
| Follow-up: footer shows finish time (completed) / start time (running); unknown tokens `…` | `CTF:127-145`, `CTF:257` area | DONE | Live ticking duration still absent (package 6 row). |
| Values section: no `--text-muted/disabled` tokens; divider/meta opaque vs alpha; blue primary & coloured markdown tokens; no Inter Bold/Medium & JetBrains Mono 600; radii 8/14dp; header 48dp vs 30px; icons 14dp/canvas chevron vs 13px/11px SVG; durations `4m12s` vs `4m 12s` | Tokens `ATH:77-79`; `MD:25`; `ATH:183-200`; fonts `ATH:279-288` (Inter regular/italic/semibold, JetBrains regular/medium — **no Bold/Medium Inter, no Mono 600**); radii `BC:81` 6dp fixed; header `touchTarget` min-height in `CTC:1150` | Mostly INTENTIONAL (values not prescribed by rules; package 9 kept caps/duration/MD3 scale) | Residual value tails that package 9 *did* adopt: Graphite/Light fifth step, unwired muted/disabled, primary-blue chat links — listed under package 9. Font-weight faces (Inter Bold/Medium, JetBrains Mono 600) remain absent but were never adopted by any package decision. |

## Q-overrides re-verified (audit «Намеренные override владельца»)

| Override | Code anchor | Verdict |
|---|---|---|
| Q-DYN dynamic theme + switcher next to 3 static themes | `ATH` dynamic schemes (`dynamicDark/LightColorScheme` imports `ATH:9-10`) | INTENTIONAL (unchanged) |
| Q-CACHE cacheRead footer segment | `CTF:288-297` | INTENTIONAL |
| Q-PAL opaque outline instead of hairline alpha | `ATH:464-465` | INTENTIONAL — conflicts with package-9 уточнение; shipped behaviour follows Q-PAL |
| Q-USER user bubble variant A | `CTLC:156-180` `UserMessageBubble` | INTENTIONAL (unchanged) |
| Q-FULL FullText tabs | Package 1 rows | PARTIAL (custom strip, not MT3 TabRow) |

---

## Really remaining tails (only)

1. **Thinking parts still separated by divider lines** — `CTLC:578-585` (`partsBody` inserts `HorizontalDivider` between parts), contrary to package 5 and the mockup.
2. **Group (digest) header has no file/clock vector icons** — `TD:428-510` renders text segments only; package 6 required vectors.
3. **Running-turn footer shows no live duration** — `CTF:140-145` duration only from `finishedAt`; mockup live footer ticks (`html:2337`).
4. **TopBar not rebuilt to package 7** — `AppNavHost.kt:793-880`: `surfaceContainer` instead of L0, no menu icon, no ctx-pill with warning/critical levels on the right.
5. **ctx percent still in the status bar** — `CSB:228-248`; the cancelled «ctx in status bar» agreement was not undone.
6. **Status bar diagnostics button missing** — `CSB` `trailing` slot never filled by caller `AgentChatScreen.kt:455-475`.
7. **Todo-float unchanged** — `AgentChatScreen.kt:1813+`: L2 surface, 40dp min row, chevron expand button; package 7 wanted flat 30px L1 strip without chevron.
8. **AST-grep warn not mockup-faithful** — `TP:1416-1435` + `CTC:382-384`: no MatchRing in slot3, garbled limit token (`grepSkippedLabel(0).substringBefore(" ")`), `meta:` lines filtered out of inline preview instead of inline `.out-warn`.
9. **Glob body is not a flowing path stream** — generic `primaryText` rendering (`CTC:2490` area); warn line exists (`CTC:369-375`) but derives from text matching, not a warn-stat.
10. **Multi-write has no per-file accordions and no line numbers** — `CTC:2020` area flat expanded files; package 4 wanted mockup accordions/numbers (single-write is DONE).
11. **Todo counter line still icon-badge style** — `CTC:2950-3020` area (Bolt/Clock/Check + numbers) instead of compact `✓/○` marks; rows themselves are DONE.
12. **Feed Ask slot3 still shows `✓/×/…`** — `CTC:392-395`; mockup Ask slot3 is empty. Folded Ask row still shows waiting-age tag (`AS:385`).
13. **Ask sheet tab sync/jump approximate** — `AS:683-712`: active tab updates only on tap; jump uses fixed step estimate, not measured offsets.
14. **Read multi rows not clickable** — `CTC:2335` area static rows; mockup/rules want row → opens its file (owner kept current multi rendering, but the mockup behaviour remains unimplemented).
15. **Models modality badges are text glyphs** — `ModelPickerSheet.kt:456-463` (`◆`, vision/ctx text), not vectors; star/check monochrome is DONE.
16. **Composer send/stop deviations** — send button sized by `touchTarget` token not 30px visual (`CC` button block), stop glyph tinted error-red instead of neutral (`CC` stop colours).
17. **Fifth surface step survives in Graphite & Light** — `ATH:485` (`#1E222B`), `ATH:521` (`#F5F5F5`); remaining `surfaceContainer` usages (`RC:177` blockquote etc.) paint it.
18. **`muted`/`disabled` tokens defined but unwired** — `ATH:77-79` vs live `onSurfaceVariant.copy(alpha=…)` throughout chat-ui.
19. **Chat links still primary-blue** — `RC:90`, `RC:355` (`linkColor = colorScheme.primary`), plus primary-tinted code Wrap state `RC:645`; package 9 demanded chat monochrome.
20. **Failed output slot gets an extra 1dp red border** — `CTC:2198`, on top of the `errSurface` fill (`CTC:1471-1474`); rules say error is differentiated by icon + surface, output has no frame.
21. **FullText file tabs are a custom strip, not MT3 `TabRow`** — `CTC:968`.
22. **Dead leftovers:** ticking-elapsed machinery with no call sites (`CTC:202-330` `runningElapsedLabel`/`TimePill`/`LocalTickerMs`), `cost`/`premiumRequests` summary fields (`CTF:69-71`), unused `bodyRailColor` branch in `UnifiedBlockCard` (`CTC:1150`), stale comments noted in the Pass-2 table.
23. **Empty-state specificity incomplete** — specific strings only for grep/read-running/ask-cancelled (`strings.xml:107-111`); other tools (e.g. glob-empty) still show generic «No output».
