//! Metadata-first skill catalog (D52).
//!
//! A skill is a directory containing `SKILL.md`: YAML frontmatter (`name`,
//! `description`, optional `hide`/`disableModelInvocation`, `enabled`) plus a
//! Markdown body. Discovery parses the frontmatter only; the body is re-read
//! lazily by [`SkillCatalog::open`] when the skill is explicitly invoked, so a
//! large catalog costs metadata, not full text.
//!
//! Roots are supplied by the caller in precedence order (highest first), e.g.
//! project, user, builtin. This mirrors `crates/omp-cli/src/skills.rs`
//! (`provider_scans`), which owns the provider/layout conventions; the catalog
//! deliberately does not re-implement them. A duplicate name therefore resolves
//! by that configured order, matching the existing first-wins convention, but
//! every shadowed duplicate is recorded in [`SkillCatalog::collisions`] instead
//! of disappearing. A strict caller can reject a catalog whose collision list is
//! non-empty.
//!
//! Safety invariants:
//! - names must be a bounded ASCII allowlist, so `/`, `\`, `..`, absolute paths
//!   and control characters are rejected before lookup;
//! - every resolved `SKILL.md` must canonically stay inside its skill directory
//!   (which itself must canonically stay inside the declared root), so a symlink
//!   cannot redirect a read outside the catalog;
//! - discovery and loading only read files: no process, shell or script is
//!   started, and no permission/trust is granted by loading a skill.

use std::{
	collections::{BTreeMap, HashSet},
	error::Error,
	fmt, fs, io,
	path::{Path, PathBuf},
};

/// File name every skill directory must contain.
pub const SKILL_FILE_NAME: &str = "SKILL.md";

/// Bound matching the managed-skill name cap.
const MAX_SKILL_NAME_LEN: usize = 64;

/// One catalog root plus the provenance label rendered with its skills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRoot {
	pub dir:    PathBuf,
	/// e.g. `native:project`, `claude:user`, `builtin`.
	pub source: String,
}

/// Metadata for one discovered skill. Never contains the Markdown body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMeta {
	pub name:        String,
	pub description: String,
	/// Provenance label copied from the owning [`SkillRoot`].
	pub source:      String,
	/// Canonical `SKILL.md` path.
	pub path:        PathBuf,
	/// Canonical skill directory (`SKILL.md`'s parent).
	pub base_dir:    PathBuf,
	/// Canonical root the skill was discovered under.
	pub root:        PathBuf,
	/// `hide` / `disableModelInvocation`: openable, absent from the listing.
	pub hidden:      bool,
}

/// A duplicate name shadowed by a higher-precedence root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCollision {
	pub name:           String,
	pub kept_source:    String,
	pub kept_path:      PathBuf,
	pub skipped_source: String,
	pub skipped_path:   PathBuf,
}

/// Non-fatal discovery problem (unreadable root/entry, invalid metadata,
/// escaping symlink). The catalog keeps going; the entry is skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillWarning {
	pub path:    PathBuf,
	pub message: String,
}

/// Metadata-only catalog produced by [`SkillCatalog::discover`].
#[derive(Debug, Clone, Default)]
pub struct SkillCatalog {
	skills:     Vec<SkillMeta>,
	collisions: Vec<SkillCollision>,
	warnings:   Vec<SkillWarning>,
}

/// Body returned by [`SkillCatalog::open`], with frontmatter stripped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillContent {
	pub name: String,
	pub path: PathBuf,
	pub body: String,
}

/// Why a skill could not be opened.
#[derive(Debug)]
pub enum CatalogError {
	InvalidName(String),
	NotFound(String),
	/// The file now resolves outside its skill directory or catalog root.
	OutsideRoot(PathBuf),
	Io {
		path:   PathBuf,
		source: io::Error,
	},
}

impl fmt::Display for CatalogError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::InvalidName(name) => write!(formatter, "invalid skill name {name:?}"),
			Self::NotFound(name) => write!(formatter, "unknown skill {name:?}"),
			Self::OutsideRoot(path) => {
				write!(formatter, "skill path escapes the catalog root: {}", path.display())
			},
			Self::Io { path, source } => write!(formatter, "cannot read {}: {source}", path.display()),
		}
	}
}

impl Error for CatalogError {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::Io { source, .. } => Some(source),
			Self::InvalidName(_) | Self::NotFound(_) | Self::OutsideRoot(_) => None,
		}
	}
}

impl SkillCatalog {
	/// Scan `roots` in precedence order (highest first).
	///
	/// Missing roots are skipped; unreadable entries and invalid skills are
	/// reported through [`Self::warnings`] instead of aborting the scan.
	#[must_use]
	pub fn discover(roots: &[SkillRoot]) -> Self {
		let mut catalog = Self::default();
		let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
		let mut seen_paths: HashSet<PathBuf> = HashSet::new();

		for root in roots {
			let canonical_root = match fs::canonicalize(&root.dir) {
				Ok(path) => path,
				Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
				Err(error) => {
					catalog.warn(&root.dir, format!("cannot resolve skills root: {error}"));
					continue;
				},
			};
			let entries = match fs::read_dir(&canonical_root) {
				Ok(entries) => entries,
				Err(error) => {
					catalog.warn(&canonical_root, format!("cannot read skills root: {error}"));
					continue;
				},
			};
			for entry in entries {
				let entry = match entry {
					Ok(entry) => entry,
					Err(error) => {
						catalog.warn(&canonical_root, format!("cannot read skills entry: {error}"));
						continue;
					},
				};
				match load_entry(root, &canonical_root, &entry) {
					Ok(Some(meta)) => {
						if seen_paths.contains(&meta.path) {
							// The same file is reachable from two roots; it is one skill.
							continue;
						}
						if let Some(&index) = by_name.get(&meta.name) {
							let kept = &catalog.skills[index];
							catalog.collisions.push(SkillCollision {
								name: meta.name.clone(),
								kept_source: kept.source.clone(),
								kept_path: kept.path.clone(),
								skipped_source: meta.source.clone(),
								skipped_path: meta.path.clone(),
							});
							continue;
						}
						seen_paths.insert(meta.path.clone());
						by_name.insert(meta.name.clone(), catalog.skills.len());
						catalog.skills.push(meta);
					},
					Ok(None) => {},
					Err(warning) => catalog.warnings.push(warning),
				}
			}
		}

		catalog.skills.sort_by(|left, right| {
			left
				.name
				.to_lowercase()
				.cmp(&right.name.to_lowercase())
				.then_with(|| left.name.cmp(&right.name))
				.then_with(|| left.path.cmp(&right.path))
		});
		catalog.collisions.sort_by(|left, right| {
			left
				.name
				.cmp(&right.name)
				.then_with(|| left.skipped_path.cmp(&right.skipped_path))
		});
		catalog
	}

	/// Every discovered skill, hidden ones included, sorted by name.
	#[must_use]
	pub fn skills(&self) -> &[SkillMeta] {
		&self.skills
	}

	/// Skills eligible for the model-facing metadata listing.
	pub fn prompt_skills(&self) -> impl Iterator<Item = &SkillMeta> {
		self.skills.iter().filter(|meta| !meta.hidden)
	}

	/// Metadata-only listing: name, description and source, never the body.
	#[must_use]
	pub fn listing(&self) -> String {
		self
			.prompt_skills()
			.map(|meta| format!("- {}: {} (source: {})", meta.name, meta.description, meta.source))
			.collect::<Vec<_>>()
			.join("\n")
	}

	#[must_use]
	pub fn find(&self, name: &str) -> Option<&SkillMeta> {
		self.skills.iter().find(|meta| meta.name == name)
	}

	#[must_use]
	pub fn collisions(&self) -> &[SkillCollision] {
		&self.collisions
	}

	#[must_use]
	pub fn warnings(&self) -> &[SkillWarning] {
		&self.warnings
	}

	/// Lazy full-text load for an explicit (manual or autoload) invocation.
	///
	/// Re-reads the file so edits after discovery are honoured, re-validates the
	/// name, and re-checks canonical containment because the path may have been
	/// replaced by a symlink since discovery. The returned body has its
	/// frontmatter stripped.
	///
	/// # Errors
	/// [`CatalogError::InvalidName`] for a name outside the allowlist,
	/// [`CatalogError::NotFound`] for an unknown skill, and
	/// [`CatalogError::OutsideRoot`] when the file no longer resolves inside its
	/// skill directory. Read failures surface as [`CatalogError::Io`].
	pub fn open(&self, name: &str) -> Result<SkillContent, CatalogError> {
		if !is_valid_skill_name(name) {
			return Err(CatalogError::InvalidName(name.to_string()));
		}
		let meta = self
			.find(name)
			.ok_or_else(|| CatalogError::NotFound(name.to_string()))?;
		let canonical = fs::canonicalize(&meta.path)
			.map_err(|source| CatalogError::Io { path: meta.path.clone(), source })?;
		if !canonical.starts_with(&meta.base_dir) || !canonical.starts_with(&meta.root) {
			return Err(CatalogError::OutsideRoot(canonical));
		}
		if !canonical.is_file() {
			return Err(CatalogError::OutsideRoot(canonical));
		}
		let content = fs::read_to_string(&canonical)
			.map_err(|source| CatalogError::Io { path: canonical.clone(), source })?;
		let body = split_frontmatter(&content)
			.map_or(content.as_str(), |(_, body)| body)
			.trim();
		Ok(SkillContent { name: meta.name.clone(), path: canonical, body: body.to_string() })
	}

	fn warn(&mut self, path: &Path, message: String) {
		self
			.warnings
			.push(SkillWarning { path: path.to_path_buf(), message });
	}
}

/// Resolve one root entry into metadata without keeping its body.
///
/// `Ok(None)` is an ordinary skip (dotfile, non-directory, no `SKILL.md`,
/// `enabled: false`); `Err` is a reportable problem.
fn load_entry(
	root: &SkillRoot,
	canonical_root: &Path,
	entry: &fs::DirEntry,
) -> Result<Option<SkillMeta>, SkillWarning> {
	let dir_name = entry.file_name().to_string_lossy().into_owned();
	if dir_name.starts_with('.') {
		return Ok(None);
	}
	let skill_dir = entry.path();
	let canonical_dir = fs::canonicalize(&skill_dir).map_err(|error| SkillWarning {
		path: skill_dir.clone(),
		message: format!("cannot resolve skill directory: {error}"),
	})?;
	if !canonical_dir.starts_with(canonical_root) {
		return Err(SkillWarning {
			path: skill_dir,
			message: "skill directory resolves outside the skills root".into(),
		});
	}
	if !canonical_dir.is_dir() {
		return Ok(None);
	}
	let skill_path = canonical_dir.join(SKILL_FILE_NAME);
	let canonical_file = match fs::canonicalize(&skill_path) {
		Ok(path) => path,
		Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
		Err(error) => {
			return Err(SkillWarning {
				path: skill_path,
				message: format!("cannot resolve {SKILL_FILE_NAME}: {error}"),
			});
		},
	};
	if !canonical_file.starts_with(&canonical_dir) {
		return Err(SkillWarning {
			path: skill_path,
			message: format!("{SKILL_FILE_NAME} resolves outside the skill directory"),
		});
	}
	if !canonical_file.is_file() {
		return Ok(None);
	}
	let content = fs::read_to_string(&canonical_file).map_err(|error| SkillWarning {
		path: canonical_file.clone(),
		message: format!("cannot read {SKILL_FILE_NAME}: {error}"),
	})?;
	let frontmatter = parse_frontmatter(&content);
	if !frontmatter.enabled {
		return Ok(None);
	}
	let name = frontmatter
		.name
		.as_deref()
		.map(str::trim)
		.filter(|name| !name.is_empty())
		.unwrap_or(dir_name.as_str());
	if !is_valid_skill_name(name) {
		return Err(SkillWarning {
			path: canonical_file,
			message: format!("invalid skill name {name:?}"),
		});
	}
	Ok(Some(SkillMeta {
		name: name.to_string(),
		description: sanitize_description(&frontmatter.description),
		source: root.source.clone(),
		path: canonical_file,
		base_dir: canonical_dir,
		root: canonical_root.to_path_buf(),
		hidden: frontmatter.hidden,
	}))
}

/// Name allowlist: 1..=64 ASCII alphanumerics, `.`, `_`, `-`, starting with an
/// alphanumeric. Rejects separators, `..`, absolute paths and control chars.
#[must_use]
pub fn is_valid_skill_name(name: &str) -> bool {
	if name.is_empty() || name.len() > MAX_SKILL_NAME_LEN {
		return false;
	}
	let mut bytes = name.bytes();
	let Some(first) = bytes.next() else {
		return false;
	};
	if !first.is_ascii_alphanumeric() {
		return false;
	}
	bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
		&& !name.contains("..")
}

/// Frontmatter fields this catalog consumes.
struct Frontmatter {
	name:        Option<String>,
	description: String,
	hidden:      bool,
	enabled:     bool,
}

fn parse_frontmatter(content: &str) -> Frontmatter {
	let Some((metadata, _)) = split_frontmatter(content) else {
		return Frontmatter { name: None, description: String::new(), hidden: false, enabled: true };
	};
	let mut parsed =
		Frontmatter { name: None, description: String::new(), hidden: false, enabled: true };
	for (key, value) in frontmatter_fields(metadata) {
		match key.as_str() {
			"name" => parsed.name = Some(value),
			"description" => parsed.description = value,
			"hide" | "disableModelInvocation" if value.eq_ignore_ascii_case("true") => {
				parsed.hidden = true;
			},
			"enabled" if value.eq_ignore_ascii_case("false") => parsed.enabled = false,
			_ => {},
		}
	}
	parsed
}

/// Minimal YAML reader for the flat frontmatter fields above: `key: value`,
/// quoted scalars, and `|`/`>` block scalars. Nested maps/lists are ignored.
fn frontmatter_fields(metadata: &str) -> Vec<(String, String)> {
	let mut fields = Vec::new();
	let mut lines = metadata.lines().peekable();
	while let Some(line) = lines.next() {
		let trimmed = line.trim_start();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			continue;
		}
		let Some((key, rest)) = line.split_once(':') else {
			continue;
		};
		let key = key.trim();
		if key.is_empty() {
			continue;
		}
		let value = rest.trim();
		match block_scalar_style(value) {
			Some(folded) => {
				let base_indent = indent_width(line);
				let mut collected: Vec<String> = Vec::new();
				while let Some(next) = lines.peek() {
					if next.trim().is_empty() {
						collected.push(String::new());
						lines.next();
						continue;
					}
					if indent_width(next) <= base_indent {
						break;
					}
					collected.push(next.trim().to_string());
					lines.next();
				}
				while collected.last().is_some_and(String::is_empty) {
					collected.pop();
				}
				let joined = if folded {
					collected.join(" ")
				} else {
					collected.join("\n")
				};
				fields.push((key.to_string(), joined.trim().to_string()));
			},
			None => fields.push((key.to_string(), unquote(value))),
		}
	}
	fields
}

/// `Some(true)` for a folded `>`, `Some(false)` for a literal `|`.
fn block_scalar_style(value: &str) -> Option<bool> {
	let indicator = value.chars().next()?;
	if indicator != '>' && indicator != '|' {
		return None;
	}
	let rest = &value[1..];
	if rest
		.chars()
		.all(|ch| ch == '+' || ch == '-' || ch.is_ascii_digit() || ch == ' ')
	{
		Some(indicator == '>')
	} else {
		None
	}
}

fn indent_width(line: &str) -> usize {
	line
		.chars()
		.take_while(|ch| *ch == ' ' || *ch == '\t')
		.count()
}

fn unquote(value: &str) -> String {
	let bytes = value.as_bytes();
	if bytes.len() >= 2
		&& (bytes[0] == b'"' || bytes[0] == b'\'')
		&& bytes[bytes.len() - 1] == bytes[0]
	{
		value[1..value.len() - 1].to_string()
	} else {
		value.to_string()
	}
}

/// Strip a leading `---` YAML block. A file without frontmatter is all body.
fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
	let rest = content
		.strip_prefix("---\n")
		.or_else(|| content.strip_prefix("---\r\n"))?;
	let mut offset = 0;
	for line in rest.split_inclusive('\n') {
		if line.trim_end() == "---" {
			return Some((&rest[..offset], &rest[offset + line.len()..]));
		}
		offset += line.len();
	}
	None
}

/// Strip control characters and prompt-tag/fence delimiters, then collapse to
/// one line. Descriptions render into the system prompt, so this mirrors the
/// managed-skill sanitizer.
fn sanitize_description(raw: &str) -> String {
	let mut out = String::with_capacity(raw.len());
	for ch in raw.chars() {
		if matches!(ch, '<' | '>' | '`') {
			continue;
		}
		out.push(if ch.is_control() { ' ' } else { ch });
	}
	out.split_whitespace().collect::<Vec<_>>().join(" ")
}
