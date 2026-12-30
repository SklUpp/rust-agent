//! One-pass declaration-signature outline over a parsed tree-sitter tree.

use std::{collections::HashMap, path::Path};

use crate::{
	language::SupportLang,
	map::{MapOptions, map_code},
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
	// `map_code` extracts declaration names with language-specific rules
	// (C declarators, Kotlin wrapper signatures, ...). Use them to keep the
	// signature anchored on the declaration's real name while outline ranges
	// stay derived exclusively from this tree walk. Missing entries fall back
	// to line-only signature scanning.
	let mapped = map_code(MapOptions {
		code:        code.to_string(),
		lang:        Some(language.canonical_name().to_string()),
		path:        Some(path.to_string()),
		max_symbols: None,
	})
	.ok()
	.filter(|result| result.parsed);
	let mut names_by_line: HashMap<u32, Vec<&str>> = HashMap::new();
	if let Some(result) = &mapped {
		for symbol in &result.symbols {
			names_by_line
				.entry(symbol.line)
				.or_default()
				.push(symbol.name.as_str());
		}
	}
	let mut entries: Vec<String> = Vec::new();
	let mut stack = vec![root];
	while let Some(node) = stack.pop() {
		if is_declaration_node(language, node.kind()) {
			let start = node_start_line(node) as usize;
			let end = node_content_end_line(node) as usize;
			// Decorated declarations start their AST node on the
			// annotation row; skip annotation lines so the signature
			// and range begin at the declaration line itself.
			let sig = skip_annotation_lines(&lines, start);
			let first_line = lines.get(sig - 1).copied().unwrap_or_default();
			let mapped_name = mapped_name_at(&names_by_line, start as u32, sig as u32, first_line);
			if let Some(signature) = signature_at(&lines, sig.saturating_sub(1), mapped_name) {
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

/// Advance past annotation lines starting at the 1-based `sig`, tracking
/// bracket depth so multi-line attributes (`#[derive(\n…)]`, Kotlin
/// `@Annotation(\n…)`) are skipped whole instead of stopping mid-attribute
/// at the first continuation line. Brackets inside double-quoted/backtick
/// strings and `//` comments are ignored (quote state carries across
/// lines), mirroring `delimiter_depth`; raw strings and char literals
/// remain a documented line-heuristic limit.
fn skip_annotation_lines(lines: &[&str], mut sig: usize) -> usize {
	let mut depth: i32 = 0;
	let mut quote: Option<u8> = None;
	let mut escaped = false;
	while let Some(line) = lines.get(sig - 1) {
		let t = line.trim();
		let starts_attr = t.starts_with('@') || t.starts_with("#[");
		if depth == 0 && quote.is_none() && !starts_attr {
			break;
		}
		let bytes = t.as_bytes();
		let mut i = 0;
		while i < bytes.len() {
			let byte = bytes[i];
			if let Some(open) = quote {
				if escaped {
					escaped = false;
				} else if byte == b'\\' {
					escaped = true;
				} else if byte == open {
					quote = None;
				}
				i += 1;
				continue;
			}
			match byte {
				b'"' | b'`' => quote = Some(byte),
				b'/' if bytes.get(i + 1) == Some(&b'/') => break,
				b'[' | b'(' => depth += 1,
				b']' | b')' => depth = (depth - 1).max(0),
				_ => {},
			}
			i += 1;
		}
		sig += 1;
	}
	sig
}

fn mapped_name_at<'a>(
	names_by_line: &HashMap<u32, Vec<&'a str>>,
	start: u32,
	sig: u32,
	first_line: &str,
) -> Option<&'a str> {
	for line in [start, sig] {
		let Some(candidates) = names_by_line.get(&line) else {
			continue;
		};
		if let Some(name) = candidates.iter().find(|name| first_line.contains(*name)) {
			return Some(*name);
		}
		if let Some(name) = candidates.first() {
			return Some(*name);
		}
	}
	None
}

fn signature_at(lines: &[&str], start: usize, mapped_name: Option<&str>) -> Option<String> {
	let first = *lines.get(start)?;
	let mut signature = first.trim().to_owned();
	if signature.is_empty() {
		return None;
	}
	// Keep the pre-map line-continuation behavior when map_code has no entry.
	let Some(expected_name) = mapped_name else {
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
		return Some(signature);
	};
	let mut next = start + 1;
	let mut in_where = contains_where_keyword(&signature);
	let mut name_pending = !signature_contains_name(&signature, expected_name);
	while next < lines.len() && !header_terminated(&signature, in_where) {
		let continuation = lines[next].trim();
		if continuation.is_empty() {
			break;
		}
		let continues = signature_continues_enriched(&signature)
			|| delimiter_depth(&signature) > 0
			|| in_where
			|| starts_with_where(continuation)
			|| starts_with_continuation_token(continuation)
			|| name_pending;
		if !continues {
			break;
		}
		signature.push(' ');
		signature.push_str(continuation);
		next += 1;
		if contains_where_keyword(continuation) || ends_with_where_keyword(&signature) {
			in_where = true;
		}
		if name_pending && signature_contains_name(&signature, expected_name) {
			name_pending = false;
		}
	}
	Some(signature)
}

fn signature_continues(signature: &str) -> bool {
	let trimmed = signature.trim_end();
	trimmed.ends_with('(') || trimmed.ends_with(',') || trimmed.ends_with("->")
}

fn signature_continues_enriched(signature: &str) -> bool {
	let trimmed = signature.trim_end();
	signature_continues(trimmed)
		|| trimmed.ends_with('<')
		|| trimmed.ends_with('+')
		|| ends_with_where_keyword(trimmed)
}

fn signature_contains_name(signature: &str, name: &str) -> bool {
	let name = name.trim();
	!name.is_empty() && signature.contains(name)
}

fn header_terminated(signature: &str, in_where: bool) -> bool {
	let trimmed = signature.trim_end();
	trimmed.ends_with('{')
		|| trimmed.ends_with(';')
		|| (!in_where && delimiter_depth(trimmed) == 0 && trimmed.ends_with(':'))
}

fn starts_with_where(text: &str) -> bool {
	text.strip_prefix("where").is_some_and(|rest| {
		rest.is_empty() || rest.starts_with(|ch: char| ch.is_whitespace() || ch == '{' || ch == '<')
	})
}

fn ends_with_where_keyword(text: &str) -> bool {
	text
		.rsplit(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
		.next()
		.is_some_and(|word| word == "where")
}

fn contains_where_keyword(text: &str) -> bool {
	text
		.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
		.any(|word| word == "where")
}

fn starts_with_continuation_token(text: &str) -> bool {
	text.starts_with('{')
		|| text.starts_with("->")
		|| text.starts_with(')')
		|| text.starts_with(']')
		|| text.starts_with('>')
		|| text.starts_with(',')
}

/// Count unmatched `(` and `[` delimiters in a signature header, ignoring
/// double-quoted and backtick string literals.
fn delimiter_depth(text: &str) -> i32 {
	let mut depth = 0i32;
	let mut quote: Option<u8> = None;
	let mut escaped = false;
	for byte in text.bytes() {
		if let Some(open) = quote {
			if escaped {
				escaped = false;
			} else if byte == b'\\' {
				escaped = true;
			} else if byte == open {
				quote = None;
			}
			continue;
		}
		match byte {
			b'"' | b'`' => quote = Some(byte),
			b'(' | b'[' => depth += 1,
			b')' | b']' => depth = (depth - 1).max(0),
			_ => {},
		}
	}
	depth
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
	fn generic_fn_where_clause_keeps_name_and_exact_range() {
		let code =
			"pub fn collect<T, U>(\n    items: Vec<T>,\n) -> Vec<U>\nwhere\n    T: Clone,\n    U: \
			 Default,\n{\n    let _ = items;\n    Vec::new()\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(
			outline.contains(
				"[lines 1-10] pub fn collect<T, U>( items: Vec<T>, ) -> Vec<U> where T: Clone, U: \
				 Default, {"
			),
			"{outline}"
		);
		assert!(!outline.contains("Vec::new()"), "body stays out of outline: {outline}");
	}

	#[test]
	fn multiline_params_and_generics_keep_exact_range() {
		let code = "pub fn merge<\n    T: Clone,\n    U,\n>(\n    left: T,\n    right: U,\n) -> (T, \
		            U) {\n    (left, right)\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(
			outline
				.contains("[lines 1-9] pub fn merge< T: Clone, U, >( left: T, right: U, ) -> (T, U) {"),
			"{outline}"
		);
		assert!(!outline.contains("(left, right)"), "body stays out of outline: {outline}");
	}

	#[test]
	fn map_code_name_extracted_from_c_declarator_wraps_signature() {
		let code = "int\ncompute(int x) {\n    return x + 1;\n}\n";
		let outline = outline_code(code, "calc.c").expect("outline");
		assert!(outline.contains("[lines 1-4] int compute(int x) {"), "{outline}");
	}

	#[test]
	fn multiline_attribute_is_skipped_before_signature() {
		let code =
			"#[derive(\n    Debug,\n    Clone,\n)]\npub fn decorated(x: u32) -> u32 {\n    x\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(outline.contains("[lines 5-7] pub fn decorated(x: u32) -> u32 {"), "{outline}");
		assert!(!outline.contains("Debug"), "attribute body stays out: {outline}");
	}

	#[test]
	fn bracket_inside_attribute_string_does_not_swallow_declaration() {
		let code = "#[doc = \"opening (\"]\npub fn after_string(x: u32) -> u32 {\n    x\n}\n";
		let outline = outline_code(code, "lib.rs").expect("outline");
		assert!(outline.contains("[lines 2-4] pub fn after_string(x: u32) -> u32 {"), "{outline}");
	}

	#[test]
	fn unsupported_path_and_unparsed_source_return_none() {
		assert_eq!(outline_code("just prose\n", "notes.txt"), None);
		assert_eq!(outline_code("fn broken( {}\n", "lib.rs"), None);
		assert_eq!(outline_code("", "lib.rs"), None);
	}
}
