use std::{
	collections::{HashMap, HashSet},
	future::Future,
	path::Path,
	pin::Pin,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use pi_ast::{
	map::{RepoMapBuilder, RepoMapOptions},
	ops::resolve_language,
};
use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_bool, optional_str, optional_usize, required_nonempty_str},
	details::{FindDetails, to_value},
	domain::{ApiError, ErrorCode, Result},
	ports::{GitFileScope, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

const DEFAULT_FIND_LIMIT: usize = 20;
const MAX_FIND_LIMIT: usize = 50;
/// Walker listing cap (candidate universe before scoring).
const MAX_FIND_CANDIDATES: usize = 2000;
/// Candidate files actually read for content/RepoMap scoring in legacy
/// (strong path-match) mode.
const MAX_FIND_SCAN_FILES: usize = 64;
/// Lines read per scanned candidate (head window).
const MAX_FIND_SCAN_LINES: usize = 200;
/// Phase A: scored candidates kept as the primary scan set. Remaining
/// files follow in deterministic path order during an expanded scan.
const PHASE_A_KEEP: usize = 128;
/// Top path score at/above which filename confidence is treated as
/// strong and the legacy scan cap applies. Below it Phase B expands.
const STRONG_PATH_SCORE: u32 = 50;
/// Phase B budgets (C6): bounded total bytes/time and per-file bytes.
const DEFAULT_SCAN_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_SCAN_PER_FILE_BYTES: usize = 1024 * 1024;
const DEFAULT_SCAN_TIME: Duration = Duration::from_millis(1500);
const GIT_TRACKED_BONUS: i32 = 15;
const SOURCE_EXT_BONUS: i32 = 10;
const TEXT_EXT_BONUS: i32 = 4;
const LOCKFILE_PENALTY: i32 = 30;
const GENERATED_PENALTY: i32 = 20;
const MINIFIED_PENALTY: i32 = 15;

/// Bounded Phase B content-scan budget. The tool uses
/// [`ScanBudget::standard`]; tests inject tiny budgets through
/// `execute_with_budget` to exercise exhaustion deterministically.
#[derive(Debug, Clone, Copy)]
struct ScanBudget {
	total_bytes:    usize,
	total_time:     Duration,
	per_file_bytes: usize,
}

impl ScanBudget {
	fn standard() -> Self {
		Self {
			total_bytes:    DEFAULT_SCAN_TOTAL_BYTES,
			total_time:     DEFAULT_SCAN_TIME,
			per_file_bytes: DEFAULT_SCAN_PER_FILE_BYTES,
		}
	}
}
const MAX_FIND_SNIPPET_CHARS: usize = 160;
const MAX_FIND_KEYWORDS: usize = 16;
const MAX_RECENT_SCOPE: usize = 100;
/// Hard RepoMap caps fed only walker-selected source files.
const REPOMAP_MAX_FILES: usize = 16;
const REPOMAP_MAX_SYMBOLS: usize = 128;
const REPOMAP_PER_FILE_SYMBOLS: usize = 12;
/// Base bonus for a keyword matching the file stem or file name exactly.
const PATH_EXACT_BONUS: u32 = 60;
/// Margin granted to matches inside the file name over directory-only ones.
const PATH_FILENAME_BONUS: u32 = 20;
const PATH_CHAR_SCORE: i32 = 2;
const PATH_BOUNDARY_BONUS: i32 = 8;
const PATH_CAMEL_BONUS: i32 = 6;
const PATH_CONSECUTIVE_BONUS: i32 = 6;
const PATH_GAP_PENALTY: i32 = 1;

/// Semantic ranking slot is deliberately deferred: `pi_ast::SemanticOp`
/// (`crates/pi-ast/src/language/mod.rs:382`) is a capability matrix without
/// an embedding/model executor, and `ToolContext` has no embedding port, so
/// any semantic path would have no backend to call. Lexical + RepoMap
/// ranking is the active path; a future slice can add a semantic port behind
/// a hard timeout with this lexical result as fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FindScope {
	All,
	Git(GitFileScope),
}

impl FindScope {
	fn label(&self) -> String {
		match self {
			Self::All => "all".to_string(),
			Self::Git(GitFileScope::Tracked) => "tracked".to_string(),
			Self::Git(GitFileScope::Changed) => "changed".to_string(),
			Self::Git(GitFileScope::Staged) => "staged".to_string(),
			Self::Git(GitFileScope::Diff { rev }) => format!("diff:{rev}"),
			Self::Git(GitFileScope::Recent { count }) => format!("recent:{count}"),
		}
	}
}

struct FindArgs {
	query:    String,
	keywords: Vec<String>,
	pattern:  Option<String>,
	path:     Option<String>,
	scope:    FindScope,
	limit:    usize,
	hidden:   bool,
}

fn validate_scope_rev(rev: &str) -> Result<()> {
	let invalid = rev.is_empty()
		|| rev.starts_with('-')
		|| rev.contains('\0')
		|| rev.contains(':')
		|| rev.contains("..")
		|| rev.chars().any(char::is_whitespace);
	if invalid {
		return Err(ApiError::invalid_request("invalid git_scope revision"));
	}
	Ok(())
}

fn parse_git_scope(raw: Option<&str>) -> Result<FindScope> {
	let Some(value) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
		return Ok(FindScope::All);
	};
	let lower = value.to_ascii_lowercase();
	match lower.as_str() {
		"all" => Ok(FindScope::All),
		"tracked" => Ok(FindScope::Git(GitFileScope::Tracked)),
		"changed" => Ok(FindScope::Git(GitFileScope::Changed)),
		"staged" => Ok(FindScope::Git(GitFileScope::Staged)),
		_ if value
			.get(..5)
			.is_some_and(|prefix| prefix.eq_ignore_ascii_case("diff:")) =>
		{
			let rev = value[5..].trim();
			validate_scope_rev(rev)?;
			Ok(FindScope::Git(GitFileScope::Diff { rev: rev.to_string() }))
		},
		_ if value
			.get(..7)
			.is_some_and(|prefix| prefix.eq_ignore_ascii_case("recent:")) =>
		{
			let count_raw = value[7..].trim();
			let count = count_raw.parse::<usize>().map_err(|_| {
				ApiError::invalid_request("git_scope recent count must be a positive integer")
			})?;
			if count == 0 || count > MAX_RECENT_SCOPE {
				return Err(ApiError::invalid_request(format!(
					"git_scope recent count must be between 1 and {MAX_RECENT_SCOPE}"
				)));
			}
			Ok(FindScope::Git(GitFileScope::Recent { count }))
		},
		_ => Err(ApiError::invalid_request(
			"git_scope must be one of all, tracked, changed, staged, diff:<rev>, recent:<N>",
		)),
	}
}

fn tokenize_query(query: &str) -> Vec<String> {
	let mut keywords: Vec<String> = Vec::new();
	for token in query.split_whitespace() {
		let trimmed = token.trim_matches(|ch: char| {
			!ch.is_alphanumeric() && !matches!(ch, '_' | '-' | '.' | '/' | ':')
		});
		if trimmed.is_empty() {
			continue;
		}
		let lowered = trimmed.to_ascii_lowercase();
		if !keywords.contains(&lowered) {
			keywords.push(lowered);
		}
		if keywords.len() >= MAX_FIND_KEYWORDS {
			break;
		}
	}
	if keywords.is_empty() {
		let fallback = query.trim().to_ascii_lowercase();
		if !fallback.is_empty() {
			keywords.push(fallback);
		}
	}
	keywords
}

fn parse_args(args: &Value) -> Result<FindArgs> {
	ensure_only_keys(args, &["query", "pattern", "path", "git_scope", "limit", "hidden"])?;
	let query = required_nonempty_str(args, "query")?.trim().to_string();
	let keywords = tokenize_query(&query);
	if keywords.is_empty() {
		return Err(ApiError::invalid_request("find query must contain searchable terms"));
	}
	let pattern = optional_str(args, "pattern")?
		.map(str::trim)
		.filter(|value| !value.is_empty())
		.map(str::to_owned);
	let path = optional_str(args, "path")?
		.map(str::trim)
		.filter(|value| !value.is_empty())
		.map(str::to_owned);
	if path.as_deref().is_some_and(|value| value.contains('\0')) {
		return Err(ApiError::invalid_request("find path contains invalid characters"));
	}
	let scope = parse_git_scope(optional_str(args, "git_scope")?)?;
	let limit = optional_usize(args, "limit")?
		.map(|value| value.clamp(1, MAX_FIND_LIMIT))
		.unwrap_or(DEFAULT_FIND_LIMIT);
	let hidden = optional_bool(args, "hidden")?.unwrap_or(false);
	Ok(FindArgs { query, keywords, pattern, path, scope, limit, hidden })
}

struct Candidate {
	path:           String,
	original_index: usize,
	/// Keyword score only (path + content + RepoMap). Metadata never
	/// makes a file a match on its own; it only orders the scan.
	score:          u32,
	meta_score:     i32,
	best_match:     Option<(usize, usize, String)>,
}

impl Candidate {
	fn priority(&self) -> i64 {
		i64::from(self.score) + i64::from(self.meta_score)
	}
}

fn recent_bonus(age: Duration) -> i32 {
	if age <= Duration::from_secs(7 * 24 * 60 * 60) {
		8
	} else if age <= Duration::from_secs(30 * 24 * 60 * 60) {
		4
	} else if age <= Duration::from_secs(90 * 24 * 60 * 60) {
		2
	} else {
		0
	}
}

/// Phase A metadata score: git-tracked and source files scan earlier,
/// lockfile/generated/minified files later, recently modified files
/// slightly earlier. `tracked`/`age` are `None` when git metadata or a
/// filesystem root is unavailable, and then contribute nothing.
fn metadata_score(path: &str, tracked: Option<&HashSet<String>>, age: Option<Duration>) -> i32 {
	const SOURCE_EXTS: &[&str] = &[
		"rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "kts", "scala", "cs",
		"c", "h", "cc", "cpp", "cxx", "hpp", "rb", "php", "swift", "sh", "bash", "zsh", "pl", "pm",
		"r", "dart", "ex", "exs", "erl", "hs", "ml", "lua", "vue", "svelte",
	];
	const TEXT_EXTS: &[&str] = &[
		"md", "markdown", "txt", "json", "yaml", "yml", "toml", "xml", "html", "htm", "css", "scss",
		"csv", "ini", "cfg", "conf",
	];
	const LOCKFILE_NAMES: &[&str] = &[
		"cargo.lock",
		"package-lock.json",
		"yarn.lock",
		"pnpm-lock.yaml",
		"poetry.lock",
		"pipfile.lock",
		"composer.lock",
		"gemfile.lock",
		"go.sum",
	];
	let file_name = path.rsplit('/').next().unwrap_or(path);
	let lower_name = file_name.to_ascii_lowercase();
	let lower_path = path.to_ascii_lowercase();
	let ext = lower_name.rsplit_once('.').map_or("", |(_, e)| e);
	let mut score = 0i32;
	if tracked.is_some_and(|set| set.contains(path)) {
		score += GIT_TRACKED_BONUS;
	}
	if SOURCE_EXTS.contains(&ext) {
		score += SOURCE_EXT_BONUS;
	} else if TEXT_EXTS.contains(&ext) {
		score += TEXT_EXT_BONUS;
	}
	if LOCKFILE_NAMES.contains(&lower_name.as_str()) || ext == "lock" {
		score -= LOCKFILE_PENALTY;
	}
	if lower_path.contains("generated")
		|| lower_name.contains("_pb2.")
		|| lower_name.contains(".pb.")
	{
		score -= GENERATED_PENALTY;
	}
	if lower_name.contains(".min.") {
		score -= MINIFIED_PENALTY;
	}
	if let Some(age) = age {
		score += recent_bonus(age);
	}
	score
}

/// Largest char boundary at or below `cap` (capped at `text.len()`).
fn floor_char_boundary(text: &str, cap: usize) -> usize {
	let mut end = cap.min(text.len());
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	end
}

fn score_path(path: &str, keywords: &[String]) -> u32 {
	let file_name = path.rsplit('/').next().unwrap_or(path);
	let stem = file_name
		.rsplit_once('.')
		.map_or(file_name, |(stem, _)| stem);
	let mut score = 0u32;
	for keyword in keywords {
		if keyword.is_empty() {
			continue;
		}
		let exact = ascii_eq_ignore_case(stem, keyword) || ascii_eq_ignore_case(file_name, keyword);
		let mut keyword_score = match (
			fuzzy_subsequence_score(file_name, keyword),
			fuzzy_subsequence_score(path, keyword),
		) {
			(Some(file), Some(path)) => (file.saturating_add(PATH_FILENAME_BONUS)).max(path),
			(Some(file), None) => file.saturating_add(PATH_FILENAME_BONUS),
			(None, Some(path)) => path,
			(None, None) => 0,
		};
		if exact {
			keyword_score = keyword_score.saturating_add(PATH_EXACT_BONUS);
		}
		score = score.saturating_add(keyword_score);
	}
	score
}

fn ascii_eq_ignore_case(left: &str, right: &str) -> bool {
	left.len() == right.len()
		&& left
			.bytes()
			.zip(right.bytes())
			.all(|(left, right)| left.eq_ignore_ascii_case(&right))
}

/// Clean-room subsequence scorer: matches keyword bytes in order, rewarding
/// word-boundary and camelCase positions and consecutive runs while charging
/// for skipped characters.
fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> Option<u32> {
	const UNREACHABLE: i32 = i32::MIN / 2;
	let hay = haystack.as_bytes();
	let need = needle.as_bytes();
	if need.is_empty() || need.len() > hay.len() {
		return None;
	}
	let mut matched = 0usize;
	for &byte in hay {
		if byte.eq_ignore_ascii_case(&need[matched]) {
			matched += 1;
			if matched == need.len() {
				break;
			}
		}
	}
	if matched != need.len() {
		return None;
	}
	let width = need.len();
	let mut best = vec![UNREACHABLE; width];
	let mut at_prev = vec![UNREACHABLE; width];
	let mut next_best = vec![UNREACHABLE; width];
	let mut at_here = vec![UNREACHABLE; width];
	for (index, &byte) in hay.iter().enumerate() {
		for j in 0..width {
			let skipped = if j + 1 == width {
				best[j]
			} else if best[j] == UNREACHABLE {
				UNREACHABLE
			} else {
				best[j] - PATH_GAP_PENALTY
			};
			next_best[j] = skipped;
			at_here[j] = UNREACHABLE;
			if !byte.eq_ignore_ascii_case(&need[j]) {
				continue;
			}
			let match_score = PATH_CHAR_SCORE + position_bonus(hay, index);
			let candidate = if j == 0 {
				match_score
			} else {
				let mut source = best[j - 1];
				if at_prev[j - 1] != UNREACHABLE {
					source = source.max(at_prev[j - 1] + PATH_CONSECUTIVE_BONUS);
				}
				if source == UNREACHABLE {
					continue;
				}
				source + match_score
			};
			at_here[j] = candidate;
			if candidate > next_best[j] {
				next_best[j] = candidate;
			}
		}
		std::mem::swap(&mut best, &mut next_best);
		std::mem::swap(&mut at_prev, &mut at_here);
	}
	let raw = best[width - 1];
	if raw == UNREACHABLE {
		None
	} else {
		Some(raw.max(1) as u32)
	}
}

fn position_bonus(hay: &[u8], index: usize) -> i32 {
	if index == 0 {
		return PATH_BOUNDARY_BONUS;
	}
	let previous = hay[index - 1];
	if matches!(previous, b'/' | b'_' | b'-' | b'.') {
		return PATH_BOUNDARY_BONUS;
	}
	let current = hay[index];
	if current.is_ascii_uppercase() {
		if previous.is_ascii_lowercase() || previous.is_ascii_digit() {
			return PATH_CAMEL_BONUS;
		}
		if previous.is_ascii_uppercase()
			&& hay
				.get(index + 1)
				.is_some_and(|next| next.is_ascii_lowercase())
		{
			return PATH_CAMEL_BONUS;
		}
	}
	0
}

fn clip_snippet(line: &str) -> String {
	let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
	collapsed.chars().take(MAX_FIND_SNIPPET_CHARS).collect()
}

fn scan_content(text: &str, keywords: &[String]) -> (u32, Option<(usize, usize, String)>) {
	let mut score = 0u32;
	let mut best: Option<(usize, usize, usize, String)> = None;
	for (index, line) in text.lines().enumerate() {
		let lower = line.to_ascii_lowercase();
		let mut hits = 0usize;
		let mut first_col = usize::MAX;
		for keyword in keywords {
			if let Some(pos) = lower.find(keyword.as_str()) {
				hits += 1;
				first_col = first_col.min(lower[..pos].chars().count() + 1);
			}
		}
		if hits == 0 {
			continue;
		}
		score = score
			.saturating_add(8 * u32::try_from(hits).unwrap_or(u32::MAX))
			.min(400);
		let replace = best
			.as_ref()
			.is_none_or(|(best_hits, ..)| hits > *best_hits);
		if replace {
			let column = if first_col == usize::MAX {
				1
			} else {
				first_col
			};
			best = Some((hits, index + 1, column, clip_snippet(line)));
		}
	}
	(score, best.map(|(_, line, column, snippet)| (line, column, snippet)))
}

fn repo_map_boosts(scanned: &[(String, String)], keywords: &[String]) -> HashMap<String, u32> {
	let mut builder = RepoMapBuilder::new(RepoMapOptions {
		max_symbols:      REPOMAP_MAX_SYMBOLS,
		per_file_symbols: REPOMAP_PER_FILE_SYMBOLS,
		chat_files:       Vec::new(),
		mentioned_idents: keywords.to_vec(),
	});
	let mut fed: HashSet<String> = HashSet::new();
	for (path, text) in scanned.iter().take(REPOMAP_MAX_FILES) {
		let Ok(language) = resolve_language(None, Path::new(path.as_str())) else {
			continue;
		};
		builder.add(path, text, language);
		fed.insert(path.clone());
	}
	let ranking = builder.finish();
	let max_score = ranking
		.files
		.iter()
		.map(|file| file.score)
		.fold(0.0_f64, f64::max);
	if max_score <= 0.0 {
		return HashMap::new();
	}
	let mut boosts: HashMap<String, u32> = HashMap::new();
	for file in ranking.files {
		if file.score <= 0.0 || !fed.contains(&file.path) {
			continue;
		}
		let normalized = (file.score / max_score).clamp(0.0, 1.0);
		let boost = 1 + (normalized * 40.0).round() as u32;
		boosts.insert(file.path, boost);
	}
	boosts
}

/// `find` tool: ranked file/content search over the walker's gitignore-aware
/// file list (`FileSearch::list_files`) intersected with an optional git
/// scope (`GitPort::files_for_scope`), with lexical scoring plus a bounded
/// RepoMap boost over walker-selected source files.
pub struct FindTool;

impl Tool for FindTool {
	fn name(&self) -> &str {
		"find"
	}

	fn description(&self) -> &str {
		"Find files/code by keyword; respects .gitignore."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {"type": "string", "description": "case-insensitive keywords in paths/contents"},
				"pattern": {"type": "string", "description": "workspace glob filter (e.g. *.rs)"},
				"path": {"type": "string", "description": "workspace subdir or file"},
				"git_scope": {"type": "string", "description": "all (default), tracked, changed, staged, diff:<rev>, recent:<N>"},
				"limit": {"type": "number", "description": "1-50, default 20"},
				"hidden": {"type": "boolean", "description": "include hidden (default false)"}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("find {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let parsed = parse_args(args)?;
		if parsed.query.len() > max_text_bytes {
			return Err(ApiError::invalid_request("find query exceeds maximum size"));
		}
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(execute_with_budget(ctx, args, ScanBudget::standard()))
	}
}

async fn execute_with_budget(
	ctx: &ToolContext<'_>,
	args: Value,
	budget: ScanBudget,
) -> Result<ToolExecution> {
	if is_cancelled(&ctx.cancel) {
		return Err(ApiError::cancelled());
	}
	let started = Instant::now();
	let max = ctx.limits.max_output_bytes;
	let parsed = parse_args(&args)?;
	// Ask for one past the cap so a truncated candidate universe is
	// visible instead of silently reporting complete coverage.
	let listed = ctx
		.file_search
		.list_files(
			parsed.pattern.as_deref(),
			parsed.path.as_deref(),
			parsed.hidden,
			true,
			MAX_FIND_CANDIDATES.saturating_add(1),
			ctx.cancel.clone(),
		)
		.await?;
	let universe_capped = listed.paths.len() > MAX_FIND_CANDIDATES;
	let allowed: Option<HashSet<String>> = match &parsed.scope {
		FindScope::All => None,
		FindScope::Git(scope) => Some(ctx.git.files_for_scope(scope).await?.into_iter().collect()),
	};
	let tracked: Option<HashSet<String>> = match &parsed.scope {
		FindScope::All => match ctx.git.repo_info().await {
			Ok(Some(_)) => ctx
				.git
				.tracked_and_changed_files()
				.await
				.ok()
				.map(|files| files.into_iter().collect()),
			_ => None,
		},
		FindScope::Git(_) => None,
	};
	let mut candidates: Vec<Candidate> = Vec::new();
	for path in listed.paths.into_iter().take(MAX_FIND_CANDIDATES) {
		if path.ends_with('/') || path.is_empty() {
			continue;
		}
		if let Some(allowed) = &allowed
			&& !allowed.contains(&path)
		{
			continue;
		}
		let score = score_path(&path, &parsed.keywords);
		let meta_score = metadata_score(&path, tracked.as_ref(), None);
		let original_index = candidates.len();
		candidates.push(Candidate { path, original_index, score, meta_score, best_match: None });
	}
	if !candidates.is_empty() {
		let paths: Vec<String> = candidates.iter().map(|c| c.path.clone()).collect();
		let mut cancel = ctx.cancel.clone();
		let mtimes = tokio::select! {
			biased;
			_ = crate::ports::wait_cancelled(&mut cancel) => return Err(ApiError::cancelled()),
			values = ctx.workspace.modified_times_ms(&paths) => values,
		};
		let now_ms = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
			.unwrap_or(0);
		for (candidate, mtime_ms) in candidates.iter_mut().zip(mtimes) {
			if let Some(age_ms) = mtime_ms.and_then(|stamp| now_ms.checked_sub(stamp)) {
				candidate.meta_score += recent_bonus(Duration::from_millis(age_ms));
			}
		}
	}
	let candidate_count = candidates.len();
	// Phase A ordering: keyword path score plus metadata, with
	// deterministic path/index tie-breaks. The first
	// PHASE_A_KEEP entries are the primary candidate set.
	candidates.sort_by(|a, b| {
		b.priority()
			.cmp(&a.priority())
			.then_with(|| a.path.cmp(&b.path))
			.then_with(|| a.original_index.cmp(&b.original_index))
	});
	let top_path_score = candidates.first().map_or(0, |c| c.score);
	let weak_path_match = top_path_score < STRONG_PATH_SCORE;
	// Phase B scan order: scored order first; in weak mode the
	// remainder (beyond the Phase A keep set) follows in
	// deterministic path order up to the budget. Strong mode
	// keeps the legacy MAX_FIND_SCAN_FILES cap.
	let scan_order: Vec<usize> = if weak_path_match {
		let mut order: Vec<usize> = (0..candidates.len()).collect();
		if order.len() > PHASE_A_KEEP {
			order[PHASE_A_KEEP..].sort_by(|&a, &b| {
				candidates[a].path.cmp(&candidates[b].path).then_with(|| {
					candidates[a]
						.original_index
						.cmp(&candidates[b].original_index)
				})
			});
		}
		order
	} else {
		(0..candidates.len().min(MAX_FIND_SCAN_FILES)).collect()
	};
	let mut scanned: Vec<(String, String)> = Vec::new();
	let mut visited = 0usize;
	let mut scanned_files = 0usize;
	let mut scanned_bytes = 0usize;
	let mut byte_limit_hit = false;
	let mut time_limit_hit = false;
	for &index in &scan_order {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		if started.elapsed() >= budget.total_time {
			time_limit_hit = true;
			break;
		}
		if scanned_bytes >= budget.total_bytes {
			byte_limit_hit = true;
			break;
		}
		visited += 1;
		let path = candidates[index].path.clone();
		let remaining = budget.total_bytes - scanned_bytes;
		let cap = remaining.min(budget.per_file_bytes);
		// The byte budget is enforced at the read layer: a file is
		// never materialized past the remaining scan budget.
		let text = match ctx
			.workspace
			.read_text_prefix_cancelled(&path, MAX_FIND_SCAN_LINES, cap, ctx.cancel.clone())
			.await
		{
			Ok(text) => text,
			Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
			Err(_) => continue,
		};
		let end = floor_char_boundary(&text, cap);
		let truncated = &text[..end];
		scanned_bytes += truncated.len();
		if truncated.contains('\0') {
			continue;
		}
		scanned_files += 1;
		let (content_score, best_match) = scan_content(truncated, &parsed.keywords);
		candidates[index].score = candidates[index].score.saturating_add(content_score);
		candidates[index].best_match = best_match;
		if scanned.len() < REPOMAP_MAX_FILES {
			scanned.push((path, truncated.to_string()));
		}
	}
	let byte_limit_hit =
		byte_limit_hit || (visited < scan_order.len() && scanned_bytes >= budget.total_bytes);
	let boosts = repo_map_boosts(&scanned, &parsed.keywords);
	let boosted = boosts.len();
	// Post-loop analysis is inside the same wall-clock envelope: if
	// it pushed past the budget, report that honestly.
	let time_limit_hit = time_limit_hit || started.elapsed() >= budget.total_time;
	if !boosts.is_empty() {
		for candidate in &mut candidates {
			if let Some(boost) = boosts.get(&candidate.path) {
				candidate.score = candidate.score.saturating_add(*boost);
			}
		}
	}
	candidates.sort_by(|a, b| {
		b.score
			.cmp(&a.score)
			.then_with(|| b.meta_score.cmp(&a.meta_score))
			.then_with(|| a.path.cmp(&b.path))
			.then_with(|| a.original_index.cmp(&b.original_index))
	});
	let formatted: Vec<String> = candidates
		.iter()
		.filter(|candidate| candidate.score > 0)
		.take(parsed.limit)
		.map(|candidate| match &candidate.best_match {
			Some((line, column, snippet)) => {
				format!("{}:{}:{}: {}", candidate.path, line, column, snippet)
			},
			None => candidate.path.clone(),
		})
		.collect();
	let count = formatted.len();
	let legacy_cap_bound = scan_order.len() < candidate_count;
	let limit_bound = byte_limit_hit || time_limit_hit || legacy_cap_bound;
	let incomplete = limit_bound
		|| visited < scan_order.len()
		|| scanned_files < candidate_count
		|| universe_capped;
	let coverage_note = (weak_path_match || incomplete).then(|| {
		let mut note = if universe_capped {
			format!(
				"scanned {scanned_files} of at least {candidate_count} total files (walker capped at \
				 {MAX_FIND_CANDIDATES})"
			)
		} else {
			format!("scanned {scanned_files} of {candidate_count} total files")
		};
		if limit_bound {
			note.push_str(&format!("; content scan capped at {visited}/{candidate_count} files"));
		}
		if byte_limit_hit {
			note.push_str("; byte limit hit");
		}
		if time_limit_hit {
			note.push_str("; time limit hit");
		}
		if incomplete {
			note.push_str("; use grep for exhaustive search");
		} else {
			note.push_str("; coverage complete");
		}
		note
	});
	let body = if formatted.is_empty() {
		format!("No matches for '{}'", parsed.query)
	} else {
		formatted.join("\n")
	};
	let body = match coverage_note {
		Some(warning) => format!("{body}\n\nnote: {warning}"),
		None => body,
	};
	let (content, truncated) = crate::output_sink::bound_output(
		&body,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	let details = to_value(&FindDetails {
		query:      Some(parsed.query),
		scope:      Some(parsed.scope.label()),
		pattern:    parsed.pattern,
		path:       parsed.path,
		candidates: Some(candidate_count),
		scanned:    Some(scanned_files),
		boosted:    Some(boosted),
		count:      Some(count),
		results:    (!formatted.is_empty()).then_some(formatted),
		truncated:  Some(truncated),
	});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

#[cfg(test)]
mod tests {
	use std::{sync::Arc, time::Duration};

	use serde_json::json;

	use super::*;
	use crate::{
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{
			AstGrepOutput, CancelSignal, CheckpointRef, FileSearch, GitPort, GlobOutput, GrepOutput,
			GrepRequest, RepoInfo, RepoStatus, ToolLimits,
		},
	};

	struct FakeFileSearch {
		paths: Vec<String>,
	}

	#[async_trait::async_trait]
	impl FileSearch for FakeFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput { paths: self.paths.clone() })
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	struct FakeGitPort {
		files: Vec<String>,
	}

	#[async_trait::async_trait]
	impl GitPort for FakeGitPort {
		async fn repo_info(&self) -> Result<Option<RepoInfo>> {
			Ok(None)
		}

		async fn status(&self) -> Result<RepoStatus> {
			Err(ApiError::internal("unused"))
		}

		async fn diff(&self, _request: &crate::ports::GitDiffRequest) -> Result<String> {
			Err(ApiError::internal("unused"))
		}

		async fn log(
			&self,
			_request: &crate::ports::GitLogRequest,
		) -> Result<Vec<crate::ports::GitCommit>> {
			Err(ApiError::internal("unused"))
		}

		async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
			Err(ApiError::internal("unused"))
		}

		async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
			Ok(self.files.clone())
		}

		async fn files_for_scope(&self, _scope: &GitFileScope) -> Result<Vec<String>> {
			Ok(self.files.clone())
		}

		async fn create_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn restore_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
			Err(ApiError::internal("unused"))
		}
	}

	fn test_ctx(
		paths: Vec<String>,
		git_files: Vec<String>,
		workspace: Arc<MemoryWorkspace>,
	) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let mut ctx = ToolContext::new(
			workspace,
			Arc::new(FakeFileSearch { paths }),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		ctx.git = Arc::new(FakeGitPort { files: git_files });
		ctx
	}

	#[test]
	fn score_path_prefers_boundary_and_camel_matches_over_plain_subsequences() {
		let keyword = vec!["hc".to_string()];
		let boundary = score_path("src/http_client.rs", &keyword);
		let camel = score_path("src/HttpClient.rs", &keyword);
		let plain = score_path("src/hatchcover.rs", &keyword);
		assert!(boundary > plain, "boundary={boundary} plain={plain}");
		assert!(camel > plain, "camel={camel} plain={plain}");
	}

	#[test]
	fn score_path_exact_basename_wins_and_gaps_cost() {
		let find = vec!["find".to_string()];
		let exact = score_path("src/find.rs", &find);
		let partial = score_path("src/finder.rs", &find);
		let neither = score_path("src/other.rs", &find);
		assert!(exact > partial, "exact={exact} partial={partial}");
		assert!(partial > neither, "partial={partial} neither={neither}");
		assert_eq!(neither, 0);
		let contiguous = score_path("src/abcdef.rs", &["abc".to_string()]);
		let gapped = score_path("src/axbxcdef.rs", &["abc".to_string()]);
		assert!(contiguous > gapped, "contiguous={contiguous} gapped={gapped}");
	}

	#[tokio::test]
	async fn equal_score_paths_sort_by_path_deterministically() {
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("zeta/find.rs", "nothing here\n"),
			("alpha/find.rs", "nothing here\n"),
		]));
		let paths = vec!["zeta/find.rs".to_string(), "alpha/find.rs".to_string()];
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "find"}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		let alpha = content.find("alpha/find.rs").expect("alpha present");
		let zeta = content.find("zeta/find.rs").expect("zeta present");
		assert!(alpha < zeta, "equal scores must order by path: {content}");
	}

	#[test]
	fn parses_git_scope_catalog() {
		assert_eq!(parse_git_scope(None).expect("default"), FindScope::All);
		assert_eq!(parse_git_scope(Some("all")).expect("all"), FindScope::All);
		assert_eq!(
			parse_git_scope(Some("tracked")).expect("tracked"),
			FindScope::Git(GitFileScope::Tracked)
		);
		assert_eq!(
			parse_git_scope(Some("changed")).expect("changed"),
			FindScope::Git(GitFileScope::Changed)
		);
		assert_eq!(
			parse_git_scope(Some("staged")).expect("staged"),
			FindScope::Git(GitFileScope::Staged)
		);
		assert_eq!(
			parse_git_scope(Some("diff:HEAD~1")).expect("diff"),
			FindScope::Git(GitFileScope::Diff { rev: "HEAD~1".to_string() })
		);
		assert_eq!(
			parse_git_scope(Some("recent:5")).expect("recent"),
			FindScope::Git(GitFileScope::Recent { count: 5 })
		);
		for bad in [
			"nope",
			"diff:",
			"diff:-bad",
			"diff:HEAD:path",
			"recent:",
			"recent:0",
			"recent:101",
			"recent:abc",
		] {
			assert!(parse_git_scope(Some(bad)).is_err(), "{bad} must be rejected");
		}
		assert_eq!(parse_git_scope(Some("recent:5")).expect("recent").label(), "recent:5");
		assert_eq!(parse_git_scope(Some("diff:HEAD~1")).expect("diff").label(), "diff:HEAD~1");
	}

	#[tokio::test]
	async fn ranks_path_and_content_matches_within_git_scope() {
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("src/main.rs", "fn main() {\n    let needle = 1;\n}\n"),
			("docs/needle.md", "a needle in docs\n"),
			("other.txt", "no match here\n"),
		]));
		let paths: Vec<String> = ["src/main.rs", "docs/needle.md", "other.txt", "src/sub/"]
			.iter()
			.map(|path| (*path).to_string())
			.collect();
		let git_files = vec!["src/main.rs".to_string(), "other.txt".to_string()];
		let ctx = test_ctx(paths, git_files, workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "needle", "git_scope": "tracked", "limit": 10}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(content.contains("src/main.rs:2:"), "{content}");
		assert!(content.contains("needle"), "{content}");
		assert!(!content.contains("other.txt"), "zero-score path must not be reported: {content}");
		assert!(
			!content.contains("docs/needle.md"),
			"tracked scope must exclude untracked path: {content}"
		);
		let details = result.details.expect("details");
		assert_eq!(details["scope"], json!("tracked"));
		assert_eq!(details["query"], json!("needle"));
		assert!(details["count"].as_u64().expect("count") >= 1);
		assert!(details["candidates"].as_u64().expect("candidates") >= 1);
	}

	#[tokio::test]
	async fn default_scope_uses_walker_listing_and_skips_directories() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "alpha beta\n")]));
		let paths = vec!["a.txt".to_string(), "dir/".to_string()];
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "alpha"}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(content.contains("a.txt:1:"), "{content}");
		assert!(!content.contains("dir/"), "{content}");
		let details = result.details.expect("details");
		assert_eq!(details["scope"], json!("all"));
		assert_eq!(details["count"], json!(1));
	}

	#[tokio::test]
	async fn capped_scan_note_has_no_stray_dot() {
		let paths: Vec<String> = (0..=MAX_FIND_SCAN_FILES)
			.map(|i| format!("find{i}.rs"))
			.collect();
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		for path in &paths {
			workspace
				.files
				.lock()
				.expect("files lock")
				.insert(path.clone(), "fn main() {}\n".to_string());
		}
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "find"}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(
			content.contains(&format!(
				"\n\nnote: scanned {MAX_FIND_SCAN_FILES} of {} total files; content scan capped at \
				 {MAX_FIND_SCAN_FILES}/{} files",
				MAX_FIND_SCAN_FILES + 1,
				MAX_FIND_SCAN_FILES + 1
			)),
			"{content}"
		);
		assert!(!content.contains("note:."), "stray dot in capped note: {content}");
	}

	#[test]
	fn metadata_score_prefers_tracked_source_and_recent_over_lockfile() {
		let tracked: HashSet<String> = ["src/main.rs".to_string()].into_iter().collect();
		let day = Duration::from_secs(24 * 60 * 60);
		let tracked_source = metadata_score("src/main.rs", Some(&tracked), Some(day));
		let untracked_source = metadata_score("src/other.rs", Some(&tracked), Some(day));
		let old_source = metadata_score("src/other.rs", Some(&tracked), Some(day * 365));
		let lockfile = metadata_score("Cargo.lock", Some(&tracked), Some(day));
		let plain_source = metadata_score("src/app.js", None, None);
		let minified = metadata_score("src/app.min.js", None, None);
		assert!(tracked_source > untracked_source, "{tracked_source} vs {untracked_source}");
		assert!(untracked_source > old_source, "{untracked_source} vs {old_source}");
		assert!(plain_source > lockfile, "{plain_source} vs {lockfile}");
		assert!(plain_source > minified, "{plain_source} vs {minified}");
	}

	#[tokio::test]
	async fn weak_path_match_expanded_scan_finds_content_in_180th_file() {
		let owned: Vec<(String, String)> = (0..220)
			.map(|i| {
				let content = if i == 179 {
					"the zebraquark lives here\n".to_string()
				} else {
					"ordinary filler text\n".to_string()
				};
				(format!("file{i:03}.txt"), content)
			})
			.collect();
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		for (path, content) in &owned {
			workspace
				.files
				.lock()
				.expect("files lock")
				.insert(path.clone(), content.clone());
		}
		let paths: Vec<String> = owned.iter().map(|(path, _)| path.clone()).collect();
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "zebraquark", "limit": 10}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(content.contains("file179.txt:1:5:"), "{content}");
		assert!(content.contains("zebraquark"), "{content}");
		assert!(
			content.contains("scanned 220 of 220 total files"),
			"coverage must be reported: {content}"
		);
		assert!(content.contains("coverage complete"), "{content}");
		let details = result.details.expect("details");
		assert_eq!(details["candidates"], json!(220));
		assert_eq!(details["scanned"], json!(220));
		assert_eq!(details["count"], json!(1));
	}

	#[tokio::test]
	async fn byte_budget_exhaustion_reports_coverage() {
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("f0.txt", "needle plus plenty more text here\n"),
			("f1.txt", "needle plus plenty more text here\n"),
			("f2.txt", "needle plus plenty more text here\n"),
			("f3.txt", "needle plus plenty more text here\n"),
			("f4.txt", "needle plus plenty more text here\n"),
		]));
		let paths: Vec<String> = (0..5).map(|i| format!("f{i}.txt")).collect();
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let budget = ScanBudget {
			total_bytes:    10,
			total_time:     Duration::from_secs(30),
			per_file_bytes: 1024,
		};
		let result = execute_with_budget(&ctx, json!({"query": "needle"}), budget)
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(
			content.contains(
				"scanned 1 of 5 total files; content scan capped at 1/5 files; byte limit hit"
			),
			"{content}"
		);
		assert!(!content.contains(";;"), "double punctuation: {content}");
		let details = result.details.expect("details");
		assert_eq!(details["candidates"], json!(5));
		assert_eq!(details["scanned"], json!(1));
	}

	#[tokio::test]
	async fn time_budget_exhaustion_reports_coverage() {
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("f0.txt", "needle here\n"),
			("f1.txt", "needle here\n"),
			("f2.txt", "needle here\n"),
		]));
		let paths: Vec<String> = (0..3).map(|i| format!("f{i}.txt")).collect();
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let budget = ScanBudget {
			total_bytes:    1024 * 1024,
			total_time:     Duration::ZERO,
			per_file_bytes: 1024,
		};
		let result = execute_with_budget(&ctx, json!({"query": "needle"}), budget)
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(content.contains("No matches"), "{content}");
		assert!(
			content.contains(
				"scanned 0 of 3 total files; content scan capped at 0/3 files; time limit hit"
			),
			"{content}"
		);
		let details = result.details.expect("details");
		assert_eq!(details["scanned"], json!(0));
	}

	#[tokio::test]
	async fn walker_cap_is_reported_honestly() {
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let paths: Vec<String> = (0..=MAX_FIND_CANDIDATES)
			.map(|i| format!("f{i:04}.txt"))
			.collect();
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let budget = ScanBudget {
			total_bytes:    1024 * 1024,
			total_time:     Duration::ZERO,
			per_file_bytes: 1024,
		};
		let result = execute_with_budget(&ctx, json!({"query": "needle"}), budget)
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(
			content.contains("walker capped at 2000"),
			"truncated universe must be disclosed: {content}"
		);
		assert!(content.contains("at least 2000"), "candidate total is a lower bound: {content}");
		assert!(!content.contains("coverage complete"), "{content}");
	}

	#[tokio::test]
	async fn binary_and_unlisted_files_are_not_returned() {
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("bin.txt", "\0needle binary\n"),
			("plain.txt", "nothing here\n"),
			("ignored.txt", "needle ignored\n"),
		]));
		// The walker (list_files) excludes ignored.txt, so it never
		// becomes a candidate; bin.txt is listed but skipped as binary.
		let paths = vec!["bin.txt".to_string(), "plain.txt".to_string()];
		let ctx = test_ctx(paths, Vec::new(), workspace);
		let result = FindTool
			.execute(&ctx, json!({"query": "needle"}))
			.await
			.expect("find executes");
		let content = result.content.expect("content");
		assert!(content.contains("No matches"), "{content}");
		assert!(!content.contains("bin.txt"), "binary must not match: {content}");
		assert!(!content.contains("ignored.txt"), "unlisted must not match: {content}");
	}
	#[test]
	fn schema_is_closed_and_validation_rejects_bad_args() {
		let tool = FindTool;
		assert_eq!(tool.name(), "find");
		assert_eq!(tool.schema()["additionalProperties"], json!(false));
		assert!(tool.validate(&json!({"query": "needle"}), 1024).is_ok());
		assert!(
			tool
				.validate(&json!({"query": "needle", "git_scope": "bogus"}), 1024)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"query": "needle", "bogus": 1}), 1024)
				.is_err()
		);
		assert!(tool.validate(&json!({}), 1024).is_err());
		assert!(tool.validate(&json!({"query": "   "}), 1024).is_err());
	}
}
