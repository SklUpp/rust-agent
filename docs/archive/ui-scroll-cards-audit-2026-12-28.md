---
title: "Chat UI / scroll / tool-card audit dossier (2026-12-28)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/specs/chat-ui-design-system.md"
archived_reason: "аудит скролла/карточек закрыт UI-батчами и Cards+Cleanup"
domain: android
---

# Аудит чата: скролл, лента, карточки инструментов (HEAD `c2497468`)

> Read-only досье скаута `UiAuditScout`, два прохода (Pass 2 перепроверил якоря).
> Легенда: `ACS`=agent-app/AgentChatScreen.kt, `TP`=agent-app/TimelineProjector.kt,
> `CSP`=agent-app/ChatScrollPolicy.kt, `CTC`=core/chat-ui/ChatToolCards.kt,
> `TD`=core/chat-ui/TurnDigest.kt, `TPr`=core/chat-ui/ToolPresentation.kt,
> `BC`=core/ui/BlockContainers.kt, `RC`=core/ui/RichContent.kt,
> `AT`=core/ui/AragentTheme.kt, `CTF`=core/chat-ui/ChatTurnFooter.kt,
> `CTM`=core/chat-ui/ChatTimelineComponents.kt.

## A. Scroll / structure

**1. Row structure — ALREADY-FIXED (premise refuted). Conf: H.**
Expanded actions group is **not** monolithic: flat rows, TP:421-442 comment + `TurnDigestHeader`/`DigestTool` data classes; projector emits header then one `DigestTool` per tool TP:826-838; feed `itemsIndexed(visibleRows.asReversed(), key={row.key})` ACS:935-937. Keys: Entry=`entry.key` TP:407 (=`message.id` ChatModels:165 / `tool-${tool.id}` ChatModels:170), TurnFooter=`turn-meta-$lastEntryKey` TP:416, Header=`digest-header-$turnKey` (turnKey=first tool id) TP:429-430/826-830, DigestTool=`tool-${tool.id}` TP:442. No `animateContentSize`/`AnimatedVisibility` in ACS or cards (only StatusComponents:225, unrelated); card folds use custom `FoldVisibility` CTC:1807+ (replaces AV, comment CTC:1798-1805). Change point: none for structure.

**2. Follow machine + caterpillar — PRESENT. Conf: H (code), M (exact frame dominance).**
`nextFollow` CSP:126-148: viewport-grow preserves prev → drag clears → atContentEnd/≤160dp stickEnter re-pins → non-programmatic scroll-in-progress clears. Collector ACS:641-738 feeds it; data-revision snap `LaunchedEffect(dataRevision){scrollToItem(0)}` ACS:621-637 gated by `shouldSnapFollowOnRevision` (follow+running+!programmatic) CSP:156-167. Other scroll sites: session pin ACS:748 `scrollToItem(0)`, FAB `animateScrollBy`+`scrollBy(-1_000_000)` ACS:1112-1125, send `animateScrollToItem(0)` ACS:1423 (keyed by `snapshotFlow{totalItemsCount}` growth, ACS:1408-1423). Toggle sites all call `requestScrollToItem(idx, anchorScrollOffsetPx(...))` (TP:597-610): standalone ACS:973-981, digest header ACS:1009-1031, digest tool ACS:1050-1058. **Root cause:** reverseLayout (ACS:840) + 220ms `FoldVisibility` height animation (CTC:1733,1909-1960) while **no `FoldScrollCompensation` host is ever provided** (interface CTC:1745-1753, zero providers in android/; ACS:826-829 comment: "No fold scroll-compensation host… local stays unset") — so compensation branch (CTC:1921-1938) is dead, height delta fights key-anchoring + the manual `requestScrollToItem` re-anchor every commit = caterpillar shift. Yank-to-turn-end: if `follow==true` and a data revision lands mid-toggle, ACS:633 snaps to index 0. Change point: ACS toggle callbacks (drop/defer manual re-anchor) **or** provide a real compensation host and remove manual re-anchors; gate CSP:156 snap during fold animation.

**3. Streaming→finalized keys — MOSTLY ALREADY-FIXED; reinsertion residual. Conf: H.**
Keys stable: merged thinking always first-id (TP:910-940 `mergeThinkingMessages` copy of first), Entry key=`message.id` never flips at finish. But `streamingMessage` nulls at `running=false` (ACS:521-533) → `withoutStreamingTextRow` returns full list TP:511-514 → previously hidden aux rows (TP:489-502: settled thinking, finished tools, digest header/tools of active turn) **reinsert** in same frame dock text hands back. No key changes; row-count/structure does. No auto-collapse: `expandedDigestKeys` is session-saveable only, never reset at finish (ACS:549-555). Jerk mitigations already present: `timelineDataRevision` excludes running/summary flips TP:547-585 + snap gate requires `running` CSP:156-167. Change point if jerk persists: TP:511-530 reinsertion (stagger/keep-hidden-until-settled), not keys.

**4. Pinned Todo band — PRESENT. Conf: H.**
Not an overlay: `TodoFloatingBar` sits in the outer `Column` above `Box(weight=1f)` feed ACS:815-826, shrinking viewport and crowding the top row. Stale counts: `latestTodoItems` TP:967-977 picks newest `todo` tool **with output/details**, falling back to previous finished snapshot when newest is blank/running; gate ACS:816 shows bar while snapshot has any in_progress/pending/blocked; counts are snapshot-derived (`done/total` ACS:1862,1885-1889). After the turn moves on with no newer todo call, bar+counts freeze indefinitely (never cleared on turn end). Change point: TP:967 fallback / ACS:816 gate (clear when turn finished or snapshot superseded).

**5. FAB + content padding — PARTIALLY PRESENT (horizontal yes, vertical largely fixed). Conf: H.**
FAB: `SmallFloatingActionButton` align BottomEnd, padding end=sm(8dp) bottom=xl(24dp) ACS:1129-1132, overlay inside feed Box → covers card right edge whenever shown (LazyColumn end inset is only sm=8dp, ACS:849-850). Vertical: fixed bottom inset xl+touchTarget=72dp ACS:848-861 deliberately accounts for FAB+composer ("never tied to pill state", ACS:843-847 oscillation warning) — so "last line cut by composer" premise is mostly stale for the feed itself; remaining suspect is StreamingDock growth shrinking the weight-1f feed viewport (ACS:1386-1391). Change point: FAB horizontal footprint (always-on end padding or offset FAB), **not** toggling padding on pill visibility.

**6. Gaps between collapsed digest rows — PRESENT. Conf: H.**
Uniform `verticalArrangement=spacedBy(md=12dp)` ACS:864 between **every** row incl. digest siblings (Tokens.kt:20 md=12dp). Digest stripe is drawn extended across the gap (TD:370-403) so the 12dp reads as empty space inside the group. Plus DigestToolRow own padding start=md/end=sm (TD:~585-595) and header similar. Change point: LazyColumn can't vary gap per pair — move spacing into item padding (0 top-padding between collapsed digest siblings) at ACS:864/TD rows.

**7. Consecutive Todo rows — PRESENT (no coalescing). Conf: H.**
`toolRunIndices` TP:632-650 groups every consecutive tool (thinking non-breaking, only non-tool flushes); `buildTimelineRows` TP:820-838 turns any 2+ run into header+one row per tool. Consecutive `todo` calls therefore render as N separate cards under a digest header; no same-name dedupe anywhere in projector. (TodoFloatingBar list itself is per-task by design, ACS:1895+.) Change point: TP:632-650/820-838 coalesce consecutive todo entries, or ACS `visibleDigestRows` TP:538-544 filter.

**8. Top-bar "default" duplication — PRESENT. Conf: H.**
Top bar title chain ACS:790-792: session title → `workspaceDisplayName(workspace)` → app label; rendered ACS:794-813. Status bar workspace slot: `workspaceLabel` ACS:227-230 (same `workspaceDisplayName`) → `ChatStatusBar(workspace=)` ACS:389-395 → `workspaceShort/topLabel` ChatStatusBar:134-137. Untitled session ⇒ identical workspace basename ("default" folder) in both bars. Change point: ACS:791 fallback (drop workspace, use session short/app label) — one line.

## B. Cards

**9. Grep expanded empty — PRESENT. Conf: H.**
`expandedInputText` TPr:1648-1659: `if (canonical=="grep") return ""` (comment: preview never restates expanded; ast_grep exempt). Consumption CTC:1214: `hasGenericInput && expandedText.isNotBlank() -> TextBlockBody(...)` else `null` (CTC:1228) → grep expanded body = output slot only (CTC:1359-1386), hence "barely grows". Footer "еще N совпадений, показано M" is **UI-generated, not engine**: CTC:1372-1383 `TruncatedFooter(R.string.tool_truncated_more_matches, total-cap, cap, total)`, cap=20 ToolSyntax:7, string values-ru/strings:102; engine notices are stripped TPr:2640-2665 (`isGrepTechnicalNotice`/`cleanGrepLine`). Full view already exists for grep output: TruncatedFooter onOpen + slot viewer → `showOutputFull` → `FullTextDialog(grepFullText)` CTC:1118-1131,1654-1657. Change point: TPr:1649 return pattern/path target line for grep (mirror ast_grep), or CTC:1214 special-case.

**10. External viewer button — PRESENT (oversized tap area over content). Conf: H.**
`BlockViewerButton` BC:325-346: outer Box `size(touchTarget=48dp)`, clip RoundedCornerShape(6dp) + bg `surfaceContainerHighest`; inner IconButton 48dp; **Icon has no size modifier** ⇒ default 24dp (Tokens.kt:36-40 iconLg=24 not applied). Placed `align(TopEnd)` overlay in `ScrollableBlockBody` BC:312-318 only when content overflows (`blockViewerShouldShow`); content gains end padding = touchTarget (BC:81-82,273). Vertical fade is a separate draw-only `Box` BC:285-311 (top/bottom `BlockFadeHeight` gradients). Body itself also opens viewer on unconsumed tap BC:262-271. Change point: BC:333-342 (badge size/padding/icon size constants).

**11. Expanded left stripe shifted/short — PRESENT. Conf: H.**
`UnifiedBlockCard` body Box CTC:620-637: `verticalStripeRail(color, width=2.dp, cornerRadius=0.dp, verticalInset=spacing.sm)` ⇒ rail inset 8dp top **and** bottom (BC:137-139 `railHeight=size-2*inset`) on a box that starts below the header ⇒ stripe starts 8dp below input top and ends 8dp above body bottom, i.e. shorter than the input content it parallels. (Distinct from ThinkingBlock outer rail CTM:560 and digest group stripe TD:370-403.) Change point: CTC:629 `verticalInset` (0 or asymmetric).

**12. Group header facts / duration+files availability — AVAILABLE, not shown. Conf: H.**
Header today shows only "N actions | <current/last tool>" collapsed, "N actions | N files changed" expanded (`turnDigestHeaderText` TD:83-94, call site TD:466-483). Data exists: `ToolRun.durationMs` ChatModels:79-85 (wire `duration_ms`); `TurnDigest.durationMs` = caller duration else sum of settled `tool.durationMs>0` TD:258-262,287-289; `aggregateDurationMs` CTC:210-237 also sums explicit durations (+live elapsed for running). File counts exist: `changedFiles`, `studiedFiles` (read+grep files) TD:232-244,285-286 — `studiedFiles` computed but never rendered in header. `turnPillLabelOf` TD:317 exists but header renders no pills (comment TD:312-316). Change point: `TurnDigestHeaderRow` TD:466-497 add duration/files segment from existing `digest` fields; no plumbing needed.

**13. Write doesn't move / edit-batch "ok" container — PRESENT. Conf: H.**
Single-write: collapsedInput=`null` (CTC:1161), expandedInput=`null` (CTC:~1197 `isSingleWrite -> null`); path+linecount live in **always-rendered headerExtra** weighted Row (CTC:1515-1545), so nothing moves under header on expand; body fold contains only output content slot (CTC:1429-1448). `foldInput` CTC:513-519 is false (expandedInput null). Edit family intentionally same-object: collapsed and expanded both assign the same `editPathRow` lambda (CTC:1153,1162,1174) ⇒ `expandedInput !== collapsedInput` false ⇒ stays put (comment CTC:513-514). Edit-batch ok-lines: only whole-output `"ok"` is blanked TPr:786-793, and per-line ok-stripping exists **only for apply_patch** TPr:410-415,849 — plain multi-edit output survives into `primaryText` (else-branch TPr:851) → `preDiffText` CTC:1086-1096 rendered as its own `OutputBlockSlot` before per-file diffs (CTC:1274-1284 multi, 1333-1344 single). Change point: TPr:849-style strip for edit / skip all-ok `preDiffText` CTC:1274.

**14. Footer token truncation — PRESENT (by construction). Conf: H.**
Footer Row: time `weight(1f)` + metrics `weight(1.2f)` CTF:190,228. Metrics segments built CTF:267-274 (`↑ formatTokens(prompt)` first). `TurnMetricsRow`: inner Row `horizontalScroll` CTF:366-390, and `LaunchedEffect(maxValue){ scrollTo(maxValue) }` CTF:345-350 **starts scrolled fully to the end** ⇒ leftmost ↑ segment/digits are off-screen left until user scrolls back; segments are `softWrap=false, overflow=Visible` CTF:380-386 so no ellipsis — it's horizontal-scroll clipping, inside a `CenterEnd` weighted Box CTF:358-365. Change point: CTF:345-350 (don't auto-scroll to end) or CTF:228 weights.

**15. Write path extension loss — PRESENT, mechanism differs from premise. Conf: H.**
Write path uses `StartTruncatingPathText` CTC:835-874 → `segmentStartTruncate` TPr:58-68 (drops leading `/`-segments whole; if even last segment doesn't fit returns `…/<last>`). The Text is `maxLines=1, overflow=Clip` CTC:867-874 ⇒ right edge hard-clipped, extension lost. **Not** ellipsis, **not** `middleTruncate` (TPr:24-42, which explicitly preserves extension), and the tail-preserving char helper `startTruncatePath` TPr:316-321 is not used by this composable. Change point: CTC:835-874 fallback when last segment alone exceeds width (middle-truncate) or `overflow=Ellipsis`.

**16. ApplyPatch path duplication inside diff — PRESENT (conditional). Conf: M.**
Single-edit expanded input already shows path via `EditPathRow` CTC:1174,1307-1312; diff below (CTC:1346-1358 `DiffLinesView`). Inside diff body, file headers survive when `detailsDiffLines` strip condition fails: `--- `/`+++ ` headers are dropped **only if** next line starts a hunk/numbered row TPr:1744-1770; otherwise they become Removed/Added `DiffLine`s printed by `DiffLinesView` CTC:2495+. The `diffLinesOfText` path (per-file/xd patch) drops non-diff lines TPr:3378-3398 and is clean. Change point: TPr:1756-1768 unconditional leading file-header strip (sample `details.diff` needed to confirm which branch fires).

**17. Git card — PRESENT (no git spec). Conf: H.**
No `git` entry in registry specs ToolRendererRegistry:139-157 ⇒ `fallback` spec `iconKind=Build` (ToolRendererRegistry:63) ⇒ `toolIconFor` → `Icons.Outlined.Build` (wrench) CTC:2852. Title "Git" via sentence-case `toolDisplayName` TPr:1040-1056. Op line = generic default collapsed input (first arg `key: value` / target summary) TPr:~1835-1843. "^" is the expanded-state `ChevronGlyph` (apex up when expanded) CTC:364-377 rendered at header end CTC:591-600 — i.e. an expanded git card. Change point: add git spec (iconKind) in ToolRendererRegistry + op-specific `collapsedInputLine` TPr:~1790-1845.

**18. Header error color vs stripe mismatch — PRESENT (by design comment). Conf: H.**
Header text: `digestKind==Failed -> error` else pending-dim/onSurfaceVariant TD:479-486 (via `aggregateToolStatusKind`). Stripe: `running ? listActive : listIdle` TD:437 (header) and TD:~575 (DigestToolRow) — blue/grey only, never red; comment TD:427-435 explicitly reserves failure signal to per-tool cards. Change point: TD:437 stripe color derivation (include Failed state) or neutralize TD:479-486.

**19. Thinking title weight — CODE ALREADY Medium; residual is font synthesis. Conf: M.**
`titleFontWeight = normalizedFontWeight(if(titleItalic) Medium else SemiBold, adjustment)` CTC:516-519, applied with `FontStyle.Italic` on labelMedium CTC:554-560 (labelMedium base Medium AT:458-462). At adjustment=0 this is genuinely Medium 500. Cyrillic still looking SemiBold ⇒ device sans lacks a true Cyrillic italic face ⇒ synthetic oblique thickening (no italic FontFamily anywhere in core/ui; only Monospace families AT:210-224). Change point: CTC:517 use `FontWeight.Normal` for titleItalic, or accept font limitation.

**20. Markdown prose Bold — PREMISE MOSTLY REFUTED; proven source is `**` spans only. Conf: H (refutation), M (device font).**
Path: AssistantMessageCard CTM:400-430 → `AssistantTextBlock` CTM:468-482 → `MarkdownText` RC:113-119 Paragraph=`bodyMedium` text, no weight override. `bodyMedium.prose()` forces `FontWeight.Normal` AT:316-332 (base Normal AT:439-443, applied AT:519). The **only** SemiBold in prose path: `**` spans RC:378-396 (`SpanStyle(fontWeight=normalized(SemiBold))`) and bold-italic nesting RC:428-431; bullet prefix SemiBold RC:98-103 (prefix only). At adjustment 0, `normalizedFontWeight` returns base unchanged AT:268-272 ⇒ plain prose declares Normal and no FontFamily is set (default sans). So whole-prose boldness from code requires the source text itself to be `**`-wrapped (typical LLM output); otherwise it's the OEM default font's Normal face. Change point if `**` is too heavy: RC:380 SemiBold→Medium.

**21. Inline-code punctuation spacing — PRESENT. Conf: H.**
`renderInlineMarkdown` code branch RC:403-418: inside the code `SpanStyle` it literally `append(" ")`, content, `append(" ")` (comment RC:408-410: thin spaces as pill padding). Regular spaces in the AnnotatedString ⇒ affect line-breaking, selection and copy around punctuation. Change point: RC:414-416 (narrow space U+2009 or draw-time background padding).

## Needs orchestrator decision (ambiguities)

- **2:** caterpillar dominance — dead fold-compensation vs manual `requestScrollToItem` re-anchor; both present, needs device trace to pick primary fix.
- **5:** if last line still cut despite 72dp inset, suspect StreamingDock viewport shrink (ACS:1386-1391), not contentPadding.
- **7:** "Todo rows" = consecutive todo *cards* in feed (assumed) vs TodoFloatingBar list rows (per-task by design).
- **11:** which stripe reported — UnifiedBlockCard body rail CTC:629 vs ThinkingBlock outer rail CTM:560 vs digest stripe TD:370.
- **12:** "processed files" definition — `studiedFiles` (read+grep) vs `changedFiles` vs `readCount`.
- **16:** exact duplication source (`details.diff` `---/+++` surviving TPr:1756-1768 vs patch payload) — needs one sample apply_patch `detailsJson`.
- **17:** engine git tool name/args shape unknown (no spec, no sample) — op line semantics undecidable from UI code alone.
- **19/20:** device OEM font faces not in repo; code-side weights are already Normal/Medium as designed.

## Extra defects spotted (file:line only)

- CTC:1745-1753,1900-1938 — `FoldScrollCompensation` has zero providers in android/; entire compensation branch dead in both apps.
- ACS:1124 — FAB uses sentinel `scrollBy(-1_000_000f)` clamp.
- CTF:345-350 — metrics auto-scroll-to-end re-fires on every `maxValue` change, fighting user horizontal scroll-back.
- BC:339-344 — viewer Icon omits size token (default 24dp vs `iconSm=14dp` used elsewhere, Tokens.kt:38).
- TD:312-317 — `turnPillLabelOf`/`aggregatePillLabel` (CTC:233-238) are dead paths; header explicitly renders no pills.
- ACS:959-975 — standalone-card toggle writes toolId into `expandedDigestKeys` keyspace (works only because turnKey==first tool id, TP:826-830; fragile coupling).
- TPr:786-793 — whole-output `"ok"` blanking is exact-match only; per-line ok variants leak (see item 13).
