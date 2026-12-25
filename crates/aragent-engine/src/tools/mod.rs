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
pub(crate) use ast_edit::{StagedAstEdit, StagedAstEditFile, parse_ast_edit_ops, parse_ast_edit_paths};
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

#[cfg(test)]
mod tests {
	use serde_json::{Value, json};

	use super::default_registry;
	use crate::ports::Tool;

	fn closed(schema: &Value) -> bool {
		schema.get("additionalProperties") == Some(&Value::Bool(false))
	}

	#[test]
	fn all_thirteen_schemas_closed_and_reject_unknown_args() {
		let registry = default_registry();
		let definitions = registry.definitions();
		assert_eq!(definitions.len(), 13, "13 builtin definitions");
		let names: Vec<&str> = definitions.iter().map(|d| d.name.as_str()).collect();
		assert_eq!(
			names,
			[
				"read",
				"write",
				"edit",
				"bash",
				"glob",
				"grep",
				"ast_grep",
				"todo",
				"think",
				"web_search",
				"ask",
				"ast_edit",
				"eval",
			]
		);

		for definition in &definitions {
			assert!(closed(&definition.parameters), "{} schema must be closed", definition.name);
		}

		// Nested object schemas are closed too.
		let ask = registry.by_name("ask").expect("ask tool");
		let ask_schema = ask.schema();
		let question = ask_schema
			.pointer("/properties/questions/items")
			.expect("question schema");
		assert!(closed(question), "ask question schema must be closed");
		let option = ask_schema
			.pointer("/properties/questions/items/properties/options/items")
			.expect("option schema");
		assert!(closed(option), "ask option schema must be closed");

		let ast_edit = registry.by_name("ast_edit").expect("ast_edit tool");
		let ops_item = ast_edit
			.schema()
			.pointer("/properties/ops/items")
			.expect("ops item schema")
			.clone();
		assert!(closed(&ops_item), "ast_edit ops item schema must be closed");

		let todo = registry.by_name("todo").expect("todo tool");
		let list_item = todo
			.schema()
			.pointer("/properties/list/items")
			.expect("list item schema")
			.clone();
		assert!(closed(&list_item), "todo list item schema must be closed");

		// Every tool rejects an unknown top-level key, naming it and
		// the accepted keys, on top of otherwise-valid minimal args.
		let minimal: [(&str, Value); 13] = [
			("read", json!({"path": "a.txt"})),
			("write", json!({"path": "a.txt", "content": "x"})),
			("edit", json!({"path": "a.txt", "old": "a", "new": "b"})),
			("bash", json!({"command": "ls"})),
			("glob", json!({"pattern": "*.rs"})),
			("grep", json!({"pattern": "x"})),
			("ast_grep", json!({"pat": "$A"})),
			("todo", json!({"op": "view"})),
			("think", json!({"thoughts": "t"})),
			("web_search", json!({"query": "q"})),
			(
				"ask",
				json!({"questions": [{"id": "q1", "question": "?", "options": [{"label": "Yes"}]}]}),
			),
			("ast_edit", json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["a.txt"]})),
			("eval", json!({"language": "py", "code": "print(1)"})),
		];
		for (name, valid) in minimal {
			let tool = registry.by_name(name).expect("tool");
			assert!(tool.validate(&valid, 1_000_000).is_ok(), "{name} minimal args must validate");
			let mut args = valid.as_object().expect("object").clone();
			args.insert("__bogus__".to_string(), json!(1));
			let error = tool
				.validate(&Value::Object(args), 1_000_000)
				.expect_err("unknown key must fail");
			assert!(error.message.contains("__bogus__"), "{name} error: {}", error.message);
			let schema = tool.schema();
			for key in schema["properties"].as_object().expect("properties").keys() {
				assert!(
					error.message.contains(key.as_str()),
					"{name} error must list accepted key {key}: {}",
					error.message
				);
			}
		}
	}
}
