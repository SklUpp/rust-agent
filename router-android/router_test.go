package main

import (
	"bytes"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
	sdkconfig "github.com/router-for-me/CLIProxyAPI/v8/sdk/config"
)

func freePort(t *testing.T) int {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("pick free port: %v", err)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	_ = ln.Close()
	return port
}

func envelopeJSON(t *testing.T, stateDir string, port int, host, secret string) string {
	t.Helper()
	remoteManagement := map[string]any{}
	if secret != "" {
		remoteManagement["secret-key"] = secret
	}
	cfg := map[string]any{
		"host":              host,
		"port":              port,
		"api-keys":          []string{"test-api-key"},
		"request-retry":     3,
		"remote-management": remoteManagement,
	}
	envelope := map[string]any{
		"stateDir": stateDir,
		"port":     port,
		"config":   cfg,
	}
	data, err := json.Marshal(envelope)
	if err != nil {
		t.Fatalf("marshal envelope: %v", err)
	}
	return string(data)
}

func decodeStatus(t *testing.T, payload string) statusPayload {
	t.Helper()
	var status statusPayload
	if err := json.Unmarshal([]byte(payload), &status); err != nil {
		t.Fatalf("decode status %q: %v", payload, err)
	}
	return status
}

func TestEnvelopeRejectsNonLoopbackHost(t *testing.T) {
	for _, host := range []string{"0.0.0.0", "localhost", "::1", "192.168.1.10"} {
		t.Run(host, func(t *testing.T) {
			payload := startRouterPayload(envelopeJSON(t, t.TempDir(), freePort(t), host, "secret"))
			status := decodeStatus(t, payload)
			if status.Status != "error" {
				t.Fatalf("status = %q, want error (%s)", status.Status, payload)
			}
			if !strings.Contains(status.Error, "127.0.0.1") {
				t.Fatalf("error = %q, want loopback message", status.Error)
			}
		})
	}
}

func TestEnvelopeRequiresSecretKey(t *testing.T) {
	payload := startRouterPayload(envelopeJSON(t, t.TempDir(), freePort(t), "127.0.0.1", ""))
	status := decodeStatus(t, payload)
	if status.Status != "error" || !strings.Contains(status.Error, "secret-key") {
		t.Fatalf("payload = %s, want secret-key error", payload)
	}
}

func TestEnvelopeRequiresAbsoluteStateDir(t *testing.T) {
	raw := `{"stateDir":"relative/router","port":18999,"config":{"host":"127.0.0.1","port":18999,"remote-management":{"secret-key":"s"}}}`
	status := decodeStatus(t, startRouterPayload(raw))
	if status.Status != "error" || !strings.Contains(status.Error, "absolute") {
		t.Fatalf("payload = %s, want absolute stateDir error", raw)
	}
}

func TestEnvelopeRejectsInvalidPort(t *testing.T) {
	for _, port := range []int{0, 70000} {
		payload := startRouterPayload(envelopeJSON(t, t.TempDir(), port, "127.0.0.1", "secret"))
		status := decodeStatus(t, payload)
		if status.Status != "error" || !strings.Contains(status.Error, "port") {
			t.Fatalf("port %d: payload = %s, want port error", port, payload)
		}
	}
}

func TestPersistedConfigEnforcesAndroidDefaults(t *testing.T) {
	stateDir := t.TempDir()
	cfg, dir, err := parseStartInput(envelopeJSON(t, stateDir, 18991, "127.0.0.1", "test-secret"))
	if err != nil {
		t.Fatalf("parseStartInput: %v", err)
	}
	if dir != stateDir {
		t.Fatalf("stateDir = %q, want %q", dir, stateDir)
	}
	path, err := persistConfig(dir, cfg)
	if err != nil {
		t.Fatalf("persistConfig: %v", err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatalf("stat config: %v", err)
	}
	if info.Mode().Perm() != 0o600 {
		t.Fatalf("config mode = %o, want 600", info.Mode().Perm())
	}

	loaded, err := sdkconfig.LoadConfig(path)
	if err != nil {
		t.Fatalf("reload config: %v", err)
	}
	if loaded.Host != "127.0.0.1" || loaded.Port != 18991 {
		t.Fatalf("host:port = %s:%d, want 127.0.0.1:18991", loaded.Host, loaded.Port)
	}
	if loaded.RequestRetry != 0 {
		t.Fatalf("request-retry = %d, want 0", loaded.RequestRetry)
	}
	// Upstream bcrypt-hashes plaintext management secrets while parsing, so the
	// reloaded value is the hash of the secret we supplied, not the plaintext.
	if !strings.HasPrefix(loaded.RemoteManagement.SecretKey, "$2") {
		t.Fatalf("secret-key = %q, want a bcrypt hash", loaded.RemoteManagement.SecretKey)
	}
	if loaded.RemoteManagement.AllowRemote {
		t.Fatal("allow-remote must be false")
	}
	if !loaded.RemoteManagement.DisableAutoUpdatePanel {
		t.Fatal("disable-auto-update-panel must be true")
	}
	if loaded.RemoteManagement.DisableControlPanel {
		t.Fatal("control panel must stay enabled")
	}
	if loaded.AuthDir != filepath.Join(stateDir, "auth") {
		t.Fatalf("auth-dir = %q, want %q", loaded.AuthDir, filepath.Join(stateDir, "auth"))
	}
}

func TestOAuthForwardHandlerRedirectsToLoopbackCallback(t *testing.T) {
	handler := oauthForwardHandler("http://127.0.0.1:18992/codex/callback")
	req := httptest.NewRequest(http.MethodGet, "http://127.0.0.1:1455/auth/callback?code=abc&state=xyz", nil)
	rec := httptest.NewRecorder()
	handler.ServeHTTP(rec, req)
	if rec.Code != http.StatusFound {
		t.Fatalf("status = %d, want 302", rec.Code)
	}
	location := rec.Header().Get("Location")
	want := "http://127.0.0.1:18992/codex/callback?code=abc&state=xyz"
	if location != want {
		t.Fatalf("Location = %q, want %q", location, want)
	}

	rec = httptest.NewRecorder()
	handler.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "http://127.0.0.1:1455/auth/callback", nil))
	if rec.Code != http.StatusMethodNotAllowed {
		t.Fatalf("POST status = %d, want 405", rec.Code)
	}
}

func TestStartStopServesOfflinePanelOnLoopback(t *testing.T) {
	stateDir := t.TempDir()
	port := freePort(t)
	raw := envelopeJSON(t, stateDir, port, "127.0.0.1", "test-secret")

	payload := startRouterPayload(raw)
	status := decodeStatus(t, payload)
	if status.Status != "running" {
		t.Fatalf("start status = %q (%s)", status.Status, payload)
	}
	if status.BaseURL != "http://127.0.0.1:"+strconv.Itoa(port) {
		t.Fatalf("baseUrl = %q, want loopback port %d", status.BaseURL, port)
	}
	defer func() {
		if code := stopRouterPayload(); code != 0 {
			t.Fatalf("stop returned %d", code)
		}
	}()

	client := &http.Client{Timeout: 10 * time.Second}
	resp, err := client.Get(status.BaseURL + "/management.html")
	if err != nil {
		t.Fatalf("GET management.html: %v", err)
	}
	body, err := io.ReadAll(resp.Body)
	_ = resp.Body.Close()
	if err != nil {
		t.Fatalf("read management.html: %v", err)
	}
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("management.html status = %d", resp.StatusCode)
	}
	if !bytes.Equal(body, managementHTML) {
		t.Fatalf("management.html served %d bytes, want embedded %d bytes", len(body), len(managementHTML))
	}

	resp, err = client.Get(status.BaseURL + "/v1/models")
	if err != nil {
		t.Fatalf("GET /v1/models: %v", err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("unauthenticated /v1/models status = %d, want 401", resp.StatusCode)
	}

	// Strict loopback: a wildcard listener on the same port must be impossible.
	if ln, err := net.Listen("tcp", "0.0.0.0:"+strconv.Itoa(port)); err == nil {
		_ = ln.Close()
		t.Fatal("0.0.0.0 bind succeeded while router is running")
	}

	// Panel file is written into the dedicated state dir.
	panelPath := filepath.Join(stateDir, "static", "management.html")
	onDisk, err := os.ReadFile(panelPath)
	if err != nil || !bytes.Equal(onDisk, managementHTML) {
		t.Fatalf("panel not persisted at %s: %v", panelPath, err)
	}

	// Idempotent: identical config returns the running status again.
	again := decodeStatus(t, startRouterPayload(raw))
	if again.Status != "running" || again.BaseURL != status.BaseURL {
		t.Fatalf("second start = %s, want running %s", again.BaseURL, status.BaseURL)
	}

	if code := stopRouterPayload(); code != 0 {
		t.Fatalf("stop returned %d", code)
	}
	if stopped := decodeStatus(t, routerStatusPayload()); stopped.Status != "stopped" {
		t.Fatalf("status after stop = %q", stopped.Status)
	}
	conn, err := net.DialTimeout("tcp", "127.0.0.1:"+strconv.Itoa(port), 300*time.Millisecond)
	if err == nil {
		_ = conn.Close()
		t.Fatal("port still accepting connections after stop")
	}
}

func TestRouterStatusStoppedBeforeStart(t *testing.T) {
	// Other tests leave a failed-start error behind; a stop clears it and is a
	// no-op when nothing is running.
	if code := stopRouterPayload(); code != 0 {
		t.Fatalf("no-op stop returned %d", code)
	}
	status := decodeStatus(t, routerStatusPayload())
	if status.Status != "stopped" {
		t.Fatalf("status = %q, want stopped", status.Status)
	}
}

func TestStripIsWebUIMiddlewareRemovesFlagOnly(t *testing.T) {
	gin.SetMode(gin.TestMode)
	engine := gin.New()
	engine.Use(stripIsWebUIMiddleware)

	var seenQuery, seenBody string
	engine.POST("/v0/management/oauth/auth-url", func(c *gin.Context) {
		seenQuery = c.Query("is_webui")
		body, _ := io.ReadAll(c.Request.Body)
		seenBody = string(body)
		c.Status(http.StatusOK)
	})

	body := `{"provider":"anthropic","is_webui":true,"proxy_url":"http://127.0.0.1:1"}`
	req := httptest.NewRequest(http.MethodPost,
		"http://127.0.0.1/v0/management/oauth/auth-url?is_webui=true", strings.NewReader(body))
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	engine.ServeHTTP(rec, req)

	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	if seenQuery != "" {
		t.Fatalf("query is_webui = %q, want stripped", seenQuery)
	}
	if strings.Contains(seenBody, "is_webui") {
		t.Fatalf("body still carries is_webui: %s", seenBody)
	}
	if !strings.Contains(seenBody, "anthropic") || !strings.Contains(seenBody, "proxy_url") {
		t.Fatalf("body fields were lost: %s", seenBody)
	}
}
