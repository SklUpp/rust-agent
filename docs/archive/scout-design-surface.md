---
title: "Design-Surface Dossier (scout, 2026-12-28)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/pr-d-interface-rules.md"
archived_reason: "root scout dossier moved into the docs corpus; PR-D interface rules are the normative successor"
domain: android
---

# Design-Surface Dossier

## 1. Theme surface

Paths: `android/core/ui/src/main/kotlin/dev/aragent/core/ui/AragentTheme.kt`, `.../Tokens.kt` (spacing/dimens only; no `Color(`/`ColorScheme` — grep zero in Tokens.kt).

| Role | Dark (AMOLED) hex @ anchor | Light hex @ anchor |
|---|---|---|
| primary | `Color(0xFFD0BCFF)` AragentTheme.kt:347 | `Color(0xFF3F6262)` :383 |
| secondary | `Color(0xFFCCC2DC)` :351 | `Color(0xFF34618C)` :387 |
| tertiary | `Color(0xFFEFB8C8)` :355 | `Color(0xFF6B4D86)` :391 |
| error | `Color(0xFFF2B8B5)` :359 | `Color(0xFFAA5555)` :395 |
| background | `Color(0xFF000000)` :363 | `Color(0xFFF8F8F8)` :399 |
| surface | `Color(0xFF000000)` :365 | `Color(0xFFFFFFFF)` :401 |
| onSurface | `Color(0xFFF2F2F2)` :366 | `Color(0xFF1C1C1E)` :402 |
| surfaceVariant / onSurfaceVariant | `0xFF171717` :367 / `0xFFA3A3A3` :368 | `0xFFE8E8EE` :403 / `0xFF5F6673` :404 |
| surfaceContainerLowest/Low/Container/High/Highest | `0xFF000000` :369 / `0xFF060606` :370 / `0xFF101010` :371 / `0xFF1A1A1A` :372 / `0xFF242424` :373 | `0xFFFFFFFF` :405 / `0xFFF2F4F6` :406 / `0xFFECEEF2` :407 / `0xFFE8E8F0` :408 / `0xFFDDE4EA` :409 |
| outline / scrim (dark) | `0xFF2E2E2E` :374 / `0xFF000000` :379 | outline `0xFF547DA7` :410 |

Schemes: `BrandDarkColors` AragentTheme.kt:343 (AMOLED comment :344), `BrandLightColors` :382. Warning exists only in extended `StatusColors` (not M3 scheme): dark `warning=Color(0xFFE4C00F)` :98, `warningContainer=Color(0xFF2E2708)` :99, `onWarningContainer=Color(0xFFFFE58A)` :100; dark success `0xFF89D281` :95, info `0xFF8AB4F8` :101 (`DarkStatusColors` :94). Diff: dark stripe `diffAdded=Color(0xFF89D281)` :123, `diffRemoved=Color(0xFFFC3A4B)` :124; light `0xFF2E7D32` :135 / `0xFFB3261E` :136; extended dark diffAdded/Removed :155-156, light :181-182. Extended also `mdHeading` dark `0xFFFEBC38` :149, light `0xFF7A5A0F` :175; `userMessageBg` dark `0xFF1C1C1C` :143, light `0xFFE8E8E8` :169. Palettes installed via locals :512-514, :519 typography.

**Typography/fonts:** `AragentTypography` :417 — titleLarge 22sp/29sp SemiBold (:419-421), titleMedium 18/25 SemiBold (:425-427), titleSmall 16/22 SemiBold (:430-432), bodyLarge 17/24 Normal (:435-437), bodyMedium 16/22 Normal (:440-442), bodySmall 14/19 Normal (:445-447), labelLarge 15/20 Medium (:450-452), labelMedium 14/18 Medium (:455-457), labelSmall 13/17 Medium (:460-462). No `fontFamily` set there (M3 defaults). Mono: `FontFamily.Monospace` body 14/20sp :210-212, label 12/16.5 Medium :215-218, title 14/20 SemiBold :221-224. Sole `fontFeatureSettings` in ui/chat-ui/agent-app scope: `"tnum"` AragentTheme.kt:255. `R.font` grep over `android/`: **no matches**. No `res/font` dir in any module (res listing §5).

**Hardcoded `Color(0x`:** android/core/chat-ui/** = **0** (grep, incl. tests); android/agent-app/** = **0**. Classification: no theme-blocking vs semantic literals exist in those trees; all such literals live in core/ui theme files above.

**Palette switch:** `themeMode` branches only dynamic-dark :505, dynamic-light :507, `BrandDarkColors` :509, `BrandLightColors` :510; `Graphite` grep in AragentTheme.kt = 0 hits. No Graphite variant exists; adding one requires code edit (new scheme + branch). Dynamic color only when `themeMode=="dynamic"` (imports :10-11).

## 2. Markdown rendering

`RichContent.kt`: `MarkdownText` :48 dispatches blocks — Heading :74 (titleLarge/Medium/Small by level), Bullet :94 (renders `block.prefix`: `•` for `-*+•`, literal `1.` etc. for ordered — MarkdownParser.kt bullet regex/prefix mapping), Paragraph :113, CodeFence :121 → `CodeBlockCard(code, language)` :461, Blockquote :127 (Surface `surfaceContainer` + `LeftStripe` onSurfaceVariant), Table :152, Divider :158 (`HorizontalDivider` outlineVariant). Tables **are** rendered: `TableBlock` header row `surfaceContainerHighest`, divider lines, horizontal scroll, expand button → full-screen plain-text (`header | cells`, `tablePlainText`) — RichContent.kt TableBlock/MarkdownTableRow (~:170-340). Inline: only `**bold**`, `` `code` ``, `*italic*` in `appendInlineSegment` :364 (code: Mono label font, bg `surfaceContainerHigh` :61 / fg onSurface, `\u2009` thin-space padding, no rounding); links: **no** UriHandler/clickable/`](` handling (grep zero in RichContent+MarkdownParser) — link syntax renders as literal text. Code fences: language **parsed but not rendered** ("Language label is intentionally not rendered" :466); Wrap toggle (primary when on) + Copy (`AragentCopyButton` :530) floating top-right; **no line numbers, no syntax highlighting** (plain `Text(code, AragentMono.bodyStyle())`).

`chat-ui/ToolSyntax.kt` (whole file, 8 lines): only `TOOL_INLINE_LINE_CAP=15`, `TOOL_INLINE_MATCH_CAP=20`, `EXPANDED_LINE_CAP=40`. No tokenizer/highlighter there. Palette is `ui/ToolSyntaxColors.kt`: `from()` derives title/value/label=onSurface, dim/meta/gutter=onSurfaceVariant@alpha60, output=onSurfaceVariant, success=statusColors.success, error=colorScheme.error (ToolSyntaxColors.kt:27-44).

## 3. Tool details contract

Rust `details` JSON — fields only, **no per-match/per-source arrays**:
- grep.rs:256-268: `matches, matchingFiles, filesSearched, skippedUnreadable, oversizedFiles, cappedFiles, limitReached, outputTruncated, skip, limit` (all counters; numbers/booleans). Match text exists only as adapter text (`out.text` → sections, grep.rs push_root_section).
- ast_grep.rs:156-164: `totalMatches, matchesReturned, filesSearched, parseErrorsTotal, limitReached, skip`.
- web_search.rs:115-119: `{"query": query, "backend": "gateway"}` + optional `recency` (:117). No title/url/snippet fields.

Kotlin consumption (ToolPresentation.kt): `detailsFactsOf` :3137+ branches only bash/shell, eval, edit, apply_patch/resolve/write, ast_edit→Unit, `else -> Unit` — **zero details fields read for grep/ast_grep/web_search**; skipped count re-parsed from output trailer (`grepSkippedCount` :1321-1323, comment :1314-1315). Grep structure comes from **output text**: `GrepMatch(lineNo: String, marker: String, text: String)` :2615, `GrepFileGroup(file, matches)` :2619, `grepGroupsOf` :2627 parses `path:line: text` (:2605 regex) — **no column/match-span**, so match highlighting cannot be driven from details. ast_grep: `astGrepGroupsOf` :2653 parses `*LINE|text`. web_search: only args `query` used (:1907, :2546); no source-card parsing (snippet grep in chat-ui = 0).

## 4. Sheets / empty state / model fields

**Empty state** (AgentChatScreen.kt): `turnRows.isEmpty()` :895 → item `"empty-state"` :896: `Icons.Outlined.AutoAwesome` tinted onSurfaceVariant, `R.string.chat_empty_state` Text (bodySmall, onSurfaceVariant) :909-913, then up to 3 recent sessions (:920 `sortedByDescending...take(3)`) as clickable rows on `surfaceContainer` with title|age and ChevronRight. Composer/topbar still render around it.

**AgentSheets.kt AskSheet/ApprovalCard** (current): primary explicit — `ButtonDefaults.buttonColors(containerColor=colorScheme.primary, contentColor=onPrimary)` approval :567-571 and ask-submit :899-903; `CheckboxDefaults.colors(checkedColor=primary, checkmarkColor=onPrimary, ...)` :952-960; `RadioButtonDefaults.colors(selectedColor=primary, ...)` :965-970. `secondary` grep in AgentSheets.kt = **0 matches**; Deny uses default `OutlinedButton` (no colors arg, :563-566).

**ModelPickerSheet.kt:** model class `ChatModelOption` ChatModels.kt:99-118: `provider: String, modelId: String, displayName="", reasoning: Boolean?, inputModalities: List<String>, contextWindow: Long?, maxOutputTokens: Long?, cost: ChatModelCost?` (cost: input/output/cacheRead/cacheWrite Double? :91-97); derived `label` (provider/modelId), `headline` (displayName||modelId), `supportsVision`. Row rendering (ModelPickerSheet.kt:439-456): title=`headline`, subtitle=provider + badges only — `◆` if reasoning, vision badge if image modality, context badge (`formatTokens(contextWindow)`) if >0; trailing check (success tint) + favorite star (warning tint). **Not rendered:** cost, maxOutputTokens, raw inputModalities list (only vision boolean).

**Sidebar/StatusBar accents:** AgentSidebar.kt colorScheme usages only `onSurface` :60, `onSurfaceVariant` :65, `outlineVariant` :72 — no primary/secondary/surfaceContainer. ChatStatusBar.kt: error :123, onSurfaceVariant :122,:140,:174,:249, onSurface :209,:235 — no primary/secondary in grep results.

## 5. License audit

Job `license-audit:` android-apk.yml:542. **Fonts/VectorDrawables: grep `OFL|res/font|.ttf|VectorDrawable|Material Icon` over .github/workflows/android-apk.yml and scripts/** = no matches** — no OFL/Apache font allowlist, license-file, or filename rules exist; no MIT Material-Icon-Theme attribution rule for `res/drawable/`. Current assets: no `res/font` anywhere (res listing: only values/xml + one drawable `android/core/native/src/main/res/drawable/ic_agent_notification.xml:1-9`, a `<vector>` robot path, fill `#FFFFFFFF` :7).

`THIRD-PARTY-NOTICES.apk.txt` generation: **inline Python heredoc in workflow**, not a scripts/ file — step "Assemble THIRD-PARTY-NOTICES.apk.txt" :670 (`set -euo pipefail` :671). Inputs: `target/about/licenses.json` from `cargo about generate --fail --locked --workspace --all-features` (~:588-591) after `cargo deny check` (~:586); fetched LICENSE/COPYING files (CPython, QuickJS-NG, git, curl, mbedTLS, zlib, cacert, MPL-2.0, ~:593-640); in-tree LICENSE/NOTICE files (project MIT, rmcp Apache-2.0 :713, brush-core, pi-builtins, pi-shell, ctok); Go modules via `go list -deps -json` with strict gate — `GO_LICENSE_WAIVERS = ()` :800, missing license or copyleft (AGPL/SSPL/GPL) → `raise SystemExit("FAIL: ...")` :851-862. Post-write checks: `test -s` + `grep -q` for CLIProxyAPI/CPython/QuickJS/git/curl/mbedTLS/zlib/CA-bundle strings :939-954ish (anchored :939-942); output uploaded as artifact :955 with `if-no-files-found: error` :960. Failure mode: any failing `test`/`grep`/`SystemExit` fails the job (set -e + explicit raises).

## Pass 2
Re-verified by targeted re-grep/read: all hex values + scheme lines (AragentTheme :347-410, :94-182, :210-255, :417-462), zero-match greps (`Color(0x` chat-ui/agent-app; `R.font`; `OFL|res/font|VectorDrawable` workflow+scripts; `secondary` AgentSheets; `snippet` chat-ui; links RichContent), Rust details blocks (grep.rs:256, ast_grep.rs:156, web_search.rs:115), Kotlin anchors (ToolPresentation :2615,:2627,:3137; AgentSheets :567,:899,:952,:965; ModelPickerSheet :439; AgentChatScreen :895-913), workflow anchors (:542,:670,:800,:851,:955,:960). UNVERIFIED: exact internal sub-line numbers inside MarkdownParser.kt parse loop and RichContent TableBlock body (cited by function/block ranges from sequential reads, not per-line grep); exact `cargo deny/about` step line numbers in workflow (cited ~:586-591 from sequential read of :542-760 range).
