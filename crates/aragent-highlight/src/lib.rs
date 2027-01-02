//! JNI surface for `dev.aragent.core.ui.SyntaxNative`
//! (`libaragent_highlight.so`).
//!
//! Stateless by design: no Bridge/runtime init, no cached state across
//! calls beyond pi-ast's own query cache. Every failure (unknown alias,
//! unavailable grammar, invalid argument, panic) yields an empty string so
//! the Kotlin side silently keeps its legacy scanner.

use std::path::Path;

use pi_ast::{
	SupportLang,
	highlight::{HighlightKind, highlight},
};

/// Wire kind ids; Kotlin maps them explicitly onto `SyntaxTokenKind`.
const KIND_KEYWORD: u8 = 0;
const KIND_STRING: u8 = 1;
const KIND_COMMENT: u8 = 2;
const KIND_NUMBER: u8 = 3;

fn kind_id(kind: HighlightKind) -> u8 {
	match kind {
		HighlightKind::Keyword => KIND_KEYWORD,
		HighlightKind::String => KIND_STRING,
		HighlightKind::Comment => KIND_COMMENT,
		HighlightKind::Number => KIND_NUMBER,
	}
}

fn resolve_language(alias: &str) -> Option<SupportLang> {
	SupportLang::from_alias(alias).or_else(|| SupportLang::from_path(Path::new(alias)))
}

/// Compact JSON `[[startByte,endByte,kindInt],...]`, or empty on any failure.
#[must_use]
pub fn highlight_json(code: &str, alias: &str) -> String {
	let Some(language) = resolve_language(alias) else {
		return String::new();
	};
	let Some(spans) = highlight(language, code) else {
		return String::new();
	};
	let wire: Vec<(u32, u32, u8)> = spans
		.into_iter()
		.map(|(start, end, kind)| (start, end, kind_id(kind)))
		.collect();
	serde_json::to_string(&wire).unwrap_or_default()
}

fn guarded(code: &str, alias: &str) -> String {
	match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| highlight_json(code, alias))) {
		Ok(text) => text,
		Err(_) => String::new(),
	}
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aragent_core_ui_SyntaxNative_nativeHighlight<'local>(
	mut env: jni::EnvUnowned<'local>,
	_this: jni::objects::JObject<'local>,
	code: jni::objects::JString<'local>,
	alias: jni::objects::JString<'local>,
) -> jni::objects::JString<'local> {
	use jni::{Env, errors::ThrowRuntimeExAndDefault};

	env.with_env(|env: &mut Env<'_>| -> jni::errors::Result<jni::objects::JString<'local>> {
		let code_text = code.try_to_string(env).unwrap_or_default();
		let alias_text = alias.try_to_string(env).unwrap_or_default();
		let text = if code_text.is_empty() || alias_text.is_empty() {
			String::new()
		} else {
			guarded(&code_text, &alias_text)
		};
		env.new_string(text)
	})
	.resolve::<ThrowRuntimeExAndDefault>()
}

#[cfg(test)]
mod tests {
	#![allow(clippy::unwrap_used, reason = "tests assert on known-good fixtures")]

	use pi_ast::SupportLang;

	use super::*;

	#[test]
	fn resolves_aliases_and_paths() {
		assert_eq!(resolve_language("kotlin"), Some(SupportLang::Kotlin));
		assert_eq!(resolve_language("rs"), Some(SupportLang::Rust));
		assert_eq!(resolve_language("main.kt"), Some(SupportLang::Kotlin));
		assert_eq!(resolve_language("tsx"), Some(SupportLang::Tsx));
		assert_eq!(resolve_language("nonsense"), None);
	}

	#[test]
	fn highlights_rust_sample_with_all_kinds() {
		let text = highlight_json("fn main() { let s = \"hi\"; let n = 42; } // note", "rust");
		let spans: Vec<(u32, u32, u8)> = serde_json::from_str(&text).unwrap();
		let kinds: std::collections::HashSet<u8> = spans.iter().map(|span| span.2).collect();
		assert!(kinds.contains(&KIND_KEYWORD), "{text}");
		assert!(kinds.contains(&KIND_STRING), "{text}");
		assert!(kinds.contains(&KIND_COMMENT), "{text}");
		assert!(kinds.contains(&KIND_NUMBER), "{text}");
		for (start, end, _kind) in &spans {
			assert!(end > start, "{text}");
		}
	}

	// Sample per UI language: each bundled query must compile against its
	// grammar and capture at least the expected kind. Samples mirror the
	// snippets validated with the tree-sitter CLI against the same grammars.
	#[test]
	fn every_ui_language_query_compiles_and_matches() {
		let samples: &[(&str, &str, u8)] = &[
			("kotlin", r#"fun main() { val s = "hi" } // c"#, KIND_KEYWORD),
			("rust", r#"fn main() { let s = "hi"; let n = 42; } // note"#, KIND_KEYWORD),
			("python", "def f():\n    return \"hi\" # c\n", KIND_KEYWORD),
			("javascript", r#"const s = "hi"; let n = 42; // c"#, KIND_KEYWORD),
			("typescript", r#"const s: string = "hi"; // c"#, KIND_KEYWORD),
			("tsx", r#"const el = <div className="x">hi</div>; // c"#, KIND_KEYWORD),
			("json", r#"{"a": 42, "b": true}"#, KIND_NUMBER),
			("yaml", "a: \"x\"\nb: 42\n# c\n", KIND_STRING),
			("toml", "a = \"x\"\nb = 42 # c\n", KIND_STRING),
			("bash", "if true; then echo \"hi\"; fi # c\n", KIND_KEYWORD),
			("sql", "SELECT a FROM t WHERE x = 42 AND y = 'hi' -- c\n", KIND_NUMBER),
			("sql", "SELECT a FROM t WHERE x = 42 AND y = 'hi' -- c\n", KIND_STRING),
			("html", r#"<div class="x">hi</div><!-- c -->"#, KIND_KEYWORD),
			("xml", r#"<a b="v">x</a><!-- c -->"#, KIND_KEYWORD),
			("css", ".a { width: 42; color: red; } /* c */\n", KIND_COMMENT),
			("c", "int f(void) { return 42; } // c\n", KIND_NUMBER),
			("cpp", "int f() { return 42; } // c\n", KIND_NUMBER),
			("go", "package main\nfunc f() { s := \"hi\"; _ = 42 } // c\n", KIND_STRING),
			("java", r#"class A { String s = "hi"; int n = 42; } // c"#, KIND_STRING),
		];
		for (alias, code, expected_kind) in samples {
			let text = highlight_json(code, alias);
			assert!(!text.is_empty(), "{alias}: query unavailable");
			let spans: Vec<(u32, u32, u8)> = serde_json::from_str(&text).unwrap();
			assert!(
				spans.iter().any(|span| span.2 == *expected_kind),
				"{alias}: expected kind {expected_kind} in {text}"
			);
		}
	}

	#[test]
	fn unknown_alias_and_empty_code_yield_empty_or_no_spans() {
		assert_eq!(highlight_json("fn main() {}", "nonsense"), "");
		assert_eq!(highlight_json("", "rust"), "[]");
	}
}
