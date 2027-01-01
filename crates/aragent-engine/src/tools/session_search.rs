//! `session_search` / `session_export` tools over the host-owned
//! journal seam ([`crate::ports::SessionSearchPort`]): hybrid
//! token/prefix (FTS5) search across session journals — with embedding
//! semantic ranking when the host provides it and a substring-scan
//! fallback when the index is unavailable — plus whole-session render.

use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_usize, required_nonempty_str},
	domain::{ApiError, Result},
	ports::{
		SessionExportFormat, SessionHit, Tool, ToolConcurrency, ToolContext, ToolExecution,
		is_cancelled,
	},
};

/// Default / maximum hit count for `session_search`.
const DEFAULT_SEARCH_LIMIT: usize = 20;
const MAX_SEARCH_LIMIT: usize = 100;
/// Query length cap (chars) for one journal search.
const MAX_QUERY_CHARS: usize = 500;

fn parse_search_args(args: &Value) -> Result<(String, usize)> {
	ensure_only_keys(args, &["query", "limit"])?;
	let query = required_nonempty_str(args, "query")?;
	if query.chars().count() > MAX_QUERY_CHARS {
		return Err(ApiError::invalid_request("query is too long"));
	}
	let limit = match optional_usize(args, "limit")? {
		None => DEFAULT_SEARCH_LIMIT,
		Some(0) => {
			return Err(ApiError::invalid_request("limit must be at least 1"));
		},
		Some(value) => value.min(MAX_SEARCH_LIMIT),
	};
	Ok((query.to_string(), limit))
}

fn format_hits(query: &str, hits: &[SessionHit]) -> String {
	if hits.is_empty() {
		return format!("No sessions matched `{query}`.");
	}
	let mut out = format!(
		"Found {} matching event{} for `{query}`:\n",
		hits.len(),
		if hits.len() == 1 { "" } else { "s" }
	);
	for hit in hits {
		out.push_str(&format!(
			"- [{}] seq {} {} {}: {}\n",
			hit.session_id,
			hit.seq,
			hit.ts,
			hit.kind,
			hit.snippet.replace('\n', " ")
		));
	}
	out.pop();
	out
}

/// `session_search` tool: token/prefix-search every session journal.
pub struct SessionSearchTool;

impl Tool for SessionSearchTool {
	fn name(&self) -> &str {
		"session_search"
	}

	fn description(&self) -> &str {
		"Search session journals by token/prefix terms (OR across tokens); embedding semantic \
		 matches are included when available, with a substring-scan fallback when the index is \
		 unavailable."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {
					"type": "string",
					"description": "case-insensitive token/prefix terms (OR across tokens) in \
					 messages; semantic matches included when embeddings are available"
				},
				"limit": {
					"type": "integer",
					"minimum": 1,
					"maximum": 100,
					"description": "max hits (default 20, clamped 100)"
				}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		match args.get("query").and_then(Value::as_str) {
			Some(query) => format!("session_search {query}"),
			None => self.name().to_string(),
		}
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		parse_search_args(args)?;
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let (query, limit) = parse_search_args(&args)?;
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			let hits = ctx
				.session_search
				.search(&query, limit, ctx.cancel.clone())
				.await?;
			// Snippets come from other sessions' journals: redact
			// before they reach the model (content and details).
			let hits: Vec<SessionHit> = hits
				.into_iter()
				.map(|mut hit| {
					hit.snippet = crate::secrets::redact_secrets(&hit.snippet);
					hit
				})
				.collect();
			let body = format_hits(&query, &hits);
			let max = ctx.limits.max_output_bytes;
			let (content, truncated) = crate::output_sink::bound_output(
				&body,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let details = serde_json::to_value(&hits).unwrap_or(Value::Null);
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

fn redact_jsonl_lines(rendered: &str) -> String {
	if rendered.is_empty() {
		return String::new();
	}
	let mut out = String::with_capacity(rendered.len());
	for line in rendered.lines() {
		match serde_json::from_str::<Value>(line) {
			Ok(value) => out.push_str(&crate::secrets::redact_json_value(value).to_string()),
			Err(_) => out.push_str(&crate::secrets::redact_secrets(line)),
		}
		out.push('\n');
	}
	out
}

fn parse_export_args(args: &Value) -> Result<(String, SessionExportFormat)> {
	ensure_only_keys(args, &["session_id", "format"])?;
	let session_id = required_nonempty_str(args, "session_id")?;
	let format = match args.get("format").and_then(Value::as_str) {
		None | Some("markdown") => SessionExportFormat::Markdown,
		Some("jsonl") => SessionExportFormat::Jsonl,
		Some(_) => {
			return Err(ApiError::invalid_request("format must be \"markdown\" or \"jsonl\""));
		},
	};
	Ok((session_id.to_string(), format))
}

/// `session_export` tool: render one session journal as Markdown/JSONL.
pub struct SessionExportTool;

impl Tool for SessionExportTool {
	fn name(&self) -> &str {
		"session_export"
	}

	fn description(&self) -> &str {
		"Export a session journal as Markdown or JSONL"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"session_id": {
					"type": "string",
					"description": "session id (from session_search)"
				},
				"format": {
					"type": "string",
					"enum": ["markdown", "jsonl"],
					"description": "output format (default markdown)"
				}
			},
			"required": ["session_id"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		match args.get("session_id").and_then(Value::as_str) {
			Some(id) => format!("session_export {id}"),
			None => self.name().to_string(),
		}
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		parse_export_args(args)?;
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let (session_id, format) = parse_export_args(&args)?;
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			let rendered = ctx
				.session_search
				.export(&session_id, format, ctx.cancel.clone())
				.await?;
			// Redaction lives strictly on the export path: the
			// working journal stays verbatim (KV/replay parity).
			// JSONL was redacted structurally by the port (each line
			// stays valid JSON); Markdown takes the whole-text pass.
			let rendered = match format {
				SessionExportFormat::Markdown => crate::secrets::redact_secrets(&rendered),
				SessionExportFormat::Jsonl => redact_jsonl_lines(&rendered),
			};
			let (content, truncated) = crate::output_sink::bound_output(
				&rendered,
				&crate::output_sink::OutputLimits::from_budget(ctx.limits.max_output_bytes),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let details = json!({
				"session_id": session_id,
				"format": match format {
					SessionExportFormat::Markdown => "markdown",
					SessionExportFormat::Jsonl => "jsonl",
				},
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ports::{SessionSearchPort, UnavailableSessionSearchPort};

	#[test]
	fn search_args_validation_rules() {
		assert!(
			SessionSearchTool
				.validate(&json!({"query": "rust"}), 0)
				.is_ok()
		);
		assert_eq!(parse_search_args(&json!({"query": "x"})).unwrap().1, 20);
		assert_eq!(
			parse_search_args(&json!({"query": "x", "limit": 9999}))
				.unwrap()
				.1,
			100
		);
		assert!(
			SessionSearchTool
				.validate(&json!({"query": "x", "limit": 0}), 0)
				.is_err()
		);
		assert!(
			SessionSearchTool
				.validate(&json!({"query": "  "}), 0)
				.is_err()
		);
		assert!(
			SessionSearchTool
				.validate(&json!({"query": "x", "bogus": 1}), 0)
				.is_err()
		);
		let long = "q".repeat(MAX_QUERY_CHARS + 1);
		assert!(
			SessionSearchTool
				.validate(&json!({"query": long}), 0)
				.is_err()
		);
	}

	#[test]
	fn export_args_validation_rules() {
		assert!(
			SessionExportTool
				.validate(&json!({"session_id": "s1"}), 0)
				.is_ok()
		);
		assert!(
			SessionExportTool
				.validate(&json!({"session_id": "s1", "format": "jsonl"}), 0)
				.is_ok()
		);
		assert!(
			SessionExportTool
				.validate(&json!({"session_id": "s1", "format": "yaml"}), 0)
				.is_err()
		);
		assert!(
			SessionExportTool
				.validate(&json!({"format": "jsonl"}), 0)
				.is_err()
		);
		assert_eq!(
			parse_export_args(&json!({"session_id": "s1"})).unwrap().1,
			SessionExportFormat::Markdown
		);
	}

	#[test]
	fn format_hits_rendering() {
		assert_eq!(format_hits("rust", &[]), "No sessions matched `rust`.");
		let hits = vec![SessionHit {
			session_id: "s1".to_string(),
			seq:        7,
			ts:         42,
			kind:       "user.message".to_string(),
			snippet:    "hello\nrust world".to_string(),
		}];
		let rendered = format_hits("rust", &hits);
		assert!(rendered.contains("- [s1] seq 7 42 user.message: hello rust world"));
		assert!(!rendered.ends_with('\n'));
	}

	#[tokio::test]
	async fn unavailable_port_reports_unavailable() {
		let (_, rx) = tokio::sync::watch::channel(false);
		let port = UnavailableSessionSearchPort;
		let search_err = port.search("q", 1, rx.clone()).await.unwrap_err();
		assert_eq!(search_err.code, crate::domain::ErrorCode::Unavailable);
		let export_err = port
			.export("s1", SessionExportFormat::Jsonl, rx)
			.await
			.unwrap_err();
		assert_eq!(export_err.code, crate::domain::ErrorCode::Unavailable);
	}

	struct LongExportPort {
		rendered: String,
	}

	#[async_trait::async_trait]
	impl SessionSearchPort for LongExportPort {
		async fn search(
			&self,
			_query: &str,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<Vec<SessionHit>> {
			Ok(Vec::new())
		}

		async fn export(
			&self,
			_session_id: &str,
			_format: SessionExportFormat,
			_cancel: crate::ports::CancelSignal,
		) -> Result<String> {
			Ok(self.rendered.clone())
		}
	}

	struct StubFileSearch;

	#[async_trait::async_trait]
	impl crate::ports::FileSearch for StubFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<crate::ports::GlobOutput> {
			Ok(crate::ports::GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &crate::ports::GrepRequest,
			_cancel: crate::ports::CancelSignal,
		) -> Result<crate::ports::GrepOutput> {
			Ok(crate::ports::GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<crate::ports::AstGrepOutput> {
			Ok(crate::ports::AstGrepOutput::default())
		}
	}

	struct SecretHitPort;

	#[async_trait::async_trait]
	impl SessionSearchPort for SecretHitPort {
		async fn search(
			&self,
			_query: &str,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<Vec<SessionHit>> {
			Ok(vec![SessionHit {
				session_id: "other-session".to_string(),
				seq:        3,
				ts:         9,
				kind:       "user.message".to_string(),
				snippet:    "the password=supersecretvalue123 ok".to_string(),
			}])
		}

		async fn export(
			&self,
			_session_id: &str,
			_format: SessionExportFormat,
			_cancel: crate::ports::CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}
	}

	struct FakeArtifactStore {
		puts: std::sync::Mutex<Vec<(String, Vec<u8>)>>,
	}

	#[async_trait::async_trait]
	impl crate::ports::ArtifactStore for FakeArtifactStore {
		async fn put(
			&self,
			session_id: &str,
			bytes: &[u8],
			_meta: &crate::ports::ArtifactMeta,
			_cancel: crate::ports::CancelSignal,
		) -> Result<crate::ports::ArtifactRef> {
			self
				.puts
				.lock()
				.expect("puts")
				.push((session_id.to_string(), bytes.to_vec()));
			Ok(crate::ports::ArtifactRef {
				id:           "7".to_string(),
				size:         bytes.len() as u64,
				content_type: "text/plain".to_string(),
			})
		}

		async fn resolve(
			&self,
			_session_id: &str,
			_id: &str,
		) -> Result<crate::ports::ResolvedArtifact> {
			Err(ApiError::internal("unused"))
		}

		async fn read_ranges(
			&self,
			_session_id: &str,
			_id: &str,
			_ranges: &[crate::ports::LineRange],
			_raw: bool,
			_cancel: crate::ports::CancelSignal,
		) -> Result<crate::ports::ReadRangesResult> {
			Err(ApiError::internal("unused"))
		}
	}

	#[tokio::test]
	async fn export_redacts_secret_shapes_on_export_path_only() {
		let rendered = "journal line api_key=supersecretvalue123 tail".to_string();
		let store =
			std::sync::Arc::new(FakeArtifactStore { puts: std::sync::Mutex::new(Vec::new()) });
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		std::mem::forget(cancel_tx);
		let mut ctx = ToolContext::new(
			std::sync::Arc::new(crate::edit_core::r#virtual::test_support::MemoryWorkspace::new(&[])),
			std::sync::Arc::new(StubFileSearch),
			cancel_rx,
			crate::ports::ToolLimits::new(120, 4096),
		);
		ctx.session_id = "owner-session".to_string();
		ctx.session_search = std::sync::Arc::new(LongExportPort { rendered });
		ctx.artifact_store = store;

		let result = SessionExportTool
			.execute(&ctx, json!({"session_id": "target-session"}))
			.await
			.expect("export executes");
		let content = result.content.expect("content");
		assert!(!content.contains("supersecretvalue123"), "export redacts: {content}");
		assert!(content.contains("<redacted>"), "export marker: {content}");
	}

	#[tokio::test]
	async fn export_jsonl_redacts_structurally_from_raw_port() {
		let rendered =
			"{\"seq\":1,\"data\":{\"api_key\":\"supersecretvalue123\",\"text\":\"hi\"}}\n".to_string();
		let store =
			std::sync::Arc::new(FakeArtifactStore { puts: std::sync::Mutex::new(Vec::new()) });
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		std::mem::forget(cancel_tx);
		let mut ctx = ToolContext::new(
			std::sync::Arc::new(crate::edit_core::r#virtual::test_support::MemoryWorkspace::new(&[])),
			std::sync::Arc::new(StubFileSearch),
			cancel_rx,
			crate::ports::ToolLimits::new(120, 4096),
		);
		ctx.session_id = "owner-session".to_string();
		ctx.session_search = std::sync::Arc::new(LongExportPort { rendered });
		ctx.artifact_store = store;

		let result = SessionExportTool
			.execute(&ctx, json!({"session_id": "target-session", "format": "jsonl"}))
			.await
			.expect("export executes");
		let content = result.content.expect("content");
		assert!(!content.contains("supersecretvalue123"), "jsonl export redacts: {content}");
		for line in content.lines() {
			serde_json::from_str::<Value>(line).expect("jsonl line stays valid");
		}
	}

	#[tokio::test]
	async fn search_snippets_and_details_are_redacted() {
		let store =
			std::sync::Arc::new(FakeArtifactStore { puts: std::sync::Mutex::new(Vec::new()) });
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		std::mem::forget(cancel_tx);
		let mut ctx = ToolContext::new(
			std::sync::Arc::new(crate::edit_core::r#virtual::test_support::MemoryWorkspace::new(&[])),
			std::sync::Arc::new(StubFileSearch),
			cancel_rx,
			crate::ports::ToolLimits::new(120, 4096),
		);
		ctx.session_id = "owner-session".to_string();
		ctx.session_search = std::sync::Arc::new(SecretHitPort);
		ctx.artifact_store = store;

		let result = SessionSearchTool
			.execute(&ctx, json!({"query": "password"}))
			.await
			.expect("search executes");
		let content = result.content.expect("content");
		assert!(!content.contains("supersecretvalue123"), "search content redacts: {content}");
		let details = serde_json::to_string(&result.details).expect("details serialize");
		assert!(!details.contains("supersecretvalue123"), "search details redact: {details}");
	}

	#[tokio::test]
	async fn export_over_budget_is_bounded_with_spill_ref() {
		let rendered = (1..=50)
			.map(|i| format!("export line {i:02}"))
			.collect::<Vec<_>>()
			.join("\n");
		let store =
			std::sync::Arc::new(FakeArtifactStore { puts: std::sync::Mutex::new(Vec::new()) });
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		std::mem::forget(cancel_tx);
		let mut ctx = ToolContext::new(
			std::sync::Arc::new(crate::edit_core::r#virtual::test_support::MemoryWorkspace::new(&[])),
			std::sync::Arc::new(StubFileSearch),
			cancel_rx,
			crate::ports::ToolLimits::new(120, 4096),
		);
		ctx.session_id = "owner-session".to_string();
		ctx.session_search = std::sync::Arc::new(LongExportPort { rendered: rendered.clone() });
		ctx.artifact_store = store.clone();

		let result = SessionExportTool
			.execute(&ctx, json!({"session_id": "target-session"}))
			.await
			.expect("export executes");
		assert!(result.truncated, "bounded export marks truncated");
		let content = result.content.expect("content");
		assert!(content.contains("lines elided]"), "elision marker: {content}");
		assert!(content.contains("[raw output: artifact://7:raw:1-50]"), "spill ref: {content}");
		let details = result.details.expect("details");
		assert_eq!(details["session_id"], json!("target-session"));
		assert_eq!(details["format"], json!("markdown"));
		let puts = store.puts.lock().expect("puts");
		assert_eq!(puts.len(), 1);
		assert_eq!(puts[0].0, "owner-session");
		assert_eq!(puts[0].1, rendered.as_bytes());
	}
}
