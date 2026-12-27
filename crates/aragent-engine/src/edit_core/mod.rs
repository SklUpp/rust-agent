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
pub(crate) mod patch;
pub(crate) mod replace;
pub(crate) mod text;
pub(crate) mod r#virtual;

use self::{
	hashline::{HashlineSection, prepare_hashline_sections},
	patch::{PatchOp, prepare_patch},
	replace::apply_replace_batch,
	r#virtual::{CommitFailure, CommitReport, Probe, VirtualWorkspace},
};
use crate::{
	domain::ApiError,
	ports::{CancelSignal, Workspace},
};

/// Explicit edit mode (settings seam; never inferred).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
	pub mode:               EditMode,
	pub enforce_seen_lines: bool,
}

impl Default for EditSettings {
	fn default() -> Self {
		Self { mode: EditMode::Replace, enforce_seen_lines: false }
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
	vw:       VirtualWorkspace<'a>,
	settings: EditSettings,
	cancel:   CancelSignal,
}

impl<'a> EditEngine<'a> {
	pub(crate) fn new(
		workspace: &'a dyn Workspace,
		cancel: CancelSignal,
		settings: EditSettings,
	) -> Self {
		Self { vw: VirtualWorkspace::new(workspace, cancel.clone()), settings, cancel }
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

	/// Prepare parsed hashline sections in memory.
	pub(crate) async fn prepare_hashline(
		&mut self,
		sections: &[HashlineSection],
	) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
		prepare_hashline_sections(&mut self.vw, sections, self.settings.enforce_seen_lines).await
	}

	/// Commit the staged workspace once (compensating rollback
	/// on failure; see [`VirtualWorkspace::commit`]).
	pub(crate) async fn commit(self) -> std::result::Result<CommitReport, CommitFailure> {
		self.vw.commit().await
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
