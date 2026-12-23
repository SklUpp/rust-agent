//! Usage accounting: provider usage counters normalized into
//! disjoint `ModelUsage` counters, plus the benign-empty-stop
//! classification the accumulator applies when finalizing.

use aragent_engine::{ApiError, ModelUsage};
use serde_json::{Map, Value, json};

/// One usage counter as `u64`. Providers encode counts as `4096.0` on
/// some wires (OMP F6): integral floats (and numeric strings carrying
/// either form) count; fractional, negative or non-finite values do not.
pub(super) fn integral_count(value: &Value) -> Option<u64> {
	fn from_f64(value: f64) -> Option<u64> {
		(value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value < 18_446_744_073_709_551_616.0)
			.then(|| value as u64)
	}
	match value {
		Value::Number(number) => number.as_u64().or_else(|| number.as_f64().and_then(from_f64)),
		Value::String(text) => {
			let text = text.trim();
			text.parse::<u64>().ok().or_else(|| text.parse::<f64>().ok().and_then(from_f64))
		},
		_ => None,
	}
}

fn usage_count(object: &Map<String, Value>, key: &str) -> Option<u64> {
	object.get(key).and_then(integral_count)
}

fn usage_count_any(object: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
	keys.iter().find_map(|key| usage_count(object, key))
}

fn nested_usage_count(object: &Map<String, Value>, details_key: &str, field: &str) -> Option<u64> {
	object
		.get(details_key)
		.and_then(Value::as_object)
		.and_then(|details| usage_count(details, field))
}

pub(super) fn has_usage(usage: &ModelUsage) -> bool {
	usage.input_tokens.is_some()
		|| usage.output_tokens.is_some()
		|| usage.cache_read_tokens.is_some()
		|| usage.cache_write_tokens.is_some()
		|| usage.reasoning_tokens.is_some()
		|| usage.cost.is_some()
		|| usage.premium_requests.is_some()
}
/// Attach already-accumulated usage to a stream error's `details` as
/// typed `{"usage": {...}}` JSON so the engine can journal billed
/// tokens from a failed attempt instead of discarding them. Existing
/// object details are preserved (only `body` is sanitized downstream);
/// a prior `usage` key is replaced by the latest snapshot.
pub(crate) fn attach_usage_to_error(mut error: ApiError, usage: Option<&ModelUsage>) -> ApiError {
	let Some(usage) = usage.filter(|usage| has_usage(usage)) else {
		return error;
	};
	let Ok(value) = serde_json::to_value(usage) else {
		return error;
	};
	let details = match error.details.take() {
		Some(Value::Object(mut map)) => {
			map.insert("usage".to_string(), value);
			Value::Object(map)
		},
		Some(other) => json!({ "context": other, "usage": value }),
		None => json!({ "usage": value }),
	};
	error.details = Some(details);
	error
}

/// Provider-reported total cost: a bare numeric `cost` (OpenRouter-style)
/// or a `cost.total` object. Absent stays `None` — the router model
/// listing carries no pricing, so cost is never derived locally.
fn usage_cost(usage: &Map<String, Value>) -> Option<f64> {
	let cost = usage.get("cost")?;
	cost.as_f64()
		.or_else(|| cost.get("total").and_then(Value::as_f64))
		.filter(|value| value.is_finite() && *value >= 0.0)
}

pub(super) fn parse_usage(value: Option<&Value>) -> Option<ModelUsage> {
	let usage = value?.as_object()?;
	// Normalize usage into disjoint counters so downstream sums of
	// input+cache describe the full prompt exactly once. Faithful port of
	// legacy `normalize_usage` (crates/pi-agent/src/provider.rs:1072-1129)
	// and OMP `calculateOpenAIUsageAccounting` + `firstPositiveNumber`
	// (openai-shared.ts:434-449, openai-completions.ts:166-171,1833-1845):
	// OpenAI-style `prompt_tokens` already includes cache reads/writes:
	// subtract the detail counters. DeepSeek-style hit/miss pairs subtract
	// only the hit (the miss is already the uncached remainder). A
	// miss-only report counts the miss as the write. Anthropic-style
	// `input_tokens` excludes caches and is kept as-is.
	let prompt_tokens = usage_count(usage, "prompt_tokens");
	// firstPositiveNumber chain: an explicit zero in an early spelling
	// must not shadow a positive count in a later spelling. Presence is
	// still preserved when every spelling reports zero.
	let cache_read_candidates = [
		usage_count(usage, "cached_tokens"),
		usage_count(usage, "prompt_cache_hit_tokens"),
		nested_usage_count(usage, "prompt_tokens_details", "cached_tokens"),
		nested_usage_count(usage, "input_tokens_details", "cached_tokens"),
		usage_count(usage, "cachedContentTokenCount"),
		usage_count(usage, "cache_read_input_tokens"),
		usage_count(usage, "cache_read_tokens"),
	];
	let cache_read_tokens = cache_read_candidates
		.iter()
		.copied()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| cache_read_candidates.iter().copied().flatten().next());
	let write_detail = nested_usage_count(usage, "prompt_tokens_details", "cache_write_tokens")
		.or_else(|| nested_usage_count(usage, "input_tokens_details", "cache_write_tokens"));
	let cache_write_top =
		usage_count_any(usage, &["cache_creation_input_tokens", "cache_write_tokens"]);
	let deepseek_miss = usage_count(usage, "prompt_cache_miss_tokens");
	// OMP `isDeepSeekUsage`: hit+miss both reported, no explicit write
	// counter (detail or top-level) defined, and a positive miss.
	let deepseek_style = usage_count(usage, "prompt_cache_hit_tokens").is_some()
		&& deepseek_miss.is_some_and(|miss| miss > 0)
		&& write_detail.is_none()
		&& cache_write_top.is_none();
	let cache_write_tokens = if deepseek_style {
		None
	} else {
		// A defined write count at either level (detail or
		// top-level, including 0, e.g. a translator-synthesized
		// `cache_write_tokens: 0`) blocks the DeepSeek miss
		// fallback (mirrors the `deepseek_style` gate above; OMP
		// openai-shared.ts:436-444): the miss is already the
		// uncached remainder of `prompt_tokens`, so charging it
		// as write would zero `input`. A defined zero still
		// cannot shadow a positive write counter at the other
		// level (first-positive chain below).
		let miss_fallback =
			if write_detail.is_some() || cache_write_top.is_some() { None } else { deepseek_miss };
		[write_detail, cache_write_top, miss_fallback]
			.into_iter()
			.flatten()
			.find(|value| *value > 0)
			.or_else(|| write_detail.or(cache_write_top).or(miss_fallback))
	};
	// `prompt_tokens` is treated as inclusive (prompt =
	// input + cache-read + cache-write) on every wire seen in
	// this repo. Switch this branch to exclusive form only on
	// captured evidence: a raw CPA frame that carries
	// `input_tokens` with `prompt_tokens == input_tokens` while
	// Anthropic-style cache counters are also present (so
	// prompt != input + cache-read + cache-write). No such
	// fixture exists in `router-android/patches/cpa` or the
	// router tests today; capture raw SSE usage frames from the
	// CPA localhost port (one OpenCode Go turn) to decide.
	let input_tokens = match prompt_tokens {
		Some(prompt) if deepseek_style => Some(prompt.saturating_sub(cache_read_tokens.unwrap_or(0))),
		Some(prompt) => Some(
			prompt
				.saturating_sub(cache_read_tokens.unwrap_or(0))
				.saturating_sub(cache_write_tokens.unwrap_or(0)),
		),
		None => usage_count(usage, "input_tokens"),
	};
	let parsed = ModelUsage {
		input_tokens,
		output_tokens: usage_count_any(usage, &["completion_tokens", "output_tokens"]),
		cache_read_tokens,
		cache_write_tokens,
		reasoning_tokens: nested_usage_count(usage, "completion_tokens_details", "reasoning_tokens")
			.or_else(|| usage_count(usage, "reasoning_tokens")),
		ttft_ms: None,
		duration_ms: None,
		cost: usage_cost(usage),
		premium_requests: usage_count_any(usage, &["premium_requests", "premiumRequests"]),
	};
	has_usage(&parsed).then_some(parsed)
}

/// Whether an empty accumulated response finalizes as a benign stop:
/// a `[DONE]` with no `finish_reason`, or an explicit
/// `stop`/`end` finish reason (OMP `openai-completions.ts:1355-1368`
/// maps a null reason to stop).
pub(super) fn is_benign_empty_stop(done_seen: bool, finish_reason: Option<&str>) -> bool {
	(done_seen && finish_reason.is_none())
		|| finish_reason.is_some_and(|reason| {
			reason.eq_ignore_ascii_case("stop") || reason.eq_ignore_ascii_case("end")
		})
}
