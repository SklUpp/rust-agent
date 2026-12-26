---
title: "Decision brief D2: eval shell magics on Android/Termux"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
updated: 2026-12-26
domain: android
---

# Decision brief D2: eval shell magics on Android/Termux

Status: **APPROVED 2026-12-26 — Option A is final.** Full Deny on Android
for shell/file magics at both host policy and runner dispatch, explicit
model hint to use the `bash` tool, token-aware `_magic_line_indices`
runner handling, and tabular rules (name → deny tier). No approval modes
are opened: `%pip`/`%load`/`%run`/`%%writefile`/`!cmd`/`%%bash` remain
denied. Decision recorded by the user; this brief becomes policy record.
Companion:
`docs/status/deferred-implementation-plan.md` §A6 (temporary baseline) and
§B3 (this brief).

> **Исторический снимок (2026-12-25).** Разделы 2–4 ниже фиксируют
> состояние кода и обсуждение **до** утверждения; формулировки «decision
> not taken / provisional» в них относятся к тому срезу. Актуальное
> решение — в шапке и §6; реализация: таблица `DENIED_EVAL_MAGICS` в
> `crates/aragent-android/src/policy.rs:941`, `_DENIED_MAGICS`/hint в
> `runner.py:273,620,658`, parity-тест `policy.rs:1327`, коммит `8a2125ec`.

## 1. Essence and goal

The Python `eval` tool accepts IPython-style cells. Some magics escape
Python and cause shell, process, or filesystem effects: `!cmd`, `%%bash`,
`%pip`, `%run`, `%load`, `%%writefile`. The question is which of these may
run inside a cell, under which approval, and through which vetted
execution path — or none.

Goal: no shell/file effect from a cell may bypass the vetted `bash` tool
(`BashPolicy` + `ContainedRoot`) or the approval matrix, while harmless
in-process magics (`%time`, `%who`, `%cd`, …) keep working, and
magic-shaped text inside strings/comments is never corrupted or
false-denied.

## 2. Current active behavior; frozen boundary

Active contour (Android host + embedded runner):

- Host policy is token-based, not a raw-line scanner.
  `crates/aragent-android/src/policy.rs:23-33` documents the deny tier;
  `rejected_eval_magic` at `policy.rs:933-952` denies `!cmd` at statement
  start / assignment RHS, `%%bash`/`%%writefile`, and `%pip`/`%run`/`%load`.
  Deny is never overridden, YOLO included (`policy.rs:24-27`); parity test
  `eval_shell_magics_denied_even_under_yolo` at `policy.rs:1204-1225`.
  By contrast `subprocess.*`/`os.system` are only raised to Ask
  (`policy.rs:29-33`, test at `policy.rs:1187-1200`) — the inconsistency
  this decision must resolve one way or the other.
- Runner is a raw physical-line scanner.
  `crates/aragent-android/src/eval_kernel/runners/runner.py:272-294`
  (`transform_cell`) translates magics to `__omp_magic`/`__omp_magic_cell`/
  `__omp_shell` calls; the scanner loop at `runner.py:299-361` fires on the
  first token of each physical line. Its docstring claim at
  `runner.py:285-288` (never touching triple-quoted bodies) is not
  guaranteed: a magic-shaped first line inside a multiline string can be
  rewritten or rejected. Dispatch backstop:
  `_REJECTED_LINE_MAGICS`/`_REJECTED_CELL_MAGICS` at `runner.py:551-552`,
  `_unsupported_magic` hint at `runner.py:555-560`, `__omp_shell` raising
  at `runner.py:581-585`.
- Frozen boundary: `crates/pi-agent/` (desktop parity stack) is **not**
  in scope and stays untouched. Upstream OMP/top-level `exec` approval
  characterization comes from the consolidated audit §2 D2 (double-pass
  upstream research); the frozen runner's hardcoded `/bin/bash`
  (`crates/pi-agent/src/eval/runners/runner.py:745`) is a locally verified
  divergence to document, not fix here.

## 3. Temporary baseline already scheduled (not the final decision)

Per `docs/status/consolidated-audit-and-research.md` §2 D2/§10 and
`docs/status/deferred-implementation-plan.md` §A6, independently of this
brief's outcome:

- Keep **full Deny** on Android for shell/file magics (`!`, `%%bash`,
  `%pip`, `%run`, `%load`, `%%writefile`) at both host policy and runner
  dispatch. Do **not** open `%pip`/`%load`/`%run`/`%%writefile`.
- Keep the explicit model hint to use the `bash` tool instead
  (`runner.py:555-560` wording). Note: host policy currently returns a bare
  `PolicyAction::Deny` with no model-facing reason (`policy.rs:50-52`), so
  on a host-denied cell this runner hint is unreachable; the baseline must
  ensure the hint reaches the model despite that bare host Deny (e.g. host
  deny-reason mapping or acceptance of a generic deny with follow-up hint).
- Port the token-aware `_magic_line_indices` only into
  `runner.py#transform_cell` (the raw physical-line scanner with
  multiline-string corruption risk). `policy.rs` is already token-based
  (`Tok::Str` interiors) and must not be described or treated as a raw
  scanner; keep its logic and add parity tests for multiline-string
  fixtures.
- Keep the magic rules tabular (name → tier) so a future approval mode is
  a data change, not a rewrite.

This baseline is correctness hardening (false-positive corruption),
model-guidance plumbing (hint reachable on host deny), plus fail-closed
posture. It does not pre-decide options B–D below.

## 4. Options

| Option | Pros | Cons / risk | Recommendation |
|---|---|---|---|
| **A. Keep full Deny on Android + explicit `bash` hint** (temporary baseline, possibly final) | Fails closed; every shell effect goes through vetted `bash` (`BashPolicy`, `ContainedRoot`); smallest surface; clear error steers the model | Parity friction: `%pip`/`%load` skill snippets error; inconsistent with Ask-approved `subprocess.*` inside cells | **Provisional recommendation** |
| **B. Scoped allow: whole-cell Ask for `!cmd`/`%%bash` only** | Removes the worst inconsistency; reuses the existing Ask tier; small two-site change (host tier + runner dispatch) | Opens a second shell entry point on the (post-port) scanner; needs Termux bash resolution (`$PREFIX/bin/bash`, no `/bin/bash`); must prove headless/deny still fails closed; only safe after the `_magic_line_indices` port | Not now; revisit only on concrete demand |
| **C. Full upstream parity** (magics live under whole-tool `exec` approval) | Zero compat friction with upstream/IPython snippets | Reopens the un-vetted-shell class on Android; needs `%pip` bootstrap/process-tree hardening and per-magic scanning; Termux bash gap; largest attack surface | Not recommended |
| **D. Policy-translate all magics** (extract shell text, vet via `BashPolicy`, then execute) | Upstream-compatible common cases with vetting wherever shell text appears | Highest complexity/risk: host tokenizer loses quoting fidelity; recursive `%load` scanning; cwd handling in sync policy; `%pip` installer hardening | Defer until dedicated research |

## 5. Security, compatibility, implementation scope

- Security: the accept/reject boundary must stay fail-closed under YOLO
  and headless runs for every denied/restricted magic. Any future
  Ask/execute mode (B/D) must show, with tests, that deny still wins for
  `%pip`/`%load`/`%run`/`%%writefile` and that runner dispatch remains an
  independent backstop (host policy alone cannot see bracket-internal
  physical-line magics; see `policy.rs:930-932`).
- Compatibility: harmless in-process magics and magic-like literals must
  stay allowed (`policy.rs:1220-1224` fixtures: `%time`, `%who`,
  `print('!ls')`, modulo, `'%pip install x'` in a string). Skill snippets
  using denied magics will error — with the `bash` hint only where
  runner dispatch is reached; on a host-denied cell the bare host Deny
  applies (§3) — until/unless a final decision opens a scoped path.
- Scope if implemented later: `crates/aragent-android/src/policy.rs`
  (tabular tiers), `crates/aragent-android/src/eval_kernel/runners/runner.py`
  (`transform_cell`, dispatch tables, hint text), parity tests on both
  sides. No frozen `crates/pi-agent/` changes. The prelude side is
  already split (§A1: `prelude_core.py`/`prelude_bridge.py`); future
  `runner.py` edits stay single-owner.

## 6. Decision (2026-12-26)

**Approved: Option A — final.** The §3 baseline becomes the policy:
full Deny for `!cmd`, `%%bash`, `%%writefile`, `%pip`, `%run`, `%load`
at host and runner; explicit `bash` hint reachable on host deny; rules
kept tabular. Options B/C/D are not approved; revisit only with a new
brief and explicit approval.
