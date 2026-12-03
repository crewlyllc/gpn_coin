# Runbook — stranger lifecycle test on box 2 (`C:\gpn-test`)

**Why:** this is the only test that proves a brand-new operator can install, register, serve a job and
self-update **unattended**. It has been carried for nine releases without being run (item 256).

**Venue (owner-approved 2026-12-03):** box 2, in `C:\gpn-test`, CPU-side, removed afterwards.
**It must never touch `C:\gpn`** — that is the live install on that box.

Run the steps in order. Stop at the first failure and send me the exact line; do not continue past it.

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
5. self-update either a clean no-op or a clean apply, with the node still serving afterwards

Anything short of that is the finding — and it is the finding a real stranger would have hit alone.
