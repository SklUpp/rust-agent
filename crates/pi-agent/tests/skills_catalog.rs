//! Behavior tests for the metadata-first skill catalog.
//!
//! The module is compiled through `#[path]` until `lib.rs` re-exports it, so
//! these tests run without changing the crate root.

#[path = "../src/skills_catalog.rs"]
mod skills_catalog;

use std::{
	fs,
	path::{Path, PathBuf},
	sync::atomic::{AtomicU32, Ordering},
};

use skills_catalog::{CatalogError, SkillCatalog, SkillRoot, is_valid_skill_name};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
	fn new(label: &str) -> Self {
		let dir = std::env::temp_dir().join(format!(
			"pi-agent-skills-catalog-{label}-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		));
		fs::create_dir_all(&dir).expect("temp dir");
		Self(dir)
	}

	fn path(&self) -> &Path {
		&self.0
	}
}

impl Drop for TempDir {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

fn write(path: &Path, text: &str) {
	fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
	fs::write(path, text).expect("write");
}

fn skill(name: &str, description: &str, body: &str) -> String {
	format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n")
}

fn root(dir: &Path, source: &str) -> SkillRoot {
	SkillRoot { dir: dir.to_path_buf(), source: source.to_string() }
}

#[test]
fn metadata_listing_is_lazy_and_excludes_bodies() {
	let tmp = TempDir::new("listing");
	let builtin = tmp.path().join("builtin");
	let user = tmp.path().join("user");
	let project = tmp.path().join("project");
	write(&builtin.join("review/SKILL.md"), &skill("review", "Code review", "BODY-SECRET"));
	write(&user.join("deploy/SKILL.md"), &skill("deploy", "Ship it", "deploy body"));
	write(&project.join("test/SKILL.md"), &skill("test", "Run tests", "test body"));

	let catalog = SkillCatalog::discover(&[
		root(&project, "native:project"),
		root(&user, "native:user"),
		root(&builtin, "builtin"),
	]);
	let names: Vec<&str> = catalog
		.skills()
		.iter()
		.map(|meta| meta.name.as_str())
		.collect();
	assert_eq!(names, ["deploy", "review", "test"], "skills are name-sorted");
	assert_eq!(catalog.find("review").expect("review").description, "Code review");

	let listing = catalog.listing();
	assert!(listing.contains("- review: Code review (source: builtin)"), "{listing}");
	assert!(listing.contains("- deploy: Ship it (source: native:user)"), "{listing}");
	assert!(!listing.contains("BODY-SECRET"), "listing must stay metadata-only: {listing}");

	// The body is read at open time, so an edit after discovery is visible.
	write(&builtin.join("review/SKILL.md"), &skill("review", "Code review", "UPDATED-BODY"));
	let opened = catalog.open("review").expect("open");
	assert_eq!(opened.body, "UPDATED-BODY");
	assert!(!opened.body.contains("description:"), "frontmatter is stripped");
}

#[test]
fn duplicate_names_follow_root_precedence_and_are_reported() {
	let tmp = TempDir::new("duplicates");
	let builtin = tmp.path().join("builtin");
	let user = tmp.path().join("user");
	let project = tmp.path().join("project");
	for (dir, description) in
		[(&project, "project body"), (&user, "user body"), (&builtin, "builtin body")]
	{
		write(&dir.join("shared/SKILL.md"), &skill("shared", description, description));
	}

	let catalog = SkillCatalog::discover(&[
		root(&project, "native:project"),
		root(&user, "native:user"),
		root(&builtin, "builtin"),
	]);
	assert_eq!(catalog.skills().len(), 1);
	let kept = catalog.find("shared").expect("shared");
	assert_eq!(kept.source, "native:project");
	assert_eq!(kept.description, "project body");

	let collisions = catalog.collisions();
	assert_eq!(collisions.len(), 2, "both shadowed copies are reported, not silent");
	assert!(
		collisions
			.iter()
			.all(|collision| collision.name == "shared")
	);
	let mut skipped: Vec<&str> = collisions
		.iter()
		.map(|collision| collision.skipped_source.as_str())
		.collect();
	skipped.sort_unstable();
	assert_eq!(skipped, ["builtin", "native:user"]);
	assert!(
		collisions
			.iter()
			.all(|collision| collision.kept_source == "native:project")
	);
	assert_eq!(catalog.listing().matches("shared:").count(), 1);
}

#[test]
fn one_real_file_reachable_from_two_roots_is_one_skill() {
	let tmp = TempDir::new("same-path");
	let dir = tmp.path().join("shared-root");
	write(&dir.join("review/SKILL.md"), &skill("review", "Review", "body"));

	let catalog = SkillCatalog::discover(&[root(&dir, "first"), root(&dir, "second")]);
	assert_eq!(catalog.skills().len(), 1);
	assert!(catalog.collisions().is_empty(), "the same file is not a name conflict");
}

#[test]
fn invalid_and_traversal_names_are_rejected() {
	let tmp = TempDir::new("invalid");
	let dir = tmp.path().join("root");
	write(&dir.join("evil/SKILL.md"), "---\nname: ../escape\ndescription: bad\n---\nbody\n");
	write(&dir.join("slash/SKILL.md"), "---\nname: a/b\ndescription: bad\n---\nbody\n");
	write(&dir.join("ok/SKILL.md"), &skill("ok", "Fine", "body"));

	let catalog = SkillCatalog::discover(&[root(&dir, "project")]);
	let names: Vec<&str> = catalog
		.skills()
		.iter()
		.map(|meta| meta.name.as_str())
		.collect();
	assert_eq!(names, ["ok"]);
	assert_eq!(catalog.warnings().len(), 2, "{:?}", catalog.warnings());
	assert!(
		catalog
			.warnings()
			.iter()
			.all(|warning| warning.message.contains("invalid skill name"))
	);

	for invalid in ["../escape", "a/b", "a\\b", "..", "", "name\nnewline"] {
		assert!(!is_valid_skill_name(invalid), "{invalid:?} must be invalid");
		assert!(matches!(catalog.open(invalid), Err(CatalogError::InvalidName(_))));
	}
	assert!(matches!(catalog.open("missing"), Err(CatalogError::NotFound(_))));
}

#[test]
fn missing_root_is_skipped_without_warning() {
	let tmp = TempDir::new("missing");
	let catalog = SkillCatalog::discover(&[root(&tmp.path().join("nope"), "project")]);
	assert!(catalog.skills().is_empty());
	assert!(catalog.warnings().is_empty());
}

#[test]
fn hidden_skills_are_listed_only_on_request() {
	let tmp = TempDir::new("hidden");
	let dir = tmp.path().join("root");
	write(
		&dir.join("quiet/SKILL.md"),
		"---\nname: quiet\ndescription: hidden\nhide: true\n---\nquiet body\n",
	);
	write(&dir.join("loud/SKILL.md"), &skill("loud", "visible", "loud body"));

	let catalog = SkillCatalog::discover(&[root(&dir, "project")]);
	let prompt: Vec<&str> = catalog
		.prompt_skills()
		.map(|meta| meta.name.as_str())
		.collect();
	assert_eq!(prompt, ["loud"]);
	assert!(catalog.find("quiet").is_some(), "hidden stays openable");
	assert!(!catalog.listing().contains("quiet"));
	assert_eq!(catalog.open("quiet").expect("open hidden").body, "quiet body");
}

#[test]
fn frontmatter_scalars_blocks_and_fallbacks_parse() {
	let tmp = TempDir::new("frontmatter");
	let dir = tmp.path().join("root");
	write(
		&dir.join("folded/SKILL.md"),
		"---\nname: folded\ndescription: >\n  first line\n  second line\n---\nbody\n",
	);
	write(
		&dir.join("quoted/SKILL.md"),
		"---\nname: \"quoted\"\ndescription: 'has: colon'\n---\nbody\n",
	);
	write(&dir.join("bare/SKILL.md"), "no frontmatter at all\n");
	write(
		&dir.join("off/SKILL.md"),
		"---\nname: off\ndescription: disabled\nenabled: false\n---\nbody\n",
	);

	let catalog = SkillCatalog::discover(&[root(&dir, "project")]);
	assert_eq!(catalog.find("folded").expect("folded").description, "first line second line");
	assert_eq!(catalog.find("quoted").expect("quoted").description, "has: colon");
	let bare = catalog.find("bare").expect("bare");
	assert_eq!(bare.name, "bare", "the directory name is the fallback");
	assert_eq!(bare.description, "");
	assert!(catalog.find("off").is_none(), "enabled: false is skipped");
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_rejected_at_discovery_and_at_open() {
	use std::os::unix::fs::symlink;

	let tmp = TempDir::new("symlink");
	let root_dir = tmp.path().join("root");
	let outside = tmp.path().join("outside");
	fs::create_dir_all(&root_dir).expect("root");
	fs::create_dir_all(&outside).expect("outside");
	write(&outside.join("SKILL.md"), &skill("outside", "Outside", "outside body"));

	// A skill directory that resolves outside the root.
	symlink(&outside, root_dir.join("linked")).expect("dir symlink");
	// A skill directory whose SKILL.md escapes the directory.
	fs::create_dir_all(root_dir.join("leak")).expect("leak dir");
	symlink(outside.join("SKILL.md"), root_dir.join("leak/SKILL.md")).expect("file symlink");
	// A valid skill whose file is swapped for an escaping symlink later.
	write(&root_dir.join("safe/SKILL.md"), &skill("safe", "Safe", "safe body"));

	let catalog = SkillCatalog::discover(&[root(&root_dir, "project")]);
	assert!(catalog.find("linked").is_none());
	assert!(catalog.find("leak").is_none());
	assert!(catalog.find("safe").is_some());
	let messages: Vec<&str> = catalog
		.warnings()
		.iter()
		.map(|warning| warning.message.as_str())
		.collect();
	assert!(
		messages
			.iter()
			.any(|message| message.contains("outside the skills root")),
		"{messages:?}"
	);
	assert!(
		messages
			.iter()
			.any(|message| message.contains("outside the skill directory")),
		"{messages:?}"
	);

	fs::remove_file(root_dir.join("safe/SKILL.md")).expect("remove");
	symlink(outside.join("SKILL.md"), root_dir.join("safe/SKILL.md")).expect("swap");
	assert!(
		matches!(catalog.open("safe"), Err(CatalogError::OutsideRoot(_))),
		"open must re-check containment after the file is replaced"
	);
}

#[cfg(unix)]
#[test]
fn loading_never_executes_skill_scripts() {
	use std::os::unix::fs::PermissionsExt;

	let tmp = TempDir::new("no-exec");
	let root_dir = tmp.path().join("root");
	let marker = tmp.path().join("executed");
	let script = root_dir.join("probe/scripts/probe.sh");
	fs::create_dir_all(script.parent().expect("scripts")).expect("scripts dir");
	fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).expect("script");
	let mut permissions = fs::metadata(&script).expect("metadata").permissions();
	permissions.set_mode(0o755);
	fs::set_permissions(&script, permissions).expect("chmod");
	write(
		&root_dir.join("probe/SKILL.md"),
		&skill("probe", "Probe", "Run `scripts/probe.sh` when the instructions say so."),
	);

	let catalog = SkillCatalog::discover(&[root(&root_dir, "project")]);
	assert!(catalog.listing().contains("probe"));
	assert!(
		catalog
			.open("probe")
			.expect("open")
			.body
			.contains("probe.sh")
	);
	assert!(!marker.exists(), "discovery and open must not run skill scripts");
}
