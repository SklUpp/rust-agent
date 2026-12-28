---
title: "Handoff Pack 2 — Android L3 adapters, L4 JNI, store, eval kernel, router"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "handoff-снапшот 2026-12-28; живое состояние — код и unified-план"
domain: runtime
---

# Handoff Pack 2 — Android L3 Adapters, L4 JNI, Store, Eval Kernel, Router, Donors

**Repo:** `~/rust-agent` (`/data/data/com.termux/files/home/rust-agent`)
**Scope:** `crates/aragent-android` (all source files under `src/`), plus donor-crate public API used by it and `crates/aragent-engine` port definitions only where needed to describe an adapter. Excluded from deep-dive per frozen zones: `android/feature/*`, `android/app`, `:core:data`, `:core:native`, and `crates/pi-agent` (read-only donor).
**Main-tree snapshot:** `main` at `478930f3 refactor(chat): replace reversed feed with explicit auto-follow state`.
Working tree has unrelated UI-slice edits (Kotlin `AgentChatScreen.kt`, `strings.xml` ru/en) and untracked `scout-design-surface.md`, `scout-logging.md`; none are adapter files.
**UI slice status (context only):** design-system PR slices S (scroll) + D (sheets/composer) merged; slice C (cards/presentation) is in flight in another agent's isolated worktree. Every statement in this pack describes the **main tree as-is**. Slice C is expected to change UI/presentation/Kotlin and possibly snapshot-facing presentation fields; treat any `SessionSnapshot`/event presentation shape as merge-sensitive if slice C touches `crates/aragent-engine/src/domain.rs` or Android event consumers. Backend adapter files under `crates/aragent-android/src/` are not part of S/D and have no local modifications in this tree.
**Verification method:** Pass 1 read/grep; Pass 2 re-read ranges and re-grepped every cited anchor/constant/count. No builds, tests, or formatter runs were performed (per assignment). Claims are from source text only; runtime behavior is untested here.
**Convention:** every claim carries `path:line` or `path:start-end` relative to repo root. "No X" statements are backed by the Pass-2 grep listed in §15.

---

## 0. Quick file map (`crates/aragent-android/src`)

| File | Lines | Role | Section |
|---|---:|---|---|
| `lib.rs` | 34 | Crate root; module list; shared `io_error` | §13 |
| `bridge.rs` | 873 | `Bridge` host boundary, event queue/drain, RAM profile, `parcel_cost` | §10/§9 |
| `workspace_manager.rs` | 560 | `WorkspaceResolver` allowlist + LRU cache | §1 |
| `workspace.rs` | 1814 | `AppPrivateWorkspace` (`Workspace` impl), atomic writes, ranged/whole reads | §3 |
| `paths.rs` | 922 | `ContainedRoot`, `AbsPath`, `Missing`, `ContainError`, guest mount | §2 |
| `atomic_write.rs` | 389 | Shared sync atomic write primitive + cancel gate | §3 |
| `file_search.rs` | 1658 | `WalkerFileSearch` over pi-walker/regex/pi-ast | §4 |
| `shell.rs` | 950 | `PiShellAdapter` over `pi_shell::Shell` + python resolution | §5 |
| `git.rs` | 443 | `AndroidGitPort` over `pi-vcs` | §11 |
| `jni.rs` | 200 | JNI exports (`Java_dev_aragent_agent_AgentNative_*`) | §13 |
| `log.rs` | 62 | `log_error` / `sanitize_log_message` | §13 |
| `policy.rs` | 1579 | `BashAwarePolicy` (`Policy` impl) — outside assigned deep-dive | quick only |
| `approval.rs` | 482 | `PendingGate<T>`, `ApprovalQueue` | §9 |
| `ask.rs` | 309 | `AskQueue` over `PendingGate<AskOutcome>` | §9 |
| `router.rs` | 2610 | `RouterModelGateway` (`ModelGateway` impl) | §7 |
| `router/tls.rs` | 91 | rustls+ring+webpki-roots client builders | §7 |
| `router/sse.rs` | 1572 | SSE chunks/types + submodule tests | §7 |
| `router/sse/framing.rs` | ~1200 | SSE/JSON framing state machine | §7 |
| `router/sse/accumulator.rs` | ~740 | `StreamAccumulator` | §7 |
| `router/sse/usage.rs` | ~330 | `parse_usage` normalization | §7 |
| `web_search.rs` | 928 | `GatewayWebSearch` gateway + DuckDuckGo fallback | §8 |
| `store.rs` | 2088 | `JsonlSessionStore` (`SessionLog` impl) | §10 |
| `store/journal.rs` | 1210 | Journal writer/parser/truncate guard | §10 |
| `store/meta.rs` | 454 | `SessionMeta` sidecar + list heal | §10 |
| `store/blob.rs` | 507 | CAS `BlobStore` | §10 |
| `eval_kernel/mod.rs` | 22 | eval kernel module tree | §6 |
| `eval_kernel/kernel.rs` | 1338 | NDJSON kernel subprocess | §6 |
| `eval_kernel/port.rs` | 797 | `AndroidEvalKernel` (`EvalKernelPort`) | §6 |
| `eval_kernel/session.rs` | 363 | `SessionRegistry` retained kernels | §6 |
| `eval_kernel/types.rs` | 144 | kernel wire types | §6 |
| `eval_kernel/languages.rs` | 140 | Python-only assets/staging/argv | §6 |
| `eval_kernel/env.rs` | 216 | secret-filtered kernel env | §6 |
| `eval_kernel/output.rs` | 264 | MIME render + HTML fallback | §6 |
| `eval_kernel/util.rs` | 85 | base64/token wrappers | §6 |
| `eval_kernel/runners/runner.py` | 750 | pure-Python NDJSON runner | §6 |
| `eval_kernel/runners/prelude_core.py` | 274 | live core prelude helpers | §6 |
| `eval_kernel/runners/test_transform_cell.py` | 60 | magic-removal contract test | §6 |

`crates/aragent-android/Cargo.toml` (exact dependency lines):
- `aragent-engine` path dep `:20`; `pi-shell` `default-features = false, features = ["android-shell", "minimizer"]` `:21`; `pi-vcs` `:22`; `pi-walker` `:23`; `pi-ast` `default-features = false, features = ["android-grammars"]` `:28`; `reqwest` `:30`; `rustls` `:31`; `sha2 = "0.10.9"` `:37`; `webpki-roots` `:38`; `jni` target-Android `:41`; `httpdate` `:18`.
- Crate `lib` is `crate-type = ["cdylib", "rlib"]` and `lib.rs:1-5` turns test-only `unwrap`/`expect` clippy allows on.

Module tree in `lib.rs:7-25`:
`approval`, `ask`, `atomic_write` (pub(crate)), `bridge`, `eval_kernel`, `file_search`, `git` (pub(crate)), `log` (pub(crate)), `paths`, `policy`, `router`, `shell`, `store`, `web_search`, `workspace`, `workspace_manager`; `mod jni` gated `#[cfg(target_os = "android")] :24-25`; `pub use bridge::Bridge :27`; `io_error` maps `io::Error` → `ApiError::internal("io error: {error}")` `:32-34`.

---

## 1. `workspace_manager.rs` — `WorkspaceManager` (`WorkspaceResolver`)

### 1.1 Module contract (as built)
`workspace_manager.rs:1-18`: strict allowlist of roots registered at construction; request validation is lexical (empty/NUL/relative) before any FS touch except create-only `""`/`"default"` alias; candidate canonicalized and exact-matched against allowlist; rejected path never mkdir'd. Cache bounded by host-profile workspace cap with LRU eviction; most recently resolved workspace is active and pinned (single active session); evicted bundles' eval kernels disposed after dropping cache lock.

### 1.2 Constants and helpers
| Item | Value | Anchor |
|---|---|---|
| `SHELL_TIMEOUT_MS` | `300_000` (ms; legacy bridge default) | `workspace_manager.rs:37` |
| `unsupported_workspace()` | `ApiError::invalid_request("unsupported workspace")` | `workspace_manager.rs:39-41` |
| `clone_bundle` | clones all `Arc` ports and `eval_kernel` | `workspace_manager.rs:43-52` |
| `canonical_registered_root` | lexical reject (empty/NUL/relative) → `create_dir_all` → `ContainedRoot::new` canonical root | `workspace_manager.rs:83-93` |
| `CacheEntry` | `{ bundle: WorkspaceBundle }` | `workspace_manager.rs:95-97` |
| `CacheState` | `{ entries: Vec<CacheEntry>, active: Option<String> }`, LRU first → MRU last | `workspace_manager.rs:100-105` |

### 1.3 `WorkspaceManager` structure
```rust
// workspace_manager.rs:112-121
pub struct WorkspaceManager {
    roots:                 Vec<PathBuf>,
    user_context_dir:      Option<PathBuf>,
    max_output_bytes:      usize,
    max_cached_workspaces: usize,
    cache:                 Mutex<CacheState>,
}
```
**There is no `MAX_CACHED_WORKSPACES` constant in `workspace_manager.rs`** (verified grep; only `max_cached_workspaces` field/params). The effective cap comes from `bridge.rs` via `HostRamProfile`:
- `LOW_RAM_MAX_CACHED_WORKSPACES = 2` at `bridge.rs:682`, selected for `LOW` at `:699`.
- `HIGH_RAM_MAX_CACHED_WORKSPACES = 4` at `bridge.rs:683`, selected for `HIGH` at `:695`.
- Threshold `HIGH_RAM_THRESHOLD_MB = 8 * 1024` at `bridge.rs:680`; `from_total_mem_mb` at `:702-708` (>= 8 GiB high, else low including 0).
- Manager receives `profile.max_cached_workspaces` in `Bridge::new` at `bridge.rs:747-752`.

### 1.4 Constructors and methods
```rust
pub fn new(initial_root: PathBuf, user_context_dir: Option<PathBuf>,
           max_output_bytes: usize, max_cached_workspaces: usize) -> Result<Self> // :124-136
pub fn with_roots(roots: Vec<PathBuf>, user_context_dir: Option<PathBuf>,
                  max_output_bytes: usize, max_cached_workspaces: usize) -> Result<Self> // :138-160
pub fn initial_bundle(&self) -> Result<WorkspaceBundle> // :169-177
fn root_for(&self, requested: &str) -> Result<PathBuf> // :184-201
fn bundle_for_root(&self, root: &Path) -> Result<(WorkspaceBundle, Vec<WorkspaceBundle>)> // :208-254
async fn dispose_kernels(kernels: Vec<Arc<dyn aragent_engine::EvalKernelPort>>) // :258-262
fn cached_kernels(&self) -> Vec<Arc<dyn aragent_engine::EvalKernelPort>> // :264-269
```
- `with_roots`: rejects empty root list with `unsupported_workspace()` (`:143-145`); canonicalizes each via `canonical_registered_root`, dedupes preserving order (`:147-155`).
- `initial_bundle`: first registered root → `bundle_for_root` (no eviction possible when empty cache; comment `:163-168`).
- `root_for`: `""` or `"default"` → `roots.first()` (`:185-190`); otherwise reject NUL or non-absolute (`:192-194`); `fs::canonicalize` (`:196`) and exact `roots.contains` (`:197-199`); all failures map to `unsupported_workspace`.
- `bundle_for_root`:
  - Under lock, lookup by `e.bundle.workspace_id == root.to_string_lossy()` (`:210-223`); hit moves entry to MRU, sets `cache.active = Some(root_id)`, returns cloned bundle, no evictions.
  - Miss: `build_bundle(root, user_context_dir, max_output_bytes)` **outside** lock (`:224`).
  - Re-lock and re-check race (`:226-235`): if winner inserted same id, returns winner's bundle and returns the newly built bundle in `evicted` so caller disposes it.
  - Insert cloned entry (`:236-239`); `while entries.len() > max_cached_workspaces` evict first entry whose id != active (`:243-253`; breaks if no non-active entry — so a cap of 0 would not evict active).
- `dispose_kernels`: calls `kernel.dispose_all().await` for each, caller must not hold cache lock (`:257-262`).
- `cached_kernels`: clones all `eval_kernel` Arcs from cached entries (`:264-269`).

### 1.5 `WorkspaceResolver` impl (`workspace_manager.rs:275-310`)
- `resolve(requested)`: `root_for(requested)` → `bundle_for_root` → collect evicted kernels → `dispose_kernels` → return bundle (`:276-285`). This is the `session.create` path (default/empty aliases).
- `dispose_session(session_id)`: snapshots all cached kernels and calls `dispose_session(session_id).await` on each (`:287-295`; comment notes only owning workspace retains it, others no-op).
- `dispose_all()`: under lock sets `active = None` and `std::mem::take(entries)`; disposes kernels outside lock (`:297-308`).
- Engine trait contract for create/open split is `aragent-engine/src/ports.rs:1635-1655` (`resolve` create alias; default `resolve_open` rejects legacy literal `"default"` and delegates to `resolve`; `dispose_session`/`dispose_all` default no-op).

### 1.6 Bundle contents (`build_bundle`, `workspace_manager.rs:58-76`)
Built in this order:
1. `AppPrivateWorkspace::with_user_context_dir(root.to_path_buf(), user_context_dir)` → `Arc<dyn Workspace>` (`:61-63`); creates root + `.aragent-tmp`.
2. `workspace_id` = `workspace.root()` string lossy else `root` string lossy (`:64-67`).
3. `PiShellAdapter::new(root.to_path_buf(), SHELL_TIMEOUT_MS /*300_000*/, max_output_bytes)` → `Arc<dyn Shell>` (`:68-69`).
4. `WalkerFileSearch::new(root.to_path_buf())` → `Arc<dyn FileSearch>` (`:70`).
5. `eval_kernel: Some(Arc::new(AndroidEvalKernel::new(crate::shell::resolve_bundled_python3(), root.to_path_buf())))` (`:71-73`). Interpreter resolved once at bundle build from host env; `None` → `ErrorCode::NotFound` on first eval (see §6).
6. `AndroidGitPort::new(root.to_path_buf())` → `Arc<dyn GitPort>` (`:74`).
7. `WorkspaceBundle { workspace_id, workspace, shell, file_search, eval_kernel, git }` (`:75`). Engine struct: `ports.rs:1617-1624`.

### 1.7 Wiring into `Bridge` and session switching
`bridge.rs:741-756`: `WorkspaceManager::new(PathBuf::from(&workspace_dir), user_context_dir, config.max_output_bytes, profile.max_cached_workspaces)` is seeded with only canonical initial workspace (JNI argument), and its `initial_bundle()` supplies fallback ports to `AppHost::new_with_extra` (`:753-756`, host creation `:771-783`).
`bridge.rs:784-785`: `host.set_git(Some(initial.git.clone())); host.set_workspace_resolver(Some(manager));`
Engine side: `WorkspaceResolver` resolves a full `WorkspaceBundle` per `session.create`/`session.open`, so a workspace switch swaps workspace/shell/file_search/eval_kernel/git together (engine doc `ports.rs` around `WorkspaceBundle`; `resolve_open` at `ports.rs:1635-1655`).
JNI init signature passes only `sessions_dir, workspace_dir, router_url, api_key, total_mem_mb` (`jni.rs:105-113`, `bridge.rs:721-727`).

### 1.8 Guest mount wiring status
`ContainedRoot` supports an optional guest mount (§2). In production paths, every adapter constructs `ContainedRoot::new` (guest_mount `None`): `workspace.rs:64`, `shell.rs:57`, `file_search.rs:111`, `paths.rs:111`. `with_guest_mount` appears **only** in `paths.rs` tests (`:378, :784, :856, :877, :912`; validation tests `:755-780`). `AppPrivateWorkspace::guest_mount()` simply forwards `contained.guest_mount()` (`workspace.rs:529-531`) and therefore returns `None` in current wiring. `WorkspaceManager`, `Bridge`, JNI, and `WorkspaceBundle` expose no guest-mount parameter (grep in §15). **Status: API exists and is tested in `paths.rs`; guest_mount is NOT wired from the host/bridge; production value is `None`.**

### 1.9 Eval Python resolution (`crate::shell::resolve_bundled_python3`)
Used by `build_bundle` at `workspace_manager.rs:72`. Implementation `shell.rs:186-191` delegates to `resolve_bundled_python3_from` (`shell.rs:145-164`):
1. Read `PYTHONHOME` from **host process env** (`:188`); if set and non-empty, try `$PYTHONHOME/bin/python3` then `$PYTHONHOME/../bin/python3`, requiring `is_executable_file` (`:149-155`; `is_executable_file` at `:109-125` checks regular file + unix `mode & 0o111 != 0`).
2. Else iterate `std::env::split_paths(PATH)` filtered to **absolute** dirs only (`python_search_dirs` `:131-135`) and check `<dir>/libaragent_py.so` executable (`:156-162`); return it as the interpreter path.
3. Else `None` (eval port later returns `ErrorCode::NotFound`).
Separate `resolve_python3` (`shell.rs:166-198`) for the shell adapter: `$PYTHONHOME/bin/python3` then first `<abs-dir-on-host-PATH>/python3`; no `libaragent_py.so` fallback. Both read env at call time.
Doc comments note the host app sets `PYTHONHOME`/PATH via `Os.setenv` and `PiShellAdapter` forwards `PYTHONHOME`/`PYTHONPATH`/`LD_LIBRARY_PATH` into the shell session (`shell.rs:68-74`; `eval_kernel/port.rs:10-14` also documents `PYTHONHOME` / `libaragent_py.so`, never probed via shared shell).

### 1.10 Branch/worktree handling
No branch/worktree logic exists in `workspace_manager.rs` or `workspace.rs`. Workspaces are directory roots only. Worktree/linked-worktree concepts live in donor `pi-vcs` (`GitRepo::linked_worktree/is_linked_worktree` `crates/pi-vcs/src/git/mod.rs:137,149`, `WorktreeEntry`/`worktrees()` in `types.rs`/`read.rs`), not surfaced by `AndroidGitPort` (`git.rs` maps only 8 `GitPort` methods, §11).

---

## 2. `paths.rs` — `ContainedRoot`, `AbsPath`, `Missing`, guest-mount and skill mapping

### 2.1 Public types and error contract
```rust
// paths.rs:30-37
pub enum AbsPath { Reject, StripLeadingSlash }
// paths.rs:41-48
pub enum Missing { Fail, Ok }
// paths.rs:53-60
pub enum ContainError { Api(ApiError), NotFound, Io(io::Error) }
// paths.rs:62-71
impl ContainError { pub fn into_api_error(self) -> ApiError }
```
Wording (module doc `:13-19`; `invalid()` `:73-75`): lexical/escape `ApiError::invalid_request` with exact strings:
- empty/NUL → `invalid workspace path`
- `AbsPath::Reject` absolute → `absolute paths are not allowed`
- `AbsPath::StripLeadingSlash` bare `/` → `absolute paths are not allowed`
- `..`/root/prefix component → `path must stay inside the workspace`
- escape after realpath → `path escapes the workspace`
- parent issues: `invalid parent path`, `parent is not a directory`, `invalid file name`
- cwd issues: `path is not a directory`
`into_api_error` maps `Api` through, `NotFound` → `ApiError::new(NotFound, "file not found")`, `Io` → `crate::io_error` (`:64-71`).

### 2.2 Guest mount validation (`validate_guest_mount`, `paths.rs:77-100`)
Rules (exact, `:79-97`):
- reject NUL or not starting `/` (`"guest mount must be a non-empty absolute POSIX path"`)
- reject `//` (`"guest mount must not contain empty components"`)
- trim trailing `/`; if empty (i.e. `/` or `////`) reject `"guest mount must not be the filesystem root"`
- any component after leading `/` that is empty, `.` or `..` → `"guest mount must not contain empty, `.` or `..` components"`
- returns normalized trimmed string (e.g. `"/workspace/"` → `"/workspace"`).

### 2.3 `ContainedRoot` API
```rust
// paths.rs:104-107
pub struct ContainedRoot { root: PathBuf, guest_mount: Option<String> }

pub fn new(root: &Path) -> io::Result<Self>                 // :110-112 canonicalize, guest_mount None
pub fn with_guest_mount(root: &Path, guest_mount: Option<&str>) -> io::Result<Self> // :117-121
pub fn guest_mount(&self) -> Option<&str>                   // :123-125
pub fn root(&self) -> &Path                                 // :127-129
fn guest_relative<'a>(&self, path: &'a str) -> Option<&'a str> // :134-149 (private)
pub fn lexical_relative(&self, path: &str, abs: AbsPath) -> Result<PathBuf, ContainError> // :156-191
pub fn relative(&self, path: &str, abs: AbsPath, missing: Missing) -> Result<PathBuf, ContainError> // :196-205
pub fn resolve_existing(&self, path: &str, abs: AbsPath) -> Result<PathBuf, ContainError> // :208-210
pub fn resolve_sub(&self, sub: Option<&str>, abs: AbsPath) -> Result<PathBuf, ContainError> // :214-219
pub fn resolve_parent_create(&self, path: &str) -> Result<(PathBuf, String), ContainError> // :227-265
pub fn resolve_cwd(&self, cwd: &str) -> Result<PathBuf, ContainError> // :273-299
fn resolve_relative(&self, relative: &Path, missing: Missing) -> Result<PathBuf, ContainError> // :302-346
pub(crate) fn set_dir_mode(path: &Path)                     // :350-358 0o700 on unix
```

Exact rules:
- **`guest_relative(path)`** (`:134-149`): returns `None` if no configured mount, if `!Path::new(path).is_absolute()`, or if `path.strip_prefix(mount)` returns rest that is neither empty nor starts with `/`. Exact mount or trailing slashes yield `Some("")`; otherwise `Some(rest.trim_start_matches('/'))`. Because the string prefix must end at a component boundary, `/workspaceX` does **not** match `/workspace`.
- **`lexical_relative`** (`:156-191`): empty or NUL → `invalid workspace path`. First tries `guest_relative` (host-side guest absolute path translated regardless of `AbsPath`); if no guest match: `Reject` rejects absolute input; `StripLeadingSlash` trims all leading `/` and rejects if empty. Component walk: `Normal` pushed, `CurDir` ignored, `ParentDir`/`RootDir`/`Prefix` rejected `path must stay inside the workspace`. Result may be empty for `.`/`./` or the guest mount itself (caller decides: workspace file APIs reject empty; search resolves to root).
- **`resolve_relative`** (`:302-346`): empty relative → root clone. Loops `fs::canonicalize(ancestor)` starting at `root.join(relative)`: on `Ok(canonical)`, requires `canonical.starts_with(&root)` else `path escapes the workspace`; if tail non-empty and `Missing::Fail` → `ContainError::NotFound`; else rebuilds resolved path by pushing tail in reverse. On `NotFound`, or `NotADirectory` when `Missing::Ok`: if ancestor == root → `NotFound`; else pushes `ancestor.file_name()` to tail, pops ancestor; `file_name()` None → `NotFound`. Other I/O → `ContainError::Io`. (Symlink-escape rejected in both missing modes; tests `:471-503`, `:688-715`.)
- **`resolve_existing`**: `relative(path, abs, Missing::Fail)`.
- **`resolve_sub`** (`:214-219`): `None`/blank/whitespace-only → `Ok(root.clone())`; otherwise `relative(sub, abs, Missing::Ok)`.
- **`resolve_parent_create`** (`:227-265`): `lexical_relative(path, AbsPath::Reject)` (so guest absolute still translates via guest_relative), rejects empty rel, extracts `file_name` (must be UTF-8; else `invalid file name`), walks parent components only `Normal` (else `invalid parent path`): `symlink_metadata`; if symlink **or** dir: canonicalize (errors → Io) and require starts_with root else `path escapes the workspace`; if other existing file type → `parent is not a directory`; if NotFound: `fs::create_dir` (single level), `set_dir_mode` (0o700), canonicalize + containment recheck. Returns `(current_parent, file_name)`.
- **`resolve_cwd`** (`:273-299`): empty/NUL → invalid. Absolute: if matches guest mount → `lexical_relative(cwd, Reject)` then `resolve_relative(relative, Missing::Fail)`; otherwise `fs::canonicalize(cwd)` mapping NotFound → `ContainError::NotFound`, other → Io. Relative → `resolve_existing(cwd, Reject)`. Then require `canonical.starts_with(root)` else `path escapes the workspace`, and `canonical.is_dir()` else `path is not a directory`.

### 2.4 `skill://` mapping status
No `skill://` handling exists anywhere in `crates/aragent-android/src` (grep zero hits; §15). `paths.rs` treats only filesystem paths and optional POSIX guest mount. The eval prelude explicitly rejects all `scheme://` strings rather than delegating: `eval_kernel/runners/prelude_core.py:114-122` (`_resolve_omp_path` raises `ValueError("Protocol paths are not supported by this helper: {path}")`; module doc `:3-7` states no host tool bridge). No skills adapter exists (§12).

---

## 3. `workspace.rs` — `AppPrivateWorkspace` (`Workspace` port impl)

### 3.1 Constants and struct
| Item | Value | Anchor |
|---|---|---|
| `MAX_READ_BYTES` | `WHOLE_FILE_READ_LIMIT as u64` = 4 MiB (engine `ports.rs:473`) | `workspace.rs:22` |
| `FILE_MODE` | `0o600` | `workspace.rs:23` |
| `TEMP_DIR_NAME` | `".aragent-tmp"` (single source for eval cell + shell `TMPDIR`) | `workspace.rs:28` |
| `MAX_ANCESTOR_DIRS` | `16` | `workspace.rs:33` |
| `MAX_EXTERNAL_CONTEXT_FILES` | `24` | `workspace.rs:34` |
| `ANCESTOR_CONTEXT_NAMES` | `["AGENTS.md", "CLAUDE.md", "GEMINI.md"]` | `workspace.rs:39` |
| `USER_CONTEXT_NAMES` | `["RULES.md", "AGENTS.md"]` | `workspace.rs:42` |

```rust
// workspace.rs:44-54
pub struct AppPrivateWorkspace {
    contained:        ContainedRoot,
    user_context_dir: Option<PathBuf>, // None disables user-level harvesting
    tmp_dir_path:     PathBuf,         // <root>/.aragent-tmp
}
```
Constructors: `new(root)` delegates `with_user_context_dir(root, None)`; `with_user_context_dir` (`:61-69`): `create_dir_all(root)`, `set_dir_mode` 0o700, `ContainedRoot::new(&root)` (guest_mount `None`), `tmp_dir_path = root/.aragent-tmp`, `create_dir_all`, 0o700.

### 3.2 Sync internals (all FS work; async port methods run on `spawn_blocking`)
- `push_external(candidate, seen, out)` `:71-91`: canonicalize (fail → skip), require `is_file`, dedupe via canonical-path `HashSet`, bounded read via `read_bounded` (oversize/unreadable skipped), blank trimmed content skipped; pushes `(canonical path string, content)`.
- `root()` `:93-95`.
- `resolve_cwd(cwd)` `:101-106` → `contained.resolve_cwd` mapped `into_api_error`.
- `resolve_existing(path)` `:108-127`: `lexical_relative(path, Reject)`; empty rel (`.`/`./`) → `invalid workspace path`; `resolve_existing` canonical; require `is_file` else `path is not a regular file`.
- `file_mode_sync(path)` `:130-146`: resolve existing; unix `metadata.permissions().mode() & 0o7777`; non-unix `Ok(None)`.
- `write_text_with_mode_bits(path, content, mode, external_cancel)` `:152-181`: pre-check cancel → `ApiError::cancelled()`; clones `AppPrivateWorkspace` for `spawn_blocking(resolve_new_file)`; calls `write_atomic_with_mode(root, target, content, mode, external_cancel)`.
- `edit_text_inner(path, old, new, external_cancel)` `:183-208`: pre-check cancel; clones struct; `spawn_blocking(edit_text_sync)` returning `(root, target, bytes)`; `write_atomic_with_mode(root, target, bytes, None, external_cancel)`.
- `resolve_new_file(path)` `:210-226`: `resolve_parent_create(path)` (creates missing parent dirs); target `symlink_metadata`: existing must be regular non-symlink else `target is not a regular file`; NotFound ok; other io error.
- `remove_file_sync(rel)` `:234-265`: lexical guard `AbsPath::Reject`; empty invalid; file_name required; parent walk only `Normal` components (else `path must stay inside the workspace`); if `symlink_metadata(parent.join(file)).is_err()` → `Ok(())` (idempotent); canonicalize parent (Io); require starts_with root else escape; `remove_file` (NotFound → Ok; unlinks symlink itself, never follows).
- `external_context_files_sync()` `:267-296`: user-dir names in order `RULES.md`, `AGENTS.md`; ancestor walk from root parent up to 16 dirs / FS root collected then reversed (far → near); per-ancestor `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`; stops at 24 files; canonical dedupe also covers user dir aliasing ancestor dir. Order least → most authoritative: user files first, then ancestors far→near (root's own files excluded; engine reads them via `read_text`).
- `edit_text_sync(path, old, new)` `:298-353`: empty `old` invalid; resolve existing; `read_bounded` (`file is too large to read`); strips UTF-8 BOM, detects `\r\n`, normalizes old/new to LF; `old==new` → `edit does not change the file`; exact-one occurrence else error `expected exactly one match, found {n}[ at lines 1,2,3,4,5]` (first 5 match lines); replaces one; restores CRLF and BOM; returns `(root, target, bytes)`.
- `read_text_sync(path, offset, limit, cancel)` `:355-393`: cancel pre-check; `validate_read_range` (strict 1-based; 0/negative+limit/limit 0 errors); resolve existing; if file len > 4 MiB: negative offset → `read_windowed_tail`, else `read_windowed`; otherwise bounded read + `slice_read_text`.
- `read_whole_sync(path, cancel)` `:395-420`: cancel pre-check; resolve; open; reads via `take(MAX_READ_BYTES+1)` in 64 KiB chunks checking cancel each loop; > cap → `BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT }`; invalid UTF-8 → invalid request; else `BoundedFile::Whole`.
- `read_ranges_sync(path, ranges, cancel)` `:422-518`: cancel pre-check; `merge_line_ranges`; resolve; small file (`<= MAX_READ_BYTES`) → `slice_read_ranges`; large file streams with `next_line_bounded`: skips to range start, collects up to cap bytes per range, emits truncation marker `[truncated: 4 MiB read cap reached]`, allows truncated multibyte prefix when line overflow and valid prefix; counts total lines through EOF; each range yields `ReadRangeSlice { range, content }`; empty ranges past EOF empty content.

### 3.3 `Workspace` trait impl (`workspace.rs:520-732`) — every method and override status
| Trait method | Impl lines | Cancellation/override status | Implementation |
|---|---:|---|---|
| `root() -> Option<&Path>` | `:521-523` | override | `Some(contained.root())` |
| `temp_dir() -> Option<&Path>` | `:525-527` | override | `Some(&tmp_dir_path)` (`.aragent-tmp`) |
| `guest_mount() -> Option<&str>` | `:529-531` | override | `contained.guest_mount()` (`None` in prod, §1.8) |
| `remove_file(rel)` | `:533-543` | override; `remove_file_cancelled` NOT overridden → engine default `ports.rs:649-656` select cancel vs `remove_file` | clone + `spawn_blocking(remove_file_sync)` |
| `read_text(path, offset, limit)` | `:545-560` | override | `spawn_blocking(read_text_sync(..., None))` |
| `read_text_cancelled(path, offset, limit, cancel)` | `:562-587` | override; pre-check cancel; passes `Some(&cancel)` into sync window loop; `tokio::select!` biased cancel vs join | inner cancel polling + select |
| `read_ranges(path, ranges)` | `:589-600` | override | `spawn_blocking(read_ranges_sync(..., None))` |
| `read_ranges_cancelled(path, ranges, cancel)` | `:602-627` | override; pre-check + inner cancel + biased select | as above |
| `read_whole(path)` | `:629-639` | override | `spawn_blocking(read_whole_sync(..., None))` |
| `read_whole_cancelled(path, cancel)` | `:641-658` | override; pre-check + chunk-loop cancel + biased select | as above |
| `write_text(path, content)` | `:661-665` | override | `write_text_with_mode_bits(..., None, None)` |
| `write_text_cancelled(path, content, cancel)` | `:667-676` | override; pre-check + watcher + CommitGate | `write_text_with_mode_bits(..., None, Some(cancel))` |
| `file_mode(path)` | `:678-688` | override (no `_cancelled` variant exists in trait) | `spawn_blocking(file_mode_sync)` |
| `write_text_with_mode(path, content, mode)` | `:690-699` | override | `write_text_with_mode_bits(..., mode, None)`; mode `& 0o7777` on unix |
| `edit_text(path, old, new)` | `:701-703` | override | `edit_text_inner(..., None)` |
| `edit_text_cancelled(path, old, new, cancel)` | `:705-713` | override; pre-check + watcher/gate via atomic write | `edit_text_inner(..., Some(cancel))` |
| `external_context_files()` | `:722-730` | override (no cancel variant) | `spawn_blocking(external_context_files_sync)`, `unwrap_or_default()` on join error |

Trait defaults for comparison (`aragent-engine/src/ports.rs`): `Workspace` `:484-669`; `read_text_cancelled` default biased select `:577-590`; `read_ranges_cancelled :593-605`; `read_whole_cancelled :608-615`; `write_text_cancelled :618-630`; `edit_text_cancelled :633-646`; `remove_file_cancelled :649-656`; `external_context_files` default empty `:666-668`. `WHOLE_FILE_READ_LIMIT = 4 * 1024 * 1024` at `ports.rs:473`.

### 3.4 `.aragent-tmp` role and atomic write helpers
- `TEMP_DIR_NAME = ".aragent-tmp"` (`workspace.rs:28`), created by workspace constructor (`:65-67`) and shell adapter constructor (`shell.rs:56-58`); set as session `TMPDIR` (`shell.rs:63`), used as eval kernel `tmp_dir` and `TMPDIR` (`eval_kernel/port.rs:205-207`, `env.rs:121-131`), and as runner staging root (`kernel.rs` `KernelSpawn.staging_dir` from port `:212`; `languages.rs:62-94` stages under `<staging_root>/omp-py-runner/`). Walker skips it via `skip_aragent_tmp(true)` (§4).
- `read_bounded(path, oversize_message, cancel)` `:736-762`: opens, bounded read with cap `MAX_READ_BYTES`; cancel checks; returns UTF-8 string or errors.
- `next_line_bounded(reader, budget)` `:769-806`: reads one raw line capped at budget, keeps terminator, reports overflow/None at clean EOF.
- `read_windowed(path, skip, limit, cancel)` `:818-897`: streaming window for >4 MiB files, line skipping, cap-limited collection, truncation marker, invalid UTF-8 error only inside window.
- `read_windowed_tail(path, count, cancel)` `:906-968`: single-pass tail keeping last `count` lines bounded by cap, evicts oldest retained lines past cap with marker; bytes before tail never validated.
- `effective_mode(existing, bytes)` `:975-990`: existing mode `& 0o7777` else `FILE_MODE 0o600`; content starting `#!` ORs `0o111`; None off-unix.
- `write_atomic_with_mode(root, target, bytes, mode_override, external_cancel)` `:992-1085`: canonicalize target parent (NotFound → `parent directory not found`), require parent starts_with root else escape, symlink/non-regular target reject, mode bits (`mode_override & 0o7777` or existing+shebang policy), creates `Arc<AtomicBool> cancelled`, `Arc<CommitGate>`, `AbortGuard`, optional watcher task on `wait_cancelled` setting `cancelled` SeqCst + `gate.abort()`; `spawn_blocking(atomic_write_sync(target, bytes_vec, AtomicWriteOptions { mode, sync_dir: DirSync::BestEffort, cancelled, commit_gate: Some(&gate) }))`; aborts watcher; maps `Interrupted` while cancelled → `ApiError::cancelled()`; disarms guard on success. `write_atomic` `:1087-1089` convenience with no cancel/mode override. `blocking_error` `:1091-1093` (`workspace blocking task failed: {error}`).
- `atomic_write.rs` primitive: `TEMP_COUNTER` `:39`; `CHUNK_BYTES = 64 KiB` `:40`; `MAX_TEMP_ATTEMPTS = 64` `:41`; `DirSync { BestEffort, Required }` `:45-50`; `AtomicWriteOptions { mode, sync_dir, cancelled, commit_gate }` `:55-70`; `CommitState { committed, cancelled }` `:72-75`; `CommitGate` mutex gate `:91-124` (rename under lock sets committed; abort before rename prevents it; abort after commit leaves landed file); `AbortGuard` `:130-155` (Drop calls `gate.abort()` unless disarmed); `TempFileGuard` `:157-179` (removes temp unless disarmed after rename); `create_exclusive_temp` `:192-225` (`create_new` in target dir, unique tags); `apply_mode` `:227-238`; `sync_parent_dir` `:240-246`; `atomic_write_sync(target, bytes, options)` `:255-295`: exclusive temp in target dir, chunked 64 KiB writes with cancel checks, `sync_all`, re-apply mode, rename under gate, disarm guards, parent dir sync per policy.

---

## 4. `file_search.rs` — `WalkerFileSearch` (`FileSearch` port)

### 4.1 Module contract (`file_search.rs:1-29`)
Adaptations from legacy pi-agent tools: glob schema/ranking (newest-first mtime then path), grep defaults/caps/rendering with plain `regex` (no PCRE2; lookaround fails as invalid-regex), ast_grep `*LINE|text` rendering without hashline tags and no snapshot sink, candidate walks via `list_files`, ast_grep filters through `pi_ast::ops::is_supported_file` so compiled-out grammars never parse; 4 MiB per-file read cap; ast_grep 2000 candidates; ast_edit previews are diff-only (engine stages).

### 4.2 Constants (verbatim anchors `file_search.rs:57-93`)
| Constant | Value | Line |
|---|---|---|
| `MAX_GREP_FILES` | `2000` | `:57` |
| `MAX_GREP_FILE_BYTES` | `4 * 1024 * 1024` | `:58` |
| `MAX_GREP_MATCHES` | `100` | `:59` |
| `MAX_GREP_MATCHES_PER_FILE` | `20` (multi-file only) | `:62` |
| `MAX_GREP_OUTPUT_BYTES` | `32 * 1024` | `:63` |
| `MAX_GREP_LINE_CHARS` | `200` | `:64` |
| `MAX_GREP_CONTEXT` | `20` | `:67` |
| `MAX_PARSE_ERRORS` | `20` | `:70` |
| `MAX_AST_FILES` | `2000` | `:72` |
| `MAX_AST_FILE_BYTES` | `4 * 1024 * 1024` | `:74` |
| `MAX_AST_EDIT_FILES` | `200` | `:78` |
| `GLOB_SCAN_TIMEOUT` | `5s` | `:91` |
| `GREP_SCAN_TIMEOUT` | `30s` | `:92` |
| `AST_SCAN_TIMEOUT` | `30s` | `:93` |

`enum StrictReadError { TooLarge, InvalidUtf8, Unreadable }` `:83-88`. `pub struct WalkerFileSearch { contained: ContainedRoot }` `:95-97`.
Constructor `new(root)` `:109-113`: `ContainedRoot::new(&root)`; error `workspace root unavailable` (no path content).

### 4.3 Redaction and path display (current post-fix state, commit `f3070747`)
- `sanitize_error_text(&self, raw)` `:99-107`: takes canonical root lossy string, trims trailing `/`; if empty returns raw; else replaces `"{root}/"` with `""` and remaining `"{root}"` with `"."`. Used at:
  - `resolve_sub` I/O error mapping `:132` (`cannot resolve path: {sanitized}`);
  - `walk_entries` interrupted message `:247` and `InvalidData` message `:254`;
  - `ast_grep_text_sync` language error `:636`;
  - `ast_edit_preview_sync` language error `:828`.
- `display_rel(&self, absolute)` `:137-149`: strips canonical root prefix; else canonicalizes and strips root; else returns only `file_name`; else `"<outside>"`. Never emits absolute paths. Used at:
  - `list_files_sync` file target `:304`, ranking `:334`;
  - `grep_text_sync` per-file `:435`;
  - `ast_candidates_sync` single file `:910`;
  - `grep_target` error `Path is not a directory: {display}` `:1026`;
  - `walk_entries` InvalidData location `:250`.
- Remaining error strings in `file_search.rs` (`grep -n "ApiError::"` §15): fixed wording, or echo only caller-supplied `pattern`/`raw`/`sub` (e.g. `Invalid glob pattern '{pattern}'` `:208, :308`; `Path not found: {sub/raw}` `:126-129, :298-301, :913, :1013, :1021`; `Path is not a directory` with display_rel `:1024-1027`; timeouts/cancellations fixed; blocking join error fixed `:999`). No host root path is interpolated into errors; `display_rel` fallback for outside paths uses basename only.
- Test `error_paths_never_leak_host_root_prefix` `:1600-1657` asserts `display_rel` never includes host root or `/definitely/outside`, walk error message does not contain canonical root, `sanitize_error_text("open failed at <root>/src/lib.rs") == "open failed at src/lib.rs"`.

### 4.4 Flows
- `resolve_sub(sub)` `:120-135`: `ContainedRoot::resolve_sub(sub, AbsPath::StripLeadingSlash)` (absolute-looking args trim leading `/`; bare `/` rejected); maps `ContainError::Api` through, `NotFound` → `Path not found: {sub}`, `Io` → `cannot resolve path: {sanitized}`.
- `read_capped(absolute, cap)` `:151-157`: lossy UTF-8 read up to cap (used by grep/ast_grep).
- `read_capped_strict(absolute, cap)` `:166-185`: opens, reads `cap+1`; `TooLarge` if > cap; invalid UTF-8 error; unreadable error. Used by ast_edit preview.
- **`walk_entries(base, pattern, hidden, gitignore, cancel, deadline)`** `:187-262`:
  - filter: `WalkFilter::all()` if pattern present else `WalkFilter::files_only()` (`:192-196`).
  - pattern: trims leading `/`, compiles `CompiledWalkGlob::new([relative])` (invalid pattern → `Invalid glob pattern '{pattern}': {error}` `:205-210`), adds `.glob(compiled).node_modules_unless_mentioned(mentions_node_modules)` where mentions checks pattern contains `node_modules` (`:189-190,:210-212`).
  - depth bound from `walk_depth_bound(pattern)` (`:213`, helper `:1121-1130`).
  - `WalkRequest` builder (`:214-230`): `hidden(hidden)`, `gitignore(gitignore)`, `skip_git(true)`, `skip_node_modules(!mentions_node_modules)`, **`skip_aragent_tmp(true)` `:220`**, `follow_links(FollowLinks::Never)`, `detail(WalkDetail::Full)`, `order(WalkOrder::Path)`, `emit_root(false)`, `depth(1, depth_bound)`, `directory_errors(DirectoryErrorMode::SkipSkippable)`, `empty_recheck(EmptyRecheck::Configured)`, `filter(filter)`.
  - heartbeat closure returns `Err("cancelled")` if `*cancel.borrow()` else `Err("timeout")` if `Instant::now() >= deadline` (`:231-239`); maps `WalkError::Interrupted` to cancelled (when cancel set) / `Timeout "search scan timed out"` (message == "timeout") / internal `walk interrupted: {sanitized}`; `WalkError::InvalidData { path, message }` → `walk error at {display_rel or .}: {sanitized}` (`:240-256`).
  - returns `outcome.entries` (`:257`).
- **`split_glob_target(raw)`** `:264-285`: normalizes `\`→`/`; if no glob chars returns `(normalized, None)`; splits segments at first segment containing glob chars; base `.` when index 0 or joined empty; applies `normalized_base_fix`; pattern is remaining segments joined (`has_glob_path_chars` `:1132-1134`, `normalized_base_fix` `:1136-1143`).
- **`list_files_sync(pattern, sub_path, hidden, gitignore, limit, cancel)`** `:287-361`: resolve_sub; nonexistent → `Path not found: {sub or .}`; if base `is_file`: compile pattern (if any) and match against `display_rel(base)` or file name, return `GlobOutput { paths: vec![display] }` if match else default; else `walk_entries` with `GLOB_SCAN_TIMEOUT`; rank entries by `(mtime desc, relative path asc)`, dedupe HashSet, directories get trailing `/`, stop at `limit`. (Newest-first parity with legacy glob.)
- **`grep_text_sync(request, cancel)`** `:363-594`:
  - deadline + `RegexBuilder` `case_insensitive(!request.case_sensitive)`, `multi_line(true)`, `dot_matches_new_line(request.multiline)`; invalid regex → `Invalid regex pattern '{pattern}': {error}`.
  - `match_limit = request.limit.clamp(1, 100)`, `context_lines = request.context.min(20)` (`:379-380`).
  - target via `grep_target` (`:382`): single file vs walk; walk uses `walk_entries(&base, glob_pattern.as_deref(), true /*hidden*/, request.gitignore, &cancel, deadline)` and keeps files only; candidates sorted, truncated to 2000, `limit_reached` flag.
  - per-file cap is `usize::MAX` for single-file else 20 (`:396-400`).
  - Loop checks cancel & deadline (timeout `grep scan timed out after 30s`) each file and each matched line; stops when matches >= match_limit / output_truncated / output > 32 KiB; oversized files (`metadata.len() > 4 MiB`) counted and read_capped first 4 MiB; skipped unreadable counted; `skip` counts matched files (`total_matching_files < request.skip`); multiline uses `find_iter` and escapes newlines (`\n`) and caps chars; single-line uses `lines()` + regex per line with forward-only context dedupe (before/after context lines capped to 200 chars, match lines `path:line: text`, context lines `path:line- text`); per-file capped flag; output accumulation checks 32 KiB per line and `file_appended_matches >= per_file_cap`; fields `GrepOutput { text, matches, matching_files, files_searched, skipped_unreadable, oversized_files, capped_files, limit_reached, output_truncated }`; notices: `[N file(s) skipped: unreadable]`, `[searched first 4 MiB of oversized file; N file(s)]`, `[Search limit reached: 2000 files scanned; scan truncated]`, `[N file(s) capped at 20 result lines; ...]`, `[grep output truncated]`. Empty text when zero matches.
- **`ast_grep_text_sync(pat, sub_path, skip, limit, cancel)`** `:596-777`: candidates via `ast_candidates_sync`; deadline 30s; per-language compiled `Pattern` cache via `compile_search_patterns(pat, language)`; skips files where `is_supported_file` false or `!language.is_available()`; `parse_source`; `tree_has_parse_error` records parse error; `collect_deduped_ast_matches`; dedupe key `(path,start_line,start_column,end_line,end_column,byte_start,byte_end)`; bounded heap capacity `skip + limit + 1` (RetainedAstMatch Ord `:1034-1071`); sorted by key, deduped, visible window `skip..limit`; returns `AstGrepOutput { text, total_matches, matches_returned, files_searched, parse_errors (capped 20), parse_errors_total, limit_reached }`; rendering: blank line between files, directory group header `{path}:` (when not single file), matches `*{line}|{text}` with continuation lines space marker, meta line `  meta: k=v, ...`, `Result limit reached; narrow path or increase limit.`, parse errors block via `append_ast_parse_errors_block` `:1092-1106`; `cap_chars` `:1108-1119`.
- **`ast_edit_preview_sync(ops, paths, cancel)`** `:779-894`: is dry-run only, returns `AstEditPreview { files: Vec<AstEditFilePreview>, files_searched, parse_errors }`; candidates collected from each path via `ast_candidates_sync(Some(path))` (plain file or glob/dir); dedupe via HashSet<&str> and sort paths deterministically (`:800-811`) — deliberately removes mtime ordering; deadline 30s (`ast_edit scan timed out after 30s`); cap 200 searched files; filters `is_supported_file` + `resolve_language` + `is_available`; per-language rewrite rules compiled once via `compile_rewrite_rules(ops, language)` (`ops[i]` errors recorded); strict read (`TooLarge` message `too large to rewrite (>4194304 bytes)`, `InvalidUtf8`, `Unreadable`); `parse_source` + `tree_has_parse_error` adds parse-error note; `rewrite_source` returns `(after, replacements)`; if `replacements > 0 && after != source` pushes preview with `path`, `before_hash: stable_text_hash(&source)`, `before`, `after`, `replacements`; parse_errors deduped and truncated to 20 (`:882-886`); cancel checked per candidate (`:812-814`).
- **`ast_candidates_sync(sub_path, cancel)`** `:896-929`: blank None → `list_files_sync(None, None, true, true, usize::MAX, cancel)` (hidden+gitignore true); otherwise `split_glob_target(raw)`, resolve base; if no pattern and base is file → `(true, vec![display_rel])`; nonexistent → `Path not found: {raw}`; else list with pattern/base hidden+gitignore true, limit usize::MAX; returns `(single_file, files)`.
- **`FileSearch` impl** `:930-997`: each method clones `WalkerFileSearch` (sharing `ContainedRoot`), moves owned args into `tokio::task::spawn_blocking`; `list_files` `:931-955`, `grep_text` `:957-963`, `ast_grep_text` `:965-981`, `ast_edit_preview` `:983-996`; join error `file search blocking task failed: {error}` `:998-1000`.
- `grep_target` `:1005-1030`: blank → `(root, None, false)`; split glob; resolve base; no pattern: missing → `Path not found: {raw}`, file → `(base, None, true)`, dir → `(base, None, false)`; pattern: missing → same NotFound, base file → `Path is not a directory: {display_rel}`, else `(base, pattern, false)`.

### 4.5 pi-walker skip rules and `.aragent-tmp` status (commit `601eac89` verified)
- Commit `601eac89` (`feat(walker,docs): prune .aragent-tmp in traversal; add chat UI design system standard`) changed `crates/pi-walker/src/lib.rs` (+16) and `crates/aragent-android/src/file_search.rs` (+36) among others; diff includes `pub skip_aragent_tmp`, builder, both prune sites, `is_aragent_tmp_name`, default false, file_search `.skip_aragent_tmp(true)` and test.
- Walker fields/predicates:
  - `WalkOptions.support` at `crates/pi-walker/src/lib.rs:546-577`: `include_hidden`, `use_gitignore`, `skip_git`, `skip_node_modules`, `skip_aragent_tmp`, `follow_links`, `detail`, `order`, `emit_root`, `min_depth`, `max_depth`, `contents_first`, `directory_errors`, `same_file_system`, `cache`. Defaults `:579-598`: all include_hidden true, use_gitignore false, skips all false, `FollowLinks::Never`, `WalkDetail::Minimal`, `WalkOrder::Path`, emit_root false, min_depth 1, max_depth usize::MAX, contents_first false, directory_errors Visit, same_file_system false, cache false.
  - Builder `WalkRequest::skip_aragent_tmp(bool)` `:679-681`; `skip_git` `:667-669`; `skip_node_modules` `:673-675`; `follow_links` `:685-687`.
  - Predicates: `is_git_name(".git")` `:3357-3359`; `is_node_modules_name("node_modules")` `:3361-3363`; `is_aragent_tmp_name(".aragent-tmp")` `:3365-3367`; `is_dot_entry` `:3354-3355`; hidden checks `:3376+`.
  - Pruning sites: `:1593-1595` (parallel candidate walk) and `:2710-2712` (serial walk): skip when `(skip_git && is_git_name) || (skip_node_modules && is_node_modules_name) || (skip_aragent_tmp && is_aragent_tmp_name)`; all applied like `.git` pruning before descend.
  - `WalkerFileSearch::walk_entries` sets `skip_aragent_tmp(true)` (`file_search.rs:220`), `skip_git(true)` (`:218`), `skip_node_modules(!mentions_node_modules)` (`:219`), `follow_links(FollowLinks::Never)` (`:221`).
  - Test `aragent_tmp_dir_is_pruned_from_listing_and_grep` `file_search.rs:1175-1208` asserts `.aragent-tmp/secret.txt` absent from glob listing and grep.
  - Other walker skip rules (for completeness): walker honors `use_gitignore` (gitignore engine; test `collect_entries_honors_gitignore_without_repo_marker`), dot-files hidden unless include_hidden, depths, `same_file_system`, directory error policy; `walk_entries` does not use cache (`cache` false default) and uses `EmptyRecheck::Configured`.
  - `FollowLinks` enum `pi-walker/src/lib.rs:83-90` (`Never`, `Roots`, `Always`; From<bool> `:92-96`; follow_at_depth `:98-105`); android adapter hardcodes `Never` (`file_search.rs:221`).

---

## 5. `shell.rs` — `PiShellAdapter` (`Shell` port)

### 5.1 Struct, constants, construction
```rust
// shell.rs:25
const MIN_TIMEOUT_MS: u64 = 1;
// shell.rs:37-45
pub struct PiShellAdapter {
    shell:            Arc<pi_shell::Shell>,
    contained:        ContainedRoot,
    timeout_ms:       u32,
    max_output_bytes: usize,
    initialized:      AtomicBool,
    python3_path:     Option<PathBuf>,
}
```
`new(workspace, timeout_ms, max_output_bytes)` `:50-91`:
1. `create_dir_all(workspace)`, `ContainedRoot::new(&workspace)` (guest_mount `None`), `tmp_dir = root/.aragent-tmp` + create (`:51-56`).
2. Builds `session_env` (`:60-74`): `HOME` = workspace root, `TMPDIR` = tmp dir; forwards host `PYTHONHOME`, `PYTHONPATH`, `LD_LIBRARY_PATH` when non-empty (host `Os.setenv` provisioned values; ambient secrets filtered by pi-shell allowlist).
3. `pi_shell::Shell::new(Some(ShellOptions { session_env: Some(session_env), snapshot_path: None, minimizer: Some(pi_shell::minimizer::MinimizerOptions { enabled: Some(true), ..Default::default() }) }))` (`:75-80`).
4. `timeout_ms = u32::try_from(timeout_ms.max(1)).unwrap_or(u32::MAX)` (`:81`); `max_output_bytes.max(1)` (`:86`); `initialized = false`; `python3_path = resolve_python3()` (`:89`).
Public helpers: `resolve_cwd(&self, cwd: &str)` `:93-98` (`contained.resolve_cwd` mapped `into_api_error`); `resolved_python(&self) -> Option<&Path>` `:104-106`.

### 5.2 Python3 resolution
- `is_executable_file` `:109-125`: metadata `is_file()` + unix `mode & 0o111 != 0` (non-unix true).
- `python_search_dirs` `:131-135`: `std::env::split_paths(path_var).filter(|dir| dir.is_absolute())`; excludes empty/relative segments because they resolve against process cwd (model-influenceable once shared shell runs; doc `:127-130`).
- `resolve_bundled_python3_from(pythonhome, path_var)` `:145-164`: `$PYTHONHOME/bin/python3`, `$PYTHONHOME/../bin/python3`; else `<abs PATH dir>/libaragent_py.so`; else `None`.
- `resolve_python3_from(pythonhome, path_var)` `:166-184`: `$PYTHONHOME/bin/python3`; else `<abs PATH dir>/python3`; else `None`.
- Wrappers `resolve_bundled_python3` `:186-191` and `resolve_python3` `:193-198` read `PYTHONHOME` and `PATH` from current process env; both resolve only once per caller: `workspace_manager.rs:72` (eval kernel) and `shell.rs:89` (shell adapter). Doc says no shell probing so session exports/functions/cwd cannot hijack resolution.
- `Shell::python3_path` impl `:231-233` returns `resolved_python()`.

### 5.3 Cwd, timeouts, kill/cancel, output
- `exec` `:220-229` → `exec_with_progress(command, None, timeout, cancel, None)`.
- **`exec_with_progress(command, cwd, timeout, cancel, on_progress)`** `:244-375`:
  1. Pre-cancel: `is_cancelled(&cancel)` → `Err(ApiError::cancelled())` (`:252-254`).
  2. Typed `cwd`: resolved via `contained.resolve_cwd(cwd)` mapped to ApiError (`:269-273`); command wrapped in subshell via `command_in_cwd` (`:214-217`): `(cd -- '<quoted dir>' && ({command}\n))` — `shell_single_quote` `:201-202`; scoping a single call without touching persistent session cwd; newline before `)` avoids heredoc/comment absorption. `cwd: None` passes command untouched. Comment `:256-268`: gating only the `cwd` arg, not sandboxing persistent shell; literal `cd` in command text behaves as before.
  3. `pin_cwd`: when `!initialized` (fresh/reset session) passes `cwd = Some(workspace_root)` to `ShellRunOptions` (`:276-279`), because pi-shell's `cwd` becomes persistent session cwd; adapter-local initialized flag avoids relying on host default cwd.
  4. Output sink: `flume::bounded::<String>(64)` (`:284`); drain task collects into `BoundedText::new(max_output_bytes)` and calls `on_progress(chunk)` per chunk (`:286-298`); backpressures child instead of unbounded buffering. `BoundedText` struct `:406-412`, `impl :413-537`: `push` `:418-475` (chunks split to 8 KiB `BOUNDED_TEXT_CHUNK_BYTES :377`, drops prefix when over cap counting dropped bytes; UTF-8 boundary helpers `ceil/floor_char_boundary` `:538-557`), `finish` `:477-535` (if dropped==0 concatenates; else prepends marker `"[output truncated: {dropped} earlier bytes dropped; showing tail]\n"` and trims front further so total fits `cap`).
  5. Timeouts (`:300-308`): `None` → adapter `timeout_ms` (300_000 from `WorkspaceManager::SHELL_TIMEOUT_MS` `workspace_manager.rs:37`, passed at `:69`); `Some(duration)` zero → `u32::MAX`; `Some(duration)` → `duration.as_millis()` saturating to u32, min `MIN_TIMEOUT_MS` (1 ms). `CancelToken::new(Some(timeout_ms))`; `emplace_abort_token()`; watcher task waits adapter cancel and calls `abort_token.abort(AbortReason::Signal)` (`:309-322`).
  6. `ShellRunOptions { command, cwd: pin_cwd, env: None, timeout_ms: Some(timeout_ms) }` (`:327-332`); `self.shell.run(options, Some(tx), cancel_token).await`; watcher abort (`:333-334`).
  7. Drain join errors set `initialized=false` and return internal `shell output collector failed: {error}` (`:336-343`). Outcome errors set `initialized=false`; if message contains `Shell execution task failed` → internal `shell execution failed: {message}`, else `ErrorCode::CommandFailed` `shell command failed: {message}` (`:344-355`).
  8. `truncated = bounded.dropped > 0`; `stdout = bounded.finish()`. If `result.cancelled`: `initialized=false`, return `ShellOutput { stdout, stderr: "", exit_code: None, truncated, timed_out: false, cancelled: true }` preserving partial tail (`:355-367`). Else `initialized = !result.timed_out && !result.session_reset` (`:368-369`) and return `ShellOutput { stdout, stderr: String::new(), exit_code: result.exit_code, truncated, timed_out: result.timed_out, cancelled: false }` (`:370-376`).
- Kill semantics: adapter emits `AbortReason::Signal` through pi-shell `AbortToken` (cancel.rs:14-19 `AbortReason { Unknown=1, Timeout=2, Signal=3, User=4 }`; `AbortToken::abort` `:179-185`). Deadline is carried by `CancelToken` created with `timeout_ms` (`cancel.rs:92-99`, `wait` selects flag vs deadline and returns `AbortReason::Timeout` `:115-139`). pi-shell's persistent session treats cancellation/timeout after acquiring session as session reset (`pi-shell/src/shell.rs:222-246` doc; `ShellRunResult::session_reset :189-205`); `undefined` adapter does not call kill syscalls directly; pi-shell owns child processes with `kill_on_drop(true)` and task aborts (`pi-shell/src/shell.rs:2587-2696` etc) and persistent shell discard behavior (doc `:222-246`). Tests `shell.rs:675-698` verify timeout reported without hanging and per-call timeout overrides default; `shell.rs:699-733` cancellation returns cancelled output with partial; `shell.rs:734-755` progress callback receives live chunks; `:756-780` first call and post-timeout pin workspace cwd; `:873-888` output bounded tail; `:904-949` python resolution tests.
- A subtlety documented in `shell.rs:35-42` and worker fields: `stderr` in `ShellOutput` is always `String::new()` (merged into stdout stream by pi-shell/minimizer path); tests rely on stdout.

### 5.4 Minimizer wiring status
- Build-time feature is **ON** for Android in this tree: `crates/aragent-android/Cargo.toml:21` passes `pi-shell` with `default-features = false, features = ["android-shell", "minimizer"]`; `crates/pi-shell/Cargo.toml:45-59` defines `minimizer = []`, `default = ["minimizer", "pi-builtins/base", "pi-builtins/utils"]`, `android-shell = ["pi-builtins/android-shell"]` (comment :46-51 says slim builds without `minimizer` compile a passthrough stub; public types exist in both).
- Adapter options are only `MinimizerOptions { enabled: Some(true), ..Default::default() }` (`shell.rs:75-78`): all other fields default (`settings_path=None`, `settings_hash=None`, `only=None`, `except=None`, `max_capture_bytes=None`, `source_outline_level=None`, `legacy_filters=None`). `MinimizerOptions` definition/defaults at `crates/pi-shell/src/minimizer/config.rs:44-72`; `DEFAULT_MAX_CAPTURE_BYTES = 4 * 1024 * 1024` at `:19`; `MinimizerConfig::from_options` at `:114`; `DEFAULT` `enabled=false` at `:98`.
- pi-shell `ShellOptions.minimizer` type `Option<MinimizerOptions>` `pi-shell/src/shell.rs:149-157`; resolved once in `Shell::new` `:251-272` (`MinimizerConfig::from_options`); `Shell::try_run` busy-fallback skips minimizer (`:337-339`), `execute_shell` resolves options `:383-399`, `execute_shell_streams` forces minimizer None `:419-436`.

---

## 6. `eval_kernel/` — Python-only eval kernel

### 6.1 Module tree and status (`mod.rs:1-20`)
Extracted/trimmed from `crates/pi-agent/src/eval`; modules: `env`, `kernel`, `languages`, `output`, `port`, `session`, `types`, `util` (`:13-20`). Pi-agent bridge/host/probe/runtime/tool not copied; cells are pure Python with no `tool.*` host bridge and no IPython magics; interpreter resolution reuses stage-1 `resolved_python3` (`mod.rs:1-11`). Files on disk under `crates/aragent-android/src/eval_kernel/`: `env.rs`, `kernel.rs`, `languages.rs`, `mod.rs`, `output.rs`, `port.rs`, `runners/prelude_core.py`, `runners/runner.py`, `runners/test_transform_cell.py`, `session.rs`, `types.rs`, `util.rs` (12 files excluding gitignored `__pycache__/`).

### 6.2 `kernel.rs` — framing protocol, process lifecycle
- Module doc `:1-6`: one kernel owns one interpreter process; runners dup original stdout for protocol channel and repoint fd 1/2 at capture pipes so user output cannot spoof a frame; unparseable lines on protocol channel surface as cell output instead of being dropped.
- Constants: `MAX_FRAME_BYTES = 8 * 1024 * 1024` `:40`; `STDERR_TAIL_BYTES = 4 * 1024` `:42`; `FRAME_CHANNEL_CAPACITY = 256` `:48` (comment: runner capture chunks ≤64 KiB, so ~16 MiB bound queued output).
- `enum KernelEvent { Frame(KernelFrame), Raw(String), Closed }` `:50-57`.
- `KernelSpawn` `:59-70`: `{ language: EvalLanguage, runtime: InterpreterRuntime, cwd: PathBuf, staging_dir: PathBuf (required on Android; workspace .aragent-tmp), extra_env: HashMap<String,String> }`.
- `Kernel` `:71-93`: fields `language`, `id`, `stdin: AsyncMutex<ChildStdin>`, `child: AsyncMutex<Child>`, `frames: AsyncMutex<mpsc::Receiver<KernelEvent>>`, `alive`, `shutdown_confirmed`, `shutdown_lock: AsyncMutex<()>`, `started_seen`, `execution: AsyncMutex<()>`, `reader/stderr_drain: Mutex<Option<JoinHandle<()>>>`, `stderr_tail: Arc<Mutex<String>>`, `pid: Option<u32>`, `interrupt_grace: Duration`.
- Methods: `is_alive :96-98`; `pid :100-102`; `stderr_text :104-110`; `start(spawn, cancellation)` `:113-121` calls `start_with_timeout(..., languages::startup_timeout(language))`; `start_with_timeout(spawn, cancellation, timeout)` `:125-166`: stages runner via `spawn_blocking(languages::stage_runner(language, program, Some(staging_root)))`, builds argv via `languages::argv`, env via `build_child_env(runtime.env, extra_env)`, `spawn_process(language, &argv, &cwd, env.clone())`, `run_startup("init", &init_script, &env, timeout, &cancellation)`, then `run_startup("<Language> core prelude", prelude_core, &env, timeout, &cancellation)` if non-empty.
- `spawn_process` `:168-238`: `Command::new(argv[0])` + args, `current_dir(cwd)`, `.env_clear().envs(&env)`, stdin/stdout/stderr piped, `.kill_on_drop(true)`, unix `pre_exec(|| { libc::setsid(); Ok(()) })`; spawns `read_frames(stdout, frames_tx)` and `drain_stderr(stderr, tail)`; `interrupt_grace = languages::INTERRUPT_ESCALATION` (5s).
- `run_startup` `:240-303`: resets `started_seen`; combined token of caller cancellation + per-startup timer (`combine :661-675`); sleeps `timeout`, sets `deadline_fired`, cancels combined; executes code with `KernelExecuteOptions { run_id: "{id}-{label}", cwd: ".", env, silent: true, store_history: false, cancellation: combined, on_chunk: None, on_display: None }`; computes failure provenance (`deadline = deadline_fired && !external cancelled`, `runner_started = started_seen`), shuts down on error, builds `startup_failure` (`:588-612`) / `startup_error` (`:616-634`).
- `execute(code, options)` `:306-456`: serialized by `execution` mutex; not alive → `EvalError::Kernel("<Lang> kernel is not running{stderr suffix}")`; pre-cancelled → `Ok(cancelled_result(true))` (`:575-583` status Error, cancelled true, no error); `build_payload` `:471-483` serializes JSON `{id: run_id, code, cwd, env, silent, storeHistory: store_history && !silent}`; payload > 8 MiB → `InvalidArguments`; writes payload + `\n` to stdin and flushes under stdin lock. Reads frames loop:
  - on caller cancellation before interrupt sent: `cancelled = true; self.interrupt(); spawn_escalation(pid, done, interrupt_grace)`;
  - select on frames vs cancellation;
  - `None | Closed` → marks alive false and returns `KernelExecuteResult { status: Error, error: Some(KernelError { name: "KernelExited", value: "<Lang> kernel exited unexpectedly{suffix}" }), cancelled: true, timed_out: false, kernel_killed: true }`;
  - `Raw(text)` → `on_chunk(&text)`;
  - `Frame` ignored unless `frame.id == Some(options.run_id)`; kinds:
    - `"started"` sets `started_seen`;
    - `"stdout"|"stderr"` forwards `frame.data` to `on_chunk`;
    - `"display"|"result"` renders `render_display_bundle(frame.bundle)`; forwards text `on_chunk` and outputs `on_display`;
    - `"error"` sets status Error, builds `KernelError { name: ename or "Error", value: evalue or "", traceback }`, emits message via `on_chunk` (traceback joined or `name: value\n`), stores `error`;
    - `"done"` sets done true; status Error if `frame.status == Some("error")` and status Ok; cancelled if `frame.cancelled`; returns result `{status, error, cancelled, timed_out: false, kernel_killed: false}`;
    - other ignored.
- `interrupt` `:485-501`: unix `libc::kill(pid as i32, SIGINT)` if pid > 1. `spawn_escalation` `:677-685`: after grace, if `done` not set, `signal_group(pid, KILL_SIGNAL)`. `signal_group` `:687-696`: uses `pi_shell::process::kill_process_group(group, signal)` only for pid > 1.
- `shutdown` `:503-546`: serialized/idempotent (`shutdown_lock`, `shutdown_confirmed` early return); alive false; graceful stage bounded as one unit by `SHUTDOWN_GRACE` (1s): write `languages::exit_payload` + newline + flush + `stdin.shutdown()`; then child wait within grace; on timeout `signal_group(pid, TERM_SIGNAL)` and wait; if still timeout `child.start_kill()` + `signal_group(pid, KILL_SIGNAL)` + wait; aborts and joins reader/stderr tasks via `abort_and_join` `:651-659`; sets shutdown_confirmed.
- `Drop` `:552-573`: aborts reader/stderr tasks and kills/drops child (child has kill_on_drop true).
- `read_frames` `:698-735`: BufReader `read_until('\n')`; EOF/error breaks; lines > 8 MiB skipped; lossy UTF-8; blank lines skipped; parses `KernelFrame`, else sends `KernelEvent::Raw(text)`; bounded channel send awaits (backpressure, never drops); at end sends `Closed`.
- `drain_stderr` `:737-764`: reads chunks, keeps tail suffix ≤4 KiB truncated on char boundary.
- `build_child_env` `:766-776`: runtime env clone + extra_env overlay + inserts `PYTHONUNBUFFERED=1`, `PYTHONIOENCODING=utf-8`.

### 6.3 `port.rs` — session mode default and start timeout
- Module doc `:1-14`: session mode default (Q4): one kernel per `(interpreter, session, cwd)` retained in `SessionRegistry` until `dispose_session` or `reset`; `ARAGENT_EVAL_SESSION=0/false/no/off` selects per-call mode; interpreter resolved from app-private bundled Python (`PYTHONHOME` / `libaragent_py.so`, never probed via shared shell); missing interpreter → `ErrorCode::NotFound` (eval tool falls back to legacy shell path unless guest isolation forbids).
- `parse_eval_session_env(value)` `:46-53`: returns `false` only for trimmed lowercase `"0" | "false" | "no" | "off"`, otherwise `true` (unset/empty/other = enabled). `eval_session_enabled()` `:58-63`: `LazyLock<bool>` reading `ARAGENT_EVAL_SESSION` once per process. `AndroidEvalKernel::new` `:200-202` uses it; `new_with_mode` `:204-210` takes explicit bool; constructs `tmp_dir = workspace/.aragent-tmp` (`:206`).
- `CellCollector` `:70-167`: cap max(1) (`:83-85`); `push` appends then `trim` drops front to cap on char boundary, sets truncated (`:87-117`); `push_display` pushes into `Collected.displays` (`:99-105`); `text()` `:125-158` joins formatted JSON displays + image dimension notes: with none returns raw streamed text byte-for-byte; with parts trims stdout, inserts blank line and visible display text/image notes; `truncated()` `:160-166`.
- `map_eval_error` `:169-179`: Io NotFound → `ErrorCode::NotFound "bundled python3 unavailable in this build"`; InvalidArguments → InvalidRequest `invalid eval arguments: ...`; other → internal `eval kernel failed: ...`.
- `Sweeper` `:183-187`; `AndroidEvalKernel` fields `:189-196`; `ensure_sweeper` `:222-254`: if session_mode, lazy spawn interval 300s `registry.evict_idle(1800s)`; stop token select; stop_sweeper `:256-273`: cancel, join with 10s timeout then abort; `runtime()` `:275-281`: `self.python` None → NotFound "bundled python3 unavailable in this build"; else `InterpreterRuntime::new(python.clone(), kernel_env(&workspace, &tmp_dir))`.
- `EvalKernelPort::eval_python(request)` `:285-357`:
  - `started = Instant::now()`; `runtime()`; `cwd = if request.cwd empty { workspace } else { request.cwd }`;
  - `token = CancellationToken::new()`, `timed_out = Arc::new(AtomicBool::new(false))`;
  - watcher 1: await `request.cancel` → `token.cancel()`;
  - if `request.timeout_ms > 0`: watcher 2: sleep timeout → `timed_out=true; token.cancel()`;
  - **startup timeout** `:313-321`: `(request.timeout_ms > 0).then(|| Duration::from_millis(timeout_ms).saturating_sub(started.elapsed()).max(1ms))` — remaining caller budget passed as startup cap; outer watcher remains authoritative; if `timeout_ms == 0`, `None` → `Kernel::start` default per-stage `STARTUP_TIMEOUT` 10s.
  - dispatch `session_mode` → `eval_session` else `eval_per_call`; abort both watchers after; error mapping (if not timed_out and cancel set → `ApiError::cancelled()`), then if outcome cancelled return; if !timed_out && cancel set force outcome cancelled with exit_code None; return outcome.
  - `dispose_session(session_id)` `:359-363`: only if session_mode → `registry.dispose_owner(Some(session_id)).await`; `dispose_all` `:365-374`: stop sweeper first, then if session_mode registry dispose_all.
- `eval_per_call` `:377-412`: `KernelSpawn { language: Py, runtime, cwd, staging_dir: tmp_dir, extra_env: HashMap::new() }`; `Kernel::start_with_timeout` if startup_timeout Some else `Kernel::start`; on start error timed_out → timeout_outcome, cancelled → cancelled_outcome, else map_eval_error; `execute_on`; `kernel.shutdown()`.
- `eval_session` `:414-462`: `KernelKey { language: Py, owner: Some(request.session_id), session_id, cwd: normalize_cwd(cwd), interpreter: Some(runtime.program display) }`; `ensure_sweeper`; `registry.acquire(&tmp_dir, key, runtime, HashMap::new(), request.reset, token.clone(), startup_timeout)` returning `(Arc<Kernel>, BusyLease)`; timeout/cancel/error mapping same; `execute_on(..., persistent=true)`.
- `execute_on` `:486-549`: `cell_env` empty; `CellCollector::new(request.max_output_bytes)` shared for chunks and displays; `KernelExecuteOptions { run_id: util::random_token(), cwd, env: &cell_env, silent: false, store_history: true, cancellation: token.clone(), on_chunk, on_display }`; on execute error: timed_out/cancelled outcomes with partial text, else map error; after result: if timed_out → timeout_outcome; if `kernel_killed` and error present push `error.value + "\n"`; if token cancelled → cancelled_outcome; exit_code `Ok => Some(0)`, `Error => Some(1)`; outcome `{output: collector.text(), exit_code, timed_out: false, cancelled: false, truncated, persistent}`. `timeout_outcome` `:464-473` (`persistent` flag, cancelled false, exit_code None); `cancelled_outcome` `:475-484`.
- Engine request/outcome types: `EvalKernelRequest { code, session_id, reset, timeout_ms, cwd, max_output_bytes, cancel }` `ports.rs:1384-1400`; `EvalKernelOutcome { output, exit_code, timed_out, cancelled, truncated, persistent }` `ports.rs:1400-1412`; trait `EvalKernelPort` `ports.rs:1413-1424`.

### 6.4 `session.rs` — retained kernel registry inventory
- `KernelKey { language: EvalLanguage, owner: Option<String>, session_id: String, cwd: PathBuf, interpreter: Option<String> }` `:29-35`; `storage_key` NUL-joined `language\0owner\0session\0cwd\0interpreter` `:38-47`; derived `Debug, Clone, PartialEq, Eq, Hash`.
- `Slot { key, kernel: AsyncMutex<Option<Arc<Kernel>>>, last_used_ms: AtomicU64, busy: AtomicU64 }` `:50-62`; `BusyLease` `:68-93` (new increments busy + stamps; Drop stamps before decrement so eviction cannot pick in gap); `Slot::stamp_now :96-100`, `last_used_ms :102-104`.
- `SessionRegistry { slots: Mutex<HashMap<String, Arc<Slot>>> }` `:109-111`; `new :114-116`; `lease` `:125-145` (lookup/create + busy increment under one lock); `acquire` `:153-182` (returns `(Arc<Kernel>, BusyLease)`; lease spans boot and execution); private `acquire_inner :184-228` (reset destroys existing kernel first; dead kernel replaced and caller retries once at tool layer; busy lease prevents eviction orphaning boot); `dispose_owner(owner: Option<&str>)` `:230-251`; `dispose_all` `:253-268`; `retained_count(owner)` `:270-287`; `evict_idle(idle: Duration) -> usize` `:289-328`; `normalize_cwd(cwd)` `:330-339` (path normalization for key). Tests `keys_separate_cwd_interpreter_and_owner` `:345+`.

### 6.5 `types.rs`, `languages.rs`, `env.rs`, `output.rs`, `util.rs`
- `types.rs`: `EvalLanguage { #[serde(rename="py")] Py }` `:12-15`; token `"py"`/display `"Python"` `:17-25`; `EvalStatusEvent { op, flatten fields }` `:29-44` (`from_bundle` extracts `application/x-omp-status`); `EvalDisplayOutput { Json(Value), Image{data,mime_type}, Markdown{text}, Status(EvalStatusEvent) }` `:48-53`; `KernelFrame` camelCase deserialization `:56-79` fields `{ type→kind, id, data, bundle, ename, evalue, traceback, status, execution_count (executionCount), cancelled }`; `KernelStatus { Ok, Error }` `:82-85`; `KernelError { name, value, traceback }` `:88-92`; `KernelExecuteResult { status, error, cancelled, timed_out, kernel_killed }` `:96-102`; `KernelExecuteOptions<'a> { run_id, cwd, env, silent, store_history, cancellation, on_chunk, on_display }` `:105-119`; `EvalError { Kernel(String), InvalidArguments(String), Io(io::Error) }` `:123-130`.
- `languages.rs`: `PY_RUNNER`/`PY_PRELUDE_CORE` `include_str!` `:17-18`; `STARTUP_TIMEOUT 10s :20`, `SHUTDOWN_GRACE 1s :21`, `INTERRUPT_ESCALATION 5s :22`; `ScriptAssets { runner, prelude_core, extension }` `:25-30`; `assets` returns runner+prelude_core+`"py"` `:32-34`; `startup_timeout` `:36-38`; `temp_root()` `TMPDIR` env or `temp_dir` `:44-46`; `runner_hash` deterministic FNV-1a `:49-56`; `stage_runner(_language, _program, staging_root)` `:62-94`: root `staging_root` or `temp_root`; dir `<root>/omp-py-runner`; path `runner-{hash:016x}.py`; rewrites if existing content differs; unique sibling temp file + rename with cleanup; sync fn (caller uses spawn_blocking); `argv` `[program, "-u", script]` `:97-99`; `init_script` emits JSON-quoted cwd literal + `import os, sys; __omp_cwd=...; os.chdir; sys.path.insert` `:102-109`; `exit_payload` `{"type":"exit"}` `:111-113`; test `core_prelude_defines_endpoint_free_helpers_only` `:119-139` asserts required defs (`display env read write parallel pipeline log phase`) and absence of removed names (`def output`, `def _apply_query`, `def _bridge_call`, `PI_EVAL_LOCAL_ROOTS`).
- `env.rs`: `SECRET_PATTERN` regex `:19-20` (`(?i)API[_-]?KEY|APIKEY|SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIAL|ACCESS[_-]?KEY|PRIVATE[_-]?KEY`); `SHARED_DENY` list `:23-39` (provider keys + PI_* secrets incl `PI_SESSION`, `PI_TOOL_BRIDGE_TOKEN`); `COMMON_ALLOW` `:41-72`; `PY_ALLOW` `:74-75` (`CONDA_PREFIX`, `CONDA_DEFAULT_ENV`, `VIRTUAL_ENV`, `PYTHONHOME`, `PYTHONPATH`); `SECRET_REGEX` LazyLock `:77-78`; `PY_PREFIXES ["LC_","XDG_","PI_"] :85`; `filter_env(env)` `:92-114`: deny wins; PATH or allowlist kept; regex rejects secret-shaped; prefixes admit; `kernel_env(workspace, tmp_dir)` `:121-131`: host env filtered, then pins `HOME=workspace`, `TMPDIR=tmp_dir`; `InterpreterRuntime { program: PathBuf, env: HashMap<String,String>, label: String }` `:136-141`, `new(program, env)` sets label = program display `:144-147`.
- `output.rs`: `MAX_DISPLAY_TEXT_BYTES = 8000` `:17`; `RenderedDisplay { text, outputs }` `:20-23`; `normalize_display_text` `:25-31`; **`fn html_to_markdown(html: &str) -> String` `:33-35`** delegates to private `fn fallback_html_to_markdown(html: &str) -> String` `:39-64` (regex script/style drop `:41`, link rewrite `[text](href)` `:44`, tag strip `:46`, HTML entity unescape `:51-56`, trailing trim/join lines); `render_display_bundle(bundle: &Map<String,Value>) -> RenderedDisplay` `:67-120` (unwrap `data` object if present; status bundle `application/x-omp-status` bypasses normal text; markdown/plain/json/image handling; max text cap; ordering); `format_display_json_for_text` `:122-132` (pretty JSON; char-based cap 8000 with `\n[…Nch elided…]`); `format_display_outputs_for_text` `:134-145` (`display[1]:\n...` chunks); `image_dimensions` `:147-185` (PNG IHDR width/height; JPEG SOF markers); `dimension_note` `:187-191` (`display image N: WxH pixels mime`). `html-to-markdown-rs` is not used here (module doc `:3-7`).
- `util.rs`: `base64_encode` `:8-19`, `base64_decode` `:21-44` (lenient whitespace strip/padding), `random_token` `:46-49`; all delegate to engine wrappers (`encode_base64`/`decode_base64`/`unique_id`) per module doc `:1-6`.

### 6.6 Python assets
**`runner.py` (750 lines)** — module doc `:1-26` protocol: host→wrapper lines `{"id","code","silent"?,"storeHistory"?,"cwd"?,"env"?}` and `{"type":"exit"}`; wrapper→host `started`, `stdout`, `stderr`, `display`, `result`, `error`, `done`; no third-party/IPython; magics not translated.
- fd1 capture `:51-68`: `_FRAME_FD = os.dup(sys.__stdout__.fileno())`; `_RAW_STDOUT = os.fdopen(...)`; `os.pipe()` → `os.dup2(write_fd, sys.__stdout__.fileno())`; failure fallback `_RAW_STDOUT = sys.__stdout__`, `_CAPTURE_READ_FD = None`. `_OUT_LOCK` `:68`.
- Functions/classes inventory (line anchors):
  - `_json_default(o)` `:71-75`; `_emit(frame)` `:78-84` (NDJSON line to `_RAW_STDOUT` flushed under lock).
  - `_StreamProxy(io.TextIOBase)` `:92-155` (`_MAX_BUFFER=8192 :102`, buffers by rid, emits complete lines or ≥8192 buffer as `stdout`/`stderr` frames; if no rid writes `_RAW_STDERR`); `_flush_stream_proxies(rid)` `:158-162`.
  - `_RunnerState` `:170-186` (`execution_count`, `cancel_requested`, `user_ns` initialized with `__name__`, `__doc__`, `__builtins__`, `last_install_marker`, `loop`, `active_executions`, `capture_rid`).
  - `_CURRENT_RID` ContextVar `:189-191`; `_CURRENT_DISPLAYED_MATPLOTLIB_FIGURE_IDS` `:192-197`; `_STATE` `:200`.
  - `_drain_captured_stdout()` `:203-229` (daemon thread reading capture pipe, incremental UTF-8 decoder, emits stdout frames tied to `_STATE.capture_rid`, else raw stderr); `_start_capture_drain` `:232-238`.
  - Display: `_REPR_MIMES` table `:246-254` (`_repr_html_`→text/html, markdown, svg+xml, png, jpeg, json, latex); `_is_matplotlib_figure` `:257-266`; `_matplotlib_figure_png` `:269-286`; `_coerce_image_bytes` `:289-294`; `_mime_bundle` `:297-342` (`_repr_mimebundle_` first, `_repr_*_`, always `text/plain`); `_emit_display` `:345-349`; `__omp_display(value, raw=False, kind="display")` `:352-361`; `_flush_matplotlib_figures` `:369-389` (closes/emits open figures not already displayed); `MPLBACKEND` default `Agg` `:394`.
  - Builtins: `_install_builtins(ns)` `:402-406` installs `display`, `__omp_display`, `__omp_current_run_id__`; called at import `:408`.
  - Compile/exec: `_TLA_FLAG` `:416`; `async def _run_compiled_async(code, ns, *, want_value)` `:420-433`; `_compile_source(source)` `:436-450` (splits last `ast.Expr` into eval expression for rich display; compiles with top-level await flag); `async def _exec_source_async(source, ns)` `:454-466`.
  - Signals: `_install_idle_sigint` `:474-479` (SIG_IGN); `_install_exec_sigint` `:482-486`; `_begin_exec_sigint` `:489-491`; `_end_exec_sigint` `:494-498`.
  - Runtime env: `_MANAGED_ENV_KEYS = ("PI_SESSION_FILE", "PI_ARTIFACTS_DIR")` `:501-504`; `_apply_request_runtime(req)` `:507-525` (chdir + sys.path insert for `cwd`; applies/removes managed env keys only when present).
  - Parent watchdog: `_start_parent_watchdog` `:527-555` (POSIX only, polls `os.getppid` every 10s and `os._exit(0)` when reparented).
  - Request loop: `async def _handle_request_async(req)` `:562-640` (sets rid/context/run_id/execution_count, emits `started`, validates runtime, emits done on setup errors, `_begin_exec_sigint`, `_exec_source_async`, maps `KeyboardInterrupt`→cancelled/error error frame, SystemExit/BaseException→error, drains matplotlib, flushes stream proxies, emits `done` with `status`, `executionCount`, `cancelled`; finally clears capture_rid/flushes/resets contextvars); `_emit_error(rid, exc)` `:643-667` (SyntaxError in `<cell>` formats caret only; otherwise strips leading runner frames, emits `error` frame); `_read_stdin(loop, queue, stdin)` `:675-694` (blocking reader thread over `stdin` lines, strips blank, parses JSON; invalid JSON emits ProtocolError frame with id ""; pushes `{"type":"exit"}` on EOF); `async def _main_async()` `:697-743` (sets sys.stdout/stderr to `_StreamProxy`, idle SIGINT, watchdog, capture drain, starts reader thread, creates task per request over asyncio queue, on exit cancels tasks); `main()` `:745-746` `asyncio.run(_main_async())`.
- **Magic status:** no magic translation surface; module doc explicitly says `%magic` lines are ordinary Python syntax errors (`runner.py:21-25`); `grep` for magic/IPython finds only those doc lines and test expectations. `test_transform_cell.py:27-45` asserts no `transform_cell`, `__omp_magic`, `__omp_magic_cell`, `__omp_shell`; `_compile_source("%time x = 1")` and `_compile_source("!echo hi")` must raise SyntaxError; `:48-52` modulo expressions/strings compile; test is pure-Python (not wired into cargo).

**`prelude_core.py` (274 lines)** — loaded once into runner namespace inside `if "__omp_prelude_loaded__" not in globals():` (`:8-10`); endpoint-free helpers only; no host tool bridge; `scheme://` rejected by `_resolve_omp_path` (`:3-7`, `:114-122`). Live definitions (line anchors):
- `_omp_display = __omp_display` `:17`; `_PRESENTABLE_REPRS` tuple `:19-28`;
- `display(value)` `:30-42` (for presentable reprs calls `_omp_display`; for dict/list/tuple builds `application/json` + `text/plain` bundle raw; else `_omp_display`);
- `_emit_status(op, **data)` `:44-46` (emits `application/x-omp-status` bundle);
- `env(key=None, value=None)` `:48-60` (list env keys sorted + count; get; set) emits status;
- `_OMP_INTERNAL_URL_RE` `:62`; `_ascii_digits` `:66-67`; `_split_read_selector(path)` `:69-112` (inline `path:N`, `N-M`, `N-`, `-N`; 1-based validation errors); `_resolve_omp_path(path)` `:114-122` (Path for plain; rejects any `scheme://`);
- `read(path, offset=None, limit=None)` `:124-189` (validation of ints/offset semantics, inline selector merge rules, bytes decode UTF-8, split only on `\n`, beyond-EOF messages, tail/range slicing, status event with path/chars/preview 500 chars);
- `write(path, content)` `:191-197` (creates parents, writes UTF-8, status event);
- `class _AwaitableList(list)` `:201-206` (`__await__` returns self); `_pool_map(items, fn)` `:209-237` (ThreadPoolExecutor workers=len(items), contextvars copy, order-preserving, raises lowest-index exception); `parallel(thunks)` `:239-249` (callable validation, barrier, raises lowest-index); `pipeline(items, *stages)` `:251-263` (barrier per stage, returns `_AwaitableList`); `log(message)` `:265-268` (status log); `phase(title)` `:270-274` (sets `__omp_current_phase__` + status phase).
- Removed/dead surfaces verified absent by `languages.rs:134-138` test: `output`, `_apply_query`, `_bridge_call`, `PI_EVAL_LOCAL_ROOTS`.

**`prelude_bridge.py` status:** **DELETED / absent.** Deleted in commit `820e74e0` (`feat(android): DuckDuckGo fallback, Q3 pending gate, store fast paths, pure-Python eval kernel`), stat shows `crates/aragent-android/src/eval_kernel/runners/prelude_bridge.py | 102 -`. `git ls-files` count 0; filesystem path does not exist. Only a stale ignored `__pycache__/prelude_bridge.cpython-314.pyc` remains on disk (ignored via `.gitignore:13`). `languages.rs` has only `PY_RUNNER`/`PY_PRELUDE_CORE` (`:17-18`).

---

## 7. `router.rs` + `router/{tls,sse}` — `ModelGateway` + HTTP/SSE

### 7.1 Config and gateway struct
- `RouterConfig { base_url: String, api_key: String }` `router.rs:27-30`; custom `Debug` redacts key `:32-39`; `new(base_url, api_key)` `:42-54`: trims base_url and trailing `/`, rejects empty/control-char key, trims key, calls `validate_loopback_base_url`.
- `validate_loopback_base_url` `:56-84`: parse URL; only `http`/`https`; no query/fragment/username/password; path must be `/` or empty; host must be `localhost` (case-insensitive) or loopback IP (`IpAddr::is_loopback`, IPv6 brackets stripped). Used again in `RouterModelGateway::new` `:153`.
- `RouterModelGateway` `:110-132`: fields `config`, `client: reqwest::Client`, `image_cache: RwLock<HashMap<String,(bool,Instant)>>`, `model_windows: RwLock<HashMap<String,(u64,Instant)>>`, `decoded_attachments: RwLock<HashMap<AttachmentCacheKey,(Arc<str>,Arc<[u8]>,Instant)>>`.
- `new` `:152-165`: `tls::loopback_client_builder().connect_timeout(CONNECT_TIMEOUT /*10s*/).build()` (no proxy/no redirects; §7.3); error `HTTP client build failed: ...`.
- Caches: `MODEL_CACHE_TTL 300s :99`; `MODEL_CACHE_MAX_ENTRIES 1024 :103`; `DECODED_ATTACHMENT_MAX_ENTRIES 16 :108`; `insert_bounded` refuses new key past bound `:1270-1278`; image/window expiry pruning `:1260-1267`; decoded attachment cache `:1199-1257` keyed by bounded sample `(len, head [u8;32], tail [u8;32])` (`ATTACHMENT_KEY_SAMPLE=32 :1206`), hit verified by full base64 equality (`:1236`), failures not cached, expired pruned + oldest evicted `:1244-1253`. `decode_attachment_cached` `:1227-1257`.
- Timeouts/limits constants `:627-644`: `MAX_MODELS_BYTES 4 MiB`, `MAX_SSE_RESPONSE_BYTES 64 MiB` (`:633`, doc says framing overhead previously caused false positives at 4 MiB), `MAX_ERROR_MESSAGE_CHARS 500`, `MAX_ERROR_DETAIL_CHARS 500`, `MAX_ERROR_BODY_BYTES 16 KiB`, `CONNECT_TIMEOUT 10s`, `LIST_MODELS_TIMEOUT 30s`, `RESPONSE_HEADER_TIMEOUT 30s`, `STREAM_IDLE_TIMEOUT 60s`, `POST_FINISH_GRACE 2500ms`, `ERROR_BODY_TIMEOUT 2s`.

### 7.2 `ModelGateway` impl and streaming flow
`impl ModelGateway for RouterModelGateway` `:589-625`:
- `list_models()` `:590-597`: timeout `LIST_MODELS_TIMEOUT` on `list_models_inner`, redacts errors, `record_models(&models)`, returns.
- `known_model_windows()` `:599-612`: reads model_windows keeping entries younger than `MODEL_CACHE_TTL`, returns id→window map (for engine auto-compaction before models.list).
- `stream(request, cancel, on_delta)` `:614-624`: `stream_inner(...).map_err(redact_error)`.
- `list_models_inner` `:876-902`: `GET /v1/models` via `request()` (adds `Authorization: Bearer <key>` header, `:171-180`); non-success → `response_error`; content-length/streaming body bounded by `MAX_MODELS_BYTES`; `parse_models(&body)`.
- **`stream_inner` `:232-298`**: warm-up `warm_model_windows(model, &cancel)` (best-effort models fetch when window/image unknown, outcome `ModelsFetch { Known, Fetched(Vec<ModelInfo>), Failed }` `:139-149`; `warm_model_windows :393-400`; `fetch_and_record_models :361-380` single fetch pass shared with image gate, races cancel with timeout, failed/cancelled caches nothing, records `model->false` image knowledge if absent from successful list); `resolve_supports_images_after_warm(&request, cancel, &warm)` `:432-462` (only when any message attachment `is_image()`; cached resolution; successful fetched list reused; failed = fail-closed false, no cache; known may fetch once); `chat_request_body(&request, supports_images, &self.decoded_attachments)`; `POST /v1/chat/completions` with `Content-Type: application/json` body; `send_cancellable` (`:182-210`: pre-cancel, `select` headers within 30s vs cancel; non-2xx → `response_error`).
  - Response dispatch by `content-type`: contains `json` → collect bounded body (`guarded_body_stream` + `collect_body`) → `consume_non_stream_body` (`:473-510`: cancel check; `parse_completion_json`; `StreamAccumulator::push`+finish; errors attach usage snapshot and non-stream body redaction); contains `text/event-stream` → `sse_stream(guarded_body_stream(...))` → `consume_stream_chunks` (`:464-471` → `consume_stream_chunks_with_grace` `:512-570`); unknown content-type → peek until first non-whitespace byte (`:269-297`): empty/open `{`/`[` treat as JSON body; otherwise prepend prefix into `sse_stream`.
  - `consume_stream_chunks_with_grace(chunks, cancel, on_delta, grace)`: loops; pre-cancel returns error with usage attached; once `accumulator.finish_reason_seen()` switches to `select` biased cancel / sleep(grace) sets `terminal=true` and breaks (synthetic terminal so a complete answer is not lost on idle hosts) / next chunk; cancel during grace returns cancelled with usage; pushes chunks attaching usage to errors; `is_done` sets terminal true and breaks; without terminal → Protocol `router stream ended without a terminal event` with usage; then `accumulator.finish()`.
  - `guarded_body_stream(stream, cancel)` `:657-707`: unfold state `(stream, cancel, received)`; pre-cancel error; each poll races `timeout(STREAM_IDLE_TIMEOUT, stream.next())` (timeout → `ErrorCode::Timeout "router stream timed out waiting for data"`) vs cancellation (`Cancelled`); received total > `MAX_SSE_RESPONSE_BYTES` → Protocol `router response is too large`; reqwest errors mapped `request_error("router stream failed", err)` (request_error timeout vs network `:646-653`).
  - `response_error` `:212-226`: captures **Retry-After before body read**, reads bounded error body (`read_error_body` `:712-758`: content-length guard, streaming cap 16 KiB, 2s timeout, cancel-aware; too large/timeout/fail → None), sanitizes detail (`sanitize_error_detail` `:763-785`: lossy UTF-8, redact key, collapse control/whitespace, cap 500 chars), returns `status_error_with_detail`; status mapping `status_error` `:1088-1100`: 401|403 AuthRejected, 404 NotFound, 408|504 Timeout, 409 Conflict, 429 RateLimited, other 4xx InvalidRequest, 5xx Unavailable, else Protocol; message `router returned HTTP {code}`; `retry_after_ms` attached `:1156`.
  - Redaction helpers `:790-873`: `redact_text(secret, text)` replaces secret with `[redacted]` (shared with web_search), `truncate_error_message` 500 chars, `redact_value` recursively, `sanitize_error_body_detail` normalizes `details.body` after redaction, `non_stream_error` attaches bounded sanitized body snippet to details then redact; `redact_error` redacts message before truncation and recursively redacts details (`:822-835`).

### 7.3 `parse_models` `/v1/models` normalization and thinking mapping
`parse_models(body)` `:905-1086`: tolerant per-entry parse; root must be object with `data` array or bare array else Protocol `invalid router model list JSON`.
- Helpers: `positive` accepts numbers/strings/floats finite integer ≥0, requires >0 (`:911-939`); `text` `:940-942`; `nested` `:943-945`; `flag` bool or `"true"`/`"false"` case-insensitive trim, other `None` (`:946-956`); `modalities` accepts array of strings or comma-separated string, drops empties, empties → None (`:957-973`); `rate` number or numeric string finite ≥0 (`:974-981`); `rate_of` key chain `:982-984`; `parse_cost` maps OMP shape `{input,output,cacheRead,cacheWrite}` and OpenRouter `{prompt,completion,...}` alias keys `cache_read`/`cacheRead`/`cache_read_tokens` and `cache_write`/`cacheWrite`/`cache_write_tokens`, returns None if all absent (`:989-1005`).
- Per entry: id required string; `context_window` first positive of `context_window`, paired min(`context_length`, `max_context_length`), `max_model_len`, `max_context_length`, `contextWindow`, `max_input_tokens`, `limit.context`, `model_info.max_input_tokens`; `max_output_tokens` from `max_output_tokens`, `max_tokens`, `max_completion_tokens`, `limit.output`, capped by context window; `display_name` `display_name` else `name`; `owned_by`; **`reasoning`** at `:1051-1053`:
  ```rust
  let reasoning = flag(get("reasoning"))
      .or_else(|| flag(nested(capabilities, "reasoning")))
      .or_else(|| get("thinking").filter(|v| v.is_object()).map(|_| true));
  ```
  **Thinking off→none mapping status:** any object-valued `thinking` field maps to `Some(true)` solely by being an object; there is **no** inspection of `thinking.type`/`enabled`/`"disabled"`/`"off"` anywhere in `router.rs` (grep for `"disabled"`/`"off"` only finds eval env parsing at `eval_kernel/port.rs:51`); `flag()` maps string `"false"` to `Some(false)` and unknown `"yes"` to `None` (`:946-956`, test `:1530-1571`: model `d` with `reasoning:"yes"` → `None`; model `e` with `thinking:{levels:[...]}` → `Some(true)`). So an upstream `{thinking:{type:"off"}}` would currently yield `Some(true)`, not `None`/`Some(false)` — **no off→none mapping implemented** (verified by source/grep).
  - `input`: `input`/`input_modalities`/`supportedInputModalities`/`modalities`/`capabilities.input`; if still None and `capabilities.vision == Some(true)` → `Some(["image"])` (`:1054-1061`); `cost` from `cost` else `pricing` (`:1062`); `ModelInfo { id, context_window, max_output_tokens, display_name, owned_by, reasoning, input, cost }` (`:1063-1072`; struct engine `domain.rs:1307-1339`, `supports_images()` `:1343-1349`).
  - Dedupe by id keeping **last** occurrence, preserving order of remaining (`:1075-1085`).
- `ModelInfo`/`ModelCost` field definitions: `domain.rs:1307-1339`, `:1359-1370`.

### 7.4 Usage normalization (`router/sse/usage.rs`)
- `ModelUsage` engine fields `domain.rs:1423-1474`: `input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `ttft_ms`, `duration_ms`, `cost`, `premium_requests` (all Option, serde skip if none); `has_token_counts` `:1471-1474`.
- `parse_usage(value)` `usage.rs:105-311`: returns `ModelUsage` only if `has_usage` true (`:61-72`,`:310`); doc/comments detail normalization into disjoint counters:
  - `prompt_tokens` first-positive across `prompt_tokens` and Gemini `promptTokenCount` with presence fallback (`:121-127`).
  - `cache_read_tokens` first-positive across `cached_tokens`, `prompt_cache_hit_tokens`, `prompt_tokens_details.cached_tokens`, `input_tokens_details.cached_tokens`, `cachedContentTokenCount`, `cache_read_input_tokens`, `cache_read_tokens`, `cache_read`, `cacheRead`, falling back to first present (`:132-148`).
  - `cache_write_tokens`: detail candidates `prompt_tokens_details`/`input_tokens_details` × `cache_write_tokens`/`cache_creation_tokens` first-positive (`:154-165`); top-level candidates `cache_creation_input_tokens`, `cache_write_tokens`, `cache_creation` (`:166-170`); DeepSeek detection `hit_any && prompt_cache_miss_tokens>0 && explicit_write.is_none()` (`:171-194`); exclusive-prompt detection (`:206-211`); write selection: exclusive → explicit; DeepSeek style → None; else first-positive of detail/top-level/miss fallback (`:212-236`).
  - `input_tokens`: exclusive prompt kept as-is; DeepSeek style subtracts cache_read only; generic subtracts cache_read+cache_write; if no prompt, `input_tokens` from Anthropic/Responses shape, subtracting cache counters only when `input_tokens_details` carries counted fields (`:254-275`).
  - `output_tokens` first-positive across `completion_tokens`, `output_tokens`, `candidatesTokenCount` (`:276-285`).
  - `reasoning_tokens` first-positive across `completion_tokens_details.reasoning_tokens`, `output_tokens_details.reasoning_tokens`, `reasoning_tokens` (`:288-304`).
  - `cost` `:97-103` (`usage.cost` number or `cost.total` number finite ≥0); `premium_requests` from `premium_requests`/`premiumRequests` (`:308`).
- `merge_usage` `accumulator.rs:136-178` merges split usage frames per field, latest values win; `attach_usage_to_error` `usage.rs:75-95` attaches usage snapshot into error details (used by router stream/non-stream error paths); `is_benign_empty_stop` `usage.rs:317+` (done with no finish reason or finish reason stop/end) used by `StreamAccumulator::finish` accumulator.rs:515+.

### 7.5 Request body and `TOOLS_JSON` cache
- **`TOOLS_JSON`**: `static TOOLS_JSON: LazyLock<String> = LazyLock::new(|| serialize_tools(tool_definitions()));` `router.rs:1166`; doc `:1160-1165`: `tool_definitions()` returns `&'static` slice so bytes never change and need no fingerprint/invalidation; built once on first use; no generation counter or explicit invalidation (static tool catalog).
- `serialize_tools(tools: &[ToolDefinition]) -> String` `:1172-1187`: JSON array of `{type:"function", function:{name,description,parameters}}`.
- `chat_request_body(request, supports_images, decode_cache) -> Result<String>` `:1280-1344`: rejects empty model; builds `messages` via `wire_message`; serializes head object in insertion order `model, stream:true, stream_options:{include_usage:true}, messages`; if `!request.tools.is_empty()`: identity guard `std::ptr::eq(&*request.tools, tool_definitions())` uses `Cow::Borrowed(TOOLS_JSON)` else `serialize_tools(&request.tools)`; splices `,"tools":<json>,"tool_choice":"auto"` before closing `}`; then appends optional `,"reasoning_effort":"<json string>"` if `request.thinking_level` Some and `,"max_completion_tokens":N` if `request.max_output_tokens` Some, preserving exact prior bytes when absent (tests `:1597-1791`). `wire_message` `:1346-1391`: role mapping; content via `wire_content`; assistant `reasoning` non-empty → `reasoning_content`; assistant tool_calls array `{id,type:"function",function:{name,arguments: json string}}`; tool message `tool_call_id`. `wire_content` `:1399-1451`: no attachments → plain string byte-identical; images when `supports_images` → `image_url` data URI part else named placeholder `[Image #N attached: name]`; non-image attachments decoded through cache → fenced `<file name=... mime=...>` text part; decode fail placeholder `[File #N could not be decoded]`.

### 7.6 Retry-After
`parse_retry_after_ms(headers)` `:1106-1132`: reads `RETRY-AFTER` header; empty → None; integer seconds → `*1000` checked; fractional f64 finite ≥0 → `(seconds*1000).round() as u64`; else HTTP-date via `parse_http_date_epoch_secs` (`httpdate::parse_http_date`, `:1139-1145`) minus now seconds `checked_sub` `checked_mul(1000)`; past dates/garbage → None. Attached to `ApiError.retry_after_ms` by `status_error_with_detail` `:1147-1157`; tests `:2092-2118`, status class test `:2076-2089`. Only HTTP response path sets it; embedded SSE error `embedded_retry_after_ms` lives in `sse/framing.rs:162`.

### 7.7 TLS client config (`router/tls.rs:1-91`)
- Module doc `:1-10`: rustls + ring, Mozilla `webpki-roots` trust anchors, preserving name constraints (TUBITAK .tr), strict cert/hostname verification on Android/Termux/bionic and headless Unix without JVM/JNI.
- `PROVIDER_INSTALLED: LazyLock<()>` `:14-16` calls `rustls::crypto::ring::default_provider().install_default()`; `ensure_crypto_provider()` `:21-23`.
- `SHARED_TLS_CONFIG: LazyLock<rustls::ClientConfig>` `:25-38`: ensures provider; `RootCertStore::empty()` + `extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())`; `ClientConfig::builder_with_provider(Arc::new(ring::default_provider())).with_safe_default_protocol_versions().with_root_certificates(root_store).with_no_client_auth()`; `alpn_protocols = vec![b"http/1.1"]`.
- `shared_rustls_config() -> rustls::ClientConfig` `:43-45` clone.
- `http_client_builder() -> reqwest::ClientBuilder` `:53-56`: `ensure_crypto_provider(); reqwest::Client::builder().use_preconfigured_tls(shared_rustls_config())`.
- `loopback_client_builder()` `:62-66`: `http_client_builder().no_proxy().redirect(Policy::none())`.
- Tests `:68-91`: TUBITAK anchor name constraints contain `.tr`; ALPN HTTP/1.1 only; client build ok.
- Root deps: `rustls = "0.23"` features `["ring","std","logging","tls12"]` (no default) at `Cargo.toml:306`; `reqwest = "0.13"` features `["json","stream","gzip","rustls-no-provider","form"]` at `:302` (comment `:303-305` explains aws-lc-rs breakage); `webpki-roots = "1.0.11"` `:380`; `httpdate = "1.0.4"` `:260`.

### 7.8 SSE framing parser structure (`router/sse.rs`, `sse/{framing,accumulator,usage}.rs`)
- `sse.rs`: `MAX_SSE_LINE_BYTES = 4 MiB :17`; `MAX_SSE_ACCUMULATED_BYTES = 4 MiB :20`; `StreamChunk { content, reasoning, refusal, tool_call_deltas: Vec<ToolCallDelta>, usage, is_done, stop_reason, finish_reason, error_message, embedded_error }` `:24-42`; `ToolCallDelta` `:44-63`; `StopReason` `:65-71`; `ChunkStream = Pin<Box<dyn Stream<Item=Result<StreamChunk>> + Send>>` `:73`; submodules `accumulator`, `framing`, `usage` `:75-77`; top-level tests `:86-1571` (parse ignores comments/non-data/unknown/malformed; choices/content/tool calls; finish reason mapping; usage aliases; completion JSON; embedded errors map retryable codes; deep-merge object arguments; cumulative reasoning replaces).
- `framing.rs` functions: `empty_chunk(is_done)` `:18-30`; `nonempty_string` `:33-39`; `first_reasoning_text` `:41-50`; `extract_content` `:52-73` (string or array variants); `extract_refusal` `:75-86`; `arguments_fragment` `:88-94` (string or object); `describe_error_object`/`describe_error` `:96-138`; `with_json_body_detail` `:140-160`; `embedded_retry_after_ms` `:162-185`; `embedded_error_code` `:187-228` (factor/type mapping to retryable codes); `embedded_error` `:230-249`; `primary_choice` `:251-268`; `parse_tool_call_deltas` `:270-327`; `ParsedMessageFields`/`parse_message_fields`/`parse_choice` `:329-406`; `map_openai_finish_reason` `:408-436`; `parse_sse_data` `:438-503`; `parse_sse_line` `:505-516` (strip `data:` prefix, parse payload); `parse_completion_json` `:518-573` (empty/invalid/non-object errors, embedded errors, choices required, usage from top or choice, one terminal chunk); `line_looks_like_json` `:555+`; `sse_stream<S,B>` `:575-1014`: `futures::stream::unfold` state machine over byte buffer with: `buf`, `start`, `pending: VecDeque<StreamChunk>`, `done`, terminal fields, `seen_line`, `json_mode` (first meaningful byte `{`/`[` accumulates body then `parse_completion_json`; doc `:79-80`), reusable `event_data` + `event_started` (multi `data:` lines joined with `\n` and dispatched at blank line), first-line/line-buffer cap `MAX_SSE_LINE_BYTES`, total cap `MAX_SSE_ACCUMULATED_BYTES`, `data_value_range` `:653` (single optional leading space stripped as framing), `push_event_data` `:663`, `dispatch_event` `:674`, `record_terminal` `:610`, `terminal_chunk` `:627`, `LineAction/TailAction` enums `:689-711`; non-SSE fallback attaches bounded raw body detail; EOF without `[DONE]` synthesizes terminal when finish reason seen.
- `accumulator.rs`: `ToolCallAccumulator` `:18-36`; `id_compatible` `:38-46`; `complete_tool_call` `:48-59`; `merge_argument_objects` deep merge `:61-82`; `slot_accepts_id` `:84-99`; `merge_identity` `:101-120`; `safe_reason_detail` `:122-134`; `merge_usage` `:136-177`; `StreamAccumulator` fields `:179-191` (`text`, `reasoning`, `usage`, `tool_calls`, `last_slot`, `had_reasoning`, `had_refusal`, `finish_reason`, `done_seen`, `accumulated`); `add_accumulated` `:193-199` enforces `MAX_SSE_ACCUMULATED_BYTES`; `new_slot` `:201-209`; `resolve_tool_slot` `:211-322` (indexed/interleaved/fragmented ids/names); `push_tool_delta` `:324-373` (returns `(slot, arg fragment bytes)`); `finish_reason_seen` `:375-377`; `usage_snapshot` `:379-381`; `push(chunk, on_delta)` `:393-513` (applies content/reasoning/refusal/tool/usage then live delta emission, then deferred errors; finish_reason error/insufficient_system_resource → Unavailable; accumulates bytes; emits deltas); `finish()` `:515-...` validates tool call id/name, duplicate ids, merges object args or parses string args, truncated length/max_tokens tolerates invalid args as empty object, argument object requirement, ordering by `(stream_index.unwrap_or(fallback_index), ordinal)` else `(1, ordinal)`, duplicate tool_call ids error, benign empty stop finalize, `ModelResponse { text, tool_calls, reasoning, usage, finish_reason }`.
- `usage.rs` inventory covered §7.4: `integral_count :11`, `usage_count :34`, `usage_count_any :38`, `usage_count_first_positive :46`, `nested_usage_count :54`, `has_usage :61`, `attach_usage_to_error :75`, `usage_cost :97`, `parse_usage :105`, `is_benign_empty_stop :317`.

---

## 8. `web_search.rs` — `GatewayWebSearch` (`WebSearchPort`)

### 8.1 Provider chain (current state)
Module doc `web_search.rs:1-20`: primary `POST {base}/v1/search` with `{query, max_results, time_range?}` and Bearer key; endpoint/key from host construction only; maps unified `{results[], answer, errors[]}` envelope to LLM text; fallback (Q2): if loopback gateway does not serve search (404, 5xx, or connection-level failure), retry same query against keyless DuckDuckGo HTML endpoint; auth rejections, rate limits, timeouts, cancellation stay honest errors and never fall back.
- `GatewayWebSearch` fields `:41-47`: `base_url`, `api_key`, `client` (loopback, `tls::loopback_client_builder()`), `ddg_client` (`tls::http_client_builder().no_proxy()`, no redirect policy override), `ddg_base_url` default `https://html.duckduckgo.com/html/` (`DUCKDUCKGO_HTML_URL :37`).
- `new(base_url, api_key)` `:50-121`: trims, strips trailing `/v1` suffix then trailing `/`; rejects empty; parses `{base}/v1/search`; requires `http`/`https`; no credentials/query/fragment; host must be localhost or loopback IP; requires final path `/v1/search`; trims key and rejects control characters; if key non-empty validates `Bearer <key>` header value; builds clients with errors redacted via `crate::router::redact_text`; `ddg_base_url` initialized to constant.
- `endpoint()` `:123-125` → `{base}/v1/search`; `redact(text)` `:127-129` → router `redact_text`.
- `search(request, cancel)` `:134-197`:
  - payload `{query, max_results: request.limit}` + optional `time_range` if `request.recency` trimmed non-empty (`:135-141`);
  - request POST endpoint, `Accept: application/json`, `.timeout(REQUEST_TIMEOUT /*60s*/)` (does not handle proxy etc), JSON body, Authorization Bearer only if key non-empty (`:142-152`);
  - exchange future: send + read status + `read_bounded_body(response, &api_key, "search gateway")`; raced with cancel and 60s timeout (`:153-172`);
  - **fallback decision `:173-189`**:
    - transport/timeout/cancel error: `should_fallback_error(&error)` → only `ErrorCode::Network` (`:308-310`); Network → DDG; Timeout/AuthRejected/RateLimited/Cancelled/other → return error;
    - non-success status: `should_fallback_status(status)` → `status == 404 || status.is_server_error()` (5xx) (`:302-304`); 404/5xx → DDG; 401/403/408/429/other → `status_error`;
  - success: parse JSON (failure → internal `search gateway response was not valid JSON: ...` redacted) → `map_and_format(&payload, request.limit, &self.api_key)`.
- `transport_error` `:200-208`: timeout → `ErrorCode::Timeout "web search timed out after 60s"`, else `Network` redacted `web search request failed: ...`.
- `status_error` `:210-235`: detail labels 401 unauthorized, 403 forbidden, 404 search endpoint not found at this gateway, 408 request timeout, 429 rate limited, else HTTP code; code map 401|403 AuthRejected, 404 Unavailable, 408 Timeout, 429 RateLimited, else Network; message includes sanitized body snippet (`sanitize_error_detail(body, key)`), redacted.
- `duckduckgo_search` `:239-281`: parse ddg base URL; query pairs `q=<query>` + optional `df=<d|w|m|y>` via `duckduckgo_time_range` (`:314-327`: day/d/24h→`d`, week/w→`w`, month/m→`m`, year/y→`y`, else None); GET with `Accept: text/html`, `USER_AGENT = DUCKDUCKGO_USER_AGENT` (`:38-39` Chrome/126 Mobile UA); timeout 60s; raced with cancel/timeout; **no Authorization header / key**; `read_bounded_body` (label `DuckDuckGo search`); non-success → `duckduckgo_status_error` (`:283-297`: code 408 Timeout, 429 RateLimited, 5xx Unavailable, else Network; message `DuckDuckGo search: HTTP ...` + sanitized snippet); success → `parse_duckduckgo_html(&body, request.limit)`.
- `parse_duckduckgo_html` `:356-414`: scans `result__a` anchors; `extract_href` `:416-427`; `decode_duckduckgo_href` `:431-452` (unwraps `//duckduckgo.com/l/?uddg=...`, percent-decodes, only `http`/`https` with host survive); `percent_decode` `:454-484`; `decode_html_entities` `:486-532`; `clean_html_text` `:534-549`; tracks next `result__snippet` without stealing from following result; caps at `limit.max(1)`; no results → Unavailable `DuckDuckGo search returned no renderable results`.
- `format_sources` `:337-350`: numbered blocks `[i] title\n    url` + if snippet `\n    <snippet>` truncated to 240 chars (`SNIPPET_MAX_CHARS :36`), joined by newline.
- `map_and_format(payload, limit, api_key)` `:651-744`: `results` absent/null → empty; non-array → internal error; each result requires non-empty string `url`; `title` fallback url; snippet from `snippet` or `content` string or `content.text`; cap at `limit`; answer via `gateway_answer` (`:620-649`: string, array of strings/`{text}` objects joined newline, object `.text`); if no answer && no sources: first `errors` entry string/`{message}` sanitized → `Unavailable "search gateway: {detail}"`, else `Unavailable "search gateway returned no renderable search content"`; else parts: answer if any, if sources: optional `\n## Sources\n{n} sources` header when answer exists, then formatted sources; joined by `\n`.
- `sanitize_error_detail` `:588-609`: redacts key (`redact_text`), collapses controls/whitespace, truncates to 500 chars (`MAX_ERROR_BODY_CHARS :35`), None if empty. `read_bounded_body` `:551-586`: content-length check `MAX_RESPONSE_BYTES = 4 MiB :34`, streaming cap, cancel-aware? (function shows bounded read; callers race? uses `.bytes_stream()` with cap; cite lines 551-586).
- caps summary: `REQUEST_TIMEOUT 60s :33`, `MAX_RESPONSE_BYTES 4 MiB :34`, `MAX_ERROR_BODY_CHARS 500 :35`, `SNIPPET_MAX_CHARS 240 :36`.
- details emitted: gateway request fields `{query, max_results, time_range?}`; response text answer + `## Sources` + numbered blocks with URL/snippet; DDG output same source block format with no answer; errors redacted with `[redacted]`.
- Tests `:746-928`: envelope mapping, empty envelope unavailable/errors scrubbed, URL normalization strips `/v1`, sanitize cap/redaction, DDG fixture parser redirect unwrap/entity decode/limit/cap, no snippet stealing, fallback decision statuses/errors (only 404/5xx and Network), time range mapping, **live loopback fallback test** `gateway_connection_refused_falls_back_to_duckduckgo` `:874+` asserting `q=rust` in DDG request and API key absent.

---

## 9. `approval.rs` + `ask.rs` — pending gate, background semantics, event sink policy

### 9.1 `PendingGate<T>` — single generic gate (unified, not two queue implementations)
`approval.rs:57-60` defines `pub(crate) struct PendingGate<T> { pending: Mutex<HashMap<String, PendingEntry<T>>>, foreground: AtomicBool, max_pending: usize, sink: Arc<dyn EventSink> }`. `ApprovalQueue` wraps `PendingGate<bool>` (`:193-195`, max `MAX_PENDING_APPROVALS = 4` `:19`, constructor `:199-201`). `AskQueue` wraps `PendingGate<AskOutcome>` (`ask.rs:20-22`, max `MAX_PENDING_ASKS = 1` `:18`, constructor `:26-28`). One generic implementation is shared by both adapters; the **queues** are separate instances with different `T` and caps.
- `GateWait<T> { Answered(T), Closed, Cancelled }` `approval.rs:24-28`.
- `PendingEntry<T> { sender: oneshot::Sender<T>, prompt: Option<AgentEvent> }` `:49-54` (prompt retained after emission for foreground re-emit).
- `new(sink, max_pending)` `:65-72` (foreground starts `false`).
- **`register(id_prefix, make_event) -> Option<(String, oneshot::Receiver<T>)>`** `:85-112`: `unique_id(id_prefix)`, oneshot channel, builds event once; under single pending lock: if `pending.len() >= max_pending` → `None`; reads `foreground` atomic, inserts entry (sender + event clone); releases lock; if foreground emits event outside lock (process may have answered/removed in between; documented stale-prompt class `:42-48`).
- **`wait(request_id, receiver, cancel) -> GateWait<T>`** `:114-134`: `tokio::select!` receiver (`Ok`→Answered, `Err`→Closed) vs `wait_cancelled(&mut cancel)` (Cancelled); then `remove_pending(request_id)`; returns outcome.
- **`respond(request_id, value, not_found_message) -> Result<()>`** `:136-156`: removes entry under lock, drops lock, sends `value()` on oneshot; missing → `ApiError::new(ErrorCode::NotFound, not_found_message)`; works in either foreground state.
- **`set_foreground(active)`** `:158-174`: under lock swaps atomic (`was_foreground`); on false→true collects clones of retained prompts for all still-pending entries; releases lock; emits each prompt via sink. Does not decide/drain pending entries.
- `remove_pending` `:176-179`; test helpers `pending_ids` `:181-184`, `insert_test_sender` `:186-191`.
- **Background (`onStop`) semantics current (Q3, commit `820e74e0`):** module/struct docs `approval.rs:26-45`: requests registered or already pending while backgrounded stay queued with **no automatic decision** (never auto-approved, never auto-denied); they reset only when caller's wait observes cancel signal (turn cancel/timeout) or sender dropped (shutdown); prompt emitted at registration if foreground, or held and emitted when `set_foreground(true)` returns; explicit `respond` answers pending entry in either state. Android `MainActivity.onStop` → `AgentConnection.setForegroundActive(false)` (`android/app/src/main/kotlin/dev/aragent/app/MainActivity.kt:96-97`, `:92`; AgentConnection.kt:240,313) → JNI `nativeSetForeground` `jni.rs:174-184` → `Bridge::set_foreground` `bridge.rs:853-856` updates both `ApprovalQueue` and `AskQueue` gates. Bridge/compare doc `bridge.rs:154` explains set_foreground non-blocking requirement. Tests: `approval.rs:263-480` (background queues until foreground then allow; foreground return re-emits still-pending prompt once per transition; background transition keeps pending; respond in background answers; `respond_completes_while_emit_is_blocked`; background transition keeps pending while emit blocked) and `ask.rs:114-279` (background ask queues without emitting then answers on foreground; foreground emits and respond answers; blocked emit).
- `ApprovalQueue::request` `:205-227`: registers `"appr"` event `AgentEvent::ApprovalRequested { request_id, session_id, call_id, tool, summary, arguments, ts: Some(now_ms()) }`; full → `ApprovalDecision::Deny`; wait map: `Answered(true)` → Allow, `Answered(false)|Closed` → Deny, `Cancelled` → `ApprovalDecision::Cancelled`; `respond(request_id, allow)` `:229-233` calls gate respond with closure and `"approval request not found"`; `set_foreground` `:235-237`.
- `AskQueue::ask` `ask.rs:32-51`: registers `"ask"` event `AgentEvent::AskRequested { request_id, session_id, call_id, questions, ts }`; full → `AskOutcome::Cancelled`; wait `Answered(outcome)` → outcome; `Closed|Cancelled` → Cancelled; `respond(request_id, answers, cancelled)` `:53-65` closure returns `Cancelled` if flag else `Answered(answers)`, missing message `"ask request not found"`; `set_foreground` `:67-69`. Doc notes exclusive by construction (max 1 pending question set) matching OMP concurrency exclusive (`ask.rs:1-9`).

### 9.2 Channel sink overflow policy (bridge)
- Sink is `ChannelSink { queue: Arc<EventQueue>, dropped: Arc<AtomicU64> }` `bridge.rs:140-147`, implemented `EventSink for ChannelSink` `:149-186`: **non-blocking** `try_push(encode_event(&event), is_control_event(&event))`; no Tokio channel / `try_send`; custom `Mutex<EventQueueState { queue: VecDeque<String>, closed: bool }>` `:68-73`; `try_push` `:90-108` takes lock, if closed → `Admission::Closed`; limit = `EVENT_CHANNEL_CAP` (1024 `:30`) for control else `NORMAL_EVENT_LIMIT` (`= 1024 - CONTROL_EVENT_RESERVE` = 960 `:43`); pushes back; full → `Admission::Full`. On Full `dropped.fetch_add(1, SeqCst)`; Admitted/Closed no count. On drop, producers never block, avoiding 2-thread runtime starvation on paused Kotlin drain (comments `:149-180`).
- `is_control_event` `:47-55`: `ApprovalRequested | AskRequested | TurnFinished` — only these use reserve (`CONTROL_EVENT_RESERVE = 64 :40`); comments `:32-39`: >960-event ordinary backlog cannot starve prompt or `turn.finished`; residual risk: >64 queued control events while paused still drop and count, resync marker is recovery path; closed queue drops silently without count.
- `overflow_marker(dropped)` `:188-196`: emits `{"v":1,"kind":"event","type":"bridge.overflow","dropped":N,"ts":...}` ephemeral non-durable no seq.
- `EventDrain` `:232-311`: fields `queue`, `pending: Option<String>` one-event lookahead, `cap_parcel_bytes`, `dropped`, `overflow_pending`; `next_event` `:244-255` order pending lookahead → queue pop → overflow_pending; `has_pending` `:257-272`; `drain_batch` `:274-311`: pops events while summed `parcel_cost` ≤ cap (single oversized event returned alone unsplit; comment `bridge.rs:836-843`), parks lookahead before overflow, swaps drop counter once per burst, appends marker if fits and no lookahead else parks marker; returns `EventBatch { events: Vec<String>, has_more: bool }` `:223-228`; `EventQueue::close` `:130-137` discards queue and marks closed (called in `Bridge::shutdown` `:858-872` before host shutdown).
- JNI `nativeDrainEvents` returns `{events, hasMore}` (`jni.rs:160-171`) with fallback `{"events":[],"hasMore":false}` (`:21`).
- **`parcel_cost` single-source status:** bridge has private `fn parcel_cost(event: &str) -> usize` at `bridge.rs:216-220`: `aragent_engine::json_string_utf16_units(event).saturating_mul(2).saturating_add(4)`. It delegates escape accounting to engine `json_string_utf16_units` (`crates/aragent-engine/src/domain.rs:849+`) which is also used by snapshot budget accounting (`snapshot_parcel_cost` in `domain.rs:874+`). So: **one escape-accounting function** (`json_string_utf16_units`) is shared; `parcel_cost` remains a bridge-local wrapper adding 2 bytes per UTF-16 unit + 4 envelope bytes; snapshot parcel budget constant `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 * 1024` lives in engine `domain.rs:642` (comment explicitly references bridge's `parcel_cost`), not in bridge. The 512 KiB batch cap comment `bridge.rs:197-215` notes BS/FF exact escapes behavior change and Binder ~1 MiB shared buffer headroom. `Bridge::new` configures `EventDrain.cap_parcel_bytes: MAX_EVENT_BATCH_PARCEL_BYTES` (`bridge.rs:797-803`).
- `Bridge::events()` `:845-851` locks drain and returns `drain_batch()`; docs `:825-844` describe marker resync and residual oversized-event risk (Kotlin logs `TransactionTooLarge`, loses one event until future resync-on-TTL). Event tests `bridge.rs:341-670` incl `CONTROL_EVENT_RESERVE == 64` `:654`, queue reserve behavior `:578+`.

---

## 10. `store/{journal,meta,blob}.rs` + `store.rs` + Binder budgets

### 10.1 `store.rs` — `JsonlSessionStore`
- Constants: `MAX_JOURNAL_BYTES = 256 MiB` `:37`; `MAX_HEADER_BYTES = 64 KiB` `:38`; `FILE_MODE = 0o600` `:39`; `DIR_MODE = 0o700` `:40`. Module comment `:31-36`: journal ceiling defers not eliminates brick; compaction logical-only; large attachment payloads extracted to CAS; text payloads inline bounded by truncate guard.
- `JsonlSessionStore { sessions_dir }` `:42-44`; `new` `:47-51` creates dir 0o700.
- Paths: `<id>.jsonl` `:53-56`; `<id>.jsonl.lock` `:58-61`; validate_session_id every path; `acquire_lock` `:63-81`: open/create lock file 0o600, `flock(LOCK_EX | LOCK_NB)`, WouldBlock → `ErrorCode::Conflict "session is busy"`, sets mode.
- `list_sync` `:83-137`: read_dir entries ending `.jsonl` with valid id; `load_meta_parts` (header + sidecar or bounded recompute); builds `SessionSummary { id, created_at, workspace, title, last_activity_at, file_size_bytes, message_count: Some(meta.message_count), model, pinned, archived, fork_of, last_turn_status, corrupt }` (`:103-117`); header-corrupt files use `corrupt_summary` `:119-122`; sort newest activity first (`last_activity_at.unwrap_or(created_at)` desc, then created_at desc, id asc) `:125-135`.
- `open_writer_sync` `:139-213`: path exists else NotFound; acquire lock; `BlobStore::new(sessions_dir/blobs)`; `read_journal`:
  - `Ok(parsed) if !corrupt` → normal; recover_len handled below.
  - `Ok(parsed)` (corrupt) → degraded read-only open: `ReadOnlyWriter { _lock: lock }`, resolves blob attachments on valid prefix events, returns `OpenedSession { header, events, writer, corrupt: true }`, **does not truncate or write** (`:148-161`).
  - `Err(Corrupt)` (header bad/oversized/unsupported) → never rewritten/opened; `ApiError::new(Corrupt, "session journal header is corrupt and cannot be recovered ({msg}) — open read-only unavailable; delete the session from the session list if unwanted")` (`:162-174`).
  - `Err(other)` propagate.
  - Resolves blobs on events (`:177`); if `recover_len` valid torn tail: open write, `set_len(valid_len)`, `sync_all`, `sync_dir` best-effort (`:178-186`).
  - Reopens append handle (std), gets size, `next_seq = last event seq+1` or 1, reads prior meta, `meta_from_events(&events, size)`, `adopt_durable(prior)` preserves pinned/archived/fork_of, fills `fork_of` from header `parent_session_id` if None; writes sidecar best-effort (`:187-212`).
- `create_sync` `:215-238`: new journal file `create_new` 0o600 else AlreadyExists → `ApiError::conflict("session already exists")`; writes `SessionHeader::new(session_id, workspace)` JSON line + `\n`, `sync_all`, file mode, `sync_dir`; writes empty meta sidecar with header len.
- `delete_sync` `:240-282`: acquire lock if journal or lock exists; remove journal, lock, meta (NotFound ignored); `sync_dir`; best-effort GC: if `sessions_dir/blobs` exists and `referenced_blob_shas` scan succeeds, `BlobStore::new(...).gc_unreferenced(&referenced)`; failure ignored (already deleted).
- `fork_sync(source, new, at_seq)` `:283-338`: source must exist else NotFound; no lock on source (fork of running session allowed; read_journal drops torn final line); read source journal; **corrupt source → `Corrupt "session journal is corrupt; fork unavailable (valid prefix is not silently truncated)"`**; prefix filtered `event.seq <= at_seq` when Some; validation: `at_seq == 0` → InvalidRequest `at_seq 0 is invalid; journal seqs start at 1`; beyond max seq → InvalidRequest `at_seq {seq} is beyond last event seq {max}`; header `SessionHeader::forked(new_session_id, workspace, source, last_seq)`; create new file create_new 0o600; write header + prefix event lines; `sync_all`; on failure remove new file + sync_dir + error; set file mode + sync_dir; build meta via `meta.apply` each prefix event, `meta.fork_of = Some(source_session_id)`, write sidecar best-effort; returns header.
- `referenced_blob_shas(sessions_dir)` `:386-404`? starts `:386`; scans all valid `.jsonl` in chunks 64 KiB with 64-byte marker carry (keeps `prefix.len()+64` tail on char boundary), lossy UTF-8, collects `blob:<64 lowercase hex>` via `blob::is_sha256_hex`; returns `None` on any dir/file read error (abort GC, keep everything).
- `sync_dir` `:446-449` opens dir and `sync_all`; `SessionLog` impl `:451-498`: `list`, `open_writer`, `create`, `delete`, `fork` each clone store and `spawn_blocking`; default `rewind` on engine `SessionLog` trait `ports.rs:156` calls writer/truncate path; Android does not override `rewind` on store (store tests call `store.rewind` default at `store.rs:1269-1355`); `file_modified_ms :501-507`; `blocking_error :509-511` `storage blocking task failed: {error}`; `serialize_error :513-515` `journal JSON error: {error}` with Corrupt; modes `:517-539`.

### 10.2 `store/journal.rs` — record format, append policy, torn-tail recovery
- Caps: `MAX_EVENT_LINE_BYTES = 32 * 1024 * 1024` `:829`; `MAX_HEADER_BYTES 64 KiB`/`MAX_JOURNAL_BYTES 256 MiB` imported from store.rs (`:15`). Module format: first line = `SessionHeader` JSON (engine `domain.rs:390-404`: `{"type":"session.header","v":2,"session_id":...,"created_at":...,"workspace":...,"parent_session_id":?,"forked_from_seq":?}`, `type` field is `kind` in Rust with `#[serde(rename="type")]` `domain.rs:393-395`, version constant `SESSION_HEADER_VERSION: u32 = 2` `domain.rs:387`); each subsequent line = `JournalEvent` JSON `{seq, event_id, ts, <flattened EventKind fields>}` (`domain.rs:596-602`). `EventKind` wire tags (`domain.rs:545-594`): `user.message`, `assistant.message`, `tool.result`, `turn.finished`, `session.renamed`, `session.compacted`, `ttsr_injection`. Header validation `SessionHeader::validate` (`domain.rs:430-444`): kind == "session.header", v == 2, session_id matches expected id.
- Line reader: `CappedLine { consumed, terminated, too_long }` `:25-51`; `read_line_into` `:53-107`; `read_line_capped_async` `:109-165`; `read_line_capped` `:167-174`; `read_header_bounded` `:176-182`.
- `JsonlSessionWriter` fields `:184-198`: `file: tokio::fs::File`, `_lock: File`, `next_seq`, `size`, `poisoned: Option<String>`, `meta_path`, `path`, `meta`, `blobs`.
- Fsync policy A `:200-233`: `append_requires_sync(kind)` true only for `TurnFinished | ContextCompacted` (`:211-213`); appends write to page cache via `write_all` + `flush` (no fsync); critical kinds `sync_data`; loss bounded to in-progress turn; explicit `flush` sync_data. `event_may_need_blob_extraction` `:220-228` only `EventKind::UserMessage` with attachment `data_base64.len() >= BLOB_THRESHOLD_BYTES` and not already `blob:` marker. `extract_value_blocking` `:232-244` runs extraction on blocking pool.
- `append` `:271-346`: checks poisoned → internal error `"session journal writer is poisoned: {reason}"`; builds `JournalEvent { seq: next_seq, event_id: unique_id("ev"), ts: now_ms(), kind }`; bound = `MAX_EVENT_LINE_BYTES - 1`; fast path serializes typed event directly unless blob extraction may apply (Value path + extraction); if line > bound: re-serialize Value + extraction + `truncate_value_to_fit(&mut value, bound)` (marker suffix), if still > bound → InvalidRequest `"event is too large to persist within the journal line limit"`; appends `\n`; checks `size + line_len > MAX_JOURNAL_BYTES` → `Conflict "session journal has reached its size limit"`; writes + flush; on error `rollback_failed_append` (`:247-266`): `set_len(old size)` + `sync_data`; if rollback ok returns original io_error; else marks poisoned internal `"journal append failed: {error}; rollback failed: {rollback_error}"`; syncs if critical; updates `size`, `next_seq`, `meta.apply(kind, ts)`, `meta.journal_len = size`; returns event.
- `flush` `:348-360`: poisoned check; `sync_data`.
- Truncation guard: `TRUNCATED_MARKER = "...[truncated for persistence]"` `:516`; `PER_STRING_CAP_BYTES = 500_000` `:519`; `truncate_value_to_fit(value, max_bytes)` `:534-546`; `serialized_len` `:547-557`; `force_fit` `:559-577`; `shrink_long_strings_once` `:579-618`; `replace_largest_container` `:620-706`; `at_path_mut` `:708-738`; `cap_long_strings` `:740-755`; `halve_longest_string` `:757-783`; `truncate_string` `:785-795` (char boundary). Tests `:955-1117` include typed-container overflow rejects append leaving journal unchanged (`store.rs:1891`).
- **Torn-tail recovery** (`parse_body` `:855-912`, `parse_journal` `:914-942`, `read_journal` `:830-848`):
  - `read_journal`: rejects file > `MAX_JOURNAL_BYTES` with `Corrupt "session journal is too large"`; opens BufReader 64 KiB; `parse_journal`.
  - `parse_journal`: header read capped 64 KiB; missing → `Corrupt "empty session journal"`; over-cap → `Corrupt "session journal header is too large"`; unterminated → `Corrupt "incomplete session header"`; UTF-8 error → `Corrupt "session journal is not UTF-8"`; JSON/validate errors mapped `serialize_error`/validate.
  - `parse_body`: strict seq continuity starting at 1 (`event.seq != expected_seq` → corrupt); blank line → corrupt; line > event cap sets `pending_bad`; invalid UTF-8 / JSON parse failure sets `pending_bad`; an unterminated final fragment sets `recover_len = line_start` immediately; if `pending_bad` is set and any further line arrives → `corrupt = true` (bad-middle); if loop ends without corrupt and `pending_bad` set → `recover_len = pending_bad start` (malformed/over-cap final line recoverable torn tail); valid events before tail retained; `ParsedJournal { header, events, recover_len, corrupt }` `:819-824`.
  - `open_writer_sync` (store.rs) applies recovery: non-corrupt with `recover_len` truncates file to `valid_len` + sync_all + sync_dir and continues append; corrupt (bad middle/seq gap/blank) opens read-only `ReadOnlyWriter` (`journal.rs:798-817`, append/flush/truncate return errors) with `corrupt: true` and valid prefix; header-corrupt errors (never auto-healed). Fork rejects corrupt source; rewind rejects corrupt/oversized line.
  - `rewind` (`truncate_before(seq)` `:362-513`): sync_data; streaming scan header + lines verifying target must be a `UserMessage` at seq; corrupt-middle/over-cap/blank/UTF-8 invalid → `Corrupt "session journal is corrupt; rewind unavailable (...)"`; target validation seq 0 invalid (`InvalidRequest`), target not user message → InvalidRequest `seq {seq} is not a user message; rewind targets a user message`, seq beyond → `seq {seq} not found in session journal (last seq {last})`; on target: `set_len(keep_len)` + `sync_data` (failure poisons writer and returns internal); rebuilds `meta` from kept prefix + `adopt_durable(Some(&self.meta))`; `spawn_blocking` writes meta sidecar + resolves blob attachments in kept prefix; returns `RewoundJournal { events, text, prompt_id }`.
  - `ReadOnlyWriter` `:798-817`.

### 10.3 `store/meta.rs` — sidecar fields and heal
- Sidecar path `<id>.meta.json` (`meta_path_for` `:133-135`); serialized via serde; `SessionMeta` fields exact anchors `:27-42`:
  `journal_len: u64 :27`, `title: Option<String> :28`, `first_user_title: Option<String> :29`, `last_activity_at: Option<u64> :30`, `message_count: u64 :31`, `model: Option<String> :32`, `pinned: bool :34` (`#[serde(default, skip_serializing_if="is_false")] :33`), `archived: bool :36` (`:35`), `fork_of: Option<String> :38` (`:37`), `last_turn_status: Option<String> :40` (`:39`), `corrupt: bool :42` (`:41`).
- Status of requested fields: **pinned, archived, fork_of, last_turn_status all implemented** as durable sidecar fields with defaults for legacy sidecars (skipped when false/None); `adopt_durable` (`:65-71`) copies `pinned`, `archived`, `fork_of` across rebuilds from journal events (heal, open, rewind) because they can't derive from journal; `last_turn_status` derives from latest `TurnFinished` event via `turn_status_wire` (`:117-123`: completed/cancelled/failed) and on rewind is rebuilt from kept prefix (test `store.rs:1423-1513`); `fork_of` set on fork (`store.rs:335`) and fallback from header parent_session_id on list/open (`meta.rs:257-259,267-269`, `store.rs:197-199`); `corrupt` set from meta/scan/oversize (`:265, :260`).
- `empty(journal_len)` `:46-60`; `apply(kind, ts)` `:73-108`: always updates `last_activity_at`; `UserMessage` increments message_count and sets first_user_title from first non-empty trimmed line truncated 80 chars (`title_from_user_text :331-334`); non-synthetic `AssistantMessage` increments message_count and latest model; `SessionRenamed` updates non-empty trimmed title; `TurnFinished` sets last_turn_status; other kinds (synthetic AssistantMessage, ToolResult, TtsrInjection, ContextCompacted) only advance last_activity_at.
- `summary_title` `:110-112`: title else first_user_title.
- `meta_from_events` `:125-131`; `read_meta` `:137-140`; `write_meta` `:145-160`: temp path with `unique_id("meta")`, write JSON, set file mode, rename, set mode; errors remove temp; deliberately no `sync_all`/`sync_dir` (advisory cache; doc `:141-144`).
- `compute_meta_parts` `:168-234`: bounded streaming recompute (header 64 KiB cap, event lines via `read_line_into` with 32 MiB cap; skip unparsable/oversize lines best effort; seq continuity decides corrupt flag; oversized journal (>256 MiB) returns empty meta + corrupt without scanning body `:178-182`; aggregates apply all parseable events).
- `load_meta_parts` `:242-279`: sidecar fresh when `file_size_bytes == Some(meta.journal_len)`; fresh path reads header bounded and returns cached meta (fills fork_of from header if None) with corrupt = meta.corrupt || oversized; stale/missing recomputes, sets corrupt, `adopt_durable(cached)`, fills fork_of, if oversized preserves cached last_turn_status (`:270-274`), rewrites sidecar unless oversized, returns `(header, meta, file_size_bytes, corrupt || oversized)`.
- `corrupt_summary` `:283-329`: identity from filename, metadata size/time, best-effort header display fields from bounded first-line parse, sidecar display fields, `corrupt: true`.

### 10.4 `store/blob.rs` — CAS
- Constants: `BLOB_THRESHOLD_BYTES = 1024` (encoded `data_base64` length at/above) `:19`; `BLOB_MARKER_PREFIX = "blob:"` `:24`. Root `<sessions_dir>/blobs`, file per sha256 hex (`<root>/<sha>` `:46-48`), dir 0o700 (`new :40-44`).
- `put(bytes) -> Result<String>` `:56-97`: sha256 hex; if path exists, opens write + `set_modified(now)` to refresh mtime for GC grace; if touch ok and still exists returns sha (dedupe); otherwise `atomic_write_sync(&path, bytes, AtomicWriteOptions { mode: Some(FILE_MODE /*0o600*/), sync_dir: DirSync::Required, cancelled: &AtomicBool::new(false), commit_gate: None })`; racing-put tolerance: if error but path now exists returns ok; else io_error. **Uses shared `atomic_write_sync` (`atomic_write.rs`)** with exclusive temp, sync_all, mode, rename, required parent-dir sync, no cancel source.
- `get(sha256) -> Option<Vec<u8>>` `:99-113`: validates 64 lowercase hex (`is_sha256_hex :276-281`); `fs::read`; verifies sha256 of bytes matches address else None (torn/tampered treated missing).
- `exists` `:115-117`: valid hex and path exists.
- `gc_unreferenced(&referenced) -> Result<usize>` `:128-187`: `GC_GRACE = 60s` `:129`; scans root, considers only files named exact 64 lowercase hex not in referenced set; metadata mtime (missing/future/age < grace kept); unlink-vs-touch race guard: rename to `<root>/.gc-<sha>-<unique_id("blobgc")>`, re-stat mtime; if unchanged remove trash and count deleted; if changed restore trash path (content addressed; identical if fresh copy exists); best-effort per-file; `sync_dir` if any deleted. `.aragent-*.tmp` in-flight puts untouched (doc `:119-127`).
- `extract_value(&mut value) -> Result<()>` `:210-240`: only root `Value::Object` with `type == "user.message"`, `data` object, `data.attachments` array (`:211-222`); for each attachment-shaped item (`is_attachment_shaped :287-291`: string `kind` in `image|file` + string `mime`), if `data_base64` string `len >= 1024` and not prefixed `blob:`, decode base64 → `put(bytes)` → replace with `blob:<sha256>`. Extraction is anchored to typed shape; data_base64 elsewhere (tool calls, nested) untouched (tests `:399-455`).
- `resolve_events(&mut [JournalEvent])` `:248-266`: only `EventKind::UserMessage` attachments with `blob:` prefix: `get(sha)` → `encode_base64(bytes)` set as `data_base64`; missing → log via `log_missing_blob` (`:271-274` logcat/stderr) and set `data_base64 = ""` (attachment shell kept; open never fails).
- `displays[]` spill status: **absent** — no `displays` field exists in `store.rs`, `store/journal.rs`, `store/meta.rs`, or `store/blob.rs` (grep §15); CAS extraction applies only to `user.message.data.attachments[].data_base64`. Eval display outputs live in memory in `CellCollector.displays` (`eval_kernel/port.rs:76-80`).

### 10.5 Binder budgets — constants, locations, values (shared facts)
| Budget | Constant / value | Location |
|---|---|---|
| Event channel total cap | `EVENT_CHANNEL_CAP = 1024` | `bridge.rs:30` |
| Control reserve | `CONTROL_EVENT_RESERVE = 64` | `bridge.rs:40` |
| Normal-event watermark | `NORMAL_EVENT_LIMIT = 1024 - 64 = 960` | `bridge.rs:43` |
| Event batch Binder parcel cap | `MAX_EVENT_BATCH_PARCEL_BYTES = 512 * 1024` (512 KiB) | `bridge.rs:201` |
| Hard event batch cap in `Bridge::events` | `cap_parcel_bytes: MAX_EVENT_BATCH_PARCEL_BYTES` | `bridge.rs:797-800` |
| Snapshot parcel budget | `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 * 1024` (384 KiB) | `aragent-engine/src/domain.rs:642` (comment :635-641 references 512 KiB batch cap and ~1 MiB Binder buffer) |
| Snapshot store capacity (low RAM / default) | `DEFAULT_SNAPSHOT_CAP_BYTES = 8 * 1024 * 1024` (8 MiB) | `aragent-engine/src/ports.rs:47`; engine default `EngineConfig::snapshot_cap_bytes` `engine.rs:94-117`; bridge LOW uses it `bridge.rs:697-699` |
| Snapshot store capacity (high RAM) | `HIGH_RAM_SNAPSHOT_CAP_BYTES = 24 * 1024 * 1024` (24 MiB) | `bridge.rs:681`, high profile `:693-696` |
| RAM profile threshold | `HIGH_RAM_THRESHOLD_MB = 8 * 1024` (8 GiB) | `bridge.rs:680`, `from_total_mem_mb` `:702-708` |
| Workspace cache caps | low 2 / high 4 | `bridge.rs:682-683`, `:695,:699`, passed `:751` |
| Snapshot elision sentinel | `ELIDED_ATTACHMENT_DATA = "blob:elided"` | `domain.rs:649`; elision order doc `SessionSnapshot::elide_to_parcel_budget` `domain.rs:684-703+` |

Note: "512 KiB event batch / 384 KiB snapshot" refers to **Binder parcel byte caps** (`MAX_EVENT_BATCH_PARCEL_BYTES`, `SNAPSHOT_PARCEL_BUDGET_BYTES`), not to `EngineConfig.snapshot_cap_bytes` (which is the 8/24 MiB in-memory snapshot store capacity). `parcel_cost` accounting uses `json_string_utf16_units` × 2 + 4 for event envelope; snapshot cost uses `snapshot_parcel_cost` in `domain.rs:874+` with the same function (see §9.2).

---

## 11. `git.rs` — `AndroidGitPort` (`GitPort` impl over `pi-vcs`)

### 11.1 Contract, struct, helpers
- Module doc `:1-12`: all repository work on donor `Repo` facade (`pi-vcs`), `Repo::as_git()` only for `GitRepo` reads not wrapped by facade (`head`, `show_blob`, `rev_list_touching`); operations synchronous gix on `spawn_blocking`; error strings fixed and path-free because model-visible; `GitPort::repo_info` carries paths per contract.
- Env/const: `ARAGENT_GIT_BIN_ENV = "ARAGENT_GIT_BIN"` `:28` (WP-4 provisioning; `PI_GIT_BIN` remains canonical pi-vcs variable and takes precedence); `MAX_BLOB_BYTES = 4 * 1024 * 1024` `:32`.
- `Inner { root: PathBuf, git_bin: Option<PathBuf>, repo: OnceLock<Repo> }` `:34-42`; `AndroidGitPort { inner: Arc<Inner> }` `:46-49`; `new(root)` sets `git_bin: configured_git_bin()` and lazy `OnceLock` `:52-54`. Clone cheap, shares cache.
- `find_repo` `:56-66`: if cached return clone; else `pi_vcs::detect_with_git_bin(&root, git_bin.clone())` map error; `None` returns None (re-probed each call so future `git init` picked up); success cached in `OnceLock`.
- `require_repo` `:68-72`: else NotFound `not a git repository`.
- `run_blocking` `:74-83`: clones port, `spawn_blocking(move || task(port))`, join error `git worker task failed`.

### 11.2 Methods mapped (`GitPort` impl `git.rs:220-269`; trait `engine/ports.rs:1551-1569`)
| `GitPort` method | Sync impl | Underlying calls |
|---|---|---|
| `repo_info() -> Result<Option<RepoInfo>>` | `repo_info_sync :85-101` | `find_repo`; `repo.as_git().info()`; `git.head()` mapped `map_head_state`; returns `RepoInfo { root, git_entry_path, git_dir, common_dir, head_path, head_state, is_reftable }` |
| `status() -> Result<RepoStatus>` | `status_sync :103-106` + `status_for_repo :271-287` | staged `changed_files(DiffOptions { cached: true })`; unstaged `changed_files(default)`; untracked `ls_files(true, true)`; counts saturating `u32::try_from(...).unwrap_or(u32::MAX)`; fields `staged, unstaged, untracked, staged_files, unstaged_files, untracked_files` |
| `diff(request) -> Result<String>` | `diff_sync :108-136` | validates `head` requires `base` (`git diff head requires base`); staged incompatible with base/head (`git diff staged cannot be combined with base or head`); `validate_rev` base/head; `validate_repo_path` each path; `DiffOptions { cached: staged, base, head, files, context, binary: false }`; `repo.diff_text(&options)` |
| `log(request) -> Result<Vec<GitCommit>>` | `log_sync :138-170` | validates path; empty repo (`head_id()?.is_none()`) or `limit==0` → `vec![]`; path → `repo.as_git().rev_list_touching("HEAD", path, limit)`; else `repo.log_onelines(limit)` splitting first whitespace token as sha; for each `repo.commit_details(&sha)` → `GitCommit { sha, parents, author_name, author_email, message }` |
| `read_blob(rev, path) -> Result<Vec<u8>>` | `read_blob_sync :172-185` | validate rev/path; `spec = "{rev}:{path}"`; `repo.as_git().show_blob(&spec, Some(4 MiB))`; `truncated` → invalid_request `git blob exceeds maximum readable size`; returns bytes |
| `tracked_and_changed_files() -> Result<Vec<String>>` | `tracked_and_changed_files_sync :187-199` | status_for_repo; `BTreeSet` from `repo.ls_files(false, false)` + staged/unstaged/untracked lists; returns sorted Vec |
| `create_checkpoint(&CheckpointRef) -> Result<()>` | `create_checkpoint_sync :201-210` | `repo.create_checkpoint(&checkpoint.session_id, checkpoint.turn_seq)`; verify returned token `== checkpoint.ref_name()` else internal `git checkpoint reference mismatch` |
| `restore_checkpoint(&CheckpointRef) -> Result<()>` | `restore_checkpoint_sync :212-217` | `repo.restore_checkpoint(&checkpoint.ref_name())` |

### 11.3 Checkpoint refs, validation, error mapping, pinned git binary
- **Checkpoint ref creation** in pi-vcs: `CHECKPOINT_REF_PREFIX = "refs/aragent/checkpoints/"` at `crates/pi-vcs/src/git/mutate.rs:32`; `GitRepo::create_checkpoint(session, turn_seq)` at `mutate.rs:398` (returns token `refs/aragent/checkpoints/<session>/<turn_seq>`, test `:2239-2240`); `restore_checkpoint(token)` at `mutate.rs:414` (validates token shape, rejects extra segments/`..`; test `:2250-2274`); `Repo` facade wrappers `pi-vcs/src/lib.rs:132-140`; docs say captures only paths in repository index (untracked files NOT captured), HEAD/index unchanged. Engine calls `git.create_checkpoint(&checkpoint)` at `engine.rs:915` (checkpoint refs created per turn).
- `map_head_state` `git.rs:289-294`: maps pi-vcs `HeadState::Ref { ref_name, branch, commit }` / `Detached { commit }` to engine `HeadState`.
- `configured_git_bin` `:296-307`: if `PI_GIT_BIN` (`pi_vcs::git::GIT_BIN_ENV`) set non-empty → `None` (leave resolution to pi-vcs, no shadowing); else `ARAGENT_GIT_BIN` non-empty → `Some(PathBuf)`.
- `validate_rev` `:309-320`: reject empty, starts `-`, contains `\0`, `:`, `..`, or any whitespace → `invalid git revision`.
- `validate_repo_path` `:322-335`: reject empty, `\0`, starts `-`, absolute, or any component other than `Normal`/`CurDir` → `invalid repository path`.
- `map_vcs_error` `:339-367` fixed path-free messages: `NotARepository`→NotFound `not a git repository`; `RefNotFound`→NotFound `git reference not found`; `ObjectNotFound`→NotFound `git object not found`; `EmptyCherryPick`→Conflict `git cherry-pick produced an empty commit`; `Conflict`→Conflict `git merge conflict`; `PatchFailed`→InvalidRequest `git patch does not apply`; `Cli|CliTimeout`→CommandFailed `git command failed`; `Io`→internal `git filesystem error`; `Backend { context }`→internal `git operation failed ({context})`; `Unsupported`→UnsupportedCapability `git operation is unsupported in this repository`; `Unavailable`→Unavailable `git is unavailable in this host`; `Canceled`→cancelled.
- pi-vcs pinned git binary/env profile: `GIT_BIN_ENV = "PI_GIT_BIN"` `pi-vcs/src/git/mod.rs:35`; `resolve_git_bin(explicit)` `:303-314` precedence explicit → `PI_GIT_BIN` → `$PREFIX/bin/git` → absolute `PATH` entries (`resolve_git_bin_from :316-340`; configured explicit/env pins must exist executable, profile probing skips non-exec); `GitRepo::discover_with_git_bin` `:80`; `GitRepo::git_bin()` `:101`; `git_bin` carried in `GitRepoInfo`? (info `:106`, types). CLI runner env noninteractive (`GIT_TERMINAL_PROMPT=0`, askpass rejection, `LC_ALL`, ambient `GIT_DIR` stripped, bounded output, deadline SIGTERM→SIGKILL; doc `pi-vcs/src/git/cli.rs:1-13`; timeouts `COMMAND_TIMEOUT 5min :31`, `NETWORK_TIMEOUT 30min :34`, `SYNC_TIMEOUT 5s :37`, `OUTPUT_LIMIT_BYTES 8 MiB :39`). Android app provisioning is outside this adapter; `AndroidGitPort::new` simply captures env at construction.

---

## 12. `fastproot.rs` / `linux_shell.rs` / `mcp.rs` / `web_fetch.rs` / `skills` — existence status

| Item | Status | Evidence |
|---|---|---|
| `crates/aragent-android/src/fastproot.rs` | **NOT-PRESENT** | no file/module/stub; `lib.rs:7-22` module list; zero find/grep hits (§15) |
| `crates/aragent-android/src/linux_shell.rs` | **NOT-PRESENT** | no file/module; shell is `shell.rs` (`PiShellAdapter`, §5); zero hits |
| `crates/aragent-android/src/mcp.rs` | **NOT-PRESENT** | no file/module/port in `ports.rs`; MCP only donor `crates/pi-agent/src/mcp/*` (frozen) |
| `crates/aragent-android/src/web_fetch.rs` | **NOT-PRESENT** | no file/module/URL-fetch port; web access only `web_search.rs`/`router.rs` |
| skills adapter | **NOT-PRESENT** | no file/module/port; no `skill://` mapping (§2.4); zero hits; context harvesting only `workspace.rs:39-42,267-296` |
| passive/missing sub-statuses | **NOT-PRESENT/WIRED** | guest_mount wiring `None` (§1.8); thinking off→none `NOT-PRESENT` (§7.3); `displays[]` spill `NOT-PRESENT` (§10.4); `Jj` API `NOT-PRESENT` (§14.4); tracing/NativeLog `NOT-PRESENT` (§13.2); `prelude_bridge.py` deleted (§6.6) |
Implemented adapter surface (complete): `lib.rs:7-22` modules listed in §0; `policy.rs` (1579 lines) provides `BashAwarePolicy` wrapping engine `ToolPolicy` (`bridge.rs:764-766`), not deep-dived here.

---

## 13. `jni.rs` + `log.rs` — JNI exports, panic handling, logging

### 13.1 JNI surface (`jni.rs`, compiled only `target_os = "android"` `lib.rs:24-25`)
- Library name per doc `jni.rs:1`: `libaragent_android.so`, class `dev.aragent.agent.AgentNative`.
- State/helpers: `static BRIDGE: Mutex<Option<Arc<Bridge>>>` `:17`; `EMPTY_EVENT_BATCH_JSON = {"events":[],"hasMore":false}` `:21`; `PANIC_HOOK: Once` `:26`; `install_panic_hook()` `:28-36` (takes previous hook, sets hook that calls `log_error("[aragent-android] panic: {info}")` then previous; once guard because runtime init may run multiple times); `error_json(msg)` `{"ok":false,"error":msg}` `:38-40`; `protocol_error_json(id,msg)` `{"v":1,"id":id,"ok":false,"error":{"code":"Internal","message":msg}}` `:42-50`; `ok_json()` `{"ok":true}` `:52-54`; `string_arg(env, jstring)` `:56-60`; `respond(env, panic_response, run) -> JString` `:62-73` runs closure inside `catch_unwind(AssertUnwindSafe(...)).unwrap_or(panic_response)` inside jni `with_env` and `resolve::<ThrowRuntimeExAndDefault>()`; `respond_void(env, run)` `:75-95` catches unwind, logs downcast panic payload via `log_error("[aragent-android] panic in void JNI operation swallowed: {detail}")` (covers pre-init panics where hook not yet installed), resolves JNI errors; `bridge()` `:97-102` clones global under `Mutex` (poison handled).
- **Exported entry points (count = 5, grep verified):**
  1. `Java_dev_aragent_agent_AgentNative_nativeInitRuntime` `jni.rs:104-139`: `(env, _this, sessions_dir, workspace_dir, router_url, api_key, total_mem_mb: jlong) -> JString`; installs panic hook; `respond` with panic fallback `error_json("internal panic")`; extracts 4 strings or returns `error_json("invalid init argument")`; locks BRIDGE; if Some → `error_json("runtime already initialized")`; `total_mem_mb` u64 from jlong or 0; `Bridge::new(sessions_dir, workspace_dir, router_url, api_key, total_mem_mb)`; stores `Arc<Bridge>` and returns `ok_json()`, error returns `error_json(&error.message)`.
  2. `Java_dev_aragent_agent_AgentNative_nativeRequest` `:141-157`: `(raw: JString) -> JString`; fallback `protocol_error_json("", "internal panic")`; extracts string or `protocol_error_json("", "invalid request argument")`; parses id via `aragent_engine::protocol::parse_id_only(&raw)`; no bridge → `protocol_error_json(&id, "runtime is not initialized")`; else `bridge.request(&raw)`.
  3. `Java_dev_aragent_agent_AgentNative_nativeDrainEvents` `:159-171`: fallback empty batch; no bridge → empty batch; else `batch = bridge.events()` and returns JSON `{"events": batch.events, "hasMore": batch.has_more}`.
  4. `Java_dev_aragent_agent_AgentNative_nativeSetForeground` `:173-184`: `respond_void`; if bridge Some calls `bridge.set_foreground(active)` (jboolean to bool).
  5. `Java_dev_aragent_agent_AgentNative_nativeShutdown` `:186-200`: `respond_void`; takes BRIDGE option (sets None) and calls `bridge.shutdown()`.
- Panic handling summary: every JNI boundary uses `catch_unwind(AssertUnwindSafe)` (`respond`/`respond_void` `:68-72`, `:78-94`); string-returning calls substitute panic_response JSON; void calls swallow + log payload; panic hook mirrors all panics to logcat via `log_error` and chains previous hook (`:28-36`). No unwinding across JNI.

### 13.2 `log.rs` (`crate::log`, unconditional host+android)
- `sanitize_log_message(message)` `:11-16`: maps every `char::is_control()` (NUL, CR/LF, tab, DEL/C1) to space; printable + non-ASCII pass through; doc `:6-10` prevents forged lines in panic detail.
- `log_error(message)` Android (`#[cfg(target_os="android")]`) `:21-45`: `#[link(name = "log")] extern "C" { fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int; }`; sanitizes, creates CStrings for tag `"aragent"` and text (return on interior NUL), calls with priority `6` (`ANDROID_LOG_ERROR`); no direct Android JNI `Log` class bridge.
- `log_error` non-Android `:47-50`: `eprintln!("[aragent-android] {}", sanitize_log_message(message))`.
- **No tracing subscriber, no `tracing`/`log` crate facade, no `NativeLog` bridge in `aragent-android`**; only these two paths. Used by JNI panic hook/void panic (`jni.rs:32,88`), blob missing diagnostic (`store/blob.rs:271-274`), JNI store? `log.rs` module doc says unconditional so `store::blob` logs on every target. Separate crate `crates/aragent-jni/src/logcat.rs` exists but is not this crate; just mirroring noted in `log.rs:19-20`.

---

## 14. Donor crates — public API quick inventory

### 14.1 `crates/pi-shell`
- Features (`Cargo.toml:45-59`): `minimizer = []` (`:52`); `default = ["minimizer", "pi-builtins/base", "pi-builtins/utils"]` (`:54`); `android-shell = ["pi-builtins/android-shell"]` (`:59`); comment `:46-51` slim builds with `default-features=false` compile minimizer passthrough stub; public types exist both ways. Android uses `default-features=false, features=["android-shell","minimizer"]` (`aragent-android/Cargo.toml:21`).
- Root exports `src/lib.rs:10-29`: modules `cancel`, `minimizer`, `policy`, `process`, `shell`, `state` (+ `windows` cfg), re-exports `brush_core::commands::{ChildSessionAction, child_session_action}`, `pi_builtins::{panic_scope_active, rayon_global_pool_available, set_rayon_global_pool_available}`, `shell::{MinimizerResult, Shell, ShellExecuteOptions, ShellExecuteResult, ShellOptions, ShellRunOptions, ShellRunResult, StreamSinks, execute_shell, execute_shell_streams}`, `state::ShellStateSnapshot`.
- `shell.rs` types/signatures:
  ```rust
  pub struct ShellOptions { pub session_env: Option<HashMap<String,String>>, pub snapshot_path: Option<String>, pub minimizer: Option<minimizer::MinimizerOptions> } // :149-157
  pub struct ShellRunOptions { pub command: String, pub cwd: Option<String>, pub env: Option<HashMap<String,String>>, pub timeout_ms: Option<u32> } // :167-177
  pub struct MinimizerResult { filter, text, original_text, input_bytes: u32, output_bytes: u32 } // :180-186
  pub struct ShellRunResult { exit_code: Option<i32>, cancelled: bool, timed_out: bool, session_reset: bool, minimized: Option<MinimizerResult>, working_dir: Option<String> } // :189-205
  pub struct ShellExecuteOptions { command, cwd, env, session_env, timeout_ms, snapshot_path, minimizer } // :208-218
  pub type ShellExecuteResult = ShellRunResult; // :220
  pub struct Shell { ... } // :239-247
  pub fn new(options: Option<ShellOptions>) -> Self // :251-272
  pub async fn run(&self, options: ShellRunOptions, on_chunk: Option<Sender<String>>, cancel_token: CancelToken) -> Result<ShellRunResult> // :274-296
  pub async fn try_run(&self, options: ShellRunOptions, on_chunk: Option<Sender<String>>, cancel_token: CancelToken) -> Result<ShellRunResult> // :300-342
  pub async fn abort(&self) // :344-346
  pub async fn live_background_job_count(&self) -> u32 // :355-380
  pub async fn execute_shell(options: ShellExecuteOptions, on_chunk: Option<Sender<String>>, cancel_token: CancelToken) -> Result<ShellExecuteResult> // :383-400
  pub struct StreamSinks { pub stdout: Option<Sender<Bytes>>, pub stderr: Option<Sender<Bytes>> } // :409-412
  pub async fn execute_shell_streams(options: ShellExecuteOptions, streams: StreamSinks, cancel_token: CancelToken) -> Result<ShellExecuteResult> // :419-436
  ```
  Persistent-session semantics doc `:222-246`: `Shell::run` serialized on session mutex; `cd`/exports/functions persist; cancel while waiting mutex leaves session untouched; cancel after acquire / timeout discards session and reports `session_reset`; `exit`/`break`/`continue`/`return` at top level reset; hard abort/panic/dropped future invalidates generation; separate `Shell` instances independent. `try_run` uses persistent session if free else oneshot with snapshot of exported cwd/env (`:298-342`); busy-fallback skips minimizer (`:337-339`). `live_background_job_count` polls jobs and returns 0 when in-flight/unknown/fail (`:348-380`). `execute_shell_streams` disables minimizer (`:414-436`).
- Minimizer public API: `minimizer.rs` reexports `config::{MinimizerConfig, MinimizerOptions}` `:127`; modules `config`, `primitives`, `detect`, `engine`, `pipeline`, `plan`, `filters` `:17-32` (when `feature=minimizer`; else stubs around `:37-127`). `MinimizerOptions` fields `config.rs:44-72`: `enabled: Option<bool>`, `settings_path: Option<String>`, `settings_hash: Option<String>`, `only: Option<Vec<String>>`, `except: Option<Vec<String>>`, `max_capture_bytes: Option<u32>`, `source_outline_level: Option<String>`, `legacy_filters: Option<bool>`. `MinimizerConfig` fields `:76+` (`enabled`, `only: HashSet<String>`, `except: HashSet<String>`, `max_capture_bytes: u32`, `per_command: HashMap<String, toml::Value>`, pipelines); `from_options` `:114`; `is_program_enabled` `:190`; `per_command` `:206`; `legacy_filters_active` `:212`; `DEFAULT_MAX_CAPTURE_BYTES 4 MiB :19`. `OutlineLevel { Default, Aggressive } :23-30`.
- `cancel.rs`: `AbortReason { Unknown=1, Timeout=2, Signal=3, User=4 } :14-19`; `CancelToken { deadline: Option<Instant>, flag: Option<Arc<Flag>> } :79-82`; `new(timeout_ms)` `:92-94`; `with_timeout` `:97-99`; `heartbeat` `:101-113`; `wait` `:115-139`; `abort_token` `:141-143`; `emplace_abort_token` `:145-147`; `aborted` `:150-162`; `AbortToken` `:166-186` (`same_flag`, `abort`; `TryFrom<u8>` for AbortReason `:21-33`). `Flag` first-abort-wins `:35-76`.
- `policy.rs`: public `PolicyDecision`, `BashApproval` (parse), `BashApprovalRule`, `BashInterceptor`/`BashInterceptorRule`, `default_interceptor_rules`, `validate_interceptor_pattern`, `PolicyVerdict`, `BashPolicy` (`new`, `with_interceptor`, `rules`, `evaluate`, `evaluate_for_hub`), `host_executable`, `prefix_rule` (`:49-1500` grep anchors).
- `state.rs`: `ShellStateSnapshot` `:18`, `try_snapshot_state` `:74`.

### 14.2 `crates/pi-walker`
- Public root exports `src/lib.rs:31-36`: cache module reexports `cache_ttl_ms, classify_file_type, contains_component, empty_recheck_ms, invalidate_all, invalidate_path, invalidate_path_string, max_cache_entries, normalize_relative_path, parallel_for_each, parallel_for_each_init, resolve_search_path, should_parallelize, should_skip_path, walk_workers`; plus.
- Enums: `FileType { File, Dir, Symlink } :43-50`; `WalkDetail { Minimal, Full } :54-59`; `WalkOrder { Unordered, Path } :63-68`; `DirectoryErrorMode { SkipSkippable, Visit } :72-79`; **`FollowLinks { Never, Roots, Always } :83-90`** (`From<bool>` `:92-96`, `follow_at_depth` `:98-105`); `CachePolicy { Disabled, Enabled } :110-115`; `EmptyRecheck { Never, Configured, AfterMillis(u64) } :119-127`; `SizeHintPolicy { FromDetail, Never, WhenCheap, Always } :131-140`; `VisitOrder { PreOrder, ContentsFirst } :144-149`; `WalkBackend :499`; `WalkRank :508`; `WalkDecision { Include, Skip, SkipDescend, Stop } :392-401`; `WalkControl` `:1695`; `WalkStatus` `:1706`; `ParallelWalkControl` `:1715`.
- Filter: `CompiledWalkGlob` (`new` literal_separator globset `:159-191`, `is_match`, `patterns`); `WalkFilter` (`all`, `files_only`, `dirs_only`, `max_file_size`, `node_modules_unless_mentioned`, `glob`; accepts/stream decisions `:217-388`).
- `EntryMeta<'a>` `:428-471` fields `root, absolute_path, relative_path, file_type, mtime, size, depth`; `WalkPredicate` trait `:404-416`.
- **`WalkOptions` `:546-577` fields** (exact):
  `include_hidden: bool`, `use_gitignore: bool`, `skip_git: bool`, `skip_node_modules: bool`, `skip_aragent_tmp: bool`, `follow_links: FollowLinks`, `detail: WalkDetail`, `order: WalkOrder`, `emit_root: bool`, `min_depth: usize`, `max_depth: usize`, `contents_first: bool`, `directory_errors: DirectoryErrorMode`, `same_file_system: bool`, `cache: bool`. Defaults `:579-598` (all included above). Skip predicates: `.git` `:3357-3359`, `node_modules` `:3361-3363`, `.aragent-tmp` `:3365-3367`, hidden `:3376+`, dot entries `:3354-3355`; pruning at `:1593-1595` and `:2710-2712`.
- `WalkRequest` `:603-1077`: `new(root)` `:616`, `from_options(root, options)` `:621`, `root` `:645`, `options` `:650`; builder: `hidden :655`, `gitignore :661`, `skip_git :667`, `skip_node_modules :673`, `skip_aragent_tmp :679`, `follow_links :685`, `detail :691`, `order :697`, `emit_root :703`, `depth(min,max) :709`, `directory_errors :716`, `same_file_system :722`, `cache :728`, `filter :739`, `limit :745`, `no_limit :751`, `empty_recheck :757`, `visit_order :763`, `size_hints :770`; collection: `collect :777`, `collect_with_heartbeat :782`, `collect_ranked :798`, `collect_ranked_with_heartbeat :812`, `collect_files :826`, `collect_files_with_heartbeat :832`, `collect_dirs :849`, `collect_dirs_with_heartbeat :855`, `collect_file_candidates :872`, `collect_file_candidates_with_heartbeat :880`, `stream :895`, `stream_with_heartbeat :903`, `for_each_entry :931`, `for_each_entry_with_heartbeat :955`, `stream_with_predicate :971`, `stream_with_predicate_and_heartbeat :985`, `for_each_file :1009`, `for_each_file_with_heartbeat :1021`, `for_each_file_candidate :1035`, `for_each_file_candidate_with_heartbeat :1047`, `for_each_file_candidate_parallel :1077`.
- Free functions: `execute_candidates :1224`, `execute_candidates_init :1235`, `collect_entries(root, options, heartbeat)` `:2422`, `collect_entries_without_heartbeat :2455`, `walk_entries(root, options, visitor, heartbeat)` `:2464`, `is_relative_ancestor :1773`, `compare_depth_first_paths :1787`, `sort_collected_depth_first :1801`, `is_under_pruned_relative_dir :1806`, `root_device_id :1816`, `is_path_on_root_file_system :1838`, `supports_cheap_size_hints :2994`, `collect_entries` cache recheck; `CollectedEntry { path, file_type, mtime, size, depth? }` `:1724-1764` (`absolute_path`, `depth`, `is_file`, `is_dir`); `CollectedEntries :1910`; `Entry<'a> :1918`; `DirectoryError :1937`; `PreDescendDecision :1946`; `EntryVisitor` trait `:1997`; `WalkError<E> :2170` (`Interrupted`, `InvalidData{path,message}`, other); `WalkOutcome { entries, stats, backend }` `:535-543`; `WalkStats :522`; `FileCandidate :475-494`.
- `cache.rs` public: `cache_ttl_ms :80`, `empty_recheck_ms :85`, `max_cache_entries :90`, `walk_workers :98`, `with_walk_pool :103`, `should_parallelize :117`, `parallel_for_each :122`, `parallel_for_each_init :138`, `normalize_relative_path :174`, `contains_component :189`, `should_skip_path(path, mentions_node_modules)` `:199`, `classify_file_type :230`, `resolve_search_path :242`, `collect_entries (cached) :313`, `invalidate_path :330`, `invalidate_path_string :342`, `invalidate_all :364`.
- Tests: `tests/parallel.rs`, `tests/perf.rs` (not run).

### 14.3 `crates/pi-ast`
- Root `src/lib.rs:1-8`: modules `block`, `language`, `map`, `ops`, `parse_cache`, `summary`; reexports `LanguageCapability, SemanticOp, SupportLang, semantic_matrix`.
- Features `Cargo.toml:12-84`:
  - `core-grammars` (`:14-28`) = 12: `tree-sitter-bash`, `c`, `cpp`, `go`, `javascript`, `json`, `md`, `python`, `rust`, `toml-ng`, `typescript`, `yaml`.
  - `full-grammars` (`:33-79`) = core + remaining ~40.
  - **`android-grammars = ["core-grammars", "dep:tree-sitter-kotlin", "dep:tree-sitter-java"]`** `:83` (comment `:80-82`: Android ships core set + Kotlin/Java only; `full-grammars` off so other grammar crates never enter APK).
  - `default = ["core-grammars", "full-grammars"]` `:84`. `aragent-android` selects `default-features=false, features=["android-grammars"]` (`aragent-android/Cargo.toml:28`).
- Language: `pub enum SupportLang` `src/language/mod.rs:270` with all variants (Astro, Bash, C, Cmake, Cpp, CSharp, Dart, Clojure, Css, Diff, Dockerfile, EmacsLisp, Elixir, Erlang, Fortran, Go, Graphql, Haskell, Hcl, Html, Ini, Java, JavaScript, Json, Just, Julia, Kotlin, Lua, Make, Markdown, Nix, ObjC, Ocaml, Odin, Php, Powershell, Proto, Python, R, Regex, Ruby, Rust, Scala, Solidity, Sql, Starlark, Svelte, Swift, Toml, Tlaplus, Tsx, TypeScript, Verilog, Vue, Xml, Yaml, Zig); `SemanticOp` `:382`, `SemanticOp::ALL: [Self;11] :398`; `LanguageCapability` `:445`; `is_available(self)` `:471` (compiled-out variants panic if parsed; callers check before parsing); `canonical_name :483`; `from_alias :545`; `from_path :553`; `from_path_unconditional :559`; `extensions :564`; `sorted_aliases :568`; `capabilities :576`; `semantic_matrix :656`.
- `ops.rs`: reexports `ast_grep_core::matcher::Pattern :11`; `AstMatchStrictness { ... } :18`; `AstMatch :41`; `MatchedFile :54`; `CompiledRewrite :60`; `resolve_strictness :66`; `supported_lang_list :71`; `resolve_supported_lang :75`; `resolve_language(lang: Option<&str>, file_path: &Path) -> Result<SupportLang> :81`; `is_supported_file(file_path, explicit_lang) -> bool :94`; `compile_pattern :101`; `compile_search_patterns(pat, language)` `:215`; `compile_rewrite_rules(ops, language)` `:240`; `type SourceAst = AstGrep<StrDoc<SupportLang>> :257`; `parse_source(source, language) -> SourceAst :261`; `tree_has_parse_error(ast) -> bool :267`; `collect_matches :272`; `collect_matches_in :279`; `rewrite_source :307`; `apply_edits :329`; `collect_matched_files :369`; `has_glob_syntax :422`.
- `map.rs` (declaration map + Aider-style ranked repo map): `MAP_MAX_SYMBOLS_PER_FILE = 200 :30`; `MapOptions { code, lang, path, max_symbols } :36`; `MapSymbol { kind, name, line } :49`; `MapResult { language, parsed, symbols, truncated } :59`; `map_supported_path(path) -> Option<SupportLang> :75`; `map_code(options) -> Result<MapResult> :80`; ranked API: `RankedSymbol { kind, name, line, refs } :627`; `RankedFile { path, parsed, score, symbols, used_tags } :637`; `RepoMapRanking { files, symbol_truncated, per_file_truncated } :650`; `RepoMapOptions { max_symbols /*default 2000*/, per_file_symbols /*200*/, chat_files, mentioned_idents } :658` (+ Default `:669-690`); `RepoMapBuilder` `:695` with `new(options) :704`, `add(&mut self, path: &str, code: &str, language: SupportLang) :717` (tags first, fallback declaration map; source text dropped), `finish(self) -> RepoMapRanking :783`; `has_tag_query(language) -> bool :962`; `repo_map_supported_path(path) -> Option<SupportLang> :989`.
- `summary.rs`: `DEFAULT_MIN_BODY_LINES 4 :11`, `DEFAULT_MIN_COMMENT_LINES 6 :12`; `SummaryOptions { code, lang, path, min_body_lines, min_comment_lines, unfold_until_lines, unfold_limit_lines } :15-37`; `SummarySegment { kind: "kept"|"elided", start_line, end_line, text } :40-49`; `SummaryResult { language, parsed, elided, total_lines, segments } :52-63`; `summarize_code(options) -> Result<SummaryResult> :163` (parse cached; root error → unparsed; BFS unfold).
- `parse_cache.rs` exists (parse cache used by map/summary via `parse_cached`); `block.rs` exists.

### 14.4 `crates/pi-vcs`
- Root `src/lib.rs`: modules `error`, `git`, `types` `:14-16`; reexports `Error, Result`, `types::*` `:23-24`; `pub struct Repo(Arc<git::GitRepo>) :28`.
- `Repo` facade methods (`lib.rs`): `root() -> &Path :32`, `primary_root() -> PathBuf :37`, `prefix_of(&Path) -> Option<String> :42`, `label()` current branch `:47`, `head_id()` `:52`, `status_summary() -> Result<StatusSummary> :57`, `status_porcelain(&StatusOptions) -> Result<String> :62`, `diff_text(&DiffOptions) -> Result<String> :67`, `changed_files(&DiffOptions) -> Result<Vec<String>> :72`, `numstat(&DiffOptions) -> Result<Vec<NumstatEntry>> :77`, `uncommitted_diff(&[String]) -> Result<String> :82` (unborn HEAD handles staged+unstaged; else diff vs HEAD), `log_subjects(usize) :103`, `log_onelines(usize) :108`, `commit_details(rev) -> Result<CommitDetails> :113`, `ls_files(others, exclude_standard) :118`, `watch_target() -> PathBuf :123`, `create_checkpoint(session, turn_seq) -> Result<String> :132`, `restore_checkpoint(token) :138`, `as_git() -> &Arc<git::GitRepo> :143`. Free fns: `detect(dir) :151`, `detect_with_git_bin(dir, Option<PathBuf>) :157` (`Ok(None)` outside repo).
- `GitRepo` (`git/mod.rs:41-...`): `discover :70`, `discover_with_git_bin :80`, `require :90`, `require_with_git_bin :95`, `git_bin() -> Option<&Path> :101`, `info() -> &GitRepoInfo :106`, `root() :111`, `primary_root() :116`, `linked_worktree() -> Option<LinkedWorktree> :137`, `is_linked_worktree() -> bool :149`, `is_reftable() -> bool :155`, `prefix_of :162`; free `discover_info :167`; `GIT_BIN_ENV = "PI_GIT_BIN" :35`; `resolve_git_bin(explicit) :303`, `resolve_git_bin_from :316`. `git/mod.rs:24-26` reexports `cli::{COMMAND_TIMEOUT, NETWORK_TIMEOUT, OUTPUT_LIMIT_BYTES, SYNC_TIMEOUT, clone}`, `mutate::detach_git_dir`, `patch::{join_patches, validate_hunk_selections}`.
- Read ops (`git/read.rs`, all `GitRepo` `impl` at `:19`): `head() -> Result<HeadState> :21`; `head_sha :47`; `current_branch :52`; `default_branch :60`; `resolve_ref :78`; `ref_exists :98`; `tags_at :103`; `list_branches(all) :144`; `is_dirty :180`; `status_porcelain :226`; `status_summary :368`; `config_get :391`; `remote_list :403`; `remote_url :427`; `worktrees :442`; `log_subjects :484`; `log_onelines :500`; `rev_list_range :523`; `rev_list_touching(rev,file,limit) :555`; `commit_details :593`; `ls_files :640`; `ls_tree :698`; `submodule_paths :740`; `show_blob(spec, max_bytes) -> Result<ShowResult> :762`; `lfs_media_dir :786`; `head_watch_target :802`. Mutations (`git/mutate.rs`): `create_checkpoint :398`, `restore_checkpoint :414`, `CHECKPOINT_REF_PREFIX :32`, `detach_git_dir` (via mod reexport), plus commit/apply/reset/restore/clean paths in file. CLI only: `GitRepo::push :441`, `fetch :467`, `clone :492` (async).
- **Clone SHA validation status:** `clone(url, target_dir, options: &CloneOptions, cancel: Option<CancellationToken>) -> Result<()>` `git/cli.rs:492-560`: `validate_clone_options(options)` before any FS/subprocess side effect (`:498`); `resolve_git_bin(None)` + missing-git error (`:499-502`); target absolute, create parent, records preexisting target (only removes created destination on failure; `:503-511, :535-539`); `shallow = options.sha.is_none()` (`:512`) — sha forces full clone so non-tip commit can be checked out; optional `--branch <ref>` + `--single-branch` (`:518-524`); on `Some(sha)` runs `git checkout <sha>` and on failure removes newly created dest + returns `Error::backend("git clone", "failed to checkout SHA {sha} in cloned repository {url}")` (`:542-558`). `validate_clone_sha` `:575-591`: rejects leading `-` (`"refusing clone SHA starting with '-'"`); requires exactly 40 or 64 hex chars (`"invalid clone SHA (expected 40 or 64 hex characters)"`); `validate_clone_ref_name` `:595-604`: nonempty, no leading `-`, no `..`, no control/whitespace. Tests `:619-693` (`clone_sha_requires_full_hex_and_rejects_option_like_values`, bad-sha backend error test). So **clone SHA validation is landed** (strict full 40/64 hex, option-injection guard, ref-name guard, non-shallow when sha).
- `git/open.rs`: lazy gitoxide handle management; `GitRepo` opens `gix::ThreadSafeRepository` isolated from ambient `GIT_DIR`/`GIT_INDEX_FILE`, honors user/system config for identity/diff; reftable never opened via gix, routed to CLI (doc `:1-16`; `impl GitRepo :17`).
- `git/cli.rs`: CLI is deliberately restricted to credential-bound network transfers (clone/fetch/push) and reftable ref access (`:1-13`); hardened runner contract: noninteractive env, `GIT_TERMINAL_PROMPT=0`, askpass rejection, LC_ALL handling, `--no-optional-locks` reads, fsmonitor/untracked-cache disabled, ambient `GIT_DIR` family stripped, bounded output, deadline + SIGTERM→SIGKILL via tokio; timeouts `COMMAND_TIMEOUT = 5 min :31`, `NETWORK_TIMEOUT = 30 min :34`, `SYNC_TIMEOUT = 5s :37`, `OUTPUT_LIMIT_BYTES = 8 MiB :39`; `CliOutput::into_checked :60`; `GitRepo::push :441`, `fetch :467`, `clone :492`; retryable classification helper? (not deep).
- `types.rs`: `StatusSummary :11`, `GitRepoInfo :23`, `HeadState :43` (`Ref {ref_name,branch,commit?}` / `Detached {commit?}`; accessors `commit :62`, `branch :69`), `LinkedWorktree :79`, `WorktreeEntry :88`, `CommitAuthor :101`, `CommitDetails { sha, parents, author, date, message } :112`, `NumstatEntry :125`, `DiffOptions { cached, base, head, files, context, binary } :141`, `UntrackedMode :159`, `StatusOptions :171`, `CommitOptions :182`, `HunkSpec :195`, `HunkSelection :211`, `HunkSelectionError :221`, `ApplyOptions :230`, `ResetMode :244`, `RestoreOptions :256`, `CleanOptions :269`, `PushOptions :280`, `CloneOptions { url?, target?, ref_name, sha: Option<String>, timeout } :291-305` (sha doc `:298-299`: pins commit, forces full clone), `DetachGitDirResult :309`, `ShowResult :320` (`bytes`, `truncated`).
- `error.rs`: `Error` enum `:14` with variants incl `NotARepository`, `RefNotFound`, `ObjectNotFound`, `EmptyCherryPick`, `Conflict`, `PatchFailed`, `Cli`, `CliTimeout`, `Io`, `Backend { context, .. }`, `Unsupported`, `Unavailable`, `Canceled`; `kind()` classification `:128+`.
- **`Jj` API status:** **none** — no `jj` module/file under `crates/pi-vcs/src` (`find ... -iname '*jj*'` empty); no `Jj` type or `.jj` handling in pi-vcs (`.jj` only appears in pi-walker ignore-state detection at `pi-walker/src/lib.rs:3033`). pi-vcs is git-only (`gix` + git CLI).
- **gix version/features:** workspace root `Cargo.toml:267-284`: `gix = { version = "0.91", default-features = false, features = ["attributes","blob-diff","dirwalk","excludes","index","max-performance","merge","revision","sha1","sha256","status","worktree-mutation"] }`; `gix-fs = "1.0.0"` `:284`; comment `:267-269` no transport/credential features; network ops shell out to git CLI for auth parity. `pi-vcs/Cargo.toml` deps: `gix.workspace`, `gix-fs.workspace`, `pi-sys.workspace`, `thiserror`, `tokio`, `tokio-util`; dev `tempfile`.
- Other pi-vcs files present: `git/{mod,cli,diff,mutate,open,patch,read}.rs`.

### 14.5 `crates/pi-sys` (present)
- `src/lib.rs:1-16`: leaf crate (no internal pi-* deps, no kernel sandboxing; that is pi-iso); modules `dir`, `env`, `process`; reexports `EntryId, OwnedDir`, `AGENT_ENV_ALLOWLIST, EnvProfile, is_inherited_env, platform_env, utf8_env_vars`, `KILL_SIGNAL, PipeDrain, TERM_SIGNAL, configure_new_process_group_std, configure_new_process_group_tokio, drain_pipes_bounded, is_self_process_group, kill_process_group`.
- `dir.rs`: `EntryId` `:19` (`from_file :26`, `from_path_nofollow :40`); `OwnedDir` `:84` (`open_root :94`, `id :119`, `stat_nofollow :138`, `open_dir_nofollow :166`, `mkdir_and_open :193`, `open_create_new :219`, `link_from_path :247`, `unlink_file :272`, `unlink_file_if_id :290`, `rmdir :306`, `rmdir_if_id :324`) — directory-handle-anchored `O_DIRECTORY|O_NOFOLLOW` ops.
- `env.rs`: `AGENT_ENV_ALLOWLIST :24`; `is_inherited_env :43`; `utf8_env_vars :51`; `platform_env :63`; `EnvProfile { StrictAllowlist?, Explicit(Vec<(String,String)>) } :83` (`apply_std :92`, `apply_tokio :105`).
- `process.rs`: `TERM_SIGNAL = 15 :7`, `KILL_SIGNAL = 9 :10`; `is_self_process_group :18`; `kill_process_group(pgid, signal) -> bool :37`; `configure_new_process_group_std :56`; `configure_new_process_group_tokio :67`; `PipeDrain` (`:97` unix / `:263` fallback) with `new`, `poll(slice)`, `is_eof`, `into_buffers`; `drain_pipes_bounded :415`. Plain kill(2)/getpgrp(2), no pidfd (doc `:1-5`). Android-safe.

### 14.6 `crates/pi-iso` (present)
- `src/lib.rs:1-42` module doc: cross-platform isolation PAL; gives writable "merged" view of read-only "lower" tree: macOS APFS clonefile, Linux overlayfs with fuse-overlayfs fallback, Windows ProjFS, Rcopy cross-platform fallback (`git worktree` if lower is git repo else recursive copy); diff delegates to git diff when merged is git repo else plain walk.
- Modules present: `apfs.rs`, `btrfs.rs`, `diff.rs`, `fsutil.rs`, `lib.rs`, `linux_reflink.rs`, `overlayfs.rs`, `projfs.rs`, `rcopy.rs`, `windows_block_clone.rs`, `zfs.rs`. Reexports `diff::{ChangeKind, Diff, FileChange, plain_diff_blocking}`, `rcopy::{DEFAULT_RCOPY_MAX_BYTES, RCOPY_MAX_BYTES_ENV}` `:41-42`.
- Public API: `BackendKind` `:49` (`as_str :73`, `from_str :92`, `native :109`); `ProbeResult { available, reason? }` `:157` (`available :163`, `unavailable :167`); `IsoError { Unavailable, Other }` `:179` (`unavailable :185`, `other :189`, `is_unavailable :193`, `message :197`); `IsoResult<T> :212`; `symlink_escapes(root, link)` `:265`; `trait IsolationBackend: Send + Sync :327` (start/stop/probe/diff etc); `default_backend() :355`; `backend(kind) :368`; `backend_kind() :382`; `auto_order() :391`; `Resolution :419`; `resolve(preferred: Option<BackendKind>) -> Resolution :440`. `diff.rs`: `Diff { changes: Vec<FileChange>, ... } :31` (`is_empty :36`, `unified_text :43`), `FileChange :65`, `ChangeKind { Added, Modified, Removed } :72`, `default_diff(lower, merged) :79`, `plain_diff_blocking :258`; `fsutil.rs` shared primitives. Note: `aragent-android` does **not** depend on `pi-iso` directly (`aragent-android/Cargo.toml` deps list has no `pi-iso`; workspace root `Cargo.toml:294` lists it as workspace dep for other crates).

---

## 15. Pass-2 verification log (anchors re-checked; no builds/tests)

Re-verified by re-reading/grep in this session (every cited anchor/constant/count):
7. `router.rs` reads `:1-180,:180-470,:464-660,:646-875,:875-1170,:1166-1460,:1525-1580`; key anchor grep exact `:27,42,56,99,103,108,110,152,182,212,232,304,337,361,393,432,464,473,512,572,589,604,627-644,646,657,712,763,790,805,822,876,905,989,1051-1053,1088,1106,1139,1147,1166,1172,1200,1206,1227,1280,1346,1399`; grep `"off"|"disabled"|thinking` confirms no off→none mapping in router (only eval env `port.rs:51`); `router/tls.rs` full 91 lines verified; `router/sse*` key anchors for sse.rs `:17,20,24,44,65,73,75-77`, framing `:18,251,270,348,408,438,505,518,575,674`, accumulator `:136,179,193,201,211,324,375,379,393,515`, usage `:11,61,75,105,317`.
10. `store.rs` reads `:1-140,:139-214,:175-215,:180-450,:451-542`; `journal.rs` reads `:180-240,:211-270,:270-520,:819-955`; `meta.rs` `:1-340`; `blob.rs` `:1-305`; `displays` grep in store files zero; budget constants grep exact `bridge.rs:30,40,43,201,680-683,695,699`, `domain.rs:387,390,545-594,596,605,642,649,655,703`, `ports.rs:47,473,484,1340,1413,1551,1635,1657,1705,1732,1783`.
12. Absence check `find crates/aragent-android -name '*fastproot*' -o -name '*linux_shell*' -o -name 'mcp.rs' -o -name 'web_fetch.rs' -o -name 'skills.rs'` → no output; `grep -rnE "fastproot|linux_shell|web_fetch|Mcp|mcp|Skills|skills|WebFetch"` in android src/Cargo → no output.
15. Counts: `crates/aragent-android/src` ~23,104 lines across §0 files; `jni.rs` exports 5; `eval_kernel` non-pycache files 12; `SessionMeta` fields 11; `prelude_core.py` 14 top-level defs; `runner.py` 27 top-level defs/classes; `languages.rs` tests assert removed names.

**Unverified / caveats:**
- No compile/test/runtime execution was performed per constraint; all behavior statements derive from source text at the main tree snapshot. `[INFERENCE]` items: (a) `Bridge`/Kotlin dynamic end-to-end behavior of background prompts is inferred from adapter code + doc comments + tests in source, not executed; (b) `libaragent_py.so` executable resolution assumes host app provisions that path in `PATH` or `PYTHONHOME` (code path verified; actual APK provisioning outside this pack's frozen scope); (c) slice C merge impact on `SessionSnapshot`/event shapes is not determinable from main tree (UI slice in another worktree); backend adapter files have no local modifications in main working tree.
- `crates/pi-agent` (read-only donor) contains its own eval bridge/magic implementation; it was not audited beyond module cross-references; Android uses only the extracted pure-Python `eval_kernel`.
- `fastproot.rs`, `linux_shell.rs`, `mcp.rs`, `web_fetch.rs`, `skills.rs` are confirmed absent in `crates/aragent-android`; if host/other modules elsewhere in repo define similarly named tasks they are outside assigned adapter source set.
