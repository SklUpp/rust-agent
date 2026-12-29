//! One-pass declaration-signature outline over a parsed tree-sitter tree.

use std::path::Path;

use crate::{
	language::SupportLang,
	parse_cache::parse_cached,
	summary::{node_content_end_line, node_start_line},
};

/// Render declaration signatures with their source line ranges
/// (`[lines start-end] signature`, one per line with a trailing newline).
///
/// Returns `None` when the path language is unknown/unavailable, the source
/// is empty, parsing failed or produced a syntax tree with errors, or no
/// declaration nodes were found; callers fall back to text scanning.
#[must_use]
pub fn outline_code(code: &str, path: &str) -> Option<String> {
	if code.is_empty() {
		return None;
	}
	let language = SupportLang::from_path(Path::new(path))?;
	let tree = parse_cached(code, language).ok()??;
	let root = tree.root_node();
	if root.has_error() {
		return None;
	}
	let lines: Vec<&str> = code.lines().collect();
	let mut entries: Vec<String> = Vec::new();
	let mut stack = vec![root];
	while let Some(node) = stack.pop() {
		if is_declaration_node(language, node.kind()) {
			let start = node_start_line(node) as usize;
			let end = node_content_end_line(node) as usize;
			// Decorated declarations start their AST node on the
			// annotation row; skip annotation lines so the signature
			// and range begin at the declaration line itself.
			let mut sig = start;
			while lines.get(sig - 1).is_some_and(|l| {
				let t = l.trim();
				t.starts_with('@') || t.starts_with("#[")
			}) {
				sig += 1;
			}
			if let Some(signature) = signature_at(&lines, sig.saturating_sub(1)) {
				entries.push(format!("[lines {sig}-{end}] {signature}"));
			}
		}
		let mut cursor = node.walk();
		let first_child = stack.len();
		stack.extend(node.named_children(&mut cursor));
		stack[first_child..].reverse();
	}
	if entries.is_empty() {
		return None;
	}
	let mut out = entries.join("\n");
	out.push('\n');
	Some(out)
}

fn signature_at(lines: &[&str], start: usize) -> Option<String> {
	let first = *lines.get(start)?;
	let mut signature = first.trim().to_owned();
	if signature.is_empty() {
		return None;
	}
	let mut next = start + 1;
	while signature_continues(&signature) && next < lines.len() {
		let continuation = lines[next].trim();
		if continuation.is_empty() {
			break;
		}
		signature.push(' ');
		signature.push_str(continuation);
		next += 1;
	}
	Some(signature)
}

fn signature_continues(signature: &str) -> bool {
	let trimmed = signature.trim_end();
	trimmed.ends_with('(') || trimmed.ends_with(',') || trimmed.ends_with("->")
}

fn is_declaration_node(language: SupportLang, kind: &str) -> bool {
	use SupportLang::*;
	match language {
		Rust => matches!(
			kind,
			"function_item"
				| "function_signature_item"
				| "struct_item"
				| "enum_item"
				| "union_item"
				| "trait_item"
				| "impl_item"
				| "type_item"
				| "associated_type"
				| "mod_item"
				| "macro_definition"
		),
		Kotlin => matches!(
			kind,
			"class_declaration" | "object_declaration" | "companion_object" | "function_declaration"
		),
		Go => matches!(kind, "function_declaration" | "method_declaration" | "type_spec"),
		Python => matches!(kind, "function_definition" | "class_definition"),
		TypeScript | Tsx => matches!(
			kind,
			"function_declaration"
				| "generator_function_declaration"
				| "function_signature"
				| "method_definition"
				| "method_signature"
				| "abstract_method_signature"
				| "class_declaration"
				| "abstract_class_declaration"
				| "interface_declaration"
				| "type_alias_declaration"
				| "enum_declaration"
				| "module"
				| "internal_module"
				| "namespace_declaration"
		),
		JavaScript => matches!(
			kind,
			"function_declaration"
				| "generator_function_declaration"
				| "method_definition"
				| "class_declaration"
		),
		Java => matches!(
			kind,
			"class_declaration"
				| "interface_declaration"
				| "annotation_type_declaration"
				| "enum_declaration"
				| "record_declaration"
				| "method_declaration"
				| "constructor_declaration"
				| "compact_constructor_declaration"
		),
		C => matches!(
			kind,
			"function_definition" | "struct_specifier" | "union_specifier" | "enum_specifier"
		),
		Cpp => matches!(
			kind,
			"function_definition"
				| "class_specifier"
				| "struct_specifier"
				| "union_specifier"
				| "enum_specifier"
				| "namespace_definition"
				| "alias_declaration"
				| "concept_definition"
		),
		CSharp => matches!(
			kind,
			"class_declaration"
				| "interface_declaration"
				| "struct_declaration"
				| "enum_declaration"
				| "record_declaration"
				| "namespace_declaration"
				| "file_scoped_namespace_declaration"
				| "method_declaration"
				| "constructor_declaration"
		),
		Ruby => matches!(kind, "class" | "module" | "method" | "singleton_method"),
		Php => matches!(
			kind,
			"class_declaration"
				| "interface_declaration"
				| "trait_declaration"
				| "enum_declaration"
				| "function_definition"
				| "method_declaration"
				| "namespace_definition"
		),
		Swift => matches!(
			kind,
			"class_declaration"
				| "function_declaration"
				| "init_declaration"
				| "protocol_declaration"
				| "protocol_function_declaration"
		),
		Scala => matches!(
			kind,
			"class_definition"
				| "object_definition"
				| "trait_definition"
				| "enum_definition"
				| "function_definition"
				| "type_definition"
		),
		Lua => kind == "function_declaration",
		Bash => kind == "function_definition",
		Zig => kind == "function_declaration",
		Dart => matches!(
			kind,
			"class_declaration"
				| "mixin_declaration"
				| "extension_declaration"
				| "extension_type_declaration"
				| "enum_declaration"
				| "function_declaration"
				| "method_declaration"
				| "constructor_signature"
		),
		Solidity => matches!(
			kind,
			"contract_declaration"
				| "library_declaration"
				| "interface_declaration"
				| "struct_declaration"
				| "enum_declaration"
				| "function_definition"
				| "modifier_definition"
				| "event_definition"
				| "error_declaration"
				| "user_defined_type_definition"
		),
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn commented_declarations_are_not_listed() {
		let code = "// fn fake() {}\nfn real() {\n    let x = 1;\n    let y = 2;\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(outline.contains("[lines 2-5] fn real() {"), "{outline}");
		assert!(!outline.contains("fake"), "{outline}");
	}

	#[test]
	fn multiline_signatures_join_continuation_lines() {
		let code = "fn spaced(\n    a: u32,\n    b: u32,\n) -> u32 {\n    a + b\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(outline.contains("[lines 1-6] fn spaced( a: u32, b: u32, ) -> u32 {"), "{outline}");
		assert!(!outline.contains("a + b"), "body stays out of outline: {outline}");
	}

	#[test]
	fn unsupported_path_and_unparsed_source_return_none() {
		assert_eq!(outline_code("just prose\n", "notes.txt"), None);
		assert_eq!(outline_code("fn broken( {}\n", "lib.rs"), None);
		assert_eq!(outline_code("", "lib.rs"), None);
	}
}
