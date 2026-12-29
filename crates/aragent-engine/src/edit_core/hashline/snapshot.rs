//! Concrete per-session snapshot store for hashline section tags.
//!
//! A tag is `xxh32(normalized full text) & 0xffff`; any read of byte-identical
//! content mints the same tag, so a follow-up edit validates as long as the
//! live file still hashes to it. The store keeps a bounded history of full-file
//! versions per canonical path so in-session edit chains can name the version
//! they anchored against, plus the 1-indexed lines a producer displayed.
//!
//! Portions derived from oh-my-pi hashline (MIT).

use std::{
	cmp::Ordering,
	collections::HashMap,
	path::{Component, Path, PathBuf},
	sync::{Arc, Mutex},
};

use super::hash::compute_file_hash;

/// Files above this size never mint a tag: line-anchored editing of
/// multi-megabyte files is out of scope under the full-content model.
pub const SNAPSHOT_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Distinct paths retained at once (LRU).
const MAX_PATHS: usize = 256;
/// Full-file versions retained per path (oldest dropped first).
const MAX_VERSIONS_PER_PATH: usize = 4;
/// Default global ceiling on retained text + raw bytes across all paths
/// (low-RAM profile; hosts raise it via [`SnapshotStore::with_capacity`]).
const DEFAULT_MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

/// Sorted, disjoint, non-adjacent inclusive intervals of 1-indexed lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineIntervalSet {
	ranges: Vec<(u32, u32)>,
}

impl LineIntervalSet {
	pub fn new() -> Self {
		Self::default()
	}

	/// Build a set from arbitrary line numbers, coalescing adjacent and
	/// duplicate values into merged ranges.
	pub fn from_lines(lines: &[u32]) -> Self {
		let mut sorted = lines.to_vec();
		sorted.sort_unstable();
		sorted.dedup();
		let mut ranges: Vec<(u32, u32)> = Vec::new();
		for line in sorted {
			if let Some(last) = ranges.last_mut()
				&& last.1.checked_add(1) == Some(line)
			{
				last.1 = line;
				continue;
			}
			ranges.push((line, line));
		}
		Self { ranges }
	}

	pub fn is_empty(&self) -> bool {
		self.ranges.is_empty()
	}

	pub fn insert(&mut self, line: u32) {
		self.add_range(line, line);
	}

	/// Insert the inclusive range `start..=end`, merging overlaps and
	/// adjacency. Reversed ranges are ignored.
	pub fn add_range(&mut self, start: u32, end: u32) {
		if start > end {
			return;
		}
		let mut merged_start = start;
		let mut merged_end = end;
		let mut out = Vec::with_capacity(self.ranges.len() + 1);
		let mut inserted = false;
		for &(lo, hi) in &self.ranges {
			if hi.saturating_add(1) < merged_start {
				out.push((lo, hi));
			} else if merged_end.saturating_add(1) < lo {
				if !inserted {
					out.push((merged_start, merged_end));
					inserted = true;
				}
				out.push((lo, hi));
			} else {
				merged_start = merged_start.min(lo);
				merged_end = merged_end.max(hi);
			}
		}
		if !inserted {
			out.push((merged_start, merged_end));
		}
		self.ranges = out;
	}

	#[must_use]
	pub fn contains(&self, line: u32) -> bool {
		self
			.ranges
			.binary_search_by(|&(lo, hi)| {
				if line < lo {
					Ordering::Greater
				} else if line > hi {
					Ordering::Less
				} else {
					Ordering::Equal
				}
			})
			.is_ok()
	}

	#[must_use]
	pub fn ranges(&self) -> &[(u32, u32)] {
		&self.ranges
	}
}

/// One observed full-file version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
	/// Canonical path this version belongs to.
	pub path:       String,
	/// Full normalized (LF, no BOM) file text as observed.
	pub text:       String,
	/// Exact raw bytes read from disk (BOM and line endings intact), when the
	/// producer supplied them. This is the strict version authority: the short
	/// [`Snapshot::hash`] is only a UI tag and can collide.
	pub raw:        Option<Arc<[u8]>>,
	/// Content-derived tag for [`Snapshot::text`].
	pub hash:       String,
	/// 1-indexed lines a producer actually displayed. `None` means no
	/// provenance was recorded, which disables the seen-line guard.
	pub seen_lines: Option<LineIntervalSet>,
}

impl Snapshot {
	/// Exact raw bytes this version was recorded from, when available.
	pub fn raw_bytes(&self) -> Option<&[u8]> {
		self.raw.as_deref()
	}
}

/// Exact raw-version comparison for a requested snapshot tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawVersionStatus {
	/// No retained version for the tag, or it has no raw provenance.
	Missing,
	/// The latest retained version for the tag has these exact raw bytes.
	Matches,
	/// Raw bytes differ from the latest retained version for the tag.
	Differs,
}

#[derive(Debug)]
struct Inner {
	/// Per-path version history, newest first.
	versions:        HashMap<String, Vec<Snapshot>>,
	/// Canonical paths, least-recently-used first.
	recency:         Vec<String>,
	/// Global ceiling on retained text + raw bytes across all paths.
	max_total_bytes: usize,
}

impl Default for Inner {
	fn default() -> Self {
		Self {
			versions:        HashMap::new(),
			recency:         Vec::new(),
			max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
		}
	}
}

impl Inner {
	fn touch(&mut self, path: &str) {
		self.recency.retain(|entry| entry != path);
		self.recency.push(path.to_string());
	}

	fn total_bytes(&self) -> usize {
		self
			.versions
			.values()
			.flat_map(|history| history.iter())
			.map(|snapshot| snapshot.text.len() + snapshot.raw.as_ref().map_or(0, |raw| raw.len()))
			.sum()
	}

	fn evict(&mut self) {
		while self.versions.len() > MAX_PATHS {
			let Some(lru) = self.recency.first().cloned() else {
				break;
			};
			self.recency.remove(0);
			self.versions.remove(&lru);
		}
		while self.total_bytes() > self.max_total_bytes {
			if self.recency.len() > 1 {
				let lru = self.recency.remove(0);
				self.versions.remove(&lru);
				continue;
			}
			let Some(path) = self.recency.first() else {
				break;
			};
			let Some(history) = self.versions.get_mut(path) else {
				break;
			};
			if history.len() <= 1 {
				break;
			}
			history.pop();
		}
	}
}

/// In-memory, LRU-bounded snapshot store. Cheap to share: all state sits behind
/// one mutex and every lookup returns a clone.
#[derive(Debug, Default)]
pub struct SnapshotStore {
	inner: Mutex<Inner>,
}

impl SnapshotStore {
	/// Default store bounded by the 8 MiB low-profile total cap.
	pub fn new() -> Self {
		Self::default()
	}

	/// Store with an instance-specific total retained-byte cap (text plus raw
	/// bytes, across all paths and versions), for profile-adaptive limits.
	/// The per-file [`SNAPSHOT_MAX_BYTES`] cap still applies to every record.
	pub fn with_capacity(max_total_bytes: usize) -> Self {
		Self { inner: Mutex::new(Inner { max_total_bytes, ..Inner::default() }) }
	}

	/// Record `text` (normalized full file) for `path` and return its tag.
	/// Returns `None` when the text exceeds [`SNAPSHOT_MAX_BYTES`].
	///
	/// Recording byte-identical content again refreshes recency and unions any
	/// newly displayed lines; distinct texts that collide on the 16-bit tag are
	/// kept as separate versions because the tag is only an index. A snapshot
	/// recorded without raw bytes keeps any raw version already attached.
	pub fn record(&self, path: &str, text: &str, seen_lines: Option<&[u32]>) -> Option<String> {
		self.record_inner(path, None, text, seen_lines)
	}

	/// Record the exact raw bytes a read observed together with the normalized
	/// text and its tag. Strict version checks compare these bytes, so a
	/// normalized 4-hex tag collision cannot authorize an overwrite.
	pub fn record_with_raw(
		&self,
		path: &str,
		raw: &[u8],
		text: &str,
		seen_lines: Option<&[u32]>,
	) -> Option<String> {
		self.record_inner(path, Some(Arc::from(raw)), text, seen_lines)
	}

	/// Record already-shared raw bytes without copying them again.
	pub fn record_shared_raw(
		&self,
		path: &str,
		raw: Arc<[u8]>,
		text: &str,
		seen_lines: Option<&[u32]>,
	) -> Option<String> {
		self.record_inner(path, Some(raw), text, seen_lines)
	}

	fn record_inner(
		&self,
		path: &str,
		raw: Option<Arc<[u8]>>,
		text: &str,
		seen_lines: Option<&[u32]>,
	) -> Option<String> {
		if text.len() > SNAPSHOT_MAX_BYTES
			|| raw
				.as_ref()
				.is_some_and(|bytes| bytes.len() > SNAPSHOT_MAX_BYTES)
		{
			return None;
		}
		let incoming_bytes = text.len() + raw.as_ref().map_or(0, |bytes| bytes.len());
		let hash = compute_file_hash(text);
		let mut inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		if incoming_bytes > inner.max_total_bytes {
			return None;
		}
		inner.touch(path);
		let mut refreshed = false;
		{
			let history = inner.versions.entry(path.to_string()).or_default();
			if let Some(index) = history
				.iter()
				.position(|snapshot| snapshot.hash == hash && snapshot.text == text)
			{
				if let Some(raw) = &raw {
					history[index].raw = Some(Arc::clone(raw));
				}
				merge_seen_lines(&mut history[index], seen_lines);
				let existing = history.remove(index);
				history.insert(0, existing);
				refreshed = true;
			}
		}
		if !refreshed {
			let mut snapshot = Snapshot {
				path: path.to_string(),
				text: text.to_string(),
				raw,
				hash: hash.clone(),
				seen_lines: None,
			};
			merge_seen_lines(&mut snapshot, seen_lines);
			let history = inner.versions.entry(path.to_string()).or_default();
			history.insert(0, snapshot);
			history.truncate(MAX_VERSIONS_PER_PATH);
		}
		inner.evict();
		Some(hash)
	}

	/// Status of the most recent retained version tagged `hash` against the
	/// live raw bytes. `Missing` covers both no version and no raw provenance.
	pub fn raw_status(&self, path: &str, hash: &str, raw: &[u8]) -> RawVersionStatus {
		let inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		let Some(snapshot) = inner
			.versions
			.get(path)
			.and_then(|history| history.iter().find(|snapshot| snapshot.hash == hash))
		else {
			return RawVersionStatus::Missing;
		};
		match snapshot.raw.as_deref() {
			None => RawVersionStatus::Missing,
			Some(stored) if stored == raw => RawVersionStatus::Matches,
			Some(_) => RawVersionStatus::Differs,
		}
	}

	/// Merge displayed lines into the version tagged `hash`.
	pub fn record_seen_lines(&self, path: &str, hash: &str, lines: &[u32]) {
		let mut inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		let Some(history) = inner.versions.get_mut(path) else {
			return;
		};
		let Some(snapshot) = history.iter_mut().find(|snapshot| snapshot.hash == hash) else {
			return;
		};
		merge_seen_lines(snapshot, Some(lines));
	}

	/// Most-recently recorded version for `path`.
	pub fn head(&self, path: &str) -> Option<Snapshot> {
		let inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner.versions.get(path)?.first().cloned()
	}

	/// Exact raw bytes of the latest recorded version, when it has them. The
	/// `write` overwrite hook compares this with a fresh file-version check
	/// before publishing.
	pub fn latest_raw(&self, path: &str) -> Option<Arc<[u8]>> {
		let inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner.versions.get(path)?.first()?.raw.clone()
	}

	/// Retained version for `path` whose tag equals `hash`.
	pub fn by_hash(&self, path: &str, hash: &str) -> Option<Snapshot> {
		let inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner
			.versions
			.get(path)?
			.iter()
			.find(|snapshot| snapshot.hash == hash)
			.cloned()
	}

	/// Retained version for `path` whose text equals `text`.
	pub fn by_content(&self, path: &str, text: &str) -> Option<Snapshot> {
		let inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner
			.versions
			.get(path)?
			.iter()
			.find(|snapshot| snapshot.text == text)
			.cloned()
	}

	/// Drop the version history for one path.
	pub fn invalidate(&self, path: &str) {
		let mut inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner.versions.remove(path);
		inner.recency.retain(|entry| entry != path);
	}

	/// Move retained history from `from` to `to` so tags minted from reads of
	/// the source path stay valid at the destination.
	pub fn relocate(&self, from: &str, to: &str) {
		let mut inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		let Some(mut moved) = inner.versions.remove(from) else {
			return;
		};
		inner.recency.retain(|entry| entry != from);
		for snapshot in &mut moved {
			snapshot.path = to.to_string();
		}
		let history = inner.versions.entry(to.to_string()).or_default();
		let mut merged: Vec<Snapshot> = Vec::new();
		for snapshot in moved.into_iter().chain(history.drain(..)) {
			if let Some(existing) = merged.iter_mut().find(|seen| seen.hash == snapshot.hash) {
				if existing.raw.is_none() {
					existing.raw = snapshot.raw;
				}
				continue;
			}
			merged.push(snapshot);
		}
		merged.truncate(MAX_VERSIONS_PER_PATH);
		*history = merged;
		inner.touch(to);
		inner.evict();
	}

	/// Drop every version history.
	pub fn clear(&self) {
		let mut inner = self
			.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		inner.versions.clear();
		inner.recency.clear();
	}
}

fn merge_seen_lines(snapshot: &mut Snapshot, lines: Option<&[u32]>) {
	let Some(lines) = lines else { return };
	if lines.is_empty() {
		return;
	}
	let seen = snapshot.seen_lines.get_or_insert_with(LineIntervalSet::new);
	for line in lines {
		seen.insert(*line);
	}
}

/// Lexically normalize a path into the stable key the store uses: collapses
/// `.` and `..` components without touching the filesystem, so existing and
/// not-yet-created paths (creates) share one key. No symlink resolution is
/// performed here: hosts must pass one stable spelling of the workspace root,
/// and a symlinked root keeps its logical path rather than its physical one.
pub fn canonical_key(path: &Path) -> String {
	let mut normalized = PathBuf::new();
	for component in path.components() {
		match component {
			Component::CurDir => {},
			Component::ParentDir => {
				if normalized.file_name().is_some() {
					normalized.pop();
				} else if !normalized.has_root() {
					normalized.push(component.as_os_str());
				}
			},
			_ => normalized.push(component.as_os_str()),
		}
	}
	normalized.to_string_lossy().into_owned()
}

/// Stable snapshot-store key for a workspace-relative `path`: the normalized
/// key of the workspace root joined with `path`. Hosts without a filesystem
/// root (in-memory/test workspaces) fall back to `path` unchanged.
pub fn snapshot_key(workspace: Option<&Path>, path: &str) -> String {
	match workspace {
		Some(root) => canonical_key(&root.join(path)),
		None => path.to_string(),
	}
}

/// Section header line (`[path#TAG]`) for a displayed path.
pub fn format_header(display_path: &str, tag: &str) -> String {
	format!("[{display_path}#{tag}]")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn line_interval_set_merges_overlaps_and_adjacent_ranges() {
		let mut set = LineIntervalSet::new();
		assert!(set.is_empty());
		set.insert(5);
		set.insert(3);
		set.insert(4);
		assert_eq!(set.ranges(), &[(3, 5)]);
		set.add_range(7, 9);
		assert_eq!(set.ranges(), &[(3, 5), (7, 9)]);
		assert!(!set.contains(6));
		set.add_range(6, 6);
		assert_eq!(set.ranges(), &[(3, 9)]);
		set.add_range(1, 2);
		assert_eq!(set.ranges(), &[(1, 9)]);
		set.add_range(12, 15);
		set.add_range(10, 11);
		assert_eq!(set.ranges(), &[(1, 15)]);
		assert!(set.contains(1));
		assert!(set.contains(15));
		assert!(!set.contains(16));
		set.add_range(9, 9);
		set.add_range(5, 4);
		assert_eq!(set.ranges(), &[(1, 15)]);
		assert_eq!(LineIntervalSet::from_lines(&[9, 1, 2, 5, 4, 1, 3, 10]).ranges(), &[
			(1, 5),
			(9, 10),
		]);
	}

	#[test]
	fn seen_lines_merge_into_intervals_and_empty_stays_none() {
		let store = SnapshotStore::new();
		let tag = store
			.record("f.txt", "one\ntwo\nthree\nfour\nfive\n", Some(&[1, 5]))
			.expect("record");
		store.record_seen_lines("f.txt", &tag, &[2, 3, 5]);
		let seen = store.head("f.txt").expect("head").seen_lines.expect("seen");
		assert_eq!(seen.ranges(), &[(1, 3), (5, 5)]);
		let empty_tag = store.record("g.txt", "x\n", Some(&[])).expect("record");
		assert_eq!(store.head("g.txt").expect("head").seen_lines, None);
		store.record("g.txt", "x\n", Some(&[7])).expect("record");
		store.record_seen_lines("g.txt", &empty_tag, &[8]);
		assert_eq!(
			store.head("g.txt").expect("head").seen_lines,
			Some(LineIntervalSet::from_lines(&[7, 8]))
		);
	}

	#[test]
	fn store_capacity_is_instance_scoped_and_evicts_adaptively() {
		let store = SnapshotStore::with_capacity(20);
		store.record("a.txt", "0123456789", None).expect("a");
		store.record("b.txt", "0123456789", None).expect("b");
		assert!(store.head("a.txt").is_some());
		assert!(store.head("b.txt").is_some());
		store.record("c.txt", "0123456789", None).expect("c");
		assert!(store.head("a.txt").is_none(), "least-recently-used path evicted");
		assert!(store.head("b.txt").is_some());
		assert!(store.head("c.txt").is_some());

		// A default store is independent of the small one above.
		let default = SnapshotStore::new();
		for path in ["a.txt", "b.txt", "c.txt"] {
			default.record(path, "0123456789", None).expect("records");
		}
		assert!(default.head("a.txt").is_some());
		assert!(default.head("b.txt").is_some());
		assert!(default.head("c.txt").is_some());

		// One path over budget trims its oldest version instead of keeping
		// the whole history.
		let single = SnapshotStore::with_capacity(20);
		single.record("x.txt", "1234567890", None).expect("v1");
		single.record("x.txt", "12345678901", None).expect("v2");
		assert_eq!(single.head("x.txt").expect("head").text, "12345678901");
		assert!(single.by_content("x.txt", "1234567890").is_none());

		// A record that cannot fit the instance cap is refused.
		let tiny = SnapshotStore::with_capacity(4);
		assert!(tiny.record("tiny.txt", "12345", None).is_none());
		assert!(tiny.head("tiny.txt").is_none());
	}

	#[test]
	fn snapshot_key_uses_workspace_root_and_relative_fallback() {
		assert_eq!(snapshot_key(None, "src/f.rs"), "src/f.rs");
		let dir = std::env::temp_dir().join(format!("aragent-snapshot-key-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(dir.join("src")).expect("mkdir");
		std::fs::write(dir.join("src/f.rs"), "x\n").expect("write");
		let existing = std::fs::canonicalize(dir.join("src/f.rs")).expect("canon");
		assert_eq!(snapshot_key(Some(&dir), "src/f.rs"), existing.to_string_lossy().into_owned());
		let missing = std::fs::canonicalize(dir.join("src"))
			.expect("canon dir")
			.join("missing.rs");
		assert_eq!(
			snapshot_key(Some(&dir), "src/missing.rs"),
			missing.to_string_lossy().into_owned()
		);
		std::fs::remove_dir_all(&dir).expect("cleanup");
	}
}
