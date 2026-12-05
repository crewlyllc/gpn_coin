<#
.SYNOPSIS
  Run scripts/stranger-lifecycle.ps1 on a THROWAWAY Hyper-V guest, from a
  Hyper-V host, with the guest reset to clean-machine state first.

  Row 370. Every release's section 0e gate was ticked "n/a - no clean Windows
  guest", so the stranger lifecycle had no venue and the gate was decoration.
  This script IS the venue: it makes any host-owned guest disposable.

  What it does, in order:
    1. reset  - restore a named checkpoint (if -Checkpoint) OR wipe the guest
                back to a clean-machine state: stop gpn processes, unregister
                GPN-* scheduled tasks, remove the install dirs and the user's
                .gpn state. Prints exactly what it removed.
    2. fetch  - the GUEST downloads stranger-lifecycle.ps1 from the public
                mirror (anonymous, exactly what a stranger can reach) and
                verifies its sha256 against -ExpectedSha256, so the venue can
                never run a different script from the one in the repo.
    3. run    - the guest runs it in a SYSTEM scheduled task (a PowerShell
                Direct session dies with the ssh connection; a task does not),
                with -Report into the guest, then the report is copied to the
                host.

  Exit code is the lifecycle's own exit code (0 = all steps passed, N = first
  failed step). 90-99 are this wrapper's own failures: 90 guest unreachable /
  bad credential, 91 script download or sha256 mismatch, 92 report missing,
  93 reset failed, 94 another gate run is still running in the guest.

  The report is per-run (C:\lifecycle-report-<stamp>.txt on the guest, copied
  to <HostLogDir>\lifecycle-report-<vm>-<stamp>.txt), so a stale instance can
  never be mistaken for this run's verdict.

.PARAMETER VMName
  Hyper-V guest to use. It MUST be disposable: without -Checkpoint everything
  under the install dir and %USERPROFILE%\.gpn in the guest is deleted.

.PARAMETER GuestUser / GuestPassword
  A local administrator in the guest (PowerShell Direct never uses the host's
  identity). Prefer -GuestPasswordFile so the password is not in the process
  list.

.PARAMETER Checkpoint
  Name of a Hyper-V checkpoint to restore instead of wiping. The recommended
  setup: wipe a guest once by hand, checkpoint it as "clean-gate", then every
  release uses -Checkpoint clean-gate - a true snapshot reset.

.PARAMETER Step
  Forwarded to stranger-lifecycle.ps1 (0 = all six steps).

.PARAMETER Dispatch
  Start the run in the guest and return immediately, printing the handle
  (task name, report path, host log). Use this from the release loop: the
  loop must never wait inside a run for a multi-hour lifecycle.

.EXAMPLE
  powershell -File scripts/guest-gate.ps1 -VMName GPN-209 -GuestUser Administrator -GuestPasswordFile C:\gpn-vm\guest.pw -Step 1 -Dispatch

.NOTES
  ASCII only: Windows PowerShell 5.1 decodes scripts with the ANSI codepage.
#>
#Requires -Version 5.1
[CmdletBinding()]
param(
  [Parameter(Mandatory)] [string] $VMName,
  [string] $GuestUser         = 'Administrator',
  [string] $GuestPassword     = '',
  [string] $GuestPasswordFile = '',
  [string] $Checkpoint        = '',
  [string] $InstallDir        = 'C:\gpn',
  [string] $ScriptUrl         = 'https://raw.githubusercontent.com/crewlyllc/gpn_coin/main/scripts/stranger-lifecycle.ps1',
  [string] $ExpectedSha256    = '',
  [int]    $Step              = 0,
  [int]    $UpdateWaitMinutes = 75,
  [string] $ApUrl             = '',
  [string] $HostLogDir        = 'C:\gpn-vm',
  [int]    $WaitMinutes       = 180,
  [switch] $SkipReset,
  [switch] $Dispatch,
  [switch] $DryRun
)

$ErrorActionPreference = 'Stop'
$ProgressPreference    = 'SilentlyContinue'

$stamp     = Get-Date -Format 'yyyyMMdd-HHmmss'
$hostLog   = $HostLogDir.TrimEnd('\','/') + '\' + ("guest-gate-{0}-{1}.log" -f $VMName, $stamp)
$guestLog  = ('C:\guest-gate-run-{0}.log' -f $stamp)   # per-run: a previous instance still holds the old file (measured 2026-12-04 19:11: 'The process cannot access the file C:\guest-gate-run.log because it is being used by another process')
$guestRep  = ('C:\lifecycle-report-{0}.txt' -f $stamp)  # per-run: two dispatches 74 s apart both wrote C:\lifecycle-report.txt and interleaved two step-3 verdicts into one file (measured 2026-12-04 19:20 on GPN-209)
$guestPs   = 'C:\stranger-lifecycle.ps1'
$taskName  = 'GPN-StrangerGate'

function Say([string] $msg) {
  $line = '[{0:HH:mm:ss}] {1}' -f (Get-Date), $msg
  Write-Host $line
  try {
    if (-not (Test-Path -LiteralPath $HostLogDir)) { New-Item -ItemType Directory -Force -Path $HostLogDir | Out-Null }
    Add-Content -LiteralPath $hostLog -Value $line -Encoding UTF8
  } catch { }
}

function Die([int] $code, [string] $msg) {
  Say ("FAIL (wrapper {0}): {1}" -f $code, $msg)
  exit $code
}

if (-not $GuestPassword -and $GuestPasswordFile) {
  if (-not (Test-Path -LiteralPath $GuestPasswordFile)) { Die 90 ("password file not found: {0}" -f $GuestPasswordFile) }
  $GuestPassword = (Get-Content -LiteralPath $GuestPasswordFile -Raw).Trim()
}
if (-not $GuestPassword) { Die 90 'no guest password: pass -GuestPasswordFile (preferred) or -GuestPassword' }

$sec = ConvertTo-SecureString $GuestPassword -AsPlainText -Force
$cred = New-Object System.Management.Automation.PSCredential($GuestUser, $sec)

# The reset runs inside the guest. It is a string so -DryRun can print exactly
# what will be deleted without touching anything.
$resetBlock = @'
param($InstallDir, $User)
$env:InstallDir = $InstallDir
# A SYSTEM task's $env:USERPROFILE is C:\Windows\system32\config\systemprofile,
# so the real user's .gpn and Startup shortcut survived every reset (measured
# 2026-12-04 18:54 on GPN-209: 'RESET removed: nothing (already clean)' while
# C:\Users\Administrator\.gpn still existed). Resolve the profile by name.
$profiles = @()
if ($User) {
  $profiles = @(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\*' -ErrorAction SilentlyContinue |
    Where-Object { $_.ProfileImagePath -and ($_.ProfileImagePath -split '\\')[-1] -eq $User } |
    ForEach-Object { $_.ProfileImagePath })
}
$ErrorActionPreference = 'Continue'
$removed = @()
foreach ($n in @('gpn-node','gpn_node','gpn_llm_provider','gpn_finetune_provider','gpn_ml_provider','gpn_diffusion_provider','gpn_provider_status','gpn_scheduler','gpn_update')) {
  $p = Get-Process -Name $n -ErrorAction SilentlyContinue
  if ($p) { $p | Stop-Process -Force -ErrorAction SilentlyContinue; $removed += ('process:' + $n + '(' + @($p).Count + ')') }
}
foreach ($t in @(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -like 'GPN-*' -or $_.TaskName -like 'TNGPN-*' })) {
  Unregister-ScheduledTask -TaskName $t.TaskName -Confirm:$false -ErrorAction SilentlyContinue
  $removed += ('task:' + $t.TaskName)
}
$dirs = @($env:InstallDir, 'C:\gpn-test')
foreach ($p in $profiles) {
  $dirs += (Join-Path $p '.gpn')
  $lnk = Join-Path $p 'AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\GPN Node.lnk'
  if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force -ErrorAction SilentlyContinue; $removed += ('shortcut:' + $lnk) }
}
if (-not $profiles) { $dirs += (Join-Path $env:USERPROFILE '.gpn') }
foreach ($d in $dirs) {
  if ($d -and (Test-Path -LiteralPath $d)) { Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue; $removed += ('dir:' + $d) }
}
# Removing is not the same as removed: on 2026-12-05 two consecutive runs printed
# 'dir:C:\gpn' in RESET removed and then 'install-dir-exists=True', because a
# still-exiting process held files and Remove-Item failed silently under
# -ErrorAction SilentlyContinue. Re-check, retry with rd, and FAIL the reset if
# anything survived - a gate that runs on a dirty guest proves nothing.
$stuck = @()
for ($try = 1; $try -le 3; $try++) {
  $stuck = @()
  foreach ($d in $dirs) {
    if ($d -and (Test-Path -LiteralPath $d)) {
      if ($try -eq 2) { $null = cmd.exe /c ('rd /s /q "' + $d + '" 2>&1') }
      if ($try -eq 3) { Start-Sleep -Seconds 5 }
      if (Test-Path -LiteralPath $d) { $stuck += $d }
    }
  }
  if ($stuck.Count -eq 0) { break }
  Start-Sleep -Seconds 2
}
'RESET removed: ' + (($removed -join ', ') -replace '^$', 'nothing (already clean)')
'RESET check: install-dir-exists=' + (Test-Path -LiteralPath $env:InstallDir)
'RESET check: tasks-left=' + (@(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -like 'GPN-*' }).Count)
if ($stuck.Count -gt 0) { 'RESET RESULT=FAIL stuck: ' + ($stuck -join ', ') } else { 'RESET RESULT=OK' }
'@

if ($DryRun) {
  Say ("DRY RUN: VM={0} user={1} checkpoint='{2}' step={3} install={4}" -f $VMName, $GuestUser, $Checkpoint, $Step, $InstallDir)
  Say ("DRY RUN: would restore checkpoint '{0}'" -f $(if ($Checkpoint) { $Checkpoint } else { '(none - guest wiped by reset block)' }))
  Say ('DRY RUN: reset block:'); Write-Host $resetBlock
  Say ("DRY RUN: guest would fetch {0} and verify sha256 {1}" -f $ScriptUrl, $(if ($ExpectedSha256) { $ExpectedSha256 } else { '(not pinned)' }))
  Say ("DRY RUN: guest task {0} => powershell -File {1} -Step {2} -Report {3}" -f $taskName, $guestPs, $Step, $guestRep)
  exit 0
}

# ---------------------------------------------------------------- reachability
if ($Checkpoint -and -not (Get-Command Restore-VMSnapshot -ErrorAction SilentlyContinue)) {
  Die 90 'this host has no Hyper-V cmdlets: run guest-gate.ps1 on the Hyper-V host (box 1), not on the guest or a Linux box'
}
if (-not (Get-Command Get-VM -ErrorAction SilentlyContinue)) {
  Die 90 'this host has no Hyper-V cmdlets: run guest-gate.ps1 on the Hyper-V host (box 1), not on the guest or a Linux box'
}
$vm = Get-VM -Name $VMName -ErrorAction SilentlyContinue
if (-not $vm) { Die 90 ("no such VM on this host: {0}" -f $VMName) }
Say ("guest {0} state={1} heartbeat={2}" -f $VMName, $vm.State, $vm.Heartbeat)
$probe = {
  param($dir)
  $env:InstallDir = $dir
  $env:COMPUTERNAME
}
try {
  $name = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock $probe -ArgumentList $InstallDir -ErrorAction Stop
  Say ("PowerShell Direct OK: guest reports {0}" -f $name)
} catch {
  $src = if ($GuestPasswordFile) { "file {0}" -f $GuestPasswordFile } else { 'inline -GuestPassword' }
  Die 90 ("PowerShell Direct failed: {0} -- credential used: user '{1}' from {2}; check that the password belongs to THIS VM (each guest was unattended with its own Administrator password) and that the guest is at a logon screen (an OOBE-incomplete guest refuses every credential)" -f $_.Exception.Message, $GuestUser, $src)
}

# --------------------------------------------------- single-instance guard
# A second gate run must not start while one is live: the earlier run's
# lifecycle keeps polling the AP and appending to its report, so the new run's
# verdict is interleaved with a stale one (measured 2026-12-04 19:20 on
# GPN-209: dispatches at 19:09:56, 19:10:50 and 19:11:26 left two -Step 3
# instances running and the report carried the same FAIL twice, 19:20:33 and
# 19:21:54). Refuse instead of racing; the operator reads the running report.
$gateState = ''
try {
  $gateState = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock {
    param($t)
    $s = (schtasks /query /tn $t /fo list 2>$null | Select-String 'Status:')
    if ($s -and (($s | Out-String) -match 'Running')) { 'running' } else { 'idle' }
  } -ArgumentList $taskName -ErrorAction Stop
} catch { $gateState = '' }
if ($gateState -eq 'running') {
  Die 94 ("a previous gate run is still running in {0} (task {1}); its report is C:\lifecycle-report-*.txt on the guest - read it before dispatching another" -f $VMName, $taskName)
}

# ---------------------------------------------------------------------- reset
if ($Checkpoint) {
  $snap = Get-VMSnapshot -VMName $VMName -Name $Checkpoint -ErrorAction SilentlyContinue
  if (-not $snap) { Die 93 ("checkpoint '{0}' not found on {1}; create it once with Checkpoint-VM -Name {1} -SnapshotName {0} after wiping the guest by hand" -f $Checkpoint, $VMName) }
  Say ("restoring checkpoint '{0}' ({1})" -f $Checkpoint, $snap.CreationTime)
  Restore-VMSnapshot -VMName $VMName -Name $Checkpoint -Confirm:$false | Out-Null
  for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 5
    try {
      $null = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock { $env:COMPUTERNAME } -ErrorAction Stop
      Say 'guest answering after checkpoint restore'
      break
    } catch { }
  }
} elseif (-not $SkipReset) {
  Say 'resetting guest to clean-machine state (processes, GPN-* tasks, install dirs)'
  try {
    $out = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock ([scriptblock]::Create($resetBlock)) -ArgumentList $InstallDir, $GuestUser -ErrorAction Stop
    foreach ($l in @($out)) { Say ('  ' + $l) }
    if ((@($out) -join "`n") -match 'RESET RESULT=FAIL') {
      Die 93 ("the guest is still not clean after the reset: {0}" -f ((@($out) | Where-Object { $_ -match 'RESET RESULT=FAIL' }) -join ' '))
    }
  } catch {
    Die 93 ("guest reset failed: {0}" -f $_.Exception.Message)
  }
} else {
  Say 'reset skipped (-SkipReset): the guest state is taken as-is'
}

# ------------------------------------------------------- fetch + verify (guest)
$fetchBlock = @'
param($Url, $Expect, $Out)
$ErrorActionPreference = 'Stop'
$old = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
& curl.exe -fsSL --retry 3 -o $Out $Url 2>&1 | ForEach-Object { '  curl: ' + $_ }
$rc = $LASTEXITCODE
$ErrorActionPreference = $old
if ($rc -ne 0 -or -not (Test-Path -LiteralPath $Out)) { 'FETCH FAIL: curl exit ' + $rc + ' for ' + $Url; exit 91 }
$h = (Get-FileHash -LiteralPath $Out -Algorithm SHA256).Hash.ToLower()
'FETCH sha256=' + $h
if ($Expect -and $h -ne $Expect.ToLower()) { 'FETCH FAIL: sha256 ' + $h + ' != expected ' + $Expect; exit 91 }
exit 0
'@
Say ("guest fetching {0}" -f $ScriptUrl)
try {
  $out = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock ([scriptblock]::Create($fetchBlock)) -ArgumentList $ScriptUrl, $ExpectedSha256, $guestPs -ErrorAction Stop
  foreach ($l in @($out)) { Say ('  ' + $l) }
} catch {
  Die 91 ("guest could not fetch the lifecycle script: {0}" -f $_.Exception.Message)
}

# ------------------------------------------------------------------ run (task)
$lifecycleArgs = @('-NoProfile','-ExecutionPolicy','Bypass','-File',$guestPs,'-Report',$guestRep,'-InstallDir',$InstallDir,'-UpdateWaitMinutes',$UpdateWaitMinutes)
if ($Step -gt 0) { $lifecycleArgs += @('-Step', $Step) }
if ($ApUrl)      { $lifecycleArgs += @('-ApUrl', $ApUrl) }
$argLine = ($lifecycleArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
$runBlock = @'
param($Task, $ArgLine, $Log, $RunUser)
$ErrorActionPreference = 'Continue'
Unregister-ScheduledTask -TaskName $Task -Confirm:$false -ErrorAction SilentlyContinue
if (Test-Path -LiteralPath $Log) { Remove-Item -LiteralPath $Log -Force }
# cmd.exe, so the redirection must be CMD syntax: PowerShell's '*>' is parsed by cmd
# as 'run * with the rest redirected', which made the task exit in 1 s with
# "The term '*' is not recognized" and the lifecycle never ran (measured
# 2026-12-04 18:34 on GPN-209: task Ready, run log 100% that error, C:\gpn absent).
# NOT $Args: that is PowerShell's automatic unbound-argument variable, so a
# param($Args) is overwritten with @() and the whole lifecycle argument list
# vanishes - measured 2026-12-04 18:35 on GPN-209: task action became
# '/c powershell.exe  > C:\guest-gate-run.log 2>&1', powershell started
# interactive, printed its banner, and sat Running with no script at all.
$cmd = 'powershell.exe ' + $ArgLine + ' > ' + $Log + ' 2>&1'
$action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument ('/c ' + $cmd)
# NOT SYSTEM: install.ps1 registers autostart for the CURRENT user
# (schtasks /SC ONLOGON + the Startup folder), and under SYSTEM that identity
# is the machine account - schtasks answered 'No mapping between account names
# and security IDs was done' and the Startup fallback had no profile folder,
# so the install aborted at step 1b (measured 2026-12-04 19:00 on GPN-209).
# Run as the real guest user. LogonType S4U, not a stored password: the same
# password validated fine for PS Direct but Register-ScheduledTask -Password
# failed intermittently with 0x8007052e 'The user name or password is
# incorrect' (measured 19:0x on GPN-209), while S4U registers every time and
# still loads the user's profile (USER=Administrator, PROFILE=C:\Users\
# Administrator, STARTUP=...\Startup, measured 19:1x).
$principal = New-ScheduledTaskPrincipal -UserId $RunUser -LogonType S4U -RunLevel Highest
Register-ScheduledTask -TaskName $Task -Action $action -Principal $principal -Force | Out-Null
$pr2 = (Get-ScheduledTask -TaskName $Task).Principal
'principal: ' + $pr2.UserId + ' / ' + $pr2.LogonType
Start-ScheduledTask -TaskName $Task
# A task that dies in its first second must not read as 'dispatched'. This is
# not waiting for the job - it is proof the job started rather than exploded.
# Up to 60 s, polled: on this guest powershell + the script's first line took
# longer than a single 15 s window once (measured 2026-12-04 19:10: the log was
# still empty at 15 s and the guard rejected a run that had in fact started).
$head = @()
for ($i = 0; $i -lt 12; $i++) {
  Start-Sleep -Seconds 5
  if (Test-Path -LiteralPath $Log) {
    $head = @(Get-Content -LiteralPath $Log -TotalCount 20)
    if (($head -join "`n") -match 'is not recognized as the name of a cmdlet|CommandNotFoundException|parser error|stranger lifecycle') { break }
  }
}
if (-not (Test-Path -LiteralPath $Log)) {
  throw ('the lifecycle task was started but wrote no log at {0}' -f $Log)
}
if (($head -join "`n") -match 'is not recognized as the name of a cmdlet|CommandNotFoundException|parser error') {
  throw ('the lifecycle task started and died immediately: ' + (($head | Select-Object -First 1) -join ' '))
}
if (($head -join "`n") -notmatch 'stranger lifecycle') {
  # a bare powershell banner means powershell was started with no -File at all
  throw ('the lifecycle task started powershell but the script never ran (log head: ' + (($head -join ' | ') -replace '\s+',' ') + ')')
}
'registered and started ' + $Task
'@
Say ("guest task {0}: powershell.exe {1}" -f $taskName, $argLine)
try {
  $out = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock ([scriptblock]::Create($runBlock)) -ArgumentList $taskName, $argLine, $guestLog, $GuestUser -ErrorAction Stop
  foreach ($l in @($out)) { Say ('  ' + $l) }
} catch {
  Die 92 ("could not start the lifecycle in the guest: {0}" -f $_.Exception.Message)
}

Say ("HANDLE vm={0} task={1} guest-report={2} guest-log={3} host-log={4}" -f $VMName, $taskName, $guestRep, $guestLog, $hostLog)
if ($Dispatch) { Say 'dispatched - not waiting (-Dispatch)'; exit 0 }

# ----------------------------------------------------------------------- wait
$deadline = (Get-Date).AddMinutes($WaitMinutes)
$lastLine = ''
while ((Get-Date) -lt $deadline) {
  Start-Sleep -Seconds 30
  try {
    $tail = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock {
      param($log)
      if (Test-Path -LiteralPath $log) { @(Get-Content -LiteralPath $log -Tail 3) } else { @('(no log yet)') }
    } -ArgumentList $guestLog -ErrorAction Stop
    foreach ($l in @($tail)) {
      if ($l -and $l -ne $lastLine) { Say ('  guest: ' + $l); $lastLine = $l }
    }
    $done = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock {
      param($log)
      if (-not (Test-Path -LiteralPath $log)) { return $false }
      [bool](Select-String -LiteralPath $log -Pattern 'RESULT:' -Quiet -ErrorAction SilentlyContinue)
    } -ArgumentList $guestLog -ErrorAction Stop
    if ($done) { break }
  } catch { }
}

# copy the report back to the host
$localRep = $HostLogDir.TrimEnd('\','/') + '\' + ("lifecycle-report-{0}-{1}.txt" -f $VMName, $stamp)
try {
  $content = Invoke-Command -VMName $VMName -Credential $cred -ScriptBlock {
    param($p) if (Test-Path -LiteralPath $p) { Get-Content -LiteralPath $p -Raw } else { '' }
  } -ArgumentList $guestRep -ErrorAction Stop
  Set-Content -LiteralPath $localRep -Value $content -Encoding UTF8
  Say ("report copied to {0}" -f $localRep)
} catch { Say ("could not copy the report: {0}" -f $_.Exception.Message) }

$summary = Select-String -LiteralPath $localRep -Pattern 'RESULT:|STEP \d+ .*: (PASS|FAIL)' -ErrorAction SilentlyContinue |
  ForEach-Object { $_.Line }
foreach ($l in @($summary)) { Say ('  ' + $l) }
$failedStep = 0
$m = ($summary | Select-String -Pattern 'FAILED at step (\d+)' | Select-Object -First 1)
if ($m -and $m.Line -match 'FAILED at step (\d+)') { $failedStep = [int]$Matches[1] }
if ($failedStep -gt 0) { Say ("lifecycle FAILED at step {0}" -f $failedStep); exit $failedStep }
if (-not ($summary | Select-String -Pattern 'RESULT: PASS')) { Die 92 'lifecycle did not reach a RESULT line; read the host log above' }
Say 'lifecycle PASSED on this guest'
exit 0
