# Behavioural tests for #238: the GPN-Update task must run at the same integrity
# level as GPN-Node, or it cannot stop the node it is replacing.
#
# The field failure (box 1, 2026-11-22 03:15 PT): GPN-Update was RunLevel=Limited
# (registered 2026-11-01 by an older installer) while GPN-Node ran at Highest.
# Stop-NodeTree answered "Access is denied - it may be elevated", the wrapper
# refused to apply, and the box stayed on 0.3.66 forever while every check step
# succeeded. The XML has said HighestAvailable since 2026-11-17 -- the LIVE task
# is the only proof, which is what Assert-UpdateTaskElevation asks for.
#
# Covered:
#   A  live task at Highest                          -> pass, no re-registration
#   B  live task at Limited, re-register fixes it     -> pass, exactly one re-register
#   C  live task at Limited twice                     -> fail, warns it will not update
#   D  RunLevel unreadable (no ScheduledTasks module) -> fail with a clear warning
#   E  the update task XML carries HighestAvailable   -> the shipped config agrees
#   F  node registration asks for /RL HIGHEST         -> the two levels are meant to match
#   G  both installer paths call the verification     -> fresh install and deploy-only
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$installer = Join-Path $root 'install.ps1'
$raw = Get-Content -LiteralPath $installer -Raw

$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($installer, [ref]$tokens, [ref]$errors)
if ($errors -and $errors.Count -gt 0) { throw ('install.ps1 does not parse: ' + ($errors[0].Message)) }

$script:says = @()
$script:warns = @()
function Say($m) { $script:says += [string]$m }
function Warn($m) { $script:warns += [string]$m }
$UpdateTask = 'GPN-Update'
$NodeTask = 'GPN-Node'

$wanted = @('Get-TaskRunLevel', 'Assert-UpdateTaskElevation')
$found = @{}
foreach ($f in $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true)) {
  if ($wanted -contains $f.Name) { $found[$f.Name] = $true; . ([scriptblock]::Create($f.Extent.Text)) }
}
foreach ($n in $wanted) { if (-not $found.ContainsKey($n)) { throw "could not find function $n in $installer" } }

$script:fail = 0
function Ok($name, $cond, $detail) {
  if ($cond) { Write-Host ("ok   " + $name) }
  else { Write-Host ("FAIL " + $name + "  " + $detail); $script:fail++ }
}
function Reset-Log { $script:says = @(); $script:warns = @() }

# ---- A: already correct, nothing to do ------------------------------------
Reset-Log
$calls = 0
$r = Assert-UpdateTaskElevation -RunLevelProbe { param($n) 'Highest' } -Reregister { $script:calls++ }
Ok 'A a Highest task passes' ($r -eq $true) ("r=" + $r)
Ok 'A nothing is re-registered' ($script:calls -eq 0) ("calls=" + $script:calls)
Ok 'A the pass is reported' (@($script:says).Count -gt 0 -and (@($script:says) -join ' ') -like '*RunLevel=Highest*') ("says=" + (@($script:says) -join '|'))

# ---- B: stale Limited task, one re-register fixes it ----------------------
Reset-Log
$script:calls = 0
$script:probeN = 0
$r = Assert-UpdateTaskElevation -RunLevelProbe {
  param($n)
  if ($n -eq 'GPN-Node') { return 'Highest' }
  $script:probeN++
  if ($script:probeN -eq 1) { return 'Limited' } else { return 'Highest' }
} -Reregister { $script:calls++ }
Ok 'B a Limited task is replaced and then passes' ($r -eq $true) ("r=" + $r)
Ok 'B exactly one re-registration' ($script:calls -eq 1) ("calls=" + $script:calls)
Ok 'B the mismatch is named' ((@($script:warns) -join ' ') -like '*RunLevel=Limited*') ("warns=" + (@($script:warns) -join '|'))

# ---- C: still Limited after re-register -> fail, loudly -------------------
Reset-Log
$script:calls = 0
$r = Assert-UpdateTaskElevation -RunLevelProbe { param($n) 'Limited' } -Reregister { $script:calls++ }
Ok 'C a task that stays Limited fails' ($r -eq $false) ("r=" + $r)
Ok 'C it re-registered once before giving up' ($script:calls -eq 1) ("calls=" + $script:calls)
Ok 'C it says the box will not auto-update' ((@($script:warns) -join ' ') -like '*will not auto-update*') ("warns=" + (@($script:warns) -join '|'))

# ---- D: cannot read the answer -> never a silent pass ---------------------
Reset-Log
$script:calls = 0
$r = Assert-UpdateTaskElevation -RunLevelProbe { param($n) '' } -Reregister { $script:calls++ }
Ok 'D an unreadable RunLevel fails' ($r -eq $false) ("r=" + $r)
Ok 'D it does not re-register on an unreadable answer' ($script:calls -eq 0) ("calls=" + $script:calls)
Ok 'D it says what could not be verified' ((@($script:warns) -join ' ') -like '*could not read*') ("warns=" + (@($script:warns) -join '|'))

# ---- E/F: the shipped config agrees --------------------------------------
Ok 'E the update task XML carries HighestAvailable' ($raw.Contains('<RunLevel>HighestAvailable</RunLevel>')) 'XML changed'
Ok 'E the XML comment names the Access-is-denied failure' ($raw.Contains('could not be terminated. Reason: Access is denied')) 'rationale missing'
Ok 'F node registration asks for /RL HIGHEST' ($raw.Contains("@('/RL', 'HIGHEST')")) 'node RunLevel changed'

# ---- G: both installer paths verify --------------------------------------
$v1 = $raw.IndexOf("`$ok = Register-UpdateTask`r`n", [StringComparison]::Ordinal)
$installPath = $raw.IndexOf('if ($UpdateTaskOnly) {')
$deployVerify = $raw.IndexOf('[void](Assert-UpdateTaskElevation)', $installPath)
$freshVerify = $raw.LastIndexOf('[void](Assert-UpdateTaskElevation)')
Ok 'G the deploy-only path verifies the task level' ($deployVerify -gt $installPath) 'deploy path missing verification'
Ok 'G the fresh-install path verifies the task level' ($freshVerify -gt $deployVerify) 'install path missing verification'

# ---- H: the rendered task XML is well-formed XML --------------------------
# Box 1, 2026-11-22: a "--" inside the XML comment made schtasks /Create /XML
# answer rc=1 on every box, so GPN-Update was never re-registered at Highest and
# the box fell back to the Startup loop. A string check cannot see that; parsing
# the rendered document can.
$xmlStart = $raw.IndexOf("`$UpdateTaskXml = @'")
$xmlEnd = $raw.IndexOf("'@", $xmlStart)
$xmlRender = ''
if ($xmlStart -ge 0 -and $xmlEnd -gt $xmlStart) {
  $xmlRender = $raw.Substring($xmlStart + "`$UpdateTaskXml = @'".Length, $xmlEnd - $xmlStart - "`$UpdateTaskXml = @'".Length)
  $xmlRender = $xmlRender.TrimStart().Replace('__HIDDEN__', 'C:\gpn\hidden-update.vbs').Replace('__USER__', 'BOX\user')
}
$parseErr = ''
try {
  $doc = New-Object System.Xml.XmlDocument
  $doc.LoadXml($xmlRender)
} catch { $parseErr = $_.Exception.Message }
Ok 'H the rendered update-task XML is well-formed' ($parseErr -eq '') ("parse error: " + $parseErr)
$lvl = ''
if ($parseErr -eq '') {
  $lvl = [string]$doc.SelectSingleNode("/*[local-name()='Task']/*[local-name()='Principals']/*[local-name()='Principal']/*[local-name()='RunLevel']").InnerText
}
Ok 'H the parsed principal asks for HighestAvailable' ($lvl -eq 'HighestAvailable') ("RunLevel='" + $lvl + "'")
Ok 'H the installer validates the XML before registering' ($raw.Contains('$doc.LoadXml($xmlText)')) 'parse guard missing'
# Row 421: GPN-Update ran powershell.exe directly, so every hourly check flashed a
# console window. The task must run the hidden wscript launcher instead.
$cmd = ''
if ($parseErr -eq '') {
  $cmd = [string]$doc.SelectSingleNode("/*[local-name()='Task']/*[local-name()='Actions']/*[local-name()='Exec']/*[local-name()='Command']").InnerText
}
Ok 'H the update task action is wscript.exe (hidden, row 421)' ($cmd -eq 'wscript.exe') ("Command='" + $cmd + "'")
Ok 'H the installer writes hidden-update.vbs' ($raw.Contains("`$HiddenUpdate = Join-Path `$InstallDir 'hidden-update.vbs'")) 'hidden-update path missing'
Ok 'H the hidden launcher runs the wrapper at window style 0' ($raw.Contains('rc = sh.Run("powershell.exe -NoProfile -ExecutionPolicy Bypass -File " & q & script & q, 0, True)')) 'hidden-update.vbs template missing'

# ---- I: registering the task removes the unelevated fallback (row 406) -----
# Box 1, 2026-12-11: an old install left update-loop.ps1 + 'GPN Update.lnk' in the
# Startup folder. They ran the wrapper hourly at MEDIUM integrity, so every cycle
# logged seven 'taskkill ... Access is denied' lines, 'REFUSING to apply' and
# 'FAILED: stop the node for the update' (11:48-11:52), while the elevated task
# applied the same 0.3.104 at 12:03-12:15 with CONFIRMED. Two updaters, one of
# which could never work.
Ok 'I registering the task removes the fallback' ($raw.Contains('  Remove-UpdateFallback')) 'Register-UpdateTask does not call Remove-UpdateFallback'
Ok 'I the fallback remover deletes the Startup shortcut' ($raw.Contains("'GPN Update.lnk'")) 'shortcut name missing'
Ok 'I the fallback remover targets the running loop by command line' ($raw.Contains("CommandLine -like '*update-loop.ps1*'")) 'loop process match missing'

# ---- J: an unelevated run hands off instead of failing a stop it loses ----
# The check must be the TOKEN's real elevation: HighestAvailable degrades to a
# limited token when UAC consent cannot be granted, so the task's RunLevel alone
# does not prove the run can kill an elevated tree (11:48 vs 12:03, same PIDs).
$handoffAt = $raw.IndexOf('function Test-IsElevated')
$lockAt = $raw.IndexOf('One updater at a time: two instances')
Ok 'J the handoff exists' ($handoffAt -gt 0) 'Test-IsElevated missing'
Ok 'J it runs before the updater lock' ($handoffAt -gt 0 -and $lockAt -gt $handoffAt) ("handoff=$handoffAt lock=$lockAt")
Ok 'J it asks the token, not the task XML' ($raw.Contains('IsInRole(') -and $raw.Contains('[System.Security.Principal.WindowsBuiltInRole]::Administrator')) 'elevation probe missing'
Ok 'J it only hands off when the task is elevated' ($raw.Contains("if (`$taskLevel -ieq 'Highest')")) 'RunLevel guard missing'
Ok 'J a hand-off is exit 0, not a failure' ($raw.Contains('handed the cycle to the elevated ')) 'handoff log line missing'
$handoffBody = if ($handoffAt -gt 0) { $raw.Substring($handoffAt, $lockAt - $handoffAt) } else { '' }
Ok 'J a handed-off run cannot hand off again' ($handoffBody.Contains('$recent') -and $handoffBody.Contains('90')) 'loop guard missing'
Ok 'J the second run says why it did nothing' ($handoffBody.Contains('without elevation')) 'no explanation for the degraded run'


# ---- the extracted code stays pure ASCII (Windows PowerShell 5.1) ---------
$nonAscii = 0
$fnStart = $raw.IndexOf('function Assert-UpdateTaskElevation')
$fnEnd = $raw.IndexOf('# -- Update fallback', $fnStart)
$body = $raw.Substring($fnStart, $fnEnd - $fnStart)
foreach ($ch in $body.ToCharArray()) { if ([int]$ch -gt 127) { $nonAscii++ } }
Ok 'ascii the elevation code is pure ASCII' ($nonAscii -eq 0) ("$nonAscii non-ASCII chars")

if ($script:fail -gt 0) {
  Write-Host ("FAILURES: " + $script:fail)
  exit 1
}
Write-Host 'RESULT: PASS (all checks)'
exit 0
