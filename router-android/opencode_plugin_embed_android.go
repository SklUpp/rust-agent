//go:build android

package main

import _ "embed"

//go:embed embed/cpa-opencode-go.so
var opencodePluginBinary []byte
