# second-miner-lolminer.ps1 - Windows counterpart of second-miner-lolminer.sh (row 294).
#
#   second-miner-lolminer.ps1 --coin ergo --pool <url> --address <addr> `
#                             --device <n> --intensity-percent <p> --status-file <path>
#
# Same argv contract as the .sh: the supervisor owns POLICY (which coin, how much,
# pause for a job) and must not learn every miner's flag grammar. This script is
# the one place that knows lolMiner's flags on Windows.
#
# The miner binary is $env:LOLMINER, else lolMiner.exe on PATH. If it is absent this
# exits 3 after writing `miner-not-installed` to the status file - the dashboard
# then says exactly that instead of a miner that silently does nothing.
#
# INTENSITY is enforced as a DUTY CYCLE, not by trusting a vendor flag: in each
# window the miner runs for `intensity% x window` and is SUSPENDED (NtSuspendProcess,
# the Windows equivalent of SIGSTOP) for the rest. Suspension, not a sleep, is what
# makes the card actually stop hashing.
#
# PAUSE: if `<status-file>.pause` exists the miner stays suspended for as long as it
# is there. That is how the supervisor asks a Windows child to park for an AI job -
# `SuspendThread` on a wrapper would not stop the lolMiner process it started, and the
# supervisor cannot enumerate that grandchild portably. The wrapper polls every tick,
# so a pause takes effect within TICK_MS (default 250 ms).
#
#   --selftest        measure the duty cycle on a CPU-burning child (no GPU, no pool)
#   --selftest-pause  prove the pause file really stops the child's CPU time
#
# Exit codes: 2 usage, 3 miner-not-installed, 4 miner-not-supported, else the
# miner's own code.

$ErrorActionPreference = 'Stop'

# `$IsWindows` does not exist in Windows PowerShell 5.1 (it is PS Core 6+), where it
# reads as $null - i.e. FALSE on the very platform this script exists for. That bug
# made the first real run on box 1 print "plan-only (not Windows)" (2026-11-28).
$script:IsWin = ($PSVersionTable.PSEdition -eq 'Desktop') -or
                ($PSVersionTable.PSVersion.Major -ge 6 -and $IsWindows)

$Coin = ''
$Pool = ''
$Address = ''
$Device = ''
$Intensity = ''
$Status = ''
$Selftest = 0
$SelftestPause = 0
$WindowMs = 60000
if ($env:GPN_SECOND_MINER_WINDOW_MS) { $WindowMs = [int]$env:GPN_SECOND_MINER_WINDOW_MS }
$TickMs = 250
if ($env:GPN_SECOND_MINER_TICK_MS) { $TickMs = [int]$env:GPN_SECOND_MINER_TICK_MS }
$LogMaxBytes = 16384
if ($env:GPN_SECOND_MINER_LOG_BYTES) { $LogMaxBytes = [int]$env:GPN_SECOND_MINER_LOG_BYTES }

$i = 0
while ($i -lt $args.Count) {
  $a = [string]$args[$i]
  switch ($a) {
    '--coin'             { $Coin = [string]$args[$i + 1]; $i += 2 }
    '--pool'             { $Pool = [string]$args[$i + 1]; $i += 2 }
    '--address'          { $Address = [string]$args[$i + 1]; $i += 2 }
    '--device'           { $Device = [string]$args[$i + 1]; $i += 2 }
    '--intensity-percent' { $Intensity = [string]$args[$i + 1]; $i += 2 }
    '--status-file'      { $Status = [string]$args[$i + 1]; $i += 2 }
    '--selftest'         { $Selftest = 1; $i++ }
    '--selftest-pause'   { $SelftestPause = 1; $i++ }
    '-h'                 { Get-Content $PSCommandPath | Select-Object -First 36; exit 0 }
    '--help'             { Get-Content $PSCommandPath | Select-Object -First 36; exit 0 }
    default { Write-Output "second-miner: unknown argument ``$a``"; exit 2 }
  }
}

function Say([string]$msg) {
  # last line the dashboard shows for this card
  if (-not $Status) { return }
  $line = '{0} {1}' -f ((Get-Date).ToUniversalTime().ToString('HH:mm:ssZ')), $msg
  Add-Content -Path $Status -Value $line
  if ((Test-Path $Status) -and ((Get-Item $Status).Length -gt $LogMaxBytes)) {
    $tail = Get-Content $Status -Tail 200
    Set-Content -Path $Status -Value $tail
  }
}

function Die([string]$msg, [int]$code = 1) {
  Say $msg
  Write-Output "second-miner: $msg"
  exit $code
}

# ---- native suspend/resume -------------------------------------------------
# Only Windows has these; the script still parses and its selftest runs anywhere
# so the CI parse/ASCII guard can exercise it.
$script:Native = $null
function Get-Native {
  if ($script:Native) { return $script:Native }
  $script:Native = Add-Type -Namespace GpnSecond -Name Native -PassThru -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true)]
public static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern bool CloseHandle(IntPtr handle);
[DllImport("ntdll.dll")]
public static extern int NtSuspendProcess(IntPtr handle);
[DllImport("ntdll.dll")]
public static extern int NtResumeProcess(IntPtr handle);
'@
  return $script:Native
}

$PROCESS_SUSPEND_RESUME = 0x0800

function Set-Suspended([System.Diagnostics.Process]$proc, [bool]$want) {
  if ($proc.HasExited) { return $false }
  if (-not $script:IsWin) { throw 'suspend is Windows-only' }
  $n = Get-Native
  $h = $n::OpenProcess($PROCESS_SUSPEND_RESUME, $false, $proc.Id)
  if ($h -eq [IntPtr]::Zero) {
    throw ("cannot open pid {0} for suspend (win32 {1})" -f $proc.Id, [Runtime.InteropServices.Marshal]::GetLastWin32Error())
  }
  try {
    $rc = if ($want) { $n::NtSuspendProcess($h) } else { $n::NtResumeProcess($h) }
    if ($rc -ne 0) { throw ("Nt{0}Process(pid {1}) = 0x{2:x8}" -f $(if ($want) { 'Suspend' } else { 'Resume' }), $proc.Id, $rc) }
  } finally {
    [void]$n::CloseHandle($h)
  }
  return $true
}

function Get-CpuMs([System.Diagnostics.Process]$proc) {
  try { $proc.Refresh(); return [int]$proc.TotalProcessorTime.TotalMilliseconds } catch { return -1 }
}

function Start-Burner {
  # A child that burns real CPU with no GPU and no pool: the duty cycle and the
  # pause file are only meaningful if the child's CPU time actually moves.
  $code = 'while ($true) { $x = 0; 1..2000 | ForEach-Object { $x += $_ } }'
  $splat = @{ FilePath = (Get-Process -Id $PID).Path; PassThru = $true
              ArgumentList = @('-NoProfile', '-NonInteractive', '-Command', $code) }
  if ($script:IsWin) { $splat['WindowStyle'] = 'Hidden' }
  $p = Start-Process @splat
  Start-Sleep -Milliseconds 400
  return $p
}

function Invoke-DutyCycle([System.Diagnostics.Process]$proc, [int]$intensity, [int]$window, [int]$tick, [string]$pauseFile, [int]$cycles, [scriptblock]$OnTick = $null) {
  $onMs = [int]($window * $intensity / 100)
  $offMs = $window - $onMs
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  $suspended = $false
  $note = 0
  $totalTicks = 0
  $loop = $sw.ElapsedMilliseconds
  while (-not $proc.HasExited -and $sw.ElapsedMilliseconds -lt [long]$cycles * $window) {
    $pos = $sw.ElapsedMilliseconds % $window
    $paused = ($pauseFile -and (Test-Path $pauseFile))
    $wantRun = (-not $paused) -and ($pos -lt $onMs)
    if ($wantRun -and $suspended) { [void](Set-Suspended $proc $false); $suspended = $false }
    elseif ((-not $wantRun) -and (-not $suspended)) { [void](Set-Suspended $proc $true); $suspended = $true }
    if ($paused -and -not $note) { Say 'paused (supervisor)'; $note = 1 }
    elseif ((-not $paused) -and $note) { Say 'resumed (supervisor)'; $note = 0 }
    if ($OnTick) { & $OnTick $suspended $sw.ElapsedMilliseconds }
    Start-Sleep -Milliseconds $tick
    $totalTicks++
  }
  if ($suspended) { [void](Set-Suspended $proc $false) }
  return @{ on = $onMs; off = $offMs; ticks = $totalTicks; wall = $sw.ElapsedMilliseconds }
}

# ---- selftests -------------------------------------------------------------
if ($SelftestPause -eq 1) {
  if (-not $script:IsWin) {
    Write-Output 'selftest-pause: plan-only (not Windows; the .sh proves the marker on unix)'
    exit 0
  }
  $pauseFile = if ($Status) { "${Status}.pause" } else { Join-Path $env:TEMP 'gpn-second-pause.selftest.pause' }
  Remove-Item -Force -ErrorAction SilentlyContinue $pauseFile
  $burner = Start-Burner
  try {
    Start-Sleep -Milliseconds 800
    # The file alone stops nothing: the duty loop is what reacts to it, so the CPU
    # has to be sampled WHILE the loop holds the child suspended. Sampling outside
    # the loop measured the burn before the first suspend (188 ms of warm-up) and
    # called it a failure (first version of this selftest, 2026-11-28).
    New-Item -ItemType File -Force -Path $pauseFile | Out-Null
    $script:p0 = $null; $script:p1 = $null; $script:p0ms = 0
    $probe = {
      param($suspended, $ms)
      if ($suspended) {
        if ($null -eq $script:p0) { $script:p0 = Get-CpuMs $burner; $script:p0ms = $ms }
        elseif (($null -eq $script:p1) -and (($ms - $script:p0ms) -ge 1000)) { $script:p1 = Get-CpuMs $burner }
      }
    }
    $null = Invoke-DutyCycle -proc $burner -intensity 30 -window 2000 -tick $TickMs -pauseFile $pauseFile -cycles 2 -OnTick $probe
    if ($null -eq $script:p0 -or $null -eq $script:p1) {
      Write-Output 'selftest-pause: FAIL the loop never held the child suspended'
      exit 1
    }
    $paused = $script:p1 - $script:p0
    Remove-Item -Force -ErrorAction SilentlyContinue $pauseFile
    $c1 = Get-CpuMs $burner
    $null = Invoke-DutyCycle -proc $burner -intensity 30 -window 2000 -tick $TickMs -pauseFile $pauseFile -cycles 1
    $c2 = Get-CpuMs $burner
    $resumed = $c2 - $c1
    Write-Output ("selftest-pause: paused cpu={0}ms over 1000ms suspended, resumed cpu={1}ms over 2000ms at 30%" -f $paused, $resumed)
    if ($paused -gt 100) { Write-Output 'selftest-pause: FAIL cpu advanced while paused'; exit 1 }
    if ($resumed -lt 200) { Write-Output 'selftest-pause: FAIL cpu did not advance after resume'; exit 1 }
    Write-Output 'selftest-pause: ok'
    exit 0
  } finally {
    Remove-Item -Force -ErrorAction SilentlyContinue $pauseFile
    if (-not $burner.HasExited) { $burner.Kill() }
  }
}

if ($Selftest -eq 1) {
  if ($Intensity -eq '') { $Intensity = '30' }
  $window = 2000
  if ($env:GPN_SECOND_MINER_SELFTEST_WINDOW_MS) { $window = [int]$env:GPN_SECOND_MINER_SELFTEST_WINDOW_MS }
  $cycles = 3
  if ($env:GPN_SECOND_MINER_SELFTEST_CYCLES) { $cycles = [int]$env:GPN_SECOND_MINER_SELFTEST_CYCLES }
  $onMs = [int]($window * [int]$Intensity / 100)
  $offMs = $window - $onMs
  if (-not $script:IsWin) {
    # Arithmetic only: there is no Win32 suspend to measure off Windows, and a
    # selftest that silently skipped the measurement would be worse than one that
    # says which half it could not check.
    Write-Output ("selftest: window {0}ms intensity {1}% on={2}ms off={3}ms plan-only (not Windows)" -f $window, $Intensity, $onMs, $offMs)
    exit 0
  }
  $burner = Start-Burner
  try {
    $r = Invoke-DutyCycle -proc $burner -intensity ([int]$Intensity) -window $window -tick $TickMs -pauseFile '' -cycles $cycles
    Write-Output ("selftest: window {0}ms intensity {1}% on={2}ms off={3}ms wall={4}ms" -f $window, $Intensity, $r.on, $r.off, $r.wall)
    exit 0
  } finally {
    if (-not $burner.HasExited) { $burner.Kill() }
  }
}

# ---- real run --------------------------------------------------------------
if (-not $Coin) { Die 'missing --coin' 2 }
if (-not $Pool) { Die 'missing --pool' 2 }
if (-not $Address) { Die 'missing --address' 2 }
if (-not $Device) { Die 'missing --device' 2 }
if (-not $Intensity) { $Intensity = '30' }
if ($Intensity -notmatch '^[0-9]+$') { Die "intensity ``$Intensity`` is not a number" 2 }
if ([int]$Intensity -lt 1 -or [int]$Intensity -gt 100) { Die "intensity $Intensity outside 1..100" 2 }

# Only algorithms this miner really has (row 294/306, measured 2026-11-28 on
# box 1: `lolMiner.exe --list-algos` prints `ALEPH  Blake3-Alephium  0.75`).
# ALEPH is the algorithm name; ALEPHIUM is the name the miner answers
# `not supported` to, which is what made the wrapper refuse a mineable coin.
switch ($Coin) {
  'ergo'      { $Algo = 'AUTOLYKOS2' }
  'alephium'  { $Algo = 'ALEPH' }
  'ravencoin' { $Algo = 'KAWPOW' }
  default     { Die "unsupported coin ``$Coin``" 2 }
}

$Bin = $env:LOLMINER
if (-not $Bin) { $Bin = (Get-Command lolMiner.exe -ErrorAction SilentlyContinue).Source }
if (-not $Bin) { $Bin = (Get-Command lolMiner -ErrorAction SilentlyContinue).Source }
# A staged miner is not on PATH (box 1, 2026-11-29: lolMiner sat in
# C:\gpn\lolminer\1.98a while the launcher never set $env:LOLMINER, so the
# dashboard offered a coin whose miner could not be found). Look where
# operators actually unpack it before giving up.
if (-not $Bin) {
  $probe = @(
    (Join-Path $env:ProgramFiles 'lolMiner\lolMiner.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'lolMiner\lolMiner.exe'),
    (Join-Path $env:LOCALAPPDATA 'Programs\lolMiner\lolMiner.exe'),
    (Join-Path $env:LOCALAPPDATA 'lolMiner\lolMiner.exe'),
    'C:\gpn\lolminer\lolMiner.exe'
  )
  foreach ($c in $probe) { if ($c -and (Test-Path $c)) { $Bin = $c; break } }
}
if (-not $Bin) {
  # A versioned tree (`...\lolminer\1.98a\lolMiner.exe`) is the documented
  # layout: take the newest.
  $roots = @('C:\gpn\lolminer', (Join-Path $env:LOCALAPPDATA 'lolMiner')) |
    Where-Object { $_ -and (Test-Path $_) }
  foreach ($r in $roots) {
    $g = Get-ChildItem -Path $r -Filter lolMiner.exe -Recurse -ErrorAction SilentlyContinue |
      Sort-Object FullName -Descending | Select-Object -First 1
    if ($g) { $Bin = $g.FullName; break }
  }
}
if (-not $Bin -or -not (Test-Path $Bin)) {
  Die 'miner-not-installed: lolMiner not found (set $env:LOLMINER=C:\gpn\lolminer\1.98a\lolMiner.exe)' 3
}

$pauseFile = if ($Status) { "${Status}.pause" } else { '' }
Say ("starting {0} via {1} (algo {2}, pool {3}, device {4}, intensity {5}%)" -f $Coin, $Bin, $Algo, $Pool, $Device, $Intensity)

$minerArgs = @('--algo', $Algo, '--pool', $Pool, '--user', $Address, '--devices', [string]$Device)
if ($env:GPN_SECOND_MINER_EXTRA_ARGS) { $minerArgs += $env:GPN_SECOND_MINER_EXTRA_ARGS.Split(' ') }
$splat = @{ FilePath = $Bin; ArgumentList = $minerArgs; PassThru = $true }
if ($script:IsWin) { $splat['WindowStyle'] = 'Hidden' }
# Keep the miner's own words. Without this a refused address is
# indistinguishable from a dropped socket, and the pool's message - the only
# thing that says WHY - was thrown away (box 1, 2026-11-29: both curated Ergo
# pools answered `Error: Worker not authorized: 9gmr...`, the wrapper reported
# `pool-disconnected`, and the supervisor respawned it every 5 s).
$minerOut = if ($Status) { "${Status}.miner" } else { '' }
if ($minerOut) {
  $splat['RedirectStandardOutput'] = $minerOut
  $splat['RedirectStandardError'] = "${minerOut}.err"
}
$miner = Start-Process @splat
$suspended = $false
try {
  $null = Invoke-DutyCycle -proc $miner -intensity ([int]$Intensity) -window $WindowMs -tick $TickMs -pauseFile $pauseFile -cycles ([int]::MaxValue / 1000)
} finally {
  if (-not $miner.HasExited) {
    if ($suspended) { try { [void](Set-Suspended $miner $false) } catch { } }
    $miner.Kill()
    $miner.WaitForExit(5000) | Out-Null
  }
  Say 'miner stopped'
}

$why = ''
if ($minerOut) {
  foreach ($f in @($minerOut, "${minerOut}.err")) {
    if (-not (Test-Path $f)) { continue }
    $hit = Get-Content $f -ErrorAction SilentlyContinue |
      Where-Object { $_ -match 'not authorized|Authorization problem|Error:' } |
      Select-Object -Last 1
    if ($hit) { $why = ($hit -replace '\x1b\[[0-9;]*m', '').Trim(); break }
  }
}
# Row 364: a device the miner itself refuses is not the pool's fault. Report it
# as a card/driver fault naming the device and the miner version, and let the
# supervisor park the card instead of respawning a miner that can never hash.
$unsupported = ''
$minerVer = ''
if ($minerOut) {
  foreach ($f in @($minerOut, "${minerOut}.err")) {
    if (-not (Test-Path $f)) { continue }
    $body = Get-Content $f -ErrorAction SilentlyContinue
    if (-not $minerVer) {
      $v = $body | Where-Object { $_ -match 'lolMiner\s+v?\d' } | Select-Object -First 1
      if ($v) { $minerVer = ($v -replace '\x1b\[[0-9;]*m', '').Trim() }
    }
    # The device line names the card; `All devices deselected...` is the
    # generic sentence that follows it. Prefer the one an operator can act on.
    $clean = @($body | ForEach-Object { ($_ -replace '\x1b\[[0-9;]*m', '') })
    $idx = -1
    $fallback = -1
    for ($k = $clean.Count - 1; $k -ge 0; $k--) {
      if ($clean[$k] -match 'Unsupported device|no devices selected') { $idx = $k; break }
      if ($fallback -lt 0 -and $clean[$k] -match 'deselected') { $fallback = $k }
    }
    if ($idx -lt 0) { $idx = $fallback }
    if ($idx -ge 0) {
      $line = $clean[$idx].Trim()
      # The rejection line names no device by itself (`Active:  false (Unsupported
      # device or driver version.)`): the card is on the `Name:` line of the same
      # `Device N:` block, a few lines above. Measured on box 1, 2026-12-04 — the
      # earlier code reported the bare rejection line, so the dashboard said
      # `lolMiner.exe - Active:  false (...)` and named no card at all.
      $card = ''
      $dev = ''
      for ($k = $idx; $k -ge 0 -and $k -ge $idx - 14; $k--) {
        $t = $clean[$k]
        if (-not $card -and $t -match '^\s*Name:\s*(\S.*?)\s*$') { $card = $Matches[1] }
        if (-not $dev -and $t -match '(Device\s+\d+)\s*:?\s*$') { $dev = $Matches[1] }
        if ($card -and $dev) { break }
      }
      if ($card) {
        if ($dev) { $line = "${dev}: $card - $line" } else { $line = "$card - $line" }
      }
      $unsupported = $line
      break
    }
  }
}
if ($unsupported) {
  if (-not $minerVer) {
  # lolMiner's banner carries no version (`Bugfix Version`, no number), so the
  # install directory is the only place it really is:
  # `...\lolminer\1.98a\lolMiner.exe`. Before this, box 1 reported `lolMiner.exe`.
  $dirName = Split-Path (Split-Path $Bin -Parent) -Leaf
  $minerVer = if ($dirName -match '^\d') { $dirName } else { Split-Path $Bin -Leaf }
}
  Die ("miner-unsupported-device: {0} - {1}" -f $minerVer, $unsupported) 7
}
if ($why -match 'not authorized|Authorization problem') {
  Die ("pool-refused: {0}" -f $why) 5
}
if ($miner.ExitCode -ne 0) { Die ("pool-disconnected: miner exited {0}{1}" -f $miner.ExitCode, $(if ($why) { " - $why" } else { '' })) $miner.ExitCode }
Say 'pool-disconnected: miner exited 0'
exit 0
