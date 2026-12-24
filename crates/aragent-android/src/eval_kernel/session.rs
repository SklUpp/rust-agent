//! Retained kernel registry keyed by language, owner, session, cwd, interpreter.
//!
//! The runner mutates process-global cwd/sys.path, so a live kernel is never
//! shared across directories. Multiple owners may register the same key; the
//! kernel lives until the last owner slot is disposed. `reset` replaces only the
//! requested language/session kernel and is destructive to concurrent sharers.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering},
	},
};

use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use super::{
	env::InterpreterRuntime,
	kernel::{Kernel, KernelSpawn},
	types::{EvalError, EvalLanguage},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KernelKey {
	pub language: EvalLanguage,
	pub owner: Option<String>,
	pub session_id: String,
	pub cwd: PathBuf,
	pub interpreter: Option<String>,
}

impl KernelKey {
	fn storage_key(&self) -> String {
		format!(
			"{}\0{}\0{}\0{}\0{}",
			self.language.token(),
			self.owner.as_deref().unwrap_or(""),
			self.session_id,
			self.cwd.display(),
			self.interpreter.as_deref().unwrap_or("")
		)
	}
}

struct Slot {
	key: KernelKey,
	generation: AtomicU64,
	kernel: AsyncMutex<Option<Arc<Kernel>>>,
	/// Last acquire/execute instant as unix-millis (0 = never).
	/// Sync atomic so lease Drop can stamp without awaiting and
	/// eviction can read under the registry lock. Stamped at slot
	/// creation, so a fresh slot is never stale.
	last_used_ms: AtomicU64,
	/// In-flight acquisitions + executions. Held via [`BusyLease`]
	/// (RAII): dropping the future that owns the lease releases it,
	/// so a cancelled turn can never leak the counter.
	busy: AtomicU64,
}

/// RAII busy lease on one slot. Created by
/// [`SessionRegistry::lease`]; Drop decrements the counter and
/// stamps last-used. Sync-only (no awaits), safe to drop from any
/// future state, including a dropped turn future.
pub struct BusyLease {
	slot: Arc<Slot>,
}

impl BusyLease {
	fn new(slot: Arc<Slot>) -> Self {
		slot.busy.fetch_add(1, Ordering::SeqCst);
		slot.stamp_now();
		Self { slot }
	}

	/// The leased slot (identity-stable for the lease's lifetime).
	pub fn slot(&self) -> &Arc<Slot> {
		&self.slot
	}
}

impl Drop for BusyLease {
	fn drop(&mut self) {
		// Stamp BEFORE decrementing: a long-running cell finishing
		// at the idle boundary must refresh last_used while busy is
		// still >0, so evict_idle cannot select the slot in the gap.
		self.slot.stamp_now();
		self.slot.busy.fetch_sub(1, Ordering::SeqCst);
	}
}

impl Slot {
	fn stamp_now(&self) {
		self.last_used_ms.store(unix_millis_now(), Ordering::SeqCst);
	}

	fn last_used_ms(&self) -> u64 {
		self.last_used_ms.load(Ordering::SeqCst)
	}
}

fn unix_millis_now() -> u64 {
	use std::time::{SystemTime, UNIX_EPOCH};
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |elapsed| elapsed.as_millis() as u64)
	}

/// Owned kernel registry.
#[derive(Default)]
pub struct SessionRegistry {
	slots: Mutex<HashMap<String, Arc<Slot>>>,
}

impl SessionRegistry {
	pub fn new() -> Self {
		Self::default()
	}

	fn slot(&self, key: &KernelKey) -> Arc<Slot> {
		let storage = key.storage_key();
		let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
		Arc::clone(slots.entry(storage).or_insert_with(|| {
			Arc::new(Slot {
				key: key.clone(),
				generation: AtomicU64::new(0),
				kernel: AsyncMutex::new(None),
				last_used_ms: AtomicU64::new(unix_millis_now()),
				busy: AtomicU64::new(0),
			})
		}))
	}

	/// Create a busy lease on the slot for `key` (creating the slot
	/// if needed). Slot lookup/creation AND the busy increment
	/// happen under one registry lock, so idle eviction (same lock)
	/// can never remove the slot between lookup and increment.
	/// The lease must outlive the acquire/execute span it protects;
	/// Drop releases it even when the owning future is dropped
	/// mid-flight.
	pub fn lease(&self, key: &KernelKey) -> BusyLease {
		let storage = key.storage_key();
		let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
		let slot = Arc::clone(slots.entry(storage).or_insert_with(|| {
			Arc::new(Slot {
				key: key.clone(),
				generation: AtomicU64::new(0),
				kernel: AsyncMutex::new(None),
				last_used_ms: AtomicU64::new(unix_millis_now()),
				busy: AtomicU64::new(0),
			})
		}));
		// Increment + stamp while still holding the registry lock:
		// evict_idle selects/removes under the same lock, so it can
		// never observe this slot with busy==0 after lookup.
		let lease = BusyLease::new(Arc::clone(&slot));
		drop(slots);
		lease
	}

	/// Store an already-started kernel (readiness proven by its own handshake).
	///
	/// A live kernel for the slot wins: the newcomer is shut down so concurrent
	/// callers never keep two kernels for one key. `reset` callers retire the old
	/// kernel with [`Self::evict`] *before* booting the replacement.
	pub async fn adopt(&self, key: KernelKey, kernel: Arc<Kernel>) -> Arc<Kernel> {
		let slot = self.slot(&key);
		let mut guard = slot.kernel.lock().await;
		if let Some(existing) = guard.as_ref()
			&& existing.is_alive()
		{
			kernel.shutdown().await;
			return Arc::clone(existing);
		}
		if let Some(dead) = guard.take() {
			slot.generation.fetch_add(1, Ordering::SeqCst);
			dead.shutdown().await;
		}
		*guard = Some(Arc::clone(&kernel));
		kernel
	}

	/// Acquire (or replace) the kernel for `key`.
	///
	/// `reset` destroys the current kernel first. A dead retained kernel is
	/// replaced and the caller retries once at the tool layer. The
	/// busy lease spans the whole boot so idle eviction cannot
	/// orphan a starting kernel.
	pub async fn acquire(
		&self,
		staging_dir: &Path,
		key: KernelKey,
		runtime: InterpreterRuntime,
		extra_env: HashMap<String, String>,
		reset: bool,
		cancellation: CancellationToken,
	) -> Result<(Arc<Kernel>, BusyLease), EvalError> {
		// One lease spans boot AND the caller's execution: the
		// returned lease is bound to the exact slot the kernel was
		// stored in, so eviction can neither orphan the boot nor
		// shut the kernel down mid-cell.
		let lease = self.lease(&key);
		let slot = Arc::clone(lease.slot());
		let kernel = self
			.acquire_inner(&slot, staging_dir, &key, runtime, extra_env, reset, cancellation)
			.await?;
		Ok((kernel, lease))
	}

	async fn acquire_inner(
		&self,
		slot: &Slot,
		staging_dir: &Path,
		key: &KernelKey,
		runtime: InterpreterRuntime,
		extra_env: HashMap<String, String>,
		reset: bool,
		cancellation: CancellationToken,
	) -> Result<Arc<Kernel>, EvalError> {
		let mut guard = slot.kernel.lock().await;
		if reset {
			slot.generation.fetch_add(1, Ordering::SeqCst);
			if let Some(kernel) = guard.take() {
				kernel.shutdown().await;
			}
		}
		if let Some(kernel) = guard.as_ref()
			&& kernel.is_alive()
		{
			let kernel = Arc::clone(kernel);
			drop(guard);
			slot.stamp_now();
			return Ok(kernel);
		}
		if let Some(dead) = guard.take() {
			slot.generation.fetch_add(1, Ordering::SeqCst);
			dead.shutdown().await;
		}
		let spawn = KernelSpawn {
			language: key.language,
			runtime,
			cwd: key.cwd.clone(),
			staging_dir: staging_dir.to_path_buf(),
			extra_env,
		};
		let kernel = Arc::new(Kernel::start(spawn, cancellation).await?);
		*guard = Some(Arc::clone(&kernel));
		drop(guard);
		slot.stamp_now();
		Ok(kernel)
	}

	/// Lease for one execution on the retained kernel of `key`.
	/// Prefer the lease returned by [`Self::acquire`] (bound to the
	/// acquired kernel's exact slot); this key-based variant exists
	/// for callers that already hold a kernel. Hold across the
	/// whole execute span; Drop releases even if the future drops.
	pub fn execution_lease(&self, key: &KernelKey) -> BusyLease {
		self.lease(key)
	}

	fn find_slot(&self, key: &KernelKey) -> Option<Arc<Slot>> {
		let slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
		slots.get(&key.storage_key()).map(Arc::clone)
	}

	/// Live retained kernel for `key`, without booting a replacement.
	pub async fn live(&self, key: &KernelKey) -> Option<Arc<Kernel>> {
		let storage = key.storage_key();
		let slot = {
			let slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
			Arc::clone(slots.get(&storage)?)
		};
		let guard = slot.kernel.lock().await;
		guard.as_ref().filter(|kernel| kernel.is_alive()).cloned()
	}

	/// Retire every retained kernel for one language/owner/session/cwd.
	///
	/// Used by the readiness path, which boots the replacement before it can be
	/// adopted: the old process must be gone before the new one starts.
	pub async fn evict(&self, language: EvalLanguage, owner: Option<&str>, session_id: &str, cwd: &Path) {
		let removed: Vec<Arc<Slot>> = {
			let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
			let keys: Vec<String> = slots
				.iter()
				.filter(|(_, slot)| {
					slot.key.language == language
						&& slot.key.owner.as_deref() == owner
						&& slot.key.session_id == session_id
						&& slot.key.cwd.as_path() == cwd
				})
				.map(|(key, _)| key.clone())
				.collect();
			keys.into_iter().filter_map(|key| slots.remove(&key)).collect()
		};
		for slot in removed {
			if let Some(kernel) = slot.kernel.lock().await.take() {
				kernel.shutdown().await;
			}
		}
	}

	/// Remove and shut down every kernel owned by `owner`.
	pub async fn dispose_owner(&self, owner: Option<&str>) {
		let removed: Vec<Arc<Slot>> = {
			let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
			let keys: Vec<String> = slots
				.iter()
				.filter(|(_, slot)| slot.key.owner.as_deref() == owner)
				.map(|(key, _)| key.clone())
				.collect();
			keys.into_iter().filter_map(|key| slots.remove(&key)).collect()
		};
		for slot in removed {
			if let Some(kernel) = slot.kernel.lock().await.take() {
				kernel.shutdown().await;
			}
		}
	}

	pub async fn dispose_all(&self) {
		let removed: Vec<Arc<Slot>> = {
			let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
			slots.drain().map(|(_, slot)| slot).collect()
		};
		for slot in removed {
			if let Some(kernel) = slot.kernel.lock().await.take() {
				kernel.shutdown().await;
			}
		}
	}

	/// Evict kernels idle for at least `idle`: shut down and drop
	/// every slot idle longer than the window. Selection and
	/// removal happen under ONE registry lock with exact slot
	/// identity validation (busy == 0 AND still stale at removal
	/// time), so a slot acquired between scan and removal — or a
	/// newer slot under the same key — is never evicted by mistake.
	/// Leases are bound to the Slot Arc, never to a key lookup.
	/// Returns the number of kernels shut down.
	pub async fn evict_idle(&self, idle: std::time::Duration) -> usize {
		let idle_ms = idle.as_millis() as u64;
		let now_ms = unix_millis_now();
		let removed: Vec<Arc<Slot>> = {
			let mut slots = self.slots.lock().unwrap_or_else(|poison| poison.into_inner());
			let stale: Vec<String> = slots
				.iter()
				.filter(|(_, slot)| {
					slot.busy.load(Ordering::SeqCst) == 0
						&& now_ms.saturating_sub(slot.last_used_ms()) >= idle_ms
				})
				.map(|(storage, _)| storage.clone())
				.collect();
			let mut removed = Vec::new();
			for storage in stale {
				// Re-validate under this same lock before removal.
				let still_stale = slots.get(&storage).is_some_and(|slot| {
					slot.busy.load(Ordering::SeqCst) == 0
						&& now_ms.saturating_sub(slot.last_used_ms()) >= idle_ms
				});
				if still_stale
					&& let Some(slot) = slots.remove(&storage)
				{
					removed.push(slot);
				}
			}
			removed
		};
		let mut evicted = 0usize;
		for slot in removed {
			if let Some(kernel) = slot.kernel.lock().await.take() {
				kernel.shutdown().await;
				evicted += 1;
			}
		}
		evicted
	}

	/// Stamp a slot as just-used.
	pub fn touch(&self, key: &KernelKey) {
		if let Some(slot) = self.find_slot(key) {
			slot.stamp_now();
		}
	}

	/// Slots retained for one owner (diagnostics/tests).
	pub fn retained_count(&self, owner: Option<&str>) -> usize {
		self
			.slots
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.values()
			.filter(|slot| slot.key.owner.as_deref() == owner)
			.count()
	}

	/// Generation counter for one key (reset/dead replacement forks it).
	pub fn generation(&self, key: &KernelKey) -> Option<u64> {
		self
			.slots
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.get(&key.storage_key())
			.map(|slot| slot.generation.load(Ordering::SeqCst))
	}
}

/// Normalized cwd for keying: canonicalized when possible, never empty.
pub fn normalize_cwd(cwd: &Path) -> PathBuf {
	cwd.canonicalize().unwrap_or_else(|_| {
		if cwd.as_os_str().is_empty() {
			PathBuf::from(".")
		} else {
			cwd.to_path_buf()
		}
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn keys_separate_cwd_interpreter_and_owner() {
		let key = |cwd: &str, interpreter: Option<&str>, owner: Option<&str>| KernelKey {
			language: EvalLanguage::Py,
			owner: owner.map(str::to_string),
			session_id: "s".to_string(),
			cwd: PathBuf::from(cwd),
			interpreter: interpreter.map(str::to_string),
		};
		assert_ne!(key("/a", None, None).storage_key(), key("/b", None, None).storage_key());
		assert_ne!(key("/a", Some("py"), None).storage_key(), key("/a", Some("py3"), None).storage_key());
		assert_ne!(key("/a", None, Some("x")).storage_key(), key("/a", None, Some("y")).storage_key());
	}
}
