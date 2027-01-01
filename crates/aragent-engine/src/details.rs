//! Typed `details` payloads for builtin tools.
//!
//! Every field is `Option<T>` and skipped when `None`, so the wire shape
//! stays journal-replay compatible: absent keys stay absent and unknown
//! fields are never rejected. `applied` and `failed` remain separate
//! fields and keep each tool's existing shape (`bool` for the ast_edit
//! stage, `Vec<String>` for batch/hashline/patch/ast_edit resolution).
//! A field typed `Option<Option<T>>` deliberately serializes `null` when
//! the outer value is `Some(None)` (existing keys that are always present
//! with a nullable value).

use serde::Serialize;
use serde_json::Value;

use crate::{
	domain::{AskAnswer, AskQuestion},
	todo::{TodoCompletionTransition, TodoPhase},
};

/// Serialize a typed details payload to its wire `Value`.
/// Unreachable failure for the current plain field types (strings,
/// bools, integers, vecs, structs); the `debug_assert` keeps a future
/// field type that can fail serialization visible in tests instead of
/// silently nulling the whole details object.
pub(crate) fn to_value<T: Serialize>(details: &T) -> Value {
	let result = serde_json::to_value(details);
	debug_assert!(result.is_ok(), "details serialization failed: {result:?}");
	result.unwrap_or(Value::Null)
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ThinkDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) recorded: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct GlobDetails {
	/// File lines actually present in the bounded content returned
	/// to the model — the meta-pill count, so the pill always matches
	/// the lines the model (and the card body) can see. Equals
	/// `total` when nothing was elided.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) count:         Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) limit:         Option<usize>,
	/// Total matches after dedupe, capped at `limit`, before output
	/// bounding elided any lines (`count` when untruncated).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) total:         Option<usize>,
	/// True when output bounding clamped or elided any file line.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) truncated:     Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "limitReached")]
	pub(crate) limit_reached: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct GrepDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) matches:            Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "matchingFiles")]
	pub(crate) matching_files:     Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "filesSearched")]
	pub(crate) files_searched:     Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "skippedUnreadable")]
	pub(crate) skipped_unreadable: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "oversizedFiles")]
	pub(crate) oversized_files:    Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "cappedFiles")]
	pub(crate) capped_files:       Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "limitReached")]
	pub(crate) limit_reached:      Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "outputTruncated")]
	pub(crate) output_truncated:   Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) skip:               Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) limit:              Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct AstGrepDetails {
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "totalMatches")]
	pub(crate) total_matches:      Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "matchesReturned")]
	pub(crate) matches_returned:   Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "filesSearched")]
	pub(crate) files_searched:     Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "parseErrorsTotal")]
	pub(crate) parse_errors_total: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "limitReached")]
	pub(crate) limit_reached:      Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) skip:               Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct BashDetails {
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "wallTimeMs")]
	pub(crate) wall_time_ms:              Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "exitCode")]
	pub(crate) exit_code:                 Option<i32>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "timedOut")]
	pub(crate) timed_out:                 Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) cancelled:                 Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "timeoutDisabled")]
	pub(crate) timeout_disabled:          Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "timeoutSeconds")]
	pub(crate) timeout_seconds:           Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "requestedTimeoutSeconds")]
	pub(crate) requested_timeout_seconds: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct EvalDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) language:   Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) stateless:  Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) cancelled:  Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) persistent: Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) exit_code:  Option<i32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) timed_out:  Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct TodoDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) op:              Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) phases:          Option<Vec<TodoPhase>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) storage:         Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) summary:         Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "completedTasks")]
	pub(crate) completed_tasks: Option<Vec<TodoCompletionTransition>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) error:           Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct AskDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) cancelled: Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) questions: Option<Vec<AskQuestion>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) answers:   Option<Vec<AskAnswer>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct WebSearchSourceDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) title:   Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) url:     Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) snippet: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct WebSearchDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) query:   Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) backend: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) recency: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) count:   Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) sources: Option<Vec<WebSearchSourceDetails>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct WebFetchDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) url:          Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "finalUrl")]
	pub(crate) final_url:    Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "contentType")]
	pub(crate) content_type: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) status:       Option<u16>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) raw:          Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) ranges:       Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) truncated:    Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) notes:        Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct FindDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) query:      Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) scope:      Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) pattern:    Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:       Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) candidates: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) scanned:    Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) boosted:    Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) count:      Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) results:    Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) truncated:  Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ReadDetails {
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "displayReadTargets")]
	pub(crate) display_read_targets: Option<Vec<String>>,
	/// Informational only (interpreted-paths notice, per-file notes);
	/// never badged by the UI.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) notes:                Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "notesTruncated")]
	pub(crate) notes_truncated:      Option<usize>,
	/// Real per-path read failures; the UI warning badge counts these.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) warnings:             Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "warningsTruncated")]
	pub(crate) warnings_truncated:   Option<usize>,
}

/// `{path, diff}` plus `firstChangedLine` when any line changed (shared by
/// the edit single-file result and the write overwrite diff).
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct FileDiffDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "firstChangedLine")]
	pub(crate) first_changed_line: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) warnings:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "warningsTruncated")]
	pub(crate) warnings_truncated: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct EditBatchEntry {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) index:   Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) applied: Option<bool>,
	/// Always present; `Some(None)` serializes `null` for entries that did
	/// not fail.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) error:   Option<Option<String>>,
}

/// Aggregate details for an `edit` replace batch.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct EditBatchDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "firstChangedLine")]
	pub(crate) first_changed_line: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) entries:            Option<Vec<EditBatchEntry>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "appliedCount")]
	pub(crate) applied_count:      Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "failedIndex")]
	pub(crate) failed_index:       Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "rolledBack")]
	pub(crate) rolled_back:        Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "notRolledBack")]
	pub(crate) not_rolled_back:    Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) warnings:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "warningsTruncated")]
	pub(crate) warnings_truncated: Option<usize>,
}

/// One file result shared by hashline `edit` and `apply_patch`
/// (`warnings`/`warningsTruncated` carry staging and syntax-delta warnings).
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct PerFileDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) op:                 Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "isError")]
	pub(crate) is_error:           Option<bool>,
	/// Always present; `Some(None)` serializes `null` when the file had no
	/// error.
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "errorText")]
	pub(crate) error_text:         Option<Option<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "firstChangedLine")]
	pub(crate) first_changed_line: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) warnings:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "warningsTruncated")]
	pub(crate) warnings_truncated: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct EditHashlineDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "perFileResults")]
	pub(crate) per_file_results:   Option<Vec<PerFileDetails>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) applied:            Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) failed:             Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) mode:               Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) warnings:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "warningsTruncated")]
	pub(crate) warnings_truncated: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "rolledBack")]
	pub(crate) rolled_back:        Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "notRolledBack")]
	pub(crate) not_rolled_back:    Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ApplyPatchDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) path:             Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:             Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) files:            Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "perFileResults")]
	pub(crate) per_file_results: Option<Vec<PerFileDetails>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) applied:          Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) failed:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "rolledBack")]
	pub(crate) rolled_back:      Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "notRolledBack")]
	pub(crate) not_rolled_back:  Option<Vec<String>>,
}

/// `ast_edit` staging preview details (`applied` is a `bool` here).
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct AstEditStageDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) applied:                Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "totalReplacements")]
	pub(crate) total_replacements:     Option<u32>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "filesTouched")]
	pub(crate) files_touched:          Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "filesSearched")]
	pub(crate) files_searched:         Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) files:                  Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "parseErrors")]
	pub(crate) parse_errors:           Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none", rename = "parseErrorsTruncated")]
	pub(crate) parse_errors_truncated: Option<usize>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:                   Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) generation:             Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) pending:                Option<bool>,
}

/// `ast_edit` stage resolve/reject details (symmetric shape).
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct AstEditStagedDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) action:     Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) applied:    Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) failed:     Option<Vec<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) retained:   Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) pending:    Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) discarded:  Option<bool>,
	/// Always present; `Some(None)` serializes `null` when nothing was
	/// staged.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) label:      Option<Option<String>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) reason:     Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) generation: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) diff:       Option<String>,
}

/// `retain` success details: number of items processed into the store.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct MemoryRetainDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) count: Option<usize>,
}

/// `recall` success details: number of hits returned.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct MemoryRecallDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) count: Option<usize>,
}

/// `memory_edit` success details: operation and affected record id.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct MemoryEditDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) op: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) id: Option<String>,
}

// Characterization tests: pin the wire shape every typed details
// struct promises — renames, None-skipping, and the
// Option<Option<T>> null-present rule — so a future field edit
// cannot silently drift journal replay (see module doc).
#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn default_details_serialize_to_empty_object() {
		// All-None means no keys at all: absent keys stay absent.
		assert_eq!(to_value(&ThinkDetails::default()), json!({}));
		assert_eq!(to_value(&GlobDetails::default()), json!({}));
		assert_eq!(to_value(&GrepDetails::default()), json!({}));
		assert_eq!(to_value(&BashDetails::default()), json!({}));
		assert_eq!(to_value(&MemoryRetainDetails::default()), json!({}));
	}

	#[test]
	fn renames_match_wire_camel_case() {
		let grep = GrepDetails {
			matching_files: Some(3),
			files_searched: Some(10),
			limit_reached: Some(true),
			output_truncated: Some(false),
			..Default::default()
		};
		assert_eq!(
			to_value(&grep),
			json!({
				"matchingFiles": 3,
				"filesSearched": 10,
				"limitReached": true,
				"outputTruncated": false,
			})
		);

		let bash = BashDetails {
			wall_time_ms: Some(42),
			exit_code: Some(-1),
			timed_out: Some(true),
			timeout_disabled: Some(false),
			..Default::default()
		};
		assert_eq!(
			to_value(&bash),
			json!({
				"wallTimeMs": 42,
				"exitCode": -1,
				"timedOut": true,
				"timeoutDisabled": false,
			})
		);
	}

	#[test]
	fn some_none_serializes_present_null() {
		// The documented Option<Option<T>> asymmetry: outer Some(None)
		// keeps the key with a null value; outer None omits it.
		let staged = AstEditStagedDetails { label: Some(None), ..Default::default() };
		let value = to_value(&staged);
		assert!(value.get("label").is_some_and(Value::is_null));
		assert_eq!(value.as_object().expect("object").len(), 1);
		assert_eq!(to_value(&AstEditStagedDetails::default()), json!({}));
	}

	#[test]
	fn glob_details_carry_visible_count_total_and_flags() {
		let glob = GlobDetails {
			count:         Some(41),
			limit:         Some(200),
			total:         Some(200),
			truncated:     Some(true),
			limit_reached: Some(false),
		};
		assert_eq!(
			to_value(&glob),
			json!({"count": 41, "limit": 200, "total": 200, "truncated": true, "limitReached": false})
		);
	}

	#[test]
	fn memory_details_carry_counts_and_op() {
		assert_eq!(to_value(&MemoryRetainDetails { count: Some(5) }), json!({ "count": 5 }));
		assert_eq!(to_value(&MemoryRecallDetails { count: Some(0) }), json!({ "count": 0 }));
		let edit = MemoryEditDetails { op: Some("forget".into()), id: Some("m1".into()) };
		assert_eq!(to_value(&edit), json!({ "op": "forget", "id": "m1" }));
	}
}
