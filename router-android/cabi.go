//go:build cgo

package main

/*
#include <stdlib.h>
*/
import "C"
import (
	"runtime/debug"
	"unsafe"
)

// Fixed router budgets (Supplement 10 §5, constants out of
// config.toml): 128 MiB soft memory limit with GOGC=75 keeps the
// embedded proxy bounded inside the Android process. Applied at
// load time; SetGCPercent/SetMemoryLimit are process-wide and
// idempotent.
func init() {
	debug.SetGCPercent(75)
	debug.SetMemoryLimit(128 << 20)
}

// StartRouter starts the embedded CLIProxyAPI instance. configJSON is a UTF-8
// JSON string (see router.go for the envelope). The returned C string is owned
// by the caller and must be released with FreeCString. Never returns NULL.
//
//export StartRouter
func StartRouter(configJSON *C.char) *C.char {
	return C.CString(startRouterPayload(C.GoString(configJSON)))
}

// StopRouter shuts the instance down. Returns 0 when stopped (including when it
// was not running) and -1 if shutdown exceeded the internal timeout.
//
//export StopRouter
func StopRouter() C.int {
	return C.int(stopRouterPayload())
}

// RouterStatus returns a JSON status object owned by the caller; free it with
// FreeCString.
//
//export RouterStatus
func RouterStatus() *C.char {
	return C.CString(routerStatusPayload())
}

// FreeCString releases a string returned by StartRouter or RouterStatus.
//
//export FreeCString
func FreeCString(s *C.char) {
	if s == nil {
		return
	}
	C.free(unsafe.Pointer(s))
}

// main is required by -buildmode=c-shared; the library is driven through the
// exported C ABI and JNI entry points.
func main() {}
