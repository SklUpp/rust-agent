//! L3 adapters and L4 JNI bridge for `aragent-engine`.
#![cfg_attr(
	test,
	allow(clippy::unwrap_used, clippy::expect_used, reason = "tests assert on known-good fixtures")
)]

pub mod approval;
pub mod artifacts;
pub mod ask;
pub(crate) mod atomic_write;
pub mod bridge;
pub mod config_store;
pub mod embeddings;
pub mod eval_kernel;
pub mod file_search;
pub(crate) mod git;
pub mod hooks;
pub(crate) mod log;
pub mod mcp_adapter;
pub mod mcp_host;
pub mod memory_store;
pub mod paths;
pub mod policy;
pub mod router;
pub mod shell;
pub mod skills;
pub mod store;
pub mod web_fetch;
pub mod web_search;
pub mod workspace;
pub mod workspace_manager;

#[cfg(target_os = "android")]
mod jni;

pub use bridge::Bridge;

/// Shared `io::Error` -> `ApiError` mapping for the shell, store, and
/// workspace adapters (previously three copies differing only in the
/// message prefix: "shell error" / "storage error" / "workspace error").
pub(crate) fn io_error(error: std::io::Error) -> aragent_engine::ApiError {
	aragent_engine::ApiError::internal(format!("io error: {error}"))
}
