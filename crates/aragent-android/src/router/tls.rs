//! Unified TLS and HTTP client configuration for `rustls` + `ring`.
//!
//! Ported from `crates/pi-agent/src/tls.rs` so the router adapter reuses the
//! same provider/trust-anchor setup instead of duplicating it:
//! 1. Install ring as the default crypto provider.
//! 2. Preconfigure a rustls client with the platform/system CA trust anchors
//!    (PEM bundles, `SSL_CERT_FILE`/`SSL_CERT_DIR`, and Android's DER system CA
//!    directories), preserving strict certificate and hostname verification on
//!    standalone Android (Termux/bionic) and headless Unix. Mozilla
//!    `webpki-roots` (including name constraints such as TUBITAK .tr) is used
//!    only as a fallback when no platform CA certificate is usable.

use std::sync::LazyLock;

static PROVIDER_INSTALLED: LazyLock<()> = LazyLock::new(|| {
	let _ = rustls::crypto::ring::default_provider().install_default();
});

/// Ensures ring crypto provider installed as process-wide default.
///
/// Safe to call concurrently from any thread; idempotent.
pub(crate) fn ensure_crypto_provider() {
	let _ = *PROVIDER_INSTALLED;
}

/// Builds a root store from platform-provided certificates (DER), falling
/// back to Mozilla `webpki-roots` only when the system yields no usable
/// trust anchor. Returns the store plus whether the fallback was used.
fn root_store_from_native(
	native_certs: impl IntoIterator<Item = Vec<u8>>,
) -> (rustls::RootCertStore, bool) {
	let mut root_store = rustls::RootCertStore::empty();
	let certs: Vec<rustls::pki_types::CertificateDer<'static>> = native_certs
		.into_iter()
		.map(rustls::pki_types::CertificateDer::from)
		.collect();
	let (added, ignored) = root_store.add_parsable_certificates(certs);
	if ignored > 0 {
		tracing::warn!(ignored, "platform CA root certificates were ignored");
	}
	if added > 0 {
		return (root_store, false);
	}
	root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
	(root_store, true)
}

/// Decodes every `-----BEGIN CERTIFICATE-----` block in a PEM bundle to
/// DER bytes; malformed blocks are skipped.
fn pem_certificates(bytes: &[u8]) -> Vec<Vec<u8>> {
	let Ok(text) = std::str::from_utf8(bytes) else {
		return Vec::new();
	};
	let mut out = Vec::new();
	let mut inside = false;
	let mut body = String::new();
	for line in text.lines() {
		let line = line.trim();
		if line.starts_with("-----BEGIN CERTIFICATE-----") {
			inside = true;
			body.clear();
		} else if line.starts_with("-----END CERTIFICATE-----") {
			if inside && let Ok(der) = aragent_engine::decode_base64(&body) {
				out.push(der);
			}
			inside = false;
			body.clear();
		} else if inside {
			body.push_str(line);
		}
	}
	out
}

/// Loads platform/system trust anchors: PEM bundles and DER files from the
/// platform CA locations, plus `SSL_CERT_FILE`/`SSL_CERT_DIR`. On Android
/// (Termux and the app) the system CA directories are DER files; the
/// Java-side `rustls-platform-verifier` store needs an Android Context/AAR
/// that this standalone library does not bundle, so the system CA files are
/// read directly with rustls' own parser.
fn load_platform_certs() -> Vec<Vec<u8>> {
	let mut out: Vec<Vec<u8>> = Vec::new();
	let mut files: Vec<std::path::PathBuf> = vec![
		"/etc/ssl/certs/ca-certificates.crt".into(),
		"/etc/pki/tls/certs/ca-bundle.crt".into(),
		"/etc/ssl/cert.pem".into(),
		"/system/etc/security/cacerts.crt".into(),
	];
	if let Ok(prefix) = std::env::var("PREFIX") {
		files.push(format!("{prefix}/etc/tls/cert.pem").into());
		files.push(format!("{prefix}/etc/ssl/certs/ca-certificates.crt").into());
	}
	if let Ok(file) = std::env::var("SSL_CERT_FILE") {
		files.push(file.into());
	}
	let mut dirs: Vec<std::path::PathBuf> = vec![
		"/apex/com.android.conscrypt/cacerts".into(),
		"/system/etc/security/cacerts".into(),
		"/data/misc/user/0/cacerts-added".into(),
	];
	if let Ok(dir) = std::env::var("SSL_CERT_DIR") {
		dirs.push(dir.into());
	}
	for file in files {
		let Ok(bytes) = std::fs::read(&file) else {
			continue;
		};
		if bytes.starts_with(b"-----BEGIN") {
			out.extend(pem_certificates(&bytes));
		} else if !bytes.is_empty() {
			out.push(bytes);
		}
	}
	for dir in dirs {
		let Ok(entries) = std::fs::read_dir(dir) else {
			continue;
		};
		for entry in entries.flatten() {
			let Ok(bytes) = std::fs::read(entry.path()) else {
				continue;
			};
			if bytes.starts_with(b"-----BEGIN") {
				out.extend(pem_certificates(&bytes));
			} else if !bytes.is_empty() {
				out.push(bytes);
			}
		}
	}
	out
}

static SHARED_TLS_CONFIG: LazyLock<rustls::ClientConfig> = LazyLock::new(|| {
	ensure_crypto_provider();
	let platform = load_platform_certs();
	let (root_store, used_webpki_fallback) = root_store_from_native(platform);
	if used_webpki_fallback {
		tracing::warn!("no usable platform CA certificates loaded; falling back to webpki-roots");
	} else {
		tracing::debug!(roots = root_store.len(), "TLS trust anchors loaded from platform CA store");
	}
	let mut config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
		rustls::crypto::ring::default_provider(),
	))
	.with_safe_default_protocol_versions()
	.expect("safe default TLS versions")
	.with_root_certificates(root_store)
	.with_no_client_auth();
	config.alpn_protocols = vec![b"http/1.1".to_vec()];
	config
});

/// Returns clone of preconfigured rustls client config using the platform
/// CA store (webpki-roots fallback when no system roots are usable).
#[must_use]
pub(crate) fn shared_rustls_config() -> rustls::ClientConfig {
	SHARED_TLS_CONFIG.clone()
}

/// Creates a `reqwest::ClientBuilder` configured with ring crypto provider
/// and the shared platform CA trust store (Mozilla WebPKI roots as fallback,
/// preserving name constraints such as TUBITAK .tr). TLS certificate and
/// hostname verification stay strictly enabled.
#[must_use]
pub(crate) fn remote_client_builder() -> reqwest::ClientBuilder {
	ensure_crypto_provider();
	reqwest::Client::builder()
		.use_preconfigured_tls(shared_rustls_config())
		.redirect(reqwest::redirect::Policy::none())
}

/// Loopback-only client shape shared by the router gateway and web
/// search: no proxy, no redirects. Timeouts stay with callers
/// (connect vs per-request).
#[must_use]
pub(crate) fn loopback_client_builder() -> reqwest::ClientBuilder {
	remote_client_builder().no_proxy()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_tubitak_trust_anchor_has_name_constraint() {
		let tubitak = webpki_roots::TLS_SERVER_ROOTS
			.iter()
			.find(|ta| ta.subject.as_ref().windows(7).any(|w| w == b"TUBITAK"))
			.expect("TUBITAK root must be present in trust anchors");
		assert!(tubitak.name_constraints.is_some(), "TUBITAK root must retain name constraints");
		let nc = tubitak.name_constraints.as_ref().unwrap().as_ref();
		assert!(nc.windows(3).any(|w| w == b".tr"), "TUBITAK root must be constrained to .tr");
	}

	#[test]
	fn pem_bundle_decodes_certificate_blocks_and_skips_garbage() {
		let bundle = b"noise\n-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nnot-base64!!\n-----END CERTIFICATE-----\n";
		let certs = pem_certificates(bundle);
		assert_eq!(certs, vec![vec![1, 2, 3]], "valid PEM block decoded, malformed skipped");
		assert!(pem_certificates(b"not a pem").is_empty());
	}

	#[test]
	fn empty_platform_store_falls_back_to_webpki_roots() {
		let (store, fallback) = root_store_from_native(Vec::<Vec<u8>>::new());
		assert!(fallback, "no platform roots must fall back");
		assert!(
			store.len() >= webpki_roots::TLS_SERVER_ROOTS.len(),
			"webpki anchors populated on fallback"
		);
	}

	#[test]
	fn invalid_platform_certs_still_fall_back_instead_of_trusting_nothing() {
		let (store, fallback) =
			root_store_from_native(vec![b"not-a-certificate".to_vec(), Vec::new()]);
		assert!(fallback, "unparsable platform certs trigger webpki fallback");
		assert!(!store.is_empty());
	}

	#[test]
	fn shared_config_has_usable_trust_anchors() {
		let config = shared_rustls_config();
		assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
		let client = reqwest::Client::builder()
			.use_preconfigured_tls(config)
			.build();
		assert!(client.is_ok(), "shared config builds a client");
	}

	#[test]
	fn test_tls_client_builder_construction_and_alpn() {
		ensure_crypto_provider();
		let config = shared_rustls_config();
		assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()], "ALPN must be HTTP/1.1 only");
		let client = remote_client_builder().build();
		assert!(client.is_ok(), "Client build must succeed with ring + preconfigured TLS");
	}

	#[tokio::test]
	async fn remote_client_does_not_follow_redirects() {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
			.await
			.expect("bind redirect server");
		let addr = listener.local_addr().expect("local addr");
		let server = tokio::spawn(async move {
			let (mut socket, _) = listener.accept().await.expect("accept");
			let mut buf = [0u8; 512];
			let _ = socket.read(&mut buf).await;
			let response = concat!(
				"HTTP/1.1 302 Found\r\n",
				"Location: http://127.0.0.1:1/redirected\r\n",
				"Content-Length: 0\r\n",
				"Connection: close\r\n\r\n"
			);
			let _ = socket.write_all(response.as_bytes()).await;
		});
		let client = remote_client_builder()
			.no_proxy()
			.build()
			.expect("remote client");
		let response = client
			.get(format!("http://{addr}/start"))
			.send()
			.await
			.expect("redirect response");
		assert_eq!(
			response.status(),
			reqwest::StatusCode::FOUND,
			"remote client must not follow redirects"
		);
		server.abort();
	}
}
