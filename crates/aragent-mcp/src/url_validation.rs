//! SSRF policy for MCP server URLs (streamable HTTP).
//!
//! Two layers: this module classifies URL literals/hostnames
//! syntactically, and the transport's validating resolver
//! (`transport::ValidatingResolver`) re-checks every *resolved*
//! socket address at connect time — including on redirect hops,
//! which reuse the same HTTP client — so a public hostname that
//! resolves to a loopback/private/metadata address is rejected
//! (DNS-rebinding defence). Resolution failure is fail-closed.
//!
//! Defaults are fail-closed: loopback requires an explicit opt-in
//! (`allow_loopback`), plain HTTP requires `allow_insecure_http`,
//! and private / link-local / cloud-metadata / non-routable targets
//! are always rejected.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use url::{Host, Url};

/// Ports blocked by default on top of the address-class rules:
/// infrastructure services an MCP endpoint never needs (SSH, Telnet,
/// SMTP, Docker daemons, databases, caches, search clusters).
/// Loopback dev servers conventionally use 3000/8000/8080/9000, which
/// stay allowed when loopback is opted in.
pub const DEFAULT_BLOCKED_PORTS: &[u16] =
	&[22, 23, 25, 2375, 2376, 3306, 5432, 6379, 9200, 11211, 27017];

/// URL acceptance policy for MCP endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlPolicy {
	/// Allow loopback targets (`127.0.0.0/8`, `::1`, `localhost`).
	/// Plain HTTP is accepted for loopback when this is set.
	pub allow_loopback:      bool,
	/// Allow plain HTTP to non-loopback hosts. Default false:
	/// remote MCP endpoints must use HTTPS.
	pub allow_insecure_http: bool,
	/// Additional blocked ports (checked against the effective port,
	/// including scheme defaults).
	pub blocked_ports:       Vec<u16>,
}

impl Default for UrlPolicy {
	fn default() -> Self {
		Self {
			allow_loopback:      false,
			allow_insecure_http: false,
			blocked_ports:       DEFAULT_BLOCKED_PORTS.to_vec(),
		}
	}
}

impl UrlPolicy {
	/// Policy for a local development server: loopback allowed
	/// (including plain HTTP), remote hosts still require HTTPS.
	pub fn allow_loopback_dev() -> Self {
		Self { allow_loopback: true, ..Self::default() }
	}
}

/// Why a URL was rejected. Messages never echo credentials or query
/// strings from the URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlValidationError {
	#[error("invalid URL: {0}")]
	InvalidUrl(String),
	#[error("unsupported URL scheme (only http/https)")]
	UnsupportedScheme,
	#[error("URL has no host")]
	MissingHost,
	#[error("URLs with embedded credentials (userinfo) are rejected; use token_env/Keystore")]
	UserinfoRejected,
	#[error("loopback target rejected (allow_loopback is off)")]
	LoopbackNotAllowed,
	#[error("private address target rejected")]
	PrivateAddressRejected,
	#[error("link-local target rejected")]
	LinkLocalRejected,
	#[error("cloud metadata target rejected")]
	MetadataRejected,
	#[error("non-routable/reserved address target rejected")]
	NonRoutableRejected,
	#[error("single-label hostnames are rejected (use an FQDN or loopback IP)")]
	SingleLabelHostRejected,
	#[error("plain HTTP to a non-loopback host rejected (allow_insecure_http is off)")]
	InsecureHttpRejected,
	#[error("port {0} is blocked by policy")]
	BlockedPort(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostClass {
	Loopback,
	Private,
	LinkLocal,
	Metadata,
	NonRoutable,
	Public,
}

fn classify_ipv4(ip: Ipv4Addr) -> HostClass {
	if ip == Ipv4Addr::BROADCAST || ip.is_unspecified() {
		return HostClass::NonRoutable;
	}
	if ip.is_loopback() {
		return HostClass::Loopback;
	}
	// Cloud instance metadata endpoints in link-local/shared space.
	if ip == Ipv4Addr::new(169, 254, 169, 254) || ip == Ipv4Addr::new(100, 100, 100, 200) {
		return HostClass::Metadata;
	}
	if ip.is_private() {
		return HostClass::Private;
	}
	if ip.is_link_local() {
		return HostClass::LinkLocal;
	}
	let o = ip.octets();
	// 0.0.0.0/8 "this host on this network" (only 0.0.0.0 itself is
	// is_unspecified; the rest is non-routable), 100.64.0.0/10 shared
	// address space (CGNAT; also used for provider metadata),
	// 192.0.0.0/24 protocol assignments, 198.18.0.0/15 benchmarking,
	// 240.0.0.0/4 reserved.
	if o[0] == 0
		|| (o[0] == 100 && (64..=127).contains(&o[1]))
		|| (o[0] == 192 && o[1] == 0 && o[2] == 0)
		|| (o[0] == 198 && (18..=19).contains(&o[1]))
		|| o[0] >= 240
	{
		return HostClass::NonRoutable;
	}
	if ip.is_multicast() || ip.is_documentation() {
		return HostClass::NonRoutable;
	}
	HostClass::Public
}

fn embedded_ipv4_class(segments: &[u16; 8]) -> Option<HostClass> {
	// IPv4-mapped ::ffff:a.b.c.d, deprecated compatible ::a.b.c.d
	// (including ::0.0.x.y / ::0.1.x.y), and IPv4-translated SIIT
	// ::ffff:0:a.b.c.d. Classify the embedded IPv4 endpoint so a
	// private/loopback/metadata v4 cannot slip through an IPv6 literal.
	let mapped = segments[..6] == [0, 0, 0, 0, 0, 0xffff];
	let compatible = segments[..6] == [0, 0, 0, 0, 0, 0];
	let siit = segments[..6] == [0, 0, 0, 0, 0xffff, 0];
	if mapped || compatible || siit {
		let ip = Ipv4Addr::new(
			(segments[6] >> 8) as u8,
			(segments[6] & 0xff) as u8,
			(segments[7] >> 8) as u8,
			(segments[7] & 0xff) as u8,
		);
		return Some(classify_ipv4(ip));
	}
	// 6to4 2002::/16 embeds the v4 endpoint in the next 32 bits.
	if segments[0] == 0x2002 {
		let ip = Ipv4Addr::new(
			(segments[1] >> 8) as u8,
			(segments[1] & 0xff) as u8,
			(segments[2] >> 8) as u8,
			(segments[2] & 0xff) as u8,
		);
		return Some(classify_ipv4(ip));
	}
	None
}

fn classify_ipv6(ip: Ipv6Addr) -> HostClass {
	let segments = ip.segments();
	if ip.is_unspecified() || ip.is_multicast() || (segments[0] == 0x2001 && segments[1] == 0x0db8) {
		return HostClass::NonRoutable;
	}
	if ip.is_loopback() {
		return HostClass::Loopback;
	}
	if let Some(class) = embedded_ipv4_class(&segments) {
		return class;
	}
	if ip.is_unique_local() {
		return HostClass::Private;
	}
	if ip.is_unicast_link_local() {
		return HostClass::LinkLocal;
	}
	// Deprecated site-local fec0::/10: never a public endpoint.
	if (segments[0] & 0xffc0) == 0xfec0 {
		return HostClass::NonRoutable;
	}
	// 100::/64 discard-only prefix.
	if segments[0] == 0x0100 && segments[1] == 0 && segments[2] == 0 && segments[3] == 0 {
		return HostClass::NonRoutable;
	}
	// NAT64 well-known prefix 64:ff9b::/96: embeds an IPv4 endpoint in
	// the low 32 bits; classify by the embedded address.
	if segments[..3] == [0x0064, 0xff9b, 0x0001] {
		// Local-use NAT64 64:ff9b:1::/48 (RFC 8215): non-routable site
		// translation prefix, never a direct endpoint.
		return HostClass::NonRoutable;
	}
	if segments[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
		let ip = Ipv4Addr::new(
			(segments[6] >> 8) as u8,
			(segments[6] & 0xff) as u8,
			(segments[7] >> 8) as u8,
			(segments[7] & 0xff) as u8,
		);
		return classify_ipv4(ip);
	}
	// Teredo 2001::/32 tunneling prefix: never a direct MCP endpoint.
	if segments[0] == 0x2001 {
		// Teredo 2001::/32, benchmarking 2001:2::/48, ORCHID
		// 2001:10::/28, and ORCHIDv2 2001:20::/28 are never public
		// MCP endpoints (parity with Android web_fetch).
		if segments[1] == 0 {
			return HostClass::NonRoutable;
		}
		if segments[1] == 0x0002 && segments[2] == 0 {
			return HostClass::NonRoutable;
		}
		if (segments[1] & 0xfff0) == 0x0010 || (segments[1] & 0xfff0) == 0x0020 {
			return HostClass::NonRoutable;
		}
	}
	HostClass::Public
}

fn reject_for_class(class: HostClass) -> UrlValidationError {
	match class {
		HostClass::Private => UrlValidationError::PrivateAddressRejected,
		HostClass::LinkLocal => UrlValidationError::LinkLocalRejected,
		HostClass::Metadata => UrlValidationError::MetadataRejected,
		_ => UrlValidationError::NonRoutableRejected,
	}
}

/// Validate a parsed URL against `policy`.
pub fn validate_url(url: &Url, policy: &UrlPolicy) -> Result<(), UrlValidationError> {
	let scheme = url.scheme();
	if scheme != "https" && scheme != "http" {
		return Err(UrlValidationError::UnsupportedScheme);
	}
	if !url.username().is_empty() || url.password().is_some() {
		return Err(UrlValidationError::UserinfoRejected);
	}
	let host = url.host().ok_or(UrlValidationError::MissingHost)?;
	if let Some(port) = url.port_or_known_default() {
		if policy.blocked_ports.contains(&port) {
			return Err(UrlValidationError::BlockedPort(port));
		}
	}

	// `url.host()` (not `host_str()`) so IPv6 literals arrive as
	// parsed addresses instead of bracketed strings.
	match host {
		Host::Ipv4(v4) => return check_ip_class(classify_ipv4(v4), scheme, policy),
		Host::Ipv6(v6) => return check_ip_class(classify_ipv6(v6), scheme, policy),
		Host::Domain(domain) => {
			return check_hostname(domain, scheme, policy);
		},
	}
}

fn check_ip_class(
	class: HostClass,
	scheme: &str,
	policy: &UrlPolicy,
) -> Result<(), UrlValidationError> {
	match class {
		HostClass::Public => {
			if scheme == "http" && !policy.allow_insecure_http {
				Err(UrlValidationError::InsecureHttpRejected)
			} else {
				Ok(())
			}
		},
		HostClass::Loopback => {
			if policy.allow_loopback {
				Ok(())
			} else {
				Err(UrlValidationError::LoopbackNotAllowed)
			}
		},
		other => Err(reject_for_class(other)),
	}
}

fn check_hostname(host: &str, scheme: &str, policy: &UrlPolicy) -> Result<(), UrlValidationError> {
	// Normalize the FQDN root dot (`localhost.`, `example.com.`):
	// it must not bypass the loopback/metadata name checks below.
	let host_lower = host.trim_end_matches('.').to_ascii_lowercase();
	if host_lower == "localhost" || host_lower.ends_with(".localhost") {
		return if policy.allow_loopback {
			Ok(())
		} else {
			Err(UrlValidationError::LoopbackNotAllowed)
		};
	}
	if host_lower == "metadata.google.internal"
		|| host_lower == "metadata"
		|| host_lower == "instance-data"
	{
		return Err(UrlValidationError::MetadataRejected);
	}
	if !host_lower.contains('.') {
		return Err(UrlValidationError::SingleLabelHostRejected);
	}
	if scheme == "http" && !policy.allow_insecure_http {
		return Err(UrlValidationError::InsecureHttpRejected);
	}
	Ok(())
}

/// Validate one resolved socket address against the policy (used by
/// the transport's validating resolver for DNS results and every
/// redirect hop). Loopback requires `allow_loopback`; private,
/// link-local, metadata, and non-routable classes are always
/// rejected; public addresses pass.
pub fn validate_resolved_addr(ip: IpAddr, policy: &UrlPolicy) -> Result<(), UrlValidationError> {
	let class = match ip {
		IpAddr::V4(v4) => classify_ipv4(v4),
		IpAddr::V6(v6) => classify_ipv6(v6),
	};
	match class {
		HostClass::Public => Ok(()),
		HostClass::Loopback => {
			if policy.allow_loopback {
				Ok(())
			} else {
				Err(UrlValidationError::LoopbackNotAllowed)
			}
		},
		other => Err(reject_for_class(other)),
	}
}

/// Validate a whole resolution result: empty is an error, and every
/// address must pass (fail-closed — a mixed public/private answer
/// is treated as hostile).
pub fn validate_resolved_addrs(
	addrs: &[SocketAddr],
	policy: &UrlPolicy,
) -> Result<(), UrlValidationError> {
	if addrs.is_empty() {
		return Err(UrlValidationError::NonRoutableRejected);
	}
	for addr in addrs {
		validate_resolved_addr(addr.ip(), policy)?;
	}
	Ok(())
}

/// Parse and validate a server URL string.
pub fn validate_server_url(raw: &str, policy: &UrlPolicy) -> Result<Url, UrlValidationError> {
	let url = Url::parse(raw).map_err(|e| UrlValidationError::InvalidUrl(e.to_string()))?;
	validate_url(&url, policy)?;
	Ok(url)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn check(raw: &str, policy: &UrlPolicy) -> Result<(), UrlValidationError> {
		validate_server_url(raw, policy).map(|_| ())
	}

	#[test]
	fn public_https_allowed_http_requires_opt_in() {
		let strict = UrlPolicy::default();
		assert!(check("https://mcp.example.com/mcp", &strict).is_ok());
		assert_eq!(
			check("http://mcp.example.com/mcp", &strict),
			Err(UrlValidationError::InsecureHttpRejected)
		);
		let lax = UrlPolicy { allow_insecure_http: true, ..UrlPolicy::default() };
		assert!(check("http://mcp.example.com/mcp", &lax).is_ok());
		assert!(check("https://93.184.216.34/mcp", &strict).is_ok());
	}

	#[test]
	fn loopback_requires_opt_in_and_blocks_sensitive_ports() {
		let strict = UrlPolicy::default();
		assert_eq!(
			check("http://127.0.0.1:8000/mcp", &strict),
			Err(UrlValidationError::LoopbackNotAllowed)
		);
		assert_eq!(
			check("http://localhost:8000/mcp", &strict),
			Err(UrlValidationError::LoopbackNotAllowed)
		);
		let dev = UrlPolicy::allow_loopback_dev();
		assert!(check("http://127.0.0.1:8000/mcp", &dev).is_ok());
		assert!(check("http://[::1]:3000/mcp", &dev).is_ok());
		assert!(check("http://localhost:8080/mcp", &dev).is_ok());
		// Explicit opt-in can still block a specific loopback port
		// (e.g. a router admin UI exposed on a loopback alias).
		let mut no_router = dev.clone();
		no_router.blocked_ports.push(8000);
		assert_eq!(
			check("http://127.0.0.1:8000/mcp", &no_router),
			Err(UrlValidationError::BlockedPort(8000))
		);
		assert_eq!(check("http://127.0.0.1:22/mcp", &dev), Err(UrlValidationError::BlockedPort(22)));
	}

	#[test]
	fn private_link_local_and_metadata_always_rejected() {
		let dev = UrlPolicy::allow_loopback_dev();
		for raw in [
			"https://192.168.1.10/mcp",
			"https://10.0.0.5/mcp",
			"https://172.16.0.9/mcp",
			"https://[fd00::1]/mcp",
		] {
			assert_eq!(check(raw, &dev), Err(UrlValidationError::PrivateAddressRejected), "{raw}");
		}
		assert_eq!(
			check("https://169.254.169.254/latest/meta-data/", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert_eq!(
			check("https://100.100.100.200/mcp", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert_eq!(
			check("https://169.254.1.1/mcp", &dev),
			Err(UrlValidationError::LinkLocalRejected)
		);
		assert_eq!(
			check("https://metadata.google.internal/mcp", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert_eq!(check("https://[fe80::1]/mcp", &dev), Err(UrlValidationError::LinkLocalRejected));
	}

	#[test]
	fn mapped_and_normalized_forms_are_classified() {
		let dev = UrlPolicy::allow_loopback_dev();
		// IPv4-mapped private address must not slip through as IPv6.
		assert_eq!(
			check("https://[::ffff:192.168.0.1]/mcp", &dev),
			Err(UrlValidationError::PrivateAddressRejected)
		);
		// WHATWG URL parsing normalizes 0x7f.1 to 127.0.0.1.
		assert!(check("http://0x7f.1:8000/mcp", &dev).is_ok());
		assert_eq!(
			check("http://0.0.0.0:8000/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
	}

	#[test]
	fn rejects_userinfo_schemes_and_single_labels() {
		let dev = UrlPolicy::allow_loopback_dev();
		assert_eq!(
			check("https://user:pass@mcp.example.com/mcp", &dev),
			Err(UrlValidationError::UserinfoRejected)
		);
		assert_eq!(
			check("ftp://mcp.example.com/mcp", &dev),
			Err(UrlValidationError::UnsupportedScheme)
		);
		assert_eq!(
			check("http://intranet/mcp", &dev),
			Err(UrlValidationError::SingleLabelHostRejected)
		);
		assert!(check("not a url", &dev).is_err());
	}

	#[test]
	fn trailing_dot_hosts_and_tunnel_ranges_classified() {
		let dev = UrlPolicy::allow_loopback_dev();
		let strict = UrlPolicy::default();
		// Trailing-dot loopback/meta names take the same path.
		assert_eq!(
			check("http://localhost.:8000/mcp", &strict),
			Err(UrlValidationError::LoopbackNotAllowed)
		);
		assert!(check("http://localhost.:8000/mcp", &dev).is_ok());
		assert_eq!(
			check("https://metadata.google.internal./mcp", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert!(check("https://mcp.example.com./mcp", &dev).is_ok());
		// 0.0.0.0/8, NAT64 (embedded loopback/private), Teredo.
		assert_eq!(
			check("http://0.1.2.3:8000/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert_eq!(
			check("https://[64:ff9b::a9fe:a9fe]/mcp", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert_eq!(
			check("https://[64:ff9b::c0a8:101]/mcp", &dev),
			Err(UrlValidationError::PrivateAddressRejected)
		);
		assert_eq!(
			check("https://[2001::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
	}

	#[test]
	fn ipv6_embedded_and_special_prefix_gaps_are_closed() {
		let dev = UrlPolicy::allow_loopback_dev();
		// ::0.0.x.y and ::0.1.x.y compatible forms used to bypass the
		// `segments[6]` filter; private/metadata embedded v4 must block.
		assert_eq!(
			check("https://[::0.0.10.1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert_eq!(
			check("https://[::0.1.169.254]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert!(check("https://[::93.184.216.34]/mcp", &dev).is_ok());
		// SIIT ::ffff:0:a.b.c.d classifies the embedded IPv4 endpoint.
		assert_eq!(
			check("https://[::ffff:0:192.168.0.1]/mcp", &dev),
			Err(UrlValidationError::PrivateAddressRejected)
		);
		assert_eq!(
			check("https://[::ffff:0:169.254.169.254]/mcp", &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		// Deprecated site-local fec0::/10 is non-routable.
		assert_eq!(
			check("https://[fec0::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		// 2001:2::/48, 2001:10::/28, 2001:20::/28 parity with web_fetch.
		assert_eq!(
			check("https://[2001:2::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert_eq!(
			check("https://[2001:10::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert_eq!(
			check("https://[2001:20::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		// /28 boundary values: 2001:10::/28 is 2001:10::..2001:1f:ffff::,
		// ORCHIDv2 2001:20::/28 is 2001:20::..2001:2f:ffff::; 2001:30:: is
		// public address space.
		assert_eq!(
			check("https://[2001:1f:ffff::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert_eq!(
			check("https://[2001:2f:ffff::1]/mcp", &dev),
			Err(UrlValidationError::NonRoutableRejected)
		);
		assert!(check("https://[2001:30::1]/mcp", &dev).is_ok());
	}

	#[test]
	fn resolved_addresses_are_classified_fail_closed() {
		use std::net::SocketAddr;

		let strict = UrlPolicy::default();
		let dev = UrlPolicy::allow_loopback_dev();
		let addr = |s: &str| s.parse::<SocketAddr>().unwrap();
		// Public passes under both policies.
		assert!(validate_resolved_addrs(&[addr("93.184.216.34:443")], &strict).is_ok());
		// Loopback resolution requires the explicit opt-in.
		assert_eq!(
			validate_resolved_addrs(&[addr("127.0.0.1:443")], &strict),
			Err(UrlValidationError::LoopbackNotAllowed)
		);
		assert!(validate_resolved_addrs(&[addr("127.0.0.1:443"), addr("[::1]:443")], &dev).is_ok());
		// Private / metadata resolutions are rejected even with loopback on,
		// and one bad address poisons the whole answer.
		assert_eq!(
			validate_resolved_addrs(&[addr("10.0.0.1:443")], &dev),
			Err(UrlValidationError::PrivateAddressRejected)
		);
		assert_eq!(
			validate_resolved_addrs(&[addr("169.254.169.254:80")], &dev),
			Err(UrlValidationError::MetadataRejected)
		);
		assert_eq!(
			validate_resolved_addrs(&[addr("93.184.216.34:443"), addr("192.168.1.1:443")], &dev),
			Err(UrlValidationError::PrivateAddressRejected)
		);
		assert!(validate_resolved_addrs(&[], &dev).is_err());
	}
}
