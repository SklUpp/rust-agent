//! Opt-in output minimizer for `Shell::run` / `execute_shell`.
//!
//! Compresses a shell command's stdout/stderr before it reaches the JS
//! caller.
//!
//! The engine is inert unless a [`MinimizerConfig`] explicitly opts in.
//!
//! The heavy filter engine (`detect`/`filters`/`plan`/`pipeline`/`engine`)
//! is behind the `minimizer` cargo feature (enabled by `default`). Without
//! the feature those modules are replaced by minimal stubs: `mode_for`
//! always returns `None`, `apply` passes output through, and the pipeline
//! registry parses to empty — so `config`, the output types, and
//! `primitives` (used by `pi-agent` for ANSI stripping) keep compiling and
//! behaving as a disabled minimizer, while slim builds (Android `.so`)
//! do not link the filter tree at all.

pub mod config;
/// Shared text transforms. Compiled in every configuration because
/// `pi-agent` uses `primitives::strip_ansi` outside the minimizer; unused
/// helpers are not referenced by feature-off builds.
pub mod primitives;

#[cfg(feature = "minimizer")]
pub mod detect;
#[cfg(feature = "minimizer")]
pub mod engine;
#[cfg(feature = "minimizer")]
pub mod filters;
#[cfg(feature = "minimizer")]
pub mod pipeline;
#[cfg(feature = "minimizer")]
pub mod plan;

/// Stub pipeline registry for feature-off builds: user settings files parse
/// to no pipelines, exactly like a settings file with no `filters` table.
#[cfg(not(feature = "minimizer"))]
pub mod pipeline {
	/// See the real `pipeline::PipelineRegistry` (feature builds).
	#[derive(Debug, Default)]
	pub struct PipelineRegistry {
		pub pipelines: Vec<()>,
		pub tests:     Vec<(String, Vec<()>)>,
	}

	/// `(pipelines, tests)` pair returned by [`parse_file`].
	pub type ParsedPipelineFile = (Vec<()>, Vec<(String, Vec<()>)>);

	/// Schema version accepted by `config::SettingsFile` merging.
	pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

	/// Always parses to no pipelines in feature-off builds.
	pub fn parse_file(_contents: &str, _source_label: &str) -> Result<ParsedPipelineFile, String> {
		Ok((Vec::new(), Vec::new()))
	}
}

/// Stub command-shape analysis for feature-off builds: every command is
/// `Unsupported`, so callers fall back to the single-command path.
#[cfg(not(feature = "minimizer"))]
pub mod plan {
	/// One segment of a safe `&&`/`;` chain (see the real `plan` module).
	#[derive(Debug, Clone, PartialEq, Eq)]
	pub struct ChainSegment {
		pub command:                   String,
		pub program:                   String,
		pub run_if_previous_succeeded: bool,
		pub suppress_errexit:          bool,
	}

	/// Outcome of analyzing a raw command string (see the real `plan`).
	#[derive(Debug, Clone, PartialEq, Eq)]
	pub enum CommandPlan {
		Single { program: String },
		Piped,
		Chain { segments: Vec<ChainSegment> },
		Compound,
		Unsupported,
	}

	#[must_use]
	pub fn analyze(_command: &str) -> CommandPlan {
		CommandPlan::Unsupported
	}
}

/// Stub engine for feature-off builds: minimization is always disabled,
/// regardless of the supplied [`MinimizerConfig`](super::MinimizerConfig).
#[cfg(not(feature = "minimizer"))]
pub mod engine {
	use super::{MinimizerConfig, MinimizerOutput};

	/// Minimization strategy for a shell command (see the real `engine`).
	#[derive(Clone, Copy, Debug, PartialEq, Eq)]
	pub enum MinimizerMode {
		None,
		WholeCommand,
		SegmentedChain,
	}

	/// Mirrors `engine::MIN_MINIMIZE_CHARS` in feature builds (keep in sync):
	/// smaller captures are never minimized.
	pub const MIN_MINIMIZE_CHARS: usize = 1_000;

	#[must_use]
	pub fn mode_for(_command: &str, _config: &MinimizerConfig) -> MinimizerMode {
		MinimizerMode::None
	}

	#[must_use]
	pub fn should_minimize(_command: &str, _config: &MinimizerConfig) -> bool {
		false
	}

	#[must_use]
	pub fn apply(
		_command: &str,
		captured: &str,
		_exit_code: i32,
		_config: &MinimizerConfig,
	) -> MinimizerOutput {
		MinimizerOutput::passthrough(captured).labeled("disabled")
	}
}

use std::borrow::Cow;

pub use config::{MinimizerConfig, MinimizerOptions};

/// Per-invocation context passed to every filter.
#[derive(Debug, Clone)]
pub struct MinimizerCtx<'a> {
	/// Resolved program name (lowercased, e.g. `"git"`).
	pub program:    &'a str,
	/// Detected subcommand (lowercased, e.g. `"status"`), if any.
	pub subcommand: Option<&'a str>,
	/// Raw command string as the caller supplied it.
	pub command:    &'a str,
	/// Effective configuration.
	pub config:     &'a MinimizerConfig,
}

/// Output produced by a filter.
#[derive(Debug, Clone)]
pub struct MinimizerOutput {
	/// Rewritten output.
	pub text:          String,
	/// Whether the filter modified the input at all.
	pub changed:       bool,
	/// Byte length of the captured buffer before minimization.
	pub input_bytes:   usize,
	/// Byte length of `text` after minimization.
	pub output_bytes:  usize,
	/// Label for the dispatch path that produced this output (e.g. `"git"`,
	/// `"pipeline:gradle"`, or `"passthrough"`). For non-rewrite misses, this
	/// carries the reason label (e.g. `"compound"`, `"piped"`, `"parse-error"`,
	/// `"too-short"`, `"too-large"`, `"disabled"`, `"unknown"`, `"unsupported"`,
	/// `"pipeline-noop"`).
	pub filter:        &'static str,
	/// Original (un-minimized) capture, surfaced only when the filter
	/// actually rewrote the output. The caller (JS session layer) is expected
	/// to persist this via its session-scoped `ArtifactManager` and splice an
	/// `artifact://<id>` reference into [`text`](Self::text) before
	/// presenting it to the agent. The minimizer itself does not hold onto
	/// the original past this struct.
	pub original_text: Option<String>,
}

impl MinimizerOutput {
	/// Pass-through constructor — the filter emits the original text unchanged.
	pub fn passthrough<'a>(text: impl Into<Cow<'a, str>>) -> Self {
		let text = text.into().into_owned();
		let bytes = text.len();
		Self {
			text,
			changed: false,
			input_bytes: bytes,
			output_bytes: bytes,
			filter: "passthrough",
			original_text: None,
		}
	}

	/// Transformed output. Caller-supplied `input_bytes` lets the savings
	/// metric compare pre- and post-filter sizes.
	#[must_use]
	pub const fn transformed(text: String, input_bytes: usize) -> Self {
		let output_bytes = text.len();
		Self { text, changed: true, input_bytes, output_bytes, filter: "", original_text: None }
	}

	/// Attach a `filter` label (e.g. `"git"`, `"pipeline:gradle"`) to an
	/// output for telemetry, including non-rewrite miss reasons.
	#[must_use]
	pub const fn labeled(mut self, filter: &'static str) -> Self {
		self.filter = filter;
		self
	}

	/// Record the original capture buffer on this output so the caller can
	/// persist it as a session artifact and surface an `artifact://<id>`
	/// reference in [`text`](Self::text). No-op on passthrough outputs.
	#[must_use]
	pub fn with_original(mut self, original: impl Into<String>) -> Self {
		if self.changed {
			self.original_text = Some(original.into());
		}
		self
	}

	/// Replace the transformed text while keeping minimization telemetry
	/// coherent.
	#[must_use]
	pub fn with_text(mut self, text: String) -> Self {
		self.output_bytes = text.len();
		self.text = text;
		self
	}

	/// Byte count saved by this filter (0 for passthrough).
	#[must_use]
	pub const fn bytes_saved(&self) -> usize {
		self.input_bytes.saturating_sub(self.output_bytes)
	}
}

/// Aggregate output for a segmented chain.
#[allow(
	clippy::missing_const_for_fn,
	reason = "kept non-const because this constructs owned output used only at runtime"
)]
pub(crate) fn chain_output(
	text: String,
	original_text: String,
	input_bytes: usize,
	changed: bool,
) -> MinimizerOutput {
	let filter = if changed { "chain" } else { "chain-noop" };
	let output_bytes = text.len();
	MinimizerOutput {
		text,
		changed,
		input_bytes,
		output_bytes,
		filter,
		original_text: Some(original_text),
	}
}
/// Apply the configured filter pipeline to a captured buffer.
/// Returns the original text unchanged when minimization is disabled, no
/// filter matches, or a filter panics.
#[must_use]
pub fn apply(
	command: &str,
	captured: &str,
	exit_code: i32,
	config: &MinimizerConfig,
) -> MinimizerOutput {
	engine::apply(command, captured, exit_code, config)
}
