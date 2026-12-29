//! `VirtualWorkspace`: prepare-all staging over the existing
//! [`Workspace`](crate::ports::Workspace) port (the trait is
//! unchanged). Callers load every touched existing path, apply
//! their edits to the staged working copies in memory, and commit
//! once. A prepare failure therefore touches nothing on disk.
//!
//! Commit writes staged files sequentially — creates and updates
//! first (in load order), then removals, so a move writes its
//! destination before removing its source. On any write/remove
//! failure or cancellation the already-committed entries are
//! compensated in reverse order from their staged `before`
//! snapshots (created files are removed again); rollback uses the
//! non-cancelled host calls so a cancelled signal cannot abort
//! the compensation itself. The outcome is reported honestly:
//! files whose rollback failed (or whose `before` was a too-large
//! file that could not be read whole) are listed as not rolled
//! back instead of being silently claimed restored. No lock is
//! held across an await: staging is owned, lock-free data.

use super::text::DecodedText;
use crate::{
	domain::{ApiError, ErrorCode, Result},
	ports::{BoundedFile, CancelSignal, Workspace, is_cancelled},
};

/// What a probe learned about one path's current staged state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Probe {
	/// The file exists in the staged working copy (loaded whole,
	/// or created/updated by an earlier staged op).
	Present,
	/// No file at this path in the staged working copy.
	Absent,
	/// The file exists but exceeds the whole-file read cap; its
	/// contents were not materialized.
	TooLarge { limit: usize },
}

#[derive(Debug, Clone)]
struct StagedFile {
	path:             String,
	before:           Option<DecodedText>,
	before_mode:      Option<u32>,
	before_too_large: Option<usize>,
	working:          Option<DecodedText>,
	unloaded_exists:  bool,
}

impl StagedFile {
	fn exists_working(&self) -> bool {
		self.working.is_some() || self.unloaded_exists
	}

	fn changed(&self) -> bool {
		match (&self.before, &self.working) {
			// A too-large file still present is unchanged; the
			// same entry with `unloaded_exists` cleared was
			// staged for deletion and that is a change.
			(None, None) => self.before_too_large.is_some() && !self.unloaded_exists,
			(Some(before), Some(working)) => before.encode() != working.encode(),
			(Some(_), None) => true,
			(None, Some(_)) => true,
		}
	}

	fn is_removal(&self) -> bool {
		self.working.is_none() && (self.before.is_some() || self.before_too_large.is_some())
	}
}

/// Outcome of one commit attempt.
#[derive(Debug, Clone, Default)]
pub(crate) struct CommitReport {
	/// Paths whose staged content is now live (never rolled back).
	pub applied:         Vec<String>,
	/// Paths that were committed and then successfully restored
	/// to their `before` state.
	pub rolled_back:     Vec<String>,
	/// Paths committed but not (fully) restored: rollback failed,
	/// or the `before` content was never readable whole.
	pub not_rolled_back: Vec<String>,
}

/// A failed commit plus its honest per-path outcome.
#[derive(Debug)]
pub(crate) struct CommitFailure {
	pub error:       ApiError,
	pub report:      CommitReport,
	pub failed_path: Option<String>,
}

/// Staged prepare-all workspace over one tool call's edits.
pub(crate) struct VirtualWorkspace<'a> {
	workspace:    &'a dyn Workspace,
	cancel:       CancelSignal,
	staged:       Vec<StagedFile>,
	/// Synchronous prepare→commit batches (`edit`/`apply_patch`)
	/// already hold the staged bytes from this same call; the
	/// commit-phase CAS re-read would be a second full read of
	/// every changed file, so those paths set this and skip it.
	/// Staged `ast_edit` resolve keeps its own re-read+hash check.
	assume_fresh: bool,
}

impl<'a> VirtualWorkspace<'a> {
	pub(crate) fn new(workspace: &'a dyn Workspace, cancel: CancelSignal) -> Self {
		Self { workspace, cancel, staged: Vec::new(), assume_fresh: false }
	}

	/// Skip the commit-phase CAS re-read (see `assume_fresh`).
	pub(crate) fn with_assume_fresh(mut self) -> Self {
		self.assume_fresh = true;
		self
	}

	/// Host workspace root when it has one (`None` for relative-only hosts).
	pub(crate) fn root(&self) -> Option<&std::path::Path> {
		self.workspace.root()
	}

	fn index_of(&self, path: &str) -> Option<usize> {
		self.staged.iter().position(|entry| entry.path == path)
	}

	/// Load `path` into staging if needed and report its state.
	/// A too-large file stages an `unloaded_exists` entry (only a
	/// delete may proceed from that state; content-bearing ops
	/// must refuse it before commit via [`Self::load`]).
	pub(crate) async fn probe(&mut self, path: &str) -> Result<Probe> {
		if let Some(index) = self.index_of(path) {
			let entry = &self.staged[index];
			return Ok(match entry {
				entry if entry.working.is_some() => Probe::Present,
				entry if entry.unloaded_exists => {
					Probe::TooLarge { limit: entry.before_too_large.unwrap_or(0) }
				},
				_ => Probe::Absent,
			});
		}
		let loaded = self
			.workspace
			.read_whole_cancelled(path, self.cancel.clone())
			.await;
		let entry = match loaded {
			Ok(BoundedFile::Whole(text)) => {
				let decoded = DecodedText::decode(&text)
					.map_err(|error| ApiError::new(error.code, format!("{path}: {}", error.message)))?;
				let before_mode = self.workspace.file_mode(path).await.ok().flatten();
				StagedFile {
					path: path.to_string(),
					before: Some(decoded.clone()),
					before_mode,
					before_too_large: None,
					working: Some(decoded),
					unloaded_exists: false,
				}
			},
			Ok(BoundedFile::TooLarge { limit }) => StagedFile {
				path:             path.to_string(),
				before:           None,
				before_mode:      None,
				before_too_large: Some(limit),
				working:          None,
				unloaded_exists:  true,
			},
			Err(error) if error.code == ErrorCode::NotFound => StagedFile {
				path:             path.to_string(),
				before:           None,
				before_mode:      None,
				before_too_large: None,
				working:          None,
				unloaded_exists:  false,
			},
			Err(error) => return Err(error),
		};
		let probe = if entry.working.is_some() {
			Probe::Present
		} else if entry.unloaded_exists {
			Probe::TooLarge { limit: entry.before_too_large.unwrap_or(0) }
		} else {
			Probe::Absent
		};
		self.staged.push(entry);
		Ok(probe)
	}

	/// The staged working copy of an existing, whole-readable file.
	pub(crate) async fn load(&mut self, path: &str) -> Result<&DecodedText> {
		match self.probe(path).await? {
			Probe::Present => {
				let index = self.index_of(path).expect("probed present");
				Ok(self.staged[index]
					.working
					.as_ref()
					.expect("present has working copy"))
			},
			Probe::Absent => {
				Err(ApiError::new(ErrorCode::NotFound, format!("{path}: file not found")))
			},
			Probe::TooLarge { limit } => Err(ApiError::invalid_request(format!(
				"{path}: file is too large to read ({limit}-byte read cap); refusing to rewrite a \
				 truncated read"
			))),
		}
	}

	/// Whether `path` exists in the staged working copy.
	pub(crate) async fn exists(&mut self, path: &str) -> Result<bool> {
		Ok(self.probe(path).await? != Probe::Absent)
	}

	/// Stage a creation. Errors when the path already exists in
	/// the staged working copy.
	pub(crate) async fn create(&mut self, path: &str, content: DecodedText) -> Result<()> {
		if self.exists(path).await? {
			return Err(ApiError::conflict(format!("{path}: file already exists")));
		}
		let index = self.index_of(path).expect("probed");
		self.staged[index].working = Some(content);
		self.staged[index].unloaded_exists = false;
		Ok(())
	}

	/// Stage a deletion. A too-large file may be deleted from its
	/// `unloaded_exists` state (its content is never read); such a
	/// deletion cannot be rolled back and is reported as such.
	pub(crate) async fn delete(&mut self, path: &str) -> Result<()> {
		match self.probe(path).await? {
			Probe::Absent => {
				Err(ApiError::new(ErrorCode::NotFound, format!("{path}: file not found")))
			},
			Probe::Present | Probe::TooLarge { .. } => {
				let index = self.index_of(path).expect("probed");
				self.staged[index].working = None;
				self.staged[index].unloaded_exists = false;
				Ok(())
			},
		}
	}

	/// Replace the staged working copy (or stage a deletion with
	/// `None`) after a successful [`Self::load`] or [`Self::create`].
	pub(crate) fn set_working(&mut self, path: &str, working: Option<DecodedText>) -> Result<()> {
		let index = self
			.index_of(path)
			.ok_or_else(|| ApiError::internal(format!("{path}: not staged")))?;
		self.staged[index].working = working;
		self.staged[index].unloaded_exists = false;
		Ok(())
	}

	/// The current staged working copy, if the file exists staged.
	#[must_use]
	pub(crate) fn working(&self, path: &str) -> Option<&DecodedText> {
		self
			.index_of(path)
			.and_then(|index| self.staged[index].working.as_ref())
	}

	/// Encoded staged working copy (empty string when staged as
	/// deleted/absent).
	#[must_use]
	pub(crate) fn after_text(&self, path: &str) -> String {
		self
			.working(path)
			.map_or_else(String::new, DecodedText::encode)
	}

	/// Re-read `path` and compare against the staged `before`
	/// bytes — the donor expected-bytes compare-and-swap from
	/// `fsops::commit_text` (MIT): a file changed by another
	/// writer after prepare is never silently overwritten.
	/// Creations (no `before`) must still be absent. A too-large
	/// deletion has no materialized `before` bytes to compare
	/// (its content is never read whole), so its check is
	/// skipped; that divergence is inherent to the unloaded
	/// staging state. The re-read→write window remains a
	/// check-then-act race, exactly as in the donor.
	async fn check_expected(
		&self,
		path: &str,
		expected: Option<&str>,
		before_too_large: bool,
	) -> std::result::Result<(), ApiError> {
		let changed = || {
			ApiError::conflict(format!(
				"{path} changed after the edit was prepared; re-read it and re-issue the edit"
			))
		};
		match expected {
			Some(expected) => {
				match self
					.workspace
					.read_whole_cancelled(path, self.cancel.clone())
					.await
				{
					Ok(BoundedFile::Whole(current)) if current == expected => Ok(()),
					Ok(BoundedFile::Whole(_)) | Ok(BoundedFile::TooLarge { .. }) => Err(changed()),
					Err(error) if error.code == ErrorCode::NotFound => Err(changed()),
					Err(error) => Err(error),
				}
			},
			None if before_too_large => Ok(()),
			None => {
				match self
					.workspace
					.read_whole_cancelled(path, self.cancel.clone())
					.await
				{
					Err(error) if error.code == ErrorCode::NotFound => Ok(()),
					Ok(_) => Err(ApiError::conflict(format!(
						"{path} already exists (created after the edit was prepared); re-read it and \
						 re-issue the edit"
					))),
					Err(error) => Err(error),
				}
			},
		}
	}

	/// Commit every changed staged entry: writes (creates and
	/// updates) in load order first, then removals. Each entry
	/// first re-checks its expected `before` bytes (see
	/// [`Self::check_expected`]). On failure or cancellation,
	/// committed entries are rolled back in reverse commit
	/// order and the failure is reported with the per-path
	/// outcome; nothing is claimed applied that was restored.
	pub(crate) async fn commit(self) -> std::result::Result<CommitReport, CommitFailure> {
		let mut order: Vec<usize> = Vec::new();
		for (index, entry) in self.staged.iter().enumerate() {
			if entry.changed() && !entry.is_removal() {
				order.push(index);
			}
		}
		for (index, entry) in self.staged.iter().enumerate() {
			if entry.changed() && entry.is_removal() {
				order.push(index);
			}
		}
		let mut committed: Vec<usize> = Vec::new();
		let mut failure: Option<(ApiError, Option<String>)> = None;
		for &index in &order {
			if is_cancelled(&self.cancel) {
				failure = Some((ApiError::cancelled(), None));
				break;
			}
			// Own the path/content before awaiting: no staged
			// borrow is held across a suspension point.
			let path = self.staged[index].path.clone();
			let content = self.staged[index].working.as_ref().map(DecodedText::encode);
			let expected = self.staged[index].before.as_ref().map(DecodedText::encode);
			let before_too_large = self.staged[index].before_too_large.is_some();
			if !self.assume_fresh {
				if let Err(error) = self
					.check_expected(&path, expected.as_deref(), before_too_large)
					.await
				{
					failure = Some((error, Some(path)));
					break;
				}
			}
			let result = match &content {
				Some(content) => {
					self
						.workspace
						.write_text_cancelled(&path, content, self.cancel.clone())
						.await
				},
				None => {
					self
						.workspace
						.remove_file_cancelled(&path, self.cancel.clone())
						.await
				},
			};
			match result {
				Ok(()) => committed.push(index),
				Err(error) => {
					failure = Some((error, Some(path)));
					break;
				},
			}
		}
		let Some((error, failed_path)) = failure else {
			return Ok(CommitReport {
				applied:         order
					.iter()
					.map(|&index| self.staged[index].path.clone())
					.collect(),
				rolled_back:     Vec::new(),
				not_rolled_back: Vec::new(),
			});
		};
		// Compensating rollback in reverse commit order. Uses the
		// plain (non-cancelled) host calls: a cancelled signal
		// must not abort the compensation of already-live writes.
		let mut report = CommitReport::default();
		for &index in committed.iter().rev() {
			let path = self.staged[index].path.clone();
			let before = self.staged[index].before.clone();
			let before_mode = self.staged[index].before_mode;
			let before_too_large = self.staged[index].before_too_large;
			let restored = match &before {
				Some(before) => {
					let content = before.encode();
					self
						.workspace
						.write_text_with_mode(&path, &content, before_mode)
						.await
						.is_ok()
				},
				None if before_too_large.is_some() => false,
				None => match self.workspace.remove_file(&path).await {
					Ok(()) => true,
					Err(error) => error.code == ErrorCode::NotFound,
				},
			};
			if restored {
				report.rolled_back.push(path);
			} else {
				report.not_rolled_back.push(path.clone());
				report.applied.push(path);
			}
		}
		Err(CommitFailure { error, report, failed_path })
	}
}

#[cfg(test)]
pub(crate) mod test_support {
	use std::{collections::HashMap, sync::Mutex};

	use super::super::text::DecodedText;
	use crate::{
		domain::{ApiError, ErrorCode, Result},
		ports::{BoundedFile, WHOLE_FILE_READ_LIMIT, Workspace, slice_read_text},
	};

	/// In-memory workspace with scriptable write/remove failures,
	/// a per-path too-large report, and a cancel flip after N
	/// successful writes — enough to drive every rollback path.
	pub(crate) struct MemoryWorkspace {
		pub files:           Mutex<HashMap<String, String>>,
		modes:               Mutex<HashMap<String, u32>>,
		too_large_paths:     Mutex<Vec<String>>,
		fail_write_at:       Mutex<Option<usize>>,
		fail_remove_at:      Mutex<Option<usize>>,
		cancel_after_writes: Mutex<Option<usize>>,
		write_count:         Mutex<usize>,
		remove_count:        Mutex<usize>,
		cancel_slot:         Mutex<Option<tokio::sync::watch::Sender<bool>>>,
	}

	impl MemoryWorkspace {
		#[must_use]
		pub(crate) fn new(files: &[(&str, &str)]) -> Self {
			Self::with_cancel_slot(files, None)
		}

		#[must_use]
		pub(crate) fn with_cancel_slot(
			files: &[(&str, &str)],
			cancel_slot: Option<tokio::sync::watch::Sender<bool>>,
		) -> Self {
			Self {
				files:               Mutex::new(
					files
						.iter()
						.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
						.collect(),
				),
				modes:               Mutex::new(
					files
						.iter()
						.map(|(k, _)| ((*k).to_owned(), 0o600))
						.collect(),
				),
				too_large_paths:     Mutex::new(Vec::new()),
				fail_write_at:       Mutex::new(None),
				fail_remove_at:      Mutex::new(None),
				cancel_after_writes: Mutex::new(None),
				write_count:         Mutex::new(0),
				remove_count:        Mutex::new(0),
				cancel_slot:         Mutex::new(cancel_slot),
			}
		}

		pub(crate) fn mark_too_large(&self, path: &str) {
			self
				.too_large_paths
				.lock()
				.expect("too large lock")
				.push(path.to_string());
		}

		pub(crate) fn set_fail_write_at(&self, at: Option<usize>) {
			*self.fail_write_at.lock().expect("fail write lock") = at;
		}

		pub(crate) fn set_fail_remove_at(&self, at: Option<usize>) {
			*self.fail_remove_at.lock().expect("fail remove lock") = at;
		}

		pub(crate) fn set_cancel_after_writes(&self, at: Option<usize>) {
			*self.cancel_after_writes.lock().expect("cancel after lock") = at;
		}

		#[must_use]
		pub(crate) fn file_text(&self, path: &str) -> Option<String> {
			self.files.lock().expect("files lock").get(path).cloned()
		}

		pub(crate) fn set_mode(&self, path: &str, mode: u32) {
			self
				.modes
				.lock()
				.expect("modes lock")
				.insert(path.to_string(), mode);
		}

		#[must_use]
		pub(crate) fn mode_of(&self, path: &str) -> Option<u32> {
			self.modes.lock().expect("modes lock").get(path).copied()
		}

		fn flip_cancel_if_due(&self, count: usize) {
			if *self.cancel_after_writes.lock().expect("cancel after lock") == Some(count) {
				if let Some(sender) = self.cancel_slot.lock().expect("slot").as_ref() {
					let _ = sender.send(true);
				}
			}
		}
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files lock")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			slice_read_text(&text, offset, limit)
		}

		async fn read_whole(&self, path: &str) -> Result<BoundedFile> {
			if self
				.too_large_paths
				.lock()
				.expect("too large lock")
				.iter()
				.any(|too_large| too_large == path)
			{
				if self.files.lock().expect("files lock").contains_key(path) {
					return Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT });
				}
				return Err(ApiError::new(ErrorCode::NotFound, "file not found"));
			}
			Ok(BoundedFile::Whole(self.read_text(path, None, None).await?))
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self.write_text_with_mode(path, content, None).await
		}

		async fn file_mode(&self, path: &str) -> Result<Option<u32>> {
			Ok(self.mode_of(path))
		}

		async fn write_text_with_mode(
			&self,
			path: &str,
			content: &str,
			mode: Option<u32>,
		) -> Result<()> {
			DecodedText::decode(content).map_err(|error| ApiError::new(error.code, error.message))?;
			let mut count = self.write_count.lock().expect("write count");
			*count += 1;
			let this_write = *count;
			if *self.fail_write_at.lock().expect("fail write lock") == Some(this_write) {
				return Err(ApiError::internal("simulated write failure"));
			}
			let existed = self
				.files
				.lock()
				.expect("files lock")
				.insert(path.to_string(), content.to_string())
				.is_some();
			if let Some(mode) = mode {
				self
					.modes
					.lock()
					.expect("modes lock")
					.insert(path.to_string(), mode);
			} else if !existed {
				self
					.modes
					.lock()
					.expect("modes lock")
					.insert(path.to_string(), 0o600);
			}
			drop(count);
			self.flip_cancel_if_due(this_write);
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn remove_file(&self, rel: &str) -> Result<()> {
			let mut count = self.remove_count.lock().expect("remove count");
			*count += 1;
			let this_remove = *count;
			if *self.fail_remove_at.lock().expect("fail remove lock") == Some(this_remove) {
				return Err(ApiError::internal("simulated remove failure"));
			}
			self
				.files
				.lock()
				.expect("files lock")
				.remove(rel)
				.map(|_| ())
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			self.modes.lock().expect("modes lock").remove(rel);
			Ok(())
		}
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{test_support::MemoryWorkspace, *};
	use crate::edit_core::text::DecodedText;

	fn decoded(text: &str) -> DecodedText {
		DecodedText::decode(text).expect("decode")
	}

	#[tokio::test]
	async fn commit_failure_rolls_back_prior_writes_in_reverse() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n"), ("b.txt", "b\n")]));
		workspace.set_fail_write_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		for path in ["a.txt", "b.txt"] {
			let mut next = vw.load(path).await.expect("load").clone();
			next.splice_lines(0, 1, vec!["changed".to_string()]);
			vw.set_working(path, Some(next)).expect("stage");
		}
		let failure = vw.commit().await.expect_err("second write fails");
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(workspace.file_text("b.txt").as_deref(), Some("b\n"));
		assert_eq!(failure.report.rolled_back, ["a.txt"]);
		assert!(failure.report.applied.is_empty());
		assert!(failure.report.not_rolled_back.is_empty());
		assert_eq!(failure.failed_path.as_deref(), Some("b.txt"));
	}

	#[tokio::test]
	async fn add_then_fail_removes_created_file() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n")]));
		workspace.set_fail_write_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		vw.create("new.txt", decoded("new\n"))
			.await
			.expect("create");
		let mut next = vw.load("a.txt").await.expect("load").clone();
		next.splice_lines(0, 1, vec!["changed".to_string()]);
		vw.set_working("a.txt", Some(next)).expect("stage");
		let failure = vw.commit().await.expect_err("update write fails");
		assert_eq!(workspace.file_text("new.txt"), None);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(failure.report.rolled_back, ["new.txt"]);
	}

	#[tokio::test]
	async fn cancel_between_move_writes_rolls_back_destination() {
		let (tx, rx) = tokio::sync::watch::channel(false);
		let workspace =
			Arc::new(MemoryWorkspace::with_cancel_slot(&[("src.txt", "body\n")], Some(tx)));
		workspace.set_cancel_after_writes(Some(1));
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let content = vw.load("src.txt").await.expect("load").clone();
		vw.create("dst.txt", content).await.expect("create dest");
		vw.set_working("src.txt", None)
			.expect("stage source delete");
		let failure = vw.commit().await.expect_err("cancelled after dest write");
		assert_eq!(failure.error.code, ErrorCode::Cancelled);
		// Destination write landed, then compensation removed it;
		// the source removal never ran, so the source is intact.
		assert_eq!(workspace.file_text("dst.txt"), None);
		assert_eq!(workspace.file_text("src.txt").as_deref(), Some("body\n"));
		assert_eq!(failure.report.rolled_back, ["dst.txt"]);
		assert!(failure.report.applied.is_empty());
	}

	#[tokio::test]
	async fn rollback_failure_is_reported_not_hidden() {
		// Created file whose compensating remove fails: it stays
		// live and is reported as not rolled back.
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n")]));
		workspace.set_fail_write_at(Some(2));
		workspace.set_fail_remove_at(Some(1));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		vw.create("new.txt", decoded("new\n"))
			.await
			.expect("create");
		let mut next = vw.load("a.txt").await.expect("load").clone();
		next.splice_lines(0, 1, vec!["changed".to_string()]);
		vw.set_working("a.txt", Some(next)).expect("stage");
		let failure = vw.commit().await.expect_err("commit fails");
		assert_eq!(workspace.file_text("new.txt").as_deref(), Some("new\n"));
		assert_eq!(failure.report.not_rolled_back, ["new.txt"]);
		assert_eq!(failure.report.applied, ["new.txt"]);
		assert!(failure.report.rolled_back.is_empty());
	}

	#[tokio::test]
	async fn too_large_load_refuses_and_delete_stays_unrollbackable() {
		let workspace =
			Arc::new(MemoryWorkspace::new(&[("big.txt", "x\n"), ("a.txt", "a\n"), ("c.txt", "c\n")]));
		workspace.mark_too_large("big.txt");
		// Removals commit big.txt (1) then c.txt (2, fails).
		workspace.set_fail_remove_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let error = vw.load("big.txt").await.expect_err("too large refused");
		assert!(error.message.contains("too large"), "{}", error.message);
		// Deleting the too-large file stages without reading it.
		vw.delete("big.txt").await.expect("delete stages");
		let mut next = vw.load("a.txt").await.expect("load a").clone();
		next.splice_lines(0, 1, vec!["changed".to_string()]);
		vw.set_working("a.txt", Some(next)).expect("stage a");
		vw.delete("c.txt").await.expect("delete c stages");
		let failure = vw.commit().await.expect_err("second removal fails");
		// big.txt's deletion committed and cannot be restored
		// (its content was never read whole); a.txt was restored.
		assert_eq!(workspace.file_text("big.txt"), None);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(workspace.file_text("c.txt").as_deref(), Some("c\n"));
		assert_eq!(failure.report.not_rolled_back, ["big.txt"]);
		assert_eq!(failure.report.rolled_back, ["a.txt"]);
	}

	#[tokio::test]
	async fn move_rollback_restores_source_and_removes_destination() {
		let workspace =
			Arc::new(MemoryWorkspace::new(&[("src.txt", "body\n"), ("other.txt", "other\n")]));
		workspace.set_mode("src.txt", 0o751);
		// Commit order: writes first (destination), then removals
		// (source, then other.txt fails). Rollback must restore the
		// source bytes + mode and remove the created destination.
		workspace.set_fail_remove_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		vw.create("dst.txt", decoded("body\n"))
			.await
			.expect("create dest");
		vw.load("src.txt").await.expect("load source");
		vw.set_working("src.txt", None)
			.expect("stage source delete");
		vw.delete("other.txt").await.expect("stage other delete");
		let failure = vw.commit().await.expect_err("second removal fails");
		assert_eq!(workspace.file_text("src.txt").as_deref(), Some("body\n"));
		assert_eq!(workspace.mode_of("src.txt"), Some(0o751));
		assert_eq!(workspace.file_text("dst.txt"), None);
		assert_eq!(workspace.file_text("other.txt").as_deref(), Some("other\n"));
		assert_eq!(failure.report.rolled_back, ["src.txt", "dst.txt"]);
		assert!(failure.report.not_rolled_back.is_empty());
		assert!(failure.report.applied.is_empty());
	}

	#[tokio::test]
	async fn rollback_restores_deleted_file_mode() {
		let workspace =
			Arc::new(MemoryWorkspace::new(&[("del.txt", "body\n"), ("other.txt", "other\n")]));
		workspace.set_mode("del.txt", 0o755);
		// Removals commit del.txt first, then other.txt fails; rollback
		// must recreate del.txt with its original POSIX mode.
		workspace.set_fail_remove_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		vw.delete("del.txt").await.expect("stage delete");
		vw.delete("other.txt").await.expect("stage delete");
		let failure = vw.commit().await.expect_err("second removal fails");
		assert_eq!(workspace.file_text("del.txt").as_deref(), Some("body\n"));
		assert_eq!(workspace.mode_of("del.txt"), Some(0o755));
		assert_eq!(failure.report.rolled_back, ["del.txt"]);
		assert!(failure.report.not_rolled_back.is_empty());
	}

	#[tokio::test]
	async fn unchanged_entries_are_not_written() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n")]));
		workspace.set_fail_write_at(Some(1));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let _ = vw.load("a.txt").await.expect("load");
		let report = vw.commit().await.expect("no changes, no writes");
		assert!(report.applied.is_empty());
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
	}

	#[tokio::test]
	async fn commit_cas_refuses_externally_changed_file() {
		// Donor `fsops::commit_text` CAS vector: bytes changed
		// after prepare are never silently overwritten.
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let mut next = vw.load("a.txt").await.expect("load").clone();
		next.splice_lines(0, 1, vec!["changed".to_string()]);
		vw.set_working("a.txt", Some(next)).expect("stage");
		workspace
			.files
			.lock()
			.expect("files lock")
			.insert("a.txt".to_string(), "external\n".to_string());
		let failure = vw.commit().await.expect_err("CAS refusal");
		assert_eq!(failure.error.code, ErrorCode::Conflict);
		assert!(
			failure
				.error
				.message
				.contains("changed after the edit was prepared"),
			"{}",
			failure.error.message
		);
		assert_eq!(failure.failed_path.as_deref(), Some("a.txt"));
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("external\n"));
		assert!(failure.report.applied.is_empty());
		assert!(failure.report.rolled_back.is_empty());
		assert!(failure.report.not_rolled_back.is_empty());
	}

	#[tokio::test]
	async fn assume_fresh_commit_skips_cas_reread() {
		// Synchronous edit/apply_patch batches stage and commit in
		// one call: external bytes landing in between are the
		// staged replacement's to overwrite (no second disk read).
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx).with_assume_fresh();
		let mut next = vw.load("a.txt").await.expect("load").clone();
		next.splice_lines(0, 1, vec!["changed".to_string()]);
		vw.set_working("a.txt", Some(next)).expect("stage");
		workspace
			.files
			.lock()
			.expect("files lock")
			.insert("a.txt".to_string(), "external\n".to_string());
		let report = vw
			.commit()
			.await
			.expect("assume_fresh commits without CAS re-read");
		assert_eq!(report.applied, ["a.txt"]);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("changed\n"));
	}

	#[tokio::test]
	async fn commit_cas_refuses_creation_over_new_file() {
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		vw.create("new.txt", decoded("new\n"))
			.await
			.expect("stage create");
		workspace
			.files
			.lock()
			.expect("files lock")
			.insert("new.txt".to_string(), "external\n".to_string());
		let failure = vw.commit().await.expect_err("CAS refusal");
		assert_eq!(failure.error.code, ErrorCode::Conflict);
		assert!(failure.error.message.contains("already exists"), "{}", failure.error.message);
		assert_eq!(failure.failed_path.as_deref(), Some("new.txt"));
		assert_eq!(workspace.file_text("new.txt").as_deref(), Some("external\n"));
		assert!(failure.report.applied.is_empty());
	}
}
