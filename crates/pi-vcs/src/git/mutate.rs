//! In-process local Git mutations.

use std::{
	collections::{BTreeMap, BTreeSet},
	ffi::{OsStr, OsString},
	fs,
	io::Write,
	path::{Path, PathBuf},
	process::{Command, Stdio},
	sync::Arc,
	time::{Duration, SystemTime},
};

use gix::bstr::{BString, ByteSlice};

use super::{
	GitRepo,
	cli::{COMMAND_TIMEOUT, OUTPUT_LIMIT_BYTES, TRUNCATION_MARKER, terminate_sync},
	normalize_path,
	shadow::IgnoreRule,
};
use crate::{
	error::{Error, Result},
	types::{CleanOptions, CommitOptions, DetachGitDirResult, ResetMode, RestoreOptions},
};

const INDEX_WRITE: gix::index::write::Options = gix::index::write::Options {
	extensions: gix::index::write::Extensions::None,
	skip_hash:  false,
};
pub(super) const INDEX_SHARED_PERMISSIONS: gix_fs::SharedPermissions =
	gix_fs::SharedPermissions::Umask;

/// Private ref namespace holding rewind checkpoint trees.
pub(crate) const CHECKPOINT_REF_PREFIX: &str = "refs/aragent/checkpoints/";

/// How long an exited hook's pipes get to reach EOF before the group is reaped
/// and the commit reports a timeout. A descendant that escaped the process
/// group can hold a pipe open indefinitely; the drain runs in this thread, so
/// abandoning it leaks no thread and no FD.
const HOOK_EXIT_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

/// How old an orphaned checkpoint `<ref>.lock` must be before
/// `delete_checkpoints` may sweep it. A younger lock may belong to a
/// writer still between `create_new` and its rename; removing it
/// would make that writer's rename fail with ENOENT.
const ORPHAN_LOCK_MAX_AGE: Duration = Duration::from_secs(10 * 60);

fn orphan_lock_is_stale(modified: SystemTime, now: SystemTime) -> bool {
	now.duration_since(modified)
		.is_ok_and(|age| age > ORPHAN_LOCK_MAX_AGE)
}

/// Apply a ref update, synthesizing a committer for the reflog entry when no
/// identity is configured. Reflog lines require a signature, but git never
/// fails branch/reset/stash ref updates over missing identity — only
/// `git commit` demands one — so parity requires a fallback here.
pub(crate) fn update_reference(
	repo: &gix::Repository,
	op: &'static str,
	name: &str,
	id: gix::hash::ObjectId,
	expected: gix::refs::transaction::PreviousValue,
	message: &str,
	force_create_reflog: bool,
) -> Result<()> {
	let name: gix::refs::FullName = name.try_into().map_err(|err| Error::backend(op, err))?;
	let edit = gix::refs::transaction::RefEdit {
		change: gix::refs::transaction::Change::Update {
			log: gix::refs::transaction::LogChange {
				mode: gix::refs::transaction::RefLog::AndReference,
				force_create_reflog,
				message: message.into(),
			},
			expected,
			new: gix::refs::Target::Object(id),
		},
		name,
		deref: false,
	};
	let now;
	let committer = if let Some(signature) = repo
		.committer()
		.transpose()
		.map_err(|err| Error::backend(op, err))?
	{
		signature
	} else {
		now = format!(
			"{} +0000",
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.map_or(0, |elapsed| elapsed.as_secs())
		);
		gix::actor::SignatureRef {
			name:  "oh-my-pi".into(),
			email: "omp@localhost".into(),
			time:  &now,
		}
	};
	repo
		.edit_references_as(Some(edit), Some(committer))
		.map_err(|err| Error::backend(op, err))?;
	Ok(())
}

impl GitRepo {
	/// Stage worktree files, or every change when `files` is empty.
	pub fn stage_files(&self, files: &[String]) -> Result<()> {
		let repo = self.gix()?;
		let mut index = repo
			.index_or_load_from_head_or_empty()
			.map_err(|err| Error::backend("git add", err))?
			.into_owned();
		let mut selected = collect_stage_paths(self.root(), files)?;
		let all = files.is_empty();
		let requested: BTreeSet<&str> = files.iter().map(String::as_str).collect();
		for entry in index.entries() {
			let path = entry.path(&index).to_str_lossy().into_owned();
			if (all || requested.iter().any(|wanted| path_matches(&path, wanted)))
				&& fs::symlink_metadata(self.root().join(&path)).is_ok()
			{
				selected.insert(path);
			}
		}
		index.remove_entries(|_, path, _| {
			let p = path.to_str_lossy();
			(all || requested.iter().any(|wanted| path_matches(&p, wanted)))
				&& !selected.contains(&p.into_owned())
		});
		for path in selected {
			stage_one(&repo, self.root(), &mut index, &path)?;
		}
		index.sort_entries();
		index
			.write(INDEX_WRITE, INDEX_SHARED_PERMISSIONS)
			.map_err(|err| Error::backend("git add", err))
	}

	/// Reset selected index entries to HEAD while preserving the worktree.
	pub fn unstage(&self, files: &[String]) -> Result<()> {
		let repo = self.gix()?;
		let head = head_tree(&repo)?;
		let head_index = index_for_tree(&repo, head.as_ref())?;
		let mut current = repo
			.index_or_load_from_head_or_empty()
			.map_err(|err| Error::backend("git reset", err))?
			.into_owned();
		copy_index_paths(&mut current, &head_index, files);
		current
			.write(INDEX_WRITE, INDEX_SHARED_PERMISSIONS)
			.map_err(|err| Error::backend("git reset", err))
	}

	/// Create a commit and return its object id.
	pub fn commit_create(&self, message: &str, options: &CommitOptions) -> Result<String> {
		let repo = self.gix()?;
		run_commit_hook(self, &repo, "pre-commit", &[])?;
		let mut head = repo
			.head()
			.map_err(|err| Error::backend("git commit", err))?;
		let old_commit = head
			.try_peel_to_id()
			.map_err(|err| Error::backend("git commit", err))?
			.map(|id| id.detach());
		let index = repo
			.index_or_load_from_head_or_empty()
			.map_err(|err| Error::backend("git commit", err))?
			.into_owned();
		let tree = if options.files.is_empty() {
			write_index_tree(&repo, &index)?
		} else {
			let base = index_for_tree(
				&repo,
				old_commit
					.as_ref()
					.map(|id| commit_tree(&repo, id))
					.transpose()?
					.as_ref(),
			)?;
			let mut partial = base;
			copy_index_paths(&mut partial, &index, &options.files);
			write_index_tree(&repo, &partial)?
		};
		let (parents, inherited_author) = if options.amend {
			let id = old_commit
				.ok_or_else(|| Error::backend("git commit", "cannot amend an unborn HEAD"))?;
			let commit = repo
				.find_commit(id)
				.map_err(|err| Error::backend("git commit", err))?;
			let parents: Vec<gix::hash::ObjectId> =
				commit.parent_ids().map(|id| id.detach()).collect();
			let author = commit
				.author()
				.map_err(|err| Error::backend("git commit", err))?
				.to_owned()
				.map_err(|err| Error::backend("git commit", err))?;
			(parents, Some(author))
		} else {
			(old_commit.into_iter().collect(), None)
		};
		if !options.allow_empty {
			if let Some(parent) = parents.first() {
				if commit_tree(&repo, parent)? == tree {
					return Err(Error::backend("git commit", "nothing to commit, working tree clean"));
				}
			} else if tree == repo.empty_tree().id {
				return Err(Error::backend("git commit", "nothing to commit, working tree clean"));
			}
		}
		let committer = repo
			.committer()
			.ok_or_else(|| Error::backend("git commit", "committer identity is not configured"))?
			.map_err(|err| Error::backend("git commit", err))?;
		let override_author;
		let mut author_time = gix::date::parse::TimeBuf::default();
		let author = if let Some(author) = &options.author {
			let time = match &author.date {
				Some(date) => {
					gix::date::parse(date, None).map_err(|err| Error::backend("git commit", err))?
				},
				None => gix::date::Time::now_local_or_utc(),
			};
			override_author = gix::actor::Signature {
				name: author.name.clone().into(),
				email: author.email.clone().into(),
				time,
			};
			override_author.to_ref(&mut author_time)
		} else if let Some(author) = inherited_author.as_ref() {
			author.to_ref(&mut author_time)
		} else {
			repo
				.author()
				.ok_or_else(|| Error::backend("git commit", "author identity is not configured"))?
				.map_err(|err| Error::backend("git commit", err))?
		};
		let message_path = self.info().git_dir.join("COMMIT_EDITMSG");
		fs::write(&message_path, message)?;
		run_commit_hook(self, &repo, "commit-msg", &[message_path.as_os_str()])?;
		let message = fs::read_to_string(&message_path)
			.map_err(|err| Error::backend("git commit read commit-msg result", err))?;
		let commit = repo
			.new_commit_as(committer, author, message, tree, parents)
			.map_err(|err| Error::backend("git commit", err))?;
		let id = commit.id;
		let expected = old_commit
			.map_or(gix::refs::transaction::PreviousValue::MustNotExist, |old| {
				gix::refs::transaction::PreviousValue::MustExistAndMatch(old.into())
			});
		repo
			.edit_reference(gix::refs::transaction::RefEdit {
				change: gix::refs::transaction::Change::Update {
					log: gix::refs::transaction::LogChange {
						mode:                gix::refs::transaction::RefLog::AndReference,
						force_create_reflog: false,
						message:             if options.amend {
							"commit (amend)"
						} else {
							"commit"
						}
						.into(),
					},
					expected,
					new: gix::refs::Target::Object(id),
				},
				name:   "HEAD"
					.try_into()
					.map_err(|err| Error::backend("git commit", err))?,
				deref:  true,
			})
			.map_err(|err| Error::backend("git commit", err))?;
		let _ = run_commit_hook(self, &repo, "post-commit", &[]);
		Ok(id.to_hex().to_string())
	}

	/// Checkout a branch or detached revision without overwriting local changes.
	pub fn checkout(&self, rev: &str) -> Result<()> {
		let repo = self.gix()?;
		let (target, symbolic) = resolve_checkout_target(&repo, rev)?;
		checkout_tree(self, &repo, target, false)?;
		write_head(self.info().head_path.as_path(), symbolic.as_deref(), target)?;
		Ok(())
	}

	/// Create or force-move a local branch.
	pub fn create_branch(&self, name: &str, start: &str, force: bool) -> Result<()> {
		let repo = self.gix()?;
		let id = resolve_commit(&repo, start)?;
		let full = format!("refs/heads/{name}");
		if force && branch_is_checked_out(&self.info().common_dir, &full) {
			return Err(Error::backend(
				"git branch",
				format!(
					"cannot force update the branch '{name}' checked out at '{}'",
					self.root().display()
				),
			));
		}
		let constraint = if force {
			gix::refs::transaction::PreviousValue::Any
		} else {
			gix::refs::transaction::PreviousValue::MustNotExist
		};
		update_reference(
			&repo,
			"git branch",
			&full,
			id,
			constraint,
			&format!("branch: Created from {start}"),
			false,
		)?;
		Ok(())
	}

	/// Delete a local branch, returning false for missing or unsafe deletion.
	pub fn delete_branch(&self, name: &str, force: bool) -> Result<bool> {
		let repo = self.gix()?;
		let full = format!("refs/heads/{name}");
		if branch_is_checked_out(&self.info().common_dir, &full) {
			return Ok(false);
		}
		let Ok(mut reference) = repo.find_reference(&full) else {
			return Ok(false);
		};
		let id = match reference.peel_to_id() {
			Ok(id) => id.detach(),
			Err(_) => return Ok(false),
		};
		if !force {
			let Ok(head) = repo.head_commit() else {
				return Ok(false);
			};
			let mut walk = head
				.ancestors()
				.all()
				.map_err(|err| Error::backend("git branch", err))?;
			let merged = walk.any(|item| item.is_ok_and(|info| info.id == id));
			if !merged {
				return Ok(false);
			}
		}
		let edit = gix::refs::transaction::RefEdit {
			change: gix::refs::transaction::Change::Delete {
				expected: gix::refs::transaction::PreviousValue::MustExistAndMatch(id.into()),
				log:      gix::refs::transaction::RefLog::AndReference,
			},
			name:   full
				.try_into()
				.map_err(|err| Error::backend("git branch", err))?,
			deref:  false,
		};
		Ok(repo.edit_reference(edit).is_ok())
	}

	/// Create a branch at HEAD and switch to it without touching files.
	pub fn checkout_new_branch(&self, name: &str) -> Result<()> {
		self.create_branch(name, "HEAD", false)?;
		fs::write(&self.info().head_path, format!("ref: refs/heads/{name}\n"))?;
		Ok(())
	}

	/// Restore index and/or worktree paths from a selected source.
	pub fn restore(&self, options: &RestoreOptions) -> Result<()> {
		let repo = self.gix()?;
		let restore_worktree = options.worktree || !options.staged;
		let mut index = repo
			.index_or_load_from_head_or_empty()
			.map_err(|e| Error::backend("git restore", e))?
			.into_owned();
		if options.staged {
			let source = resolve_tree(&repo, options.source.as_deref().unwrap_or("HEAD"))?;
			let source_index = index_for_tree(&repo, Some(&source))?;
			copy_index_paths(&mut index, &source_index, &options.files);
			index
				.write(INDEX_WRITE, INDEX_SHARED_PERMISSIONS)
				.map_err(|e| Error::backend("git restore", e))?;
		}
		if restore_worktree {
			let source_index = if let Some(source) = options.source.as_deref() {
				index_for_tree(&repo, Some(&resolve_tree(&repo, source)?))?
			} else {
				index
			};
			restore_index_paths(self.root(), &repo, &source_index, &options.files)?;
		}
		Ok(())
	}

	/// Reset HEAD, index, and optionally the worktree to a target commit.
	pub fn reset(&self, mode: ResetMode, target: Option<&str>) -> Result<()> {
		let repo = self.gix()?;
		let id = resolve_commit(&repo, target.unwrap_or("HEAD"))?;
		if mode == ResetMode::Hard {
			checkout_tree(self, &repo, id, true)?;
		} else if mode == ResetMode::Mixed {
			self.read_tree(&id.to_hex().to_string(), None)?;
		}
		update_current_head(&repo, &self.info().head_path, id)?;
		Ok(())
	}

	/// OID of the current worktree tree: tracked path set from the
	/// real index refreshed with current worktree contents (modified
	/// and deleted tracked files reflected; untracked and ignored
	/// files excluded — same capture policy as checkpoints). Unlike
	/// [`Self::write_tree`], unstaged edits change the OID.
	pub fn capture_worktree_tree_oid(&self) -> Result<String> {
		let repo = self.gix()?;
		Ok(capture_worktree_tree(self, &repo)?.to_string())
	}

	/// Capture the current working tree as a private checkpoint and return its
	/// ref token (`refs/aragent/checkpoints/<session>/<turn_seq>`).
	///
	/// The tree is built from the tracked path set in the real index refreshed
	/// with current worktree contents, so modified and deleted tracked files
	/// are reflected. **Untracked (and ignored) files are NOT captured**, and
	/// neither `HEAD` nor the real index is written; only blob/tree objects and
	/// the private checkpoint ref are created.
	pub fn create_checkpoint(&self, session: &str, turn_seq: u64) -> Result<String> {
		let token = checkpoint_ref(session, turn_seq)?;
		let repo = self.gix()?;
		let tree = capture_worktree_tree(self, &repo)?;
		write_checkpoint_ref(&self.info().common_dir, &token, tree)?;
		Ok(token)
	}

	/// Restore working-tree files from a checkpoint token without moving
	/// `HEAD` or rewriting the real index.
	///
	/// Tracked paths present in the checkpoint tree are materialized with
	/// their recorded contents and modes, including paths deleted after the
	/// checkpoint. Tracked paths that exist now but not in the checkpoint tree
	/// are removed from the worktree only; untracked files are left untouched
	/// and the real index keeps its bytes.
	pub fn restore_checkpoint(&self, token: &str) -> Result<()> {
		let repo = self.gix()?;
		let tree = read_checkpoint_tree(self, &repo, token)?;
		let target = repo
			.index_from_tree(&tree)
			.map_err(|err| Error::backend("git checkpoint", err))?;
		remove_checkpoint_extras(self, &repo, &target)?;
		restore_index_paths(self.root(), &repo, &target, &[])
	}

	/// Delete every checkpoint loose ref under
	/// `refs/aragent/checkpoints/<session>/` and return the number of files
	/// removed. Called on session delete (best-effort lifecycle): a missing
	/// directory is `Ok(0)`, and only validated session labels ever reach the
	/// filesystem.
	pub fn delete_checkpoints(&self, session: &str) -> Result<u32> {
		validate_checkpoint_session(session)?;
		let dir = self
			.info()
			.common_dir
			.join(CHECKPOINT_REF_PREFIX)
			.join(session);
		let meta = match fs::symlink_metadata(&dir) {
			Ok(meta) => meta,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
			Err(error) => return Err(error.into()),
		};
		if !meta.is_dir() || meta.file_type().is_symlink() {
			return Err(Error::backend(
				"git checkpoint",
				format!("checkpoint path is not a directory: {session:?}"),
			));
		}
		// Insuring lock (Supplement 9 §0.3): a ref with a live
		// `<ref>.lock` belongs to an in-flight checkpoint write —
		// skip it (and keep its session dir) instead of racing the
		// writer's rename. Unlocked refs are removed one by one,
		// then the now-empty directory goes. A stale directory left
		// by skipped refs is swept by the next call once unlocked.
		let mut removed = 0u32;
		let mut skipped_locked = false;
		if let Ok(entries) = fs::read_dir(&dir) {
			for entry in entries.flatten() {
				let path = entry.path();
				if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
					continue;
				}
				// `<ref>.lock` files are writers insuring locks, not
				// refs: never count or remove them here (a stale one
				// is the writer cleanup path's job, and a live one
				// marks its ref as skipped via exists() below).
				if path.extension().is_some_and(|ext| ext == "lock") {
					continue;
				}
				let mut lock_name = path
					.file_name()
					.map(OsStr::to_os_string)
					.unwrap_or_default();
				lock_name.push(".lock");
				let lock_path = path.with_file_name(lock_name);
				if lock_path.exists() {
					skipped_locked = true;
					continue;
				}
				// Take the ref's own lock so a writer starting now
				// either finishes before our remove (rename is
				// atomic; we re-check existence after) or fails on
				// its create_new instead of resurrecting the ref.
				let lock = match fs::OpenOptions::new()
					.write(true)
					.create_new(true)
					.open(&lock_path)
				{
					Ok(file) => file,
					Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
						skipped_locked = true;
						continue;
					},
					Err(error) => return Err(error.into()),
				};
				drop(lock);
				// On failure remove the lock we just took, mirroring
				// write_loose_ref: a leaked deleter lock would wedge
				// every future checkpoint write for this ref.
				if let Err(error) = fs::remove_file(&path) {
					let _ = fs::remove_file(&lock_path);
					return Err(error.into());
				}
				let _ = fs::remove_file(&lock_path);
				removed = removed.saturating_add(1);
			}
		}
		// Sweep orphan insuring locks whose ref is already gone
		// (a crashed writer's leftover) only once they are stale:
		// a fresh orphan may be a live writer between creating
		// its lock and renaming it into place, and deleting that
		// lock makes the writer fail with ENOENT. Fresh orphans
		// survive for a later sweep (and keep this directory
		// non-empty, so the `remove_dir` below leaves it alone).
		if let Ok(entries) = fs::read_dir(&dir) {
			for entry in entries.flatten() {
				let path = entry.path();
				let Some(stem) = path
					.file_name()
					.and_then(|name| name.to_str())
					.and_then(|name| name.strip_suffix(".lock"))
				else {
					continue;
				};
				if dir.join(stem).exists() {
					continue;
				}
				let stale = fs::symlink_metadata(&path)
					.and_then(|meta| meta.modified())
					.is_ok_and(|modified| orphan_lock_is_stale(modified, SystemTime::now()));
				if stale {
					let _ = fs::remove_file(&path);
				}
			}
		}
		if !skipped_locked {
			// remove_dir, never remove_dir_all: a checkpoint writer
			// may have created a fresh ref (or its insuring lock)
			// after the loop above; remove_dir_all would delete the
			// live writer's files mid-write. A non-empty dir (or one
			// re-filled since) stays for the next sweep.
			match fs::remove_dir(&dir) {
				Ok(()) => {},
				Err(error)
					if matches!(
						error.kind(),
						std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
					) => {},
				Err(error) => return Err(error.into()),
			}
		}
		Ok(removed)
	}

	/// Remove untracked files and directories according to ignore mode.
	pub fn clean(&self, options: &CleanOptions) -> Result<()> {
		let repo = self.gix()?;
		let index = repo
			.index_or_load_from_head_or_empty()
			.map_err(|e| Error::backend("git clean", e))?;
		let tracked: BTreeSet<String> = index
			.entries()
			.iter()
			.map(|e| e.path(&index).to_str_lossy().into_owned())
			.collect();
		let ignores = load_ignore_patterns(self.root());
		let mut paths = Vec::new();
		walk_files(self.root(), self.root(), &mut paths)?;
		for rel in paths {
			if tracked.contains(&rel)
				|| !options.paths.is_empty() && !options.paths.iter().any(|p| path_matches(&rel, p))
			{
				continue;
			}
			let ignored = is_ignored(&rel, &ignores);
			if (options.ignored_only && !ignored)
				|| (!options.ignored_only && !options.include_ignored && ignored)
			{
				continue;
			}
			let path = self.root().join(&rel);
			if path.is_dir() {
				fs::remove_dir_all(path)?;
			} else {
				fs::remove_file(path)?;
			}
		}
		remove_empty_dirs(self.root(), self.root())?;
		Ok(())
	}

	/// Replace an index file with the entries from `treeish`.
	pub fn read_tree(&self, treeish: &str, index_path: Option<&Path>) -> Result<()> {
		let repo = self.gix()?;
		let tree = resolve_tree(&repo, treeish)?;
		let mut index = repo
			.index_from_tree(&tree)
			.map_err(|e| Error::backend("git read-tree", e))?;
		if let Some(path) = index_path {
			index.set_path(path);
		}
		index
			.write(INDEX_WRITE, INDEX_SHARED_PERMISSIONS)
			.map_err(|e| Error::backend("git read-tree", e))
	}

	/// Write an index as a tree object and return its object id.
	pub fn write_tree(&self, index_path: Option<&Path>) -> Result<String> {
		let repo = self.gix()?;
		let index = match index_path {
			Some(path) => gix::index::File::at(path, repo.object_hash(), false, Default::default())
				.map_err(|e| Error::backend("git write-tree", e))?,
			None => repo
				.open_index()
				.map_err(|e| Error::backend("git write-tree", e))?,
		};
		Ok(write_index_tree(&repo, &index)?.to_hex().to_string())
	}

	/// Set one repository-local configuration value while preserving formatting.
	pub fn config_set(&self, key: &str, value: &str) -> Result<()> {
		set_config_file(&self.info().common_dir.join("config"), key, value)
	}

	/// Add a remote idempotently when its URL already matches.
	pub fn remote_add(&self, name: &str, url: &str) -> Result<()> {
		let key = format!("remote.{name}.url");
		let repo = self.gix()?;
		if let Some(existing) = repo.config_snapshot().string(&key) {
			let existing = existing.to_str_lossy();
			if existing == url {
				return Ok(());
			}
			return Err(Error::backend(
				"git remote add",
				format!("remote {name} already exists with URL {existing}, expected {url}"),
			));
		}
		self.config_set(&key, url)
	}

	/// Create a linked worktree and materialize its checkout.
	pub fn worktree_add(&self, path: &Path, ref_name: &str, detach: bool) -> Result<()> {
		let repo = self.gix()?;
		let id = resolve_commit(&repo, ref_name)?;
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent)?;
		}
		let target_created = match fs::create_dir(path) {
			Ok(()) => true,
			Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
				if !path.is_dir() || fs::read_dir(path)?.next().is_some() {
					return Err(Error::backend(
						"git worktree add",
						"destination already exists and is not empty",
					));
				}
				false
			},
			Err(err) => return Err(err.into()),
		};
		let owned_root = match pi_sys::OwnedDir::open_root(path) {
			Ok(dir) => Arc::new(dir),
			Err(err) => {
				if target_created {
					let _ = fs::remove_dir(path);
				}
				if err.kind() == std::io::ErrorKind::Unsupported {
					return Err(Error::Unsupported {
						operation: "anchored worktree checkout on this platform".into(),
					});
				}
				return Err(err.into());
			},
		};
		// Atomically claim `.git` with O_EXCL before claiming an admin directory
		// so two concurrent adds targeting the same path cannot race and clobber
		// each other.
		let mut git_file = match owned_root.open_create_new(OsStr::new(".git")) {
			Ok(file) => file,
			Err(err) => {
				if target_created {
					let _ = fs::remove_dir(path);
				}
				if err.kind() == std::io::ErrorKind::AlreadyExists {
					return Err(Error::backend(
						"git worktree add",
						"destination already exists and is not empty",
					));
				}
				return Err(err.into());
			},
		};
		let git_id = match pi_sys::EntryId::from_file(&git_file) {
			Ok(id) => id,
			Err(err) => {
				drop(git_file);
				let _ = owned_root.unlink_file(OsStr::new(".git"));
				if target_created {
					let _ = fs::remove_dir(path);
				}
				return Err(err.into());
			},
		};
		let admin = match claim_worktree_admin_dir(&self.info().common_dir, path) {
			Ok(admin) => admin,
			Err(err) => {
				drop(git_file);
				let _ = owned_root.unlink_file_if_id(OsStr::new(".git"), git_id);
				if target_created {
					let _ = fs::remove_dir(path);
				}
				return Err(err);
			},
		};
		// From here on every failure must unwind both halves of the claim:
		// the admin directory we atomically created and the exact owned entries
		// created inside `path` (removing `path` itself only if empty and we created
		// it).
		let mut claim = WorktreeAddClaim {
			path: path.to_owned(),
			admin: admin.clone(),
			target_created,
			owned_entries: vec![OwnedWorktreeEntry::File {
				parent: Arc::clone(&owned_root),
				name:   OsString::from(".git"),
				id:     git_id,
			}],
			armed: true,
		};
		use std::io::Write as _;
		writeln!(git_file, "gitdir: {}", admin.display())?;
		drop(git_file);
		fs::write(admin.join("gitdir"), format!("{}\n", path.join(".git").display()))?;
		fs::write(admin.join("commondir"), "../..\n")?;
		let head = if detach {
			id.to_hex().to_string()
		} else {
			let full = if ref_name.starts_with("refs/heads/") {
				ref_name.to_owned()
			} else {
				format!("refs/heads/{ref_name}")
			};
			if branch_is_checked_out(&self.info().common_dir, &full) {
				return Err(Error::backend(
					"git worktree add",
					format!("'{full}' is already checked out"),
				));
			}
			if repo
				.try_find_reference(&full)
				.map_err(|e| Error::backend("git worktree add", e))?
				.is_none()
			{
				update_reference(
					&repo,
					"git worktree add",
					full.as_str(),
					id,
					gix::refs::transaction::PreviousValue::MustNotExist,
					"branch: Created from worktree add",
					false,
				)?;
			}
			format!("ref: {full}")
		};
		fs::write(admin.join("HEAD"), format!("{head}\n"))?;
		let stage = StageGuard(claim_worktree_stage_dir(&admin)?);
		fs::write(stage.0.join(".git"), format!("gitdir: {}\n", admin.display()))?;
		fs::write(admin.join("gitdir"), format!("{}\n", stage.0.join(".git").display()))?;
		let staged = Self::require(&stage.0)?;
		let staged_repo = staged.gix()?;
		checkout_tree(&staged, &staged_repo, id, true)?;
		fs::write(admin.join("gitdir"), format!("{}\n", path.join(".git").display()))?;
		move_stage_tree(&stage.0, &owned_root, Path::new(""), &mut claim.owned_entries)?;
		claim.armed = false;
		Ok(())
	}

	/// Remove a linked worktree, returning false when dirty and not forced.
	///
	/// Refuses paths that are not a linked worktree registered to this
	/// repository's common directory: the primary checkout, a foreign
	/// worktree, or an arbitrary directory must never be deleted.
	pub fn worktree_remove(&self, path: &Path, force: bool) -> Result<bool> {
		let target = fs::canonicalize(path).unwrap_or_else(|_| normalize_path(path));
		let primary_root = self.primary_root();
		let primary =
			fs::canonicalize(&primary_root).unwrap_or_else(|_| normalize_path(&primary_root));
		if target == primary {
			return Err(Error::backend(
				"git worktree remove",
				"refusing to remove the primary checkout",
			));
		}
		let registered = self.worktrees()?.into_iter().any(|entry| {
			fs::canonicalize(&entry.path).unwrap_or_else(|_| normalize_path(&entry.path)) == target
		});
		if !registered {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} is not a linked worktree of this repository", path.display()),
			));
		}
		let Some(linked) = Self::discover(path)? else {
			return Ok(false);
		};
		if !linked.is_linked_worktree() {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} is not a linked worktree checkout", path.display()),
			));
		}
		let common = fs::canonicalize(&self.info().common_dir)
			.unwrap_or_else(|_| normalize_path(&self.info().common_dir));
		let linked_common = fs::canonicalize(&linked.info().common_dir)
			.unwrap_or_else(|_| normalize_path(&linked.info().common_dir));
		if common != linked_common {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} belongs to a different repository", path.display()),
			));
		}
		let admin_root = normalize_path(&self.info().common_dir.join("worktrees"));
		let admin = normalize_path(&linked.info().git_dir);
		if admin == admin_root || !admin.starts_with(&admin_root) {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} has no worktree administration directory", path.display()),
			));
		}
		let meta = fs::symlink_metadata(path)?;
		if meta.file_type().is_symlink() || !meta.is_dir() {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} is not a real directory", path.display()),
			));
		}
		let admin_meta = fs::symlink_metadata(&admin)?;
		if admin_meta.file_type().is_symlink() || !admin_meta.is_dir() {
			return Err(Error::backend(
				"git worktree remove",
				format!("{} is not a real administration directory", admin.display()),
			));
		}
		if !force && tracked_worktree_dirty(&linked)? {
			return Ok(false);
		}
		fs::remove_dir_all(path)?;
		fs::remove_dir_all(admin)?;
		Ok(true)
	}

	/// Prune linked-worktree administration entries whose back-reference
	/// vanished.
	pub fn worktree_prune(&self) -> Result<()> {
		let root = self.info().common_dir.join("worktrees");
		let Ok(entries) = fs::read_dir(&root) else {
			return Ok(());
		};
		for entry in entries {
			let entry = entry?;
			let back = fs::read_to_string(entry.path().join("gitdir")).unwrap_or_default();
			if back.trim().is_empty() || !Path::new(back.trim()).exists() {
				fs::remove_dir_all(entry.path())?;
			}
		}
		Ok(())
	}
}

fn run_commit_hook(
	repository: &GitRepo,
	repo: &gix::Repository,
	name: &str,
	args: &[&OsStr],
) -> Result<()> {
	let hooks_dir = repo
		.config_snapshot()
		.string("core.hooksPath")
		.map(|value| PathBuf::from(value.to_str_lossy().into_owned()))
		.map_or_else(
			|| repository.info().git_dir.join("hooks"),
			|path| {
				if path.is_absolute() {
					path
				} else {
					repository.root().join(path)
				}
			},
		);
	let hook = hooks_dir.join(name);
	if !hook_is_executable(&hook)? {
		return Ok(());
	}
	let mut command = Command::new(&hook);
	command
		.args(args)
		.current_dir(repository.root())
		.env("GIT_DIR", &repository.info().git_dir)
		.env("GIT_WORK_TREE", repository.root())
		.env("GIT_TERMINAL_PROMPT", "0")
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped());
	// Own process group: a hook that outlives the deadline (and anything it
	// spawned) is signalled as a group, never the harness.
	pi_sys::process::configure_new_process_group_std(&mut command);
	let mut child = command.spawn().map_err(|err| Error::Cli {
		command:   format!("git commit ({name} hook)"),
		exit_code: 1,
		stdout:    String::new(),
		stderr:    err.to_string(),
	})?;
	// Drain both pipes from this thread while polling the hook: a hook that
	// fills a pipe buffer before exiting must not deadlock, and a descendant
	// that escaped the process group cannot pin a reader thread or FD — the
	// drain owns both handles and drops them on every exit path.
	let stdout = child
		.stdout
		.take()
		.ok_or_else(|| Error::backend("git commit hook", "stdout pipe missing"))?;
	let stderr = child
		.stderr
		.take()
		.ok_or_else(|| Error::backend("git commit hook", "stderr pipe missing"))?;
	let mut drain = match pi_sys::process::PipeDrain::new(stdout, stderr, OUTPUT_LIMIT_BYTES) {
		Ok(drain) => drain,
		Err(err) => {
			terminate_sync(&mut child);
			let _ = child.wait();
			return Err(Error::Io(err));
		},
	};
	let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
	let mut status = None;
	let mut exit_deadline = deadline;
	loop {
		if status.is_none() {
			match child.try_wait() {
				Ok(Some(done)) => {
					exit_deadline = std::time::Instant::now() + HOOK_EXIT_GRACE;
					status = Some(done);
				},
				Ok(None) => {},
				Err(err) => {
					terminate_sync(&mut child);
					return Err(Error::Io(err));
				},
			}
		}
		let eof = match drain.poll(std::time::Duration::from_millis(10)) {
			Ok(eof) => eof,
			Err(err) => {
				terminate_sync(&mut child);
				let _ = child.wait();
				return Err(Error::Io(err));
			},
		};
		if status.is_some() && eof {
			break;
		}
		let now = std::time::Instant::now();
		if now >= deadline || (status.is_some() && now >= exit_deadline) {
			terminate_sync(&mut child);
			let _ = child.wait();
			return Err(Error::CliTimeout { command: format!("git commit ({name} hook)") });
		}
		if eof {
			// Pipes closed but the hook is still running: wait for its exit
			// without burning a core.
			std::thread::sleep(std::time::Duration::from_millis(10));
		}
	}
	let status = status.expect("hook exit breaks the drain loop with a status");
	let (stdout, stderr, stdout_truncated, stderr_truncated) = drain.into_buffers();
	let mut stdout = String::from_utf8_lossy(&stdout).into_owned();
	if stdout_truncated {
		stdout.push_str(TRUNCATION_MARKER);
	}
	let mut stderr = String::from_utf8_lossy(&stderr).into_owned();
	if stderr_truncated {
		stderr.push_str(TRUNCATION_MARKER);
	}
	if status.success() {
		return Ok(());
	}
	Err(Error::Cli {
		command: format!("git commit ({name} hook)"),
		exit_code: status.code().unwrap_or(1),
		stdout,
		stderr,
	})
}

fn hook_is_executable(path: &Path) -> Result<bool> {
	let metadata = match fs::metadata(path) {
		Ok(metadata) => metadata,
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
		Err(err) => return Err(err.into()),
	};
	if !metadata.is_file() {
		return Ok(false);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		Ok(metadata.permissions().mode() & 0o111 != 0)
	}
	#[cfg(not(unix))]
	{
		Ok(true)
	}
}

fn read_optional_file(path: &Path) -> Result<Option<Vec<u8>>> {
	match fs::read(path) {
		Ok(bytes) => Ok(Some(bytes)),
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(err) => Err(err.into()),
	}
}

/// Sever a copied linked worktree from its source metadata without copying
/// objects.
pub fn detach_git_dir(
	worktree_root: &Path,
	source_common_dir: &Path,
) -> Result<DetachGitDirResult> {
	let git_entry = worktree_root.join(".git");
	let meta = match fs::symlink_metadata(&git_entry) {
		Ok(meta) => meta,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DetachGitDirResult::NoGit),
		Err(e) => return Err(e.into()),
	};
	let source_common =
		fs::canonicalize(source_common_dir).unwrap_or_else(|_| normalize_path(source_common_dir));
	let original = GitRepo::require(worktree_root)?;
	let iso_common = fs::canonicalize(&original.info().common_dir)
		.unwrap_or_else(|_| normalize_path(&original.info().common_dir));
	if iso_common != source_common {
		return Ok(DetachGitDirResult::Independent);
	}
	let repo = original.gix()?;
	let head = read_optional_file(&original.info().head_path)?;
	let index = read_optional_file(&original.info().git_dir.join("index"))?;
	let refs = snapshot_refs(&repo)?;
	let config_values = [
		"user.name",
		"user.email",
		"core.fileMode",
		"core.splitIndex",
		"core.sparseCheckout",
		"core.sparseCheckoutCone",
	]
	.into_iter()
	.filter_map(|key| {
		repo
			.config_snapshot()
			.string(key)
			.map(|v| (key, v.to_str_lossy().into_owned()))
	})
	.collect::<Vec<_>>();
	let shared = copy_named_files(&original.info().git_dir, "sharedindex.")?;
	let sparse = read_optional_file(&original.info().git_dir.join("info/sparse-checkout"))?;
	let shallow = read_optional_file(&source_common.join("shallow"))?;
	let own_admin = if meta.is_file() {
		registered_admin(&git_entry)?
	} else {
		None
	};
	if meta.is_dir() {
		fs::remove_dir_all(&git_entry)?;
	} else {
		fs::remove_file(&git_entry)?;
	}
	if let Some(admin) = own_admin {
		fs::remove_dir_all(admin)?;
	}
	gix::init(worktree_root).map_err(|e| Error::backend("git init", e))?;
	let objects_info = git_entry.join("objects/info");
	fs::create_dir_all(&objects_info)?;
	let mut alternates = vec![source_common.join("objects")];
	if let Ok(chained) = fs::read_to_string(source_common.join("objects/info/alternates")) {
		for line in chained
			.lines()
			.map(str::trim)
			.filter(|line| !line.is_empty())
		{
			let path = Path::new(line);
			alternates.push(if path.is_absolute() {
				path.to_owned()
			} else {
				source_common.join("objects").join(path)
			});
		}
	}
	let alternate_text = alternates
		.iter()
		.map(|p| p.to_string_lossy())
		.collect::<Vec<_>>()
		.join("\n")
		+ "\n";
	fs::write(objects_info.join("alternates"), alternate_text)?;
	for (name, target) in refs {
		write_loose_ref(&git_entry, &name, &target)?;
	}
	if let Some(head) = head {
		fs::write(git_entry.join("HEAD"), head)?;
	}
	for (key, value) in config_values {
		set_config_file(&git_entry.join("config"), key, &value)?;
	}
	if let Some(bytes) = shallow {
		fs::write(git_entry.join("shallow"), bytes)?;
	}
	if let Some(bytes) = sparse {
		fs::create_dir_all(git_entry.join("info"))?;
		fs::write(git_entry.join("info/sparse-checkout"), bytes)?;
	}
	for (name, bytes) in shared {
		fs::write(git_entry.join(name), bytes)?;
	}
	if let Some(bytes) = index {
		fs::write(git_entry.join("index"), bytes)?;
	} else if let Ok(detached) = GitRepo::require(worktree_root)
		&& resolve_commit(&detached.gix()?, "HEAD").is_ok()
	{
		detached.read_tree("HEAD", None)?;
	}
	Ok(DetachGitDirResult::Detached)
}

fn resolve_commit(repo: &gix::Repository, spec: &str) -> Result<gix::hash::ObjectId> {
	let id = repo
		.rev_parse_single(spec)
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })?;
	let object = id
		.object()
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })?;
	object
		.peel_to_commit()
		.map(|commit| commit.id)
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })
}

fn resolve_tree(repo: &gix::Repository, spec: &str) -> Result<gix::hash::ObjectId> {
	let id = repo
		.rev_parse_single(spec)
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })?;
	let object = id
		.object()
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })?;
	object
		.peel_to_tree()
		.map(|tree| tree.id)
		.map_err(|_| Error::ObjectNotFound { spec: spec.to_owned() })
}

fn commit_tree(repo: &gix::Repository, id: &gix::hash::ObjectId) -> Result<gix::hash::ObjectId> {
	let commit = repo
		.find_commit(*id)
		.map_err(|e| Error::backend("git commit", e))?;
	commit
		.tree_id()
		.map(|id| id.detach())
		.map_err(|e| Error::backend("git commit", e))
}

fn head_tree(repo: &gix::Repository) -> Result<Option<gix::hash::ObjectId>> {
	match repo
		.head()
		.map_err(|e| Error::backend("git reset", e))?
		.try_peel_to_id()
		.map_err(|e| Error::backend("git reset", e))?
	{
		Some(id) => Ok(Some(
			id.object()
				.map_err(|e| Error::backend("git reset", e))?
				.peel_to_commit()
				.map_err(|e| Error::backend("git reset", e))?
				.tree_id()
				.map_err(|e| Error::backend("git reset", e))?
				.detach(),
		)),
		None => Ok(None),
	}
}

fn index_for_tree(
	repo: &gix::Repository,
	tree: Option<&gix::hash::ObjectId>,
) -> Result<gix::index::File> {
	match tree {
		Some(tree) => repo
			.index_from_tree(tree)
			.map_err(|e| Error::backend("git index", e)),
		None => Ok(gix::index::File::from_state(
			gix::index::State::new(repo.object_hash()),
			repo.index_path(),
		)),
	}
}

fn collect_stage_paths(root: &Path, files: &[String]) -> Result<BTreeSet<String>> {
	let ignores = load_ignore_patterns(root);
	let mut candidates = Vec::new();
	if files.is_empty() {
		walk_files(root, root, &mut candidates)?;
	} else {
		for item in files {
			let path = root.join(item);
			if path.is_dir() {
				walk_files(root, &path, &mut candidates)?;
			} else if path.exists() || fs::symlink_metadata(&path).is_ok() {
				candidates.push(item.replace('\\', "/"));
			}
		}
	}
	Ok(candidates
		.into_iter()
		.filter(|path| !is_ignored(path, &ignores))
		.collect())
}

fn stage_one(
	repo: &gix::Repository,
	root: &Path,
	index: &mut gix::index::File,
	path: &str,
) -> Result<()> {
	let full = root.join(path);
	let metadata = fs::symlink_metadata(&full)?;
	let (data, mode) = if metadata.file_type().is_symlink() {
		(
			fs::read_link(&full)?
				.to_string_lossy()
				.into_owned()
				.into_bytes(),
			gix::index::entry::Mode::SYMLINK,
		)
	} else {
		let mode = if is_executable(&metadata) {
			gix::index::entry::Mode::FILE_EXECUTABLE
		} else {
			gix::index::entry::Mode::FILE
		};
		(fs::read(&full)?, mode)
	};
	let id = repo
		.write_blob(&data)
		.map_err(|e| Error::backend("git add", e))?
		.detach();
	index.remove_entries(|_, p, _| p == path.as_bytes().as_bstr());
	index.dangerously_push_entry(
		Default::default(),
		id,
		gix::index::entry::Flags::empty(),
		mode,
		path.as_bytes().as_bstr(),
	);
	Ok(())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
	use std::os::unix::fs::PermissionsExt;
	meta.permissions().mode() & 0o111 != 0
}
#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
	false
}

fn copy_index_paths(dest: &mut gix::index::File, source: &gix::index::File, files: &[String]) {
	let all = files.is_empty();
	dest.remove_entries(|_, path, _| {
		all || files
			.iter()
			.any(|wanted| path_matches(&path.to_str_lossy(), wanted))
	});
	for entry in source.entries() {
		let path = entry.path(source);
		if all
			|| files
				.iter()
				.any(|wanted| path_matches(&path.to_str_lossy(), wanted))
		{
			dest.dangerously_push_entry(entry.stat, entry.id, entry.flags, entry.mode, path);
		}
	}
	dest.sort_entries();
}

#[derive(Default)]
struct TreeNode {
	files: Vec<(BString, gix::index::entry::Mode, gix::hash::ObjectId)>,
	dirs:  BTreeMap<BString, Self>,
}

fn write_index_tree(
	repo: &gix::Repository,
	index: &gix::index::File,
) -> Result<gix::hash::ObjectId> {
	let mut root = TreeNode::default();
	for entry in index
		.entries()
		.iter()
		.filter(|e| e.stage() == gix::index::entry::Stage::Unconflicted)
	{
		let parts: Vec<&[u8]> = entry.path(index).split(|b| *b == b'/').collect();
		let mut node = &mut root;
		for part in &parts[..parts.len().saturating_sub(1)] {
			node = node.dirs.entry(BString::from(*part)).or_default();
		}
		if let Some(name) = parts.last() {
			node
				.files
				.push((BString::from(*name), entry.mode, entry.id));
		}
	}
	write_tree_node(repo, root)
}

/// Build and write a tree from flat `(path, mode, oid)` entries.
pub(crate) fn write_tree_from_files(
	repo: &gix::Repository,
	files: &[(String, gix::index::entry::Mode, gix::hash::ObjectId)],
) -> Result<gix::hash::ObjectId> {
	let mut root = TreeNode::default();
	for (path, mode, oid) in files {
		let parts: Vec<&str> = path.split('/').collect();
		let mut node = &mut root;
		for part in &parts[..parts.len().saturating_sub(1)] {
			node = node.dirs.entry(BString::from(part.as_bytes())).or_default();
		}
		if let Some(name) = parts.last() {
			node
				.files
				.push((BString::from(name.as_bytes()), *mode, *oid));
		}
	}
	write_tree_node(repo, root)
}

fn write_tree_node(repo: &gix::Repository, node: TreeNode) -> Result<gix::hash::ObjectId> {
	let mut entries = Vec::with_capacity(node.files.len() + node.dirs.len());
	for (name, mode, oid) in node.files {
		let mode = gix::objs::tree::EntryMode::try_from(mode.bits())
			.map_err(|m| Error::backend("git write-tree", format!("invalid mode {m:o}")))?;
		entries.push(gix::objs::tree::Entry { mode, filename: name, oid });
	}
	for (name, child) in node.dirs {
		entries.push(gix::objs::tree::Entry {
			mode:     gix::objs::tree::EntryKind::Tree.into(),
			filename: name,
			oid:      write_tree_node(repo, child)?,
		});
	}
	entries.sort();
	repo
		.write_object(&gix::objs::Tree { entries })
		.map(|id| id.detach())
		.map_err(|e| Error::backend("git write-tree", e))
}

pub(crate) fn checkpoint_ref(session: &str, turn_seq: u64) -> Result<String> {
	validate_checkpoint_session(session)?;
	Ok(format!("{CHECKPOINT_REF_PREFIX}{session}/{turn_seq}"))
}

/// Validate a session label as a single safe git ref path component.
pub(crate) fn validate_checkpoint_session(session: &str) -> Result<()> {
	let unsafe_char = |ch: char| {
		ch.is_control()
			|| ch.is_whitespace()
			|| matches!(ch, '/' | '\\' | '~' | '^' | ':' | '?' | '*' | '[' | '@' | '{')
	};
	let invalid = session.is_empty()
		|| session.starts_with(['-', '.'])
		|| session.ends_with('.')
		|| session.ends_with(".lock")
		|| session.contains("..")
		|| session.chars().any(unsafe_char);
	if invalid {
		return Err(Error::backend(
			"git checkpoint",
			format!("invalid checkpoint session label: {session:?}"),
		));
	}
	Ok(())
}

pub(crate) fn validate_checkpoint_token(token: &str) -> Result<()> {
	let invalid =
		|| Error::backend("git checkpoint", format!("invalid checkpoint token: {token:?}"));
	let Some(rest) = token.strip_prefix(CHECKPOINT_REF_PREFIX) else {
		return Err(invalid());
	};
	let mut segments = rest.split('/');
	let (Some(session), Some(turn_seq), None) = (segments.next(), segments.next(), segments.next())
	else {
		return Err(invalid());
	};
	validate_checkpoint_session(session)?;
	let valid_seq = !turn_seq.is_empty() && turn_seq.bytes().all(|byte| byte.is_ascii_digit());
	if !valid_seq {
		return Err(invalid());
	}
	Ok(())
}

fn write_checkpoint_ref(common_dir: &Path, token: &str, tree: gix::hash::ObjectId) -> Result<()> {
	write_loose_ref(common_dir, token, &gix::refs::Target::Object(tree))
}

fn read_checkpoint_tree(
	_owner: &GitRepo,
	repo: &gix::Repository,
	token: &str,
) -> Result<gix::hash::ObjectId> {
	validate_checkpoint_token(token)?;
	let mut reference = repo
		.try_find_reference(token)
		.map_err(|err| Error::backend("git checkpoint", err))?
		.ok_or_else(|| {
			Error::backend("git checkpoint", format!("checkpoint {token} is unavailable"))
		})?;
	let id = reference
		.peel_to_id()
		.map_err(|err| Error::backend("git checkpoint", err))?
		.detach();
	resolve_tree(repo, &id.to_hex().to_string())
}

/// Build a tree from the tracked path set in the real index refreshed with
/// current worktree contents. The real index file is only read.
fn capture_worktree_tree(owner: &GitRepo, repo: &gix::Repository) -> Result<gix::hash::ObjectId> {
	let mut index = repo
		.index_or_load_from_head_or_empty()
		.map_err(|err| Error::backend("git checkpoint", err))?
		.into_owned();
	if index
		.entries()
		.iter()
		.any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
	{
		return Err(Error::backend(
			"git checkpoint",
			"cannot checkpoint a worktree with unmerged index entries",
		));
	}
	let tracked: Vec<(String, gix::index::entry::Mode)> = index
		.entries()
		.iter()
		.filter(|entry| entry.stage() == gix::index::entry::Stage::Unconflicted)
		.map(|entry| (entry.path(&index).to_str_lossy().into_owned(), entry.mode))
		.collect();
	for (path, mode) in tracked {
		// Gitlink entries record a submodule commit; there is no worktree blob.
		if mode == gix::index::entry::Mode::COMMIT {
			continue;
		}
		let full = owner.root().join(&path);
		let present = fs::symlink_metadata(&full)
			.is_ok_and(|meta| meta.file_type().is_file() || meta.file_type().is_symlink());
		if present {
			stage_one(repo, owner.root(), &mut index, &path)?;
		} else {
			index.remove_entries(|_, candidate, _| candidate == path.as_bytes().as_bstr());
		}
	}
	index.sort_entries();
	write_index_tree(repo, &index)
}

/// Remove worktree files for tracked paths absent from the checkpoint tree.
/// Untracked paths are not in the real index and are never removed.
fn remove_checkpoint_extras(
	owner: &GitRepo,
	repo: &gix::Repository,
	target: &gix::index::File,
) -> Result<()> {
	let target_paths: BTreeSet<String> = target
		.entries()
		.iter()
		.map(|entry| entry.path(target).to_str_lossy().into_owned())
		.collect();
	let current = repo
		.index_or_load_from_head_or_empty()
		.map_err(|err| Error::backend("git checkpoint", err))?
		.into_owned();
	let mut removals = Vec::new();
	for entry in current.entries() {
		if entry.stage() != gix::index::entry::Stage::Unconflicted
			|| entry.mode == gix::index::entry::Mode::COMMIT
		{
			continue;
		}
		let path = entry.path(&current).to_str_lossy().into_owned();
		if !target_paths.contains(&path) {
			removals.push(path);
		}
	}
	for path in removals {
		reject_checkout_symlink_ancestors(owner.root(), &path)?;
		let full = owner.root().join(&path);
		match fs::symlink_metadata(&full) {
			Ok(meta) if meta.file_type().is_file() || meta.file_type().is_symlink() => {
				fs::remove_file(&full)?;
			},
			Ok(_) => {},
			Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
			Err(err) => return Err(err.into()),
		}
	}
	Ok(())
}

fn resolve_checkout_target(
	repo: &gix::Repository,
	rev: &str,
) -> Result<(gix::hash::ObjectId, Option<String>)> {
	let branch = if rev.starts_with("refs/heads/") {
		Some(rev.to_owned())
	} else {
		let full = format!("refs/heads/{rev}");
		repo
			.try_find_reference(&full)
			.map_err(|e| Error::backend("git checkout", e))?
			.map(|_| full)
	};
	Ok((resolve_commit(repo, branch.as_deref().unwrap_or(rev))?, branch))
}

fn checkout_tree(
	owner: &GitRepo,
	repo: &gix::Repository,
	commit: gix::hash::ObjectId,
	overwrite: bool,
) -> Result<()> {
	let tree = commit_tree(repo, &commit)?;
	let mut target = repo
		.index_from_tree(&tree)
		.map_err(|e| Error::backend("git checkout", e))?;
	let current = repo
		.index_or_load_from_head_or_empty()
		.map_err(|e| Error::backend("git checkout", e))?
		.into_owned();
	let conflicts = checkout_conflicts(owner.root(), repo, &current, &target)?;
	if !overwrite && !conflicts.is_empty() {
		return Err(Error::Conflict { paths: conflicts });
	}
	let mut collisions = Vec::new();
	for entry in target.entries() {
		let path = entry.path(&target).to_str_lossy().into_owned();
		if current.entry_by_path(path.as_bytes().as_bstr()).is_none()
			&& fs::symlink_metadata(owner.root().join(&path)).is_ok()
		{
			collisions.push(path);
		}
	}
	if !collisions.is_empty() {
		return Err(Error::Conflict { paths: collisions });
	}
	let target_paths: BTreeSet<String> = target
		.entries()
		.iter()
		.map(|e| e.path(&target).to_str_lossy().into_owned())
		.collect();
	for entry in current.entries() {
		let path = entry.path(&current).to_str_lossy();
		if !target_paths.contains(path.as_ref()) {
			// Never delete through a symlinked ancestor: without
			// this check a planted link would turn the removal
			// into deleting a file outside the checkout root.
			reject_checkout_symlink_ancestors(owner.root(), path.as_ref())?;
			let full = owner.root().join(path.as_ref());
			if full.is_file() || fs::symlink_metadata(&full).is_ok() {
				fs::remove_file(full)?;
			}
		}
	}
	let mut opts = repo
		.checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
		.map_err(|e| Error::backend("git checkout", e))?;
	opts.overwrite_existing = true;
	let progress = gix::progress::Discard;
	let interrupt = std::sync::atomic::AtomicBool::new(false);
	gix::worktree::state::checkout(
		&mut target,
		owner.root(),
		repo
			.objects
			.clone()
			.into_arc()
			.map_err(|e| Error::backend("git checkout", e))?,
		&progress,
		&progress,
		&interrupt,
		opts,
	)
	.map_err(|e| Error::backend("git checkout", e))?;
	target
		.write(INDEX_WRITE, INDEX_SHARED_PERMISSIONS)
		.map_err(|e| Error::backend("git checkout", e))
}

fn checkout_conflicts(
	root: &Path,
	repo: &gix::Repository,
	current: &gix::index::File,
	target: &gix::index::File,
) -> Result<Vec<String>> {
	let mut conflicts = Vec::new();
	for entry in current.entries() {
		let path = entry.path(current).to_str_lossy().into_owned();
		let target_entry = target.entry_by_path(path.as_bytes().as_bstr());
		if target_entry.is_some_and(|e| e.id == entry.id && e.mode == entry.mode) {
			continue;
		}
		if worktree_id(repo, &root.join(&path), entry.mode)? != Some(entry.id) {
			conflicts.push(path);
		}
	}
	conflicts.sort();
	conflicts.dedup();
	Ok(conflicts)
}

fn worktree_id(
	repo: &gix::Repository,
	path: &Path,
	mode: gix::index::entry::Mode,
) -> Result<Option<gix::hash::ObjectId>> {
	if !path.exists() && fs::symlink_metadata(path).is_err() {
		return Ok(None);
	}
	let data = if mode == gix::index::entry::Mode::SYMLINK {
		fs::read_link(path)?
			.to_string_lossy()
			.into_owned()
			.into_bytes()
	} else {
		fs::read(path)?
	};
	Ok(Some(
		gix::objs::compute_hash(repo.object_hash(), gix::objs::Kind::Blob, &data)
			.map_err(|e| Error::backend("git checkout", e))?,
	))
}

fn write_head(path: &Path, symbolic: Option<&str>, id: gix::hash::ObjectId) -> Result<()> {
	fs::write(path, match symbolic {
		Some(name) => format!("ref: {name}\n"),
		None => format!("{}\n", id.to_hex()),
	})?;
	Ok(())
}

fn update_current_head(repo: &gix::Repository, path: &Path, id: gix::hash::ObjectId) -> Result<()> {
	let content = fs::read_to_string(path).unwrap_or_default();
	if let Some(name) = content.trim().strip_prefix("ref: ") {
		update_reference(
			repo,
			"git reset",
			name,
			id,
			gix::refs::transaction::PreviousValue::Any,
			"reset: moving to target",
			false,
		)?;
	} else {
		fs::write(path, format!("{}\n", id.to_hex()))?;
	}
	Ok(())
}

pub(crate) fn restore_index_paths(
	root: &Path,
	repo: &gix::Repository,
	index: &gix::index::File,
	files: &[String],
) -> Result<()> {
	use gix::index::entry::Mode;

	for entry in index.entries() {
		let path = entry.path(index).to_str_lossy();
		if !files.is_empty() && !files.iter().any(|wanted| path_matches(&path, wanted)) {
			continue;
		}
		// Gitlinks have no blob content; leave submodule checkouts alone.
		if entry.mode == Mode::COMMIT {
			continue;
		}
		let object = repo
			.find_object(entry.id)
			.map_err(|e| Error::backend("git restore", e))?;
		let blob = object
			.try_into_blob()
			.map_err(|e| Error::backend("git restore", e))?;
		reject_checkout_symlink_ancestors(root, &path)?;
		let full = root.join(path.as_ref());
		if let Some(parent) = full.parent() {
			fs::create_dir_all(parent)?;
		}
		// Never follow an existing symlink (or overwrite a directory) at the
		// checkout path: replace the entry before materializing the new type.
		remove_checkout_path(&full)?;
		if entry.mode == Mode::SYMLINK {
			#[cfg(unix)]
			{
				use std::os::unix::{ffi::OsStrExt, fs::symlink};
				symlink(std::ffi::OsStr::from_bytes(&blob.data), &full)?;
			}
			#[cfg(not(unix))]
			fs::write(&full, &blob.data)?;
			continue;
		}
		fs::write(&full, &blob.data)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = if entry.mode == Mode::FILE_EXECUTABLE {
				0o755
			} else {
				0o644
			};
			fs::set_permissions(&full, fs::Permissions::from_mode(mode))?;
		}
	}
	Ok(())
}

/// Reject checkout paths whose parent components traverse a symlink: restore
/// may replace the final entry, but must never write through a link outside the
/// checkout root.
pub(crate) fn reject_checkout_symlink_ancestors(root: &Path, path: &str) -> Result<()> {
	let mut current = root.to_owned();
	let mut components = Path::new(path).components().peekable();
	while let Some(component) = components.next() {
		if components.peek().is_none() {
			break;
		}
		current.push(component);
		if fs::symlink_metadata(&current).is_ok_and(|meta| meta.file_type().is_symlink()) {
			return Err(Error::backend(
				"git restore",
				format!("symlink path component in checkout path: {path}"),
			));
		}
	}
	Ok(())
}

/// Remove an existing checkout entry without following symlinks or deleting a
/// directory tree.
fn remove_checkout_path(path: &Path) -> Result<()> {
	match fs::symlink_metadata(path) {
		Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Err(Error::backend(
			"git restore",
			format!("refusing to replace directory {}", path.display()),
		)),
		Ok(_) => {
			fs::remove_file(path)?;
			Ok(())
		},
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(err) => Err(err.into()),
	}
}

/// A nested repository or submodule boundary: never descend into it during
/// `clean`, and never remove its `.git` metadata.
fn is_nested_repo(root: &Path, path: &Path) -> bool {
	path != root && fs::symlink_metadata(path.join(".git")).is_ok()
}

fn path_matches(path: &str, wanted: &str) -> bool {
	let wanted = wanted.trim_end_matches('/');
	path == wanted
		|| path
			.strip_prefix(wanted)
			.is_some_and(|r| r.starts_with('/'))
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let path = entry.path();
		if path == root.join(".git") || is_nested_repo(root, &path) {
			continue;
		}
		let kind = entry.file_type()?;
		if kind.is_dir() {
			walk_files(root, &path, out)?;
		} else {
			out.push(
				path
					.strip_prefix(root)
					.map_err(|e| Error::backend("git walk", e))?
					.to_string_lossy()
					.replace('\\', "/"),
			);
		}
	}
	Ok(())
}

fn load_ignore_patterns(root: &Path) -> Vec<IgnoreRule> {
	let mut rules = Vec::new();
	// `.git/info/exclude` has lower precedence than any
	// `.gitignore`; deeper `.gitignore` files override
	// shallower ones. Appending parents before children (and
	// exclude before the root `.gitignore`) preserves that
	// order, since the last matching rule wins.
	if let Ok(bytes) = fs::read(root.join(".git/info/exclude")) {
		rules.extend(super::shadow::parse_gitignore(&String::from_utf8_lossy(&bytes), ""));
	}
	collect_ignore_rules(root, root, "", &mut rules);
	rules
}

/// Collect `.gitignore` rules from `dir` and every directory below
/// it, each scoped to the directory that declared it, so a nested
/// `.gitignore` protects (or exposes) only its own subtree. Nested
/// repositories are a boundary, exactly as in `walk_files`.
fn collect_ignore_rules(root: &Path, dir: &Path, rel_dir: &str, rules: &mut Vec<IgnoreRule>) {
	let ignore_file = dir.join(".gitignore");
	if fs::symlink_metadata(&ignore_file).is_ok_and(|meta| meta.file_type().is_file())
		&& let Ok(bytes) = fs::read(&ignore_file)
	{
		let base = if rel_dir.is_empty() {
			String::new()
		} else {
			format!("{rel_dir}/")
		};
		rules.extend(super::shadow::parse_gitignore(&String::from_utf8_lossy(&bytes), &base));
	}
	let Ok(entries) = fs::read_dir(dir) else {
		return;
	};
	for entry in entries.flatten() {
		let Ok(kind) = entry.file_type() else {
			continue;
		};
		if !kind.is_dir() {
			continue;
		}
		let path = entry.path();
		if path == root.join(".git") || is_nested_repo(root, &path) {
			continue;
		}
		let name = entry.file_name().to_string_lossy().into_owned();
		let rel = if rel_dir.is_empty() {
			name
		} else {
			format!("{rel_dir}/{name}")
		};
		// Git never re-includes paths inside an excluded directory, so
		// a `.gitignore` inside an ignored directory (e.g. `!keep.txt`
		// under a root `sub/` exclusion) must not be consulted — and
		// an ignored subtree (target/, node_modules/) is skipped whole.
		if super::shadow::is_ignored(&rel, rules, true) {
			continue;
		}
		collect_ignore_rules(root, &path, &rel, rules);
	}
}

fn is_ignored(path: &str, patterns: &[IgnoreRule]) -> bool {
	super::shadow::is_ignored(path, patterns, false)
}

fn remove_empty_dirs(root: &Path, dir: &Path) -> Result<bool> {
	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let path = entry.path();
		// `Path::is_dir` follows symlinks; use the dirent type so an empty
		// symlinked directory is never traversed or removed.
		if entry.file_type()?.is_dir() && path != root.join(".git") && !is_nested_repo(root, &path) {
			remove_empty_dirs(root, &path)?;
		}
	}
	let empty = dir != root && fs::read_dir(dir)?.next().is_none();
	if empty {
		fs::remove_dir(dir)?;
	}
	Ok(empty)
}

fn set_config_file(path: &Path, key: &str, value: &str) -> Result<()> {
	let mut config = if path.exists() {
		gix::config::File::from_path_no_includes(path.to_owned(), gix::config::Source::Local)
			.map_err(|e| Error::backend("git config", e))?
	} else {
		gix::config::File::default()
	};
	config
		.set_raw_value(key, value)
		.map_err(|e| Error::backend("git config", e))?;
	let mut bytes = Vec::new();
	config.write_to(&mut bytes)?;
	// Atomic replace via temp file + fsync + rename (the shadow
	// store's helper): a concurrent reader, or a crash mid-write,
	// must never observe a truncated `.git/config`.
	super::shadow::atomic_write(path, &bytes)?;
	Ok(())
}

/// Unwinds a partially created linked worktree when `worktree_add` fails.
///
/// The admin directory is authoritative for git's bookkeeping, so it is
/// removed outright; the target directory is returned to its prior state
/// (absent, or empty when the caller supplied an existing empty directory).
enum OwnedWorktreeEntry {
	File { parent: Arc<pi_sys::OwnedDir>, name: OsString, id: pi_sys::EntryId },
	Dir { parent: Arc<pi_sys::OwnedDir>, name: OsString, id: pi_sys::EntryId },
}

/// Only `worktree_add` disarms this on success; best-effort cleanup never
/// masks the original error.
struct WorktreeAddClaim {
	path:           PathBuf,
	admin:          PathBuf,
	target_created: bool,
	owned_entries:  Vec<OwnedWorktreeEntry>,
	armed:          bool,
}

impl Drop for WorktreeAddClaim {
	fn drop(&mut self) {
		if !self.armed {
			return;
		}
		let _ = fs::remove_dir_all(&self.admin);
		for entry in self.owned_entries.iter().rev() {
			match entry {
				OwnedWorktreeEntry::File { parent, name, id } => {
					let _ = parent.unlink_file_if_id(name, *id);
				},
				OwnedWorktreeEntry::Dir { parent, name, id } => {
					let _ = parent.rmdir_if_id(name, *id);
				},
			}
		}
		if self.target_created {
			let _ = fs::remove_dir(&self.path);
		}
	}
}

struct StageGuard(PathBuf);

impl Drop for StageGuard {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

fn claim_worktree_stage_dir(admin: &Path) -> Result<PathBuf> {
	let candidate = admin.join(".stage");
	fs::create_dir(&candidate)?;
	Ok(candidate)
}

fn move_stage_tree(
	src_root: &Path,
	dst_dir: &Arc<pi_sys::OwnedDir>,
	rel_dir: &Path,
	owned_entries: &mut Vec<OwnedWorktreeEntry>,
) -> Result<()> {
	let src_dir = if rel_dir.as_os_str().is_empty() {
		src_root.to_path_buf()
	} else {
		src_root.join(rel_dir)
	};
	for entry in fs::read_dir(&src_dir)? {
		let entry = entry?;
		let name = entry.file_name();
		let rel = if rel_dir.as_os_str().is_empty() {
			PathBuf::from(&name)
		} else {
			rel_dir.join(&name)
		};
		if rel == Path::new(".git") {
			continue;
		}
		let src = entry.path();
		let file_type = entry.file_type()?;
		if file_type.is_dir() {
			let (child_dir, created) = dst_dir.mkdir_and_open(&name)?;
			let child_dir = Arc::new(child_dir);
			if created {
				let id = child_dir.id()?;
				owned_entries.push(OwnedWorktreeEntry::Dir { parent: Arc::clone(dst_dir), name, id });
			}
			move_stage_tree(src_root, &child_dir, &rel, owned_entries)?;
			continue;
		}
		if file_type.is_symlink() {
			let src_id = pi_sys::EntryId::from_path_nofollow(&src)?;
			match dst_dir.link_from_path(&src, &name) {
				Ok(()) => owned_entries.push(OwnedWorktreeEntry::File {
					parent: Arc::clone(dst_dir),
					name,
					id: src_id,
				}),
				Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
					return Err(Error::backend(
						"git worktree add",
						"destination collided during worktree checkout",
					));
				},
				Err(_) => {
					return Err(Error::Unsupported {
						operation: "cross-filesystem symlink in worktree checkout".into(),
					});
				},
			}
			continue;
		}
		let src_id = pi_sys::EntryId::from_path_nofollow(&src)?;
		match dst_dir.link_from_path(&src, &name) {
			Ok(()) => owned_entries.push(OwnedWorktreeEntry::File {
				parent: Arc::clone(dst_dir),
				name,
				id: src_id,
			}),
			Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
				return Err(Error::backend(
					"git worktree add",
					"destination collided during worktree checkout",
				));
			},
			Err(_) => {
				let mut out = dst_dir.open_create_new(&name)?;
				let out_id = pi_sys::EntryId::from_file(&out)?;
				owned_entries.push(OwnedWorktreeEntry::File {
					parent: Arc::clone(dst_dir),
					name,
					id: out_id,
				});
				let mut input = fs::File::open(&src)?;
				std::io::copy(&mut input, &mut out)?;
				let perms = fs::metadata(&src)?.permissions();
				let _ = out.set_permissions(perms);
			},
		}
	}
	Ok(())
}
/// Atomically claim a fresh admin directory for a linked worktree.
///
/// Probing `exists()` before `create_dir_all` races: two concurrent adds that
/// share a basename can both observe the same free name and then write into
/// one admin directory, corrupting both worktrees. `create_dir` is the claim;
/// `AlreadyExists` only means another writer won that name, so the suffix
/// advances until a create succeeds.
fn claim_worktree_admin_dir(common: &Path, path: &Path) -> Result<PathBuf> {
	let base = path
		.file_name()
		.and_then(|s| s.to_str())
		.filter(|s| !s.is_empty())
		.unwrap_or("worktree");
	fs::create_dir_all(common.join("worktrees"))?;
	let mut n = 0u32;
	loop {
		let name = if n == 0 {
			base.to_owned()
		} else {
			format!("{base}{n}")
		};
		let admin = common.join("worktrees").join(&name);
		match fs::create_dir(&admin) {
			Ok(()) => return Ok(admin),
			Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
				n = n
					.checked_add(1)
					.ok_or_else(|| Error::backend("git worktree add", "no free worktree admin name"))?;
			},
			Err(err) => return Err(err.into()),
		}
	}
}

fn branch_is_checked_out(common: &Path, full_ref: &str) -> bool {
	let expected = format!("ref: {full_ref}");
	if fs::read_to_string(common.join("HEAD")).is_ok_and(|head| head.trim() == expected) {
		return true;
	}
	let Ok(entries) = fs::read_dir(common.join("worktrees")) else {
		return false;
	};
	entries.filter_map(std::result::Result::ok).any(|entry| {
		fs::read_to_string(entry.path().join("HEAD")).is_ok_and(|head| head.trim() == expected)
	})
}

fn tracked_worktree_dirty(repo: &GitRepo) -> Result<bool> {
	// Let git decide: its status covers staged changes (HEAD..index), worktree
	// edits, untracked files, nested repositories, submodules, and real
	// `.gitignore` anchoring. Fail closed when git cannot report.
	let args: Vec<String> = ["status", "--porcelain=v1", "--untracked-files=normal"]
		.into_iter()
		.map(str::to_owned)
		.collect();
	let output = super::cli::run_sync(repo.root(), &args, repo.git_bin())?.into_checked(&args)?;
	Ok(!output.stdout.trim().is_empty())
}

fn snapshot_refs(repo: &gix::Repository) -> Result<Vec<(String, gix::refs::Target)>> {
	let platform = repo
		.references()
		.map_err(|e| Error::backend("git detach", e))?;
	let iter = platform
		.all()
		.map_err(|e| Error::backend("git detach", e))?;
	let mut out = Vec::new();
	for reference in iter {
		let reference = reference.map_err(|e| Error::backend("git detach", e))?;
		let name = reference.name().as_bstr().to_str_lossy().into_owned();
		// Copy the ref target verbatim: peeling would turn annotated tags into
		// commit ids and symbolic refs into detached ones.
		out.push((name, reference.detach().target));
	}
	Ok(out)
}

fn copy_named_files(dir: &Path, prefix: &str) -> Result<Vec<(String, Vec<u8>)>> {
	let mut out = Vec::new();
	let Ok(entries) = fs::read_dir(dir) else {
		return Ok(out);
	};
	for entry in entries {
		let entry = entry?;
		let name = entry.file_name().to_string_lossy().into_owned();
		if name.starts_with(prefix) {
			out.push((name, fs::read(entry.path())?));
		}
	}
	Ok(out)
}

fn registered_admin(git_entry: &Path) -> Result<Option<PathBuf>> {
	let text = fs::read_to_string(git_entry)?;
	let Some(raw) = text.trim().strip_prefix("gitdir:") else {
		return Ok(None);
	};
	let admin = normalize_path(
		&git_entry
			.parent()
			.unwrap_or_else(|| Path::new("."))
			.join(raw.trim()),
	);
	let back = fs::read_to_string(admin.join("gitdir")).unwrap_or_default();
	let real_back =
		fs::canonicalize(back.trim()).unwrap_or_else(|_| normalize_path(Path::new(back.trim())));
	let real_entry = fs::canonicalize(git_entry).unwrap_or_else(|_| normalize_path(git_entry));
	Ok((real_back == real_entry).then_some(admin))
}

/// Atomic loose-ref write: take git's `<ref>.lock` exclusively
/// (`create_new`), write + `sync_all`, then rename the lock into place.
/// The lock is removed on any failure so a crashed/errored write never wedges
/// the ref; a pre-existing lock owned by another writer is left untouched.
pub(crate) fn write_loose_ref(
	git_dir: &Path,
	name: &str,
	target: &gix::refs::Target,
) -> Result<()> {
	let path = git_dir.join(name);
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	let mut lock_name = path
		.file_name()
		.map(OsStr::to_os_string)
		.unwrap_or_default();
	lock_name.push(".lock");
	let lock_path = path.with_file_name(lock_name);
	let content = match target {
		gix::refs::Target::Object(id) => format!("{}\n", id.to_hex()),
		gix::refs::Target::Symbolic(name) => format!("ref: {}\n", name.as_bstr().to_str_lossy()),
	};
	let mut lock = match fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&lock_path)
	{
		Ok(file) => file,
		Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
			return Err(Error::backend("git write ref", format!("lock exists: {}", path.display())));
		},
		Err(error) => return Err(error.into()),
	};
	let written = (|| -> Result<()> {
		lock.write_all(content.as_bytes())?;
		lock.sync_all()?;
		Ok(())
	})();
	drop(lock);
	let result = match written {
		Ok(()) => fs::rename(&lock_path, &path).map_err(Error::from),
		Err(error) => Err(error),
	};
	if result.is_err() {
		let _ = fs::remove_file(&lock_path);
	}
	result
}
#[cfg(test)]
mod tests {
	use std::process::Command;

	use tempfile::TempDir;

	use super::*;
	use crate::types::CommitAuthor;

	fn git(dir: &Path, args: &[&str]) -> String {
		let output = Command::new("git")
			.arg("-C")
			.arg(dir)
			.args(args)
			.output()
			.unwrap();
		assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
		String::from_utf8(output.stdout)
			.unwrap()
			.trim_end()
			.to_owned()
	}

	fn init_fixture(root: &Path) -> GitRepo {
		git(root, &["init", "-q", "-b", "main"]);
		git(root, &["config", "user.name", "Test"]);
		git(root, &["config", "user.email", "test@example.com"]);
		fs::write(root.join("a"), "one\n").unwrap();
		fs::write(root.join("b"), "two\n").unwrap();
		git(root, &["add", "."]);
		git(root, &["commit", "-qm", "base"]);
		GitRepo::require(root).unwrap()
	}

	fn fixture() -> (TempDir, GitRepo) {
		let temp = tempfile::tempdir().unwrap();
		let repo = init_fixture(temp.path());
		(temp, repo)
	}

	/// One test-owned tempdir containing `repo/` and a sibling `linked/`
	/// worktree path, so parallel tests never share or clean external dirs.
	fn fixture_with_linked() -> (TempDir, GitRepo, PathBuf) {
		let temp = tempfile::tempdir().unwrap();
		let repo_root = temp.path().join("repo");
		fs::create_dir_all(&repo_root).unwrap();
		let repo = init_fixture(&repo_root);
		let linked = temp.path().join("linked");
		(temp, repo, linked)
	}

	#[test]
	fn mutate_stage_commit_amend_and_empty() {
		let (temp, repo) = fixture();
		fs::write(temp.path().join("a"), "changed\n").unwrap();
		fs::write(temp.path().join("new"), "new\n").unwrap();
		repo.stage_files(&["a".into()]).unwrap();
		assert_eq!(git(temp.path(), &["status", "--porcelain"]), "M  a\n?? new");
		let first = repo
			.commit_create("change", &CommitOptions {
				author: Some(CommitAuthor {
					name:  "Other".into(),
					email: "other@example.com".into(),
					date:  Some("2020-01-02T03:04:05Z".into()),
				}),
				..Default::default()
			})
			.unwrap();
		assert_eq!(git(temp.path(), &["rev-parse", "HEAD"]), first);
		assert_eq!(
			git(temp.path(), &["show", "-s", "--format=%an <%ae>", "HEAD"]),
			"Other <other@example.com>"
		);
		assert!(
			repo
				.commit_create("empty", &CommitOptions::default())
				.is_err()
		);
		fs::write(temp.path().join("a"), "amended\n").unwrap();
		repo.stage_files(&["a".into()]).unwrap();
		let amended = repo
			.commit_create("amended", &CommitOptions { amend: true, ..Default::default() })
			.unwrap();
		assert_ne!(first, amended);
		assert_eq!(git(temp.path(), &["rev-list", "--count", "HEAD"]), "2");
		repo.stage_files(&[]).unwrap();
		assert_eq!(git(temp.path(), &["status", "--porcelain"]), "A  new");
		repo.unstage(&[]).unwrap();
		assert_eq!(git(temp.path(), &["status", "--porcelain"]), "?? new");
	}

	#[cfg(unix)]
	fn write_hook(path: &Path, body: &str, executable: bool) {
		use std::os::unix::fs::PermissionsExt;
		fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
		let mode = if executable { 0o755 } else { 0o644 };
		fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
	}

	#[cfg(unix)]
	#[test]
	fn commit_hooks_match_git_commit_behavior() {
		let (temp, repo) = fixture();
		let hooks = temp.path().join(".git/hooks");
		let pre_commit = hooks.join("pre-commit");
		write_hook(&pre_commit, "echo 'policy says no' >&2\nexit 1", true);
		fs::write(temp.path().join("a"), "blocked\n").unwrap();
		repo.stage_files(&["a".into()]).unwrap();
		let before = git(temp.path(), &["rev-parse", "HEAD"]);
		let error = repo
			.commit_create("blocked", &CommitOptions::default())
			.unwrap_err();
		assert!(matches!(
			&error,
			Error::Cli { stderr, .. } if stderr.contains("policy says no")
		));
		assert_eq!(git(temp.path(), &["rev-parse", "HEAD"]), before);

		fs::remove_file(&pre_commit).unwrap();
		write_hook(
			&hooks.join("commit-msg"),
			"printf 'rewritten subject\\n\\nrewritten body\\n' > \"$1\"",
			true,
		);
		repo
			.commit_create("original", &CommitOptions::default())
			.unwrap();
		assert_eq!(
			git(temp.path(), &["log", "-1", "--pretty=%B"]),
			"rewritten subject\n\nrewritten body"
		);

		fs::write(temp.path().join("b"), "changed again\n").unwrap();
		repo.stage_files(&["b".into()]).unwrap();
		fs::remove_file(hooks.join("commit-msg")).unwrap();
		repo
			.commit_create("missing hook is skipped", &CommitOptions::default())
			.unwrap();

		fs::write(temp.path().join("b"), "one more\n").unwrap();
		repo.stage_files(&["b".into()]).unwrap();
		write_hook(&pre_commit, "echo should-not-run >&2\nexit 1", false);
		repo
			.commit_create("non-executable hook is skipped", &CommitOptions::default())
			.unwrap();
		fs::remove_file(&pre_commit).unwrap();
		repo
			.commit_create("subject\n\nbody\n\n", &CommitOptions {
				allow_empty: true,
				..CommitOptions::default()
			})
			.unwrap();
		assert_eq!(repo.commit_details("HEAD").unwrap().message, "subject\n\nbody\n");
	}

	#[test]
	fn mutate_checkout_branches_and_resets() {
		let (temp, repo) = fixture();
		repo.create_branch("other", "HEAD", false).unwrap();
		fs::write(temp.path().join("a"), "main\n").unwrap();
		repo.stage_files(&["a".into()]).unwrap();
		let main = repo
			.commit_create("main", &CommitOptions::default())
			.unwrap();
		fs::write(temp.path().join("a"), "dirty\n").unwrap();
		assert!(matches!(repo.checkout("other"), Err(Error::Conflict { .. })));
		fs::write(temp.path().join("a"), "main\n").unwrap();
		repo.checkout("other").unwrap();
		assert_eq!(git(temp.path(), &["symbolic-ref", "--short", "HEAD"]), "other");
		repo.checkout("main").unwrap();
		repo.reset(ResetMode::Soft, Some("HEAD^")).unwrap();
		assert!(git(temp.path(), &["status", "--porcelain"]).starts_with("M  a"));
		repo.reset(ResetMode::Hard, Some(&main)).unwrap();
		assert_eq!(git(temp.path(), &["status", "--porcelain"]), "");
		fs::write(temp.path().join("a"), "mixed\n").unwrap();
		repo.stage_files(&["a".into()]).unwrap();
		repo.reset(ResetMode::Mixed, Some("HEAD^")).unwrap();
		assert_eq!(git(temp.path(), &["status", "--porcelain"]), " M a");
		repo.reset(ResetMode::Hard, Some(&main)).unwrap();
		assert!(repo.delete_branch("other", true).unwrap());
		assert!(!repo.delete_branch("missing", true).unwrap());
	}

	#[test]
	fn mutate_clean_and_alternate_index() {
		let (temp, repo) = fixture();
		fs::write(temp.path().join(".gitignore"), "ignored\n").unwrap();
		repo.stage_files(&[".gitignore".into()]).unwrap();
		repo
			.commit_create("ignore", &CommitOptions::default())
			.unwrap();
		fs::write(temp.path().join("ignored"), "x").unwrap();
		fs::write(temp.path().join("untracked"), "x").unwrap();
		repo.clean(&CleanOptions::default()).unwrap();
		assert!(temp.path().join("ignored").exists());
		assert!(!temp.path().join("untracked").exists());
		repo
			.clean(&CleanOptions { ignored_only: true, ..Default::default() })
			.unwrap();
		assert!(!temp.path().join("ignored").exists());
		fs::write(temp.path().join("ignored"), "x").unwrap();
		fs::write(temp.path().join("untracked"), "x").unwrap();
		repo
			.clean(&CleanOptions { include_ignored: true, ..Default::default() })
			.unwrap();
		assert!(!temp.path().join("ignored").exists());
		assert!(!temp.path().join("untracked").exists());
		let alternate = temp.path().join("alternate-index");
		repo.read_tree("HEAD", Some(&alternate)).unwrap();
		assert_eq!(
			repo.write_tree(Some(&alternate)).unwrap(),
			git(temp.path(), &["rev-parse", "HEAD^{tree}"])
		);
	}

	#[test]
	fn checkpoint_round_trip_preserves_head_and_index() {
		let (temp, repo) = fixture();
		let head_before = git(temp.path(), &["rev-parse", "HEAD"]);
		let index_path = repo.info().git_dir.join("index");
		let index_before = fs::read(&index_path).unwrap();

		fs::write(temp.path().join("a"), "checkpoint-a\n").unwrap();
		fs::remove_file(temp.path().join("b")).unwrap();
		fs::write(temp.path().join("untracked"), "keep me\n").unwrap();

		let token = repo.create_checkpoint("session-1", 7).unwrap();
		assert_eq!(token, "refs/aragent/checkpoints/session-1/7");
		assert_eq!(git(temp.path(), &["cat-file", "-t", token.as_str()]), "tree");
		let show_a = format!("{token}:a");
		assert_eq!(git(temp.path(), &["show", show_a.as_str()]), "checkpoint-a");
		assert_eq!(git(temp.path(), &["ls-tree", "--name-only", token.as_str()]), "a");
		assert_eq!(git(temp.path(), &["rev-parse", "HEAD"]), head_before);
		assert_eq!(fs::read(&index_path).unwrap(), index_before);

		fs::write(temp.path().join("a"), "later-a\n").unwrap();
		fs::write(temp.path().join("b"), "later-b\n").unwrap();
		repo.restore_checkpoint(&token).unwrap();

		assert_eq!(fs::read_to_string(temp.path().join("a")).unwrap(), "checkpoint-a\n");
		assert!(!temp.path().join("b").exists());
		assert_eq!(fs::read_to_string(temp.path().join("untracked")).unwrap(), "keep me\n");
		assert_eq!(git(temp.path(), &["rev-parse", "HEAD"]), head_before);
		assert_eq!(fs::read(&index_path).unwrap(), index_before);
	}

	#[test]
	fn checkpoint_ref_write_is_atomic_and_respects_lock() {
		let (_temp, repo) = fixture();
		let token = repo.create_checkpoint("session-lock", 1).unwrap();
		let common = &repo.info().common_dir;
		assert!(common.join(&token).is_file(), "ref landed at {token}");
		let lock_path = common.join(format!("{token}.lock"));
		assert!(!lock_path.exists(), "successful write must remove its lock");

		// A pre-existing lock owned by another writer blocks the write and
		// must not be deleted by the loser.
		fs::write(&lock_path, "busy").unwrap();
		assert!(repo.create_checkpoint("session-lock", 1).is_err(), "lock must block");
		assert_eq!(fs::read_to_string(&lock_path).unwrap(), "busy");
		fs::remove_file(&lock_path).unwrap();
		assert!(repo.create_checkpoint("session-lock", 1).is_ok());
		assert!(!lock_path.exists());
	}

	#[test]
	fn config_set_writes_atomically_without_temp_leftovers() {
		let (_temp, repo) = fixture();
		repo.config_set("user.name", "Atomic").unwrap();
		repo.config_set("aragent.test", "1").unwrap();
		let config = fs::read_to_string(repo.info().common_dir.join("config")).unwrap();
		assert!(config.contains("Atomic"), "config value written: {config:?}");
		let leftovers: Vec<String> = fs::read_dir(&repo.info().common_dir)
			.unwrap()
			.flatten()
			.map(|entry| entry.file_name().to_string_lossy().into_owned())
			.filter(|name| name.contains(".tmp-"))
			.collect();
		assert!(leftovers.is_empty(), "temp config files leaked: {leftovers:?}");
	}

	#[test]
	fn delete_checkpoints_removes_only_named_session_refs() {
		let (_temp, repo) = fixture();
		let primary = repo.create_checkpoint("s-one", 1).unwrap();
		repo.create_checkpoint("s-one", 2).unwrap();
		let other = repo.create_checkpoint("s-two", 1).unwrap();
		assert_eq!(repo.delete_checkpoints("s-one").unwrap(), 2);
		let common = &repo.info().common_dir;
		assert!(!common.join(&primary).exists(), "named session refs removed");
		assert!(common.join(&other).exists(), "other session refs untouched");
		assert_eq!(repo.delete_checkpoints("s-missing").unwrap(), 0);
		for bad in ["", "../escape", "a/b"] {
			assert!(repo.delete_checkpoints(bad).is_err(), "accepted {bad:?}");
		}
	}

	#[test]
	fn delete_checkpoints_skips_refs_with_live_lock() {
		let (_temp, repo) = fixture();
		let locked = repo.create_checkpoint("s-lock", 1).unwrap();
		repo.create_checkpoint("s-lock", 2).unwrap();
		let common = &repo.info().common_dir;
		// An in-flight writer holds `<ref>.lock`: that ref (and its
		// session dir) must survive; the unlocked sibling is removed.
		fs::write(common.join(format!("{locked}.lock")), "busy").unwrap();
		assert_eq!(repo.delete_checkpoints("s-lock").unwrap(), 1);
		assert!(common.join(&locked).exists(), "locked ref survives the sweep");
		// Once the writer releases, the next call sweeps the rest.
		let _ = fs::remove_file(common.join(format!("{locked}.lock")));
		assert_eq!(repo.delete_checkpoints("s-lock").unwrap(), 1);
		assert!(!common.join(&locked).exists(), "unlocked ref finally removed");
	}

	#[test]
	fn delete_checkpoints_keeps_fresh_orphan_lock_for_inflight_writer() {
		// A fresh `<ref>.lock` with no ref yet is an in-flight
		// writer between `create_new` and its rename: deleting
		// it would make that rename fail with ENOENT. Only
		// stale orphans are swept (see the threshold test).
		let (_temp, repo) = fixture();
		repo.create_checkpoint("s-stale", 3).unwrap();
		let common = &repo.info().common_dir;
		let dir = common.join("refs/aragent/checkpoints/s-stale");
		fs::write(dir.join("999.lock"), "in-flight").unwrap();
		assert_eq!(repo.delete_checkpoints("s-stale").unwrap(), 1);
		assert!(dir.join("999.lock").exists(), "fresh orphan lock must survive");
		assert!(dir.exists(), "non-empty session dir stays for a later sweep");
		// The in-flight writer finishes: its rename must succeed.
		fs::rename(dir.join("999.lock"), dir.join("999")).unwrap();
		assert!(dir.join("999").exists());
	}

	#[test]
	fn orphan_lock_is_stale_after_age_threshold() {
		let now = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400);
		assert!(!orphan_lock_is_stale(now, now));
		assert!(!orphan_lock_is_stale(now - Duration::from_secs(9 * 60), now));
		assert!(orphan_lock_is_stale(now - Duration::from_secs(11 * 60), now));
		assert!(
			!orphan_lock_is_stale(now + Duration::from_secs(60), now),
			"future mtime is never stale"
		);
	}

	#[test]
	fn checkpoint_rejects_unsafe_sessions_and_tokens() {
		let (_temp, repo) = fixture();
		for session in ["", "../escape", "-session", "a/b", "a b", "a..b"] {
			assert!(repo.create_checkpoint(session, 1).is_err(), "accepted {session:?}");
		}
		let valid = repo.create_checkpoint("ok", 1).unwrap();
		assert!(repo.restore_checkpoint(&valid).is_ok());
		for token in [
			"refs/aragent/checkpoints/ok/1/extra",
			"refs/aragent/checkpoints/ok/x",
			"refs/aragent/checkpoints/../ok/1",
			"HEAD",
		] {
			assert!(repo.restore_checkpoint(token).is_err(), "accepted {token:?}");
		}
	}

	#[test]
	fn worktree_remove_rejects_primary_checkout() {
		let (_temp, repo) = fixture();
		let err = repo.worktree_remove(repo.root(), true).unwrap_err();
		assert!(err.to_string().contains("primary checkout"), "unexpected error: {err:?}");
	}

	#[test]
	fn worktree_remove_keeps_worktree_with_staged_change() {
		let (_temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		fs::write(linked.join("a"), "staged\n").unwrap();
		git(&linked, &["add", "a"]);
		assert!(!repo.worktree_remove(&linked, false).unwrap());
		assert!(repo.worktree_remove(&linked, true).unwrap());
	}

	#[test]
	fn worktree_remove_keeps_worktree_with_nested_repository() {
		let (_temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		fs::create_dir_all(linked.join("nested")).unwrap();
		git(&linked.join("nested"), &["init", "-q"]);
		assert!(!repo.worktree_remove(&linked, false).unwrap());
		assert!(linked.join("nested/.git").is_dir());
		assert!(repo.worktree_remove(&linked, true).unwrap());
	}

	#[test]
	fn worktree_dirty_uses_root_anchored_ignore_rules() {
		let (_temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		fs::write(linked.join(".gitignore"), "/foo\n").unwrap();
		git(&linked, &["add", ".gitignore"]);
		git(&linked, &["commit", "-qm", "ignore"]);
		fs::create_dir_all(linked.join("sub")).unwrap();
		fs::write(linked.join("sub/foo"), "tracked by status\n").unwrap();
		let linked_repo = GitRepo::require(&linked).unwrap();
		assert!(tracked_worktree_dirty(&linked_repo).unwrap());
		fs::remove_file(linked.join("sub/foo")).unwrap();
		fs::remove_dir(linked.join("sub")).unwrap();
		fs::write(linked.join("foo"), "ignored at root\n").unwrap();
		assert!(!tracked_worktree_dirty(&linked_repo).unwrap());
		assert!(repo.worktree_remove(&linked, true).unwrap());
	}

	#[test]
	fn worktree_remove_keeps_worktree_with_untracked_file() {
		let (_temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		fs::write(linked.join("untracked.txt"), "keep\n").unwrap();
		assert!(!repo.worktree_remove(&linked, false).unwrap());
		assert!(linked.join("untracked.txt").is_file());
		assert!(repo.worktree_remove(&linked, true).unwrap());
	}

	#[test]
	fn clean_respects_nested_gitignore_and_root_anchor() {
		let (temp, repo) = fixture();
		let root = temp.path();
		fs::write(root.join(".gitignore"), "/rootonly\n").unwrap();
		fs::create_dir_all(root.join("sub/inner")).unwrap();
		fs::create_dir_all(root.join("sub/data")).unwrap();
		fs::write(root.join("sub/.gitignore"), "/secret.txt\ndata/\n").unwrap();
		fs::write(root.join("rootonly"), "keep\n").unwrap();
		fs::write(root.join("sub/rootonly"), "delete\n").unwrap();
		fs::write(root.join("sub/secret.txt"), "keep\n").unwrap();
		fs::write(root.join("sub/inner/secret.txt"), "delete\n").unwrap();
		fs::write(root.join("sub/data/blob.bin"), "keep\n").unwrap();
		fs::write(root.join("sub/stray.txt"), "delete\n").unwrap();
		repo.clean(&CleanOptions::default()).unwrap();
		assert!(root.join("rootonly").exists(), "root-anchored ignore protects");
		assert!(root.join("sub/secret.txt").exists(), "nested anchored ignore protects");
		assert!(root.join("sub/data/blob.bin").exists(), "nested dir ignore protects subtree");
		assert!(!root.join("sub/rootonly").exists(), "root anchor must not leak into sub/");
		assert!(!root.join("sub/inner/secret.txt").exists(), "nested anchor must not reach deeper");
		assert!(!root.join("sub/stray.txt").exists());
	}

	#[test]
	fn clean_skips_nested_repositories() {
		let (temp, repo) = fixture();
		let nested = temp.path().join("nested");
		fs::create_dir_all(&nested).unwrap();
		git(&nested, &["init", "-q"]);
		fs::write(nested.join("keep.txt"), "keep\n").unwrap();
		repo
			.clean(&CleanOptions { include_ignored: true, ..Default::default() })
			.unwrap();
		assert!(nested.join(".git").is_dir());
		assert!(nested.join(".git/config").is_file());
		assert!(nested.join("keep.txt").is_file());
		assert!(!temp.path().join(".git").is_file());
	}

	#[cfg(unix)]
	#[test]
	fn checkout_rejects_symlink_ancestor_when_deleting_files() {
		let (temp, repo) = fixture();
		let root = temp.path();
		fs::create_dir_all(root.join("dir")).unwrap();
		fs::write(root.join("dir/file.txt"), "tracked\n").unwrap();
		git(root, &["add", "."]);
		git(root, &["commit", "-qm", "dir"]);
		git(root, &["branch", "without-dir", "HEAD~1"]);
		// Replace the tracked directory with a symlink whose
		// target holds a byte-identical file, so no conflict
		// check fires; only the deletion path's ancestor check
		// can stop the removal from deleting outside the root.
		let outside = root.join("checkout-outside");
		fs::create_dir_all(&outside).unwrap();
		fs::write(outside.join("file.txt"), "tracked\n").unwrap();
		fs::remove_dir_all(root.join("dir")).unwrap();
		std::os::unix::fs::symlink(&outside, root.join("dir")).unwrap();
		let err = repo.checkout("without-dir").unwrap_err();
		assert!(err.to_string().contains("symlink"), "unexpected error: {err:?}");
		assert_eq!(fs::read(outside.join("file.txt")).unwrap(), b"tracked\n");
	}

	#[cfg(unix)]
	#[test]
	fn restore_rejects_symlinked_parent_directory() {
		let (temp, repo) = fixture();
		fs::create_dir_all(temp.path().join("dir")).unwrap();
		fs::write(temp.path().join("dir/file.txt"), "tracked\n").unwrap();
		git(temp.path(), &["add", "."]);
		git(temp.path(), &["commit", "-qm", "dir"]);
		let outside = temp.path().join("restore-outside");
		fs::create_dir_all(&outside).unwrap();
		fs::remove_dir_all(temp.path().join("dir")).unwrap();
		std::os::unix::fs::symlink(&outside, temp.path().join("dir")).unwrap();

		let err = repo
			.restore(&RestoreOptions {
				worktree: true,
				files: vec!["dir/file.txt".into()],
				..Default::default()
			})
			.unwrap_err();
		assert!(err.to_string().contains("symlink"), "unexpected error: {err:?}");
		assert!(!outside.join("file.txt").exists());
	}

	#[cfg(unix)]
	#[test]
	fn restore_replaces_symlink_with_regular_file() {
		let (temp, repo) = fixture();
		fs::remove_file(temp.path().join("a")).unwrap();
		std::os::unix::fs::symlink("b", temp.path().join("a")).unwrap();
		repo
			.restore(&RestoreOptions { worktree: true, files: vec!["a".into()], ..Default::default() })
			.unwrap();
		assert!(
			!fs::symlink_metadata(temp.path().join("a"))
				.unwrap()
				.file_type()
				.is_symlink()
		);
		assert_eq!(fs::read(temp.path().join("a")).unwrap(), b"one\n");
		assert_eq!(fs::read(temp.path().join("b")).unwrap(), b"two\n");
	}

	#[cfg(unix)]
	#[test]
	fn detach_git_dir_does_not_mutate_when_index_snapshot_fails() {
		use std::os::unix::fs::PermissionsExt;

		let (_temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		let common = fs::canonicalize(repo.info().common_dir.clone()).unwrap();
		let linked_repo = GitRepo::require(&linked).unwrap();
		let index_path = linked_repo.info().git_dir.join("index");
		let original_mode = fs::metadata(&index_path).unwrap().permissions().mode();
		let pointer_before = fs::read(linked.join(".git")).unwrap();
		fs::set_permissions(&index_path, fs::Permissions::from_mode(0o000)).unwrap();

		let result = detach_git_dir(&linked, &common);
		fs::set_permissions(&index_path, fs::Permissions::from_mode(original_mode)).unwrap();
		assert!(matches!(
			&result,
			Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied
		));
		assert_eq!(fs::read(linked.join(".git")).unwrap(), pointer_before);
		assert_eq!(git(repo.root(), &["rev-parse", "HEAD"]), git(&linked, &["rev-parse", "HEAD"]));
	}

	#[test]
	fn concurrent_worktree_add_with_same_basename_claims_distinct_admin_dirs() {
		let temp = tempfile::tempdir().unwrap();
		let repo_root = temp.path().join("repo");
		fs::create_dir_all(&repo_root).unwrap();
		let repo = init_fixture(&repo_root);
		let first = temp.path().join("first").join("linked");
		let second = temp.path().join("second").join("linked");
		std::thread::scope(|scope| {
			let a = scope.spawn(|| repo.worktree_add(&first, "main", true));
			let b = scope.spawn(|| repo.worktree_add(&second, "main", true));
			a.join().unwrap().unwrap();
			b.join().unwrap().unwrap();
		});
		let admin_root = repo.info().common_dir.join("worktrees");
		let admins: Vec<_> = fs::read_dir(&admin_root)
			.unwrap()
			.map(|entry| entry.unwrap().file_name())
			.collect();
		assert_eq!(admins.len(), 2, "concurrent adds must claim distinct admin dirs, got {admins:?}");
		let head = git(repo.root(), &["rev-parse", "HEAD"]);
		let registered = repo.worktrees().unwrap();
		for dir in [&first, &second] {
			assert_eq!(git(dir, &["rev-parse", "HEAD"]), head);
			let target = fs::canonicalize(dir).unwrap();
			assert!(
				registered
					.iter()
					.any(|entry| fs::canonicalize(&entry.path).unwrap() == target),
				"{} missing from worktree list",
				dir.display()
			);
		}
	}

	#[test]
	fn concurrent_worktree_add_targeting_same_empty_dir_preserves_winner() {
		let temp = tempfile::tempdir().unwrap();
		let repo_root = temp.path().join("repo");
		fs::create_dir_all(&repo_root).unwrap();
		let repo = init_fixture(&repo_root);
		let shared = temp.path().join("shared-linked");
		fs::create_dir_all(&shared).unwrap();

		let (a, b) = std::thread::scope(|scope| {
			let a = scope.spawn(|| repo.worktree_add(&shared, "main", true));
			let b = scope.spawn(|| repo.worktree_add(&shared, "main", true));
			(a.join().unwrap(), b.join().unwrap())
		});
		let ok_count = usize::from(a.is_ok()) + usize::from(b.is_ok());
		assert_eq!(ok_count, 1, "exactly one add may win: a={a:?}, b={b:?}");
		let head = git(repo.root(), &["rev-parse", "HEAD"]);
		assert_eq!(git(&shared, &["rev-parse", "HEAD"]), head);
		let admins: Vec<_> = fs::read_dir(repo.info().common_dir.join("worktrees"))
			.unwrap()
			.collect();
		assert_eq!(admins.len(), 1, "loser must not leave an orphan admin dir");
	}

	#[test]
	fn failed_worktree_add_preserves_existing_empty_dir_metadata() {
		let temp = tempfile::tempdir().unwrap();
		let repo_root = temp.path().join("repo");
		fs::create_dir_all(&repo_root).unwrap();
		let repo = init_fixture(&repo_root);
		let existing = temp.path().join("existing-empty");
		fs::create_dir_all(&existing).unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt as _;
			fs::set_permissions(&existing, fs::Permissions::from_mode(0o750)).unwrap();
		}

		let err = repo
			.worktree_add(&existing, "main", false)
			.expect_err("main is already checked out");
		assert!(err.to_string().contains("already checked out"), "{err}");
		assert!(existing.is_dir(), "existing directory must survive failed add");
		assert!(fs::read_dir(&existing).unwrap().next().is_none(), "must stay empty");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt as _;
			let mode = fs::metadata(&existing).unwrap().permissions().mode() & 0o777;
			assert_eq!(mode, 0o750, "directory permissions must be preserved");
		}
	}
	#[test]
	fn mutate_worktree_and_detach() {
		let (temp, repo, linked) = fixture_with_linked();
		repo.worktree_add(&linked, "main", true).unwrap();
		assert!(
			git(repo.root(), &["worktree", "list", "--porcelain"])
				.contains(linked.to_string_lossy().as_ref())
		);
		assert!(repo.worktree_remove(&linked, true).unwrap());

		let linked = temp.path().join("linked-detach");
		repo.worktree_add(&linked, "main", true).unwrap();
		let common = fs::canonicalize(repo.info().common_dir.clone()).unwrap();
		let source_head = git(repo.root(), &["rev-parse", "HEAD"]);
		assert_eq!(detach_git_dir(&linked, &common).unwrap(), DetachGitDirResult::Detached);
		let alternates = fs::read_to_string(linked.join(".git/objects/info/alternates")).unwrap();
		assert!(alternates.contains(common.join("objects").to_string_lossy().as_ref()));
		assert_eq!(git(&linked, &["rev-parse", "HEAD"]), git(repo.root(), &["rev-parse", "HEAD"]));
		assert_eq!(git(repo.root(), &["rev-parse", "HEAD"]), source_head);
		assert!(
			!git(repo.root(), &["worktree", "list", "--porcelain"])
				.contains(linked.to_string_lossy().as_ref())
		);
		assert!(repo.worktree_prune().is_ok());
	}
}
