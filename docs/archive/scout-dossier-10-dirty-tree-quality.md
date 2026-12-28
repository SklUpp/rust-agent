---
title: "Scout-10 dossier: dirty tree + quality anchors (snapshot c12685db)"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "снапшот дерева на c12685db; неактуален"
domain: core
---

# Scout-10: dirty tree + quality anchors (rust-agent @ c12685db)
> Imported 2026-12-27 from `~/tmp/scout-dossiers/scout-10-dirty-tree-and-quality.md` (read-only scout dossier). Snapshot at `c12685db`: the "clean tree" (§1) and the stale-doc-status flag (§1, `omp-hashline-reuse-decision.md` §6) describe that moment; §2–§3 anchors remain the quality references.


Scope: read-only verification in `/data/data/com.termux/files/home/rust-agent`.
No builds/tests run. Anchors are `path:line` in that repo unless noted.

## 1. Working tree: CLEAN (zero changed/untracked)

Evidence (this pass):

- `git rev-parse HEAD` = `c12685db974bfdd4a6f0c6c5065966e57c03eab2`
  (`docs: sync 2026-12-27 decisions, audits and continuation plans`).
- `git status --short` printed nothing; exit 0.
- `git status --porcelain=v1 -uall | wc -l` = `0`.

Therefore groups (a) PR 2.3 hashline, (b) chat UI polish, (c) docs/notices,
(d) junk/temp are all **empty at audit time** — nothing to group. (Recent
landed commits for context: `2229019d feat(android): chat UI polish…`,
`bbb1207f feat(router): CLIProxyAPI v8.1.38…` — already committed, not dirty.)

### `docs/status/omp-hashline-reuse-decision.md` — tracked, not untracked

- `git ls-files` lists it; last touching commit `c12685db` (HEAD).
- **omp-edit vs port decision: Option B (port) chosen; Option A
  (depend on/vendor `omp-edit` crate) rejected.**
  - §3 `docs/status/omp-hashline-reuse-decision.md:328-339`: "Option B
    chosen (confirmed and extended 2026-12-27)"; A "saves only ~1–2k LOC"
    but costs ~55 tree-sitter grammars + `ast-grep-core`, sync→async
    `FileSource` bridge, `EditWriter→VirtualWorkspace` bridge, APK weight.
  - `:40-41` + `:211-212`: "`omp-edit` crate dependency remains
    **rejected**"; `:242-251` prices A at ~1–1.5k LOC adapter + seam rewrites.
  - Donor authority `:25-38`, `:355-371`: fresh OMP TypeScript
    `@oh-my-pi/hashline` **18.1.5** (`~/tmp/omp-ts-hashline-18.1.5/package/src`)
    + tests `~/omp-work/packages/hashline/test/` `:375-381`;
    `~/tmp/omp2-blyzer` (`c2ebfb06`) cross-check only; in-tree
    `crates/pi-agent` hashline secondary/frozen (never edited, never a dep).
  - **Full port, not partial** `:42-51`, `:341-351`: payload BOM strip,
    single-pass body-row `stripHashlinePrefixes`, shallow/lenient parser,
    40-line/512-column seen-line guard, block ops, recovery remap,
    clipboard (named registers persist/session), stale-tag diagnostics,
    upstream vectors; v1 `PUT >0` **removed** (`PUT <1` head) `:48-49`,
    `:316-321`; `edit_variants` divergences closed `:322-324`.
  - Approved exception `:52-57`, `:205-230`: add in-repo `pi-ast`
    (`default-features=false, features=["core-grammars"]`, 12 langs) to
    `aragent-engine`; `block.rs` uses real `pi_ast::block::block_range_at`
    (no stub). This does not reopen Option A.
  - Seen-line wiring deferred to PR 2.5 `:58-60`, `:404-409`:
    `enforce_seen_lines=true` fails closed until snapshot store lands.
  - Not ported `:421-422`: streaming preview, notebook, `sloppy`, suffix recovery.
- **Status-text discrepancy (flag):** doc §6 `:426-437` and `:78-90` say
  implementation is "in progress, review pending — not landed" / "being
  implemented in the working tree", yet the tree is clean and the port is
  tracked (12 files under `edit_core/hashline/`, landed in
  `b2937a95 feat(edit): port OMP hashline and upstream edit variant parity`).
  Doc status paragraph appears stale vs HEAD.
- OMP source discrepancy (per assignment brief, corroborated by doc
  `:30-36`): `~/tmp/omp-ts-19.8.14` `FETCH_HEAD=3766207235…` is **not**
  official v19.8.14 tag `b5d5c0788df0edc83b960a1765eae2158de9b53e`
  (70 commits behind; `packages/hashline` removed there).
  `~/tmp/omp-ts-upstream` main `a5437f9f…`, hashline byte-identical to
  19.8.14 (`:62-76`).

## 2. `args: Value` re-parsing: validate discards, execute re-extracts

All 14 requested files exist under `crates/aragent-engine/src/tools/`
(none missing/renamed): `read write edit apply_patch ast_edit bash grep
glob ast_grep ask eval web_search think todo` (+ `mod.rs`).

### Seam (typed `ValidatedCall` carries raw `Value`, not parsed args)

- Trait `crates/aragent-engine/src/ports.rs:1062`:
  `fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()>;`
  `:1063-1068`:
  `fn execute<'a>(&'a self, ctx: &'a ToolContext<'a>, args: Value) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>>;`
- `ValidatedCall` struct `ports.rs:1085` (`tool, name, arguments: Value,
  limits, concurrency`); `new` `:1094`; `arguments()` `:1106`;
  `execute()` `:1120-1124` → `self.tool.execute(ctx, self.arguments.clone())`.
- Sole constructor path `crates/aragent-engine/src/tools/mod.rs:81-93`
  `prepare_call(...) -> Result<ValidatedCall>`: object-shape check,
  registry lookup, `tool.validate(arguments, limits.max_text_bytes)?`,
  then `ValidatedCall::new(tool, arguments.clone(), limits)` — **the
  validated result is dropped; only raw `Value` is retained.**
- No production `serde_json::from_value` in these tools (grep: only
  `ask.rs:368,374` in tests). Every tool re-extracts fields from `Value`
  in `execute` via `crates/aragent-engine/src/args.rs` helpers
  (`required_*`/`optional_*`/`ensure_only_keys`) or shared `parse_*` fns.
  A typed `ValidatedCall` would move each "execute reparse" line below
  into `validate` (returning the parsed struct instead of `()`).

### Per-tool validate → execute reparse anchors

| Tool | validate (discards) | execute reparse of `args: Value` |
|---|---|---|
| read | `read.rs:361-362` `let _ = parse_read_request(args)?;` (`parse_read_request` def `:218`) | `read.rs:375` `parse_read_request(&args)?` |
| write | `write.rs:47-50` `required_nonempty_str/required_str` | `write.rs:77-78` same helpers on `&args` |
| edit | `edit.rs:168-169` `let _ = parse_form(args, max)?;` (def `:33`) | `edit.rs:182` `parse_form(&args, ctx.limits.max_text_bytes)?` |
| apply_patch | `apply_patch.rs:106-111` `resolve_patch_input` + `parse_patch` | `:124` `resolve_patch_input(&args)` + `:128` `parse_patch(&patch)` |
| ast_edit | `ast_edit.rs:94-114` (`op` branch `:102-110`, else `parse_ast_edit_ops/paths` `:113-114`; defs `:429`,`:460`) | `:131` depth-0 `op` check, `:138-144` `op`/`reason`, `:154-155` `parse_ast_edit_ops/paths(&args)` |
| bash | `bash.rs:64-68` (`required_nonempty_str`, `optional_usize`, `optional_str`) | `:86` command, `:93` `ensure_bash_pty_async_supported(&args)`, `:94` cwd, `:100` timeout |
| grep | `grep.rs:164-176` (8 `let _ =` helpers) | `:190-200` pattern/case/multiline/gitignore/context/limit/skip, `:213` path |
| glob | `glob.rs:55-61` | `:75-78` pattern/hidden/gitignore/limit, `:82` path |
| ast_grep | `ast_grep.rs:96-100` | `:114-115` pat/skip, `:125` path |
| ask | `ask.rs:88-93` `let _ = parse_ask_questions(args)?;` (def `:167`; comment `:91` admits shared parse) | `:107` `parse_ask_questions(&args)?` |
| eval | `eval.rs:54-68` language/code/title/timeout/reset | `:82` code, `:85` `eval_timeout_duration(&args)`, `:88` reset — **language/title NOT re-read in execute** |
| web_search | `web_search.rs:54-71` query/recency/limit/max_tokens/num_search_results/temperature | `:85-93` query/recency/max_tokens/temperature/limit-or-num_search_results |
| think | `think.rs:42-44` `required_str(args,"thoughts")` | `:57` same, result discarded (`let _ =`) |
| todo | `todo.rs:76-78` → `validate_todo_args` def `:97` | `:89` `execute_todo_with_state(&ctx.todo_state,&args)` def `:165`, which re-parses via `resolve_todo_params(args,…)` call `:171` (def `crates/aragent-engine/src/todo.rs:593`) |

All line anchors in §2–§3 independently re-verified by `grep -n` in pass 2
(2026-12-27); corrections applied: `mod.rs:81-93`, `apply_patch.rs:124`,
`todo.rs:89/171`, `process_contracts.rs:375/468`.

## 3. Flaky / unstable test anchors

### `crates/aragent/tests/task_process_kill.rs:337-338`

- `#[test] fn sigkill_after_admission_abandons_once_and_does_not_reexecute()`
  at `:337-338`. No `#[ignore]`.
- Mechanism: spawns real `arag` (`spawn_arag` def `:189`), polls SQLite
  admission state every 20 ms against a 60 s deadline (`:381`), then
  `child.kill()` (SIGKILL) at `:404` + `child.wait()`; second run must stay
  `abandoned` and not re-execute. Timing-sensitive by construction
  (child start + poll loop + kill), relies on external process/binary.

### `crates/pi-agent/tests/process_contracts.rs` (`broker_owned_*`)

- `broker_owned_stop_reaps_pty_child` `:434` and
  `broker_owned_shutdown_reaps_pty_child_and_keeps_logs` `:449`; both
  `#[tokio::test(flavor="multi_thread", worker_threads=2)]`, no `#[ignore]`.
- Shared helper `assert_reaped(pid)` (def `:375`; `alive()` def `:42`):
  polls `alive(pid)` 60×50 ms (3 s) before panicking "still exists after
  cleanup (orphan or zombie)".
- Sibling at `:468` `cancelled_broker_pty_launch_reaps_os_child`
  (30 s readiness timeout, never-matching log pattern) — same PTY/reap
  family. PTY children use `exec sleep 30` via `pty_launch` helper (`:385`).

### Documented past flake (mitigated, not currently ignored)

- `crates/aragent/tests/rpc_protocol.rs:371` comment on `wait_aborted`
  (def `:373`): "Releasing a paused model script before it is a race the
  fixture — not the mode — decides, which is exactly what made the
  replacement test flaky." Fix pattern: wait for journaled `aborted`
  frame instead of releasing the script. Only explicit "flaky" hit in
  workspace grep (excluding vendor); no other `flaky|unstable` markers
  (`unstable` hits are `sort_unstable` only).

### All `#[ignore]` in workspace (non-vendor: 5)

| Anchor | Test | Reason |
|---|---|---|
| `crates/aragent-jni/tests/e2e_agent.rs:471` | `live_9router_e2e_smoke` `:472` | live 9Router smoke; needs `NINEROUTER_URL` |
| `crates/pi-ast/src/block.rs:1065` | `pruned_walk_matches_unpruned_on_full_repo_corpus` `:1067` | full-repo sweep; `cargo nextest run --release -p pi-ast --run-ignored ignored-only` |
| `crates/pi-walker/tests/perf.rs:27` | `perf_walk_candidates_unordered_gitignore` `:29` | perf; nextest `--run-ignored ignored-only --test-threads=1` |
| `crates/pi-walker/tests/perf.rs:47` | `perf_walk_candidates_path_order_no_gitignore` `:49` | same |
| `crates/pi-walker/tests/perf.rs:67` | `perf_walk_collect_full_detail` `:69` | same |

Vendored (not workspace-authored): `crates/vendor/rmcp/tests/test_live_oauth_refresh.rs`
`:111,143,176,205` (4× "requires a live Keycloak…"). No `#[ignore]` on
either flaky anchor in §3 above — they run in the normal suite.

## Gaps / not verified

- No test execution (Termux policy + read-only brief): flakiness is
  inferred from mechanism/comments, not observed failures.
- (Pass 2 resolved all `*`-marked provisional lines; none remain.)
