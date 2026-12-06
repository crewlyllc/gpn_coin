# prepare-polkadot-sdk-checkout.ps1
#
# WHY THIS EXISTS: cargo's git backend (libgit2) cannot create the very deep
# paths inside the polkadot-sdk tree on Windows. A fresh Windows build on box 1
# died with:
#   error: failed to get `frame-benchmarking` as a dependency of package
#          `pallet-gpu-pow v0.3.89`
#   caused by: cannot checkout to invalid path
#     'polkadot/node/test-sim/src/aux/availability_store.rs'; class=Checkout (20)
# (CI run 46749934101, job 143009900674, 2026-12-01T21:32:54Z).
#
# The git CLI DOES honour core.longpaths, so we check the tree out with git and
# then write the `.cargo-ok` marker: cargo treats that checkout as complete and
# never runs its own (failing) checkout. This is the same trick the Windows
# release build has used since the first polkadot-sdk git dependency.
#
# Usage: pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/prepare-polkadot-sdk-checkout.ps1
#          [-RepoDir gpn-node] [-Rev <full 40-char sha>]

param(
  [string]$RepoDir = 'gpn-node',
  [string]$Rev = 'da5c966029ce352120d5928d789ee3df0f97db46'
)

$ErrorActionPreference = 'Stop'

if ($Rev -notmatch '^[0-9a-f]{40}$') {
  throw "prepare-polkadot-sdk-checkout: -Rev must be a full 40-char lowercase sha, got '$Rev'"
}
if (-not (Test-Path $RepoDir)) { throw "prepare-polkadot-sdk-checkout: repo dir not found: $RepoDir" }

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$short = $Rev.Substring(0, 7)

# 1. Fetch, so the bare git db exists and is up to date.
#    On a COLD cache this fetch is EXPECTED to fail: cargo creates the bare db,
#    then its own libgit2 checkout dies on 'polkadot/node/test-sim/src/aux/...'
#    (run 47654398657, job 146097399628, 2026-12-06T13:38:08Z:
#    "cannot checkout to invalid path
#     'polkadot/node/test-sim/src/aux/availability_store.rs'; class=Checkout (20)").
#    Treating that as fatal made this script unusable exactly where it is needed
#    -- a fresh Windows machine. We recover below: check the tree out with the
#    git CLI, write `.cargo-ok`, then re-run the fetch to prove cargo accepts it.
Push-Location $RepoDir
try {
  cargo fetch
  $rc = $LASTEXITCODE
} finally {
  Pop-Location
}
if ($rc -ne 0) {
  Write-Host "cargo fetch rc=$rc - expected on a cold cache (Windows cannot create 'aux'); pre-checking out with the git CLI"
}

# 2. Find the polkadot-sdk bare db cargo just used.
$dbRoot = Join-Path $cargoHome 'git\db'
if (-not (Test-Path $dbRoot)) { throw "prepare-polkadot-sdk-checkout: no cargo git db at $dbRoot" }
$db = Get-ChildItem $dbRoot -Directory | Where-Object { $_.Name -like 'polkadot-sdk-*' } | Select-Object -First 1
if (-not $db) { throw "prepare-polkadot-sdk-checkout: polkadot-sdk bare db not found under $dbRoot" }
$hash = $db.Name -replace '^polkadot-sdk-', ''
$dest = Join-Path $cargoHome "git\checkouts\polkadot-sdk-$hash\$short"

# 3. A cached db created by an elevated (admin) process is owned by
#    BUILTIN\Administrators, so git refuses it: 'detected dubious ownership'.
#    That killed run 46728860907 (job 142934354333) at this step with
#    'Could not read from remote repository'. Mark the cache paths safe, then
#    hand ownership back to the runner account so fetches can write.
foreach ($p in @($db.FullName, (Join-Path $cargoHome 'git\checkouts'))) {
  if (Test-Path $p) {
    git config --global --add safe.directory ($p -replace '\\', '/')
    $owner = (Get-Acl $p).Owner
    if ($owner -notlike "*$env:USERNAME") {
      Write-Host "taking ownership of $p (was $owner)"
      takeown /f $p /r /d Y | Out-Null
      icacls $p /grant "$($env:USERNAME):(OI)(CI)F" /T /C | Out-Null
    }
  }
}

# 4. Check out with the git CLI (long paths), then mark it done for cargo.
$reservedRe = '^(aux|con|prn|nul|com[1-9]|lpt[1-9])(\..*)?$'
if (Test-Path $dest) {
  try { Remove-Item -Recurse -Force $dest -ErrorAction Stop }
  catch {
    # A tree that already carries a reserved-name directory ('aux') cannot be
    # removed through a normal Win32 path; delete those directories through the
    # extended-length prefix first, then retry normally.
    Write-Host "normal removal failed ($($_.Exception.Message)); clearing reserved-name dirs under $dest via \\?\"
    Get-ChildItem -LiteralPath $dest -Recurse -Force -Directory -ErrorAction SilentlyContinue |
      Where-Object { $_.Name -match $reservedRe } |
      ForEach-Object {
        try { [System.IO.Directory]::Delete(('\\?\' + $_.FullName), $true) } catch { Write-Host "could not delete $($_.FullName): $($_.Exception.Message)" }
      }
    Remove-Item -Recurse -Force $dest -ErrorAction Stop
  }
}
New-Item -ItemType Directory -Force -Path (Split-Path $dest) | Out-Null
git clone --no-checkout -- "$($db.FullName)" "$dest"
if ($LASTEXITCODE -ne 0) { throw "prepare-polkadot-sdk-checkout: git clone failed (rc=$LASTEXITCODE)" }

# 4b. Windows refuses to CREATE a directory whose name is a DOS device name
#     ('aux'), and that refusal comes from the OS, not from git's NTFS
#     protection: run 47656315785 (job 146103453037, 2026-12-06T13:54:26Z) died
#     at 'git checkout' with
#       fatal: cannot create directory at 'polkadot/node/test-sim/src/aux':
#       Invalid argument
#     even with core.protectNTFS=false and core.longpaths=true. Creating the
#     directory through the extended-length prefix (\\?\) does NOT help - git
#     still stats/mkdirs it through the normal path and dies (measured on box 3
#     2026-12-06, 'pre-created 1 ... via \\?\' then the same fatal). What does
#     work, measured on box 3 against this exact sha: a no-cone sparse checkout
#     with the reserved directories excluded. git never touches them, the rest
#     of the tree checks out normally, `git diff --quiet HEAD` is 0 (sparse
#     entries are skipped), and `cargo fetch` in a dependent crate returns 0.
$tree = git -C "$dest" ls-tree -r --name-only $Rev
if ($LASTEXITCODE -ne 0) { throw "prepare-polkadot-sdk-checkout: git ls-tree failed (rc=$LASTEXITCODE)" }
$reservedDirs = New-Object System.Collections.Generic.List[string]
foreach ($rel in $tree) {
  $parts = $rel -split '/'
  for ($i = 0; $i -lt ($parts.Length - 1); $i++) {
    if ($parts[$i] -match $reservedRe) {
      $d = (($parts[0..$i]) -join '/') + '/'
      if (-not $reservedDirs.Contains($d)) { $reservedDirs.Add($d) }
    }
  }
}
if ($reservedDirs.Count -gt 0) {
  Write-Host "excluding $($reservedDirs.Count) reserved-name directory(ies) from the checkout: $($reservedDirs -join ', ')"
  git -C "$dest" sparse-checkout init --no-cone
  if ($LASTEXITCODE -ne 0) { throw "prepare-polkadot-sdk-checkout: git sparse-checkout init failed (rc=$LASTEXITCODE)" }
  $patterns = @('/*') + ($reservedDirs | ForEach-Object { '!/' + $_ })
  Set-Content -Path (Join-Path $dest '.git\info\sparse-checkout') -Value $patterns -Encoding ascii
}

git -C "$dest" -c core.protectNTFS=false -c core.longpaths=true -c core.autocrlf=false -c core.eol=lf checkout --force $Rev
if ($LASTEXITCODE -ne 0) { throw "prepare-polkadot-sdk-checkout: git checkout $short failed (rc=$LASTEXITCODE)" }
git -C "$dest" diff --quiet HEAD
if ($LASTEXITCODE -ne 0) { throw 'prepare-polkadot-sdk-checkout: polkadot-sdk worktree does not match HEAD' }
'{"v":1}' | Out-File -FilePath (Join-Path $dest '.cargo-ok') -Encoding ascii -NoNewline
Write-Host "OK: polkadot-sdk pre-checked out at $dest"

# 5. Prove cargo now accepts the prepared checkout. This is the real gate: a
#    fetch that still fails after the pre-checkout is a genuine fetch problem.
Push-Location $RepoDir
try {
  cargo fetch
  $rc2 = $LASTEXITCODE
} finally {
  Pop-Location
}
if ($rc2 -ne 0) { throw "prepare-polkadot-sdk-checkout: cargo fetch still failing after pre-checkout (rc=$rc2) in $RepoDir" }
Write-Host "OK: cargo fetch rc=0 after pre-checkout"
