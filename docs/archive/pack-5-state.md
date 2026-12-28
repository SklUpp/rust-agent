---
title: "Handoff Pack 5 — Repository State, Docs Inventory, Git History, Invariants, Open Defects"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "handoff-снапшот состояния на 2026-12-28; заменён живым unified-планом"
domain: cross-platform
pack: "5-state"
produced_by: PackState
repo: "/data/data/com.termux/files/home/rust-agent"
---

# Pack 5 — State Handoff (Docs, Plans, Git, Tree, Invariants, Open Items)

> Purpose: one-file factual handoff for an implementer agent working on `rust-agent`
> without re-reading the repo. Every claim carries a `path:line` anchor, a git SHA, or a
> command observation. Sections:
> 1) docs/ full inventory; 2) `unified-continuation-plan.md` current state;
> 3) plan-doc map; 4) scout dossiers index; 5) git history & branches;
> 6) working tree at time of writing; 7) frozen zones + invariants cheat-sheet;
> 8) open defects registry; 9) Pass-2 verification log.
>
> Hard constraint honored: exactly one file written by this task
> (`docs/status/handoff-packs/pack-5-state.md`), read-only elsewhere, no builds/tests.
> Verification policy: claims are either directly observed in Pass 1/Pass 2 or marked `UNVERIFIED`.
> Snapshot time: 2026-12-28 (local `+05:00`), HEAD `478930f342975ba4bbb60751aecd10ba4a68957b`.

---

## 0. Repository Snapshot (verified Pass 2)

| Item | Value | Anchor |
|---|---|---|
| Repo root | `/data/data/com.termux/files/home/rust-agent` | cwd / git |
| HEAD full SHA | `478930f342975ba4bbb60751aecd10ba4a68957b` | `git rev-parse HEAD` |
| HEAD short/date | `478930f3` · `2026-12-28T09:51:19+05:00` | `git log -1 --format='%H' --date=iso-strict` |
| HEAD subject | `refactor(chat): replace reversed feed with explicit auto-follow state` | `git log -1` |
| Branch | `main` tracking `origin/main`, **ahead 3** | `git status --short --branch`: `## main...origin/main [ahead 3]` |
| `origin/main` | `4f05bfadcf9369c31ab6595bee712914233476c5` (`4f05bfad`) | `git rev-parse origin/main` |
| Commits ahead of origin | 3 (`478930f3`, `4e219c8f`, `601eac89`) | `git log --oneline origin/main..main` |
| Local branches | 6 total (1 `main` + 5 `omp/task/*`) | `git for-each-ref refs/heads` |
| Merged into main | `main`, `omp/task/ImplRustAndroid` | `git branch --merged main` |
| Unmerged branches | `omp/task/FixBashCancelReview`, `omp/task/ImplWave1LiveEventsDto`, `omp/task/ImplWp1bMinting`, `omp/task/ImplWp2bGit` | `git branch --no-merged main` |
| Tracked `docs/**/*.md` | 39 files (equals `find docs -name '*.md'` count 39) | `git ls-files 'docs/*.md' 'docs/**/*.md' \| wc -l` = 39; `find docs -name '*.md' \| wc -l` = 39 |
| Untracked repo-root `.md` | `scout-logging.md` (11,676 B), `scout-design-surface.md` (10,855 B); 22,531 B total | `git status --short`; `wc -c` |
| Working tree state | DIRTY: 3 modified tracked files + 2 untracked root `.md` | `git status --short` (full list §6) |
| `git log -60` count | 60 lines (verified Pass 2) | `git log --oneline -60 \| wc -l` |
| Design-system PR slices state | Slices **S** (scroll/feed) + **D** (sheets/composer) present on local `main` as the 3 unpushed commits; **Slice C** (cards/presentation) in flight in another agent's isolated worktree — NOT in this tree; cards/presentation areas will change on merge | `git log --oneline origin/main..main`; assignment context; plan:716-720 (behind current tree) |

### 0.1 What the 3 unpushed commits are (verified via `git show --stat --oneline`)

| Commit | Date | Subject | Files changed | Likely slice |
|---|---|---|---|---|
| `478930f3` | 2026-12-28 | `refactor(chat): replace reversed feed with explicit auto-follow state` | `AgentChatScreen.kt` (+526 area), `ChatScrollPolicy.kt` (182), `TimelineProjector.kt` (19), tests `ChatScrollPolicyTest.kt` (151), `JumpPredicateTest.kt` (179), `RowsGroupingTest.kt` (84) — 729 insertions / 412 deletions | **S** (scroll/feed, `reverseLayout=false`, FollowState) |
| `4e219c8f` | 2026-12-28 | `feat(agent): add swipe-down collapse for prompt cards` | `AgentSheets.kt` (163), `ChatComposerCore.kt` (229), `ModelPickerSheet.kt` (55), chat-ui strings en/ru (+3 each), `ModelPickerLogicTest.kt` (24) — 388 insertions / 89 deletions | **D** (sheets/composer) |
| `601eac89` | 2026-12-28 | `feat(walker,docs): prune .aragent-tmp in traversal; add chat UI design system standard` | `.github/scripts/check-docs.py` (4), `crates/aragent-android/src/file_search.rs` (36), `crates/pi-walker/src/lib.rs` (16), `docs/README.md` (1), `docs/specs/chat-ui-design-system.md` (+255 new), `docs/status/unified-continuation-plan.md` (5) | **Rust/docs slice** (walker skip + normative UI spec) |

> **Slice C caveat for implementers:** The main tree at HEAD has the normative spec
> `docs/specs/chat-ui-design-system.md` and slices S/D commits above. Slice C
> (cards/presentation) is being built in another agent's isolated worktree; it is not in
> `git branch --merged main` or any local branch listed in this repo. Expect card and
> presentation files (`core/chat-ui` cards/presentation + `agent-app` card wiring) to
> change when Slice C merges. Do not treat current card code as final; use the spec
> (`docs/specs/chat-ui-design-system.md:99-163` archetypes/ToolCardSpec/3-slot header,
> `:193-213` layout) as the target.

---

## 1. docs/ FULL Inventory (every `.md`, grouped by directory)

Inventory method: `find docs -name '*.md' | sort`, `wc -c`, `wc -l`, `head -14` /
frontmatter extraction, `grep -n '^#'` for outlines. All 39 files are tracked in git
(`git ls-files` count 39). Non-Markdown file in `docs/`: `docs/Chat Containers Interactive Prototype.html`
(68,570 B, tracked; reference prototype per `docs/README.md:114-116`).
No `docs/research/` or `docs/design/` directories currently exist; historical
`design-patterns.md` and older research were moved outside git to
`$HOME/rust-agent-docs-archive` (`docs/README.md:109-119`). Repo-root
`design-patterns.local.md` exists but is gitignored (`.gitignore:15`, local
continuation §§10–16 — not a docs/ file).

### 1.1 Summary table (dir → count → bytes)

| Directory | Files | Total bytes | Role |
|---|---|---|---|
| `docs/` (root) | 1 md + 1 html | 16,858 B (`README.md`) + 68,570 B html | Index + UI prototype |
| `docs/architecture/` | 3 | 350,286 B | Architecture specs/roadmap (two large, draft) |
| `docs/archive/` | 2 | 69,227 B | Superseded 2026-12-25 plans (kind: archive) |
| `docs/contracts/` | 3 | 59,531 B | Runtime/exec/MCP contracts |
| `docs/decisions/` | 2 | 342,905 B | Decision journal (ADR D01–D83, D97) + OMP discussion |
| `docs/specs/` | 1 | 18,404 B | Normative Chat UI design system (new 2026-12-28) |
| `docs/status/` | 27 | 1,024,000+ B (sum below) | Plans, status, audits, dossiers, registries |
| **Total `.md`** | **39** | — | — |

> **Count reconciliation (acceptance):** at snapshot time the inventory scope was
> 39 pre-existing docs. `find docs -name '*.md' ! -path 'docs/status/handoff-packs/*'`
> = 39 and `git ls-files 'docs/*.md' 'docs/**/*.md'` = 39; all 39 paths are listed in
> §1.2 and verified present. At acceptance, `find docs -name '*.md' | wc -l` = **43** =
> 39 pre-existing docs + 4 handoff packs written by parallel tasks in
> `docs/status/handoff-packs/` (`pack-1-engine.md`, `pack-3-android-ui.md`,
> `pack-4-contracts-ci.md`, `pack-5-state.md`). The other 3 packs are not part of the
> 39-doc inventory and were not read/audited by this task.

### 1.2 Per-file inventory: path · bytes · lines · frontmatter (`status` / `date` / `updated`) · purpose · stale flag

Format: `path` — bytes/lines — frontmatter `[kind; status; date; updated; domain]`.

#### `docs/` (root)

| File | B/L | Frontmatter | Purpose (1-line) | Stale check |
|---|---|---|---|---|
| `docs/README.md` | 16,858 / 131 | index; active; 2026-12-09; upd 2026-12-27; meta | Canonical documentation index: normative reading order, active projects/status, closed decisions, archive, rules (`docs/README.md:10-131`). | Current (links and roles match tree); no stale contradiction found. Note: table at `:74-82` describes dossiers/audits as snapshots. |

#### `docs/architecture/`

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/architecture/improvement-roadmap-vs-original.md` | 26,899 / 209 | architecture; draft; 2026-12-23; upd 2026-12-23; core | Improvement roadmap vs OMP TS: batches I–V + YAGNI-reject list with reopen triggers (`:10-209`). | **likely stale:** supersede banner `:10-16` says hashline port "in progress/not landed" (`:16`), contradicts PR 2.3 landed + PR 2.4 tails (`docs/status/unified-continuation-plan.md:373-394`, `crates/aragent-engine/src/edit_core/hashline/`). Banner also says Option B; only the "in progress/not landed" clause is stale. |
| `docs/architecture/minimal-agent-router-implementation.md` | 266,724 / 2,809 | architecture; draft; 2026-12-21; upd 2026-12-27; core | Normative implementation spec of engine/android/JNI/UI + §14 living deviation log (`:10-2809`, headings below). | **likely stale (tool count):** claims "registry из **14 tools**" at `:13`, `:95`, `:295`, `:477`, `:988`, `:1590`; current registry has **15** tools incl. `git` (`crates/aragent-engine/src/tools/mod.rs:1-2,47-68,243-265`; plan `:468` "`git` tool (15th tool)"). |
| `docs/architecture/minimal-agent-router.md` | 56,693 / 573 | architecture; draft; 2026-12-21; upd 2026-12-27; core | Minimal agent-router v0 design: crates, JSONL sessions, tools, router, invariants (`:10-573`). | **likely stale (tool count):** "registry из **14 tools**" at `:14`, `:272`, `:470`, `:553`; current 15 tools (`tools/mod.rs:243-265`). Document itself declares v0 design with active state in implementation §14 (`:10-16`). |

#### `docs/archive/`

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/archive/consolidated-audit-and-research.md` | 44,514 / 672 | archive; superseded; 2026-12-25; upd 2026-12-27; cross-platform | Superseded 2026-12-25 consolidated audit/research handoff; D1–D4 decisions extracted (`:1-12`). | Marked superseded at `:11`; **intentional archive**, not current normative (contains "current registry has 14 tools" at `:23` — historical snapshot). |
| `docs/archive/large-work-plan.md` | 24,713 / 337 | archive; superseded; 2026-12-25; upd 2026-12-27; cross-platform | Superseded 2026-12-25 large deferred-work plan / agent handoff; streams L1–L11 (`:10-12`). | Marked superseded; intentional archive. Inside text says L11b/C1b-2c tracked (`:10-12`), matches deferred plan. |

#### `docs/contracts/`

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/contracts/cross-os-exec-pipeline.md` | 13,245 / 111 | contract; draft; 2026-11-27; upd 2026-12-23; cross-platform | Cross-OS exec pipeline isolation/launch (`pi-sys`): 7-stage S0–S6, platform matrix, Rust seam (`:10-111`). | Draft proposal by its own text (`:12`); 2026-11-29 boundary (`:13`). No quick contradiction checked; treat as proposal. |
| `docs/contracts/execution-contract.md` | 30,515 / 219 | contract; active; 2026-11-06; upd 2026-12-27; runtime | Runtime execution contract: active Android engine surface + historical proposal; PR 2.3 details, PR 2.4 hooks/TTSR/compaction (`:10-219`). | Active per `:12-13`; includes PR 2.5 status (`:219`). No stale flag found in quick check. |
| `docs/contracts/provider-mcp-contract.md` | 15,771 / 74 | contract; draft; 2026-11-06; upd 2026-12-23; router | Provider/MCP integration contract: provider flow, MCP lifecycle/boundaries, transfer scope (`:10-74`). | Draft proposal (`:12`); MCP not yet implemented in active android deps (Scout-8 `docs/status/scout-dossier-8-omp-reuse-mcp-subagents.md:20-21`: aragent-android has no pi-agent/rmcp). Not a contradiction (proposal). |

#### `docs/decisions/`

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/decisions/architecture-decisions.md` | 244,960 / 726 | decision; active; 2026-11-05; upd 2026-12-27; meta | Decision journal: accepted/historical/deferred decisions D01–D83, D97 (headings D01… listed below); target source pointer to OMP discussion (`:10-20`). | Active decision journal; historical entries retained by design (`:11-17`). No whole-file stale flag. |
| `docs/decisions/omp-discussion-2026-11-29.md` | 97,945 / 305 | decision; active; 2026-11-29; upd 2026-12-27; meta | User target-decision journal for `arag`/OMP: agreed areas, open questions, differences; 2026-12-27 pointer to Reuse-First/hashline decisions (`:10-28`). | Active journal; open-questions sections (`:174-263`) are intentional open targets, not stale. |

#### `docs/specs/`

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/specs/chat-ui-design-system.md` | 18,404 / 255 | architecture; active; 2026-12-28; upd 2026-12-28; android | Normative Chat UI standard: feed/keys, FollowState, activity ownership, animation budget, nested scroll, 5 card archetypes + ToolCardSpec + 3-slot header, ToolDetails contract, 392dp layout, menus/sheets (`:10-255`). Added `601eac89`, linked `docs/README.md:50`. | Current normative; wins over audits (`:12-14`). Slice C implementation in flight elsewhere; spec itself is current. |

#### `docs/status/` (27 files)

| File | B/L | Frontmatter | Purpose | Stale check |
|---|---|---|---|---|
| `docs/status/agent-registry.md` | 30,154 / 279 | status; status: active **twice** (duplicate key `:4-5`); 2026-12-22; upd 2026-12-27; core | Registry of project subagents: scouts, implementations, reviewers, batches (`:10-279`). | Contains duplicate `status:` frontmatter key at `:4-5` (parser tolerance note). Content is historical registry; not a plan of record. |
| `docs/status/audit-wave0-2-linux-env-2026-12-27.md` | 20,031 / 162 | status; active; 2026-12-27; upd 2026-12-27; cross-platform | Read-only audit at HEAD `bd8e259ec6` (Hz/A waves, Linux Env, CPA, OMP transfer), imported from `~/tmp` (`:10-13`). | Snapshot audit (HEAD `bd8e259ec6`); historical by nature, not flagged contradictory. |
| `docs/status/cache-tokens-audit-2026-12-28.md` | 9,622 / 105 | status; active; 2026-12-28; upd 2026-12-28; cross-platform | Read-only cache-token chain audit CPA→host→engine→Kotlin→footer vs OMP at `c2497468+`; findings D1–D8 + Device-pending (`:10-105`). | **likely stale (partially fixed):** D1 says per-message footer shows `cache 0`/`cache –` (`:72-76`), but current code gates `cacheRead?.takeIf { it > 0L }` at `android/core/chat-ui/.../ChatTimelineComponents.kt:763,771`. Snapshot at `c2497468`; re-check D2–D8 before acting. Device-pending list (`:95-104`) remains device work. |
| `docs/status/chat-containers-unification.md` | 58,837 / 588 | status; active; 2026-12-26; upd 2026-12-27; android | Normative UI/container rules + backend gap inventory (read/bash/edit/ask/todo/thinking), decisions D-UI-1..11, D-BE-1..4 (`:10-588`). | **likely stale in status clauses:** `:431` and `:443` call hashline full port "(in progress)"; `:478` and `:565` say UI polish "in progress, not DONE until review/CI"; `:355` says "review/CI/device QA pending, landed не утверждается". Current plan says hashline landed PR 2.3 + PR 2.4 tails (`plan:373-394`) and UI polish landed `2229019d` + `571bae1a` (`plan:302-319`, `docs/README.md:49`). Also streaming-block description at `:57-58` predates StreamingDock removal `cb6a57e0` (grep `StreamingDock` → 0 hits in android/crates). |
| `docs/status/deferred-implementation-plan.md` | 63,368 / 993 | status; active; 2026-12-25; upd 2026-12-27; cross-platform | Waves A–C execution record post-Gate 0: done packages, batch status, critical path, risks (`:10-12`). Forward plan pointer `:11`. | **likely stale in top updates:** `:42-56` still says PR 2.3 "review/push pending", PR 2.4 "final review + exact-SHA CI pending", PR 2.5 "exact-SHA CI pending on HEAD"; plan `:687-699` records PR 2.4/2.5/Post-Wave-2 closed on green CI. Historical package sections are records; open items list `:119-121` and `:626`, `:823` still relevant. |
| `docs/status/edit-modes-design.md` | 39,267 / 535 | status; active; 2026-12-26; upd 2026-12-27; core | Designs all `edit` modes and model-facing typed formats: replace/patch/hashline/apply_patch/sloppy/ast_edit, phases A–D, hashline v1 spec, decisions D-EDIT-1..6 + open D1–D7 (`:10-535`). | **likely stale in status clauses:** `:49-50` says read "does not yet give `[path#TAG]` / write snapshot" for hashline; `:50-54`, `:235`, `:274`, `:425-426` say "PR 2.4 final review/exact-SHA CI pending". Contradicted by PR 2.4 closed (`plan:399-400`), PR 2.5 SnapshotStore + minting landed (`plan:454-469`). D1/D6/D7 resolved; D2/D3/D4/D5 remain open (`:428-445`). |
| `docs/status/eval-magics-decision-brief.md` | 8,487 / 138 | status; active; 2026-12-25; upd 2026-12-27; android | Decision brief D2: eval shell magics on Android/Termux; APPROVED Option A final (full Deny) (`:10-16`, decision at `:132-138`). | Closed decision brief (approved); body §§2–4 historical snapshot by its own note (`docs/README.md:91`). Not stale. |
| `docs/status/file-icons-research.md` | 7,638 / 134 | status; active; 2026-12-27; upd 2026-12-27; android | Research: OMP TS file/language icons, candidate packs/licenses, integration proposal (`:10-134`). | Research only, no code imported yet (`:11-12`), plan assigns PR 4.1 (`plan:566-578`); consistent. |
| `docs/status/implementation-plan.md` | 100,306 / 362 | status; historical; 2026-11-06; upd 2026-12-27; core | R0–R16 execution plan/history (2026-11-06 planner proposal) kept for `specs/` references (`:10-12`). | Marked historical (`:10-11`); intentional. |
| `docs/status/omp-hashline-reuse-decision.md` | 30,092 / 505 | status; active; 2026-12-27; upd 2026-12-27; core | Reuse-First Gate decision record for PR 2.3 hashline: provenance, 3-point comparison, Option B, ported sources, deferred wiring, implementation status (`:10-505`). | **likely stale in status notes:** `:86`, `:195`, `:465`, `:474` say "review and exact-SHA CI pending, no run-id recorded" / pending; plan records PR 2.3 landed and pushed (`plan:373-394`) and PR 2.4/2.5 closed. Decision body remains authoritative for Option B. |
| `docs/status/omp-settings-ui-reference-2026-12-27.md` | 5,779 / 117 | status; active; 2026-12-27; upd 2026-12-27; android | Concise reference of OMP 19.8.14 settings catalog (728 registered / 510 UI) relevant to PR 4.6 (`:10-25`, `:83-117`). | Reference research; full tables outside repo (`~/tmp/omp-settings-ui-19.8.14.md`, `:12-14`); consistent with `plan:621-634`. |
| `docs/status/omp-ts-version-diff-2026-12-27.md` | 18,361 / 128 | status; active; 2026-12-27; upd 2026-12-27; core | Scout report: OMP TS/Rust version diff vs port; hashline 18.1.5 frozen; errata from PR 2.4 (`:10-25`). | Research report with errata; consistent with plan SHA facts (`plan:170-176`). |
| `docs/status/opencode-settings-analysis.md` | 28,111 / 173 | status; active; 2026-12-27; upd 2026-12-27; android | Structured analysis of OpenCode web settings surface (public sources), relevance to rust-agent (`:10-173`). | Research snapshot; explicit uncheckable list (`:172`); not a plan of record. |
| `docs/status/patterns.md` | 14,737 / 77 | status; active; 2026-12-23; upd 2026-12-27; core | Code/UI conventions canon: tokens, typography, backend, usage semantics, feed/containers supersede notes (`:10-77`). | Active conventions; superseded sections flagged inline (`:57-77`). No contradiction check found. |
| `docs/status/pr15-pr23-implementation-summary.md` | 34,487 / 545 | status; active; 2026-12-27; upd 2026-12-27; cross-platform | Implementation summary PR 1.5→PR 2.3: commit inventory, per-PR details, §5 in-progress, risks (`:10-545`). | **likely stale:** title/header `:10`, `:18`, `:33`, `:39`, `:470` say "review/push pending; full port not landed"; `:544` says PR 2.5 not started — contradicted by PR 2.3 landed/pushed, PR 2.4/2.5 closed (`plan:373-394`, `plan:682-699`). Addendum at `:538` notes PR 2.4 supersedes §5.3. |
| `docs/status/pr23-pre-merge-re-audit.md` | 15,739 / 102 | status; historical; 2026-12-27; upd 2026-12-27; cross-platform | Pre-PR-2.3-merge re-audit: HookPipeline×parallel, parse-once, seams, rollback, hygiene, doc corrections (`:10-102`). | Frontmatter `status: historical`; banner `:11-19` says snapshot, errata after implementation. Intentional historical. |
| `docs/status/read-offset-decision-brief.md` | 9,016 / 150 | status; active; 2026-12-25; upd 2026-12-27; cross-platform | Decision brief D3: `read.offset` base & line selectors; APPROVED Option C (strict 1-based + selectors) (`:10-16`, decision `:145-150`). | Closed decision brief; body §§2–4 historical per README `:92`. Not stale. |
| `docs/status/review-registry.md` | 43,577 / 574 | status; active; 2026-12-25; upd 2026-12-27; android | Consolidated audit finding ledger across crates/modules; Gate 0 status, verified-closed list, open findings grouped by crate (`:10-574`). | Ledger text historical by design (`:12-15`: "open unless a later fix batch resolves them; check code before acting"); `Verified-closed since Gate 0` at `:314`. Likely stale if read as live defect list; verify code. |
| `docs/status/router-cpa-update-2026-12-27.md` | 8,720 / 164 | status; active; 2026-12-27; upd 2026-12-27; router | CPA v8.1.38 update + router model fetch/token accounting work and evidence (`:10-164`). | **likely stale:** `:12-14` says "Worktree status: in progress — review CHANGES open, not committed, not pushed"; current git shows `bbb1207f feat(router): update CLIProxyAPI to v8.1.38 and fix model/token accounting` landed 2026-12-27, plan baseline lists `bbb1207f` (`plan:11-15`), and Post-Wave-2 CPA patches 0006/0007 landed (`plan:541-545`). `:81` re-review pending also stale. |
| `docs/status/scout-dossier-6-vcs-forges-licenses.md` | 14,013 / 50 | status; active; 2026-12-27; upd 2026-12-27; cross-platform | Scout-6: `pi-vcs` gix-vs-CLI, OMP forge/ssh contracts, licenses/D83 (`:10-50`). | Imported snapshot at `c12685db974b`; historical facts about pi-vcs at that SHA (note `Cargo.toml` gix 0.85 at dossier time; PR 2.5 bumped gix 0.91 `b1543585` — expected drift; cite plan `:458-466` not dossier for current). |
| `docs/status/scout-dossier-7-android-adapters-shell.md` | 15,387 / 83 | status; active; 2026-12-27; upd 2026-12-27; android | Scout-7: Android adapters (`paths/workspace/file_search/shell/web_search/router/store/bridge`) + `pi-{shell,walker,sys,iso}` (`:10-83`). | Snapshot dossier at `c12685db`; historical research; see Scout-7 notes. |
| `docs/status/scout-dossier-8-omp-reuse-mcp-subagents.md` | 15,624 / 51 | status; active; 2026-12-27; upd 2026-12-27; core | Scout-8: Rust reuse (MCP rmcp, skills, memory, hooks, ArtifactStore), OMP TTSR/Task/Hub/yield, eval `@tool`/streaming-output (`:10-51`). | Snapshot research at `c12685db`; MCP/skills/etc. still future phases; consistent with plan Phase 2/3 (`plan:592-668`). |
| `docs/status/scout-dossier-9-agent-app-ui-lifecycle.md` | 12,443 / 53 | status; active; 2026-12-27; upd 2026-12-27; android | Scout-9: agent-app UI/lifecycle: durableSeqOrNull, AgentService/FGS, VM→RPC seam, composer/picker, `:router` bridge, gaps (`:10-53`). | Snapshot at `c12685db`, tree clean then; current tree differs (dirty + 3 commits). Historical snapshot. |
| `docs/status/scout-dossier-10-dirty-tree-quality.md` | 10,970 / 175 | status; active; 2026-12-27; upd 2026-12-27; core | Scout-10: tree clean snapshot at `c12685db` + quality anchors (`args: Value` re-parsing per tool, flaky/#[ignore] tests) (`:10-175`). | Snapshot; `:17-30` clean-tree claim and `:31-72` stale-doc flag described then, superseded by later commits (dirty tree now). `.rs` anchors useful; reconcile with Post-Wave-2 typed `ParsedArgs` (`plan:533-539`, `ports.rs:1149-1230`). |
| `docs/status/subagent-portability-analysis.md` | 8,071 / 147 | status; active; 2026-12-27; upd 2026-12-27; core | Research: subagent portability/Scheduling, Reuse-First Gate recommendation B (pull forward critical slice) (`:10-147`). | Research only, "требует одобрения пользователя" (`docs/README.md:69`); plan already schedules PR 4.0 early slice 4.7a (`plan:553-565`). Consistent. |
| `docs/status/ui-scroll-cards-audit-2026-12-28.md` | 18,619 / 106 | status; active; 2026-12-28; upd 2026-12-28; android | Read-only UI audit dossier at HEAD `c2497468`: scroll/structure A1–A8, cards B9–B21, ambiguities, extra defects (`:10-106`). | **likely stale (pre-fix snapshot):** UI batch `d0c57869..ccdd905d` fixed findings after `c2497468`; code checks confirm item 5 premise (StreamingDock) removed (`cb6a57e0`; grep 0 hits) and item 21 spacing fixed (`RichContent.kt:~410-414` uses `\u2009`). Remaining ambiguities/extra defects need re-check if used. Historical evidence for normative spec (`docs/specs/chat-ui-design-system.md:12-14`). |
| `docs/status/unified-continuation-plan.md` | 39,549 / 724 | status; active; 2026-12-27; upd 2026-12-27; cross-platform | Master forward plan: working mode, hard boundaries, Reuse-First Gate, verification gates, fixed decisions, roadmap Phase 1–3, current state/next step (`:10-724`). | **likely stale only at its last status block:** `:716-720` says "Chat UI design-system PR in progress ... commits (a) Rust+docs, (b) Kotlin"; tree now has 3 commits `601eac89`/`4e219c8f`/`478930f3` (S/D done, C in flight elsewhere). Rest matches git history/closed PRs. |

### 1.3 Per-doc heading outline with line anchors (Pass 1 `grep -n '^#'`)

#### `docs/README.md` (131 lines)
- `:10` `# Документация aragent`
- `:21` `## Статусы`
- `:34` `## Нормативные`
- `:54` `## Действующие проекты, исследования и статус`
- `:84` `## Закрытые решения и исторические записи`
- `:95` `## Архив`
- `:120` `## Правила обновления`

#### `docs/architecture/improvement-roadmap-vs-original.md` (209 lines)
- `:10` `# Дорожная карта улучшений vs оригинала`
- `:30` `## Батч I — мёртвые концы и корректность (делать первыми)`
- `:49` `## Батч II — инструменты (по ценности)`
- `:67` `## Батч III — производительность (measure-first)`
- `:77` `## Батч IV — условные фичи (только с названным триггером)`
- `:90` `## Батч V — документация (аудит history://VagueHorse)`
- `:115` `## YAGNI-reject — явно, с причиной и триггером переоткрытия`
- subheads `:121` Loop/context/compaction; `:137` Инструменты; `:158` Wire/providers; `:169` Сессии/стора; `:182` UI; `:196` Perf/документация

#### `docs/architecture/minimal-agent-router-implementation.md` (2,809 lines; selected top-level/subheads)
- `:10` `# Реализация aragent-engine с точечным переиспользованием`
- `:37` `## 1. Принцип изменений`; `:58` `## 2. Изменения существующих файлов (исчерпывающий список)`
- `:84` `## 3. Rust-часть: файлы и ответственность` (`:86` 3.1 engine; `:115` 3.2 android; `:152` 3.3 writer-lease/actor; `:200` 3.4 turn/tool)
- `:225` `## 4. Хранилище, workspace, shell, router` (`:227` JSONL; `:246` Workspace; `:264` Shell; `:288` RouterModelGateway; `:342` Policy/approval)
- `:359` `## 5. Протокол host ↔ UI`; `:407` `## 6. JNI`; `:423` `## 7. Android agent-app, :core:chat-ui, :core:router-ui` (`:425` 7.1; `:443` 7.2; `:534` 7.2.1 borrowed UI patterns; `:579` 7.3 Router; `:592` 7.4 Activity/UI/Service; `:768` 7.5 stability/typed boundaries)
- `:796` `## 8. Конфигурация runtime v0`; `:822` `## 9. Stepping-порядок`; `:846` `## 10. CI (agent/main)`; `:923` `## 11. Проверки и критерии`; `:955` `## 12. Что не делать`; `:978` `## 13. Решения`
- `:1019` `## 14. Отступления от задуманного и недоделки (2026-12-22)` with subheads `:1024` budget/router, `:1036` context assembly, `:1056` models metadata, `:1072` interface, `:1086` backend/UI split, `:2092` unfinished (2026-12-25), `:2241` process/UI rules, `:2299` Ask/router hardening + UI QA, `:2403` streaming/cards/indents, `:2431` streaming scroll/render/truncation (plus later §14 entries after 2431, not enumerated here)

#### `docs/architecture/minimal-agent-router.md` (573 lines)
- `:10` `# Минимальный агент с роутером`
- `:52` `## 1. Минимальный объём (v0)`; `:73` `## 2. Архитектура v0`; `:133` `## 2.1 Уровни кода и стабильность типов`; `:165` `## 3. Дерево новых единиц и изоляция`; `:205` `## 4. Доменная модель и формат журнала` (`:207` 4.1 Типы; `:221` 4.2 JSONL)
- `:247` `## 5. Порты L1 и адаптеры L3`; `:262` `## 6. Runtime и один turn`; `:298` `## 7. Инструменты, workspace и политика`; `:334` `## 8. Роутер и модель`; `:380` `## 9. Протокол host ↔ UI/JNI`; `:437` `## 10. Android host и минимальный UI`; `:505` `## 11. Инварианты и краевые случаи`; `:524` `## 12. Тесты и этапы реализации`; `:548` `## 13. Решения`

#### `docs/archive/consolidated-audit-and-research.md` (672 lines)
- `:10` `# Consolidated audit and research handoff`; `:67` `## 1. Inputs and verification status`; `:209` `## 2. Decision brief` (`:211` D1; `:236` D2; `:270` D3; `:293` D4); `:326` `## 3. Current batch (historical snapshot 2026-12-25)`; `:367` `## 4. Legacy stack audit`; `:385` `## 5. Deferred global research backlog`; `:419` `## 6. Independent security audit`; `:479` `## 7. Remaining known items in review registry`; `:508` `## 8. Planner handoff`; `:544` `## 9. External architecture proposal`; `:601` `## 10. User-confirmed plan corrections` (`:606` 10.1 Wave sequence; `:644` 10.2 Six extension seams)

#### `docs/archive/large-work-plan.md` (337 lines)
- `:10` `# Large deferred-work plan`; `:36` `## Package rules`; `:47` `## Streams and dependencies`
- Streams: `:69` L1; `:90` L2; `:105` L3; `:131` L4; `:148` L5; `:163` L6; `:171` L7; `:186` L8; `:204` L9; `:221` L10; `:235` L11; `:251` `## Global research backlog`; `:277` `## Decisions (2026-12-25)`; `:319` `### Six extension seams for Wave C`

#### `docs/contracts/cross-os-exec-pipeline.md` (111 lines)
- `:10` `# Кросс-платформенный пайплайн...`; `:19` `## 1. Фактическая база в коде`; `:32` `## 2. Единый 7-стадийный пайплайн (S0 -> S6)`; `:55` `## 3. Матрица платформ, fallback и лицензионные границы`; `:68` `## 4. Минимальный стык в Rust (crates/pi-sys)`

#### `docs/contracts/execution-contract.md` (219 lines)
- `:10` `# Исполнение: контракт runtime...`; `:16` `## Назначение`; `:20` `## Вызов инструмента`; `:32` `## Долгая работа`; `:40` `## Shell и FS`; `:50` `## Запись и integration`; `:58` `## Восстановление`; `:69` `## Донорские срезы`; `:79` `## Протокол движка и встроенные инструменты (фактическая поверхность)`; `:120` `### PR 2.3 edit details`; `:155` `### PR 2.4 hooks, TTSR and compaction`; `:216` `## Proof до принятия реализации`

#### `docs/contracts/provider-mcp-contract.md` (74 lines)
- `:10` `# Provider/MCP: контракт интеграции`; `:16` `## Назначение и разрез`; `:20` `## Provider flow`; `:34` `## MCP lifecycle и границы`; `:65` `## Состав переносов`; `:72` `## Проверки перед принятой реализацией`

#### `docs/decisions/architecture-decisions.md` (726 lines)
- `:10` `# Решения по архитектуре самостоятельного агента`; `:20` `## Целевой слой 2026-11-29 (карта журнала)`; `:47` `## Принято`
- D01–D57 headings visible at `:49,53,57,61,69,77,81,85,89,93,97,101,105,113,119,125,133,139,145,149,159,167,171,179,185,189,195,205,213,223,231,235,239,243,247,251,255,261,265,269,273,279,285,289,295,299,303,309,317,325,333,337,343,347,355,361,365` (and continues to D83/D97; only first 60 headings extracted in Pass 1). Key replacements note at `:14-18`; D01 `:49`, D04 `:69`, D07 `:85`, D16 `:125`, D20 `:159`, D26 `:189`, D39 `:265`, D47 `:303`, D52 `:337`, D54 `:347`, D55 `:355`, D57 `:365`. `:489` session/agents decision text; `:493` OutputIdAllocator decision; `:610` drift/backlog note.
- Full heading list beyond `:365` not reprinted; use `grep -n '^### D' docs/decisions/architecture-decisions.md` when editing decisions.

#### `docs/decisions/omp-discussion-2026-11-29.md` (305 lines)
- `:10` `# Сравнение arag и OMP...`; `:29` `## Цель и способ работы`; `:35` `## Согласованное: запуск и команды`; `:46` `## Согласованное: конфигурация и AGENTS.md`; `:62` `## Согласованное: модели и endpoint`; `:92` `## Согласованное: цикл, инструменты и отмена`; `:166` `## Подтверждённые ориентиры для продолжения`; `:174` `## Остающиеся открытые вопросы`
- Open questions subheads: `:183` Общее; `:187` Запуск/CLI; `:193` Конфигурация; `:199` Модели/endpoint; `:206` Цикл/контекст/compaction; `:212` Сессии/стора; `:222` Инструменты; `:228` Субагенты/Agent Hub; `:234` Безопасность/trust/hooks; `:240` Протоколы/расширения; `:246` Мультимодальность; `:252` Системный промпт; `:258` Тестирование/распространение; `:264` `## Подтверждённые важные отличия цели и текущего кода`; `:297` `## Границы неизвестного`

#### `docs/specs/chat-ui-design-system.md` (255 lines)
- `:10` `# Chat UI Design System`
- `:20` `## 1. Лента и ключи`; `:35` `## 2. FollowState (состояние доводки к концу)`; `:58` `## 3. Активность: единственный владелец`; `:72` `## 4. Анимации (бюджет кадра 11.1 мс @ 90 Гц)`; `:87` `## 5. Вложенный скролл и softFollow`; `:99` `## 6. Карточки: пять архетипов и ToolCardSpec`; `:114` `### Единая 3-слотовая шапка (высота строки 34–36dp)`; `:128` `### Правила по инструментам (Слот 3 / тело, zero-duplication)`; `:154` `### Проектор и шум`; `:164` `## 7. Контракт ToolDetails (Rust → Kotlin)`; `:193` `## 8. Компоновка 392dp, ритм, полосы`; `:214` `## 9. Меню, диалоги, листы`; `:246` `## 10. Рознь и проверки`

#### `docs/status/agent-registry.md` (279 lines)
- `:10` `# Реестр агентов`; `:14` `## Исследования (scout, read-only)`; `:81` `## Реализации (изолированные срезы)`; `:216` `## Ревьюеры (по областям)`; `:254` `## Батчи 2026-12-25/26 (Wave A–C, UI-контейнеры, docs)`

#### `docs/status/audit-wave0-2-linux-env-2026-12-27.md` (162 lines)
- `:10` `# Аудит rust-agent...`; `:18` `## 1. Дельта 76021cbe..HEAD и статус Волн 0–1` (`:22` checklist status; `:47` seams under OMP transfer); `:56` `## 2. Инфраструктура исполнения, ФС и AST` (`:58` pi-shell; `:67` aragent-android shell/paths; `:73` pi-ast; `:79` pi-walker; `:86` Gradle/packaging); `:95` `## 3. CPA-стыки и кандидаты на перенос` (`:97` OpenCode Go key; `:104` reasoning_effort/thinking/search; `:110` ready implementations); `:127` `## 4. Тесты и гейты`; `:142` `## Ключевые файлы (до 10)...`; `:155` `### Repomix`
- Key fact `:130`: `python3 scripts/enumerate-contracts.py --check` exit 0 (`15/15 methods`, `14/14 tools` at audit time `bd8e259ec6`).

#### `docs/status/cache-tokens-audit-2026-12-28.md` (105 lines)
- `:10` `# Аудит кэш-токенов...`; `:15` `## Цепочка (фактические поля и якоря)`; `:52` `## Семантика OMP (свежий ~/omp-ts-latest)`; `:69` `## Расхождения (severity · класс · точка фикса)` (D1 `:71-76`; D2 `:77-80`; D3 `:81-84`; D4 `:85-88`; D5 `:89-90`; D6 `:91-92`? actually D6 `:92-94`, D7 `:94`?; D8 `:96-98` — see exact lines from file if editing); `:95` `## Device-pending`; `:105` `**Итог:**` recommendation D1→D2→hardening D3.

#### `docs/status/chat-containers-unification.md` (588 lines)
- `:10` `# Унификация контейнеров чата`; `:27` `## 1. Цель: нормы контейнеров (подтверждено 2026-12-26)`; `:88` `### 1.0 Принцип...`; `:116` `### 1.1 Плоская модель тул-блока (supersedes связанные контейнеры)`; `:155` `### 1.2 Правила по инструментам`; `:200` `### 1.3 Ответы агента`; `:225` `### 1.4 Факты: компактный инвентарь (Цель)`; `:246` `### 1.5 Вертикальные полосы и настраиваемые цвета`; `:287` `## 2. Цель vs Факт: что уже есть, что pending`; `:358` `## 3. Факт: бэкенд-исследование (OMP TS vs текущий код)`; `:363` `### 3.1 read`; `:393` `### 3.2 bash`; `:417` `### 3.3 edit`; `:434` `### 3.4 Открытые решения бэкенда`; `:448` `### 3.5 Вне workspace: абсолютные пути (future)`; `:454` `## 4. Порядок работ (план и статус)`; `:481` `## 5. Реестр всех решений по этой задаче`; `:580` `## 6. Приёмка`

#### `docs/status/deferred-implementation-plan.md` (993 lines)
- `:10` `# Deferred implementation plan (Waves A-C, post-Gate 0)`; `:39` `## Current status (2026-12-27, pushed through 76021cbe; CI green)`; `:126` `## Batch status (historical 2026-12-26, HEAD 242c61b7 + docs)`; `:304` `## Goal and non-goals`; `:316` `## Gate 0 — DONE (closed at 443716d2)`; `:341` `## Process gates (every package)`; `:355` `## Wave A — system tails and temporary baselines (A0–A7 DONE)`
- Wave A packages: `:357` A0; `:380` A1; `:414` A2; `:424` A3; `:434` A4; `:444` A6; `:462` A7
- `:489` `## Wave B — decided packages and briefs`: `:491` B1 D4 strict v1 DONE; `:511` B2 D1 B+ router bridge DONE; `:550` B3 D2/D3 briefs DONE (decisions approved)
- `:554` `## Wave C — structural refactor and seams (corrected graph)`: `:556` C1a; `:581` C1b-1 DONE; `:604` C1b-2a DONE (TypedTool split to C1b-2c); `:626` C1b-2c DEFERRED; `:639` C1b-2b DONE; `:648` C1c DONE; `:688` C1d DONE; `:718` C2; `:730` C3; `:738` C4 DONE; `:750` C4b DONE; `:777` C5 DONE; `:790` C6; `:802` C7 DONE; `:823` C8 L11a DONE / L11b pending
- `:853` `## Critical path and parallelization`; `:905` `## Risks and open decisions`; `:943` `## Evidence`

#### `docs/status/edit-modes-design.md` (535 lines)
- `:10` `# Режимы edit...`; `:18` `## 1. Границы решения`; `:38` `## 2. Факт: что уже передаётся модели сейчас`; `:67` `## 3. Корректировка существующих model-facing форматов`
- `:69` 3.1 `edit` replace; `:101` 3.2 `apply_patch` (D6 принят); `:121` 3.3 `write`; `:129` 3.4 `edit` mode `patch`; `:151` 3.5 `edit` mode `hashline`; `:204` 3.6 `edit` mode `sloppy`; `:210` 3.7 `ast_edit`
- `:227` `## 4. Все режимы и фазы реализации` (`:229` table; `:240` Фаза A; `:260` Фаза B hashline; `:276` Фаза C patch JSON/fuzzy; `:285` Фаза D sloppy); `:291` `## 5. Единый typed output/details`; `:323` `## 6. Hashline v1: спецификация`; `:380` `## 7. Роутинг под модели/семейства (документация, НЕ код)`; `:403` `## 8. Решения и открытые пункты`; `:451` `## 9. Приёмка реализации (когда начнётся)`; `:465` `## 10. Исторический снимок обсуждения apply_patch` (`:472` facts; `:495` variants; `:503` caveats; `:523` anchors)

#### `docs/status/eval-magics-decision-brief.md` (138 lines)
- `:10` `# Decision brief D2...`; `:29` `## 1. Essence and goal`; `:43` `## 2. Current active behavior; frozen boundary`; `:74` `## 3. Temporary baseline already scheduled`; `:102` `## 4. Options`; `:111` `## 5. Security, compatibility, implementation scope`; `:132` `## 6. Decision (2026-12-26)`

#### `docs/status/file-icons-research.md` (134 lines)
- `:10` `# File/language icons`; `:16` `## 1. OMP TS behaviour`; `:42` `## 2. Candidate VS Code-grade packs (license verified)`; `:55` `## 3. Recommendation`; `:80` `## 4. Integration surface (proposed, not implemented)`; `:100` `## 5. Additional scout evidence`

#### `docs/status/implementation-plan.md` (362 lines)
- `:10` `# Preliminary implementation plan...`; `:24` `## Актуальный план` (`:33` order; `:76` rules; `:84` notes); `:117` ``### `arag doctor` — предлагаемый функционал``; `:136` `## 0. Цель и не-цели`; `:142` `## 1. Владельцы состояния`; `:158` `## 2. Donor cuts` (`:160` 2.1 Loop; `:168` 2.2 Session owner; `:176` 2.3 Tools/host shims; `:180` 2.4 execution; `:188` 2.5 code-analysis); `:192` `## 3. Сквозной путь...`; `:210` `## 4. Вертикальные срезы` (S1 `:214`; S2 `:221`; S3 `:228`; S4 `:236`; S5 `:244`; S6 `:250`; S7 `:259`; S8 `:264`; S9 `:269`; S10 `:275`; S11 `:281`; S12 `:289`); `:294` `## 5. Library candidate gates`; `:313` `## 6. Отложенные решения`; `:332` `## 7. Реальные конфликты`; `:343` `## 8. Evidence`; `:355` `## 9. Critical gaps`

#### `docs/status/omp-hashline-reuse-decision.md` (505 lines)
- `:10` `# OMP hashline reuse decision — Reuse-First Gate (PR 2.3)`; `:197` `## 1. Local slices and provenance`; `:222` `## 2. Three-point comparison` (`:224` 2.1 dependencies; `:277` 2.2 adaptation/seam; `:306` 2.3 lost edge cases); `:371` `## 3. Decision: A vs B`; `:398` `## 4. Ported sources, test vectors, license`; `:447` `## 5. Deferred wiring`; `:469` `## 6. Implementation status`

#### `docs/status/omp-settings-ui-reference-2026-12-27.md` (117 lines)
- `:10` `# OMP 19.8.14 settings UI — concise reference`; `:27` `## Catalog summary`; `:55` `## Catalog mechanics worth mirroring`; `:83` `## Relevance to rust-agent PR 4.6`

#### `docs/status/omp-ts-version-diff-2026-12-27.md` (128 lines)
- `:10` `# OMP TS/Rust version diff...`; `:27` `## 1. TS hashline 18.0.9 → 18.1.5: zero substantive changes`; `:43` `## 2. Official Rust hashline: v19.8.14 vs upstream main` (`:53` divergences; `:70` 3. `edit_variants` audit; `:86` External donors); `:92` `## 4. Agent ownership & exact update tasks`; `:101` `## Exact commands/anchors used` (`:104`, `:110`, `:115`, `:122`)

#### `docs/status/opencode-settings-analysis.md` (173 lines)
- `:10` `# OpenCode web — Settings...`; sections `:19` 1 Каркас; `:28` 2 preferences; `:84` 3 notifications; `:90` 4 experimental; `:95` 5 extensions/plugins/providers; `:105` 6 secrets; `:115` 7 projects/servers/workspaces; `:121` 8 shortcuts; `:125` 9 about; `:129` 10 defaults/validation; `:143` 11 save/apply/persistence; `:151` 12 API/auth; `:158` 13 UX patterns/gaps; `:163` 14 relevance for rust-agent; `:172` 15 what remains uncheckable

#### `docs/status/patterns.md` (77 lines)
- `:10` `# Паттерны кода и UI`; `:14` `## UI: токены и типографика`; `:24` `## Backend (Rust)`; `:38` `## Usage-семантика токенов`; `:46` `## UI: лента, дайджест и навигация`; `:57` `## Дизайн-паттерны чата (2026-12-24, supersede)`; `:61` `## Унификация контейнеров чата (2026-12-26, supersede)`

#### `docs/status/pr15-pr23-implementation-summary.md` (545 lines)
- `:10` `# Сводка реализации: PR 1.5 → PR 2.3 ...`; `:53` `## 0. Инвентаризация коммитов` (`:55` PR1.5; `:67` PR2.1; `:86` PR2.2; `:95` PR2.3); `:108` `## 1. PR 1.5` (`:110` done; `:134` files; `:143` tests/CI; `:156` docs); `:161` `## 2. PR 2.1` (`:163` done; `:270` tests; `:285` docs); `:293` `## 3. PR 2.2` (`:295` done; `:333` files; `:340` tests; `:347` docs); `:361` `## 4. PR 2.3 — landed` (`:363` 4.1 atomic_write; `:388` 4.2 Engine PR 2.3); `:417` `## 5. In-progress / uncommitted / not-yet-landed` (`:419` 5.1; `:428` 5.2; `:436` 5.3 PR 2.4/2.5 not started); `:455` `## 6. Сквозные инварианты`; `:468` `## 7. Проверенные пробелы`; `:517` `## 8. Источники`; `:538` `## Addendum (2026-12-27): PR 2.4 supersedes §5.3`

#### `docs/status/pr23-pre-merge-re-audit.md` (102 lines)
- `:10` `# Re-audit...`; `:27` `## 1. HookPipeline vs parallel batches`; `:43` `## 2. ValidatedCall parse-once`; `:56` `## 3. PR 2.3 seams`; `:72` `## 4. Rollback edge cases`; `:81` `## 5. Process/hygiene`; `:92` `## Расхождения с прошлым отчётом`; `:99` `## Требуемые правки доков/планов`

#### `docs/status/read-offset-decision-brief.md` (150 lines)
- `:10` `# Decision brief D3...`; `:29` `## 1. Essence and goal`; `:44` `## 2. Current active behavior; frozen boundary`; `:89` `## 3. Temporary baseline already scheduled`; `:116` `## 4. Options`; `:123` `## 5. Compatibility, implementation scope, risks`; `:145` `## 6. Decision (2026-12-26)`

#### `docs/status/review-registry.md` (574 lines)
- `:10` `# Consolidated audit finding registry`; `:17` `## Gate 0 batch status`; `:41` `## Wave A/B package status`; `:314` `## Verified-closed since Gate 0 (2026-12-26)`; `:391` `## crates/aragent-engine`; `:424` `## crates/aragent-android`; `:445` `## crates/pi-shell`; `:455` `## android/agent-app and android/core/{ui,router-ui,nativebridge}`; `:477` `## android/core/chat-ui`; `:490` `## Legacy android/feature/*`; `:496` `## Related chunk summaries`; `:502` `## Architecture and pattern findings`; `:508` `### Architecture`; `:537` `### UI/UX architecture`; `:557` `### Patterns and design`

#### `docs/status/router-cpa-update-2026-12-27.md` (164 lines)
- `:10` `# CPA v8.1.38 update, model fetch and token accounting`; `:16` `## 1. CPA source update`; `:60` `## 2. Router model fetch and token accounting`; `:118` `## 3. Additional scout evidence`

#### `docs/status/scout-dossier-6-vcs-forges-licenses.md` (50 lines)
- `:10` `# Scout-6...`; `:16` `## 1. Local crates/pi-vcs — gix-first, CLI escape hatch, no jj`; `:32` `## 2. Upstream OMP (a5437f9f): crates/vcs + TS forge/ssh`; `:45` `## 3. Licenses: deny.toml / about.toml / D83 / APK`

#### `docs/status/scout-dossier-7-android-adapters-shell.md` (83 lines)
- `:10` `# Scout7 Android adapters + pi-{shell,walker,sys,iso}`; `:15` paths.rs ContainedRoot; `:21` workspace.rs AppPrivateWorkspace; `:26` file_search.rs WalkerFileSearch; `:31` shell.rs PiShellAdapter; `:37` web_search.rs GatewayWebSearch; `:42` router/tls.rs; `:45` router/sse.rs; `:49` store/journal.rs; `:55` bridge.rs Bridge; `:59` pi-shell shellMinimizer; `:65` pi-walker find backend; `:70` pi-sys; `:74` pi-iso; `:79` fastproot / gaps

#### `docs/status/scout-dossier-8-omp-reuse-mcp-subagents.md` (51 lines)
- `:10` `# Scout8...`; `:15` `## 1 MCP rmcp 3.9.0 → aragent-android?`; `:23` `## 2 Rust reusable (pi-agent+aragent)`; `:31` `## 3 OMP19.8.14 TTSR/rules (b5d5)`; `:37` `## 4 OMP Task/Hub/yield/structured (b5d5)`; `:43` `## 5 OMP eval/js @tool + streaming-output (b5d5)`; `:50` `## 6 Gaps`

#### `docs/status/scout-dossier-9-agent-app-ui-lifecycle.md` (53 lines)
- `:10` `# Scout-9...`; `:15` `## 1. durableSeqOrNull — 5 variants`; `:20` `## 2. AgentService (:server)`; `:30` `## 3. VM→RPC`; `:35` `## 4. Composer / picker / digest`; `:46` `## 5. :router bridge — start/restart/status; 4 GB notes`; `:52` `## Gaps (grep-verified absences)`

#### `docs/status/scout-dossier-10-dirty-tree-quality.md` (175 lines)
- `:10` `# Scout-10: dirty tree + quality anchors`; `:17` `## 1. Working tree: CLEAN`; `:31` `### omp-hashline-reuse-decision.md — tracked, not untracked`; `:73` `## 2. args: Value re-parsing` (`:79` seam; `:100` per-tool anchors); `:123` `## 3. Flaky / unstable test anchors` (`:125` task_process_kill; `:135` process_contracts; `:147` documented past flake; `:157` all `#[ignore]` non-vendor = 5); `:171` `## Gaps / not verified`

#### `docs/status/subagent-portability-analysis.md` (147 lines)
- `:10` `# Subagents portability and scheduling (research only)`; `:15` `## Findings`; `:43` `## Recommendation: (B) pull forward only a critical slice`; `:102` `## Appendix: scout evidence details`

#### `docs/status/ui-scroll-cards-audit-2026-12-28.md` (106 lines)
- `:10` `# Аудит чата... (HEAD c2497468)`; `:20` `## A. Scroll / structure`; `:46` `## B. Cards`; `:87` `## Needs orchestrator decision (ambiguities)`; `:98` `## Extra defects spotted (file:line only)`

#### `docs/status/unified-continuation-plan.md` (724 lines)
- `:10` `# Master plan — Plan Sync, PR 2.4 → Core, External Tracks`; `:27` `## Stage 0 — Plan Sync (this commit)`; `:39` `## Mandatory working mode`; `:88` `## I. Hard architectural boundaries (violation = PR rejection)` (`:90` 1 engine portability; `:98` 2 Android profile; `:110` 3 Adaptive RAM; `:121` 4 Binder budgets; `:130` 5 Crypto/Termux; `:136` 6 Security/secrets/hooks; `:156` 7 License gate D83); `:168` `## II. Reuse-First Gate (permanent rule for every PR)`; `:208` `## III. Mandatory verification gates on every PR`; `:227` `## IV. Fixed product and architectural decisions`; `:348` `## V. Roadmap`
- Roadmap: `:350` Completed baseline; `:395` Phase 1 — Close Wave 2 (PR 2.4 `:397`, PR 2.5 `:452`, Post-Wave-2 Audit `:519`); `:551` Phase 2 — Local Core expansion (`:553` PR 4.0 early slice 4.7a; `:566` PR 4.1; `:579` PR 4.2; `:592` PR 4.3; `:602` PR 4.4; `:611` PR 4.5; `:621` PR 4.6); `:636` Phase 3 — External tracks (`:638` Track A Linux Env fastproot; `:651` Track B external providers; `:660` Track C subagents/Agent Hub; `:669` Track D hybrid self-hosted/SSH/forge); `:682` `## Current execution state / next step`

(Remaining docs outlines: `docs/README`-style statuses already covered; all 39 files are present in tables above. Every heading line was collected by `grep -n '^#\{1,3\} '` in Pass 1; for files whose later headings exceeded the first 60 lines of grep output, use `grep -n '^#' <file>` as noted.)

---

## 2. `unified-continuation-plan.md` — Current State Summary

### 2.1 Plan baseline and governing zone

- Plan baseline recorded as `HEAD 571bae1a` plus PR 2.3/UI/router/docs commits (`docs/status/unified-continuation-plan.md:12-19`).
- `fastproot` source is `~/tmp/fastproot`, never vendored (`:19`).
- Plan declares itself authoritative continuation plan replacing earlier Wave 1.5–4 text; `status/omp-hashline-reuse-decision.md` remains detailed hashline decision record; `status/chat-containers-unification.md` remains normative UI detail record (`:21-25`).
- Mandatory working mode (`:39-86`): one PR per iteration in strict order `PR 2.4 → PR 2.5 → Post-Wave-2 Audit → Phase 2 PRs 4.0–4.6 → External Tracks A–D`; no next PR until current has double self-review, green CI, verified APK `.sha256`; verify touched code at HEAD; CI is first compiler; no heavy local builds; double self-review (Pass 1 compile/API/contract; Pass 2 edge/security/UX); independent reviewer gate APPROVE/APPROVE-WITH-NITS; after green CI confirm both `android-apk.yml` and `docs-lint.yml`, download APK with command at `:71`, verify `.sha256`, record SHA/run/APK, mark PR closed; docs/hygiene; frozen zones list at `:79-82`; ask user only on real blocker or code conflict.

### 2.2 Closed PRs (with anchors)

| PR / batch | Status & commits | Verification / notes | Anchor |
|---|---|---|---|
| Waves 0–1 closeout | closed at `bd8e259e` | CI gates (`android-unit-tests` in `agent-apk.needs`, `-p pi-ast` nextest, DTO/contract checks), Android fixes, RU parity, Rust core fixes, docs synced | `unified-continuation-plan.md:350-362` |
| PR 1.5 | **closed** `f431a3a3` | generated `AgentEvent` DTO migration; malformed `ask.requested` cancelled; dead `isDurableEventType` removed; pi-ast Kotlin/Java tag-query/RepoMap tests; CI `--features android-grammars`; CI `52019281475`; APK verified | `:359-362` |
| PR 2.1 | **closed** `7987624f` | `ValidatedCall`, `Workspace`, `guest_mount`, bounded `read_whole`, layered hook pipeline L0–L3, actor/batch wiring, cache-only usage fix, UI alignments; reviewers `RevPr21Android`/`RevPr21CoreFix`/`RevUiPr21Final` approved after nits; CI `52041711703` | `:363-367` |
| PR 2.2 | **closed** `90ed1608` | structured `GrepOutput`/`AstGrepOutput`/`GlobOutput`; shared brace/escape `;` splitter in `args.rs`; global skip/limit; `FollowLinks::Never`; typed ports without string sentinels; reviewer `RevPr22` APPROVE; CI `52049014384` + docs-lint `52049014449` | `:368-372` |
| PR 2.3 | **landed and pushed** `2cf4825d`, `7247eb86`, `bd3870a9`, `d444a7206f`, `c9a759b8c5`, `b2937a95`, `fc3235fd`, `5becb880`, `571bae1a` | shared `atomic_write`; `DecodedText`/`EditEngine`/`VirtualWorkspace` prepare-all + compensating rollback; `apply_patch {input}` + permanent `patch` alias; OMP-compatible `xxh32` content tags & mode restore; full 11-file hashline port (Option B; `pi-ast` `core-grammars` dep); `edit_variants` parity; hashline review fixes (BOM, regex parity, read metadata notices, write-prefix filtering, block-in-snapshot resolution, head/tail drift warning, cancellation). Reviewer `RevHashlineFresh` CHANGES; fixes pushed; `RevHashlineFixes` re-review pending at that writing; CI docs-lint `52088790891` success; Android APK `52088790835` tracked | `:373-394` |
| UI/router batch | **landed** `2229019d` (chat UI polish, streaming timeline/tool cards); `bbb1207f` (CLIProxyAPI v8.1.38 update + router model/token accounting); `571bae1a` fixed status slot `ChatStatusBarIndicatorSlotWidth = 24.dp` + `ChatStatusBarSlotTest` | `docs/status/omp-hashline-reuse-decision.md` records hashline provenance | `:393-394`, `:5-19` |
| PR 2.4 | **CLOSED** `cb93ba5d..665ef4ecee`, integration fixes `35ad7f15be` and `665ef4ecee` | verified on combined green CI `52121037351` (`32801670`), APK `~/apk/agent-32801670/agent-app-release.apk` (62,832,640 B, sha256 `573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`). All five items landed: HookPipeline × parallel `Shared`; StagingStore D7 + removal internal `ast_edit {op}`; L3 Stream Rules TTSR; `compaction.rs`; `edit_core` tails | `:397-451` |
| PR 2.5 | **CLOSED** `631e69ba..80c6350e` + CI/CSPRNG fixes `8c00d5d3`..`32801670` | all packages review-approved (WP-0, WP-1a, WP-1b, WP-2a, WP-2b, WP-3, WP-4, gix); verified on green CI `52121037351` (`32801670`, same APK sha256). Landed: gix 0.91 `b1543585`; seams + RAM profile; SnapshotStore core; minting `[path#TAG]`; `pi-vcs` hardening; `AndroidGitPort` + read-only `git` tool (15th tool) + per-turn checkpoint hook; SessionMeta fields; native git ELF build script/CI/provisioning (D83). Deferred within scope: undo-log outside Git (rewind outside repo restores journal only — fail-closed, no file undo); network git via ELF (clone/fetch/push) + Keystore-token injection; `find` tool (Wave 4/PR 4.2) | `:452-518` |
| Post-Wave-2 Audit PR | **CLOSED** `9e2a0891..848abaec`, incl. `18f5427c`, CI fixes `33fd0e00`, `output_modalities` passthrough `848abaec` | fresh reviewer `RevPostWave2`: REQUEST-CHANGES → fixes → APPROVE-WITH-NITS. Green CI run `52158757306` (`848abaec`, all 10 jobs success; detekt via `.github/detekt-baseline.xml`), APK `~/apk/agent-848abaec/agent-app-release.apk` (62,849,700 B, sha256 `9584ce3b182df6c9c861dec87eadecac29bd6c0fb88158a405fb47480f59da43`). Landed: typed `ParsedArgs`, argument-aware policy, ask hardening, per-actor registry, leak redaction, cancel propagation, minimizer, eval decoupling, CPA 0006/0007 metadata, enumerate-contracts schema check, gating lints, flake hardening. **Device-pending (not code): CPA live smoke (`model(level)`/`usage`) and PSS measurement on a 4 GB device — do NOT touch GOMEMLIMIT before PSS** | `:519-550`, `:694-701`, `:528-529` |
| Chat UI batch (scroll/cards/cache audit fixes) | **CLOSED** `d0c57869..ccdd905d`: `d0c57869` drop streaming pill; `8c064e5e` follow state machine; `46c1d3c2` sidebar cancel-turn removal/turn-footer cache/stick-enter/todo coalescing; `cb6a57e0` remove streaming dock/text row; `9fd46655` detekt + audit index docs; `ccdd905d` bare path rows; parent batch `46c1d3c2` per plan; `4f05bfad` docs closeout | reviewer `RevUiBatch` APPROVE on base batch, nit delta, dock removal; verified on green CI `52174259956` (`ccdd905d`, all 10 jobs success), APK `~/apk/agent-ccdd905d/agent-app-release.apk` (62,848,756 B, sha256 `3908827673ff524cf90a10f97c00784a69d188323241384c592a19a0d3b42277`, sidecar `sha256sum -c` OK). Audit dossiers: `docs/status/ui-scroll-cards-audit-2026-12-28.md`, `docs/status/cache-tokens-audit-2026-12-28.md`. Device-pending: streaming/end-turn smoothness + per-chunk recomposition cost on dockless feed, CPA live smoke, 4 GB PSS | `:702-715` |

### 2.3 In-flight work (verified against git, not just plan text)

- Plan text `:716-720` says: *"Chat UI design-system PR in progress: standard зафиксирован в `docs/specs/chat-ui-design-system.md` (reverseLayout=false, FollowState, isActive-инвариант, архетипы/3-слотовая шапка, ToolDetails-контракт); реализация — блоки 1–4 + Rust walker skip `.aragent-tmp` (коммиты (a) Rust+docs, (b) Kotlin)."*
- Actual git state (verified Pass 2 `git log --oneline origin/main..main`): three commits on local `main`, ahead of `origin/main` (`4f05bfad`):
  1. `601eac89` `feat(walker,docs): prune .aragent-tmp in traversal; add chat UI design system standard` — Rust+docs commit; modified `crates/pi-walker/src/lib.rs`, `crates/aragent-android/src/file_search.rs`, `.github/scripts/check-docs.py`, added `docs/specs/chat-ui-design-system.md`, updated `docs/README.md` and `docs/status/unified-continuation-plan.md`.
  2. `4e219c8f` `feat(agent): add swipe-down collapse for prompt cards` — sheets/composer (Slice **D**); files `AgentSheets.kt`, `ChatComposerCore.kt`, `ModelPickerSheet.kt`, chat-ui strings, `ModelPickerLogicTest.kt`.
  3. `478930f3` `refactor(chat): replace reversed feed with explicit auto-follow state` — scroll/feed (Slice **S**); files `AgentChatScreen.kt`, `ChatScrollPolicy.kt`, `TimelineProjector.kt`, `ChatScrollPolicyTest.kt`, `JumpPredicateTest.kt`, `RowsGroupingTest.kt`.
- **Slice C (cards/presentation)** — per assignment, in flight in another agent's isolated worktree; NOT represented by any commit/branch in this repo's local branch list (verified `git branch` = `main` + 5 old `omp/task/*`). Card/presentation code in this tree is pre-Slice-C; expect changes on merge.
- **In-flight uncommitted parent edits** exist in the working tree (see §6): `AgentChatScreen.kt`, `values/strings.xml`, `values-ru/strings.xml` — moving queued prompt chips into composer (`onSend(text)` / `queuedPrompts` / `onDropQueued`; deleting `QueuedPromptChip` and 3 string resources). No secrets appear in the diff (checked first 200 lines via `git diff`); do not overwrite unrelated user edits.
- **Unpushed state caveat:** even S/D commits and the spec commit are only local (`main` ahead 3); no `git push` occurred for them as of snapshot (origin/main at `4f05bfad`).

### 2.4 Next planned PR (verbatim quote from plan)

Anchor: `docs/status/unified-continuation-plan.md:721-724` (current execution state / next step):

> `- Next step: PR 4.0 (Phase 2, early slice 4.7a) — ArtifactStore +`
> `  OutputSink, then AgentRole + read-only TaskTool; Reuse-First`
> `  Gate (OMP tools/streaming-output.ts, pi-agent agent_output/`
> `  internal_urls_artifact) before writing code.`

PR 4.0 scope text (`:553-565`):
- `ArtifactStore` port + Android implementation (`artifact://<id>`, spill on overflow + range reads `:1-3000` / `:raw:1-3000`) + `OutputSink` middle-elision and column-cap (port OMP `tools/streaming-output.ts`).
- `AgentRole` (`main`/`explorer`/`worker`/`reviewer`, two slots `default`/`fast`), per-actor `Arc<ToolRegistry>` (replace static `tool_definitions()`), read-only `TaskTool` (`explorer`/`reviewer`, `Semaphore(2)`, ephemeral writer, fresh `todo`/`ast`/`hashline`, suppressed sink, progress via `ToolProgress`, no `ProtocolDtos.kt` changes).

### 2.5 Open blockers / device-pending / external gates (with anchors)

| Item | State | Anchor(s) |
|---|---|---|
| **Device PSS measurement (4 GB device)** | Open, device-pending; plan explicitly: "do not touch GOMEMLIMIT before PSS" | `plan:528-529`; `:700-701`; `:713-715`; 4 GB profile spec `plan:110-120` |
| **CPA live smoke** (`model(level)` / `usage`) | Open, device-pending; also cache-audit live SSE capture pending by family | `plan:528-529`, `:700-701`, `:713-715`; `docs/status/cache-tokens-audit-2026-12-28.md:95-104` |
| **fastproot Track A (Linux Env)** | **Blocked externally**: unblocked only after `fastproot` repo adds `LICENSE` and tag `v0.2.0` (`jnilibs` zip + `SHA256SUMS.txt`); requires `LICENSE` + tag `v0.2.0` upstream, `p_align >= 0x4000`; all interaction isolated in `crates/aragent-android/src/fastproot.rs`; contract rules `plan:326-345`, Track A `:638-650` | `plan:326-331`, `:638-650`, `:693` (deferred note) |
| **4 GB RAM profile** (`GOMEMLIMIT=128MiB`, plugin shim `48MiB`, `SnapshotStore=8 MiB`, `MAX_CACHED_WORKSPACES=2`, 1 guest shell, `task.maxConcurrency=2`, `MAKEFLAGS=-j2`, `CARGO_BUILD_JOBS=2`) | Specified; runtime measurement/device verification pending (PSS above); 8+GB profile `192MiB`/`64MiB`/24MiB/4 | `plan:110-120`, `:528-529`; code anchors: `d44c24d2 fix(snapshot): align default store cap with low-RAM profile`; `e441caeb feat(agent): pass device total ram to native runtime init`; SnapshotStore `crates/aragent-engine/src/edit_core/hashline/` (store) |
| **UI batch device-pending** | streaming/end-turn smoothness + per-chunk recomposition cost on dockless feed; device QA | `plan:713-715`; `docs/status/chat-containers-unification.md:468-479` (older device QA pending) |
| **Deferred within PR 2.5 scope** | Undo-log outside Git (fail-closed journal-only rewind); network git ops via ELF + Keystore token injection; `find` tool moves to PR 4.2 | `plan:471-477`, `:693`; `:579-591` |
| **Phase 2/3 not started** | PR 4.0 is next; PR 4.1–4.6 then Tracks A–D; no external blockers for Phase 2 | `plan:551-634`, `:636-681` |
| **Device-pending in cache audit** | Live SSE capture of `cached_tokens`/`cache_write_tokens` by family; which build user runs; visibility of `LegacyMessageFooter`; D3 trigger | `docs/status/cache-tokens-audit-2026-12-28.md:95-104` |
| **Stale plan status lines** | Plan `:385` still says `RevHashlineFixes` re-review pending (PR 2.3 subsequently landed); plan `:716-720` behind the 3 local commits — treat as status drift, not blockers | `plan:385`, `:716-720`; `git log origin/main..main` |
| **No code blocker in Phase 2** | Plan states "Phase 2 — Local Core expansion (no external blockers)" | `plan:551` |

---

## 3. Plan-Doc Map (status / what each governs)

| Doc | Bytes/lines | Status | What it governs (2 lines) | Key anchors / caveats |
|---|---|---|---|---|
| `docs/status/chat-containers-unification.md` | 58,837 / 588 | **Normative UI/container detail record** per plan (`plan:22-25`) and README `:49`; carries active norms plus historical status snapshots. | Normative UI/container rules for chat: flat tool-block model, rails/palette, per-tool rules for read/edit/ask/todo/thinking, plus backend gap inventory and D-UI-1..11 / D-BE-1..4 decisions (`:10-588`). Detailed catalog of tool facts and UI polish (2026-12-27) superseding earlier values. | Norms at `:27-286`, decisions `:481-579`, acceptance `:580-588`. **Stale status clauses** at `:355`, `:431`, `:443`, `:478`, `:565` (hashline/UI-polish "in progress/review pending"); check current code/plan before citing status. Open backend UI questions at `:434-447` and `:576-577`. Conflict rule: `docs/specs/chat-ui-design-system.md:12-14` wins over both audits; README lists both as normative. |
| `docs/specs/chat-ui-design-system.md` | 18,404 / 255 | **Active normative standard** (frontmatter `status: active`, 2026-12-28; added `601eac89`). | Governs the whole chat UI: chronological feed/keys (`:20`), `FollowState` state machine (`:35-57`), single activity owner (`:58-71`), frame budget 11.1 ms @90 Hz (`:72-86`), nested scroll/softFollow (`:87-98`), 5 card archetypes + `ToolCardSpec` + 3-slot header (`:99-163`), ToolDetails Rust→Kotlin contract (`:164-192`), 392dp layout/rhythm/rails (`:193-213`), menus/dialogs/sheets (`:214-245`), isolation/tests (`:246-255`). Bounds: frozen `android/feature/*`, `:app`, `:core:data`, `:core:native`, `crates/pi-agent` (`:16-17`). | On conflict with either audit dossier, this document wins (`:12-14`). Test requirement `:249-254` (unit tests for FollowState, isActive invariant, turnKey coalescing, blank lines, per-tool Slot 3, footer cache, sheet guard, walker skip). Status is current; Slice C implementation in flight elsewhere touches §6 card areas. |
| `docs/status/edit-modes-design.md` | 39,267 / 535 | **Active project/design doc** (`status: active`) for all edit modes; mix of fact-snapshot + target design. | Projects all `edit` modes and model-facing typed schema corrections: `edit` replace (`:69`), `apply_patch` D6 (`:101`), `write` (`:121`), `edit` mode `patch` (`:129`), `hashline` (`:151`), `sloppy` (`:204`), `ast_edit` (`:210`); phases A–D (`:227-290`); unified typed output/details (`:291-322`); hashline v1 spec (`:323-379`); routing documentation (`:380-402`); open items (`:403-450`). | Decisions: D1 xxh32 + D6 `{input}`/`patch` alias + D7 stop-on-stale resolved (`:428-445`); **D2 read annotation**, **D3 schema selection**, **D4 default Replace vs Hashline**, **D5 patch JSON** remain open (`:434-445`). **Stale status clauses**: `:49-54`, `:235`, `:274`, `:425-426` say PR 2.4 review/CI pending (closed `plan:399-400`). §10 is historical discussion snapshot (`:465-535`). |
| `docs/archive/consolidated-audit-and-research.md` | 44,514 / 672 | **Superseded** (`kind: archive`, `status: superseded`, 2026-12-27 archived; banner `:11`; README `:101`). | Superseded 2026-12-25 consolidated audit/research handoff; D1–D4 decisions extracted to `docs/decisions/architecture-decisions.md` + D2/D3 briefs; execution recorded in deferred plan (for which §10 was input); forward plan is `unified-continuation-plan.md`. Not current state. | Historical snapshot; §3 is 2026-12-25 snapshot (`:11-12`). Contains stale "current registry has 14 tools" (`:23`) and old D1–D4 option text with decisions recorded at `:211-325`. Do not use as current state. |
| `docs/status/deferred-implementation-plan.md` | 63,368 / 993 | **Active execution record** (Waves A–C post-Gate-0); forward plan explicitly is `unified-continuation-plan.md` (`:10-11`, README `:64`). | Records completed Waves A, B, C packages with commit anchors (`Wave A :355-488`; Wave B `:489-553`; Wave C `:554-852`), process gates (`:341-354`), critical path (`:853-904`), risks/open decisions (`:905-942`), evidence (`:943-993`). | **Open/deferred items**: legacy `feature/chat` tool-row migration deferred; C4b multi-process boundary + RouterCredentials migration validation; L11b pending; C1b-2c TypedTool typed-args pipeline DEFERRED (`:626-638`); **stale top updates** `:42-56` say PR 2.3 review/push pending and PR 2.4/PR 2.5 CI pending (now closed per `plan:682-699`). Note Post-Wave-2 typed `ParsedArgs` partially overlaps C1b-2c scope (`plan:533-539`, `crates/aragent-engine/src/ports.rs:1077-1230`). |

### 3.1 Cross-doc authority order (from docs/README.md:34-53 and 54-83)

1. Normative reading order in `docs/README.md:34-53`:
   1. `status/unified-continuation-plan.md` — master forward plan, boundaries, Reuse-First Gate, fixed decisions, phases/gates.
   2. `decisions/architecture-decisions.md` — active targets, historical decisions, facts, deferred D01–D83/D97.
   3. `decisions/omp-discussion-2026-11-29.md` — user target-decision journal; wins over older target clauses on conflict.
   4. `architecture/minimal-agent-router-implementation.md` — normative spec of current stack + §14 deviation log.
   5. `contracts/execution-contract.md` — active runtime surface + historical proposal.
   6. `contracts/provider-mcp-contract.md` — provider/MCP integration proposal.
   7. `contracts/cross-os-exec-pipeline.md` — cross-OS exec isolation (`pi-sys`).
   8. `status/patterns.md` — code/UI conventions.
   9. `status/chat-containers-unification.md` — UI/container normative detail.
   10. `specs/chat-ui-design-system.md` — Chat UI normative standard.
   11. `status/edit-modes-design.md` — edit modes project + schema corrections.
   12. `status/omp-hashline-reuse-decision.md` — hashline Reuse-First decision record.
2. Non-normative active projects/research/status: `docs/README.md:54-83` (architecture v0 drafts, deferred execution record, PR summaries/audits, research, registries, scout dossiers, UI/cache audits).
3. Closed decisions/historical: `docs/README.md:84-94` (D2/D3 briefs, implementation-plan historical).
4. Archive (`docs/archive/`, kind archive/superseded) not indexed as normative; `docs/README.md:95-119`.
5. Update rules (`docs/README.md:120-131`): status of slice changes only in plan; decisions only in decisions; code/tests are only fact source; HEAD/CI recorded in git log and §14 not a separate status snapshot; live docs edited in place, no `-v2`; research dossiers require question/method/date/SHA/facts with `path:line`/limits/implications; after decision research moves to archive with `superseded`.

### 3.2 Contradictions and precedence to watch

- `docs/README.md:10-18` states the model: **Goal** (user decision/journal) vs **Fact** (code/CI) vs **Historical** vs **Deferred/open**; when facts conflict, code/tests describe what exists; user journal decides what should be; old text stays as history.
- `docs/specs/chat-ui-design-system.md:12-14` wins over audit dossiers when they disagree; audits are evidence only. It also states frozen boundaries at its head (`android/feature/*`, `:app`, `:core:data` — exact line range in head `:15-17`).
- `docs/status/unified-continuation-plan.md` declares itself authoritative continuation plan replacing earlier Wave 1.5–4 text (`:21-25`); `deferred-implementation-plan.md` defers forward planning to it (`deferred:10-11`).
- Stale status text in `chat-containers-unification.md` / `edit-modes-design.md` / `pr15-pr23-implementation-summary.md` / `router-cpa-update-2026-12-27.md` / `omp-hashline-reuse-decision.md` / `improvement-roadmap-vs-original.md` is listed in §1.2; prefer `unified-continuation-plan.md` §Current execution state + git history for current closure status.

---

## 4. Existing Scout Dossiers Index

All dossier files below are read-only snapshots; anchors are `path:line` unless stated. Sizes are `wc -c` (Pass 2 re-check: root files 11,676 + 10,855 = 22,531 B).

### 4.1 Index table (file, size, date/HEAD, coverage)

| File | Bytes / lines | Tracked? / commit date | HEAD / date referenced | Coverage (1-line) |
|---|---|---|---|---|
| `docs/status/scout-dossier-6-vcs-forges-licenses.md` | 14,013 / 50 | tracked; added `09e66d5f` 2026-12-27 | local HEAD `c12685db974b`; upstream `a5437f9f4403…`; tag `b5d5c078…`; 2026-12-27 | `pi-vcs` (gix-first vs CLI escape hatch, no jj), OMP forge/ssh contracts, licenses/D83/APK (`:10-50`). |
| `docs/status/scout-dossier-7-android-adapters-shell.md` | 15,387 / 83 | tracked; `09e66d5f` 2026-12-27 | snapshot 2026-12-27 (imported) | Android adapters (`paths/workspace/file_search/shell/web_search/router/store/bridge`) + `pi-{shell,walker,sys,iso}` (`:10-83`). |
| `docs/status/scout-dossier-8-omp-reuse-mcp-subagents.md` | 15,624 / 51 | tracked; `09e66d5f` 2026-12-27 | repo `rust-agent`; OMP tag `v19.8.14=b5d5c0788df0…`, latest upstream `a5437f9f4403…`, hashline 18.1.5; 2026-12-27 | Rust reuse (MCP rmcp 3.9.0, skills, memory, hooks, ArtifactStore), OMP TTSR/Task/Hub/yield/structured, eval `@tool`/streaming-output, gaps (`:10-51`). |
| `docs/status/scout-dossier-9-agent-app-ui-lifecycle.md` | 12,443 / 53 | tracked; `09e66d5f` 2026-12-27 | `rust-agent @ c12685db`, tree clean at audit; 2026-12-27 | agent-app UI/lifecycle: `durableSeqOrNull` (5 variants), AgentService/FGS, VM→RPC seam, composer/picker/digest, `:router` bridge + 4GB notes, grep-verified gaps (`:10-53`). |
| `docs/status/scout-dossier-10-dirty-tree-quality.md` | 10,970 / 175 | tracked; `09e66d5f` 2026-12-27 | snapshot at `c12685db`; 2026-12-27 | Tree-clean snapshot + stale-doc flag then; `args: Value` re-parsing anchors across tools; flaky/`#[ignore]` test anchors (5 non-vendor ignores) (`:10-175`). |
| `docs/status/ui-scroll-cards-audit-2026-12-28.md` | 18,619 / 106 | tracked; `46c1d3c2` 2026-12-28 | HEAD `c2497468`; 2026-12-28 | Read-only chat UI audit: scroll/structure A1–A8 (`:20-45`), cards B9–B21 (`:46-86`), orchestrator ambiguities (`:87-97`), extra defects (`:98-106`). Pre-UI-batch fixes. |
| `docs/status/cache-tokens-audit-2026-12-28.md` | 9,622 / 105 | tracked; `46c1d3c2` 2026-12-28 | `c2497468+`; 2026-12-28 | Read-only cache-token chain audit CPA→host→engine→Kotlin→footer vs OMP (`~/omp-ts-latest`, `router-android/.cpa-src`): chain (`:15-51`), OMP semantics (`:52-68`), findings D1–D8 (`:69-94`), Device-pending (`:95-104`). |
| `scout-logging.md` (repo root) | 11,676 / 67 | **untracked**; mtime 2026-12-28 09:56:45 +05:00 | read-only scout, no frontmatter/HEAD line in head | Logging dossier: NativeLog + Kotlin logging APIs, AragentLog, Rust logging, CPA/router logs, manifest/FileProvider, swallowed errors (`:1-67`). |
| `scout-design-surface.md` (repo root) | 10,855 / 60 | **untracked**; mtime 2026-12-28 09:58:53 +05:00 | read-only scout, no frontmatter/HEAD line in head | Design-surface dossier: theme tokens dark/light, Markdown rendering, ToolDetails contract, sheets/empty state/model fields, license audit (`:1-60`). |

### 4.2 Dossier details and section outlines (anchors)

#### `docs/status/scout-dossier-6-vcs-forges-licenses.md` (14,013 B, 50 lines)
- Provenance: `:11-14` imported `09e66d5f`; sources local `c12685db974b`, official upstream `~/tmp/omp-ts-latest @ a5437f9f4403…`, tag `b5d5c078…`; hashlin authority `~/tmp/omp-ts-hashline-18.1.5/package/src`; discrepancy `FETCH_HEAD 3766207235…` vs observed `a5437f9f4403…` recorded/PASS2-verified.
- Sections: `:16` local `crates/pi-vcs` — gix-first, CLI escape hatch, no jj; `:32` upstream OMP `crates/vcs` + TS forge/ssh; `:45` licenses `deny.toml`/`about.toml`/D83/APK.
- Key observed anchors in file: pi-vcs license MIT (`:17`); deps `gix.workspace,pi-sys,thiserror,tokio,tokio-util` (`:17`); workspace `gix={version="0.85",...}` (`:18`, historical — PR 2.5 bumped to 0.91 in `b1543585`); `git/cli.rs` only prod git spawns (`:25`); `CloneOptions{ref_name,sha,timeout}` etc (`:30`); GitLab upstream 21 ops / GitHub cache TTLs (`:40-42`); licenses/D83/APK section `:45-50`.
- Use for: reuse-first provenance of `pi-vcs`, forge/ssh upstream contracts, license/D83 rationale. Do not treat gix 0.85 as current.

#### `docs/status/scout-dossier-7-android-adapters-shell.md` (15,387 B, 83 lines)
- Provenance `:11`: imported 2026-12-27 from `~/tmp/scout-dossiers/scout-7-android-adapters-and-shell.md`.
- Shared signal type: `CancelSignal=tokio::sync::watch::Receiver<bool>` (`aragent-engine/src/ports.rs:34` in dossier; current `ports.rs:49` — anchor shifted; verify in current file), `is_cancelled` :38, `wait_cancelled` :43 (sender-drop resolves :47) (`:13`).
- Sections: `:15` paths.rs ContainedRoot (no cache/timeout/cancel); `:21` workspace.rs AppPrivateWorkspace; `:26` file_search.rs WalkerFileSearch; `:31` shell.rs PiShellAdapter; `:37` web_search.rs GatewayWebSearch; `:42` router/tls.rs (pub(crate) only, no timeouts); `:45` router/sse.rs (pub(crate), no cancel/timeout inside); `:49` store/journal.rs JSONL + session_search suitability; `:55` bridge.rs Bridge; `:59` pi-shell shellMinimizer; `:65` pi-walker find backend; `:70` pi-sys leaf; `:74` pi-iso workspace-only; `:79` fastproot/gaps.
- Use for: adapter surfaces/signatures and gaps before modifying Android adapters; check current line numbers because earlier PRs shifted `ports.rs`.

#### `docs/status/scout-dossier-8-omp-reuse-mcp-subagents.md` (15,624 B, 51 lines)
- Provenance `:11-14`: imported from `~/tmp/scout-dossiers/scout-8-omp-reuse-extensions-mcp-subagents.md`; OMP@19.8.14 tag `b5d5c0788df0`; latest upstream `a5437f9f4403`; hashline authority v18.1.5; discrepancy recorded (`FETCH_HEAD=3766207235` vs observed `a5437f9f4403`, uses `b5d5`); root `Cargo.toml:15-19 default-members=[engine,android]`.
- Sections: `:15` MCP rmcp 3.9.0 → aragent-android?; `:23` Rust reusable (pi-agent+aragent); `:31` OMP19.8.14 TTSR/rules; `:37` OMP Task/Hub/yield/structured; `:43` OMP eval/js `@tool` + streaming-output; `:50` Gaps.
- Key observed facts: `crates/pi-agent/Cargo.toml:29 rmcp={version="=3.9.0",...}`; root patch `rmcp` path `crates/vendor/rmcp` version 3.9.0; `aragant-android/Cargo.toml` deps have **NO pi-agent/rmcp** (deps: aragent-engine, pi-shell(android-shell), pi-ast(android-grammars), reqwest, rustls, webpki-roots, tokio, serde); MCP module files list `mcp/{client,config,types,error,timeout,redact,oauth}.rs` + `transports/{mod,rmcp_adapter,sse,stdio,header_policy}.rs` (`:20-21`).
- Use for: Phase 2/3 reuse decisions (PR 4.3/4.4/4.5/4.7, Track B); notes are snapshot at `c12685db`.

#### `docs/status/scout-dossier-9-agent-app-ui-lifecycle.md` (12,443 B, 53 lines)
- Provenance `:11`: imported from `~/tmp/scout-dossiers/scout-9-agent-app-ui-and-lifecycle.md`; snapshot at `rust-agent @ c12685db`, tree clean at audit.
- Key verified facts:
  - `durableSeqOrNull` exactly 5 variants: `AssistantMessage`, `UserMessage`, `ToolResult`, `TurnFinished`, `ContextCompacted` — `ProtocolEventDecoder.kt:91-98`; `AgentEvent` 15 variants in `ProtocolDtos.kt:284-436` (`:15-19`).
  - AgentService `:server` — FGS, binding, lifecycle insertion points (`:20-29`).
  - VM→RPC; switch to remote daemon — no `RemoteRpcBridge` exists (`:30-34`).
  - Composer/picker/digest; Thinking/Slash/`@` slots; WorkspaceFileIndex (`:35-45`).
  - `:router` bridge start/restart/status; 4 GB notes (`:46-51`).
  - Gaps grep-verified absences (`:52-53`).
- Use for: agent-app lifecycle/UI seams; note tree changed since `c12685db` (UI batch + S/D commits).

#### `docs/status/scout-dossier-10-dirty-tree-quality.md` (10,970 B, 175 lines)
- Provenance `:11-15`: imported 2026-12-27; snapshot at `c12685db`: §1 "clean tree" and stale-doc-status flag describe that moment; §2–§3 anchors remain quality references.
- Sections:
  - `:17-30` clean working tree evidence (historical; tree is dirty now per §6).
  - `:31-72` `docs/status/omp-hashline-reuse-decision.md` — tracked, not untracked; stale-doc status flag at that moment (historical).
  - `:73-122` `args: Value` re-parsing: validate discards, execute re-extracts; seam at `:79-99` (`ValidatedCall` carries raw `Value`, not parsed args); per-tool validate→execute reparse anchors at `:100-122`. Note Post-Wave-2 later introduced typed `ParsedArgs` (`ports.rs:1149-1230`, plan `:533-539`) — partially superseded; verify current tool `prepare`/`execute` signatures.
  - `:123-169` flaky/unstable test anchors: `crates/aragent/tests/task_process_kill.rs:337-338` (`:125`), `crates/pi-agent/tests/process_contracts.rs` broker-owned (`:135`), documented past flake mitigated (`:147`), all `#[ignore]` non-vendor = 5 (`:157`). Flake fixed in Post-Wave-2 `33fd0e00` per plan `:549` (verify current).
  - `:171-175` gaps/not verified.
- Use for: quality anchors and flaky-test provenance; reconcile with later Post-Wave-2 fixes.

#### `docs/status/ui-scroll-cards-audit-2026-12-28.md` (18,619 B, 106 lines)
- Provenance/legend `:11-19`: scout `UiAuditScout`, two passes; shorthand `ACS`=AgentChatScreen.kt, `TP`=TimelineProjector.kt, `CSP`=ChatScrollPolicy.kt, `CTC`=ChatToolCards.kt, `TD`=TurnDigest.kt, `TPr`=ToolPresentation.kt, `BC`=BlockContainers.kt, `RC`=RichContent.kt, `AT`=AragentTheme.kt, `CTF`=ChatTurnFooter.kt, `CTM`=ChatTimelineComponents.kt. HEAD `c2497468` (pre-UI-batch).
- Structure: `A. Scroll / structure` findings A1–A8 (`:20-45`); `B. Cards` findings B9–B21 (`:46-86`); `Needs orchestrator decision (ambiguities)` (`:87-97`): item 2 caterpillar dominance dead fold-compensation vs manual `requestScrollToItem`; item 5 last-line cut / StreamingDock viewport shrink premise; item 7 "Todo rows" consecutive cards vs TodoFloatingBar; item 11 which stripe reported; item 12 "processed files" definition; item 16 duplication source; item 17 engine git tool name/args shape unknown; item 19/20 OEM font faces not in repo. `Extra defects spotted (file:line only)` (`:98-106`): dead `FoldScrollCompensation` zero providers `CTC:1745-1753,1900-1938`; FAB sentinel scroll `ACS:1124`; metrics auto-scroll re-fires `CTF:345-350`; missing viewer icon size token `BC:339-344`; dead `turnPillLabelOf`/`aggregatePillLabel` `TD:312-317`; standalone-card toggle writes toolId into expandedDigestKeys `ACS:959-975`; per-line ok leak `TPr:786-793`.
- Notable finding texts observed: `:32` TodoFloatingBar viewport/counts freeze; `:73` git registry/facet gap (no `git` spec in `ToolRendererRegistry:139-157`); `:82-84` item 20 Markdown bold premise mostly refuted, item 21 inline-code punctuation spacing present.
- Post-audit fixes: `d0c57869..ccdd905d` (see §2.2) and `RichContent.kt` now uses narrow `\u2009` spaces (`:410-414`), so item 21 is fixed in current tree; `StreamingDock` absent (item 5 premise removed by `cb6a57e0`). Treat remaining items as pre-fix evidence; normative target is `docs/specs/chat-ui-design-system.md`.

#### `docs/status/cache-tokens-audit-2026-12-28.md` (9,622 B, 105 lines)
- Provenance `:11-13`: scout `CacheAudit`, two read-only passes; scope HEAD `c2497468+` (rust-agent), `~/omp-ts-latest`, `router-android/.cpa-src`; no edits.
- Chain anchors (`:15-51`): CPA → host `/v1/chat/completions` with `stream_options.include_usage` (`crates/aragent-android/src/router.rs:1297-1306` observed in dossier); pending usage folded once into next successful message (`turn_loop.rs:576-788`); etc.
- OMP semantics vs ours (`:52-68`); findings D1–D8 (`:69-94`): D1 per-message `LegacyMessageFooter` showing `cache 0`/`cache –` at `ChatTimelineComponents.kt:778-785` (mounted `:238,451`) — **fixed in current tree** (`ChatTimelineComponents.kt:763,771` gates `takeIf { it > 0L }`); D2 aggregated cache segment shown in turn footer vs OMP hides; D3 backend-preferred partial snapshot sum; D4 DeepSeek detection bucket; D5 `Some(0)` synthesized zeros; D6 arrows/formatTokens promotion; D7 legacy-only usage parser; D8 verified no double-count.
- Device-pending (`:95-104`): live SSE capture by family (esp. opencode-go plugin), which build runs, visibility of `LegacyMessageFooter` (`!compact` gate `:238,451`), D3 trigger in practice. Overall: chain correct per OMP semantics; visible bug was D1 (+D2 design).

#### `scout-logging.md` (repo root, 11,676 B, 67 lines, untracked)
- No frontmatter; starts `# Logging dossier — rust-agent (read-only scout)` `:1`; path shorthands `:3`: `AA/` agent-app, `RB/` router-bridge, `NT/` native, `DT/` core-data, `RU/` router-ui, `EA/` aragent-android, `EE/` aragent-engine.
- Sections: `:5` NativeLog + Kotlin logging; `:36` Rust logging; `:44` CPA/router logs; `:50` Manifest / FileProvider; `:54` Silently swallowed errors (no Log/NativeLog in catch); `:66` Pass 2.
- Key anchors observed: NativeLog `RB/NativeLog.kt:19` object, tag `AragentSvc` `:20`; API `init(File):34`, `d:44`, `i:46`, `w:48`, `e:50` (no `v`/`wtf`); format UTC `yyyy-MM-dd HH:mm:ss.SSS` + `[LEVEL] [AragentSvc]`; rotation `MAX_LOG_BYTES=1MiB :22`, single `.1` `:23`, `rotateIfNeeded :77-79`; thread-safety lock `:25`, synchronized `:35-41`; `AragentLog` `DT/log/AragentLog.kt:21`, tags `:22-25`, API `init:49`, `recentLines:60`, `clearLog:65`, `d/i/w/e:75/77/79/81`, `redact:83`, `installUncaughtExceptionHandler:91`; in-memory ring 1000 `:31,:43`, rotating app.log 1MiB `:28,:30,:126-127`, logcat `:110`; redaction regexes `:33-36`; **no production caller of `AragentLog.init`/`installUncaughtExceptionHandler`** found (only test callers `AragentLogTest.kt:32,40,69,81,98`); per-file usage counts table.

#### `scout-design-surface.md` (repo root, 10,855 B, 60 lines, untracked)
- No frontmatter; starts `# Design-Surface Dossier` `:1`; sections: `:3` Theme surface; `:28` Markdown rendering; `:34` Tool details contract; `:43` Sheets / empty state / model fields; `:53` License audit; `:59` Pass 2.
- Theme surface anchors `:5-26`: `AragentTheme.kt`, `Tokens.kt` (spacing/dimens only; no `Color(`/`ColorScheme` in Tokens.kt); role hex table dark (AMOLED)/light: primary dark `Color(0xFFD0BCFF)` `:347`, light `Color(0xFF3F6262)` `:383`; secondary `:351`/`:387`; tertiary `:355`/`:391`; error `:359`/`:395`; background `:363`/`:399`; surface `:365`/`:401`.
- Use for: design tokens, markdown rendering, ToolDetails contract, sheets/model fields, license audit; verify line numbers if files changed after `4e219c8f`/`478930f3`.

---

## 5. Git History

### 5.1 Current HEAD / branch state (verified Pass 2)

| Field | Value |
|---|---|
| HEAD | `478930f342975ba4bbb60751aecd10ba4a68957b` (`478930f3`) |
| Date | `2026-12-28T09:51:19+05:00` |
| Subject | `refactor(chat): replace reversed feed with explicit auto-follow state` |
| Branch | `main` ↔ `origin/main` ahead 3 (`origin/main = 4f05bfadcf9369c31ab6595bee712914233476c5`) |
| Last 60 commits | 60 rows listed below |

### 5.2 `git log --oneline -60` grouped by theme

> Grouping is by primary theme; commits can touch multiple areas. SHA + date + subject are verbatim from `git log -60 --format='%h|%ad|%s' --date=short`. Theme tables include the 60-window commits plus a few immediately preceding context commits (e.g. `2229019d`, `571bae1a`, `bbb1207f`, `7987624f`, `bd3870a9`, `b2937a95`) from the 61–120 range; the canonical 60-commit roster is §5.4.

#### Theme A — UI / chat / chat-ui / design system / sheets / scroll (19 commits)

| SHA | Date | Subject | Files/notes |
|---|---|---|---|
| `478930f3` | 2026-12-28 | refactor(chat): replace reversed feed with explicit auto-follow state | `AgentChatScreen.kt`, `ChatScrollPolicy.kt`, `TimelineProjector.kt`, 3 test files (Slice S, unpushed) |
| `4e219c8f` | 2026-12-28 | feat(agent): add swipe-down collapse for prompt cards | `AgentSheets.kt`, `ChatComposerCore.kt`, `ModelPickerSheet.kt`, strings, `ModelPickerLogicTest.kt` (Slice D, unpushed) |
| `ccdd905d` | 2026-12-28 | fix(chat-ui): retain bare path rows for per-file diff split | UI batch fix |
| `9fd46655` | 2026-12-28 | fix(chat): clear detekt findings from UI batch and index audit docs | detekt + docs index |
| `cb6a57e0` | 2026-12-28 | refactor(chat): remove streaming dock and streaming text row | StreamingDock removal |
| `46c1d3c2` | 2026-12-28 | fix(chat): remove sidebar cancel-turn and turn-footer cache, restore stick-enter, anchor todo coalescing | UI batch parent |
| `8c064e5e` | 2026-12-28 | fix(chat): anchor toggled digest rows and replace unseen counter with follow state machine | scroll/feed |
| `d0c57869` | 2026-12-28 | refactor(chat-ui): drop streaming pill, tune title weight and metrics | UI batch base |
| `2229019d` | 2026-12-27 | feat(android): chat UI polish, streaming timeline and tool cards | baseline `plan:5-19` |
| `81bf6354` | 2026-12-27 | test(chat-ui): include diff suffix in xd resolve header expectation | chat-ui test |
| `c9a759b8` | 2026-12-27 | test(chat-ui): cover hashline edit presentation | hashline UI test |
| `bd49cdd8` | 2026-12-27 | fix(chat-ui): align tool cards and timeline with prototype | UI |
| `7987624f` | 2026-12-27 | fix(chat-ui): align ast_edit target and section tests | PR 2.1 close companion |
| `77dba2c4` | 2026-12-27 | test(chat-ui): fix ToolCardQaTest compile errors | UI test |
| `5e8f65fe` | 2026-12-27 | fix(chat-ui): treat cache-only usage as known prompt tokens | cache usage |
| `c2795f91` | 2026-12-27 | style(chat-ui): drop unused HorizontalDivider import | style |
| `e72f47f3` | 2026-12-27 | fix(chat-ui): keep arbitrary raw Ask output out of the card | Ask card |
| `b32f07d7` | 2026-12-27 | refactor(ui): remove BlockStack and timestamp duration fallbacks | UI cleanup |
| `1a5c3bb8` | 2026-12-27 | fix(ui): address scout acceptance P1/P2 findings | UI fixes |

#### Theme B — engine / edit / hashline / hooks / compaction / protocol (selected commits; 60-window + immediate prior context)

| SHA | Date | Subject | Notes |
|---|---|---|---|
| `cb93ba5d` | 2026-12-27 | feat(agent): add ttsr_injection event and context overflow error code | PR 2.4 L3 TTSR |
| `3aabf321` | 2026-12-27 | test(edit): exercise recovery cancellation directly; record review nits | edit tests |
| `b3455195` | 2026-12-27 | fix(edit): count columns not bytes in snapshotless wide guard | PR 2.4 hashline tail |
| `da99ce99` | 2026-12-27 | fix(android): strict bounded read and sorted candidates for ast_edit | PR 2.4 |
| `8c16c924` | 2026-12-27 | docs(hashline): document divergence from donor apply repair semantics | hashline docs |
| `571bae1a` | 2026-12-27 | fix(edit): include remaining hashline review-fix hunks | PR 2.3 fixes + UI status slot |
| `5becb880` | 2026-12-27 | fix(edit): address hashline re-review findings | PR 2.3 fixes |
| `b2937a95` | 2026-12-27 | feat(edit): port OMP hashline and upstream edit variant parity | PR 2.3 |
| `fc3235fd` | 2026-12-27 | fix(edit): preserve terminal newline in content tag hash | hashline |
| `d444a720` | 2026-12-27 | fix(edit): align content tags with OMP xxh32 and restore rollback modes | PR 2.3 |
| `bd3870a9` | 2026-12-27 | feat(edit): add hashline v1 parser and apply_patch input alias | PR 2.3 |
| `665ef4ec` | 2026-12-27 | fix(engine): skip steer conversion when turn is cancelled | PR 2.4 integration |
| `35ad7f15` | 2026-12-27 | fix(engine): keep parallel segments across Done slots and recheck steer | PR 2.4 integration |
| `f36a3b4f` | 2026-12-27 | fix(engine): restore ast_edit caps and RecoveryResult Debug | PR 2.4 |
| `36c4b859` | 2026-12-27 | fix(engine): address PR 2.4 integration review findings | PR 2.4 |
| `16ed5105` | 2026-12-27 | fix(engine): make staging types publicly re-exportable through ports | PR 2.4 |
| `e53bcd05` | 2026-12-27 | feat(engine): add compaction single-flight guard and overflow retry | PR 2.4 |
| `e441caeb` | 2026-12-27 | feat(agent): pass device total ram to native runtime init | PR 2.5 RAM profile |
| `c46c63e9` | 2026-12-27 | feat(edit): thread snapshot store through hashline engine | PR 2.5 WP-1b |
| `d15058bb` | 2026-12-27 | refactor(hashline): derive content tag from line pairs and guard raw mismatch | PR 2.5 |
| `ce28dfb3` | 2026-12-27 | fix(ci): Xxh32 inherent update and seen-lines deref | PR 2.4/2.5 CI |
| `c7c09c22` | 2026-12-27 | fix(ci): restore engine default and fix prior test/compile errors | engine |
| `32801670` | 2026-12-27 | fix(engine): restore thinking_level in ModelRequest and drop unused import | PR 2.5 CI fix |
| `56094f6a` | 2026-12-27 | feat(audit): per-actor ToolRegistry, enable pi-shell minimizer, add leak/cancel tests | Post-Wave-2 |
| `076216da` | 2026-12-27 | fix(android): clone Arc cancelled before spawn_blocking in write_atomic | cancellation |
| `f3070747` | 2026-12-27 | fix(audit,ci): fix remaining parity case, redact file_search host paths, propagate write cancel, tighten APK gates | Post-Wave-2 |
| `18f5427c` | 2026-12-27 | fix(review): restore dropped tokens, Go yaml/registry symbols, enumerate params extraction | Post-Wave-2 review |
| `9e2a0891` | 2026-12-27 | feat(audit): Post-Wave-2 hardening — typed ParsedArgs, cancel propagation, leak redaction, CPA metadata, gating lints | Post-Wave-2 |
| `c0269c66` | 2026-12-27 | fix(store): backfill fork_of from header and keep oversized status | PR 2.5 WP-3 |
| `c8e08143` | 2026-12-27 | feat(session): persist pinned, archived, fork and turn status in meta | PR 2.5 SessionMeta |
| `dbb27b88` | 2026-12-27 | chore(dto): regenerate ProtocolDtos after nightly format | DTO gen |
| `d81b7955` | 2026-12-27 | style(engine): nightly rustfmt WP-1b hunks | fmt |
| `b32a0da8` | 2026-12-27 | style(engine): nightly rustfmt pass over PR 2.4/2.5 range | fmt |
| `f42e9e77` | 2026-12-27 | feat(vcs): require explicit git binary for cli fallback | `pi-vcs` |
| `90491fb4` | 2026-12-27 | fix(vcs): absolute PREFIX probe, packed-refs restore, unmerged guard | PR 2.5 WP-2a |
| `80c6350e` | 2026-12-27 | refactor(vcs): share INDEX_SHARED_PERMISSIONS with patch writer | PR 2.5 WP-2a |
| `1371f283` | 2026-12-27 | feat(android): add git port over pi-vcs for workspace repos | PR 2.5 WP-2b |
| `b1543585` | 2026-12-27 | chore(deps): bump gix to 0.91 and adapt diff rendering to new api | PR 2.5 WP-0 |

> Note: table above groups overlapping sub-themes; the authoritative full 60-row chronological list is §5.4.

#### Theme C — Android/app/devices/DTO (subset in 60)

| SHA | Date | Subject | Notes |
|---|---|---|---|
| `e441caeb` | 2026-12-27 | feat(agent): pass device total ram to native runtime init | RAM profile |
| `55ae12ff` | 2026-12-27 | test(app): use truly invalid scalar values in DTO rejection test | live events DTO |
| `2c4bc13d` | 2026-12-27 | refactor(app): decode all live events through generated AgentEvent DTOs | Wave 1 closeout |
| `85f88266` | 2026-12-27 | refactor(app): hoist typed event fields out of state lambdas | Wave 1 |
| `312e2504` | 2026-12-27 | fix(app): cancel malformed asks and remove dead durable classifier | Wave 1 |
| `bd8e259e` | 2026-12-27 | fix(android): finish Wave 0-1 localization and font-weight tails | Wave 0–1 closeout |
| `73a21c98` | 2026-12-27 | fix(app): remove legacy event fallbacks and add VM stop/stat tests | Wave 1 |
| `cfa0d14c` | 2026-12-27 | fix(android): repair Rust compile errors from Wave 0-1 | Wave 0–1 |
| `56abc6e6` | 2026-12-27 | fix(android): fix Ask card raw fallback, corpus budget, drop ICE logs | Wave 1 |

#### Theme D — CI / deps / formatting / hygiene (subset)

| SHA | Date | Subject | Notes |
|---|---|---|---|
| `d48aeb47` | 2026-12-27 | fix(ci,fmt): Send actor futures, gix::Result closure, arc4random csprng, rustfmt | CI |
| `8c00d5d3` | 2026-12-27 | fix(ci): gix-fs direct dep, ChangeRef annotation, read move fix | CI |
| `c5c5f40a` | 2026-12-27 | fix(ci): forced-include pthread shim instead of macro flags | CI |
| `7eb8e437` | 2026-12-27 | fix(ci): stub pthread cancel macros for bionic android24 git build | CI |
| `7afce88a` | 2026-12-27 | fix(ci): refresh Cargo.lock edge and GNU source for native git | CI |
| `e6eca700` | 2026-12-27 | fix(ci): stable zlib fossils URL and prependPath expectation | CI |
| `6d769d38` | 2026-12-27 | ci: add native bionic git build job and version pins | CI |
| `33fd0e00` | 2026-12-28 | fix(ci): green Post-Wave-2 audit — ask test aligns to optionless-valid, CPA registry test moves into patch 0007, detekt baseline gates new issues only | CI |
| `f060439b` | 2026-12-27 | fix(tests): resolve remaining 15 host test failures in pi-vcs and aragent-engine | tests |
| `f431a3a3` | 2026-12-27 | chore: address PR 1.5 review nits | PR 1.5 |
| `5c389f4d` | 2026-12-27 | chore: drop accidental rustc ICE crash reports | hygiene |
| `e2b449f6` | 2026-12-27 | chore: add rustc ice crash reports from rustfmt panic | (later dropped by 5c389f4d) |
| `631e69ba` | 2026-12-27 | fix(ci): restore AstEditTool struct and green compile | PR 2.4→2.5 boundary |
| `d44c24d2` | 2026-12-27 | fix(snapshot): align default store cap with low-RAM profile | RAM profile |

#### Theme E — router / CPA / pluginhost / search / network (subset)

| SHA | Date | Subject | Notes |
|---|---|---|---|
| `bbb1207f` | 2026-12-27 | feat(router): update CLIProxyAPI to v8.1.38 and fix model/token accounting | plan baseline `:5-19` |
| `51c4259a` | 2026-12-27 | docs(router): record CPA v8.1.38 pluginhost android build-tag fix | docs |
| `fef1e586` | 2026-12-27 | fix(pluginhost): exclude android from native loader build tag | Go pluginhost |
| `848abaec` | 2026-12-28 | fix(router): pass SupportedOutputModalities through CPA 0006 to output_modalities | Post-Wave-2 CPA metadata |
| `820e74e0` | 2026-12-27 | feat(android): DuckDuckGo fallback, Q3 pending gate, store fast paths, pure-Python eval kernel | `omp/task/ImplRustAndroid` tip (merged per `git branch --merged main`); older than the 60-window |

#### Theme F — docs / plans (subset)

| SHA | Date | Subject | Notes |
|---|---|---|---|
| `601eac89` | 2026-12-28 | feat(walker,docs): prune .aragent-tmp in traversal; add chat UI design system standard | new spec + docs index + plan |
| `4f05bfad` | 2026-12-28 | docs(plan): record chat UI batch closeout on green CI 52174259956 (ccdd905d) | origin/main tip |
| `c2497468` | 2026-12-28 | docs(plan): close Post-Wave-2 Audit PR on green CI 52158757306 (848abaec) | plan closeout |
| `31fb240e` | 2026-12-27 | docs: sync PR 2.5 landing across plan, contract and D83 | docs |
| `3b87d835` | 2026-12-27 | docs: re-anchor ast_edit citations after cap constants | docs |
| `d6b460bc` | 2026-12-27 | docs: address PR 2.4 docs review findings | docs |
| `ecb13580` | 2026-12-27 | docs: sync contracts and plan with PR 2.4 implementation | docs |
| `6da4b5d5` | 2026-12-27 | docs: codify ADR and research documentation lifecycle | docs |
| `09e66d5f` | 2026-12-27 | docs: consolidate research, dossiers and archive stale plans | dossiers/archive import |
| `4dad488e` | 2026-12-27 | docs(plan): sync master roadmap and OMP v19.8.14 SHA | plan |
| `c12685db` | 2026-12-27 | docs: sync 2026-12-27 decisions, audits and continuation plans | docs |
| `6980bb0c` | 2026-12-27 | docs: apply PR 2.3 summary review nits | docs |
| `1caa1ef3` | 2026-12-27 | docs: fix PR 2.3 details contract and summary state | docs |
| `a6053eae` | 2026-12-27 | docs: correct xxh32 terminal-newline vectors | docs |
| `38cd293c` | 2026-12-27 | docs: sync PR 2.3 contracts, plan and audit notes | docs |
| `79097e37` | 2026-12-27 | docs(plan): close PR 2.2 and register PR 2.3 scout | docs |
| `7ebe5f29` | 2026-12-27 | docs(plan): mark PR 2.1 closed and PR 2.2 in progress | docs |
| `2679cafe` | 2026-12-27 | docs: archive stale plans and sync active norms | docs |
| `020f2c05` | 2026-12-27 | docs(plan): address plan review findings | docs |
| `0b222df5` | 2026-12-27 | docs(plan): fold full Waves 1.5-4 spec into continuation plan | docs |
| `08677cf7` | 2026-12-27 | docs(status): rewrite continuation plan for Waves 1.5-4 | docs |

#### Theme G — remaining engine/tool/protocol commits in the 60

`009e0a2c feat(workspace): add bounded read_whole for whole-file reads`, `5b913e5f feat(paths): map absolute guest paths under optional guest mount`, `657ef056 feat(engine): wire hook pipeline through actor and batch dispatch`, `607c7cf8 fix(engine): close PR 2.1 review findings`, `d59406b1 fix(engine): complete PR 2.1 hook and tool review fixes`, `df775049 feat(engine): add layered hook pipeline for turn and tool extension points`, `6528a454 fix(engine): drop Debug bound in prepare_call tests`, `63408914 fix(engine): decouple ModelRequest lifetime from actor borrow`, `f62def23 refactor(engine): avoid per-step message cloning in model requests`, `90ed1608 fix(file_search): close PR 2.2 review findings`, `c12f1e1e refactor(file_search): return structured glob and grep outputs` (some may appear in full list).

> Because some commits are listed in multiple theme tables or omitted from a theme table, the canonical complete 60-commit roster is §5.4; do not rely on theme counts.

### 5.3 Local branches (`git for-each-ref` + merged/unmerged)

| Branch | Last commit date | Tip SHA | Tip subject | Merged into `main`? |
|---|---|---|---|---|
| `main` | 2026-12-28 | `478930f3` | refactor(chat): replace reversed feed with explicit auto-follow state | — (current) |
| `omp/task/FixBashCancelReview` | 2026-12-26 | `a20307ca` | fix(android): return cancelled outcome with partial output instead of error | **no** (`git branch --no-merged main`) |
| `omp/task/ImplRustAndroid` | 2026-12-27 | `820e74e0` | feat(android): DuckDuckGo fallback, Q3 pending gate, store fast paths, pure-Python eval kernel | **YES** (`git branch --merged main`) |
| `omp/task/ImplWave1LiveEventsDto` | 2026-12-26/27 (`2026-12-27` per for-each-ref) | `24516b16` | ImplWave1LiveEventsDto | **no** |
| `omp/task/ImplWp1bMinting` | 2026-12-27 | `dae3777e` | feat(edit): thread snapshot store through hashline engine | **no** |
| `omp/task/ImplWp2bGit` | 2026-12-27 | `6c039f09` | feat(android): add git port over pi-vcs for workspace repos | **no** |

`git branch --merged main` output verbatim:
```
* main
  omp/task/ImplRustAndroid
```
`git branch --no-merged main` verbatim:
```
  omp/task/FixBashCancelReview
  omp/task/ImplWave1LiveEventsDto
  omp/task/ImplWp1bMinting
  omp/task/ImplWp2bGit
```
Note: the unmerged `omp/task/ImplWave1LiveEventsDto`, `ImplWp1bMinting`, `ImplWp2bGit` tips have subjects matching work that later landed on `main` via other commits (`2c4bc13d`, `c46c63e9`, `1371f283`); do not merge blindly—they are stale worktree branches from implementation tasks.

### 5.4 Canonical chronological list — `git log -60 --format='%h|%ad|%s' --date=short` (verbatim order)

1. `478930f3|2026-12-28|refactor(chat): replace reversed feed with explicit auto-follow state`
2. `4e219c8f|2026-12-28|feat(agent): add swipe-down collapse for prompt cards`
3. `601eac89|2026-12-28|feat(walker,docs): prune .aragent-tmp in traversal; add chat UI design system standard`
4. `4f05bfad|2026-12-28|docs(plan): record chat UI batch closeout on green CI 52174259956 (ccdd905d)`
5. `ccdd905d|2026-12-28|fix(chat-ui): retain bare path rows for per-file diff split`
6. `9fd46655|2026-12-28|fix(chat): clear detekt findings from UI batch and index audit docs`
7. `cb6a57e0|2026-12-28|refactor(chat): remove streaming dock and streaming text row`
8. `46c1d3c2|2026-12-28|fix(chat): remove sidebar cancel-turn and turn-footer cache, restore stick-enter, anchor todo coalescing`
9. `8c064e5e|2026-12-28|fix(chat): anchor toggled digest rows and replace unseen counter with follow state machine`
10. `d0c57869|2026-12-28|refactor(chat-ui): drop streaming pill, tune title weight and metrics`
11. `c2497468|2026-12-28|docs(plan): close Post-Wave-2 Audit PR on green CI 52158757306 (848abaec)`
12. `848abaec|2026-12-28|fix(router): pass SupportedOutputModalities through CPA 0006 to output_modalities`
13. `33fd0e00|2026-12-28|fix(ci): green Post-Wave-2 audit — ask test aligns to optionless-valid, CPA registry test moves into patch 0007, detekt baseline gates new issues only`
14. `18f5427c|2026-12-27|fix(review): restore dropped tokens, Go yaml/registry symbols, enumerate params extraction`
15. `9e2a0891|2026-12-27|feat(audit): Post-Wave-2 hardening — typed ParsedArgs, cancel propagation, leak redaction, CPA metadata, gating lints`
16. `32801670|2026-12-27|fix(engine): restore thinking_level in ModelRequest and drop unused import`
17. `56094f6a|2026-12-27|feat(audit): per-actor ToolRegistry, enable pi-shell minimizer, add leak/cancel tests`
18. `076216da|2026-12-27|fix(android): clone Arc cancelled before spawn_blocking in write_atomic`
19. `f3070747|2026-12-27|fix(audit,ci): fix remaining parity case, redact file_search host paths, propagate write cancel, tighten APK gates`
20. `f060439b|2026-12-27|fix(tests): resolve remaining 15 host test failures in pi-vcs and aragent-engine`
21. `d48aeb47|2026-12-27|fix(ci,fmt): Send actor futures, gix::Result closure, arc4random csprng, rustfmt`
22. `8c00d5d3|2026-12-27|fix(ci): gix-fs direct dep, ChangeRef annotation, read move fix`
23. `c5c5f40a|2026-12-27|fix(ci): forced-include pthread shim instead of macro flags`
24. `d44c24d2|2026-12-27|fix(snapshot): align default store cap with low-RAM profile`
25. `7eb8e437|2026-12-27|fix(ci): stub pthread cancel macros for bionic android24 git build`
26. `31fb240e|2026-12-27|docs: sync PR 2.5 landing across plan, contract and D83`
27. `80c6350e|2026-12-27|refactor(vcs): share INDEX_SHARED_PERMISSIONS with patch writer`
28. `7afce88a|2026-12-27|fix(ci): refresh Cargo.lock edge and GNU source for native git`
29. `e6eca700|2026-12-27|fix(ci): stable zlib fossils URL and prependPath expectation`
30. `591784ac|2026-12-27|fix(pr25): WP-1b/WP-4 review findings`
31. `dbb27b88|2026-12-27|chore(dto): regenerate ProtocolDtos after nightly format`
32. `b1543585|2026-12-27|chore(deps): bump gix to 0.91 and adapt diff rendering to new api`
33. `1371f283|2026-12-27|feat(android): add git port over pi-vcs for workspace repos`
34. `6d769d38|2026-12-27|ci: add native bionic git build job and version pins`
35. `d81b7955|2026-12-27|style(engine): nightly rustfmt WP-1b hunks`
36. `c46c63e9|2026-12-27|feat(edit): thread snapshot store through hashline engine`
37. `b32a0da8|2026-12-27|style(engine): nightly rustfmt pass over PR 2.4/2.5 range`
38. `ce28dfb3|2026-12-27|fix(ci): Xxh32 inherent update and seen-lines deref`
39. `90491fb4|2026-12-27|fix(vcs): absolute PREFIX probe, packed-refs restore, unmerged guard`
40. `81bf6354|2026-12-27|test(chat-ui): include diff suffix in xd resolve header expectation`
41. `f42e9e77|2026-12-27|feat(vcs): require explicit git binary for cli fallback`
42. `7b88607d|2026-12-27|fix(pr25): address WP-0/WP-1a review findings`
43. `c0269c66|2026-12-27|fix(store): backfill fork_of from header and keep oversized status`
44. `d15058bb|2026-12-27|refactor(hashline): derive content tag from line pairs and guard raw mismatch`
45. `e441caeb|2026-12-27|feat(agent): pass device total ram to native runtime init`
46. `c8e08143|2026-12-27|feat(session): persist pinned, archived, fork and turn status in meta`
47. `631e69ba|2026-12-27|fix(ci): restore AstEditTool struct and green compile`
48. `3b87d835|2026-12-27|docs: re-anchor ast_edit citations after cap constants`
49. `d6b460bc|2026-12-27|docs: address PR 2.4 docs review findings`
50. `665ef4ec|2026-12-27|fix(engine): skip steer conversion when turn is cancelled`
51. `35ad7f15|2026-12-27|fix(engine): keep parallel segments across Done slots and recheck steer`
52. `f36a3b4f|2026-12-27|fix(engine): restore ast_edit caps and RecoveryResult Debug`
53. `ecb13580|2026-12-27|docs: sync contracts and plan with PR 2.4 implementation`
54. `36c4b859|2026-12-27|fix(engine): address PR 2.4 integration review findings`
55. `51c4259a|2026-12-27|docs(router): record CPA v8.1.38 pluginhost android build-tag fix`
56. `fef1e586|2026-12-27|fix(pluginhost): exclude android from native loader build tag`
57. `16ed5105|2026-12-27|fix(engine): make staging types publicly re-exportable through ports`
58. `c7c09c22|2026-12-27|fix(ci): restore engine default and fix prior test/compile errors`
59. `6da4b5d5|2026-12-27|docs: codify ADR and research documentation lifecycle`
60. `e53bcd05|2026-12-27|feat(engine): add compaction single-flight guard and overflow retry`

> The 60-commit window stops at `e53bcd05`; older history (PR 2.1/2.2/1.5 etc.) exists below it per `git log -120` and plan baseline. Plan baseline explicit: `571bae1a` plus PR 2.3/UI/router/docs commits (`plan:12-19`).

---

## 6. Working Tree State at Time of Writing

### 6.1 `git status --short --branch` (verbatim)

```text
## main...origin/main [ahead 3]
 M android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt
 M android/agent-app/src/main/res/values-ru/strings.xml
 M android/agent-app/src/main/res/values/strings.xml
?? scout-design-surface.md
?? scout-logging.md
```

### 6.2 Grouped working-tree inventory

#### Modified tracked files (unstaged; worktree column)

| Path | Diff stat | Nature of edit (observed in `git diff`, no secrets) |
|---|---|---|
| `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt` | 79 lines changed in diffstat (`+++++-----------------`); whole diff is +17/−68 across 3 files | Removes the inline `queuedPrompts` Column listing `QueuedPromptChip`s from `ChatContent` (old lines ~1319-1341); changes composer callback `onSend = { ... }` to `onSend = { text -> ... }` returning acceptance boolean; restores composer-cleared draft into VM via `viewModel.updateInput(text)` before `viewModel.sendMessage()`; computes `sendable`, `notBlocked`, `hasContent`, `accepted`; passes `queuedPrompts = state.queuedPrompts.map { it.text }` and `onDropQueued = { index -> state.queuedPrompts.getOrNull(index)?.let { viewModel.dropQueuedPrompt(it.promptId) } }` into the composer; deletes private composable `QueuedPromptChip` (old lines ~1480-1527). Comments in diff: composer clears draft optimistically; sendMessage reads `state.input`; follow state explicit pin on send. |
| `android/agent-app/src/main/res/values/strings.xml` | 3 deletions | Removes strings `queued_remove_description`, `queued_steering_label`, `queued_label` (old lines ~71-76 zone). |
| `android/agent-app/src/main/res/values-ru/strings.xml` | 3 deletions | Removes same 3 strings in Russian (`Удалить сообщение из очереди`, `Корректировка`, `В очереди`). |

- `git diff --stat` verbatim:
  ```text
   .../kotlin/dev/aragent/agent/AgentChatScreen.kt    | 79 +++++-----------------
   .../agent-app/src/main/res/values-ru/strings.xml    |  3 -
   .../agent-app/src/main/res/values/strings.xml       |  3 -
   3 files changed, 17 insertions(+), 68 deletions(-)
  ```
- These are **in-flight uncommitted parent edits**. Do not overwrite; coordinate with owner/parent. No credentials/secrets observed in the diff inspected (`git diff ... | head -200`).
- No staged changes observed (status entries are worktree ` M`; `git diff --stat` shows them; no `M ` in index column). If needed, verify with `git diff --cached --stat` before committing.

#### Untracked files (repo root)

| Path | Bytes | mtime (Pass 1 `stat`) | Coverage | Suggested status |
|---|---|---|---|---|
| `scout-logging.md` | 11,676 | `2026-12-28 09:56:45.606329281 +0500` | Logging dossier (see §4.2): NativeLog/AragentLog/Rust/CPA/swallowed errors/Pass 2 | Untracked; read-only scout output; not part of docs/ inventory; leave untouched unless owner asks to import |
| `scout-design-surface.md` | 10,855 | `2026-12-28 09:58:53.274329232 +0500` | Design-surface dossier (see §4.2): theme/markdown/ToolDetails/sheets/license/Pass 2 | Untracked; read-only scout output; not part of docs/ inventory |

- `wc -c scout-logging.md scout-design-surface.md` = `11676 scout-logging.md`, `10855 scout-design-surface.md`, total `22531`.
- `design-patterns.local.md` exists at repo root (15,574 B, mode 600) but is gitignored (`.gitignore:15`) and is **not** shown in `git status`; local continuation §§10–16 of old `design-patterns.md` (`design-patterns.local.md:1-7`).
- The new handoff pack itself (`docs/status/handoff-packs/pack-5-state.md`) is written by this task; parent dir was created at snapshot time (`docs/status/handoff-packs/`).

### 6.3 What is NOT in this tree (in-flight elsewhere)

- **Slice C (cards/presentation)** is in another agent's isolated worktree, per assignment. Not represented in local branches (`git for-each-ref refs/heads` has only `main` + 5 `omp/task/*`) and not in `git status`/`git log`. Main tree's card code is pre-Slice-C. On merge, expect changes in `android/core/chat-ui/` card/presentation files and `agent-app` card wiring; normative target is `docs/specs/chat-ui-design-system.md:99-213`. Treat current card implementation as baseline only.
- Unpushed commits S/D (`601eac89`, `4e219c8f`, `478930f3`) are on local `main` ahead of `origin/main` (`4f05bfad`). Do not assume origin has them.
- Device-only evidence (PSS, CPA live smoke) is not in repo (see §2.5 / §8).

---

## 7. Frozen Zones + Invariants Cheat-Sheet

Sources: `docs/status/unified-continuation-plan.md` §§I–IV and §§V roadmap (line anchors below), `docs/specs/chat-ui-design-system.md`, `docs/status/chat-containers-unification.md`, plus quick code anchors verified in this snapshot. When plan text and code disagree, code/tests are fact; when implementing, plan §I/§II/§III are hard rules.

### 7.1 Frozen zones (do not edit) — verbatim list

Plan `docs/status/unified-continuation-plan.md:79-82` (working mode item 8):

- `android/feature/*`
- `android/app` (`:app`)
- `:core:data`
- `:core:native`
- `crates/pi-agent` (read-only donor only; never an `aragent-engine` dependency)
- legacy `crates/aragent` runtime/RPC/SQLite
- Do **not** port prototype chrome from `docs/Chat Containers Interactive Prototype.html` (demo buttons, theme/sandbox switches, `Reset`/`Running`/`Idle`).

Spec boundaries (`docs/specs/chat-ui-design-system.md:16-17`): frozen `android/feature/*`, `:app`, `:core:data`, `:core:native`, `crates/pi-agent`. Note `docs/status/chat-containers-unification.md` also says `design-patterns.md` is archive outside git (`:1-8`).

Task-shared frozen list confirms: `android/feature/*`, `android/app`, `:core:data`, `:core:native`, `crates/pi-agent` (read-only donor). Frozen legacy `crates/aragent` also named plan `:83`. Other test/fixture paths: legacy `crates/aragent` includes `crates/aragent/tests/task_process_kill.rs` etc. — don't edit without scope.

### 7.2 Crate boundaries / portability (hard boundary, violation = PR rejection)

Plan §I.1 `:88-96`, §IV `:238-245`, §V `:551-565`:

- `aragent-engine` has **zero** dependencies on Android, JNI, HTTP (`reqwest`), SQLite (`rusqlite`), `fastproot`, `gix`, `russh`, `rmcp`, or legacy `crates/{aragent,pi-agent}` (`:90-95`).
- All platform/network/storage capabilities live behind ports in `ports.rs` with L3 implementations in `aragent-android` (`:94-96`). L4 JNI in `crates/aragent-android/src/jni.rs` per §IV (`:239-240`).
- `eval` (`AndroidEvalKernel`) stays on native bionic Python (`libaragent_py.so`) and is never wrapped in `fastproot` (`:242-244`).
- Default workspace members: `[engine, android]` only (Scout-8 dossier `:14`, root `Cargo.toml:15-19` in that snapshot). Workspace crates include clean donors `crates/{pi-vcs,pi-ast,pi-shell,pi-walker,pi-sys}` and read-only `crates/{pi-agent,aragent}` (`plan:177-179`).
- `pi-agent` is read-only donor; never an `aragent-engine` dependency (`plan:79-83`).
- Ports trait anchors (verified current): `CancelSignal = tokio::sync::watch::Receiver<bool>` `crates/aragent-engine/src/ports.rs:49`, `is_cancelled` `:53`, `wait_cancelled` `:58`, `EventSink:69`, `SessionWriter:115`, `SessionLog:139`, `Workspace:484`, `FileSearch:740`, `ToolContext:878`, `ToolInvoker:976`, `Tool:1077`, `ParsedArgs:1149`, `ValidatedCall:1196`, `Shell:1340`, `EvalKernelPort:1413`, `GitPort:1551`, `WorkspaceResolver:1635`, `ModelGateway:1657`, `ApprovalPort:1705`, `AskPort:1732`, `WebSearchPort:1783`, `Policy:1800`, `tool_definitions():1827`.

### 7.3 Binder budgets (always preserved)

Plan §I.4 `:121-129`:
- Event batch: `MAX_EVENT_BATCH_PARCEL_BYTES = 512 KiB` (UTF-16 × 2). Code: `crates/aragent-android/src/bridge.rs:201` = `512 * 1024`.
- Snapshot reply: `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 KiB`. Code: `crates/aragent-engine/src/domain.rs:642` = `384 * 1024`; snapshot elision loop uses it (`domain.rs:685-803`).
- Event channel: `EVENT_CHANNEL_CAP = 1024` (`bridge.rs:30`), `CONTROL_EVENT_RESERVE = 64` (`bridge.rs:40`), normal limit = cap − reserve (`bridge.rs:43`).
- `ProtocolEventDecoder.kt::durableSeqOrNull()` remains on the 5 watermark events (`SessionRenamed` intentionally excluded) (`plan:127-128`; Scout-9 `:15-19` confirms exactly 5 variants `AssistantMessage`, `UserMessage`, `ToolResult`, `TurnFinished`, `ContextCompacted` at `ProtocolEventDecoder.kt:91-98`).
- Other relevant limits: `MAX_ATTACHMENT_BYTES = 2 * 1024 * 1024` (`domain.rs:153`); hashline `MAX_BATCH_BYTES = 24 * 1024 * 1024` and `MAX_SESSION_REGISTER_BYTES = 16 * 1024 * 1024` (`edit_core/hashline/budget.rs:13,15`).

### 7.4 Android profile + adaptive RAM profile

Plan §I.2 `:98-109`:
- `minSdk = 26`, `targetSdk = 28`, `abiFilters = ["arm64-v8a"]`, `useLegacyPackaging = true`. Code: `android/agent-app/build.gradle.kts:17-18,23,39` (also `android/app/build.gradle.kts:21-22,27,42` frozen legacy).
- Three processes: UI (`dev.aragent.agent`), `:server` (`AgentService`), `:router` (`RouterService`).
- Every packaged `.so` and PIE ELF passes `.github/scripts/check-16kb-elf.sh` (`PT_LOAD p_align >= 0x4000`, no `ld-linux`, no non-bionic `NEEDED`).
- APK budget comfortably under 200–300 MB; heavy images/packages lazy-downloaded on request with mandatory SHA-256 verification.
- `targetSdk > 28` explicitly postponed (`plan:346`).

Adaptive RAM (`plan:110-120`, §I.3 "4 GB minimum, auto-detect via ActivityManager"):

| Resource | 4 GB profile | 8+ GB profile |
|---|---|---|
| router `GOMEMLIMIT` | `128MiB` (not 192MiB) | `192MiB` |
| `plugin_shim` `GOMEMLIMIT` | `48MiB` (not 64MiB) | `64MiB` |
| `SnapshotStore` cap | `8 MiB` | `24 MiB` |
| `MAX_CACHED_WORKSPACES` | `2` | `4` |
| guest shells | `1` | subagent limits `4–8` only under Phantom Process Killer Gate |
| `task.maxConcurrency` / `MAKEFLAGS` / `CARGO_BUILD_JOBS` | `2` / `-j2` / `2` | — (per profile/contract) |

- Code/commit evidence: `e441caeb feat(agent): pass device total ram to native runtime init`; `d44c24d2 fix(snapshot): align default store cap with low-RAM profile`; SnapshotStore in `crates/aragent-engine/src/edit_core/hashline/` (plan `:456-461` describes caps and features).
- **Rule:** do NOT touch `GOMEMLIMIT` before device PSS measurement (`plan:528-529`).

### 7.5 Cryptography / Termux compatibility

Plan §I.5 `:130-135`:
- In `reqwest`, `russh`, and every TLS/SSH client use `rustls-no-provider` + `ring`; **never** enable `aws-lc-rs` (breaks Termux builds and duplicates crypto providers).
- Termux/Bionic constraints: `$HOME`/`$PREFIX`, arm64; no systemd/Docker/glibc assumptions; native git ELF built with `aarch64-linux-android24-clang`, `-Wl,-z,max-page-size=16384`, `check-16kb-elf.sh` (`plan:499-503`).

### 7.6 Security / secrets / hooks

Plan §I.6 `:136-155`:
- User secrets (`openCodeKey`, Git HTTPS tokens, search/MCP/remote API keys, SSH keys) are **write-only** in `RouterCredentials` (Android Keystore `AES/GCM/NoPadding`, names validated by `^[A-Z0-9_]+$`). Never write them into `config.yaml`, `.git/config`, URLs, chat history, or guest env; never overwrite a working key before candidate passes validation (`:138-143`).
- No hidden auto-inheritance from `.claude`, `.cursor`, `.opencode`, `.gemini`; only explicit UI import with preview (`:144-147`).
- Hooks Security Gate (`:148-154`): hook format Claude Code compatible (`hooks.json`), silent `exit 0` means "no objection" (continue normal `Policy`/`Approval`); project/agent-authored hooks **cannot** return `allow` to bypass `Approval`/hard-deny; any write/edit under `.aragent/hooks/` requires explicit `Approval` with diff, even under YOLO.
- For CLI inside `fastproot` (e.g. `claude`), use a separate revocable non-management CPA `api-keys` key limited to `/v1/*`; never expose `management_secret` (`:152-155`).
- No host-path leaks into model/UI-visible outputs (Post-Wave-2 fixed 3 file_search leaks per `plan:536-539`; spec `docs/specs/chat-ui-design-system.md:246-248`: zero raw paths/secrets in model-visible outputs; headers only `SmartPathText`).
- DataStore multi-process constraint: DataStore read/written **only by UI process**; `:server`/`:router` receive config/credentials via IPC/args and never open DataStore (`deferred-implementation-plan.md:104-109`).

### 7.7 License gate D83

Plan §I.7 `:156-166`:
- Rust crates globally reject GPL/AGPL/LGPL in `deny.toml` / `about.toml` (including `GPL-2.0-with-linking-exception`).
- Separate ELF binaries executed via `fork`/`exec` without linking into our `.so` (native bionic `git`) allowed only through D83: ADR in `docs/decisions/architecture-decisions.md`, `COPYING` + dependency licenses in `THIRD-PARTY-NOTICES.apk.txt`, pinned versions + SHA-256 source tarballs, public build script in repo.
- File icons: only MIT Material Icon Theme `5.41.0`; never `vscode-icons` graphics (CC BY-SA 4.0) (`:165-166`; research `docs/status/file-icons-research.md:42-54`).
- PR 2.5 native git ELF: `libaragent_git.so` + `libaragent_git_https.so` (static libcurl + TLS + zlib, no third-party `.so`) + `assets/cacert.pem`; provisioning symlinks in `filesDir/bin/git` etc. (`plan:494-517`).

### 7.8 Reuse-First Gate summary (permanent rule, >150 LOC)

Plan §II `:168-206`:
- Before writing any nontrivial subsystem (`> 150 LOC`), check:
  1. Fresh upstream OMP: tag **`v19.8.14` = `b5d5c0788df0edc83b960a1765eae2158de9b53e`**, `main = a5437f9f4403f4ea4347352bea1a2b22e7a82cd5`; frozen TS hashline authority `@oh-my-pi/hashline 18.1.5` (`~/tmp/omp-ts-hashline-18.1.5/package/src`). `3766207235…` is an earlier catalog-PR merge / historical pin, **never** the tag (`plan:16-18`).
  2. In-repo donors: clean crates `crates/{pi-vcs,pi-ast,pi-shell,pi-walker,pi-sys}` and read-only modules in `crates/{pi-agent,aragent}`.
  3. Order of choice: **(A)** connect/vendor clean MIT crate → **(B)** port clean module + test vectors behind our port → **(C)** implement from scratch only after proving closure/platform incompatibility and recording rationale in plan before coding.
- Recorded decisions (`:180-206`):
  - `edit_core/hashline`: Option **B** clean port with MIT attribution in `THIRD-PARTY-NOTICES.txt`; `omp-edit` rejected (`omp-vfs`/`omp-xfs`/`omp-ast` closure); landed `b2937a95` + fix `5becb880`/`571bae1a`; details `status/omp-hashline-reuse-decision.md`.
  - Local `GitPort`: reuse `crates/pi-vcs` (update `gix >= 0.91.0` + SHA-pinned `clone`); network Git separate native bionic `git` ELF under D83 (PR 2.5).
  - Subagents `TaskTool`: Gate clause-3 rejection of wholesale OMP `task/executor.ts` (~6800 LOC, Bun/IRC/OAuth/MCP) and `pi-agent/tools/task.rs` (6499 LOC + legacy closure); port only clean algorithms (`parallel.ts` semaphore, `ArtifactManager`, `canSpawnAtDepth`, ID allocator) over our `SessionActor`.
  - MCP: port clean `crates/pi-agent/src/mcp/` (`rmcp 3.9.0`) into `aragent-android` without legacy runtime (Track B).
  - Hooks/Skills/Memory/HTML→MD/Minimizer/JS runner/`@file`: adapt/port `pi-agent/src/hooks.rs`, `aragent/src/skills.rs`, `aragent/src/memory_store.rs` (fix missing `facts_au` trigger), `eval/output.rs::html_to_markdown`, enable `minimizer` feature of `pi-shell`, use `runner_qjs.js` over built `libaragent_qjs.so`, copy standalone `WorkspaceFileIndex.kt` without connecting `:core:data`.
- OMP SHA facts also in `docs/status/omp-ts-version-diff-2026-12-27.md:10-25` (hashline 18.1.5 frozen; Rust v19.8.14 ≡ main except `sloppy/apply.rs`).

### 7.9 Validation ladder (mandatory verification gates on every PR)

Plan §III `:208-226` + working mode `:44-86`:
1. **Never run heavy local builds in Termux** (`cargo build/test/nextest`, `gradlew`, `kotlinc`); CI is compiler and test runner (`:210`).
2. **Mandatory light local checks before push** (`:212-220`):
   - `rustfmt --check` on touched Rust files (nightly rustfmt parse)
   - `ktlint --editorconfig .editorconfig` on touched Kotlin files
   - `python3 -m py_compile` on touched Python files
   - `python3 scripts/gen-protocol-dto.py --check` (regenerate first after `protocol.rs`/`domain.rs` changes)
   - `python3 scripts/enumerate-contracts.py --check`
   - `python3 .github/scripts/check-docs.py`
   - `git diff --check` and clean `git status`
3. **Double self-review before push** (`:56-63`, `:221-223`): Pass 1 compile/API/contract (signatures, imports esp. `#[cfg(unix)]`/`#[cfg(target_os = "android")]`, future `Send`-ness, sync `docs/contracts/*.md` + plan in lockstep, license files `deny.toml`/`about.toml`); Pass 2 edge cases/security/UX (cancel-safety, no host-path leaks, no `Policy`/`Approval` bypass, Binder/RAM budgets, deterministic tests).
4. **Independent reviewer gate** (`:64-68`): reviewer returns APPROVE/APPROVE-WITH-NITS for exact reviewed range before push (unless user orders earlier); fixes re-reviewed by same reviewer. Green CI does not replace review.
5. **After green CI** (`:69-73`): confirm both `android-apk.yml` and `docs-lint.yml` green (do not swallow failures); download APK with command below; verify `.sha256`; record commit SHA, CI run ID, APK path in plan; mark PR closed.
6. **Docs & hygiene** (`:74-78`): `docs/contracts/*.md` always current; canonical git author `SklUpp <243209465+SklUpp@users.noreply.github.com>`; every ~30–40 commits a unification/deadweight audit; no junk files (`rustc-ice-*.txt`, `B0===`, `.trash-*`).
7. **Ask user only on real blocker or code conflict**; never re-ask fixed product decisions (`:85-86`).
8. **Reviewer/PR closure artifacts:** record exact CI run IDs + APK sha256 in plan (`plan:14-19`, `:682-724`); existing APK examples: `32801670` 62,832,640 B sha256 `573d95a9…f584ec81ff`; `848abaec` 62,849,700 B sha256 `9584ce3b…480f59da43`; `ccdd905d` 62,848,756 B sha256 `39088276…0d3b42277`.

### 7.10 Artifact download command (verbatim)

Plan `:69-72`:
```text
gh run download <run-id> -n agent-apk -R SklUpp/rust-agent --dir ~/apk/agent-<shortsha>
```
Then verify `.sha256` sidecar (`sha256sum -c` per plan `:708-711`), record commit SHA + CI run ID + APK path in plan, mark PR closed.

### 7.11 Fixed product & architectural decisions (condensed, plan §IV `:227-347`)

- **Q1–Q6 accepted** (`:229-237`): single read-only `Ask` card; external search with free DuckDuckGo fallback (`router/tls.rs` stays); pending `approval`/`ask` survive backgrounding; `eval_kernel` defaults to session-mode with pure Python and no IPython magics; Phase 2 `D6 = apply_patch {input}` + `patch` alias; `D7 = ast_edit` stop-on-stale; `D1 = OMP-compatible xxh32(normalize, 0) & 0xFFFF` (BOM stripped before hashing, `xxhash-rust` workspace dep); `enforce_seen_lines = false`; `openCodeKey` from `RouterScreen` into OpenCode Go CPA plugin; `AskQuestion.hint` in schema.
- **Unified roles** (`:245-248`): only two model slots `default` + optional `fast` (fallback to default). `AgentRole`: `main` (`default`, all tools), `explorer` (`fast`, read-only, `max_steps = 15`), `worker` (`default`, all tools, `max_steps = 20`), `reviewer` (`default`, read-only + diff); oneshot `compaction`/`title`/`memory_reflect` use `fast`.
- **Tools and parallel batches** (`:249-258`): `think`, `todo`, `apply_patch` (alias `patch`, edit variant not separate UI card), `web_fetch`, `task` (subagents), `retain`/`recall`/`reflect`/`memory_edit`, `session_search`, built-in `brush` (`PiShellAdapter` fallback). Batch concurrency `Shared` up to 4 parallel, `Exclusive` sequential, history in original `tool_calls` order; on steering remaining batch calls get skipped result.
- **Current tool registry fact (verified)**: 15 built-in tools in `default_registry()` order (`crates/aragent-engine/src/tools/mod.rs:47-68`): `ReadTool`, `WriteTool`, `EditTool`, `ApplyPatchTool`, `BashTool`, `GlobTool`, `GrepTool`, `AstGrepTool`, `TodoTool`, `ThinkTool`, `WebSearchTool`, `AskTool`, `AstEditTool`, `EvalTool`, `GitTool`. Test `all_fifteen_schemas_closed_and_reject_unknown_args` asserts `definitions.len() == 15` and names array `[read, write, edit, apply_patch, bash, glob, grep, ast_grep, todo, think, web_search, ask, ast_edit, eval, git]` (`tools/mod.rs:243-265`); nested schemas closed too (`:268-330`); module list `mod apply_patch; mod ask; mod ast_edit; mod ast_grep; mod bash; mod edit; mod eval; mod git; mod glob; mod grep; mod read; mod think; mod todo; mod web_search; mod write;` (`:6-20`); top doc comment says "all 15 builtin tools" (`:1-2`).
- **Editing/Hashline** (`:259-266`): `EditEngine` modes `Replace`, `ApplyPatch`, toggleable `Hashline` (`[path#TAG]` + `N:` + `SnapshotStore`, `enforce_seen_lines = false` default); no auto-routing/fallback; explicit mode from settings; strict closed schemas; relative paths only; `WriteTool` strips copied hashline prefixes; full port landed; `SEEN_LINE_REVEAL_ROW_CAP = 80` + wide/unverified branch landed PR 2.4 (`hashline/mod.rs:223,227-251`).
- **Hooks pipeline** (`:267-273`): L0 Observer (`on_turn_start`, `on_turn_end`, `on_tool_result`); L1 Mutator (`before_model_call`, `run_before_mutators(call)` `hooks.rs:333`, `after_tool_call`); L2 Gate (`Policy`, `ApprovalPort`, `run_gates(...) -> HookDecision` `hooks.rs:342`; sequential `before_tool_call` = composition `hooks.rs:365-368`); L3 Stream Interceptor (TTSR by `matcherDigest`/`matcherEntries`, `repeat_gap=None` once per session / `Some(gap)` re-eligible after ≥gap completed turns, `reset_session` on rewind/compaction, `ttsr_injection` written to journal). Hooks Security Gate applies (I.6).
- **Memory** (`:276-280`): OMP-style `retain`/`recall`/`reflect`/`memory_edit`, `memory://root`, `memory://<id>`, `MemoryStore` port, local SQLite/FTS5 (`mnemopi` approach, `user`/`project` banks, missing `facts_au` trigger added, index `<= 4 KiB` in `context_build.rs`).
- **Rewind with code** (`:281-285`): Git projects use private refs `refs/aragent/checkpoints/<session_id>/<turn_seq>` via git `write_tree` (never touch `HEAD`/branches/index); outside Git file undo-log from `EditEngine`/`WriteTool` with explicit bash side-effect warning.
- **Agent Hub** (`:286-289`): active-worker indicator in chat status bar → BottomSheet with role, status, `lastIntent`, tokens/cost, live transcript on demand, `Steer`/`Kill` per worker without cancelling parent.
- **Composer/UX** (`:290-295`): slash commands (`/compact`, `/model`, `/think`, `/plan`, `/review`, `/rewind`, `/skill:<name>`, `/export`, `/clear`) + fuzzy `@` file mentions (`WorkspaceFileIndex` standalone in `:agent-app`) and skills; smooth Markdown/code streaming with auto-scroll detachment, diff/artifact viewer, context/cost indicator, session/project export.
- **UI polish target** (`:296-318`): landed `2229019d` + status slot test `571bae1a`; normative detail `status/chat-containers-unification.md §1`; highlights: Output/Diff containers radius 8dp + symmetric padding; `BlockMaxHeight=300dp` (code `android/core/ui/src/main/kotlin/dev/aragent/core/ui/Tokens.kt:63` `blockMaxHeight=300.dp`, `:83 LocalBlockMaxHeight`); shorter expandable rail; standard green/red diff only; staged `ast_edit` header chip; normal `write` plain content + written line count (no diff); headers without trailing colon; unified display names; `xd://resolve/reject` shown as `xd resolve`/`xd reject`; facts after arguments; single-file `ast_edit` stats deduped; Read external-open viewer; expanded Input wraps; 6dp Input/Output gap; Thinking italic muted; Markdown prose non-bold; compact diff gutter; segment `/` path ellipsis; mono 11.5–12sp/16.5sp; status bar 40dp / touch 36dp with fixed 24dp indicator slot; MD3 `CircularProgressIndicator`; model-picker overscroll guard; streaming block order + stable end-of-stream scroll; FAB never covers content.
- **Background/network/Android** (`:319-326`): persistent FGS notification + `PARTIAL_WAKE_LOCK` (timeout + guaranteed release) + interactive `ApprovalRequested`/`AskRequested` notifications (Allow/Deny, quick options, `RemoteInput`) + battery-optimization prompt + Phantom Process Killer note; `ConnectivityManager.NetworkCallback` updates `FP_DNS`; `turn_loop.rs` backoff/`Retry-After` + reconnect banner.
- **Linux Env (B1–B5)** (`:327-345`): fastproot arm64 (`seccomp RET_TRAP` + `SIGSYS` + `svc` patching + `libfp_preload.so`, no `ptrace`); open-source APK targetSdk 28 + useLegacyPackaging true; minimal arm64 rootfs + optional lazy images; persistent `/bin/sh` inside fastproot with YOLO default + `BashAwarePolicy` hard-deny; local projects only (no SAF), under `filesDir/agent/workspace/<id>`.
- **fastproot contract** (`:326-345`): pin release tag + `SHA256SUMS.txt`; fetch lockstep trio `jniLibs/arm64-v8a/{libfastproot.so, libfastproot_loader.so, libfp_preload.so}` from one release (requires LICENSE + tag `v0.2.0` upstream); verify `p_align >= 0x4000`; all interaction isolated in `crates/aragent-android/src/fastproot.rs` using only public CLI (`--clean-env`, `--kill-on-exit`, `-0`, `-r`, `-b`, `-w`, `--probe`, `--doctor`) and public env (`FP_TMP_DIR`, `FP_DNS`, `FP_RESOLV_CONF`, `FASTPROOT_LOADER`); never touch `.fp-*`/`FpConfig`/`__FP_*`/`FP_CFG_*` or launch loader directly; layout `filesDir/linux/{rootfs/<profile>, overlays/<profile>, tmp}`; never mount `sessions/`, `router/`, `config/` into rootfs or pass `openCodeKey`/MCP secrets into guest env; process budget (phantom killer ~32): max 1–2 live guest shells, `MAKEFLAGS=-j2`, `CARGO_BUILD_JOBS=2`, `OMP_NUM_THREADS=2`, `HOME=/root`, `TMPDIR=/tmp`, `TERM=dumb`, `LANG=C.UTF-8`; fallback to `PiShellAdapter` if `--probe` fails or rootfs missing.
- **OMP target slice** (`:342-346`): `Thinking-level UI`, `web_fetch`, `Skills`, `Rich display` from `eval`, Python-to-Tool Bridge, `MCP`, `Subagents`, `Memory`. Interactive terminal out of scope until separate request. `targetSdk > 28` postponed.

### 7.12 Current UI code facts (quick verified anchors, post Slice S/D local commits)

| Fact | Anchor |
|---|---|
| Feed is not reversed (`reverseLayout = false`) | `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt:878` |
| `FollowState` enum + `resolveFollowState` | `android/agent-app/src/main/kotlin/dev/aragent/agent/ChatScrollPolicy.kt:18,38-47` |
| `FollowState.PINNED_FOLLOW` initial state per session | `AgentChatScreen.kt:560-562` |
| Follow-state pin on send / explicit callbacks | `AgentChatScreen.kt:596-705,724-725,768,1100-1101,1341-1342` |
| `StreamingDock` removed (grep no hits in android/crates) | `git show cb6a57e0`; `grep -rn StreamingDock android/ crates/` → empty |
| `BlockMaxHeight = 300dp` + composition local + legacy getter | `android/core/ui/src/main/kotlin/dev/aragent/core/ui/Tokens.kt:63,83,120`; consumed in `ChatToolCards.kt:108,697`, `ChatTimelineComponents.kt:74,577` |
| Cache-read footer only when > 0 | `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatTimelineComponents.kt:763,771` |
| Inline-code pill uses narrow U+2009 padding inside span | `android/core/ui/src/main/kotlin/dev/aragent/core/ui/RichContent.kt:403-418` (comment/space lines ~408-414) |
| Spec normative priorities/tests | `docs/specs/chat-ui-design-system.md:12-14,246-255` |

### 7.13 Source-of-truth hierarchy quick reminder

1. User target decisions: `docs/decisions/omp-discussion-2026-11-29.md` + `architecture-decisions.md` (journal wins over older targets).
2. Forward plan / process gates: `docs/status/unified-continuation-plan.md`.
3. Normative stack spec: `docs/architecture/minimal-agent-router-implementation.md` (+ §14 log).
4. Contracts: `docs/contracts/execution-contract.md` (and provider/MCP, cross-os exec proposals).
5. UI norms: `docs/specs/chat-ui-design-system.md` (newest, wins over audit dossiers) + `docs/status/chat-containers-unification.md`.
6. Facts: code + tests + green CI/APK evidence in plan/registries. Docs stale flags §1.2 are documentation defects, not permission to ignore existing code.

---

## 8. Open Defects Registry (current plan docs markers, deduped)

> Method: grep for `TODO|OPEN|BLOCKED|pending|DEFERRED|Остаётся|открыт|blocker|device-pending` in current plan docs (`unified-continuation-plan.md`, `chat-containers-unification.md`, `edit-modes-design.md`, `deferred-implementation-plan.md`, audits, specs) plus code spot-checks. Dedupe by root item; superseded/stale items marked as such. Statuses are as written unless marked "verified fixed".

### 8.1 Blockers / externally gated / device-pending

| # | Item | Status / detail | Anchors | Notes / superseded? |
|---|---|---|---|---|
| 1 | **4 GB device PSS measurement** | Open; device-only. Plan: "do not touch GOMEMLIMIT before PSS". Needed to validate 4 GB profile (`128MiB`/`48MiB`/8MiB/2). | `plan:110-120`, `:528-529`, `:700-701`, `:713-715` | No code fix; blocks GOMEMLIMIT tuning. Also referenced `docs/status/chat-containers-unification.md` device QA? No, PSS is runtime memory measurement. |
| 2 | **CPA live smoke (`model(level)` / `usage`)** | Open; device-pending. Cache audit additionally lists live SSE capture by family (Claude/Codex/Gemini/DeepSeek-passthrough, opencode-go plugin), which build runs, visibility of `LegacyMessageFooter`, D3 trigger. | `plan:528-529`, `:700-701`, `:713-715`; `cache-tokens-audit-2026-12-28.md:95-104` | Not closed by Post-Wave-2 code PRs (explicitly device-pending at both registrations). |
| 3 | **fastproot Track A — LICENSE + tag `v0.2.0` gate** | Blocked externally: unblocked only after `fastproot` repo adds `LICENSE` and tag `v0.2.0` (jnilibs zip + `SHA256SUMS.txt`); also `p_align >= 0x4000`, lockstep trio, contract rules in §IV. | `plan:326-345`, `:638-650` | Do not vendor fastproot or add ad-hoc binaries before gate. `fastproot` source `~/tmp/fastproot` (`plan:19`). |
| 4 | **Slice C (cards/presentation) in flight** | In-flight dependency, not defect: another agent's isolated worktree; not in main; card/presentation areas will change on merge. Local main currently has S+D + spec commits unpushed (`ahead 3`). | Assignment context; `git log origin/main..main`; `plan:716-720` (stale status) | Coordinate edits to card/presentation files; wait for merge before finalizing cards. |
| 5 | **UI device-pending: smoothness + per-chunk recomposition (dockless feed)** | Open device QA; UI batch closeout lists this plus CPA smoke + 4GB PSS. | `plan:713-715`; `chat-containers-unification.md:468-479` (older device QA pending) | Related spec requires tests at `docs/specs/chat-ui-design-system.md:246-255`; device QA still outstanding. |
| 6 | **PR 2.5 deferred within scope**: undo-log outside Git; network git via ELF + Keystore token injection; `find` tool moved to PR 4.2 | Open/deferred design scope. Rewind outside repo restores journal only — fail-closed, no file undo; network git provisioning exports paths only, never credentials. | `plan:471-477`, `:693`; `:579-591` (find tool PR 4.2) | Not blockers for Phase 2; implement in later PRs. |
| 7 | **`targetSdk > 28` postponed** | Explicit product deferral, not defect. | `plan:346` | — |
| 8 | **Interactive terminal out of scope** | Explicit scope boundary until separate request. | `plan:342-346` | — |

### 8.2 Open design/decision items in active normative docs

| # | Item | Status / detail | Anchors | Notes / superseded? |
|---|---|---|---|---|
| 9 | **edit-modes D2: read annotation format** | Open: `[path#TAG]` in content vs details-only/opt-in (PR 2.5 SnapshotStore; format compatible with `READ_SNAPSHOT_HEADER_REGEX`). | `edit-modes-design.md:434-435`; `:403-450` | D2/D3/D4/D5 listed as open at `:428-445` (D1/D6/D7 resolved). SnapshotStore + minting landed PR 2.5 (`plan:452-470`), but doc status still open—verify decision record/plan before changing. |
| 10 | **edit-modes D3: schema selection** | Open: how to switch schema by `edit.mode` given static `Tool::schema()` — context factory in session vs separate tool registration (no auto-routing). | `edit-modes-design.md:436-437` | — |
| 11 | **edit-modes D4: default mode** | Open: `Replace` as default absent setting (recommended) vs `Hashline` as OMP; current PR 2.3 default = `Replace`, `enforce_seen_lines=false`. | `edit-modes-design.md:438-439` | Document says currently Replace default; decision still marked open. |
| 12 | **edit-modes D5: `patch` JSON mode** | Open: do in Phase C or defer (currently `edits[]` occupied by legacy batch). | `edit-modes-design.md:440` | — |
| 13 | **chat-containers: P3 stripe alignment** | Open: thinking stripe inside card padding vs digest stripe at feed edge; needs visual/device check. | `chat-containers-unification.md:313-350` (remains/requires confirmation), `:467-469` | Some parts of §2 may be superseded by 2026-12-28 design-system spec (`docs/specs/chat-ui-design-system.md`) — check spec before fixing. |
| 14 | **chat-containers: engine `ask` residuals** | Open: reserved "Custom answer…" label and optionless question in engine `ask.rs`, duplicate question ids; also earlier `N notes` in read header removed (closed QA 2026-12-27). | `chat-containers-unification.md:313-350`, `:379`, `:467-469`; decision list `:481-579` | Verify `ask.rs` code and Post-Wave-2 ask hardening (`plan:533-539`, `33fd0e00` test aligns optionless-valid) — likely partially closed; mark **partially UNVERIFIED**; check `ask.rs`/tests before touching. |
| 15 | **chat-containers: device visual QA** | Open: full visual correspondence with prototype on device. | `chat-containers-unification.md:327-350`, `:468-479` | Overlaps UI device-pending (#5) and spec test requirements. |
| 16 | **chat-containers open backend choices** | Open (not selected): read heuristics comma/whitespace/suffix (`D-BE-1` defers); bash `env`/concurrency; edit naming/default mode (D6 naming resolved; default mode D4 in edit-modes). | `chat-containers-unification.md:434-447`, `:570-578` (`:576-577` explicitly open) | D-BE-1..4 listed `:570-578`; D6/D7 resolved noted `:576-578`. |

### 8.3 Deferred implementation plan open/deferred items

| # | Item | Status / detail | Anchors | Notes / superseded? |
|---|---|---|---|---|
| 17 | **C1b-2c TypedTool typed-args pipeline** | **DEFERRED (tracked follow-up)**: design typed arg decode/validate/execute adapter over existing per-tool `Value` schemas without changing wire JSON/error text; prerequisite explicit brief/decision; files `ports.rs`/tool modules/`args.rs`/tests. | `deferred-implementation-plan.md:626-638`; also `:604-625`, `:268` | **Partially superseded by Post-Wave-2**: typed `ParsedArgs` landed (`plan:533-539`; `crates/aragent-engine/src/ports.rs:1077-1230`, enum at `:1149`, `ValidatedCall` carries parsed). Check actual tool coverage before starting; doc status not updated. |
| 18 | **L11b legacy boundary** | Pending: transfer only `WorkspaceSafRepository`, `ProjectsPaneLayout`, `WorkspaceFileIndex`, `SessionTreeSheet`, ZIP/HTML export, `LogsViewerPane`, `/slash`/`/btw`/`!bash`; never `:core:data` RPC, `AgentConnection`, pi-agent. | `deferred-implementation-plan.md:823-852`, `:119-121` | L11a DONE (partial `c6559ec5` + audit closed). |
| 19 | **C4b multi-process boundary + RouterCredentials migration QA** | Open QA/validation: DataStore only UI process; multi-process boundary and RouterCredentials migration validation; P3 migration integration test residual without Robolectric/instrumentation; device upgrade QA required. | `deferred-implementation-plan.md:104-125` (C4b facts `:75-109`; C4b section `:750-776`) | C4b implementation DONE (`7a98f440`, `7306be09`, APPROVE-WITH-NITS); QA/validation still open. |
| 20 | **Legacy `feature/chat` tool-row migration** | Deferred (no owner/commit assigned). | `deferred-implementation-plan.md:119-121` | Frozen legacy zone `android/feature/*`; do not edit without explicit scope. |
| 21 | **Deferred plan C2/C3/C6 heading statuses** | Headings lack `DONE` marker for C2 (typed IPC), C3 (thin ViewModel), C6 (L9 design-system unification); however archive `large-work-plan.md` marks L4/L7/L9 DONE (`L4 :131-147`, `L7 :171-185`, `L9 :204-220`) with commits `369de2b1`, `8fbea7c5`, and `deferred:773` notes C3 review/CI pending locally. | `deferred-implementation-plan.md:718-737`, `:790-801`; `docs/archive/large-work-plan.md:131-147,171-185,204-220` | **Likely superseded/completed** per archive + later waves; do not restart. Status **UNVERIFIED** against current code (no full check). |
| 22 | **Deferred plan top status pending lines** | Stale status markers: `:42-56` say PR 2.3 review/push pending and PR 2.4/PR 2.5 exact-SHA CI pending. | `deferred-implementation-plan.md:42-56` | Superseded by `plan:682-699` (all closed on green CI). Documentation defect only. |

### 8.4 Audit findings (pre-fix snapshots) and their current status

| # | Item | Status | Anchors | Notes |
|---|---|---|---|---|
| 23 | **Cache audit D1 — per-message footer `cache 0` / `cache –`** | **Verified fixed in current tree**: footer now gates `message.cacheRead?.takeIf { it > 0L }` before adding `chat_metrics_cache_read`. | Audit `cache-tokens-audit-2026-12-28.md:71-76`; code `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatTimelineComponents.kt:763,771` | Audit snapshot at `c2497468+` predates fix. |
| 24 | **Cache audit D2 — turn footer aggregated cache segment** | Open product decision: OMP hides turn-summary cache by design; our `ChatTurnFooter` sums cache per request. | `cache-tokens-audit-2026-12-28.md:77-80` | Not checked against later changes; **UNVERIFIED** current code; needs product decision. |
| 25 | **Cache audit D3 — stale partial sum preference (`backend > local`)** | Open hardening: `TimelineProjector.kt:942-948` prefers backend fields independently; suggested `max(backend, local)` or remove preference. | `cache-tokens-audit-2026-12-28.md:81-84` | **UNVERIFIED** whether current code changed; check `TimelineProjector.kt`. |
| 26 | **Cache audit D4 — DeepSeek detection bucket** | Open low severity accounting bucket only (display neutral); Rust DeepSeek detection broader than OMP; point `usage.rs deepseek_style`. | `cache-tokens-audit-2026-12-28.md:85-88` | **UNVERIFIED** current code. |
| 27 | **Cache audit D5 — synthesized `Some(0)` CPA Claude** | Open low/cosmetic; leaks 0 instead of absent into session stats (affects display only via D1). | `cache-tokens-audit-2026-12-28.md:89-90` | **UNVERIFIED**. |
| 28 | **Cache audit D6 — arrows ↑/↓ and `formatTokens` promo** | Open low/cosmetic; `999_950 → "1000.0k"` without M promotion (`Formatters.kt:9`); OMP formatNumber unverified. | `cache-tokens-audit-2026-12-28.md:91-94` (approx lines) | **UNVERIFIED**. |
| 29 | **Cache audit D7 — legacy `:app`/`:feature:chat` usage parser** | Legacy-only: reads camelCase keys, doesn't understand engine snake_case → usage null in legacy build (`-PincludeLegacy=true`); default `:agent-app` correct. | `cache-tokens-audit-2026-12-28.md:94-96` (approx) | Frozen legacy zone; confirm before touching (likely out of scope). |
| 30 | **Cache audit D8 — no double-count** | Verified no bug (disjoint subtraction, pending via `take()`, snapshot replaces not increments). | `cache-tokens-audit-2026-12-28.md:96-98` (approx) | Not a defect. |
| 31 | **UI audit items A1–A8, B9–B21 (pre-fix)** | Pre-UI-batch defects; many fixed by `d0c57869..ccdd905d`; two verified fixed via code: item 21 inline-code spacing (now `\u2009` in `RichContent.kt:~410-414`) and item 5 premise (StreamingDock removed). Remaining status **UNVERIFIED**. | `ui-scroll-cards-audit-2026-12-28.md:20-86` | Do not act on dossier without re-checking current code; normative target is `docs/specs/chat-ui-design-system.md`. |
| 32 | **UI audit ambiguities requiring orchestrator decision** | Items 2 (dead fold-compensation vs `requestScrollToItem` re-anchor; needs device trace), 5 (stale premise StreamingDock removed), 7 (Todo rows meaning), 11 (which stripe), 12 (processed files definition), 16 (duplication source; needs sample `detailsJson`), 17 (engine `git` tool name/args; now exists with 15 tools), 19/20 (OEM font faces). | `ui-scroll-cards-audit-2026-12-28.md:87-97` | Some now resolvable: #5 superseded by `cb6a57e0`; #17 git tool now in registry (`tools/mod.rs:47-68`, `git.rs` present). Others need spec/decision. |
| 33 | **UI audit extra defects** | Dead `FoldScrollCompensation` zero providers (`CTC:1745-1753,1900-1938`); FAB sentinel scroll (`ACS:1124`); metrics auto-scroll re-fires (`CTF:345-350`); missing viewer icon size token (`BC:339-344`); dead `turnPillLabelOf`/`aggregatePillLabel` (`TD:312-317`); expandedDigestKeys coupling (`ACS:959-975`); per-line ok leak (`TPr:786-793`). | `ui-scroll-cards-audit-2026-12-28.md:98-106` | Pre-fix snapshot; **UNVERIFIED** whether fixed in UI batch; check current code. |

### 8.5 Documentation defects detected by spot checks (stale facts)

| # | Doc:line | What it says | Contradicting current fact/anchor | Suggested action |
|---|---|---|---|---|
| D-1 | `docs/architecture/minimal-agent-router-implementation.md:13,95,295,477,988,1590` | "registry из 14 tools" | 15 tools now incl. `git` (`tools/mod.rs:1-2,47-68,243-265`; plan `:468`) | Update to 15 tools + `git` when touching doc. |
| D-2 | `docs/architecture/minimal-agent-router.md:14,272,470,553` | "14 tools" | same 15 tools | Update. |
| D-3 | `docs/architecture/improvement-roadmap-vs-original.md:16` | hashline "in progress/not landed" | PR 2.3 landed + PR 2.4 tails (`plan:373-394`, `:399-451`; `edit_core/hashline` code) | Fix banner wording. |
| D-4 | `docs/status/chat-containers-unification.md:355,431,443,478,565` | hashline/UI polish "in progress", "landed не утверждается" | UI polish landed `2229019d`/`571bae1a` (`plan:296-318`; README `:49`); UI batch closed `ccdd905d` (`plan:702-715`); hashline landed PR 2.3/2.4 | Mark historical status or update. |
| D-5 | `docs/status/chat-containers-unification.md:57-58` | streaming block above stream described | StreamingDock/streaming text row removed `cb6a57e0` (grep no `StreamingDock`) | Historical note. |
| D-6 | `docs/status/edit-modes-design.md:49-54,235,274,425-426` | read no `[path#TAG]`/snapshot; "PR 2.4 final review/CI pending" | PR 2.4 closed (`plan:399-400`); PR 2.5 SnapshotStore+minting landed (`plan:454-470`) | Update status clauses. |
| D-7 | `docs/status/deferred-implementation-plan.md:42-56` | PR 2.3 review/push pending; PR 2.4/2.5 CI pending | PR 2.3 landed/pushed; PR 2.4/2.5/Post-Wave-2 closed (`plan:373-394`, `:682-701`) | Update top update block. |
| D-8 | `docs/status/pr15-pr23-implementation-summary.md:10,18,33,39,470,544` | "review/push pending; full port not landed"; PR 2.5 not started | Same as D-7; PR 2.4/2.5 closed | Add later addendum/update. |
| D-9 | `docs/status/router-cpa-update-2026-12-27.md:12-14,81` | "in progress — not committed, not pushed"; re-review pending | `bbb1207f` landed; CPA 0006/0007 metadata landed (`plan:11-15`, `:541-545`; `848abaec`) | Update status header. |
| D-10 | `docs/status/omp-hashline-reuse-decision.md:86,195,465,474` | review/exact-SHA CI pending | PR 2.3 landed/pushed; PR 2.4/2.5 closed (`plan:373-394`, `:682-701`) | Check whether status is historical snapshot; annotate closure. |
| D-11 | `docs/status/cache-tokens-audit-2026-12-28.md:71-76` | D1 `cache 0` bug present | Fixed in code: `ChatTimelineComponents.kt:763,771` gate `> 0L` | Note D1 fixed; keep D2–D8. |
| D-12 | `docs/status/ui-scroll-cards-audit-2026-12-28.md:87-106` | pre-fix findings/ambiguities | UI batch `d0c57869..ccdd905d`; item 21 fixed (`RichContent.kt:403-418`); item 5 premise removed `cb6a57e0` | Treat as pre-fix; re-verify code. |
| D-13 | `docs/status/agent-registry.md:4-5` | duplicate frontmatter key `status:` appears twice | YAML frontmatter duplicate key (parser-dependent) | De-duplicate when editing. |
| D-14 | `docs/status/unified-continuation-plan.md:385` | `RevHashlineFixes` re-review pending | PR 2.3 landed/pushed; later PRs closed | Minor status drift. |
| D-15 | `docs/status/unified-continuation-plan.md:716-720` | Chat UI design-system PR in progress; blocks 1–4 + Rust dog (a)/(b) commits | Local main ahead 3 commits `601eac89` (Rust+docs+spec), `4e219c8f` (D), `478930f3` (S); Slice C in another worktree | Update plan current state after merge/push. |
| D-16 | `docs/decisions/architecture-decisions.md` / `omp-discussion` open questions | Open target questions are intentional (not stale); sections `:174-263` list open areas | `docs/README.md:10-18` distinguishes open/target vs fact | Do not treat open questions as bugs. |
| D-17 | `docs/status/implementation-plan.md` | historical R0–R16 plan | Frontmatter `historical`; README `:93`; canonical current is unified-continuation-plan | Intentional historical, no change needed. |
| D-18 | `docs/status/pr23-pre-merge-re-audit.md` | pre-merge snapshot; some findings marked OPEN | Frontmatter `historical`; banner `:11-19`; errata after implementation | Intentional historical; verify code if cited. |

### 8.6 Review registry status note

`docs/status/review-registry.md:12-15` explicitly says findings are open unless a later fix batch resolves them and "check code before acting"; verified-closed mapping lives at `:314-390` ("Verified-closed since Gate 0 (2026-12-26)"). Because the ledger spans legacy and pre-PR-2.x findings and is not auto-updated per commit, it is **not** a reliable live defect list; every candidate must be re-checked against current code (e.g., D1/D2 above show post-audit fixes). No attempt was made here to enumerate all historical ledger bullets (out of scope; huge/legacy-heavy). Key open/deferred themes are captured in §8.1–§8.4.

### 8.7 Explicitly checked and found NOT open (dedupe/supersede notes)

- `apply_patch {input}` vs `{patch}` naming (D6) — **resolved/landed** PR 2.3 (`plan:373-394`; `edit-modes-design.md:101-120`, `:428-445` says D6 resolved).
- `ast_edit` stop-on-stale (D7) — **resolved/landed** PR 2.4 (`plan:397-451`; `edit-modes-design.md:445` says D7 resolved).
- Eval shell magics D2 — **approved Option A final** 2026-12-26 (`docs/status/eval-magics-decision-brief.md:10-16,132-138`; README `:91`).
- `read.offset` D3 — **approved Option C final** 2026-12-26 (`docs/status/read-offset-decision-brief.md:10-16,145-150`; README `:92`).
- Unknown-field strictness D4 — **decided strict v1** (`docs/archive/consolidated-audit-and-research.md:23,293-325`); schemas closed for all 15 tools (`tools/mod.rs:243-265`).
- `N notes` in read header — removed per QA 2026-12-27 (`chat-containers-unification.md:313,348`; `deferred-implementation-plan.md:46-47,120-121`).
- Diff stripe colors — resolved (`diffAdded`/`diffRemoved` rails; `chat-containers-unification.md:348`, `:505-512`; deferred `:119-121`).
- hashline Option B — decided/landed (`plan:180-186`, `omp-hashline-reuse-decision.md`; stale pending lines only).
- Post-Wave-2 typed `ParsedArgs` — landed (`plan:533-539`; `ports.rs:1077-1230`), overlapping C1b-2c deferral (see #17).
- `git` 15th tool — landed PR 2.5 (`plan:468`; `tools/mod.rs:47-68,243-265`), supersedes 14-tool claims in older docs.

---

## 9. Pass-2 Verification Log & UNVERIFIED List

### 9.1 Pass-1/Pass-2 checks run (read-only except the single pack write)

| Check | Result | Evidence |
|---|---|---|
| HEAD SHA | Verified twice; matches `478930f342975ba4bbb60751aecd10ba4a68957b` | `git rev-parse HEAD` |
| `git log --oneline -60` count | 60 | `wc -l` = 60; full roster §5.4 |
| Docs file count vs find | `find docs -name '*.md'` = 39; `git ls-files` = 39 (before adding pack) | both commands Pass 2 |
| Frontmatter extraction all docs | 37 docs have frontmatter; 2 root untracked scout files have none; duplicate `status:` in agent-registry | script output §1.2 |
| 10 doc head spot-checks | README, unified plan, UI spec, chat-containers, edit-modes-design, deferred plan, consolidated archive, ui audit, cache audit, architecture-decisions — all `title/kind/status/date/updated/domain` confirmed | `head -12` |
| Branch list + merged/unmerged | 6 local branches; only `ImplRustAndroid` merged; 4 unmerged; `main` ahead 3 of origin | `git for-each-ref`, `git branch --merged/--no-merged` |
| Working tree | 3 modified + 2 untracked; diffstat 17+/68- across 3 files; root untracked sizes 11,676 + 10,855 | `git status --short`, `git diff --stat`, `wc -c`, `stat` |
| Tool registry count | 15 tools; `tools/mod.rs:243-265` test asserts 15 and lists names; `default_registry` lines `:47-68` | `grep/sed` read |
| Binder/limit constants | `bridge.rs:30,40,201`, `domain.rs:153,642`, `Tokens.kt:63,83`, `build.gradle.kts:17-18,23,39` | grep verified |
| Stale doc anchors re-read | `minimal-agent-router*` 14-tools lines; `improvement-roadmap:16`; `chat-containers:431,443,478,565`; `edit-modes:49-54,235,274,425-426`; `router-cpa-update:12-14`; `pr15-pr23:10`; `deferred:42-56` | grep/sed read |
| Audits vs current code | Cache D1 fixed (`ChatTimelineComponents.kt:763,771`); inline-code narrow spaces `RichContent.kt:~410-414`; `StreamingDock` grep empty; `reverseLayout=false` `AgentChatScreen.kt:878`; `FollowState` `ChatScrollPolicy.kt:18,38-47` | grep/sed read |
| Plan sections re-read | `unified-continuation-plan.md` lines 1-230 and 234-345, 345-724; `deferred-plan` 39-125, 626-640, 718-853, 905-943; `chat-containers` 287-360, 454-588; `edit-modes` 403-450; audit Device-pending/ambiguities | `read/sed` |
| No builds/tests/formatting | None run; only read-only git/grep/find/sed/head/wc/stat and single file write | task constraint |
| Pack size | 159,968 B ≈ 156.2 KiB at end of Pass 2; ~156.4 KiB after acceptance reconciliation note (target 120–160 KiB; hard cap 170 KiB) — §9.3 records the measurement | `wc -c docs/status/handoff-packs/pack-5-state.md` |

### 9.2 Explicitly UNVERIFIED / not checked (do not treat as facts)

- **Slice C contents / worktree** — not present in this repo; assignment states it is in flight in another agent's isolated worktree. Exact files it will change = inference from spec §6/§10 + assignment, not observed.
- **Device PSS measurement / CPA live smoke / device UI QA** — cannot be performed read-only from this host; only documented as pending in plan/audits.
- **Cache audit D2–D7 current-code status** — not re-checked beyond D1; treat as open/unverified.
- **UI audit A1–A8/B9–B21 and extra defects current-code status** — pre-fix snapshot; only items 5 and 21 were spot-verified as fixed/removed; others unverified.
- **chat-containers engine `ask.rs` residuals** — not read; partially possibly fixed by Post-Wave-2 ask hardening (`plan:533-539`, commit `33fd0e00` test aligns optionless-valid); verify before action.
- **deferred-plan C2/C3/C6 completion state** — archive claims DONE with commits `369de2b1`, `8fbea7c5`; deferred headings lack DONE markers; not verified against current code.
- **Hashline/SnapshotStore internals** — only plan-level caps and commit anchors cited; did not read all implementation files. `docs/status/omp-hashline-reuse-decision.md` body details not re-audited.
- **Full heading lists for giant docs** — `architecture-decisions.md` beyond `:365`, `minimal-agent-router-implementation.md` beyond first 60 headings/`:2431`, `review-registry.md` bullets were not enumerated line-by-line. Use `grep -n '^#'`/`^### D` on demand.
- **Frontmatter/full audit of `docs/Chat Containers Interactive Prototype.html`** — non-md, size 68,570 B only observed; not audited.
- **`agent-registry.md` / `review-registry.md` content correctness** — only headings/statuses spot-read; not reconciled entry-by-entry.
- **Uncommitted tree edits** — diff inspected only first 200 lines; no build/lint/test run; no secrets observed; exact line numbers in worktree drift vs HEAD anchors.
- **Root `scout-*.md`** — no HEAD/date frontmatter; date inferred from filesystem mtime (2026-12-28 09:56/09:58 +05:00), not from git (untracked).
- **Git author identity** — not checked (`git config user.*` not queried); plan mandates canonical author `SklUpp <243209465+SklUpp@users.noreply.github.com>` (`plan:75-77`).

### 9.3 Final pack size measurement

`wc -c docs/status/handoff-packs/pack-5-state.md` = **159,968 bytes** (156.2 KiB) measured at the end of Pass 2 before this reconciliation line; target 120–160 KiB, hard cap 170 KiB. Only file created/modified by this task; all other paths read-only. Status: complete pending main-agent review/integration.
