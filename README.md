# Ochin-NVIDIA

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**Ochin-NVIDIA** is a performance-focused fork of [VIctory on NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA) engineered specifically for mainstream **6 GB VRAM NVIDIA GPUs** (RTX 3050 6 GB Laptop, RTX 2060 6 GB, GTX 1660 Ti) and **16–32 GB RAM** hybrid-core PCs.

---

## Why This Fork Exists

Most high-end tuning targets 12–24 GB VRAM desktop cards. On 6 GB laptop and mainstream GPUs, default settings rapidly exceed the ~5.2 GB Windows DXGI local VRAM budget, causing:

- **PCIe VRAM spill** (8+ GB overflowing into shared system RAM), collapsing GPU frame times from ~25 ms to 170–200 ms.
- **Texture starvation** (`the card has no room for more; they wait`), leaving tens of thousands of surfaces untextured or gray.
- **0.4 FPS pipeline compilation stalls** when blocking waits (`VICTORY_PIPELINE_WAIT_ALL=1`) or full GPU shadow-compare passes (`VICTORY_CARD_ALL=1`) saturate a 2048-core mobile GPU.

Ochin-NVIDIA keeps local VRAM strictly within budget while retaining full upstream DLSS Super Resolution, AMD FSR 3 Frame Generation 2X, anti-aliased F1/F3 overlay UI, and shader cache preloading (`v2026.11.30.03`+ base).

---

## Key Fork-Specific Contributions

| Area | Implementation | Benefit on 6 GB GPUs |
| :--- | :--- | :--- |
| **Sparse Texture Pool Compaction** | `crates/victory-gpu/src/pool.rs`, `draw.rs`, `resource.rs`, `descriptor/host.rs` (`VICTORY_POOL_COMPACT=0` disables; ported from `Androtim/MiniVI`) | Actively drains under-utilized 64 MiB texture blocks under VRAM pressure and returns emptied blocks immediately to D3D12, eliminating hundreds of MB of fragmented free space over DXGI budget. |
| **Groupshared Tiled Ambient Compute** | `crates/victory-gpu/src/ambient.rs` (ported from `Androtim/MiniVI`) | Replaces single-threaded `mean` and uncached `gather` with 64-thread groupshared reductions/tiling (64× fewer global reads in `gather`), golden-angle rotation without per-tap `sin`/`cos`, and targeted per-buffer UAV barriers. |
| **Thin-List Arena Leak & Cap Fix** | `crates/victory-gpu/src/list/thin.rs` (ported from `Androtim/MiniVI`) | Reclaims untranslated `UPLOAD`/`EXTERNAL` boxed arena slots when recordings are abandoned and caps idle `BACKS` list retention at 256. |
| **Release Pipeline Skipping** | `crates/victory-gpu/src/pipeline.rs`, `draw.rs` (`VICTORY_SKIP_PIPELINES_FILE` / `VICTORY_DENY_PIPELINES_FILE`) | $O(1)$ `HashSet` shader deny-list enabled in release builds for optional custom pipeline skip lists. |
| **Cadenced Heap Buffer Audits** | `crates/victory-gpu/src/draw.rs` (`VICTORY_HEAP_BUFFER_INTERVAL`) | Optional frame cadence control for descriptor heap buffer passes to reduce CPU preparation spikes on lower-core CPUs. |
| **Active 6 GB Texture Recycling** | `scripts/play-6gb.ps1` (`VICTORY_TEXTURE_SOFT_MB=1800`, `VICTORY_SPARE_BLOCKS=2`, `VICTORY_SPARE_SCALE=1`, `VICTORY_TEXTURE_KEEP=0`, `VICTORY_TEXTURE_SWEEP=whole`, `VICTORY_CARD_ROOM_FOR_TARGETS_MB=512`) | Eliminates `held back for room` texture starvation (dropped from 27,368 held textures to **0**) while keeping VRAM strictly bounded on 6 GB cards. |
| **Non-Blocking 6 GB Tuning** | `scripts/play-6gb.ps1` (`VICTORY_COMPUTE_FIRST=1`, `VICTORY_PIPELINE_COMPUTE_WAIT=1`, `VICTORY_WINDOWS_BAR_MB=0` on 32 GB RAM, `VICTORY_CARD_STEPS=2`, `VICTORY_RELAY=2`) | Eliminates multi-second shader freezes, window flickering, and PCIe VRAM spill while prioritizing compute pipelines for clean rendering. |

---

## Verified Hardware Measurements

**Test System:** Intel Core i5-13450HX (10C/16T), NVIDIA GeForce RTX 3050 6 GB Laptop GPU, 32 GB DDR5 RAM, Windows 11 x64.

| Metric | Uncalibrated 6 GB Run | Ochin-NVIDIA (`scripts/play-6gb.ps1`) |
| :--- | :--- | :--- |
| **Interior / Prologue Base FPS** | 4.4 – 5.9 FPS (stuttering) | **15 – 17 FPS native** (**30 – 34 FPS** with FSR 3 FG 2X) |
| **GPU Frame Time (Interior)** | 169 – 206 ms | **22 – 27 ms** |
| **Textures Held Back for Room** | 27,368+ (missing/gray surfaces) | **0** |
| **0.4 FPS Shader Freezes** | Frequent (up to 20s stalls) | **Eliminated** (async compile + `v2026.11.30.03` preload fix) |
| **Memory Residency** | 6.5 GB local + 8.6 GB shared spill | Bounded within ~5.1–5.2 GB DXGI budget |

---

## Building & Running

### 1. Build from source (Windows 11 / Rust)

```powershell
cargo build --release -p victory
```

### 2. Launch with the 6 GB VRAM Preset

```powershell
.\scripts\play-6gb.ps1 -Game "C:\path\to\your\title.exe" -Console series-s
```

The launcher automatically detects 16 GB vs 32 GB system RAM, configures ReBAR window mapping, writes `%LOCALAPPDATA%\victory\victory-settings.txt` with 6 GB-safe defaults, and launches `victory.exe play` with Series S profile, DLSS Quality, and AMD FSR 3 Frame Generation 2X.

### 3. Upstream Guide & Full F1 / Environment Reference

This fork stays closely synced with `trustno1-coder/VIctory-NVIDIA` (including the anti-aliased F1 settings menu, slim F3 stats overlay, DLSS / FSR 3 FrameGen integration, and `v2026.11.30.03` shader preload preservation).

- Full upstream F1 menu & `VICTORY_*` reference: [docs/README-upstream-nvidia.md](docs/README-upstream-nvidia.md)
- Troubleshooting & crash guide: [docs/troubleshooting.md](docs/troubleshooting.md)
- Architecture & memory notes: [docs/architecture.md](docs/architecture.md), [docs/windows-memory.md](docs/windows-memory.md)

---

## Asset Policy & Credits

- **GPL-3.0 open-source code only**: No proprietary game files, keys, executables, or copyrighted assets are hosted or linked in this repository.
- Built on top of the open-source `VIctory` / `VIctory-NVIDIA` ecosystem with low-VRAM and compute optimizations ported from [Androtim/MiniVI](https://github.com/Androtim/MiniVI).
