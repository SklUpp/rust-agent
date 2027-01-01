//! `EditEngine`: the shared edit core behind the `edit`,
//! `apply_patch`, and `write` tools (PR 2.3).
//!
//! All modes prepare against one [`VirtualWorkspace`] in memory
//! and commit once (with compensating rollback), so a failed
//! prepare touches nothing and a failed commit is reported
//! honestly. Modes are an explicit setting ([`EditSettings`]):
//! there is no auto-routing by model and no silent fallback.
//! [`EditMode::ApplyPatch`] keeps the `apply_patch` tool the
//! entry point for envelope payloads; the `edit` tool's
//! `{input}` form is hashline-only and only in
//! [`EditMode::Hashline`].

pub(crate) mod hashline;
pub(crate) mod omission;
pub(crate) mod patch;
pub(crate) mod replace;
pub(crate) mod text;
pub(crate) mod r#virtual;

use std::{
	collections::BTreeMap,
	path::Path,
	sync::{Arc, Mutex},
};

use self::{
	hashline::{HashlineSection, SnapshotStore},
	patch::{PatchOp, prepare_patch},
	replace::apply_replace_batch,
	r#virtual::{CommitFailure, CommitReport, Probe, VirtualWorkspace},
};
use crate::{
	domain::ApiError,
	ports::{CancelSignal, Workspace},
};

/// Per-session hashline clipboard registers, shared with the
/// `ToolContext` session state (`hashline_registers`).
pub(crate) type HashlineRegisters = Arc<Mutex<BTreeMap<String, Vec<String>>>>;

/// Explicit edit mode (settings seam; never inferred).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum EditMode {
	/// Resulting one exact (ladder) match per entry.
	#[default]
	Replace,
	/// V4A envelope payloads via the `apply_patch` tool.
	ApplyPatch,
	/// Anchored `[PATH#TAG]` sections via `edit {input}`.
	Hashline,
}

impl EditMode {
	#[must_use]
	pub(crate) const fn label(self) -> &'static str {
		match self {
			Self::Replace => "Replace",
			Self::ApplyPatch => "ApplyPatch",
			Self::Hashline => "Hashline",
		}
	}
}

/// Edit settings carried on `ToolContext` from `EngineConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditSettings {
	pub mode: EditMode,
	pub enforce_seen_lines: bool,
	/// `edit.syntax_check`: run the post-edit syntax checker.
	pub syntax_check: bool,
	/// `edit.hashline_post_context_lines`: window shown around refreshed
	/// hashline tags and stale-tag misses (capped at 40 lines/file).
	pub hashline_post_context_lines: usize,
	/// `edit.hashline_fallback_after`: consecutive failures before the
	/// one-time `apply_patch` hint.
	pub hashline_fallback_after: usize,
	/// Whether `apply_patch` is still on the roster (`tools.disabled`).
	pub apply_patch_available: bool,
}

impl Default for EditSettings {
	fn default() -> Self {
		Self {
			mode: EditMode::Replace,
			enforce_seen_lines: false,
			syntax_check: true,
			hashline_post_context_lines: 5,
			hashline_fallback_after: 3,
			apply_patch_available: true,
		}
	}
}

/// One prepared file change (a patch section, or one hashline
/// section): encoded before/after snapshots for diffs, plus the
/// destination path the details report against.
#[derive(Debug, Clone)]
pub(crate) struct PreparedFile {
	pub path:        String,
	pub source_path: String,
	pub kind:        &'static str,
	pub before:      String,
	pub after:       String,
	pub new_tag:     Option<String>,
	/// Non-fatal staging warnings (landing shifts, recoveries);
	/// surfaced in tool details, empty for patch-mode files.
	pub warnings:    Vec<String>,
}

/// A prepare failure at `index` (batch entry or payload section).
#[derive(Debug)]
pub(crate) struct PrepareError {
	pub index: usize,
	pub error: ApiError,
}

/// Prepared replace batch: encoded before/after snapshots.
#[derive(Debug, Clone)]
pub(crate) struct PreparedReplace {
	pub before: String,
	pub after:  String,
}

/// The edit engine facade: one virtual workspace plus the mode
/// settings, preparing replace / patch / hashline edits in
/// memory and committing them once.
pub(crate) struct EditEngine<'a> {
	vw:                     VirtualWorkspace<'a>,
	settings:               EditSettings,
	cancel:                 CancelSignal,
	/// Session hashline registers; replaced with the ToolContext's
	/// session map by the hashline tool before preparing.
	hashline_registers:     HashlineRegisters,
	/// Named fork staged by a successful hashline prepare; applied
	/// to the session map only after the workspace commit lands.
	pending_hashline_named: Option<BTreeMap<String, Vec<String>>>,
	/// Session snapshot store for hashline raw-version checks,
	/// stale-tag recovery, and seen-line enforcement.
	snapshot_store:         Option<Arc<SnapshotStore>>,
}

impl<'a> EditEngine<'a> {
	pub(crate) fn new(
		workspace: &'a dyn Workspace,
		cancel: CancelSignal,
		settings: EditSettings,
	) -> Self {
		Self {
			vw: VirtualWorkspace::new(workspace, cancel.clone()),
			settings,
			cancel,
			hashline_registers: Arc::new(Mutex::new(BTreeMap::new())),
			pending_hashline_named: None,
			snapshot_store: None,
		}
	}

	/// Share the session's hashline register map (named registers
	/// persist across calls on the same session).
	pub(crate) fn set_hashline_registers(&mut self, registers: HashlineRegisters) {
		self.hashline_registers = registers;
	}

	/// Share the session's snapshot store so hashline preparation can
	/// verify raw versions, recover stale tags, and enforce seen lines.
	pub(crate) fn set_snapshot_store(&mut self, store: Arc<SnapshotStore>) {
		self.snapshot_store = Some(store);
	}

	/// Load one file and apply every replace entry in memory
	/// (sequential post-state, stop at the first failure). A
	/// prepare failure here stages nothing on disk.
	pub(crate) async fn prepare_replace(
		&mut self,
		path: &str,
		entries: &[(String, String)],
	) -> std::result::Result<PreparedReplace, PrepareError> {
		let before_decoded = match self.vw.probe(path).await {
			Ok(Probe::Present) => match self.vw.load(path).await {
				Ok(decoded) => decoded.clone(),
				Err(error) => return Err(PrepareError { index: 0, error }),
			},
			Ok(Probe::TooLarge { limit }) => {
				return Err(PrepareError {
					index: 0,
					error: ApiError::invalid_request(format!(
						"{path}: file is too large to edit ({limit}-byte read cap)"
					)),
				});
			},
			Ok(Probe::Absent) => {
				return Err(PrepareError {
					index: 0,
					error: ApiError::new(
						crate::domain::ErrorCode::NotFound,
						format!("{path}: file not found"),
					),
				});
			},
			Err(error) => return Err(PrepareError { index: 0, error }),
		};
		let before = before_decoded.encode();
		let after_decoded = apply_replace_batch(&before_decoded, entries, &self.cancel)
			.map_err(|failure| PrepareError { index: failure.index, error: failure.error })?;
		let after = after_decoded.encode();
		self
			.vw
			.set_working(path, Some(after_decoded))
			.map_err(|error| PrepareError { index: 0, error })?;
		Ok(PreparedReplace { before, after })
	}

	/// Prepare V4A patch sections in memory.
	pub(crate) async fn prepare_patch(
		&mut self,
		ops: &[PatchOp],
	) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
		prepare_patch(&mut self.vw, ops, &self.cancel).await
	}

	/// Prepare parsed hashline sections in memory. With a snapshot
	/// store set, raw versions, stale-tag recovery, and seen-line
	/// enforcement are active; without one, seen-line enforcement
	/// fails closed and stale tags strict-reject (see `hashline`).
	/// Named clipboard registers persist in the session map.
	pub(crate) async fn prepare_hashline(
		&mut self,
		sections: &[HashlineSection],
	) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
		hashline::prepare_hashline_sections_with_registers_and_context(
			&mut self.vw,
			sections,
			self.settings.enforce_seen_lines,
			self.settings.hashline_post_context_lines.min(40) as u32,
			&self.cancel,
			self.snapshot_store.as_deref(),
			&self.hashline_registers,
			&mut self.pending_hashline_named,
		)
		.await
	}

	/// Commit the staged workspace once (compensating rollback
	/// on failure; see [`VirtualWorkspace::commit`]). Staged
	/// hashline registers apply to the session map only when this
	/// commit succeeds; a failed commit discards them.
	pub(crate) async fn commit(self) -> std::result::Result<CommitReport, CommitFailure> {
		let pending = self.pending_hashline_named.clone();
		let registers = Arc::clone(&self.hashline_registers);
		let result = self.vw.commit().await;
		if result.is_ok() {
			if let Some(named) = pending {
				let fork =
					hashline::clipboard::Clipboard { named, lines: None, pending_anon_cuts: Vec::new() };
				let mut session = registers
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				// Bounds were validated against a scratch copy at
				// prepare time; a failure here can only come from a
				// concurrent session mutation, and the landing stands.
				let _ = hashline::clipboard::commit_batch(&fork, &mut session);
			}
		}
		result
	}
}

/// Drop any retained snapshot versions for a committed path.
pub(crate) fn invalidate_snapshot(store: &SnapshotStore, root: Option<&Path>, path: &str) {
	store.invalidate(&hashline::snapshot::snapshot_key(root, path));
}

/// Publish a committed file's post-state into the snapshot store with
/// its exact raw bytes, so a chained hashline tag keeps raw provenance
/// without a re-read. The old history is dropped first; no seen-line
/// provenance is recorded for the freshly written version.
pub(crate) fn publish_snapshot(store: &SnapshotStore, root: Option<&Path>, path: &str, raw: &str) {
	let key = hashline::snapshot::snapshot_key(root, path);
	let normalized = text::DecodedText::decode(raw)
		.map(|decoded| decoded.to_lf_string())
		.unwrap_or_else(|_| {
			let (_, body) = hashline::hash::strip_bom(raw);
			hashline::hash::normalize_to_lf(body)
		});
	store.invalidate(&key);
	store.record_with_raw(&key, raw.as_bytes(), &normalized, None);
}

/// Publish every prepared file after its commit succeeded: creates and
/// updates record their post-state, moves drop the source and record the
/// destination, and deletes drop the removed path.
pub(crate) fn publish_prepared_files(
	store: &SnapshotStore,
	root: Option<&Path>,
	prepared: &[PreparedFile],
) {
	for file in prepared {
		match file.kind {
			"delete" => invalidate_snapshot(store, root, &file.source_path),
			"move" => {
				let source_key = hashline::snapshot::snapshot_key(root, &file.source_path);
				let dest_key = hashline::snapshot::snapshot_key(root, &file.path);
				if dest_key != source_key {
					store.relocate(&source_key, &dest_key);
					let normalized = text::DecodedText::decode(&file.after)
						.map(|decoded| decoded.to_lf_string())
						.unwrap_or_else(|_| {
							let (_, body) = hashline::hash::strip_bom(&file.after);
							hashline::hash::normalize_to_lf(body)
						});
					store.record_with_raw(&dest_key, file.after.as_bytes(), &normalized, None);
				} else {
					publish_snapshot(store, root, &file.path, &file.after);
				}
			},
			_ => publish_snapshot(store, root, &file.path, &file.after),
		}
	}
}

/// Outcome sentence for a commit failure, naming exactly what
/// rollback restored and what it could not.
#[must_use]
pub(crate) fn rollback_note(report: &CommitReport) -> String {
	let mut note = String::new();
	if !report.rolled_back.is_empty() {
		note.push_str(&format!("Rolled back: {}. ", report.rolled_back.join(", ")));
	}
	if !report.not_rolled_back.is_empty() {
		note.push_str(&format!("NOT rolled back: {}. ", report.not_rolled_back.join(", ")));
	}
	if note.is_empty() {
		note.push_str("Nothing was applied. ");
	}
	note
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{EditEngine, EditSettings, r#virtual::test_support::MemoryWorkspace};
	use crate::domain::ErrorCode;

	#[tokio::test]
	async fn edit_engine_commit_rechecks_prepared_bytes_cas() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "foo\n")]));
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let mut engine = EditEngine::new(&*workspace, cancel, EditSettings::default());
		let prepared = engine
			.prepare_replace("a.txt", &[("foo".to_string(), "bar".to_string())])
			.await
			.expect("prepare");
		assert_eq!(prepared.after, "bar\n");
		workspace
			.files
			.lock()
			.expect("files lock")
			.insert("a.txt".to_string(), "external\n".to_string());
		let failure = engine
			.commit()
			.await
			.expect_err("external change must fail CAS");
		assert_eq!(failure.error.code, ErrorCode::Conflict);
		assert!(
			failure
				.error
				.message
				.contains("changed after the edit was prepared"),
			"{}",
			failure.error.message
		);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("external\n"));
	}
}
