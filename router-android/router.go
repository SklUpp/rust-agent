package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/gin-gonic/gin"
	sdkapi "github.com/router-for-me/CLIProxyAPI/v8/sdk/api"
	cliproxy "github.com/router-for-me/CLIProxyAPI/v8/sdk/cliproxy"
	sdkconfig "github.com/router-for-me/CLIProxyAPI/v8/sdk/config"
	"gopkg.in/yaml.v3"
)

// envRouterStateDir lets a plain (non-envelope) config specify where the router
// keeps its own state, since the C ABI carries a single string.
const envRouterStateDir = "ROUTER_STATE_DIR"

// envWritablePath is honored by CLIProxyAPI for logs, discovery and the
// management panel. Pointing it at the router state dir keeps every file the
// router writes inside <filesDir>/router/.
const envWritablePath = "WRITABLE_PATH"

const (
	startReadyTimeout   = 15 * time.Second
	stopTimeout         = 15 * time.Second
	maxOAuthBodyBytes   = 1 << 20
	maxReportedErrorLen = 4096
)

// oauthCallbackPorts are the fixed localhost ports the upstream providers
// redirect to. Ours bind 127.0.0.1 only (upstream v8.1.17 binds 0.0.0.0, see
// stripIsWebUIMiddleware below).
var oauthCallbackPorts = []struct {
	port     int
	provider string
	target   string
}{
	{1455, "codex", "/codex/callback"},
	{8085, "gemini", "/gemini/callback"},
	{54545, "anthropic", "/anthropic/callback"},
	{51121, "antigravity", "/antigravity/callback"},
}

type startEnvelope struct {
	StateDir    string          `json:"stateDir"`
	Port        int             `json:"port"`
	FallbackDNS []string        `json:"fallbackDNS"`
	Config      json.RawMessage `json:"config"`
}

type certPoolStatus struct {
	Loaded   int  `json:"loaded"`
	Fallback bool `json:"fallback"`
}

type callbackPortStatus struct {
	Port     int    `json:"port"`
	Provider string `json:"provider"`
	Bound    bool   `json:"bound"`
	Error    string `json:"error,omitempty"`
}

type statusPayload struct {
	Status        string               `json:"status"`
	BaseURL       string               `json:"baseUrl,omitempty"`
	Port          int                  `json:"port,omitempty"`
	StateDir      string               `json:"stateDir,omitempty"`
	Panel         string               `json:"panel,omitempty"`
	PanelSHA256   string               `json:"panelSha256,omitempty"`
	CallbackPorts []callbackPortStatus `json:"callbackPorts,omitempty"`
	CertPool      *certPoolStatus      `json:"certPool,omitempty"`
	Warning       string               `json:"warning,omitempty"`
	Error         string               `json:"error,omitempty"`
}

// runResult carries the Service.Run return value without sharing router.mu,
// which Start holds while waiting for readiness.
type runResult struct {
	mu  sync.Mutex
	err error
}

func (r *runResult) set(err error) {
	r.mu.Lock()
	r.err = err
	r.mu.Unlock()
}

func (r *runResult) get() error {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.err
}

type oauthForwarder struct {
	port   int
	server *http.Server
	ln     net.Listener
}

func (f *oauthForwarder) close() {
	if f == nil || f.server == nil {
		return
	}
	_ = f.server.Close()
	if f.ln != nil {
		_ = f.ln.Close()
	}
}

type routerRuntime struct {
	mu       sync.Mutex
	running  bool
	rawInput string
	cancel   context.CancelFunc
	done     chan struct{}
	result   *runResult
	stateDir string
	port     int
	svc      *cliproxy.Service
	fwd      []*oauthForwarder
	cbStatus []callbackPortStatus
	lastErr  string
	started  time.Time
}

var router = &routerRuntime{}

// startRouterPayload is the whole StartRouter implementation. It always returns
// a JSON object (never panics, never returns nil) so the C ABI and JNI layers
// only need to copy a string.
func startRouterPayload(rawConfig string) string {
	router.mu.Lock()
	defer router.mu.Unlock()

	if router.running {
		if router.rawInput == rawConfig {
			return router.statusLocked()
		}
		return errorPayload(fmt.Errorf("router already running with a different configuration"))
	}
	router.lastErr = ""

	cfg, stateDir, err := parseStartInput(rawConfig)
	if err != nil {
		return router.failLocked(err)
	}
	if err := prepareStateDir(stateDir); err != nil {
		return router.failLocked(err)
	}
	if err := ensureManagementPanel(stateDir); err != nil {
		return router.failLocked(fmt.Errorf("write management panel: %w", err))
	}
	if _, err := persistConfig(stateDir, cfg); err != nil {
		return router.failLocked(fmt.Errorf("write config: %w", err))
	}

	// Upstream resolves logs, discovery and the management panel via
	// WRITABLE_PATH; pin it so nothing escapes the app-private state dir.
	_ = os.Setenv(envWritablePath, stateDir)

	warning := ""
	if err := platformBootstrap(); err != nil {
		warning = "network bootstrap: " + err.Error()
	}

	svc, err := cliproxy.NewBuilder().
		WithConfig(cfg).
		WithConfigPath(filepath.Join(stateDir, "config.yaml")).
		WithServerOptions(sdkapi.WithMiddleware(stripIsWebUIMiddleware)).
		Build()
	if err != nil {
		return router.failLocked(fmt.Errorf("build router: %w", err))
	}

	ctx, cancel := context.WithCancel(context.Background())
	result := &runResult{}
	done := make(chan struct{})
	go func() {
		result.set(svc.Run(ctx))
		close(done)
	}()

	if err := waitForListener(done, result, cfg.Port); err != nil {
		cancel()
		waitDone(done)
		return router.failLocked(err)
	}
	if err := assertLoopbackOnly(cfg.Port); err != nil {
		cancel()
		waitDone(done)
		return router.failLocked(err)
	}

	forwarders, cbStatus := startOAuthForwarders(cfg.Port)
	router.running = true
	router.rawInput = rawConfig
	router.cancel = cancel
	router.done = done
	router.result = result
	router.stateDir = stateDir
	router.port = cfg.Port
	router.svc = svc
	router.fwd = forwarders
	router.cbStatus = cbStatus
	router.started = time.Now()

	payload := router.statusLocked()
	if warning != "" {
		var p statusPayload
		if err := json.Unmarshal([]byte(payload), &p); err == nil {
			p.Warning = warning
			if b, err := json.Marshal(p); err == nil {
				return string(b)
			}
		}
	}
	return payload
}

func (r *routerRuntime) failLocked(err error) string {
	r.lastErr = truncateString(err.Error(), maxReportedErrorLen)
	return errorPayload(err)
}

func stopRouterPayload() int {
	router.mu.Lock()
	if !router.running {
		// Idempotent stop also clears a stale start failure so status returns to
		// "stopped" without restarting the process.
		router.lastErr = ""
		router.mu.Unlock()
		return 0
	}
	forwarders := router.fwd
	cancel := router.cancel
	done := router.done
	router.mu.Unlock()

	for _, f := range forwarders {
		f.close()
	}
	cancel()

	timedOut := false
	select {
	case <-done:
	case <-time.After(stopTimeout):
		timedOut = true
	}

	router.mu.Lock()
	defer router.mu.Unlock()
	if timedOut {
		router.lastErr = "router shutdown timed out"
		return -1
	}
	router.running = false
	router.rawInput = ""
	router.cancel = nil
	router.done = nil
	router.result = nil
	router.svc = nil
	router.fwd = nil
	router.cbStatus = nil
	router.stateDir = ""
	router.port = 0
	router.lastErr = ""
	return 0
}

func routerStatusPayload() string {
	router.mu.Lock()
	defer router.mu.Unlock()
	return router.statusLocked()
}

func (r *routerRuntime) statusLocked() string {
	payload := statusPayload{Status: "stopped"}
	if r.running {
		payload.Status = "running"
		payload.BaseURL = fmt.Sprintf("http://127.0.0.1:%d", r.port)
		payload.Port = r.port
		payload.StateDir = r.stateDir
		payload.Panel = managementPanelVersion
		payload.PanelSHA256 = managementPanelSHA256
		payload.CallbackPorts = r.cbStatus
		if doneClosed(r.done) {
			if err := r.result.get(); err != nil {
				payload.Status = "error"
				payload.Error = truncateString(err.Error(), maxReportedErrorLen)
			}
		}
	}
	if certPoolInfo.LoadedCerts > 0 {
		payload.CertPool = &certPoolStatus{Loaded: certPoolInfo.LoadedCerts, Fallback: certPoolInfo.UsedFallback}
	}
	if r.lastErr != "" && payload.Status != "running" {
		payload.Status = "error"
		payload.Error = r.lastErr
	}
	return mustJSON(payload)
}

func doneClosed(done chan struct{}) bool {
	if done == nil {
		return true
	}
	select {
	case <-done:
		return true
	default:
		return false
	}
}

func waitDone(done chan struct{}) {
	select {
	case <-done:
	case <-time.After(stopTimeout):
	}
}

func errorPayload(err error) string {
	return mustJSON(statusPayload{Status: "error", Error: truncateString(err.Error(), maxReportedErrorLen)})
}

func mustJSON(v any) string {
	b, err := json.Marshal(v)
	if err != nil {
		return `{"status":"error","error":"encode status"}`
	}
	return string(b)
}

func truncateString(s string, max int) string {
	if len(s) <= max {
		return s
	}
	return s[:max] + "…"
}

// parseStartInput accepts either the envelope {stateDir,port,fallbackDNS,config}
// or a bare CLIProxyAPI config (JSON or YAML). Config text is parsed with the
// SDK parser; YAML accepts JSON, so both wire formats work. The Android
// hardening contract is applied by enforceConfig before anything is persisted.
func parseStartInput(raw string) (*sdkconfig.Config, string, error) {
	if strings.TrimSpace(raw) == "" {
		return nil, "", fmt.Errorf("empty router configuration")
	}

	configBytes := []byte(raw)
	stateDir := strings.TrimSpace(os.Getenv(envRouterStateDir))
	envelopePort := 0

	var probe map[string]json.RawMessage
	if json.Unmarshal([]byte(raw), &probe) == nil {
		if rawCfg, ok := probe["config"]; ok {
			var env startEnvelope
			if err := json.Unmarshal([]byte(raw), &env); err != nil {
				return nil, "", fmt.Errorf("parse router envelope: %w", err)
			}
			stateDir = strings.TrimSpace(env.StateDir)
			envelopePort = env.Port
			if len(rawCfg) == 0 || string(rawCfg) == "null" {
				return nil, "", fmt.Errorf("router envelope is missing config")
			}
			// A JSON string config carries YAML/JSON text verbatim.
			var configString string
			if json.Unmarshal(rawCfg, &configString) == nil {
				configBytes = []byte(configString)
			} else {
				configBytes = rawCfg
			}
			if len(env.FallbackDNS) > 0 {
				_ = os.Setenv(envAndroidFallbackDNS, strings.Join(env.FallbackDNS, ","))
			}
		}
	}

	cfg, err := sdkconfig.ParseConfigBytes(configBytes)
	if err != nil {
		return nil, "", fmt.Errorf("parse router config: %w", err)
	}
	if cfg == nil {
		return nil, "", fmt.Errorf("router config is empty")
	}
	if envelopePort > 0 {
		cfg.Port = envelopePort
	}

	if stateDir == "" {
		return nil, "", fmt.Errorf("stateDir is required (JSON envelope field or %s)", envRouterStateDir)
	}
	if !filepath.IsAbs(stateDir) {
		return nil, "", fmt.Errorf("stateDir must be absolute, got %q", stateDir)
	}
	if err := enforceConfig(cfg, filepath.Clean(stateDir)); err != nil {
		return nil, "", err
	}
	return cfg, filepath.Clean(stateDir), nil
}

// enforceConfig applies the Android hardening contract. It rejects anything
// that would expose the proxy beyond loopback instead of silently rewriting it.
func enforceConfig(cfg *sdkconfig.Config, stateDir string) error {
	host := strings.TrimSpace(cfg.Host)
	if host != "" && host != "127.0.0.1" {
		return fmt.Errorf("host must be 127.0.0.1 (loopback only), got %q", host)
	}
	cfg.Host = "127.0.0.1"

	if cfg.Port <= 0 || cfg.Port > 65535 {
		return fmt.Errorf("port must be between 1 and 65535, got %d", cfg.Port)
	}
	if strings.TrimSpace(cfg.RemoteManagement.SecretKey) == "" {
		return fmt.Errorf("remote-management.secret-key is required")
	}
	cfg.RemoteManagement.AllowRemote = false
	cfg.RemoteManagement.DisableAutoUpdatePanel = true
	cfg.RemoteManagement.DisableControlPanel = false

	cfg.RequestRetry = 0
	cfg.AuthDir = filepath.Join(stateDir, "auth")
	cfg.LoggingToFile = false
	return nil
}

func prepareStateDir(stateDir string) error {
	for _, dir := range []string{stateDir, filepath.Join(stateDir, "static"), filepath.Join(stateDir, "auth")} {
		if err := os.MkdirAll(dir, 0o700); err != nil {
			return fmt.Errorf("create %s: %w", dir, err)
		}
	}
	return nil
}

func ensureManagementPanel(stateDir string) error {
	path := filepath.Join(stateDir, "static", "management.html")
	existing, err := os.ReadFile(path)
	if err == nil && bytes.Equal(existing, managementHTML) {
		return nil
	}
	return writeFileAtomic(path, managementHTML, 0o600)
}

func persistConfig(stateDir string, cfg *sdkconfig.Config) (string, error) {
	data, err := yaml.Marshal(cfg)
	if err != nil {
		return "", err
	}
	path := filepath.Join(stateDir, "config.yaml")
	if err := writeFileAtomic(path, data, 0o600); err != nil {
		return "", err
	}
	return path, nil
}

func writeFileAtomic(path string, data []byte, perm os.FileMode) error {
	dir := filepath.Dir(path)
	tmp, err := os.CreateTemp(dir, ".tmp-*")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	cleanup := func() {
		_ = tmp.Close()
		_ = os.Remove(tmpName)
	}
	if err := tmp.Chmod(perm); err != nil {
		cleanup()
		return err
	}
	if _, err := tmp.Write(data); err != nil {
		cleanup()
		return err
	}
	if err := tmp.Sync(); err != nil {
		cleanup()
		return err
	}
	if err := tmp.Close(); err != nil {
		_ = os.Remove(tmpName)
		return err
	}
	if err := os.Rename(tmpName, path); err != nil {
		_ = os.Remove(tmpName)
		return err
	}
	return nil
}

// stripIsWebUIMiddleware removes the panel's is_webui flag before handlers see
// it. Upstream uses that flag to start its OAuth callback forwarders on
// 0.0.0.0:<port> (CLIProxyAPI#3463); without the flag the forwarders never
// start and the 127.0.0.1 ones below own the ports. The OAuth callback routes
// and the waiting goroutine behave identically without the flag.
func stripIsWebUIMiddleware(c *gin.Context) {
	if c.Request.URL != nil {
		if query := c.Request.URL.Query(); query.Has("is_webui") {
			query.Del("is_webui")
			c.Request.URL.RawQuery = query.Encode()
		}
	}
	if c.Request.Method == http.MethodPost && c.Request.Body != nil &&
		c.Request.ContentLength >= 0 && c.Request.ContentLength <= maxOAuthBodyBytes &&
		isOAuthStartPath(c.Request.URL.Path) {
		body, err := io.ReadAll(c.Request.Body)
		_ = c.Request.Body.Close()
		if err == nil {
			rewritten := body
			if bytes.Contains(body, []byte(`"is_webui"`)) {
				var fields map[string]any
				if json.Unmarshal(body, &fields) == nil {
					delete(fields, "is_webui")
					if encoded, errMarshal := json.Marshal(fields); errMarshal == nil {
						rewritten = encoded
					}
				}
			}
			c.Request.Body = io.NopCloser(bytes.NewReader(rewritten))
			c.Request.ContentLength = int64(len(rewritten))
		}
	}
	c.Next()
}

func isOAuthStartPath(path string) bool {
	return strings.Contains(path, "oauth") || strings.Contains(path, "auth-url")
}

func startOAuthForwarders(apiPort int) ([]*oauthForwarder, []callbackPortStatus) {
	apiBase := fmt.Sprintf("http://127.0.0.1:%d", apiPort)
	forwarders := make([]*oauthForwarder, 0, len(oauthCallbackPorts))
	statuses := make([]callbackPortStatus, 0, len(oauthCallbackPorts))
	for _, spec := range oauthCallbackPorts {
		status := callbackPortStatus{Port: spec.port, Provider: spec.provider}
		ln, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", spec.port))
		if err != nil {
			status.Error = truncateString(err.Error(), 200)
		} else {
			server := &http.Server{
				Handler:           oauthForwardHandler(apiBase + spec.target),
				ReadHeaderTimeout: 30 * time.Second,
			}
			go func() {
				_ = server.Serve(ln)
			}()
			forwarders = append(forwarders, &oauthForwarder{port: spec.port, server: server, ln: ln})
			status.Bound = true
		}
		statuses = append(statuses, status)
	}
	return forwarders, statuses
}

// oauthForwardHandler mirrors the callback forwarders upstream would have
// started, but only ever listens on loopback.
func oauthForwardHandler(targetBase string) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet && r.Method != http.MethodHead {
			w.Header().Set("Allow", "GET, HEAD")
			http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
			return
		}
		target := targetBase
		if raw := r.URL.RawQuery; raw != "" {
			if strings.Contains(target, "?") {
				target += "&" + raw
			} else {
				target += "?" + raw
			}
		}
		w.Header().Set("Cache-Control", "no-store")
		http.Redirect(w, r, target, http.StatusFound)
	})
}

// waitForListener waits until the API port accepts connections or the service
// exits. It never blocks longer than startReadyTimeout.
func waitForListener(done chan struct{}, result *runResult, port int) error {
	addr := fmt.Sprintf("127.0.0.1:%d", port)
	deadline := time.Now().Add(startReadyTimeout)
	for {
		select {
		case <-done:
			return fmt.Errorf("router exited before listening: %v", result.get())
		default:
		}
		conn, err := net.DialTimeout("tcp", addr, 250*time.Millisecond)
		if err == nil {
			_ = conn.Close()
			return nil
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("router did not start listening on %s within %s", addr, startReadyTimeout)
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// assertLoopbackOnly proves the API port is not reachable through a wildcard
// listener: if 0.0.0.0:<port> can still be bound, the listener is not
// loopback-scoped, so startup fails closed.
func assertLoopbackOnly(port int) error {
	for _, addr := range []string{
		fmt.Sprintf("0.0.0.0:%d", port),
		fmt.Sprintf("[::]:%d", port),
	} {
		ln, err := net.Listen("tcp", addr)
		if err == nil {
			_ = ln.Close()
			return fmt.Errorf("port %d can still be bound on %s; loopback-only bind required", port, addr)
		}
	}
	return nil
}
