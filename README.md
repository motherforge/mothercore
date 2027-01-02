# Mothercore

**A native x86-64 Windows compatibility layer and D3D12.X → D3D12 runtime (`v0.4.5`).**

Mothercore maps and executes x86-64 console binaries directly on your host CPU with zero CPU emulation, translates system and DirectStorage calls natively through its HLE layer, and compiles RDNA2 (GFX10) shaders to **100% native PC DXIL** (with automatic DXR 1.1 `RayQuery` hardware ray-tracing lifting and zero HLSL replacement overrides by default) on DirectX 12.

Runtime configuration uses native `MOTHERCORE_*` environment variables (see [Environment Variables](docs/environment-variables.md)), CLI flags on `mothercore.exe`, and the embedded Cyber-Glass Launcher / `F10` Settings Menu.

> [!NOTE]
> **This repository contains source code only — no third-party binaries, assets, or copyrighted content are included.** You must supply your own legally obtained files. Where the code comes from, and how to check that a download matches it: [Provenance](#provenance--binary-verification-v045).

**Verification & Reference Runs:**
- Pre-benchmark verification checklist & reference runs (`LOOP_LIMIT = 0`, zero dropped pipeline/RT draws, zero forced fence bypasses, Frame Generation off by default), recorded for `v0.3.0`: [Pre-Benchmark Verification](docs/pre-benchmark-verification.md)
- Runtime switches & CLI reference (`MOTHERCORE_*` only): [Environment Variables](docs/environment-variables.md)
- Known crash offsets & diagnostics: [Troubleshooting & Crashes](docs/troubleshooting-and-crashes.md)

---

## Highlights

| Subsystem | What Mothercore Provides |
|---|---|
| **All-in-One Binary** | Single `mothercore.exe` with an embedded animated **Cyber-Glass Launcher** (double-click to open the UI, or pass CLI arguments for direct/headless use). |
| **100% Native DXIL** | Full GFX10 → SSA IR → PC DXIL translation with automatic BVH-walk → DXR 1.1 `RayQuery` lifting and zero HLSL replacement overrides. |
| **Fast Warm Caching** | Content-addressed BLAKE3 shader cache, D3D12 driver blob cache, stable translator-keyed `warm-manifest-v1.bin`, and smart drawn-first menu hold. |
| **Memory & Streaming** | D3D12MA 128 MiB persistent VRAM texture heaps, alias-pool VRAM sharing, AVX2 SIMD BCPack decompression, and optional ReBAR GPU upload heaps. |
| **Upscaling & Frame Gen** | NVIDIA DLSS / DLAA / Streamline DLSS Frame Generation, AMD FSR 3 / 3.1, Intel XeSS Frame Generation, NVIDIA Reflex, and AMD Anti-Lag 2. |
| **Cyber-Glass Overlays** | **F9** painted System Performance HUD (live FPS, frametime sparkline, CPU/GPU telemetry, VRAM pool breakdown) and **F10** painted Settings Menu. |
| **Input & Haptics** | 1:1 mouse & keyboard camera/controls, Xbox controllers, and DualSense / DualShock 4 support with adaptive triggers and audio haptics. |

---

## System Requirements

| Component | Minimum | Recommended |
|---|---|---|
| **OS** | Windows 10 (22H2+) or Windows 11, 64-bit | Windows 11 24H2+ (WDDM 3.2 for ReBAR GPU upload heaps) |
| **CPU** | 6-core / 12-thread x86-64 with AVX2 | 8-core / 16-thread+ modern x86-64 (Ryzen 5000/7000/9000 or Intel 12th–14th Gen+) |
| **GPU** | DirectX 12 Ultimate (Mesh Shaders + DXR 1.1 + Enhanced Barriers):<br>NVIDIA RTX 20 series+, AMD RX 6000 series+, or Intel Arc | NVIDIA RTX 40 / 50 series or AMD RX 7000 / 9000 series |
| **VRAM** | 8 GB (1080p / balanced settings) | 12–16 GB+ (1440p / 4K with hardware ray tracing) |
| **RAM** | 16 GB RAM | 32 GB+ RAM |
| **Storage** | SSD with 5+ GB free for shader & pipeline caches | NVMe SSD |

> [!IMPORTANT]
> **NVIDIA GPUs:** Set the NVIDIA driver shader heap size to **1024–2048 MiB** once via `mothercore.exe nv-profile --mb 1024` (or `launcher/nvidia-shader-heap.cmd` as Administrator) to prevent `0x887A0005` Device Lost errors under heavy shader workloads. Mothercore and the reference benchmark never modify driver settings automatically — apply this profile on the host beforehand.

---

## Quick Start

1. **Place `mothercore.exe`** in a writable folder (avoid `Program Files`).
2. **Double-click `mothercore.exe`** to open the animated **Mothercore Launcher**.
3. On first open, let the launcher fetch the required runtime DLLs directly from their official sources (or place them manually beside `mothercore.exe`):
   - **DirectX 12 Agility SDK** (`D3D12\D3D12Core.dll`) — *Required*
   - **AMD FidelityFX SDK** (`fsr\`) — *Optional (FSR upscaling & frame gen)*
   - **NVIDIA DLSS / Streamline** (`dlss\`) — *Optional (RTX cards only)*
4. Select your target directory on the **Home** tab, configure **Display**, **Quality**, and **Controls**, and click **PLAY**.

### In-Session Hotkeys

| Key | Action |
|---|---|
| **F9** | Cycle the Cyber-Glass Performance HUD (`Small` → `Medium` → `Off`) |
| **F10** | Open / close the Cyber-Glass Settings Menu |
| **Alt + Enter** | Toggle borderless fullscreen / windowed |

---

## Building from Source

Requires **Rust 1.88+** (toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml)), MSVC build tools, and the Windows 10/11 SDK (`rc.exe` for icon embedding).

```powershell
# Standard release build (all-in-one mothercore.exe)
cargo build --release --locked -p mothercore

# Diagnostics build (verbose logging & developer switches)
cargo build --locked --profile diag -p mothercore --features diagnostics

# Run workspace tests (no external files or GPU required)
cargo test --workspace --locked
```

The output binary is produced at `target\release\mothercore.exe`.

---

## Architecture & Memory Model

<p align="center">
  <img src="docs/images/memory-architecture.svg" width="100%" alt="Mothercore Animated Memory and Execution Architecture">
</p>

| Memory Pool | Who Uses It | Host Location | How Data Moves |
|---|---|---|---|
| **Alias Pool (Render Targets & Pass Buffers)** | GPU only | **VRAM** (shared physical heaps) | Never copied back to RAM |
| **Dynamic CPU-Written Buffers** | CPU writes, GPU reads | **RAM + VRAM** | Dirty 4 KB / 64 KB pages uploaded via fence-reused staging ring |
| **Shared CPU + GPU Heaps** | CPU & GPU | **VRAM (ReBAR GPU Upload Heap)** | CPU writes land directly in CPU-visible VRAM on ReBAR + Win11 24H2+ |
| **Streamed Textures** | GPU | **VRAM** (D3D12MA 128 MiB heaps) | Sub-allocated blocks filled via DirectStorage & staging ring |
| **Explicit CPU Readbacks** | GPU writes, CPU reads | **VRAM → Readback Buffer** | Selective copyback only for known CPU-read targets |

---

## Provenance & Binary Verification (`v0.4.5`)

Every published program has its complete source in this repository, at the tag of its release, under **GPL-3.0-only**.

| | `v0.4.5` (current stable) |
|---|---|
| **Source** | tag [`v0.4.5`](https://github.com/motherforge/mothercore/tree/v0.4.5), commit [`e9d8450df5ca54c67bf74dc440f5cea0489fcaf1`](https://github.com/motherforge/mothercore/commit/e9d8450df5ca54c67bf74dc440f5cea0489fcaf1) |
| **Downloads** | [Release page](https://github.com/motherforge/mothercore/releases/tag/v0.4.5) |
| **Build** | `tools/build-release.ps1`, then `tools/package.ps1` |
| **License & credits** | [LICENSE](LICENSE), [NOTICE](NOTICE) |

| File | Bytes | SHA-256 |
|---|---:|---|
| `Mothercore-0.4.5.zip` | 18,922,907 | `1d99cdf842719ac96e3f5c5b4ac800c43b7a57e9e2e4692a5eb6f3396bd0c2e6` |
| `mothercore.exe` | 35,092,992 | `c133dbe803584ff2e038ad39e6b86820c3eff8c0d96b9fe4ea7989e8e5a197c1` |
| `mothercore-launcher.exe` | 10,894,848 | `67e954348ed2d61f9ff1169df384335390c192fd8deafa64077147dc33053e0c` |

The same hashes are in `SHA256SUMS.txt` on the release page. Check your copy in PowerShell before the first launch, and do not run a file whose hash differs:

```powershell
(Get-FileHash .\mothercore.exe -Algorithm SHA256).Hash.ToLower()
```

- `mothercore.exe` carries the commit it was built from and writes it at the top of its log (`build ..., commit ...`), so a log can be matched to its source.
- `Cargo.toml` and `VERSION` still read `0.4.0` at this tag. The release tag and the commit above identify the build.
- Other releases list their own hashes on their own release pages; the table above is for `v0.4.5` only.

---

## Crate Overview

| Crate / App | Responsibility |
|---|---|
| `apps/mothercore` | Main executable: CLI subcommands, runtime startup, and embedded launcher entrypoint |
| `apps/mothercore-launcher` | Native `egui`/`eframe` Cyber-Glass launcher UI, settings manager, and dependency fetcher |
| `crates/mothercore-loader` | PE preparation, image mapping, import binding, thread/TLS hooks, and crash reporting |
| `crates/mothercore-hle` | Console API & DirectStorage HLE, input/DualSense, audio, and F10 settings menu |
| `crates/mothercore-gpu` | D3D12.X translation, VRAM pools/heaps, async submission, upscalers, and F9 HUD |
| `crates/mothercore-shader` | GFX10 decoder, SSA IR, Auto-RayQuery lifter, and native PC DXIL emitter |
| `crates/mothercore-formats` | Texture layouts, AVX2 SIMD BCPack, and audio decoders (zero external dependencies) |
| `crates/mothercore-pipeline` | Content-addressed disk cache and converter traits |

---

## Reporting Issues

1. Check [Troubleshooting & Crashes](docs/troubleshooting-and-crashes.md) first if you hit exit code `-2147483645` (`0x80000003`): `crashes.log` (`data/<title-id>/crashes.log`, opened via *Advanced > Launcher Settings > Saves and settings* in the launcher) prints the exact `+0x...` offset.
2. Bundle your logs using *Logs > Make zip* in the launcher or `.\mothercore.exe zip-logs` (collects `play.log`, `crashes.log`, `options.ini`, `controls.ini`, and `settings.ini`), or attach `play.zip` / `crashes.log` directly. Review the archive before sharing.
3. **On GPU hangs or device removal (`0x887A0005` / `0x887A0006`):** Relaunch with `MOTHERCORE_D3D12_DRED=1` so the log records the command each list stopped at and the faulting GPU address. If the title's 30-second hang watchdog triggers (`+0x23cf683`), set `MOTHERCORE_STACKS_AT_KILL=1` to capture thread stacks.
4. **Open tracking:** Issue #8 (`0x80000003` at title `+0x1330a44`) remains open pending full logs.

---

## Versioning

- **Current stable release:** `v0.4.5`. `Cargo.toml` and `VERSION` still read `0.4.0`; the release tag is the version.
- **Release naming:** test builds of a release keep its number and change only the suffix: `v0.4.0-beta`, then `v0.4.0-rc.1`, `v0.4.0-rc.2` and so on, then the release `v0.4.0`. A new test build never bumps the patch number. `v0.4.1-beta` predates this scheme.
- Write release candidates as `-rc.N`, with the dot: it is the form the launcher's version check reads, and it keeps `rc.10` after `rc.2`. `-rc1` and `-beta` are not read as versions there.
- Fixes land on `main` first and reach users with the next published release. The launcher's updater checks GitHub's Latest release only — branch commits are not offered as updates until a release is published from them.

---

## Documentation

- [Environment Variables](docs/environment-variables.md)
- [Controls & Input](docs/controls-and-input.md)
- [Frame Generation](docs/frame-generation.md)
- [Shader Cache](docs/shader-cache.md)
- [Troubleshooting & Crashes](docs/troubleshooting-and-crashes.md)
- [Linux / Proton Guide](docs/linux.md)

## License

Licensed under **GPL-3.0-only**. See [LICENSE](LICENSE) for the terms.

### Origin & Credits

Mothercore is a modified version of other people's work. This tree started on 28 November 2026 from a snapshot of a chain of GPL-3.0-or-later projects, and was renamed and changed from there. [NOTICE](NOTICE) is the full record: every upstream and author, with the commit taken and what came from it. Keep both files with any copy you pass on.

Among the projects it builds on:

| Project | What came from it |
|---|---|
| upstream-amd | The direct base of this tree: the fixed view heap, AMD fixes, mouse and keyboard, FSR frame generation |
| [Darner](https://github.com/tyr0nsur/Darner) | DualSense input, button prompts, NVIDIA profile, HDR10, AMD shader-compiler fixes |
| [jaxe](https://github.com/MrEikka/jaxe) | Intel XeSS frame generation |
| [port-gellhorn](https://github.com/luannzin/port-gellhorn) | Audio decoding on threads of its own |
| [CoinTosser](https://git.gtahub.st/coin_tossing/CoinTosser) | Pipeline, submission and DirectStorage performance |
| [Tequila](https://github.com/recompdev/tequila) | Native DLAA, texture budget handling, x86-64-v3 release builds |
| [PengVIn](https://git.gtahub.st/Panzanella/PengVIn) | Render scale of the title's own upscaler, FidelityFX masks |
| [Beer](https://git.gtahub.st/Beer-XOF/Beer) | DLSS Ray Reconstruction |
| [JIANGCHE](https://git.gtahub.st/error_890/JIANGCHE) | Crash guards for the title's job and element pools, the night window barrier for AMD cards, texture sharpness with upscaling (commit `4e0514678fa4803de2931100ca6ba6734fe3c1b1`) |
| [ReVIve](https://gitgud.io/Jrjy3/ReVIve) | Wine and Proton fixes |
| [EngineHook](https://git.gtahub.st/EngineHook/EngineHook) | The ray-tracing instance walk |
