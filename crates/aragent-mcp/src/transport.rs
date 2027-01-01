//! HTTP transport hardening for the Streamable HTTP client: a
//! bounded redirect policy that only follows body-preserving
//! same-origin redirects (307/308), re-validates every target with
//! the SSRF policy, and **refuses cross-origin redirects outright**
//! (reqwest strips only its built-in sensitive headers, while rmcp
//! attaches `Mcp-Session-Id` per request — forwarding it to another
//! origin would leak session material). [`decide_redirect`] surfaces
//! the decision so it is unit-testable without a live server.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::Url;

use crate::url_validation::{UrlPolicy, validate_resolved_addrs, validate_url};

/// Hard upper bound on followed redirects, whatever the caller
/// configured. A larger value here lets a hostile server bounce the
/// client through an unbounded chain.
pub const MAX_REDIRECT_HOPS: usize = 5;

/// Connect timeout for the MCP HTTP client. A hostile or hung
/// server must not hold the client (and the RPC driving it)
/// forever.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle read timeout: applies to each read and resets on progress
/// (reqwest `read_timeout`). There is deliberately **no** total
/// request timeout: the same client carries the long-lived GET SSE
/// stream and streamed POST responses, which a total deadline
/// would abort mid-session. A stalled server still fails on the
/// first idle gap.
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Redirect bounds + the SSRF policy applied to every hop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectPolicyConfig {
	/// Maximum redirect hops per request.
	pub max_hops:   usize,
	/// SSRF policy every redirect target must pass.
	pub url_policy: UrlPolicy,
}

impl Default for RedirectPolicyConfig {
	fn default() -> Self {
		Self { max_hops: 5, url_policy: UrlPolicy::default() }
	}
}

/// What to do with a redirect response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectAction {
	/// Follow it (with the new request reqwest constructs).
	Follow,
	/// Return the redirect response to the caller as-is.
	Stop,
	/// Fail the request.
	Error,
}

/// Decision for one redirect hop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectDecision {
	/// Follow/stop/error.
	pub action:                  RedirectAction,
	/// True when the next request must not carry `Authorization` or
	/// other sensitive headers (origin change or scheme downgrade).
	/// Cross-origin redirects are refused outright, so this is
	/// informational (see module docs).
	pub strip_sensitive_headers: bool,
}

fn cross_origin(previous: Option<&Url>, next: &Url) -> bool {
	match previous {
		None => false,
		Some(prev) => prev.origin() != next.origin(),
	}
}

/// Pure redirect decision, shared by the reqwest policy and tests.
///
/// Mirrors reqwest `Policy::limited` hop counting (`previous`
/// includes the original URL) and adds: only 307/308 (the only
/// redirects that preserve method+body, which JSON-RPC POSTs need),
/// SSRF re-validation of the target, and cross-origin detection for
/// sensitive-header stripping.
pub fn decide_redirect(
	status: u16,
	previous: &[Url],
	next: &Url,
	config: &RedirectPolicyConfig,
) -> RedirectDecision {
	if previous.len() > config.max_hops.min(MAX_REDIRECT_HOPS) {
		return RedirectDecision {
			action:                  RedirectAction::Error,
			strip_sensitive_headers: cross_origin(previous.last(), next),
		};
	}
	if status != 307 && status != 308 {
		return RedirectDecision {
			action:                  RedirectAction::Stop,
			strip_sensitive_headers: cross_origin(previous.last(), next),
		};
	}
	if validate_url(next, &config.url_policy).is_err() {
		return RedirectDecision {
			action:                  RedirectAction::Error,
			strip_sensitive_headers: true,
		};
	}
	if cross_origin(previous.last(), next) {
		// Refuse cross-origin redirects entirely: reqwest strips
		// only its built-in sensitive headers, while rmcp attaches
		// `Mcp-Session-Id` per request. Forwarding that (or any
		// custom credential header) to a different origin leaks
		// session/credential material; there is no safe way to
		// strip headers through the redirect policy hook.
		return RedirectDecision {
			action:                  RedirectAction::Error,
			strip_sensitive_headers: true,
		};
	}
	RedirectDecision {
		action:                  RedirectAction::Follow,
		strip_sensitive_headers: false,
	}
}

/// reqwest redirect policy implementing [`decide_redirect`].
pub fn mcp_redirect_policy(config: RedirectPolicyConfig) -> reqwest::redirect::Policy {
	let config = Arc::new(config);
	reqwest::redirect::Policy::custom(move |attempt| {
		let decision =
			decide_redirect(attempt.status().as_u16(), attempt.previous(), attempt.url(), &config);
		if decision.strip_sensitive_headers {
			// Cross-origin redirects are refused by decide_redirect,
			// so this only fires on error paths; nothing to mutate.
			tracing::debug!("mcp redirect rejected by origin policy");
		}
		match decision.action {
			RedirectAction::Follow => attempt.follow(),
			RedirectAction::Stop => attempt.stop(),
			RedirectAction::Error => attempt.error("mcp redirect policy rejected redirect"),
		}
	})
}

/// DNS resolver that validates every resolution result against the
/// SSRF [`UrlPolicy`] before reqwest connects. Applied by
/// `build_http_client` to the initial request *and* every redirect
/// hop (same client), closing the DNS-rebinding hole in purely
/// syntactic URL checks: a hostname resolving to loopback/private/
/// link-local/metadata addresses fails closed. Resolution errors
/// and empty answers are also failures.
#[derive(Clone)]
pub struct ValidatingResolver {
	policy: UrlPolicy,
	inner:  Arc<dyn Resolve>,
}

impl ValidatingResolver {
	/// Production resolver: tokio DNS lookup (bounded by a 5s
	/// timeout) plus policy validation of every returned address.
	pub fn new(policy: UrlPolicy) -> Self {
		Self { policy, inner: Arc::new(TokioLookupResolver) }
	}

	/// Resolver with an injected inner resolver (tests, custom DNS).
	pub fn with_inner(policy: UrlPolicy, inner: Arc<dyn Resolve>) -> Self {
		Self { policy, inner }
	}
}

impl Resolve for ValidatingResolver {
	fn resolve(&self, name: Name) -> Resolving {
		let inner = Arc::clone(&self.inner);
		let policy = self.policy.clone();
		Box::pin(async move {
			let addrs: Vec<SocketAddr> = inner.resolve(name).await?.collect();
			validate_resolved_addrs(&addrs, &policy)
				.map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })?;
			Ok(Box::new(addrs.into_iter()) as Addrs)
		})
	}
}

/// Default inner resolver: `tokio::net::lookup_host` with a timeout.
#[derive(Debug, Default, Clone, Copy)]
pub struct TokioLookupResolver;

impl Resolve for TokioLookupResolver {
	fn resolve(&self, name: Name) -> Resolving {
		let host = name.as_str().to_owned();
		Box::pin(async move {
			let lookup = tokio::net::lookup_host((host.as_str(), 0));
			let addrs: Vec<SocketAddr> =
				match tokio::time::timeout(Duration::from_secs(5), lookup).await {
					Ok(Ok(iter)) => iter.collect(),
					Ok(Err(error)) => {
						return Err(Box::new(error) as Box<dyn std::error::Error + Send + Sync>);
					},
					Err(_) => {
						return Err(Box::new(std::io::Error::new(
							std::io::ErrorKind::TimedOut,
							"DNS lookup timed out",
						)) as Box<dyn std::error::Error + Send + Sync>);
					},
				};
			Ok(Box::new(addrs.into_iter()) as Addrs)
		})
	}
}

fn ensure_crypto_provider() {
	use std::sync::Once;
	static ONCE: Once = Once::new();
	ONCE.call_once(|| {
		// This crate links rustls with the ring provider (workspace
		// definition); install it process-wide on first use so a
		// host depending only on aragent-mcp does not panic with
		// "no process-level CryptoProvider available". An
		// already-installed provider (host-pinned) wins silently.
		let provider = rustls::crypto::ring::default_provider();
		let _ = provider.install_default();
	});
}

/// Build the reqwest client the rmcp Streamable HTTP transport uses.
/// `pool_max_idle_per_host(0)` matches rmcp's own default client
/// (avoids delayed-ACK stalls on unconsumed responses). DNS results
/// are policy-validated (`ValidatingResolver`) on every hop.
/// The client is explicitly proxy-free (`.no_proxy()`): reqwest's
/// default system-proxy behaviour would connect to
/// `HTTP(S)_PROXY`/`ALL_PROXY` instead of the target, bypassing
/// the validating resolver entirely (only the proxy host would be
/// resolved/checked, and the proxy would see all traffic).
/// Bounded connect/request timeouts keep a hostile server from
/// hanging the client forever.
pub fn build_http_client(
	redirect: &RedirectPolicyConfig,
) -> Result<reqwest::Client, reqwest::Error> {
	ensure_crypto_provider();
	reqwest::Client::builder()
		.no_proxy()
		.redirect(mcp_redirect_policy(redirect.clone()))
		.dns_resolver(ValidatingResolver::new(redirect.url_policy.clone()))
		.connect_timeout(CONNECT_TIMEOUT)
		.read_timeout(READ_TIMEOUT)
		.pool_max_idle_per_host(0)
		.build()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn config() -> RedirectPolicyConfig {
		RedirectPolicyConfig { max_hops: 3, url_policy: UrlPolicy::default() }
	}

	fn url(raw: &str) -> Url {
		Url::parse(raw).unwrap()
	}

	#[test]
	fn same_origin_307_followed_without_stripping() {
		let prev = vec![url("https://mcp.example.com/mcp")];
		let decision = decide_redirect(307, &prev, &url("https://mcp.example.com/other"), &config());
		assert_eq!(decision, RedirectDecision {
			action:                  RedirectAction::Follow,
			strip_sensitive_headers: false,
		});
	}

	#[test]
	fn cross_origin_308_refused() {
		// A cross-origin redirect could forward rmcp's
		// `Mcp-Session-Id` header (reqwest strips only its built-in
		// sensitive list), so it is an error, not a follow.
		let prev = vec![url("https://mcp.example.com/mcp")];
		let decision = decide_redirect(308, &prev, &url("https://other.example.net/mcp"), &config());
		assert_eq!(decision.action, RedirectAction::Error);
		assert!(decision.strip_sensitive_headers);
	}

	#[test]
	fn same_origin_308_followed_and_cross_origin_307_refused() {
		let prev = vec![url("https://mcp.example.com/mcp")];
		let same = decide_redirect(308, &prev, &url("https://mcp.example.com/v2"), &config());
		assert_eq!(same, RedirectDecision {
			action:                  RedirectAction::Follow,
			strip_sensitive_headers: false,
		});
		let cross = decide_redirect(307, &prev, &url("https://other.example.net/mcp"), &config());
		assert_eq!(cross.action, RedirectAction::Error);
		assert!(cross.strip_sensitive_headers);
		// First hop has no previous origin; SSRF validation still applies.
		let first = decide_redirect(307, &[], &url("https://mcp.example.com/next"), &config());
		assert_eq!(first.action, RedirectAction::Follow);
		let blocked = decide_redirect(307, &[], &url("http://127.0.0.1:8000/mcp"), &config());
		assert_eq!(blocked.action, RedirectAction::Error);
	}

	#[test]
	fn method_rewriting_redirects_stop() {
		let prev = vec![url("https://mcp.example.com/mcp")];
		for status in [301, 302, 303] {
			let decision =
				decide_redirect(status, &prev, &url("https://mcp.example.com/x"), &config());
			assert_eq!(decision.action, RedirectAction::Stop, "status {status}");
		}
	}

	#[test]
	fn too_many_hops_and_ssrf_targets_error() {
		let cfg = config();
		let chain: Vec<Url> = (0..5)
			.map(|i| url(&format!("https://mcp.example.com/{i}")))
			.collect();
		let decision = decide_redirect(307, &chain, &url("https://mcp.example.com/next"), &cfg);
		assert_eq!(decision.action, RedirectAction::Error);

		let prev = vec![url("https://mcp.example.com/mcp")];
		let decision = decide_redirect(307, &prev, &url("https://169.254.169.254/"), &cfg);
		assert_eq!(decision.action, RedirectAction::Error);
		let decision = decide_redirect(307, &prev, &url("http://127.0.0.1:8000/mcp"), &cfg);
		assert_eq!(decision.action, RedirectAction::Error);
	}

	#[test]
	fn scheme_downgrade_counts_as_cross_origin() {
		let cfg = RedirectPolicyConfig {
			url_policy: UrlPolicy { allow_insecure_http: true, ..UrlPolicy::default() },
			..config()
		};
		let prev = vec![url("https://mcp.example.com/mcp")];
		let decision = decide_redirect(307, &prev, &url("http://mcp.example.com/mcp"), &cfg);
		assert_eq!(decision.action, RedirectAction::Error);
		assert!(decision.strip_sensitive_headers);
	}

	#[test]
	fn redirect_hops_are_clamped_to_max() {
		let cfg = RedirectPolicyConfig { max_hops: 99, ..config() };
		let chain: Vec<Url> = (0..7)
			.map(|i| url(&format!("https://mcp.example.com/{i}")))
			.collect();
		let decision = decide_redirect(307, &chain, &url("https://mcp.example.com/next"), &cfg);
		assert_eq!(decision.action, RedirectAction::Error);
	}

	#[derive(Clone)]
	struct FakeResolver {
		result: Result<Vec<SocketAddr>, String>,
	}

	impl Resolve for FakeResolver {
		fn resolve(&self, _name: Name) -> Resolving {
			let result = self.result.clone();
			Box::pin(async move {
				match result {
					Ok(addrs) => Ok(Box::new(addrs.into_iter()) as Addrs),
					Err(message) => {
						Err(Box::new(std::io::Error::new(std::io::ErrorKind::Other, message))
							as Box<dyn std::error::Error + Send + Sync>)
					},
				}
			})
		}
	}

	fn fake_resolver(policy: UrlPolicy, addrs: &[&str]) -> ValidatingResolver {
		let parsed = addrs.iter().map(|s| s.parse().unwrap()).collect();
		ValidatingResolver::with_inner(policy, Arc::new(FakeResolver { result: Ok(parsed) }))
	}

	#[tokio::test]
	async fn validating_resolver_rejects_bad_dns_answers() {
		// reqwest::dns::Name is not Clone; parse a fresh one per call.
		fn name() -> Name {
			"rebinding.example".parse().unwrap()
		}
		// Loopback answer without opt-in: rejected.
		let strict = fake_resolver(UrlPolicy::default(), &["127.0.0.1:443"]);
		assert!(strict.resolve(name()).await.is_err());
		// Same answer allowed with loopback opt-in.
		let dev = fake_resolver(UrlPolicy::allow_loopback_dev(), &["127.0.0.1:443"]);
		assert!(dev.resolve(name()).await.is_ok());
		// Private / metadata / one-bad-of-many answers: rejected even in dev.
		for bad in [
			&["10.1.2.3:443"][..],
			&["169.254.169.254:80"][..],
			&["93.184.216.34:443", "192.168.0.1:443"][..],
			&[][..],
		] {
			let resolver = fake_resolver(UrlPolicy::allow_loopback_dev(), bad);
			assert!(resolver.resolve(name()).await.is_err(), "{bad:?}");
		}
		// Public answer passes under the strict policy.
		let public = fake_resolver(UrlPolicy::default(), &["93.184.216.34:443"]);
		let addrs: Vec<SocketAddr> = public.resolve(name()).await.unwrap().collect();
		assert_eq!(addrs.len(), 1);
		// Resolution failure is fail-closed.
		let failing = ValidatingResolver::with_inner(
			UrlPolicy::default(),
			Arc::new(FakeResolver { result: Err("nxdomain".to_owned()) }),
		);
		assert!(failing.resolve(name()).await.is_err());
	}

	#[test]
	fn http_client_is_proxy_free_and_bounded() {
		// The client is built with .no_proxy(), so system proxy env
		// cannot change resolution. Preserve and restore any existing
		// value (never clobber the runner's proxy config) and only
		// assert construction succeeds with proxy env present.
		// SAFETY: single writer in this test binary; restored below.
		let previous = std::env::var("HTTPS_PROXY").ok();
		unsafe { std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:9") };
		let client = build_http_client(&RedirectPolicyConfig::default());
		unsafe {
			match &previous {
				Some(value) => std::env::set_var("HTTPS_PROXY", value),
				None => std::env::remove_var("HTTPS_PROXY"),
			}
		}
		assert!(client.is_ok());
		assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
		assert_eq!(READ_TIMEOUT, Duration::from_secs(60));
	}
}
