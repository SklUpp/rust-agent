//! Migrated tools (Phases 2a/2b): all 13 builtin tools as
//! [`crate::ports::Tool`] impls over the port traits. Per-call state
//! (todo phases, staged ast_edit previews) arrives via the shared
//! `Arc<Mutex<…>>` handles on `ToolContext`.
mod ask;
mod ast_edit;
mod ast_grep;
mod bash;
mod edit;
mod eval;
mod glob;
mod grep;
mod read;
mod think;
mod todo;
mod web_search;
mod write;

pub use ask::AskTool;
pub use ast_edit::AstEditTool;
pub use ast_grep::AstGrepTool;
pub use bash::BashTool;
pub use edit::EditTool;
pub use eval::EvalTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use read::ReadTool;
pub use think::ThinkTool;
pub use todo::TodoTool;
pub use web_search::WebSearchTool;
pub use write::WriteTool;

pub(crate) use ask::{format_ask_answers, parse_ask_questions};
pub(crate) use ast_edit::{parse_ast_edit_ops, parse_ast_edit_paths};
pub(crate) use todo::execute_todo_with_state;

use std::sync::{Arc, LazyLock};

use crate::ports::ToolRegistry;

/// The migrated-tool registry, in definition order.
pub fn default_registry() -> ToolRegistry {
	ToolRegistry::new(vec![
		Arc::new(ReadTool),
		Arc::new(WriteTool),
		Arc::new(EditTool),
		Arc::new(BashTool),
		Arc::new(GlobTool),
		Arc::new(GrepTool),
		Arc::new(AstGrepTool),
		Arc::new(TodoTool),
		Arc::new(ThinkTool),
		Arc::new(WebSearchTool),
		Arc::new(AskTool),
		Arc::new(AstEditTool),
		Arc::new(EvalTool),
	])
}

/// Process-wide shared registry (the migrated tools are stateless; all
/// per-call state arrives via `ToolContext`).
pub fn shared_registry() -> &'static ToolRegistry {
	static REGISTRY: LazyLock<ToolRegistry> = LazyLock::new(default_registry);
	&REGISTRY
}
