# Behavioural tests for the generated Windows firewall helper (#208, row 352).
#
# The rules are the difference between a node that peers with the world and one
# that silently talks to nobody. Row 352 found that the helper wrote ONE program
# rule naming `data\update\current\gpn-node.exe`, so the first bundle update --
# which executes from `data\update\versions\<v>\` -- left the node covered by
# nothing but the 30333 port rule, and that the helper binaries (gpn_provider_
# status.exe, gpn_llm_provider.exe, ...) had never been covered at all.
#
# The helper lives inside install.ps1 as $FirewallHelperTemplate. This script
# extracts it, prepends stubs for the firewall cmdlets, and runs the result in a
# child pwsh -- a child, because the helper legitimately calls `exit`.
#
# Covered:
#   -  fresh install      -> one rule per gpn binary, in bin\ and in the version
#                            tree, all profiles, plus the TCP 30333 port rule
#   -  rerun              -> idempotent ("already present"), no duplicates
#   -  new version tree   -> rules for the new tree are created and the ones
#                            naming the previous tree are pruned
#   -  helper binaries    -> gpn_provider_status.exe and friends get rules too
#   -  not admin          -> exit 2 with the elevated command and the count
#   -  foreign install    -> a rule naming another install's image is left alone
#   -  old Private rule   -> widened to all profiles
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$installer = Join-Path $root 'install.ps1'
$tmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ('gpn-firewall-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tmpRoot | Out-Null

$text = Get-Content -LiteralPath $installer -Raw
$marker = '$FirewallHelperTemplate' + " = @'"
$start = $text.IndexOf($marker)
if ($start -lt 0) { throw "could not find `$FirewallHelperTemplate in $installer" }
$start = $text.IndexOf("`n", $start) + 1
$end = $text.IndexOf("`n'@", $start)
if ($end -lt 0) { throw 'could not find the end of the firewall helper template' }
$template = $text.Substring($start, $end - $start)

# Strip the template's own param block: the generated file supplies one
# (param() must be the first statement of a script, so the test file owns it).
$lines = $template -split "`n"
$bodyLines = @()
$stripped = $false
foreach ($l in $lines) {
  if (-not $stripped -and $l -match '^\s*param\(.*\)\s*$') { $stripped = $true; continue }
  $bodyLines += $l
}
if (-not $stripped) { throw 'the helper template has no single-line param() block' }
$body = $bodyLines -join "`n"

$script:fail = 0
function Check($cond, $what) {
  if ($cond) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:fail++ }
}

# ---- a stateful stand-in for the Windows firewall --------------------------
$stub = @'
$env:OS = 'Windows_NT'
$script:StatePath = '__STATE__'
function Read-FwState {
  if (Test-Path $script:StatePath) {
    return @((Get-Content -LiteralPath $script:StatePath -Raw | ConvertFrom-Json))
  }
  return @()
}
function Save-FwState($rules) {
  ,@($rules) | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $script:StatePath -Encoding utf8
}
function Get-NetFirewallRule {
  [CmdletBinding()]
  param([string]$DisplayName)
  $all = @(Read-FwState)
  if (-not $DisplayName) { return $all }
  return @($all | Where-Object { $_.DisplayName -like $DisplayName })
}
function Get-NetFirewallApplicationFilter {
  [CmdletBinding()]
  param($AssociatedNetFirewallRule)
  if (-not $AssociatedNetFirewallRule.Program) { return $null }
  return [pscustomobject]@{ Program = $AssociatedNetFirewallRule.Program }
}
function Get-NetFirewallPortFilter {
  [CmdletBinding()]
  param($AssociatedNetFirewallRule)
  return [pscustomobject]@{ LocalPort = $AssociatedNetFirewallRule.LocalPort }
}
function New-NetFirewallRule {
  [CmdletBinding()]
  param($DisplayName, $Direction, $Action, $Profile, $Program, $Enabled, $Protocol, $LocalPort, $Description)
  $rules = @(Read-FwState)
  $rules += [pscustomobject]@{
    DisplayName = $DisplayName
    Direction   = $Direction
    Action      = $Action
    Profile     = $Profile
    Program     = $Program
    LocalPort   = $LocalPort
    Enabled     = if ($Enabled -eq $true) { 'True' } else { 'False' }
  }
  Save-FwState $rules
}
function Remove-NetFirewallRule {
  [CmdletBinding()]
  param([string]$DisplayName)
  $rules = @(Read-FwState | Where-Object { $_.DisplayName -ne $DisplayName })
  Save-FwState $rules
}
function Set-NetFirewallRule {
  [CmdletBinding()]
  param([string]$DisplayName, $Profile)
  $rules = @(Read-FwState)
  foreach ($r in $rules) { if ($r.DisplayName -eq $DisplayName) { $r.Profile = $Profile } }
  Save-FwState $rules
}
function Get-NetConnectionProfile {
  [CmdletBinding()]
  param()
  return [pscustomobject]@{ NetworkCategory = 'Private' }
}
'@

# Runs one case. Returns @{ Code; Out; Log; Rules; Dir }.
function Invoke-Helper {
  param(
    [string]$Name,
    [switch]$Admin,
    [string]$StateJson
  )
  $dir = Join-Path $tmpRoot $Name
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  $state = Join-Path $dir 'rules.json'
  if ($StateJson) { Set-Content -LiteralPath $state -Value $StateJson -Encoding utf8 }

  $pre = $stub.Replace('__STATE__', $state)
  if ($Admin) { $pre += "`nfunction Test-FwAdmin { return `$true }`n" }
  else { $pre += "`nfunction Test-FwAdmin { return `$false }`n" }

  $file = Join-Path $dir 'fix-firewall.ps1'
  $full = "param([switch]`$Elevated)`n" + $pre + "`n" + $body.Replace('__INSTALL_DIR__', $dir)
  Set-Content -LiteralPath $file -Value $full -Encoding utf8

  $env:GPN_NO_ELEVATE = '1'
  $out = @(& (Get-Process -Id $PID).Path -NoProfile -ExecutionPolicy Bypass -File $file 2>&1 |
            ForEach-Object { [string]$_ })
  $code = $LASTEXITCODE
  Remove-Item Env:GPN_NO_ELEVATE -ErrorAction SilentlyContinue
  $logPath = Join-Path $dir 'firewall.log'
  $log = if (Test-Path $logPath) { Get-Content -LiteralPath $logPath -Raw } else { '' }
  $rules = if (Test-Path $state) { @(Get-Content -LiteralPath $state -Raw | ConvertFrom-Json) } else { @() }
  return [pscustomobject]@{ Code = $code; Out = ($out -join "`n"); Log = $log; Rules = $rules; Dir = $dir }
}

# ---- an install with bin\ plus a version tree ------------------------------
$bins = @('gpn-node.exe', 'gpn_node.exe', 'gpn_provider_status.exe', 'gpn_llm_provider.exe',
          'gpn_diffusion_provider.exe', 'gpn_ml_provider.exe', 'gpn_finetune_provider.exe')
function New-Install {
  param([string]$Name, [string[]]$Versions)
  $dir = Join-Path $tmpRoot $Name
  New-Item -ItemType Directory -Force -Path (Join-Path $dir 'bin') | Out-Null
  New-Item -ItemType Directory -Force -Path (Join-Path $dir 'data/update/current') | Out-Null
  foreach ($v in $Versions) {
    $vd = Join-Path $dir "data/update/versions/$v"
    New-Item -ItemType Directory -Force -Path $vd | Out-Null
    foreach ($b in $bins) { Set-Content -LiteralPath (Join-Path $vd $b) -Value 'x' }
  }
  foreach ($b in $bins) {
    Set-Content -LiteralPath (Join-Path $dir 'bin' $b) -Value 'x'
    Set-Content -LiteralPath (Join-Path $dir 'data/update/current' $b) -Value 'x'
  }
  return $dir
}

# -- 1. fresh install creates a rule per binary, plus the port --------------
$null = New-Install -Name 'fresh' -Versions @('0.3.92')
$r = Invoke-Helper -Name 'fresh' -Admin
Check ($r.Code -eq 0) "fresh: exit 0 (got $($r.Code))"
$prog = @($r.Rules | Where-Object { $_.Program -and $_.Program -ne 'Any' })
$port = @($r.Rules | Where-Object { $_.LocalPort -eq 30333 })
Check ($port.Count -eq 1) "fresh: one TCP 30333 rule (got $($port.Count))"
# Row 452: the access point's port is opened alongside peering.
$portAp = @($r.Rules | Where-Object { $_.LocalPort -eq 8092 })
Check ($portAp.Count -eq 1) "fresh: one TCP 8092 rule (got $($portAp.Count))"
# each binary in bin + current + versions/0.3.92
Check ($prog.Count -eq ($bins.Count * 3)) "fresh: $($bins.Count * 3) program rules (got $($prog.Count))"
foreach ($b in $bins) {
  $hit = @($prog | Where-Object { $_.Program -like "*$b" })
  Check ($hit.Count -ge 2) "fresh: $b is covered in bin and in the version tree (got $($hit.Count))"
}
$notAny = @($r.Rules | Where-Object { $_.Profile -ne 'Any' })
Check ($notAny.Count -eq 0) "fresh: every rule allows all profiles (offenders: $(($notAny | ForEach-Object { $_.DisplayName }) -join ', '))"
Check ($r.Log -match 'created \d+ of \d+ program rule\(s\) for version 0\.3\.92') 'fresh: the log names the version it covered'

# -- 2. rerun is idempotent ------------------------------------------------
$before = $r.Rules.Count
$r2 = Invoke-Helper -Name 'fresh' -Admin
Check ($r2.Code -eq 0) "rerun: exit 0 (got $($r2.Code))"
Check ($r2.Rules.Count -eq $before) "rerun: no duplicate rules (was $before, now $($r2.Rules.Count))"
Check ($r2.Log -match 'already present \(inbound, all profiles\).*for version 0\.3\.92') 'rerun: says already present, for the version'

# -- 3. a NEW version tree is covered and the old tree's rules pruned ------
$dir = $r.Dir
$v93 = Join-Path $dir 'data/update/versions/0.3.93'
New-Item -ItemType Directory -Force -Path $v93 | Out-Null
foreach ($b in $bins) { Set-Content -LiteralPath (Join-Path $v93 $b) -Value 'x' }
# `current` follows the newest tree, as the updater leaves it
foreach ($b in $bins) { Set-Content -LiteralPath (Join-Path $dir 'data/update/current' $b) -Value 'x' }
$r3 = Invoke-Helper -Name 'fresh' -Admin
Check ($r3.Code -eq 0) "new tree: exit 0 (got $($r3.Code))"
$coveredNew = @($r3.Rules | Where-Object { $_.Program -like '*versions*0.3.93*' })
Check ($coveredNew.Count -eq $bins.Count) "new tree: a rule per binary in versions/0.3.93 (got $($coveredNew.Count))"
$stale = @($r3.Rules | Where-Object { $_.Program -like '*versions*0.3.92*' })
Check ($stale.Count -eq 0) "new tree: no rule still names versions/0.3.92 (got $($stale.Count))"
Check ($r3.Log -match 'for version 0\.3\.93') 'new tree: the log names the new version'

# -- 4. not admin: exit 2, the exact command, the count -------------------
$null = New-Install -Name 'noadmin' -Versions @('0.3.92')
$r = Invoke-Helper -Name 'noadmin'
Check ($r.Code -eq 2) "not admin: exit 2 (got $($r.Code))"
Check ($r.Log -match 'needs an elevated run: powershell -ExecutionPolicy Bypass -File') 'not admin: names the elevated command'
Check ($r.Log -match 'missing \d+ of \d+ program rule\(s\)') 'not admin: says how many rules are missing'
Check (@($r.Rules).Count -eq 0) 'not admin: nothing was written'

# -- 5. a foreign install's rule is left alone ---------------------------
$foreignDir = Join-Path $tmpRoot 'other-install/bin'
New-Item -ItemType Directory -Force -Path $foreignDir | Out-Null
$foreignExe = Join-Path $foreignDir 'gpn-node.exe'
Set-Content -LiteralPath $foreignExe -Value 'x'
$state = @(
  [pscustomobject]@{ DisplayName = 'GPN node (gpn-node.exe)'; Direction = 'Inbound'; Action = 'Allow'; Profile = 'Any'; Program = $foreignExe; LocalPort = $null; Enabled = 'True' }
) | ConvertTo-Json -Depth 4
$null = New-Install -Name 'foreign' -Versions @('0.3.92')
$r = Invoke-Helper -Name 'foreign' -Admin -StateJson $state
$kept = @($r.Rules | Where-Object { $_.DisplayName -eq 'GPN node (gpn-node.exe)' })
Check ($kept.Count -eq 1 -and $kept[0].Program -eq $foreignExe) "foreign: the other installs rule still names its own program"
Check ($r.Log -match 'left alone: .*belong to another install') 'foreign: the log says it was left alone'

# -- 6. an old Private-only rule is widened, not duplicated --------------
$ownDir = New-Install -Name 'widen' -Versions @('0.3.92')
$ownExe = Join-Path $ownDir 'data/update/current/gpn-node.exe'
$state = @(
  [pscustomobject]@{ DisplayName = 'GPN node (gpn-node.exe)'; Direction = 'Inbound'; Action = 'Allow'; Profile = 'Private'; Program = $ownExe; LocalPort = $null; Enabled = 'True' }
) | ConvertTo-Json -Depth 4
$r = Invoke-Helper -Name 'widen' -Admin -StateJson $state
$widened = @($r.Rules | Where-Object { $_.DisplayName -eq 'GPN node (gpn-node.exe)' })
Check ($widened.Count -eq 1) "widen: still exactly one rule with that name (got $($widened.Count))"
Check ($widened[0].Profile -eq 'Any') "widen: the rule now allows all profiles (got $($widened[0].Profile))"

Remove-Item -LiteralPath $tmpRoot -Recurse -Force -ErrorAction SilentlyContinue
if ($script:fail -gt 0) { Write-Host "FAILED: $script:fail check(s)"; exit 1 }
Write-Host 'all firewall-rule checks passed'
exit 0
