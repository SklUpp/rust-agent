//! Archive reads through pure-Rust decoders.
//!
//! Mirrors `packages/coding-agent/src/tools/read-archive.ts` and the format
//! table in `packages/utils/src/ar/registry.ts`. ZIP containers (and their
//! package aliases), tar, `tar.gz`/`tgz`, `tar.bz2`/`tbz2`/`tbz`,
//! `tar.xz`/`txz`, `tar.zst`/`tzst`, `7z`, and single-stream
//! `gz`/`bz2`/`xz`/`zst`/`lzma` members decode in-process. Every other
//! advertised suffix keeps an explicit missing-backend refusal; nothing is
//! silently treated as text.
//!
//! Archive parsing is blocking, so the whole open/index/read pass runs inside
//! `tokio::task::spawn_blocking`. Member contents never touch disk,
//! symlinks/hardlinks resolve only inside the in-memory index, and path
//! traversal is rejected before any lookup. The index is capped at 1M entries,
//! members at 64 MiB, in-memory streams at 256 MiB, paths at 4096 bytes, and
//! link rewrites at 40. Cancellation is checked before opening and between
//! entries/chunks.
//!
//! Rendering reuses the ordinary read pipeline: archive members are immutable
//! (no hashline tag), and directory listings share the 50 KiB head truncation
//! and result-limit metadata of filesystem listings.
//!
//! `rar`, `iso`, `cab`, `deb`, `rpm`, `cpio`, `ar`, `lzh`, `arj`, `asar`,
//! `tar.Z`, and `Z` remain open slices with a named prerequisite; PDF/DOCX
//! conversion is a separate backend and stays out of this path.

use std::{
	collections::{BTreeMap, HashSet},
	fs::File,
	io::{BufReader, Cursor, Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::read::{
	DEFAULT_MAX_BYTES, LineRange, ReadTool, Sel, TextSource, find_unique_workspace_suffix,
	format_bytes, is_not_found, is_raw, meta_truncation_json, parse_sel, prepend_suffix_notice,
	read_multi_range, read_single_range, resolve_path, selector_offset_limit, split_path_and_sel,
	truncate_head, truncation_json,
};
use crate::state::{AgentContext, ToolResult};
use crate::tool::tool_result;

/// Declared member/data ceiling mirrored from the upstream contract.
const MAX_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000_000;
const MAX_PATH_BYTES: usize = 4096;
const MAX_LINK_DEPTH: usize = 40;
/// Whole-archive in-memory ceiling used for compressed streams and plain tar.
const MAX_MEMORY_BYTES: usize = 256 * 1024 * 1024;
/// lzma-rs has no XZ-specific memory limit, but LZMA dictionaries are bounded.
const LZMA_MEMLIMIT: usize = 96 * 1024 * 1024;
const LIST_DEFAULT: u64 = 500;
const LIST_CAP: u64 = 5000;
const READ_CHUNK: usize = 64 * 1024;
const TAR_BLOCK: usize = 512;

/// Suffixes this build can read, mapped to their native format. Longest
/// extension first within a path so `.tar.gz` never degrades to bare `gz`.
const SUPPORTED_EXTENSIONS: &[(&str, &str)] = &[
	(".tar.bz2", "tar.bz2"),
	(".tbz2", "tar.bz2"),
	(".tbz", "tar.bz2"),
	(".tar.gz", "tar.gz"),
	(".tgz", "tar.gz"),
	(".tar.xz", "tar.xz"),
	(".txz", "tar.xz"),
	(".tar.zst", "tar.zst"),
	(".tzst", "tar.zst"),
	(".nupkg", "zip"),
	(".vsix", "zip"),
	(".apk", "zip"),
	(".whl", "zip"),
	(".ipa", "zip"),
	(".xpi", "zip"),
	(".cbz", "zip"),
	(".jar", "zip"),
	(".war", "zip"),
	(".ear", "zip"),
	(".zip", "zip"),
	(".7z", "7z"),
	(".tar", "tar"),
	(".bz2", "bz2"),
	(".gz", "gz"),
	(".xz", "xz"),
	(".zst", "zst"),
	(".lzma", "lzma"),
];

/// Recognised but not bundled here; the refusal names the missing backend.
const UNSUPPORTED_EXTENSIONS: &[(&str, &str)] = &[
	(".tar.z", "compress"),
	(".rar", "rar"),
	(".cbr", "rar"),
	(".iso", "iso"),
	(".cab", "cab"),
	(".deb", "deb"),
	(".rpm", "rpm"),
	(".cpio", "cpio"),
	(".lzh", "lzh"),
	(".lha", "lzh"),
	(".arj", "arj"),
	(".asar", "asar"),
	(".lib", "ar"),
	(".z", "compress"),
	(".ar", "ar"),
	(".a", "ar"),
];

/// Known single-stream extensions stripped when synthesising the member name
/// for a compressed archive that is not a tar stream. Longest match wins.
const STEM_EXTENSIONS: &[&str] = &[
	"tar.bz2", "tar.gz", "tar.xz", "tar.zst", "tbz2", "tgz", "txz", "tzst", "bz2", "gz", "xz",
	"zst", "lzma", "zip", "tar", "7z", "cbz", "jar", "whl", "zip", "z",
];

struct ArchiveCandidate {
	archive_path:        String,
	sub_path:            String,
	format:              Option<&'static str>,
	unsupported_backend: Option<&'static str>,
}

/// Resolved archive target and member selector remainder.
pub(super) struct ResolvedArchivePath {
	pub absolute_path:     PathBuf,
	pub archive_sub_path:  String,
	pub format:            String,
	pub suffix_resolution: Option<(String, String)>,
}

pub(super) enum ArchiveRoute {
	Read(ResolvedArchivePath),
	UnsupportedBackend { target: PathBuf, backend: String },
}

/// Split `archive.ext:inner/path:selector` into every plausible archive path,
/// longest first, exactly like `parseArchivePathCandidates`.
fn parse_candidates(raw: &str) -> Vec<ArchiveCandidate> {
	let normalized = raw.replace('\\', "/");
	let lower = normalized.to_ascii_lowercase();
	let bytes = lower.as_bytes();
	let mut candidates = Vec::new();
	let mut seen = HashSet::new();
	let mut index = 0usize;
	while index < bytes.len() {
		if bytes[index] != b'.' {
			index += 1;
			continue;
		}
		for (extension, format) in SUPPORTED_EXTENSIONS {
			let end = index + extension.len();
			if end > bytes.len() || &bytes[index..end] != extension.as_bytes() {
				continue;
			}
			if end < bytes.len() && bytes[end] != b':' {
				continue;
			}
			push_candidate(
				&mut candidates,
				&mut seen,
				raw,
				&normalized,
				end,
				Some(*format),
				None,
			);
		}
		for (extension, backend) in UNSUPPORTED_EXTENSIONS {
			let end = index + extension.len();
			if end > bytes.len() || &bytes[index..end] != extension.as_bytes() {
				continue;
			}
			if end < bytes.len() && bytes[end] != b':' {
				continue;
			}
			push_candidate(
				&mut candidates,
				&mut seen,
				raw,
				&normalized,
				end,
				None,
				Some(*backend),
			);
		}
		index += 1;
	}
	candidates.sort_by(|left, right| {
		right
			.archive_path
			.len()
			.cmp(&left.archive_path.len())
			.then_with(|| right.sub_path.len().cmp(&left.sub_path.len()))
	});
	candidates
}

#[allow(clippy::too_many_arguments, reason = "candidate fields mirror the upstream parser")]
fn push_candidate(
	candidates: &mut Vec<ArchiveCandidate>,
	seen: &mut HashSet<(String, String)>,
	raw: &str,
	normalized: &str,
	end: usize,
	format: Option<&'static str>,
	unsupported_backend: Option<&'static str>,
) {
	let archive_path = raw[..end].to_string();
	let sub_path = normalized[end..].trim_start_matches(':').to_string();
	if !seen.insert((archive_path.clone(), sub_path.clone())) {
		return;
	}
	candidates.push(ArchiveCandidate {
		archive_path,
		sub_path,
		format,
		unsupported_backend,
	});
}

/// Resolve the authored path to an existing archive target. Literal whole-path
/// precedence is enforced by the caller before this runs.
pub(super) async fn resolve_archive_read_path(
	raw: &str,
	ctx: &AgentContext,
) -> Result<Option<ArchiveRoute>, String> {
	for candidate in parse_candidates(raw) {
		let mut target = resolve_path(ctx, &candidate.archive_path);
		if super::approver_protects_path(ctx, &target) {
			return Err(super::protected_path_error(&target).to_string());
		}
		let mut suffix_resolution = None;
		let meta = match tokio::fs::metadata(&target).await {
			Ok(meta) => meta,
			Err(error) => {
				if !is_not_found(&error) || is_remote_mount(&target, ctx) {
					continue;
				}
				let Some((found, display)) =
					find_unique_workspace_suffix(&candidate.archive_path, ctx).await
				else {
					continue;
				};
				if super::approver_protects_path(ctx, &found) {
					return Err(super::protected_path_error(&found).to_string());
				}
				match tokio::fs::metadata(&found).await {
					Ok(meta) => {
						target = found;
						suffix_resolution = Some((candidate.archive_path.clone(), display));
						meta
					},
					Err(retry) => {
						if !is_not_found(&retry) {
							return Err(retry.to_string());
						}
						continue;
					},
				}
			},
		};
		// Only regular files are archives; a FIFO/device must fall through to
		// the plain read path, which refuses it without blocking on open.
		if !meta.is_file() {
			continue;
		}
		if let Some(format) = candidate.format {
			return Ok(Some(ArchiveRoute::Read(ResolvedArchivePath {
				absolute_path: target,
				archive_sub_path: candidate.sub_path,
				format: format.to_string(),
				suffix_resolution,
			})));
		}
		if let Some(backend) = candidate.unsupported_backend {
			return Ok(Some(ArchiveRoute::UnsupportedBackend {
				target,
				backend: backend.to_string(),
			}));
		}
	}
	Ok(None)
}

/// Upstream skips suffix matching under the sshfs remote mount to avoid hangs.
/// This crate has no XDG/profile-aware dirs layer, so the default
/// `$HOME/.aragent/remote` root is approximated here; an XDG-relocated root only
/// costs the bounded suffix-scan timeout, never a hang.
fn is_remote_mount(path: &Path, ctx: &AgentContext) -> bool {
	let Some(home) = ctx.env.get("HOME").filter(|home| !home.is_empty()) else {
		return false;
	};
	path.starts_with(Path::new(home).join(".aragent").join("remote"))
}

// ---------------------------------------------------------------------------
// Tool entry point
// ---------------------------------------------------------------------------

/// Read an archive directory or member using the caller's selector.
pub(super) async fn read_archive(
	resolved: ResolvedArchivePath,
	authored: &str,
	tool: &ReadTool,
	ctx: &AgentContext,
) -> ToolResult {
	if ctx.cancellation_token.is_cancelled() {
		return tool_result("Read cancelled", true);
	}
	let archive_display = resolved.absolute_path.display().to_string();
	let format = resolved.format.clone();
	let suffix = resolved.suffix_resolution.clone();
	let sub_path = resolved.archive_sub_path.clone();

	let (mut member, mut parsed) = match split_path_and_sel(&sub_path) {
		Some(split) => match parse_sel(Some(&split.sel)) {
			Ok(sel) => (split.path, sel),
			Err(message) => return tool_result(message, true),
		},
		None => (sub_path.clone(), Sel::None),
	};

	let mut reply = match fetch(&format, &archive_display, &member, &parsed, ctx).await {
		Ok(reply) => reply,
		Err(HelperError::Cancelled) => return tool_result("Read cancelled", true),
		Err(HelperError::Message(message)) => return tool_result(message, true),
	};
	if matches!(reply, ArchiveReply::NotFound) && !sub_path.is_empty() {
		// `archive.zip:500` / `archive.zip:raw`: the whole remainder is a root
		// selector, not a member name. A real member keeps precedence above.
		if let Ok(whole) = parse_sel(Some(&sub_path))
			&& whole != Sel::None
		{
			member.clear();
			parsed = whole;
			reply = match fetch(&format, &archive_display, &member, &parsed, ctx).await {
				Ok(reply) => reply,
				Err(HelperError::Cancelled) => return tool_result("Read cancelled", true),
				Err(HelperError::Message(message)) => return tool_result(message, true),
			};
		}
	}

	match reply {
		ArchiveReply::NotFound => {
			tool_result(format!("Path '{authored}' not found inside archive"), true)
		},
		ArchiveReply::Dir { entries, limit } => {
			read_archive_directory(&archive_display, &parsed, entries, limit, suffix.as_ref())
		},
		ArchiveReply::File { path, size, bytes } => read_archive_file(
			&archive_display,
			&path,
			size,
			&bytes,
			&parsed,
			tool,
			suffix.as_ref(),
			ctx,
		)
		.await,
	}
}

fn read_archive_directory(
	archive: &str,
	parsed: &Sel,
	entries: Vec<ListEntry>,
	limit: Option<u64>,
	suffix: Option<&(String, String)>,
) -> ToolResult {
	if let Sel::Lines { ranges, .. } = parsed
		&& ranges.len() > 1
	{
		return tool_result(
			"Multi-range line selectors are not supported for archive directory listings.",
			true,
		);
	}
	let lines: Vec<String> = entries
		.iter()
		.map(|entry| {
			if entry.is_dir {
				format!("{}/", entry.name)
			} else if entry.size > 0 {
				format!("{} ({})", entry.name, format_bytes(entry.size))
			} else {
				entry.name.clone()
			}
		})
		.collect();
	let output = if lines.is_empty() {
		"(empty archive directory)".to_string()
	} else {
		lines.join("\n")
	};
	let text = prepend_suffix_notice(output, suffix);
	let head = truncate_head(&text, DEFAULT_MAX_BYTES);
	let truncated = head.total_bytes > DEFAULT_MAX_BYTES;

	let mut details = Map::new();
	details.insert("isDirectory".into(), json!(true));
	details.insert("resolvedPath".into(), json!(archive));
	let mut meta = Map::new();
	meta.insert(
		"source".into(),
		json!({ "type": "path", "value": archive }),
	);
	if let Some(reached) = limit {
		meta.insert(
			"limits".into(),
			json!({ "resultLimit": { "reached": reached, "suggestion": reached.saturating_mul(2) } }),
		);
	}
	if truncated {
		details.insert(
			"truncation".into(),
			truncation_json(
				&head.content,
				true,
				Some(head.truncated_by),
				head.total_lines,
				head.total_bytes,
				head.output_lines,
				head.output_bytes,
				head.first_line_exceeds,
			),
		);
		meta.insert(
			"truncation".into(),
			meta_truncation_json(
				head.truncated_by,
				head.total_lines,
				head.total_bytes,
				head.output_lines,
				head.output_bytes,
				1,
				head.output_lines,
			),
		);
	}
	details.insert("meta".into(), Value::Object(meta));
	if let Some((from, to)) = suffix {
		details.insert("suffixResolution".into(), json!({ "from": from, "to": to }));
	}
	super::read::result_with_details(head.content, Value::Object(details), false)
}

#[allow(clippy::too_many_arguments, reason = "keeps the read-tool call explicit")]
async fn read_archive_file(
	archive: &str,
	path: &str,
	size: u64,
	bytes: &[u8],
	parsed: &Sel,
	tool: &ReadTool,
	suffix: Option<&(String, String)>,
	ctx: &AgentContext,
) -> ToolResult {
	// Upstream `decodeUtf8Text` rejects NUL bytes and invalid UTF-8 alike; both
	// render the binary notice instead of a lossy decode.
	let text = !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok();
	if !text {
		let mut details = Map::new();
		details.insert("resolvedPath".into(), json!(archive));
		details.insert("fileSize".into(), json!(size));
		details.insert(
			"meta".into(),
			json!({ "source": { "type": "path", "value": archive } }),
		);
		if let Some((from, to)) = suffix {
			details.insert("suffixResolution".into(), json!({ "from": from, "to": to }));
		}
		return super::read::result_with_details(
			prepend_suffix_notice(
				format!(
					"[Cannot read binary archive entry '{path}' ({})]",
					format_bytes(size)
				),
				suffix,
			),
			Value::Object(details),
			false,
		);
	}

	let source = TextSource::Memory {
		url:         archive,
		bytes,
		path:        None,
		source_path: None,
		source_size: None,
		writable:    false,
	};
	let raw = is_raw(parsed);
	let display_mode = tool.display_mode(raw, true);
	let outcome = match parsed {
		Sel::Lines { ranges, raw } if ranges.len() > 1 => {
			read_multi_range(&source, ranges, *raw, None, display_mode, ctx).await
		},
		Sel::Lines { ranges, raw } => {
			read_single_range(&source, ranges[0], *raw, None, display_mode, ctx).await
		},
		Sel::Raw | Sel::None | Sel::Conflicts | Sel::Image => {
			read_single_range(
				&source,
				LineRange {
					start_line: 1,
					end_line:   None,
				},
				raw,
				None,
				display_mode,
				ctx,
			)
			.await
		},
	};
	match outcome {
		Ok(mut result) => {
			finalize_details(&mut result, archive, suffix);
			result.content = prepend_suffix_notice(result.content, suffix);
			result
		},
		Err(message) => tool_result(message, true),
	}
}

/// Archive members are plain path-backed text: keep `resolvedPath` on the
/// archive and make `meta.source` a real path even though the read was
/// in-memory.
fn finalize_details(result: &mut ToolResult, archive: &str, suffix: Option<&(String, String)>) {
	let Some(Value::Object(details)) = result.details.as_mut() else {
		return;
	};
	details.insert("resolvedPath".into(), json!(archive));
	let mut meta = match details.remove("meta") {
		Some(Value::Object(meta)) => meta,
		_ => Map::new(),
	};
	meta.insert(
		"source".into(),
		json!({ "type": "path", "value": archive }),
	);
	details.insert("meta".into(), Value::Object(meta));
	if let Some((from, to)) = suffix {
		details.insert("suffixResolution".into(), json!({ "from": from, "to": to }));
	}
}

// ---------------------------------------------------------------------------
// Native archive backend
// ---------------------------------------------------------------------------

struct ListEntry {
	name:   String,
	is_dir: bool,
	size:   u64,
}

enum ArchiveReply {
	Dir {
		entries: Vec<ListEntry>,
		limit:   Option<u64>,
	},
	File {
		path:  String,
		size:  u64,
		bytes: Vec<u8>,
	},
	NotFound,
}

enum HelperError {
	Cancelled,
	Message(String),
}

#[derive(Clone)]
enum EntryKind {
	Dir,
	File(Source),
	Link { target: String, followable: bool },
}

#[derive(Clone)]
enum Source {
	Buffer(Vec<u8>),
	Zip { index: usize },
	Tar { position: u64 },
	SevenZ { name: String },
	HardLink { target: String },
}

#[derive(Clone)]
struct Entry {
	kind: EntryKind,
	size: u64,
}

impl Entry {
	fn dir() -> Self {
		Self {
			kind: EntryKind::Dir,
			size: 0,
		}
	}

	fn file(size: u64, source: Source) -> Self {
		Self {
			kind: EntryKind::File(source),
			size,
		}
	}

	fn is_dir(&self) -> bool {
		matches!(&self.kind, EntryKind::Dir)
	}
}

#[derive(Default)]
struct Index {
	entries: BTreeMap<String, Entry>,
}

impl Index {
	/// Replace an existing directory with a later file, but keep an existing
	/// file when a later directory entry arrives.
	fn upsert(&mut self, path: String, entry: Entry) -> bool {
		match self.entries.get(&path) {
			None => {
				self.entries.insert(path, entry);
				true
			},
			Some(existing) if existing.is_dir() && !entry.is_dir() => {
				self.entries.insert(path, entry);
				true
			},
			Some(existing) if !existing.is_dir() && entry.is_dir() => false,
			Some(_) => {
				self.entries.insert(path, entry);
				true
			},
		}
	}

	fn ensure_parent_directories(&mut self) -> Result<(), HelperError> {
		let paths: Vec<String> = self.entries.keys().cloned().collect();
		for path in paths {
			let parts: Vec<&str> = path.split('/').collect();
			for length in 1..parts.len() {
				let parent = parts[..length].join("/");
				if !self.entries.contains_key(&parent) {
					self.entries.insert(parent, Entry::dir());
				}
				if self.entries.len() > MAX_ENTRIES {
					return Err(too_many_entries());
				}
			}
		}
		if self.entries.len() > MAX_ENTRIES {
			return Err(too_many_entries());
		}
		Ok(())
	}

	/// Resolve symlink prefixes only inside the in-memory index. Absolute or
	/// `..`-escaping targets are stored as non-followable links.
	fn resolve_path(&self, normalized: &str) -> Result<String, HelperError> {
		let mut resolved = normalized.to_string();
		let mut seen = HashSet::new();
		let mut rewrites = 0usize;
		loop {
			if !seen.insert(resolved.clone()) {
				return Err(cyclic_link(normalized));
			}
			let mut replacement = None;
			let mut end = resolved.len();
			loop {
				if end > 0
					&& let Some(entry) = self.entries.get(&resolved[..end])
					&& let EntryKind::Link { target, followable } = &entry.kind
					&& *followable
				{
					let suffix = if end < resolved.len() {
						&resolved[end + 1..]
					} else {
						""
					};
					replacement = Some(if suffix.is_empty() {
						target.clone()
					} else if target.is_empty() {
						suffix.to_string()
					} else {
						format!("{target}/{suffix}")
					});
					break;
				}
				if end == 0 {
					break;
				}
				end = resolved[..end].rfind('/').unwrap_or(0);
			}
			let Some(replacement) = replacement else {
				return Ok(resolved);
			};
			rewrites += 1;
			if rewrites > MAX_LINK_DEPTH {
				return Err(cyclic_link(normalized));
			}
			resolved = replacement;
		}
	}

	fn lookup(&self, raw: &str) -> Result<Option<(String, String)>, HelperError> {
		let Some(normalized) = normalize_lookup(raw) else {
			return Ok(None);
		};
		if normalized.is_empty() {
			return Ok(Some((String::new(), String::new())));
		}
		let resolved = self.resolve_path(&normalized)?;
		Ok(Some((normalized, resolved)))
	}

	fn list_directory(
		&self,
		normalized: &str,
		resolved: &str,
	) -> Result<Vec<ListEntry>, HelperError> {
		let prefix = if resolved.is_empty() {
			String::new()
		} else {
			format!("{resolved}/")
		};
		let mut children: BTreeMap<String, ListEntry> = BTreeMap::new();
		for (path, _entry) in &self.entries {
			let relative = if resolved.is_empty() {
				path.as_str()
			} else {
				let Some(rest) = path.strip_prefix(&prefix) else {
					continue;
				};
				if rest.is_empty() {
					continue;
				}
				rest
			};
			let (segment, rest) = match relative.split_once('/') {
				Some((segment, rest)) => (segment, rest),
				None => (relative, ""),
			};
			if segment.is_empty() {
				continue;
			}
			let child_path = if normalized.is_empty() {
				segment.to_string()
			} else {
				format!("{normalized}/{segment}")
			};
			if children.contains_key(&child_path) {
				continue;
			}
			let source_child = if resolved.is_empty() {
				segment.to_string()
			} else {
				format!("{resolved}/{segment}")
			};
			let resolved_child = self.resolve_path(&source_child)?;
			let child_entry = if resolved_child.is_empty() {
				None
			} else {
				self.entries.get(&resolved_child)
			};
			let is_dir =
				resolved_child.is_empty() || child_entry.is_some_and(Entry::is_dir) || !rest.is_empty();
			let size = if is_dir {
				0
			} else {
				child_entry.map_or(0, |child| child.size)
			};
			children.insert(
				child_path,
				ListEntry {
					name: segment.to_string(),
					is_dir,
					size,
				},
			);
		}
		let mut items: Vec<ListEntry> = children.into_values().collect();
		items.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
		Ok(items)
	}
}

fn too_many_entries() -> HelperError {
	HelperError::Message(format!(
		"Archive index exceeds the {MAX_ENTRIES} entry limit"
	))
}

fn cyclic_link(path: &str) -> HelperError {
	HelperError::Message(format!(
		"Archive path '{path}' crosses a cyclic symlink"
	))
}

fn check_path_bytes(value: &str, field: &str) -> Result<(), HelperError> {
	if value.len() > MAX_PATH_BYTES {
		return Err(HelperError::Message(format!(
			"Archive {field} exceeds {MAX_PATH_BYTES} bytes"
		)));
	}
	Ok(())
}

fn normalize_lookup(raw: &str) -> Option<String> {
	let mut parts = Vec::new();
	for part in raw.split(['/', '\\']) {
		if part.is_empty() || part == "." {
			continue;
		}
		if part == ".." {
			return None;
		}
		parts.push(part);
	}
	Some(parts.join("/"))
}

fn normalize_entry(raw: &str) -> Option<String> {
	let normalized = normalize_lookup(raw)?;
	(!normalized.is_empty()).then_some(normalized)
}

fn is_absolute_link(target: &str) -> bool {
	let bytes = target.as_bytes();
	target.starts_with('/')
		|| target.contains('\0')
		|| (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

fn join_link(base: &str, target: &str) -> String {
	match base.rsplit_once('/') {
		Some((directory, _)) if !directory.is_empty() => format!("{directory}/{target}"),
		_ => target.to_string(),
	}
}

fn split_link_target(normalized: &str, raw_target: &str) -> (String, bool) {
	let portable = raw_target.replace('\\', "/");
	if is_absolute_link(&portable) {
		return (portable, false);
	}
	let joined = join_link(normalized, &portable);
	match normalize_lookup(&joined) {
		Some(target) => (target, true),
		None => (portable, false),
	}
}

fn read_capped<R: Read + ?Sized>(
	reader: &mut R,
	cap: usize,
	label: Option<&str>,
	token: &CancellationToken,
) -> Result<Vec<u8>, HelperError> {
	let mut output = Vec::new();
	let mut buffer = vec![0u8; READ_CHUNK];
	loop {
		if token.is_cancelled() {
			return Err(HelperError::Cancelled);
		}
		let read = reader.read(&mut buffer).map_err(|error| {
			HelperError::Message(match label {
				Some(label) => format!("Archive member '{label}' could not be read: {error}"),
				None => format!("Archive is truncated or corrupt: {error}"),
			})
		})?;
		if read == 0 {
			return Ok(output);
		}
		let next = output
			.len()
			.checked_add(read)
			.unwrap_or(usize::MAX);
		if next > cap {
			return Err(memory_limit_error(label, cap));
		}
		output.extend_from_slice(&buffer[..read]);
	}
}

fn read_member_limited<R: Read + ?Sized>(
	reader: &mut R,
	label: &str,
	cap: usize,
	token: &CancellationToken,
) -> Result<Vec<u8>, HelperError> {
	read_capped(reader, cap, Some(label), token)
}

fn read_stream_limited<R: Read + ?Sized>(
	reader: &mut R,
	token: &CancellationToken,
) -> Result<Vec<u8>, HelperError> {
	read_capped(reader, MAX_MEMORY_BYTES, None, token)
}

fn memory_limit_error(label: Option<&str>, cap: usize) -> HelperError {
	HelperError::Message(match label {
		Some(label) => format!(
			"Archive member '{label}' is too large to extract in memory (> {cap} limit)"
		),
		None => format!("Archive is too large to read in memory (> {cap} limit)"),
	})
}

async fn fetch(
	format: &str,
	archive: &str,
	member: &str,
	parsed: &Sel,
	ctx: &AgentContext,
) -> Result<ArchiveReply, HelperError> {
	let (offset, limit) = selector_offset_limit(parsed);
	let format = format.to_string();
	let archive = archive.to_string();
	let member = member.to_string();
	let token = ctx.cancellation_token.clone();
	let outcome = tokio::task::spawn_blocking(move || {
		read_native(&format, &archive, &member, offset, limit, &token)
	})
	.await;
	match outcome {
		Ok(result) => result,
		Err(error) => Err(HelperError::Message(format!("Archive read failed: {error}"))),
	}
}

fn read_native(
	format: &str,
	archive: &str,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	if token.is_cancelled() {
		return Err(HelperError::Cancelled);
	}
	let path = Path::new(archive);
	if is_compressed_format(format) {
		let length = std::fs::metadata(path)
			.map_err(|error| open_error(path, error))?
			.len();
		if length > MAX_MEMORY_BYTES as u64 {
			return Err(HelperError::Message(format!(
				"Archive is too large to read in memory ({length} > {MAX_MEMORY_BYTES} limit)"
			)));
		}
	}
	match format {
		"zip" => read_zip_archive(path, member, offset, limit, token),
		"7z" => read_sevenz_archive(path, member, offset, limit, token),
		"tar" => read_tar_file(path, member, offset, limit, token),
		"tar.gz" | "tgz" | "gz" => {
			read_compressed_archive(decompress_gzip(path, token)?, path, member, offset, limit, token)
		},
		"tar.bz2" | "tbz2" | "tbz" | "bz2" => {
			read_compressed_archive(decompress_bzip2(path, token)?, path, member, offset, limit, token)
		},
		"tar.xz" | "txz" | "xz" => {
			read_compressed_archive(decompress_xz(path, token)?, path, member, offset, limit, token)
		},
		"tar.zst" | "tzst" | "zst" => {
			read_compressed_archive(decompress_zstd(path, token)?, path, member, offset, limit, token)
		},
		"lzma" => {
			read_compressed_archive(decompress_lzma(path, token)?, path, member, offset, limit, token)
		},
		other => Err(HelperError::Message(format!(
			"Archive format '{other}' has no native backend"
		))),
	}
}

fn is_compressed_format(format: &str) -> bool {
	matches!(
		format,
		"tar.gz"
			| "tgz"
			| "gz"
			| "tar.bz2"
			| "tbz2"
			| "tbz"
			| "bz2"
			| "tar.xz"
			| "txz"
			| "xz"
			| "tar.zst"
			| "tzst"
			| "zst"
			| "lzma"
	)
}

fn read_compressed_archive(
	data: Vec<u8>,
	path: &Path,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	if looks_tar(&data) {
		return read_tar_archive(Cursor::new(data), member, offset, limit, token);
	}
	if data.len() as u64 > MAX_MEMBER_BYTES {
		return Err(HelperError::Message(format!(
			"Archive member is too large to extract in memory (> {} limit)",
			MAX_MEMBER_BYTES
		)));
	}
	let name = stem_name(path);
	check_path_bytes(&name, "member path")?;
	let normalized = normalize_entry(&name).unwrap_or_else(|| "data".to_string());
	let mut index = Index::default();
	index.upsert(
		normalized,
		Entry::file(data.len() as u64, Source::Buffer(data)),
	);
	index.ensure_parent_directories()?;
	respond(&index, member, offset, limit, |source, label, _size| {
		match source {
			Source::Buffer(bytes) => Ok(bytes.clone()),
			_ => Err(HelperError::Message(format!(
				"Archive member '{label}' has unsupported storage"
			))),
		}
	})
}

fn respond<F>(
	index: &Index,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	mut read_file: F,
) -> Result<ArchiveReply, HelperError>
where
	F: FnMut(&Source, &str, u64) -> Result<Vec<u8>, HelperError>,
{
	let Some((normalized, resolved)) = index.lookup(member)? else {
		return Ok(ArchiveReply::NotFound);
	};
	if resolved.is_empty() {
		return describe_directory(index, &normalized, "", offset, limit);
	}
	let Some(entry) = index.entries.get(&resolved) else {
		return Ok(ArchiveReply::NotFound);
	};
	match &entry.kind {
		EntryKind::Dir => describe_directory(index, &normalized, &resolved, offset, limit),
		EntryKind::File(source) => {
			let bytes = read_file(source, &normalized, entry.size)?;
			if bytes.len() as u64 != entry.size {
				return Err(HelperError::Message(format!(
					"Archive member '{normalized}' is truncated ({} of {} bytes)",
					bytes.len(),
					entry.size
				)));
			}
			let size = bytes.len() as u64;
			Ok(ArchiveReply::File {
				path: normalized,
				size,
				bytes,
			})
		},
		EntryKind::Link { target, .. } => Err(HelperError::Message(format!(
			"Archive symlink '{normalized}' cannot be materialized from target '{target}'"
		))),
	}
}

fn describe_directory(
	index: &Index,
	normalized: &str,
	resolved: &str,
	offset: Option<u64>,
	limit: Option<u64>,
) -> Result<ArchiveReply, HelperError> {
	let mut items = index.list_directory(normalized, resolved)?;
	let offset = offset.unwrap_or(1);
	if offset > 1 {
		let skip = usize::try_from(offset - 1).unwrap_or(usize::MAX);
		items = items.into_iter().skip(skip).collect();
	}
	let total = items.len() as u64;
	let effective = limit.filter(|value| *value > 0).unwrap_or(LIST_DEFAULT);
	let shown = effective.min(LIST_CAP);
	let reached = if total >= effective {
		Some(effective)
	} else if total > shown {
		Some(shown)
	} else {
		None
	};
	items.truncate(usize::try_from(shown).unwrap_or(usize::MAX));
	Ok(ArchiveReply::Dir {
		entries: items,
		limit: reached,
	})
}

// ---------------------------------------------------------------------------
// ZIP
// ---------------------------------------------------------------------------

fn le_u64(bytes: &[u8], offset: usize) -> u64 {
	u64::from_le_bytes([
		bytes[offset],
		bytes[offset + 1],
		bytes[offset + 2],
		bytes[offset + 3],
		bytes[offset + 4],
		bytes[offset + 5],
		bytes[offset + 6],
		bytes[offset + 7],
	])
}

/// Rejects a classic ZIP end record whose central directory is huge or lies
/// outside the file before `zip` can allocate the index. ZIP64 sentinels are
/// checked again after the crate resolves the central directory start.
fn zip_precheck(file: &mut File, length: u64) -> Result<(), HelperError> {
	const EOCD: &[u8; 4] = b"PK\x05\x06";
	if length < 22 {
		return Ok(());
	}
	let tail_len = length.min(22 + u64::from(u16::MAX)) as usize;
	let start = length - tail_len as u64;
	let mut tail = vec![0_u8; tail_len];
	file.seek(SeekFrom::Start(start))
		.and_then(|_| file.read_exact(&mut tail))
		.map_err(|error| HelperError::Message(format!("Cannot inspect ZIP archive: {error}")))?;
	let Some(position) = tail
		.windows(4)
		.rposition(|window| window == &EOCD[..])
	else {
		return Ok(());
	};
	if position + 22 > tail.len() {
		return Ok(());
	}
	let comment_len = usize::from(u16::from_le_bytes([
		tail[position + 20],
		tail[position + 21],
	]));
	let record_start = start + position as u64;
	if record_start + 22 + comment_len as u64 > length {
		return Ok(());
	}
	let entries = u16::from_le_bytes([tail[position + 10], tail[position + 11]]);
	let directory_size = u32::from_le_bytes([
		tail[position + 12],
		tail[position + 13],
		tail[position + 14],
		tail[position + 15],
	]);
	let directory_offset = u32::from_le_bytes([
		tail[position + 16],
		tail[position + 17],
		tail[position + 18],
		tail[position + 19],
	]);
	if entries == u16::MAX || directory_size == u32::MAX || directory_offset == u32::MAX {
		// ZIP64 stores the real counts and directory bounds in a record found
		// through the 20-byte locator immediately before the classic end record.
		if position >= 20 {
			let locator = &tail[position - 20..position];
			if locator[..4] == *b"PK\x06\x07" {
				let eocd64_offset = le_u64(locator, 8);
				if file.seek(SeekFrom::Start(eocd64_offset)).is_ok() {
					let mut record = [0_u8; 56];
					if file.read_exact(&mut record).is_ok()
						&& record[..4] == *b"PK\x06\x06"
					{
						let total_entries = le_u64(&record, 32);
						let cd_size = le_u64(&record, 40);
						let cd_offset = le_u64(&record, 48);
						if total_entries > MAX_ENTRIES as u64 {
							return Err(too_many_entries());
						}
						if cd_size > MAX_INDEX_BYTES {
							return Err(HelperError::Message(format!(
								"Archive central directory is too large ({cd_size} > {MAX_INDEX_BYTES} limit)"
							)));
						}
						if cd_offset.saturating_add(cd_size) > length {
							return Err(HelperError::Message(
								"Invalid ZIP archive: central directory is out of range".to_owned(),
							));
						}
					}
				}
			}
		}
		return Ok(());
	}
	if u64::from(directory_size) > MAX_INDEX_BYTES {
		return Err(HelperError::Message(format!(
			"Archive central directory is too large ({directory_size} > {MAX_INDEX_BYTES} limit)"
		)));
	}
	if u64::from(directory_offset) + u64::from(directory_size) > length {
		return Err(HelperError::Message(
			"Invalid ZIP archive: central directory is out of range".to_owned(),
		));
	}
	Ok(())
}

fn read_zip_archive(
	path: &Path,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	let mut file = File::open(path).map_err(|error| open_error(path, error))?;
	let length = file
		.metadata()
		.map_err(|error| open_error(path, error))?
		.len();
	zip_precheck(&mut file, length)?;
	let mut archive = zip::ZipArchive::new(file)
		.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
	// ZIP64 can move the central directory start independently of the classic
	// end record, so cap the resolved index span as well.
	let index_span = length.saturating_sub(archive.central_directory_start());
	if index_span > MAX_INDEX_BYTES {
		return Err(HelperError::Message(format!(
			"Archive central directory is too large ({index_span} > {MAX_INDEX_BYTES} limit)"
		)));
	}
	if archive.len() > MAX_ENTRIES {
		return Err(too_many_entries());
	}
	let mut index = Index::default();
	let mut symlinks: Vec<(String, usize)> = Vec::new();
	for number in 0..archive.len() {
		if token.is_cancelled() {
			return Err(HelperError::Cancelled);
		}
		let file = archive
			.by_index_data(number)
			.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
		if file.encrypted() {
			let name = file.name().map_or_else(|_| String::new(), |name| name.into_owned());
			return Err(HelperError::Message(format!(
				"Encrypted ZIP member '{name}' is not supported"
			)));
		}
		let name = file
			.name()
			.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?
			.into_owned();
		check_path_bytes(&name, "member path")?;
		let Some(normalized) = normalize_entry(&name) else {
			continue;
		};
		if file.size() > MAX_MEMBER_BYTES {
			return Err(HelperError::Message(format!(
				"Archive member '{name}' is too large to extract in memory (> {} limit)",
				MAX_MEMBER_BYTES
			)));
		}
		let is_dir = file.is_dir()
			|| name.ends_with('/')
			|| name.ends_with('\\')
			|| (file.external_attributes() & 0x10) != 0;
		let is_symlink = file.is_symlink() && !is_dir;
		let entry = if is_dir {
			Entry::dir()
		} else {
			Entry::file(file.size(), Source::Zip { index: number })
		};
		if index.upsert(normalized.clone(), entry) && is_symlink {
			symlinks.push((normalized, number));
		}
	}
	for (normalized, number) in symlinks {
		if token.is_cancelled() {
			return Err(HelperError::Cancelled);
		}
		let still_symlink = index.entries.get(&normalized).is_some_and(|entry| {
			matches!(
				&entry.kind,
				EntryKind::File(Source::Zip { index }) if *index == number
			)
		});
		if !still_symlink {
			continue;
		}
		let file = archive
			.by_index_data(number)
			.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
		if file.size() > MAX_PATH_BYTES as u64 {
			return Err(HelperError::Message(format!(
				"Archive symlink target exceeds {MAX_PATH_BYTES} bytes"
			)));
		}
		let target_size = file.size();
		drop(file);
		let bytes = read_zip_source(&mut archive, number, &normalized, target_size, token)?;
		let target = String::from_utf8(bytes).map_err(|_| {
			HelperError::Message(
				"Failed to read ZIP archive: symlink target is not UTF-8".to_string(),
			)
		})?;
		check_path_bytes(&target, "link target")?;
		let (target, followable) = split_link_target(&normalized, &target);
		if let Some(entry) = index.entries.get_mut(&normalized) {
			entry.size = 0;
			entry.kind = EntryKind::Link { target, followable };
		}
	}
	index.ensure_parent_directories()?;
	respond(&index, member, offset, limit, |source, label, size| match source {
		Source::Zip { index } => read_zip_source(&mut archive, *index, label, size, token),
		Source::Buffer(bytes) => Ok(bytes.clone()),
		_ => Err(HelperError::Message(format!(
			"Archive member '{label}' has unsupported storage"
		))),
	})
}

/// Applies the crate's local-header consistency checks for a member whose
/// codec we decode outside `zip`. Duplicate-name archives are left alone so
/// index-based member lookup keeps working.
fn validate_zip_member(
	archive: &mut zip::ZipArchive<File>,
	number: usize,
) -> Result<(), HelperError> {
	if archive.has_duplicate_names() {
		return Ok(());
	}
	let options = zip::ZipReadOptions::new().enforce_header_consistency(true);
	match archive.by_index_with_options(number, options) {
		Ok(file) => drop(file),
		Err(
			zip::result::ZipError::CompressionMethodNotSupported(_)
			| zip::result::ZipError::UnsupportedArchive(_),
		) => {},
		Err(error) => {
			return Err(HelperError::Message(format!(
				"Not a valid ZIP archive: {error}"
			)));
		},
	}
	Ok(())
}

fn read_zip_source(
	archive: &mut zip::ZipArchive<File>,
	number: usize,
	label: &str,
	size: u64,
	token: &CancellationToken,
) -> Result<Vec<u8>, HelperError> {
	let file = archive
		.by_index_data(number)
		.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
	if file.encrypted() {
		return Err(HelperError::Message(format!(
			"Encrypted ZIP member '{label}' is not supported"
		)));
	}
	if file.size() > MAX_MEMBER_BYTES || file.compressed_size() > MAX_MEMBER_BYTES {
		return Err(HelperError::Message(format!(
			"Archive member '{label}' is too large to extract in memory (> {} limit)",
			MAX_MEMBER_BYTES
		)));
	}
	if file.compression() == zip::CompressionMethod::BZIP2 {
		let expected_size = file.size();
		let compressed_size = file.compressed_size();
		let expected_crc = file.crc32();
		drop(file);
		validate_zip_member(archive, number)?;
		let mut raw = archive
			.by_index_raw(number)
			.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
		let payload = read_member_limited(
			&mut raw,
			label,
			MAX_MEMBER_BYTES as usize,
			token,
		)?;
		if payload.len() as u64 != compressed_size {
			return Err(HelperError::Message(format!(
				"Archive member '{label}' is truncated ({} of {} compressed bytes)",
				payload.len(),
				compressed_size
			)));
		}
		let mut decoder = bzip2_rs::DecoderReader::new(Cursor::new(payload));
		let bytes = read_member_limited(&mut decoder, label, MAX_MEMBER_BYTES as usize, token)?;
		if bytes.len() as u64 != expected_size || bytes.len() as u64 != size {
			return Err(HelperError::Message(format!(
				"Archive member '{label}' is truncated ({} of {} bytes)",
				bytes.len(),
				expected_size
			)));
		}
		if crc32(&bytes) != expected_crc {
			return Err(HelperError::Message(format!(
				"Archive member '{label}' is corrupt (CRC mismatch)"
			)));
		}
		return Ok(bytes);
	}
	drop(file);
	let mut file = archive
		.by_index(number)
		.map_err(|error| HelperError::Message(format!("Not a valid ZIP archive: {error}")))?;
	read_member_limited(&mut file, label, MAX_MEMBER_BYTES as usize, token)
}

// ---------------------------------------------------------------------------
// tar
// ---------------------------------------------------------------------------

fn read_tar_file(
	path: &Path,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	let metadata = std::fs::metadata(path).map_err(|error| open_error(path, error))?;
	if metadata.len() > MAX_MEMORY_BYTES as u64 {
		return Err(HelperError::Message(format!(
			"Archive is too large to read in memory ({} > {} limit)",
			metadata.len(),
			MAX_MEMORY_BYTES
		)));
	}
	let file = File::open(path).map_err(|error| open_error(path, error))?;
	read_tar_archive(file, member, offset, limit, token)
}

fn read_tar_archive<R: Read + Seek>(
	reader: R,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	let mut archive = tar::Archive::new(reader);
	let mut index = Index::default();
	let mut hardlinks: Vec<(String, String)> = Vec::new();
	{
		let mut entries = archive.entries_with_seek().map_err(|error| {
			HelperError::Message(format!("Not a valid tar archive: {error}"))
		})?;
		let mut count = 0usize;
		for entry in &mut entries {
			if token.is_cancelled() {
				return Err(HelperError::Cancelled);
			}
			count += 1;
			if count > MAX_ENTRIES {
				return Err(too_many_entries());
			}
			let mut entry = entry
				.map_err(|error| HelperError::Message(format!("Not a valid tar archive: {error}")))?;
			let raw_name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
			check_path_bytes(&raw_name, "member path")?;
			let Some(normalized) = normalize_entry(&raw_name) else {
				continue;
			};
			let kind = entry.header().entry_type();
			if kind.is_character_special() || kind.is_block_special() || kind.is_fifo() {
				return Err(HelperError::Message(format!(
					"Archive member '{normalized}' is a device or FIFO and cannot be read"
				)));
			}
			if kind.is_gnu_sparse() {
				return Err(HelperError::Message(format!(
					"Archive member '{normalized}' is a sparse file and cannot be read"
				)));
			}
			if let Ok(Some(extensions)) = entry.pax_extensions()
				&& extensions
					.flatten()
					.any(|extension| extension.key_bytes().starts_with(b"GNU.sparse."))
			{
				return Err(HelperError::Message(format!(
					"Archive member '{normalized}' is a sparse file and cannot be read"
				)));
			}
			if kind.is_dir() {
				index.upsert(normalized, Entry::dir());
				continue;
			}
			if kind.is_symlink() {
				let raw_target = entry
					.link_name_bytes()
					.map_or_else(String::new, |bytes| String::from_utf8_lossy(&bytes).into_owned());
				check_path_bytes(&raw_target, "link target")?;
				let (target, followable) = split_link_target(&normalized, &raw_target);
				index.upsert(
					normalized,
					Entry {
						kind: EntryKind::Link { target, followable },
						size: 0,
					},
				);
				continue;
			}
			if kind.is_hard_link() {
				let raw_target = entry
					.link_name_bytes()
					.map_or_else(String::new, |bytes| String::from_utf8_lossy(&bytes).into_owned());
				let Some(target) = normalize_entry(&raw_target) else {
					return Err(HelperError::Message(format!(
						"Archive hard link '{normalized}' has an invalid target"
					)));
				};
				index.upsert(
					normalized.clone(),
					Entry::file(
						0,
						Source::HardLink {
							target: target.clone(),
						},
					),
				);
				hardlinks.push((normalized, target));
				continue;
			}
			if kind.is_file() || kind.is_contiguous() {
				let size = entry.size();
				if size > MAX_MEMBER_BYTES {
					return Err(HelperError::Message(format!(
						"Archive member '{normalized}' is too large to extract in memory (> {} limit)",
						MAX_MEMBER_BYTES
					)));
				}
				let position = entry.raw_file_position();
				index.upsert(normalized, Entry::file(size, Source::Tar { position }));
			}
		}
	}
	resolve_hardlinks(&mut index, &hardlinks)?;
	index.ensure_parent_directories()?;
	let mut reader = archive.into_inner();
	respond(&index, member, offset, limit, |source, label, size| match source {
		Source::Tar { position } => {
			reader
				.seek(SeekFrom::Start(*position))
				.map_err(|error| HelperError::Message(format!("Archive is truncated or corrupt: {error}")))?;
			let mut limited = reader.by_ref().take(size);
			let bytes =
				read_member_limited(&mut limited, label, MAX_MEMBER_BYTES as usize, token)?;
			if bytes.len() as u64 != size {
				return Err(HelperError::Message(format!(
					"Archive member '{label}' is truncated ({} of {} bytes)",
					bytes.len(),
					size
				)));
			}
			Ok(bytes)
		},
		Source::Buffer(bytes) => Ok(bytes.clone()),
		Source::HardLink { target } => Err(HelperError::Message(format!(
			"Archive hard link '{label}' targets unresolved member '{target}'"
		))),
		_ => Err(HelperError::Message(format!(
			"Archive member '{label}' has unsupported storage"
		))),
	})
}

fn resolve_hardlinks(
	index: &mut Index,
	hardlinks: &[(String, String)],
) -> Result<(), HelperError> {
	let mut pending = hardlinks.to_vec();
	while !pending.is_empty() {
		let mut remaining = Vec::new();
		let mut progressed = false;
		for (path, target) in pending {
			let Some(target_entry) = index.entries.get(&target).cloned() else {
				remaining.push((path, target));
				continue;
			};
			if target_entry.is_dir() {
				return Err(HelperError::Message(format!(
					"Archive hard link '{path}' targets directory '{target}'"
				)));
			}
			if matches!(&target_entry.kind, EntryKind::File(Source::HardLink { .. })) {
				remaining.push((path, target));
				continue;
			}
			let kind = target_entry.kind.clone();
			if let Some(entry) = index.entries.get_mut(&path) {
				entry.size = target_entry.size;
				entry.kind = kind;
				progressed = true;
			}
		}
		if !progressed {
			let (path, target) = remaining
				.first()
				.cloned()
				.unwrap_or_else(|| (String::new(), String::new()));
			return Err(HelperError::Message(format!(
				"Archive hard link '{path}' targets missing member '{target}'"
			)));
		}
		pending = remaining;
	}
	Ok(())
}

// ---------------------------------------------------------------------------
// 7z
// ---------------------------------------------------------------------------

fn sevenz_precheck(path: &Path) -> Result<(), HelperError> {
	// Keep precheck as a fast guard before `sevenz_rust2::ArchiveReader`
	// seeks and allocates header buffers up to `memory_limit_kb`.
	const MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
	let mut file = File::open(path).map_err(|error| open_error(path, error))?;
	let length = file
		.metadata()
		.map_err(|error| open_error(path, error))?
		.len();
	if length < 32 {
		return Ok(());
	}
	let mut header = [0_u8; 32];
	if file.read_exact(&mut header).is_err() {
		return Ok(());
	}
	if header[..6] != MAGIC {
		return Ok(());
	}
	let next_offset = u64::from_le_bytes([
		header[12], header[13], header[14], header[15], header[16], header[17], header[18],
		header[19],
	]);
	let next_size = u64::from_le_bytes([
		header[20], header[21], header[22], header[23], header[24], header[25], header[26],
		header[27],
	]);
	if next_size > MAX_INDEX_BYTES {
		return Err(HelperError::Message(format!(
			"Invalid 7z archive: next header size {next_size} > {MAX_INDEX_BYTES} limit"
		)));
	}
	if 32_u64
		.saturating_add(next_offset)
		.saturating_add(next_size)
		> length
	{
		return Err(HelperError::Message(
			"Invalid 7z archive: next header is outside the file".to_owned(),
		));
	}
	Ok(())
}

fn read_sevenz_archive(
	path: &Path,
	member: &str,
	offset: Option<u64>,
	limit: Option<u64>,
	token: &CancellationToken,
) -> Result<ArchiveReply, HelperError> {
	sevenz_precheck(path)?;
	let file = File::open(path).map_err(|error| open_error(path, error))?;
	let memory_limit_kb = usize::try_from(MAX_MEMORY_BYTES / 1024).unwrap_or(usize::MAX);
	let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
		file,
		sevenz_rust2::Password::empty(),
		memory_limit_kb,
	)
	.map_err(|error| HelperError::Message(format!("Not a valid 7z archive: {error}")))?;
	if reader.archive().files.len() > MAX_ENTRIES {
		return Err(too_many_entries());
	}
	let mut index = Index::default();
	for source in &reader.archive().files {
		if token.is_cancelled() {
			return Err(HelperError::Cancelled);
		}
		if source.is_anti_item() {
			continue;
		}
		let name = source.name().to_string();
		check_path_bytes(&name, "member path")?;
		let Some(normalized) = normalize_entry(&name) else {
			continue;
		};
		if source.is_directory() {
			index.upsert(normalized, Entry::dir());
			continue;
		}
		if source.size() > MAX_MEMBER_BYTES {
			return Err(HelperError::Message(format!(
				"Archive member '{name}' is too large to extract in memory (> {} limit)",
				MAX_MEMBER_BYTES
			)));
		}
		index.upsert(
			normalized,
			Entry::file(
				source.size(),
				Source::SevenZ {
					name,
				},
			),
		);
	}
	index.ensure_parent_directories()?;
	respond(&index, member, offset, limit, |source, label, size| match source {
		Source::SevenZ { name } => read_sevenz_source(&mut reader, name, label, size, token),
		Source::Buffer(bytes) => Ok(bytes.clone()),
		_ => Err(HelperError::Message(format!(
			"Archive member '{label}' has unsupported storage"
		))),
	})
}

fn read_sevenz_source(
	reader: &mut sevenz_rust2::ArchiveReader<File>,
	name: &str,
	label: &str,
	size: u64,
	token: &CancellationToken,
) -> Result<Vec<u8>, HelperError> {
	let mut data = None;
	let outcome = reader.for_each_entries(|entry, input| {
		if entry.name() != name {
			return Ok(true);
		}
		let bytes = read_member_limited(input, label, MAX_MEMBER_BYTES as usize, token).map_err(
			|error| {
				sevenz_rust2::Error::Other(std::borrow::Cow::Owned(match error {
					HelperError::Cancelled => "cancelled".to_string(),
					HelperError::Message(message) => message,
				}))
			},
		)?;
		data = Some(bytes);
		Ok(false)
	});
	if token.is_cancelled() {
		return Err(HelperError::Cancelled);
	}
	outcome.map_err(|error| {
		HelperError::Message(format!(
			"Archive member '{label}' is truncated or corrupt: {error}"
		))
	})?;
	let Some(bytes) = data else {
		return Err(HelperError::Message(format!(
			"Archive member '{label}' could not be read"
		)));
	};
	if bytes.len() as u64 != size {
		return Err(HelperError::Message(format!(
			"Archive member '{label}' is truncated ({} of {} bytes)",
			bytes.len(),
			size
		)));
	}
	Ok(bytes)
}

// ---------------------------------------------------------------------------
// Compressed single streams
// ---------------------------------------------------------------------------

fn decompress_gzip(path: &Path, token: &CancellationToken) -> Result<Vec<u8>, HelperError> {
	let file = File::open(path).map_err(|error| open_error(path, error))?;
	let mut decoder = flate2::read::MultiGzDecoder::new(file);
	read_stream_limited(&mut decoder, token)
}

fn decompress_bzip2(path: &Path, token: &CancellationToken) -> Result<Vec<u8>, HelperError> {
	let file = File::open(path).map_err(|error| open_error(path, error))?;
	let mut decoder = bzip2_rs::DecoderReader::new(file);
	read_stream_limited(&mut decoder, token)
}

fn xz_check_header(file: &mut File) -> Result<(), HelperError> {
	const MAGIC: [u8; 6] = [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00];
	let mut header = [0_u8; 12];
	if file.read_exact(&mut header).is_err() {
		return Ok(());
	}
	if header[..6] != MAGIC {
		return Ok(());
	}
	let mut size = [0_u8; 1];
	if file.read_exact(&mut size).is_err() || size[0] == 0 {
		return Ok(());
	}
	let header_len = (usize::from(size[0]) + 1) * 4;
	if header_len < 8 {
		return Ok(());
	}
	let mut block = vec![0_u8; header_len];
	block[0] = size[0];
	if file.read_exact(&mut block[1..]).is_err() {
		return Ok(());
	}
	let flags = block[1];
	let mut position = 2usize;
	if flags & 0x40 != 0 {
		let _ = xz_multibyte(&block, &mut position)?;
	}
	if flags & 0x80 != 0 {
		let uncompressed = xz_multibyte(&block, &mut position)?;
		if uncompressed > MAX_MEMORY_BYTES as u64 {
			return Err(memory_limit_error(None, MAX_MEMORY_BYTES));
		}
	}
	let filters = usize::from(flags & 0x03) + 1;
	for _ in 0..filters {
		let id = xz_multibyte(&block, &mut position)?;
		let props_len = usize::try_from(xz_multibyte(&block, &mut position)?)
			.map_err(|_| xz_header_error())?;
		let end = position
			.checked_add(props_len)
			.filter(|end| *end <= block.len())
			.ok_or_else(xz_header_error)?;
		let props = &block[position..end];
		position = end;
		if id != 0x21 {
			continue;
		}
		let Some(&property) = props.first() else {
			return Err(xz_header_error());
		};
		let dict = if property == 40 {
			4_u64 * 1024 * 1024 * 1024
		} else if property < 40 {
			(2_u64 | u64::from(property & 1)) << (u32::from(property) / 2 + 11)
		} else {
			return Err(xz_header_error());
		};
		if dict > LZMA_MEMLIMIT as u64 {
			return Err(HelperError::Message(format!(
				"Archive is too large to read in memory: XZ dictionary {dict} > {LZMA_MEMLIMIT} limit"
			)));
		}
	}
	Ok(())
}

fn xz_multibyte(data: &[u8], position: &mut usize) -> Result<u64, HelperError> {
	let mut value = 0_u64;
	for index in 0..9 {
		let Some(&byte) = data.get(*position) else {
			return Err(xz_header_error());
		};
		*position += 1;
		value |= u64::from(byte & 0x7F) << (index * 7);
		if byte & 0x80 == 0 {
			return Ok(value);
		}
	}
	Err(xz_header_error())
}

fn xz_header_error() -> HelperError {
	HelperError::Message("Archive is truncated or corrupt: invalid XZ block header".to_owned())
}

fn decompress_xz(path: &Path, token: &CancellationToken) -> Result<Vec<u8>, HelperError> {
	// ponytail: lzma-rs 0.3 buffers one block in tmpbuf and ignores LZMA2
	// dictionary limits across blocks; switch to streaming/liblzma if untrusted
	// remote `.xz` streams are added.
	let mut file = File::open(path).map_err(|error| open_error(path, error))?;
	let length = file
		.metadata()
		.map_err(|error| open_error(path, error))?
		.len();
	if length > MAX_MEMORY_BYTES as u64 {
		return Err(memory_limit_error(None, MAX_MEMORY_BYTES));
	}
	xz_check_header(&mut file)?;
	file.seek(SeekFrom::Start(0))
		.map_err(|error| HelperError::Message(format!("Archive could not be read: {error}")))?;
	let mut input = BufReader::new(file);
	let mut writer = LimitedWriter::new(MAX_MEMORY_BYTES, token);
	match lzma_rs::xz_decompress(&mut input, &mut writer) {
		Ok(()) => Ok(writer.into_inner()),
		Err(error) => {
			if token.is_cancelled() {
				Err(HelperError::Cancelled)
			} else if writer.exceeded {
				Err(memory_limit_error(None, MAX_MEMORY_BYTES))
			} else {
				Err(HelperError::Message(format!(
					"Archive is truncated or corrupt: {error}"
				)))
			}
		},
	}
}

fn decompress_lzma(path: &Path, token: &CancellationToken) -> Result<Vec<u8>, HelperError> {
	let file = File::open(path).map_err(|error| open_error(path, error))?;
	let mut input = BufReader::new(file);
	let mut writer = LimitedWriter::new(MAX_MEMORY_BYTES, token);
	let options = lzma_rs::decompress::Options {
		memlimit: Some(LZMA_MEMLIMIT),
		..Default::default()
	};
	match lzma_rs::lzma_decompress_with_options(&mut input, &mut writer, &options) {
		Ok(()) => Ok(writer.into_inner()),
		Err(error) => {
			if token.is_cancelled() {
				Err(HelperError::Cancelled)
			} else if writer.exceeded {
				Err(memory_limit_error(None, MAX_MEMORY_BYTES))
			} else {
				Err(HelperError::Message(format!(
					"Archive is truncated or corrupt: {error}"
				)))
			}
		},
	}
}

fn decompress_zstd(path: &Path, token: &CancellationToken) -> Result<Vec<u8>, HelperError> {
	let mut file = File::open(path).map_err(|error| open_error(path, error))?;
	let length = file
		.metadata()
		.map_err(|error| open_error(path, error))?
		.len();
	let mut output = Vec::new();
	loop {
		if token.is_cancelled() {
			return Err(HelperError::Cancelled);
		}
		let position = file
			.stream_position()
			.map_err(|error| HelperError::Message(format!("Archive could not be read: {error}")))?;
		if position >= length {
			return Ok(output);
		}
		let mut decoder =
			ruzstd::decoding::StreamingDecoder::new(&mut file).map_err(|error| {
				HelperError::Message(format!("Archive is truncated or corrupt: {error}"))
			})?;
		let chunk = read_stream_limited(&mut decoder, token)?;
		drop(decoder);
		let next = output
			.len()
			.checked_add(chunk.len())
			.unwrap_or(usize::MAX);
		if next > MAX_MEMORY_BYTES {
			return Err(memory_limit_error(None, MAX_MEMORY_BYTES));
		}
		output.extend_from_slice(&chunk);
		let after = file
			.stream_position()
			.map_err(|error| HelperError::Message(format!("Archive could not be read: {error}")))?;
		if after <= position {
			return Err(HelperError::Message(
				"Archive is truncated or corrupt: zstd decoder made no progress".to_string(),
			));
		}
	}
}

struct LimitedWriter<'a> {
	data:     Vec<u8>,
	cap:      usize,
	token:    &'a CancellationToken,
	exceeded: bool,
}

impl<'a> LimitedWriter<'a> {
	fn new(cap: usize, token: &'a CancellationToken) -> Self {
		Self {
			data: Vec::new(),
			cap,
			token,
			exceeded: false,
		}
	}

	fn into_inner(self) -> Vec<u8> {
		self.data
	}
}

impl Write for LimitedWriter<'_> {
	fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
		if self.token.is_cancelled() {
			return Err(std::io::Error::new(
				std::io::ErrorKind::Interrupted,
				"cancelled",
			));
		}
		let Some(next) = self.data.len().checked_add(buffer.len()) else {
			self.exceeded = true;
			return Err(std::io::Error::new(
				std::io::ErrorKind::InvalidData,
				"archive exceeds memory limit",
			));
		};
		if next > self.cap {
			self.exceeded = true;
			return Err(std::io::Error::new(
				std::io::ErrorKind::InvalidData,
				"archive exceeds memory limit",
			));
		}
		self.data.extend_from_slice(buffer);
		Ok(buffer.len())
	}

	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

// ---------------------------------------------------------------------------
// Shared format utilities
// ---------------------------------------------------------------------------

fn looks_tar(data: &[u8]) -> bool {
	if data.len() < TAR_BLOCK {
		return false;
	}
	let header = &data[..TAR_BLOCK];
	if header.iter().all(|byte| *byte == 0) {
		return true;
	}
	if header[..100].iter().take_while(|byte| **byte != 0).count() == 0 {
		return false;
	}
	let mut field = String::new();
	for byte in &header[148..156] {
		if *byte != 0 {
			field.push(char::from(*byte));
		}
	}
	let field = field.trim();
	let field = if field.is_empty() { "0" } else { field };
	let Ok(expected) = u64::from_str_radix(field, 8) else {
		return false;
	};
	let unsigned = header[..148]
		.iter()
		.map(|byte| u64::from(*byte))
		.sum::<u64>()
		.wrapping_add(8 * u64::from(b' '))
		.wrapping_add(
			header[156..]
				.iter()
				.map(|byte| u64::from(*byte))
				.sum::<u64>(),
		);
	let signed = header[..148]
		.iter()
		.map(|byte| i64::from(*byte as i8))
		.sum::<i64>()
		.saturating_add(8 * i64::from(b' '))
		.saturating_add(
			header[156..]
				.iter()
				.map(|byte| i64::from(*byte as i8))
				.sum::<i64>(),
		);
	expected == unsigned || i64::try_from(expected) == Ok(signed)
}

fn stem_name(path: &Path) -> String {
	let raw = path.to_string_lossy().replace('\\', "/");
	let base = raw.rsplit('/').next().unwrap_or_default().to_string();
	if base.is_empty() {
		return "data".to_string();
	}
	let lower = base.to_ascii_lowercase();
	let mut best: Option<&str> = None;
	for &extension in STEM_EXTENSIONS {
		if base.len() >= extension.len() + 1
			&& lower.ends_with(&format!(".{extension}"))
			&& best.is_none_or(|current| extension.len() > current.len())
		{
			best = Some(extension);
		}
	}
	if let Some(extension) = best {
		base[..base.len() - extension.len() - 1].to_string()
	} else {
		base
	}
}

fn open_error(path: &Path, error: std::io::Error) -> HelperError {
	HelperError::Message(format!(
		"Cannot read archive '{}': {error}",
		path.display()
	))
}

fn crc32(data: &[u8]) -> u32 {
	let mut table = [0u32; 256];
	for (index, slot) in table.iter_mut().enumerate() {
		let mut crc = index as u32;
		for _ in 0..8 {
			crc = if crc & 1 == 0 {
				crc >> 1
			} else {
				(crc >> 1) ^ 0xEDB8_8320
			};
		}
		*slot = crc;
	}
	let mut crc = u32::MAX;
	for byte in data {
		let index = ((crc ^ u32::from(*byte)) & 0xFF) as usize;
		crc = table[index] ^ (crc >> 8);
	}
	!crc
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		io::{Cursor, Write},
		path::{Path, PathBuf},
		sync::atomic::{AtomicU64, Ordering},
	};

	use super::*;

	const BZIP2_MEMBER: &[u8] = b"bzip2 member\n";
	const BZIP2_PAYLOAD: &[u8] = &[
		0x42, 0x5a, 0x68, 0x39, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0x5c, 0x28, 0xb5, 0x84,
		0x00, 0x00, 0x02, 0x59, 0x80, 0x00, 0x10, 0x40, 0x00, 0x10, 0x00, 0x12, 0x22, 0x50,
		0x10, 0x20, 0x00, 0x31, 0x00, 0x30, 0x20, 0x03, 0xd2, 0x14, 0x17, 0x1a, 0x81, 0x4d,
		0xf8, 0xbb, 0x92, 0x29, 0xc2, 0x84, 0x82, 0xe1, 0x45, 0xac, 0x20,
	];
	const SEVENZ_FIXTURE: &[u8] = include_bytes!("testdata/sevenz.7z");
	const TAR_BZ2_FIXTURE: &[u8] = include_bytes!("testdata/simple.tar.bz2");

	struct TempDir(PathBuf);

	impl TempDir {
		fn new() -> Self {
			static NEXT: AtomicU64 = AtomicU64::new(0);
			let path = std::env::temp_dir().join(format!(
				"pi-agent-archive-test-{}-{}",
				std::process::id(),
				NEXT.fetch_add(1, Ordering::Relaxed)
			));
			fs::create_dir_all(&path).expect("create temp directory");
			Self(path)
		}

		fn write(&self, name: &str, data: &[u8]) -> PathBuf {
			let path = self.0.join(name);
			fs::write(&path, data).expect("write archive fixture");
			path
		}
	}

	impl Drop for TempDir {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	fn read(
		format: &str,
		path: &Path,
		member: &str,
	) -> Result<ArchiveReply, HelperError> {
		let token = CancellationToken::new();
		read_native(
			format,
			path.to_str().expect("utf-8 fixture path"),
			member,
			None,
			None,
			&token,
		)
	}

	fn read_page(
		format: &str,
		path: &Path,
		member: &str,
		offset: u64,
		limit: u64,
	) -> Result<ArchiveReply, HelperError> {
		let token = CancellationToken::new();
		read_native(
			format,
			path.to_str().expect("utf-8 fixture path"),
			member,
			Some(offset),
			Some(limit),
			&token,
		)
	}

	fn expect_file(reply: Result<ArchiveReply, HelperError>) -> Vec<u8> {
		match reply {
			Ok(ArchiveReply::File { bytes, .. }) => bytes,
			Ok(_) => panic!("expected a file reply"),
			Err(HelperError::Message(message)) => panic!("archive read failed: {message}"),
			Err(HelperError::Cancelled) => panic!("archive read cancelled"),
		}
	}

	fn expect_dir(reply: Result<ArchiveReply, HelperError>) -> (Vec<ListEntry>, Option<u64>) {
		match reply {
			Ok(ArchiveReply::Dir { entries, limit }) => (entries, limit),
			Ok(_) => panic!("expected a directory reply"),
			Err(HelperError::Message(message)) => panic!("archive listing failed: {message}"),
			Err(HelperError::Cancelled) => panic!("archive listing cancelled"),
		}
	}

	fn expect_error<T>(reply: Result<T, HelperError>, needle: &str) {
		match reply {
			Err(HelperError::Message(message)) => {
				assert!(message.contains(needle), "unexpected message: {message}");
			},
			Err(HelperError::Cancelled) => panic!("unexpected cancellation"),
			Ok(_) => panic!("expected an error"),
		}
	}

	struct ZipSpec<'a> {
		name:     &'a str,
		payload:  &'a [u8],
		original: &'a [u8],
		method:   u16,
		flags:    u16,
		external: u32,
	}

	fn stored<'a>(name: &'a str, data: &'a [u8]) -> ZipSpec<'a> {
		ZipSpec {
			name,
			payload: data,
			original: data,
			method: 0,
			flags: 0,
			external: 0,
		}
	}

	fn zip_bytes(specs: &[ZipSpec<'_>]) -> Vec<u8> {
		let mut out = Vec::new();
		let mut central = Vec::new();
		for spec in specs {
			let offset = u32::try_from(out.len()).expect("zip offset");
			let name_len = u16::try_from(spec.name.len()).expect("zip name");
			let compressed_len = u32::try_from(spec.payload.len()).expect("zip payload");
			let original_len = u32::try_from(spec.original.len()).expect("zip original");
			let crc = crc32(spec.original);
			out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
			out.extend_from_slice(&20_u16.to_le_bytes());
			out.extend_from_slice(&spec.flags.to_le_bytes());
			out.extend_from_slice(&spec.method.to_le_bytes());
			out.extend_from_slice(&0_u16.to_le_bytes());
			out.extend_from_slice(&0_u16.to_le_bytes());
			out.extend_from_slice(&crc.to_le_bytes());
			out.extend_from_slice(&compressed_len.to_le_bytes());
			out.extend_from_slice(&original_len.to_le_bytes());
			out.extend_from_slice(&name_len.to_le_bytes());
			out.extend_from_slice(&0_u16.to_le_bytes());
			out.extend_from_slice(spec.name.as_bytes());
			out.extend_from_slice(spec.payload);

			central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
			central.extend_from_slice(&0x0314_u16.to_le_bytes());
			central.extend_from_slice(&20_u16.to_le_bytes());
			central.extend_from_slice(&spec.flags.to_le_bytes());
			central.extend_from_slice(&spec.method.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&crc.to_le_bytes());
			central.extend_from_slice(&compressed_len.to_le_bytes());
			central.extend_from_slice(&original_len.to_le_bytes());
			central.extend_from_slice(&name_len.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&0_u16.to_le_bytes());
			central.extend_from_slice(&spec.external.to_le_bytes());
			central.extend_from_slice(&offset.to_le_bytes());
			central.extend_from_slice(spec.name.as_bytes());
		}
		let central_offset = u32::try_from(out.len()).expect("central offset");
		let central_size = u32::try_from(central.len()).expect("central size");
		out.extend_from_slice(&central);
		out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
		out.extend_from_slice(&0_u16.to_le_bytes());
		out.extend_from_slice(&0_u16.to_le_bytes());
		out.extend_from_slice(
			&u16::try_from(specs.len())
				.expect("zip entries")
				.to_le_bytes(),
		);
		out.extend_from_slice(
			&u16::try_from(specs.len())
				.expect("zip entries")
				.to_le_bytes(),
		);
		out.extend_from_slice(&central_size.to_le_bytes());
		out.extend_from_slice(&central_offset.to_le_bytes());
		out.extend_from_slice(&0_u16.to_le_bytes());
		out
	}

	struct TarSpec<'a> {
		name: &'a str,
		data: &'a [u8],
		kind: u8,
		link: &'a str,
	}

	fn tar_octal(header: &mut [u8; 512], start: usize, len: usize, value: u64) {
		let text = format!("{value:o}");
		assert!(text.len() < len);
		header[start..start + len].fill(b'0');
		let offset = start + len - 1 - text.len();
		header[offset..offset + text.len()].copy_from_slice(text.as_bytes());
		header[start + len - 1] = 0;
	}

	fn tar_bytes(specs: &[TarSpec<'_>]) -> Vec<u8> {
		let mut out = Vec::new();
		for spec in specs {
			let mut header = [0_u8; 512];
			header[..spec.name.len()].copy_from_slice(spec.name.as_bytes());
			tar_octal(&mut header, 100, 8, 0o644);
			tar_octal(&mut header, 108, 8, 0);
			tar_octal(&mut header, 116, 8, 0);
			tar_octal(&mut header, 124, 12, spec.data.len() as u64);
			tar_octal(&mut header, 136, 12, 0);
			header[156] = spec.kind;
			header[157..157 + spec.link.len()].copy_from_slice(spec.link.as_bytes());
			header[257..263].copy_from_slice(b"ustar\0");
			header[263..265].copy_from_slice(b"00");
			header[148..156].fill(b' ');
			let sum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
			header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
			out.extend_from_slice(&header);
			out.extend_from_slice(spec.data);
			let padding = (512 - spec.data.len() % 512) % 512;
			out.resize(out.len() + padding, 0);
		}
		out.resize(out.len() + 1024, 0);
		out
	}

	fn gzip(data: &[u8]) -> Vec<u8> {
		let mut encoder =
			flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
		encoder.write_all(data).expect("gzip write");
		encoder.finish().expect("gzip finish")
	}

	fn xz(data: &[u8]) -> Vec<u8> {
		let mut output = Vec::new();
		lzma_rs::xz_compress(&mut Cursor::new(data), &mut output).expect("xz compress");
		output
	}

	fn lzma(data: &[u8]) -> Vec<u8> {
		let mut output = Vec::new();
		lzma_rs::lzma_compress(&mut Cursor::new(data), &mut output).expect("lzma compress");
		output
	}

	fn zstd(data: &[u8]) -> Vec<u8> {
		ruzstd::encoding::compress_to_vec(
			Cursor::new(data),
			ruzstd::encoding::CompressionLevel::Uncompressed,
		)
	}

	#[test]
	fn zip_reads_files_and_synthesizes_directories() {
		let dir = TempDir::new();
		let path = dir.write(
			"sample.zip",
			&zip_bytes(&[stored("root.txt", b"root\n"), stored("dir/file.txt", b"nested\n".as_slice())]),
		);
		let (entries, _) = expect_dir(read("zip", &path, ""));
		assert_eq!(
			entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
			vec!["dir", "root.txt"]
		);
		assert!(entries[0].is_dir);
		let (nested, _) = expect_dir(read("zip", &path, "dir"));
		assert_eq!(nested.len(), 1);
		assert_eq!(expect_file(read("zip", &path, "dir/file.txt")), b"nested\n".as_slice());
	}

	#[test]
	fn zip_reads_bzip2_member() {
		let dir = TempDir::new();
		let path = dir.write(
			"bzip.zip",
			&zip_bytes(&[ZipSpec {
				name:     "bzip.txt",
				payload:  BZIP2_PAYLOAD,
				original: BZIP2_MEMBER,
				method:   12,
				flags:    0,
				external: 0,
			}]),
		);
		assert_eq!(expect_file(read("zip", &path, "bzip.txt")), BZIP2_MEMBER);
	}

	#[test]
	fn zip_rejects_encrypted_members() {
		let dir = TempDir::new();
		let mut spec = stored("secret.txt", b"secret\n");
		spec.flags = 1;
		let path = dir.write("secret.zip", &zip_bytes(&[spec]));
		expect_error(read("zip", &path, "secret.txt"), "Encrypted ZIP member");
	}

	#[test]
	fn zip_resolves_symlinks_only_inside_the_index() {
		let dir = TempDir::new();
		let path = dir.write(
			"links.zip",
			&zip_bytes(&[
				stored("target.txt", b"target\n".as_slice()),
				ZipSpec {
					name:     "link.txt",
					payload:  b"target.txt",
					original: b"target.txt",
					method:   0,
					flags:    0,
					external: 0o120777 << 16,
				},
				ZipSpec {
					name:     "escape",
					payload:  b"../../etc/passwd",
					original: b"../../etc/passwd",
					method:   0,
					flags:    0,
					external: 0o120777 << 16,
				},
				stored("../evil.txt", b"evil\n"),
			]),
		);
		assert_eq!(expect_file(read("zip", &path, "link.txt")), b"target\n".as_slice());
		expect_error(read("zip", &path, "escape"), "cannot be materialized");
		let (entries, _) = expect_dir(read("zip", &path, ""));
		assert!(!entries.iter().any(|entry| entry.name.contains("evil")));
		assert!(matches!(
			read("zip", &path, "../evil.txt"),
			Ok(ArchiveReply::NotFound)
		));
	}

	#[test]
	fn zip_directory_listing_paginates() {
		let dir = TempDir::new();
		let path = dir.write(
			"page.zip",
			&zip_bytes(&[
				stored("a.txt", b"a"),
				stored("b.txt", b"b"),
				stored("c.txt", b"c"),
				stored("d.txt", b"d"),
			]),
		);
		let (entries, limit) = expect_dir(read_page("zip", &path, "", 2, 2));
		assert_eq!(
			entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
			vec!["b.txt", "c.txt"]
		);
		assert_eq!(limit, Some(2));
	}

	#[test]
	fn tar_reads_symlinks_and_hardlinks() {
		let dir = TempDir::new();
		let path = dir.write(
			"links.tar",
			&tar_bytes(&[
				TarSpec {
					name: "target.txt",
					data: b"tar target\n".as_slice(),
					kind: b'0',
					link: "",
				},
				TarSpec {
					name: "link.txt",
					data: b"",
					kind: b'2',
					link: "target.txt",
				},
				TarSpec {
					name: "hard.txt",
					data: b"",
					kind: b'1',
					link: "target.txt",
				},
			]),
		);
		assert_eq!(expect_file(read("tar", &path, "link.txt")), b"tar target\n".as_slice());
		assert_eq!(expect_file(read("tar", &path, "hard.txt")), b"tar target\n".as_slice());
	}

	#[test]
	fn tar_rejects_traversal_and_escaping_symlinks() {
		let dir = TempDir::new();
		let path = dir.write(
			"escape.tar",
			&tar_bytes(&[
				TarSpec {
					name: "escape.txt",
					data: b"",
					kind: b'2',
					link: "../../etc/passwd",
				},
				TarSpec {
					name: "../outside.txt",
					data: b"outside\n",
					kind: b'0',
					link: "",
				},
			]),
		);
		expect_error(read("tar", &path, "escape.txt"), "cannot be materialized");
		let (entries, _) = expect_dir(read("tar", &path, ""));
		assert!(!entries.iter().any(|entry| entry.name.contains("outside")));
		assert!(matches!(
			read("tar", &path, "../outside.txt"),
			Ok(ArchiveReply::NotFound)
		));
	}

	#[test]
	fn sevenz_fixture_reads_files() {
		let dir = TempDir::new();
		let path = dir.write("sample.7z", SEVENZ_FIXTURE);
		let (entries, _) = expect_dir(read("7z", &path, ""));
		assert_eq!(
			entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
			vec!["hello.txt", "nested.txt"]
		);
		assert_eq!(expect_file(read("7z", &path, "hello.txt")), b"seven member\n".as_slice());
	}

	#[test]
	fn gzip_bzip2_xz_zstd_and_lzma_single_streams() {
		let dir = TempDir::new();
		let gz = dir.write("note.txt.gz", &gzip(b"gzip data\n".as_slice()));
		assert_eq!(expect_file(read("gz", &gz, "note.txt")), b"gzip data\n".as_slice());
		let bz2 = dir.write("note.txt.bz2", BZIP2_PAYLOAD);
		assert_eq!(expect_file(read("bz2", &bz2, "note.txt")), BZIP2_MEMBER);
		let xz = dir.write("note.txt.xz", &xz(b"xz data\n".as_slice()));
		assert_eq!(expect_file(read("xz", &xz, "note.txt")), b"xz data\n".as_slice());
		let zst = dir.write("note.txt.zst", &zstd(b"zstd data\n".as_slice()));
		assert_eq!(expect_file(read("zst", &zst, "note.txt")), b"zstd data\n".as_slice());
		let lzma = dir.write("note.txt.lzma", &lzma(b"lzma data\n".as_slice()));
		assert_eq!(expect_file(read("lzma", &lzma, "note.txt")), b"lzma data\n".as_slice());
	}

	#[test]
	fn compressed_tar_streams_are_detected() {
		let dir = TempDir::new();
		let tar = tar_bytes(&[TarSpec {
			name: "inside.txt",
			data: b"inside\n".as_slice(),
			kind: b'0',
			link: "",
		}]);
		let gz = dir.write("bundle.tar.gz", &gzip(&tar));
		assert_eq!(expect_file(read("tar.gz", &gz, "inside.txt")), b"inside\n".as_slice());
		let bz2 = dir.write("bundle.tar.bz2", TAR_BZ2_FIXTURE);
		assert_eq!(expect_file(read("tar.bz2", &bz2, "inside.txt")), b"inside\n".as_slice());
		let lzma_tar = dir.write("bundle.tar.lzma", &lzma(&tar));
		assert_eq!(
			expect_file(read("lzma", &lzma_tar, "inside.txt")),
			b"inside\n".as_slice()
		);
		let xz = dir.write("bundle.tar.xz", &xz(&tar));
		assert_eq!(expect_file(read("tar.xz", &xz, "inside.txt")), b"inside\n".as_slice());
		let zst = dir.write("bundle.tar.zst", &zstd(&tar));
		assert_eq!(expect_file(read("tar.zst", &zst, "inside.txt")), b"inside\n".as_slice());
	}

	#[test]
	fn zip_precheck_handles_truncated_eocd_marker() {
		let dir = TempDir::new();
		let mut bytes = vec![0_u8; 30];
		bytes[26..].copy_from_slice(b"PK\x05\x06");
		let path = dir.write("truncated.zip", &bytes);
		let mut file = std::fs::File::open(&path).expect("open truncated zip");
		assert!(zip_precheck(&mut file, 30).is_ok());
	}

	#[test]
	fn zip64_precheck_rejects_oversized_central_directory() {
		let dir = TempDir::new();
		let mut bytes = vec![0_u8; 98];
		bytes[..4].copy_from_slice(b"PK\x06\x06");
		bytes[32..40].copy_from_slice(&1_u64.to_le_bytes());
		bytes[40..48].copy_from_slice(&(MAX_INDEX_BYTES + 1).to_le_bytes());
		bytes[56..60].copy_from_slice(b"PK\x06\x07");
		bytes[64..72].copy_from_slice(&0_u64.to_le_bytes());
		bytes[76..80].copy_from_slice(b"PK\x05\x06");
		bytes[86..88].copy_from_slice(&u16::MAX.to_le_bytes());
		bytes[88..92].copy_from_slice(&u32::MAX.to_le_bytes());
		bytes[92..96].copy_from_slice(&u32::MAX.to_le_bytes());
		let path = dir.write("zip64.zip", &bytes);
		let mut file = std::fs::File::open(&path).expect("open zip64 fixture");
		expect_error(
			zip_precheck(&mut file, bytes.len() as u64),
			"central directory is too large",
		);
	}

	#[test]
	fn xz_rejects_oversized_dictionary_header() {
		let dir = TempDir::new();
		let mut bytes = vec![0_u8; 24];
		bytes[..6].copy_from_slice(b"\xFD7zXZ\x00");
		bytes[12] = 2; // block header length = (2 + 1) * 4
		bytes[13] = 0; // one filter
		bytes[14] = 0x21; // LZMA2
		bytes[15] = 1; // property length
		bytes[16] = 30; // 128 MiB dictionary
		let path = dir.write("huge.xz", &bytes);
		expect_error(
			decompress_xz(&path, &CancellationToken::new()),
			"XZ dictionary",
		);
	}

	#[test]
	fn sevenz_precheck_rejects_bogus_next_header() {
		let dir = TempDir::new();
		let mut header = [0_u8; 32];
		header[..6].copy_from_slice(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]);
		header[20..28].copy_from_slice(&(MAX_INDEX_BYTES + 1).to_le_bytes());
		let huge = dir.write("huge.7z", &header);
		expect_error(sevenz_precheck(&huge), "next header size");

		let mut header = [0_u8; 32];
		header[..6].copy_from_slice(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]);
		header[12..20].copy_from_slice(&1_000_u64.to_le_bytes());
		header[20..28].copy_from_slice(&1_u64.to_le_bytes());
		let outside = dir.write("outside.7z", &header);
		expect_error(sevenz_precheck(&outside), "outside the file");
	}

	#[test]
	fn caps_and_unsupported_backends_are_enforced() {
		let token = CancellationToken::new();
		let mut reader = Cursor::new(vec![0_u8; 8]);
		expect_error(
			read_capped(&mut reader, 4, None, &token),
			"too large to read in memory",
		);
		let mut writer = LimitedWriter::new(4, &token);
		assert!(writer.write_all(&[0_u8; 8]).is_err());
		assert!(writer.exceeded);

		let candidates = parse_candidates("sample.7z:inner");
		assert!(candidates.iter().any(|candidate| {
			candidate.archive_path == "sample.7z"
				&& candidate.sub_path == "inner"
				&& candidate.format == Some("7z")
		}));
		let unsupported = parse_candidates("sample.rar:inner");
		assert!(unsupported.iter().any(|candidate| {
			candidate.unsupported_backend == Some("rar") && candidate.sub_path == "inner"
		}));
		let error = match read_native(
			"rar",
			"sample.rar",
			"",
			None,
			None,
			&CancellationToken::new(),
		) {
			Err(error) => error,
			Ok(_) => panic!("unexpected rar backend"),
		};
		assert!(matches!(error, HelperError::Message(message) if message.contains("no native backend")));
	}
}
