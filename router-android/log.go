package main

import (
	"bytes"
	"io"
	stdlog "log"
	"os"
	"regexp"
	"strings"
	"sync"

	"github.com/gin-gonic/gin"
	"github.com/sirupsen/logrus"
)

const (
	routerLogTag  = "AragentRouter"
	logLevelDebug = 3
	logLevelInfo  = 4
	logLevelWarn  = 5
	logLevelError = 6
	maxLogBytes   = 3500
)

var (
	installLogOnce      sync.Once
	logcatHookMu        sync.Mutex
	logcatHookInstalled bool
	reBearer            = regexp.MustCompile(`(?i)(authorization:\s*bearer\s+|bearer\s+)([^\s"';]+)`)
	reMgmtHeader        = regexp.MustCompile(`(?i)(x-management-key:\s*)([^\s"';]+)`)
	reAPIKeyHeader      = regexp.MustCompile(`(?i)(["']?x-(?:goog-)?api-key["']?\s*[:=]\s*["']?)([^\s"';,}]+)`)
	reSkToken           = regexp.MustCompile(`\bsk-[A-Za-z0-9._-]{8,}`)
	reGoogleKey         = regexp.MustCompile(`\bAIza[0-9A-Za-z_-]{8,}`)
	reKeyParam          = regexp.MustCompile(`(?i)(\bkey=)([^\s&"';]+)`)
	reCookieToken       = regexp.MustCompile(`(aragent_mgmt_session=)([^;\s]+)`)
)

func installRouterLogcat() {
	installLogOnce.Do(func() {
		stdlog.SetFlags(0)
		stdlog.SetOutput(routerLogWriter{level: logLevelInfo})
		gin.DefaultWriter = routerLogWriter{level: logLevelDebug}
		gin.DefaultErrorWriter = routerLogWriter{level: logLevelError}

		logger := logrus.StandardLogger()
		// Keep debug entries so routerDebug also reaches main.log and logcat;
		// the file destination is bounded by LogsMaxTotalSizeMB.
		logger.SetLevel(logrus.DebugLevel)
		// The logcat hook serializes entries itself, so logrus must not also
		// write them to stderr on Android. ConfigureLogging later replaces
		// this output with the rotating main.log writer.
		if routerDiscardStdoutStderr() {
			logger.SetOutput(io.Discard)
		} else {
			logger.SetOutput(os.Stderr)
		}
		ensureRouterLogcatHook()
	})
}

// ensureRouterLogcatHook installs the logcat hook when logrus output would
// otherwise be invisible. cliproxy.ConfigureLogging replaces the logrus
// destination but never the hook set, so calling this before and after logging
// configuration keeps every entry in logcat without duplicating lines.
func ensureRouterLogcatHook() {
	if !routerDiscardStdoutStderr() {
		return
	}
	logger := logrus.StandardLogger()
	logger.SetLevel(logrus.DebugLevel)
	logcatHookMu.Lock()
	defer logcatHookMu.Unlock()
	if logcatHookInstalled {
		return
	}
	logger.AddHook(logrusLogcatHook{})
	logcatHookInstalled = true
}

func routerDebug(format string, args ...any) {
	emitRouterLog(logLevelDebug, format, args...)
}

func routerInfo(format string, args ...any) {
	emitRouterLog(logLevelInfo, format, args...)
}

func routerWarn(format string, args ...any) {
	emitRouterLog(logLevelWarn, format, args...)
}

func routerError(format string, args ...any) {
	emitRouterLog(logLevelError, format, args...)
}

func emitRouterLog(level int, format string, args ...any) {
	msg := redactRouterLog(strings.TrimSpace(strings.ReplaceAll(sprintf(format, args...), "\x00", "?")))
	if msg == "" {
		return
	}
	if len(msg) > maxLogBytes {
		msg = msg[:maxLogBytes] + "...(truncated)"
	}
	// One logrus entry feeds both destinations: the active output
	// (main.log after ConfigureLogging) and, on Android, the logcat hook.
	logrus.StandardLogger().Log(logrusLevel(level), msg)
}

func logrusLevel(level int) logrus.Level {
	switch level {
	case logLevelDebug:
		return logrus.DebugLevel
	case logLevelWarn:
		return logrus.WarnLevel
	case logLevelError:
		return logrus.ErrorLevel
	default:
		return logrus.InfoLevel
	}
}

func sprintf(format string, args ...any) string {
	if len(args) == 0 {
		return format
	}
	return fmtSprintf(format, args...)
}

func redactRouterLog(msg string) string {
	msg = reBearer.ReplaceAllString(msg, "${1}<redacted>")
	msg = reMgmtHeader.ReplaceAllString(msg, "${1}<redacted>")
	msg = reAPIKeyHeader.ReplaceAllString(msg, "${1}<redacted>")
	msg = reSkToken.ReplaceAllString(msg, "sk-<redacted>")
	msg = reGoogleKey.ReplaceAllString(msg, "AIza<redacted>")
	msg = reKeyParam.ReplaceAllString(msg, "${1}<redacted>")
	msg = reCookieToken.ReplaceAllString(msg, "${1}<redacted>")
	return msg
}

type routerLogWriter struct {
	level int
}

func (w routerLogWriter) Write(p []byte) (int, error) {
	for _, raw := range bytes.Split(p, []byte("\n")) {
		line := strings.TrimSpace(string(raw))
		if line != "" {
			emitRouterLog(w.level, "%s", line)
		}
	}
	return len(p), nil
}

type logrusLogcatHook struct{}

func (logrusLogcatHook) Levels() []logrus.Level {
	return logrus.AllLevels
}

func (logrusLogcatHook) Fire(entry *logrus.Entry) error {
	level := logLevelInfo
	switch entry.Level {
	case logrus.PanicLevel, logrus.FatalLevel, logrus.ErrorLevel:
		level = logLevelError
	case logrus.WarnLevel:
		level = logLevelWarn
	case logrus.DebugLevel, logrus.TraceLevel:
		level = logLevelDebug
	case logrus.InfoLevel:
		level = logLevelInfo
	}
	msg := entry.Message
	if len(entry.Data) > 0 {
		var b strings.Builder
		b.WriteString(msg)
		for k, v := range entry.Data {
			b.WriteByte(' ')
			b.WriteString(k)
			b.WriteByte('=')
			b.WriteString(fmtSprintf("%v", v))
		}
		msg = b.String()
	}
	// Write straight to logcat: routing through emitRouterLog would log a
	// second logrus entry and duplicate every line.
	msg = redactRouterLog(strings.TrimSpace(strings.ReplaceAll(msg, "\x00", "?")))
	if msg == "" {
		return nil
	}
	if len(msg) > maxLogBytes {
		msg = msg[:maxLogBytes] + "...(truncated)"
	}
	routerLogWrite(level, routerLogTag, msg)
	return nil
}
