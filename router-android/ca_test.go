package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"math/big"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"syscall"
	"testing"
	"time"
)

func writeSelfSignedCA(t *testing.T, dir, name string) {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatalf("generate key: %v", err)
	}
	template := &x509.Certificate{
		SerialNumber:          big.NewInt(1),
		Subject:               pkix.Name{CommonName: "router-android test root"},
		NotBefore:             time.Now().Add(-time.Hour),
		NotAfter:              time.Now().Add(time.Hour),
		KeyUsage:              x509.KeyUsageCertSign | x509.KeyUsageDigitalSignature,
		BasicConstraintsValid: true,
		IsCA:                  true,
	}
	der, err := x509.CreateCertificate(rand.Reader, template, template, &key.PublicKey, key)
	if err != nil {
		t.Fatalf("create certificate: %v", err)
	}
	pemBytes := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	if err := os.WriteFile(filepath.Join(dir, name), pemBytes, 0o600); err != nil {
		t.Fatalf("write cert: %v", err)
	}
}

func TestCertPoolFromDirsLoadsHashedStore(t *testing.T) {
	dir := t.TempDir()
	writeSelfSignedCA(t, dir, "9a2f3c.0")
	if err := os.WriteFile(filepath.Join(dir, "garbage.0"), []byte("not a certificate"), 0o600); err != nil {
		t.Fatalf("write garbage: %v", err)
	}

	pool, info := certPoolFromDirs([]string{dir, filepath.Join(dir, "missing")})
	if pool == nil {
		t.Fatal("nil pool")
	}
	if info.LoadedCerts != 1 {
		t.Fatalf("LoadedCerts = %d, want 1", info.LoadedCerts)
	}
	if info.UsedFallback {
		t.Fatal("UsedFallback = true, want false when system anchors load")
	}
}

func TestCertPoolFromDirsFallsBackToEmbeddedRoots(t *testing.T) {
	pool, info := certPoolFromDirs([]string{t.TempDir()})
	if pool == nil {
		t.Fatal("nil pool")
	}
	if !info.UsedFallback {
		t.Fatal("UsedFallback = false, want true when no system anchor loads")
	}
	if info.LoadedCerts < 50 {
		t.Fatalf("LoadedCerts = %d, want the embedded bundle (>50 roots)", info.LoadedCerts)
	}
}

func TestParseDNSServersKeepsIPsOnly(t *testing.T) {
	got := parseDNSServers("1.1.1.1, 8.8.8.8:5353, 2606:4700:4700::1111, dns.google, [2606:4700:4700::1111]:53, 1.1.1.1")
	want := []string{"1.1.1.1:53", "8.8.8.8:5353", "[2606:4700:4700::1111]:53"}
	if len(got) != len(want) {
		t.Fatalf("parseDNSServers = %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("parseDNSServers = %v, want %v", got, want)
		}
	}
	if parsed := parseDNSServers(""); len(parsed) != 0 {
		t.Fatalf("empty list = %v, want none", parsed)
	}
}

func TestDialWithFallbackOnlyRetriesDNSFailures(t *testing.T) {
	primaryErr := func(err error) dialFunc {
		return func(context.Context, string, string) (net.Conn, error) { return nil, err }
	}
	dnsErr := &net.DNSError{Err: "no such host", Name: "provider.example", IsNotFound: true}

	cases := []struct {
		name         string
		primary      dialFunc
		address      string
		wantFallback bool
	}{
		{"dns failure falls back", primaryErr(dnsErr), "provider.example:443", true},
		{"refused stays fatal", primaryErr(syscall.ECONNREFUSED), "provider.example:443", false},
		{"ip literal never falls back", primaryErr(dnsErr), "127.0.0.1:8080", false},
		{"dns timeout is not retried", primaryErr(&net.DNSError{Err: "timeout", IsTimeout: true}), "provider.example:443", false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fallbackCalled := false
			fallback := func(context.Context, string, string) (net.Conn, error) {
				fallbackCalled = true
				return nil, syscall.ECONNRESET
			}
			dial := dialWithFallback(tc.primary, fallback)
			if _, err := dial(context.Background(), "tcp", tc.address); err == nil {
				t.Fatal("expected dial error")
			}
			if fallbackCalled != tc.wantFallback {
				t.Fatalf("fallback called = %v, want %v", fallbackCalled, tc.wantFallback)
			}
		})
	}
}

func TestInstallHTTPTransportKeepsDialerWithoutFallback(t *testing.T) {
	previous := http.DefaultTransport
	t.Cleanup(func() { http.DefaultTransport = previous })
	originalDial := reflect.ValueOf(previous.(*http.Transport).DialContext).Pointer()

	pool := x509.NewCertPool()
	if err := installHTTPTransport(pool, nil); err != nil {
		t.Fatalf("installHTTPTransport: %v", err)
	}
	transport, ok := http.DefaultTransport.(*http.Transport)
	if !ok {
		t.Fatalf("DefaultTransport = %T, want *http.Transport", http.DefaultTransport)
	}
	if transport.TLSClientConfig == nil || transport.TLSClientConfig.RootCAs != pool {
		t.Fatal("root pool was not installed on the default transport")
	}
	if reflect.ValueOf(transport.DialContext).Pointer() != originalDial {
		t.Fatal("DialContext replaced although no fallback DNS was configured")
	}
	if err := installHTTPTransport(pool, []string{"1.1.1.1:53"}); err != nil {
		t.Fatalf("installHTTPTransport with fallback: %v", err)
	}
	withFallback := http.DefaultTransport.(*http.Transport)
	if withFallback.DialContext == nil {
		t.Fatal("DialContext not installed although fallback DNS was configured")
	}
	if reflect.ValueOf(withFallback.DialContext).Pointer() == originalDial {
		t.Fatal("DialContext was not wrapped although fallback DNS was configured")
	}
	if withFallback.TLSClientConfig.RootCAs != pool {
		t.Fatal("second install dropped the root pool")
	}
}

func TestManagementPanelIsPinnedAndSelfContained(t *testing.T) {
	if got := managementPanelDigest(); got != managementPanelSHA256 {
		t.Fatalf("management.html digest = %s, want pinned %s", got, managementPanelSHA256)
	}
	if len(managementHTML) < 100_000 {
		t.Fatalf("management.html is %d bytes, too small to be the panel build", len(managementHTML))
	}
	if bytes.Contains(managementHTML, []byte(`src="http`)) || bytes.Contains(managementHTML, []byte(`href="http`)) {
		t.Fatal("management.html references remote assets; offline panel required")
	}
}

func TestManagementPanelSHAFileMatchesEmbedded(t *testing.T) {
	data, err := os.ReadFile(filepath.Join("assets", "management.html.sha256"))
	if err != nil {
		t.Fatalf("read pinned hash file: %v", err)
	}
	fields := strings.Fields(string(data))
	if len(fields) < 1 {
		t.Fatal("pinned hash file is empty")
	}
	if fields[0] != managementPanelSHA256 {
		t.Fatalf("hash file = %s, const = %s", fields[0], managementPanelSHA256)
	}
	if got := managementPanelDigest(); got != fields[0] {
		t.Fatalf("embedded panel digest = %s, pinned = %s", got, fields[0])
	}
}

func TestInstallHTTPTransportDoesNotStackDialers(t *testing.T) {
	previous := http.DefaultTransport
	t.Cleanup(func() { http.DefaultTransport = previous })

	_, pristine := pristineDefaultTransport()
	if pristine == nil {
		t.Fatal("pristine dialer not captured")
	}
	for _, servers := range [][]string{{"1.1.1.1:53"}, {"8.8.8.8:53"}, nil} {
		if err := installHTTPTransport(x509.NewCertPool(), servers); err != nil {
			t.Fatalf("installHTTPTransport(%v): %v", servers, err)
		}
	}
	transport := http.DefaultTransport.(*http.Transport)
	if reflect.ValueOf(transport.DialContext).Pointer() != reflect.ValueOf(pristine).Pointer() {
		t.Fatal("dialer wrappers accumulated across bootstrap calls")
	}
}
