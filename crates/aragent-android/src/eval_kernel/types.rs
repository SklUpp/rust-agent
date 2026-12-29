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
	pub fn token(self) -> &'static str {
		"py"
	}

	pub fn display_name(self) -> &'static str {
		"Python"
	}
}

/// Status event emitted by a prelude helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalStatusEvent {
	pub op:     String,
	#[serde(flatten)]
	pub fields: Map<String, Value>,
}

impl EvalStatusEvent {
	/// Build from the `application/x-omp-status` bundle value.
	pub fn from_bundle(value: &Value) -> Option<Self> {
		let object = value.as_object()?;
		let op = object.get("op")?.as_str()?.to_string();
		let mut fields = object.clone();
		fields.remove("op");
		Some(Self { op, fields })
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
	pub kind:            String,
	#[serde(default)]
	pub id:              Option<String>,
	#[serde(default)]
	pub data:            Option<String>,
	#[serde(default)]
	pub bundle:          Option<Map<String, Value>>,
	#[serde(default)]
	pub ename:           Option<String>,
	#[serde(default)]
	pub evalue:          Option<String>,
	#[serde(default)]
	pub traceback:       Option<Vec<String>>,
	#[serde(default)]
	pub status:          Option<String>,
	#[serde(default)]
	pub execution_count: Option<i64>,
	#[serde(default)]
	pub cancelled:       Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelStatus {
	Ok,
	Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelError {
	pub name:      String,
	pub value:     String,
	pub traceback: Vec<String>,
}

/// One settled kernel execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelExecuteResult {
	pub status:        KernelStatus,
	pub error:         Option<KernelError>,
	pub cancelled:     bool,
	pub timed_out:     bool,
	pub kernel_killed: bool,
	/// At least one protocol frame exceeded `MAX_FRAME_BYTES` and was
	/// dropped by the reader (Wave 0 G1); the drop is also surfaced as
	/// an on_chunk note so the cell output is never silently shorter.
	pub truncated:     bool,
}

/// Callbacks for a single execution.
pub struct KernelExecuteOptions<'a> {
	/// Caller-chosen id; frames carry it back for routing.
	pub run_id:        String,
	/// Working directory applied before this request.
	pub cwd:           &'a std::path::Path,
	/// Managed runtime environment applied per request.
	pub env:           &'a std::collections::HashMap<String, String>,
	pub silent:        bool,
	pub store_history: bool,
	pub cancellation:  tokio_util::sync::CancellationToken,
	/// Streamed plain output (stdout + stderr + rich text).
	pub on_chunk:      Option<Box<dyn FnMut(&str) + Send + Sync + 'a>>,
	/// Rich display items in arrival order.
	pub on_display:    Option<Box<dyn FnMut(EvalDisplayOutput) + Send + Sync + 'a>>,
}

/// Why an eval call failed before or instead of producing a cell.
#[derive(Debug, thiserror::Error)]
pub enum EvalError {
	#[error("Eval kernel failed: {0}")]
	Kernel(String),
	#[error("Invalid eval arguments: {0}")]
	InvalidArguments(String),
	#[error("Eval I/O: {0}")]
	Io(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn language_token_display_and_wire_spelling() {
		assert_eq!(EvalLanguage::Py.token(), "py");
		assert_eq!(EvalLanguage::Py.display_name(), "Python");
		assert_eq!(serde_json::to_value(EvalLanguage::Py).unwrap(), "py");
		let parsed: EvalLanguage = serde_json::from_value(Value::String("py".to_string())).unwrap();
		assert_eq!(parsed, EvalLanguage::Py);
	}
}
