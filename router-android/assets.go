package main

import (
	"crypto/sha256"
	_ "embed"
	"encoding/hex"
)

// managementHTML is the pinned control panel served at /management.html.
// It is a self-contained single-file build (no external scripts/styles), so the
// WebView works with no network. With remote-management.disable-auto-update-panel
// set, upstream never re-downloads it.
//
//go:embed assets/management.html
var managementHTML []byte

const (
	// managementPanelVersion is the Cli-Proxy-API-Management-Center release the
	// asset was taken from.
	managementPanelVersion = "v1.29.5"
	// managementPanelSHA256 pins the vendored bytes; the CI license gate and the
	// tests fail if the asset is swapped without updating the pin.
	managementPanelSHA256 = "d072c8de222dae4e3d4d0469d91e432e51574ee292e6e128df23f196d39da94a"
)

func managementPanelDigest() string {
	sum := sha256.Sum256(managementHTML)
	return hex.EncodeToString(sum[:])
}
