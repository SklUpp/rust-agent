//! Wire types for the extracted Python-only eval kernel.
//!
//! Trimmed from `crates/pi-agent/src/eval/types.rs`: [`EvalLanguage`] keeps
//! only the `Py` variant (the Android host's eval tool is py-only), and the
//! transcript/detail structs the pi-agent tool layer owned are dropped.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Runtime backend selected by one eval cell. Python-only by design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EvalLanguage {
	#[serde(rename = "py")]
	Py,
}

impl EvalLanguage {
	pub const ALL: [Self; 1] = [Self::Py];

	pub fn token(self) -> &'static str {
		"py"
	}

	/// Long name used by transcript renderers and approval text.
	pub fn runtime_name(self) -> &'static str {
		"python"
	}

	pub fn display_name(self) -> &'static str {
		"Python"
	}

	pub fn parse(token: &str) -> Option<Self> {
		Self::ALL.into_iter().find(|language| language.token() == token)
	}

	/// Parse a wire backend id (`python`) or an input token (`py`).
	pub fn from_wire(id: &str) -> Option<Self> {
		Self::ALL
			.into_iter()
			.find(|language| language.runtime_name() == id || language.token() == id)
	}
}

/// Backend id emitted in cell outputs. Deserialization accepts both
/// spellings so persisted cells written by older builds still parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EvalBackendId(EvalLanguage);

impl EvalBackendId {
	pub fn of(language: EvalLanguage) -> Self {
		Self(language)
	}

	pub fn language(self) -> EvalLanguage {
		self.0
	}

	pub fn as_str(self) -> &'static str {
		self.0.runtime_name()
	}
}

impl From<EvalLanguage> for EvalBackendId {
	fn from(language: EvalLanguage) -> Self {
		Self(language)
	}
}

impl Serialize for EvalBackendId {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_str(self.as_str())
	}
}

impl<'de> Deserialize<'de> for EvalBackendId {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		struct Visitor;

		impl<'de> serde::de::Visitor<'de> for Visitor {
			type Value = EvalBackendId;

			fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				formatter.write_str("an eval backend id (python or py)")
			}

			fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
				EvalLanguage::from_wire(value).map(EvalBackendId).ok_or_else(|| {
					E::custom(format!("unknown eval backend id `{value}`"))
				})
			}
		}

		deserializer.deserialize_str(Visitor)
	}
}

/// Status event emitted by a prelude helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalStatusEvent {
	pub op: String,
	#[serde(flatten)]
	pub fields: Map<String, Value>,
}

impl EvalStatusEvent {
	pub fn new(op: impl Into<String>) -> Self {
		Self { op: op.into(), fields: Map::new() }
	}

	/// Build from the `application/x-omp-status` bundle value.
	pub fn from_bundle(value: &Value) -> Option<Self> {
		let object = value.as_object()?;
		let op = object.get("op")?.as_str()?.to_string();
		let mut fields = object.clone();
		fields.remove("op");
		Some(Self { op, fields })
	}

	/// Upsert by `op`, merging fields.
	pub fn upsert(events: &mut Vec<Self>, incoming: Self) {
		if let Some(existing) = events.iter_mut().find(|event| event.op == incoming.op) {
			existing.fields.extend(incoming.fields);
			return;
		}
		events.push(incoming);
	}
}

/// Rich output captured from a kernel MIME bundle.
#[derive(Debug, Clone, PartialEq)]
pub enum EvalDisplayOutput {
	Json(Value),
	Image { data: String, mime_type: String },
	Markdown { text: Option<String> },
	Status(EvalStatusEvent),
}

/// Frame emitted by the subprocess runner (NDJSON).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KernelFrame {
	#[serde(rename = "type")]
	pub kind: String,
	#[serde(default)]
	pub id: Option<String>,
	#[serde(default)]
	pub data: Option<String>,
	#[serde(default)]
	pub bundle: Option<Map<String, Value>>,
	#[serde(default)]
	pub ename: Option<String>,
	#[serde(default)]
	pub evalue: Option<String>,
	#[serde(default)]
	pub traceback: Option<Vec<String>>,
	#[serde(default)]
	pub status: Option<String>,
	#[serde(default)]
	pub execution_count: Option<i64>,
	#[serde(default)]
	pub cancelled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelStatus {
	Ok,
	Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelError {
	pub name: String,
	pub value: String,
	pub traceback: Vec<String>,
}

/// One settled kernel execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelExecuteResult {
	pub status: KernelStatus,
	pub execution_count: Option<i64>,
	pub error: Option<KernelError>,
	pub cancelled: bool,
	pub timed_out: bool,
	pub stdin_requested: bool,
	pub kernel_killed: bool,
}

/// Callbacks for a single execution.
pub struct KernelExecuteOptions<'a> {
	/// Caller-chosen id; frames carry it back for routing.
	pub run_id: String,
	/// Working directory applied before this request.
	pub cwd: &'a std::path::Path,
	/// Managed runtime environment applied per request.
	pub env: &'a std::collections::HashMap<String, String>,
	pub silent: bool,
	pub store_history: bool,
	pub cancellation: tokio_util::sync::CancellationToken,
	/// Streamed plain output (stdout + stderr + rich text).
	pub on_chunk: Option<Box<dyn FnMut(&str) + Send + Sync + 'a>>,
	/// Rich display items in arrival order.
	pub on_display: Option<Box<dyn FnMut(EvalDisplayOutput) + Send + Sync + 'a>>,
}

/// Why an eval call failed before or instead of producing a cell.
#[derive(Debug, thiserror::Error)]
pub enum EvalError {
	#[error("Unknown eval language `{0}`")]
	UnknownLanguage(String),
	#[error("Eval backend unavailable: {0}")]
	Unavailable(String),
	#[error("Eval kernel failed: {0}")]
	Kernel(String),
	#[error("Eval bridge: {0}")]
	Bridge(String),
	#[error("Invalid eval arguments: {0}")]
	InvalidArguments(String),
	#[error("Eval operation aborted: {0}")]
	Aborted(String),
	#[error("Eval I/O: {0}")]
	Io(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn backend_ids_serialize_long_and_accept_both_spellings() {
		assert_eq!(serde_json::to_value(EvalBackendId::of(EvalLanguage::Py)).unwrap(), "python");
		for (wire, language) in [("python", EvalLanguage::Py), ("py", EvalLanguage::Py)] {
			let parsed: EvalBackendId =
				serde_json::from_value(Value::String(wire.to_string())).unwrap();
			assert_eq!(parsed.language(), language);
		}
		assert_eq!(EvalLanguage::parse("py"), Some(EvalLanguage::Py));
		assert_eq!(EvalLanguage::parse("python"), None);
		assert_eq!(EvalLanguage::parse("js"), None);
	}
}
