use std::{
	collections::HashSet,
	fs,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::{Duration, SystemTime},
};

/// Grace window protecting in-flight puts/GC/eviction renames.
const GC_GRACE: Duration = Duration::from_secs(60);
/// Trash prefix holding blobs renamed away by GC/eviction. Leftovers from a
/// crashed process are swept once older than the grace window.
const TRASH_PREFIXES: [&str; 2] = [".gc-", ".evict-"];

use aragent_engine::{EventKind, JournalEvent, Result, decode_base64, encode_base64};
use sha2::{Digest, Sha256};

use super::{FILE_MODE, io_error, set_dir_mode, sync_dir, unique_id};
use crate::atomic_write::{AtomicWriteOptions, DirSync, atomic_write_sync};

/// Encoded `data_base64` length at/above which an attachment payload is
/// extracted to the CAS instead of inlined in the journal line. Small
/// payloads stay inline so replay needs no second lookup (OMP blob-store
/// threshold semantics, kept at the byte-length of the stored field).
pub(crate) const BLOB_THRESHOLD_BYTES: usize = 1024;

/// Marker replacing an extracted payload in the journal:
/// `blob:<64 lowercase hex sha256>`. The blob bytes base64-encode back
/// into `data_base64` on load; sibling fields (kind/mime/name) stay.
pub(crate) const BLOB_MARKER_PREFIX: &str = "blob:";

/// Total CAS budget: attachments extracted over a
/// session lifetime are otherwise unbounded on disk. At `put`, aged
/// unreferenced blobs are evicted oldest-first until the store is
/// under budget; referenced blobs are never evicted (the caller
/// passes the live reference set), and the 60 s grace window still
/// protects in-flight puts. 256 MiB mirrors the journal ceiling.
pub(crate) const MAX_BLOB_STORE_BYTES: u64 = 256 * 1024 * 1024;

/// Content-addressed store: one file per payload under `<root>/<sha256>`,
/// shared across sessions so fork copies (which carry markers verbatim)
/// resolve in the forked session too. Blobs are infallible to re-put
/// (dedupe by hash). Orphans are collected on session delete
/// ([`BlobStore::gc_unreferenced`]): a referenced blob is never removed,
/// and the grace window protects a blob whose put landed before its
/// journal append (concurrent writers).
/// CAS root handle; cheap to clone for `spawn_blocking` hand-off.
#[derive(Clone)]
pub(crate) struct BlobStore {
	root:       PathBuf,
	/// Approximate CAS total maintained incrementally instead of
	/// re-listing the directory on every dedupe probe/`put`; initialized
	/// by one scan in [`BlobStore::new`] and adjusted on store/delete.
	total_size: Arc<AtomicU64>,
}

impl BlobStore {
	pub(crate) fn new(root: PathBuf) -> Result<Self> {
		fs::create_dir_all(&root).map_err(io_error)?;
		set_dir_mode(&root);
		let total_size = Arc::new(AtomicU64::new(scan_total_bytes(&root)));
		Ok(Self { root, total_size })
	}

	fn add_size(&self, bytes: u64) {
		let _ = self
			.total_size
			.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
				Some(current.saturating_add(bytes))
			});
	}

	fn subtract_size(&self, bytes: u64) {
		let _ = self
			.total_size
			.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
				Some(current.saturating_sub(bytes))
			});
	}

	fn blob_path(&self, sha256: &str) -> PathBuf {
		self.root.join(sha256)
	}

	/// Dedupe probe: true when the blob is present and its mtime was
	/// refreshed. The refresh keeps the GC grace window covering a
	/// concurrent writer re-putting an aged blob before its journal
	/// append lands. Best-effort touch; if GC renamed the blob away
	/// underneath us (trash protocol), the path is gone and the
	/// caller falls through to store fresh instead of returning a
	/// dangling digest.
	fn blob_cached(&self, path: &Path) -> bool {
		if !path.exists() {
			return false;
		}
		let opened = fs::OpenOptions::new()
			.write(true)
			.open(path)
			.map(|file| {
				let _ = file.set_modified(SystemTime::now());
			})
			.is_ok();
		opened && path.exists()
	}

	/// Stores `bytes` under their sha256 (no rewrite when already present)
	/// via the shared atomic write (exclusive temp + sync + `0o600` +
	/// rename + parent-dir sync), and returns the hex digest. Reads
	/// verify the digest (see [`BlobStore::get`]): a torn or tampered
	/// blob surfaces as a missing payload, never as corrupt journal
	/// structure.
	pub(crate) fn put(&self, bytes: &[u8]) -> Result<String> {
		let sha256 = sha256_hex(bytes);
		let path = self.blob_path(&sha256);
		// Dedupe hit: no rewrite is needed, but an already-over-budget
		// store still gets its eviction pass (the full journal scan is
		// paid only when the CAS total actually exceeds the budget).
		if self.blob_cached(&path) {
			self.evict_if_over_budget(MAX_BLOB_STORE_BYTES);
			return Ok(sha256);
		}
		// Keep the CAS under its total budget before storing.
		// `evict_if_over_budget` pays the journal scan (referenced set
		// from the sessions dir, CAS root's parent; scan failure skips
		// eviction entirely) only when the cheap CAS total actually
		// exceeds the budget, so a cache miss under budget never reads
		// every `.jsonl`. Best-effort: failure never fails the put.
		self.evict_if_over_budget(MAX_BLOB_STORE_BYTES);
		if self.blob_cached(&path) {
			self.evict_if_over_budget(MAX_BLOB_STORE_BYTES);
			return Ok(sha256);
		}
		// No cancellation source on this path: a never-set flag
		// satisfies the shared helper's chunk/commit checks. The
		// parent sync stays required (blob legacy); its error is
		// tolerated below when the rename already landed the blob.
		let cancelled = AtomicBool::new(false);
		let result = atomic_write_sync(&path, bytes, &AtomicWriteOptions {
			mode:        Some(FILE_MODE),
			sync_dir:    DirSync::Required,
			cancelled:   &cancelled,
			commit_gate: None,
		});
		match result {
			Ok(()) => self.add_size(bytes.len() as u64),
			Err(error) => {
				// A racing put may have landed the same blob first; only a
				// still-absent blob is an error. When the file exists after
				// a post-rename sync failure we count it here so an
				// under-counted tracker cannot bypass the eviction gate
				// (any racing over-count is healed by evict_to_budget's scan).
				if !path.exists() {
					return Err(io_error(error));
				}
				self.add_size(bytes.len() as u64);
			},
		}
		Ok(sha256)
	}

	pub(crate) fn get(&self, sha256: &str) -> Option<Vec<u8>> {
		if !is_sha256_hex(sha256) {
			return None;
		}
		let bytes = fs::read(self.blob_path(sha256)).ok()?;
		// Verify the content against its CAS address: sha2 over an
		// attachment-sized payload is cheap next to the session-open
		// resolve path this serves, and a mismatch means torn or
		// tampered bytes — treat it as missing so load clears the
		// payload instead of handing corrupt bytes to the UI/provider.
		if sha256_hex(&bytes) != sha256 {
			return None;
		}
		Some(bytes)
	}

	pub(crate) fn exists(&self, sha256: &str) -> bool {
		is_sha256_hex(sha256) && self.blob_path(sha256).exists()
	}

	/// Deletes aged CAS files no journal references and returns the
	/// count removed. Only regular files named exactly 64 lowercase hex
	/// are considered — `.aragent-*.tmp` in-flight puts are left in this slice.
	/// A blob younger than the grace window is kept even when
	/// unreferenced: `put` completes before the journal append that
	/// references it, so a concurrent writer's just-stored blob can
	/// momentarily look orphaned. Files with a missing or future mtime
	/// are treated as young (kept). Per-file errors are best-effort
	/// (skipped); an unreadable root is an error.
	pub(crate) fn gc_unreferenced(&self, referenced: &HashSet<String>) -> Result<usize> {
		let entries = fs::read_dir(&self.root).map_err(io_error)?;
		let now = SystemTime::now();
		self.sweep_orphan_trash(now);
		let mut deleted = 0usize;
		for entry in entries.flatten() {
			let name = entry.file_name();
			let Some(name) = name.to_str() else { continue };
			if !is_sha256_hex(name) || referenced.contains(name) {
				continue;
			}
			let Some(meta) = entry.metadata().ok().filter(|meta| meta.is_file()) else {
				continue;
			};
			let len = meta.len();
			let Some(observed) = meta.modified().ok() else {
				continue;
			};
			let Some(age) = now.duration_since(observed).ok() else {
				continue;
			};
			if age < GC_GRACE {
				continue;
			}
			// Unlink-vs-touch race guard: atomic rename to a trash
			// name first. A concurrent dedupe `put` either touched
			// before the rename (mtime changed, we restore) or finds
			// the path missing afterwards and re-stores fresh at the
			// real path (the trash copy is then redundant).
			let trash = self
				.root
				.join(format!(".gc-{name}-{}", unique_id("blobgc")));
			if fs::rename(entry.path(), &trash).is_err() {
				continue;
			}
			let current = fs::metadata(&trash)
				.ok()
				.and_then(|meta| meta.modified().ok());
			if current == Some(observed) {
				// Untouched: delete the trash copy directly. The
				// canonical path is either absent (deleted) or a
				// fresh copy a concurrent put just stored — never
				// restore over it.
				if fs::remove_file(&trash).is_ok() {
					deleted += 1;
					self.subtract_size(len);
				}
			} else {
				// Touched after our first stat: a concurrent put is
				// using this blob. Rename it back — content is
				// addressed by name, so restoring over a fresh copy
				// of the same blob is byte-identical.
				let _ = fs::rename(&trash, entry.path());
			}
		}
		if deleted > 0 {
			let _ = sync_dir(&self.root);
		}
		Ok(deleted)
	}

	/// Evicts aged (past grace) unreferenced blobs oldest-first until
	/// the CAS total is at or under `budget_bytes`; returns the number
	/// removed. Referenced blobs and blobs inside the grace window
	/// are never touched. Same trash-rename race guard as
	/// [`Self::gc_unreferenced`]. Errors are per-file best-effort
	/// except an unreadable root.
	pub(crate) fn evict_to_budget(
		&self,
		referenced: &HashSet<String>,
		budget_bytes: u64,
	) -> Result<usize> {
		let scan_start = self.total_size.load(Ordering::Relaxed);
		let entries = fs::read_dir(&self.root).map_err(io_error)?;
		let now = SystemTime::now();
		self.sweep_orphan_trash(now);
		let mut aged: Vec<(SystemTime, PathBuf, String, u64)> = Vec::new();
		// One scan of the CAS yields both the true on-disk total and the
		// eviction candidates, so tracker drift from concurrent puts or
		// failed post-rename syncs heals here at zero extra I/O.
		let mut disk_total: u64 = 0;
		for entry in entries.flatten() {
			let name = entry.file_name();
			let Some(name) = name.to_str() else { continue };
			if !is_sha256_hex(name) {
				continue;
			}
			let Some(meta) = entry.metadata().ok() else {
				continue;
			};
			if !meta.is_file() {
				continue;
			}
			disk_total = disk_total.saturating_add(meta.len());
			if referenced.contains(name) {
				continue;
			}
			let Some(modified) = meta.modified().ok() else {
				continue;
			};
			let Some(age) = now.duration_since(modified).ok() else {
				continue;
			};
			if age < GC_GRACE {
				continue;
			}
			aged.push((modified, entry.path(), name.to_string(), meta.len()));
		}
		if disk_total <= budget_bytes {
			self.resync_scanned_total(disk_total, scan_start);
			return Ok(0);
		}
		// Resync the drifted tracker once before deleting. Per-deletion
		// `subtract_size` then preserves increments from concurrent puts
		// that land after the scan; a final `store` would discard them.
		self.resync_scanned_total(disk_total, scan_start);
		aged.sort_by_key(|(modified, ..)| *modified);
		let mut deleted = 0usize;
		let mut total = disk_total;
		for (observed, path, name, len) in aged {
			if total <= budget_bytes {
				break;
			}
			let trash = self
				.root
				.join(format!(".evict-{name}-{}", unique_id("blobevict")));
			if fs::rename(&path, &trash).is_err() {
				continue;
			}
			let current = fs::metadata(&trash)
				.ok()
				.and_then(|meta| meta.modified().ok());
			if current == Some(observed) {
				if fs::remove_file(&trash).is_ok() {
					deleted += 1;
					total = total.saturating_sub(len);
					self.subtract_size(len);
				}
			} else {
				let _ = fs::rename(&trash, &path);
			}
		}
		if deleted > 0 {
			let _ = sync_dir(&self.root);
		}
		Ok(deleted)
	}

	/// Resyncs `total_size` from a directory scan without discarding
	/// increments from puts that raced the scan: `scan_start` is the
	/// tracker value before the scan, so any positive delta is added to
	/// the scanned on-disk total. (A put that landed during the scan and
	/// was also counted by it may be double-counted; over-counting is
	/// conservative and heals on the next scan.)
	fn resync_scanned_total(&self, disk_total: u64, scan_start: u64) {
		let _ = self
			.total_size
			.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
				let concurrent_puts = current.saturating_sub(scan_start);
				Some(disk_total.saturating_add(concurrent_puts))
			});
	}

	/// Persistence intercept over a serialized event line: a large
	/// `data_base64` on an attachment-shaped object sitting directly in
	/// the typed `data.attachments` array of a `user.message` event is
	/// decoded, put into the CAS, and replaced in place by
	/// `blob:<sha256>`. The in-memory event keeps its inline payload;
	/// only the journal line carries the marker. Undecodable values
	/// stay inline (the truncate guard still bounds the line).
	///
	/// Extraction is anchored to exactly the shape the load path
	/// resolves ([`BlobStore::resolve_events`]: user-message
	/// attachment `data_base64`s): root `type` is `user.message`
	/// (the `#[serde(tag = "type")]` discriminant on `EventKind`),
	/// then `data` → `attachments` → array items. A `data_base64`
	/// key anywhere else — tool-call arguments, `ToolResultData`
	/// details, or an `attachments` key nested inside such caller
	/// payload at any depth — is not an attachment and must
	/// roundtrip byte-identical; a generic key-name heuristic minted
	/// markers there that resolve never rewrote, silently corrupting
	/// the payload. The attachment-shape check is kept as
	/// belt-and-suspenders for malformed/hand-built values that
	/// reach this path without going through the typed event.
	pub(crate) fn extract_value(&self, value: &mut serde_json::Value) -> Result<()> {
		let serde_json::Value::Object(root) = value else {
			return Ok(());
		};
		if root.get("type").and_then(serde_json::Value::as_str) != Some("user.message") {
			return Ok(());
		}
		let Some(serde_json::Value::Object(data)) = root.get_mut("data") else {
			return Ok(());
		};
		let Some(serde_json::Value::Array(attachments)) = data.get_mut("attachments") else {
			return Ok(());
		};
		for item in attachments {
			let serde_json::Value::Object(map) = item else {
				continue;
			};
			if !is_attachment_shaped(map) {
				continue;
			}
			if let Some(serde_json::Value::String(payload)) = map.get_mut("data_base64") {
				if payload.len() >= BLOB_THRESHOLD_BYTES && !payload.starts_with(BLOB_MARKER_PREFIX) {
					if let Ok(bytes) = decode_base64(payload) {
						let sha256 = self.put(&bytes)?;
						*payload = format!("{BLOB_MARKER_PREFIX}{sha256}");
					}
				}
			}
		}
		Ok(())
	}

	/// Current tracked CAS total in bytes (maintained incrementally by
	/// `new`/`put`/`gc`/`evict`; no directory scan per call).
	fn total_bytes(&self) -> u64 {
		self.total_size.load(Ordering::Relaxed)
	}

	/// Evict only when the CAS is actually over `budget_bytes`; the
	/// referenced-set scan (and its fail-safe refusal on an unreadable journal)
	/// runs only in the overflow case. Used on the dedupe-hit put path.
	fn evict_if_over_budget(&self, budget_bytes: u64) {
		if self.total_bytes() <= budget_bytes {
			return;
		}
		let Some(sessions_dir) = self.root.parent() else {
			return;
		};
		// Unreadable journal => unknown reference set => refuse to evict.
		let Some(referenced) = super::referenced_blob_shas(sessions_dir) else {
			return;
		};
		let _ = self.evict_to_budget(&referenced, budget_bytes);
	}

	/// Best-effort sweep of `.gc-*`/`.evict-*` trash files left by a crashed
	/// GC/eviction once older than the grace window.
	fn sweep_orphan_trash(&self, now: SystemTime) {
		let Ok(entries) = fs::read_dir(&self.root) else {
			return;
		};
		for entry in entries.flatten() {
			let name = entry.file_name();
			let Some(name) = name.to_str() else {
				continue;
			};
			if !TRASH_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
				continue;
			}
			let Ok(kind) = entry.file_type() else {
				continue;
			};
			if !kind.is_file() {
				continue;
			}
			let Some(modified) = entry.metadata().ok().and_then(|meta| meta.modified().ok()) else {
				continue;
			};
			let Some(age) = now.duration_since(modified).ok() else {
				continue;
			};
			if age >= GC_GRACE {
				let _ = fs::remove_file(entry.path());
			}
		}
	}

	/// Load-path inverse of [`BlobStore::extract_value`]: `blob:<sha256>`
	/// markers in user-message attachments are replaced with the stored
	/// payload re-encoded as base64. A missing blob clears the payload
	/// (attachment shell kept) — opening a session must never fail over a
	/// lost blob. `UserMessage` is the only journaled kind carrying
	/// attachments today.
	pub(crate) fn resolve_events(&self, events: &mut [JournalEvent]) {
		for event in events {
			let EventKind::UserMessage { data, .. } = &mut event.kind else {
				continue;
			};
			for attachment in &mut data.attachments {
				let Some(sha256) = attachment.data_base64.strip_prefix(BLOB_MARKER_PREFIX) else {
					continue;
				};
				match self.get(sha256) {
					Some(bytes) => attachment.data_base64 = encode_base64(&bytes).into(),
					None => {
						log_missing_blob(sha256);
						attachment.data_base64 = "".into();
					},
				}
			}
		}
	}
}

/// One-time initial CAS size scan (unreadable root = 0 tracked bytes).
fn scan_total_bytes(root: &Path) -> u64 {
	let Ok(entries) = fs::read_dir(root) else {
		return 0;
	};
	let mut total: u64 = 0;
	for entry in entries.flatten() {
		let Some(name) = entry.file_name().to_str().map(str::to_string) else {
			continue;
		};
		if !is_sha256_hex(&name) {
			continue;
		}
		if let Ok(meta) = entry.metadata()
			&& meta.is_file()
		{
			total = total.saturating_add(meta.len());
		}
	}
	total
}

/// Missing-blob diagnostic through the shared [`crate::log`] sink
/// (logcat on Android, stderr on host builds).
fn log_missing_blob(sha256: &str) {
	let message = format!("blob {sha256} missing for session attachment; payload dropped on load");
	crate::log::log_error(&message);
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Attachment shape (`aragent_engine::Attachment`): a string `kind` of
/// `image`/`file` beside a string `mime` sibling. Extraction is
/// already anchored to the typed `data.attachments` path; this shape
/// gate is belt-and-suspenders for malformed/hand-built values.
fn is_attachment_shaped(map: &serde_json::Map<String, serde_json::Value>) -> bool {
	let kind_is_attachment =
		matches!(map.get("kind").and_then(serde_json::Value::as_str), Some("image" | "file"));
	kind_is_attachment && map.get("mime").is_some_and(serde_json::Value::is_string)
}

fn sha256_hex(bytes: &[u8]) -> String {
	let digest = Sha256::digest(bytes);
	let mut hex = String::with_capacity(64);
	for byte in digest {
		hex.push_str(&format!("{byte:02x}"));
	}
	hex
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_root(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	#[test]
	fn put_get_roundtrip_dedupes_and_rejects_bad_refs() {
		let dir = temp_root("aragent-blob");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let payload = vec![7u8; 2048];
		let sha = store.put(&payload).expect("put");
		assert_eq!(sha.len(), 64);
		assert_eq!(store.total_bytes(), payload.len() as u64, "size tracker counts stored blob");
		assert!(store.exists(&sha));
		assert_eq!(store.get(&sha).expect("get"), payload);
		// Re-put of identical bytes returns the same ref without error.
		assert_eq!(store.put(&payload).expect("re-put"), sha);
		assert_eq!(store.total_bytes(), payload.len() as u64, "dedupe does not double count");
		let cloned = store.clone();
		let second = cloned.put(&vec![9u8; 512]).expect("second put");
		assert!(store.exists(&second));
		assert_eq!(
			store.total_bytes(),
			(payload.len() + 512) as u64,
			"clone shares the AtomicU64 size tracker"
		);
		// Unknown-but-wellformed and traversal refs both miss cleanly.
		assert!(!store.exists(&"0".repeat(64)));
		assert!(store.get(&"0".repeat(64)).is_none());
		assert!(store.get("../../etc/passwd").is_none());
		assert!(store.get("blob:xyz").is_none());
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn evict_to_budget_evicts_aged_unreferenced_oldest_first() {
		// Aged unreferenced blobs are
		// evicted oldest-first until the total fits the budget;
		// referenced blobs and blobs inside the grace window survive.
		use std::time::{Duration, SystemTime};

		let dir = temp_root("aragent-blob-evict");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let now = SystemTime::now();
		let put_aged = |byte: u8, age: Duration| {
			let sha = store.put(&vec![byte; 100]).expect("put");
			let file = fs::OpenOptions::new()
				.write(true)
				.open(store.blob_path(&sha))
				.expect("open blob");
			file.set_modified(now - age).expect("set mtime");
			sha
		};
		let aged1 = put_aged(1, Duration::from_secs(7200));
		let aged2 = put_aged(2, Duration::from_secs(3600));
		let aged_referenced = put_aged(3, Duration::from_secs(7200));
		let young = store.put(&vec![4u8; 100]).expect("put young");
		let referenced: std::collections::HashSet<String> =
			[aged_referenced.clone()].into_iter().collect();

		// Total is 400 B; budget 250 B forces both aged unreferenced out.
		let deleted = store.evict_to_budget(&referenced, 250).expect("evict");
		assert_eq!(deleted, 2, "both aged unreferenced blobs must be evicted");
		assert!(!store.exists(&aged1), "oldest aged blob must be evicted");
		assert!(!store.exists(&aged2), "second aged blob must be evicted");
		assert!(store.exists(&aged_referenced), "referenced blob must survive");
		assert!(store.exists(&young), "young blob inside grace must survive");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn evict_to_budget_resyncs_drifted_size_tracker_from_disk() {
		let dir = temp_root("aragent-blob-drift");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let aged = store.put(&vec![8u8; 100]).expect("put aged");
		let young = store.put(&vec![9u8; 100]).expect("put young");
		age_file(&store.blob_path(&aged));
		// Over-counted tracker with an actual on-disk total under budget:
		// the scan heals the tracker and leaves every blob alone.
		store.total_size.store(9_999, Ordering::Relaxed);
		assert_eq!(store.evict_to_budget(&HashSet::new(), 250).expect("evict"), 0);
		assert_eq!(store.total_bytes(), 200, "over-count healed to disk total");
		// Under-counted tracker with an actual on-disk total over budget:
		// eviction still sees and removes the aged blob from the scan total.
		store.total_size.store(0, Ordering::Relaxed);
		assert_eq!(store.evict_to_budget(&HashSet::new(), 150).expect("evict"), 1);
		assert!(!store.exists(&aged), "aged blob evicted despite stale tracker");
		assert!(store.exists(&young), "young blob survives");
		assert_eq!(store.total_bytes(), 100, "under-count healed after deletion");
		let _ = fs::remove_dir_all(&dir);
	}

	#[cfg(unix)]
	#[test]
	fn put_lands_blob_with_private_file_mode() {
		use std::os::unix::fs::PermissionsExt;
		let dir = temp_root("aragent-blob-mode");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let sha = store.put(&vec![7u8; 2048]).expect("put");
		let mode = fs::metadata(store.blob_path(&sha))
			.expect("blob meta")
			.permissions()
			.mode()
			& 0o777;
		assert_eq!(mode, 0o600, "shared helper lands blobs at FILE_MODE");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn get_rejects_tampered_blob_bytes() {
		let dir = temp_root("aragent-blob-tamper");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let payload = vec![7u8; 2048];
		let sha = store.put(&payload).expect("put");
		assert_eq!(store.get(&sha).expect("get before tamper"), payload);
		// Overwrite the CAS file in place: same address, wrong bytes.
		fs::write(store.blob_path(&sha), vec![9u8; 2048]).expect("tamper");
		assert!(store.get(&sha).is_none(), "hash mismatch must surface as missing");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn base64_encode_roundtrips_through_engine_decoder() {
		for payload in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
			let encoded = encode_base64(payload);
			assert_eq!(decode_base64(&encoded).expect("decode"), payload, "payload {payload:?}");
		}
		let binary: Vec<u8> = (0u8..=255).collect();
		assert_eq!(decode_base64(&encode_base64(&binary)).expect("decode"), binary);
	}

	#[test]
	fn extract_replaces_only_large_payloads() {
		let dir = temp_root("aragent-blob-extract");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let large = encode_base64(&vec![42u8; 2048]);
		let small = encode_base64(b"tiny");
		let mut value = serde_json::json!({
			"seq": 1, "event_id": "ev-1", "ts": 0, "type": "user.message", "turn_id": "t-1",
			"data": {"text": "hi", "attachments": [
				{"kind": "image", "mime": "image/png", "data_base64": large},
				{"kind": "file", "mime": "text/plain", "data_base64": small},
			]},
		});
		store.extract_value(&mut value).expect("extract");
		let text = value.to_string();
		assert!(text.contains("blob:"), "large payload extracted: {text}");
		assert!(!text.contains(&encode_base64(&vec![42u8; 2048])), "inline payload gone");
		assert!(text.contains(&encode_base64(b"tiny")), "small payload stays inline");
		// No temp litter left behind by put.
		let leftovers: Vec<_> = fs::read_dir(dir.join("blobs"))
			.expect("blobs dir")
			.flatten()
			.filter(|entry| entry.file_name().to_string_lossy().starts_with(".aragent-"))
			.collect();
		assert!(leftovers.is_empty(), "no temp blob files: {leftovers:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn extract_leaves_non_attachment_data_base64_inline() {
		let dir = temp_root("aragent-blob-nonattachment");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let large = encode_base64(&vec![42u8; 2048]);
		// Tool-call arguments / result details carrying a `data_base64`
		// key (even nested, even attachment-shaped siblings) are caller
		// payload: resolve never rewrites them, so extraction must not
		// either — otherwise the marker silently corrupts the value.
		let mut value = serde_json::json!({
			"seq": 1, "event_id": "ev-1", "ts": 0, "type": "assistant.message", "turn_id": "t-1",
			"data": {"text": "", "tool_calls": [
				{"id": "c1", "name": "inspect", "arguments": {"data_base64": large, "kind": "image", "mime": "image/png"}},
			]},
		});
		let before = value.clone();
		store.extract_value(&mut value).expect("extract");
		assert_eq!(value, before, "non-attachment payloads roundtrip untouched");
		assert!(!value.to_string().contains(BLOB_MARKER_PREFIX), "no marker minted");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn extract_leaves_attachments_nested_in_caller_payload_inline() {
		let dir = temp_root("aragent-blob-nested-attachments");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let large = encode_base64(&vec![42u8; 2048]);
		assert!(large.len() >= BLOB_THRESHOLD_BYTES);
		// An `attachments` array of attachment-shaped objects nested
		// inside tool-call arguments is caller payload, not the typed
		// user-message `data.attachments`: extraction must not touch
		// it, or the minted marker is never resolved on load.
		let mut value = serde_json::json!({
			"seq": 1, "event_id": "ev-1", "ts": 0, "type": "assistant.message", "turn_id": "t-1",
			"data": {"text": "", "tool_calls": [
				{"id": "c1", "name": "inspect", "arguments": {"attachments": [
					{"kind": "image", "mime": "image/png", "data_base64": large},
				]}},
			]},
		});
		let before = value.clone();
		store.extract_value(&mut value).expect("extract arguments");
		assert_eq!(value, before, "tool-call argument attachments roundtrip untouched");
		assert!(!value.to_string().contains(BLOB_MARKER_PREFIX), "no marker minted");
		// Same for a tool-result `details` payload.
		let mut result = serde_json::json!({
			"seq": 2, "event_id": "ev-2", "ts": 0, "type": "tool.result", "turn_id": "t-1",
			"data": {"call_id": "c1", "ok": true, "details": {"attachments": [
				{"kind": "image", "mime": "image/png", "data_base64": large},
			]}},
		});
		let before = result.clone();
		store.extract_value(&mut result).expect("extract details");
		assert_eq!(result, before, "tool-result details attachments roundtrip untouched");
		assert!(!result.to_string().contains(BLOB_MARKER_PREFIX), "no marker minted");
		let _ = fs::remove_dir_all(&dir);
	}

	fn age_file(path: &std::path::Path) {
		let file = fs::OpenOptions::new()
			.write(true)
			.open(path)
			.expect("open to age");
		file
			.set_modified(SystemTime::now() - Duration::from_secs(120))
			.expect("age file");
	}

	#[test]
	fn gc_deletes_unreferenced_aged_blob_and_keeps_referenced() {
		let dir = temp_root("aragent-blob-gc");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let referenced_sha = store.put(&vec![1u8; 2048]).expect("put referenced");
		let orphan_sha = store.put(&vec![2u8; 2048]).expect("put orphan");
		age_file(&store.blob_path(&referenced_sha));
		age_file(&store.blob_path(&orphan_sha));
		// In-flight puts are outside GC scope even when aged.
		let tmp = dir.join("blobs").join(".aragent-inflight.tmp");
		fs::write(&tmp, b"x").expect("tmp file");
		age_file(&tmp);
		let referenced: HashSet<String> = [referenced_sha.clone()].into_iter().collect();
		assert_eq!(store.gc_unreferenced(&referenced).expect("gc"), 1);
		assert_eq!(store.total_bytes(), 2048, "gc subtracts deleted blob size");
		assert!(store.exists(&referenced_sha), "referenced blob kept");
		assert!(!store.exists(&orphan_sha), "aged orphan collected");
		assert!(tmp.exists(), "in-flight temp file untouched by GC");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn gc_sweeps_orphan_trash_older_than_grace() {
		let dir = temp_root("aragent-blob-trash");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let gc_old = dir.join("blobs/.gc-stale-blobgc");
		let evict_old = dir.join("blobs/.evict-stale-blobevict");
		let gc_young = dir.join("blobs/.gc-young-blobgc");
		fs::write(&gc_old, b"x").expect("old gc trash");
		fs::write(&evict_old, b"y").expect("old evict trash");
		fs::write(&gc_young, b"z").expect("young gc trash");
		age_file(&gc_old);
		age_file(&evict_old);
		assert_eq!(store.gc_unreferenced(&HashSet::new()).expect("gc"), 0);
		assert!(!gc_old.exists(), "aged .gc-* trash swept");
		assert!(!evict_old.exists(), "aged .evict-* trash swept");
		assert!(gc_young.exists(), "young trash kept inside grace window");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn overflow_helper_evicts_aged_unreferenced_blobs_but_keeps_young() {
		let dir = temp_root("aragent-blob-overflow");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let aged = store.put(&vec![5u8; 100]).expect("put aged");
		let kept_young = store.put(&vec![6u8; 100]).expect("put young");
		age_file(&store.blob_path(&aged));
		// Mirrors the dedupe-hit overflow path: total 200 > 150 forces the
		// referenced-set scan + eviction; the young blob stays in grace.
		store.evict_if_over_budget(150);
		assert!(!store.exists(&aged), "aged unreferenced blob evicted on overflow");
		assert!(store.exists(&kept_young), "young blob survives grace");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn gc_keeps_young_unreferenced_blob() {
		let dir = temp_root("aragent-blob-gc-young");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let sha = store.put(&vec![3u8; 2048]).expect("put");
		// Unreferenced but inside the grace window: a concurrent
		// writer may have put it before its journal append landed.
		assert_eq!(store.gc_unreferenced(&HashSet::new()).expect("gc"), 0);
		// A dedupe re-put of an aged blob also refreshes it into the
		// grace window (its journal append has not landed yet).
		age_file(&store.blob_path(&sha));
		assert_eq!(store.put(&vec![3u8; 2048]).expect("re-put"), sha);
		assert_eq!(
			store
				.gc_unreferenced(&HashSet::new())
				.expect("gc after re-put"),
			0
		);
		assert!(store.exists(&sha), "young blob kept by grace window");
		let _ = fs::remove_dir_all(&dir);
	}
}
