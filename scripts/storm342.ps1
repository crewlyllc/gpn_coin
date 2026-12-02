# Row 342(a): a synthetic 19 GB pagefile storm on box 1.
# Commit + touch 19 GB in 256 MiB chunks, hold for HoldSecs, release.
# Usage: storm342.ps1 [-TotalMB 19000] [-HoldSecs 180]
param(
    [int]$TotalMB = 19000,
    [int]$HoldSecs = 180,
    [int]$ChunkMB = 256
)
$ErrorActionPreference = 'Stop'
$chunks = New-Object System.Collections.Generic.List[object]
$sw = [Diagnostics.Stopwatch]::StartNew()
$allocated = 0
try {
    while ($allocated -lt $TotalMB) {
        $b = New-Object byte[] ($ChunkMB * 1MB)
        $len = $b.Length
        for ($i = 0; $i -lt $len; $i += 4096) { $b[$i] = 1 }
        $chunks.Add($b)
        $allocated += $ChunkMB
    }
    $pf = (Get-CimInstance Win32_PageFileUsage | Select-Object -First 1)
    $os = (Get-CimInstance Win32_OperatingSystem)
    "STORM committed_mb=$allocated elapsed_s=$([math]::Round($sw.Elapsed.TotalSeconds,1)) pagefile_use_mb=$($pf.CurrentUsage) peak_mb=$($pf.PeakUsage) free_phys_mb=$([int]($os.FreePhysicalMemory/1024))"
    Start-Sleep -Seconds $HoldSecs
} finally {
    $chunks.Clear()
    [GC]::Collect()
}
$pf = (Get-CimInstance Win32_PageFileUsage | Select-Object -First 1)
"STORM released elapsed_s=$([math]::Round($sw.Elapsed.TotalSeconds,1)) pagefile_use_mb=$($pf.CurrentUsage) peak_mb=$($pf.PeakUsage)"
