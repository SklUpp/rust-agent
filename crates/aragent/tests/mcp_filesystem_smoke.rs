#![cfg(unix)]

//! Live external filesystem MCP server smoke test for Termux / Linux (R0.4).
//!
//! Validates:
//! 1. `initialize` against an external stdio filesystem MCP server.
//! 2. `tools/list` enumerating real filesystem tools.
//! 3. `tools/call` executing filesystem operations (list/read) with valid output.
//! 4. Sudden process termination (`kill -9` / `SIGKILL`) triggering automatic
//!    reconnection on the subsequent tool call.
//! 5. Clean `close()` leaving zero zombie processes in the OS process table.
//!
//! Opt-in execution:
//! Set `ARAGENT_LIVE_FILESYSTEM_SMOKE=1` (or `LIVE_MCP_FILESYSTEM=1`).
//! Optional override: `MCP_FILESYSTEM_CMD=/path/to/server`.
//! When opt-in is absent, prerequisites are reported and the test cleanly skips,
//! without pretending a fake in-memory server is an external filesystem server.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pi_agent::mcp::{
	connect_to_server, MCPServerConfig, MCPStdioServerConfig, RequestIdFormat,
};
use serde_json::json;

struct TempDir(PathBuf);

impl TempDir {
	fn new(prefix: &str) -> Self {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.expect("clock before epoch")
			.as_nanos();
		let path =
			std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
		fs::create_dir_all(&path).expect("create temp dir");
		Self(path)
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

struct ServerTarget {
	command: String,
	args: Vec<String>,
}

fn which_cmd(name: &str) -> Option<PathBuf> {
	if let Ok(path_var) = std::env::var("PATH") {
		for dir in std::env::split_paths(&path_var) {
			let candidate = dir.join(name);
			if candidate.is_file() {
				return Some(candidate);
			}
		}
	}
	None
}

fn resolve_server_target(scratch_dir: &Path) -> Option<ServerTarget> {
	// 1. Explicit override via environment variables
	if let Ok(cmd) = std::env::var("MCP_FILESYSTEM_CMD") {
		let trimmed = cmd.trim();
		if !trimmed.is_empty() {
			let args = if let Ok(args_str) = std::env::var("MCP_FILESYSTEM_ARGS") {
				if let Ok(json_args) = serde_json::from_str::<Vec<String>>(&args_str) {
					json_args
				} else {
					args_str.split_whitespace().map(|s| s.to_string()).collect()
				}
			} else {
				vec![scratch_dir.to_string_lossy().to_string()]
			};
			return Some(ServerTarget {
				command: trimmed.to_string(),
				args,
			});
		}
	}

	// 2. Known local Termux / system node_modules paths
	let known_paths = [
		"/data/data/com.termux/files/usr/lib/node_modules/omniroute/node_modules/@modelcontextprotocol/server-filesystem/dist/index.js",
		"/data/data/com.termux/files/usr/lib/node_modules/@modelcontextprotocol/server-filesystem/dist/index.js",
	];
	for script_path in known_paths {
		if Path::new(script_path).exists() {
			let node_bin = which_cmd("node")
				.map(|p| p.to_string_lossy().to_string())
				.unwrap_or_else(|| "node".to_string());
			return Some(ServerTarget {
				command: node_bin,
				args: vec![
					script_path.to_string(),
					scratch_dir.to_string_lossy().to_string(),
				],
			});
		}
	}

	// 3. Executable binary in PATH
	if let Some(bin) = which_cmd("mcp-server-filesystem") {
		return Some(ServerTarget {
			command: bin.to_string_lossy().to_string(),
			args: vec![scratch_dir.to_string_lossy().to_string()],
		});
	}

	// 4. npx fallback
	if let Some(npx) = which_cmd("npx") {
		return Some(ServerTarget {
			command: npx.to_string_lossy().to_string(),
			args: vec![
				"-y".to_string(),
				"@modelcontextprotocol/server-filesystem".to_string(),
				scratch_dir.to_string_lossy().to_string(),
			],
		});
	}

	None
}

// ponytail: reads /proc/[pid]/stat with ps fallback; upgrade to pidfd when minimum kernel permits.
fn find_direct_children() -> Vec<u32> {
	let my_pid = std::process::id();
	let mut children = Vec::new();

	if let Ok(entries) = fs::read_dir("/proc") {
		for entry in entries.flatten() {
			let name = entry.file_name();
			let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
				continue;
			};
			if pid == my_pid {
				continue;
			}
			let stat_path = entry.path().join("stat");
			let Ok(content) = fs::read_to_string(stat_path) else {
				continue;
			};
			if let Some(rparen) = content.rfind(')') {
				let rest = &content[rparen + 1..];
				let mut fields = rest.split_whitespace();
				let _state = fields.next();
				if let Some(ppid_str) = fields.next() {
					if let Ok(ppid) = ppid_str.parse::<u32>() {
						if ppid == my_pid {
							children.push(pid);
						}
					}
				}
			}
		}
	}

	if children.is_empty() {
		if let Ok(output) = std::process::Command::new("ps")
			.args(["-o", "pid,ppid", "-A"])
			.output()
		{
			let stdout = String::from_utf8_lossy(&output.stdout);
			for line in stdout.lines().skip(1) {
				let parts: Vec<&str> = line.split_whitespace().collect();
				if parts.len() >= 2 {
					if let (Ok(pid), Ok(ppid)) =
						(parts[0].parse::<u32>(), parts[1].parse::<u32>())
					{
						if ppid == my_pid && pid != my_pid {
							children.push(pid);
						}
					}
				}
			}
		}
	}

	children
}

fn get_process_state(pid: u32) -> Option<char> {
	let stat_path = format!("/proc/{pid}/stat");
	if let Ok(content) = fs::read_to_string(stat_path) {
		if let Some(rparen) = content.rfind(')') {
			let rest = &content[rparen + 1..];
			return rest.split_whitespace().next()?.chars().next();
		}
	}

	if let Ok(output) = std::process::Command::new("ps")
		.args(["-o", "stat", "-p", &pid.to_string()])
		.output()
	{
		let stdout = String::from_utf8_lossy(&output.stdout);
		for line in stdout.lines().skip(1) {
			let trimmed = line.trim();
			if !trimmed.is_empty() {
				return trimmed.chars().next();
			}
		}
	}

	None
}

fn is_zombie(pid: u32) -> bool {
	get_process_state(pid) == Some('Z')
}

fn is_process_alive(pid: u32) -> bool {
	match get_process_state(pid) {
		Some('Z') => false,
		Some(_) => true,
		None => {
			let res = unsafe { libc::kill(pid as i32, 0) };
			if res == 0 {
				true
			} else {
				std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
			}
		},
	}
}

#[test]
fn test_process_inspection_utilities() {
	let current_pid = std::process::id();
	let state = get_process_state(current_pid);
	assert!(state.is_some(), "must read state of current process");
	assert!(!is_zombie(current_pid), "current process must not be zombie");
	assert!(is_process_alive(current_pid), "current process must be alive");

	// Non-existent PID should not be alive or zombie
	let dead_pid = 9_999_999;
	assert!(!is_zombie(dead_pid), "dead pid is not zombie");
	assert!(!is_process_alive(dead_pid), "dead pid is not alive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_live_filesystem_mcp_smoke() {
	let opt_in = std::env::var("ARAGENT_LIVE_FILESYSTEM_SMOKE").is_ok()
		|| std::env::var("LIVE_MCP_FILESYSTEM").is_ok()
		|| std::env::var("MCP_FILESYSTEM_CMD").is_ok();

	if !opt_in {
		eprintln!(
			"SKIPPED: Live external filesystem MCP server smoke is opt-in.\n\
			 Prerequisites:\n\
			 1. Install or provide external filesystem MCP server (e.g. `@modelcontextprotocol/server-filesystem`).\n\
			 2. Set ARAGENT_LIVE_FILESYSTEM_SMOKE=1 (optionally MCP_FILESYSTEM_CMD=<path>).\n\
			 3. Run: ARAGENT_LIVE_FILESYSTEM_SMOKE=1 cargo test --locked -p aragent --test mcp_filesystem_smoke -- --nocapture\n\
			 Note: Real external filesystem server is required; test does not use mock/fake responses."
		);
		return;
	}

	let scratch = TempDir::new("aragent_fs_smoke");
	let probe_file = scratch.path().join("probe.txt");
	fs::write(&probe_file, "live filesystem mcp server smoke test payload\n")
		.expect("write probe file");

	let target = resolve_server_target(scratch.path()).unwrap_or_else(|| {
		panic!(
			"Live filesystem MCP smoke enabled, but no external server was found.\n\
			 Install @modelcontextprotocol/server-filesystem or set MCP_FILESYSTEM_CMD."
		);
	});

	let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
		command: target.command,
		args: target.args,
		env: HashMap::new(),
		cwd: Some(scratch.path().to_string_lossy().to_string()),
		timeout: Some(30_000),
		request_id_format: Some(RequestIdFormat::Number),
	});

	let initial_children = find_direct_children();

	// 1. Initialize
	let client = connect_to_server("filesystem_smoke_server", config)
		.await
		.expect("connect_to_server must succeed");

	assert!(
		!client.server_info.name.is_empty(),
		"server_info name must not be empty"
	);
	assert!(
		client.capabilities.tools.is_some(),
		"server must advertise tools capability"
	);

	// 2. tools/list
	let tools = client.list_tools().await.expect("list_tools must succeed");
	assert!(!tools.is_empty(), "tools/list must return at least one tool");

	let (tool_name, tool_args) = if tools.iter().any(|t| t.name == "list_directory") {
		(
			"list_directory",
			json!({ "path": scratch.path().to_string_lossy() }),
		)
	} else if tools.iter().any(|t| t.name == "read_file") {
		("read_file", json!({ "path": probe_file.to_string_lossy() }))
	} else if tools.iter().any(|t| t.name == "read_text_file") {
		(
			"read_text_file",
			json!({ "path": probe_file.to_string_lossy() }),
		)
	} else {
		panic!(
			"No standard filesystem tool (list_directory/read_file) found in tools: {:?}",
			tools.iter().map(|t| &t.name).collect::<Vec<_>>()
		);
	};

	// 3. tools/call
	let call_res = client
		.call_tool(tool_name, tool_args.clone())
		.await
		.expect("tools/call must succeed");
	assert_ne!(
		call_res.is_error,
		Some(true),
		"tools/call returned error: {call_res:?}"
	);
	assert!(!call_res.content.is_empty(), "tools/call must return content");

	// 4. Locate server process PID
	let after_connect_children = find_direct_children();
	let server_pids: Vec<u32> = after_connect_children
		.into_iter()
		.filter(|pid| !initial_children.contains(pid))
		.collect();
	assert!(
		!server_pids.is_empty(),
		"must find newly spawned child process for MCP server"
	);
	let server_pid = server_pids[0];
	assert!(is_process_alive(server_pid), "MCP server process must be alive");

	// 5. Kill server process with SIGKILL (kill -9)
	for &pid in &server_pids {
		unsafe {
			let _ = libc::kill(pid as i32, libc::SIGKILL);
		}
	}

	// Yield for signal delivery and EOF propagation
	tokio::time::sleep(Duration::from_millis(100)).await;

	// 6. Automatic reconnect on subsequent tool call
	let reconnected_result = match client.call_tool(tool_name, tool_args.clone()).await {
		Ok(res) => res,
		Err(_) => {
			client
				.call_tool(tool_name, tool_args.clone())
				.await
				.expect("subsequent tool call must reconnect and succeed")
		},
	};
	assert_ne!(
		reconnected_result.is_error,
		Some(true),
		"reconnected tool call must not return error: {reconnected_result:?}"
	);
	assert!(
		!reconnected_result.content.is_empty(),
		"reconnected tool call must return content"
	);

	// Verify a new server process is running
	let post_reconnect_children = find_direct_children();
	let new_server_pids: Vec<u32> = post_reconnect_children
		.into_iter()
		.filter(|&pid| pid != server_pid && !initial_children.contains(&pid))
		.collect();
	assert!(
		!new_server_pids.is_empty(),
		"reconnection must spawn a new server process"
	);
	let new_server_pid = new_server_pids[0];

	// 7. Clean close without zombie processes
	client.close().await.expect("client.close() must succeed");

	let deadline = Instant::now() + Duration::from_secs(3);
	let mut server_reaped = false;
	let mut new_server_reaped = false;

	while Instant::now() < deadline {
		server_reaped = !is_process_alive(server_pid) && !is_zombie(server_pid);
		new_server_reaped =
			!is_process_alive(new_server_pid) && !is_zombie(new_server_pid);
		if server_reaped && new_server_reaped {
			break;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}

	assert!(server_reaped, "killed server process {server_pid} was not reaped");
	assert!(
		new_server_reaped,
		"reconnected server process {new_server_pid} was not reaped after close()"
	);

	for child_pid in find_direct_children() {
		assert!(!is_zombie(child_pid), "child process {child_pid} left in zombie state");
	}
}
