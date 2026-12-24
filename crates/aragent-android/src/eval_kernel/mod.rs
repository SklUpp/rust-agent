//! Extracted Python-only eval kernel.
//!
//! Copied (and trimmed to the single Python backend) from
//! `crates/pi-agent/src/eval` so the Android host can run persistent
//! kernel cells without depending on the legacy `pi-agent` crate:
//! [`kernel`] owns the NDJSON subprocess protocol, [`session`] retains
//! kernels per session/cwd, [`port`] adapts both to the engine's
//! `EvalKernelPort`. The pi-agent bridge/host/probe/runtime/tool layers
//! are not copied: cells run without the `tool.*` host bridge (the
//! runner raises a clear error if a cell tries to use it), and
//! interpreter resolution reuses the stage-1 `resolved_python3`.

pub mod env;
pub mod kernel;
pub mod languages;
pub mod output;
pub mod port;
pub mod session;
pub mod types;
pub mod util;

pub use port::{AndroidEvalKernel, eval_session_enabled};
