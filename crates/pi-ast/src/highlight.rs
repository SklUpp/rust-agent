//! Tree-sitter syntax highlighting spans for the embedded Android UI.
//!
//! Stateless per call: a fresh [`Parser`] is built for every invocation and
//! the compiled [`Query`] is shared through a process-wide cache. Capture
//! names in `queries/highlights/<lang>.scm` are `@keyword`, `@string`,
//! `@comment` and `@number`; dotted variants (`@keyword.control`,
//! `@constant.numeric`, ...) map onto the same four kinds.
//!
//! Returns `None` when the language grammar is not compiled into this
//! build, no highlight query is bundled for it, the query fails to compile
//! against the grammar, or parsing itself fails. Callers fall back to a
//! legacy scanner in that case. Tree-sitter's error recovery is tolerated:
//! a partial tree from a fragment still yields the captures it contains.

use std::{
	collections::HashMap,
	sync::{Arc, LazyLock, Mutex},
};

use ast_grep_core::tree_sitter::LanguageExt;
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

use crate::language::SupportLang;

/// Highlight categories the Android monochrome palette distinguishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightKind {
	Keyword,
	String,
	Comment,
	Number,
}

impl HighlightKind {
	fn from_capture(name: &str) -> Option<Self> {
		if name == "comment" || name.starts_with("comment.") {
			Some(Self::Comment)
		} else if name == "number" || name == "constant.numeric" || name.starts_with("number.") {
			Some(Self::Number)
		} else if name == "string" || name.starts_with("string.") {
			Some(Self::String)
		} else if name == "keyword" || name.starts_with("keyword.") {
			Some(Self::Keyword)
		} else {
			None
		}
	}
}

static QUERY_CACHE: LazyLock<Mutex<HashMap<SupportLang, Arc<Query>>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

fn query_cache() -> &'static Mutex<HashMap<SupportLang, Arc<Query>>> {
	&QUERY_CACHE
}

fn query_source(language: SupportLang) -> Option<&'static str> {
	Some(match language {
		SupportLang::Kotlin => include_str!("../queries/highlights/kotlin.scm"),
		SupportLang::Rust => include_str!("../queries/highlights/rust.scm"),
		SupportLang::Python => include_str!("../queries/highlights/python.scm"),
		SupportLang::JavaScript => include_str!("../queries/highlights/javascript.scm"),
		SupportLang::TypeScript => include_str!("../queries/highlights/typescript.scm"),
		SupportLang::Tsx => include_str!("../queries/highlights/tsx.scm"),
		SupportLang::Json => include_str!("../queries/highlights/json.scm"),
		SupportLang::Yaml => include_str!("../queries/highlights/yaml.scm"),
		SupportLang::Toml => include_str!("../queries/highlights/toml.scm"),
		SupportLang::Bash => include_str!("../queries/highlights/bash.scm"),
		SupportLang::Sql => include_str!("../queries/highlights/sql.scm"),
		SupportLang::Html => include_str!("../queries/highlights/html.scm"),
		SupportLang::Xml => include_str!("../queries/highlights/xml.scm"),
		SupportLang::Css => include_str!("../queries/highlights/css.scm"),
		SupportLang::C => include_str!("../queries/highlights/c.scm"),
		SupportLang::Cpp => include_str!("../queries/highlights/cpp.scm"),
		SupportLang::Go => include_str!("../queries/highlights/go.scm"),
		SupportLang::Java => include_str!("../queries/highlights/java.scm"),
		_ => return None,
	})
}

/// Highlights `source` as `(start_byte, end_byte, kind)` UTF-8 byte ranges,
/// sorted by start with overlaps and zero-width spans dropped.
#[must_use]
pub fn highlight(language: SupportLang, source: &str) -> Option<Vec<(u32, u32, HighlightKind)>> {
	if !language.is_available() {
		return None;
	}
	let source_text = query_source(language)?;
	let ts_language = language.get_ts_language();

	let mut parser = Parser::new();
	parser.set_language(&ts_language).ok()?;
	let tree = parser.parse(source, None)?;

	let query = {
		let mut cache = query_cache()
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		match cache.entry(language) {
			std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
			std::collections::hash_map::Entry::Vacant(entry) => {
				let compiled = Arc::new(Query::new(&ts_language, source_text).ok()?);
				entry.insert(Arc::clone(&compiled));
				compiled
			},
		}
	};

	let mut cursor = QueryCursor::new();
	let mut spans: Vec<(u32, u32, HighlightKind)> = Vec::new();
	let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
	while let Some(query_match) = matches.next() {
		for capture in query_match.captures {
			let Some(name) = query.capture_names().get(capture.index as usize) else {
				continue;
			};
			let Some(kind) = HighlightKind::from_capture(*name) else {
				continue;
			};
			let (Ok(start), Ok(end)) =
				(u32::try_from(capture.node.start_byte()), u32::try_from(capture.node.end_byte()))
			else {
				continue;
			};
			if end > start {
				spans.push((start, end, kind));
			}
		}
	}

	// Outermost span wins at a shared start; overlapping or nested spans
	// after it are dropped so renderers never stack styles.
	spans.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
	let mut kept: Vec<(u32, u32, HighlightKind)> = Vec::with_capacity(spans.len());
	let mut last_end = 0_u32;
	for span in spans {
		if span.0 >= last_end {
			last_end = span.1;
			kept.push(span);
		}
	}
	Some(kept)
}
