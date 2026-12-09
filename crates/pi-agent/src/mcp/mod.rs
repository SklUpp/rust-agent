pub mod config;
pub mod error;
pub mod oauth;
pub mod timeout;
pub mod types;
pub mod redact;
pub mod transports;
pub mod client;

pub use config::validate_server_config;
pub use error::McpError;
pub use oauth::{
	AuthChallenge, AuthorizationServerMetadata, McpAuthProvider, McpOAuthClient, OAuthAuthProvider,
	OAuthCredentialStore, OAuthTokens, Pkce, RegisteredClient, credential_id, is_auth_failure,
};
pub use redact::{redact_headers_for_log, redact_url_for_log};
pub use timeout::{describe_mcp_timeout, is_mcp_timeout_enabled, resolve_mcp_timeout_ms};
pub use types::*;
pub use client::{
	connect_to_server, connect_to_server_with_auth, get_active_session,
	is_retriable_connection_error, list_active_sessions, register_active_session,
	unregister_active_session, McpConnection,
};

#[cfg(feature = "test-support")]
pub use rmcp::transport::child_process::{ChildKillController, ReapError};
#[cfg(feature = "test-support")]
pub use transports::rmcp_adapter::ChildKillHook;
