use super::{builders::*, harness::*, *};

#[tokio::test]
async fn context_blocks_include_rules_agents_append_in_order() {
	let actor = test_actor(&[]);
	actor
		.workspace
		.write_text(".omp/RULES.md", "rules-body-shared")
		.await
		.expect("write rules");
	actor
		.workspace
		.write_text(".omp/AGENTS.md", "shared-para")
		.await
		.expect("write config agents");
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nplain-more")
		.await
		.expect("write plain agents");
	actor
		.workspace
		.write_text(".omp/APPEND_SYSTEM.md", "append-body")
		.await
		.expect("write append");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m1",
		&cancel_rx,
		"",
		"",
	)
	.await;
	assert_eq!(
		blocks.len(),
		2,
		"blank base prompt yields stable workspace + volatile model: {blocks:?}"
	);
	let block = &blocks[0];
	assert!(block.contains("- workspace: test"), "workspace line: {block}");
	assert!(!block.contains("- Model:"), "model line moved to volatile band: {block}");
	assert_eq!(blocks[1], "- Model: m1");
	let rules_at = block.find("rules-body-shared").expect("rules present");
	let plain_at = block.find("plain-more").expect("plain agents present");
	let append_at = block.find("append-body").expect("append present");
	assert!(rules_at < plain_at && plain_at < append_at, "order: {block}");
	assert!(!block.contains(".omp/AGENTS.md"), "contained earlier agents file deduped: {block}");
}

#[tokio::test]
async fn context_blocks_truncate_oversize_file() {
	let actor = test_actor(&[]);
	let big = "x".repeat(MAX_CONTEXT_FILE_BYTES + 100);
	actor
		.workspace
		.write_text("AGENTS.md", &big)
		.await
		.expect("write big agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert!(block.contains("[...truncated]"), "oversize file truncated: {block:.80}");
}

#[tokio::test]
async fn context_blocks_include_external_user_and_ancestor_files_in_depth_order() {
	let actor = test_actor_with_external(&[], vec![
		("/user/RULES.md".to_string(), "user-rules".to_string()),
		("/blank".to_string(), "  ".to_string()),
		("/ancestor/AGENTS.md".to_string(), "shared-para".to_string()),
		("/near/AGENTS.md".to_string(), "near-para".to_string()),
	]);
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nroot-more")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	let user_at = block.find("user-rules").expect("user file present");
	let near_at = block.find("near-para").expect("near ancestor present");
	let root_at = block.find("root-more").expect("root file present");
	assert!(user_at < near_at && near_at < root_at, "depth order user→ancestor→root: {block}");
	assert!(
		!block.contains("/ancestor/AGENTS.md"),
		"ancestor restated by closer root file deduped: {block}"
	);
	assert!(!block.contains("/blank"), "blank external renders as absent: {block}");
	assert!(
		!block.contains("/user/") && !block.contains("/near/"),
		"external absolute host paths never render in the prompt: {block}"
	);
	assert!(
		block.contains("<file path=\"RULES.md\">"),
		"external file renders by basename label: {block}"
	);
}

#[tokio::test]
async fn context_blocks_caps_keep_most_authoritative_tail() {
	let external: Vec<(String, String)> = (0..10)
		.map(|index| (format!("/ext-{index}.md"), format!("ext-body-{index}")))
		.collect();
	let actor = test_actor_with_external(&[], external);
	actor
		.workspace
		.write_text("AGENTS.md", "root-body")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert_eq!(block.matches("<file path=").count(), MAX_CONTEXT_FILES, "file cap: {block}");
	assert!(block.contains("ext-body-9"), "nearest external kept: {block}");
	assert!(block.contains("root-body"), "root file kept over externals: {block}");
	assert!(!block.contains("ext-body-0"), "least authoritative dropped: {block}");
}

#[test]
fn date_cwd_prefix_touches_first_user_copy_only() {
	let mut history = vec![Message::system("s"), Message::user("hello"), Message::user("again")];
	prepend_date_cwd(&mut history, "ws", TEST_SESSION_CREATED_AT);
	assert!(
		history[1].text.starts_with("Date (UTC): 2024-01-15\n"),
		"exact session date prefix: {}",
		history[1].text
	);
	assert!(history[1].text.contains("\nWorkspace: ws\n\n"), "workspace line: {}", history[1].text);
	assert!(history[1].text.ends_with("hello"));
	assert_eq!(history[2].text, "again");
	assert_eq!(history[0].text, "s");
}
