#!/usr/bin/env bash
# Materialize CLIProxyAPI v8.1.38 with the Android patches under .cpa-src.
#
# router-android/go.mod replaces github.com/router-for-me/CLIProxyAPI/v8 with
# ./.cpa-src, so this script must run before any go build/test in this module.
# It downloads the pinned upstream module with `go mod download`, copies it
# outside the module cache, applies patches/cpa/*.patch, and optionally builds
# the out-of-process plugin shim for android/arm64.
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

BUILD_SHIM=0
for arg in "$@"; do
	case "$arg" in
		--build-shim) BUILD_SHIM=1 ;;
		-h|--help)
			cat <<'EOF'
usage: scripts/prepare-cpa.sh [--build-shim]

Downloads github.com/router-for-me/CLIProxyAPI/v8 at the version pinned in
router-android/go.mod, copies it to router-android/.cpa-src, and applies
patches/cpa/*.patch.

--build-shim   compile internal/pluginhost/shim/plugin_shim_android.c into
               internal/pluginhost/plugin_shim_android_arm64 (also implied
               when CC is set in the environment).
EOF
			exit 0
			;;
		*)
			echo "prepare-cpa: unknown argument: $arg" >&2
			exit 2
			;;
	esac
done

VERSION=${CPA_VERSION:-}
if [ -z "$VERSION" ]; then
	VERSION=$(awk '{for (i = 1; i < NF; i++) if ($i == "github.com/router-for-me/CLIProxyAPI/v8" && $(i + 1) ~ /^v[0-9]/) {print $(i + 1); exit}}' "$ROOT/go.mod")
fi
if [ -z "$VERSION" ]; then
	echo "prepare-cpa: cannot determine CLIProxyAPI version from go.mod (set CPA_VERSION)" >&2
	exit 1
fi

if ! command -v go >/dev/null 2>&1; then
	echo "prepare-cpa: go not found in PATH" >&2
	exit 1
fi

# Reuse a cache-restored .cpa-src when version + patch fingerprint match
# (CI caches the prepared tree; the marker is the second line of defence
# behind the cache key, which already hashes go.mod + patches + this script).
FINGERPRINT=$(cat "$ROOT"/patches/cpa/*.patch "$ROOT/scripts/prepare-cpa.sh" 2>/dev/null | sha256sum | awk '{print $1}')
DEST="$ROOT/.cpa-src"
dest="$DEST"
MARKER="$DEST/.cpa-prepared"
PREPARED=0
if [ -f "$MARKER" ] && [ "$(cat "$MARKER")" = "$VERSION $FINGERPRINT" ]; then
	PREPARED=1
fi

if [ "$PREPARED" -eq 1 ]; then
	echo "prepare-cpa: reusing prepared $DEST ($VERSION)"
else
tmp_base=${TMPDIR:-${PREFIX:-/tmp}}
work=$(mktemp -d "$tmp_base/cpa-fetch.XXXXXX")
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

# `go mod download module@version` needs a module context; it runs outside
# router-android so the replace directive cannot recurse into .cpa-src.
(
	cd "$work"
	go mod init cpa-fetch >/dev/null 2>&1
)

echo "prepare-cpa: downloading github.com/router-for-me/CLIProxyAPI/v8@$VERSION"
download_json=$(cd "$work" && go mod download -json "github.com/router-for-me/CLIProxyAPI/v8@$VERSION")
src=$(printf '%s\n' "$download_json" | sed -n 's/^[[:space:]]*"Dir":[[:space:]]*"\(.*\)",\{0,1\}$/\1/p' | head -n 1)
if [ -z "$src" ] || [ ! -d "$src" ]; then
	echo "prepare-cpa: go mod download did not yield a module directory" >&2
	printf '%s\n' "$download_json" >&2
	exit 1
fi

dest="$ROOT/.cpa-src"
echo "prepare-cpa: copying $src -> $dest"
rm -rf "$dest"
mkdir -p "$dest"
# The module cache is read-only (0444 files, 0555 dirs). tar delays directory
# permission restoration, so the extraction succeeds and chmod makes the tree
# writable for patch.
( cd "$src" && tar -cf - . ) | ( cd "$dest" && tar -xf - )
chmod -R u+rwX "$dest"

shopt -s nullglob
patches=("$ROOT"/patches/cpa/*.patch)
shopt -u nullglob
if [ ${#patches[@]} -eq 0 ]; then
	echo "prepare-cpa: no patches found under $ROOT/patches/cpa" >&2
	exit 1
fi

if ! command -v patch >/dev/null 2>&1; then
	echo "prepare-cpa: patch not found in PATH" >&2
	exit 1
fi

for p in "${patches[@]}"; do
	echo "prepare-cpa: applying $(basename "$p")"
	patch -p1 --batch --forward --no-backup-if-mismatch -d "$dest" -i "$p"
done
printf '%s %s\n' "$VERSION" "$FINGERPRINT" > "$MARKER"
fi

shim_src="$dest/internal/pluginhost/shim/plugin_shim_android.c"
shim_out="$dest/internal/pluginhost/plugin_shim_android_arm64"
if { [ "$BUILD_SHIM" -eq 1 ] || [ -n "${CC:-}" ]; } && [ ! -x "$shim_out" ]; then
	cc=${CC:-}
	if [ -z "$cc" ]; then
		cc=$(command -v cc || command -v clang || true)
	fi
	if [ -z "$cc" ]; then
		echo "prepare-cpa: --build-shim requested but no C compiler (set CC)" >&2
		exit 1
	fi
	echo "prepare-cpa: building plugin shim with $cc"
	# PIE + 16 KB page alignment are required for Android 15+ devices.
	"$cc" -O2 -fPIE -pie -Wl,-z,max-page-size=16384 \
		-o "$shim_out" "$shim_src" -ldl -pthread
	chmod 0755 "$shim_out"
fi

echo "prepare-cpa: ready at $dest"
