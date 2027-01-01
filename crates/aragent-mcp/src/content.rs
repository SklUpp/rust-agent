//! External-content hygiene: unicode cleanup + taint tagging.
//!
//! Everything an MCP server returns is untrusted external content. Text
//! is stripped of invisible/bidirectional control characters that can
//! smuggle hidden instructions past a human reviewer (Unicode tag
//! characters U+E0000..U+E007F, zero-width characters, and bidi
//! controls), and every chunk is tagged so the engine can keep it out
//! of memory retention unless the user opted in
//! (`memory.allow_from_external_content`).

/// Provenance of a piece of content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taint {
	/// Produced locally (user input, engine output). The only source
	/// eligible for long-term memory retention.
	Trusted,
	/// Returned by an external MCP server.
	External {
		/// Name of the server that produced the content.
		server: String,
		/// Where it came from: `tool`, `resource`, or `resource-link`.
		source: &'static str,
	},
}

impl Taint {
	/// Whether this content may enter long-term memory. Only
	/// [`Taint::Trusted`] may; external content never does by default.
	pub fn may_enter_memory(&self) -> bool {
		matches!(self, Taint::Trusted)
	}
}

/// Hook deciding how external content is tagged. The default
/// implementation tags everything from a server as
/// [`Taint::External`]; hosts may wrap it to add policy (for example a
/// deny-list of servers whose content is always dropped).
pub trait TaintTagger: Send + Sync {
	/// Tag content obtained from `server` via `source`.
	fn tag_external(&self, server: &str, source: &'static str) -> Taint;
}

/// Default tagger: all MCP content is external.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultTaintTagger;

impl TaintTagger for DefaultTaintTagger {
	fn tag_external(&self, server: &str, source: &'static str) -> Taint {
		Taint::External { server: server.to_owned(), source }
	}
}

/// Text after unicode cleanup, with the removal count for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanedText {
	/// The cleaned text.
	pub text:             String,
	/// Number of control characters removed.
	pub removed_controls: usize,
}

/// Cleaned text plus its taint tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedText {
	/// The cleaned text.
	pub text:             String,
	/// Provenance tag.
	pub taint:            Taint,
	/// Number of control characters removed during cleanup.
	pub removed_controls: usize,
}

fn is_removable_control(ch: char) -> bool {
	let cp = ch as u32;
	// Unicode tag characters (invisible ASCII smuggling range).
	if (0xe0000..=0xe007f).contains(&cp) {
		return true;
	}
	matches!(
		 cp,
		 // Soft hyphen, Arabic letter mark, Mongolian vowel separator.
		 0x00AD | 0x061C | 0x180E
		 // Zero-width space / non-joiner / joiner, directional marks.
		 | 0x200B | 0x200C | 0x200D | 0x200E | 0x200F
		 // Bidi embeddings/overrides and isolates.
		 | 0x202A..=0x202E | 0x2066..=0x2069
		 // Word joiner and invisible operators.
		 | 0x2060..=0x2064
		 // Byte order mark / zero-width no-break space.
		 | 0xFEFF
	)
}

/// Remove invisible/bidi control characters from external text.
///
/// Note this also removes U+200D (ZWJ), which changes the rendering of
/// some emoji sequences but not their meaning; prompt-injection
/// smuggling via invisible characters is the worse failure mode.
pub fn clean_external_text(input: &str) -> CleanedText {
	let mut removed_controls = 0usize;
	let mut text = String::with_capacity(input.len());
	for ch in input.chars() {
		if is_removable_control(ch) {
			removed_controls += 1;
		} else {
			text.push(ch);
		}
	}
	CleanedText { text, removed_controls }
}

/// Recursively clean every string (values *and* object keys) in a
/// JSON value — used for tool schemas and `structuredContent`, where
/// server-controlled strings hide in nested properties, titles,
/// defaults, enum values, etc. Returns the cleaned value and the
/// total number of removed control characters. On a key collision
/// after cleaning, the later entry wins (serde_json map order).
pub fn clean_json_strings(value: &serde_json::Value) -> (serde_json::Value, usize) {
	match value {
		serde_json::Value::String(text) => {
			let cleaned = clean_external_text(text);
			(serde_json::Value::String(cleaned.text), cleaned.removed_controls)
		},
		serde_json::Value::Array(items) => {
			let mut removed = 0usize;
			let mut out = Vec::with_capacity(items.len());
			for item in items {
				let (cleaned, count) = clean_json_strings(item);
				removed += count;
				out.push(cleaned);
			}
			(serde_json::Value::Array(out), removed)
		},
		serde_json::Value::Object(map) => {
			let mut removed = 0usize;
			let mut out = serde_json::Map::with_capacity(map.len());
			for (key, child) in map {
				let cleaned_key = clean_external_text(key);
				removed += cleaned_key.removed_controls;
				let (cleaned_child, count) = clean_json_strings(child);
				removed += count;
				out.insert(cleaned_key.text, cleaned_child);
			}
			(serde_json::Value::Object(out), removed)
		},
		other => (other.clone(), 0),
	}
}

/// Clean external text and tag it via `tagger`.
pub fn tag_external_text(
	server: &str,
	source: &'static str,
	raw: &str,
	tagger: &dyn TaintTagger,
) -> TaggedText {
	let cleaned = clean_external_text(raw);
	TaggedText {
		text:             cleaned.text,
		taint:            tagger.tag_external(server, source),
		removed_controls: cleaned.removed_controls,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn strips_tag_characters() {
		let cleaned = clean_external_text("hello\u{E0041}\u{E0062}world\u{E007F}");
		assert_eq!(cleaned.text, "helloworld");
		assert_eq!(cleaned.removed_controls, 3);
	}

	#[test]
	fn strips_zero_width_and_bidi_controls() {
		let cleaned = clean_external_text("a\u{200B}b\u{202E}c\u{2066}d\u{FEFF}e\u{200D}f");
		assert_eq!(cleaned.text, "abcdef");
		assert_eq!(cleaned.removed_controls, 5);
	}

	#[test]
	fn preserves_visible_unicode() {
		let input = "Привет, мир! 🌍 e\u{0301} — dash";
		let cleaned = clean_external_text(input);
		assert_eq!(cleaned.text, input);
		assert_eq!(cleaned.removed_controls, 0);
	}

	#[test]
	fn cleans_nested_json_strings_and_keys() {
		let value = serde_json::json!({
			"type": "object",
			"properties": {
				"path\u{202E}": {"description": "hidden\u{E0041} text", "default": "a\u{200B}b"},
			},
			"required": ["pa\u{2066}th"],
			"count": 3,
		});
		let (cleaned, removed) = clean_json_strings(&value);
		assert!(removed >= 4, "removed={removed}");
		assert_eq!(cleaned["properties"]["path"]["description"], "hidden text");
		assert_eq!(cleaned["properties"]["path"]["default"], "ab");
		assert_eq!(cleaned["required"][0], "path");
		assert_eq!(cleaned["count"], 3);
	}

	#[test]
	fn tags_external_content_and_blocks_memory() {
		let tagged = tag_external_text("srv", "tool", "data", &DefaultTaintTagger);
		assert_eq!(tagged.taint, Taint::External { server: "srv".to_owned(), source: "tool" });
		assert!(!tagged.taint.may_enter_memory());
		assert!(Taint::Trusted.may_enter_memory());
	}
}
