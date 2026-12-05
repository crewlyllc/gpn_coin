<#
.SYNOPSIS
  prebuild-windows.ps1 - the local gate that must pass BEFORE any release dispatch.

WHY THIS EXISTS
  The owner rule (docs/UPDATE-CHECKLIST.md section 5, 2026-11-19) is:

      "the final build of every version for Windows is done through the runner (so it carries an
       attestation); everything else Windows is done over SSH on box 1. No per-attempt dispatches,
       no install tests through CI, no queue in the loop."

  On 2026-12-04 that rule was broken: 0.3.95 was dispatched four times (one cancelled), and a
  long-path failure plus a failing test were both found by the runner - hours of queue for things a
  warm local build finds in minutes. This script is that warm local build.

  It does NOT produce a publishable artifact. It answers one question: "would the runner fail?"

USAGE (from this host)
  scripts/box1.sh "powershell -ExecutionPolicy Bypass -File C:\gpn-ci\prebuild-windows.ps1"
  or copy this file to box 1 and run it there.

EXIT CODES
  0  green - safe to dispatch
  1  build/test/clippy failure - do NOT dispatch
  2  environment problem (toolchain, path, repo state) - fix that first
#>
[CmdletBinding()]
param(
  [string]$RepoDir = 'C:\gpn-ci\gpn_coin',
  [switch]$SkipClippy
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$fail = 0

function Step([string]$Name, [scriptblock]$Body) {
  Write-Host "`n=== $Name ===" -ForegroundColor Cyan
  $sw = [Diagnostics.Stopwatch]::StartNew()
  try {
    & $Body
    if ($LASTEXITCODE -ne 0 -and $null -ne $LASTEXITCODE) { throw "exit code $LASTEXITCODE" }
    Write-Host ("PASS  {0}  ({1:n0}s)" -f $Name, $sw.Elapsed.TotalSeconds) -ForegroundColor Green
  } catch {
    Write-Host ("FAIL  {0}: {1}  ({2:n0}s)" -f $Name, $_.Exception.Message, $sw.Elapsed.TotalSeconds) -ForegroundColor Red
    $script:fail = 1
  }
}

if (-not (Test-Path (Join-Path $RepoDir 'Cargo.toml'))) {
  Write-Host "environment: $RepoDir is not a cargo workspace" -ForegroundColor Red
  exit 2
}
Push-Location $RepoDir

Step 'git state is clean and fetched' {
  git fetch --quiet origin main
  $dirty = git status --porcelain
  if ($dirty) { throw "working tree is dirty: $($dirty -join '; ')" }
  $head = (git rev-parse --short HEAD)
  Write-Host "  HEAD $head"
}

Step 'cargo fetch (deps resolved)' {
  cargo fetch --quiet
}

Step 'build gpn-node (release)' {
  cargo build --release --quiet --bin gpn-node
}

Step 'build gpn-agent (release)' {
  cargo build --release --quiet --bin gpn-agent
}

Step 'unit tests (release, lib)' {
  cargo test --release --quiet --lib
}

if (-not $SkipClippy) {
  Step 'clippy -D warnings (CI flag set)' {
    cargo clippy --release --quiet --all-targets -- -D warnings
  }
}

Pop-Location

if ($fail -ne 0) {
  Write-Host "`nRESULT: FAILED - do not dispatch. Fix locally, then run this again." -ForegroundColor Red
  exit 1
}
Write-Host "`nRESULT: GREEN - the runner should succeed; one dispatch is justified." -ForegroundColor Green
exit 0
