//! Per-workspace bundle cache behind [`WorkspaceResolver`].
//!
//! The manager owns a strict allowlist: only roots explicitly
//! registered at construction (the bridge seeds the canonical initial
//! `workspace_dir` from JNI, and tests/future hosts may register more)
//! can ever resolve. Registration canonicalizes each root once;
//! resolution validates the request lexically (empty/NUL/relative,
//! except the create-only `""`/`"default"` default alias) *before* any
//! filesystem touch, canonicalizes the candidate, and exact-matches
//! it against the allowlist — a rejected path is never mkdir'd.
//!
//! The cache is bounded by a host-profile workspace cap with LRU
//! eviction. The most recently resolved workspace is the active one
//! (the engine runs a single active session) and is pinned: eviction
//! always takes the oldest non-active entry. Evicted bundles are
//! snapshotted out under the lock, then their eval kernels are disposed
//! after the lock is dropped, so disposal never blocks (or deadlocks
//! against) concurrent resolution. The create path (`resolve_create`)
//! instead returns evicted kernels to the host for disposal after it
//! closes the active session, so a still-live actor's kernel is never
//! torn down underneath it.

use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};

use aragent_engine::{
	ApiError, ArtifactStore, FileSearch, InternalUrlRouter, Result, Shell, Workspace,
	WorkspaceBundle, WorkspaceResolver,
};
use async_trait::async_trait;
use pi_vcs::git::ShadowLimits;

use crate::{
	artifacts::FsArtifactStore, eval_kernel::AndroidEvalKernel, file_search::WalkerFileSearch,
	git::AndroidGitPort, io_error, paths::ContainedRoot, shell::PiShellAdapter,
	workspace::AppPrivateWorkspace,
};

/// Shadow checkpoint settings shared by every git port the manager builds.
#[derive(Debug, Clone)]
struct ShadowSettings {
	app_data_dir:          Option<PathBuf>,
	limits:                ShadowLimits,
	max_turns_per_session: usize,
}

impl Default for ShadowSettings {
	fn default() -> Self {
		Self {
			app_data_dir:          None,
			limits:                ShadowLimits::default(),
			max_turns_per_session: 50,
		}
	}
}

impl ShadowSettings {
	fn apply(&self, port: AndroidGitPort) -> AndroidGitPort {
		let port = match &self.app_data_dir {
			Some(dir) => port.with_shadow_dir(dir.clone()),
			None => port,
		};
		port
			.with_shadow_limits(self.limits.clone())
			.with_max_turns_per_session(self.max_turns_per_session)
	}
}

/// Shell timeout the bridge has always used for the seeded workspace
/// (`Bridge::new` passes 300_000 ms); per-workspace bundles keep it.
const SHELL_TIMEOUT_MS: u64 = 300_000;

fn unsupported_workspace() -> ApiError {
	ApiError::invalid_request("unsupported workspace")
}

fn clone_bundle(bundle: &WorkspaceBundle) -> WorkspaceBundle {
	WorkspaceBundle {
		workspace_id:   bundle.workspace_id.clone(),
		workspace:      Arc::clone(&bundle.workspace),
		shell:          Arc::clone(&bundle.shell),
		file_search:    Arc::clone(&bundle.file_search),
		eval_kernel:    bundle.eval_kernel.clone(),
		git:            Arc::clone(&bundle.git),
		artifact_store: Arc::clone(&bundle.artifact_store),
		internal_urls:  Arc::clone(&bundle.internal_urls),
	}
}

/// Build the four ports for one allowlisted root, in the bridge's
/// established order: workspace first (creates the root + temp dir),
/// then the shell adapter, then file search, then the kernel (whose
/// bundled `libaragent_py.so` resolution is independent of the shell).
fn build_bundle(
	root: &Path,
	artifacts: Arc<FsArtifactStore>,
	user_context_dir: Option<PathBuf>,
	cache_dir: Option<PathBuf>,
	max_output_bytes: usize,
	git_bin: Option<&Path>,
	shadow: &ShadowSettings,
) -> Result<WorkspaceBundle> {
	let app_workspace =
		AppPrivateWorkspace::with_user_context_dir(root.to_path_buf(), user_context_dir)?;
	let app_workspace = match cache_dir {
		Some(dir) => app_workspace.with_cache_dir(dir),
		None => app_workspace,
	};
	let workspace: Arc<dyn Workspace> = Arc::new(app_workspace);
	let workspace_id = workspace
		.root()
		.map(|path| path.to_string_lossy().into_owned())
		.unwrap_or_else(|| root.to_string_lossy().into_owned());
	let shell: Arc<dyn Shell> =
		Arc::new(PiShellAdapter::new(root.to_path_buf(), SHELL_TIMEOUT_MS, max_output_bytes)?);
	let file_search: Arc<dyn FileSearch> = Arc::new(WalkerFileSearch::new(root.to_path_buf())?);
	let eval_kernel: Option<Arc<dyn aragent_engine::EvalKernelPort>> = Some(Arc::new(
		AndroidEvalKernel::new(crate::shell::resolve_bundled_python3(), root.to_path_buf()),
	));
	let git: Arc<dyn aragent_engine::GitPort> =
		Arc::new(shadow.apply(AndroidGitPort::new_with_git_bin(
			root.to_path_buf(),
			git_bin.map(Path::to_path_buf),
		)));
	let artifact_store: Arc<dyn ArtifactStore> = artifacts.clone();
	let internal_urls: Arc<InternalUrlRouter> =
		Arc::new(InternalUrlRouter::with_artifact(artifact_store.clone()));
	Ok(WorkspaceBundle {
		workspace_id,
		workspace,
		shell,
		file_search,
		eval_kernel,
		git,
		artifact_store,
		internal_urls,
	})
}

/// Canonicalize a root being *registered* by the host. Registration is
/// trusted host configuration (unlike a resolve request), so a missing
/// directory is created — mirroring `AppPrivateWorkspace` — but only
/// after lexical validation, and the stored root is the canonical one.
fn canonical_registered_root(root: &Path) -> Result<PathBuf> {
	let text = root.to_str().unwrap_or_default();
	if text.is_empty() || text.contains('\0') || !root.is_absolute() {
		return Err(unsupported_workspace());
	}
	std::fs::create_dir_all(root).map_err(io_error)?;
	Ok(ContainedRoot::new(root)
		.map_err(io_error)?
		.root()
		.to_path_buf())
}

struct CacheEntry {
	bundle: WorkspaceBundle,
}

#[derive(Default)]
struct CacheState {
	/// LRU first, MRU (most recently resolved) last.
	entries: Vec<CacheEntry>,
	/// The workspace of the single active session: always the MRU
	/// entry, and never chosen for eviction.
	active:  Option<String>,
}

/// [`WorkspaceResolver`] over the Android adapters. Construct with
/// [`WorkspaceManager::new`] (one seeded root, as the bridge does) or
/// [`WorkspaceManager::with_roots`] (several registered roots; the
/// first is the default for `""`/`"default"` creates).
pub struct WorkspaceManager {
	roots:                 Vec<PathBuf>,
	artifacts:             Arc<FsArtifactStore>,
	user_context_dir:      Option<PathBuf>,
	/// Host private cache dir for hook payload staging in every
	/// bundle workspace; `None` keeps staging unavailable.
	cache_dir:             Option<PathBuf>,
	max_output_bytes:      usize,
	/// Explicit git binary from the startup effective config; `None`
	/// keeps env/default `git` resolution.
	git_bin:               Option<PathBuf>,
	/// Private shadow checkpoint store settings (`[checkpoints]`).
	shadow:                ShadowSettings,
	/// Host-profile cache cap (2 low-RAM, 4 high-RAM). Each bundle pins
	/// a shell session and (lazily) an eval-kernel registry; the active
	/// workspace is never evicted.
	max_cached_workspaces: usize,
	cache:                 Mutex<CacheState>,
}

impl WorkspaceManager {
	pub fn new(
		initial_root: PathBuf,
		sessions_dir: PathBuf,
		user_context_dir: Option<PathBuf>,
		max_output_bytes: usize,
		max_cached_workspaces: usize,
	) -> Result<Self> {
		Self::with_roots(
			vec![initial_root],
			sessions_dir,
			user_context_dir,
			max_output_bytes,
			max_cached_workspaces,
		)
	}

	pub fn with_roots(
		roots: Vec<PathBuf>,
		sessions_dir: PathBuf,
		user_context_dir: Option<PathBuf>,
		max_output_bytes: usize,
		max_cached_workspaces: usize,
	) -> Result<Self> {
		if roots.is_empty() {
			return Err(unsupported_workspace());
		}
		let mut canonical_roots: Vec<PathBuf> = Vec::new();
		for root in &roots {
			let canonical = canonical_registered_root(root)?;
			if !canonical_roots.contains(&canonical) {
				canonical_roots.push(canonical);
			}
		}
		Ok(Self {
			roots: canonical_roots,
			artifacts: Arc::new(FsArtifactStore::new(sessions_dir)),
			user_context_dir,
			cache_dir: None,
			max_output_bytes,
			git_bin: None,
			shadow: ShadowSettings::default(),
			max_cached_workspaces,
			cache: Mutex::new(CacheState::default()),
		})
	}

	/// Seed the host private cache dir for hook payload staging in
	/// every bundle workspace built by this manager.
	#[must_use]
	pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
		self.cache_dir = Some(cache_dir);
		self
	}

	/// Seed the explicit git binary for every bundle git port built by
	/// this manager (startup effective config).
	#[must_use]
	pub fn with_git_bin(mut self, git_bin: Option<PathBuf>) -> Self {
		self.git_bin = git_bin;
		self
	}

	/// Seed the app-data base dir for shadow checkpoints
	/// (`<dir>/checkpoints/<workspace_hash>/`). Without it checkpoint
	/// operations report `Unavailable` instead of touching `.git`.
	#[must_use]
	pub fn with_shadow_dir(mut self, app_data_dir: PathBuf) -> Self {
		self.shadow.app_data_dir = Some(app_data_dir);
		self
	}

	/// Seed shadow capture limits from the effective config.
	#[must_use]
	pub fn with_shadow_limits(mut self, limits: ShadowLimits) -> Self {
		self.shadow.limits = limits;
		self
	}

	/// Seed the per-session shadow checkpoint retention cap.
	#[must_use]
	pub fn with_max_turns_per_session(mut self, max_turns_per_session: usize) -> Self {
		self.shadow.max_turns_per_session = max_turns_per_session.max(1);
		self
	}

	/// Seed shadow checkpoint storage and capture limits from the
	/// effective config (`[checkpoints]`). The store lives under
	/// `<app_data_dir>/checkpoints/<workspace_hash>/`.
	#[must_use]
	pub fn with_checkpoints_config(
		mut self,
		app_data_dir: PathBuf,
		config: &aragent_engine::AppConfig,
	) -> Self {
		self.shadow.app_data_dir = Some(app_data_dir);
		self.shadow.limits = ShadowLimits {
			max_file_mb: config.checkpoints_max_file_mb,
			excludes: config.checkpoints_excludes.clone(),
			..ShadowLimits::default()
		};
		self.shadow.max_turns_per_session = config.checkpoints_max_turns_per_session.max(1);
		self
	}

	/// Synchronous default bundle for hosts that must wire fallback
	/// ports before their async runtime exists (the bridge passes
	/// these to `AppHost::new_with_extra`; the resolver supersedes
	/// them once installed). Called once at construction, when the
	/// cache is empty, so eviction disposal cannot arise here; later
	/// calls are cache hits.
	pub fn initial_bundle(&self) -> Result<WorkspaceBundle> {
		let root = self
			.roots
			.first()
			.cloned()
			.ok_or_else(unsupported_workspace)?;
		let (bundle, _evicted) = self.bundle_for_root(&root)?;
		Ok(bundle)
	}

	/// Resolve a create request to its allowlisted canonical root:
	/// `""`/`"default"` select the seeded default; anything else must
	/// be an absolute path canonicalizing exactly to a registered
	/// root. Validation happens before any filesystem side effect
	/// beyond the read-only canonicalize.
	fn root_for(&self, requested: &str) -> Result<PathBuf> {
		if requested.is_empty() || requested == "default" {
			return self
				.roots
				.first()
				.cloned()
				.ok_or_else(unsupported_workspace);
		}
		if requested.contains('\0') || !Path::new(requested).is_absolute() {
			return Err(unsupported_workspace());
		}
		let canonical = std::fs::canonicalize(requested).map_err(|_| unsupported_workspace())?;
		if self.roots.contains(&canonical) {
			Ok(canonical)
		} else {
			Err(unsupported_workspace())
		}
	}

	/// Cache lookup/build for one allowlisted root, returning the
	/// bundle plus any evicted bundles (disposal is the caller's job,
	/// outside the cache lock). Building happens outside the lock;
	/// a concurrent resolve that wins the race makes the loser return
	/// the winner's bundle and dispose its own unused build.
	fn bundle_for_root(&self, root: &Path) -> Result<(WorkspaceBundle, Vec<WorkspaceBundle>)> {
		let root_id = root.to_string_lossy().into_owned();
		{
			let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
			if let Some(pos) = cache
				.entries
				.iter()
				.position(|e| e.bundle.workspace_id == root_id)
			{
				let entry = cache.entries.remove(pos);
				let bundle = clone_bundle(&entry.bundle);
				cache.entries.push(entry);
				cache.active = Some(root_id);
				return Ok((bundle, Vec::new()));
			}
		}
		let built = build_bundle(
			root,
			Arc::clone(&self.artifacts),
			self.user_context_dir.clone(),
			self.cache_dir.clone(),
			self.max_output_bytes,
			self.git_bin.as_deref(),
			&self.shadow,
		)?;
		let mut evicted = Vec::new();
		let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
		if let Some(pos) = cache
			.entries
			.iter()
			.position(|e| e.bundle.workspace_id == built.workspace_id)
		{
			let entry = cache.entries.remove(pos);
			let bundle = clone_bundle(&entry.bundle);
			cache.entries.push(entry);
			cache.active = Some(built.workspace_id.clone());
			evicted.push(built);
			return Ok((bundle, evicted));
		}
		cache.active = Some(built.workspace_id.clone());
		cache
			.entries
			.push(CacheEntry { bundle: clone_bundle(&built) });
		while cache.entries.len() > self.max_cached_workspaces {
			let active = cache.active.clone();
			let Some(pos) = cache
				.entries
				.iter()
				.position(|e| active.as_ref().is_none_or(|a| a != &e.bundle.workspace_id))
			else {
				break;
			};
			evicted.push(cache.entries.remove(pos).bundle);
		}
		Ok((built, evicted))
	}

	/// Dispose snapshotted kernels; callers must not hold the cache lock.
	async fn dispose_kernels(kernels: Vec<Arc<dyn aragent_engine::EvalKernelPort>>) {
		for kernel in &kernels {
			kernel.dispose_all().await;
		}
	}

	fn cached_kernels(&self) -> Vec<Arc<dyn aragent_engine::EvalKernelPort>> {
		let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
		cache
			.entries
			.iter()
			.filter_map(|entry| entry.bundle.eval_kernel.clone())
			.collect()
	}

	fn cached_git_ports(&self) -> Vec<Arc<dyn aragent_engine::GitPort>> {
		let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
		let cached_ids: Vec<String> = cache
			.entries
			.iter()
			.map(|entry| entry.bundle.workspace_id.clone())
			.collect();
		let mut ports: Vec<Arc<dyn aragent_engine::GitPort>> = cache
			.entries
			.iter()
			.map(|entry| Arc::clone(&entry.bundle.git))
			.collect();
		// An evicted workspace leaves the cache but its sessions may still be
		// deleted; the registered roots are the full allowlist, so build a port
		// for each uncached root to clean its session checkpoint refs too.
		for root in &self.roots {
			let id = root.to_string_lossy().into_owned();
			if !cached_ids.iter().any(|cached| cached == &id) {
				ports.push(Arc::new(
					self
						.shadow
						.apply(AndroidGitPort::new_with_git_bin(root.clone(), self.git_bin.clone())),
				));
			}
		}
		ports
	}
}

#[async_trait]
impl WorkspaceResolver for WorkspaceManager {
	async fn peek_bundle(&self, workspace_id: &str) -> Option<WorkspaceBundle> {
		let root = self.root_for(workspace_id).ok()?;
		let root_id = root.to_string_lossy().into_owned();
		let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
		cache
			.entries
			.iter()
			.find(|entry| entry.bundle.workspace_id == root_id)
			.map(|entry| clone_bundle(&entry.bundle))
	}

	async fn resolve(&self, requested: &str) -> Result<WorkspaceBundle> {
		let (bundle, kernels) = self.resolve_create(requested).await?;
		Self::dispose_kernels(kernels).await;
		Ok(bundle)
	}

	/// Create-path resolution: snapshots the evicted bundles' kernels
	/// out under the lock and returns them without disposing, so the
	/// host can wait for `close_active()` (a still-live actor may own
	/// the evicted workspace's kernel).
	async fn resolve_create(
		&self,
		requested: &str,
	) -> Result<(WorkspaceBundle, Vec<Arc<dyn aragent_engine::EvalKernelPort>>)> {
		let root = self.root_for(requested)?;
		let (bundle, evicted) = self.bundle_for_root(&root)?;
		let kernels: Vec<Arc<dyn aragent_engine::EvalKernelPort>> = evicted
			.iter()
			.filter_map(|entry| entry.eval_kernel.clone())
			.collect();
		Ok((bundle, kernels))
	}

	async fn dispose_session(&self, session_id: &str) {
		// Snapshot under the lock, dispose outside it. Only the owning
		// workspace's kernel retains this session; disposal on the
		// other kernels is a no-op for an unknown session id.
		let kernels = self.cached_kernels();
		let git_ports = self.cached_git_ports();
		for kernel in &kernels {
			kernel.dispose_session(session_id).await;
		}
		// Session-scoped private checkpoint refs live in each workspace's
		// repository; drop only this session's refs (workspaces that are not
		// repositories or do not own the refs are no-ops).
		for git in &git_ports {
			git.dispose_session(session_id).await;
		}
		self.artifacts.dispose_session(session_id).await;
	}

	async fn dispose_all(&self) {
		let kernels = {
			let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
			cache.active = None;
			let entries = std::mem::take(&mut cache.entries);
			entries
				.iter()
				.filter_map(|entry| entry.bundle.eval_kernel.clone())
				.collect::<Vec<Arc<dyn aragent_engine::EvalKernelPort>>>()
		};
		Self::dispose_kernels(kernels).await;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_base() -> PathBuf {
		std::env::temp_dir().join(format!("aragent-wsmgr-{}", aragent_engine::unique_id("t")))
	}

	fn manager_with_roots(roots: &[PathBuf]) -> WorkspaceManager {
		manager_with_cap(roots, 4)
	}

	fn manager_with_cap(roots: &[PathBuf], max_cached_workspaces: usize) -> WorkspaceManager {
		let sessions = roots
			.first()
			.and_then(|root| root.parent())
			.map(|parent| parent.join("sessions"))
			.unwrap_or_else(|| std::env::temp_dir().join("aragent-wsmgr-sessions"));
		WorkspaceManager::with_roots(roots.to_vec(), sessions, None, 262_144, max_cached_workspaces)
			.expect("manager")
	}

	fn cached_ids(manager: &WorkspaceManager) -> Vec<String> {
		manager
			.cache
			.lock()
			.unwrap_or_else(|p| p.into_inner())
			.entries
			.iter()
			.map(|entry| entry.bundle.workspace_id.clone())
			.collect()
	}

	#[tokio::test]
	async fn default_create_aliases_empty_and_default_to_seeded_root() {
		let base = temp_base();
		let root = base.join("proj");
		std::fs::create_dir_all(&root).expect("root");
		let manager = manager_with_roots(&[root.clone()]);
		let canonical = std::fs::canonicalize(&root)
			.expect("canonical")
			.to_string_lossy()
			.into_owned();

		for requested in ["", "default"] {
			let bundle = manager.resolve(requested).await.expect("default resolve");
			assert_eq!(bundle.workspace_id, canonical, "requested={requested:?}");
			assert_eq!(bundle.workspace.root(), Some(Path::new(&canonical)));
		}
		// Both creates return the one cached bundle (Arc-identical ports).
		let first = manager.resolve("").await.expect("first");
		let second = manager.resolve("default").await.expect("second");
		assert!(Arc::ptr_eq(&first.workspace, &second.workspace));
		assert!(Arc::ptr_eq(&first.shell, &second.shell));
		assert_eq!(cached_ids(&manager), vec![canonical]);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn canonicalizes_allowlisted_root_and_rejects_everything_else() {
		let base = temp_base();
		let root = base.join("proj");
		let outside = base.join("outside");
		std::fs::create_dir_all(&root).expect("root");
		std::fs::create_dir_all(&outside).expect("outside");
		let manager = manager_with_roots(&[root.clone()]);
		let canonical = std::fs::canonicalize(&root)
			.expect("canonical")
			.to_string_lossy()
			.into_owned();

		// A non-canonical spelling of the allowlisted root resolves to it.
		let bundle = manager
			.resolve(&format!("{canonical}/./"))
			.await
			.expect("dotted root");
		assert_eq!(bundle.workspace_id, canonical);

		// Strict allowlist: existing but unregistered dirs, subdirs of a
		// registered root, relative paths, and NULs are all rejected with
		// no filesystem side effect (no `.aragent-tmp` mkdir).
		for requested in [
			outside.to_string_lossy().into_owned(),
			format!("{canonical}/sub"),
			"relative/path".to_string(),
			".".to_string(),
			format!("{canonical}\0evil"),
		] {
			// (WorkspaceBundle has no Debug impl, so match instead of expect_err.)
			let error = match manager.resolve(&requested).await {
				Ok(bundle) => panic!("must reject {requested:?}, got {}", bundle.workspace_id),
				Err(error) => error,
			};
			assert_eq!(error.code, aragent_engine::ErrorCode::InvalidRequest, "{requested:?}");
			assert_eq!(error.message, "unsupported workspace", "{requested:?}");
		}
		assert!(!outside.join(".aragent-tmp").exists(), "rejected path must not be mkdir'd");
		assert!(!root.join("sub").exists(), "rejected subdir must not be created");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn legacy_default_header_is_not_aliased_on_open() {
		let base = temp_base();
		let root = base.join("proj");
		std::fs::create_dir_all(&root).expect("root");
		let manager = manager_with_roots(&[root]);

		for stored in ["", "default"] {
			let error = match manager.resolve_open(stored).await {
				Ok(bundle) => panic!("legacy header must fail, got {}", bundle.workspace_id),
				Err(error) => error,
			};
			assert_eq!(error.code, aragent_engine::ErrorCode::InvalidRequest);
			assert_eq!(error.message, "unsupported workspace");
		}
		assert!(cached_ids(&manager).is_empty(), "rejected open must not build a bundle");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn cache_is_bounded_lru_and_pins_active_workspace() {
		let base = temp_base();
		let roots: Vec<PathBuf> = (0..6).map(|i| base.join(format!("ws{i}"))).collect();
		for root in &roots {
			std::fs::create_dir_all(root).expect("root");
		}
		let manager = manager_with_roots(&roots);
		let ids: Vec<String> = roots
			.iter()
			.map(|r| {
				std::fs::canonicalize(r)
					.expect("canonical")
					.to_string_lossy()
					.into_owned()
			})
			.collect();

		for id in &ids[..4] {
			manager.resolve(id).await.expect("resolve");
		}
		assert_eq!(cached_ids(&manager), ids[..4].to_vec());

		// Fifth workspace evicts the oldest (LRU, non-active) entry.
		manager.resolve(&ids[4]).await.expect("resolve fifth");
		assert_eq!(cached_ids(&manager), ids[1..5].to_vec());

		// Touching ws1 makes it MRU/active; the next insert evicts ws2.
		manager.resolve(&ids[1]).await.expect("retouch");
		manager.resolve(&ids[5]).await.expect("resolve sixth");
		let cached = cached_ids(&manager);
		assert_eq!(cached.len(), 4);
		assert_eq!(
			cached,
			vec![ids[3].clone(), ids[4].clone(), ids[1].clone(), ids[5].clone()],
			"ws2 evicted as LRU non-active; touched ws1 and active ws5 pinned"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn cache_cap_follows_host_profile() {
		let base = temp_base();
		let roots: Vec<PathBuf> = (0..4).map(|i| base.join(format!("ws{i}"))).collect();
		for root in &roots {
			std::fs::create_dir_all(root).expect("root");
		}
		let manager = manager_with_cap(&roots, 2);
		let ids: Vec<String> = roots
			.iter()
			.map(|r| {
				std::fs::canonicalize(r)
					.expect("canonical")
					.to_string_lossy()
					.into_owned()
			})
			.collect();
		for id in &ids[..3] {
			manager.resolve(id).await.expect("resolve");
		}
		assert_eq!(cached_ids(&manager), ids[1..3].to_vec(), "low-RAM cap of 2 evicts LRU");
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn resolve_create_returns_evicted_kernels_without_disposing() {
		let base = temp_base();
		let roots: Vec<PathBuf> = (0..3).map(|i| base.join(format!("ws{i}"))).collect();
		for root in &roots {
			std::fs::create_dir_all(root).expect("root");
		}
		let manager = manager_with_cap(&roots, 2);
		let ids: Vec<String> = roots
			.iter()
			.map(|root| {
				std::fs::canonicalize(root)
					.expect("canonical")
					.to_string_lossy()
					.into_owned()
			})
			.collect();
		manager.resolve(&ids[0]).await.expect("resolve 0");
		manager.resolve(&ids[1]).await.expect("resolve 1");

		// Third workspace evicts ws0; its kernel is handed back to the
		// caller for disposal after the active session closes.
		let (bundle, evicted) = manager
			.resolve_create(&ids[2])
			.await
			.expect("resolve_create 2");
		assert_eq!(bundle.workspace_id, ids[2]);
		assert_eq!(evicted.len(), 1, "ws0 kernel deferred to caller");
		assert_eq!(cached_ids(&manager), ids[1..3].to_vec());

		// A cache hit returns no deferred kernels.
		let (_, hit_evicted) = manager.resolve_create(&ids[1]).await.expect("cache hit");
		assert!(hit_evicted.is_empty());
		for kernel in &evicted {
			kernel.dispose_all().await;
		}
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn evicted_workspace_rebuilds_fresh_on_next_resolve() {
		let base = temp_base();
		let roots: Vec<PathBuf> = (0..5).map(|i| base.join(format!("ws{i}"))).collect();
		for root in &roots {
			std::fs::create_dir_all(root).expect("root");
		}
		let manager = manager_with_roots(&roots);
		let first = manager
			.resolve(&roots[0].to_string_lossy())
			.await
			.expect("first");
		for root in &roots[1..] {
			manager
				.resolve(&root.to_string_lossy())
				.await
				.expect("resolve");
		}
		assert!(!cached_ids(&manager).contains(&first.workspace_id), "ws0 evicted");
		let rebuilt = manager
			.resolve(&roots[0].to_string_lossy())
			.await
			.expect("rebuild");
		assert_eq!(rebuilt.workspace_id, first.workspace_id);
		assert!(
			!Arc::ptr_eq(&first.workspace, &rebuilt.workspace),
			"evicted bundle was disposed and rebuilt"
		);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn dispose_session_and_all_snapshot_outside_the_lock() {
		let base = temp_base();
		let roots: Vec<PathBuf> = (0..2).map(|i| base.join(format!("ws{i}"))).collect();
		for root in &roots {
			std::fs::create_dir_all(root).expect("root");
		}
		let manager = manager_with_roots(&roots);
		for root in &roots {
			manager
				.resolve(&root.to_string_lossy())
				.await
				.expect("resolve");
		}
		// Unknown-session disposal completes without disturbing the cache.
		manager.dispose_session("s-unknown").await;
		assert_eq!(manager.cache.lock().unwrap().entries.len(), 2);

		// Known-session disposal drops that session's artifact directory.
		let artifact_dir = base.join("sessions/artifacts/s-known");
		std::fs::create_dir_all(&artifact_dir).expect("artifact dir");
		std::fs::write(artifact_dir.join("0.log"), b"one\n").expect("artifact");
		manager.dispose_session("s-known").await;
		assert!(!artifact_dir.exists(), "session artifacts removed");

		manager.dispose_all().await;
		assert!(cached_ids(&manager).is_empty(), "dispose_all drains the cache");
		// Disposal is idempotent, and a later resolve rebuilds cleanly.
		manager.dispose_all().await;
		manager
			.resolve(&roots[0].to_string_lossy())
			.await
			.expect("resolve after dispose");
		assert_eq!(cached_ids(&manager).len(), 1);
		let _ = std::fs::remove_dir_all(&base);
	}

	#[test]
	fn registration_rejects_relative_and_empty_roots() {
		for roots in [vec![PathBuf::from("relative")], vec![PathBuf::new()]] {
			let error = WorkspaceManager::with_roots(
				roots,
				std::env::temp_dir().join("aragent-wsmgr-sessions"),
				None,
				1024,
				2,
			)
			.err()
			.expect("unregistered roots must fail");
			assert_eq!(error.code, aragent_engine::ErrorCode::InvalidRequest);
		}
	}
}
