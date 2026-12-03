# Runbook — stranger lifecycle test on box 2 (`C:\gpn-test`)

**Why:** this is the only test that proves a brand-new operator can install, register, serve a job and
self-update **unattended**. It has been carried for nine releases without being run (item 256).

**Venue (owner-approved 2026-12-03):** box 2, in `C:\gpn-test`, CPU-side, removed afterwards.
**It must never touch `C:\gpn`** — that is the live install on that box.

Run the steps in order. Stop at the first failure and send me the exact line; do not continue past it.

**Sequencing (2026-12-03).** Step 5 needs a *newer published* version than the one installed, so the
run has two phases: steps 0-4 today install and prove `0.3.92`; step 5/6 are re-run after `0.3.93`
is published, and the node must pick it up by itself. Steps 3-4 alone are still valuable — they are
the ones that failed on every earlier venue for a non-venue reason.

**Hard rule:** every command below writes only under `C:\gpn-test`. Nothing may be run without
`-InstallDir C:\gpn-test\install`; a bare `install.ps1` would install over the live `C:\gpn`.

---

## Step 0 — confirm the venue is clean (elevated PowerShell)

```powershell
Test-Path C:\gpn-test                      # False = clean start
Get-Process gpn_node,gpn-node -ErrorAction SilentlyContinue | Select-Object Name,Id
(Get-Item C:\gpn\bin\gpn-node.exe -ErrorAction SilentlyContinue).VersionInfo.FileVersion
```

**Expected:** `False`, no processes, and the live install's version printed (so we can prove later it
was not touched).

---

## Step 1 — fetch the release and verify it before extracting

```powershell
$m = Invoke-RestMethod https://gpncoin.ai/releases.json
$asset = $m.assets | Where-Object { $_.os -eq 'windows' }
New-Item -ItemType Directory -Force C:\gpn-test | Out-Null
curl.exe -fL -o C:\gpn-test\gpn-windows.zip $asset.url
if ($LASTEXITCODE -ne 0) { throw "download failed (curl $LASTEXITCODE)" }
$f = Get-Item C:\gpn-test\gpn-windows.zip
if ($f.Length -ne $asset.size) { throw "size $($f.Length) != manifest $($asset.size)" }
(Get-FileHash C:\gpn-test\gpn-windows.zip -Algorithm SHA256).Hash.ToLower() -eq $asset.sha256.ToLower()
```

**Expected:** the last line prints `True`. Anything else — stop.

---

## Step 2 — extract and run the installer into the test directory

```powershell
Expand-Archive C:\gpn-test\gpn-windows.zip -DestinationPath C:\gpn-test\payload -Force
(Get-ChildItem C:\gpn-test\payload -Recurse | Measure-Object).Count
```

**Expected:** a count around 80. Then install into the test dir only:

```powershell
& C:\gpn-test\payload\install.ps1 -InstallDir C:\gpn-test\install -DefenderExclusions no
```

**Expected:** it completes and prints its summary. If it offers to start the node, **say yes** — a
stranger would.

---

## Step 3 — registration must be free and unattended

```powershell
& C:\gpn-test\install\bin\gpn_node.exe --diagnose
```

**Expected:** the checklist reaches `[PASS]` on wallet/chain-spec and names the account it created.
Then let it register on its own (no key, no fee):

```powershell
Get-Content C:\gpn-test\install\node.log -Tail 40 | Select-String -Pattern "onboard|register|entry"
```

**Expected:** a line saying the free entry was submitted or that registration is already done. **A
prompt for a password or a token here is a failure** — report it, don't work around it.

---

## Step 4 — serve one job

```powershell
# from this host, route one chat job and watch it complete
curl -s -X POST http://gpncoin.ai/v1/chat/completions -H "Content-Type: application/json" `
  -d '{"model":"qwen2.5:0.5b","messages":[{"role":"user","content":"stranger test"}]}' | Select-Object -First 5
```

Then check the AP's job list for a `Completed` job served by the test account (I can confirm the id
from the fleet side).

---

## Step 5 — self-update to the next release, still serving

Leave the node running for one update cycle (hourly), or trigger a check:

```powershell
Get-Content C:\gpn-test\install\update.log -Tail 20
```

**Expected:** `check: current <v> → latest <v>` and no apply (already current), or a clean apply if a
newer release exists. **A node that dies during the update is the finding** — that is exactly what
row 349/350 fixed, and this is the test that proves it on a stranger's machine.

---

## Step 6 — confirm and clean up

```powershell
Test-Path C:\gpn\bin\gpn-node.exe        # True  → live install untouched
(Get-Item C:\gpn\bin\gpn-node.exe).VersionInfo.FileVersion   # unchanged from step 0
Get-Process gpn_node,gpn-node | Select-Object Name,Id,Path     # only the C:\gpn-test ones
```

Then, when you're satisfied:

```powershell
Get-Process gpn_node,gpn-node -ErrorAction SilentlyContinue | Where-Object { $_.Path -like 'C:\gpn-test*' } | Stop-Process -Force
Remove-Item C:\gpn-test -Recurse -Force
```

---

## What counts as a pass

All five, in one run, with no manual fix-ups:

1. install from the published asset, verified by size and sha256
2. version matches the manifest
3. registration completes **free and unattended**
4. one job served to `Completed`
5. a clean self-update to a **newer published** version, with the node still serving afterwards
   (a no-op is not a pass: it proves nothing about the updater)

Anything short of that is the finding — and it is the finding a real stranger would have hit alone.

---

## Running it as the script (same steps, asserts each one)

`scripts/stranger-lifecycle.ps1` performs exactly these steps and exits with the number of the first
failed one. Copy it to the box (it needs no token and no repo access) and run, from an **elevated**
PowerShell:

```powershell
# steps 1-4: download, install into the TEST dir, verify version, register, serve one job
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 1
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 2
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 3
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 4
```

`-InstallDir` is forwarded to `install.ps1` (added 2026-12-03), so the installer writes to
`C:\gpn-test\install` and **cannot** overwrite the live `C:\gpn`. Add `-InstallerArgs '-DefenderExclusions','no'`
if you do not want a Defender exclusion added on the test path.

After `0.3.93` is published:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 5 -UpdateWaitMinutes 90
powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn-test\stranger-lifecycle.ps1 `
  -InstallDir C:\gpn-test\install -Step 6
```

Exit code `0` = the whole lifecycle passed. Any other code = the step that failed; the last line names
the cause and what to do.
