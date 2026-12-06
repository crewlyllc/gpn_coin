# Non-interactive consent gate for the Defender exclusions (row 377, 2026-12-05).
#
# Measured defect: install.ps1 launched from Task Scheduler by the stranger gate
# printed the "Add these Windows Defender exclusions?" paragraph and then blocked
# for ever at Read-Host -- install-log frozen 19+ minutes, powershell.exe alive,
# no console anyone could answer in. [Environment]::UserInteractive is true for a
# detached process, so the installer believed it had a human.
#
# This test extracts Get-DefenderConsent from install.ps1 verbatim, runs it in a
# child pwsh whose stdin is redirected (no console), and asserts:
#   - it answers 'no' (never 'yes', never a hang),
#   - it does so in a few seconds,
#   - the explicit flag and the env var still override it.
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$installer = Join-Path $root 'install.ps1'
$text = Get-Content -LiteralPath $installer -Raw

# --- extract `function Get-DefenderConsent { ... }` by brace matching ----------
$start = $text.IndexOf('function Get-DefenderConsent {')
if ($start -lt 0) { throw "could not find function Get-DefenderConsent in $installer" }
$open = $text.IndexOf('{', $start)
$depth = 0
$end = -1
for ($j = $open; $j -lt $text.Length; $j++) {
  $c = $text[$j]
  if ($c -eq '{') { $depth++ }
  elseif ($c -eq '}') { $depth--; if ($depth -eq 0) { $end = $j; break } }
}
if ($end -lt 0) { throw 'unbalanced braces in Get-DefenderConsent' }
$fn = $text.Substring($start, $end - $start + 1)
if ($fn -notmatch 'IsInputRedirected') {
  Write-Host 'FAIL Get-DefenderConsent does not consult [Console]::IsInputRedirected'
  exit 1
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('gpn-consent-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$empty = Join-Path $tmp 'empty.txt'
Set-Content -LiteralPath $empty -Value ''

$script:fail = 0
function Check($cond, $what) {
  if ($cond) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:fail++ }
}

function Invoke-ConsentProbe {
  param([string]$Flag, [string]$EnvValue, [bool]$WhatIf)
  $child = Join-Path $tmp ('probe-' + [guid]::NewGuid().ToString('N') + '.ps1')
  $setup = @(
    '$ErrorActionPreference = ''Stop''',
    ('$WhatIf = $' + ($(if ($WhatIf) { 'true' } else { 'false' }))),
    ('$script:DefenderConsent = ''' + $Flag + ''''),
    ('if (''' + $EnvValue + ''' -eq ''<unset>'') { Remove-Item Env:GPN_DEFENDER_EXCLUSION -ErrorAction SilentlyContinue } else { $env:GPN_DEFENDER_EXCLUSION = ''' + $EnvValue + ''' }'),
    'Remove-Item Env:CI -ErrorAction SilentlyContinue',
    '# install.ps1''s main body maps the env var into the default; mirror that here.',
    'if ($script:DefenderConsent -eq '''') {',
    '  $script:DefenderConsent = ''ask''',
    '  if ($env:GPN_DEFENDER_EXCLUSION -eq ''1'') { $script:DefenderConsent = ''yes'' }',
    '  elseif ($env:GPN_DEFENDER_EXCLUSION -eq ''0'') { $script:DefenderConsent = ''no'' }',
    '}',
    $fn,
    'Write-Output (''consent='' + (Get-DefenderConsent))'
  ) -join "`r`n"
  Set-Content -LiteralPath $child -Value $setup -Encoding utf8

  $out = Join-Path $tmp 'out.txt'
  $err = Join-Path $tmp 'err.txt'
  $pwshExe = Join-Path $PSHOME 'pwsh'
  if (-not (Test-Path $pwshExe)) { $pwshExe = 'pwsh' }
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  $spArgs = @{
    FilePath = $pwshExe
    ArgumentList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $child)
    RedirectStandardInput = $empty
    RedirectStandardOutput = $out
    RedirectStandardError = $err
    PassThru = $true
  }
  if ($env:OS -eq 'Windows_NT') { $spArgs['WindowStyle'] = 'Hidden' }
  $p = Start-Process @spArgs
  $exited = $p.WaitForExit(20000)
  $sw.Stop()
  if (-not $exited) { try { $p.Kill() } catch { }; return @{ Text = 'HUNG'; Ms = $sw.ElapsedMilliseconds } }
  $txt = ''
  if (Test-Path $out) { $txt = (Get-Content -LiteralPath $out -Raw) }
  return @{ Text = $txt.Trim(); Ms = $sw.ElapsedMilliseconds }
}

# 1. the defect: "ask" + no console + no env => 'no', quickly, no hang
$r = Invoke-ConsentProbe -Flag 'ask' -EnvValue '<unset>' -WhatIf $false
Check ($r.Text -ne 'HUNG') ('detached install answers instead of blocking (took {0} ms)' -f $r.Ms)
Check ($r.Text -eq 'consent=no') ('detached install answers no (got "{0}")' -f $r.Text)
Check ($r.Ms -lt 15000) 'the answer came without waiting for a human'

# 2. env var still wins in both directions
$r = Invoke-ConsentProbe -Flag '' -EnvValue '1' -WhatIf $false
Check ($r.Text -eq 'consent=yes') ('GPN_DEFENDER_EXCLUSION=1 still consents (got "{0}")' -f $r.Text)
$r = Invoke-ConsentProbe -Flag 'yes' -EnvValue '0' -WhatIf $false
Check ($r.Text -eq 'consent=yes') ('the explicit --defender-exclusions flag wins over the env (got "{0}")' -f $r.Text)

# 3. -WhatIf never prompts and never consents
$r = Invoke-ConsentProbe -Flag 'ask' -EnvValue '<unset>' -WhatIf $true
Check ($r.Text -eq 'consent=no') ('-WhatIf answers no (got "{0}")' -f $r.Text)

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
if ($script:fail -gt 0) { Write-Host "FAILED ($script:fail)"; exit 1 }
Write-Host 'all defender-consent checks passed'
exit 0
