use std::{
	collections::HashSet,
	fs,
	io::{BufRead, BufReader, Read, Write},
	path::{Path, PathBuf},
	sync::{Arc, atomic::AtomicBool},
};

use aragent_engine::{
	ApiError, BoundedFile, CancelSignal, ErrorCode, LineRange, ReadRangeSlice, ReadRangesResult,
	Result, WHOLE_FILE_READ_LIMIT, Workspace, is_cancelled, merge_line_ranges, slice_read_ranges,
	slice_read_text, validate_read_range, wait_cancelled,
};
use async_trait::async_trait;

use crate::{
	atomic_write::{AbortGuard, AtomicWriteOptions, CommitGate, DirSync, atomic_write_sync},
	io_error,
	paths::{AbsPath, ContainError, ContainedRoot, set_dir_mode},
};

const MAX_READ_BYTES: u64 = WHOLE_FILE_READ_LIMIT as u64;
const FILE_MODE: u32 = 0o600;

/// Workspace temp subdir for short-lived host/tool files (the `eval`
/// cell and the shell `TMPDIR`): single source so the workspace and
/// `PiShellAdapter` cannot drift apart.
pub(crate) const TEMP_DIR_NAME: &str = ".aragent-tmp";

/// Host private cache subdir for staged hook payloads (outside the
/// agent-writable workspace; see `Workspace::stage_private_file`).
const HOOK_PAYLOAD_DIR_NAME: &str = "hook-payloads";

/// External context-file bounds: walk at most 16 ancestor dirs above the
/// workspace root (stopping at the filesystem root) and collect at most 24
/// out-of-workspace files; the engine's prompt caps still apply on top.
const MAX_ANCESTOR_DIRS: usize = 16;
const MAX_EXTERNAL_CONTEXT_FILES: usize = 24;
/// Filenames harvested per ancestor dir, in engine root-file order.
/// Ancestor-walk principle from legacy `discover_agents_md`
/// (crates/aragent/src/prompts.rs:572-601, AGENTS.md root → cwd), extended
/// to the CLAUDE.md/GEMINI.md names the engine already loads at the root.
const ANCESTOR_CONTEXT_NAMES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", "GEMINI.md"];
/// User-level names from the host support dir, legacy order
/// (crates/aragent/src/prompts.rs:525-536: project first, user RULES/AGENTS).
const USER_CONTEXT_NAMES: [&str; 2] = ["RULES.md", "AGENTS.md"];

pub struct AppPrivateWorkspace {
	contained:        ContainedRoot,
	/// Host support/config dir for user-level context files (bridge passes
	/// the sessions dir's parent, Kotlin `configDir`); `None` disables
	/// user-level harvesting.
	user_context_dir: Option<PathBuf>,
	/// `<root>/.aragent-tmp`, created at construction (mirrors the
	/// shell adapter's precreation so `TMPDIR` and the `eval` temp
	/// cell share one dir).
	tmp_dir_path:     PathBuf,
	/// Host private cache dir for hook payload staging
	/// (`<cache_dir>/hook-payloads`); `None` makes staging unavailable.
	cache_dir:        Option<PathBuf>,
}

impl AppPrivateWorkspace {
	pub fn new(root: PathBuf) -> Result<Self> {
		Self::with_user_context_dir(root, None)
	}

	pub fn with_user_context_dir(root: PathBuf, user_context_dir: Option<PathBuf>) -> Result<Self> {
		fs::create_dir_all(&root).map_err(io_error)?;
		set_dir_mode(&root);
		let contained = ContainedRoot::new(&root).map_err(io_error)?;
		let tmp_dir_path = contained.root().join(TEMP_DIR_NAME);
		fs::create_dir_all(&tmp_dir_path).map_err(io_error)?;
		set_dir_mode(&tmp_dir_path);
		Ok(Self { contained, user_context_dir, tmp_dir_path, cache_dir: None })
	}

	/// Enable hook payload staging under the host private cache dir.
	#[must_use]
	pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
		self.cache_dir = Some(cache_dir);
		self
	}

	/// Read one external candidate: canonical-path dedupe, regular-file and
	/// bounded read (oversize/unreadable renders as absent), blank skipped.
	fn push_external(
		candidate: &Path,
		seen: &mut HashSet<PathBuf>,
		out: &mut Vec<(String, String)>,
	) {
		let Ok(canonical) = fs::canonicalize(candidate) else {
			return;
		};
		if !canonical.is_file() || !seen.insert(canonical.clone()) {
			return;
		}
		let Ok(content) = read_bounded(&canonical, "context file is too large to read", None) else {
			return;
		};
		if !content.trim().is_empty() {
			out.push((canonical.to_string_lossy().into_owned(), content));
		}
	}

	#[must_use]
	pub fn root(&self) -> &Path {
		self.contained.root()
	}

	/// `bash` `cwd` helper: an absolute cwd must already be inside the
	/// workspace (canonicalized and rechecked by `ContainedRoot`), a
	/// relative one resolves against the root; escapes are rejected with
	/// the workspace messages above.
	pub fn resolve_cwd(&self, cwd: &str) -> Result<PathBuf> {
		self
			.contained
			.resolve_cwd(cwd)
			.map_err(ContainError::into_api_error)
	}

	fn modified_times_ms_sync(&self, paths: &[String]) -> Vec<Option<u64>> {
		paths
			.iter()
			.map(|path| {
				let target = self.resolve_existing(path).ok()?;
				let modified = fs::metadata(&target).ok()?.modified().ok()?;
				let millis = modified
					.duration_since(std::time::UNIX_EPOCH)
					.ok()?
					.as_millis();
				Some(u64::try_from(millis).unwrap_or(u64::MAX))
			})
			.collect()
	}

	fn resolve_existing(&self, path: &str) -> Result<PathBuf> {
		// Bare `.`/`./` normalized to an empty relative path: this surface
		// rejects it as an invalid path (search resolves it to the root).
		let relative = self
			.contained
			.lexical_relative(path, AbsPath::Reject)
			.map_err(ContainError::into_api_error)?;
		if relative.as_os_str().is_empty() {
			return Err(ApiError::invalid_request("invalid workspace path"));
		}
		let canonical = self
			.contained
			.resolve_existing(path, AbsPath::Reject)
			.map_err(ContainError::into_api_error)?;
		if !canonical.is_file() {
			return Err(ApiError::invalid_request("path is not a regular file"));
		}
		Ok(canonical)
	}

	/// POSIX permission bits of an existing workspace file (used by
	/// staging/rollback to restore a deleted or moved file's mode).
	fn file_mode_sync(&self, path: &str) -> Result<Option<u32>> {
		let target = self.resolve_existing(path)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			Ok(Some(
				fs::metadata(&target)
					.map_err(io_error)?
					.permissions()
					.mode() & 0o7777,
			))
		}
		#[cfg(not(unix))]
		{
			let _ = target;
			Ok(None)
		}
	}

	/// Shared async write path for normal writes (`mode = None`, derive
	/// the mode from an existing file or shebang policy) and rollback
	/// restores (`mode = Some(bits)`, preserve the exact POSIX mode).
	async fn write_text_with_mode_bits(
		&self,
		path: &str,
		content: &str,
		mode: Option<u32>,
		external_cancel: Option<CancelSignal>,
	) -> Result<()> {
		if let Some(cancel) = &external_cancel
			&& is_cancelled(cancel)
		{
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let target = tokio::task::spawn_blocking(move || workspace.resolve_new_file(&path))
			.await
			.map_err(blocking_error)??;
		write_atomic_with_mode(
			self.contained.root(),
			&target,
			content.as_bytes(),
			mode,
			external_cancel,
		)
		.await
	}

	async fn edit_text_inner(
		&self,
		path: &str,
		old: &str,
		new: &str,
		external_cancel: Option<CancelSignal>,
	) -> Result<()> {
		if let Some(cancel) = &external_cancel
			&& is_cancelled(cancel)
		{
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let old = old.to_owned();
		let new = new.to_owned();
		let (root, target, bytes) =
			tokio::task::spawn_blocking(move || workspace.edit_text_sync(&path, &old, &new))
				.await
				.map_err(blocking_error)??;
		write_atomic_with_mode(&root, &target, &bytes, None, external_cancel).await
	}

	fn resolve_new_file(&self, path: &str) -> Result<PathBuf> {
		let (parent, file_name) = self
			.contained
			.resolve_parent_create(path)
			.map_err(ContainError::into_api_error)?;
		let target = parent.join(&file_name);
		match fs::symlink_metadata(&target) {
			Ok(metadata) => {
				if metadata.file_type().is_symlink() || !metadata.is_file() {
					return Err(ApiError::invalid_request("target is not a regular file"));
				}
			},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		Ok(target)
	}

	/// Host-side removal for `eval` temp cells: lexical traversal
	/// guard (`AbsPath::Reject`, so `..`/absolute escape), canonical
	/// parent containment recheck when the target exists (a symlinked
	/// parent must not redirect the delete outside the root), and
	/// `NotFound` → `Ok` so cancel/timeout cleanup is idempotent. A
	/// symlinked target itself is unlinked, never followed.
	fn remove_file_sync(&self, rel: &str) -> Result<()> {
		let relative = self
			.contained
			.lexical_relative(rel, AbsPath::Reject)
			.map_err(ContainError::into_api_error)?;
		if relative.as_os_str().is_empty() {
			return Err(ApiError::invalid_request("invalid workspace path"));
		}
		let Some(file_name) = relative.file_name().map(|name| name.to_owned()) else {
			return Err(ApiError::invalid_request("invalid workspace path"));
		};
		let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
		let mut parent = self.contained.root().to_path_buf();
		for component in parent_relative.components() {
			let std::path::Component::Normal(part) = component else {
				return Err(ApiError::invalid_request("path must stay inside the workspace"));
			};
			parent.push(part);
		}
		if fs::symlink_metadata(parent.join(&file_name)).is_err() {
			return Ok(());
		}
		let canonical_parent = fs::canonicalize(&parent).map_err(io_error)?;
		if !canonical_parent.starts_with(self.contained.root()) {
			return Err(ApiError::invalid_request("path escapes the workspace"));
		}
		match fs::remove_file(canonical_parent.join(&file_name)) {
			Ok(()) => Ok(()),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(error) => Err(io_error(error)),
		}
	}

	/// `<cache_dir>/hook-payloads` (created on demand), or
	/// `Unavailable` when the host configured no private cache dir.
	fn hook_payload_dir(&self) -> Result<PathBuf> {
		let cache_dir = self.cache_dir.as_ref().ok_or_else(|| {
			ApiError::new(ErrorCode::Unavailable, "private file staging is not available in this host")
		})?;
		Ok(cache_dir.join(HOOK_PAYLOAD_DIR_NAME))
	}

	/// Exclusive-create (`O_CREAT | O_EXCL`, mode 0600) a staged private
	/// file and return its absolute path. `name` must be a plain single
	/// path component: it never reaches the workspace, so no traversal
	/// or separator may smuggle the write elsewhere.
	fn stage_private_file_sync(&self, name: &str, content: &str) -> Result<String> {
		if name.is_empty()
			|| name == "."
			|| name == ".."
			|| name.contains('/')
			|| name.contains('\\')
			|| name.contains('\0')
		{
			return Err(ApiError::invalid_request("invalid private file name"));
		}
		let dir = self.hook_payload_dir()?;
		fs::create_dir_all(&dir).map_err(io_error)?;
		set_dir_mode(&dir);
		let target = dir.join(name);
		let mut options = fs::OpenOptions::new();
		options.write(true).create_new(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(FILE_MODE);
		}
		let mut file = options.open(&target).map_err(io_error)?;
		if let Err(error) = file.write_all(content.as_bytes()) {
			let _ = fs::remove_file(&target);
			return Err(io_error(error));
		}
		Ok(target.to_string_lossy().into_owned())
	}

	/// Remove a staged private file: only a direct child of the staging
	/// dir may be deleted (no traversal out of it), and a missing file
	/// is success (cleanup must be idempotent under cancel/timeout races).
	fn remove_private_file_sync(&self, abs_path: &str) -> Result<()> {
		let dir = self.hook_payload_dir()?;
		let target = Path::new(abs_path);
		if target.parent() != Some(dir.as_path()) {
			return Err(ApiError::invalid_request(
				"private file path is outside the staging directory",
			));
		}
		match fs::remove_file(target) {
			Ok(()) => Ok(()),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(error) => Err(io_error(error)),
		}
	}

	fn external_context_files_sync(&self, cancel: Option<&CancelSignal>) -> Vec<(String, String)> {
		let mut seen: HashSet<PathBuf> = HashSet::new();
		let mut out: Vec<(String, String)> = Vec::new();
		if cancel.is_some_and(is_cancelled) {
			return out;
		}
		if let Some(dir) = &self.user_context_dir {
			for name in USER_CONTEXT_NAMES {
				if cancel.is_some_and(is_cancelled) {
					return out;
				}
				Self::push_external(&dir.join(name), &mut seen, &mut out);
			}
		}
		let mut ancestors: Vec<PathBuf> = Vec::new();
		let mut current = self.contained.root().parent().map(Path::to_path_buf);
		while let Some(dir) = current {
			let parent = dir.parent().map(Path::to_path_buf);
			let at_fs_root = parent.is_none() || parent.as_deref() == Some(dir.as_path());
			ancestors.push(dir);
			if ancestors.len() >= MAX_ANCESTOR_DIRS || at_fs_root {
				break;
			}
			current = parent;
		}
		ancestors.reverse();
		for dir in ancestors {
			for name in ANCESTOR_CONTEXT_NAMES {
				if cancel.is_some_and(is_cancelled) || out.len() >= MAX_EXTERNAL_CONTEXT_FILES {
					return out;
				}
				Self::push_external(&dir.join(name), &mut seen, &mut out);
			}
		}
		out
	}

	fn edit_text_sync(
		&self,
		path: &str,
		old: &str,
		new: &str,
	) -> Result<(PathBuf, PathBuf, Vec<u8>)> {
		if old.is_empty() {
			return Err(ApiError::invalid_request("old text must not be empty"));
		}
		let target = self.resolve_existing(path)?;
		let text = read_bounded(&target, "file is too large to read", None)?;
		// OMP parity (edit/modes/replace.ts): search in LF-normalized space,
		// restore the file's dominant ending and BOM on write.
		let (bom, body) = match text.strip_prefix('\u{feff}') {
			Some(rest) => (true, rest),
			None => (false, text.as_str()),
		};
		let crlf = body.contains("\r\n");
		let lf_text = body.replace("\r\n", "\n");
		let lf_old = old.replace("\r\n", "\n");
		let lf_new = new.replace("\r\n", "\n");
		if lf_old == lf_new {
			return Err(ApiError::invalid_request("edit does not change the file"));
		}
		let matches = lf_text.matches(lf_old.as_str()).count();
		if matches != 1 {
			let mut lines: Vec<String> = Vec::new();
			for (index, _) in lf_text.match_indices(lf_old.as_str()) {
				let line = 1 + lf_text[..index].bytes().filter(|b| *b == b'\n').count();
				lines.push(line.to_string());
				if lines.len() >= 5 {
					break;
				}
			}
			let hint = if lines.is_empty() {
				String::new()
			} else {
				format!(" at lines {}", lines.join(", "))
			};
			return Err(ApiError::invalid_request(format!(
				"expected exactly one match, found {matches}{hint}"
			)));
		}
		let replaced = lf_text.replacen(lf_old.as_str(), lf_new.as_str(), 1);
		let restored = if crlf {
			replaced.replace('\n', "\r\n")
		} else {
			replaced
		};
		let out = if bom {
			format!("\u{feff}{restored}")
		} else {
			restored
		};
		Ok((self.contained.root().to_path_buf(), target, out.into_bytes()))
	}

	fn read_text_sync(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
		cancel: Option<&CancelSignal>,
	) -> Result<String> {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		// Strict 1-based window (0 / negative+limit / limit 0 error);
		// validated here so direct trait callers cannot smuggle an
		// invalid window past the read tool's own validation.
		validate_read_range(offset, limit)?;
		let target = self.resolve_existing(path)?;
		// Files past the cap are window-read by streaming: skip
		// `offset - 1` lines (or keep the tail for a negative offset),
		// collect up to `limit` lines bounded by the cap, and mark
		// truncation when the cap stops collection — never a
		// whole-file rejection.
		if fs::metadata(&target).map_or(0, |meta| meta.len()) > MAX_READ_BYTES {
			return match offset {
				Some(value) if value < 0 => {
					let tail = usize::try_from(value.unsigned_abs()).unwrap_or(usize::MAX);
					read_windowed_tail(&target, tail, cancel)
				},
				_ => {
					let skip = offset.map_or(0, |value| {
						usize::try_from(value)
							.unwrap_or(usize::MAX)
							.saturating_sub(1)
					});
					read_windowed(&target, skip, limit, cancel)
				},
			};
		}
		let text = read_bounded(&target, "file is too large to read", cancel)?;
		slice_read_text(&text, offset, limit)
	}

	/// Streaming head read bounded by both line count and raw bytes:
	/// never materializes more than `max_bytes` of a file, even when
	/// the first line alone is far past the caller's search budget.
	fn read_text_prefix_sync(
		&self,
		path: &str,
		max_lines: usize,
		max_bytes: usize,
		cancel: Option<&CancelSignal>,
	) -> Result<String> {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		if max_bytes == 0 || max_lines == 0 {
			return Ok(String::new());
		}
		let target = self.resolve_existing(path)?;
		let file = fs::File::open(&target).map_err(io_error)?;
		let mut reader = BufReader::new(file);
		let mut bytes: Vec<u8> = Vec::new();
		let mut lines = 0usize;
		// Stop at the budget without draining the rest of an oversized
		// line: only the requested prefix is ever read from disk.
		while lines < max_lines && bytes.len() < max_bytes {
			if cancel.is_some_and(is_cancelled) {
				return Err(ApiError::cancelled());
			}
			let remaining = max_bytes - bytes.len();
			let (consumed, newline) = {
				let available = reader.fill_buf().map_err(io_error)?;
				if available.is_empty() {
					break;
				}
				let window = &available[..available.len().min(remaining)];
				let newline = window.iter().position(|byte| *byte == b'\n');
				let take = newline.map_or(window.len(), |pos| pos + 1);
				bytes.extend_from_slice(&window[..take]);
				(take, newline.is_some())
			};
			reader.consume(consumed);
			if newline {
				lines += 1;
			}
		}
		match std::str::from_utf8(&bytes) {
			Ok(text) => Ok(text.to_owned()),
			Err(error) if error.error_len().is_none() => {
				let valid = error.valid_up_to();
				Ok(std::str::from_utf8(&bytes[..valid])
					.expect("valid prefix")
					.to_owned())
			},
			Err(_) => Err(ApiError::invalid_request("file is not valid UTF-8")),
		}
	}

	/// Literal-path existence probe used by `read` before selector
	/// splitting. Missing, escaping, or non-file paths answer `false`
	/// (selector parsing then runs as before); only cancellation
	/// surfaces as an error.
	fn probe_literal_path_sync(&self, path: &str, cancel: Option<&CancelSignal>) -> Result<bool> {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		if path.is_empty() || path.contains('\0') {
			return Ok(false);
		}
		match self.contained.resolve_existing(path, AbsPath::Reject) {
			Ok(canonical) => Ok(canonical.is_file()),
			Err(_) => Ok(false),
		}
	}

	fn read_whole_sync(&self, path: &str, cancel: Option<&CancelSignal>) -> Result<BoundedFile> {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		let target = self.resolve_existing(path)?;
		let file = fs::File::open(&target).map_err(io_error)?;
		let mut reader = file.take(MAX_READ_BYTES + 1);
		let mut bytes = Vec::new();
		let mut buf = [0u8; 64 * 1024];
		loop {
			if cancel.is_some_and(is_cancelled) {
				return Err(ApiError::cancelled());
			}
			let n = reader.read(&mut buf).map_err(io_error)?;
			if n == 0 {
				break;
			}
			bytes.extend_from_slice(&buf[..n]);
		}
		if bytes.len() as u64 > MAX_READ_BYTES {
			return Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT });
		}
		String::from_utf8(bytes)
			.map_err(|_| ApiError::invalid_request("file is not valid UTF-8"))
			.map(BoundedFile::Whole)
	}

	fn read_ranges_sync(
		&self,
		path: &str,
		ranges: &[LineRange],
		cancel: Option<&CancelSignal>,
	) -> Result<ReadRangesResult> {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		let merged = merge_line_ranges(ranges)?;
		let target = self.resolve_existing(path)?;
		if fs::metadata(&target).map_or(0, |meta| meta.len()) <= MAX_READ_BYTES {
			let text = read_bounded(&target, "file is too large to read", cancel)?;
			return slice_read_ranges(&text, &merged);
		}
		let cap = MAX_READ_BYTES as usize;
		let file = fs::File::open(&target).map_err(io_error)?;
		let mut reader = BufReader::new(file);
		let mut line_no = 1usize; // next line to pull (1-based)
		let mut eof = false;
		let mut slices = Vec::with_capacity(merged.len());
		for range in merged {
			while !eof && line_no < range.start {
				if cancel.is_some_and(is_cancelled) {
					return Err(ApiError::cancelled());
				}
				match next_line_bounded(&mut reader, 0).map_err(io_error)? {
					Some(_) => line_no += 1,
					None => eof = true,
				}
			}
			if eof {
				slices.push(ReadRangeSlice { range, content: String::new() });
				continue;
			}
			let take = range.end.map_or(usize::MAX, |end| end - range.start + 1);
			let mut content = String::new();
			let mut collected = 0usize;
			let mut emitted = 0usize;
			let mut truncated = false;
			while emitted < take && !eof {
				if cancel.is_some_and(is_cancelled) {
					return Err(ApiError::cancelled());
				}
				let budget = cap.saturating_sub(collected);
				if budget == 0 {
					truncated = true;
					break;
				}
				let Some((bytes, overflow)) =
					next_line_bounded(&mut reader, budget).map_err(io_error)?
				else {
					eof = true;
					break;
				};
				let line = match std::str::from_utf8(&bytes) {
					Ok(text) => text.to_owned(),
					Err(error) if overflow && error.error_len().is_none() => {
						std::str::from_utf8(&bytes[..error.valid_up_to()])
							.expect("valid prefix")
							.to_owned()
					},
					Err(_) => return Err(ApiError::invalid_request("file is not valid UTF-8")),
				};
				content.push_str(&line);
				collected += line.len();
				emitted += 1;
				line_no += 1;
				if overflow {
					truncated = true;
					break;
				}
			}
			if truncated && !content.is_empty() {
				if !content.ends_with('\n') {
					content.push('\n');
				}
				content.push_str(&format!(
					"[truncated: {} MiB read cap reached]",
					MAX_READ_BYTES / (1024 * 1024)
				));
			}
			slices.push(ReadRangeSlice { range, content });
		}
		// Oversized files (> MAX_READ_BYTES): do not drain the rest of
		// the file to EOF just to compute total_lines — report the
		// prefix scanned up to the last requested range instead, and
		// flag the count as capped (partial) unless EOF was reached,
		// so callers do not present the prefix as the file's total.
		Ok(ReadRangesResult {
			total_lines: line_no.saturating_sub(1),
			total_lines_capped: !eof,
			slices,
		})
	}
}

#[async_trait]
impl Workspace for AppPrivateWorkspace {
	fn root(&self) -> Option<&Path> {
		Some(self.contained.root())
	}

	fn temp_dir(&self) -> Option<&Path> {
		Some(&self.tmp_dir_path)
	}

	fn guest_mount(&self) -> Option<&str> {
		self.contained.guest_mount()
	}

	async fn remove_file(&self, rel: &str) -> Result<()> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let rel = rel.to_owned();
		tokio::task::spawn_blocking(move || workspace.remove_file_sync(&rel))
			.await
			.map_err(blocking_error)?
	}

	async fn stage_private_file(&self, name: &str, content: &str) -> Result<String> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let name = name.to_owned();
		let content = content.to_owned();
		tokio::task::spawn_blocking(move || workspace.stage_private_file_sync(&name, &content))
			.await
			.map_err(blocking_error)?
	}

	async fn modified_times_ms(&self, paths: &[String]) -> Vec<Option<u64>> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let count = paths.len();
		let paths = paths.to_vec();
		tokio::task::spawn_blocking(move || workspace.modified_times_ms_sync(&paths))
			.await
			.unwrap_or_else(|_| vec![None; count])
	}

	async fn remove_private_file(&self, abs_path: &str) -> Result<()> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let abs_path = abs_path.to_owned();
		tokio::task::spawn_blocking(move || workspace.remove_private_file_sync(&abs_path))
			.await
			.map_err(blocking_error)?
	}

	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		tokio::task::spawn_blocking(move || workspace.read_text_sync(&path, offset, limit, None))
			.await
			.map_err(blocking_error)?
	}

	async fn read_text_cancelled(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
		cancel: CancelSignal,
	) -> Result<String> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let mut wait_cancel = cancel.clone();
		let mut handle = tokio::task::spawn_blocking(move || {
			workspace.read_text_sync(&path, offset, limit, Some(&cancel))
		});
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut wait_cancel) => Err(ApiError::cancelled()),
			joined = &mut handle => joined.map_err(blocking_error)?,
		}
	}

	async fn read_text_prefix_cancelled(
		&self,
		path: &str,
		max_lines: usize,
		max_bytes: usize,
		cancel: CancelSignal,
	) -> Result<String> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let mut wait_cancel = cancel.clone();
		let mut handle = tokio::task::spawn_blocking(move || {
			workspace.read_text_prefix_sync(&path, max_lines, max_bytes, Some(&cancel))
		});
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut wait_cancel) => Err(ApiError::cancelled()),
			joined = &mut handle => joined.map_err(blocking_error)?,
		}
	}

	async fn read_ranges(&self, path: &str, ranges: &[LineRange]) -> Result<ReadRangesResult> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let ranges = ranges.to_vec();
		tokio::task::spawn_blocking(move || workspace.read_ranges_sync(&path, &ranges, None))
			.await
			.map_err(blocking_error)?
	}

	async fn read_ranges_cancelled(
		&self,
		path: &str,
		ranges: &[LineRange],
		cancel: CancelSignal,
	) -> Result<ReadRangesResult> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let ranges = ranges.to_vec();
		let mut wait_cancel = cancel.clone();
		let mut handle = tokio::task::spawn_blocking(move || {
			workspace.read_ranges_sync(&path, &ranges, Some(&cancel))
		});
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut wait_cancel) => Err(ApiError::cancelled()),
			joined = &mut handle => joined.map_err(blocking_error)?,
		}
	}

	async fn read_whole(&self, path: &str) -> Result<BoundedFile> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		tokio::task::spawn_blocking(move || workspace.read_whole_sync(&path, None))
			.await
			.map_err(blocking_error)?
	}

	async fn read_whole_cancelled(&self, path: &str, cancel: CancelSignal) -> Result<BoundedFile> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let mut wait_cancel = cancel.clone();
		let mut handle =
			tokio::task::spawn_blocking(move || workspace.read_whole_sync(&path, Some(&cancel)));
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut wait_cancel) => Err(ApiError::cancelled()),
			joined = &mut handle => joined.map_err(blocking_error)?,
		}
	}

	async fn probe_literal_path(&self, path: &str, cancel: &CancelSignal) -> Result<bool> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		let signal = cancel.clone();
		let mut wait_cancel = cancel.clone();
		let mut handle = tokio::task::spawn_blocking(move || {
			workspace.probe_literal_path_sync(&path, Some(&signal))
		});
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut wait_cancel) => Err(ApiError::cancelled()),
			joined = &mut handle => joined.map_err(blocking_error)?,
		}
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		self
			.write_text_with_mode_bits(path, content, None, None)
			.await
	}

	async fn write_text_cancelled(
		&self,
		path: &str,
		content: &str,
		cancel: CancelSignal,
	) -> Result<()> {
		self
			.write_text_with_mode_bits(path, content, None, Some(cancel))
			.await
	}

	async fn file_mode(&self, path: &str) -> Result<Option<u32>> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		let path = path.to_owned();
		tokio::task::spawn_blocking(move || workspace.file_mode_sync(&path))
			.await
			.map_err(blocking_error)?
	}

	async fn write_text_with_mode(
		&self,
		path: &str,
		content: &str,
		mode: Option<u32>,
	) -> Result<()> {
		self
			.write_text_with_mode_bits(path, content, mode, None)
			.await
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		self.edit_text_inner(path, old, new, None).await
	}

	async fn edit_text_cancelled(
		&self,
		path: &str,
		old: &str,
		new: &str,
		cancel: CancelSignal,
	) -> Result<()> {
		self.edit_text_inner(path, old, new, Some(cancel)).await
	}

	/// Ordered least → most authoritative: user-level files from the host
	/// support dir first, then ancestor files far → near (root's own files
	/// are read by the engine via `read_text` and excluded here). Bounded
	/// ancestor walk stopping at the filesystem root; dedupe by canonical
	/// path (also covers user dir aliasing an ancestor dir). Adapted from
	/// OMP TS `system-prompt.ts:451-490` depth order and legacy
	/// `discover_agents_md` (crates/aragent/src/prompts.rs:572-601).
	async fn external_context_files(&self) -> Vec<(String, String)> {
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		tokio::task::spawn_blocking(move || workspace.external_context_files_sync(None))
			.await
			.unwrap_or_default()
	}

	async fn external_context_files_cancelled(&self, cancel: CancelSignal) -> Vec<(String, String)> {
		if is_cancelled(&cancel) {
			return Vec::new();
		}
		let workspace = AppPrivateWorkspace {
			contained:        self.contained.clone(),
			user_context_dir: self.user_context_dir.clone(),
			tmp_dir_path:     self.tmp_dir_path.clone(),
			cache_dir:        self.cache_dir.clone(),
		};
		// Cooperative: the sync walk checks the signal between files
		// and returns the partial set promptly on cancel.
		tokio::task::spawn_blocking(move || workspace.external_context_files_sync(Some(&cancel)))
			.await
			.unwrap_or_default()
	}
}

/// Read a file with a hard cap of `MAX_READ_BYTES`, rejecting files that grow
/// past the cap instead of reading them unboundedly into memory.
fn read_bounded(
	target: &Path,
	too_large_message: &str,
	cancel: Option<&CancelSignal>,
) -> Result<String> {
	let file = fs::File::open(target).map_err(io_error)?;
	let mut reader = file.take(MAX_READ_BYTES + 1);
	let mut bytes = Vec::new();
	let mut buf = [0u8; 64 * 1024];
	loop {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		match reader.read(&mut buf) {
			Ok(0) => break,
			Ok(n) => bytes.extend_from_slice(&buf[..n]),
			Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
				return Err(ApiError::invalid_request("file is not valid UTF-8"));
			},
			Err(error) => return Err(io_error(error)),
		}
	}
	if bytes.len() as u64 > MAX_READ_BYTES {
		return Err(ApiError::invalid_request(too_large_message));
	}
	String::from_utf8(bytes).map_err(|_| ApiError::invalid_request("file is not valid UTF-8"))
}

/// Pull one raw line collecting at most `budget` bytes; returns
/// `None` only at clean EOF, plus whether the line overflowed
/// `budget` (remainder discarded). The raw line keeps its `\r\n` /
/// `\n` terminator when one is present within budget, matching
/// `split_inclusive('\n')` segments.
fn next_line_bounded(
	reader: &mut BufReader<fs::File>,
	budget: usize,
) -> std::io::Result<Option<(Vec<u8>, bool)>> {
	use std::io::BufRead as _;
	let mut buf: Vec<u8> = Vec::new();
	let mut overflow = false;
	let mut saw_any = false;
	loop {
		let avail = reader.fill_buf()?;
		if avail.is_empty() {
			break;
		}
		saw_any = true;
		match avail.iter().position(|byte| *byte == b'\n') {
			Some(pos) => {
				let room = budget.saturating_sub(buf.len());
				let take = (pos + 1).min(room);
				buf.extend_from_slice(&avail[..take]);
				overflow |= pos + 1 > room;
				reader.consume(pos + 1);
				break;
			},
			None => {
				let room = budget.saturating_sub(buf.len());
				let take = avail.len().min(room);
				buf.extend_from_slice(&avail[..take]);
				overflow |= avail.len() > room;
				let consumed = avail.len();
				reader.consume(consumed);
			},
		}
	}
	if !saw_any {
		return Ok(None);
	}
	Ok(Some((buf, overflow)))
}

/// Streaming windowed read for files past `MAX_READ_BYTES`: skip `offset`
/// lines without materializing them, collect up to `limit` raw lines
/// (terminators included, matching the in-memory ranged path's
/// `split_inclusive('\n')` segments, blank lines included) bounded by
/// ~`MAX_READ_BYTES` collected, and append a truncation marker when
/// the byte cap stops collection. Lines are pulled in bounded chunks
/// so a single huge line never materializes whole; the remainder of
/// an oversized line is discarded by chunk. Invalid UTF-8 inside the
/// collected window is an error; bytes past the window are never
/// materialized.
fn read_windowed(
	target: &Path,
	skip: usize,
	limit: Option<usize>,
	cancel: Option<&CancelSignal>,
) -> Result<String> {
	let cap = MAX_READ_BYTES as usize;
	let file = fs::File::open(target).map_err(io_error)?;
	let mut reader = BufReader::new(file);
	for _ in 0..skip {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		if next_line_bounded(&mut reader, 0)
			.map_err(io_error)?
			.is_none()
		{
			// Windowed EOF signal without a total (the total is not
			// known without scanning the whole oversized file).
			return Ok(format!("Line {} is beyond end of file.", skip.saturating_add(1)));
		}
	}
	let mut out = String::new();
	let mut collected = 0usize;
	let mut emitted = 0usize;
	let mut at_eof = false;
	let mut truncated = false;
	loop {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		if limit.is_some_and(|limit| emitted >= limit) {
			break;
		}
		let budget = cap.saturating_sub(collected);
		let Some((bytes, overflow)) = next_line_bounded(&mut reader, budget).map_err(io_error)?
		else {
			at_eof = emitted == 0;
			break;
		};
		if budget == 0 {
			truncated = true;
			break;
		}
		let line = match std::str::from_utf8(&bytes) {
			Ok(text) => text.to_owned(),
			Err(error) if overflow && error.error_len().is_none() => {
				// Budget cut inside a multi-byte character: keep the
				// valid prefix (truncation marker follows).
				std::str::from_utf8(&bytes[..error.valid_up_to()])
					.expect("valid prefix")
					.to_owned()
			},
			Err(_) => return Err(ApiError::invalid_request("file is not valid UTF-8")),
		};
		out.push_str(&line);
		collected += line.len();
		emitted += 1;
		if overflow {
			truncated = true;
			break;
		}
	}
	if at_eof {
		// Offset landed exactly at EOF (skip consumed the final line):
		// mirror the small-file beyond-EOF signal so the model can tell
		// "past EOF" from an empty window.
		return Ok(format!("Line {} is beyond end of file.", skip.saturating_add(1)));
	}
	if truncated {
		if !out.is_empty() && !out.ends_with('\n') {
			out.push('\n');
		}
		out.push_str(&format!(
			"[truncated: {} MiB read cap reached]",
			MAX_READ_BYTES / (1024 * 1024)
		));
	}
	Ok(out)
}

/// Streaming tail read for files past `MAX_READ_BYTES` (negative
/// offset): scan once keeping only the last `count` raw lines,
/// bounded by ~`MAX_READ_BYTES` retained (oldest retained lines are
/// evicted past the byte cap and the truncation marker appended).
/// Invalid UTF-8 inside a retained line is an error; bytes evicted
/// before the tail window are never validated, matching
/// [`read_windowed`]'s past-window rule.
fn read_windowed_tail(
	target: &Path,
	count: usize,
	cancel: Option<&CancelSignal>,
) -> Result<String> {
	use std::collections::VecDeque;
	let cap = MAX_READ_BYTES as usize;
	let file = fs::File::open(target).map_err(io_error)?;
	let mut reader = BufReader::new(file);
	let mut retained: VecDeque<(usize, Vec<u8>, bool)> = VecDeque::new();
	let mut retained_bytes = 0usize;
	let mut next_index = 0usize;
	let mut last_cap_evicted: Option<usize> = None;
	while let Some((bytes, overflow)) = next_line_bounded(&mut reader, cap).map_err(io_error)? {
		if cancel.is_some_and(is_cancelled) {
			return Err(ApiError::cancelled());
		}
		let index = next_index;
		next_index += 1;
		retained_bytes += bytes.len();
		retained.push_back((index, bytes, overflow));
		while retained.len() > count || (retained_bytes > cap && retained.len() > 1) {
			let cap_caused = retained.len() <= count;
			let evicted = retained.pop_front().expect("non-empty while over bound");
			retained_bytes -= evicted.1.len();
			if cap_caused {
				last_cap_evicted = Some(evicted.0);
			}
		}
	}
	let mut out = String::new();
	for (_, bytes, overflow) in &retained {
		let line = match std::str::from_utf8(bytes) {
			Ok(text) => text.to_owned(),
			Err(error) if *overflow && error.error_len().is_none() => {
				std::str::from_utf8(&bytes[..error.valid_up_to()])
					.expect("valid prefix")
					.to_owned()
			},
			Err(_) => return Err(ApiError::invalid_request("file is not valid UTF-8")),
		};
		out.push_str(&line);
	}
	let window_start = next_index.saturating_sub(count);
	let cap_evicted_in_window = last_cap_evicted.is_some_and(|index| index >= window_start);
	let truncated = cap_evicted_in_window || retained.iter().any(|(_, _, overflow)| *overflow);
	if truncated && !out.is_empty() {
		if !out.ends_with('\n') {
			out.push('\n');
		}
		out.push_str(&format!(
			"[truncated: {} MiB read cap reached]",
			MAX_READ_BYTES / (1024 * 1024)
		));
	}
	Ok(out)
}

// Atomic-write mechanics (exclusive temp, chunked write, fsync,
// mode-before-rename, commit gate) live in `crate::atomic_write`;
// this module keeps containment checks and mode policy
// (`effective_mode` below, plus the async `AbortGuard` arming) and
// delegates the byte commit to the shared primitive.

/// Mode for an atomic write (OMP write.ts:317,412-416): an existing file's
/// mode is preserved; a new file gets the private `FILE_MODE`; content
/// starting with a `#!` shebang gains the execute bits (`chmod a+x`
/// mirrored on the existing/base mode). Returns raw permission bits
/// for the shared helper, or `None` off-unix where modes do not apply.
fn effective_mode(existing: Option<std::fs::Permissions>, bytes: &[u8]) -> Option<u32> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let mut mode = existing.map_or(FILE_MODE, |perms| perms.mode() & 0o7777);
		if bytes.starts_with(b"#!") {
			mode |= 0o111;
		}
		Some(mode)
	}
	#[cfg(not(unix))]
	{
		let _ = (existing, bytes);
		None
	}
}

async fn write_atomic_with_mode(
	root: &Path,
	target: &Path,
	bytes: &[u8],
	mode_override: Option<u32>,
	external_cancel: Option<CancelSignal>,
) -> Result<()> {
	let parent = target
		.parent()
		.ok_or_else(|| ApiError::invalid_request("target has no parent directory"))?;
	let file_name = target
		.file_name()
		.ok_or_else(|| ApiError::invalid_request("invalid file name"))?;
	let canonical_parent = tokio::fs::canonicalize(parent).await.map_err(|error| {
		if error.kind() == std::io::ErrorKind::NotFound {
			ApiError::new(ErrorCode::NotFound, "parent directory not found")
		} else {
			io_error(error)
		}
	})?;
	if !canonical_parent.starts_with(root) {
		return Err(ApiError::invalid_request("path escapes the workspace"));
	}
	let canonical_target = canonical_parent.join(file_name);
	match tokio::fs::symlink_metadata(&canonical_target).await {
		Ok(meta) => {
			if meta.file_type().is_symlink() || !meta.is_file() {
				return Err(ApiError::invalid_request("target is not a regular file"));
			}
		},
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
		Err(error) => return Err(io_error(error)),
	}

	let mode_bits = if mode_override.is_some() {
		#[cfg(unix)]
		{
			mode_override.map(|mode| mode & 0o7777)
		}
		#[cfg(not(unix))]
		{
			None
		}
	} else {
		let existing_permissions = tokio::fs::metadata(&canonical_target)
			.await
			.ok()
			.map(|m| m.permissions());
		effective_mode(existing_permissions, bytes)
	};

	let cancelled = Arc::new(AtomicBool::new(false));
	let gate = Arc::new(CommitGate::new());
	let mut abort_guard = AbortGuard::new(cancelled.clone(), gate.clone());
	let watcher = external_cancel.map(|mut watch| {
		let cancelled = cancelled.clone();
		let gate = gate.clone();
		tokio::spawn(async move {
			wait_cancelled(&mut watch).await;
			cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
			gate.abort();
		})
	});
	let blocking_cancelled = cancelled.clone();
	let bytes_vec = bytes.to_vec();
	let target_clone = canonical_target.clone();

	let blocking = tokio::task::spawn_blocking(move || {
		atomic_write_sync(&target_clone, &bytes_vec, &AtomicWriteOptions {
			mode:        mode_bits,
			sync_dir:    DirSync::BestEffort,
			cancelled:   &blocking_cancelled,
			commit_gate: Some(&gate),
		})
	})
	.await;
	if let Some(handle) = watcher {
		handle.abort();
	}
	let result = blocking
		.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
		.map_err(io_error)?;
	if let Err(err) = result {
		if cancelled.load(std::sync::atomic::Ordering::SeqCst)
			&& err.kind() == std::io::ErrorKind::Interrupted
		{
			return Err(ApiError::cancelled());
		}
		return Err(io_error(err));
	}

	abort_guard.disarm();
	Ok(())
}

async fn write_atomic(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
	write_atomic_with_mode(root, target, bytes, None, None).await
}

fn blocking_error(error: tokio::task::JoinError) -> ApiError {
	ApiError::internal(format!("workspace blocking task failed: {error}"))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_root() -> PathBuf {
		std::env::temp_dir().join(format!("aragent-workspace-{}", aragent_engine::unique_id("t")))
	}

	#[tokio::test]
	async fn remove_file_deletes_temp_cell_and_rejects_traversal() {
		let base = temp_root();
		let root = base.join("proj");
		fs::create_dir_all(&root).expect("root");
		let outside = base.join("secret.txt");
		fs::write(&outside, "secret").expect("outside");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let temp_dir = workspace.temp_dir().expect("temp dir");
		assert!(temp_dir.ends_with(".aragent-tmp"), "temp dir: {temp_dir:?}");
		assert!(temp_dir.is_dir(), "temp dir created at construction");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(&temp_dir)
				.expect("tmp meta")
				.permissions()
				.mode() & 0o777;
			assert_eq!(mode, 0o700, "workspace tmp dir must be owner-private");
			let root_mode = fs::metadata(&root).expect("root meta").permissions().mode() & 0o777;
			assert_eq!(root_mode, 0o700, "workspace root must be owner-private");
		}
		workspace
			.write_text(".aragent-tmp/eval-x.py", "print(1)")
			.await
			.expect("write temp cell");
		workspace
			.remove_file(".aragent-tmp/eval-x.py")
			.await
			.expect("remove temp cell");
		assert!(!root.join(".aragent-tmp/eval-x.py").exists(), "temp cell deleted");
		// Idempotent cleanup: a missing file is Ok, not an error.
		workspace
			.remove_file(".aragent-tmp/eval-x.py")
			.await
			.expect("missing removal is Ok");
		// Traversal and absolute paths are rejected before touching disk.
		assert!(workspace.remove_file("../secret.txt").await.is_err());
		assert!(workspace.remove_file("/etc/passwd").await.is_err());
		assert!(outside.exists(), "outside file untouched");
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn rejects_parent_and_absolute_paths() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let contained = ContainedRoot::new(&root).expect("contained");
		let lexical = |path: &str| contained.lexical_relative(path, AbsPath::Reject);
		assert!(lexical("../secret").is_err());
		assert!(lexical("/etc/passwd").is_err());
		assert!(lexical("a/./b").is_ok());
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn stage_private_file_creates_0600_exclusive_and_remove_stays_in_staging_dir() {
		let base = temp_root();
		let root = base.join("proj");
		fs::create_dir_all(&root).expect("root");
		let cache_dir = base.join("cache");
		let workspace = AppPrivateWorkspace::new(root)
			.expect("workspace")
			.with_cache_dir(cache_dir.clone());
		// No cache dir configured: staging fails closed as unavailable.
		let uncached = AppPrivateWorkspace::new(base.join("proj-uncached")).expect("workspace");
		assert!(
			uncached
				.stage_private_file("hook.json", "{}")
				.await
				.is_err()
		);

		let staged = workspace
			.stage_private_file("hook-payload-1.json", "{\"a\":1}")
			.await
			.expect("stage payload");
		let staged_path = PathBuf::from(&staged);
		assert!(staged_path.is_absolute(), "staged path absolute: {staged}");
		assert_eq!(staged_path.parent(), Some(cache_dir.join(HOOK_PAYLOAD_DIR_NAME).as_path()));
		assert_eq!(fs::read_to_string(&staged_path).expect("read staged"), "{\"a\":1}");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(&staged_path)
				.expect("meta")
				.permissions()
				.mode() & 0o777;
			assert_eq!(mode, 0o600);
			let dir_mode = fs::metadata(cache_dir.join(HOOK_PAYLOAD_DIR_NAME))
				.expect("dir meta")
				.permissions()
				.mode() & 0o777;
			assert_eq!(dir_mode, 0o700, "staging dir must be owner-private");
		}
		// Exclusive create: the same name cannot be staged twice, and a
		// traversing name is rejected before touching disk.
		assert!(
			workspace
				.stage_private_file("hook-payload-1.json", "x")
				.await
				.is_err()
		);
		assert!(
			workspace
				.stage_private_file("../escape.json", "x")
				.await
				.is_err()
		);

		// Removal refuses paths outside the staging dir (file remains),
		// deletes the staged file, and tolerates a missing file.
		let outside = base.join("outside.json");
		fs::write(&outside, "keep").expect("outside");
		assert!(
			workspace
				.remove_private_file(&outside.to_string_lossy())
				.await
				.is_err()
		);
		assert!(outside.exists(), "outside file untouched");
		workspace
			.remove_private_file(&staged)
			.await
			.expect("remove staged");
		assert!(!staged_path.exists(), "staged file deleted");
		workspace
			.remove_private_file(&staged)
			.await
			.expect("missing removal is Ok");
		let _ = fs::remove_dir_all(&base);
	}

	#[tokio::test]
	async fn external_context_files_walk_user_then_ancestors_far_to_near() {
		let base = temp_root();
		let proj = base.join("workspaces").join("proj");
		let user = base.join("user");
		for (path, content) in [
			(base.join("AGENTS.md"), "far-ancestor"),
			(base.join("workspaces").join("AGENTS.md"), "near-ancestor"),
			(base.join("workspaces").join("CLAUDE.md"), "near-claude"),
			(proj.join("AGENTS.md"), "root-own"),
			(user.join("RULES.md"), "user-rules"),
			(user.join("AGENTS.md"), "user-agents"),
		] {
			fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
			fs::write(&path, content).expect("write");
		}
		let workspace =
			AppPrivateWorkspace::with_user_context_dir(proj, Some(user)).expect("workspace");
		let files = workspace.external_context_files().await;
		let contents: Vec<&str> = files.iter().map(|(_, content)| content.as_str()).collect();
		let at = |marker: &str| {
			contents
				.iter()
				.position(|content| *content == marker)
				.unwrap_or_else(|| panic!("{marker} missing from external files: {contents:?}"))
		};
		assert!(
			at("user-rules") < at("user-agents") && at("user-agents") < at("far-ancestor"),
			"user files first: {contents:?}"
		);
		assert!(
			at("far-ancestor") < at("near-ancestor") && at("near-ancestor") < at("near-claude"),
			"ancestors far → near: {contents:?}"
		);
		assert!(!contents.contains(&"root-own"), "root file excluded: {contents:?}");
	}

	#[tokio::test]
	async fn external_context_files_cancelled_returns_empty_when_pre_cancelled() {
		let base = temp_root();
		let proj = base.join("proj");
		fs::create_dir_all(&proj).expect("mkdir proj");
		fs::write(base.join("AGENTS.md"), "ancestor-content").expect("write");
		let workspace =
			AppPrivateWorkspace::with_user_context_dir(proj, Some(base.clone())).expect("workspace");
		let (_tx, rx) = tokio::sync::watch::channel(true);
		let files = workspace.external_context_files_cancelled(rx).await;
		assert!(files.is_empty(), "pre-cancelled walk yields no files: {files:?}");
		let live = workspace.external_context_files().await;
		assert_eq!(live.len(), 1, "uncancelled walk still finds the file");
	}

	#[tokio::test]
	async fn external_context_files_dedupe_user_dir_aliasing_ancestor() {
		let base = temp_root();
		let proj = base.join("proj");
		fs::create_dir_all(&proj).expect("mkdir proj");
		fs::write(base.join("AGENTS.md"), "shared-ancestor").expect("write");
		let workspace =
			AppPrivateWorkspace::with_user_context_dir(proj, Some(base.clone())).expect("workspace");
		let files = workspace.external_context_files().await;
		let hits = files
			.iter()
			.filter(|(_, content)| content == "shared-ancestor")
			.count();
		assert_eq!(hits, 1, "canonical dedupe across user/ancestor: {files:?}");
	}

	#[tokio::test]
	async fn write_and_edit_are_atomic_private_and_contained() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		workspace
			.write_text("dir/file.txt", "hello")
			.await
			.expect("write");
		let target = root.join("dir/file.txt");
		assert_eq!(fs::read_to_string(&target).expect("read"), "hello");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(&target).expect("meta").permissions().mode() & 0o777;
			assert_eq!(mode, 0o600);
		}
		workspace
			.edit_text("dir/file.txt", "hello", "bye")
			.await
			.expect("edit");
		assert_eq!(fs::read_to_string(&target).expect("read"), "bye");
		assert!(
			matches!(
				workspace
					.write_text("../escape.txt", "x")
					.await
					.expect_err("escape")
					.code,
				ErrorCode::InvalidRequest
			),
			"parent escape rejected"
		);

		let outside = temp_root();
		fs::create_dir_all(&outside).expect("outside");
		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
			assert!(
				matches!(
					workspace
						.write_text("link/escape.txt", "x")
						.await
						.expect_err("symlink")
						.code,
					ErrorCode::InvalidRequest
				),
				"symlink escape rejected"
			);

			let outside_file = outside.join("target.txt");
			fs::write(&outside_file, "secret").expect("outside file");
			std::os::unix::fs::symlink(&outside_file, root.join("target-link"))
				.expect("target symlink");
			assert!(
				matches!(
					workspace
						.write_text("target-link", "x")
						.await
						.expect_err("target symlink")
						.code,
					ErrorCode::InvalidRequest
				),
				"target symlink rejected"
			);
			assert!(
				matches!(
					workspace
						.edit_text("target-link", "secret", "x")
						.await
						.expect_err("target symlink edit")
						.code,
					ErrorCode::InvalidRequest
				),
				"target symlink edit rejected"
			);
			assert_eq!(fs::read_to_string(&outside_file).expect("outside content"), "secret");
		}
		let _ = fs::remove_dir_all(root);
		let _ = fs::remove_dir_all(outside);
	}

	#[tokio::test]
	async fn edit_normalizes_crlf_and_rejects_noop() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		workspace
			.write_text("crlf.txt", "one\r\ntwo\r\n")
			.await
			.expect("write");
		workspace
			.edit_text("crlf.txt", "one\ntwo", "one\n2")
			.await
			.expect("edit lf against crlf");
		assert_eq!(fs::read_to_string(root.join("crlf.txt")).expect("read"), "one\r\n2\r\n");
		assert!(workspace.edit_text("crlf.txt", "one", "one").await.is_err(), "no-op edit rejected");
		workspace
			.write_text("dup.txt", "x\nx\n")
			.await
			.expect("write dup");
		let err = workspace
			.edit_text("dup.txt", "x", "y")
			.await
			.expect_err("multi");
		assert!(err.message.contains("found 2 at lines 1, 2"), "hint: {err:?}");
	}

	#[tokio::test]
	async fn write_atomic_rechecks_root_containment() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let outside = temp_root();
		fs::create_dir_all(&outside).expect("outside");

		let escaped_target = outside.join("escaped.txt");
		let error = write_atomic(workspace.root(), &escaped_target, b"x")
			.await
			.expect_err("outside target rejected");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(!escaped_target.exists());

		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
			let via_link = root.join("link/escaped.txt");
			let error = write_atomic(workspace.root(), &via_link, b"x")
				.await
				.expect_err("symlink parent rejected");
			assert_eq!(error.code, ErrorCode::InvalidRequest);
			assert!(!outside.join("escaped.txt").exists());
		}

		let _ = fs::remove_dir_all(root);
		let _ = fs::remove_dir_all(outside);
	}

	#[tokio::test]
	async fn ranged_reads_are_one_based_preserve_bytes_and_signal_eof() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		// Segments: "a\r\n", "\r\n", "b\n", "c\n" (4 lines, CRLF + trailing \n).
		let content = "a\r\n\r\nb\nc\n";
		fs::write(root.join("lines.txt"), content).expect("write lines");
		let whole = workspace
			.read_text("lines.txt", None, None)
			.await
			.expect("read whole file");
		assert_eq!(whole.as_str(), content);
		// Strictly 1-based; byte-faithful segments keep CRLF and the
		// trailing newline. Negative = tail (last |offset| lines).
		for (offset, limit, expected) in [
			(Some(1), None, content),
			(None, Some(2), "a\r\n\r\n"),
			(Some(2), Some(2), "\r\nb\n"),
			(Some(4), None, "c\n"),
			(Some(3), Some(5), "b\nc\n"),
			(Some(-1), None, "c\n"),
			(Some(-2), None, "b\nc\n"),
			(Some(-99), None, content),
			(
				Some(5),
				None,
				"Line 5 is beyond end of file (4 lines total). Use :1 to read from the start, or :4 \
				 to read the last line.",
			),
			(
				Some(20),
				None,
				"Line 20 is beyond end of file (4 lines total). Use :1 to read from the start, or :4 \
				 to read the last line.",
			),
		] {
			let actual = workspace
				.read_text("lines.txt", offset, limit)
				.await
				.expect("read range");
			assert_eq!(actual, expected, "offset={offset:?} limit={limit:?}");
		}
		// Invalid windows are errors, never silently reinterpreted.
		for (offset, limit) in [(Some(0), None), (Some(-1), Some(1)), (Some(1), Some(0))] {
			let error = workspace
				.read_text("lines.txt", offset, limit)
				.await
				.expect_err("invalid window must error");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "offset={offset:?} limit={limit:?}");
		}
		fs::write(root.join("empty.txt"), "").expect("write empty");
		let empty = workspace
			.read_text("empty.txt", Some(1), None)
			.await
			.expect("read empty ranged");
		assert_eq!(empty, "Line 1 is beyond end of file (0 lines total). The file is empty.");
		let beyond_empty = workspace
			.read_text("empty.txt", Some(3), None)
			.await
			.expect("read empty past offset");
		assert_eq!(beyond_empty, "Line 3 is beyond end of file (0 lines total). The file is empty.");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn rejects_oversized_edit_and_invalid_utf8_reads() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let big = root.join("big.txt");
		let file = fs::File::create(&big).expect("create");
		file.set_len(MAX_READ_BYTES + 1).expect("len");
		assert!(
			matches!(
				workspace
					.edit_text("big.txt", "a", "b")
					.await
					.expect_err("oversized edit")
					.code,
				ErrorCode::InvalidRequest
			),
			"oversized edit rejected"
		);
		fs::write(root.join("bad.bin"), [0xff, 0xfe]).expect("invalid utf8 file");
		assert!(
			matches!(
				workspace
					.read_text("bad.bin", None, None)
					.await
					.expect_err("invalid utf8")
					.code,
				ErrorCode::InvalidRequest
			),
			"invalid utf8 rejected"
		);
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn read_whole_returns_whole_too_large_and_rejects_invalid_utf8() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		fs::write(root.join("small.txt"), "hello\n").expect("write small");
		assert_eq!(
			workspace
				.read_whole("small.txt")
				.await
				.expect("whole small"),
			BoundedFile::Whole("hello\n".to_string())
		);
		let big = root.join("big.txt");
		let file = fs::File::create(&big).expect("create");
		file.set_len(MAX_READ_BYTES + 1).expect("len");
		assert_eq!(
			workspace.read_whole("big.txt").await.expect("too large"),
			BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT }
		);
		fs::write(root.join("bad.bin"), [0xff, 0xfe]).expect("invalid utf8 file");
		let error = workspace
			.read_whole("bad.bin")
			.await
			.expect_err("invalid utf8");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(error.message, "file is not valid UTF-8");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_read_windows_lines_with_truncation_marker() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		// ~5.5 MiB of short lines: past the 4 MiB cap, window-readable.
		fs::write(root.join("big.txt"), "line\n".repeat(1_100_000)).expect("write big");
		let windowed = workspace
			.read_text("big.txt", Some(10), Some(3))
			.await
			.expect("windowed read past offset");
		assert_eq!(windowed, "line\nline\nline\n");
		let whole_capped = workspace
			.read_text("big.txt", None, None)
			.await
			.expect("first lines of oversized file succeed");
		assert!(whole_capped.starts_with("line\nline\n"), "head window: {:.40}", whole_capped);
		assert!(
			whole_capped.contains("[truncated: 4 MiB read cap reached]"),
			"marker: {}",
			whole_capped.len()
		);
		assert!(
			whole_capped.len() <= (MAX_READ_BYTES as usize) + 64,
			"bounded: {}",
			whole_capped.len()
		);
		let head = workspace
			.read_text("big.txt", None, Some(2))
			.await
			.expect("first-lines read");
		assert_eq!(head, "line\nline\n");
		let beyond = workspace
			.read_text("big.txt", Some(1_100_001), None)
			.await
			.expect("windowed read past EOF");
		assert_eq!(beyond, "Line 1100001 is beyond end of file.", "windowed EOF (no total)");
		let tail = workspace
			.read_text("big.txt", Some(-3), None)
			.await
			.expect("windowed tail read");
		assert_eq!(tail, "line\nline\nline\n", "last lines of oversized file");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_tail_request_beyond_cap_is_marked_truncated() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		// ~5.5 MiB of short lines; requesting the whole file as a tail
		// exceeds the 4 MiB cap, so cap evictions must not be silent.
		fs::write(root.join("big.txt"), "line\n".repeat(1_100_000)).expect("write big");
		let out = workspace
			.read_text("big.txt", Some(-1_100_000), None)
			.await
			.expect("tail beyond cap");
		assert!(
			out.contains("[truncated: 4 MiB read cap reached]"),
			"marker present: len {}",
			out.len()
		);
		assert!(out.len() <= (MAX_READ_BYTES as usize) + 64, "bounded: {}", out.len());
		assert!(out.starts_with("line\n"), "retained whole lines only");
		assert!(
			out.matches("line\n").count() < 1_100_000,
			"cap omits requested lines: {}",
			out.matches("line\n").count()
		);
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_first_line_evicted_by_tail_has_no_marker() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let mut content = "a".repeat(5 * 1024 * 1024);
		content.push('\n');
		content.push_str("end\n");
		fs::write(root.join("big.txt"), &content).expect("write big");
		let out = workspace
			.read_text("big.txt", Some(-1), None)
			.await
			.expect("tail read");
		assert_eq!(out, "end\n", "oversized line outside requested tail: no marker");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_first_line_cap_evicted_before_tail_has_no_marker() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let mut content = "a".repeat(5 * 1024 * 1024);
		content.push('\n');
		content.push_str("x\n");
		content.push_str("y\n");
		fs::write(root.join("big.txt"), &content).expect("write big");
		let out = workspace
			.read_text("big.txt", Some(-2), None)
			.await
			.expect("tail read");
		assert_eq!(out, "x\ny\n", "oversized line cap-evicted before requested tail: no marker");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_read_truncates_inside_multibyte_char() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let cap = MAX_READ_BYTES as usize;
		// First line leaves exactly 1 byte of budget for the next
		// line, whose first char is the 3-byte '€' — the cap cut lands
		// inside the character.
		let mut content = "a".repeat(cap - 2);
		content.push('\n');
		content.push_str(&"€".repeat(64));
		content.push('\n');
		content.push_str(&"b".repeat(1024));
		assert!(content.len() as u64 > MAX_READ_BYTES);
		fs::write(root.join("mb.txt"), &content).expect("write mb");
		let out = workspace
			.read_text("mb.txt", None, None)
			.await
			.expect("multibyte boundary truncates cleanly");
		assert!(out.contains("[truncated: 4 MiB read cap reached]"), "marker present");
		assert_eq!(
			out.bytes().filter(|byte| *byte == 0xe2).count(),
			0,
			"incomplete sequence dropped"
		);
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn oversized_read_preserves_crlf_trailing_newline_and_eof_signal() {
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		// ~4.2 MiB of CRLF lines: past the 4 MiB cap, window-readable.
		fs::write(root.join("crlf.txt"), "x\r\n".repeat(1_400_000)).expect("write crlf");
		let windowed = workspace
			.read_text("crlf.txt", Some(2), Some(2))
			.await
			.expect("windowed CRLF read");
		assert_eq!(windowed, "x\r\nx\r\n", "CRLF terminators preserved");
		let last = workspace
			.read_text("crlf.txt", Some(1_400_000), Some(1))
			.await
			.expect("last CRLF line");
		assert_eq!(last, "x\r\n", "trailing terminator preserved");
		let beyond = workspace
			.read_text("crlf.txt", Some(1_400_001), None)
			.await
			.expect("windowed read past EOF");
		assert_eq!(beyond, "Line 1400001 is beyond end of file.", "exact-EOF windowed signal");
		let beyond_zero = workspace
			.read_text("crlf.txt", Some(1_400_001), Some(0))
			.await
			.expect_err("windowed limit-zero is invalid");
		assert_eq!(beyond_zero.code, ErrorCode::InvalidRequest, "limit 0 errors, never empty");
		let _ = fs::remove_dir_all(root);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn write_and_edit_preserve_mode_and_shebang_gains_execute() {
		use std::os::unix::fs::PermissionsExt;
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let mode_of =
			|path: &std::path::Path| fs::metadata(path).expect("meta").permissions().mode() & 0o777;
		// New non-shebang file: private default.
		workspace
			.write_text("plain.txt", "hello")
			.await
			.expect("write plain");
		assert_eq!(mode_of(&root.join("plain.txt")), 0o600);
		// Existing mode preserved across edit and overwrite.
		fs::set_permissions(root.join("plain.txt"), fs::Permissions::from_mode(0o644))
			.expect("chmod");
		workspace
			.edit_text("plain.txt", "hello", "bye")
			.await
			.expect("edit plain");
		assert_eq!(mode_of(&root.join("plain.txt")), 0o644, "edit preserves mode");
		workspace
			.write_text("plain.txt", "again")
			.await
			.expect("overwrite plain");
		assert_eq!(mode_of(&root.join("plain.txt")), 0o644, "overwrite preserves mode");
		// Shebang content gains execute bits on a new file.
		workspace
			.write_text("script.sh", "#!/bin/sh\necho hi\n")
			.await
			.expect("write script");
		assert_ne!(mode_of(&root.join("script.sh")) & 0o100, 0, "shebang owner-executable");
		// Shebang overwrite of a 0644 file adds a+x (OMP write.ts parity).
		workspace
			.write_text("plain.txt", "#!/bin/sh\necho x\n")
			.await
			.expect("shebang overwrite");
		assert_eq!(mode_of(&root.join("plain.txt")), 0o755, "0644 | a+x");
		// Special bits (setuid) survive the 0o7777 mask on edit and overwrite.
		fs::set_permissions(root.join("plain.txt"), fs::Permissions::from_mode(0o4644))
			.expect("chmod setuid");
		workspace
			.edit_text("plain.txt", "#!/bin/sh\necho x\n", "plain again\n")
			.await
			.expect("edit setuid");
		let full_mode = fs::metadata(root.join("plain.txt"))
			.expect("meta")
			.permissions()
			.mode()
			& 0o7777;
		assert_eq!(full_mode, 0o4644, "setuid bit preserved across edit");
		workspace
			.write_text("plain.txt", "overwritten\n")
			.await
			.expect("overwrite setuid");
		let full_mode = fs::metadata(root.join("plain.txt"))
			.expect("meta")
			.permissions()
			.mode()
			& 0o7777;
		assert_eq!(full_mode, 0o4644, "setuid bit preserved across overwrite");
		let _ = fs::remove_dir_all(root);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn file_mode_and_write_text_with_mode_restore_exact_mode() {
		use std::os::unix::fs::PermissionsExt;
		let root = temp_root();
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		workspace
			.write_text("keep.sh", "#!/bin/sh\necho hi\n")
			.await
			.expect("write keep");
		fs::set_permissions(root.join("keep.sh"), fs::Permissions::from_mode(0o4755)).expect("chmod");
		let mode = workspace.file_mode("keep.sh").await.expect("mode");
		assert_eq!(mode, Some(0o4755), "file_mode reads full 0o7777 bits");
		fs::remove_file(root.join("keep.sh")).expect("remove keep");
		workspace
			.write_text_with_mode("keep.sh", "restored\n", mode)
			.await
			.expect("restore keep");
		let restored = fs::metadata(root.join("keep.sh"))
			.expect("meta")
			.permissions()
			.mode()
			& 0o7777;
		assert_eq!(restored, 0o4755, "explicit mode restored exactly");
		let _ = fs::remove_dir_all(root);
	}

	#[tokio::test]
	async fn read_ranges_slices_small_file_and_rejects_empty() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\n").expect("write");
		let result = workspace
			.read_ranges("a.txt", &[
				LineRange { start: 3, end: Some(4) },
				LineRange { start: 1, end: Some(1) },
				LineRange { start: 99, end: Some(100) },
			])
			.await
			.expect("ranges");
		assert_eq!(result.total_lines, 4);
		assert_eq!(result.slices[0].content, "one\n");
		assert_eq!(result.slices[1].content, "three\nfour\n");
		assert_eq!(result.slices[2].content, "");
		assert!(workspace.read_ranges("a.txt", &[]).await.is_err());
		assert!(
			workspace
				.read_ranges("../secret.txt", &[LineRange { start: 1, end: None }])
				.await
				.is_err()
		);
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn read_ranges_streams_past_the_whole_file_cap() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let mut text = String::new();
		for _ in 0..1_100_000 {
			text.push_str("line\n");
		}
		assert!(text.len() as u64 > MAX_READ_BYTES);
		fs::write(root.join("big.txt"), text).expect("write");
		let result = workspace
			.read_ranges("big.txt", &[
				// Deliberately unsorted: merged ascending, then
				// streamed in one forward pass.
				LineRange { start: 1_100_002, end: Some(1_100_002) },
				LineRange { start: 2, end: Some(3) },
				LineRange { start: 1_100_000, end: Some(1_100_000) },
			])
			.await
			.expect("ranges");
		assert_eq!(result.total_lines, 1_100_000);
		assert!(!result.total_lines_capped, "EOF reached: the count is exact");
		assert_eq!(result.slices[0].content, "line\nline\n");
		assert_eq!(result.slices[1].content, "line\n");
		assert_eq!(result.slices[2].content, "");
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn read_ranges_caps_total_lines_for_oversized_prefix_read() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		// > MAX_READ_BYTES so the streaming path runs; reading only
		// `:1-10` stops far short of EOF, so the scanned prefix (10)
		// must be flagged capped rather than reported as the total.
		let mut text = String::new();
		for _ in 0..1_100_000 {
			text.push_str("line\n");
		}
		assert!(text.len() as u64 > MAX_READ_BYTES);
		fs::write(root.join("big.txt"), &text).expect("write");
		let result = workspace
			.read_ranges("big.txt", &[LineRange { start: 1, end: Some(10) }])
			.await
			.expect("ranges");
		assert!(result.total_lines_capped, "partial scan must be flagged capped");
		assert_eq!(result.total_lines, 10);
		assert_eq!(result.slices.len(), 1);
		assert_eq!(result.slices[0].content, "line\n".repeat(10));
		let _ = fs::remove_dir_all(&root);
	}
	#[tokio::test]
	async fn write_text_cancelled_honors_pre_cancelled_signal() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let (tx, cancel) = tokio::sync::watch::channel(true);
		drop(tx);
		let err = workspace
			.write_text_cancelled("aborted.txt", "hello", cancel)
			.await
			.expect_err("pre-cancelled write must abort");
		assert_eq!(err.code, ErrorCode::Cancelled);
		assert!(!root.join("aborted.txt").exists());
		let _ = fs::remove_dir_all(&root);
	}

	#[tokio::test]
	async fn read_cancelled_variants_honor_pre_cancelled_signal() {
		let root = temp_root();
		fs::create_dir_all(&root).expect("root");
		fs::write(root.join("sample.txt"), "one\ntwo\n").expect("sample");
		let workspace = AppPrivateWorkspace::new(root.clone()).expect("workspace");
		let (tx, cancel) = tokio::sync::watch::channel(true);
		drop(tx);
		let err = workspace
			.read_text_cancelled("sample.txt", None, None, cancel.clone())
			.await
			.expect_err("read_text_cancelled");
		assert_eq!(err.code, ErrorCode::Cancelled);
		let err = workspace
			.read_ranges_cancelled(
				"sample.txt",
				&[LineRange { start: 1, end: Some(1) }],
				cancel.clone(),
			)
			.await
			.expect_err("read_ranges_cancelled");
		assert_eq!(err.code, ErrorCode::Cancelled);
		let err = workspace
			.read_whole_cancelled("sample.txt", cancel)
			.await
			.expect_err("read_whole_cancelled");
		assert_eq!(err.code, ErrorCode::Cancelled);
		let _ = fs::remove_dir_all(&root);
	}
}
