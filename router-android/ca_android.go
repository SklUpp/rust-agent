package main

import (
	"os"
	"strings"
)

// Android keeps trust anchors in two hashed-certificate directories:
//   - /apex/com.android.conscrypt/cacerts (API 34+, Conscrypt APEX)
//   - /system/etc/security/cacerts (all API levels; also read by Go's stdlib
//     root_linux.go, but kept here so both stores feed the same pool)
var androidCertDirs = []string{
	"/apex/com.android.conscrypt/cacerts",
	"/system/etc/security/cacerts",
	// User-installed CAs land here on Android 11+. The loader skips it when the
	// directory is missing or unreadable (e.g. multi-user or hardened images).
	"/data/misc/user/0/cacerts-added",
}

func init() {
	platformBootstrap = bootstrapAndroid
}

// bootstrapAndroid installs the Android trust pool and optional DNS fallback.
// DNS stays on the cgo/Bionic resolver (netd, Private DNS, VPN-aware) because
// the fallback is consulted only after a DNS failure.
func bootstrapAndroid() error {
	dirs := androidCertDirs
	if override := strings.TrimSpace(os.Getenv(envAndroidCertDirs)); override != "" {
		dirs = strings.Split(override, string(os.PathListSeparator))
	}
	fallbackDNS := parseDNSServers(os.Getenv(envAndroidFallbackDNS))
	return installHTTPTransport(systemCertPool(dirs), fallbackDNS)
}
