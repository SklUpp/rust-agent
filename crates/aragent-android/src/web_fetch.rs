//! `WebFetchPort` adapter for `web_fetch`: in-process http(s) GET over
//! `router/tls.rs` (rustls + ring, webpki-roots), bounded 4 MiB response,
//! HTML→markdown through the shared fallback converter
//! (`eval_kernel/output.rs`, no extra dependency), and post-DNS SSRF
//! protection on every hop.
//!
//! SSRF model: redirects are followed manually (`Policy::none`, max 5).
//! Each hop resolves the URL host once with `tokio::net::lookup_host`,
//! rejects loopback/private/link-local/multicast/unspecified/CGNAT/metadata
//! and IPv4-mapped IPv6 addresses, then pins the accepted IP into a fresh
//! reqwest client via `ClientBuilder::resolve` so reqwest cannot re-resolve
//! the host (no DNS-rebinding TOCTOU window) while HTTP Host and TLS
//! SNI/verification still use the original domain.
//!
//! No API credentials exist for arbitrary URL fetch; errors never carry
//! secrets and status bodies are scrub-cap-snippet'd before surfacing.

use std::{
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	str::FromStr,
	time::Duration,
};

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, Result, WebFetchPort, WebFetchRequest, WebFetchResponse,
	wait_cancelled,
};
use async_trait::async_trait;
use reqwest::{Url, header};

use crate::{
	eval_kernel::output::html_to_markdown,
	router::tls,
	web_search::{read_bounded_body, sanitize_error_detail},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: u32 = 5;
const FETCH_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like \
                                Gecko) Chrome/126.0 Mobile Safari/537.36";
const ACCEPT_HEADER: &str =
	"text/html,application/xhtml+xml,application/json,text/plain;q=0.9,*/*;q=0.8";

/// Host `WebFetchPort` over the shared TLS/client configuration.
pub struct GatewayWebFetch {
	allow_local:           bool,
	blocked_loopback_port: Option<u16>,
}

impl GatewayWebFetch {
	#[must_use]
	pub const fn new() -> Self {
		Self { allow_local: false, blocked_loopback_port: None }
	}

	/// `web.fetch_allow_local`: when true, loopback/private targets
	/// are allowed (global config only; project files cannot set it).
	#[must_use]
	pub const fn with_allow_local(mut self, allow_local: bool) -> Self {
		self.allow_local = allow_local;
		self
	}

	#[must_use]
	pub const fn allow_local(&self) -> bool {
		self.allow_local
	}

	/// Loopback port `web_fetch` must never reach even when
	/// `allow_local` is set (the local model-router port, supplied by
	/// the caller — never hardcoded here): a loopback URL whose
	/// effective port equals `port` is rejected with the SSRF-blocked
	/// error regardless of `allow_local`. Default `None` disables
	/// the gate.
	#[must_use]
	pub const fn with_blocked_loopback_port(mut self, port: u16) -> Self {
		self.blocked_loopback_port = Some(port);
		self
	}

	#[must_use]
	pub const fn blocked_loopback_port(&self) -> Option<u16> {
		self.blocked_loopback_port
	}
}

/// Explicit port of an http(s) URL (the router endpoint port), for
/// wiring into [`GatewayWebFetch::with_blocked_loopback_port`].
/// Returns `None` for non-http(s) or unparseable URLs and for URLs
/// without an explicit port (no 80/443 default fallback: router
/// ports are always explicit in the configured endpoint).
pub fn router_port_from_url(url: &str) -> Option<u16> {
	let parsed = Url::parse(url.trim()).ok()?;
	if !matches!(parsed.scheme(), "http" | "https") {
		return None;
	}
	parsed.port()
}

/// Whether `ip` is a loopback address: `127.0.0.0/8`, `::1`, the
/// IPv4-mapped spelling `::ffff:127.0.0.0/8`, or the IPv4-compatible
/// `::127.0.0.1` spelling. Unspecified addresses (`0.0.0.0`, `::`) count
/// too: connecting to them reaches localhost on Linux/Android, so the
/// blocked-port gate must treat them alike.
fn ip_is_loopback(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
		IpAddr::V6(v6) => {
			if v6.is_loopback() || v6.is_unspecified() {
				return true;
			}
			let segments = v6.segments();
			if segments[..6] == [0, 0, 0, 0, 0, 0xffff]
				|| segments[..6] == [0, 0, 0, 0, 0, 0]
				|| segments[..6] == [0, 0, 0, 0, 0xffff, 0]
			{
				let v4 = Ipv4Addr::new(
					(segments[6] >> 8) as u8,
					(segments[6] & 0xff) as u8,
					(segments[7] >> 8) as u8,
					(segments[7] & 0xff) as u8,
				);
				return v4.is_loopback() || v4.is_unspecified();
			}
			false
		},
	}
}

impl Default for GatewayWebFetch {
	fn default() -> Self {
		Self::new()
	}
}

/// Whether an IP address is in a range `web_fetch` must never reach:
/// loopback, private, link-local (includes cloud metadata 169.254.169.254
/// and fd00:ec2::254), multicast, unspecified, CGNAT 100.64/10, broadcast,
/// and IPv4-mapped / IPv4-compatible IPv6 forms.
pub(crate) fn ip_is_blocked(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(v4) => ipv4_is_blocked(v4),
		IpAddr::V6(v6) => ipv6_is_blocked(v6),
	}
}

fn ipv4_is_blocked(ip: Ipv4Addr) -> bool {
	let octets = ip.octets();
	let (a, b, c) = (octets[0], octets[1], octets[2]);
	a == 0
		|| a == 10
		|| a == 127
		|| (a == 100 && (b & 0xc0) == 64)
		|| (a == 169 && b == 254)
		|| (a == 172 && (b & 0xf0) == 16)
		|| (a == 192 && b == 168)
		|| a >= 224
		// IETF special-purpose / documentation / benchmarking ranges
		// Never valid fetch targets, and
		// 198.18.0.0/15 is TUN fake-IP space on Android.
		|| (a == 192 && b == 0 && c == 0)
		|| (a == 192 && b == 0 && c == 2)
		|| (a == 192 && b == 88 && c == 99)
		|| (a == 198 && (b == 18 || b == 19))
		|| (a == 198 && b == 51 && c == 100)
		|| (a == 203 && b == 0 && c == 113)
}

fn ipv6_is_blocked(ip: Ipv6Addr) -> bool {
	if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
		return true;
	}
	let segments = ip.segments();
	if (segments[0] & 0xfe00) == 0xfc00 {
		return true;
	}
	if (segments[0] & 0xffc0) == 0xfe80 || (segments[0] & 0xffc0) == 0xfec0 {
		return true;
	}
	// IPv4-mapped `::ffff:a.b.c.d` and IPv4-compatible `::a.b.c.d` spellings
	// are rejected outright so a blocked IPv4 address cannot travel through
	// an IPv6 literal.
	if segments[..6] == [0, 0, 0, 0, 0, 0] || segments[..6] == [0, 0, 0, 0, 0, 0xffff] {
		return true;
	}
	// Transition embeddings of a blocked IPv4 (reviewer F6, defense in
	// depth): 6to4 `2002::/16` embeds v4 in segments[1..3], NAT64
	// well-known `64:ff9b::/96` embeds v4 in segments[6..8]; Teredo
	// `2001:0000::/32` obfuscates v4 in the last 32 bits (conservative:
	// block the prefix outright).
	if segments[0] == 0x2002 {
		let v4 = std::net::Ipv4Addr::new(
			(segments[1] >> 8) as u8,
			(segments[1] & 0xff) as u8,
			(segments[2] >> 8) as u8,
			(segments[2] & 0xff) as u8,
		);
		if ipv4_is_blocked(v4) {
			return true;
		}
	}
	if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
		let v4 = std::net::Ipv4Addr::new(
			(segments[6] >> 8) as u8,
			(segments[6] & 0xff) as u8,
			(segments[7] >> 8) as u8,
			(segments[7] & 0xff) as u8,
		);
		if ipv4_is_blocked(v4) {
			return true;
		}
	}
	// Local-use NAT64 `64:ff9b:1::/48` (RFC 8215, non-globally
	// reachable): embedding position is prefix-length dependent
	// (RFC 6052 /48 splits the IPv4 across segments[3..5]), so
	// extraction from the last 32 bits would miss canonical /48
	// encodings. Reject the prefix outright like the other
	// translation forms.
	if segments[0] == 0x64 && segments[1] == 0xff9b && segments[2] == 1 {
		return true;
	}
	// IPv4-translated `::ffff:0:a.b.c.d` (SIIT, `::ffff:0:0:0/96`): segments
	// [0, 0, 0, 0, 0xffff, 0] before the embedded v4; reject outright.
	if segments[..6] == [0, 0, 0, 0, 0xffff, 0] {
		return true;
	}
	// Discard-only 100::/64, documentation 2001:db8::/32, benchmarking
	// 2001:2::/48, deprecated ORCHID 2001:10::/28, and ORCHIDv2
	// 2001:20::/28. Teredo 2001::/32 stays rejected outright.
	if segments[0] == 0x0100 && segments[1] == 0 && segments[2] == 0 && segments[3] == 0 {
		return true;
	}
	if segments[0] == 0x2001 {
		if segments[1] == 0x0db8 {
			return true;
		}
		if segments[1] == 0x0002 && segments[2] == 0 {
			return true;
		}
		if (segments[1] & 0xfff0) == 0x0010 || (segments[1] & 0xfff0) == 0x0020 {
			return true;
		}
		if segments[1] == 0 {
			return true;
		}
	}
	false
}

fn blocked_host_error(host: &str) -> ApiError {
	ApiError::new(ErrorCode::InvalidRequest, format!("web_fetch blocked non-public address: {host}"))
}

fn host_is_blocked_name(host: &str) -> bool {
	let lowered = host.trim_end_matches('.').to_ascii_lowercase();
	lowered == "localhost" || lowered.ends_with(".localhost")
}

/// Validate every resolved address for `host`; any blocked answer rejects
/// the whole hop and the first public address is returned for pinning.
pub(crate) fn validate_resolved_ips(
	host: &str,
	addrs: impl IntoIterator<Item = IpAddr>,
	allow_local: bool,
) -> Result<IpAddr> {
	let resolved: Vec<IpAddr> = addrs.into_iter().collect();
	let Some(first) = resolved.first().copied() else {
		return Err(ApiError::new(
			ErrorCode::Network,
			format!("web_fetch could not resolve host: {host}"),
		));
	};
	if !allow_local && resolved.iter().any(|ip| ip_is_blocked(*ip)) {
		return Err(blocked_host_error(host));
	}
	Ok(first)
}

pub(crate) fn parse_fetch_url(raw: &str) -> Result<Url> {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return Err(ApiError::invalid_request("web_fetch URL must not be empty"));
	}
	if trimmed
		.chars()
		.any(|ch| ch.is_whitespace() || ch.is_control())
	{
		return Err(ApiError::invalid_request(
			"web_fetch URL must not contain whitespace or control characters",
		));
	}
	let url = Url::parse(trimmed)
		.map_err(|_| ApiError::invalid_request("web_fetch URL is not a valid URL"))?;
	if !matches!(url.scheme(), "http" | "https") {
		return Err(ApiError::invalid_request("web_fetch URL must use http or https"));
	}
	if !url.username().is_empty() || url.password().is_some() {
		return Err(ApiError::invalid_request("web_fetch URL must not contain credentials"));
	}
	if url.host_str().is_none() {
		return Err(ApiError::invalid_request("web_fetch URL must include a host"));
	}
	Ok(url)
}

pub(crate) fn is_redirect_status(status: u16) -> bool {
	matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Resolve one `Location` header against the current URL and enforce the
/// redirect budget and plain-http(s) redirect target rules.
pub(crate) fn redirect_next(current: &Url, location: &str, redirects_so_far: u32) -> Result<Url> {
	if redirects_so_far >= MAX_REDIRECTS {
		return Err(ApiError::new(
			ErrorCode::Network,
			format!("web_fetch exceeded maximum redirects ({MAX_REDIRECTS})"),
		));
	}
	let location = location.trim();
	if location.is_empty() {
		return Err(ApiError::new(
			ErrorCode::Network,
			"web_fetch redirect response had an empty Location header",
		));
	}
	let next = current
		.join(location)
		.map_err(|_| ApiError::new(ErrorCode::Network, "web_fetch redirect Location is invalid"))?;
	parse_fetch_url(next.as_str()).map_err(|error| {
		ApiError::new(error.code, format!("web_fetch redirect target rejected: {}", error.message))
	})
}

fn timeout_error() -> ApiError {
	ApiError::new(
		ErrorCode::Timeout,
		format!("web_fetch timed out after {}s", REQUEST_TIMEOUT.as_secs()),
	)
}

fn transport_error(error: reqwest::Error) -> ApiError {
	if error.is_timeout() {
		timeout_error()
	} else {
		ApiError::new(ErrorCode::Network, format!("web_fetch request failed: {error}"))
	}
}

fn status_error(status: reqwest::StatusCode, body: &str) -> ApiError {
	let code = status.as_u16();
	let (error_code, detail) = match code {
		401 => (ErrorCode::AuthRejected, "401 unauthorized"),
		403 => (ErrorCode::AuthRejected, "403 forbidden"),
		404 => (ErrorCode::NotFound, "404 not found"),
		408 | 504 => (ErrorCode::Timeout, "request timed out"),
		429 => (ErrorCode::RateLimited, "429 rate limited"),
		500..=599 => (ErrorCode::Unavailable, "server error"),
		_ => (ErrorCode::Network, "request failed"),
	};
	let snippet = sanitize_error_detail(body, "").unwrap_or_default();
	let message = if snippet.is_empty() {
		format!("web_fetch: {detail} (HTTP {code})")
	} else {
		format!("web_fetch: {detail} (HTTP {code}): {snippet}")
	};
	ApiError::new(error_code, message)
}

fn primary_content_type(raw: &str) -> String {
	raw.split(';')
		.next()
		.unwrap_or("")
		.trim()
		.to_ascii_lowercase()
}

fn is_html_content_type(primary: &str) -> bool {
	matches!(primary, "text/html" | "application/xhtml+xml")
}

/// Resolve and validate one URL hop. Domain hosts return the DNS name and
/// validated socket address to pin into the hop client; IP-literal hosts
/// need no pin (they are already validated and carry no DNS step).
///
/// `blocked_loopback_port` is checked first on every hop (initial URL
/// and each redirect, since `fetch` re-resolves per hop): a loopback
/// target on that port is rejected with the SSRF-blocked error even
/// when `allow_local` permits loopback/private targets.
async fn resolve_hop(
	url: &Url,
	allow_local: bool,
	blocked_loopback_port: Option<u16>,
) -> Result<Option<(String, SocketAddr)>> {
	let port = url
		.port_or_known_default()
		.ok_or_else(|| ApiError::invalid_request("web_fetch URL has no usable port"))?;
	let host = url
		.host_str()
		.ok_or_else(|| ApiError::invalid_request("web_fetch URL must include a host"))?;
	let bare = host.trim_start_matches('[').trim_end_matches(']');
	if let Ok(ip) = IpAddr::from_str(bare) {
		if blocked_loopback_port == Some(port) && ip_is_loopback(ip) {
			return Err(blocked_host_error(host));
		}
		if !allow_local && ip_is_blocked(ip) {
			return Err(blocked_host_error(host));
		}
		return Ok(None);
	}
	if host_is_blocked_name(bare) {
		// `localhost` is allowed only under the explicit local opt-in and
		// never on the blocked loopback port (the app's model router).
		if !allow_local {
			return Err(blocked_host_error(host));
		}
		if blocked_loopback_port == Some(port) {
			return Err(blocked_host_error(host));
		}
		// Name is guaranteed loopback-only; no DNS pin is needed.
		return Ok(None);
	}
	let lookup = tokio::net::lookup_host((bare, port)).await.map_err(|_| {
		ApiError::new(ErrorCode::Network, format!("web_fetch could not resolve host: {host}"))
	})?;
	let addrs: Vec<IpAddr> = lookup.map(|addr| addr.ip()).collect();
	let ip = validate_resolved_ips(bare, addrs, allow_local)?;
	if blocked_loopback_port == Some(port) && ip_is_loopback(ip) {
		return Err(blocked_host_error(host));
	}
	Ok(Some((bare.to_string(), SocketAddr::new(ip, port))))
}

fn build_hop_client(pin: Option<&(String, SocketAddr)>) -> Result<reqwest::Client> {
	// TOCTOU: resolve_hop validated the address; pinning it through
	// ClientBuilder::resolve means reqwest connects only to that address for
	// this hop (its DNS override replaces resolution), while the request URL
	// keeps the original domain for HTTP Host and TLS SNI/verification. A
	// fresh client per hop guarantees no cached connection or alternate
	// resolver result can bypass the check on a later redirect.
	let mut builder = tls::remote_client_builder()
		.no_proxy()
		.redirect(reqwest::redirect::Policy::none());
	if let Some((domain, addr)) = pin {
		builder = builder.resolve(domain, *addr);
	}
	builder
		.build()
		.map_err(|error| ApiError::internal(format!("web_fetch HTTP client build failed: {error}")))
}

async fn fetch_once(
	client: &reqwest::Client,
	url: &Url,
	cancel: CancelSignal,
) -> Result<reqwest::Response> {
	let builder = client
		.get(url.clone())
		.header(header::ACCEPT, ACCEPT_HEADER)
		.header(header::USER_AGENT, FETCH_USER_AGENT)
		.timeout(REQUEST_TIMEOUT);
	let mut cancel = cancel;
	tokio::select! {
		biased;
		_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
		result = tokio::time::timeout(REQUEST_TIMEOUT, builder.send()) => match result {
			Ok(Ok(response)) => Ok(response),
			Ok(Err(error)) => Err(transport_error(error)),
			Err(_) => Err(timeout_error()),
		},
	}
}

async fn read_body_guarded(response: reqwest::Response, cancel: CancelSignal) -> Result<String> {
	let mut cancel = cancel;
	tokio::select! {
		biased;
		_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
		result = tokio::time::timeout(
			REQUEST_TIMEOUT,
			read_bounded_body(response, "", "web_fetch"),
		) => match result {
			Ok(result) => result,
			Err(_) => Err(timeout_error()),
		},
	}
}

#[async_trait]
impl WebFetchPort for GatewayWebFetch {
	async fn fetch(
		&self,
		request: &WebFetchRequest,
		cancel: CancelSignal,
	) -> Result<WebFetchResponse> {
		let mut url = parse_fetch_url(&request.url)?;
		let mut redirects = 0u32;
		loop {
			let mut hop_cancel = cancel.clone();
			let pin = tokio::select! {
				biased;
				_ = wait_cancelled(&mut hop_cancel) => return Err(ApiError::cancelled()),
				result = resolve_hop(&url, self.allow_local, self.blocked_loopback_port) => result?,
			};
			let client = build_hop_client(pin.as_ref())?;
			let response = fetch_once(&client, &url, cancel.clone()).await?;
			let status = response.status();
			if is_redirect_status(status.as_u16()) {
				let location = response
					.headers()
					.get(header::LOCATION)
					.and_then(|value| value.to_str().ok())
					.map(str::to_owned);
				let Some(location) = location else {
					let body = read_body_guarded(response, cancel.clone()).await?;
					return Err(status_error(status, &body));
				};
				url = redirect_next(&url, &location, redirects)?;
				redirects += 1;
				continue;
			}
			let content_type = response
				.headers()
				.get(header::CONTENT_TYPE)
				.and_then(|value| value.to_str().ok())
				.unwrap_or("")
				.to_string();
			if !status.is_success() {
				let body = read_body_guarded(response, cancel.clone()).await?;
				return Err(status_error(status, &body));
			}
			let body = read_body_guarded(response, cancel.clone()).await?;
			let primary = primary_content_type(&content_type);
			let text = if request.raw || !is_html_content_type(&primary) {
				body
			} else {
				html_to_markdown(&body)
			};
			let final_url = url.to_string();
			let content_type = if primary.is_empty() {
				"application/octet-stream".to_string()
			} else {
				primary
			};
			return Ok(WebFetchResponse { text, final_url, content_type, status: status.as_u16() });
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ip_classifier_blocks_private_loopback_metadata_cgnat_and_mapped_forms() {
		let blocked = [
			"127.0.0.1",
			"127.255.255.254",
			"0.0.0.0",
			"0.1.2.3",
			"10.0.0.1",
			"10.255.255.255",
			"172.16.0.1",
			"172.31.255.255",
			"192.168.0.1",
			"192.168.255.255",
			"169.254.0.1",
			"169.254.169.254",
			"100.64.0.1",
			"100.127.255.255",
			"224.0.0.1",
			"239.255.255.255",
			"255.255.255.255",
			"::1",
			"::",
			"fc00::1",
			"fd12:3456::1",
			"fd00:ec2::254",
			"fe80::1",
			"febf::1",
			"ff02::1",
			"::ffff:127.0.0.1",
			"::ffff:10.0.0.1",
			"::ffff:169.254.169.254",
			"::ffff:93.184.216.34",
			"::127.0.0.1",
			"::ffff:0:127.0.0.1",
			"::ffff:0:169.254.169.254",
			"64:ff9b::127.0.0.1",
			"64:ff9b:1::10.0.0.1",
			"64:ff9b:1:a00:0:100:808:808",
			"2002:7f00:0001::1",
			"100::1",
			"100::ffff:ffff",
			"2001:db8::1",
			"2001:2::1",
			"2001:10::1",
			"2001:1f:ffff::1",
			"2001:20::1",
			"2001:2f:ffff::1",
		];
		for text in blocked {
			let ip: IpAddr = text.parse().expect("test ip");
			assert!(ip_is_blocked(ip), "{text} must be blocked");
		}
		let allowed = [
			"1.1.1.1",
			"8.8.8.8",
			"93.184.216.34",
			"100.128.0.1",
			"172.32.0.1",
			"192.169.0.1",
			"2606:2800:220:1:248:1893:25c8:1946",
			"2001:4860:4860::8888",
			"2001:30::1",
		];
		for text in allowed {
			let ip: IpAddr = text.parse().expect("test ip");
			assert!(!ip_is_blocked(ip), "{text} must be allowed");
		}
	}

	#[test]
	fn resolved_address_validation_rejects_any_blocked_answer() {
		let public: IpAddr = "93.184.216.34".parse().expect("ip");
		let private: IpAddr = "10.0.0.5".parse().expect("ip");
		assert_eq!(validate_resolved_ips("example.com", [public], false).expect("public"), public);
		assert_eq!(
			validate_resolved_ips("rebind.example", [public, private], true).expect("allow_local"),
			public
		);
		let error = validate_resolved_ips("rebind.example", [public, private], false)
			.expect_err("mixed public/private must be rejected");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("rebind.example"), "{}", error.message);
		assert!(!error.message.contains("10.0.0.5"), "blocked IP must not leak: {}", error.message);
		let error = validate_resolved_ips("missing.example", std::iter::empty::<IpAddr>(), false)
			.expect_err("empty");
		assert_eq!(error.code, ErrorCode::Network);
	}

	#[test]
	fn host_name_rules_block_localhost_variants_only() {
		for host in ["localhost", "LOCALHOST", "localhost.", "foo.localhost", "a.b.localhost."] {
			assert!(host_is_blocked_name(host), "{host}");
		}
		for host in ["example.com", "localhost.example.com", "notlocalhost"] {
			assert!(!host_is_blocked_name(host), "{host}");
		}
	}

	#[test]
	fn url_parser_requires_plain_http_without_credentials() {
		assert_eq!(
			parse_fetch_url("https://example.com/a:1")
				.expect("https")
				.scheme(),
			"https"
		);
		assert_eq!(
			parse_fetch_url("http://example.com/")
				.expect("http")
				.scheme(),
			"http"
		);
		for bad in [
			"",
			"   ",
			"ftp://example.com/",
			"file:///etc/passwd",
			"https://user:pass@example.com/",
			"https://user@example.com/",
			"https://example.com/a b",
		] {
			assert!(parse_fetch_url(bad).is_err(), "{bad} must be rejected");
		}
	}

	#[test]
	fn redirect_rules_cap_hops_and_allow_only_http_targets() {
		let base = parse_fetch_url("https://example.com/a/b").expect("base");
		let relative = redirect_next(&base, "../c", 0).expect("relative");
		assert_eq!(relative.as_str(), "https://example.com/c");
		let absolute = redirect_next(&base, "https://other.example/x", 4).expect("absolute");
		assert_eq!(absolute.as_str(), "https://other.example/x");
		let error =
			redirect_next(&base, "https://other.example/x", MAX_REDIRECTS).expect_err("redirect cap");
		assert_eq!(error.code, ErrorCode::Network);
		assert!(error.message.contains("maximum redirects"), "{}", error.message);
		let error = redirect_next(&base, "file:///etc/passwd", 0).expect_err("file scheme");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		let error =
			redirect_next(&base, "https://user:pass@evil.example/", 0).expect_err("credentials");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(redirect_next(&base, "", 0).is_err());
		for code in [301u16, 302, 303, 307, 308] {
			assert!(is_redirect_status(code), "{code}");
		}
		for code in [200u16, 300, 304, 305, 306, 400, 500] {
			assert!(!is_redirect_status(code), "{code}");
		}
	}

	#[tokio::test]
	async fn blocked_loopback_port_rejects_router_even_when_allow_local() {
		let fetch = GatewayWebFetch::new()
			.with_allow_local(true)
			.with_blocked_loopback_port(8199);
		assert_eq!(fetch.blocked_loopback_port(), Some(8199));
		for raw in [
			"http://127.0.0.1:8199/v1/embeddings",
			"http://[::1]:8199/x",
			"http://localhost:8199/x",
			"http://0.0.0.0:8199/x",
			"http://[::ffff:127.0.0.1]:8199/x",
			"http://[::127.0.0.1]:8199/x",
			"http://[::ffff:0:127.0.0.1]:8199/x",
		] {
			let url = parse_fetch_url(raw).expect("parse url");
			let error = resolve_hop(&url, fetch.allow_local(), fetch.blocked_loopback_port())
				.await
				.expect_err("router loopback port must be blocked");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "{raw}: {}", error.message);
			assert!(error.message.contains("blocked non-public address"), "{raw}: {}", error.message);
		}
		// Other loopback ports stay reachable when allow_local is set.
		for raw in ["http://127.0.0.1:11434/x", "http://localhost:11434/x"] {
			let url = parse_fetch_url(raw).expect("parse url");
			assert!(
				resolve_hop(&url, fetch.allow_local(), fetch.blocked_loopback_port())
					.await
					.expect("non-router loopback port must be allowed")
					.is_none(),
				"{raw}"
			);
		}
		// localhost still rejects loudly when allow_local is off and on
		// the blocked router port below.
		let url = parse_fetch_url("http://localhost:11434/x").expect("parse url");
		assert!(resolve_hop(&url, false, None).await.is_err(), "strict mode must block localhost");
		// Without a blocked port, the same router URL is allowed under
		// allow_local (proves the gate above is what rejects it).
		let plain = GatewayWebFetch::new().with_allow_local(true);
		assert_eq!(plain.blocked_loopback_port(), None);
		let url = parse_fetch_url("http://127.0.0.1:8199/v1/embeddings").expect("parse url");
		assert!(
			resolve_hop(&url, plain.allow_local(), plain.blocked_loopback_port())
				.await
				.expect("no blocked port configured")
				.is_none()
		);
		// Router endpoint port extraction for bridge wiring.
		assert_eq!(router_port_from_url("http://127.0.0.1:8199/v1"), Some(8199));
		assert_eq!(router_port_from_url("https://[::1]:8299/x"), Some(8299));
		assert_eq!(router_port_from_url("http://example.com/"), None);
		assert_eq!(router_port_from_url("ftp://127.0.0.1:8199/"), None);
		assert_eq!(router_port_from_url("not a url"), None);
	}

	#[test]
	fn content_type_helper_detects_html_primary_type() {
		assert_eq!(primary_content_type("text/html; charset=utf-8"), "text/html");
		assert_eq!(
			primary_content_type("Application/XHTML+XML;charset=UTF-8"),
			"application/xhtml+xml"
		);
		assert!(is_html_content_type("text/html"));
		assert!(is_html_content_type("application/xhtml+xml"));
		assert!(!is_html_content_type("application/json"));
		assert!(!is_html_content_type("text/plain"));
	}
}
