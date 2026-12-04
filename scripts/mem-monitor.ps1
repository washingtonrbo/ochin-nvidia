# Samples ochin-nvidia.exe memory every few seconds into a CSV, to find where
# commit / VRAM goes during long runs (private bytes, working set, system commit,
# GPU dedicated and shared usage of the process).
param(
    [int]$IntervalSec = 15,
    [string]$Out = "$env:LOCALAPPDATA\ochin-nvidia\logs\mem-monitor-$(Get-Date -Format yyyyMMdd-HHmmss).csv"
)

"time,private_mib,working_set_mib,commit_avail_mib,phys_free_mib,gpu_dedicated_mib,gpu_shared_mib" | Out-File -Encoding ascii $Out
Write-Host "mem-monitor: waiting for ochin-nvidia.exe; writing $Out"

$seen = $false
while ($true) {
    $p = Get-Process -Name ochin-nvidia -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $p) {
        if ($seen) { break }
        Start-Sleep -Seconds 2
        continue
    }
    $seen = $true
    $os = Get-CimInstance Win32_OperatingSystem
    $ded = 0; $sh = 0
    try {
        $c = Get-Counter -ErrorAction Stop -Counter @(
            "\GPU Process Memory(pid_$($p.Id)*)\Dedicated Usage",
            "\GPU Process Memory(pid_$($p.Id)*)\Shared Usage")
        foreach ($s in $c.CounterSamples) {
            if ($s.Path -like "*dedicated usage") { $ded += $s.CookedValue } else { $sh += $s.CookedValue }
        }
    } catch {}
    $line = "{0},{1},{2},{3},{4},{5},{6}" -f (Get-Date -Format HH:mm:ss),
        [int]($p.PrivateMemorySize64 / 1MB), [int]($p.WorkingSet64 / 1MB),
        [int]($os.FreeVirtualMemory / 1KB), [int]($os.FreePhysicalMemory / 1KB),
        [int]($ded / 1MB), [int]($sh / 1MB)
    $line | Out-File -Append -Encoding ascii $Out
    Start-Sleep -Seconds $IntervalSec
}
Write-Host "mem-monitor: process ended; $Out"
