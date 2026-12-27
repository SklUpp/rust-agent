//! Syntax probe for candidate edit results, mirroring upstream `syntax.ts`.
//!
//! The probe never proves *about* the edit: `false` conflates "does not parse",
//! "unrecognized language" and "cannot tell". Callers only use it to withhold
//! structural permission or to warn that a previously-parsing file stopped.
//! Languages whose grammar is not compiled into this build report `false`
//! ("cannot tell") via the `is_available` guard instead of panicking.
//!
//! Portions derived from oh-my-pi hashline (MIT).

use std::path::Path;

/// `true` when `text` parses without a syntax error under the language inferred
/// from `path`. Unrecognized languages, unavailable grammars, and parse
/// failures are all `false`.
pub fn parses_cleanly(path: &str, text: &str) -> bool {
	let Some(lang) = pi_ast::SupportLang::from_path(Path::new(path)) else {
		return false;
	};
	if !lang.is_available() {
		return false;
	}
	match pi_ast::parse_cache::parse_cached(text, lang) {
		Ok(Some(tree)) => !tree.root_node().has_error(),
		_ => false,
	}
}
