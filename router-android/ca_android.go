package main

import (
	"os"
	"strings"
)

// Android keeps trust anchors in two hashed-certificate directories:
//   - /apex/com.android.conscrypt/cacerts (API 34+, Conscrypt APEX)
//   - /system/etc/security/cacerts (all API levels; also read by Go's stdlib
//     root_linux.go, but kept here so both stores feed the same pool)
//
// The ROUTER_ANDROID_CERT_DIRS override exists for tests and for OEM images
// that relocate the store; it is not part of the app contract.
const envAndroidCertDirs = "ROUTER_ANDROID_CERT_DIRS"

// envAndroidFallbackDNS carries the optional fallback resolver list that the
// host app derives from ConnectivityManager/LinkProperties. Empty means "trust
// Bionic netd only", which is the default and preferred configuration.
const envAndroidFallbackDNS = "ROUTER_ANDROID_FALLBACK_DNS"

var androidCertDirs = []string{
	"/apex/com.android.conscrypt/cacerts",
	"/system/etc/security/cacerts",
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
