//go:build !android

package main

import (
	"fmt"
	"os"
)

func fmtSprintf(format string, args ...any) string {
	return fmt.Sprintf(format, args...)
}

func routerDiscardStdoutStderr() bool {
	return false
}

func routerLogWrite(level int, tag, msg string) {
	if level >= logLevelWarn || os.Getenv("ARAGENT_LOGCAT") != "" {
		_, _ = fmt.Fprintf(os.Stderr, "[%s/%d] %s\n", tag, level, msg)
	}
}
