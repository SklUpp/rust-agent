---
title: "Decision brief D3: read.offset base and line selectors"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
updated: 2026-12-26
domain: cross-platform
---

# Decision brief D3: `read.offset` base and line selectors

Status: **APPROVED 2026-12-26 — Option C is final.** Compatibility bridge
in the active contour: strictly 1-based offset/limit, `0` and non-integer
errors, negative offset without limit means tail, inline path selectors
`path:N`, `path:N-M`, `path:N-`, `path:-N`, selector/args conflicts error;
schema, `MemoryWorkspace`, production workspace, `ToolPresentation`, and
prelude stay synchronized; frozen `pi-agent` untouched. Decision recorded
by the user; this brief becomes policy record. Companion:
`docs/status/deferred-implementation-plan.md` §A7 (temporary baseline) and
§B3 (this brief).

> **Исторический снимок (2026-12-25).** Разделы 2–4 ниже фиксируют
> состояние кода и обсуждение **до** утверждения; формулировки «provisional»
> в них относятся к тому срезу. Актуальное поведение — §6 и код:
> `crates/aragent-engine/src/tools/read.rs:368-385` (1-based schema,
> selector description, `minimum:1`), `crates/aragent-android/src/workspace.rs:296`
> (`saturating_sub(1)`), `ToolPresentation.kt` (`(offset ?: 1).coerceAtLeast(1)`).

## 1. Essence and goal

The `read` tool can return a line window instead of a whole file. Three
spellings exist in the ecosystem: explicit `offset`/`limit` arguments, an
inline selector on the path (`path:10-20`), and upstream OMP's path-only
schema where the selector is the only spelling. The questions: what base
is `offset` (0- or 1-based), what does `0` mean, what does a negative
offset mean, and do explicit args and inline selectors coexist — and if
both are given, which wins or is it an error?

Goal: one documented, test-consistent semantics across the engine schema,
the production workspace, test doubles, the Android UI presentation, and
the eval prelude — matching observable upstream behavior where it is
sane, without a breaking change nobody approved.

## 2. Current active behavior; frozen boundary

Active contour today is contradictory (verified in current code):

- Schema advertises 0-based, implementation is 1-based:
  `crates/aragent-engine/src/tools/read.rs:29` declares
  `"offset": {"type": "integer", "minimum": 0}`; validation/execution at
  `read.rs:40-60` parse it via `optional_usize`, which rejects negatives
  (`crates/aragent-engine/src/args.rs:56-81`: unsigned/float-`>=0` only).
  The port type is `offset: Option<usize>` at
  `crates/aragent-engine/src/ports.rs:145-151` — it cannot even express
  "negative".
- Production Android workspace treats offset as 1-based with `0 ≡ 1`:
  `crates/aragent-android/src/workspace.rs:274-277`
  (`skip = offset.saturating_sub(1)`), plus a beyond-EOF signal at
  `workspace.rs:294-305` that suggests `:1` / `:{total}` selectors.
- Test double disagrees: production uses `saturating_sub(1)` so `offset:1`
  starts at the first line (`workspace.rs:274-277`), while `MemoryWorkspace`
  at `crates/aragent-engine/src/engine.rs:3183-3188` (impl `:3166-3189`) does
  `.skip(offset.unwrap_or(0))` — `offset:1` skips the first line there
  (`offset:0` is first line in both). Same argument, different window
  depending on host. Other `Workspace` doubles: `BarrierWorkspace` at
  `engine.rs:6009-6022` disregards offset/limit (`_offset`/`_limit`), while
  `FailSecondReadWorkspace` at `engine.rs:7637-7659` forwards them
  unchanged.
- UI and prelude already assume 1-based:
  `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ToolPresentation.kt:2046-2056` clamps
  `(offset ?: 1).coerceAtLeast(1)` when rendering the range suffix;
  prelude `read()` at
  `crates/aragent-android/src/eval_kernel/runners/prelude_core.py:152-164`
  documents 1-indexed lines, and its delegated-URL path builds
  `path:{start}-{end}` selectors via `_read_line_selector`
  (`prelude_core.py:76-82`, used at `prelude_core.py:154-159`) — but plain
  local paths never use the selector spelling.
- Frozen boundary: `crates/pi-agent/` keeps its own upstream-style
  selector grammar (`crates/pi-agent/src/tools/read.rs:1-14`: `:N`,
  `:N-M`, `:N+K`, `:N-`, ranges, `:raw`, …) and stays **untouched**. Any
  residual divergence between the active contour and frozen pi-agent is
  documented, not fixed, under this decision.

Upstream OMP (per consolidated audit §2 D3): path-only schema with inline
1-based selectors; legacy `offset`/`limit` args are translated as
1-based, `offset:0` is refused, and a negative offset without limit means
tail. The local contour does not implement this combination today.

## 3. Temporary baseline already scheduled (not the final decision)

Per `docs/status/consolidated-audit-and-research.md` §2 D3/§10 and
`docs/status/deferred-implementation-plan.md` §A7, active contour only;
frozen pi-agent untouched:

- **Strictly 1-based**: `offset:1` is the first line everywhere (schema,
  production workspace, `MemoryWorkspace`, UI, prelude).
- **`0` is an error**, not "first line": schema minimum becomes 1 and
  validation rejects 0 with a message naming the 1-based selector form.
- **Negative offset without limit = tail** (last lines), upstream-style.
  This requires changing the trait/args surface (`Option<usize>` →
  signed), not just the read tool.
- **Inline `path:10-20` selector accepted** in the active contour,
  compatible with the prelude helper, with a defined grammar.
- **Conflict rule to define in the implementing package** (open detail
  flagged in §A7): negative offset *with* an explicit `limit` (proposed:
  error), inline selector *combined with* explicit `offset`/`limit`
  (proposed: error), and colon-containing paths (a `:` only starts a
  selector when the suffix matches the range grammar; otherwise it is
  part of the path).
- Sync schema (`read.rs`), `MemoryWorkspace` and other doubles,
  `ToolPresentation.kt`, and the prelude read helper in the same change.

This baseline narrows the contradiction but does not settle the final
API shape (option B below remains open).

## 4. Options
| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **A. Keep current** | No change | Schema/impl/test-double contradiction persists; `offset:1` means first line in production (`workspace.rs:277`) but second line in `MemoryWorkspace` (`engine.rs:3185`); upstream divergence grows | No |
| **B. Full upstream path-only schema** (drop `offset`/`limit` args; selector only) | Exact parity; one grammar to document and test | Breaking: engine schema consumers, UI `ToolPresentation`, prelude, and models/hosts emitting `offset`/`limit` must all migrate at once; `offset:0` callers break hard | No for this release; candidate long-term shape |
| **C. Compatibility bridge (active contour only)** — 1-based args, refuse 0/non-integer, negative-without-limit = tail, inline selector as accepted alias, conflict = error | Upstream-observable semantics; non-breaking for well-formed 1-based callers; fixes the contradiction in one contour-wide pass; frozen pi-agent untouched | `offset:0`-as-first-line callers now error (upstream-identical); selector grammar + conflict rules add surface to specify and test | **Provisional recommendation** |

## 5. Compatibility, implementation scope, risks

- Compatibility: well-formed 1-based callers (prelude, UI-rendered
  ranges) are unaffected. Callers relying on `0 ≡ 1` (production
  `workspace.rs:277` behavior) or on 0-based `MemoryWorkspace` semantics
  break loudly instead of silently reading the wrong window — that is
  the intended trade of option C and the §3 baseline.
- Scope if implemented: `crates/aragent-engine/src/tools/read.rs`
  (schema/validation), `crates/aragent-engine/src/ports.rs`
  (`Workspace::read_text` offset type), `crates/aragent-engine/src/args.rs`
  (signed parsing), `crates/aragent-engine/src/engine.rs`
  (`MemoryWorkspace` at `engine.rs:3183-3188` + doubles at `:6009`, `:7637`), `tools/eval.rs`
  test double (`eval.rs:272-273`), `crates/aragent-android/src/workspace.rs`
  (windowed + in-memory paths incl. beyond-EOF text at `:299-305`),
  `ToolPresentation.kt:2046-2056`, prelude read helper in
  `prelude_core.py` (§A1 split, already landed). No frozen pi-agent edits.
- Risks: selector-vs-path colon ambiguity on Windows-style or
  colon-bearing names; negative+limit and selector+args conflicts must
  error, never silently widen (the frozen-stack failure mode the audit
  flagged); beyond-EOF messaging must stay consistent between the
  in-memory and windowed read paths.

## 6. Decision (2026-12-26)

**Approved: Option C — final.** The §3/A7 compatibility bridge becomes
the active-contour contract. Option A (contradictory legacy behavior) is
rejected; Option B (path-only breaking schema) is deferred to a future
release with its own plan and explicit approval.
