<div align="center">

# MOTHERCORE

**Native x86-64 Windows & Linux (Proton) Runtime and DirectX 12.X -> DirectX 12 Translation Layer**

[![Latest Release](https://img.shields.io/github/v/release/motherforge/mothercore?style=for-the-badge&color=2563eb&label=Stable)](https://github.com/motherforge/mothercore/releases/latest)
[![Pre-Release](https://img.shields.io/github/v/release/motherforge/mothercore?include_prereleases&style=for-the-badge&color=0ea5e9&label=Beta)](https://github.com/motherforge/mothercore/releases)
[![License](https://img.shields.io/badge/License-GPL--3.0--only-1e293b?style=for-the-badge)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.88%2B-334155?style=for-the-badge&logo=rust)](rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20Proton-0f172a?style=for-the-badge)](docs/linux.md)

[Quick Start](#quick-start) · [Highlights](#highlights) · [Release Tracks](#release-tracks) · [Ultrawide & Mods](#ultrawide--mod-support) · [Provenance](#provenance--binary-verification-v045) · [Building](#building-from-source) · [Docs](#documentation)

</div>

---

Mothercore maps and executes x86-64 console binaries directly on your host CPU with zero CPU emulation, translates system and DirectStorage calls natively, and compiles RDNA2 (GFX10) shaders to **100% native PC DXIL** (with automatic DXR 1.1 `RayQuery` hardware ray-tracing lifting and zero HLSL replacement overrides by default) on DirectX 12.

> [!NOTE]
> **Source code only:** this repository contains no third-party binaries, game assets, or copyrighted content. Supply your own legally obtained files. See [Provenance](#provenance--binary-verification-v045) to verify release hashes.

---

## Release Tracks

| Track | Branch | Versions | Description |
|---|---|---|---|
| **HLE Stable** | [`main`](https://github.com/motherforge/mothercore/tree/main) | `v0.4.5` -> `v0.4.9` | Current stable DirectX 12.X HLE runtime, launcher, overlays, mod manager, and ultrawide support. |
| **Native PC Beta** | [`native/v1`](https://github.com/motherforge/mothercore/tree/native/v1) | `v0.5.0-beta` | Next-generation native PC track (`mothercore-native`) with a **Native / Classic (HLE)** switch in the launcher. |

---

## Highlights

| Subsystem | What Mothercore Provides |
|---|---|
| **All-in-One Launcher** | Top-tabbed native `egui` launcher with one-click runtime downloads, preset profiles, settings undo, and NVIDIA shader heap readout. |
| **100% Native DXIL** | Full GFX10 -> SSA IR -> PC DXIL translation with automatic BVH-walk -> DXR 1.1 `RayQuery` lifting and zero HLSL replacement overrides. |
| **Fast Warm Caching** | Content-addressed BLAKE3 shader cache, D3D12 driver blob cache, stable translator-keyed `warm-manifest-v1.bin`, and drawn-first menu hold. |
| **Memory & Streaming** | D3D12MA 128 MiB persistent VRAM texture heaps, alias-pool VRAM sharing, AVX2 SIMD BCPack decompression, and optional ReBAR GPU upload heaps. |
| **Upscaling & Frame Gen** | NVIDIA DLSS / DLAA / Ray Reconstruction / Streamline DLSS Frame Generation, AMD FSR 3 / 3.1, Intel XeSS Frame Generation, NVIDIA Reflex, and AMD Anti-Lag 2. |
| **F9 & F10 Overlays** | **F9** Performance HUD (live FPS, frametime sparkline, CPU/GPU telemetry, VRAM pool breakdown) and **F10** in-game Settings Menu. |
| **Ultrawide (21:9 / 32:9)** | Native Hor+ ultrawide output on retail builds plus built-in pattern-based `mothercore-ultrawide` fallback for other builds. |
| **Built-in Mod Manager** | Native `.dll` / `.asi` loader with `load-order.txt`, `all-off.txt`, 38-mod catalog (dependency/conflict checks), sidecar profiles, and TrueKeys detection. |
| **Input & Haptics** | 1:1 mouse & keyboard camera/controls, Xbox controllers, and DualSense / DualShock 4 with adaptive triggers and audio haptics. |

---

## System Requirements

| Component | Minimum | Recommended |
|---|---|---|
| **OS** | Windows 10 (22H2+) or Windows 11 64-bit | Windows 11 24H2+ (WDDM 3.2 for ReBAR GPU upload heaps) |
| **CPU** | 6-core / 12-thread x86-64 with AVX2 | 8-core / 16-thread+ (Ryzen 5000/7000/9000 or Intel 12th-14th Gen+) |
| **GPU** | DX12 Ultimate (Mesh Shaders + DXR 1.1 + Enhanced Barriers):<br>NVIDIA RTX 20+, AMD RX 6000+, or Intel Arc | NVIDIA RTX 40 / 50 series or AMD RX 7000 / 9000 series |
| **VRAM** | 8 GB (1080p / balanced) | 12-16 GB+ (1440p / 4K with hardware ray tracing) |
| **RAM** | 16 GB | 32 GB+ |
| **Storage** | SSD with 5+ GB free for caches | NVMe SSD |

> [!IMPORTANT]
> **NVIDIA GPUs:** Set the NVIDIA driver shader heap size to **1024-2048 MiB** once via `mothercore.exe nv-profile --mb 1024` (or `launcher/nvidia-shader-heap.cmd` as Administrator) to prevent `0x887A0005` Device Lost errors under heavy shader workloads.

---

## Quick Start

1. **Extract Mothercore** to a writable folder (avoid `Program Files`).
2. **Open `mothercore-launcher.exe`** (or double-click `mothercore.exe`).
3. Let the launcher fetch required runtime DLLs from their official sources (or place them beside `mothercore.exe`):
   - **DirectX 12 Agility SDK** (`D3D12\D3D12Core.dll`) - *Required*
   - **AMD FidelityFX SDK** (`fsr\`) - *Optional (FSR upscaling & frame gen)*
   - **NVIDIA DLSS / Streamline** (`dlss\`) - *Optional (RTX cards only)*
4. Select your target directory on **Home**, pick your display/quality preset, and click **PLAY**.

### In-Session Hotkeys

| Key | Action |
|---|---|
| **F9** | Cycle the Performance HUD (`Small` -> `Medium` -> `Off`) |
| **F10** | Open / close the in-game Settings Menu |
| **Alt + Enter** | Toggle borderless fullscreen / windowed |

---

## Ultrawide & Mod Support

- **Ultrawide (`21:9` / `32:9`):** Pick any ultrawide resolution in the launcher or `MOTHERCORE_RESOLUTION`. Retail builds use Mothercore's verified Hor+ display/UI patches; other builds automatically fall back to the built-in pattern-based `mothercore-ultrawide` patcher (no `unsupported build` abort).
- **Mods:** Drop `.dll` or `.asi` files into `mods\` (managed in the launcher's **Mods** tab). Supports `mods\load-order.txt`, `mods\all-off.txt`, `MOTHERCORE_NO_MODS=1`, and automatic missing-dependency/conflict notices for 38 known mods (Kerosene, VISE, SixM/FasterMP, TrueKeys, etc.).

---

## Architecture & Memory Model

<p align="center">
  <img src="docs/images/memory-architecture.svg" width="100%" alt="Mothercore Memory and Execution Architecture">
</p>

| Memory Pool | Who Uses It | Host Location | How Data Moves |
|---|---|---|---|
| **Alias Pool (Render Targets & Pass Buffers)** | GPU only | **VRAM** (shared physical heaps) | Never copied back to RAM |
| **Dynamic CPU-Written Buffers** | CPU writes, GPU reads | **RAM + VRAM** | Dirty 4 KB / 64 KB pages uploaded via fence-reused staging ring |
| **Shared CPU + GPU Heaps** | CPU & GPU | **VRAM (ReBAR GPU Upload Heap)** | CPU writes land directly in CPU-visible VRAM on ReBAR + Win11 24H2+ |
| **Streamed Textures** | GPU | **VRAM** (D3D12MA 128 MiB heaps) | Sub-allocated blocks filled via DirectStorage & staging ring |
| **Explicit CPU Readbacks** | GPU writes, CPU reads | **VRAM -> Readback Buffer** | Selective copyback only for known CPU-read targets |

---

## Building from Source

Requires **Rust 1.88+** (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)), MSVC build tools, and the Windows 10/11 SDK (`rc.exe`).

```powershell
# Standard release build
cargo build --release --locked -p mothercore -p mothercore-launcher

# Diagnostics build (verbose logging & developer switches)
cargo build --locked --profile diag -p mothercore --features diagnostics

# Run workspace unit tests (no external files or GPU required)
cargo test --workspace --locked
```

---

## Provenance & Binary Verification (`v0.4.5`)

Every published binary has its complete source in this repository at its release tag under **GPL-3.0-only**.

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

```powershell
(Get-FileHash .\mothercore.exe -Algorithm SHA256).Hash.ToLower()
```

---

## Crate Overview

| Crate / App | Responsibility |
|---|---|
| `apps/mothercore` | Main executable: CLI subcommands, runtime startup, and embedded launcher entrypoint |
| `apps/mothercore-launcher` | Native `egui`/`eframe` launcher UI, settings manager, Mods tab, and dependency fetcher |
| `crates/mothercore-loader` | PE preparation, image mapping, import binding, thread/TLS hooks, and crash reporting |
| `crates/mothercore-hle` | Console API & DirectStorage HLE, input/DualSense, audio, and F10 settings menu |
| `crates/mothercore-gpu` | D3D12.X translation, VRAM pools/heaps, async submission, upscalers, and F9 HUD |
| `crates/mothercore-shader` | GFX10 decoder, SSA IR, Auto-RayQuery lifter, and native PC DXIL emitter |
| `crates/mothercore-formats` | Texture layouts, AVX2 SIMD BCPack, and audio decoders |
| `crates/mothercore-pipeline` | Content-addressed disk cache and converter traits |
| `crates/mothercore-modman` | Mod folder management, `load-order.txt`, 38-mod catalog, sidecar profiles, TrueKeys |
| `crates/mothercore-ultrawide` | Pattern-based ultrawide & any-resolution patcher fallback |

---

## Documentation

- [Environment Variables](docs/environment-variables.md)
- [Controls & Input](docs/controls-and-input.md)
- [Frame Generation](docs/frame-generation.md)
- [Shader Cache](docs/shader-cache.md)
- [Troubleshooting & Crashes](docs/troubleshooting-and-crashes.md)
- [Pre-Benchmark Verification](docs/pre-benchmark-verification.md)
- [Linux / Proton Guide](docs/linux.md)

## License & Credits

Licensed under **GPL-3.0-only**. See [LICENSE](LICENSE) and [NOTICE](NOTICE) for the full upstream provenance record.

| Project | What came from it |
|---|---|
| upstream-amd | Base fixed view heap, AMD fixes, mouse and keyboard, FSR frame generation |
| [Darner](https://github.com/tyr0nsur/Darner) | DualSense input, button prompts, NVIDIA profile, HDR10, AMD shader-compiler fixes |
| [jaxe](https://github.com/MrEikka/jaxe) | Intel XeSS frame generation |
| [port-gellhorn](https://github.com/luannzin/port-gellhorn) | Audio decoding on dedicated threads |
| [CoinTosser](https://git.gtahub.st/coin_tossing/CoinTosser) | Pipeline, submission, and DirectStorage performance |
| [Tequila](https://github.com/recompdev/tequila) / VODKA | Native DLAA, texture budget policy, x86-64-v3 builds, mod manager, pattern-based ultrawide |
| [PengVIn](https://git.gtahub.st/Panzanella/PengVIn) | Render scale of the title's own upscaler, FidelityFX masks |
| [Beer](https://git.gtahub.st/Beer-XOF/Beer) | DLSS Ray Reconstruction |
| [JIANGCHE](https://git.gtahub.st/error_890/JIANGCHE) | Job/element pool crash guards, AMD night window barrier, texture sharpness |
| [ReVIve](https://gitgud.io/Jrjy3/ReVIve) | Wine and Proton fixes |
| [EngineHook](https://git.gtahub.st/EngineHook/EngineHook) | Ray-tracing instance walk |
