---
title: "Handoff Pack 1 — aragent-engine core (ports, protocol, domain, turn loop, tools, edit core)"
kind: archive
status: superseded
date: 2026-12-28
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "handoff-снапшот 2026-12-28; живое состояние — код и unified-план"
domain: core
---

# Handoff Pack 1 — `aragent-engine` core (ports, protocol, domain, events, turn loop, tools, edit core)

Tree: repo `~/rust-agent`, HEAD `478930f3` + local dirty files (`android/agent-app/.../AgentChatScreen.kt`, `strings.xml`, `scout-design-surface.md`, `scout-logging.md`) — none of which this pack touches.
State note: UI slices S (scroll) and D (sheets/composer) are merged in the MAIN tree described here. Slice C (cards/presentation) is in flight in another agent's worktree; UI card/presentation files (and any card-specific event consumers) will change on merge. This pack documents engine/protocol/domain/tool ports against the main tree as-is; engine surfaces should be stable across slice C, but re-check `android/agent-app`/`android/feature/*` consumers after merge (frozen zones, not deep-dived here).

Evidence discipline: every claim below is anchored to `file:line` in the main tree. Anything not present in the tree is marked **ABSENT** / **UNVERIFIED** explicitly rather than invented.

---

## 1. `crates/aragent-engine/src/ports.rs` — ports, tool contract, context, registry

### 1.1 Trait inventory (in file order)

`ports.rs` module layout: `mod folds; mod history; mod sanitize;` (ports.rs:20-22); re-exports:
- `folds` (ports.rs:25-29): `OpenSessionFold`, `fold_open_session`, `interrupted_tool_calls`, `interrupted_turns`, `journal_watermark`, `project_timeline`, `project_timeline_forked`, `session_stats`, `turn_summaries`, `turn_summaries_forked`; `pub(crate) use folds::add_usage` (ports.rs:24).
- `history` (ports.rs:30-35): `COMPACTION_SUMMARY_PREFIX`, `COMPACTION_SUMMARY_UNAVAILABLE`, `HistorySnapshot`, `MAX_PROMPT_RECORDS`, `PromptRecord`, `apply_history_event`, `compaction_summary_message`, `estimate_message_tokens`, `evict_oldest_prompt_records`, `history_from_events`, `history_snapshot_from_events`, `todo_phases_from_events`, `tool_result_text`.
- `sanitize` (ports.rs:36): `sanitize_history`, `sanitize_history_entries`.
- `SnapshotStore` re-export from `edit_core::hashline::snapshot` (ports.rs:40); `ByteEdit`, `ReadParsedTarget`, `StagedBatch`, `StagingStore`, `TargetKind` re-export from `tools` (ports.rs:44).
- Constants/types: `DEFAULT_SNAPSHOT_CAP_BYTES: usize = 8 * 1024 * 1024` (ports.rs:47); `pub type CancelSignal = tokio::sync::watch::Receiver<bool>` (ports.rs:49); `pub type DeltaCallback = Arc<dyn Fn(ModelDelta) + Send + Sync>` (ports.rs:50); `is_cancelled(&CancelSignal) -> bool` (ports.rs:53); `wait_cancelled(&mut CancelSignal)` (ports.rs:58-67).

**No `MemoryPort`, `SkillPort`, or `ArtifactPort` traits exist** anywhere in `crates/aragent-engine/src` or `crates/aragent-android` (grep for `MemoryPort|SkillPort|ArtifactPort` returned nothing). **No `ShellExecRequest` struct exists** either; `Shell` takes individual args (`exec`, `exec_with_progress`) and `EvalKernelRequest` is the only request struct for the kernel. Context assembly also has **no skills/memory index source** (see §8).

| Trait / type | Anchor | Signature (verbatim) |
|---|---|---|
| `EventSink` | ports.rs:69 | `pub trait EventSink: Send + Sync { fn emit(&self, event: crate::domain::AgentEvent); }` |
| `OpenedSession` | ports.rs:73-78 | `pub struct OpenedSession { pub header: SessionHeader, pub events: Vec<JournalEvent>, pub writer: Box<dyn SessionWriter>, pub corrupt: bool }` |
| `RewoundJournal` | ports.rs:87-91 | `pub struct RewoundJournal { pub events: Vec<JournalEvent>, pub text: String, pub prompt_id: Option<String> }` |
| `rewind_target` | ports.rs:97-113 | `pub fn rewind_target(events: &[JournalEvent], seq: u64) -> Result<(usize, String, Option<String>)>` — validates target user message; errors `InvalidRequest` when seq missing (`last seq N`) or non-`UserMessage`. |
| `SessionWriter` | ports.rs:115-137 | `#[async_trait] pub trait SessionWriter: Send { async fn append(&mut self, kind: EventKind) -> Result<JournalEvent>; async fn flush(&mut self) -> Result<()>; async fn truncate_before(&mut self, _seq: u64) -> Result<RewoundJournal> { …default Err Conflict… } }` |

`SessionWriter` durability contract (ports.rs:119-125): durable hosts write sync to page cache but **do not fsync per append**, except on critical kinds `turn.finished`, `session.compacted`; `flush` forces stable storage; power loss may drop last page. `truncate_before` validates before dropping any byte; corrupt read-only writers reject `Corrupt`; default returns `Err(ApiError::new(ErrorCode::Conflict, "session writer does not support rewind"))` (ports.rs:133-135).

| Trait / type | Anchor | Signature |
|---|---|---|
| `SessionLog` | ports.rs:139-162 | `#[async_trait] pub trait SessionLog: Send + Sync { async fn list(&self) -> Result<Vec<SessionSummary>>; async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader>; async fn open_writer(&self, session_id: &str) -> Result<OpenedSession>; async fn delete(&self, session_id: &str) -> Result<()>; async fn fork(&self, source_session_id: &str, new_session_id: &str, at_seq: Option<u64>) -> Result<SessionHeader>; async fn rewind(&self, session_id: &str, seq: u64) -> Result<RewoundJournal> { …default opens writer + truncate_before… } }` |
| `RewoundJournal` default rewind | ports.rs:156-159 | Default `rewind` opens writer briefly and calls `truncate_before`; active session rewinds via its actor instead. |

Read-window helpers shared by `read` tool and hosts:
- `validate_read_range(offset: Option<i64>, limit: Option<usize>) -> Result<()>` (ports.rs:168-189): `offset=0` error ("1-based… use offset 1 or selector :1"); negative offset + limit error; `limit=0` error.
- `read_window(total, offset, limit) -> Result<(usize, usize)>` (ports.rs:191-215): negative offset = last `|n|` lines; absent offset/limit = whole file.
- `slice_read_text(text, offset, limit) -> Result<String>` (ports.rs:217-250): `split_inclusive('\n')`; past-EOF returns explanatory message ("Line N is beyond end of file (M lines total)…").
- `LineRange { pub start: usize, pub end: Option<usize> }` (ports.rs:258-260); `new` rejects 0 and end<start (ports.rs:263-278); `single`; `selector` renders `N`, `N-M`, `N-` (ports.rs:281-289); `Display`.
- `parse_line_range_chunk` (ports.rs:310-363): forms `N`, `N-M`, `N-`, `N+K`, `N..M`, `N..`, optional leading `L`/`l` on either number; not-selector-shaped returns `Ok(None)` (literal path); invalid shaped chunk is error.
- `merge_line_ranges(&[LineRange]) -> Result<Vec<LineRange>>` (ports.rs:366-397): sort ascending, merge overlapping/adjacent, open-ended absorbs rest; empty input error.
- `parse_line_ranges(selector) -> Result<Option<Vec<LineRange>>>` (ports.rs:400-414): comma split; any non-shaped chunk => `Ok(None)`.
- `ReadRangeSlice { range: LineRange, content: String }` (ports.rs:416-420); `ReadRangesResult { total_lines: usize, slices: Vec<ReadRangeSlice> }` (ports.rs:426-430), `ranges()` (431-433), `content()` joins slices adding newline where missing (ports.rs:436-448).
- `slice_read_ranges(text, ranges) -> Result<ReadRangesResult>` (ports.rs:453-471).
- `WHOLE_FILE_READ_LIMIT: usize = 4 * 1024 * 1024` (ports.rs:473).
- `BoundedFile { Whole(String), TooLarge { limit: usize } }` (ports.rs:478-482).

#### `Workspace` (ports.rs:484-674) — every method

```rust
#[async_trait]
pub trait Workspace: Send + Sync {
    async fn read_text(&self, path: &str, offset: Option<i64>, limit: Option<usize>) -> Result<String>;                                   // 492
    async fn read_ranges(&self, path: &str, ranges: &[LineRange]) -> Result<ReadRangesResult> { …default merges + read_text + slice_read_ranges… } // 502
    async fn read_whole(&self, path: &str) -> Result<BoundedFile> { …default Whole(read_text(path,None,None))… }                          // 513
    async fn write_text(&self, path: &str, content: &str) -> Result<()>;                                                                  // 516
    async fn file_mode(&self, _path: &str) -> Result<Option<u32>> { Ok(None) }                                                           // 521
    async fn write_text_with_mode(&self, path: &str, content: &str, mode: Option<u32>) -> Result<()> { …default write_text… }            // 529
    async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()>;                                                           // 543 (legacy; new flows use edit_core)
    fn root(&self) -> Option<&Path> { None }                                                                                             // 547
    fn guest_mount(&self) -> Option<&str> { None }                                                                                       // 552
    fn temp_dir(&self) -> Option<&Path> { None }                                                                                         // 559
    async fn remove_file(&self, _rel: &str) -> Result<()> { …default Err Unavailable… }                                                  // 566
    async fn read_text_cancelled(&self, path: &str, offset: Option<i64>, limit: Option<usize>, cancel: CancelSignal) -> Result<String>;  // 577
    async fn read_ranges_cancelled(&self, path: &str, ranges: &[LineRange], cancel: CancelSignal) -> Result<ReadRangesResult>;           // 593
    async fn read_whole_cancelled(&self, path: &str, cancel: CancelSignal) -> Result<BoundedFile>;                                        // 608
    async fn write_text_cancelled(&self, path: &str, content: &str, cancel: CancelSignal) -> Result<()>;                                 // 618
    async fn edit_text_cancelled(&self, path: &str, old: &str, new: &str, cancel: CancelSignal) -> Result<()>;                           // 633
    async fn remove_file_cancelled(&self, rel: &str, cancel: CancelSignal) -> Result<()>;                                                // 649
    async fn external_context_files(&self) -> Vec<(String, String)> { Vec::new() }                                                       // 666
}
```

Semantics:
- `read_text` window rules mirrored by `validate_read_range`; hosts must not silently reinterpret `offset: 0`, negative+limit, or `limit: 0` (ports.rs:487-491).
- `read_ranges` default merges, reads whole, slices (ports.rs:499-508); filesystem hosts may override for streaming.
- `read_whole` default delegates to read_text; filesystem hosts override so oversized files report `TooLarge` (ports.rs:511-514).
- `file_mode` returns POSIX `mode & 0o7777`; `None` if host lacks POSIX modes (ports.rs:518-523).
- `write_text_with_mode` restores exact mode on rollback (ports.rs:526-540).
- `edit_text` legacy host-side exact-one replace; edit flows now use `EditEngine`/`VirtualWorkspace` (ports.rs:541-544).
- `root` absolute root; `guest_mount` guest POSIX mount root; `temp_dir` host temp dir for eval cell (ports.rs:545-564).
- `remove_file` default `Unavailable`, filesystem hosts idempotent on NotFound (ports.rs:565-575).
- All `*_cancelled` defaults race the base call with `wait_cancelled` using `tokio::select! { biased; ... }`; an already-set signal returns `Err(ApiError::cancelled())` promptly (ports.rs:576-663).
- `external_context_files` ordered least→most authoritative: user-level files first (no depth), then ancestor context files farthest→nearest; adapted from OMP TS `system-prompt.ts:451-490` and legacy `crates/aragent/src/prompts.rs:572-601` (ports.rs:664-673).

#### `FileSearch` (ports.rs:740-794) + request/output structs

```rust
#[async_trait]
pub trait FileSearch: Send + Sync {
    async fn list_files(&self, pattern: Option<&str>, sub_path: Option<&str>, hidden: bool, gitignore: bool, limit: usize, cancel: CancelSignal) -> Result<GlobOutput>;      // 749
    async fn grep_text(&self, request: &GrepRequest, cancel: CancelSignal) -> Result<GrepOutput>;                                                                         // 763
    async fn ast_grep_text(&self, pat: &str, sub_path: Option<&str>, skip: usize, limit: usize, cancel: CancelSignal) -> Result<AstGrepOutput>;                           // 769
    async fn ast_edit_preview(&self, _ops: &[(String, String)], _paths: &[String], _cancel: CancelSignal) -> Result<AstEditPreview> { …default Err Unavailable… }          // 782
}
```

- `GrepRequest` fields (ports.rs:679-694): `pattern: String, sub_path: Option<String>, case_sensitive: bool, multiline: bool, context: usize, limit: usize, skip: usize, gitignore: bool`. Defaults documented: case-sensitive, no context, at most 100 matches, skip counts matched files; adapter clamps context to 20, owns caps MAX_GREP_FILES=2000, MAX_GREP_FILE_BYTES=4 MiB, MAX_GREP_MATCHES=100 (ports.rs:674-678).
- `GrepOutput` fields (ports.rs:697-710): `text, matches, matching_files, files_searched, skipped_unreadable, oversized_files, capped_files, limit_reached, output_truncated` (all `usize` except `text: String` and two `bool`s).
- `AstGrepOutput` fields (ports.rs:713-722): `text, total_matches, matches_returned, files_searched, parse_errors: Vec<String>, parse_errors_total, limit_reached`.
- `GlobOutput` (ports.rs:725-728): `paths: Vec<String>`.
- Format contracts: glob = newline-joined paths newest first; grep = `path:line: text` (context `path:line-`); ast_grep = `*LINE|text`; adapter filters candidates through `pi_ast::ops::is_supported_file` (ports.rs:732-738).

#### Tool contract and registry

`ToolConcurrency` (ports.rs:796-800): `Shared | Exclusive`.

`ToolProgress` (ports.rs:806-850): `noop()`, `from_callback(Arc<dyn Fn(String)+Send+Sync>)`, `report(&self, chunk: String)`, `callback() -> Option<ShellProgressCallback>`, `Default=noop`, Debug redacts callback.

`ToolLimits` (ports.rs:855-872): `{ pub max_output_bytes: usize, pub max_text_bytes: usize }`, `const fn new(max_output_bytes, max_text_bytes)`.

`ToolContext<'a>` — **all fields** (ports.rs:878-913):

| field | type | notes |
|---|---|---|
| `workspace` | `Arc<dyn Workspace>` | required |
| `file_search` | `Arc<dyn FileSearch>` | required |
| `shell` | `Arc<dyn Shell>` | default `UnavailableShell` |
| `ask` | `Arc<dyn AskPort>` | default `UnavailableAskPort` |
| `web_search` | `Arc<dyn WebSearchPort>` | default `UnavailableWebSearchPort` |
| `eval_kernel` | `Option<Arc<dyn EvalKernelPort>>` | default `None` |
| `snapshots` | `Arc<SnapshotStore>` | session read-side provenance; default capacity `DEFAULT_SNAPSHOT_CAP_BYTES` |
| `git` | `Arc<dyn GitPort>` | default `UnavailableGitPort` |
| `todo_state` | `Arc<std::sync::Mutex<Vec<crate::todo::TodoPhase>>>` | shared actor state |
| `staging_store` | `Arc<crate::tools::StagingStore>` | ast_edit preview batches |
| `hashline_registers` | `Arc<std::sync::Mutex<BTreeMap<String, Vec<String>>>>` | per-session clipboard registers |
| `edit_settings` | `crate::edit_core::EditSettings` | mode + enforce_seen_lines |
| `session_id` | `String` | default `""` |
| `call_id` | `Option<String>` | env empty → `None` by engine |
| `cancel_slot` | `Option<Arc<std::sync::Mutex<Option<watch::Sender<bool>>>>>` | for ask cancellation |
| `cancel` | `CancelSignal` | required |
| `progress` | `ToolProgress` | default noop; engine wires buffered callback for live top-level calls |
| `invoker` | `Arc<dyn ToolInvoker>` | default `NoopToolInvoker` |
| `depth` | `u32` | nested depth, starting 0 |
| `parent_call_id` | `Option<String>` | approval/hooks fallback id |
| `limits` | `ToolLimits` | required |
| `_marker` | `PhantomData<&'a ()>` | lifetime tie |

`ToolContext::new(workspace, file_search, cancel, limits) -> Self` (ports.rs:915-949) fills every unavailable default above.

`MAX_NESTED_DEPTH: u32 = 8` (ports.rs:951). `UnavailableShell` (ports.rs:954-962) returns `Unavailable` "shell is not configured in this host".

`ToolInvoker` (ports.rs:976-982):
```rust
pub trait ToolInvoker: Send + Sync {
    fn invoke<'a>(&'a self, name: &'a str, args: Value, ctx: ToolContext<'a>)
        -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>>;
}
```
`NoopToolInvoker` (ports.rs:987-998) returns `Unavailable` `nested tool invocation is not available in this host (xd://{name})`.

`ToolExecution` (ports.rs:1011-1022):
```rust
pub struct ToolExecution {
    pub ok: bool, pub content: Option<String>, pub error: Option<ApiError>, pub truncated: bool,
    pub edit_context_before: Option<String>, pub edit_context_after: Option<String>,
    pub details: Option<Value>, pub duration_ms: Option<u64>,
}
```
Constructors/builders: `success(content, truncated)` (ports.rs:1026-1038), `with_edit_context(before, after)` (1041-1044), `with_details(details)` (1048-1051), `failed(error)` (1054-1066). `duration_ms` is engine-measured after execution; tools leave `None` (ports.rs:1016-1020).

`Tool` trait (ports.rs:1077-1146):
```rust
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;                                                     // 1078
    fn description(&self) -> &str;                                              // 1079
    fn schema(&self) -> Value;                                                  // 1080
    fn concurrency(&self) -> ToolConcurrency { ToolConcurrency::Exclusive }     // 1081
    fn summarize(&self, _args: &Value) -> String { self.name().to_string() }    // 1088
    fn matcher_digest(&self, _args: &Value) -> Option<String> { None }          // 1096
    fn matcher_entries(&self, _args: &Value) -> Vec<String> { Vec::new() }      // 1104
    fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()>;      // 1108
    fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<ParsedArgs> { self.validate(args, max_text_bytes)?; Ok(ParsedArgs::Raw(args.clone())) } // 1113
    fn execute<'a>(&'a self, ctx: &'a ToolContext<'a>, args: Value) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>>; // 1118
    fn execute_parsed<'a>(&'a self, ctx: &'a ToolContext<'a>, parsed: ParsedArgs, raw_args: Value) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> { let _ = parsed; self.execute(ctx, raw_args) } // 1127
    fn definition(&self) -> crate::domain::ToolDefinition { … }                 // 1138-1145
}
```

`ParsedArgs` enum — **all variants** (ports.rs:1149-1194):
```rust
pub enum ParsedArgs {
    Bash { command: String, cwd: Option<String>, requested_timeout: Option<usize> },
    Eval { code: String, timeout_ms: u64, reset: bool },
    Write { path: String, content: String, device_name: Option<String> },
    EditReplace { path: String, entries: Vec<(String, String)>, is_batch: bool },
    EditHashline { input: String, path: Option<String> },
    ApplyPatch { patch: String },
    AstEdit { ops: Vec<(String, String)>, paths: Vec<String> },
    Ask { questions: Vec<crate::domain::AskQuestion> },
    Read { targets: Vec<crate::tools::ReadParsedTarget> },
    Raw(Value),
}
```

`ValidatedCall` (ports.rs:1196-1253) — private fields plus accessors:
```rust
pub struct ValidatedCall { tool: Arc<dyn Tool>, name: String, arguments: Value, parsed: ParsedArgs, limits: ToolLimits, concurrency: ToolConcurrency }
impl ValidatedCall {
    pub(crate) fn new(tool, arguments, parsed, limits) -> Self; // 1208 captures name + concurrency
    pub fn name(&self) -> &str;                 // 1221
    pub fn arguments(&self) -> &Value;          // 1226
    pub fn parsed(&self) -> &ParsedArgs;        // 1231
    pub fn limits(&self) -> ToolLimits;         // 1236
    pub fn concurrency(&self) -> ToolConcurrency; // 1241
    pub fn execute<'a>(&'a self, ctx: &'a ToolContext<'a>) -> Pin<Box<...>>; // 1245 clones parsed + arguments and calls tool.execute_parsed
}
```

`ToolRegistry` (ports.rs:1255-1285):
```rust
pub struct ToolRegistry { tools: Vec<Arc<dyn Tool>> }
impl ToolRegistry {
    pub fn new(tools: Vec<Arc<dyn Tool>>) -> Self;          // 1259
    pub fn by_name(&self, name: &str) -> Option<Arc<dyn Tool>>; // 1264 linear first-name match; Arc clone
    pub fn definitions(&self) -> Vec<ToolDefinition>;        // 1273 registration order
}
```

Per-actor registry wiring:
- `SessionActor::new` builds **each actor's own** registry from the default tool list: `registry: Arc::new(crate::tools::default_registry())` (engine.rs:589). Tools are stateless; all session state arrives via `ToolContext` `Arc`s.
- `default_registry()` registers 15 tools in fixed order (tools/mod.rs:51-69): `ReadTool, WriteTool, EditTool, ApplyPatchTool, BashTool, GlobTool, GrepTool, AstGrepTool, TodoTool, ThinkTool, WebSearchTool, AskTool, AstEditTool, EvalTool, GitTool`.
- `shared_registry() -> &'static ToolRegistry` is `LazyLock::new(default_registry)` (tools/mod.rs:73-76); used by `ports::tool_definitions()` (ports.rs:1827-1832), `ensure_known_tool` (ports.rs:1834-1841), `prepare_call` (tools/mod.rs:100-106), `policy.rs:57,155`, `engine::is_shared_tool` (engine.rs:2403-2410), and TTSR matcher projection (turn_loop.rs:212).
- Actor dispatch path: `SessionActor::execute_tool_inner` calls `prepare_call_with(&self.registry, name, args, config.tool_limits())` (engine.rs:2166-2172), not the shared registry. Highest-level `run_turn` builds tool definitions from `self.registry.definitions()` (turn_loop.rs:518).
- `AppHost` constructs `SessionActor::new` in `open_session_with_bundle` (engine.rs:3157-3210) and overwrites per-actor fields: `ask`, `web_search`, `eval_kernel`, `git`, `hooks`, `rewind_tracker` rebuild (engine.rs:3179-3191). Policy `Default` remains `ToolPolicy` built by host (`bridge.rs:764`).

Other port structs (complete):
- `AstEditFilePreview { path: String, before_hash: u64, before: String, after: String, replacements: u32 }` (ports.rs:1287-1295); `AstEditPreview { files: Vec<AstEditFilePreview>, files_searched: usize, parse_errors: Vec<String> }` (ports.rs:1298-1305); FNV-1a 64 `stable_text_hash(&str) -> u64` (ports.rs:1308-1318).
- `ShellOutput { stdout: String, stderr: String, exit_code: Option<i32>, truncated: bool, timed_out: bool, cancelled: bool }` (ports.rs:1323-1331); `type ShellProgressCallback = Arc<dyn Fn(String) + Send + Sync>` (ports.rs:1337).
- `Shell` (ports.rs:1340-1380): `async fn exec(&self, command: &str, timeout: Option<Duration>, cancel: CancelSignal) -> Result<ShellOutput>`; `async fn exec_with_progress(&self, command: &str, cwd: Option<&str>, timeout: Option<Duration>, cancel: CancelSignal, on_progress: Option<ShellProgressCallback>) -> Result<ShellOutput>` default ignores cwd/callback and calls exec; `fn python3_path(&self) -> Option<&Path> { None }`. `cwd` validated against root by host.
- `EvalKernelRequest { code: String, session_id: String, reset: bool, timeout_ms: u64, cwd: PathBuf, max_output_bytes: usize, cancel: CancelSignal }` (ports.rs:1384-1393); `EvalKernelOutcome { output: String, exit_code: Option<i32>, timed_out: bool, cancelled: bool, truncated: bool, persistent: bool }` (ports.rs:1400-1408).
- `EvalKernelPort` (ports.rs:1413-1425): `async fn eval_python(&self, request: EvalKernelRequest) -> Result<EvalKernelOutcome>`; `async fn dispose_session(&self, _session_id: &str) {}`; `async fn dispose_all(&self) {}`. Absent interpreter → `ErrorCode::NotFound` tells eval tool to fall back to shell path (ports.rs:1409-1412).
- Git types: `HeadState::Ref { ref_name, branch, commit } | Detached { commit }` (ports.rs:1428-1461), `HeadState::commit()` (ports.rs:1445-1450); `RepoInfo { root: PathBuf, git_entry_path: PathBuf, git_dir: PathBuf, common_dir: PathBuf, head_path: PathBuf, head_state: HeadState, is_reftable: bool }` (ports.rs:1459-1474); `RepoStatus { staged: u32, unstaged: u32, untracked: u32, staged_files: Vec<String>, unstaged_files: Vec<String>, untracked_files: Vec<String> }` (ports.rs:1479-1487); `GitDiffRequest { base: Option<String>, head: Option<String>, staged: bool, paths: Vec<String>, context: Option<u32> }` (ports.rs:1491-1498); `GitLogRequest { limit: usize, path: Option<String> }`, default limit 20 (ports.rs:1501-1511); `GitCommit { sha, parents: Vec<String>, author_name, author_email, message }` (ports.rs:1514-1521); `CheckpointRef { session_id: String, turn_seq: u64 }`, `new`, `ref_name() = refs/aragent/checkpoints/{session_id}/{turn_seq}` (ports.rs:1526-1540).
- `GitPort` (ports.rs:1551-1572): `repo_info() -> Result<Option<RepoInfo>>`; `status() -> Result<RepoStatus>`; `diff(&GitDiffRequest) -> Result<String>`; `log(&GitLogRequest) -> Result<Vec<GitCommit>>`; `read_blob(rev, path) -> Result<Vec<u8>>`; `tracked_and_changed_files() -> Result<Vec<String>>`; `create_checkpoint(&CheckpointRef) -> Result<()>`; `restore_checkpoint(&CheckpointRef) -> Result<()>`. `UnavailableGitPort` returns `Unavailable` on every call (ports.rs:1575-1614).
- `WorkspaceBundle { workspace_id: String, workspace: Arc<dyn Workspace>, shell: Arc<dyn Shell>, file_search: Arc<dyn FileSearch>, eval_kernel: Option<Arc<dyn EvalKernelPort>>, git: Arc<dyn GitPort> }` (ports.rs:1617-1625).
- `WorkspaceResolver` (ports.rs:1635-1655): `resolve(&self, requested: &str) -> Result<WorkspaceBundle>`; `resolve_open(&self, workspace_id: &str) -> Result<WorkspaceBundle>` default rejects `""`/`"default"` with `InvalidRequest("unsupported workspace")` then delegates; `dispose_session`, `dispose_all` default no-ops (both take `&str` / none).
- `ModelGateway` (ports.rs:1657-1686): `stream(&self, request: ModelRequest<'_>, cancel: CancelSignal, on_delta: DeltaCallback) -> Result<ModelResponse>`; `complete_oneshot(&self, request: ModelRequest<'_>, cancel: CancelSignal) -> Result<ModelResponse>` default wraps stream with noop callback; `list_models(&self) -> Result<Vec<ModelInfo>>`; `known_model_windows(&self) -> HashMap<String, u64>` default empty.
- `ApprovalPrompt { session_id, call_id, tool, summary, arguments: Value }` (ports.rs:1689-1695); `ApprovalDecision { Allow, Deny, Cancelled }` (ports.rs:1698-1702); `ApprovalPort` (ports.rs:1705-1709): `async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision`; `fn respond(&self, request_id: &str, allow: bool) -> Result<()>`; `fn set_foreground(&self, active: bool)`.
- `AskPrompt { session_id, call_id, questions: Vec<AskQuestion> }` (ports.rs:1717-1722); `AskOutcome { Answered(Vec<AskAnswer>), Cancelled }` (ports.rs:1726-1729); `AskPort` (ports.rs:1732-1741): `async fn ask(&self, prompt: AskPrompt, cancel: CancelSignal) -> AskOutcome`; `fn respond(&self, request_id: &str, answers: Vec<AskAnswer>, cancelled: bool) -> Result<()>`; `fn set_foreground(&self, active: bool)`. `UnavailableAskPort` always `Cancelled`, respond -> NotFound, set_foreground no-op (ports.rs:1747-1765).
- `WebSearchRequest { query: String, recency: Option<String>, limit: usize }` (ports.rs:1771-1775); `WebSearchPort { async fn search(&self, request: &WebSearchRequest, cancel: CancelSignal) -> Result<String>; }` (ports.rs:1783-1785); `UnavailableWebSearchPort` returns `Unavailable` (ports.rs:1788-1796).
- `Policy` (ports.rs:1800-1820): `fn evaluate(&self, tool: &str, args: &Value) -> crate::policy::PolicyAction`; `fn evaluate_parsed(&self, tool: &str, _parsed: &ParsedArgs, raw_args: &Value) -> crate::policy::PolicyAction { self.evaluate(tool, raw_args) }`; `fn denial_hint(&self, _tool: &str, _args: &Value) -> Option<&'static str> { None }`.
- `tool_definitions() -> &'static [ToolDefinition]` (ports.rs:1827-1832): `LazyLock<Vec<_>>` built from `tools::shared_registry().definitions()`, registration order is the single order source.
- `ensure_known_tool(name) -> Result<()>` (ports.rs:1834-1841): `Ok` iff `shared_registry().by_name(name).is_some()`, else `InvalidRequest("unknown tool: {name}")`.

---

## 2. `protocol.rs` and `domain.rs` — RPC wire types and domain model

### 2.1 Protocol envelope (`protocol.rs`)

Constants/helpers:
- `PROTOCOL_VERSION: u32 = 1` (protocol.rs:8).
- `CommandEnvelope` (protocol.rs:12-20, `#[serde(deny_unknown_fields)]`): `v: Option<u32>` (default), `id: String` (default), `method: String`, `params: Value` (default).
- `parse_command(raw) -> std::result::Result<CommandEnvelope, (String, ApiError)>` (protocol.rs:34-46): bad JSON → `(String::new(), InvalidRequest("invalid command JSON…"))`; version must equal `Some(1)` else `InvalidRequest("unsupported protocol version: N" / "missing protocol version")` returning envelope id.
- `parse_params<T: DeserializeOwned>(params) -> Result<T>` (protocol.rs:48-51): wraps serde error in `InvalidRequest("invalid params: …")`.
- `encode_response(id, result) -> String` (protocol.rs:54-65): `{"v":1,"id":…,"ok":bool,"result"?:…,"error"?:…}` (`result`/`error` omit when None; fallback literal on serialize failure).
- `encode_error(id, error)` (protocol.rs:68-70), `result_value<T: Serialize>(result) -> Result<Value>` (protocol.rs:76-79), `encode_event(&AgentEvent)` (protocol.rs:90-94: `{"v":1,"kind":"event", …flattened event…}`, fallback `{"v":1,"kind":"event","type":"protocol.error"}`), `parse_id_only(raw) -> String` (protocol.rs:96-106), `invalid_method(method) -> ApiError` (protocol.rs:309-311: `InvalidRequest("unknown method: {method}")`).

### 2.2 RPC methods — **total 15** (verified `AppHost::execute` arms engine.rs:2604-2825; count 15)

| Method | Params struct (protocol.rs) | Fields (required / optional) | Result struct |
|---|---|---|---|
| `session.list` | none (uses no params) | — | `SessionListResult { sessions: Vec<SessionSummary> }` (232) |
| `session.create` | `SessionCreateParams` (110) | `workspace: Option<String>` (default, optional) | `SessionResult { session: SessionSnapshot }` (237) |
| `session.open` | `SessionOpenParams` (117) | `session_id: String` required | `SessionResult` |
| `session.delete` | `SessionDeleteParams` (123) | `session_id: String` required | `SessionDeleteResult { deleted: bool }` (242) |
| `session.rename` | `SessionRenameParams` (129) | `session_id: String`, `title: String` required | `SessionRenameResult { session_id, title }` (247) |
| `session.fork` | `SessionForkParams` (136) | `session_id: String` required; `at_seq: Option<u64>` default optional | `SessionResult` |
| `session.rewind` | `SessionRewindParams` (146) | `session_id: String`, `seq: u64` required | `SessionRewindResult { session_id, seq, text }` (253) |
| `session.status` | `SessionStatusParams` (156) | `session_id: String` required | `SessionStatusResult { running: bool, turn_id: Option<Option<String>> (skip if None), active: bool, matched: bool }` (264) |
| `turn.prompt` | `TurnPromptParams` (162-176) | `session_id: String`, `prompt_id: String`, `text: String`, `model: String` required; `attachments: Vec<Attachment>` default; `thinking_level: Option<String>` default; `max_output_tokens: Option<u64>` default | `TurnPromptResult { turn_id: String, seq: Option<u64> (skip if None) }` (273) |
| `turn.cancel` | `TurnCancelParams` (180) | `session_id: Option<String>` default optional | `EmptyResult {}` (307) |
| `queue.list` | `QueueListParams` (190) | `session_id: Option<String>` default optional | `QueueListResult { queue: Vec<QueueEntryResult> }` (291) |
| `queue.drop` | `QueueDropParams` (199) | `session_id: Option<String>` default; `prompt_id: String` required | `QueueDropResult { prompt_id: String, dropped: bool }` (296) |
| `approval.respond` | `ApprovalRespondParams` (207) | `request_id: String`, `allow: bool` required | `EmptyResult {}` |
| `ask.respond` | `AskRespondParams` (217) | `request_id: String` required; `answers: Vec<AskAnswer>` default; `cancelled: bool` default | `EmptyResult {}` |
| `models.list` | none | — | `ModelsListResult { models: Vec<ModelInfo> }` (302) |

Notes:
- Every params struct is `#[serde(deny_unknown_fields)]` (protocol.rs:109,116,122,128,135,145,155,161,179,189,198,206,216).
- `QueueEntryResult` (protocol.rs:282-288): `prompt_id: String, text: String, turn_id: String, attachments: Vec<Attachment>` (`#[serde(default, skip_serializing_if="Vec::is_empty")]`).
- `session.status` double-option contract: outer `None` omits key (no active session / unanswered), `Some(None)` emits `null` (answered idle), `Some(Some(id))` running (protocol.rs:259-262).
- `TurnPromptParams` additive fields: `attachments`, `thinking_level`, `max_output_tokens` all default absent (protocol.rs:167-175). Validation in engine.rs:2343-2395: thinking_level trimmed, non-empty, ≤64 **chars**, no control chars; `max_output_tokens == Some(0)` rejected; attachments ≤4, each validated; prompt text/model/prompt_id caps `max_text_bytes`.
- RPC count: **15 methods**; **13 params structs** (no params struct for `session.list`/`models.list`); **12 result structs** including `EmptyResult` and `QueueEntryResult`.

### 2.3 Domain model (`domain.rs`)

Types: `SessionId = String`, `EventId = String`, `TurnId = String` (domain.rs:12-14).

Enums (serde shape):
- `ErrorCode` (domain.rs:18-36, `rename_all="PascalCase"`): `InvalidRequest, NotFound, Conflict, Cancelled, Timeout, Network, AuthRejected, RateLimited, Unavailable, Denied, Protocol, Internal, CommandFailed, Corrupt, UnsupportedCapability, MaxSteps, ContextOverflow`; `as_str()` same spellings (domain.rs:38-60).
- `TurnStatus` (domain.rs:115-119, snake_case): `Completed, Cancelled, Failed`.
- `MessageRole` (domain.rs:123-128, snake_case): `System, User, Assistant, Tool`.
- **`AttachmentKind` enum ABSENT**: `Attachment.kind` is a `String` validated in `Attachment::validate` to `"image"` or `"file"`; image MIME allowlist `image/png|jpeg|webp|gif`; file MIME `text/*` or `application/json`; UTF-8 required for files; caps `MAX_ATTACHMENTS=4`, `MAX_ATTACHMENT_BYTES=2 MiB`, `MAX_ATTACHMENT_NAME_CHARS=255`; name rejects control chars; data non-empty standard base64; encoded pre-check `MAX_ATTACHMENT_BYTES.div_ceil(3)*4` (domain.rs:152-154,160-247).
- `ApiError` (domain.rs:63-74): `code: ErrorCode, message: String, details: Option<Value>, retry_after_ms: Option<u64>` (serde default + skip if None). Helpers `new`, `cancelled`, `internal`, `invalid_request`, `conflict` (domain.rs:76-101); `Display` `"{code}: {message}"` (domain.rs:103-107); `Result<T, E=ApiError>` (domain.rs:111).
- `ToolCall { id: String, name: String, arguments: Value }` (domain.rs:131-135); `ToolDefinition { name, description, parameters: Value }` (domain.rs:137-142).
- `Attachment` (domain.rs:160-169): `kind: String`, `mime: String`, `name: Option<String>`, `data_base64: Arc<str>` (Arc skipped when empty); `deny_unknown_fields`.
- `Message` (domain.rs:261-280): `role: MessageRole`, `text: String`, `reasoning: String` (default/skip empty), `attachments: Vec<Attachment>` (default/skip empty), `tool_calls: Vec<ToolCall>` (default/skip empty), `tool_call_id: Option<String>` (default/skip None), `name: Option<String>` (default/skip None). Constructors: `system`, `user`, `user_with_attachments`, `assistant`, `assistant_with_reasoning`, `tool` (domain.rs:282-360). No per-message version field.
- `HistoryEntry` (domain.rs:370-381): internal, **not serialized**: `seq: u64, parent_seq: Option<u64>, message: Message`; `new(seq, parent_seq, message)`.
- `SESSION_HEADER_VERSION: u32 = 2` (domain.rs:384-387); v1 journals rejected as unsupported.
- `SessionHeader` (domain.rs:389-401): `#[serde(rename="type")] kind: String` (`"session.header"`), `v: u32`, `session_id: String`, `created_at: u64`, `workspace: String`, `parent_session_id: Option<String>`, `forked_from_seq: Option<u64>` (last two skip None). `new`, `forked`, `validate(expected_id)` checks kind, `v == 2`, session_id match → `Corrupt` errors (domain.rs:403-441).
- `UserMessageData` (domain.rs:445-451): `text: String`, `prompt_id: Option<String>`, `attachments: Vec<Attachment>` (skip empty).
- `AssistantMessageData` (domain.rs:454-466): `text: String`, `tool_calls: Vec<ToolCall>`, `reasoning: String`, `usage: Option<ModelUsage>`, `model: Option<String>`, `synthetic: bool` (all default/skip).
- `ToolResultData` (domain.rs:469-492): `call_id: String`, `name: Option<String>`, `ok: bool`, `content: Option<String>`, `error: Option<ApiError>`, `truncated: bool`, `edit_context_before: Option<String>`, `edit_context_after: Option<String>`, `details: Option<Value>`, `duration_ms: Option<u64>` (defaults + skip rules).
- `AskOption` (domain.rs:497-503): `label: String`, `description: Option<String>`, `preview: Option<String>`.
- `AskQuestion` (domain.rs:508-520): `id: String`, `question: String`, `header: Option<String>`, **`hint: Option<String>`** (trimmed, blank dropped by parser; `skip_serializing_if=None`), `options: Vec<AskOption>`, `multi: bool` (skip if false), `recommended: Option<i64>`.
- `AskAnswer` (domain.rs:526-532, `deny_unknown_fields`): `id: String`, `selected_options: Vec<String>`, `custom_input: Option<String>`.
- `TurnFinishedData` (domain.rs:535-541): `status: TurnStatus`, `error: Option<ApiError>`, `reason: Option<String>`.
- `EventKind` (domain.rs:545-593, `#[serde(tag="type")]`): 7 variants = `user.message` `{turn_id, data: UserMessageData}`, `assistant.message` `{turn_id, data: AssistantMessageData}`, `tool.result` `{turn_id, data: ToolResultData}`, `turn.finished` `{turn_id, data: TurnFinishedData}`, `session.renamed {title}`, `session.compacted {summary, compacted_until_seq, tokens_before, tokens_after, model, usage}`, `ttsr_injection {turn_id, rules: Vec<String>, injection: String}`.
- `JournalEvent` (domain.rs:596-602): `seq: u64, event_id: String, ts: u64, #[serde(flatten)] kind: EventKind`.
- `SessionSummary` (domain.rs:605-633): `id: String, created_at: u64, workspace: String, title: Option<String>, last_activity_at: Option<u64>, file_size_bytes: Option<u64>, message_count: Option<u64>, model: Option<String>, pinned: bool, archived: bool, fork_of: Option<String>, last_turn_status: Option<String>, corrupt: bool` (None/false fields skipped).
- **`SessionMeta` is not in engine domain**; a `crates/aragent-android/src/store/meta.rs:26` sidecar struct exists (frozen adapter, not domain wire type). `SessionSnapshot` is the engine open/fork/create result (below).
- `SNAPSHOT_PARCEL_BUDGET_BYTES: usize = 384 * 1024` (domain.rs:642); `ELIDED_ATTACHMENT_DATA = "blob:elided"` (domain.rs:649); `SNAPSHOT_TRUNCATION_MARKER = "\n...[truncated for snapshot budget]"` (651); `SNAPSHOT_ELISION_MAX_ROUNDS = 4096` (652).
- `SessionSnapshot` (domain.rs:655-682): `header: SessionHeader`, `interrupted_calls: Vec<String>`, `interrupted_turns: Vec<TurnId>`, `context: Option<ContextUsage>`, `turns: Vec<TurnSummary>`, `stats: Option<SessionStats>`, `timeline: Vec<TimelineItem>`, `last_model: Option<String>`, `last_seq: Option<u64>`, `last_event_ts: Option<u64>`, `corrupt: bool`. `elide_to_parcel_budget(&mut self)` bounds snapshot to 384 KiB with order: attachments→`blob:elided`, tool content/details/edit contexts/errors halved head+marker, remaining largest timeline strings, structural drop oldest timeline rows then oldest turns (domain.rs:684-702; detailed comment 693-700).
- `TurnSummary` (domain.rs:1154-1170): `turn_id, started_at, finished_at: Option<u64>, status: String` (`completed|failed|cancelled|interrupted|open`), `usage: Option<ModelUsage>, seq_start: u64, seq_end: Option<u64>, tool_calls: u64, tool_errors: u64, model: Option<String>`.
- `SessionStats` (domain.rs:1174-1214): `turns, user_messages, assistant_messages, tool_results, tool_errors, tool_calls` (u64), `tokens_in/out, cache_read_tokens, cache_write_tokens, reasoning_tokens, total_tokens: Option<u64>`, `cost: Option<f64>`, `premium_requests: Option<u64>`, `ttft_ms: Option<u64>`, `duration_ms: Option<u64>`, `compactions: u64`.
- `TimelineItem` (domain.rs:1222-1304, tag `"kind"`): `Message { seq, ts, turn_id, role: String, text, thinking, tool_calls, usage, model, attachments }`; `Tool { seq, ts, turn_id, call_id, name, arguments, content, error, ok, truncated, details, edit_context_before, edit_context_after, finished: bool, finished_at, duration_ms }`; `Notice { seq, ts, turn_id, status, error, reason }`; `Compaction { seq, ts, summary, tokens_before, tokens_after }`.
- `ModelInfo` (domain.rs:1307-1339): `id: String`, `context_window: Option<u64>` (alias `context_length`), `max_output_tokens: Option<u64>` (alias `max_tokens`), `display_name: Option<String>`, `owned_by: Option<String>`, `reasoning: Option<bool>`, `input: Option<Vec<String>>` (aliases `input_modalities`, `modalities`), `cost: Option<ModelCost>`. `supports_images()` true only if declared `"image"` modality (domain.rs:1341-1353). `ModelCost { input, output, cache_read (alias cacheRead), cache_write (alias cacheWrite): Option<f64> }` (domain.rs:1359-1368).
- `ModelRequest<'a>` (domain.rs:1371-1394): `model: String`, `system_messages: Vec<Message>`, `messages: Arc<Vec<Message>>`, `first_user_override: Option<(usize, Message)>`, `tools: Cow<'a, [ToolDefinition]>`, `thinking_level: Option<String>`, `max_output_tokens: Option<u64>`. Methods `iter_messages` (wire order system prefix + history with override substituted) and `materialized_messages` (domain.rs:1396-1420).
- `ModelUsage` (domain.rs:1423-1454): `input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, ttft_ms, duration_ms: Option<u64>`, `cost: Option<f64>`, `premium_requests: Option<u64>`; `has_token_counts()` ignores timing-only records (domain.rs:1456-1467).
- `ContextUsage` (domain.rs:1475-1481): `used_tokens: u64, window: Option<u64>, percent: Option<u32>`; `from_usage(usage, window)` sums input+cache_read+cache_write (domain.rs:1484-1494).
- `ModelDelta` (domain.rs:1498-1518): `Text(String) | Reasoning(String) | ToolArguments { slot: usize, id: Option<String>, name: Option<String>, arguments_delta: String }`.
- `ModelResponse` (domain.rs:1521-1527): `text: String, tool_calls: Vec<ToolCall>, reasoning: String, usage: Option<ModelUsage>, finish_reason: Option<String>`.
- `now_ms() -> u64` SystemTime UNIX_EPOCH millis (domain.rs:1754-1759); `civil_from_days` (1765); `json_serialized_len` (1784); `unique_id(prefix)` (1806); `validate_session_id` (1810).

---

## 3. `AgentEvent` — every variant, durable vs ephemeral

`AgentEvent` is `#[serde(tag="type")]` (domain.rs:1529-1735). **Total variants = 16** (verified: 16 `#[serde(rename=…)]` inside 1531-1735; Kotlin `sessionIdOrNull()` lists the same 16 exhaustively, `android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolEventDecoder.kt:70-87`).

| # | Wire `type` | Variant / payload fields | `seq`? | Durable journal mirror? | Writer client watermark (`durableSeqOrNull`)? |
|---|---|---|---|---|---|
| 1 | `turn.started` | `TurnStarted { session_id, turn_id }` | no | no | no (ephemeral) |
| 2 | `assistant.delta` | `AssistantDelta { session_id: Arc<str>, turn_id: Arc<str>, text }` | no | no | no (ephemeral stream delta) |
| 3 | `assistant.reasoning_delta` | `AssistantReasoningDelta { session_id: Arc<str>, turn_id: Arc<str>, text }` | no | no | no (ephemeral) |
| 4 | `assistant.message` | `AssistantMessage { session_id, seq, ts, turn_id, text, tool_calls?, reasoning?, usage?, model?, context? }` | yes | yes `assistant.message` | **yes** |
| 5 | `user.message` | `UserMessage { session_id, seq, ts, turn_id, text, prompt_id?, attachments? }` | yes | yes `user.message` | **yes** |
| 6 | `tool.started` | `ToolStarted { session_id, call_id, name, arguments, args_summary, ts? }` | no | no | no (ephemeral) |
| 7 | `tool.update` | `ToolUpdate { session_id, call_id, text }` | no | no | no (ephemeral progress delta) |
| 8 | `tool.arguments_delta` | `ToolArgumentsDelta { session_id: Arc<str>, turn_id: Arc<str>, slot, attempt, call_id, name, arguments_delta }` | no | no | no (ephemeral preview) |
| 9 | `tool.result` | `ToolResult { session_id, seq, ts, call_id, ok, content?, error?, truncated?, edit_context_before?, edit_context_after?, details?, duration_ms? }` | yes | yes `tool.result` | **yes** |
| 10 | `approval.requested` | `ApprovalRequested { request_id, session_id, call_id, tool, summary, arguments, ts? }` | no | no | no (ephemeral) |
| 11 | `ask.requested` | `AskRequested { request_id, session_id, call_id, questions, ts? }` | no | no | no (ephemeral) |
| 12 | `turn.finished` | `TurnFinished { session_id, seq, ts, turn_id, status, error?, reason? }` | yes | yes `turn.finished` | **yes** |
| 13 | `session.renamed` | `SessionRenamed { session_id, seq, ts, title }` | yes | yes `session.renamed` | **no** (explicitly excluded: seq not a replay watermark source) |
| 14 | `session.rewound` | `SessionRewound { session_id, target_seq, text? }` | no (`target_seq` is dropped user msg seq) | no | no (ephemeral; clients reload snapshot) |
| 15 | `session.compacted` | `ContextCompacted { session_id, seq, ts, summary, compacted_until_seq, tokens_before, tokens_after, model?, usage?, context? }` | yes | yes `session.compacted` | **yes** |
| 16 | `ttsr_injection` | `TtsrInjection { session_id, seq, ts, turn_id, rules }` | yes | yes `ttsr_injection` | **no** (explicitly excluded) |

Cross-check with `ProtocolEventDecoder.kt:92-101`:
```kotlin
internal fun AgentEvent.durableSeqOrNull(): Long? = when (this) {
    is AgentEvent.AssistantMessage -> seq
    is AgentEvent.UserMessage -> seq
    is AgentEvent.ToolResult -> seq
    is AgentEvent.TurnFinished -> seq
    is AgentEvent.ContextCompacted -> seq
    else -> null
}
```
So classification:
- **Durable journal-mirroring events (7):** `assistant.message`, `user.message`, `tool.result`, `turn.finished`, `session.renamed`, `session.compacted`, `ttsr_injection` (each carries journal `seq`/`ts`; `session.renamed`/`ttsr_injection` excluded from client watermark per comment at ProtocolEventDecoder.kt:90-91 and domain.rs:1722-1725).
- **Watermark-setting (5):** `assistant.message`, `user.message`, `tool.result`, `turn.finished`, `session.compacted`.
- **Ephemeral only (9):** `turn.started`, `assistant.delta`, `assistant.reasoning_delta`, `tool.started`, `tool.update`, `tool.arguments_delta`, `approval.requested`, `ask.requested`, `session.rewound`.
- `tool.update` and `tool.arguments_delta` docs explicitly say ephemeral/no `seq`/never journaled and superseded by durable follow-ups (domain.rs:1580-1599, 1589-1601).
- Bridge overflow marker `type == "bridge.overflow"` is a bridge-only object, not an `AgentEvent` (ProtocolEventDecoder.kt:106-113).
- Serialization skip rules: `AssistantMessage` skips empty tool_calls/reasoning and None usage/model/context; `ToolStarted` skips empty args_summary and None ts; `ToolArgumentsDelta` skips zero slot/attempt and empty call_id/name; `SessionRewound` skips empty text; `TtsrInjection` skips empty rules (domain.rs:1539-1734). `ApprovalRequested`/`AskRequested` skip None ts.

---

## 4. `engine.rs` — actor, session lifecycle, queues, turn/interrupt handling

### 4.1 `EngineConfig` and engine constants

`EngineConfig` (engine.rs:58-97) fields and `Default` (engine.rs:99-121):
| field | type | default |
|---|---|---|
| `max_steps` | `usize` | `50` |
| `stream_retries` | `u32` | `2` |
| `max_output_bytes` | `usize` | `262_144` |
| `max_text_bytes` | `usize` | `1_048_576` |
| `default_workspace` | `String` | `"default"` |
| `system_prompt` | `String` | `"You are a coding agent. Use the provided tools to inspect and modify files inside the workspace; never invent tool results."` |
| `append_system_prompt` | `Option<String>` | `None` |
| `context_files` | `bool` | `true` |
| `compaction_threshold_percent` | `u32` | `COMPACTION_THRESHOLD_PERCENT` (85) |
| `compaction_keep_recent_tokens` | `u64` | `COMPACTION_KEEP_RECENT_TOKENS` (20_000) |
| `fast_model` | `Option<String>` | `None` |
| `edit_mode` | `EditMode` | `EditMode::Replace` |
| `enforce_seen_lines` | `bool` | `false` |
| `snapshot_cap_bytes` | `usize` | `DEFAULT_SNAPSHOT_CAP_BYTES` (8 MiB) |

`EngineConfig::tool_limits(&self) -> ToolLimits` = `ToolLimits::new(max_output_bytes, max_text_bytes)` (engine.rs:123-128).

Constants: `type CancelSlot = Arc<Mutex<Option<watch::Sender<bool>>>>` (130); `SHUTDOWN_TURN_GRACE = 1s` (132); `SESSION_STATUS_TIMEOUT = 2s` (140); `TOOL_UPDATE_MIN_INTERVAL = 100ms` (148); `TOOL_UPDATE_CAP = 64 KiB` (151); `MAX_PENDING_FOLLOWUPS = 8` (156); `MAX_CONCURRENT_READ_ONLY_TOOLS = 4` (161); `DEFAULT_EVAL_TIMEOUT_SECS = 30`, `MAX_EVAL_TIMEOUT_SECS = 3600` (163-164); `COMPACTION_*` re-exported at engine.rs:12.

### 4.2 Actor commands and queue shapes

`ActorCommand` (engine.rs:204-212):
```rust
enum ActorCommand {
    Prompt { input: TurnPromptInput, reply: oneshot::Sender<Result<(String, Option<u64>)>> },
    Rename { title: String, reply: oneshot::Sender<Result<()>> },
    QueueList { reply: oneshot::Sender<Vec<QueuedPromptView>> },
    QueueDrop { prompt_id: String, reply: oneshot::Sender<bool> },
    Status { reply: oneshot::Sender<SessionStatusView> },
    Rewind { seq: u64, reply: oneshot::Sender<Result<String>> },
    Shutdown { reply: oneshot::Sender<()> },
}
```
- `SessionStatusView { running: bool, turn_id: Option<String> }` (180-183); `status_view_with_timeout(tx, timeout)` collapses send failure/drop/timeout to `None` (190-202).
- `QueuedPromptView { prompt_id, text, turn_id, attachments }` (218-223); `snapshot_queue` clones FIFO snapshot (225-239).
- `drop_queued(queue, prompt_id) -> bool` removes queued entry only; journaled/absorbed entries never match by design (248-257).
- `try_enqueue_followup(queue, queued) -> bool` rejects when `len >= 8` (267-279); `followup_queue_full_error` → `InvalidRequest("pending follow-up queue is full (max 8); prompt not queued, retry later")` (281-286).
- `drop_seq_none_record(records, prompt_id)` removes only `seq.is_none()` records so prompt_id becomes retryable (288-298).
- `TurnInterrupt` (300-310): `Finished(Result<()>) | Shutdown | Rewind { seq: u64, reply: oneshot::Sender<Result<String>> }`.
- `TurnPromptInput` (312-319): `prompt_id: String, text: String, model: String, attachments: Vec<Attachment>, thinking_level: Option<String>, max_output_tokens: Option<u64>`.
- `QueuedPrompt { input: TurnPromptInput, turn_id: String }` (332-335). `Session-local until journaled: lost on shutdown, kept across cancel` (327-331).
- `ActiveSession { session_id, tx: mpsc::Sender<ActorCommand>, join: JoinHandle<()>, cancel_slot: CancelSlot }` (339-344).
- `RewindTracker { user_seqs: HashSet<u64>, last_journal_seq: u64 }` (351-359): `record` (362), `rebuild` (369), `validate` rejects not-user vs not-found with same messages as `ports::rewind_target` (384-398).
- Channel capacity for actor: `mpsc::channel(16)` (engine.rs:3155).

### 4.3 `SessionActor` — every field (engine.rs:404-509)

| field | type / visibility | purpose |
|---|---|---|
| `session_id` | `pub(crate) String` | session id |
| `writer` | `Box<dyn SessionWriter>` | sole writable journal owner |
| `history` | `pub(crate) Vec<HistoryEntry>` | message + seq + parent_seq chain |
| `history_clean` | `bool` | already sanitized; skip per-step sanitize |
| `history_messages` | `Arc<Vec<Message>>` | shared mirror for ModelRequest |
| `history_messages_stale_from` | `usize` | lazy sync index |
| `pending_tool_calls` | `usize` | unpaired tool results counter |
| `pending_batch_clean` | `bool` | whether draining restores clean |
| `seen_call_ids` | `HashSet<String>` | O(1) duplicate detection |
| `last_context` | `pub(crate) Option<ContextUsage>` | compaction trigger input |
| `compaction_in_flight` | `pub(crate) Arc<AtomicBool>` | single-flight guard |
| `compaction_cooldown_until` | `pub(crate) Option<Instant>` | 60s error cooldown |
| `prompt_records` | `HashMap<String, PromptRecord>` | idempotency (`seq: None` until journaled) |
| `model` | `Arc<dyn ModelGateway>` | gateway |
| `workspace` | `Arc<dyn Workspace>` | workspace |
| `workspace_name` | `pub(crate) String` | cwd label for date/workspace reminder + prompt |
| `shell` | `Arc<dyn Shell>` | shell port |
| `file_search` | `Arc<dyn FileSearch>` | search port |
| `policy` | `pub(crate) Arc<dyn Policy>` | policy |
| `approval` | `pub(crate) Arc<dyn ApprovalPort>` | approval |
| `registry` | `pub(crate) Arc<ToolRegistry>` | per-actor registry (`default_registry()`) |
| `ask` | `Arc<dyn AskPort>` | ask port |
| `web_search` | `Arc<dyn WebSearchPort>` | search port |
| `eval_kernel` | `Option<Arc<dyn EvalKernelPort>>` | python kernel |
| `snapshots` | `Arc<SnapshotStore>` | hashline provenance, capacity from config |
| `git` | `Arc<dyn GitPort>` | git seam |
| `staging_store` | `Arc<StagingStore>` | ast_edit staged batches (cap 4) |
| `hashline_registers` | `Arc<Mutex<BTreeMap<String, Vec<String>>>>` | named clipboard registers |
| `sink` | `pub(crate) Arc<dyn EventSink>` | live events |
| `config` | `pub(crate) EngineConfig` | copy of host config |
| `todo_phases` | `Arc<Mutex<Vec<TodoPhase>>>` | in-memory todo phases |
| `model_windows` | `Arc<RwLock<HashMap<String, u64>>>` | shared context-window cache |
| `rewind_tracker` | `Arc<Mutex<RewindTracker>>` | seqs for mid-turn rewind validation |
| `cancel_slot` | `CancelSlot` | current turn cancel sender |
| `pending_followups` | `Arc<Mutex<VecDeque<QueuedPrompt>>>` | steers/follow-ups FIFO |
| `pending_rename` | `Arc<Mutex<Option<String>>>` | mid-turn rename, last wins |
| `hooks` | `pub(crate) Arc<HookPipeline>` | pipeline snapshotted at open |

`SessionActor::new(...)` (engine.rs:532-605) takes `(session_id, writer, history, prompt_records, last_context, todo_phases, model, workspace, workspace_name, shell, file_search, policy, approval, sink, config, model_windows, cancel_slot)`; sanitizes history once, builds `seen_call_ids`, `SnapshotStore::with_capacity(config.snapshot_cap_bytes)`, seeds `rewind_tracker` from history, sets registry = `Arc::new(default_registry())`, unavailable ask/web_search defaults, `eval_kernel=None`, `git=UnavailableGitPort`, fresh `StagingStore`, `HookPipeline::default()`, empty queues.

Actor helper methods: `collect_call_ids` (607), `sanitize_in_place` (617), `invalidate_history_messages` (626), `sync_history_messages` (636-650 clones only tail; `Arc::make_mut` copies only while a request shares snapshot). `emit` (1219), `tool_progress_callback` (1227-1273), `flush_tool_progress` (1275-1289), `cached_window` (1291), `context_for` (1315), `context_for_usage` (1329), `append_event` (1339), `append_event_with_context` (1347), `apply_history` (1379-1477), `emit_journal_event` (1479), `finish_turn` (1485), `absorb_steers` (1517), `has_pending_steer` (1603), `usage_from_error_details` (1614), `journal_pending_attempt_usage` (1626), `lock_cancel_slot` (1212), `merge_prompt_records` (1192), rename helpers (1158-1190).

### 4.4 Session lifecycle (public methods on `AppHost`)

| Operation | RPC | Anchor | Flow |
|---|---|---|---|
| create | `session.create` | engine.rs:2609-2640 | Resolve bundle from `WorkspaceResolver` if set (requested `params.workspace.unwrap_or("")`), else require `workspace == config.default_workspace`; stored workspace is bundle.workspace_id (or default); take `lifecycle_gate`, `close_active`, `unique_id("s")`, `store.create`, `open_session_with_bundle` → snapshot. |
| open | `session.open` | engine.rs:2641-2648, 3060-3232 | validate session_id, lifecycle gate, close active, `open_session_with_bundle(id, None)`; corrupt open returns snapshot read-only with **no actor** (3222-3227); bundle resolved from stored header via `resolve_open` after corrupt branch (3229-3234). |
| fork | `session.fork` | engine.rs:2687-2712 | validate, gate; close source actor if active (`close_active_if`) before copy; `store.fork(source, new_id, at_seq)`; on error reopen source (if was active); then close active and open new session → snapshot. |
| rewind | `session.rewind` | engine.rs:2713-2722, 2936-2961 | `rewind_session`: if target is active actor → send `ActorCommand::Rewind` (actor validates seq before cancelling, cancels turn, waits ≤1s grace, applies truncation, returns text); inactive → `store.rewind(id, seq).map(|r| r.text)`. |
| rename | `session.rename` | engine.rs:2674-2686, 2896-2931 | `clean_title` trims/takes 200 chars (2338-2341); empty rejected; active actor → `ActorCommand::Rename` (mid-turn queued, last wins, answered immediately); inactive → open writer, append `EventKind::SessionRenamed`, emit live event. |
| delete | `session.delete` | engine.rs:2649-2673 | gate; close active if target; `store.delete`; on success `resolver.dispose_session` else `eval_kernel.dispose_session`; on `Conflict` failure of active session reopen it. |
| status | `session.status` | engine.rs:2723-2767 | read-only probe (no lifecycle gate): matched=id is active; probe with 2s timeout; only `active && matched && !running` confirms idle; inactive/unanswered/wedged shapes `active:false`. |
| prompt/send | `turn.prompt` | engine.rs:2769-2774, 2860-2894 | `prompt()` takes `prompt_gate`; requires active session id match else NotFound/Conflict; sends `ActorCommand::Prompt`; actor replies `(turn_id, user_seq)` once accepted (steer replies running turn_id + None). |
| steer | `session.rewound`? no — `turn.prompt` while running | engine.rs:1031-1087 | mid-turn `Prompt` handler: idempotency lookup in shared records, `validate_prompt`, generate new `queued_turn_id`, `try_enqueue_followup` (cap 8), insert `PromptRecord { text, turn_id: running id, seq: None }`, reply `Ok((running_turn_id, None))`. |
| interrupt/cancel | `turn.cancel` | engine.rs:2775-2779, 2963-2982 | `cancel_active(session_id)`: no active → Ok; mismatch → Conflict; else lock `cancel_slot` and `send(true)`. Already-finished turn: cancel flag lands but turn outcome wins (snapshot `cancel_snapshot` at 1020; `was_cancelled` from it). |
| queue.list/drop | `queue.list`/`queue.drop` | engine.rs:2780-2801, 2987-3031 | `queue_tx`: None session targets active; mismatch Conflict; no active → None (list empty, drop false). |
| approval/ask respond | `approval.respond`/`ask.respond` | engine.rs:2802-2813 | delegate to ports synchronously, return `EmptyResult`. |
| models.list | `models.list` | engine.rs:2814-2824 | `model.list_models()`, merge positive `context_window` into `model_windows`, return models. |

Mid-turn prompt handling details (engine.rs:1031-1155): the turn future runs concurrently with a `tokio::select!` over `ActorCommand`s:
- `Prompt`: idempotency check against shared `records` (`seq: None` steer record uses running turn id; after absorption record gets seq); validate; enqueue with cap; reply; rejections leave prompt unqueued and retryable.
- `QueueList`/`QueueDrop`: operate on shared `followups`; drop also removes `seq: None` record (1105-1108).
- `Status`: replies `running:true, turn_id:Some(running)` (1091-1095).
- `Rename`: stores into `pending_rename` (last wins), `reply Ok(())` (1111-1118).
- `Rewind`: validates with `rewind_tracker.validate(seq)` BEFORE cancel; invalid replies error and continues; valid signals cancel, waits `SHUTDOWN_TURN_GRACE` on the pinned turn future, returns `TurnInterrupt::Rewind { seq, reply }` (1119-1140); caller owns `&mut self` and runs `apply_rewind`.
- `Shutdown` / channel closed: signals cancel, waits grace, returns `TurnInterrupt::Shutdown` (1141-1151).
- Turn completion: `was_cancelled = *cancel_snapshot.borrow()`; returns `Finished(result)`.

### 4.5 Actor run loop, follow-ups, run_queued error handling

`run(mut self, mut rx)` (engine.rs:652-810):
1. Loop top: `apply_pending_rename().await` (journal `SessionRenamed` last-wins; 1180-1190).
2. Drain `pending_followups` FIFO via `pop_followup()` (812-818); each `run_queued(&queued, &mut rx)`. `TurnInterrupt::Shutdown` from a queued turn: apply pending rename, return.
3. Otherwise await next `ActorCommand`: `Shutdown` (apply rename, reply, break), `QueueList` (snapshot queue), `Status` (idle `running:false, turn_id:None`), `QueueDrop` (drop from `pending_followups`; if dropped and `prompt_records[prompt_id].seq.is_none()` remove record), `Rename` (append `SessionRenamed` now), `Rewind` (`apply_rewind(seq)`), `Prompt`:
   - idempotent lookup: same text+attachments returns stored `(turn_id, seq)`; different payload → `Conflict("prompt_id already used with different text or attachments")`.
   - `validate_prompt` (2343-2395): prompt_id non-empty/≤max; text non-empty unless attachments; text/model ≤max bytes; thinking_level trim/non-empty/≤64 chars/no control; `max_output_tokens != Some(0)`; attachments ≤4 validated. Note invalid steers rejected before queuing.
   - if `pending_followups` non-empty: enqueue as follow-up (cap 8) with new turn_id, insert `PromptRecord{seq:None}`, reply `Ok((queued_turn_id, None))` (or queue-full error). No run started.
   - else: assign `turn_id = unique_id("t")`, append `EventKind::UserMessage`, obtain `user_seq`; on append error reply `Err` and continue. Create `watch::channel(false)`, store sender in `cancel_slot`, reply `Ok((turn_id, Some(user_seq)))`, emit `TurnStarted`, call `run_turn_interactive`.
   - After `run_turn_interactive`: `merge_prompt_records(&shared_records)`; outcomes:
     - `Finished(Err(error))` → `finish_turn(turn_id, Failed, Some(error), None)`; if `was_cancelled` → `drop_pending_followups()`; clear cancel_slot.
     - `Finished(Ok(()))` → if was_cancelled drop follow-ups; clear cancel_slot.
     - `Rewind { seq, reply }` → clear cancel_slot, `apply_rewind(seq)`, send reply (queued prompts dropped inside apply_rewind).
     - `Shutdown` → clear cancel_slot, apply pending rename, break.

`run_queued(&mut self, queued, rx) -> TurnInterrupt` (929-996):
- Appends `EventKind::UserMessage` for the queued prompt under its pre-generated turn id.
- **Journal error path:** remove `seq: None` record if present, `eprintln!("[queued] user message journal failed, prompt dropped: {error}")`, call `finish_turn(turn_id, Failed, Some(error), None)` (ignoring its error), return `TurnInterrupt::Finished(Ok(()))` — i.e. the failure is surfaced as a failed turn finish, not an error to the actor loop, and the queued prompt is dropped.
- On success: set cancel slot, emit `TurnStarted`, `run_turn_interactive(input, turn_id, user_seq, cancel_rx, rx)`.
- After: clear cancel slot, merge prompt records; if `was_cancelled` drop pending follow-ups.
- Outcomes: `Finished(Err(error))` → `finish_turn(Failed, error, None)` then normalize to `TurnInterrupt::Finished(Ok(()))`; `Rewind { seq, reply }` → `apply_rewind(seq)`, reply, return `Finished(Ok(()))`; `Finished(Ok(()))` / `Shutdown` pass through.

Queue/cancel semantics summary:
- Queued prompts are journaled only on delivery: absorbed as steer into running turn (under running turn id) at next model-call boundary, or drained as own follow-up turn at loop top.
- `MAX_PENDING_FOLLOWUPS = 8`; overflow rejects newest and does not record idempotency (prompt_id retryable).
- Cancel: `was_cancelled` → `drop_pending_followups()` removes queued prompts and their `seq: None` records; steers already journaled stay; actor loop keeps running after cancel.
- Shutdown: pending follow-ups are dropped (not persisted); mid-turn shutdown signals cancel + grace, applies pending rename.
- Rewind: `apply_rewind` (852-902): `writer.truncate_before(seq)` (validation before truncation); drops follow-ups + pending rename; rebuilds `history`, `prompt_records`, todo phases from `history_snapshot_from_events(&rewound.events)`; rebuilds rewind tracker; sanitizes; clears `last_context`, `compaction_in_flight`, `compaction_cooldown_until`; `hooks.reset_session`; `staging_store.clear()`, `hashline_registers.clear()`, `snapshots.clear()`; best-effort `restore_rewind_checkpoint`; emits `SessionRewound { target_seq, text }` and returns text. Per-turn checkpoint created best-effort before turn runs (`create_turn_checkpoint` 913-916, called in `run_turn` 1664; ref `refs/aragent/checkpoints/<session>/<user_seq>`, keyed by target turn's user seq).

### 4.6 Doom-loop / repeated-failure guards

**No component named "doom-loop" / explicit repeated-tool loop detector exists** in `crates/aragent-engine/src` (grep for `doom|loop detection|repeated_tool` returned nothing). Existing loop guards:
- `max_steps` budget per turn (`TurnState.steps`, `config.max_steps.max(1)`; exceeded → `finish_failed_pending(..., reason "max_steps")`, turn_loop.rs:464-470, 1663). TTSR retry refunds one step (`refund_step`, turn_loop.rs:66-68, engine.rs:1772).
- Empty-stop guard: trimmed text + no tool calls counts as empty; retries <3 (`state.empty_stops < 3`) then fails with `Protocol` "provider returned an empty response (no text or tool calls) 3 times; giving up", reason `"empty_stop"`; a queued steer can force continue before failing (turn_loop.rs:735-770).
- Stream retry budget `stream_retries` (default 2) with no retry after emitted deltas (turn_loop.rs:630-664).
- TTSR stream rules fire at most once per session (or after `repeat_gap` completed turns) — caps repeated injection (hooks.rs:209-216, 387-424).
- Compaction anti re-trigger guards: single-flight `compaction_in_flight`, 60s error cooldown, `dropped_has_real` (don't compact if dropped prefix is only a previous summary), keep-recent ready accounting (compaction.rs:193-254, 193-201, 247-254).
- Steer mid-batch skip: remaining tools in batch skipped once a steer arrives after ≥1 tool ran (turn_loop.rs:872-891, 1038-1061).
- Compaction triggers: `maybe_compact_history` called at `turn_step_boundary` after `absorb_steers` before model request (turn_loop.rs:480-488) and at no-tool-calls stop boundary before `turn.finished` (turn_loop.rs:792-799), never mid-tool-batch. Trigger condition and algorithm in §7.

---

## 5. `turn_loop.rs` — step loop, retries, TTSR, parallel batches, streaming

### 5.1 Outer step loop (`engine.rs::run_turn` 1655-1808)

1. `TurnState::new(config.max_steps.max(1))`; create per-turn git checkpoint (best-effort); `hooks.on_turn_start` with `input.model`.
2. Build `context_blocks` once per turn via `build_context_blocks(... input.model ...)`; `system_tokens` = Σ(block.len()/4) (engine.rs:1674-1685). Model used is `effective_model` (starts `input.model`; updated after `before_model_call` hook).
3. Loop:
   a. `turn_step_boundary` (turn_loop.rs:452-490): if cancelled → `finish_cancelled`; if `steps >= max_steps` → `finish_failed_pending(reason="max_steps")`; `state.steps += 1`; `absorb_steers`; cancel recheck; `maybe_compact_history`; cancel recheck.
   b. Sanitize in place if `!history_clean` (engine.rs:1708-1710).
   c. `build_model_request(&input.model, &context_blocks, thinking_level, max_output_tokens)` (turn_loop.rs:500-528): system messages from blocks; `sync_history_messages`; `first_user_override = prepended_first_user(history, workspace_name)`; `tools = Cow::Owned(self.registry.definitions())`; fields `thinking_level`/`max_output_tokens` copied.
   d. `hooks.before_model_call(&mut BeforeModelCall{ request })` (engine.rs:1717-1721); `effective_model = request.model.clone()`.
   e. `consume_attempt(...)` (turn_loop.rs:535-668) → `AttemptOutcome`.
   f. `drop(request)` before journaling (releases shared snapshot; engine.rs:1738).
   g. Match outcome: `Response(receipt)` → `journal_assistant_response`; `Cancelled` → `finish_cancelled`; `Terminal { error }` → `finish_failed_pending(Some(error), None)`; `Ttsr { matches }` → if cancelled finish cancelled, else journal `EventKind::TtsrInjection { turn_id, rules: names, injection: joined non-empty injections "\n" }`, `hooks.reset_buffer()`, `state.refund_step()`, `continue` (engine.rs:1751-1774).
   h. `AssistantOutcome`: `Continue` → loop; `Finished(result)` → return; `Tools { tool_calls, truncated }` → `run_tool_batch`; `BatchOutcome::Continue` → loop, `Finished(result)` → return.

### 5.2 Retry/backoff (turn_loop.rs:29-40, 535-668)

- `max_retry_sleep = 60s` (`MAX_RETRY_SLEEP`).
- `retry_sleep(attempt, retry_after, jitter_ms) = min( max( (500u64 << min(attempt.saturating_sub(1),4)) + jitter_ms, retry_after ), 60s)` (turn_loop.rs:36-40). For attempt 1: 500ms (+ jitter), 2: 1000ms, 3: 2000ms, 4: 4000ms, 5+: 8000ms cap.
- Jitter: `SystemTime::now().duration_since(UNIX_EPOCH).as_nanos() % 250` ms (turn_loop.rs:650-656).
- Retryable codes only: `Network | RateLimited | Timeout | Unavailable | Conflict` (630-637). Auth/Protocol/InvalidRequest/etc. terminal immediately.
- `retry_after_ms` from `ApiError` becomes duration floor (638-639), still capped 60s by `retry_sleep` (`MAX_RETRY_SLEEP`).
- `attempt >= stream_retries` (default 2) or `collector.emitted()` (any live delta emitted) or non-retryable → `AttemptOutcome::Terminal { error }` (640-644).
- Concurrent cancellation during backoff: `select!` sleep vs `wait_cancelled` → `Cancelled` (657-664).
- Each attempt uses a child watch channel (`collector.child_receiver()/child_sender()`), with a spawned forwarder mirroring outer cancel into the child, aborted after stream returns (556-571). A TTSR match in the delta callback sets the child cancel directly (`note_stream_matches` 125-141).
- Per-attempt usage/reasoning from failed attempts is folded into `state.pending_usage`/`pending_reasoning` (from `ApiError.details["usage"]` via `usage_from_error_details` engine.rs:1614-1624; reasoning from collector) so terminal journaling counts billed tokens (turn_loop.rs:597-608; engine.rs:1626-1652).

### 5.3 TTSR injection mechanics

- Stream rules (`hooks::StreamRule`) are matched by `DeltaCollector` on accumulating buffers:
  - Text delta: append to `attempt_text`, check `(Some(buffer), [buffer])`; on match cancel child & emit nothing further (turn_loop.rs:268-286).
  - Reasoning delta: same on `attempt_reasoning` (288-306).
  - ToolArguments delta: accumulate per slot in `attempt_tool_args`, check buffer; emit `ToolArgumentsDelta` with `attempt = stream_attempt` (0 first, incremented on retries) (308-337).
- `check_response(&ModelResponse)` (197-219) also runs final-response TTSR checks over text, reasoning (use response reasoning or collected buffer), and each parsed tool call via `shared_registry().by_name(name)` → `tool.matcher_digest(args)` + `tool.matcher_entries(args)`. Returns all matches.
- `begin_attempt()` resets buffers, TTSR matches/fired flag, child cancel `false`, `hooks.reset_buffer()` (no-op today), TTFT stamp, `attempt_emitted=false` (343-377).
- Success path: `check_response`; if matches non-empty: fold usage + reasoning, return `AttemptOutcome::Ttsr { matches }` before journaling assistant (573-588).
- Error path: TTSR matches snapshot outranks Cancelled/Terminal and retry veto: if matches non-empty → `AttemptOutcome::Ttsr { matches }` (609-617).
- `AttemptOutcome::Ttsr` in `run_turn` appends durable `ttsr_injection` event, resets buffer, refunds step, retries same step (engine.rs:1751-1774). Durable event `rules` are rule names, `injection` is join of non-empty injection texts with `'\n'`.
- HookPipeline lifetime state: per session, in-memory, bounded 64 sessions, `reset_session` on rewind + after successful compaction (compaction.rs:412; hooks.rs:437); `on_turn_end` advances completed-turn counter without clearing fired rules (hooks.rs:299-314).

### 5.4 Parallel batch rules (Shared ≤4 / Exclusive / hook split)

Batch driver `run_tool_batch` (turn_loop.rs:825-1176) for one assistant step:
1. **Truncated response:** if `truncated` (`finish_reason` equals `"length"` or `"max_tokens"`, case-insensitive; turn_loop.rs:699-701) → every tool call in the step is skipped without execution; each gets `ToolExecution::failed(ApiError::invalid_request("tool call skipped: response truncated (finish_reason=length); do not re-emit the same large payload — split it into smaller pieces"))`, journaled via `append_tool_result`, batch returns `Continue` (834-850). **Text-only length responses:** if no tool calls exist, the truncated flag is not consumed anywhere else; `journal_assistant_response` treats it as a normal no-tool response and the turn completes (no automatic "continue on length" branch exists in main tree). `truncated` is only forwarded to `run_tool_batch` with `AssistantOutcome::Tools`.
2. Loop over calls in order with `cancelled: bool`:
   - If cancelled or outer cancel: journal `Cancelled` failure for current call, mark `cancelled`, continue through remaining calls (each journaled cancelled) (852-863).
   - **Steer mid-batch:** if `call_index > 0 && self.has_pending_steer()` → skip all remaining calls with guidance "tool call skipped: new user message arrived before this call ran; remaining tools in this batch were not executed" (`ok=false`, error InvalidRequest, content guidance), journal each in order, `break`; running tool never aborted (865-891).
   - **Shared run detection:** if `is_shared_tool(&call.name)` (`registry tool.concurrency() == Shared`, engine.rs:2403-2410), extend `run_end` while consecutive `is_shared_tool`; if run length > 1 → parallel path (911-1153); a single Shared call falls through to sequential `execute_call`.
   - **Parallel pre-pass per call in original order** (929-1039): (i) cancel check; (ii) steer check if `call_index+offset>0` → guidance failure; (iii) L1 `hooks.run_before_mutators(&mut BeforeToolCall{ session_id, turn_id, call_id, tool, arguments })` if `hooks.has_tool_hooks()`; (iv) construct `final_call` with mutated args; (v) emit `ToolStarted` (post-mutation args, `args_summary = summarize_tool(...)`, ts=now_ms) BEFORE validation/policy; (vi) empty call id → `InvalidRequest("missing tool call id")` failure slot; (vii) `prepare_depth0_call(name, args, config)` (`ensure_known_tool` + object check + `prepare_call` shared registry); (viii) L2 `hooks.run_gates(session_id, turn_id, call_id, tool, &args)` → `Block{reason}` → `Denied(reason)` failure slot; (ix) `policy.evaluate_parsed(prepared.name(), prepared.parsed(), prepared.arguments())`: Allow→`Launch(prepared)`, Deny→failure with `denial_hint` (`"tool denied by policy: {hint}"` or `"tool denied by policy"`), Ask→`Approval(prepared)`.
   - **Second pass over slots** (1040-1129): recheck steer for later slots (non-Done slots replaced with skip guidance); `Approval` slot executes sequentially in place via `execute_after_approval` (approval port + run; if result error Cancelled mark cancelled); consecutive `Launch` slots (until next Approval) form one concurrent segment: build one `ToolContext` (`make_tool_context(cancel, None, turn_id)`) and call `execute_read_only_run_concurrent(ctx, launch, cancel)` bounded by `MAX_CONCURRENT_READ_ONLY_TOOLS = 4` in a `JoinSet`; results returned indexed by call position. Cancellation marks all results cancelled.
   - **Journaling:** iterate slots in original order; detect any Cancelled error → set cancelled; `append_tool_result(turn_id, &slot.final_call, execution)` (post-mutation call). Then `call_index = run_end; continue` (1130-1152).
   - **Sequential path** (`execute_call`, engine.rs:1853-1947): hooks `before_tool_call` (mutators then gates) before validation; emits `ToolStarted` even for denied/invalid calls; returns `ExecutedCall{execution, arguments}`; journal uses post-mutation final call. `execute_call` performs policy after prepare; `Ask` goes `execute_after_approval`; `Allow` runs `run_prepared` (normalizes Err→failed, stamps duration). After journaling, `append_tool_result` runs L1 `after_tool_call` mutators (pre-journal), then journals, then L0 `on_tool_result` observer (see engine.rs:1810-1851).
3. If cancelled after loop → `finish_cancelled`; else `BatchOutcome::Continue`.

`execute_read_only_run_concurrent` (engine.rs:2027-2088):
- Sliding window of ≤4 in-flight tasks on `JoinSet`; each spawned task clones the context template, sets `parent_call_id = Some(call_id)`, copies cancel signal, races `prepared.execute(&ctx)` against `wait_cancelled` biased; stamps `duration_ms = elapsed_ms(started_at)`; maps error to Cancelled or failed; panicked/aborted task slot becomes `internal("read-only tool task failed")`. Returns results in call order (not completion order). No re-resolution/validation there.

### 5.5 Streaming delta handling (`DeltaCollector`, turn_loop.rs:106-401)

- `callback()` returns `DeltaCallback` closure; ignores every delta after `ttsr_fired`.
- First non-empty content delta stamps `first_delta_at` (text/reasoning non-empty or tool-args delta/id/name non-empty) (243-258).
- Text: append to `attempt_text`, TTSR check buffer, set `attempt_emitted`, emit `AgentEvent::AssistantDelta` with `session_id`/`turn_id` as `Arc<str>` (267-287).
- Reasoning: mirror `attempt_reasoning` → `AssistantReasoningDelta` (288-306).
- Tool arguments: per-slot accumulate, TTSR check, set emitted, emit `ToolArgumentsDelta { slot, attempt: stream_attempt, call_id: id.unwrap_or_default(), name: name.unwrap_or_default(), arguments_delta }` (308-337).
- `begin_attempt` clears all attempt state, resets child cancel, calls `hooks.reset_buffer`, clears TTFT; `note_retry` updates stream_attempt for attempt discriminator (343-400).
- `journal_assistant_response` (674-819):
  - Cancel recheck: fold usage/reasoning and finish cancelled.
  - `truncated` from `finish_reason` length/max_tokens (699-701).
  - Ensure usage object exists; fill missing `ttft_ms` from first delta vs attempt start; fill missing `duration_ms` from attempt elapsed (702-716).
  - Build `AssistantMessageData` (text, tool_calls, reasoning fallback try response then attempt buffer, usage, model=effective, synthetic=false).
  - Empty-stop rule as in §4.6 (735-770).
  - Save `response_usage = assistant_data.usage.clone()` (this attempt only) before folding `pending_usage`; clear pending_reasoning and empty_stops; `append_event_with_context(AssistantMessage, response_usage)`.
  - If no tool calls: `maybe_compact_history` before finish, steer stop boundary check/absorb, cancel recheck, finish Completed (792-816).
  - Else `AssistantOutcome::Tools { tool_calls, truncated }` (818).
- TTFT computed in `cached_window`/`context_for*` from usage and model windows (engine.rs:1291-1337); compaction reads `last_context` which is set by `append_event_with_context` from this attempt's response usage.

---

## 6. `hooks.rs` — layered HookPipeline (L0–L3)

Levels and traits (hooks.rs:1-20, 39-74):
- **L0 Observer** `ObserverHook: Send + Sync` (51-55): `on_turn_start(&TurnStartEvent)`, `on_turn_end(&TurnEndEvent)`, `on_tool_result(&ToolResultEvent)`; default no-ops.
- **L1 Mutator** `MutatorHook: Send + Sync` (61-65): `before_model_call(&mut BeforeModelCall)`, `before_tool_call(&mut BeforeToolCall)`, `after_tool_call(&mut AfterToolCall)`; default no-ops; run in registration order, each sees previous revisions.
- **L2 Gate** `GateHook: Send + Sync` (70-74): `before_tool_call(&ToolGateEvent) -> HookDecision` default `Continue`.
- **L3 Stream rules** `StreamRule` (165-171): `name: String, matcher_digest: Option<String>, matcher_entries: Vec<String>, injection: String, repeat_gap: Option<u32>`; `StreamRuleMatch { rule: String, injection: String }` (175-178). In-memory per pipeline, per-session state, max 64 sessions (`MAX_STREAM_SESSIONS`, 198), `repeat_gap: None` = once per session, `Some(gap)` = eligible again after `gap` completed turns since last fire (`Some(0)` treated as 1) (209-216, 375-424).

`HookDecision` (41-46): `Continue | Block { reason: String }` (first Block wins, later gates not consulted).

Event payload structs:
- `TurnStartEvent<'a> { session_id: &'a str, turn_id: &'a str, model: &'a str }` (78-82).
- `TurnEndEvent<'a> { session_id: &'a str, turn_id: &'a str, status: TurnStatus, error: Option<&'a ApiError>, reason: Option<&'a str> }` (88-94).
- `ToolResultEvent<'a> { session_id: &'a str, turn_id: &'a str, call_id: &'a str, tool: &'a str, arguments: &'a Value, execution: &'a ToolExecution }` (99-106).
- `BeforeModelCall<'a> { session_id: &'a str, turn_id: &'a str, request: &'a mut ModelRequest<'static> }` (111-115).
- `BeforeToolCall<'a> { session_id, turn_id, call_id, tool: &'a str, arguments: &'a mut Value }` (121-127).
- `ToolGateEvent<'a> { session_id, turn_id, call_id, tool, arguments: &'a Value }` (132-138).
- `AfterToolCall<'a> { session_id, turn_id, call_id, tool, arguments: &'a Value, execution: &'a mut ToolExecution }` (144-151).

`HookPipeline` (188-194): fields `observers: Vec<Arc<dyn ObserverHook>>`, `mutators: Vec<Arc<dyn MutatorHook>>`, `gates: Vec<Arc<dyn GateHook>>`, `stream_rules: Vec<StreamRule>`, `fired_stream_rules: Mutex<FiredStreamRules>`.

API (all `pub`, hooks.rs:254-444):
| method | anchor | behavior |
|---|---|---|
| `new() -> Self` | 256 | default |
| `add_observer(Arc<dyn ObserverHook>)` | 260 | append registration order |
| `add_mutator(Arc<dyn MutatorHook>)` | 264 | append |
| `add_gate(Arc<dyn GateHook>)` | 268 | append |
| `add_stream_rule(StreamRule)` | 272 | append |
| `is_empty() -> bool` | 278 | all four empty |
| `has_tool_hooks() -> bool` | 289 | any mutators or gates (observers/stream rules excluded; hot-path skip) |
| `on_turn_start(&TurnStartEvent)` | 293 | observers in order |
| `on_turn_end(&TurnEndEvent)` | 299 | if stream rules exist advance session completed-turn counter (does not forget fired rules); then observers |
| `on_tool_result(&ToolResultEvent)` | 316 | observers |
| `before_model_call(&mut BeforeModelCall)` | 322 | all mutators in order |
| `run_before_mutators(&mut BeforeToolCall)` | 332 | L1 only; split so parallel batch can interleave prepare/policy before gates |
| `run_gates(session_id, turn_id, call_id, tool, arguments) -> HookDecision` | 341 | L2 only; first Block wins; else Continue |
| `before_tool_call(&mut BeforeToolCall) -> HookDecision` | 364 | composition `run_before_mutators` then `run_gates` |
| `after_tool_call(&mut AfterToolCall)` | 369 | all mutators in order |
| `check_stream_rules(session_id, _turn_id, matcher_digest, matcher_entries) -> Vec<StreamRuleMatch>` | 387 | evaluates rules in registration order; digest match requires both Some; entry match any equality; eligibility per session; records last fired at current turn count; returns matches |
| `reset_buffer()` | 431 | documented no-op (buffer owned by turn_loop DeltaCollector) |
| `reset_session(&str)` | 437 | clears one session's L3 state only |

Matching helper `stream_rule_matches` (446-459): `matches!((provided, configured), (Some(p), Some(c)) if p == c)` OR entry intersection. Pipeline is `Send + Sync`; state is per pipeline instance; only in-memory.

Registrations in the repo:
- **Production code registers no hooks** in this tree (grep for `add_observer|add_mutator|add_gate|add_stream_rule` only finds `hooks.rs`, engine tests, and `set_hooks`). `AppHost::set_hooks(Arc<HookPipeline>)` snapshots pipeline at actor open (engine.rs:2533-2538); existing actors keep old pipeline.
- Engine integration points: `run_turn` `on_turn_start` (1665), `before_model_call` (1717), `finish_turn` `on_turn_end` (1493); `execute_call` `before_tool_call`/`after_tool_call`; `append_tool_result` observers (`on_tool_result`) and after mutators (engine.rs:1810-1851); parallel pre-pass `run_before_mutators` + `run_gates` (turn_loop.rs:956-1016); nested `ActorToolInvoker` runs same before hooks / after hook (engine.rs:2244-2316) but **does not fire `on_tool_result`** for nested calls (only outer append does, comment 2267-2274).
- Test-only registrations in `engine.rs`: `PathRewriteMutator`/`BlockGlobGate`/`RecordToolResultObserver` (10214-10264), `SystemInjectMutator`/`TurnObserver` (10326-10377), `NestedRewriteMutator` (10410-10436), `ModelRewriteMutator` (10490-10502), `ReadPathRewriteMutator`/`ArgsRecordingObserver` (10518-10624), `StreamRule` additions at 10875, 10983, 11042. `hooks.rs` tests add observers/mutators/gates at 639-681.

---

## 7. `compaction.rs` — threshold, cut, summarizer, guards

Constants (compaction.rs:15-53):
- `COMPACTION_THRESHOLD_PERCENT: u32 = 85` (leave ~15% reserve; default in EngineConfig).
- `COMPACTION_KEEP_RECENT_TOKENS: u64 = 20_000`.
- `MAX_COMPACTION_INPUT_CHARS: usize = 256 * 1024` (serialized dropped prefix cap; chars/4 ≈ 65k tokens worst case).
- `COMPACTION_SYSTEM_PROMPT` requires sections `## Goals`, `## Decisions`, `## Files and commands`, `## Current state`, `## Next steps`; faithful, no invention (29-35).
- `FALLBACK_CONTEXT_WINDOW_TOKENS: u64 = 128_000` (36-41).
- `COMPACTION_ERROR_COOLDOWN: Duration = 60s` (45).
- `COMPACTION_MAX_OUTPUT_TOKENS: u64 = 4096` (47).
- `COMPACTION_OVERFLOW_RETRIES: u32 = 2` (50).
- `COMPACTION_TRUNCATED_MARKER: &str = "[earlier conversation truncated for summarization]\n"` (53).

`CompactionGuard` RAII (57-75): holds `Arc<AtomicBool>`; `acquire(flag)` does `flag.swap(true, AcqRel)`, `None` if already true; `Drop` stores `false` (Release). Held across summarize+journal await; resets on every return path.

`maybe_compact_history(&mut self, model_id, turn_id, cancel, system_tokens)` (186-318):
1. Fast returns: `compaction_in_flight` true; cooldown deadline in future; `last_context` None (193-204).
2. Window resolution: `last_context.window` (positive) or `model.known_model_windows()[model_id]` (positive) or fallback 128_000 (210-221).
3. Threshold compare via cross-multiplication: trigger iff `ctx.used_tokens * 100 >= config.compaction_threshold_percent * window`, avoiding integer-floored percent (222-229).
4. Need `history.len() >= 2` (230-232).
5. Keep budget: `keep_recent = config.compaction_keep_recent_tokens.max(1).min((window / 4).max(1))` (233-237).
6. Cut finding `find_compaction_cut(history, keep_recent, assistant_too)` (140-155): walk backwards accumulating `estimate_message_tokens(&message)`; candidate boundary iff role User (or Assistant when `assistant_too`) and `acc >= keep_recent` and `idx > 0`; returns `(idx, acc)`; first tries user boundaries (`assistant_too=false`) then assistant fallback (`true`). Never splits an assistant+tool-results turn at a user boundary (`assistant_too` keeps tool results in tail). No cut → return (242-246).
7. Anti re-trigger: `dropped_has_real` = some entry in `history[..cut_idx]` not starting with `COMPACTION_SUMMARY_PREFIX`; if false return (247-254).
8. `compacted_until_seq = history[cut_idx - 1].seq` (255).
9. Build summarizer input chunks from dropped prefix `history[..cut_idx]`:
   - previous summary entry: text starts with `COMPACTION_SUMMARY_PREFIX` → extract previous summary via `unwrap_summary_fence` (strips `<summary>`/`</summary>` around trimmed text), skip normal messages (256-267, 419-430).
   - roles mapped to `[system] [user] [assistant] [tool]`, chunk `format!("[{role}] {text}\n")` (268-274).
   - `[reasoning] ...` chunk if reasoning non-empty (275-281).
   - `[attachment] {kind} {name-or-<unnamed>} ({len} base64 chars)\n` for each attachment (attachment bytes not sent) (282-289).
   - `[tool call] {name} {arguments}\n` for each call (293-295).
   - `truncate_from_head(&chunks, MAX_COMPACTION_INPUT_CHARS)` (297): if total ≤ cap concatenates all; else reserves marker bytes and keeps chunks from the tail backwards, taking a char-boundary suffix of the overflowing chunk, prefixed with marker; drops from HEAD to preserve fresh tail (90-112).
10. `tokens_before = ctx.used_tokens`; acquire `CompactionGuard` (single-flight) (298-304); call `summarize_and_journal_compaction`.

`summarize_and_journal_compaction` (328-414):
- Summarizer model: `config.fast_model.clone().filter(|m| !m.is_empty()).unwrap_or(model_id)` (340-345).
- Loop with `retries_left = 2`:
  - `build_compaction_user_prompt(previous_summary, conversation)` (117-132): optional `<previous-summary>…</previous-summary>` update instruction; `<conversation>…</conversation>`; escapes `</previous-summary>` and `</conversation>` inside content to `<\/…>`.
  - `ModelRequest`: model=summarizer, `system_messages: Vec::new()`, `messages: Arc::new(vec![Message::system(COMPACTION_SYSTEM_PROMPT), Message::user(user_prompt)])`, `first_user_override: None`, `tools: Cow::Borrowed(&[])`, `thinking_level: None`, `max_output_tokens: Some(4096)` (350-361).
  - `model.complete_oneshot(request, cancel.clone())`:
    - Ok → break `(response.text.trim().to_string(), response.usage)` (363).
    - Err with `ErrorCode::ContextOverflow` and retries_left > 0 → decrement, `conversation = tail_suffix(&conversation, conversation.len()/2).to_string()` (character-boundary safe suffix at half byte length) and retry (364-368). Max 2 retries after first call (overflow retry-halving).
    - Other Err → if error details carry usage, `journal_pending_attempt_usage(turn_id, &summarizer_model, Some(usage), "")`; set `compaction_cooldown_until = now + 60s`; return (no journal compaction; history untouched) (369-377).
- Empty summary → journal billed usage only via `journal_pending_attempt_usage` with compaction usage; set cooldown 60s; return (380-386).
- Success: clear cooldown; compute `summary_chars = COMPACTION_SUMMARY_PREFIX.len() + "\n<summary>\n".len() + summary.len() + "\n</summary>".len()`; `tokens_after = (summary_chars/4 + 1) + tail_tokens + system_tokens`; append `EventKind::ContextCompacted { summary, compacted_until_seq, tokens_before, tokens_after, model: Some(model_id), usage: compaction_usage }`; on append success `hooks.reset_session(&session_id)` (387-413). Note `model` field recorded is the turn model arg `model_id`, not summarizer model (406); usage is summarizer call's usage. Failure/cancel/empty leaves history untouched, but billed usage is still journaled as synthetic assistant row (comment 171-179).
- `unwrap_summary_fence` (419-430) strips `<summary>`/`</summary>` fences.
- Effects of the journal fold (`apply_history_event`, ports/history): on fold, `ContextCompacted` replaces every history message with `seq <= compacted_until_seq` by framed `compaction_summary_message` (prefix `COMPACTION_SUMMARY_PREFIX`, `<summary>…</summary>` frame), keeps tail; summary entry parents to `cut seq`; empty/missing summary uses `COMPACTION_SUMMARY_UNAVAILABLE` marker; `compactions` counter incremented in stats (`ports.rs` tests at 2115,2160,2283; ports.rs:30-35 exports).

---

## 8. `context_build.rs` — system prompt assembly, date/workspace reminder, clock

All in `crates/aragent-engine/src/context_build.rs` unless noted.

### 8.1 Constants / budgets

- `MAX_CONTEXT_FILES: usize = 8` (pub(crate), line 11).
- `MAX_CONTEXT_FILE_BYTES: usize = 16 * 1024` (pub(crate), line 12).
- `MAX_CONTEXT_TOTAL_BYTES: usize = 64 * 1024` (private, line 13).

**Skills listing / memory index are ABSENT in the main tree**: `build_context_blocks` doc explicitly says skills listing (OMP `loadSkills`) is omitted because no skills source exists in `aragent-engine`/`aragent-android` (legacy `crates/aragent` skills code not wired), and there is no memory-index builder or 4 KiB skill/memory budget anywhere in the engine (grep for `skill`, `memory index`, `MEMORY`, `4096` in `context_build.rs`/`engine.rs` only returns that comment and unrelated constants). The only prompt-size budgets in this file are 8 files / 16 KiB per file / 64 KiB total.

### 8.2 Clock / date

- `current_date_ymd() -> String` (lines 15-22): `let days = (now_ms() / 86_400_000) as i64; let (year, month, day) = civil_from_days(days); format!("{year:04}-{month:02}-{day:02}")`. Uses `domain::now_ms` (same clock as journal timestamps) so date derivation has a single time source; `civil_from_days` is domain.rs:1765.
- `prepended_first_user(history: &[Message], cwd: &str) -> Option<(usize, Message)>` (27-41): finds first **real** user message (role User and text does not start with `COMPACTION_SUMMARY_PREFIX` and is not `COMPACTION_SUMMARY_UNAVAILABLE` — so synthetic compaction summary at head is not decorated); clones it and prepends exactly `format!("Date (UTC): {}\nWorkspace: {}\n\n{}", current_date_ymd(), cwd, message.text)`. Returns `(index, Message)`; never journaled; used as `ModelRequest.first_user_override` so system blocks stay byte-stable across steps of a turn (turn_loop.rs:514-517).
- `prepend_date_cwd(history: &mut [Message], cwd: &str)` (43-47): mutable helper replacing that index in place (used by callers outside ModelRequest).
- `truncate_context_bytes(text, max) -> String` (49-58): if over, backs up to a char boundary and appends `[...truncated]`.
- `context_paragraphs(text) -> Vec<String>` (60-87): fence-aware block split (``` fences suppress blank-line splits), trims, drops empties.

### 8.3 Assembly order — `SessionActor::build_context_blocks(workspace, config, workspace_name, model, cancel) -> Vec<String>` (123-253)

Order of returned `blocks`:
1. **Base prompt:** if `config.system_prompt.trim()` non-empty → that string; else fallback to workspace `.omp/SYSTEM.md` content (`read_context_file`, returns `None` for blank/missing/error; 90-102, 135-143).
2. **Workspace customization (only when config prompt is non-blank):** read `.omp/SYSTEM.md`; if non-blank push as its own block after base (144-154). (When config prompt blank, the file was already used as base and is not duplicated.)
3. **Context files (only when `config.context_files == true`):** collected into `files: Vec<(String, String)>` in this order:
   a. `workspace.external_context_files().await` — host-resolved user-level then ancestors far→near (least→most authoritative); blank contents skipped (155-163).
   b. `.aragent/RULES.md`, falling back to `.omp/RULES.md` if first absent (164-173).
   c. `.aragent/AGENTS.md`, falling back to `.omp/AGENTS.md` (same loop).
   d. `AGENTS.md` (174-176).
   e. `CLAUDE.md`, then `GEMINI.md` (177-181).
   Dedupe by paragraph containment: later (more authoritative) file containing all paragraphs of an earlier file as a contiguous window drops the earlier one (182-202). Caps: if kept > 8 drop from front (keep most authoritative tail); then iterate reversed from the tail spending 64 KiB total budget, each file truncated to 16 KiB via `truncate_context_bytes`, stop when next would exceed total; reverse to restore order (203-221). Non-binding case unchanged.
4. **Append prompt source:** `config.append_system_prompt` if `Some(non-blank)`; else `.aragent/APPEND_SYSTEM.md`; else `.omp/APPEND_SYSTEM.md` (223-232).
5. **Workspace block (last):** pushed iff any of base blocks, files, or append exist (233-252). Format:
   ```
   ## Workspace
   - workspace: {workspace_name}
   
   The following project context files are part of the workspace instructions and MUST be followed:
   - Model: {model}                 // only if model.trim() non-empty
   <file path="{path}">
   {content.trim()}
   </file>                          // one per kept context file
   
   {append.trim()}                  // if append Some
   ```
   Note the files intro sentence appears only when `!files.is_empty()`; `- Model` appears after it when model non-blank. Returned Vec becomes one `Message::system` per block in `build_model_request` (turn_loop.rs:507-510). `system_tokens` passed to compaction = Σ len/4 per block (engine.rs:1682-1685).

---

## 9. `policy.rs` and shell-aware policy

### 9.1 Engine `policy.rs`

- `PolicyAction` (policy.rs:10-15, `rename_all="lowercase"`): `Allow` (default), `Ask`, `Deny`.
- `PolicyConfig` (32-35, `#[serde(default)]`): `{ default: PolicyAction, overrides: HashMap<String, PolicyAction> }`; `Default` = YOLO: `default: Allow`, empty overrides (37-46).
- `PolicyConfig::action_for(tool)` (53-62): explicit `overrides[tool]` wins; else if `crate::tools::shared_registry().by_name(tool).is_some()` (registered/known tool) → `self.default`; else `Deny` (fail closed for unknown names without override). Known = registered in shared registry; registry gate rejects unknown tools before policy on live path, but direct `evaluate` callers cannot get unknown tools allowed by a permissive default.
- `ToolPolicy` (70-72): `config: RwLock<PolicyConfig>`; `Clone` snapshots config (74-78); API: `new(config)` (82), `config() -> PolicyConfig` owned snapshot (89), `set_override(tool, action)` (98), `remove_override(tool) -> Option` (109), `replace_config(config)` (119).
- `impl Policy for ToolPolicy` (127-138): `evaluate(tool, _args)` snapshots config under read lock and returns `action_for(tool)`; args ignored. `evaluate_parsed` inherits default delegation to `evaluate`.
- The engine itself never denies based on tool args in `ToolPolicy`; arg-sensitive policy is supplied by host `BashAwarePolicy` (android).

### 9.2 `BashAwarePolicy` (host adapter, `crates/aragent-android/src/policy.rs`) — hard-denies

`BashAwarePolicy { inner: ToolPolicy, bash: pi_shell::policy::BashPolicy }` (policy.rs:12-15); `BashPolicy::default()` (no user rules/interceptor) (19-20).

`Policy::evaluate` (70-82): if tool == `"eval"` → `evaluate_eval`; if tool != `"bash"` → `inner.evaluate(tool,args)`; for bash require string `command` else `Deny`, compute `inner`, then `evaluate_bash_command`.

`Policy::evaluate_parsed` (84-96): for `("eval", ParsedArgs::Eval{code,..})` and `("bash", ParsedArgs::Bash{command,..})` evaluate from typed payload (inner matrix on raw_args); everything else falls back to `evaluate`.

`evaluate_eval` (42-53): missing string `code` → Deny; `language` if present must be `"py"` else Deny; `inner = self.inner.evaluate("eval", args)`; `evaluate_eval_code`:
- blank code → `Deny` (23-25).
- tokenize Python (single-quote-aware tokenizer; strings become Str tokens; comments dropped; f-string details documented limits lines 109-121), `normalize_paren_callees` + `scan_eval_tokens` → `(deny, prompt)` (27-28).
- `deny` → Deny; `prompt` → if inner == Deny then Deny else **Ask** (32-38); else inner.
- `scan_eval_tokens` (938-1020):
  - **Deny**: `shell_rm_rf_rootish` (rm with r+f flags targeting root-ish literal/`/`/`~`/`$HOME`), or deletion call (`shutil.rmtree` or `rmtree`, `os.remove`, `.unlink`) whose **single first string arg** is rootish (`is_rootish_literal`: `/`, `/*`, `~`, `~/`, `$HOME`, `${HOME}`, `/data`, `/sdcard`, `.`, `..`, `../`, or starts `~/`; 99-107).
  - **Prompt**: `os.system`/`os.popen`, `os.exec*`/`os.spawn*`/`os.posix_spawn*`, any `subprocess.<attr>`, `pty.spawn(`, dynamic deletion (no single literal first arg), `__import__` when non-literal, `eval`/`exec`/`compile` bare or via exact `builtins`/`__builtins__` receiver with non-literal first arg.
- `evaluate_bash_command` (55-66): blank command → Deny; call `self.bash.evaluate(command).decision`:
  - `PolicyDecision::Forbidden` → **Deny (hard deny, matrix/yolo cannot override)**.
  - `Prompt | Allow` → `inner` (prompt tier defers to matrix: default Allow = yolo; explicit Ask still prompts; matrix Deny remains Deny).

`pi_shell::policy::BashPolicy` (`crates/pi-shell/src/policy.rs`) hard-deny inventory (default rules, no interceptor):
- `PolicyDecision` severity `Forbidden > Prompt > Allow` (policy.rs:9-30, 49-55). Raw command syntax rules applied to unquoted text (`RAW_RULES`, policy.rs:770-813):
  1. Fork bomb `:\(\)\s*\{\s*:\s*\|\s*:` → **Forbidden** "fork bomb".
  2. Redirect `> /dev/(sd|mmcblk|nvme|hd)…` → **Forbidden** "write to a block device".
  3. Redirect `> /etc/(passwd|shadow|sudoers)` → **Forbidden** "overwrite a system account file".
  4. `curl|wget|fetch … | bash|sh|zsh|fish|dash|ksh` → **Forbidden** "remote content piped into a shell".
  5. `bash/sh/... <(curl|wget|fetch …)` → **Forbidden** "remote content executed through process substitution".
  6. `tee [-a] /etc/(passwd|shadow|sudoers)` → **Forbidden** "overwrite a system account file".
  7. `shutdown|poweroff|reboot|halt` at command start/after separator → **Forbidden** "host power control".
  8. `kill -9 1` → **Forbidden** "kill PID 1".
- Redirect-target check `redirect_target_decision` (831-856): ignores `/dev/null|tty|stdout|stderr`; **Forbidden** for `/dev/sd*|mmcblk*|nvme*|hd*` ("write to a block device") and `/etc/passwd|shadow|sudoers|sudoers.d/*` ("overwrite a system account file"). Applies to parsed output redirects (412-416).
- DB destructive regex `DB_DESTRUCTIVE_RE` `(?i)\b(?:drop\s+(?:table|database)|truncate\s+table)\b` (815-817): if any segment program is a DB client or `builtin_decision` sees one, **Forbidden** "database drop or truncate" (417-423, 893-898). DB clients: `psql|mysql|mariadb|sqlite3|sqlcmd|duckdb` (1002-1004).
- `builtin_decision` (866-900):
  - `rm`: `--no-preserve-root` → **Forbidden**; with `-r/-R/--recursive` or `-f/--force`: target `/` (including lexical `..` resolution to root via `resolves_to_root`, 928-941) or `/*` → **Forbidden** "recursive remove of root"; `~`/`$HOME`/`${HOME}` → **Prompt** "recursive remove of the home directory" (903-922).
  - `chmod` with `-R/--recursive` → **Forbidden** "recursive chmod on root" if operand is `/*` or resolves to root (943-955).
  - `chown` `-R/--recursive` → **Forbidden** "recursive chown on root".
  - `dd` arg `of=/dev/...` → **Forbidden** "dd writing directly to a device".
  - `mkfs` or `mkfs.*` → **Forbidden** "filesystem format".
  - `shred` on `/dev/...` → **Forbidden** "shred a device".
  - `cryptsetup` → **Forbidden** "disk encryption control".
  - `fdisk|parted|wipefs`: with `-l/--list` → None; `/dev/...` operand → **Forbidden** "disk partitioning tool on a device"; else **Prompt** "disk partitioning tool" (957-965).
  - `shutdown|poweroff|reboot|halt` → **Forbidden** "host power control".
  - `init 0` → **Forbidden** "init 0".
  - `kill` with SIGKILL signal on PID 1 → **Forbidden** "kill PID 1" (967-977; accepts `-9`, `-kill`, `-sigkill`, `kill`, `SIGKILL`).
  - `git reset --hard` → **Forbidden** "git reset --hard discards uncommitted work"; `git push -f/--force/--force-with-lease` → **Prompt** (979-993).
  - `tee` targeting protected account files → **Forbidden** (995-1000).
  - `eval` → **Prompt** "eval executes opaque dynamic code".
- Parse failure / opaque command substitution / nesting depth ≥ `MAX_DEPTH` → **Prompt** (371-390); nested substitutions & heredoc scripts recursively evaluated (394-411).
- `evaluate_for_hub` skips interceptor rules targeting `hub` (335-337); interceptor rules (if configured) raise **Forbidden** "blocked command; use the `{tool}` tool instead" (434-458).

---

## 10. Tools inventory (`crates/aragent-engine/src/tools/*.rs`) + `args.rs` helpers

Registry order and total: **15 tools** (`tools/mod.rs:51-69`): `read, write, edit, apply_patch, bash, glob, grep, ast_grep, todo, think, web_search, ask, ast_edit, eval, git`. Every `Tool::name()` is exact and lookup is exact-name (`ToolRegistry::by_name`), so **no tool-name aliases exist**; "aliases" below are argument/schema aliases only. No tool overrides `validate` without parsing through `parse_*` helpers; object-shape check happens in `prepare_call_with` (`tools/mod.rs:84-98`: non-object → `InvalidRequest("tool arguments must be an object")`).

Defaults from `EngineConfig`: `ToolLimits { max_output_bytes: 262_144, max_text_bytes: 1_048_576 }` unless host overrides. Read-side truncation uses `truncate_head(text, max_output_bytes)` (50 KiB/3000-line hard head room + counts footer); shell/eval/ask/web_search use `truncate_text(max_output_bytes)`.

### 10.1 Tool-by-tool table

| Tool | File / name / desc anchors | Schema fields (R = required, O = optional) | Concurrency | Prepare / ParsedArgs | `details` JSON keys (exact) | Engine-side limits/caps |
|---|---|---|---|---|---|---|
| `read` | read.rs:70 struct; name 446; desc 450; schema 454-471 | `path: string` **R** (supports inline 1-based selectors `:N`, `:N-M`, `:N-`, `:N+K`, `:N..M`, `:N..`, `:-N`, comma range lists; semicolon-separated path lists with `\;`/`\{`/`\}`/`\\`); `offset: integer` **O** (1-based; negative without limit = tail; 0 invalid); `limit: integer min 1` **O**; `additionalProperties:false` | `Shared` (473) | `ParsedArgs::Read { targets: Vec<ReadTarget> }`; `ParsedTarget` (read.rs:79) fields `raw,path,kind`; `TargetKind::Window{offset,limit} | Ranges(Vec<LineRange>)` (73-77); no max_text cap used | Success: `displayReadTargets: [string]` (one per file: path or `path:range[,range…]` as passed), optional `notes: [string]` (list notice, per-part errors, past-EOF notices). Reads also record SnapshotStore provenance (`seen_lines`) when whole-file snapshot available. Multi-part failure: first failure becomes `execution.error`, `ok=false`, successful parts still returned. | `WHOLE_FILE_READ_LIMIT=4 MiB`; `truncate_head` (max 50 KiB/3000 lines via engine cap); selector+offset/limit combination rejected; empty list entry rejected; snapshot max file 4 MiB (`SNAPSHOT_MAX_BYTES`); `impl Tool::validate`/`prepare` (481-489); `execute_targets` 517-633 |
| `write` | write.rs:24; 27; 31; schema 35-45 | `path: string` **R**; `content: string` **R**; `additionalProperties:false` | `Exclusive` (default) | `ParsedArgs::Write { path, content, device_name }`; validate=prepare parse (65,70); `parse_write_args` 99-132 rejects content > max_text_bytes, path nonempty, handles `xd://<name>` (case-insensitive prefix; empty name error) and validates non-device content after `strip_hashline_prefixes` + `DecodedText::decode` (rejects NUL). | Create: **no details** (`ToolExecution::success(..., false)`). Overwrite: `details_with_diff(path, pre_write, content)` → `path`, `diff`, optional `firstChangedLine`. `xd://resolve`/`reject`: ast_edit staged details (see ast_edit). `xd://<other>`: nested dispatch through `ctx.invoker`; `wrap_nested` merges inner details object and adds `nested:[{name,ok,content,truncated,error?:{code,message}}]`, or `{inner: <value>, nested:[…]}` when inner details non-object; nested content head-truncated to max_output_bytes. | max_text_bytes on content; auto-strips copied hashline display prefixes (`strip_hashline_prefixes`); overwrite diff only when old+new ≤ max_output_bytes (`should_build_write_diff` 270); `execute_parsed_args` 135-213; `xd://resolve`/`reject` handled in write before file write (150-163); publish_snapshot after write |
| `edit` | edit.rs:115; 118; 122; schema 127-150; `MAX_BATCH_EDITS=100` (19) | `path: string` **O at schema, required for replace**; `old: string` **O**; `new: string` **O**; `edits: [{old:string,new:string}]` **O** (items required old/new, addProps false); `input: string` **O** (hashline payload, Hashline mode only, checked at execute); `additionalProperties:false`; exactly one form enforced by `parse_form` (35-113): `input` xor (`old`/`new` xor `edits`); non-empty edits ≤100; old must be non-empty (`required_present_str`), new may be empty; each old/new ≤ max_text_bytes; hashline input ≤ max_text_bytes; `parse_hashline` validates syntax at validate time | `Exclusive` | `ParsedArgs::EditReplace { path, entries: Vec<(String,String)>, is_batch }` or `ParsedArgs::EditHashline { input: String, path: Option<String> }` (201-210) | Replace single success: `details_with_diff` (`path`,`diff`, optional `firstChangedLine`) + `edit_context_before/after` on execution via `edit_context(&before, old)`. Replace batch success: `path`,`diff`,optional `firstChangedLine`, `entries:[{index,applied,error}]` (error null unless failed), `appliedCount`, optional `failedIndex`; prepare failure (batch only; single returns Err) uses same with empty diff, all applied false, failedIndex+error text, appliedCount 0; commit failure adds `rolledBack`, `notRolledBack`. Hashline success/failure: `path`, `diff`, `perFileResults:[{path,diff,op,isError,errorText, firstChangedLine?, warnings?}]`, `applied:[path]`, `failed:[path]`, `mode:"hashline"`, optional `rolledBack`/`notRolledBack`; content sections `[path#TAG]` / `[path] deleted` / `moved from <src>`. | `MAX_BATCH_EDITS=100`; per-entry max_text_bytes; hashline batch budget in `hashline::budget` (200k expanded edits, 24 MiB batch bytes, 16 MiB session registers); `EditEngine` prepare-all then single commit with rollback; `execute_replace` 255-315; `execute_hashline` 387-520; snapshot store publishing |
| `apply_patch` | apply_patch.rs:26; 73; 77 (`ENVELOPE_DESCRIPTION` 28-34); schema 81-90 | `input: string` **O** (canonical); `patch: string` **O** (permanent alias); **no `required` array**; `additionalProperties:false`; exactly one of input/patch enforced by `resolve_patch_input` (args.rs:134-150: both/none error, non-string error) | `Exclusive` | `ParsedArgs::ApplyPatch { patch }`; prepare 122-125 validates envelope + `patch.len() <= max_text_bytes` + `parse_patch` (supports Add/Delete/Update/Move/Move to/End of File) | Success: `path` (first prepared path), `diff` (aggregate per-file diffs, each block `<path>\n<numbered diff>`), `files:[path]`, `perFileResults:[{path,diff,op,isError,errorText, firstChangedLine?}]`, `applied:[path]`, `failed:[]`. Prepare failure: `path` (first section dest), `diff:""`, `files`, `perFileResults` (per-file status), `applied:[]`, `failed:[dest]`. Commit failure: same + optional `rolledBack`/`notRolledBack`; `ok=false`; content includes rollback note / partial move wording. | `MAX_PATCH_FILES=100` (edit_core/patch.rs:31); patch envelope ≤ max_text_bytes; per-file edit engine prepare/commit with rollback; `parse_patch` grammar validations; `execute_patch_text` 163-... |
| `bash` | bash.rs:34; 37; 41; schema 48-61 | `command: string` **R**; `timeout: number` **O** (seconds; 0 = no timeout; clamped 1..=3600; schema default 300); `cwd: string` **O** (absolute or workspace-relative, call-only, must be non-blank); `pty: boolean` **O** (true rejected); `async: boolean` **O** (true rejected); `additionalProperties:false` | `Exclusive` | `ParsedArgs::Bash { command, cwd, requested_timeout }`; `parse_bash_args` 109-120 (`required_nonempty_str`, optional timeout/cwd, `ensure_bash_pty_async_supported`) | `wallTimeMs` always; `exitCode` only when `exit_code != Some(0)` (nonzero only); `timedOut: true` when timed out; `cancelled: true` when cancelled; `timeoutDisabled: true` when requested 0; `timeoutSeconds` when requested >0 (min(requested,3600)); `requestedTimeoutSeconds` when requested differs from effective. Content rules: combine stdout+stderr (`combine_output`), empty → `(no output)` unless cancelled; appended `[Command cancelled]` / `[Command timed out after N seconds]` or `[Command timed out]` / `Command exited with code N`; ok=false on nonzero/timeout; duration stamped by engine. | output truncated via `truncate_text(max_output_bytes)`; timeout from requested, absent passes None (host default; schema says 300), 0 → `Duration::ZERO`; no `max_text_bytes` check on command (`validate` ignores it); live progress through `ctx.progress.callback()` → `exec_with_progress(command, cwd, timeout, cancel, progress)`; command/cwd whitespace rules |
| `glob` | glob.rs:21; 24; 28; schema 32-43; `DEFAULT_GLOB_LIMIT=200`, `MAX_GLOB_LIMIT=200` (16-17) | `pattern: string` **R**; `path: string` **O** (glob/file/dir or `;` list); `hidden: boolean` **O** (default true); `gitignore: boolean` **O** (default true); `limit: number` **O**; `additionalProperties:false` | `Shared` (47) | No `prepare` → `ParsedArgs::Raw(Value)`; validate checks keys + integral optional limit (55-63) | `count` (returned paths len), `limit` (clamped effective) | limit clamped `1..=200` default 200; roots parsed via `split_path_list` (blank/absent = workspace root `None`); iterates roots, dedupes paths, truncates to limit; each root asked limit+already-collected; content newline-joined paths or "No files found matching pattern"; `truncate_head`; summary `glob {pattern}` |
| `grep` | grep.rs:124; 127; 131; schema 135-149; `MAX_GREP_MATCHES=100`, `MAX_GREP_CONTEXT=20` (18-19), `GREP_SCAN_FILE_LIMIT=2000` (21) | `pattern: string` **R**; `path: string` **O** (`;` roots); `case: boolean` **O** (case-sensitive search); `skip: number` **O** (matched files to skip); `context: number` **O** (clamped 0..20); `multiline: boolean` **O**; `gitignore: boolean` **O** (default true); `limit: number` **O**; `additionalProperties:false` | `Shared` (153) | No `prepare` → `ParsedArgs::Raw`; validate keys + `optional_usize` limit/context/skip etc (161-181) | `matches`, `matchingFiles`, `filesSearched`, `skippedUnreadable`, `oversizedFiles`, `cappedFiles`, `limitReached`, `outputTruncated`, `skip`, `limit` | limit default/clamp `1..=100`; context clamp 0..=20; global remaining limit across roots; skip counts matched files; adapter caps MAX_GREP_FILES=2000, file bytes 4 MiB, matches 100; empty-result wording priority limit>skip-past-end>no-match; diagnostics for skipped/oversized; `truncate_head`; summary `grep {pattern}` |
| `ast_grep` | ast_grep.rs:59; 62; 66; schema 70-80; `DEFAULT_AST_LIMIT=50` (14) | `pat: string` **R**; `path: string` **O** (file/dir/glob/file:// URL or `;` list; omitted = root `"."`); `skip: number` **O**; `additionalProperties:false` | `Shared` (83) | No `prepare` → Raw; validate keys + required `pat` (91-97) | `totalMatches`, `matchesReturned`, `filesSearched`, `parseErrorsTotal`, `limitReached`, `skip` | limit fixed `DEFAULT_AST_LIMIT=50`; skip global across roots; parse-error section; `truncate_head`; summary `ast_grep {pat}` |
| `todo` | todo.rs:19; 22; 26; desc 26-34; schema 35-75 | `op: string` **R**, enum `init,start,done,rm,drop,block,unblock,append,view`; `list: array` **O** items `{phase: string R, items: [string] R(minItems 1)}` addProps false; `task: string` **O**; `phase: string` **O**; `items: [string]` **O**; `reason: string` **O**; `additionalProperties:false` | `Exclusive` (default) | No prepare → Raw; validate 81-83 → `validate_todo_args` 102-156 (keys allowed; op enum; task/phase/reason optional str; items non-empty array unless op=view; list entries keys phase/items, non-empty phase allowed, non-empty items; semantic errors occur at execute and return failed execution) | Failed execution: `op`, `phases` (previous), `storage:"session"`, `error` (message); ok=false Content=JSON details. Success: `op`, `phases` (effective), `storage:"session"`, `summary` (rendered), optional `completedTasks:[{phase,content}]` (only on changed + non-empty). Content = JSON string of details. | Ephemeral in-memory phases in `ctx.todo_state` (`Arc<Mutex<Vec<TodoPhase>>>`), restored on open via `todo_phases_from_events`; one in-progress normalization; op missing inference (`infer_todo_op`); no max_text cap on task content; `execute_todo_with_state` 164-220; state machine in `todo.rs` (see §12) |
| `think` | think.rs:13; 16; 20; schema 24-35 | `thoughts: string` **R**; `additionalProperties:false` | `Shared` (38) | No prepare → Raw; validate 42-46 keys + required string (does not enforce max_text_bytes) | `recorded: true` | Content `"------"`, ok true; cancel check first |
| `web_search` | web_search.rs:19; 22; 26; schema 33-47; `DEFAULT_WEB_SEARCH_LIMIT=10`, `MAX_WEB_SEARCH_LIMIT=20` (15-16) | `query: string` **R**; `recency: string` **O** enum day/week/month/year; `limit: number` **O** (clamped 1-20, default 10); `max_tokens: number` **O** (accepted, ignored); `temperature: number` **O** (accepted, ignored); `num_search_results: number` **O** alias for limit; `additionalProperties:false` | `Shared` (49) | No prepare → Raw; validate 57-81: keys, query non-empty & ≤max_text_bytes, recency enum, optional numbers | `query`, `backend:"gateway"`, optional `recency` (only when Some) | limit: explicit `limit` wins over `num_search_results`; 0 → default 10; clamp 1..=20; `truncate_head` output; summary `web_search {query}`; port timeout owned by adapter; output truncation engine cap; cancel check before port call |
| `ask` | ask.rs:19; 22; 26; schema 34-74; `parse_ask_questions` 195-350 | `questions: array minItems 1` **R** of `{id: string R, question: string R, header?: string, hint?: string, options: array R of {label: string R, description?: string, preview?: string} addProps false, multi?: boolean, recommended?: number}` item addProps false; top addProps false | `Exclusive` (default) | `ParsedArgs::Ask { questions: Vec<AskQuestion> }`; validate=prepare keys+parse (91-100); parse does not enforce max_text cap | Cancel: `{cancelled: true}` (ok=false, error Cancelled, content `(cancelled)`). Success: `{questions: [...], answers: [...]}` after verifying answers match question ids; content formatted answers truncated via `truncate_text(max_output_bytes)` | Question ids non-empty unique; question text non-empty; option labels non-empty, not reserved runtime labels (`RESERVED_ASK_LABELS`), unique per question; recommended out-of-range dropped; header/hint trimmed & blank→None; no cap on counts (test engine.rs:5345); ask prompt emits `AskRequested`; cancel path also signals `ctx.cancel_slot` if present (ask.rs:150-164) |
| `ast_edit` | ast_edit.rs:177; 185; 189; schema 195-223; caps 18-24 | `ops: array minItems 1` **R** items `{pat: string R, out: string R} addProps false`; `paths: array minItems 1` **R** of string; top addProps false | `Exclusive` (default) | `ParsedArgs::AstEdit { ops, paths }`; validate/prepare keys + `parse_ast_edit_ops`/`parse_ast_edit_paths` (237-248) | Preview: `applied:false`, `totalReplacements`, `filesTouched`, `filesSearched`, `files:[path]`, optional `parseErrors:[…]`, optional `diff` (per-file numbered blocks `path\n<diff>` joined), `generation` (store gen), `pending:true` (only when files non-empty); no files → content `"No replacements made"`, details without generation/pending. Resolve via write `xd://resolve`: `action:"apply"`, `applied:[path]`, `failed:[file: reason]`, `retained`, `pending` (=retained), `discarded:false`, `label`, `reason`, `generation`, optional `diff`. Reject via `xd://reject`: `action:"discard"`, `applied:[]`, `failed:[]`, `retained:false`, `pending:false`, `discarded:true`, `label` (null if none), `reason`, `generation`; nothing staged → success `"Nothing to reject; no pending action remains."` with details label null/gen current | `MAX_AST_EDIT_OPS=16`, `MAX_AST_EDIT_PATHS=64`; `STAGING_STORE_CAP=4`; preview content head-truncated; resolve pre-checks ALL files via bounded re-read + `stable_text_hash` vs `before_hash` (stale/too-large/unreadable → zero writes, Conflict, batch retained); write failures retain failed+not-yet-attempted remainder; generation guard prevents clobbering; apply writes + `publish_snapshot` |
| `eval` | eval.rs:24; 27; 31; schema 38-51 | `language: string` **R** enum `["py"]`; `code: string` **R**; `title: string` **O** (validated only); `timeout: number` **O** (seconds; 0 disables; clamp 1..=3600; default 30); `reset: boolean` **O**; `additionalProperties:false` | `Exclusive` (default) | `ParsedArgs::Eval { code, timeout_ms, reset }`; `parse_eval_args` 108-123: keys, language must equal "py", code ≤ max_text_bytes, title optional str, `eval_timeout_duration`, reset default false | `language:"py"`, `stateless`, `persistent:true` only when `!stateless`, `exit_code` when `Some`, `timed_out:true` when timed out, `cancelled:true` on cancel. Content: combined stdout/stderr; timeout notice; nonzero exit appends `Command exited with code N` (code 127 adds "bundled python3 unavailable in this build"); zero empty → `(no output)`; unknown exit → `[Exit code: unknown]`; cancel appends `[Command cancelled]`. ok=false for timeout/`CommandFailed`/cancel; error codes Timeout/CommandFailed/Cancelled. | `ctx.eval_kernel` if Some → `EvalKernelRequest {code, session_id, reset, timeout_ms, cwd: root().unwrap_or_default(), max_output_bytes, cancel}`; port `NotFound` falls back to shell path; stateless = no port kernel (per-call), session mode retained kernel; temp file `eval-{id}.py`; timeout `Duration::from_millis(timeout_ms)`; `truncate_text(max_output_bytes)`; code ≤ max_text_bytes |
| `git` | git.rs:179; 182; 186; schema 191-216; constants 17-22 | `op: string` **R** enum `info,status,diff,log,show,files`; `rev?: string` (show, default HEAD); `path?: string` (show required; log optional; repo-relative validated); `base?: string`; `head?: string` (requires base); `staged?: boolean` (cannot combine base/head); `paths?: [string]`; `context?: integer min 0` (diff, clamped 20); `limit?: integer min 1` (log, default 20 clamp 100); addProps false; per-op allowed keys narrowed (parse_request 46-191) | `Shared` (218) | No prepare → Raw; validate 226-229 → parse_request | Per op: `info` → `{op:"info", inRepo:false}` or `{op:"info", inRepo:true, headKind:"ref", refName, branch (null possible), commit, isReftable}` / `{op:"info", inRepo:true, headKind:"detached", commit, isReftable}`; `status` → `{op:"status", staged, unstaged, untracked}`; `files` → `{op:"files", count}`; `diff` → `{op:"diff", base, head, staged, paths, context, bytes}`; `log` → `{op:"log", limit, path, count, shas}`; `show` → `{op:"show", rev, path, bytes, binary}` | log default 20 max 100; diff context clamp 0..=20; revisions validated (non-empty, no leading `-`, no NUL, no `:`, no `..`, no whitespace); paths repo-relative no leading `-`/absolute/`..`; output `truncate_head(max_output_bytes)`; binary show renders `[binary blob: N bytes]`, `binary:true`; no checkpoint/restore op exposed (description + parse reject `checkpoint/restore/commit`) |

Tool execution notes:
- `ToolExecution` returned by all tools; `duration_ms` set by engine (`execute_validated` / concurrent runner), not tools.
- Hooks/engine wrap results; `append_tool_result` (engine.rs:1810-1851) runs L1 `after_tool_call` mutators on execution before journaling, builds `ToolResultData { call_id, name: Some(name), ok, content, error, truncated, edit_context_before, edit_context_after, details, duration_ms }`, journals `EventKind::ToolResult`, emits live `AgentEvent::ToolResult`, then fires L0 observer `on_tool_result`.

### 10.2 `args.rs` helpers (complete inventory, `crates/aragent-engine/src/args.rs`)

| helper | anchor | behavior |
|---|---|---|
| `split_path_list_escaped(raw: &str) -> Vec<String>` | 15-50 | top-level `;` splitter; `\;`, `\{`, `\}`, `\\` literal (backslash removed); `;` inside `{…}` not split; parts trimmed; empties preserved |
| `split_path_list(raw: Option<&str>) -> Vec<Option<String>>` | 56-67 | wrapper: trim/drop empties; absent/blank/only-empties → `vec![None]` (workspace root sentinel) |
| `required_str` | 104-109 | present string else `missing string argument: {key}` |
| `required_nonempty_str` | 111-117 | + rejects `trim().is_empty()` |
| `required_present_str` | 122-128 | rejects only truly empty string (whitespace allowed for edit old / grep pattern) |
| `resolve_patch_input(args) -> Result<&str>` | 134-150 | only keys `input`,`patch`; exactly one present; non-string error; both/none error |
| `optional_usize` | 152-173 | None/Null→None; u64→usize; integral non-negative f64 floored (providers emit 10.0); others error |
| `optional_i64` | 178-193 | preserves negatives (tail reads); integral f64 accepted exactly (1.5 rejected); non-integer error |
| `optional_str` | 195-203 | None/Null→None; string only |
| `optional_bool` | 205-213 | bool only |
| `optional_f64` | 215-224 | finite number only |
| `shell_single_quote` | 227-229 | POSIX single-quote wrap escaping `'` → `'\''` |
| `ensure_bash_pty_async_supported` | 235-243 | rejects `pty==true` / `async==true` with InvalidRequest (false/absent ok) |
| `eval_timeout_duration` | 248-256 | absent → 30s; 0 → `Duration::ZERO`; n → `min(n, 3600)` seconds |
| `command_timeout_notice` | 261-268 | `[Command timed out after N seconds]` when finite non-zero, else `[Command timed out]` |
| `truncate_text(text, max) -> (String, bool)` | 270-282 | char-boundary head cut + `"\n… [truncated]"`; false if fits |
| `truncate_head(text, max) -> (String, bool)` | 288-346 | read-side head truncation: budget = min(max, 50 KiB), hard line cap 3000; single pass; single over-budget line falls back to char-boundary prefix; footer `\n… [truncated: showing {shown} of {total} lines ({bytes} bytes); use offset/limit or a narrower path]`; exact byte-identical return (incl CRLF) when under both caps |
| `combine_output(&ShellOutput) -> String` | 447-459 | stdout then (newline-separated if needed) stderr |
| `ensure_only_keys(args, allowed) -> Result<()>` | 463-481 | non-object → `arguments must be an object (accepted: …)`; first unknown key → `unknown argument: {key} (accepted: …)` |
| `summarize_tool(name, args) -> String` | 483-485 | `summarize_tool_capped(name, args, 160)` |
| `approval_prompt_text(name, args) -> String` | 489-491 | `summarize_tool_capped(name, args, 2000)` |
| `summarize_tool_capped(name, args, cap)` | 496-502 | delegates to `shared_registry().by_name(name).Tool::summarize`, unknown → bare name; truncates via `truncate_text(cap)` |

Budgets summary: read head 50 KiB/3000 lines (bounded also by `max_output_bytes` 256 KiB default); `truncate_text` default output cap 256 KiB; `max_text_bytes` default 1 MiB; bash timeout clamp 1..=3600 (0 disables, default host 300s); eval timeout default 30s clamp 3600 (0 disables); glob limit 1..=200; grep limit 1..=100 context 0..=20; ast_grep fixed 50; web_search limit 1..=20; git log 1..=100 default 20, context ≤20; edit batch ≤100 entries; apply_patch ≤100 files; ast_edit ops ≤16 paths ≤64; todo/ask/think no count caps; read whole-file cap 4 MiB; snapshot file cap 4 MiB.

---

## 11. `edit_core/` tree — modules, DecodedText, matching ladder, VirtualWorkspace, atomic write, hashline, SnapshotStore

### 11.1 Module map

`crates/aragent-engine/src/edit_core/mod.rs` (318 lines):
- `pub(crate) mod hashline; pub(crate) mod patch; pub(crate) mod replace; pub(crate) mod text; pub(crate) mod r#virtual;` (14-18).
- `pub(crate) type HashlineRegisters = Arc<Mutex<BTreeMap<String, Vec<String>>>>` (39).
- `EditMode { Replace (default), ApplyPatch, Hashline }` + `label()` `"Replace"|"ApplyPatch"|"Hashline"` (43-62).
- `EditSettings { mode: EditMode, enforce_seen_lines: bool }`, default Replace/false (66-75).
- `PreparedFile { path, source_path, kind: &'static str, before, after, new_tag: Option<String>, warnings: Vec<String> }` (81-91).
- `PrepareError { index: usize, error: ApiError }` (95-98); `PreparedReplace { before: String, after: String }` (102-105).
- `EditEngine<'a> { vw: VirtualWorkspace<'a>, settings, cancel, hashline_registers, pending_hashline_named, snapshot_store: Option<Arc<SnapshotStore>> }` (110-123).
  - `new(workspace, cancel, settings)` (126-139); `set_hashline_registers` (143); `set_snapshot_store` (149).
  - `prepare_replace(path, entries) -> Result<PreparedReplace, PrepareError>` (156-194): probe (Present/TooLarge/Absent handling: too large → InvalidRequest `"{path}: file is too large to edit ({limit}-byte read cap)"`; absent → NotFound); load, encode `before`, `apply_replace_batch`, encode `after`, `vw.set_working(path, Some(after_decoded))`.
  - `prepare_patch(ops) -> Result<Vec<PreparedFile>, PrepareError>` (197-202) → `patch::prepare_patch`.
  - `prepare_hashline(sections) -> Result<Vec<PreparedFile>, PrepareError>` (209-223) → `prepare_hashline_sections_with_registers(..., enforce_seen_lines, cancel, snapshot_store, hashline_registers, pending_hashline_named)`.
  - `commit(self) -> Result<CommitReport, CommitFailure>` (229-247): `vw.commit()`; on success applies `pending_hashline_named` fork to session register map via `hashline::clipboard::commit_batch`; on failure pending named registers are discarded.
- Snapshot publishing helpers: `invalidate_snapshot(store, root, path)` (251-253); `publish_snapshot(store, root, path, raw)` (259-269): key = `snapshot_key(root,path)`, normalized = `DecodedText::decode(raw).map(to_lf_string).unwrap_or_else(strip_bom+normalize_to_lf)`, `invalidate`, `record_with_raw(key, raw.as_bytes(), normalized, None)`; `publish_prepared_files(store, root, prepared)` (274-301): delete → invalidate source; move → relocate source→dest + record dest after (if keys differ) or publish dest; otherwise publish `file.path` with `file.after`; `rollback_note(report)` (306-318) formats "Rolled back: … . NOT rolled back: … ." or "Nothing was applied.".

`text.rs` (826 lines) — `DecodedText`:
- `LineEol { Lf, Crlf }` with `as_str` (17-31).
- `pub(crate) struct DecodedText { bom: bool, lines: Vec<String>, eols: Vec<Option<LineEol>> }` (34-38). Invariants (1-9): lines hold content without endings; `eols[i]` is that line's ending, `None` = no terminator (only final line or unterminated draft); re-encoding reproduces bytes exactly including single leading BOM; NUL rejected at decode.
- `decode(text) -> Result<Self>` (42-70): NUL → `InvalidRequest("text contains a NUL byte; only text files can be edited")`; strips one leading BOM; splits on `\n`, marks `Crlf` when segment ends `\r`, else `Lf`; remaining non-empty tail gets `eols=None`.
- `encode(&self) -> String` (73-84): BOM + each line + its own EOL.
- `to_lf_string(&self) -> String` (87-96): BOM dropped, one `\n` per terminated line.
- `content_tag(&self) -> String` (104-111): calls `super::hashline::hash::compute_lines_hash` over `(line, eol.is_some())` — see §11.4 tag algorithm.
- `lines(&self) -> &[String]` (113); `set_eol(index, eol)` (116-120).
- `splice_lines(start, delete_count, new_lines)` (129-199): exact EOL assignment rules: inserted line `i` inherits deleted line `i` ending if present; interior inserted line uses last deleted ending, then preceding line's, then following, then LF; final inserted line at EOF keeps deleted tail termination / pure append previous last; pure append to unterminated final line adds LF to previous last line while inserted last keeps `None`; drains/splices lines+eols.
- `payload_lines(payload_lf) -> (Vec<String>, bool)` (209-221): split LF payload into lines + whether it ended with newline.
- `to_lf` (223), `is_js_whitespace` (230), `js_trim`/`js_trim_start`/`js_trim_end` (246-264), `normalize_for_fuzzy` (267), `normalize_unicode` (299), `levenshtein_distance` (326), `similarity` (376), `is_non_empty_line` (389), `count_leading_whitespace` (395), `get_leading_whitespace` (404), `detect_indent_char` (410), indent profile/tab↔space conversion helpers (430-598), `adjust_indentation(old_text, actual_text, new_text) -> String` (598).

`replace.rs` (863 lines) — matching ladder:
- Module contract (1-45): order `Exact → TrailingSpace → UniformIndentShift → Fuzzy`; at each rung **all** matches collected; >1 at an earlier rung is ambiguity error and **never falls through** to a later rung (exception: Fuzzy accepts decisive dominant best); zero at all rungs = NotFound; rungs 2–4 match whole lines only and consume matched lines incl. endings; no-op (`old` == `new` after LF normalization) rejected before matching.
  - `Exact`: substring occurrences in LF text (overlaps counted).
  - `TrailingSpace`: whole-line sequences equal after trimming trailing spaces/tabs from both sides, line by line; replacement spliced verbatim.
  - `UniformIndentShift`: whole-line sequences whose leading `[ \t]*`-stripped content is identical line-by-line and every non-blank file-indent differs from old-indent by one common delta `D` (`Insert(D)` or `Remove(D)`); blank old lines match whitespace-only file lines and don't affect `D`; replacement re-indented by `D` (Insert prepends to non-blank lines; Remove strips D from replacement's indent after reference/at start when present).
  - `Fuzzy`: whole-line windows of normalized lines (relative-indent-depth prefix) average `similarity >= 0.95`; accepted if unique or decisively dominant (best ≥ 0.97 and ≥ 0.08 above runner-up); no-depth retry when best in `[0.8, 0.95)`; replacement re-indented via `adjust_indentation` (uniform delta + tab↔space ratio when profiles prove it).
- `MatchRung { Exact, TrailingSpace, UniformIndentShift, Fuzzy }`, `label()` `"exact"|"trailing-space"|"uniform-indent"|"fuzzy"` (51-70); `Candidate { start_line, end_line_exclusive, prefix, suffix, ends_at_boundary, replacement_lf, rung }` (72-82); `ReplaceBatchError { index, error }` (84-87); `ambiguous()` builds `Conflict("multiple occurrences of old text (N matches at lines …; {rung} rung); provide more context so the match is unique")` (89-98); `line_number_at` (100); `apply_candidate` (115); rung candidate fns `exact_starts`/`exact_candidate` (157-202), `trailing_space_candidates` (208-232), `uniform_shift_at`/`apply_indent_shift`/`uniform_indent_candidates` (246-355); fuzzy constants `FUZZY_THRESHOLD=0.95`, `FUZZY_FALLBACK_THRESHOLD=0.8`, `FUZZY_DOMINANT_MIN=0.97`, `FUZZY_DOMINANT_DELTA=0.08` (357-360), helpers 362-521; `applied_or_noop` (523-531) rejects resulting no-op; `NOT_FOUND_FRAGMENT_MAX_LINES=20`, `NOT_FOUND_FRAGMENT_MAX_CHARS=1024`, `not_found_fragment` (533-565); `apply_replace_once(text, old, new) -> Result<DecodedText>` (565-629): old empty error, NUL in old/new error, no-op error, ladder, NotFound message + actual file fragment; `apply_replace_batch(before, entries, cancel)` (632-648): sequential post-state, cancel check per entry, stop at first failure with index, nothing written.

`virtual.rs` (854 lines) — `VirtualWorkspace`:
- Module contract (1-23): prepare-all staging over existing `Workspace` port (trait unchanged); commit writes creates/updates first in load order then removals (move writes destination before removing source); failure/cancel rolls back committed entries in reverse from `before` snapshots using non-cancelled host calls; reports honestly (unrollbackable too-large before or failed rollback in `not_rolled_back`); no lock across await.
- `Probe { Present, Absent, TooLarge { limit } }` (28-36); `StagedFile { path, before: Option<DecodedText>, before_mode: Option<u32>, before_too_large: Option<usize>, working: Option<DecodedText>, unloaded_exists: bool }` (40-47) with `exists_working`, `changed`, `is_removal` (49-70); `CommitReport { applied: Vec<String>, rolled_back: Vec<String>, not_rolled_back: Vec<String> }` (73-83); `CommitFailure { error: ApiError, report: CommitReport, failed_path: Option<String> }` (86-90); `VirtualWorkspace<'a> { workspace: &'a dyn Workspace, cancel, staged: Vec<StagedFile> }` (93-97).
- API: `new(workspace, cancel)` (105-109); `root()` (112-114); `probe(path) -> Result<Probe>` (122-171): loads whole via `read_whole_cancelled`; `Whole(text)` → decode + `file_mode`; `TooLarge` → `unloaded_exists` entry; `NotFound` → absent; `Present` if working, `TooLarge` if unloaded_exists, else `Absent`. `load(path) -> Result<&DecodedText>` (174-193): Present/NotFound/TooLarge errors ("refusing to rewrite a truncated read"). `exists` (196-198). `create(path, content)` (201-209): errors Conflict if exists. `delete(path)` (212-224): allows deleting too-large from unloaded state; absent NotFound. `set_working(path, Option<DecodedText>)` (228-238). `working(path) -> Option<&DecodedText>` (241-246). `after_text(path) -> String` (249-254). `check_expected(path, expected, before_too_large)` (262-298): re-reads bounded; `Some(expected)` exact string match or Conflict `"{path} changed after the edit was prepared; re-read it and re-issue the edit"` (NotFound also conflict); `None && before_too_large` skip; `None` creation must still NotFound else Conflict `already exists (created after the edit was prepared)`. `commit(self)` (306-414): order writes then removals; per entry cancel check → check_expected → `write_text_cancelled` or `remove_file_cancelled`; all ok → CommitReport applied paths; failure → reverse rollback committed entries via `write_text_with_mode`/`remove_file` (non-cancelled), failures push to `not_rolled_back`+`applied`, returns `Err(CommitFailure)`; too-large deletion cannot be rolled back.
- Test helper `test_support::MemoryWorkspace` (418+): in-memory map, modes, too-large paths, fail_write_at/fail_remove_at/cancel_after_writes, etc.

`patch.rs` (1533 lines): `MAX_PATCH_FILES=100` (31); envelope markers `*** Begin Patch`, `*** End Patch`, `*** End of File` (33-35); `HunkLine`/`Hunk`/`PatchOp` (38-56); path prefix stripping `header_path`/`strip_path_noise`/metadata prefixes (98-149); hunk header parsing incl. unified ranges/line hints/top-of-file (151-274); `parse_patch(patch) -> Result<Vec<PatchOp>>` (338-455) supports Add File/Delete File/Update File (+ optional `*** Move to:`) with hunks, context, `-`/`+` rows; `parse_update_body` (457); `parse_one_hunk` (493); `seek_apply_patch_sequence` (601); indent/tabs normalization helpers (639-741); `apply_hunks(text, hunks, path) -> Result<DecodedText>` (878-...). `prepare_patch` (in patch.rs; returns `Vec<PreparedFile>` via `VirtualWorkspace`; kinds add/update/delete/move).

### 11.2 `atomic_write` location(s) — engine vs android

- **Engine:** no atomic-write implementation. Engine tools call the `Workspace` seam: `write_text` / `write_text_cancelled` (and rollback `write_text_with_mode`); `VirtualWorkspace::commit` (edit_core/virtual.rs:306-414) orchestrates multi-file commit + compensating rollback but delegates durability to host `Workspace` implementations. `write` tool description says "Atomically write…" because host implementation is atomic.
- **Android host:** 
  - `crates/aragent-android/src/atomic_write.rs`: shared synchronous primitive `atomic_write_sync(target, bytes, options)` (line 255-290). Invariants (module doc 1-27): exclusive temp file (`create_new`, unique tag retry up to `MAX_TEMP_ATTEMPTS=64`) in target's directory; 64 KiB chunks (`CHUNK_BYTES=64*1024`) with cancellation check before each; `flush` + `sync_all`; requested mode re-applied after sync before rename; `fs::rename` is commit point; temp guard disarmed after rename; parent dir sync via `DirSync::BestEffort` (ignores errors) or `DirSync::Required` (propagates). `AtomicWriteOptions { mode: Option<u32>, sync_dir: DirSync, cancelled: &AtomicBool, commit_gate: Option<&CommitGate> }` (56-76); `CommitGate` single-use mutex gate closing cancel-vs-rename race (`abort`/`rename`, 82-128); `AbortGuard` and temp-file guard elsewhere in file.
  - `crates/aragent-android/src/workspace.rs`: `write_text_with_mode_bits` (152-177) resolves target + calls `write_atomic_with_mode`; `write_text` (661-665), `write_text_cancelled` (667-676), `write_text_with_mode` (690-698); `write_atomic_with_mode(root, target, bytes, mode_override, external_cancel)` (992-1078) canonicalizes parent and enforces `canonical_parent.starts_with(root)` + regular-file/no-symlink target, computes mode via `effective_mode` (existing mode preserved; new `FILE_MODE`; `#!` adds `0o111`); spawns cancellation watcher bridging `CancelSignal` to `AtomicBool` + `gate.abort()`, runs `atomic_write_sync` on `spawn_blocking` with `DirSync::BestEffort`, maps Interrupted+cancelled → `ApiError::cancelled()`; `write_atomic` (1087-1089) convenience.
  - Other android atomic writers: `crates/aragent-android/src/store/blob.rs` uses `atomic_write_sync` with `DirSync::Required` (blob.rs:13,83); `store/meta.rs:146-152` temp file + `fs::rename` (+ parent? see file); engine never writes files directly.

### 11.3 Hashline module map and API (`edit_core/hashline/`)

Files: `mod.rs` (2166), `parser.rs` (1791), `apply.rs` (1454), `snapshot.rs` (615), `clipboard.rs` (463), `recovery.rs` (366), `block.rs` (234), `hash.rs` (146), `mismatch.rs` (89), `budget.rs` (46), `syntax.rs` (27), `fixtures/` dir.

- `hash.rs` (§11.4): tag + normalization primitives.
- `parser.rs`: pure section/hunk parser. Key API: `split_patch_sections(input, cwd) -> Result<Vec<PatchSection>, String>` (696); `parse_section_body(diff) -> Result<ParsedPatch, String>` (1515); `collect_anchor_lines(&[Edit]) -> Vec<u32>` (1691); `has_anchor_scoped_edit(&[Edit]) -> bool` (1730); `max_expanded_range_lines() = 100_000` (const `MAX_EXPANDED_RANGE_LINES` 20, fn 1743); display prefix helpers `is_display_header` (936), `strip_one_leading_prefix` (970), `leading_prefix_number` (975), `is_read_metadata_line` (1127), `is_hunk_header_text` (600), `payload_bytes` (56); constants `REGISTER_NAME_MAX=64`, warning strings `REPLACE_PAIR_COALESCED_WARNING`, `BARE_BODY_AUTO_PIPED_WARNING`, `EMPTY_PUT_AUTO_CUT_WARNING`, `CUT_COLON_IGNORED_WARNING`, `READ_METADATA_IGNORED_WARNING`, and structural protocol error messages (lines 24-100+). Grammar: `[PATH#TAG]` sections with `PUT` (`PUT N.=M:`, `PUT <N:`, `PUT >N:`, `PUT >$:`, `PUT N.=M @name` clipboard paste), `CUT` (`CUT N.=M`, `CUT N*`, optional `@name` capture), `REM`, `MV DEST`, block anchors `N*`; line numbers always index original snapshot (module docs 1-7).
- `block.rs`: `resolve_block_edits(edits, text, path, warnings) -> Result<Vec<Edit>, String>` (115-...) expands `Block` edits via `pi_ast::block::block_range_at` (compiled grammar required; unavailable language → no span → caller's unresolved path: error for replace/cut, warning degradation for after-block ops); `is_structural_closer` (41).
- `apply.rs`: `ApplyResult { text, first_changed_line: Option<u32>, warnings: Vec<String> }` (26-31); `apply_edits(text, edits, clipboard) -> Result<ApplyResult, String>` (40); `apply_edits_checked(text, edits, clipboard, cancel: Option<&CancelSignal>, path: Option<&str>, budget: &mut Budget) -> Result<ApplyResult, String>` (54); `APPLY_CANCELLED` sentinel (used by mod.rs: 783-787); repairs mis-landed/mis-boundaried patches per OMP TS 18.1.5 with warnings (module docs 1-21: replacement-indentation repair, after-insert landing shifts, boundary-echo normalization, syntax-probe-verified boundary-variant repair).
- `clipboard.rs`: `Clipboard { named: BTreeMap<String, Vec<String>>, lines: Option<Vec<String>>, pending_anon_cuts: Vec<String> }` (12-18); `start_batch(named)` (29); `commit_batch(&Clipboard, &mut session) -> Result<(), String>` (85); size accounting `lines_bytes`/`named_bytes`/`batch_bytes` (41-75); `has_clipboard_edit` (111); `validate_sequence(edits, batch, budget)` (242); `resolve` (279); named registers persist per session, anonymous register batch-local.
- `mismatch.rs`: `MISMATCH_CONTEXT: u32 = 2` (7); `format_anchored_context(anchors, file_lines)` (16); `mismatch_message(...)` (52) for stale-tag reply with `LINE:TEXT` rows ±2 and `*` markers.
- `recovery.rs`: `RecoveryResult { text, first_changed: Option<u32>, warnings }` (26-31); `try_recover(store, key, tag, normalized, resolved, batch, cancel, budget) -> Result<Option<RecoveryResult>, String>` (314); stale-tag recovery by remapping anchors through unchanged lines (all anchored lines must map to one unchanged contiguous region and one offset; else fail closed); warnings `RECOVERY_EXTERNAL_WARNING`, `RECOVERY_SESSION_CHAIN_WARNING`, `RECOVERY_LINE_REMAP_WARNING` (17-25).
- `budget.rs`: `MAX_BATCH_EXPANDED_EDITS=200_000`, `MAX_BATCH_BYTES=24 MiB`, `MAX_SESSION_REGISTER_BYTES=16 MiB` (10-16); `Budget` charges before allocation: `charge_edits` (28), `charge_bytes` (37).
- `syntax.rs`: `parses_cleanly(path, text) -> bool` (18-27) via `pi_ast::parse_cache::parse_cached`; unavailable language/unrecognized/parse failure all false; used only to allow/warn structural repairs.
- `mod.rs` public(crate) API:
  - `parse_hashline(input) -> Result<Vec<HashlineSection>>` (73-95): rejects NUL, `split_patch_sections(input, None)`, empty sections error, `parse_section_body` each; `HashlineSection { path: String, tag: Option<String>, section: parser::PatchSection, parsed: parser::ParsedPatch }` (58-63).
  - `parse_section_header(line) -> Option<(String, String)>` (97-109): `[path#TAG]`, tag exactly 4 hex chars → uppercase.
  - `is_display_header(line)` (111-114); `strip_write_display_prefixes(content) -> (String, bool)` (122-146): strict uniform numbered-prefix/header stripping first, then retry ignoring a first non-blank display header; `strip_hashline_prefixes(content)` alias (148-152) used by WriteTool.
  - `strip_uniform_display_prefixes` (175-215): only strips when every non-empty non-metadata line is either a header or has a leading number prefix, and numbers count up by one (`numbers_count_up_by_one` 157-172), preserving empty rows.
  - Seen-line constants: `SEEN_LINE_REVEAL_CAP=40`, `SEEN_LINE_REVEAL_ROW_CAP=80`, `SEEN_LINE_REVEAL_MAX_COLUMNS=512` (218-223); `assert_seen_lines(store, key, path, tag, edits, normalized)` (297+): fails with `ErrorCode::Unavailable` when a touched line was not recorded as seen; echoes limited unseen-line context.
  - `prepare_hashline_sections(vw, sections, enforce_seen_lines, cancel, store)` (427-432); `prepare_hashline_sections_with_registers(..., session_registers, pending_named)` (444-463); `prepare_hashline(vw, input, enforce_seen_lines, cancel, store)` (524-532); `prepare_sections_inner` (465-515): refuses `enforce_seen_lines` without store (`Unavailable` message mentions PR 2.5), clones session named registers into batch, charges bytes, prepares sections in order, validates register bound against scratch copy, returns pending named map; `prepare_section` (554-766): rejects clipboard ops in interleaved same-file sections (565-571), requires tag (`missing_tag_message` 414-419), loads via `vw.load`, checks raw-status conflict when live tag matches but stored raw differs (591-601), verifies tag, handles block resolution on live or stored snapshot text (602-629), charges budget, stale-tag handling: head/tail-only edits accept drift with `HEADTAIL_DRIFT_WARNING` (49-51, 649-654), anchored edits attempt `recovery::try_recover` when store present (`Ok(None)` → stale-tag error; cancelled sentinel → Cancelled) (655-694), `REM` deletes (695-705), `enforce_seen_lines` check (707-711), apply via `apply_checked` (713), rejects no-op unchanged result (`"{path}: hashline section is a no-op; refusing to report success without changes"`, 716-719), restores detected line ending + BOM and re-decodes (722-729), computes `new_tag = compute_file_hash(&after_normalized)` (730), stages move (`destination exists` conflict; creates dest + deletes source; kind `"move"`) or replace/update (kind `"hashline"`) with `new_tag: Some` (732-765). Mixed-ending files are normalized to the detected dominant ending on write (module docs 15-20); `new_tag` basis: normalized LF text (`compute_file_hash`), independent of EOL/BOM/trailing whitespace.

### 11.4 Hashline tag algorithm and `normalize_to_lf`

`hash.rs`:
- `HASH_LENGTH: usize = 4` (10). `trim_hash_line(line)` trims trailing `' '`, `'\t'`, `'\r'` (12-14).
- `normalize_hash_text(text) -> String` (18-31): split on `'\n'` (preserving `\n` joins), trim trailing `[ \t\r]` from each line; only used for hash compatibility helpers.
- **Content tag algorithm** `compute_lines_hash<'a>(lines: impl IntoIterator<Item = (&'a str, bool)>) -> String` (34-43): `xxhash_rust::xxh32::Xxh32::new(0)`; for each `(line, terminated)` update with `trim_hash_line(line).as_bytes()`, then `b"\n"` if terminated; `digest() & 0xffff`, formatted `format!("{value:04X}")` (4 uppercase hex digits). Stable across EOL style, BOM, trailing-whitespace; adding/removing terminal newline changes tag.
- `compute_file_hash(text) -> String` (46-56): splits with `split_inclusive('\n')`; segment ending `\n` → `(line without `\n`, true)` else `(segment, false)`; delegates to `compute_lines_hash`. (Note a trailing `\r` before `\n` in CRLF is trimmed by `trim_hash_line`, hence EOL invariance; fixture `compute_file_hash("a\r\nb\r\n") == "9A46" == compute_file_hash("a \nb\t\n")` at 102-118.)
- `DecodedText::content_tag` (text.rs:104-111) uses same `compute_lines_hash` over decoded lines + eol.is_some(), so read/edit mint identical tags.
- `LineEnding { Lf, Crlf }` (60-63); `detect_line_ending(content)`: first occurrence wins (`find("\r\n")` before `find('\n')` => Crlf, else Lf) (65-74).
- **`normalize_to_lf(text) -> String` rules** (77-83): if `!text.contains("\r\n")` return a copy unchanged (including lone `\r` and no-newline text); otherwise `text.replace("\r\n", "\n")`. **Lone CR (`\r` without `\n`) is content, not a line ending** — preserved (tests 123-136: `"a\rb\r"` unchanged; `"a\r\nb\rc\nd"` → `"a\nb\rc\nd"`; `"\r\n"` → `"\n"`; `"\r"` → `"\r"`). Matches OMP `crates/edit/src/text.rs::normalize_to_lf`.
- `restore_line_endings(text, ending)`: Lf copy; Crlf `.replace('\n', "\r\n")` (85-91); `strip_bom(content) -> (&str, &str)` returns `("\u{feff}", rest)` or `("", content)` (93-98).
- **`strip_hashline_prefixes` site in WriteTool:** module import `write.rs:9`; used in `parse_write_args` at `write.rs:129` for validation only (result discarded there; original content kept in parsed args) and in `execute_parsed_args` at `write.rs:178` before pre-read/write (`let (stripped, was_stripped) = strip_hashline_prefixes(content);`); non-xd writes use stripped content and if stripped add note to success content (`"ok\nNote: auto-stripped hashline display prefixes from content before writing."`, write.rs:203-207). `xd://` paths never strip (branch returns earlier, 145-173).

### 11.5 SnapshotStore — **LANDED** (not pending)

Status: concrete implementation landed and wired: `edit_core/hashline/snapshot.rs:223-466`; re-exported `ports::SnapshotStore` (ports.rs:40); owned per actor (`engine.rs:557` capacity from `config.snapshot_cap_bytes`), passed in `ToolContext.snapshots` (`engine.rs:2134`), used by read/edit/write/ast_edit publishing and `EditEngine`, cleared on rewind (`engine.rs:894`), held across nested/runtime. `enforce_seen_lines` configurable (default false).

- Constants: `SNAPSHOT_MAX_BYTES = 4 * 1024 * 1024` (22); `MAX_PATHS = 256` (24); `MAX_VERSIONS_PER_PATH = 4` (26); `DEFAULT_MAX_TOTAL_BYTES = 8 MiB` (28).
- `LineIntervalSet` (33-121): sorted disjoint non-adjacent inclusive line intervals; `new`, `from_lines(&[u32])` (sort/dedup/merge adjacent), `is_empty`, `insert(line)`, `add_range(start,end)` (merges overlap/adjacent; reversed ignored), `contains(line)` binary search, `ranges() -> &[(u32,u32)]`.
- `Snapshot { path: String, text: String, raw: Option<Arc<[u8]>>, hash: String, seen_lines: Option<LineIntervalSet> }` (123-146); `raw_bytes()`.
- `RawVersionStatus { Missing, Matches, Differs }` (148-156).
- `SnapshotStore { inner: Mutex<Inner> }` (223-225): `new()`, `with_capacity(max_total_bytes)` (230-236); `record(path, text, seen_lines) -> Option<String>` (245); `record_with_raw(path, raw, text, seen_lines)` (255); `record_shared_raw(path, raw: Arc<[u8]>, text, seen_lines)` (269); internal `record_inner` (279-339): rejects if text/raw > 4 MiB or single record > cap; computes `compute_file_hash(text)`; touch LRU; identical hash+text refreshes recency, updates raw if given, unions seen lines; else inserts newest, truncates to 4 versions, evicts LRU/byte budget; returns tag. `raw_status(path, hash, raw) -> RawVersionStatus` (342-360): finds stored version by hash; no raw → Missing; exact bytes → Matches; else Differs. `record_seen_lines(path, hash, lines)` (363-376); `head(path) -> Option<Snapshot>` (379-385); `latest_raw(path) -> Option<Arc<[u8]>>` (388-394); `by_hash` (397-408); `by_content` (411-423); `invalidate(path)` (426-433); `relocate(from, to)` (436-459): moves history, rewrites paths, merges by hash preferring existing (fills raw if missing), truncates to 4, touches to-path; `clear()` (462-466).
- Keys: `canonical_key(path)` symlink-resolved absolute path (fallback resolved parent+name, then input) (482-495); `snapshot_key(workspace: Option<&Path>, path)` = canonical key of root.join(path) or path unchanged when no root (497-503); `format_header(display_path, tag)` = `[path#TAG]` (505-508); `merge_seen_lines` (468-478) keeps `None` until non-empty lines supplied.

---

## 12. `todo.rs` and `StagingStore` (post-PR2.4 shapes)

### 12.1 Engine todo state machine (`crates/aragent-engine/src/todo.rs`, 743 lines)

Types (anchors):
- `DEFAULT_TODO_INIT_PHASE: &str = "Tasks"` (9).
- `TodoStatus` (13-19, snake_case): `Pending, InProgress, Completed, Abandoned, Blocked`.
- `TodoItem { content: String, status: TodoStatus, blocker: Option<String> }` (22-27; blocker skipped None).
- `TodoPhase { name: String, tasks: Vec<TodoItem> }` (30-33).
- `TodoOp` (37-47, lowercase Deserialize): `Init, Start, Done, Rm, Drop, Block, Unblock, Append, View`; `as_str` (49-62).
- `TodoCompletionTransition { phase: String, content: String }` (66-69, Serialize).
- `TodoInitListEntry { phase: String, items: Vec<String> }` (72-75, Deserialize).
- `TodoParams { op: Option<TodoOp>, list: Option<Vec<TodoInitListEntry>>, task: Option<String>, phase: Option<String>, items: Option<Vec<String>>, reason: Option<String> }` (78-85, Default + Deserialize).

Behavior / helpers:
- Lookup is by exact task content / phase name, never IDs: `find_todo_task` (91-98), `find_todo_phase` (100-102), `resolve_todo_task` (104-133) errors with guidance if content looks like `task-N` (`is_todo_task_id` 135-140: prefix `task-` + all digits); `resolve_todo_phase` (142-161); `todo_task_targets` (163-186).
- `init_todo_phases` (188-228): replaces list; flat `items` init uses phase `DEFAULT_TODO_INIT_PHASE` when phase missing/empty; errors per entry; empty phase name allowed; non-empty items required.
- `append_todo_items` (230-265): appends to existing phase or creates named phase; errors if no phase target.
- `remove_todo_tasks` (267-284): `rm` removes task(s), `drop` marks Abandoned? (implementation at 267-284 handles task/phase targets; errors if none); `normalize_todo_blocker(reason)` (286-294); `apply_todo_entry` (296-365): dispatch Init/Start/Done/Rm/Drop/Block/Unblock/Append/View, mutates phases and pushes errors; `normalize_todo_in_progress` (367-395): if >1 InProgress keeps first and demotes others to Pending; if none InProgress promotes first Pending task to InProgress (single-pointer invariant); `todo_completion_transitions(previous, updated)` (397-428): returns tasks whose status changed to Completed keyed by (phase, content); `format_todo_summary(phases, errors, read_only)` (430-550) renders remaining tasks, blockers, completed counts, errors; `todo_status_label` (552-560); `infer_todo_op(raw, has_existing_phases)` (563-588): non-empty `list` → Init; non-empty `items` + non-empty `phase` → Append; non-empty `items` with no existing phases → Init; else None; `validate_todo_list` (590-599): each list phase must have ≥1 item; `resolve_todo_params(raw, has_existing_phases)` (601-636): serde parse, infer missing `op` (repairs object missing op when inferable), wrap errors as `InvalidRequest("Invalid todo arguments: …")`, explicit invalid op message `"\"op\" must be a valid operation"`; `apply_todo_params(previous, params)` (638-647): clone, apply entry, errors accumulated, normalize in-progress, return `(phases, errors)`.

Persistence:
- Live state in actor `todo_phases: Arc<Mutex<Vec<TodoPhase>>>` (engine.rs:495, 585, cloned into each ToolContext.todo_state engine.rs:2138).
- Tool output is authoritative JSON details (includes `phases`, `summary`, etc.); on session open/rewind, `ports::todo_phases_from_events(&events)` restores phases from durable todo tool results (prefers last successful; legacy fallback handled in ports; engine.rs:863-869, 3110-3114). Storage label in details always `"session"`.
- Tool wrapper: `execute_todo_with_state(state, args)` (tools/todo.rs:164-220) returns failed execution with details `{op, phases: previous, storage:"session", error}` on param errors, otherwise details `{op, phases: effective, storage:"session", summary}` + optional `completedTasks`, content = JSON string of details; on errors: ok=false with error `Todo operation failed: …`; detail note: `todo` op `drop` etc. message tests at todo.rs.

### 12.2 `StagingStore` / `ast_edit` shapes (`tools/ast_edit.rs`, post-PR2.4)

- `STAGING_STORE_CAP: usize = 4` (18); `MAX_AST_EDIT_OPS=16` (23); `MAX_AST_EDIT_PATHS=64` (24).
- `ByteEdit { path: String, base_hash: u64, before: String, after: String, replacements: u32 }` (30-37) + `before_hash(&self) -> u64` alias (41-44); `base_hash` is FNV-1a `stable_text_hash` of preview-time content (`ports.rs:1308`).
- `StagedBatch { label: String, files: Vec<ByteEdit>, generation: u64 }` (49-55).
- `StagingInner { stack: Vec<StagedBatch>, generation: u64 }` (57-61); `StagingStore { inner: Mutex<StagingInner> }` (69-71), `Default` (73-77).
- Current method surface (`impl StagingStore`, 80-155): `new()`, `generation()`, `len()`, `is_empty()`, `snapshot() -> Vec<StagedBatch>` (oldest-first), `newest_with_generation() -> (Option<StagedBatch>, u64)` atomically captures top + generation, `stage(label, files) -> u64` bumps generation then pushes batch and evicts oldest while len > 4 (returns new gen = batch.generation), `take_newest() -> (Option<StagedBatch>, u64)` atomically pops newest and bumps generation only if popped (returns pre-pop generation), `finish_resolve(started_generation, failed_files) -> bool` mutates only if generation matches and stack non-empty: no failures → pop; failures → replace top.files with failed remainder; bumps generation; `clear()` clears stack and bumps generation (so in-flight resolve/reject becomes no-op).
- Current resolve/reject shapes (post-PR2.4): **no `ast_edit {op}` form**; `AstEditTool` only previews and stages. `write` with `path: "xd://resolve"` (content = reason, verbatim) → `execute_ast_edit_resolve(ctx, reason)`: `(staged, started_generation) = store.newest_with_generation()`; if none → ok=false, error `InvalidRequest("no staged ast_edit preview")`, content `"No staged ast_edit preview to apply."`, details staged_details("apply", [], [], false, false, None, reason, generation). If staged: **D7 stop-on-stale**: re-reads every file bounded (`read_whole_cancelled`) and compares `stable_text_hash` to `before_hash`; any Stale/TooLarge/unreadable collects `"{path}: changed since preview (stale)"` / `"…too large to verify…"` / `"…unreadable…"`; if any, **writes zero files**, ok=false error `Conflict("staged ast_edit batch is stale: …")`, content `"Staged batch is stale — no files were written: … The staged batch remains pending; retry with xd://resolve or discard with xd://reject."`, details with `failed: stale_failed`, `retained:true`, `pending:true`, `label`, `reason`, `generation`. All fresh → sequential writes via `write_text_cancelled`; each success `publish_snapshot`, applied.push, numbered diff collected; first write failure retains failed + remaining files (`failed_files`), stops; `finish_resolve(started_generation, failed_files)`; `retained = !failed_files.is_empty() && finish_applied`; ok = failed empty; content `"Applied: {label} ({n} file(s)). Reason: {reason}"` (+ partial-apply wording); error if partial `Internal("ast_edit apply partially failed")`; details staged_details("apply", applied, failed, retained, false, Some(label), reason, started_generation) + optional `diff`. Cancellation aborts and returns error without mutating staged state.
- `write xd://reject` → `execute_ast_edit_reject(store, reason)`: `take_newest()`; none → ok=true content `"Nothing to reject; no pending action remains."`, details action discard, label null, generation current, discarded false; some → content `"Discarded: {label}."` or `"Discarded: {label}. Reason: {reason}"`, details staged_details("discard", [], [], false, true, Some(label), reason, generation).
- `staged_details(action, applied, failed, retained, discarded, label, reason, generation)` (389-405) exact keys: `action`, `applied`, `failed`, `retained`, `pending` (=retained), `discarded`, `label`, `reason`, `generation`.
- Engine rewind clears `staging_store` and `hashline_registers` (engine.rs:888-893; test 5019).

---

## Pass 2 — verification performed (re-reads + count spot-checks)

Re-read ranges (all read in full, not guessed):
- §1/§2/§3 anchor ranges: `ports.rs:1-1846` (full trait/type/impl region; 1843-3063 is tests) — re-checked trait/method line numbers via second `grep -n` pass; `protocol.rs:1-315` (full non-test file) — re-read and counted params/results; `domain.rs:1-700` and `domain.rs:1150-1760` (all cited structs/enums/events) — re-read; `ProtocolEventDecoder.kt:70-113` — re-read durable/session-id mapping verbatim.
- Tool inventory spot anchors re-read for schema/details: `apply_patch.rs:1-160,200-320`; `ask.rs:20-115,150-200,200-350`; `ast_edit.rs:1-420,420-660`; `ast_grep.rs:1-175`; `bash.rs:1-210`; `edit.rs:1-240,240-560`; `eval.rs:1-140,255-365`; `git.rs:1-450`; `glob.rs:22-125`; `grep.rs:1-160,245-275`; `read.rs:1-80,230-290,444-700`; `think.rs:14-62`; `todo.rs:20-220`; `web_search.rs:20-125`; `write.rs:25-165,195-280`; `args.rs:1-502`; `tools/mod.rs:1-115`; `diff.rs:140-230`.
- Other section anchors re-read as written: `engine.rs` actor/queue/loop/lifecycle ranges `55-1160`, `1655-1810`, `1853-2240`, `2395-2460`, `2461-3060`, `3060-3235`; `turn_loop.rs:1-1177`; `hooks.rs:1-460`; `compaction.rs:1-431`; `context_build.rs:1-255`; `policy.rs:1-230`; `pi-shell/src/policy.rs:290-470,760-1010`; `edit_core/{mod.rs:1-318,text.rs:1-210,virtual.rs:1-520,replace.rs:1-100,560-700,hashline/*.rs headers + mod.rs:1-220,400-560,560-775,snapshot.rs:1-160,220-615}`; `atomic_write.rs:1-120,245-300`; `aragent-android/src/workspace.rs:140-215,965-1095`; `todo.rs` engine + tools.

Counts (grep-verified totals, no samples):
- **Tools = 15** (`grep -A1 'fn name(&self) -> &str {' tools/*.rs` finds 15 names: apply_patch, ask, ast_edit, ast_grep, bash, edit, eval, git, glob, grep, read, think, todo, web_search, write) — matches `default_registry()` 15 entries (tools/mod.rs:51-69) and doc line "all 15 builtin tools" (tools/mod.rs:1).
- **RPC methods = 15** (`AppHost::execute` arms at engine.rs:2604-2825: session.list, session.create, session.open, session.delete, session.rename, session.fork, session.rewind, session.status, turn.prompt, turn.cancel, queue.list, queue.drop, approval.respond, ask.respond, models.list). Params structs = 13; Result structs = 12 (including `EmptyResult` and `QueueEntryResult`).
- **AgentEvent variants = 16** (domain.rs:1531-1735; 16 `#[serde(rename=…)]`; Kotlin `sessionIdOrNull` 16 arms; `durableSeqOrNull` 5 watermark kinds; durable journal mirrors = 7; ephemeral = 9).
- **EventKind journal variants = 7** (domain.rs:545-593): user.message, assistant.message, tool.result, turn.finished, session.renamed, session.compacted, ttsr_injection.
- **ToolContext fields = 21 public + private `_marker` = 22 total** (counted from ports.rs:878-913: workspace, file_search, shell, ask, web_search, eval_kernel, snapshots, git, todo_state, staging_store, hashline_registers, edit_settings, session_id, call_id, cancel_slot, cancel, progress, invoker, depth, parent_call_id, limits, `_marker`). `ParsedArgs` variants = 10. `Workspace` methods = 18 (including 6 `*_cancelled` + `read_ranges`, `read_whole`).

Explicit gaps / discrepancies recorded instead of guessing:
1. **`AttachmentKind` enum ABSENT** — `Attachment.kind` is a validated `String` (`"image"|"file"`).
2. **`ShellExecRequest` struct ABSENT** — shell args are positional on `Shell::exec`/`exec_with_progress`.
3. **`MemoryPort`, `SkillPort`, `ArtifactPort` ABSENT** — no traits or references in engine/android.
4. **Skills listing / memory index / 4 KiB skill-memory budgets ABSENT** in `context_build.rs`; only 8 files / 16 KiB per file / 64 KiB total context-file budgets exist; doc explicitly documents skills as unimplemented (context_build.rs:117-122).
5. **No doom-loop detector** exists; guards are max_steps, empty-stop 3, TTSR once-per-session/gap, retry caps, compaction anti-retrigger/cooldown/single-flight (documented in §4.6).
6. **Text-only `finish_reason=length` continuation ABSENT**: truncated responses only skip tool calls in `run_tool_batch`; a no-tool-call assistant reply with length finish completes the turn normally (§5.4).
7. `SessionMeta` is an android-store sidecar (`crates/aragent-android/src/store/meta.rs:26`), not an engine domain type; `SessionSnapshot`/`SessionHeader` are the engine open/fork/create shapes.
8. `SnapshotStore` is **landed** (not pending) — full implementation in `edit_core/hashline/snapshot.rs` and wired through `ToolContext`/engine config.
