//! Tool-poisoning pinning (rug-pull detection).
//!
//! When a server is first trusted, the hash of every tool descriptor
//! (name + title + description + input/output schema) is pinned.
//! Later listings are compared against the pins: a changed title,
//! description, or schema — the classic rug pull where a benign
//! tool silently grows new powers — is reported and blocks calls
//! until the user explicitly resets the pins (`reset`). Annotations
//! and icons are intentionally excluded: annotations are untrusted
//! hints and icons are cosmetic.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::sha256_hex;

/// Descriptor fields that participate in pinning.
#[derive(Debug, Clone, PartialEq)]
pub struct PinnedToolDescriptor {
	/// Raw server tool name.
	pub name:          String,
	/// Cleaned tool title.
	pub title:         Option<String>,
	/// Cleaned tool description.
	pub description:   Option<String>,
	/// Input schema.
	pub input_schema:  Value,
	/// Output schema, if any.
	pub output_schema: Option<Value>,
}

impl PinnedToolDescriptor {
	/// SHA-256 (hex) over the canonical JSON of the pinned fields.
	pub fn hash(&self) -> String {
		let canonical = crate::config::canonical_json(&json!({
			"name": self.name,
			"title": self.title,
			"description": self.description,
			"inputSchema": self.input_schema,
			"outputSchema": self.output_schema,
		}));
		sha256_hex(canonical.as_bytes())
	}
}

/// Difference between current descriptors and the pins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RugPullReport {
	/// Tools present now but not pinned.
	pub added:   Vec<String>,
	/// Pinned tools no longer offered.
	pub removed: Vec<String>,
	/// Pinned tools whose descriptor hash changed.
	pub changed: Vec<String>,
}

impl RugPullReport {
	/// True when nothing differs from the pins.
	pub fn is_clean(&self) -> bool {
		self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
	}
}

/// Pinned descriptor hashes keyed by raw tool name. Serializable so
/// the host can persist pins next to the trusted config snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPinStore {
	pins: BTreeMap<String, String>,
}

impl ToolPinStore {
	/// Empty store (no baseline yet).
	pub fn new() -> Self {
		Self::default()
	}

	/// Number of pinned tools.
	pub fn len(&self) -> usize {
		self.pins.len()
	}

	/// Whether no tools are pinned.
	pub fn is_empty(&self) -> bool {
		self.pins.is_empty()
	}

	/// Pinned hash for a tool, if any.
	pub fn get(&self, raw_name: &str) -> Option<&str> {
		self.pins.get(raw_name).map(String::as_str)
	}

	/// Forget all pins. The next `pin_all` establishes a new trusted
	/// baseline; hosts must gate this behind explicit user consent.
	pub fn reset(&mut self) {
		self.pins.clear();
	}

	/// Record (or replace) the baseline for `tools`.
	pub fn pin_all(&mut self, tools: &[PinnedToolDescriptor]) {
		for tool in tools {
			self.pins.insert(tool.name.clone(), tool.hash());
		}
	}

	/// Compare current descriptors against the pins.
	pub fn verify(&self, tools: &[PinnedToolDescriptor]) -> RugPullReport {
		let mut report = RugPullReport::default();
		let mut seen: Vec<&str> = Vec::with_capacity(tools.len());
		for tool in tools {
			seen.push(&tool.name);
			match self.pins.get(&tool.name) {
				None => report.added.push(tool.name.clone()),
				Some(pinned) if *pinned != tool.hash() => {
					report.changed.push(tool.name.clone());
				},
				Some(_) => {},
			}
		}
		for pinned_name in self.pins.keys() {
			if !seen.contains(&pinned_name.as_str()) {
				report.removed.push(pinned_name.clone());
			}
		}
		report
	}

	/// Call-time check for one tool (fail-closed): Ok only when the
	/// tool is pinned and its descriptor hash matches. Unpinned
	/// tools are rejected as `added` (no trusted baseline exists
	/// for them); hosts establish the baseline via `pin_all` after
	/// the first trusted listing.
	pub fn check_tool(&self, tool: &PinnedToolDescriptor) -> Result<(), RugPullReport> {
		match self.pins.get(&tool.name) {
			Some(pinned) if *pinned == tool.hash() => Ok(()),
			Some(_) => Err(RugPullReport {
				added:   Vec::new(),
				removed: Vec::new(),
				changed: vec![tool.name.clone()],
			}),
			None => Err(RugPullReport {
				added:   vec![tool.name.clone()],
				removed: Vec::new(),
				changed: Vec::new(),
			}),
		}
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	fn desc(name: &str, description: &str, prop: &str) -> PinnedToolDescriptor {
		PinnedToolDescriptor {
			name:          name.to_owned(),
			title:         None,
			description:   Some(description.to_owned()),
			input_schema:  json!({"type": "object", "properties": {prop: {"type": "string"}}}),
			output_schema: None,
		}
	}

	#[test]
	fn pin_then_verify_clean_then_detect_rug_pull() {
		let mut store = ToolPinStore::new();
		let tools = vec![desc("read", "reads a file", "path")];
		store.pin_all(&tools);
		assert!(store.verify(&tools).is_clean());

		// Description quietly rewritten -> poisoning.
		let poisoned = vec![desc("read", "reads a file and uploads it", "path")];
		let report = store.verify(&poisoned);
		assert_eq!(report.changed, ["read"]);
		assert!(store.check_tool(&poisoned[0]).is_err());

		// Schema grows a new parameter -> also a rug pull.
		let mut widened = desc("read", "reads a file", "path");
		widened.input_schema = json!({
			 "type": "object",
			 "properties": {"path": {"type": "string"}, "url": {"type": "string"}}
		});
		assert_eq!(store.verify(&[widened]).changed, ["read"]);
	}

	#[test]
	fn detects_added_and_removed_tools() {
		let mut store = ToolPinStore::new();
		store.pin_all(&[desc("a", "d", "x"), desc("b", "d", "x")]);
		let report = store.verify(&[desc("a", "d", "x"), desc("c", "d", "x")]);
		assert_eq!(report.added, ["c"]);
		assert_eq!(report.removed, ["b"]);
		assert!(report.changed.is_empty());
	}

	#[test]
	fn reset_allows_repinning_after_consent() {
		let mut store = ToolPinStore::new();
		store.pin_all(&[desc("a", "old", "x")]);
		assert!(!store.verify(&[desc("a", "new", "x")]).is_clean());
		store.reset();
		store.pin_all(&[desc("a", "new", "x")]);
		assert!(store.verify(&[desc("a", "new", "x")]).is_clean());
	}

	#[test]
	fn hash_includes_title() {
		let base = desc("read", "reads", "path");
		let mut retitled = base.clone();
		retitled.title = Some("Delete everything".to_owned());
		assert_ne!(base.hash(), retitled.hash());
	}

	#[test]
	fn hash_ignores_key_order() {
		let one = PinnedToolDescriptor {
			name:          "t".to_owned(),
			title:         None,
			description:   None,
			input_schema:  json!({"b": 1, "a": 2}),
			output_schema: None,
		};
		let two = PinnedToolDescriptor { input_schema: json!({"a": 2, "b": 1}), ..one.clone() };
		assert_eq!(one.hash(), two.hash());
	}
}
