//! Settle-time output bounding with artifact spill.
//!
//! Tool output is bounded once, at finalize time: per-line clamp,
//! head/tail middle elision, and — when the inline budget is exceeded
//! and spill is allowed — one [`ArtifactStore::put`] of the full text
//! with an `artifact://<id>:raw:…` footer the read tool can follow.
//! Adapted from omp2 `crates/agent/src/dispatch.rs` clamp/utf8 helpers
//! and OMP TS `streaming-output.ts` 60/25 head/tail split (MIT; see
//! `THIRD-PARTY-NOTICES.txt`).

use crate::{
	args::floor_char_boundary,
	domain::Result,
	ports::{ArtifactMeta, ArtifactStore, CancelSignal},
};

/// Inline/transport budgets for [`bound_output`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputLimits {
	/// Soft inline budget: output beyond this spills (default 50 KiB).
	pub inline_max_bytes:    usize,
	/// Per-line byte clamp (default 512, UTF-8-boundary safe).
	pub max_line_bytes:      usize,
	/// Hard transport ceiling for the composed inline+footer text,
	/// measured in plain UTF-16 bytes (Binder parcel under 384 KiB).
	pub transport_max_bytes: usize,
}

impl Default for OutputLimits {
	fn default() -> Self {
		Self {
			inline_max_bytes:    50 * 1024,
			max_line_bytes:      512,
			transport_max_bytes: 384 * 1024,
		}
	}
}

impl OutputLimits {
	/// Limits derived from a caller's byte budget (e.g. the tool
	/// `max_output_bytes`): the inline soft budget never exceeds the
	/// caller's budget, the transport ceiling stays the Binder cap.
	#[must_use]
	pub fn from_budget(budget_bytes: usize) -> Self {
		Self {
			inline_max_bytes: budget_bytes.min(Self::default().inline_max_bytes),
			// Wiring-site transport ceiling: the composed inline text
			// plus its event envelope stays within 256 KiB of parcel
			// cost, comfortably under the 384 KiB admission cap.
			transport_max_bytes: 256 * 1024,
			..Self::default()
		}
	}
}

/// Result of the pure text-bounding pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundText {
	/// Inline text to emit (before any spill footer).
	pub inline:      String,
	/// True when the full text must spill to the artifact store.
	pub needs_spill: bool,
	/// True when anything was clamped or elided.
	pub truncated:   bool,
	/// Total source lines (for the spill footer range).
	pub total_lines: usize,
}

fn utf16_bytes(text: &str) -> usize {
	text.encode_utf16().count() * 2
}

/// Marker appended to a line clamped to `max_line_bytes`.
const LINE_TRUNCATED_MARKER: &str = "… [line truncated]";

fn clamp_line(line: &str, max_line_bytes: usize) -> (String, bool) {
	if line.len() <= max_line_bytes {
		(line.to_string(), false)
	} else {
		let mut clamped = line[..floor_char_boundary(line, max_line_bytes)].to_string();
		clamped.push_str(LINE_TRUNCATED_MARKER);
		(clamped, true)
	}
}

/// Pure bounding pass (no store I/O): fast path returns the text
/// untouched when it fits both budgets without any line clamp;
/// otherwise lines are clamped (with a truncation marker), then
/// head/tail elided to the inline budget. Any clamp or elision marks
/// the output for spill when `spill_allowed`; `spill_allowed = false`
/// suppresses the spill flag (the bounded inline form is final) —
/// artifact reads pass false so spill never recurses.
#[must_use]
pub fn bound_output_text(text: &str, limits: &OutputLimits, spill_allowed: bool) -> BoundText {
	let total_lines = text.lines().count();
	let needs_clamp = text.lines().any(|line| line.len() > limits.max_line_bytes);
	if !needs_clamp
		&& text.len() <= limits.inline_max_bytes
		&& utf16_bytes(text) <= limits.transport_max_bytes
	{
		return BoundText {
			inline: text.to_string(),
			needs_spill: false,
			truncated: false,
			total_lines,
		};
	}
	let mut clamped_any = false;
	let clamped: Vec<String> = text
		.lines()
		.map(|line| {
			let (line, was_clamped) = clamp_line(line, limits.max_line_bytes);
			clamped_any |= was_clamped;
			line
		})
		.collect();
	let clamped_text = clamped.join("\n");
	if clamped_text.len() <= limits.inline_max_bytes
		&& utf16_bytes(&clamped_text) <= limits.transport_max_bytes
	{
		return BoundText {
			inline: clamped_text,
			needs_spill: clamped_any && spill_allowed,
			truncated: clamped_any,
			total_lines,
		};
	}
	// Middle elision: 60% head / 25% tail of the inline budget at line
	// boundaries (OMP TS proportions), remainder elided.
	let head_budget = limits.inline_max_bytes * 60 / 100;
	let tail_budget = limits.inline_max_bytes * 25 / 100;
	let mut head: Vec<&str> = Vec::new();
	let mut head_bytes = 0usize;
	let mut tail: Vec<&str> = Vec::new();
	let mut tail_bytes = 0usize;
	for line in &clamped {
		let cost = line.len() + 1;
		if head_bytes + cost <= head_budget {
			head.push(line);
			head_bytes += cost;
		} else {
			break;
		}
	}
	for (idx, line) in clamped.iter().enumerate().rev() {
		if idx < head.len() {
			break;
		}
		let cost = line.len() + 1;
		if tail_bytes + cost > tail_budget {
			break;
		}
		tail.push(line);
		tail_bytes += cost;
	}
	tail.reverse();
	let kept_lines = head.len() + tail.len();
	let elided_lines = total_lines.saturating_sub(kept_lines);
	let elided_bytes = clamped_text.len().saturating_sub(head_bytes + tail_bytes);
	let mut inline = String::new();
	for line in &head {
		if !inline.is_empty() {
			inline.push('\n');
		}
		inline.push_str(line);
	}
	if elided_lines > 0 {
		if !inline.is_empty() {
			inline.push('\n');
		}
		inline.push_str(&format!("... [{elided_bytes} bytes, {elided_lines} lines elided] ..."));
	}
	for line in &tail {
		if !inline.is_empty() {
			inline.push('\n');
		}
		inline.push_str(line);
	}
	BoundText { inline, needs_spill: spill_allowed, truncated: true, total_lines }
}

/// Trims trailing lines of `inline` until `inline + suffix` fits the
/// transport ceiling (plain UTF-16 bytes). The suffix (spill footer)
/// is never trimmed.
fn fit_transport(inline: &str, suffix: &str, transport_max_bytes: usize) -> String {
	let mut out = inline.to_string();
	let budget = transport_max_bytes.saturating_sub(utf16_bytes(suffix));
	while !out.is_empty() && utf16_bytes(&out) > budget {
		match out.rfind('\n') {
			Some(pos) => out.truncate(pos),
			None => {
				// No line break to trim: hard-truncate the single line
				// on a char boundary within the remaining budget.
				let mut used = 0usize;
				let mut end = 0usize;
				for (idx, ch) in out.char_indices() {
					let width = ch.len_utf16() * 2;
					if used + width > budget {
						break;
					}
					used += width;
					end = idx + ch.len_utf8();
				}
				let cut = floor_char_boundary(&out, end);
				out.truncate(cut);
				break;
			},
		}
	}
	out
}

/// Bounds `text` for emission, spilling the full original to the
/// artifact store when it exceeds the inline budget. Returns the
/// inline text (with spill footer when applicable) and whether the
/// output was truncated anywhere. A store failure degrades to the
/// elided inline form (still marked truncated) — output is never
/// lost silently.
pub async fn bound_output(
	text: &str,
	limits: &OutputLimits,
	store: &dyn ArtifactStore,
	session_id: &str,
	cancel: CancelSignal,
	spill_allowed: bool,
) -> (String, bool) {
	let bound = bound_output_text(text, limits, spill_allowed);
	if !bound.needs_spill {
		return (bound.inline, bound.truncated);
	}
	match store
		.put(session_id, text.as_bytes(), &ArtifactMeta::text(), cancel)
		.await
	{
		Ok(artifact_ref) => {
			let footer =
				format!("\n[raw output: artifact://{}:raw:1-{}]", artifact_ref.id, bound.total_lines);
			let inline = fit_transport(&bound.inline, &footer, limits.transport_max_bytes);
			(format!("{inline}{footer}"), true)
		},
		Err(_) => (bound.inline, true),
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Mutex;

	use async_trait::async_trait;

	use super::*;
	use crate::{
		domain::ApiError,
		ports::{ArtifactRef, LineRange, ReadRangesResult, ResolvedArtifact},
	};

	struct FakeStore {
		puts: Mutex<Vec<(String, Vec<u8>)>>,
	}

	#[async_trait]
	impl ArtifactStore for FakeStore {
		async fn put(
			&self,
			session_id: &str,
			bytes: &[u8],
			_meta: &ArtifactMeta,
			_cancel: CancelSignal,
		) -> Result<ArtifactRef> {
			self
				.puts
				.lock()
				.expect("puts")
				.push((session_id.to_string(), bytes.to_vec()));
			Ok(ArtifactRef {
				id:           "7".to_string(),
				size:         bytes.len() as u64,
				content_type: "text/plain".to_string(),
			})
		}

		async fn resolve(&self, _session_id: &str, id: &str) -> Result<ResolvedArtifact> {
			Ok(ResolvedArtifact {
				id:           id.to_string(),
				size:         0,
				content_type: "text/plain".to_string(),
				immutable:    true,
			})
		}

		async fn read_ranges(
			&self,
			_session_id: &str,
			_id: &str,
			_ranges: &[LineRange],
			_raw: bool,
			_cancel: CancelSignal,
		) -> Result<ReadRangesResult> {
			Err(ApiError::internal("unused"))
		}
	}

	fn cancel() -> CancelSignal {
		tokio::sync::watch::channel(false).1
	}

	#[test]
	fn fast_path_returns_text_untouched() {
		let limits = OutputLimits::default();
		let bound = bound_output_text("short output\nsecond line\n", &limits, true);
		assert_eq!(bound.inline, "short output\nsecond line\n");
		assert!(!bound.needs_spill && !bound.truncated);
		assert_eq!(bound.total_lines, 2);
	}

	#[test]
	fn line_clamp_respects_utf8_boundary() {
		// 600 bytes of 2-byte chars: clamp to 512 bytes = 256 chars exactly.
		let line = "é".repeat(600);
		let limits = OutputLimits { inline_max_bytes: 50 * 1024, ..OutputLimits::default() };
		let bound = bound_output_text(&line, &limits, true);
		assert_eq!(bound.inline, format!("{}{LINE_TRUNCATED_MARKER}", "é".repeat(256)));
		assert!(bound.needs_spill);
		assert!(bound.truncated);
		// spill_allowed=false keeps the clamped inline form without a spill flag.
		let no_spill = bound_output_text(&line, &limits, false);
		assert!(!no_spill.needs_spill);
		assert_eq!(no_spill.inline, bound.inline);
	}

	#[test]
	fn empty_lines_in_head_and_tail_do_not_truncate_tail() {
		let limits = OutputLimits {
			inline_max_bytes:    200,
			max_line_bytes:      512,
			transport_max_bytes: 384 * 1024,
		};
		let mut lines =
			vec!["h".repeat(100), String::new(), "e".repeat(100), "mid".to_string(), String::new()];
		lines.extend((5..=16).map(|i| format!("t{i}")));
		let text = lines.join("\n");
		let bound = bound_output_text(&text, &limits, true);
		assert!(bound.needs_spill && bound.truncated);
		// Head ends with an empty line; a later empty tail line must not
		// stop the tail from including the lines before it.
		assert!(
			bound.inline.contains("\nmid\n\nt5"),
			"empty tail line must keep tail lines: {}",
			bound.inline
		);
		assert!(bound.inline.ends_with("t16"), "tail kept: {}", bound.inline);
	}

	#[test]
	fn overflow_elides_middle_and_marks_spill() {
		let limits = OutputLimits {
			inline_max_bytes:    100,
			max_line_bytes:      512,
			transport_max_bytes: 384 * 1024,
		};
		let text = (1..=50)
			.map(|i| format!("line-{i:02}"))
			.collect::<Vec<_>>()
			.join("\n");
		let bound = bound_output_text(&text, &limits, true);
		assert!(bound.needs_spill && bound.truncated);
		assert!(bound.inline.starts_with("line-01"), "head kept: {}", bound.inline);
		assert!(bound.inline.ends_with("line-50"), "tail kept: {}", bound.inline);
		assert!(bound.inline.contains("bytes,") && bound.inline.contains("lines elided]"));
		// spill_allowed=false: same inline form, no spill flag.
		let no_spill = bound_output_text(&text, &limits, false);
		assert!(!no_spill.needs_spill);
		assert_eq!(no_spill.inline, bound.inline);
	}

	#[tokio::test]
	async fn single_20kib_line_gets_marker_spill_ref_and_nonempty_tail() {
		let store = FakeStore { puts: Mutex::new(Vec::new()) };
		let line = "x".repeat(20 * 1024);
		let (inline, truncated) =
			bound_output(&line, &OutputLimits::default(), &store, "sess-20k", cancel(), true).await;
		assert!(truncated);
		assert!(inline.contains(LINE_TRUNCATED_MARKER), "line marker present");
		let (clamped, tail) = inline
			.split_once("\n[raw output:")
			.expect("spill footer appended");
		assert!(!clamped.is_empty(), "clamped line non-empty");
		assert_eq!(clamped.len(), 512 + LINE_TRUNCATED_MARKER.len());
		assert!(!tail.is_empty(), "footer tail non-empty");
		assert!(tail.contains("artifact://7:raw:1-1]"), "spill ref: {tail}");
		let puts = store.puts.lock().expect("puts");
		assert_eq!(puts.len(), 1);
		assert_eq!(puts[0].0, "sess-20k");
		assert_eq!(puts[0].1, line.as_bytes(), "artifact holds the 20 KiB original");
	}

	#[test]
	fn fit_transport_truncates_unbroken_line_on_char_boundary() {
		let out = fit_transport(&"é".repeat(500), "", 101);
		assert!(!out.is_empty());
		assert!(out.is_char_boundary(out.len()));
		assert!(out.len() <= 101 && utf16_bytes(&out) <= 101);

		let out = fit_transport(&"x".repeat(500), "[foot]", 128);
		assert!(utf16_bytes(&out) + utf16_bytes("[foot]") <= 128, "{}", out.len());
	}

	#[tokio::test]
	async fn spills_once_and_appends_footer() {
		let store = FakeStore { puts: Mutex::new(Vec::new()) };
		let limits = OutputLimits {
			inline_max_bytes:    100,
			max_line_bytes:      512,
			transport_max_bytes: 384 * 1024,
		};
		let text = (1..=50)
			.map(|i| format!("line-{i:02}"))
			.collect::<Vec<_>>()
			.join("\n");
		let (inline, truncated) =
			bound_output(&text, &limits, &store, "sess-1", cancel(), true).await;
		assert!(truncated);
		assert!(inline.contains("[raw output: artifact://7:raw:1-50]"), "{inline}");
		let puts = store.puts.lock().expect("puts");
		assert_eq!(puts.len(), 1, "exactly one spill");
		assert_eq!(puts[0].0, "sess-1");
		assert_eq!(puts[0].1, text.as_bytes(), "artifact holds the full original text");
	}

	#[tokio::test]
	async fn small_output_never_spills() {
		let store = FakeStore { puts: Mutex::new(Vec::new()) };
		let (inline, truncated) =
			bound_output("tiny", &OutputLimits::default(), &store, "s", cancel(), true).await;
		assert_eq!(inline, "tiny");
		assert!(!truncated);
		assert!(store.puts.lock().expect("puts").is_empty());
	}
}
