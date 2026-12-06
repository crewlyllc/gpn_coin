# box3-runner-setup.ps1 -- stand up (or remove) a SECOND Windows build runner on a runtime box,
# without ever letting a release build mutate that box.
#
# WHY THIS EXISTS (2026-12-06): box 1 (DESKTOP-USBUADL) has been off the network since 18:21 PT
# 2026-12-05 (Tailscale RxBytes=0 -- the machine is power/network dead, no software path from
# the loop). That is the only thing blocking release 0.3.97's Windows artifact. `release-windows.yml`
# now carries `if: runner.name == 'DESKTOP-USBUADL'` on its five machine-mutating steps (commit
# 92e639f1), so a build on another Windows host publishes the signed zip and leaves that host's
# `C:\gpn\bin`, tasks and node untouched. What was missing was the ~15 minutes of setup.
#
# WHAT THIS SCRIPT DOES (idempotent, -Check reports without changing anything):
#   choco, PowerShell 7 (C:\Program Files\PowerShell\7 -- the workflow hardcodes that path),
#   rustup 1.98.1 + cargo at C:\Rust on the MACHINE PATH (the runner service is not the login
#   user, so a per-user install would be invisible to it), and an actions-runner service.
#
# WHAT IT DOES NOT DO: nothing is started automatically. The runner service is installed as
# MANUAL on purpose: a live `[self-hosted, Windows]` runner on a runtime box would also pick up
# CI Windows jobs (ci.yml) and slow the node/providers. Start it only for the release dispatch,
# stop it the moment the job finishes (commands printed at the end).
#
# USAGE (from the loop host, over the tailnet SOCKS proxy):
#   $tok = (GitHub API: POST /repos/jeremyzguo/gpn_coin/actions/runners/registration-token).token
#   scripts/box3.sh "powershell -ExecutionPolicy Bypass -File C:\gpn-build\box3-runner-setup.ps1 -RunnerToken $tok"
#   scripts/box3.sh "Get-Service gpnbuild-runner | Start-Service"          # only while dispatching
#   scripts/box3.sh "Stop-Service gpnbuild-runner; Get-Service gpnbuild-runner"
#
# ASCII ONLY. Windows PowerShell 5.1 decodes scripts as ANSI; a single non-ASCII byte mangles
# and the script dies with a parse error (see the encoding guard in release-windows.yml).

param(
    [string]$RunnerToken = '',
    [string]$Repo        = 'jeremyzguo/gpn_coin',
    [string]$RunnerRoot  = 'C:\actions-runner',
    [string]$RunnerName  = 'DESKTOP-DPJR60M-build',
    [string]$ServiceName = 'gpnbuild-runner',
    [string[]]$Labels    = @('self-hosted','Windows','GPNBUILD'),
    [string]$ExpectedHost = 'DESKTOP-DPJR60M',
    [switch]$Check,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$ProgressPreference    = 'SilentlyContinue'

function Say([string]$m) { Write-Host ("[box3-runner] " + $m) }

function RunNative {
    param([scriptblock]$Command)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = & $Command 2>&1 | ForEach-Object { [string]$_ } }
    finally { $ErrorActionPreference = $prev }
    return ,$out
}

# ---------------------------------------------------------------- guard: right machine
$hostName = [System.Net.Dns]::GetHostName()
if ($ExpectedHost -and ($hostName -ne $ExpectedHost)) {
    throw ("refusing to run on '" + $hostName + "' -- this script provisions the BUILD runner for '" +
           $ExpectedHost + "'. Use -ExpectedHost to override deliberately.")
}
Say ("host " + $hostName + " -- continuing")

# ---------------------------------------------------------------- state probe
function Have([string]$exe) {
    $c = Get-Command $exe -ErrorAction SilentlyContinue
    if ($c) { return $c.Source } else { return '' }
}

$pwshPath  = 'C:\Program Files\PowerShell\7\pwsh.exe'
$state = [ordered]@{
    Admin      = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    Choco      = (Have 'choco')
    Pwsh7      = (Test-Path $pwshPath)
    Rustup     = (Have 'rustup')
    Cargo      = (Have 'cargo')
    Git        = (Have 'git')
    RunnerDir  = (Test-Path (Join-Path $RunnerRoot 'config.cmd'))
    Service    = ''
    MSVCLinker = ''
    FreeGB     = [math]::Round((Get-PSDrive C).Free / 1GB, 1)
}
$svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($svc) { $state.Service = $svc.Name + '=' + $svc.Status + '/StartType=' + $svc.StartType }

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (Test-Path $vswhere) {
    $vc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($vc) { $state.MSVCLinker = $vc.Trim() }
}

Say '--- current state ---'
foreach ($k in $state.Keys) {
    $v = $state[$k]
    if ($v -is [bool]) { $v = if ($v) { 'yes' } else { 'NO' } }
    if ($v -eq '') { $v = 'NO' }
    Write-Host ("  {0,-11} {1}" -f $k, $v)
}
Say ("free disk C: " + $state.FreeGB + " GB")

if (-not $state.MSVCLinker) {
    Say 'WARNING: no MSVC x64 toolchain found (vswhere -requires VC.Tools.x86.x64). The build needs link.exe;'
    Say '         install the "Desktop development with C++" workload in VS Installer before dispatching.'
}

if ($Uninstall) {
    if (-not $state.Admin) { throw 'uninstall needs an elevated shell' }
    Say 'uninstalling the runner'
    if ($svc) {
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    }
    $svcExe = Join-Path $RunnerRoot 'bin\RunnerService.exe'
    if (Test-Path $svcExe) {
        (RunNative { & $svcExe remove }) | ForEach-Object { Say ("  " + $_) }
    }
    if ($RunnerToken -and (Test-Path (Join-Path $RunnerRoot 'config.cmd'))) {
        Push-Location $RunnerRoot
        try { (RunNative { & .\config.cmd remove --unattended --token $RunnerToken }) | ForEach-Object { Say ("  " + $_) } }
        finally { Pop-Location }
    }
    Say ('runner removed; directory kept at ' + $RunnerRoot + ' (delete it by hand if you want the space back)')
    exit 0
}

if ($Check) {
    Say 'CHECK ONLY -- nothing changed. Re-run without -Check (and with -RunnerToken) to provision.'
    if (-not $RunnerToken) { Say 'note: a registration token is required for provisioning (expires after 1 hour).' }
    if (-not $state.Admin) { Say 'note: provisioning needs an elevated shell.' }
    exit 0
}

if (-not $state.Admin) { throw 'provisioning needs an elevated shell (Run as Administrator)' }

# ---------------------------------------------------------------- 1. chocolatey
if (-not $state.Choco) {
    Say 'installing chocolatey'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $installer = (New-Object Net.WebClient).DownloadString('https://community.chocolatey.org/install.ps1')
    Invoke-Expression $installer
    $env:Path = $env:Path + ';' + (Join-Path $env:ProgramData 'chocolatey\bin')
} else {
    Say 'chocolatey already present'
}

# ---------------------------------------------------------------- 2. PowerShell 7
if (-not (Test-Path $pwshPath)) {
    Say 'installing PowerShell 7 (powershell-core)'
    & choco install -y powershell-core --no-progress | ForEach-Object { Write-Host ("  " + $_) }
    if (-not (Test-Path $pwshPath)) { throw ('powershell-core installed but ' + $pwshPath + ' is missing') }
} else {
    Say ('PowerShell 7 present: ' + $pwshPath)
}

# ---------------------------------------------------------------- 3. rustup + cargo, machine-wide
$rustHome = 'C:\Rust'
if (-not (Test-Path (Join-Path $rustHome 'bin\rustup.exe'))) {
    Say 'installing rustup (machine-wide at C:\Rust so the service account can see it)'
    New-Item -ItemType Directory -Force -Path $rustHome | Out-Null
    $rustupInit = Join-Path $env:TEMP 'rustup-init.exe'
    Invoke-WebRequest -UseBasicParsing -Uri 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe' -OutFile $rustupInit
    $env:RUSTUP_HOME = $rustHome
    $env:CARGO_HOME  = $rustHome
    & $rustupInit -y --profile minimal --default-toolchain 1.98.1 --no-modify-path | ForEach-Object { Write-Host ("  " + $_) }
    if (-not (Test-Path (Join-Path $rustHome 'bin\cargo.exe'))) { throw 'rustup-init completed but C:\Rust\bin\cargo.exe is missing' }
} else {
    Say 'rustup already present in C:\Rust'
}

# machine PATH so a service-account runner resolves cargo/rustup/pwsh
$machinePath = [Environment]::GetEnvironmentVariable('Path','Machine')
$want = @((Join-Path $rustHome 'bin'), 'C:\Program Files\PowerShell\7')
$changed = $false
foreach ($p in $want) {
    $parts = $machinePath -split ';'
    if (-not ($parts | Where-Object { $_.TrimEnd('\') -ieq $p.TrimEnd('\') })) {
        $machinePath = $machinePath.TrimEnd(';') + ';' + $p
        $changed = $true
        Say ('adding to machine PATH: ' + $p)
    }
}
if ($changed) { [Environment]::SetEnvironmentVariable('Path', $machinePath, 'Machine') }
$env:Path = $machinePath

$rustVer = RunNative { & (Join-Path $rustHome 'bin\rustup.exe') --version }
Say ('rustup: ' + ($rustVer -join ' '))
$cargoVer = RunNative { & (Join-Path $rustHome 'bin\cargo.exe') --version }
Say ('cargo: ' + ($cargoVer -join ' '))

# ---------------------------------------------------------------- 4. actions-runner
if (-not (Test-Path (Join-Path $RunnerRoot 'config.cmd'))) {
    Say ('installing actions-runner into ' + $RunnerRoot)
    if (-not $RunnerToken) { throw 'RunnerToken is required to configure the runner (POST /repos/<repo>/actions/runners/registration-token)' }
    $rel = Invoke-RestMethod -UseBasicParsing -Headers @{ 'User-Agent' = 'gpn-release-loop' } -Uri 'https://api.github.com/repos/actions/runner/releases/latest'
    $asset = $rel.assets | Where-Object { $_.name -like 'actions-runner-win-x64-*.zip' } | Select-Object -First 1
    if (-not $asset) { throw 'no actions-runner-win-x64-*.zip asset on the latest runner release' }
    Say ('runner package: ' + $asset.name + ' (' + [math]::Round($asset.size / 1MB, 1) + ' MB)')
    $zip = Join-Path $env:TEMP $asset.name
    Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $zip
    New-Item -ItemType Directory -Force -Path $RunnerRoot | Out-Null
    Expand-Archive -Path $zip -DestinationPath $RunnerRoot -Force

    Push-Location $RunnerRoot
    try {
        Say 'configuring the runner (unattended)'
        $labelArg = ($Labels -join ',')
        $cfgOut = RunNative { & .\config.cmd --unattended --replace --url ("https://github.com/" + $Repo) --token $RunnerToken --name $RunnerName --labels $labelArg --work (Join-Path $RunnerRoot '_work') }
        $cfgRc = $LASTEXITCODE
        $cfgOut | ForEach-Object { Say ("  " + $_) }
        if ($cfgRc -ne 0) { throw ('config.cmd failed with exit ' + $cfgRc) }

        Say ('installing the service as MANUAL (' + $ServiceName + ') -- it must NOT run idle on a live node')
        (RunNative { & .\svc.cmd install }) | ForEach-Object { Say ("  " + $_) }
        # svc.cmd names the service after the runner; alias it to the predictable name we manage.
        $real = (Get-Service | Where-Object { $_.Name -like 'actions.runner.*' } | Select-Object -First 1)
        if ($real -and $real.Name -ne $ServiceName) {
            Say ('service is named ' + $real.Name + '; creating alias ' + $ServiceName + ' is not possible -- manage it by that name')
        }
        if ($real) {
            Set-Service -Name $real.Name -StartupType Manual
            Say ('service ' + $real.Name + ' => Manual. Start it only for a release dispatch: Start-Service ' + $real.Name)
        }
    }
    finally { Pop-Location }
} else {
    Say ('actions-runner already configured at ' + $RunnerRoot)
    if ($RunnerToken) {
        Say 'a token was supplied but the runner already exists; re-run with -Uninstall first to re-register'
    }
}

# ---------------------------------------------------------------- 5. summary
$svc2 = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if (-not $svc2) { $svc2 = Get-Service | Where-Object { $_.Name -like 'actions.runner.*' } | Select-Object -First 1 }
Say '--- done ---'
if ($svc2) {
    Say ('service: ' + $svc2.Name + ' status=' + $svc2.Status + ' start=' + $svc2.StartType)
    Say ('start for a dispatch:  Start-Service ' + $svc2.Name)
    Say ('stop after the job:     Stop-Service ' + $svc2.Name)
} else {
    Say 'WARNING: no runner service found -- check config.cmd output above'
}
Say 'verify from the loop host: GET /repos/jeremyzguo/gpn_coin/actions/runners should list this runner (status offline until the service starts)'
exit 0
