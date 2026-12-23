//! Auto-generated file detection guard.
//!
//! Prevents editing of files that appear to be automatically generated
//! by code generation tools (protoc, sqlc, buf, swagger, etc.).
//! Port of `packages/coding-agent/src/tools/auto-generated-guard.ts`.

use std::{
	fs::File,
	io::Read,
	path::Path,
	sync::Mutex,
};

use regex::Regex;

use crate::tool::ToolError;

/// Bytes read from the start of a file for auto-generated detection.
const CHECK_BYTE_COUNT: usize = 1024;
const HEADER_LINE_LIMIT: usize = 40;

const KNOWN_GENERATOR_PATTERN: &str = r"(?:protoc(?:-gen-[\w-]+)?|sqlc|buf|swagger(?:-codegen)?|openapi(?:-generator)?|grpc-gateway|mockery|stringer|easyjson|deepcopy-gen|defaulter-gen|conversion-gen|client-gen|lister-gen|informer-gen|kysely-codegen|napi-rs)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommentStyle {
	Slash,
	Hash,
	Sql,
	Html,
}

fn comment_styles_for_path(file_path: &str) -> Vec<CommentStyle> {
	let normalized = file_path.to_ascii_lowercase();
	let file_name = Path::new(&normalized)
		.file_name()
		.and_then(|name| name.to_str())
		.unwrap_or("");
	match file_name {
		"dockerfile" | "makefile" | "justfile" => return vec![CommentStyle::Hash],
		_ => {},
	}
	let ext = Path::new(file_name)
		.extension()
		.and_then(|ext| ext.to_str())
		.map(|ext| format!(".{ext}"))
		.unwrap_or_default();
	match ext.as_str() {
		".c" | ".cc" | ".cpp" | ".cs" | ".dart" | ".go" | ".h" | ".hpp" | ".java" | ".js"
		| ".jsx" | ".kt" | ".kts" | ".mjs" | ".cjs" | ".php" | ".rs" | ".scala" | ".swift"
		| ".ts" | ".tsx" => vec![CommentStyle::Slash],
		".py" | ".rb" | ".sh" | ".bash" | ".zsh" | ".yml" | ".yaml" | ".toml" | ".ini"
		| ".cfg" | ".conf" | ".env" | ".pl" | ".r" => vec![CommentStyle::Hash],
		".sql" => vec![CommentStyle::Sql],
		".html" | ".htm" | ".xml" | ".svg" | ".xhtml" => vec![CommentStyle::Html],
		_ => Vec::new(),
	}
}

fn filename_patterns() -> &'static [Regex] {
	use std::sync::LazyLock;
	static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
		[
			r"^zz_generated\.",
			r"\.pb\.(go|cc|h|c|js|ts)$",
			r"_pb2\.py$",
			r"_pb2_grpc\.py$",
			r"\.gen\.(go|ts|js|py)$",
			r"^generated\.(go|ts|js|py)$",
			r"\.swagger\.json$",
			r"\.openapi\.json$",
			r"\.mock\.(go|ts)$",
			r"\.mocks?\.(go|ts|js)$",
		]
		.into_iter()
		.map(|pat| Regex::new(pat).expect("filename pattern"))
		.collect()
	});
	PATTERNS.as_slice()
}

fn header_markers() -> &'static [Regex] {
	use std::sync::LazyLock;
	static MARKERS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
		vec![
			Regex::new(r"(?i)@generated\b").expect("marker"),
			Regex::new(r"(?i)\bcode\s+generated\s+by\s+[a-z0-9_.-]+").expect("marker"),
			Regex::new(r"(?i)\bthis\s+file\s+was\s+automatically\s+generated\b").expect("marker"),
			Regex::new(&format!(r"(?i)\bgenerated\s+by\s+{KNOWN_GENERATOR_PATTERN}\b"))
				.expect("marker"),
		]
	});
	MARKERS.as_slice()
}

fn strip_bom(content: &str) -> &str {
	content.strip_prefix('\u{feff}').unwrap_or(content)
}

fn extract_leading_header_comment_text(content: &str, comment_styles: &[CommentStyle]) -> String {
	if comment_styles.is_empty() {
		return String::new();
	}
	let include_slash = comment_styles.contains(&CommentStyle::Slash);
	let include_hash = comment_styles.contains(&CommentStyle::Hash);
	let include_sql = comment_styles.contains(&CommentStyle::Sql);
	let include_html = comment_styles.contains(&CommentStyle::Html);

	let lines: Vec<&str> = strip_bom(content).split('\n').collect();
	let mut header_lines: Vec<String> = Vec::new();
	let mut started = false;
	let mut in_slash_block = false;
	let mut in_html_block = false;

	for (line_index, raw_line) in lines.iter().enumerate() {
		if line_index >= HEADER_LINE_LIMIT {
			break;
		}
		let trimmed = raw_line.trim_end_matches('\r').trim();
		if line_index == 0 && trimmed.starts_with("#!") {
			continue;
		}

		if in_slash_block {
			header_lines.push(trimmed.to_string());
			if trimmed.contains("*/") {
				in_slash_block = false;
			}
			continue;
		}
		if in_html_block {
			header_lines.push(trimmed.to_string());
			if trimmed.contains("-->") {
				in_html_block = false;
			}
			continue;
		}
		if trimmed.is_empty() {
			if started {
				header_lines.push(String::new());
			}
			continue;
		}
		if include_slash && trimmed.starts_with("//") {
			started = true;
			header_lines.push(trimmed.to_string());
			continue;
		}
		if include_slash && trimmed.starts_with("/*") {
			started = true;
			header_lines.push(trimmed.to_string());
			if !trimmed.contains("*/") {
				in_slash_block = true;
			}
			continue;
		}
		if include_hash && trimmed.starts_with('#') {
			started = true;
			header_lines.push(trimmed.to_string());
			continue;
		}
		if include_sql && trimmed.starts_with("--") {
			started = true;
			header_lines.push(trimmed.to_string());
			continue;
		}
		if include_html && trimmed.starts_with("<!--") {
			started = true;
			header_lines.push(trimmed.to_string());
			if !trimmed.contains("-->") {
				in_html_block = true;
			}
			continue;
		}
		break;
	}
	header_lines.join("\n")
}

fn is_auto_generated_file_name(file_path: &str) -> bool {
	let file_name = Path::new(file_path)
		.file_name()
		.and_then(|name| name.to_str())
		.unwrap_or("");
	filename_patterns().iter().any(|pat| pat.is_match(file_name))
}

fn detect_auto_generated_marker(content: &str, file_path: &str) -> Option<String> {
	let styles = comment_styles_for_path(file_path);
	let header = extract_leading_header_comment_text(content, &styles);
	if header.is_empty() {
		return None;
	}
	for marker in header_markers() {
		if let Some(m) = marker.find(&header) {
			return Some(m.as_str().to_string());
		}
	}
	None
}

fn build_auto_generated_error(display_path: &str, detected: &str) -> ToolError {
	ToolError::Rejected(format!(
		"Cannot modify auto-generated file: {display_path}\n\n\
		 This file appears to be automatically generated (detected marker: \"{detected}\").\n\
		 Auto-generated files should not be edited directly. Instead:\n\
		 1. Find the source file or generator configuration\n\
		 2. Make changes to the source\n\
		 3. Regenerate the file"
	))
}

#[derive(Clone)]
struct CacheEntry {
	mtime_ms: u128,
	size: u64,
	marker: Option<String>,
}

struct MarkerCache {
	entries: Vec<(String, CacheEntry)>,
	capacity: usize,
}

impl MarkerCache {
	fn new(capacity: usize) -> Self {
		Self { entries: Vec::with_capacity(capacity), capacity }
	}

	fn get(&mut self, path: &str, mtime_ms: u128, size: u64) -> Option<Option<String>> {
		if let Some(index) = self.entries.iter().position(|(key, _)| key == path) {
			let entry = self.entries.remove(index);
			if entry.1.mtime_ms == mtime_ms && entry.1.size == size {
				let marker = entry.1.marker.clone();
				self.entries.push(entry);
				return Some(marker);
			}
		}
		None
	}

	fn set(&mut self, path: String, entry: CacheEntry) {
		if let Some(index) = self.entries.iter().position(|(key, _)| key == &path) {
			self.entries.remove(index);
		}
		if self.entries.len() >= self.capacity {
			self.entries.remove(0);
		}
		self.entries.push((path, entry));
	}
}

fn marker_cache() -> &'static Mutex<MarkerCache> {
	use std::sync::LazyLock;
	static CACHE: LazyLock<Mutex<MarkerCache>> =
		LazyLock::new(|| Mutex::new(MarkerCache::new(10)));
	&CACHE
}

fn peek_prefix(path: &Path) -> std::io::Result<String> {
	let mut file = File::open(path)?;
	let mut buf = vec![0_u8; CHECK_BYTE_COUNT];
	let read = file.read(&mut buf)?;
	buf.truncate(read);
	Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn get_auto_generated_marker(absolute_path: &Path) -> Result<Option<String>, ToolError> {
	let path_text = absolute_path.to_string_lossy();
	if is_auto_generated_file_name(&path_text) {
		let name = absolute_path
			.file_name()
			.and_then(|name| name.to_str())
			.unwrap_or("")
			.to_string();
		return Ok(Some(name));
	}

	let meta = match std::fs::metadata(absolute_path) {
		Ok(meta) => meta,
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(err) => {
			return Err(ToolError::ExecutionFailed(format!(
				"Failed to stat {}: {err}",
				absolute_path.display()
			)));
		},
	};
	let mtime_ms = meta
		.modified()
		.ok()
		.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
		.map(|duration| u128::from(duration.as_millis()))
		.unwrap_or(0);
	let size = meta.len();

	{
		let mut cache = marker_cache()
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		if let Some(marker) = cache.get(&path_text, mtime_ms, size) {
			return Ok(marker);
		}
	}

	let content = match peek_prefix(absolute_path) {
		Ok(content) => content,
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(err) => {
			return Err(ToolError::ExecutionFailed(format!(
				"Failed to read {}: {err}",
				absolute_path.display()
			)));
		},
	};
	let marker = detect_auto_generated_marker(&content, &path_text);
	{
		let mut cache = marker_cache()
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		cache.set(
			path_text.into_owned(),
			CacheEntry { mtime_ms, size, marker: marker.clone() },
		);
	}
	Ok(marker)
}

/// When `false`, the guard is a no-op (explicit bypass / settings off).
/// Default matches OMP schema default `edit.blockAutoGenerated = true`.
#[derive(Debug, Clone, Copy)]
pub struct GuardSettings {
	pub block_auto_generated: bool,
}

impl Default for GuardSettings {
	fn default() -> Self {
		Self { block_auto_generated: true }
	}
}

/// Check whether `absolute_path` looks auto-generated. Errors when blocked.
pub fn assert_editable_file(
	absolute_path: &Path,
	display_path: Option<&str>,
	settings: GuardSettings,
) -> Result<(), ToolError> {
	if !settings.block_auto_generated {
		return Ok(());
	}
	let path_for_display = display_path
		.map(str::to_string)
		.unwrap_or_else(|| absolute_path.display().to_string());
	if let Some(marker) = get_auto_generated_marker(absolute_path)? {
		return Err(build_auto_generated_error(&path_for_display, &marker));
	}
	Ok(())
}

/// Check in-memory content (first [`CHECK_BYTE_COUNT`] chars) for generated markers.
pub fn assert_editable_content(
	content: &str,
	display_path: &str,
	settings: GuardSettings,
) -> Result<(), ToolError> {
	if !settings.block_auto_generated {
		return Ok(());
	}
	let end = content
		.char_indices()
		.nth(CHECK_BYTE_COUNT)
		.map(|(index, _)| index)
		.unwrap_or(content.len());
	let prefix = &content[..end];
	if let Some(marker) = detect_auto_generated_marker(prefix, display_path) {
		return Err(build_auto_generated_error(display_path, &marker));
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn detects_filename_pattern() {
		assert!(is_auto_generated_file_name("foo.pb.go"));
		assert!(!is_auto_generated_file_name("main.go"));
	}

	#[test]
	fn detects_header_marker() {
		let content = "// Code generated by protoc. DO NOT EDIT.\npackage foo;\n";
		let marker = detect_auto_generated_marker(content, "foo.pb.go");
		assert!(marker.is_some());
	}

	#[test]
	fn bypass_settings_skips_block() {
		let settings = GuardSettings { block_auto_generated: false };
		assert_editable_content(
			"// @generated\nfn main() {}",
			"gen.rs",
			settings,
		)
		.expect("bypass");
	}
}
