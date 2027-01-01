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
}

/// A bearer token whose value is never printed, logged, or included
/// in error messages (`Debug` is redacted).
pub struct SecretToken(String);

impl SecretToken {
	/// Wrap a token value obtained from a provider.
	pub fn new(value: String) -> Self {
		Self(value)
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
			Ok(value) if !value.is_empty() => Ok(Some(SecretToken::new(value))),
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
		(self.callback)(server_name).map(|opt| opt.map(SecretToken::new))
	}
}

/// Resolve the token for a server: `Ok(None)` when no provider is
/// configured or the provider has none for this server.
pub fn resolve_token(
	server_name: &str,
	token_env: Option<&str>,
	provider: Option<&dyn TokenProvider>,
) -> Result<Option<SecretToken>, TokenError> {
	match provider {
		Some(provider) => provider.token_for(server_name, token_env),
		None => Ok(None),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn env_provider_reads_named_variable_only() {
		// Unique var name; tests in one binary share the process env.
		let var = "ARAGENT_MCP_TEST_TOKEN_DO_NOT_USE";
		std::env::set_var(var, "s3cr3t-value");
		let provider = EnvTokenProvider;
		let token = provider.token_for("srv", Some(var)).unwrap().unwrap();
		assert_eq!(token.expose(), "s3cr3t-value");
		// Debug must never leak the value.
		assert!(!format!("{token:?}").contains("s3cr3t"));
		std::env::remove_var(var);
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
	fn no_provider_means_no_token() {
		assert!(
			resolve_token("srv", Some("WHATEVER"), None)
				.unwrap()
				.is_none()
		);
	}
}
