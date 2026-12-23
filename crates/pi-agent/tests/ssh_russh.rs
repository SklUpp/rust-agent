//! In-process `russh` server fixture for the `ssh://` transport.
//!
//! No `sshd`, `ssh`, or `ssh-keygen` binary is involved: the fixture generates
//! ed25519 host/client keys in memory, pins the host key with
//! `learn_known_hosts_path`, authenticates the client public key, and executes
//! the remote command with the local `sh` so reads/listings exercise the real
//! `head`/`ls` scripts.

#![cfg(unix)]

use std::{
	fs,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};

use pi_agent::{
	CancellationToken,
	tools::{
		internal_urls::{InternalUrl, ProtocolHandler, UrlScope},
		ssh::{SshProtocolHandler, SshTarget},
	},
};
use russh::{
	Channel, ChannelId,
	keys::{
		Algorithm, PrivateKey, PublicKey,
		known_hosts::learn_known_hosts_path,
	},
	server::{Auth, Msg, Session},
};

const TEXT_LIMIT: usize = 1024 * 1024;

struct TempDir(PathBuf);

impl TempDir {
	fn new(label: &str) -> Self {
		static NEXT: AtomicU64 = AtomicU64::new(0);
		let path = std::env::temp_dir().join(format!(
			"omp-ssh-russh-{label}-{}-{}",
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

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
	use std::os::unix::fs::PermissionsExt;
	fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

fn write_identity(dir: &Path, key: &PrivateKey) {
	fs::create_dir_all(dir).expect("identity dir");
	set_mode(dir, 0o700);
	let path = dir.join("id_ed25519");
	let pem = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).expect("openssh key");
	fs::write(&path, pem.as_bytes()).expect("write key");
	set_mode(&path, 0o600);
}

struct Fixture {
	dir:          TempDir,
	remote:       PathBuf,
	port:         u16,
	client_key:   PrivateKey,
	host_public:  PublicKey,
	task:         tokio::task::JoinHandle<()>,
}

impl Fixture {
	async fn start() -> Self {
		let dir = TempDir::new("server");
		let remote = dir.0.join("remote");
		fs::create_dir_all(remote.join("listing").join("beta")).expect("remote dirs");
		fs::write(remote.join("plain.txt"), "fixture text\n").expect("plain");
		fs::write(remote.join("listing").join("alpha.txt"), "a\n").expect("alpha");
		fs::write(remote.join("listing").join("beta").join("deep.txt"), "d\n").expect("deep");
		fs::write(remote.join("big.txt"), vec![b'a'; TEXT_LIMIT + 16]).expect("big");

		let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key");
		let host_public = host_key.public_key().clone();
		let client_key =
			PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("client key");
		let authorized = Arc::new(client_key.public_key().clone());
		let config = Arc::new(russh::server::Config {
			keys:                        vec![host_key],
			auth_rejection_time:         Duration::from_millis(0),
			auth_rejection_time_initial: Some(Duration::from_millis(0)),
			..Default::default()
		});
		let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
			.await
			.expect("bind fixture server");
		let port = listener.local_addr().expect("addr").port();
		let task = tokio::spawn(async move {
			loop {
				let Ok((socket, _)) = listener.accept().await else {
					break;
				};
				let config = Arc::clone(&config);
				let authorized = Arc::clone(&authorized);
				tokio::spawn(async move {
					let _ = russh::server::run_stream(
						config,
						socket,
						FixtureHandler { authorized },
					)
					.await;
				});
			}
		});
		Self { dir, remote, port, client_key, host_public, task }
	}

	/// Client key directory with a pinned host key (the normal accepted path).
	fn trusted_dir(&self, label: &str) -> PathBuf {
		let dir = self.dir.0.join(label);
		write_identity(&dir, &self.client_key);
		let known_hosts = dir.join("known_hosts");
		learn_known_hosts_path(
			"127.0.0.1",
			self.port,
			&self.host_public,
			&known_hosts,
		)
		.expect("learn host key");
		dir
	}

	fn target(&self) -> SshTarget {
		SshTarget {
			host:     "127.0.0.1".to_string(),
			username: Some("fixture".to_string()),
			port:     Some(self.port),
			key_path: None,
		}
	}

	fn handler(&self, dir: &Path) -> SshProtocolHandler {
		SshProtocolHandler::new()
			.with_ssh_dir(dir)
			// Never read the developer/CI `~/.ssh/config` for alias expansion.
			.with_ssh_config_path(dir.join("ssh_config"))
			.with_timeout(Duration::from_secs(5))
	}
}

impl Drop for Fixture {
	fn drop(&mut self) {
		self.task.abort();
	}
}

struct FixtureHandler {
	authorized: Arc<PublicKey>,
}

impl russh::server::Handler for FixtureHandler {
	type Error = russh::Error;

	async fn auth_publickey(
		&mut self,
		_user: &str,
		key: russh::server::VerifiedPublicKey<'_>,
	) -> Result<Auth, Self::Error> {
		Ok(if key.public_key == self.authorized.as_ref() {
			Auth::Accept
		} else {
			Auth::reject()
		})
	}

	async fn channel_open_session(
		&mut self,
		_channel: Channel<Msg>,
		reply: russh::server::ChannelOpenHandle,
		_session: &mut Session,
	) -> Result<(), Self::Error> {
		reply.accept().await;
		Ok(())
	}

	async fn exec_request(
		&mut self,
		channel: ChannelId,
		data: &[u8],
		session: &mut Session,
	) -> Result<(), Self::Error> {
		session.channel_success(channel)?;
		let handle = session.handle();
		let command = String::from_utf8_lossy(data).into_owned();
		tokio::spawn(async move {
			let output = tokio::process::Command::new("sh")
				.arg("-c")
				.arg(&command)
				.kill_on_drop(true)
				.output()
				.await;
			match output {
				Ok(output) => {
					let _ = handle.data(channel, output.stdout).await;
					if !output.stderr.is_empty() {
						let _ = handle.extended_data(channel, 1, output.stderr).await;
					}
					let status = output.status.code().unwrap_or(1).max(0) as u32;
					let _ = handle.exit_status_request(channel, status).await;
				},
				Err(error) => {
					let _ = handle
						.extended_data(channel, 1, format!("fixture: {error}"))
						.await;
					let _ = handle.exit_status_request(channel, 1).await;
				},
			}
			let _ = handle.eof(channel).await;
			let _ = handle.close(channel).await;
		});
		Ok(())
	}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_host_key_is_rejected_until_explicitly_learned() {
	let fixture = Fixture::start().await;
	let dir = fixture.dir.0.join("strict");
	write_identity(&dir, &fixture.client_key);
	let handler = fixture.handler(&dir);
	let signal = CancellationToken::new();

	let error = handler
		.exec_remote(&fixture.target(), "printf hello", &signal)
		.await
		.expect_err("unknown host key must fail closed");
	assert!(error.contains("host key"), "{error}");
	assert!(error.contains("known_hosts"), "{error}");

	// The explicit opt-in records the key, and a later strict handler accepts it.
	let learning = fixture
		.handler(&dir)
		.with_learn_unknown_hosts(true);
	let output = learning
		.exec_remote(&fixture.target(), "printf hello", &signal)
		.await
		.expect("learn then exec");
	assert_eq!(output.as_slice(), b"hello");
	let known_hosts = fs::read_to_string(dir.join("known_hosts")).expect("known_hosts");
	assert!(known_hosts.contains("127.0.0.1"), "{known_hosts}");

	let output = handler
		.exec_remote(&fixture.target(), "printf hello", &signal)
		.await
		.expect("strict handler now trusts the learned key");
	assert_eq!(output.as_slice(), b"hello");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_and_listing_use_bounded_remote_commands() {
	let fixture = Fixture::start().await;
	let dir = fixture.trusted_dir("read");
	let handler = fixture.handler(&dir);
	let scope = UrlScope::default();
	let signal = CancellationToken::new();
	let context = scope.resolve_context(&fixture.remote, &signal);

	let plain = handler
		.resolve(
			&InternalUrl::parse(&format!(
				"ssh://fixture@127.0.0.1:{}{}",
				fixture.port,
				fixture.remote.join("plain.txt").display()
			))
			.expect("url"),
			&context,
		)
		.await
		.expect("read plain");
	assert_eq!(plain.content, "fixture text\n");
	assert_eq!(plain.content_type, "text/plain");

	let listing = handler
		.resolve(
			&InternalUrl::parse(&format!(
				"ssh://fixture@127.0.0.1:{}{}",
				fixture.port,
				fixture.remote.join("listing").display()
			))
			.expect("url"),
			&context,
		)
		.await
		.expect("list directory");
	assert!(listing.is_directory);
	assert_eq!(listing.content, "beta/\nalpha.txt");

	let error = handler
		.resolve(
			&InternalUrl::parse(&format!(
				"ssh://fixture@127.0.0.1:{}{}",
				fixture.port,
				fixture.remote.join("big.txt").display()
			))
			.expect("url"),
			&context,
		)
		.await
		.expect_err("over-limit read");
	assert!(error.contains("exceeds the 1 MiB limit"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_key_authentication_rejects_an_unknown_identity() {
	let fixture = Fixture::start().await;
	let trusted = fixture.trusted_dir("trusted");
	let other = fixture.dir.0.join("other");
	write_identity(
		&other,
		&PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("other key"),
	);
	fs::copy(trusted.join("known_hosts"), other.join("known_hosts")).expect("known_hosts");
	let handler = fixture.handler(&other);
	let error = handler
		.exec_remote(&fixture.target(), "printf hello", &CancellationToken::new())
		.await
		.expect_err("unlisted key must not authenticate");
	assert!(
		error.contains("authentication failed"),
		"{error}"
	);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_and_cancellation_stop_a_long_remote_command() {
	let fixture = Fixture::start().await;
	let dir = fixture.trusted_dir("bounds");
	let handler = fixture
		.handler(&dir)
		.with_timeout(Duration::from_secs(1));

	let started = Instant::now();
	let error = handler
		.exec_remote(&fixture.target(), "sleep 3", &CancellationToken::new())
		.await
		.expect_err("deadline");
	assert!(error.contains("timed out after 1s"), "{error}");
	assert!(
		started.elapsed() < Duration::from_secs(3),
		"deadline must cut the command short: {:?}",
		started.elapsed()
	);

	let signal = CancellationToken::new();
	let cancel = signal.clone();
	let handler = Arc::new(fixture.handler(&dir));
	let target = fixture.target();
	let started = Instant::now();
	let task = tokio::spawn(async move {
		handler.exec_remote(&target, "sleep 3", &signal).await
	});
	tokio::time::sleep(Duration::from_millis(200)).await;
	cancel.cancel();
	let error = task
		.await
		.expect("join")
		.expect_err("cancellation");
	assert!(error.contains("cancelled"), "{error}");
	assert!(
		started.elapsed() < Duration::from_secs(3),
		"cancellation must cut the command short: {:?}",
		started.elapsed()
	);
}
