#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
SCRIPT_PATH="$SCRIPT_DIR/$(basename "${BASH_SOURCE[0]}")"
# shellcheck source=/dev/null
source "$SCRIPT_DIR/common.sh"

REPO_ROOT="$(mothercore_repo_root)"
mothercore_load_config "$REPO_ROOT"

DRY_RUN=0
RUN_SETUP=0
NO_TAIL=0
PRINT_ENV=0
PROFILE="release"
GAME_ARG=""
PASS_ARGS=()

usage() {
  cat <<'EOF'
Usage: linux/run.sh [options] [game_exe_or_dir] [-- extra mothercore args...]

Launch an Xbox Series title via mothercore.exe inside Proton (umu-run).

Options:
  --dry-run                Prepare without passing --execute to mothercore.exe
  --setup                  Run linux/setup.sh before launching
  --profile <name>         Binary profile: release (default), diag, or tracy
  --gpu <auto|nvidia|amd>  Override GPU vendor detection
  --no-tail                Do not stream play.log to stdout while running
  --print-env              Print resolved environment and command, then exit
  -h, --help               Show this help message
EOF
}

ORIG_ARGS=("$@")
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --setup)
      RUN_SETUP=1
      shift
      ;;
    --profile)
      if [[ $# -lt 2 ]]; then
        printf 'error: --profile requires an argument.\n' >&2
        exit 1
      fi
      PROFILE="$2"
      shift 2
      ;;
    --gpu)
      if [[ $# -lt 2 ]]; then
        printf 'error: --gpu requires auto, nvidia, or amd.\n' >&2
        exit 1
      fi
      export MOTHERCORE_LINUX_GPU="$2"
      shift 2
      ;;
    --no-tail)
      NO_TAIL=1
      shift
      ;;
    --print-env)
      PRINT_ENV=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      PASS_ARGS+=("$@")
      break
      ;;
    -*)
      PASS_ARGS+=("$1")
      shift
      ;;
    *)
      if [[ -z "$GAME_ARG" ]]; then
        GAME_ARG="$1"
      else
        PASS_ARGS+=("$1")
      fi
      shift
      ;;
  esac
done

case "$PROFILE" in
  release|diag|tracy) ;;
  *)
    printf 'error: invalid profile "%s" (expected release, diag, or tracy).\n' "$PROFILE" >&2
    exit 1
    ;;
esac

if [[ "$RUN_SETUP" -eq 1 && "$PRINT_ENV" -eq 0 ]]; then
  "$SCRIPT_DIR/setup.sh"
fi

if [[ "$PRINT_ENV" -eq 0 ]] && ! command -v umu-run >/dev/null 2>&1; then
  mothercore_reexec_in_nix "$REPO_ROOT" "$SCRIPT_PATH" "${ORIG_ARGS[@]}" || true
  printf 'error: umu-run is required to launch mothercore under Proton.\n' >&2
  if [[ -f "$REPO_ROOT/flake.nix" ]]; then
    printf 'Install umu-launcher or run: nix develop "%s"\n' "$REPO_ROOT" >&2
  else
    printf 'Install umu-launcher.\n' >&2
  fi
  exit 1
fi

GAME_INPUT="${GAME_ARG:-${MOTHERCORE_GAME_EXE:-}}"
if [[ -z "$GAME_INPUT" ]]; then
  printf 'error: no game executable specified.\n' >&2
  printf 'Pass /path/to/game/Game.exe or set MOTHERCORE_GAME_EXE in ~/.config/mothercore/linux.env.\n' >&2
  exit 1
fi

if [[ -d "$GAME_INPUT" ]]; then
  GAME_EXE="$(find "$GAME_INPUT" -maxdepth 2 -type f -iname '*.exe' ! -iname 'mothercore.exe' 2>/dev/null | head -n 1)"
  if [[ -z "$GAME_EXE" ]]; then
    printf 'error: could not find a game executable inside directory "%s".\n' "$GAME_INPUT" >&2
    exit 1
  fi
else
  GAME_EXE="$GAME_INPUT"
fi

if [[ ! -f "$GAME_EXE" ]]; then
  printf 'error: game executable not found: %s\n' "$GAME_EXE" >&2
  exit 1
fi
GAME_EXE="$(mothercore_abspath "$GAME_EXE")"
GAME_DIR="$(dirname "$GAME_EXE")"

MOTHERCORE_EXE="$REPO_ROOT/target/x86_64-pc-windows-msvc/$PROFILE/mothercore.exe"
if [[ ! -f "$MOTHERCORE_EXE" && -f "$REPO_ROOT/bin/mothercore.exe" ]]; then
  # Release package layout: prebuilt binary beside the linux/ folder.
  MOTHERCORE_EXE="$REPO_ROOT/bin/mothercore.exe"
fi
if [[ ! -f "$MOTHERCORE_EXE" ]]; then
  printf 'error: mothercore.exe not found at %s\n' "$MOTHERCORE_EXE" >&2
  printf 'Build it first with: %s/build.sh%s, or use a release package (bin/mothercore.exe).\n' "$SCRIPT_DIR" "$([[ "$PROFILE" == "release" ]] || printf ' --%s' "$PROFILE")" >&2
  exit 1
fi

PROTON_DIR="$(mothercore_find_proton || true)"
if [[ -z "$PROTON_DIR" ]]; then
  printf 'error: no Steam Proton installation found. Set PROTONPATH=/path/to/proton.\n' >&2
  exit 1
fi

if [[ ! -f "$WINEPREFIX/pfx/system.reg" ]]; then
  printf 'warning: Proton prefix %s is not initialized yet; run %s/setup.sh first for best results.\n' "$WINEPREFIX" "$SCRIPT_DIR" >&2
elif mothercore_has_old_d3dcompiler; then
  printf 'warning: d3dcompiler_47.dll is an outdated 2013 version; run %s/setup.sh to update it for host ray tracing.\n' "$SCRIPT_DIR" >&2
elif ! mothercore_has_native_d3dcompiler; then
  printf 'warning: native d3dcompiler_47.dll is not installed in %s/pfx; host ray tracing will stay disabled until %s/setup.sh runs.\n' "$WINEPREFIX" "$SCRIPT_DIR" >&2
fi

if [[ -n "${MOTHERCORE_RESOLUTION:-}" ]]; then
  printf 'warning: MOTHERCORE_RESOLUTION=%s is set; Xbox Series X builds allocate a fixed 64 MiB 4K backbuffer arena and can assert on lower resolutions.\n' "$MOTHERCORE_RESOLUTION" >&2
fi

GPU_VENDOR="$(mothercore_detect_gpu)"
CPUS="$(nproc 2>/dev/null || echo 8)"
PRELOAD_DEFAULT="$(( (CPUS * 3) / 4 ))"
[[ "$PRELOAD_DEFAULT" -lt 4 ]] && PRELOAD_DEFAULT=4
[[ "$PRELOAD_DEFAULT" -gt 18 ]] && PRELOAD_DEFAULT=18

DSTORAGE_DEFAULT="$(( (CPUS * 2) / 3 ))"
[[ "$DSTORAGE_DEFAULT" -lt 4 ]] && DSTORAGE_DEFAULT=4
[[ "$DSTORAGE_DEFAULT" -gt 16 ]] && DSTORAGE_DEFAULT=16

export GAMEID="${GAMEID:-umu-default}"
export PROTONPATH="$PROTON_DIR"
# When MOTHERCORE_PIPELINE_BLOBS=0 (#732 RADV/RDNA2 workaround), avoid forcing
# vkd3d-proton's pipeline_library_app_cache unless the user set VKD3D_CONFIG.
_blobs_lower="${MOTHERCORE_PIPELINE_BLOBS:-1}"
_blobs_lower="${_blobs_lower,,}"
if [[ "$_blobs_lower" != "0" && "$_blobs_lower" != "off" ]]; then
  export VKD3D_CONFIG="${VKD3D_CONFIG:-pipeline_library_app_cache}"
fi

export MOTHERCORE_CACHE_DIR="${MOTHERCORE_CACHE_DIR:-$(mothercore_to_wine_path "$MOTHERCORE_LINUX_CACHE")}"
export MOTHERCORE_DATA_DIR="${MOTHERCORE_DATA_DIR:-$(mothercore_to_wine_path "$MOTHERCORE_LINUX_DATA/data")}"

SHADER_REPLACE_DIR="$REPO_ROOT/target/shader-replace"
if [[ ! -d "$SHADER_REPLACE_DIR" && -d "$REPO_ROOT/bin/shader-replace" ]]; then
  # Release package layout.
  SHADER_REPLACE_DIR="$REPO_ROOT/bin/shader-replace"
fi
if [[ -d "$SHADER_REPLACE_DIR" && -z "${MOTHERCORE_SHADER_REPLACE:-}" ]]; then
  export MOTHERCORE_SHADER_REPLACE
  MOTHERCORE_SHADER_REPLACE="$(mothercore_to_wine_path "$SHADER_REPLACE_DIR")"
fi

# What settings.ini sets (by hand or in the F10 menu) wins over these defaults.
mothercore_default_unless_saved MOTHERCORE_FRAME_RATE frame_rate 60
# Leave MOTHERCORE_PRELOAD_THREADS unset unless the user chose one so mothercore's
# RAM- and UMA-aware worker cap protects 16 GB systems and handhelds (#456, #755).
export MOTHERCORE_DSTORAGE_WORKERS="${MOTHERCORE_DSTORAGE_WORKERS:-$DSTORAGE_DEFAULT}"
export MOTHERCORE_DSTORAGE_STAGING_MB="${MOTHERCORE_DSTORAGE_STAGING_MB:-128}"
export MOTHERCORE_DSTORAGE_CACHE_GB="${MOTHERCORE_DSTORAGE_CACHE_GB:-64}"
# Shader caches big enough to keep the title's pipelines from one run to the
# next (Mesa's for RADV, the NVIDIA driver's), unless the user set them.
export MESA_SHADER_CACHE_MAX_SIZE="${MESA_SHADER_CACHE_MAX_SIZE:-32G}"
export __GL_SHADER_DISK_CACHE_SIZE="${__GL_SHADER_DISK_CACHE_SIZE:-12884901887}"

dlss_symlinks=()
case "$GPU_VENDOR" in
  nvidia)
    export PROTON_FORCE_NVAPI="${PROTON_FORCE_NVAPI:-1}"
    export VKD3D_FILTER_DEVICE_NAME="${VKD3D_FILTER_DEVICE_NAME:-NVIDIA}"
    export DXVK_FILTER_DEVICE_NAME="${DXVK_FILTER_DEVICE_NAME:-NVIDIA}"
    export __GL_SHADER_DISK_CACHE="${__GL_SHADER_DISK_CACHE:-1}"
    export __GL_SHADER_DISK_CACHE_SKIP_CLEANUP="${__GL_SHADER_DISK_CACHE_SKIP_CLEANUP:-1}"
    export __GL_SHADER_DISK_CACHE_PATH="${__GL_SHADER_DISK_CACHE_PATH:-$MOTHERCORE_LINUX_CACHE/gl-shader-cache}"

    if [[ -e "$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlss.dll" ]]; then
      export MOTHERCORE_DLSS_PATH="${MOTHERCORE_DLSS_PATH:-$(mothercore_to_wine_path "$MOTHERCORE_LINUX_DLSS_DIR")}"
      mothercore_default_unless_saved MOTHERCORE_UPSCALER upscaler dlss
      mothercore_default_unless_saved MOTHERCORE_UPSCALER_SCALE upscaler_mode balanced
      mothercore_default_unless_saved MOTHERCORE_REFLEX reflex boost
      dlss_symlinks+=("$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlss.dll")
      if [[ -e "$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlssg.dll" ]]; then
        mothercore_default_unless_saved MOTHERCORE_FRAME_GENERATION frame_generation 2x
        mothercore_default_unless_saved MOTHERCORE_FRAME_GENERATOR frame_generator dlss
        dlss_symlinks+=("$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlssg.dll")
      fi
      if [[ -e "$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlssd.dll" ]]; then
        dlss_symlinks+=("$MOTHERCORE_LINUX_DLSS_DIR/nvngx_dlssd.dll")
      fi
    fi
    ;;
  amd)
    export AMD_VULKAN_ICD="${AMD_VULKAN_ICD:-RADV}"
    # The glass prepass is left out for AMD's Windows compiler (amdxc64), which
    # RADV is not: keep it.
    export MOTHERCORE_AMD_GLASS_PREPASS="${MOTHERCORE_AMD_GLASS_PREPASS:-1}"
    # FSR 4 in place of FSR 3.1, when this Proton can (mothercore_proton_has_fsr4).
    if mothercore_proton_has_fsr4 "$PROTON_DIR"; then
      export PROTON_FSR4_UPGRADE="${PROTON_FSR4_UPGRADE:-1}"
    fi
    if [[ -z "${MOTHERCORE_FSR_PATH:-}" && -f "$MOTHERCORE_LINUX_FSR_DIR/amd_fidelityfx_loader_dx12.dll" ]]; then
      MOTHERCORE_FSR_PATH="$(mothercore_to_wine_path "$MOTHERCORE_LINUX_FSR_DIR")"
      export MOTHERCORE_FSR_PATH
    elif [[ -z "${MOTHERCORE_FSR_PATH:-}" && -f "$REPO_ROOT/bin/fsr/amd_fidelityfx_loader_dx12.dll" ]]; then
      # Release package: the DLLs it ships.
      MOTHERCORE_FSR_PATH="$(mothercore_to_wine_path "$REPO_ROOT/bin/fsr")"
      export MOTHERCORE_FSR_PATH
    fi
    if [[ "${MOTHERCORE_RADV_TRANSFER_QUEUE:-0}" == "1" ]]; then
      case ",${RADV_EXPERIMENTAL:-}," in
        *,transfer_queue,*) ;;
        ,,) export RADV_EXPERIMENTAL="transfer_queue" ;;
        *) export RADV_EXPERIMENTAL="${RADV_EXPERIMENTAL},transfer_queue" ;;
      esac
    fi
    if [[ -n "${MOTHERCORE_FSR_PATH:-}" ]]; then
      mothercore_default_unless_saved MOTHERCORE_UPSCALER upscaler fsr
      mothercore_default_unless_saved MOTHERCORE_UPSCALER_SCALE upscaler_mode balanced
    fi
    ;;
esac

PV_RW="$(mothercore_collect_pv_paths \
  "$REPO_ROOT" \
  "$GAME_DIR" \
  "$MOTHERCORE_LINUX_DATA" \
  "$MOTHERCORE_LINUX_CACHE" \
  "$WINEPREFIX" \
  "$MOTHERCORE_LINUX_DLSS_DIR" \
  "${dlss_symlinks[@]}")"
if [[ -n "$PV_RW" ]]; then
  export PRESSURE_VESSEL_FILESYSTEMS_RW="$PV_RW"
fi

MOTHERCORE_EXE_WIN="$(mothercore_to_wine_path "$MOTHERCORE_EXE")"
GAME_EXE_WIN="$(mothercore_to_wine_path "$GAME_EXE")"
LOG_WIN="$(mothercore_to_wine_path "$MOTHERCORE_LINUX_LOG")"

RUN_ARGS=("run" "$GAME_EXE_WIN")
if [[ "$DRY_RUN" -eq 0 ]]; then
  RUN_ARGS+=("--execute")
fi
RUN_ARGS+=("${PASS_ARGS[@]}")

if [[ "$PRINT_ENV" -eq 1 ]]; then
  cat <<EOF
GPU vendor:                   $GPU_VENDOR
PROTONPATH:                   $PROTONPATH
WINEPREFIX:                   $WINEPREFIX
MOTHERCORE_LINUX_DATA:              $MOTHERCORE_LINUX_DATA
MOTHERCORE_LINUX_CACHE:             $MOTHERCORE_LINUX_CACHE
PRESSURE_VESSEL_FILESYSTEMS_RW=${PRESSURE_VESSEL_FILESYSTEMS_RW:-}
MOTHERCORE_CACHE_DIR:               $MOTHERCORE_CACHE_DIR
MOTHERCORE_DATA_DIR:                $MOTHERCORE_DATA_DIR
MOTHERCORE_SHADER_REPLACE:          ${MOTHERCORE_SHADER_REPLACE:-}
MOTHERCORE_DLSS_PATH:               ${MOTHERCORE_DLSS_PATH:-}
MOTHERCORE_UPSCALER:                ${MOTHERCORE_UPSCALER:-}
MOTHERCORE_UPSCALER_SCALE:          ${MOTHERCORE_UPSCALER_SCALE:-}
MOTHERCORE_FRAME_GENERATION:        ${MOTHERCORE_FRAME_GENERATION:-}
MOTHERCORE_FRAME_GENERATOR:         ${MOTHERCORE_FRAME_GENERATOR:-}
MOTHERCORE_REFLEX:                  ${MOTHERCORE_REFLEX:-}
MOTHERCORE_DISPLAY_MODE:            ${MOTHERCORE_DISPLAY_MODE:-}
MOTHERCORE_PRELOAD_THREADS:         ${MOTHERCORE_PRELOAD_THREADS:-}
MOTHERCORE_DSTORAGE_WORKERS:        ${MOTHERCORE_DSTORAGE_WORKERS:-}
MOTHERCORE_EXE_WIN:                 $MOTHERCORE_EXE_WIN
GAME_EXE_WIN:                 $GAME_EXE_WIN
LOG_WIN:                      $LOG_WIN
EOF
  exit 0
fi

mkdir -p "$(dirname "$MOTHERCORE_LINUX_LOG")" "$MOTHERCORE_LINUX_DATA/data" "$MOTHERCORE_LINUX_CACHE/gl-shader-cache"
: > "$MOTHERCORE_LINUX_LOG"

BATCH_ARGS=()
for arg in "${RUN_ARGS[@]}"; do
  # Quote any argument that contains spaces for cmd.exe.
  if [[ "$arg" == *[[:space:]]* ]]; then
    BATCH_ARGS+=("\"$arg\"")
  else
    BATCH_ARGS+=("$arg")
  fi
done

BATCH_FILE="$(mktemp -p "$MOTHERCORE_LINUX_CACHE" mothercore-launch.XXXXXX.cmd)"
BATCH_WIN="$(mothercore_to_wine_path "$BATCH_FILE")"

cat > "$BATCH_FILE" <<EOF
@echo off
"$MOTHERCORE_EXE_WIN" ${BATCH_ARGS[*]} > "$LOG_WIN" 2>&1
set MOTHERCORE_RC=%ERRORLEVEL%
echo [mothercore exited with code %MOTHERCORE_RC%] >> "$LOG_WIN"
exit /b %MOTHERCORE_RC%
EOF

TAIL_PID=""
cleanup() {
  mothercore_inhibit_idle_stop
  if [[ -n "$TAIL_PID" ]]; then
    kill "$TAIL_PID" 2>/dev/null || true
    wait "$TAIL_PID" 2>/dev/null || true
  fi
  rm -f "$BATCH_FILE"
}
trap cleanup EXIT

if [[ "$NO_TAIL" -eq 0 ]]; then
  tail -n +1 -f "$MOTHERCORE_LINUX_LOG" &
  TAIL_PID=$!
fi

if [[ "$DRY_RUN" -eq 0 ]]; then
  mothercore_inhibit_idle_start || true
fi

# AMD's FidelityFX frame generation reads the Windows build and does not start on a Windows 10
# build, which is what a Proton prefix reports ("the context could not be made (FidelityFX 6)").
# Report Windows 11 to mothercore.exe only (Wine's per-program setting), once per prefix.
# MOTHERCORE_WIN11=0 leaves the prefix as it is.
if [[ "$DRY_RUN" -eq 0 && "$GPU_VENDOR" == "amd" && -n "${MOTHERCORE_FSR_PATH:-}" && "${MOTHERCORE_WIN11:-1}" != "0" ]]     && ! mothercore_has_win11_appdefault "$WINEPREFIX/pfx/user.reg"; then
  printf 'Reporting Windows 11 to mothercore.exe for FSR frame generation (MOTHERCORE_WIN11=0 skips this)...
'
  if ! umu-run reg add 'HKCU\Software\Wine\AppDefaults\mothercore.exe' /v Version /t REG_SZ /d win11 /f >/dev/null 2>&1; then
    printf 'warning: could not set Windows 11 for mothercore.exe: FSR frame generation may not start.
' >&2
  fi
fi

set +e
umu-run cmd /c "$BATCH_WIN"
UMU_RC=$?
set -e

sleep 0.2
MOTHERCORE_RC="$(sed -n 's/^\[mothercore exited with code \([0-9-]*\)\].*/\1/p' "$MOTHERCORE_LINUX_LOG" | tail -n 1 | tr -d '\r')"

# A run that ended before its first frame (#4000): say what is known and which
# Proton to try, whatever the exit status was.
mothercore_no_first_frame_hint "$MOTHERCORE_LINUX_LOG" "$PROTON_DIR"

if [[ "$UMU_RC" -ne 0 ]]; then
  exit "$UMU_RC"
fi
if [[ -n "$MOTHERCORE_RC" && "$MOTHERCORE_RC" -ne 0 ]]; then
  exit "$MOTHERCORE_RC"
fi
