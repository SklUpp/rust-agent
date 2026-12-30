//! Deterministic repetition guard ported from the omp2 donor.
//!
//! Adapted from `can1357/oh-my-pi` (`omp2`)
//! `crates/ai/src/recovery/repetition.rs` (MIT License, Copyright (c) 2026
//! Stencil Labs, Inc.; see the donor repository's `LICENSE` and this
//! workspace's `THIRD-PARTY-NOTICES.txt`). Renamed to [`LoopGuard`] and
//! trimmed to the string-unit detector used by the engine turn loop; the
//! FNV-1a fingerprinting, whitespace normalization, bounded history, cycle
//! scan, and exact-suffix scan are unchanged. [`CrossTurnLoopGuard`]
//! carries the donor cross-turn detector in the same trimmed form.

use std::collections::VecDeque;

const EXACT_TAIL_BYTES: usize = 4 * 1024;
const EXACT_MAX_PERIOD_BYTES: usize = 1024;
const EXACT_SCAN_STRIDE_BYTES: usize = 128;
const EXACT_SHORT_MAX_PERIOD_BYTES: usize = 60;
const EXACT_SHORT_MIN_REPEATED_BYTES: usize = 180;
const EXACT_LONG_MIN_REPEATED_BYTES: usize = 1024;

/// Corrective prompt appended as a warning line to a repeated tool result
/// (donor `tool_loop_redirect`, verbatim).
pub(crate) const TOOL_LOOP_REDIRECT: &str =
	"<system-interrupt reason=\"tool_loop_detected\">The same tool call and result repeated \
	 without textual progress. Do not issue that call again with equivalent arguments. Choose a \
	 different concrete action or finish with the available result.</system-interrupt>";

/// Bounded retry guidance injected when streamed assistant text repeats an
/// exact cycle (donor `thinking_loop_redirect`, adapted for text repetition).
pub(crate) const EXACT_CYCLE_REDIRECT: &str =
	"<system-interrupt reason=\"exact_cycle_detected\">Your output repeated an exact cycle of \
	 text. Stop repeating it; continue with a different concrete action or a concise final \
	 answer.</system-interrupt>";

/// Configuration for within-attempt repetition detection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RepetitionLimits {
	/// Consecutive equivalent units required to declare a loop.
	pub(crate) consecutive_limit: u32,
	/// Maximum normalized bytes retained for exact collision checking.
	pub(crate) max_unit_bytes:    usize,
	/// Maximum history entries retained.
	pub(crate) history_limit:     usize,
}

impl Default for RepetitionLimits {
	fn default() -> Self {
		Self { consecutive_limit: 4, max_unit_bytes: 16 * 1024, history_limit: 32 }
	}
}

/// Bounded evidence accompanying a loop decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LoopSignal {
	/// Stable non-secret fingerprint of the repeated unit.
	pub(crate) fingerprint: u64,
	/// Consecutive observations that established the loop.
	pub(crate) repetitions: u32,
}

#[derive(Clone, Debug)]
struct Unit {
	normalized:  String,
	fingerprint: u64,
}

/// Detects repeated text or tool signatures within one turn.
#[derive(Debug)]
pub(crate) struct LoopGuard {
	limits:           RepetitionLimits,
	history:          VecDeque<Unit>,
	consecutive:      u32,
	exact_tail:       Vec<u8>,
	exact_since_scan: usize,
}

impl LoopGuard {
	/// Creates a bounded guard.
	pub(crate) const fn new(limits: RepetitionLimits) -> Self {
		Self {
			limits,
			history: VecDeque::new(),
			consecutive: 0,
			exact_tail: Vec::new(),
			exact_since_scan: 0,
		}
	}

	/// Observes one semantic unit.
	pub(crate) fn observe(&mut self, unit: &str) -> Option<LoopSignal> {
		if let Some(signal) = self.observe_exact(unit, false) {
			return Some(signal);
		}
		let normalized = normalize_unit(unit, self.limits.max_unit_bytes)?;
		let fingerprint = stable_hash(normalized.as_bytes());
		let repeated = self.history.back().is_some_and(|previous| {
			previous.fingerprint == fingerprint && previous.normalized == normalized
		});
		self.consecutive = if repeated {
			self.consecutive.saturating_add(1)
		} else {
			1
		};
		self.history.push_back(Unit { normalized, fingerprint });
		while self.history.len() > self.limits.history_limit {
			self.history.pop_front();
		}
		let (repetitions, signal_fingerprint) =
			repeated_cycle(&self.history, self.limits.consecutive_limit)
				.unwrap_or((self.consecutive, fingerprint));
		(repetitions >= self.limits.consecutive_limit)
			.then_some(LoopSignal { fingerprint: signal_fingerprint, repetitions })
	}

	/// Observes only byte-exact suffix cycles, independent of provider family or
	/// chunk boundaries.
	pub(crate) fn observe_exact_cycle(&mut self, unit: &str) -> Option<LoopSignal> {
		self.observe_exact(unit, false)
	}

	/// Forces the final exact-cycle scan when a stream ends before the cadence
	/// threshold.
	pub(crate) fn finish_exact_cycle(&self) -> Option<LoopSignal> {
		self.exact_signal()
	}

	fn observe_exact(&mut self, unit: &str, force: bool) -> Option<LoopSignal> {
		push_exact_tail(&mut self.exact_tail, unit.as_bytes());
		self.exact_since_scan = self.exact_since_scan.saturating_add(unit.len());
		if !force
			&& self.exact_since_scan < EXACT_SCAN_STRIDE_BYTES
			&& unit.len() < EXACT_SCAN_STRIDE_BYTES
		{
			return None;
		}
		self.exact_since_scan = 0;
		self.exact_signal()
	}

	fn exact_signal(&self) -> Option<LoopSignal> {
		let (period, repetitions) = exact_suffix_cycle(&self.exact_tail)?;
		let unit = &self.exact_tail[self.exact_tail.len() - period..];
		Some(LoopSignal { fingerprint: stable_hash(unit), repetitions })
	}

	/// Clears state before a new attempt or turn.
	pub(crate) fn reset(&mut self) {
		self.history.clear();
		self.consecutive = 0;
		self.exact_tail.clear();
		self.exact_since_scan = 0;
	}
}

fn repeated_cycle(history: &VecDeque<Unit>, threshold: u32) -> Option<(u32, u64)> {
	let length = history.len();
	for period in 1..=length / 2 {
		let mut repetitions = 1_u32;
		while (repetitions as usize + 1) * period <= length {
			let right_start = length - repetitions as usize * period;
			let left_start = right_start - period;
			let same = (0..period).all(|offset| {
				let left = history.get(left_start + offset).expect("index is bounded");
				let right = history.get(right_start + offset).expect("index is bounded");
				left.fingerprint == right.fingerprint && left.normalized == right.normalized
			});
			if !same {
				break;
			}
			repetitions += 1;
		}
		if repetitions >= threshold {
			let mut fingerprint = 0xcbf29ce484222325_u64;
			for offset in 0..period {
				let unit = history
					.get(length - period + offset)
					.expect("index is bounded");
				fingerprint ^= unit.fingerprint;
				fingerprint = fingerprint.wrapping_mul(0x100000001b3);
			}
			return Some((repetitions, fingerprint));
		}
	}
	None
}

fn push_exact_tail(tail: &mut Vec<u8>, delta: &[u8]) {
	if delta.len() >= EXACT_TAIL_BYTES {
		tail.clear();
		tail.extend_from_slice(&delta[delta.len() - EXACT_TAIL_BYTES..]);
		return;
	}
	let overflow = tail
		.len()
		.saturating_add(delta.len())
		.saturating_sub(EXACT_TAIL_BYTES);
	if overflow != 0 {
		tail.copy_within(overflow.., 0);
		tail.truncate(tail.len() - overflow);
	}
	tail.extend_from_slice(delta);
}

fn exact_suffix_cycle(tail: &[u8]) -> Option<(usize, u32)> {
	let max_period = EXACT_MAX_PERIOD_BYTES.min(tail.len() / 3);
	for period in 2..=max_period {
		let unit = &tail[tail.len() - period..];
		if !unit
			.iter()
			.any(|byte| byte.is_ascii_alphabetic() || !byte.is_ascii())
		{
			continue;
		}
		let mut repetitions = 1_usize;
		let mut end = tail.len() - period;
		while end >= period && &tail[end - period..end] == unit {
			repetitions += 1;
			end -= period;
		}
		let (minimum_repetitions, minimum_bytes) = if period <= EXACT_SHORT_MAX_PERIOD_BYTES {
			(4, EXACT_SHORT_MIN_REPEATED_BYTES)
		} else {
			(3, EXACT_LONG_MIN_REPEATED_BYTES)
		};
		if repetitions >= minimum_repetitions && period.saturating_mul(repetitions) >= minimum_bytes {
			return Some((period, repetitions as u32));
		}
	}
	None
}

fn normalize_unit(unit: &str, limit: usize) -> Option<String> {
	let mut normalized = String::with_capacity(unit.len().min(limit));
	for word in unit.split_ascii_whitespace() {
		if !normalized.is_empty() {
			normalized.push(' ');
		}
		normalized.push_str(word);
		if normalized.len() > limit {
			return None;
		}
	}
	(!normalized.is_empty()).then_some(normalized)
}

fn fnv_update(mut hash: u64, bytes: &[u8]) -> u64 {
	for byte in bytes {
		hash ^= u64::from(*byte);
		hash = hash.wrapping_mul(0x100000001b3);
	}
	hash
}

fn stable_hash(bytes: &[u8]) -> u64 {
	fnv_update(0xcbf29ce484222325_u64, bytes)
}

/// Cap for the retained prefix of one normalized exchange.
const EXCHANGE_PREFIX_BYTES: usize = 16 * 1024;

/// Streaming fingerprint of one `name\0arguments\0result` exchange:
/// the whitespace-normalized unit is hashed in full while only its
/// first `EXCHANGE_PREFIX_BYTES` bytes are retained. Long exchanges
/// therefore stay distinguishable by `(hash, normalized_len, prefix)`
/// instead of collapsing to an empty canonical string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NormalizedExchange {
	pub(crate) hash:           u64,
	pub(crate) normalized_len: usize,
	pub(crate) prefix:         String,
}

impl NormalizedExchange {
	/// Normalizes `unit` in one streaming pass without materializing
	/// the full normalized string.
	pub(crate) fn from_unit(unit: &str) -> Self {
		let mut hash = 0xcbf29ce484222325_u64;
		let mut normalized_len = 0usize;
		let mut prefix = String::new();
		for word in unit.split_ascii_whitespace() {
			if normalized_len != 0 {
				hash = fnv_update(hash, b" ");
				normalized_len += 1;
				push_exchange_prefix(&mut prefix, " ");
			}
			hash = fnv_update(hash, word.as_bytes());
			normalized_len += word.len();
			push_exchange_prefix(&mut prefix, word);
		}
		Self { hash, normalized_len, prefix }
	}
}

fn push_exchange_prefix(prefix: &mut String, text: &str) {
	let remaining = EXCHANGE_PREFIX_BYTES.saturating_sub(prefix.len());
	if remaining == 0 {
		return;
	}
	if text.len() <= remaining {
		prefix.push_str(text);
		return;
	}
	let mut end = remaining;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	prefix.push_str(&text[..end]);
}

/// Configuration for cross-turn repetition detection (donor
/// `CrossTurnLimits`, trimmed to the counters the actor wiring uses;
/// the donor canonical-bytes cap is folded into unit normalization).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CrossTurnLimits {
	/// Equivalent consecutive turns required to declare a loop.
	pub(crate) consecutive_limit: u32,
	/// Committed turn fingerprints retained.
	pub(crate) history_limit:     usize,
}

impl Default for CrossTurnLimits {
	fn default() -> Self {
		Self { consecutive_limit: 3, history_limit: 16 }
	}
}

/// Canonical fingerprint of one turn's tool exchanges, each exchange
/// a `name\0arguments\0result` unit (donor `fingerprint_turn`,
/// trimmed: raw structural triples instead of the donor's
/// intent-metadata-stripped canonical JSON).
pub(crate) fn fingerprint_exchanges(
	exchanges: &[NormalizedExchange],
) -> (u64, Vec<NormalizedExchange>) {
	let mut hash = 0xcbf29ce484222325_u64;
	for exchange in exchanges {
		hash = fnv_update(hash, &exchange.hash.to_le_bytes());
		hash = fnv_update(hash, &(exchange.normalized_len as u64).to_le_bytes());
		hash = fnv_update(hash, exchange.prefix.as_bytes());
		hash = fnv_update(hash, &[0]);
	}
	(hash, exchanges.to_vec())
}

/// One accumulated cross-turn observation: the previous exchange
/// cycle, streak count, mutation epoch, and last attached tree
/// baseline.
#[derive(Debug)]
struct CrossTurnObservation {
	fingerprint:    u64,
	canonical:      Vec<NormalizedExchange>,
	repetitions:    u32,
	mutation_epoch: u32,
	last_tree:      Option<String>,
}

/// Detects equivalent tool-call cycles repeating across consecutive
/// committed steps without textual progress (donor
/// `CrossTurnLoopGuard`). A streak only continues while the
/// workspace was not mutated between steps: same `mutation_epoch`,
/// and when an `Exec` ran since the last tree snapshot, the same
/// lazy `write_tree` OID. The first attached tree baseline never
/// resets the streak (subsuming the donor's missing-tree wildcard);
/// a later differing tree does.
#[derive(Debug)]
pub(crate) struct CrossTurnLoopGuard {
	limits:  CrossTurnLimits,
	history: VecDeque<u64>,
	last:    Option<CrossTurnObservation>,
}

impl CrossTurnLoopGuard {
	/// Creates a bounded cross-turn guard.
	pub(crate) fn new(limits: CrossTurnLimits) -> Self {
		Self { limits, history: VecDeque::new(), last: None }
	}

	/// True when these exchanges would continue the current streak;
	/// the actor then computes the lazy tree OID for the gate.
	pub(crate) fn is_candidate(&self, exchanges: &[NormalizedExchange]) -> bool {
		let Some(last) = &self.last else {
			return false;
		};
		let (next_fingerprint, next_canonical) = fingerprint_exchanges(exchanges);
		next_fingerprint == last.fingerprint && next_canonical == last.canonical
	}

	/// Consumes one committed step observation. `tree_oid` is only
	/// supplied when `exec_since_tree` is set and the step is a repeat
	/// candidate; otherwise it is `None` and an unchanged epoch counts
	/// as an unchanged tree. A `None` tree on the first observation is
	/// never a reset: the first attached baseline only sets the
	/// comparison point for later steps.
	pub(crate) fn observe(
		&mut self,
		textual_progress: bool,
		exchanges: &[NormalizedExchange],
		mutation_epoch: u32,
		tree_oid: Option<&str>,
		exec_since_tree: bool,
	) -> Option<LoopSignal> {
		if textual_progress || exchanges.is_empty() {
			self.last = None;
			return None;
		}
		let (fingerprint, canonical) = fingerprint_exchanges(exchanges);
		let (repetitions, last_tree) = match &self.last {
			Some(previous)
				if previous.fingerprint == fingerprint
					&& previous.canonical == canonical
					&& previous.mutation_epoch == mutation_epoch =>
			{
				// Without an Exec since the last snapshot and with an
				// unchanged epoch the worktree cannot have moved, so a
				// skipped snapshot (None) is treated as unchanged. With
				// an Exec, compare the baseline; a first baseline never
				// resets the streak.
				let tree_unchanged = !exec_since_tree
					|| !matches!(
						(&previous.last_tree, tree_oid),
						(Some(previous_tree), Some(current))
							if previous_tree.as_str() != current
					);
				if tree_unchanged {
					(
						previous.repetitions.saturating_add(1),
						previous
							.last_tree
							.clone()
							.or_else(|| tree_oid.map(str::to_string)),
					)
				} else {
					(1, tree_oid.map(str::to_string))
				}
			},
			_ => (1, tree_oid.map(str::to_string)),
		};
		self.last = Some(CrossTurnObservation {
			fingerprint,
			canonical,
			repetitions,
			mutation_epoch,
			last_tree,
		});
		self.history.push_back(fingerprint);
		while self.history.len() > self.limits.history_limit {
			self.history.pop_front();
		}
		(repetitions >= self.limits.consecutive_limit)
			.then_some(LoopSignal { fingerprint, repetitions })
	}
}

#[cfg(test)]
mod tests {
	fn exchange(unit: &str) -> NormalizedExchange {
		NormalizedExchange::from_unit(unit)
	}

	#[test]
	fn cross_turn_trips_after_consecutive_equivalent_turns() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("read\0{\"path\":\"a\"}\0contents")];
		assert!(guard.observe(false, &exchanges, 7, None, false).is_none());
		assert!(guard.observe(false, &exchanges, 7, None, false).is_none());
		let signal = guard
			.observe(false, &exchanges, 7, None, false)
			.expect("third equivalent turn trips");
		assert_eq!(signal.repetitions, 3);
	}

	#[test]
	fn cross_turn_three_identical_bash_steps_without_tree_change_trip() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("bash\0{\"command\":\"ls\"}\0")];
		// First step is not a candidate, so the actor skips write_tree.
		assert!(guard.observe(false, &exchanges, 4, None, true).is_none());
		assert!(
			guard
				.observe(false, &exchanges, 4, Some("t1"), true)
				.is_none()
		);
		let signal = guard
			.observe(false, &exchanges, 4, Some("t1"), true)
			.expect("third identical bash step trips when the tree is unchanged");
		assert_eq!(signal.repetitions, 3);
	}

	#[test]
	fn cross_turn_bash_steps_that_change_the_tree_do_not_trip() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("bash\0{\"command\":\"touch f\"}\0")];
		assert!(
			guard
				.observe(false, &exchanges, 4, Some("t1"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(false, &exchanges, 4, Some("t2"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(false, &exchanges, 4, Some("t3"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(false, &exchanges, 4, Some("t4"), true)
				.is_none(),
			"every step moved the tree, so the streak never reaches the limit"
		);
	}

	#[test]
	fn cross_turn_missing_tree_on_first_turn_is_wildcard() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("read\0{\"path\":\"a\"}\0contents")];
		// First observation attaches no tree baseline; the first Some
		// attachment later never resets the streak.
		assert!(guard.observe(false, &exchanges, 3, None, true).is_none());
		assert!(
			guard
				.observe(false, &exchanges, 3, Some("tree1"), true)
				.is_none()
		);
		let signal = guard
			.observe(false, &exchanges, 3, Some("tree1"), true)
			.expect("third equivalent turn trips despite None first tree");
		assert_eq!(signal.repetitions, 3);
	}

	#[test]
	fn cross_turn_tree_changing_every_step_never_trips() {
		// Prod-shaped sequence: first step is not a candidate (no lazy
		// snapshot, None); each later bash step changes tracked worktree
		// contents, so the tree OID differs every time and the streak
		// must never reach the limit.
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("bash\0{\"command\":\"printf x >> tracked\"}\0ok")];
		assert!(guard.observe(false, &exchanges, 3, None, true).is_none());
		for tree in ["t2", "t3", "t4", "t5"] {
			assert!(
				guard
					.observe(false, &exchanges, 3, Some(tree), true)
					.is_none(),
				"tree {tree} must not trip"
			);
		}
	}

	#[test]
	fn cross_turn_resets_on_progress_epoch_tree_and_change() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let exchanges = vec![exchange("read\0{}\0x")];
		assert!(
			guard
				.observe(false, &exchanges, 1, Some("t"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(true, &exchanges, 1, Some("t"), true)
				.is_none(),
			"progress resets"
		);
		assert!(
			guard
				.observe(false, &exchanges, 1, Some("t"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(false, &exchanges, 2, Some("t"), true)
				.is_none(),
			"new epoch resets"
		);
		// Baseline is now `t`; a different tree resets the count.
		assert!(
			guard
				.observe(false, &exchanges, 2, Some("t2"), true)
				.is_none(),
			"new tree resets"
		);
		assert!(
			guard
				.observe(false, &exchanges, 2, Some("t2"), true)
				.is_none()
		);
		let other = vec![exchange("write\0{}\0y")];
		assert!(
			guard.observe(false, &other, 2, Some("t2"), true).is_none(),
			"changed exchanges reset"
		);
		assert!(guard.observe(false, &[], 2, None, false).is_none(), "empty exchanges reset");
	}

	#[test]
	fn cross_turn_distinct_long_exchanges_do_not_trip() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		// All three exceed 16 KiB and share the retained prefix, so
		// only the streaming full hash distinguishes them. The old
		// >16 KiB collapse mapped every one of them to "" and tripped.
		let prefix = "x".repeat(EXCHANGE_PREFIX_BYTES + 100);
		for suffix in ["a", "b", "c"] {
			let exchanges = vec![exchange(&format!("{prefix}{suffix}"))];
			assert!(
				exchanges[0].normalized_len > EXCHANGE_PREFIX_BYTES,
				"fixture must exceed the prefix cap"
			);
			assert!(
				guard
					.observe(false, &exchanges, 1, Some("t"), true)
					.is_none(),
				"distinct long exchange {suffix} must not trip"
			);
		}
	}

	#[test]
	fn cross_turn_identical_long_exchanges_trip() {
		let mut guard = CrossTurnLoopGuard::new(CrossTurnLimits::default());
		let unit = format!("bash\0{}\0{}", "a".repeat(20 * 1024), "b".repeat(20 * 1024));
		let exchanges = vec![exchange(&unit)];
		assert!(exchanges[0].normalized_len > EXCHANGE_PREFIX_BYTES);
		assert!(exchanges[0].prefix.len() <= EXCHANGE_PREFIX_BYTES);
		assert!(
			guard
				.observe(false, &exchanges, 1, Some("t"), true)
				.is_none()
		);
		assert!(
			guard
				.observe(false, &exchanges, 1, Some("t"), true)
				.is_none()
		);
		let signal = guard
			.observe(false, &exchanges, 1, Some("t"), true)
			.expect("third identical long exchange trips");
		assert_eq!(signal.repetitions, 3);
	}

	#[test]
	fn normalized_exchange_collapses_whitespace_and_bounds_prefix() {
		let spaced = exchange("  alpha\tbeta\n gamma  ");
		let plain = exchange("alpha beta gamma");
		assert_eq!(spaced, plain);
		assert_eq!(spaced.normalized_len, "alpha beta gamma".len());
		let long = exchange(&format!("{} tail", "z".repeat(EXCHANGE_PREFIX_BYTES + 50)));
		assert_eq!(long.prefix.len(), EXCHANGE_PREFIX_BYTES);
		assert!(long.normalized_len > EXCHANGE_PREFIX_BYTES);
	}
	use std::str;

	use super::*;

	#[test]
	fn consecutive_units_trip_at_the_donor_threshold() {
		let limits = RepetitionLimits { consecutive_limit: 2, ..RepetitionLimits::default() };
		let mut guard = LoopGuard::new(limits);
		assert!(guard.observe("same").is_none());
		let signal = guard
			.observe(" same ")
			.expect("normalized duplicate trips on the second observation");
		assert_eq!(signal.repetitions, 2);
		guard.reset();
		assert!(guard.observe("same").is_none());
		assert!(guard.observe("same").is_some());
	}

	#[test]
	fn repeated_multi_unit_cycle_is_detected() {
		let limits = RepetitionLimits { consecutive_limit: 3, ..RepetitionLimits::default() };
		let mut guard = LoopGuard::new(limits);
		for unit in ["alpha", "beta", "alpha", "beta", "alpha"] {
			assert!(guard.observe(unit).is_none());
		}
		assert!(guard.observe("beta").is_some());
	}

	#[test]
	fn long_exact_cycle_is_detected_across_token_sized_deltas() {
		const CYCLE: &str = "% shipped. 100% delivered. 100% verified. 100% validated. 100% \
		                     approved. 100% accepted. 100% merged. 100% deployed. 100% live. 100% \
		                     operational. 100% successful. 100% excellent. 100% perfect. 100% \
		                     final. 100% absolute. 100% total. 100% whole. 100% full. 100% entire. \
		                     100% complete. 100% done. 100% finished. 100";
		let runaway = format!("Healthy lead sentence. {}", CYCLE.repeat(6));
		let mut guard = LoopGuard::new(RepetitionLimits::default());
		let mut detected = None;
		for chunk in runaway.as_bytes().chunks(23) {
			let chunk = str::from_utf8(chunk).expect("ASCII fixture");
			if let Some(signal) = guard.observe(chunk) {
				detected = Some(signal);
				break;
			}
		}
		assert!(detected.is_some(), "long exact response cycle must terminate");
	}

	#[test]
	fn exact_cycle_completed_after_the_last_cadence_scan_is_caught_at_stream_end() {
		let unit: String = ('a'..='z').chain('A'..='S').collect();
		assert_eq!(unit.len(), 45);
		let prelude = "prelude prose, not looped: ";
		assert_eq!(prelude.len(), 27);
		let runaway = format!("{prelude}{}", unit.repeat(4));
		assert_eq!(runaway.len(), 207);
		let mut guard = LoopGuard::new(RepetitionLimits::default());
		for chunk in runaway.as_bytes().chunks(9) {
			let chunk = str::from_utf8(chunk).expect("ASCII fixture");
			assert!(
				guard.observe_exact_cycle(chunk).is_none(),
				"cycle must not be detectable before it completes"
			);
		}
		let signal = guard
			.finish_exact_cycle()
			.expect("stream end must force one final exact scan");
		assert_eq!(signal.repetitions, 4);
	}

	#[test]
	fn digit_and_punctuation_cycles_are_legitimate_output() {
		let numeric = "0123456789".repeat(30);
		let mut guard = LoopGuard::new(RepetitionLimits::default());
		assert!(guard.observe_exact_cycle(&numeric).is_none());
		assert!(guard.finish_exact_cycle().is_none());

		let emoji = "\u{1F30A} ".repeat(120);
		let mut guard = LoopGuard::new(RepetitionLimits::default());
		assert!(
			guard.observe_exact_cycle(&emoji).is_some(),
			"pictographic runaway must still be caught"
		);
	}

	#[test]
	fn tool_call_signatures_trip_on_the_fourth_identical_call() {
		let mut guard = LoopGuard::new(RepetitionLimits::default());
		for index in 0..3 {
			assert!(guard.observe("bash\u{0}{\"command\":\"ls\"}").is_none(), "call {index}");
		}
		let signal = guard
			.observe("bash\u{0}{\"command\":\"ls\"}")
			.expect("fourth identical call reaches the donor default limit");
		assert_eq!(signal.repetitions, 4);
	}
}
