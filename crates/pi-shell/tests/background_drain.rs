//! Post-exit pipe drain stays bounded when a background child holds stderr.
//!
//! `sleep 60 >&2 &` exits the foreground shell immediately while the
//! background job keeps the merged pipe's stderr write end open. The pi-shell
//! post-exit drain must return after its 2 s hard cap instead of waiting for
//! the child to finish.
#![cfg(unix)]

use std::time::{Duration, Instant};

use pi_shell::{ShellExecuteOptions, cancel::CancelToken, execute_shell};

#[tokio::test(flavor = "multi_thread")]
async fn background_stderr_holder_returns_within_drain_cap() {
	let started = Instant::now();
	let options =
		ShellExecuteOptions { command: "sleep 60 >&2 &".to_string(), ..Default::default() };
	let result = tokio::time::timeout(
		Duration::from_secs(6),
		execute_shell(options, None, CancelToken::default()),
	)
	.await
	.expect("post-exit drain must not wait for the background job")
	.expect("one-shot shell execution");
	assert_eq!(result.exit_code, Some(0));
	let elapsed = started.elapsed();
	assert!(elapsed < Duration::from_secs(4), "drain exceeded 2s cap: {elapsed:?}");
}
