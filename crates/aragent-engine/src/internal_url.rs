//! Internal `scheme://` URLs: parser, selector peeling, and a scheme-keyed
//! handler router consulted by `read` before any filesystem probe.
//!
//! Ported from the router core in `crates/pi-agent/src/tools/internal_urls.rs`
//! (`InternalUrl::parse`, `scheme_of`, `InternalResource`, `ProtocolHandler`,
//! `InternalUrlRouter`) and the selector splitter in
//! `crates/pi-agent/src/tools/read.rs` (`split_internal_selector`). The
//! `pi-agent` donor is read-only; this port replaces `CancellationToken` with
//! the engine [`CancelSignal`], returns [`ApiError`] instead of raw strings,
//! and drops the donor's built-in `ssh`/`mcp`/`github`/`agent`/`local`
//! handlers: hosts mount handlers per scheme, with the reserved namespaces
//! limited to engine-provided built-ins (`artifact`, `git`, `skill`,
//! `http`/`https`; `memory` is mounted from the host `MemoryPort`).
//!
//! No host path ever crosses this seam: [`InternalResource`] carries only
//! URL/text identity, `locate` returns a workspace-relative display path, and
//! artifact range reads stream through [`ArtifactStore`] instead of exposing a
//! backing file.

use std::{
	collections::BTreeMap,
	path::PathBuf,
	sync::{Arc, Mutex, MutexGuard},
};

use async_trait::async_trait;

use crate::{
	domain::{ApiError, ErrorCode, Result},
	ports::{
		ArtifactStore, CancelSignal, LineRange, MAX_INLINE_ARTIFACT_BYTES, MemoryHit, MemoryPort,
		SkillReader, merge_line_ranges, parse_line_ranges,
	},
};

/// Scheme for spilled tool output.
pub const ARTIFACT_SCHEME: &str = "artifact";

/// Aragent-owned namespaces a host may never replace. `artifact`, `git`,
/// `skill`, `http`, and `https` are engine-provided built-ins. `memory` is
/// mounted from the host `MemoryPort` (a host may replace it).
pub const RESERVED_SCHEMES: [&str; 5] = ["artifact", "git", "http", "https", "skill"];

/// Selector grammar a scheme accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlSelectors {
	/// Peel trailing `:raw` / `:N-M` / `:raw:N-M` chunks from the URL.
	Lines,
	/// No selector grammar: forward the URL verbatim.
	None,
	/// Handler owns its own colon syntax (e.g. `git://show/<rev>:<path>`).
	Opaque,
}

/// One parsed internal URL (`artifact://0`, `skill://plugin:name`). Only the
/// first `://` separates the scheme; colons stay in `host`/`path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalUrl {
	pub scheme: String,
	/// Verbatim input, used as the resource identity.
	pub href:   String,
	pub host:   String,
	pub path:   String,
}

impl InternalUrl {
	#[must_use]
	pub fn parse(input: &str) -> Option<Self> {
		let scheme = scheme_of(input)?;
		let rest = &input[scheme.len() + 3..];
		let (host, path) = match rest.find('/') {
			Some(index) => (&rest[..index], &rest[index..]),
			None => (rest, ""),
		};
		Some(Self { scheme, href: input.to_string(), host: host.to_string(), path: path.to_string() })
	}
}

/// Scheme of a `scheme://` string, lowercased; `None` for a plain path or a
/// colon-containing path without `://` (no Windows-drive heuristics needed on
/// Android).
#[must_use]
pub fn scheme_of(raw: &str) -> Option<String> {
	let (scheme, _) = raw.split_once("://")?;
	let mut chars = scheme.chars();
	let first = chars.next()?;
	if !first.is_ascii_alphabetic() {
		return None;
	}
	if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
		return None;
	}
	Some(scheme.to_ascii_lowercase())
}

/// Resolved content for one internal URL. No host path is carried: `url` is
/// the display identity and `content` the materialized text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalResource {
	pub url:          String,
	pub content:      String,
	pub content_type: String,
	pub immutable:    bool,
	pub is_directory: bool,
}

impl InternalResource {
	#[must_use]
	pub fn text(url: &str, content: String) -> Self {
		Self {
			url: url.to_string(),
			content,
			content_type: "text/plain".to_string(),
			immutable: false,
			is_directory: false,
		}
	}
}

/// Immutable per-call context handed to handlers. Callers build it from the
/// active session; handlers never consult a process-global session registry.
#[derive(Debug, Clone, Default)]
pub struct InternalUrlContext {
	pub session_id: String,
	/// The caller peeled `:raw` from the URL (or passed a raw line range);
	/// HTTP handlers forward it to the fetch adapter so HTML is returned
	/// decoded instead of markdown-converted.
	pub raw:        bool,
}

impl InternalUrlContext {
	#[must_use]
	pub fn new(session_id: impl Into<String>) -> Self {
		Self { session_id: session_id.into(), raw: false }
	}

	#[must_use]
	pub fn with_raw(mut self, raw: bool) -> Self {
		self.raw = raw;
		self
	}
}

/// One scheme handler. `selectors` drives trailing-selector peeling; `resolve`
/// materializes the resource text; `locate` optionally names a workspace-
/// relative display location (never a host absolute path).
#[async_trait]
pub trait InternalUrlHandler: Send + Sync {
	fn scheme(&self) -> &str;

	fn selectors(&self) -> UrlSelectors {
		UrlSelectors::None
	}

	fn immutable(&self) -> bool {
		false
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource>;

	/// Bounded directory listing for an empty-host URL (`scheme://`).
	/// Default: no entries.
	async fn list(
		&self,
		_context: &InternalUrlContext,
		_cancel: &CancelSignal,
	) -> Result<Vec<String>> {
		Ok(Vec::new())
	}

	fn locate(&self, _url: &InternalUrl) -> Option<String> {
		None
	}
}

/// Router cap for empty-host directory listings.
pub(crate) const MAX_LIST_ENTRIES: usize = 100;

/// Render one empty-host listing, capped at [`MAX_LIST_ENTRIES`].
fn render_list_entries(entries: &[String]) -> String {
	if entries.is_empty() {
		return "No entries.\n".to_string();
	}
	let mut out = String::new();
	for entry in entries.iter().take(MAX_LIST_ENTRIES) {
		out.push_str(entry);
		out.push('\n');
	}
	if entries.len() > MAX_LIST_ENTRIES {
		out.push_str(&format!("... and {} more\n", entries.len() - MAX_LIST_ENTRIES));
	}
	out
}

/// Selector parsed from an internal URL's trailing `:...` suffix.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Sel {
	#[default]
	None,
	Raw,
	Outline,
	Lines {
		ranges: Vec<LineRange>,
		raw:    bool,
	},
}

/// Parse the peeled selector string (`raw`, `1-3000`, `raw:1-3000`,
/// `1-3000:raw`) into a [`Sel`]. Unsupported selector keywords fail explicitly
/// instead of falling through as part of the URL.
pub fn parse_selector(sel: Option<&str>) -> Result<Sel> {
	let Some(sel) = sel.filter(|value| !value.is_empty()) else {
		return Ok(Sel::None);
	};
	let chunks: Vec<&str> = sel.split(':').collect();
	if chunks.len() == 1 {
		let chunk = chunks[0];
		if chunk.eq_ignore_ascii_case("raw") {
			return Ok(Sel::Raw);
		}
		if chunk.eq_ignore_ascii_case("outline") {
			return Ok(Sel::Outline);
		}
		if is_unsupported_selector_keyword(chunk) || is_tail_candidate(chunk) {
			return Err(invalid_selector(sel));
		}
		if let Some(ranges) = parse_line_ranges(chunk)? {
			return Ok(Sel::Lines { ranges, raw: false });
		}
		return Err(invalid_selector(sel));
	}
	if chunks.len() == 2 {
		let (first, second) = (chunks[0], chunks[1]);
		let (raw, range_chunk) = if first.eq_ignore_ascii_case("raw") {
			(true, second)
		} else if second.eq_ignore_ascii_case("raw") {
			(true, first)
		} else {
			(false, "")
		};
		if raw {
			if let Some(ranges) = parse_line_ranges(range_chunk)? {
				return Ok(Sel::Lines { ranges, raw: true });
			}
		}
	}
	Err(invalid_selector(sel))
}

fn invalid_selector(sel: &str) -> ApiError {
	ApiError::invalid_request(format!(
		"Invalid internal URL selector ':{sel}'. Use :N, :N-M, :raw, :outline, or :raw:N-M (a range \
		 combined with raw, either side)."
	))
}

fn is_unsupported_selector_keyword(chunk: &str) -> bool {
	let lower = chunk.to_ascii_lowercase();
	matches!(lower.as_str(), "conflicts" | "img" | "map")
}

fn is_tail_candidate(chunk: &str) -> bool {
	let lower = chunk.to_ascii_lowercase();
	lower.starts_with('-')
		&& lower.len() > 1
		&& lower[1..]
			.chars()
			.all(|c| c.is_ascii_digit() || c == '-' || c == '+')
}

fn is_range_candidate(chunk: &str) -> bool {
	let stripped = chunk
		.strip_prefix('L')
		.or_else(|| chunk.strip_prefix('l'))
		.unwrap_or(chunk);
	let digits = stripped
		.find(|c: char| !c.is_ascii_digit())
		.unwrap_or(stripped.len());
	if digits == 0 {
		return false;
	}
	let rest = &stripped[digits..];
	if rest.is_empty() || rest == "-" || rest == ".." {
		return true;
	}
	let rhs = if let Some(rhs) = rest.strip_prefix("..") {
		rhs
	} else if let Some(rhs) = rest.strip_prefix('-') {
		rhs
	} else if let Some(rhs) = rest.strip_prefix('+') {
		rhs
	} else {
		return false;
	};
	let rhs = rhs
		.strip_prefix('L')
		.or_else(|| rhs.strip_prefix('l'))
		.unwrap_or(rhs);
	!rhs.is_empty() && rhs.chars().all(|c| c.is_ascii_digit())
}

fn is_range_list_candidate(chunk: &str) -> bool {
	!chunk.is_empty() && chunk.split(',').all(is_range_candidate)
}

/// Permissive shape check used only while peeling trailing selector chunks.
fn is_selector_chunk(chunk: &str) -> bool {
	let lower = chunk.to_ascii_lowercase();
	lower == "raw"
		|| lower == "outline"
		|| is_unsupported_selector_keyword(chunk)
		|| is_tail_candidate(chunk)
		|| is_range_list_candidate(chunk)
}

/// Default selector grammar for a scheme before a host mounts its handler.
/// `artifact`, `skill`, `memory`, and `http(s)` accept line selectors
/// (`HttpUrlHandler` advertises `Lines` so URL path suffixes peel like file
/// paths); `git` is opaque (colons belong to `git://show/<rev>:<path>`).
#[must_use]
pub fn default_selectors_for_scheme(scheme: &str) -> UrlSelectors {
	match scheme {
		"artifact" | "skill" | "memory" | "http" | "https" => UrlSelectors::Lines,
		"git" => UrlSelectors::Opaque,
		_ => UrlSelectors::None,
	}
}

/// Peel trailing selector chunks from `raw` according to `selectors`. Never
/// crosses the `://` separator; returns the base URL and parsed selector.
fn split_selector_with(raw: &str, selectors: UrlSelectors) -> Result<(String, Option<Sel>)> {
	if selectors != UrlSelectors::Lines {
		return Ok((raw.to_string(), None));
	}
	let Some(scheme) = scheme_of(raw) else {
		return Ok((raw.to_string(), None));
	};
	let scheme_end = scheme.len() + 3;
	if matches!(scheme.as_str(), "ssh" | "http" | "https") && !raw[scheme_end..].contains('/') {
		return Ok((raw.to_string(), None));
	}
	let end = raw.len();
	let mut start = end;
	let mut path = raw;
	let mut chunks = 0usize;
	while let Some(colon) = path.rfind(':') {
		if colon < scheme_end {
			break;
		}
		let tail = &path[colon + 1..];
		if !is_selector_chunk(tail) {
			break;
		}
		start = colon;
		chunks += 1;
		path = &path[..colon];
	}
	if chunks == 0 {
		return Ok((raw.to_string(), None));
	}
	let base = raw[..start].to_string();
	let sel = &raw[start + 1..end];
	Ok((base, Some(parse_selector(Some(sel))?)))
}

/// Context-free selector split used while parsing `read` arguments (the tool
/// validates/prepares arguments before a session router exists).
pub fn split_internal_selector(raw: &str) -> Result<(String, Option<Sel>)> {
	let Some(scheme) = scheme_of(raw) else {
		return Ok((raw.to_string(), None));
	};
	split_selector_with(raw, default_selectors_for_scheme(&scheme))
}

/// Error text for a scheme no handler registered.
#[must_use]
pub fn unknown_protocol_error(scheme: &str, supported: &[String]) -> String {
	let list = if supported.is_empty() {
		"none".to_string()
	} else {
		let mut schemes: Vec<String> = supported.iter().map(|name| format!("{name}://")).collect();
		schemes.sort();
		schemes.join(", ")
	};
	format!("Unknown protocol: {scheme}://\nSupported: {list}")
}

/// Scheme registry consulted by `read` before the filesystem. Holds handlers
/// only: every call carries its own [`InternalUrlContext`].
pub struct InternalUrlRouter {
	handlers: Mutex<BTreeMap<String, Arc<dyn InternalUrlHandler>>>,
}

impl Default for InternalUrlRouter {
	fn default() -> Self {
		Self::new()
	}
}

impl std::fmt::Debug for InternalUrlRouter {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("InternalUrlRouter")
			.field("schemes", &self.schemes())
			.finish()
	}
}

impl InternalUrlRouter {
	/// Empty router: unknown schemes are explicit protocol errors until a host
	/// mounts handlers.
	#[must_use]
	pub fn new() -> Self {
		Self { handlers: Mutex::new(BTreeMap::new()) }
	}

	/// Router with the engine's built-in `artifact://` handler already mounted.
	#[must_use]
	pub fn with_artifact(store: Arc<dyn ArtifactStore>) -> Self {
		let router = Self::new();
		let handler: Arc<dyn InternalUrlHandler> = Arc::new(ArtifactUrlHandler::new(store));
		let _ = router.mount_builtin(handler);
		router
	}

	fn lock_handlers(&self) -> MutexGuard<'_, BTreeMap<String, Arc<dyn InternalUrlHandler>>> {
		self
			.handlers
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Register one host-supplied handler. Reserved namespaces are refused so
	/// a host can never displace an engine built-in (`artifact`, `git`,
	/// `skill`, `http`, `https`).
	pub fn register(
		&self,
		handler: Arc<dyn InternalUrlHandler>,
	) -> Result<Option<Arc<dyn InternalUrlHandler>>> {
		let scheme = handler.scheme().to_ascii_lowercase();
		if RESERVED_SCHEMES.contains(&scheme.as_str()) {
			return Err(ApiError::invalid_request(format!(
				"{scheme}:// is reserved for built-in handlers"
			)));
		}
		Ok(self.lock_handlers().insert(scheme, handler))
	}

	/// Mount one engine-provided built-in handler for a reserved scheme. Only
	/// reserved namespaces are accepted here; non-reserved schemes use
	/// [`Self::register`].
	pub fn mount_builtin(
		&self,
		handler: Arc<dyn InternalUrlHandler>,
	) -> Result<Option<Arc<dyn InternalUrlHandler>>> {
		let scheme = handler.scheme().to_ascii_lowercase();
		if !RESERVED_SCHEMES.contains(&scheme.as_str()) {
			return Err(ApiError::invalid_request(format!(
				"{scheme}:// is not a reserved built-in scheme"
			)));
		}
		Ok(self.lock_handlers().insert(scheme, handler))
	}

	#[must_use]
	pub fn get_handler(&self, scheme: &str) -> Option<Arc<dyn InternalUrlHandler>> {
		self
			.lock_handlers()
			.get(&scheme.to_ascii_lowercase())
			.cloned()
	}

	/// Registered schemes, sorted.
	#[must_use]
	pub fn schemes(&self) -> Vec<String> {
		self.lock_handlers().keys().cloned().collect()
	}

	/// A new router with the named schemes removed, sharing every remaining
	/// handler `Arc`. Used to derive a restricted subagent router without
	/// mutating a parent's shared router.
	#[must_use]
	pub fn without_schemes(&self, schemes: &[&str]) -> Arc<Self> {
		let handlers = self
			.lock_handlers()
			.iter()
			.filter(|(scheme, _)| {
				!schemes
					.iter()
					.any(|excluded| excluded.eq_ignore_ascii_case(scheme))
			})
			.map(|(scheme, handler)| (scheme.clone(), Arc::clone(handler)))
			.collect();
		Arc::new(Self { handlers: Mutex::new(handlers) })
	}

	#[must_use]
	pub fn can_handle(&self, input: &str) -> bool {
		scheme_of(input).is_some_and(|scheme| self.get_handler(&scheme).is_some())
	}

	/// Split a trailing selector according to the registered handler's grammar
	/// (or the scheme default when no handler is registered yet).
	pub fn split_selector(&self, raw: &str) -> Result<(String, Option<Sel>)> {
		let Some(scheme) = scheme_of(raw) else {
			return Ok((raw.to_string(), None));
		};
		let selectors = self
			.get_handler(&scheme)
			.map(|handler| handler.selectors())
			.unwrap_or_else(|| default_selectors_for_scheme(&scheme));
		split_selector_with(raw, selectors)
	}

	/// Resolve one base internal URL (selector already peeled) through its
	/// handler.
	pub async fn resolve(
		&self,
		href: &str,
		context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource> {
		let url = InternalUrl::parse(href)
			.ok_or_else(|| ApiError::invalid_request(format!("Invalid internal URL: {href}")))?;
		let handler = self.get_handler(&url.scheme).ok_or_else(|| {
			ApiError::invalid_request(unknown_protocol_error(&url.scheme, &self.schemes()))
		})?;
		if url.host.is_empty() && (url.path.is_empty() || url.path == "/") {
			let entries = handler.list(context, &cancel).await?;
			return Ok(InternalResource {
				url:          url.href,
				content:      render_list_entries(&entries),
				content_type: "text/plain".to_string(),
				immutable:    handler.immutable(),
				is_directory: true,
			});
		}
		let mut resource = handler.resolve(&url, context, cancel).await?;
		if resource.url.is_empty() {
			resource.url = url.href;
		}
		resource.immutable = resource.immutable || handler.immutable();
		Ok(resource)
	}
}

/// Built-in read-only `artifact://` handler over an [`ArtifactStore`].
///
/// Range reads bypass this materializing path in the `read` tool (they stream
/// through [`ArtifactStore::read_ranges`]); this handler serves whole-resource
/// resolution with the 8 MiB full-content cap and marks the scheme immutable.
pub struct ArtifactUrlHandler {
	store: Arc<dyn ArtifactStore>,
}

impl ArtifactUrlHandler {
	#[must_use]
	pub fn new(store: Arc<dyn ArtifactStore>) -> Self {
		Self { store }
	}
}

fn validate_artifact_id(url: &InternalUrl) -> Result<&str> {
	if url.host.is_empty() {
		return Err(ApiError::invalid_request("artifact:// URL requires a numeric ID: artifact://0"));
	}
	if !url.host.bytes().all(|byte| byte.is_ascii_digit()) {
		return Err(ApiError::invalid_request(format!(
			"artifact:// ID must be numeric, got: {}",
			url.host
		)));
	}
	Ok(&url.host)
}

/// Built-in `skill://<name>` handler (reviewer F2): resolves against the
/// host-supplied snapshot handle shared with the actor, so a refreshed
/// scan becomes visible without reopening the session. Skill bodies are
/// read through the host [`SkillReader`] carried by the snapshot (defaulting
/// to [`UnavailableSkillReader`](crate::ports::UnavailableSkillReader) when
/// the host attached none), or the explicit reader from
/// [`SkillUrlHandler::with_reader`]. Skill bodies are immutable within a
/// snapshot generation; selectors are line ranges.
pub struct SkillUrlHandler {
	snapshot:        Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	reader:          Arc<dyn SkillReader>,
	explicit_reader: bool,
}

impl SkillUrlHandler {
	#[must_use]
	pub fn new(snapshot: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>) -> Self {
		let reader = snapshot
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.reader();
		Self { snapshot, reader, explicit_reader: false }
	}

	/// Build with an explicit host reader, overriding any reader attached to
	/// the snapshot (including one swapped in by a later refresh).
	#[must_use]
	pub fn with_reader(
		snapshot: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
		reader: Arc<dyn SkillReader>,
	) -> Self {
		Self { snapshot, reader, explicit_reader: true }
	}
}

#[async_trait::async_trait]
impl InternalUrlHandler for SkillUrlHandler {
	fn scheme(&self) -> &str {
		"skill"
	}

	fn selectors(&self) -> UrlSelectors {
		UrlSelectors::Lines
	}

	fn immutable(&self) -> bool {
		true
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		_context: &InternalUrlContext,
		_cancel: CancelSignal,
	) -> Result<InternalResource> {
		let snapshot = self
			.snapshot
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		let reader: Arc<dyn SkillReader> = if self.explicit_reader {
			Arc::clone(&self.reader)
		} else {
			snapshot.reader()
		};
		let content = crate::skills::resolve_skill_uri(&snapshot, &url.href, reader.as_ref()).await?;
		Ok(InternalResource {
			url:          url.href.clone(),
			content:      content.body,
			content_type: "text/markdown".to_string(),
			immutable:    true,
			is_directory: false,
		})
	}

	async fn list(
		&self,
		_context: &InternalUrlContext,
		_cancel: &CancelSignal,
	) -> Result<Vec<String>> {
		let snapshot = self
			.snapshot
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		Ok(snapshot
			.entries()
			.iter()
			.take(MAX_LIST_ENTRIES)
			.map(|skill| format!("skill://{}", skill.name))
			.collect())
	}
}

const MEMORY_MAX_BYTES: usize = 1024 * 1024;
const MEMORY_TRUNCATION_MARKER: &str = "... [memory output truncated]\n";

fn bounded_memory_output(text: &str, max_entries: usize) -> String {
	if text.is_empty() {
		return String::new();
	}
	let budget = MEMORY_MAX_BYTES.saturating_sub(MEMORY_TRUNCATION_MARKER.len() + 1);
	let mut out = String::new();
	let mut entries = 0usize;
	let mut truncated = false;
	for line in text.lines() {
		if entries >= max_entries {
			truncated = true;
			break;
		}
		let sep = usize::from(!out.is_empty());
		if out.len().saturating_add(sep).saturating_add(line.len()) > budget {
			let available = budget.saturating_sub(out.len()).saturating_sub(sep);
			let cut = crate::args::floor_char_boundary(line, available);
			if cut > 0 {
				if sep == 1 {
					out.push('\n');
				}
				out.push_str(&line[..cut]);
			}
			truncated = true;
			break;
		}
		if sep == 1 {
			out.push('\n');
		}
		out.push_str(line);
		entries += 1;
	}
	if truncated {
		if !out.is_empty() {
			out.push('\n');
		}
		out.push_str(MEMORY_TRUNCATION_MARKER);
	}
	out
}

fn render_memory_hit(hit: &MemoryHit) -> String {
	let mut out = format!("# Memory {}\n\n- scope: {}\n", hit.id, hit.scope);
	if let Some(context) = hit.context.as_deref() {
		out.push_str(&format!("- context: {}\n", context.replace('\n', " ")));
	}
	out.push('\n');
	out.push_str(&hit.body);
	out.push('\n');
	out
}

/// Built-in `memory://` handler over [`MemoryPort`]: `memory://root` renders
/// the bounded memory index and `memory://<id>` renders one recallable
/// record. Output is capped at 100 entries / 1 MiB with a truncation marker.
pub struct MemoryUrlHandler {
	memory: Arc<dyn MemoryPort>,
	cwd:    Option<PathBuf>,
}

impl MemoryUrlHandler {
	#[must_use]
	pub fn new(memory: Arc<dyn MemoryPort>, cwd: Option<PathBuf>) -> Self {
		Self { memory, cwd }
	}

	async fn list_ids(&self, cancel: CancelSignal) -> Result<Vec<String>> {
		let index = self.memory.index(self.cwd.as_deref(), cancel).await?;
		let mut entries = vec!["memory://root".to_string()];
		for line in index.lines() {
			let Some(rest) = line.trim_start().strip_prefix('[') else {
				continue;
			};
			let Some((id, _)) = rest.split_once(']') else {
				continue;
			};
			let id = id.trim();
			if id.is_empty() {
				continue;
			}
			entries.push(format!("memory://{id}"));
			if entries.len() >= MAX_LIST_ENTRIES {
				break;
			}
		}
		Ok(entries)
	}
}

#[async_trait::async_trait]
impl InternalUrlHandler for MemoryUrlHandler {
	fn scheme(&self) -> &str {
		"memory"
	}

	fn selectors(&self) -> UrlSelectors {
		UrlSelectors::Lines
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource> {
		if url.host.is_empty() && (url.path.is_empty() || url.path == "/") {
			let entries = self.list(context, &cancel).await?;
			return Ok(InternalResource {
				url:          url.href.clone(),
				content:      render_list_entries(&entries),
				content_type: "text/plain".to_string(),
				immutable:    false,
				is_directory: true,
			});
		}
		if url.host == "root" && (url.path.is_empty() || url.path == "/") {
			let index = self.memory.index(self.cwd.as_deref(), cancel).await?;
			let content = bounded_memory_output(&index, MAX_LIST_ENTRIES);
			let content = if content.trim().is_empty() {
				"No memory entries.\n".to_string()
			} else {
				content
			};
			return Ok(InternalResource {
				url: url.href.clone(),
				content,
				content_type: "text/markdown".to_string(),
				immutable: false,
				is_directory: false,
			});
		}
		if !url.path.trim_matches('/').is_empty() {
			return Err(ApiError::invalid_request(format!(
				"memory:// URL supports memory://root or memory://<id>, got {}",
				url.href
			)));
		}
		let id = url.host.as_str();
		let hit = self
			.memory
			.get(self.cwd.as_deref(), id, cancel)
			.await?
			.ok_or_else(|| {
				ApiError::new(ErrorCode::NotFound, format!("memory record not found: {id}"))
			})?;
		let content = bounded_memory_output(&render_memory_hit(&hit), usize::MAX);
		Ok(InternalResource {
			url: url.href.clone(),
			content,
			content_type: "text/markdown".to_string(),
			immutable: false,
			is_directory: false,
		})
	}

	async fn list(
		&self,
		_context: &InternalUrlContext,
		cancel: &CancelSignal,
	) -> Result<Vec<String>> {
		self.list_ids(cancel.clone()).await
	}
}

/// Built-in `git://` handler over [`GitPort`]: `git://info|status|log|diff`
/// plus `git://show/<rev>:<path>`. Verbs render workspace-relative text
/// only — no host paths cross this seam.
pub struct GitUrlHandler {
	git: Arc<dyn crate::ports::GitPort>,
}

impl GitUrlHandler {
	#[must_use]
	pub fn new(git: Arc<dyn crate::ports::GitPort>) -> Self {
		Self { git }
	}

	fn path_filter(url: &InternalUrl) -> Option<String> {
		let path = url.path.trim_start_matches('/');
		(!path.is_empty()).then(|| path.to_string())
	}

	fn render_file_list(label: &str, files: &[String], out: &mut String) {
		const MAX_RENDERED_FILES: usize = 100;
		out.push_str(&format!("{label} ({}):\n", files.len()));
		for file in files.iter().take(MAX_RENDERED_FILES) {
			out.push_str(&format!("  {file}\n"));
		}
		if files.len() > MAX_RENDERED_FILES {
			out.push_str(&format!("  ... and {} more\n", files.len() - MAX_RENDERED_FILES));
		}
	}
}

#[async_trait::async_trait]
impl InternalUrlHandler for GitUrlHandler {
	fn scheme(&self) -> &str {
		"git"
	}

	fn selectors(&self) -> UrlSelectors {
		// `show/<rev>:<path>` owns its colon syntax; no peeling.
		UrlSelectors::Opaque
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		_context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource> {
		let _ = cancel;
		let content = match url.host.as_str() {
			"info" => match self.git.repo_info().await? {
				Some(info) => {
					let root_name = info.root.file_name().map_or_else(
						|| info.root.to_string_lossy().into_owned(),
						|name| name.to_string_lossy().into_owned(),
					);
					let head = match &info.head_state {
						crate::ports::HeadState::Ref { branch, commit, .. } => {
							let branch = branch.as_deref().unwrap_or("<ref>");
							match commit {
								Some(sha) => format!("{branch} @ {}", &sha[..sha.len().min(12)]),
								None => format!("{branch} (unborn)"),
							}
						},
						crate::ports::HeadState::Detached { commit } => match commit {
							Some(sha) => format!("detached @ {}", &sha[..sha.len().min(12)]),
							None => "detached (unreadable)".to_string(),
						},
					};
					format!("root: {root_name}\nhead: {head}\nreftable: {}\n", info.is_reftable)
				},
				None => "not a git repository\n".to_string(),
			},
			"status" => {
				let status = self.git.status().await?;
				let mut out = String::new();
				Self::render_file_list("staged", &status.staged_files, &mut out);
				Self::render_file_list("unstaged", &status.unstaged_files, &mut out);
				Self::render_file_list("untracked", &status.untracked_files, &mut out);
				out
			},
			"log" => {
				let request =
					crate::ports::GitLogRequest { path: Self::path_filter(url), ..Default::default() };
				let commits = self.git.log(&request).await?;
				let mut out = String::new();
				for commit in commits {
					let subject = commit.message.lines().next().unwrap_or("");
					let short = &commit.sha[..commit.sha.len().min(12)];
					out.push_str(&format!("{short} {subject} <{}>\n", commit.author_email));
				}
				out
			},
			"diff" => {
				let request = crate::ports::GitDiffRequest {
					paths: Self::path_filter(url).into_iter().collect(),
					..Default::default()
				};
				self.git.diff(&request).await?
			},
			"show" => {
				let spec = url.path.trim_start_matches('/');
				let Some((rev, path)) = spec.split_once(':') else {
					return Err(ApiError::invalid_request(format!(
						"git://show expects git://show/<rev>:<path>, got {}",
						url.href
					)));
				};
				let bytes = self.git.read_blob(rev, path).await?;
				match String::from_utf8(bytes) {
					Ok(text) => text,
					Err(_) => {
						return Err(ApiError::invalid_request(format!(
							"git blob {rev}:{path} is not valid UTF-8 text"
						)));
					},
				}
			},
			verb => {
				return Err(ApiError::invalid_request(format!(
					"unknown git:// verb '{verb}'; use info, status, log, diff, or show/<rev>:<path>"
				)));
			},
		};
		Ok(InternalResource::text(&url.href, content))
	}
}

/// Built-in `http://`/`https://` handler over [`WebFetchPort`]: resolves
/// through the host fetch port (SSRF policy stays host-side); line-range
/// selectors are peeled by the router and applied by the read tool.
pub struct HttpUrlHandler {
	scheme: &'static str,
	fetch:  Arc<dyn crate::ports::WebFetchPort>,
}

impl HttpUrlHandler {
	#[must_use]
	pub fn new(scheme: &'static str, fetch: Arc<dyn crate::ports::WebFetchPort>) -> Self {
		Self { scheme, fetch }
	}
}

#[async_trait::async_trait]
impl InternalUrlHandler for HttpUrlHandler {
	fn scheme(&self) -> &str {
		self.scheme
	}

	fn selectors(&self) -> UrlSelectors {
		UrlSelectors::Lines
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource> {
		let response = self
			.fetch
			.fetch(
				&crate::ports::WebFetchRequest {
					url:    url.href.clone(),
					ranges: Vec::new(),
					raw:    context.raw,
				},
				cancel,
			)
			.await?;
		Ok(InternalResource {
			url:          url.href.clone(),
			content:      response.text,
			content_type: if response.content_type.is_empty() {
				"text/plain".to_string()
			} else {
				response.content_type
			},
			immutable:    false,
			is_directory: false,
		})
	}
}

#[async_trait]
impl InternalUrlHandler for ArtifactUrlHandler {
	fn scheme(&self) -> &str {
		ARTIFACT_SCHEME
	}

	fn selectors(&self) -> UrlSelectors {
		UrlSelectors::Lines
	}

	fn immutable(&self) -> bool {
		true
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		context: &InternalUrlContext,
		cancel: CancelSignal,
	) -> Result<InternalResource> {
		if url.host.is_empty() && (url.path.is_empty() || url.path == "/") {
			let entries = self.list(context, &cancel).await?;
			return Ok(InternalResource {
				url:          url.href.clone(),
				content:      render_list_entries(&entries),
				content_type: "text/plain".to_string(),
				immutable:    true,
				is_directory: true,
			});
		}
		let id = validate_artifact_id(url)?;
		let resolved = self.store.resolve(&context.session_id, id).await?;
		if resolved.size > MAX_INLINE_ARTIFACT_BYTES {
			return Err(ApiError::invalid_request(format!(
				"Artifact {id} is {size} bytes; full internal resolution is blocked. Use read \
				 selectors such as artifact://{id}:1-3000 or artifact://{id}:raw:1-3000.",
				size = resolved.size,
			)));
		}
		let result = self
			.store
			.read_ranges(&context.session_id, id, &[LineRange { start: 1, end: None }], false, cancel)
			.await?;
		let content = result.content();
		Ok(InternalResource {
			url: url.href.clone(),
			content,
			content_type: resolved.content_type,
			immutable: true,
			is_directory: false,
		})
	}

	async fn list(
		&self,
		context: &InternalUrlContext,
		_cancel: &CancelSignal,
	) -> Result<Vec<String>> {
		let ids = self.store.list(&context.session_id).await?;
		Ok(ids
			.into_iter()
			.map(|id| format!("{ARTIFACT_SCHEME}://{id}"))
			.collect())
	}

	fn locate(&self, _url: &InternalUrl) -> Option<String> {
		None
	}
}

/// Parse the selector suffix into merged ranges with the raw flag. `None`
/// yields the whole resource (`1-`).
pub(crate) fn selector_ranges(sel: &Sel) -> (Vec<LineRange>, bool) {
	match sel {
		Sel::None | Sel::Outline => (vec![LineRange { start: 1, end: None }], false),
		Sel::Raw => (vec![LineRange { start: 1, end: None }], true),
		Sel::Lines { ranges, raw } => (ranges.clone(), *raw),
	}
}

pub(crate) fn merged_selector_ranges(sel: &Sel) -> Result<(Vec<LineRange>, bool)> {
	let (ranges, raw) = selector_ranges(sel);
	let merged = merge_line_ranges(&ranges)?;
	Ok((merged, raw))
}

#[cfg(test)]
mod tests {
	use async_trait::async_trait;

	use super::*;
	use crate::ports::{ArtifactMeta, ArtifactStore as _, UnavailableArtifactStore};

	struct StaticHandler {
		scheme:    &'static str,
		selectors: UrlSelectors,
		immutable: bool,
	}

	#[async_trait]
	impl InternalUrlHandler for StaticHandler {
		fn scheme(&self) -> &str {
			self.scheme
		}

		fn selectors(&self) -> UrlSelectors {
			self.selectors
		}

		fn immutable(&self) -> bool {
			self.immutable
		}

		async fn resolve(
			&self,
			url: &InternalUrl,
			_context: &InternalUrlContext,
			_cancel: CancelSignal,
		) -> Result<InternalResource> {
			Ok(InternalResource::text(&url.href, format!("body of {}", url.href)))
		}
	}

	fn artifact_router() -> InternalUrlRouter {
		InternalUrlRouter::with_artifact(Arc::new(UnavailableArtifactStore))
	}

	fn cancel() -> (tokio::sync::watch::Sender<bool>, CancelSignal) {
		tokio::sync::watch::channel(false)
	}

	#[test]
	fn internal_url_parse_keeps_colons_and_requires_scheme_separator() {
		let parsed = InternalUrl::parse("artifact://0").expect("artifact");
		assert_eq!(parsed.scheme, "artifact");
		assert_eq!(parsed.host, "0");
		assert_eq!(parsed.path, "");
		let skill = InternalUrl::parse("skill://plugin:name/path:1").expect("skill");
		assert_eq!(skill.host, "plugin:name");
		assert_eq!(skill.path, "/path:1");
		assert_eq!(scheme_of("a:b.txt"), None, "no :// is a plain path");
		assert_eq!(scheme_of("artifact://0").as_deref(), Some("artifact"));
	}

	#[test]
	fn selector_peel_matrix_handles_raw_ranges_and_colon_paths() {
		let router = artifact_router();
		let (base, sel) = router.split_selector("artifact://0:1-3000").expect("split");
		assert_eq!(base, "artifact://0");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 1, end: Some(3000) }], raw: false })
		);

		let (base, sel) = router
			.split_selector("artifact://0:raw:1-3000")
			.expect("split");
		assert_eq!(base, "artifact://0");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 1, end: Some(3000) }], raw: true })
		);

		let (base, sel) = router
			.split_selector("artifact://0:1-3000:raw")
			.expect("split");
		assert_eq!(base, "artifact://0");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 1, end: Some(3000) }], raw: true })
		);

		let (base, sel) = router.split_selector("artifact://0:raw").expect("split");
		assert_eq!(base, "artifact://0");
		assert_eq!(sel, Some(Sel::Raw));

		let (base, sel) = router.split_selector("artifact://0").expect("split");
		assert_eq!(base, "artifact://0");
		assert_eq!(sel, None);

		for plain in ["a:b.txt", "dir/a:1x", "a.txt:10-20"] {
			let (base, sel) = router.split_selector(plain).expect("plain");
			assert_eq!(base, plain);
			assert_eq!(sel, None, "{plain}");
		}
		for opaque in ["git://show/rev:path", "http://host:8080/x", "ssh://host:2222"] {
			let (base, sel) = router.split_selector(opaque).expect("opaque");
			assert_eq!(base, opaque);
			assert_eq!(sel, None, "{opaque}");
		}

		let error = router
			.split_selector("artifact://0:0-5")
			.expect_err("0-based");
		assert!(error.message.contains("1-based"), "{}", error.message);
		let error = router
			.split_selector("artifact://0:conflicts")
			.expect_err("unsupported");
		assert!(error.message.contains("Invalid internal URL selector"), "{}", error.message);
	}

	#[test]
	fn http_selectors_peel_path_suffix_but_preserve_port_without_slash() {
		let router = InternalUrlRouter::new();
		for scheme in ["http", "https"] {
			router
				.mount_builtin(Arc::new(HttpUrlHandler::new(scheme, Arc::new(FakeFetchPort)))
					as Arc<dyn InternalUrlHandler>)
				.expect("mount http handler");
		}

		let (base, sel) = router
			.split_selector("https://example.com:8080/page:1-20")
			.expect("split page selector");
		assert_eq!(base, "https://example.com:8080/page");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 1, end: Some(20) }], raw: false })
		);

		let (base, sel) = router
			.split_selector("https://example.com:8080")
			.expect("split host only");
		assert_eq!(base, "https://example.com:8080");
		assert_eq!(sel, None, "port colon must not peel without a path slash");

		let (base, sel) = router
			.split_selector("https://example.com:8080/121212")
			.expect("split numeric path");
		assert_eq!(base, "https://example.com:8080/121212");
		assert_eq!(sel, None, "numeric path after the port is not a selector");

		let (base, sel) = router
			.split_selector("ssh://host:2222")
			.expect("split ssh host only");
		assert_eq!(base, "ssh://host:2222");
		assert_eq!(sel, None);

		let (base, sel) =
			split_selector_with("ssh://host:2222", UrlSelectors::Lines).expect("split ssh lines");
		assert_eq!(base, "ssh://host:2222");
		assert_eq!(sel, None, "ssh without a path slash keeps its port");
	}

	#[test]
	fn default_http_selectors_match_handler_lines_without_mounted_router() {
		for scheme in ["http", "https"] {
			assert_eq!(default_selectors_for_scheme(scheme), UrlSelectors::Lines, "{scheme}");
		}
		assert_eq!(default_selectors_for_scheme("git"), UrlSelectors::Opaque);
		assert_eq!(default_selectors_for_scheme("ssh"), UrlSelectors::None);
		let (base, sel) = split_internal_selector("https://example.com/page:1-20")
			.expect("split internal http selector");
		assert_eq!(base, "https://example.com/page");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 1, end: Some(20) }], raw: false })
		);
		let (base, sel) =
			split_internal_selector("http://example.com:8080/page:raw").expect("split raw");
		assert_eq!(base, "http://example.com:8080/page");
		assert_eq!(sel, Some(Sel::Raw));
		let (base, sel) =
			split_internal_selector("https://example.com:8080/page").expect("port preserved");
		assert_eq!(base, "https://example.com:8080/page");
		assert_eq!(sel, None);
	}

	#[test]
	fn without_schemes_derives_restricted_router_without_mutating_source() {
		let router = InternalUrlRouter::new();
		router
			.mount_builtin(Arc::new(HttpUrlHandler::new("http", Arc::new(FakeFetchPort)))
				as Arc<dyn InternalUrlHandler>)
			.expect("mount http");
		router
			.mount_builtin(
				Arc::new(GitUrlHandler::new(Arc::new(FakeGitPort))) as Arc<dyn InternalUrlHandler>
			)
			.expect("mount git");
		let restricted = router.without_schemes(&["http", "https"]);
		assert!(restricted.get_handler("http").is_none());
		assert!(restricted.get_handler("https").is_none());
		assert!(restricted.get_handler("git").is_some());
		assert!(router.get_handler("http").is_some(), "source router untouched");
	}

	#[test]
	fn custom_lines_handler_peels_and_reserved_namespaces_refuse_registration() {
		let router = InternalUrlRouter::new();
		router
			.register(Arc::new(StaticHandler {
				scheme:    "custom",
				selectors: UrlSelectors::Lines,
				immutable: true,
			}))
			.expect("register custom");
		let (base, sel) = router.split_selector("custom://thing:2-3").expect("split");
		assert_eq!(base, "custom://thing");
		assert_eq!(
			sel,
			Some(Sel::Lines { ranges: vec![LineRange { start: 2, end: Some(3) }], raw: false })
		);
		assert_eq!(router.schemes(), vec!["custom".to_string()]);
		assert!(router.can_handle("custom://thing"));

		for reserved in RESERVED_SCHEMES {
			let error = router
				.register(Arc::new(StaticHandler {
					scheme:    reserved,
					selectors: UrlSelectors::None,
					immutable: true,
				}))
				.err()
				.expect("reserved must refuse host registration");
			assert!(error.message.contains("reserved"), "{reserved}: {}", error.message);
		}
		let error = router
			.mount_builtin(Arc::new(StaticHandler {
				scheme:    "notbuiltin",
				selectors: UrlSelectors::None,
				immutable: true,
			}))
			.err()
			.expect("non-reserved builtin refused");
		assert!(error.message.contains("not a reserved"), "{}", error.message);
	}

	#[tokio::test]
	async fn router_resolves_handler_text_and_reports_unknown_scheme_without_paths() {
		let router = InternalUrlRouter::new();
		router
			.register(Arc::new(StaticHandler {
				scheme:    "custom",
				selectors: UrlSelectors::None,
				immutable: true,
			}))
			.expect("register");
		let (_tx, cancel) = cancel();
		let context = InternalUrlContext::new("s1");
		let resource = router
			.resolve("custom://thing", &context, cancel.clone())
			.await
			.expect("resolve");
		assert_eq!(resource.url, "custom://thing");
		assert_eq!(resource.content, "body of custom://thing");
		assert!(resource.immutable);
		assert_eq!(resource.content_type, "text/plain");

		let error = router
			.resolve("nope://thing", &context, cancel)
			.await
			.expect_err("unknown scheme");
		assert_eq!(error.code, crate::domain::ErrorCode::InvalidRequest);
		assert_eq!(error.message, "Unknown protocol: nope://\nSupported: custom://");
	}

	struct FakeGitPort;

	#[async_trait]
	impl crate::ports::GitPort for FakeGitPort {
		async fn repo_info(&self) -> crate::domain::Result<Option<crate::ports::RepoInfo>> {
			Ok(Some(crate::ports::RepoInfo {
				root:           std::path::PathBuf::from("/home/user/project"),
				git_entry_path: std::path::PathBuf::from("/home/user/project/.git"),
				git_dir:        std::path::PathBuf::from("/home/user/project/.git"),
				common_dir:     std::path::PathBuf::from("/home/user/project/.git"),
				head_path:      std::path::PathBuf::from("/home/user/project/.git/HEAD"),
				head_state:     crate::ports::HeadState::Ref {
					ref_name: "refs/heads/main".to_string(),
					branch:   Some("main".to_string()),
					commit:   Some("abcdef0123456789".to_string()),
				},
				is_reftable:    false,
			}))
		}

		async fn status(&self) -> crate::domain::Result<crate::ports::RepoStatus> {
			Ok(crate::ports::RepoStatus {
				staged:          1,
				unstaged:        0,
				untracked:       2,
				staged_files:    vec!["src/main.rs".to_string()],
				unstaged_files:  Vec::new(),
				untracked_files: vec!["notes.txt".to_string(), "target/".to_string()],
			})
		}

		async fn diff(
			&self,
			request: &crate::ports::GitDiffRequest,
		) -> crate::domain::Result<String> {
			Ok(format!("diff for {:?}", request.paths))
		}

		async fn log(
			&self,
			_request: &crate::ports::GitLogRequest,
		) -> crate::domain::Result<Vec<crate::ports::GitCommit>> {
			Ok(vec![crate::ports::GitCommit {
				sha:          "abcdef0123456789".to_string(),
				parents:      Vec::new(),
				author_name:  "A U Thor".to_string(),
				author_email: "a@example.com".to_string(),
				message:      "subject line\n\nbody".to_string(),
			}])
		}

		async fn read_blob(&self, rev: &str, path: &str) -> crate::domain::Result<Vec<u8>> {
			Ok(format!("blob at {rev}:{path}").into_bytes())
		}

		async fn tracked_and_changed_files(&self) -> crate::domain::Result<Vec<String>> {
			Ok(Vec::new())
		}

		async fn create_checkpoint(
			&self,
			_checkpoint: &crate::ports::CheckpointRef,
		) -> crate::domain::Result<()> {
			Ok(())
		}

		async fn restore_checkpoint(
			&self,
			_checkpoint: &crate::ports::CheckpointRef,
		) -> crate::domain::Result<()> {
			Ok(())
		}
	}

	struct FakeFetchPort;

	#[async_trait]
	impl crate::ports::WebFetchPort for FakeFetchPort {
		async fn fetch(
			&self,
			request: &crate::ports::WebFetchRequest,
			_cancel: CancelSignal,
		) -> crate::domain::Result<crate::ports::WebFetchResponse> {
			Ok(crate::ports::WebFetchResponse {
				text:         format!("fetched {}", request.url),
				final_url:    request.url.clone(),
				content_type: "text/markdown".to_string(),
				status:       200,
			})
		}
	}

	#[tokio::test]
	async fn git_info_renders_head_without_host_paths() {
		let handler = GitUrlHandler::new(Arc::new(FakeGitPort));
		let (_tx, cancel) = cancel();
		let url = InternalUrl::parse("git://info").expect("parse");
		let resource = handler
			.resolve(&url, &InternalUrlContext::default(), cancel.clone())
			.await
			.expect("info resolves");
		assert!(resource.content.contains("root: project"), "{}", resource.content);
		assert!(resource.content.contains("main @ abcdef012345"), "{}", resource.content);
		assert!(!resource.content.contains("/home/user"), "host path leaked: {}", resource.content);
	}

	#[tokio::test]
	async fn git_show_splits_rev_and_path() {
		let handler = GitUrlHandler::new(Arc::new(FakeGitPort));
		let (_tx, cancel) = cancel();
		let url = InternalUrl::parse("git://show/HEAD:src/main.rs").expect("parse");
		let resource = handler
			.resolve(&url, &InternalUrlContext::default(), cancel.clone())
			.await
			.expect("show resolves");
		assert_eq!(resource.content, "blob at HEAD:src/main.rs");
		let bad = InternalUrl::parse("git://show/HEAD").expect("parse");
		let error = handler
			.resolve(&bad, &InternalUrlContext::default(), cancel)
			.await
			.expect_err("colon-less show must fail");
		assert_eq!(error.code, crate::domain::ErrorCode::InvalidRequest);
	}

	#[tokio::test]
	async fn git_unknown_verb_is_invalid_request() {
		let handler = GitUrlHandler::new(Arc::new(FakeGitPort));
		let (_tx, cancel) = cancel();
		let url = InternalUrl::parse("git://frobnicate").expect("parse");
		let error = handler
			.resolve(&url, &InternalUrlContext::default(), cancel)
			.await
			.expect_err("unknown verb must fail");
		assert_eq!(error.code, crate::domain::ErrorCode::InvalidRequest);
		assert!(error.message.contains("unknown git:// verb"), "{}", error.message);
	}

	#[tokio::test]
	async fn http_handler_fetches_and_carries_content_type() {
		let handler = HttpUrlHandler::new("https", Arc::new(FakeFetchPort));
		assert_eq!(handler.selectors(), UrlSelectors::Lines);
		let (_tx, cancel) = cancel();
		let url = InternalUrl::parse("https://example.com/page").expect("parse");
		let resource = handler
			.resolve(&url, &InternalUrlContext::default(), cancel.clone())
			.await
			.expect("fetch resolves");
		assert_eq!(resource.content, "fetched https://example.com/page");
		assert_eq!(resource.content_type, "text/markdown");
	}

	#[tokio::test]
	async fn unavailable_artifact_store_defaults_are_unavailable() {
		let store = UnavailableArtifactStore;
		let (_tx, cancel) = cancel();
		let error = store
			.put("s1", b"x", &ArtifactMeta::text(), cancel.clone())
			.await
			.expect_err("put unavailable");
		assert_eq!(error.code, crate::domain::ErrorCode::Unavailable);
		let error = store
			.resolve("s1", "0")
			.await
			.expect_err("resolve unavailable");
		assert_eq!(error.code, crate::domain::ErrorCode::Unavailable);
		let error = store
			.read_ranges("s1", "0", &[LineRange { start: 1, end: None }], false, cancel)
			.await
			.expect_err("read unavailable");
		assert_eq!(error.code, crate::domain::ErrorCode::Unavailable);
	}

	struct FakeMemoryPort {
		index: String,
		hits:  Vec<MemoryHit>,
	}

	#[async_trait]
	impl MemoryPort for FakeMemoryPort {
		async fn retain(
			&self,
			_cwd: Option<&std::path::Path>,
			_items: &[crate::ports::MemoryItem],
			_cancel: CancelSignal,
		) -> Result<usize> {
			Ok(0)
		}

		async fn recall(
			&self,
			_cwd: Option<&std::path::Path>,
			query: &str,
			_cancel: CancelSignal,
		) -> Result<Vec<MemoryHit>> {
			Ok(self
				.hits
				.iter()
				.filter(|hit| hit.id.eq_ignore_ascii_case(query))
				.cloned()
				.collect())
		}

		async fn reflect(
			&self,
			_cwd: Option<&std::path::Path>,
			_query: &str,
			_context: Option<&str>,
			_cancel: CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}

		async fn memory_edit(
			&self,
			_cwd: Option<&std::path::Path>,
			_op: crate::ports::MemoryEditOp,
			_id: &str,
			_content: Option<&str>,
			_importance: Option<f64>,
			_replacement_id: Option<&str>,
			_cancel: CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}

		async fn index(
			&self,
			_cwd: Option<&std::path::Path>,
			_cancel: CancelSignal,
		) -> Result<String> {
			Ok(self.index.clone())
		}
	}

	#[tokio::test]
	async fn memory_handler_bounds_root_lists_ids_and_resolves_records() {
		let mut index = String::new();
		for i in 0..150 {
			index.push_str(&format!("[{i:032}] body {i}\n"));
		}
		let record_id = format!("{:032}", 0);
		let hits = vec![MemoryHit {
			id:      record_id.clone(),
			body:    "x".repeat(MEMORY_MAX_BYTES + 10),
			context: Some("ctx\nline".to_string()),
			scope:   "global".to_string(),
		}];
		let handler = MemoryUrlHandler::new(Arc::new(FakeMemoryPort { index, hits }), None);
		let (_tx, cancel) = cancel();
		let context = InternalUrlContext::new("s1");

		let root = handler
			.resolve(&InternalUrl::parse("memory://root").expect("parse"), &context, cancel.clone())
			.await
			.expect("root index");
		assert!(root.content.contains("body 0"), "{}", root.content);
		assert!(!root.content.contains("body 149"), "root capped at 100 entries");
		assert!(root.content.contains("truncated"), "{}", root.content);
		assert!(root.content.len() <= MEMORY_MAX_BYTES);

		let entries = handler.list(&context, &cancel).await.expect("list");
		assert_eq!(entries.len(), MAX_LIST_ENTRIES);
		assert_eq!(entries[0], "memory://root");
		assert_eq!(entries[1], format!("memory://{record_id}"));

		let record = handler
			.resolve(
				&InternalUrl::parse(&format!("memory://{record_id}")).expect("parse"),
				&context,
				cancel.clone(),
			)
			.await
			.expect("record");
		assert!(record.content.contains("scope: global"), "{}", record.content);
		assert!(record.content.contains("context: ctx line"), "{}", record.content);
		assert!(record.content.len() <= MEMORY_MAX_BYTES);
		assert!(record.content.contains("truncated"));

		let missing = handler
			.resolve(
				&InternalUrl::parse("memory://ffffffffffffffffffffffffffffffff").expect("parse"),
				&context,
				cancel,
			)
			.await
			.expect_err("missing record");
		assert_eq!(missing.code, crate::domain::ErrorCode::NotFound);
	}

	struct ListHandler {
		scheme:  &'static str,
		entries: Vec<String>,
	}

	#[async_trait]
	impl InternalUrlHandler for ListHandler {
		fn scheme(&self) -> &str {
			self.scheme
		}

		async fn resolve(
			&self,
			url: &InternalUrl,
			_context: &InternalUrlContext,
			_cancel: CancelSignal,
		) -> Result<InternalResource> {
			Ok(InternalResource::text(&url.href, "resolved".to_string()))
		}

		async fn list(
			&self,
			_context: &InternalUrlContext,
			_cancel: &CancelSignal,
		) -> Result<Vec<String>> {
			Ok(self.entries.clone())
		}
	}

	#[tokio::test]
	async fn router_empty_host_dispatches_to_bounded_list() {
		let router = InternalUrlRouter::new();
		let entries = (0..150).map(|i| format!("custom://{i}")).collect();
		router
			.register(Arc::new(ListHandler { scheme: "custom", entries }))
			.expect("register");
		let (_tx, cancel) = cancel();
		let resource = router
			.resolve("custom://", &InternalUrlContext::default(), cancel)
			.await
			.expect("list");
		assert!(resource.is_directory);
		assert!(resource.content.contains("custom://0"));
		assert!(resource.content.contains("custom://99"));
		assert!(!resource.content.contains("custom://100"));
		assert!(resource.content.contains("... and 50 more"), "{}", resource.content);
	}

	#[tokio::test]
	async fn skill_and_artifact_empty_host_list_through_router() {
		let root = std::path::PathBuf::from("/skills");
		let skill = |name: &str| crate::skills::Skill {
			name:         name.to_string(),
			description:  String::new(),
			path:         root.join(name).join("SKILL.md"),
			hide:         false,
			contain_root: None,
			root:         root.clone(),
		};
		let snapshot =
			Arc::new(std::sync::RwLock::new(crate::skills::SkillSnapshot::from_entries(vec![
				skill("beta"),
				skill("alpha"),
			])));
		let router = InternalUrlRouter::new();
		router
			.mount_builtin(Arc::new(SkillUrlHandler::new(snapshot)) as Arc<dyn InternalUrlHandler>)
			.expect("mount skill");
		router
			.mount_builtin(Arc::new(ArtifactUrlHandler::new(Arc::new(UnavailableArtifactStore)))
				as Arc<dyn InternalUrlHandler>)
			.expect("mount artifact");
		let (_tx, cancel) = cancel();
		let context = InternalUrlContext::new("s1");

		let skills = router
			.resolve("skill://", &context, cancel.clone())
			.await
			.expect("skill list");
		assert!(skills.is_directory);
		assert!(skills.content.contains("skill://alpha"));
		assert!(skills.content.contains("skill://beta"));
		assert!(
			skills.content.find("skill://alpha").expect("alpha")
				< skills.content.find("skill://beta").expect("beta")
		);

		let artifacts = router
			.resolve("artifact://", &context, cancel)
			.await
			.expect("artifact list");
		assert!(artifacts.is_directory);
		assert_eq!(artifacts.content, "No entries.\n");
	}
}
