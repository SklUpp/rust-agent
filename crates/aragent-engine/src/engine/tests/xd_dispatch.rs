use super::{builders::*, harness::*, *};

#[tokio::test]
async fn xd_dispatch_denied_bash_is_blocked_before_execution() {
	let mut actor =
		xd_actor(Arc::new(NamedPolicy("bash", PolicyAction::Deny)), Arc::new(AllowApproval));
	let (_tx, cancel) = watch::channel(false);
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("policy-denied nested bash must fail");
	assert_eq!(error.code, ErrorCode::Denied, "denied nested bash: {error:?}");
}

#[tokio::test]
async fn xd_dispatch_ask_requires_approval_and_allow_passes() {
	let prompts = Arc::new(Mutex::new(Vec::new()));
	let decision = Arc::new(Mutex::new(ApprovalDecision::Allow));
	let mut actor = xd_actor(
		Arc::new(NamedPolicy("bash", PolicyAction::Ask)),
		Arc::new(RecordingApproval {
			prompts:  Arc::clone(&prompts),
			decision: Arc::clone(&decision),
		}),
	);
	let (_tx, cancel) = watch::channel(false);
	let call = json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"});
	// Validate runs before the gate, so an invalid nested call
	// never reaches the approval port.
	let invalid = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"bogus\": 1}"}),
			&cancel,
			"",
		)
		.await;
	assert!(invalid.is_err(), "invalid nested bash args rejected: {invalid:?}");
	assert!(prompts.lock().expect("prompts").is_empty(), "no approval for invalid args");
	// Approval allowed: the nested bash executes and the port saw
	// exactly the nested (bash) prompt, not the outer write.
	let allowed = actor
		.execute_tool_inner("write", &call, &cancel, "outer-call-1")
		.await
		.expect("ask+allow");
	assert!(allowed.ok, "approved nested bash runs: {allowed:?}");
	{
		let seen = prompts.lock().expect("prompts");
		assert_eq!(seen.len(), 1, "one approval prompt: {seen:?}");
		assert_eq!(seen[0].session_id, "s-batch-a", "prompt session: {seen:?}");
		assert_eq!(seen[0].call_id, "outer-call-1", "prompt call id: {seen:?}");
		assert_eq!(seen[0].summary, "bash echo hi", "prompt summary: {seen:?}");
		assert_eq!(seen[0].arguments, json!({"command": "echo hi"}), "prompt arguments: {seen:?}");
		assert_eq!(seen[0].tool, "bash");
	}
	// Approval denied: the nested call is blocked.
	*decision.lock().expect("decision") = ApprovalDecision::Deny;
	let error = actor
		.execute_tool_inner("write", &call, &cancel, "")
		.await
		.expect_err("approval-denied nested bash must fail");
	assert_eq!(error.code, ErrorCode::Denied, "approval denied: {error:?}");
	assert_eq!(prompts.lock().expect("prompts").len(), 2);
	// Approval cancelled: the nested call fails as Cancelled, not Denied.
	*decision.lock().expect("decision") = ApprovalDecision::Cancelled;
	let cancelled = actor
		.execute_tool_inner("write", &call, &cancel, "outer-call-1")
		.await
		.expect_err("cancelled approval must fail the nested call");
	assert_eq!(cancelled.code, ErrorCode::Cancelled, "approval cancelled: {cancelled:?}");
	assert_eq!(prompts.lock().expect("prompts").len(), 3);
}

#[tokio::test]
async fn xd_dispatch_allow_passes_and_resolve_skips_invoker() {
	// Allow: nested bash executes under AllowPolicy.
	let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
	let (_tx, cancel) = watch::channel(false);
	let allowed = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
			&cancel,
			"",
		)
		.await
		.expect("allowed nested bash");
	assert!(allowed.ok, "allowed nested bash runs: {allowed:?}");
	// Direct device handling: xd://resolve never reaches the
	// nested invoker, so a deny-everything policy (which gates
	// nested targets) cannot block resolving an already-staged
	// preview the outer write call was allowed to perform.
	struct DenyAll;
	impl Policy for DenyAll {
		fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
			PolicyAction::Deny
		}
	}
	// Stage directly (execute_tool_inner has no gate; staging is
	// the depth-0 ast_edit call the gate would have vetted).
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage preview");
	actor.policy = Arc::new(DenyAll);
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve handled directly by write tool");
	assert!(resolved.ok, "resolve succeeds despite deny-all: {resolved:?}");
}

#[tokio::test]
async fn xd_dispatch_deny_all_blocks_nested_ast_edit_ops() {
	struct DenyAll;
	impl Policy for DenyAll {
		fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
			PolicyAction::Deny
		}
	}
	let prompts = Arc::new(Mutex::new(Vec::new()));
	let mut actor = xd_actor(
		Arc::new(DenyAll),
		Arc::new(RecordingApproval {
			prompts:  Arc::clone(&prompts),
			decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
		}),
	);
	let (_tx, cancel) = watch::channel(false);
	// The nested `ops` form goes through the invoker gate: under
	// DenyAll it is blocked before anything is staged. (There is
	// no `op` form anymore; xd://resolve is handled directly by
	// the write tool and never arrives here.)
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://ast_edit", "content": "{\"ops\":[{\"pat\":\"foo\",\"out\":\"bar\"}],\"paths\":[\"a.txt\"]}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("deny-all must block nested ast_edit ops");
	assert_eq!(error.code, ErrorCode::Denied, "denied nested ast_edit: {error:?}");
	assert!(actor.staging_store.is_empty(), "denied ast_edit stages nothing");
	// The removed internal `op` form fails ast_edit's closed
	// schema validation (unknown key) before staging anything.
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://ast_edit", "content": "{\"op\":\"bogus\",\"reason\":\"x\"}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("non-resolve op must not stage");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "non-resolve op rejected: {error:?}");
	assert!(actor.staging_store.is_empty(), "op-form ast_edit stages nothing");
	assert!(prompts.lock().expect("prompts").is_empty(), "deny policy never prompts");
}
