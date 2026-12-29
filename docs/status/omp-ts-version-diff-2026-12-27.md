---
title: "OMP TS/Rust version diff vs rust-agent port (2026-12-27)"
kind: status
status: historical
date: 2026-12-27
updated: 2026-12-27
domain: core
---

# OMP TS/Rust version diff vs rust-agent port — scout report
> Imported 2026-12-27 from `~/tmp/scout-omp-ts-version-diff-2026-12-27.md` (read-only scout report; no repo files were modified by the scout). Verified SHA facts: official OMP `v19.8.14` = `b5d5c0788df0edc83b960a1765eae2158de9b53e`; upstream `main` = `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5`; TS `@oh-my-pi/hashline` frozen at **18.1.5** (§1–§2). `3766207235…` is a different catalog-PR merge commit, not the tag.
> **Errata (PR 2.4, 2026-12-27):** §2 table rows below are superseded where
> noted: `numbers_count_up_by_one` gate confirmed in ours
> (`hashline/mod.rs:159-175,196`); read-metadata now aligned
> (`parser.rs:1065-1132`, incl. `N-M: ...`, "More lines in…", oversized
> notice); landing-shift/boundary authority documented in code
> (`apply.rs:293-308`); `SEEN_LINE_REVEAL_ROW_CAP=80` + wide/unverified
> path implemented (`mod.rs:220-251,310-320`).


**Method note:** read-only scout report (no repo files modified, no builds run). Every claim below was double-verified (two independent anchors unless marked `[INFERENCE]`).

**Key correction to assignment premises:** `~/tmp/omp-ts-upstream` and `~/tmp/omp-ts-19.8.14` **do exist but are bare partial clones** — `.git/config` shows `partialclonefilter = blob:none`, `.git/packed-refs` = `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5 refs/remotes/origin/main` (resp. `b5d5c078… refs/tags/v19.8.14`), and there is no checked-out worktree (`crates/…` → not found). All upstream content below was read at those exact SHAs via `raw.githubusercontent.com/can1357/oh-my-pi/<sha>/…` and `api.github.com/repos/can1357/oh-my-pi/contents/…`, including blob-SHA comparisons.

---

## 1. TS hashline 18.0.9 → 18.1.5: **zero substantive changes**

Sources: `~/omp-work/packages/hashline/src` (18.0.9) vs `~/tmp/omp-ts-hashline-18.1.5/package/src` (18.1.5).

| Check | Result |
|---|---|
| Directory listing byte sizes, all 22 files (`apply.ts` 52.2KB … `types.ts` 8.1KB) | **Identical sizes in both trees** |
| Grep anchors (same line numbers both trees) | `apply.ts:897` landing-correction header, `:990/:999/:1003` landing slide, `:1042` opener-escape; `parser.ts:36` `MAX_EXPANDED_RANGE_LINES = 100_000`; `patcher.ts:56` `SEEN_LINE_REVEAL_CAP = 40`, `:629` reveal count; `messages.ts:449-471` landing/opener warnings; `block.ts:131/200/229` |
| `CHANGELOG.md` | Identical to line 523; latest entry `[18.0.4] - 2026-08-24` (“line-ending normalization performance”), **no 18.1.x entry** |
| `package.json` (only real diff) | **Non-code:** `version 18.0.9→18.1.5`; deps `catalog:` → pinned `18.1.5`; scripts `biome` → `oxlint`/`oxfmt`; `types: ./src/index.ts` → `./dist/types/index.d.ts`; `files` adds `dist/types`, `LICENSE`, `THIRD-PARTY-NOTICES.txt`; formatting (tabs, 2-space indent) |

**Classification: no logic changes, no formatting changes in `src/`; only release-metadata/tooling changes in `package.json`.**

- **Tests affected:** none. The 18.1.5 tarball ships no `test/` (`files` = `src`, `README`, `CHANGELOG`, `LICENSE`, `dist/types`). `~/omp-work/packages/hashline/test/` (12 files: `block` 20.2KB, `boundary-repair` 50.9KB, `clipboard`, `core-contracts`, `diff-preview`, `file-ops`, `format-v2`, `landing-shift` 13.3KB, `leniency`, `patcher` 22.7KB, `recovery-session-chain`, `snapshots`) therefore still covers the current TS logic exactly, since `src/` is unchanged. Spot-verified `landing-shift.test.ts:28-326` (after-insert outward shift, block inward shift, opener-escape/“stdout_policy incident”, syntax-probe abandonment).
- **Newer TS upstream? No.** npm registry `GET https://registry.npmjs.org/@oh-my-pi%2Fhashline/latest` → `"version": "18.1.5"`, tarball `hashline-18.1.5.tgz`, integrity `sha512-OQlhV9kf…`. In git, `packages/hashline` no longer exists upstream: `GET …/contents/packages/hashline?ref=a5437f9f…` → **HTTP 404**. The TS package line is frozen at 18.1.5; development continued only as the Rust rewrite in `crates/edit`.

## 2. Official Rust hashline: v19.8.14 vs upstream main — **hashline identical; only `sloppy/apply.rs` changed**

**SHA correction:** tag `v19.8.14` = commit `b5d5c0788df0edc83b960a1765eae2158de9b53e` (“chore: bump version to 19.8.14”, parent `11fa1019…`, verified via compare API). The assignment's `3766207235cf…` is a different commit (2026-12-25 catalog PR #24243 merge, parents `c489da06…`/`4639cc09…`) — not the tag commit.

Blob-SHA comparison (`contents/crates/edit/src/modes/hashline?ref=…` at both refs):

- **All 16 files identical:** `apply.rs 2304a8c3`, `block.rs a8722503`, `clipboard.rs 7b82f249`, `format.rs 501dbf7c`, `input.rs 69f2fbe9`, `messages.rs 97d35762`, `mismatch.rs bbdba4c8`, `mod.rs 9799f998`, `parser.rs cf4c6860` (27,940 B), `patcher.rs a1b16555` (77,526 B), `prefixes.rs 9cf49b24` (7,697 B), `preview.rs 60be6572`, `recovery.rs 45712afa` (23,127 B), `syntax.rs c39857d1`, `tokenizer.rs 8d3342b9`, `types.rs 3772dcef`.
- Also identical: `modes/{apply_patch 7e1d70a6, patch de8030ca, replace 1d64bd6d, mod 487b622c}.rs`, `src/text.rs c6490bb8` (14,143 B), `src/fuzzy.rs 7aeb189f` (55,975 B).
- **Only change:** `modes/sloppy/apply.rs` `001ddf1f` (69,317 B) → `4da666d7` (72,201 B), from two commits whose parent chain starts at the tag: `a68762c1` “fix(edit): stop sloppy retries from shortening multi-line finds” (parent = `b5d5c078…`) and `17edf82b` “fix(edit): suggested a correct multi-line retry (#24199)” — per-line find matching retained in the retry; without one clear run, nearest-text only. (Commits API: `…/commits?path=crates/edit/src/modes/sloppy/apply.rs&sha=a5437f9f…`.)

### TS 18.1.5 (≡18.0.9) vs official Rust — divergences relevant to our port

Our port: `crates/aragent-engine/src/edit_core/hashline/{mod,parser,apply,clipboard,block,recovery,syntax,snapshot,hash,mismatch,budget}.rs`.

| Area | TS 18.1.5 | Official Rust (v19.8.14 ≡ main) | Ours | Verdict |
|---|---|---|---|---|
| **Parser prefix strip (single-pass)** | `parser.ts:620-638` `#stripBarePrefixesIfUniform` — all-bare gate + literal-value guard + **one** `stripOneLeadingHashlinePrefix` | `parser.rs:866-889` `strip_uniform_bare_prefixes` — same algorithm (`literal_value`, `strip_one_leading_hashline_prefix`) | `parser.rs:940-961` `strip_uniform_prefixes` + `strip_one_leading_prefix` (:908) | ✅ Equivalent |
| **Write-content prefixes** | `prefixes.ts` regexes + loop `stripLeadingHashlinePrefixes` | `prefixes.rs` (no regex): `split_line_prefix`, loop `strip_leading_hashline_prefixes`, **`numbers_count_up_by_one` gate** in `strip_hashline_prefixes`, `is_numbered_file_header` | `mod.rs` `strip_write_display_prefixes`/`strip_uniform_display_prefixes` | ⚠️ Verify the count-up gate exists in ours (not confirmed) |
| **Read-elision / bracket banners** | `prefixes.ts:14-19` `READ_TRUNCATION_NOTICE_RE` (Showing lines N-M of M / N more lines / `…Nln elided; re-read…`), range `N-M:` with `…` **or** `...`, single `…`/`...` | `prefixes.rs:54-85` `is_read_truncation_notice` (Showing… / More lines in… / `…ln elided;`+re-read / oversized `Line … exceeds … limit.`), `is_read_range_elision` accepts `...`, leading-zero rejection | `parser.rs:965-979` `is_read_metadata_line`: only `…`/`...` single, `"[Showing lines "` prefix, any `[…ln elided;`, `N-M:` **only if contains `…`** | ❌ **Narrower:** misses `N-M: ...` range elision, “More lines in…”, “N more lines…”, oversized-line notice; over-matches bare `[Showing lines ` prefix. (`omp2-blyzer` intermediate had `is_read_elision_banner` with both-halves-required rule — closer.) |
| **Clipboard named-register timing** | `clipboard.ts` fork per batch, `commitClipboard` per landed section | `store.rs Clipboard` + `patcher.rs` commit after landing | `mod.rs:351-416` `pending_named` handed back, applied only after workspace commit; test `mod.rs:1169` `named_registers_persist_across_calls_and_survive_failed_commits_unchanged` | ✅ Matches donor timing |
| **Boundary repair** | TS **repairs**: drops boundary echoes, splices syntax-essential variants, gated on parse proof (`apply.ts`, changelog 17.3.0) | Rust **never rewrites**: `apply.rs:1-6` “Body rows are applied verbatim… never rewrite a patch: each either lets it apply as written or rejects it”; `classify_echoes` (~:407) “Nothing is dropped” → `Ambiguity` rejections | `apply.rs:78-107` follows **TS**: `normalize_textual_boundary_echoes` drops rows, `repair_boundary_variants` splices when `parses_cleanly` | ⚠️ Intentional per decision doc (TS is authority, `docs/status/omp-hashline-reuse-decision.md`), but this is the largest TS↔Rust divergence — keep the authority decision explicit in code docs |
| **Landing shift** | TS shifts + warns (`apply.ts:897-1042`, opener-escape via syntax probe) | Rust rejects with fix messages (`after_insert_landing_message`, `block_insert_landing_message` in `messages.rs`) | `apply.rs:261-588` shifts + warns, opener-escape verified by `syntax::parses_cleanly` (:583) | ⚠️ Same class as above (TS behaviour) |
| **`PUT >0`** | Line numbers 1-based, first digit 1–9; head is `PUT <1:`; `>0` impossible | Same (`parser.rs` tokenizer/`scan`) | `parser.rs:464` “`<1` is head: position-stable and valid on empty files”; grep found no `>0` acceptance | ✅ Removed (rejection test existence **not verified** — check) |
| **Seen guard** | `patcher.ts:56` cap 40; 512-col reveal; record seen only when untruncated | `patcher.rs:28-32` adds `SEEN_LINE_REVEAL_ROW_CAP = 2*CAP` (80) with anchored context rows + wide/unverified-line messages | `mod.rs:228-330` cap 40/512, records seen only when untruncated, plain preview, fail-closed fallback | ⚠️ Missing ROW_CAP context/wide-line unverified path |

Also note: `omp2-src`/`omp2-blyzer` `prefixes.rs` (regex version, blyzer adds `is_read_elision_banner:36-46`) is **older than** official Rust `prefixes.rs` — do not port from omp2 for this file.

## 3. `edit_variants` audit (old donor → fresh upstream)

Donor: `~/omp-work/crates/pi-agent/src/tools/edit_variants/{text,replace,patch,apply_patch,fsops,paths,mode,sloppy,tests}.rs` (in-tree Rust port of the old pi-agent tools, pre-rewrite).
Ours: `crates/aragent-engine/src/edit_core/{mod,text,replace,patch,virtual}.rs` + `tools/apply_patch.rs` (27.4KB). **No sloppy module** (`edit_core/mod.rs:14-18`).

Upstream equivalents (all at `a5437f9f…` ≡ `v19.8.14` except sloppy):

| Donor | Upstream equivalent | Delta vs donor/ours |
|---|---|---|
| `text.rs` (11.0KB; `apply_indent_delta` only) | `crates/edit/src/text.rs` (14,143 B) | **New:** `build_indent_profile`, `convert_leading_tabs_to_spaces`, `maybe_convert_tab_indentation`, `compute_uniform_indent_delta`, full `adjust_indentation` (tab↔space rescaling). Ours explicitly diverges: `replace.rs:462` “`adjust_indentation` (MIT): no tab↔space rescaling”. **Adopt candidate.** |
| `replace.rs` (19.3KB, fuzzy inline) | `modes/replace.rs` (7,588 B, thin engine) + `src/fuzzy.rs` (55,975 B) | **New:** `SEQUENCE_FUZZY_THRESHOLD 0.92`, `CONTEXT_FUZZY_THRESHOLD 0.8`, `PARTIAL_MATCH_MIN_LENGTH 6` / `RATIO 0.3`, `CHARACTER_MATCH_THRESHOLD 0.92`; `SequenceMatchStrategy::{Exact,TrimTrailing,Trim,CommentPrefix,Unicode,Prefix,Substring,Fuzzy,FuzzyDominant,Character}`, `ContextMatchStrategy`, `seek_sequence`/`find_context_line`/`find_closest_sequence_match`. Donor/ours have only line-window fuzzy (0.95, dominant 0.97/0.08, fallback 0.8). **Adopt candidate (patch context-line placement).** |
| `patch.rs` (68.6KB) | `modes/patch.rs` (63,895 B) | `HunkVariantKind::{TrimCommon,DedupeShared,CollapseRepeated,SingleLine}`, `AMBIGUITY_HINT_WINDOW 200`, Codex `first_match` placement (`PatchInput.first_match`). Ours `patch.rs` (35.5KB) has donor thresholds (:287) + `apply_add_indent` (:606) — variant parity **not verified**. |
| `apply_patch.rs` (7.0KB) | `modes/apply_patch.rs` (21,173 B) + `diff_string::parse_apply_patch_hunks` | `strip_apply_patch_path_noise`, `envelope_paths` rule “indented header-shaped row inside an update is context, not a header”, notebook projection, `PathPolicy` autogenerated guard. Ours (27.4KB) already expanded beyond donor — verify the indented-header rule. |
| `fsops.rs`/`paths.rs`/`mode.rs` | `files.rs`/`path_policy.rs`/`engine.rs`/`store.rs` | Seam-level, intentionally not ported (our `VirtualWorkspace`/`Workspace` seam). No action. |
| `sloppy.rs` (161.8KB) | `modes/sloppy/{apply,parse,mod,types,update_patch}.rs` | **Only upstream change since v19.8.14** (multi-line retry fix above). Ours has no sloppy mode — adopting = new-module decision, previously rejected YAGNI. Report only. |

### External donors (report only, no code)

- `crates/pi-agent/src/tools/{read,find,glob,grep}`: in omp-work only `read.rs` (128.9KB) + `read_archive.rs`/`read_sqlite.rs` exist as files; find/glob/grep live in `search_query.rs`/`ast_grep.rs` + `pi-walker`. Upstream equivalents are in `crates/tools` + `crates/walker` (omp2-src layout) — no file-level diff performed.
- `pi-ast` → upstream `crates/ast` (`omp-ast`, Cargo 1,683 B): `default = ["wasm"]`, 17 linked grammars + `omp-vfs`/`omp-xfs` deps — a different feature/grammar model from our in-repo `pi-ast` (`core-grammars`/`android-grammars`/`full-grammars`, per `docs/status/omp-hashline-reuse-decision.md` §2.1). Affects `hashline/block.rs`+`syntax.rs` probe coverage only.
- `pi-shell` → `crates/shell` (+`shell-builtins`); `pi-walker` → `crates/walker`. No changes checked beyond existence.

## 4. Agent ownership & exact update tasks

| Agent | Area | Exact update |
|---|---|---|
| **PortHashlineOmp** (named at `docs/status/omp-hashline-reuse-decision.md:78`) | `edit_core/hashline/**` | 1) Widen `parser.rs:965` `is_read_metadata_line` to official Rust `prefixes.rs:54-85` set (`...` range elision, “More lines in…”, oversized notice; require re-read suffix for elided banners). 2) Verify/add `numbers_count_up_by_one` gate in `mod.rs` write-content stripping. 3) Seen-guard parity: `SEEN_LINE_REVEAL_ROW_CAP`/wide-unverified path (`mod.rs:258ff` vs upstream `patcher.rs:28-32`). 4) Confirm a `PUT >0` rejection test exists. 5) Document TS-repair-vs-Rust-reject authority choice at `apply.rs:78` (already TS-faithful; no code change unless authority flips). |
| **WateryPony / PortEditVariantsFuzzy** `[INFERENCE: name not found in repo docs — grep over repo found only PortHashlineOmp; ownership inferred from assignment]` | `edit_core/{text,replace,patch}.rs`, `tools/apply_patch.rs` | 1) Port `adjust_indentation` + tab-rescaling from upstream `crates/edit/src/text.rs` (remove `replace.rs:462` divergence note). 2) Port `fuzzy.rs` sequence/context strategies + thresholds into patch context-line placement. 3) Verify `HunkVariantKind` + `first_match` parity in `patch.rs`. 4) Verify indented-header rule in `tools/apply_patch.rs`. Sloppy multi-line retry: **only** if a sloppy-mode adoption decision is made (new module). |
| pi-ast/block owner `[INFERENCE]` | `hashline/{block,syntax}.rs`, `pi-ast` dep | Report-only: upstream `omp-ast` wasm model vs our core/android grammar sets; no change without explicit decision. |
| read/glob/grep/walker/shell owners `[INFERENCE]` | tools + `pi-walker`/`pi-shell` donors | Report-only: upstream equivalents exist in `crates/tools`/`crates/walker`/`crates/shell`; schedule a separate diff if wanted. |

## Exact commands/anchors used (reproduce without checking out the partial clones)

```text
# TS 18.0.9 vs 18.1.5: directory sizes + grep anchors (identical line numbers)
grep 'SEEN_LINE_REVEAL_CAP|MAX_EXPANDED|landing' ~/omp-work/packages/hashline/src ~/tmp/omp-ts-hashline-18.1.5/package/src
read ~/omp-work/packages/hashline/package.json   # 18.0.9, biome, catalog:
read ~/tmp/omp-ts-hashline-18.1.5/package/package.json  # 18.1.5, oxlint/oxfmt, dist/types
read https://registry.npmjs.org/@oh-my-pi%2Fhashline/latest   # → 18.1.5 (latest; nothing newer)

# Bare partial clones (why local paths don't resolve)
read ~/tmp/omp-ts-upstream/.git/packed-refs       # a5437f9f… origin/main
read ~/tmp/omp-ts-upstream/.git/config            # partialclonefilter = blob:none
read ~/tmp/omp-ts-19.8.14/.git/packed-refs        # b5d5c078… refs/tags/v19.8.14

# Rust v19.8.14 vs main: blob-SHA equality (16/16 hashline files)
read https://api.github.com/repos/can1357/oh-my-pi/contents/crates/edit/src/modes/hashline?ref=v19.8.14
read https://api.github.com/repos/can1357/oh-my-pi/contents/crates/edit/src/modes/hashline?ref=a5437f9f4403f4ea4347352bea1a2b22e7a82cd5
read https://api.github.com/repos/can1357/oh-my-pi/contents/crates/edit/src/modes/sloppy?ref=v19.8.14        # apply.rs 001ddf1f 69317B
read https://api.github.com/repos/can1357/oh-my-pi/contents/crates/edit/src/modes/sloppy?ref=a5437f9f…        # apply.rs 4da666d7 72201B
read https://api.github.com/repos/can1357/oh-my-pi/commits?path=crates/edit/src/modes/sloppy/apply.rs&sha=a5437f9f…  # a68762c1, 17edf82b

# Key upstream sources at a5437f9f…
https://raw.githubusercontent.com/can1357/oh-my-pi/a5437f9f…/crates/edit/src/modes/hashline/{prefixes.rs:54-85, parser.rs:866-889, apply.rs:1-6, patcher.rs:28-32}
https://raw.githubusercontent.com/can1357/oh-my-pi/a5437f9f…/crates/edit/src/{fuzzy.rs:1-150, text.rs:180-380}
https://raw.githubusercontent.com/can1357/oh-my-pi/a5437f9f…/crates/edit/src/modes/{replace.rs:1-120, patch.rs:1-100, apply_patch.rs:1-100}
https://api.github.com/repos/can1357/oh-my-pi/contents/packages/hashline?ref=a5437f9f…   # HTTP 404 → TS pkg removed upstream
```

**Bottom line:** TS 18.0.9→18.1.5 is a no-op in `src/` (nothing to port, tests already cover it, nothing newer exists); official Rust hashline did not change between v19.8.14 and main (nothing to port there either, and our port already matches TS on single-pass stripping, clipboard timing, `PUT >0` removal, landing/boundary repair); the actionable gaps are (a) metadata-line narrowness + seen-guard row-cap in PortHashlineOmp's area, and (b) Rust-rewrite fuzzy/text/patch improvements (`adjust_indentation`, sequence/context strategies, sloppy retry) in the edit-variants area.