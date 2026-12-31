#Requires -Version 5.1
<#
.SYNOPSIS
  GPN one-command installer for Windows: makes a downloaded node survive a reboot.

.DESCRIPTION
  The release zip ships binaries. Extracting it and running gpn_node.exe starts
  one node -- until you close the window or reboot. Nothing restarts it, and
  `gpn_node` REFUSES TO START without ollama (exit 69, node=down(no ollama)),
  so ollama has to come back too.

  This script:
    1. copies the binaries to C:\gpn\bin (the extracted folder can be deleted)
    2. creates C:\gpn\start-node.cmd (all env in one place, one log file) and
       C:\gpn\hidden-launch.vbs (wscript host: the node runs with NO console
       window, so there is no window whose close could kill it)
    3. makes sure ollama is installed AND serving (it is a hard prerequisite)
    4. registers the scheduled task  GPN-Node   (/SC ONLOGON, runs
       wscript.exe hidden-launch.vbs, MultipleInstances=IgnoreNew) -- the node
       starts hidden when you log in
    5. makes ollama autostart as well (task GPN-Ollama, or reuses the existing
       ollama autostart entry instead of adding a duplicate)
    6. starts the node now
    7. registers the scheduled task  GPN-Update  -- the Windows equivalent of
       the Linux gpn-update.timer: every hour (+/- 10 min jitter) it checks
#       (TEMPORARY hourly cadence for the review window, 2026-11-12; reverts
#       with DEFAULT_CHECK_HOURS in gpn-agent/src/update.rs)
       the signed release manifest and, when a newer release exists, STOPS the
       node, applies the update and STARTS it again. Without it a Windows box
       only checked for updates when the supervisor started, so a machine that
       never reboots never updates (that is how box 1 sat on an old build).

  Running it twice is safe: tasks are recreated by name (/F), never duplicated.

.PARAMETER Uninstall
  Remove the autostart: stop + delete GPN-Node and GPN-Update, delete
  GPN-Ollama only if this script created it, and remove the generated
  update-and-restart.ps1. Chain data, update.log and the wallet are NEVER
  touched.

.PARAMETER UpdateTaskOnly
  Register only GPN-Update (and write update-and-restart.ps1). Used by the
  release deploy step so a box installed before this existed heals itself
  without re-copying binaries, re-installing ollama or restarting the node.

.PARAMETER WhatIf
  Print every action that would be taken, change nothing. Used by CI to test
  the install logic on Linux (where there is no Task Scheduler).

.PARAMETER NoStart
  Register the autostart but do not launch the node now.

.PARAMETER NoOllamaInstall
  Fail instead of installing ollama when it is missing. By default the
  installer installs ollama (winget, else the official installer), starts it,
  and pulls the baseline models -- a fresh machine has no ollama, and
  gpn_node exits 69 without it.

.PARAMETER InstallDir
  Install root (default C:\gpn).

.PARAMETER Ref
  Referral code of whoever referred you (4-32 chars of [A-Za-z0-9_-]).
  Recorded ONCE in $GPN_PREFIX\referral (default %USERPROFILE%\.gpn\referral)
  and never rewritten -- the same file, same rule, as install.sh --ref and
  `gpn_node --ref CODE`. Data collection for the testnet-participation
  allocation only: no rewards, no chain writes. A malformed code is a
  WARNING, never an install failure.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File install.ps1

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File install.ps1 --ref team-alpha

.EXAMPLE
  install.cmd --remove-autostart
#>
param(
)
<#  Parameters are parsed by hand below (not via param()): a script param block
    rejects unknown `--flags` with a binding error before any code runs, and we
    accept both PowerShell style (-Uninstall) and documented bash style
    (--remove-autostart).
#>

# Native tools (schtasks) write to stderr on a missing task; that must not be
# turned into a terminating error by $ErrorActionPreference='Stop'. Every
# mutation checks its exit code explicitly instead.
$ErrorActionPreference = 'Continue'

$Uninstall  = $false
$WhatIf     = $false
$NoStart    = $false
$NoOllamaInstall = $false
$RunHighest = $false
$Verify     = $false
$UpdateTaskOnly = $false
# #209: --defender-exclusion / --no-defender-exclusion (and GPN_DEFENDER_EXCLUSION).
# Empty means "ask" -- and a non-interactive run answers "no".
$DefenderConsentFlag = ''
# Fast sync: bootstrap from the weekly signed snapshot, as install.sh does.
# OFF only via --no-fast-sync / GPN_FAST_SYNC=0.
$FastSync = $true
if ($env:GPN_FAST_SYNC -eq '0') { $FastSync = $false }
$InstallDir = 'C:\gpn'
# Referral code (--ref CODE / --ref=CODE / GPN_REF=CODE). Optional; a bad value
# is a warning, never an install failure -- see Set-Referral below.
$RefCode    = if ($env:GPN_REF) { [string]$env:GPN_REF } else { '' }

for ($i = 0; $i -lt $args.Count; $i++) {
  $a = [string]$args[$i]
  switch -Regex ($a) {
    '^-{1,2}(uninstall|remove-autostart)$' { $Uninstall = $true }
    '^-{1,2}what ?if$'                     { $WhatIf    = $true }
    '^-{1,2}no-?start$'                    { $NoStart   = $true }
    '^-{1,2}no-?ollama-?install$'          { $NoOllamaInstall = $true }
    '^-{1,2}run-?highest$'               { $RunHighest = $true }
    '^-{1,2}(verify|v)$'                   { $Verify = $true }
    '^-{1,2}no-?fast-?sync$'               { $FastSync = $false }
    '^-{1,2}fast-?sync$'                   { $FastSync = $true }
    '^-{1,2}update-?task-?only$'           { $UpdateTaskOnly = $true }
    '^-{1,2}defender-?exclusions?$'        { $DefenderConsentFlag = 'yes' }
    '^-{1,2}no-?defender-?exclusions?$'    { $DefenderConsentFlag = 'no' }
    '^-{1,2}install-?dir[=:](.+)$'         { $InstallDir = $Matches[1] }
    '^-{1,2}install-?dir$' {
      if ($i + 1 -lt $args.Count) { $i++; $InstallDir = [string]$args[$i] }
    }
    '^-{1,2}ref[=:](.+)$'                  { $RefCode = $Matches[1] }
    '^-{1,2}ref$' {
      if ($i + 1 -lt $args.Count) { $i++; $RefCode = [string]$args[$i] } else { $RefCode = '' }
    }
    '^-{1,2}(help|\?)$' { Get-Help $MyInvocation.MyCommand.Path -Detailed; exit 0 }
    default { Write-Host " !  ignoring unknown argument: $a" -ForegroundColor Yellow }
  }
}

$Root      = Split-Path -Parent $MyInvocation.MyCommand.Path
$BinDir    = Join-Path $InstallDir 'bin'
$DataDir   = Join-Path $InstallDir 'data'
$NodeCmd   = Join-Path $InstallDir 'start-node.cmd'
$HiddenLaunch = Join-Path $InstallDir 'hidden-launch.vbs'
$HiddenUpdate = Join-Path $InstallDir 'hidden-update.vbs'
$NodeLog   = Join-Path $InstallDir 'node.log'
$ReportScript = Join-Path $InstallDir 'report-exit.ps1'
$NodeTask  = 'GPN-Node'
$OllamaTask = 'GPN-Ollama'
$UpdateTask = 'GPN-Update'
$UpdateScript = Join-Path $InstallDir 'update-and-restart.ps1'
$UpdateLog = Join-Path $InstallDir 'update.log'
$UpdateLock = Join-Path $InstallDir 'update.lock'
$Dashboard = 'http://127.0.0.1:8099'
$InstallLog = Join-Path $InstallDir 'install-log.txt'

# Self-logging: "it installed and then the window closed" is undiagnosable.
# Every run writes the full transcript here, so the last line is always the
# reason, whether the run succeeded, refused, or crashed.
if (-not $WhatIf) {
  try {
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Start-Transcript -Path $InstallLog -Append -Force | Out-Null
    Say "logging this run to $InstallLog"
  } catch { }
}

# Canonical defaults -- identical to install.sh. An operator-supplied env var
# wins; nothing here is a secret (never put a key in this file).
$ApUrl  = if ($env:GPN_AP_URL) { $env:GPN_AP_URL } else { 'http://gpn-testnet.duckdns.org:8092' }
$Boots  = if ($env:GPN_BOOTNODES) { $env:GPN_BOOTNODES } else {
  '/dns4/gpn-testnet.duckdns.org/tcp/30333/ws/p2p/12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo,/ip4/142.129.54.88/tcp/30333/ws/p2p/12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo'
}

# -- Same-LAN seed -----------------------------------------------------------
# A node that shares a subnet with the seed should dial it directly. Going out
# to the public address and back through the router ("hairpin NAT") completes
# the TCP handshake but libp2p can reject the connection as a self-dial, which
# is exactly what happened on 2026-11-06: TcpTestSucceeded = True, peer never
# appeared, and two boxes forked away mining alone.
#
# The LAN address is computed HERE, per machine, and only written into THIS
# machine's launcher -- it must never be published in the bundle: 192.168.1.x
# on somebody else's home network is a printer, not a seed.
function Add-SameSubnetBootnode {
    param([string]$Boots)
    try {
        $locals = @(Get-NetIPAddress -AddressFamily IPv4 -ErrorAction Stop |
                    Where-Object { $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' })
    } catch { return $Boots }
    if ($locals.Count -eq 0) { return $Boots }

    $entries = $Boots -split ',' | Where-Object { $_.Trim() }
    $out = New-Object System.Collections.Generic.List[string]
    foreach ($e in $entries) {
        $out.Add($e.Trim())
        # Only IPv4 literals can be compared to a local subnet. A DNS name may
        # well resolve to a LAN address, but guessing that here would be worse
        # than leaving it alone.
        $m = [regex]::Match($e, '^/ip4/(\d+\.\d+\.\d+\.\d+)/tcp/(\d+)/p2p/(\S+)$')
        if (-not $m.Success) { continue }
        $seedIp, $port, $peer = $m.Groups[1].Value, $m.Groups[2].Value, $m.Groups[3].Value
        $seedPrefix = ($seedIp -split '\.')[0..2] -join '.'
        foreach ($l in $locals) {
            $localPrefix = ($l.IPAddress -split '\.')[0..2] -join '.'
            if ($localPrefix -ne $seedPrefix) { continue }
            $candidate = "/ip4/$($l.IPAddress)/tcp/$port/p2p/$peer"
            if (-not ($out -contains $candidate)) {
                $out.Insert(0, $candidate)   # first = preferred
                Warn "seed $seedIp shares this subnet -- dialling it at $($l.IPAddress) instead of through the router"
            }
            break
        }
    }
    return ($out -join ',')
}

function Say  { param([string]$m) Write-Host "==> $m" -ForegroundColor Green }
function Warn { param([string]$m) Write-Host " !  $m" -ForegroundColor Yellow }

# Row 289: `Invoke-WebRequest -OutFile` in Windows PowerShell 5.1 buffers the whole
# body in memory, so a 1.9 GB download on a 3 GB VM thrashes and makes no visible
# progress (measured on GPN-210 2026-11-27: 0-byte file, ~300 s CPU, no timeout,
# while a HEAD to the same URL answered 200 in 0.9 s). Everything large streams to
# disk in 1 MiB chunks, retries a stated number of times, and names the URL plus
# the HTTP status or exception when it gives up.
function Save-FileStreaming {
  param([string]$Url, [string]$Path, [int]$Attempts = 3, [int]$TimeoutSeconds = 3600)
  # Synchronous HttpWebRequest, never HttpClient: .GetAwaiter().GetResult() deadlocked
  # under pwsh and a hung download is the same defect as the buffering this replaced.
  try { [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12 } catch { }
  for ($attempt = 1; $attempt -le $Attempts; $attempt++) {
    $resp = $null; $in = $null; $out = $null
    try {
      $req = [System.Net.HttpWebRequest]::Create($Url)
      $req.Timeout = [int]([Math]::Min(120, $TimeoutSeconds) * 1000)
      $req.ReadWriteTimeout = [int]([Math]::Min(300, $TimeoutSeconds) * 1000)
      $req.UserAgent = 'gpn-installer'
      $resp = $req.GetResponse()
      $total = [int64]$resp.ContentLength
      $in  = $resp.GetResponseStream()
      $out = [System.IO.File]::Create($Path)
      $buf = New-Object byte[] 1048576
      $done = [int64]0
      while (($n = $in.Read($buf, 0, $buf.Length)) -gt 0) { $out.Write($buf, 0, $n); $done += $n }
      $out.Close(); $out = $null
      $in.Close();  $in = $null
      if ($total -gt 0 -and $done -ne $total) { throw "short read: $done of $total bytes" }
      return $true
    } catch {
      $why = $_.Exception.Message
      try { if ($_.Exception.Response) { $why = "HTTP $([int]$_.Exception.Response.StatusCode) $why" } } catch { }
      if ($out) { try { $out.Close() } catch { } }
      if ($in)  { try { $in.Dispose() } catch { } }
      if ($resp) { try { $resp.Close() } catch { } }
      Remove-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
      if ($attempt -lt $Attempts) { Warn "download attempt $attempt/$Attempts failed: $why -- retrying in 5s"; Start-Sleep -Seconds 5 }
      else { Warn "download FAILED after $Attempts attempt(s): $Url -- $why" }
    }
  }
  return $false
}

# All schtasks calls go through here: stderr is swallowed, rc returned.
# schtasks messages are the only explanation we get for a failure, so keep them.
# Discarding this output is why "rc=1" was undiagnosable on box 3 and on the
# fresh Windows box (2026-11-03/04): "Access is denied" and "cannot find the
# file specified" are the same number otherwise.
$script:LastSchtasksOutput = ''
function Invoke-Schtasks {
  param([string[]]$Args1)
  $script:LastSchtasksOutput = ((& schtasks @Args1 2>&1) | Out-String).Trim()
  return $LASTEXITCODE
}

# One place for "mutate the machine": honours -WhatIf everywhere.
function Invoke-Step {
  param([string]$Description, [scriptblock]$Action)
  if ($WhatIf) { Write-Host "[whatif] $Description" -ForegroundColor Cyan; return }
  & $Action
}

# ------------------------------------------------------------ detached start --
# Start the node with NO console of its own.
#
# 2026-11-04, box 1: `Start-Process -WindowStyle Hidden` still gives the child a
# console, and it is the SAME console as the installer's. When that window
# closed, Windows sent CTRL_CLOSE_EVENT to every attached process: the node and
# both children died together with 0xC000013A (=
# -1073741510) after mining for 35 minutes. Hidden is not detached.
#
# 2026-11-16: Win32_Process.Create has no console to inherit, but it still put a
# console window on the desktop when this ran from the user's interactive
# session, which is what the owner saw. Both paths now go through
# hidden-launch.vbs (wscript + window style 0), so the node has a hidden console
# and no visible window, whichever way it is started.
function Start-NodeDetached {
  param([string]$Command = '', [string]$WorkDir = '')
  if (-not $WorkDir) { $WorkDir = $InstallDir }
  $hidden = Join-Path $WorkDir 'hidden-launch.vbs'
  if (-not (Test-Path -LiteralPath $hidden)) { $hidden = $HiddenLaunch }
  try {
    $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
      CommandLine      = "wscript.exe `"$hidden`""
      CurrentDirectory = $WorkDir
    } -ErrorAction Stop
    if ($r -and [int]$r.ReturnValue -eq 0) {
      Say "node started detached, hidden (wscript, pid $($r.ProcessId))"
      return 'cim'
    }
    Warn "Win32_Process.Create returned $($r.ReturnValue) -- falling back to Start-Process"
  } catch {
    Warn "CIM/WMI is unavailable ($($_.Exception.Message)) -- falling back to Start-Process"
  }
  # Last resort: still the hidden launcher, so the node gets no visible window;
  # wscript itself is a GUI host and has none either.
  Start-Process -FilePath 'wscript.exe' -ArgumentList "`"$hidden`"" -WorkingDirectory $WorkDir -WindowStyle Hidden
  Say 'node started via wscript hidden launcher (fallback path)'
  return 'start-process'
}

function Test-Ollama {
  try {
    Invoke-RestMethod 'http://127.0.0.1:11434/api/tags' -TimeoutSec 3 | Out-Null
    return $true
  } catch { return $false }
}

function Wait-Ollama {
  param([int]$Seconds = 60)
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    if (Test-Ollama) { return $true }
    Start-Sleep -Seconds 2
  }
  return $false
}

# ---------------------------------------------------------------- uninstall --
function Invoke-Uninstall {
  Say "removing GPN autostart (chain data and wallet are NOT touched)"

  foreach ($tn in @($NodeTask, $OllamaTask, $UpdateTask)) {
    $rc = Invoke-Schtasks @('/Query', '/TN', $tn)
    if ($rc -ne 0) { Say "task $tn not present"; continue }

    Invoke-Step "schtasks /End /TN $tn" { [void](Invoke-Schtasks @('/End', '/TN', $tn)) }
    Invoke-Step "schtasks /Delete /TN $tn /F" {
      $rc = Invoke-Schtasks @('/Delete', '/TN', $tn, '/F')
      if ($rc -ne 0) { Warn "could not delete task $tn (rc=$rc)" }
    }
    Say "removed task $tn"
  }

  # The auto-update wrapper is ours; the log is not (it explains the last cycle
  # to whoever is debugging the box, so it stays).
  Invoke-Step "remove $UpdateScript" {
    if (Test-Path $UpdateScript) { Remove-Item -Force $UpdateScript }
    if (Test-Path $UpdateLock) { Remove-Item -Force $UpdateLock }
    if (Test-Path $HiddenUpdate) { Remove-Item -Force $HiddenUpdate }
  }
  Say 'removed the auto-update wrapper (update.log is kept for diagnosis)'
  # #208: the two inbound rules are ours; leaving them behind would keep a hole
  # open for a program that no longer exists on this machine.
  Invoke-Step 'remove the GPN inbound firewall rules' {
    # #208/#352: every 'GPN node (...)' rule is ours (one per spawned binary
    # plus the 30333 port); leaving any behind would keep a hole open for a
    # program that no longer exists on this machine.
    $ours = @()
    try { $ours = @(Get-NetFirewallRule -DisplayName 'GPN node (*' -ErrorAction SilentlyContinue) } catch { }
    foreach ($n in $ours) {
      try { Remove-NetFirewallRule -DisplayName $n.DisplayName -ErrorAction Stop } catch { }
    }
    $fw = Join-Path $InstallDir 'fix-firewall.ps1'
    if (Test-Path $fw) { Remove-Item -Force $fw }
  }

  # Ollama's OWN autostart (installed by Ollama itself) is deliberately left
  # alone: deleting it would change a component we did not install.
  Say "left in place: ollama's own autostart entry (if any), $DataDir, and the wallet"
  Write-Host ''
  Write-Host "Your node will no longer start automatically."
  Write-Host "Your data and wallet are untouched:"
  Write-Host "  chain DB + keystore: $(Join-Path $DataDir 'keystore.json')  (this is your money -- back it up)"
  Write-Host "  binaries:            $BinDir"
  Write-Host "Start the node by hand any time:  `"$NodeCmd`"  (or double-click start-gpn.cmd for the startup summary)"
  return
}

# ------------------------------------------------------- ollama autostart ----
function Find-ExistingOllamaAutostart {
  foreach ($k in @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
                   'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run')) {
    try {
      $p = Get-ItemProperty -Path $k -ErrorAction Stop
      if ($p.PSObject.Properties.Name -match '^(?i)ollama') { return "Run key $k" }
    } catch { }
  }
  $startup = [Environment]::GetFolderPath('Startup')
  if ($startup -and (Test-Path (Join-Path $startup 'Ollama.lnk'))) { return 'Startup folder shortcut' }
  try {
    if (Get-ScheduledTask -TaskName 'Ollama' -ErrorAction Stop) { return 'scheduled task Ollama' }
  } catch { }
  return $null
}

function Register-OllamaAutostart {
  $existing = Find-ExistingOllamaAutostart
  if ($existing) {
    # Do not stack a second autostart on top of the one the Ollama installer
    # already created -- two `ollama serve` at logon fight over :11434.
    Say "ollama already starts automatically ($existing) -- not adding a duplicate entry"
    return 'existing'
  }
  $state = Invoke-Step "schtasks /Create /TN $OllamaTask /TR `"cmd /c ollama serve`" /SC ONLOGON /F" {
    $rc = Invoke-Schtasks @('/Create', '/TN', $OllamaTask, '/TR', 'cmd /c ollama serve', '/SC', 'ONLOGON', '/F')
    if ($rc -ne 0) { return 'failed' }
    return 'created'
  }
  if ($state -eq 'created') {
    Say "ollama autostart registered (task $OllamaTask)"
  } elseif ($state -eq 'failed') {
    Warn "$OllamaTask could not be registered -- ollama may not be running after a reboot, and the node will refuse to start"
  }
  return $(if ($state) { $state } else { 'whatif' })
}

# ---------------------------------------------------------------- launcher ---
# Static template (single-quoted here-string, no interpolation) so CI can
# text-assert it the same way it asserts the workflow's launcher. Placeholders
# are replaced at write time.
$LauncherTemplate = @'
@echo off
REM ============================================================================
REM  GPN node launcher -- generated by install.ps1. Re-run install.ps1 to
REM  regenerate; edits here are overwritten.
REM
REM  A GPN node is ALWAYS both a miner and an AI provider. This starts the
REM  single-node supervisor gpn_node.exe, which brings up the chain node/miner,
REM  the provider heartbeat and the AI claim/infer loop together.
REM
REM  TWO MODES -- this is what makes "close the window" safe:
REM    start-node.cmd          user entry. Starts the node in the BACKGROUND
REM                            (via the GPN-Node task, or Win32_Process.Create
REM                            when there is no task), prints a one-time startup
REM                            summary and stays open. Closing that window does
REM                            NOT stop the node.
REM    start-node.cmd --task   the worker the hidden launcher (hidden-launch.vbs)
REM                            starts for the GPN-Node task. It runs the
REM                            supervisor in the foreground of a HIDDEN console:
REM                            wscript gives the task no console at all, so there
REM                            is no window to see and none to close.
REM ============================================================================
if /I "%~1"=="--task" goto :gpn_worker
if exist "%~dp0start-gpn.cmd" (
  call "%~dp0start-gpn.cmd"
  exit /b
)
:gpn_worker
setlocal
set "GPN_CHAIN=testnet"
REM --- data folder (chain DB + wallet live here) ------------------------------
set "GPN_BASE_PATH=__INSTALL_DIR__\data"
if not exist "%GPN_BASE_PATH%" mkdir "%GPN_BASE_PATH%" >nul 2>&1
REM --- money identity: created ON THIS MACHINE, never baked in ---------------
set "GPN_SIGNER="
set "GPN_ACCOUNT="
set "GPN_SIGNER_FILE=%GPN_BASE_PATH%\keystore.json"
REM --- access point this node polls for AI work ------------------------------
set "GPN_AP_URL=__AP_URL__"
REM --- canonical bootstrap peers --------------------------------------------
set "GPN_BOOTNODES=__BOOTNODES__"
REM --- reserved peers: always re-dialled, unlike a plain bootnode -----------
REM 2026-11-06: two boxes stayed disconnected for 40 min after the seed host
REM restarted. Bootnodes are dialled at start and then retried on a slow
REM backoff; a reserved peer keeps a slot and is re-dialled aggressively, so
REM "always reconnect to the seed" is enforced instead of hoped for.
set "GPN_RESERVED_PEERS=__BOOTNODES__"
REM --- local dashboard (loopback only): http://127.0.0.1:8099 ----------------
set "GPN_GUI=1"
REM --- where to look: the console only prints failures; the dashboard is live ---
echo [gpn] dashboard: http://127.0.0.1:8099   (status, models, peers, jobs -- keep this open)

set "GPN_OLLAMA=http://127.0.0.1:11434"
REM --- which binaries to run ------------------------------------------------
REM  The updater installs a complete version tree under data\update\versions
REM  and flips the `current` junction to select one. Run THAT supervisor when it
REM  is there: Windows locks a running .exe, so "copy the new build over bin" is
REM  exactly the step that cannot work while the node is up (box 3, 2026-11-14:
REM  0.3.46 staged and verified while 0.3.45 kept running for 8 h). Selecting a
REM  directory through the junction needs no locked-file write at all.
REM  bin\ stays as the fallback for a first install or a broken link.
set "GPN_BIN=__INSTALL_DIR__\data\update\current"
if not exist "%GPN_BIN%\gpn_node.exe" set "GPN_BIN=__INSTALL_DIR__\bin"

REM --- FAIL FAST if the log cannot be opened (row 291) ----------------------
REM  A supervisor killed without running its shutdown code (schtasks /End,
REM  Task Manager, an OOM kill) used to leave its provider children alive. They
REM  keep this log open, so the NEXT start died on its own `>> node.log`
REM  redirect -- with LastTaskResult 0, i.e. the node was down and the machine
REM  reported success (box 1, 2026-11-27 00:35 PT).
REM  Probe by opening the file with NO sharing (exactly what the orphan holds),
REM  before doing any work, and exit non-zero with the holders named. 78 =
REM  'cannot start: log is locked', the same shape as the other start-path
REM  refusals.
REM  PowerShell, not `type nul >> log`: cmd does NOT set ERRORLEVEL when a
REM  redirect cannot open its file -- verified on box 1, 2026-11-27 -- so the old
REM  worker printed the error and carried on to exit 0. A cmd-side probe cannot
REM  be trusted to fail.
powershell -NoProfile -ExecutionPolicy Bypass -Command "try { $s = [IO.File]::Open('__LOG__', [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::None); $s.Close(); exit 0 } catch { exit 1 }" >nul 2>&1
if errorlevel 1 goto :log_locked
REM  Rotate HERE, before the `>> __LOG__` redirect takes the handle (row 317).
REM  That redirect is opened with a share mode that denies write, so the
REM  supervisor cannot trim the file it writes into -- measured on box 1
REM  2026-11-29: 536 MB on disk against an 8 MiB cap, trim refused every minute.
REM  The probe above just proved the file is free, so this is the one place a
REM  rotation can happen. One previous file is kept (2 x cap on disk, not a disk).
powershell -NoProfile -ExecutionPolicy Bypass -Command "$c=8388608; $p='__LOG__'; if ((Test-Path $p) -and ((Get-Item $p).Length -gt $c)) { $o=$p+'.1'; if (Test-Path $o) { Remove-Item -Force $o }; Move-Item -Force $p $o }" >nul 2>&1

REM --- per-machine node identity (a shared key makes boxes collide) ----------
REM  NO cmd-side probing. `if not exist` reported a present, readable, unlocked
REM  key as MISSING on box 2 (2026-11-06) and the launcher then blamed the
REM  identity; the same file answered EXISTS minutes later. The binary opens the
REM  file, so it is the only thing that can answer honestly.
set "GPN_NODE_KEY="
if not defined USERPROFILE set "USERPROFILE=%HOMEDRIVE%%HOMEPATH%"
set "GPN_NODE_KEY_FILE=%USERPROFILE%\.gpn\node-key"
set "KEYRC=1"
"%GPN_BIN%\gpn_node.exe" --ensure-node-key --file "%GPN_NODE_KEY_FILE%"
set "KEYRC=%ERRORLEVEL%"
if not "%KEYRC%"=="0" (
  echo [gpn] ERROR: no usable node identity -- the line above says why.
  powershell -NoProfile -ExecutionPolicy Bypass -File "__REPORT__" -ExitCode %KEYRC% -Log "__LOG__"
  exit /b %KEYRC%
)

REM --- ollama is REQUIRED: gpn_node exits 69 without it ----------------------
powershell -NoProfile -Command "try { Invoke-RestMethod 'http://127.0.0.1:11434/api/tags' -TimeoutSec 3 | Out-Null } catch { Start-Process ollama -ArgumentList 'serve' -WindowStyle Hidden }"

REM --- money identity: create once, then NEVER replace -----------------------
"%GPN_BIN%\gpn_node.exe" --ensure-wallet
if errorlevel 1 (
  set "WRC=%ERRORLEVEL%"
  echo [gpn] ERROR: could not set up this machine's wallet - the node will NOT start.
  echo [gpn] ERROR: fix the keystore at %GPN_SIGNER_FILE%, or delete it on purpose to mine for a new account.
  powershell -NoProfile -ExecutionPolicy Bypass -File "__REPORT__" -ExitCode %WRC% -Log "__LOG__"
  exit /b %WRC%
)

REM --- run the supervisor; on failure SHOW the reason, then retry ------------
REM  A scheduled task runs HIDDEN, so a message box is the only channel the
REM  operator actually sees. report-exit.ps1 reads ~/.gpn/last-exit.json, writes
REM  the same text to the log, and stops this loop after the SAME failure 3
REM  times in 10 minutes (an endless restart loop is its own silent failure).
:run
REM  Run the node DIRECTLY -- no PowerShell wrapper, no pipeline.
REM  The old wrapper (powershell, piping through a file-teeing cmdlet) exited 1
REM  BEFORE the node starts whenever the launcher is spawned without a console
REM  (installer's Win32_Process.Create, scheduled task), and the operator then
REM  sees only "the node exited 1 without writing a reason" -- the node never
REM  ran. Reported on box 4, 2026-11-05: identical command works from an
REM  interactive shell, fails when detached.
"%GPN_BIN%\gpn_node.exe" >> "__LOG__" 2>&1
set "RC=%ERRORLEVEL%"
if "%RC%"=="0" goto :done
powershell -NoProfile -ExecutionPolicy Bypass -File "__REPORT__" -ExitCode %RC% -Log "__LOG__"
if errorlevel 3 (
  echo [gpn] crash loop detected -- not restarting. The reason is in __LOG__ and in the message box.
  goto :done
)
echo [gpn] node stopped (exit %RC%); retrying in 10s...
ping -n 11 127.0.0.1 >nul 2>&1
goto :run
:done
REM --- a worker that exits without a live supervisor FAILED (row 291) -------
REM  Falling off the end of this script left cmd's errorlevel at whatever the
REM  last command set, so `hidden-launch.vbs` returned 0 and Task Scheduler
REM  logged success while no gpn_node.exe was running. Say what happened and
REM  report a failure instead.
set "FINALRC=%RC%"
tasklist /FI "IMAGENAME eq gpn_node.exe" /NH 2>nul | find /I "gpn_node.exe" >nul
if errorlevel 1 (
  echo [gpn] ERROR: this worker is exiting and NO gpn_node.exe is running -- the node is DOWN.
  echo [gpn] ERROR: the reason is above, and in __LOG__.
  if "%FINALRC%"=="0" set "FINALRC=79"
)
exit /b %FINALRC%

:log_locked
echo [gpn] ERROR: the node log cannot be opened: __LOG__
echo [gpn] ERROR: another process is holding it -- almost always provider children left
REM  `schtasks /End` and Task Manager kill the supervisor but not its children;
REM  that is the case this message exists for.
echo [gpn] ERROR: behind by a supervisor that was killed (schtasks /End, Task Manager, a crash).
echo [gpn] ERROR: the node did NOT start.
echo [gpn] next step: run  "%GPN_BIN%\gpn_node.exe" --stop  to kill the recorded tree, then start again.
echo [gpn]          If it says "no supervisor.lock", add --force to sweep every gpn* process by name.
echo [gpn] holders:
powershell -NoProfile -ExecutionPolicy Bypass -Command "Get-Process gpn_node,gpn_llm_provider,gpn_diffusion_provider,gpn_ml_provider,gpn_finetune_provider,gpn_provider_status -ErrorAction SilentlyContinue | Select-Object ProcessName,Id,StartTime | Format-Table -AutoSize | Out-String -Width 120"
exit /b 78
'@

# ------------------------------------------------------- hidden launcher ---
# The GPN-Node task must run the node with NO console window. It used to run
# `cmd /c C:\gpn\start-node.cmd --task` directly: Task Scheduler owns that
# console, so the node's stdout appeared in a window the user could see, and
# closing that window killed the node (exit -1073741510 = STATUS_CONTROL_C_EXIT,
# 'console-closed').
#
# wscript.exe is a GUI-subsystem host: Task Scheduler gives it no console at all.
# WScript.Shell.Run(..., 0, True) then starts the worker with a HIDDEN console,
# so there is no window to close -- and no admin rights, stored password or S4U
# logon type is involved (a hidden task is still an ordinary ONLOGON task run
# with the interactive token).
#
# Wait = True is deliberate: wscript stays alive for as long as the node runs, so
#   * MultipleInstances=IgnoreNew still prevents a second /Run from forking a
#     second supervisor onto the same ports + chain DB, and
#   * `schtasks /End /TN GPN-Node` still has a task process to end.
# The node's stdout/stderr are unaffected: start-node.cmd still redirects them to
# node.log itself, so a hidden console loses nothing.
$HiddenLaunchTemplate = @'
' hidden-launch.vbs -- generated by install.ps1; do not hand-edit.
' Runs the GPN node worker with NO console window (window style 0 = hidden).
' Task Scheduler gives wscript.exe no console, so nothing of the node is visible
' and there is no window whose close could kill it.
Option Explicit
Dim fso, sh, q, here, worker, wmi, procs, proc, mine, rc
Set fso = CreateObject("Scripting.FileSystemObject")
Set sh  = CreateObject("WScript.Shell")
q = Chr(34)
here = fso.GetParentFolderName(WScript.ScriptFullName)

' One supervisor only, PER INSTALL: an /End can leave a node behind, and a second
' /Run would then put two supervisors on the same ports and the same chain
' database. The test is the supervisor's own path, not its name: a second node
' installed elsewhere on the same machine is not our collision (and a bare
' name check made this file refuse to run in any test directory on a box whose
' production node was up).
mine = False
Set wmi = GetObject("winmgmts:\\.\root\cimv2")
Set procs = wmi.ExecQuery("SELECT ProcessId, ExecutablePath FROM Win32_Process WHERE Name='gpn_node.exe'")
For Each proc In procs
  If IsNull(proc.ExecutablePath) Then
    ' Cannot see the path (another user's process): keep the old, safe guess.
    mine = True
  ElseIf LCase(Left(proc.ExecutablePath, Len(here))) = LCase(here) Then
    mine = True
  End If
Next
If mine Then WScript.Quit 0

worker = "cmd /c " & q & q & here & "\start-node.cmd" & q & " --task" & q
' 0 = hidden, True = wait (keeps this task instance alive while the node runs).
rc = sh.Run(worker, 0, True)
' PROPAGATE the worker's exit code (row 291). Without this, wscript exited 0 no
' matter what the worker did, so Task Scheduler logged LastTaskResult 0 for a
' start that produced no node at all (box 1, 2026-11-27 00:35 PT).
WScript.Quit rc
'@

function Write-HiddenLaunch {
  Invoke-Step "write $HiddenLaunch" {
    Set-Content -Path $HiddenLaunch -Value $HiddenLaunchTemplate -Encoding ascii
  }
  Say "hidden launcher written: $HiddenLaunch"
}

# Row 421 (2026-12-14): GPN-Update ran `powershell.exe -File update-and-restart.ps1`
# directly, and a console host registered with Task Scheduler opens a visible
# PowerShell window on the desktop every hour. The node already went through
# hidden-launch.vbs + wscript; the updater gets the same treatment: the task
# XML runs wscript.exe hidden-update.vbs, which starts the wrapper with window
# style 0 and waits for it.
$HiddenUpdateTemplate = @'
' hidden-update.vbs -- generated by install.ps1; do not hand-edit.
' Runs the GPN hourly update wrapper with NO console window (window style 0).
' Task Scheduler gives wscript.exe no console, so the hourly manifest check is
' silent instead of flashing a PowerShell window on the desktop (row 421).
Option Explicit
Dim fso, sh, q, here, script, rc
Set fso = CreateObject("Scripting.FileSystemObject")
Set sh  = CreateObject("WScript.Shell")
q = Chr(34)
here = fso.GetParentFolderName(WScript.ScriptFullName)
script = here & "\update-and-restart.ps1"
' 0 = hidden, True = wait; propagate the wrapper's exit code to Task Scheduler.
rc = sh.Run("powershell.exe -NoProfile -ExecutionPolicy Bypass -File " & q & script & q, 0, True)
WScript.Quit rc
'@

function Write-HiddenUpdate {
  Invoke-Step "write $HiddenUpdate" {
    Set-Content -Path $HiddenUpdate -Value $HiddenUpdateTemplate -Encoding ascii
  }
  Say "hidden update launcher written: $HiddenUpdate"
}

function Write-Launcher {
  $text = $LauncherTemplate
  $text = $text.Replace('__INSTALL_DIR__', $InstallDir)
  $text = $text.Replace('__KEYFILE__', (Join-Path $env:USERPROFILE '.gpn\node-key'))
  $text = $text.Replace('__AP_URL__', $ApUrl)
  $text = $text.Replace('__BOOTNODES__', (Add-SameSubnetBootnode $Boots))
  $text = $text.Replace('__LOG__', $NodeLog)
  $text = $text.Replace('__REPORT__', $ReportScript)
  Invoke-Step "write $NodeCmd" {
    Set-Content -Path $NodeCmd -Value $text -Encoding ascii
  }
  Say "launcher written: $NodeCmd"
  return $text
}

# ------------------------------------------------ start + startup summary --
# The user-facing half of the launcher. It does two things and then gets out of
# the way:
#   1. make sure the node is running in the BACKGROUND (GPN-Node task first,
#      Win32_Process.Create second, hidden Start-Process last), and
#   2. print a one-time startup summary -- running binary + version, paths,
#      chain, wallet, key presence, ollama, peers/head, the dashboard URL and
#      the log path -- then idle until the user closes the window.
#
# It NEVER polls, refreshes or re-prints: the live view is the dashboard. And it
# never ties the node's lifetime to this window: the node is a task child or a
# WMI child, never a child of this process.
#
# Everything here is best effort with short timeouts. A node that has not
# answered yet must not stop the summary from being printed (owner rule,
# 2026-11-15), and nothing here ever reads key material -- only whether the key
# file exists.
$StartGpnPs1Template = @'
# start-gpn.ps1 -- generated by install.ps1; do not hand-edit.
#
# Starts GPN in the BACKGROUND and prints a one-time startup summary. Closing
# this window does NOT stop the node: it is started through the GPN-Node
# scheduled task, or Win32_Process.Create (which has no console to inherit) --
# never as a child of this console. Nothing here polls or refreshes; the live
# status view is http://127.0.0.1:8099.
param([switch]$NoWait)

$ErrorActionPreference = 'SilentlyContinue'
$InstallDir = '__INSTALL_DIR__'
$NodeCmd    = Join-Path $InstallDir 'start-node.cmd'
$LogPath    = Join-Path $InstallDir 'node.log'
$DataDir    = Join-Path $InstallDir 'data'
$Dashboard  = 'http://127.0.0.1:8099'
$RpcUrl     = 'http://127.0.0.1:9944'
$TaskName   = 'GPN-Node'
$OutFile    = Join-Path $InstallDir 'startup-summary.txt'

function Get-NodeProcess {
  @(Get-Process -Name 'gpn_node','gpn-node' -ErrorAction SilentlyContinue) | Select-Object -First 1
}

function Invoke-Rpc([string]$Method) {
  $body = '{"jsonrpc":"2.0","id":1,"method":"' + $Method + '","params":[]}'
  try { return (Invoke-RestMethod -Uri $RpcUrl -Method Post -Body $body -ContentType 'application/json' -TimeoutSec 2) } catch { return $null }
}

Write-Host ''
Write-Host '  Starting GPN in the background...' -ForegroundColor Cyan

$wasRunning = [bool](Get-NodeProcess)
if (-not $wasRunning) {
  # Task first: a task-owned node has no console to lose and can still be
  # stopped with `schtasks /End` for an update.
  $rc = 1
  $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
  if ($task) {
    & schtasks /Run /TN $TaskName 2>&1 | Out-Null
    $rc = $LASTEXITCODE
  }
  # Every fallback goes through the hidden launcher too: Win32_Process.Create and
  # Start-Process both hand a console app a console window when the caller is the
  # user's interactive session, which is the whole problem this solves.
  $hidden = Join-Path $InstallDir 'hidden-launch.vbs'
  if ($rc -ne 0) {
    try {
      $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
        CommandLine      = "wscript.exe `"$hidden`""
        CurrentDirectory = $InstallDir
      } -ErrorAction Stop
      if ($r -and [int]$r.ReturnValue -eq 0) { $rc = 0 }
    } catch { }
  }
  if ($rc -ne 0) {
    Start-Process -FilePath 'wscript.exe' -ArgumentList "`"$hidden`"" -WorkingDirectory $InstallDir -WindowStyle Hidden
  }
}

# Bounded wait: give the node a chance to answer so peers/head/chain are real
# numbers, whether it was already starting or we just launched it. Deliberately
# short and never fatal -- the summary prints even when nothing answers yet.
if (-not (Invoke-Rpc 'system_health')) {
  $deadline = (Get-Date).AddSeconds(20)
  while ((Get-Date) -lt $deadline) {
    if (Invoke-Rpc 'system_health') { break }
    Start-Sleep -Seconds 1
  }
}

# ---- what is actually running ----------------------------------------------
$proc     = Get-NodeProcess
$procPath = if ($proc) { $proc.Path } else { 'not running' }

# Version of the RUNNING binary (from its process path, never from bin\).
$version = ''
if ($proc -and $proc.Path) {
  $vi = (Get-Item -LiteralPath $proc.Path -ErrorAction SilentlyContinue).VersionInfo
  if ($vi) { $version = [string]$vi.ProductVersion; if (-not $version) { $version = [string]$vi.FileVersion } }
}
if (-not $version) {
  $v = Invoke-Rpc 'system_version'
  if ($v -and $v.result) { $version = [string]$v.result }
}
if (-not $version -and $procPath -ne 'not running') {
  # ...\data\update\current\gpn_node.exe -> resolve `current` -> ...\versions\0.3.47
  $dir = Split-Path -Parent $procPath
  $t = @((Get-Item -LiteralPath $dir -Force -ErrorAction SilentlyContinue).Target) | Select-Object -First 1
  if ($t) { $version = Split-Path -Leaf ([string]$t) }
}
if (-not $version) { $version = 'unknown' }

$chain = ''
$c = Invoke-Rpc 'system_chain'
if ($c -and $c.result) { $chain = [string]$c.result }
if (-not $chain) { $chain = 'unknown' }

# Wallet account comes from the node's own status document. It is a public
# address; nothing secret is ever printed.
$account = ''
$s = $null
try {
  $s = Invoke-RestMethod -Uri "$Dashboard/api/status" -TimeoutSec 2
  if ($s.account) { $account = [string]$s.account }
} catch { }
if (-not $account) { $account = 'not reported yet' }
if ($chain -eq 'unknown' -and $s -and $s.chain) { $chain = [string]$s.chain }

$peers = 'n/a'
$h = Invoke-Rpc 'system_health'
if ($h -and $h.result -and $null -ne $h.result.peers) { $peers = [string]$h.result.peers }

$head = 'n/a'
$hd = Invoke-Rpc 'chain_getHeader'
if ($hd -and $hd.result -and $hd.result.number) {
  try { $head = [string][Convert]::ToInt64(($hd.result.number -replace '^0x',''), 16) } catch { }
}

$keyFile  = Join-Path $env:USERPROFILE '.gpn\node-key'
$keyState = if (Test-Path $keyFile) { 'present' } else { 'MISSING' }

$ollama = 'not reachable'
try { Invoke-RestMethod 'http://127.0.0.1:11434/api/tags' -TimeoutSec 2 | Out-Null; $ollama = 'reachable' } catch { }

# #203: is this box waiting on a failed update? The updater's ledger is the
# authority, and the same line it logs is shown here so "why is it still on the
# old version?" has an answer at the console, not only in update.log. Deliberately
# silent (empty line) when the last attempt succeeded, so a healthy box's summary
# is unchanged.
$updateLine = ''
$attemptFile = Join-Path $DataDir 'update\update-attempts.json'
if (Test-Path $attemptFile) {
  try {
    # The NEWEST record decides: a confirmed update written after a failure is
    # the truth, and must silence this line entirely.
    $rec = @(Get-Content -LiteralPath $attemptFile -Raw | ConvertFrom-Json).attempts |
      Sort-Object -Property at | Select-Object -Last 1
    if ($rec -and ($rec.outcome -in @('started','failed','rolled-back'))) {
      if ($rec.next_retry_at -and [int64]$rec.next_retry_at -gt [int64](Get-Date -UFormat %s)) {
        $whenUtc = ([datetimeoffset]::FromUnixTimeSeconds([int64]$rec.next_retry_at)).UtcDateTime.ToString('yyyy-MM-dd HH:mm:ss')
        $why = if ($rec.reason) { [string]$rec.reason } else { 'no reason recorded' }
        $updateLine = 'update declined until {0} UTC (last: {1})' -f $whenUtc, $why
      } else {
        $why = if ($rec.reason) { [string]$rec.reason } else { 'no reason recorded' }
        $updateLine = 'update retry due now for {0} (last: {1})' -f $rec.version, $why
      }
    }
  } catch { $updateLine = '' }
}

$lines = @(
  '',
  '  ============================================================',
  '    GPN is running in the background',
  '  ============================================================',
  ('    binary version : {0}' -f $version),
  ('    binary path    : {0}' -f $procPath),
  ('    base path      : {0}' -f $DataDir),
  ('    chain          : {0}' -f $chain),
  ('    wallet account : {0}' -f $account),
  ('    node key       : {0} ({1})' -f $keyState, $keyFile),
  ('    ollama         : {0}' -f $ollama),
  ('    peers          : {0}' -f $peers),
  ('    chain head     : {0}' -f $head)
)
if ($updateLine) { $lines += ('    update         : {0}' -f $updateLine) }
$lines += @(
  '',
  ('    Live status    : {0}' -f $Dashboard),
  ('    Log file       : {0}' -f $LogPath),
  '',
  '  Closing this window does NOT stop the node.',
  '  ============================================================',
  ''
)
foreach ($l in $lines) { Write-Host $l }
try { Set-Content -Path $OutFile -Value ($lines -join [Environment]::NewLine) -Encoding UTF8 } catch { }

Write-Host '  Press any key to close this window (the node keeps running).' -ForegroundColor Cyan
if (-not $NoWait) {
  try { [void][Console]::ReadKey($true) } catch { }
}
'@

$StartGpnCmdTemplate = @'
@echo off
title GPN - startup
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0start-gpn.ps1" %*
'@

function Write-StartGpn {
  $ps1 = Join-Path $InstallDir 'start-gpn.ps1'
  $cmd = Join-Path $InstallDir 'start-gpn.cmd'
  $psText = $StartGpnPs1Template.Replace('__INSTALL_DIR__', $InstallDir)
  Invoke-Step "write $ps1" { Set-Content -Path $ps1 -Value $psText -Encoding ascii }
  Invoke-Step "write $cmd" { Set-Content -Path $cmd -Value $StartGpnCmdTemplate -Encoding ascii }
  Say "startup summary written: $cmd"
}

# ---------------------------------------------------- exit reporting --------
# Generated next to start-node.cmd. It is the ONLY channel a hidden scheduled
# task has: a dialog the user sees, plus a line in node.log, plus the 3-strikes
# rule that stops an endless restart loop.
$ReportTemplate = @'
# report-exit.ps1 -- generated by install.ps1; explains WHY the node stopped.
param([int]$ExitCode = 1, [string]$Log = '', [string]$Note = '')
$ErrorActionPreference = 'SilentlyContinue'
$exitFile = Join-Path $env:USERPROFILE '.gpn\last-exit.json'

function Get-Reports {
  if (-not (Test-Path $exitFile)) { return @() }
  $out = @()
  foreach ($line in (Get-Content -Path $exitFile -Tail 32)) {
    if (-not $line.Trim()) { continue }
    try { $out += ($line | ConvertFrom-Json) } catch { }
  }
  return $out
}

$reports = Get-Reports
$last = $null
if ($reports.Count -gt 0) {
  $candidate = $reports[-1]
  if ([int]$candidate.code -eq $ExitCode) {
    $last = $candidate
  } elseif (([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [int]$candidate.ts_unix) -le 600) {
    # 2026-11-04: the supervisor can die (or be killed) right after a child
    # exits, so its own exit code is 1 even though the child's was 0xC000013A.
    # A record written in the last 10 minutes is still the reason.
    $last = $candidate
  }
}

# Only used when there is no record at all: the last lines of node.log. A
# dialog that says only "unknown" is a dead end.
$extra = ''
if (-not $Note -and -not $last) {
  if ($Log -and (Test-Path $Log)) {
    try {
      $tailLines = @(Get-Content -Path $Log -Tail 5 -ErrorAction Stop)
      if ($tailLines.Count -gt 0) {
        $extra = "`nlast log lines:`n"
        foreach ($l in $tailLines) {
          if ($l.Length -gt 200) { $l = $l.Substring(0, 200) + '...' }
          $extra = $extra + "  " + $l + "`n"
        }
      }
    } catch { }
  }
}

if ($Note) {
  # The auto-update wrapper reports through this same message box. Its failures
  # are not node exits, so they get their own kind and never join the node's
  # 3-strikes count (-Note is only supplied by update-and-restart.ps1).
  $kind   = 'update'
  $detail = $Note
  $fix    = "see $Log"
} elseif ($last) {
  $kind   = [string]$last.kind
  $detail = [string]$last.detail
  $fix    = [string]$last.remediation
} else {
  # A loader failure (0xC0000135) never reaches the program: no entry exists.
  # Map the status we were given, and record a synthetic entry so 3-strikes
  # detection works for this case too.
  switch ("$ExitCode") {
    '-1073741515' {
      $kind='vc-runtime'
      $detail='missing Visual C++ runtime (0xC0000135) - the node cannot even load, so it printed nothing'
      $fix='download https://aka.ms/vs/17/release/vc_redist.x64.exe and run it (or: winget install --id Microsoft.VCRedist.2015+.x64 -e)'
    }
    '3221225781' {
      $kind='vc-runtime'
      $detail='missing Visual C++ runtime (0xC0000135) - the node cannot even load, so it printed nothing'
      $fix='download https://aka.ms/vs/17/release/vc_redist.x64.exe and run it (or: winget install --id Microsoft.VCRedist.2015+.x64 -e)'
    }
    '69' { $kind='no-ollama'; $detail='ollama is required and was not reachable'; $fix='gpn_node.exe --setup' }
    '78' { $kind='not-dialable'; $detail='the node could not prove it is inbound-reachable'; $fix='forward TCP 30333, or set GPN_REQUIRE_BACKBONE=0' }
    '3'  { $kind='corrupt-key'; $detail='the wallet keystore is unusable'; $fix='restore the keystore from backup, then run gpn_node.exe --ensure-wallet' }
    '-1073741510' {
      $kind='console-closed'
      $detail='the console this node was started from was closed'
      $fix='start it detached (the installer does this) or run it as a scheduled task'
    }
    '3221225786' {
      $kind='console-closed'
      $detail='the console this node was started from was closed'
      $fix='start it detached (the installer does this) or run it as a scheduled task'
    }
    # #235: loader/teardown statuses mean the ENVIRONMENT refused the image.
    # Naming them here is what lets the updater defer instead of rolling back.
    '-1073741205' { $kind='session-closing'; $detail='the window station or session was closing (0xC000026B STATUS_DLL_INIT_FAILED_LOGOFF) - the machine refused to load the process'; $fix='nothing to fix in the build; the next cycle starts normally once the session is back' }
    '3221226091'  { $kind='session-closing'; $detail='the window station or session was closing (0xC000026B STATUS_DLL_INIT_FAILED_LOGOFF) - the machine refused to load the process'; $fix='nothing to fix in the build; the next cycle starts normally once the session is back' }
    '-1073741502' { $kind='dll-init-failed'; $detail='a DLL could not be initialised (0xC0000142 STATUS_DLL_INIT_FAILED) - the loader refused the image'; $fix='nothing to fix in the build; retry once the session is back' }
    '3221225794'  { $kind='dll-init-failed'; $detail='a DLL could not be initialised (0xC0000142 STATUS_DLL_INIT_FAILED) - the loader refused the image'; $fix='nothing to fix in the build; retry once the session is back' }
    '-1073741819' { $kind='load-access-violation'; $detail='an access violation at load (0xC0000005) - the build itself is the suspect'; $fix='report it; this one is not an environment refusal' }
    '3221225477'  { $kind='load-access-violation'; $detail='an access violation at load (0xC0000005) - the build itself is the suspect'; $fix='report it; this one is not an environment refusal' }
    default {
      $kind='unknown'
      $detail="the node exited $ExitCode without writing a reason"
      $fix='run: C:\gpn\bin\gpn_node.exe --diagnose'
    }
  }
  $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
  $entry = [ordered]@{
    ts=(Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    ts_unix=$now; code=$ExitCode; kind=$kind; detail=$detail
    remediation=$fix; version='launcher'; os='windows'; pid=0
  }
  try {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $exitFile) | Out-Null
    Add-Content -Path $exitFile -Value (($entry | ConvertTo-Json -Compress))
  } catch { }
  $reports = Get-Reports
}

$text = @"
GPN node stopped
  reason : $kind (exit $ExitCode)
  found  : $detail
  fix    : $fix
  log    : $Log
$extra
"@
if ($Note) {
  $text = @"
GPN update failed
  reason : $detail
  fix    : update by hand: C:\gpn\bin\gpn_update.exe --apply
  log    : $Log
"@
}
if ($Log) { Add-Content -Path $Log -Value $text }

# 3 strikes in 10 minutes -> stop restarting. A crash loop that restarts forever
# is its own silent failure.
$cutoff = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - 600
$same = @($reports | Where-Object { $_.kind -eq $kind -and [int]$_.ts_unix -ge $cutoff })
# A dialog is a courtesy, not a gate. On a box nobody is sitting at, a modal
# MessageBox never returns, so the process that called us (and any lock it holds)
# leaks for ever. Show it in a job and give up after the timeout: the answer is
# already in the log, which is what an operator reads anyway.
function Show-Box {
  param([string]$Body, [string]$Title)
  try {
    $job = Start-Job -ScriptBlock {
      param($t, $ti)
      Add-Type -AssemblyName System.Windows.Forms
      [System.Windows.Forms.MessageBox]::Show($t, $ti, 'OK', 'Error') | Out-Null
    } -ArgumentList $Body, $Title
    if (-not (Wait-Job $job -Timeout 120)) { Stop-Job $job -ErrorAction SilentlyContinue }
    Remove-Job $job -Force -ErrorAction SilentlyContinue
  } catch { }
}

if ($same.Count -ge 3) {
  $loopText = "$text`nThe SAME failure happened $($same.Count) times in 10 minutes - NOT restarting. Fix the reason above, then start GPN-Node again (schtasks /Run /TN GPN-Node)."
  if ($Log) { Add-Content -Path $Log -Value $loopText }
  Show-Box $loopText 'GPN node: crash loop'
  exit 3
}

Show-Box $text 'GPN node stopped'
exit 0
'@

function Write-ReportScript {
  Invoke-Step "write $ReportScript" {
    Set-Content -Path $ReportScript -Value $ReportTemplate -Encoding ascii
  }
  Say "exit reporter written: $ReportScript"
}

# ------------------------------------------------- auto-update (GPN-Update) ---
# Windows equivalent of the Linux gpn-update.timer. Why the wrapper exists at
# all: gpn_update --apply copies every binary over C:\gpn\bin, and Windows
# refuses to replace a running .exe. The updater reports that as an error; this
# wrapper prevents it by stopping GPN-Node first, and it always starts the node
# again afterwards so a failed update cannot leave a dark box.
#
# Static template (single-quoted here-string, no interpolation) so CI can
# text-assert the control flow the same way it asserts the launcher.
$UpdateWrapperTemplate = @'
# update-and-restart.ps1 -- generated by install.ps1; do not hand-edit.
#
# One GPN auto-update cycle, run by the GPN-Update scheduled task every hour
# (TEMPORARY review-window cadence; reverts with DEFAULT_CHECK_HOURS)
# (+/- 30 minutes of jitter, so a fleet does not stampede the release host).
# This mirrors the Linux gpn-update.timer, with one Windows-specific twist:
#
#   Windows locks a running .exe, so gpn_update --apply cannot replace the
#   binaries while the node runs. The order is therefore
#       check -> STOP GPN-Node -> apply -> ALWAYS start GPN-Node
#   A failed update still restarts: a box with nothing running is worse than a
#   box on the previous build.
#
# Exit codes are logged, never propagated: a normal "nothing to do" cycle must
# not show up as a red "last run result" in Task Scheduler.

$ErrorActionPreference = 'Continue'

$InstallDir   = '__INSTALL_DIR__'
$BinDir       = Join-Path $InstallDir 'bin'
$LogPath      = Join-Path $InstallDir 'update.log'
$LockPath     = Join-Path $InstallDir 'update.lock'
$ReportScript = Join-Path $InstallDir 'report-exit.ps1'
$NodeTask     = 'GPN-Node'
$UpdateTask   = 'GPN-Update'
# Row 406 (box 1, 2026-12-11): the Startup fallback loop (update-loop.ps1) is
# unelevated and ran an hourly cycle that could not kill the elevated node tree
# ('taskkill ... Access is denied' -> REFUSING to apply -> FAILED, hourly), while
# the elevated GPN-Update task applied the same release successfully at its own
# hour. Two updaters, one of them permanently unable to do the job. This stamp
# records a hand-off so a wrapper that was itself launched by the task at a
# lower integrity never hands off to that same task again (which would loop).
$HandoffStamp = Join-Path (Join-Path $InstallDir 'data') 'update-handoff.stamp'
$Launcher     = Join-Path $InstallDir 'start-node.cmd'
$CurrentLink  = Join-Path $InstallDir 'data\update\current'
$RpcUrl       = if ($env:GPN_RPC_URL) { $env:GPN_RPC_URL } else { 'http://127.0.0.1:9944' }
# How long the confirm gate waits. #207: named constants, because the old single
# 360 s window could not tell "slow" from "dead" and rolled back a build that
# was already up (box 1, 2026-11-17: JSON-RPC bound 125 s after start).
#
#   warm restart            120 s window
#   first start after update 900 s window  (the DAG is rebuilt and sync starts)
#   hard ceiling             900 s          (whatever the window was)
$ConfirmWarmSecs       = 120
$ConfirmFirstStartSecs = 900
$ConfirmCeilingSecs    = 900
$ConfirmStartGraceSecs = 30
# Operator override: replaces the window, never the ceiling.
if ($env:GPN_UPDATE_CONFIRM_SECS) { $ConfirmWarmSecs = [int]$env:GPN_UPDATE_CONFIRM_SECS }

function Write-Log {
  param([string]$Message)
  $line = '[' + (Get-Date).ToString('yyyy-MM-dd HH:mm:ss') + '] ' + $Message
  try { Add-Content -Path $LogPath -Value $line -ErrorAction Stop } catch { }
  Write-Host $line
}

# A hidden scheduled task has no console: a message box is the only channel the
# operator actually sees. Restart the node BEFORE calling this -- a modal dialog
# must never be the reason the node stays down.
function Show-UpdateFailure {
  param([int]$Code, [string]$What, [string]$Detail)
  Write-Log ('FAILED: ' + $What + ' (exit ' + $Code + ') - ' + $Detail)
  if (-not (Test-Path $ReportScript)) { return }
  $note = 'auto-update: ' + $What + ' failed (exit ' + $Code + ') - ' + $Detail + '. See ' + $LogPath
  # DETACHED on purpose, never `&`: report-exit.ps1 ends in a modal MessageBox.
  # A synchronous call waits for a human to click it, so on an unattended box the
  # cycle never returns, `finally` never runs, and update.lock stays held for
  # ever -- every later cycle then logs "another GPN-Update run is still in
  # progress" and quietly stops checking (box 3, 2026-11-15: 23 hours of no
  # update checks, 0.3.48/0.3.49 never seen, current stuck on a directory).
  try {
    Start-Process -FilePath 'powershell' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',
      ('"' + $ReportScript + '"'),'-ExitCode',[string]$Code,'-Log',('"' + $LogPath + '"'),'-Note',('"' + $note + '"')) -WindowStyle Hidden | Out-Null
  } catch {
    Write-Log ('could not show the failure dialog: ' + $_.Exception.Message)
  }
}

# #235: a deferral is not a failure and must not read like one. Same dialog
# channel, but the line says DEFERRED and the exit code is 75 (EX_TEMPFAIL), so
# a 3-strikes counter or a status reader can tell "refused by the environment"
# from "this build is broken".
function Show-UpdateDeferred {
  param([string]$What, [string]$Detail)
  Write-Log ('DEFERRED: ' + $What + ' (exit 75) - ' + $Detail)
  if (-not (Test-Path $ReportScript)) { return }
  $note = 'auto-update deferred (not failed): ' + $What + ' - ' + $Detail + '. Nothing was rolled back. See ' + $LogPath
  try {
    Start-Process -FilePath 'powershell' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',
      ('"' + $ReportScript + '"'),'-ExitCode','75','-Log',('"' + $LogPath + '"'),'-Note',('"' + $note + '"')) -WindowStyle Hidden | Out-Null
  } catch {
    Write-Log ('could not show the deferral dialog: ' + $_.Exception.Message)
  }
}

# The directories that identify the build under test. A process counts as "the
# node" only if its image lives in one of them.
function Get-ExpectedTrees {
  param([string]$Version)
  $trees = @()
  if ($Version) { $trees += (Join-Path $InstallDir ('data\update\versions\' + $Version)) }
  $trees += $CurrentLink
  $trees += $BinDir
  return $trees
}

# Is a process running out of the expected version tree? Matched by PATH, not by
# image name: the family has many children (gpn_node, gpn-agent, provider
# workers) and a name match alone proves nothing. Returns $null when the
# question cannot be answered -- never claim dead.
function Test-NodeAlive {
  param([string]$Version)
  $trees = Get-ExpectedTrees $Version
  try {
    $procs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
      $_.ProcessName -like 'gpn*' -and $_.ProcessName -notlike 'gpn_update*' -and $_.Id -ne $PID
    })
    if ($procs.Count -eq 0) { return $false }
    $sawNode = $false
    foreach ($p in $procs) {
      $path = $null
      try { $path = $p.Path } catch { }
      if ($path) {
        foreach ($t in $trees) {
          if ($path.StartsWith($t, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
        }
      }
      # Only a node image we cannot place makes liveness unknown; provider
      # children (gpn_provider_status, gpn_llm_provider, ...) are neither the
      # node nor evidence that it is down.
      if ($p.ProcessName -in @('gpn_node', 'gpn-node', 'gpn_agent', 'gpn-agent')) { $sawNode = $true }
    }
    if ($sawNode) { return $null }
    return $false
  } catch { return $null }
}

function Format-Alive {
  param($Alive)
  if ($Alive -eq $true) { return 'up' }
  if ($Alive -eq $false) { return 'down' }
  return 'unknown'
}

# Is the port owner the build under test? If so it is already up and answering
# (the restart just happened) and must NOT be stopped.
function Test-OwnerIsExpected {
  param($Owner, [string]$Version)
  if (-not $Owner -or -not $Owner.Pid) { return $false }
  $path = $null
  try { $path = (Get-Process -Id $Owner.Pid -ErrorAction Stop).Path } catch { return $false }
  if (-not $path) { return $false }
  foreach ($t in (Get-ExpectedTrees $Version)) {
    if ($path.StartsWith($t, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
  }
  return $false
}

# Poll TWO signals and report them separately (#207): is a process running out
# of the expected tree, and does JSON-RPC answer `system_version`.
#
# Returns @{ Ok; Version; ElapsedSecs } on success, $null on failure with:
#   $script:ConfirmSignal     'process' or 'rpc'
#   $script:ConfirmReason     the one line to report
#   $script:ConfirmProcessUp  $true/$false/$null
#   $script:ConfirmElapsed    seconds waited
function Confirm-Running {
  param(
    [string]$Expect,
    [int]$WindowSecs = $ConfirmWarmSecs,
    [int]$CeilingSecs = $ConfirmCeilingSecs
  )
  $script:ConfirmReason    = 'no answer'
  $script:ConfirmSignal    = 'rpc'
  $script:ConfirmProcessUp = $null
  $script:ConfirmElapsed   = 0
  if (-not $Expect) { $script:ConfirmReason = 'no expected version to confirm'; return $null }
  if ($WindowSecs -gt $CeilingSecs) { $WindowSecs = $CeilingSecs }

  $body = '{"jsonrpc":"2.0","id":1,"method":"system_version","params":[]}'
  $t0 = Get-Date
  $sawAlive = $false
  $logged = ''
  $warned = $false
  while ($true) {
    $alive = Test-NodeAlive -Version $Expect
    if ($alive -eq $true) { $sawAlive = $true }

    $rpcOk = $false
    $ver = $null
    $rpcErr = $null
    try {
      $r = Invoke-RestMethod -Uri $RpcUrl -Method Post -Body $body -ContentType 'application/json' -TimeoutSec 3
      $ver = ([string]$r.result).Trim()
      $rpcOk = $true
    } catch {
      $rpcErr = $_.Exception.Message
    }
    $elapsed = [int]((Get-Date) - $t0).TotalSeconds
    $script:ConfirmElapsed   = $elapsed
    $script:ConfirmProcessUp = $alive

    if ($rpcOk) {
      # An answer proves something is listening, whatever version it names.
      $sawAlive = $true
      if ($ver -eq $Expect.Trim()) {
        Write-Log ('confirm: process=' + (Format-Alive $alive) + ' rpc=yes ' + $elapsed + 's version=' + $ver)
        return @{ Ok = $true; Version = $ver; ElapsedSecs = $elapsed }
      }
      $script:ConfirmReason = 'the node reports ' + $ver + ', expected ' + $Expect
    } else {
      $script:ConfirmReason = 'rpc ' + $RpcUrl + ': ' + $rpcErr
    }

    # SCENARIO C: it was alive and now it is not. Hard failure, immediately.
    if ($sawAlive -and ($alive -eq $false)) {
      Write-Log ('confirm: process=down rpc=no ' + $elapsed + 's - the process exited before it confirmed')
      $script:ConfirmSignal = 'process'
      $script:ConfirmReason = 'the process exited before it confirmed (' + $script:ConfirmReason + ')'
      return $null
    }
    # C, the other half: it never appeared at all.
    if ((-not $sawAlive) -and ($alive -eq $false) -and ($elapsed -ge $ConfirmStartGraceSecs)) {
      Write-Log ('confirm: process=down rpc=no ' + $elapsed + 's - no process in the expected version tree')
      $script:ConfirmSignal = 'process'
      $script:ConfirmReason = 'no process ever appeared in ' + $Expect + ' (' + $script:ConfirmReason + ')'
      return $null
    }

    $state = (Format-Alive $alive) + '|' + [string]$rpcOk
    if ($state -ne $logged) {
      $logged = $state
      $v = if ($rpcOk -and $ver) { ' version=' + $ver } else { '' }
      Write-Log ('confirm: process=' + (Format-Alive $alive) + ' rpc=' + $(if ($rpcOk) { 'yes' } else { 'no' }) + ' ' + $elapsed + 's' + $v)
    }

    # SCENARIO B: past the window with no confirmation. Say it once, then keep
    # waiting to the hard ceiling.
    if ((-not $warned) -and ($elapsed -ge $WindowSecs)) {
      $warned = $true
      Write-Log ('confirm: process=' + (Format-Alive $alive) + ' rpc=' + $(if ($rpcOk) { 'yes' } else { 'no' }) + ' ' + $elapsed + 's - past the ' + $WindowSecs + 's window, waiting to the ' + $CeilingSecs + 's ceiling')
    }

    if ($elapsed -ge $CeilingSecs) {
      Write-Log ('confirm: giving up at ' + $elapsed + 's (ceiling ' + $CeilingSecs + 's)')
      $script:ConfirmSignal = 'rpc'
      $tag = if ($alive -eq $true) { 'process up, RPC down' } elseif ($alive -eq $false) { 'process down, RPC down' } else { 'process state unknown, RPC down' }
      $script:ConfirmReason = $tag + ' after ' + $elapsed + ' s: ' + $script:ConfirmReason
      return $null
    }
    Start-Sleep -Seconds 2
  }
}

# --- remediation (#207): fix the known causes, once --------------------------

function Get-RpcPort {
  if ($RpcUrl -match ':(\d+)') { return [int]$Matches[1] }
  return 9944
}

function Test-PortListening {
  param([int]$Port)
  try {
    $c = New-Object System.Net.Sockets.TcpClient
    $ok = $c.ConnectAsync('127.0.0.1', $Port).Wait(400)
    $c.Close()
    return $ok
  } catch { return $false }
}

# Who owns the listening socket? $null = could not tell, which is treated as a
# foreign process: never kill blind.
function Get-PortOwner {
  param([int]$Port)
  try {
    $conn = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction Stop | Select-Object -First 1
    if (-not $conn) { return $null }
    $p = Get-Process -Id $conn.OwningProcess -ErrorAction SilentlyContinue
    $name = if ($p) { $p.ProcessName } else { 'unidentified process' }
    return @{ Pid = [int]$conn.OwningProcess; Name = $name }
  } catch { return $null }
}

# Stop every gpn* process except this script, children first, and poll until
# none remain. Returns the number still alive.
function Stop-GpnFamily {
  param([int]$TimeoutSecs = 15)
  $get = {
    @(Get-CimInstance Win32_Process -Filter "Name LIKE 'gpn%'" -ErrorAction SilentlyContinue |
      Where-Object { $_.ProcessId -ne $PID -and $_.Name -notlike 'gpn_update*' })
  }
  $procs = & $get
  if ($procs.Count -eq 0) { return 0 }
  $deadline = (Get-Date).AddSeconds($TimeoutSecs)
  while ((Get-Date) -lt $deadline) {
    $procs = & $get
    if ($procs.Count -eq 0) { return 0 }
    $parentIds = @($procs | ForEach-Object { [int]$_.ParentProcessId })
    $leaves = @($procs | Where-Object { $parentIds -notcontains [int]$_.ProcessId })
    if ($leaves.Count -eq 0) { $leaves = $procs }
    foreach ($p in $leaves) {
      Write-Log ('remediate: stopping ' + $p.Name + ' (pid ' + $p.ProcessId + ')')
      & taskkill /F /PID ([string]$p.ProcessId) 2>&1 | Out-Null
    }
    Start-Sleep -Milliseconds 700
  }
  return (@(& $get)).Count
}

# The node's own evidence: the newest last-exit.json record and the log tail.
function Get-StartEvidence {
  $lastExit = ''
  try { $lastExit = (@(Get-Content -LiteralPath $exitPath -Tail 1 -ErrorAction Stop) -join "`n") } catch { }
  $tail = @()
  try { $tail = @(Get-Content -LiteralPath (Join-Path $InstallDir 'node.log') -Tail 40 -ErrorAction Stop) } catch { }
  return @{ LastExit = $lastExit; Tail = $tail }
}

# #234: name the cause instead of stopping at "no process ever appeared". The
# node's own ledger (last-exit.json) now distinguishes a console teardown from a
# machine shutdown, so a failed start can say what actually happened.
#
# A record written before this update cycle began is NOT evidence about this
# attempt, so anything older than $Since is ignored rather than quoted.
function Get-ExitCauseNote {
  param($Evidence, [long]$Since = 0)
  if (-not $Evidence) { return '' }
  if (-not $Evidence.LastExit) { return '' }
  try {
    $j = $Evidence.LastExit | ConvertFrom-Json
  } catch { return '' }
  if (-not $j -or -not $j.kind) { return '' }
  $ts = 0
  try { $ts = [long]$j.ts_unix } catch { $ts = 0 }
  if ($Since -gt 0 -and $ts -gt 0 -and $ts -lt $Since) { return '' }
  $note = 'the node recorded ' + [string]$j.kind
  if ($j.code -ne $null -and [string]$j.code -ne '') { $note = $note + ' (exit ' + [string]$j.code + ')' }
  if ($j.detail -and ([string]$j.detail).Trim()) { $note = $note + ': ' + ([string]$j.detail).Trim() }
  return $note
}

# #235: a start that dies at LOAD with a loader status was refused by the
# ENVIRONMENT, not by the build. The 5th machine (2026-11-21) rolled 0.3.66 ->
# 0.3.64 -> fail because 0xC000026B was treated as a code fault: the box was mid
# shutdown, no process could load, and every rollback was refused the same way.
#
# Named, so the operator sees the actual status instead of "no process ever
# appeared". Deferred (never rolled back) for the loader/teardown family.
# 0xC0000005 is named but NOT deferred: an access violation at load is the
# build's own fault and rolling back is the correct response to it.
$script:LoaderCodes = @{
  -1073741205 = @{ Hex = '0xC000026B'; Name = 'STATUS_DLL_INIT_FAILED_LOGOFF'; Defer = $true;  Why = 'the window station or session is closing' }
  -1073741502 = @{ Hex = '0xC0000142'; Name = 'STATUS_DLL_INIT_FAILED';       Defer = $true;  Why = 'a DLL could not be initialised, so the loader refused the image' }
  -1073741515 = @{ Hex = '0xC0000135'; Name = 'STATUS_DLL_NOT_FOUND';         Defer = $true;  Why = 'a required DLL is missing from this machine' }
  -1073741510 = @{ Hex = '0xC000013A'; Name = 'STATUS_CONTROL_C_EXIT';        Defer = $true;  Why = 'the process was torn down with its console' }
  -1073741819 = @{ Hex = '0xC0000005'; Name = 'STATUS_ACCESS_VIOLATION';      Defer = $false; Why = 'an access violation at load - the build itself' }
}

# Read the loader status out of this attempt's last-exit.json record. A record
# written before the cycle began is not evidence about this attempt. Returns
# $null when there is no usable record or the code is not a loader status.
function Get-LoaderExit {
  param($Evidence, [long]$Since = 0)
  if (-not $Evidence -or -not $Evidence.LastExit) { return $null }
  try { $j = $Evidence.LastExit | ConvertFrom-Json } catch { return $null }
  if (-not $j) { return $null }
  $ts = 0
  try { $ts = [long]$j.ts_unix } catch { $ts = 0 }
  if ($Since -gt 0 -and $ts -gt 0 -and $ts -lt $Since) { return $null }
  if ($j.code -eq $null -or [string]$j.code -eq '') { return $null }
  $raw = ([string]$j.code).Trim()
  $code = $null
  $c = 0L
  if ([long]::TryParse($raw, [ref]$c)) {
    if ($c -gt 2147483647) { $c = $c - 4294967296 }
    if ($c -ge -2147483648 -and $c -le 2147483647) { $code = [int]$c }
  } elseif ($raw -match '^0x([0-9a-fA-F]{1,8})$') {
    $u = [Convert]::ToInt64($Matches[1], 16)
    if ($u -ge 2147483648) { $u = $u - 4294967296 }
    $code = [int]$u
  }
  if ($code -eq $null) { return $null }
  if (-not $script:LoaderCodes.ContainsKey([int]$code)) { return $null }
  $m = $script:LoaderCodes[[int]$code]
  return @{ Code = [int]$code; Hex = $m.Hex; Name = $m.Name; Why = $m.Why; Defer = [bool]$m.Defer;
    Line = ('deferred: environment did not allow the process to start (' + $m.Hex + ' ' + $m.Name + ') - ' + $m.Why) }
}

# #236: never BEGIN an update while Windows is going down.
#
# The 5th machine (2026-11-21) started an apply while the box was mid shutdown:
# the node was stopped, the new build was installed, and its start was refused at
# load with 0xC000026B (a closing window station) -- the only attempt of that boot,
# spent on a start the OS was never going to allow. #235 makes that refusal
# harmless; this check stops the cycle from being started at all.
#
# Everything here is a QUERY, never an action:
#   SM_SHUTTINGDOWN              GetSystemMetrics(0x2000): a shutdown/logoff began
#   PendingFileRenameOperations  a reboot is already owed to a file replacement
#   CBS\RebootPending            servicing wants a reboot
#   WindowsUpdate\...\RebootRequired   an update wants a reboot
# `ExitWindowsEx` is the call that STARTS a shutdown, not a state query, so it
# cannot be polled to learn whether one is in progress; SM_SHUTTINGDOWN is the
# observable state it produces, and that is what is read here.
#
# #237: only the first of those is a reason to DEFER. The three reboot-pending
# markers say "a reboot is owed", not "the box is going down now" -- they are
# consumed at the next reboot and are routinely left behind for days by other
# installers (118 stale entries on box 1, 2026-11-22). Treating them as a
# shutdown froze that box's updater permanently, and the updater's own swap uses
# MOVEFILE_DELAY_UNTIL_REBOOT, so a successful update creates the very marker
# that would block the next one. They are returned as Notes and logged only.
#
# Probes are injectable so the assertion test can stub the flag both ways without
# shutting a machine down.
function Get-ShutdownState {
  param([scriptblock]$MetricsProbe = $null, [scriptblock]$RegistryProbe = $null)
  $reasons = @()
  $notes = @()

  $metrics = $null
  if ($MetricsProbe) {
    $metrics = & $MetricsProbe
  } else {
    try {
      if (-not ('GpnUpdate.GpnShutdownMetrics' -as [type])) { Add-Type -Namespace 'GpnUpdate' -Name 'GpnShutdownMetrics' -MemberDefinition '[DllImport("user32.dll")] public static extern int GetSystemMetrics(int nIndex);' | Out-Null }
      $metrics = [int]([GpnUpdate.GpnShutdownMetrics]::GetSystemMetrics(0x2000))
    } catch { $metrics = 0 }
  }
  if ($metrics -ne $null -and [int]$metrics -ne 0) {
    $reasons += 'SM_SHUTTINGDOWN: a shutdown or logoff is already in progress'
  }

  if ($RegistryProbe) {
    foreach ($r in @(& $RegistryProbe)) { if ($r -and ([string]$r).Trim()) { $notes += ([string]$r).Trim() } }
  } else {
    $sm = 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager'
    try {
      $pfro = @((Get-ItemProperty -LiteralPath $sm -Name PendingFileRenameOperations -ErrorAction Stop).PendingFileRenameOperations)
      if ($pfro.Count -gt 0) { $notes += ('a reboot is pending (' + $pfro.Count + ' PendingFileRenameOperations entries) - logged only, does not defer') }
    } catch { }
    if (Test-Path -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending') {
      $notes += 'a reboot is pending (CBS RebootPending) - logged only, does not defer'
    }
    if (Test-Path -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired') {
      $notes += 'a reboot is pending (Windows Update RebootRequired) - logged only, does not defer'
    }
  }

  if ($reasons.Count -eq 0) { return @{ Pending = $false; Why = ''; Notes = $notes } }
  return @{ Pending = $true; Why = ($reasons -join '; '); Notes = $notes }
}

# #209: positive evidence that security software stopped the build. Same rules
# as the Rust gate (gpn-agent/src/update.rs `detect_security_block`): a named
# block in the evidence, a binary that is gone beside a directory that exists,
# or STATUS_ACCESS_DENIED. Returns '' when there is no evidence -- never a guess.
function Get-SecurityBlockEvidence {
  param($Evidence, [string]$Version)
  $text = ([string]$Evidence.LastExit) + "`n" + (@($Evidence.Tail) -join "`n")
  $low = $text.ToLowerInvariant()
  $why = @()

  foreach ($needle in @('virus', 'threat', 'quarantin', 'antivirus', 'anti-virus',
                        'security software', 'windows defender', 'blocked by policy',
                        'operation did not complete successfully', '0xc0000022')) {
    if ($low.Contains($needle)) {
      $hit = @($text -split "`n" | Where-Object { $_.ToLowerInvariant().Contains($needle) } | Select-Object -Last 1)
      $why += ('the exit evidence says: ' + ([string]$hit[0]).Trim())
      break
    }
  }

  # Only the version tree and the `current` junction: bin\ may legitimately
  # lack gpn-node.exe, and "missing" there is not evidence of anything.
  $trees = if ($Version) { @((Get-ExpectedTrees $Version) | Select-Object -First 2) } else { @() }
  foreach ($tree in $trees) {
    $exe = Join-Path $tree 'gpn-node.exe'
    if ((Test-Path -LiteralPath $tree) -and -not (Test-Path -LiteralPath $exe)) {
      $why += ($exe + ' is missing from its directory')
    }
  }

  if ($low -match '0xc0000022|-1073741790|3221225506') {
    $why += 'the loader refused access to the image (STATUS_ACCESS_DENIED / 0xC0000022)'
  }

  if ($why.Count -eq 0) { return '' }
  return ($why -join '; ')
}

# Classify a failed start. Returns @{ Kind; Actionable; Line; Stored }.
function Get-Remediation {
  param($Evidence, [int]$Port)
  $text = ([string]$Evidence.LastExit) + "`n" + (@($Evidence.Tail) -join "`n")
  $low = $text.ToLowerInvariant()

  if ($low -match 'used by another process|lockfile|cannot access the file|os error 32|sharing violation') {
    return @{ Kind = 'lock'; Actionable = $true;
      Line = 'remediate: lock held by another process -> stop the orphaned gpn family children-first, then retry' }
  }
  # #209: name the block before anything else that shares its wording. A block
  # is never actionable: a retry re-runs the same blocked file.
  $sec = Get-SecurityBlockEvidence -Evidence $Evidence -Version $script:ConfirmExpectVersion
  if ($sec) {
    return @{ Kind = 'security'; Actionable = $false; Evidence = $sec;
      Line = ('remediate: blocked by security software (' + $sec + ') -> a retry re-runs the same blocked file; ' +
              'exclude ' + (Join-Path $InstallDir 'bin\gpn-node.exe') + ' and ' +
              (Join-Path $InstallDir 'data\update\current\gpn-node.exe') +
              ' from antivirus/Defender scanning (fix-defender.ps1 -Consent yes), then roll back') }
  }

  if ($low -match 'incompatible pruning modes') {
    $stored = 'unknown'
    if ($text -match 'stored:\s*([^;\]]+)') { $stored = $Matches[1].Trim() }
    return @{ Kind = 'pruning'; Actionable = $true; Stored = $stored;
      Line = ('remediate: incompatible pruning modes (DB stores ' + $stored + ') -> let the node re-resolve pruning per spawn (drop pinned flags), then retry') }
  }
  if ($low -match 'node-key|keystore|corrupt-key|invalid seed|invalid phrase') {
    $hit = @($Evidence.Tail | Where-Object { $_ -match 'node-key|keystore|corrupt|invalid' } | Select-Object -Last 1)
    $what = if ($hit.Count -gt 0) { [string]$hit[0] } else { 'keystore or node-key is missing or unusable' }
    return @{ Kind = 'config'; Actionable = $false;
      Line = ('remediate: ' + $what.Trim() + ' -> no automatic repair; report the file and roll back') }
  }
  if ($low -match 'address already in use|only one usage of each socket address|failed to bind') {
    $owner = Get-PortOwner $Port
    if ($owner -and ($owner.Name -like 'gpn*')) {
      return @{ Kind = 'port-gpn'; Actionable = $true;
        Line = ('remediate: rpc port ' + $Port + ' held by ' + $owner.Name + ' (pid ' + $owner.Pid + ') -> stop the stale gpn family, then retry') }
    }
    $who = if ($owner) { $owner.Name + ' (pid ' + $owner.Pid + ')' } else { 'an unidentified process' }
    return @{ Kind = 'port-foreign'; Actionable = $false;
      Line = ('remediate: rpc port ' + $Port + ' is held by ' + $who + ' -> not fighting it; report and roll back') }
  }

  $last = @($Evidence.Tail | Select-Object -Last 1)
  $detail = if ($last.Count -gt 0) { ([string]$last[0]).Trim() } else { 'no evidence recorded' }
  return @{ Kind = 'unknown'; Actionable = $false; Detail = $detail;
    Line = ('remediate: unrecognised exit (' + $detail + ') -> roll back and quote the last log lines') }
}

# `Incompatible pruning modes` is fixed by NOT pinning a mode: the supervisor
# resolves pruning from the DB it finds at spawn time. Strip pinned flags from
# the launcher so that resolution can run.
function Repair-PruningArgs {
  if (-not (Test-Path -LiteralPath $Launcher)) { return }
  $body = Get-Content -LiteralPath $Launcher -Raw
  $new = [regex]::Replace($body, '\s--(state-pruning|blocks-pruning|pruning)(=\S+|\s+\S+)?', '')
  if ($new -eq $body) { return }
  try {
    Copy-Item -LiteralPath $Launcher -Destination ($Launcher + '.bak-' + (Get-Date -Format 'yyyyMMddHHmmss'))
    Set-Content -LiteralPath $Launcher -Value $new -Encoding ascii -NoNewline -ErrorAction Stop
    Write-Log 'remediate: dropped the pinned pruning flags from start-node.cmd'
  } catch { Write-Log ('could not rewrite the launcher: ' + $_.Exception.Message) }
}

# Confirm with at most ONE remediation and retry (#207). Never loops.
function Confirm-Update {
  param([string]$Expect, [bool]$FirstStart = $true)
  $window = if ($FirstStart) { $ConfirmFirstStartSecs } else { $ConfirmWarmSecs }
  if ($window -gt $ConfirmCeilingSecs) { $window = $ConfirmCeilingSecs }
  $port = Get-RpcPort

  # Pre-flight: the RPC port is a resource somebody may hold.
  if (Test-PortListening $port) {
    $owner = Get-PortOwner $port
    if ($owner -and ($owner.Name -like 'gpn*') -and (Test-OwnerIsExpected $owner $Expect)) {
      # The listener is the build under test: it is already up and answering.
      # Stopping it here would kill the process we are waiting for.
      Write-Log ('confirm: rpc port ' + $port + ' is already held by ' + $Expect + ' (pid ' + $owner.Pid + ') - waiting for its answer')
    } elseif ($owner -and ($owner.Name -like 'gpn*')) {
      Write-Log ('remediate: rpc port ' + $port + ' held by ' + $owner.Name + ' (pid ' + $owner.Pid + ') -> stop the stale gpn family (children-first), retry')
      $left = Stop-GpnFamily
      if ($left -gt 0 -or (Test-PortListening $port)) {
        return @{ Ok = $false; Signal = 'port'; ElapsedSecs = 0; ProcessUp = $null;
          Reason = ('rpc port ' + $port + ' was held by ' + $owner.Name + ' and could not be freed (' + $left + ' process(es) left)') }
      }
      Write-Log ('remediate: rpc port ' + $port + ' freed -> retry')
    } else {
      $who = if ($owner) { $owner.Name + ' (pid ' + $owner.Pid + ')' } else { 'an unidentified process' }
      return @{ Ok = $false; Signal = 'port'; ElapsedSecs = 0; ProcessUp = $null;
        Reason = ('rpc port ' + $port + ' is held by ' + $who + ' (not a gpn process) - not touching it') }
    }
  }

  $script:ConfirmExpectVersion = $Expect
  $res = Confirm-Running -Expect $Expect -WindowSecs $window -CeilingSecs $ConfirmCeilingSecs
  if ($res) { return $res }
  $first = 'signal=' + $script:ConfirmSignal + ' after ' + $script:ConfirmElapsed + 's - ' + $script:ConfirmReason
  $elapsedFirst = $script:ConfirmElapsed

  $evidence = Get-StartEvidence
  $rem = Get-Remediation -Evidence $evidence -Port $port
  Write-Log $rem.Line
  if ($rem.Kind -eq 'security') {
    # The operator's one line: name the cause and the two paths, say "not a
    # timeout", and do not retry. Signal is 'security' so the report is not
    # filed as another RPC/program bug.
    foreach ($l in @($evidence.Tail | Select-Object -Last 3)) { Write-Log ('  | ' + $l) }
    return @{ Ok = $false; Signal = 'security'; ElapsedSecs = $elapsedFirst;
      ProcessUp = $script:ConfirmProcessUp;
      Reason = ('blocked by security software after ' + $elapsedFirst + 's, not a timeout: ' + $rem.Evidence +
                '; exclude ' + (Join-Path $InstallDir 'bin\gpn-node.exe') + ' and ' +
                (Join-Path $InstallDir 'data\update\current\gpn-node.exe') + ' (fix-defender.ps1 -Consent yes)') }
  }
  if (-not $rem.Actionable) {
    foreach ($l in @($evidence.Tail | Select-Object -Last 3)) { Write-Log ('  | ' + $l) }
    return @{ Ok = $false; Signal = $script:ConfirmSignal; ElapsedSecs = $elapsedFirst;
      ProcessUp = $script:ConfirmProcessUp; Reason = ($first + '; ' + $rem.Line) }
  }

  # Apply the one remediation.
  if ($rem.Kind -eq 'pruning') { Repair-PruningArgs }
  else { [void](Stop-GpnFamily) }

  Write-Log 'remediate: restarting once (attempt 1/1)'
  [void](Stop-NodeTree 60)
  & schtasks /Run /TN $NodeTask 2>&1 | Out-Null
  $res2 = Confirm-Running -Expect $Expect -WindowSecs $window -CeilingSecs $ConfirmCeilingSecs
  if ($res2) { return $res2 }
  foreach ($l in @($evidence.Tail | Select-Object -Last 3)) { Write-Log ('  | ' + $l) }
  return @{ Ok = $false; Signal = $script:ConfirmSignal; ElapsedSecs = $script:ConfirmElapsed;
    ProcessUp = $script:ConfirmProcessUp;
    Reason = ($first + '; remediated once (' + $rem.Line + '); retry then failed: signal=' + $script:ConfirmSignal + ' - ' + $script:ConfirmReason) }
}

# The version `current` names, i.e. the one the launcher will run next.
function Get-ExpectedVersion {
  try {
    $item = Get-Item -LiteralPath $CurrentLink -Force -ErrorAction Stop
    $t = @($item.Target) | Select-Object -First 1
    if (-not $t) { return $null }
    return (Split-Path -Leaf $t)
  } catch { return $null }
}

# Make the NEXT start run the version tree the updater selects, instead of the
# locked bin\gpn_node.exe. Idempotent: a launcher that already points at the
# junction is left byte-identical, and only one backup is ever taken.
function Repair-Launcher {
  if (-not (Test-Path -LiteralPath $Launcher)) { return }
  $body = Get-Content -LiteralPath $Launcher -Raw
  $new = $body
  $notes = @()

  # 1. The selection line. Only a line that IS `set "GPN_BIN=<bin>"`: matching
  #    the text anywhere also hits the fallback line the repair itself writes,
  #    which turned a second run into a duplicated, nested pair (box 1).
  $binPattern = '(?m)^[ \t]*set "GPN_BIN=' + [regex]::Escape($BinDir) + '"[ \t]*\r?$'
  if ($new -match $binPattern) {
    $replacement = 'set "GPN_BIN=' + $CurrentLink + '"' + "`r`n" +
                   'if not exist "%GPN_BIN%\gpn_node.exe" set "GPN_BIN=' + $BinDir + '"'
    $new = [regex]::Replace($new, $binPattern, $replacement)
    $notes += ('runs ' + $CurrentLink + ' (falls back to ' + $BinDir + ')')
  }

  # 2. A hard-coded exec line. The release workflow's launcher used to start
  #    `"C:\gpn\bin\gpn_node.exe"` literally, so fixing GPN_BIN alone changed
  #    nothing: the supervisor (and every child it spawns) still came from bin
  #    (box 1, 2026-11-14).
  $literal = [regex]::Escape('"' + (Join-Path $BinDir 'gpn_node.exe') + '"')
  $execPattern = '(?m)^[ \t]*' + $literal
  if ($new -match $execPattern) {
    $new = [regex]::Replace($new, $execPattern, '"%GPN_BIN%\gpn_node.exe"')
    $notes += 'the supervisor is started through %GPN_BIN%, not a hard-coded bin path'
  }

  if ($new -eq $body) { return }
  $backup = Join-Path $InstallDir ('start-node.cmd.bak-' + (Get-Date -Format 'yyyyMMddHHmmss'))
  try {
    Copy-Item -LiteralPath $Launcher -Destination $backup -ErrorAction Stop
    Set-Content -LiteralPath $Launcher -Value $new -Encoding ascii -NoNewline -ErrorAction Stop
    Write-Log ('launcher repaired: ' + ($notes -join '; ') + '; backup ' + $backup)
  } catch {
    Write-Log ('could not repair the launcher: ' + $_.Exception.Message)
  }
}

# Flip `current` back one version: the updater's own verb when it has one, the
# junction itself when the installed updater predates it. The launcher runs
# `current`, so this is what makes a rollback actually take effect.
function Invoke-Rollback {
  # Not `$updater`: that is assigned later in the cycle, and the self-test path
  # reaches this function before it exists (box 3, 2026-11-14: "The expression
  # after '&' ... produced an object that was not valid").
  $updaterExe = Join-Path $BinDir 'gpn_update.exe'
  $lines = @()
  if (Test-Path -LiteralPath $updaterExe) {
    $lines = @(& $updaterExe --rollback 2>&1 | ForEach-Object { [string]$_ })
    if ($LASTEXITCODE -eq 0) { return @{ Ok = $true; Lines = $lines } }
  }

  $prevFile = Join-Path $InstallDir 'data\update\current.previous'
  if (-not (Test-Path -LiteralPath $prevFile)) { return @{ Ok = $false; Lines = $lines } }
  $prev = (Get-Content -LiteralPath $prevFile -Raw).Trim()
  if (-not (Test-Path -LiteralPath (Join-Path $prev 'gpn_node.exe'))) {
    return @{ Ok = $false; Lines = ($lines + 'rollback target ' + $prev + ' is not a version tree') }
  }
  $nowDir = $null
  try { $nowDir = @((Get-Item -LiteralPath $CurrentLink -Force).Target) | Select-Object -First 1 } catch { }

  # A junction is removed with rmdir: the target's contents are untouched.
  & cmd /c rmdir "$CurrentLink" 2>&1 | Out-Null
  & cmd /c mklink /J "$CurrentLink" "$prev" 2>&1 | Out-Null
  $ok = ($LASTEXITCODE -eq 0) -and (Test-Path -LiteralPath (Join-Path $CurrentLink 'gpn_node.exe'))
  if ($ok -and $nowDir) {
    Set-Content -LiteralPath $prevFile -Value ($nowDir + "`r`n") -Encoding ascii
  }
  return @{ Ok = $ok; Lines = ($lines + ('current -> ' + $prev)) }
}

# Optional ops self-test, never used by the scheduled task (which passes no
# arguments). It exists so the confirm/rollback half of the loop can be proven
# on a box that has nothing new to install:
#   update-and-restart.ps1 -SelfTest 0.3.46   -> confirm 0.3.46 is running
#   update-and-restart.ps1 -SelfTestRollback  -> flip `current` back one step
#     (no restart; the caller restarts and confirms, so a test can be undone)
if ($args.Count -ge 1 -and $args[0] -eq '-SelfTest') {
  $want = if ($args.Count -ge 2) { [string]$args[1] } else { Get-ExpectedVersion }
  $m = Confirm-Running -Expect $want -WindowSecs $ConfirmWarmSecs -CeilingSecs $ConfirmCeilingSecs
  if ($m) {
    Write-Log ('SELFTEST CONFIRMED: ' + $m.Version + ' after ' + $m.ElapsedSecs + ' s')
    exit 0
  }
  Write-Log ('SELFTEST NOT CONFIRMED: signal=' + $script:ConfirmSignal + ' - ' + $script:ConfirmReason)
  exit 4
}
if ($args.Count -ge 1 -and $args[0] -eq '-SelfTestRollback') {
  $rb = Invoke-Rollback
  foreach ($l in $rb.Lines) { if ($l.Trim()) { Write-Log ('selftest rollback: ' + $l.Trim()) } }
  Write-Log ('SELFTEST ROLLBACK ok=' + $rb.Ok + ' now=' + (Get-ExpectedVersion))
  if ($rb.Ok) { exit 0 } else { exit 1 }
}

# True once no GPN node process is left. gpn_update is excluded on purpose: this
# script is running it, and it is not the node.
function Wait-NodeExit {
  param([int]$Seconds)
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    $left = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
      $_.ProcessName -like 'gpn*' -and $_.ProcessName -ne 'gpn_update' -and $_.Id -ne $PID
    })
    if ($left.Count -eq 0) { return $true }
    Start-Sleep -Milliseconds 500
  }
  return $false
}

# Row 399 (box 3, 2026-12-08): the version the RUNNING process answers with.
# `gpn_update --apply` has a restart stage of its own, so after an apply the
# live gpn* tree is usually the REPLACEMENT, not a leftover. Reading what it
# answers is what lets the caller tell those two apart instead of printing
# `FAILED: start GPN-Node` one second before the confirm finds the new version.
function Get-RunningNodeVersion {
  $body = '{"jsonrpc":"2.0","id":1,"method":"system_version","params":[]}'
  try {
    $r = Invoke-RestMethod -Uri $RpcUrl -Method Post -Body $body -ContentType 'application/json' -TimeoutSec 3
    return ([string]$r.result).Trim()
  } catch { return '' }
}

# End the node AND its worker tree. `/End` alone only ends the task's own
# process (wscript.exe); the node is a grandchild
# (wscript -> cmd /c start-node.cmd -> gpn_node.exe -> children), so it survives.
# The restart that follows is then a no-op: hidden-launch.vbs refuses to start a
# second supervisor when it already sees gpn_node.exe. Result on box 1
# (2026-11-16 20:00): the "restart" booted nothing, the RPC still answered the
# old version, and the confirm gate rolled back while claiming to have retried.
function Stop-NodeTree {
  param([int]$GraceSeconds = 60)
  & schtasks /End /TN $NodeTask 2>&1 | Out-Null
  $endRc = $LASTEXITCODE
  if ($endRc -ne 0) { Write-Log ('schtasks /End exited ' + $endRc + ' - the node may not have been running') }
  if (Wait-NodeExit $GraceSeconds) {
    Write-Log 'GPN-Node stopped'
    return $true
  }
  Write-Log ('the node did not exit within ' + $GraceSeconds + ' s - ending the worker tree (taskkill /T /F)')
  foreach ($n in @('gpn_node.exe', 'gpn-node.exe')) {
    # [string] is load-bearing. On Windows PowerShell 5.1 a native command's
    # stderr reaches the pipeline as an ErrorRecord, which has no Trim(); the
    # second image name is normally already gone (it was a child of the first),
    # so taskkill answers "not found" on stderr and the unguarded $_.Trim() threw
    # INSIDE this function. Box 1, 2026-11-17: the cycle died here with no apply
    # and no restart, and the box was left with no node running at all.
    & taskkill /F /T /IM $n 2>&1 | ForEach-Object {
      $line = [string]$_
      if ($line.Trim()) { Write-Log ('taskkill ' + $n + ': ' + $line.Trim()) }
    }
  }
  Get-Process -ErrorAction SilentlyContinue | Where-Object {
    $_.ProcessName -like 'gpn*' -and $_.ProcessName -ne 'gpn_update' -and $_.Id -ne $PID
  } | ForEach-Object {
    $proc = $_
    try { Stop-Process -Id $proc.Id -Force -ErrorAction Stop }
    catch { Write-Log ('could not stop ' + $proc.ProcessName + ' (pid ' + $proc.Id + '): ' + $_.Exception.Message + ' - it may be elevated') }
  }
  if (Wait-NodeExit 10) {
    Write-Log 'GPN-Node stopped (forced)'
    return $true
  }
  return $false
}

# #233: the replacement must be started from a context that is NOT the one that
# is dying, and only once the stopped tree is completely gone.
#
# 5th machine, 2026-11-21: an update's new node died at load with 0xC000026B
# (`STATUS_DLL_INIT_FAILED_LOGOFF` -- "the window station is shutting down") on a
# box that was NOT shutting down, and a start -> rollback -> fail loop followed.
# Two properties remove that class:
#   1. the start happens only after no gpn* process remains (checked here as well
#      as in Stop-NodeTree: an early start inherits a dead console and fails on
#      the ports/exe lock, and the confirm then blames the new build);
#   2. the new tree's parent is the Task Scheduler service (schtasks /Run) or the
#      WMI provider (Win32_Process.Create), never this wrapper's console.
# update.log records the stop time, the start time and the new process's real
# parent, so the ordering is checkable after the fact instead of inferred.
function Start-NodeAfterStop {
  param([string]$Why = 'update', [int]$WaitSeconds = 60, [string]$AcceptVersion = '')
  if (-not (Wait-NodeExit $WaitSeconds)) {
    # Row 399 (box 3, 2026-12-08, real 0.3.101 -> 0.3.102 self-update):
    # `taskkill` x7 -> `apply: copied 68 binaries` -> `start refused (after apply):
    # gpn processes are still present after 60 s` -> `FAILED: start GPN-Node`
    # ... and one second later `CONFIRMED: 0.3.102 is running`. The tree that
    # was present was the replacement that apply's own restart stage had
    # already started. When the live process answers RPC with the version just
    # installed, the start is not needed - say what was found and succeed.
    # Anything else (no answer, a different version) is still a genuine refusal.
    if ($AcceptVersion) {
      $live = ''
      for ($i = 0; $i -lt 10; $i++) {
        $live = Get-RunningNodeVersion
        if ($live -and ($live -eq $AcceptVersion.Trim())) { break }
        Start-Sleep -Seconds 2
      }
      if ($live -and ($live -eq $AcceptVersion.Trim())) {
        $nodePid = 0
        $p = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^gpn[-_]?node' } | Select-Object -First 1)
        if ($p.Count -gt 0 -and $p[0]) { $nodePid = $p[0].Id }
        Write-Log ('start not needed (' + $Why + '): the replacement is already running - pid ' + $nodePid + ' answers RPC with ' + $live + ', no second tree was started')
        return $true
      }
      if ($live) {
        Write-Log ('start refused (' + $Why + '): gpn processes are still present after ' + $WaitSeconds + ' s and they report ' + $live + ', not ' + $AcceptVersion + ' - a second tree would fight the first')
        return $false
      }
    }
    Write-Log ('start refused (' + $Why + '): gpn processes are still present after ' + $WaitSeconds + ' s - a second tree would fight the first')
    return $false
  }
  $stoppedAt = Get-Date
  $ok = $false
  $how = 'none'
  & schtasks /Run /TN $NodeTask 2>&1 | Out-Null
  $rc = $LASTEXITCODE
  if ($rc -eq 0) {
    $ok = $true
    $how = 'schtasks (Task Scheduler service)'
  } else {
    # Row 382: box 3 (2026-12-05) showed `schtasks /Run` answering 0x80070420
    # (`ERROR_SERVICE_ALREADY_RUNNING`) and starting nothing, because a previous
    # instance of GPN-Node was still recorded as Running while no gpn* process
    # existed. End that phantom instance, wait, and retry once - a task whose
    # start fails must either recover or say why, never just return a code.
    $status = ''
    try {
      $q = @(& schtasks /Query /TN $NodeTask /FO LIST 2>&1)
      $status = (($q | Where-Object { $_ -match '^\s*Status:' } | Select-Object -First 1) -replace '^\s*Status:\s*', '')
    } catch { }
    Write-Log ('schtasks /Run exited ' + $rc + ' (status ' + $status + ') - ending any stale task instance and retrying once')
    & schtasks /End /TN $NodeTask 2>&1 | Out-Null
    Start-Sleep -Seconds 3
    & schtasks /Run /TN $NodeTask 2>&1 | Out-Null
    $rc2 = $LASTEXITCODE
    if ($rc2 -eq 0) {
      $ok = $true
      $how = 'schtasks after /End of a stale instance (rc ' + $rc + ' then 0)'
    } else {
      Write-Log ('schtasks /Run still failed after /End (rc ' + $rc2 + ') - falling back to a detached wscript start')
      $hidden = Join-Path $InstallDir 'hidden-launch.vbs'
      try {
        $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
          CommandLine      = "wscript.exe `"$hidden`""
          CurrentDirectory = $InstallDir
        } -ErrorAction Stop
        if ($r -and [int]$r.ReturnValue -eq 0) {
          $ok = $true
          $how = 'Win32_Process.Create (wscript pid ' + [int]$r.ProcessId + ')'
        } else {
          Write-Log ('detached start refused: Win32_Process.Create returned ' + $r.ReturnValue)
        }
      } catch { Write-Log ('detached start failed: ' + $_.Exception.Message) }
    }
  }
  if (-not $ok) {
    Write-Log ('start FAILED (' + $Why + '): neither schtasks nor a detached wscript start launched the node')
    return $false
  }
  # Record what actually happened. The new node's parent is the proof that it did
  # not inherit this wrapper's console.
  $nodePid = 0
  $parent = 'unknown'
  for ($i = 0; $i -lt 20; $i++) {
    $p = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^gpn[-_]?node' } | Select-Object -First 1)
    if ($p.Count -gt 0 -and $p[0]) { $nodePid = $p[0].Id; break }
    Start-Sleep -Milliseconds 500
  }
  if ($nodePid -gt 0) {
    try {
      $pi = Get-CimInstance Win32_Process -Filter ('ProcessId=' + $nodePid) -ErrorAction Stop
      $pp = Get-CimInstance Win32_Process -Filter ('ProcessId=' + $pi.ParentProcessId) -ErrorAction Stop
      $parent = $pp.Name
    } catch { }
  }
  Write-Log ('start (' + $Why + '): ' + $how + ' at ' + (Get-Date).ToString('yyyy-MM-dd HH:mm:ss') + ' - stopped tree gone at ' + $stoppedAt.ToString('yyyy-MM-dd HH:mm:ss') + ', node pid ' + $nodePid + ' parent ' + $parent)
  return $true
}

# Row 406: if this wrapper cannot stop the node it may not apply the update, so
# do not start a stop it is going to lose. When an elevated GPN-Update task
# exists and this run is NOT elevated, hand the cycle to the task and leave.
# Box 1, 2026-12-11 11:48 -> 11:52: the unelevated Startup fallback logged seven
# 'Access is denied' taskkill lines, REFUSING to apply and FAILED (exit 1) for a
# node the elevated task replaced cleanly 12 minutes later. The check is the
# token's real elevation, not the task's RunLevel: HighestAvailable degrades
# silently to a limited token when UAC consent cannot be granted (locked or
# disconnected session), which is exactly how the 12:03 task run succeeded while
# the 11:48 fallback run failed against the same PIDs.
function Test-IsElevated {
  try {
    $id = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    return (New-Object System.Security.Principal.WindowsPrincipal($id)).IsInRole(
      [System.Security.Principal.WindowsBuiltInRole]::Administrator)
  } catch { return $false }
}
function Get-UpdateTaskRunLevel {
  try { return [string](Get-ScheduledTask -TaskName $UpdateTask -ErrorAction Stop).Principal.RunLevel }
  catch { return '' }
}
if (-not (Test-IsElevated)) {
  $taskLevel = Get-UpdateTaskRunLevel
  if ($taskLevel -ieq 'Highest') {
    $recent = $false
    try {
      if (Test-Path -LiteralPath $HandoffStamp) {
        $age = ([DateTime]::UtcNow - (Get-Item -LiteralPath $HandoffStamp).LastWriteTimeUtc).TotalSeconds
        $recent = ($age -ge 0 -and $age -lt 90)
      }
    } catch { }
    if ($recent) {
      Write-Log 'handoff: the GPN-Update task ran this wrapper without elevation - an unelevated run cannot stop the elevated node tree, so nothing is done this cycle (no alarm: the elevated run of the same release is the one that applies it)'
      exit 0
    }
    try { New-Item -ItemType Directory -Force -Path (Split-Path -Parent $HandoffStamp) | Out-Null } catch { }
    try { Set-Content -LiteralPath $HandoffStamp -Value ((Get-Date).ToString('yyyy-MM-dd HH:mm:ss')) -Encoding ascii } catch { }
    $runRc = 3
    try { & schtasks /Run /TN $UpdateTask 2>&1 | Out-Null; $runRc = $LASTEXITCODE } catch { $runRc = 3 }
    if ($runRc -eq 0) {
      Write-Log ('handoff: this run is not elevated and cannot stop the elevated node tree - handed the cycle to the elevated ' + $UpdateTask + ' task (schtasks /Run rc=0) instead of failing a stop it would lose')
      exit 0
    }
    Write-Log ('handoff: not elevated and schtasks /Run ' + $UpdateTask + ' returned ' + $runRc + ' - continuing unelevated (the stop below may be refused)')
  }
}

# One updater at a time: two instances would extract into the same versions
# directory and race on the `current` junction. The task also sets
# MultipleInstances=IgnoreNew, but a manual run can still overlap.
$lock = $null
try {
  $lock = [System.IO.File]::Open($LockPath, [System.IO.FileMode]::OpenOrCreate,
                                 [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
} catch {
  Write-Log 'another GPN-Update run is still in progress - exiting without changes'
  exit 0
}

try {
  Write-Log 'update check started'
  # #234: baseline for "a record written during this attempt". Seconds, so it
  # survives a rotated or truncated ledger (unlike a byte offset).
  $cycleStartUnix = [long]([DateTime]::UtcNow - [DateTime]'1970-01-01').TotalSeconds

  # Identity of this boot, for the updater's once-per-release attempt record.
  # Empty on failure, which makes the record fail open rather than block forever.
  try {
    $os = Get-CimInstance -ClassName Win32_OperatingSystem -ErrorAction Stop
    $env:GPN_BOOT_ID = 'win-' + $os.LastBootUpTime.ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
  } catch { $env:GPN_BOOT_ID = '' }

  # Heal the launcher first: a box whose launcher still execs bin\gpn_node.exe
  # would apply this update and then keep running the old build (box 3,
  # 2026-11-14). Idempotent, so doing it every cycle is free.
  Repair-Launcher

  # Run the updater from a private copy OUTSIDE the install dir. Windows locks a
  # running .exe, so an updater executed as C:\gpn\bin\gpn_update.exe can never
  # rename the new gpn_update.exe into place: apply failed on that last file,
  # `current` had already moved so the node ran the new build while the install
  # dir stayed MIXED, and the cycle reported FAILED every hour (box 3, 2026-11-15).
  # From a copy, every file in the target dir is replaceable.
  $updaterSrc = Join-Path $BinDir 'gpn_update.exe'
  if (-not (Test-Path -LiteralPath $updaterSrc)) {
    Show-UpdateFailure 1 'update check' ('gpn_update.exe is missing from ' + $BinDir)
    exit 1
  }
  $RunDir = Join-Path $InstallDir 'data\update\run'
  New-Item -ItemType Directory -Force -Path $RunDir | Out-Null
  $updater = Join-Path $RunDir 'gpn_update.exe'
  try {
    Copy-Item -LiteralPath $updaterSrc -Destination $updater -Force -ErrorAction Stop
  } catch {
    # A copy that cannot be refreshed is still usable if one is already there.
    if (-not (Test-Path -LiteralPath $updater)) {
      Show-UpdateFailure 1 'update check' ('could not stage the updater into ' + $RunDir + ': ' + $_.Exception.Message)
      exit 1
    }
    Write-Log ('could not refresh the updater copy (' + $_.Exception.Message + ') - using the existing one')
  }

  # Install into C:\gpn\bin and keep the version trees beside the node's own
  # state (the supervisor uses <base>\update too), not in a per-user folder.
  $env:GPN_UPDATE_DIR = Join-Path $InstallDir 'data\update'
  $env:GPN_UPDATE_TARGET_DIR = $BinDir

  # #208: a box installed before the firewall rules existed (or one where a
  # security tool removed them) stays healthy and silent -- it peers with nobody
  # and no log line says why. Heal on every cycle, before anything can fail; one
  # line records whether the rules were created or already present. Best-effort
  # by design: an update must never fail because a rule could not be written,
  # and no elevation prompt may appear from a hidden task (GPN_NO_ELEVATE).
  $fwHelper = Join-Path $InstallDir 'fix-firewall.ps1'
  if (Test-Path $fwHelper) {
    try {
      $env:GPN_NO_ELEVATE = '1'
      $fwLines = @(& powershell -NoProfile -ExecutionPolicy Bypass -File $fwHelper 2>&1 | ForEach-Object { [string]$_ })
      foreach ($l in $fwLines) { if ($l.Trim()) { Write-Log ($l.Trim()) } }
    } catch {
      Write-Log ('firewall: helper failed - ' + $_.Exception.Message)
    } finally {
      Remove-Item Env:GPN_NO_ELEVATE -ErrorAction SilentlyContinue
    }
  }

  $checkLines = & $updater --check 2>&1 | ForEach-Object { [string]$_ }
  $check = $LASTEXITCODE
  foreach ($l in $checkLines) { if ($l.Trim()) { Write-Log ('check: ' + $l.Trim()) } }

  if ($check -eq 0) {
    Write-Log 'up to date - nothing to do (node NOT restarted)'
    exit 0
  }
  if ($check -eq 2) {
    Write-Log 'release manifest unreachable - will retry on the next cycle (node NOT restarted)'
    exit 0
  }
  # Row 278: `--check` answers the whole decision, including the policy, canary
  # and retry-backoff gates. `5` means the release is available and this node
  # may not install it yet -- a decision that needs no file unlocked, so the
  # node is NOT stopped (the hold reason is already in the `check:` lines above)
  # and the next cycle asks again. Before this, every pending release cost every
  # non-canary node a taskkill of the whole provider tree plus a restart, hourly.
  if ($check -eq 5) {
    Write-Log 'holding - the release is available but not installable on this node yet (node NOT restarted)'
    exit 0
  }
  if ($check -ne 3) {
    Show-UpdateFailure $check 'update check' 'the signed manifest was rejected or could not be read'
    exit 1
  }

  # #236: if Windows is going down, the whole cycle is doomed -- the stop, the
  # apply and the start all happen inside a session that is ending, and the
  # start is what gets refused (0xC000026B). Leave the install alone, leave the
  # node running, and let the next cycle after resume apply it normally.
  $sd = Get-ShutdownState
  # #237: reboot-pending markers are notes, never a deferral.
  if ($sd.Notes -and @($sd.Notes).Count -gt 0) {
    foreach ($n in @($sd.Notes)) { Write-Log ('note: ' + $n) }
  }
  if ($sd.Pending) {
    Write-Log ('deferred: system is shutting down - ' + $sd.Why)
    Write-Log 'the node was NOT stopped and nothing was installed - the next update cycle after the restart applies it normally'
    exit 75
  }

  # Row 390: download and verify the new tree WHILE the node keeps running, so
  # the box is not down for the whole (hundreds of MB) download. --prepare does
  # not touch `current`, the install dir or any process; the stop below is then
  # only long enough for --apply to re-verify and swap the staged tree.
  Write-Log 'update available - pre-staging the download while the node keeps running'
  $prepareLines = & $updater --prepare 2>&1 | ForEach-Object { [string]$_ }
  $prepare = $LASTEXITCODE
  foreach ($l in $prepareLines) { if ($l.Trim()) { Write-Log ('prepare: ' + $l.Trim()) } }
  if ($prepare -ne 0) {
    # Nothing was staged and nothing was touched. Leave the node running and
    # retry next cycle rather than stopping a healthy box for a download that
    # cannot complete (mirror 5xx, disk full, manifest changed mid-cycle).
    Write-Log ('pre-staging did not complete (exit ' + $prepare + ') - the node was NOT stopped; the next cycle retries')
    Show-UpdateFailure $prepare 'pre-stage the update' 'the release could not be downloaded; this build keeps running'
    exit 1
  }
  Write-Log 'pre-staged - stopping GPN-Node for the short swap'
  # `schtasks /End` does not stop the detached supervisor tree (measured 2026-12-07
  # on box 3: /End returned 0 and all seven gpn* processes were still alive past a
  # 150 s budget), so the wait is only a courtesy for a graceful exit that can
  # arrive; the force-kill below is the real stop. A short wait keeps the planned
  # outage short instead of paying the old 60 s for nothing every update.
  $stopped = Stop-NodeTree 15
  if (-not $stopped) {
    # Applying now would install the new tree, fail to start it (the old node
    # still owns the ports and the exe handles), and burn this boot's only
    # attempt on a rollback -- the loop this row exists to stop. Leave the
    # install untouched instead.
    Write-Log 'REFUSING to apply: gpn processes survived the stop, so the new build could not start.'
    Write-Log 'The install is unchanged and the current build keeps running. Cause: an elevated node (-RL HIGHEST) that this non-elevated task cannot kill; reboot, or run the update from an elevated shell.'
    [void](Start-NodeAfterStop 'restore after a refused stop' 10)
    Show-UpdateFailure 1 'stop the node for the update' 'the node could not be stopped, so nothing was installed and this build keeps running'
    exit 1
  }

  $applyLines = & $updater --apply 2>&1 | ForEach-Object { [string]$_ }
  $apply = $LASTEXITCODE
  foreach ($l in $applyLines) { if ($l.Trim()) { Write-Log ('apply: ' + $l.Trim()) } }

  # ALWAYS start the node again -- even when the update failed. Restarting
  # before any dialog also means a modal message box can never keep it down.
  # #233: only after the old tree is provably gone, and detached from this
  # wrapper's console. Row 399: apply's restart stage may have started the new
  # tree already, so a live gpn* process answering the expected version counts
  # as "up", never as a failed start.
  $expect = Get-ExpectedVersion
  if (-not (Start-NodeAfterStop 'after apply' 60 $expect)) {
    Write-Log 'could not start GPN-Node - start it by hand: schtasks /Run /TN GPN-Node'
    Show-UpdateFailure 1 'start GPN-Node' 'the node was stopped for the update but could not be started again'
  }

  if ($apply -eq 3) {
    # #203: the updater says exactly why it is waiting and until when; carry
    # that line into the log instead of a generic "declined". A policy refusal
    # (GPN_AUTO_UPDATE=0 / required minimum) has no retry clock, so it gets the
    # policy wording.
    $decline = @($applyLines | Where-Object { $_ -match 'declined until|not retrying|GPN_AUTO_UPDATE=0|cap the update' } | Select-Object -First 1)
    if ($decline -and ([string]$decline).Trim()) {
      Write-Log ('update declined: ' + ([string]$decline).Trim() + ' - node restarted on the current build')
    } else {
      Write-Log 'update declined (policy: GPN_AUTO_UPDATE=0, or nothing to install) - node restarted on the current build'
    }
    exit 0
  }
  if ($apply -ne 0) {
    # Row 345: gpn_update --apply exits with one code per stage, so the log can
    # name which step failed instead of repeating "Access is denied".
    $stage = ''
    switch ($apply) {
      10 { $stage = ' (stage: download)' }
      11 { $stage = ' (stage: verify)' }
      12 { $stage = ' (stage: extract)' }
      13 { $stage = ' (stage: swap)' }
      14 { $stage = ' (stage: restart)' }
      default { $stage = '' }
    }
    Show-UpdateFailure $apply ('gpn_update --apply' + $stage) 'the new release was not installed; the node is back on the previous build'
    exit 1
  }

  # "Applied" is a statement about files on disk. The update is DONE only when
  # the running node reports the installed version -- download, verify, stop,
  # switch, start, CONFIRM is the whole cycle. The first start after an update
  # gets the long window (the DAG is rebuilt), and the confirm may remediate the
  # known causes once before we roll back (#207).
  $expect = Get-ExpectedVersion
  $confirm = Confirm-Update -Expect $expect -FirstStart $true
  if ($confirm -and $confirm.Ok) {
    Write-Log ('CONFIRMED: ' + $confirm.Version + ' is running (rpc ' + $RpcUrl + ') after ' + $confirm.ElapsedSecs + ' s')
    # The attempt is consumed only now, and the pending marker is cleared with
    # it (#207).
    $pendingMarker = Join-Path $InstallDir 'data\update\pending-update.json'
    if (Test-Path -LiteralPath $pendingMarker) {
      try { Remove-Item -LiteralPath $pendingMarker -Force -ErrorAction Stop; Write-Log 'cleared pending-update.json' }
      catch { Write-Log ('could not clear pending-update.json: ' + $_.Exception.Message) }
    }
    Write-Log 'update cycle complete'
    exit 0
  }

  $failureLine = 'signal=' + $confirm.Signal + ' after ' + $confirm.ElapsedSecs + 's - ' + $confirm.Reason
  # #234: the confirm reason is a symptom ("no process ever appeared"); the
  # node's own record names the cause. Quote it when this attempt produced one.
  $causeNote = Get-ExitCauseNote (Get-StartEvidence) $cycleStartUnix
  if ($causeNote) {
    $failureLine = $failureLine + '; ' + $causeNote
    Write-Log ('confirm cause: ' + $causeNote)
  }
  Write-Log ('NOT CONFIRMED: ' + $failureLine)

  # #235: classify BEFORE any rollback. A loader/teardown status says the
  # environment refused the image, so the build is not the suspect and rolling
  # back only replaces a good build with an older one that is refused the same
  # way (5th machine, 2026-11-21). Retry once after 10 s; if it is still
  # refused, report `deferred:` and leave the new build installed.
  $loader = Get-LoaderExit (Get-StartEvidence) $cycleStartUnix
  if ($loader -and $loader.Defer) {
    Write-Log ('start refused at load: ' + $loader.Hex + ' ' + $loader.Name + ' - ' + $loader.Why)
    Write-Log ('not rolling back: ' + $loader.Hex + ' is the environment refusing the process, not a bad build')
    Write-Log 'retry after 10s (the retry this class gets instead of a rollback)'
    Start-Sleep -Seconds 10
    [void](Start-NodeAfterStop 'deferred retry' 30)
    $deferRes = Confirm-Running -Expect $expect -WindowSecs $ConfirmFirstStartSecs -CeilingSecs $ConfirmCeilingSecs
    if ($deferRes) {
      Write-Log ('CONFIRMED after the deferred retry: ' + $deferRes.Version + ' is running after ' + $deferRes.ElapsedSecs + ' s')
      $deferMarker = Join-Path $InstallDir 'data\update\pending-update.json'
      if (Test-Path -LiteralPath $deferMarker) {
        try { Remove-Item -LiteralPath $deferMarker -Force -ErrorAction Stop } catch { }
      }
      Write-Log 'update cycle complete'
      exit 0
    }
    $deferMsg = $loader.Line + '; retried once after 10 s and it was still refused; ' + $expect +
                ' stays installed and NO rollback was attempted - the next cycle starts it normally'
    Show-UpdateDeferred 'confirm the new version' $deferMsg
    exit 75
  }
  if ($loader) {
    $failureLine = $failureLine + '; the node exited at load with ' + $loader.Hex + ' ' + $loader.Name + ' (' + $loader.Why + ')'
    Write-Log ('start failed at load: ' + $loader.Hex + ' ' + $loader.Name + ' - ' + $loader.Why + ' (not an environment refusal; rolling back)')
  }

  Write-Log 'rolling back to the previous version and restarting it - a box must not be left on a build that does not come up'
  $rb = Invoke-Rollback
  foreach ($l in $rb.Lines) { if ($l.Trim()) { Write-Log ('rollback: ' + $l.Trim()) } }
  if (-not $rb.Ok) {
    Write-Log 'rollback failed - restarting whatever is installed'
  }
  & schtasks /End /TN $NodeTask 2>&1 | Out-Null
  if (Wait-NodeExit 60) { Write-Log 'node stopped for the rollback' }
  else {
    Write-Log 'the node survived the stop for the rollback - ending the worker tree'
    if (-not (Stop-NodeTree 10)) { Write-Log 'WARNING: the node is still running; the rollback restart may not take effect' }
  }
  [void](Start-NodeAfterStop 'rollback' 30)
  $back = Get-ExpectedVersion
  # Rollback confirmation is a plain gate: the single remediation was already
  # spent on the new build, and the rule is one per update.
  $backRes = Confirm-Running -Expect $back -WindowSecs $ConfirmFirstStartSecs -CeilingSecs $ConfirmCeilingSecs
  if ($backRes) {
    Write-Log ('CONFIRMED after rollback: ' + $backRes.Version + ' is running after ' + $backRes.ElapsedSecs + ' s')
    Show-UpdateFailure 1 'confirm the new version' ($failureLine + '; now running ' + $backRes.Version)
    exit 1
  }

  # The rollback did not come up either. Start the previous version ONCE MORE
  # and leave it; never end with the node stopped and no message.
  Write-Log ('rollback did not confirm: signal=' + $script:ConfirmSignal + ' - ' + $script:ConfirmReason + '; starting ' + $back + ' once more and leaving it')
  & schtasks /End /TN $NodeTask 2>&1 | Out-Null
  [void](Stop-NodeTree 30)
  [void](Start-NodeAfterStop 'rollback retry' 30)
  $backRes2 = Confirm-Running -Expect $back -WindowSecs $ConfirmFirstStartSecs -CeilingSecs $ConfirmCeilingSecs
  if ($backRes2) {
    Write-Log ('CONFIRMED after the second rollback start: ' + $backRes2.Version + ' is running after ' + $backRes2.ElapsedSecs + ' s')
    Show-UpdateFailure 1 'confirm the new version' ($failureLine + '; now running ' + $backRes2.Version)
    exit 1
  }

  $ev = Get-StartEvidence
  $tail3 = @($ev.Tail | Select-Object -Last 3)
  $exitNote = 'last-exit.json has no usable record'
  if ($ev.LastExit) {
    try {
      $j = $ev.LastExit | ConvertFrom-Json
      $exitNote = 'last exit: ' + $j.kind + ' - ' + $j.detail
    } catch { $exitNote = 'last exit: ' + ([string]$ev.LastExit) }
  }
  $downMsg = $failureLine + '; rollback ' + $back + ' did not confirm either; ' + $exitNote + '; last log: ' + ($tail3 -join ' | ')
  Write-Log ('NODE DOWN - manual intervention: ' + $downMsg)
  Show-UpdateFailure 1 'confirm the new version - node down' $downMsg
  exit 1
}
catch {
  # The header promises "a failed update still restarts: a box with nothing
  # running is worse than a box on the previous build". A terminating error is
  # the one path that used to break that promise (box 1, 2026-11-17: a crash in
  # Stop-NodeTree left the box with no node at all). Make it mechanical.
  Write-Log ('UNEXPECTED: ' + $_.Exception.Message)
  Write-Log ('at: ' + $_.InvocationInfo.PositionMessage)
  try { [void](Start-NodeAfterStop 'recovery from an unexpected error' 10) } catch { try { & schtasks /Run /TN $NodeTask 2>&1 | Out-Null } catch { } }
  Write-Log 'GPN-Node start attempted (recovery from an unexpected error)'
  exit 1
}
finally {
  if ($lock) { $lock.Close() }
}
'@

# The task XML is used instead of `schtasks /SC DAILY /RI 360` for one reason:
# the CLI cannot express jitter. The ScheduledTasks module's
# `New-ScheduledTaskTrigger -RandomDelay` only dithers the INITIAL StartBoundary;
# `<RandomDelay>` inside `<Repetition>` is what Task Scheduler applies to every
# repetition (hourly during the 2026-11-12 review window). Writing the XML directly works on stock Windows 10/11,
# needs no module, and (with /F) replaces the task wholesale, so re-running the
# installer cannot leave a second task or a duplicate trigger behind.
$UpdateTaskXml = @'
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>GPN auto-update: checks the signed release manifest every hour (temporary review cadence) and, when a newer release exists, stops GPN-Node, applies the update and starts the node again.</Description>
    <URI>\GPN-Update</URI>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>2020-01-01T00:00:00</StartBoundary>
      <Enabled>true</Enabled>
      <ScheduleByDay>
        <DaysInterval>1</DaysInterval>
      </ScheduleByDay>
      <Repetition>
        <Interval>PT1H</Interval>
        <Duration>P1D</Duration>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <!-- Per-repetition jitter is NOT expressible in Task Scheduler XML.
           `<RandomDelay>` is only legal directly under a trigger, and the
           schema rejects it inside `<Repetition>`:
             (18,11):RandomDelay:  ->  "the task XML contains an unexpected node"
           That single element is why GPN-Update answered "Access is denied /
           task XML is malformed" and never registered on any box, so every
           box fell back to the logon-time PowerShell loop. The jitter that
           matters (spreading downloads) is done by the node's own spread seed,
           so this only needs to dither the daily activation. -->
      <RandomDelay>PT10M</RandomDelay>
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>__USER__</UserId>
      <LogonType>InteractiveToken</LogonType>
      <!-- HighestAvailable, NOT LeastPrivilege. This task's first job is to stop
           GPN-Node, and GPN-Node is registered with -RL HIGHEST: a
           medium-integrity updater cannot terminate a high-integrity process.
           Box 1, 2026-11-17 07:11:39: every gpn process answered
           "could not be terminated. Reason: Access is denied.", the wrapper
           logged REFUSING to apply and the box could never update itself while
           the node was up (the one successful cycle, 05:45, only worked because
           an earlier crash had left the node stopped). The installer that writes
           this XML is elevated (it registers GPN-Node with HIGHEST), so the
           request is grantable; a standard account still falls back to the
           Startup-shortcut loop when registration is refused. A double hyphen
           inside an XML comment is not well-formed XML, and schtasks then
           answers rc=1 on every box: 2026-11-22, that is exactly why the task
           could never be re-registered at Highest until this line was fixed. -->
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT2H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>wscript.exe</Command>
      <Arguments>"__HIDDEN__"</Arguments>
    </Exec>
  </Actions>
</Task>
'@

function Write-UpdateWrapper {
  $text = $UpdateWrapperTemplate.Replace('__INSTALL_DIR__', $InstallDir)
  Invoke-Step "write $UpdateScript" {
    Set-Content -Path $UpdateScript -Value $text -Encoding ascii
  }
  Say "auto-update wrapper written: $UpdateScript"
}

function Register-UpdateTask {
  $user = ''
  try { $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name } catch { }
  if (-not $user) { $user = "$env:USERDOMAIN\$env:USERNAME" }
  $xmlText = $UpdateTaskXml.Replace('__HIDDEN__', $HiddenUpdate).Replace(
    '__USER__', [System.Security.SecurityElement]::Escape($user))

  if ($WhatIf) {
    Write-Host "[whatif] register scheduled task $UpdateTask (every 1h, random delay 10m) -> $UpdateScript" -ForegroundColor Cyan
    return $true
  }

  # The scheduled task can only express one install per task NAME. A second
  # install on the same box must not silently repoint the first one's autostart.
  $foreignUpdate = Get-ForeignTaskDir $UpdateTask
  if ($foreignUpdate) {
    Warn "$UpdateTask belongs to the install at '$foreignUpdate' -- NOT touching it (this install is $InstallDir)"
    Warn 'This install will not auto-update until the other install is removed or its task is renamed.'
    return $false
  }

  # A malformed task XML must fail here with the parser's own words, not as
  # schtasks rc=1 (which reads like a permissions problem). Box 1, 2026-11-22:
  # a "--" inside the XML comment below made every registration attempt rc=1,
  # so this task was never re-registered at Highest and the box silently fell
  # back to the Startup loop -- the exact defect item 238 was opened for.
  try {
    $doc = New-Object System.Xml.XmlDocument
    $doc.LoadXml($xmlText)
    [void]$doc.SelectSingleNode("/*[local-name()='Task']/*[local-name()='Principals']/*[local-name()='Principal']/*[local-name()='RunLevel']")
  } catch {
    Warn "the $UpdateTask task XML is not well-formed XML ($($_.Exception.Message)) -- fix install.ps1; not registering a broken definition"
    return $false
  }

  $xmlPath = Join-Path $env:TEMP 'gpn-update-task.xml'
  Set-Content -Path $xmlPath -Value $xmlText -Encoding Unicode
  $rc = Invoke-Schtasks @('/Create', '/TN', $UpdateTask, '/XML', $xmlPath, '/F')
  Remove-Item -Force $xmlPath -ErrorAction SilentlyContinue
  if ($rc -ne 0) {
    Warn "could not register $UpdateTask (rc=$rc) -- this box will NOT auto-update; re-run install.ps1 as the logged-in user (not elevated, and not as another account)"
    return $false
  }
  Say "scheduled task $UpdateTask registered (every 1h +/- 10 min, MultipleInstances=IgnoreNew)"
  # Row 406: a box that once fell back to the Startup loop keeps that loop forever
  # unless it is removed, and the loop is unelevated -- it can never stop the
  # elevated node tree. Box 1 ran BOTH for weeks: the task applied each release,
  # and the loop logged 'Access is denied' + 'FAILED: stop the node for the update'
  # an hour earlier on the same PIDs, so every release looked like a broken
  # auto-updater while it was in fact working. Registering the task is the moment
  # the fallback stops being needed.
  Remove-UpdateFallback
  return $true
}

# #238: the update task must run at the node task's integrity level.
#
# Box 1, 2026-11-22 03:15 PT: `GPN-Update` was registered at RunLevel=Limited
# (2026-11-01, an older installer) while `GPN-Node` runs at Highest. The
# updater's Stop-NodeTree could not terminate the node ("Access is denied - it
# may be elevated"), the wrapper correctly refused to apply, and the box stayed
# on 0.3.66 while every check step succeeded -- a silent permanent non-updater.
#
# The XML has said HighestAvailable since 2026-11-17, so the XML is not the
# proof: the LIVE task is. Ask the task after registering, replace it once if the
# answer is lower, and say plainly if it is still lower.
function Get-TaskRunLevel {
  param([string]$Name)
  try {
    $t = Get-ScheduledTask -TaskName $Name -ErrorAction Stop
    return [string]$t.Principal.RunLevel
  } catch { return '' }
}

function Assert-UpdateTaskElevation {
  param([scriptblock]$RunLevelProbe = $null, [scriptblock]$Reregister = $null)
  $probe = $RunLevelProbe
  if (-not $probe) { $probe = { param($n) Get-TaskRunLevel $n } }
  $update = [string](& $probe $UpdateTask)
  $node = [string](& $probe $NodeTask)
  if (-not $update) {
    Warn "could not read $UpdateTask's RunLevel (ScheduledTasks module unavailable?) -- cannot verify it can stop $NodeTask"
    return $false
  }
  if ($update -ieq 'Highest') {
    Say "$UpdateTask runs at RunLevel=Highest (can stop $NodeTask, RunLevel='$node')"
    return $true
  }
  Warn "$UpdateTask runs at RunLevel=$update while $NodeTask runs at RunLevel='$node' -- the updater cannot stop the node it replaces"
  Warn 'replacing the task once with the installer XML (/F), then re-asking'
  $rr = $Reregister
  if (-not $rr) { $rr = { Register-UpdateTask } }
  [void](& $rr)
  $again = [string](& $probe $UpdateTask)
  if ($again -ieq 'Highest') {
    Say "$UpdateTask now runs at RunLevel=Highest after re-registration"
    return $true
  }
  Warn "STILL RunLevel=$again after re-registration -- this box will not auto-update while the node is elevated. Run install.ps1 from an elevated shell for this user."
  return $false
}

# -- Update fallback: a Startup shortcut when Task Scheduler refuses ---------
# 2026-11-08: on box 2 and box 4 (and box 1) `schtasks /Create` answers "Access
# is denied" for a standard account, so GPN-Update never registers and the box
# silently never updates -- every fix this week then needed a human to reinstall
# by hand. The node's own in-process updater covers the case where it is running
# at the check hour, but it cannot cover a machine that is switched on later.
# A per-user Startup shortcut needs no privileges and does the same job: run the
# existing wrapper, sleep ~1 h with jitter, repeat (temporary review cadence).
function Write-UpdateFallback {
  if ($WhatIf) {
    Write-Host "[whatif] write update loop + Startup shortcut (no Task Scheduler needed)" -ForegroundColor Cyan
    return $true
  }
  $loop = Join-Path $InstallDir 'update-loop.ps1'
  $body = @'
# update-loop.ps1 -- generated by install.ps1; do not hand-edit.
# Fallback for accounts that cannot register the GPN-Update scheduled task.
# Runs the same wrapper the task would run, then sleeps ~1 h (+/- 10 min jitter,
# so a fleet started together does not stampede the release host).
# TEMPORARY hourly cadence (2026-11-12): reverts with DEFAULT_CHECK_HOURS.
$wrapper = Join-Path $PSScriptRoot 'update-and-restart.ps1'
$log = Join-Path $PSScriptRoot 'update-loop.log'
function Note($m) { try { Add-Content -Path $log -Value ((Get-Date).ToString('yyyy-MM-dd HH:mm:ss') + ' ' + $m) } catch { } }
# The Startup shortcut can start this at logon while one is already running
# (the box was fixed by hand / an older loop survived). One loop is the point:
# two would double the checks and the restarts.
try {
  $me = [System.Diagnostics.Process]::GetCurrentProcess().Id
  $other = @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" -ErrorAction Stop |
    Where-Object { $_.CommandLine -like '*update-loop.ps1*' -and $_.ProcessId -ne $me })
  if ($other.Count -gt 0) {
    Note ('another update loop is already running (pid ' + $other[0].ProcessId + ') - exiting')
    exit 0
  }
} catch { }
Note 'update loop started (Startup shortcut; Task Scheduler unavailable)'
while ($true) {
  try {
    & powershell -NoProfile -ExecutionPolicy Bypass -File $wrapper | Out-Null
    Note ('wrapper exit ' + $LASTEXITCODE)
  } catch { Note ('wrapper failed: ' + $_.Exception.Message) }
  $sleep = 1 * 3600 + (Get-Random -Minimum -600 -Maximum 601)
  Note ('next update check in ' + [int]($sleep / 60) + ' min')
  Start-Sleep -Seconds $sleep
}
'@
  Invoke-Step "write $loop" { Set-Content -Path $loop -Value $body -Encoding ascii }

  $lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'GPN Update.lnk'
  try {
    $ws = New-Object -ComObject WScript.Shell
    $sc = $ws.CreateShortcut($lnk)
    $sc.TargetPath = 'powershell.exe'
    $sc.Arguments = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File ""$loop"""
    $sc.WorkingDirectory = $InstallDir
    $sc.WindowStyle = 7
    $sc.Description = 'GPN auto-update (Startup shortcut: the scheduled task could not be registered)'
    $sc.Save()
    Say "auto-update via Startup shortcut: $lnk (runs at logon, then ~6-hourly)"
    return $true
  } catch {
    Warn ("could not write the update Startup shortcut: " + $_.Exception.Message)
    return $false
  }
}

# Remove the Startup-shortcut fallback (row 406). Idempotent: a box that never
# had it is untouched, and a box that has it gets exactly one log line saying what
# was removed, so the log still explains why the hourly loop stopped.
function Remove-UpdateFallback {
  $removed = @()
  try {
    $lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'GPN Update.lnk'
    if (Test-Path -LiteralPath $lnk) {
      Remove-Item -LiteralPath $lnk -Force -ErrorAction Stop
      $removed += 'GPN Update.lnk'
    }
  } catch { Warn ('could not remove the update Startup shortcut: ' + $_.Exception.Message) }
  # The loop is a live powershell process; killing the shortcut alone leaves it
  # running until the next logon. Identify it by its command line, never by name.
  try {
    $loops = @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" -ErrorAction Stop |
      Where-Object { $_.CommandLine -like '*update-loop.ps1*' })
    foreach ($p in $loops) {
      try { Stop-Process -Id $p.ProcessId -Force -ErrorAction Stop; $removed += ('update-loop pid ' + $p.ProcessId) }
      catch { Warn ('could not stop update-loop pid ' + $p.ProcessId + ': ' + $_.Exception.Message) }
    }
  } catch { }
  if ($removed.Count -gt 0) {
    Say ('removed the unelevated update fallback (' + ($removed -join ', ') + ') - the scheduled task is now the only updater')
  } else {
    Say 'no unelevated update fallback present - the scheduled task is the only updater'
  }
}

function Test-NodeUp {
  try {
    Invoke-RestMethod 'http://127.0.0.1:8099/' -TimeoutSec 2 | Out-Null
    return $true
  } catch { }
  try {
    $body = '{"jsonrpc":"2.0","id":1,"method":"system_health","params":[]}'
    Invoke-RestMethod -Uri 'http://127.0.0.1:9944' -Method Post -Body $body `
      -ContentType 'application/json' -TimeoutSec 2 | Out-Null
    return $true
  } catch { }
  return $false
}

function Wait-NodeUp {
  param([int]$Seconds = 90)
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    if (Test-NodeUp) { return $true }
    Start-Sleep -Seconds 2
  }
  return $false
}

# ------------------------------------------------- #259: did it actually start?
# `schtasks /Run` exits 0 as soon as the task is handed to the scheduler. For a
# task whose principal is Interactive, with no logged-in desktop session, that
# hand-off succeeds and nothing ever runs: the task sits in Ready with
# LastTaskResult 267011 (0x41303, "task has not yet run"), no gpn-node process
# exists and no node.log is written. The installer used to print
# "node started (GPN-Node)" on the strength of that rc=0 (found 2026-11-24 on
# GPN-209, headless Hyper-V guest). rc=0 is not a witness; a live process or a
# answering RPC is.
# A gpn-node process on this machine, or $null. Deliberately its own function:
# Get-NodeProcess lives inside the start-gpn.ps1 template string, so it is not
# in the installer's own scope (checked with the AST, 2026-11-24).
function Get-LiveNodeProcess {
  @(Get-Process -Name 'gpn_node','gpn-node' -ErrorAction SilentlyContinue) | Select-Object -First 1
}

function Get-NodeTaskDiagnosis {
  param([string]$Name = 'GPN-Node')
  $d = [pscustomobject]@{ State = ''; Principal = ''; UserId = ''; LastTaskResult = '' }
  try {
    $t = Get-ScheduledTask -TaskName $Name -ErrorAction Stop
    $d.State = [string]$t.State
    $d.Principal = [string]$t.Principal.LogonType
    $d.UserId = [string]$t.Principal.UserId
  } catch { }
  try {
    $d.LastTaskResult = [string](Get-ScheduledTaskInfo -TaskName $Name -ErrorAction Stop).LastTaskResult
  } catch { }
  return $d
}

# Bounded wait for a real witness that the node started. Returns
# { Started; Witness ('process'|'rpc'|'none'); Principal; UserId; State; LastTaskResult }.
# Probes are parameters so the headless case is testable without a Windows box.
function Confirm-NodeStarted {
  param(
    [int]$Seconds = 60,
    [int]$PollSeconds = 2,
    [scriptblock]$ProcessProbe = { Get-LiveNodeProcess },
    [scriptblock]$RpcProbe = { Test-NodeUp },
    [scriptblock]$TaskProbe = { Get-NodeTaskDiagnosis -Name $NodeTask },
    [string]$TaskName = 'GPN-Node'
  )
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ($true) {
    if (& $ProcessProbe) {
      return [pscustomobject]@{ Started = $true; Witness = 'process'; Principal = ''; UserId = ''; State = ''; LastTaskResult = '' }
    }
    if ((Get-Date) -ge $deadline) { break }
    Start-Sleep -Seconds $PollSeconds
  }
  if (& $RpcProbe) {
    return [pscustomobject]@{ Started = $true; Witness = 'rpc'; Principal = ''; UserId = ''; State = ''; LastTaskResult = '' }
  }
  # Statement-form on purpose: Windows PowerShell 5.1 rejects `if` inside a
  # hashtable literal, and this file must run under 5.1 (the site snippet does).
  $d = & $TaskProbe
  $principal = ''; $userId = ''; $state = ''; $ltr = ''
  if ($d) {
    $principal = [string]$d.Principal
    $userId = [string]$d.UserId
    $state = [string]$d.State
    $ltr = [string]$d.LastTaskResult
  }
  return [pscustomobject]@{
    Started        = $false
    Witness        = 'none'
    Principal      = $principal
    UserId         = $userId
    State          = $state
    LastTaskResult = $ltr
  }
}

# Verify the whole point of the task: a simulated reboot brings the node back
# with no user action. Run/up -> End/Ready -> Run/up again.
function Verify-NodeTask {
  Say 'verifying autostart: /Run -> up -> /End -> Ready -> /Run -> up'
  $ok = $true
  $rc = Invoke-Schtasks @('/Run', '/TN', $NodeTask)
  if ($rc -ne 0) { Warn "schtasks /Run failed (rc=$rc)"; $ok = $false }
  elseif (-not (Wait-NodeUp -Seconds 120)) { Warn 'the node did not come up after /Run'; $ok = $false }
  else { Say 'node is up after /Run' }

  $rc = Invoke-Schtasks @('/End', '/TN', $NodeTask)
  if ($rc -ne 0) { Warn "schtasks /End failed (rc=$rc)"; $ok = $false }
  Start-Sleep -Seconds 2
  $state = ''
  try { $state = (Get-ScheduledTask -TaskName $NodeTask -ErrorAction Stop).State.ToString() } catch { }
  if ($state -and $state -ne 'Ready') { Warn "task state after /End is '$state', expected Ready"; $ok = $false }
  elseif (-not $state) { Say 'task state check skipped (ScheduledTasks module unavailable)' }
  else { Say 'task state after /End: Ready' }

  $rc = Invoke-Schtasks @('/Run', '/TN', $NodeTask)
  if ($rc -ne 0) { Warn "second /Run failed (rc=$rc)"; $ok = $false }
  elseif (-not (Wait-NodeUp -Seconds 120)) { Warn 'the node did not come back after the second /Run'; $ok = $false }
  else { Say 'node is up again after the simulated reboot' }

  if ($ok) { Say 'autostart verification PASSED' }
  else { Warn 'autostart verification FAILED (see the lines above)' }
  return $ok
}

# ------------------------------------------------------------------ tasks ----
$script:NodeAutostart = 'none'   # 'task' | 'startup' | 'none'
# Does an existing scheduled task belong to a DIFFERENT install directory?
#
# 2026-11-16, box 1: installing into `C:\gpn-ci` re-pointed the live `GPN-Node`
# from `C:\gpn\hidden-launch.vbs` at `C:\gpn-ci\hidden-launch.vbs` (and
# `GPN-Update` likewise), because the reuse test only compared the run-as user
# (`Jeremy` vs `Jeremy Guo` did not match) and the fallback deleted and recreated
# the task. A second install on a box must never take over the first one's
# autostart: that silently stops the node the operator was watching.
#
# Returns the foreign install dir, or $null when the task is ours/absent.
function Get-ForeignTaskDir {
  param([string]$TaskName)
  $q = (& cmd /c "schtasks /Query /TN $TaskName /FO LIST /V 2>nul") -join "`n"
  if (-not $q -or $q -notmatch 'Task To Run:\s*(.+?)\r?\n') { return $null }
  $tr = $Matches[1]
  $path = $null
  if ($tr -match '([A-Za-z]:\\[^"'']*?hidden-launch\.vbs)') { $path = $Matches[1] }
  elseif ($tr -match '([A-Za-z]:\\[^"'']*?start-node\.cmd)') { $path = $Matches[1] }
  elseif ($tr -match '([A-Za-z]:\\[^"'']*?update-and-restart\.ps1)') { $path = $Matches[1] }
  if (-not $path) { return $null }
  $dir = (Split-Path -Parent $path).TrimEnd('\')
  if ($dir -eq $InstallDir.TrimEnd('\')) { return $null }
  return $dir
}

function Register-NodeTask {
  # Default: create the task at NORMAL privilege. The node binds only high ports
  # (30333/9944/8093/8094/8099), so it needs no admin rights -- and asking for
  # them (/RL HIGHEST) makes the create fail with rc=1 "Access is denied" from a
  # non-elevated shell, which is what broke the stock install on box 3. Elevated
  # installs used to also produce a task owned by Administrator that never fires
  # for the user who actually logs in. Opt in with -RunHighest if you want it.
  $createArgs = @('/Create', '/TN', $NodeTask, '/TR', "wscript.exe `"$HiddenLaunch`"", '/SC', 'ONLOGON', '/F')
  if ($RunHighest) { $createArgs += @('/RL', 'HIGHEST') }
  Invoke-Step "schtasks /Create /TN $NodeTask (/SC ONLOGON$(if ($RunHighest) { ' /RL HIGHEST' }))" {
    $foreign = Get-ForeignTaskDir $NodeTask
    if ($foreign) {
      Warn "$NodeTask belongs to the install at '$foreign' -- NOT touching it (this install is $InstallDir)"
      Warn "Register the autostart from that install, or uninstall it first. Nothing was changed."
      $script:NodeAutostart = 'none'
      return
    }
    # Reuse an existing task that already runs our launcher. A standard (non-admin)
    # Windows account gets "Access is denied" from /Create even when the task is
    # its own (measured 2026-11-04: `schtasks /Create /TN gpntest ... /F` fails on a
    # fresh box), so recreating what already works is both unnecessary and fatal.
    $existing = (& cmd /c "schtasks /Query /TN $NodeTask /FO LIST /V 2>nul") -join "`n"
    $existingTr = ''
    if ($existing -match 'Task To Run:\s*(.+?)\r?\n') { $existingTr = $Matches[1] }
    if ($existingTr -match 'hidden-launch\.vbs' -or $existingTr -match 'start-node\.cmd') {
      $ownerX = ''
      if ($existing -match 'Run As User:\s*(\S+)') { $ownerX = $Matches[1] }
      if (-not $ownerX -or ($ownerX -match [regex]::Escape($env:USERNAME))) {
        if ($existingTr -match 'hidden-launch\.vbs') {
          Say "$NodeTask already exists and runs the hidden launcher -- reusing it (not recreating)"
          $script:NodeAutostart = 'task'
          return
        }
        # An older task runs `cmd /c start-node.cmd --task` directly, which puts
        # a VISIBLE console on the user's desktop and dies when it is closed
        # (exit -1073741510). Retarget it at wscript.exe + hidden-launch.vbs.
        $retargeted = $false
        if (-not $WhatIf) {
          $tr = "wscript.exe `"$HiddenLaunch`""
          try {
            $a = New-ScheduledTaskAction -Execute 'wscript.exe' -Argument "`"$HiddenLaunch`""
            Set-ScheduledTask -TaskName $NodeTask -Action $a -ErrorAction Stop | Out-Null
            $retargeted = $true
          } catch { }
          if (-not $retargeted) {
            $rc2 = Invoke-Schtasks @('/Change', '/TN', $NodeTask, '/TR', $tr)
            $retargeted = ($rc2 -eq 0)
          }
          if (-not $retargeted) {
            $rc2 = Invoke-Schtasks @('/Create', '/TN', $NodeTask, '/TR', $tr, '/SC', 'ONLOGON', '/F')
            $retargeted = ($rc2 -eq 0)
          }
        }
        if ($retargeted -or $WhatIf) {
          Say "$NodeTask retargeted to the hidden launcher (no console window)"
          $script:NodeAutostart = 'task'
          return
        }
        Warn "could not retarget $NodeTask to the hidden launcher -- leaving it as-is"
      }
    }

    # A leftover task owned by ANOTHER account cannot be replaced by this one.
    # Try to clear it first (works when it is ours or we are elevated).
    $q = (& cmd /c "schtasks /Query /TN $NodeTask /FO LIST /V 2>nul") -join "`n"
    $owner = ''
    if ($q -match 'Run As User:\s*(\S+)') { $owner = $Matches[1] }
    if ($owner -and ($owner -notmatch [regex]::Escape($env:USERNAME))) {
      [void](Invoke-Schtasks @('/Delete', '/TN', $NodeTask, '/F'))
    }

    $rc = Invoke-Schtasks $createArgs
    if ($rc -ne 0 -and $RunHighest) {
      # Elevation was requested but is unavailable: the node does not need it.
      Warn "/RL HIGHEST was refused (no elevation) -- retrying at normal privilege"
      $plain = @('/Create', '/TN', $NodeTask, '/TR', "wscript.exe `"$HiddenLaunch`"", '/SC', 'ONLOGON', '/F')
      $rc = Invoke-Schtasks $plain
    }
    if ($rc -eq 0) { $script:NodeAutostart = 'task' }
    if ($rc -ne 0) {
      $q2 = (& cmd /c "schtasks /Query /TN $NodeTask /FO LIST /V 2>nul") -join "`n"
      $owner2 = ''
      if ($q2 -match 'Run As User:\s*(\S+)') { $owner2 = $Matches[1] }
      if ($owner2 -and ($owner2 -notmatch [regex]::Escape($env:USERNAME))) {
        # The task belongs to ANOTHER account (box 1, 2026-11-04: task owned by
        # 'Jeremy', install run as 'Jeremy Guo'). Deleting it needs elevation,
        # which we refuse to require -- so fall back to a per-user Startup
        # shortcut, which needs none and starts this node at logon regardless.
        $lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'GPN Node.lnk'
        try {
          $ws = New-Object -ComObject WScript.Shell
          $sc = $ws.CreateShortcut($lnk)
          $sc.TargetPath = 'powershell.exe'
          $sc.Arguments = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$(Join-Path $InstallDir 'start-gpn.ps1')`" -NoWait"
          $sc.WorkingDirectory = $InstallDir
          $sc.WindowStyle = 7
          $sc.Description = 'GPN node (Startup shortcut: the scheduled task belongs to another account)'
          $sc.Save()
          $script:NodeAutostart = 'startup'
          Warn ("$NodeTask belongs to '$owner2', not '$env:USERNAME' -- left it alone and " +
                "registered a Startup shortcut instead: $lnk")
          Warn ("If '$owner2' also logs in here, its task will start a SECOND node on the " +
                "same ports. Remove it once, in an ADMIN prompt: schtasks /Delete /TN $NodeTask /F")
          return
        } catch {
          throw ("$NodeTask belongs to '$owner2', not '$env:USERNAME', and the Startup " +
                 "shortcut could not be written: $($_.Exception.Message). " +
                 "In an ADMIN prompt run: schtasks /Delete /TN $NodeTask /F")
        }
      }
      $why = if ($script:LastSchtasksOutput) { ": $script:LastSchtasksOutput" } else { '' }
      # Standard accounts cannot create scheduled tasks at all ("Access is denied").
      # A Startup-folder shortcut achieves the same "start at logon" without any
      # privilege, so an install must not die here.
      $lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'GPN Node.lnk'
      try {
        $ws = New-Object -ComObject WScript.Shell
        $sc = $ws.CreateShortcut($lnk)
        $sc.TargetPath = 'powershell.exe'
        $sc.Arguments = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$(Join-Path $InstallDir 'start-gpn.ps1')`" -NoWait"
        $sc.WorkingDirectory = $InstallDir
        $sc.WindowStyle = 7
        $sc.Description = 'GPN node (started by the Startup folder because Task Scheduler was denied)'
        $sc.Save()
        $script:NodeAutostart = 'startup'
        Warn "could not create the scheduled task (rc=$rc$why) -- using a Startup shortcut instead: $lnk"
        return
      } catch {
        throw "schtasks /Create $NodeTask failed (rc=$rc)$why; the Startup shortcut also failed: $($_.Exception.Message)"
      }
    }
  }
  if ($WhatIf) { return }

  # ONE supervisor only: /Run on an already-running task would fork a second
  # node on the same base path and the same ports (2026-10-23, ~2h lost).
  $miSet = $false
  if ($script:NodeAutostart -ne 'task') { return }   # nothing registered -> nothing to tune
  try {
    $st = Get-ScheduledTask -TaskName $NodeTask -ErrorAction Stop
    $st.Settings.MultipleInstances = 'IgnoreNew'
    Set-ScheduledTask -TaskName $NodeTask -Settings $st.Settings -ErrorAction Stop | Out-Null
    $miSet = ((Get-ScheduledTask -TaskName $NodeTask).Settings.MultipleInstances -eq 'IgnoreNew')
  } catch { Warn "MultipleInstances via ScheduledTasks module failed: $($_.Exception.Message)" }

  if (-not $miSet) {
    # Fallback for hosts without the ScheduledTasks module: rewrite the XML.
    try {
      $xml = Join-Path $env:TEMP 'gpn-node-task.xml'
      $raw = (& cmd /c "schtasks /Query /TN $NodeTask /XML") -join "`r`n"
      $doc = New-Object System.Xml.XmlDocument
      $doc.LoadXml(($raw -replace '(?s)^\s*<\?xml[^>]*\?>', ''))
      $node = $doc.SelectSingleNode('/Task/Settings/MultipleInstancesPolicy')
      if (-not $node) { throw 'no MultipleInstancesPolicy in the task XML' }
      $node.InnerText = 'IgnoreNew'
      $doc.InsertBefore($doc.CreateXmlDeclaration('1.0','UTF-16',$null), $doc.DocumentElement) | Out-Null
      $doc.Save($xml)
      $rc = Invoke-Schtasks @('/Create', '/TN', $NodeTask, '/XML', $xml, '/F')
      if ($rc -ne 0) { throw "schtasks /Create (XML) failed (rc=$rc)" }
      $miSet = $true
    } catch { Warn "could not set MultipleInstances (a manual /Run could fork a second tree): $($_.Exception.Message)" }
  }
  if ($miSet) { Say "$NodeTask MultipleInstances = IgnoreNew" }
}

# -------------------------------------------------------------- referral ---
# `--ref CODE`: record the referring install's code, ONCE, in the same file the
# node reads ($GPN_PREFIX/referral, default %USERPROFILE%\.gpn\referral -- see
# gpn-agent/src/referral.rs). Mirrors install.sh --ref exactly: write-once (an
# existing code is never rewritten, so attribution cannot be changed after the
# fact), validation identical (4-32 chars of [A-Za-z0-9_-]), and a bad code is a
# WARNING that never fails the install.
function Test-ReferralCode {
  param([string]$Code)
  # Returns $null when valid, else the reason (same wording as install.sh).
  if ($null -eq $Code) { return 'empty referral code' }
  $c = $Code.Trim()
  if ($c.Length -eq 0) { return 'empty referral code' }
  if ($c.Length -lt 4)  { return 'referral code too short (need 4-32 chars)' }
  if ($c.Length -gt 32) { return 'referral code too long (need 4-32 chars)' }
  if ($c -notmatch '^[A-Za-z0-9_-]+$') {
    return "referral code may only contain letters, digits, '-' and '_'"
  }
  return $null
}

function Set-Referral {
  param([string]$Code)
  if ([string]::IsNullOrWhiteSpace($Code)) { return }
  $why = Test-ReferralCode $Code
  if ($why) { Warn "referral code ignored: $why"; return }
  # Same prefix resolution as the node (gpn-agent/src/referral.rs::prefix_dir):
  # GPN_PREFIX, else HOME/USERPROFILE + .gpn. NOT $InstallDir -- the node reads
  # the referral from its prefix, so writing it anywhere else loses it.
  $prefix = ''
  if ($env:GPN_PREFIX) { $prefix = $env:GPN_PREFIX }
  elseif ($env:HOME) { $prefix = Join-Path $env:HOME '.gpn' }
  elseif ($env:USERPROFILE) { $prefix = Join-Path $env:USERPROFILE '.gpn' }
  else { $prefix = Join-Path '.' '.gpn' }
  $file = Join-Path $prefix 'referral'
  if (Test-Path $file) {
    $existing = (Get-Content $file -TotalCount 1)
    Say "[referral] already set to '$existing' in $file -- keeping it (write-once)"
    return
  }
  if ($WhatIf) {
    Write-Host "[whatif] would record referral code '$($Code.Trim())' in $file" -ForegroundColor Cyan
    return
  }
  try {
    New-Item -ItemType Directory -Force -Path $prefix | Out-Null
    # CreateNew = O_EXCL create (same as run-windows-provider.ps1): it throws if
    # the file appeared since the check above, so a racing run cannot rewrite an
    # existing code -- the first value always wins.
    $fs = [System.IO.File]::Open($file, [System.IO.FileMode]::CreateNew,
                                 [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
    try {
      # UTF-8 without BOM, one line: the node reads this file verbatim.
      $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes("$($Code.Trim())`n")
      $fs.Write($bytes, 0, $bytes.Length)
      $fs.Flush()
    } finally { $fs.Dispose() }
    Say "referral code recorded: '$($Code.Trim())' -> $file (write-once)"
  } catch [System.IO.IOException] {
    $existing = (Get-Content $file -TotalCount 1)
    Say "[referral] already set to '$existing' in $file -- keeping it (write-once)"
  } catch {
    Warn "[referral] could not write $file ($($_.Exception.Message)) -- continuing without a referral"
  }
}

# ---------------------------------------------------------------- firewall ---
# #208: a fresh Windows install used to pop "Windows Firewall has blocked some
# features of this app" the first time the node listened. A stranger clicks
# Deny, and the node then peers with nobody -- indistinguishable from the
# network being broken, and no log line anywhere says why. So the install opens
# exactly the two holes the node needs, and nothing else:
#
#   * direction inbound, profile Any (a Public-classified WiFi network must not
#             turn the node unpeerable -- 2026-11-27 owner decision)
#   * one program rule per gpn executable the supervisor spawns, in the bin
#             folder and in the newest data\update\versions\<v>\ tree.
#             Row 352: a program rule matches ONE image path, and an update runs
#             the node from a new version tree, so the list is derived from the
#             bundle on disk and rebuilt after every swap.
#   * rule for TCP 30333 -- peering, so a launcher change cannot re-trigger the
#             prompt through a different program path
#   * rule for TCP 8092 -- the node's own access point (row 452), so a backbone
#             node is a usable public AP and not only a peer
#
# NOT opened: JSON-RPC 9944 and the dashboard 8099. Those are loopback by
# design; publishing them would turn a local convenience into a remote attack
# surface.
#
# The logic lives in ONE generated file (`fix-firewall.ps1`) that the install,
# the deploy step, the hourly update cycle and `gpn_update --apply` (after the
# swap) all call, so there is no second copy to drift: on every run it repairs a
# missing rule, prunes a rule naming an image that is no longer installed, and
# logs exactly one line saying what it did.
$FirewallHelperTemplate = @'
param([switch]$Elevated)

$ErrorActionPreference = 'Continue'
$InstallDir  = '__INSTALL_DIR__'
$LogPath     = Join-Path $InstallDir 'firewall.log'
$BinDir      = Join-Path $InstallDir 'bin'
$CurrentDir  = Join-Path $InstallDir 'data\update\current'
$VersionsDir = Join-Path $InstallDir 'data\update\versions'
$RulePort    = 'GPN node (TCP 30333)'
$RulePortAp  = 'GPN node (TCP 8092)'
$RuleLike    = 'GPN node (*'

# Row 352: Windows matches an application rule against ONE image path. The old
# helper wrote a single rule naming `data\update\current\gpn-node.exe`, and an
# update executes from `data\update\versions\<v>\`, so every bundle update
# un-covered the node (box 1, 2026-12-02: gpn-node.exe and
# gpn_provider_status.exe blocked on all profiles after 0.3.90). The rule set
# is now derived from the bundle on disk -- every gpn *.exe the supervisor can
# spawn -- and re-derived after each swap.
$RequiredBins = @(
  'gpn-node.exe', 'gpn_node.exe', 'gpn_provider_status.exe',
  'gpn_llm_provider.exe', 'gpn_diffusion_provider.exe',
  'gpn_ml_provider.exe', 'gpn_finetune_provider.exe'
)

function FwLine {
  param([string]$Message)
  $line = '[' + (Get-Date).ToString('yyyy-MM-dd HH:mm:ss') + '] ' + $Message
  try { Add-Content -Path $LogPath -Value $line -ErrorAction Stop } catch { }
  Write-Host ('firewall: ' + $Message)
}

if ($env:OS -ne 'Windows_NT') { FwLine 'not Windows - no rules to manage'; exit 0 }

$netshOnly = -not (Get-Command Get-NetFirewallRule -ErrorAction SilentlyContinue)

# Overridable seam for the offline test (scripts/tests/test-firewall-rules.ps1):
# the real check needs an elevated Windows session, the test needs to say "yes".
if (-not (Get-Command Test-FwAdmin -ErrorAction SilentlyContinue)) {
  function Test-FwAdmin {
    try {
      $id = [Security.Principal.WindowsIdentity]::GetCurrent()
      return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    } catch { return $false }
  }
}
$isAdmin = [bool](Test-FwAdmin)

function Get-FwRule([string]$Name) {
  if ($netshOnly) { return $null }
  try { return @(Get-NetFirewallRule -DisplayName $Name -ErrorAction Stop) | Select-Object -First 1 } catch { return $null }
}

function Get-FwRuleProgram($Rule) {
  if (-not $Rule -or $netshOnly) { return $null }
  try {
    $flt = Get-NetFirewallApplicationFilter -AssociatedNetFirewallRule $Rule -ErrorAction Stop |
           Select-Object -First 1
    return [string]$flt.Program
  } catch { return $null }
}

# Does an existing rule belong to a DIFFERENT install directory?
#
# 2026-11-20, box 1: running the shipped installer into C:\gpn-ci (the #208
# clean-install assertion) replaced the live install's program rule and pointed
# it at C:\gpn-ci\bin\gpn-node.exe. The running node (C:\gpn\data\update\current)
# then matched NO program rule; it stayed reachable only because of the 30333
# port rule. This is the same class as the 2026-11-16 task-repoint bug, which
# was fixed for scheduled tasks (Get-ForeignTaskDir) and left open here.
#
# A rule is foreign when its program lies outside THIS install dir AND the file
# it names still exists. A leftover naming a deleted install is adopted -- that
# is what the old unconditional replace did, and it is still the right repair.
# Returns the foreign install dir, or $null when the rule is ours/absent/free.
function Get-ForeignRuleDir {
  param($Rule)
  if (-not $Rule) { return $null }
  $p = Get-FwRuleProgram $Rule
  if (-not $p -or $p -eq 'Any') { return $null }
  $root = $InstallDir.TrimEnd('\', '/')
  # Both separators: the helper runs on Windows, and its offline test runs on
  # Linux where the same paths carry the other one.
  if ($p -like ($root + '\*') -or $p -like ($root + '/*')) { return $null }
  if (-not (Test-Path -LiteralPath $p)) { return $null }
  return (Split-Path -Parent $p)
}

# Row 352: the executables a directory holds. `gpn-node.exe` is the substrate
# node; `gpn_node.exe` the supervisor; `gpn_*.exe` the providers and helpers
# the supervisor spawns. Anything else in the folder is not ours to open.
function Get-GpnBins([string]$Dir) {
  if (-not $Dir) { return @() }
  if (-not (Test-Path -LiteralPath $Dir)) { return @() }
  try {
    return @(Get-ChildItem -LiteralPath $Dir -File -Filter '*.exe' -ErrorAction Stop |
             Where-Object { $_.Name -match '^(gpn-node|gpn_.+|gpn-.+)\.exe$' } |
             ForEach-Object { $_.Name } | Sort-Object -Unique)
  } catch { return @() }
}

# The version tree the supervisor executes after a swap: the highest version
# name, or the most recently written tree when no name parses.
function Get-NewestVersionDir {
  if (-not (Test-Path -LiteralPath $VersionsDir)) { return $null }
  $dirs = @(Get-ChildItem -LiteralPath $VersionsDir -Directory -ErrorAction SilentlyContinue)
  if ($dirs.Count -eq 0) { return $null }
  $best = $null
  $bestKey = $null
  foreach ($d in $dirs) {
    $v = $null
    if (-not [version]::TryParse($d.Name, [ref]$v)) { continue }
    if ($null -eq $bestKey -or $v -gt $bestKey) { $bestKey = $v; $best = $d.FullName }
  }
  if (-not $best) {
    $best = ($dirs | Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
  }
  return $best
}

$VersionDir  = Get-NewestVersionDir
$VersionName = if ($VersionDir) { Split-Path -Leaf $VersionDir } else { '(no version tree)' }

# ---- the rules this bundle needs -------------------------------------------
$Targets = New-Object System.Collections.ArrayList
function Add-Target([string]$Path, [string]$Rule) {
  if (-not $Path) { return }
  if (-not (Test-Path -LiteralPath $Path)) { return }
  if (@($Targets | Where-Object { $_.Rule -eq $Rule }).Count -gt 0) { return }
  [void]$Targets.Add([pscustomobject]@{ Path = $Path; Rule = $Rule })
}

$binNames = @(Get-GpnBins $BinDir)
$verNames = @(Get-GpnBins $VersionDir)
$allNames = @(@($RequiredBins) + @($binNames) + @($verNames) | Sort-Object -Unique)
foreach ($n in $allNames) {
  $cur = Join-Path $CurrentDir $n
  $bin = Join-Path $BinDir $n
  # The primary rule keeps the pre-352 name, so an existing install's rule is
  # replaced in place rather than duplicated beside a stale one.
  if (Test-Path -LiteralPath $cur) {
    Add-Target $cur ('GPN node (' + $n + ')')
  } elseif (Test-Path -LiteralPath $bin) {
    Add-Target $bin ('GPN node (' + $n + ')')
  }
  if ($VersionDir) { Add-Target (Join-Path $VersionDir $n) ('GPN node (' + $n + ' ' + $VersionName + ')') }
  if (Test-Path -LiteralPath $bin) { Add-Target $bin ('GPN node (' + $n + ' in bin)') }
}
if ($Targets.Count -eq 0) {
  # Nothing installed yet (the install writes the helper before the tree): say
  # so instead of inventing a rule for a path that does not exist -- a rule
  # naming a missing file matches nothing.
  FwLine ('no GPN executable found under ' + $InstallDir + ' - no program rules to write yet')
}

$havePort = Get-FwRule $RulePort
$portOk = $false
if ($havePort -and -not $netshOnly) {
  try {
    $pf = Get-NetFirewallPortFilter -AssociatedNetFirewallRule $havePort -ErrorAction Stop | Select-Object -First 1
    $portOk = ($havePort.Enabled -eq 'True') -and ([string]$pf.LocalPort -eq '30333')
  } catch { }
}
# Row 452: the access point's TCP 8092 is forwarded/mapped alongside peering;
# a node reachable on 30333 alone is a peer but not a usable public AP.
$havePortAp = Get-FwRule $RulePortAp
$portApOk = $false
if ($havePortAp -and -not $netshOnly) {
  try {
    $pfAp = Get-NetFirewallPortFilter -AssociatedNetFirewallRule $havePortAp -ErrorAction Stop | Select-Object -First 1
    $portApOk = ($havePortAp.Enabled -eq 'True') -and ([string]$pfAp.LocalPort -eq '8092')
  } catch { }
}

# What is there now, and does each rule still point at the right program?
$missing = New-Object System.Collections.ArrayList
$leftAlone = New-Object System.Collections.ArrayList
foreach ($t in $Targets) {
  $r = Get-FwRule $t.Rule
  if ($r -and -not $netshOnly) {
    $p = Get-FwRuleProgram $r
    if ($p -and ($p -ieq $t.Path) -and ($r.Enabled -eq 'True') -and ($r.Profile -eq 'Any')) { continue }
    $foreign = Get-ForeignRuleDir $r
    if ($foreign) {
      [void]$leftAlone.Add($t.Rule + ' -> ' + $foreign)
      continue
    }
  }
  [void]$missing.Add($t)
}

$summary = $Targets.Count.ToString() + ' program rule(s) for version ' + $VersionName
if ($missing.Count -eq 0 -and $portOk -and $portApOk) {
  FwLine ('already present (inbound, all profiles): ' + $summary + ' + TCP 30333 + TCP 8092')
  if ($leftAlone.Count -gt 0) {
    FwLine ('left alone: ' + ($leftAlone -join '; ') + ' (belong to another install; this install is ' + $InstallDir + ')')
  }
  exit 0
}

if (-not $isAdmin) {
  # Creating a rule needs elevation. Ask once, interactively, and only for this
  # script -- a silent no-op here would leave the exact bug this row exists to
  # fix, so it must either succeed or say loudly what to run.
  $canAsk = (-not $Elevated) -and [Environment]::UserInteractive -and
            ($env:GPN_NO_ELEVATE -ne '1') -and (-not $env:CI)
  if ($canAsk) {
    try {
      $self = $PSCommandPath
      Start-Process -FilePath 'powershell' -Verb RunAs -Wait -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $self + '"'), '-Elevated') | Out-Null
    } catch {
      FwLine ('elevation declined - rules NOT created: ' + $_.Exception.Message)
    }
    $recheck = 0
    $still = New-Object System.Collections.ArrayList
    foreach ($t in $Targets) {
      $r = Get-FwRule $t.Rule
      if ($r -and ((Get-FwRuleProgram $r) -ieq $t.Path)) { $recheck++; continue }
      [void]$still.Add($t)
    }
    if ($still.Count -eq 0) {
      # The elevated child already logged the detail; this is the same verdict.
      exit 0
    }
  }
  FwLine ('MISSING - needs an elevated run: powershell -ExecutionPolicy Bypass -File "' +
          $PSCommandPath + '"   (the node will not be reachable from other machines until then)')
  FwLine ('missing ' + $missing.Count + ' of ' + $summary)
  exit 2
}

$made = New-Object System.Collections.ArrayList
foreach ($t in $missing) {
  try {
    if (Get-FwRule $t.Rule) { Remove-NetFirewallRule -DisplayName $t.Rule -ErrorAction SilentlyContinue }
    New-NetFirewallRule -DisplayName $t.Rule -Direction Inbound -Action Allow `
      -Profile Any -Program $t.Path -Enabled True `
      -Description ('GPN node peering (#208/#352); all profiles so a Public-classified network (WiFi) never prompts; one rule per image path so a version tree is covered too') | Out-Null
    [void]$made.Add($t.Rule)
  } catch { FwLine ('could not create ' + $t.Rule + ': ' + $_.Exception.Message) }
}
if (-not $portOk) {
  try {
    if ($havePort) { Remove-NetFirewallRule -DisplayName $RulePort -ErrorAction SilentlyContinue }
    New-NetFirewallRule -DisplayName $RulePort -Direction Inbound -Action Allow `
      -Profile Any -Protocol TCP -LocalPort 30333 -Enabled True `
      -Description 'GPN node peering TCP 30333 (#208); all profiles so a Public-classified network (WiFi) never prompts' | Out-Null
    [void]$made.Add('TCP 30333')
  } catch { FwLine ('could not create the TCP 30333 rule: ' + $_.Exception.Message) }
}
if (-not $portApOk) {
  try {
    if ($havePortAp) { Remove-NetFirewallRule -DisplayName $RulePortAp -ErrorAction SilentlyContinue }
    New-NetFirewallRule -DisplayName $RulePortAp -Direction Inbound -Action Allow `
      -Profile Any -Protocol TCP -LocalPort 8092 -Enabled True `
      -Description 'GPN node access point TCP 8092 (row 452); all profiles so a Public-classified network (WiFi) never prompts' | Out-Null
    [void]$made.Add('TCP 8092')
  } catch { FwLine ('could not create the TCP 8092 rule: ' + $_.Exception.Message) }
}

# Row 352: prune the rules a previous version tree left behind. A rule naming a
# deleted image matches nothing and only makes the list unreadable. A rule that
# belongs to a live foreign install is never touched (row 214).
$pruned = New-Object System.Collections.ArrayList
$wanted = @($Targets | ForEach-Object { $_.Path.ToLowerInvariant() })
foreach ($r in @(Get-NetFirewallRule -DisplayName $RuleLike -ErrorAction SilentlyContinue)) {
  if (-not $r) { continue }
  if ($r.DisplayName -eq $RulePort) { continue }
  $p = Get-FwRuleProgram $r
  if (-not $p -or $p -eq 'Any') { continue }
  if ($wanted -contains $p.ToLowerInvariant()) { continue }
  if (Get-ForeignRuleDir $r) { continue }
  try {
    Remove-NetFirewallRule -DisplayName $r.DisplayName -ErrorAction Stop
    [void]$pruned.Add($r.DisplayName)
  } catch { }
}

# 2026-11-27 (owner): an existing rule may be Private-only from an older install, so a
# Public-classified WiFi network still prompts. Widen it once; the node is a network daemon
# and the port is 30333, not a general-purpose service.
$widened = New-Object System.Collections.ArrayList
foreach ($rn in @(@($Targets | ForEach-Object { $_.Rule }) + @($RulePort))) {
  $r = Get-NetFirewallRule -DisplayName $rn -ErrorAction SilentlyContinue
  if ($r -and ($r.Profile -ne 'Any')) {
    try {
      Set-NetFirewallRule -DisplayName $rn -Profile Any -ErrorAction Stop
      [void]$widened.Add($rn)
    } catch { FwLine ('could not widen ' + $rn + ': ' + $_.Exception.Message) }
  }
}

# A Private-scoped rule is inert while Windows classifies the network as Public
# -- worth one line, because the symptom (no peers) looks identical.
$profileNote = ''
try {
  $active = @(Get-NetConnectionProfile -ErrorAction Stop | Select-Object -ExpandProperty NetworkCategory)
  if ($active -and -not ($active -contains 'Private')) {
    $profileNote = '; NOTE: active network profile is ' + (($active | Select-Object -Unique) -join '/')
  }
} catch { }

if ($made.Count -gt 0) {
  FwLine ('created ' + $made.Count + ' of ' + $summary + ' (inbound, all profiles): ' + ($made -join '; ') + $profileNote)
  if ($pruned.Count -gt 0) { FwLine ('pruned ' + $pruned.Count + ' rule(s) naming an image that is no longer installed: ' + ($pruned -join '; ')) }
  if ($widened.Count -gt 0) { FwLine ('widened to all profiles: ' + ($widened -join '; ')) }
  if ($leftAlone.Count -gt 0) {
    FwLine ('left alone: ' + ($leftAlone -join '; ') + ' (belong to another install; this install is ' + $InstallDir + ')')
  }
} elseif ($pruned.Count -gt 0 -or $widened.Count -gt 0) {
  FwLine ('rules repaired for ' + $summary + ': pruned ' + $pruned.Count + ', widened ' + $widened.Count + $profileNote)
} else {
  FwLine ('rules still MISSING after the attempt (are you elevated?): ' + $summary + $profileNote)
  exit 2
}
if ($leftAlone.Count -gt 0 -and $made.Count -eq 0) { exit 3 }
exit 0
'@

$DefenderHelperTemplate = @'
# fix-defender.ps1 -- generated by install.ps1; do not hand-edit.
#
# #209: a newly downloaded, unsigned gpn-node.exe can be quarantined or blocked
# at launch by Windows Defender. The symptom is exactly "the update stopped the
# node and it did not come back", with nothing in node.log to explain it.
#
# This adds NARROW, REVERSIBLE exclusions and only with the operator's consent:
#   * file-level paths for the two stable binaries (bin\ and the current
#     junction), plus every already-installed data\update\versions\<v>\ tree.
#     A whole-directory exclusion is deliberately avoided: it would trust
#     anything that lands in a writable folder.
#   * process-name exclusions, which is what stops Defender blocking a launch
#     from a version tree (data\update\versions\<v>\) the path list cannot name
#     in advance.
#
# Idempotent. Prints "defender: <result>" exactly once and appends the same line
# to defender.log, including the exact command that undoes it. Never fails an
# install: no Defender, or a declined consent, is a logged no-op.
param([string]$Consent = 'no', [switch]$Elevated)

$ErrorActionPreference = 'Continue'
$InstallDir = '__INSTALL_DIR__'
$LogPath    = Join-Path $InstallDir 'defender.log'
$ExePaths = @(
  (Join-Path $InstallDir 'bin\gpn-node.exe'),
  (Join-Path $InstallDir 'bin\gpn_node.exe'),
  (Join-Path $InstallDir 'data\update\current\gpn-node.exe'),
  (Join-Path $InstallDir 'data\update\current\gpn_node.exe')
)
# #327: after an update the supervisor executes from data\update\versions\<v>\,
# a path no fixed list can name in advance (box 2 2026-11-30 lost its supervisor
# there with `Access is denied. (os error 5)`). Cover every version tree that
# already exists, file-level only -- still no directory exclusion. The updater
# re-runs this helper after staging a new tree, so the new path is added before
# it is ever executed.
$VersionsRoot = Join-Path $InstallDir 'data\update\versions'
foreach ($vd in @(Get-ChildItem -LiteralPath $VersionsRoot -Directory -ErrorAction SilentlyContinue)) {
  $ExePaths += (Join-Path $vd.FullName 'gpn-node.exe')
  $ExePaths += (Join-Path $vd.FullName 'gpn_node.exe')
}
$ExePaths = @($ExePaths | Select-Object -Unique)
$ExeNames = @('gpn-node.exe', 'gpn_node.exe')
$Undo = "Remove-MpPreference -ExclusionPath '" + ($ExePaths -join "','") + "'; " +
        "Remove-MpPreference -ExclusionProcess '" + ($ExeNames -join "','") + "'"

function DfLine {
  param([string]$Message)
  $line = '[' + (Get-Date).ToString('yyyy-MM-dd HH:mm:ss') + '] ' + $Message
  try { Add-Content -Path $LogPath -Value $line -ErrorAction Stop } catch { }
  Write-Host ('defender: ' + $Message)
}

# Overridable seam for the offline test (scripts/tests/test-defender-exclusions.ps1):
# the real check needs an elevated Windows session, the test needs to say "yes".
if (-not (Get-Command Test-DfAdmin -ErrorAction SilentlyContinue)) {
  function Test-DfAdmin {
    try {
      $id = [Security.Principal.WindowsIdentity]::GetCurrent()
      return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    } catch { return $false }
  }
}

function Read-DfPrefs {
  $p = $null
  try { $p = Get-MpPreference -ErrorAction Stop } catch { return $null }
  $paths = @()
  $procs = @()
  try { $paths = @($p.ExclusionPath | Where-Object { $_ }) } catch { }
  try { $procs = @($p.ExclusionProcess | Where-Object { $_ }) } catch { }
  return [pscustomobject]@{ Paths = $paths; Procs = $procs }
}

# The AV that will actually block a launch is not always Defender: a machine
# with a third-party product (box 1 has Bitdefender, box 2 has Avast) runs
# Defender in passive mode, so Defender exclusions alone would not have saved
# the update. Name every registered product (row 350), then name the others.
function Get-DfAvInventory {
  try {
    return @(Get-CimInstance -Namespace root/SecurityCenter2 -ClassName AntiVirusProduct `
              -ErrorAction Stop | Where-Object { $_.displayName } |
            Select-Object -ExpandProperty displayName | Select-Object -Unique)
  } catch { return @() }
}

function Get-DfOtherAv {
  $all = @(Get-DfAvInventory)
  $others = @($all | Where-Object { $_ -notmatch 'Windows Defender' })
  if ($others.Count -gt 0) { return ($others -join ', ') }
  return ''
}

# Printed once, on every run, consent or not: which scanners exist is a fact
# about the machine, not a side effect of the exclusion step.
$AvAll = @(Get-DfAvInventory)
$AvOthers = @($AvAll | Where-Object { $_ -notmatch 'Windows Defender' })
if ($AvAll.Count -eq 0) {
  DfLine 'registered antivirus: none reported by SecurityCenter2'
} elseif ($AvOthers.Count -eq 0) {
  DfLine ('registered antivirus: ' + ($AvAll -join ', ') + ' -- only Defender is registered')
} else {
  DfLine ('registered antivirus: ' + ($AvAll -join ', ') + ' -- third-party present (' +
          ($AvOthers -join ', ') + '): Defender exclusions do not cover it; add the install ' +
          'folder and gpn_update.exe to its exceptions too, and a folder exclusion alone may ' +
          'not stop its Behaviour Shield')
}

function Show-DfMissing {
  param($Prefs)
  $wp = @($ExePaths | Where-Object { $Prefs.Paths -notcontains $_ })
  $wn = @($ExeNames | Where-Object { $Prefs.Procs -notcontains $_ })
  return [pscustomobject]@{ Paths = $wp; Procs = $wn }
}

if ($env:OS -ne 'Windows_NT') { DfLine 'not Windows - no exclusions to manage'; exit 0 }

if ($Consent -ne 'yes') {
  DfLine ('exclusions NOT added (no consent) -- a new unsigned gpn-node.exe may be blocked at launch; ' +
          'to add them later run this file with -Consent yes; undo would be: ' + $Undo)
  exit 0
}

if (-not (Get-Command Get-MpPreference -ErrorAction SilentlyContinue)) {
  DfLine 'Windows Defender is not present -- no exclusions added (nothing to exclude from)'
  exit 0
}

$prefs = Read-DfPrefs
if ($null -eq $prefs) {
  DfLine 'Windows Defender did not answer Get-MpPreference -- no exclusions added'
  exit 0
}

# Defender can be installed but OFF: a third-party antivirus (box 1 has
# Bitdefender) puts it in passive mode, or policy stops the WinDefend service.
# Adding an exclusion then fails with 0x800106ba and no exclusion exists, so
# say what is actually true instead of reporting a raw HRESULT.
$defMode = ''
$defSvc = ''
try { $defMode = [string](Get-MpComputerStatus).AMRunningMode } catch { }
try { $defSvc = [string](Get-Service WinDefend -ErrorAction Stop).Status } catch { }
$defActive = ($defSvc -eq 'Running') -and ($defMode -notmatch 'Passive|SxS')

$avAll = @(Get-DfAvInventory)
$otherAv = ($AvOthers -join ', ')
$avNote = ''
if ($otherAv) {
  $avNote = '; NOTE: another antivirus is registered on this machine (' + $otherAv +
            ') -- its exclusions are separate and may still quarantine gpn-node.exe'
}

if (-not $defActive) {
  $who = if ($otherAv) { $otherAv } else { 'another antivirus (none registered, but Defender is stopped)' }
  DfLine ('Windows Defender is not active here (mode "' + $defMode + '", WinDefend service "' + $defSvc +
          '") -- no exclusions added and none can be; the scanner that can block a launch is ' + $who +
          '. If Defender is later enabled, re-run this file with -Consent yes.')
  exit 0
}

$missing = Show-DfMissing $prefs
if ($missing.Paths.Count -eq 0 -and $missing.Procs.Count -eq 0) {
  DfLine ('already present: ' + $ExePaths.Count + ' path exclusion(s) and ' + $ExeNames.Count +
          ' process exclusion(s); undo: ' + $Undo + $avNote)
  exit 0
}

if (-not (Test-DfAdmin)) {
  # Same one-shot elevation as the firewall helper: a silent no-op here would
  # leave exactly the bug this row exists to fix.
  $canAsk = (-not $Elevated) -and [Environment]::UserInteractive -and
            ($env:GPN_NO_ELEVATE -ne '1') -and (-not $env:CI)
  if ($canAsk) {
    try {
      Start-Process -FilePath 'powershell' -Verb RunAs -Wait -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $PSCommandPath + '"'),
        '-Consent', 'yes', '-Elevated') | Out-Null
    } catch {
      DfLine ('elevation declined - exclusions NOT added: ' + $_.Exception.Message)
    }
    $prefs = Read-DfPrefs
    if ($null -ne $prefs) {
      $missing = Show-DfMissing $prefs
      if ($missing.Paths.Count -eq 0 -and $missing.Procs.Count -eq 0) { exit 0 }
    }
  }
  DfLine ('MISSING - needs an elevated run: powershell -ExecutionPolicy Bypass -File "' +
          $PSCommandPath + '" -Consent yes')
  exit 2
}

$madePaths = @($missing.Paths)
$madeProcs = @($missing.Procs)
if ($madePaths.Count -gt 0) {
  try { Add-MpPreference -ExclusionPath $madePaths -ErrorAction Stop }
  catch { DfLine ('could not add path exclusions: ' + $_.Exception.Message); exit 2 }
}
if ($madeProcs.Count -gt 0) {
  try { Add-MpPreference -ExclusionProcess $madeProcs -ErrorAction Stop }
  catch { DfLine ('could not add process exclusions: ' + $_.Exception.Message); exit 2 }
}

# Re-read: "Add-MpPreference returned" is not "the exclusion is in place".
$after = Read-DfPrefs
$left = if ($null -eq $after) { $missing } else { Show-DfMissing $after }
$rtp = ''
try {
  $st = Get-MpComputerStatus -ErrorAction Stop
  if ($st.RealTimeProtectionEnabled) { $rtp = '; real-time protection on (these exclusions matter)' }
  else { $rtp = '; real-time protection off' }
} catch { }

if ($left.Paths.Count -gt 0 -or $left.Procs.Count -gt 0) {
  DfLine ('exclusions still MISSING after the attempt: ' + (($left.Paths + $left.Procs) -join ', ') + $rtp)
  exit 2
}
DfLine ('added and verified ' + $madePaths.Count + ' path exclusion(s) and ' + $madeProcs.Count +
        ' process exclusion(s): ' + (($madePaths + $madeProcs) -join ', ') + $rtp + '; undo: ' + $Undo + $avNote)
exit 0
'@

# #209 consent. Never silent: an explicit flag, or an interactive question. A
# non-interactive run (release build, CI, unattended deploy) defaults to NO.
$DefenderConsent = 'ask'
if ($env:GPN_DEFENDER_EXCLUSION -eq '1') { $DefenderConsent = 'yes' }
elseif ($env:GPN_DEFENDER_EXCLUSION -eq '0') { $DefenderConsent = 'no' }
if ($DefenderConsentFlag) { $DefenderConsent = $DefenderConsentFlag }

function Get-DefenderConsent {
  if ($script:DefenderConsent -ne 'ask') { return $script:DefenderConsent }
  $canAsk = [Environment]::UserInteractive -and (-not $env:CI) -and (-not $WhatIf)
  # UserInteractive is TRUE for a detached process too (Task Scheduler, a service, a
  # Start-Process child whose prompt session is gone), and Read-Host then blocks for
  # ever with no window to answer in. Measured 2026-12-05: the stranger gate's install
  # under schtasks printed this paragraph and froze 19+ min (install-log unchanged,
  # process alive, no console). No console stdin means no human: answer 'no'.
  if ($canAsk) {
    try { if ([Console]::IsInputRedirected) { $canAsk = $false } } catch { $canAsk = $false }
  }
  if (-not $canAsk) { return 'no' }
  Write-Host ''
  Write-Host 'Windows Defender can quarantine a newly downloaded, unsigned gpn-node.exe.' -ForegroundColor Yellow
  Write-Host 'That looks exactly like "the update stopped the node and it did not come back".' -ForegroundColor Yellow
  Write-Host ('This would exclude, file-level only: ' + (Join-Path $InstallDir 'bin\gpn-node.exe') +
              ', ' + (Join-Path $InstallDir 'data\update\current\gpn-node.exe') +
              ', and the same names under data\update\versions\<v>\ (plus their process names). It is reversible.')
  $ans = Read-Host 'Add these Windows Defender exclusions? [y/N]'
  if ($ans -match '^(y|yes)$') { return 'yes' }
  return 'no'
}

function Write-DefenderHelper {
  $path = Join-Path $InstallDir 'fix-defender.ps1'
  $text = $DefenderHelperTemplate.Replace('__INSTALL_DIR__', $InstallDir)
  Invoke-Step "write $path" { Set-Content -Path $path -Value $text -Encoding ascii }
  return $path
}

function Repair-Defender {
  # Written, then run, so the installer and a later `-UpdateTaskOnly` deploy run
  # the same bytes. Never fails the install (no Defender, declined consent, or a
  # non-elevated session are all logged outcomes, not errors).
  $consent = Get-DefenderConsent
  if ($WhatIf) {
    Write-Host "[whatif] write fix-defender.ps1 and run it with -Consent $consent" -ForegroundColor Cyan
    return
  }
  $path = Write-DefenderHelper
  if (-not (Test-Path $path)) { Warn 'defender helper not written -- exclusions were not checked'; return }
  $lines = @(& powershell -NoProfile -ExecutionPolicy Bypass -File $path -Consent $consent 2>&1 |
             ForEach-Object { [string]$_ })
  foreach ($l in $lines) { if ($l.Trim()) { Say $l.Trim() } }
  if ($consent -ne 'yes') {
    Say "defender exclusions skipped (no consent) -- re-run $path -Consent yes to add them"
  }
}

function Write-FirewallHelper {
  $path = Join-Path $InstallDir 'fix-firewall.ps1'
  $text = $FirewallHelperTemplate.Replace('__INSTALL_DIR__', $InstallDir)
  Invoke-Step "write $path" { Set-Content -Path $path -Value $text -Encoding ascii }
  if (Test-Path $path) { Say "firewall helper written: $path" }
  return $path
}

function Repair-Firewall {
  # Written, then run, so the installer and the hourly updater exercise the same
  # bytes a later `-UpdateTaskOnly` deploy will run. Never fails the install:
  # a firewall gap must not turn into a red release build.
  $path = Write-FirewallHelper
  if (-not (Test-Path $path)) { Warn 'firewall helper not written -- rules were not checked'; return }
  if ($WhatIf) { Write-Host "[whatif] run $path (inbound, Private: gpn-node.exe + TCP 30333)" -ForegroundColor Cyan; return }
  $lines = @(& powershell -NoProfile -ExecutionPolicy Bypass -File $path 2>&1 | ForEach-Object { [string]$_ })
  $rc = $LASTEXITCODE
  foreach ($l in $lines) { if ($l.Trim()) { Say $l.Trim() } }
  if ($rc -eq 2) { Warn 'firewall rules are missing -- the node may be unreachable from other machines (see above for the elevated command)' }
  if ($rc -eq 3) { Warn 'the inbound program rule belongs to another GPN install on this box -- left untouched (TCP 30333 is still open)' }
}

# ----------------------------------------------------------------- install ---

# -- Fast sync (weekly snapshot) ----------------------------------------------
# Mirrors install.sh. A fresh Windows install otherwise re-verifies every block
# from genesis including its Ethash seal (hours on a growing chain), and a node
# that crawls is also the node most likely to settle on another laggard
# (2026-11-15: a newcomer sat at #69,295 against a ~#307,300 tip). So the
# default is to import the published weekly snapshot, verified against a
# *signed* metadata document before a single byte is trusted. It is opt-OUT
# (--no-fast-sync / GPN_FAST_SYNC=0), and every failure -- no metadata, bad
# signature, 404, short disk, hash mismatch, import error -- falls back to the
# normal full peer sync. It is never an install failure.
$SnapshotUrl = if ($env:GPN_SNAPSHOT_URL) { $env:GPN_SNAPSHOT_URL } else {
  'https://github.com/crewlyllc/gpn_coin/releases/download/snapshot-latest/gpn-testnet-snapshot.tar.gz'
}
$SnapshotMetaUrl = if ($env:GPN_SNAPSHOT_META_URL) { $env:GPN_SNAPSHOT_META_URL } else {
  'https://github.com/crewlyllc/gpn_coin/releases/download/snapshot-latest/snapshot.json'
}

function Invoke-FastSyncFallback {
  param([string]$Reason)
  Warn "fast sync unavailable ($Reason) -- falling back to a normal full peer sync (slower, still correct)."
}

function Invoke-FastSync {
  if (-not $FastSync) {
    Say 'fast sync disabled (--no-fast-sync) -- the node will sync from peers.'
    return
  }
  # Never touch an existing chain DB: a DB made with a different pruning mode
  # fails to open ("Incompatible pruning modes"), so importing over it would
  # break a working install. Same rule as install.sh.
  $chains = Join-Path $DataDir 'chains'
  if ((Test-Path $chains) -and (Get-ChildItem -LiteralPath $chains -Force -ErrorAction SilentlyContinue)) {
    if (Test-Path (Join-Path $DataDir '.gpn-pruning-archive')) {
      Say "found an existing chain DB at $DataDir -- fast sync not needed (leaving it untouched)."
    } else {
      Warn "found an existing chain DB at $DataDir with no archive-pruning marker -- NOT touching it; fast sync skipped."
    }
    return
  }
  $snap = Join-Path $BinDir 'gpn_snapshot.exe'
  if (-not (Test-Path $snap)) { Invoke-FastSyncFallback 'gpn_snapshot.exe not installed'; return }

  $work = Join-Path $InstallDir ('.fast-sync-' + [System.Guid]::NewGuid().ToString('N').Substring(0, 8))
  try {
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $meta  = Join-Path $work 'snapshot.json'
    $vout  = Join-Path $work 'verify.txt'
    $arch  = Join-Path $work 'snap.tar.gz'

    Say 'fetching signed snapshot metadata...'
    try {
      Invoke-WebRequest -Uri $SnapshotMetaUrl -OutFile $meta -UseBasicParsing -TimeoutSec 60 | Out-Null
    } catch {
      Invoke-FastSyncFallback "snapshot metadata not available at $SnapshotMetaUrl ($($_.Exception.Message))"
      return
    }
    # Signature first: an unsigned or edited document is never trusted, so the
    # size/hash it advertises is never used.
    $out = & $snap verify --meta $meta 2>&1 | Out-String
    $out | Set-Content -LiteralPath $vout -Encoding UTF8
    if ($LASTEXITCODE -ne 0) {
      Invoke-FastSyncFallback "snapshot metadata failed verification: $(($out -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1))"
      return
    }
    $snapBlock = ($out -split "`n" | Where-Object { $_ -match '^block=' } | Select-Object -First 1) -replace '^block=',''
    $snapSize  = ($out -split "`n" | Where-Object { $_ -match '^size=' }  | Select-Object -First 1) -replace '^size=',''
    if (-not ($snapSize -as [int64])) { Invoke-FastSyncFallback 'signed metadata has no usable size'; return }
    $snapSize = [int64]$snapSize

    Say "weekly snapshot: block $(if ($snapBlock) { $snapBlock } else { '?' }), $([math]::Round($snapSize/1MB,0)) MiB -- downloading..."

    # Disk guard: the archive plus the unpacked DB needs room; require 3x.
    try {
      $drive = (Get-Item -LiteralPath $InstallDir).PSDrive
      if ($drive -and $drive.Free -gt 0 -and $drive.Free -lt ($snapSize * 3)) {
        Invoke-FastSyncFallback "only $([math]::Round($drive.Free/1MB,0)) MiB free, need ~$([math]::Round($snapSize*3/1MB,0)) MiB (3x snapshot)"
        return
      }
    } catch { }

    if ($WhatIf) {
      Write-Host "[whatif] would download $SnapshotUrl and import it into $DataDir" -ForegroundColor Cyan
      return
    }
    try {
      if (-not (Save-FileStreaming -Url $SnapshotUrl -Path $arch -Attempts 3)) {
        Invoke-FastSyncFallback "snapshot download failed after 3 attempt(s): $SnapshotUrl"
        return
      }
    } catch {
      Invoke-FastSyncFallback "snapshot download failed ($($_.Exception.Message))"
      return
    }
    # Verify the *bytes on disk* against the signed size + sha256.
    $out = & $snap verify --meta $meta --snapshot $arch 2>&1 | Out-String
    $out | Set-Content -LiteralPath $vout -Encoding UTF8
    if ($LASTEXITCODE -ne 0) {
      Invoke-FastSyncFallback "snapshot failed verification: $(($out -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1))"
      return
    }

    # Import into a STAGING dir, never over the real base path: a failure then
    # has nothing to undo except our own temp dir.
    $stage = Join-Path $work 'stage'
    Say 'importing snapshot -- the manifest decides the pruning mode -- a few minutes...'
    $out = & $snap import --snapshot $arch --base-path $stage 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path (Join-Path $stage 'chains'))) {
      Invoke-FastSyncFallback "snapshot import failed: $(($out -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1))"
      return
    }
    New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
    if (Test-Path $chains) { Invoke-FastSyncFallback "$chains appeared during import -- not overwriting it"; return }
    Move-Item -LiteralPath (Join-Path $stage 'chains') -Destination $chains
    $marker = Join-Path $stage '.gpn-pruning-archive'
    if (Test-Path $marker) { Copy-Item -LiteralPath $marker -Destination $DataDir -Force }
    Say "bootstrapped from the weekly snapshot at block $(if ($snapBlock) { $snapBlock } else { '?' }) -- skipping the full peer sync."
  } catch {
    Invoke-FastSyncFallback "unexpected error: $($_.Exception.Message)"
  } finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
  }
}
if ($Uninstall) { Invoke-Uninstall; exit 0 }

# Deploy-step mode: only the auto-update task. The release workflow runs this on
# every deploy so a box installed before GPN-Update existed heals itself; it
# touches no binaries, no ollama and not the running node.
if ($UpdateTaskOnly) {
  Say "registering only the auto-update task in $InstallDir"
  Write-UpdateWrapper
  Write-HiddenUpdate
  # Keep the user-facing start path and its startup summary current on a box
  # that was deployed (not reinstalled): the launcher is what users double-click.
  Write-StartGpn
  # A box deployed before #208 has no firewall rules: heal it here too, so the
  # deploy path (not only a fresh install) repairs the "installed but unpeerable"
  # state. Best-effort: this mode must not fail a release build over a rule.
  Repair-Firewall
  # #209: heal a box installed before the exclusion existed. Consent is read the
  # same way (flag/env/prompt); a deploy run is non-interactive, so it is a
  # logged no-op unless GPN_DEFENDER_EXCLUSION=1 was set deliberately.
  Repair-Defender
  $ok = Register-UpdateTask
  if (-not $ok) {
    # Task Scheduler refuses a standard account ("Access is denied", seen on
    # boxes 1/2/4) and cannot be asked for an interactive token from an SSH
    # session. A per-user Startup shortcut needs no privileges and runs the
    # same wrapper on the same cadence, so the box must not be left with no
    # updater at all -- that is how box 3 sat on 0.3.45 for eight hours.
    Say 'falling back to the Startup-shortcut update loop'
    $ok = Write-UpdateFallback
  }
  if ($ok) { [void](Assert-UpdateTaskElevation) }
  if ($WhatIf) { Write-Host '[whatif] would not start or stop the node' -ForegroundColor Cyan }
  try { Stop-Transcript | Out-Null } catch { }
  # This mode is best-effort BY DESIGN: it runs inside the release build, whose
  # real job is to produce artifacts. Failing it because a *scheduled task* could
  # not be registered turns a cosmetic gap into a red build that blocks the
  # release for everyone (2026-11-03). Warn, and let the build finish.
  if (-not $ok) {
    Warn "auto-update task not registered on this runner -- the release is unaffected"
  }
  exit 0
}

Say "GPN installer -- installing from $Root into $InstallDir"
# 0. referral: before anything can fail, so a referred operator who hits an
#    unrelated install error still keeps the attribution.
Set-Referral $RefCode
# `gpn_snapshot.exe` is not optional: the node supervisor uses it to repair a
# forked chain by itself (#157). An install without it produces a node that
# cannot heal and only says so in a log line, so refuse it here instead.
foreach ($needed in @('gpn_node.exe', 'gpn-node.exe', 'gpn_snapshot.exe')) {
  if (-not (Test-Path (Join-Path $Root $needed))) {
    $msg = "$needed is not next to install.ps1 ($Root). Extract the whole release zip first."
    # -WhatIf is for dry runs (and for CI on non-Windows hosts), so it reports
    # the problem instead of aborting before it has printed a plan.
    if ($WhatIf) { Warn $msg } else { throw $msg }
  }
}

# 1. binaries -> C:\gpn\bin
Invoke-Step "create $BinDir and copy the release binaries" {
  New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
  New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
  # Installing from the archive itself (C:\gpn\bin\install.ps1) means $Root and
  # $BinDir are the same directory: Copy-Item would then try to copy every file
  # onto itself and fail with "Cannot overwrite the item ... with itself".
  $srcFull = [System.IO.Path]::GetFullPath($Root).TrimEnd('\')
  $dstFull = [System.IO.Path]::GetFullPath($BinDir).TrimEnd('\')
  if ($srcFull -ieq $dstFull) {
    Say 'binaries are already in place (installing from the archive) -- nothing to copy'
  } else {
    Copy-Item (Join-Path $Root '*.exe') $BinDir -Force
    # The Python helpers the binaries exec beside themselves (provenance verify,
    # image/audio generation). Copying only *.exe is why every install answered
    # 503 'gpn_provenance.py is not installed' (row 318, found 2026-11-29).
    foreach ($h in @('gpn_provenance.py','gpn_audio_mark.py','gpn_audio.py',
                     'gpn_diffuse.py','gpn_finetune.py','gpn_servemodel.py')) {
      $src = Join-Path $Root $h
      if (Test-Path $src) { Copy-Item $src $BinDir -Force }
      else { Warn "runtime helper $h is not in this package -- provenance and media jobs will report it missing" }
    }
  }
}
Say "binaries installed in $BinDir"

# 4c. The Python modules the shipped helpers import (row 318). A clean Windows host
#     has python but not numpy/PIL/soundfile, so GET /v1/provenance/* answers 503
#     and image/audio marking cannot run. Name the module and the command that
#     fixes it here; the multi-GB generation stack (torch/diffusers/transformers/
#     TTS) is optional and only needed by image/video/audio jobs.
Invoke-Step "check the Python dependencies of the shipped helpers" {
  $pyDeps = [ordered]@{ 'numpy' = 'numpy'; 'PIL' = 'pillow'; 'soundfile' = 'soundfile' }
  $py = Get-Command python -ErrorAction SilentlyContinue
  if (-not $py) { $py = Get-Command python3 -ErrorAction SilentlyContinue }
  if (-not $py) {
    Warn "no python on PATH: the provenance verifier and image/audio marking cannot run -- install Python 3 and 'python -m pip install numpy pillow soundfile'"
  } else {
    $missing = @()
    foreach ($mod in $pyDeps.Keys) {
      $ok = $false
      try { & $py.Source -c "import $mod" *> $null; $ok = ($LASTEXITCODE -eq 0) } catch { $ok = $false }
      if (-not $ok) { $missing += $pyDeps[$mod] }
    }
    if ($missing.Count -gt 0) {
      $mods = @($pyDeps.Keys | Where-Object { $missing -contains $pyDeps[$_] }) -join ', '
      Warn "python cannot import $mods -- provenance verification will answer 503 and image/audio marking will fail"
      Warn "  install them with '$($py.Name) -m pip install $($missing -join ' ')' (the media generators additionally need torch/diffusers/transformers/TTS -- optional, multi-GB, only for image/video/audio jobs)"
    } else {
      Say "python dependencies present (numpy, pillow, soundfile)"
    }
  }
}

# 0a. Refuse to finish an install that is OLDER than the published release.
#     2026-11-22 (row 247): the one-command download on gpncoin.ai had no failure detection,
#     so a blocked/404 download left the previous build in bin\ and this script reinstalled it
#     happily -- a "fresh install" reported 0.3.64 while the manifest served 0.3.68.
#     Offline installs are unaffected: no manifest answer means no check.
#
#     The comparison lives in functions under the BEGIN/END version-guard markers so
#     scripts/tests/test-install-version-guard.ps1 can extract and exercise the shipped
#     text instead of a copy of it.
# BEGIN version-guard
function ConvertTo-GpnVersion {
  # "0.3.70", "v0.3.70", "0.3.70+build7", "0.3.70-rc1", " 0.3.70 " -> [version] 0.3.70.
  # $null when there is nothing comparable. A cast that throws here used to escape into the
  # caller's catch and turn the whole guard into "version check skipped" -- a silent
  # disable, which is the exact failure class row 247 is about, so parsing never throws.
  param([string]$Text)
  if (-not $Text) { return $null }
  $t = ($Text.Trim() -split '\s+')[0]
  $t = $t -replace '^[^0-9]*', ''      # drop a leading v / product name
  $t = ($t -split '[+\-]')[0]          # drop +build metadata and -prerelease
  try { return [version]$t } catch { return $null }
}

function ConvertFrom-NodeVersionOutput {
  # 'gpn-node 0.3.85 (spec 55, c9e10f4)' -> 0.3.85. Anything else -> $null.
  # Deliberately strict: only a line that starts with the binary's own name (with or without
  # the .exe suffix -- the released 0.3.84 Windows binary prints `gpn-node.exe 0.3.84`, measured
  # on box 1 2026-11-28), or a line that is nothing but a version, counts. An error message must
  # never be read as a version.
  param([string]$Text)
  if (-not $Text) { return $null }
  $m = [regex]::Match($Text, '(?m)^\s*(?:gpn-node|gpn_node)(?:\.exe)?\s+v?([0-9]+\.[0-9]+\.[0-9]+)')
  if (-not $m.Success) {
    $m = [regex]::Match($Text, '(?m)^\s*v?([0-9]+\.[0-9]+\.[0-9]+)\s*$')
    if (-not $m.Success) { return $null }
  }
  return (ConvertTo-GpnVersion $m.Groups[1].Value)
}

function ReadVersionByRunning {
  # Ask the binary itself. Row 297: the released gpn-node.exe carries NO version
  # resource, so the file metadata answers $null on every real install and the guard
  # printed "version check skipped" on the machines it exists to protect.
  # Bounded on purpose: a binary that hangs, crashes or prints nothing must read as
  # unknown, never stall the installer, and never be mistaken for a version.
  param([string]$ExePath, [int]$TimeoutMs = 5000)
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $ExePath
  $psi.Arguments = '--version'
  $psi.UseShellExecute = $false
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $psi.CreateNoWindow = $true
  $proc = $null
  try {
    $proc = [System.Diagnostics.Process]::Start($psi)
    if (-not $proc.WaitForExit($TimeoutMs)) {
      Write-Host (" !  the installed gpn-node did not answer --version within {0}s -- treating its version as unknown" -f [int]($TimeoutMs / 1000)) -ForegroundColor Yellow
      try { $proc.Kill() } catch { }
      return $null
    }
    $out = $proc.StandardOutput.ReadToEnd()
    $v = ConvertFrom-NodeVersionOutput $out
    if ($v) { return $v }
    return $null
  } catch {
    return $null
  } finally {
    if ($proc) { try { $proc.Dispose() } catch { } }
  }
}

function Get-InstalledNodeVersion {
  # The version the binaries in $BinDir actually carry. $null = unknown, not "old".
  param([string]$BinDir)
  $nodeExe = Join-Path $BinDir 'gpn-node.exe'
  if (-not (Test-Path -LiteralPath $nodeExe)) { return $null }
  $vi = (Get-Item -LiteralPath $nodeExe).VersionInfo
  foreach ($raw in @($vi.ProductVersion, $vi.FileVersion)) {
    $v = ConvertTo-GpnVersion $raw
    if ($v) { return $v }
  }
  # No version resource (the shipped case, row 297): ask the binary. Only gpn-node.exe --
  # the chain node -- is asked. gpn_node.exe is the supervisor, and its argv handling must
  # never be poked from an installer.
  $v = ReadVersionByRunning $nodeExe
  if ($v) { return $v }
  return $null
}

function Assert-InstallNotOlderThanPublished {
  # Throws only when both sides are known and installed < published.
  param($Installed, $Published)
  if (-not $Installed -or -not $Published) { return }
  if ($Installed -lt $Published) {
    throw ("the binaries are {0} but the published release is {1} -- this install would " -f $Installed, $Published) + "leave an OLD version running. Re-download the archive (the one-command install now verifies size and sha256) and run install.ps1 from it."
  }
}
# END version-guard

# The text Assert-InstallNotOlderThanPublished throws is the contract with the catch below;
# match one phrase that only that throw uses, so a refused install can never be swallowed
# as a skipped check.
$script:VersionGuardRefusal = 'would leave an OLD version running'
try {
  $manifest = Invoke-RestMethod 'https://gpncoin.ai/releases.json' -TimeoutSec 15 -ErrorAction Stop
  $published = [string]$manifest.version
  $installed = Get-InstalledNodeVersion $BinDir
  $want = ConvertTo-GpnVersion $published
  if (-not $installed) {
    Warn "version check skipped: no readable version on the binaries in $BinDir (partial bundle?)"
  } elseif (-not $want) {
    Warn ("version check skipped: the manifest's version '" + $published + "' is not comparable")
  } else {
    Assert-InstallNotOlderThanPublished $installed $want
    Say "version check: installing $installed (published latest $published)"
  }
} catch {
  if ($_.Exception.Message -like ('*' + $script:VersionGuardRefusal + '*')) { throw }
  Warn ("version check skipped: " + $_.Exception.Message + " (offline install?)")
}

# 1a. version pointer: `data\update\current` is what the launcher runs and what
#     the updater flips to apply a release. An install that leaves it absent (or
#     dangling) makes every later update start the WRONG tree, and makes
#     `gpn_update` answer "what is installed" from a compiled-in constant.
#     Healed here, where a fresh install and a repair both pass. A version tree
#     that is present and complete wins; otherwise the launcher keeps using
#     bin\ (its documented fallback) and nothing is invented on disk.
function Repair-VersionPointer {
  $updateRoot = Join-Path $DataDir 'update'
  $versions   = Join-Path $updateRoot 'versions'
  $link       = Join-Path $updateRoot 'current'
  if (-not (Test-Path $versions)) { return }
  $trees = @(Get-ChildItem -LiteralPath $versions -Directory -ErrorAction SilentlyContinue |
    Where-Object { Test-Path (Join-Path $_.FullName 'gpn_node.exe') } |
    Sort-Object -Property @{ Expression = { try { [version]$_.Name } catch { [version]'0.0.0' } } })
  if ($trees.Count -eq 0) {
    Say 'no version tree yet -- the launcher runs bin\ until the first update installs one'
    return
  }
  $newest = $trees[-1].FullName
  $now = $null
  try { $now = @((Get-Item -LiteralPath $link -Force).Target) | Select-Object -First 1 } catch { }
  if ($now -and (Test-Path (Join-Path $link 'gpn_node.exe'))) { return }  # already good
  if ($WhatIf) {
    Write-Host "[whatif] point $link at $newest" -ForegroundColor Cyan
    return
  }
  if (Test-Path $link) { & cmd /c rmdir "$link" 2>&1 | Out-Null }
  & cmd /c mklink /J "$link" "$newest" 2>&1 | Out-Null
  if (Test-Path (Join-Path $link 'gpn_node.exe')) {
    Say "version pointer repaired: current -> $newest"
  } else {
    Warn "could not point $link at $newest -- the launcher will use bin\"
  }
}
Repair-VersionPointer

# 1b. firewall (#208): open the two inbound holes the node needs, before it is
#     started, so Windows never has reason to show "has blocked some features".
Repair-Firewall

# 1c. Defender exclusions (#209): with consent, so a new unsigned gpn-node.exe
#     is not quarantined at launch -- "the update stopped the node and it did
#     not come back". File-level and reversible; see the helper's header.
Repair-Defender

# 2. snapshot-first bootstrap, before the node is ever started against an empty
#    chain dir. Every failure is a logged fallback to peer sync (see
#    Invoke-FastSync); it never fails the install.
Invoke-FastSync

$gpnNode = Join-Path $BinDir 'gpn_node.exe'
$nodeExe = Join-Path $BinDir 'gpn-node.exe'

# 1b. Windows runtime: the release binaries are Rust MSVC builds and need the
# Visual C++ runtime. On a machine without it every .exe dies at load with
# 0xC0000135 (exit -1073741515) and prints NOTHING -- indistinguishable from
# "the installer did nothing".
function Get-ExeExitCode {
  param([string]$Exe, [string[]]$ExeArgs = @('key', '--help'))
  # An empty path used to reach Test-Path and throw: on box 3 (2026-11-03) this
  # happened because $nodeExe was assigned *after* the VC++ check, so the check
  # silently did nothing on every install.
  if ([string]::IsNullOrWhiteSpace($Exe)) { return 0 }
  if (-not (Test-Path $Exe)) { return 0 }
  try {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = ($ExeArgs -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    if (-not $p.WaitForExit(15000)) { try { $p.Kill() } catch { }; return 0 }
    return [int]$p.ExitCode
  } catch { return 0 }
}

function Test-MissingVCRuntime {
  param([string]$Exe)
  $rc = Get-ExeExitCode -Exe $Exe
  # signed and unsigned spellings of STATUS_DLL_NOT_FOUND
  return ($rc -eq -1073741515 -or $rc -eq 3221225781)
}

if (Test-MissingVCRuntime $nodeExe) {
  Say 'the binaries cannot load: missing Visual C++ runtime (0xC0000135) -- installing it'
  if ($WhatIf) {
    Write-Host '[whatif] would install the Microsoft Visual C++ 2015-2022 redistributable (x64)' -ForegroundColor Cyan
  } else {
    Invoke-Step 'install VC++ redistributable' {
      $wg = Get-Command winget -ErrorAction SilentlyContinue
      if ($wg) {
        & winget install --id Microsoft.VCRedist.2015+.x64 -e --accept-source-agreements --accept-package-agreements --disable-interactivity 2>&1 | Out-Null
      }
      if (Test-MissingVCRuntime $nodeExe) {
        $vc = Join-Path $env:TEMP 'vc_redist.x64.exe'
        Invoke-WebRequest -Uri 'https://aka.ms/vs/17/release/vc_redist.x64.exe' -OutFile $vc -UseBasicParsing
        # 2026-11-27 (row 256, clean Win11 24H2 guest): `Start-Process -Wait` on
        # vc_redist died with "This command cannot be run due to the error: No such
        # interface supported" -- it takes the shell-execute path, which needs an
        # interactive desktop, and a GPN install is often headless (PS Direct, a
        # service, a scheduled task). The runtime then stayed missing and the
        # installer printed a winget command that an eval machine cannot run at
        # all (no winget). Try Start-Process, then fall back to a shell-free
        # Process.Start, and report the redist's own exit code either way.
        $vcRc = $null
        try {
          $vcRc = (Start-Process -FilePath $vc -ArgumentList '/install','/quiet','/norestart' -Wait -PassThru -ErrorAction Stop).ExitCode
        } catch {
          Say "vc_redist: Start-Process failed ($($_.Exception.Message)) -- retrying without the shell"
          try {
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            $psi.FileName = $vc
            $psi.Arguments = '/install /quiet /norestart'
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $p = [System.Diagnostics.Process]::Start($psi)
            if (-not $p.WaitForExit(600000)) { try { $p.Kill() } catch { } }
            $vcRc = [int]$p.ExitCode
          } catch { Say "vc_redist: shell-free start also failed: $($_.Exception.Message)" }
        }
        Say "vc_redist exit code: $(if ($null -eq $vcRc) { 'unknown' } else { $vcRc })"
      }
    }
    if (Test-MissingVCRuntime $nodeExe) {
      Write-Host ''
      Write-Host 'The Visual C++ runtime is still missing, so the node cannot start.' -ForegroundColor Red
      Write-Host 'Install it with ONE of these, then run this installer again:' -ForegroundColor Red
      Write-Host '    download https://aka.ms/vs/17/release/vc_redist.x64.exe and run it, or' -ForegroundColor Red
      Write-Host '    winget install --id Microsoft.VCRedist.2015+.x64 -e' -ForegroundColor Red
      Write-Host 'A machine with no winget (Windows Server, Windows 11 Enterprise Evaluation,' -ForegroundColor Red
      Write-Host 'Server Core) has only the first option; it needs no network beyond aka.ms.' -ForegroundColor Red
      Write-Host "Log: $InstallLog" -ForegroundColor Red
      try { Stop-Transcript | Out-Null } catch { }
      exit 1
    }
    Say 'Visual C++ runtime installed'
  }
}

# 2. ollama: hard prerequisite -- the node refuses to start without it.
Say 'checking ollama (REQUIRED: gpn_node exits 69 without it)'
if (Test-Ollama) {
  Say 'ollama is already serving on 127.0.0.1:11434'
} else {
  $ollama = Get-Command ollama -ErrorAction SilentlyContinue
  if (-not $ollama -and -not $NoOllamaInstall) {
    # Installing ollama is the installer's job -- a fresh machine has none, and
    # "exit 1 and tell the user to run winget" is indistinguishable from a
    # crash when the window closes. Do it here instead.
    Say 'ollama is missing -- installing it (this can take a few minutes)'
    $helper = Join-Path $Root 'scripts\install-ollama.ps1'
    if ($WhatIf) {
      Write-Host "[whatif] would install ollama (winget Ollama.Ollama, else OllamaSetup.exe /VERYSILENT)" -ForegroundColor Cyan
      Write-Host "[whatif] would start ollama serve and pull the baseline models" -ForegroundColor Cyan
    } elseif (Test-Path $helper) {
      Invoke-Step 'install ollama + baseline models' {
        & powershell -NoProfile -ExecutionPolicy Bypass -File $helper
      }
      if ($LASTEXITCODE -ne 0) { Warn "ollama helper exited $LASTEXITCODE -- falling back to a direct install" }
    } else {
      Invoke-Step 'install ollama (direct)' {
        $wg = Get-Command winget -ErrorAction SilentlyContinue
        if ($wg) {
          & winget install --id Ollama.Ollama -e --accept-source-agreements --accept-package-agreements --silent 2>&1 | Out-Null
        }
        if (-not (Get-Command ollama -ErrorAction SilentlyContinue)) {
          $setup = Join-Path $env:TEMP 'OllamaSetup.exe'
          if (-not (Save-FileStreaming -Url 'https://ollama.com/download/OllamaSetup.exe' -Path $setup -Attempts 3)) {
            Write-Host 'Could not download the ollama installer from https://ollama.com/download/OllamaSetup.exe' -ForegroundColor Red
            Write-Host 'This is a download failure, not an ollama problem. Fix the network/firewall, then rerun install.ps1.' -ForegroundColor Red
            exit 1
          }
          Start-Process -FilePath $setup -ArgumentList '/VERYSILENT' -Wait
        }
      }
    }
    if (-not $WhatIf) {
      # The installer updated PATH in the machine scope; this process's copy is stale.
      $env:Path = [System.Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
                   [System.Environment]::GetEnvironmentVariable('Path', 'User')
      if (-not (Get-Command ollama -ErrorAction SilentlyContinue)) {
        $candidate = Join-Path $env:LOCALAPPDATA 'Programs\Ollama\ollama.exe'
        if (Test-Path $candidate) { $env:Path = (Split-Path -Parent $candidate) + ';' + $env:Path }
      }
      $ollama = Get-Command ollama -ErrorAction SilentlyContinue
    }
  }

  if (-not $ollama) {
    Write-Host ''
    Write-Host 'OLLAMA IS MISSING -- the node will REFUSE TO START without it.' -ForegroundColor Red
    Write-Host 'Install it, then run this installer again:' -ForegroundColor Red
    Write-Host '    winget install --id Ollama.Ollama -e'
    Write-Host '  or: powershell -ExecutionPolicy Bypass -File ".\scripts\install-ollama.ps1"'
    Write-Host ''
    if ($WhatIf) {
      Warn 'continuing because -WhatIf never changes anything'
    } else {
      Write-Host "Nothing else was changed (node not started). Re-run without -NoOllamaInstall to let the installer handle it." -ForegroundColor Red
      Write-Host "Log: $InstallLog" -ForegroundColor Red
      try { Stop-Transcript | Out-Null } catch { }
      exit 1
    }
  } else {
    Say 'starting ollama serve (detached)'
    Invoke-Step 'Start-Process ollama serve' {
      Start-Process -FilePath 'ollama' -ArgumentList 'serve' -WindowStyle Hidden
    }
    if (-not $WhatIf -and -not (Wait-Ollama -Seconds 60)) {
      Write-Host ''
      Write-Host 'ollama did not answer on http://127.0.0.1:11434/api/tags within 60s.' -ForegroundColor Red
      Write-Host 'The node will refuse to start until it does. Check it with:' -ForegroundColor Red
      Write-Host '    ollama serve'
      Write-Host '    curl http://127.0.0.1:11434/api/tags'
      Write-Host ''
      Write-Host 'Nothing else was changed.' -ForegroundColor Red
      exit 1
    }
  }
  Say 'ollama is serving'
}

# 3. launcher + the exit reporter it calls on every failure, and the
#    auto-update wrapper (shipped next to them; the GPN-Update task runs it)
[void](Write-Launcher)
Write-ReportScript
Write-UpdateWrapper
Write-StartGpn
Write-HiddenLaunch
Write-HiddenUpdate

# 4. wallet (so the payout address can be printed now) + node identity
$payout = 'unknown'
if (-not $WhatIf) {
  try {
    $env:GPN_BASE_PATH = $DataDir
    $env:GPN_SIGNER_FILE = Join-Path $DataDir 'keystore.json'
    $out = & $gpnNode --ensure-wallet 2>&1 | Out-String
    $m = [regex]::Match($out, 'payout account:\s*(\S+)')
    if ($m.Success) { $payout = $m.Groups[1].Value }
  } catch { Warn "could not provision the wallet yet: $($_.Exception.Message)" }
}

$homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { $env:HOME }
$keyFile = Join-Path $homeDir (Join-Path '.gpn' 'node-key')
if (-not (Test-Path $keyFile)) {
  Invoke-Step "generate this machine's node key ($keyFile)" {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $keyFile) | Out-Null
    & $nodeExe key generate-node-key --file $keyFile | Out-Null
  }
  if (-not $WhatIf -and -not (Test-Path $keyFile)) {
    Write-Host ''
    Write-Host "Could not create the node key at $keyFile -- refusing to start a node with a" -ForegroundColor Red
    Write-Host 'shared/default identity (two boxes with one key advertise the same peer id).' -ForegroundColor Red
    Write-Host "Log: $InstallLog" -ForegroundColor Red
    try { Stop-Transcript | Out-Null } catch { }
    exit 1
  }
}

# 5. autostart: node + ollama (ONLOGON) + the 6-hourly update check
Register-OllamaAutostart | Out-Null
Register-NodeTask
if (-not (Register-UpdateTask)) {
  # Task Scheduler refused (standard account): fall back to a Startup shortcut so
  # this machine still updates itself instead of waiting for a human.
  [void](Write-UpdateFallback)
} else {
  # #238: registration succeeding is not proof the live task can stop the node.
  [void](Assert-UpdateTaskElevation)
}

if (-not $NoStart) {
  if ($script:NodeAutostart -eq 'task') {
    Invoke-Step "schtasks /Run /TN $NodeTask" {
      $rc = Invoke-Schtasks @('/Run', '/TN', $NodeTask)
      if ($rc -eq 0) {
        Say "schtasks /Run $NodeTask returned 0; waiting for the node to appear"
      } else {
        # The task exists but cannot be started (typical when it belongs to
        # another account). Start it directly so the install still ends with a
        # running node -- that is the contract.
        Warn "schtasks /Run $NodeTask failed (rc=$rc) -- starting the node directly"
        Invoke-Step "start node detached: $NodeCmd" {
          Start-NodeDetached
        }
      }
    }
  } else {
    # No scheduled task (Startup shortcut only): start it now, or the operator
    # would have to log out and back in before anything runs.
    Say 'no scheduled task -- starting the node directly'
    Invoke-Step "start node detached: $NodeCmd" {
      Start-NodeDetached
    }
  }

  # #259: rc=0 from schtasks /Run is not proof the node started. Wait for a real
  # witness (a gpn-node process, or the RPC answering) before saying anything.
  if (-not $WhatIf) {
    Say 'checking that the node really started (process or RPC, up to 60s)'
    $startCheck = Confirm-NodeStarted -Seconds 60 -TaskName $NodeTask
    if (-not $startCheck.Started -and $script:NodeAutostart -eq 'task') {
      # The task produced nothing. One direct start before declaring failure: the
      # fault may be the task's logon type, not the binary.
      Warn "the $NodeTask task produced no node -- starting it directly"
      Invoke-Step "start node detached: $NodeCmd" {
        Start-NodeDetached
      }
      $startCheck = Confirm-NodeStarted -Seconds 60 -TaskName $NodeTask
    }
    if ($startCheck.Started) {
      Say "node is running (witness: $($startCheck.Witness))"
      if ($script:NodeAutostart -eq 'task' -and $startCheck.Witness -ne 'process') {
        Say "autostart is configured ($NodeTask); this machine starts it at logon"
      }
    } else {
      Write-Host ''
      Write-Host 'The node did NOT start -- the installer will not claim that it did.' -ForegroundColor Red
      if ($startCheck.Principal) {
        Write-Host "  scheduled task : $NodeTask (principal LogonType=$($startCheck.Principal)$(if ($startCheck.UserId) { ", user $($startCheck.UserId)" }))" -ForegroundColor Red
      }
      if ($startCheck.State) { Write-Host "  task state     : $($startCheck.State)" -ForegroundColor Red }
      if ($startCheck.LastTaskResult) {
        $ltrNote = if ($startCheck.LastTaskResult -eq '267011') { ' (0x41303 - task has not yet run)' } else { '' }
        Write-Host "  LastTaskResult : $($startCheck.LastTaskResult)$ltrNote" -ForegroundColor Red
      }
      if ($startCheck.Principal -eq 'Interactive') {
        Write-Host '  cause: the task runs at logon as an interactive user, and this install ran with no' -ForegroundColor Red
        Write-Host '         desktop session for that user -- so it can never start the node from here.' -ForegroundColor Red
        Write-Host "  fix:   log in as that user (then it starts at logon), or run from that session:" -ForegroundColor Red
        Write-Host "             schtasks /Run /TN $NodeTask" -ForegroundColor Red
        Write-Host "         or start it now with: $NodeCmd" -ForegroundColor Red
      } elseif (-not $startCheck.Principal) {
        Write-Host '  cause: no scheduled task could be queried and no node process or RPC appeared.' -ForegroundColor Red
        Write-Host "  fix:   start it by hand ($NodeCmd) and read $NodeLog" -ForegroundColor Red
      } else {
        Write-Host "  cause: the $NodeTask task did not produce a node (principal is not Interactive)." -ForegroundColor Red
        Write-Host "  fix:   start it by hand ($NodeCmd) and read $NodeLog" -ForegroundColor Red
      }
      Write-Host "  log:           $InstallLog" -ForegroundColor Red
      try { Stop-Transcript | Out-Null } catch { }
      exit 1
    }
  }
}

# One console window with the startup summary. The node is already running in the
# background, so this is a view only: closing it stops nothing.
if (-not $NoStart -and -not $WhatIf) {
  Invoke-Step 'open the startup summary window' {
    try {
      Start-Process -FilePath (Join-Path $InstallDir 'start-gpn.cmd') -WorkingDirectory $InstallDir | Out-Null
    } catch {
      Warn "could not open the startup summary window: $($_.Exception.Message)"
    }
  }
}

if ($Verify) {
  if ($WhatIf) {
    Write-Host '[whatif] would verify: /Run -> node up -> /End -> state Ready -> /Run -> node up' -ForegroundColor Cyan
  } else {
    [void](Verify-NodeTask)
  }
}

# 6. tell the operator exactly what happened
Write-Host ''
switch ($script:NodeAutostart) {
  'task'    { Write-Host "Autostart: scheduled task $NodeTask (starts at logon)." }
  'startup' { Write-Host "Autostart: Startup shortcut (no Task Scheduler permission needed; starts at logon)." }
  default   { Write-Host "Autostart: NOT configured -- run $NodeCmd after each login." }
}
Write-Host "Dashboard: $Dashboard"
Write-Host "  payout address: $payout"
Write-Host "  log:            $NodeLog"
Write-Host "  updates:        every 1h (+/- 10 min), log: $UpdateLog"
Write-Host "  stop:           schtasks /End /TN $NodeTask"
Write-Host ''
Write-Host 'Remove the autostart in one command (data + wallet are kept):'
Write-Host '  powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall'
try { Stop-Transcript | Out-Null } catch { }
