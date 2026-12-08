# Ochin-NVIDIA

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**Ochin-NVIDIA** (`ochin-nvidia.exe`) is a standalone Windows Direct3D 12 execution and RDNA2-to-DXIL shader translation runtime engineered specifically for mainstream **6–8 GB VRAM NVIDIA GPUs** (RTX 3050 6 GB Laptop, RTX 2060 6 GB, RTX 3060 / 4060 8 GB, RTX 40/50 Series) and **16–32 GB RAM** hybrid-core Windows 11 PCs.

> **Live Verified Result (RTX 3050 6 GB Laptop, i5-13450HX, 32 GB DDR5):** **30+ FPS** in dense city gameplay with **NVIDIA DLSS Super Resolution (Performance, 952×536 cloud-aligned) + AMD FSR 3 Frame Generation 2X**, smoothly paced frametimes, **zero** VRAM spill into shared RAM (`~3.6–4.5 / 6.1 GiB` local VRAM), **zero** `host memory pressure` sweeps, flat `20.1 GiB` free Windows commit, and **~3 hours continuous crash-free stability**.

---

## Why Ochin-NVIDIA Exists

Most desktop D3D12 translation configurations assume 12–24 GB of local VRAM. On 6 GB laptop and mainstream GPUs, uncalibrated allocations immediately overflow the ~5.2–5.5 GB Windows DXGI local VRAM budget, causing:

- **PCIe VRAM spill** (8+ GB overflowing into shared system RAM), collapsing GPU frame times from ~25 ms to 170–200 ms.
- **Texture starvation** (`the card has no room for more; they wait`), leaving tens of thousands of surfaces gray or untextured.
- **Uneven Frame Generation bursts & multi-second stalls** when uncapped frame pacing fights FSR 3 FG or Windows standby cache dips trigger 1-second `HeapOptimizeResources` sweeps.

**Ochin-NVIDIA** keeps local VRAM tightly bounded inside 6 GB limits while squeezing maximum real GPU & CPU throughput from Ampere/Ada/Blackwell hardware.

---

## Original & Upstreamed Contributions

| Contribution | Files | Impact |
| :--- | :--- | :--- |
| **Dual Series S (`Preset 0`) + Series X (`Preset 1`) RT-Off GI Auto-Tuning (`OCHIN_RT_PRESET=nort`)** | `crates/ochin-loader/src/rt_preset.rs`, `apps/ochin-nvidia/src/run.rs` | Unlike upstream patches that only tuned Preset 1 (Series X), Ochin-NVIDIA verifies and patches **both** Preset 0 (Series S) and Preset 1 (Series X) when RT is off — cutting dead ScreenProbe GI rays **8×** (`1.0 → 0.125`) and GI budget **3×** while preserving half-res SSR/water reflections. |
| **Polling-Loop Header Pinning in `DOM_LOADS` SRV CSE** *(upstreamed & credited in `Androtim/MiniVI #401`)* | `crates/ochin-shader/src/emit/bitcode/opt.rs` | Pins natural loop headers and irreducible RPO back-edges in `srv_memory_regions` before the `!has_writes` fast path, preventing cross-loop SRV merging from turning GPU spin-wait loops into multi-minute `DXGI_ERROR_DEVICE_HUNG` TDR hangs. |
| **Unified Adaptive Frame-Gen Pacer (`OCHIN_FG_PACE=auto`)** | `crates/ochin-gpu/src/frame.rs`, `host.rs`, `streamline/fsr.rs` | Adapts the `Follow` pacer (with cold-stall protection) onto the host frame clock so **both AMD FSR 3 FG (RTX 20/30) and NVIDIA DLSS-G (RTX 40/50)** receive smoothly paced real frames instead of alternating burst/stall cadences. |
| **Standby-Aware Host Residency on ≥24 GB Windows 11 PCs** | `crates/ochin-gpu/src/residency.rs` | Distinguishes Windows standby file-cache dips (`ullAvailPhys` ~256 MiB–3 GiB while 40–50 GiB commit is free) from real memory exhaustion, eliminating false-positive `HeapOptimizeResources` / warm-pool-destroy stutters. |
| **6 GB VRAM Zero-Spill Preset (`scripts/play-6gb.ps1`)** | `scripts/play-6gb.ps1`, `scripts/mem-monitor.ps1` | Auto-scales RAM/ReBAR tiers (16 GB vs 32 GB), pairs cloud-aligned DLSS Performance (`952×536`) + AMD CAS `0.55` + FSR 3 FG 2X + `OCHIN_POOL_TRIM=1` + `OCHIN_TEX_COMPACT=1` + safe `OCHIN_FAST_MATH=1` + bounded `OCHIN_DSTORAGE_CACHE_MB=1024`, plus a lightweight CSV memory/VRAM monitor. |

---

## Full Optimization Stack

| Area | Key Implementation | What It Delivers |
| :--- | :--- | :--- |
| **Exact FP16 Pixel-Interpolation Liveness (`OCHIN_OPT_INTERP_LIVE`)** | `crates/ochin-shader/src/io.rs`, `emit/mod.rs`, `shader_cache.rs` | Uses ROBDD-guided exact liveness over folded `v_interp_p1*` pixel inputs so dead VGPR overwrites keep hardware interpolation instead of falling back to slow `SV_Barycentrics` + `AttributeAtVertex` (`VIctory-Ultra` / `MiniVI #404`). |
| **Safe Fast-Math & Hardware Reciprocal (`OCHIN_FAST_MATH=1`)** | `crates/ochin-shader/src/emit/bitcode.rs`, `lower.rs`, `opt.rs`, `shader_cache.rs` | Emits LLVM 3.7 `nsz \| arcp` (`0x18`) on general `f32` ALU (`v_rcp_f32` lowers to 1-cycle NVIDIA `MUFU.RCP` hardware reciprocal) while strictly preserving `NaN`/`Inf` semantics (zero volumetric regressions; keyed cleanly in shader cache). |
| **Entry-Block User-Data Row Cache & Short Guest-Memory Writes** | `crates/ochin-shader/src/emit/shader.rs`, `lower.rs`, `crates/ochin-gpu/src/memory.rs` | Caches `cbufferLoadLegacy.i32` user-data rows/dwords across every shader (`VIctory-xmem #231`) and collapses guest-memory write slot selection to a single `IMax(number, 0)` instruction (`VIctory-xmem #232`). |
| **DirectStorage 16-Shard Decoded Chunk LRU Cache (`OCHIN_DSTORAGE_CACHE`)** | `crates/ochin-hle/src/modules/dstorage.rs`, `crates/ochin-gpu/src/lib.rs`, `host.rs` | 16-way sharded LRU cache (starts at 1,536 MiB on ≥24 GB RAM and grows dynamically up to 4 GiB in 256 MiB steps when ≥6 GiB commit is free; 512 MiB on <24 GB RAM) admitting `ZLIB`/`BCPACK` chunks on second access with 128-bit handle/mtime/size invalidation and pressure trimming (`VIctory-lap` / `MiniVI #403`). |
| **RT-Off `XboxBvhBuilder.dll` Zero-Overhead Stub (`OCHIN_BVH_STUB`)** | `crates/ochin-hle/src/modules/xboxbvh.rs`, `apps/ochin-nvidia/src/run.rs` | Stubs the 8 GPU BVH build/copy/rehydrate/validate exports as no-ops when RT is off (auto-disabled under `OCHIN_HW_RT=1`, `OCHIN_BVH_BUILDER=1`, or `OCHIN_RAYS=1`), keeping `ctor`/`dtor`/`PrebuildInfo` intact (`foxhound #418` / `VIctory-RTX v3.1.0` / `MiniVI #401`). |
| **Pre-Title CUDA 37-Bit Window Fence (`OCHIN_CUDA_PRELOAD`)** | `crates/ochin-gpu/src/window.rs`, `streamline.rs`, `upload.rs`, `xmem.rs` | Fences `[4 GiB, 2^37)` during `cuInit(0)` before title startup so NVIDIA CUDA/NGX's 52 GiB virtual reservations land above `2^37` without stalling `slSetD3DDevice` (`VIctory-SandBar` / `MiniVI #401`). |
| **DLSS Stable Reset, Streamline Tag-Ring Alignment & Bookkeeping** | `crates/ochin-gpu/src/streamline.rs`, `streamline/plan.rs` | Orders depth near/far planes (`planes_in_order()`), aligns Streamline's `ResourceTaggingForFrame` token with the upscaling frame ID (`VIctory-lap b7501969`), keeps DLSS temporal history across transient streaming gaps (`VIctory-RTX v4.1.4`), filters unsupported `DLSS_ULTRA_QUALITY` probes, and enables Streamline present hooking when no FG owns the swap chain (`MiniVI #402`). |
| **6–8 GB DXGI Pool Spare Cap, Tight Texture Alignment, ReBAR Windows & Settled Reserve** | `crates/ochin-gpu/src/pool.rs`, `resource.rs`, `shadow.rs`, `draw.rs`, `scripts/play-6gb.ps1` | Uses D3D12 Tight Alignment (`D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT`, `OCHIN_POOL_TIGHT`, `VIctory-xmem #459/#615`), releases excess render-target VRAM reserve down to 128 MiB once the world settles (`VIctory-lap b77ef11d`), caps city staging backlog bursts (`VIctory-xmem #626`), places up to 1 GiB of CPU-mapped windows directly in VRAM via ReBAR (`OCHIN_WINDOWS_BAR_MB=1024`, `OCHIN_WINDOWS_BAR_PERCENT=88`), caps idle 64 MiB spare blocks (`MiniVI #400`), with 16 MiB PC-side blocks (`OCHIN_POOL_TRIM=1`) and best-fit compaction (`OCHIN_TEX_COMPACT=1`). |
| **Title Range Allocator TOCTOU Race & Sentinel Fix** | `crates/ochin-loader/src/range_allocator.rs`, `apps/ochin-nvidia/src/run.rs` | Wraps title range-allocator `slot_ensure` under its recursive lock and fixes the `0xffff` sentinel comparison (`je → jbe`), eliminating multi-thread resize races that caused long-session hangs and `0xc0000005` crashes (`VIctory-xmem #466`). |
| **Tiled Ambient Compute, Per-Frame Gather Reuse & Cell Smoothing** | `crates/ochin-gpu/src/ambient.rs`, `pipeline.rs`, `draw.rs` | `groupshared` tiled gather (64× fewer global reads), `>900 m` sky early-exit, per-frame `GATHERED_FRAME` `Role::Miss` gather reuse (~5 ms GPU saved, `VIctory-RTX v3.1.0` / `MiniVI #409`), temporal cell smoothing (`OCHIN_AMBIENT_CELL_FOLLOW=0.15`, `SandBar f1e2d772`) to eliminate 1 Hz RT-off lighting pulses, world-space `CS_ShadeAlpha_` air-probe capping (`OCHIN_AMBIENT_AIR_PROBES=4`, `ScarlettPort #843`), one-bounce `OCHIN_AMBIENT_ONCE=1`, and chromatic probe-garbage scrub. |
| **Hybrid P-Core/E-Core Placement, Adaptive Heavy-Frame CPU Scheduling & Leak Fix** | `crates/ochin-gpu/src/cores.rs`, `host.rs`, `queue.rs`, `draw.rs`, `list/thin.rs`, `queue/behind.rs`, `crates/ochin-hle/src/modules/kernel.rs` | Reads title `SetThreadGroupAffinity` masks and CPU topology (`SandBar cc0f7969`), adaptively scales `OCHIN_JOIN_PARTS=auto` (`VIctory-lap 0e2a6dd9`), dynamically elevates the process to `ABOVE_NORMAL_PRIORITY_CLASS`, suppresses Windows scheduler wake-boost (`SetProcessPriorityBoost`), widens title threads to their full L3 cache group (`OCHIN_TITLE_PINS`, `VIctory-lap 965e3271`), and keeps critical serial threads above normal while leveling parallel workers in heavy ≥4,500-draw scenes (`OCHIN_PROCESS_ABOVE`, `OCHIN_WAKE_BOOST`, `OCHIN_HEAVY_PRIO`, `VIctory-lap 3744d83b..97f9058b`), fixes 10–16 s away-texture recheck delays (`VIctory-xmem #496`) and 3–4 frame RT shadow flicker (`OCHIN_IN_PLACE_ALONE=shadow`, `VIctory-xmem #445`), plus immediate thin backing-list reclamation (`MiniVI #371`). |
| **Native `x86-64-v3` (AVX2/FMA/BMI2) Codegen, AES-NI/VAES Texture Digest & Lock-Free Lookups** | `.cargo/config.toml`, `crates/ochin-gpu/src/texture.rs`, `listcpu.rs`, `descriptor/host.rs`, `shadow.rs`, `frame.rs` | Compiles with `-C target-cpu=x86-64-v3` (`VIctory-RTX v3.1.0`), hardware AES-NI/VAES-512 single-pass texture digest & zero check (`VIctory-xmem #507`), adaptive steady-frame pacing (`OCHIN_STEADY`, `VIctory-lap c22c6e67`), `±65504.0` highlight-safe NaN scrubbing (`VIctory-RTX v4.1.1`), AVX2 32-byte descriptor diffing, 16-shard lock-free `ReadMostly<T>` lookups (`MiniVI #331`), `OCHIN_SHAPE_CACHE=1`, `OCHIN_KEPT_APART=1`, `OCHIN_COPY_FILTER`, `OCHIN_SUBMIT_SPLIT=2`, and `OCHIN_PRESENT_RELEASE=2`. |
| **Audio Worker Offload (APU Opus & DSP Convolution)** | `crates/ochin-hle/src/modules/apu.rs`, `dsp.rs` | Offloads APU Opus decoding (`ochin-apu-*`) and DSP convolution (`ochin-dsp-*`) to per-stream sharded worker pools (`OCHIN_AUDIO_OFFLOAD`, `OCHIN_APU_ASYNC`, `OCHIN_DSP_ASYNC`) with FIFO-prefix signaling and overlap detection (`MiniVI #424`). |
| **Tree-Culling Thin-List Ordering (`OCHIN_THIN_ORDER`)** | `crates/ochin-gpu/src/list/thin.rs`, `pipeline.rs` | Orders thin-list translation around tree-culling dispatches (waiting on older streams before culling and holding subsequent lists until culling completes) to eliminate single-frame disappearing tree-row and scene flicker without global stalls (`ReVIctory #42`). |
| **WC Stride Shadow, Scoped Copy Barriers, Resting Filter & 512 Late-List Cap** | `crates/ochin-gpu/src/descriptor/host.rs`, `host/place.rs`, `watch.rs`, `host.rs` | Skips redundant write-combining `write_volatile` stride flushes via RAM shadow, scopes enhanced copy barriers away from `RENDER_TARGET`/`DEPTH_STENCIL` pipelines, adds a lock-free `RESTING` bitset filter in `watch.rs`, and raises the late-wait list cap to 512 (`ReVIctory 1ee967b` / `MiniVI #425`). |
| **Bounded Placed-View Shapes, Idle Eviction & Cross-Page Descriptor Sync** | `crates/ochin-gpu/src/descriptor.rs`, `watch.rs` | Caps inline placed-view shapes (`PLACED_SHAPE_CAP = 262,144`) with sliced idle-view eviction (`OCHIN_VIEW_EVICT`, `MiniVI #422`) and mirrors whole descriptor records across watch-page boundaries (`MiniVI #423`). |
| **Batch-Culling Store Floor Guard (`OCHIN_CULL_FLOOR_MB=16`)** | `crates/ochin-shader/src/emit/mod.rs`, `lower.rs`, `crates/ochin-gpu/src/shader_cache.rs` | Guards raw UAV stores/atomics in the 4 batch-culling shaders below 16 MiB so stray interlocked adds cannot corrupt descriptor/allocator nodes during driving (`SandBar 09909814` / `VIctory-RTX v4.1.4`). |
| **City CPU Offload (`OCHIN_GPU_DETILE=1`, `OCHIN_THIN_SPLIT=1`, Background `VramSampler`, Lock-Free `HostList` & Per-Thread RTV/DSV Cache)** | `crates/ochin-gpu/src/gpudetile.rs`, `list/thin.rs`, `host.rs`, `host/panel.rs`, `copystat.rs`, `resource.rs`, `scripts/play-6gb.ps1` | Moves texture detiling onto the GPU (`OCHIN_GPU_DETILE=1`), splits eligible large closed graphics command lists across parallel translating workers (`OCHIN_THIN_SPLIT=1`, `VIctory-xmem #599`), offloads telemetry/HUD `QueryVideoMemoryInfo` calls to a 100 ms background thread (`VramSampler`, `VIctory-xmem #625`), deduplicates `HostList::keep` / `used_pipeline` via lock-free atomic filters (`larp #1731`), and caches RTV/DSV CPU descriptors per recording thread (`TargetViews` / `ViewSlotCache`, `larp #1459`). |
| **Engine-Level Detail Switches & Intel `clzero` Fast Patch** | `crates/ochin-loader/src/detail.rs`, `apps/ochin-nvidia/src/run.rs`, `crates/ochin-gpu/src/draw.rs`, `resource.rs`, `shadow.rs`, `scripts/play-6gb.ps1` | Opt-in engine detail switches (`OCHIN_SHADOW_CASCADES`, `OCHIN_LOW_SHADOWS`, `OCHIN_LOW_VOLUMETRIC`, `OCHIN_TREE_TESS`, `OCHIN_WORLD_DIST_SCALE`, `OCHIN_SMALL_CULL`, `OCHIN_LOD_SCALE`, `OCHIN_VEHICLE_LOD_BIAS` via `ReVIctory #234`, wired into `-CityBoost`), automatic Intel `clzero → rep stosb` state-reset patch eliminating ~99% of illegal-instruction VEH traps on Intel CPUs (`larp #2230`), buffer SRV/UAV texture-prep bypass (`VIctory-xmem #717`), and direct initial shadow fills (`VIctory-xmem #715`). |
| **Audio Zero-Heap & MXCSR FTZ/DAZ** | `crates/ochin-hle/src/modules/apu.rs`, `audio.rs`, `dsp.rs`, `kernel.rs`, `crates/ochin-loader/src/windows.rs` | Reuses deactivated APU Opus/PCM streams (`Shared::spare`) and pre-allocated XMA `VoiceBuffers` on the audio deadline, and sets x86_64 MXCSR `FTZ | DAZ` (`0x8040`, opt-out via `OCHIN_DENORMALS=keep`) on title threads and audio workers (`larp #1143`) so fading reverb/filter tails never decay into slow denormal floats over long sessions. |
| **SSR 4×4 Reciprocal Fix & Sampler-in-View-Heap Guard** | `crates/ochin-shader/src/emit/lower.rs`, `crates/ochin-gpu/src/descriptor/host.rs` | Rounds `v_rcp_f32` to nearest when feeding a quantizer (`rcp_quantized`/`rcp_rounded`, `larp #3251`) to fix 4×4 square SSR reflections without penalizing other reciprocals, and turns stale sampler records in CBV/SRV/UAV view heaps into null views (`sampler_in_views`, `larp #3196`). |
| **DXIL Bounded Folding & Fast BCPack Decoder** | `crates/ochin-shader/src/emit/bitcode/opt.rs`, `crates/ochin-formats/src/bcpack_fast.rs`, `crates/ochin-hle/src/modules/dstorage.rs`, `scripts/play-6gb.ps1` | Eliminates redundant `FMax(x, 0.0)` before `FpToUi`, folds magnitude-bounded float `Cmp`/`FMax`/`FMin` checks and `Saturate(FMax(x, x))` (`ReVIctory #317`), and adds the opt-in fast BCPack texture decoder (`OCHIN_BCPACK_FAST=1`, `VIctory-SandBar #67`, enabled in `play-6gb.ps1`) for faster DirectStorage streaming. |
| **Lock-Free Fence Fast Path, VRAM Drain Guarantee & 6 GB City Tuning** | `crates/ochin-gpu/src/fence.rs`, `crates/ochin-gpu/src/resource.rs`, `scripts/play-6gb.ps1` | Adds a lock-free `Acquire` fast path and unlocked Win32 `SetEvent` signaling in `fence.rs` (`larp #1969`), expands emergency VRAM drain sweeps in `let_go_idle` (`ReVIctory 843b15ec`) so 6 GB GPUs never stall on empty sweeps, and tunes `play-6gb.ps1` (`OCHIN_TITLE_AFFINITY=fast` for P-cores, 512 MiB BAR / 2200 MiB soft texture cap, `OCHIN_LOD_SCALE=0.75`, `OCHIN_DSP_CONVOLVE=0` in `-CityBoost`). |
| **NVIDIA Mesh-Shader Driver Fix, Depth-Twin Clear Skip, Input-View Dedup & FSR Pacer** | `crates/ochin-shader/src/emit/lower.rs`, `shader.rs`, `intersect.rs`, `crates/ochin-gpu/src/draw.rs`, `host.rs`, `list.rs`, `shader_cache.rs`, `streamline/fsr.rs` | Works around the NVIDIA graphics-stage stale user-data driver bug via `USER_ZERO` (`larp #2811`, fixing black/flickering objects on NVIDIA), skips dead depth-twin copies before full depth clears (`VIctory-xmem #838`), deduplicates redundant `IASetVertexBuffers`/`IASetIndexBuffer` calls (`larp #3726`), adds opt-in `OCHIN_RAY_EXTENT_MAX` (`ReVIctory #325`), and smooths FSR Frame Gen `frame_time_delta` with a mean-of-8 pacer (`ReVIctory #331`). |
| **Direct Shader-Visible CBV Fast Path & Thin-Thread CPU Tuning** | `crates/ochin-gpu/src/descriptor/host.rs`, `draw.rs`, `scripts/play-6gb.ps1` | Writes CBV + raw-twin descriptors directly into shader-visible heap slots (`constant_raw_at_fast` / `constant_at_with_base`, `ReVIctory #316`), eliminating per-slot staging `CopyDescriptorsSimple`, `GetGPUVirtualAddress()`/`GetDesc()` COM calls, and redundant `AddRef`/`Release` in thin translation threads, and passes `--set OCHIN_THIN_THREADS=6` / `OCHIN_MAP_THREADS=4` / `OCHIN_TITLE_AFFINITY=free` in `play-6gb.ps1`. |
| **Dedicated Fast Core for D3D12 Submit Thread** | `crates/ochin-gpu/src/cores.rs`, `lib.rs`, `crates/ochin-hle/src/modules/kernel.rs`, `scripts/play-6gb.ps1` | Keeps the title's threads off the last fast P-core (`submit_free_core` / `off_submit_core`, `VIctory-SandBar #60`) on 4–6 P-core hybrid CPUs (e.g. Intel i5-13450HX 6P/12T+4E) so the D3D12 submitting thread runs on a dedicated P-core without context-switch contention. |
| **Native NVIDIA Shader Heap Profile (`nv-profile`)** | `apps/ochin-nvidia/src/nvprofile.rs`, `apps/ochin-nvidia/src/main.rs` | Configures NVIDIA's driver shader heap (`0x001ABC0F`) to `1024` or `2048` MiB directly via `nvapi64.dll` DRS (`ochin-nvidia nv-profile --mb 1024`), preventing 512 MiB default shader-heap exhaustion / Device Lost crashes without needing NVIDIA Profile Inspector. |
| **Shader Compiler Passes (`OCHIN_SHADER_OPT` + `Darner #295` + `MiniVI #428/#429` + `larp #1635`)** | `crates/ochin-shader/src/emit/bitcode/opt.rs`, `opt/cfg.rs`, `lower.rs` | Native NVIDIA float ops (`OCHIN_HOST_FLOAT`), `InstCombine` (`INST_COMBINE = 1024`), `SimplifyCFG` with guard coalescing (`SIMPLIFY_CFG = 2048`), `LICM` (`OCHIN_LICM_CBUF=1`), wave-uniform `WaveReadLaneFirst` folding & `NonUniformResourceIndex` clearing (`wave_uniform`), float `Select+PHI` web promotion, intra-loop DCE, `OCHIN_LEGACY_FINITE=31`, pure `SLOT_MEMORY`/`SLOT_STRIDES` loads, and opt-in loop-safe `DOM_LOADS` (`OCHIN_SHADER_OPT=4095`). |

---

## Verified Hardware Measurements

**Test System:** Intel Core i5-13450HX (10C/16T), NVIDIA GeForce RTX 3050 6 GB Laptop GPU, 32 GB DDR5 RAM, Windows 11 x64.

| Metric | Uncalibrated 6 GB Baseline | Ochin-NVIDIA (`scripts/play-6gb.ps1`) |
| :--- | :--- | :--- |
| **City Gameplay FPS (Series S, DLSS Performance + FSR 3 FG 2X)** | 4.4 – 6.6 FPS (severe stutter) | **30+ FPS FG** with smooth paced frametimes |
| **Local VRAM Residency** | 6.8+ GB (heavy PCIe shared spill) | **~4.5 / 6.1 GiB local VRAM** (~1.6 GiB headroom) |
| **Textures Held Back for Room** | 27,368+ (gray/untextured surfaces) | **0** |
| **Host Memory Pressure Sweeps (32 GB RAM)** | Frequent 1-second pool-destroy stutters | **0** across full sessions |
| **Continuous Stability** | Frequent TDR / OOM stalls | **~3 hours continuous play**, flat `20.1 GiB` free commit, clean exit `0` |

---

## Building & Running

### 1. Build from source (Windows 11 / Rust, `x86-64-v3` AVX2)

```powershell
cargo build --release -p ochin-nvidia
```

This compiles `target\release\ochin-nvidia.exe`.

### 2. Launch with the 6 GB VRAM Preset

```powershell
.\scripts\play-6gb.ps1 -Game "C:\path\to\your\title.exe" -Console series-s
```

Optional flags: `-DlssMode quality|balanced|performance|ultraperformance` (default `performance`), `-Console series-s|series-x` (default `series-s`).

Settings, shader caches, and logs are stored in `%LOCALAPPDATA%\ochin-nvidia\` (or `OCHIN_HOME`). All runtime switches use the `OCHIN_*` prefix (saved by the in-game **F1** menu to `ochin-settings.txt`).

### 3. Documentation

- Troubleshooting & crash guide: [docs/troubleshooting.md](docs/troubleshooting.md)
- Architecture & memory notes: [docs/architecture.md](docs/architecture.md), [docs/windows-memory.md](docs/windows-memory.md)

---

## Asset Policy & Acknowledgments

- **GPL-3.0-or-later open-source code only:** No proprietary files, keys, executables, or copyrighted assets are hosted or linked in this repository.
- **Open-source ecosystem credits:** Ochin-NVIDIA builds upon the open-source Xbox-to-PC D3D12 runtime ecosystem under GPL-3.0, with architecture, VRAM reworks, shader passes, and fixes gratefully credited to **[TrustNo1/Darner](https://codefloe.com/TrustNo1/Darner)**, **[Androtim/MiniVI](https://github.com/Androtim/MiniVI)**, **[HUAXIANs/VIctory-RTX](https://github.com/HUAXIANs/VIctory-RTX)**, **[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem)**, **[ReTerryDavis/ReVIctory](https://github.com/ReTerryDavis/ReVIctory)**, **[SandBar-developer/VIctory-SandBar](https://github.com/SandBar-developer/VIctory-SandBar)**, **[ReZOnGithub/VIctory-lap](https://github.com/ReZOnGithub/VIctory-lap)**, **[readmet3xt-lab/foxhound](https://github.com/readmet3xt-lab/foxhound)**, and all contributors listed in [CREDITS.md](CREDITS.md).
