//! Android [`GitPort`] adapter over `pi-vcs`.
//!
//! All repository work stays on the donor `Repo` facade (`pi-vcs`), with
//! `Repo::as_git()` used only for the public `GitRepo` reads the facade does
//! not wrap yet (`head`, `show_blob`, `rev_list_touching`). Operations are
//! synchronous gix work, so every port call runs on `spawn_blocking` (the
//! `workspace.rs` precedent) rather than stalling the Tokio runtime.
//!
//! Error strings are deliberately fixed and path-free: [`ApiError`] messages
//! are model-visible, and a host checkout path must never cross that seam.
//! Repository metadata from [`GitPort::repo_info`] carries paths as required
//! by its contract; consumers (`git` tool) render only relative/guest fields.

use std::{
	collections::BTreeSet,
	path::{Component, Path, PathBuf},
	sync::{Arc, Mutex, OnceLock},
};

use aragent_engine::{
	ApiError, AppConfig, CheckpointPreview, CheckpointRef, ErrorCode, GitCommit, GitDiffRequest,
	GitFileScope, GitLogRequest, GitPort, HeadState, RepoInfo, RepoStatus, Result,
};
use async_trait::async_trait;
use pi_vcs::{
	DiffOptions, Error as VcsError, HeadState as VcsHeadState, Repo,
	git::{ShadowLimits, ShadowRepo},
};

/// WP-4 provisioning installs the pinned binary path under this variable;
/// `PI_GIT_BIN` remains the canonical pi-vcs variable and takes precedence.
const ARAGENT_GIT_BIN_ENV: &str = "ARAGENT_GIT_BIN";

/// Hard cap for one `read_blob` (mirrors the workspace whole-file read cap);
/// larger blobs fail instead of silently truncating raw bytes.
const MAX_BLOB_BYTES: usize = 4 * 1024 * 1024;

/// Upper bound for `find`'s `recent:<N>` scope.
const MAX_RECENT_SCOPE_COMMITS: usize = 100;

/// Retention cap used when the host did not pass a configured value.
const DEFAULT_MAX_TURNS_PER_SESSION: usize = 50;

/// Build shadow capture limits from the effective configuration.
#[must_use]
pub fn shadow_limits_from_config(config: &AppConfig) -> ShadowLimits {
	ShadowLimits {
		max_file_mb: config.checkpoints_max_file_mb,
		excludes: config.checkpoints_excludes.clone(),
		..ShadowLimits::default()
	}
}

struct Inner {
	root:                  PathBuf,
	/// Explicit pin passed to pi-vcs when `ARAGENT_GIT_BIN` is configured and
	/// `PI_GIT_BIN` is not (pi-vcs resolves `PI_GIT_BIN` itself).
	git_bin:               Option<PathBuf>,
	/// Release the retained gitoxide handle after each operation. Default
	/// `true` (bounded memory between calls); disabling keeps it warm.
	release_gix_after_op:  bool,
	/// Discovered repository, cached once found. A miss is re-probed on each
	/// call so a later `git init` in the workspace is picked up. The
	/// pi-vcs discovery handle stays cached, but `run_blocking` releases
	/// its retained gitoxide handle after every operation:
	/// between operations this port retains only discovery paths, and
	/// pack indexes/config snapshots are reopened on demand.
	repo:                  OnceLock<Repo>,
	/// Serializes every repository operation for
	/// this workspace root. Concurrent tool calls share one port (and
	/// one gix/CLI process pool), so without it parallel checkpoints,
	/// restores and status reads raced each other — including on
	/// `index.lock`, which only one git process may hold. Held only
	/// inside `spawn_blocking` tasks, never across an await point.
	/// Read-only CLI calls already pass `--no-optional-locks` in
	/// pi-vcs (`cli.rs`), so the mutex is the missing half.
	op_lock:               Arc<Mutex<()>>,
	/// App-data base dir for the private shadow checkpoint store
	/// (`<dir>/checkpoints/<workspace_hash>/`). `None` keeps checkpoint
	/// operations unavailable instead of touching the user's `.git`.
	shadow_dir:            Option<PathBuf>,
	/// Capture limits wired from `[checkpoints]` config.
	shadow_limits:         ShadowLimits,
	/// Shadow ref retention cap (`[checkpoints].max_turns_per_session`).
	max_turns_per_session: usize,
}

/// [`GitPort`] rooted at one workspace directory. Cheap to clone: clones
/// share the lazy repository detection and resolved git binary.
#[derive(Clone)]
pub struct AndroidGitPort {
	inner: Arc<Inner>,
}

impl AndroidGitPort {
	/// Explicit `tools.git_bin` from the effective config (host
	/// layer only; project files cannot set it). Falls back to env
	/// resolution (`PI_GIT_BIN` / `ARAGENT_GIT_BIN`) when unset.
	#[must_use]
	pub fn new_with_git_bin(root: PathBuf, git_bin: Option<PathBuf>) -> Self {
		let mut port = Self::new(root);
		if let Some(bin) = git_bin
			&& let Some(inner) = Arc::get_mut(&mut port.inner)
		{
			inner.git_bin = Some(bin);
		}
		port
	}

	pub fn new(root: PathBuf) -> Self {
		Self {
			inner: Arc::new(Inner {
				root,
				git_bin: configured_git_bin(),
				release_gix_after_op: true,
				repo: OnceLock::new(),
				op_lock: Arc::new(Mutex::new(())),
				shadow_dir: None,
				shadow_limits: ShadowLimits::default(),
				max_turns_per_session: DEFAULT_MAX_TURNS_PER_SESSION,
			}),
		}
	}

	/// Builder: toggle releasing the retained gitoxide handle after each
	/// operation (default `true`).
	#[must_use]
	pub fn with_release_gix_after_op(self, release_gix_after_op: bool) -> Self {
		self.with_inner_mut(|inner| inner.release_gix_after_op = release_gix_after_op)
	}

	/// Builder: point checkpoint operations at the app-data base dir
	/// (`<dir>/checkpoints/<workspace_hash>/`). Checkpoints are
	/// unavailable until this is set, so the user's `.git` is never
	/// mutated.
	#[must_use]
	pub fn with_shadow_dir(self, app_data_dir: PathBuf) -> Self {
		self.with_inner_mut(|inner| inner.shadow_dir = Some(app_data_dir))
	}

	/// Builder: capture limits for the shadow checkpoint store.
	#[must_use]
	pub fn with_shadow_limits(self, limits: ShadowLimits) -> Self {
		self.with_inner_mut(|inner| inner.shadow_limits = limits)
	}

	/// Builder: retention cap for per-session shadow checkpoints.
	#[must_use]
	pub fn with_max_turns_per_session(self, max_turns_per_session: usize) -> Self {
		self.with_inner_mut(|inner| {
			inner.max_turns_per_session = max_turns_per_session.max(1);
		})
	}

	fn with_inner_mut(mut self, update: impl FnOnce(&mut Inner)) -> Self {
		if let Some(inner) = Arc::get_mut(&mut self.inner) {
			update(inner);
			return self;
		}
		// Rebuild the shared inner while keeping the operation lock:
		// clones made before this builder call must keep serializing
		// against the same lock.
		let mut inner = Inner {
			root:                  self.inner.root.clone(),
			git_bin:               self.inner.git_bin.clone(),
			release_gix_after_op:  self.inner.release_gix_after_op,
			repo:                  OnceLock::new(),
			op_lock:               Arc::clone(&self.inner.op_lock),
			shadow_dir:            self.inner.shadow_dir.clone(),
			shadow_limits:         self.inner.shadow_limits.clone(),
			max_turns_per_session: self.inner.max_turns_per_session,
		};
		update(&mut inner);
		self.inner = Arc::new(inner);
		self
	}

	fn shadow_repo(&self) -> Result<Option<ShadowRepo>> {
		let Some(app_data_dir) = &self.inner.shadow_dir else {
			return Ok(None);
		};
		ShadowRepo::open_or_init(app_data_dir, &self.inner.root)
			.map(Some)
			.map_err(map_vcs_error)
	}

	fn checkpoints_unavailable<T>() -> Result<T> {
		Err(ApiError::new(ErrorCode::Unavailable, "git checkpoints are unavailable in this host"))
	}

	/// Serializes one repository operation. Callers are the
	/// synchronous `*_sync` bodies running on `spawn_blocking`, so a
	/// plain mutex never blocks a Tokio worker. Poison is recovered:
	/// a panicked operation must not wedge the port forever.
	fn with_op_lock<T>(&self, op: impl FnOnce() -> Result<T>) -> Result<T> {
		let _guard = self
			.inner
			.op_lock
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		op()
	}

	fn find_repo(&self) -> Result<Option<Repo>> {
		if let Some(repo) = self.inner.repo.get() {
			return Ok(Some(repo.clone()));
		}
		let detected = pi_vcs::detect_with_git_bin(&self.inner.root, self.inner.git_bin.clone())
			.map_err(map_vcs_error)?;
		let Some(repo) = detected else {
			return Ok(None);
		};
		Ok(Some(self.inner.repo.get_or_init(|| repo).clone()))
	}

	fn require_repo(&self) -> Result<Repo> {
		self
			.find_repo()?
			.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "not a git repository"))
	}

	async fn run_blocking<T, F>(&self, task: F) -> Result<T>
	where
		T: Send + 'static,
		F: FnOnce(AndroidGitPort) -> Result<T> + Send + 'static,
	{
		let port = self.clone();
		// The per-repo lock is taken inside the blocking task so
		// every GitPort call funnels through it exactly once. Still
		// under that lock (so no same-port operation can be
		// mid-flight), release the retained gitoxide handle after the
		// operation; the next call reopens transparently.
		tokio::task::spawn_blocking(move || {
			port.with_op_lock(|| {
				let result = task(port.clone());
				if port.inner.release_gix_after_op
					&& let Some(repo) = port.inner.repo.get()
				{
					repo.release_gix_handle();
				}
				result
			})
		})
		.await
		.map_err(|_| ApiError::internal("git worker task failed"))?
	}

	fn repo_info_sync(&self) -> Result<Option<RepoInfo>> {
		let Some(repo) = self.find_repo()? else {
			return Ok(None);
		};
		let git = repo.as_git();
		let info = git.info();
		let head_state = map_head_state(git.head().map_err(map_vcs_error)?);
		Ok(Some(RepoInfo {
			root: info.repo_root.clone(),
			git_entry_path: info.git_entry_path.clone(),
			git_dir: info.git_dir.clone(),
			common_dir: info.common_dir.clone(),
			head_path: info.head_path.clone(),
			head_state,
			is_reftable: info.is_reftable,
		}))
	}

	fn status_sync(&self) -> Result<RepoStatus> {
		let repo = self.require_repo()?;
		status_for_repo(&repo)
	}

	fn diff_sync(&self, request: &GitDiffRequest) -> Result<String> {
		let repo = self.require_repo()?;
		if request.head.is_some() && request.base.is_none() {
			return Err(ApiError::invalid_request("git diff head requires base"));
		}
		if request.staged && (request.base.is_some() || request.head.is_some()) {
			return Err(ApiError::invalid_request(
				"git diff staged cannot be combined with base or head",
			));
		}
		if let Some(base) = request.base.as_deref() {
			validate_rev(base)?;
		}
		if let Some(head) = request.head.as_deref() {
			validate_rev(head)?;
		}
		for path in &request.paths {
			validate_repo_path(path)?;
		}
		let options = DiffOptions {
			cached:           request.staged,
			base:             request.base.clone(),
			head:             request.head.clone(),
			files:            request.paths.clone(),
			context:          request.context,
			binary:           false,
			max_output_bytes: request.max_output_bytes,
		};
		repo.diff_text(&options).map_err(map_vcs_error)
	}

	fn log_sync(&self, request: &GitLogRequest) -> Result<Vec<GitCommit>> {
		let repo = self.require_repo()?;
		if let Some(path) = request.path.as_deref() {
			validate_repo_path(path)?;
		}
		if repo.head_id().map_err(map_vcs_error)?.is_none() || request.limit == 0 {
			return Ok(Vec::new());
		}
		let shas = match request.path.as_deref() {
			Some(path) => repo
				.as_git()
				.rev_list_touching("HEAD", path, request.limit)
				.map_err(map_vcs_error)?,
			None => repo
				.log_onelines(request.limit)
				.map_err(map_vcs_error)?
				.into_iter()
				.filter_map(|line| line.split_whitespace().next().map(str::to_owned))
				.collect(),
		};
		let mut commits = Vec::with_capacity(shas.len());
		for sha in shas {
			let details = repo.commit_details(&sha).map_err(map_vcs_error)?;
			commits.push(GitCommit {
				sha:          details.sha,
				parents:      details.parents,
				author_name:  details.author.name,
				author_email: details.author.email,
				message:      details.message,
			});
		}
		Ok(commits)
	}

	fn read_blob_sync(&self, rev: &str, path: &str) -> Result<Vec<u8>> {
		let repo = self.require_repo()?;
		validate_rev(rev)?;
		validate_repo_path(path)?;
		let spec = format!("{rev}:{path}");
		let shown = repo
			.as_git()
			.show_blob(&spec, Some(MAX_BLOB_BYTES))
			.map_err(map_vcs_error)?;
		if shown.truncated {
			return Err(ApiError::invalid_request("git blob exceeds maximum readable size"));
		}
		Ok(shown.bytes)
	}

	fn tracked_and_changed_files_sync(&self) -> Result<Vec<String>> {
		let repo = self.require_repo()?;
		let status = status_for_repo(&repo)?;
		let mut files: BTreeSet<String> = repo
			.ls_files(false, false)
			.map_err(map_vcs_error)?
			.into_iter()
			.collect();
		files.extend(status.staged_files);
		files.extend(status.unstaged_files);
		files.extend(status.untracked_files);
		Ok(files.into_iter().collect())
	}

	fn files_for_scope_sync(&self, scope: &GitFileScope) -> Result<Vec<String>> {
		let repo = self.require_repo()?;
		let mut files: BTreeSet<String> = BTreeSet::new();
		match scope {
			GitFileScope::Tracked => {
				files.extend(repo.ls_files(false, false).map_err(map_vcs_error)?);
			},
			GitFileScope::Changed => {
				let status = status_for_repo(&repo)?;
				files.extend(status.staged_files);
				files.extend(status.unstaged_files);
				files.extend(status.untracked_files);
			},
			GitFileScope::Staged => {
				files.extend(
					repo
						.changed_files(&DiffOptions { cached: true, ..DiffOptions::default() })
						.map_err(map_vcs_error)?,
				);
			},
			GitFileScope::Diff { rev } => {
				validate_rev(rev)?;
				files.extend(
					repo
						.changed_files(&DiffOptions { base: Some(rev.clone()), ..DiffOptions::default() })
						.map_err(map_vcs_error)?,
				);
			},
			GitFileScope::Recent { count } => {
				let count = (*count).clamp(1, MAX_RECENT_SCOPE_COMMITS);
				if repo.head_id().map_err(map_vcs_error)?.is_none() {
					return Ok(Vec::new());
				}
				for line in repo.log_onelines(count).map_err(map_vcs_error)? {
					let Some(sha) = line.split_whitespace().next() else {
						continue;
					};
					let details = repo.commit_details(sha).map_err(map_vcs_error)?;
					match details.parents.first() {
						Some(parent) => {
							files.extend(
								repo
									.changed_files(&DiffOptions {
										base: Some(parent.clone()),
										head: Some(details.sha.clone()),
										..DiffOptions::default()
									})
									.map_err(map_vcs_error)?,
							);
						},
						None => {
							files.extend(
								repo
									.as_git()
									.ls_tree(&details.sha, &[])
									.map_err(map_vcs_error)?,
							);
						},
					}
				}
			},
		}
		Ok(files.into_iter().collect())
	}

	fn create_checkpoint_sync(&self, checkpoint: &CheckpointRef) -> Result<()> {
		let Some(shadow) = self.shadow_repo()? else {
			return Self::checkpoints_unavailable();
		};
		shadow
			.capture_with_limits(
				&checkpoint.session_id,
				checkpoint.turn_seq,
				&self.inner.shadow_limits,
			)
			.map_err(map_vcs_error)?;
		let keep = self.inner.max_turns_per_session;
		// Gate on the session's actual ref count (turn_seq is a
		// journal seq crossing the threshold within a few turns):
		// pruning is a full mark-and-sweep and must not run inline
		// on turns where no ref would be removed.
		if shadow
			.session_checkpoint_count(&checkpoint.session_id)
			.is_ok_and(|count| count > keep)
			&& let Err(error) = shadow.shadow_prune(keep)
		{
			tracing::warn!(ev = "git.shadow_prune_failed", error = %error);
		}
		Ok(())
	}

	fn restore_checkpoint_sync(&self, checkpoint: &CheckpointRef) -> Result<()> {
		let Some(shadow) = self.shadow_repo()? else {
			return Self::checkpoints_unavailable();
		};
		shadow
			.restore_diff_scoped_with_limits(&checkpoint.ref_name(), &self.inner.shadow_limits)
			.map(|_| ())
			.map_err(map_vcs_error)
	}

	fn checkpoint_preview_sync(&self, checkpoint: &CheckpointRef) -> Result<CheckpointPreview> {
		let Some(shadow) = self.shadow_repo()? else {
			return Self::checkpoints_unavailable();
		};
		let preview = shadow
			.shadow_diff_preview_worktree_full(&checkpoint.ref_name(), &self.inner.shadow_limits)
			.map_err(map_vcs_error)?;
		Ok(CheckpointPreview {
			diff:                 preview.diff.diff,
			truncated:            preview.diff.truncated,
			skipped_nested_repos: preview.skipped_nested_repos,
		})
	}

	/// Remove this session's shadow checkpoint and rollback refs, then run
	/// the mark-and-sweep prune hook. The user's `.git` is never touched.
	fn delete_session_checkpoints_sync(&self, session_id: &str) -> Result<()> {
		let Some(shadow) = self.shadow_repo()? else {
			return Ok(());
		};
		shadow
			.delete_session_refs(session_id)
			.map_err(map_vcs_error)?;
		if let Err(error) = shadow.shadow_prune_forced(self.inner.max_turns_per_session) {
			tracing::warn!(ev = "git.shadow_prune_failed", error = %error);
		}
		Ok(())
	}

	fn write_tree_sync(&self, _session_id: &str) -> Result<String> {
		let repo = self.require_repo()?;
		// Worktree-aware snapshot: index-only write_tree misses
		// unstaged bash mutations, which would false-trip the
		// cross-turn loop guard on edit loops.
		let tree_oid = repo
			.as_git()
			.capture_worktree_tree_oid()
			.map_err(map_vcs_error)?;
		// `capture_worktree_tree_oid` covers the tracked path set only,
		// so untracked files written by bash would leave the snapshot
		// unchanged. Supplement the OID with a stable hash of sorted
		// non-ignored untracked `(path, size, mtime_ns)` entries. Only
		// this comparison token changes; pi-vcs checkpoint refs keep
		// their existing tree format untouched.
		let untracked = repo.ls_files(true, true).map_err(map_vcs_error)?;
		if untracked.is_empty() {
			return Ok(tree_oid);
		}
		let hash = untracked_tree_hash(repo.root(), &untracked);
		Ok(format!("{tree_oid}:{hash}"))
	}
}

/// Stable FNV-1a digest over sorted non-ignored untracked entries
/// `(path, size, mtime_ns)`. Missing metadata degrades to zeros so a
/// concurrent delete cannot fail the cross-turn snapshot.
fn untracked_tree_hash(root: &Path, untracked_paths: &[String]) -> String {
	let mut entries: Vec<(String, u64, u128)> = untracked_paths
		.iter()
		.map(|path| {
			let metadata = std::fs::symlink_metadata(root.join(path)).ok();
			let size = metadata.as_ref().map_or(0, std::fs::Metadata::len);
			let mtime_ns = metadata
				.and_then(|metadata| metadata.modified().ok())
				.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
				.map_or(0, |duration| duration.as_nanos());
			(path.clone(), size, mtime_ns)
		})
		.collect();
	entries.sort_unstable();
	entries.dedup();
	let mut hash = 0xcbf29ce484222325_u64;
	for (path, size, mtime_ns) in entries {
		for byte in path.as_bytes() {
			hash ^= u64::from(*byte);
			hash = hash.wrapping_mul(0x100000001b3);
		}
		for byte in size.to_le_bytes().into_iter().chain(mtime_ns.to_le_bytes()) {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(0x100000001b3);
		}
		// FNV byte separator (0x00): fold the prime once more.
		hash = hash.wrapping_mul(0x100000001b3);
	}
	format!("{hash:016x}")
}

#[async_trait]
impl GitPort for AndroidGitPort {
	async fn repo_info(&self) -> Result<Option<RepoInfo>> {
		self.run_blocking(|port| port.repo_info_sync()).await
	}

	async fn status(&self) -> Result<RepoStatus> {
		self.run_blocking(|port| port.status_sync()).await
	}

	async fn diff(&self, request: &GitDiffRequest) -> Result<String> {
		let request = request.clone();
		self
			.run_blocking(move |port| port.diff_sync(&request))
			.await
	}

	async fn log(&self, request: &GitLogRequest) -> Result<Vec<GitCommit>> {
		let request = request.clone();
		self.run_blocking(move |port| port.log_sync(&request)).await
	}

	async fn read_blob(&self, rev: &str, path: &str) -> Result<Vec<u8>> {
		let rev = rev.to_owned();
		let path = path.to_owned();
		self
			.run_blocking(move |port| port.read_blob_sync(&rev, &path))
			.await
	}

	async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
		self
			.run_blocking(|port| port.tracked_and_changed_files_sync())
			.await
	}

	async fn files_for_scope(&self, scope: &GitFileScope) -> Result<Vec<String>> {
		let scope = scope.clone();
		self
			.run_blocking(move |port| port.files_for_scope_sync(&scope))
			.await
	}

	async fn create_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		let checkpoint = checkpoint.clone();
		self
			.run_blocking(move |port| port.create_checkpoint_sync(&checkpoint))
			.await
	}

	async fn restore_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		let checkpoint = checkpoint.clone();
		self
			.run_blocking(move |port| port.restore_checkpoint_sync(&checkpoint))
			.await
	}

	async fn checkpoint_preview(&self, checkpoint: &CheckpointRef) -> Result<CheckpointPreview> {
		let checkpoint = checkpoint.clone();
		self
			.run_blocking(move |port| port.checkpoint_preview_sync(&checkpoint))
			.await
	}

	async fn write_tree(&self, session_id: &str) -> Result<String> {
		let session_id = session_id.to_owned();
		self
			.run_blocking(move |port| port.write_tree_sync(&session_id))
			.await
	}

	async fn dispose_session(&self, session_id: &str) {
		let session_id = session_id.to_owned();
		// Session delete is best-effort for shadow checkpoint hygiene:
		// refs disappear with the journal and never fail the delete.
		if let Err(error) = self
			.run_blocking(move |port| port.delete_session_checkpoints_sync(&session_id))
			.await
		{
			tracing::warn!(ev = "git.checkpoint_cleanup_failed", error = %error);
		}
	}
}

fn status_for_repo(repo: &Repo) -> Result<RepoStatus> {
	let staged_files = repo
		.changed_files(&DiffOptions { cached: true, ..DiffOptions::default() })
		.map_err(map_vcs_error)?;
	let unstaged_files = repo
		.changed_files(&DiffOptions::default())
		.map_err(map_vcs_error)?;
	let untracked_files = repo.ls_files(true, true).map_err(map_vcs_error)?;
	Ok(RepoStatus {
		staged: u32::try_from(staged_files.len()).unwrap_or(u32::MAX),
		unstaged: u32::try_from(unstaged_files.len()).unwrap_or(u32::MAX),
		untracked: u32::try_from(untracked_files.len()).unwrap_or(u32::MAX),
		staged_files,
		unstaged_files,
		untracked_files,
	})
}

fn map_head_state(state: VcsHeadState) -> HeadState {
	match state {
		VcsHeadState::Ref { ref_name, branch, commit } => HeadState::Ref { ref_name, branch, commit },
		VcsHeadState::Detached { commit } => HeadState::Detached { commit },
	}
}

fn configured_git_bin() -> Option<PathBuf> {
	let pi_pinned =
		std::env::var_os(pi_vcs::git::GIT_BIN_ENV).is_some_and(|value| !value.is_empty());
	if pi_pinned {
		// PI_GIT_BIN is the canonical pi-vcs pin; leave validation and
		// resolution to pi-vcs instead of shadowing it here.
		return None;
	}
	std::env::var_os(ARAGENT_GIT_BIN_ENV)
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
}

fn validate_rev(rev: &str) -> Result<()> {
	let invalid = rev.is_empty()
		|| rev.starts_with('-')
		|| rev.contains('\0')
		|| rev.contains(':')
		|| rev.contains("..")
		|| rev.chars().any(char::is_whitespace);
	if invalid {
		return Err(ApiError::invalid_request("invalid git revision"));
	}
	Ok(())
}

fn validate_repo_path(path: &str) -> Result<()> {
	let parsed = Path::new(path);
	let invalid = path.is_empty()
		|| path.contains('\0')
		|| path.starts_with('-')
		|| parsed.is_absolute()
		|| !parsed
			.components()
			.all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
	if invalid {
		return Err(ApiError::invalid_request("invalid repository path"));
	}
	Ok(())
}

/// Map a `pi-vcs` failure to a typed, path-free engine error: `ApiError`
/// messages are model-visible and pi-vcs diagnostics can embed host paths.
fn map_vcs_error(error: VcsError) -> ApiError {
	match error {
		VcsError::NotARepository { .. } => ApiError::new(ErrorCode::NotFound, "not a git repository"),
		VcsError::RefNotFound { .. } => ApiError::new(ErrorCode::NotFound, "git reference not found"),
		VcsError::ObjectNotFound { .. } => ApiError::new(ErrorCode::NotFound, "git object not found"),
		VcsError::EmptyCherryPick { .. } => {
			ApiError::new(ErrorCode::Conflict, "git cherry-pick produced an empty commit")
		},
		VcsError::Conflict { .. } => ApiError::new(ErrorCode::Conflict, "git merge conflict"),
		VcsError::PatchFailed { .. } => {
			ApiError::new(ErrorCode::InvalidRequest, "git patch does not apply")
		},
		VcsError::Cli { .. } | VcsError::CliTimeout { .. } => {
			ApiError::new(ErrorCode::CommandFailed, "git command failed")
		},
		VcsError::Io(_) => ApiError::internal("git filesystem error"),
		VcsError::Backend { context, .. } => {
			ApiError::internal(format!("git operation failed ({context})"))
		},
		VcsError::Unsupported { .. } => ApiError::new(
			ErrorCode::UnsupportedCapability,
			"git operation is unsupported in this repository",
		),
		VcsError::Unavailable { .. } => {
			ApiError::new(ErrorCode::Unavailable, "git is unavailable in this host")
		},
		VcsError::Canceled => ApiError::cancelled(),
	}
}

#[cfg(test)]
mod tests {
	use std::{fs, process::Command, time::SystemTime};

	use aragent_engine::unique_id;

	use super::*;

	fn temp_root() -> PathBuf {
		let root = std::env::temp_dir().join(format!("aragent-git-{}", unique_id("t")));
		fs::create_dir_all(&root).expect("temp root");
		root
	}

	fn shadow_port(root: &Path, app_data: &Path) -> AndroidGitPort {
		AndroidGitPort::new(root.to_path_buf()).with_shadow_dir(app_data.to_path_buf())
	}

	fn init_git_repo(root: &Path) {
		let status = Command::new("git")
			.current_dir(root)
			.args(["init", "-q"])
			.status()
			.expect("run git init");
		assert!(status.success(), "git init failed");
		let status = Command::new("git")
			.current_dir(root)
			.args(["add", "-A"])
			.status()
			.expect("run git add");
		assert!(status.success(), "git add failed");
	}

	fn snapshot_tree(root: &Path) -> Vec<(String, Vec<u8>, SystemTime)> {
		fn visit(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>, SystemTime)>) {
			let mut entries: Vec<_> = fs::read_dir(dir).expect("read dir").flatten().collect();
			entries.sort_by_key(std::fs::DirEntry::file_name);
			for entry in entries {
				let path = entry.path();
				let meta = fs::symlink_metadata(&path).expect("metadata");
				if meta.file_type().is_dir() {
					visit(root, &path, out);
				} else if meta.file_type().is_file() {
					let relative = path
						.strip_prefix(root)
						.expect("relative")
						.to_string_lossy()
						.into_owned();
					out.push((
						relative,
						fs::read(&path).expect("read"),
						meta.modified().expect("mtime"),
					));
				}
			}
		}
		let mut out = Vec::new();
		visit(root, root, &mut out);
		out
	}

	fn shadow_store_dir(app_data: &Path) -> PathBuf {
		fs::read_dir(app_data.join("checkpoints"))
			.expect("checkpoints dir")
			.flatten()
			.map(|entry| entry.path())
			.find(|path| path.join("meta.json").is_file())
			.expect("shadow store")
	}

	#[tokio::test]
	async fn outside_repository_info_is_none_and_other_ops_are_typed_errors() {
		let root = temp_root();
		let port = AndroidGitPort::new(root.clone());
		assert_eq!(port.repo_info().await.expect("repo info"), None);
		let error = port.status().await.expect_err("status outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert_eq!(error.message, "not a git repository");
		assert!(
			!error.message.contains(root.to_string_lossy().as_ref()),
			"model-visible error must not carry host paths"
		);
		let checkpoint = CheckpointRef::new("s-1", 1);
		let error = port
			.create_checkpoint(&checkpoint)
			.await
			.expect_err("checkpoint without shadow store");
		assert_eq!(error.code, ErrorCode::Unavailable);
		let error = port
			.restore_checkpoint(&checkpoint)
			.await
			.expect_err("restore without shadow store");
		assert_eq!(error.code, ErrorCode::Unavailable);
		let error = port
			.log(&GitLogRequest::default())
			.await
			.expect_err("log outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		let error = port
			.read_blob("HEAD", "a.txt")
			.await
			.expect_err("read_blob outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		let error = port
			.diff(&GitDiffRequest::default())
			.await
			.expect_err("diff outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		let error = port
			.tracked_and_changed_files()
			.await
			.expect_err("files outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		let _ = fs::remove_dir_all(&root);
	}

	#[test]
	fn port_is_send_sync_and_validates_inputs() {
		fn assert_send_sync<T: Send + Sync>() {}
		assert_send_sync::<AndroidGitPort>();
		assert!(validate_rev("HEAD").is_ok());
		assert!(validate_rev("HEAD~1").is_ok());
		assert!(validate_rev("-bad").is_err());
		assert!(validate_rev("HEAD:path").is_err());
		assert!(validate_rev("A..B").is_err());
		assert!(validate_repo_path("src/lib.rs").is_ok());
		assert!(validate_repo_path("../escape").is_err());
		assert!(validate_repo_path("/abs").is_err());
		assert!(validate_repo_path("").is_err());
	}

	#[test]
	fn untracked_tree_hash_is_order_independent_and_tracks_size_and_mtime() {
		let root = temp_root();
		fs::write(root.join("a.txt"), "a").expect("write a");
		fs::write(root.join("b.txt"), "bb").expect("write b");
		let listed = vec!["b.txt".to_string(), "a.txt".to_string()];
		let sorted = vec!["a.txt".to_string(), "b.txt".to_string()];
		let first = untracked_tree_hash(&root, &listed);
		assert_eq!(first, untracked_tree_hash(&root, &sorted), "order must not matter");
		fs::write(root.join("a.txt"), "longer").expect("grow a");
		let grown = untracked_tree_hash(&root, &sorted);
		assert_ne!(first, grown, "size change must move the hash");
		let base = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
		let file = fs::File::options()
			.write(true)
			.open(root.join("a.txt"))
			.expect("reopen a");
		file.set_modified(base).expect("set mtime");
		let stamped = untracked_tree_hash(&root, &sorted);
		file
			.set_modified(base + std::time::Duration::from_secs(5))
			.expect("bump mtime");
		let touched = untracked_tree_hash(&root, &sorted);
		assert_ne!(stamped, touched, "mtime change must move the hash");
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn checkpoint_capture_leaves_real_git_metadata_untouched() {
		let root = temp_root();
		let app_data = temp_root();
		fs::write(root.join("tracked.txt"), "v1\n").expect("write tracked");
		init_git_repo(&root);
		let git_dir = root.join(".git");
		let before = snapshot_tree(&git_dir);
		let port = shadow_port(&root, &app_data);
		port
			.create_checkpoint(&CheckpointRef::new("s-git", 1))
			.await
			.expect("checkpoint in real repo");
		fs::write(root.join("tracked.txt"), "v2\n").expect("modify tracked");
		port
			.create_checkpoint(&CheckpointRef::new("s-git", 2))
			.await
			.expect("second checkpoint");
		let after = snapshot_tree(&git_dir);
		assert_eq!(before.len(), after.len(), "user .git file set changed");
		for (before_item, after_item) in before.iter().zip(after.iter()) {
			assert_eq!(before_item.0, after_item.0);
			assert_eq!(before_item.1, after_item.1, "user .git content changed: {}", before_item.0);
			assert_eq!(before_item.2, after_item.2, "user .git mtime changed: {}", before_item.0);
		}
		assert!(shadow_store_dir(&app_data).join("gitdir").is_dir());
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&app_data);
	}

	#[tokio::test]
	async fn rewind_preview_returns_diff_and_skipped_nested_repos() {
		let root = temp_root();
		let app_data = temp_root();
		fs::write(root.join("tracked.txt"), "v1\n").expect("write tracked");
		fs::create_dir_all(root.join("nested/.git")).expect("nested git dir");
		fs::write(root.join("nested/.git/HEAD"), "ref: refs/heads/main\n").expect("nested head");
		fs::write(root.join("nested/file.txt"), "nested\n").expect("nested file");
		let port = shadow_port(&root, &app_data);
		let checkpoint = CheckpointRef::new("s-preview", 1);
		port
			.create_checkpoint(&checkpoint)
			.await
			.expect("checkpoint");
		fs::write(root.join("tracked.txt"), "v2\n").expect("modify tracked");
		let preview = port.checkpoint_preview(&checkpoint).await.expect("preview");
		assert!(!preview.truncated);
		assert!(preview.diff.contains("tracked.txt"), "diff: {}", preview.diff);
		assert!(
			preview.diff.contains("-v1") && preview.diff.contains("+v2"),
			"diff: {}",
			preview.diff
		);
		assert_eq!(preview.skipped_nested_repos, vec!["nested".to_string()]);
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&app_data);
	}

	#[tokio::test]
	async fn restore_rolls_back_post_checkpoint_changes_and_keeps_safety_snapshot() {
		let root = temp_root();
		let app_data = temp_root();
		fs::write(root.join("a.txt"), "v1").expect("write a");
		let port = shadow_port(&root, &app_data);
		let checkpoint = CheckpointRef::new("s-restore", 1);
		port
			.create_checkpoint(&checkpoint)
			.await
			.expect("checkpoint");
		fs::write(root.join("a.txt"), "v2").expect("modify a");
		fs::write(root.join("new.txt"), "new").expect("write new");
		port.restore_checkpoint(&checkpoint).await.expect("restore");
		assert_eq!(fs::read_to_string(root.join("a.txt")).expect("read a"), "v1");
		assert!(!root.join("new.txt").exists(), "post-checkpoint file must be removed");
		let rollback_dir =
			shadow_store_dir(&app_data).join("gitdir/refs/aragent/rollbacks/s-restore");
		let rollbacks: Vec<_> = fs::read_dir(&rollback_dir)
			.expect("rollback ref dir")
			.flatten()
			.filter(|entry| !entry.path().extension().is_some_and(|ext| ext == "lock"))
			.map(|entry| entry.file_name().to_string_lossy().into_owned())
			.collect();
		assert!(
			rollbacks.iter().any(|name| name.starts_with("rollback-1-")),
			"safety snapshot ref missing: {rollbacks:?}"
		);
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&app_data);
	}

	#[tokio::test]
	async fn dispose_session_removes_only_that_sessions_shadow_refs() {
		let root = temp_root();
		let app_data = temp_root();
		fs::write(root.join("a.txt"), "a").expect("write a");
		let port = shadow_port(&root, &app_data);
		port
			.create_checkpoint(&CheckpointRef::new("s-del", 1))
			.await
			.expect("checkpoint del");
		port
			.create_checkpoint(&CheckpointRef::new("s-keep", 1))
			.await
			.expect("checkpoint keep");
		let store = shadow_store_dir(&app_data);
		assert!(
			store
				.join("gitdir/refs/aragent/checkpoints/s-del/1")
				.is_file()
		);
		port.dispose_session("s-del").await;
		assert!(!store.join("gitdir/refs/aragent/checkpoints/s-del").exists());
		assert!(
			store
				.join("gitdir/refs/aragent/checkpoints/s-keep/1")
				.is_file()
		);
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_dir_all(&app_data);
	}

	#[tokio::test]
	async fn checkpoint_failure_on_unwritable_shadow_dir_keeps_port_usable() {
		let root = temp_root();
		fs::write(root.join("a.txt"), "a").expect("write a");
		init_git_repo(&root);
		let blocked = temp_root();
		fs::remove_dir_all(&blocked).expect("clear temp dir");
		fs::write(&blocked, b"not a directory").expect("block shadow root");
		let port = AndroidGitPort::new(root.clone()).with_shadow_dir(blocked.clone());
		let error = port
			.create_checkpoint(&CheckpointRef::new("s-fail", 1))
			.await
			.expect_err("checkpoint must fail on blocked shadow dir");
		assert_eq!(error.code, ErrorCode::Internal);
		assert!(port.repo_info().await.expect("repo info").is_some());
		let tree = port
			.write_tree("s-fail")
			.await
			.expect("write_tree still works");
		assert!(!tree.is_empty());
		port.status().await.expect("status still works");
		let _ = fs::remove_dir_all(&root);
		let _ = fs::remove_file(&blocked);
	}
}
