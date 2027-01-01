//! ATT-45 6.3 parity tests.
//!
//! `android-grammars` is an alias for `full-grammars`, so a build with the
//! Android feature must expose exactly the host variant set: every
//! `SupportLang` variant is available, resolves from its canonical name and
//! a representative file name, and parses a minimal snippet without
//! tree-sitter errors. These tests run on host under both the default
//! features and `--no-default-features --features android-grammars` (CI leg
//! `rust-host-tests (a)` in `.github/workflows/android-apk.yml`).

use std::{collections::BTreeSet, path::Path};

use pi_ast::{
	SupportLang,
	ops::{
		collect_matches, compile_pattern, compile_rewrite_rules, parse_source, resolve_strictness,
		rewrite_source, tree_has_parse_error,
	},
	parse_cache::{clear_parse_cache, parse_cache_stats, parse_cached},
	semantic_matrix,
};

/// Every `SupportLang` variant, in declaration order. This list is the
/// parity oracle: if a variant is added without a grammar (or dropped from
/// one feature set), these tests fail.
const EXPECTED_LANGS: [SupportLang; 57] = [
	SupportLang::Astro,
	SupportLang::Bash,
	SupportLang::C,
	SupportLang::Cmake,
	SupportLang::Cpp,
	SupportLang::CSharp,
	SupportLang::Dart,
	SupportLang::Clojure,
	SupportLang::Css,
	SupportLang::Diff,
	SupportLang::Dockerfile,
	SupportLang::EmacsLisp,
	SupportLang::Elixir,
	SupportLang::Erlang,
	SupportLang::Fortran,
	SupportLang::Go,
	SupportLang::Graphql,
	SupportLang::Haskell,
	SupportLang::Hcl,
	SupportLang::Html,
	SupportLang::Ini,
	SupportLang::Java,
	SupportLang::JavaScript,
	SupportLang::Json,
	SupportLang::Just,
	SupportLang::Julia,
	SupportLang::Kotlin,
	SupportLang::Lua,
	SupportLang::Make,
	SupportLang::Markdown,
	SupportLang::Nix,
	SupportLang::ObjC,
	SupportLang::Ocaml,
	SupportLang::Odin,
	SupportLang::Php,
	SupportLang::Powershell,
	SupportLang::Proto,
	SupportLang::Python,
	SupportLang::R,
	SupportLang::Regex,
	SupportLang::Ruby,
	SupportLang::Rust,
	SupportLang::Scala,
	SupportLang::Solidity,
	SupportLang::Sql,
	SupportLang::Starlark,
	SupportLang::Svelte,
	SupportLang::Swift,
	SupportLang::Toml,
	SupportLang::Tlaplus,
	SupportLang::Tsx,
	SupportLang::TypeScript,
	SupportLang::Verilog,
	SupportLang::Vue,
	SupportLang::Xml,
	SupportLang::Yaml,
	SupportLang::Zig,
];

struct Case {
	lang:    SupportLang,
	/// Representative file name [`SupportLang::from_path`] must resolve.
	/// Empty only for `Regex`, which has no file extension by design.
	file:    &'static str,
	snippet: &'static str,
}

const CASES: &[Case] = &[
	Case { lang: SupportLang::Astro, file: "x.astro", snippet: "<p>hi</p>\n" },
	Case { lang: SupportLang::Bash, file: "x.sh", snippet: "echo hi\n" },
	Case { lang: SupportLang::C, file: "x.c", snippet: "int x;\n" },
	Case { lang: SupportLang::Cmake, file: "x.cmake", snippet: "project(x)\n" },
	Case { lang: SupportLang::Cpp, file: "x.cpp", snippet: "int x;\n" },
	Case { lang: SupportLang::CSharp, file: "x.cs", snippet: "class C {}\n" },
	Case { lang: SupportLang::Dart, file: "x.dart", snippet: "void main() {}\n" },
	Case { lang: SupportLang::Clojure, file: "x.clj", snippet: "(defn f [] 1)\n" },
	Case { lang: SupportLang::Css, file: "x.css", snippet: "a { color: red; }\n" },
	Case {
		lang:    SupportLang::Diff,
		file:    "x.diff",
		snippet: "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n",
	},
	Case { lang: SupportLang::Dockerfile, file: "Dockerfile", snippet: "FROM alpine\n" },
	Case { lang: SupportLang::EmacsLisp, file: "x.el", snippet: "(setq x 1)\n" },
	Case { lang: SupportLang::Elixir, file: "x.ex", snippet: "defmodule M do\nend\n" },
	Case {
		lang:    SupportLang::Erlang,
		file:    "x.erl",
		snippet: "-module(m).\n-export([f/0]).\nf() -> ok.\n",
	},
	Case { lang: SupportLang::Fortran, file: "x.f90", snippet: "program p\nend program p\n" },
	Case { lang: SupportLang::Go, file: "x.go", snippet: "package main\n" },
	Case {
		lang:    SupportLang::Graphql,
		file:    "x.graphql",
		snippet: "type Query { hello: String }\n",
	},
	Case { lang: SupportLang::Haskell, file: "x.hs", snippet: "x = 1\n" },
	Case { lang: SupportLang::Hcl, file: "x.hcl", snippet: "a = 1\n" },
	Case { lang: SupportLang::Html, file: "x.html", snippet: "<p>hi</p>\n" },
	Case { lang: SupportLang::Ini, file: "x.ini", snippet: "[s]\nk = v\n" },
	Case { lang: SupportLang::Java, file: "x.java", snippet: "class A {}\n" },
	Case { lang: SupportLang::JavaScript, file: "x.js", snippet: "let x = 1;\n" },
	Case { lang: SupportLang::Json, file: "x.json", snippet: "{\"a\": 1}\n" },
	Case { lang: SupportLang::Just, file: "justfile", snippet: "default:\n    echo hi\n" },
	Case { lang: SupportLang::Julia, file: "x.jl", snippet: "x = 1\n" },
	Case { lang: SupportLang::Kotlin, file: "x.kt", snippet: "fun main() {}\n" },
	Case { lang: SupportLang::Lua, file: "x.lua", snippet: "local x = 1\n" },
	Case { lang: SupportLang::Make, file: "Makefile", snippet: "all:\n\techo hi\n" },
	Case { lang: SupportLang::Markdown, file: "x.md", snippet: "# hi\n" },
	Case { lang: SupportLang::Nix, file: "x.nix", snippet: "{ x = 1; }\n" },
	Case { lang: SupportLang::ObjC, file: "x.m", snippet: "int x;\n" },
	Case { lang: SupportLang::Ocaml, file: "x.ml", snippet: "let x = 1\n" },
	Case { lang: SupportLang::Odin, file: "x.odin", snippet: "package main\n" },
	Case { lang: SupportLang::Php, file: "x.php", snippet: "<?php $x = 1;\n" },
	Case { lang: SupportLang::Powershell, file: "x.ps1", snippet: "$x = 1\n" },
	Case { lang: SupportLang::Proto, file: "x.proto", snippet: "syntax = \"proto3\";\n" },
	Case { lang: SupportLang::Python, file: "x.py", snippet: "x = 1\n" },
	Case { lang: SupportLang::R, file: "x.r", snippet: "x <- 1\n" },
	Case { lang: SupportLang::Regex, file: "", snippet: "[a-z]+\n" },
	Case { lang: SupportLang::Ruby, file: "x.rb", snippet: "x = 1\n" },
	Case { lang: SupportLang::Rust, file: "x.rs", snippet: "fn main() {}\n" },
	Case { lang: SupportLang::Scala, file: "x.scala", snippet: "object M { val x = 1 }\n" },
	Case { lang: SupportLang::Solidity, file: "x.sol", snippet: "contract C {}\n" },
	Case { lang: SupportLang::Sql, file: "x.sql", snippet: "SELECT 1;\n" },
	Case { lang: SupportLang::Starlark, file: "x.star", snippet: "x = 1\n" },
	Case { lang: SupportLang::Svelte, file: "x.svelte", snippet: "<p>hi</p>\n" },
	Case { lang: SupportLang::Swift, file: "x.swift", snippet: "let x = 1\n" },
	Case { lang: SupportLang::Toml, file: "x.toml", snippet: "a = 1\n" },
	Case { lang: SupportLang::Tlaplus, file: "x.tla", snippet: "---- MODULE M ----\n====\n" },
	Case { lang: SupportLang::Tsx, file: "x.tsx", snippet: "let x: number = 1;\n" },
	Case { lang: SupportLang::TypeScript, file: "x.ts", snippet: "let x: number = 1;\n" },
	Case { lang: SupportLang::Verilog, file: "x.v", snippet: "module m; endmodule\n" },
	Case {
		lang:    SupportLang::Vue,
		file:    "x.vue",
		snippet: "<template><p>hi</p></template>\n",
	},
	Case { lang: SupportLang::Xml, file: "x.xml", snippet: "<root>hi</root>\n" },
	Case { lang: SupportLang::Yaml, file: "x.yaml", snippet: "a: 1\n" },
	Case { lang: SupportLang::Zig, file: "x.zig", snippet: "const x = 1;\n" },
];

fn canonical_set(langs: &[SupportLang]) -> BTreeSet<&'static str> {
	langs.iter().map(|lang| lang.canonical_name()).collect()
}

#[test]
fn variant_list_matches_semantic_matrix() {
	let matrix = semantic_matrix();
	assert_eq!(matrix.len(), EXPECTED_LANGS.len(), "matrix must list every variant");
	assert_eq!(
		canonical_set(&EXPECTED_LANGS),
		canonical_set(&matrix.iter().map(|c| c.language).collect::<Vec<_>>())
	);
}

/// Consistency that must hold in every feature combination, including a
/// slim core-only build: `all_langs` is exactly the available subset and
/// `ast_supported` agrees with `is_available` for every variant.
#[test]
fn availability_agrees_with_capabilities() {
	for lang in EXPECTED_LANGS {
		assert_eq!(lang.is_available(), SupportLang::all_langs().contains(&lang), "{lang:?}");
		assert_eq!(lang.capabilities().ast_supported, lang.is_available(), "{lang:?}");
	}
}

#[cfg(any(feature = "full-grammars", feature = "android-grammars"))]
#[test]
fn android_and_host_link_the_full_variant_set() {
	assert_eq!(EXPECTED_LANGS.len(), CASES.len(), "one parse case per variant");
	assert_eq!(canonical_set(SupportLang::all_langs()), canonical_set(&EXPECTED_LANGS));
	for lang in EXPECTED_LANGS {
		assert!(lang.is_available(), "{lang:?} must be linked");
		let capability = lang.capabilities();
		assert!(capability.ast_supported, "{lang:?} must parse");
		assert_eq!(
			SupportLang::from_alias(lang.canonical_name()),
			Some(lang),
			"{lang:?} must resolve from its canonical name"
		);
	}
}

#[cfg(any(feature = "full-grammars", feature = "android-grammars"))]
#[test]
fn every_language_resolves_from_its_file_name() {
	for case in CASES {
		if case.file.is_empty() {
			assert!(case.lang.extensions().is_empty(), "{:?} has no extension", case.lang);
			continue;
		}
		assert_eq!(
			SupportLang::from_path(Path::new(case.file)),
			Some(case.lang),
			"{:?} must resolve from {:?}",
			case.lang,
			case.file
		);
	}
}

#[cfg(any(feature = "full-grammars", feature = "android-grammars"))]
#[test]
fn every_language_parses_its_minimal_snippet() {
	for case in CASES {
		let ast = parse_source(case.snippet, case.lang);
		assert!(
			!tree_has_parse_error(&ast),
			"{:?} snippet (via {}) must parse without errors",
			case.lang,
			case.file
		);
	}
}

#[cfg(any(feature = "full-grammars", feature = "android-grammars"))]
#[test]
fn ast_grep_and_ast_edit_smoke() {
	let strictness = resolve_strictness(None);
	for (lang, pattern, source) in [
		(SupportLang::Rust, "fn main() {}", "fn main() {}\n"),
		(SupportLang::Python, "x = 1", "x = 1\n"),
		(SupportLang::JavaScript, "let x = 1;", "let x = 1;\n"),
	] {
		let compiled =
			compile_pattern(pattern, None, &strictness, lang).expect("pattern must compile");
		let matches = collect_matches(source, lang, &[compiled]);
		assert_eq!(matches.len(), 1, "{lang:?} pattern {pattern:?} must match exactly once");
	}

	// ast_edit smoke: a compiled rewrite replaces the matched statement.
	let rules =
		compile_rewrite_rules(&[(String::from("x = 1"), String::from("x = 2"))], SupportLang::Python)
			.ok()
			.expect("python rewrite rule must compile");
	let (rewritten, replacements) =
		rewrite_source("x = 1\n", SupportLang::Python, &rules).expect("python rewrite must succeed");
	assert_eq!(replacements, 1);
	assert_eq!(rewritten, "x = 2\n");
}

/// Parser construction stays lazy: resolving names, extensions, and the
/// capability matrix for every language must not build a tree-sitter
/// parser (the parse cache stays empty) until an actual parse is requested.
/// `parse_cached` is the crate's `Parser::new`/`set_language` path and runs
/// only on a cache miss.
#[test]
fn parser_construction_is_lazy_until_first_parse() {
	clear_parse_cache();
	for lang in EXPECTED_LANGS {
		let _ = SupportLang::from_alias(lang.canonical_name());
		let _ = lang.capabilities();
		let _ = SupportLang::from_path(Path::new("x.rs"));
		let _ = SupportLang::from_path_unconditional(Path::new("x.rs"));
		let _ = lang.extensions();
	}
	let _ = semantic_matrix();
	assert_eq!(parse_cache_stats().entries, 0, "lookup must not construct a parser");

	let tree = parse_cached("x = 1\n", SupportLang::Python).expect("python must parse");
	assert!(tree.is_some(), "parse must yield a tree");
	assert!(parse_cache_stats().entries >= 1, "parse must populate the cache");
	clear_parse_cache();
}
