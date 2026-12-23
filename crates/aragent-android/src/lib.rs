//! L3 adapters and L4 JNI bridge for `aragent-engine`.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, reason = "tests assert on known-good fixtures"))]

pub mod approval;
pub mod ask;
pub mod bridge;
pub mod file_search;
pub mod policy;
pub mod router;
pub mod shell;
pub mod store;
pub mod web_search;
pub mod workspace;

#[cfg(target_os = "android")]
mod jni;

pub use bridge::Bridge;
