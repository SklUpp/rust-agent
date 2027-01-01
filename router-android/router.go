package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/gin-gonic/gin"
	sdkapi "github.com/router-for-me/CLIProxyAPI/v8/sdk/api"
	"github.com/router-for-me/CLIProxyAPI/v8/sdk/api/handlers"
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
	maxOAuthBodyBytes   = 1 << 20
	maxReportedErrorLen = 4096
)

var (
	// startReadyTimeout and stopTimeout are variables so tests can shorten the
	// wait without sleeping for the production values.
	startReadyTimeout = 15 * time.Second
	stopTimeout       = 15 * time.Second
)

// router lifecycle states. Only "running" and "stopped" are steady states;
// "starting"/"stopping" keep Status and Stop responsive while work is in
// flight, because neither transition holds router.mu.
const (
	stateStopped  = "stopped"
	stateStarting = "starting"
	stateRunning  = "running"
	stateStopping = "stopping"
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
	OpenCodeKey *string         `json:"openCodeKey,omitempty"`
}

// applyEnvelopeOpenCodeKey sets or unsets the Go-level OPENCODE_GO_API_KEY
// from the start envelope before fingerprint or injection logic reads it.
// The key crosses IPC inside the envelope because a C setenv from Kotlin
// after Go runtime start is invisible to os.Getenv (Go reads its own
// environ snapshot), which silently left the OpenCode Go plugin disabled.
func applyEnvelopeOpenCodeKey(raw string) {
	var probe struct {
		OpenCodeKey *string `json:"openCodeKey"`
	}
	if err := json.Unmarshal([]byte(raw), &probe); err != nil || probe.OpenCodeKey == nil {
		return
	}
	applyOpenCodeGoKey(*probe.OpenCodeKey)
}

func applyOpenCodeGoKey(key string) {
	if key = strings.TrimSpace(key); key != "" {
		_ = os.Setenv(envOpenCodeGoAPIKey, key)
	} else {
		_ = os.Unsetenv(envOpenCodeGoAPIKey)
	}
}

// envelopeConfigIdentity is rawConfig with the openCodeKey field removed, so
// a key-only change compares equal to the running instance's stored input
// and the stale-key restart path in startRouterPayload can engage.
// Non-JSON inputs and envelopes without the field compare verbatim.
func envelopeConfigIdentity(raw string) string {
	var obj map[string]json.RawMessage
	if err := json.Unmarshal([]byte(raw), &obj); err != nil {
		return raw
	}
	if _, ok := obj["openCodeKey"]; !ok {
		return raw
	}
	delete(obj, "openCodeKey")
	normalized, err := json.Marshal(obj)
	if err != nil {
		return raw
	}
	return string(normalized)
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
// which must stay free while Start waits for readiness.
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
	port    int
	servers []*http.Server
	lns     []net.Listener
}

func (f *oauthForwarder) close() {
	if f == nil {
		return
	}
	for _, srv := range f.servers {
		if srv != nil {
			_ = srv.Close()
		}
	}
	for _, ln := range f.lns {
		if ln != nil {
			_ = ln.Close()
		}
	}
}

type routerRuntime struct {
	mu         sync.Mutex
	state      string
	rawInput   string
	cancel     context.CancelFunc
	done       chan struct{}
	result     *runResult
	stateDir   string
	port       int
	nonce      string
	svc        *cliproxy.Service
	fwd        []*oauthForwarder
	cbStatus   []callbackPortStatus
	lastErr    string
	started    time.Time
	generation uint64
	// orphanDone tracks a timed-out instance whose Run goroutine is still
	// alive; Start refuses to overlap it until it closes.
	orphanDone chan struct{}
	// openCodeKeyFp is the fingerprint of OPENCODE_GO_API_KEY captured when
	// this instance reached running; "" means the key was absent. It lets a
	// later Start with identical config but a changed env key restart
	// instead of early-returning on a stale key. Never holds key material.
	openCodeKeyFp string
}

var router = &routerRuntime{state: stateStopped}

// openCodeKeyFingerprint returns a short sha256 hex prefix of the current
// OPENCODE_GO_API_KEY, or "" when absent. Safe to log (present/absent plus
// this prefix only); the key itself never enters logs or status payloads.
func openCodeKeyFingerprint() string {
	key := os.Getenv(envOpenCodeGoAPIKey)
	if key == "" {
		return ""
	}
	sum := sha256.Sum256([]byte(key))
	return hex.EncodeToString(sum[:4])
}

// startRouterPayload is the whole StartRouter implementation. It always returns
// a JSON object (never panics, never returns nil) so the C ABI and JNI layers
// only need to copy a string.
func startRouterPayload(rawConfig string) string {
	installRouterLogcat()
	identity := envelopeConfigIdentity(rawConfig)
	prevKey, prevKeyPresent := os.LookupEnv(envOpenCodeGoAPIKey)
	committed := false
	defer func() {
		if committed {
			return
		}
		// A failed or rejected start must not mutate the process env: a
		// later plain start would otherwise inherit this start's key.
		if prevKeyPresent {
			_ = os.Setenv(envOpenCodeGoAPIKey, prevKey)
		} else {
			_ = os.Unsetenv(envOpenCodeGoAPIKey)
		}
	}()
	applyEnvelopeOpenCodeKey(rawConfig)
	currentFp := openCodeKeyFingerprint()
	routerInfo("startRouterPayload requested (bytes=%d, opencodeKeyFp=%q)", len(rawConfig), currentFp)
	router.mu.Lock()
	switch router.state {
	case stateRunning:
		if router.rawInput == identity {
			if router.openCodeKeyFp == currentFp {
				committed = true
				payload := router.statusLocked()
				router.mu.Unlock()
				return payload
			}
			// Identical config but the env key changed since this
			// instance started: stop it, then re-enter so the fresh
			// start (and its orphan/starting checks) runs with the
			// new env. Must not hold router.mu across Stop.
			runningFp := router.openCodeKeyFp
			router.mu.Unlock()
			routerInfo("router running with stale opencode key (fp=%q), restarting for fp=%q", runningFp, currentFp)
			if code := stopRouterPayload(); code != 0 {
				return errorPayload(fmt.Errorf("router shutdown timed out during restart"))
			}
			payload := startRouterPayload(rawConfig)
			if statusPayloadIsRunning(payload) {
				committed = true
			}
			return payload
		}
		router.mu.Unlock()
		return errorPayload(fmt.Errorf("router already running with a different configuration"))
	case stateStarting, stateStopping:
		router.mu.Unlock()
		return errorPayload(fmt.Errorf("router is %s", router.stateSnapshot()))
	}
	if router.orphanDone != nil {
		if !doneClosed(router.orphanDone) {
			router.mu.Unlock()
			return errorPayload(fmt.Errorf("previous router instance is still shutting down"))
		}
		router.orphanDone = nil
	}
	router.generation++
	generation := router.generation
	router.state = stateStarting
	router.rawInput = identity
	router.lastErr = ""
	router.mu.Unlock()

	fail := func(err error) string {
		routerError("startRouterPayload failed: %v", err)
		router.mu.Lock()
		router.resetStoppedLocked()
		router.lastErr = truncateString(err.Error(), maxReportedErrorLen)
		router.mu.Unlock()
		return errorPayload(err)
	}
	cfg, stateDir, fallbackDNS, rawMgmtKey, err := parseStartConfig(rawConfig)
	if err != nil {
		return fail(err)
	}
	if err := prepareStateDir(stateDir); err != nil {
		return fail(err)
	}
	if err := ensureManagementPanel(stateDir); err != nil {
		return fail(fmt.Errorf("management panel: %w", err))
	}
	cfg = mergeExistingConfigRaw(stateDir, cfg)
	if err := enforceConfig(cfg, stateDir); err != nil {
		return fail(err)
	}
	if _, err := persistConfig(stateDir, cfg); err != nil {
		return fail(fmt.Errorf("write config: %w", err))
	}
	if err := prepareProcessEnv(stateDir, fallbackDNS); err != nil {
		return fail(err)
	}

	warning := ""
	if err := platformBootstrap(); err != nil {
		warning = "network bootstrap: " + err.Error()
		routerWarn("%s", warning)
	}
	nonce, err := newReadyNonce()
	if err != nil {
		return fail(err)
	}
	panelSessionToken, err := newReadyNonce()
	if err != nil {
		return fail(err)
	}

	svc, err := cliproxy.NewBuilder().
		WithConfig(cfg).
		WithConfigPath(filepath.Join(stateDir, "config.yaml")).
		WithServerOptions(
			sdkapi.WithMiddleware(
				loopbackHostOriginMiddleware(cfg.Port),
				panelSessionMiddleware(rawMgmtKey, panelSessionToken),
				stripIsWebUIMiddleware,
			),
			sdkapi.WithRouterConfigurator(func(engine *gin.Engine, _ *handlers.BaseAPIHandler, _ *sdkconfig.Config) {
				engine.GET("/_aragent_ready/"+nonce, func(c *gin.Context) {
					c.String(http.StatusOK, nonce)
				})
			}),
		).
		Build()
	if err != nil {
		return fail(fmt.Errorf("build router: %w", err))
	}

	ctx, cancel := context.WithCancel(context.Background())
	result := &runResult{}
	done := make(chan struct{})

	router.mu.Lock()
	if router.state != stateStarting || router.generation != generation {
		router.mu.Unlock()
		cancel()
		router.finishAbortedStart(generation)
		return errorPayload(fmt.Errorf("router start aborted"))
	}
	router.cancel = cancel
	router.done = done
	router.result = result
	router.svc = svc
	router.stateDir = stateDir
	router.port = cfg.Port
	router.nonce = nonce
	router.mu.Unlock()

	go func() {
		routerInfo("CLIProxyAPI Service.Run starting on 127.0.0.1:%d (gen=%d)", cfg.Port, generation)
		errRun := svc.Run(ctx)
		routerInfo("CLIProxyAPI Service.Run exited (gen=%d err=%v)", generation, errRun)
		result.set(errRun)
		close(done)
		router.reapExitedInstance(done, errRun)
	}()
	if err := waitForReady(done, result, cfg.Port, nonce); err != nil {
		cancel()
		if !waitDone(done) {
			router.recordOrphan(done)
		}
		return fail(err)
	}
	if err := verifyLoopbackListeners(cfg.Port); err != nil {
		cancel()
		if !waitDone(done) {
			router.recordOrphan(done)
		}
		return fail(err)
	}

	forwarders, cbStatus := startOAuthForwarders(cfg.Port)

	router.mu.Lock()
	if router.state != stateStarting || router.generation != generation {
		router.mu.Unlock()
		for _, f := range forwarders {
			f.close()
		}
		cancel()
		if !waitDone(done) {
			router.recordOrphan(done)
		}
		router.finishAbortedStart(generation)
		return errorPayload(fmt.Errorf("router start aborted"))
	}
	committed = true
	router.state = stateRunning
	router.fwd = forwarders
	router.cbStatus = cbStatus
	router.started = time.Now()
	router.openCodeKeyFp = openCodeKeyFingerprint()
	payload := router.statusLocked()
	router.mu.Unlock()
	routerInfo("router running port=%d stateDir=%s callbackPorts=%d", cfg.Port, stateDir, len(cbStatus))
	if warning != "" {
		var p statusPayload
		if err := json.Unmarshal([]byte(payload), &p); err == nil {
			p.Warning = warning
			if b, errMarshal := json.Marshal(p); errMarshal == nil {
				return string(b)
			}
		}
	}
	return payload
}

// reapExitedInstance updates shared state when Service.Run returns on its own.
// Stop transitions to stateStopping first, so this never races a deliberate
// shutdown into a false "stopped with error".
func (r *routerRuntime) reapExitedInstance(done chan struct{}, errRun error) {
	var toClose []*oauthForwarder
	r.mu.Lock()
	if r.orphanDone == done {
		r.orphanDone = nil
	}
	if r.done == done {
		toClose = r.fwd
		r.fwd = nil
		r.cbStatus = nil
		if r.state == stateStarting || r.state == stateRunning {
			r.resetStoppedLocked()
			if errRun != nil && !errors.Is(errRun, context.Canceled) {
				routerError("router exited unexpectedly: %v", errRun)
				r.lastErr = truncateString(errRun.Error(), maxReportedErrorLen)
			}
		}
	}
	r.mu.Unlock()
	for _, f := range toClose {
		f.close()
	}
}

func (r *routerRuntime) stateSnapshot() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.state
}

// finishAbortedStart returns a start that lost the race with Stop to "stopped".
// Stop marks the router stopping and then waits for that state to clear; without
// this the wait would only end at its timeout.
func (r *routerRuntime) finishAbortedStart(generation uint64) {
	r.mu.Lock()
	if r.generation == generation && r.state == stateStopping {
		r.resetStoppedLocked()
		r.lastErr = ""
	}
	r.mu.Unlock()
}

// resetStoppedLocked clears the active instance while preserving lastErr. The
// caller must hold r.mu unless documented otherwise.
func (r *routerRuntime) resetStoppedLocked() {
	restoreRouterTMPDIR()
	r.state = stateStopped
	r.rawInput = ""
	r.openCodeKeyFp = ""
	r.cancel = nil
	r.done = nil
	r.result = nil
	r.svc = nil
	r.stateDir = ""
	r.port = 0
	r.nonce = ""
	r.cbStatus = nil
}

func stopRouterPayload() int {
	installRouterLogcat()
	routerInfo("stopRouterPayload requested")
	router.mu.Lock()
	if router.state == stateStopped {
		router.lastErr = ""
		router.mu.Unlock()
		routerDebug("stopRouterPayload: already stopped")
		return 0
	}
	router.state = stateStopping
	forwarders := router.fwd
	router.fwd = nil
	router.cbStatus = nil
	cancel := router.cancel
	router.mu.Unlock()

	for _, f := range forwarders {
		f.close()
	}
	if cancel != nil {
		cancel()
	}

	deadline := time.Now().Add(stopTimeout)
	for {
		router.mu.Lock()
		done := router.done
		state := router.state
		router.mu.Unlock()

		if done == nil {
			if state == stateStopped {
				return 0
			}
			if time.Now().After(deadline) {
				return router.abandonTimedOut(nil)
			}
			time.Sleep(20 * time.Millisecond)
			continue
		}
		select {
		case <-done:
			router.mu.Lock()
			if router.done == done && router.state == stateStopping {
				router.resetStoppedLocked()
				router.lastErr = ""
			}
			router.mu.Unlock()
			return 0
		default:
		}
		if time.Now().After(deadline) {
			return router.abandonTimedOut(done)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// abandonTimedOut marks the instance stopped even though its Run goroutine has
// not returned, and remembers the channel so a new Start cannot overlap it.
func (r *routerRuntime) abandonTimedOut(done chan struct{}) int {
	routerError("router shutdown timed out after %s", stopTimeout)
	r.mu.Lock()
	defer r.mu.Unlock()
	r.resetStoppedLocked()
	r.orphanDone = done
	r.lastErr = "router shutdown timed out"
	return -1
}

// recordOrphan remembers a still-running instance whose shutdown wait timed
// out on a start-failure path, mirroring abandonTimedOut's stop path: the
// caller then resets to stopped, but the orphan channel survives
// resetStoppedLocked (which never clears orphanDone) so the next Start
// refuses to overlap the hung Run until reapExitedInstance clears it.
func (r *routerRuntime) recordOrphan(done chan struct{}) {
	if done == nil {
		return
	}
	routerError("router start cleanup timed out after %s; tracking orphan instance", stopTimeout)
	r.mu.Lock()
	defer r.mu.Unlock()
	if !doneClosed(done) {
		r.orphanDone = done
	}
}

func routerStatusPayload() string {
	router.mu.Lock()
	defer router.mu.Unlock()
	return router.statusLocked()
}

func (r *routerRuntime) statusLocked() string {
	payload := statusPayload{Status: r.state}
	switch r.state {
	case stateRunning:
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
	case stateStopped:
		if r.lastErr != "" {
			payload.Status = "error"
			payload.Error = r.lastErr
		}
	}
	info := certPoolSnapshot()
	if info.LoadedCerts > 0 {
		payload.CertPool = &certPoolStatus{Loaded: info.LoadedCerts, Fallback: info.UsedFallback}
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

// waitDone blocks until done closes or stopTimeout elapses and reports
// whether done closed: start-failure paths record an orphan instance
// when it did not, mirroring the stop path's abandonTimedOut.
func waitDone(done chan struct{}) bool {
	if done == nil {
		return true
	}
	timer := time.NewTimer(stopTimeout)
	defer timer.Stop()
	select {
	case <-done:
		return true
	case <-timer.C:
		return false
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

func newReadyNonce() (string, error) {
	buf := make([]byte, 16)
	if _, err := rand.Read(buf); err != nil {
		return "", fmt.Errorf("generate readiness nonce: %w", err)
	}
	return hex.EncodeToString(buf), nil
}

// parseStartConfig accepts either the envelope {stateDir,port,fallbackDNS,config}
// or a bare CLIProxyAPI config (JSON or YAML). Config text is parsed with the
// SDK parser; YAML accepts JSON, so both wire formats work. It validates the
// stateDir and applies envelope secrets, but leaves the Android hardening
// contract to enforceConfig after prepareStateDir.
type rawMgmtMeta struct {
	RemoteManagement struct {
		SecretKey string `yaml:"secret-key"`
	} `yaml:"remote-management"`
}

func parseStartConfig(raw string) (*sdkconfig.Config, string, []string, string, error) {
	if strings.TrimSpace(raw) == "" {
		return nil, "", nil, "", fmt.Errorf("empty router configuration")
	}

	configBytes := []byte(raw)
	stateDir := strings.TrimSpace(os.Getenv(envRouterStateDir))
	envelopePort := 0
	var fallbackDNS []string

	var probe map[string]json.RawMessage
	if json.Unmarshal([]byte(raw), &probe) == nil {
		if rawCfg, ok := probe["config"]; ok {
			var env startEnvelope
			if err := json.Unmarshal([]byte(raw), &env); err != nil {
				return nil, "", nil, "", fmt.Errorf("parse router envelope: %w", err)
			}
			stateDir = strings.TrimSpace(env.StateDir)
			if env.OpenCodeKey != nil {
				applyOpenCodeGoKey(*env.OpenCodeKey)
			}
			envelopePort = env.Port
			fallbackDNS = append([]string(nil), env.FallbackDNS...)
			if len(rawCfg) == 0 || string(rawCfg) == "null" {
				return nil, "", nil, "", fmt.Errorf("router envelope is missing config")
			}
			// A JSON string config carries YAML/JSON text verbatim.
			var configString string
			if json.Unmarshal(rawCfg, &configString) == nil {
				configBytes = []byte(configString)
			} else {
				configBytes = rawCfg
			}
		}
	}

	configBytes = injectOpenCodeGoPluginConfig(configBytes)

	var meta rawMgmtMeta
	_ = yaml.Unmarshal(configBytes, &meta)
	rawMgmtKey := strings.TrimSpace(meta.RemoteManagement.SecretKey)

	cfg, err := sdkconfig.ParseConfigBytes(configBytes)
	if err != nil {
		return nil, "", nil, "", fmt.Errorf("parse router config: %w", err)
	}
	if cfg == nil {
		return nil, "", nil, "", fmt.Errorf("router config is empty")
	}
	if envelopePort > 0 {
		cfg.Port = envelopePort
	}

	if stateDir == "" {
		return nil, "", nil, "", fmt.Errorf("stateDir is required (JSON envelope field or %s)", envRouterStateDir)
	}
	if !filepath.IsAbs(stateDir) {
		return nil, "", nil, "", fmt.Errorf("stateDir must be absolute, got %q", stateDir)
	}
	stateDir = filepath.Clean(stateDir)
	return cfg, stateDir, fallbackDNS, rawMgmtKey, nil
}

// parseStartInput parses and enforces the Android hardening contract. Runtime
// starts call parseStartConfig first so prepareStateDir runs before
// enforceConfig (which touches process-wide env and plugin extraction).
func parseStartInput(raw string) (*sdkconfig.Config, string, []string, string, error) {
	cfg, stateDir, fallbackDNS, rawMgmtKey, err := parseStartConfig(raw)
	if err != nil {
		return nil, "", nil, "", err
	}
	if err := enforceConfig(cfg, stateDir); err != nil {
		return nil, "", nil, "", err
	}
	return cfg, stateDir, fallbackDNS, rawMgmtKey, nil
}

// enforceConfig applies the Android hardening contract. It rejects anything
// that would expose the proxy beyond loopback and disables every optional
// listener upstream can start on its own.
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

	// No auxiliary listeners: pprof and HTTPS would open extra sockets, and
	// mDNS advertises the router on the LAN.
	cfg.Pprof.Enable = false
	cfg.TLS.Enable = false
	cfg.Discovery.Enabled = false

	cfg.RequestRetry = 0
	cfg.AuthDir = filepath.Join(stateDir, "auth")
	cfg.LoggingToFile = true
	if strings.TrimSpace(cfg.Plugins.Dir) == "" || !filepath.IsAbs(cfg.Plugins.Dir) {
		cfg.Plugins.Dir = filepath.Join(stateDir, "plugins")
	}
	// The gate controls only enablement, not extraction: except for an
	// explicit "0", the embedded binary is always extracted so the
	// management panel can discover the plugin (ListPlugins) and persist
	// its api-keys via PutPluginConfig even before the gate turns it on.
	// An explicit "0" disables the instance and removes any previously
	// extracted binary so upstream discovery cannot find it, while the
	// global Plugins.Enabled is left untouched. A live gate additionally
	// forces an existing instance on in memory and enables plugins.
	if on, explicit := openCodeGoPluginEnvEnabled(); explicit && !on {
		setOpenCodeGoPluginInstanceEnabled(cfg, false)
		if err := os.Remove(openCodeGoPluginPath(cfg.Plugins.Dir)); err != nil && !os.IsNotExist(err) {
			return fmt.Errorf("remove opencode-go plugin: %w", err)
		}
	} else {
		extracted, err := extractOpenCodeGoPlugin(cfg.Plugins.Dir)
		if err != nil {
			return fmt.Errorf("extract opencode-go plugin: %w", err)
		}
		if openCodeGoPluginEnabled(cfg) {
			setOpenCodeGoPluginInstanceEnabled(cfg, true)
			if extracted {
				cfg.Plugins.Enabled = true
			}
		}
	}
	if cfg.LogsMaxTotalSizeMB <= 0 || cfg.LogsMaxTotalSizeMB > 5 {
		cfg.LogsMaxTotalSizeMB = 5
	}

	// Process-wide settings are only changed after validation, so an invalid
	// StartRouter call cannot redirect logging or retune the Go runtime.
	// WRITABLE_PATH must be set before ConfigureLogging so ResolveLogDirectory
	// anchors main.log and the management log endpoints at <stateDir>/logs.
	_ = os.Setenv(envWritablePath, stateDir)
	cliproxy.ApplyAndroidRuntimeTuning()
	if err := cliproxy.ConfigureLogging(cfg); err != nil {
		return fmt.Errorf("configure logging: %w", err)
	}
	ensureRouterLogcatHook()
	return nil
}

func prepareStateDir(stateDir string) error {
	for _, dir := range []string{
		stateDir,
		filepath.Join(stateDir, "static"),
		filepath.Join(stateDir, "auth"),
		filepath.Join(stateDir, "logs"),
		filepath.Join(stateDir, "home"),
		filepath.Join(stateDir, "plugins"),
		filepath.Join(stateDir, "tmp"),
	} {
		if err := os.MkdirAll(dir, 0o700); err != nil {
			return fmt.Errorf("create %s: %w", dir, err)
		}
	}
	return nil
}

// prepareProcessEnv is called only after the configuration passed validation, so
// an invalid StartRouter call never mutates the process environment.
func prepareProcessEnv(stateDir string, fallbackDNS []string) error {
	home := filepath.Join(stateDir, "home")
	if err := os.MkdirAll(home, 0o700); err != nil {
		return fmt.Errorf("create home: %w", err)
	}
	_ = os.Setenv("HOME", home)
	_ = os.Setenv(envWritablePath, stateDir)
	// Keep plugin shim extraction and shadow copies out of /data/local/tmp,
	// which is not writable from the app sandbox on recent Android releases.
	setRouterTMPDIR(filepath.Join(stateDir, "tmp"))
	if len(fallbackDNS) > 0 {
		_ = os.Setenv(envAndroidFallbackDNS, strings.Join(fallbackDNS, ","))
	} else {
		// Do not let a previous start's fallback resolver stick.
		_ = os.Unsetenv(envAndroidFallbackDNS)
	}
	return nil
}

// TMPDIR is process-wide, so the router remembers the value it replaced and
// restores it when the instance stops. That keeps an embedding process (and
// its tests) from inheriting a TMPDIR that points into a deleted state dir.
var routerTMPDir struct {
	mu       sync.Mutex
	previous string
	saved    bool
}

func setRouterTMPDIR(dir string) {
	routerTMPDir.mu.Lock()
	if !routerTMPDir.saved {
		routerTMPDir.previous = os.Getenv("TMPDIR")
		routerTMPDir.saved = true
	}
	routerTMPDir.mu.Unlock()
	_ = os.Setenv("TMPDIR", dir)
}

func restoreRouterTMPDIR() {
	routerTMPDir.mu.Lock()
	previous, saved := routerTMPDir.previous, routerTMPDir.saved
	routerTMPDir.saved = false
	routerTMPDir.previous = ""
	routerTMPDir.mu.Unlock()
	if !saved {
		return
	}
	if previous == "" {
		_ = os.Unsetenv("TMPDIR")
		return
	}
	_ = os.Setenv("TMPDIR", previous)
}

func ensureManagementPanel(stateDir string) error {
	path := filepath.Join(stateDir, "static", "management.html")
	existing, readErr := os.ReadFile(path)
	if readErr != nil || !bytes.Equal(existing, managementHTML) {
		if err := writeFileAtomic(path, managementHTML, 0o600); err != nil {
			return err
		}
		existing, readErr = os.ReadFile(path)
		if readErr != nil {
			return readErr
		}
	}
	if !bytes.Equal(existing, managementHTML) {
		return fmt.Errorf("verification failed for %s", path)
	}
	return nil
}

// mergeExistingConfigRaw preserves user-configured providers, aliases, and
// extra API keys stored in <stateDir>/config.yaml across router restarts while
// re-applying the host/port/management secret. The Android hardening contract
// is applied by enforceConfig afterwards.
func mergeExistingConfigRaw(stateDir string, incoming *sdkconfig.Config) *sdkconfig.Config {
	configPath := filepath.Join(stateDir, "config.yaml")
	rawDisk, err := os.ReadFile(configPath)
	if err != nil {
		if !os.IsNotExist(err) {
			routerWarn("read existing config %s failed: %v; using fresh config", configPath, err)
		}
		return incoming
	}
	if len(bytes.TrimSpace(rawDisk)) == 0 {
		return incoming
	}
	// Inject the plugin entry into the on-disk config before parsing so it
	// survives the merge (and the later persist) instead of only appearing
	// in configs that arrive with this start.
	existing, err := sdkconfig.ParseConfigBytes(injectOpenCodeGoPluginConfig(rawDisk))
	if err != nil || existing == nil {
		routerWarn("parse existing config %s failed: %v; using fresh config", configPath, err)
		return incoming
	}
	existing.Host = incoming.Host
	existing.Port = incoming.Port
	existing.RemoteManagement.SecretKey = incoming.RemoteManagement.SecretKey
	existing.APIKeys = mergeAPIKeys(incoming.APIKeys, existing.APIKeys)
	return existing
}

// mergeExistingConfig merges an existing on-disk config and enforces the
// Android contract. The runtime path calls mergeExistingConfigRaw and enforces
// the merged config once after prepareStateDir.
func mergeExistingConfig(stateDir string, incoming *sdkconfig.Config) *sdkconfig.Config {
	merged := mergeExistingConfigRaw(stateDir, incoming)
	if merged == incoming {
		return incoming
	}
	if err := enforceConfig(merged, stateDir); err != nil {
		routerWarn("enforce merged config failed: %v; using fresh config", err)
		return incoming
	}
	return merged
}

func mergeAPIKeys(required, existing []string) []string {
	seen := make(map[string]struct{}, len(required)+len(existing))
	out := make([]string, 0, len(required)+len(existing))
	for _, list := range [][]string{required, existing} {
		for _, raw := range list {
			k := strings.TrimSpace(raw)
			if k == "" {
				continue
			}
			if _, ok := seen[k]; ok {
				continue
			}
			seen[k] = struct{}{}
			out = append(out, k)
		}
	}
	return out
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

const panelSessionCookieName = "aragent_mgmt_session"

func constantTimeEqual(a, b string) bool {
	if a == "" || len(a) != len(b) {
		return false
	}
	return subtle.ConstantTimeCompare([]byte(a), []byte(b)) == 1
}

func requestMgmtSecretMatches(r *http.Request, rawMgmtKey string) bool {
	if rawMgmtKey == "" || r == nil {
		return false
	}
	if hdr := strings.TrimSpace(r.Header.Get("X-Management-Key")); constantTimeEqual(hdr, rawMgmtKey) {
		return true
	}
	auth := strings.TrimSpace(r.Header.Get("Authorization"))
	const bearer = "Bearer "
	if len(auth) > len(bearer) && strings.EqualFold(auth[:len(bearer)], bearer) {
		return constantTimeEqual(strings.TrimSpace(auth[len(bearer):]), rawMgmtKey)
	}
	return false
}

// loopbackHostOriginMiddleware rejects requests whose Host is not a loopback
// authority for the router port (DNS-rebinding guard: a hostile page resolving
// its own domain to 127.0.0.1 still sends Host: evil.example) and any request
// carrying an Origin that is not the local panel itself (cross-origin guard
// for state-changing requests; SameSite cookies already block the common
// case). Requests without Origin (curl, native fetch, readiness probe) pass.
func loopbackHostOriginMiddleware(port int) gin.HandlerFunc {
	allowed := map[string]bool{
		fmt.Sprintf("127.0.0.1:%d", port): true,
		fmt.Sprintf("localhost:%d", port): true,
		fmt.Sprintf("[::1]:%d", port):     true,
	}
	isAllowedAuthority := func(authority string) bool {
		return allowed[strings.ToLower(strings.TrimSpace(authority))]
	}
	return func(c *gin.Context) {
		if c.Request == nil {
			c.AbortWithStatusJSON(http.StatusForbidden, gin.H{"error": "forbidden host"})
			return
		}
		if !isAllowedAuthority(c.Request.Host) {
			routerWarn("loopbackHostOriginMiddleware 403 host=%q", c.Request.Host)
			c.AbortWithStatusJSON(http.StatusForbidden, gin.H{"error": "forbidden host"})
			return
		}
		if origin := c.Request.Header.Get("Origin"); origin != "" {
			lower := strings.ToLower(strings.TrimSpace(origin))
			authority := strings.TrimPrefix(lower, "http://")
			if authority == lower {
				authority = strings.TrimPrefix(lower, "https://")
			}
			if authority == lower || strings.HasPrefix(authority, "http://") ||
				strings.HasPrefix(authority, "https://") || !isAllowedAuthority(authority) {
				routerWarn("loopbackHostOriginMiddleware 403 origin=%q", origin)
				c.AbortWithStatusJSON(http.StatusForbidden, gin.H{"error": "forbidden origin"})
				return
			}
		}
		c.Next()
	}
}

// panelSessionMiddleware issues an HttpOnly SameSite=Strict session cookie on
// authenticated GET /management.html loads and swaps valid session cookies back
// to the real management secret for /v0/management/* API requests so the secret
// never enters WebView JS/DOM/localStorage.
func panelSessionMiddleware(rawMgmtKey, sessionToken string) gin.HandlerFunc {
	return func(c *gin.Context) {
		if c.Request == nil || c.Request.URL == nil {
			c.Next()
			return
		}
		path := c.Request.URL.Path
		if path == "/management.html" && c.Request.Method == http.MethodGet {
			if requestMgmtSecretMatches(c.Request, rawMgmtKey) {
				routerDebug("issued HttpOnly panel session cookie for /management.html")
				http.SetCookie(c.Writer, &http.Cookie{
					Name:     panelSessionCookieName,
					Value:    sessionToken,
					Path:     "/",
					HttpOnly: true,
					SameSite: http.SameSiteStrictMode,
				})
			} else {
				routerWarn("GET /management.html without matching management key")
			}
			c.Next()
			return
		}
		if path == "/v0/management" || strings.HasPrefix(path, "/v0/management/") ||
			path == "/v8/management" || strings.HasPrefix(path, "/v8/management/") {
			if cookie, err := c.Request.Cookie(panelSessionCookieName); err == nil &&
				constantTimeEqual(cookie.Value, sessionToken) {
				c.Request.Header.Set("Authorization", "Bearer "+rawMgmtKey)
				c.Request.Header.Set("X-Management-Key", rawMgmtKey)
			} else {
				routerDebug("management API request without valid session cookie: %s", path)
			}
		}
		c.Next()
	}
}

// stripIsWebUIMiddleware removes the panel's is_webui flag before handlers see
// it. Upstream uses that flag to start its OAuth callback forwarders on
// 0.0.0.0:<port> (CLIProxyAPI#3463); without the flag the forwarders never
// start and the 127.0.0.1 ones below own the ports. The OAuth callback routes
// and the waiting goroutine behave identically without the flag.
//
// OAuth-start requests are read fully (chunked or fixed length) and fail closed:
// if the flag survives in any encoding we answer 400 instead of letting upstream
// open a wildcard listener.
func stripIsWebUIMiddleware(c *gin.Context) {
	if c.Request.URL == nil {
		c.Next()
		return
	}
	if query := c.Request.URL.Query(); query != nil {
		removed := false
		for key := range query {
			if strings.EqualFold(key, "is_webui") {
				delete(query, key)
				removed = true
			}
		}
		if removed {
			c.Request.URL.RawQuery = query.Encode()
		}
	}
	if !isOAuthStartPath(c.Request.URL.Path) || c.Request.Body == nil {
		c.Next()
		return
	}

	body, readErr := io.ReadAll(io.LimitReader(c.Request.Body, maxOAuthBodyBytes+1))
	_ = c.Request.Body.Close()
	if readErr != nil {
		routerWarn("stripIsWebUIMiddleware 400 read error: %v", readErr)
		c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "cannot read oauth request body"})
		return
	}
	if len(body) > maxOAuthBodyBytes {
		routerWarn("stripIsWebUIMiddleware 400 body too large (%d bytes)", len(body))
		c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "oauth request body too large"})
		return
	}

	rewritten := body
	if len(body) > 0 {
		if isJSONContentType(c.ContentType()) {
			var fields map[string]any
			if err := json.Unmarshal(body, &fields); err != nil {
				routerWarn("stripIsWebUIMiddleware 400 invalid json: %v", err)
				c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "invalid oauth json body"})
				return
			}
			for key := range fields {
				if strings.EqualFold(key, "is_webui") {
					delete(fields, key)
				}
			}
			encoded, errMarshal := json.Marshal(fields)
			if errMarshal != nil {
				routerWarn("stripIsWebUIMiddleware 400 json marshal: %v", errMarshal)
				c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "invalid oauth json body"})
				return
			}
			rewritten = encoded
		} else if looksLikeJSONObject(body) {
			// Upstream json.Unmarshals the OAuth body even when the client
			// sends a non-JSON Content-Type, so decode JSON-looking bodies
			// before applying the raw form detector. That catches escaped
			// keys such as is\u005fwebui that never appear literally.
			var fields map[string]any
			if err := json.Unmarshal(body, &fields); err != nil {
				routerWarn("stripIsWebUIMiddleware 400 invalid json-like body: %v", err)
				c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "invalid oauth json body"})
				return
			}
			for key := range fields {
				if strings.EqualFold(key, "is_webui") {
					routerWarn("stripIsWebUIMiddleware 400 rejected is_webui in non-JSON content type")
					c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "is_webui is not accepted"})
					return
				}
			}
		} else if bodyCarriesIsWebUI(body) {
			// Form, multipart or any other encoding would reach upstream intact.
			routerWarn("stripIsWebUIMiddleware 400 rejected non-JSON is_webui payload")
			c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "is_webui is not accepted"})
			return
		}
	}
	if bodyCarriesIsWebUI(rewritten) {
		routerWarn("stripIsWebUIMiddleware 400 is_webui survived rewrite")
		c.AbortWithStatusJSON(http.StatusBadRequest, gin.H{"error": "is_webui is not accepted"})
		return
	}

	c.Request.Body = io.NopCloser(bytes.NewReader(rewritten))
	c.Request.ContentLength = int64(len(rewritten))
	c.Request.Header.Set("Content-Length", strconv.Itoa(len(rewritten)))
	c.Request.TransferEncoding = nil
	c.Next()
}

// looksLikeJSONObject reports whether body starts with a JSON object. Upstream
// decodes OAuth request bodies as JSON regardless of the declared Content-Type,
// so the middleware must not trust Content-Type to skip JSON inspection.
func looksLikeJSONObject(body []byte) bool {
	trimmed := bytes.TrimSpace(body)
	return len(trimmed) > 0 && trimmed[0] == '{'
}

// bodyCarriesIsWebUI detects the flag in raw or URL-encoded form keys. Form
// bodies spell the key as is_webui, IS_WEBUI or percent-encoded is%5Fwebui;
// upstream decodes form keys, so fail closed on any equivalent spelling.
func bodyCarriesIsWebUI(body []byte) bool {
	if len(body) == 0 {
		return false
	}
	if bytes.Contains(bytes.ToLower(body), []byte("is_webui")) {
		return true
	}
	for _, part := range strings.Split(string(body), "&") {
		rawKey, _, _ := strings.Cut(part, "=")
		key, err := url.QueryUnescape(rawKey)
		if err == nil && strings.EqualFold(key, "is_webui") {
			return true
		}
	}
	return false
}

// statusPayloadIsRunning reports whether a startRouterPayload result carries a
// running router status, used by the key-change restart to decide whether the
// new key became committed.
func statusPayloadIsRunning(payload string) bool {
	var status statusPayload
	if err := json.Unmarshal([]byte(payload), &status); err != nil {
		return false
	}
	return status.Status == stateRunning
}

func isJSONContentType(contentType string) bool {
	mediaType := strings.TrimSpace(strings.SplitN(contentType, ";", 2)[0])
	return strings.EqualFold(mediaType, "application/json")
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
			handler := oauthForwardHandler(apiBase + spec.target)
			server := &http.Server{
				Handler:           handler,
				ReadHeaderTimeout: 30 * time.Second,
			}
			go func() {
				_ = server.Serve(ln)
			}()
			fwd := &oauthForwarder{
				port:    spec.port,
				servers: []*http.Server{server},
				lns:     []net.Listener{ln},
			}
			// Best-effort IPv6 loopback listener so localhost resolving to ::1 still hits the forwarder.
			if ln6, err6 := net.Listen("tcp6", fmt.Sprintf("[::1]:%d", spec.port)); err6 == nil {
				server6 := &http.Server{
					Handler:           handler,
					ReadHeaderTimeout: 30 * time.Second,
				}
				go func() {
					_ = server6.Serve(ln6)
				}()
				fwd.servers = append(fwd.servers, server6)
				fwd.lns = append(fwd.lns, ln6)
			}
			forwarders = append(forwarders, fwd)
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

// waitForReady requires a per-start nonce served by our own route on
// 127.0.0.1:<port>. A successful HTTP response with the wrong body means another
// process owns the port, so startup fails instead of trusting a foreign server.
func waitForReady(done chan struct{}, result *runResult, port int, nonce string) error {
	url := fmt.Sprintf("http://127.0.0.1:%d/_aragent_ready/%s", port, nonce)
	client := &http.Client{
		Timeout: 1 * time.Second,
		Transport: &http.Transport{
			Proxy:             nil,
			DisableKeepAlives: true,
		},
	}
	deadline := time.Now().Add(startReadyTimeout)
	for {
		select {
		case <-done:
			return fmt.Errorf("router exited before listening: %v", result.get())
		default:
		}
		response, err := client.Get(url)
		if err == nil {
			body, _ := io.ReadAll(io.LimitReader(response.Body, 256))
			_ = response.Body.Close()
			if response.StatusCode == http.StatusOK && string(body) == nonce {
				return nil
			}
			return fmt.Errorf("port %d is served by another process (readiness nonce mismatch)", port)
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("router did not start listening on 127.0.0.1:%d within %s", port, startReadyTimeout)
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// verifyLoopbackListeners inspects /proc/net/tcp{,6} and rejects any LISTEN
// socket for port that is not bound to loopback. /proc may be unreadable under
// SELinux; in that case the nonce probe plus enforced cfg.Host are the evidence
// and this check passes.
func verifyLoopbackListeners(port int) error {
	const (
		loopbackV4 = "0100007F"
		loopbackV6 = "00000000000000000000000001000000"
	)
	for _, file := range []string{"/proc/net/tcp", "/proc/net/tcp6"} {
		data, err := os.ReadFile(file)
		if err != nil {
			continue
		}
		loopback := loopbackV4
		if file == "/proc/net/tcp6" {
			loopback = loopbackV6
		}
		for index, line := range strings.Split(string(data), "\n") {
			if index == 0 || strings.TrimSpace(line) == "" {
				continue
			}
			fields := strings.Fields(line)
			if len(fields) < 4 || fields[3] != "0A" { // 0A = LISTEN
				continue
			}
			hostHex, portHex, ok := strings.Cut(fields[1], ":")
			if !ok {
				continue
			}
			listenPort, errParse := strconv.ParseUint(portHex, 16, 16)
			if errParse != nil || int(listenPort) != port {
				continue
			}
			if !strings.EqualFold(hostHex, loopback) {
				return fmt.Errorf("port %d has a non-loopback listener bound to %s", port, hostHex)
			}
		}
	}
	return nil
}
