#!/usr/bin/env bash
# Build the native bionic `git` CLI and its HTTPS remote helper for the APK.
#
# Outputs (staged into the Gradle source sets):
#   android/agent-app/src/main/jniLibs/arm64-v8a/libaragent_git.so
#   android/agent-app/src/main/jniLibs/arm64-v8a/libaragent_git_https.so
#   android/agent-app/src/main/assets/cacert.pem
#
# Design (D83):
#  - Git (GPL-2.0) ships as a separate executable, never linked into the app
#    or the Rust/Go components. Version and SHA-256 pins live in
#    .github/versions.env; the build is reproducible (fixed NDK API/compiler,
#    -ffile-prefix-map, --build-id=none, SOURCE_DATE_EPOCH=0).
#  - libcurl is statically linked against mbedTLS (GPL-2.0-or-later selected
#    from its dual Apache-2.0 OR GPL-2.0-or-later license, for compatibility
#    with GPLv2-only git) and zlib (Zlib), so the
#    shipped ELFs need only bionic system libraries (no third-party .so).
#  - Both ELFs use -Wl,-z,max-page-size=16384 for Android 15+ 16 KB pages.
#  - HTTPS trust comes from the pinned Mozilla CA bundle extracted as
#    assets/cacert.pem and exported as GIT_SSL_CAINFO by GitProvisioning.
#  - Tokens/credentials never belong in this build or in git environment,
#    URLs, config, or logs.
#
# Usage: NDK_HOME=/path/to/ndk ./scripts/build-native-git.sh
# Requires host tools: curl, cmake, make, tar, sha256sum, bash.
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
VERSIONS_FILE="${NATIVE_GIT_VERSIONS_FILE:-$ROOT/.github/versions.env}"
if [ ! -f "$VERSIONS_FILE" ]; then
  echo "build-native-git: missing versions file: $VERSIONS_FILE" >&2
  exit 1
fi

# Load the pinned source versions/hashes from the single source of truth.
while IFS='=' read -r key value || [ -n "$key" ]; do
  case "$key" in ''|'#'*) continue ;; esac
  value="${value%$'\r'}"
  value="${value%\"}"; value="${value#\"}"
  value="${value%\'}"; value="${value#\'}"
  case "$key" in
    GIT_VERSION|GIT_SHA256|GIT_CURL_VERSION|GIT_CURL_SHA256|\
    GIT_MBEDTLS_VERSION|GIT_MBEDTLS_SHA256|GIT_ZLIB_VERSION|GIT_ZLIB_SHA256|\
    GIT_CA_BUNDLE_DATE|GIT_CA_BUNDLE_SHA256)
      printf -v "$key" '%s' "$value"
      ;;
  esac
done < "$VERSIONS_FILE"

for var in \
  GIT_VERSION GIT_SHA256 \
  GIT_CURL_VERSION GIT_CURL_SHA256 \
  GIT_MBEDTLS_VERSION GIT_MBEDTLS_SHA256 \
  GIT_ZLIB_VERSION GIT_ZLIB_SHA256 \
  GIT_CA_BUNDLE_DATE GIT_CA_BUNDLE_SHA256; do
  if [ -z "${!var:-}" ]; then
    echo "build-native-git: $var missing in $VERSIONS_FILE" >&2
    exit 1
  fi
done
for var in GIT_SHA256 GIT_CURL_SHA256 GIT_MBEDTLS_SHA256 GIT_ZLIB_SHA256 GIT_CA_BUNDLE_SHA256; do
  if [[ ! "${!var}" =~ ^[0-9a-f]{64}$ ]]; then
    echo "build-native-git: $var is not a lowercase SHA-256" >&2
    exit 1
  fi
done

NDK_HOME="${NDK_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$NDK_HOME" ] || [ ! -d "$NDK_HOME" ]; then
  echo "build-native-git: set NDK_HOME to the Android NDK root" >&2
  exit 1
fi
for tool in curl cmake make tar sha256sum; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "build-native-git: missing host tool: $tool" >&2
    exit 1
  }
done

API="${ANDROID_API:-24}"
TARGET="aarch64-linux-android"
BUILD_TRIPLE="${BUILD_TRIPLE:-x86_64-pc-linux-gnu}"
NDK_HOST_TAG="${NDK_HOST_TAG:-linux-x86_64}"
TOOLCHAIN="$NDK_HOME/toolchains/llvm/prebuilt/$NDK_HOST_TAG/bin"
CC="$TOOLCHAIN/${TARGET}${API}-clang"
AR="$TOOLCHAIN/llvm-ar"
RANLIB="$TOOLCHAIN/llvm-ranlib"
NM="$TOOLCHAIN/llvm-nm"
STRIP="$TOOLCHAIN/llvm-strip"
for tool in "$CC" "$AR" "$RANLIB" "$NM" "$STRIP"; do
  if [ ! -x "$tool" ]; then
    echo "build-native-git: missing NDK tool: $tool" >&2
    exit 1
  fi
done
if [ ! -f "$NDK_HOME/build/cmake/android.toolchain.cmake" ]; then
  echo "build-native-git: missing NDK CMake toolchain under $NDK_HOME" >&2
  exit 1
fi

export LC_ALL=C
export TZ=UTC
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"
umask 022

JOBS="${JOBS:-$(nproc 2>/dev/null || echo 2)}"
CACHE_DIR="${NATIVE_GIT_CACHE_DIR:-$ROOT/.cache/native-git}"
JNI_OUT="${JNI_OUT:-$ROOT/android/agent-app/src/main/jniLibs/arm64-v8a}"
ASSETS_OUT="${ASSETS_OUT:-$ROOT/android/agent-app/src/main/assets}"
mkdir -p "$CACHE_DIR" "$JNI_OUT" "$ASSETS_OUT"

WORK_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/build-native-git.XXXXXX")
trap 'rm -rf "$WORK_ROOT"' EXIT
PREFIX="$WORK_ROOT/prefix"
mkdir -p "$PREFIX"

LIB_CFLAGS="-O2 -fPIC -fno-ident -ffile-prefix-map=$WORK_ROOT=/build"
EXE_CFLAGS="-O2 -fPIE -fno-ident -ffile-prefix-map=$WORK_ROOT=/build"
PAGE_LDFLAGS="-Wl,-z,max-page-size=16384 -Wl,--build-id=none"

fetch_source() {
  local name="$1" url="$2" sha="$3"
  local dest="$CACHE_DIR/$name"
  if [ -f "$dest" ] &&
    printf '%s  %s\n' "$sha" "$dest" | sha256sum -c - >/dev/null 2>&1; then
    return 0
  fi
  rm -f "$dest" "$dest.part"
  echo "build-native-git: downloading $name"
  curl -fsSL --retry 3 --retry-delay 5 -o "$dest.part" "$url" || {
    echo "build-native-git: FAIL download $url" >&2
    exit 1
  }
  if ! printf '%s  %s\n' "$sha" "$dest.part" | sha256sum -c - >/dev/null 2>&1; then
    echo "build-native-git: FAIL sha256 mismatch for $url" >&2
    echo "  expected $sha" >&2
    echo "  actual   $(sha256sum "$dest.part" | awk '{print $1}')" >&2
    rm -f "$dest.part"
    exit 1
  fi
  mv -f "$dest.part" "$dest"
}

GIT_TARBALL="git-${GIT_VERSION}.tar.xz"
CURL_TARBALL="curl-${GIT_CURL_VERSION}.tar.xz"
MBEDTLS_TARBALL="mbedtls-${GIT_MBEDTLS_VERSION}.tar.bz2"
ZLIB_TARBALL="zlib-${GIT_ZLIB_VERSION}.tar.gz"
CA_TARBALL="cacert-${GIT_CA_BUNDLE_DATE}.pem"

fetch_source "$GIT_TARBALL" \
  "https://www.kernel.org/pub/software/scm/git/${GIT_TARBALL}" "$GIT_SHA256"
fetch_source "$CURL_TARBALL" \
  "https://curl.se/download/${CURL_TARBALL}" "$GIT_CURL_SHA256"
fetch_source "$MBEDTLS_TARBALL" \
  "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-${GIT_MBEDTLS_VERSION}/${MBEDTLS_TARBALL}" \
  "$GIT_MBEDTLS_SHA256"
fetch_source "$ZLIB_TARBALL" \
  "https://zlib.net/fossils/${ZLIB_TARBALL}" "$GIT_ZLIB_SHA256"
fetch_source "$CA_TARBALL" \
  "https://curl.se/ca/${CA_TARBALL}" "$GIT_CA_BUNDLE_SHA256"

# --- mbedTLS (GPL-2.0-or-later selected from dual license; see header) ------
MBEDTLS_SRC="$WORK_ROOT/mbedtls-src"
MBEDTLS_BUILD="$WORK_ROOT/mbedtls-build"
mkdir -p "$MBEDTLS_SRC"
tar -xjf "$CACHE_DIR/$MBEDTLS_TARBALL" -C "$MBEDTLS_SRC" --strip-components=1
cmake -S "$MBEDTLS_SRC" -B "$MBEDTLS_BUILD" \
  -DCMAKE_TOOLCHAIN_FILE="$NDK_HOME/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a \
  -DANDROID_PLATFORM="android-${API}" \
  -DANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
  -DCMAKE_C_FLAGS="$LIB_CFLAGS" \
  -DCMAKE_C_FLAGS_RELEASE="-O2 -DNDEBUG" \
  -DCMAKE_EXE_LINKER_FLAGS="$PAGE_LDFLAGS -pie" \
  -DCMAKE_INSTALL_PREFIX="$PREFIX" \
  -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_INSTALL_INCLUDEDIR=include \
  -DENABLE_PROGRAMS=OFF \
  -DENABLE_TESTING=OFF \
  -DGEN_FILES=OFF \
  -DMBEDTLS_FATAL_WARNINGS=OFF \
  -DUSE_SHARED_MBEDTLS_LIBRARY=OFF \
  -DUSE_STATIC_MBEDTLS_LIBRARY=ON
cmake --build "$MBEDTLS_BUILD" -j"$JOBS"
cmake --install "$MBEDTLS_BUILD"
for lib in libmbedtls.a libmbedx509.a libmbedcrypto.a; do
  if [ ! -f "$PREFIX/lib/$lib" ]; then
    echo "build-native-git: FAIL mbedTLS did not install lib/$lib" >&2
    exit 1
  fi
done

# --- zlib (Zlib) ------------------------------------------------------------
ZLIB_SRC="$WORK_ROOT/zlib-src"
mkdir -p "$ZLIB_SRC"
tar -xzf "$CACHE_DIR/$ZLIB_TARBALL" -C "$ZLIB_SRC" --strip-components=1
(
  cd "$ZLIB_SRC"
  CC="$CC" AR="$AR" RANLIB="$RANLIB" NM="$NM" \
    CFLAGS="$LIB_CFLAGS" LDFLAGS="$PAGE_LDFLAGS" \
    ./configure --static --prefix="$PREFIX"
  make -j"$JOBS" libz.a
  make install
)
if [ ! -f "$PREFIX/lib/libz.a" ]; then
  echo "build-native-git: FAIL zlib did not install lib/libz.a" >&2
  exit 1
fi

# --- libcurl (curl license), static, HTTP(S) only via mbedTLS + zlib -------
CURL_SRC="$WORK_ROOT/curl-src"
mkdir -p "$CURL_SRC"
tar -xJf "$CACHE_DIR/$CURL_TARBALL" -C "$CURL_SRC" --strip-components=1
(
  cd "$CURL_SRC"
  CC="$CC" AR="$AR" RANLIB="$RANLIB" STRIP="$STRIP" \
    CFLAGS="$LIB_CFLAGS -I$PREFIX/include" \
    CPPFLAGS="-I$PREFIX/include" \
    LDFLAGS="-L$PREFIX/lib $PAGE_LDFLAGS" \
    LIBS="-lm" \
    PKG_CONFIG=false \
    ./configure \
      --build="$BUILD_TRIPLE" \
      --host="$TARGET" \
      --prefix="$PREFIX" \
      --disable-shared \
      --enable-static \
      --disable-docs \
      --disable-manual \
      --disable-libcurl-option \
      --disable-ftp \
      --disable-file \
      --disable-ldap \
      --disable-ldaps \
      --disable-rtsp \
      --disable-dict \
      --disable-telnet \
      --disable-tftp \
      --disable-pop3 \
      --disable-imap \
      --disable-smtp \
      --disable-gopher \
      --disable-mqtt \
      --disable-ipfs \
      --disable-alt-svc \
      --disable-hsts \
      --disable-websockets \
      --disable-doh \
      --disable-threaded-resolver \
      --disable-ares \
      --without-brotli \
      --without-zstd \
      --without-libidn2 \
      --without-libpsl \
      --without-libssh2 \
      --without-libgsasl \
      --without-nghttp2 \
      --without-ngtcp2 \
      --without-nghttp3 \
      --without-quiche \
      --without-libuv \
      --without-openssl \
      --without-gnutls \
      --without-wolfssl \
      --without-rustls \
      --with-mbedtls="$PREFIX" \
      --with-zlib="$PREFIX" \
      --without-ca-bundle \
      --without-ca-path \
      --without-ca-fallback
  make -j"$JOBS"
  make install
)
if [ ! -f "$PREFIX/lib/libcurl.a" ]; then
  echo "build-native-git: FAIL libcurl did not install lib/libcurl.a" >&2
  exit 1
fi

# Git calls curl-config during configure; force static link flags with the
# bundled mbedTLS + zlib dependencies.
CURL_VERNUM="$(printf '%s\n' "$GIT_CURL_VERSION" | awk -F. '{ printf "%02d%02d%02d", $1, $2, $3 }')"
CURL_CONFIG="$WORK_ROOT/curl-config"
cat > "$CURL_CONFIG" <<EOF
#!/bin/sh
case "\$1" in
  --cflags) printf '%s\\n' "-I$PREFIX/include" ;;
  --libs|--static-libs) printf '%s\\n' "-L$PREFIX/lib -lcurl -lmbedtls -lmbedx509 -lmbedcrypto -lz -lm" ;;
  --version) printf '%s\\n' "$GIT_CURL_VERSION" ;;
  --vernum) printf '%s\\n' "$CURL_VERNUM" ;;
  *) exit 1 ;;
esac
EOF
chmod 0755 "$CURL_CONFIG"

# --- git (GPL-2.0, separate executable) -------------------------------------
GIT_SRC="$WORK_ROOT/git-src"
mkdir -p "$GIT_SRC"
# Bionic at API 24 does not declare pthread cancellation APIs; git's
# run-command only toggles cancel state around fork, so a no-op shim is
# safe. A forced-include header avoids shell-escaping macro parens via make.
cat > "$WORK_ROOT/pthread-cancel-shim.h" <<'EOF'
#include <pthread.h>
#ifndef PTHREAD_CANCEL_DISABLE
#define PTHREAD_CANCEL_DISABLE 0
#endif
#ifndef PTHREAD_CANCEL_ENABLE
#define PTHREAD_CANCEL_ENABLE 0
#endif
#define pthread_setcancelstate(a, b) 0
EOF
tar -xJf "$CACHE_DIR/$GIT_TARBALL" -C "$GIT_SRC" --strip-components=1
(
  cd "$GIT_SRC"
  PATH="$WORK_ROOT:$PATH" \
    CC="$CC" AR="$AR" RANLIB="$RANLIB" STRIP="$STRIP" \
    CFLAGS="$EXE_CFLAGS" \
    CPPFLAGS="-D_GNU_SOURCE -include $WORK_ROOT/pthread-cancel-shim.h -I$PREFIX/include" \
    LDFLAGS="-L$PREFIX/lib $PAGE_LDFLAGS" \
    CURL_CONFIG="$CURL_CONFIG" \
    CURL_CONFIG_OPTS="--libs" \
    LIBS="-lmbedtls -lmbedx509 -lmbedcrypto -lz -lm -ldl" \
    ac_cv_fread_reads_directories=yes \
    ac_cv_snprintf_returns_bogus=no \
    ac_cv_header_libintl_h=no \
    ac_cv_iconv_omits_bom=no \
    ./configure \
      --build="$BUILD_TRIPLE" \
      --host="$TARGET" \
      --prefix=/ \
      --with-curl \
      --without-openssl \
      --without-expat \
      --without-iconv \
      --without-tcltk \
      --without-libpcre2 \
      --with-zlib="$PREFIX"
  PATH="$WORK_ROOT:$PATH" \
    make -j"$JOBS" \
      CC="$CC" \
      AR="$AR" \
      RANLIB="$RANLIB" \
      STRIP="$STRIP" \
      CFLAGS="$EXE_CFLAGS" \
      CPPFLAGS="-D_GNU_SOURCE -include $WORK_ROOT/pthread-cancel-shim.h -I$PREFIX/include" \
      LDFLAGS="-L$PREFIX/lib $PAGE_LDFLAGS -pie" \
      CURL_LDFLAGS="-L$PREFIX/lib -lcurl -lmbedtls -lmbedx509 -lmbedcrypto -lz -lm" \
      CURL_CFLAGS="-I$PREFIX/include" \
      NO_GETTEXT=YesPlease \
      NO_ICONV=YesPlease \
      NO_TCLTK=YesPlease \
      NO_PERL=YesPlease \
      NO_PYTHON=YesPlease \
      NO_EXPAT=YesPlease \
      NO_OPENSSL=YesPlease \
      NO_RUST=YesPlease \
      NO_INSTALL_HARDLINKS=YesPlease \
      CSPRNG_METHOD=arc4random \
      git git-remote-http
)

if [ ! -s "$GIT_SRC/git" ] || [ ! -s "$GIT_SRC/git-remote-http" ]; then
  echo "build-native-git: FAIL git binaries were not produced" >&2
  exit 1
fi

cp -f "$GIT_SRC/git" "$JNI_OUT/libaragent_git.so"
cp -f "$GIT_SRC/git-remote-http" "$JNI_OUT/libaragent_git_https.so"
"$STRIP" --strip-unneeded \
  "$JNI_OUT/libaragent_git.so" "$JNI_OUT/libaragent_git_https.so"
chmod 0755 "$JNI_OUT/libaragent_git.so" "$JNI_OUT/libaragent_git_https.so"
READELF="$TOOLCHAIN/llvm-readelf"
for elf in "$JNI_OUT/libaragent_git.so" "$JNI_OUT/libaragent_git_https.so"; do
  needed="$("$READELF" -d "$elf" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
  while IFS= read -r lib; do
    case " libc.so libdl.so libm.so liblog.so " in
      *" $lib "*) ;;
      *) echo "build-native-git: FAIL non-bionic NEEDED $lib in $elf" >&2; exit 1 ;;
    esac
  done <<<"$needed"
done

cp -f "$CACHE_DIR/$CA_TARBALL" "$ASSETS_OUT/cacert.pem"
chmod 0644 "$ASSETS_OUT/cacert.pem"
test -s "$ASSETS_OUT/cacert.pem"

echo "build-native-git: staged"
ls -lh "$JNI_OUT/libaragent_git.so" "$JNI_OUT/libaragent_git_https.so" "$ASSETS_OUT/cacert.pem"
