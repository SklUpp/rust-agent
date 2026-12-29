//! Host-side skills scanner and `skill://` resolution point.
//!
//! Contracted discovery is narrowed to two roots (no third-party cascade, no
//! managed-skills auto-inheritance): every ancestor of the workspace root
//! contributing `<ancestor>/.omp/skills/**/SKILL.md` (closest first), then
//! `<configDir>/skills/**/SKILL.md`. The scanner runs on the host and builds
//! an engine [`SkillSnapshot`]; the engine receives the snapshot (never
//! scans) and [`resolve_skill_uri`] enforces canonical containment with
//! fixed, host-path-free errors.
//!
//! No `InternalUrlRouter` exists in this tree yet (the `xd://` write device
//! is the only URL dispatch), so this module exposes [`resolve`] as the
//! registration point for the future router.

use std::{
	fs,
	path::{Path, PathBuf},
};

use aragent_engine::{
	Result, Skill, SkillContent, SkillSnapshot, parse_skill_document, resolve_skill_uri,
};

use crate::paths::{AbsPath, ContainedRoot};

/// Max SKILL.md bytes materialized during the startup scan
/// (security review P2). Frontmatter lives at the head; anything
/// larger is not a skill file this host will index.
const MAX_SKILL_SCAN_BYTES: u64 = 256 * 1024;

/// Scan the two contracted skill roots for `workspace_root` and an optional
/// host config dir. Missing directories are skipped silently.
#[must_use]
pub fn scan_skills(workspace_root: &Path, config_dir: Option<&Path>) -> SkillSnapshot {
	let mut entries: Vec<Skill> = Vec::new();
	if let Ok(workspace) = fs::canonicalize(workspace_root) {
		let mut current = Some(workspace.as_path());
		while let Some(dir) = current {
			scan_root(&dir.join(".omp").join("skills"), &mut entries);
			current = dir.parent();
		}
	}
	if let Some(config_dir) = config_dir
		&& let Ok(config) = fs::canonicalize(config_dir)
	{
		scan_root(&config.join("skills"), &mut entries);
	}
	SkillSnapshot::from_entries(entries)
}

/// Resolve one `skill://<name>` (or bare name) URI against a snapshot.
/// Canonical containment and fixed error strings live in
/// [`aragent_engine::resolve_skill_uri`]; this wrapper is the single
/// registration point for a future internal-URL router.
pub fn resolve(snapshot: &SkillSnapshot, uri: &str) -> Result<SkillContent> {
	resolve_skill_uri(snapshot, uri)
}

fn scan_root(root: &Path, out: &mut Vec<Skill>) {
	let Ok(contained) = ContainedRoot::new(root) else {
		return;
	};
	let canonical_root = contained.root().to_path_buf();
	// Iterative walk; relative paths are re-resolved through ContainedRoot so
	// a symlink swapped under the root fails closed instead of escaping.
	let mut pending: Vec<String> = vec![String::new()];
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
			let Ok(canonical) = contained.resolve_existing(relative_text.as_ref(), AbsPath::Reject)
			else {
				continue;
			};
			// symlink_metadata (security review P2): symlinked
			// directories are never followed — an in-root link cycle
			// (`a -> .`, `b -> .`) otherwise branches the walk
			// exponentially at startup. Real subdirectories only.
			let Ok(metadata) = fs::symlink_metadata(&canonical) else {
				continue;
			};
			let file_type = metadata.file_type();
			if file_type.is_symlink() {
				continue;
			}
			if file_type.is_dir() {
				pending.push(relative_text.into_owned());
				continue;
			}
			if !file_type.is_file() || file_name != "SKILL.md" {
				continue;
			}
			// Bounded read (security review P2): frontmatter parsing
			// needs only the head; cap by metadata length instead of
			// materializing a hostile multi-hundred-MiB SKILL.md.
			if metadata.len() > MAX_SKILL_SCAN_BYTES {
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

	#[test]
	fn scans_two_roots_nested_and_hidden_skills() {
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

		let content = resolve(&snapshot, "skill://deploy").expect("resolve deploy");
		assert_eq!(content.body, "Run deploy.");
		let hidden = resolve(&snapshot, "skill://secret").expect("hidden reachable via skill://");
		assert_eq!(hidden.body, "Hidden body.");
		let nested = resolve(&snapshot, "skill://nested").expect("nested resolve");
		assert_eq!(nested.body, "Nested body.");

		let error = resolve(&snapshot, "skill://missing").expect_err("missing skill");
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
}
