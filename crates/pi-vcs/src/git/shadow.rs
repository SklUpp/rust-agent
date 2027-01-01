//! Shadow Git checkpoint store kept outside the user's `.git`.
//!
//! The store lives under `<app_data>/checkpoints/<workspace_hash>/`:
//!
//! - `gitdir/` — a private bare gitoxide repository (`extensions.objectFormat`
//!   `sha1`, no `alternates`) holding only blob/tree objects and our own
//!   `refs/aragent/...` refs;
//! - `index.shadow` — racy-safe stat cache (`size`, `mtime_sec`, `mtime_nsec`,
//!   `mode`) used to reuse blob OIDs without re-reading files;
//! - `meta.json` — canonical workspace path check; a mismatch moves the store
//!   to `.stale-<ts>` and reinitialises it.
//!
//! None of the operations in this module ever write to the workspace's real
//! `.git` (only read its index for the tracked-path set). Every gix handle is
//! opened with the crate's `GIT_*`-isolating options.
//!
//! Scope of `shadow_diff_preview`: checkpoint-vs-checkpoint unified diff.
//! `shadow_diff_preview_worktree` is provided for a checkpoint-vs-current-
//! worktree preview and captures a transient tree (no ref written).

use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	io::{Read as _, Write as _},
	path::{Path, PathBuf},
	sync::{
		Mutex,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gix::bstr::ByteSlice;

use super::{GitRepo, mutate, open::open_options};
use crate::{
	error::{Error, Result},
	types::{DiffOptions, GitRepoInfo},
};

const ROLLBACK_REF_PREFIX: &str = "refs/aragent/rollbacks/";
const CHECKPOINT_REFS_DIR: &str = "refs/aragent/checkpoints";
const INDEX_HEADER: &str = "shadow-index v1";
const DIFF_PREVIEW_LIMIT: usize = 65_536;
/// Render a little past the limit so truncation at a UTF-8 boundary is still
/// detectable: a multi-byte character can shave at most three bytes off the
/// bounded renderer's output.
const DIFF_RENDER_BUDGET: usize = DIFF_PREVIEW_LIMIT + 4;
const BINARY_PROBE_BYTES: usize = 8_192;
const DEFAULT_MAX_FILE_MB: u64 = 4;
const DEFAULT_UNTRACKED_BINARY_MAX_BYTES: u64 = 1_024 * 1_024;
const DEFAULT_MAX_FILES: usize = 20_000;
const DEFAULT_MAX_SCAN_SECONDS: u64 = 5;
const DEFAULT_OBJECT_GRACE_SECONDS: u64 = 60 * 60;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Limits applied to shadow capture/restore walks.
#[derive(Debug, Clone)]
pub struct ShadowLimits {
	/// Files larger than this many mebibytes are excluded (`0` excludes all
	/// non-empty files).
	pub max_file_mb:                u64,
	/// Untracked files larger than this and detected as binary are excluded.
	pub untracked_binary_max_bytes: u64,
	/// Maximum number of files collected in one capture; further entries are
	/// skipped non-fatally and the result is marked `capped`.
	pub max_files:                  usize,
	/// Wall-clock scan budget; exceeding it skips remaining entries
	/// non-fatally and marks the result `capped`.
	pub max_scan_duration:          Duration,
	/// Extra gitignore-style exclusion patterns supplied by config.
	/// Applied on top of the hard exclusion floor (they can only
	/// narrow the captured tree).
	pub excludes:                   Vec<String>,
}

impl Default for ShadowLimits {
	fn default() -> Self {
		Self {
			max_file_mb:                DEFAULT_MAX_FILE_MB,
			untracked_binary_max_bytes: DEFAULT_UNTRACKED_BINARY_MAX_BYTES,
			max_files:                  DEFAULT_MAX_FILES,
			max_scan_duration:          Duration::from_secs(DEFAULT_MAX_SCAN_SECONDS),
			excludes:                   Vec::new(),
		}
	}
}

impl ShadowLimits {
	fn max_file_bytes(&self) -> u64 {
		self.max_file_mb.saturating_mul(1_024 * 1_024)
	}
}

/// Result of a shadow capture. Failures in individual files are reported as
/// counters instead of aborting the whole checkpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShadowCapture {
	/// Checkpoint ref token (`refs/aragent/checkpoints/<session>/<seq>`).
	pub token: String,
	/// Root tree OID in the shadow object database.
	pub tree: String,
	/// Number of files/blobs included in the tree.
	pub files: usize,
	/// Nested repositories skipped (workspace-relative paths).
	pub skipped_nested_repos: Vec<String>,
	/// Regular files excluded by `max_file_mb`.
	pub skipped_large_files: usize,
	/// Symlinks pointing outside the workspace (or broken) that were excluded.
	pub skipped_external_symlinks: usize,
	/// Untracked binary files excluded by `untracked_binary_max_bytes`.
	pub skipped_untracked_binaries: usize,
	/// Files skipped because they could not be read/hashed.
	pub skipped_unreadable: usize,
	/// Whether a non-fatal file-count/time cap stopped the walk early.
	pub capped: bool,
	/// Regular files whose OID was reused from `index.shadow`.
	pub cache_hits: usize,
	/// Regular files re-read and re-hashed.
	pub cache_misses: usize,
}

/// What [`ShadowRepo::shadow_diff_preview`] returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowDiffPreview {
	/// Unified diff, bounded to at most 65536 bytes on a UTF-8 boundary.
	pub diff:      String,
	/// Whether output was cut at the preview byte limit.
	pub truncated: bool,
}

/// What [`ShadowRepo::shadow_diff_preview_worktree_full`] returns: the
/// worktree preview diff plus nested repositories skipped by the capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowWorktreePreview {
	/// Checkpoint-to-worktree unified diff, bounded like
	/// [`ShadowDiffPreview`].
	pub diff:                 ShadowDiffPreview,
	/// Nested repositories skipped during the transient worktree capture.
	pub skipped_nested_repos: Vec<String>,
}

/// What [`ShadowRepo::shadow_prune`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShadowPruneReport {
	/// Old checkpoint refs removed beyond the per-session keep count.
	pub refs_removed:    usize,
	/// Unreachable loose objects removed by mark-and-sweep.
	pub objects_removed: usize,
}

/// What [`ShadowRepo::restore_diff_scoped`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowRestoreReport {
	/// Safety snapshot ref token (`refs/aragent/rollbacks/...`).
	pub safety_ref:     String,
	/// Safety snapshot tree OID.
	pub safety_tree:    String,
	/// Checkpoint files materialized (all entries in the restored tree).
	pub restored_files: usize,
	/// Current captured files removed because they were created after the
	/// checkpoint.
	pub deleted_files:  usize,
}

/// Private shadow Git store for one workspace.
#[derive(Debug, Clone)]
pub struct ShadowRepo {
	store:          PathBuf,
	gitdir:         PathBuf,
	workspace_root: PathBuf,
}

impl ShadowRepo {
	/// Open the shadow store for `workspace_root` under
	/// `<app_data_dir>/checkpoints/<workspace_hash>/`, initialising it when
	/// absent. A store whose `meta.json` records a different canonical
	/// workspace path (hash collision) is moved aside to `.stale-<ts>` and
	/// reinitialised.
	pub fn open_or_init(app_data_dir: &Path, workspace_root: &Path) -> Result<Self> {
		let workspace_root = fs::canonicalize(workspace_root)?;
		if !workspace_root.is_dir() {
			return Err(Error::backend(
				"shadow store",
				format!("workspace root is not a directory: {}", workspace_root.display()),
			));
		}
		let checkpoints = app_data_dir.join("checkpoints");
		fs::create_dir_all(&checkpoints)?;
		let store = checkpoints.join(workspace_hash(&workspace_root));
		let existing = match fs::symlink_metadata(&store) {
			Ok(_) => true,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
			Err(error) => return Err(error.into()),
		};
		let valid = existing && store_is_valid(&store, &workspace_root);
		if existing && !valid {
			let stale = stale_store_path(&store);
			fs::rename(&store, stale)?;
		}
		if !valid {
			init_store(&store, &workspace_root)?;
		}
		Ok(Self { gitdir: store.join("gitdir"), store, workspace_root })
	}

	/// Store root (`<app_data>/checkpoints/<workspace_hash>`).
	pub fn store_dir(&self) -> &Path {
		&self.store
	}

	/// Private bare shadow repository directory.
	pub fn gitdir(&self) -> &Path {
		&self.gitdir
	}

	/// Canonical workspace root captured by this store.
	pub fn workspace_root(&self) -> &Path {
		&self.workspace_root
	}

	/// Path of the racy-safe stat cache.
	pub fn index_path(&self) -> PathBuf {
		self.store.join("index.shadow")
	}

	/// Capture the workspace using default limits.
	pub fn capture(&self, session: &str, turn_seq: u64) -> Result<ShadowCapture> {
		self.capture_with_limits(session, turn_seq, &ShadowLimits::default())
	}

	/// Capture the workspace as a tree and atomically write the checkpoint ref
	/// `refs/aragent/checkpoints/<session>/<turn_seq>` inside the shadow
	/// gitdir. `index.shadow` is updated atomically.
	pub fn capture_with_limits(
		&self,
		session: &str,
		turn_seq: u64,
		limits: &ShadowLimits,
	) -> Result<ShadowCapture> {
		// Hold the op lock across object write + ref publish: a
		// concurrent forced prune (grace 0) must never sweep
		// not-yet-referenced objects of an in-flight capture.
		let _lock = OpLock::acquire(&self.store)?;
		let token = mutate::checkpoint_ref(session, turn_seq)?;
		let (tree, stats) = self.capture_tree(limits, true)?;
		mutate::write_loose_ref(&self.gitdir, &token, &gix::refs::Target::Object(tree))?;
		Ok(ShadowCapture {
			token,
			tree: tree.to_hex().to_string(),
			files: stats.files,
			skipped_nested_repos: stats.skipped_nested_repos,
			skipped_large_files: stats.skipped_large_files,
			skipped_external_symlinks: stats.skipped_external_symlinks,
			skipped_untracked_binaries: stats.skipped_untracked_binaries,
			skipped_unreadable: stats.skipped_unreadable,
			capped: stats.capped,
			cache_hits: stats.cache_hits,
			cache_misses: stats.cache_misses,
		})
	}

	/// Unified diff between two checkpoint refs, bounded to
	/// [`DIFF_PREVIEW_LIMIT`] bytes on a UTF-8 boundary.
	pub fn shadow_diff_preview(&self, from_ref: &str, to_ref: &str) -> Result<ShadowDiffPreview> {
		let from = self.read_checkpoint_tree(from_ref)?;
		let to = self.read_checkpoint_tree(to_ref)?;
		self.render_tree_diff(from, to)
	}

	/// Unified diff from a checkpoint ref to a transient capture of the current
	/// worktree (no ref is written).
	pub fn shadow_diff_preview_worktree(
		&self,
		from_ref: &str,
		limits: &ShadowLimits,
	) -> Result<ShadowDiffPreview> {
		Ok(self
			.shadow_diff_preview_worktree_full(from_ref, limits)?
			.diff)
	}

	/// Like [`Self::shadow_diff_preview_worktree`] and also reports the
	/// nested repositories the transient capture skipped, so rewind UIs
	/// can warn about directories that will not be restored.
	pub fn shadow_diff_preview_worktree_full(
		&self,
		from_ref: &str,
		limits: &ShadowLimits,
	) -> Result<ShadowWorktreePreview> {
		// Transient capture writes loose objects without a ref:
		// hold the op lock so a concurrent forced prune cannot
		// sweep them mid-preview.
		let _lock = OpLock::acquire(&self.store)?;
		let from = self.read_checkpoint_tree(from_ref)?;
		let (to, stats) = self.capture_tree(limits, true)?;
		let diff = self.render_tree_diff(from, to)?;
		Ok(ShadowWorktreePreview { diff, skipped_nested_repos: stats.skipped_nested_repos })
	}

	/// Delete checkpoint refs beyond `keep_per_session` (newest numeric seq
	/// kept) for every session, then mark-and-sweep unreachable loose objects
	/// under the shadow gitdir older than the default grace window.
	pub fn shadow_prune(&self, keep_per_session: usize) -> Result<ShadowPruneReport> {
		self.shadow_prune_with_grace(
			keep_per_session,
			Duration::from_secs(DEFAULT_OBJECT_GRACE_SECONDS),
		)
	}

	/// Like [`Self::shadow_prune`] with an explicit object grace window.
	pub fn shadow_prune_with_grace(
		&self,
		keep_per_session: usize,
		grace: Duration,
	) -> Result<ShadowPruneReport> {
		self.prune_inner(keep_per_session, grace, false)
	}

	/// Forced sweep for session deletion: the deleted session's
	/// objects just became unreachable, so sweep now (zero grace —
	/// safe under the op lock, checkpoint creation is serialized
	/// by the same lock) even when no keep-limit refs were pruned.
	pub fn shadow_prune_forced(&self, keep_per_session: usize) -> Result<ShadowPruneReport> {
		self.prune_inner(keep_per_session, Duration::ZERO, true)
	}

	fn prune_inner(
		&self,
		keep_per_session: usize,
		grace: Duration,
		force_sweep: bool,
	) -> Result<ShadowPruneReport> {
		let _lock = OpLock::acquire(&self.store)?;
		let refs_removed = self.prune_checkpoint_refs(keep_per_session)?;
		if refs_removed == 0 && !force_sweep {
			// Nothing became unreachable: skip the full tree walk +
			// loose-object listing. Stale-object sweeping remains
			// opportunistic on prunes that do remove refs.
			return Ok(ShadowPruneReport { refs_removed, objects_removed: 0 });
		}
		let repo = self.open_shadow_gix()?;
		let mut live = BTreeSet::new();
		collect_ref_targets(&self.gitdir, &self.gitdir.join("refs"), &mut live);
		let mut marked = BTreeSet::new();
		mark_reachable(&repo, &live, &mut marked);
		let objects_removed = self.sweep_loose_objects(&marked, grace)?;
		Ok(ShadowPruneReport { refs_removed, objects_removed })
	}

	/// Delete every shadow checkpoint ref (and safety rollback ref) for
	/// `session` and return the number of ref files removed. Only the
	/// validated session cage under the private shadow gitdir is
	/// touched; a missing directory is `Ok(0)`.
	pub fn delete_session_refs(&self, session: &str) -> Result<usize> {
		mutate::validate_checkpoint_session(session)?;
		let _lock = OpLock::acquire(&self.store)?;
		let mut removed = 0usize;
		for base in [CHECKPOINT_REFS_DIR, ROLLBACK_REF_PREFIX.trim_end_matches('/')] {
			removed =
				removed.saturating_add(self.delete_ref_dir(&self.gitdir.join(base).join(session))?);
		}
		Ok(removed)
	}

	/// Number of checkpoint ref files stored for `session` (0 when the
	/// session cage does not exist yet). Callers gate retention
	/// pruning on this so the full mark-and-sweep does not run on
	/// turns where nothing would be removed.
	pub fn session_checkpoint_count(&self, session: &str) -> Result<usize> {
		mutate::validate_checkpoint_session(session)?;
		let dir = self.gitdir.join(CHECKPOINT_REFS_DIR).join(session);
		let entries = match std::fs::read_dir(&dir) {
			Ok(entries) => entries,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
			Err(error) => return Err(Error::from(error)),
		};
		let mut count = 0usize;
		for entry in entries {
			let entry = entry?;
			if entry.file_type()?.is_file() {
				count += 1;
			}
		}
		Ok(count)
	}

	/// Restore the workspace to `checkpoint` with diff-scoped delete of files
	/// created after the checkpoint. A RAII safety snapshot
	/// `refs/aragent/rollbacks/<session>/rollback-<seq>-<ts>` captures the
	/// pre-restore state first; a failure mid-restore automatically rolls the
	/// workspace back to that snapshot.
	pub fn restore_diff_scoped(&self, checkpoint: &str) -> Result<ShadowRestoreReport> {
		self.restore_diff_scoped_with_limits(checkpoint, &ShadowLimits::default())
	}

	/// Like [`Self::restore_diff_scoped`] with explicit capture limits for the
	/// safety snapshot.
	pub fn restore_diff_scoped_with_limits(
		&self,
		checkpoint: &str,
		limits: &ShadowLimits,
	) -> Result<ShadowRestoreReport> {
		mutate::validate_checkpoint_token(checkpoint)?;
		let (session, seq) = parse_checkpoint_token(checkpoint)?;
		let _lock = OpLock::acquire(&self.store)?;
		let checkpoint_tree = self.read_checkpoint_tree(checkpoint)?;
		let (safety_tree, safety_stats) = self.capture_tree(limits, true)?;
		if safety_stats.capped {
			return Err(Error::backend(
				"shadow restore",
				"safety snapshot incomplete: capture capped",
			));
		}
		let safety_ref = self.write_safety_ref(session, seq, safety_tree)?;
		let repo = self.open_shadow_gix()?;
		let checkpoint_index = repo
			.index_from_tree(&checkpoint_tree)
			.map_err(|err| Error::backend("shadow restore", err))?;
		let safety_index = repo
			.index_from_tree(&safety_tree)
			.map_err(|err| Error::backend("shadow restore", err))?;
		let checkpoint_paths = index_paths(&checkpoint_index);
		let safety_paths = index_paths(&safety_index);
		let extras: Vec<String> = safety_paths
			.difference(&checkpoint_paths)
			.cloned()
			.collect();
		let rollback_deletes: Vec<String> = checkpoint_paths
			.difference(&safety_paths)
			.cloned()
			.collect();
		let mut guard = RestoreGuard {
			repo: self,
			safety_tree,
			rollback_delete_paths: rollback_deletes,
			armed: true,
		};
		let result = (|| -> Result<(usize, usize)> {
			let deleted_files = self.delete_workspace_files(&extras)?;
			mutate::restore_index_paths(&self.workspace_root, &repo, &checkpoint_index, &[])?;
			let restored_files = checkpoint_paths.len();
			Ok((restored_files, deleted_files))
		})();
		match result {
			Ok((restored_files, deleted_files)) => {
				guard.armed = false;
				Ok(ShadowRestoreReport {
					safety_ref,
					safety_tree: safety_tree.to_hex().to_string(),
					restored_files,
					deleted_files,
				})
			},
			Err(error) => Err(error),
		}
	}

	fn open_shadow_gix(&self) -> Result<gix::Repository> {
		open_options()
			.open(self.gitdir.as_path())
			.map_err(|err| Error::backend("shadow git open", err))
	}

	fn capture_tree(
		&self,
		limits: &ShadowLimits,
		update_cache: bool,
	) -> Result<(gix::ObjectId, CaptureStats)> {
		let repo = self.open_shadow_gix()?;
		let (cache, index_mtime) = self.load_cache();
		let tracked = self.production_tracked_paths();
		let started = Instant::now();
		let mut rules: Vec<IgnoreRule> = Vec::new();
		let exclude_rules = parse_gitignore(&limits.excludes.join("\n"), "");
		let mut candidates: Vec<Candidate> = Vec::new();
		let mut stats = CaptureStats::default();
		walk_workspace(
			&self.workspace_root,
			&self.workspace_root,
			"",
			&mut rules,
			&exclude_rules,
			&tracked,
			limits,
			started,
			&mut candidates,
			&mut stats,
		)?;
		stats.skipped_nested_repos.sort();
		stats.skipped_nested_repos.dedup();

		let mut new_cache: BTreeMap<String, CacheEntry> = BTreeMap::new();
		let mut files: Vec<(String, gix::index::entry::Mode, gix::ObjectId)> =
			Vec::with_capacity(candidates.len());
		for candidate in candidates {
			match candidate.kind {
				CandidateKind::Regular { mode, size, mtime } => {
					if let Some(entry) = cache.get(&candidate.rel)
						&& entry.size == size
						&& entry.mtime == mtime
						&& entry.mode == mode
						&& cache_is_safe(mtime, index_mtime)
						&& repo.find_object(entry.oid).is_ok()
					{
						files.push((candidate.rel.clone(), git_mode(mode), entry.oid));
						new_cache.insert(candidate.rel, *entry);
						stats.cache_hits = stats.cache_hits.saturating_add(1);
						continue;
					}
					let full = self.workspace_root.join(&candidate.rel);
					let data = match fs::read(&full) {
						Ok(data) => data,
						Err(_) => {
							stats.skipped_unreadable = stats.skipped_unreadable.saturating_add(1);
							continue;
						},
					};
					let oid = repo
						.write_blob(&data)
						.map_err(|err| Error::backend("shadow write blob", err))?
						.detach();
					files.push((candidate.rel.clone(), git_mode(mode), oid));
					new_cache.insert(candidate.rel, CacheEntry { oid, size, mtime, mode });
					stats.cache_misses = stats.cache_misses.saturating_add(1);
				},
				CandidateKind::Symlink { target } => {
					let oid = repo
						.write_blob(&target)
						.map_err(|err| Error::backend("shadow write blob", err))?
						.detach();
					files.push((candidate.rel, gix::index::entry::Mode::SYMLINK, oid));
				},
			}
		}
		let tree = mutate::write_tree_from_files(&repo, &files)?;
		stats.files = files.len();
		if update_cache {
			self.write_cache(&new_cache)?;
		}
		Ok((tree, stats))
	}

	fn production_tracked_paths(&self) -> BTreeSet<String> {
		let mut out = BTreeSet::new();
		let Ok(Some(repo)) = GitRepo::discover(&self.workspace_root) else {
			return out;
		};
		let Ok(gix_repo) = repo.gix() else {
			return out;
		};
		let Ok(index) = gix_repo.index_or_load_from_head_or_empty() else {
			return out;
		};
		let index = index.into_owned();
		let repo_root = fs::canonicalize(repo.root()).unwrap_or_else(|_| repo.root().to_owned());
		let prefix = match self.workspace_root.strip_prefix(&repo_root) {
			Ok(relative) if relative.as_os_str().is_empty() => None,
			Ok(relative) => Some(format!("{}/", relative.to_string_lossy().replace('\\', "/"))),
			Err(_) => return out,
		};
		for entry in index.entries() {
			if entry.stage() != gix::index::entry::Stage::Unconflicted {
				continue;
			}
			let path = entry.path(&index).to_str_lossy().replace('\\', "/");
			if let Some(prefix) = &prefix {
				if let Some(relative) = path.strip_prefix(prefix) {
					out.insert(relative.to_owned());
				}
			} else {
				out.insert(path);
			}
		}
		out
	}

	fn load_cache(&self) -> (BTreeMap<String, CacheEntry>, Option<(u64, u32)>) {
		let index_path = self.index_path();
		let index_mtime = fs::metadata(&index_path)
			.ok()
			.and_then(|meta| mtime_parts(&meta));
		let Ok(text) = fs::read_to_string(&index_path) else {
			return (BTreeMap::new(), index_mtime);
		};
		let mut lines = text.lines();
		if lines.next() != Some(INDEX_HEADER) {
			return (BTreeMap::new(), index_mtime);
		}
		let mut entries = BTreeMap::new();
		for line in lines {
			let mut parts = line.splitn(6, '\t');
			let Some(oid_hex) = parts.next() else {
				continue;
			};
			let Some(size) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
				continue;
			};
			let Some(mtime_sec) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
				continue;
			};
			let Some(mtime_nsec) = parts.next().and_then(|v| v.parse::<u32>().ok()) else {
				continue;
			};
			let Some(mode) = parts.next().and_then(|v| v.parse::<u32>().ok()) else {
				continue;
			};
			let Some(path_esc) = parts.next() else {
				continue;
			};
			let Ok(oid) = gix::ObjectId::from_hex(oid_hex.as_bytes()) else {
				continue;
			};
			let Some(path) = percent_decode(path_esc) else {
				continue;
			};
			entries.insert(path, CacheEntry { oid, size, mtime: (mtime_sec, mtime_nsec), mode });
		}
		(entries, index_mtime)
	}

	fn write_cache(&self, entries: &BTreeMap<String, CacheEntry>) -> Result<()> {
		let mut out = String::new();
		out.push_str(INDEX_HEADER);
		out.push('\n');
		for (path, entry) in entries {
			out.push_str(&entry.oid.to_hex().to_string());
			out.push('\t');
			out.push_str(&entry.size.to_string());
			out.push('\t');
			out.push_str(&entry.mtime.0.to_string());
			out.push('\t');
			out.push_str(&entry.mtime.1.to_string());
			out.push('\t');
			out.push_str(&entry.mode.to_string());
			out.push('\t');
			out.push_str(&percent_encode(path));
			out.push('\n');
		}
		atomic_write(&self.index_path(), out.as_bytes())
	}

	fn read_checkpoint_tree(&self, token: &str) -> Result<gix::ObjectId> {
		mutate::validate_checkpoint_token(token)?;
		let path = self.gitdir.join(token);
		let content = match fs::read_to_string(&path) {
			Ok(content) => content,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
				return Err(Error::RefNotFound { name: token.to_owned() });
			},
			Err(error) => return Err(error.into()),
		};
		gix::ObjectId::from_hex(content.trim().as_bytes())
			.map_err(|err| Error::backend("shadow ref", format!("{token}: {err}")))
	}

	fn render_tree_diff(&self, from: gix::ObjectId, to: gix::ObjectId) -> Result<ShadowDiffPreview> {
		let repo = self.open_shadow_gix()?;
		let tsr = repo.into_sync();
		let owner = GitRepo {
			info:    GitRepoInfo {
				repo_root:      self.workspace_root.clone(),
				git_entry_path: self.gitdir.clone(),
				git_dir:        self.gitdir.clone(),
				common_dir:     self.gitdir.clone(),
				head_path:      self.gitdir.join("HEAD"),
				is_reftable:    false,
			},
			git_bin: None,
			gix:     Mutex::new(Some(tsr)),
		};
		let text = owner.diff_text(&DiffOptions {
			base: Some(from.to_hex().to_string()),
			head: Some(to.to_hex().to_string()),
			max_output_bytes: Some(DIFF_RENDER_BUDGET),
			..DiffOptions::default()
		})?;
		let truncated = text.len() > DIFF_PREVIEW_LIMIT;
		let mut diff = text;
		if truncated {
			let mut end = DIFF_PREVIEW_LIMIT;
			while end > 0 && !diff.is_char_boundary(end) {
				end -= 1;
			}
			diff.truncate(end);
		}
		Ok(ShadowDiffPreview { diff, truncated })
	}

	fn prune_checkpoint_refs(&self, keep_per_session: usize) -> Result<usize> {
		let base = self.gitdir.join(CHECKPOINT_REFS_DIR);
		let sessions = match fs::read_dir(&base) {
			Ok(entries) => entries,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
			Err(error) => return Err(error.into()),
		};
		let mut removed = 0usize;
		for session in sessions {
			let session = session?;
			if !session.file_type()?.is_dir() {
				continue;
			}
			let session_path = session.path();
			let Some(session_name) = session_path.file_name().and_then(|n| n.to_str()) else {
				continue;
			};
			if mutate::validate_checkpoint_session(session_name).is_err() {
				continue;
			}
			let Ok(files) = fs::read_dir(&session_path) else {
				continue;
			};
			let mut refs: Vec<(u64, PathBuf)> = Vec::new();
			for file in files.flatten() {
				let Some(name) = file.file_name().into_string().ok() else {
					continue;
				};
				if name.ends_with(".lock") {
					continue;
				}
				let Ok(seq) = name.parse::<u64>() else {
					continue;
				};
				if !file.file_type().map(|kind| kind.is_file()).unwrap_or(false) {
					continue;
				}
				refs.push((seq, file.path()));
			}
			refs.sort_by_key(|(seq, _)| *seq);
			let remove_count = refs.len().saturating_sub(keep_per_session);
			for (_, path) in refs.into_iter().take(remove_count) {
				let lock_path = lock_path_for(&path);
				if lock_path.exists() {
					continue;
				}
				let lock = match fs::OpenOptions::new()
					.write(true)
					.create_new(true)
					.open(&lock_path)
				{
					Ok(file) => file,
					Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
					Err(error) => return Err(error.into()),
				};
				drop(lock);
				match fs::remove_file(&path) {
					Ok(()) => {
						let _ = fs::remove_file(&lock_path);
						removed = removed.saturating_add(1);
					},
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
						let _ = fs::remove_file(&lock_path);
					},
					Err(error) => {
						let _ = fs::remove_file(&lock_path);
						return Err(error.into());
					},
				}
			}
			// Only removes an emptied directory; locked/live refs keep it.
			let _ = fs::remove_dir(&session_path);
		}
		Ok(removed)
	}

	fn delete_ref_dir(&self, dir: &Path) -> Result<usize> {
		let entries = match fs::read_dir(dir) {
			Ok(entries) => entries,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
			Err(error) => return Err(error.into()),
		};
		let mut removed = 0usize;
		let mut skipped_locked = false;
		for entry in entries.flatten() {
			let path = entry.path();
			if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
				continue;
			}
			if path.extension().is_some_and(|ext| ext == "lock") {
				continue;
			}
			let lock_path = lock_path_for(&path);
			if lock_path.exists() {
				skipped_locked = true;
				continue;
			}
			let lock = match fs::OpenOptions::new()
				.write(true)
				.create_new(true)
				.open(&lock_path)
			{
				Ok(file) => file,
				Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
					skipped_locked = true;
					continue;
				},
				Err(error) => return Err(error.into()),
			};
			drop(lock);
			match fs::remove_file(&path) {
				Ok(()) => {
					let _ = fs::remove_file(&lock_path);
					removed = removed.saturating_add(1);
				},
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
					let _ = fs::remove_file(&lock_path);
				},
				Err(error) => {
					let _ = fs::remove_file(&lock_path);
					return Err(error.into());
				},
			}
		}
		// Sweep orphan insuring locks whose ref is already gone.
		if let Ok(entries) = fs::read_dir(dir) {
			for entry in entries.flatten() {
				let path = entry.path();
				let Some(stem) = path
					.file_name()
					.and_then(|name| name.to_str())
					.and_then(|name| name.strip_suffix(".lock"))
				else {
					continue;
				};
				if !dir.join(stem).exists() {
					let _ = fs::remove_file(&path);
				}
			}
		}
		if !skipped_locked {
			match fs::remove_dir(dir) {
				Ok(()) => {},
				Err(error)
					if matches!(
						error.kind(),
						std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
					) => {},
				Err(error) => return Err(error.into()),
			}
		}
		Ok(removed)
	}

	fn sweep_loose_objects(&self, marked: &BTreeSet<String>, grace: Duration) -> Result<usize> {
		let objects = self.gitdir.join("objects");
		let dirs = match fs::read_dir(&objects) {
			Ok(dirs) => dirs,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
			Err(error) => return Err(error.into()),
		};
		let now = SystemTime::now();
		let mut removed = 0usize;
		for dir in dirs {
			let dir = dir?;
			let Some(name) = dir.file_name().into_string().ok() else {
				continue;
			};
			if name.len() != 2 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
				continue;
			}
			let dir_path = dir.path();
			let Ok(files) = fs::read_dir(&dir_path) else {
				continue;
			};
			for file in files.flatten() {
				let Some(file_name) = file.file_name().into_string().ok() else {
					continue;
				};
				if file_name.len() != 38 || !file_name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
					continue;
				}
				let hex = format!("{name}{file_name}").to_ascii_lowercase();
				if marked.contains(&hex) {
					continue;
				}
				let path = file.path();
				let Ok(meta) = fs::symlink_metadata(&path) else {
					continue;
				};
				if !meta.file_type().is_file() {
					continue;
				}
				let Ok(modified) = meta.modified() else {
					continue;
				};
				let Ok(age) = now.duration_since(modified) else {
					continue;
				};
				if age < grace {
					continue;
				}
				match fs::remove_file(&path) {
					Ok(()) => removed = removed.saturating_add(1),
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
					Err(error) => return Err(error.into()),
				}
			}
			let _ = fs::remove_dir(&dir_path);
		}
		Ok(removed)
	}

	fn write_safety_ref(&self, session: &str, seq: u64, tree: gix::ObjectId) -> Result<String> {
		mutate::validate_checkpoint_session(session)?;
		let mut stamp = unix_millis();
		loop {
			let token = format!("{ROLLBACK_REF_PREFIX}{session}/rollback-{seq}-{stamp}");
			let path = self.gitdir.join(&token);
			if fs::symlink_metadata(&path).is_err() {
				mutate::write_loose_ref(&self.gitdir, &token, &gix::refs::Target::Object(tree))?;
				return Ok(token);
			}
			stamp = stamp.wrapping_add(1);
		}
	}

	fn delete_workspace_files(&self, paths: &[String]) -> Result<usize> {
		let mut deleted = 0usize;
		for path in paths {
			mutate::reject_checkout_symlink_ancestors(&self.workspace_root, path)?;
			let full = self.workspace_root.join(path);
			match fs::symlink_metadata(&full) {
				Ok(meta) if meta.file_type().is_file() || meta.file_type().is_symlink() => {
					fs::remove_file(&full)?;
					deleted = deleted.saturating_add(1);
					self.prune_empty_parents(path);
				},
				Ok(_) => {},
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
				Err(error) => return Err(error.into()),
			}
		}
		Ok(deleted)
	}

	fn prune_empty_parents(&self, path: &str) {
		let mut current = Path::new(path).parent();
		while let Some(parent) = current {
			if parent.as_os_str().is_empty() {
				break;
			}
			let full = self.workspace_root.join(parent);
			if fs::remove_dir(&full).is_err() {
				break;
			}
			current = parent.parent();
		}
	}

	fn apply_tree_snapshot(&self, tree: gix::ObjectId, delete_paths: &[String]) -> Result<()> {
		let repo = self.open_shadow_gix()?;
		let index = repo
			.index_from_tree(&tree)
			.map_err(|err| Error::backend("shadow restore", err))?;
		self.delete_workspace_files(delete_paths)?;
		mutate::restore_index_paths(&self.workspace_root, &repo, &index, &[])
	}
}

struct RestoreGuard<'a> {
	repo:                  &'a ShadowRepo,
	safety_tree:           gix::ObjectId,
	rollback_delete_paths: Vec<String>,
	armed:                 bool,
}

impl Drop for RestoreGuard<'_> {
	fn drop(&mut self) {
		if self.armed {
			let _ = self
				.repo
				.apply_tree_snapshot(self.safety_tree, &self.rollback_delete_paths);
		}
	}
}

struct OpLock {
	// Held only for the lifetime of the lock guard; the fd is the
	// flock anchor and is never read directly.
	_file: fs::File,
}

impl OpLock {
	/// Kernel `try_lock` on a held file: the lock releases
	/// automatically when the process dies (SIGKILL/LMK/power
	/// loss), so a crashed restore/prune can never brick the
	/// store permanently with a stale sentinel file.
	fn acquire(store: &Path) -> Result<Self> {
		let path = store.join("op.lock");
		let file = fs::OpenOptions::new()
			.read(true)
			.write(true)
			.create(true)
			.open(&path)?;
		file.try_lock().map_err(|error| {
			Error::backend("shadow op_lock", format!("lock exists ({}): {error}", path.display()))
		})?;
		Ok(Self { _file: file })
	}
}

#[derive(Debug, Default)]
struct CaptureStats {
	files: usize,
	skipped_nested_repos: Vec<String>,
	skipped_large_files: usize,
	skipped_external_symlinks: usize,
	skipped_untracked_binaries: usize,
	skipped_unreadable: usize,
	capped: bool,
	cache_hits: usize,
	cache_misses: usize,
}

struct Candidate {
	rel:  String,
	kind: CandidateKind,
}

enum CandidateKind {
	Regular { mode: u32, size: u64, mtime: (u64, u32) },
	Symlink { target: Vec<u8> },
}

#[derive(Debug, Clone, Copy)]
struct CacheEntry {
	oid:   gix::ObjectId,
	size:  u64,
	mtime: (u64, u32),
	mode:  u32,
}

#[derive(Debug, Clone)]
pub(super) struct IgnoreRule {
	pub(super) base:     String,
	pub(super) pattern:  String,
	pub(super) negated:  bool,
	pub(super) dir_only: bool,
	pub(super) anchored: bool,
}

#[allow(clippy::too_many_arguments)]
fn walk_workspace(
	root: &Path,
	dir: &Path,
	rel_dir: &str,
	rules: &mut Vec<IgnoreRule>,
	exclude_rules: &[IgnoreRule],
	tracked: &BTreeSet<String>,
	limits: &ShadowLimits,
	started: Instant,
	candidates: &mut Vec<Candidate>,
	stats: &mut CaptureStats,
) -> Result<()> {
	if stats.capped {
		return Ok(());
	}
	let rules_before = rules.len();
	let ignore_file = dir.join(".gitignore");
	let ignore_text = fs::symlink_metadata(&ignore_file)
		.ok()
		.filter(|metadata| metadata.file_type().is_file())
		.and_then(|_| fs::File::open(&ignore_file).ok())
		.and_then(|mut file| {
			let mut text = Vec::new();
			std::io::Read::by_ref(&mut file)
				.take(1024 * 1024)
				.read_to_end(&mut text)
				.ok()?;
			Some(String::from_utf8_lossy(&text).into_owned())
		});
	if let Some(text) = &ignore_text {
		let base = if rel_dir.is_empty() {
			String::new()
		} else {
			format!("{rel_dir}/")
		};
		rules.extend(parse_gitignore(text, &base));
	}
	// Unreadable subdirectories are skipped (counted), never fatal:
	// one concurrently-deleted dir must not abort the whole capture.
	let entries = match fs::read_dir(dir) {
		Ok(entries) => entries,
		Err(error) if dir != root => {
			stats.skipped_unreadable = stats.skipped_unreadable.saturating_add(1);
			let _ = error;
			rules.truncate(rules_before);
			return Ok(());
		},
		Err(error) => return Err(error.into()),
	};
	for entry in entries {
		if started.elapsed() >= limits.max_scan_duration || candidates.len() >= limits.max_files {
			stats.capped = true;
			break;
		}
		let entry = match entry {
			Ok(entry) => entry,
			Err(_) => {
				stats.skipped_unreadable = stats.skipped_unreadable.saturating_add(1);
				continue;
			},
		};
		let path = entry.path();
		let Some(rel) = relative_path(root, &path) else {
			continue;
		};
		let name = entry.file_name().to_string_lossy().into_owned();
		if name == ".git" {
			continue;
		}
		let metadata = match fs::symlink_metadata(&path) {
			Ok(metadata) => metadata,
			Err(_) => {
				stats.skipped_unreadable = stats.skipped_unreadable.saturating_add(1);
				continue;
			},
		};
		let file_type = metadata.file_type();
		if name == ".aragent-tmp"
			|| is_env_excluded(&name)
			|| is_ignored(&rel, exclude_rules, file_type.is_dir())
		{
			continue;
		}
		if file_type.is_symlink() {
			if !tracked.contains(&rel) && is_ignored(&rel, rules, false) {
				continue;
			}
			match fs::canonicalize(&path) {
				Ok(target) if target.starts_with(root) => {},
				_ => {
					stats.skipped_external_symlinks = stats.skipped_external_symlinks.saturating_add(1);
					continue;
				},
			}
			let target = match fs::read_link(&path) {
				Ok(target) => os_path_bytes(target.as_os_str()),
				Err(_) => {
					stats.skipped_unreadable = stats.skipped_unreadable.saturating_add(1);
					continue;
				},
			};
			candidates.push(Candidate { rel, kind: CandidateKind::Symlink { target } });
			continue;
		}
		if file_type.is_dir() {
			if fs::symlink_metadata(path.join(".git")).is_ok() {
				stats.skipped_nested_repos.push(rel);
				continue;
			}
			// Prune ignored directories without descending into
			// them: `target/`, `node_modules/` and `build/` trees
			// would otherwise exhaust the scan-duration and
			// file-count budgets before real sources are visited.
			// Tracked files under an ignored dir are still
			// captured (git tracks them despite `.gitignore`), so
			// pruning is skipped while anything tracked remains
			// below this directory.
			if !has_tracked_under(&rel, tracked) && is_ignored(&rel, rules, true) {
				continue;
			}
			walk_workspace(
				root,
				&path,
				&rel,
				rules,
				exclude_rules,
				tracked,
				limits,
				started,
				candidates,
				stats,
			)?;
			continue;
		}
		if !file_type.is_file() {
			continue;
		}
		if is_hard_excluded(&rel, &name)
			|| (!tracked.contains(&rel) && is_ignored(&rel, rules, false))
		{
			continue;
		}
		if metadata.len() > limits.max_file_bytes() {
			stats.skipped_large_files = stats.skipped_large_files.saturating_add(1);
			continue;
		}
		if !tracked.contains(&rel)
			&& metadata.len() > limits.untracked_binary_max_bytes
			&& is_binary_file(&path).unwrap_or(true)
		{
			stats.skipped_untracked_binaries = stats.skipped_untracked_binaries.saturating_add(1);
			continue;
		}
		let mtime = mtime_parts(&metadata).unwrap_or((0, 0));
		candidates.push(Candidate {
			rel,
			kind: CandidateKind::Regular { mode: file_mode(&metadata), size: metadata.len(), mtime },
		});
	}
	rules.truncate(rules_before);
	Ok(())
}

fn relative_path(root: &Path, path: &Path) -> Option<String> {
	// Strict UTF-8: lossy names would collide distinct files and
	// restore under replacement-character names; callers skip None.
	path
		.strip_prefix(root)
		.ok()?
		.to_str()
		.map(|relative| relative.replace('\\', "/"))
}

pub(super) fn parse_gitignore(text: &str, base: &str) -> Vec<IgnoreRule> {
	let mut out = Vec::new();
	for line in text.lines() {
		let line = line.trim_end();
		if line.is_empty() || line.starts_with('#') {
			continue;
		}
		// `\#` and `\!` escape a literal leading `#`/`!` instead
		// of starting a comment or a negation.
		let escaped_lead = line.starts_with("\\#") || line.starts_with("\\!");
		let body = if escaped_lead { &line[1..] } else { line };
		let (negated, mut pattern) = if escaped_lead {
			(false, body)
		} else {
			match body.strip_prefix('!') {
				Some(pattern) => (true, pattern),
				None => (false, body),
			}
		};
		let dir_only = pattern.ends_with('/');
		pattern = pattern.trim_end_matches('/');
		// A leading or embedded slash anchors the pattern to
		// `base` (gitignore(5)); a trailing slash alone does not.
		let anchored = pattern.starts_with('/') || pattern.contains('/');
		pattern = pattern.trim_start_matches('/');
		if pattern.is_empty() {
			continue;
		}
		out.push(IgnoreRule {
			base: base.to_owned(),
			pattern: pattern.to_owned(),
			negated,
			dir_only,
			anchored,
		});
	}
	out
}

pub(super) fn is_ignored(rel: &str, rules: &[IgnoreRule], is_dir: bool) -> bool {
	let mut ignored = false;
	for rule in rules {
		if rule_matches(rule, rel, is_dir) {
			ignored = !rule.negated;
		}
	}
	ignored
}

/// Whether any tracked path lives under directory `rel`. The BTreeSet
/// range keeps this at O(log n) instead of scanning every tracked path
/// for every directory visited.
fn has_tracked_under(rel: &str, tracked: &BTreeSet<String>) -> bool {
	let prefix = format!("{rel}/");
	tracked
		.range(prefix.clone()..)
		.next()
		.is_some_and(|path| path.starts_with(&prefix))
}

fn rule_matches(rule: &IgnoreRule, rel: &str, is_dir: bool) -> bool {
	let local = if rule.base.is_empty() {
		rel
	} else {
		let Some(local) = rel.strip_prefix(&rule.base) else {
			return false;
		};
		local
	};
	if local.is_empty() {
		return false;
	}
	let pattern = &rule.pattern;
	let components: Vec<&str> = local.split('/').collect();
	let last = components.len() - 1;
	if pattern.contains('/') {
		// Anchored to `base` by definition. Matching an ancestor
		// prefix ignores the whole subtree below it; a `dir_only`
		// pattern matches the final component only for a directory.
		let mut prefix = String::new();
		for (index, component) in components.iter().enumerate() {
			if index > 0 {
				prefix.push('/');
			}
			prefix.push_str(component);
			if rule.dir_only && index == last && !is_dir {
				continue;
			}
			// `foo/**` matches paths inside `foo`, not `foo` itself
			// (git does not ignore the directory itself, so a
			// `!foo/keep.txt` negation still works).
			if index == last && pattern.ends_with("/**") {
				continue;
			}
			if wildcard_match(pattern, &prefix) {
				return true;
			}
		}
		false
	} else if rule.anchored {
		// No slash remains in the pattern, but a leading slash
		// anchored it: only the first component (at `base`) matches.
		if rule.dir_only && !is_dir && components.len() == 1 {
			return false;
		}
		wildcard_match(pattern, components[0])
	} else {
		components.iter().enumerate().any(|(index, component)| {
			(!rule.dir_only || is_dir || index < last) && wildcard_match(pattern, component)
		})
	}
}

fn segment_match(pattern: &str, text: &str) -> bool {
	let (pb, tb) = (pattern.as_bytes(), text.as_bytes());
	let (mut p, mut t, mut star, mut mark) = (0usize, 0usize, None, 0usize);
	while t < tb.len() {
		if p < pb.len() && (pb[p] == b'?' || pb[p] == tb[t]) {
			p += 1;
			t += 1;
		} else if p < pb.len() && pb[p] == b'*' {
			star = Some(p);
			p += 1;
			mark = t;
		} else if let Some(sp) = star {
			p = sp + 1;
			mark += 1;
			t = mark;
		} else {
			return false;
		}
	}
	while p < pb.len() && pb[p] == b'*' {
		p += 1;
	}
	p == pb.len()
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
	let pat: Vec<&str> = pattern.split('/').collect();
	let txt: Vec<&str> = text.split('/').collect();
	let (mut p_idx, mut t_idx) = (0usize, 0usize);
	let (mut star_p, mut star_t) = (None::<usize>, 0usize);
	while t_idx < txt.len() {
		if p_idx < pat.len() && pat[p_idx] == "**" {
			star_p = Some(p_idx);
			star_t = t_idx;
			p_idx += 1;
		} else if p_idx < pat.len() && segment_match(pat[p_idx], txt[t_idx]) {
			p_idx += 1;
			t_idx += 1;
		} else if let Some(sp) = star_p {
			p_idx = sp + 1;
			star_t += 1;
			t_idx = star_t;
		} else {
			return false;
		}
	}
	while p_idx < pat.len() && pat[p_idx] == "**" {
		p_idx += 1;
	}
	p_idx == pat.len()
}

fn is_env_excluded(name: &str) -> bool {
	name == ".env"
		|| (name.starts_with(".env.") && !name.ends_with(".example") && !name.ends_with(".sample"))
}

fn is_hard_excluded(rel: &str, name: &str) -> bool {
	rel.split('/')
		.any(|component| component == ".git" || component == ".aragent-tmp")
		|| is_env_excluded(name)
}

fn is_binary_file(path: &Path) -> std::io::Result<bool> {
	let mut file = fs::File::open(path)?;
	let mut buffer = [0u8; BINARY_PROBE_BYTES];
	let read = file.read(&mut buffer)?;
	Ok(buffer[..read].contains(&0))
}

#[cfg(unix)]
fn file_mode(metadata: &fs::Metadata) -> u32 {
	use std::os::unix::fs::PermissionsExt;
	metadata.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn file_mode(metadata: &fs::Metadata) -> u32 {
	if metadata.permissions().readonly() {
		0o444
	} else {
		0o644
	}
}

fn git_mode(mode: u32) -> gix::index::entry::Mode {
	if mode & 0o111 != 0 {
		gix::index::entry::Mode::FILE_EXECUTABLE
	} else {
		gix::index::entry::Mode::FILE
	}
}

#[cfg(unix)]
fn os_path_bytes(path: &std::ffi::OsStr) -> Vec<u8> {
	use std::os::unix::ffi::OsStrExt;
	path.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_path_bytes(path: &std::ffi::OsStr) -> Vec<u8> {
	path.to_string_lossy().into_owned().into_bytes()
}

fn mtime_parts(metadata: &fs::Metadata) -> Option<(u64, u32)> {
	let modified = metadata.modified().ok()?;
	match modified.duration_since(UNIX_EPOCH) {
		Ok(elapsed) => Some((elapsed.as_secs(), elapsed.subsec_nanos())),
		Err(_) => Some((0, 0)),
	}
}

fn cache_is_safe(file_mtime: (u64, u32), index_mtime: Option<(u64, u32)>) -> bool {
	let Some(index_mtime) = index_mtime else {
		return false;
	};
	file_mtime.0 < index_mtime.0 || (file_mtime.0 == index_mtime.0 && file_mtime.1 < index_mtime.1)
}

fn index_paths(index: &gix::index::File) -> BTreeSet<String> {
	let mut out = BTreeSet::new();
	for entry in index.entries() {
		if entry.stage() != gix::index::entry::Stage::Unconflicted
			|| entry.mode == gix::index::entry::Mode::COMMIT
		{
			continue;
		}
		out.insert(entry.path(index).to_str_lossy().into_owned());
	}
	out
}

fn parse_checkpoint_token(token: &str) -> Result<(&str, u64)> {
	let rest = token
		.strip_prefix(mutate::CHECKPOINT_REF_PREFIX)
		.ok_or_else(|| Error::backend("shadow checkpoint", format!("invalid token: {token:?}")))?;
	let mut parts = rest.split('/');
	let (Some(session), Some(seq), None) = (parts.next(), parts.next(), parts.next()) else {
		return Err(Error::backend("shadow checkpoint", format!("invalid token: {token:?}")));
	};
	let seq = seq
		.parse::<u64>()
		.map_err(|_| Error::backend("shadow checkpoint", format!("invalid sequence: {token:?}")))?;
	Ok((session, seq))
}

fn collect_ref_targets(gitdir: &Path, dir: &Path, out: &mut BTreeSet<String>) {
	let Ok(entries) = fs::read_dir(dir) else {
		return;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		let Ok(metadata) = fs::symlink_metadata(&path) else {
			continue;
		};
		if metadata.file_type().is_dir() {
			collect_ref_targets(gitdir, &path, out);
			continue;
		}
		if !metadata.file_type().is_file() {
			continue;
		}
		if path
			.file_name()
			.and_then(|name| name.to_str())
			.is_some_and(|name| name.ends_with(".lock"))
		{
			continue;
		}
		let Ok(text) = fs::read_to_string(&path) else {
			continue;
		};
		let content = text.trim();
		if let Some(target) = content.strip_prefix("ref: ") {
			if let Some(hex) = resolve_ref_chain(gitdir, target.trim(), 8) {
				out.insert(hex.to_ascii_lowercase());
			}
		} else if is_hex_oid(content) {
			out.insert(content.to_ascii_lowercase());
		}
	}
}

fn resolve_ref_chain(gitdir: &Path, token: &str, depth: u8) -> Option<String> {
	if depth == 0 || token.contains("..") {
		return None;
	}
	let text = fs::read_to_string(gitdir.join(token)).ok()?;
	let content = text.trim();
	if let Some(target) = content.strip_prefix("ref: ") {
		return resolve_ref_chain(gitdir, target.trim(), depth - 1);
	}
	is_hex_oid(content).then(|| content.to_owned())
}

fn is_hex_oid(text: &str) -> bool {
	(text.len() == 40 || text.len() == 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn mark_reachable(repo: &gix::Repository, roots: &BTreeSet<String>, marked: &mut BTreeSet<String>) {
	let oid_len = repo.object_hash().len_in_hex() / 2;
	let mut stack: Vec<(String, u8)> = roots
		.iter()
		.map(|hex| (hex.to_ascii_lowercase(), 0))
		.collect();
	while let Some((hex, depth)) = stack.pop() {
		if !marked.insert(hex.clone()) {
			continue;
		}
		let Ok(id) = gix::ObjectId::from_hex(hex.as_bytes()) else {
			continue;
		};
		let Ok(object) = repo.find_object(id) else {
			continue;
		};
		let data = object.detach().data;
		let mut cursor = 0usize;
		while cursor < data.len() {
			let Some(space_offset) = data[cursor..].iter().position(|byte| *byte == b' ') else {
				break;
			};
			let mode_start = cursor;
			let mode_end = cursor + space_offset;
			let Some(nul_offset) = data[mode_end + 1..].iter().position(|byte| *byte == 0) else {
				break;
			};
			let name_end = mode_end + 1 + nul_offset;
			let oid_start = name_end + 1;
			if oid_start + oid_len > data.len() {
				break;
			}
			let Ok(mode_text) = std::str::from_utf8(&data[mode_start..mode_end]) else {
				break;
			};
			let Ok(mode) = u32::from_str_radix(mode_text, 8) else {
				break;
			};
			let child = hex_encode(&data[oid_start..oid_start + oid_len]);
			if mode == 0o40000 {
				stack.push((child, depth.saturating_add(1)));
			} else {
				marked.insert(child);
			}
			cursor = oid_start + oid_len;
		}
	}
}

fn hex_encode(bytes: &[u8]) -> String {
	const HEX: &[u8; 16] = b"0123456789abcdef";
	let mut out = String::with_capacity(bytes.len() * 2);
	for &byte in bytes {
		out.push(char::from(HEX[usize::from(byte >> 4)]));
		out.push(char::from(HEX[usize::from(byte & 0x0f)]));
	}
	out
}

fn lock_path_for(path: &Path) -> PathBuf {
	let mut name = path
		.file_name()
		.map(std::ffi::OsString::from)
		.unwrap_or_default();
	name.push(".lock");
	path.with_file_name(name)
}

fn percent_encode(path: &str) -> String {
	let mut out = String::with_capacity(path.len());
	for &byte in path.as_bytes() {
		match byte {
			b'%' | 0x00..=0x1f | 0x7f..=0xff => {
				out.push('%');
				out.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
				out.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 0x0f)]));
			},
			_ => out.push(char::from(byte)),
		}
	}
	out
}

fn percent_decode(input: &str) -> Option<String> {
	let bytes = input.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut index = 0usize;
	while index < bytes.len() {
		if bytes[index] == b'%' {
			if index + 2 >= bytes.len() {
				return None;
			}
			let high = hex_digit(bytes[index + 1])?;
			let low = hex_digit(bytes[index + 2])?;
			out.push((high << 4) | low);
			index += 3;
		} else {
			out.push(bytes[index]);
			index += 1;
		}
	}
	String::from_utf8(out).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
	match byte {
		b'0'..=b'9' => Some(byte - b'0'),
		b'A'..=b'F' => Some(byte - b'A' + 10),
		b'a'..=b'f' => Some(byte - b'a' + 10),
		_ => None,
	}
}

fn workspace_hash(canonical_workspace: &Path) -> String {
	// Stable FNV-1a 64-bit over the canonical path bytes: deterministic across
	// processes (unlike DefaultHasher) and dependency-free.
	let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
	for &byte in canonical_workspace.as_os_str().as_encoded_bytes() {
		hash ^= u64::from(byte);
		hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
	}
	format!("{hash:016x}")
}

fn store_is_valid(store: &Path, workspace_root: &Path) -> bool {
	let gitdir = store.join("gitdir");
	let Ok(meta) = fs::symlink_metadata(&gitdir) else {
		return false;
	};
	if !meta.is_dir() || meta.file_type().is_symlink() {
		return false;
	}
	if !gitdir.join("HEAD").is_file()
		|| !gitdir.join("config").is_file()
		|| !gitdir.join("objects").is_dir()
	{
		return false;
	}
	if fs::symlink_metadata(gitdir.join("objects/info/alternates")).is_ok() {
		return false;
	}
	let Ok(meta_text) = fs::read_to_string(store.join("meta.json")) else {
		return false;
	};
	let Some(recorded) = parse_meta_workspace(&meta_text) else {
		return false;
	};
	if recorded.as_str() != workspace_root.to_string_lossy().as_ref() {
		return false;
	}
	let Ok(config) = fs::read_to_string(gitdir.join("config")) else {
		return false;
	};
	config_has_sha1_object_format(&config)
}

fn config_has_sha1_object_format(config: &str) -> bool {
	let lower = config.to_ascii_lowercase();
	lower.contains("objectformat") && lower.contains("sha1")
}

fn stale_store_path(store: &Path) -> PathBuf {
	let parent = store.parent().unwrap_or_else(|| Path::new("."));
	let name = store
		.file_name()
		.map(|name| name.to_string_lossy().into_owned())
		.unwrap_or_else(|| "store".to_owned());
	let stamp = unix_millis();
	for attempt in 0u64..1_000 {
		let suffix = if attempt == 0 {
			String::new()
		} else {
			format!("-{attempt}")
		};
		let candidate = parent.join(format!("{name}.stale-{stamp}{suffix}"));
		if fs::symlink_metadata(&candidate).is_err() {
			return candidate;
		}
	}
	parent.join(format!("{name}.stale-{stamp}-overflow"))
}

fn init_store(store: &Path, workspace_root: &Path) -> Result<()> {
	let gitdir = store.join("gitdir");
	fs::create_dir_all(gitdir.join("objects/info"))?;
	fs::create_dir_all(gitdir.join("objects/pack"))?;
	fs::create_dir_all(gitdir.join("refs/heads"))?;
	fs::create_dir_all(gitdir.join("refs/aragent/checkpoints"))?;
	fs::write(gitdir.join("HEAD"), "ref: refs/heads/main\n")?;
	fs::write(
		gitdir.join("config"),
		"[core]\n\trepositoryformatversion = 1\n\tbare = true\n\tfilemode = \
		 true\n\tlogallrefupdates = false\n[extensions]\n\tobjectFormat = sha1\n",
	)?;
	let meta = format!(
		"{{\n  \"version\": 1,\n  \"workspace\": \"{}\"\n}}\n",
		json_escape(&workspace_root.to_string_lossy())
	);
	atomic_write(&store.join("meta.json"), meta.as_bytes())?;
	atomic_write(&store.join("index.shadow"), format!("{INDEX_HEADER}\n").as_bytes())?;
	Ok(())
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
	// A symlinked destination (e.g. `.git/config` linked elsewhere)
	// must be written through to its target, not replaced by a
	// regular file.
	let resolved;
	let path = match fs::symlink_metadata(path) {
		Ok(meta) if meta.file_type().is_symlink() => {
			resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
			resolved.as_path()
		},
		_ => path,
	};
	let existing_perms = fs::metadata(path).ok().map(|meta| meta.permissions());
	let parent = path.parent().unwrap_or_else(|| Path::new("."));
	let name = path
		.file_name()
		.map(|name| name.to_string_lossy().into_owned())
		.unwrap_or_else(|| "tmp".to_owned());
	let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
	let temp = parent.join(format!(".{name}.tmp-{}-{counter}", std::process::id()));
	let result = (|| -> Result<()> {
		let mut file = fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.open(&temp)?;
		if let Some(perms) = existing_perms {
			// Keep a 0600 `.git/config` (credentials in remote URLs)
			// restrictive across the temp+rename replacement.
			file.set_permissions(perms)?;
		}
		file.write_all(bytes)?;
		file.sync_all()?;
		drop(file);
		fs::rename(&temp, path)?;
		Ok(())
	})();
	if result.is_err() {
		let _ = fs::remove_file(&temp);
	}
	result
}

fn json_escape(input: &str) -> String {
	let mut out = String::with_capacity(input.len());
	for ch in input.chars() {
		match ch {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			ch if (ch as u32) < 0x20 => {
				out.push_str(&format!("\\u{:04x}", ch as u32));
			},
			ch => out.push(ch),
		}
	}
	out
}

fn parse_meta_workspace(text: &str) -> Option<String> {
	let key = "\"workspace\"";
	let start = text.find(key)? + key.len();
	let rest = text[start..].trim_start();
	let rest = rest.strip_prefix(':')?.trim_start();
	let rest = rest.strip_prefix('"')?;
	let mut out = String::new();
	let mut chars = rest.chars();
	while let Some(ch) = chars.next() {
		match ch {
			'"' => return Some(out),
			'\\' => match chars.next()? {
				'"' => out.push('"'),
				'\\' => out.push('\\'),
				'/' => out.push('/'),
				'b' => out.push('\u{8}'),
				'f' => out.push('\u{c}'),
				'n' => out.push('\n'),
				'r' => out.push('\r'),
				't' => out.push('\t'),
				'u' => {
					let mut code = String::new();
					for _ in 0..4 {
						code.push(chars.next()?);
					}
					let value = u32::from_str_radix(&code, 16).ok()?;
					out.push(char::from_u32(value)?);
				},
				_ => return None,
			},
			ch => out.push(ch),
		}
	}
	None
}

fn unix_millis() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		path::{Path, PathBuf},
		process::Command,
		time::{Duration, SystemTime, UNIX_EPOCH},
	};

	use tempfile::TempDir;

	use super::*;

	fn fixture() -> (TempDir, TempDir, PathBuf) {
		let app_data = TempDir::new().unwrap();
		let workspace = TempDir::new().unwrap();
		let root = workspace.path().to_owned();
		(app_data, workspace, root)
	}

	fn write(root: &Path, relative: &str, content: &[u8]) {
		let path = root.join(relative);
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent).unwrap();
		}
		fs::write(&path, content).unwrap();
	}

	fn set_mtime(path: &Path, time: SystemTime) {
		let file = fs::OpenOptions::new().write(true).open(path).unwrap();
		file.set_modified(time).unwrap();
	}

	fn fixed_time(seconds: u64) -> SystemTime {
		UNIX_EPOCH + Duration::from_secs(seconds)
	}

	fn tree_blob_ids(shadow: &ShadowRepo, tree_hex: &str) -> Vec<String> {
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(tree_hex.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let mut out = Vec::new();
		for entry in index.entries() {
			out.push(entry.id.to_hex().to_string());
		}
		out.sort();
		out
	}

	fn loose_object_path(shadow: &ShadowRepo, oid_hex: &str) -> PathBuf {
		shadow
			.gitdir()
			.join("objects")
			.join(&oid_hex[..2])
			.join(&oid_hex[2..])
	}

	#[test]
	fn capture_without_git_dir_and_env_exclusions() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "src/main.rs", b"fn main() {}\n");
		write(&root, ".env", b"SECRET=1\n");
		write(&root, ".env.local", b"SECRET=2\n");
		write(&root, ".env.example", b"SECRET=\n");
		write(&root, ".gitignore", b"target/\n*.log\n");
		write(&root, "target/debug.bin", b"ignored");
		write(&root, "debug.log", b"ignored");
		write(&root, "keep.txt", b"kept");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		assert!(!root.join(".git").exists());
		assert!(shadow.gitdir().join("config").is_file());
		assert!(!shadow.gitdir().join("objects/info/alternates").exists());
		let config = fs::read_to_string(shadow.gitdir().join("config")).unwrap();
		assert!(config.contains("objectFormat = sha1"));
		let captured = shadow.capture("session", 1).unwrap();
		assert_eq!(captured.files, 4, "src/main.rs, .gitignore, .env.example, keep.txt");
		let preview = shadow
			.shadow_diff_preview(&captured.token, &captured.token)
			.unwrap();
		assert!(preview.diff.is_empty());
		assert!(!preview.truncated);
		let tree_hex = captured.tree;
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(tree_hex.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"src/main.rs".to_owned()));
		assert!(names.contains(&".env.example".to_owned()));
		assert!(!names.contains(&".env".to_owned()));
		assert!(!names.contains(&".env.local".to_owned()));
		assert!(!names.contains(&"debug.log".to_owned()));
		assert!(!names.contains(&"target/debug.bin".to_owned()));
	}

	#[test]
	fn ignored_directory_is_not_traversed() {
		let (app_data, _workspace, root) = fixture();
		write(&root, ".gitignore", b"target/\n");
		write(&root, "keep.txt", b"kept");
		write(&root, "target/junk.txt", b"ignored");
		// Marker only a walker descending into `target/` can
		// observe: a nested repository inside the ignored tree.
		write(&root, "target/inner/.git/HEAD", b"ref: refs/heads/main\n");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let captured = shadow.capture("session", 1).unwrap();
		assert!(
			captured.skipped_nested_repos.is_empty(),
			"ignored dir must be pruned, not walked: {:?}",
			captured.skipped_nested_repos
		);
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"keep.txt".to_owned()));
		assert!(!names.contains(&"target/junk.txt".to_owned()));
	}

	#[test]
	fn tracked_file_under_ignored_dir_is_still_captured() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "target/tracked.txt", b"tracked");
		write(&root, "target/junk.txt", b"ignored");
		for args in [vec!["init", "-q"], vec!["add", "-f", "target/tracked.txt"]] {
			let status = Command::new("git")
				.current_dir(&root)
				.args(&args)
				.status()
				.unwrap();
			assert!(status.success());
		}
		write(&root, ".gitignore", b"target/\n");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let captured = shadow.capture("session", 1).unwrap();
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(
			names.contains(&"target/tracked.txt".to_owned()),
			"tracked files survive an ignored parent dir: {names:?}"
		);
		assert!(!names.contains(&"target/junk.txt".to_owned()));
	}

	#[test]
	fn gitignore_matcher_anchors_negation_and_dir_only() {
		let rules = parse_gitignore("/foo\n*.log\n!important.log\nbuild/out\ndata/\n", "");
		assert!(is_ignored("foo", &rules, false));
		assert!(!is_ignored("sub/foo", &rules, false), "leading slash anchors to base");
		assert!(is_ignored("sub/deep/x.log", &rules, false));
		assert!(!is_ignored("important.log", &rules, false), "last matching rule wins");
		assert!(!is_ignored("sub/important.log", &rules, false));
		assert!(is_ignored("build/out/app.bin", &rules, false), "slash pattern covers subtree");
		assert!(!is_ignored("x/build/out", &rules, false), "embedded slash anchors");
		assert!(is_ignored("data", &rules, true));
		assert!(!is_ignored("data", &rules, false), "dir_only must not match a file");
		assert!(is_ignored("data/file.txt", &rules, false));
		let nested = parse_gitignore("/secret.txt\n", "sub/");
		assert!(is_ignored("sub/secret.txt", &nested, false));
		assert!(!is_ignored("sub/inner/secret.txt", &nested, false), "anchored to sub/");
		assert!(!is_ignored("secret.txt", &nested, false), "nested rules stay scoped");
	}

	#[test]
	fn nested_git_repo_is_skipped_and_reported_and_external_symlink_skipped() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "top.txt", b"top");
		write(&root, "nested/readme.txt", b"nested");
		write(&root, "nested/.git/HEAD", b"ref: refs/heads/main\n");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let captured = shadow.capture("session", 1).unwrap();
		assert_eq!(captured.skipped_nested_repos, vec!["nested".to_owned()]);
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"top.txt".to_owned()));
		assert!(!names.contains(&"nested/readme.txt".to_owned()));

		#[cfg(unix)]
		{
			let outside = TempDir::new().unwrap();
			write(outside.path(), "outside.txt", b"outside");
			std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
			std::os::unix::fs::symlink(root.join("nested"), root.join("link-to-nested")).unwrap();
			let captured2 = shadow.capture("session", 2).unwrap();
			assert_eq!(captured2.skipped_external_symlinks, 1);
			let repo = shadow.open_shadow_gix().unwrap();
			let tree = gix::ObjectId::from_hex(captured2.tree.as_bytes()).unwrap();
			let index = repo.index_from_tree(&tree).unwrap();
			let names: Vec<String> = index
				.entries()
				.iter()
				.map(|entry| entry.path(&index).to_str_lossy().into_owned())
				.collect();
			assert!(!names.contains(&"escape".to_owned()));
			assert!(names.contains(&"link-to-nested".to_owned()));
		}
	}

	#[test]
	fn unchanged_file_reuses_cached_oid_and_racy_edit_rehashes() {
		let (app_data, _workspace, root) = fixture();
		let file = root.join("a.txt");
		write(&root, "a.txt", b"aaaa");
		set_mtime(&file, fixed_time(1_000));
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let first = shadow.capture("session", 1).unwrap();
		assert_eq!(first.cache_misses, 1);
		assert_eq!(first.cache_hits, 0);
		let second = shadow.capture("session", 2).unwrap();
		assert_eq!(second.cache_hits, 1);
		assert_eq!(second.cache_misses, 0);
		assert_eq!(second.tree, first.tree);

		// Simulate a file edited in the same timestamp tick as index.shadow:
		// cache tuple matches but strict mtime < index_mtime fails.
		let index_path = shadow.index_path();
		set_mtime(&index_path, fixed_time(1_000));
		write(&root, "a.txt", b"bbbb");
		set_mtime(&file, fixed_time(1_000));
		let third = shadow.capture("session", 3).unwrap();
		assert_eq!(third.cache_hits, 0);
		assert_eq!(third.cache_misses, 1);
		assert_ne!(third.tree, first.tree);
	}

	#[test]
	fn chmod_executable_rehashes() {
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let (app_data, _workspace, root) = fixture();
			let file = root.join("run.sh");
			write(&root, "run.sh", b"#!/bin/sh\n");
			set_mtime(&file, fixed_time(1_000));
			let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
			let first = shadow.capture("session", 1).unwrap();
			assert_eq!(first.cache_misses, 1);
			let mut permissions = fs::metadata(&file).unwrap().permissions();
			permissions.set_mode(0o755);
			fs::set_permissions(&file, permissions).unwrap();
			set_mtime(&file, fixed_time(1_000));
			let second = shadow.capture("session", 2).unwrap();
			assert_eq!(second.cache_misses, 1);
			assert_ne!(second.tree, first.tree);
		}
	}

	#[test]
	fn large_file_and_untracked_binary_limits() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "small.txt", b"small");
		write(&root, "huge.bin", &vec![b'x'; 2 * 1024 * 1024 + 1]);
		write(&root, "big.bin", &{
			let mut bytes = vec![b'x'; 1024 * 1024 + 16];
			bytes[0] = 0;
			bytes
		});
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let limits = ShadowLimits { max_file_mb: 2, ..ShadowLimits::default() };
		let captured = shadow.capture_with_limits("session", 1, &limits).unwrap();
		assert_eq!(captured.skipped_large_files, 1);
		assert_eq!(captured.skipped_untracked_binaries, 1);
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert_eq!(names, vec!["small.txt".to_owned()]);
	}

	#[test]
	fn tracked_binary_above_untracked_threshold_is_included() {
		let (app_data, _workspace, root) = fixture();
		let mut bytes = vec![b'x'; 1_024 * 1_024 + 32];
		bytes[0] = 0;
		write(&root, "big.bin", &bytes);
		for args in [vec!["init", "-q"], vec!["add", "big.bin"]] {
			let status = Command::new("git")
				.current_dir(&root)
				.args(&args)
				.status()
				.unwrap();
			assert!(status.success());
		}
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let captured = shadow.capture("session", 1).unwrap();
		assert_eq!(captured.skipped_untracked_binaries, 0);
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"big.bin".to_owned()));
	}

	#[test]
	fn diff_preview_truncates_at_utf8_boundary() {
		let (app_data, _workspace, root) = fixture();
		let mut text = String::new();
		for line in 0..5_000 {
			text.push_str(&format!("line {line} --> content value here\n"));
		}
		write(&root, "big.txt", text.as_bytes());
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let first = shadow.capture("session", 1).unwrap();
		let mut changed = String::new();
		for line in 0..5_000 {
			changed.push_str(&format!("line {line} --> changed value here\n"));
		}
		write(&root, "big.txt", changed.as_bytes());
		let second = shadow.capture("session", 2).unwrap();
		let preview = shadow
			.shadow_diff_preview(&first.token, &second.token)
			.unwrap();
		assert!(preview.truncated);
		assert!(preview.diff.len() <= DIFF_PREVIEW_LIMIT);
		assert!(preview.diff.is_char_boundary(preview.diff.len()));
		assert!(preview.diff.contains("diff --git"));
	}

	#[test]
	fn prune_removes_old_refs_and_unreachable_loose_objects() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "a.txt", b"old-unique-content");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let old = shadow.capture("session-a", 1).unwrap();
		let old_blobs = tree_blob_ids(&shadow, &old.tree);
		write(&root, "a.txt", b"new-unique-content");
		let new = shadow.capture("session-a", 2).unwrap();
		let new_blobs = tree_blob_ids(&shadow, &new.tree);
		assert_ne!(old_blobs, new_blobs);
		let old_blob = old_blobs
			.iter()
			.find(|id| !new_blobs.contains(id))
			.unwrap()
			.clone();
		let new_blob = new_blobs
			.iter()
			.find(|id| !old_blobs.contains(id))
			.unwrap()
			.clone();
		assert!(loose_object_path(&shadow, &old_blob).exists());
		assert!(loose_object_path(&shadow, &new_blob).exists());
		let report = shadow.shadow_prune_with_grace(1, Duration::ZERO).unwrap();
		assert_eq!(report.refs_removed, 1);
		assert!(report.objects_removed >= 1);
		assert!(!loose_object_path(&shadow, &old_blob).exists());
		assert!(loose_object_path(&shadow, &new_blob).exists());
		assert!(!shadow.gitdir().join(&old.token).exists());
		assert!(shadow.gitdir().join(&new.token).exists());
	}

	#[test]
	fn restore_diff_scoped_preserves_pre_checkpoint_untracked_and_rolls_back_new_files() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "tracked.txt", b"v1");
		write(&root, "pre-untracked.txt", b"pre");
		write(&root, ".env", b"SECRET=keep\n");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let checkpoint = shadow.capture("session", 1).unwrap();
		write(&root, "tracked.txt", b"v2");
		write(&root, "pre-untracked.txt", b"pre-changed");
		write(&root, ".env", b"SECRET=changed\n");
		write(&root, "created-after.txt", b"new");
		let report = shadow.restore_diff_scoped(&checkpoint.token).unwrap();
		assert_eq!(report.deleted_files, 1);
		assert_eq!(fs::read(&root.join("tracked.txt")).unwrap(), b"v1");
		assert_eq!(fs::read(&root.join("pre-untracked.txt")).unwrap(), b"pre");
		assert_eq!(fs::read(&root.join(".env")).unwrap(), b"SECRET=changed\n");
		assert!(!root.join("created-after.txt").exists());

		// The safety snapshot still contains the post-checkpoint state.
		let safety_token = report.safety_ref;
		let safety_text = fs::read_to_string(shadow.gitdir().join(&safety_token)).unwrap();
		let safety_tree = safety_text.trim();
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(safety_tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"created-after.txt".to_owned()));
		let created_blob = index
			.entries()
			.iter()
			.find(|entry| entry.path(&index).to_str_lossy().as_ref() == "created-after.txt")
			.unwrap()
			.id;
		let blob = repo
			.find_object(created_blob)
			.unwrap()
			.try_into_blob()
			.unwrap();
		assert_eq!(blob.data, b"new");
	}

	#[test]
	fn restore_failure_auto_rolls_back_to_safety_snapshot() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "a.txt", b"a1");
		write(&root, "z.txt", b"z1");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let checkpoint = shadow.capture("session", 1).unwrap();
		write(&root, "a.txt", b"a-before-restore");
		fs::remove_file(root.join("z.txt")).unwrap();
		fs::create_dir_all(root.join("z.txt")).unwrap();
		write(&root, "z.txt/.env", b"ignored-keeps-dir");
		let result = shadow.restore_diff_scoped(&checkpoint.token);
		assert!(result.is_err());
		assert_eq!(
			fs::read(&root.join("a.txt")).unwrap(),
			b"a-before-restore",
			"failed restore must roll back already-written files"
		);
		assert!(root.join("z.txt").is_dir());
		assert_eq!(fs::read(&root.join("z.txt/.env")).unwrap(), b"ignored-keeps-dir");
	}

	#[test]
	fn user_git_is_untouched() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "tracked.txt", b"hello");
		let status = Command::new("git")
			.current_dir(&root)
			.args(["init", "-q"])
			.status()
			.unwrap();
		assert!(status.success());
		let status = Command::new("git")
			.current_dir(&root)
			.args(["add", "tracked.txt"])
			.status()
			.unwrap();
		assert!(status.success());
		fn snapshot_git(git_dir: &Path) -> Vec<(String, Vec<u8>, SystemTime)> {
			fn visit(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>, SystemTime)>) {
				let mut entries: Vec<_> = fs::read_dir(dir)
					.unwrap()
					.map(|entry| entry.unwrap())
					.collect();
				entries.sort_by_key(|entry| entry.file_name());
				for entry in entries {
					let path = entry.path();
					let meta = fs::symlink_metadata(&path).unwrap();
					if meta.file_type().is_dir() {
						visit(root, &path, out);
					} else if meta.file_type().is_file() {
						let rel = path
							.strip_prefix(root)
							.unwrap()
							.to_string_lossy()
							.into_owned();
						out.push((rel, fs::read(&path).unwrap(), meta.modified().unwrap()));
					}
				}
			}
			let mut out = Vec::new();
			visit(git_dir, git_dir, &mut out);
			out
		}
		let git_dir = root.join(".git");
		let before = snapshot_git(&git_dir);
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let capture = shadow.capture("session", 1).unwrap();
		write(&root, "tracked.txt", b"changed");
		let capture2 = shadow.capture("session", 2).unwrap();
		shadow
			.shadow_diff_preview(&capture.token, &capture2.token)
			.unwrap();
		shadow.shadow_prune_with_grace(1, Duration::ZERO).unwrap();
		let after = snapshot_git(&git_dir);
		assert_eq!(before.len(), after.len());
		for (before_item, after_item) in before.iter().zip(after.iter()) {
			assert_eq!(before_item.0, after_item.0);
			assert_eq!(before_item.1, after_item.1);
			assert_eq!(before_item.2, after_item.2, "user .git file mtime changed: {}", before_item.0);
		}
	}

	#[test]
	fn excludes_and_worktree_preview_report_nested_and_delete_session_refs() {
		let (app_data, _workspace, root) = fixture();
		write(&root, "keep.txt", b"keep");
		write(&root, "dist/app.js", b"built");
		write(&root, "nested/.git/HEAD", b"ref: refs/heads/main\n");
		write(&root, "nested/file.txt", b"nested");
		let shadow = ShadowRepo::open_or_init(app_data.path(), &root).unwrap();
		let limits = ShadowLimits { excludes: vec!["dist/".to_owned()], ..ShadowLimits::default() };
		let captured = shadow.capture_with_limits("session-a", 1, &limits).unwrap();
		let repo = shadow.open_shadow_gix().unwrap();
		let tree = gix::ObjectId::from_hex(captured.tree.as_bytes()).unwrap();
		let index = repo.index_from_tree(&tree).unwrap();
		let names: Vec<String> = index
			.entries()
			.iter()
			.map(|entry| entry.path(&index).to_str_lossy().into_owned())
			.collect();
		assert!(names.contains(&"keep.txt".to_owned()));
		assert!(!names.contains(&"dist/app.js".to_owned()));
		write(&root, "keep.txt", b"changed");
		let preview = shadow
			.shadow_diff_preview_worktree_full(&captured.token, &limits)
			.unwrap();
		assert!(preview.diff.diff.contains("keep.txt"));
		assert_eq!(preview.skipped_nested_repos, vec!["nested".to_owned()]);
		shadow.capture_with_limits("session-b", 1, &limits).unwrap();
		let removed = shadow.delete_session_refs("session-a").unwrap();
		assert_eq!(removed, 1);
		assert!(!shadow.gitdir().join(&captured.token).exists());
		assert!(
			shadow
				.gitdir()
				.join("refs/aragent/checkpoints/session-b/1")
				.exists()
		);
		assert!(shadow.delete_session_refs("bad/session").is_err());
	}

	#[test]
	fn collision_moves_store_to_stale_and_reinitialises() {
		let app_data = TempDir::new().unwrap();
		let workspace_a = TempDir::new().unwrap();
		let workspace_b = TempDir::new().unwrap();
		let shadow_a = ShadowRepo::open_or_init(app_data.path(), workspace_a.path()).unwrap();
		assert!(shadow_a.store_dir().exists());
		let store_dir = shadow_a.store_dir().to_owned();
		// Simulate a hash collision: valid store metadata pointing at a
		// different workspace would be detected as invalid for workspace_b.
		write(workspace_b.path(), "b.txt", b"b");
		let sibling = workspace_b.path().join("other");
		fs::create_dir_all(&sibling).unwrap();
		let inline_store = app_data
			.path()
			.join("checkpoints")
			.join(workspace_hash(&fs::canonicalize(workspace_b.path()).unwrap()));
		if inline_store != store_dir {
			// Normal path: each workspace has a distinct store.
			let shadow_b = ShadowRepo::open_or_init(app_data.path(), workspace_b.path()).unwrap();
			assert_ne!(shadow_a.store_dir(), shadow_b.store_dir());
		}
		// Force meta mismatch in workspace_a's store and ensure reinit moves it.
		let meta_path = store_dir.join("meta.json");
		fs::write(&meta_path, "{\"version\":1,\"workspace\":\"/definitely/other\"}\n").unwrap();
		let reopened = ShadowRepo::open_or_init(app_data.path(), workspace_a.path()).unwrap();
		assert_eq!(reopened.store_dir(), store_dir);
		assert!(
			fs::read_to_string(store_dir.join("meta.json"))
				.unwrap()
				.contains(
					&workspace_a
						.path()
						.canonicalize()
						.unwrap()
						.to_string_lossy()
						.to_string()
				)
		);
		let stale: Vec<_> = fs::read_dir(app_data.path().join("checkpoints"))
			.unwrap()
			.filter_map(Result::ok)
			.filter(|entry| entry.file_name().to_string_lossy().contains(".stale-"))
			.collect();
		assert_eq!(stale.len(), 1);
	}
}
