//go:build !android

package main

// opencodePluginBinary is nil on non-Android builds: the embedded
// android/arm64 plugin binary only exists in the Android build.
var opencodePluginBinary []byte
