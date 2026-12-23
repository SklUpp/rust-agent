//! Migrated read-only tools (Phase 2a): `read`/`glob`/`grep`/`ast_grep`
//! as [`crate::ports::Tool`] impls over the workspace/file-search ports.
//! Unmigrated tools stay on the engine's sequential paths until 2b.

mod ast_grep;
mod glob;
mod grep;
mod read;

pub use ast_grep::AstGrepTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use read::ReadTool;

use std::sync::{Arc, LazyLock};

use crate::ports::ToolRegistry;

/// The migrated-tool registry, in definition order.
pub fn default_registry() -> ToolRegistry {
	ToolRegistry::new(vec![
		Arc::new(ReadTool),
		Arc::new(GlobTool),
		Arc::new(GrepTool),
		Arc::new(AstGrepTool),
	])
}

/// Process-wide shared registry (the migrated tools are stateless; all
/// per-call state arrives via `ToolContext`).
pub fn shared_registry() -> &'static ToolRegistry {
	static REGISTRY: LazyLock<ToolRegistry> = LazyLock::new(default_registry);
	&REGISTRY
}
