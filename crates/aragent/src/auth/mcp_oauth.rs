//! MCP OAuth credentials and provider wiring.
//!
//! `pi-agent` owns the protocol (discovery, PKCE, registration, token exchange);
//! this module owns the persistence side: a [`OAuthCredentialStore`] on the
//! shared [`CredentialStore`] using the `mcp_oauth:` credential ids, plus the
//! bridge from an MCP server config to a ready [`McpAuthProvider`].
//!
//! Credential ids match `oauth-flow.ts#getCredentialId`:
//! `mcp_oauth:<url>` without a profile and
//! `mcp_oauth:profile:<profile>:<url>` with one, so a profile can hold a second
//! login for the same server and neither overwrites provider API keys.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pi_agent::mcp::MCPServerConfig;
use pi_agent::mcp::oauth::{
	McpAuthProvider, McpOAuthClient, OAuthAuthProvider, OAuthCredentialStore, OAuthTokens, Pkce,
	credential_id,
};

use super::callback::{CallbackConfig, CallbackServer};
use super::pkce;
use super::store::{Credential, CredentialStore, OAuthCredentials};

pub struct StoreOAuthCredentials {
	store: Arc<std::sync::Mutex<CredentialStore>>,
}

impl StoreOAuthCredentials {
	#[must_use]
	pub fn new(store: Arc<std::sync::Mutex<CredentialStore>>) -> Self {
		Self { store }
	}

	/// Credential id for a server URL under this store's convention.
	#[must_use]
	pub fn id_for(url: &str, profile: Option<&str>) -> String {
		credential_id(url, profile)
	}
}

impl std::fmt::Debug for StoreOAuthCredentials {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("StoreOAuthCredentials")
			.finish_non_exhaustive()
	}
}

impl OAuthCredentialStore for StoreOAuthCredentials {
	fn load(&self, credential_id: &str) -> Option<OAuthTokens> {
		let store = self
			.store
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let stored = store.get(credential_id).ok().flatten()?;
		let Credential::OAuth(oauth) = stored.credential else {
			return None;
		};
		let access = oauth.access.trim().to_string();
		let refresh = oauth.refresh.trim().to_string();
		if access.is_empty() && refresh.is_empty() {
			return None;
		}
		Some(OAuthTokens {
			access_token: access,
			refresh_token: (!refresh.is_empty()).then_some(refresh),
			expires_at_ms: (oauth.expires > 0).then_some(oauth.expires as u64),
			scope: None,
			token_type: None,
			client_id: oauth.client_id,
			client_secret: oauth.client_secret,
		})
	}

	fn save(&self, credential_id: &str, tokens: &OAuthTokens) {
		// Credential-store errors are surfaced by the login path; a failed
		// refresh write must not crash an active session, and the next load
		// simply re-refreshes.
		let store = self
			.store
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		// A refresh response carries no client registration; keep the stored
		// DCR id/secret so the next turn still resolves a client.
		let existing = store
			.get(credential_id)
			.ok()
			.flatten()
			.and_then(|stored| match stored.credential {
				Credential::OAuth(oauth) => Some(oauth),
				_ => None,
			});
		let credential = Credential::OAuth(OAuthCredentials {
			access: tokens.access_token.clone(),
			refresh: tokens.refresh_token.clone().unwrap_or_default(),
			expires: tokens.expires_at_ms.map(|ms| ms as i64).unwrap_or(0),
			client_id: tokens
				.client_id
				.clone()
				.or_else(|| existing.as_ref().and_then(|oauth| oauth.client_id.clone())),
			client_secret: tokens
				.client_secret
				.clone()
				.or_else(|| existing.as_ref().and_then(|oauth| oauth.client_secret.clone())),
			..OAuthCredentials::default()
		});
		let _ = store.upsert(credential_id, &credential);
	}
}
/// `oauth` block of an MCP server config (`MCPOAuthConfig`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpOAuthSettings {
	pub client_id: Option<String>,
	pub client_secret: Option<String>,
	pub scopes: Vec<String>,
	/// OAuth resource indicator; defaults to the server URL.
	pub resource: Option<String>,
	pub profile: Option<String>,
	/// Loopback callback port for the interactive login.
	pub callback_port: Option<u16>,
	/// Loopback callback path (`oauth.callbackPath`), default `/callback`.
	pub callback_path: Option<String>,
	/// Explicit redirect URI override (`oauth.redirectUri`).
	pub redirect_uri: Option<String>,
}

impl McpOAuthSettings {
	/// Credential id for a server URL, honouring the configured profile.
	#[must_use]
	pub fn credential_id(&self, url: &str) -> String {
		credential_id(url, self.profile.as_deref())
	}

	/// Scope string to send when the server advertises none of its own.
	#[must_use]
	pub fn scope(&self) -> Option<String> {
		(!self.scopes.is_empty()).then(|| self.scopes.join(" "))
	}
}

fn text(value: &serde_json::Value, key: &str) -> Option<String> {
	value
		.get(key)
		.and_then(serde_json::Value::as_str)
		.map(str::trim)
		.filter(|text| !text.is_empty())
		.map(str::to_string)
}

/// Extract the OAuth settings from a server config, when OAuth is requested.
///
/// `auth.type == "oauth"` alone requests OAuth with defaults; an `oauth` block
/// supplies the client id/scopes regardless of `auth.type`, matching the TS
/// schema where both fields are independent.
#[must_use]
pub fn settings_from_config(
	config: &MCPServerConfig,
	profile: Option<&str>,
) -> Option<McpOAuthSettings> {
	let (auth, oauth) = match config {
		MCPServerConfig::Http(http) => (http.auth.as_ref(), http.oauth.as_ref()),
		MCPServerConfig::Sse(sse) => (sse.auth.as_ref(), sse.oauth.as_ref()),
		MCPServerConfig::Stdio(_) => return None,
	};
	let oauth_type = auth
		.and_then(|auth| auth.get("type"))
		.and_then(serde_json::Value::as_str)
		.is_some_and(|kind| kind.eq_ignore_ascii_case("oauth"));
	if !oauth_type && oauth.is_none() {
		return None;
	}
	let mut settings = McpOAuthSettings::default();
	if let Some(oauth) = oauth.filter(|oauth| oauth.is_object()) {
		settings.client_id = text(oauth, "clientId");
		settings.client_secret = text(oauth, "clientSecret");
		settings.scopes = oauth
			.get("scopes")
			.and_then(serde_json::Value::as_array)
			.map(|scopes| {
				scopes
					.iter()
					.filter_map(serde_json::Value::as_str)
					.map(str::trim)
					.filter(|scope| !scope.is_empty())
					.map(str::to_string)
					.collect()
			})
			.unwrap_or_default();
		settings.resource = text(oauth, "resource");
		settings.profile = text(oauth, "profile").or_else(|| profile.map(str::to_string));
		settings.callback_port = oauth
			.get("callbackPort")
			.and_then(serde_json::Value::as_u64)
			.and_then(|port| u16::try_from(port).ok());
		settings.callback_path = text(oauth, "callbackPath");
		settings.redirect_uri = text(oauth, "redirectUri").or_else(|| text(oauth, "redirectURI"));
	}
	if settings.profile.is_none() {
		settings.profile = profile
			.map(str::trim)
			.filter(|profile| !profile.is_empty())
			.map(str::to_string);
	}
	if settings.client_id.is_none() {
		settings.client_id = auth.and_then(|auth| text(auth, "clientId"));
	}
	if settings.resource.is_none() {
		settings.resource = auth.and_then(|auth| text(auth, "resource"));
	}
	Some(settings)
}

/// Server URL for an HTTP/SSE MCP entry.
#[must_use]
pub fn server_url(config: &MCPServerConfig) -> Option<&str> {
	match config {
		MCPServerConfig::Http(http) => Some(http.url.trim()),
		MCPServerConfig::Sse(sse) => Some(sse.url.trim()),
		MCPServerConfig::Stdio(_) => None,
	}
}

/// One interactive MCP login target.
pub struct McpInteractiveLogin<'a> {
	pub server_name: &'a str,
	pub config:     &'a MCPServerConfig,
	pub settings:   &'a McpOAuthSettings,
}

/// RFC 9728/8414 discovery + PKCE S256 + DCR, loopback callback, token exchange.
///
/// `open_url` publishes the authorize URL (RPC `extension_ui_request`); the
/// caller persists the returned tokens under `settings.credential_id(url)`.
///
/// # Errors
///
/// Fails on discovery/registration/state/timeout/exchange errors.
pub async fn interactive_login<F>(
	request: McpInteractiveLogin<'_>,
	cancel: Arc<std::sync::atomic::AtomicBool>,
	open_url: F,
) -> Result<OAuthTokens, String>
where
	F: FnOnce(&str, Option<&str>) -> Result<(), String>,
{
	use std::sync::atomic::Ordering;
	let url = server_url(request.config)
		.filter(|url| !url.is_empty())
		.ok_or_else(|| "MCP server has no HTTP/SSE URL for OAuth".to_string())?;
	if cancel.load(Ordering::SeqCst) {
		return Err("MCP OAuth login cancelled".to_string());
	}
	let resource = request.settings.resource.clone().unwrap_or_else(|| url.to_string());
	let client = McpOAuthClient::new(resource, url);
	let metadata = client.discover(None).await.map_err(|error| error.to_string())?;
	if cancel.load(Ordering::SeqCst) {
		return Err("MCP OAuth login cancelled".to_string());
	}
	if !metadata.supports_s256() {
		return Err(format!(
			"MCP server {url} does not advertise PKCE S256 support"
		));
	}
	let state = pkce::random_state().map_err(|error| error.message)?;
	let verifier = pkce::Pkce::generate().map_err(|error| error.message)?;
	let challenge = Pkce::new(verifier.verifier, verifier.challenge);
	let configured_redirect = request.settings.redirect_uri.clone();
	let callback_path = request
		.settings
		.callback_path
		.as_deref()
		.and_then(normalize_callback_path)
		.or_else(|| configured_redirect.as_deref().and_then(redirect_path))
		.unwrap_or_else(|| "/callback".to_string());
	// `oauth.callbackPort` wins over a port parsed from `redirectUri`, matching
	// `resolveCallbackPort` in `oauth-flow.ts`.
	let callback_port =
		resolve_callback_port(request.settings.callback_port, configured_redirect.as_deref());
	let callback_hostname = resolve_callback_hostname(configured_redirect.as_deref());
	let mut callback =
		CallbackConfig::new(callback_port, &callback_path).with_hostname(&callback_hostname);
	if let Some(redirect) = configured_redirect.as_deref() {
		callback = callback.with_redirect_uri(redirect);
	}
	let server =
		CallbackServer::start(&callback, &state, "mcp").map_err(|error| error.message)?;
	let redirect_uri = configured_redirect.unwrap_or_else(|| server.redirect_uri().to_string());
	let (client_id, client_secret) = match request.settings.client_id.clone() {
		Some(client_id) => (client_id, request.settings.client_secret.clone()),
		None => {
			// DCR: the registration is scoped to this login; a client that
			// requires a stable client id should configure `oauth.clientId`.
			let registered = client
				.register(&metadata, &redirect_uri, &format!("omp-{}", request.server_name))
				.await
				.map_err(|error| error.to_string())?;
			(
				registered.client_id,
				registered.client_secret.or_else(|| request.settings.client_secret.clone()),
			)
		},
	};
	let authorize = client
		.authorization_url(
			&metadata,
			&client_id,
			&redirect_uri,
			&challenge,
			&state,
			request.settings.scope().as_deref(),
		)
		.map_err(|error| error.to_string())?;
	if cancel.load(Ordering::SeqCst) {
		return Err("MCP OAuth login cancelled".to_string());
	}
	server.set_pending_auth_url(&authorize);
	open_url(&authorize, server.launch_url())?;
	let started = Instant::now();
	let outcome = loop {
		if cancel.load(Ordering::SeqCst) {
			return Err("MCP OAuth login cancelled".to_string());
		}
		if let Some(signal) = server.poll() {
			let outcome = signal.map_err(|error| error.message)?;
			if !state.is_empty() && !pkce::constant_time_eq(&outcome.state, &state) {
				return Err("OAuth state mismatch".to_string());
			}
			break outcome;
		}
		if started.elapsed() >= Duration::from_secs(300) {
			return Err("MCP OAuth login timed out".to_string());
		}
		tokio::time::sleep(Duration::from_millis(40)).await;
	};
	let mut tokens = client
		.exchange_code(
			&metadata,
			&client_id,
			client_secret.as_deref(),
			&outcome.code,
			&redirect_uri,
			&challenge,
			request.settings.scope().as_deref(),
		)
		.await
		.map_err(|error| error.to_string())?;
	tokens.client_id = Some(client_id);
	tokens.client_secret = client_secret;
	Ok(tokens)
}

/// Path component of an absolute redirect URI, used to bind the loopback
/// callback when the config supplies an explicit redirect URI.
fn redirect_path(uri: &str) -> Option<String> {
	let rest = uri.split_once("://")?.1;
	let path = &rest[rest.find('/')?..];
	Some(path.split(['?', '#']).next().unwrap_or("/callback").to_string())
}

/// `resolveCallbackPath`: trim, default `/callback`, and give a bare path a
/// leading slash.
fn normalize_callback_path(raw: &str) -> Option<String> {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return None;
	}
	Some(if trimmed.starts_with('/') {
		trimmed.to_string()
	} else {
		format!("/{trimmed}")
	})
}

/// Split a redirect URI into scheme, host, and explicit port without pulling in
/// a URL parser (the callback only needs the loopback cases).
fn redirect_parts(uri: &str) -> Option<(&str, &str, Option<u16>)> {
	let (scheme, rest) = uri.split_once("://")?;
	let authority = rest.split(['/', '?', '#']).next()?;
	let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
	let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
		let close = bracketed.find(']')?;
		let host = &bracketed[..close];
		let port = bracketed[close + 1..]
			.strip_prefix(':')
			.and_then(|port| port.parse::<u16>().ok());
		(host, port)
	} else if let Some((host, port)) = authority.rsplit_once(':') {
		(host, port.parse::<u16>().ok())
	} else {
		(authority, None)
	};
	Some((scheme, host, port))
}

fn is_loopback_host(host: &str) -> bool {
	matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// `resolveCallbackPort`: an explicit `oauth.callbackPort` always wins; else an
/// HTTP loopback redirect URI supplies its port (default 80). Other redirect
/// URIs leave port selection to the caller (random in this bridge).
fn resolve_callback_port(configured: Option<u16>, redirect_uri: Option<&str>) -> u16 {
	if let Some(port) = configured {
		return port;
	}
	let Some((scheme, host, port)) = redirect_uri.and_then(redirect_parts) else {
		return 0;
	};
	if !scheme.eq_ignore_ascii_case("http") || !is_loopback_host(host) {
		return 0;
	}
	port.unwrap_or(80)
}

/// `resolveCallbackHostname`: bind `localhost` as dual-stack when the redirect
/// URI says `localhost`; otherwise use the IPv4 loopback literal.
fn resolve_callback_hostname(redirect_uri: Option<&str>) -> String {
	match redirect_uri.and_then(redirect_parts) {
		Some((_, host, _)) if is_loopback_host(host) => host.to_string(),
		_ => "127.0.0.1".to_string(),
	}
}

/// Remove the stored OAuth token row for `credential_id`.
///
/// # Errors
///
/// Fails when the credential database cannot be written.
pub fn remove_credential(
	store: &Arc<std::sync::Mutex<CredentialStore>>,
	credential_id: &str,
) -> Result<(), String> {
	let store = store
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	store.delete_provider(credential_id).map(|_| ()).map_err(|error| error.message)
}

/// Build a provider from already-stored tokens (no interactive login).
///
/// Returns `Ok(None)` when the server is not OAuth or has no stored credential;
/// the caller then surfaces the server's own authorization error. An OAuth
/// server with a credential but no client id is a configuration error.
///
/// # Errors
///
/// Fails when discovery cannot find valid metadata or when the credential
/// exists without a client id.
pub async fn provider_for_server(
	store: Arc<std::sync::Mutex<CredentialStore>>,
	config: &MCPServerConfig,
	profile: Option<&str>,
) -> Result<Option<Arc<dyn McpAuthProvider>>, String> {
	provider_for_credentials(StoreOAuthCredentials::new(store), config, profile).await
}

/// Open `agent_db` lazily only when `config` requests OAuth and `agent_db`
/// already exists, so non-OAuth servers or fresh directories never create an
/// empty credential database.
///
/// # Errors
///
/// Fails when `agent.db` cannot be opened, discovery fails, or a stored
/// credential lacks `oauth.clientId`.
pub async fn provider_for_server_at(
	agent_db: &std::path::Path,
	config: &MCPServerConfig,
	profile: Option<&str>,
) -> Result<Option<Arc<dyn McpAuthProvider>>, String> {
	let Some(_) = server_url(config).filter(|url| !url.is_empty()) else {
		return Ok(None);
	};
	if settings_from_config(config, profile).is_none() || !agent_db.is_file() {
		return Ok(None);
	}
	let store = CredentialStore::open(agent_db).map_err(|error| error.to_string())?;
	provider_for_credentials(
		StoreOAuthCredentials::new(Arc::new(std::sync::Mutex::new(store))),
		config,
		profile,
	)
	.await
}

async fn provider_for_credentials(
	credentials: StoreOAuthCredentials,
	config: &MCPServerConfig,
	profile: Option<&str>,
) -> Result<Option<Arc<dyn McpAuthProvider>>, String> {
	let Some(url) = server_url(config).filter(|url| !url.is_empty()) else {
		return Ok(None);
	};
	let Some(settings) = settings_from_config(config, profile) else {
		return Ok(None);
	};
	let id = settings.credential_id(url);
	let Some(tokens) = credentials.load(&id) else {
		return Ok(None);
	};
	let Some(client_id) = settings
		.client_id
		.clone()
		.or_else(|| tokens.client_id.clone())
	else {
		return Err(format!(
			"MCP server {url} has an OAuth credential but no client id; set oauth.clientId or log in again"
		));
	};
	let client_secret = settings
		.client_secret
		.clone()
		.or_else(|| tokens.client_secret.clone());
	let resource = settings.resource.clone().unwrap_or_else(|| url.to_string());
	let client = McpOAuthClient::new(resource, url);
	let metadata = client
		.discover(None)
		.await
		.map_err(|error| error.to_string())?;
	Ok(Some(Arc::new(OAuthAuthProvider::new(
		client,
		metadata,
		client_id,
		client_secret,
		Arc::new(credentials),
		id,
		tokens,
	))))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn https_server(oauth: serde_json::Value) -> MCPServerConfig {
		MCPServerConfig::Http(pi_agent::mcp::MCPHttpServerConfig {
			url: "https://mcp.example/sse".to_string(),
			headers: std::collections::HashMap::new(),
			timeout: None,
			request_id_format: None,
			header_policy: None,
			auth: Some(serde_json::json!({"type": "oauth"})),
			oauth: Some(oauth),
		})
	}

	#[test]
	fn dcr_client_registration_survives_save_and_refresh() {
		let store = Arc::new(std::sync::Mutex::new(
			CredentialStore::in_memory().expect("store"),
		));
		let credentials = StoreOAuthCredentials::new(Arc::clone(&store));
		let id = "mcp_oauth:https://mcp.example/dcr";
		credentials.save(
			id,
			&OAuthTokens {
				access_token: "access".to_string(),
				refresh_token: Some("refresh".to_string()),
				client_id: Some("dcr-client".to_string()),
				client_secret: Some("dcr-secret".to_string()),
				..OAuthTokens::default()
			},
		);
		let loaded = credentials.load(id).expect("stored");
		assert_eq!(loaded.client_id.as_deref(), Some("dcr-client"));
		assert_eq!(loaded.client_secret.as_deref(), Some("dcr-secret"));

		// A refresh response has no client registration; the stored one is kept
		// so the next turn can still resolve a client id.
		credentials.save(
			id,
			&OAuthTokens {
				access_token: "access-2".to_string(),
				refresh_token: Some("refresh-2".to_string()),
				..OAuthTokens::default()
			},
		);
		let refreshed = credentials.load(id).expect("refreshed");
		assert_eq!(refreshed.access_token, "access-2");
		assert_eq!(refreshed.client_id.as_deref(), Some("dcr-client"));
		assert_eq!(refreshed.client_secret.as_deref(), Some("dcr-secret"));
	}

	#[test]
	fn callback_path_without_leading_slash_is_normalized() {
		assert_eq!(normalize_callback_path("oauth/callback").as_deref(), Some("/oauth/callback"));
		assert_eq!(normalize_callback_path("  /callback ").as_deref(), Some("/callback"));
		assert_eq!(normalize_callback_path("   "), None);
	}

	#[test]
	fn callback_port_precedes_the_redirect_uri_port() {
		assert_eq!(
			resolve_callback_port(Some(1455), Some("http://localhost:9999/callback")),
			1455,
			"oauth.callbackPort wins over the redirect URI"
		);
		assert_eq!(
			resolve_callback_port(None, Some("http://localhost:9999/callback")),
			9999
		);
		assert_eq!(
			resolve_callback_port(None, Some("https://localhost:9999/callback")),
			0,
			"only an HTTP loopback redirect supplies a port"
		);
	}

	#[test]
	fn localhost_redirect_binds_localhost_dual_stack() {
		assert_eq!(
			resolve_callback_hostname(Some("http://localhost:1455/callback")),
			"localhost"
		);
		assert_eq!(
			resolve_callback_hostname(Some("http://127.0.0.1:1455/callback")),
			"127.0.0.1"
		);
		assert_eq!(resolve_callback_hostname(None), "127.0.0.1");
	}

	#[test]
	fn credentials_round_trip_under_the_mcp_id() {
		let store = Arc::new(std::sync::Mutex::new(
			CredentialStore::in_memory().expect("store"),
		));
		let credentials = StoreOAuthCredentials::new(Arc::clone(&store));
		let id = StoreOAuthCredentials::id_for("https://mcp.example/sse", Some("work"));
		assert_eq!(id, "mcp_oauth:profile:work:https://mcp.example/sse");

		assert!(credentials.load(&id).is_none());
		credentials.save(
			&id,
			&OAuthTokens {
				access_token: "access".to_string(),
				refresh_token: Some("refresh".to_string()),
				expires_at_ms: Some(1_700_000_000_000),
				..OAuthTokens::default()
			},
		);
		let loaded = credentials.load(&id).expect("stored");
		assert_eq!(loaded.access_token, "access");
		assert_eq!(loaded.refresh_token.as_deref(), Some("refresh"));
		assert_eq!(loaded.expires_at_ms, Some(1_700_000_000_000));

		// The credential lives under its own provider row, not the server name.
		let stored = store.lock().expect("store").get(&id).expect("get").expect("row");
		assert_eq!(stored.provider, id);
		assert_eq!(stored.credential.credential_type(), "oauth");
	}

	#[test]
	fn empty_credential_reads_as_absent() {
		let store = Arc::new(std::sync::Mutex::new(
			CredentialStore::in_memory().expect("store"),
		));
		let credentials = StoreOAuthCredentials::new(Arc::clone(&store));
		credentials.save("mcp_oauth:empty", &OAuthTokens::default());
		assert!(credentials.load("mcp_oauth:empty").is_none());
	}

	#[test]
	fn settings_parse_client_id_scopes_resource_and_profile() {
		let config = https_server(serde_json::json!({
			"clientId": "client-1",
			"clientSecret": "secret-1",
			"scopes": ["read", "write", " "],
			"resource": "https://mcp.example/resource",
			"profile": "work",
			"callbackPort": 7777,
		}));
		let settings = settings_from_config(&config, None).expect("oauth settings");
		assert_eq!(settings.client_id.as_deref(), Some("client-1"));
		assert_eq!(settings.client_secret.as_deref(), Some("secret-1"));
		assert_eq!(settings.scopes, vec!["read".to_string(), "write".to_string()]);
		assert_eq!(settings.scope().as_deref(), Some("read write"));
		assert_eq!(settings.resource.as_deref(), Some("https://mcp.example/resource"));
		assert_eq!(settings.profile.as_deref(), Some("work"));
		assert_eq!(settings.callback_port, Some(7777));
		assert_eq!(
			settings.credential_id("https://mcp.example/sse"),
			"mcp_oauth:profile:work:https://mcp.example/sse"
		);
	}

	#[test]
	fn auth_type_oauth_without_a_block_is_enough() {
		let config = MCPServerConfig::Http(pi_agent::mcp::MCPHttpServerConfig {
			url: "https://mcp.example/sse".to_string(),
			headers: std::collections::HashMap::new(),
			timeout: None,
			request_id_format: None,
			header_policy: None,
			auth: Some(serde_json::json!({"type": "oauth"})),
			oauth: None,
		});
		let settings = settings_from_config(&config, Some("personal")).expect("settings");
		assert!(settings.client_id.is_none());
		assert_eq!(settings.profile.as_deref(), Some("personal"));
	}

	#[test]
	fn bearer_and_stdio_servers_have_no_oauth_settings() {
		let bearer = MCPServerConfig::Http(pi_agent::mcp::MCPHttpServerConfig {
			url: "https://mcp.example/sse".to_string(),
			headers: std::collections::HashMap::from([(
				"Authorization".to_string(),
				"Bearer static".to_string(),
			)]),
			timeout: None,
			request_id_format: None,
			header_policy: None,
			auth: Some(serde_json::json!({"type": "bearer"})),
			oauth: None,
		});
		assert!(settings_from_config(&bearer, None).is_none());
		let stdio = MCPServerConfig::Stdio(pi_agent::mcp::MCPStdioServerConfig {
			command: "echo".to_string(),
			args: Vec::new(),
			env: std::collections::HashMap::new(),
			cwd: None,
			timeout: None,
			request_id_format: None,
		});
		assert!(settings_from_config(&stdio, None).is_none());
		assert!(server_url(&stdio).is_none());
	}

	#[tokio::test]
	async fn provider_is_none_without_a_stored_credential() {
		let store = Arc::new(std::sync::Mutex::new(
			CredentialStore::in_memory().expect("store"),
		));
		let config = https_server(serde_json::json!({"clientId": "client-1"}));
		let provider = provider_for_server(store, &config, None)
			.await
			.expect("no discovery without a credential");
		assert!(provider.is_none());
	}
}
