//! `aragent-mcp`: MCP client facade for aragent hosts.
//!
//! Wraps `rmcp` 3.17.1 (Streamable HTTP + optional stdio) behind a
//! small facade the engine can adapt through a portable port:
//! config parsing with trust snapshots, tool-descriptor pinning
//! (rug-pull detection), SSRF/redirect policy, env/Keystore token
//! sourcing, `mcp__<server>__<tool>` naming, unicode cleanup +
//! taint tagging of external content, and schema/token budgets.
//!
//! Security posture: the handler declares no sampling, elicitation,
//! or roots capability and refuses server-initiated requests; tokens
//! never come from config values or logs; plain HTTP and loopback
//! endpoints require explicit opt-ins.
//!
//! This crate is a host crate: it may use `std::fs`, processes (with
//! the `stdio` feature), and the network. `aragent-engine` stays
//! free of all of that and depends on none of it.

#![cfg_attr(
	test,
	allow(clippy::unwrap_used, clippy::expect_used, reason = "tests assert on known-good fixtures")
)]

pub mod budget;
pub mod client;
pub mod config;
pub mod content;
pub mod error;
pub mod naming;
pub mod pinning;
pub mod token;
pub mod transport;
pub mod url_validation;

pub use budget::{
	BudgetRejection, BudgetReport, ToolBudget, estimate_tokens, estimate_value_tokens,
};
pub use client::{
	ConnectOptions, ContentChunk, McpClient, McpClientHandler, ResourceBody, ResourceDescriptor,
	ResourceView, ServerCapabilitiesSummary, ServerInfoView, ToolCallOutcome, ToolDescriptor,
	negotiate_protocol_version, preferred_protocol_versions,
};
pub use config::{
	ConfigError, ConfigTrust, McpConfigFile, McpGlobalConfig, McpServerConfig, StdioEnv,
	TrustVerdict, canonical_json, parse_mcp_json, parse_mcp_toml, parse_mcp_toml_full,
	server_snapshot_hash, server_snapshot_hash_with_global, sha256_hex, snapshot_hash_from_bytes,
	snapshot_hash_from_toml, snapshot_hash_from_value,
};
pub use content::{
	CleanedText, DefaultTaintTagger, TaggedText, Taint, TaintTagger, clean_external_text,
	clean_json_strings, tag_external_text,
};
pub use error::McpError;
pub use naming::{
	NamingError, exposed_tool_name, parse_exposed_tool_name, validate_server_name,
	validate_tool_name,
};
pub use pinning::{PinnedToolDescriptor, RugPullReport, ToolPinStore};
pub use token::{
	CallbackTokenProvider, EnvTokenProvider, SecretToken, TokenError, TokenProvider, resolve_token,
};
pub use transport::{
	MAX_REDIRECT_HOPS, RedirectAction, RedirectDecision, RedirectPolicyConfig, TokioLookupResolver,
	ValidatingResolver, build_http_client, decide_redirect, mcp_redirect_policy,
};
pub use url_validation::{
	UrlPolicy, UrlValidationError, validate_resolved_addr, validate_resolved_addrs,
	validate_server_url, validate_url,
};
