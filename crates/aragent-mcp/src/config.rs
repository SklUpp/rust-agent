//! MCP server configuration (`.mcp.json` / `[mcp]` equivalents),
//! secret-material rejection, and config-trust snapshots.
//!
//! Trust model: a server config is only usable after the user
//! reviews it. The review records a SHA-256 snapshot hash of the
//! canonical config; any later change (new URL, added tool-filter,
//! flipped `enabled`) changes the hash and the server is untrusted
//! again until re-approved. Tokens are never part of the config:
//! `token_env` names an environment variable, and values that look
//! like secrets anywhere in the config are rejected at parse time.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{budget::ToolBudget, naming::NamingError};

/// SHA-256 of `bytes` as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
	use sha2::{Digest, Sha256};
	let digest = Sha256::digest(bytes);
	let mut out = String::with_capacity(64);
	for byte in digest {
		out.push_str(&format!("{byte:02x}"));
	}
	out
}

/// Canonical JSON: object keys sorted recursively, no insignificant
/// whitespace. Two semantically equal configs hash identically
/// regardless of key order or formatting.
pub fn canonical_json(value: &Value) -> String {
	let mut out = String::new();
	write_canonical(value, &mut out);
	out
}

fn write_canonical(value: &Value, out: &mut String) {
	match value {
		Value::Null => out.push_str("null"),
		Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
		Value::Number(n) => out.push_str(&n.to_string()),
		Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
		Value::Array(items) => {
			out.push('[');
			for (i, item) in items.iter().enumerate() {
				if i > 0 {
					out.push(',');
				}
				write_canonical(item, out);
			}
			out.push(']');
		},
		Value::Object(map) => {
			let mut keys: Vec<&String> = map.keys().collect();
			keys.sort();
			out.push('{');
			for (i, key) in keys.iter().enumerate() {
				if i > 0 {
					out.push(',');
				}
				out.push_str(&serde_json::to_string(key).unwrap_or_default());
				out.push(':');
				write_canonical(&map[*key], out);
			}
			out.push('}');
		},
	}
}

/// Snapshot hash of a JSON value (canonical form).
pub fn snapshot_hash_from_value(value: &Value) -> String {
	sha256_hex(canonical_json(value).as_bytes())
}

/// Snapshot hash of a `.mcp.json` document. JSON documents are hashed
/// canonically (formatting-insensitive); non-JSON input falls back to
/// the raw bytes so a format switch still changes the hash.
pub fn snapshot_hash_from_bytes(bytes: &[u8]) -> String {
	match serde_json::from_slice::<Value>(bytes) {
		Ok(value) => snapshot_hash_from_value(&value),
		Err(_) => sha256_hex(bytes),
	}
}

/// Snapshot hash of a TOML document (parsed, then canonicalized).
pub fn snapshot_hash_from_toml(text: &str) -> Result<String, ConfigError> {
	let value: toml::Value = toml::from_str(text).map_err(|_| ConfigError::InvalidToml)?;
	let json = serde_json::to_value(value).map_err(|_| ConfigError::InvalidToml)?;
	Ok(snapshot_hash_from_value(&json))
}

/// Config parsing/validation failures. Messages never echo config
/// values (they may contain secrets in a hostile file).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
	#[error("invalid JSON config document")]
	InvalidJson,
	#[error("invalid TOML config document")]
	InvalidToml,
	#[error("config document has no servers object (expected 'mcpServers' map)")]
	MissingServers,
	#[error("invalid server entry for '{0}'")]
	InvalidServerEntry(String),
	#[error("secret material is not allowed in config (key '{0}'); use token_env or Keystore")]
	SecretMaterial(String),
	#[error("invalid server/tool name: {0}")]
	Naming(#[from] NamingError),
	#[error(
		"server config sets both 'url' (HTTP) and 'command' (stdio); exactly one transport is \
		 allowed"
	)]
	BothTransports,
	#[error("server config sets neither 'url' nor 'command'")]
	NoTransport,
	#[error("invalid token_env name (expected an env var name: [A-Za-z_][A-Za-z0-9_]*)")]
	InvalidTokenEnvName,
	#[error("invalid server URL: {0}")]
	InvalidUrl(String),
	#[error("server name is empty")]
	EmptyServerName,
	#[error(
		"invalid [mcp] global config value (expected max_schema_tokens: non-negative integer, \
		 allow_tools/deny_tools: string arrays, allow_local: bool)"
	)]
	InvalidGlobalConfig,
	#[error("server is disabled in config")]
	ServerDisabled,
	#[error("server URL must not embed credentials (userinfo); use token_env or Keystore")]
	UrlUserinfoRejected,
	#[error("invalid env entry (bad name or oversized value)")]
	InvalidEnvName,
	#[error("config trust registry required (or set skip_config_trust for dev)")]
	TrustRequired,
}

/// Bound + unicode-clean a config key/name before echoing it in an
/// error (keys are attacker-controlled in a hostile config file).
fn bounded_key(key: &str) -> String {
	let cleaned = crate::content::clean_external_text(key).text;
	cleaned.chars().take(64).collect()
}

fn default_enabled() -> bool {
	true
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum StdioEnvWire {
	Names(Vec<String>),
	Values(BTreeMap<String, String>),
}

fn deserialize_stdio_env<'de, D>(deserializer: D) -> Result<StdioEnv, D::Error>
where
	D: serde::Deserializer<'de>,
{
	match StdioEnvWire::deserialize(deserializer)? {
		StdioEnvWire::Names(inherit) => Ok(StdioEnv { inherit, values: BTreeMap::new() }),
		StdioEnvWire::Values(values) => Ok(StdioEnv { inherit: Vec::new(), values }),
	}
}

impl std::fmt::Debug for McpServerConfig {
	/// Redacting Debug: the URL is shown as scheme+host only (no
	/// userinfo, query, or path), header/env values are never
	/// printed — only their names/keys.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		let redacted_url = self.url.as_ref().map(|raw| match url::Url::parse(raw) {
			Ok(parsed) => {
				format!("{}://{}…", parsed.scheme(), parsed.host_str().unwrap_or("<no-host>"))
			},
			Err(_) => "<invalid-url>".to_owned(),
		});
		f.debug_struct("McpServerConfig")
			.field("name", &self.name)
			.field("url", &redacted_url)
			.field("command", &self.command)
			// Args are not printed: CLI arguments can carry secrets
			// (e.g. `--api-key=…`); only the count is logged.
			.field("args_count", &self.args.len())
			.field("env_inherit", &self.env.inherit)
			.field("env_value_keys", &self.env.values.keys().collect::<Vec<_>>())
			.field("header_names", &self.headers.keys().collect::<Vec<_>>())
			.field("token_env", &self.token_env)
			.field("enabled", &self.enabled)
			.finish()
	}
}

/// Stdio environment specification. Two config forms are accepted:
/// an array of host variable *names* to inherit
/// (`"env": ["LOG_LEVEL"]`, values read from the host environment at
/// spawn time) and the standard `.mcp.json` object form
/// (`"env": {"LOG_LEVEL": "debug"}`) whose literal values are passed
/// to the child. Inherit *names* are identifiers and allowed (handing
/// `GITHUB_TOKEN` by name is the sanctioned path); literal object
/// entries reject credential-named keys and value-scan for bearer/token
/// patterns. Client bearer tokens never belong here (use
/// `token_env`/Keystore).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StdioEnv {
	/// Host env var names to inherit into the stdio child.
	#[serde(default)]
	pub inherit: Vec<String>,
	/// Literal env values for the stdio child (object form).
	#[serde(default)]
	pub values:  BTreeMap<String, String>,
}

impl StdioEnv {
	/// Whether no env entries are configured.
	pub fn is_empty(&self) -> bool {
		self.inherit.is_empty() && self.values.is_empty()
	}
}

/// One configured MCP server. Serde field names are snake_case
/// (`token_env`, alias `tokenEnv`); `.mcp.json` documents use the
/// standard `{"mcpServers": { "<name>": { ... } }}` wrapper.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
	/// Server name (the map key in a config file; authoritative).
	#[serde(default)]
	pub name:      String,
	/// Streamable HTTP endpoint (mutually exclusive with `command`).
	#[serde(default)]
	pub url:       Option<String>,
	/// Stdio executable (mutually exclusive with `url`); only usable
	/// with the `stdio` feature.
	#[serde(default)]
	pub command:   Option<String>,
	/// Arguments for the stdio executable.
	#[serde(default)]
	pub args:      Vec<String>,
	/// Stdio child environment (inherit-names array form or literal
	/// object form; see [`StdioEnv`]).
	#[serde(default, deserialize_with = "deserialize_stdio_env")]
	pub env:       StdioEnv,
	/// Custom HTTP headers (Authorization/Cookie/etc. are rejected).
	#[serde(default)]
	pub headers:   BTreeMap<String, String>,
	/// Name of the environment variable holding the bearer token.
	#[serde(default, alias = "tokenEnv")]
	pub token_env: Option<String>,
	/// Whether the server may connect. Default true; trust approval
	/// is tracked separately (see [`ConfigTrust`]).
	#[serde(default = "default_enabled")]
	pub enabled:   bool,
}

impl McpServerConfig {
	/// Invariants that do not need a [`crate::UrlPolicy`]: name
	/// shape, exactly one transport, token_env name shape, and no
	/// secret-bearing headers. SSRF policy is applied at connect
	/// time against the live URL.
	pub fn validate(&self) -> Result<(), ConfigError> {
		if self.name.is_empty() {
			return Err(ConfigError::EmptyServerName);
		}
		crate::naming::validate_server_name(&self.name)?;
		match (&self.url, &self.command) {
			(Some(_), Some(_)) => return Err(ConfigError::BothTransports),
			(None, None) => return Err(ConfigError::NoTransport),
			_ => {},
		}
		if let Some(url) = &self.url {
			let parsed =
				url::Url::parse(url).map_err(|_| ConfigError::InvalidUrl("unparseable".to_owned()))?;
			if parsed.scheme() != "http" && parsed.scheme() != "https" {
				return Err(ConfigError::InvalidUrl("unsupported scheme".to_owned()));
			}
			if !parsed.username().is_empty() || parsed.password().is_some() {
				return Err(ConfigError::UrlUserinfoRejected);
			}
			if url_query_has_secret(&parsed) {
				return Err(ConfigError::SecretMaterial("url".to_owned()));
			}
		}
		if let Some(command) = &self.command {
			if command.trim().is_empty() {
				return Err(ConfigError::NoTransport);
			}
		}
		if let Some(var) = &self.token_env {
			if !is_valid_env_var_name(var) {
				return Err(ConfigError::InvalidTokenEnvName);
			}
		}
		for (header, value) in &self.headers {
			if is_secret_like_header(header) {
				return Err(ConfigError::SecretMaterial(bounded_key(header)));
			}
			if looks_like_secret_value(value) {
				return Err(ConfigError::SecretMaterial(bounded_key(header)));
			}
		}
		// Env variable *names* are identifiers (an inherit name like
		// GITHUB_TOKEN is how stdio servers get host credentials
		// without plaintext in config) — never name-scanned. Literal
		// values are value-scanned for bearer patterns (the raw
		// document scan does the same; this is belt-and-braces for
		// programmatically built configs).
		for name in &self.env.inherit {
			if !is_valid_env_var_name(name) {
				return Err(ConfigError::InvalidEnvName);
			}
		}
		for (name, value) in &self.env.values {
			if !is_valid_env_var_name(name) || value.len() > 4096 {
				return Err(ConfigError::InvalidEnvName);
			}
			if is_forbidden_key(name) {
				return Err(ConfigError::SecretMaterial(bounded_key(name)));
			}
			if looks_like_secret_value(value) {
				return Err(ConfigError::SecretMaterial(bounded_key(name)));
			}
		}
		// Args are scanned too (typed-level; raw scan is primary):
		// `--flag=value`, bare `--flag value` pairs, token shapes.
		if args_contain_secret(&self.args) {
			return Err(ConfigError::SecretMaterial("args".to_owned()));
		}
		Ok(())
	}

	/// Whether this entry uses the stdio transport.
	pub fn is_stdio(&self) -> bool {
		self.command.is_some()
	}
}

/// Global `[mcp]` settings shared by every server: the schema-token
/// budget, tool allow/deny lists, and the loopback opt-in. Defaults
/// are fail-closed: `max_schema_tokens: 0` means unlimited (matching
/// [`ToolBudget`]), the allow/deny lists are empty, and loopback
/// endpoints are denied (`allow_local: false`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpGlobalConfig {
	/// Maximum estimated tokens per tool schema. `0` means unlimited.
	#[serde(default)]
	pub max_schema_tokens: usize,
	/// Raw server tool names to expose. Empty means "all except deny".
	#[serde(default)]
	pub allow_tools:       Vec<String>,
	/// Raw server tool names never to expose or call.
	#[serde(default)]
	pub deny_tools:        Vec<String>,
	/// Opt in to loopback MCP endpoints (SSRF policy `allow_loopback`).
	#[serde(default)]
	pub allow_local:       bool,
}

impl McpGlobalConfig {
	/// Tool exposure budget derived from these global settings.
	pub fn to_tool_budget(&self) -> ToolBudget {
		ToolBudget {
			max_schema_tokens: self.max_schema_tokens,
			allow_tools:       self.allow_tools.clone(),
			deny_tools:        self.deny_tools.clone(),
		}
	}
}

/// A full TOML MCP configuration: the server map plus the global
/// `[mcp]` budget.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfigFile {
	/// Configured servers, keyed by name.
	pub servers: BTreeMap<String, McpServerConfig>,
	/// Global budget/trust-adjacent settings from `[mcp]`.
	pub budget:  McpGlobalConfig,
}

fn string_list(value: &Value) -> Result<Vec<String>, ConfigError> {
	let Value::Array(items) = value else {
		return Err(ConfigError::InvalidGlobalConfig);
	};
	let mut out = Vec::with_capacity(items.len());
	for item in items {
		let Some(text) = item.as_str() else {
			return Err(ConfigError::InvalidGlobalConfig);
		};
		out.push(text.to_owned());
	}
	Ok(out)
}

/// Extract the `[mcp]` globals. Absent table means defaults; a
/// present-but-wrong-typed value is an error (never echoed).
fn global_from_mcp_value(value: Option<&Value>) -> Result<McpGlobalConfig, ConfigError> {
	let Some(value) = value else {
		return Ok(McpGlobalConfig::default());
	};
	let Value::Object(map) = value else {
		return Err(ConfigError::InvalidGlobalConfig);
	};
	let mut global = McpGlobalConfig::default();
	if let Some(raw) = map.get("max_schema_tokens") {
		let raw = raw.as_u64().ok_or(ConfigError::InvalidGlobalConfig)?;
		global.max_schema_tokens =
			usize::try_from(raw).map_err(|_| ConfigError::InvalidGlobalConfig)?;
	}
	if let Some(raw) = map.get("allow_tools") {
		global.allow_tools = string_list(raw)?;
	}
	if let Some(raw) = map.get("deny_tools") {
		global.deny_tools = string_list(raw)?;
	}
	if let Some(raw) = map.get("allow_local") {
		global.allow_local = raw.as_bool().ok_or(ConfigError::InvalidGlobalConfig)?;
	}
	Ok(global)
}

fn is_valid_env_var_name(name: &str) -> bool {
	if name.is_empty() || name.len() > 128 {
		return false;
	}
	let mut chars = name.chars();
	match chars.next() {
		Some(first) if first.is_ascii_alphabetic() || first == '_' => {},
		_ => return false,
	}
	chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn normalized_key(key: &str) -> String {
	key.chars()
		.filter(|c| *c != '_' && *c != '-')
		.flat_map(char::to_lowercase)
		.collect()
}

/// Credential-bearing needles, matched against the separator-free,
/// lowercased key (`DB_PASSWORD` → `dbpassword`, `X-Auth-Token` →
/// `xauthtoken`). Any key *containing* one is rejected: passwords,
/// tokens and credential headers exist to carry secrets, and reqwest
/// forwards non-standard headers verbatim across redirects (its
/// stripping covers only Authorization/Cookie/etc.), so plaintext
/// config must never define them.
const SECRET_NEEDLES: &[&str] = &[
	"password",
	"passwd",
	"credential",
	"secret",
	"token",
	"apikey",
	"session",
	"cookie",
	"bearer",
	"privatekey",
];

fn is_forbidden_key(key: &str) -> bool {
	let normalized = normalized_key(key);
	// `*_tokens` count fields (`max_output_tokens`, `reserve_tokens`,
	// `keep_recent_tokens`) are numeric limits, not credentials; only
	// the `token` needle treats a trailing plural `tokens` as benign.
	let token_counter = normalized.ends_with("tokens");
	if SECRET_NEEDLES
		.iter()
		.any(|needle| (*needle != "token" || !token_counter) && normalized.contains(needle))
	{
		return true;
	}
	// `auth` as a substring covers authorization / x-auth-token /
	// oauth-client etc. (A hypothetical inert key merely containing
	// the letters, e.g. `author`, is collateral damage — acceptable
	// in a credential scan.)
	normalized.contains("auth")
}

/// Secret-like header names: same needle set as config keys.
/// Custom credential headers (`Token-Foo`, `Api-Key-Foo`,
/// `X-Password`, ...) are rejected — reqwest would forward them
/// verbatim on cross-origin redirects.
fn is_secret_like_header(name: &str) -> bool {
	is_forbidden_key(name)
}

/// Credential values in free-form string slots (args, header
/// values): bearer material, `key=value` credential assignments,
/// and well-known token shapes. Best-effort heuristic — it cannot
/// prove a plaintext value is *not* a secret. Ordinary values
/// (`--port`, `8080`, `debug`) pass.
fn looks_like_secret_value(text: &str) -> bool {
	let lower = text.to_ascii_lowercase();
	let trimmed = lower.trim();
	if trimmed.starts_with("bearer ") {
		return true;
	}
	if has_secret_assignment(trimmed) {
		return true;
	}
	// Well-known token prefixes (requires a body after the prefix so
	// innocuous words like `sk-learn` do not trip).
	for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "xoxb-", "xoxp-", "xoxa-"]
	{
		if trimmed.contains(prefix) {
			return true;
		}
	}
	// `sk-` and JWTs are checked per whitespace/delimiter token (and
	// per `key=value` half), never against the whole string: flags
	// like `--task-timeout-ms` or long paths cannot trip them.
	for token in trimmed
		.split(|c: char| {
			c.is_whitespace()
				|| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>')
		})
		.flat_map(|token| token.split('='))
		.filter(|token| !token.is_empty())
	{
		if let Some(body) = token.strip_prefix("sk-") {
			if body.len() >= 10
				&& body
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
			{
				return true;
			}
		}
		let segments: Vec<&str> = token.split('.').collect();
		if segments.len() == 3
			&& segments[0].starts_with("eyj")
			&& segments.iter().all(|s| {
				!s.is_empty()
					&& s
						.bytes()
						.all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
			}) {
			return true;
		}
	}
	false
}

/// Credential assignments in free-form values (`token=abc`, URL query
/// `?token=abc`, `--api-key=...`). Positional words and benign count
/// flags (`--max-token=4096`) are not secret assignments.
fn has_secret_assignment(text: &str) -> bool {
	for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | '?' | ',')) {
		let Some((key, value)) = raw.split_once('=') else {
			continue;
		};
		if value.is_empty() {
			continue;
		}
		let key = key
			.trim_matches(|c| c == '"' || c == '\'')
			.trim_start_matches('-')
			.to_ascii_lowercase();
		let exact = [
			"token",
			"api-key",
			"apikey",
			"api_key",
			"password",
			"passwd",
			"secret",
			"access-token",
			"access_token",
			"auth",
			"client-secret",
			"secret-key",
		]
		.contains(&key.as_str());
		let benign_count = ["max-token", "max_token", "num-token", "num_token"];
		let suffix = !benign_count.contains(&key.as_str())
			&& ["-token", "_token", "-secret", "_secret", "-password", "_password"]
				.iter()
				.any(|suffix| key.ends_with(suffix));
		if exact || suffix {
			return true;
		}
	}
	false
}

fn url_query_has_secret(parsed: &url::Url) -> bool {
	for (key, value) in parsed.query_pairs() {
		if is_forbidden_key(&key) || looks_like_secret_value(&value) {
			return true;
		}
	}
	false
}

fn url_string_has_secret_query(text: &str) -> bool {
	url::Url::parse(text).is_ok_and(|parsed| url_query_has_secret(&parsed))
}

/// Credential flag names (without dashes, lowercase): exact match
/// against the flag token. `--api-key-file`/`--token-file` and
/// other `-file`/`-path` variants are *not* credential flags.
const SECRET_FLAG_NAMES: &[&str] = &[
	"token",
	"api-key",
	"apikey",
	"password",
	"passwd",
	"secret",
	"auth",
	"access-token",
	"client-secret",
	"auth-token",
	"bearer",
	"bearer-token",
	"credential",
	"secret-key",
	"api_key",
	"access_token",
	"client_secret",
	"auth_token",
	"bearer_token",
	"secret_key",
];

/// Whether one argv element is a credential flag (`--token`,
/// `--api-key`, `-password`), in `flag=value` or bare form.
/// Case-insensitive. Non-secret flags (`--port`, `--api-key-file`)
/// return false.
fn is_secret_flag(arg: &str) -> bool {
	let trimmed = arg.trim();
	if !trimmed.starts_with('-') || trimmed.len() < 2 {
		return false;
	}
	let lowered = trimmed.trim_start_matches('-').to_ascii_lowercase();
	let name = lowered.split('=').next().unwrap_or("");
	SECRET_FLAG_NAMES.contains(&name)
}

/// Scan argv for credential material: `flag=value`, bare
/// `flag` followed by any value element, and value-pattern hits on
/// any element. A bare credential flag at end-of-argv is rejected
/// too (it would take a value at runtime).
fn args_contain_secret(args: &[String]) -> bool {
	args
		.iter()
		.any(|arg| looks_like_secret_value(arg) || is_secret_flag(arg))
}

/// Schema fields of [`McpServerConfig`] — never secret-rejected by
/// name (`token_env` names an env var; it is not material).
const SERVER_SCHEMA_KEYS: &[&str] =
	&["name", "url", "command", "args", "env", "headers", "token_env", "tokenenv", "enabled"];

fn is_schema_key(key: &str) -> bool {
	let normalized = normalized_key(key);
	SERVER_SCHEMA_KEYS.contains(&normalized.as_str())
}

/// Scan one server entry object with schema context:
///
/// - server-id map keys and `env` variable names are identifiers (an inherit
///   name like `GITHUB_TOKEN` is a name, not material);
/// - `headers` keys are credential-scanned (custom credential headers like
///   `Token-Foo` are rejected by name; values are value-scanned for bearer
///   material);
/// - `args` values are value-scanned for token-like patterns;
/// - any other (unknown) field key is credential-scanned by name, so `api_key =
///   "…"` / `password = "…"` cannot smuggle secrets through unrecognized
///   fields. Unknown non-secret fields are ignored by typed parsing
///   (forward-compatible).
fn scan_server_entry(entry: &Value) -> Result<(), ConfigError> {
	let Value::Object(map) = entry else {
		return Ok(());
	};
	for (key, child) in map {
		if is_schema_key(key) {
			match normalized_key(key).as_str() {
				"headers" => scan_headers(child)?,
				"args" => scan_args(child)?,
				"url" => {
					if let Value::String(text) = child {
						if url_string_has_secret_query(text) {
							return Err(ConfigError::SecretMaterial("url".to_owned()));
						}
					}
				},
				// env: inherit array names are identifiers; literal
				// object form rejects credential keys and token-like
				// values (bearer material belongs in token_env).
				"env" => scan_env_values(child)?,
				_ => {},
			}
			continue;
		}
		if is_forbidden_key(key) {
			return Err(ConfigError::SecretMaterial(bounded_key(key)));
		}
		// Unknown field: still scan nested maps for credential keys.
		scan_object(child)?;
	}
	Ok(())
}

fn scan_headers(value: &Value) -> Result<(), ConfigError> {
	let Value::Object(map) = value else {
		return Ok(());
	};
	for (name, val) in map {
		if is_secret_like_header(name) {
			return Err(ConfigError::SecretMaterial(bounded_key(name)));
		}
		if let Value::String(text) = val {
			if looks_like_secret_value(text) {
				return Err(ConfigError::SecretMaterial(bounded_key(name)));
			}
		}
	}
	Ok(())
}

fn scan_args(value: &Value) -> Result<(), ConfigError> {
	let Value::Array(items) = value else {
		return Ok(());
	};
	let strings: Vec<String> = items
		.iter()
		.filter_map(Value::as_str)
		.map(str::to_owned)
		.collect();
	if args_contain_secret(&strings) {
		return Err(ConfigError::SecretMaterial("args".to_owned()));
	}
	Ok(())
}

/// Env policy split: `env: [...]` inherit arrays are pure variable
/// names (any valid identifier, including `GITHUB_TOKEN`, is allowed);
/// `env: {...}` literal objects reject credential-named keys and
/// secret-looking values.
fn scan_env_values(value: &Value) -> Result<(), ConfigError> {
	let Value::Object(map) = value else {
		return Ok(());
	};
	for (name, val) in map {
		if is_forbidden_key(name) {
			return Err(ConfigError::SecretMaterial(bounded_key(name)));
		}
		if let Value::String(text) = val {
			if looks_like_secret_value(text) {
				return Err(ConfigError::SecretMaterial(bounded_key(name)));
			}
		}
	}
	Ok(())
}

/// Generic object scan for unknown/nested maps (outside server
/// entries): credential keys rejected; nested values recursed.
fn scan_object(value: &Value) -> Result<(), ConfigError> {
	match value {
		Value::Object(map) => {
			for (key, child) in map {
				if is_forbidden_key(key) {
					return Err(ConfigError::SecretMaterial(bounded_key(key)));
				}
				scan_object(child)?;
			}
		},
		Value::Array(items) => {
			for item in items {
				scan_object(item)?;
			}
		},
		_ => {},
	}
	Ok(())
}

/// Whether `value` looks like a server map (name → entry objects).
/// Used to disambiguate a root `servers`/`mcpServers` key between
/// "container of servers" and "a server literally named servers".
fn looks_like_server_map(value: &Value) -> bool {
	let Value::Object(map) = value else {
		return false;
	};
	map.values().all(|entry| entry.is_object())
}

/// Whether a table looks like a server entry (string `url` or
/// `command`) rather than a container of servers.
fn looks_like_server_entry(value: &Value) -> bool {
	let Value::Object(map) = value else {
		return false;
	};
	map.get("url").is_some_and(Value::is_string) || map.get("command").is_some_and(Value::is_string)
}

/// Whether a global `[mcp]` table shape is present (as opposed to a
/// bare server literally named `mcp`).
fn looks_like_global_mcp(value: &Value) -> bool {
	let Value::Object(map) = value else {
		return false;
	};
	map.keys().any(|key| {
		matches!(
			normalized_key(key).as_str(),
			"maxschematokens" | "allowtools" | "denytools" | "allowlocal" | "servers"
		)
	})
}

/// Scan a server-name → entry map with per-entry schema context.
fn scan_server_map(value: &Value) -> Result<(), ConfigError> {
	let Value::Object(map) = value else {
		return Ok(());
	};
	for (_id, entry) in map {
		scan_server_entry(entry)?;
	}
	Ok(())
}

/// Scan the `[mcp]` global budget table: schema fields
/// (`max_schema_tokens`, `allow_tools`, `deny_tools`, `allow_local`)
/// pass; a nested `servers` map (TOML `[mcp.servers.<id>]` form) is
/// scanned as a server map; any other key is credential-scanned
/// (so `token = "…"` there is rejected).
fn scan_global_mcp(value: &Value) -> Result<(), ConfigError> {
	let Value::Object(map) = value else {
		return Ok(());
	};
	for (key, child) in map {
		match normalized_key(key).as_str() {
			"maxschematokens" | "allowtools" | "denytools" | "allowlocal" => {},
			"servers" => scan_server_map(child)?,
			_ => {
				if is_forbidden_key(key) {
					return Err(ConfigError::SecretMaterial(bounded_key(key)));
				}
				scan_object(child)?;
			},
		}
	}
	Ok(())
}

/// Reject secret material in a parse document. Schema-aware (see
/// [`scan_server_entry`]): runs before typed deserialization so
/// unknown fields cannot smuggle credentials, while schema field
/// names (`token_env`, …), server ids, and env variable *names*
/// are identifiers, not material.
///
/// Container recognition mirrors the parsers: JSON `mcpServers`,
/// TOML `mcp_servers` / `mcp.servers` / `servers`, plus bare root
/// name maps. A root key literally named `servers`/`mcpServers`
/// that is itself a server entry (has `url`/`command`) is scanned
/// as a bare server *and* as a container (both interpretations),
/// so neither shape can hide credentials.
fn reject_secret_material(value: &Value, standalone_json: bool) -> Result<(), ConfigError> {
	let Value::Object(root) = value else {
		return Ok(());
	};
	let mcp_value = root.get("mcp");
	let mcp_entry = mcp_value.is_some_and(looks_like_server_entry);
	let mcp_global = mcp_value.is_some_and(looks_like_global_mcp);
	// TOML global table, unless `mcp` is clearly a bare server entry.
	if let Some(global) = mcp_value {
		if mcp_entry && !mcp_global {
			scan_server_entry(global)?;
		} else {
			scan_global_mcp(global)?;
			if mcp_entry {
				scan_server_entry(global)?;
			}
		}
	}
	// Explicit containers.
	for container_key in ["mcpServers", "mcp_servers", "servers"] {
		if let Some(container) = root.get(container_key) {
			if looks_like_server_entry(container) {
				scan_server_entry(container)?;
			}
			if looks_like_server_map(container) {
				scan_server_map(container)?;
			}
		}
	}
	// Bare root server map: every entry that looks like a server gets
	// entry scanning; handled container/global keys are excluded, except
	// a bare server literally named `mcp` (already scanned above).
	for (id, entry) in root {
		if id == "mcp" && !(mcp_entry && !mcp_global) {
			continue;
		}
		if matches!(id.as_str(), "mcpServers" | "mcp_servers" | "servers") {
			continue;
		}
		if looks_like_server_entry(entry) {
			scan_server_entry(entry)?;
			continue;
		}
		// Standalone `.mcp.json` documents are MCP-only: reject
		// top-level credential keys there. Full `config.toml` files
		// carry unrelated sections (`[permissions]`, model token
		// counters, ...) that must not be name-scanned.
		if standalone_json {
			if is_forbidden_key(id) {
				return Err(ConfigError::SecretMaterial(bounded_key(id)));
			}
			scan_object(entry)?;
		}
	}
	Ok(())
}

fn parse_server_entries(value: Value) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
	let Value::Object(map) = value else {
		return Err(ConfigError::MissingServers);
	};
	let mut out = BTreeMap::new();
	for (name, entry) in map {
		let mut config: McpServerConfig = serde_json::from_value(entry)
			.map_err(|_| ConfigError::InvalidServerEntry(bounded_key(&name)))?;
		config.name = name.clone();
		config.validate()?;
		out.insert(name, config);
	}
	Ok(out)
}

fn servers_from_value(value: Value) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
	// Unwrap the standard container only when `mcpServers` is not
	// itself a server entry (a bare server literally named
	// `mcpServers` has `url`/`command` directly under that key).
	let servers = match value.get("mcpServers") {
		Some(servers) if !looks_like_server_entry(servers) => servers.clone(),
		_ => value,
	};
	parse_server_entries(servers)
}

/// Parse a `.mcp.json` document (`{"mcpServers": {...}}`, or a bare
/// name→entry map).
pub fn parse_mcp_json(bytes: &[u8]) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
	let value: Value = serde_json::from_slice(bytes).map_err(|_| ConfigError::InvalidJson)?;
	reject_secret_material(&value, true)?;
	servers_from_value(value)
}

/// Parse a full TOML MCP document: servers plus the global `[mcp]`
/// budget (`max_schema_tokens`, `allow_tools`, `deny_tools`,
/// `allow_local`).
///
/// Server tables may live under any of `[mcp_servers.<id>]`,
/// `[mcp.servers.<id>]`, `[servers.<id>]`, or as a bare name map at
/// the document root (checked in that order). In a global-config
/// style document that also carries a `[mcp]` table, only root
/// tables carrying a `url`/`command` key count as bare servers, so
/// unrelated application sections are ignored. Secret-bearing keys
/// (`token`, `api_key`, `authorization`, ...) are rejected in the MCP
/// sections (and in standalone `.mcp.json` documents); non-MCP
/// application sections in `config.toml` are never name-scanned, so
/// count fields like `max_output_tokens` remain valid. Unknown
/// non-secret MCP keys are ignored.
pub fn parse_mcp_toml_full(text: &str) -> Result<McpConfigFile, ConfigError> {
	let value: toml::Value = toml::from_str(text).map_err(|_| ConfigError::InvalidToml)?;
	let json = serde_json::to_value(value).map_err(|_| ConfigError::InvalidToml)?;
	reject_secret_material(&json, false)?;
	let mcp_value = json.get("mcp");
	let mcp_entry = mcp_value.is_some_and(looks_like_server_entry);
	let mcp_global = mcp_value.is_some_and(looks_like_global_mcp);
	let budget = if mcp_entry && !mcp_global {
		McpGlobalConfig::default()
	} else {
		global_from_mcp_value(mcp_value)?
	};
	let container = json
		.get("mcp_servers")
		.cloned()
		.or_else(|| {
			json
				.get("mcp")
				.filter(|_| !mcp_entry || mcp_global)
				.and_then(|mcp| mcp.get("servers"))
				.cloned()
		})
		.or_else(|| json.get("servers").cloned());
	let servers = match container {
		Some(container) => parse_server_entries(container)?,
		None => {
			let Value::Object(root) = &json else {
				return Err(ConfigError::InvalidToml);
			};
			let candidates: serde_json::Map<String, Value> = root
				.iter()
				.filter(|(key, entry)| match key.as_str() {
					// A bare `[mcp]` server table is included when it is
					// not a global `[mcp]` settings table.
					"mcp" => mcp_entry && !mcp_global,
					"mcp_servers" | "servers" => false,
					_ => looks_like_server_entry(entry),
				})
				.map(|(key, entry)| (key.clone(), entry.clone()))
				.collect();
			parse_server_entries(Value::Object(candidates))?
		},
	};
	Ok(McpConfigFile { servers, budget })
}

/// Parse the TOML equivalent: `[mcp_servers.<name>]`,
/// `[mcp.servers.<name>]`, `[servers.<name>]` tables, or a direct
/// name map; only the server map is returned. Use
/// [`parse_mcp_toml_full`] for the `[mcp]` global budget as well.
pub fn parse_mcp_toml(text: &str) -> Result<BTreeMap<String, McpServerConfig>, ConfigError> {
	Ok(parse_mcp_toml_full(text)?.servers)
}

/// Per-server snapshot hash over the typed config.
pub fn server_snapshot_hash(config: &McpServerConfig) -> String {
	// McpServerConfig only holds plain data, so serialization
	// cannot fail in practice; fall back to the name-keyed hash of
	// the empty object rather than panicking.
	let value = serde_json::to_value(config).unwrap_or(Value::Null);
	snapshot_hash_from_value(&value)
}

/// Snapshot hash covering both one server and the global `[mcp]`
/// budget/policy. Editing allow/deny lists or the schema budget must
/// invalidate every approval instead of silently changing exposure.
pub fn server_snapshot_hash_with_global(
	config: &McpServerConfig,
	global: &McpGlobalConfig,
) -> String {
	let value = serde_json::json!({
		"server": serde_json::to_value(config).unwrap_or(Value::Null),
		"global": serde_json::to_value(global).unwrap_or(Value::Null),
	});
	snapshot_hash_from_value(&value)
}

/// Verdict of comparing a live config hash against the trusted one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustVerdict {
	/// No snapshot recorded for this server yet.
	Unknown,
	/// Hash matches the approved snapshot.
	Trusted,
	/// Hash differs from the approved snapshot.
	Changed {
		/// Approved snapshot hash.
		expected: String,
		/// Current config hash.
		actual:   String,
	},
}

/// Registry of approved config snapshots, keyed by server name.
/// Serializable so the host can persist it (e.g. beside the engine
/// config) and re-verify on every launch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigTrust {
	entries: BTreeMap<String, String>,
}

impl ConfigTrust {
	/// Empty registry (nothing trusted yet).
	pub fn new() -> Self {
		Self::default()
	}

	/// Compare `current_hash` for `server` against the registry.
	pub fn verdict(&self, server: &str, current_hash: &str) -> TrustVerdict {
		match self.entries.get(server) {
			None => TrustVerdict::Unknown,
			Some(expected) if expected == current_hash => TrustVerdict::Trusted,
			Some(expected) => {
				TrustVerdict::Changed { expected: expected.clone(), actual: current_hash.to_owned() }
			},
		}
	}

	/// Record (approve) a snapshot hash for `server`.
	pub fn record(&mut self, server: &str, hash: &str) {
		self.entries.insert(server.to_owned(), hash.to_owned());
	}

	/// Forget the snapshot for `server` (re-trust required).
	pub fn revoke(&mut self, server: &str) {
		self.entries.remove(server);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn canonical_json_sorts_keys_recursively() {
		let a: Value =
			serde_json::from_str(r#"{"b": {"d": 1, "c": 2}, "a": [3, {"z": 0, "y": 9}]}"#).unwrap();
		let b: Value =
			serde_json::from_str(r#"{"a": [3, {"y": 9, "z": 0}], "b": {"c": 2, "d": 1}}"#).unwrap();
		assert_eq!(canonical_json(&a), canonical_json(&b));
		assert_eq!(snapshot_hash_from_value(&a), snapshot_hash_from_value(&b));
	}

	#[test]
	fn snapshot_ignores_formatting_but_detects_changes() {
		let compact = br#"{"mcpServers":{"s":{"url":"https://x.example/mcp"}}}"#;
		let pretty = b"{\n  \"mcpServers\" : { \"s\" : { \"url\" : \"https://x.example/mcp\" } }\n}";
		assert_eq!(snapshot_hash_from_bytes(compact), snapshot_hash_from_bytes(pretty));
		let changed = br#"{"mcpServers":{"s":{"url":"https://y.example/mcp"}}}"#;
		assert_ne!(snapshot_hash_from_bytes(compact), snapshot_hash_from_bytes(changed));
	}

	#[test]
	fn parses_mcp_json_and_rejects_secrets() {
		let doc = br#"{"mcpServers":{"fs":{"url":"https://fs.example/mcp","token_env":"FS_TOKEN"}}}"#;
		let servers = parse_mcp_json(doc).unwrap();
		let fs = &servers["fs"];
		assert_eq!(fs.name, "fs");
		assert_eq!(fs.token_env.as_deref(), Some("FS_TOKEN"));
		assert!(fs.enabled);

		// Plaintext token in config: rejected before typed parsing.
		let leaky = br#"{"mcpServers":{"fs":{"url":"https://fs.example/mcp","token":"abc"}}}"#;
		assert!(matches!(parse_mcp_json(leaky), Err(ConfigError::SecretMaterial(_))));
		let auth_header =
            br#"{"mcpServers":{"fs":{"url":"https://fs.example/mcp","headers":{"Authorization":"Bearer x"}}}}"#;
		assert!(matches!(parse_mcp_json(auth_header), Err(ConfigError::SecretMaterial(_))));
		// Literal env object entries reject credential-named keys and
		// bearer-looking values (inherit arrays are names only).
		let env_bearer = br#"{"mcpServers":{"s":{"command":"srv","env":{"API_KEY":"Bearer abc"}}}}"#;
		assert!(matches!(parse_mcp_json(env_bearer), Err(ConfigError::SecretMaterial(_))));
	}

	#[test]
	fn parses_toml_equivalent() {
		let text = "[mcp.servers.fs]\nurl = \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		let servers = parse_mcp_toml(text).unwrap();
		assert_eq!(servers["fs"].url.as_deref(), Some("https://fs.example/mcp"));
		assert_eq!(snapshot_hash_from_toml(text).unwrap().len(), 64);
	}

	#[test]
	fn validates_transport_exclusivity_and_names() {
		let mut config = McpServerConfig {
			name:      "srv".to_owned(),
			url:       Some("https://x.example/mcp".to_owned()),
			command:   Some("srv-bin".to_owned()),
			args:      Vec::new(),
			env:       StdioEnv::default(),
			headers:   BTreeMap::new(),
			token_env: None,
			enabled:   true,
		};
		assert_eq!(config.validate(), Err(ConfigError::BothTransports));
		config.command = None;
		config.token_env = Some("9BAD".to_owned());
		assert_eq!(config.validate(), Err(ConfigError::InvalidTokenEnvName));
		config.token_env = None;
		config.name = "bad name".to_owned();
		assert!(matches!(config.validate(), Err(ConfigError::Naming(_))));
	}

	#[test]
	fn env_object_form_and_array_form_both_parse() {
		let object_form = br#"{"mcpServers":{"s":{"command":"srv","env":{"LOG_LEVEL":"debug"}}}}"#;
		let servers = parse_mcp_json(object_form).unwrap();
		assert_eq!(servers["s"].env.values["LOG_LEVEL"], "debug");
		assert!(servers["s"].env.inherit.is_empty());
		let array_form = br#"{"mcpServers":{"s":{"command":"srv","env":["LOG_LEVEL"]}}}"#;
		let servers = parse_mcp_json(array_form).unwrap();
		assert_eq!(servers["s"].env.inherit, ["LOG_LEVEL"]);
		// Invalid env names are rejected at validate time.
		let bad_name = br#"{"mcpServers":{"s":{"command":"srv","env":{"9BAD":"x"}}}}"#;
		assert_eq!(parse_mcp_json(bad_name), Err(ConfigError::InvalidEnvName));
		// Secret-named variables are identifiers: inherit by name is
		// the sanctioned way to hand stdio servers host credentials.
		let token_inherit = br#"{"mcpServers":{"s":{"command":"srv","env":["GITHUB_TOKEN"]}}}"#;
		assert!(parse_mcp_json(token_inherit).is_ok());
	}

	#[test]
	fn rejects_userinfo_and_secret_like_headers() {
		let userinfo = br#"{"mcpServers":{"s":{"url":"https://user:pass@x.example/mcp"}}}"#;
		assert_eq!(parse_mcp_json(userinfo), Err(ConfigError::UrlUserinfoRejected));
		for header in [
			"Proxy-Authorization",
			"X-Auth-Token",
			"X-Custom-Session",
			"Bearer",
			"X-Password",
			"Token-Foo",
			"Api-Key-Foo",
			"Cookie",
			"X-Credential-Id",
			"My-Secret",
		] {
			let doc = format!(
				r#"{{"mcpServers":{{"s":{{"url":"https://x.example/mcp","headers":{{"{header}":"v"}}}}}}}}"#
			);
			assert!(
				matches!(parse_mcp_json(doc.as_bytes()), Err(ConfigError::SecretMaterial(_))),
				"{header}"
			);
		}
		// Debug never leaks URL credentials or header values.
		let config: McpServerConfig = serde_json::from_value(serde_json::json!({
			"name": "s",
			"url": "https://user:pass@x.example/mcp?token=abc",
			"headers": {"X-Trace": "v"},
		}))
		.unwrap();
		let debug = format!("{config:?}");
		assert!(!debug.contains("pass"), "{debug}");
		assert!(!debug.contains("token=abc"), "{debug}");
		assert!(!debug.contains("\"v\""), "{debug}");
	}

	#[test]
	fn parses_full_toml_mcp_servers_with_budget() {
		let text = "[mcp]\nmax_schema_tokens = 4096\nallow_tools = [\"read\"]\ndeny_tools = \
		           [\"write\"]\nallow_local = true\n\n[mcp_servers.fs]\nurl = \
		           \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n\n[mcp_servers.local]\n\
		           command = \"srv-bin\"\nargs = [\"--stdio\"]\n";
		let full = parse_mcp_toml_full(text).unwrap();
		assert_eq!(full.servers.len(), 2);
		assert_eq!(full.servers["fs"].url.as_deref(), Some("https://fs.example/mcp"));
		assert!(full.servers["local"].is_stdio());
		assert_eq!(full.budget.max_schema_tokens, 4096);
		assert_eq!(full.budget.allow_tools, ["read"]);
		assert_eq!(full.budget.deny_tools, ["write"]);
		assert!(full.budget.allow_local);
		let budget = full.budget.to_tool_budget();
		assert_eq!(budget.max_schema_tokens, 4096);
		assert_eq!(budget.allow_tools, ["read"]);
		assert_eq!(budget.deny_tools, ["write"]);
		// Legacy entry point sees the same servers.
		assert_eq!(parse_mcp_toml(text).unwrap(), full.servers);
	}

	#[test]
	fn parses_full_toml_mcp_servers_container_servers_and_bare() {
		let nested =
			"[mcp]\nallow_local = true\n\n[mcp.servers.fs]\nurl = \"https://fs.example/mcp\"\n";
		let full = parse_mcp_toml_full(nested).unwrap();
		assert_eq!(full.servers["fs"].url.as_deref(), Some("https://fs.example/mcp"));
		assert!(full.budget.allow_local);

		let servers = "[servers.fs]\nurl = \"https://fs.example/mcp\"\n";
		let full = parse_mcp_toml_full(servers).unwrap();
		assert_eq!(full.servers["fs"].url.as_deref(), Some("https://fs.example/mcp"));

		// Bare map next to a global-config [mcp] table: unrelated app
		// sections are ignored instead of parsed as servers.
		let bare = "[model]\nname = \"demo\"\n\n[mcp]\nmax_schema_tokens = 128\n\n[fs]\nurl = \
		            \"https://fs.example/mcp\"\n";
		let full = parse_mcp_toml_full(bare).unwrap();
		assert_eq!(full.servers.len(), 1);
		assert_eq!(full.servers["fs"].url.as_deref(), Some("https://fs.example/mcp"));
		assert_eq!(full.budget.max_schema_tokens, 128);

		// Pure bare map (no containers at all) still parses.
		let bare_only = "[fs]\nurl = \"https://fs.example/mcp\"\n";
		assert_eq!(parse_mcp_toml(bare_only).unwrap().len(), 1);
	}

	#[test]
	fn full_toml_budget_defaults_and_type_errors() {
		let full =
			parse_mcp_toml_full("[mcp_servers.fs]\nurl = \"https://x.example/mcp\"\n").unwrap();
		assert_eq!(full.budget, McpGlobalConfig::default());
		assert_eq!(full.budget.max_schema_tokens, 0);
		assert!(full.budget.allow_tools.is_empty());
		assert!(full.budget.deny_tools.is_empty());
		assert!(!full.budget.allow_local);

		for bad in [
			"[mcp]\nmax_schema_tokens = \"big\"\n",
			"[mcp]\nmax_schema_tokens = -1\n",
			"[mcp]\nallow_tools = [\"ok\", 3]\n",
			"[mcp]\ndeny_tools = \"read\"\n",
			"[mcp]\nallow_local = \"yes\"\n",
		] {
			assert_eq!(parse_mcp_toml_full(bad), Err(ConfigError::InvalidGlobalConfig), "{bad}");
		}
	}

	#[test]
	fn full_toml_rejects_secret_material_everywhere() {
		for leaky in [
			"[mcp]\ntoken = \"leak-me-not\"\n\n[mcp_servers.fs]\nurl = \"https://x.example/mcp\"\n",
			"[mcp]\napi_key = \"leak-me-not\"\n",
			"[mcp_servers.fs]\nurl = \"https://x.example/mcp\"\napi_key = \"leak-me-not\"\n",
			"[mcp_servers.fs]\nurl = \"https://x.example/mcp\"\ntoken_env = \
			 \"FS_TOKEN\"\n[mcp_servers.fs.headers]\nauthorization = \"Bearer x\"\n",
		] {
			let error = parse_mcp_toml_full(leaky).unwrap_err();
			assert!(
				matches!(error, ConfigError::SecretMaterial(_)),
				"expected secret rejection, got {error:?}"
			);
			assert!(
				!error.to_string().contains("leak-me-not"),
				"error must not echo secret values: {error}"
			);
		}
	}

	#[test]
	fn toml_containers_scan_entries_not_identifiers() {
		// [mcp_servers.*] and [mcp.servers.*] shapes: token_env and
		// env identifiers pass; credential headers still rejected.
		let text = "[mcp_servers.fs]\nurl = \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		assert!(parse_mcp_toml_full(text).is_ok());
		let nested = "[mcp.servers.fs]\nurl = \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		assert!(parse_mcp_toml_full(nested).is_ok());
		let envs = "[mcp_servers.s]\ncommand = \"srv\"\nenv = [\"GITHUB_TOKEN\"]\n";
		let parsed = parse_mcp_toml_full(envs).unwrap();
		assert_eq!(parsed.servers["s"].env.inherit, ["GITHUB_TOKEN"]);
		let auth_id = "[mcp_servers.auth]\nurl = \"https://x.example/mcp\"\n";
		assert!(parse_mcp_toml_full(auth_id).is_ok());
		let session_id = "[mcp_servers.session-store]\nurl = \"https://x.example/mcp\"\n";
		assert!(parse_mcp_toml_full(session_id).is_ok());
		let bad_header = "[mcp_servers.fs]\nurl = \"https://x.example/mcp\"\n[mcp_servers.fs.headers]\nAuthorization = \"Bearer x\"\n";
		assert!(matches!(parse_mcp_toml_full(bad_header), Err(ConfigError::SecretMaterial(_))));
		// Global [mcp] schema fields parse alongside servers.
		let global = "[mcp]\nmax_schema_tokens = 128\nallow_tools = [\"read\"]\n\n[mcp_servers.fs]\nurl = \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		let full = parse_mcp_toml_full(global).unwrap();
		assert_eq!(full.budget.max_schema_tokens, 128);
		assert_eq!(full.budget.allow_tools, ["read"]);
	}

	#[test]
	fn server_id_named_like_container_scanned_both_ways() {
		// A bare server literally named "servers": its entry must be
		// scanned as an entry (unknown credential field rejected).
		let doc = br#"{"servers":{"url":"https://x.example/mcp","api_key":"k"}}"#;
		assert!(matches!(parse_mcp_json(doc), Err(ConfigError::SecretMaterial(_))));
		let ok_doc = br#"{"servers":{"url":"https://x.example/mcp","token_env":"T"}}"#;
		assert!(parse_mcp_json(ok_doc).is_ok());
	}

	#[test]
	fn value_patterns_reject_common_token_shapes() {
		for value in [
			"ghp_abcdefghijklmnopqrstuvwxyz0123456789",
			"github_pat_11ABCDEFG0abcdefghijklmnopqrstuvwxyz",
			"sk-abcdefghijklmnopqrstuvwxyz012345",
			"xoxb-123456789012-abcdefghijkl",
			"token=abc123",
			"api_key=abc123",
			"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart",
			"Bearer abc123",
		] {
			assert!(looks_like_secret_value(value), "{value}");
		}
		for benign in [
			"--port",
			"8080",
			"debug",
			"/usr/bin",
			"sk-learn",
			"--mode",
			"secret",
			"--task-timeout-ms",
			"--disk-cache-directory",
			"/opt/task-timeout-ms",
			"--max-token=4096",
			"--mode=secret",
		] {
			assert!(!looks_like_secret_value(benign), "{benign}");
		}
		assert!(!args_contain_secret(&[
			"--mode".to_owned(),
			"secret".to_owned(),
			"--task-timeout-ms".to_owned(),
		]));
		assert!(args_contain_secret(&["--client-secret".to_owned(), "abc".to_owned()]));
		// Separate-flag argv forms.
		assert!(args_contain_secret(&["--api-key".to_owned(), "abc".to_owned()]));
		assert!(args_contain_secret(&["--token".to_owned(), "secret".to_owned()]));
		assert!(args_contain_secret(&["--Token=abc".to_owned()]));
		assert!(!args_contain_secret(&["--api-key-file".to_owned(), "path".to_owned()]));
		assert!(!args_contain_secret(&["--token-file".to_owned(), "path".to_owned()]));
		assert!(!args_contain_secret(&["--port".to_owned(), "8080".to_owned()]));
	}

	#[test]
	fn env_names_are_identifiers_and_legit_keys_pass() {
		// Inherit arrays name host variables to pass through: any
		// valid identifier (including credential-looking names) is
		// allowed.
		for name in
			["DB_PASSWORD", "MYSQL_ROOT_PASSWORD", "REDIS_PASSWORD", "APP_SECRET", "GIT_TOKEN"]
		{
			let array_doc =
				format!(r#"{{"mcpServers":{{"s":{{"command":"srv","env":["{name}"]}}}}}}"#);
			assert!(parse_mcp_json(array_doc.as_bytes()).is_ok(), "{name}");
			// Literal object env keys are not inherit names: secret-like
			// keys are rejected outright (values belong in token_env).
			let doc =
				format!(r#"{{"mcpServers":{{"s":{{"command":"srv","env":{{"{name}":"v"}}}}}}}}"#);
			assert!(
				matches!(parse_mcp_json(doc.as_bytes()), Err(ConfigError::SecretMaterial(_))),
				"{name}"
			);
		}
		// Legitimate keys/names pass (no over-broad rejection).
		for ok in ["PATH", "HOME", "LOG_LEVEL", "LANG", "model", "url", "args", "X-Trace-Id"] {
			assert!(!is_forbidden_key(ok), "{ok}");
		}
		let doc =
			br#"{"mcpServers":{"s":{"command":"srv","env":{"LOG_LEVEL":"debug","PATH":"/usr/bin"}}}}"#;
		assert!(parse_mcp_json(doc).is_ok());
		// Server ids are identifiers: "auth"/"session-store" pass.
		let auth_id = br#"{"mcpServers":{"auth":{"url":"https://x.example/mcp"}}}"#;
		assert!(parse_mcp_json(auth_id).is_ok());
		let session_id = br#"{"mcpServers":{"session-store":{"url":"https://x.example/mcp"}}}"#;
		assert!(parse_mcp_json(session_id).is_ok());
		// token_env is a schema field, never secret material.
		let tokened =
			br#"{"mcpServers":{"s":{"url":"https://x.example/mcp","token_env":"FS_TOKEN"}}}"#;
		assert!(parse_mcp_json(tokened).is_ok());
		// Unknown credential fields are still rejected by name.
		let unknown = br#"{"mcpServers":{"s":{"url":"https://x.example/mcp","api_key":"k"}}}"#;
		assert!(matches!(parse_mcp_json(unknown), Err(ConfigError::SecretMaterial(_))));
		// Token-like args and bearer header values are rejected.
		let secret_args: [&[u8]; 3] = [
			br#"{"mcpServers":{"s":{"command":"srv","args":["--token=abc"]}}}"#,
			br#"{"mcpServers":{"s":{"command":"srv","args":["--api-key","abc"]}}}"#,
			br#"{"mcpServers":{"s":{"command":"srv","args":["--password=abc"]}}}"#,
		];
		for args_doc in secret_args {
			assert!(
				matches!(parse_mcp_json(args_doc), Err(ConfigError::SecretMaterial(_))),
				"{args_doc:?}"
			);
		}
		let ok_args = br#"{"mcpServers":{"s":{"command":"srv","args":["--port","8080"]}}}"#;
		assert!(parse_mcp_json(ok_args).is_ok());
		let bearer_header =
			br#"{"mcpServers":{"s":{"url":"https://x.example/mcp","headers":{"X-Trace":"Bearer abc"}}}}"#;
		assert!(matches!(parse_mcp_json(bearer_header), Err(ConfigError::SecretMaterial(_))));
	}

	#[test]
	fn rejects_url_query_credentials_and_keeps_benign_queries() {
		let query = br#"{"mcpServers":{"s":{"url":"https://x.example/mcp?token=abc"}}}"#;
		assert!(matches!(parse_mcp_json(query), Err(ConfigError::SecretMaterial(_))));
		let benign = br#"{"mcpServers":{"s":{"url":"https://x.example/mcp?mode=debug&page=2"}}}"#;
		assert!(parse_mcp_json(benign).is_ok());
	}

	#[test]
	fn bare_server_named_mcp_and_container_ids_parse() {
		let bare_mcp = br#"{"mcp":{"url":"https://x.example/mcp","token_env":"T"}}"#;
		assert!(parse_mcp_json(bare_mcp).is_ok());
		let bare_mcp_secret = br#"{"mcp":{"url":"https://x.example/mcp","api_key":"k"}}"#;
		assert!(matches!(parse_mcp_json(bare_mcp_secret), Err(ConfigError::SecretMaterial(_))));
		let container_ids =
			br#"{"mcpServers":{"url":{"url":"https://x.example/mcp","token_env":"T"},"command":{"command":"srv","token_env":"T"}}}"#;
		assert!(parse_mcp_json(container_ids).is_ok());
		let toml_dotted =
			"mcp_servers.fs.url = \"https://x.example/mcp\"\nmcp_servers.fs.token_env = \"T\"\n";
		assert!(parse_mcp_toml_full(toml_dotted).is_ok());
	}

	#[test]
	fn full_toml_minimal_config_parses() {
		let ok = "[mcp]\nallow_local = false\n\n[mcp_servers.fs]\nurl = \
		          \"https://x.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		assert!(parse_mcp_toml_full(ok).is_ok());
	}

	#[test]
	fn non_mcp_toml_sections_and_token_counters_are_not_name_scanned() {
		// Full config.toml with unrelated sections and *_tokens count
		// fields must parse: only MCP sections are secret-scanned.
		assert!(!is_forbidden_key("max_output_tokens"));
		assert!(!is_forbidden_key("reserve_tokens"));
		assert!(!is_forbidden_key("keep_recent_tokens"));
		assert!(is_forbidden_key("api_token"));
		assert!(is_forbidden_key("refresh_tokens_secret"));
		let text = "[compaction]\nkeep_recent_tokens = 2048\nmax_output_tokens = 1024\n\
		            [permissions]\nmax_output_tokens = 512\nreserve_tokens = 128\n\n\
		            [mcp]\nallow_local = false\n\n[mcp_servers.fs]\nurl = \
		            \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n";
		let full = parse_mcp_toml_full(text).unwrap();
		assert_eq!(full.servers.len(), 1);
		assert_eq!(full.servers["fs"].token_env.as_deref(), Some("FS_TOKEN"));
	}

	#[test]
	fn standalone_json_scans_top_level_and_env_literal_keys() {
		let top = br#"{"mcpServers":{"s":{"url":"https://x.example/mcp"}},"api_token":"leak"}"#;
		assert!(matches!(parse_mcp_json(top), Err(ConfigError::SecretMaterial(_))));
		let obj_env = br#"{"mcpServers":{"s":{"command":"srv","env":{"API_KEY":"plain-value"}}}}"#;
		assert!(matches!(parse_mcp_json(obj_env), Err(ConfigError::SecretMaterial(_))));
		let arr_env = br#"{"mcpServers":{"s":{"command":"srv","env":["API_KEY"]}}}"#;
		assert!(parse_mcp_json(arr_env).is_ok());
	}

	#[test]
	fn bare_mcp_server_entry_and_container_parsing_are_not_confused() {
		// Bare TOML server named `mcp` with url/command (not global).
		let bare = "[mcp]\nurl = \"https://mcp.example/mcp\"\n";
		let full = parse_mcp_toml_full(bare).unwrap();
		assert_eq!(full.servers.len(), 1);
		assert_eq!(full.servers["mcp"].url.as_deref(), Some("https://mcp.example/mcp"));
		// A TOML server named `mcpServers` inside mcp_servers must not
		// be unwrapped as the JSON container key.
		let nested = "[mcp_servers.mcpServers]\nurl = \"https://x.example/mcp\"\n";
		let full = parse_mcp_toml_full(nested).unwrap();
		assert!(full.servers.contains_key("mcpServers"));
		// JSON bare server literally named mcpServers (entry, not map).
		let json = br#"{"mcpServers":{"url":"https://x.example/mcp","token_env":"T"}}"#;
		let parsed = parse_mcp_json(json).unwrap();
		assert_eq!(parsed.len(), 1);
		assert_eq!(parsed["mcpServers"].url.as_deref(), Some("https://x.example/mcp"));
	}

	#[test]
	fn secret_values_match_tokens_not_whole_strings_and_underscore_flags() {
		assert!(looks_like_secret_value("prefix sk-abcdefghijklmnop1234 suffix"));
		assert!(looks_like_secret_value("x=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart"));
		assert!(!looks_like_secret_value("path/to/task-timeout-ms"));
		assert!(!looks_like_secret_value("file.sk-learn.not-a-token"));
		for flag in [
			"--api_key",
			"--access_token",
			"--client_secret",
			"--auth_token",
			"--bearer_token",
			"--secret_key",
		] {
			assert!(is_secret_flag(flag), "{flag}");
			assert!(args_contain_secret(&[flag.to_owned(), "value".to_owned()]), "{flag}");
		}
	}

	#[test]
	fn trust_registry_verdicts() {
		let mut trust = ConfigTrust::new();
		assert_eq!(trust.verdict("s", "h1"), TrustVerdict::Unknown);
		trust.record("s", "h1");
		assert_eq!(trust.verdict("s", "h1"), TrustVerdict::Trusted);
		assert_eq!(trust.verdict("s", "h2"), TrustVerdict::Changed {
			expected: "h1".to_owned(),
			actual:   "h2".to_owned(),
		});
		trust.revoke("s");
		assert_eq!(trust.verdict("s", "h1"), TrustVerdict::Unknown);
	}
}
