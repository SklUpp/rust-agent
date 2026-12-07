// Package main embeds CLIProxyAPI v8 behind a C ABI / JNI surface for the
// Android APK. This file holds the platform-neutral half of the network
// bootstrap; ca_android.go wires it to Android's trust store and resolver.
package main

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"os"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/x509roots/fallback/bundle"
)

// platformBootstrap prepares process-wide outbound HTTP. It is a no-op unless
// ca_android.go claims it (Android trust store + Bionic DNS expectations).
var platformBootstrap = func() error { return nil }

var (
	certPoolOnce  sync.Once
	certPool      *x509.CertPool
	certPoolMu    sync.RWMutex
	certPoolState CertPoolInfo

	transportMu  sync.Mutex
	pristineOnce sync.Once
	pristineBase *http.Transport
	pristineDial dialFunc
)

// CertPoolInfo reports what the Android trust-store loader found, so callers
// (RouterStatus, tests, logcat) can tell a healthy system store from the
// embedded-root fallback.
type CertPoolInfo struct {
	LoadedCerts  int
	UsedFallback bool
}

// certPoolFromDirs parses every PEM certificate in the given hashed-certificate
// directories (the layout Android uses under /system/etc/security/cacerts and
// the Conscrypt APEX). Unreadable or malformed files are skipped: Android
// images differ, and one bad anchor must not disable TLS.
//
// When no anchor loads, the embedded Mozilla roots take over so the router can
// still reach providers on images where the CA store is missing (e.g. unit
// tests, stripped system images).
func certPoolFromDirs(dirs []string) (*x509.CertPool, CertPoolInfo) {
	pool := x509.NewCertPool()
	info := CertPoolInfo{}
	for _, dir := range dirs {
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, entry := range entries {
			name := entry.Name()
			if entry.IsDir() || strings.HasPrefix(name, ".") {
				continue
			}
			pem, err := os.ReadFile(dir + "/" + name)
			if err != nil {
				continue
			}
			if pool.AppendCertsFromPEM(pem) {
				info.LoadedCerts++
			}
		}
	}
	if info.LoadedCerts == 0 {
		info.UsedFallback = true
		info.LoadedCerts = addFallbackRoots(pool)
	}
	return pool, info
}

// addFallbackRoots copies the embedded Mozilla trust bundle into pool.
func addFallbackRoots(pool *x509.CertPool) int {
	added := 0
	for root := range bundle.Roots() {
		cert, err := x509.ParseCertificate(root.Certificate)
		if err != nil {
			continue
		}
		if root.Constraint == nil {
			pool.AddCert(cert)
		} else {
			pool.AddCertWithConstraint(cert, root.Constraint)
		}
		added++
	}
	return added
}

// systemCertPool returns the process trust pool, loading it once. The pool is
// shared by every cloned transport, so CLIProxyAPI clients and our own checks
// verify against the same anchors.
func systemCertPool(dirs []string) *x509.CertPool {
	certPoolOnce.Do(func() {
		pool, info := certPoolFromDirs(dirs)
		certPool = pool
		certPoolMu.Lock()
		certPoolState = info
		certPoolMu.Unlock()
	})
	return certPool
}

// certPoolSnapshot reports the loaded-cert summary without racing a reload of
// the (once-only) pool.
func certPoolSnapshot() CertPoolInfo {
	certPoolMu.RLock()
	defer certPoolMu.RUnlock()
	return certPoolState
}

type dialFunc func(ctx context.Context, network, address string) (net.Conn, error)

func isDNSFailure(err error) bool {
	var dnsErr *net.DNSError
	return errors.As(err, &dnsErr) && !dnsErr.IsTimeout
}

// dialWithFallback keeps the primary dialer (Bionic getaddrinfo via netd when
// built with CGO_ENABLED=1) authoritative and only retries through the fallback
// dialer when name resolution itself failed. IP literals and non-DNS errors are
// never retried, so a refused connection cannot silently take a second path.
func dialWithFallback(primary, fallback dialFunc) dialFunc {
	if fallback == nil {
		return primary
	}
	return func(ctx context.Context, network, address string) (net.Conn, error) {
		conn, err := primary(ctx, network, address)
		if err == nil || !isDNSFailure(err) || isIPLiteral(address) {
			return conn, err
		}
		return fallback(ctx, network, address)
	}
}

func isIPLiteral(address string) bool {
	host, _, err := net.SplitHostPort(address)
	if err != nil {
		host = address
	}
	return net.ParseIP(host) != nil
}

// newFallbackDialer dials hostnames through a Go resolver pinned to the given
// DNS servers. Used only when the platform resolver fails; see dialWithFallback.
func newFallbackDialer(servers []string) dialFunc {
	if len(servers) == 0 {
		return nil
	}
	resolver := &net.Resolver{
		PreferGo:     true,
		StrictErrors: true,
		Dial: func(ctx context.Context, network, _ string) (net.Conn, error) {
			var dialer net.Dialer
			var lastErr error
			for _, server := range servers {
				conn, err := dialer.DialContext(ctx, network, withDefaultPort(server, "53"))
				if err == nil {
					return conn, nil
				}
				lastErr = err
			}
			if lastErr == nil {
				lastErr = fmt.Errorf("no fallback DNS servers configured")
			}
			return nil, lastErr
		},
	}
	dialer := &net.Dialer{Resolver: resolver, Timeout: 30 * time.Second}
	return dialer.DialContext
}

func withDefaultPort(address, port string) string {
	if _, _, err := net.SplitHostPort(address); err == nil {
		return address
	}
	if strings.HasPrefix(address, "[") && strings.HasSuffix(address, "]") {
		return address + ":" + port
	}
	if strings.Count(address, ":") > 1 { // bare IPv6
		return net.JoinHostPort(address, port)
	}
	return address + ":" + port
}

// installHTTPTransport swaps in a transport that trusts the Android root pool
// and, when fallbackDNS is non-empty, retries DNS failures against those
// servers. Every CLIProxyAPI client clones http.DefaultTransport, so this is
// the single injection point; non-*http.Transport values are left alone because
// upstream refuses to override a custom RoundTripper anyway.
//
// Each call clones the transport captured at first use, never the previously
// installed one, so repeated bootstrap calls cannot stack dialer wrappers.
func installHTTPTransport(pool *x509.CertPool, fallbackDNS []string) error {
	transportMu.Lock()
	defer transportMu.Unlock()

	base, dial := pristineDefaultTransport()
	if base == nil {
		return fmt.Errorf("http.DefaultTransport is not *http.Transport; cannot install trust pool")
	}
	transport := base.Clone()
	tlsConfig := transport.TLSClientConfig
	if tlsConfig == nil {
		tlsConfig = &tls.Config{MinVersion: tls.VersionTLS12}
	} else {
		tlsConfig = tlsConfig.Clone()
	}
	tlsConfig.RootCAs = pool
	transport.TLSClientConfig = tlsConfig
	transport.DialContext = dialWithFallback(dial, newFallbackDialer(fallbackDNS))
	http.DefaultTransport = transport
	return nil
}

// pristineDefaultTransport captures the process transport once, before the first
// install replaces it. Done channels and stacks rely on this being stable.
func pristineDefaultTransport() (*http.Transport, dialFunc) {
	pristineOnce.Do(func() {
		if transport, ok := http.DefaultTransport.(*http.Transport); ok && transport != nil {
			pristineBase = transport
		}
		if pristineBase != nil && pristineBase.DialContext != nil {
			pristineDial = pristineBase.DialContext
			return
		}
		var dialer net.Dialer
		pristineDial = dialer.DialContext
	})
	return pristineBase, pristineDial
}

// parseDNSServers accepts a comma/space separated list of IP addresses or
// IP:port entries and drops duplicates. Hostnames are rejected on purpose: the
// fallback resolver must not need DNS to find DNS.
func parseDNSServers(list string) []string {
	fields := strings.FieldsFunc(list, func(r rune) bool {
		return r == ',' || r == ' ' || r == '\t' || r == '\n'
	})
	seen := make(map[string]struct{}, len(fields))
	servers := make([]string, 0, len(fields))
	for _, field := range fields {
		server, ok := parseDNSServer(field)
		if !ok {
			continue
		}
		if _, dup := seen[server]; dup {
			continue
		}
		seen[server] = struct{}{}
		servers = append(servers, server)
	}
	return servers
}

func parseDNSServer(field string) (string, bool) {
	field = strings.TrimSpace(field)
	if addr, err := netip.ParseAddr(field); err == nil {
		return net.JoinHostPort(addr.String(), "53"), true
	}
	host, port, err := net.SplitHostPort(field)
	if err != nil || port == "" {
		return "", false
	}
	for _, r := range port {
		if r < '0' || r > '9' {
			return "", false
		}
	}
	addr, err := netip.ParseAddr(host)
	if err != nil || !addr.IsValid() {
		return "", false
	}
	return net.JoinHostPort(addr.String(), port), true
}

// Environment overrides shared with the C ABI/JNI layer. They are plain strings
// (not a config surface) so the Kotlin host can set them per launch.
const (
	// envAndroidCertDirs overrides the Android trust-anchor directories; tests
	// and OEM images use it, apps do not.
	envAndroidCertDirs = "ROUTER_ANDROID_CERT_DIRS"
	// envAndroidFallbackDNS carries the optional fallback resolver list that the
	// host app derives from ConnectivityManager/LinkProperties. Empty means
	// "Bionic netd only", which is the default and preferred configuration.
	envAndroidFallbackDNS = "ROUTER_ANDROID_FALLBACK_DNS"
)
