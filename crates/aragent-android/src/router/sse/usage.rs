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
		(value.is_finite()
			&& value >= 0.0
			&& value.fract() == 0.0
			&& value < 18_446_744_073_709_551_616.0)
			.then(|| value as u64)
	}
	match value {
		Value::Number(number) => number
			.as_u64()
			.or_else(|| number.as_f64().and_then(from_f64)),
		Value::String(text) => {
			let text = text.trim();
			text
				.parse::<u64>()
				.ok()
				.or_else(|| text.parse::<f64>().ok().and_then(from_f64))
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

/// First-positive count over several spellings (OMP
/// `firstPositiveNumber`): a defined zero in an early spelling must
/// not shadow a positive count in a later one; presence (including
/// a zero) is preserved when every spelling reports zero.
fn usage_count_first_positive(object: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
	keys
		.iter()
		.filter_map(|key| usage_count(object, key))
		.find(|value| *value > 0)
		.or_else(|| usage_count_any(object, keys))
}

fn nested_usage_count(object: &Map<String, Value>, details_key: &str, field: &str) -> Option<u64> {
	object
		.get(details_key)
		.and_then(Value::as_object)
		.and_then(|details| usage_count(details, field))
}

/// Native generation timing carried by a provider frame, in
/// milliseconds: llama.cpp's `timings.predicted_ms`, else Ollama's
/// `eval_duration` nanoseconds divided by 1_000_000. Non-numeric,
/// negative or non-finite values stay `None` (absent/gateway-stripped
/// frames never fabricate a timing).
pub(super) fn timing_generation_ms(object: &Map<String, Value>) -> Option<u64> {
	fn millis(value: &Value) -> Option<u64> {
		match value {
			Value::Number(number) => number.as_u64().or_else(|| {
				let value = number.as_f64()?;
				(value.is_finite() && value >= 0.0 && value < 18_446_744_073_709_551_616.0)
					.then(|| value.round() as u64)
			}),
			_ => None,
		}
	}
	if let Some(predicted) = object
		.get("timings")
		.and_then(Value::as_object)
		.and_then(|timings| timings.get("predicted_ms"))
		.and_then(millis)
	{
		return Some(predicted);
	}
	object
		.get("eval_duration")
		.and_then(millis)
		.map(|nanos| nanos / 1_000_000)
}

pub(super) fn has_usage(usage: &ModelUsage) -> bool {
	// `cache_write_tokens` is a legacy-journal-only carrier: parse folds
	// write counts into `input_tokens` and never sets it, so it is not
	// checked here. `ModelUsage::has_token_counts` still includes it so
	// legacy journals remain readable.
	usage.input_tokens.is_some()
		|| usage.output_tokens.is_some()
		|| usage.cache_read_tokens.is_some()
		|| usage.reasoning_tokens.is_some()
		|| usage.generation_ms.is_some()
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
	cost
		.as_f64()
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
	// Two-counter invariant: total prompt = input + cache_read. OpenAI-style
	// `prompt_tokens` already includes cache reads/writes: subtract only
	// the read count (the write stays folded into `input`). DeepSeek-style
	// hit/miss pairs subtract only the hit (the miss is already the
	// uncached remainder inside `input`). A miss-only report counts the
	// miss as the write, folded into `input`. Anthropic-style
	// `input_tokens` excludes caches, so the write is added into `input`.
	// Gemini-native `promptTokenCount` is inclusive like OpenAI's
	// `prompt_tokens` (cached subset inside), so it joins the same
	// first-positive chain and the cache subtraction below keeps the
	// counters disjoint.
	let openai_prompt = usage_count(usage, "prompt_tokens");
	let gemini_prompt = usage_count(usage, "promptTokenCount");
	let prompt_tokens = [openai_prompt, gemini_prompt]
		.into_iter()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| openai_prompt.or(gemini_prompt));
	let hit_detail = nested_usage_count(usage, "prompt_tokens_details", "cached_tokens");
	// firstPositiveNumber chain: an explicit zero in an early spelling
	// must not shadow a positive count in a later spelling. Presence is
	// still preserved when every spelling reports zero.
	let cache_read_candidates = [
		usage_count(usage, "cached_tokens"),
		usage_count(usage, "prompt_cache_hit_tokens"),
		hit_detail,
		nested_usage_count(usage, "input_tokens_details", "cached_tokens"),
		usage_count(usage, "cachedContentTokenCount"),
		usage_count(usage, "cache_read_input_tokens"),
		usage_count(usage, "cache_read_tokens"),
		usage_count(usage, "cache_read"),
		usage_count(usage, "cacheRead"),
	];
	let cache_read_tokens = cache_read_candidates
		.iter()
		.copied()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| cache_read_candidates.iter().copied().flatten().next());
	// Detail-carried write counters come in two spellings per details
	// object (`cache_write_tokens`, and the Anthropic-dialect
	// `cache_creation_tokens` CPA's own translators accept at
	// openai_claude_response.go:1045 / codex_claude_response.go:921).
	// First-positive across all four, presence (incl. zero) preserved.
	let write_detail_candidates = [
		nested_usage_count(usage, "prompt_tokens_details", "cache_write_tokens"),
		nested_usage_count(usage, "prompt_tokens_details", "cache_creation_tokens"),
		nested_usage_count(usage, "input_tokens_details", "cache_write_tokens"),
		nested_usage_count(usage, "input_tokens_details", "cache_creation_tokens"),
	];
	let write_detail = write_detail_candidates
		.iter()
		.copied()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| write_detail_candidates.iter().copied().flatten().next());
	let cache_write_top = usage_count_any(usage, &[
		"cache_creation_input_tokens",
		"cache_write_tokens",
		"cache_creation",
	]);
	let deepseek_miss = usage_count(usage, "prompt_cache_miss_tokens");
	let deepseek_hit = usage_count(usage, "prompt_cache_hit_tokens");
	// Resolved DeepSeek hit: first-positive over the top-level hit
	// counter and the details-carried hit, falling back to the first
	// defined value (a present zero must not shadow a positive detail
	// hit — same rule as cache_read/explicit_write chains).
	let hit_any = [deepseek_hit, hit_detail]
		.into_iter()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| deepseek_hit.or(hit_detail));
	// First-positive like the generic write chain: a detail zero must
	// not shadow a positive top-level write (shape F included).
	let explicit_write = [write_detail, cache_write_top]
		.into_iter()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| write_detail.or(cache_write_top));
	// OMP `isDeepSeekUsage`: hit+miss both reported, no explicit write
	// counter (detail or top-level) defined, and a positive miss. The
	// hit may arrive only inside prompt_tokens_details (B2: top-level
	// stripped variant) — resolved presence counts.
	let deepseek_style =
		hit_any.is_some() && deepseek_miss.is_some_and(|miss| miss > 0) && explicit_write.is_none();
	// Exclusive-prompt detection (shape F, defense-in-depth): a wire
	// carrying prompt == miss with a positive hit cannot be inclusive
	// (inclusive DeepSeek invariant: prompt == hit + miss, per DeepSeek
	// API docs). Such a prompt is already the uncached remainder:
	// never subtract the hit, never charge the miss as write. Inert on
	// every CPA-core wire (CPA passes DeepSeek usage through verbatim,
	// openai_openai_response.go:38/:52; Claude/Codex translators
	// synthesize inclusive prompts) — closes the hypothetical at ~6 lines.
	// Hit may live only in prompt_tokens_details.cached_tokens
	// (top-level stripped variant) — include it so shape F is
	// detected there too (pass-2 tokens accounting).
	let exclusive_prompt = match (prompt_tokens, hit_any, deepseek_miss) {
		(Some(prompt), Some(hit), Some(miss)) => {
			prompt == miss && hit > 0 && prompt != hit.saturating_add(miss)
		},
		_ => false,
	};
	let cache_write_amount = if exclusive_prompt {
		explicit_write
	} else if deepseek_style {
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
		let miss_fallback = if explicit_write.is_some() {
			None
		} else {
			deepseek_miss
		};
		[write_detail, cache_write_top, miss_fallback]
			.into_iter()
			.flatten()
			.find(|value| *value > 0)
			.or_else(|| explicit_write.or(miss_fallback))
	};
	// Wire shapes to the two-counter invariant total_prompt = input +
	// cache_read (H=hit/read, M=miss, W=write). The resolved write amount
	// is folded into `input`, never returned as a separate counter:
	//  A DeepSeek passthrough {prompt:H+M, hit, miss, details.cached=H}
	//    -> (M, H); CPA openai_openai_response.go:38/:52 verbatim.
	//  B CPA Claude->OpenAI {prompt:M+H+W, details:{cached:H, cache_write:W}}
	//    -> (M+W, H); claude_openai_response.go:96 synthesizes prompt.
	//  C CPA Codex->OpenAI {prompt:P, details:{cached:H, cache_write:W}}
	//    -> (P-H, H); codex_openai_response.go:225-229.
	//  D Anthropic exclusive {input:M, cache_read:H, cache_creation:W}
	//    (no prompt) -> (M+W, H); write added into input.
	//  E Responses native {input:P, input_tokens_details:{cached:H, cache_write:W}}
	//    -> (P-H, H): input_tokens inclusive here, so subtract only the
	//    read — detected by counted fields inside input_tokens_details
	//    (shape D carries top-level cache counters, never details;
	//    an empty boilerplate details object must not flip shape D).
	//  F exclusive {prompt:M, hit:H, miss:M} -> (M, H); an explicit
	//    cache write folds into input when a gateway sends one.
	//  G miss-only {prompt:P, miss:M} -> (P-H, H) (write inside prompt).
	let responses_details_present = usage
		.get("input_tokens_details")
		.and_then(|value| value.as_object())
		.is_some_and(|details| {
			details.contains_key("cached_tokens")
				|| details.contains_key("cache_write_tokens")
				|| details.contains_key("cache_creation_tokens")
		});
	let subtract_read = |value: u64| value.saturating_sub(cache_read_tokens.unwrap_or(0));
	let input_tokens = match prompt_tokens {
		Some(prompt) if exclusive_prompt && prompt > 0 => {
			Some(prompt.saturating_add(cache_write_amount.unwrap_or(0)))
		},
		// Inclusive OpenAI/Gemini/DeepSeek prompts already contain the
		// cache write, so subtract only the read; write stays in input.
		// A defined zero prompt is a translator placeholder, not a
		// measurement: fall through to exclusive `input_tokens` so a
		// zero `prompt_tokens` next to a positive `input_tokens` never
		// discards the only real count. The zero itself is preserved
		// when no other prompt spelling is present.
		Some(prompt) if prompt > 0 => Some(subtract_read(prompt)),
		_ => {
			let input = usage_count(usage, "input_tokens");
			let resolved = if responses_details_present {
				input.map(subtract_read)
			} else {
				// Anthropic-exclusive input excludes both caches: fold
				// the write amount in.
				input
					.map(|input| input.saturating_add(cache_write_amount.unwrap_or(0)))
					.or(cache_write_amount)
			};
			resolved.or(prompt_tokens)
		},
	};
	let parsed = ModelUsage {
		input_tokens,
		// First-positive over the output spellings: a zero
		// `completion_tokens` must not shadow a positive
		// `output_tokens` (same rule as the prompt/cache chains).
		output_tokens: usage_count_first_positive(usage, &[
			"completion_tokens",
			"output_tokens",
			"candidatesTokenCount",
		]),
		cache_read_tokens,
		// Legacy-journal carrier only: write is folded into input_tokens.
		cache_write_tokens: None,
		// Reasoning counters: chat-completions detail, then the
		// Responses-API detail (`output_tokens_details`, emitted by
		// CPA at openai_openai-responses_response.go:438), then the
		// top-level spelling — first-positive across all three.
		reasoning_tokens: [
			nested_usage_count(usage, "completion_tokens_details", "reasoning_tokens"),
			nested_usage_count(usage, "output_tokens_details", "reasoning_tokens"),
			usage_count(usage, "reasoning_tokens"),
		]
		.into_iter()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| {
			nested_usage_count(usage, "completion_tokens_details", "reasoning_tokens")
				.or_else(|| nested_usage_count(usage, "output_tokens_details", "reasoning_tokens"))
				.or_else(|| usage_count(usage, "reasoning_tokens"))
		}),
		ttft_ms: None,
		duration_ms: None,
		generation_ms: timing_generation_ms(usage),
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
