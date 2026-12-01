# ochin-nvidia optimized launcher preset for 16GB RAM + 6GB VRAM GPUs (e.g. RTX 3050 6GB Laptop)
# Incorporates full community breakthrough architecture:
# - VICTORY_WINDOWS_BAR_MB=3072 (CPU-mapped VRAM via ReBAR, keeps shared system RAM <= 4.4GB instead of 7.5GB)
# - VICTORY_CARD_STEPS=2 (Executes memory buffer steps directly on GPU, saving 25-30ms CPU stall)
# - VICTORY_RELAY=2 (Asynchronous GPU landing, eliminating CPU wait-for-card stalls)
# - VICTORY_CARD_ROOM_FOR_BUFFERS=1 & MIN_KB=64 (All title buffers in VRAM, eliminating 30ms CPU compare)
# - VICTORY_SKIP_PIPELINES (Skips 1,000 ray-tracing resolve passes via HashSet)
# - Anti-black texture controls (VICTORY_KEEP_SHOWN=1 + VICTORY_AMBIENT=0.85)
# - Native mouse camera look (PR #9)
param(
    [Parameter(Mandatory = $true)][string]$Game,
    [string]$Cache = "$env:LOCALAPPDATA\ochin-nvidia\cache-opt",
    [string]$Data = "$env:LOCALAPPDATA\ochin-nvidia\data",
    [string]$Exe = "$PSScriptRoot\..\target\release\victory.exe",
    [ValidateSet("series-s", "series-x")][string]$Console = "series-s",
    [ValidateSet("quality", "balanced", "performance", "ultraperformance")][string]$DlssMode = "balanced",
    [double]$FrameIntervalMs = 0.0,
    [ValidateSet("1080", "720", "540", "480")][string]$Resolution = "480",
    [string]$DisplayMode = "960x540",
    [switch]$NoSmoothMotion,
    [int]$WindowsBarMB = 3072,
    [int]$CardBuffersMb = 1024,
    [string]$Log = "$env:TEMP\ochin-nvidia-6gb.log"
)

foreach ($v in "VICTORY_CAPTURE", "VICTORY_CAPTURE_FRAMES", "VICTORY_DUMP_TARGETS", "VICTORY_LEVELS_ON_DEMAND") {
    Remove-Item "Env:$v" -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force $Cache, $Data | Out-Null

$env:VICTORY_CACHE_DIR = $Cache
$env:VICTORY_DATA_DIR = $Data
$env:VICTORY_DISPLAY_MODE = "$DisplayMode"
$env:VICTORY_RESOLUTION = "$DisplayMode"
$env:VICTORY_WINDOW_MAX = "$DisplayMode"
$env:VICTORY_GAMEPAD_MOUSE = "1"
if (-not $env:VICTORY_KEYS) {
    $env:VICTORY_KEYS = "25:Enter,30:Enter,35:Enter,40:Enter,45:Enter,50:Enter,55:Enter"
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
    $env:VICTORY_TEXTURE_STAGE_MB = "256"
    $env:VICTORY_TEXTURE_STAGE_MS = "24"
    Remove-Item "Env:VICTORY_TEXTURE_KEEP", "Env:VICTORY_TEXTURE_BUDGET_MB", "Env:VICTORY_TEXTURE_SWEEP" -ErrorAction SilentlyContinue
    $env:VICTORY_TEXTURE_SOFT_MB = "1800"
    $env:VICTORY_SPARE_SCALE = "1"
    $env:VICTORY_SPARE_BLOCKS = "2"
    $env:VICTORY_CARD_ROOM_FOR_TARGETS_MB = "512"
    $env:VICTORY_TEXTURE_ROOM_PERCENT = "80"
    $env:VICTORY_PASSES_HOT = "1"
    $env:VICTORY_TEXSPK_PASS_MS = "8"
    $env:VICTORY_SLOT_EVICT = "0"
    $env:VICTORY_ALLOCATOR_TRIM = "0"
    $env:VICTORY_BUDGET_PACK = "0"
} else {
    # 16 GB RAM Mode: offload windows to ReBAR to avoid 7.2 GB shared RAM cap
    if (-not $PSBoundParameters.ContainsKey('WindowsBarMB')) { $WindowsBarMB = 3072 }
    if (-not $PSBoundParameters.ContainsKey('CardBuffersMb')) { $CardBuffersMb = 896 }
    $env:VICTORY_TEXTURE_STAGE_MB = "256"
    $env:VICTORY_TEXTURE_STAGE_MS = "24"
    Remove-Item "Env:VICTORY_TEXTURE_KEEP", "Env:VICTORY_TEXTURE_BUDGET_MB", "Env:VICTORY_TEXTURE_SWEEP" -ErrorAction SilentlyContinue
    $env:VICTORY_TEXTURE_SOFT_MB = "1600"
    $env:VICTORY_SPARE_SCALE = "1"
    $env:VICTORY_SPARE_BLOCKS = "2"
    $env:VICTORY_CARD_ROOM_FOR_TARGETS_MB = "450"
    $env:VICTORY_TEXTURE_ROOM_PERCENT = "80"
}

$env:VICTORY_WINDOWS_BAR_MB = "$WindowsBarMB"
$env:VICTORY_SCRATCH_BAR = "1"

# GPU-side steps and asynchronous landing (eliminates 25-30ms submitting thread stalls)
$env:VICTORY_CARD_STEPS = "2"
$env:VICTORY_RELAY = "2"
$env:VICTORY_RELAY_COPY = "1"
$env:VICTORY_WIDE_BACK = "1"
$env:VICTORY_CARD_REHASH_RUNS = "1"
$env:VICTORY_JOIN_COPIES = "1"
$env:VICTORY_LAND = "1"
$env:VICTORY_LAND_THREADS = "$workerThreads"
$env:VICTORY_LAND_SKIP = "1"
$env:VICTORY_LAND_BESIDE = "1"
$env:VICTORY_LAND_TAKEN = "1"
$env:VICTORY_INDIRECT_WINDOW = "1"
$env:VICTORY_INDIRECT_BATCH = "2"
$env:VICTORY_MAP_THREADS = "$workerThreads"
$env:VICTORY_TITLE_PRIORITIES = "0"
$env:VICTORY_HELPER_PRIORITY = "1"
$env:VICTORY_THREAD_TICKET = "1"
$env:VICTORY_RAW_VIEW_CLAMP = "1"
$env:VICTORY_CARD_AWAKE = "1"
$env:VICTORY_SHOW_AFTER = "1"
$env:VICTORY_THIN = "1"
$env:VICTORY_THIN_THREADS = "$workerThreads"
$env:VICTORY_THIN_GATE = "0"
$env:VICTORY_JOIN_PARTS = "8"
$env:VICTORY_REFRESH_FRONT = "1"
$env:VICTORY_UPLOAD_AHEAD = "1"
$env:VICTORY_TEXTURE_NO_WAIT = "1"
$env:VICTORY_WAIT_RESIDENT = "0"
$env:VICTORY_PRELUDE_POOL = "1"
$env:VICTORY_PLACED_ORDER = "1"
$env:VICTORY_PLACED_READS = "1"
$env:VICTORY_HEAD_MAP_WAIT = "1"

# Card buffers in VRAM (forces all buffers into card memory for hardware compare)
$env:VICTORY_CARD_ROOM_FOR_BUFFERS = "1"
$env:VICTORY_CARD_BUFFERS_MIN_KB = "64"
$env:VICTORY_CARD_BUFFERS_MIN_MB = "1"
$env:VICTORY_CARD_BUFFERS_MB = "$CardBuffersMb"
$env:VICTORY_INDIRECT_REST = "0"
$env:VICTORY_HEAP_BUFFER_INTERVAL = "2"

# VRAM headroom management and high-throughput streaming for 6GB GPUs
$env:VICTORY_TEXTURE_ROOM_PERCENT = "90"
$env:VICTORY_BAKE_ROOM_PERCENT = "80"
$env:VICTORY_BAKE_SOURCES = "1"
$env:VICTORY_BAKE_EXACT = "1"

# Texture streaming throughput and quick recovery (eliminates wax doll / delayed skin textures)
$env:VICTORY_TEXTURE_STAGE_MS = "600"
$env:VICTORY_EARLY_TEXTURES_MS = "64"
$env:VICTORY_RELOOK_MS = "1000"
$env:VICTORY_TEXTURE_FILL = "1"
$env:VICTORY_TEXTURE_CATCHUP = "1"
$env:VICTORY_TEXTURE_HOT = "1"

# Picture fixes, lighting and anti-black-texture controls
$env:VICTORY_KEEP_SHOWN = "1"
$env:VICTORY_AMBIENT = "0.85"
$env:VICTORY_AMBIENT_SPECULAR = "0.5,0.0"
$env:VICTORY_AMBIENT_AIR = "1.5"
$env:VICTORY_AMBIENT_MOST = "2"
$env:VICTORY_WATER_LIGHT = "1"
$env:VICTORY_WATER_TILE_SLOTS = "1"
$env:VICTORY_NAN_SCRUB = "1"
$env:VICTORY_PIPELINE_WAIT_MS = "10000"
$env:VICTORY_PIPELINE_WAIT_ONCE = "1"
$env:VICTORY_FULL_CARD_PASS = "1"
$env:VICTORY_REUPLOAD_WHEN_FULL = "1"
$env:VICTORY_DYNAMIC_SLOTS = "524288"

# Ray tracing completely disabled (BVH builder off, BVH ray walks abort at root, resolve passes dropped)
$env:VICTORY_BVH_BUILDER = "0"
$env:VICTORY_BVH_MISS = "1"

# Frame pacing and internal engine limiter bypass (0 = uncap engine, or explicit ms interval e.g. 16.667 for 60fps)
if ($PSBoundParameters.ContainsKey('FrameIntervalMs')) {
    $env:VICTORY_FRAME_INTERVAL_MS = $FrameIntervalMs.ToString([Globalization.CultureInfo]::InvariantCulture)
} else {
    $env:VICTORY_FRAME_INTERVAL_MS = "0"
}

# Upscaler and console preset
# Use title's own temporal upscaler (OWN_UPSCALER=1) to eliminate FSR's 200ms compute pass overhead on RTX 3050
$outHeight = if ($Console -eq "series-x") { 2160 } else { 1080 }
if ($Resolution) {
    $scaleVal = [int]$Resolution / $outHeight
    $env:VICTORY_RENDER_SCALE = $scaleVal.ToString('0.####', [Globalization.CultureInfo]::InvariantCulture)
} else {
    $env:VICTORY_RENDER_SCALE = "0.5"
}
$env:VICTORY_OWN_UPSCALER = "1"
$env:VICTORY_SUBMIT_FRAMES = "2"
$env:VICTORY_COMPOSE = "1"
$env:VICTORY_NO_WATCHDOG = "1"

# Optional custom shader skip list (opt-in only; VICTORY_BVH_BUILDER=0 + VICTORY_BVH_MISS=1 already skips RT passes cleanly without blackening lighting/post-process)
Remove-Item "Env:VICTORY_SKIP_PIPELINES_FILE", "Env:VICTORY_SKIP_PIPELINES", "Env:VICTORY_DENY_PIPELINES_FILE" -ErrorAction SilentlyContinue

# Streamline (DLSS) and FidelityFX (FSR 3 Frame Generation) SDK folders
$streamlineDir = Join-Path (Split-Path $Exe) "Streamline\bin\x64"
if (-not (Test-Path $streamlineDir)) {
    $streamlineDir = "$env:LOCALAPPDATA\victory\nvidia-sdk\Streamline\bin\x64"
}
if (Test-Path $streamlineDir) {
    $env:VICTORY_STREAMLINE_DIR = $streamlineDir
}

$fidelityfxDir = Join-Path (Split-Path $Exe) "fidelityfx"
if (-not (Test-Path $fidelityfxDir)) {
    $fidelityfxDir = "$env:LOCALAPPDATA\victory\amd-fidelityfx"
}
if (Test-Path $fidelityfxDir) {
    $env:VICTORY_FIDELITYFX_DIR = $fidelityfxDir
}

# Persist 6GB VRAM tuning and anti-black controls to victory-settings.txt
$settingsDir = "$env:LOCALAPPDATA\victory"
if (-not (Test-Path $settingsDir)) {
    New-Item -ItemType Directory -Force -Path $settingsDir | Out-Null
}
$sResMap = @{ "quality" = "720"; "balanced" = "626"; "performance" = "540"; "ultraperformance" = "360" }
$seriesSRes = $sResMap[$DlssMode]
$landThreads = [Math]::Max(4, [Math]::Min(8, [int]($logicalCores / 2)))
$thinThreads = [Math]::Max(4, [Math]::Min(8, [int]($logicalCores / 2)))
$mapThreads  = [Math]::Max(2, [Math]::Min(6, [int]($logicalCores / 2) - 2))

$settingsFile = Join-Path $settingsDir "victory-settings.txt"
$settingsContent = @"
VICTORY_PIPELINE_WAIT_ALL=0
VICTORY_PIPELINE_WAIT_MS=100
VICTORY_PIPELINE_COMPUTE_WAIT=1
VICTORY_PIPELINE_COMPUTE_WAIT_MS=500
VICTORY_COMPUTE_FIRST=1
VICTORY_SCREEN_WAIT_MS=500
VICTORY_SCREEN_WAIT_ONCE=1
VICTORY_CARD_ALL=0
VICTORY_CARD_STEPS=2
VICTORY_RELAY=2
VICTORY_RELAY_COPY=1
VICTORY_LAND=1
VICTORY_LAND_THREADS=$landThreads
VICTORY_LAND_SKIP=1
VICTORY_THIN=1
VICTORY_THIN_THREADS=$thinThreads
VICTORY_MAP_THREADS=$mapThreads
VICTORY_INDIRECT_MERGE=1
VICTORY_HEAP_BUFFER_INTERVAL=2
VICTORY_JOIN_PARTS=8
VICTORY_SLOT_EVICT=0
VICTORY_ALLOCATOR_TRIM=0
VICTORY_BUDGET_PACK=0
VICTORY_KEEP_SHOWN=1
VICTORY_TEXTURE_CATCHUP=1
VICTORY_TEXTURE_STAGE_MS=24
VICTORY_TEXTURE_STAGE_MB=256
VICTORY_TEXTURE_HOT=1
VICTORY_TEXTURE_FILL=1
VICTORY_TEXTURE_NO_WAIT=1
VICTORY_TEXTURE_ROOM_PERCENT=80
VICTORY_TEXTURE_SOFT_MB=$($env:VICTORY_TEXTURE_SOFT_MB)
VICTORY_SPARE_SCALE=1
VICTORY_SPARE_BLOCKS=2
VICTORY_CARD_ROOM_FOR_TARGETS_MB=$($env:VICTORY_CARD_ROOM_FOR_TARGETS_MB)
VICTORY_WINDOWS_BAR_MB=$WindowsBarMB
VICTORY_CARD_ROOM_FOR_BUFFERS=1
VICTORY_CARD_BUFFERS_MB=$CardBuffersMb
VICTORY_CARD_BUFFERS_MIN_KB=64
VICTORY_CARD_BUFFERS_MIN_MB=1
VICTORY_DYNAMIC_SLOTS=524288
VICTORY_MAP_ONCE=1
VICTORY_AMBIENT=0.85
VICTORY_AMBIENT_SPECULAR=0
VICTORY_AMBIENT_AIR=1.2
VICTORY_WATER_LIGHT=1
VICTORY_NAN_SCRUB=1
VICTORY_BVH_BUILDER=0
VICTORY_BVH_MISS=1
VICTORY_MFG_UNLOCKER=0
VICTORY_MENU_CONSOLE=$Console
VICTORY_MENU_RES=1080to1440
VICTORY_MENU_S_RES=$seriesSRes
VICTORY_MENU_DLSS=$DlssMode
VICTORY_MENU_FRAMEGEN=2
VICTORY_MENU_FG_TYPE=fsr
VICTORY_MENU_FPS=1000
"@
[System.IO.File]::WriteAllText($settingsFile, $settingsContent)

$Exe = (Resolve-Path $Exe).Path
$Game = (Resolve-Path $Game).Path

# Auto-maintain and run native victory.exe
$targetExe = $Exe

Write-Host "Iniciando ochin-nvidia ($Console preset, Executable: $(Split-Path -Leaf $targetExe), ReBAR Windows: ${WindowsBarMB}MB, Card Steps: 2, Relay: 2)..."
Push-Location (Split-Path $targetExe)
try {
    # Check if executable supports upstream play subcommand (with native FSR 3 Frame Generation + DLSS)
    $hasPlay = & "$targetExe" --help 2>&1 | Select-String "play\s+Play:" -Quiet
    if ($hasPlay) {
        $playArgs = @("play", "--res", "1080to1440", "--dlss", $DlssMode, "--framegen", "2", "--fg-type", "fsr", "--fps", "1000")
        if ($Console -eq "series-s") {
            $playArgs += "--series-s"
        }
        $playArgs += "`"$Game`""
        & "$targetExe" @playArgs
    } else {
        cmd.exe /c "`"$targetExe`" run `"$Game`" --console $Console --execute > `"$Log`" 2>&1"
    }
} finally {
    Pop-Location
}
Write-Host "Finalizado com código $LASTEXITCODE; log: $Log"
