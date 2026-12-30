//! Skill metadata, prompt index rendering, and `skill://` resolution.
//!
//! Discovery is a host responsibility: the narrowed two-root scanner
//! (workspace ancestors `.omp/skills/**/SKILL.md` plus
//! `<configDir>/skills/**/SKILL.md`, no third-party cascade) lives in the
//! Android host and builds a [`SkillSnapshot`] per session. This module owns
//! the portable pieces cloned without the legacy closure: the minimal
//! frontmatter parser (`name`, `description`, `hide`/`disableModelInvocation`,
//! `enabled`), the capped (`<= 4 KiB`) name+description prompt index, and
//! lazy `skill://` reads whose host-side filesystem access (canonical
//! containment, `O_NOFOLLOW`, 256 KiB cap) lives behind the
//! [`SkillReader`] port, with fixed, host-path-free error strings.
//!
//! The donor anchors are `crates/aragent/src/skills.rs` (`split_frontmatter`,
//! `parse_skill`, `open_skill`) and OMP TS `skills.ts` hide semantics: hidden
//! skills stay out of the prompt listing but remain reachable through
//! `skill://`.

use std::{
	collections::BTreeSet,
	path::{Component, Path, PathBuf},
	sync::Arc,
};

use crate::{
	domain::{ApiError, ErrorCode, Result},
	ports::{SkillReader, UnavailableSkillReader},
};

/// Hard byte cap for the rendered skills index in one prompt.
pub const SKILL_INDEX_MAX_BYTES: usize = 4 * 1024;

/// Per-description byte cap inside the prompt index so one oversized
/// description cannot crowd out every other skill.
const MAX_INDEX_DESCRIPTION_BYTES: usize = 512;

/// Max SKILL.md bytes materialized by [`open_skill`] (security
/// review P2); larger files are rejected before reading.
const MAX_SKILL_CONTENT_BYTES: u64 = 256 * 1024;

/// One discovered skill (metadata only; the body is read lazily through
/// [`open_skill`] / [`SkillSnapshot::resolve_uri`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
	pub name:         String,
	pub description:  String,
	pub path:         PathBuf,
	/// Prompt-hidden skill: excluded from the index, reachable via `skill://`.
	pub hide:         bool,
	/// Optional canonical plugin/container root the read must stay inside.
	pub contain_root: Option<PathBuf>,
	/// Canonical skills root the skill was discovered under.
	pub root:         PathBuf,
}

impl Skill {
	/// Directory containing `SKILL.md`.
	#[must_use]
	pub fn base_dir(&self) -> PathBuf {
		self
			.path
			.parent()
			.map_or_else(|| self.path.clone(), Path::to_path_buf)
	}
}

/// Body text read on demand, frontmatter stripped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillContent {
	pub name: String,
	pub body: String,
}

fn default_skill_reader() -> Arc<dyn SkillReader> {
	Arc::new(UnavailableSkillReader)
}

/// Per-session skill snapshot. Never process-global: the host owns the
/// `Arc<RwLock<SkillSnapshot>>` and the engine receives the handle at session
/// open. The host's [`SkillReader`] travels with the snapshot so a refreshed
/// scan carries its paired reader; the default is [`UnavailableSkillReader`]
/// (zero filesystem access).
#[derive(Clone)]
pub struct SkillSnapshot {
	entries: Vec<Skill>,
	reader:  Arc<dyn SkillReader>,
}

impl std::fmt::Debug for SkillSnapshot {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("SkillSnapshot")
			.field("entries", &self.entries)
			.finish()
	}
}

impl Default for SkillSnapshot {
	fn default() -> Self {
		Self { entries: Vec::new(), reader: default_skill_reader() }
	}
}

impl SkillSnapshot {
	/// Build a snapshot from host-discovered entries in priority order:
	/// duplicate names keep the first entry, and the stored list is sorted by
	/// the stable prompt order (case-insensitive name, exact name, path).
	#[must_use]
	pub fn from_entries(entries: Vec<Skill>) -> Self {
		let mut seen: BTreeSet<String> = BTreeSet::new();
		let mut kept: Vec<Skill> = Vec::with_capacity(entries.len());
		for entry in entries {
			if seen.insert(entry.name.clone()) {
				kept.push(entry);
			}
		}
		kept.sort_by(|left, right| {
			compare_skill_order(&left.name, &left.path, &right.name, &right.path)
		});
		Self { entries: kept, reader: default_skill_reader() }
	}

	/// Attach the host-side skill body reader to this snapshot.
	#[must_use]
	pub fn with_reader(mut self, reader: Arc<dyn SkillReader>) -> Self {
		self.reader = reader;
		self
	}

	/// Body reader attached by the host (defaults to
	/// [`UnavailableSkillReader`]).
	#[must_use]
	pub fn reader(&self) -> Arc<dyn SkillReader> {
		Arc::clone(&self.reader)
	}

	#[must_use]
	pub fn entries(&self) -> &[Skill] {
		&self.entries
	}

	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.entries.is_empty()
	}

	/// Look a skill up by exact name (hidden skills included).
	#[must_use]
	pub fn find(&self, name: &str) -> Option<&Skill> {
		self.entries.iter().find(|entry| entry.name == name)
	}

	/// Render the model-facing index: visible skills only, name + description
	/// (single-line), total at most [`SKILL_INDEX_MAX_BYTES`] bytes.
	#[must_use]
	pub fn render_index(&self) -> String {
		self.render_index_with_cap(SKILL_INDEX_MAX_BYTES)
	}

	/// [`Self::render_index`] under an explicit byte cap
	/// (`context.skills_index_bytes` from the latched config).
	pub fn render_index_with_cap(&self, cap_bytes: usize) -> String {
		let cap_bytes = cap_bytes.max(512);
		let mut out = String::new();
		let mut omitted = false;
		for skill in &self.entries {
			if skill.hide {
				continue;
			}
			let line = skill_index_line(skill);
			if out.len() + line.len() > cap_bytes {
				omitted = true;
				continue;
			}
			out.push_str(&line);
		}
		if omitted {
			let marker = "- ... (more skills omitted)\n";
			while out.len() + marker.len() > cap_bytes {
				let Some(previous) = out[..out.len().saturating_sub(1)].rfind('\n') else {
					out.clear();
					break;
				};
				out.truncate(previous + 1);
			}
			if out.len() + marker.len() <= cap_bytes {
				out.push_str(marker);
			}
		}
		out.trim_end().to_string()
	}

	/// Resolve a `skill://<name>` (or bare `<name>`) URI against this
	/// snapshot, reading the body through `reader` with canonical containment.
	pub async fn resolve_uri(&self, uri: &str, reader: &dyn SkillReader) -> Result<SkillContent> {
		resolve_skill_uri(self, uri, reader).await
	}
}

fn skill_index_line(skill: &Skill) -> String {
	let slim = skill
		.description
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	let description = truncate_bytes(&slim, MAX_INDEX_DESCRIPTION_BYTES);
	if description.is_empty() {
		format!("- {}\n", skill.name)
	} else {
		format!("- {}: {}\n", skill.name, description)
	}
}

fn truncate_bytes(text: &str, max: usize) -> &str {
	if text.len() <= max {
		return text;
	}
	&text[..crate::args::floor_char_boundary(text, max)]
}

/// Stable skill ordering used for prompt lists and collision resolution:
/// case-insensitive name, then exact name, then path.
#[must_use]
pub fn compare_skill_order(
	left_name: &str,
	left_path: &Path,
	right_name: &str,
	right_path: &Path,
) -> std::cmp::Ordering {
	left_name
		.to_lowercase()
		.cmp(&right_name.to_lowercase())
		.then_with(|| left_name.cmp(right_name))
		.then_with(|| left_path.cmp(right_path))
}

/// Parsed frontmatter fields this slice consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSkill {
	pub name:        Option<String>,
	pub description: String,
	pub hide:        bool,
	pub enabled:     bool,
}

impl Default for ParsedSkill {
	fn default() -> Self {
		Self { name: None, description: String::new(), hide: false, enabled: true }
	}
}

/// Parse a `SKILL.md` document's frontmatter. A missing or unclosed `---`
/// block yields defaults (the whole file is body), matching donor
/// `split_frontmatter` tolerance.
#[must_use]
pub fn parse_skill_document(content: &str) -> ParsedSkill {
	let Some((frontmatter, _body)) = split_frontmatter(content) else {
		return ParsedSkill::default();
	};
	parse_frontmatter_fields(frontmatter)
}

fn parse_frontmatter_fields(frontmatter: &str) -> ParsedSkill {
	let mut parsed = ParsedSkill::default();
	let lines: Vec<&str> = frontmatter.lines().collect();
	let mut index = 0;
	while index < lines.len() {
		let line = lines[index];
		index += 1;
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			continue;
		}
		// Nested mappings/lists are outside the minimal field set.
		if line.starts_with([' ', '\t']) {
			continue;
		}
		let Some((raw_key, raw_value)) = line.split_once(':') else {
			continue;
		};
		let key = raw_key.trim();
		if key.is_empty()
			|| !key
				.bytes()
				.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
		{
			continue;
		}
		let raw_value = raw_value.trim();
		let value = if is_block_scalar(raw_value) {
			let folded = raw_value.starts_with('>');
			let mut collected: Vec<String> = Vec::new();
			while index < lines.len() {
				let next = lines[index];
				if next.trim().is_empty() {
					// Blank lines inside a block scalar are separators; stop
					// once the next non-blank line dedents.
					if let Some(following) = lines[index + 1..].iter().find(|l| !l.trim().is_empty()) {
						if !following.starts_with([' ', '\t']) {
							break;
						}
					}
					index += 1;
					continue;
				}
				if !next.starts_with([' ', '\t']) {
					break;
				}
				collected.push(next.trim().to_string());
				index += 1;
			}
			if folded {
				collected.join(" ")
			} else {
				collected.join("\n")
			}
		} else {
			unquote_scalar(raw_value).to_string()
		};
		match key {
			"name" => {
				let name = value.trim();
				if !name.is_empty() {
					parsed.name = Some(name.to_string());
				}
			},
			"description" => parsed.description = value.trim().to_string(),
			"hide" => {
				if parse_bool(&value) == Some(true) {
					parsed.hide = true;
				}
			},
			"disableModelInvocation" => {
				if parse_bool(&value) == Some(true) {
					parsed.hide = true;
				}
			},
			"enabled" => {
				if parse_bool(&value) == Some(false) {
					parsed.enabled = false;
				}
			},
			_ => {},
		}
	}
	parsed
}

fn is_block_scalar(value: &str) -> bool {
	matches!(value, "|" | "|-" | "|+" | ">" | ">-" | ">+")
}

fn unquote_scalar(value: &str) -> &str {
	let bytes = value.as_bytes();
	if bytes.len() >= 2 {
		let first = bytes[0];
		let last = bytes[bytes.len() - 1];
		if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
			return &value[1..value.len() - 1];
		}
	}
	value
}

fn parse_bool(value: &str) -> Option<bool> {
	match value.trim().to_ascii_lowercase().as_str() {
		"true" => Some(true),
		"false" => Some(false),
		_ => None,
	}
}

/// Split a `---` frontmatter block from the markdown body (donor behavior: a
/// missing or unclosed block is `None` and the whole file is body).
#[must_use]
pub fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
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

/// Read one skill's body on demand through the host [`SkillReader`] after
/// lexical containment against its discovery root and an optional
/// container root. The reader re-checks canonical containment and opens
/// the leaf without following symlinks; every failure is a fixed string:
/// host paths never reach engine-visible errors.
pub async fn open_skill(skill: &Skill, reader: &dyn SkillReader) -> Result<SkillContent> {
	if skill
		.path
		.components()
		.any(|component| matches!(component, Component::ParentDir))
		|| skill.path.file_name().and_then(|name| name.to_str()) != Some("SKILL.md")
	{
		return Err(ApiError::new(ErrorCode::InvalidRequest, "invalid skill path"));
	}
	if skill.root.as_os_str().is_empty() {
		return Err(ApiError::new(ErrorCode::InvalidRequest, "skill path escapes the skills root"));
	}
	if skill.path.parent().is_none() {
		return Err(ApiError::new(ErrorCode::InvalidRequest, "invalid skill path"));
	}
	if !skill.path.starts_with(&skill.root) {
		return Err(ApiError::new(ErrorCode::InvalidRequest, "skill path escapes the skills root"));
	}
	if let Some(contain_root) = &skill.contain_root
		&& (contain_root.as_os_str().is_empty() || !skill.path.starts_with(contain_root))
	{
		return Err(ApiError::new(ErrorCode::InvalidRequest, "skill path escapes its container"));
	}
	let bytes = reader
		.read_skill(&skill.path)
		.await
		.map_err(fixed_skill_read_error)?;
	if bytes.len() as u64 > MAX_SKILL_CONTENT_BYTES {
		return Err(ApiError::new(ErrorCode::InvalidRequest, "skill is too large"));
	}
	let content = String::from_utf8(bytes).map_err(|_| ApiError::internal("cannot read skill"))?;
	let body = match split_frontmatter(&content) {
		Some((_, body)) => body.trim(),
		None => content.trim(),
	};
	Ok(SkillContent { name: skill.name.clone(), body: body.to_string() })
}

/// Map host-reader errors onto fixed, host-path-free engine errors.
fn fixed_skill_read_error(error: ApiError) -> ApiError {
	match error.code {
		ErrorCode::NotFound => ApiError::new(ErrorCode::NotFound, "skill not found"),
		// Trait contract: InvalidRequest messages are fixed strings
		// ("skill is too large", containment escape, non-file) with no host path.
		ErrorCode::InvalidRequest => error,
		_ => ApiError::internal("cannot read skill"),
	}
}

/// Resolve `skill://<name>` (or a bare name) against `snapshot`. Unknown or
/// malformed names report a fixed `skill not found`.
pub async fn resolve_skill_uri(
	snapshot: &SkillSnapshot,
	uri: &str,
	reader: &dyn SkillReader,
) -> Result<SkillContent> {
	let raw = uri.trim();
	let name = raw.strip_prefix("skill://").unwrap_or(raw);
	if name.is_empty() || name.contains('/') || name.contains('\\') {
		return Err(ApiError::new(ErrorCode::NotFound, "skill not found"));
	}
	let skill = snapshot
		.find(name)
		.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "skill not found"))?;
	open_skill(skill, reader).await
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;

	use async_trait::async_trait;

	use super::*;

	struct MapSkillReader(Vec<(PathBuf, Vec<u8>)>);

	#[async_trait]
	impl SkillReader for MapSkillReader {
		async fn read_skill(&self, path: &Path) -> Result<Vec<u8>> {
			self
				.0
				.iter()
				.find(|(candidate, _)| candidate == path)
				.map(|(_, bytes)| bytes.clone())
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "skill not found"))
		}
	}

	struct InternalErrorReader;

	#[async_trait]
	impl SkillReader for InternalErrorReader {
		async fn read_skill(&self, _path: &Path) -> Result<Vec<u8>> {
			Err(ApiError::internal("cannot open /host/private/SKILL.md"))
		}
	}

	fn skill(name: &str, description: &str, hide: bool) -> Skill {
		Skill {
			name: name.to_string(),
			description: description.to_string(),
			path: PathBuf::from(format!("/tmp/{name}/SKILL.md")),
			hide,
			contain_root: None,
			root: PathBuf::from("/tmp"),
		}
	}

	#[test]
	fn parse_skill_document_matrix() {
		let full = "---\nname: deploy\ndescription: Deploy the app safely\nhide: true\n---\nbody\n";
		let parsed = parse_skill_document(full);
		assert_eq!(parsed.name.as_deref(), Some("deploy"));
		assert_eq!(parsed.description, "Deploy the app safely");
		assert!(parsed.hide);
		assert!(parsed.enabled);

		let disable = "---\nname: hidden\ndescription: x\ndisableModelInvocation: true\n---\n";
		assert!(parse_skill_document(disable).hide);

		let disabled = "---\nname: off\ndescription: x\nenabled: false\n---\n";
		let parsed = parse_skill_document(disabled);
		assert!(!parsed.enabled);
		assert!(!parsed.hide);

		let no_frontmatter = "# Just body\n";
		let parsed = parse_skill_document(no_frontmatter);
		assert_eq!(parsed.name, None);
		assert_eq!(parsed.description, "");
		assert!(!parsed.hide);
		assert!(parsed.enabled);

		let unclosed = "---\nname: broken\nno end marker\n";
		assert_eq!(parse_skill_document(unclosed), ParsedSkill::default());

		let crlf = "---\r\nname: win\r\ndescription: \"quoted value\"\r\n---\r\nbody\r\n";
		let parsed = parse_skill_document(crlf);
		assert_eq!(parsed.name.as_deref(), Some("win"));
		assert_eq!(parsed.description, "quoted value");

		let single = "---\nname: 'single'\ndescription: 'it''s fine'\n---\n";
		let parsed = parse_skill_document(single);
		assert_eq!(parsed.name.as_deref(), Some("single"));
		assert_eq!(parsed.description, "it''s fine");

		let folded = "---\nname: fold\ndescription: >\n  line one\n  line two\nother: y\n---\n";
		let parsed = parse_skill_document(folded);
		assert_eq!(parsed.name.as_deref(), Some("fold"));
		assert_eq!(parsed.description, "line one line two");

		let literal = "---\nname: lit\ndescription: |-\n  first\n  second\n---\n";
		assert_eq!(parse_skill_document(literal).description, "first\nsecond");

		let comments = "---\n# comment\nname: clean\ndescription: kept\nunknown: ignored\n---\n";
		let parsed = parse_skill_document(comments);
		assert_eq!(parsed.name.as_deref(), Some("clean"));
		assert_eq!(parsed.description, "kept");

		let empty_name = "---\nname: \"\"\ndescription: desc\n---\n";
		assert_eq!(parse_skill_document(empty_name).name, None);
	}

	#[test]
	fn index_excludes_hidden_is_sorted_and_capped() {
		let snapshot = SkillSnapshot::from_entries(vec![
			skill("zebra", "last", false),
			skill("hidden", "secret", true),
			skill("alpha", "first", false),
		]);
		let index = snapshot.render_index();
		assert!(index.contains("- alpha: first"));
		assert!(index.contains("- zebra: last"));
		assert!(!index.contains("hidden"), "hidden skill stays out of the index: {index}");
		assert!(index.find("alpha").expect("alpha") < index.find("zebra").expect("zebra"));

		let many: Vec<Skill> = (0..200)
			.map(|index| skill(&format!("skill-{index:03}"), &"d".repeat(200), false))
			.collect();
		let capped = SkillSnapshot::from_entries(many).render_index();
		assert!(capped.len() <= SKILL_INDEX_MAX_BYTES, "cap exceeded: {} bytes", capped.len());
		assert!(!capped.is_empty());
		assert!(capped.contains("more skills omitted"));
		// UTF-8 boundary safety with multi-byte content.
		let unicode: Vec<Skill> = (0..100)
			.map(|index| skill(&format!("s-{index:03}"), &"я".repeat(200), false))
			.collect();
		let capped = SkillSnapshot::from_entries(unicode).render_index();
		assert!(capped.len() <= SKILL_INDEX_MAX_BYTES);
		assert!(std::str::from_utf8(capped.as_bytes()).is_ok());
	}

	#[tokio::test]
	async fn resolve_uri_strips_frontmatter_and_never_leaks_paths() {
		let root = PathBuf::from("/host/private/skills");
		let skill_path = root.join("deploy").join("SKILL.md");
		let reader = MapSkillReader(vec![(
			skill_path.clone(),
			"---\nname: deploy\ndescription: Deploy\nhide: true\n---\n\nRun the deploy steps.\n"
				.as_bytes()
				.to_vec(),
		)]);
		let snapshot = SkillSnapshot::from_entries(vec![Skill {
			name:         "deploy".to_string(),
			description:  "Deploy".to_string(),
			path:         skill_path.clone(),
			hide:         true,
			contain_root: Some(root.clone()),
			root:         root.clone(),
		}]);
		let content = snapshot
			.resolve_uri("skill://deploy", &reader)
			.await
			.expect("resolve");
		assert_eq!(content.name, "deploy");
		assert_eq!(content.body, "Run the deploy steps.");
		assert!(!content.body.contains("---"));
		assert!(snapshot.resolve_uri("deploy", &reader).await.is_ok());

		let missing = snapshot
			.resolve_uri("skill://missing", &reader)
			.await
			.expect_err("missing");
		assert_eq!(missing.message, "skill not found");
		assert!(!missing.message.contains("/host/private"));

		// A skill entry whose path escapes the stored root fails closed with a
		// fixed message (no host path in the error).
		let outside = Skill {
			name:         "outside".to_string(),
			description:  String::new(),
			path:         skill_path.clone(),
			hide:         false,
			contain_root: Some(root.join("elsewhere")),
			root:         root.clone(),
		};
		let error = open_skill(&outside, &reader)
			.await
			.expect_err("container escape");
		assert_eq!(error.message, "skill path escapes its container");
		assert!(!error.message.contains("/host/private"));
		let escaped = Skill { root: PathBuf::from("/nonexistent-root"), ..outside.clone() };
		let error = open_skill(&escaped, &reader)
			.await
			.expect_err("root escape");
		assert_eq!(error.message, "skill path escapes the skills root");
		assert!(!error.message.contains("/host/private"));

		// A snapshot entry the host reader cannot supply stays a fixed error.
		let ghost = Skill {
			name:         "ghost".to_string(),
			description:  String::new(),
			path:         root.join("ghost").join("SKILL.md"),
			hide:         false,
			contain_root: None,
			root:         root.clone(),
		};
		let error = open_skill(&ghost, &reader).await.expect_err("missing file");
		assert_eq!(error.message, "skill not found");

		let invalid = Skill { path: root.join("..").join("evil").join("SKILL.md"), ..ghost.clone() };
		let error = open_skill(&invalid, &reader)
			.await
			.expect_err("invalid path");
		assert_eq!(error.message, "invalid skill path");

		let huge = Skill {
			name: "huge".to_string(),
			path: root.join("huge").join("SKILL.md"),
			..ghost.clone()
		};
		let huge_reader = MapSkillReader(vec![(huge.path.clone(), vec![
			b'x';
			MAX_SKILL_CONTENT_BYTES
				as usize + 1
		])]);
		let error = open_skill(&huge, &huge_reader)
			.await
			.expect_err("too large");
		assert_eq!(error.message, "skill is too large");

		let binary =
			Skill { name: "binary".to_string(), path: root.join("binary").join("SKILL.md"), ..ghost };
		let binary_reader = MapSkillReader(vec![(binary.path.clone(), vec![0xff])]);
		let error = open_skill(&binary, &binary_reader)
			.await
			.expect_err("bad utf8");
		assert_eq!(error.message, "cannot read skill");

		// Host reader failures are scrubbed to a fixed message.
		let error = open_skill(&outside, &InternalErrorReader)
			.await
			.expect_err("reader failure");
		assert_eq!(error.message, "skill path escapes its container");
		let readable = Skill { contain_root: None, ..outside };
		let error = open_skill(&readable, &InternalErrorReader)
			.await
			.expect_err("reader failure");
		assert_eq!(error.message, "cannot read skill");
		assert!(!error.message.contains("/host/private"));
	}
}
