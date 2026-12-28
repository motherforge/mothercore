#!/usr/bin/env bash
# Tests of the launcher's defaults against settings.ini (mothercore_setting_saved,
# mothercore_default_unless_saved in linux/common.sh): no Proton or GPU needed.
#
# Run: linux/tests/settings-defaults.sh   (exit status 0 when every case passes)
set -euo pipefail

COMMON="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/../common.sh"
RUN_SH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/../run.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
failures=0
passes=0

# What MOTHERCORE_UPSCALER ends as with settings.ini text $1 ("-": no file) and, if
# given, the variable set to $2 before.
upscaler_with() {
  local data
  data="$(mktemp -d "$TMP/data.XXXX")"
  if [[ "$1" != "-" ]]; then
    mkdir -p "$data/data/0000/"
    printf '%b' "$1" >"$data/data/0000/settings.ini"
  fi
  (
    unset MOTHERCORE_UPSCALER
    [[ $# -lt 2 ]] || export MOTHERCORE_UPSCALER="$2"
    # shellcheck source=/dev/null
    source "$COMMON"
    MOTHERCORE_LINUX_DATA="$data"
    mothercore_default_unless_saved MOTHERCORE_UPSCALER upscaler dlss
    env | sed -n 's/^MOTHERCORE_UPSCALER=//p'
  )
}

# What MOTHERCORE_UPSCALER_SCALE ends as with settings.ini text $1.
scale_with() {
  local data
  data="$(mktemp -d "$TMP/data.XXXX")"
  mkdir -p "$data/data/0000/"
  printf '%b' "$1" >"$data/data/0000/settings.ini"
  (
    unset MOTHERCORE_UPSCALER_SCALE
    # shellcheck source=/dev/null
    source "$COMMON"
    MOTHERCORE_LINUX_DATA="$data"
    mothercore_default_unless_saved MOTHERCORE_UPSCALER_SCALE upscaler_mode balanced
    env | sed -n 's/^MOTHERCORE_UPSCALER_SCALE=//p'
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

check "no settings.ini: the default" "$(upscaler_with -)" dlss
check "upscaler=off in the file: left to the file" "$(upscaler_with 'upscaler=off\n')" ""
check "spaces, case and CRLF" "$(upscaler_with '[picture]\r\n Upscaler = OFF \r\n')" ""
check "no newline at the end" "$(upscaler_with '[picture]\nupscaler=fsr')" ""
check "default in the file: the default" "$(upscaler_with 'upscaler = default\n')" dlss
check "a comment sets nothing" "$(upscaler_with '# upscaler = off\n; upscaler = off\n')" dlss
check "another option sets nothing" "$(upscaler_with 'upscaler_mode = quality\n')" dlss
check "the user's variable wins over the file" "$(upscaler_with 'upscaler=off\n' fsr)" fsr
check "the user's off wins over the default" "$(upscaler_with - off)" off

check "upscaler_mode=default is saved: no balanced default" "$(scale_with 'upscaler_mode = default\n')" ""
check "upscaler_mode=native is saved: no balanced default" "$(scale_with 'upscaler_mode = native\n')" ""
check "no upscaler_mode line: the balanced default" "$(scale_with 'upscaler = off\n')" balanced

# run.sh must leave upscaler, upscaler mode, frame generation/generator and
# Reflex to settings.ini and F10: no mothercore_default_unless_saved call for them.
injected="$(grep -E 'mothercore_default_unless_saved[[:space:]]+MOTHERCORE_(UPSCALER|UPSCALER_SCALE|FRAME_GENERATION|FRAME_GENERATOR|REFLEX)([[:space:]]|$)' "$RUN_SH" || true)"
check "run.sh injects no upscaler, mode, frame-generation or reflex default" "$injected" ""

printf '\n%d passed, %d failed\n' "$passes" "$failures"
[[ "$failures" -eq 0 ]]
