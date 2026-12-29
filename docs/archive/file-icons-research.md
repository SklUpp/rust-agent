---
title: "File and language icons research (OMP TS detection + VS Code-grade packs)"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "research implemented in PR-D (FileIcons.kt); no longer a forward plan"
domain: android
---

# File/language icons — OMP TS behaviour and candidate packs

Research only; no icon assets or code were imported yet. Report by
`ScoutFileIcons` (web + local OMP sources; full evidence in
`~/tmp/scout-file-icons-2026-12-27.md`).

## 1. OMP TS behaviour (what to mirror)

OMP TS has **no SVG file-icon theme**; it maps path → language → text
glyph:

1. `getLanguageFromPath()` (`packages/coding-agent/src/utils/
   lang-from-path.ts:7-221`): ~180 extension segments; special
   basenames checked before extensions (`.env.*` → env, `dockerfile*`
   / `containerfile` → dockerfile, `.emacs`, `justfile`,
   `CMakeLists.txt`); case-insensitive; **only the final extension
   segment counts** (`config.test.ts` → typescript; no compound
   extensions); unknown/no-ext → default.
2. `langMap` (`.../theme-class.ts:21-112`): ~95 aliases → 36 symbol
   keys (`typescript, javascript, python, rust, go, java, c, cpp,
   csharp, ruby, julia, php, swift, kotlin, shell, html, css, json,
   yaml, markdown, sql, docker, lua, text, env, toml, xml, ini, conf,
   log, csv, tsv, image, pdf, archive, binary` + default).
3. `symbols.ts` presets: `unicode` emoji glyphs, `nerd` Devicon PUA
   codepoints (requires Nerd Font), `ascii` abbreviations. Directories
   always use a folder icon (`file-list.ts:39-44`).

OMP's structure is worth preserving (special-name-first, case-
insensitive, default fallback, directory rule), but its glyph
approach is TUI-specific; Android should use vector icons, not
Nerd-Font/emoji glyphs.

## 2. Candidate VS Code-grade packs (license verified)

| Pack | License | Coverage / vectors | Notes |
|---|---|---|---|
| **Material Icon Theme** (`material-extensions/vscode-material-icon-theme`) | **MIT** | 911 Iconify icons; >1,000 SVGs; `fileExtensions`/`fileNames`/`folderNames` mapping in TS `src/core/icons/*` | **Recommended**; active (`material-icon-theme@5.41.0`), multicolour SVG, compact files |
| Catppuccin VS Code Icons | MIT | 656 icons × flavours; mapping included | Strong #2, pastel aesthetic, slightly thinner coverage |
| vscode-icons | **split**: code MIT, **icons CC BY-SA 4.0**, brand marks own copyright | 1,808 icons; deepest mapping | **Avoid** artwork: ShareAlike + trademarks; Iconify metadata "MIT" is misleading |
| Codicons (Microsoft) | icons CC BY 4.0, code MIT | ~661 monochrome UI glyphs | No extension mapping; not a file theme |
| Devicon | MIT (logos are trademarks) | language/tool marks | Good supplement for 36 language categories, lacks generic file types |
| Seti UI | MIT | ~145 glyphs, font/PNG | stale, font/PNG pipeline; low coverage |
| File Icons | MIT | font charmap/ligatures | stale, needs re-extraction to SVG |
| Iconify JSON packs | per-set (see vscode-icons trap) | path data only | build-time source only; drops VS Code mapping; never runtime fetch |

## 3. Recommendation

**Option A — port OMP detection semantics + a vendored, generated
Material Icon Theme subset:**

- Pin `material-icon-theme` version (e.g. `5.41.0`) / upstream commit,
  select the union of OMP `langMap` categories expanded to Material
  names (~100–140 SVGs ≈ 50–150 KB source), generate Android
  `VectorDrawable` XML or Compose `ImageVector` **offline at vendor
  time**, commit generated output + MIT notice/provenance in
  `THIRD-PARTY-NOTICES.txt` and per-file/nearby attribution.
- Resolver order (VS Code spec): `fileNamesWithPath → fileNames →
  longest extension → language id → default`; keep OMP special basenames,
  case-insensitivity, directory-icon rule. Decide compound-extension
  behavior explicitly (`archive.tar.gz` may map to archive; pin
  expectation to the chosen scheme).
- Multicolour icons need per-path colours and `tint = Color.Unspecified`
  at call sites; do not reuse `AragentIcons` single-colour black-fill
  helper. Audit SVGs for unsupported VectorDrawable features
  (filters/masks/text) and visually QA the subset.

Rejected: runtime Iconify fetch (offline/Termux unacceptable),
vscode-icons artwork (CC BY-SA), Codicons alone (no mapping), font/
ligature packs, hand-drawn 36+ brand marks (not VS Code-grade).

## 4. Integration surface (proposed, not implemented)

- New `android/core/ui/src/main/kotlin/dev/aragent/core/ui/FileIcons.kt`
  pure resolver: `path+isDirectory → FileIconKind`; new
  `FileIconResolverTest.kt` (parity cases: `Dockerfile`,
  `Dockerfile.dev`, `Containerfile`, `.env.local`, `.gitignore`,
  `justfile`, `CMakeLists.txt`, `Makefile`, `package.json`,
  `Cargo.toml`, `config.test.ts`, `archive.tar.gz`, `FILE.TS`,
  `src/Main.kt`, `README`, `my.dir/noext`, `image.svg`, directory
  `src/`, read range suffix stripped before lookup).
- Consumption points: `ChatToolCards.kt` `EditPathRow` / multi-file
  rows, single/multi write paths, read-target rows (resolve before
  `:ranges`), `GrepGroupsView` headers, and `ChatComposer.kt`
  `AtFileAutocompleteBar` (currently generic `Description` icon).
  No workspace file browser exists today.
- Keep icon fixed-width 16dp; truncation applies to text only; do not
  alter `ToolPresentation.kt` strings (existing tests stay valid).
- This is a UI change; needs user approval/PR scoping and does not
  block PR 2.3/2.4. No implementation started.

## 5. Additional scout evidence (full report `~/tmp/scout-file-icons-2026-12-27.md`)

- Stage-1 quirks: `themeExtensionKey()` scans the **full path**, so
  `my.dir/README` yields key `dir/readme` → unknown → default; no-dot
  files use the whole lowercased basename as key (hence `Makefile` →
  `make`, `.gitignore` → `conf`); `.env` alone falls through to ext
  `env` (only `.env.*` is special). A sibling `detectLanguageId()`
  (`lang-from-path.ts:230-251`, LSP) adds `Makefile`/`GNUmakefile` →
  `makefile` + `plaintext` fallback; the UI path does not use it.
- Stage-2 ceiling: many `EXTENSION_LANG` languages (zig, scala, groovy,
  clojure, haskell, ocaml, dart, terraform…) have no `langMap` entry →
  default glyph. Brand colours exist for only 4 keys (JS `#f7df1e`,
  Python `#3776ab`, Ruby `#cc342d`, Julia `#9558b2`); the `nerd` preset's
  default glyph is an invisible `""` (PUA codepoints require a Nerd
  Font). Feature origin: commit `8cbf7aaf` "added language-specific
  icons to file listings" (MIT; codepoints reference Devicon glyphs but
  shipping them needs the font).
- OMP TUI consumption anchors: `tui/file-list.ts:39-44` (directories →
  folder icon), `tools/render-utils.ts:436`, `edit/renderer.ts:295,1078`,
  `tools/write.ts:1640,1706,1763`, `tools/read-renderer.ts:160`,
  `lsp/render.ts:282`, `tui/code-cell.ts:60`.
- Local precedent: `AragentIcons.kt:11-21` is hand-built single-colour
  Compose `ImageVector`s (the extended-icons artifact was deliberately
  unlinked); there is **no** codegen task, SVG/VectorDrawable assets, or
  generated-source precedent under `android/` — committing generated
  output with a provenance header fits precedent, a build-time generator
  would be new machinery.
- Generation facts: Material SVGs are ~130B–1KB each (100-icon subset
  ≪200KB source); run Valkyrie or SVG-to-Compose **offline at vendor
  time** and commit output. Android VectorDrawable supports
  paths/basic shapes/groups/transforms/gradients/clip, not
  filters/masks/text — audit the subset and visually QA per icon.
- Pack versions at scout time: `material-icon-theme@5.41.0` (36.5M
  marketplace installs), Catppuccin icons v1.26.0 (Oct 2025),
  `seti-ui@1.11.0` (npm).
