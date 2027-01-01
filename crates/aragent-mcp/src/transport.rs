//! HTTP transport hardening for the Streamable HTTP client: a
//! bounded redirect policy that only follows body-preserving
//! redirects (307/308), re-validates every target with the SSRF
//! policy, and relies on reqwest to strip sensitive headers
//! (`Authorization`, `Cookie`, ...) whenever a redirect crosses an
//! origin or downgrades the scheme. reqwest performs that stripping
//! internally (`remove_sensitive_headers` in its redirect module,
//! verified against reqwest 0.13.5); [`decide_redirect`] surfaces the
//! same decision so it is unit-testable without a live server.

use std::sync::Arc;

use url::Url;

use crate::url_validation::{UrlPolicy, validate_url};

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
	/// reqwest enforces this when following; see the module docs.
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
	if previous.len() > config.max_hops {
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
	RedirectDecision {
		action:                  RedirectAction::Follow,
		strip_sensitive_headers: cross_origin(previous.last(), next),
	}
}

/// reqwest redirect policy implementing [`decide_redirect`].
pub fn mcp_redirect_policy(config: RedirectPolicyConfig) -> reqwest::redirect::Policy {
	let config = Arc::new(config);
	reqwest::redirect::Policy::custom(move |attempt| {
		let decision =
			decide_redirect(attempt.status().as_u16(), attempt.previous(), attempt.url(), &config);
		if decision.strip_sensitive_headers {
			// reqwest removes Authorization/Cookie/etc. from the
			// followed request on origin change (its
			// remove_sensitive_headers); nothing to mutate here.
			tracing::debug!("mcp redirect crosses origin; sensitive headers will be stripped");
		}
		match decision.action {
			RedirectAction::Follow => attempt.follow(),
			RedirectAction::Stop => attempt.stop(),
			RedirectAction::Error => attempt.error("mcp redirect policy rejected redirect"),
		}
	})
}

/// Build the reqwest client the rmcp Streamable HTTP transport uses.
/// `pool_max_idle_per_host(0)` matches rmcp's own default client
/// (avoids delayed-ACK stalls on unconsumed responses).
pub fn build_http_client(
	redirect: &RedirectPolicyConfig,
) -> Result<reqwest::Client, reqwest::Error> {
	reqwest::Client::builder()
		.redirect(mcp_redirect_policy(redirect.clone()))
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
	fn cross_origin_308_followed_with_stripping() {
		let prev = vec![url("https://mcp.example.com/mcp")];
		let decision = decide_redirect(308, &prev, &url("https://other.example.net/mcp"), &config());
		assert_eq!(decision.action, RedirectAction::Follow);
		assert!(decision.strip_sensitive_headers);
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
		assert_eq!(decision.action, RedirectAction::Follow);
		assert!(decision.strip_sensitive_headers);
	}
}
