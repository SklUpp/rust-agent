//! Facade error type. Messages are bounded and never contain token
//! material, request URLs with credentials, or full server payloads.

use crate::{
	budget::BudgetRejection, config::ConfigError, naming::NamingError, pinning::RugPullReport,
	token::TokenError, url_validation::UrlValidationError,
};

/// Truncate a third-party error string for display/logging.
pub(crate) fn bounded(mut message: String) -> String {
	const MAX_CHARS: usize = 512;
	if message.chars().count() > MAX_CHARS {
		message = message.chars().take(MAX_CHARS).collect();
		message.push('…');
	}
	message
}

/// Errors surfaced by the MCP facade.
#[derive(Debug, thiserror::Error)]
pub enum McpError {
	#[error("config error: {0}")]
	Config(#[from] ConfigError),
	#[error("URL policy error: {0}")]
	Url(#[from] UrlValidationError),
	#[error("naming error: {0}")]
	Naming(#[from] NamingError),
	#[error("token error: {0}")]
	Token(#[from] TokenError),
	#[error("tool descriptors changed since pinning (rug pull): {0:?}")]
	RugPull(RugPullReport),
	#[error("tool '{0}' is not callable under the current budget/filters")]
	ToolDenied(String),
	#[error("tool '{tool}' rejected by budget: {reason:?}")]
	BudgetRejected {
		/// Raw tool name.
		tool:   String,
		/// Budget verdict.
		reason: BudgetRejection,
	},
	#[error("server requires unsupported {0} (client declares no sampling/elicitation/tasks)")]
	UnsupportedServerInput(&'static str),
	#[error("server is not connected")]
	NotConnected,
	#[error("MCP service error: {0}")]
	Service(String),
	#[error("MCP connect error: {0}")]
	Connect(String),
	#[error("HTTP client error: {0}")]
	HttpClient(String),
	#[error("stdio transport requires the 'stdio' feature of aragent-mcp")]
	StdioFeatureDisabled,
	#[cfg(feature = "stdio")]
	#[error("stdio spawn error: {0}")]
	Io(#[from] std::io::Error),
}
