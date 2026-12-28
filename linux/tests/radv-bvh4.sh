#!/usr/bin/env bash
# Tests of the RDNA 4 / Mesa 26.3.1 RADV_DEBUG=bvh4 check in linux/common.sh:
# fake sysfs and libvulkan_radeon.so under a temporary root, no GPU needed.
#
# Run: linux/tests/radv-bvh4.sh   (exit status 0 when every case passes)
set -euo pipefail

COMMON="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/../common.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
failures=0
passes=0

# shellcheck source=/dev/null
source "$COMMON"

# Root with one card ($1 vendor, $2 device) and a Mesa version ($3; none when "-")
# in $4 relative library path (default usr/lib64).
fake_root() {
  local root="$1" vendor="$2" device="$3" mesa="$4" lib="${5:-usr/lib64}"
  mkdir -p "$root/sys/class/drm/card1/device" "$root/$lib"
  printf '%s\n' "$vendor" >"$root/sys/class/drm/card1/device/vendor"
  printf '%s\n' "$device" >"$root/sys/class/drm/card1/device/device"
  if [[ "$mesa" != "-" ]]; then
    printf '\0\0Mesa %s (git-1)\0' "$mesa" >"$root/$lib/libvulkan_radeon.so"
  fi
}

# Runs mothercore_apply_radv_bvh4 under a clean RADV_DEBUG (and optional preset $2),
# printing RADV_DEBUG; stderr is dropped.
applied() {
  local root="$1" preset="${2:-}" opt="${3:-}"
  (
    if [[ -n "$preset" ]]; then export RADV_DEBUG="$preset"; else unset RADV_DEBUG; fi
    if [[ -n "$opt" ]]; then export MOTHERCORE_RADV_BVH4="$opt"; else unset MOTHERCORE_RADV_BVH4; fi
    mothercore_apply_radv_bvh4 "$root" 2>/dev/null
    printf '%s' "${RADV_DEBUG:-}"
  )
}

check() {
  if [[ "$2" == "$3" ]]; then
    passes=$((passes + 1))
    printf 'ok   %s\n' "$1"
  else
    failures=$((failures + 1))
    printf 'FAIL %s\n     got:  %s\n     want: %s\n' "$1" "$2" "$3"
  fi
}

r="$TMP/old"; fake_root "$r" 0x1002 0x7551 26.2.5
check "RDNA 4 with Mesa 26.2.5 gets bvh4" "$(applied "$r")" bvh4

r="$TMP/fixed"; fake_root "$r" 0x1002 0x7551 26.3.1
check "RDNA 4 with Mesa 26.3.1 is left alone" "$(applied "$r")" ""

r="$TMP/old-7550"; fake_root "$r" 0x1002 0x7550 26.3.0
check "RX 9070 XT (0x7550) with 26.3.0 gets bvh4" "$(applied "$r")" bvh4

r="$TMP/navi44"; fake_root "$r" 0x1002 0x7590 26.2.9
check "RX 9060 XT (0x7590) with 26.2.9 gets bvh4" "$(applied "$r")" bvh4

r="$TMP/append"; fake_root "$r" 0x1002 0x7551 26.3.0
check "existing RADV_DEBUG is kept when bvh4 is added" "$(applied "$r" nocache)" "nocache,bvh4"
check "existing bvh4 is not added twice" "$(applied "$r" "nocache,bvh4")" "nocache,bvh4"

r="$TMP/rdna3"; fake_root "$r" 0x1002 0x744c 26.2.5
check "RDNA 3 is left alone" "$(applied "$r")" ""

r="$TMP/nvidia"; fake_root "$r" 0x10de 0x2204 26.2.5
check "NVIDIA is left alone" "$(applied "$r")" ""

r="$TMP/nover"; fake_root "$r" 0x1002 0x7551 -
check "no Mesa library is left alone" "$(applied "$r")" ""

r="$TMP/steam"; fake_root "$r" 0x1002 0x7551 26.2.5
fake_root "$r" 0x1002 0x7551 26.3.1 run/host/usr/lib64
check "Steam container host library counts" "$(applied "$r")" ""

r="$TMP/optout"; fake_root "$r" 0x1002 0x7551 26.2.5
check "MOTHERCORE_RADV_BVH4=0 turns it off" "$(applied "$r" "" 0)" ""

printf '\n%d passed, %d failed\n' "$passes" "$failures"
[[ "$failures" -eq 0 ]]
