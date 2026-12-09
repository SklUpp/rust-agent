---
title: "Унифицированный аудит — Домен 5: Frontends (TUI, CLI, REPL, RPC, ACP), Hooks, Profiles, R9–R11 Ops (`ScoutUnifiedFrontendsOps`)"
kind: archive
status: historical
date: 2026-11-27
updated: 2026-11-27
domain: core
---

# Унифицированный аудит — Домен 5: Frontends (TUI, CLI, REPL, RPC, ACP), Hooks, Profiles, R9–R11 Ops (`ScoutUnifiedFrontendsOps`)

Дата: 2026-11-27  
Источник: сырой отчёт `ScoutUnifiedFrontendsOps` (только чтение документации и исходного кода).

---

# Domain 5 synthesis — docs vs live code (steps 1–2)

Docs read: `research-2026-11-06-frontends.md`, `research-2026-11-06-profiles-hooks.md`, `research-2026-11-27-01-omp-sync.md`, `…04-android-sdk-kernel.md`, `…07-multiplatform-fallback.md`, `agent-preliminary-implementation-plan.md` (R0–R12), `agent-architecture-decisions.md` (D02/D03/D15–D20/D25/D29/D37/D48/D51/D56/D57/D62/D63/D69/R10/R11), plus directly cited `…08-reviews-audit`, `…09-vfs-path-mirroring`, `…10-platform-hal`, `research-2026-11-06-packaging.md`, `agent-work-handoff.md`, `modular-reuse-blueprint.md`.

Live checked: `crates/aragent/src/{tui.rs,repl.rs,main.rs,args.rs,profile.rs,dirs.rs,config_cmd.rs,doctor.rs,agents.rs,trust.rs,durable_session.rs,config.rs,runtime.rs,approve.rs}`, `rpc/{mode,types,frame,host_uris,session}.rs`, `acp/{session,bridge}.rs`, `crates/pi-agent/src/hooks.rs`, `tools/{scheduler,read,mod}.rs`, `tools/ssh.rs`, `lsp/`, and relevant tests. No files modified; no cargo run.

## (A) Done / verified

**TUI** — custom ANSI renderer, no ratatui (`tui.rs:1-60`). Alt-screen on (`?1049h`), bracketed paste on (`?2004h`), raw termios saved/restored (`tui.rs:395,416`). Full paste state machine: `PasteStart/PasteEnd`, pasted bytes never trigger shortcuts/Ctrl actions (`:549-718,1698-1718`). SIGWINCH self-pipe with Android `__errno` / glibc `__errno_location` save/restore (`:206-263`); fallback 50 ms polling. Resize detection `viewport_changed`, full clear + redraw on width/height change, plus Ctrl-L (`:440-495`). Restore on normal exit, panic/signal; idempotent `Drop` (`:318,489-493`). Ask + approval channels present; cancellation maps to `Aborted` (`:132-153`). `--mode text|json|rpc`; ACP is separate `Command::Acp`. TUI only when TTY + bare launch; headless otherwise (`main.rs:1560-1640,1740-1760`). **Wave 1 reflow is implemented as clear+redraw; it is not inline-viewport scrollback retention** (see drift).

**REPL/headless** — `repl.rs` is a raw line loop, no editor/history. `OutputMode::{Text,Json,Rpc}` (`output.rs:15-23`); all three rendering paths exist; RPC owns writer. Exit constants `0/1/2` (`lib.rs:133-135`).

**RPC** — `ready` advertises v1, supported `[1,2]`, frame ceilings (`types.rs:13-15,585-591`); `negotiateProtocol` only accepts 2 (`mode.rs:976-983`); `rpc_chunk` decode/reassembly (`frame.rs`); single `Output` writer; host URI bridge mounts writable/immutable schemes and dispatches `host_uri_request/result` (`host_uris.rs:1-93`). `PI_SESSION_FILE`/`PI_ARTIFACTS_DIR` path exists in `rpc/host_uris`/environment bridge.

**ACP** — separate stdio server; reverse bridge capability-gated. `PathMap` read translation only, fail-closed outside root, symlink-escape checks, missing-leaf ancestor check (`state.rs:1366-1506`); bridge maps only `map_read_path` (`bridge.rs:72-102`). `terminal/create` delegated only for `LegacyOneShot`; persistent shell stays local (`tools/mod.rs:625-650`). Write reports remote error/cancel, falls back natively only on `Unsupported` (`mod.rs:2640-2685`).

**Hooks** — full R8 contract implemented: events `PreToolUse/PostToolUse/PermissionRequest/Stop/SessionStart`, argv or shell, JSON stdin, exit 0/2 semantics, fail-closed, timeout default 10 s, 1 MiB captures, process-group kill (`hooks.rs:30-60,584-760`). Scheduling: PreToolUse before approval, deny/rewrite/force-ask; forced ask fails closed if approver cannot honor it; PermissionRequest may allow a normal ask but never a policy/PreToolUse-forced prompt (`tools/scheduler.rs:150-215`; `approve.rs:470-535`). PostToolUse feedback/context; Stop guarded by `stop_hook_active` (`loop.rs:1967-1972`). Trusted-source discovery: home trusted; project only after persisted `TrustStore` grant + fingerprint match, symlink/project-escape rejected (`config.rs:1235-1280,1616-1655`). Trust fingerprints hooks/MCP/ssh/LSP surfaces, fail-closed on drift (`trust.rs:36-89`).

**Profiles** — markdown frontmatter parser with kebab→camel keys, required name/description, `yield` only for nonempty tool lists, `spawns` inference, model/output/thinking/blocking/readSummarize/prewalk/advisor/autoloadSkills (`agents.rs:158-230`). Precedence nearest project `.omp/agents` → user agent dir → extension roots → bundled; first name wins; lexicographic files (`agents.rs:71-140`). Profile env activation: `OMP_PROFILE` wins `PI_PROFILE`; sets `PI_CODING_AGENT_DIR` to `profiles/<name>/agent` (`profile.rs:19,274-374`; `dirs.rs:27-91`). No Claude marketplace discovery.

**R11 doctor — implemented, contrary to plan status** (`doctor.rs`, `args.rs:1483-1520`, `main.rs:787-832`). Nine sections: db, sessions, redaction, artifacts, config, locks, permissions, env, platform. Exit 0 clean /1 findings /2 usage-or-I/O. `--json`; `--fix` limited to WAL checkpoint, dead gc.lock/broker lease, chmod, probe reset; never relinks artifacts. `--prune-artifacts` requires `--yes` and rejects `--session-dir`; `--redact-legacy` requires `--backup`, plus `--yes` or TTY confirm; non-TTY without `--yes` fails closed; backup verified atomically under the same write transaction. DB checks include `integrity_check`, `foreign_key_check`, orphan tables. Platform probes fork-isolated, 2 s, `0/10/11/12/13`, cached and reset by doctor. No secrets/URLs/body content in findings.

## (B) Doc/code drift & partial gaps

1. **Doctor is done, docs say pending.** Plan R11/status text stale. Code has more nuance: 9 sections incl `platform`; artifacts are **never relinked** (docs proposed “rebuild links”); `--prune-artifacts` needs `--yes` and forbids subset `--session-dir`; redaction non-TTY without `--yes` exits 2.
2. **Doctor probes: 4 listed, not 5.** `PROBE_NAMES = pidfd_open, seccomp, landlock_create_ruleset, memfd_create` (`doctor.rs:58`); `unshare_user`, `seccomp_unotify`, `memfd_create_execveat` are accepted aliases in `run_internal_probe` (`:2450-2499`) but not in the default cache profile. Docs claimed five probes.
3. **Hooks are done, docs say “not implemented”.** Docs’ donor note (“no timeout”, JS-only) is obsolete for the Rust implementation; 10 s timeout + process-group kill exist.
4. **TUI scrollback mismatch.** Docs/Wave-1 require inline viewport retaining transcript rows in native scrollback; code uses alternate screen and **clears the whole viewport on resize** (`tui.rs:416,462-471`). A `tui.resizeScrollback` setting exists (settings-schema/config test) but has **no TUI reader** — inert. So reflow works visually, but terminal scrollback is lost on resize and on exit.
5. **M0 PathMap is not done.** No `PathSpace`/`RootMap`/`Resolved` authority model. Only read mapping. `write` sends `target.display()` unmapped (`tools/mod.rs:2649-2660`); `terminal/create` cwd unmapped (`bridge.rs:110-130`); LSP `LocationLink`/`WorkspaceEdit`/diagnostics/versions/server requests untouched. ACP read map is created only when `canonicalize(cwd) != cwd`; equal roots mean no map at all (`acp/session.rs:411-425`).
6. **R9 absent.** All paths remain `.omp`, `PI_CONFIG_DIR`, `PI_CODING_AGENT_DIR`, `OMP_PROFILE`; no `~/.aragent`, no copy-only migration, no dual-read. Lock roots remain `$HOME/.omp/run/session-writer` (`durable_session.rs:58-72`), not the documented `workspace-writer` and not renamed. `arag config init-xdg` only creates `$XDG_*/omp`.
7. **Android XDG split.** `dirs::xdg_agent_root` gates `linux|macos` only (`dirs.rs:145-148`), so Android never uses XDG; `config_cmd::init_xdg` explicitly includes Android and creates `$XDG_*/omp` (`config_cmd.rs:2223-2226`) — on Android it creates directories the resolver will ignore. Error text still says “Linux and macOS”.
8. **Project settings view vs runtime.** `config_cmd::project_layer` merges `.omp/settings.json`, `.omp/config.yml`, then `.claude`, `.gemini`, opencode, `.cursor`, strips approval keys, drops project `searxng` (`config_cmd.rs:514-580`). Runtime `Config::apply_project_layers` reads only `.omp/settings.json` + `.omp/config.yml` (`config.rs:1680-1720`). The effective view can report values the run path never applies. This is intentional per comments? No — the mismatch is real and documented as unresolved.
9. **Project agent discovery walks ancestors.** `nearest_project_agents_dir` walks up to root (`agents.rs:105-116`), while config project layers are strictly `<cwd>/.omp`. Docs also say config project layer is cwd-only; agent discovery contradicts that scope.
10. **Retry UI absent.** No `/retry`, no `Alt+R`, no `Key::Alt`/modifier handling, no retry command in `Command` enum; only model-request timeout retries (`model.requestTimeout.maxRetries`, default 2) and interrupted-fragment recovery warning. R10 is wholly unimplemented.
11. **`plan.defaultOnStartup` not modeled.** `PlanConfig` has only `enabled` (`config.rs:451-470`); no print-mode suppression of startup plan exists. Docs’ print-mode warning is not implemented.
12. **Exit-code contract partially verified.** Docs say 3 cost cap and 130/143/129 signals; constants expose 0/1/2 only. Signal mapping not verified in this sweep.
13. **TUI terminal assumptions.** Code uses `STDIN_FILENO`/`STDOUT_FILENO` directly, no `/dev/tty` fallback, no `TIOCSWINSZ` setter for child PTYs, no desktop-keyboard probe. `use-dev-tty` feature is not used.
14. **Hooks payload confidentiality.** Hooks receive tool input/result JSON and can be `Shell` scripts; no secret masking before subprocess stdin. Docs list hooks as trusted operator surface, but this is a residual risk, not a code bug.
15. **Test coverage gaps.** No ACP PathMap integration test under `crates/aragent/tests` for write/terminal/LSP; reflow/scrollback only exercised indirectly; doctor tests cover symlink artifact no-prune, not full platform matrix.

## (C) Pending / deferred with exact conditions

- **R9 migration:** must copy `~/.omp` → `~/.aragent` without modifying/deleting source; dual-read only (no dual-write); writes only to new root; run on byte copy of real `~/.omp` as acceptance. Must cover agent dir, profiles, config overlays, sessions/blobs/cache/state, lock roots (`session-writer` and workspace writer), `PI_*`/`OMP_*` env compatibility. Do not auto-delete or move legacy. Order after live R1–R8 proof. Android XDG gate must be decided before renaming XDG app roots.
- **R10:** `/retry` and `Alt+R` UI triggers; manual-only, no auto-retry; warn on interrupted turn and unknown tool outcome; confirmation (not single keypress) for unknown outcome; warning persists into next-turn context; must work TUI, headless text/JSON, RPC, ACP. Existing durable `UnknownOutcome` messages are tool-result errors, not the user-facing retry gate.
- **M0 PathMap:** map write and `terminal/create` cwd; LSP positions/edits/diagnostics/versions/server-request URIs; nonexistent paths; symlink TOCTOU; case-insensitive FS; non-UTF-8; `%` escaping; bash boundary physical paths; acceptance tests listed in `…09-vfs`.
- **TUI scrollback/reflow:** decide inline viewport vs alt-screen. If inline: port codex-tui viewport logic, retain transcript rows in native scrollback, resize redraw without duplicating/mangling rows, bracketed paste + wide chars + 40/80/120 cols. If alt-screen: remove/implement `tui.resizeScrollback` rather than leaving inert schema. Add `/dev/tty` fallback and optional `TIOCSWINSZ` PTY setup.
- **Converge config view/runtime:** either runtime consumes foreign project providers or `config list/get` stops reporting them; add explicit tests for approval-key stripping and `searxng` exclusion.
- **Doctor:** align probe list/cache with docs or update docs; confirm JSON contract stability; keep no-relink policy unless a safe identity check exists; ensure `--fix` never deletes advisory lock files (current gc lock guard behavior is correct).
- **Profiles:** no Claude marketplace, no project-profile trust gate beyond path scope; per-spawn model overrides only — tool/systemPrompt overrides remain unsupported. Reload only at spawn, not live; current catalog is rebuilt per root turn (`runtime.rs:2171`).

## (D) Open decisions & risks

1. **TUI model:** alt-screen loses native scrollback; inline viewport is required for Termux UX. Choosing alt-screen makes `tui.resizeScrollback` dead config. This is the biggest product-visible drift.
2. **R9 root naming:** `~/.aragent` vs XDG `aragent`; dual-read plus old lock-root compatibility. If lock roots move while old sessions are open, must avoid two writers. Copy-only means disk duplication and confusing stale `~/.omp`; doctor needs a migration report, not silent copy.
3. **Android XDG:** current `init-xdg` creates unused directories on Android; resolver excludes Android. Fix gate or document Android as unsupported. Termux `$HOME`/`$PREFIX` symlinks complicate canonical roots.
4. **R10 semantics:** unknown outcome must survive process restart and be visible in next session; confirmation must be shared across TUI/headless/RPC/ACP and must never be satisfiable by `yolo` or a hook. No auto-retry invariant is stronger than UI convenience.
5. **PathMap authority:** physical path must remain authority; reverse ACP client may see a different root. Unmapped write/terminal paths leak host paths and can write to the wrong client workspace. Symlink swap between resolve and open is a TOCTOU risk.
6. **Doctor destructive actions:** `--redact-legacy` rewrites history; backup is atomic but user must supply a safe path; multiple DBs require a backup directory. `--prune-artifacts` can delete blobs shared across session DBs, hence `--session-dir` is rejected. Never add auto-fix for these.
7. **Hooks trust:** project hooks are gated by `trust.json` fingerprint, but hooks are not sandboxed and receive full tool payloads; a trusted hook can exfiltrate secrets. Keep fail-closed and consider stdin redaction/allowlist before exposing to less-trusted projects.
8. **Docs/status drift:** R11 and hooks are implemented but marked pending; doctor probe list differs; `plan.defaultOnStartup` and exit codes are documented beyond code. Update plan/decisions before using them as acceptance truth.

No further tool calls made; no code changed.
