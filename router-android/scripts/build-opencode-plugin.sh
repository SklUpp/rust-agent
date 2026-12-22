#!/usr/bin/env bash
# Build the community cpa-opencode-go plugin for android/arm64 (c-shared .so).
#
# The plugin is pinned by version (PLUGIN_VERSION=v0.4.3); commit 43a4c989d6c962740c05206be2f5a93cd62806fd (tag v0.4.3) is recorded here as provenance, not verified: a module zip carries no commit, and integrity relies on `go mod download` checksum-database verification with default GOPROXY/GOFLAGS/GOSUMDB (never disabled here). Both pins may be overridden via the environment (PLUGIN_VERSION and PLUGIN_COMMIT). The module is materialized in a temporary workdir outside the repo, pointed at the local patched CLIProxyAPI source (router-android/.cpa-src, see scripts/prepare-cpa.sh) via a replace directive, tidied, and built for android/arm64 into router-android/embed/cpa-opencode-go.so.
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

PLUGIN_VERSION=${PLUGIN_VERSION:-v0.4.3}
PLUGIN_COMMIT=${PLUGIN_COMMIT:-43a4c989d6c962740c05206be2f5a93cd62806fd}

MODULE=github.com/dillonzq/cpa-opencode-go
CPA_MODULE=github.com/router-for-me/CLIProxyAPI/v8
CPA_SRC="$ROOT/.cpa-src"

if ! command -v go >/dev/null 2>&1; then
	echo "build-opencode-plugin: go not found in PATH" >&2
	exit 1
fi

if [ ! -d "$CPA_SRC" ] || [ ! -f "$CPA_SRC/go.mod" ]; then
	echo "build-opencode-plugin: $CPA_SRC not found; run $ROOT/scripts/prepare-cpa.sh first" >&2
	exit 1
fi

# Caller-provided CC/CGO_LDFLAGS win; fall back to the NDK clang triple used
# for librouter.so when only NDK_HOME is set.
if [ -n "${NDK_HOME:-}" ] && [ -z "${CC:-}" ]; then
	export CC="$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android${ANDROID_API:-24}-clang"
	export CXX="$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android${ANDROID_API:-24}-clang++"
fi

tmp_base=${TMPDIR:-${PREFIX:-/tmp}}
work=$(mktemp -d "$tmp_base/opencode-go-fetch.XXXXXX")
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

# `go mod download module@version` needs a module context; it runs outside
# router-android so the replace directive cannot recurse into .cpa-src.
(
	cd "$work"
	go mod init opencode-go-fetch >/dev/null 2>&1
)

echo "build-opencode-plugin: downloading $MODULE@$PLUGIN_VERSION (commit $PLUGIN_COMMIT)"
download_json=$(cd "$work" && go mod download -json "$MODULE@$PLUGIN_VERSION")
src=$(printf '%s\n' "$download_json" | sed -n 's/^[[:space:]]*"Dir":[[:space:]]*"\(.*\)",\{0,1\}$/\1/p' | head -n 1)
if [ -z "$src" ] || [ ! -d "$src" ]; then
	echo "build-opencode-plugin: go mod download did not yield a module directory" >&2
	printf '%s\n' "$download_json" >&2
	exit 1
fi

plugin_src="$work/plugin"
echo "build-opencode-plugin: copying $src -> $plugin_src"
mkdir -p "$plugin_src"
# The module cache is read-only (0444 files, 0555 dirs), as in prepare-cpa.sh.
( cd "$src" && tar -cf - . ) | ( cd "$plugin_src" && tar -xf - )
chmod -R u+rwX "$plugin_src"

echo "build-opencode-plugin: replacing $CPA_MODULE with $CPA_SRC"
(
	cd "$plugin_src"
	go mod edit -replace "$CPA_MODULE=$CPA_SRC"
	go mod tidy
)

mkdir -p "$ROOT/embed"
out="$ROOT/embed/cpa-opencode-go.so"
plugin_version_no_v=${PLUGIN_VERSION#v}
echo "build-opencode-plugin: building $out (android/arm64, c-shared)"
# CC/CXX/CGO_LDFLAGS are inherited from the caller (workflow sets the NDK
# clang and -Wl,-z,max-page-size=16384 for 16 KB alignment).
(
	cd "$plugin_src"
	GOOS=android GOARCH=arm64 CGO_ENABLED=1 go build -trimpath -buildmode=c-shared \
		-ldflags="-s -w -checklinkname=0 -X github.com/dillonzq/cpa-opencode-go/internal/plugin.pluginVersion=$plugin_version_no_v" \
		-o "$out" .
)

echo "build-opencode-plugin: ready at $out"
