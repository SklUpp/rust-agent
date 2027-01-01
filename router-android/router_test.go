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
	"gopkg.in/yaml.v3"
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

func managementGET(t *testing.T, port int, secret, path string) (int, []byte) {
	t.Helper()
	req, err := http.NewRequest(http.MethodGet, "http://127.0.0.1:"+strconv.Itoa(port)+path, nil)
	if err != nil {
		t.Fatalf("build GET %s: %v", path, err)
	}
	if secret != "" {
		req.Header.Set("Authorization", "Bearer "+secret)
	}
	client := &http.Client{Timeout: 5 * time.Second}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatalf("GET %s: %v", path, err)
	}
	body, err := io.ReadAll(resp.Body)
	_ = resp.Body.Close()
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	return resp.StatusCode, body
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
	cfg, dir, fallbackDNS, rawMgmtKey, err := parseStartInput(envelopeJSON(t, stateDir, 18991, "127.0.0.1", "test-secret"))
	if err != nil {
		t.Fatalf("parseStartInput: %v", err)
	}
	if rawMgmtKey != "test-secret" {
		t.Fatalf("rawMgmtKey = %q, want test-secret", rawMgmtKey)
	}
	if dir != stateDir {
		t.Fatalf("stateDir = %q, want %q", dir, stateDir)
	}
	if len(fallbackDNS) != 0 {
		t.Fatalf("fallbackDNS = %v, want none", fallbackDNS)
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
	if !loaded.LoggingToFile {
		t.Fatalf("logging-to-file = false, want true")
	}
	if loaded.LogsMaxTotalSizeMB != 5 {
		t.Fatalf("logs-max-total-size-mb = %d, want 5", loaded.LogsMaxTotalSizeMB)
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

func TestStripIsWebUIMiddlewareRejectsCaseAndEncodingVariants(t *testing.T) {
	gin.SetMode(gin.TestMode)
	engine := gin.New()
	engine.Use(stripIsWebUIMiddleware)
	var seenQuery, seenBody string
	engine.POST("/v0/management/oauth/auth-url", func(c *gin.Context) {
		seenQuery = c.Request.URL.RawQuery
		body, _ := io.ReadAll(c.Request.Body)
		seenBody = string(body)
		c.Status(http.StatusOK)
	})

	t.Run("uppercase json key stripped", func(t *testing.T) {
		body := `{"provider":"anthropic","IS_WEBUI":true}`
		req := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url", strings.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		rec := httptest.NewRecorder()
		engine.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		if strings.Contains(strings.ToLower(seenBody), "is_webui") {
			t.Fatalf("uppercase IS_WEBUI survived: %s", seenBody)
		}
	})

	t.Run("mixed case query stripped", func(t *testing.T) {
		req := httptest.NewRequest(http.MethodPost,
			"http://127.0.0.1/v0/management/oauth/auth-url?IS_WEBUI=true&keep=1", strings.NewReader(`{"provider":"anthropic"}`))
		req.Header.Set("Content-Type", "application/json")
		rec := httptest.NewRecorder()
		engine.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		if strings.Contains(strings.ToLower(seenQuery), "is_webui") || !strings.Contains(seenQuery, "keep=1") {
			t.Fatalf("RawQuery = %q, want IS_WEBUI removed and keep=1 preserved", seenQuery)
		}
	})

	t.Run("encoded query stripped", func(t *testing.T) {
		req := httptest.NewRequest(http.MethodPost,
			"http://127.0.0.1/v0/management/oauth/auth-url?is%5Fwebui=true", strings.NewReader(`{"provider":"anthropic"}`))
		req.Header.Set("Content-Type", "application/json")
		rec := httptest.NewRecorder()
		engine.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		if strings.Contains(strings.ToLower(seenQuery), "webui") {
			t.Fatalf("encoded is%%5Fwebui survived: %q", seenQuery)
		}
	})

	t.Run("encoded form rejected", func(t *testing.T) {
		req := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url",
			strings.NewReader("provider=anthropic&is%5Fwebui=true"))
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		rec := httptest.NewRecorder()
		engine.ServeHTTP(rec, req)
		if rec.Code != http.StatusBadRequest {
			t.Fatalf("status = %d, want 400", rec.Code)
		}
	})
}

func TestLoopbackHostOriginMiddleware(t *testing.T) {
	gin.SetMode(gin.TestMode)
	engine := gin.New()
	engine.Use(loopbackHostOriginMiddleware(8090))
	engine.GET("/ok", func(c *gin.Context) { c.Status(http.StatusOK) })
	engine.POST("/ok", func(c *gin.Context) { c.Status(http.StatusOK) })

	cases := []struct {
		name   string
		method string
		host   string
		origin string
		want   int
	}{
		{"loopback v4", http.MethodGet, "127.0.0.1:8090", "", http.StatusOK},
		{"localhost", http.MethodGet, "localhost:8090", "", http.StatusOK},
		{"loopback v6", http.MethodGet, "[::1]:8090", "", http.StatusOK},
		{"dns rebinding host", http.MethodGet, "evil.example:8090", "", http.StatusForbidden},
		{"wrong port", http.MethodGet, "127.0.0.1:9999", "", http.StatusForbidden},
		{"empty host", http.MethodGet, "", "", http.StatusForbidden},
		{"same-origin post", http.MethodPost, "127.0.0.1:8090", "http://127.0.0.1:8090", http.StatusOK},
		{"cross-origin post", http.MethodPost, "127.0.0.1:8090", "http://evil.example", http.StatusForbidden},
		{"null origin", http.MethodPost, "127.0.0.1:8090", "null", http.StatusForbidden},
		{"scheme-less origin", http.MethodPost, "127.0.0.1:8090", "127.0.0.1:8090", http.StatusForbidden},
		{"double scheme origin", http.MethodPost, "127.0.0.1:8090", "http://https://127.0.0.1:8090", http.StatusForbidden},
		{"double scheme origin reversed", http.MethodPost, "127.0.0.1:8090", "https://http://127.0.0.1:8090", http.StatusForbidden},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			req := httptest.NewRequest(tc.method, "http://"+tc.host+"/ok", nil)
			req.Host = tc.host
			if tc.origin != "" {
				req.Header.Set("Origin", tc.origin)
			}
			rec := httptest.NewRecorder()
			engine.ServeHTTP(rec, req)
			if rec.Code != tc.want {
				t.Fatalf("status = %d, want %d", rec.Code, tc.want)
			}
		})
	}
}

func TestWaitForReadyRejectsForeignListener(t *testing.T) {
	foreign := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte("not-our-nonce"))
	}))
	defer foreign.Close()
	_, portText, err := net.SplitHostPort(strings.TrimPrefix(foreign.URL, "http://"))
	if err != nil {
		t.Fatalf("parse foreign server address: %v", err)
	}
	port, err := strconv.Atoi(portText)
	if err != nil {
		t.Fatalf("parse foreign server port: %v", err)
	}

	err = waitForReady(make(chan struct{}), &runResult{}, port, "expected-nonce")
	if err == nil || !strings.Contains(err.Error(), "another process") {
		t.Fatalf("waitForReady error = %v, want foreign-listener rejection", err)
	}
}

func TestVerifyLoopbackListenersRejectsWildcard(t *testing.T) {
	if _, err := os.ReadFile("/proc/net/tcp"); err != nil {
		t.Skipf("procfs socket table not readable: %v", err)
	}
	loopback, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("bind loopback: %v", err)
	}
	loopbackPort := loopback.Addr().(*net.TCPAddr).Port
	checkErr := verifyLoopbackListeners(loopbackPort)
	_ = loopback.Close()
	if checkErr != nil {
		t.Fatalf("loopback listener rejected: %v", checkErr)
	}

	wildcard, err := net.Listen("tcp", "0.0.0.0:0")
	if err != nil {
		t.Fatalf("bind wildcard: %v", err)
	}
	defer func() { _ = wildcard.Close() }()
	wildcardPort := wildcard.Addr().(*net.TCPAddr).Port
	if err := verifyLoopbackListeners(wildcardPort); err == nil {
		t.Fatal("wildcard listener accepted")
	}
}

func TestStopTimeoutMarksStoppedAndBlocksStart(t *testing.T) {
	router.mu.Lock()
	router.state = stateRunning
	done := make(chan struct{})
	router.done = done
	router.cancel = func() {}
	router.port = 15000
	router.mu.Unlock()

	previousTimeout := stopTimeout
	stopTimeout = 100 * time.Millisecond
	t.Cleanup(func() {
		stopTimeout = previousTimeout
		router.mu.Lock()
		router.state = stateStopped
		router.done = nil
		router.cancel = nil
		router.orphanDone = nil
		router.lastErr = ""
		router.port = 0
		router.mu.Unlock()
	})

	if code := stopRouterPayload(); code != -1 {
		t.Fatalf("stop code = %d, want -1 on timeout", code)
	}
	status := decodeStatus(t, routerStatusPayload())
	if status.Status != "error" || !strings.Contains(status.Error, "timed out") {
		t.Fatalf("status after timeout = %+v, want error/timed out", status)
	}

	blocked := decodeStatus(t, startRouterPayload(`{"stateDir":"/tmp/blocked","port":18993,"config":{"host":"127.0.0.1","port":18993,"remote-management":{"secret-key":"s"}}}`))
	if !strings.Contains(blocked.Error, "shutting down") {
		t.Fatalf("start during orphan = %+v, want shutdown refusal", blocked)
	}

	close(done)
	afterOrphan := decodeStatus(t, startRouterPayload(`{}`))
	if strings.Contains(afterOrphan.Error, "shutting down") {
		t.Fatalf("start after orphan closed still refused: %+v", afterOrphan)
	}
}

func TestOAuthGateRejectsEncodedIsWebUI(t *testing.T) {
	gin.SetMode(gin.TestMode)
	engine := gin.New()
	engine.Use(stripIsWebUIMiddleware)
	engine.POST("/v0/management/oauth/auth-url", func(c *gin.Context) {
		c.Status(http.StatusOK)
	})

	// JSON bodies are sanitized (the flag is removed) and allowed through,
	// including chunked ones.
	allowed := []struct {
		name    string
		body    string
		chunked bool
	}{
		{"json", `{"provider":"anthropic","is_webui":true}`, false},
		{"chunked json", `{"provider":"anthropic","is_webui":true}`, true},
	}
	for _, tc := range allowed {
		t.Run(tc.name, func(t *testing.T) {
			request := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url", strings.NewReader(tc.body))
			request.Header.Set("Content-Type", "application/json")
			if tc.chunked {
				request.ContentLength = -1
				request.TransferEncoding = []string{"chunked"}
			}
			recorder := httptest.NewRecorder()
			engine.ServeHTTP(recorder, request)
			if recorder.Code != http.StatusOK {
				t.Fatalf("status = %d, want 200", recorder.Code)
			}
		})
	}

	// Encodings the handler would forward intact must fail closed.
	rejected := []struct {
		name      string
		body      string
		mediaType string
	}{
		{"form", `provider=anthropic&is_webui=true`, "application/x-www-form-urlencoded"},
		{"multipart", "--b\r\nContent-Disposition: form-data; name=\"is_webui\"\r\n\r\ntrue\r\n--b--\r\n", "multipart/form-data; boundary=b"},
		{"plain text", `is_webui=true`, "text/plain"},
		{"escaped json key as text/plain", `{"provider":"codex","is\u005fwebui":true}`, "text/plain"},
		{"escaped json key without content type", `{"provider":"codex","is\u005fwebui":true}`, ""},
	}
	for _, tc := range rejected {
		t.Run(tc.name, func(t *testing.T) {
			request := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url", strings.NewReader(tc.body))
			if tc.mediaType != "" {
				request.Header.Set("Content-Type", tc.mediaType)
			} else {
				request.Header.Del("Content-Type")
			}
			recorder := httptest.NewRecorder()
			engine.ServeHTTP(recorder, request)
			if recorder.Code != http.StatusBadRequest {
				t.Fatalf("status = %d, want 400", recorder.Code)
			}
		})
	}

	accepted := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url", strings.NewReader("provider=anthropic"))
	accepted.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	recorder := httptest.NewRecorder()
	engine.ServeHTTP(recorder, accepted)
	if recorder.Code != http.StatusOK {
		t.Fatalf("form without flag status = %d, want 200", recorder.Code)
	}

	oversize := httptest.NewRequest(http.MethodPost, "/v0/management/oauth/auth-url", strings.NewReader(strings.Repeat("a", maxOAuthBodyBytes+1)))
	oversize.Header.Set("Content-Type", "text/plain")
	recorder = httptest.NewRecorder()
	engine.ServeHTTP(recorder, oversize)
	if recorder.Code != http.StatusBadRequest {
		t.Fatalf("oversize body status = %d, want 400", recorder.Code)
	}
}

func TestKeyChangeRestartHandlesStopTimeoutAndRestoresEnv(t *testing.T) {
	raw := `{"stateDir":"/tmp/restart-timeout","port":18994,"openCodeKey":"new-key","config":{"host":"127.0.0.1","port":18994,"remote-management":{"secret-key":"s"}}}`
	t.Setenv(envOpenCodeGoAPIKey, "old-key")
	previousTimeout := stopTimeout
	stopTimeout = 100 * time.Millisecond
	t.Cleanup(func() {
		stopTimeout = previousTimeout
		router.mu.Lock()
		router.state = stateStopped
		router.rawInput = ""
		router.openCodeKeyFp = ""
		router.done = nil
		router.cancel = nil
		router.orphanDone = nil
		router.lastErr = ""
		router.mu.Unlock()
	})

	done := make(chan struct{})
	router.mu.Lock()
	router.state = stateRunning
	router.rawInput = envelopeConfigIdentity(raw)
	router.openCodeKeyFp = "stale-fingerprint"
	router.done = done
	router.cancel = func() {}
	router.mu.Unlock()

	payload := startRouterPayload(raw)
	status := decodeStatus(t, payload)
	if status.Status != "error" || !strings.Contains(status.Error, "timed out") {
		t.Fatalf("payload = %s, want restart timeout error", payload)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "old-key" {
		t.Fatalf("env after failed restart = %q, want old-key restored", got)
	}
	close(done)
}

func TestConcurrentStartStopDoesNotDeadlock(t *testing.T) {
	stateDir := t.TempDir()
	port := freePort(t)
	raw := envelopeJSON(t, stateDir, port, "127.0.0.1", "test-secret")

	previousTimeout := stopTimeout
	stopTimeout = 2 * time.Second
	t.Cleanup(func() { stopTimeout = previousTimeout })

	result := make(chan string, 1)
	go func() {
		result <- startRouterPayload(raw)
	}()
	time.Sleep(80 * time.Millisecond)

	stopStarted := time.Now()
	if code := stopRouterPayload(); code != 0 {
		t.Fatalf("stop during start returned %d", code)
	}
	if elapsed := time.Since(stopStarted); elapsed >= stopTimeout {
		t.Fatalf("stop during start took %s (timeout %s)", elapsed, stopTimeout)
	}

	select {
	case payload := <-result:
		status := decodeStatus(t, payload)
		if status.Status == stateStarting || status.Status == stateStopping {
			t.Fatalf("start returned transitional status %q", status.Status)
		}
	case <-time.After(30 * time.Second):
		t.Fatal("start/stop deadlocked")
	}

	if code := stopRouterPayload(); code != 0 {
		t.Fatalf("final stop returned %d", code)
	}
	if status := decodeStatus(t, routerStatusPayload()); status.Status != stateStopped {
		t.Fatalf("final status = %q, want stopped", status.Status)
	}
}

func TestFinishAbortedStartIgnoresStaleGeneration(t *testing.T) {
	router.mu.Lock()
	router.state = stateStopping
	router.generation = 7
	router.mu.Unlock()
	t.Cleanup(func() {
		router.mu.Lock()
		router.state = stateStopped
		router.generation = 0
		router.lastErr = ""
		router.mu.Unlock()
	})

	router.finishAbortedStart(6)
	if state := router.stateSnapshot(); state != stateStopping {
		t.Fatalf("stale generation reset state to %q, want stopping", state)
	}

	router.finishAbortedStart(7)
	if state := router.stateSnapshot(); state != stateStopped {
		t.Fatalf("matching generation state = %q, want stopped", state)
	}
}

func TestPanelSessionCookieExchange(t *testing.T) {
	stateDir := t.TempDir()
	port := freePort(t)
	secret := "panel-cookie-test-secret"
	raw := envelopeJSON(t, stateDir, port, "127.0.0.1", secret)

	status := decodeStatus(t, startRouterPayload(raw))
	if status.Status != stateRunning {
		t.Fatalf("start status = %q, err=%q", status.Status, status.Error)
	}
	t.Cleanup(func() { _ = stopRouterPayload() })

	base := "http://127.0.0.1:" + strconv.Itoa(port)
	client := &http.Client{Timeout: 5 * time.Second}

	// 1. Authenticated GET /management.html yields HttpOnly session cookie.
	reqPanel, _ := http.NewRequest(http.MethodGet, base+"/management.html", nil)
	reqPanel.Header.Set("Authorization", "Bearer "+secret)
	respPanel, err := client.Do(reqPanel)
	if err != nil {
		t.Fatalf("GET /management.html: %v", err)
	}
	_ = respPanel.Body.Close()
	if respPanel.StatusCode != http.StatusOK {
		t.Fatalf("GET /management.html status = %d", respPanel.StatusCode)
	}
	var sessionCookie *http.Cookie
	for _, c := range respPanel.Cookies() {
		if c.Name == panelSessionCookieName {
			sessionCookie = c
			break
		}
	}
	if sessionCookie == nil || !sessionCookie.HttpOnly || sessionCookie.SameSite != http.SameSiteStrictMode {
		t.Fatalf("expected HttpOnly SameSite=Strict %s cookie, got %+v", panelSessionCookieName, sessionCookie)
	}

	// 2. Without cookie + wrong Bearer -> 401 on both /v0/management and /v8/management.
	for _, mgmtPath := range []string{"/v0/management/config", "/v8/management/config"} {
		reqUnauth, _ := http.NewRequest(http.MethodGet, base+mgmtPath, nil)
		reqUnauth.Header.Set("Authorization", "Bearer aragent-cookie-session")
		respUnauth, err := client.Do(reqUnauth)
		if err != nil {
			t.Fatalf("unauth GET %s: %v", mgmtPath, err)
		}
		_ = respUnauth.Body.Close()
		if respUnauth.StatusCode != http.StatusUnauthorized {
			t.Fatalf("unauth %s status = %d, want 401", mgmtPath, respUnauth.StatusCode)
		}

		// 3. With HttpOnly cookie + dummy marker -> 200.
		reqAuth, _ := http.NewRequest(http.MethodGet, base+mgmtPath, nil)
		reqAuth.Header.Set("Authorization", "Bearer aragent-cookie-session")
		reqAuth.AddCookie(sessionCookie)
		respAuth, err := client.Do(reqAuth)
		if err != nil {
			t.Fatalf("cookie GET %s: %v", mgmtPath, err)
		}
		_ = respAuth.Body.Close()
		if respAuth.StatusCode != http.StatusOK {
			t.Fatalf("cookie-authenticated %s status = %d, want 200", mgmtPath, respAuth.StatusCode)
		}
	}
}

// StartRouter (the c-shared entry point) delegates to startRouterPayload; this
// exercises the full start path and reads main.log back through the management
// log endpoints.
func TestStartRouterCreatesMainLogAndServesLogs(t *testing.T) {
	stateDir := t.TempDir()
	port := freePort(t)
	secret := "log-endpoint-secret"
	raw := envelopeJSON(t, stateDir, port, "127.0.0.1", secret)

	status := decodeStatus(t, startRouterPayload(raw))
	if status.Status != stateRunning {
		t.Fatalf("start status = %q (%s)", status.Status, status.Error)
	}
	t.Cleanup(func() { _ = stopRouterPayload() })

	mainLog := filepath.Join(stateDir, "logs", "main.log")
	mainLogData, err := os.ReadFile(mainLog)
	if err != nil {
		t.Fatalf("read main.log after start: %v", err)
	}
	if len(bytes.TrimSpace(mainLogData)) == 0 {
		t.Fatal("main.log is empty after start")
	}
	if !strings.Contains(string(mainLogData), "router running") {
		t.Fatalf("main.log does not contain the startup line: %s", mainLogData)
	}

	// Legacy v0 log endpoint and the v8 observability endpoint must both serve
	// lines from <stateDir>/logs/main.log.
	var v0Lines []string
	for _, path := range []string{"/v0/management/logs", "/v8/management/observability/logs"} {
		code, body := managementGET(t, port, secret, path)
		if code != http.StatusOK {
			t.Fatalf("GET %s status = %d: %s", path, code, body)
		}
		var payload struct {
			Lines []string `json:"lines"`
		}
		if err := json.Unmarshal(body, &payload); err != nil {
			t.Fatalf("decode %s: %v (%s)", path, err, body)
		}
		if len(payload.Lines) == 0 {
			t.Fatalf("%s returned no lines: %s", path, body)
		}
		if path == "/v0/management/logs" {
			v0Lines = payload.Lines
		}
	}
	if !strings.Contains(strings.Join(v0Lines, "\n"), "router running") {
		t.Fatalf("v0 logs did not include the startup line: %v", v0Lines)
	}

	// The management log endpoint must reject unauthenticated callers.
	code, body := managementGET(t, port, "", "/v0/management/logs")
	if code == http.StatusOK {
		t.Fatalf("unauthenticated v0 logs request succeeded: %s", body)
	}

	// The panel gates its Logs UI on observability.logs.logging-to-file.
	code, body = managementGET(t, port, secret, "/v8/management/config")
	if code != http.StatusOK {
		t.Fatalf("GET /v8/management/config status = %d: %s", code, body)
	}
	var doc map[string]any
	if err := json.Unmarshal(body, &doc); err != nil {
		t.Fatalf("decode v8 config: %v (%s)", err, body)
	}
	observability, ok := doc["observability"].(map[string]any)
	if !ok {
		t.Fatalf("v8 config missing observability: %s", body)
	}
	logs, ok := observability["logs"].(map[string]any)
	if !ok {
		t.Fatalf("v8 config missing observability.logs: %s", body)
	}
	if enabled, ok := logs["logging-to-file"].(bool); !ok || !enabled {
		t.Fatalf("observability.logs.logging-to-file = %v, want true (%s)", logs["logging-to-file"], body)
	}
}

func TestPrepareStateDirAndProcessEnv(t *testing.T) {
	stateDir := filepath.Join(t.TempDir(), "state")
	if err := prepareStateDir(stateDir); err != nil {
		t.Fatalf("prepareStateDir: %v", err)
	}
	for _, name := range []string{"plugins", "tmp"} {
		info, err := os.Stat(filepath.Join(stateDir, name))
		if err != nil {
			t.Fatalf("stat %s: %v", name, err)
		}
		if !info.IsDir() {
			t.Fatalf("%s is not a directory", name)
		}
		if perm := info.Mode().Perm(); perm != 0o700 {
			t.Fatalf("%s mode = %o, want 700", name, perm)
		}
	}

	previous, hadPrevious := os.LookupEnv("TMPDIR")
	t.Cleanup(func() {
		restoreRouterTMPDIR()
		if hadPrevious {
			_ = os.Setenv("TMPDIR", previous)
			return
		}
		_ = os.Unsetenv("TMPDIR")
	})

	if err := prepareProcessEnv(stateDir, nil); err != nil {
		t.Fatalf("prepareProcessEnv: %v", err)
	}
	if got, want := os.Getenv("TMPDIR"), filepath.Join(stateDir, "tmp"); got != want {
		t.Fatalf("TMPDIR = %q, want %q", got, want)
	}
}

func TestEnforceConfigSetsPluginsDirAndKeepsEnabled(t *testing.T) {
	stateDir := t.TempDir()
	for _, tc := range []struct {
		name string
		dir  string
		want string
	}{
		{name: "empty", dir: "", want: filepath.Join(stateDir, "plugins")},
		{name: "relative", dir: "plugins-relative", want: filepath.Join(stateDir, "plugins")},
		{name: "absolute", dir: filepath.Join(stateDir, "custom-plugins"), want: filepath.Join(stateDir, "custom-plugins")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cfg := &sdkconfig.Config{Port: freePort(t)}
			cfg.RemoteManagement.SecretKey = "plugins-secret"
			cfg.Plugins.Enabled = true
			cfg.Plugins.Dir = tc.dir
			if err := enforceConfig(cfg, stateDir); err != nil {
				t.Fatalf("enforceConfig: %v", err)
			}
			if cfg.Plugins.Dir != tc.want {
				t.Fatalf("Plugins.Dir = %q, want %q", cfg.Plugins.Dir, tc.want)
			}
			if !cfg.Plugins.Enabled {
				t.Fatal("Plugins.Enabled was cleared")
			}
		})
	}
}
func setOpenCodeGoGateEnv(t *testing.T, gate *string, apiKey string) {
	t.Helper()
	if gate == nil {
		if prev, ok := os.LookupEnv(envOpenCodeGoPluginGate); ok {
			_ = os.Unsetenv(envOpenCodeGoPluginGate)
			t.Cleanup(func() { _ = os.Setenv(envOpenCodeGoPluginGate, prev) })
		}
	} else {
		t.Setenv(envOpenCodeGoPluginGate, *gate)
	}
	t.Setenv(envOpenCodeGoAPIKey, apiKey)
}

func openCodeGoGateConfig(t *testing.T, pluginsYAML string) *sdkconfig.Config {
	t.Helper()
	raw := "port: 8317\nremote-management:\n  secret-key: gate-secret\n" + pluginsYAML
	cfg, err := sdkconfig.ParseConfigBytes([]byte(raw))
	if err != nil {
		t.Fatalf("ParseConfigBytes: %v", err)
	}
	cfg.Plugins.Enabled = false
	return cfg
}

func TestOpenCodeGoPluginGate(t *testing.T) {
	const enabledYAML = "plugins:\n  configs:\n    cpa-opencode-go:\n      enabled: true\n"
	const disabledYAML = "plugins:\n  configs:\n    cpa-opencode-go:\n      enabled: false\n"
	for _, tc := range []struct {
		name           string
		gate           *string
		apiKey         string
		configYAML     string
		customDir      bool
		preseedFile    bool
		initialEnabled bool
		wantEnabled    bool
		wantInstance   *bool
		wantFile       bool
	}{
		// Gate off without an explicit "0" still extracts the binary for
		// panel discovery; Plugins.Enabled and the instance stay untouched.
		{name: "unset no key absent", configYAML: "", wantEnabled: false, wantFile: true},
		{name: "unset no key config disabled", configYAML: disabledYAML, wantEnabled: false, wantInstance: new(false), wantFile: true},
		{name: "unset no key config enabled", configYAML: enabledYAML, wantEnabled: true, wantInstance: new(true), wantFile: true},
		{name: "unset key absent", apiKey: "k", configYAML: "", wantEnabled: true, wantFile: true},
		{name: "unset key config disabled", apiKey: "k", configYAML: disabledYAML, wantEnabled: true, wantInstance: new(true), wantFile: true},
		{name: "gate on no key absent", gate: new("1"), configYAML: "", wantEnabled: true, wantFile: true},
		{name: "gate on no key config disabled", gate: new("1"), configYAML: disabledYAML, wantEnabled: true, wantInstance: new(true), wantFile: true},
		{name: "gate on custom plugins dir", gate: new("1"), configYAML: disabledYAML, customDir: true, wantEnabled: true, wantInstance: new(true), wantFile: true},
		{name: "gate off key config enabled", gate: new("0"), apiKey: "k", configYAML: enabledYAML, wantEnabled: false, wantInstance: new(false), wantFile: false},
		// An explicit "0" is instance-level: the instance is disabled while
		// the global Plugins.Enabled is left untouched.
		{name: "gate off disables instance keeps global enabled", gate: new("0"), apiKey: "k", configYAML: enabledYAML, initialEnabled: true, wantEnabled: true, wantInstance: new(false), wantFile: false},
		{name: "gate off removes preseeded file", gate: new("0"), apiKey: "k", configYAML: enabledYAML, preseedFile: true, wantInstance: new(false), wantFile: false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			setOpenCodeGoGateEnv(t, tc.gate, tc.apiKey)
			origBinary := opencodePluginBinary
			opencodePluginBinary = []byte("fake-so")
			defer func() { opencodePluginBinary = origBinary }()

			stateDir := t.TempDir()
			cfg := openCodeGoGateConfig(t, tc.configYAML)
			cfg.Plugins.Enabled = tc.initialEnabled
			pluginsDir := filepath.Join(stateDir, "plugins")
			if tc.customDir {
				pluginsDir = filepath.Join(stateDir, "custom-plugins")
				cfg.Plugins.Dir = pluginsDir
			}
			seedPath := filepath.Join(pluginsDir, "android", "arm64", openCodeGoPluginFile)
			if tc.preseedFile {
				if err := os.MkdirAll(filepath.Dir(seedPath), 0o700); err != nil {
					t.Fatalf("seed plugin dir: %v", err)
				}
				if err := os.WriteFile(seedPath, []byte("fake-so"), 0o700); err != nil {
					t.Fatalf("seed plugin file: %v", err)
				}
			}
			if err := enforceConfig(cfg, stateDir); err != nil {
				t.Fatalf("enforceConfig: %v", err)
			}
			if cfg.Plugins.Enabled != tc.wantEnabled {
				t.Fatalf("Plugins.Enabled = %v, want %v", cfg.Plugins.Enabled, tc.wantEnabled)
			}
			if tc.wantInstance != nil {
				inst, ok := cfg.Plugins.Configs[openCodeGoPluginID]
				if !ok {
					t.Fatalf("missing %q instance", openCodeGoPluginID)
				}
				if inst.Enabled == nil || *inst.Enabled != *tc.wantInstance {
					t.Fatalf("instance Enabled = %v, want %v", inst.Enabled, *tc.wantInstance)
				}
			}
			path := filepath.Join(cfg.Plugins.Dir, "android", "arm64", openCodeGoPluginFile)
			data, err := os.ReadFile(path)
			if tc.wantFile {
				if err != nil {
					t.Fatalf("extracted plugin missing: %v", err)
				}
				if string(data) != "fake-so" {
					t.Fatalf("extracted plugin = %q, want fake-so", data)
				}
			} else if err == nil {
				t.Fatalf("plugin file extracted unexpectedly at %s", path)
			} else if !os.IsNotExist(err) {
				t.Fatalf("stat extracted plugin: %v", err)
			}
		})
	}
}

func TestExtractOpenCodeGoPlugin(t *testing.T) {
	origBinary := opencodePluginBinary
	opencodePluginBinary = []byte("fake-so")
	defer func() { opencodePluginBinary = origBinary }()

	pluginsDir := filepath.Join(t.TempDir(), "custom-plugins")
	ok, err := extractOpenCodeGoPlugin(pluginsDir)
	if err != nil || !ok {
		t.Fatalf("extractOpenCodeGoPlugin = (%v, %v), want (true, nil)", ok, err)
	}
	path := filepath.Join(pluginsDir, "android", "arm64", openCodeGoPluginFile)
	info, err := os.Stat(path)
	if err != nil {
		t.Fatalf("stat extracted plugin: %v", err)
	}
	if perm := info.Mode().Perm(); perm != 0o700 {
		t.Fatalf("extracted plugin mode = %o, want 700", perm)
	}
	data, err := os.ReadFile(path)
	if err != nil || string(data) != "fake-so" {
		t.Fatalf("extracted plugin = %q, %v; want fake-so", data, err)
	}

	// Idempotent second call, and a stale destination is replaced.
	ok, err = extractOpenCodeGoPlugin(pluginsDir)
	if err != nil || !ok {
		t.Fatalf("second extract = (%v, %v), want (true, nil)", ok, err)
	}
	if err := os.WriteFile(path, []byte("stale"), 0o600); err != nil {
		t.Fatalf("corrupt extracted plugin: %v", err)
	}
	ok, err = extractOpenCodeGoPlugin(pluginsDir)
	if err != nil || !ok {
		t.Fatalf("re-extract = (%v, %v), want (true, nil)", ok, err)
	}
	data, err = os.ReadFile(path)
	if err != nil || string(data) != "fake-so" {
		t.Fatalf("re-extracted plugin = %q, %v; want fake-so", data, err)
	}

	opencodePluginBinary = nil
	ok, err = extractOpenCodeGoPlugin(t.TempDir())
	if err != nil || ok {
		t.Fatalf("nil binary extract = (%v, %v), want (false, nil)", ok, err)
	}
}

func injectedPluginEntry(t *testing.T, out []byte) (enabled bool, apiKey string) {
	t.Helper()
	var parsed struct {
		Plugins struct {
			Configs map[string]struct {
				Enabled bool `yaml:"enabled"`
				APIKeys []struct {
					Value string `yaml:"value"`
				} `yaml:"api-keys"`
			} `yaml:"configs"`
		} `yaml:"plugins"`
	}
	if err := yaml.Unmarshal(out, &parsed); err != nil {
		t.Fatalf("unmarshal injected config: %v\n%s", err, out)
	}
	entry, ok := parsed.Plugins.Configs[openCodeGoPluginID]
	if !ok {
		t.Fatalf("injected config missing %q entry:\n%s", openCodeGoPluginID, out)
	}
	if len(entry.APIKeys) > 0 {
		apiKey = entry.APIKeys[0].Value
	}
	return entry.Enabled, apiKey
}

func TestInjectOpenCodeGoPluginConfig(t *testing.T) {
	plain := []byte("port: 8317\nremote-management:\n  secret-key: inject-secret\n")
	withEntry := []byte("port: 8317\nplugins:\n  configs:\n    cpa-opencode-go:\n      enabled: true\n      api-keys:\n        - value: keep-me\n")
	withDisabledEntry := []byte("port: 8317\nplugins:\n  configs:\n    cpa-opencode-go:\n      enabled: false\n      api-keys:\n        - value: keep-me\n")

	t.Run("gate on adds entry", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, new("1"), "")
		out := injectOpenCodeGoPluginConfig(plain)
		if bytes.Equal(out, plain) {
			t.Fatal("injectOpenCodeGoPluginConfig returned input unchanged, want entry added")
		}
		var parsed struct {
			Port    int `yaml:"port"`
			Plugins struct {
				Configs map[string]struct {
					Enabled bool `yaml:"enabled"`
					APIKeys []struct {
						Value string `yaml:"value"`
					} `yaml:"api-keys"`
				} `yaml:"configs"`
			} `yaml:"plugins"`
		}
		if err := yaml.Unmarshal(out, &parsed); err != nil {
			t.Fatalf("unmarshal injected config: %v\n%s", err, out)
		}
		if parsed.Port != 8317 {
			t.Fatalf("injected config port = %d, want 8317", parsed.Port)
		}
		entry, ok := parsed.Plugins.Configs[openCodeGoPluginID]
		if !ok {
			t.Fatalf("injected config missing %q entry:\n%s", openCodeGoPluginID, out)
		}
		if !entry.Enabled {
			t.Fatal("injected entry enabled = false, want true")
		}
		if len(entry.APIKeys) != 1 || entry.APIKeys[0].Value != "${OPENCODE_GO_API_KEY}" {
			t.Fatalf("injected api-keys = %+v, want one value ${OPENCODE_GO_API_KEY}", entry.APIKeys)
		}
	})

	t.Run("api key alone adds entry", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, nil, "k")
		out := injectOpenCodeGoPluginConfig(plain)
		if bytes.Equal(out, plain) {
			t.Fatal("inject with api key returned input unchanged, want entry added")
		}
		if !strings.Contains(string(out), openCodeGoPluginID) {
			t.Fatalf("injected config missing %q:\n%s", openCodeGoPluginID, out)
		}
	})

	t.Run("gate on rewrites disabled entry", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, new("1"), "")
		out := injectOpenCodeGoPluginConfig(withDisabledEntry)
		enabled, apiKey := injectedPluginEntry(t, out)
		if !enabled {
			t.Fatalf("explicit 1 entry enabled = false, want true:\n%s", out)
		}
		if apiKey != "keep-me" {
			t.Fatalf("explicit 1 rewrote api-keys value = %q, want keep-me", apiKey)
		}
	})

	t.Run("gate off rewrites enabled entry", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, new("0"), "k")
		out := injectOpenCodeGoPluginConfig(withEntry)
		enabled, apiKey := injectedPluginEntry(t, out)
		if enabled {
			t.Fatalf("explicit 0 entry enabled = true, want false:\n%s", out)
		}
		if apiKey != "keep-me" {
			t.Fatalf("explicit 0 rewrote api-keys value = %q, want keep-me", apiKey)
		}
	})

	t.Run("unset with key existing entry unchanged", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, nil, "k")
		if out := injectOpenCodeGoPluginConfig(withEntry); !bytes.Equal(out, withEntry) {
			t.Fatalf("inject with existing entry changed config:\n%s", out)
		}
	})

	t.Run("env off unchanged", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, new("0"), "k")
		if out := injectOpenCodeGoPluginConfig(plain); !bytes.Equal(out, plain) {
			t.Fatalf("inject with gate off changed config:\n%s", out)
		}
	})

	t.Run("unset without key unchanged", func(t *testing.T) {
		setOpenCodeGoGateEnv(t, nil, "")
		if out := injectOpenCodeGoPluginConfig(plain); !bytes.Equal(out, plain) {
			t.Fatalf("inject without env changed config:\n%s", out)
		}
	})
}

func TestMergeExistingConfigInjectsOpenCodeGoPlugin(t *testing.T) {
	setOpenCodeGoGateEnv(t, nil, "k")
	origBinary := opencodePluginBinary
	opencodePluginBinary = []byte("fake-so")
	defer func() { opencodePluginBinary = origBinary }()

	stateDir := t.TempDir()
	existingYAML := "host: 0.0.0.0\n" +
		"port: 9999\n" +
		"remote-management:\n  secret-key: old-secret\n"
	if err := os.WriteFile(filepath.Join(stateDir, "config.yaml"), []byte(existingYAML), 0o600); err != nil {
		t.Fatalf("write existing config: %v", err)
	}
	incoming := &sdkconfig.Config{Port: freePort(t)}
	incoming.Host = "127.0.0.1"
	incoming.RemoteManagement.SecretKey = "fresh-secret"
	merged := mergeExistingConfig(stateDir, incoming)
	inst, ok := merged.Plugins.Configs[openCodeGoPluginID]
	if !ok {
		t.Fatalf("merged config missing %q entry", openCodeGoPluginID)
	}
	if inst.Enabled == nil || !*inst.Enabled {
		t.Fatalf("merged %q Enabled = %v, want true", openCodeGoPluginID, inst.Enabled)
	}
	if !merged.Plugins.Enabled {
		t.Fatal("merged Plugins.Enabled = false, want true after extraction")
	}
}

// Regression: the OpenCode Go key used to arrive via Kotlin Os.setenv (C
// environ), which Go's os.Getenv never re-reads after runtime start, so the
// plugin silently stayed disabled on device. The envelope now carries the
// key and Go applies it before injection.
func TestParseStartInputEnvelopeOpenCodeKey(t *testing.T) {
	setOpenCodeGoGateEnv(t, nil, "")
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "" {
		t.Fatalf("precondition: env key = %q, want empty", got)
	}
	origBinary := opencodePluginBinary
	opencodePluginBinary = []byte("fake-so")
	defer func() { opencodePluginBinary = origBinary }()

	stateDir := t.TempDir()
	port := strconv.Itoa(freePort(t))
	envelope := `{"stateDir":"` + stateDir + `","port":` + port + `,"openCodeKey":"sk-envelope-key","config":{"host":"127.0.0.1","port":` + port + `,"api-keys":["loop"],"remote-management":{"secret-key":"mgmt"}}}`
	cfg, _, _, _, err := parseStartInput(envelope)
	if err != nil {
		t.Fatalf("parseStartInput: %v", err)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "sk-envelope-key" {
		t.Fatalf("env after parse = %q, want envelope key", got)
	}
	inst, ok := cfg.Plugins.Configs[openCodeGoPluginID]
	if !ok || inst.Enabled == nil || !*inst.Enabled {
		t.Fatalf("plugin instance missing or disabled after envelope key")
	}
	rawBytes, _ := yaml.Marshal(&inst.Raw)
	if !strings.Contains(string(rawBytes), "${"+envOpenCodeGoAPIKey+"}") {
		t.Fatalf("plugin raw missing env reference: %s", rawBytes)
	}

	// A present-but-empty envelope key clears a previously applied key.
	emptyEnvelope := strings.Replace(envelope, `"sk-envelope-key"`, `""`, 1)
	if _, _, _, _, err := parseStartInput(emptyEnvelope); err != nil {
		t.Fatalf("parseStartInput empty key: %v", err)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "" {
		t.Fatalf("env after empty envelope key = %q, want cleared", got)
	}
}

// Regression for "router does not accept the same key after stop/start":
// a full start/status/stop/start cycle in one process must keep accepting
// the same loopback api key and management secret.
func TestStartStopStartKeepsLocalAuth(t *testing.T) {
	setOpenCodeGoGateEnv(t, nil, "")
	origBinary := opencodePluginBinary
	opencodePluginBinary = []byte("fake-so")
	defer func() { opencodePluginBinary = origBinary }()

	stateDir := t.TempDir()
	port := freePort(t)
	portStr := strconv.Itoa(port)
	envelope := `{"stateDir":"` + stateDir + `","port":` + portStr + `,"config":{"host":"127.0.0.1","port":` + portStr + `,"api-keys":["loopkey"],"remote-management":{"secret-key":"mgmt-secret","allow-remote":false,"disable-auto-update-panel":true}}}`
	base := "http://127.0.0.1:" + portStr

	probe := func(label string) {
		t.Helper()
		client := &http.Client{Timeout: 5 * time.Second}
		for _, tc := range []struct{ path, header, value string }{
			{"/v1/models", "Authorization", "Bearer loopkey"},
			{"/v0/management/config", "X-Management-Key", "mgmt-secret"},
		} {
			req, err := http.NewRequest(http.MethodGet, base+tc.path, nil)
			if err != nil {
				t.Fatalf("%s: %v", label, err)
			}
			req.Header.Set(tc.header, tc.value)
			resp, err := client.Do(req)
			if err != nil {
				t.Fatalf("%s %s: %v", label, tc.path, err)
			}
			_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
			resp.Body.Close()
			if resp.StatusCode != http.StatusOK {
				t.Fatalf("%s %s: status=%d, want 200", label, tc.path, resp.StatusCode)
			}
		}
	}

	if out := startRouterPayload(envelope); !strings.Contains(out, `"running"`) {
		t.Fatalf("first start not running: %s", out)
	}
	probe("after first start")
	if code := stopRouterPayload(); code != 0 {
		t.Fatalf("stop code=%d, want 0", code)
	}
	if out := startRouterPayload(envelope); !strings.Contains(out, `"running"`) {
		t.Fatalf("restart not running: %s", out)
	}
	probe("after restart")
	stopRouterPayload()
}

// Regression: changing only openCodeKey while running must restart the
// instance with the new key (envelope identity ignores the key field), and
// a rejected start must not mutate the process env.
func TestStartRouterKeyChangeWhileRunningRestarts(t *testing.T) {
	setOpenCodeGoGateEnv(t, nil, "")
	origBinary := opencodePluginBinary
	opencodePluginBinary = []byte("fake-so")
	defer func() { opencodePluginBinary = origBinary }()

	stateDir := t.TempDir()
	port := strconv.Itoa(freePort(t))
	env1 := `{"stateDir":"` + stateDir + `","port":` + port + `,"openCodeKey":"key-one","config":{"host":"127.0.0.1","port":` + port + `,"api-keys":["loopkey"],"remote-management":{"secret-key":"mgmt-secret","allow-remote":false,"disable-auto-update-panel":true}}}`
	if out := startRouterPayload(env1); !strings.Contains(out, `"running"`) {
		t.Fatalf("first start not running: %s", out)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "key-one" {
		t.Fatalf("env after first start = %q, want key-one", got)
	}

	env2 := strings.Replace(env1, `"key-one"`, `"key-two"`, 1)
	if out := startRouterPayload(env2); !strings.Contains(out, `"running"`) {
		t.Fatalf("key-only change must restart, got: %s", out)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "key-two" {
		t.Fatalf("env after key change = %q, want key-two", got)
	}

	// A rejected start (different config while running) must restore env.
	env3 := strings.Replace(strings.Replace(env2, `"key-two"`, `"key-three"`, 1), `"loopkey"`, `"otherkey"`, 1)
	if out := startRouterPayload(env3); !strings.Contains(out, "different configuration") {
		t.Fatalf("expected different-configuration error, got: %s", out)
	}
	if got := os.Getenv(envOpenCodeGoAPIKey); got != "key-two" {
		t.Fatalf("env after rejected start = %q, want restored key-two", got)
	}
	stopRouterPayload()
}

func TestMergeExistingConfigPreservesPluginsEnabled(t *testing.T) {
	for _, tc := range []struct {
		name        string
		dir         string
		wantDefault bool
	}{
		{name: "empty", dir: "", wantDefault: true},
		{name: "relative", dir: "relative-plugins", wantDefault: true},
		{name: "absolute", dir: "custom-plugins", wantDefault: false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			stateDir := t.TempDir()
			customDir := filepath.Join(stateDir, "custom-plugins")
			dir := tc.dir
			if dir == "custom-plugins" {
				dir = customDir
			}
			existingYAML := "host: 0.0.0.0\n" +
				"port: 9999\n" +
				"remote-management:\n  secret-key: old-secret\n" +
				"plugins:\n  enabled: true\n  dir: \"" + dir + "\"\n"
			if err := os.WriteFile(filepath.Join(stateDir, "config.yaml"), []byte(existingYAML), 0o600); err != nil {
				t.Fatalf("write existing config: %v", err)
			}

			incoming := &sdkconfig.Config{Port: freePort(t)}
			incoming.Host = "127.0.0.1"
			incoming.RemoteManagement.SecretKey = "fresh-secret"
			merged := mergeExistingConfig(stateDir, incoming)

			want := filepath.Join(stateDir, "plugins")
			if !tc.wantDefault {
				want = customDir
			}
			if merged.Plugins.Dir != want {
				t.Fatalf("Plugins.Dir = %q, want %q", merged.Plugins.Dir, want)
			}
			if !merged.Plugins.Enabled {
				t.Fatal("mergeExistingConfig cleared Plugins.Enabled")
			}
		})
	}
}

func TestRedactRouterLog(t *testing.T) {
	raw := "Authorization: Bearer super-secret-jwt X-Management-Key: mgmt-123 sk-abcdef123456 aragent_mgmt_session=cookie-xyz " +
		"x-api-key: api-key-secret x-goog-api-key: goog-header-secret AIzaSyA1234567890abcdefghij https://x.test/?key=query-secret&other=1"
	redacted := redactRouterLog(raw)
	for _, leak := range []string{
		"super-secret-jwt", "mgmt-123", "sk-abcdef123456", "cookie-xyz",
		"api-key-secret", "goog-header-secret", "AIzaSyA1234567890abcdefghij", "query-secret",
	} {
		if strings.Contains(redacted, leak) {
			t.Fatalf("redacted log leaked %q: %s", leak, redacted)
		}
	}
	if !strings.Contains(redacted, "other=1") {
		t.Fatalf("redacted log dropped unrelated query param: %s", redacted)
	}
}
func TestMergeExistingConfigPreservesProvidersAndEnforcesDefaults(t *testing.T) {
	stateDir := t.TempDir()
	port := freePort(t)
	existingYAML := `
host: 0.0.0.0
port: 9999
api-keys:
  - user-extra-key
  - test-api-key
remote-management:
  allow-remote: true
  secret-key: old-secret
tls:
  enable: true
gemini-api-key:
  - api-key: gm-key-1234567890
claude-api-key:
  - api-key: claude-key-1234567890
openai-compatibility:
  - name: custom-openai
    base-url: https://api.example.com/v1
    api-key-entries:
      - api-key: sk-custom-1234567890
oauth-excluded-models:
  codex:
    - deprecated-model
`
	if err := os.WriteFile(filepath.Join(stateDir, "config.yaml"), []byte(existingYAML), 0o600); err != nil {
		t.Fatalf("write existing config: %v", err)
	}

	raw := envelopeJSON(t, stateDir, port, "127.0.0.1", "fresh-secret")
	status := decodeStatus(t, startRouterPayload(raw))
	if status.Status != stateRunning {
		t.Fatalf("start status = %q, err=%q", status.Status, status.Error)
	}
	t.Cleanup(func() { _ = stopRouterPayload() })

	loaded, err := sdkconfig.LoadConfig(filepath.Join(stateDir, "config.yaml"))
	if err != nil {
		t.Fatalf("reload config: %v", err)
	}
	if loaded.Host != "127.0.0.1" || loaded.Port != port {
		t.Fatalf("host:port = %s:%d, want 127.0.0.1:%d", loaded.Host, loaded.Port, port)
	}
	if loaded.RemoteManagement.AllowRemote || loaded.TLS.Enable {
		t.Fatalf("hardening overridden: allowRemote=%v tls=%v", loaded.RemoteManagement.AllowRemote, loaded.TLS.Enable)
	}
	if len(loaded.GeminiKey) != 1 || loaded.GeminiKey[0].APIKey != "gm-key-1234567890" {
		t.Fatalf("gemini-api-key lost: %+v", loaded.GeminiKey)
	}
	if len(loaded.ClaudeKey) != 1 || loaded.ClaudeKey[0].APIKey != "claude-key-1234567890" {
		t.Fatalf("claude-api-key lost: %+v", loaded.ClaudeKey)
	}
	if len(loaded.OpenAICompatibility) != 1 || loaded.OpenAICompatibility[0].Name != "custom-openai" {
		t.Fatalf("openai-compatibility lost: %+v", loaded.OpenAICompatibility)
	}
	if len(loaded.OAuthExcludedModels["codex"]) != 1 || loaded.OAuthExcludedModels["codex"][0] != "deprecated-model" {
		t.Fatalf("oauth-excluded-models lost: %+v", loaded.OAuthExcludedModels)
	}
	if len(loaded.APIKeys) != 2 || loaded.APIKeys[0] != "test-api-key" || loaded.APIKeys[1] != "user-extra-key" {
		t.Fatalf("api-keys = %+v, want [test-api-key user-extra-key]", loaded.APIKeys)
	}
}
