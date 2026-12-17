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

  FIXED 2026-12-17 (0.3.110): the repo split into two cargo workspaces (gpn-node/ and gpn-agent/)
  and the release build of gpn-node carries `--features pq-accounts` (row 428). The old script
  required Cargo.toml at the repo root and built gpn-node without the feature - so it could not
  run at all, and if it had it would not have proved the release workflow's build. It now mirrors
  release-windows.yml step for step:
    - gpn-node:  cargo build --release -p gpn-node --features pq-accounts
    - gpn-agent: cargo build --release --bins
    - both persistent target dirs (C:\ci-cache\gpn-{node,agent}-target) so the warm cache is
      shared with the runner (row 436)
    - tests, fmt --check and clippy -D warnings with CI's CLIPPY_ALLOWS on both workspaces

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
  [switch]$SkipClippy,
  [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$fail = 0

# CI's documented allow-list, copied from .github/workflows/ci.yml (keep in sync).
$ClippyAllows = @(
  '-A', 'deprecated', '-A', 'unexpected_cfgs', '-A', 'duplicate_macro_attributes',
  '-A', 'unused', '-A', 'dead_code', '-A', 'unused_parens',
  '-A', 'clippy::let_unit_value', '-A', 'clippy::result_large_err',
  '-A', 'clippy::too_many_arguments', '-A', 'clippy::type_complexity',
  '-A', 'clippy::needless_range_loop', '-A', 'clippy::needless_borrow',
  '-A', 'clippy::unnecessary_cast', '-A', 'clippy::useless_conversion',
  '-A', 'clippy::unnecessary_mut_passed', '-A', 'clippy::clone_on_copy',
  '-A', 'clippy::derivable_impls', '-A', 'clippy::new_without_default',
  '-A', 'clippy::manual_div_ceil', '-A', 'clippy::manual_is_multiple_of',
  '-A', 'clippy::manual_checked_ops', '-A', 'clippy::assign_op_pattern',
  '-A', 'clippy::single_element_loop', '-A', 'clippy::missing_const_for_thread_local',
  '-A', 'clippy::wrong_self_convention', '-A', 'clippy::collapsible_match',
  '-A', 'clippy::manual_clamp', '-A', 'clippy::empty_line_after_doc_comments'
)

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

$nodeDir = Join-Path $RepoDir 'gpn-node'
$agentDir = Join-Path $RepoDir 'gpn-agent'
if (-not (Test-Path (Join-Path $nodeDir 'Cargo.toml')) -or -not (Test-Path (Join-Path $agentDir 'Cargo.toml'))) {
  Write-Host "environment: $RepoDir does not hold the gpn-node/ + gpn-agent/ workspaces" -ForegroundColor Red
  exit 2
}
foreach ($t in @('cargo', 'rustc', 'git')) {
  if (-not (Get-Command $t -ErrorAction SilentlyContinue)) {
    Write-Host "environment: $t is not on PATH" -ForegroundColor Red
    exit 2
  }
}

Push-Location $RepoDir

# Same persistent target dirs as release-windows.yml, so the prebuild warms the runner's cache.
$env:CARGO_TARGET_DIR = $null
$nodeTarget = 'C:\ci-cache\gpn-node-target'
$agentTarget = 'C:\ci-cache\gpn-agent-target'

Step 'git state is clean and fetched' {
  # Test runs leave scratch under gpn-agent/.gpn (channel-jobs.json); it is not
  # repo state and must not block the fetch/ff to origin/main.
  if (Test-Path (Join-Path $agentDir '.gpn')) { git clean -fdq -- 'gpn-agent/.gpn' }
  git fetch --quiet origin main
  $dirty = git status --porcelain --untracked-files=no
  if ($dirty) { throw "working tree is dirty: $($dirty -join '; ')" }
  $head = (git rev-parse HEAD)
  $main = (git rev-parse origin/main)
  if ($head -ne $main) {
    Write-Host "  HEAD $head is behind origin/main $main - fast-forwarding (clean tree)"
    git merge --ff-only --quiet origin/main
    if ($LASTEXITCODE -ne 0) { throw "cannot fast-forward to origin/main" }
    $head = (git rev-parse HEAD)
  }
  $script:GpnSha = $head
  $env:GPN_GIT_SHA = $head
  Write-Host "  HEAD $($head.Substring(0,8))"
}

# A broken git state means every build below would test stale code - stop now,
# do not spend an hour compiling a tree that is not the one about to ship.
if ($fail -ne 0) {
  Write-Host "\nRESULT: FAILED at git state - do not build or dispatch on a stale tree." -ForegroundColor Red
  exit 1
}

Step 'rust toolchain' {
  rustc --version
  cargo --version
}

Step 'build gpn-node (release, pq-accounts)' {
  $env:CARGO_TARGET_DIR = $nodeTarget
  Push-Location $nodeDir
  try { cargo build --release -p gpn-node --features pq-accounts } finally { Pop-Location }
}

Step 'build gpn-agent (release, bins)' {
  $env:CARGO_TARGET_DIR = $agentTarget
  Push-Location $agentDir
  try { cargo build --release --bins } finally { Pop-Location }
}

if (-not $SkipTests) {
  Step 'unit tests gpn-node (release, workspace)' {
    $env:CARGO_TARGET_DIR = $nodeTarget
    Push-Location $nodeDir
    try { cargo test --release --workspace } finally { Pop-Location }
  }

  Step 'unit tests gpn-agent (release, --test-threads=1)' {
    $env:CARGO_TARGET_DIR = $agentTarget
    Push-Location $agentDir
    try { cargo test --release -- --test-threads=1 } finally { Pop-Location }
  }
}

if (-not $SkipClippy) {
  Step 'rustfmt (check, both workspaces)' {
    Push-Location $nodeDir
    try { cargo fmt --all -- --check } finally { Pop-Location }
    Push-Location $agentDir
    try { cargo fmt --all -- --check } finally { Pop-Location }
  }

  Step 'clippy -D warnings gpn-node (release, workspace, all-targets)' {
    $env:CARGO_TARGET_DIR = $nodeTarget
    Push-Location $nodeDir
    try {
      & cargo clippy --release --workspace --all-targets -- @ClippyAllows -D warnings
    } finally { Pop-Location }
  }

  Step 'clippy -D warnings gpn-agent (release, all-targets)' {
    $env:CARGO_TARGET_DIR = $agentTarget
    Push-Location $agentDir
    try {
      & cargo clippy --release --all-targets -- @ClippyAllows -D warnings
    } finally { Pop-Location }
  }
}

Pop-Location

if ($fail -ne 0) {
  Write-Host "`nRESULT: FAILED - do not dispatch. Fix locally, then run this again." -ForegroundColor Red
  exit 1
}
Write-Host "`nRESULT: GREEN - the runner should succeed; one dispatch is justified." -ForegroundColor Green
exit 0
