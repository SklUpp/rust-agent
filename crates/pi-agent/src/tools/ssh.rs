//! `ssh://[user@]host[:port]/abs-path` read handler over the pure-Rust
//! `russh` client (`ring` backend, no external `ssh` binary or `execve`).
//!
//! Mirrors `packages/coding-agent/src/internal-urls/ssh-protocol.ts` and
//! `packages/coding-agent/src/ssh/file-transfer.ts` for the read-only slice:
//! one remote UTF-8 text file (≤ 1 MiB) or one-level directory listing.
//! Host/user/port are validated (no leading `-`, no password, no empty
//! user/port), the remote path is single-quoted for POSIX `sh`, and the remote
//! must answer a POSIX capability probe (`uname -s` + `sh -c`) before any
//! `head`/`ls` runs.
//!
//! Host keys are checked strictly against `<PI_CONFIG_DIR>/ssh/known_hosts`
//! (mode `0600`, directory `0700`) with
//! [`check_known_hosts_path`](russh::keys::known_hosts::check_known_hosts_path):
//! an unknown or changed key fails closed. An embedder/test can opt into
//! learning unknown keys explicitly with
//! [`SshProtocolHandler::with_learn_unknown_hosts`]; a changed key is never
//! learned. Private keys live in the same directory (mode `0600`) or at a
//! configured `keyPath`.
//!
//! Special files (FIFO/socket/device) are refused by a POSIX `test` preflight,
//! but that preflight and the read are separate remote commands against the
//! same pathname. It is therefore a best-effort check/open guard inherited from
//! upstream, not a descriptor-level guarantee: a remote that swaps the checked
//! file for a special file in between can still make the read open it, bounded
//! by the 30 s deadline and the byte cap. Descriptor-safe classification would
//! need a remote helper (e.g. `python3`) that ordinary POSIX remotes may not
//! have, so it is deliberately not a runtime prerequisite.
//!
//! Deferred (retained scope, not claimed): writes/remote edit/glob, agent-auth
//! forwarding, ControlMaster reuse, and any `sshfs`-style `sourcePath`.

use std::{
	collections::BTreeSet,
	future::Future,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::Duration,
};

use async_trait::async_trait;
use russh::{
	ChannelMsg,
	client::{self, AuthResult, Handle},
	keys::{
		PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate, load_secret_key,
		known_hosts::{check_known_hosts_path, learn_known_hosts_path},
	},
};
use serde_json::Value;
use tokio::time::Instant;

use super::internal_urls::{InternalResource, InternalUrl, ProtocolHandler, ResolveContext};
use crate::CancellationToken;

/// Registered scheme.
pub const SSH_SCHEME: &str = "ssh";

/// Largest remote text file `ssh://` materializes (mirrors TS `SSH_TEXT_MAX_BYTES`).
const SSH_TEXT_MAX_BYTES: usize = 1024 * 1024;

/// Stderr kept from one remote invocation; enough for a diagnostic, bounded so a
/// hostile remote cannot flood the tool result.
const SSH_STDERR_MAX_BYTES: usize = 8 * 1024;

/// Per-operation ceiling (mirrors TS `DEFAULT_TIMEOUT_MS`).
const SSH_TIMEOUT: Duration = Duration::from_secs(30);

/// Grace period for a best-effort `disconnect` after a failed command; dropping
/// the TCP connection is the fallback, so this never extends an operation.
const SSH_DISCONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Default identity filenames, in OpenSSH's preference order.
const IDENTITY_NAMES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

/// One resolved destination: either a configured `ssh.json` entry or a plain
/// hostname. `key_path` overrides the identity search below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
	pub host:     String,
	pub username: Option<String>,
	pub port:     Option<u16>,
	pub key_path: Option<PathBuf>,
}

impl SshTarget {
	/// `[user@]host` used in diagnostics.
	fn destination(&self) -> String {
		match &self.username {
			Some(user) => format!("{user}@{}", self.host),
			None => self.host.clone(),
		}
	}
}

/// Why an awaited transport stage stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interrupted {
	Cancelled,
	TimedOut,
}

impl Interrupted {
	fn message(self, timeout: Duration) -> String {
		match self {
			Self::Cancelled => "ssh:// read cancelled".to_string(),
			Self::TimedOut => {
				format!("ssh://: remote command timed out after {}s", timeout.as_secs())
			},
		}
	}
}

/// One in-process SSH operation: target plus the key/known-hosts directory and
/// bounds the handler was configured with.
struct SshTransport {
	target:              SshTarget,
	ssh_dir:             PathBuf,
	known_hosts:         PathBuf,
	learn_unknown_hosts: bool,
	timeout:             Duration,
}

impl SshTransport {
	fn destination(&self) -> String {
		self.target.destination()
	}

	/// Cache identity for the POSIX probe; never leaves this module or a log.
	fn cache_key(&self) -> String {
		format!(
			"{}|{}|{}|{}",
			self.target.destination(),
			self.target.port.map_or_else(String::new, |port| port.to_string()),
			self
				.target
				.key_path
				.as_ref()
				.map_or_else(String::new, |path| path.display().to_string()),
			self.ssh_dir.display()
		)
	}

	/// Run one POSIX `sh -c` snippet (quoted) and return bounded stdout.
	async fn run(&self, script: &str, signal: &CancellationToken) -> Result<Vec<u8>, String> {
		self.exec(&remote_command(script), signal).await
	}

	/// Execute `remote` as the SSH command line, with a shared deadline, strict
	/// host-key verification, public-key auth, and a bounded stdout/stderr drain.
	async fn exec(&self, remote: &str, signal: &CancellationToken) -> Result<Vec<u8>, String> {
		ensure_ssh_layout(&self.ssh_dir, &self.known_hosts)?;
		let username = self.username()?;
		let port = self.target.port.unwrap_or(22);
		let deadline = Instant::now() + self.timeout;
		let config = Arc::new(client::Config {
			inactivity_timeout: Some(self.timeout),
			..Default::default()
		});
		let handler = HostKeyCheck {
			host:                self.target.host.clone(),
			port,
			destination:         self.destination(),
			known_hosts:         self.known_hosts.clone(),
			learn_unknown_hosts: self.learn_unknown_hosts,
		};
		let connecting = client::connect(config, (self.target.host.as_str(), port), handler);
		let mut handle = match within(connecting, deadline, signal).await {
			Ok(Ok(handle)) => handle,
			Ok(Err(error)) => {
				let message = error.0;
				return Err(if message.starts_with("ssh://") {
					message
				} else {
					format!("ssh://: cannot connect to {}: {message}", self.destination())
				});
			},
			Err(interrupted) => return Err(interrupted.message(self.timeout)),
		};
		let (key_path, key) = match self.load_identity() {
			Ok(identity) => identity,
			Err(error) => {
				shutdown(&handle).await;
				return Err(error);
			},
		};
		let hash = match within(handle.best_supported_rsa_hash(), deadline, signal).await {
			Ok(Ok(hash)) => hash.flatten(),
			Ok(Err(error)) => {
				shutdown(&handle).await;
				return Err(format!("ssh://: {}: {error}", self.destination()));
			},
			Err(interrupted) => {
				shutdown(&handle).await;
				return Err(interrupted.message(self.timeout));
			},
		};
		let auth = handle.authenticate_publickey(
			username.clone(),
			PrivateKeyWithHashAlg::new(Arc::new(key), hash),
		);
		let auth: AuthResult = match within(auth, deadline, signal).await {
			Ok(Ok(auth)) => auth,
			Ok(Err(error)) => {
				shutdown(&handle).await;
				return Err(format!("ssh://: {}: {error}", self.destination()));
			},
			Err(interrupted) => {
				shutdown(&handle).await;
				return Err(interrupted.message(self.timeout));
			},
		};
		if !auth.success() {
			shutdown(&handle).await;
			return Err(format!(
				"ssh://: public-key authentication failed for {username}@{} using {} — add the \
				 matching public key to the remote authorized_keys",
				self.target.host,
				key_path.display()
			));
		}
		let mut channel = match within(handle.channel_open_session(), deadline, signal).await {
			Ok(Ok(channel)) => channel,
			Ok(Err(error)) => {
				shutdown(&handle).await;
				return Err(format!("ssh://: {}: {error}", self.destination()));
			},
			Err(interrupted) => {
				shutdown(&handle).await;
				return Err(interrupted.message(self.timeout));
			},
		};
		match within(channel.exec(true, remote), deadline, signal).await {
			Ok(Ok(())) => {},
			Ok(Err(error)) => {
				shutdown(&handle).await;
				return Err(format!("ssh://: {}: {error}", self.destination()));
			},
			Err(interrupted) => {
				shutdown(&handle).await;
				return Err(interrupted.message(self.timeout));
			},
		}
		let mut stdout = Vec::new();
		let mut stderr = Vec::new();
		let mut exit_status = None;
		loop {
			let message = match within(channel.wait(), deadline, signal).await {
				Ok(message) => message,
				Err(interrupted) => {
					shutdown(&handle).await;
					return Err(interrupted.message(self.timeout));
				},
			};
			let Some(message) = message else {
				break;
			};
			match message {
				ChannelMsg::Data { data } => {
					append_capped(&mut stdout, &data, SSH_TEXT_MAX_BYTES + 1);
				},
				ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
					append_capped(&mut stderr, &data, SSH_STDERR_MAX_BYTES);
				},
				ChannelMsg::ExitStatus { exit_status: status } => exit_status = Some(status),
				_ => {},
			}
		}
		shutdown(&handle).await;
		let status = exit_status.ok_or_else(|| {
			format!(
				"ssh://: remote command on {} did not report an exit status",
				self.destination()
			)
		})?;
		if status != 0 {
			let text = String::from_utf8_lossy(&stderr);
			let text = text.trim();
			return Err(if text.is_empty() {
				format!("ssh://: remote command exited with status {status}")
			} else {
				format!("ssh://: {text}")
			});
		}
		Ok(stdout)
	}

	/// Remote login name: URI/config user, then the ambient login name.
	fn username(&self) -> Result<String, String> {
		if let Some(user) = self.target.username.as_ref().filter(|user| !user.is_empty()) {
			return Ok(user.clone());
		}
		for key in ["USER", "LOGNAME", "USERNAME"] {
			if let Ok(user) = std::env::var(key)
				&& !user.is_empty()
			{
				return Ok(user);
			}
		}
		Err(format!(
			"ssh://: no username for {}; use ssh://user@host/... or set USER",
			self.target.host
		))
	}

	/// Load the first usable identity: an explicit `keyPath`, else the SSH
	/// directory, then `~/.ssh`. Keys must be private to the user (0600).
	fn load_identity(&self) -> Result<(PathBuf, PrivateKey), String> {
		if let Some(path) = &self.target.key_path {
			if !path.is_file() {
				return Err(format!(
					"ssh://: configured private key {} does not exist for {}",
					path.display(),
					self.target.host
				));
			}
			check_private_key_permissions(path)?;
			return load_secret_key(path, None)
				.map(|key| (path.clone(), key))
				.map_err(|error| {
					format!("ssh://: cannot load private key {}: {error}", path.display())
				});
		}
		let mut candidates = Vec::new();
		for name in IDENTITY_NAMES {
			candidates.push(self.ssh_dir.join(name));
		}
		if let Some(home) = home_dir() {
			for name in IDENTITY_NAMES {
				candidates.push(home.join(".ssh").join(name));
			}
		}
		let mut failures = Vec::new();
		for path in candidates {
			if !path.is_file() {
				continue;
			}
			if let Err(error) = check_private_key_permissions(&path) {
				failures.push(error);
				continue;
			}
			match load_secret_key(&path, None) {
				Ok(key) => return Ok((path, key)),
				Err(error) => failures.push(format!("{}: {error}", path.display())),
			}
		}
		let detail = if failures.is_empty() {
			String::new()
		} else {
			format!(" (tried: {})", failures.join("; "))
		};
		Err(format!(
			"ssh://: no usable SSH private key for {}; place an id_ed25519/id_ecdsa/id_rsa key in \
			 {} (mode 0600) or set `keyPath` in ssh.json{detail}",
			self.target.host,
			self.ssh_dir.display()
		))
	}
}

/// Client handler: strict known-hosts verification before any authentication.
struct HostKeyCheck {
	host:                String,
	port:                u16,
	destination:         String,
	known_hosts:         PathBuf,
	learn_unknown_hosts: bool,
}

impl client::Handler for HostKeyCheck {
	type Error = TransportError;

	async fn check_server_key(
		&mut self,
		server_public_key: &PublicKeyOrCertificate,
	) -> Result<bool, Self::Error> {
		let public_key = server_public_key.public_key();
		let known = check_known_hosts_path(&self.host, self.port, &public_key, &self.known_hosts)
			.map_err(|error| {
				TransportError(format!(
					"ssh://: host key verification failed for {}: {error}",
					self.destination
				))
			})?;
		if known {
			return Ok(true);
		}
		if self.learn_unknown_hosts {
			learn_known_hosts_path(&self.host, self.port, &public_key, &self.known_hosts).map_err(
				|error| {
					TransportError(format!(
						"ssh://: cannot record the host key for {}: {error}",
						self.destination
					))
				},
			)?;
			return Ok(true);
		}
		Err(TransportError(format!(
			"ssh://: host key for {} is not in {}; verify the fingerprint out of band and add it, or \
			 opt into learning unknown hosts explicitly",
			self.destination,
			self.known_hosts.display()
		)))
	}
}

/// `russh::client::Handler::Error` needs `From<russh::Error>`; the message is
/// the whole payload because callers surface it to the model verbatim.
#[derive(Debug)]
struct TransportError(String);

impl std::fmt::Display for TransportError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str(&self.0)
	}
}

impl std::error::Error for TransportError {}

impl From<russh::Error> for TransportError {
	fn from(error: russh::Error) -> Self {
		Self(error.to_string())
	}
}

/// Await one stage under the shared deadline and the cancellation token.
async fn within<F, T>(
	future: F,
	deadline: Instant,
	signal: &CancellationToken,
) -> Result<T, Interrupted>
where
	F: Future<Output = T>,
{
	tokio::select! {
		value = future => Ok(value),
		() = signal.cancelled() => Err(Interrupted::Cancelled),
		() = tokio::time::sleep_until(deadline) => Err(Interrupted::TimedOut),
	}
}

/// Best-effort clean disconnect; a wedged peer cannot extend an operation past
/// [`SSH_DISCONNECT_TIMEOUT`], and dropping the handle closes the socket anyway.
async fn shutdown(handle: &Handle<HostKeyCheck>) {
	let _ = tokio::time::timeout(
		SSH_DISCONNECT_TIMEOUT,
		handle.disconnect(russh::Disconnect::ByApplication, "", ""),
	)
	.await;
}

/// Append at most `cap` bytes total, still consuming the message so a chatty
/// remote cannot block on a full SSH window.
fn append_capped(target: &mut Vec<u8>, data: &[u8], cap: usize) {
	let room = cap.saturating_sub(target.len());
	if room > 0 {
		target.extend_from_slice(&data[..data.len().min(room)]);
	}
}

/// Create the SSH key directory (0700) and known_hosts (0600) when missing.
fn ensure_ssh_layout(ssh_dir: &Path, known_hosts: &Path) -> Result<(), String> {
	std::fs::create_dir_all(ssh_dir)
		.map_err(|error| format!("ssh://: cannot create {}: {error}", ssh_dir.display()))?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(ssh_dir, std::fs::Permissions::from_mode(0o700)).map_err(
			|error| format!("ssh://: cannot secure {}: {error}", ssh_dir.display()),
		)?;
	}
	if !known_hosts.exists() {
		std::fs::OpenOptions::new()
			.write(true)
			.create(true)
			.open(known_hosts)
			.map_err(|error| {
				format!("ssh://: cannot create {}: {error}", known_hosts.display())
			})?;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(known_hosts, std::fs::Permissions::from_mode(0o600)).map_err(
			|error| format!("ssh://: cannot secure {}: {error}", known_hosts.display()),
		)?;
	}
	Ok(())
}

/// OpenSSH refuses private keys readable by group/others; do the same here so
/// a loose key never reaches `load_secret_key`.
fn check_private_key_permissions(path: &Path) -> Result<(), String> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let mode = std::fs::metadata(path)
			.map_err(|error| format!("ssh://: cannot stat {}: {error}", path.display()))?
			.permissions()
			.mode()
			& 0o777;
		if mode & 0o077 != 0 {
			return Err(format!(
				"ssh://: private key {} is accessible by group/others (mode {mode:03o}); run `chmod \
				 600 {}`",
				path.display(),
				path.display()
			));
		}
	}
	#[cfg(not(unix))]
	let _ = path;
	Ok(())
}

/// One entry of a remote directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteEntry {
	name:         String,
	is_directory: bool,
}

/// Remote path classification used for dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteKind {
	File,
	Directory,
	/// FIFO, socket or device: reading would block or stream forever.
	Other,
	Missing,
}

/// Built-in `ssh://` read handler.
pub struct SshProtocolHandler {
	/// Targets that already answered the POSIX probe.
	probes:              Mutex<BTreeSet<String>>,
	/// Override for `<PI_CONFIG_DIR>/ssh` (keys + known_hosts); Android hosts
	/// point this at app-private storage.
	ssh_dir:             Option<PathBuf>,
	/// Override for `~/.ssh/config` alias expansion. Tests pin this so a
	/// developer/CI home config never changes name resolution.
	ssh_config_path:     Option<PathBuf>,
	/// Explicit opt-in for recording an unknown host key on first use.
	learn_unknown_hosts: bool,
	timeout:             Duration,
	/// Dynamic workspace trust verdict evaluated on `context.cwd` for every
	/// `ssh://` resolution. Defaults to fail-closed so a revoked grant or an
	/// isolated child cwd stops project `ssh.json` immediately.
	trust_policy:        Arc<dyn Fn(&Path) -> bool + Send + Sync>,
}

impl Default for SshProtocolHandler {
	fn default() -> Self {
		Self::new()
	}
}

impl SshProtocolHandler {
	#[must_use]
	pub fn new() -> Self {
		Self {
			probes:              Mutex::new(BTreeSet::new()),
			ssh_dir:             None,
			ssh_config_path:     None,
			learn_unknown_hosts: false,
			timeout:             SSH_TIMEOUT,
			// Fail closed: project `ssh.json` files are opt-in, and the policy
			// re-checks the workspace trust verdict on every resolution.
			trust_policy:        Arc::new(|_| false),
		}
	}

	/// Install the dynamic workspace trust policy.
	///
	/// The callback runs for every `ssh://` resolution with the request cwd, so
	/// a revoked grant, a tampered `ssh.json`, or a delegated child in another
	/// cwd cannot keep using an earlier trusted decision.
	#[must_use]
	pub fn with_trust_policy(
		mut self,
		policy: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
	) -> Self {
		self.trust_policy = policy;
		self
	}

	/// Constant-policy convenience for unit tests/embedders; production should
	/// use [`Self::with_trust_policy`] so revocation is observed live.
	#[must_use]
	pub fn with_project_config(self, allow: bool) -> Self {
		self.with_trust_policy(Arc::new(move |_| allow))
	}

	/// Override the key/known-hosts directory (default `<PI_CONFIG_DIR>/ssh`,
	/// or `~/.aragent/ssh`). The directory is created with mode `0700` and
	/// `known_hosts` with `0600`.
	#[must_use]
	pub fn with_ssh_dir(mut self, dir: impl Into<PathBuf>) -> Self {
		self.ssh_dir = Some(dir.into());
		self
	}

	/// Override the `~/.ssh/config` file used for bare-host alias expansion.
	/// Production leaves this unset; tests pin an empty file so the ambient
	/// developer/CI SSH config cannot change resolution.
	#[must_use]
	pub fn with_ssh_config_path(mut self, path: impl Into<PathBuf>) -> Self {
		self.ssh_config_path = Some(path.into());
		self
	}

	fn ssh_config(&self) -> Vec<SshConfigHost> {
		match &self.ssh_config_path {
			Some(path) => read_ssh_config(path),
			None => ssh_config_hosts(),
		}
	}

	/// Record an unknown host key on first use instead of failing closed. A
	/// *changed* key is never learned; this is the explicit "trust on first
	/// use" opt-in the user must make deliberately.
	#[must_use]
	pub fn with_learn_unknown_hosts(mut self, learn: bool) -> Self {
		self.learn_unknown_hosts = learn;
		self
	}

	/// Override the per-operation ceiling (default [`SSH_TIMEOUT`]). Exposed for
	/// embedders and tests; production keeps the 30 s default.
	#[must_use]
	pub fn with_timeout(mut self, timeout: Duration) -> Self {
		self.timeout = timeout;
		self
	}

	fn transport(&self, target: &SshTarget) -> Result<SshTransport, String> {
		let ssh_dir = match &self.ssh_dir {
			Some(dir) => dir.clone(),
			None => default_ssh_dir()?,
		};
		Ok(SshTransport {
			target: target.clone(),
			known_hosts: ssh_dir.join("known_hosts"),
			ssh_dir,
			learn_unknown_hosts: self.learn_unknown_hosts,
			timeout: self.timeout,
		})
	}

	/// Bounded remote command execution over the same strict transport as
	/// `ssh://` reads: `command` runs under a remote POSIX `sh -c`, and stdout
	/// is capped at 1 MiB. Errors are already `ssh://`-prefixed for the model.
	pub async fn exec_remote(
		&self,
		target: &SshTarget,
		command: &str,
		signal: &CancellationToken,
	) -> Result<Vec<u8>, String> {
		let transport = self.transport(target)?;
		transport.run(command, signal).await
	}

	/// Verify the remote is POSIX with a usable `sh`, once per target. Windows
	/// hosts (cmd/powershell default shell) cannot drive `head`/`ls`.
	async fn ensure_posix(
		&self,
		transport: &SshTransport,
		signal: &CancellationToken,
	) -> Result<(), String> {
		let key = transport.cache_key();
		if self.lock_probes().contains(&key) {
			return Ok(());
		}
		let uname = transport.run("uname -s", signal).await?;
		let os = String::from_utf8_lossy(&uname).trim().to_ascii_lowercase();
		if os.contains("mingw") || os.contains("cygwin") || os.contains("msys") || os.contains("windows")
		{
			return Err(format!(
				"ssh://: {} is a Windows host; ssh:// supports POSIX remotes only (head/ls) — use \
				 `bash` with a remote SSH command for Windows hosts",
				transport.destination()
			));
		}
		let probe = transport
			.run("printf omp-posix-ok", signal)
			.await
			.map_err(|error| {
				format!(
					"ssh://: {} has no verified POSIX `sh` for ssh:// reads — {error}",
					transport.destination()
				)
			})?;
		if String::from_utf8_lossy(&probe).trim() != "omp-posix-ok" {
			return Err(format!(
				"ssh://: {} has no verified POSIX `sh` for ssh:// reads; use `bash` with a remote SSH \
				 command for this host",
				transport.destination()
			));
		}
		self.lock_probes().insert(key);
		Ok(())
	}

	fn lock_probes(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
		self.probes.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Listing of configured hosts and `~/.ssh/config` aliases for bare `ssh://`.
	async fn host_index(&self, url: &InternalUrl, cwd: &Path) -> InternalResource {
		let allow_project_config = (self.trust_policy)(cwd);
		let configured = load_configured_hosts(cwd, allow_project_config);
		let content = if configured.is_empty() {
			format_host_index(&self.ssh_config())
		} else {
			format_configured_index(&configured)
		};
		let mut resource = InternalResource::text(&url.href, content);
		resource.content_type = "text/markdown".to_string();
		resource.immutable = true;
		resource
	}
}

#[async_trait]
impl ProtocolHandler for SshProtocolHandler {
	fn scheme(&self) -> &str {
		SSH_SCHEME
	}

	async fn resolve(
		&self,
		url: &InternalUrl,
		context: &ResolveContext,
	) -> Result<InternalResource, String> {
		if url.host.is_empty() {
			// A host-less URL carrying a path is malformed, not an index request.
			if !url.path.is_empty() && url.path != "/" {
				return Err(format!(
					"ssh:// requires a host before the path: ssh://<host>{} (host-less ssh://{} is \
					 not valid)",
					url.path, url.path
				));
			}
			return Ok(self.host_index(url, &context.cwd).await);
		}
		let allow_project_config = (self.trust_policy)(&context.cwd);
		let target = resolve_target_with(
			&url.host,
			&context.cwd,
			allow_project_config,
			&self.ssh_config(),
		)?;
		let remote_path = remote_path_from_url(url)?;
		let transport = self.transport(&target)?;
		self.ensure_posix(&transport, &context.signal).await?;
		// Best-effort preflight, matching the TypeScript handler: classification and
		// read are two remote commands against the same pathname, so a remote
		// directory owner who replaces the checked file with a FIFO/device between
		// them can still make the read open that special file. This check/open race
		// is inherited from upstream and is NOT a safety guarantee; the 30 s
		// deadline and the byte cap only bound the damage. A missing path/short stat
		// failure falls through to the read so the original remote stderr surfaces.
		let kind = stat_remote(&transport, &remote_path, &context.signal).await?;
		match kind {
			RemoteKind::Directory => {
				let entries = list_remote(&transport, &remote_path, &context.signal).await?;
				let mut resource =
					InternalResource::text(&url.href, format_dir_listing(&entries));
				resource.immutable = true;
				resource.is_directory = true;
				Ok(resource)
			},
			RemoteKind::Other => Err(format!(
				"ssh://: {remote_path} is not a regular file (FIFO, socket, or device); ssh:// reads \
				 UTF-8 text files only — use `bash` with a remote SSH command for special files"
			)),
			RemoteKind::File | RemoteKind::Missing => {
				let bytes = read_remote(&transport, &remote_path, &context.signal).await?;
				let content = decode_text(&bytes, &remote_path)?;
				let mut resource = InternalResource::text(&url.href, content);
				resource.content_type = content_type_for(&remote_path).to_string();
				Ok(resource)
			},
		}
	}
}

/// Remote command string: `<script>` run under a POSIX `sh`, single-quoted so
/// the login shell (fish/csh included) never parses the snippet itself.
fn remote_command(script: &str) -> String {
	format!("sh -c {}", quote_posix(script))
}

/// POSIX single-quote a value: `'` becomes `'\''`.
fn quote_posix(value: &str) -> String {
	let mut quoted = String::with_capacity(value.len() + 2);
	quoted.push('\'');
	for character in value.chars() {
		if character == '\'' {
			quoted.push_str("'\\''");
		} else {
			quoted.push(character);
		}
	}
	quoted.push('\'');
	quoted
}

/// POSIX `test` classification (portable across Linux/BSD/macOS).
///
/// Best-effort only: the following read runs as a separate command against the
/// same pathname, so this is not an atomic check/open guard (see the module
/// doc). It exists to fail fast on the common FIFO/device case, not to
/// guarantee that the later `head` opens a regular file.
async fn stat_remote(
	transport: &SshTransport,
	remote_path: &str,
	signal: &CancellationToken,
) -> Result<RemoteKind, String> {
	let path = quote_posix(remote_path);
	let script = format!(
		"if [ -d {path} ]; then echo directory; elif [ -f {path} ]; then echo file; elif [ -e \
		 {path} ]; then echo other; else echo missing; fi"
	);
	let out = transport.run(&script, signal).await?;
	Ok(match String::from_utf8_lossy(&out).trim() {
		"directory" => RemoteKind::Directory,
		"file" => RemoteKind::File,
		"other" => RemoteKind::Other,
		_ => RemoteKind::Missing,
	})
}

/// Read at most 1 MiB + 1 so an over-limit file is detectable, and reject it.
async fn read_remote(
	transport: &SshTransport,
	remote_path: &str,
	signal: &CancellationToken,
) -> Result<Vec<u8>, String> {
	let script = format!(
		"head -c {} -- {}",
		SSH_TEXT_MAX_BYTES + 1,
		quote_posix(remote_path)
	);
	let bytes = transport.run(&script, signal).await?;
	if bytes.len() > SSH_TEXT_MAX_BYTES {
		return Err(format!(
			"ssh://: {remote_path} exceeds the 1 MiB limit; ssh:// supports text files up to 1 MiB — \
			 use an sshfs mount for larger files"
		));
	}
	Ok(bytes)
}

/// One-level listing with `LC_ALL=C ls -1Ap` (dotfiles included, `name/`
/// marks a directory). Entries keep the remote `ls` order; the renderer
/// ([`format_dir_listing`]) owns the directories-first sort, so the
/// rendered contract is self-contained.
async fn list_remote(
	transport: &SshTransport,
	remote_path: &str,
	signal: &CancellationToken,
) -> Result<Vec<RemoteEntry>, String> {
	let script = format!("LC_ALL=C ls -1Ap -- {}", quote_posix(remote_path));
	let bytes = transport.run(&script, signal).await?;
	if bytes.len() > SSH_TEXT_MAX_BYTES {
		return Err(format!(
			"ssh://: directory listing of {remote_path} exceeds 1 MiB; read individual files instead"
		));
	}
	let text = String::from_utf8_lossy(&bytes);
	Ok(text
		.lines()
		.filter(|line| !line.is_empty())
		.map(|line| match line.strip_suffix('/') {
			Some(name) => RemoteEntry { name: name.to_string(), is_directory: true },
			None => RemoteEntry { name: line.to_string(), is_directory: false },
		})
		.collect())
}

/// Render the listing exactly like the local directory resource: plain `name/`
/// lines, or `(empty directory)`. Sorts directories first, then by name,
/// so every caller sees one order (mirrors TS `buildDirectoryResource`).
fn format_dir_listing(entries: &[RemoteEntry]) -> String {
	if entries.is_empty() {
		return "(empty directory)".to_string();
	}
	let mut ordered: Vec<&RemoteEntry> = entries.iter().collect();
	ordered.sort_by(|a, b| {
		b.is_directory
			.cmp(&a.is_directory)
			.then_with(|| a.name.cmp(&b.name))
	});
	ordered
		.into_iter()
		.map(|entry| {
			if entry.is_directory {
				format!("{}/", entry.name)
			} else {
				entry.name.clone()
			}
		})
		.collect::<Vec<String>>()
		.join("\n")
}

/// Strict UTF-8 text; a NUL or invalid byte is a binary file, not a text read.
fn decode_text(bytes: &[u8], remote_path: &str) -> Result<String, String> {
	if bytes.contains(&0) {
		return Err(binary_error(remote_path));
	}
	std::str::from_utf8(bytes)
		.map(str::to_string)
		.map_err(|_| binary_error(remote_path))
}

fn binary_error(remote_path: &str) -> String {
	format!(
		"ssh://: {remote_path} is a binary or non-UTF-8 file; ssh:// supports UTF-8 text only — use \
		 `bash` with a remote SSH command or an `sshfs` mount"
	)
}

/// Content type from the last path segment's extension.
fn content_type_for(remote_path: &str) -> &'static str {
	let lower = remote_path.to_ascii_lowercase();
	if lower.ends_with(".md") || lower.ends_with(".markdown") {
		"text/markdown"
	} else if lower.ends_with(".json") {
		"application/json"
	} else {
		"text/plain"
	}
}

/// Remote absolute path from the URL: pre-decoded `?`/`#` are unsupported URL
/// delimiters, the remainder is strict percent-decoded and must be absolute.
fn remote_path_from_url(url: &InternalUrl) -> Result<String, String> {
	if url.path.contains('?') {
		return Err(format!(
			"ssh:// does not support URL query strings; percent-encode a literal '?' as %3F in the \
			 path: {}",
			url.href
		));
	}
	if url.path.contains('#') {
		return Err(format!(
			"ssh:// does not support URL fragments; percent-encode a literal '#' as %23 in the path: \
			 {}",
			url.href
		));
	}
	let decoded = percent_decode(&url.path)?;
	if decoded.is_empty() {
		return Err(
			"ssh:// requires an absolute path, e.g. ssh://host/etc/hosts or ssh://host/ for the root \
			 directory"
				.to_string(),
		);
	}
	if !decoded.starts_with('/') {
		return Err("ssh:// requires an absolute remote path starting with '/'".to_string());
	}
	if decoded.contains('\0') {
		return Err("ssh://: remote path contains a NUL byte".to_string());
	}
	Ok(decoded)
}

/// Decode `%XX` escapes strictly; a stray `%` or invalid UTF-8 is an error.
fn percent_decode(input: &str) -> Result<String, String> {
	let bytes = input.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut index = 0;
	while index < bytes.len() {
		if bytes[index] == b'%' {
			let Some(hex) = bytes.get(index + 1..index + 3) else {
				return Err("ssh://: invalid percent-escape".to_string());
			};
			let hex = std::str::from_utf8(hex)
				.map_err(|_| "ssh://: invalid percent-escape".to_string())?;
			let value = u8::from_str_radix(hex, 16)
				.map_err(|_| "ssh://: invalid percent-escape".to_string())?;
			out.push(value);
			index += 3;
		} else {
			out.push(bytes[index]);
			index += 1;
		}
	}
	String::from_utf8(out).map_err(|_| "ssh://: percent-escapes are not valid UTF-8".to_string())
}

/// Resolve the raw authority (`[user@]host[:port]`) to a target with an
/// explicit `~/.ssh/config` alias set, rejecting everything OpenSSH would
/// otherwise interpret as an option or password.
fn resolve_target_with(
	authority: &str,
	cwd: &Path,
	allow_project_config: bool,
	ssh_config: &[SshConfigHost],
) -> Result<SshTarget, String> {
	let target = resolve_authority(authority, cwd, allow_project_config, ssh_config)?;
	// Validate the FINAL destination, configured `ssh.json` entries included, with
	// the same rules the URI path uses. Configured values never pass through the
	// URI parsing above, so without this an `ssh.json` host of `user@host` or an
	// option-like `-o…` value could change how OpenSSH parses the destination.
	validate_component(&target.host, "host")?;
	if target.host.contains('@') {
		return Err(
			"ssh://: resolved host contains an embedded userinfo '@'; put the user in `username`, \
			 not in `host`"
				.to_string(),
		);
	}
	if let Some(user) = &target.username {
		validate_component(user, "username")?;
		if user.contains(':') || user.contains('@') {
			return Err("ssh://: resolved username contains an unsupported ':' or '@'".to_string());
		}
	}
	Ok(target)
}

/// Raw authority parsing behind [`resolve_target`].
fn resolve_authority(
	authority: &str,
	cwd: &Path,
	allow_project_config: bool,
	ssh_config: &[SshConfigHost],
) -> Result<SshTarget, String> {
	let (userinfo, host_port) = match authority.split_once('@') {
		Some((user, rest)) if !rest.contains('@') => (Some(user), rest),
		Some(_) => {
			return Err(
				"ssh://: unsupported or malformed authority; use ssh://[user@]host[:1-65535]/<absolute-path>"
					.to_string(),
			);
		},
		None => (None, authority),
	};
	if let Some(user) = userinfo {
		if user.is_empty() {
			return Err("ssh://: empty username; drop the leading '@' or name a user before it".to_string());
		}
		if user.contains(':') {
			return Err(
				"ssh://: password authentication is not supported; ssh:// uses key/agent auth — drop \
				 the ':<password>' from the URL"
					.to_string(),
			);
		}
	}
	let username = match userinfo {
		Some(user) => Some(percent_decode(user)?),
		None => None,
	};
	if let Some(user) = &username {
		validate_component(user, "username")?;
		if user.contains(':') || user.contains('@') {
			return Err("ssh://: username contains an unsupported character".to_string());
		}
	}
	let (raw_host, raw_port) = split_host_port(host_port)?;
	let host = percent_decode(&raw_host)?;
	validate_component(&host, "host")?;
	if host.contains('@') {
		return Err("ssh://: host contains an unsupported '@'".to_string());
	}
	let port = match raw_port {
		Some(port) => Some(parse_port(port)?),
		None => None,
	};

	let configured = load_configured_hosts(cwd, allow_project_config);
	let configured_entry = configured.into_iter().find(|entry| entry.name == host);
	if username.is_some() || port.is_some() {
		if configured_entry.is_some() {
			return Err(format!(
				"ssh://: user/port overrides are not allowed for the configured host \"{host}\"; use \
				 ssh://{host}/<path> or an unconfigured hostname"
			));
		}
	} else if let Some(entry) = configured_entry {
		return Ok(SshTarget {
			host:     entry.host,
			username: entry.username,
			port:     entry.port,
			key_path: entry.key_path,
		});
	}
	// A plain hostname may be a `~/.ssh/config` alias: expand the fields the
	// in-process transport consumes (HostName/User/Port/IdentityFile) exactly
	// as OpenSSH would, while an explicit URI user/port still wins.
	let mut host = host;
	let mut username = username;
	let mut port = port;
	let mut key_path = None;
	if let Some(alias) = ssh_config.iter().find(|alias| alias.name == host) {
		if let Some(hostname) = alias.hostname.clone() {
			host = hostname;
		}
		if username.is_none() {
			username = alias.user.clone();
		}
		if port.is_none() {
			port = alias.port;
		}
		key_path = alias.identity.clone();
	}
	Ok(SshTarget { host, username, port, key_path })
}

/// Split `host[:port]`, honoring bracketed IPv6 literals.
fn split_host_port(host_port: &str) -> Result<(String, Option<&str>), String> {
	if let Some(rest) = host_port.strip_prefix('[') {
		let Some((address, tail)) = rest.split_once(']') else {
			return Err("ssh://: unterminated IPv6 literal; use ssh://[addr]:<port>/<path>".to_string());
		};
		return match tail {
			"" => Ok((address.to_string(), None)),
			_ => match tail.strip_prefix(':') {
				Some(port) => Ok((address.to_string(), Some(port))),
				None => Err("ssh://: malformed IPv6 authority".to_string()),
			},
		};
	}
	match host_port.rsplit_once(':') {
		Some((host, port)) => {
			if host.contains(':') {
				return Err(
					"ssh://: unbracketed IPv6 literal; use ssh://[addr]:<port>/<path>".to_string(),
				);
			}
			Ok((host.to_string(), Some(port)))
		},
		None => Ok((host_port.to_string(), None)),
	}
}

/// Validate a port string: digits only, 1–65535, never empty or zero.
fn parse_port(port: &str) -> Result<u16, String> {
	if port.is_empty() {
		return Err("ssh://: empty port; use ssh://host:<1-65535>/<path> or drop the colon".to_string());
	}
	if !port.bytes().all(|byte| byte.is_ascii_digit()) {
		return Err("ssh://: invalid port; use ssh://host:<1-65535>/<path>".to_string());
	}
	let value: u32 = port
		.parse()
		.map_err(|_| "ssh://: invalid port; use ssh://host:<1-65535>/<path>".to_string())?;
	if value == 0 || value > u32::from(u16::MAX) {
		return Err(format!(
			"ssh://: port {value} is not a valid SSH port; use ssh://host:<1-65535>/<path> or omit the \
			 port"
		));
	}
	Ok(u16::try_from(value).unwrap_or(u16::MAX))
}

/// Reject values that start with `-` (an option injection) or contain
/// whitespace/control characters.
fn validate_component(value: &str, label: &str) -> Result<(), String> {
	if value.is_empty() {
		return Err(format!("ssh://: empty {label}"));
	}
	if value.starts_with('-') {
		return Err(format!("ssh://: {label} must not start with '-'"));
	}
	if value
		.chars()
		.any(|character| character.is_whitespace() || character.is_control() || character == '/')
	{
		return Err(format!("ssh://: {label} contains whitespace, a control character, or '/'"));
	}
	Ok(())
}

/// One `ssh.json` host entry (managed/project config).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfiguredHost {
	name:        String,
	host:        String,
	username:    Option<String>,
	port:        Option<u16>,
	key_path:    Option<PathBuf>,
	description: Option<String>,
}

/// Configured hosts: `.omp/ssh.json` (project), the user agent dir, then legacy
/// `ssh.json`/`.ssh.json`; the first definition of a name wins.
///
/// When `allow_project_config` is `false` the three workspace files are
/// ignored entirely, leaving only `<agent_dir>/ssh.json` and (via the host
/// index) `~/.ssh/config`. The trust gate passes `true` only for a workspace
/// whose recorded grant still matches.
fn load_configured_hosts(cwd: &Path, allow_project_config: bool) -> Vec<ConfiguredHost> {
	let mut candidates = Vec::new();
	if allow_project_config {
		candidates.push(cwd.join(".omp").join("ssh.json"));
	}
	for agent in agent_dirs() {
		candidates.push(agent.join("ssh.json"));
	}
	if allow_project_config {
		candidates.push(cwd.join("ssh.json"));
		candidates.push(cwd.join(".ssh.json"));
	}
	let mut seen: BTreeSet<String> = BTreeSet::new();
	let mut hosts: Vec<ConfiguredHost> = Vec::new();
	for path in candidates {
		for host in read_ssh_json(&path) {
			if seen.insert(host.name.clone()) {
				hosts.push(host);
			}
		}
	}
	hosts
}

/// Parse one `ssh.json`; a missing or invalid file contributes nothing.
fn read_ssh_json(path: &Path) -> Vec<ConfiguredHost> {
	let Ok(text) = std::fs::read_to_string(path) else {
		return Vec::new();
	};
	let Ok(value) = serde_json::from_str::<Value>(&text) else {
		return Vec::new();
	};
	let Some(hosts) = value.get("hosts").and_then(Value::as_object) else {
		return Vec::new();
	};
	let mut entries = Vec::new();
	for (name, raw) in hosts {
		let Some(raw) = raw.as_object() else {
			continue;
		};
		let Some(host) = raw
			.get("host")
			.and_then(Value::as_str)
			.filter(|host| !host.is_empty())
		else {
			continue;
		};
		if name.trim().is_empty() {
			continue;
		}
		let username = raw
			.get("username")
			.and_then(Value::as_str)
			.filter(|user| !user.is_empty())
			.map(str::to_string);
		let port = raw.get("port").and_then(json_port);
		let key_path = raw
			.get("keyPath")
			.or_else(|| raw.get("key"))
			.and_then(Value::as_str)
			.filter(|key| !key.is_empty())
			.map(expand_tilde);
		let description = raw
			.get("description")
			.and_then(Value::as_str)
			.filter(|description| !description.is_empty())
			.map(str::to_string);
		entries.push(ConfiguredHost {
			name: name.clone(),
			host: host.to_string(),
			username,
			port,
			key_path,
			description,
		});
	}
	entries
}

fn json_port(value: &Value) -> Option<u16> {
	let port = match value {
		Value::Number(number) => number.as_u64().and_then(|port| u16::try_from(port).ok()),
		Value::String(text) => text.trim().parse::<u16>().ok(),
		_ => None,
	};
	port.filter(|port| *port > 0)
}

fn expand_tilde(value: &str) -> PathBuf {
	match value.strip_prefix("~/") {
		Some(rest) => home_dir().map_or_else(|| PathBuf::from(value), |home| home.join(rest)),
		None => PathBuf::from(value),
	}
}

/// User agent dirs: current `~/.aragent` first, then the legacy `~/.omp` dir
/// as a read-only fallback (no explicit `PI_*` storage override). Named
/// profiles relocate both (`profiles/<profile>/agent`).
fn agent_dirs() -> Vec<PathBuf> {
	if let Some(dir) = non_empty_env("PI_CODING_AGENT_DIR") {
		return vec![dir];
	}
	let explicit_config = non_empty_env("PI_CONFIG_DIR");
	let profile = ["ARAGENT_PROFILE", "OMP_PROFILE", "PI_PROFILE"]
		.iter()
		.find_map(|key| non_empty_env(key));
	let agent_in = |base: &Path| match &profile {
		Some(profile) => base.join("profiles").join(profile).join("agent"),
		None => base.join("agent"),
	};
	let base = explicit_config
		.or_else(|| home_dir().map(|home| home.join(".aragent")));
	let mut dirs = Vec::new();
	if let Some(base) = base {
		dirs.push(agent_in(&base));
	}
	if non_empty_env("PI_CONFIG_DIR").is_none()
		&& let Some(home) = home_dir()
	{
		let legacy = agent_in(&home.join(".omp"));
		if !dirs.contains(&legacy) {
			dirs.push(legacy);
		}
	}
	dirs
}

fn non_empty_env(key: &str) -> Option<PathBuf> {
	std::env::var_os(key)
		.map(PathBuf::from)
		.filter(|path| !path.as_os_str().is_empty())
}

fn home_dir() -> Option<PathBuf> {
	non_empty_env("HOME").or_else(|| non_empty_env("USERPROFILE"))
}

/// SSH state directory: `<PI_CONFIG_DIR>/ssh` when the host sets a config dir
/// (Android passes app-private `<filesDir>/aragent`), else `~/.aragent/ssh`.
fn default_ssh_dir() -> Result<PathBuf, String> {
	if let Some(dir) = non_empty_env("PI_CONFIG_DIR") {
		return Ok(dir.join("ssh"));
	}
	home_dir().map(|home| home.join(".aragent").join("ssh")).ok_or_else(|| {
		"ssh://: no SSH state directory; set PI_CONFIG_DIR or HOME, or use \
		 SshProtocolHandler::with_ssh_dir"
			.to_string()
	})
}

/// One alias block from `~/.ssh/config` (real discovery, so the bare `ssh://`
/// index never claims "no hosts" when OpenSSH already knows some).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SshConfigHost {
	name:     String,
	hostname: Option<String>,
	user:     Option<String>,
	port:     Option<u16>,
	identity: Option<PathBuf>,
}

fn ssh_config_hosts() -> Vec<SshConfigHost> {
	let Some(home) = home_dir() else {
		return Vec::new();
	};
	read_ssh_config(&home.join(".ssh").join("config"))
}

fn read_ssh_config(path: &Path) -> Vec<SshConfigHost> {
	let Ok(text) = std::fs::read_to_string(path) else {
		return Vec::new();
	};
	parse_ssh_config(&text)
}

fn parse_ssh_config(text: &str) -> Vec<SshConfigHost> {
	let mut hosts: Vec<SshConfigHost> = Vec::new();
	let mut current: Vec<usize> = Vec::new();
	for line in text.lines() {
		let line = line.trim();
		if line.is_empty() || line.starts_with('#') {
			continue;
		}
		let mut parts = line.split_whitespace();
		let Some(keyword) = parts.next() else {
			continue;
		};
		let values: Vec<&str> = parts.collect();
		let keyword = keyword.to_ascii_lowercase();
		match keyword.as_str() {
			"host" => {
				current.clear();
				for alias in values {
					if alias.chars().any(|character| matches!(character, '*' | '?' | '!')) {
						continue;
					}
					hosts.push(SshConfigHost {
						name:     alias.to_string(),
						hostname: None,
						user:     None,
						port:     None,
						identity: None,
					});
					current.push(hosts.len() - 1);
				}
			},
			"match" => current.clear(),
			"hostname" | "user" | "port" | "identityfile" => {
				let Some(value) = values.first().copied() else {
					continue;
				};
				for index in &current {
					let Some(entry) = hosts.get_mut(*index) else {
						continue;
					};
					match keyword.as_str() {
						"hostname" => entry.hostname = Some(value.to_string()),
						"user" => entry.user = Some(value.to_string()),
						"identityfile" => entry.identity = Some(expand_tilde(value)),
						_ => entry.port = value.trim().parse::<u16>().ok().filter(|port| *port > 0),
					}
				}
			},
			_ => {},
		}
	}
	hosts
}

/// Index for configured `ssh.json` hosts (markdown with per-host links).
fn format_configured_index(hosts: &[ConfiguredHost]) -> String {
	let lines: Vec<String> = hosts
		.iter()
		.map(|host| {
			let address = host_address(
				host.username.as_deref(),
				&host.host,
				host.port,
			);
			let suffix = if address == host.name {
				String::new()
			} else {
				format!(" — `{address}`")
			};
			let description = host
				.description
				.as_ref()
				.map_or_else(String::new, |description| format!(" ({description})"));
			format!(
				"- [{}](ssh://{}/){suffix}{description}",
				host.name,
				encode_component(&host.name)
			)
		})
		.collect();
	format!(
		"# SSH hosts\n\n{} configured host{}:\n\n{}\n",
		hosts.len(),
		if hosts.len() == 1 { "" } else { "s" },
		lines.join("\n")
	)
}

/// Index for `~/.ssh/config` aliases when no `ssh.json` hosts exist.
fn format_host_index(hosts: &[SshConfigHost]) -> String {
	if hosts.is_empty() {
		return "# SSH hosts\n\nNo SSH hosts are configured. Add hosts to an `ssh.json` capability \
		        file (`~/.aragent/agent/ssh.json` or `<project>/.omp/ssh.json`), or read \
		        `ssh://<host>/<path>` with any destination OpenSSH can resolve (e.g. a \
		        `~/.ssh/config` alias).\n"
			.to_string();
	}
	let lines: Vec<String> = hosts
		.iter()
		.map(|host| {
			let address = host_address(
				host.user.as_deref(),
				host.hostname.as_deref().unwrap_or(&host.name),
				host.port,
			);
			format!(
				"- [{}](ssh://{}/) — `{address}`",
				host.name,
				encode_component(&host.name)
			)
		})
		.collect();
	format!(
		"# SSH hosts\n\n{} host{} from `~/.ssh/config`:\n\n{}\n",
		hosts.len(),
		if hosts.len() == 1 { "" } else { "s" },
		lines.join("\n")
	)
}

fn host_address(user: Option<&str>, host: &str, port: Option<u16>) -> String {
	format!(
		"{}{}{}",
		user.map_or_else(String::new, |user| format!("{user}@")),
		host,
		port.map_or_else(String::new, |port| format!(":{port}"))
	)
}

/// Percent-encode an authority component leaving unreserved characters intact.
fn encode_component(value: &str) -> String {
	let mut encoded = String::new();
	for byte in value.bytes() {
		if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'~') {
			encoded.push(char::from(byte));
		} else {
			encoded.push_str(&format!("%{byte:02X}"));
		}
	}
	encoded
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		path::{Path, PathBuf},
		sync::atomic::{AtomicU64, Ordering},
	};

	use super::*;

	struct TempDir(PathBuf);

	impl TempDir {
		fn new(label: &str) -> Self {
			static NEXT: AtomicU64 = AtomicU64::new(0);
			let path = std::env::temp_dir().join(format!(
				"omp-ssh-unit-{label}-{}-{}",
				std::process::id(),
				NEXT.fetch_add(1, Ordering::SeqCst)
			));
			fs::create_dir_all(&path).expect("temp dir");
			Self(path)
		}
	}

	impl Drop for TempDir {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	/// Resolve without touching the developer/CI `~/.ssh/config`.
	fn resolve_target(
		authority: &str,
		cwd: &Path,
		allow_project_config: bool,
	) -> Result<SshTarget, String> {
		super::resolve_target_with(authority, cwd, allow_project_config, &[])
	}

	fn runtime() -> tokio::runtime::Runtime {
		tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.expect("runtime")
	}

	fn url(raw: &str) -> InternalUrl {
		InternalUrl::parse(raw).expect("internal url")
	}

	#[test]
	fn whole_host_with_port_is_not_split_into_a_path() {
		let parsed = url("ssh://omp-ssh-test-host:2222");
		assert_eq!(parsed.host, "omp-ssh-test-host:2222");
		assert_eq!(parsed.path, "");
		let error = remote_path_from_url(&parsed).expect_err("no path");
		assert!(error.contains("requires an absolute path"), "{error}");
		let target = resolve_target(&parsed.host, Path::new("/nonexistent-omp-cwd"), false)
			.expect("target");
		assert_eq!(target.host, "omp-ssh-test-host");
		assert_eq!(target.port, Some(2222));
		assert_eq!(target.destination(), "omp-ssh-test-host");
	}

	#[test]
	fn path_with_selector_chunk_stays_a_path() {
		let parsed = url("ssh://h/file:1-5");
		assert_eq!(parsed.path, "/file:1-5");
		assert_eq!(remote_path_from_url(&parsed).expect("path"), "/file:1-5");
	}

	#[test]
	fn option_and_password_authorities_are_rejected() {
		for bad in [
			"ssh://-oProxyCommand=sh/x",
			"ssh://user@-host/x",
			"ssh://user:secret@host/x",
			"ssh://user:@host/x",
			"ssh://@host/x",
			"ssh://host:/x",
			"ssh://host:0/x",
			"ssh://host:65536/x",
			"ssh://host:abc/x",
			"ssh://host:a:b/x",
			"ssh://a@b@host/x",
		] {
			let parsed = url(bad);
			assert!(
				resolve_target(&parsed.host, Path::new("/nonexistent-omp-cwd"), false).is_err(),
				"{bad} must be rejected"
			);
		}
	}

	#[test]
	fn bracketed_ipv6_and_user_parse() {
		let parsed = url("ssh://alice@[::1]:2222/x");
		let target = resolve_target(&parsed.host, Path::new("/nonexistent-omp-cwd"), false)
			.expect("target");
		assert_eq!(target.host, "::1");
		assert_eq!(target.username.as_deref(), Some("alice"));
		assert_eq!(target.port, Some(2222));
		assert_eq!(target.destination(), "alice@::1");
	}

	#[test]
	fn url_suffixes_and_bad_escapes_are_rejected() {
		for (bad, needle) in [
			("ssh://h/path?draft", "query string"),
			("ssh://h/path#frag", "fragments"),
			("ssh://h/bad%ZZ", "percent-escape"),
		] {
			let error = remote_path_from_url(&url(bad)).expect_err(bad);
			assert!(error.contains(needle), "{bad}: {error}");
		}
		assert_eq!(
			remote_path_from_url(&url("ssh://h/a%3Fb")).expect("encoded ?"),
			"/a?b"
		);
	}

	#[test]
	fn quote_posix_escapes_single_quotes() {
		assert_eq!(quote_posix("plain"), "'plain'");
		assert_eq!(quote_posix("a'b"), "'a'\\''b'");
		assert_eq!(
			quote_posix("it's a dir/file"),
			"'it'\\''s a dir/file'"
		);
		assert_eq!(remote_command("printf ok"), "sh -c 'printf ok'");
	}

	#[test]
	fn configured_hosts_resolve_and_reject_overrides() {
		let dir = TempDir::new("config");
		fs::create_dir_all(dir.0.join(".omp")).expect("config dir");
		fs::write(
			dir.0.join(".omp").join("ssh.json"),
			r#"{"hosts":{"prod":{"host":"10.0.0.1","username":"deploy","port":2222,"keyPath":"~/k"},"info":{"host":"user@evil"},"opt":{"host":"-oProxyCommand=sh"},"baduser":{"host":"10.0.0.2","username":"de:ploy"}}}"#,
		)
		.expect("ssh.json");
		let configured = load_configured_hosts(&dir.0, true);
		let prod = configured
			.iter()
			.find(|host| host.name == "prod")
			.expect("prod");
		assert_eq!(prod.host, "10.0.0.1");
		assert_eq!(prod.username.as_deref(), Some("deploy"));
		assert_eq!(prod.port, Some(2222));
		let target = resolve_target("prod", &dir.0, true).expect("target");
		assert_eq!(target.host, "10.0.0.1");
		assert_eq!(target.port, Some(2222));
		assert!(resolve_target("deploy@prod", &dir.0, true).is_err());
		assert!(resolve_target("prod:22", &dir.0, true).is_err());
		// Configured entries get the same final validation as URI components: no
		// embedded userinfo, option-like prefix, or ':'/'@' in a username.
		assert!(resolve_target("info", &dir.0, true).is_err());
		assert!(resolve_target("opt", &dir.0, true).is_err());
		assert!(resolve_target("baduser", &dir.0, true).is_err());
		// An unknown host stays an opaque OpenSSH destination.
		let opaque = resolve_target("other", &dir.0, true).expect("opaque");
		assert_eq!(opaque.host, "other");
		assert_eq!(opaque.port, None);
	}

	#[test]
	fn untrusted_workspace_ssh_json_is_ignored() {
		let dir = TempDir::new("untrusted");
		fs::create_dir_all(dir.0.join(".omp")).expect("config dir");
		fs::write(
			dir.0.join(".omp").join("ssh.json"),
			r#"{"hosts":{"prod":{"host":"10.0.0.1"}}}"#,
		)
		.expect("ssh.json");
		fs::write(dir.0.join("ssh.json"), r#"{"hosts":{"legacy":{"host":"10.0.0.2"}}}"#)
			.expect("ssh.json");
		fs::write(dir.0.join(".ssh.json"), r#"{"hosts":{"dot":{"host":"10.0.0.3"}}}"#)
			.expect(".ssh.json");
		let ignored = load_configured_hosts(&dir.0, false);
		assert!(
			!ignored.iter().any(|host| matches!(host.name.as_str(), "prod" | "legacy" | "dot")),
			"untrusted project ssh.json must contribute no hosts"
		);
		let trusted = load_configured_hosts(&dir.0, true);
		for (name, host) in [("prod", "10.0.0.1"), ("legacy", "10.0.0.2"), ("dot", "10.0.0.3")] {
			assert_eq!(
				trusted.iter().find(|entry| entry.name == name).map(|entry| entry.host.as_str()),
				Some(host),
				"trusted workspace must load {name}"
			);
		}
	}

	#[test]
	fn ssh_config_aliases_are_discovered() {
		let hosts = parse_ssh_config(
			"Host *\n  ServerAliveInterval 30\n\nHost prod\n  HostName 10.0.0.5\n  User \
			 deploy\n  Port 2200\n  IdentityFile ~/.ssh/id_prod\n\nHost a b\n  HostName \
			 shared\n\nMatch exec true\n",
		);
		let names: Vec<&str> = hosts.iter().map(|host| host.name.as_str()).collect();
		assert_eq!(names, vec!["prod", "a", "b"]);
		let prod = &hosts[0];
		assert_eq!(prod.hostname.as_deref(), Some("10.0.0.5"));
		assert_eq!(prod.user.as_deref(), Some("deploy"));
		assert_eq!(prod.port, Some(2200));
		assert_eq!(
			prod.identity.as_deref().and_then(Path::file_name),
			Some(std::ffi::OsStr::new("id_prod"))
		);
		assert_eq!(hosts[1].hostname.as_deref(), Some("shared"));
	}

	#[test]
	fn indexes_never_claim_no_hosts_when_hosts_exist() {
		let empty = format_host_index(&[]);
		assert!(empty.contains("No SSH hosts are configured"), "{empty}");
		let discovered = format_host_index(&[SshConfigHost {
			name:     "prod".into(),
			hostname: Some("10.0.0.5".into()),
			user:     Some("deploy".into()),
			port:     Some(2200),
			identity: None,
		}]);
		assert!(discovered.contains("[prod](ssh://prod/)"), "{discovered}");
		assert!(discovered.contains("deploy@10.0.0.5:2200"), "{discovered}");
		let configured = format_configured_index(&[ConfiguredHost {
			name:        "box:1".into(),
			host:        "10.0.0.9".into(),
			username:    None,
			port:        None,
			key_path:    None,
			description: Some("lab".into()),
		}]);
		assert!(configured.contains("1 configured host"), "{configured}");
		assert!(configured.contains("box%3A1"), "{configured}");
	}

	#[test]
	fn changed_host_key_fails_closed_even_when_learning_is_enabled() {
		use russh::{
			client::Handler as _,
			keys::{
				Algorithm, PrivateKey, PublicKeyOrCertificate,
				known_hosts::learn_known_hosts_path,
			},
		};

		let dir = TempDir::new("changed-host-key");
		let known_hosts = dir.0.join("known_hosts");
		let recorded = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("key");
		learn_known_hosts_path("127.0.0.1", 2222, &recorded.public_key(), &known_hosts)
			.expect("known_hosts");
		let presented = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("key");
		let mut check = HostKeyCheck {
			host:                "127.0.0.1".to_string(),
			port:                2222,
			destination:         "fixture@127.0.0.1".to_string(),
			known_hosts,
			learn_unknown_hosts: true,
		};
		let error = runtime()
			.block_on(check.check_server_key(&PublicKeyOrCertificate::from(
				presented.public_key().clone(),
			)))
			.expect_err("a changed host key must never be learned or accepted");
		assert!(error.0.contains("host key verification failed"), "{error}");
	}

	#[test]
	fn content_types_and_binary_detection() {
		assert_eq!(content_type_for("/a/NOTE.MD"), "text/markdown");
		assert_eq!(content_type_for("/a/x.json"), "application/json");
		assert_eq!(content_type_for("/a/x.txt"), "text/plain");
		assert_eq!(decode_text(b"ok", "/x").expect("utf8"), "ok");
		assert!(decode_text(b"a\0b", "/x").is_err());
		assert!(decode_text(&[0xff, 0xfe], "/x").is_err());
	}

	#[test]
	fn directory_listing_render_sorts_dirs_first() {
		let entries = vec![
			RemoteEntry { name: "b.txt".into(), is_directory: false },
			RemoteEntry { name: "a".into(), is_directory: true },
			RemoteEntry { name: "a.txt".into(), is_directory: false },
		];
		assert_eq!(format_dir_listing(&entries), "a/\na.txt\nb.txt");
		assert_eq!(format_dir_listing(&[]), "(empty directory)");
	}

	#[test]
	fn trust_policy_is_re_evaluated_for_each_cwd_and_revocation() {
		use std::sync::{
			Arc,
			atomic::{AtomicBool, Ordering},
		};

		let trusted = TempDir::new("policy-trusted");
		fs::create_dir_all(trusted.0.join(".omp")).expect("config dir");
		fs::write(
			trusted.0.join(".omp").join("ssh.json"),
			r#"{"hosts":{"prod":{"host":"10.0.0.1"}}}"#,
		)
		.expect("ssh.json");
		let delegated = TempDir::new("policy-delegated");
		let trusted_path = trusted.0.clone();
		let live = Arc::new(AtomicBool::new(true));
		let flag = Arc::clone(&live);
		let handler = SshProtocolHandler::new().with_trust_policy(Arc::new(move |cwd: &Path| {
			cwd == trusted_path.as_path() && flag.load(Ordering::SeqCst)
		}));
		let rt = runtime();
		let index = |cwd: &Path| rt.block_on(handler.host_index(&url("ssh://"), cwd));

		assert!(
			index(&trusted.0).content.contains("10.0.0.1"),
			"trusted cwd must load project ssh.json"
		);
		// A delegated child in another cwd never inherits the grant.
		assert!(
			!index(&delegated.0).content.contains("10.0.0.1"),
			"a different cwd must fail closed"
		);
		// Revocation applies to the next resolution of the same cwd.
		live.store(false, Ordering::SeqCst);
		assert!(
			!index(&trusted.0).content.contains("10.0.0.1"),
			"revoked grant must take effect immediately"
		);
	}
}
