# Ochin-NVIDIA

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**Ochin-NVIDIA** (`ochin-nvidia.exe`) is a Windows Direct3D 12 native execution and shader translation layer engineered specifically for mainstream **6 GB VRAM NVIDIA GPUs** (RTX 3050 6 GB Laptop, RTX 2060 6 GB, GTX 1660 Ti) and **16–32 GB RAM** hybrid-core PCs.

---

## Why Ochin-NVIDIA Exists

Most desktop configurations assume 12–24 GB of local VRAM. On 6 GB laptop and mainstream GPUs, default allocations quickly overflow the ~5.2 GB Windows DXGI local VRAM budget, causing:

- **PCIe VRAM spill** (8+ GB overflowing into shared system RAM), collapsing GPU frame times from ~25 ms to 170–200 ms.
- **Texture starvation** (`the card has no room for more; they wait`), leaving tens of thousands of surfaces untextured or gray.
- **Multi-second pipeline stalls** when blocking shader waits or full GPU shadow-compare passes saturate a 2048-core mobile GPU.

**Ochin-NVIDIA** keeps local VRAM tightly bounded within 6 GB hardware limits while preserving NVIDIA DLSS Super Resolution, AMD FSR 3 Frame Generation 2X, anti-aliased F1 settings menu, slim F3 stats HUD, and precompiled shader caching.

---

## Core Engineering & Performance Highlights

| Area | Implementation | Benefit on 6 GB GPUs |
| :--- | :--- | :--- |
| **Darner v2026.12.02.01 VRAM & Runtime Stack** | `crates/ochin-simd`, `OCHIN_PAGE_BUFFERS=3`, `OCHIN_TEX_PARK`, `OCHIN_HEAP_TWIN=1`, `OCHIN_CBV_ALIGN=1`, `OCHIN_WRITE_SITES=auto`, `OCHIN_ALIAS_SHARE=1`, `OCHIN_SAMPLED_MARKS=0`, `OCHIN_NONCOHERENT_NO_BACK=1`, `OCHIN_EXACT64=1`, `OCHIN_TITLE_AFFINITY=free`, `OCHIN_ASK_JOIN_COST=1` | Cuts 2+ GB shared-GPU RAM, removes per-texture shader atomic marks (-10 ms GPU), enables write-only GPU heap twins & HDR alias sharing, parks idle textures safely against RAM floors, and adds dedicated shader Preload GUI. |
| **Groupshared Tiled Ambient Compute** | `crates/ochin-gpu/src/ambient.rs` | Parallelizes `mean` (64-thread tree reduction), tiles `gather` via `groupshared` memory (64× fewer global reads), steps AO spirals without per-tap `sin`/`cos`, and uses targeted per-buffer UAV barriers. |
| **AVX2 Descriptor Scan & Per-Heap Page Writes** | `crates/ochin-gpu/src/descriptor/host.rs` | AVX2 SIMD fast path for 32-byte descriptor diffing, per-heap DirectStorage physical-page write tracking across multiple view heaps, and full 2,048-slot host sampler heaps. |
| **Batched Indirect Clamp Fast-Path** | `crates/ochin-gpu/src/indirect/batch.rs` | Coalesces initial job/count/budget reads and uses a lock-free single-group `InterlockedAdd` fast path when jobs fit in the remaining frame budget. |
| **Compact Open-Addressing Shader BDD** | `crates/ochin-shader/src/structure.rs` | Replaces `HashMap` unique table in lane-mask structurization with 4-byte open-addressing slots for lower memory usage and faster multi-threaded shader translation. |
| **Thin-List Arena Leak & Cap Fix** | `crates/ochin-gpu/src/list/thin.rs` | Immediately reclaims untranslated `UPLOAD`/`EXTERNAL` arena slots from abandoned command recordings and caps idle list retention at 256. |
| **Pure `SLOT_MEMORY` Loads, Global-Buffer SRV CSE (`DOM_LOADS`) & Clean Smoke/Air Probes** | `crates/ochin-shader/src/emit/`, `crates/ochin-gpu/src/ambient.rs`, `draw.rs`, `scripts/play-6gb.ps1` | Marks host-immutable `SLOT_MEMORY` directory loads pure and adds global-buffer-aware cross-block/cross-loop `RawBuffer` SRV CSE (`OCHIN_SHADER_OPT=1023`, `MiniVI #396` / `VIctory-xmem` / `ReVIctory`), adds world-space `CS_ShadeAlpha_` probe capping (`OCHIN_AMBIENT_AIR_PROBES=4`, `ScarlettPort #843`) + `OCHIN_AMBIENT_CLEAN=1` (`cool_fox #151`, via `VIctory-RTX v3.0.0`) to eliminate smoke/air glitches, and defaults 6 GB preset to cloud-aligned **DLSS Performance (`952×536`) + AMD CAS `0.55`**. |
| **Adaptive Frame-Gen Pacer & Standby-Safe Residency (`OCHIN_FG_PACE`)** | `crates/ochin-gpu/src/frame.rs`, `host.rs`, `streamline/fsr.rs`, `residency.rs` | Ports `mandy #3062 + #3278`'s adaptive `Follow` pacer (`OCHIN_FG_PACE=auto|<fps>|0`) onto `frame.rs`'s host clock so **both AMD FSR 3 FG and DLSS-G** receive evenly paced real frames instead of uncapped alternating bursts (with cold-stall recovery), and prevents Windows standby RAM dips on ≥24 GB PCs from firing false-positive 1-second `HeapOptimizeResources`/pool-destroy stutters. |
| **RT-Off GI Preset Auto-Tuning (Series S & X), Sky Early-Exit & Alpha Bound** | `crates/ochin-loader/src/rt_preset.rs`, `crates/ochin-gpu/src/ambient.rs`, `draw.rs`, `host.rs`, `list.rs` | Automatically tunes **both** Preset 0 (Series S) and Preset 1 (Series X) via `OCHIN_RT_PRESET=nort` when RT is off (8× fewer dead ScreenProbe GI rays, 3× smaller GI budget, half-res SSR/water kept intact), skips distant `>900 m` sky pixels in ambient compute, bounds indoor alpha/particle sky glow (`OCHIN_AMBIENT_ALPHA`), and caches per-`HostList` depth-state/indirect/bindless heap lookups (`MiniVI #388/#394`, `ReVIctory`). |
| **DXIL Bitcode Float-PHI Promotion, ALU Folding & 256 B Upload Copy Filter** | `crates/ochin-shader/src/emit/bitcode/opt.rs`, `crates/ochin-gpu/src/shadow.rs` | Promotes bitcast-wrapped `i32` PHI webs directly to `f32` (`MiniVI #311`), algebraically folds idempotent `Saturate`/`FMax`/`FMin` calls (`MiniVI #314`), and skips unchanged 256-byte GPU upload blocks via `OCHIN_COPY_FILTER` (`ReZOnGithub/VIctory-lap` via `MiniVI #383`). |
| **Darner v2026.12.02.02 & #295 NVIDIA Shader Levers** | `crates/ochin-shader`, `crates/ochin-gpu/src/sharpen.rs`, `host/heap_order.rs`, `texture/hoist.rs`, `pool.rs` | Ports all 6 `Darner #295` GPU shader levers (`OCHIN_LICM_CBUF=1`, `OCHIN_LEGACY_FINITE=31`, `OCHIN_MOVREL_WATERFALL`, `OCHIN_SHADER_OPT=511`, `OCHIN_SHADER_LOOP_LIMIT_OF`, unfolded Wave64 shadow masks — **-4.8 ms GPU / +13% FPS** on RTX), post-tonemap NIS + **AMD CAS** sharpening (`#308`), submission-order thin uploads/heap refreshes (`#302`, eliminates black skin flashes), 512 MB small-card VRAM headroom (`#247`), `TITLE_PRIORITY_MAX=0` (`#199`), lock-free pool reclaim (`#283`), and out-of-order UAV drain (`#279`). |
| **Sharded Lock-Free List Lookups & Tiered Buffer Index (`MiniVI #331/#374/#376/#377/#372`)** | `crates/ochin-gpu/src/listcpu.rs`, `descriptor.rs`, `descriptor/host.rs`, `resource.rs`, `shadow.rs`, `compose.rs`, `kernel.rs` | `OCHIN_PLACED_SEEN`, `OCHIN_VIEWS_SHARDED`, and `OCHIN_SHADOW_SHARDED` eliminate shared `RwLock` contention; size-tiered `BTreeMap` indices (`4K/64K/1M/16M`) accelerate buffer lookups (`linkoovosh/LinkoArts-build`); `HostHeap::drop` purges deferred flip queues; `compose.rs` prevents NaN white-out blocks; and `startup_restore_priority` preserves `OCHIN_TITLE_PRIORITY_MAX`. |
| **Native NVIDIA Hardware Float Ops (`OCHIN_HOST_FLOAT`)** | `crates/ochin-shader/src/emit/lower.rs`, `emit/mod.rs`, `crates/ochin-gpu/src/host.rs` | Lowers `v_max`, `v_min`, `v_med3`, and `v_mul_legacy` (`ZERO_SIGN`) directly to native NVIDIA hardware float instructions instead of software NaN/zero emulation branches in every shader (credited to `readmet3xt-lab/foxhound` via `HUAXIANs/VIctory-RTX`). |
| **Lock-Free Kept Release, Epoch Filter & CPU Pool Scaling** | `crates/ochin-gpu/src/descriptor/host.rs`, `watch.rs`, `land.rs`, `list/thin.rs`, `shadow.rs` | `OCHIN_KEPT_APART=1` cuts dynamic descriptor lock wait by ~61% across 13.5k tables/frame (`Darner #239`), `PageEpochs::collect_after` filters stale heap twin epochs without extra allocations (`Darner #259`), and helper thread pools scale dynamically with CPU cores (`Darner #234`). |
| **Present-Wait Early Release & Cloud-Safe Render Align** | `crates/ochin-gpu/src/queue/behind.rs`, `crates/ochin-gpu/src/streamline/plan.rs` | `OCHIN_PRESENT_RELEASE=2` releases the title's present wait when ≤2 submissions remain ahead (-4.2 ms p90), and `OCHIN_FFX_RENDER_ALIGN=8` aligns DLSS Balanced (`1096×616`) / Performance (`952×536`) render sides to 8-pixel multiples so volumetric clouds render cleanly (credited to `Androtim/MiniVI`). |
| **Async Submit Split, Small-Buffer Pack & NIS Sharpening** | `scripts/play-6gb.ps1`, `apps/ochin-nvidia/src/play.rs` | Passes `--set OCHIN_SUBMIT_SPLIT=2` (safe mode-2 async submission thread, -5.5 to -7.5 ms CPU), `--set OCHIN_PACK_SMALL=1` (196 MB → 4 MB small card-hash buffers), `--set OCHIN_INDIRECT_BATCH=3`, `--set OCHIN_NARROW_BARRIERS=1`, `--set OCHIN_PROCESS_MEMORY=0`, and `OCHIN_SHARPEN=0.35` with `DLSS Balanced` + FSR 3 FG 2X. |
| **Release Pipeline Deny-List & 6 GB Preset** | `crates/ochin-gpu/src/pipeline.rs`, `scripts/play-6gb.ps1` | Optional $O(1)$ `HashSet` pipeline skip list, compute-first pipeline compilation (`OCHIN_COMPUTE_FIRST=1`), and clean `play` subcommand integration without overriding verified VRAM defaults. |

---

## Verified Hardware Measurements

**Test System:** Intel Core i5-13450HX (10C/16T), NVIDIA GeForce RTX 3050 6 GB Laptop GPU, 32 GB DDR5 RAM, Windows 11 x64.

| Metric | Uncalibrated 6 GB Run | Ochin-NVIDIA (`scripts/play-6gb.ps1`) |
| :--- | :--- | :--- |
| **Gameplay Base FPS (Series S)** | 4.4 – 6.6 FPS (stuttering) | **12 – 24 FPS native** (**23 – 48 FPS** with FSR 3 FG 2X) |
| **Textures Held Back for Room** | 27,368+ (gray/untextured surfaces) | **0** |
| **Multi-Second Shader Freezes** | Frequent (up to 20s stalls) | **Eliminated** (precompiled pipeline library + shader cache) |
| **Memory Residency** | 6.8 GB local + heavy shared spill | **4,514 / 6,144 MiB local VRAM** (~1.6 GB headroom) |

---

## Building & Running

### 1. Build from source (Windows 11 / Rust)

```powershell
cargo build --release -p ochin-nvidia
```

This compiles `target\release\ochin-nvidia.exe`.

### 2. Launch with the 6 GB VRAM Preset

```powershell
.\scripts\play-6gb.ps1 -Game "C:\path\to\your\title.exe" -Console series-s
```

Or double-click `Play-Ochin-NVIDIA.cmd` after building.

Settings, shader caches, and logs are stored in `%LOCALAPPDATA%\ochin-nvidia\` (or `OCHIN_HOME`). All runtime switches use the `OCHIN_*` prefix (saved by the in-game **F1** menu to `ochin-settings.txt`).

### 3. Documentation

- Troubleshooting & crash guide: [docs/troubleshooting.md](docs/troubleshooting.md)
- Architecture & memory notes: [docs/architecture.md](docs/architecture.md), [docs/windows-memory.md](docs/windows-memory.md)

---

## Asset Policy & Acknowledgments

- **GPL-3.0-or-later open-source code only:** No proprietary files, keys, executables, or copyrighted assets are hosted or linked in this repository.
- **Dedicated credits & thanks:** Ochin-NVIDIA builds upon the open-source Xbox-to-PC D3D12 runtime ecosystem under GPL-3.0, with core architecture, VRAM reworks, and optimizations gratefully credited to **[TrustNo1/Darner](https://codefloe.com/TrustNo1/Darner)**, **[ProjectLeonida/mandy](https://github.com/ProjectLeonida/mandy)**, **[Androtim/MiniVI](https://github.com/Androtim/MiniVI)**, and the many open-source contributors listed in [CREDITS.md](CREDITS.md).
