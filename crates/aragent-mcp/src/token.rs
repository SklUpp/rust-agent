//! Bearer-token sourcing: values never come from config files or
//! logs. A server config names at most an environment variable
//! (`token_env`); the value itself is obtained from a
//! [`TokenProvider`] — the environment on CLI hosts, Android
//! Keystore (via callback) on device.

use std::sync::Arc;

/// Token lookup failure. Messages are static strings and never
/// include token material or the names of unrelated variables.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
	#[error("token environment variable is not set or empty")]
	MissingEnvValue,
	#[error("token provider failed")]
	ProviderFailed,
	#[error("server requires a bearer token (token_env configured) but none was supplied")]
	TokenRequired,
	#[error("token provider returned an empty or whitespace-only token")]
	EmptyToken,
}

/// A bearer token whose value is never printed, logged, or included
/// in error messages (`Debug` is redacted).
pub struct SecretToken(String);

impl SecretToken {
	/// Wrap a token value obtained from a provider. The value is
	/// trimmed; empty/whitespace-only values are stored empty and
	/// rejected centrally by `resolve_token` (and by
	/// [`EnvTokenProvider`]/[`CallbackTokenProvider`] at sourcing
	/// time) — never sent as `Authorization: Bearer `.
	pub fn new(value: String) -> Self {
		Self(value.trim().to_owned())
	}

	/// Whether the (trimmed) token value is empty.
	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// The token value, for the transport's Authorization header.
	pub(crate) fn expose(&self) -> &str {
		&self.0
	}

	/// Consume and return the token value.
	pub(crate) fn into_string(self) -> String {
		self.0
	}
}

/// Equality compares token values internally; it never prints them
/// (the `Debug` impl above stays redacted).
impl PartialEq for SecretToken {
	fn eq(&self, other: &Self) -> bool {
		self.0 == other.0
	}
}

impl Eq for SecretToken {}

impl std::fmt::Debug for SecretToken {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("SecretToken(<redacted>)")
	}
}

/// Source of bearer tokens for MCP servers.
pub trait TokenProvider: Send + Sync {
	/// Token for `server_name`. `token_env` is the optional env-var
	/// name from config; providers that do not use env vars (for
	/// example Keystore) may ignore it.
	fn token_for(
		&self,
		server_name: &str,
		token_env: Option<&str>,
	) -> Result<Option<SecretToken>, TokenError>;
}

/// Reads the token from the environment variable named by
/// `token_env`. With no `token_env` configured this yields no token
/// (Keystore-backed providers can still supply one by server name).
#[derive(Debug, Default, Clone, Copy)]
pub struct EnvTokenProvider;

impl TokenProvider for EnvTokenProvider {
	fn token_for(
		&self,
		_server_name: &str,
		token_env: Option<&str>,
	) -> Result<Option<SecretToken>, TokenError> {
		let Some(var) = token_env else {
			return Ok(None);
		};
		match std::env::var(var) {
			Ok(value) if !value.trim().is_empty() => Ok(Some(SecretToken::new(value))),
			Ok(_) => Err(TokenError::EmptyToken),
			_ => Err(TokenError::MissingEnvValue),
		}
	}
}

/// Token provider delegating to a host callback — the Android
/// Keystore on device, a secret store on desktop. The callback
/// receives the server name and returns the token without it ever
/// touching this crate's config or logs.
pub struct CallbackTokenProvider {
	callback: Arc<dyn Fn(&str) -> Result<Option<String>, TokenError> + Send + Sync>,
}

impl CallbackTokenProvider {
	/// Wrap a host callback.
	pub fn new<F>(callback: F) -> Self
	where
		F: Fn(&str) -> Result<Option<String>, TokenError> + Send + Sync + 'static,
	{
		Self { callback: Arc::new(callback) }
	}
}

impl TokenProvider for CallbackTokenProvider {
	fn token_for(
		&self,
		server_name: &str,
		_token_env: Option<&str>,
	) -> Result<Option<SecretToken>, TokenError> {
		match (self.callback)(server_name)? {
			Some(value) if value.trim().is_empty() => Err(TokenError::EmptyToken),
			Some(value) => Ok(Some(SecretToken::new(value))),
			None => Ok(None),
		}
	}
}

/// Resolve the token for a server, fail-closed: when the config
/// names a `token_env`, a token is mandatory — a missing provider
/// or a provider returning `Ok(None)` is an error, never a silent
/// unauthenticated connect. With no `token_env`, `Ok(None)` (no
/// auth header) is legitimate.
pub fn resolve_token(
	server_name: &str,
	token_env: Option<&str>,
	provider: Option<&dyn TokenProvider>,
) -> Result<Option<SecretToken>, TokenError> {
	let resolved = match provider {
		Some(provider) => provider.token_for(server_name, token_env)?,
		None => None,
	};
	// Central whitespace/empty rejection: covers custom providers
	// that bypass the built-in sourcing checks.
	if let Some(token) = &resolved {
		if token.is_empty() {
			return Err(TokenError::EmptyToken);
		}
	}
	if token_env.is_some() && resolved.is_none() {
		return Err(TokenError::TokenRequired);
	}
	Ok(resolved)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn env_provider_reads_named_variable_only() {
		// Unique var name; tests in one binary share the process env.
		let var = "ARAGENT_MCP_TEST_TOKEN_DO_NOT_USE";
		// SAFETY: this test is the only writer of this uniquely
		// named variable in the test binary.
		unsafe { std::env::set_var(var, "s3cr3t-value") };
		let provider = EnvTokenProvider;
		let token = provider.token_for("srv", Some(var)).unwrap().unwrap();
		assert_eq!(token.expose(), "s3cr3t-value");
		// Debug must never leak the value.
		assert!(!format!("{token:?}").contains("s3cr3t"));
		// SAFETY: same as the set_var above.
		unsafe { std::env::remove_var(var) };
		assert_eq!(provider.token_for("srv", Some(var)), Err(TokenError::MissingEnvValue));
		assert!(provider.token_for("srv", None).unwrap().is_none());
	}

	#[test]
	fn callback_provider_receives_server_name() {
		let provider = CallbackTokenProvider::new(|server| {
			Ok((server == "keystore-srv").then(|| "ks-token".to_owned()))
		});
		let token = provider
			.token_for("keystore-srv", Some("IGNORED_ENV"))
			.unwrap()
			.unwrap();
		assert_eq!(token.expose(), "ks-token");
		assert!(provider.token_for("other", None).unwrap().is_none());
	}

	#[test]
	fn empty_callback_token_rejected() {
		let provider = CallbackTokenProvider::new(|_| Ok(Some("  ".to_owned())));
		assert_eq!(provider.token_for("srv", None), Err(TokenError::EmptyToken));
		let provider = CallbackTokenProvider::new(|_| Ok(Some(String::new())));
		assert_eq!(provider.token_for("srv", None), Err(TokenError::EmptyToken));
	}

	#[test]
	fn whitespace_tokens_rejected_everywhere() {
		// Env provider: whitespace-only value.
		let var = "ARAGENT_MCP_TEST_WS_TOKEN";
		// SAFETY: uniquely named test var; removed below.
		unsafe { std::env::set_var(var, "   ") };
		assert_eq!(EnvTokenProvider.token_for("srv", Some(var)), Err(TokenError::EmptyToken));
		// SAFETY: same test var.
		unsafe { std::env::remove_var(var) };
		// Custom provider returning an empty SecretToken: resolve_token
		// rejects centrally even without token_env.
		struct EmptyProvider;
		impl TokenProvider for EmptyProvider {
			fn token_for(
				&self,
				_server: &str,
				_env: Option<&str>,
			) -> Result<Option<SecretToken>, TokenError> {
				Ok(Some(SecretToken::new("  ".to_owned())))
			}
		}
		assert_eq!(resolve_token("srv", None, Some(&EmptyProvider)), Err(TokenError::EmptyToken));
		// SecretToken::new trims surrounding whitespace.
		assert_eq!(SecretToken::new(" abc ".to_owned()).expose(), "abc");
	}

	#[test]
	fn token_required_when_token_env_configured() {
		// No provider at all + token_env set: fail closed.
		assert_eq!(resolve_token("srv", Some("WHATEVER"), None), Err(TokenError::TokenRequired));
		// Provider present but has no token for this server: also closed.
		let provider = CallbackTokenProvider::new(|_| Ok(None));
		assert_eq!(
			resolve_token("srv", Some("WHATEVER"), Some(&provider)),
			Err(TokenError::TokenRequired)
		);
		// No token_env configured: unauthenticated is legitimate.
		assert!(resolve_token("srv", None, None).unwrap().is_none());
		assert!(
			resolve_token("srv", None, Some(&provider))
				.unwrap()
				.is_none()
		);
	}
}
