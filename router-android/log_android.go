//go:build android

package main

/*
#cgo android LDFLAGS: -llog
#include <android/log.h>
#include <stdlib.h>
*/
import "C"
import (
	"fmt"
	"unsafe"
)

func fmtSprintf(format string, args ...any) string {
	return fmt.Sprintf(format, args...)
}

func routerDiscardStdoutStderr() bool {
	return true
}

func routerLogWrite(level int, tag, msg string) {
	cTag := C.CString(tag)
	cMsg := C.CString(msg)
	C.__android_log_write(C.int(level), cTag, cMsg)
	C.free(unsafe.Pointer(cTag))
	C.free(unsafe.Pointer(cMsg))
}
