//! Host-side skills scanner and `skill://` resolution point.
//!
//! Contracted discovery is narrowed to two roots (no third-party cascade, no
//! managed-skills auto-inheritance): every ancestor of the workspace root
//! contributing `<ancestor>/.omp/skills/**/SKILL.md` (closest first), then
//! `<configDir>/skills/**/SKILL.md`. The scanner runs on the host and builds
//! an engine [`SkillSnapshot`] carrying a [`FileSkillReader`]; the engine
//! receives the snapshot (never scans), and [`resolve_skill_uri`] enforces
//! containment with fixed, host-path-free errors.
//!
//! No `InternalUrlRouter` exists in this tree yet (the `xd://` write device
//! is the only URL dispatch), so this module exposes [`resolve`] as the
//! registration point for the future router.

use std::{
	collections::HashSet,
	fs,
	io::Read,
	path::{Component, Path, PathBuf},
	sync::Arc,
};

use aragent_engine::{
	ApiError, ErrorCode, Result, Skill, SkillContent, SkillReader, SkillSnapshot,
	parse_skill_document, resolve_skill_uri,
};
use async_trait::async_trait;

use crate::paths::{AbsPath, ContainedRoot};

/// Max SKILL.md bytes materialized during the startup scan and lazily on
/// `skill://` reads. Frontmatter lives at the head; anything larger is not a
/// skill file this host will index or serve.
const MAX_SKILL_BYTES: u64 = 256 * 1024;

/// Host [`SkillReader`] for `skill://` bodies: reads one `SKILL.md` under the
/// skill roots discovered by [`scan_skills`] with canonical + lexical
/// containment, `O_NOFOLLOW` leaf opens, and a 256 KiB cap (plus one byte
/// probe) on a blocking worker thread.
#[derive(Debug, Clone)]
pub struct FileSkillReader {
	roots: Arc<[PathBuf]>,
}

impl FileSkillReader {
	/// Build a reader contained to `roots` (the canonical skill directories
	/// discovered by the scanner). Each existing root is canonicalized once;
	/// missing roots are skipped because no entries can reference them.
	#[must_use]
	pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Self {
		let mut canonical_roots: Vec<PathBuf> = Vec::new();
		for root in roots {
			if let Ok(canonical) = fs::canonicalize(&root)
				&& !canonical_roots.contains(&canonical)
			{
				canonical_roots.push(canonical);
			}
		}
		Self { roots: canonical_roots.into() }
	}

	fn read_sync(&self, path: &Path) -> Result<Vec<u8>> {
		if !path.is_absolute()
			|| path.file_name().and_then(|name| name.to_str()) != Some("SKILL.md")
			|| path
				.components()
				.any(|component| matches!(component, Component::ParentDir))
		{
			return Err(ApiError::invalid_request("invalid skill path"));
		}
		if !self.roots.iter().any(|root| path.starts_with(root)) {
			return Err(ApiError::invalid_request("skill path escapes the skills root"));
		}
		let canonical = fs::canonicalize(path).map_err(|error| match error.kind() {
			std::io::ErrorKind::NotFound => ApiError::new(ErrorCode::NotFound, "skill not found"),
			_ => ApiError::internal("cannot read skill"),
		})?;
		if !self.roots.iter().any(|root| canonical.starts_with(root)) {
			return Err(ApiError::invalid_request("skill path escapes the skills root"));
		}
		let file = open_skill_file(path).map_err(|error| match error.kind() {
			std::io::ErrorKind::NotFound => ApiError::new(ErrorCode::NotFound, "skill not found"),
			_ => ApiError::internal("cannot read skill"),
		})?;
		let metadata = file
			.metadata()
			.map_err(|_| ApiError::internal("cannot read skill"))?;
		if !metadata.file_type().is_file() {
			return Err(ApiError::invalid_request("skill is not a file"));
		}
		if metadata.len() > MAX_SKILL_BYTES {
			return Err(ApiError::invalid_request("skill is too large"));
		}
		let mut bytes = Vec::new();
		let mut limited = file.take(MAX_SKILL_BYTES + 1);
		limited
			.read_to_end(&mut bytes)
			.map_err(|_| ApiError::internal("cannot read skill"))?;
		if bytes.len() as u64 > MAX_SKILL_BYTES {
			return Err(ApiError::invalid_request("skill is too large"));
		}
		Ok(bytes)
	}
}

#[cfg(unix)]
fn open_skill_file(path: &Path) -> std::io::Result<fs::File> {
	use std::os::unix::fs::OpenOptionsExt;

	fs::OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
		.open(path)
}

#[cfg(not(unix))]
fn open_skill_file(_path: &Path) -> std::io::Result<fs::File> {
	Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "skill reads require unix"))
}

#[async_trait]
impl SkillReader for FileSkillReader {
	async fn read_skill(&self, path: &Path) -> Result<Vec<u8>> {
		let reader = self.clone();
		let path = path.to_path_buf();
		tokio::task::spawn_blocking(move || reader.read_sync(&path))
			.await
			.map_err(|_| ApiError::internal("cannot read skill"))?
	}
}

/// Scan the two contracted skill roots for `workspace_root` and an optional
/// host config dir. Missing directories are skipped silently. The returned
/// snapshot carries a [`FileSkillReader`] contained to the scanned skill
/// directories.
#[must_use]
pub fn scan_skills(workspace_root: &Path, config_dir: Option<&Path>) -> SkillSnapshot {
	let mut entries: Vec<Skill> = Vec::new();
	let mut roots: Vec<PathBuf> = Vec::new();
	if let Ok(workspace) = fs::canonicalize(workspace_root) {
		let mut current = Some(workspace.as_path());
		while let Some(dir) = current {
			if let Some(root) = scan_root(&dir.join(".omp").join("skills"), &mut entries) {
				roots.push(root);
			}
			current = dir.parent();
		}
	}
	if let Some(config_dir) = config_dir
		&& let Ok(config) = fs::canonicalize(config_dir)
	{
		if let Some(root) = scan_root(&config.join("skills"), &mut entries) {
			roots.push(root);
		}
	}
	SkillSnapshot::from_entries(entries).with_reader(Arc::new(FileSkillReader::new(roots)))
}

/// Resolve one `skill://<name>` (or bare name) URI against a snapshot using
/// the [`FileSkillReader`] attached by [`scan_skills`]. Canonical containment
/// and fixed error strings live in [`aragent_engine::resolve_skill_uri`]; this
/// wrapper is the single registration point for a future internal-URL router.
pub async fn resolve(snapshot: &SkillSnapshot, uri: &str) -> Result<SkillContent> {
	let reader = snapshot.reader();
	resolve_skill_uri(snapshot, uri, reader.as_ref()).await
}

fn scan_root(root: &Path, out: &mut Vec<Skill>) -> Option<PathBuf> {
	let Ok(contained) = ContainedRoot::new(root) else {
		return None;
	};
	let canonical_root = contained.root().to_path_buf();
	// Iterative walk; relative paths are re-resolved through ContainedRoot so
	// a symlink swapped under the root fails closed instead of escaping.
	let mut pending: Vec<String> = vec![String::new()];
	let mut visited: HashSet<PathBuf> = HashSet::new();
	visited.insert(canonical_root.clone());
	while let Some(relative_dir) = pending.pop() {
		let dir = if relative_dir.is_empty() {
			canonical_root.clone()
		} else {
			canonical_root.join(&relative_dir)
		};
		let Ok(read_dir) = fs::read_dir(&dir) else {
			continue;
		};
		let mut children: Vec<PathBuf> = read_dir
			.filter_map(|entry| entry.ok().map(|entry| entry.path()))
			.collect();
		children.sort();
		// Reverse so the stack pops children in sorted order.
		for child in children.into_iter().rev() {
			let Some(file_name) = child.file_name().and_then(|name| name.to_str()) else {
				continue;
			};
			if file_name.starts_with('.') {
				continue;
			}
			let relative = if relative_dir.is_empty() {
				PathBuf::from(file_name)
			} else {
				Path::new(&relative_dir).join(file_name)
			};
			let relative_text = relative.to_string_lossy();
			// symlink_metadata BEFORE resolving: canonicalize follows
			// links, so metadata on the resolved path never reports
			// is_symlink(). Drop links before any dereference — a link
			// cycle (`loop -> .`) would otherwise branch the walk.
			let Ok(link_meta) = fs::symlink_metadata(&child) else {
				continue;
			};
			if link_meta.file_type().is_symlink() {
				continue;
			}
			let Ok(canonical) = contained.resolve_existing(relative_text.as_ref(), AbsPath::Reject)
			else {
				continue;
			};
			let Ok(metadata) = fs::symlink_metadata(&canonical) else {
				continue;
			};
			let file_type = metadata.file_type();
			if file_type.is_symlink() {
				continue;
			}
			if file_type.is_dir() {
				// Canonical-dir set: belt to the symlink brace against
				// cycles/hardlinked trees.
				if visited.insert(canonical.clone()) {
					pending.push(relative_text.into_owned());
				}
				continue;
			}
			if !file_type.is_file() || file_name != "SKILL.md" {
				continue;
			}
			// Bounded read: frontmatter parsing
			// needs only the head; cap by metadata length instead of
			// materializing a hostile multi-hundred-MiB SKILL.md.
			if metadata.len() > MAX_SKILL_BYTES {
				continue;
			}
			let Ok(content) = fs::read_to_string(&canonical) else {
				continue;
			};
			let parsed = parse_skill_document(&content);
			if !parsed.enabled {
				continue;
			}
			let directory_name = canonical
				.parent()
				.and_then(Path::file_name)
				.and_then(|name| name.to_str())
				.unwrap_or_default();
			let name = parsed.name.unwrap_or_else(|| directory_name.to_string());
			let name = name.trim().to_string();
			if name.is_empty() {
				continue;
			}
			out.push(Skill {
				name,
				description: parsed.description,
				path: canonical,
				hide: parsed.hide,
				contain_root: Some(canonical_root.clone()),
				root: canonical_root.clone(),
			});
		}
	}
	Some(canonical_root)
}

#[cfg(test)]
mod tests {
	use std::sync::atomic::{AtomicU32, Ordering};

	use super::*;

	static COUNTER: AtomicU32 = AtomicU32::new(0);

	fn temp_dir() -> PathBuf {
		let unique = format!(
			"aragent-android-skills-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		);
		let dir = std::env::temp_dir().join(unique);
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn write_skill(root: &Path, relative: &str, body: &str) {
		let path = root.join(relative).join("SKILL.md");
		fs::create_dir_all(path.parent().expect("skill parent")).expect("skill dir");
		fs::write(path, body).expect("skill file");
	}

	#[tokio::test]
	async fn scans_two_roots_nested_and_hidden_skills() {
		let dir = temp_dir();
		let workspace = dir.join("workspace");
		let config = dir.join("config");
		fs::create_dir_all(&workspace).expect("workspace");
		fs::create_dir_all(&config).expect("config");
		write_skill(
			&workspace.join(".omp").join("skills"),
			"deploy",
			"---\nname: deploy\ndescription: Deploy the app\n---\nRun deploy.\n",
		);
		write_skill(
			&workspace.join(".omp").join("skills"),
			"group/nested",
			"---\nname: nested\ndescription: Nested skill\n---\nNested body.\n",
		);
		write_skill(
			&workspace.join(".omp").join("skills"),
			"secret",
			"---\nname: secret\ndescription: Hidden skill\nhide: true\n---\nHidden body.\n",
		);
		write_skill(
			&config.join("skills"),
			"global",
			"---\nname: global\ndescription: Config skill\n---\nConfig body.\n",
		);
		// First root wins on a name collision.
		write_skill(
			&config.join("skills"),
			"deploy",
			"---\nname: deploy\ndescription: Config duplicate\n---\nDuplicate body.\n",
		);
		// Disabled skills and unrelated files are skipped.
		write_skill(
			&config.join("skills"),
			"off",
			"---\nname: off\ndescription: Disabled\nenabled: false\n---\nOff body.\n",
		);
		fs::write(config.join("skills").join("README.md"), "not a skill").expect("readme");

		let snapshot = scan_skills(&workspace, Some(&config));
		let names: Vec<&str> = snapshot
			.entries()
			.iter()
			.map(|skill| skill.name.as_str())
			.collect();
		assert!(names.contains(&"deploy"), "names: {names:?}");
		assert!(names.contains(&"nested"), "nested descendant scanned: {names:?}");
		assert!(names.contains(&"secret"), "hidden skill still discoverable: {names:?}");
		assert!(names.contains(&"global"), "config root scanned: {names:?}");
		assert!(!names.contains(&"off"), "disabled skill skipped: {names:?}");

		let deploy = snapshot.find("deploy").expect("deploy");
		assert_eq!(deploy.description, "Deploy the app", "workspace root wins collision");
		let index = snapshot.render_index();
		assert!(index.contains("deploy"));
		assert!(!index.contains("secret"), "hidden excluded from prompt index: {index}");

		let content = resolve(&snapshot, "skill://deploy")
			.await
			.expect("resolve deploy");
		assert_eq!(content.body, "Run deploy.");
		let hidden = resolve(&snapshot, "skill://secret")
			.await
			.expect("hidden reachable via skill://");
		assert_eq!(hidden.body, "Hidden body.");
		let nested = resolve(&snapshot, "skill://nested")
			.await
			.expect("nested resolve");
		assert_eq!(nested.body, "Nested body.");
		let global = resolve(&snapshot, "skill://global")
			.await
			.expect("config skill resolve");
		assert_eq!(global.body, "Config body.");

		let error = resolve(&snapshot, "skill://missing")
			.await
			.expect_err("missing skill");
		assert_eq!(error.message, "skill not found");
		assert!(!error.message.contains(dir.to_string_lossy().as_ref()));
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn symlink_escape_is_skipped_and_missing_roots_are_empty() {
		let dir = temp_dir();
		let workspace = dir.join("workspace");
		let skills_root = workspace.join(".omp").join("skills");
		fs::create_dir_all(&skills_root).expect("skills root");
		let outside = dir.join("outside");
		fs::create_dir_all(&outside).expect("outside");
		fs::write(
			outside.join("SKILL.md"),
			"---\nname: escaped\ndescription: Escaped\n---\nEscaped body.\n",
		)
		.expect("outside skill");
		std::os::unix::fs::symlink(&outside, skills_root.join("escaped")).expect("symlink dir");

		let snapshot = scan_skills(&workspace, None);
		assert!(snapshot.find("escaped").is_none(), "symlink escape must be skipped");

		let missing = scan_skills(&dir.join("does-not-exist"), Some(&dir.join("no-config")));
		assert!(missing.is_empty());
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn symlink_loop_does_not_recurse_and_real_skill_is_found() {
		let dir = temp_dir();
		let workspace = dir.join("workspace");
		let skills_root = workspace.join(".omp").join("skills");
		fs::create_dir_all(&skills_root).expect("skills root");
		write_skill(
			&skills_root,
			"real",
			"---\nname: loopsafe\ndescription: Real sibling\n---\nReal body.\n",
		);
		// `.omp/skills/loop -> .`: following it would re-enter the root
		// forever (or duplicate the real skill) without the
		// symlink_metadata drop and canonical visited set in scan_root.
		std::os::unix::fs::symlink(".", skills_root.join("loop")).expect("loop symlink");

		let snapshot = scan_skills(&workspace, None);
		let names: Vec<&str> = snapshot
			.entries()
			.iter()
			.map(|skill| skill.name.as_str())
			.collect();
		assert_eq!(names, ["loopsafe"], "loop symlink must terminate once: {names:?}");

		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn file_skill_reader_rejects_escapes_symlinks_and_oversize() {
		let dir = temp_dir();
		let skills = dir.join("skills");
		fs::create_dir_all(&skills).expect("skills root");
		let root = fs::canonicalize(&skills).expect("canonical skills");
		let skill_dir = root.join("deploy");
		fs::create_dir_all(&skill_dir).expect("skill dir");
		let path = skill_dir.join("SKILL.md");
		fs::write(&path, "---\nname: deploy\n---\nBody.\n").expect("write skill");
		let reader = FileSkillReader::new([root.clone()]);

		let bytes = reader.read_skill(&path).await.expect("read skill");
		assert_eq!(String::from_utf8(bytes).expect("utf8"), "---\nname: deploy\n---\nBody.\n");

		// A `..` path is rejected lexically before any read.
		let traversal = root
			.join("deploy")
			.join("..")
			.join("deploy")
			.join("SKILL.md");
		let error = reader.read_skill(&traversal).await.expect_err("traversal");
		assert_eq!(error.code, ErrorCode::InvalidRequest);

		// A symlink leaf pointing inside the root is still rejected by
		// O_NOFOLLOW rather than followed.
		let real = skill_dir.join("SKILL.real");
		fs::rename(&path, &real).expect("move real");
		let linked = skill_dir.join("SKILL.md");
		std::os::unix::fs::symlink(&real, &linked).expect("leaf symlink");
		let error = reader.read_skill(&linked).await.expect_err("symlink leaf");
		assert_eq!(error.message, "cannot read skill");

		// A symlink resolving outside the root fails containment.
		let root2 = dir.join("skills2");
		let deploy2 = root2.join("deploy");
		fs::create_dir_all(&deploy2).expect("second skill dir");
		let root2 = fs::canonicalize(&root2).expect("canonical second root");
		let deploy2 = root2.join("deploy");
		let outside = dir.join("outside.md");
		fs::write(&outside, "secret").expect("outside");
		let outside_link = deploy2.join("SKILL.md");
		std::os::unix::fs::symlink(&outside, &outside_link).expect("outside symlink");
		let reader2 = FileSkillReader::new([root2]);
		let error = reader2
			.read_skill(&outside_link)
			.await
			.expect_err("outside symlink");
		assert_eq!(error.message, "skill path escapes the skills root");
		assert!(!error.message.contains(dir.to_string_lossy().as_ref()));

		// Oversized files abort before materializing the whole file.
		let huge_dir = root.join("huge");
		fs::create_dir_all(&huge_dir).expect("huge dir");
		let huge_path = huge_dir.join("SKILL.md");
		fs::write(&huge_path, vec![b'x'; MAX_SKILL_BYTES as usize + 1]).expect("huge");
		let error = reader.read_skill(&huge_path).await.expect_err("oversize");
		assert_eq!(error.message, "skill is too large");

		// Non-regular targets are rejected after open.
		let dir_skill = root.join("dirskill").join("SKILL.md");
		fs::create_dir_all(&dir_skill).expect("dir as skill");
		let error = reader.read_skill(&dir_skill).await.expect_err("directory");
		assert_eq!(error.message, "skill is not a file");

		// Missing targets report not found without host paths.
		let missing = root.join("missing").join("SKILL.md");
		let error = reader.read_skill(&missing).await.expect_err("missing");
		assert_eq!(error.message, "skill not found");
		assert!(!error.message.contains(dir.to_string_lossy().as_ref()));

		let _ = fs::remove_dir_all(&dir);
	}
}
