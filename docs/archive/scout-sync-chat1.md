---
title: "Scout report (verbatim): Sync Chat 1 UI audit at HEAD cf13a46c"
kind: archive
status: superseded
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "verbatim scout evidence; stale sync snapshot, open tails carried into the unified plan"
date: 2026-12-29
updated: 2026-12-29
domain: android
---

# Scout report — Sync Chat 1 (verbatim, agent ScoutSyncChat1)

Source: read-only scout output, 2026-12-29, HEAD cf13a46c. Distilled brief:
`docs/status/sync-brief-chat1-ui-2026-12-29.md`. This file is the full
evidence record; numbers were verified in-tree by the parent afterwards
(see donor-audit verification log where applicable).

## Full scout output

### All requested files found (active stack, excluding build dirs)

| File | LOC | Path |
|---|---:|---|
| ToolPresentation.kt | 1813 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ToolPresentation.kt` |
| ChatToolCards.kt | 3828 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatToolCards.kt` |
| AgentChatViewModel.kt | 3124 | `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatViewModel.kt` |
| TimelineProjector.kt | 1004 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/TimelineProjector.kt` |
| ChatStateReducer.kt | 198 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatStateReducer.kt` |
| RichContent.kt | 736 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/RichContent.kt` |
| MarkdownCache.kt | 230 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/MarkdownCache.kt` |
| DetailsRetention.kt | 64 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/DetailsRetention.kt` |
| ProtocolEventDecoder.kt | 475 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ProtocolEventDecoder.kt` |
| ToolRendererRegistry.kt | 263 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ToolRendererRegistry.kt` |
| FileIcons.kt | 163 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/FileIcons.kt` |
| ChatComposerCore.kt | 548 | same dir |
| ChatModels.kt | 210 | same dir |
| GrepWebPresentation.kt | 259 | same dir |
| DetailsFacts.kt | 258 | same dir |
| AgentChatScreen.kt | 2114 | `android/agent-app/.../AgentChatScreen.kt` |

Key structures: `ToolRendererRegistry:119` (`specFor(name,args):246`);
`TimelineProjector` builds final `List<TimelineRow>` (`:394-456`);
`ChatStateReducer` owns `ChatReducerState` (`:17`), upsert `:30`, appends
`:70-90`; `ProtocolEventDecoder` coalesces per-batch (`:389-410`).

### Block 1.2 — PR-D 23 tails: closed vs still actual vs monochrome-removed

Source list: `docs/archive/scout-prd-diff-2026-12-28.md` ("Really remaining
tails #1–23"); cross-checked against
`docs/status/pr-d-mockup-audit-2026-12-28.md:52-86` — that doc's body is a
**pre-package snapshot** and its claim of closure (`:46-56`) overstates.
The archive doc postdates Cards+Cleanup / Shell+Tokens / Iconography.

**Already closed (a):**

1. Thinking dividers — `ChatTimelineComponents.kt:573-582` thinkingHeadline;
   `ChatModels.kt:152-161` thinkingLabel.
2. Digest Folder/Clock icons — real vector usage `TurnDigest.kt:520-531`.
4. TopBar ctx-pill (context %) — `AgentChatScreen.kt:967-981`,
   `ChatStatusBar.kt:228` (`ctxFraction` label).
5. TopBar session subtitle — same block `:970-977` (`ctxLabel`).
11. Todo text-mark counters — `ChatToolCards.kt:2994-3042` (pending system
    glyph, `todoItemStateLabel:3038`).
17. Surface step — mostly: `AragentTheme.kt:424-425,466-467` (blocker
    resolved, elevation off).
19. mdLink monochrome — `RichContent.kt:130-132` (primary text, no
    underline). Minor leftover: blue wrap button `:687`.

**Auto-removed by monochrome MD3 (c):**

20. `.io-output` 1dp red frame — **not present**: error tint is
    `errorContainer`/L1 surface only (`ChatToolCards.kt:1467-1472,2280`).
    `.io-output` / `.file-card` frames don't exist in the app at all.

**Still actual (b):**

3. Running footer live duration — static `duration_text` (`ChatTurnFooter.kt:153-154`), no ticking.
6. Status-bar diagnostics trailing slot — partial (`ChatStatusBar.kt:111,229-230`).
7. TodoFloatingBar exact shape — unverified (`AgentChatScreen.kt:1867`).
8. ast_grep `meta:` lines dropped inline (`ChatToolCards.kt:371-375`); MatchRing exists (`:2641`).
9. Glob flow body.
10. Multi-write accordions (`ChatToolCards.kt:2078` flat).
12. Ask slot3 glyph.
13. Ask sheet tab sync.
14. Read multi clickability.
15. Models modality — partial (`ModelPickerSheet.kt:459` Psychology vector).
16. Composer send/stop deviations.
18. Muted tokens unwired (`AragentTheme.kt:74,156,186` token exists; live use is alpha75 `ChatTimelineComponents.kt:571`).
21. FullText custom tab strip (`ChatToolCards.kt:685`).
22. Dead ticker code (`runningElapsedLabel/toolPillLabel/LocalTickerMs`, `:224,241,322`).
23. Empty-state specificity — partial (`ChatToolCards.kt:2187-2192`).

### Block 1.3 — 90 Hz / UI RAM status

- **MarkdownCache lock: FIXED.** Parse outside lock (`MarkdownCache.kt:170-183`,
  double-checked, single-result `computeMarkdownBlocks`); `synchronized` only
  wraps get/put.
- **Stale lastBlocks: FIXED.** Keyed by `lastBlocksText` prefix-extend
  (`RichContent.kt:89-94`); inherited blocks reused only on exact prefix.
- **DetailsRetention on snapshot load: WIRED.** Budgeted once at load
  (`AgentChatViewModel.kt:885`, `withDetailsRetentionBudget(keepId="")`) +
  on upsert (`ChatStateReducer.kt:30`). Budget — 8 MiB single pass
  (`DetailsRetention.kt:16,30-64`).
- **Double-count output+partialOutput vs 64 KiB: LATENT, not triggered.**
  `ChatToolCards.kt:173-177` sums both, but fields are mutually exclusive:
  `partialOutput` cleared when final arrives (`ChatModels.kt:72-79`),
  fallback `output.ifBlank{partialOutput}` (`ChatToolCards.kt:182-184`).
  Could overestimate only if both non-blank.
- **`text + delta` / `thinking + delta`: mitigated by decoder coalescing.**
  Reducer appends per event (`ChatStateReducer.kt:80-90`); decoder coalesces
  same-kind text/thinking runs per batch before apply
  (`ProtocolEventDecoder.kt:389-410`, flush on kind change), so appends happen
  once per batch on the 120 ms poll tick.

### Block 1.4 — ToolWarnings channel (Rust ↔ Kotlin)

Rust `details.rs` is Serialize-only DTOs; **`deny_unknown_fields` — NOT FOUND**
(unknown fields never rejected). Per-tool fields:

- read: `notes`, `notesTruncated` (`details.rs:214-220`)
- edit: per-file + root `warnings`, `warningsTruncated` (`:287-309`)
- ast_edit: `parseErrors`, `parseErrorsTruncated` (`:349-352`)
- glob: only `count`, `limit` (`:33-38`) — truncation derived in Kotlin from
  `count >= limit`
- grep: `skippedUnreadable`, `oversizedFiles`, `cappedFiles`, `limitReached`,
  `outputTruncated` (`:53-62`)
- ast_grep: `parseErrorsTotal`, `limitReached` (`:77-80`)

Kotlin: `DetailsFacts.kt:131` `buildToolWarnings(...)` parses them;
`ToolPresentation.kt:207,775` renders warnings; "built once, parse once".
Literal `[grep output truncated]` is a **named constant both sides**:
`GrepWebPresentation.kt:185-188` and `crates/aragent-android/src/file_search.rs:67,627`
(`GREP_OUTPUT_TRUNCATED_MARKER`). No bare literal at call sites.

### Block 1.5 — Flat auto-grouping (10 s / +2 s) readiness

- Structure ready: `TimelineProjector.kt:394-456` flat list of `TimelineRow`,
  header is its own LazyItem (`:419-426`); consecutive tool runs grouped via
  `toolRunIndices` (`:520+`); digest visibility `:466-471`; timestamps on
  `ChatModels.kt:54-63` (`tsMs`/`elapsedMs`).
- **No time-gap logic**: grouping today is run-based only; grep for
  `10_000`/`2000` grouping constants = 0 matches.
- Left-edge vertical strip at 0 px shift: feasible — precedent
  `TurnDigest.kt:466-486` (stripe at edge) and
  `AgentChatScreen.kt:1127-1145` (top padding only, no horizontal shift).
- Expanded state: `AgentChatScreen.kt:600-610` rememberSaveable keyed by
  sessionId — ready.
- **Scroll compensation on header insert above viewport: NOT FOUND.**
  `ChatScrollPolicy` is follow-state only; `timelineDataRevision` explicitly
  excludes expansion row-counts. New logic needed.

### Docs contradicting code (Block 0 remainder)

- `docs/status/pr-d-mockup-audit-2026-12-28.md:46-56` closure claim vs body
  `:58-86` (pre-package snapshot) — archive scout doc is the accurate list.
- `docs/archive/scout-prd-diff-2026-12-28.md` tail #3/#23 partially stale
  per above.
- `docs/status/rfc-four-wave-architecture-2026-12-29.md:317,330` marks
  thinking selector / slash menu / @ autocomplete / standalone
  WorkspaceFileIndex as NOT FOUND — all present at HEAD (Chat1 refutes).

### HOT overlap (coordination)

`AgentChatViewModel.kt` (Chat2 poll + Chat1 thinking/@), `ChatToolCards.kt`
+ `RichContent.kt` (Chat1; Chat2 via ToolWarnings details).
TimelineProjector/ChatModels (grouping), ToolPresentation/DetailsFacts
(warnings), ProtocolEventDecoder/ChatStateReducer (streaming),
ChatComposerCore (thinking chips/slash/@ bars — Chat1 just shipped).
Recommendation: entries in that order; Chat2 does not touch UI files
outside these contracts.
