//! Platform primitives shared by the agent, shell, and VCS crates.
//!
//! Leaf crate by construction: no internal `pi-*` dependencies and no kernel
//! sandboxing (that lives in `pi-iso`).

pub mod dir;
pub mod env;
pub mod process;

pub use dir::{EntryId, OwnedDir};
pub use env::{AGENT_ENV_ALLOWLIST, EnvProfile, is_inherited_env, platform_env, utf8_env_vars};
pub use process::{
	KILL_SIGNAL, PipeDrain, TERM_SIGNAL, configure_new_process_group_std,
	configure_new_process_group_tokio, drain_pipes_bounded, is_self_process_group,
	kill_process_group,
};

#[cfg(all(test, unix))]
mod tests {
	use std::{collections::HashMap, process::Command};

	use crate::{
		env::{EnvProfile, is_inherited_env, platform_env, utf8_env_vars},
		process::{KILL_SIGNAL, TERM_SIGNAL, is_self_process_group, kill_process_group},
	};

	/// Variables a POSIX shell exports for itself even with a cleared env.
	const SHELL_MANAGED: &[&str] = &["PWD", "OLDPWD", "SHLVL", "PPID", "_"];

	#[test]
	fn process_group_guard_refuses_self_and_non_positive() {
		// SAFETY: `getpgrp` takes no arguments and touches no caller memory.
		let self_pgid = unsafe { libc::getpgrp() };
		assert!(self_pgid > 0, "getpgrp() failed");

		assert!(is_self_process_group(self_pgid));
		assert!(!kill_process_group(self_pgid, TERM_SIGNAL), "signalled the harness group");
		assert!(!kill_process_group(0, TERM_SIGNAL));
		assert!(!kill_process_group(-1, KILL_SIGNAL));
	}

	/// Run `sh -c env` under `profile` and parse `KEY=VALUE` lines.
	///
	/// The shell is resolved through the profile's `PATH`, so an explicit
	/// profile under test must carry one (a cleared env cannot find `sh`).
	fn sh_env(profile: &EnvProfile) -> HashMap<String, String> {
		let mut cmd = Command::new("sh");
		cmd.args(["-c", "env"]);
		profile.apply_std(&mut cmd);
		let output = cmd.output().expect("spawn sh");
		String::from_utf8_lossy(&output.stdout)
			.lines()
			.filter_map(|line| {
				line.split_once('=').map(|(name, value)| (name.to_string(), value.to_string()))
			})
			.collect()
	}

	#[test]
	fn strict_profile_keeps_allowlist_and_drops_everything_else() {
		let env = sh_env(&EnvProfile::StrictAllowlist);
		let expected = platform_env(utf8_env_vars());
		assert_eq!(env.get("PATH"), expected.get("PATH"));
		assert!(!env.contains_key("OPENAI_API_KEY"));
		assert!(!env.contains_key("SSH_AUTH_SOCK"));

		for (name, _) in utf8_env_vars() {
			if is_inherited_env(&name) || SHELL_MANAGED.contains(&name.as_str()) {
				continue;
			}
			assert!(!env.contains_key(&name), "ambient {name} leaked into the child");
		}
	}

	#[test]
	fn explicit_profile_replaces_the_ambient_environment() {
		let path = std::env::var("PATH").expect("PATH is required to spawn sh");
		let profile = EnvProfile::Explicit(vec![
			("PATH".to_owned(), path.clone()),
			("PI_SYS_ONLY".to_owned(), "yes".to_owned()),
		]);
		let env = sh_env(&profile);
		assert_eq!(env.get("PATH"), Some(&path));
		assert_eq!(env.get("PI_SYS_ONLY").map(String::as_str), Some("yes"));
		// Everything outside the explicit pairs is cleared.
		assert!(!env.contains_key("HOME"));
		assert!(!env.contains_key("OPENAI_API_KEY"));
	}

	#[test]
	fn drain_pipes_bounded_times_out_without_leaking() {
		use std::{
			process::Stdio,
			time::{Duration, Instant},
		};

		use crate::process::{configure_new_process_group_std, drain_pipes_bounded};

		let mut cmd = Command::new("sh");
		cmd.args(["-c", "trap '' TERM; sleep 30"])
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped());
		configure_new_process_group_std(&mut cmd);
		let mut child = cmd.spawn().expect("spawn sleeping child");
		let pgid = i32::try_from(child.id()).expect("pid fits i32");
		let stdout = child.stdout.take().expect("stdout piped");
		let stderr = child.stderr.take().expect("stderr piped");

		let started = Instant::now();
		let (_, _, timed_out) =
			drain_pipes_bounded(stdout, stderr, started + Duration::from_millis(250), 4096)
				.expect("drain");
		let elapsed = started.elapsed();

		let _ = kill_process_group(pgid, KILL_SIGNAL);
		let _ = child.wait();

		assert!(timed_out, "a silent child holding its pipes must not report EOF");
		assert!(elapsed < Duration::from_secs(3), "drain did not return at its deadline: {elapsed:?}");
	}

	#[test]
	fn owned_dir_retains_identity_when_directory_is_renamed_and_replaced() {
		use std::{ffi::OsStr, fs};

		use crate::dir::{EntryId, OwnedDir};

		let base = std::env::temp_dir().join(format!("pi-sys-owned-dir-{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		fs::create_dir_all(&base).expect("create test root");

		let root = OwnedDir::open_root(&base).expect("open root");
		let (sub, created) = root.mkdir_and_open(OsStr::new("sub")).expect("mkdir sub");
		assert!(created);
		let sub_id = sub.id().expect("sub id");
		let file = sub.open_create_new(OsStr::new("a.txt")).expect("create a.txt");
		let file_id = EntryId::from_file(&file).expect("file id");
		drop(file);

		let moved = base.join("sub_moved");
		fs::rename(base.join("sub"), &moved).expect("rename owned dir");
		fs::create_dir(base.join("sub")).expect("create replacement dir");
		fs::write(base.join("sub/a.txt"), b"unrelated").expect("write replacement file");

		sub.unlink_file_if_id(OsStr::new("a.txt"), file_id)
			.expect("unlink via pinned handle");
		assert!(!moved.join("a.txt").exists(), "original owned file must be unlinked");
		assert!(
			base.join("sub/a.txt").exists(),
			"replacement directory's file must stay untouched"
		);
		let err = root
			.rmdir_if_id(OsStr::new("sub"), sub_id)
			.expect_err("replacement directory has different inode and must not be removed");
		assert_ne!(err.kind(), std::io::ErrorKind::NotFound);
		assert!(base.join("sub").is_dir(), "replacement directory must survive");

		let _ = fs::remove_dir_all(&base);
	}
}
