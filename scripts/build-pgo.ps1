# Profile-Guided Optimization (PGO) build helper for ochin-nvidia (Windows MSVC)
# Usage:
#   Step 1 (build instrumented binary): .\scripts\build-pgo.ps1 -Phase generate
#   Step 2 (play ~2-3 min in dense city): .\scripts\play-6gb.ps1 -Game <path> -Exe .\target-pgo\release\ochin-nvidia.exe -CityBoost
#   Step 3 (merge profiles & build PGO): .\scripts\build-pgo.ps1 -Phase use
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("generate", "use")]
    [string]$Phase,
    [string]$ProfDir = "$env:LOCALAPPDATA\ochin-nvidia\pgo-data"
)

$ErrorActionPreference = "Stop"
$scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$repoRoot = Split-Path -Parent $scriptDir

$running = Get-Process ochin-nvidia -ErrorAction SilentlyContinue
if ($running -and $Phase -eq "use") {
    Write-Error "ochin-nvidia is currently running (PID $($running.Id -join ',')). Close it before building the final release."
    exit 1
}

Push-Location $repoRoot
try {
    if ($Phase -eq "generate") {
        if (Test-Path $ProfDir) {
            Remove-Item -Recurse -Force $ProfDir
        }
        New-Item -ItemType Directory -Force $ProfDir | Out-Null
        Write-Host "Building PGO-instrumented ochin-nvidia -> target-pgo\release\ochin-nvidia.exe"
        Write-Host "Profile output directory: $ProfDir"
        $env:CARGO_TARGET_DIR = Join-Path $repoRoot "target-pgo"
        $env:RUSTFLAGS = "-C target-cpu=x86-64-v3 -C profile-generate=$ProfDir"
        cargo build --release -p ochin-nvidia
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Write-Host "DONE! Run a 2-3 minute city session with -Exe target-pgo\release\ochin-nvidia.exe, then run -Phase use."
    } elseif ($Phase -eq "use") {
        $profFiles = Get-ChildItem -Path $ProfDir -Filter "*.profraw" -ErrorAction SilentlyContinue
        if (-not $profFiles -or $profFiles.Count -eq 0) {
            Write-Error "No .profraw files found in $ProfDir. Run the instrumented binary first!"
            exit 1
        }
        $sysroot = (rustc --print sysroot).Trim()
        $profdataExe = Get-ChildItem -Path $sysroot -Recurse -Filter "llvm-profdata.exe" -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
        if (-not $profdataExe) {
            Write-Error "llvm-profdata.exe not found. Run: rustup component add llvm-tools"
            exit 1
        }
        $merged = Join-Path $ProfDir "merged.profdata"
        Write-Host "Merging $($profFiles.Count) profile files into $merged ..."
        & $profdataExe merge -o $merged ($profFiles | ForEach-Object { $_.FullName })
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        Write-Host "Building final PGO-optimized ochin-nvidia -> target\release\ochin-nvidia.exe"
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        $env:RUSTFLAGS = "-C target-cpu=x86-64-v3 -C profile-use=$merged -C llvm-args=-pgo-warn-missing-function"
        cargo build --release -p ochin-nvidia
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Write-Host "DONE! Final PGO-optimized binary ready at target\release\ochin-nvidia.exe"
    }
} finally {
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    Pop-Location
}
