#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 2 ]; then
  echo "Usage: $0 <llvm-readelf> <so-path>..." >&2
  exit 2
fi

READELF="$1"
shift

for so in "$@"; do
  file -b "$so" | grep -q 'ELF 64-bit.*aarch64' \
    || { echo "FAIL: $so is not aarch64 ELF"; file -b "$so"; exit 1; }
  "$READELF" -h "$so" | grep -q 'AArch64' \
    || { echo "FAIL: $so machine is not AArch64"; exit 1; }
  "$READELF" -l --wide "$so" | awk -v so="$so" '
    function hexval(h, i, c, v) {
      sub(/^0x/, "", h)
      v = 0
      for (i = 1; i <= length(h); i++) {
        c = tolower(substr(h, i, 1))
        v = v * 16 + index("0123456789abcdef", c) - 1
      }
      return v
    }
    $1 == "LOAD" {
      seen = 1
      align = hexval($NF)
      if (align < 16384 || align % 16384 != 0) {
        printf "FAIL: %s PT_LOAD Align %s, expected a positive multiple of 0x4000: %s\n", so, $NF, $0
        bad = 1
      }
    }
    END {
      if (!seen) { printf "FAIL: %s has no PT_LOAD segments\n", so; exit 1 }
      if (bad) exit 1
    }' || exit 1
  echo "OK: $so PT_LOAD segments are positive multiples of 0x4000"
  "$READELF" -l --wide "$so" | grep 'LOAD' >&2
done
