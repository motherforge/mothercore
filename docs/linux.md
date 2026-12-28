# Mothercore on Linux (Proton) [Test]

Mothercore's Linux version is the same `mothercore.exe` as on Windows, run through Proton
(`vkd3d-proton`) with `umu-launcher`. It is a **test build**: it was made and tested on
Windows only, and it is the players who try it on Linux. Please report what works and what
does not (see "How to report" at the end).

## What you need

- Your own copy of the game (the folder with `Game.exe` and its archives).
- Steam with **Proton - Experimental**, or GE-Proton 11-16 or newer (on AMD it is picked
  first, for FSR 4), or `PROTONPATH=/path/to/proton`.
- `umu-launcher` (`umu-run`), `winetricks` and `cabextract` from your distribution
  (Arch/Fedora: `umu-launcher winetricks cabextract`; Debian/Ubuntu: `winetricks cabextract`
  and umu-launcher from its releases).
- Vulkan drivers for your card: Mesa RADV on AMD, the proprietary driver on NVIDIA.

Nothing of the game, of Windows or of a GPU vendor is in the package: `linux/setup.sh`
fetches Microsoft's `d3dcompiler_47.dll` into your Proton prefix (for host ray tracing) and,
on AMD, AMD's signed FidelityFX DLLs, each from its maker.

Caches, saves, logs and the Proton prefix live outside the package folder
(`~/.local/share/mothercore` and `~/.cache/mothercore`, or `MOTHERCORE_HOME`).

## Quickstart (release package)

1. Extract `Mothercore-<version>-linux.zip` anywhere and open a terminal in its folder. If the
   scripts are not executable after extraction: `chmod +x linux/*.sh`.
2. Prepare the prefix and the downloads (once):

   ```bash
   ./linux/setup.sh
   ```

   `./linux/setup.sh --check` shows the state without changing anything. For DLSS on
   NVIDIA, pass `--dlss-dir /folder/with/nvngx_dlss.dll`.
3. Start the game:

   ```bash
   ./linux/run.sh /path/to/game/Game.exe
   ```

   The first start translates every shader (10 to 30 minutes, the `Compiling pipelines`
   bar); later starts load them from the cache. The log is `~/.local/share/mothercore/play.log`,
   also shown in the terminal (`--no-tail` hides it).

The Windows launcher is not used on Linux: settings are in F10 in game (saved to
`settings.ini`) and in `~/.config/mothercore/linux.env` (below).

## Building from source

`./linux/build.sh --install-toolchain` cross-compiles `mothercore.exe` and the replacement
shaders as a Windows `x86_64-pc-windows-msvc` binary with `cargo-xwin` (needs `clang`,
`lld`, `llvm`, `cargo-xwin` and `dxc`; Rust from `rust-toolchain.toml` with the
`x86_64-pc-windows-msvc` target). `run.sh` takes the build in `target/` over `bin/`.

---

## Persistent Configuration (`~/.config/mothercore/linux.env`)

Copy [linux/config.example.env](../linux/config.example.env) to `~/.config/mothercore/linux.env` to store your local game path, custom data directory (`MOTHERCORE_HOME`), Proton path, or preferred `MOTHERCORE_*` defaults without modifying tracked files:

```bash
mkdir -p ~/.config/mothercore
cp linux/config.example.env ~/.config/mothercore/linux.env
```

Once configured, you can start the game simply with:

```bash
./linux/run.sh
```

`linux/run.sh` automatically exposes non-standard directories (and any resolved symlink targets, such as external DLSS DLLs) to Proton's `steamrt4` container via `PRESSURE_VESSEL_FILESYSTEMS_RW`.

---

## GPU & Driver Notes

### Under Wine/Proton (automatic)

- **Upload heaps in system memory.** Before making its device under Wine, Mothercore adds `no_upload_hvv` to `VKD3D_CONFIG`, so vkd3d-proton keeps `UPLOAD` heaps in system memory as the Windows drivers do instead of splitting staging memory between system memory and the BAR; that split caused a run-to-run frame-rate difference under Proton. `MOTHERCORE_WINE_UPLOAD_HVV=1` leaves vkd3d-proton's own placement.
- **RADV transfer queue (AMD).** Under Wine, before the first device, Mothercore adds an entry for `mothercore.exe` to `~/.drirc` with `radv_enable_transfer_queue=true` (RADV's DMA copy queue for D3D12 copy queues). Existing entries stay; the entry is added once. `MOTHERCORE_NO_DRIRC=1` (or `MOTHERCORE_RADV_TRANSFER_QUEUE=0`) stops this. `RADV_EXPERIMENTAL=transfer_queue` or `RADV_PERFTEST=transfer_queue` on the Linux side does the same without the file.
- **RDNA 4 with old Mesa.** For an RX 9000 / R9700 with Mesa older than 26.3.1, `linux/run.sh` adds `RADV_DEBUG=bvh4` (unless `RADV_DEBUG` already has `bvh4`), preventing the driver losing the card under ray tracing. Update Mesa to 26.3.1 or newer when possible; `MOTHERCORE_RADV_BVH4=0` turns this off.
- **NVIDIA ray tracing under Wine.** Structures the game updates in place are kept whole instead of compacted (`MOTHERCORE_RT_KEEP_WHOLE`), and builds wait for the copies of positions (`MOTHERCORE_RT_COPIES_FIRST`); both are on by themselves on a discrete NVIDIA card under Wine to avoid Xid 13/109 driver faults, and `0` turns either off. Copies of ray tracing structures also wait on the copy stage (`vkd3d-proton`).
- **Borderless under Wine.** A borderless window also gets `WS_POPUP` so Wayland compositors treat it as full-screen, and leaving borderless keeps a window that started borderless shown.
- **Desktop input method (fcitx, ibus).** Before any window is created under Wine, Mothercore turns Wine's per-app `UseXIM` off for `mothercore.exe`, so a held key's repeats cannot pile up ahead of later keys at low frame rates. `MOTHERCORE_IME_DETACH=0` leaves it on; your own `UseXIM` registry setting is left alone.

### NVIDIA

- Enables `PROTON_FORCE_NVAPI=1`, `VKD3D_FILTER_DEVICE_NAME=NVIDIA`, `DXVK_FILTER_DEVICE_NAME=NVIDIA`, and persistent NVIDIA GL/Vulkan shader caches outside the repo.
- `run.sh` no longer injects `MOTHERCORE_UPSCALER`, `MOTHERCORE_UPSCALER_SCALE`, `MOTHERCORE_REFLEX`, `MOTHERCORE_FRAME_GENERATION` or `MOTHERCORE_FRAME_GENERATOR`. `settings.ini` and the F10 menu control upscaler, upscaler mode, frame generation/generator and Reflex (`upscaler=off` included), and their rows stay editable in F10. Set one of those variables yourself (environment or `linux.env`) only to force it over `settings.ini`.
- `VKD3D_CONFIG=pipeline_library_app_cache` keeps compiled pipelines in `mothercore`'s own disk cache instead of duplicating them in `vkd3d-proton.cache`.

### AMD

- Defaults `AMD_VULKAN_ICD=RADV`.
- `linux/setup.sh` fetches AMD's signed FidelityFX DLLs (SDK v2.4.0: loader, FSR 4 upscaler, frame generation; SHA-256 checked) into `~/.local/share/mothercore/fsr/` (`--skip-fsr` to skip; a failed download only warns and leaves FSR off). If `bin/fsr` of the package holds them, that folder is used instead. `linux/run.sh` then sets `MOTHERCORE_FSR_PATH` to that folder; upscaler, upscaler mode and frame generation are left to `settings.ini` and F10. A `MOTHERCORE_FSR_PATH` of your own (a `Z:\...` Windows path) takes precedence.
- FSR 4 itself (not 3.1) and its ML frame generation need a Proton that reads `PROTON_FSR4_UPGRADE` and ships an `amdxc64.dll` exporting `UpdateFfxApiProviderEx` (GE-Proton 11, proton-cachyos). On AMD, when `PROTONPATH` is unset, the scripts pick the newest such Proton before Proton Experimental (which runs FSR 3.1 only) and `linux/run.sh` sets `PROTON_FSR4_UPGRADE=1`. The log's `runs=` on the `FSR: the title's upscaler context made` line says which version runs. Keep that Proton recent: GE-Proton 11-3 (July 2026) crashed RADV 26.2 in `vkCreateComputePipelines` right after host ray tracing started; GE-Proton 11-16 runs. `linux/tests/proton-selection.sh` tests this choice on fake Proton trees (no Steam or GPU needed). Frame generation is set in `settings.ini` or F10 (`frame_generator=fsr` with a frame-generation factor); `run.sh` sets neither variable.
- `MOTHERCORE_AMD_GLASS_PREPASS=1` by default: the breakable-glass prepass is left out only for AMD's Windows compiler (`amdxc64`), which RADV is not.

---

## Screen Blanking

Gamepad input is not X or Wayland input, so the screensaver, DPMS or the desktop's idle timer can blank the screen in the middle of a game. While the game runs, `linux/run.sh` keeps it awake and leaves your settings as they were afterwards:

- **GNOME and KDE (Wayland or X11)**: holds a session inhibitor with `gnome-session-inhibit` or `kde-inhibit` (from `gnome-session` / `kde-cli-tools`) when it is installed; without it, or if it exits at once, the launcher says so. On KDE the launcher runs `kde-inhibit --power --screenSaver`, which asks Plasma to inhibit power management and the screensaver; whether this holds off the screensaver and suspend on Plasma 5.27 and 6 is not yet verified. To check, set short screen-lock and suspend timeouts, start the game, play with only a gamepad past both, and see whether the screen stays on and the machine stays awake.
- **X11 without a session inhibitor**: switches off the X server's screensaver and DPMS with `xset`, then restores the timeout and cycle that `xset q` reported (and re-enables DPMS only if it was enabled). This covers window managers without a desktop environment, but not idle daemons such as `xscreensaver`, `xautolock` or `xidlehook`, which keep their own timers. If the launcher is killed with `SIGKILL`, the next launch on that display restores the old settings (saved in `$XDG_RUNTIME_DIR`), also with `MOTHERCORE_LINUX_INHIBIT_IDLE=0`; to restore the defaults by hand, run `xset s default +dpms`.
- gamescope (Steam Deck Game Mode) is left alone. Other Wayland compositors are not handled yet.

Set `MOTHERCORE_LINUX_INHIBIT_IDLE=0` (environment or `linux.env`) to turn this off.

---

## First-Run Shader Pre-Warming & Controls

- **Two-stage pipeline pre-warming**: on a cold first launch, `mothercore` pre-warms roughly `~60,000` startup pipelines while holding title input on the landing screen (`Compiling pipelines` bar at the top). Press **Cross (`X`) / `A` / `Enter`** after input unlocks to start loading, which triggers a second render-phase batch (`~23,500` pipelines). Both batches cache to disk for fast subsequent launches.
- **Overlays & windowing**:
  - `F9`: Toggle performance overlay.
  - `F10`: Toggle live `mothercore` settings menu (writes to `settings.ini`).
  - `Alt+Enter`: Toggle borderless fullscreen (`MOTHERCORE_DISPLAY_MODE=borderless` can also be used safely at startup).
- **Controllers & KB+M**: DualSense/DualShock 4 controllers work natively over Bluetooth/USB HID; once a controller button is pressed, keyboard-to-pad fallback steps aside automatically.

---

## Troubleshooting

- **Host ray tracing disabled / shader compile errors**: run `./linux/setup.sh` to install the native Microsoft `d3dcompiler_47.dll`. Wine's builtin may fail on `RWByteAddressBuffer::Load4`; the old 2013 Microsoft DLL can instead fail with `X3506: unrecognized compiler target 'cs_5_1'` or `vs_5_1`. Setup recognizes that exact old version and upgrades it to Windows SDK 10.0.28000.2705, saving the original as `d3dcompiler_47.dll.old-2013`. Other native DLL versions are left untouched. Check `play.log` for `host ray tracing: on` after starting the game; DLL presence alone does not confirm shader compilation.
- **`int3` / `0x80000003` crash at startup with custom resolution**: leave `MOTHERCORE_RESOLUTION` unset on Series X builds. The title allocates a fixed 64 MiB 4K backbuffer arena and asserts if lower resolutions leave too much of that arena unused; `mothercore` scales the window automatically.
- **Blank/frozen window under X11 compositors (`picom`, etc.) or tiling WMs**: toggle fullscreen with your window manager or `Alt+Enter` so the compositor unredirects the swap chain window.
- **NVIDIA: the same long stalls every session although mothercore's pipelines load from its cache** (#1841): `linux/run.sh` turns on the NVIDIA driver's own shader disk cache in `$MOTHERCORE_LINUX_CACHE/gl-shader-cache` (with `__GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1`). If `play.log` shows the pipeline blobs loading with nothing refused or missing, but stalls of several seconds come back at the same places every session, check that cache: when its index files (`*.toc`) stop changing after a session while its data file keeps growing, the driver writes new shaders without indexing them and compiles them again next time. Quit mothercore, move the `gl-shader-cache` folder aside (or delete it) and start again; the driver rebuilds it during the next session. One report went from stalls of up to 90 s to a longest stall of 3.5 s after doing this.
- **No picture at all, then a crash at `+0x2215c35` after 20 to 30 s (frame 0)** (#4000): seen on one NVIDIA machine with Proton Experimental `experimental-11.0-20261123b`, with fresh prefixes and empty caches, where GE-Proton 11-17 presents. `play.log` has `stall: no frame begun for 20 s (frame 1)` and no `swap chain: presenting` line. The cause is not known yet; `linux/run.sh` prints a note after such a run and names an installed GE-Proton 11-16+ to try (`PROTONPATH=/path/to/GE-Proton11-17 ./linux/run.sh ...`).
- **Debugging stalls or black frames**: launch with `MOTHERCORE_STALL_S=5` (dumps all thread stacks on stalls) or `MOTHERCORE_CAPTURE=/tmp/mothercore-capture` (saves presented PNGs), e.g. `MOTHERCORE_STALL_S=5 ./linux/run.sh`.

---

## How to report

Open an issue at https://github.com/motherforge/mothercore/issues titled
`[Linux] <card>, <distro>, <Proton version>, <what happened>`, with `play.log` from
`~/.local/share/mothercore` and the output of `./linux/setup.sh --check`. Say what worked too:
the picture, the sound, the controls, frame generation, how long the first start took.
