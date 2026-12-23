//! Advertised ACP surface: `initialize`, `authenticate` and `_omp/*`
//! extension payloads.
//!
//! Ground truth is `modes/acp/acp-agent.ts` (`initialize` 631-675,
//! `authenticate` 678-689, `extMethod` 1128-1199). Only what this build
//! actually serves is advertised: `loadSession`, MCP `http`/`sse`, embedded
//! context/images and the list/fork/resume/close session capabilities. No
//! audio prompt capability, no client-side `fs`/`terminal`/`elicitation`
//! claim (those are client gates).

use serde_json::{Value, json};

use super::protocol::{
	AgentInfo, ClientCapabilities, INTERNAL_ERROR, PROTOCOL_VERSION, RequestError,
};

/// Auth method ids this build accepts.
pub const AUTH_AGENT: &str = "agent";

/// `initialize` result. Capabilities are the TS-advertised set, which is
/// exactly what the Rust driver serves. Terminal auth is not advertised: this
/// build has no interactive TUI path for it.
#[must_use]
pub fn initialize_result(_client: &ClientCapabilities) -> Value {
	let auth_methods = vec![json!({
		"id": AUTH_AGENT,
		"name": "Use existing local credentials",
		"description": "Authenticate via the provider keys/OAuth state already configured under ~/.aragent.",
	})];
	json!({
		"protocolVersion": PROTOCOL_VERSION,
		"agentInfo": AgentInfo::default(),
		"authMethods": auth_methods,
		"agentCapabilities": {
			"loadSession": true,
			"mcpCapabilities": { "http": true, "sse": true },
			"promptCapabilities": { "embeddedContext": true, "image": true },
			"sessionCapabilities": {
				"list": {},
				"fork": {},
				"resume": {},
				"close": {},
			},
		},
	})
}

/// `authenticate` result.
///
/// `agent` is the TS-exact no-op: credentials are resolved from the existing
/// store at turn time, so there is nothing to verify here. Unsupported method
/// ids (including legacy `terminal`) fail closed.
pub fn authenticate(method_id: &str, _client: &ClientCapabilities) -> Result<Value, RequestError> {
	match method_id {
		AUTH_AGENT => Ok(json!({})),
		other => Err(RequestError::new(INTERNAL_ERROR, format!("Unknown ACP auth method: {other}"))),
	}
}

/// Extension listing. No extension loader exists in this build; the TS
/// boundary already excludes plugin/extension execution, so the list is empty
/// rather than invented.
#[must_use]
pub fn extensions_payload() -> Value {
	json!({ "extensions": [] })
}

/// Extension toggling reuses the excluded-verb boundary text instead of
/// pretending to enable a provider. `enabled` is echoed only when the toggle
/// actually applies, so neither branch fabricates state.
pub fn extension_toggle_error(provider_id: &str) -> RequestError {
	RequestError::new(
		INTERNAL_ERROR,
		format!(
			"Cannot toggle ACP extension `{provider_id}`: plugin and extension execution is outside the approved boundary"
		),
	)
}

/// Unknown extension method, matching the TS default arm (`-32603` at the
/// transport boundary).
pub fn unknown_ext_method(method: &str) -> RequestError {
	RequestError::new(INTERNAL_ERROR, format!("Unknown ACP ext method: {method}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::acp::protocol::{AGENT_NAME, AGENT_TITLE};

	#[test]
	fn initialize_advertises_exact_ts_surface() {
		let result = initialize_result(&ClientCapabilities::default());
		assert_eq!(result["protocolVersion"], json!(1));
		assert_eq!(result["agentInfo"]["name"], json!(AGENT_NAME));
		assert_eq!(result["agentInfo"]["title"], json!(AGENT_TITLE));
		assert_eq!(result["agentCapabilities"]["loadSession"], json!(true));
		assert_eq!(result["agentCapabilities"]["mcpCapabilities"]["http"], json!(true));
		assert_eq!(result["agentCapabilities"]["promptCapabilities"]["image"], json!(true));
		assert_eq!(result["agentCapabilities"]["sessionCapabilities"]["fork"], json!({}));
		assert_eq!(result["authMethods"].as_array().map(Vec::len), Some(1));
	}

	#[test]
	fn terminal_auth_is_not_advertised() {
		let absent = ClientCapabilities::default();
		let result = initialize_result(&absent);
		assert_eq!(result["authMethods"].as_array().map(Vec::len), Some(1));
		assert!(authenticate("terminal", &absent).is_err());

		let present: ClientCapabilities =
			serde_json::from_value(json!({ "auth": { "terminal": true } })).expect("caps");
		let result = initialize_result(&present);
		assert_eq!(result["authMethods"].as_array().map(Vec::len), Some(1));
		assert!(authenticate("terminal", &present).is_err());
	}

	#[test]
	fn unknown_auth_method_is_typed() {
		let error = authenticate("nope", &ClientCapabilities::default()).expect_err("unknown");
		assert_eq!(error.message, "Unknown ACP auth method: nope");
	}
}
