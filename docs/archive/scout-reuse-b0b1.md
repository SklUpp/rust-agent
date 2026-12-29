---
title: "Scout report (verbatim): Reuse Blocks 0+1 donor inventory and OutputSink-seam"
kind: archive
status: superseded
superseded_by: "docs/status/reuse-first-donor-audit-2026-12-29.md"
archived_reason: "verbatim scout evidence; synthesis is the Reuse-First donor audit"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Reuse B0+B1 (verbatim, agent ScoutReuseB0B1)

Source: read-only scout output, 2026-12-29. Distilled:
`docs/status/reuse-first-donor-audit-2026-12-29.md` §1–§2 (OutputSink row).

## Full scout output

Expected `~/tmp/omp-blyzer3` **NOT FOUND**. Actual: `~/tmp/omp2-blyzer/`
(also `~/tmp/omp2-src/` present, unused in this pass). SHAs read from
`.git/refs/heads/*`.

| Donor | Path | SHA / Branch | License | Forbidden deps | D83 verdict |
|---|---|---|---|---|---|
| omp2/blyzer (Rust) | `~/tmp/omp2-blyzer` | `c2ebfb06edba…` / `omp2` | MIT — `LICENSE:1-5`, workspace `Cargo.toml:11 license="MIT"`; 72 crates | No `aws-lc-rs`, no `openssl`/`openssl-sys` crate, no GPL/AGPL/LGPL license fields in `Cargo.lock`. Present: `bzip2`, `libbz2-rs-sys`, `openssl-probe` (probe only). Workspace root carries `gix`, `hyper`, `rusqlite`, `russh` (ring-based rustls/ring) | **ALLOW_PORT** (MIT) for clean modules; **A-attach disqualified on portability, not license**. CHECK_NOTICES only if touching bzip2/MPL crates: blyzer `deny.toml` package-scopes MPL-2.0 to `bitmaps, im, option-ext, sized-chunks, uluru` + `bzip2-1.0.6` for `libbz2-rs-sys@0.2.6` — of these, rust-agent D83 allows MPL only for `uluru`/`option-ext`, so `im/bitmaps/sized-chunks`/bzip2 code would be LICENSE_BLOCKED here |
| OMP TS | `~/omp-ts-latest` | `a5437f9f4403…` / `main` | MIT — `LICENSE:1-5`, `package.json:5 "license":"MIT"` | No `aws-lc-rs`/`openssl*` crate/GPL license fields | **ALLOW_PORT** (MIT) ideas/logic-level; cannot attach to Rust engine (TS/Bun fs sink) |

rust-agent D83 as written (`deny.toml`, `about.toml`): allow `0BSD,
Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause, BSD-3-Clause,
BSL-1.0, CC0-1.0, CDLA-Permissive-2.0, ISC, MIT, Unicode-3.0, Zlib`.
Package-scoped exceptions only: `WTFPL→terminfo@0.9.0`, `MPL-2.0→uluru@3.1.0`,
`MPL-2.0→option-ext@0.2.0`. Denied by omission: GPL/AGPL/LGPL (all), MIT-0,
bzip2-1.0.6, MPL-2.0 globally.

## Block 1 — OutputSink → `artifact://`

Targets: `ArtifactStore` port `ports.rs:1733` (`MAX_INLINE_ARTIFACT_BYTES=8MiB`
read cap), `:1756 ArtifactRef`, `:1781 trait ArtifactStore` —
`put(session_id,&[u8],meta,cancel)` (`:1783`), numeric per-session ids,
`artifact://<id>`; read side parses `artifact://<id>:raw:1-3000`
(`tools/read.rs:706,1615`). `truncate_head` `args.rs:294` (50 KiB budget,
3000 lines). Caps: `engine.rs:105-106` `max_output_bytes=262_144`,
`max_text_bytes=1_048_576`. Per-tool call sites truncate then **discard**
overflow — no spill anywhere today. 384 KiB admission
`bridge.rs:391 MAX_EVENT_PARCEL_BYTES`. `eval_kernel/output.rs:3-6` explicitly
trimmed from pi-agent, **OutputSink dropped**; only display rendering remains.

Donors:
- **blyzer `crates/agent/src/dispatch.rs`** (4527 LOC): policy `:80-127`
  (64 KiB inline, 8 MiB notrunc ceiling, 512 B line, 64 KiB head, tail=0);
  streaming `OutputStream :946-1130` (~185 LOC, UTF-8 carry across frames,
  overflow → CAS `BlobStage`); settle `bound_parts :3445-3590`;
  `clamp_text :3729-3749` 512 B/line; `utf8_prefix :3773-3782` (10 LOC);
  `artifact_projection :3592-3652`. `jobs.rs:2602-2611 SpilledOutput{artifact:
  "artifact://sha256/<hex>"}`. Coupling: omp-session/dom/ai/exec/journal stack.
- **OMP TS `streaming-output.ts`** (1910 LOC): caps `:8-27` (3000 lines,
  50 KiB, 512 B column, artifact 16 MiB); `OutputSink :966-~1600` (~630 LOC):
  allocate artifact once on first overflow, head ≤ spillThreshold/2, rolling
  tail; `truncateMiddle :634-730`; `enforceInlineByteCap :777-796`:
  **60% head / 25% tail**, line-boundary, UTF-8-safe; footer
  `[raw output: local://<id>.log:raw]` (`output-meta-format.ts:143-145`).
- **Legacy `pi-agent/src/eval/output.rs`** (415 LOC): `OutputSink :159-295`
  (~136 LOC): head-only inline, in-memory artifact capped
  `ARTIFACT_MAX_BYTES=10MiB` (`:21` in scout line numbering; parent-verified
  `:23`), `finish_text :262-272`. No middle elision/column cap.

Recommendation: **B — port clean module + attribution** (legacy-shaped,
TS-tuned). A rejected (attach drags session/dom/ai stack; sync CAS BlobStage
vs async put). C rejected (design space already tuned upstream). Seam:
`bound_output(text, limits, store, session)`: fits → unchanged; else one
`ArtifactStore::put`, inline = TS 60/25 + markers + footer repointed at
`artifact://<id>:raw`; blyzer 512 B/line clamp; `utf8_prefix` 10 LOC suffices
(complete Strings at settle time — cross-frame carry unneeded).
**1 MiB vs 384 KiB:** `max_text_bytes` arg-side untouched; event-side bounded
at settle to ≤256 KiB + footer fits 384 KiB admission without drop+resync.
[INFERENCE flagged by scout: budget against `parcel_cost` not raw bytes;
`FsArtifactStore::put` size cap unverified.] LOC: module ~180–260 + ~50
call-site swaps + ~80 tests ≈ **300–400 LOC diff**.
