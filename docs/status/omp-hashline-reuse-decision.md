---
title: "OMP hashline reuse decision (Reuse-First Gate, PR 2.3)"
kind: status
status: active
date: 2026-12-27
updated: 2026-12-27
domain: core
---

# OMP hashline reuse decision — Reuse-First Gate (PR 2.3)

Decision record for the permanent Reuse-First Gate (Waves 2–4) in
`docs/status/unified-continuation-plan.md`, applied to the PR 2.3
hashline edit mode. Scout evidence:
`~/tmp/scout-omp-edit-reuse-2026-12-27.md` (two passes: slice
inventory, then dependency closure / seam comparison / edge-case
diff; read-only, no builds run).

**Revision 2026-12-27 (authoritative — supersedes donor authority and
port scope below where they conflict).** The earlier donor choice
(in-tree `crates/pi-agent` hashline as primary donor, porting only
what v1 lacks, block ops stubbed) is superseded by the user
decisions of 2026-12-27:

- **Donor authority is the fresh OMP TypeScript.** Verify hashline
  logic against `@oh-my-pi/hashline` **18.1.5** sources fetched to
  `~/tmp/omp-ts-hashline-18.1.5/package/src`, with the upstream
  test suite in `~/omp-work/packages/hashline/test/`.
  `~/tmp/omp2-blyzer` (`c2ebfb06`) is only a refinement cross-check,
  not primary authority. The official OMP **19.8.14** tag commit is
  `b5d5c0788df0edc83b960a1765eae2158de9b53e` (chore: bump version
  to 19.8.14), available via `~/tmp/omp-ts-19.8.14` as a Rust-rewrite
  reference. `3766207235cff9469925705895436938820722e6` (2026-12-25
  catalog PR merge) was previously cited in error as the 19.8.14
  commit and is 70 commits behind the tag (note:
  `packages/hashline` was removed there, so the TypeScript 18.1.5
  sources remain the hashline authority). Pure in-tree
  `crates/pi-agent` algorithms are a secondary reference only.
- **Option B stands:** port clean sources + tests into `edit_core`,
  adapting only our port. The `omp-edit` crate dependency remains
  **rejected** (see §2.1–2.2 rationale, unchanged).
- **Full port, not partial:** port all hashline edge cases/logic
  from OMP TS — leading-input payload BOM strip (body-row BOM stays
  literal), body-row `stripHashlinePrefixes` single-pass semantics,
  shallow/lenient parser behavior, the 40-line/512-column seen-line
  guard, block ops, recovery remap, clipboard (named registers
  persist per session), stale-tag diagnostics, and upstream test
  vectors.
  The self-written v1 `PUT >0` behavior is **not** preserved (it
  does not exist in OMP TS; use the `<1` head per TS). Donor
  divergences in the `edit_variants` fuzzy/parser/CAS port must be
  **closed**, not kept as silent gaps.
- **Block ops use real `pi-ast`:** the user approved adding the
  `pi-ast` workspace dependency to `aragent-engine` (pure MIT crate
  already in this repo; no legacy runtime dependencies) instead of
  stubbing or fail-closing block resolution. `block.rs` uses the
  real `pi_ast::block::block_range_at`; port the full block
  behavior.
- **Seen-line guard wiring is PR 2.5.** Until the snapshot-store
  read-side wiring lands, `enforce_seen_lines=true` returns an
  explicit error (fail closed) — no silent degradation.

**Upstream refresh 2026-12-27 (fresh OMP TS):** official
`can1357/oh-my-pi` `main` moved to
`a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` (2026-12-27; latest
release remains `v19.8.14`, `packages/coding-agent` version
`19.8.14`. `@oh-my-pi/hashline` npm `latest` remains `18.1.5`).
Fresh checkout: `~/tmp/omp-ts-upstream` (`FETCH_HEAD`
`a5437f9f…`). Diff `v19.8.14 (b5d5c078…)..a5437f9f` changes only
`crates/edit/src/modes/sloppy/apply.rs` + `crates/edit/tests/sloppy.rs`
inside edit, and all `crates/edit/src/modes/hashline/**` files are
byte-identical; `packages/hashline` remains absent from the Rust
monorepo. Therefore no new hashline logic exists to port from the
refresh; porting/review remains anchored to TS 18.1.5 + official
19.8.14 Rust reference. Upstream `~/omp-work` remote-tracking ref
update was rejected (non-fast-forward fork branch); use
`~/tmp/omp-ts-upstream` as the fresh upstream source instead.

**Implementation status (2026-12-27): full port committed in main
(`b2937a95`), post-review correctness fixes committed and pushed
(`5becb880`, `571bae1a`); PR 2.4 tails landed locally in
`cb93ba5d..665ef4ecee` (ROW_CAP=80/wide-unverified guards
`mod.rs:220-251,310-320`, `numbers_count_up_by_one` write-strip gate
`mod.rs:159-196`, metadata alignment `parser.rs:1065-1132`, landing-shift
divergence comment `apply.rs:293-308` in `8c16c924`); PR 2.4 final
review and exact-SHA CI pending, no run-id recorded.** The
previously committed self-written v1 hashline is superseded by the
full donor port. Current state:

- `crates/aragent-engine/src/edit_core/hashline.rs` (self-written
  v1, 807 lines) was replaced by the ported module directory
  `crates/aragent-engine/src/edit_core/hashline/` (11 files:
  `mod.rs`, `apply.rs`, `block.rs`, `budget.rs`, `clipboard.rs`,
  `hash.rs`, `mismatch.rs`, `parser.rs`, `recovery.rs`,
  `snapshot.rs`, `syntax.rs`) plus `fixtures/parity.json` and a
  parity harness. Attribution headers and the
  `THIRD-PARTY-NOTICES.txt` entry are present.
- `crates/aragent-engine/Cargo.toml` adds the approved
  `pi-ast` workspace dependency with `default-features = false,
  features = ["core-grammars"]`; `block.rs` resolves block ranges
  through `pi_ast::block::block_range_at` (no stub/fail-closed block
  path); unavailable compiled-out languages degrade via the donor
  unresolved path without panic.
- Ported coverage includes: leading-input payload BOM strip
  (authored body-row BOM preserved literally); single-pass body-row
  prefix stripping (no second `strip_payload_rows` pass); upstream
  read-truncation/range-elision/single-line metadata handling
  (including numbered `N: …`/`N| …` elision rows) in parsing and
  write-display prefix stripping; bracket read-elision banners not
  parsed as headers; `PUT >0` rejected (`PUT <1` is the head form);
  40-line/512-column seen-line guard tests with
  `enforce_seen_lines=true` fail-closed until PR 2.5; recovery remap,
  duplicate/context conflict checks; stale block anchors resolved
  against the stored snapshot before remapping onto live text; stale
  head/tail inserts applied with `HEADTAIL_DRIFT_WARNING` (position-
  stable, matching TS 18.1.5 even without a matching snapshot);
  cancellation propagated (not swallowed as stale) from recovery and
  boundary-landing trials;
  clipboard named registers persisting per session (committed only
  after successful `VirtualWorkspace::commit`, anonymous
  batch-local, warnings surfaced); stale-tag diagnostics with real
  store recognition; NUL rejection; boundary-echo repair and
  keep-plan; landing-shift warnings.
- Parity fixtures: `hashline/fixtures/parity.json` (≈8.7 KB,
  **33 cases**, compact engine schema) covers core contracts,
  leniency, clipboard, landing-shift, block, boundary-repair, and
  file-ops (REM/MV). Harness
  `upstream_parity_fixtures_pass` runs the full prepare pipeline
  and asserts ≥30 cases ran. `normalize_to_lf` and
  `strip_hashline_prefixes` have dedicated function tests; `hash.rs`
  tests cover CRLF/CR/LF/empty/trailing newline. Skipped with
  rationale in the fixture header: host-level APIs absent from our
  engine (`parity_diff_preview`, `parity_edit_streaming_preview`,
  `parity_format_v2`, `parity_streaming_matcher_paths`,
  `parity_hashline_loop_guard`, `parity_coding_agent_hashline`),
  Lua/Go grammar landing/boundary cases (not in `core-grammars`),
  and snapshot/seen-guard/recovery JSON cases covered by direct unit
  tests instead.
- `edit_variants` upstream refresh (WateryPony, same worktree):
  `text.rs` JS whitespace helpers + full `adjust_indentation` and
  `IndentProfile` (tab↔space conversion), narrowed `normalize_for_fuzzy`
  char folding, dropped-class additions in `normalize_unicode`;
  `patch.rs` rewritten to upstream `compute_apply_patch_replacements`
  (complete-line passes only: exact → JS trim-end → JS trim →
  unicode; sequential context anchors; line hints `@@ -a,b +c,d @@`,
  `@@ line N`, `@@ top of file`; empty-match EOF preference; full
  `adjust_lines_indentation`; deleted donor fuzzy seek machinery);
  parser supports header-less implicit hunks, leading unified
  file-header drop, nested `@@` folding, `...`/`…` elision rows,
  EOF marker tolerance, path-noise strip, metadata rows between
  hunks; `replace.rs` JS-trim parity. Upstream 19.8.14/main
  edit-variant sources are byte-identical for `text.rs`, `fuzzy.rs`,
  `modes/{replace,patch,apply_patch}.rs`; the only post-19.8.14 edit
  change is `sloppy` multi-line retry, which remains excluded
  (approved no-sloppy decision). Explicit divergences kept: no
  `sloppy`, no patch wire-mode/fuzzy fallback variants (our modes
  are Replace/ApplyPatch/Hashline), no NFC normalization (would add
  `unicode-normalization`), short placement error text, unprefixed
  junk rows rejected inside hunks, metadata rows dropped between
  hunks but not mid-hunk.
- Reviews: independent edit-variants reviewer APPROVE for the earlier
  fuzzy/parser/CAS delta. Fresh reviewer `RevHashlineFresh` returned
  **CHANGES** on the full hashline port; all seven findings are
  addressed in commits `5becb880` / `571bae1a` (pushed) with targeted
  tests:
  1. body-row payload BOM no longer stripped at parse time
     (leading-input header BOM remains consumed);
  2. `is_literal_value` now mirrors the upstream ASCII regex
     (no `f64` acceptance of `1e3`, `.5`, `1.`, `NaN`, `inf`);
  3. read metadata detection expanded to upstream truncation,
     range-elision, single-elision and numbered `N: …`/`N| …` rows;
  4. write-display prefix stripping ignores/drops read metadata rows;
  5. block anchors resolve against snapshot text when the tag is
     stale, then recovery remaps `block_start`/anchors to live text;
  6. stale head/tail drift applies on live text with
     `HEADTAIL_DRIFT_WARNING` even without a matching snapshot
     (position-stable, matching TS 18.1.5), while anchor-scoped
     stale edits still fail/remap;
  7. recovery and landing-trial cancellation now propagates
     `APPLY_CANCELLED`/`Cancelled` instead of degrading to a stale
     conflict.
  Added targeted unit tests for literal/metadata predicates, BOM
  row preservation, metadata prefix stripping, stale block recovery,
  head/tail drift warning/unknown-tag conflict, and recovery
  cancellation (`stale_recovery_propagates_cancellation` now calls
  `recovery::try_recover` directly with a pre-cancelled token).
  Fresh reviewer `RevHashlineFixes` returned **APPROVE-WITH-NITS**
  after static verification of all seven fixes; the false-positive
  cancellation-test nit was fixed. Residual known gaps: landing-trial
  cancellation has no dedicated test, and `repair_boundary_variants`
  still passes `None` to `materialize` (`apply.rs:1411,1422`).
  No cargo/gradle builds run locally; only nightly rustfmt parse
  checks, `git diff --check`, JSON fixture validation and docs lint.
  CI on `571bae1a` is tracked in the plan; PR 2.4 exact-SHA CI is
  pending (run-id not recorded).

## 1. Local slices and provenance

| Slice | Path | Provenance | Version markers |
|---|---|---|---|
| OMP TS hashline **18.1.5** (primary authority) | `~/tmp/omp-ts-hashline-18.1.5/package/src` | `@oh-my-pi/hashline` 18.1.5 sources fetched locally | `package.json`: `@oh-my-pi/hashline`, `version = "18.1.5"` |
| OMP TS test suite | `~/omp-work/packages/hashline/test/` | upstream hashline tests (e.g. `boundary-repair`, `recovery-session-chain`, `landing-shift`, `leniency`, `clipboard`, `block`) | suite paired with the TS sources above |
| OMP 19.8.14 (Rust-rewrite reference) | `~/tmp/omp-ts-19.8.14` | official tag `v19.8.14` commit `b5d5c0788df0edc83b960a1765eae2158de9b53e` (`3766207235…` is an earlier catalog-PR merge, not the tag) | `packages/hashline` removed in this rewrite; reference only, not the TS authority |
| OMP fresh upstream TS main (refresh) | `~/tmp/omp-ts-upstream` | official `can1357/oh-my-pi` `main` = `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` (2026-12-27) | `packages/coding-agent` 19.8.14; `hashline/**` identical to 19.8.14; only sloppy changed |
| omp2-blyzer (cross-check only) | `~/tmp/omp2-blyzer/crates/edit/` (`omp-edit`) | `blyzer/oh-my-pi`, branch `omp2` = `c2ebfb06edba75fdf42a744e1c8f903519789072` | workspace pins `omp-edit 2.0.0`; MIT with all three holders (Mario Zechner, Can Bölük, Stencil Labs) |
| omp2-src (historical) | `~/tmp/omp2-src/crates/edit/` (`omp-edit`) | `can1357/oh-my-pi`, branch `omp2` = `2f92f3b5aa2035d21c9f016f9ff6350795e5685a` | workspace `version = "0.1.0"`, MIT (Stencil Labs only in its `LICENSE` — incomplete, see §4) |
| omp-work / in-tree pi-agent (secondary) | `~/omp-work/crates/pi-agent/src/tools/hashline/` + `~/omp-work/packages/hashline/`; in-tree `crates/pi-agent/src/tools/hashline/` | Termux fork, branch `feat/rust-agent-termux-bionic` = `8cff3d483ccfa4255595e89eed3664e3761f5422` | TS `@oh-my-pi/hashline 18.0.9` (`packages/hashline/package.json`), Bun `>=1.3.14`, deps on pi-natives/pi-utils (N-API) |

**Correction (2026-12-27):** the earlier statement "the exact OMP
19.8.14 commit is absent locally" is superseded — the official
19.8.14 commit is available via `~/tmp/omp-ts-19.8.14` (Rust
rewrite; `packages/hashline` removed there). Neither `omp2` slice
is exactly 19.8.14, and neither is the hashline authority: logic is
verified against the fresh TS 18.1.5 sources, with `omp2-blyzer`
as a refinement cross-check only. There is no `crates/pi-edit` or
`crates/diff` in either `omp2` slice: diff is a module inside
`omp-edit` (`src/diff.rs`), hashline lives at
`src/modes/hashline/` (16 files). The older layout
(`crates/pi-agent/src/tools/hashline/*.rs`,
`packages/hashline/src/*.ts`) exists only in `~/omp-work` / in-tree.

## 2. Three-point comparison

### 2.1 Dependencies

`omp-edit` (identical `crates/edit/Cargo.toml` in both slices)
depends on three internal workspace crates, and that is where the
poison is:

- `omp-ast`: `ast-grep-core 0.39` + `tree-sitter` + **~55
  `tree-sitter-*` grammar crates**.
- `omp-walker`: `dashmap`, `globset`, `ignore`, `rayon`, `tracing`,
  `libc`.
- `omp-core`: `bytes`, `foldhash`, `futures-core`, `heapless`,
  `jiff`, `parking_lot`, `rand`, `schemars`, `serde`, `sha2`,
  `smallvec`, `strum`, `url`, `zeroize`, `tracing`, and more.

Everything else (`xxhash-rust 0.8`, `xutf`, `regex`, `parking_lot`,
`strum`, `serde`, `serde_json`, `thiserror`) is portable; no
Tokio/Bun/N-API in production deps. Actual usage of the three
internal crates is narrow — 5 files, 3 symbol families
(`omp_ast::block::{block_range_at, enclosing_block_boundaries}`,
`omp_ast::summary::summarize_code`,
`omp_walker::{CompiledWalkGlob, WalkRequest}` for suffix recovery,
`omp_core::{FastHashSet, Str, StrMut, fast_hash64}`): ~95% of the
transitive closure is unused surface. Our engine today
(`async-trait`, `base64`, `serde(_json)`, `similar`, `tokio`,
`uuid`, `xxhash-rust`) is portable, with no tree-sitter.

**Approved exception for block ops (2026-12-27):** instead of
pulling `omp-ast` in through `omp-edit`, the user approved adding
the in-repo `pi-ast` workspace crate (`crates/pi-ast`, pure MIT,
already a workspace member, no legacy runtime dependencies) as an
`aragent-engine` dependency, so `block.rs` can call the real
`pi_ast::block::block_range_at` and port full block behavior. This
does not reopen Option A: the `omp-edit` crate itself (with its
`omp-walker`/`omp-core` closure and sync seams) remains rejected.

**`pi-ast` feature model (user decision 2026-12-27: document
`core`, account for `full`):**
- `aragent-engine` depends on
  `pi-ast = { path = "../pi-ast", default-features = false, features = ["core-grammars"] }`
  — the same 12-language core set as `pi-agent` (bash, c, cpp, go,
  js, json, md, python, rust, toml, ts, yaml). Do **not** enable
  `full-grammars` by default in the portable engine.
- `aragent-android` already enables `android-grammars` (core +
  Kotlin + Java = 14 languages); Cargo feature unification gives the
  APK those 14 languages without pulling the remaining ~40 grammar
  crates.
- `arag` (desktop) keeps `full-grammars` as an explicit opt-in
  feature; enabling all languages on Android/APK is a separate
  explicit decision, not a side effect of adding block ops.
- Compiled-out language variants remain valid `SupportLang` values:
  `block_span`/`syntax` guard `SupportLang::is_available()` and
  degrade via the donor unresolved path (no panic).

### 2.2 Adaptation volume and seam mismatch

OMP seam: sync `trait FileSource` (read-through cache keyed
`(path, mtime, len)`, absolute `PathBuf`s, unique-suffix recovery,
autogenerated guard, notebook projection) + pure `ModeEngine` over
`FileSource` + `EditStore`, writes via host `EditWriter` callback.
Our seam: async `trait Workspace` over workspace-relative `&str`
paths, `read_whole → BoundedFile::{Whole, TooLarge}` (4 MiB cap),
`CancelSignal` racing, `VirtualWorkspace` prepare-all staging.

- **Option A** (depend on / vendor `omp-edit` as-is): stub the three
  internal-crate usages (~300–500 LOC) or accept ~55 tree-sitter
  grammars; bridge sync `FileSource` → async `Workspace`
  (~150–300 LOC preload adapter, losing mtime-cache semantics);
  bridge `EditWriter`/session → `VirtualWorkspace::commit`
  (~200 LOC); delete or stub notebook, walker-glob path policy,
  `sloppy` mode, and streaming preview (~40% of the crate). Net:
  **~1–1.5k LOC of adapter + seam rewrites**, permanent
  build/APK weight, a second file-access convention, and an
  ambiguous version pin (0.1.0 vs 2.0.0 across slices).
- **Option B** (port clean sources into `edit_core`): **~2.5–4k LOC
  ported** — body-prefix stripping (~130 LOC), seen-line guard +
  snapshot-store seen tracking (~150 LOC, gated on PR 2.5),
  recovery remap (377-line donor file; needs a diff line-runs
  helper — we have `similar`), clipboard (~200 LOC), and block ops
  via the approved `pi-ast` dependency (real
  `pi_ast::block::block_range_at`, no stub). *(Revised 2026-12-27:
  full port scope, not "only what v1 lacks".)*

### 2.3 Lost edge cases in our self-written variant

Our `edit_core/hashline.rs` (807 lines) is deliberately v1. Gaps vs
the OMP slices:

| Edge case | Ours (self-written v1) | OMP slices |
|---|---|---|
| xxh32 + BOM tag | Present and algorithm-identical (`xxh32(normalize, 0) & 0xFFFF`, per-line `[ \t\r]` trim, LF; BOM stripped from file content, restored on re-encode). Partial gap: OMP also strips `\uFEFF` from the patch payload; ours does not. | Same hashing (`store.rs`, `text.rs`); payload-BOM strip in `modes/hashline/input.rs` |
| `stripHashlinePrefixes` | Partial: uniform/header strip exists, wired only into WriteTool content — not applied to hashline PUT body rows. | Applied at parse time to every body (`prefixes.rs`), plus `+\d+:` form and read-elision metadata handling |
| Seen-line guard | Missing: `enforce_seen_lines` fails closed with `Unavailable`, deferred to the PR 2.5 snapshot store. No seen provenance. | 40-line reveal cap / 512-column truncation (`SEEN_LINE_REVEAL_CAP=40`, `SEEN_LINE_REVEAL_MAX_COLUMNS=512`); unseen lines revealed truncated at 512 cols, seen recorded only when untruncated |
| Block ops (`N*`, `>N*`, cut/paste after block) | Explicitly rejected (deferred: no tree-sitter resolver in engine). | `block.rs` (330 lines): tree-sitter block-range resolution, 512-entry cache, landing-shift warnings |
| 3-way / stale-snapshot recovery | Strict tag reject, no remap. | Snapshot→current remap via diff line-runs + duplicated-line context validation, `RecoveryChain::{External, Session}`; bails on conflict/no-change. (Snapshot remap + reapply, not a classic 3-way merge.) |
| Clipboard registers (`@name`) | Rejected. | `clipboard.rs` + store clipboard |

Also missing: boundary repair / landing-shift correction. Not
ported (YAGNI): `sloppy` mode, streaming preview, notebook
projection, suffix recovery — `replace`/`patch`/`apply_patch`
parity is covered instead.

**2026-12-27 port scope (all of the above gaps are in scope):**
payload BOM strip; body-row `stripHashlinePrefixes` single-pass
semantics at parse time; shallow/lenient parser behavior;
40-line/512-column seen-line guard; block ops with full behavior
via real `pi_ast::block::block_range_at` (approved `pi-ast`
dependency, no stub/fail-close); recovery remap; clipboard with
named registers persisting per session; stale-tag diagnostics;
upstream test vectors. Accepted parity details (user review
2026-12-27):

- **Clipboard = OMP TS semantics exactly:** named `@name` registers
  persist across edit batches per session (engine-owned); the
  anonymous `lines` register is batch-local and resets each call;
  transactional working copy (`fork`) commits only named registers
  on success; `CUT` captures original lines before deletes; empty
  named gap paste warns and pastes nothing, empty named span paste
  throws (never deletes the range), empty anonymous paste throws;
  multiple pending anonymous `CUT`s before an unlabeled paste is an
  ambiguous error; register names are 1–64 chars `[A-Za-z0-9_-]`;
  colon on register `PUT` is rejected; block `CUT`/`PUT` via `N*`
  uses the block resolver; warnings are surfaced, not dropped.
  App-level lifecycle: `session.rewind` resets this session state
  alongside `ast_pending`/`todo_phases` (OMP TS does not define
  rewind).
- **Landing shift = full TS parity, warnings surfaced:** port both
  `repairReplacementIndentation` (restore uniformly omitted base
  indent only with structural evidence; warning
  `REPLACEMENT_INDENT_AUTO_SHIFT_WARNING`) and
  `repairAfterInsertLandings`: outward after-insert shift across
  structural closers, inward shift for block-lowered inserts,
  opener-escape via syntax probe using the approved `pi-ast`
  dependency, respect `targetedLines`, comparable indentation only,
  pure-closer bodies depth-neutral, tabs/spaces incomparable (no
  shift), blank lines looked past, one warning per shifted hunk.
  Do not keep a silent pure-text subset that drops warnings; apply
  warnings must reach tool output/details.
- **`PUT >0` is removed.** OMP TS line numbers are 1-based and
  `scanLineNumber` requires first digit `1–9`; head is explicitly
  `PUT <1:` mapped to `{ kind: "bof" }` (works for empty files),
  tail is `PUT >$:`. `PUT >0:` is self-written v1 behavior with no
  OMP equivalent: reject it with the donor parser error, keep a
  rejection test, and remove the v1 test.
- **`edit_variants` divergences are closed.** The fuzzy/parser/CAS
  port takes all donor logic; known divergences from the donor are
  fixed to parity, not kept as silent gaps.

## 3. Decision: A vs B

**Option B chosen (confirmed and extended 2026-12-27).** Option A
saves only ~1–2k LOC over B, paid for with ~55 tree-sitter grammar
crates + `ast-grep-core` in the portable engine (for
`block_range_at` + `summarize_code` only), a sync→async
`FileSource` bridge and an `EditWriter→VirtualWorkspace` bridge,
and permanent APK/build weight on Termux/Android. B ports the
clean hashline sources + tests into `edit_core` behind our
existing `Workspace`/`BoundedFile`/`VirtualWorkspace` seam, with
no speculative streaming/notebook/sloppy surface. Leaving the
self-written variant as-is is not justified: the seen-line guard,
recovery remap, and body-prefix stripping are correctness features
models are trained on, and we currently fail closed or reject.

Port scope (2026-12-27): the **full** hashline logic listed in
§2.3 — not only what v1 lacks. Suggested order: (1) payload-BOM
strip + body-row prefix stripping (single-pass) + `<1` head
(removing v1 `PUT >0`); (2) block ops via the approved `pi-ast`
dependency (`pi_ast::block::block_range_at`); (3) recovery remap
and clipboard (named registers persist per session); (4)
snapshot-store seen-lines + 512-column reveal guard wiring with
PR 2.5. Writing from scratch remains allowed only with no donor
or proven incompatibility **and** explicit user agreement before
coding starts (Reuse-First Gate, permanent for Waves 2–4,
subsystems >150 LOC).

## 4. Ported sources, test vectors, license

**Donor authority (2026-12-27):** the fresh OMP TypeScript
`@oh-my-pi/hashline` **18.1.5** sources at
`~/tmp/omp-ts-hashline-18.1.5/package/src` (e.g. `apply.ts`,
`block.ts`, `clipboard.ts`, `input.ts`, `prefixes`/`messages`
handling) plus the upstream test suite in
`~/omp-work/packages/hashline/test/`. Verify logic against these
sources. `~/tmp/omp2-blyzer` (`c2ebfb06`) is a refinement
cross-check only; `~/tmp/omp-ts-19.8.14` (official tag `v19.8.14`
commit `b5d5c078…`) is a Rust-rewrite reference (`packages/hashline`
removed there). Pure in-tree `crates/pi-agent` hashline algorithms
are a secondary reference; the earlier choice of in-tree
`crates/pi-agent/src/tools/hashline/` as primary donor is
superseded. `crates/pi-agent` remains frozen: never edited, and
never an `aragent-engine` dependency — only our port in
`edit_core` is adapted. (Separately, the approved `pi-ast`
workspace dependency for block ops is added to `aragent-engine`;
see §2.1.)

**Reusable test vectors (port/adapt, do not reinvent):**

- TS originals, `~/omp-work/packages/hashline/test/`:
  `boundary-repair.test.ts`, `patcher.test.ts`,
  `recovery-session-chain.test.ts`, `landing-shift.test.ts`,
  `leniency.test.ts`, `clipboard.test.ts`, `block.test.ts`,
  `core-contracts.test.ts`, `snapshots.test.ts`. The
  recovery/block/landing-shift vectors have no Rust-side
  equivalent yet and are the highest-value ports.
- Rust cross-check, `crates/edit/tests/{hashline_apply,
  hashline_parity, hashline_parse, hashline_patcher,
  apply_patch_parity, replace_parity}.rs` + fixtures under
  `crates/edit/tests/fixtures/apply_patch/`, and the xxh32 vector
  test `file_hash_matches_typescript`. Ported/adapted parity
  fixtures now live in `crates/aragent-engine/src/edit_core/
  hashline/fixtures/parity.json` (33 cases; see §6).

**License / attribution.** Use the three-holder MIT text already
carried by the root `LICENSE` — Copyright (c) 2025 Mario Zechner,
Copyright (c) 2025-2026 Can Bölük, Copyright (c) 2026 Stencil Labs,
Inc. (corroborated by the blyzer slice; the src slice's
Stencil-only `LICENSE` is incomplete for hashline-originated code
and must not be relied on). Steps: per-file attribution headers in
ported `edit_core` files ("Portions derived from oh-my-pi hashline
(MIT)…"), and an explicit in-tree attribution entry for ported
hashline in `THIRD-PARTY-NOTICES.txt` with the port. Error-string
parity with upstream is intentional (model training), not a
license issue.

## 5. Deferred wiring

- **Snapshot store / read-side → PR 2.5.** Read-side `[path#TAG]`
  output and seen-lines population are not part of the port;
  `enforce_seen_lines` stays fail-closed (`Unavailable`) until the
  store exists, then gains the 40-line/512-column reveal guard.
  Until PR 2.5 wiring, `enforce_seen_lines=true` returns an
  explicit error (fail closed) — no silent degradation.
- **Block ops are no longer deferred** (supersedes the earlier
  stubbed/rejected wording): the user approved the `pi-ast`
  workspace dependency for `aragent-engine`; `block.rs` uses the
  real `pi_ast::block::block_range_at` with full block behavior —
  no stub, no fail-closed block resolution.
- **Apply warnings:** clipboard gap-paste warnings, replacement
  indent restore, landing-shift warnings, and boundary-repair
  warnings are part of the port and must be surfaced in apply
  results/tool details — not silently dropped. The worktree stores
  and exposes them (malformed/adapted boundary cases included);
  final verification is pending review/CI.
- **Not ported:** streaming preview, notebook projection, `sloppy`
  mode, suffix/autogenerated walker recovery.

## 6. Implementation status

**Landed and pushed in `b2937a95` / `5becb880` / `571bae1a`;
post-review fixes committed and pushed; PR 2.4 tails landed locally
in `cb93ba5d..665ef4ecee`, PR 2.4 final re-review and exact-SHA CI
pending (2026-12-27).** The full donor port into `edit_core` (including the
approved `pi-ast` dependency with the `core-grammars` feature model
documented in §2.1, full TS clipboard/landing-shift parity with
warnings surfaced, removal of v1 `PUT >0` in favor of the `<1` head,
`edit_variants` donor parity, and the fail-closed seen-line error
until PR 2.5) is committed. The edit-variants fuzzy/parser/CAS delta
(including `splice_lines` EOL fix, patch parser loop/marker/indent
fixes, no-op guards) has an independent reviewer APPROVE.
`RevHashlineFresh` returned CHANGES on the full hashline port; all
seven findings (BOM row preservation, literal regex parity, read
metadata notices, write-strip metadata filtering, block-in-snapshot
resolution, head/tail drift warning, cancellation propagation) are
addressed in commits `5becb880` / `571bae1a` with targeted tests;
fresh reviewer `RevHashlineFixes` returned **APPROVE-WITH-NITS** and
the cancellation-test nit was fixed. Head/tail drift follows the TS
18.1.5 donor: position-stable inserts apply with
`HEADTAIL_DRIFT_WARNING` even without a matching stored snapshot (the
fresh Rust upstream's extra `stored.is_none()` rejection is not
adopted); the fresh-Rust empty-edit/`REM` stale safety guard is kept
as a documented divergence. Known residual gaps: no dedicated
landing-trial cancellation test; `repair_boundary_variants` passes
`None` to `materialize`. No cargo/gradle builds were run locally; CI
confirms compilation and tests.

PR 2.4 tail paragraph: `SEEN_LINE_REVEAL_ROW_CAP=80` (`mod.rs:223`) and
wide/snapshotless guards (`mod.rs:227-251,310-320`; columns-not-bytes per
`b3455195`), `numbers_count_up_by_one` write-strip gate
(`mod.rs:159-196`), read-metadata alignment (`parser.rs:1065-1132`), and
the landing-shift divergence comment (`apply.rs:293-308`, `8c16c924`)
closed the remaining local tails. Residual gap carried forward
unchanged: landing-trial cancellation still has no dedicated test
(recovery cancellation itself is exercised directly since `3aabf321`).
