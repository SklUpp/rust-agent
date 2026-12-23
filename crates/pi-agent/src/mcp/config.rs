use crate::mcp::types::MCPServerConfig;

/// Validate one MCP server entry.
///
/// OAuth is accepted: `auth.type == "oauth"` or an `oauth` block makes the
/// connection resolve a bearer token through
/// [`crate::mcp::oauth::McpAuthProvider`]. A static `Authorization` header and
/// OAuth are mutually exclusive so a stale configured token cannot silently
/// shadow a refreshable credential.
pub fn validate_server_config(name: &str, config: &MCPServerConfig) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    match config {
        MCPServerConfig::Stdio(s) => {
            if s.command.trim().is_empty() {
                errors.push(format!("Server \"{}\": stdio server requires \"command\" field", name));
            }
        }
        MCPServerConfig::Http(h) => {
            if h.url.trim().is_empty() {
                errors.push(format!("Server \"{}\": http server requires \"url\" field", name));
            }
            validate_auth(name, h.url.trim(), &h.headers, h.auth.as_ref(), h.oauth.as_ref(), &mut errors);
        }
        MCPServerConfig::Sse(s) => {
            if s.url.trim().is_empty() {
                errors.push(format!("Server \"{}\": sse server requires \"url\" field", name));
            }
            validate_auth(name, s.url.trim(), &s.headers, s.auth.as_ref(), s.oauth.as_ref(), &mut errors);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_auth(
    name: &str,
    url: &str,
    headers: &std::collections::HashMap<String, String>,
    auth: Option<&serde_json::Value>,
    oauth: Option<&serde_json::Value>,
    errors: &mut Vec<String>,
) {
    let auth_type = auth
        .and_then(|auth| auth.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim);
    // `apiKey` is the documented spelling; accept any casing so `apikey`
    // written by hand is not rejected as an unknown type.
    let normalized = auth_type.map(str::to_ascii_lowercase);
    match normalized.as_deref() {
        None | Some("oauth" | "bearer" | "none" | "apikey") => {}
        Some(other) => errors.push(format!(
            "Server \"{name}\": unknown auth type \"{other}\" (expected oauth, bearer, apiKey, or none)"
        )),
    }

    let oauth_requested = normalized.as_deref() == Some("oauth") || oauth.is_some();
    if let Some(oauth) = oauth {
        if !oauth.is_object() {
            errors.push(format!(
                "Server \"{name}\": \"oauth\" must be an object (clientId, scopes, resource, callbackPort)"
            ));
        }
    }
    if oauth_requested {
        if url.is_empty() {
            errors.push(format!(
                "Server \"{name}\": OAuth requires a server \"url\" to discover metadata"
            ));
        }
        let has_static_auth = headers
            .keys()
            .any(|key| key.eq_ignore_ascii_case("authorization"));
        if has_static_auth {
            errors.push(format!(
                "Server \"{name}\": set either an Authorization header or OAuth, not both"
            ));
        }
        if let Some(client_id) = oauth
            .and_then(|oauth| oauth.get("clientId"))
            .and_then(serde_json::Value::as_str)
            && client_id.trim().is_empty()
        {
            errors.push(format!(
                "Server \"{name}\": \"oauth.clientId\" must not be empty"
            ));
        }
        if let Some(scopes) = oauth.and_then(|oauth| oauth.get("scopes"))
            && !scopes.is_array()
        {
            errors.push(format!(
                "Server \"{name}\": \"oauth.scopes\" must be an array of strings"
            ));
        }
    }
}
