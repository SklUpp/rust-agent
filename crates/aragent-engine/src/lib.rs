//! Minimal, portable core for the `aragent-engine` vertical slice.
//!
//! This crate contains only domain types, ports, the session actor/engine and
//! the JSON protocol types. It does not know Android, JNI, HTTP, SQLite or the
//! legacy `aragent`/`pi-agent` crates.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, reason = "tests assert on known-good fixtures"))]

pub mod args;
pub mod compaction;
pub mod context_build;
pub mod diff;
pub mod domain;
pub mod engine;
pub mod policy;
pub mod ports;
pub mod protocol;
pub mod todo;
pub mod tools;
pub mod turn_loop;

pub use domain::*;
pub use engine::{AppHost, EngineConfig};
pub use policy::{PolicyAction, PolicyConfig, ToolPolicy};
pub use ports::*;
