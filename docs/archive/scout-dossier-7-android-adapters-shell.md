---
title: "Scout-7 dossier: Android adapters + pi-{shell,walker,sys,iso}"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "разведка закрыта; факты — в коде, решения — в unified-плане"
domain: android
---

# Scout7 Android adapters + pi-{shell,walker,sys,iso}
> Imported 2026-12-27 from `~/tmp/scout-dossiers/scout-7-android-adapters-and-shell.md` (read-only scout dossier).

Common: `CancelSignal=tokio::sync::watch::Receiver<bool>` (aragent-engine/src/ports.rs:34); `is_cancelled` :38, `wait_cancelled` :43 (sender-drop resolves :47).

## paths.rs ContainedRoot (no cache/timeout/cancel)
- `AbsPath{Reject,StripLeadingSlash}` :30; `Missing{Fail,Ok}` :41; `ContainError{Api(ApiError),NotFound,Io(io::Error)}` :53; `into_api_error(self)->ApiError` :64.
- `ContainedRoot{root:PathBuf,guest_mount:Option<String>}` :104, root canonicalized once at construction.
- `new(&Path)->io::Result<Self>` :110; `with_guest_mount(&Path,Option<&str>)` :117 (`validate_guest_mount` :77: absolute POSIX/no `//`/not-root/no `.`/`..` :81-98); `guest_mount()->Option<&str>` :123; `root()->&Path` :127.
- `lexical_relative(&str,AbsPath)->Result<PathBuf,ContainError>` :156 (guest remainder first :160, else abs rule :163-177); `relative(&str,AbsPath,Missing)` :196; `resolve_existing(&str,AbsPath)` :208; `resolve_sub(Option<&str>,AbsPath)` :214 (None/blank=root,Missing::Ok); `resolve_parent_create(&str)->Result<(PathBuf,String),ContainError>` :227 (per-level canonicalize+mkdir :242-263); `resolve_cwd(&str)` :273 (abs must be inside root/guest-mount :277-299). `pub(crate) set_dir_mode` :351 =unix 0o700 :355.

## workspace.rs AppPrivateWorkspace
- `TEMP_DIR_NAME=".aragent-tmp"` :27. Caps `MAX_READ_BYTES=WHOLE_FILE_READ_LIMIT` :21 (4MiB ports.rs:459), `FILE_MODE=0o600` :22, ancestors<=16 :32, external<=24 :33.
- `AppPrivateWorkspace{contained,user_context_dir:Option<PathBuf>,tmp_dir_path}` :43; `new(PathBuf)->Result<Self>` :56; `with_user_context_dir(PathBuf,Option<PathBuf>)` :60 (mkdir root+tmp 0o700 :61-67); `root()->&Path` :92; `resolve_cwd(&str)->Result<PathBuf>` :100.
- `impl Workspace` :444: `root`:445,`temp_dir`:449,`remove_file`:453,`read_text(&str,Option<i64>,Option<usize>)`:465,`read_ranges`:482,`read_whole`:495,`write_text`:507,`file_mode`:515,`write_text_with_mode(..,Option<u32>)`:527,`edit_text`:536,`external_context_files`:559. All `spawn_blocking` :454-568. **No CancelSignal in trait/impl** (ports.rs:470; `read_text_cancelled` default not overridden) — future-drop won't stop blocking task. Atomic-write cancel is internal `Arc<AtomicBool>(false)`+AbortGuard :809,:859-882, never externally set.

## file_search.rs WalkerFileSearch
- `WalkerFileSearch{contained}` :84; `new(PathBuf)->Result<Self>` :89 (`ContainedRoot::new`,no guest :90). Timeouts glob5s :80/grep30s :81/ast30s :82. Caps grep 2000files/4MiB/100m/20-per-file/32KiB-out/200ch/ctx20 :57-66; ast2000 :71; ast-edit200 :77; parse-err20 :69.
- `impl FileSearch` :841: `list_files(..,CancelSignal)`:842,`grep_text(&GrepRequest,CancelSignal)`:868,`ast_grep_text(&str,Option<&str>,usize,usize,CancelSignal)`:876,`ast_edit_preview(&[(String,String)],&[String],CancelSignal)`:894; cloned+`spawn_blocking` :851-906. `walk_entries(..,&CancelSignal,Instant)`:132 builds WalkRequest (Never-links/Full/Path/skip_git/skip_node_modules-unless-mentioned) :160-172 + `collect_with_heartbeat`:175 (cancel/deadline->cancelled/Timeout :185-188); polls :354,:404,:554,:739. **No `.cache()`** => walker cache off.
- **Host-path leaks:** (1) conditional `display_rel`:114-120 (`unwrap_or(absolute)`:117) returns **full host abs path** if strip fails -> glob:241/:271,grep:371,ast:821. (2) definite `grep_target`:936-937 `Path is not a directory: {base.display()}`, base=abs contained (:915). (3) definite `walk_entries`:193 `walk error at {path.display()}`; walker sets `InvalidData.path=self.absolute_path.clone()` (pi-walker lib.rs:2782) under abs base. (4) indirect `{error}` pi-ast/io :110,:570,:588,:755,:795 — content unverified.

## shell.rs PiShellAdapter
- `PiShellAdapter{Arc<pi_shell::Shell>,ContainedRoot,timeout_ms:u32,max_output_bytes,initialized:AtomicBool,python3_path:Option<PathBuf>}` :33. `new(PathBuf,u64,usize)->Result<Self>` :46: mkdir ws+tmp :47-51; session_env HOME=ws,TMPDIR=tmp :53-55 + forward host `PYTHONHOME|PYTHONPATH|LD_LIBRARY_PATH` :60-66; `Shell::new(Some(ShellOptions{session_env:Some,snapshot_path:None,minimizer:None}))` :68-72 (**minimizer off**); timeout clamp>=1 :73; `python3_path=resolve_python3()` once :80. `resolve_cwd(&str)` :86, `resolved_python()->Option<&Path>` :97.
- **python3** (`resolve_python3` pub(crate) :158, host env only :160-161): 1)`$PYTHONHOME/bin/python3` exec :142-147; 2)first exec `python3` in **absolute-only** PATH dirs (`python_search_dirs` :124-128 drops empty/relative; scan :149-155); exec=file+any 0o111 :102-118. None=>bare PATH fallback.
- State: 1 adapter=1 persistent pi-shell session (cd/exports/fns survive :24-32). `initialized` pins cwd: first/reset call `cwd=root` else inherit (:250-251,:286); reset false on drain/run err :296,:303 & cancelled :318; success `=!timed_out&&!session_reset` :328-330.
- `exec`:185->`exec_with_progress(command,cwd:Option<&str>,timeout:Option<Duration>,CancelSignal,Option<ShellProgressCallback>)`:209; `is_cancelled` precheck:217; cwd validated+subshell `command_in_cwd` `(cd -- 'dir' && (cmd\n))`:179 (session cwd preserved; literal `cd` in cmd still mutates it:229-231). Drain `flume::bounded(64)`:256, tail-capped+progress-fwd:258-267. Timeout None=default/Some(0)=MAX/ms>=1:269-275. Cancel `CancelToken::new(Some(ms))`:276 + watcher `wait_cancelled->abort(Signal)`:279-282. Cancelled=>**Ok**{cancelled:true,partial}:314-326.

## web_search.rs GatewayWebSearch
- `{base_url,api_key,client,ddg_client,ddg_base_url}` :41; `new(impl Into<String>,impl Into<String>)->Result<Self>` :50: strips `/v1` :53-57, loopback-only (localhost/IP) :77-85, root-path/no-creds-query-frag :63-88.
- P1 gateway `POST {base}/v1/search` :123 payload `{query,max_results,time_range?}` :135-141 Bearer :148-152 -> answer+`[i] title/url/snippet240` (`SNIPPET_MAX_CHARS` :36, `format_sources` :337, `map_and_format` pub(crate) :651). P2 fallback DuckDuckGo HTML `https://html.duckduckgo.com/html/` :37 keyless GET `q/df` :244-256 — only on 404/5xx :302-304 or Network :308-310; 401/403/408/429/timeout/cancel never fallback (:16-20,:210-235,:283-297).
- Clients once: gateway `tls::loopback_client_builder()` :99, DDG `tls::http_client_builder().no_proxy()` :105. `REQUEST_TIMEOUT=60s` :33 as reqwest timeout (:146,:256) **and** `tokio::time::timeout` raced `wait_cancelled` select (:162-172,:264-276). Resp<=4MiB :34, err-snippet<=500ch :35, key redacted (:127).

## router/tls.rs (pub(crate) only, no timeouts)
- `ensure_crypto_provider()` :20 (LazyLock :13 installs ring). `shared_rustls_config()->ClientConfig` :41 clones LazyLock :24-37: `webpki_roots::TLS_SERVER_ROOTS`, ring, safe versions, no client-auth, **ALPN http/1.1 only** :35 (name-constraints preserved :6-9). `http_client_builder()->ClientBuilder` :51 `use_preconfigured_tls` (strict verify,no JVM :8-9); `loopback_client_builder()` :60 +`no_proxy`+redirect-none. Timeouts=callers' (:56-58).

## router/sse.rs (pub(crate), no cancel/timeout inside)
- `MAX_SSE_LINE_BYTES=4MiB` :17/`MAX_SSE_ACCUMULATED_BYTES=4MiB` :20. `StreamChunk{content,reasoning,refusal,tool_call_deltas,usage,is_done,stop_reason,finish_reason,error_message,embedded_error}` :24-40; `ToolCallDelta{index,fallback_index,id,name,arguments_delta,arguments_object}` :44-61; `StopReason{Stop,Length,ToolUse,Error}` :65; `ChunkStream=Pin<Box<dyn Stream<Item=Result<StreamChunk>>+Send>>` :73.
- Re-export :79-81 `StreamAccumulator` (sse/accumulator.rs `push` :381/`finish` :502), `framing::{parse_completion_json,parse_sse_line,sse_stream}` (framing.rs:494/:483/:552; blank-line framing/multi-data/EOF-synth/[DONE] :539-551). Adjacent router.rs timeouts: connect10s :637,list30s :638,header30s :639,idle60s-per-poll :640(`guarded_body_stream` :659),grace2.5s :643,errbody2s :644; used :265.

## store/journal.rs JSONL + session_search suitability
- Line1 header `SessionHeader{type:"session.header",v=2,session_id,created_at,workspace,parent_session_id?,forked_from_seq?}` (engine domain.rs:389-400,validate :429); then 1 event/line `JournalEvent{seq,event_id,ts,kind(flatten,tag=type)}` (domain.rs:582-588,:545-579 kinds user/assistant/tool/turn.finished/session.renamed/session.compacted). Seq 1..=N enforced :855,:895.
- Caps header64KiB (store.rs:40),journal256MiB (store.rs:39),event-line32MiB:827. Writer pub(crate) `JsonlSessionWriter{file,_lock,next_seq,size,poisoned,meta_path,path,meta,blobs}`:184; `append(EventKind)`:271 mints seq/`unique_id("ev")`/`now_ms()`:276; typed-fast:292 or Value+CAS (attachment>=1024B blob.rs:19->`blob:<sha>`:24):287-290; truncate/reject:299-310; write+flush always,`sync_data` only TurnFinished|ContextCompacted:211,:336; rollback+poison:247-266. `ReadOnlyWriter`:796 rejects:802.
- Reader `read_journal(&Path,&str)->Result<ParsedJournal{header,events:Vec,recover_len,corrupt}>` :828/:817: 64KiB BufReader streaming lines :836 but **Vec-materializes all** :900. Torn final line->recover_len :871-908; blank/seq-gap/bad-mid->corrupt :867-898. Primitives `read_line_into` :53,`read_line_capped` :167,`read_header_bounded` :176.
- **Suitability:** good NDJSON substrate for streaming session_search (new O(1)-events iterator reusing capped-line+header logic, filter by kind/text per line, decide torn/corrupt). No search/index/iterator exists today. Caveats: >=1KiB attachments are CAS `blob:` markers (payload not in line); over-cap events truncated at write.

## bridge.rs Bridge
- `Bridge{runtime,host,approval,ask,events:Mutex<EventDrain>}` :663; `new(sessions_dir:String,workspace_dir:String,router_url:String,router_api_key:String)->Result<Self>` :672 builds JsonlSessionStore :683, WorkspaceManager :695, GatewayWebSearch+RouterModelGateway (same url/key) :707-710, AppHost :718-730, 2-thread runtime :732. `request(&str)->String` :754 (block_on execute+encode :766); `events()->EventBatch` :791; `set_foreground(bool)` :799; `shutdown()` :804 (close queue, block_on host.shutdown :817). Sync/no cancel-timeout params.
- Queue `EVENT_CHANNEL_CAP=1024` :30, `CONTROL_EVENT_RESERVE=64` :40 (ordinary<=960 :43; control=Approval/Ask/TurnFinished :47), nonblocking `try_push` :90, Full drops counted :146/:177 -> ephemeral `bridge.overflow` marker :188/:295. Batch `MAX_EVENT_BATCH_PARCEL_BYTES=512KiB` :201 (parcel_cost=utf16*2+4 :216); `EventBatch{events:Vec<String>,has_more:bool}` :223.

## pi-shell (`crates/pi-shell`) — shellMinimizer
- Cargo deps pi-builtins(no-default)/pi-sys/brush-core+parser/clap/os_pipe/parking_lot/regex/serde/tokio/toml/xxhash/flume/jiff :15-32; features default`[minimizer,base,utils]`, `android-shell=[pi-builtins/android-shell]` :52-59. **No pi-agent/aragent dep** (doc-only minimizer.rs:13,19).
- Lib mods cancel/minimizer/policy/process/shell/state:10-15; re-exports Shell/ShellOptions/ShellRunOptions/ShellRunResult/MinimizerResult/execute_shell(_streams):25-28,ShellStateSnapshot:29. API `Shell::new(Option<ShellOptions>)` shell.rs:251,`run(ShellRunOptions,Option<Sender<String>>,CancelToken)`:274,`try_run`:300,`abort`:344; `ShellOptions{session_env,snapshot_path,minimizer}`:149; `ShellRunOptions{command,cwd,env,timeout_ms}`:167; `ShellRunResult{exit_code,cancelled,timed_out,session_reset,minimized,working_dir}`:189; `ShellStateSnapshot{cwd,env}` state.rs:18 (`snapshot_state`:62); `CancelToken::new(Option<u32>)` cancel.rs:92.
- Used by android: Shell/Options/RunOptions+CancelToken (shell.rs:17,68), `process::{KILL_SIGNAL,TERM_SIGNAL,kill_process_group}` (eval_kernel/kernel.rs:19,694; re-export pi-shell process.rs:1659), `policy::{BashPolicy,PolicyDecision}` (policy.rs:5). **Minimizer NOT used** (`minimizer:None` shell.rs:71).
- Reuse shellMinimizer: `minimizer::apply(&str,&str,i32,&MinimizerConfig)` minimizer.rs:252+`Config/Options`:127+`ShellRunResult.minimized`:203 — but Android `default-features=false,features=[android-shell]` (Cargo:21) => `minimizer` **off** => stub passthrough `"disabled"` (minimizer.rs:89-124). Enable=feature+`Some(MinimizerOptions)` (links detect/engine/filters/pipeline/plan:21-32). `primitives` always compiled:15-19.

## pi-walker — find backend
- Cargo dashmap/globset/ignore/parking_lot/rayon :13-17. No pi-agent/aragent dep. Android: `pi-walker.workspace=true` (Cargo:22), imports file_search.rs:51-54.
- API lib.rs: `WalkOptions{...cache}`:546 (default cache=false:577,:593),`WalkRequest::new`:613, builders:652-725,`collect`:768/`collect_with_heartbeat`:773/`collect_file_candidates`:863/`stream`:886/`for_each_file_candidate_parallel`:1068/`execute_candidates`:1215; `CompiledWalkGlob::new`:166; `InvalidData{path,message}`:2164.
- Cache cache.rs: global DashMap; TTL env `FS_SCAN_CACHE_TTL_MS`=1000 :28-29 (`cache_ttl_ms`:80), empty-recheck200ms:30-31, max16:32-33, workers4 `PI_WALK_WORKERS`:34-36; `invalidate_path`:330/`invalidate_all`:364. Opt-in per-request; **file_search doesn't enable it**.

## pi-sys (leaf, transitive only)
- Cargo tokio+libc(unix) only; `//! Leaf crate...no internal pi-* deps` lib.rs:1-4. **Not a direct aragent-android dep** (Cargo:14-37 has pi-shell/pi-walker/pi-ast/engine only); reaches android via pi-shell.
- Reusable: `env::{AGENT_ENV_ALLOWLIST,EnvProfile,is_inherited_env,platform_env,utf8_env_vars}` lib.rs:11 (env.rs:24,:43,:63,:83); `process::{KILL_SIGNAL,TERM_SIGNAL,kill_process_group,configure_new_process_group_*,drain_pipes_bounded}` lib.rs:12-16 (process.rs:7,10,37,415); `dir::{EntryId,OwnedDir}` lib.rs:10 (`open_root`dir.rs:94,`open_create_new`:219,`unlink_file_if_id`:290).

## pi-iso (workspace-only, not linked on Android)
- Cargo async-trait/pi-vcs/similar/tokio/xxhash :13-17. **No android dep/use** (absent aragent Cargo:14-37, no imports). No pi-agent/aragent dep.
- API lib.rs: `BackendKind{Apfs,Btrfs,Zfs,LinuxReflink,Overlayfs,WindowsBlockClone,Projfs,Rcopy}`:49 (`native()`:109); `trait IsolationBackend{kind,probe,start,stop,diff}`:327; `default_backend()`:355/`backend()`:368/`resolve()->Resolution`:440/`auto_order()`:391; `symlink_escapes()->bool` pub:265; `Diff/plain_diff_blocking`:41.
- Android: `target_os=android` hits no macos/linux/windows cfg => `native()/auto_order()=[Rcopy]` (:122-143,:391-408), git-worktree-or-copy (doc:10-11); Overlayfs stubs unavailable off-Linux (overlayfs.rs:44,56). Today isolation=ContainedRoot checks only, no mount/ns.

## fastproot / gaps
- **fastproot absent:** grep `proot|fastproot|bwrap` over crates/*.{rs,toml} hits only a doc comment listing it as a non-dependency (aragent-engine/src/hooks.rs:23). No implementation to reuse; pi-iso Rcopy is the nearest copy-isolation.
- shellMinimizer=exists-but-stubbed-off on Android (above); find=WalkerFileSearch/pi-walker already; isolation=pi-iso unlinked+Rcopy-only on Android.
- Coupling summary: aragent-android -> engine,pi-shell(no-default+android-shell),pi-walker,pi-ast(android-grammars) (Cargo:20-27); pi-shell->pi-builtins+pi-sys+brush; pi-walker/pi-sys leaf-ish; pi-iso->pi-vcs. Legacy pi-agent refs are comments only (tls.rs:3,file_search.rs:5).
- Pass2 resolved: walker leak definite (pi-walker:2782), overlayfs-Android stub (above), walker cache-default=false:593. Still unverified: pi-ast `{error}` path content (file_search:570,:588,:755,:795).
