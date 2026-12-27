# ochin-nvidia optimized launcher preset for 16GB RAM + 6GB VRAM GPUs (e.g. RTX 3050 6GB Laptop)
# Incorporates full community breakthrough architecture:
# - OCHIN_WINDOWS_BAR_MB=3072 (CPU-mapped VRAM via ReBAR, keeps shared system RAM <= 4.4GB instead of 7.5GB)
# - OCHIN_CARD_STEPS=2 (Executes memory buffer steps directly on GPU, saving 25-30ms CPU stall)
# - OCHIN_RELAY=2 (Asynchronous GPU landing, eliminating CPU wait-for-card stalls)
# - OCHIN_CARD_ROOM_FOR_BUFFERS=1 & MIN_KB=64 (All title buffers in VRAM, eliminating 30ms CPU compare)
# - OCHIN_SKIP_PIPELINES (Skips 1,000 ray-tracing resolve passes via HashSet)
# - Anti-black texture controls (OCHIN_KEEP_SHOWN=1 + OCHIN_AMBIENT=0.85)
# - Native mouse camera look (PR #9)
param(
    [Parameter(Mandatory = $true)][string]$Game,
    [string]$Cache = "$env:LOCALAPPDATA\ochin-nvidia\cache-opt",
    [string]$Data = "$env:LOCALAPPDATA\ochin-nvidia\data",
    [string]$Exe = "",
    [ValidateSet("series-s", "series-x")][string]$Console = "series-s",
    [ValidateSet("quality", "balanced", "performance", "ultraperformance")][string]$DlssMode = "performance",
    [double]$FrameIntervalMs = 0.0,
    [ValidateSet("1080", "720", "540", "480")][string]$Resolution = "480",
    [string]$DisplayMode = "960x540",
    [bool]$CityBoost = $true,
    [switch]$NoSmoothMotion,
    [int]$WindowsBarMB = 3072,
    [int]$CardBuffersMb = 1024,
    [string]$Log = "$env:TEMP\ochin-nvidia-6gb.log"
)

if (-not $Exe) {
    $scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $Exe = Join-Path (Split-Path -Parent $scriptDir) "target\release\ochin-nvidia.exe"
}

foreach ($v in "OCHIN_CAPTURE", "OCHIN_CAPTURE_FRAMES", "OCHIN_DUMP_TARGETS", "OCHIN_LEVELS_ON_DEMAND") {
    Remove-Item "Env:$v" -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force $Cache, $Data | Out-Null

$env:OCHIN_CACHE_DIR = $Cache
$env:OCHIN_DATA_DIR = $Data
$env:OCHIN_DISPLAY_MODE = "$DisplayMode"
$env:OCHIN_RESOLUTION = "$DisplayMode"
$env:OCHIN_WINDOW_MAX = "$DisplayMode"
$env:OCHIN_GAMEPAD_MOUSE = "1"
if (-not $env:OCHIN_KEYS) {
    $env:OCHIN_KEYS = "25:Enter,30:Enter,35:Enter,40:Enter,45:Enter,50:Enter,55:Enter"
}

# Auto-detect System RAM and CPU threads
$logicalCores = [Environment]::ProcessorCount
$workerThreads = [Math]::Max(8, [Math]::Min(14, $logicalCores - 2))
$totalRamGb = [Math]::Round((Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize / 1MB)

# 16 GB vs 32 GB RAM optimization (VRAM protection on RTX 3050 6GB)
if ($totalRamGb -ge 24) {
    # 32 GB RAM + 6 GB VRAM: keep CPU-written windows in 15.4 GB shared RAM (WINDOWS_BAR_MB=0)
    # so 100% of the 6 GB local GDDR6 stays dedicated to render targets, active textures, and FSR 3 FG!
    if (-not $PSBoundParameters.ContainsKey('WindowsBarMB')) { $WindowsBarMB = 0 }
    if (-not $PSBoundParameters.ContainsKey('CardBuffersMb')) { $CardBuffersMb = 1024 }
    $env:OCHIN_TEXTURE_STAGE_MB = "256"
    $env:OCHIN_TEXTURE_STAGE_MS = "24"
    Remove-Item "Env:OCHIN_TEXTURE_KEEP", "Env:OCHIN_TEXTURE_BUDGET_MB", "Env:OCHIN_TEXTURE_SWEEP" -ErrorAction SilentlyContinue
    $env:OCHIN_TEXTURE_SOFT_MB = "1600"
    $env:OCHIN_SPARE_SCALE = "1"
    $env:OCHIN_SPARE_BLOCKS = "1"
    $env:OCHIN_CARD_ROOM_FOR_TARGETS_MB = "512"
    $env:OCHIN_TEXTURE_ROOM_PERCENT = "85"
    $env:OCHIN_PASSES_HOT = "1"
    $env:OCHIN_TEXSPK_PASS_MS = "8"
    $env:OCHIN_SLOT_EVICT = "0"
    $env:OCHIN_ALLOCATOR_TRIM = "0"
    $env:OCHIN_BUDGET_PACK = "0"
} else {
    # 16 GB RAM Mode: offload windows to ReBAR to avoid 7.2 GB shared RAM cap
    if (-not $PSBoundParameters.ContainsKey('WindowsBarMB')) { $WindowsBarMB = 3072 }
    if (-not $PSBoundParameters.ContainsKey('CardBuffersMb')) { $CardBuffersMb = 896 }
    $env:OCHIN_TEXTURE_STAGE_MB = "256"
    $env:OCHIN_TEXTURE_STAGE_MS = "24"
    Remove-Item "Env:OCHIN_TEXTURE_KEEP", "Env:OCHIN_TEXTURE_BUDGET_MB", "Env:OCHIN_TEXTURE_SWEEP" -ErrorAction SilentlyContinue
    $env:OCHIN_TEXTURE_SOFT_MB = "1600"
    $env:OCHIN_SPARE_SCALE = "1"
    $env:OCHIN_SPARE_BLOCKS = "2"
    $env:OCHIN_CARD_ROOM_FOR_TARGETS_MB = "450"
    $env:OCHIN_TEXTURE_ROOM_PERCENT = "80"
}

$env:OCHIN_WINDOWS_BAR_MB = "$WindowsBarMB"
$env:OCHIN_SCRATCH_BAR = "1"

# GPU-side steps and asynchronous landing (eliminates 25-30ms submitting thread stalls)
$env:OCHIN_CARD_STEPS = "2"
$env:OCHIN_RELAY = "2"
$env:OCHIN_RELAY_COPY = "1"
$env:OCHIN_WIDE_BACK = "1"
$env:OCHIN_CARD_REHASH_RUNS = "1"
$env:OCHIN_JOIN_COPIES = "1"
$env:OCHIN_LAND = "1"
$env:OCHIN_LAND_THREADS = "$workerThreads"
$env:OCHIN_LAND_SKIP = "1"
$env:OCHIN_LAND_BESIDE = "1"
$env:OCHIN_LAND_TAKEN = "1"
$env:OCHIN_INDIRECT_WINDOW = "1"
$env:OCHIN_INDIRECT_BATCH = "2"
$env:OCHIN_MAP_THREADS = "$workerThreads"
# Leave OCHIN_TITLE_PRIORITIES unset so kernel.rs lifts IDLE (-15) streaming pager threads to BELOW_NORMAL (-1)
$env:OCHIN_HELPER_PRIORITY = "1"
$env:OCHIN_THREAD_TICKET = "1"
$env:OCHIN_RAW_VIEW_CLAMP = "1"
$env:OCHIN_CARD_AWAKE = "1"
$env:OCHIN_SHOW_AFTER = "1"
$env:OCHIN_THIN = "1"
$env:OCHIN_THIN_THREADS = "$workerThreads"
$env:OCHIN_THIN_GATE = "0"
$env:OCHIN_JOIN_PARTS = "8"
$env:OCHIN_POOL_SMALL = "1"
$env:OCHIN_REFRESH_FRONT = "1"
$env:OCHIN_UPLOAD_AHEAD = "1"
$env:OCHIN_TEXTURE_NO_WAIT = "1"
$env:OCHIN_WAIT_RESIDENT = "0"
$env:OCHIN_PRELUDE_POOL = "1"
$env:OCHIN_PLACED_ORDER = "1"
$env:OCHIN_PLACED_READS = "1"
$env:OCHIN_HEAD_MAP_WAIT = "1"

# Card buffers in VRAM (forces all buffers into card memory for hardware compare)
$env:OCHIN_CARD_ROOM_FOR_BUFFERS = "1"
$env:OCHIN_CARD_BUFFERS_MIN_KB = "64"
$env:OCHIN_CARD_BUFFERS_MIN_MB = "1"
$env:OCHIN_CARD_BUFFERS_MB = "$CardBuffersMb"
$env:OCHIN_INDIRECT_REST = "0"

# VRAM headroom management and high-throughput streaming for 6GB GPUs
$env:OCHIN_TEXTURE_ROOM_PERCENT = "90"
$env:OCHIN_BAKE_ROOM_PERCENT = "80"
$env:OCHIN_BAKE_SOURCES = "1"
$env:OCHIN_BAKE_EXACT = "1"

# Texture streaming throughput and quick recovery (eliminates wax doll / delayed skin textures)
$env:OCHIN_TEXTURE_STAGE_MS = "600"
$env:OCHIN_EARLY_TEXTURES_MS = "64"
$env:OCHIN_RELOOK_MS = "1000"
$env:OCHIN_TEXTURE_FILL = "1"
$env:OCHIN_TEXTURE_CATCHUP = "1"
$env:OCHIN_TEXTURE_HOT = "1"

# Picture fixes, lighting and anti-black-texture controls
$env:OCHIN_KEEP_SHOWN = "1"
$env:OCHIN_AMBIENT = "0.85"
$env:OCHIN_AMBIENT_SPECULAR = "0.5,0.0"
$env:OCHIN_AMBIENT_AIR = "1.5"
$env:OCHIN_AMBIENT_MOST = "2"
$env:OCHIN_WATER_LIGHT = "1"
$env:OCHIN_WATER_TILE_SLOTS = "1"
$env:OCHIN_NAN_SCRUB = "1"
$env:OCHIN_PIPELINE_WAIT_MS = "10000"
$env:OCHIN_PIPELINE_WAIT_ONCE = "1"
$env:OCHIN_FULL_CARD_PASS = "1"
$env:OCHIN_REUPLOAD_WHEN_FULL = "1"
$env:OCHIN_DYNAMIC_SLOTS = "524288"

# Ray tracing completely disabled (BVH builder off, BVH ray walks abort at root, resolve passes dropped)
$env:OCHIN_BVH_BUILDER = "0"
$env:OCHIN_BVH_MISS = "1"
if (-not $env:OCHIN_VRS) {
    $env:OCHIN_VRS = "off"
}

# Frame pacing and internal engine limiter bypass (0 = uncap engine, or explicit ms interval e.g. 16.667 for 60fps)
if ($PSBoundParameters.ContainsKey('FrameIntervalMs')) {
    $env:OCHIN_FRAME_INTERVAL_MS = $FrameIntervalMs.ToString([Globalization.CultureInfo]::InvariantCulture)
} else {
    $env:OCHIN_FRAME_INTERVAL_MS = "0"
}

# Upscaler and console preset
# Use title's own temporal upscaler (OWN_UPSCALER=1) to eliminate FSR's 200ms compute pass overhead on RTX 3050
$outHeight = if ($Console -eq "series-x") { 2160 } else { 1080 }
if ($Resolution) {
    $scaleVal = [int]$Resolution / $outHeight
    $env:OCHIN_RENDER_SCALE = $scaleVal.ToString('0.####', [Globalization.CultureInfo]::InvariantCulture)
} else {
    $env:OCHIN_RENDER_SCALE = "0.5"
}
$env:OCHIN_OWN_UPSCALER = "1"
$env:OCHIN_SUBMIT_FRAMES = "2"
$env:OCHIN_COMPOSE = "1"
$env:OCHIN_NO_WATCHDOG = "1"

# Optional custom shader skip list (opt-in only; OCHIN_BVH_BUILDER=0 + OCHIN_BVH_MISS=1 already skips RT passes cleanly without blackening lighting/post-process)
Remove-Item "Env:OCHIN_SKIP_PIPELINES_FILE", "Env:OCHIN_SKIP_PIPELINES", "Env:OCHIN_DENY_PIPELINES_FILE" -ErrorAction SilentlyContinue

# Streamline (DLSS) and FidelityFX (FSR 3 Frame Generation) SDK folders
$streamlineDir = Join-Path (Split-Path $Exe) "Streamline\bin\x64"
if (-not (Test-Path $streamlineDir)) {
    $streamlineDir = "$env:LOCALAPPDATA\ochin-nvidia\nvidia-sdk\Streamline\bin\x64"
}
if (Test-Path $streamlineDir) {
    $env:OCHIN_STREAMLINE_DIR = $streamlineDir
}

$fidelityfxDir = Join-Path (Split-Path $Exe) "fidelityfx"
if (-not (Test-Path $fidelityfxDir)) {
    $fidelityfxDir = "$env:LOCALAPPDATA\ochin-nvidia\amd-fidelityfx"
}
if (Test-Path $fidelityfxDir) {
    $env:OCHIN_FIDELITYFX_DIR = $fidelityfxDir
}

# Persist player-owned 6GB VRAM visual & menu settings to ochin-settings.txt
# (Engine switches are passed via `--set` below so play.rs v2 settings sanitizer preserves everything cleanly)
$settingsDir = "$env:LOCALAPPDATA\ochin-nvidia"
if (-not (Test-Path $settingsDir)) {
    New-Item -ItemType Directory -Force -Path $settingsDir | Out-Null
}
$sResMap = @{ "quality" = "720"; "balanced" = "626"; "performance" = "540"; "ultraperformance" = "360" }
$seriesSRes = $sResMap[$DlssMode]

$settingsFile = Join-Path $settingsDir "ochin-settings.txt"
$sharpenVal = if ($CityBoost) { "0.60" } else { "0.55" }
$ambientAirVal = if ($CityBoost) { "0" } else { "1.0" }
$waterLightVal = if ($CityBoost) { "0" } else { "1" }
$airProbesVal = if ($CityBoost) { "0" } else { "4" }
$ambientOnceVal = if ($CityBoost) { "0" } else { "1" }
$chromaScrubVal = if ($CityBoost) { "0" } else { "1" }
# Keep DLSS Performance (540p->1080p on Series S) as default even in -CityBoost:
# Ultra Performance (360p internal) causes flashing black rectangles on post-FX passes.

$settingsContent = @"
OCHIN_SHARPEN=$sharpenVal
OCHIN_SHARPENER=cas
OCHIN_AMBIENT=0.85
OCHIN_AMBIENT_SPECULAR=0
OCHIN_AMBIENT_AIR=$ambientAirVal
OCHIN_WATER_LIGHT=$waterLightVal
OCHIN_MFG_UNLOCKER=0
OCHIN_MENU_CONSOLE=$Console
OCHIN_MENU_RES=1080to1440
OCHIN_MENU_S_RES=$seriesSRes
OCHIN_MENU_DLSS=$DlssMode
OCHIN_MENU_FRAMEGEN=2
OCHIN_MENU_FG_TYPE=fsr
OCHIN_MENU_FPS=1000
OCHIN_MENU_SETTINGS_VERSION=2
OCHIN_MNK=1
OCHIN_NATIVE_MOUSE=1
"@
[System.IO.File]::WriteAllText($settingsFile, $settingsContent)

$env:OCHIN_LOG = "info"
$Exe = (Resolve-Path $Exe).Path
$Game = (Resolve-Path $Game).Path

# Auto-maintain and run native ochin-nvidia.exe
$targetExe = $Exe

Write-Host "Iniciando ochin-nvidia ($Console preset, CityBoost: $CityBoost, DLSS: $DlssMode, Sharpen: $sharpenVal CAS, Executable: $(Split-Path -Leaf $targetExe))..."
Push-Location (Split-Path $targetExe)
try {
    # Check if executable supports play subcommand (with native FSR 3 Frame Generation + DLSS)
    $hasPlay = & "$targetExe" --help 2>&1 | Select-String "play\s+Play:" -Quiet
    if ($hasPlay) {
        $playArgs = @(
            "play",
            "--res", "1080to1440",
            "--dlss", $DlssMode,
            "--framegen", "2",
            "--fg-type", "fsr",
            "--fps", "1000",
            "--set", "OCHIN_PRESENT_RELEASE=2",
            "--set", "OCHIN_FFX_RENDER_ALIGN=8",
            "--set", "OCHIN_SUBMIT_SPLIT=2",
            "--set", "OCHIN_PACK_SMALL=1",
            "--set", "OCHIN_INDIRECT_BATCH=3",
            "--set", "OCHIN_NARROW_BARRIERS=1",
            "--set", "OCHIN_THIN_COALESCE=1",
            "--set", "OCHIN_THIN_SPLIT=1",
            "--set", "OCHIN_THIN_THREADS=6",
            "--set", "OCHIN_MAP_THREADS=4",
            "--set", "OCHIN_GPU_DETILE=1",
            "--set", "OCHIN_BCPACK_FAST=1",
            "--set", "OCHIN_SEND_ONEPASS=1",
            "--set", "OCHIN_UPLOAD_QUEUE=4",
            "--set", "OCHIN_ASK_FAST=1",
            "--set", "OCHIN_LAZY_BACK=1",
            "--set", "OCHIN_FG_PACE=20",
            "--set", "OCHIN_FRAME_WAITABLE_TIMER=1",
            "--set", "OCHIN_QUEUE_COALESCE=1",
            "--set", "OCHIN_DSTORAGE_BARRIER_PRIO=1",
            "--set", "OCHIN_DSTORAGE_ZLIB_RECLAIM=1",
            "--set", "OCHIN_MNK=1",
            "--set", "OCHIN_NATIVE_MOUSE=1",
            "--set", "OCHIN_PROCESS_MEMORY=0",
            "--set", "OCHIN_AMBIENT_AIR=$ambientAirVal",
            "--set", "OCHIN_AMBIENT_AIR_PROBES=$airProbesVal",
            "--set", "OCHIN_AMBIENT_ONCE=$ambientOnceVal",
            "--set", "OCHIN_AMBIENT_CHROMA_SCRUB=$chromaScrubVal",
            "--set", "OCHIN_WATER_LIGHT=$waterLightVal",
            "--set", "OCHIN_SHAPE_CACHE=1",
            "--set", "OCHIN_POOL_TRIM=1",
            "--set", "OCHIN_POOL_SMALL=1",
            "--set", "OCHIN_TEX_COMPACT=1",
            "--set", "OCHIN_STEADY=0",
            "--set", "OCHIN_TITLE_AFFINITY=fast",
            "--set", "OCHIN_TITLE_SLOW_SPREAD=1",
            "--set", "OCHIN_WINDOWS_BAR_MB=512",
            "--set", "OCHIN_WINDOWS_BAR_PERCENT=85",
            "--set", "OCHIN_TEXTURE_SOFT_MB=3200",
            "--set", "OCHIN_TEX_PARK_LESS_MB=2600",
            "--set", "OCHIN_TEXTURE_ROOM_PERCENT=90",
            "--set", "OCHIN_FAST_MATH=1",
            # Fixed DirectStorage decoded cache: no dynamic growth to 4 GiB on 6 GB cards
            # (city run lost ~30 GB of commit and the driver failed a list close with E_OUTOFMEMORY).
            "--set", "OCHIN_DSTORAGE_CACHE_MB=1024"
        )
        if ($totalRamGb -ge 24) {
            # Avoid throttling shader/pipeline compiles on Windows standby physical cache
            # while keeping OCHIN_COMMIT_FLOOR_MB=4096 active as the OOM safeguard.
            $playArgs += @("--set", "OCHIN_MEMORY_FLOOR_MB=0")
        }
        if ($CityBoost) {
            # Engine-level draw-call & shadow-cascade reduction (ReVIctory #234) + CPU reverb bypass
            # (OCHIN_LOW_VOLUMETRIC omitted to avoid blocky smoke/fog artifacts)
            $playArgs += @(
                "--set", "OCHIN_SHADOW_CASCADES=2",
                "--set", "OCHIN_LOW_SHADOWS=1024",
                "--set", "OCHIN_TREE_TESS=0",
                "--set", "OCHIN_WORLD_DIST_SCALE=0.45",
                "--set", "OCHIN_SMALL_CULL=2.5",
                "--set", "OCHIN_LOD_SCALE=0.55",
                "--set", "OCHIN_DSP_CONVOLVE=0"
            )
        }
        if ($env:OCHIN_VRS) {
            $playArgs += @("--set", "OCHIN_VRS=$($env:OCHIN_VRS)")
        }
        if ($Console -eq "series-s") {
            $playArgs += "--series-s"
        }
        $playArgs += $Game
        & "$targetExe" @playArgs
    } else {
        cmd.exe /c "`"$targetExe`" run `"$Game`" --console $Console --execute > `"$Log`" 2>&1"
    }
} finally {
    Pop-Location
}
Write-Host "Finalizado com código $LASTEXITCODE; log: $Log"
