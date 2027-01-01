//! `FileSearch` adapter over `pi-walker` (+ `regex` for grep, `pi-ast` for
//! ast_grep), rooted at the app-private workspace.
//!
//! The bodies are adaptations of the legacy tools:
//! - glob: `GlobTool` in crates/pi-agent/src/tools/mod.rs:4001 (schema
//!   :4004-4014; walker request slope :4160-4190; newest-first ranking by mtime
//!   with the bounded heap, here a full collect + sort + truncate because the
//!   walker `collect` API already materializes entries).
//! - grep: `GrepTool` in crates/pi-agent/src/tools/mod.rs:4372 (schema
//!   :4377-4392; defaults :4410-4450; candidate walk + sorted candidates
//!   :4540-4650; match rendering :4650-4800). Caps are the legacy constants at
//!   :116-122. No PCRE2 (`pi-grep-pattern` is deliberately not used): patterns
//!   compile with the plain `regex` crate exactly like legacy `RegexBuilder`
//!   usage at :4420-4432; lookaround patterns fail as invalid-regex errors
//!   instead of matching.
//! - ast_grep: plain path of `run_ast_grep` in
//!   crates/pi-agent/src/tools/ast_grep.rs (schema there; match loop and dedupe
//!   `collect_deduped_matches`; `*LINE|text` rendering in `render_matches`
//!   without hashline tags). The snapshot sink is disabled
//!   (`AstGrepTool::new()` plain path): no hashline tags, no display frames.
//!   Grouped directory output is simplified to one `path:` header per file
//!   instead of the legacy path-tree folding.
//!
//! ast_grep/ast_edit candidates come from an unranked walk (no pattern for
//! ast_grep, filtered through `pi_ast::ops::is_supported_file` so grammars
//! compiled out by the `android-grammars` feature set are never parsed),
//! read with the legacy 4 MiB cap. ast_grep additionally caps supported
//! candidates at 2000 files (legacy ast walk is unbounded; the cap bounds
//! tree-sitter work per call — a deliberate slice limit, like grep's).

use std::{
	collections::{BTreeMap, BinaryHeap, HashMap, HashSet},
	fs,
	io::Read,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use aragent_engine::{
	ApiError, AstEditFilePreview, AstEditPreview, AstGrepOutput, CancelSignal, ErrorCode,
	FileSearch, GlobOutput, GrepOutput, GrepRequest, Result, stable_text_hash,
};
use async_trait::async_trait;
use pi_ast::ops::{
	AstMatch, CompiledRewrite, Pattern, SourceAst, collect_matches_in, collect_matches_limited_in,
	compile_rewrite_rules, compile_search_patterns, is_supported_file, parse_source,
	resolve_language, rewrite_source, tree_has_parse_error,
};
use pi_walker::{
	CollectedEntry, CompiledWalkGlob, DirectoryErrorMode, EmptyRecheck, FollowLinks, WalkDetail,
	WalkError, WalkFilter, WalkOrder, WalkRank, WalkRequest,
};

use crate::paths::{AbsPath, ContainError, ContainedRoot};

/// Legacy caps (crates/pi-agent/src/tools/mod.rs:116-122).
const MAX_GREP_FILES: usize = 2000;
const MAX_GREP_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GREP_MATCHES: usize = 100;
/// Per-file match budget for multi-file grep (OMP grep.ts: 20 matches/file
/// across files so one hot file cannot starve the total limit).
const MAX_GREP_MATCHES_PER_FILE: usize = 20;
const MAX_GREP_OUTPUT_BYTES: usize = 32 * 1024;

/// Capped-grep truncation notice; Kotlin matches this exact string
/// (`GREP_OUTPUT_TRUNCATED_MARKER`) — keep both sides in sync.
pub(crate) const GREP_OUTPUT_TRUNCATED_MARKER: &str = "[grep output truncated]";
const MAX_GREP_LINE_CHARS: usize = 200;
/// Legacy grep context clamp (crates/pi-agent/src/tools/mod.rs:4415
/// `.min(20)`).
const MAX_GREP_CONTEXT: usize = 20;
/// Legacy ast_grep parse-error cap (crates/pi-agent/src/tools/ast_grep.rs
/// MAX_PARSE_ERRORS); the match window limit arrives per call.
const MAX_PARSE_ERRORS: usize = 20;
/// Slice cap on ast_grep candidates actually parsed (see module docs).
const MAX_AST_FILES: usize = 2000;
/// Per-file read cap for ast_grep, same 4 MiB as grep reads.
const MAX_AST_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Slice cap on ast_edit files actually rewritten per call (the engine
/// stages before+after text in-session; legacy reads up to 1000 files —
/// this host bounds staged memory at 200 files x 4 MiB reads).
const MAX_AST_EDIT_FILES: usize = 200;

/// Failure classes of the strict ast_edit bounded read; each maps to
/// a per-file parse-error entry in the preview (mirroring how an
/// unreadable candidate is reported) rather than aborting the batch.
#[derive(Debug, PartialEq, Eq)]
enum StrictReadError {
	TooLarge,
	InvalidUtf8,
	Unreadable,
}

/// Scan deadlines (OMP TS glob.ts 5 s, grep.ts 30 s); ast_grep follows grep.
const GLOB_SCAN_TIMEOUT: Duration = Duration::from_secs(5);
const GREP_SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const AST_SCAN_TIMEOUT: Duration = Duration::from_secs(30);

pub struct WalkerFileSearch {
	contained: ContainedRoot,
}
impl WalkerFileSearch {
	fn sanitize_error_text(&self, raw: &str) -> String {
		let root = self.contained.root().to_string_lossy();
		let trimmed = root.trim_end_matches('/');
		if trimmed.is_empty() {
			return raw.to_string();
		}
		let with_slash = format!("{trimmed}/");
		raw.replace(&with_slash, "").replace(trimmed, ".")
	}

	pub fn new(root: PathBuf) -> Result<Self> {
		let contained =
			ContainedRoot::new(&root).map_err(|_| ApiError::internal("workspace root unavailable"))?;
		Ok(Self { contained })
	}

	/// Validate a workspace-relative sub-path and resolve it under the root.
	/// Existing paths are canonicalized and must stay inside the root;
	/// missing paths return the joined path so callers can word the error.
	/// Absolute args are accepted as workspace-relative by trimming leading
	/// `/` (`AbsPath::StripLeadingSlash`); only a bare `/` is rejected.
	fn resolve_sub(&self, sub: Option<&str>) -> Result<PathBuf> {
		self
			.contained
			.resolve_sub(sub, AbsPath::StripLeadingSlash)
			.map_err(|error| match error {
				ContainError::Api(error) => error,
				ContainError::NotFound => ApiError::new(
					ErrorCode::NotFound,
					format!("Path not found: {}", sub.unwrap_or_default()),
				),
				ContainError::Io(error) => ApiError::internal(format!(
					"cannot resolve path: {}",
					self.sanitize_error_text(&error.to_string())
				)),
			})
	}

	fn display_rel(&self, absolute: &Path) -> String {
		if let Ok(rel) = absolute.strip_prefix(self.contained.root()) {
			return rel.to_string_lossy().replace('\\', "/");
		}
		if let Ok(canonical) = fs::canonicalize(absolute)
			&& let Ok(rel) = canonical.strip_prefix(self.contained.root())
		{
			return rel.to_string_lossy().replace('\\', "/");
		}
		absolute
			.file_name()
			.map_or_else(|| "<outside>".to_string(), |name| name.to_string_lossy().into_owned())
	}

	fn read_capped(&self, absolute: &Path, cap_bytes: u64) -> Option<String> {
		let mut file = fs::File::open(absolute).ok()?;
		let mut bytes = Vec::new();
		file.by_ref().take(cap_bytes).read_to_end(&mut bytes).ok()?;
		Some(String::from_utf8_lossy(&bytes).into_owned())
	}

	/// Strict bounded read for ast_edit previews, mirroring the
	/// workspace `read_whole` semantics (`BoundedFile`): at most
	/// `cap_bytes` bytes are accepted (the file is probed with
	/// `cap + 1` so an over-limit file is reported, never silently
	/// truncated into a rewrite), and invalid UTF-8 is an error
	/// instead of the lossy replacement `read_capped` produces for
	/// grep/ast_grep display text. A preview must never stage a
	/// rewrite computed from lossy or partial bytes.
	fn read_capped_strict(
		&self,
		absolute: &Path,
		cap_bytes: u64,
	) -> std::result::Result<String, StrictReadError> {
		let mut file = fs::File::open(absolute).map_err(|_| StrictReadError::Unreadable)?;
		let mut bytes = Vec::new();
		file
			.by_ref()
			.take(cap_bytes.saturating_add(1))
			.read_to_end(&mut bytes)
			.map_err(|_| StrictReadError::Unreadable)?;
		if bytes.len() as u64 > cap_bytes {
			return Err(StrictReadError::TooLarge);
		}
		String::from_utf8(bytes).map_err(|_| StrictReadError::InvalidUtf8)
	}

	/// Walk `base` (files and dirs for a glob pattern, files only without
	/// one), honoring hidden/gitignore like the legacy walks. The heartbeat
	/// maps the engine cancel signal onto walker interruption.
	/// Bounded ranked walk: the walker
	/// ranks newest-first and keeps only the top `limit` entries
	/// (select_nth partition inside pi-walker), so glob no longer
	/// materializes + sorts the whole tree to keep a page. Ranking
	/// semantics are identical to the caller's local mtime sort
	/// (mtime desc, path asc) — the widowed local sort is gone.
	fn walk_entries_ranked(
		&self,
		base: &Path,
		pattern: Option<&str>,
		hidden: bool,
		gitignore: bool,
		cancel: &CancelSignal,
		deadline: Instant,
		limit: usize,
	) -> Result<Vec<CollectedEntry>> {
		self.walk_entries_impl(base, pattern, hidden, gitignore, cancel, deadline, Some(limit))
	}

	fn walk_entries(
		&self,
		base: &Path,
		pattern: Option<&str>,
		hidden: bool,
		gitignore: bool,
		cancel: &CancelSignal,
		deadline: Instant,
	) -> Result<Vec<CollectedEntry>> {
		self.walk_entries_impl(base, pattern, hidden, gitignore, cancel, deadline, None)
	}

	fn walk_entries_impl(
		&self,
		base: &Path,
		pattern: Option<&str>,
		hidden: bool,
		gitignore: bool,
		cancel: &CancelSignal,
		deadline: Instant,
		rank_limit: Option<usize>,
	) -> Result<Vec<CollectedEntry>> {
		let mentions_node_modules = pattern.is_some_and(|value| value.contains("node_modules"));
		let mut filter = if pattern.is_some() {
			WalkFilter::all()
		} else {
			WalkFilter::files_only()
		};
		if let Some(pattern) = pattern {
			// Absolute patterns are made workspace-relative by trimming
			// leading `/`; no silent brace repair — an invalid pattern
			// is an error.
			let relative = pattern.trim_start_matches('/');
			let compiled = CompiledWalkGlob::new([relative.to_string()]).map_err(|error| {
				ApiError::invalid_request(format!("Invalid glob pattern '{pattern}': {error}"))
			})?;
			filter = filter
				.glob(compiled)
				.node_modules_unless_mentioned(mentions_node_modules);
		}
		let depth_bound = pattern.map_or(usize::MAX, walk_depth_bound);
		let request = WalkRequest::new(base.to_path_buf())
			.hidden(hidden)
			.gitignore(gitignore)
			.skip_git(true)
			.skip_node_modules(!mentions_node_modules)
			.skip_aragent_tmp(true)
			.follow_links(FollowLinks::Never)
			.detail(WalkDetail::Full)
			.order(WalkOrder::Path)
			.emit_root(false)
			.depth(1, depth_bound)
			.directory_errors(DirectoryErrorMode::SkipSkippable)
			.empty_recheck(EmptyRecheck::Configured)
			// No WalkRequest.limit here: the walker applies
			// it as a post-filter truncate on path-ordered entries,
			// which would silently drop newest matches on large trees
			// before callers rank by mtime. Collection stays whole;
			// callers truncate after ranking as before.
			.filter(filter);
		let heartbeat_cancel = cancel.clone();
		let heartbeat = || {
			if *heartbeat_cancel.borrow() {
				Err("cancelled".to_string())
			} else if Instant::now() >= deadline {
				Err("timeout".to_string())
			} else {
				Ok(())
			}
		};
		let outcome = match rank_limit {
			Some(limit) => {
				request.collect_ranked_with_heartbeat(WalkRank::MtimeDescPathAsc, limit, heartbeat)
			},
			None => request.collect_with_heartbeat(heartbeat),
		}
		.map_err(|error| match error {
			WalkError::Interrupted(_) if *cancel.borrow() => ApiError::cancelled(),
			WalkError::Interrupted(message) if message == "timeout" => {
				ApiError::new(ErrorCode::Timeout, "search scan timed out")
			},
			WalkError::Interrupted(message) => {
				ApiError::internal(format!("walk interrupted: {}", self.sanitize_error_text(&message)))
			},
			WalkError::InvalidData { path, message } => {
				let display = self.display_rel(&path);
				let where_str = if display.is_empty() { "." } else { &display };
				ApiError::internal(format!(
					"walk error at {where_str}: {}",
					self.sanitize_error_text(&message)
				))
			},
		})?;
		Ok(outcome.entries)
	}

	/// Map collected walk entries to display-relative paths, preserving
	/// the first occurrence and the directory trailing-`/` convention,
	/// capped at `limit`.
	fn entries_to_display_paths(
		&self,
		base: &Path,
		entries: Vec<CollectedEntry>,
		limit: usize,
	) -> Vec<String> {
		let mut seen = HashSet::new();
		let mut paths: Vec<String> = Vec::new();
		for entry in entries {
			let absolute = entry.absolute_path(base);
			let path = self.display_rel(&absolute);
			if seen.insert(path.clone()) {
				// Directories carry a trailing `/` so callers can tell
				// entries apart from files without stat-ing each path.
				paths.push(if entry.is_dir() && !path.is_empty() {
					format!("{path}/")
				} else {
					path
				});
			}
			if paths.len() >= limit {
				break;
			}
		}
		paths
	}

	/// Split a `path` argument that may itself be a glob into
	/// (base sub-path, glob pattern) at the first glob segment (legacy
	/// `parse_find_pattern` shape, crates/pi-agent/src/tools/mod.rs:3822).
	fn split_glob_target(raw: &str) -> (String, Option<String>) {
		let normalized = raw.replace('\\', "/");
		if !has_glob_path_chars(&normalized) {
			return (normalized, None);
		}
		let segments: Vec<&str> = normalized.split('/').collect();
		let index = segments
			.iter()
			.position(|segment| has_glob_path_chars(segment))
			.unwrap_or(segments.len());
		let base = if index == 0 {
			".".to_string()
		} else {
			let joined = segments[..index].join("/");
			if joined.is_empty() {
				".".to_string()
			} else {
				joined
			}
		};
		(normalized_base_fix(base), Some(segments[index..].join("/")))
	}

	fn list_files_sync(
		&self,
		pattern: Option<&str>,
		sub_path: Option<&str>,
		hidden: bool,
		gitignore: bool,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<GlobOutput> {
		let base = self.resolve_sub(sub_path)?;
		if !base.exists() {
			return Err(ApiError::new(
				ErrorCode::NotFound,
				format!("Path not found: {}", sub_path.unwrap_or(".")),
			));
		}
		// Limit 0 yields nothing even for a file base.
		if limit == 0 {
			return Ok(GlobOutput::default());
		}
		if base.is_file() {
			let display = self.display_rel(&base);
			if let Some(pattern) = pattern {
				let relative = pattern.trim_start_matches('/');
				let compiled = CompiledWalkGlob::new([relative.to_string()]).map_err(|error| {
					ApiError::invalid_request(format!("Invalid glob pattern '{pattern}': {error}"))
				})?;
				let file_name = base
					.file_name()
					.map(|name| name.to_string_lossy().into_owned())
					.unwrap_or_default();
				if !compiled.is_match(&display) && !compiled.is_match(&file_name) {
					return Ok(GlobOutput::default());
				}
			}
			return Ok(GlobOutput { paths: vec![display] });
		}
		// Bounded ranked walk: the walker already returned the
		// newest-`limit` entries in mtime-desc/path-asc order
		// (legacy RankedGlobEntry order, crates/pi-agent/src/tools/mod.rs
		// glob ranking) via its internal select_nth partition — the
		// local full sort is gone.
		let entries = self.walk_entries_ranked(
			&base,
			pattern,
			hidden,
			gitignore,
			&cancel,
			Instant::now() + GLOB_SCAN_TIMEOUT,
			limit,
		)?;
		Ok(GlobOutput { paths: self.entries_to_display_paths(&base, entries, limit) })
	}

	fn grep_text_sync(&self, request: &GrepRequest, cancel: CancelSignal) -> Result<GrepOutput> {
		let deadline = Instant::now() + GREP_SCAN_TIMEOUT;
		let regex = regex::RegexBuilder::new(&request.pattern)
			.case_insensitive(!request.case_sensitive)
			.multi_line(true)
			.dot_matches_new_line(request.multiline)
			.build()
			.map_err(|error| {
				ApiError::invalid_request(format!(
					"Invalid regex pattern '{}': {error}",
					request.pattern
				))
			})?;
		let match_limit = request.limit.clamp(1, MAX_GREP_MATCHES);
		let context_lines = request.context.min(MAX_GREP_CONTEXT);

		let (base, glob_pattern, single_file) = self.grep_target(request.sub_path.as_deref())?;
		let mut candidates: Vec<PathBuf> = Vec::new();
		if single_file {
			candidates.push(base.clone());
		} else {
			let entries = self.walk_entries(
				&base,
				glob_pattern.as_deref(),
				true,
				request.gitignore,
				&cancel,
				deadline,
			)?;
			for entry in entries {
				if entry.is_file() {
					candidates.push(entry.absolute_path(&base));
				}
			}
		}
		candidates.sort();
		let limit_reached = candidates.len() > MAX_GREP_FILES;
		candidates.truncate(MAX_GREP_FILES);
		// Per-file budget applies to multi-file searches only; a single-file
		// target is bounded by the total match_limit alone.
		let per_file_cap = if single_file {
			usize::MAX
		} else {
			MAX_GREP_MATCHES_PER_FILE
		};
		let mut capped_files = 0usize;

		let mut output = String::new();
		let mut matches = 0usize;
		let mut skipped = 0usize;
		let mut oversized = 0usize;
		let mut total_matching_files = 0usize;
		let mut output_truncated = false;
		let mut files_searched = 0usize;
		for path in &candidates {
			if *cancel.borrow() {
				return Err(ApiError::cancelled());
			}
			if Instant::now() >= deadline {
				return Err(ApiError::new(ErrorCode::Timeout, "grep scan timed out after 30s"));
			}
			if matches >= match_limit || output_truncated || output.len() > MAX_GREP_OUTPUT_BYTES {
				break;
			}
			files_searched += 1;
			if fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_GREP_FILE_BYTES) {
				oversized += 1;
			}
			let Some(file_text) = self.read_capped(path, MAX_GREP_FILE_BYTES) else {
				skipped += 1;
				continue;
			};
			let display = self.display_rel(path);
			let is_skipping_file = total_matching_files < request.skip;
			let mut file_matched = false;
			let mut file_lines: Vec<(String, bool)> = Vec::new();
			let mut file_match_count = 0usize;
			let mut file_capped = false;
			// `limit` counts matches only (OMP grep.ts:568-624); context
			// lines never consume the match or per-file budgets.
			let budget = match_limit.saturating_sub(matches).min(per_file_cap);
			if request.multiline {
				if is_skipping_file {
					file_matched = regex.is_match(&file_text);
				} else {
					// Collect at most budget + 1 matches: enough to fill
					// the budget and still detect a capped file without
					// materializing every match in a hot file.
					let mut hits = Vec::new();
					for matched in regex.find_iter(&file_text) {
						if *cancel.borrow() {
							return Err(ApiError::cancelled());
						}
						hits.push(matched);
						if hits.len() > budget {
							break;
						}
					}
					if !hits.is_empty() {
						file_matched = true;
					}
					for matched in hits.iter().take(budget) {
						let line_no = file_text[..matched.start()]
							.bytes()
							.filter(|byte| *byte == b'\n')
							.count() + 1;
						let snippet =
							cap_chars(&matched.as_str().replace('\n', "\\n"), MAX_GREP_LINE_CHARS);
						file_lines.push((format!("{display}:{line_no}: {snippet}\n"), true));
						file_match_count += 1;
					}
					file_capped = hits.len() > file_match_count
						&& budget == per_file_cap
						&& per_file_cap != usize::MAX;
				}
			} else {
				let lines: Vec<&str> = file_text.lines().collect();
				let mut matched_indexes: Vec<usize> = Vec::new();
				for (number, line) in lines.iter().enumerate() {
					if *cancel.borrow() {
						return Err(ApiError::cancelled());
					}
					if regex.is_match(line) {
						matched_indexes.push(number);
						// Skip pass only needs to know the file matches; the
						// emit pass only needs budget + 1 hits to fill the
						// window and detect a capped file without scanning
						// every match in a hot file.
						if is_skipping_file || matched_indexes.len() > budget {
							break;
						}
					}
				}
				if !matched_indexes.is_empty() {
					file_matched = true;
				}
				if !is_skipping_file {
					// Forward-only deduped context (OMP grep.ts makeVirtualMatch/
					// buildVirtualMatches): context starts after the previous
					// match's last emitted line and stops before the next
					// match line, so line numbers never repeat or rewind.
					let mut last_emitted: Option<usize> = None;
					for (index, &number) in matched_indexes.iter().enumerate() {
						if file_match_count >= budget {
							break;
						}
						let before_start = number
							.saturating_sub(context_lines)
							.max(last_emitted.map_or(0, |last| last + 1));
						for ctx_index in before_start..number {
							let line_str = cap_chars(lines[ctx_index].trim_end(), MAX_GREP_LINE_CHARS);
							file_lines.push((format!("{display}:{}- {line_str}\n", ctx_index + 1), false));
						}
						let line_str = cap_chars(lines[number].trim_end(), MAX_GREP_LINE_CHARS);
						file_lines.push((format!("{display}:{}: {line_str}\n", number + 1), true));
						file_match_count += 1;
						let mut last = number;
						let after_end = (number + context_lines + 1).min(lines.len()).min(
							matched_indexes
								.get(index + 1)
								.copied()
								.unwrap_or(usize::MAX),
						);
						for ctx_index in (number + 1)..after_end {
							let line_str = cap_chars(lines[ctx_index].trim_end(), MAX_GREP_LINE_CHARS);
							file_lines.push((format!("{display}:{}- {line_str}\n", ctx_index + 1), false));
							last = ctx_index;
						}
						last_emitted = Some(last);
					}
					file_capped = matched_indexes.len() > file_match_count
						&& budget == per_file_cap
						&& per_file_cap != usize::MAX;
				}
			}
			if file_matched {
				total_matching_files += 1;
				if !is_skipping_file {
					if file_capped {
						capped_files += 1;
					}
					let mut file_appended_matches = 0usize;
					for (line, is_match) in file_lines {
						if is_match && matches >= match_limit {
							break;
						}
						if is_match && file_appended_matches >= per_file_cap {
							break;
						}
						// In-file 32 KiB cap: stop accumulating the moment
						// the next line would cross it (previously a whole
						// file's lines were appended before the check).
						if output.len() + line.len() > MAX_GREP_OUTPUT_BYTES {
							output_truncated = true;
							break;
						}
						output.push_str(&line);
						if is_match {
							matches += 1;
							file_appended_matches += 1;
						}
					}
				}
			}
		}

		if matches == 0 {
			return Ok(GrepOutput {
				text: String::new(),
				matches,
				matching_files: total_matching_files,
				files_searched,
				skipped_unreadable: skipped,
				oversized_files: oversized,
				capped_files,
				limit_reached,
				output_truncated,
			});
		}
		if skipped > 0 {
			output.push_str(&format!("[{skipped} file(s) skipped: unreadable]\n"));
		}
		if oversized > 0 {
			output
				.push_str(&format!("[searched first 4 MiB of oversized file; {oversized} file(s)]\n"));
		}
		if limit_reached {
			output.push_str(&format!(
				"[Search limit reached: {MAX_GREP_FILES} files scanned; scan truncated]\n"
			));
		}
		if capped_files > 0 {
			output.push_str(&format!(
				"[{capped_files} file(s) capped at {MAX_GREP_MATCHES_PER_FILE} result lines; narrow \
				 pattern/path or paginate with skip]\n"
			));
		}
		if output_truncated || output.len() > MAX_GREP_OUTPUT_BYTES {
			output_truncated = true;
			output.push_str(GREP_OUTPUT_TRUNCATED_MARKER);
			output.push('\n');
		}
		Ok(GrepOutput {
			text: output.trim_end_matches('\n').to_string(),
			matches,
			matching_files: total_matching_files,
			files_searched,
			skipped_unreadable: skipped,
			oversized_files: oversized,
			capped_files,
			limit_reached,
			output_truncated,
		})
	}

	fn ast_grep_text_sync(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<AstGrepOutput> {
		// Candidates via list_files (no pattern for a plain dir/file target;
		// a glob target keeps its leading-segment base). Filtered below
		// through is_supported_file so compiled-out grammars never parse.
		let (single_file, candidates) = self.ast_candidates_sync(sub_path, &cancel)?;
		let deadline = Instant::now() + AST_SCAN_TIMEOUT;

		let mut compiled: HashMap<&'static str, std::result::Result<Vec<Pattern>, String>> =
			HashMap::new();
		let mut parse_errors: Vec<String> = Vec::new();
		let capacity = skip.saturating_add(limit).saturating_add(1);
		let mut retained_heap: BinaryHeap<RetainedAstMatch> = BinaryHeap::new();
		let mut total_matches = 0usize;
		let mut parsed_files = 0usize;

		for display in &candidates {
			if *cancel.borrow() {
				return Err(ApiError::cancelled());
			}
			if Instant::now() >= deadline {
				return Err(ApiError::new(ErrorCode::Timeout, "ast_grep scan timed out after 30s"));
			}
			if parsed_files >= MAX_AST_FILES {
				break;
			}
			let absolute = self.contained.root().join(display);
			if !is_supported_file(&absolute, None) {
				continue;
			}
			let language = match resolve_language(None, &absolute) {
				Ok(language) => language,
				Err(error) => {
					parse_errors
						.push(format!("{display}: {}", self.sanitize_error_text(&error.to_string())));
					continue;
				},
			};
			// Belt and braces on top of is_supported_file: from_path already
			// resolves only linked grammars, but never parse a compiled-out
			// variant (parsing one panics in pi-ast).
			if !language.is_available() {
				continue;
			}
			parsed_files += 1;
			let patterns = match compiled
				.entry(language.canonical_name())
				.or_insert_with(|| {
					compile_search_patterns(pat, language).map_err(|error| error.to_string())
				}) {
				Ok(patterns) => patterns,
				Err(error) => {
					parse_errors.push(format!("{pat}: {display}: {error}"));
					continue;
				},
			};
			let Some(source) = self.read_capped(&absolute, MAX_AST_FILE_BYTES) else {
				parse_errors.push(format!("{pat}: {display}: unreadable"));
				continue;
			};
			let ast = parse_source(&source, language);
			if tree_has_parse_error(&ast) {
				parse_errors.push(format!("{display}: parse error (syntax tree contains error nodes)"));
			}
			let mut seen: HashSet<AstMatchKey> = HashSet::new();
			for matched in collect_deduped_ast_matches(&ast, patterns.as_slice()) {
				let key = AstMatchKey {
					path:         display.clone(),
					start_line:   matched.line,
					start_column: matched.column,
					end_line:     matched.end_line,
					end_column:   matched.end_column,
					byte_start:   matched.byte_start,
					byte_end:     matched.byte_end,
				};
				if !seen.insert(key.clone()) {
					continue;
				}
				total_matches = total_matches.saturating_add(1);
				if capacity == 0 {
					continue;
				}
				let candidate_match =
					RetainedAstMatch { key, text: matched.text, meta: matched.meta_variables };
				if retained_heap.len() < capacity {
					retained_heap.push(candidate_match);
				} else if retained_heap
					.peek()
					.is_some_and(|worst| candidate_match.key < worst.key)
				{
					retained_heap.pop();
					retained_heap.push(candidate_match);
				}
			}
		}
		let mut retained: Vec<RetainedAstMatch> = retained_heap.into_iter().collect();

		retained.sort_by(|left, right| left.key.cmp(&right.key));
		retained.dedup_by(|next, kept| next.key == kept.key);
		let limit_reached = total_matches > skip.saturating_add(limit);
		let visible: Vec<&RetainedAstMatch> = retained.iter().skip(skip).take(limit).collect();

		let parse_errors_total = parse_errors.len();
		let capped_errors: Vec<String> = parse_errors.into_iter().take(MAX_PARSE_ERRORS).collect();

		if visible.is_empty() {
			return Ok(AstGrepOutput {
				text: String::new(),
				total_matches,
				matches_returned: 0,
				files_searched: parsed_files,
				parse_errors: capped_errors,
				parse_errors_total,
				limit_reached,
			});
		}

		let mut by_file: BTreeMap<String, Vec<&RetainedAstMatch>> = BTreeMap::new();
		for matched in &visible {
			by_file
				.entry(matched.key.path.clone())
				.or_default()
				.push(matched);
		}
		let mut lines: Vec<String> = Vec::new();
		let grouped = !single_file;
		for (path, matches) in &by_file {
			if grouped {
				if !lines.is_empty() {
					lines.push(String::new());
				}
				lines.push(format!("{path}:"));
			} else if !lines.is_empty() {
				lines.push(String::new());
			}
			for matched in matches {
				// Plain `*LINE|text` rendering (legacy render_matches without
				// hashline tags or code frames); continuation lines keep a
				// space marker.
				for (offset, text_line) in matched.text.split('\n').enumerate() {
					let marker = if offset == 0 { '*' } else { ' ' };
					lines.push(format!("{marker}{}|{text_line}", matched.key.start_line + offset));
				}
				if !matched.meta.is_empty() {
					let serialized = matched
						.meta
						.iter()
						.map(|(key, value)| format!("{key}={value}"))
						.collect::<Vec<_>>()
						.join(", ");
					lines.push(format!("  meta: {serialized}"));
				}
			}
		}
		if limit_reached {
			lines.push(String::new());
			lines.push("Result limit reached; narrow path or increase limit.".to_string());
		}
		append_ast_parse_errors_block(&mut lines, &capped_errors, parse_errors_total);
		let matches_returned = visible.len();
		Ok(AstGrepOutput {
			text: lines.join("\n"),
			total_matches,
			matches_returned,
			files_searched: parsed_files,
			parse_errors: capped_errors,
			parse_errors_total,
			limit_reached,
		})
	}

	/// Dry-run structural rewrite (legacy `compute_edits`,
	/// crates/pi-agent/src/tools/ast_edit.rs:511-747 narrowed): candidates
	/// resolve through the same `ast_candidates` walk as ast_grep, rules
	/// compile per language via `pi_ast::ops::compile_rewrite_rules`, and
	/// `rewrite_source` produces each file's prepared output. Nothing is
	/// written; the engine stages the returned previews.
	fn ast_edit_preview_sync(
		&self,
		ops: &[(String, String)],
		paths: &[String],
		cancel: CancelSignal,
	) -> Result<AstEditPreview> {
		let mut owned: Vec<String> = Vec::new();
		for path in paths {
			let (_single, found) = self.ast_candidates_sync(Some(path), &cancel)?;
			owned.extend(found);
		}
		// First-seen dedupe via a HashSet<&str> built once over `owned`
		// (was an O(N^2) `Vec::contains` scan per candidate), then a
		// deterministic path sort: walk order must not decide rewrite
		// preview order or which files fall past the MAX_AST_EDIT_FILES
		// cap.
		let mut seen: HashSet<&str> = HashSet::new();
		let mut candidates: Vec<&str> = Vec::new();
		for file in &owned {
			if seen.insert(file.as_str()) {
				candidates.push(file.as_str());
			}
		}
		candidates.sort();
		let deadline = Instant::now() + AST_SCAN_TIMEOUT;
		let mut compiled: HashMap<&'static str, std::result::Result<Vec<CompiledRewrite>, String>> =
			HashMap::new();
		let mut parse_errors: Vec<String> = Vec::new();
		let mut files: Vec<AstEditFilePreview> = Vec::new();
		let mut files_searched = 0usize;
		for &display in &candidates {
			if *cancel.borrow() {
				return Err(ApiError::cancelled());
			}
			if Instant::now() >= deadline {
				return Err(ApiError::new(ErrorCode::Timeout, "ast_edit scan timed out after 30s"));
			}
			if files_searched >= MAX_AST_EDIT_FILES {
				break;
			}
			let absolute = self.contained.root().join(display);
			if !is_supported_file(&absolute, None) {
				continue;
			}
			let language = match resolve_language(None, &absolute) {
				Ok(language) => language,
				Err(error) => {
					parse_errors
						.push(format!("{display}: {}", self.sanitize_error_text(&error.to_string())));
					continue;
				},
			};
			if !language.is_available() {
				continue;
			}
			files_searched += 1;
			let rules = match compiled
				.entry(language.canonical_name())
				.or_insert_with(|| {
					compile_rewrite_rules(ops, language)
						.map_err(|(index, error)| format!("ops[{index}]: invalid pattern: {error}"))
				}) {
				Ok(rules) => rules,
				Err(error) => {
					parse_errors.push(format!("{display}: {error}"));
					continue;
				},
			};
			// Strict bounded read (BoundedFile semantics): over-limit
			// and invalid-UTF-8 candidates are per-file parse errors,
			// never lossy/truncated rewrite input.
			let source = match self.read_capped_strict(&absolute, MAX_AST_FILE_BYTES) {
				Ok(source) => source,
				Err(StrictReadError::TooLarge) => {
					parse_errors
						.push(format!("{display}: too large to rewrite (>{MAX_AST_FILE_BYTES} bytes)"));
					continue;
				},
				Err(StrictReadError::InvalidUtf8) => {
					parse_errors.push(format!("{display}: invalid UTF-8"));
					continue;
				},
				Err(StrictReadError::Unreadable) => {
					parse_errors.push(format!("{display}: unreadable"));
					continue;
				},
			};
			let ast = parse_source(&source, language);
			if tree_has_parse_error(&ast) {
				parse_errors.push(format!("{display}: parse error (syntax tree contains error nodes)"));
			}
			match rewrite_source(&source, language, rules) {
				Ok((after, replacements)) => {
					if replacements > 0 && after != source {
						files.push(AstEditFilePreview {
							path: display.to_owned(),
							before_hash: stable_text_hash(&source),
							before: source,
							after,
							replacements,
						});
					}
				},
				Err(error) => parse_errors.push(format!("{display}: {error}")),
			}
		}
		// Legacy cap_parse_errors: dedupe, keep at most 20 messages.
		let mut seen = HashSet::new();
		parse_errors.retain(|error| seen.insert(error.clone()));
		parse_errors.truncate(MAX_PARSE_ERRORS);
		Ok(AstEditPreview { files, files_searched, parse_errors })
	}

	/// ast_grep/ast_edit candidates through an unranked walk: a plain
	/// file target is a single candidate; dirs/globs list files (hidden
	/// included, legacy ast walk) on the 30 s AST scan deadline instead
	/// of the 5 s glob ranking pass. Language filtering happens in the
	/// caller.
	fn ast_candidates_sync(
		&self,
		sub_path: Option<&str>,
		cancel: &CancelSignal,
	) -> Result<(bool, Vec<String>)> {
		let deadline = Instant::now() + AST_SCAN_TIMEOUT;
		let Some(raw) = sub_path.filter(|value| !value.trim().is_empty()) else {
			let base = self.resolve_sub(None)?;
			if !base.exists() {
				return Err(ApiError::new(ErrorCode::NotFound, "Path not found: .".to_string()));
			}
			if base.is_file() {
				return Ok((false, vec![self.display_rel(&base)]));
			}
			let entries = self.walk_entries(&base, None, true, true, cancel, deadline)?;
			let files = entries
				.into_iter()
				.filter(CollectedEntry::is_file)
				.collect();
			let files = self.entries_to_display_paths(&base, files, usize::MAX);
			return Ok((false, files));
		};
		let (base_rel, pattern) = Self::split_glob_target(raw);
		let base = self.resolve_sub(Some(&base_rel))?;
		if pattern.is_none() && base.is_file() {
			return Ok((true, vec![self.display_rel(&base)]));
		}
		if !base.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, format!("Path not found: {raw}")));
		}
		if base.is_file() {
			let pattern = pattern.expect("file base with glob keeps its split glob pattern");
			let display = self.display_rel(&base);
			let relative = pattern.trim_start_matches('/');
			let compiled = CompiledWalkGlob::new([relative.to_string()]).map_err(|error| {
				ApiError::invalid_request(format!("Invalid glob pattern '{pattern}': {error}"))
			})?;
			let file_name = base
				.file_name()
				.map(|name| name.to_string_lossy().into_owned())
				.unwrap_or_default();
			if !compiled.is_match(&display) && !compiled.is_match(&file_name) {
				return Ok((false, Vec::new()));
			}
			return Ok((false, vec![display]));
		}
		let entries = self.walk_entries(&base, pattern.as_deref(), true, true, cancel, deadline)?;
		let files = entries
			.into_iter()
			.filter(CollectedEntry::is_file)
			.collect();
		let files = self.entries_to_display_paths(&base, files, usize::MAX);
		Ok((false, files))
	}
}

#[async_trait]
impl FileSearch for WalkerFileSearch {
	async fn list_files(
		&self,
		pattern: Option<&str>,
		sub_path: Option<&str>,
		hidden: bool,
		gitignore: bool,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<GlobOutput> {
		let search = WalkerFileSearch { contained: self.contained.clone() };
		let pattern = pattern.map(str::to_owned);
		let sub_path = sub_path.map(str::to_owned);
		tokio::task::spawn_blocking(move || {
			search.list_files_sync(
				pattern.as_deref(),
				sub_path.as_deref(),
				hidden,
				gitignore,
				limit,
				cancel,
			)
		})
		.await
		.map_err(blocking_error)?
	}

	async fn grep_text(&self, request: &GrepRequest, cancel: CancelSignal) -> Result<GrepOutput> {
		let search = WalkerFileSearch { contained: self.contained.clone() };
		let request = request.clone();
		tokio::task::spawn_blocking(move || search.grep_text_sync(&request, cancel))
			.await
			.map_err(blocking_error)?
	}

	async fn ast_grep_text(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<AstGrepOutput> {
		let search = WalkerFileSearch { contained: self.contained.clone() };
		let pat = pat.to_owned();
		let sub_path = sub_path.map(str::to_owned);
		tokio::task::spawn_blocking(move || {
			search.ast_grep_text_sync(&pat, sub_path.as_deref(), skip, limit, cancel)
		})
		.await
		.map_err(blocking_error)?
	}

	async fn ast_edit_preview(
		&self,
		ops: &[(String, String)],
		paths: &[String],
		cancel: CancelSignal,
	) -> Result<AstEditPreview> {
		let search = WalkerFileSearch { contained: self.contained.clone() };
		let ops = ops.to_vec();
		let paths = paths.to_vec();
		tokio::task::spawn_blocking(move || search.ast_edit_preview_sync(&ops, &paths, cancel))
			.await
			.map_err(blocking_error)?
	}
}

fn blocking_error(error: tokio::task::JoinError) -> ApiError {
	ApiError::internal(format!("file search blocking task failed: {error}"))
}

impl WalkerFileSearch {
	/// Resolve a grep target: plain file, plain dir, or glob path.
	/// Returns (base absolute path, glob pattern, is_single_file).
	fn grep_target(&self, sub_path: Option<&str>) -> Result<(PathBuf, Option<String>, bool)> {
		let Some(raw) = sub_path.filter(|value| !value.trim().is_empty()) else {
			return Ok((self.contained.root().to_path_buf(), None, false));
		};
		let (base_rel, pattern) = Self::split_glob_target(raw);
		let base = self.resolve_sub(Some(&base_rel))?;
		if pattern.is_none() {
			if !base.exists() {
				return Err(ApiError::new(ErrorCode::NotFound, format!("Path not found: {raw}")));
			}
			if base.is_file() {
				return Ok((base, None, true));
			}
			return Ok((base, None, false));
		}
		if !base.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, format!("Path not found: {raw}")));
		}
		if base.is_file() {
			return Err(ApiError::invalid_request(format!(
				"Path is not a directory: {}",
				self.display_rel(&base)
			)));
		}
		Ok((base, pattern, false))
	}
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct AstMatchKey {
	path:         String,
	start_line:   usize,
	start_column: usize,
	end_line:     usize,
	end_column:   usize,
	byte_start:   usize,
	byte_end:     usize,
}

struct RetainedAstMatch {
	key:  AstMatchKey,
	text: String,
	meta: BTreeMap<String, String>,
}

impl Ord for RetainedAstMatch {
	fn cmp(&self, other: &Self) -> std::cmp::Ordering {
		self.key.cmp(&other.key)
	}
}

impl PartialOrd for RetainedAstMatch {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(other))
	}
}

impl PartialEq for RetainedAstMatch {
	fn eq(&self, other: &Self) -> bool {
		self.key == other.key
	}
}

impl Eq for RetainedAstMatch {}

/// Primary-pattern-first dedupe (legacy `collect_deduped_matches` in
/// crates/pi-agent/src/tools/ast_grep.rs): later patterns (the Rust
/// contextual fallback) only contribute matches at new start positions.
/// Per-file match collection cap: a 4 MiB file
/// with a ubiquitous pattern must not materialize an unbounded
/// match vec before the retained-heap bound applies.
const MAX_AST_MATCHES_PER_FILE: usize = 8192;

fn collect_deduped_ast_matches(ast: &SourceAst, patterns: &[Pattern]) -> Vec<AstMatch> {
	let Some((first, rest)) = patterns.split_first() else {
		return Vec::new();
	};
	let mut matches =
		collect_matches_limited_in(ast, std::slice::from_ref(first), MAX_AST_MATCHES_PER_FILE);
	let mut starts: HashSet<(usize, usize)> = matches
		.iter()
		.map(|matched| (matched.line, matched.column))
		.collect();
	for pattern in rest {
		if matches.len() >= MAX_AST_MATCHES_PER_FILE {
			break;
		}
		for matched in
			collect_matches_limited_in(ast, std::slice::from_ref(pattern), MAX_AST_MATCHES_PER_FILE)
		{
			if matches.len() >= MAX_AST_MATCHES_PER_FILE {
				break;
			}
			if starts.insert((matched.line, matched.column)) {
				matches.push(matched);
			}
		}
	}
	matches
}

fn append_ast_parse_errors_block(lines: &mut Vec<String>, errors: &[String], total: usize) {
	if errors.is_empty() {
		return;
	}
	lines.push(String::new());
	lines.push("Parse issues:".to_string());
	for error in errors {
		lines.push(format!("- {error}"));
	}
	if total > errors.len() {
		lines.push(format!("({} more parse issues)", total - errors.len()));
	}
}

/// Cap to `max_chars` characters at a char boundary (legacy
/// MAX_GREP_LINE_CHARS handling in crates/pi-agent/src/tools/mod.rs grep).
fn cap_chars(text: &str, max_chars: usize) -> String {
	if text.chars().count() <= max_chars {
		return text.to_string();
	}
	let end = text
		.char_indices()
		.nth(max_chars)
		.map_or(text.len(), |(index, _)| index);
	text[..end].to_string()
}

/// Adapted from `walk_depth_bound` (crates/pi-agent/src/tools/mod.rs:3805):
/// patterns without `**`/`{` only need depth up to their segment count.
fn walk_depth_bound(pattern: &str) -> usize {
	if pattern.contains("**") || pattern.contains('{') {
		return usize::MAX;
	}
	pattern
		.split('/')
		.filter(|seg| !seg.is_empty())
		.count()
		.max(1)
}

fn has_glob_path_chars(value: &str) -> bool {
	value.chars().any(|ch| matches!(ch, '*' | '?' | '[' | '{'))
}

fn normalized_base_fix(base: String) -> String {
	if base.is_empty() {
		".".to_string()
	} else {
		base
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn gitignore_knob_controls_ignored_files() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(dir.join(".git")).expect("git dir");
		fs::write(dir.join(".gitignore"), "ignored.txt\n").expect("gitignore");
		fs::write(dir.join("ignored.txt"), "x").expect("ignored file");
		fs::write(dir.join("visible.txt"), "y").expect("visible file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let respected = search
			.list_files(None, None, true, true, 100, cancel.clone())
			.await
			.expect("list respect")
			.paths;
		assert!(respected.contains(&"visible.txt".to_string()), "visible listed: {respected:?}");
		assert!(!respected.contains(&"ignored.txt".to_string()), "ignored hidden: {respected:?}");
		let ignored_off = search
			.list_files(None, None, true, false, 100, cancel)
			.await
			.expect("list ignore-off")
			.paths;
		assert!(ignored_off.contains(&"ignored.txt".to_string()), "ignored listed: {ignored_off:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn aragent_tmp_dir_is_pruned_from_listing_and_grep() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(dir.join(".aragent-tmp")).expect("tmp dir");
		fs::write(dir.join(".aragent-tmp/secret.txt"), "needle tmp\n").expect("tmp file");
		fs::write(dir.join("visible.txt"), "needle visible\n").expect("visible file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let listed = search
			.list_files(None, None, true, true, 100, cancel.clone())
			.await
			.expect("list")
			.paths;
		assert!(listed.contains(&"visible.txt".to_string()), "visible listed: {listed:?}");
		assert!(
			!listed.iter().any(|p| p.contains(".aragent-tmp")),
			"tmp pruned from listing: {listed:?}"
		);
		let request = GrepRequest {
			pattern:        "needle".to_string(),
			sub_path:       None,
			case_sensitive: true,
			multiline:      false,
			context:        0,
			limit:          100,
			skip:           0,
			gitignore:      true,
		};
		let grep_out = search.grep_text(&request, cancel).await.expect("grep");
		assert_eq!(grep_out.matches, 1, "only visible file matches: {grep_out:?}");
		assert!(grep_out.text.contains("visible.txt"), "visible in grep: {grep_out:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_per_file_budget_caps_multi_file_but_not_single() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		let hot = "needle\n".repeat(25);
		fs::write(dir.join("hot1.txt"), &hot).expect("hot1");
		fs::write(dir.join("hot2.txt"), &hot).expect("hot2");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = |sub_path: Option<&str>| GrepRequest {
			pattern:        "needle".to_string(),
			sub_path:       sub_path.map(str::to_string),
			case_sensitive: true,
			multiline:      false,
			context:        0,
			limit:          100,
			skip:           0,
			gitignore:      true,
		};
		let multi_out = search
			.grep_text(&request(None), cancel.clone())
			.await
			.expect("multi grep");
		assert_eq!(multi_out.capped_files, 2, "typed capped count: {multi_out:?}");
		assert_eq!(multi_out.matches, 40, "typed match count: {multi_out:?}");
		let multi = multi_out.text;
		assert_eq!(multi.matches("hot1.txt:").count(), 20, "hot1 capped: {multi}");
		assert_eq!(multi.matches("hot2.txt:").count(), 20, "hot2 capped: {multi}");
		assert!(multi.contains("[2 file(s) capped at 20 result lines;"), "trailer: {multi}");
		let single_out = search
			.grep_text(&request(Some("hot1.txt")), cancel)
			.await
			.expect("single grep");
		assert_eq!(single_out.matches, 25, "typed single match count: {single_out:?}");
		assert_eq!(single_out.capped_files, 0, "typed single uncapped: {single_out:?}");
		let single = single_out.text;
		assert_eq!(single.matches("hot1.txt:").count(), 25, "single uncapped: {single}");
		assert!(!single.contains("capped at"), "no trailer: {single}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_multiline_respects_per_file_budget_and_skip() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("hot.txt"), "needle\n".repeat(25)).expect("hot file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = |sub_path: Option<&str>, skip: usize| GrepRequest {
			pattern: "needle".to_string(),
			sub_path: sub_path.map(str::to_string),
			case_sensitive: true,
			multiline: true,
			context: 0,
			limit: 100,
			skip,
			gitignore: true,
		};
		let multi = search
			.grep_text(&request(None, 0), cancel.clone())
			.await
			.expect("multi grep");
		assert_eq!(multi.matches, 20, "per-file budget caps multiline matches: {multi:?}");
		assert_eq!(multi.capped_files, 1, "capped file counted: {multi:?}");
		assert_eq!(multi.text.matches("hot.txt:").count(), 20, "capped lines: {}", multi.text);
		let single = search
			.grep_text(&request(Some("hot.txt"), 0), cancel.clone())
			.await
			.expect("single grep");
		assert_eq!(single.matches, 25, "single-file multiline uncapped: {single:?}");
		assert_eq!(single.capped_files, 0, "single-file not capped: {single:?}");
		let skipped = search
			.grep_text(&request(Some("hot.txt"), 1), cancel)
			.await
			.expect("skipped grep");
		assert!(skipped.text.is_empty(), "skipped text: {skipped:?}");
		assert_eq!(skipped.matches, 0, "skipped matches: {skipped:?}");
		assert_eq!(skipped.matching_files, 1, "skipped file matched: {skipped:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_context_forward_dedupe_and_limit_counts_matches_only() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("ctx.txt"), "ctx1\nneedle one\nctx2\nctx3\nneedle two\nctx4\nctx5\n")
			.expect("ctx file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = GrepRequest {
			pattern:        "needle".to_string(),
			sub_path:       Some("ctx.txt".to_string()),
			case_sensitive: true,
			multiline:      false,
			context:        2,
			limit:          2,
			skip:           0,
			gitignore:      true,
		};
		let grep_out = search.grep_text(&request, cancel).await.expect("grep");
		assert_eq!(grep_out.matches, 2, "typed match count excludes context: {grep_out:?}");
		let out = grep_out.text;
		// limit=2 counts matches only: both matches survive despite 5 context lines.
		assert!(out.contains("ctx.txt:2: needle one"), "first match: {out}");
		assert!(out.contains("ctx.txt:5: needle two"), "second match: {out}");
		// Forward dedupe: every line number emitted at most once, in order.
		let mut numbers: Vec<usize> = Vec::new();
		for line in out.lines() {
			if let Some(rest) = line.strip_prefix("ctx.txt:") {
				let number: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
				numbers.push(number.parse().expect("line number"));
			}
		}
		assert_eq!(numbers, vec![1, 2, 3, 4, 5, 6, 7], "deduped forward context: {out}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_preserves_leading_indentation_and_strips_trailing_whitespace() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("indent.py"), "def f(x):\n    y = x + 1   \n    return y\n")
			.expect("indent file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = GrepRequest {
			pattern:        "return".to_string(),
			sub_path:       Some("indent.py".to_string()),
			case_sensitive: true,
			multiline:      false,
			context:        1,
			limit:          10,
			skip:           0,
			gitignore:      true,
		};
		let grep_out = search.grep_text(&request, cancel).await.expect("grep");
		assert_eq!(grep_out.matches, 1, "typed match count: {grep_out:?}");
		let out = grep_out.text;
		assert!(out.ends_with("indent.py:3:     return y"), "indent kept: {out:?}");
		assert!(out.contains("indent.py:2-     y = x + 1\n"), "trailing ws stripped: {out:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn glob_dirs_suffixed_absolute_args_and_invalid_braces() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(dir.join("sub")).expect("sub dir");
		fs::write(dir.join("file.txt"), "x").expect("file");
		fs::write(dir.join("sub").join("inner.txt"), "y").expect("inner");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let all = search
			.list_files(Some("**"), None, true, true, 100, cancel.clone())
			.await
			.expect("list all")
			.paths;
		assert!(all.contains(&"sub/".to_string()), "dir suffixed: {all:?}");
		assert!(!all.contains(&"sub".to_string()), "no bare dir entry: {all:?}");
		assert!(all.contains(&"file.txt".to_string()), "file listed: {all:?}");
		// Absolute pattern is made workspace-relative.
		let absolute = search
			.list_files(Some("/file.txt"), None, true, true, 100, cancel.clone())
			.await
			.expect("list absolute pattern")
			.paths;
		assert_eq!(absolute, vec!["file.txt".to_string()], "absolute pattern: {absolute:?}");
		// Absolute path arg is accepted as workspace-relative...
		let nested = search
			.list_files(None, Some("/sub"), true, true, 100, cancel.clone())
			.await
			.expect("list absolute path")
			.paths;
		assert_eq!(nested, vec!["sub/inner.txt".to_string()], "absolute path: {nested:?}");
		// ...but a bare "/" is rejected.
		let bare = search
			.list_files(None, Some("/"), true, true, 100, cancel.clone())
			.await
			.expect_err("bare slash rejected");
		assert_eq!(bare.code, ErrorCode::InvalidRequest, "bare slash: {bare:?}");
		// Unclosed braces are an error, not silently repaired.
		let invalid = search
			.list_files(Some("{a,b"), None, true, true, 100, cancel)
			.await
			.expect_err("unclosed brace rejected");
		assert_eq!(invalid.code, ErrorCode::InvalidRequest, "invalid glob: {invalid:?}");
		assert!(invalid.message.contains("Invalid glob pattern"), "words the pattern: {invalid:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_output_cap_stops_mid_file_with_notice() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		// 60 units of [200-char ctx, 200-char needle, 200-char ctx];
		// with context=1 each match emits ~620 bytes, so ~36 KiB total
		// would cross the 32 KiB in-file cap part-way through the file.
		let ctx = "c".repeat(200);
		let needle = format!("needle{}", "n".repeat(194));
		let mut content = String::new();
		for _ in 0..60 {
			content.push_str(&ctx);
			content.push('\n');
			content.push_str(&needle);
			content.push('\n');
			content.push_str(&ctx);
			content.push('\n');
		}
		fs::write(dir.join("big.txt"), &content).expect("big file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let grep_out = search
			.grep_text(
				&GrepRequest {
					pattern:        "needle".to_string(),
					sub_path:       Some("big.txt".to_string()),
					case_sensitive: true,
					multiline:      false,
					context:        1,
					limit:          100,
					skip:           0,
					gitignore:      true,
				},
				cancel,
			)
			.await
			.expect("grep big");
		assert!(grep_out.output_truncated, "typed truncation flag: {grep_out:?}");
		assert!(grep_out.matches < 60, "typed stopped mid-file: {grep_out:?}");
		let out = grep_out.text;
		assert!(out.contains("[grep output truncated]"), "truncation notice: tail={:.80}", out.len());
		assert!(
			out.len() <= MAX_GREP_OUTPUT_BYTES + "[grep output truncated]\n".len(),
			"body bounded by 32 KiB cap: {}",
			out.len()
		);
		let emitted = out.matches(": needle").count();
		assert!(emitted < 60, "stopped mid-file, emitted {emitted} of 60 matches");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_skip_past_end_returns_typed_empty_output() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("a.txt"), "needle\n").expect("a file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let out = search
			.grep_text(
				&GrepRequest {
					pattern:        "needle".to_string(),
					sub_path:       None,
					case_sensitive: true,
					multiline:      false,
					context:        0,
					limit:          10,
					skip:           5,
					gitignore:      true,
				},
				cancel,
			)
			.await
			.expect("grep skip past end");
		assert!(out.text.is_empty(), "empty text: {out:?}");
		assert_eq!(out.matches, 0, "no emitted matches: {out:?}");
		assert_eq!(out.matching_files, 1, "one matched file drives past-end: {out:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_single_file_root_honors_skip() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("a.txt"), "needle\n").expect("a file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = |skip: usize| GrepRequest {
			pattern: "needle".to_string(),
			sub_path: Some("a.txt".to_string()),
			case_sensitive: true,
			multiline: false,
			context: 0,
			limit: 10,
			skip,
			gitignore: true,
		};
		let skipped = search
			.grep_text(&request(1), cancel)
			.await
			.expect("single file skip");
		assert!(skipped.text.is_empty(), "single file skipped: {skipped:?}");
		assert_eq!(skipped.matches, 0, "no emitted matches: {skipped:?}");
		assert_eq!(skipped.matching_files, 1, "matched file counted: {skipped:?}");

		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let kept = search
			.grep_text(&request(0), cancel)
			.await
			.expect("single file kept");
		assert!(kept.text.contains("a.txt:1: needle"), "kept: {kept:?}");
		assert_eq!(kept.matches, 1, "one match: {kept:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn grep_non_multiline_skip_and_per_file_cap_preserve_typed_counts() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		let body = "needle\n".repeat(60);
		fs::write(dir.join("a.txt"), &body).expect("a file");
		fs::write(dir.join("b.txt"), "needle\n").expect("b file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = |skip: usize| GrepRequest {
			pattern: "needle".to_string(),
			sub_path: None,
			case_sensitive: true,
			multiline: false,
			context: 0,
			limit: 100,
			skip,
			gitignore: true,
		};
		let capped = search
			.grep_text(&request(0), cancel)
			.await
			.expect("capped grep");
		assert_eq!(
			capped.matches,
			MAX_GREP_MATCHES_PER_FILE + 1,
			"capped first file plus second file match: {capped:?}"
		);
		assert_eq!(capped.capped_files, 1, "hot file reported capped: {capped:?}");
		assert_eq!(capped.matching_files, 2, "both files matched: {capped:?}");
		// Skip past the first matching file: it only needs a match probe,
		// not every matched line, and the second file is emitted.
		let (_tx2, cancel2) = tokio::sync::watch::channel(false);
		let skipped = search
			.grep_text(&request(1), cancel2)
			.await
			.expect("skip grep");
		assert_eq!(skipped.matches, 1, "second file after skip: {skipped:?}");
		assert!(skipped.text.contains("b.txt:1: needle"), "b emitted: {skipped:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn ast_candidates_exclude_directories() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(dir.join("dir.rs")).expect("dir named like source");
		fs::write(dir.join("ok.rs"), "fn main() {}\n").expect("source");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		// A glob target uses the all-entry walk filter, which includes the
		// directory named `dir.rs`; ast candidates must still be files only.
		let out = search
			.ast_grep_text("fn main", Some("*.rs"), 0, 10, cancel)
			.await
			.expect("ast grep");
		assert_eq!(out.matches_returned, 1, "only the file matches: {out:?}");
		assert!(
			!out
				.parse_errors
				.iter()
				.any(|error| error.contains("dir.rs")),
			"directory is not a candidate: {:?}",
			out.parse_errors
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn ast_no_match_returns_typed_empty_output() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("a.rs"), "fn main() {}\n").expect("a file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let out = search
			.ast_grep_text("missing_call($X)", None, 0, 50, cancel)
			.await
			.expect("ast no match");
		assert!(out.text.is_empty(), "empty text: {out:?}");
		assert_eq!(out.total_matches, 0, "no matches: {out:?}");
		assert_eq!(out.matches_returned, 0, "none returned: {out:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn strict_read_enforces_cap_boundary_and_utf8() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let exact = dir.join("exact.txt");
		fs::write(&exact, "12345678").expect("exact file");
		assert_eq!(
			search.read_capped_strict(&exact, 8),
			Ok("12345678".to_string()),
			"exactly at cap is accepted"
		);
		let over = dir.join("over.txt");
		fs::write(&over, "123456789").expect("over file");
		assert_eq!(
			search.read_capped_strict(&over, 8),
			Err(StrictReadError::TooLarge),
			"one byte over cap is TooLarge, never truncated"
		);
		let invalid = dir.join("invalid.txt");
		fs::write(&invalid, [0xff_u8, b'a']).expect("invalid file");
		assert_eq!(
			search.read_capped_strict(&invalid, 8),
			Err(StrictReadError::InvalidUtf8),
			"invalid UTF-8 is an error, never lossy"
		);
		assert_eq!(
			search.read_capped_strict(&dir.join("missing.txt"), 8),
			Err(StrictReadError::Unreadable),
			"missing file is unreadable"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn ast_edit_preview_strict_read_skips_invalid_and_oversized() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		// Invalid UTF-8 candidate (would be lossy-replaced by read_capped).
		let mut bad_bytes = vec![0xff_u8, 0xfe_u8];
		bad_bytes.extend_from_slice(b"const a = foo(1);\n");
		fs::write(dir.join("bad.ts"), bad_bytes).expect("bad file");
		// Oversized candidate past the 4 MiB cap.
		let big_unit = "const a = foo(1);\n";
		let big = big_unit.repeat((4 * 1024 * 1024) / big_unit.len() + 1);
		assert!(big.len() as u64 > MAX_AST_FILE_BYTES, "big fixture exceeds cap");
		fs::write(dir.join("big.ts"), &big).expect("big file");
		fs::write(dir.join("good.ts"), "const a = foo(1);\n").expect("good file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let ops = vec![("foo(1)".to_string(), "bar(1)".to_string())];
		let paths = vec!["bad.ts".to_string(), "big.ts".to_string(), "good.ts".to_string()];
		let preview = search
			.ast_edit_preview(&ops, &paths, cancel)
			.await
			.expect("preview");
		let previewed: Vec<&str> = preview.files.iter().map(|f| f.path.as_str()).collect();
		assert_eq!(previewed, ["good.ts"], "only the strictly-readable file previews: {preview:?}");
		assert_eq!(preview.files[0].before, "const a = foo(1);\n", "before bytes verbatim");
		assert!(
			preview
				.parse_errors
				.iter()
				.any(|e| e.contains("bad.ts") && e.contains("invalid UTF-8")),
			"invalid UTF-8 reported per file: {:?}",
			preview.parse_errors
		);
		assert!(
			preview
				.parse_errors
				.iter()
				.any(|e| e.contains("big.ts") && e.contains("too large")),
			"oversized reported per file: {:?}",
			preview.parse_errors
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn ast_edit_preview_orders_candidates_by_path_not_mtime() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("test")));
		fs::create_dir_all(&dir).expect("dir");
		// Written a-then-b: list_files mtime ranking would surface b
		// (newest) first; the preview must be deterministic by path.
		fs::write(dir.join("a.ts"), "const a = foo(1);\n").expect("a file");
		fs::write(dir.join("b.ts"), "const b = foo(1);\n").expect("b file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let ops = vec![("foo(1)".to_string(), "bar(1)".to_string())];
		// Reversed input paths as well: output order must be sorted.
		let paths = vec!["b.ts".to_string(), "a.ts".to_string()];
		let preview = search
			.ast_edit_preview(&ops, &paths, cancel)
			.await
			.expect("preview");
		let previewed: Vec<&str> = preview.files.iter().map(|f| f.path.as_str()).collect();
		assert_eq!(previewed, ["a.ts", "b.ts"], "deterministic path order: {preview:?}");
		let _ = fs::remove_dir_all(&dir);
	}
	#[tokio::test]
	async fn error_paths_never_leak_host_root_prefix() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-file-search-test-{}", aragent_engine::unique_id("leak")));
		fs::create_dir_all(&dir).expect("dir");
		fs::write(dir.join("file.txt"), "hello\n").expect("file");
		let search = WalkerFileSearch::new(dir.clone()).expect("walker");
		let root_str = dir.to_string_lossy().into_owned();
		let canonical_str = fs::canonicalize(&dir)
			.expect("canon")
			.to_string_lossy()
			.into_owned();
		assert!(
			!search
				.display_rel(&dir.join("sub/a.rs"))
				.contains(&root_str)
		);
		assert!(
			!search
				.display_rel(Path::new("/definitely/outside/file.rs"))
				.contains("/definitely/outside")
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let err = search
			.grep_target(Some("file.txt"))
			.expect("single file ok");
		assert!(!err.0.is_dir());
		let _ = cancel;
		fs::create_dir_all(dir.join("sub")).expect("sub");
		let req = GrepRequest {
			pattern:        "hello".to_string(),
			sub_path:       Some("file.txt".to_string()),
			case_sensitive: true,
			multiline:      false,
			context:        0,
			limit:          10,
			skip:           0,
			gitignore:      true,
		};
		assert!(search.grep_text(&req, _tx.subscribe()).await.is_ok());
		let err = search
			.walk_entries(
				Path::new("/definitely/outside"),
				None,
				true,
				true,
				&cancel,
				Instant::now() + Duration::from_secs(5),
			)
			.expect_err("outside walk must fail");
		assert!(!err.message.contains("/definitely/outside"), "leaked outside: {}", err.message);
		assert!(!err.message.contains(&canonical_str), "leaked canonical: {}", err.message);
		let _ = fs::remove_dir_all(&dir);
		let leaked = format!("open failed at {canonical_str}/src/lib.rs");
		let sanitized = search.sanitize_error_text(&leaked);
		assert!(!sanitized.contains(&canonical_str), "sanitize_error_text leaked: {sanitized}");
		assert_eq!(sanitized, "open failed at src/lib.rs");
	}
}
