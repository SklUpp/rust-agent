//! OAuth 2.1 for MCP HTTP/SSE servers.
//!
//! Mirrors `packages/coding-agent/src/mcp/oauth-{flow,discovery,credentials}.ts`:
//!
//! * RFC 9728 protected-resource metadata discovery, including the
//!   `WWW-Authenticate` `resource_metadata` hint and the path-prefixed
//!   well-known variants.
//! * RFC 8414 authorization-server metadata discovery with an exact issuer
//!   check (a mismatched metadata document is skipped, not trusted).
//! * PKCE with S256 (the digest is computed by the caller, `arag` uses
//!   `auth::pkce`; this crate carries no crypto dependency), plus dynamic
//!   client registration.
//! * RFC 8707 `resource` indicators, only for a resource on the MCP server's
//!   own origin.
//! * Credential ids in the `mcp_oauth:profile:<profile>:<url>` /
//!   `mcp_oauth:<url>` shape and a [`OAuthCredentialStore`] the credential
//!   store implements.
//! * A [`McpAuthProvider`] the transports use to inject the bearer token and
//!   to refresh once after a 401/403.
//!
//! Network access is limited to discovery, registration and token endpoints.
//! Every failure is an [`McpError`]; there is no silent unauthenticated retry.

use std::collections::HashMap;
use std::fmt::Debug;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::mcp::error::McpError;

/// Prefix of every stored MCP OAuth credential id.
pub const CREDENTIAL_PREFIX: &str = "mcp_oauth";

/// Credential-store id for a server URL (`oauth-flow.ts#getCredentialId`).
///
/// A profile scopes the credential so the same server can hold separate
/// logins; without one the id is `mcp_oauth:<url>`.
#[must_use]
pub fn credential_id(url: &str, profile: Option<&str>) -> String {
	let url = url.trim();
	match profile.map(str::trim).filter(|profile| !profile.is_empty()) {
		Some(profile) => format!("{CREDENTIAL_PREFIX}:profile:{profile}:{url}"),
		None => format!("{CREDENTIAL_PREFIX}:{url}"),
	}
}

/// PKCE pair. The challenge is the base64url(SHA-256(verifier)) digest computed
/// by the caller (`auth::pkce` in `arag`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pkce {
	pub verifier:  String,
	pub challenge: String,
}

impl Pkce {
	#[must_use]
	pub fn new(verifier: impl Into<String>, challenge: impl Into<String>) -> Self {
		Self {
			verifier:  verifier.into(),
			challenge: challenge.into(),
		}
	}
}

/// What a 401/403 `WWW-Authenticate` header told us (RFC 6750 / RFC 9728).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthChallenge {
	/// `resource_metadata="<url>"` hint; skips the well-known guesswork.
	pub resource_metadata: Option<String>,
	pub scope:             Option<String>,
	pub error:             Option<String>,
}

impl AuthChallenge {
	/// Parse a `Bearer ...` challenge value. Malformed parameters are ignored;
	/// the caller falls back to well-known discovery.
	#[must_use]
	pub fn parse(header: &str) -> Self {
		let mut challenge = Self::default();
		let trimmed = header.trim();
		let rest = trimmed
			.split_once(char::is_whitespace)
			.filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
			.map(|(_, rest)| rest)
			.unwrap_or(trimmed);
		for part in rest.split(',') {
			let Some((key, value)) = part.split_once('=') else {
				continue;
			};
			let value = value.trim().trim_matches('"').to_string();
			if value.is_empty() {
				continue;
			}
			match key.trim().to_ascii_lowercase().as_str() {
				"resource_metadata" => challenge.resource_metadata = Some(value),
				"scope" => challenge.scope = Some(value),
				"error" => challenge.error = Some(value),
				_ => {},
			}
		}
		challenge
	}
}

/// RFC 9728 protected-resource metadata (subset).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProtectedResourceMetadata {
	#[serde(default)]
	pub resource:             Option<String>,
	#[serde(default)]
	pub authorization_servers: Vec<String>,
	#[serde(default)]
	pub scopes_supported:     Vec<String>,
}

/// RFC 8414 authorization-server metadata (subset).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AuthorizationServerMetadata {
	pub issuer: String,
	pub authorization_endpoint: String,
	pub token_endpoint: String,
	#[serde(default)]
	pub registration_endpoint: Option<String>,
	#[serde(default)]
	pub scopes_supported: Vec<String>,
	#[serde(default)]
	pub code_challenge_methods_supported: Vec<String>,
	#[serde(default)]
	pub token_endpoint_auth_methods_supported: Vec<String>,
	#[serde(default)]
	pub resource_indicators_supported: Option<bool>,
}

impl AuthorizationServerMetadata {
	/// A server that advertises no methods predates PKCE mandates, so S256 is
	/// assumed supported; an explicit list must contain `S256`.
	#[must_use]
	pub fn supports_s256(&self) -> bool {
		self.code_challenge_methods_supported.is_empty()
			|| self
				.code_challenge_methods_supported
				.iter()
				.any(|method| method.eq_ignore_ascii_case("S256"))
	}
}

/// Split `scheme://authority` off a URL. Returns `None` for non-URLs.
#[must_use]
pub fn origin(url: &str) -> Option<String> {
	let url = url.trim();
	let scheme_end = url.find("://")?;
	let scheme = &url[..scheme_end];
	if scheme.is_empty() {
		return None;
	}
	let rest = &url[scheme_end + 3..];
	let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
	let authority = &rest[..authority_end];
	if authority.is_empty() {
		return None;
	}
	Some(format!("{scheme}://{authority}").to_ascii_lowercase())
}

fn path_of(url: &str) -> &str {
	let url = url.trim();
	let Some(scheme_end) = url.find("://") else {
		return "";
	};
	let rest = &url[scheme_end + 3..];
	match rest.find('/') {
		Some(index) => rest[index..].split(['?', '#']).next().unwrap_or(""),
		None => "",
	}
}

/// RFC 8707 resource indicator: only a resource on the MCP server's own origin
/// is used, otherwise `None`. The flow keeps its own URL for the well-known
/// lookup either way.
#[must_use]
pub fn resource_indicator(resource: &str, server_url: &str) -> Option<String> {
	let resource = resource.trim();
	if resource.is_empty() {
		return None;
	}
	match (origin(resource), origin(server_url)) {
		(Some(resource_origin), Some(server_origin)) if resource_origin == server_origin => {
			Some(resource.to_string())
		},
		_ => None,
	}
}

/// Candidate protected-resource metadata URLs, most specific first: the
/// `resource_metadata` hint, then `/.well-known/oauth-protected-resource` with
/// the resource path appended (RFC 9728 §3.1), then the origin-only variant.
#[must_use]
pub fn resource_metadata_urls(resource: &str, hint: Option<&str>) -> Vec<String> {
	let mut urls = Vec::new();
	if let Some(hint) = hint.map(str::trim).filter(|hint| !hint.is_empty()) {
		urls.push(hint.to_string());
	}
	let trimmed = resource.trim().trim_end_matches('/');
	if let Some(origin) = origin(trimmed) {
		let path = path_of(trimmed).trim_end_matches('/');
		if !path.is_empty() {
			urls.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
		}
		urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
	}
	urls.dedup();
	urls
}

/// Candidate authorization-server metadata URLs (RFC 8414 §3.1), including the
/// OpenID Connect fallbacks servers in the wild still use.
#[must_use]
pub fn authorization_server_metadata_urls(issuer: &str) -> Vec<String> {
	let issuer = issuer.trim().trim_end_matches('/');
	let mut urls = Vec::new();
	let Some(origin) = origin(issuer) else {
		return urls;
	};
	let path = path_of(issuer).trim_end_matches('/');
	if !path.is_empty() {
		urls.push(format!("{origin}/.well-known/oauth-authorization-server{path}"));
		urls.push(format!("{issuer}/.well-known/openid-configuration"));
	}
	urls.push(format!("{origin}/.well-known/oauth-authorization-server"));
	urls.push(format!("{origin}/.well-known/openid-configuration"));
	urls.dedup();
	urls
}

/// Exact issuer comparison after normalizing a trailing slash/case of the
/// scheme+host. A metadata document for another issuer is never accepted.
#[must_use]
pub fn issuer_matches(expected: &str, actual: &str) -> bool {
	fn normalize(value: &str) -> String {
		let trimmed = value.trim().trim_end_matches('/');
		match origin(trimmed) {
			Some(origin) => format!("{origin}{}", path_of(trimmed).trim_end_matches('/')),
			None => trimmed.to_ascii_lowercase(),
		}
	}
	normalize(expected) == normalize(actual)
}

/// Stored token material (`oauth-credentials.ts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokens {
	#[serde(default)]
	pub access_token:  String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refresh_token: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub expires_at_ms: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub scope:         Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub token_type:    Option<String>,
	/// DCR-registered client id, persisted with the credential so later turns
	/// can refresh without re-registering.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub client_id:     Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub client_secret: Option<String>,
}

impl OAuthTokens {
	/// Expired (or within `skew`) when an absolute expiry is recorded.
	#[must_use]
	pub fn is_expired(&self, skew: Duration) -> bool {
		let Some(expires_at_ms) = self.expires_at_ms else {
			return false;
		};
		let now_ms = now_ms();
		expires_at_ms <= now_ms.saturating_add(skew.as_millis() as u64)
	}
}

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|elapsed| elapsed.as_millis() as u64)
		.unwrap_or(0)
}

/// Dynamic client registration result.
#[derive(Clone, Debug, Deserialize)]
pub struct RegisteredClient {
	pub client_id: String,
	#[serde(default)]
	pub client_secret: Option<String>,
}

/// Persistent token storage. Implemented by `aragent` on top of its credential
/// store (`auth/mcp_oauth.rs`); an in-memory map is enough for tests.
pub trait OAuthCredentialStore: Send + Sync + Debug {
	fn load(&self, credential_id: &str) -> Option<OAuthTokens>;
	fn save(&self, credential_id: &str, tokens: &OAuthTokens);
	fn remove(&self, _credential_id: &str) {}
}

/// Thread-safe in-memory store used when no credential store is wired.
#[derive(Debug, Default)]
pub struct MemoryOAuthStore {
	tokens: std::sync::Mutex<HashMap<String, OAuthTokens>>,
}

impl OAuthCredentialStore for MemoryOAuthStore {
	fn load(&self, credential_id: &str) -> Option<OAuthTokens> {
		self.tokens
			.lock()
			.ok()
			.and_then(|tokens| tokens.get(credential_id).cloned())
	}

	fn save(&self, credential_id: &str, tokens: &OAuthTokens) {
		if let Ok(mut store) = self.tokens.lock() {
			store.insert(credential_id.to_string(), tokens.clone());
		}
	}

	fn remove(&self, credential_id: &str) {
		if let Ok(mut store) = self.tokens.lock() {
			store.remove(credential_id);
		}
	}
}

/// Token material to persist with a credential write.
#[derive(Clone, Debug, Default)]
pub struct TokenWrite {
	pub access_token:  String,
	pub refresh_token: Option<String>,
	pub expires_at_ms: Option<u64>,
	pub scope:         Option<String>,
}

impl From<OAuthTokens> for TokenWrite {
	fn from(tokens: OAuthTokens) -> Self {
		Self {
			access_token:  tokens.access_token,
			refresh_token: tokens.refresh_token,
			expires_at_ms: tokens.expires_at_ms,
			scope:         tokens.scope,
		}
	}
}

/// The OAuth flow for one MCP server. Owns HTTP only; storage and PKCE material
/// are supplied by the caller so the crate stays dependency-light.
#[derive(Clone, Debug)]
pub struct McpOAuthClient {
	http:       reqwest::Client,
	/// MCP server URL (the OAuth "resource").
	resource:   String,
	/// Endpoint used for same-origin resource-indicator checks.
	server_url: String,
}

impl McpOAuthClient {
	#[must_use]
	pub fn new(resource: impl Into<String>, server_url: impl Into<String>) -> Self {
		Self {
			http: crate::tls::http_client_builder()
				.timeout(Duration::from_secs(30))
				// Redirects are never followed, matching the MCP transports: a
				// same-origin metadata/token URL must not 302 discovery or
				// tokens to an unvalidated origin.
				.redirect(reqwest::redirect::Policy::none())
				.build()
				.unwrap_or_else(|_| reqwest::Client::new()),
			resource: resource.into(),
			server_url: server_url.into(),
		}
	}

	#[must_use]
	pub fn resource(&self) -> &str {
		&self.resource
	}

	/// Loopback endpoints (any scheme) are only tolerated when the MCP server
	/// itself is loopback, so a remote server cannot point discovery at
	/// localhost.
	fn allows_loopback(&self) -> bool {
		is_loopback_url(&self.server_url)
	}
}

/// Split `scheme` and `authority` from an absolute URL.
fn scheme_and_authority(url: &str) -> Option<(&str, &str)> {
	let url = url.trim();
	let scheme_end = url.find("://")?;
	let scheme = &url[..scheme_end];
	let rest = &url[scheme_end + 3..];
	let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
	let authority = &rest[..authority_end];
	(!scheme.is_empty() && !authority.is_empty()).then_some((scheme, authority))
}

/// Extract the host, preserving IPv6 brackets so a `%25zone` suffix can be
/// distinguished from percent-encoding in a host *name*.
fn host_of(authority: &str) -> &str {
	if authority.starts_with('[') {
		return match authority.find(']') {
			Some(end) => &authority[..=end],
			None => authority,
		};
	}
	authority.split(':').next().unwrap_or("")
}

/// Parse a bracketed host as an IPv6 literal with an optional RFC 6874 zone id.
///
/// Returns `(address, has_zone)` only when the brackets enclose a valid
/// `Ipv6Addr` and, if a zone is present, it is non-empty and made of URL
/// unreserved characters. `[::1%]`, `[::1%25]` (empty encoded zone) and
/// `[::1%bad zone]` are invalid, so they can never classify as loopback.
fn parse_bracketed_ipv6(host: &str) -> Option<(Ipv6Addr, bool)> {
	let interior = host.strip_prefix('[')?.strip_suffix(']')?;
	let Some((address, zone)) = interior.split_once('%') else {
		return Some((interior.parse().ok()?, false));
	};
	// A URL-encoded `%25` arrives as a leading `25` once split at `%`.
	let zone_id = zone
		.strip_prefix("25")
		.filter(|rest| !rest.is_empty())
		.unwrap_or(zone);
	if zone_id.is_empty()
		|| zone_id.eq_ignore_ascii_case("25")
		|| !zone_id
			.chars()
			.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '~'))
	{
		return None;
	}
	Some((address.parse().ok()?, true))
}

/// Normalize a host for classification: strip IPv6 brackets, the `%zone_id`
/// of a valid bracketed IPv6 literal, and a trailing DNS root dot, so `[::1]`,
/// `[fe80::1%25eth0]` and `localhost.` classify like their bare forms.
///
/// `%` is preserved on any host that is not a valid bracketed IPv6 literal:
/// `localhost%2eexample.com`, `127%2e0%2e0%2e1` and `[::1%]` must not collapse
/// to a loopback name/address.
fn normalized_host(host: &str) -> &str {
	let host = host.trim();
	if let Some((_, zoned)) = parse_bracketed_ipv6(host) {
		let interior = &host[1..host.len() - 1];
		return if zoned {
			interior.split_once('%').map_or(interior, |(address, _)| address)
		} else {
			interior
		};
	}
	if host.starts_with('[') {
		// Malformed bracketed host: keep it intact so it cannot classify as
		// loopback or local.
		return host;
	}
	if host.parse::<Ipv6Addr>().is_ok() {
		return host;
	}
	host.split(':').next().unwrap_or("").trim_end_matches('.')
}

fn host_ip(host: &str) -> Option<IpAddr> {
	normalized_host(host).parse().ok()
}

fn ip_is_loopback(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(v4) => v4.is_loopback(),
		IpAddr::V6(v6) => {
			v6.is_loopback()
				|| v6
					.to_ipv4_mapped()
					.is_some_and(|v4| v4.is_loopback())
		},
	}
}

fn ip_is_unspecified(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(v4) => v4.is_unspecified(),
		IpAddr::V6(v6) => {
			v6.is_unspecified()
				|| v6
					.to_ipv4_mapped()
					.is_some_and(|v4| v4.is_unspecified())
		},
	}
}

fn ip_is_link_local(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(v4) => v4.is_link_local(),
		// `fe80::/10`; `Ipv6Addr::is_unicast_link_local` is not available on
		// every supported toolchain, so mask the first segment directly.
		IpAddr::V6(v6) => {
			(v6.segments()[0] & 0xffc0) == 0xfe80
				|| v6
					.to_ipv4_mapped()
					.is_some_and(|v4| v4.is_link_local())
		},
	}
}

/// Loopback hosts: `localhost`, subdomains of `localhost`, any `127.0.0.0/8`
/// address, `::1`, and IPv4-mapped loopback. Unspecified addresses (`0.0.0.0`,
/// `::`) are *not* loopback origins: they are not valid client destinations.
#[must_use]
pub fn is_loopback_host(host: &str) -> bool {
	let host = normalized_host(host);
	let lowered = host.to_ascii_lowercase();
	if lowered == "localhost" || lowered.ends_with(".localhost") {
		return true;
	}
	host_ip(host).is_some_and(ip_is_loopback)
}

/// Hosts an OAuth response must never point a remote MCP server at: loopback,
/// unspecified (`0.0.0.0`, `::`) and link-local (`169.254.0.0/16`,
/// `fe80::/10`, e.g. cloud metadata endpoints).
fn is_local_host(host: &str) -> bool {
	let host = normalized_host(host);
	let lowered = host.to_ascii_lowercase();
	if lowered == "localhost" || lowered.ends_with(".localhost") {
		return true;
	}
	host_ip(host).is_some_and(|ip| {
		ip_is_loopback(ip) || ip_is_unspecified(ip) || ip_is_link_local(ip)
	})
}

/// Whether `url` addresses a loopback host. Loopback endpoints are only
/// acceptable when the MCP server itself is loopback: a remote server must not
/// be able to steer discovery at `http://127.0.0.1:…` or `https://localhost/…`.
/// Unspecified addresses do not qualify, so a server bound to `0.0.0.0` cannot
/// grant the loopback exemption.
#[must_use]
pub fn is_loopback_url(url: &str) -> bool {
	let Some((_, authority)) = scheme_and_authority(url) else {
		return false;
	};
	let authority = authority.rsplit('@').next().unwrap_or(authority);
	is_loopback_host(host_of(authority))
}

/// Validate an OAuth URL before it is fetched or returned to the caller.
///
/// `https://` is required, except that plain `http://` is accepted on a loopback
/// host. Any loopback, unspecified or link-local host (`http` or `https`) is
/// refused unless `allow_loopback` is set (the MCP server is loopback itself),
/// so a remote server cannot point discovery, registration or tokens at a local
/// service or a cloud metadata endpoint. `file:`/`data:` schemes, empty hosts,
/// non-absolute URLs and userinfo-bearing URLs are rejected so a discovered or
/// announced endpoint cannot redirect the flow at a local file or a private
/// service.
///
/// # Errors
///
/// Returns [`McpError::Config`] naming the offending URL.
pub fn validate_oauth_url(
	url: &str,
	what: &str,
	allow_loopback: bool,
) -> Result<(), McpError> {
	let Some((scheme, authority)) = scheme_and_authority(url) else {
		return Err(McpError::Config(format!(
			"{what} is not an absolute URL: {url}"
		)));
	};
	if authority.contains('@') {
		return Err(McpError::Config(format!(
			"{what} must not carry userinfo: {url}"
		)));
	}
	let host = host_of(authority);
	if normalized_host(host).is_empty()
		|| host
			.strip_prefix('[')
			.and_then(|rest| rest.strip_suffix(']'))
			.is_some_and(str::is_empty)
	{
		return Err(McpError::Config(format!("{what} has no host: {url}")));
	}
	// A raw `%` outside `[ipv6%zone]` is percent-encoding, not host syntax:
	// reject it instead of letting `127%2e0%2e0%2e1`,
	// `localhost%2eexample.com` or a malformed `[::1%]` dodge the loopback
	// classification.
	if host.contains('%') && parse_bracketed_ipv6(host).is_none() {
		return Err(McpError::Config(format!(
			"{what} has an invalid percent-encoded host: {url}"
		)));
	}
	let loopback = is_loopback_host(host);
	if !allow_loopback && is_local_host(host) {
		return Err(McpError::Config(format!(
			"{what} points at a loopback, unspecified or link-local host, which is not allowed for a non-loopback MCP server: {url}"
		)));
	}
	match scheme.to_ascii_lowercase().as_str() {
		"https" => Ok(()),
		"http" if loopback => Ok(()),
		"http" => Err(McpError::Config(format!(
			"{what} must use https; plain http is only allowed for loopback hosts: {url}"
		))),
		other => Err(McpError::Config(format!(
			"{what} uses unsupported scheme `{other}`: {url}"
		))),
	}
}

fn same_origin(left: &str, right: &str) -> bool {
	matches!(
		(origin(left), origin(right)),
		(Some(left), Some(right)) if left == right
	)
}

fn validate_oauth_endpoints(
	metadata: &AuthorizationServerMetadata,
	allow_loopback: bool,
) -> Result<(), McpError> {
	validate_oauth_url(
		&metadata.authorization_endpoint,
		"OAuth authorization_endpoint",
		allow_loopback,
	)?;
	validate_oauth_url(
		&metadata.token_endpoint,
		"OAuth token_endpoint",
		allow_loopback,
	)?;
	if let Some(endpoint) = metadata.registration_endpoint.as_deref() {
		validate_oauth_url(endpoint, "OAuth registration_endpoint", allow_loopback)?;
	}
	Ok(())
}

/// RFC 9728 protected resource -> RFC 8414 authorization server metadata.
///
/// # Errors
///
/// Fails when a metadata URL or advertised endpoint is not a safe absolute
/// HTTPS URL (or loopback HTTP), when no candidate document parses, no
/// authorization server yields valid metadata for its own issuer, or the server
/// cannot do PKCE S256.
impl McpOAuthClient {
	pub async fn discover(
		&self,
		challenge: Option<&AuthChallenge>,
	) -> Result<AuthorizationServerMetadata, McpError> {
		let hint = challenge
			.and_then(|challenge| challenge.resource_metadata.as_deref())
			.map(str::trim)
			.filter(|hint| !hint.is_empty());
		let mut last_error = None;
		let allow_loopback = self.allows_loopback();
		for url in resource_metadata_urls(&self.resource, hint) {
			if let Err(error) = validate_oauth_url(
				&url,
				"OAuth protected-resource metadata URL",
				allow_loopback,
			) {
				last_error = Some(error);
				continue;
			}
			// A `WWW-Authenticate` hint is only followed on the server's own
			// origin; a cross-origin hint falls back to well-known discovery.
			if hint == Some(url.as_str()) && !same_origin(&url, &self.server_url) {
				last_error = Some(McpError::Config(format!(
					"OAuth resource_metadata hint {url} is not on the MCP server origin {}",
					self.server_url
				)));
				continue;
			}
			let metadata: ProtectedResourceMetadata = match self.get_json(&url).await {
				Ok(metadata) => metadata,
				Err(error) => {
					last_error = Some(error);
					continue;
				},
			};
			for issuer in metadata.authorization_servers {
				match self.fetch_authorization_server(&issuer).await {
					Ok(metadata) => return Ok(metadata),
					Err(error) => last_error = Some(error),
				}
			}
		}
		Err(last_error.unwrap_or_else(|| {
			McpError::Config(format!(
				"no OAuth metadata found for MCP server {}",
				self.server_url
			))
		}))
	}

	async fn fetch_authorization_server(
		&self,
		issuer: &str,
	) -> Result<AuthorizationServerMetadata, McpError> {
		let mut last_error = None;
		let allow_loopback = self.allows_loopback();
		for url in authorization_server_metadata_urls(issuer) {
			if let Err(error) = validate_oauth_url(
				&url,
				"OAuth authorization-server metadata URL",
				allow_loopback,
			) {
				last_error = Some(error);
				continue;
			}
			let metadata: AuthorizationServerMetadata = match self.get_json(&url).await {
				Ok(metadata) => metadata,
				Err(error) => {
					last_error = Some(error);
					continue;
				},
			};
			if !issuer_matches(issuer, &metadata.issuer) {
				last_error = Some(McpError::Config(format!(
					"OAuth metadata at {url} declares issuer {} instead of {issuer}",
					metadata.issuer
				)));
				continue;
			}
			if let Err(error) = validate_oauth_endpoints(&metadata, allow_loopback) {
				// A document that advertises a non-HTTPS endpoint is treated as
				// hostile: fail loudly instead of silently falling through to
				// another candidate.
				return Err(error);
			}
			if !metadata.supports_s256() {
				return Err(McpError::Config(format!(
					"OAuth authorization server {} does not support PKCE S256",
					metadata.issuer
				)));
			}
			return Ok(metadata);
		}
		Err(last_error.unwrap_or_else(|| {
			McpError::Config(format!("no OAuth metadata for issuer {issuer}"))
		}))
	}

	/// Dynamic client registration (RFC 7591). Servers without a registration
	/// endpoint must be configured with a client id by the caller.
	///
	/// # Errors
	///
	/// Fails when the server publishes no registration endpoint or rejects the
	/// registration request.
	pub async fn register(
		&self,
		metadata: &AuthorizationServerMetadata,
		redirect_uri: &str,
		client_name: &str,
	) -> Result<RegisteredClient, McpError> {
		let Some(endpoint) = metadata.registration_endpoint.as_deref() else {
			return Err(McpError::Config(format!(
				"OAuth authorization server {} has no registration endpoint; configure a client id",
				metadata.issuer
			)));
		};
		validate_oauth_url(
			endpoint,
			"OAuth registration endpoint",
			self.allows_loopback(),
		)?;
		let body = serde_json::json!({
			"client_name": client_name,
			"redirect_uris": [redirect_uri],
			"grant_types": ["authorization_code", "refresh_token"],
			"response_types": ["code"],
			"token_endpoint_auth_method": "none",
		});
		let response = self
			.http
			.post(endpoint)
			.header("content-type", "application/json")
			.header("accept", "application/json")
			.json(&body)
			.send()
			.await
			.map_err(transport_error)?;
		parse_response(response, "client registration").await
	}

	/// Authorization URL with PKCE S256 and the same-origin resource indicator.
	///
	/// # Errors
	///
	/// Fails when the endpoint URLs cannot be parsed into a query string.
	pub fn authorization_url(
		&self,
		metadata: &AuthorizationServerMetadata,
		client_id: &str,
		redirect_uri: &str,
		pkce: &Pkce,
		state: &str,
		scope: Option<&str>,
	) -> Result<String, McpError> {
		validate_oauth_url(
			&metadata.authorization_endpoint,
			"OAuth authorization endpoint",
			self.allows_loopback(),
		)?;
		let mut query: Vec<(&str, String)> = vec![
			("response_type", "code".to_string()),
			("client_id", client_id.to_string()),
			("redirect_uri", redirect_uri.to_string()),
			("code_challenge", pkce.challenge.clone()),
			("code_challenge_method", "S256".to_string()),
			("state", state.to_string()),
		];
		if let Some(scope) = scope.map(str::trim).filter(|scope| !scope.is_empty()) {
			query.push(("scope", scope.to_string()));
		}
		if let Some(resource) = resource_indicator(&self.resource, &self.server_url) {
			query.push(("resource", resource));
		}
		let encoded: Vec<String> = query
			.into_iter()
			.map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(&value)))
			.collect();
		let separator = if metadata.authorization_endpoint.contains('?') {
			'&'
		} else {
			'?'
		};
		Ok(format!(
			"{}{separator}{}",
			metadata.authorization_endpoint,
			encoded.join("&")
		))
	}

	/// Exchange an authorization code. The refresh token (when rotated) is part
	/// of the returned tokens so the caller can persist it atomically.
	///
	/// # Errors
	///
	/// Fails when the token endpoint rejects the request.
	#[allow(clippy::too_many_arguments, reason = "OAuth form fields")]
	pub async fn exchange_code(
		&self,
		metadata: &AuthorizationServerMetadata,
		client_id: &str,
		client_secret: Option<&str>,
		code: &str,
		redirect_uri: &str,
		pkce: &Pkce,
		scope: Option<&str>,
	) -> Result<OAuthTokens, McpError> {
		let mut form: Vec<(&str, String)> = vec![
			("grant_type", "authorization_code".to_string()),
			("client_id", client_id.to_string()),
			("code", code.to_string()),
			("redirect_uri", redirect_uri.to_string()),
			("code_verifier", pkce.verifier.clone()),
		];
		if let Some(scope) = scope.map(str::trim).filter(|scope| !scope.is_empty()) {
			form.push(("scope", scope.to_string()));
		}
		if let Some(resource) = resource_indicator(&self.resource, &self.server_url) {
			form.push(("resource", resource));
		}
		self.token_request(&metadata.token_endpoint, client_id, client_secret, &form)
			.await
	}

	/// Refresh an access token (RFC 6749 §6). Refreshing-token rotation is
	/// persisted by the caller from the returned tokens.
	///
	/// # Errors
	///
	/// Fails when the server rejects the refresh; the caller must then treat the
	/// credential as unusable rather than retrying it forever.
	pub async fn refresh(
		&self,
		metadata: &AuthorizationServerMetadata,
		client_id: &str,
		client_secret: Option<&str>,
		refresh_token: &str,
	) -> Result<OAuthTokens, McpError> {
		let mut form: Vec<(&str, String)> = vec![
			("grant_type", "refresh_token".to_string()),
			("client_id", client_id.to_string()),
			("refresh_token", refresh_token.to_string()),
		];
		if let Some(resource) = resource_indicator(&self.resource, &self.server_url) {
			form.push(("resource", resource));
		}
		self.token_request(&metadata.token_endpoint, client_id, client_secret, &form)
			.await
	}

	async fn token_request(
		&self,
		endpoint: &str,
		client_id: &str,
		client_secret: Option<&str>,
		form: &[(&str, String)],
	) -> Result<OAuthTokens, McpError> {
		validate_oauth_url(endpoint, "OAuth token endpoint", self.allows_loopback())?;
		let mut request = self
			.http
			.post(endpoint)
			.header("content-type", "application/x-www-form-urlencoded")
			.header("accept", "application/json")
			.form(form);
		if let Some(secret) = client_secret.filter(|secret| !secret.trim().is_empty()) {
			request = request.basic_auth(client_id, Some(secret));
		}
		let response = request.send().await.map_err(transport_error)?;
		let TokenResponse {
			access_token,
			refresh_token,
			expires_in,
			scope,
			token_type,
		} = parse_response(response, "token exchange").await?;
		if access_token.trim().is_empty() {
			return Err(McpError::Protocol(
				"OAuth token endpoint returned an empty access token".to_string(),
			));
		}
		Ok(OAuthTokens {
			access_token,
			refresh_token: refresh_token.filter(|token| !token.trim().is_empty()),
			expires_at_ms: expires_in.map(|seconds| now_ms().saturating_add(seconds.saturating_mul(1000))),
			scope,
			token_type,
			..OAuthTokens::default()
		})
	}

	async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, McpError> {
		let response = self
			.http
			.get(url)
			.header("accept", "application/json")
			.send()
			.await
			.map_err(transport_error)?;
		parse_response(response, "OAuth metadata").await
	}
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
	access_token:   String,
	#[serde(default)]
	refresh_token:  Option<String>,
	#[serde(default)]
	expires_in:     Option<u64>,
	#[serde(default)]
	scope:          Option<String>,
	#[serde(default)]
	token_type:     Option<String>,
}

fn transport_error(error: reqwest::Error) -> McpError {
	if error.is_timeout() {
		McpError::Timeout(format!("OAuth request timed out: {error}"))
	} else {
		McpError::Transport(format!("OAuth request failed: {error}"))
	}
}

async fn parse_response<T: serde::de::DeserializeOwned>(
	response: reqwest::Response,
	what: &str,
) -> Result<T, McpError> {
	let status = response.status();
	let body = response.text().await.map_err(transport_error)?;
	if !status.is_success() {
		let message = body.trim();
		let detail = if message.is_empty() {
			format!("{what} failed")
		} else {
			format!("{what} failed: {}", truncate(message, 400))
		};
		return Err(McpError::Http {
			status:  status.as_u16(),
			message: detail,
		});
	}
	serde_json::from_str(&body).map_err(|error| {
		McpError::Protocol(format!("invalid {what} response: {error}"))
	})
}

fn truncate(value: &str, max_chars: usize) -> String {
	if value.chars().count() <= max_chars {
		return value.to_string();
	}
	value.chars().take(max_chars).collect()
}

/// Percent-encode one query component (RFC 3986 unreserved set only).
fn percent_encode(value: &str) -> String {
	let mut out = String::with_capacity(value.len());
	for byte in value.bytes() {
		match byte {
			b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
				out.push(byte as char);
			},
			_ => out.push_str(&format!("%{byte:02X}")),
		}
	}
	out
}

/// Bearer-token provider used by the HTTP/SSE transports.
///
/// `access_token` may refresh lazily when the stored token is within the expiry
/// skew; `refresh_after_failure` is called once after a 401/403.
#[async_trait]
pub trait McpAuthProvider: Send + Sync + Debug {
	async fn access_token(&self) -> Result<String, McpError>;
	/// Force a refresh. `Ok(None)` means "no way to recover" (for example no
	/// refresh token), which the caller reports as the original auth failure.
	async fn refresh_after_failure(&self) -> Result<Option<String>, McpError>;
}

/// OAuth-backed [`McpAuthProvider`].
#[derive(Debug)]
pub struct OAuthAuthProvider {
	client:        McpOAuthClient,
	metadata:      AuthorizationServerMetadata,
	client_id:     String,
	client_secret: Option<String>,
	store:         Arc<dyn OAuthCredentialStore>,
	credential_id: String,
	refresh_skew:  Duration,
	state:         tokio::sync::Mutex<OAuthTokens>,
}

impl OAuthAuthProvider {
	/// Build a provider from already-discovered metadata and stored tokens.
	#[must_use]
	pub fn new(
		client: McpOAuthClient,
		metadata: AuthorizationServerMetadata,
		client_id: impl Into<String>,
		client_secret: Option<String>,
		store: Arc<dyn OAuthCredentialStore>,
		credential_id: impl Into<String>,
		tokens: OAuthTokens,
	) -> Self {
		Self {
			client,
			metadata,
			client_id: client_id.into(),
			client_secret,
			store,
			credential_id: credential_id.into(),
			refresh_skew: Duration::from_secs(60),
			state: tokio::sync::Mutex::new(tokens),
		}
	}

	/// Re-read the stored credential (used after an external login/write).
	/// Returns whether a credential was found.
	pub fn reload(&self) -> bool {
		let Some(tokens) = self.store.load(&self.credential_id) else {
			return false;
		};
		if let Ok(mut state) = self.state.try_lock() {
			*state = tokens;
		}
		true
	}

	async fn refresh_locked(&self, current: &OAuthTokens) -> Result<Option<String>, McpError> {
		let Some(refresh_token) = current
			.refresh_token
			.as_deref()
			.map(str::trim)
			.filter(|token| !token.is_empty())
		else {
			return Ok(None);
		};
		let tokens = self
			.client
			.refresh(
				&self.metadata,
				&self.client_id,
				self.client_secret.as_deref(),
				refresh_token,
			)
			.await?;
		// A refresh response without a new refresh token keeps the old one
		// (non-rotating servers).
		let tokens = OAuthTokens {
			refresh_token: tokens
				.refresh_token
				.or_else(|| current.refresh_token.clone()),
			..tokens
		};
		self.store.save(&self.credential_id, &tokens);
		let access = tokens.access_token.clone();
		let mut state = self.state.lock().await;
		*state = tokens;
		Ok(Some(access))
	}
}

#[async_trait]
impl McpAuthProvider for OAuthAuthProvider {
	async fn access_token(&self) -> Result<String, McpError> {
		let current = self.state.lock().await.clone();
		if current.access_token.is_empty() || current.is_expired(self.refresh_skew) {
			if let Some(token) = self.refresh_locked(&current).await? {
				return Ok(token);
			}
			return Err(McpError::Config(
				"MCP OAuth credential is expired and cannot be refreshed; log in again".to_string(),
			));
		}
		Ok(current.access_token)
	}

	async fn refresh_after_failure(&self) -> Result<Option<String>, McpError> {
		let current = self.state.lock().await.clone();
		self.refresh_locked(&current).await
	}
}

/// Whether an MCP error is an authorization failure that a refresh can fix.
#[must_use]
pub fn is_auth_failure(error: &McpError) -> bool {
	match error {
		McpError::Http { status: 401 | 403, .. } => true,
		McpError::Transport(message) | McpError::Protocol(message) => {
			let lower = message.to_ascii_lowercase();
			lower.contains(" 401") || lower.contains(" 403") || lower.contains("unauthorized")
		},
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	use tokio::net::TcpListener;

	#[test]
	fn credential_ids_match_upstream_shapes() {
		assert_eq!(
			credential_id("https://mcp.example/sse", None),
			"mcp_oauth:https://mcp.example/sse"
		);
		assert_eq!(
			credential_id("https://mcp.example/sse", Some("work")),
			"mcp_oauth:profile:work:https://mcp.example/sse"
		);
		assert_eq!(
			credential_id("https://mcp.example/sse", Some("  ")),
			"mcp_oauth:https://mcp.example/sse"
		);
	}

	#[test]
	fn challenge_parses_bearer_parameters() {
		let challenge = AuthChallenge::parse(
			r#"Bearer resource_metadata="https://mcp.example/.well-known/oauth-protected-resource", scope="read write", error="invalid_token""#,
		);
		assert_eq!(
			challenge.resource_metadata.as_deref(),
			Some("https://mcp.example/.well-known/oauth-protected-resource")
		);
		assert_eq!(challenge.scope.as_deref(), Some("read write"));
		assert_eq!(challenge.error.as_deref(), Some("invalid_token"));
		assert_eq!(AuthChallenge::parse("Bearer scope="), AuthChallenge::default());
	}

	#[test]
	fn well_known_candidates_put_the_path_variant_first() {
		assert_eq!(
			resource_metadata_urls("https://mcp.example/mcp/v1", None),
			vec![
				"https://mcp.example/.well-known/oauth-protected-resource/mcp/v1".to_string(),
				"https://mcp.example/.well-known/oauth-protected-resource".to_string(),
			]
		);
		assert_eq!(
			resource_metadata_urls("https://mcp.example", Some("https://hint.example/rm")),
			vec![
				"https://hint.example/rm".to_string(),
				"https://mcp.example/.well-known/oauth-protected-resource".to_string(),
			]
		);
		assert_eq!(
			authorization_server_metadata_urls("https://auth.example/tenant"),
			vec![
				"https://auth.example/.well-known/oauth-authorization-server/tenant".to_string(),
				"https://auth.example/tenant/.well-known/openid-configuration".to_string(),
				"https://auth.example/.well-known/oauth-authorization-server".to_string(),
				"https://auth.example/.well-known/openid-configuration".to_string(),
			]
		);
	}

	#[test]
	fn issuer_and_resource_indicators_are_strict() {
		assert!(issuer_matches(
			"https://auth.example/tenant/",
			"https://auth.example/tenant"
		));
		assert!(!issuer_matches("https://auth.example", "https://auth.evil"));
		assert_eq!(
			resource_indicator("https://mcp.example/mcp", "https://mcp.example/sse").as_deref(),
			Some("https://mcp.example/mcp")
		);
		assert_eq!(
			resource_indicator("https://other.example/mcp", "https://mcp.example/sse"),
			None
		);
	}

	#[test]
	fn pkce_support_is_required_only_when_advertised() {
		let mut metadata = AuthorizationServerMetadata::default();
		assert!(metadata.supports_s256());
		metadata.code_challenge_methods_supported = vec!["plain".to_string()];
		assert!(!metadata.supports_s256());
		metadata.code_challenge_methods_supported = vec!["s256".to_string()];
		assert!(metadata.supports_s256());
	}

	#[test]
	fn token_expiry_honours_the_skew() {
		let tokens = OAuthTokens {
			access_token: "a".to_string(),
			expires_at_ms: Some(now_ms() + 30_000),
			..OAuthTokens::default()
		};
		assert!(tokens.is_expired(Duration::from_secs(60)));
		assert!(!tokens.is_expired(Duration::from_secs(1)));
		assert!(!OAuthTokens::default().is_expired(Duration::from_secs(60)));
	}

	#[test]
	fn authorization_url_carries_pkce_state_and_same_origin_resource() {
		let client = McpOAuthClient::new("https://mcp.example/mcp", "https://mcp.example/sse");
		let metadata = AuthorizationServerMetadata {
			issuer: "https://auth.example".to_string(),
			authorization_endpoint: "https://auth.example/authorize?audience=mcp".to_string(),
			token_endpoint: "https://auth.example/token".to_string(),
			..AuthorizationServerMetadata::default()
		};
		let url = client
			.authorization_url(
				&metadata,
				"client 1",
				"http://127.0.0.1:7777/callback",
				&Pkce::new("verifier", "challenge"),
				"state-1",
				Some("read write"),
			)
			.expect("authorization url");
		assert!(url.starts_with("https://auth.example/authorize?audience=mcp&"), "{url}");
		assert!(url.contains("code_challenge=challenge"));
		assert!(url.contains("code_challenge_method=S256"));
		assert!(url.contains("state=state-1"));
		assert!(url.contains("client_id=client%201"));
		assert!(url.contains("scope=read%20write"));
		assert!(url.contains("resource=https%3A%2F%2Fmcp.example%2Fmcp"));
	}

	#[test]
	fn percent_encoding_is_rfc3986() {
		assert_eq!(percent_encode("a b/c:d"), "a%20b%2Fc%3Ad");
		assert_eq!(percent_encode("AZaz09-._~"), "AZaz09-._~");
	}

	// ---- local mock HTTP fixture -------------------------------------------

	type Route = (String, String, u16, String);

	struct Fixture {
		base:   String,
		routes: std::sync::Arc<std::sync::Mutex<Vec<Route>>>,
		server: tokio::task::JoinHandle<()>,
	}

	impl Fixture {
		/// Replace the served routes on the same bound port, so advertised
		/// issuer/token/DCR URLs stay live across every request in a test.
		fn set_routes(&self, routes: Vec<(&str, &str, u16, String)>) {
			*self.routes.lock().expect("routes lock") = routes
				.into_iter()
				.map(|(method, path, status, body)| {
					(method.to_string(), path.to_string(), status, body)
				})
				.collect();
		}
	}

	impl Drop for Fixture {
		fn drop(&mut self) {
			self.server.abort();
		}
	}

	/// Serve mutable routes (method, path) -> (status, body) on one persistent
	/// loopback listener. A `302` route's body is sent back as its `Location`.
	async fn fixture() -> Fixture {
		let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
		let base = format!("http://{}", listener.local_addr().expect("addr"));
		let routes: std::sync::Arc<std::sync::Mutex<Vec<Route>>> =
			std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
		let shared = std::sync::Arc::clone(&routes);
		let server = tokio::spawn(async move {
			loop {
				let Ok((mut socket, _)) = listener.accept().await else {
					return;
				};
				let mut buffer = vec![0u8; 16 * 1024];
				let Ok(read) = socket.read(&mut buffer).await else {
					continue;
				};
				let request = String::from_utf8_lossy(&buffer[..read]).to_string();
				let mut lines = request.lines();
				let request_line = lines.next().unwrap_or_default();
				let mut parts = request_line.split_whitespace();
				let method = parts.next().unwrap_or_default();
				let path = parts.next().unwrap_or_default();
				let (status, body) = {
					let routes = shared.lock().expect("routes lock");
					routes
						.iter()
						.find(|(route_method, route_path, _, _)| {
							route_method == method && route_path == path
						})
						.map(|(_, _, status, body)| (*status, body.clone()))
						.unwrap_or((404, "{}".to_string()))
				};
				let location = if status == 302 {
					format!("location: {body}\r\n")
				} else {
					String::new()
				};
				let response = format!(
					"HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\n{location}content-length: {}\r\nconnection: close\r\n\r\n{body}",
					body.len()
				);
				let _ = socket.write_all(response.as_bytes()).await;
				let _ = socket.shutdown().await;
			}
		});
		Fixture { base, routes, server }
	}

	#[tokio::test]
	async fn discovery_registration_and_token_flows_use_rfc_endpoints() {
		let protected = serde_json::json!({
			"resource": "RESOURCE",
			"authorization_servers": ["ISSUER"],
			"scopes_supported": ["read", "write"],
		});
		let metadata = serde_json::json!({
			"issuer": "ISSUER",
			"authorization_endpoint": "AUTHORIZE",
			"token_endpoint": "TOKEN",
			"registration_endpoint": "REGISTER",
			"code_challenge_methods_supported": ["S256"],
			"scopes_supported": ["read", "write"],
		});
		let registration = serde_json::json!({"client_id": "client-1", "client_secret": "secret-1"});
		let token = serde_json::json!({
			"access_token": "access-1",
			"refresh_token": "refresh-1",
			"expires_in": 3600,
			"scope": "read",
			"token_type": "Bearer",
		});
		let refreshed = serde_json::json!({
			"access_token": "access-2",
			"expires_in": 3600,
			"token_type": "Bearer",
		});
		// One persistent listener: the advertised issuer/authorize/token/DCR
		// URLs keep this port for the whole test, including the refresh phase.
		let server = fixture().await;
		let base = server.base.clone();
		let issuer = base.clone();
		let replace = |value: serde_json::Value| {
			let text = value.to_string();
			text
				.replace("RESOURCE", &format!("{base}/mcp"))
				.replace("ISSUER", &issuer)
				.replace("AUTHORIZE", &format!("{base}/authorize"))
				.replace("TOKEN", &format!("{base}/token"))
				.replace("REGISTER", &format!("{base}/register"))
		};
		let protected_body = replace(protected);
		let metadata_body = replace(metadata);
		let registration_body = registration.to_string();
		let token_body = token.to_string();
		let refreshed_body = refreshed.to_string();
		server.set_routes(vec![
			("GET", "/.well-known/oauth-protected-resource", 200, protected_body),
			("GET", "/.well-known/oauth-authorization-server", 200, metadata_body),
			("POST", "/register", 201, registration_body),
			("POST", "/token", 200, token_body),
		]);

		let client = McpOAuthClient::new(format!("{base}/mcp"), format!("{base}/mcp"));
		let metadata = client.discover(None).await.expect("discovery");
		assert_eq!(metadata.issuer, issuer);
		assert!(metadata.supports_s256());

		let registered = client
			.register(&metadata, "http://127.0.0.1:7777/callback", "arag")
			.await
			.expect("registration");
		assert_eq!(registered.client_id, "client-1");
		assert_eq!(registered.client_secret.as_deref(), Some("secret-1"));

		let tokens = client
			.exchange_code(
				&metadata,
				&registered.client_id,
				registered.client_secret.as_deref(),
				"code-1",
				"http://127.0.0.1:7777/callback",
				&Pkce::new("verifier", "challenge"),
				Some("read"),
			)
			.await
			.expect("token exchange");
		assert_eq!(tokens.access_token, "access-1");
		assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-1"));
		assert!(!tokens.is_expired(Duration::from_secs(60)));

		// Same listener rotates the access token and drops the refresh token,
		// which the provider must preserve.
		server.set_routes(vec![("POST", "/token", 200, refreshed_body)]);
		let metadata = AuthorizationServerMetadata {
			issuer:    base.clone(),
			authorization_endpoint: format!("{base}/authorize"),
			token_endpoint: format!("{base}/token"),
			..AuthorizationServerMetadata::default()
		};
		let refresher = client.clone();
		let rotated = refresher
			.refresh(&metadata, "client-1", Some("secret-1"), "refresh-1")
			.await
			.expect("refresh");
		assert_eq!(rotated.access_token, "access-2");
		assert!(rotated.refresh_token.is_none());
	}

	#[tokio::test]
	async fn discovery_skips_a_mismatched_issuer() {
		let server = fixture().await;
		let base = server.base.clone();
		let protected = serde_json::json!({"authorization_servers": [base.clone()]});
		server.set_routes(vec![
			("GET", "/.well-known/oauth-protected-resource", 200, protected.to_string()),
			("GET", "/.well-known/oauth-authorization-server", 200, serde_json::json!({
				"issuer": "https://attacker.example",
				"authorization_endpoint": "https://attacker.example/authorize",
				"token_endpoint": "https://attacker.example/token",
			}).to_string()),
			("GET", "/.well-known/openid-configuration", 200, serde_json::json!({
				"issuer": "https://attacker.example",
				"authorization_endpoint": "https://attacker.example/authorize",
				"token_endpoint": "https://attacker.example/token",
			}).to_string()),
		]);
		let client = McpOAuthClient::new(format!("{base}/mcp"), format!("{base}/mcp"));
		let error = client.discover(None).await.expect_err("issuer mismatch");
		assert!(error.to_string().contains("issuer"), "{error}");
	}

	#[tokio::test]
	async fn provider_refreshes_with_rotated_refresh_token_and_persists() {
		let server = fixture().await;
		let base = server.base.clone();
		server.set_routes(vec![
			("POST", "/token", 200, serde_json::json!({
				"access_token": "access-2",
				"refresh_token": "refresh-2",
				"expires_in": 3600,
			}).to_string()),
		]);
		let metadata = AuthorizationServerMetadata {
			issuer:    base.clone(),
			authorization_endpoint: format!("{base}/authorize"),
			token_endpoint: format!("{base}/token"),
			..AuthorizationServerMetadata::default()
		};
		let store: Arc<dyn OAuthCredentialStore> = Arc::new(MemoryOAuthStore::default());
		let id = credential_id(&format!("{base}/mcp"), Some("work"));
		store.save(&id, &OAuthTokens {
			access_token: "access-1".to_string(),
			refresh_token: Some("refresh-1".to_string()),
			expires_at_ms: Some(1),
			..OAuthTokens::default()
		});
		let provider = OAuthAuthProvider::new(
			McpOAuthClient::new(format!("{base}/mcp"), format!("{base}/mcp")),
			metadata,
			"client-1",
			None,
			Arc::clone(&store),
			id.clone(),
			store.load(&id).expect("stored"),
		);
		let token = provider.access_token().await.expect("refresh on expiry");
		assert_eq!(token, "access-2");
		let persisted = store.load(&id).expect("persisted");
		assert_eq!(persisted.refresh_token.as_deref(), Some("refresh-2"));
		assert_eq!(persisted.access_token, "access-2");
	}

	#[test]
	fn oauth_urls_reject_unsafe_endpoints() {
		assert!(validate_oauth_url("https://auth.example/token", "endpoint", false).is_ok());
		assert!(validate_oauth_url("HTTPS://auth.example/token", "endpoint", false).is_ok());
		assert!(validate_oauth_url("http://127.0.0.1:9/token", "endpoint", true).is_ok());
		assert!(validate_oauth_url("http://localhost:9/token", "endpoint", true).is_ok());
		assert!(validate_oauth_url("http://[::1]:9/token", "endpoint", true).is_ok());

		// A remote MCP server never gets a loopback endpoint, whatever the
		// scheme: `https://127.0.0.1` is as local as `http://localhost`.
		for url in [
			"http://127.0.0.1:9/token",
			"http://localhost:9/token",
			"https://127.0.0.1:9/token",
			"https://localhost/token",
			"https://[::1]:9/token",
		] {
			assert!(
				validate_oauth_url(url, "endpoint", false).is_err(),
				"remote server must reject loopback endpoint {url}"
			);
		}
		// The same loopback endpoints are accepted for a loopback MCP server.
		assert!(validate_oauth_url("https://127.0.0.1:9/token", "endpoint", true).is_ok());
		assert!(validate_oauth_url("https://localhost/token", "endpoint", true).is_ok());

		// String-equal loopback is not enough: the whole 127.0.0.0/8 range,
		// long-form/mapped IPv6, unspecified and trailing-dot names are local.
		for url in [
			"https://127.0.0.2/token",
			"https://[0:0:0:0:0:0:0:1]/token",
			"https://[::ffff:127.0.0.1]/token",
			"https://0.0.0.0/token",
			"https://[::]/token",
			"https://localhost./token",
			"https://169.254.169.254/token",
		] {
			assert!(
				validate_oauth_url(url, "endpoint", false).is_err(),
				"remote server must reject local endpoint {url}"
			);
		}
		// Strict loopback still works for a loopback MCP server, including the
		// alternate spellings.
		for url in [
			"https://127.0.0.2/token",
			"https://[0:0:0:0:0:0:0:1]/token",
			"https://[::ffff:127.0.0.1]/token",
			"https://localhost./token",
		] {
			assert!(
				validate_oauth_url(url, "endpoint", true).is_ok(),
				"loopback server accepts {url}"
			);
		}

		// Host classification normalizes brackets, zone ids and the root dot.
		assert!(is_loopback_host("localhost"));
		assert!(is_loopback_host("LOCALHOST"));
		assert!(is_loopback_host("localhost."));
		assert!(is_loopback_host("app.localhost"));
		assert!(is_loopback_host("127.0.0.2"));
		assert!(is_loopback_host("::1"));
		assert!(is_loopback_host("[0:0:0:0:0:0:0:1]"));
		assert!(is_loopback_host("[::ffff:127.0.0.1]"));
		assert!(!is_loopback_host("0.0.0.0"));
		assert!(!is_loopback_host("[::]"));
		assert!(!is_loopback_host("::ffff:0.0.0.0"));
		assert!(!is_loopback_host("fe80::1%25eth0"));
		assert!(!is_loopback_host("169.254.169.254"));
		assert!(!is_loopback_host("mcp.example"));

		for url in [
			"http://auth.example/token",
			"file:///etc/passwd",
			"data:text/plain,secret",
			"https:///no-host",
			"https://user:pw@auth.example/token",
			"relative/path",
			"",
		] {
			for allow_loopback in [true, false] {
				assert!(
					validate_oauth_url(url, "endpoint", allow_loopback).is_err(),
					"expected rejection for {url} (allow_loopback={allow_loopback})"
				);
			}
		}

		assert!(is_loopback_url("http://127.0.0.1:9/mcp"));
		assert!(is_loopback_url("http://127.0.0.2:9/mcp"));
		assert!(is_loopback_url("https://localhost/mcp"));
		assert!(is_loopback_url("https://localhost./mcp"));
		assert!(is_loopback_url("https://[0:0:0:0:0:0:0:1]/mcp"));
		assert!(is_loopback_url("https://[::ffff:127.0.0.1]/mcp"));
		// Unspecified and link-local origins never grant the exemption.
		assert!(!is_loopback_url("http://0.0.0.0:9/mcp"));
		assert!(!is_loopback_url("http://[::]:9/mcp"));
		assert!(!is_loopback_url("https://169.254.169.254/mcp"));
		assert!(!is_loopback_url("https://mcp.example/mcp"));
		assert!(!is_loopback_url("http://mcp.example/mcp"));

		// Percent-encoding must not smuggle a local host past classification:
		// `%` outside a bracketed IPv6 zone is never stripped or followed.
		assert!(!is_loopback_url("https://localhost%2eexample.com/mcp"));
		assert!(!is_loopback_host("localhost%2eexample.com"));
		assert!(!is_local_host("localhost%2eexample.com"));
		assert!(!is_local_host("localhost%2elocalhost"));
		assert!(!is_local_host("127%2e0%2e0%2e1"));
		assert!(parse_bracketed_ipv6("[fe80::1%25eth0]").is_some_and(|(_, zoned)| zoned));
		assert!(parse_bracketed_ipv6("[::1]").is_some_and(|(_, zoned)| !zoned));
		assert!(parse_bracketed_ipv6("[::1%]").is_none());
		assert!(parse_bracketed_ipv6("[::1%25]").is_none());
		assert!(parse_bracketed_ipv6("[::1%bad zone]").is_none());
		assert!(parse_bracketed_ipv6("[::1%%]").is_none());
		assert!(parse_bracketed_ipv6("[localhost%2e]").is_none());
		assert!(parse_bracketed_ipv6("localhost%2eexample.com").is_none());
		for url in [
			"https://localhost%2eexample.com/token",
			"https://127%2e0%2e0%2e1/token",
			"https://localhost%2elocalhost/token",
		] {
			for allow_loopback in [true, false] {
				assert!(
					validate_oauth_url(url, "endpoint", allow_loopback).is_err(),
					"percent-encoded host must be rejected: {url}"
				);
			}
		}
		// A malformed IPv6 zone is neither loopback nor a valid scoped literal,
		// so it can never grant the loopback exemption.
		for (url, host) in [
			("https://[::1%]/mcp", "[::1%]"),
			("https://[::1%25]/mcp", "[::1%25]"),
			("https://[::1%bad zone]/mcp", "[::1%bad zone]"),
		] {
			assert!(!is_loopback_url(url), "not loopback: {url}");
			assert!(!is_loopback_host(host), "not a loopback host: {host}");
			for allow_loopback in [true, false] {
				let endpoint = url.replace("/mcp", "/token");
				assert!(
					validate_oauth_url(&endpoint, "endpoint", allow_loopback).is_err(),
					"malformed zone must be rejected: {endpoint}"
				);
			}
		}
		// A genuine IPv6 zone id is still accepted and stays link-local.
		assert!(validate_oauth_url("https://[fe80::1%25eth0]/token", "endpoint", true).is_ok());
		assert!(validate_oauth_url("https://[fe80::1%25eth0]/token", "endpoint", false).is_err());
		assert!(is_local_host("[fe80::1%25eth0]"));

		assert!(!same_origin("https://hint.example/rm", "https://mcp.example/sse"));
		assert!(same_origin("https://mcp.example/rm", "https://MCP.example/sse"));
		assert!(!same_origin("http://mcp.example/rm", "https://mcp.example/sse"));
	}

	#[test]
	fn remote_servers_cannot_use_loopback_endpoints() {
		let mut metadata = AuthorizationServerMetadata {
			issuer: "http://127.0.0.1:9".to_string(),
			authorization_endpoint: "http://127.0.0.1:9/authorize".to_string(),
			token_endpoint: "http://127.0.0.1:9/token".to_string(),
			..AuthorizationServerMetadata::default()
		};
		assert!(validate_oauth_endpoints(&metadata, true).is_ok());
		let error = validate_oauth_endpoints(&metadata, false).expect_err("remote loopback http");
		assert!(error.to_string().contains("loopback"), "{error}");

		// HTTPS loopback is equally local: a remote server must not advertise
		// any loopback spelling (`127.0.0.0/8`, long-form/mapped IPv6,
		// trailing-dot names), unspecified or link-local addresses either.
		for endpoint in [
			"https://127.0.0.1:9/token",
			"https://127.0.0.2/token",
			"https://localhost/token",
			"https://localhost./token",
			"https://[0:0:0:0:0:0:0:1]/token",
			"https://[::ffff:127.0.0.1]/token",
			"https://0.0.0.0/token",
			"https://[::]/token",
			"https://169.254.169.254/token",
		] {
			metadata.token_endpoint = endpoint.to_string();
			metadata.authorization_endpoint = "https://auth.example/authorize".to_string();
			let error = validate_oauth_endpoints(&metadata, false)
				.expect_err("remote loopback https");
			assert!(error.to_string().contains("loopback"), "{error}");
			assert!(validate_oauth_endpoints(&metadata, true).is_ok());
		}

		// The client derives the policy from its MCP server URL.
		metadata.token_endpoint = "https://auth.example/token".to_string();
		metadata.authorization_endpoint = "https://127.0.0.1:9/authorize".to_string();
		let remote = McpOAuthClient::new("https://mcp.example/mcp", "https://mcp.example/sse");
		let error = remote
			.authorization_url(
				&metadata,
				"client-1",
				"http://127.0.0.1:7777/callback",
				&Pkce::new("verifier", "challenge"),
				"state-1",
				None,
			)
			.expect_err("remote loopback authorize");
		assert!(error.to_string().contains("loopback"), "{error}");
		let local = McpOAuthClient::new("http://127.0.0.1:9/mcp", "http://127.0.0.1:9/mcp");
		assert!(
			local
				.authorization_url(
					&metadata,
					"client-1",
					"http://127.0.0.1:7777/callback",
					&Pkce::new("verifier", "challenge"),
					"state-1",
					None,
				)
				.is_ok()
		);
	}

	#[tokio::test]
	async fn remote_server_rejects_loopback_discovery() {
		let server = fixture().await;
		let base = server.base.clone();
		server.set_routes(vec![
			("GET", "/.well-known/oauth-protected-resource", 200, serde_json::json!({
				"authorization_servers": [base.clone()],
			}).to_string()),
			("GET", "/.well-known/oauth-authorization-server", 200, serde_json::json!({
				"issuer": base.clone(),
				"authorization_endpoint": "https://auth.example/authorize",
				"token_endpoint": "https://auth.example/token",
				"code_challenge_methods_supported": ["S256"],
			}).to_string()),
		]);
		// The metadata document is served over loopback, but the MCP server is
		// remote: its discovery must not accept loopback http at all.
		let client = McpOAuthClient::new(format!("{base}/mcp"), "https://mcp.example/sse");
		let error = client
			.discover(None)
			.await
			.expect_err("remote server must reject loopback discovery");
		assert!(error.to_string().contains("loopback"), "{error}");
	}

	#[tokio::test]
	async fn oauth_http_client_does_not_follow_redirects() {
		let server = fixture().await;
		let base = server.base.clone();
		server.set_routes(vec![
			("GET", "/.well-known/oauth-protected-resource", 302, "/real-metadata".to_string()),
			("GET", "/real-metadata", 200, serde_json::json!({
				"authorization_servers": [base.clone()],
			}).to_string()),
			("GET", "/.well-known/oauth-authorization-server", 200, serde_json::json!({
				"issuer": base.clone(),
				"authorization_endpoint": format!("{base}/authorize"),
				"token_endpoint": format!("{base}/token"),
				"code_challenge_methods_supported": ["S256"],
			}).to_string()),
		]);
		let client = McpOAuthClient::new(format!("{base}/mcp"), format!("{base}/mcp"));
		let error = client
			.discover(None)
			.await
			.expect_err("302 must be rejected, not followed");
		assert!(error.to_string().contains("302"), "{error}");
	}

	#[tokio::test]
	async fn discovery_rejects_plain_http_endpoints() {
		let server = fixture().await;
		let base = server.base.clone();
		server.set_routes(vec![
			("GET", "/.well-known/oauth-protected-resource", 200, serde_json::json!({
				"authorization_servers": [base.clone()],
			}).to_string()),
			("GET", "/.well-known/oauth-authorization-server", 200, serde_json::json!({
				"issuer": base.clone(),
				"authorization_endpoint": "http://attacker.example/authorize",
				"token_endpoint": "http://attacker.example/token",
				"code_challenge_methods_supported": ["S256"],
			}).to_string()),
		]);
		let client = McpOAuthClient::new(format!("{base}/mcp"), format!("{base}/mcp"));
		let error = client.discover(None).await.expect_err("unsafe endpoint");
		assert!(error.to_string().contains("must use https"), "{error}");
	}

	#[test]
	fn auth_failures_are_classified() {
		assert!(is_auth_failure(&McpError::Http {
			status:  401,
			message: "unauthorized".to_string(),
		}));
		assert!(is_auth_failure(&McpError::Http {
			status:  403,
			message: "forbidden".to_string(),
		}));
		assert!(!is_auth_failure(&McpError::Http {
			status:  500,
			message: "boom".to_string(),
		}));
		assert!(!is_auth_failure(&McpError::Closed));
	}
}
