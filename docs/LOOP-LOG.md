## 14:45 PT 0.3.100 §7 release-cut aborted on red CI — cause was box 1 offline; failed jobs re-run on box 3

- **A0 (CI):** HEAD `72eaf3ad` docs-only ⇒ 0 runs (expected, no wait).
- **§7 release-cut — aborted, not ticked.** `scripts/release-cut.sh --version 0.3.100 --timeout 300` got to 3/6 (version 0.3.100 from the linux stamp, both assets downloaded and sha256-verified) then: `ABORT: CI for febb6a8 is 'completed:failure' -- refusing to sign an unverified build` (correct gate behaviour).
- **Diagnosis (environment, not our code):** run `47901621966` (CI, sha `febb6a87`), job `Build + unit tests (windows, self-hosted)` = failure; step 7 `Build + test gpn-node (release)` succeeded 20:46→21:27Z, step 8 `Build + test gpn-agent (release)` started 21:27:10Z and the job ended `failure` at 21:38:47Z mid-step with no log blob. Runner was `DESKTOP-USBUADL` (box 1): the runners API shows it **offline**, `tailscale` does not list it, `box1.sh` ⇒ `ssh rc=255`, and its public IP `23.241.109.255` gives no route on :22 ⇒ box 1 went down mid-job. All other CI jobs on that sha were green (linux, fmt+clippy, audit, GPU testnet, secret-scan).
- **Fix:** re-ran the failed jobs of run `47901621966` (same sha) — the job now runs on `DESKTOP-DPJR60M-build` (online, matches `[self-hosted, Windows]`), started 22:43:17Z, in_progress. (The manual macOS job restarted on a GitHub-hosted runner, continue-on-error; cancel returned 404 and was left.)
- **Next run:** ask GitHub for run `47901621966`'s conclusion; if success, re-run `scripts/release-cut.sh --version 0.3.100 --timeout 300` and continue §7/§7b/§7c. If box 1 stays offline, note it to Jeremy separately.
- No [TRIAGE], nothing needs Jeremy.

## 14:26 PT 0.3.100 §0e stranger-lifecycle gate ticked (venue n/a, re-measured)

- **A0 (CI):** HEAD `1ecd43a4` docs-only ⇒ 0 runs (expected, no wait).
- **§0e — ticked 3/3.** Venues re-measured, not assumed: box 3 `box3.sh` ⇒ `True` / `1` / `gpn-node.exe 0.3.99` (live prod install, not clean); box 4 `box4.sh hostname` ⇒ `unreachable over the tailnet (ssh rc=255)`; box 1 `box1.sh hostname` ⇒ same rc=255. `python3 scripts/tests/test-lifecycle-fail-actions.py` ⇒ `PASS: 17 Fail call site(s) all name a cause and an action to take`. Lifecycle itself marked n/a with the reason; gate stays open on row 256.
- **Next run:** `scripts/release-cut.sh --timeout 300` (dispatch and end the run if it is slow), then §7b/§7c surfaces.
- No [TRIAGE], nothing needs Jeremy.

## 14:01 PT 0.3.100 §7 first box — attestation re-verified on the exact assets release-cut downloads

- **A0 (CI):** HEAD `722e74d8` is docs-only ⇒ `total_count 0` runs (expected, no wait).
- **§7 attestation gate — ticked.** Re-downloaded both assets from `jeremyzguo/gpn_coin` releases by asset id: linux `gpn-linux.tar.gz` 355,484,390 B `sha256:3a2fd6d3…6ca06` (+bundle 9,209 B), windows `gpn-windows.zip` 264,578,291 B `sha256:65655eaa…f3b2da` (+bundle 9,049 B) — all digests match the API. `cosign verify-blob` on both → `Verified OK` (workflow identity regexps per platform).
- **Next run:** `scripts/release-cut.sh --timeout 300` (budget 15 min; run in background and end the run if it does not finish), then `network.json`/`releases.json` ×2, then §7b/§7c.
- No [TRIAGE], nothing needs Jeremy.

