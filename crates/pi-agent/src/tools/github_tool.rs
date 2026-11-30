//! `github` tool: read-only GitHub ops via `gh` CLI helpers.
//!
//! Readonly ops mirror OMP `GITHUB_READONLY_OPS`. Mutating ops
//! (`pr_create` / `pr_checkout` / `pr_push`) return a clear unsupported error
//! in this build. Fail-closed on timeout/cancel; output is bounded by the
//! shared `run_gh_*` helpers (5 min / 8 MiB).

use std::path::Path;

use async_trait::async_trait;
use base64_lite::decode_base64;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::internal_urls::{InternalUrl, ProtocolHandler, ResolveContext};
use super::internal_urls_github::{IssueUrlHandler, PrUrlHandler, parse_repo_ref, run_gh_json};
use crate::state::{AgentContext, ToolResult};
use crate::tool::{
	Tool, ToolError, args_object, reject_unknown, require_non_empty_str, require_str, tool_result,
};

/// OMP `GITHUB_READONLY_OPS`.
pub const GITHUB_READONLY_OPS: &[&str] = &[
	"repo_view",
	"file_read",
	"search_issues",
	"search_prs",
	"search_code",
	"search_commits",
	"search_repos",
	"run_watch",
];

const SEARCH_LIMIT_DEFAULT: u64 = 10;
const SEARCH_LIMIT_MAX: u64 = 50;
const FILE_TEXT_LIMIT: usize = 512 * 1024;
const GH_REPO_FIELDS: &str = "nameWithOwner,description,url,defaultBranchRef,homepageUrl,forkCount,isArchived,isFork,primaryLanguage,repositoryTopics,stargazerCount,updatedAt,viewerPermission,visibility";
const UNSUPPORTED_MUTATING: &str =
	"unsupported in this build: mutating github ops (pr_create/pr_checkout/pr_push) are not enabled";

/// Interact with GitHub repositories, files, pull requests, and Actions.
pub struct GithubTool;

impl GithubTool {
	#[must_use]
	pub fn new() -> Self {
		Self
	}
}

impl Default for GithubTool {
	fn default() -> Self {
		Self::new()
	}
}

#[async_trait]
impl Tool for GithubTool {
	fn name(&self) -> &str {
		"github"
	}

	fn description(&self) -> &str {
		"Interact with GitHub repositories, files, pull requests, and Actions"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"op": {
					"type": "string",
					"enum": [
						"repo_view",
						"file_read",
						"pr_create",
						"pr_checkout",
						"pr_push",
						"search_issues",
						"search_prs",
						"search_code",
						"search_commits",
						"search_repos",
						"run_watch",
						"issue_view",
						"issue_list",
						"pr_view",
						"pr_list",
						"pr_diff"
					],
					"description": "github operation"
				},
				"repo": { "type": "string", "description": "owner/repo" },
				"branch": { "type": "string", "description": "branch" },
				"path": { "type": "string", "description": "repository-relative file path" },
				"pr": {
					"oneOf": [
						{ "type": "string" },
						{ "type": "array", "items": { "type": "string" } }
					],
					"description": "PR number, URL, or owner/repo#N"
				},
				"issue": { "type": "string", "description": "issue number, URL, or owner/repo#N" },
				"force": { "type": "boolean", "description": "reset existing local branch" },
				"forceWithLease": { "type": "boolean", "description": "force-with-lease push" },
				"title": { "type": "string", "description": "pr title" },
				"body": { "type": "string", "description": "pr body markdown" },
				"base": { "type": "string", "description": "pr base branch" },
				"head": { "type": "string", "description": "pr head branch" },
				"draft": { "type": "boolean", "description": "open pr as draft" },
				"fill": { "type": "boolean", "description": "auto-fill pr title/body from commits" },
				"reviewer": { "type": "array", "items": { "type": "string" }, "description": "reviewers" },
				"assignee": { "type": "array", "items": { "type": "string" }, "description": "assignees" },
				"label": { "type": "array", "items": { "type": "string" }, "description": "labels" },
				"query": { "type": "string", "description": "search query" },
				"since": { "type": "string", "description": "lower-bound date filter" },
				"until": { "type": "string", "description": "upper-bound date filter" },
				"dateField": {
					"type": "string",
					"enum": ["created", "updated"],
					"description": "date field"
				},
				"limit": { "type": "number", "description": "max results" },
				"run": { "type": "string", "description": "actions run id or url" },
				"tail": { "type": "number", "description": "log lines per failed job" },
				"state": { "type": "string", "description": "issue/pr list state filter" },
				"author": { "type": "string", "description": "issue/pr list author filter" },
				"diff": {
					"type": "string",
					"description": "pr diff mode: all | list | 1-indexed file slice"
				}
			},
			"required": ["op"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("github aborted".into()));
		}
		let obj = args_object(args)?;
		let op = require_str(obj, "op")?;
		match op {
			"repo_view" => execute_repo_view(obj, ctx).await,
			"file_read" => execute_file_read(obj, ctx).await,
			"search_issues" => execute_search(obj, ctx, SearchKind::Issues).await,
			"search_prs" => execute_search(obj, ctx, SearchKind::Prs).await,
			"search_code" => execute_search(obj, ctx, SearchKind::Code).await,
			"search_commits" => execute_search(obj, ctx, SearchKind::Commits).await,
			"search_repos" => execute_search(obj, ctx, SearchKind::Repos).await,
			"run_watch" => execute_run_watch(obj, ctx).await,
			"issue_view" => execute_issue_pr_view(obj, ctx, "issue").await,
			"issue_list" => execute_issue_pr_list(obj, ctx, "issue").await,
			"pr_view" => execute_issue_pr_view(obj, ctx, "pr").await,
			"pr_list" => execute_issue_pr_list(obj, ctx, "pr").await,
			"pr_diff" => execute_pr_diff(obj, ctx).await,
			"pr_create" | "pr_checkout" | "pr_push" => Err(ToolError::ExecutionFailed(
				UNSUPPORTED_MUTATING.to_string(),
			)),
			other => Err(ToolError::InvalidArguments(format!(
				"unknown github op '{other}'"
			))),
		}
	}
}

#[derive(Clone, Copy)]
enum SearchKind {
	Issues,
	Prs,
	Code,
	Commits,
	Repos,
}

async fn execute_repo_view(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "branch"])?;
	let repo = optional_string(obj, "repo")?;
	let branch = optional_string(obj, "branch")?;
	let mut args = vec!["repo".to_string(), "view".to_string()];
	if let Some(repo) = &repo {
		args.push(repo.clone());
	}
	if let Some(branch) = &branch {
		args.push("--branch".into());
		args.push(branch.clone());
	}
	args.push("--json".into());
	args.push(GH_REPO_FIELDS.into());
	let raw = run_gh_json(&ctx.cwd, &args, &ctx.cancellation_token, repo.is_some())
		.await
		.map_err(ToolError::ExecutionFailed)?;
	let data: Value =
		serde_json::from_str(&raw).map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
	Ok(tool_result(format_repo_view(&data, repo.as_deref(), branch.as_deref()), false))
}

async fn execute_file_read(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "branch", "path"])?;
	let path = require_non_empty_str(obj, "path")?;
	if path.starts_with('/') {
		return Err(ToolError::InvalidArguments(
			"path must be repository-relative".into(),
		));
	}
	let repo = optional_string(obj, "repo")?;
	let branch = optional_string(obj, "branch")?;
	let resolved = resolve_repo(&ctx.cwd, repo.as_deref(), &ctx.cancellation_token).await?;
	let (host, slug) = parse_repo_ref(&resolved);
	let endpoint: String = path
		.split('/')
		.map(|segment| {
			let mut out = String::new();
			for byte in segment.as_bytes() {
				match *byte {
					b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
						out.push(*byte as char);
					},
					b => out.push_str(&format!("%{b:02X}")),
				}
			}
			out
		})
		.collect::<Vec<_>>()
		.join("/");
	let mut args = vec!["api".to_string()];
	if let Some(host) = host.as_deref() {
		args.push("--hostname".into());
		args.push(host.to_string());
	}
	args.extend([
		format!("/repos/{slug}/contents/{endpoint}"),
		"--method".into(),
		"GET".into(),
		"-H".into(),
		"Accept: application/vnd.github+json".into(),
		"-H".into(),
		"Accept-Encoding: identity".into(),
	]);
	if let Some(branch) = &branch {
		args.push("-f".into());
		args.push(format!("ref={branch}"));
	}
	let raw = run_gh_json(&ctx.cwd, &args, &ctx.cancellation_token, true)
		.await
		.map_err(ToolError::ExecutionFailed)?;
	let data: Value =
		serde_json::from_str(&raw).map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
	if data.get("type").and_then(Value::as_str) != Some("file") || data.is_array() {
		return Err(ToolError::ExecutionFailed(format!(
			"GitHub path '{path}' is not a file."
		)));
	}
	let source_url = data
		.get("html_url")
		.and_then(Value::as_str)
		.map(str::to_string)
		.unwrap_or_else(|| {
			let host = host.unwrap_or_else(|| "github.com".into());
			format!(
				"https://{host}/{slug}/blob/{}/{}",
				branch.as_deref().unwrap_or("HEAD"),
				endpoint
			)
		});
	let encoding = data.get("encoding").and_then(Value::as_str).unwrap_or("");
	let content = data.get("content").and_then(Value::as_str);
	if encoding != "base64" || content.is_none() {
		let size = data
			.get("size")
			.and_then(Value::as_u64)
			.map(|n| n.to_string())
			.unwrap_or_else(|| "unknown".into());
		return Ok(tool_result(
			format!(
				"[GitHub did not return file bytes for '{path}' ({size} bytes). Open {source_url} to view it.]"
			),
			false,
		));
	}
	let encoded: String = content.unwrap().chars().filter(|c| !c.is_whitespace()).collect();
	let bytes = decode_base64(&encoded).map_err(|e| {
		ToolError::ExecutionFailed(format!("failed to decode GitHub file content: {e}"))
	})?;
	if is_probably_binary(&bytes) {
		return Ok(tool_result(
			format!(
				"[Binary file: {path} ({} bytes). Open {source_url} to download.]",
				bytes.len()
			),
			false,
		));
	}
	let text = String::from_utf8_lossy(&bytes);
	let clipped = if text.len() > FILE_TEXT_LIMIT {
		let mut end = FILE_TEXT_LIMIT.min(text.len());
		while end > 0 && !text.is_char_boundary(end) {
			end -= 1;
		}
		format!(
			"{}\n\n[truncated after {FILE_TEXT_LIMIT} bytes; open {source_url} for full file]",
			&text[..end]
		)
	} else {
		text.into_owned()
	};
	let mut result = tool_result(clipped, false);
	result.details = Some(json!({ "repo": resolved, "branch": branch, "sourceUrl": source_url }));
	Ok(result)
}

async fn execute_search(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
	kind: SearchKind,
) -> Result<ToolResult, ToolError> {
	reject_unknown(
		obj,
		&["op", "repo", "query", "since", "until", "dateField", "limit"],
	)?;
	let query = optional_string(obj, "query")?;
	let since = optional_string(obj, "since")?;
	let until = optional_string(obj, "until")?;
	if matches!(kind, SearchKind::Code) && (since.is_some() || until.is_some()) {
		return Err(ToolError::InvalidArguments(
			"search_code does not support since/until; GitHub code search has no date qualifier."
				.into(),
		));
	}
	let limit = resolve_search_limit(obj)?;
	let date_field = resolve_date_field(kind, optional_string(obj, "dateField")?.as_deref());
	let date_qualifier = build_date_qualifier(date_field, since.as_deref(), until.as_deref())?;
	let display_query = compose_query(&[query.as_deref(), date_qualifier.as_deref()])?;
	let repo = match kind {
		SearchKind::Repos => None,
		_ => {
			let explicit = optional_string(obj, "repo")?;
			Some(
				resolve_search_repo(
					&ctx.cwd,
					explicit.as_deref(),
					&display_query,
					&ctx.cancellation_token,
				)
				.await?,
			)
		},
	};
	let (qualifier, host) = search_scope(repo.as_deref());
	let api_query = match kind {
		SearchKind::Issues => {
			compose_query(&[Some(display_query.as_str()), qualifier.as_deref(), Some("is:issue")])?
		},
		SearchKind::Prs => {
			compose_query(&[Some(display_query.as_str()), qualifier.as_deref(), Some("is:pr")])?
		},
		SearchKind::Code | SearchKind::Commits => {
			compose_query(&[Some(display_query.as_str()), qualifier.as_deref()])?
		},
		SearchKind::Repos => display_query.clone(),
	};
	let endpoint = match kind {
		SearchKind::Issues | SearchKind::Prs => "issues",
		SearchKind::Code => "code",
		SearchKind::Commits => "commits",
		SearchKind::Repos => "repositories",
	};
	let mut args = vec!["api".to_string()];
	if let Some(host) = host {
		args.push("--hostname".into());
		args.push(host);
	}
	args.extend([
		"-X".into(),
		"GET".into(),
		format!("/search/{endpoint}"),
		"-f".into(),
		format!("q={api_query}"),
		"-F".into(),
		format!("per_page={limit}"),
	]);
	if matches!(kind, SearchKind::Code) {
		args.push("-H".into());
		args.push("Accept: application/vnd.github.text-match+json".into());
	}
	let raw = run_gh_json(&ctx.cwd, &args, &ctx.cancellation_token, true)
		.await
		.map_err(ToolError::ExecutionFailed)?;
	let data: Value =
		serde_json::from_str(&raw).map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
	let items = data.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
	let text = match kind {
		SearchKind::Issues => format_search_issues("issues", &display_query, repo.as_deref(), &items),
		SearchKind::Prs => {
			format_search_issues("pull requests", &display_query, repo.as_deref(), &items)
		},
		SearchKind::Code => format_search_code(&display_query, repo.as_deref(), &items),
		SearchKind::Commits => format_search_commits(&display_query, repo.as_deref(), &items),
		SearchKind::Repos => format_search_repos(&display_query, &items),
	};
	Ok(tool_result(text, false))
}

async fn execute_run_watch(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "run", "tail"])?;
	let run = require_non_empty_str(obj, "run")?;
	let repo = optional_string(obj, "repo")?;
	let mut args = vec!["run".to_string(), "view".to_string(), run.to_string()];
	if let Some(repo) = &repo {
		args.push("--repo".into());
		args.push(repo.clone());
	}
	args.push("--json".into());
	args.push(
		"databaseId,name,displayTitle,status,conclusion,event,workflowName,headBranch,url,createdAt,updatedAt"
			.into(),
	);
	let raw = run_gh_json(&ctx.cwd, &args, &ctx.cancellation_token, repo.is_some())
		.await
		.map_err(ToolError::ExecutionFailed)?;
	let data: Value =
		serde_json::from_str(&raw).map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
	let mut lines = vec!["# GitHub Actions run".to_string(), String::new()];
	push_line(&mut lines, "ID", data.get("databaseId"));
	push_line(&mut lines, "Name", data.get("displayTitle").or_else(|| data.get("name")));
	push_line(&mut lines, "Workflow", data.get("workflowName"));
	push_line(&mut lines, "Status", data.get("status"));
	push_line(&mut lines, "Conclusion", data.get("conclusion"));
	push_line(&mut lines, "Event", data.get("event"));
	push_line(&mut lines, "Branch", data.get("headBranch"));
	push_line(&mut lines, "Created", data.get("createdAt"));
	push_line(&mut lines, "Updated", data.get("updatedAt"));
	push_line(&mut lines, "URL", data.get("url"));
	lines.push(String::new());
	lines.push(
		"ponytail: live log tail / poll loop not enabled in this build; use `gh run watch` locally."
			.into(),
	);
	Ok(tool_result(lines.join("\n").trim().to_string(), false))
}

async fn execute_issue_pr_view(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
	scheme: &str,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "issue", "pr", "number"])?;
	let raw = first_identifier(obj, scheme)?;
	let repo = optional_string(obj, "repo")?;
	let href = issue_pr_href(&raw, scheme, repo.as_deref(), None)?;
	resolve_protocol(scheme, &href, ctx).await
}

async fn execute_issue_pr_list(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
	scheme: &str,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "state", "limit", "author", "label"])?;
	let repo = optional_string(obj, "repo")?;
	let state = optional_string(obj, "state")?.unwrap_or_else(|| "open".into());
	let limit = obj
		.get("limit")
		.and_then(Value::as_u64)
		.or_else(|| obj.get("limit").and_then(Value::as_f64).map(|n| n as u64))
		.unwrap_or(30)
		.clamp(1, 100);
	let author = optional_string(obj, "author")?;
	let label = match obj.get("label") {
		Some(Value::Array(items)) => items
			.first()
			.and_then(Value::as_str)
			.map(|s| s.trim().to_string())
			.filter(|s| !s.is_empty()),
		Some(Value::String(s)) => {
			let trimmed = s.trim();
			if trimmed.is_empty() {
				None
			} else {
				Some(trimmed.to_string())
			}
		},
		_ => None,
	};
	let mut href = match &repo {
		Some(repo) => format!("{scheme}://{repo}"),
		None => format!("{scheme}://"),
	};
	href.push_str(&format!("?state={state}&limit={limit}"));
	if let Some(author) = author {
		href.push_str(&format!("&author={}", encode_query_value(&author)));
	}
	if let Some(label) = label {
		href.push_str(&format!("&label={}", encode_query_value(&label)));
	}
	resolve_protocol(scheme, &href, ctx).await
}

async fn execute_pr_diff(
	obj: &Map<String, Value>,
	ctx: &AgentContext,
) -> Result<ToolResult, ToolError> {
	reject_unknown(obj, &["op", "repo", "pr", "number", "diff"])?;
	let raw = first_identifier(obj, "pr")?;
	let repo = optional_string(obj, "repo")?;
	let mode = optional_string(obj, "diff")?.unwrap_or_else(|| "all".into());
	let href = issue_pr_href(&raw, "pr", repo.as_deref(), Some(&mode))?;
	resolve_protocol("pr", &href, ctx).await
}

async fn resolve_protocol(
	scheme: &str,
	href: &str,
	ctx: &AgentContext,
) -> Result<ToolResult, ToolError> {
	let url = InternalUrl::parse(href).ok_or_else(|| {
		ToolError::InvalidArguments(format!("invalid {scheme}:// URL: {href}"))
	})?;
	let resolve_ctx = ResolveContext {
		cwd: ctx.cwd.clone(),
		session_file: None,
		local_roots: Default::default(),
		signal: ctx.cancellation_token.clone(),
	};
	let resource = match scheme {
		"issue" => IssueUrlHandler
			.resolve(&url, &resolve_ctx)
			.await
			.map_err(ToolError::ExecutionFailed)?,
		"pr" => PrUrlHandler
			.resolve(&url, &resolve_ctx)
			.await
			.map_err(ToolError::ExecutionFailed)?,
		_ => {
			return Err(ToolError::InvalidArguments(format!(
				"unsupported scheme '{scheme}'"
			)));
		},
	};
	Ok(tool_result(resource.content, false))
}

fn first_identifier(obj: &Map<String, Value>, scheme: &str) -> Result<String, ToolError> {
	if let Some(number) = obj.get("number").and_then(|v| {
		v.as_u64()
			.map(|n| n.to_string())
			.or_else(|| v.as_str().map(str::to_string))
	}) {
		return Ok(number);
	}
	let key = if scheme == "issue" { "issue" } else { "pr" };
	match obj.get(key) {
		Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
		Some(Value::Array(items)) => items
			.iter()
			.find_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()))
			.map(str::to_string)
			.ok_or_else(|| ToolError::InvalidArguments(format!("'{key}' must contain a non-empty string"))),
		Some(Value::Number(n)) => Ok(n.to_string()),
		_ => Err(ToolError::InvalidArguments(format!(
			"'{key}' or 'number' is required"
		))),
	}
}

/// Normalize a user-supplied issue/PR reference into the internal
/// `scheme://...` form understood by the `issue`/`pr` protocol parsers.
///
/// Accepts bare numbers, `owner/repo#N`, GitHub issue/PR URLs (any host),
/// and existing internal `issue://`/`pr://` URLs. Non-numeric branch names
/// are not supported; the schema advertises numbers/URLs only.
fn issue_pr_href(
	raw: &str,
	scheme: &str,
	repo: Option<&str>,
	diff: Option<&str>,
) -> Result<String, ToolError> {
	let raw = raw.trim();
	if raw.is_empty() {
		return Err(ToolError::InvalidArguments(format!(
			"'{scheme}' reference must not be empty"
		)));
	}
	let mut href = if raw.starts_with("issue://") || raw.starts_with("pr://") {
		raw.to_string()
	} else if raw.contains("://") {
		let Some((slug, number)) = parse_github_issue_pr_url(raw, scheme)? else {
			return Err(ToolError::InvalidArguments(format!(
				"Unsupported {scheme} URL '{raw}': expected \
				 https://<host>/<owner>/<repo>/{}/<number>",
				if scheme == "issue" { "issues" } else { "pull" }
			)));
		};
		format!("{scheme}://{slug}/{number}")
	} else if let Some((slug, number)) = split_repo_hash(raw, scheme)? {
		format!("{scheme}://{slug}/{number}")
	} else if let Some((slug, number)) = parse_github_issue_pr_url(raw, scheme)? {
		format!("{scheme}://{slug}/{number}")
	} else {
		match repo {
			Some(repo) => format!("{scheme}://{repo}/{raw}"),
			None => format!("{scheme}://{raw}"),
		}
	};
	if let Some(mode) = diff {
		href = with_diff_path(href, mode);
	}
	Ok(href)
}

/// Insert `/diff` or `/diff/<mode>` at the end of the URL path, before any
/// `?query`/`#fragment`, unless the path already ends with a diff suffix.
fn with_diff_path(href: String, mode: &str) -> String {
	let split = href.find(['?', '#']).unwrap_or(href.len());
	let (base, suffix) = href.split_at(split);
	let (scheme_prefix, path) = match base.split_once("://") {
		Some((prefix, path)) => (Some(prefix), path),
		None => (None, base),
	};
	let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
	// A diff suffix follows the numeric item segment; a repo literally named
	// `diff` (e.g. `owner/diff/42`) is therefore not mistaken for one.
	let has_diff = segments.windows(2).any(|pair| {
		!pair[0].is_empty()
			&& pair[0].bytes().all(|byte| byte.is_ascii_digit())
			&& pair[1] == "diff"
	});
	let mut out = String::with_capacity(href.len() + mode.len() + 5);
	if let Some(prefix) = scheme_prefix {
		out.push_str(prefix);
		out.push_str("://");
	}
	out.push_str(path.trim_end_matches('/'));
	if !has_diff {
		if mode == "list" {
			out.push_str("/diff");
		} else {
			out.push_str("/diff/");
			out.push_str(mode);
		}
	}
	out.push_str(suffix);
	out
}

/// `owner/repo#N` (or `<host>/owner/repo#N`) -> `(slug, number)`.
fn split_repo_hash(raw: &str, scheme: &str) -> Result<Option<(String, String)>, ToolError> {
	let Some((slug, number)) = raw.split_once('#') else {
		return Ok(None);
	};
	let slug = slug.trim_end_matches('/');
	let number = number.trim();
	if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
		return Err(ToolError::InvalidArguments(format!(
			"Invalid {scheme} reference '{raw}': expected <owner>/<repo>#<number>"
		)));
	}
	let segments: Vec<&str> = slug.split('/').filter(|segment| !segment.is_empty()).collect();
	let valid = segments.len() == 2
		|| (segments.len() == 3 && segments[0].contains('.'));
	if !valid {
		return Err(ToolError::InvalidArguments(format!(
			"Invalid {scheme} reference '{raw}': expected <owner>/<repo>#<number>"
		)));
	}
	Ok(Some((segments.join("/"), number.to_string())))
}

/// `https://<host>/<owner>/<repo>/{issues|pull}/<n>` -> `(slug, number)`.
fn parse_github_issue_pr_url(
	raw: &str,
	scheme: &str,
) -> Result<Option<(String, String)>, ToolError> {
	let stripped = raw
		.strip_prefix("https://")
		.or_else(|| raw.strip_prefix("http://"));
	let path = stripped.unwrap_or(raw);
	let path = path.split_once('#').map_or(path, |(before, _)| before);
	let path = path.split_once('?').map_or(path, |(before, _)| before);
	let expected = if scheme == "issue" { "issues" } else { "pull" };
	let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
	let number = segments
		.get(4)
		.copied()
		.filter(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
	if segments.len() >= 5 && segments[3] == expected && number.is_some() {
		let slug = format!("{}/{}/{}", segments[0], segments[1], segments[2]);
		return Ok(Some((slug, number.unwrap().to_string())));
	}
	if stripped.is_some() || raw.starts_with("github.com/") {
		return Err(ToolError::InvalidArguments(format!(
			"Unsupported {scheme} URL '{raw}': expected \
			 https://<host>/<owner>/<repo>/{expected}/<number>"
		)));
	}
	Ok(None)
}

/// Percent-encode one query value so `&`, `#`, `=`, `+`, `%`, spaces, and
/// non-ASCII bytes reach the protocol parser's `query_param` intact.
fn encode_query_value(value: &str) -> String {
	let mut out = String::with_capacity(value.len());
	for byte in value.bytes() {
		match byte {
			b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
				out.push(char::from(byte));
			},
			_ => out.push_str(&format!("%{byte:02X}")),
		}
	}
	out
}

async fn resolve_repo(
	cwd: &Path,
	repo: Option<&str>,
	signal: &CancellationToken,
) -> Result<String, ToolError> {
	if let Some(repo) = repo.filter(|r| !r.is_empty()) {
		return Ok(repo.to_string());
	}
	let args = [
		"repo".to_string(),
		"view".to_string(),
		"--json".to_string(),
		"nameWithOwner,url".to_string(),
	];
	let raw = run_gh_json(cwd, &args, signal, false)
		.await
		.map_err(ToolError::ExecutionFailed)?;
	let data: Value =
		serde_json::from_str(&raw).map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
	if let Some(name) = data.get("nameWithOwner").and_then(Value::as_str) {
		return Ok(name.to_string());
	}
	Err(ToolError::ExecutionFailed(
		"GitHub repository context is unavailable. Pass `repo` explicitly or run the tool inside a GitHub checkout."
			.into(),
	))
}

async fn resolve_search_repo(
	cwd: &Path,
	repo: Option<&str>,
	_query: &str,
	signal: &CancellationToken,
) -> Result<Option<String>, ToolError> {
	if let Some(repo) = repo.filter(|r| !r.is_empty()) {
		return Ok(Some(repo.to_string()));
	}
	match resolve_repo(cwd, None, signal).await {
		Ok(repo) => Ok(Some(repo)),
		Err(_) => Ok(None),
	}
}

fn search_scope(repo: Option<&str>) -> (Option<String>, Option<String>) {
	let Some(repo) = repo else {
		return (None, None);
	};
	let (host, slug) = parse_repo_ref(repo);
	(Some(format!("repo:{slug}")), host)
}

fn resolve_search_limit(obj: &Map<String, Value>) -> Result<u64, ToolError> {
	match obj.get("limit") {
		None | Some(Value::Null) => Ok(SEARCH_LIMIT_DEFAULT),
		Some(value) => {
			let n = value
				.as_u64()
				.or_else(|| value.as_f64().map(|n| n as u64))
				.ok_or_else(|| ToolError::InvalidArguments("'limit' must be a positive number".into()))?;
			if n == 0 {
				return Err(ToolError::InvalidArguments(
					"'limit' must be a positive number".into(),
				));
			}
			Ok(n.min(SEARCH_LIMIT_MAX))
		},
	}
}

fn resolve_date_field(kind: SearchKind, requested: Option<&str>) -> &'static str {
	match kind {
		SearchKind::Commits => "committer-date",
		SearchKind::Repos if requested == Some("updated") => "pushed",
		_ if requested == Some("updated") => "updated",
		_ => "created",
	}
}

fn build_date_qualifier(
	field: &str,
	since: Option<&str>,
	until: Option<&str>,
) -> Result<Option<String>, ToolError> {
	let since = since.map(str::trim).filter(|s| !s.is_empty());
	let until = until.map(str::trim).filter(|s| !s.is_empty());
	Ok(match (since, until) {
		(Some(since), Some(until)) => Some(format!("{field}:{since}..{until}")),
		(Some(since), None) => Some(format!("{field}:>={since}")),
		(None, Some(until)) => Some(format!("{field}:<={until}")),
		(None, None) => None,
	})
}

fn compose_query(parts: &[Option<&str>]) -> Result<String, ToolError> {
	let cleaned: Vec<&str> = parts
		.iter()
		.copied()
		.flatten()
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.collect();
	if cleaned.is_empty() {
		return Err(ToolError::InvalidArguments(
			"query is required (or pass since/until to filter by date)".into(),
		));
	}
	Ok(cleaned.join(" "))
}

fn format_repo_view(data: &Value, repo: Option<&str>, branch: Option<&str>) -> String {
	let mut lines = Vec::new();
	let name = data
		.get("nameWithOwner")
		.and_then(Value::as_str)
		.or(repo)
		.unwrap_or("GitHub Repository");
	lines.push(format!("# {name}"));
	lines.push(String::new());
	let description = data
		.get("description")
		.and_then(Value::as_str)
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.unwrap_or("No description provided.");
	lines.push(description.to_string());
	lines.push(String::new());
	push_line(&mut lines, "URL", data.get("url"));
	push_line(
		&mut lines,
		"Default branch",
		data.get("defaultBranchRef").and_then(|v| v.get("name")),
	);
	if let Some(branch) = branch {
		lines.push(format!("Branch: {branch}"));
	}
	push_line(&mut lines, "Visibility", data.get("visibility"));
	push_line(&mut lines, "Viewer permission", data.get("viewerPermission"));
	push_line(
		&mut lines,
		"Primary language",
		data.get("primaryLanguage").and_then(|v| v.get("name")),
	);
	push_line(&mut lines, "Stars", data.get("stargazerCount"));
	push_line(&mut lines, "Forks", data.get("forkCount"));
	push_line(&mut lines, "Archived", data.get("isArchived"));
	push_line(&mut lines, "Fork", data.get("isFork"));
	push_line(&mut lines, "Updated", data.get("updatedAt"));
	push_line(&mut lines, "Homepage", data.get("homepageUrl"));
	lines.join("\n").trim().to_string()
}

fn format_search_issues(kind: &str, query: &str, repo: Option<&str>, items: &[Value]) -> String {
	let mut lines = vec![format!("# GitHub {kind} search"), String::new(), format!("Query: {query}")];
	if let Some(repo) = repo {
		lines.push(format!("Repository: {repo}"));
	}
	lines.push(format!("Results: {}", items.len()));
	if items.is_empty() {
		lines.push(String::new());
		lines.push(format!("No {kind} found."));
		return lines.join("\n");
	}
	for item in items {
		lines.push(String::new());
		let number = item
			.get("number")
			.and_then(Value::as_u64)
			.map(|n| n.to_string())
			.unwrap_or_else(|| "?".into());
		let title = item
			.get("title")
			.and_then(Value::as_str)
			.unwrap_or("Untitled");
		lines.push(format!("- #{number} {title}"));
		if let Some(url) = item.get("html_url").and_then(Value::as_str) {
			lines.push(format!("  URL: {url}"));
		}
		if let Some(state) = item.get("state").and_then(Value::as_str) {
			lines.push(format!("  State: {state}"));
		}
	}
	lines.join("\n")
}

fn format_search_code(query: &str, repo: Option<&str>, items: &[Value]) -> String {
	let mut lines = vec![
		"# GitHub code search".into(),
		String::new(),
		format!("Query: {query}"),
	];
	if let Some(repo) = repo {
		lines.push(format!("Repository: {repo}"));
	}
	lines.push(format!("Results: {}", items.len()));
	if items.is_empty() {
		lines.push(String::new());
		lines.push("No code matches found.".into());
		return lines.join("\n");
	}
	for item in items {
		lines.push(String::new());
		let path = item.get("path").and_then(Value::as_str).unwrap_or("(unknown path)");
		lines.push(format!("- {path}"));
		if let Some(full) = item
			.get("repository")
			.and_then(|r| r.get("full_name"))
			.and_then(Value::as_str)
		{
			lines.push(format!("  Repo: {full}"));
		}
		if let Some(url) = item.get("html_url").and_then(Value::as_str) {
			lines.push(format!("  URL: {url}"));
		}
	}
	lines.join("\n")
}

fn format_search_commits(query: &str, repo: Option<&str>, items: &[Value]) -> String {
	let mut lines = vec![
		"# GitHub commits search".into(),
		String::new(),
		format!("Query: {query}"),
	];
	if let Some(repo) = repo {
		lines.push(format!("Repository: {repo}"));
	}
	lines.push(format!("Results: {}", items.len()));
	if items.is_empty() {
		lines.push(String::new());
		lines.push("No commits found.".into());
		return lines.join("\n");
	}
	for item in items {
		lines.push(String::new());
		let sha = item
			.get("sha")
			.and_then(Value::as_str)
			.map(|s| if s.len() > 7 { &s[..7] } else { s })
			.unwrap_or("???????");
		let subject = item
			.get("commit")
			.and_then(|c| c.get("message"))
			.and_then(Value::as_str)
			.and_then(|m| m.lines().next())
			.unwrap_or("(no commit message)");
		lines.push(format!("- {sha} {subject}"));
		if let Some(url) = item.get("html_url").and_then(Value::as_str) {
			lines.push(format!("  URL: {url}"));
		}
	}
	lines.join("\n")
}

fn format_search_repos(query: &str, items: &[Value]) -> String {
	let mut lines = vec![
		"# GitHub repositories search".into(),
		String::new(),
		format!("Query: {query}"),
		format!("Results: {}", items.len()),
	];
	if items.is_empty() {
		lines.push(String::new());
		lines.push("No repositories found.".into());
		return lines.join("\n");
	}
	for item in items {
		lines.push(String::new());
		let name = item
			.get("full_name")
			.and_then(Value::as_str)
			.unwrap_or("(unknown repository)");
		lines.push(format!("- {name}"));
		if let Some(desc) = item.get("description").and_then(Value::as_str) {
			lines.push(format!("  Description: {}", desc.lines().next().unwrap_or(desc)));
		}
		push_line(&mut lines, "  Language", item.get("language"));
		push_line(&mut lines, "  Stars", item.get("stargazers_count"));
		push_line(&mut lines, "  URL", item.get("html_url"));
	}
	lines.join("\n")
}

fn push_line(lines: &mut Vec<String>, label: &str, value: Option<&Value>) {
	let Some(value) = value else {
		return;
	};
	let rendered = match value {
		Value::String(s) if !s.is_empty() => s.clone(),
		Value::Bool(b) => b.to_string(),
		Value::Number(n) => n.to_string(),
		_ => return,
	};
	lines.push(format!("{label}: {rendered}"));
}

fn optional_string(map: &Map<String, Value>, key: &str) -> Result<Option<String>, ToolError> {
	match map.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_str()
			.map(|text| {
				let trimmed = text.trim();
				if trimmed.is_empty() {
					None
				} else {
					Some(trimmed.to_string())
				}
			})
			.ok_or_else(|| ToolError::InvalidArguments(format!("'{key}' must be a string"))),
	}
}

fn is_probably_binary(bytes: &[u8]) -> bool {
	bytes.iter().take(8_192).any(|b| *b == 0)
}

/// Tiny base64 decoder so we avoid a new crate dep for file_read.
mod base64_lite {
	pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
		fn value(c: u8) -> Option<u8> {
			match c {
				b'A'..=b'Z' => Some(c - b'A'),
				b'a'..=b'z' => Some(c - b'a' + 26),
				b'0'..=b'9' => Some(c - b'0' + 52),
				b'+' => Some(62),
				b'/' => Some(63),
				_ => None,
			}
		}
		let bytes = input.as_bytes();
		if !bytes.len().is_multiple_of(4) {
			return Err("invalid base64 length".into());
		}
		let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
		let mut index = 0;
		while index < bytes.len() {
			let a = bytes[index];
			let b = bytes[index + 1];
			let c = bytes[index + 2];
			let d = bytes[index + 3];
			index += 4;
			let av = value(a).ok_or_else(|| "invalid base64".to_string())?;
			let bv = value(b).ok_or_else(|| "invalid base64".to_string())?;
			out.push((av << 2) | (bv >> 4));
			if c != b'=' {
				let cv = value(c).ok_or_else(|| "invalid base64".to_string())?;
				out.push((bv << 4) | (cv >> 2));
				if d != b'=' {
					let dv = value(d).ok_or_else(|| "invalid base64".to_string())?;
					out.push((cv << 6) | dv);
				}
			}
		}
		Ok(out)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::tools::internal_urls_github::query_param;

	#[test]
	fn normalizes_github_urls_and_hash_refs() {
		assert_eq!(
			issue_pr_href("https://github.com/octo/repo/issues/12", "issue", None, None)
				.expect("issue url"),
			"issue://github.com/octo/repo/12"
		);
		assert_eq!(
			issue_pr_href("http://github.com/octo/repo/pull/7/files", "pr", None, None)
				.expect("pr url"),
			"pr://github.com/octo/repo/7"
		);
		assert_eq!(
			issue_pr_href(
				"https://github.com/octo/repo/pull/7#issuecomment-99",
				"pr",
				None,
				None
			)
			.expect("pr url fragment"),
			"pr://github.com/octo/repo/7"
		);
		assert_eq!(
			issue_pr_href("owner/repo#42", "issue", None, None).expect("hash ref"),
			"issue://owner/repo/42"
		);
		assert_eq!(
			issue_pr_href("owner/repo#42", "pr", Some("other/x"), Some("list"))
				.expect("diff hash ref"),
			"pr://owner/repo/42/diff"
		);
		assert_eq!(
			issue_pr_href("42", "issue", Some("owner/repo"), None).expect("bare number"),
			"issue://owner/repo/42"
		);
		assert!(
			issue_pr_href("https://github.com/octo/repo/pull/not-a-number", "pr", None, None)
				.is_err()
		);
		assert!(issue_pr_href("owner/repo#main", "pr", None, None).is_err());
	}

	#[test]
	fn diff_suffix_precedes_query_and_ignores_repo_names_containing_diff() {
		assert_eq!(
			issue_pr_href("42", "pr", Some("owner/diffusion"), Some("all")).expect("diffusion repo"),
			"pr://owner/diffusion/42/diff/all"
		);
		assert_eq!(
			issue_pr_href("pr://owner/repo/42?comments=false", "pr", None, Some("all"))
				.expect("query with mode"),
			"pr://owner/repo/42/diff/all?comments=false"
		);
		assert_eq!(
			issue_pr_href("pr://owner/repo/42?comments=false", "pr", None, None)
				.expect("query without mode"),
			"pr://owner/repo/42?comments=false"
		);
		assert_eq!(
			issue_pr_href("pr://owner/repo/42?comments=false", "pr", None, Some("list"))
				.expect("query list mode"),
			"pr://owner/repo/42/diff?comments=false"
		);
		assert_eq!(
			issue_pr_href("pr://owner/repo/42/diff/all?comments=false", "pr", None, Some("all"))
				.expect("existing diff suffix"),
			"pr://owner/repo/42/diff/all?comments=false"
		);
	}

	#[test]
	fn encodes_author_and_label_query_values() {
		assert_eq!(encode_query_value("bug & feature"), "bug%20%26%20feature");
		assert_eq!(encode_query_value("a+b#c=d%e"), "a%2Bb%23c%3Dd%25e");
		assert_eq!(encode_query_value("naïve"), "na%C3%AFve");

		let query = format!(
			"state=open&author={}&label={}",
			encode_query_value("a b&c+d"),
			encode_query_value("bug fix #1 = 100%")
		);
		assert_eq!(query_param(&query, "author").as_deref(), Some("a b&c+d"));
		assert_eq!(query_param(&query, "label").as_deref(), Some("bug fix #1 = 100%"));
		assert_eq!(query_param("label=a+b", "label").as_deref(), Some("a b"));
	}
}
