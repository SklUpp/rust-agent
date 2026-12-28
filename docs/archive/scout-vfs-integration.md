---
title: "Scout VFS integration dossier"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "разведка VFS закрыта; реализация — Блок 4 (ArtifactStore/InternalUrlRouter)"
domain: core
---

# Scout dossier: VFS / internal-URL integration

Method note: no bash/git tool available to this scout; §1 commit history derived from `.git/logs/HEAD` (reflog), not `git log`. Upstream = `~/omp-ts-latest`, HEAD `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` (`.git/logs/HEAD:-1` of that tree). All other anchors re-verified in pass 2.

## 1. ~/rust-agent HEAD

### 1.1 What landed in 2.4 / 2.5 (ranges per `docs/contracts/execution-contract.md:219`)

| PR | Range (contract) | Named commits (reflog `.git/logs/HEAD`) |
|---|---|---|
| 2.4 | `cb93ba5d..665ef4ecee` (`execution-contract.md:219`) | `docs(hashline): document divergence…` (8c16c924), `feat(agent): add ttsr_injection event and context overflow error code` (cb93ba5d), `fix(android): strict bounded read and sorted candidates for ast_edit` (da99ce99), `feat(engine): add compaction single-flight guard and overflow retry` (e53bcd05), `fix(pluginhost): exclude android from native loader build tag` (fef1e586) — `.git/logs/HEAD:1647-1658` |
| 2.5 | `631e69ba..80c6350e` + `8c00d5d3..32801670` (`execution-contract.md:219`) | `feat(edit): thread snapshot store through hashline engine` (c46c63e9) `.git/logs/HEAD:1676`; `feat(android): add git port over pi-vcs for workspace repos` (1371f283) `.git/logs/HEAD:1679`; `fix(pr25): WP-1b/WP-4 review findings` (591784ac) `:1682`; `docs: sync PR 2.5 landing across plan, contract and D83` (31fb240e) `:1686`; plus `fix(snapshot): align default store cap with low-RAM profile` (d44c24d2), `fix(ci): gix-fs direct dep…` (8c00d5d3) — `.git/logs/HEAD:1687-1692` |
| — | Post-2.5 tail still in range | `feat(audit): Post-Wave-2 hardening — typed ParsedArgs…` (9e2a0891), chat-UI batches — `.git/logs/HEAD:-80` tail |

Scope summary (contract, same line): 2.5 = `SnapshotStore` (8/24 MiB by RAM profile), seen-line minting in `read`, post-commit publish in `edit/apply_patch/write/ast_edit`, `GitPort` over `pi-vcs` (gix 0.91) (`execution-contract.md:219`).

### 1.2 New ports / stores (post-2.4/2.5)

| name | signature | file:line | portable? |
|---|---|---|---|
| `GitPort` | `pub trait GitPort: Send+Sync` — `repo_info() -> Result<Option<RepoInfo>>`, `status() -> Result<RepoStatus>`, `diff(&GitDiffRequest) -> Result<String>`, `log(&GitLogRequest) -> Result<Vec<GitCommit>>`, `read_blob(rev,path) -> Result<Vec<u8>>`, `tracked_and_changed_files() -> Result<Vec<String>>`, `create_checkpoint(&CheckpointRef)`, `restore_checkpoint(&CheckpointRef)` | `crates/aragent-engine/src/ports.rs:1551-1572` | yes — plain engine types, doc: "no gix types in the engine" (`ports.rs:1547-1550`); `UnavailableGitPort` default |
| `WorkspaceBundle.git` | `pub git: Arc<dyn GitPort>` field | `crates/aragent-engine/src/ports.rs:1617-1625` | yes |
| `SnapshotStore` | `pub struct SnapshotStore { inner: Mutex<Inner> }`; `new()`, `with_capacity(max_total_bytes)`, `record(path,text,seen_lines)->Option<String>`, `record_with_raw(path,raw,text,seen_lines)`, `record_shared_raw(…Arc<[u8]>…)` | `crates/aragent-engine/src/edit_core/hashline/snapshot.rs:223-275`; re-export `ports.rs:40`, cap const `ports.rs:47` (`8*1024*1024`) | yes — `std::sync::Mutex`+`Arc` only |
| `StagingStore` | `pub struct StagingStore { inner: Mutex<StagingInner> }`; `new()`, `generation()`, `len()`, `snapshot()`, `newest_with_generation()`, `stage(label,files)->u64`, `take_newest()`, `finish_resolve(started_generation,failed_files)->bool`, `clear()`; cap `STAGING_STORE_CAP: usize = 4` | `crates/aragent-engine/src/tools/ast_edit.rs:16,69-170`; re-export `ports.rs:44` | yes — defined in `tools/ast_edit.rs`, not `ports.rs` |
| `Workspace` (existing seam) | `read_text(path,offset,limit)`, `read_ranges`, `read_whole`, `write_text`, `write_text_with_mode`, `edit_text`, `remove_file`, `file_mode`, `root()`, `guest_mount()` | `crates/aragent-engine/src/ports.rs:484-620` | yes — this is the port a VFS must slot behind |

### 1.3 `VirtualWorkspace` (`crates/aragent-engine/src/edit_core/virtual.rs`)

`pub(crate)` only — not public API. Module doc: prepare-all staging over `Workspace`, trait unchanged (`virtual.rs:1-16`).

| signature | file:line |
|---|---|
| `pub(crate) struct VirtualWorkspace<'a> { workspace: &'a dyn Workspace, cancel: CancelSignal, staged: Vec<StagedFile> }` | `virtual.rs:93-98` |
| `pub(crate) fn new(workspace: &'a dyn Workspace, cancel: CancelSignal) -> Self` | `virtual.rs:100` |
| `pub(crate) fn root(&self) -> Option<&Path>` | `virtual.rs:105` |
| `pub(crate) async fn probe(&mut self, path: &str) -> Result<Probe>` | `virtual.rs:117` |
| `pub(crate) async fn load(&mut self, path: &str) -> Result<&DecodedText>` | `virtual.rs:176` |
| `pub(crate) async fn exists(&mut self, path: &str) -> Result<bool>` | `virtual.rs:196` |
| `pub(crate) async fn create(&mut self, path: &str, content: DecodedText) -> Result<()>` | `virtual.rs:202` |
| `pub(crate) async fn delete(&mut self, path: &str) -> Result<()>` | `virtual.rs:215` |
| `pub(crate) fn set_working(&mut self, path: &str, working: Option<DecodedText>) -> Result<()>` | `virtual.rs:231` |
| `pub(crate) fn working(&self, path: &str) -> Option<&DecodedText>` | `virtual.rs:242` |
| `pub(crate) fn after_text(&self, path: &str) -> String` | `virtual.rs:251` |
| `pub(crate) async fn commit(self) -> Result<CommitReport, CommitFailure>` | `virtual.rs:316` |

### 1.4 Tool `path`/`sub_path` intake points (`crates/aragent-engine/src/tools/`)

| tool | fields parsed | resolution point | file:line |
|---|---|---|---|
| read | `path`, `offset`, `limit` (`ensure_only_keys`, `required_nonempty_str(args,"path")`); `;`-list split; inline `:sel` via `split_read_target` | `parse_read_request` → `split_read_target(raw)` (last `:`; non-selector suffix ⇒ literal path) | `read.rs:165-200` (split), `read.rs:224-260` (parse) |
| write | `path`, `content`; `xd://<tool>` prefix peeled | `parse_write_args` | `write.rs:111-133` |
| edit | `path`, `old`, `new`, `edits`, `input` (hashline `path` optional) | `parse_form` | `edit.rs:34-53` |
| apply_patch | patch text (paths inside patch body, not a `path` arg) | `parse_patch_arg -> resolve_patch_input`, then `parse_patch` | `apply_patch.rs:122-127,155-165` |
| glob | `pattern` (required), `path` (optional root, `;`-list) | `validate`/`execute`: `split_path_list(optional_str(args,"path"))` → `file_search.list_files(pattern, root, …)` | `glob.rs:56-60,76-95` |
| grep | `pattern`, `path` (optional root, `;`-list) → `GrepRequest.sub_path` | `validate` keys; execute loop `split_path_list(...)` → `file_search.grep_text(&request)` | `grep.rs:162-185,205-230` |
| ast_grep | `pat`, `path` (optional root, `;`-list), `skip` | `validate`/`execute`: `split_path_list(optional_str(args,"path"))` → `file_search.ast_grep_text(pat, root, …)` | `ast_grep.rs:92-97,115-135` |
| ast_edit | `ops`, `paths` (array) | `prepare`: `parse_ast_edit_ops` + `parse_ast_edit_paths` → `ParsedArgs::AstEdit{ops,paths}` | `ast_edit.rs:239-252` |

Engine-side selector grammar already exists: `parse_line_ranges(selector) -> Result<Option<Vec<LineRange>>>` (`ports.rs`, doc: `` `None` when any chunk is not selector-shaped (the whole string is then a literal path) ``) and `validate_read_range`/`read_window` (`ports.rs:180-230` approx).

## 2. In-tree URL-router donors

Core: `crates/pi-agent/src/tools/internal_urls.rs`. Analogues: `crates/aragent/src/skill_protocol.rs`, `crates/aragent/src/memory_protocol.rs`.

| name | signature | file:line | portable? |
|---|---|---|---|
| `InternalUrl` | `pub struct InternalUrl { pub scheme: String, pub href: String, pub host: String, pub path: String }`; `pub fn parse(input: &str) -> Option<Self>` | `internal_urls.rs:67-90` | yes |
| `scheme_of` | `pub fn scheme_of(raw: &str) -> Option<String>` — first `://`, scheme `[a-zA-Z][a-zA-Z0-9+.-]*`, lowercased | `internal_urls.rs:95-110` | yes |
| `ResolveContext` | `pub struct ResolveContext { pub cwd: PathBuf, pub session_file: Option<PathBuf>, pub local_roots: BTreeMap<String,PathBuf>, pub signal: CancellationToken }` | `internal_urls.rs:195-203` | mostly — `CancellationToken` is `pi-agent` (`use crate::CancellationToken`, `:24`) |
| `ProtocolHandler` | `pub trait ProtocolHandler: Send+Sync { fn scheme(&self)->&str; fn immutable(&self)->bool; fn writable(&self)->bool; async fn resolve(&self,url:&InternalUrl,context:&ResolveContext)->Result<InternalResource,String>; async fn write(…&WriteContext)->Result<(),String> }` | `internal_urls.rs:218-245` | yes (with `async_trait`) |
| `InternalUrlRouter::register` | `pub fn register(&self, handler: Arc<dyn ProtocolHandler>) -> Result<Option<Arc<dyn ProtocolHandler>>, String>` (reserved schemes refused) | `internal_urls.rs:355-365` | yes |
| `InternalUrlRouter::resolve` | `pub async fn resolve(&self, input:&str, context:&ResolveContext) -> Result<InternalResource,String>` | `internal_urls.rs:410-430` | yes |
| `InternalUrlRouter::write` | `pub async fn write(&self, input:&str, content:&str, context:&WriteContext) -> Result<(),String>` | `internal_urls.rs:435-455` | yes |
| `RESERVED_SCHEMES` | `["agent","artifact","history","issue","local","mcp","mcp-prompt","pr","security","ssh"]` | `internal_urls.rs:49-50` | yes |
| `ArtifactUrlHandler` | `pub struct ArtifactUrlHandler;` impl `ProtocolHandler::resolve` at `:290`; `artifact_roots(&ResolveContext)->Option<Vec<PathBuf>>`, `parse_artifact_id(&InternalUrl)->Result<&str,String>` | `internal_urls_artifact.rs:40,102,114,278,290` | partial — `std::fs` direct reads (`:28-33`), cap 8 MiB |
| `AgentUrlHandler` | `pub struct AgentUrlHandler;` `agent_roots(&ResolveContext)->Vec<PathBuf>`, `parse_target(&InternalUrl)->Result<AgentTarget,String>` | `internal_urls_agent.rs:43,52,106,188,200` | partial — session-root FS reads |
| `SkillUrlHandler` | `pub struct SkillUrlHandler { snapshot: SkillSnapshot }`; `impl ProtocolHandler` resolve at `:66` | `crates/aragent/src/skill_protocol.rs:29-39,57-66` | no as-is — depends on `crate::skills::{SkillEntry,SkillSnapshot}` (`:33`) |
| `MemoryUrlHandler` | `pub struct MemoryUrlHandler { agent_dir, backend: MemoryBackend, session_id, embedding }`; resolve `:254`, write `:212` | `crates/aragent/src/memory_protocol.rs:36-65,197-254` | no as-is — `crate::{autolearn::MemoryBackend, local_memory, memory_embeddings, memory_store}` (SQLite-backed, `:40-47`) |

Parser capabilities: hierarchical `scheme://host/path` only; colons after first `://` preserved in host/path (`skill://plugin:name`) (`internal_urls.rs:65,79-90`); sub-path = `InternalUrl.path` from first `/` after authority. No query/fragment struct fields.

Router construction installs built-ins `local, artifact, agent, ssh, mcp, mcp-prompt, issue, pr` (`internal_urls.rs:285-310`) — `ssh` shells to native OpenSSH (module doc `:12-14`), `mcp` uses process-wide registry (`:490-500`). Legacy consumers: `supervisor.rs:35,632,892`, `tools/read.rs:63,414`, `tools/mod.rs:58,2045` (`InternalUrl::parse(path)`), `aragent/src/acp/session.rs:371`.

**Portability verdict:** take `InternalUrl`/`scheme_of`/`ResolveContext`/`ProtocolHandler`/`InternalUrlRouter` core (`internal_urls.rs:52-460`); cut `CancellationToken` → engine `CancelSignal` (`ports.rs` watch receiver), drop built-in `ssh/mcp/issue/pr` handlers and `UrlScope::local_roots` FS coupling; `skill`/`memory` handlers stay in `aragent` (host crate), not engine.

## 3. Upstream OMP `~/omp-ts-latest` (HEAD `a5437f9f`)

### 3.1 `crates/vfs`

Deps (`crates/vfs/Cargo.toml:13-24`): `async-trait`, `parking_lot`, `tokio`, `tokio-util`; unix: `libc`, `xattr="1.7"`; windows: `winreg`, `windows-sys`. No `no_std` (crate root `lib.rs:1-32` is doc-only; `provider.rs:3-9` uses `std::{ffi,fmt,io,path}`).

| name | signature | file:line | portable? |
|---|---|---|---|
| `FileSystem` | `pub trait FileSystem: Send+Sync+fmt::Debug+'static { fn is_native_local(&self,&Path)->bool; async fn backing_path(…); fn for_cleanup(…); async fn open(&self,path:&Path,options:&OpenOptions)->io::Result<File>; async fn metadata(…); async fn symlink_metadata(…); async fn read_dir(…); async fn read/write/read_link/canonicalize/create_dir/create_dir_all/remove_file/remove_dir/remove_dir_all(…) }` — providers receive paths verbatim incl. `scheme://` URLs | `crates/vfs/src/provider.rs:32-140` | trait shape yes; crate no (tokio runtime + `block_in_place` contract `lib.rs:20-28`, libc/xattr unix deps) |
| `Fs` | `pub struct Fs`; `pub fn new(provider: Arc<dyn FileSystem>) -> Self`; `pub async fn read/read_to_string/write/read_dir/read_link(…)`; `pub fn drain_closes(&self)->io::Result<()>` | `crates/vfs/src/fs.rs:68,806,1118-1236,1727` | no as-is |
| `BlockingFs` | `pub struct BlockingFs` (sync twin) | `crates/vfs/src/fs.rs:97` | no as-is |
| lexical helpers | `absolute_path, join_path, parent_path, normalize_lexically, child_path, with_file_name, file_name, is_virtual_path, url_scheme, encode_segment, decode_segment, relative_path, canonical_host_path` — URL spelling preserved, segments percent-encoded | `crates/vfs/src/lib.rs:55-90` (re-exports) | yes — pure lexical, candidate for direct port |

Assessment: std+tokio+parking_lot, `async_trait`; not `no_std`/alloc-only. Android/Bionic: unix deps `libc`+`xattr` are the risk surface (`Cargo.toml:19-21`); the `FileSystem` trait + lexical helpers are the portable slice.

### 3.2 Internal URLs + `:` collision resolution

Files: `packages/coding-agent/src/internal-urls/{index,types,router,parse}.ts`, `packages/utils/src/read-selector.ts`, `packages/coding-agent/src/tools/read-selector.ts` (HEAD `a5437f9f`, `.git/logs/HEAD:-1`).

Types: `ResolveContext { cwd?, activeRepoRoot?, sessionFile?, sessionStorage?, sessionId?, agentRegistry?, settings?, signal?, linePage?, elicit?, … }` (`types.ts:300-343`); `ProtocolHandler { readonly spec: SchemeSpec; resolve(url,context?): Promise<InternalResource>; locate?(url,context?,options?): Promise<string\|null> }` (`types.ts:468-519`); `SchemeSpec.selectors: "lines"\|"none"\|"opaque"` (`types.ts:124-126`).

Exact algorithm when a string contains `:`:

1. **Scheme detection is `://`-anchored for registered handlers.** `extractUriScheme`: hierarchical `SCHEME_HOST_RE = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)/i` wins first (`parse.ts:13,38-40`). Opaque `scheme:rest` accepted only for MCP-resource fallback, guarded against: single-letter scheme (Windows drive), dot in scheme (`foo.ts:50`), selector-chain rest (`Makefile:12`, `README:raw:1-20`) via `SELECTOR_CHAIN_RE` (`parse.ts:14-24,41-52`).
2. **Selector peeling happens only for `selectors:"lines"` schemes.** `InternalUrlRouter.split(input)` = `splitInternalUrlSel(normalize(input), scheme => this.spec(scheme))` (`router.ts:270-275`); non-URL/unknown scheme passes through (`router.ts:272-274`).
3. **`splitInternalUrlSel`** (`packages/utils/src/read-selector.ts:107-145`): split scheme at `://` (`splitUrlScheme`, `:203-206`); if `spec.portAuthority && !rest.includes("/")` return unchanged (so `ssh://host:2222` port ≠ selector, `:118-120`); then loop from **last** `:`: stop if `colon < schemeEnd` (never cross `://`, `:124-126`); tail must match `INTERNAL_URL_SELECTOR_PART_RE` else stop (`:138-140`); unshift chunk, truncate. Compound lists fold (`local://7.log:20:40,85:100` → sel `20:40,85:100`) via `foldListColons` (`:128-136`). No chunks ⇒ input verbatim (`:142-144`).
4. **Plain filesystem paths** use `splitPathAndSel` (`read-selector.ts:152-195`): last `:` only, candidate must match `FILE_LINE_RANGE_RE` else whole string is the path (`:158-160`); `raw`/`conflicts` keywords and `path:raw:1-50` compounds handled (`:166-190`). Selector grammar itself: `parseSel`/`ParsedSelector` kinds `none|raw|conflicts|image|lines|tail` incl. `:-N` tail (`tools/read-selector.ts:6-14,55-90`).
5. **Literal filename containing a valid-looking selector** (e.g. `a:1-30` as a real name): mutating tools refuse — `peelWriteSelector` throws unless sel is whole-file (`raw|conflicts`), message prescribes percent-encoding `:` as `%3A` (`router.ts:284-298`); device-backed (`proc://`) refuse every selector (`:290-292`).
6. **Resolution order in `target()`**: `split` → `extractUriScheme(bare)` → registered handler requires `canHandle` (hierarchical only) else MCP-resource fallback → `parseInternalUrl(bare)` → `spec.backing==="file" && handler.locate` ⇒ `{kind:"file", path: located, sel}` else `{kind:"resource", url, sel}` (`router.ts:300-320`). `parseInternalUrl` tries `new URL()` then regex fallback preserving `rawHost`/`rawPathname`/`rawHref` (colon-in-host safe) (`parse.ts:55-104`).

## 4. Integration bottom line

- **Take the router core, not the handlers.** Port `InternalUrl`+`scheme_of`+`ResolveContext`+`ProtocolHandler`+`InternalUrlRouter::{register,resolve,write,can_handle}` from `pi-agent/src/tools/internal_urls.rs:52-460` into `aragent-engine`, replacing `crate::CancellationToken` with engine `CancelSignal` and dropping built-in `ssh/mcp/issue/pr` mounts (`internal_urls.rs:285-310`); leave `skill://`/`memory://` handlers in `aragent` (SQLite/snapshot deps, `memory_protocol.rs:40-47`, `skill_protocol.rs:33`).
- **Reuse the engine selector grammar, add the upstream peel order.** Engine already has `parse_line_ranges` literal-path fallback; adopt upstream `splitInternalUrlSel` semantics (`utils/read-selector.ts:107-145`): peel only for `selectors:"lines"` schemes, never cross `://`, `portAuthority` exception, `%3A` escape for literal colon filenames (per `router.ts:284-298`). Wire it at the same intake points listed in §1.4 (read selector today at `read.rs:165-200`).
- **VFS = trait + lexical helpers only.** From upstream `omp-vfs` take the `FileSystem` trait shape (`provider.rs:32-140`) and pure lexical path helpers (`lib.rs:55-90` re-exports); leave behind `Fs`/`BlockingFs` tokio facade, `parking_lot`, unix `libc`/`xattr`, windows deps (`crates/vfs/Cargo.toml:13-24`). Engine seam to implement it behind already exists: `Workspace` (`ports.rs:484-620`) + `VirtualWorkspace` staging (`virtual.rs:93-316`, `pub(crate)` — needs widening or an engine-internal adapter).
- **Blockers evidenced:** `VirtualWorkspace` is `pub(crate)` (`virtual.rs:93`); `SnapshotStore`/`StagingStore` already engine-resident (`snapshot.rs:223`, `ast_edit.rs:69`) so no new store needed; no bash/git available to this scout — commit ranges rest on reflog + `execution-contract.md:219`, verify with `git log --oneline c12685db..HEAD` before relying on counts.
