#![cfg_attr(not(target_os = "android"), feature(alloc_error_hook))]
//! Headless `arag` runtime: argument parsing, file-backed config, prompts,
//! skills, model catalog and the agent-runner seam consumed by `pi-agent`.
//!
//! Everything mutable lives in files (config.yml, models.json, prompts,
//! skills); this crate only reads them and hands a [`agent::RunRequest`] to a
//! registered [`agent::AgentRunner`].

pub mod acp;
pub mod advisor_child;
pub mod advisor_child_host;
pub mod advisor_config;
pub mod advisor_emit;
pub mod advisor_identity;
pub mod advisor_render;
pub mod advisor_runtime;
pub mod advisor_tool;
pub mod advisor_transcript;
pub mod agent;
pub mod agents;
pub mod approve;
pub mod args;
pub mod ask;
pub mod auth;
pub mod autolearn;
pub mod catalog;
pub mod check;
pub mod commit;
pub mod completions;
pub mod config;
pub mod config_cmd;
pub mod crash_handler;
pub mod daemon_broker;
pub mod date_cwd_reminder;
pub mod deadline;
pub mod diagnostics;
pub mod dirs;
pub mod doctor;
pub mod durable_session;
pub mod env_loader;
pub mod eval_host;
pub mod file_mentions;
pub mod foreign_session;
pub mod goal;
pub mod goal_tool;
pub mod local_cmd;
pub mod local_memory;
pub mod local_models;
pub mod managed_skills;
pub mod memory_cmd;
pub mod memory_embeddings;
pub mod memory_protocol;
pub mod memory_store;
pub mod memory_vectors;
pub mod migration;
pub mod output;
pub mod plan_yolo;
pub mod prewalk;
pub mod process_cli;
pub mod profile;
pub mod prompts;
pub mod repl;
pub mod roles;
pub mod rpc;
pub mod runtime;
pub mod security;
pub mod security_cmd;
pub mod security_runtime;
pub mod service_tier;
pub mod session;
pub mod session_checkpoint;
pub mod session_export;
pub mod session_store;
pub mod skill_protocol;
pub mod skills;
pub mod tool_commands;
pub mod trust;
pub mod wake_lock;
pub mod worktree_cmd;
pub mod yaml;

use std::fmt;

/// Crate-wide error: a human-readable message plus an optional source.
#[derive(Debug)]
pub struct Error {
	message: String,
	source: Option<Box<dyn std::error::Error + Send + Sync>>,
	/// Keep the source for downcasting while `Display` stays the message
	/// alone. Used when the message is already the surfaced reason.
	quiet_source: bool,
}

impl Error {
	#[must_use]
	pub fn new(message: impl Into<String>) -> Self {
		Self { message: message.into(), source: None, quiet_source: false }
	}

	#[must_use]
	pub fn with_source(
		message: impl Into<String>,
		source: impl std::error::Error + Send + Sync + 'static,
	) -> Self {
		Self { message: message.into(), source: Some(Box::new(source)), quiet_source: false }
	}

	/// Like [`Self::with_source`], but `Display` shows only the message. The
	/// typed source stays reachable through [`Self::downcast_source`].
	#[must_use]
	pub fn with_source_quiet(
		message: impl Into<String>,
		source: impl std::error::Error + Send + Sync + 'static,
	) -> Self {
		Self { message: message.into(), source: Some(Box::new(source)), quiet_source: true }
	}

	/// Typed access to the wrapped source, when one was preserved.
	#[must_use]
	pub fn downcast_source<T: std::error::Error + 'static>(&self) -> Option<&T> {
		let source: &(dyn std::error::Error + 'static) = self.source.as_deref()?;
		source.downcast_ref::<T>()
	}
}

impl fmt::Display for Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.message)?;
		if let Some(source) = &self.source
			&& !self.quiet_source
		{
			write!(f, ": {source}")?;
		}
		Ok(())
	}
}

impl std::error::Error for Error {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		self
			.source
			.as_deref()
			.map(|source| source as &(dyn std::error::Error + 'static))
	}
}

impl From<std::io::Error> for Error {
	fn from(err: std::io::Error) -> Self {
		Self::new(err.to_string())
	}
}

impl From<serde_json::Error> for Error {
	fn from(err: serde_json::Error) -> Self {
		Self::new(err.to_string())
	}
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

// Exit codes, matching the TS CLI: success 0, runtime/config failure 1, and the
// conventional command-line usage error 2 (clap's default, `main.ts` exit(2)).
pub const EXIT_SUCCESS: u8 = 0;
pub const EXIT_FAILURE: u8 = 1;
pub const EXIT_USAGE: u8 = 2;

/// Serialises unit tests that mutate process-wide environment variables.
#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod error_tests {
	use super::Error;

	#[derive(Debug)]
	struct TypedSource;

	impl std::fmt::Display for TypedSource {
		fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("typed source detail")
		}
	}

	impl std::error::Error for TypedSource {}

	#[test]
	fn quiet_source_stays_downcastable_without_display_noise() {
		let error = Error::with_source_quiet("interrupted", TypedSource);
		assert_eq!(error.to_string(), "interrupted");
		assert!(error.downcast_source::<TypedSource>().is_some());
		assert!(error.downcast_source::<std::io::Error>().is_none());
	}
}
