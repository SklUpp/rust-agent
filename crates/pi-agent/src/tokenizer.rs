use std::{
	cell::RefCell,
	collections::HashMap,
	hash::{Hash, Hasher},
};

use crate::state::{ContentPart, Message};
pub use crate::utok;

/// Token counting: exact embedded-tokenizer counts per model family, plus
/// per-message envelope overhead.
pub struct Tokenizer;

/// Fixed per-image charge (TS `IMAGE_TOKEN_ESTIMATE`): an image has no
/// tokenizer representation, and providers bill a roughly constant amount for
/// an inline image regardless of its encoded size.
pub const IMAGE_TOKEN_ESTIMATE: usize = 1200;

/// Per-message envelope overhead (`<|im_start|>role\n … <|im_end|>`).
const MESSAGE_ENVELOPE_TOKENS: usize = 4;

/// Envelope overhead for one tool call block.
const TOOL_CALL_ENVELOPE_TOKENS: usize = 6;

/// Upper bound on memoized message estimates. Settled history is re-counted by
/// several compaction passes per turn; a bounded map keeps the win without
/// retaining an unbounded graph of past messages. Overflow clears the map (a
/// cache miss is always correct, never a wrong count).
const MESSAGE_ESTIMATE_LIMIT: usize = 8_192;

thread_local! {
	/// `(encoding family, message digest) -> token estimate`. Hashed over every
	/// counted field, so a mutated message (prune/shake/strip) simply misses.
	static MESSAGE_ESTIMATES: RefCell<HashMap<(utok::Encoding, u64), usize>> =
		RefCell::new(HashMap::new());
}

/// Whether `haystack` contains any of `needles`.
fn contains_any(haystack: &str, needles: &[&str]) -> bool {
	needles.iter().any(|n| haystack.contains(n))
}

fn role_tag(role: crate::state::Role) -> u8 {
	match role {
		crate::state::Role::System => 0,
		crate::state::Role::User => 1,
		crate::state::Role::Assistant => 2,
		crate::state::Role::Tool => 3,
		crate::state::Role::Developer => 4,
	}
}

impl Tokenizer {
	/// Exact `o200k_base` token count, the always-embedded default family.
	#[must_use]
	pub fn count_text(text: &str) -> usize {
		utok::Encoding::O200kBase.count(text) as usize
	}

	/// Exact token count for a known model family.
	///
	/// Families not compiled into this build (non-default ones when
	/// `utok-all-families` is off) and unknown models fall back to the
	/// always-embedded `o200k_base` vocabulary.
	#[must_use]
	pub fn count_text_for_model(model: &str, text: &str) -> usize {
		Self::encoding_for(model).count(text) as usize
	}

	/// Resolved, compiled encoding family for `model` (o200k fallback).
	fn encoding_for(model: &str) -> utok::Encoding {
		Self::encoding_for_model(model)
			.filter(|enc| enc.compiled())
			.unwrap_or(utok::Encoding::O200kBase)
	}

	/// Map a model id to its utok family.
	fn encoding_for_model(model: &str) -> Option<utok::Encoding> {
		let m = model.to_ascii_lowercase();
		if m.contains("claude") {
			let enc = if m.contains("opus") {
				if contains_any(&m, &["opus-5", "opus5"]) {
					utok::Encoding::ClaudeV5
				} else if contains_any(
					&m,
					&["opus-4-7", "opus-4.7", "opus-4-8", "opus-4.8", "opus-4-9", "opus-4.9"],
				) {
					utok::Encoding::ClaudeV47
				} else {
					utok::Encoding::ClaudeV3
				}
			} else if contains_any(&m, &["sonnet-5", "sonnet5", "fable-5", "fable5"]) {
				utok::Encoding::ClaudeV5Sonnet
			} else {
				utok::Encoding::ClaudeV3
			};
			return Some(enc);
		}
		if m.contains("qwen") {
			return Some(utok::Encoding::Qwen3);
		}
		if m.contains("deepseek") {
			return Some(utok::Encoding::DeepSeekV3);
		}
		if m.contains("kimi") {
			return Some(utok::Encoding::KimiK2);
		}
		if m.contains("glm") {
			return Some(utok::Encoding::Glm5);
		}
		if m.contains("gpt-3.5")
			|| (m.contains("gpt-4") && !m.contains("4o") && !m.contains("4.1") && !m.contains("4-1"))
		{
			return Some(utok::Encoding::Cl100kBase);
		}
		if m.contains("gpt") || contains_any(&m, &["o1", "o3", "o4", "o5"]) {
			return Some(utok::Encoding::O200kBase);
		}
		None
	}

	/// Token count for a single message: exact content tokens plus envelope
	/// framing and non-text blocks.
	///
	/// Counts the provider-visible shape: `content` is the flat projection of
	/// the text parts, so exactly one of them is counted. Images charge
	/// [`IMAGE_TOKEN_ESTIMATE`]; reasoning blocks and tool calls are billed by
	/// the provider on replay and are counted from their canonical source.
	#[must_use]
	pub fn count_message(msg: &Message) -> usize {
		Self::count_message_memoized(msg, utok::Encoding::O200kBase, |text| Self::count_text(text))
	}

	/// [`Self::count_message`] with the message content and metadata counted
	/// in `model`'s family.
	#[must_use]
	pub fn count_message_for_model(model: &str, msg: &Message) -> usize {
		let encoding = Self::encoding_for(model);
		Self::count_message_memoized(msg, encoding, |text| encoding.count(text) as usize)
	}

	fn count_message_memoized(
		msg: &Message,
		encoding: utok::Encoding,
		count: impl Fn(&str) -> usize,
	) -> usize {
		let key = (encoding, Self::digest(msg, encoding));
		if let Some(tokens) = MESSAGE_ESTIMATES.with(|cache| cache.borrow().get(&key).copied()) {
			return tokens;
		}
		let tokens = Self::count_message_with(msg, count);
		MESSAGE_ESTIMATES.with(|cache| {
			let mut cache = cache.borrow_mut();
			if cache.len() >= MESSAGE_ESTIMATE_LIMIT {
				cache.clear();
			}
			cache.insert(key, tokens);
		});
		tokens
	}

	/// Digest of every field [`Self::count_message_with`] reads. The encoding
	/// family is part of the key so two families never share an estimate.
	fn digest(msg: &Message, encoding: utok::Encoding) -> u64 {
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		encoding.hash(&mut hasher);
		role_tag(msg.role).hash(&mut hasher);
		msg.content.hash(&mut hasher);
		msg.name.hash(&mut hasher);
		msg.tool_call_id.hash(&mut hasher);
		msg.parts.len().hash(&mut hasher);
		for part in &msg.parts {
			match part {
				ContentPart::Text { text } => {
					0u8.hash(&mut hasher);
					text.hash(&mut hasher);
				},
				ContentPart::Thinking { thinking, thinking_signature } => {
					1u8.hash(&mut hasher);
					thinking.hash(&mut hasher);
					thinking_signature.hash(&mut hasher);
				},
				ContentPart::RedactedThinking { data } => {
					2u8.hash(&mut hasher);
					data.hash(&mut hasher);
				},
				ContentPart::Image { data, mime_type, .. } => {
					3u8.hash(&mut hasher);
					data.hash(&mut hasher);
					mime_type.hash(&mut hasher);
				},
				ContentPart::ToolCall { id, name, arguments } => {
					4u8.hash(&mut hasher);
					id.hash(&mut hasher);
					name.hash(&mut hasher);
					// `serde_json::Value` has no stable Hash impl across features;
					// hashing its canonical text keeps the key deterministic.
					arguments.to_string().hash(&mut hasher);
				},
			}
		}
		msg.tool_calls.len().hash(&mut hasher);
		for call in &msg.tool_calls {
			call.id.hash(&mut hasher);
			call.name.hash(&mut hasher);
			call.arguments.to_string().hash(&mut hasher);
		}
		hasher.finish()
	}

	fn count_message_with(msg: &Message, count: impl Fn(&str) -> usize) -> usize {
		let mut tokens = MESSAGE_ENVELOPE_TOKENS;
		let mut text_tokens = 0usize;
		let mut reasoning_tokens = 0usize;
		let mut images = 0usize;
		let mut saw_text_part = false;

		for part in &msg.parts {
			match part {
				ContentPart::Text { text } => {
					if !text.is_empty() {
						saw_text_part = true;
						text_tokens += count(text);
					}
				},
				// Visible reasoning is billed; the opaque signature is not. The
				// donor excludes encrypted reasoning from the local compaction
				// estimate (it is not visible prompt text).
				ContentPart::Thinking { thinking, .. } => {
					reasoning_tokens += count(thinking);
				},
				ContentPart::RedactedThinking { .. } => {},
				ContentPart::Image { .. } => {
					images += 1;
				},
				// Tool-call blocks mirror `msg.tool_calls`; counted below.
				ContentPart::ToolCall { .. } => {},
			}
		}

		// `content` is the flat projection of the text parts. Counting both
		// would double every structured message; prefer the parts when they
		// carry text, otherwise fall back to the projection.
		tokens += if saw_text_part { text_tokens } else { count(&msg.content) };
		tokens += reasoning_tokens;
		tokens += images.saturating_mul(IMAGE_TOKEN_ESTIMATE);

		if let Some(name) = &msg.name {
			tokens += 1 + count(name);
		}

		if let Some(id) = &msg.tool_call_id {
			tokens += 2 + count(id);
		}

		if msg.tool_calls.is_empty() {
			// A structured part may be the only tool-call projection (e.g. a
			// signed history block); `msg.tool_calls` wins when present.
			for part in &msg.parts {
				if let ContentPart::ToolCall { id, name, arguments } = part {
					tokens += TOOL_CALL_ENVELOPE_TOKENS;
					tokens += count(id);
					tokens += count(name);
					tokens += count(&arguments.to_string());
				}
			}
		} else {
			for call in &msg.tool_calls {
				tokens += TOOL_CALL_ENVELOPE_TOKENS;
				tokens += count(&call.id);
				tokens += count(&call.name);
				tokens += count(&call.arguments.to_string());
			}
		}

		tokens
	}

	/// Total token count across messages, including per-message framing.
	#[must_use]
	pub fn count_messages(messages: &[Message]) -> usize {
		Self::count_messages_with(messages, |msg| Self::count_message(msg))
	}

	/// [`Self::count_messages`] with every message counted in `model`'s
	/// family.
	#[must_use]
	pub fn count_messages_for_model(model: &str, messages: &[Message]) -> usize {
		Self::count_messages_with(messages, |msg| Self::count_message_for_model(model, msg))
	}

	fn count_messages_with(messages: &[Message], count: impl Fn(&Message) -> usize) -> usize {
		if messages.is_empty() {
			return 0;
		}
		let mut sum = 3; // Prime conversation tokens
		for msg in messages {
			sum += count(msg);
		}
		sum
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::state::ToolCall;

	#[test]
	fn model_aware_message_counting_uses_the_model_family() {
		let samples = [
			"hello world",
			"fn main() { println!(\"hello, world\"); }",
			"The quick brown fox jumps over the lazy dog; pack my box with five dozen liquor jugs.",
		];
		assert!(
			samples
				.iter()
				.any(|text| Tokenizer::count_text_for_model("claude-opus-4-7", text)
					!= Tokenizer::count_text_for_model("gpt-4o", text)),
			"expected Claude and GPT families to disagree on at least one sample"
		);

		let messages = vec![Message::user(samples[2]), Message::assistant(samples[1])];
		let claude = Tokenizer::count_messages_for_model("claude-opus-4-7", &messages);
		let gpt = Tokenizer::count_messages_for_model("gpt-4o", &messages);
		assert_ne!(claude, gpt);
	}

	#[test]
	fn test_token_counting() {
		assert_eq!(Tokenizer::count_text(""), 0);
		assert!(Tokenizer::count_text("hello world") >= 2);

		let msg = Message::user("test prompt");
		assert!(Tokenizer::count_message(&msg) > 4);

		let msgs = vec![Message::system("sys"), Message::user("usr")];
		assert!(Tokenizer::count_messages(&msgs) > 10);
	}

	#[test]
	fn model_aware_counting_falls_back_cleanly() {
		assert!(Tokenizer::count_text_for_model("gpt-4o", "hello world") > 0);
		assert!(Tokenizer::count_text_for_model("claude-opus-4-7", "hello world") > 0);
		assert_eq!(
			Tokenizer::count_text_for_model("no-such-model", "hello world"),
			Tokenizer::count_text("hello world")
		);

		#[cfg(feature = "utok-all-families")]
		assert_eq!(
			Tokenizer::count_text_for_model("qwen3-max", "hello"),
			crate::utok::Encoding::Qwen3.count("hello") as usize
		);
		#[cfg(not(feature = "utok-all-families"))]
		assert_eq!(
			Tokenizer::count_text_for_model("qwen3-max", "hello"),
			crate::utok::Encoding::O200kBase.count("hello") as usize
		);
	}

	/// A user message built from parts mirrors its text into `content`; the
	/// estimate must not count the same text twice.
	#[test]
	fn parts_text_does_not_double_count_the_flat_projection() {
		let text = "the quick brown fox jumps over the lazy dog";
		let projected = Message::user_with_parts(vec![ContentPart::Text { text: text.to_string() }]);
		let flat = Message::user(text);
		assert_eq!(
			Tokenizer::count_message(&projected),
			Tokenizer::count_message(&flat),
			"mirrored text must be counted once"
		);
	}

	#[test]
	fn image_parts_charge_the_fixed_estimate() {
		let text = "see screenshot";
		let text_only = Message::user_with_parts(vec![ContentPart::Text { text: text.to_string() }]);
		let with_image = Message::user_with_parts(vec![
			ContentPart::Text { text: text.to_string() },
			ContentPart::Image { data: "aGVsbG8=".to_string(), mime_type: "image/png".to_string(), detail: None },
		]);
		assert_eq!(
			Tokenizer::count_message(&with_image),
			Tokenizer::count_message(&text_only) + IMAGE_TOKEN_ESTIMATE
		);
	}

	#[test]
	fn thinking_and_tool_call_blocks_are_counted_once() {
		let mut message = Message::assistant("answer");
		message.parts = vec![
			ContentPart::thinking("deliberation"),
			ContentPart::Text { text: "answer".to_string() },
			ContentPart::tool_call("call_1", "read", serde_json::json!({ "path": "a" })),
		];
		message.tool_calls = vec![ToolCall {
			id: "call_1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({ "path": "a" }),
		}];
		let without_thinking = Message::assistant_with_tools(
			"answer",
			vec![ToolCall {
				id: "call_1".to_string(),
				name: "read".to_string(),
				arguments: serde_json::json!({ "path": "a" }),
			}],
		);
		assert_eq!(
			Tokenizer::count_message(&message),
			Tokenizer::count_message(&without_thinking)
				+ Tokenizer::count_text("deliberation"),
			"the mirrored tool-call block must not be counted twice"
		);
	}

	#[test]
	fn encrypted_reasoning_is_not_billed_locally() {
		let text = "visible planning";
		let plain = Message::user_with_parts(vec![ContentPart::Text { text: text.to_string() }]);
		let signed = {
			let mut message = Message::assistant("");
			message.parts = vec![ContentPart::Thinking {
				thinking:            text.to_string(),
				thinking_signature:  Some("opaque-signature-blob".to_string()),
			}];
			message
		};
		let unsigned = {
			let mut message = Message::assistant("");
			message.parts = vec![ContentPart::thinking(text)];
			message
		};
		let redacted = {
			let mut message = Message::assistant("");
			message.parts = vec![ContentPart::redacted_thinking("opaque-redacted-payload")];
			message
		};
		assert_eq!(
			Tokenizer::count_message(&signed),
			Tokenizer::count_message(&unsigned),
			"the opaque thinking signature is not billed"
		);
		assert_eq!(
			Tokenizer::count_message(&redacted),
			Tokenizer::count_message(&Message::assistant("")),
			"redacted reasoning payloads are not billed"
		);
		assert_eq!(
			Tokenizer::count_message(&signed),
			Tokenizer::count_message(&plain),
			"visible thinking text is billed once"
		);
	}

	#[test]
	fn mutated_messages_miss_the_estimate_memo() {
		let mut message = Message::tool_with_status("call_1", "read", "a long result body", false);
		let before = Tokenizer::count_message(&message);
		message.content = "short".to_string();
		message.parts.clear();
		let after = Tokenizer::count_message(&message);
		assert!(after < before);
	}
}
