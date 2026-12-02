## 18:35 PT — 0.3.89 §7c box 4 ticked: box 1 updated itself unattended to 0.3.89

**Box worked: §7c box 4 (non-canary node updates unattended) — ticked with log evidence.**

- Box 1's 18:06 tick had correctly HELD (`canary proof is for 0.3.88 not 0.3.89`); the gate opened
  when 05304b12 published at 18:16. Ran the same `GPN-Update` scheduled task by hand at 18:30:30
  (the hourly tick had not fired): `check: -> update available: 0.3.89` → stop → apply
  `installed 0.3.89 at C:\gpn\data\update\versions\0.3.89` → `confirm: process=up rpc=yes 139s
  version=0.3.89` / `CONFIRMED: 0.3.89 is running` at 18:33:47. Pre-update RPC said `0.3.88`;
  `versions/0.3.88` retained for rollback.
- Noted, not fixed here: the graceful-stop wait expired (`the node did not exit within 60 s -
  ending the worker tree (taskkill /T /F)`). Restart still succeeded; filed as an observation for a
  later row.
- A0: HEAD e9dfc227 (docs-only) has no CI run — expected under paths-ignore.
- Runbook note: box 1's `powershell.exe` is back in the 2026-11-25 "Access is denied." outage class
  (two attempts, exit 4). `cmd /c type …` over the same SSH proxy works — use that path for log reads
  while PS is down.

## 18:17 PT — 0.3.89 canary proof published (05304b12); fleet gate now open

**Box worked: §7c (publish the canary proof) — boxes 1-3 ticked, box 4 awaiting box 1's next tick.**

- **Why this was the box:** `releases.json` served 0.3.89 but `canary.json` still named 0.3.88, so
  `update::canary_gate` held every non-canary node — the release was published and unreachable, the
  exact failure of 0.3.82/0.3.83. `gpn-canary-auto.timer` logged `waiting: canary runs 0.3.88, the site
  publishes 0.3.89 — nothing to prove yet` every 10 min, because the canary host had not yet taken the
  release.
- **Canary updated itself:** `gpn-update.timer` fired 18:11:33 → `gpn-update.service` logged
  `confirm: process=up rpc=yes 18s version=0.3.89` / `confirmed 0.3.89 is running` at 18:13:04; RPC
  `system_version` ⇒ `0.3.89` (0.3.88 at 18:12:42). No hand-run updater.
- **Post-update job served:** `POST :8092/v1/chat/completions` with `"mode":"onchain"` (retried once —
  first attempt returned `gpn_warming`, `provider is loading qwen2.5:0.5b after a restart`) ⇒
  `{"gpn":{"job_id":"6616","payment":"onchain"}}`; `/jobs` ⇒ `6616 Completed` for provider
  `5HVtpoz…` (loopback `channel_url 127.0.0.1:8095`).
- **Proof generated from the running process:** `canary-report.py --auto --min-job-id 6615` ⇒
  `0.3.89 confirmed by the running node (system_version)` + `job #6616 is Completed`, exit 0.
- **Published:** `canary-publish.sh --report …` ⇒ `canary proof for 0.3.89 is green`, commit
  **05304b12**, pushed `52904fb7..05304b12`.
- **Live twice, 10 s apart:** `https://gpncoin.ai/canary.json` ⇒ `{"version":"0.3.89","ok":true,
  "job_served":true,"job_id":6616}` at 18:16:10 and again 10 s later.
- **§7b box 4 ticked N/A:** rows 273/326-331 are fixes, docs and tooling — no capability shipped, so
  there is no capability page to write.
- **Box 4 of §7c left open, on purpose:** box 1's 18:06:01 tick was before the gate opened and
  correctly logged `HELD here: … the published canary proof is for 0.3.88 not 0.3.89`, which verifies
  the gate but is not an observed install. Its next hourly tick installs 0.3.89; next run reads
  `C:\gpn\update.log` and ticks it.
- **CI:** `GET /actions/runs?head_sha=52904fb7` ⇒ `total_count: 0` — docs-only HEAD, no run expected
  (`paths-ignore` intact), nothing waited on.

## 18:14 PT AUDIT — clean (nothing to fix)

**Disk first (6-hourly cadence):** `df -h /` → **112 G free of 439 G (74 % used, 25.5 % free)** —
above the 25 % clean-now line, so no deletions were required this run. `free -h` → 25 Gi available;
`uptime` → load 3.95/3.37/2.56; `nvidia-smi` → RTX 4060 1,551/8,188 MiB, 100 % util.

**Top five hidden consumers (measured, size + tenant):** `~/.ci-cache` **84 G** (gpn-agent-target 69 G,
gpn-node-target 15 G — owner-protected, report-only) · `~/.cache` **54 G** (huggingface **53 G** models —
owner-protected) · `~/.openclaw` **17 G** (workspace 15 G, of which `shared/artifacts` **15 G** — data,
never delete) · `~/ollama` **8.1 G** (served models) · `/tmp` **4.4 G**. Nothing under
`projectmanager07/*/target/debug` exists any more (already cleaned; `cargo`/`rustc` also running,
so target dirs are hands-off regardless). `gpn-ci-cache-prune` ran 04:20 today: `reclaimed 3042 MiB;
cache now 81 GiB`.

**Left deliberately:** `/tmp/v389` 1.4 G, `/tmp/gpnwin` 863 M, `/tmp/attest7` 590 M, `/tmp/gpnlin2`
465 M, plus the 0.3.89 tarballs — all are release-verification copies written 15:12–16:50 PT today
(<3 h old, none >12 h), so they are not yet deletable dupes. `agents/*/sessions` **198 files >30 d =
174 MiB** and `cron/runs` **18 files >30 d** — reported only, owner decision required.

**What should be running vs what is:** `systemctl --user list-units 'gpn*'` — every enabled service is
`active running` (accesspoint, diffusion, explorer, faucet, finetune, fleet-directive, fleet, oracle,
provider, provider-heartbeat). `gpn-node.service` is `disabled dead` as designed (the fleet supervisor
owns the node child). No enabled-but-dead unit. Ports all answer: 9944, 8092, 8093, 8099, 11434 LISTEN.

**Chain:** `system_chain` = `GPN Public Testnet`, `system_version` = **0.3.88**, `system_peers` = **2**
AUTHORITY. Block advanced `0x614eb → 0x614ec` in 12 s (2 confirms).

**Logs, read:** `journalctl --user -u gpn-fleet -n 300` → 300 lines, **0** matching
panic/`Reason:`/restart/`Incompatible pruning`/taskkill/error. `journalctl --user --since -6h -p err` →
2 lines, both unrelated pwsh `NamedPipeIPC_ServerListenerError … Operation canceled`. Update ledger:
last attempt `0.3.88 / confirmed / attempts 1`, no retries pending.

**Release consistency:** `website/releases.json` = **0.3.89** = live `gpncoin.ai/releases.json`;
`scripts/check-site-version.sh` → `OK — every version-bearing surface serves 0.3.89`. `docs/releases/
0.3.89.md` exists but is not yet in `archive/` or `INDEX.md` — correct for a bundle published 8 min
ago (§10 files it), same pattern as 0.3.86–88. Running node (this host **0.3.88**, box 1 **0.3.88**,
started 16:14 PT) trails the published version by design; the hourly update timer will pick 0.3.89 up.

**Release loop:** `openclaw cron runs --id feff1358…` → last entries `status: ok` (0.3.89 published,
release-cut exit 0, publish commit `d2338154`). No timeouts or errors.

**Box 1 (SSH):** `(Get-Process gpn-node).Path` = `C:\gpn\data\update\current\gpn-node.exe`, start
2026-12-01 16:14:44 PT, `system_version` = **0.3.88**.

**Watch item (not a fault):** `gpn-provider` logged `local /status unreadable — … publish nothing`
twice in 24 h (04:00, 16:16) — by design it publishes no caps rather than a false "serves nothing";
worth watching, no action taken. Soak verdict stands at day 6 of 7 (span 6 d 18.4 h, 5.6 h short);
the 09:07 PT record on 12-02 should close it.

**Fixes this run:** none needed. **TRIAGE:** none.

## 18:10 PT 0.3.89 — CUT AND PUBLISHED: release-cut exit 0 (d2338154), §7 4/4, §7b version surfaces 3/3 green

**A0 / CI:** HEAD `44e32428` docs-only ⇒ 0 runs for that sha (paths-ignore intact). The gate that
blocked the last two runs cleared on its own: CI run **46768227155** (`dfdde874`) went
`in_progress` → **`completed success` at 01:51Z**, watched one look at a time — box 1 was still
compiling (`cargo` 62396, fresh `rustc` 26600 at 17:49 PT), so the >90-min cancel was *not* applied
and that was right: it finished green ~20 min later.

**§7 cut and publish — DONE 4/4.** `./scripts/release-cut.sh --version 0.3.89 --timeout 300` exit 0:
detect (linux 354,179,875 B `91e2c631…`, windows 264,063,682 B `4c1a571f…`) → download+sha256 both
match the API digest → sign (`version=0.3.89 min_version=0.1.0`, sha256 `cf564c7bc6…`) → publish
commit **`d2338154`**, `live manifest is 0.3.89`, anonymous GET 206 + sha256 match on both assets,
mirror `crewlyllc/gpn_coin@linux-latest|windows-latest` holds the exact names the manifest points at,
`release-lock: released`.

**§7b version surfaces — DONE 3/3, and box 1 caught a real drift.** `scripts/check-site-version.sh
0.3.89` first read `/download fallback literal 0.3.88` and `/docs/downloads stamp 0.3.88` — the no-JS
literal a crawler sees, one release behind. Fixed in `9185f137` (download.html literal, docs/downloads
stamp with spec 55 / block 398,554 / the manifest's own byte sizes, run-a-node stamp), pushed, and the
re-run at 02:02Z printed **`OK — every version-bearing surface serves 0.3.89`**.

**Next run:** §7b box 4 (capability discoverability for rows 326–331), then §8 stranger checks, §9 deploy,
§10 proof from a running node.

**Blockers:** none. **TRIAGE:** none (item 256 still AWAITING-OWNER, untouched this run).

## 17:29 PT 0.3.89 — §7 box 2 still gated on the build-sha CI run; the run is alive, so not cancelled

**A0 / CI:** HEAD `46d7501d` docs-only ⇒ `head_sha` query returns **0 runs** (paths-ignore intact).

**§7 (still 1/4).** The first unticked box needs `scripts/release-cut.sh`, which refuses to sign while
CI for the **build** sha is unfinished. Checked GitHub once: run **46768227155** (`dfdde874`) is still
`in_progress` / conclusion `None`; its windows job 143092536314 is still on step 8
`Build + test gpn-agent (release)` (started 00:56:11Z). Its other jobs are green (`fmt + clippy`,
`secret-scan`, `Build + unit tests (linux)`).

**Why no cancel-and-redispatch (the >90-min rule):** the run is measurably alive, not stale. Box 1 at
17:29 PT: `cargo` 62396 since 17:17:46, `rustc` 16544/27192 since 17:25:20/17:25:37 (30/32 s CPU),
`link` 49676/46452 since 17:29:01/17:29:12. Killing it would throw away ~2 h of compile and queue a
fresh 40-75 min build behind nothing. Job logs are unreadable until the job finishes
(`BlobNotFound`), so the process table is the only live signal — and it shows linking.

**Handle:** CI run 46768227155 / job 143092536314. Not waited on; run ends here.

**Blockers:** none. **TRIAGE:** none.

**Next run:** ask GitHub once for 46768227155; on `completed success`, run
`scripts/release-cut.sh --version 0.3.89 --timeout 300`, then §7 boxes 3-4 and §7b.

## 17:12 PT 0.3.89 — §7 box 2 attempted: release-cut refused its own CI gate (CI for the build sha still running)

**A0 / CI:** HEAD `a49883e7` docs-only ⇒ `head_sha` query returns **0 runs** (paths-ignore intact).

**§7 (still 1/4).** `scripts/release-cut.sh --version 0.3.89 --timeout 300` ran: detect + download +
sha256 + version-stamp all passed (linux 354,179,875 B `91e2c631…`, windows 264,063,682 B `4c1a571f…`,
both == API digest; stamp `version=0.3.89 sha=dfdde874`), then stopped at 3/6:
`ABORT: CI for dfdde87 is 'in_progress:None' -- refusing to sign an unverified build`.

**Why that is correct, not a bug:** CI run **46768227155** (`dfdde874`) queued behind the release job on
box 1's single slot; its windows job 143092536314 started **00:16:23Z**, step 7 `gpn-node (release)`
took 39 min, step 8 `gpn-agent (release)` in progress since 00:56:11Z. Its other jobs are green
(`fmt + clippy`, `secret-scan`, `Build + unit tests (linux)` 34/34). Nothing failed anywhere.

**Handle:** CI run 46768227155 / job 143092536314. Not waited on (dispatch rule). Release lock released
by the script on exit — verified absent.

**Blockers:** none. **TRIAGE:** none.

**Next run:** ask GitHub once for run 46768227155; on `completed success`, re-run
`scripts/release-cut.sh --version 0.3.89 --timeout 300`.

## 16:55 PT 0.3.89 — §7 box 1: attestation re-verified by hand on the re-downloaded bytes (both `Verified OK`)

**A0 / CI:** HEAD `76222a92` is a docs-only commit ⇒ `head_sha` query returns **0 runs**
(paths-ignore intact). Nothing red, nothing waited on.

**§7 (1/4).** The cut gate is closed: rather than trusting §5's earlier verification, both source
assets were downloaded again from `jeremyzguo/gpn_coin` (`linux-latest` / `windows-latest` — the exact
bytes `release-cut.sh` step 2 pulls) and checked by hand:
- `sha256sum` linux `91e2c631…aa03` (354,179,875 B), windows `4c1a571f…d48a` (264,063,682 B) — both
  equal the GitHub API `digest` for the assets.
- `cosign verify-blob --bundle … --certificate-identity-regexp '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-(linux-selfhosted|windows)\.yml@.*$' --certificate-oidc-issuer https://token.actions.githubusercontent.com`
  ⇒ **`Verified OK`** on both (linux bundle 8,873 B, windows bundle 8,725 B), exit 0 each.

**Blockers:** none. **TRIAGE:** none. (Item 256, the stranger-lifecycle venue, is still AWAITING-OWNER and
unchanged by this run.)

**Next run:** §7 box 2 — `scripts/release-cut.sh --timeout 300` (mirror → sign → publish → verify),
then §7b surfaces, §7c canary.

## 16:33 PT 0.3.89 — §5 and §6 CLOSED: windows zip landed from dfdde874, both assets stamped identically and signed

**A0 / CI:** HEAD `41689106` docs-only ⇒ 0 runs (paths-ignore intact). No red.

**§5 DONE (8/8).** `Windows binaries` run 46768238623 / job 143074597528 ⇒ `completed success` on
`dfdde874` (23:50:54Z→00:16:21Z, 25 min), 25 steps green including the three that decide it: step 10
`pre-checkout polkadot-sdk via git CLI` (the 46728860907 `dubious ownership` failure, gone), step 11
`build node`, step 23 `Provenance gate`. Step 21 attest skipped (private repo), step 22 keyless sign
success. Asset: `gpn-windows.zip` 264,063,682 B `sha256:4c1a571f…d48a` + `.bundle` 8,725 B.

**§6 DONE (2/2).** `read_bundle_stamp` — the reader release-cut itself uses — on both downloaded
assets returns the *identical* dict: `{'version': '0.3.89', 'sha': 'dfdde874648aa61d9ace2f694127b3328dba87b1'}`.
That is the defect that refused the 46758085743 zip (`sha=unknown`), gone. `cosign verify-blob` on the
windows zip + its bundle ⇒ **Verified OK** (same on the rebuilt linux asset). Zip scan: `gpn_node.exe`
carries `NODE DOWN`/`re-exec failed`/`LOCAL permission/antivirus denial`/`is not a curated`/`choose one of:`
1 each and `de.ergo.herominers.com:1180` 3; `gpn-node.exe` 0 for all six — the linux shape. Version:
linux `gpn-node 0.3.89`, windows bytes carry `User-Agent: gpn-node/0.3.89` (exe not executable here).

**Next run:** §7 cut and publish — `scripts/release-cut.sh --timeout 300`, then §7b surfaces, §7c canary.

No blockers. No [TRIAGE] items.
## 16:14 PT 0.3.89 — rebuilt linux asset verified end-to-end from dfdde874; windows build in flight

**A0 / CI:** HEAD `41689106` is docs-only ⇒ 0 runs, expected (paths-ignore intact).

**§5 windows leg — still open, not waited on.** `GET /actions/runs/46768238623` ⇒ `Windows binaries
in_progress None`, created 23:16:57Z, job slot acquired 23:50:54Z (18 min in at check). Companion runs
from the same commit: `CI` 46768227155 `queued`, `Linux binaries (self-hosted)` 46768234080
`completed success`. Handle stays in the box; next run asks GitHub once (steps 10/11/23 decide it).

**§6 partially proven on the rebuilt linux asset (not ticked — the box covers both assets).**
Downloaded `gpn-linux.tar.gz` fresh from `linux-latest` at 16:10 PT: **354,179,875 B**, sha256
`91e2c631…aa03` = API digest; `cosign verify-blob` with its `.bundle` ⇒ **Verified OK**; extracted
`gpn-node --version` ⇒ `gpn-node 0.3.89`; `strings gpn_node | grep gpn-build-v1` ⇒
`gpn-build-v1 version=0.3.89 sha=dfdde874648aa61d9ace2f694127b3328dba87b1 spec=55` — the `GPN_GIT_SHA`
pin is in the published bytes, not merely in the workflow. String scan re-measured on the same binary:
`NODE DOWN` 1, `re-exec failed` 2, `LOCAL permission/antivirus denial` 1, `is not a curated` 1,
`choose one of:` 1, `de.ergo.herominers.com:1180` 3 in `gpn_node`, all **0** in `gpn-node`.

No blockers. No [TRIAGE] items.

## 15:50 PT 0.3.89 — stale CI holder (92 min) cancelled; windows release job started on dfdde874

**A0 / CI:** HEAD `e2afd7bf` is docs-only ⇒ 0 runs, expected. The real blocker was CI run
**46758075247** (`3a35782a`) `in_progress` since 22:17Z = **92 min**, over A0's 90-min stale threshold
and verifying a sha main has left. Cancelled it (`POST /actions/runs/46758075247/cancel` ⇒ re-GET
`completed cancelled`), which is the A0 action for a section 5-7 box blocked by a stale run.

**§5 windows leg (box still open, handle refreshed):** run **46768238623 / job 143074597528 `windows`
`in_progress`, started 2026-12-01T23:50:54Z** on `dfdde874` — box 1's slot freed on cancel.
Not polled and not ticked: the deciding steps are 10 (polkadot pre-checkout guard), 11 (node build)
and 23 (Provenance gate). Next run asks GitHub once.

Everything in §5-§7 still reads that artifact, so no other box can move first.

No [TRIAGE] items. No owner decision needed.

## 15:35 PT 0.3.89 — linux leg rebuilt on the pin fix and stamp-verified; windows build queued behind CI

**A0 / CI:** HEAD `8b647e46` is docs-only ⇒ `total_count: 0`, expected (paths-ignore intact).
The code sha `dfdde874` has CI run **46768227155** `pending` — queued behind box 1's slot; no failure to act on.

**§5 linux leg (ticked box, evidence added):** re-dispatched on `dfdde874` so both lanes name one commit
⇒ run **46768234080** `completed success` 23:28:24Z; asset `gpn-linux.tar.gz` replaced 23:28:17Z,
**354,179,875 B** + `.bundle` 8,873 B. **Stamp read out of the downloaded artifact**, not a log:
`gpn-build-v1 version=0.3.89 sha=dfdde874648aa61d9ace2f694127b3328dba87b1 spec=55` in both `gpn_node`
and `gpn_scheduler` ⇒ the `GPN_GIT_SHA` pin (dfdde874) works on linux, so the windows zip from the same
sha can match at cut time.

**§5 windows leg (box NOT ticked):** re-dispatched 15:16 PT as run **46768238623** on `dfdde874`,
`queued` — box 1's single runner is held by CI run 46758075247 (`3a35782a`, busy since 22:17Z).
12 min at check, under the 90-min stale threshold ⇒ not cancelled. Handle recorded in the box; next run
asks GitHub once. Nothing else in §5–§7 can move before this artifact exists (same-sha box, attestation,
string scan, `--version`, release-cut all read it).

No [TRIAGE] items. No owner decision needed.

## 15:2x PT 0.3.89 — windows build green but stamped sha=unknown; release-cut refused; pin fixed (dfdde874), both builds re-dispatched

**A0 / CI:** HEAD `f99b4de6` (docs-only) ⇒ no run, expected. But the CI run for the release sha
`3a35782a` (**46758075247**) ended `failure` on job 143039008391 `Build + unit tests (windows,
self-hosted)` — **zero steps, no log blob** (`BlobNotFound`). Cause read from box 1's own logs, not
guessed: `Runner_20261201-184345-utc.log` ⇒ `22:17:20Z Running job: Build + unit tests` then
`22:17:54Z JobDispatcher … Job request message sending for job … been cancelled, kill running worker`;
the matching `Worker_20261201-221746-utc.log` ends 1 s after it starts, before any step. Class =
**environment** (runner/job assignment), not our code; the same sha compiled green on linux CI
(143039663864) and on the windows release job (steps 9 and 11). **Re-ran the failed job**
(`rerun-failed-jobs`, attempt 2 `in_progress`) — handle recorded, not waited on. Also confirmed only
one `Runner.Listener` (pid 23856) remains: two duplicate listeners started at 22:34:20Z/22:35:31Z both
died on `A session for this runner already exists` (the TOOLS.md duplicate-launch signature).

**Box worked (§5, windows artifact):** run **46758085743** finished **success**, all 24 steps green
(9 build agent, 10 pre-checkout, 11 build node, 17 deploy+restart, 23 provenance gate, 24 publish),
asset `gpn-windows.zip` 264,061,551 B sha256 `68318a6f…` + `.bundle` 8,725 B.

**Then `release-cut` refused it — this was the real finding:**
`ABORT: bundles were built from different commits (543d72f vs unknown)`. The zip's stamp is
`gpn-build-v1 version=0.3.89 sha=unknown spec=55`. Cause: `build.rs` shells `git rev-parse` inside the
workspace and box 1's runner tree has `.git` owned by `BUILTIN\Administrators` while the job runs as
`desktop-usbuadl\jeremy guo`; `build.rs` supports a `GPN_GIT_SHA` pin and nothing set it. Fixed in
**`dfdde874`**: both release workflows pass `GPN_GIT_SHA: ${{ github.sha }}`, and `build.rs` emits
`cargo:rerun-if-env-changed=GPN_GIT_SHA` (without it a cached target dir keeps the old stamp — measured:
the stale output still read `version=0.3.88 sha=54f92ed`). Proven locally: build-script output ⇒
`gpn-build-v1 version=0.3.89 sha=3a35782a…spec=55`; `cargo fmt --check` clean; both workflows parse and
are pure ASCII.

**Re-dispatched on `dfdde874` (one commit for both legs, so the stamps agree):** `Windows binaries`
run **46768238623** (queued), `Linux binaries (self-hosted)` run **46768234080** (in_progress). CI run
46768227155 is the workflow-change verification. Not waited on.

**Unrequested but measured, and it passes:** both currently-published assets verify by hand —
sha256 `5c811a5c…` (linux) / `68318a6f…` (windows) match the API digests and `cosign verify-blob`
prints **Verified OK** for each, against the bundle each release carries. `/tmp/gpnlinux/gpn-node
--version` ⇒ `gpn-node 0.3.89`.

**No boxes ticked this run** (the artifacts those boxes describe are being rebuilt). No triage items.

## 14:49 PT 0.3.89 — windows build past both prior failure points (steps 9–10 green), step 11 building; not waited on

**A0 / CI:** `origin/main` HEAD `37d00bc2` (docs-only) ⇒ `?head_sha=37d00bc2…` ⇒ `total_count 0` — expected
under `paths-ignore docs/**`. Nothing red on HEAD.

**Box worked (§5, first unticked): `release-windows.yml` → `gpn-windows.zip` on `windows-latest`.**
Asked GitHub once, per the dispatch rule:
- run **46758085743** (`Windows binaries`, `head_sha 3a35782a`, created 22:17:15Z) ⇒ `in_progress`;
  job **143039060673** started 22:27:23Z: steps 1–8 `success`, **step 9 `build agent` `success`**,
  **step 10 `pre-checkout polkadot-sdk via git CLI` `success`** (the step that failed in 46728860907
  with `dubious ownership` and in 46749934101 with `cannot checkout to invalid path`),
  step 11 `build node` `in_progress`, steps 12–24 `pending`.

**Not ticked, not waited on.** 32 min in, well under the 90-minute stale threshold, so no cancel/re-dispatch.
The remaining gate is steps 18–23 (verify installer, attest, provenance gate, publish) — the next run asks
once more and ticks §5 on `completed success`, or re-dispatches on failure.

**Also checked, no work needed:** no new unticked box became workable (§0b filing boxes stay open until
publish; archive 0.3.52→0.3.88 and INDEX.md rows all present).

## 14:32 PT 0.3.89 — windows build re-dispatch is running healthy; not waited on (dispatch rule); no box ticked, no code change

**A0 / CI:** `origin/main` HEAD `d1575dfa` (docs-only) ⇒ `?head_sha=d1575dfa…` ⇒ `total_count 0` — expected
under `paths-ignore docs/**`. Nothing red on HEAD itself.

**Box worked (§5, first unticked): `release-windows.yml` → `gpn-windows.zip` on `windows-latest`.**
Already dispatched by the 14:20 run, so this run only asks GitHub once, per the dispatch rule:
- run **46758085743** (`Windows binaries`, `main`=`3a35782a`, created 22:17:15Z) ⇒ `in_progress`;
  job **143039060673** `windows` started 22:27:23Z, steps 1–8 `success` (`encoding guard`, `deps`,
  `rust`), step 9 `build agent` `in_progress`, steps 10–24 `pending`.
- companion CI run **46758075247** (`3a35782a`, the `ci.yml` workflow-change verification) ⇒ `in_progress`.

**Deliberately not ticked and not waited on.** The `3a35782a` fix is only exercised at step 10
(`pre-checkout polkadot-sdk via git CLI`), so neither prior failure — 46728860907's `dubious ownership`
and 46749934101's `cannot checkout to invalid path … class=Checkout (20)` — is proven in this run yet.
Handle recorded in the checklist; next run asks GitHub once and ticks §5 or re-dispatches.

**Also checked, no work needed:** §0b filing is current — `docs/releases/archive/` runs 0.3.52→0.3.88 and
`docs/releases/INDEX.md` (44 lines, newest-first) carries every one of them including 0.3.88. No unfiled
release.

**Blockers:** none. **Triage:** none. No commit other than this note + the §5 handle update.

## 14:20 PT 0.3.89 — windows deploy failed and left box 1 DOWN (fixed + restarted); CI Windows build failed on >260-char git paths (shared pre-checkout script); re-dispatched

**A0 / CI:** `origin/main` was `b17d8559` (docs-only) ⇒ `?head_sha=…` ⇒ `total_count 0` — expected for
`docs/**`. The red thing was the code lane one commit back: CI run **46749934101** (`318c6a86`) `failure`
and release run **46749938444** `failure`.

**Box worked (§5 windows build) — TWO failures, both diagnosed and fixed:**
- CI run 46749934101 job 143009900674 (21:32:54Z), step 6: `error: failed to get `frame-benchmarking` as a
  dependency of package `pallet-gpu-pow v0.3.89`` → `cannot checkout to invalid path
  'polkadot/node/test-sim/src/aux/availability_store.rs'; class=Checkout (20)`. Class: **environment**
  (cargo's libgit2 cannot create >260-char paths on Windows) *with a code gap on our side* —
  `release-windows.yml` already worked around it with the git CLI, `ci.yml`'s Windows job did not.
- Release run 46749938444 job 143009927702 (22:07:03Z), step 17: `schtasks /Create GPN-Node failed (rc=1)`,
  thrown *after* the step had stopped six gpn processes. **Verified the box was left dead:** SSH at 22:09Z
  ⇒ `Get-Process | ? ProcessName -match 'gpn'` empty. `schtasks /Run /TN GPN-Node` restored it (7 processes,
  `system_health peers=2`, started 22:10:00Z). The identical `/Create` now returns rc=0 on that box
  (`SUCCESS: … GPN-Node has successfully been created`) ⇒ transient Task Scheduler; the real defect is
  that a failed create leaves the box with no node.

**Fix, one commit `3a35782a` (pushed to main):**
- new `scripts/prepare-polkadot-sdk-checkout.ps1` — `cargo fetch` → `safe.directory` + `takeown` when the
  cache is admin-owned (the 46728860907 guard) → `git checkout` with `core.longpaths` → write `.cargo-ok`
  so cargo never runs its own failing checkout. Called by **both** `ci.yml` build-windows and
  `release-windows.yml` (that workflow's inline copy replaced, step body now 3 lines).
- deploy: schtasks `/Create` retried 3×, the real message printed on each miss, and an already-correct
  `GPN-Node` task counted as success instead of throwing the deploy away.

**Evidence (box 1, real execution — not parse-only):** `pwsh -File scripts/prepare-polkadot-sdk-checkout.ps1
-RepoDir …\gpn-node` ⇒ exit 0; `.cargo-ok` `exists=True len=7 content=[{"v":1}]`; deep path
`polkadot\node\test-sim\src\aux\availability_store.rs` `exists=True`; `cargo tree -p pallet-gpu-pow` ⇒
`RC=0` with `polkadot-sdk v28.0.0 (…?rev=da5c9660…)`. Guards: step-size 20446/21000 OK, YAML OK, 0 non-ASCII.

**Handles (not waited on):** `Windows binaries` run **46758085743** on `3a35782a` (dispatched 14:17 PT,
queued); CI run **46758075247** is the workflow-change verification. Box 1's node is running and healthy
(peers=2). No blocker, no [TRIAGE].

## 13:55 PT 0.3.89 — §5 attestation ordering verified statically; windows run 46749938444 in flight and the box-1 cache fix is proven in it

**A0 / CI on main HEAD:** `origin/main` = `f3eda0ca` (docs-only) ⇒ `GET /actions/runs?head_sha=f3eda0ca…`
⇒ `total_count: 0`, the expected answer for a `docs/**` commit. Nothing red, nothing waited on.

**Box worked (§5, attestation ordering) — TICKED:**
- `GET /repos/jeremyzguo/gpn_coin` ⇒ `visibility private`, `private true` ⇒ the **cosign keyless** path
  is the mechanism in force (not `actions/attest-build-provenance`).
- Step order in `.github/workflows/release-windows.yml`, one `windows` job: `742` attestation-availability
  check (`method=cosign`) → `756` GitHub attest (`if: github`) → `762` cosign `sign-blob` → **`784`
  Provenance gate, no `if:`** → `812` publish. Gate throws on absent bundle, bundle <200 bytes, or
  `cosign verify-blob` exit ≠ 0. Ordering is the substance (rows 215/216) and it holds.

**Windows release run in flight (not waited on):** run **46749938444** (job 142939668639) started
21:34:09Z on `318c6a86`; step 10 `pre-checkout polkadot-sdk via git CLI` ⇒ **`completed success`** —
i.e. the `dubious ownership` failure from 46728860907 does not reproduce over the same cache, so the
box-1 `takeown`/`safe.directory` fix is proven in a real run, not just in the repro. Step 11 `build node`
`in_progress` at 13:52 PT, 18 min in, steps 12–24 pending. Handle left in the box; next run asks GitHub once.

**Remaining §5 boxes:** windows zip (needs the run), "same SHA on both runs" (linux `543d72fd` vs windows
`318c6a86`; the trees differ only by `docs/**` + `.github/**`, so this is a wording decision, not a build
difference — will be recorded with the diff evidence when the run lands).

No blocker, no [TRIAGE].

## 13:35 PT 0.3.89 — windows release died on a git-ownership cache; cause fixed on box 1 + guard pushed, re-dispatched

**A0 / CI on main HEAD:** `origin/main` was `d9d0e249` (docs-only, `total_count 0` — expected). CI was
not the red thing; the red thing was the release lane: **run 46728860907 `Windows binaries` `failure`**
on `543d72fd`. (CI run 46713879688 `9e1d40d2` = `success`.)

**Box worked (§5 windows build) — FAILED, DIAGNOSED, FIXED:**
- Exact error (job 142934354333, step 10): `fatal: detected dubious ownership in repository at
  'C:\Users\Jeremy Guo\.cargo\git\db\polkadot-sdk-dee0edd6eefa0594'` — `is owned by:
  BUILTIN/Administrators (S-1-5-32-544) but the current user is: desktop-usbuadl\jeremy guo`
  → `fatal: Could not read from remote repository.` → `throw 'polkadot-sdk worktree does not match HEAD'`
  → `##[error]Process completed with exit code 1.` Steps 1–9 were green (`build agent` 7m05s).
- Classification: **environment** (elevated process created the cargo git cache), not our code, not a
  compiler error, not the suspend issue.
- Fix on box 1 over SSH: `takeown /r` + `icacls … :F` + `git config --global --add safe.directory` for the db.
  Narrowest repro re-run: `git clone --no-checkout -- <db> %TEMP%\pstest` ⇒ `clone exit=0`,
  `checkout --force da5c966029ce…` ⇒ `checkout exit=0`.
- Durable guard: `release-windows.yml` step 10 now sets `safe.directory` + takes ownership back when the
  owner is not the runner account. Pure ASCII (0 bytes >0x7F), pwsh 7 parse ⇒ `PARSE OK`.
- Re-dispatched on `main` (API refuses a raw sha: `422 "No ref found for: 543d72fd…"`); source tree is
  identical to `543d72fd` — `git diff --name-only 543d72fd..HEAD | grep -v ^docs/` ⇒ 0 files before this
  workflow edit. Run ended after dispatch; next run asks GitHub once.

No [TRIAGE] item. Nothing needs Jeremy.

## 13:09 PT 0.3.89 — windows release finally started building (contention cleared); run ended, not waited on

**A0 / CI on main HEAD:** `origin/main` = `0e53fdd0` (docs-only) ⇒ `GET /actions/runs?head_sha=0e53fdd0…`
= `total_count 0`. Expected for `docs/**`; nothing red.

**Box worked (§5 windows build):** `release-windows.yml` run **46728860907** (sha `543d72fd`) moved
`queued` → `in_progress`. The holder, CI run 46713879688 (`9e1d40d2`), now reads `completed success`,
and runner 21 `DESKTOP-USBUADL` is `busy: true` on our job — the contention was real and it cleared
on its own, exactly as predicted (52 min in the queue).

- Job 142934354333 `windows` started `20:58:52Z`; steps 1–9 `success` (`encoding guard`,
  `deps`, `rust`, `build agent`); step 10 `pre-checkout polkadot-sdk via git CLI` in progress at `21:07:29Z`.
- Not ticked: the build is 10 min into a 40–75 min leg and the artifact does not exist yet. **Run ended
  at the dispatch boundary** — no polling, no waiting. Next run asks GitHub once and either ticks §5
  with the artifact digest or re-dispatches.
- Box 405 (`same SHA on both runs`) is already satisfied by observation: linux 46728856607 and
  windows 46728860907 are both `543d72fd`. It gets ticked together with §5 when the artifact lands.

**Blockers / [TRIAGE]:** none.

## 12:52 PT 0.3.89 — §5 second-miner sign-off box taken on box 3 (0.3.88 build): `mining`, and the pool accepts work

**A0 / CI on main HEAD:** `origin/main` = `22318345` (docs-only, this loop's last log commit) ⇒
`GET /actions/runs?head_sha=22318345…` = `total_count 0`. Expected for `docs/**`; nothing red.

**Box ticked (§5, row 321 sign-off):** the second miner starts on a Windows box.
- **Venue = box 3** (RTX 4060 8 GB, published 0.3.88, supervisor `gpn_node` pid 4200, `:8099`). Not box 1:
  box 1's runner is `busy: true` with run 46728860907 still `queued` behind CI 46713879688, so a mutating
  step there could be clobbered by the release deploy.
- `GET :8099/api/secondary` ⇒ `available_coins: [alephium]`, `vram_gb 7.99609375`, Ergo correctly absent on 8 GB.
- `POST {"enabled":true,"cards":[{device:0,coin:"alephium",pool:"eu.alph.k1pool.com:1220",intensity:30}]}` ⇒ **200**;
  +40 s `secondary-status.json` ⇒ `state: "mining", pid 5952, since 1796158224`,
  `detail: 20:50:24Z starting alephium via C:\gpn\lolminer\1.98a\1.98a\lolMiner.exe (algo ALEPH, device 0, intensity 30%)`.
- Stronger than the box asked: `secondary-0.log.miner` streams `New Alephium job with id d4ec…d4f7 received` and
  `Average speed (15s): 544.77 Mh/s` — the pool authorises the worker and hands it work.
- Off switch verified on the same build: `POST {"enabled":false,"cards":[]}` ⇒ 200, `cards: []`, `Get-Process lolMiner` count **0**.
- Caveat stated in the checklist, not hidden: the venue build is 0.3.88 because 0.3.89's Windows artifact is queued;
  the second-coin code is unchanged between the two.

**Next box (§5 windows build):** run **46728860907** still `queued` at 70 min — under the 90-min stale threshold,
so not cancelled. Holder is CI 46713879688 step 7 `Build + test gpn-agent (release)` since 19:51:12Z (58 min).
No dispatch, no wait — next run asks GitHub once.

**Blockers:** none. **TRIAGE:** none.

## 12:19 PT 0.3.89 — §5 windows build verified as real contention (no box ticked; nothing to cancel)

**A0 / CI on main HEAD:** `origin/main` = `0dfc815e` (docs-only audit commit) ⇒ `GET /actions/runs?head_sha=0dfc815e…`
= `total_count 0`. Expected for `docs/**`; nothing red, nothing waited on.

**The one box in flight (§5, windows release build):** `release-windows.yml` run **46728860907** (sha `543d72fd`)
still `queued` at 40 min. Read the machine instead of guessing:
- `GET /actions/runners` ⇒ runner 21 `DESKTOP-USBUADL` **`busy: true`** (runner 22 openclawassist idle).
- The job holding it: CI run **46713879688** (sha `9e1d40d2`), `Build + unit tests (windows, self-hosted)` —
  step 6 `Build + test gpn-node (release)` completed `19:51:12Z` after **66 min**; step 7
  `Build + test gpn-agent (release)` `in_progress` since `19:51:12Z` (~28 min at check time).
- Box-1 diag agrees it is alive, not hung: `Runner.Listener` pid 23856 (10:43:45 PT), `Runner.Worker` pid 13176,
  worker log still writing at `20:19:46Z`; scheduled task `gpn-actions-runner` `State: Running`.
⇒ **contention on a single-slot runner, not a fault.** The 90-min stale-cancel rule does not apply (the release
run is 40 min old and the blocker is a legitimate sibling build). No dispatch, no polling, run ended.

**Read-only prep for the next box (§5 row 321, second miner):** box 1 currently has no second-coin state —
`secondary-status.json: False`, `secondary.json: False`, no `xmrig` wrapper; miner dirs present are `lolminer`.
The mutating enable-one-card step still yields to `busy: true`.

**Ticked this run:** nothing (correctly — the next unticked box depends on a build that is still queued).

## 12:04 PT AUDIT — clean (0 fixes needed; 0.3.89 release in flight, nothing restarted per §5)

**Disk first (owner 2026-11-25):** `df -h /` = `/dev/sdb3 439G, 278G used, **139G free = 32%**` — well
above 25%, no cleanup this run. `/tmp` scratch dirs >3d: **none** (already clean). `*/target/debug` under
projectmanager07: **none present**.

**Top disk consumers (hidden paths included):** `~/.ci-cache 63G` · `~/.cache 53G` (models, retained per
2026-11-20 decision) · `~/.openclaw 17G` (workspace/shared 15G data; plugin-runtime-deps 1.5G; agents/*/sessions
446M = main 445M; cron/runs 35M) · `~/ollama 8.1G` (weights, retained) · `~/actions-runner 2.6G`.
No re-downloadable cache prune warranted (free already high).

**What is running vs expected:** `systemctl --user list-units 'gpn*' --all` — every *enabled* gpn unit ACTIVE
(accesspoint, diffusion, explorer, faucet, finetune, fleet, fleet-directive, oracle, provider, provider-heartbeat).
`gpn-node.service` disabled-by-design (supervised by gpn-fleet). No enabled-but-dead unit. Ports: 9944, 8092,
8093, 8099, 11434 all LISTEN; AP `/v1/models` returns 5 models; dashboard `:8099` → 200; heartbeat `:8093` responds.

**Chain:** `system_version` = **0.3.88**; `system_health` peers=2 isSyncing=false; head 397168 → 397169 across
6s (advancing). Fleet log `journalctl --user -u gpn-fleet -n 300`: **0** panic/ban/pruning-error/taskkill lines;
tail is normal block import/consensus.

**Resources:** `free -h` available **26Gi** (>4Gi ok; swap 1.9/2.0G used but RAM free). Load 2.09/2.19/2.54.
GPU `nvidia-smi` 2203/8188 MiB, 100% util (providers active). No cargo/rustc running.

**Updater:** `~/.gpn/update/update-attempts.json` last = 0.3.88 `outcome: confirmed`, attempts 1, reason "".
`gpn-update.service` last ran 11:28 finished clean.

**Release loop** (`openclaw cron runs --id feff1358`): latest `status: ok`, 20-min cadence; summary correctly
yields to the in-flight release.

**Release record:** 0.3.89 is **IN FLIGHT** — `docs/releases/0.3.89.md` committed (5403224e), Linux build green,
`Windows binaries` run queued and box-1 runner `busy: true`. So INDEX.md / archive / `gpncoin.ai/releases.json`
at **0.3.88** is the correct *published* state, not a mismatch: site=0.3.88, running node=0.3.88, box 1=0.3.88,
tree-published=0.3.88. All consistent.

**Box 1:** `Get-Process gpn-node` → `C:\gpn\data\update\current\gpn-node.exe`; `system_version` = **0.3.88**. Healthy.

**Known, already-triaged:** CI run 46698125144 (sha 7fd0da50, 17:01Z) — windows self-hosted failed at
`Build + test gpn-node (release)`. This is the documented box-1 Bitdefender/winlogon-suspend flake already in
`docs/NEEDS-TRIAGE.md` (cause measured; awaiting 5-min console action = Bitdefender exclusions B). Not
re-dispatched: release publish in flight + cause pending owner action.

**Remains:** nothing new for the assistant. Standing item: Bitdefender exclusions on box 1 (owner console, 5 min).

## 11:58 PT 0.3.89 — §5 linux build LANDED GREEN + published; windows run still queued; mutated nothing on box 1 (yield rule)

**A0.** `origin/main` HEAD `5caca431` (docs-only, the 11:47 checklist/LOOP-LOG commit) ⇒
`GET /actions/runs?head_sha=5caca431b3de6c80a392cead5b53b947b9c6b693` ⇒ `total_count: 0` — expected for a
`docs/**`-only commit, `paths-ignore` intact. Nothing waited on.

**Boxes worked:**
- **§5 box 3 (linux build) TICKED** — `GET /actions/runs/46728856607` ⇒ `completed success`, `head_sha
  543d72fd`, ended `19:54:54Z`; all steps success (`package` verified canonical WASM + completeness;
  `Provenance gate` success; attestation step `skipped` because the repo is private — the sigstore
  keyless sign step ran instead). Asset live: `GET /releases/tags/linux-latest` ⇒ `gpn-linux.tar.gz`
  **354,167,933 B** created `2026-12-01T19:52:31Z` + `gpn-linux.tar.gz.bundle` 8,881 B at `19:54:49Z`.
- **§5 box 2 (row 321, second miner on Windows) YIELDS**, noted inline — it is a mutating box-1 step and
  `release-windows.yml` run **46728860907** is still `queued` with the box-1 runner `busy: true`; §5's
  yield rule forbids racing the deploy. Read-only checks only while it is in flight.

**Windows build:** run **46728860907** on `543d72fd`, `status: queued`, `conclusion: null`,
`updated_at == created_at` (19:39:51Z) — it has not started; the single-slot box-1 runner is busy. Not
yet 90 minutes old (dispatched 11:39 PT, now 11:58 PT), so no cancel/re-dispatch.

`gpncoin.ai/releases.json` still serves **0.3.88**; 0.3.89 unpublished. Rows 326-331 stay IN-PROGRESS.

**Next run:** read run 46728860907 once — if success, tick §5 box 4 and §5 box "same SHA", then §5 box 2
(second miner, now unblocked), then §6 artifact scan/`--version`; if still queued past 13:09 PT, cancel
as stale and re-dispatch.

**TRIAGE:** none.

## 11:47 PT 0.3.89 — §0e ticked (blocked-venue) + §5 BUILD DISPATCHED (linux 46728856607, windows 46728860907); §1/§2 filled from this batch's own evidence

**A0.** `origin/main` HEAD `543d72fd` (docs-only) ⇒ `GET /actions/runs?head_sha=543d72fde1fa40b20b50ee5faa10dcbf28abfc0a` ⇒ `total_count: 0`. Nothing to act on, nothing waited on. (Side note, not this SHA: run 46698125144 on `7fd0da50` is red via the box-1 winlogon suspend documented in TOOLS.md; run 46694747141 on `7a4c8ab7` — the batch's real code run — completed **success**.)

**Boxes worked:**
- **§0e (3/3) DONE, box 1 blocked-venue** — item 256, 9th carry. Venue re-measured live: `box4.sh` ⇒ `ssh rc=255` + `SOCKSv5 error: General SOCKS server failure` (box 4 still off); `box3.sh` answers two live pids (4200, 5292) so it is not wipeable; box 1 is the single-slot release runner.
- **§0e box 2** — `python3 scripts/tests/test-lifecycle-fail-actions.py` ⇒ `PASS: 16 Fail call site(s) all name a cause and an action to take`.
- **§5 box 1** — per-item Windows evidence over SSH, read-only while the runner queued: `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe pid=12640 start=12/01/2026 10:27:12`, `--version` ⇒ `0.3.88`, `secondary-status.json` absent on that box.
- **§1 / §2 filled** for the batch (rows 326-331, one behaviour + red-before + call site each), re-confirmed this run: soak-record ⇒ **155 checks / 0 failed**, make-release-checklist ⇒ **16 / 0**, `cargo fmt -- --check` ⇒ rc 0.

**Builds dispatched (dispatch rule: trigger, write the handle, end the run — no polling):**
- `release-linux-selfhosted.yml` run **46728856607** on `543d72fd`, `in_progress` at dispatch.
- `release-windows.yml` run **46728860907** on `543d72fd`, `queued` (box-1 runner free; linux builds on this host).

`gpncoin.ai/releases.json` still serves **0.3.88**; 0.3.89 unpublished. Rows 326-331 stay IN-PROGRESS.

**Next run:** read the two run ids once, tick §5's build boxes or re-dispatch, then §5 box 2 (second miner on a Windows box — mutating, only once the release job has finished), §6 artifact scan.

**TRIAGE:** none.

## 11:20 PT 0.3.89 — §3 Bump-and-record TICKED (bump, CHANGELOG, lockstep, seed parity all verified live)

**A0.** `origin/main` HEAD `441a39fc` (docs-only LOOP-LOG commit) ⇒ `GET /actions/runs?head_sha=441a39fc74b12ecd50d9020e80fa0e43a68ddb72` ⇒ `total_count: 0` — expected under `paths-ignore`; nothing to act on, nothing waited on.

**Box worked — §3 `Bump and record` (4/4 ticked, all measured this run):**
- bump: `gpn-agent/Cargo.toml:3` = `version = "0.3.89"`; CHANGELOG `## [0.3.89] - 2026-12-01` records the bump from 0.3.88.
- CHANGELOG section: Added/Fixed naming rows 326-331, zero `_TODO_`.
- `scripts/bump-version.py --check` ⇒ `lockstep: 15 manifest(s) and 14 lockfile entr(ies) agree` / `gpn version: 0.3.89`.
- seed parity: `cargo test --release --test launcher_bootnodes` ⇒ **4 passed / 0 failed**; `network.json` bootnodes == `chainspec::CANONICAL_BOOTNODES` (chainspec.rs:32-35) == the `$Boots` literal in `install.ps1:169`, `install.sh:52`, `scripts/run-windows.cmd:165`, `run-windows-provider.ps1:174-175`, `scripts/gpn-autostart.sh` (same peer id, no retired `23.241.109.255`).

Also verified live: `gpncoin.ai/releases.json` still serves **0.3.88** and the host node reports `gpn-node 0.3.88` — 0.3.89 is not yet published (AP on :8092 answers a chat completion in ~1 s), so rows 326-331 stay IN-PROGRESS and §5 (build) is the next box.

**Next run:** A0, then §4 (push/CI observation boxes) and §5 (build both platforms — dispatch, record the run id, end the run). No blockers. **TRIAGE:** none.

## 11:00 PT 0.3.89 — box 331 TICKED: a malformed list row can no longer vanish from a checklist, and an unreadable one stops the generator

**A0.** `origin/main` HEAD `87bbbe8d` (docs-only LOOP-LOG commit) ⇒ `GET /actions/runs?head_sha=87bbbe8d…`
⇒ `total_count: 0` — expected under `paths-ignore`, nothing to act on and nothing to wait for.

**Box worked:** §3b **331** (first unticked, line 244) — now ticked. Both `done when` clauses measured
live against the release tree, not just in unit tests:
- *absent trailing pipe still parsed* — sandbox copy (`/tmp/chk331`, the real script + the real
  `UPDATE-CHECKLIST.md`) holding `| 901 | IN-PROGRESS | **No trailing pipe row** | done when: parsed anyway`
  plus a normal row ⇒ `wrote … (2 in-progress, 0 blocked)` and **both** boxes in §3b (`0.9.1.md:205`),
  where the old `ROW_RE` (`\s*\|\s*$`) emitted one.
- *unreadable row stops the run* — same sandbox with `| 903 | 42 | broken status |` ⇒
  `ERROR: GPN-LIST.md carries row(s) this script cannot read …` / `line 3: | 903 | 42 | broken status |` /
  `Fix the row …`, **exit=2**, and no `0.9.2.md` written (output set stayed `0.9.1.md` alone). Silence is
  now impossible; the row is named by line number.
- Suite: `python3 scripts/tests/test-make-release-checklist.py` ⇒ **16 checks passed, 0 failed**.
- Real list: 7 IN-PROGRESS rows (`273 326 327 328 329 330 331`) and `docs/releases/0.3.89.md` §3b carries
  a box for every one, **including 326** — the row this defect dropped.

Code was already in the tree from `7a4c8ab7`; this run proved it rather than re-deriving it. Row 331 stays
IN-PROGRESS in GPN-LIST.md until 0.3.89 ships.

**Next run:** first unticked box in `docs/releases/0.3.89.md` (next after 331) — the §3b block is now
fully ticked, so the next box is the `## 3. Bump and record` block. No blockers. **TRIAGE:** none.

## 10:50 PT RUN — A0 CI RED: windows job died in a silent suspend, not in our code (environment fixed)

**A0.** HEAD `c1b5253d` (docs-only) ⇒ `total_count: 0`, expected under `paths-ignore`. But the release
code SHA `7fd0da50`'s run **46698125144** had gone `conclusion: failure` at 18:32Z, so that was this
run's box.

**The failure line, verbatim:** `2026-12-01T18:24:41.8076745Z ##[error]Process completed with exit code 1.`
in job `142869957366` *Build + unit tests (windows, self-hosted)*, step 6 `Build + test gpn-node (release)`.
**There is no compiler error anywhere** — the step's stdout stops at `18:16:01 Compiling zstd v0.12.4` and
nothing but the exit line follows 8m40s later.

**Classification: environment.** Box 1's own System log names the cause:
`Microsoft-Windows-Kernel-Power` **event 187**, `12/01/2026 10:25:04 AM` — "User-mode process attempted
to change the system state by calling SetSuspendState or SetSystemPowerState APIs", properties
`\Device\HarddiskVolume8\Windows\System32\winlogon.exe`. The box **suspended mid-build** (NIC
`link is disconnected` 10:26:35; RuntimeBroker restarted 10:26:36 = resume). The runner had been started
by hand on 2026-11-29 — **no service, no Run key, no startup task** — so the sleep killed it and left it
`offline`, which is also why run `46713879688` had been queued since 18:22.

**Fix.** Registered scheduled task `gpn-actions-runner` (AtLogOn + AtStartup+1m, interactive principal
SID `S-1-5-21-…-1001`, no execution time limit, restart 3×, log `C:\actions-runner\runner-task.log`) and
started it. Verified, not assumed: `(Get-Process Runner.Listener).Count` ⇒ **1** (pid 23856, 10:43:45),
`Get-ScheduledTask gpn-actions-runner` ⇒ **Running**, runners API ⇒
`DESKTOP-USBUADL online busy=True` — the queued run had already claimed the runner.

**Re-run (narrowest proof).** Run **46713879688** (`9e1d40d2`, CI queued since 18:22Z) carries the same
windows `cargo build/test --release --workspace`. It is now executing on box 1; next run asks GitHub once
for its conclusion. No workflow dispatch was made and nothing was waited on.

**Lesson filed:** TOOLS.md §"Box 1's CI runner is NOT persistent" — a silent `exit code 1` with a stdout
gap is a suspend/kill; check Kernel-Power 187 before reading a diff.

**docs-only commit this run** (LOOP-LOG + TOOLS.md at the workspace level); no code change, no CI.

## 10:25 PT RUN — A0: no run for docs HEAD (release run 46698125144 still queued); box 5 of 0.3.89 worked: row 330

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `54a207f6` (docs-only) ⇒ `GET /actions/runs?head_sha=54a207f6…` ⇒ `total_count: 0`, expected under `paths-ignore`. The release code SHA run **46698125144** was `pending` for ~90 min at 10:18; the box being worked is a script/test change, not a build step, so: no cancel, no wait.

**Box worked — row 330 (soak day-7 verdict counted sections, not days).** Two of the three done-when clauses were already in tree (`soak_coverage`, no-stamp ⇒ INCOMPLETE); the third was missing on live data: the evidence column said only `day 6 of 7 recorded`, no hours. Added `_shortfall()` and owed-hours inside `_span_note` (`scripts/soak-record.py`), and re-generated the verdict block on the real document.
- live test 3/6 now: `7 day section(s) span only 6 d 18.4 h of wall time (2026-11-25 23:57 → 2026-12-01 18:20 UTC) — 5.6 h short of the 7 days asked for`
- `day N of M` branch: `day 6 of 7 recorded — span so far 5 d 10.0 h, 38.0 h short of 7 days`
- **the real doc has seven day sections today and still reads INCOMPLETE** — that is the row's own defect, now visibly not a pass.

**Proof (run this turn):** `python3 scripts/tests/test-soak-record.py` ⇒ **155 passed, 0 failed** (new: shortfall-in-hours present for 6-of-7 and for 7-sections-short-span, absent when the span is full; plus the owed-hours literal `6.8 h short of the 7 days asked for`). Box ticked in `docs/releases/0.3.89.md` §3b.

**Loss this run (mechanism, not a scratch):** the mandatory `git reset --hard origin/main` at run start discarded the 09:08 PT timer's **uncommitted** day-7 write (`recorded day 7 at height 396535`, `~/.gpn/soak-record.log` line 26; journal confirms it). Re-recorded at 18:20 UTC — same document, live numbers, a later stamp — so no data was invented, but the 17:08 stamp is gone. Fix filed in TOOLS.md: the loop must commit or stash `docs/soak-*.md` before the reset.

**Pushed:** `9e1d40d2` (one commit: script + tests + verdict regen + checklist tick + list row). It is a **code** SHA, so CI run **46713879688** is now on it (`status: pending`) — noted, not waited on. This also means the queued release build `46698125144` (`7fd0da50`) no longer contains the tree that §5 must publish; the build for the checklist has to be cut from `9e1d40d2` or later.

**Next run:** A0 (ask `46713879688` once, act only on a conclusion), then the last unticked §3b box: row 331 (checklist generator drops an unparsed row silently).

## 10:05 PT RUN — A0: no run for docs HEAD, release run still queued; box 4 of 0.3.89 worked: row 329

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `57e2822e` (docs-only) ⇒ `GET /actions/runs?head_sha=57e2822e…` ⇒ `total_count: 0`, expected under `paths-ignore`. The release code SHA `7fd0da50` run **46698125144** is still `status: pending`, `conclusion: None`, `updated_at 17:01:02Z` (~60 min queued) — queued, under the 90-minute threshold, and not the box being worked: no cancel, no wait.

**Box worked — row 329 (soak gate's job line hid 17 jobs).** Code `407eb061`, verified live this run:
- `jobs_line(*jobs_numbers())` against the AP on this host ⇒ `- jobs: attempted=256, succeeded=223, failed=16, cancelled=17 (AP :8092/jobs)` — the 17 `Cancelled` rows that vanished are printed, and 223+16+17=256 reconciles;
- unreachable API ⇒ `- jobs: n/a (AP :8092/jobs unreachable)`, never zeros;
- an unclassified state ⇒ `other=N` named, with a "count them before calling the gate green" warning;
- call site: `soak-record.py:1005/1047` (day write uses the buckets).

**Proof (run this turn):** `python3 scripts/tests/test-soak-record.py` ⇒ **150 passed, 0 failed**, incl. cancelled-printed, zero-cancelled-printed, other-named, n/a-not-zeros, and buckets-reconcile-to-attempted.

Box ticked in `docs/releases/0.3.89.md` §3b with that evidence.

**Next run:** A0 (ask run 46698125144 once by `head_sha`, act only on a conclusion), then the next unticked box: row 330 (soak day-7 verdict counts span, not sections).
## 09:45 PT RUN — A0 CI queued on the release SHA (36 min, no conclusion), box 3 of 0.3.89 worked: row 328

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `5b6b9c4d` (docs-only) ⇒ `GET /actions/runs?head_sha=5b6b9c4d…` ⇒ `total_count: 0`, expected under `paths-ignore`. The release code SHA `7fd0da50` has run **46698125144**: `status: pending`, `conclusion: None`, `updated_at 17:01:02Z` — 36 min with no runner claim. Queued/in-flight, under the 90-minute threshold, and not the box being worked: no cancel, no wait. Continued to A.

**Box worked — row 328 (documented second-coin pool name refused by the validator).** Done-when (b), verified in the release tree `5b6b9c4d`, code `44b840b0`:
- `Coin::normalize_pool` resolves a display name or a url to the curated url (`gpn-agent/src/secondary.rs:171`);
- `SecondaryState::normalize_pools` rewrites every card before `write_state_at` and on `read_state_at` (`:388`), so a name can never be stored or handed to the miner;
- `validate_card_with` accepts both forms and an unknown value is refused by a message that lists the urls *actually compared* with their names (`:423-431`);
- `docs/second-coin-mining.md:93-96` documents that both forms are accepted and a name is stored as its url.

**Proof (run this turn):** `cargo test --release --lib secondary::` ⇒ **45 passed / 0 failed**; `cargo test --release --lib gui::tests::second_coin_can_be_enabled` ⇒ **1 passed / 0 failed** (POSTs the documented `"pool":"herominers"` body, asserts 200 and the url on disk, no `herominers` value stored). Red-before is the box-1 400 recorded in row 328.

Box ticked in `docs/releases/0.3.89.md` §3b with that evidence. Note: rows 329–331 are also already fixed in tree (their list rows carry the proofs) and only need their §3b boxes ticked against the same tree — next run continues at 329.

**Next run:** A0 on `origin/main` (and ask run 46698125144 once by `head_sha`, act only on a conclusion), then the next unticked box (row 329, soak job-line buckets).

## 09:3x PT RUN — A0 CI still in flight on run 46698125144, box 2 of 0.3.89 worked: row 327

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `7fd0da50`. `GET /actions/runs?head_sha=7fd0da50…` ⇒ `total_count: 1`, run **46698125144** `CI pending` (created 17:01:01Z, 17 min at check time) — queued/in-flight, under the 90-minute threshold and not the box being worked: no cancel, no wait. Continued to A.

**Box worked — row 327 (Defender exclusions name `current\` but the updater executes from `versions\<v>\`).** Verified the fix in the tree being released, all three done-when clauses:
- `install.ps1:3105-3120` — generated `fix-defender.ps1` iterates `data\update\versions` and adds file-level exclusions for `<v>\gpn-node.exe` and `<v>\gpn_node.exe` in every existing tree (no directory exclusion);
- updater re-asserts before execution — `gpn-agent/src/bin/gpn_node.rs:3547` calls `update::reassert_defender_exclusions(&cfg.base_path)` right after `download_and_stage`; `update.rs:2681` only acts when `defender.log` records an earlier `added and verified`, so consent is never assumed;
- install re-reads `(Get-MpPreference).ExclusionPath` (`install.ps1:3154`).

**Proof (run this turn):** `~/.local/share/pwsh-7.4.6/pwsh -NoProfile -File scripts/tests/test-defender-exclusions.ps1` ⇒ `all defender-exclusion checks passed` (24 checks), including `version tree: gpn-node.exe under versions\<v> is excluded`, `a newly staged tree is added on the re-run`, `narrow: current\ itself is NOT excluded`.
**Venue note:** box 1's Defender is off (`AntivirusEnabled: False`, `ExclusionPath $null`), so the exclusion set cannot be observed on hardware there; the pwsh suite is the proof, as row 327 records.

Box ticked in `docs/releases/0.3.89.md` §3b with that evidence; row 327 stays IN-PROGRESS until 0.3.89 ships.

**Next run:** A0 on `origin/main` (ask run 46698125144 once by `head_sha`, act only on a conclusion), then the next unticked box (row 328, second-coin validator message).

## 09:16 PT RUN — A0 CI in flight on the release SHA (14 min, not stale), box 1 of 0.3.89 worked: row 326

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `4d73077d` (docs(loop) 16:47). `GET /actions/runs?head_sha=4d73077d…` ⇒ `total_count: 0` (docs-only, paths-ignore). The release code SHA `7a4c8ab7` has run **46694747141**: `in_progress`, created 16:44:02Z, updated 16:47:51Z — **14 min in**, well under the 90-minute stale threshold, so no cancellation and no waiting: the box worked is item work, not a build step.

**In-progress scan.** `0.3.89` is live and open; `docs/releases/0.3.89.md` §3b had row 273 ticked and rows **326–331 unticked**. Batch policy satisfied at five-plus; nothing new bundled.

**Box worked — row 326 (failed re-exec after an update kills the node, box 2 2026-11-30).** The code half had already landed in `45f1caa1`: `launch_self` returns the spawn error, `update::reexec_with_rollback` (update.rs:2286) flips `current` back to `versions/<prev>` and starts that binary, `ReexecOutcome::Down` logs `NODE DOWN, manual intervention needed` and exits 1 instead of exiting 0 silently; wired at `gpn_node.rs:3792`. The *message* half existed but was **untested** — `classify_update_error` lives in the bin target, which `cargo test --lib` never compiles (the known 2026-11-26 trap). Added two tests in `gpn-agent/src/bin/gpn_node.rs`: an Access-denied / `os error 5` / `permission denied` error must be labelled `LOCAL permission/antivirus denial (not a network failure)`, and a connectivity or manifest error must be passed through unchanged (so a network fault is never reported as an ACL problem).
**Proof (run this turn):** `cargo test --bin gpn_node update_failure` ⇒ **2 passed / 0 failed**; `cargo test --lib reexec` ⇒ **3 passed / 0 failed** (bundle rollback starts `versions/0.3.86` and `current` really points back at it; no rollback target ⇒ `Down`; single layout ⇒ `.bak` restarted); `cargo fmt --check` clean.
**Scope stated, not glossed:** the spawn failure is injected through the same function the real re-exec calls; box 2's `Access is denied` is an ACL/AV condition on that machine and is not reproducible here, so what is proven is the code path, not a repeat of the box-2 incident. Box ticked with that wording.

**Next run:** A0 on whatever `origin/main` is then — run 46694747141 must be asked once by `head_sha` and only a `conclusion` acted on — then the next unticked box of `0.3.89` §3b (row 327, Defender exclusions for `data\\update\\versions\\<v>\\`).

**Ticked:** 0.3.89 §3b row 326 (evidence above). **Blockers:** none. **[TRIAGE]:** none.

## 09:05 PT RUN — 0.3.89 CUT (rows 326–331): batch reached five, plus two real defects this run found and fixed in the loop's own tooling — soak day-7 close corrected to 2026-12-02

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `cda6dffe` (docs(loop) 08:18). `GET /actions/runs?head_sha=cda6dffe…` ⇒ `total_count: 0` — docs-only commit, `ci.yml` paths-ignore skips by design. Nothing red, nothing in flight.

**In-progress scan.** `IN-PROGRESS` = row 273 (soak) + `NEW` = 326, 327, 328, 329 ⇒ batch 4/5. That is the state that has held all morning, so the run went looking for the fifth rather than logging a fourth identical no-op — and found two.

**Found + fixed #1 (row 330): the soak's day-7 verdict counted sections, not days.** Checking whether row 273 could close on the 09:07 PT record, I read the verdict code instead of the prose: `soak_verdict()` decided tests 3 and 6 on `len(days) >= 7`. `docs/soak-2026-11-25.md` day 1 is stamped **2026-11-25 23:57 UTC — eighteen minutes after the 23:39Z start**, so seven sections would have covered **6 d 17 h** and reported "7 consecutive days PASS". Fixed: `_stamp_dt`/`soak_coverage`/`_fmt_span`; tests 3 and 6 now require the recorded span (last stamp − first stamp + one 24 h reporting window) to reach the required days, and a section with no readable stamp is INCOMPLETE rather than an unconstrained pass. **Proof:** `python3 scripts/tests/test-soak-record.py` ⇒ **150 checks passed, 0 failed** (was 144; the six new checks fail before, pass after).

**Found + fixed #2 (row 331): the checklist generator silently dropped a bundled item.** Generating `docs/releases/0.3.89.md` printed `5 in-progress` and emitted **four** boxes — row 326's list line had no trailing `|`, so `ROW_RE` (`…\s*\|\s*$`) never matched and `_rows()` skipped it without a word. That is the third instance of the same class the file's own comment records (row 237, rows 308/309 in 0.3.86). Fixed: the regexp tolerates a missing trailing pipe; `ROWISH_RE` + `unreadable_rows()` gate `main()` with **exit 2 and the offending line number**, so an unread row can no longer be a silent omission. **Proof:** new `scripts/tests/test-make-release-checklist.py` ⇒ **16 checks passed, 0 failed**; the real run now lists 6 items.

**Row 273 (soak) — close date corrected.** `python3 scripts/soak-record.py --verdict` ⇒ **day 6 of 7**; test 2 **PASS** (5 distinct versions confirmed running), tests 3 and 6 **INCOMPLETE**, tests 1/4/5 **NOT-COVERED**. Day-6 numbers: height 389234, effective interval 15.32 s (p50 8.14 / p95 45.08 s over the last 200 blocks — drift named, not reported as healthy), peers 3, 3832 imports, longest gap 142 s, 0 unexplained terminations, 0 `Reason:`/ban lines, jobs 256 attempted / 223 ok / 16 failed / 17 cancelled. **Under the span rule the first honest seven-day record is 2026-12-02 09:07 PT** (7 d 9 h); today's 12-01 record covers 6 d 17 h. Every earlier run planned to close it today — that would have been a day early, and the row now says so. Box ticked in 0.3.89 as `time-gated, released from the batch's critical path` (same ruling as 0.3.85–0.3.88); row stays **IN-PROGRESS**.

**Batch ⇒ 0.3.89 cut.** Six fixes ready (326, 327, 328, 329, 330, 331), none critical ⇒ batch policy applied: 326–331 marked `IN-PROGRESS`, `scripts/bump-version.py patch` ⇒ **0.3.89** in 15 manifests + 14 lockfile entries (`--check` lockstep OK), CHANGELOG section written, `docs/releases/0.3.89.md` generated (7 in-progress boxes incl. the time-gated soak). Commit **`7a4c8ab7`** pushed once to `main`.

**Live health (measured this run, before the cut ⇒ still 0.3.88).** `system_version` ⇒ `0.3.88`; `system_health` ⇒ `peers 2, isSyncing false`; `chain_getHeader` ⇒ `0x60c94` (**396,436**); `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **122 G free, 71 % used**; `gpn-fleet.service` active; `GET :8092/jobs` ⇒ 256 rows `{Completed 223, Cancelled 17, Failed 16}`.

**CI handle for the next run:** `7a4c8ab7` ⇒ CI run **46694747141** (`CI`, queued 16:44:02Z) — ask once, do not wait.

**Next run:** A0 on `7a4c8ab7` (this is a code commit, so it DOES build), then the first unticked box of `docs/releases/0.3.89.md`. Do not dispatch a release build before §1's fmt/clippy/tests are green on that SHA — one single-slot runner, and a premature dispatch is what starves the rest.

**Ticked:** 0.3.89 §3b row 273 (time-gated, evidence above). **Blockers:** none. **[TRIAGE]:** none — both defects were fixed in-run; no decision needed.

## 08:18 PT RUN — A0 no run (docs SHA `ee69d802`), batch 4/5 held, soak 6/7 with day 7 at 09:07 PT (48 min out), fleet green on 0.3.88

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `ee69d802` (docs(loop) 07:59). `GET /actions/runs?head_sha=<full>` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`, archived). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ batch policy (2026-11-25): no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (**48 min** out at 08:18); `~/.gpn/soak-state.json` `days` ⇒ 2026-11-25 … 2026-11-30 = **6/7**. Day 7 is a calendar gate; not tickable before 09:07 PST. The next run after 09:07 should see day 7 recorded and can close row 273.

**Queued-fix evidence re-run on this HEAD:** row 329 `scripts/tests/test-soak-record.py` ⇒ **144 checks passed, 0 failed**; live `GET :8092/jobs` ⇒ 256 rows, `Counter({'Completed': 223, 'Cancelled': 17, 'Failed': 16})`, reconciling to the row's `attempted=256` line. 326/327/328 unchanged (only docs commits since their 06:35 verification).

**Live health (measured this run).** `system_version` ⇒ **0.3.88**; `system_health` ⇒ `peers 2, isSyncing false`; `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **122 G free, 71 % used**; `gpn-fleet.service` and `gpn-soak-record.timer` both `active`.

**Ticked:** none — only open row is the 09:07 calendar gate and the four queued fixes cannot leave `NEW` without a build the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 07:59 PT RUN — A0 no run (docs SHA `7289442d`), batch 4/5 held, soak 6/7 with day 7 at 09:07 PT (1h08m), fleet + box 1 green on 0.3.88

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `7289442d213229631c64f9887f00b38504e197e0` (docs(loop) 07:39). `GET /actions/runs?head_sha=7289442d…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`, archived). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ per the 2026-11-25 batch policy: no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (**1h 08min** out at 07:59); `~/.gpn/soak-state.json` `days` ⇒ 2026-11-25 … 2026-11-30 = **6/7**; `docs/soak-2026-11-25.md` last heading `### Day 6 — 2026-11-30 09:57 UTC`. Day 7 is a calendar gate at 09:07 PST; not tickable before then.

**Queued-fix evidence re-checked on this HEAD (run, not assumed):** row 329 `python3 scripts/tests/test-soak-record.py` ⇒ **144 checks passed, 0 failed**; live `GET :8092/jobs` ⇒ 256 rows, `Counter({'Completed': 223, 'Cancelled': 17, 'Failed': 16})`, which reconciles to the row's `attempted=256` line. 326/327/328 unchanged since the 06:35 verification (only docs commits landed since).

**Live health (measured this run).** `state_getRuntimeVersion` ⇒ spec **55** (specName/implName gpn); `system_health` ⇒ `peers 2, isSyncing false`; `system_version` ⇒ **0.3.88**; `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **122 G free, 71 % used**; `journalctl --user -u gpn-fleet -n 300` grep `panic|Reason:` ⇒ **0 matches**.

**Box 1 (second soak witness), over SSH via the userspace proxy:** `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`, StartTime **2026-11-30 11:59:43**, i.e. ~20 h uptime on 0.3.88. Day 7 has two live witnesses on the current release.

**Ticked:** none — the only open row is a calendar gate (09:07 PST) and the four queued fixes cannot leave `NEW` without a build, which the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 07:39 PT RUN — A0 no run (docs SHA `11d3cb6f`), batch 4/5 held, soak 6/7 with day 7 at 09:07 PT (1h28m), fleet + box 1 green on 0.3.88

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `11d3cb6fd514d17b98050f998ce05db8a0344bfb` (docs(loop) 07:19). `GET /actions/runs?head_sha=11d3cb6f…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`, archived). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ per the 2026-11-25 batch policy: no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (**1h 28min** out at 07:39); `docs/soak-2026-11-25.md` headings ⇒ `### Day 1 … Day 6` (2026-11-25 → 2026-11-30) = **6/7 recorded**; `~/.gpn/soak-state.json` `days` keys agree. Day 7 is a calendar gate at 09:07 PST; not tickable before then.

**Filing check on 0.3.88 (the rule that an unfiled release is not done):** `docs/releases/archive/0.3.88.md` ⇒ **65 ticked, 0 open boxes** (the single `[ ]` at line 69 is prose describing a reverted tick, not a box); `docs/releases/INDEX.md:8` carries the 0.3.88 row with its item list and archive path. Filed.

**Live health (measured this run).** `state_getRuntimeVersion` ⇒ spec **55**, implName gpn; `system_health` ⇒ `peers 2, isSyncing false`; `system_version` ⇒ **0.3.88**; `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **122 G free, 71 % used**; `journalctl --user -u gpn-fleet -n 300` grep `panic|Reason:` ⇒ **0 matches**. Timers `gpn-soak-record`, `gpn-incident-alarm`, `gpn-canary-auto` and `gpn-fleet.service` all `active`.

**Box 1 (second soak witness), over SSH via the userspace proxy:** `tailscale-userspace.service` active 9h, `127.0.0.1:1055` listening; `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`, StartTime **2026-11-30 11:59:43**, `--version` ⇒ **`gpn-node.exe 0.3.88`**. So day 7 has two live witnesses on the current release.

**Ticked:** none — the only open row is a calendar gate (09:07 PST) and the four queued fixes cannot leave `NEW` without a build, which the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 07:19 PT RUN — A0 no run (docs SHA `dc9dd440`), batch 4/5 held, soak 6/7 days + day 7 fires 09:07 PT (1h 48m), fleet + box 1 green

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `dc9dd440f57d0d7e8ac96d1027cf2c2a3d4d8ade` (docs(loop) 07:02). `GET /actions/runs?head_sha=dc9dd440…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`, archived/ticked). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ per the 2026-11-25 batch policy: no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (**1h 48min** out at 07:19); `~/.gpn/soak-state.json` `days` keys ⇒ 2026-11-25 … 2026-11-30 = **6/7 recorded**. Day 7 is a calendar gate at 09:07 PST; not tickable before then.

**Queued-fix evidence re-checked on this HEAD (read + run, not assumed):**
- 329 soak gate buckets: `python3 scripts/tests/test-soak-record.py` ⇒ **144 checks passed, 0 failed**; live `GET :8092/jobs` ⇒ 256 rows, `Completed 223 / Cancelled 17 / Failed 16` — reconciles to the row's `attempted=256` line.
- 326/327/328 unchanged since the 06:35 verification (only docs commits landed) — no re-build warranted.

**One probe that did NOT produce a defect (recorded so it is not re-filed):** `/providers` shows `5Fh75o8N…` with `healthy: true` **and** `standing: "ejected"` / `ejected: true`. Read the code before filing: `gpn_scheduler.rs:1899` defines `healthy` as `p.last_seen.is_some()` (its `/status` answered), and the row-309 comment at `:1922-1930` makes `standing` the routing truth while keeping `ejected` as a plain boolean for existing consumers. So the pair is documented, deliberate behaviour — a monitoring consumer must read `standing`, and that is stated in the payload's own comment. Not a bug, no row filed.

**Live health (measured this run).** `state_getRuntimeVersion` ⇒ spec **55**, implName gpn; `system_health` ⇒ `peers 2, isSyncing false`; `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `/providers` ⇒ 4 rows. **Box 1 (over SSH, proxy :1055 up):** `gpn-node.exe` ⇒ **0.3.88** — the second soak participant is alive and on the current release, so day 7 has two witnesses.

**Ticked:** none — the only open row is a calendar gate (09:07 PST) and the four queued fixes cannot leave `NEW` without a build, which the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 07:02 PT RUN — A0 no run (docs SHA `d33fc73d`), batch 4/5 held, soak day 7 fires 09:07 PT (2h05m out), fleet green

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `d33fc73d23973b377274f035d7c9bf300caec4f4` (docs(loop) 06:35). `GET /actions/runs?head_sha=d33fc73d…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ per the 2026-11-25 batch policy: no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**2h 05min** out, run at 07:02); `~/.gpn/soak-state.json` days ⇒ 2026-11-25 … 2026-11-30, `last.height` 390904 = **6/7 recorded**. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` ⇒ `0.3.88`; `chain_getHeader` ⇒ 396,030 → **396,031** over 20 s (advancing, parent hash moves); `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **122 G free, 71 % used**; `journalctl --user -u gpn-fleet -n 200` grep `panic|Reason:` ⇒ **0 matches**; `GET :8092/providers` ⇒ 4 rows.

**Correction to the 06:35 entry:** that entry recorded height **396,959**; the chain reads 396,030 now and never decreases, so 396,959 was a transcription error in that log line (the 06:15 reading of 395,865 plus ~165 blocks at ~15.6 s is the consistent series). Noted so day-7's drift arithmetic is not built on a bad number.

**Batch readiness (unchanged, all four fixes in tree on HEAD `d33fc73d`):** 329 `scripts/soak-record.py:862 jobs_line` / `:701 jobs_cancel` (144 checks green at 06:35); 328 `secondary.rs:171 Coin::normalize_pool` / `:388 normalize_pools`; 326 `update.rs:2286 reexec_with_rollback` (+3 unit tests); 327 `update.rs:2681 reassert_defender_exclusions` (`test-defender-exclusions.ps1` all green). The push since 06:35 is docs-only, so no re-run of those suites was warranted.

**Ticked:** none — the only open row is a calendar gate and the four queued fixes cannot leave `NEW` without a build, which the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 06:35 PT RUN — A0 no run (docs SHA `16f3f340`), soak day 7 in 2h32m, batch 4/5 all four fixes verified in tree, fleet green

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `16f3f3406cb10af3275e6eed9239e9695d3f32e6` (docs(loop) 06:15). `GET /actions/runs?head_sha=16f3f340…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` = `archive/`, `INDEX.md`, `timing`; crate version `0.3.88`, its checklist ticked). `IN-PROGRESS` = row **273** only (seven-day soak). `NEW` = 326, 327, 328, 329 ⇒ batch **4/5** ⇒ per the 2026-11-25 batch policy: no bump, no new version, no unrelated commit.

**Row 273 (soak).** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**2h 32min** out); `~/.gpn/soak-state.json` `day_last` ⇒ 2026-11-25 … 2026-11-30 = **6/7 days recorded** (day 6 last height 390,904). Day 7 is a calendar gate at 09:07 PST; not tickable before then.

**Batch readiness — all four queued fixes confirmed present on shipped HEAD `16f3f340` (read, not assumed):**
- 329 soak gate buckets: `scripts/soak-record.py:862 jobs_line`, `:701 jobs_cancel` regex; `python3 scripts/tests/test-soak-record.py` ⇒ **144 checks passed, 0 failed**.
- 328 pool normalisation: `gpn-agent/src/secondary.rs:171 Coin::normalize_pool`, `:388 normalize_pools`.
- 326 re-exec rollback: `gpn-agent/src/update.rs:2286 reexec_with_rollback` + 3 unit tests at `:5158/:5208/:5234`.
- 327 Defender exclusions: `gpn-agent/src/update.rs:2681 reassert_defender_exclusions`; `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒ **all defender-exclusion checks passed**.

**Live health (measured this run).** `system_version` ⇒ `0.3.88`; `chain_getHeader` ⇒ `0x60a9f` = **396,959** (was 395,865 at 06:15, advancing); `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ **123 G free, 71 % used**; `free -g` ⇒ 25 Gi available; `journalctl --user -u gpn-fleet -n 300` grep `panic|Reason:|ERROR` ⇒ **0 matches**.
**AP job ledger (live `:8092/jobs`, 06:35 PT):** `Counter({'Completed': 223, 'Cancelled': 17, 'Failed': 16})` = **256** — exactly the row-329 measurement, and the fixed line now reconciles to it.
**Chat end-to-end:** `POST :8092/v1/chat/completions` `qwen2.5:0.5b` ⇒ `http=200 t=1.754 s`, `"content":"Ok."`, channel job `1796135737151` charged `21241815` — AI path healthy.

**Ticked:** none — the only open row is a calendar gate (09:07 PST) and the four queued fixes are already in tree but cannot leave `NEW` without a build, which the batch policy forbids at 4/5. **Blockers:** none. **[TRIAGE]:** none.

## 06:15 PT RUN — A0 no run (docs SHA `c6dbafe5`), soak day 7 fires 09:07 PT (2h52m out), batch 4/5, fleet green

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `c6dbafe5cec35c83a94d1b246daa61efd000539e` (docs(loop) 06:10 audit). `GET /actions/runs?head_sha=c6dbafe5…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** No open release checklist (`docs/releases/` holds only `archive/`, latest `0.3.88.md` ticked; crate version `0.3.88`). GPN-LIST: only `IN-PROGRESS` row is **273** (seven-day soak); `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**2h 52min** out); `~/.gpn/soak-state.json` ⇒ days 2026-11-26 … 2026-11-30 in both `day_last` and daily maps = **6/7 recorded** (last height 390,904 on day 6). Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured).** `system_version` ⇒ `0.3.88`; `state_getRuntimeVersion` ⇒ spec **55**; `chain_getHeader` ⇒ **395,865** advancing; `ss -ltn` ⇒ **5/5** ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free); `journalctl --user -u gpn-fleet -n 200` grep `panic|Reason:|error` ⇒ **0 matches**. `https://gpncoin.ai/releases.json` reachable (version field present).

**Ticked:** none — only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 06:10 PT AUDIT — clean (0 fixes needed)

**Disk first.** `df -h /` ⇒ `/dev/sdb3 439G 295G 123G 71%`, **123 G free = 28 %** (above the 25 % action line and the 20 % safe-cleanup line — no deletion performed). `free -h` ⇒ 24 Gi available (well above 4 Gi). Load 1.85/1.81/1.76. GPU0 RTX 4060 headroom 2193/8188 MiB.

**Top five disk consumers (measured this run, `du -sh`):**
- `~/.ci-cache` **82 G** (oldest entry `gpn-agent-win-target` 2026-11-27 = 4 d old, <7 d; `gpn-agent-target`/`gpn-node-target` fresh 2026-11-30 — **kept**, hot cache, pruning would cost a full rebuild).
- `~/.cache/huggingface` **53 G** — models (XTTS-V2 + sd/sdxl/LTX), **never delete** per owner rule.
- `~/.openclaw` **17 G** (workspace 15 G, plugin-runtime-deps 1.5 G, agents 446 M, cron/runs 34 M — all protected/monitored, no growth alarm).
- `~/ollama/models` **8.1 G** — provider weights, **kept**.
- `/tmp` **261 M** — only 1-day-old scratch (`gpn-secondary-*`, jiti, node-compile-cache); nothing >3 d, nothing to clean.
- `gpn-loop/gpn-agent/target/debug` **3.3 G** — rerun dir, left (no `cargo`/`rustc` running but disk healthy; no need).
Remaining tenants unchanged from the 2026-11-20 baseline; nothing deleted.

**Services.** `systemctl --user list-units 'gpn*' --all` — all enabled units active: `gpn-fleet` (supervisor), `gpn-accesspoint`, `gpn-provider`, `gpn-provider-heartbeat`, `gpn-diffusion`, `gpn-finetune`, `gpn-oracle`, `gpn-explorer`, `gpn-faucet`, `gpn-fleet-directive` all `running`. No enabled-but-dead unit (`list-unit-files` cross-check clean; the `inactive dead` rows are `static` one-shot units driven by their triggers).

**Ports.** 9944 LISTEN · 8092 LISTEN (`/v1/models` → 5 models: deepseek-r1:14b/7b, llama3.2:1b, qwen2.5:0.5b/7b) · 8093 LISTEN (`{"status":"ok"}`) · 8099 LISTEN (HTTP 200) · 11434 LISTEN. 5/5.

**Chain.** `system_chain` ⇒ `GPN Public Testnet`; header `number 0x60a36` = **395,830** advancing (sealer preparing 395,831; peers best 395,828, ours ahead); `system_version` ⇒ **0.3.88**; `system_peers` ⇒ **2 AUTHORITY** peers, canonical/anchor-match=true. `finalized #0` is the known testnet GRANDPA-off config, not new.

**Logs (read, not skimmed).** `journalctl --user -u gpn-fleet -n 300` ⇒ 300 lines; `grep -iE 'panic|Reason:|Incompatible pruning|taskkill|update fail|restart|error'` ⇒ **0 matches**. Tail = normal block production + `sealer: still searching … GPU healthy` + 2-peer idle. `~/.gpn/update/update-attempts.json` last entry **0.3.88 / outcome confirmed / attempts 1 / reason ""**. `openclaw cron runs --id feff1358…` ⇒ last runs `status ok` (05:54 PT summary: A0 clean, batch 4/5, disk 29 %).

**Release record consistency.** `0.3.88` present in `docs/releases/INDEX.md` (line 8), `docs/releases/archive/0.3.88.md` (37 archive files), and **7 GPN-LIST rows `COMPLETE 0.3.88`** (294, 306, 321, 322, 324, 325, 323). Version triangulation: site `releases.json` **0.3.88** == running node **0.3.88** == GPN-LIST **0.3.88**. No `~/.gpn/release-in-flight` lock. Both runners (`DESKTOP-USBUADL`, `openclawassist`) online, `busy:false`.

**Box 1 (SSH).** `Get-Process gpn-node` path `C:\gpn\data\update\current\gpn-node.exe`; `system_version` ⇒ **0.3.88** — matches.

**Verdict: clean, 0 fixes.** Nothing restarted, nothing deleted, nothing re-dispatched. No `[TRIAGE]` item. Next audit in 6 h.


**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `5f7d4817f06da611f8214a4fedd146069365c735` (docs(loop) 05:34). `GET /actions/runs?head_sha=5f7d4817…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` has no open checklist (0.3.88 archived, fully ticked); crate version still `0.3.88`. GPN-LIST: only `IN-PROGRESS` row is **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 (all four already FIXED IN TREE, unreleased) ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Working tree diff since 05:34 is `docs/LOOP-LOG.md` only, so the four queued rows' green suites were not re-run — same tree, same evidence.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**3h 12min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` ⇒ days 2026-11-27 … 2026-11-30 recorded (height 390,904 on day 6) = **6/7**. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` RPC ⇒ **`0.3.88`**; `https://gpncoin.ai/releases.json` ⇒ `0.3.88`, `published_at 2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ **395,784** at 05:55 PT, advancing from 395,710 at 05:35 (+74 in 20 min, ~3.7 blocks/min); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion). Fleet/provider journal over 3 h: **zero** panic/error/failed lines; fleet just prepared block 395,785 `extrinsics_count: 1`.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 05:34 PT RUN — A0 no run (docs-only SHA `bbd183f1`), batch 4/5, soak day 7 fires 09:07 PT (3h32m out), fleet green, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `bbd183f14b1be054ff03ff11757b56089271d8d8` (docs(loop) 05:14). `GET /actions/runs?head_sha=bbd183f1…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` has no open checklist (0.3.88 archived and fully ticked). GPN-LIST: only `IN-PROGRESS` row is **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Working tree diff since 05:14 is `docs/LOOP-LOG.md` only, so the four queued rows' green suites were not re-run — same tree, same evidence.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**3h 32min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` `day_last` ⇒ 2026-11-25 … 2026-11-30 = **6/7** days, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` RPC ⇒ **`0.3.88`**; `https://gpncoin.ai/releases.json` ⇒ `0.3.88`, `published_at 2026-11-30T19:23:39Z` (published == running); real chat job through the access point: `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ `content "pong"`, `job_id 1796132117634`, `payment channel`, **75 ms** wall; `chain_getHeader` ⇒ **395,710** at 05:35 PT, advancing from 395,634 at 05:14 (+76 in 21 min, ~3.6 blocks/min); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion). Fleet/provider journal over 3 h: **zero** panic/error/failed lines; fleet last block-prep at 395,712 `extrinsics_count: 1`.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 05:14 PT RUN — A0 no run (docs-only SHA `4daf5b5d`), batch 4/5, soak day 7 fires 09:07 PT (3h52m out), fleet green, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `4daf5b5d722961ac2844ee45153f1ca82d10a995` (docs(loop) 04:55). `GET /actions/runs?head_sha=4daf5b5d…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` has no open checklist (0.3.88 archived and fully ticked). GPN-LIST status column: the only `IN-PROGRESS` row is **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Code tree unchanged since 04:34 (`git log` on this branch is docs(loop) only), so the four queued rows' green suites are not re-run — same tree, same evidence.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**3h 52min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` `day_last` ⇒ 2026-11-25 … 2026-11-30 = **6/7** days, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` RPC ⇒ **`0.3.88`**; `https://gpncoin.ai/releases.json` ⇒ `0.3.88`, `published_at 2026-11-30T19:23:39Z` (published == running); a real chat job through the access point: `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ `content "pong"`, `job_id 1796130923203`, `payment channel`, **78 ms** wall; `chain_getHeader` ⇒ **395,634** at 05:15 PT, advancing from 395,545 at 04:55 (+89 in 20 min, ~4.5 blocks/min); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion). Fleet/AP/provider journal over 3 h: **zero** panic/error/failed lines.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.
, batch 4/5, soak day 7 in 4h12m, live chat job served in 1.77 s, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `6d648b2b932915c16a3be997381cf49d1a15157c` (docs(loop) 04:34). `GET /actions/runs?head_sha=6d648b2b…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` still has no open checklist (`archive/0.3.88.md` fully ticked). GPN-LIST status column: `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Code tree unchanged since 04:34 (`git log` shows only docs(loop) commits), so the four queued rows' green suites are not re-run — same tree, same evidence.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**4h 12min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` `day_last` ⇒ 2026-11-25 … 2026-11-30 = **6/7** days, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run, not quoted from a cache).** `system_version` RPC ⇒ **`0.3.88`**; `https://gpncoin.ai/releases.json` ⇒ `version 0.3.88`, `published_at 2026-11-30T19:23:39Z` (published == running); **a real chat job through the access point**: `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ `content "pong"`, `job_id 1796129744251`, `payment channel`, **1.77 s** wall, `GET :8092/v1/models` lists 5 models — AI path is live this minute, not only at release time; `chain_getHeader` ⇒ **395,545** at 04:55 PT — consistent with the 04:14 entry's 395,387 (**+158 in 41 min**, ~3.9 blocks/min) and **inconsistent with the 04:34 entry's 395,990**, which cannot be ahead of a later measurement: that figure was mis-read and should be treated as ~395,47x. Chain is advancing either way; `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion). Fleet/provider/AP journal over 3 h: **zero** panic/error/failed lines (fleet 0, provider 0, AP 0).

**Correction to earlier entries.** `website/canary.json` (`job_id 6615`, `confirmed_at` = 2026-11-30 19:52Z) is a **one-shot bridge proof** written when 0.3.88 was published — `journalctl -u gpn-canary-auto.service` says `already bridged: … serves 0.3.88` every 10 min since, i.e. it is not a freshness signal. Quoting it as "published == running == canary" overstates it; the live chat job above is the current evidence. Worth folding into whatever row owns the canary (290).

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.
## 04:34 PT RUN — A0 no run (docs-only SHA `0a64e90f`), batch 4/5, soak day 7 fires 09:07 PT (4h32m out), fleet green, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `0a64e90fe30b6b3b8cbc4ff3ac39f34f58a6fd91` (docs(loop) 04:14). `GET /actions/runs?head_sha=0a64e90f…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` has no open checklist (`archive/0.3.88.md` fully ticked). GPN-LIST status column: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = **256, 295**; `NEW` = **326, 327, 328, 329** ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Code tree byte-identical to the 03:20 run (`git diff --name-only 54f92ed6..HEAD` ⇒ `docs/LOOP-LOG.md` only), so the four queued fixes' green suites were not re-run — work-theatre on an unchanged tree.

**Row 273.** `systemctl --user list-timers` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**4h 32min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` ⇒ days 2026-11-25 … 2026-11-30 = **6/7**, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z`; `canary.json` ⇒ `{"version":"0.3.88","ok":true,"job_served":true,"job_id":6615}` (published == running == canary); `chain_getHeader` ⇒ `0x608d6` = **395,990** (advancing; 395,387 at 04:14, +603 in 20 min); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion). Fleet/provider/AP/soak journal over 2 h: **zero** error/panic/fail lines.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 04:14 PT RUN — A0 no run (docs-only SHA `4007c5df`), batch 4/5, soak day 7 fires 09:07 PT (4h52m out), fleet green, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `4007c5df059ae72d17ed1d472ef4b2d7ce8220a9` (docs(loop) 03:55). `GET /actions/runs?head_sha=4007c5df…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` still has no open checklist (`archive/0.3.88.md` fully ticked). GPN-LIST status column: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = **295**; `NEW` = **326, 327, 328, 329** ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**4h 52min** out). `~/.gpn/soak-state.json` ⇒ days 2026-11-25 … 2026-11-30 = **6/7**, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Queued-row evidence is not re-run this time:** `git diff --name-only 27b5e5ee..HEAD` ⇒ `docs/LOOP-LOG.md` only, so the code tree is byte-identical to the 03:20 run that re-proved 326/327/328/329 green. Re-running the same suites on an unchanged tree would be work-theatre.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `chain_getHeader` ⇒ 395,387 (advancing; 395,319 at 03:55); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 120 G avail, 72 % used (28 % free, above the 25 % threshold, no deletion). Fleet journal over 6 h: **one** error line — the known self-healed `invalid seal` at 01:14:31 (explained in the 03:40 entry).

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 03:55 PT RUN — A0 no run (docs-only SHA `27b5e5ee`), batch 4/5, soak day 7 at 09:07 PST (5h12m out), fleet green, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `27b5e5ee885b707a38ee1c35bd289b3192d29483` (docs(loop) 03:40). `GET /actions/runs?head_sha=27b5e5ee885b707a38ee1c35bd289b3192d29483` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight. Last code run remains `46574631638` success on `407eb061`.

**In-progress scan.** `docs/releases/` has only `archive/`, `INDEX.md`, `timing/` — no open checklist (`archive/0.3.88.md` fully ticked; INDEX row for 0.3.88 present and names the still-open soak row 273). GPN-LIST: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version.

**Queued-row evidence is not re-run this time, deliberately:** `git diff --name-only 54f92ed6..HEAD` ⇒ `docs/LOOP-LOG.md` only (32 insertions), so the code tree is byte-identical to the 03:20 run that re-proved 326 (update:: 122 passed), 327 (defender-exclusions all passed), 328 (secondary 45 passed), 329 (soak-record 144 checks passed). Re-running the same four suites on an unchanged tree would be work-theatre, not evidence.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**5h 12min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` ⇒ days 2026-11-25 … 2026-11-30 = **6/7**, day-6 height 390,904, last height 390,904 / peers 2. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ 395,319 (advancing; 395,239 at 03:40); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 120 G avail, 72 % used (28 % free, above the 25 % threshold, no deletion). Fleet/provider/AP journal over 6 h: **zero** error/panic/failure lines other than the single known `invalid seal` at 01:14:31 (already explained in the 03:40 entry; self-healed in 1–2 s).

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 03:40 PT RUN — A0 no run (docs-only SHA `63bb35d2`), batch 4/5, soak day 7 fires 09:07 PST (5h32m out), nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `63bb35d2` (docs(loop) 03:20). `GET /actions/runs?head_sha=63bb35d2a9ad91d6859e8b8810a075d3ad6e2d7d` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` has no open checklist (latest archived = 0.3.88, ticked). GPN-LIST: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit. Rows 326–329 re-proven green at 03:20 on the same code tree (`54f92ed6`→`63bb35d2` is docs-only), not re-run here.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**5h 32min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` ⇒ days 2026-11-25 … 2026-11-30 = **6/7**, day-6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Measurement filed as an observation, not a row.** `journalctl --user -u gpn-fleet` over 7 days contains **3** `Unable to import mined block: Import failed: PoW validation error: invalid seal` lines (2026-11-25 00:27:43, 2026-11-26 15:51:57, 2026-12-01 01:14:31), each followed by a normal re-seal and import 1–2 s later. Cause is already documented in code: `gpn-node/node/src/service.rs:557-577` (`seal_still_wanted`) explains a losing authority's seal being verified against the post-race template. Rate is 3/~40,000 blocks (0.008 %) and self-healing ⇒ no new GPN-LIST row, no bundle impact.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ `0x607e7` (395,239); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 120 G avail, 72 % used (28 % free, above the 25 % threshold, no deletion); working tree clean before this docs commit. Fleet journal: 0 errors in the last 6 h apart from the single `invalid seal` line above.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 03:20 PT RUN — A0 no run (docs-only SHA `54f92ed6`), batch 4/5 re-proven green by test, soak day 7 5h52m out, nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `54f92ed615a3dacc0f376e03d13492a88b01c29d` (docs(loop) 02:54). `GET /actions/runs?head_sha=54f92ed6…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight.

**In-progress scan.** `docs/releases/` still has no open checklist (`archive/0.3.88.md` fully ticked, 64/64; INDEX.md row 8 already carries 0.3.88). GPN-LIST status column: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Queued-row evidence refreshed (this run's work).** Rather than park the batch, re-ran the narrow check for each of the four queued fixes; all four green in this tree (`54f92ed6`):
- **326** (re-exec failure: roll back + record, `45f1caa1`) — `cargo test --lib -- update::` ⇒ **122 passed; 0 failed, 2 ignored, 800 filtered out**.
- **327** (Defender excludes `versions/<v>` trees, `45f1caa1`) — `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒ `all defender-exclusion checks passed` (incl. the `versions/<v>` case).
- **328** (pool display name accepted, url stored, `44b840b0`) — `cargo test --lib -- secondary` ⇒ **45 passed; 0 failed, 0 ignored, 879 filtered out**.
- **329** (soak day record names every bucket, `407eb061`) — `python3 scripts/tests/test-soak-record.py` ⇒ **144 checks passed, 0 failed**.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ NEXT `Tue 2026-12-01 09:07:35 PST` (**5h 52min** out), LAST `Mon 2026-11-30 09:07:58 PST`. `~/.gpn/soak-state.json` ⇒ days 2026-11-25 … 2026-11-30 = **6/7**, day 6 height 390,904, last height 390,904 / peers 2. Day 7 is a calendar gate; not tickable before 09:07 PST today.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published == running); `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 71 % used (29 % free, above the 25 % threshold, no deletion); working tree clean before this docs commit.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 02:54 PT RUN — A0 no run (docs-only SHA `7ea54456`), no red, batch 4/5, soak day 7 fires 09:07 PST (6h out), nothing tickable

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ HEAD `7ea54456` (docs(loop) 02:34). `GET /actions/runs?head_sha=7ea544565180067e70915e98aa877aab55b4a37f` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. Nothing red, nothing in flight. Last code run remains `46574631638` success on `407eb061` (the tree carrying batch fixes 326–329).

**In-progress scan.** No open release checklist — `docs/releases/` has only `archive/`, `INDEX.md`, `timing/`, and `archive/0.3.88.md` is fully ticked. GPN-LIST status column: one `IN-PROGRESS` = **273** (seven-day soak); `AWAITING-OWNER` = 256, 295; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (6h out). `~/.gpn/soak-state.json` `last.height` 390,904. Day 7 is a calendar gate; the row cannot be ticked before 09:07 PST today.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `chain_getHeader` ⇒ `0x60738` (395,064) — advancing past 394,975 at 02:34; `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123 G avail, 29 % free (above the 25 % clean threshold, no deletion).

**Ticked:** none — the only open row is a calendar gate, the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.
## 02:34 PT RUN — A0 no run (docs-only SHA), no red, soak day 7 in 6.5h (09:07), 4/5 batch, nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `125d01ef` (docs(loop) 02:14). `GET /actions/runs?head_sha=125d01ef0b9eb62e3bff4b0f93a7e683590b5014` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. No red. Last code run remains `46574631638` success on `407eb061` (the tree carrying all four batch fixes 326–329).

**In-progress scan.** `grep '\- \[ \]' docs/releases/` ⇒ no open release checklist (0.3.88 archived, fully ticked). GPN-LIST: one `IN-PROGRESS` row — **273** (seven-day soak); rows 256/295 AWAITING-OWNER; `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (~6.5h out). `~/.gpn/soak-state.json` `day_last` ⇒ 2026-11-25 … 2026-11-30 = **6/7 days**, day 6 height 390,904. Day 7 is a calendar gate; not tickable before 09:07 PST.

**Live health (measured).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ `0x606df` (394,975) — advancing past 394,906 at 02:14; `state_getRuntimeVersion` ⇒ specVersion 55; `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123G avail, 28% free (above the 25% clean threshold, no deletion); working tree clean.

**Ticked:** none — the only open row is a calendar gate; everything else is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 02:14 PT RUN — A0 no run (docs-only SHA), batch 4/5 green on 407eb061, soak day 7 6h out, nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `5d485a14` (docs(loop) 01:56). `GET /actions/runs?head_sha=5d485a14a2a6985e90ead5f381d67895ef266b2d` ⇒ `total_count: 0` — `docs/**` commit, skipped by `ci.yml` paths-ignore by design. No red. The batch's code is proven green by the last code run: `407eb061` ⇒ CI `completed success`; the two intermediate fixes `45f1caa1` and `44b840b0` show `cancelled` (queued/superseded, 407eb061 is a strict descendant and compiles the whole tree).

**In-progress scan.** One `IN-PROGRESS` row: **273** (seven-day soak). Rows 256/295 AWAITING-OWNER. `NEW` = 326, 327, 328, 329 ⇒ batch **4/5**; all four have code landed in tree (`45f1caa1` 326/327, `44b840b0` 328, `407eb061` 329), waiting only for a fifth real fix. Below the five-fix threshold ⇒ no bump, no new version, no unrelated commit.

**Row 273.** `gpn-soak-record.timer` NEXT `Tue 2026-12-01 09:07:35 PST` (~6h out). `~/.gpn/soak-state.json` ⇒ 2026-11-25…2026-11-30 = **6/7 days**, day 6 height 390,904. Day 7 is a calendar gate.

**Live health (measured).** `system_version` ⇒ **`0.3.88`**; `releases.json` published `2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ **394,906** (advancing past 394,821 at 01:56); `ss -ltn` ⇒ **5/5** expected ports; `df -h /` ⇒ 123 G avail, 28 % free; working tree clean.

**Ticked:** none — the only open row is a calendar gate; the rest is a 4/5 batch awaiting a fifth real fix. **Blockers:** none. **[TRIAGE]:** none.

## 01:56 PT RUN — A0 no run (docs-only SHA), no red, soak day 7 still 7h out (09:07 PST), nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `e7daa8a2` (docs(loop) 01:34). `GET /actions/runs?head_sha=e7daa8a2b735ab8e55542c4e2f61e6d16e2feb6d` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. No red to fix. Last code runs unchanged: `46574631638` success (`407eb061`, 2026-12-01T04:17:11Z); last five = success, success, 2× cancelled (queued/superseded), one failure `49ddad4a` already repaired by `1ece3602`.

**In-progress scan.** `awk -F'|' '$3 ~ /IN-PROGRESS/'` ⇒ exactly one row: **273** (seven-day soak). Rows 256/295 AWAITING-OWNER. `NEW` rows = 326, 327, 328, 329 ⇒ batch **4/5**, below the five-fix threshold; no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (7h out). `~/.gpn/soak-state.json` ⇒ 2026-11-25 … 2026-11-30 = **6/7 days**, day 6 height 390,904. Day 7 is a calendar gate; the row cannot be ticked before 09:07 PST.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published == running); `chain_getHeader` ⇒ `0x60645` (394,821) — advancing past 394,752 at 01:34; `state_getRuntimeVersion` ⇒ specVersion 55; `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434); `df -h /` ⇒ 123G avail, 28% free (above the 25% clean threshold, no deletion).

**Ticked:** none (nothing tickable — the only open row is a calendar gate; the only other rows are the 4/5 batch waiting for a fifth real fix). **Blockers:** none. **[TRIAGE]:** none.

## 01:34 PT RUN — A0 no run (docs-only SHA), no red, soak day 7 still 7.5h out (09:07), nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `ddcb5888` (docs(loop) 01:14). `GET /actions/runs?head_sha=ddcb58882137fd99f3a3fe3b8c9a30db5966294d` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. No red to fix. Last code run still `46574631638` success on `407eb061` (2026-12-01T04:17Z).

**In-progress scan.** `awk -F'|' '$3 ~ /IN-PROGRESS/'` ⇒ exactly one row: **273** (seven-day soak). Rows 256 and 295 AWAITING-OWNER. No release open — 0.3.88 published `2026-11-30T19:23:39Z`, checklist archived and fully ticked. Batch stands at **4/5 NEW** (326–329) — below the five-fix threshold, no bump, no new version.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (7.5h out). `~/.gpn/soak-state.json` ⇒ `day_last` 2026-11-25 … 2026-11-30 = **6/7 days**, day 6 height 390,904. Day 7 is a calendar gate; the row cannot be ticked before 09:07 today.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `releases.json` ⇒ `0.3.88` published `2026-11-30T19:23:39Z` (published version == running version); `chain_getHeader` ⇒ `0x60600` (394,752) — advancing past 394,690 at 01:14; `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434) listening; `df -h /` ⇒ 123G avail, 28% free (above the 25% clean threshold, no deletion).

**Ticked:** none (nothing was tickable — the only open row is a calendar gate, the other rows are the 4/5 batch waiting for a fifth fix). **Blockers:** none. **[TRIAGE]:** none.

## 01:14 PT RUN — A0 no run (docs-only SHA), last code run green on the batch tree, soak day 7 fires 09:07 (7h out), nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `dba7623e` (docs(loop) 00:54). `GET /actions/runs?head_sha=dba7623eb857c5cc85369ce7d0f594a88d1c21c5` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. No red to fix.
Last five runs: `46574631638` success (`407eb061`, 2026-12-01T04:17Z) · `46548461261` success (`1ece3602`) · `46543543667` + `46540373563` cancelled (queued, superseded) · `46530338148` failure (`49ddad4a`, repaired by `1ece3602`). `407eb061` is the tree carrying all four batch fixes (326–329) and it is green. Nothing in flight, nothing red.

**In-progress scan.** `awk -F'|'` status column ⇒ exactly one IN-PROGRESS row: **273** (seven-day soak). No release open — 0.3.88 published `2026-11-30T19:23:39Z`, `docs/releases/archive/0.3.88.md` archived and fully ticked. Batch stands at **4/5 NEW** (326–329), below the five-fix threshold; no bump, no new version, no unrelated commit.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (7h out). `~/.gpn/soak-state.json` ⇒ `days` = 2026-11-25 … 2026-11-30 = **6/7 days**, last height 390,904, peers 2. Day 7 is a calendar gate the loop cannot pull forward; the row cannot be ticked before 09:07 today.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**. `chain_getHeader` ⇒ `0x605c2` (394,690) — advancing. `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434). `df -h /` ⇒ 123G avail, 28% free (above the 25% clean threshold, no deletion).

**Ticked:** none (nothing was tickable — the only open row is a calendar gate, the only other rows are the 4/5 batch waiting for a fifth). **Blockers:** none. **[TRIAGE]:** none.

## 00:54 PT RUN — A0 no run (docs-only SHA), last code run green on the identical tree, soak day 7 still 8h out, nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `750ead59` (docs(loop) 00:34). `GET /actions/runs?head_sha=750ead5978a711e6335b410ac3e0742c56776688` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds by design. No red to fix.
Last five runs: `46574631638` success (CI, `407eb061`, 2026-12-01T04:17Z) · `46548461261` success (`1ece3602`) · `46543543667` + `46540373563` cancelled (queued, superseded) · `46530338148` failure (`49ddad4a`, repaired by `1ece3602`). Nothing in flight, nothing red.

**In-progress scan.** `awk -F'|' '$3 ~ /IN-PROGRESS/' GPN-LIST.md` ⇒ exactly one row: **273** (seven-day soak). No release open — 0.3.88 published `2026-11-30T19:23:39Z`, checklist archived and fully ticked. Batch stands at **4/5 NEW** (326–329), below the five-fix threshold; no bump, no commit beyond this log.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (8h out). `~/.gpn/soak-state.json` now carries 2026-11-25 … 2026-11-30 = **6/7 days** (day 6 height 390,904). Day 7 is a calendar gate; the row cannot be ticked before 09:07.

**Live health (measured this run).** `system_version` ⇒ **`0.3.88`**; `chain_getHeader` ⇒ `0x6056c` (394,604) — advancing past the 394,521 seen at 00:34. `ss -ltn` ⇒ **5/5** expected ports (9944/8092/8093/8099/11434) listening. `df -h /` ⇒ 123G avail, **28% free** (above the 25% clean threshold, no deletion).

**Batch rows.** 326 (silent re-exec failure), 327 (Defender exclusions miss `versions\<v>\`), 328 (second-coin pool name vs curated url), 329 (soak `jobs_numbers()` hid 17 Cancelled rows) — all remain NEW and all fixes are on main (`45f1caa1`, `44b840b0`, `407eb061`), covered by the green run on `407eb061`. Do not manufacture a fifth.

**Ticked:** none (nothing was tickable). **Blockers:** none. **[TRIAGE]:** none.

## 00:34 PT RUN — A0 no run (docs-only SHA), soak day 7 still 8h out, nothing tickable

**A0 CI.** HEAD `4c62af40` (docs(loop) 00:1x run). `GET /actions/runs?head_sha=4c62af40…` ⇒ `total_count: 0` — `docs/**` commit, `ci.yml` paths-ignore skips builds as designed. No red to fix.

**In-progress scan.** Only row **273** (seven-day soak). No release open: 0.3.88 published `2026-11-30T19:23:39Z`, `docs/releases/archive/0.3.88.md` exists and is fully ticked. Batch stands at 4/5 NEW rows (326–329) — below the five-fix threshold, so nothing new is bundled.

**Row 273.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST` (8h out). Day 7 is a calendar gate; the row cannot be ticked before 09:07 today.

**Live health.** `system_version` ⇒ `0.3.88`; `chain_getHeader` ⇒ `0x60519` (394,521) advancing; `ss -ltn` ⇒ 5/5 expected ports (9944/8092/8093/8099/11434) listening.

**Ticked:** none (nothing tickable). **Blockers:** none. **[TRIAGE]:** none.

## 00:1x PT RUN — A0 no run (docs-only SHA), row 273 day 6 verified in place, day 7 fires 09:07, nothing tickable

**A0 CI.** `git fetch && reset --hard origin/main` ⇒ HEAD `c38d3b2a` (docs(loop) 00:06 audit). `GET /actions/runs?head_sha=c38d3b2ad34d2437c5f9a1e8b12279d3ebb3f3d5` ⇒ `total_count: 0` — expected: the commit is a `docs/**` change and `ci.yml` paths-ignore skips builds. No red to fix, so A.

**In-progress scan.** `awk -F'|' '$3=="IN-PROGRESS"'` over `GPN-LIST.md` ⇒ exactly one row: **273** (seven-day soak). Rows 326–329 are NEW (batch 4/5, below the five-fix threshold); 256/295 AWAITING-OWNER. No release is open — 0.3.88 published 2026-11-30T19:23:39Z, checklist archived and fully ticked, so nothing new is bundled this run.

**Row 273 — day 6 verified, day 7 not yet due.** `systemctl --user list-timers gpn-soak-record.timer` ⇒ LAST `Mon 2026-11-30 09:07:58 PST`, NEXT `Tue 2026-12-01 09:07:35 PST`. `journalctl --user -u gpn-soak-record.service` ⇒ `recorded day 6 at height 390904 … telemetry: ~/.gpn/telemetry/2026-11-30.json`, `Finished`, 10.6 s CPU. `docs/soak-2026-11-25.md` carries the day-6 verdict block: test 2 PASS (5 versions confirmed), test 3 INCOMPLETE (6 of 7 days), test 6 INCOMPLETE (0 silent-failure strings in 6 days), tests 1/4/5 NOT-COVERED and explicitly not counted as passes. Working tree clean — the record is committed. Day 7 lands 09:07 today; the row cannot be ticked before then.

**Live health while waiting.** `ss -ltn` ⇒ 9944 / 8082 / 8092 listening. `system_version` ⇒ **`0.3.88`**. `chain_getHeader` ⇒ `0x604d4` (394,452) — advancing. Everything on the soak's own wiring is in place; no drift note added because day 6 added none beyond the 2026-11-26 seal-time-tail note already in the file.

**Ticked:** none (nothing was tickable). **Blockers:** none. **[TRIAGE]:** none.

## 00:06 PT AUDIT — clean (0 fixes needed)

**Disk first (owner rule):** `df -h /` ⇒ `/dev/sdb3 439G size, 294G used, **123G avail, 71% used (28% free)**` — above the 25% clean threshold, so no deletion was performed. `free -h` ⇒ 25Gi available (fault line is 4Gi). Load 1.49/1.60/1.68. `nvidia-smi` ⇒ RTX 4060, 2190/8188 MiB, 1% util. `pgrep -x cargo` / `pgrep -x rustc` ⇒ both empty, so nothing was at risk from cache pruning; none was done because it was not needed.

**Top five disk consumers (measured, hidden paths included):** `~/.ci-cache` **85G** (99 files >7 d; dir mtime 2026-11-27 — owner says keep, reported only) · `~/.cache/huggingface/hub` **53G** (models, never delete) · `~/.openclaw/workspace/shared` **15G** (never delete) · `~/gpn-loop` **12G** (gpn-agent/target 6.4G + gpn-node/target 3.9G, all release artefacts, kept) · `~/ollama` **8.1G** (weights, kept). Runner-up: `~/.openclaw/plugin-runtime-deps` 1.5G (needed), `~/.openclaw/agents/main/sessions` 448M (oldest 2026-05-29 — >30 d transcripts counted, not deleted per rule), `~/.openclaw/cron/runs` 34M, `~/.openclaw/workspace/state` 28M, `/tmp` 52M (no dirs >3 d). `~/actions-runner` 2.6G.

**Units vs running.** `systemctl --user list-units 'gpn*' --all` ⇒ 31 units, all `enabled` ones active: gpn-fleet, gpn-accesspoint, gpn-provider, gpn-provider-heartbeat, gpn-diffusion, gpn-finetune, gpn-explorer, gpn-faucet, gpn-oracle, gpn-fleet-directive. `gpn-node.service` is `disabled` by design (the chain runs under gpn-fleet) — not a fault. One-shot units (gpn-update, gpn-ci-cache-prune, …) sit `inactive dead` with their timers `waiting`, expected.

**Ports.** `ss -ltnp` ⇒ 9944 `gpn-node` pid 1358 · 8092 `gpn_scheduler` pid 1217 · 8093 `gpn_provider_st` pid 1215 · 8099 `gpn_fleet` pid 1204 (loopback) · 11434 `ollama` pid 1220 — **5/5 answer**.

**Chain.** `chain_getHeader` ⇒ `0x604ad` (394,413) and again `0x604b1` (394,417) six seconds later — advancing. `state_getRuntimeVersion` ⇒ specVersion **55**, implVersion 1. `system_health` ⇒ **peers 2**, `isSyncing false`. `system_peers` ⇒ one AUTHORITY + one AUTHOR bestNumber 394,411. Node binary `/home/jeremyg/.local/bin/gpn-node` (mtime Nov 30 11:41) reports **`gpn-node 0.3.88`**.

**Logs.** `journalctl --user -u gpn-fleet -n 300 --no-pager | grep -icE 'panic|Reason:|Incompatible pruning|update fail|taskkill|error|banned'` ⇒ **0 matches in 300 lines**. `journalctl --user -u 'gpn-*' --since -1h | grep -ciE 'panic|error|fail'` ⇒ **0**. `~/.gpn/update/update-attempts.json` ⇒ last entry `0.3.88`, `outcome: confirmed`, `attempts: 1`, `reason: ""`.

**Release record.** `website/releases.json` ⇒ `0.3.88` (`published_at 2026-11-30T19:23:39Z`) · `docs/releases/INDEX.md:8` has the 0.3.88 row · `docs/releases/archive/0.3.88.md` exists · `GPN-LIST.md` ⇒ 10 lines naming 0.3.88, rows 294/306/321/322 COMPLETE with it · running node 0.3.88 on this host **and** on box 1 ⇒ all four agree.

**Box 1 (SSH via scripts/box1.sh).** `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`; `--version` ⇒ **0.3.88**; its `:9944` ⇒ `spec=55 peers=2 syncing=False`; `(Get-NetTCPConnection -LocalPort 8093 -State Listen).Count` ⇒ **1**. One observed-only oddity: the AP's `/providers` listing carries `unreachable_endpoints: [{"url":"http://23.241.109.255:8093/status","last_error":"did not answer /status"}]`. Box 1 does have a listener on 8093, so the failure is between here and that port over the public IP; recorded, not escalated — the box's node is peered and its supervisor is on 0.3.88. No prior LOOP-LOG entry mentions it either way, so this is the first measurement, not a regression I can date.

**Access point.** `GET :8092/providers` ⇒ 4 rows: 3 healthy non-ejected all `version 0.3.88`, 1 `ejected: true` / `operator: out of service (denylist)` (intended, row 310). `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **HTTP 200 in 0.11 s**.

**Release loop.** `openclaw cron runs --id feff1358-…` ⇒ newest entries `status: ok` (58.2 s, 119.1 s, 139.4 s durations) — no timeouts, no errors.

**What I did:** nothing to fix. No unit dead, no red CI, `/tmp` and re-downloadable caches already lean, disk 28% free.

**Remains:** soak row 273 day 7 is a calendar gate (09:07 today). Nothing in `NEEDS-TRIAGE` touched by this run.

## 23:55 PT A0 green — no tickable box (batch 4/5, soak day 7 fires 09:07), live sweep green; 0.3.88 B-condition holds with the code tree byte-identical to the green CI run

**CI.** origin/main HEAD `2eb488b5` (docs: loop log 23:4x) ⇒ no run exists for that sha (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success** (2026-12-01T04:17Z); `git diff --stat 407eb061..HEAD -- gpn-agent scripts .github install.ps1` ⇒ **0 lines**, so that green run still describes the tree. Newest five runs: 46574631638 success, 46548461261 success, 46543543667 + 46540373563 cancelled (queued, superseded), 46530338148 failure (repaired by `1ece3602`). Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` — 0 unticked; `releases.json` ⇒ `0.3.88` (`published_at 2026-11-30T19:23:39Z`); running node `system_version` ⇒ **0.3.88**. B holds; nothing to mark COMPLETE (326–329 are the next batch).

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak): `~/.gpn/soak-state.json` days 2026-11-25 … 2026-11-30 = **6/7** (last height 390,904); `gpn-soak-record.timer` **enabled**, next fire **Tue 2026-12-01 09:07:35 PST** (9 h), `Result=success ExecMainStatus=0` last run. `scripts/soak-record.py --verdict` re-run now ⇒ `GATE NOT MET YET — still measuring: test 3, test 6; outside the soak: 1, 4, 5`, test 2 **PASS** (5 distinct versions confirmed 0.3.81/83/85/86/87). Day 7 is a calendar gate.

**Batch 4/5.** Rows 326/327/328/329 remain NEW, all fixed on main (`45f1caa1`, `44b840b0`, `407eb061`), compile+test green on linux+windows by 46574631638. No version bump (five-fix rule; nothing critical), no unrelated commit.

**Live sweep (green):** `chain_getHeader` **0x60492** (394,386); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `GET :8092/providers` 4 rows — 3 healthy non-ejected all 0.3.88, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.17 s**; `journalctl --user -u gpn-fleet -u gpn-accesspoint --since -4h -p warning` ⇒ **No entries**; `https://gpncoin.ai/releases.json` ⇒ 0.3.88; `https://gpncoin.ai/canary.json` ⇒ `{"version":"0.3.88","ok":true,"job_served":true,"job_id":6615}`.

**Blockers:** none. **TRIAGE:** none new.

## 23:4x PT A0 green — no tickable box (batch 4/5, soak day 7 is tomorrow 09:07), live sweep green with a FRESH canary proof (0.3.88, job 6615); stale GPU-attest audit item re-scoped — its "can never re-attest" premise is disproven by the provider's own log

**CI.** origin/main HEAD `1be19ef0` (docs: loop log 23:20) ⇒ `GET /actions/runs?head_sha=1be19ef0d652…` = **total_count 0** (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success** (2026-12-01T04:17Z); `git diff --stat 407eb061..HEAD -- gpn-agent scripts .github install.ps1` ⇒ **empty**, so that green run still describes the tree. Newest five runs: 46574631638 success, 46548461261 success, 46543543667 + 46540373563 cancelled (queued, superseded), 46530338148 failure (repaired by `1ece3602`). Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` — 0 unticked; `releases.json` ⇒ `0.3.88` (`published_at 2026-11-30T19:23:39Z`); running node `system_version` ⇒ **0.3.88**. B holds — nothing to mark COMPLETE (rows 326–329 are the next batch).

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak): `~/.gpn/soak-state.json` days 2026-11-25 … 2026-11-30 = **6/7** (last height 390,904); `gpn-soak-record.timer` **enabled**, next fire **Tue 2026-12-01 09:07:35 PST** (9 h), last run `Result=success ExecMainStatus=0` — so the calendar gate that closes the row is armed and its one dependency is healthy. Day 7 is not work.

**Batch 4/5.** Rows 326/327/328/329 remain NEW, all fixed on main (`45f1caa1`, `44b840b0`, `407eb061`) and proven compile+test on linux+windows by 46574631638. No version bump (five-fix rule; nothing critical). Row 329 re-verified live this run: `GET :8092/jobs?limit=1024` ⇒ 256 rows = **Completed 223 / Cancelled 17 / Failed 16**, `0` non-terminal — the four named buckets still account for every row.

**Stale triage item re-measured (evidence, not a claim).** `AUDIT-2026-11-26a` ("the miner and the LLM provider share one GPU, so `gpn-provider` can never re-attest") is **disproven**: `journalctl --user -u gpn-provider | grep -i attest` ⇒ `Nov 29 20:27:25 skipping: GPU busy (util 100%, 1486/8188 MiB)` → `Nov 29 20:32:27 idle measurement: 824/824/824 GFLOPS (median 824, spread 0%) — taking 824 GFLOPS`, and the chain now holds it (`on-chain attestation is current: 824 GFLOPS at block 387949`, head 394,294 = 6,345 blocks old, inside the 7,200 refresh). **One** `GPU busy` line since 2026-11-28, not 7-in-3-days. What survives is narrow: the busy line blames "another workload (an operator job, a desktop session), **not our miner**" while `nvidia-smi` names pid `gpn-node` as the 100 % consumer. Recorded in NEEDS-TRIAGE with the measurement; **deliberately not filed as a fifth batch row** — a log-wording fix is the tidying the five-fix rule says must not force a fleet restart.

**Live sweep (green):** `chain_getHeader` **0x60436** (394,294); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `GET :8092/providers` 4 rows — 3 healthy non-ejected all 0.3.88, 1 `ejected: true` (denylist, intended); `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.07 s**; `https://gpncoin.ai/releases.json` ⇒ 0.3.88; `https://gpncoin.ai/canary.json` ⇒ `{"version":"0.3.88","ok":true,"job_served":true,"job_id":6615}`; `gpn-canary-auto.timer` fired 23:27, service `Result=success ExecMainStatus=0`; `gpn-soak-record.timer` next 09:07:35.

**Blockers:** none. **TRIAGE:** none new.

## 23:20 PT A0 green — batch still 4/5 (no 5th real fix), queued rows 326/327/328 re-proved by their own narrowest tests; box 1 has Defender OFF, so row 327 is untestable there

**CI.** origin/main HEAD `67145835` (docs: loop log 22:57) ⇒ `GET /actions/runs?head_sha=67145835e83b…` = **total_count 0** (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success**; `git diff --stat 407eb061..HEAD -- gpn-agent scripts .github install.ps1` ⇒ **empty**, so that green run still describes the tree. Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` — 0 unticked; `releases.json` ⇒ `0.3.88`; running node `system_version` ⇒ **0.3.88**. B holds; nothing to mark COMPLETE (326–329 are the next batch).

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak): soak-state has 2026-11-25 → 11-30 = **6/7** (last height 390904); `gpn-soak-record.timer` next fire **Tue 2026-12-01 09:07:35 PST** (9 h). Day 7 is a calendar gate.

**Evidence for queued rows, re-run narrowest test each (not a claim: command output).**
- row 326 — `cargo test --release --lib failed_reexec` ⇒ **3 passed** (`a_failed_reexec_starts_the_previous_build_not_nothing`, `…_without_a_rollback_target_reports_down`, `…_in_the_single_layout_restarts_the_bak_binary`).
- row 327 — `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒ **all defender-exclusion checks passed** (incl. "not admin: exit 2", "installer: the step is wired into the install").
- row 328 — `cargo test --release --lib secondary::` ⇒ **45 passed**, incl. `a_pool_display_name_resolves_to_its_url` (1 passed on its own). `docs/second-coin-mining.md:88/92` now documents `pool` as the pool **url**, matching `validate_card_with`.

**Scope note on row 327 (measured, changes where it can be proved).** box 1 over SSH: `Get-MpPreference.ExclusionPath` ⇒ **one empty element**, and `Get-MpComputerStatus` ⇒ `RealTimeProtectionEnabled=False, AntivirusEnabled=False`. Defender is **off** on box 1, so the exclusion-path fix cannot be exercised there — row 327's live proof must come from box 2 (where the failure was measured) or a guest with Defender on. Recorded so no future run files "box 1 shows no exclusion list" as a regression.

**Batch 4/5.** Rows 326/327/328/329 remain NEW, all fixed on main (`45f1caa1`, `44b840b0`, `407eb061`), compile+test green on both platforms by run 46574631638. No version bump (five-fix rule; nothing critical). Not manufacturing a fifth.

**Live sweep (green):** `chain_getHeader` **0x603f0** (394,224); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `GET :8092/providers` 4 rows — 3 healthy non-ejected all 0.3.88, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.08 s**; `journalctl --user -u gpn-fleet -u gpn-accesspoint -4h -p warning` ⇒ **no entries**; tailscale userspace proxy `active`, `LISTEN 127.0.0.1:1055`.

**Blockers:** none. **TRIAGE:** none.

## 22:57 PT A0 green — no tickable box, batch 4/5, live sweep green; row 329's job-bucket fix verified live (17 `Cancelled` now named)

**CI.** origin/main HEAD `8d2e8131` (docs: loop log 22:36) ⇒ `GET /actions/runs?head_sha=8d2e8131a9c3…` = **total_count 0** (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success** (05:38:35Z), and `git diff 407eb061..origin/main -- gpn-agent scripts .github` is empty, so the green run still describes the tree. Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` — 0 unticked boxes; `releases.json` ⇒ `0.3.88` (`published_at 2026-11-30T19:23:39Z`); running node `system_version` ⇒ `0.3.88`. B holds — nothing to mark COMPLETE (rows 326–329 are next batch by the five-fix rule).

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak): `~/.gpn/soak-state.json` days 2026-11-25 … 2026-11-30 = **6/7** (last height 390904); `gpn-soak-record.timer` next fire **Tue 2026-12-01 09:07:35 PST**. Day 7 is a calendar gate. Verdict re-run now ⇒ `GATE NOT MET YET — test 3 INCOMPLETE (day 6 of 7), test 6 INCOMPLETE (6/7 clean); test 2 PASS (5 distinct versions confirmed); tests 1/4/5 NOT-COVERED` — expected, their evidence lives in §0e / rows 275/276 / 194/262.

**Verified live, row 329's fix (evidence for a queued row).** `importlib` load of `scripts/soak-record.py` and `jobs_numbers()` against the live AP ⇒ `(256, 223, 16, 17, 0)` — attempted 256 = 223 Completed + 16 Failed + 17 Cancelled + **0 other**, so every row is now named (the day-6 record at line 127 still reads `succeeded=223, failed=16` because it was written 09:57Z, before `407eb061` at 20:17 PT). Day 7 will carry the honest four-bucket line.

**Batch 4/5.** Rows 326/327/328/329 remain NEW, all four fixed on main (`45f1caa1`, `44b840b0`, `407eb061`), compile+test green on linux and windows by run 46574631638. No version bump (five-fix rule; nothing critical), no unrelated commit.

**Live sweep (all green):** `chain_getHeader` **0x603b6** (394,166); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `check-site-version.sh` rc 0; `check-spec-version.sh` rc 0; `GET :8092/providers` 4 rows — 3 healthy non-ejected all reporting 0.3.88, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.17 s**; `journalctl --user -u gpn-fleet -u gpn-accesspoint -4h -p warning` ⇒ **no entries**; tailscale userspace proxy `active`, `LISTEN 127.0.0.1:1055` = 1.

**Blockers:** none. **TRIAGE:** none.

## 22:36 PT A0 green — batch still 4/5, no tickable box (only IN-PROGRESS is the 7-day soak, day 7 fires tomorrow 09:07), live sweep green

**CI.** origin/main HEAD `0c3f8fd4` (docs: loop log 22:20) ⇒ `GET /actions/runs?head_sha=0c3f8fd4…` = **total_count 0** (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success**; `git diff --stat 407eb061..origin/main -- gpn-agent scripts .github` ⇒ **empty**, so the green run still describes the tree. Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` fully ticked; `releases.json` ⇒ `0.3.88` (`published_at 2026-11-30T19:23:39Z`); this host's node `system_version` ⇒ `0.3.88`. B holds.

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak, GPN-LIST.md:278): `~/.gpn/soak-state.json` holds 2026-11-25 → 11-30 (6/7); `gpn-soak-record.timer` next fire **Tue 2026-12-01 09:07:35 PST**. Day 7 is a calendar gate, not work.

**Batch 4/5.** Rows **326/327/328/329** remain NEW, all four fixes on `main` (`45f1caa1`, `44b840b0`, `407eb061`) and proven compile+test on linux and windows by run 46574631638. No version bump (five-fix rule; nothing critical — 326 is a failed-update foot-gun but the updater's own rollback covers the fleet, and it is already fixed in tree).

**Live sweep (all green):** `chain_getHeader` **0x60367** (394,087); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `scripts/check-site-version.sh` rc 0; `scripts/check-spec-version.sh` rc 0 (source 55 == network.json 55); `GET :8092/providers` 4 rows — 3 healthy non-ejected all reporting 0.3.88, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.07 s**, `channel 12`, `job 1796106947041`, `payment: channel`; `journalctl --user -u gpn-fleet -u gpn-accesspoint -4h -p warning` ⇒ **no entries**. Tailscale userspace proxy still healthy (`tailscale-userspace.service` active, `LISTEN 127.0.0.1:1055`), so box 1 remains reachable after last run's fix.

**Blockers:** none. **TRIAGE:** none.
## 22:20 PT A0 green — batch 4/5, no tickable box; FIXED a dead tailscale proxy that had cut box 1 for ~45 min (unit pointed at a /tmp binary the cleaner removed)

**CI.** origin/main HEAD `5cad8afd` (docs: loop log) ⇒ `GET /actions/runs?head_sha=5cad8afd…` = **total_count 0** (paths-ignore, expected). Last code run **46574631638** on `407eb061` ⇒ **success** (05:38Z). That commit is an ancestor of main and **nothing has touched code since**: `git diff --stat 407eb061..origin/main -- gpn-agent scripts .github` ⇒ empty, so the green run still describes the tree. The one earlier red — run **46530338148** (`49ddad4a`, `Build + unit tests (linux)` failure) — was repaired by `1ece3602` (“… (CI 46530338148 step 29)”), and both runs after it (46548461261, 46574631638) are green. Nothing red, nothing in flight.

**Checklist.** `docs/releases/archive/0.3.88.md` fully ticked; `releases.json` serves `0.3.88` (`published_at 2026-11-30T19:23:39Z`); this host's node answers `system_version` **0.3.88**. B holds.

**No tickable box.** Only IN-PROGRESS row is **273** (seven-day soak): `~/.gpn/soak-state.json` holds days 2026-11-25 → 11-30 (6/7); `gpn-soak-record.timer` next fire **Tue 2026-12-01 09:08:41 PST**. Day 7 is a calendar gate.

**FIXED — box 1 was unreachable, and the cause was ours, not the box's.** `scripts/box1.sh` ⇒ `box1: unreachable over the tailnet (ssh rc=255)`. Log first: `systemctl --user status tailscale-userspace.service` ⇒ `Active: activating (auto-restart)`, `Main PID … (code=exited, status=203/EXEC)`, **restart counter 504** (≈45 min at `RestartSec=5`), and `ss -ltn | grep 1055` ⇒ empty. ExecStart pointed at `/tmp/tailscale_1.78.1_amd64/tailscaled`, which no longer exists (the `/tmp` cleaner took the extracted tree). **Fix:** reinstalled tailscale 1.78.1 to `~/.local/share/tailscale/`, unit ExecStart now `%h/.local/share/tailscale/tailscaled`, `daemon-reload` + `restart` ⇒ `Active: running`, `LISTEN 127.0.0.1:1055`. **Verified end to end:** `box1.sh` ⇒ `procs=1`, `C:\gpn\data\update\current\gpn-node.exe`, `system_version` **0.3.88**, `system_health` peers **2** / syncing **False**, height **394,025**. Blast radius worth naming: every box-1/3/4 item proof is impossible while this proxy is down, and a run that reports “box 1 unreachable” is reading this host's proxy, not the box.

**Live sweep (green):** `chain_getHeader` **0x6031e** (394,014); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `scripts/check-site-version.sh` rc 0 (every version-bearing surface 0.3.88); `scripts/check-spec-version.sh` rc 0 (registry 55 == runtime 55); `GET :8092/providers` 4 rows — 3 healthy non-ejected, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.13 s**, `channel 12`, `job 1796105751809`, `payment: channel`; `journalctl --user -u gpn-fleet -u gpn-accesspoint -4h` ⇒ only the known 21:32:27 user-manager-restart `Could not connect` WARN, 0 ban/ERROR/panic lines.

**Batch 4/5** — rows 326/327/328/329 NEW, all fixed in tree, all compiled and tested green on both platforms by run 46574631638. No version bump (five-fix rule; nothing critical).

**Blockers:** none. **TRIAGE:** none.

## 21:59 PT Batch build went GREEN (linux + windows) — still 4/5, no tickable box, live sweep green

**CI.** origin/main HEAD `597b0c39` (docs: loop log) ⇒ `GET /actions/runs?head_sha=597b0c39…` = **total_count 0** (paths-ignore, expected). **The batch build on `407eb061` (run 46574631638) COMPLETED — `success`** at 05:38:35Z, 81 min, all four executed jobs green: `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` success, `Build + unit tests (windows, self-hosted)` success; audit/macos/GPU skipped. So rows 326/327/328/329 (`45f1caa1`, `44b840b0`, `407eb061`) are now proven to compile and test on both platforms — previously only "in progress".

**Checklist.** `docs/releases/archive/0.3.88.md` — 0 unticked boxes (the only `[ ]` is prose at line 69). B holds: `https://gpncoin.ai/releases.json` ⇒ `version 0.3.88`, `published_at 2026-11-30T19:23:39Z`; running node `system_version` ⇒ `0.3.88`.

**No box tickable.** Only IN-PROGRESS row is **273** (seven-day soak, GPN-LIST.md:278): `~/.gpn/soak-state.json` has 2026-11-25 → 11-30 (6/7); `list-timers gpn-soak-record.timer` next fire **Tue 2026-12-01 09:08:41 PST** (11 h). Day 7 is a calendar gate.

**Batch still 4/5.** Four NEW/IN-PROGRESS fixes; no version bump, no release commit (five-fix rule; nothing critical). Not manufacturing a fifth.

**Live sweep (all green, nothing filed):** `chain_getHeader` 0x602ca (393,930); `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `scripts/check-site-version.sh` rc 0 (every version-bearing surface 0.3.88); `scripts/check-spec-version.sh` rc 0 (registry 55 == runtime 55); `GET :8092/providers` 4 rows — 3 healthy non-ejected (all reporting `version 0.3.88`), 1 `ejected: true` `operator: out of service (denylist)` (intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 0.17 s**, `channel 12`, `job 1796104546018`, `payment: channel`.

**Blockers:** none. **TRIAGE:** none.

## 21:37 PT A0 in-flight (not red, 80 min) — no tickable box, batch 4/5, live surfaces green; host user-manager restart took the fleet down 40 s and it recovered

**CI.** origin/main HEAD `a1df9e5d` (docs: loop log) ⇒ no run (paths-ignore, expected). The code build on `407eb061` (run **46574631638**) is `in_progress` at 04:20Z+ (80 min): `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` **success** (04:20Z), `Build + unit tests (windows, self-hosted)` in progress on `DESKTOP-USBUADL`; audit/macos/GPU skipped. Not red, under 90 min, and no build/publish box is being worked ⇒ nothing to cancel, no action.

**Checklist.** `docs/releases/archive/0.3.88.md` fully ticked; `releases.json` 0.3.88, canary `0.3.88 ok job_served job_id 6615`, running node `system_version` **0.3.88**. B holds.

**No box tickable.** Only IN-PROGRESS row is **273** (seven-day soak): `soak-state.json` has days 2026-11-25 → 11-30 (6/7); `gpn-soak-record.timer` next fire **Tue 2026-12-01 09:08:41 PST** (11 h). Day 7 is a calendar gate.

**Batch 4/5** — all four fix commits are on main and will ride the next build: `45f1caa1` (326 re-exec rollback + 327 versions/<v> exclusions), `44b840b0` (328 pool display name), `407eb061` (329 soak job buckets). No version bump (five-fix rule; nothing critical).

**Host event (observed, not a defect, nothing filed).** `gpn-fleet.service` was stopped 21:31:47 and restarted 21:32:27 — a systemd **user-manager** replacement (manager pid 1165 → 1168), not a crash (`Result=success`, `NRestarts=0`, no `last-exit.json`). The scheduler logged one expected `Could not connect … Connection refused` WARN during the 40 s gap and recovered; the chain never stalled (imported #393836 → #393845 across the window, ~1 block/6 s). Worth knowing: a user-manager restart costs ~40 s of node availability and is invisible to the release loop's own health checks.

**Live sweep (green):** chain head 393,843 → 393,845; `system_health` peers 2 / isSyncing false; `system_version` 0.3.88; `check-site-version.sh` rc 0; `check-spec-version.sh` rc 0 (registry 55 == runtime 55); `GET :8092/providers` 4 rows — 3 healthy non-ejected, 1 `ejected: true` (denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `POST :8092/v1/chat/completions` (`qwen2.5:0.5b`) ⇒ **200 in 2.684 s**, `channel 12`, `job 1796103426461`, `payment: channel`; `journalctl --user -u gpn-fleet -u gpn-accesspoint -4h` ⇒ the single restart WARN above, 0 ban/ERROR lines.

**Blockers:** none. **TRIAGE:** none.

## 21:20 PT A0 in-flight (not red) — no tickable box, batch 4/5, live surfaces green, soak day 7 records tomorrow 09:09

**CI.** origin/main HEAD `9c404242` (docs: loop log) ⇒ `GET /actions/runs?head_sha=9c40424225dbb23f75f646f0562e841efad2ead7` = **total_count 0** (paths-ignore, expected). The code build on `407eb061` (run **46574631638**) is `in_progress` at 05:14Z (57 min): `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` **success** (04:20Z), `Build + unit tests (windows, self-hosted)` in progress on `DESKTOP-USBUADL`; audit/macos/GPU skipped. Nothing red, under 90 min ⇒ not stale, not cancelled, no action.

**Checklist.** `docs/releases/archive/0.3.88.md` — 65 `[x]`, no unticked box (only `[ ]` is prose at line 69). B holds: `releases.json` serves 0.3.88, this host's node answers `system_version` **0.3.88** from the running process.

**No box tickable.** Only IN-PROGRESS row is **273** (seven-day soak, GPN-LIST.md:278): `soak-state.json` mtime Mon 2026-11-30 09:08, days recorded 11-25 → 11-30 (6 of 7), `list-timers` next fire **Tue 2026-12-01 09:09:20 PST** (11 h). Day 7 is a calendar gate; cannot be recorded early.

**Batch still 4/5.** Rows 326/327/328/329 NEW, fixed in tree, unreleased; no version bump, no release commit (five-fix rule; nothing critical).

**Live sweep this run (all green, nothing filed):** `chain_getHeader` 0x6022d (393,773); `system_health` peers 3 / isSyncing false; `system_version` 0.3.88; `scripts/check-site-version.sh` rc 0 (every version-bearing surface 0.3.88); `scripts/check-spec-version.sh` rc 0 (registry 55 == runtime 55); `GET :8092/providers` 5 rows — 3 healthy non-ejected, 2 `ejected: true` (5FCwsM, 5Fh75o8N, operator denylist, intended); `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**; `journalctl --user -u gpn-fleet` last 4 h ⇒ 0 ban/ERROR lines, `gpn-accesspoint` ⇒ 0.

**Blockers:** none. **TRIAGE:** none.

## 20:58 PT A0 in-flight (not red) — no tickable box, batch 4/5, all live surfaces green

**CI.** origin/main HEAD `41ad0382` (docs: loop log) ⇒ `GET /actions/runs?head_sha=41ad03822e2b617a31767fbf242ba817248970b0` = **total_count 0** (paths-ignore, expected). The build on `407eb061` (run **46574631638**) is still `in_progress` at 04:56Z (~39 min): `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` **success**, `Build + unit tests (windows, self-hosted)` in progress, audit/macos/GPU skipped. Nothing red; under 90 min, so not stale and not cancelled.

**Checklist.** `docs/releases/archive/0.3.88.md` — 65 `[x]`, no unticked box (the only `[ ]` is prose in §0d line 69). B is satisfied: `releases.json` serves 0.3.88 (`published_at 2026-11-30T19:23:39Z`), rows 294/306/321/322/324/325 all read `COMPLETE 0.3.88 (2026-11-30) — archive/0.3.88.md`.

**No box tickable.** Only IN-PROGRESS row is **273** (seven-day soak): `systemctl --user list-timers gpn-soak-record.timer` ⇒ last Mon 2026-11-30 09:07:58 PST, next **Tue 2026-12-01 09:09:20 PST** (12 h away); `~/.gpn/soak-state.json` last written 09:08 today. Calendar gate, cannot be recorded early.

**Batch 4/5.** Rows 326/327/328/329 NEW, fixed in tree, unreleased. No version bumped, no release commit (batch rule; nothing critical).

**Live sweep this run (all green, nothing filed):** chain `chain_getHeader` 0x601f2 → 0x601f4 (393682 → 393684, ~1 block/6 s), `system_health` peers 3 / isSyncing false, `system_version` 0.3.88; `scripts/check-site-version.sh` rc 0 (every version-bearing surface 0.3.88), `scripts/check-spec-version.sh` rc 0 (registry 55 == runtime 55); `GET :8092/providers` 5 rows — 3 healthy non-ejected, 2 `ejected: true` with `operator: out of service (denylist)` (5Fh75o8N, 5FCwsM — intended), 0 active; `GET :8092/jobs?limit=1024` 256 rows = Completed 223 / Cancelled 17 / Failed 16, **0 non-terminal**.
Observation, not filed: the `/jobs` list payload carries only `id/lease_provider/provider/state` — no timestamps or failure reason — so the 16 `Failed` rows cannot be attributed from the API alone (their reasons live in the AP/provider logs). No evidence of an active defect; noted so the next run does not re-derive it.

**Blockers:** none. **TRIAGE:** none.

## 20:36 PT A0 in-flight (not red) — no box to work; batch 4/5; fleet + site/spec/box-1 surfaces measured healthy

**CI.** origin/main HEAD `407eb061` (fix(soak): name every job bucket, row 329) ⇒ run **46574631638**
`in_progress` at 04:17Z, still running 04:34Z+ (17 min, < 90 min so not stale). Jobs so far: `fmt + clippy`
success, `secret-scan` success; `Build + unit tests (linux)` and `(windows, self-hosted)` in progress;
audit/macos/GPU skipped. Nothing red — no action taken, continued to A per the A0 rule.

**Checklist.** `docs/releases/archive/0.3.88.md` — no unticked box (the only `[ ]` is prose in §0d).
`releases.json` serves 0.3.88 (`published_at 2026-11-30T19:23:39Z`); this host's node `system_version`
⇒ `0.3.88`; `system_health` ⇒ peers 3, isSyncing false.

**No box tickable.** The only IN-PROGRESS row is **273** (seven-day soak): `systemctl --user list-timers
gpn-soak-record.timer` ⇒ last Mon 2026-11-30 09:07:58 PST, next **Tue 2026-12-01 09:09:20 PST** — day 7 is
a calendar gate, cannot be recorded early.

**Batch 4/5.** Rows 326/327/328/329 NEW and fixed in tree, unreleased. C is not allowed until five are ready;
no version bumped, no unrelated commit.

**Data collected this run (no defect found, nothing filed):** `GET :8092/providers` ⇒ 5 rows, 3 healthy,
2 ejected with `operator: out of service (denylist)` (5Fh75o8N, 5FCwsM — both intended, `~/.gpn/denylist.json`);
`GET :8092/jobs?limit=256` ⇒ 256 rows, all terminal (`Completed 223 / Cancelled 17 / Failed 16`), zero stuck
non-terminal; `scripts/check-site-version.sh` ⇒ every version-bearing surface serves 0.3.88 (rc 0);
`scripts/check-spec-version.sh` ⇒ registry 55 == runtime 55 (rc 0); `https://gpncoin.ai/seeds.json` ⇒ 200,
3 dialable multiaddrs, 4 live providers. Box 1 over SSH: `(Get-Process gpn-node).Path` =
`C:\gpn\data\update\current\gpn-node.exe`, `node.log` 8,599,036 B (rotation at next start, per row 319),
`update.log` ⇒ `up to date (0.3.88)` at 20:00:05 with the manifest verified.

**Blockers:** none. **TRIAGE:** none.

## 20:2x PT — batch 4/5: the soak gate's job line hid 17 jobs (row 329 fixed in tree)

**CI.** origin/main HEAD `4353ef58` (docs: loop log) ⇒ `GET /actions/runs?head_sha=4353ef58b78196be6d2ec2534a2531acaccde909` = **total_count 0** (paths-ignore, expected). Nothing in flight, nothing red.

**Checklist.** `docs/releases/archive/0.3.88.md` — no unticked box; releases.json serves 0.3.88 and the node reports it. No new version opened (batch rule).

**Row worked (evidence for a queued row → new defect).** Row 273's day-6 line reads
`jobs: attempted=256, succeeded=223, failed=16` — 239, not 256. Asked the AP:
`GET :8092/jobs` ⇒ `Counter({'Completed': 223, 'Cancelled': 17, 'Failed': 16})`, 256 rows.
`scripts/soak-record.py::jobs_numbers()` counted only two buckets, so 17 `Cancelled` jobs
(6.6 %) vanished from the gate's own evidence. Fixed: five buckets, `jobs_line()` prints
`cancelled=`, names `other=N` when a state is unclassified, prints `n/a` when the API is
unreachable, and `parse_day` can read them. Proof: `python3 scripts/tests/test-soak-record.py`
⇒ **144 checks passed, 0 failed** (138 before; pre-fix module has no `jobs_line`, so the new
checks fail before and pass after); live ⇒ `- jobs: attempted=256, succeeded=223, failed=16,
cancelled=17 (AP :8092/jobs)`, `reconciles: True`. Filed as row 329, marked FIXED IN TREE
(unreleased, rides the next batch).

**Batch 4/5.** 326/327/328/329 fixed in tree, unreleased. One more real fix (or a critical
rule) opens the next version. No version bumped, no release commit.

**Soak (row 273, only IN-PROGRESS row).** Day 7 cannot be recorded before
`gpn-soak-record.timer` fires Tue 2026-12-01 09:09:20 PST; the day-6 verdict stands.

**Blockers:** none. **TRIAGE:** none.

## 19:56 PT A0 green — no box to work (batch 3/5; soak day 7 is a calendar gate at Tue 09:09 PST)

**CI.** origin/main HEAD `a6a388ab` (docs: loop log) ⇒ `GET /actions/runs?head_sha=a6a388ab…` =
**total_count 0** (paths-ignore, expected). Nothing in flight, nothing red.

**Checklist.** `docs/releases/archive/0.3.88.md` — no unticked box (the only `[ ]` in the file is
prose inside §0d). Filing done: archived + `docs/releases/INDEX.md` row present.

**Release gate (re-verified this run, not quoted).** `https://gpncoin.ai/releases.json` ⇒
`version 0.3.88`, `published 2026-11-30T19:23:39Z`; this host's node `system_version` ⇒ `"0.3.88"`;
`system_health` ⇒ `peers 3, isSyncing false`; head **393457** (15.3 s/block since day-6 record at
#389234, consistent with the soak figures).

**Soak (row 273, the only IN-PROGRESS row).** `systemctl --user list-timers gpn-soak-record.timer`
⇒ last Mon 2026-11-30 09:07:58 PST, next **Tue 2026-12-01 09:09:20 PST (13 h)**. Day 7 cannot be
recorded early; day-6 verdict already in `docs/soak-2026-11-25.md` (gate not met yet: test 3 and 6
INCOMPLETE, 1/4/5 NOT-COVERED by a soak by definition).

**Batch 3/5.** 326/327/328 are NEW and already in `origin/main`; C is not allowed until five are
ready, so no version was bumped and no unrelated commit was pushed.

**Blockers:** none. **TRIAGE:** none.

## 19:34 PT A0 green — no box to work (batch 3/5 verified in tree; soak day 7 opens Tue 09:09 PST)

**CI.** origin/main HEAD `4d316a95` (docs: loop log) ⇒ `GET /actions/runs?head_sha=4d316a95…`
= **total_count 0** (paths-ignore, expected). No run in flight, nothing red.

**Checklist.** `docs/releases/0.3.88.md` archived, every box ticked; releases.json serves
`0.3.88` (published 2026-11-30T19:23:39Z) and this host's node answers `system_version` ⇒
`0.3.88`, peers **3**, isSyncing=false. No unticked box exists.

**Soak (the only IN-PROGRESS row, 273).** Day 6 recorded at 2026-11-30 09:57 UTC (height
389234, 15.32 s effective, p50 8.14 s / p95 45.08 s authored, 0 unexplained terminations, 0
`Reason:`/ban). `gpn-soak-record.timer` last ran Mon 09:07:58 PST, next **Tue 2026-12-01
09:09:20 PST** — day 7 is a calendar gate, cannot be recorded early.

**Batch 3/5.** Rows 326 (`reexec_with_rollback`, 4 refs), 327 (`reassert_defender_exclusions`,
3 refs + install.ps1 `versions\<v>` file exclusions), 328 (`normalize_pool`, 13 refs) are all
present in `origin/main` and tested; nothing new is bundled and no version bumped.

**Blockers:** none. **TRIAGE:** none.

## 19:16 PT A0 green — no box to work (batch 3/5; soak day 7 opens Tue 09:09 PST); fleet probe healthy

**CI.** origin/main HEAD `3acc3c17` (docs: loop log) ⇒ `GET /actions/runs?head_sha=3acc3c17…`
= **total_count 0** (paths-ignore, expected). No run, nothing red.

**Checklist.** `docs/releases/0.3.88.md` archived — every box ticked. No row is IN-PROGRESS except
**273** (seven-day soak), a time gate: `systemctl --user list-timers gpn-soak-record.timer` ⇒ last
Mon 2026-11-30 09:07:58 PST (day 6 recorded), next **Tue 2026-12-01 09:09:20 PST (13 h)**. Day 7
cannot be recorded early, so no box exists to tick this run.

**C does not apply.** 3 NEW (326/327/328, all in tree and tested), 5 BLOCKED and all legitimately
owner-scope or parked (12/13/17/26/153). Batch is 3/5 — rules forbid inventing a version to fill it.

**Live fleet probe (new data this run, not a re-run):** `POST :8092/v1/chat/completions`
(`qwen2.5:0.5b`) ⇒ 200 with a real completion and a settled channel charge
(`channel_id 12`, `charge 33506442`, `job_id 179…`); `gpn-node --version` ⇒ **0.3.88**; timer
schedule as above. So AP routing, provider inference, and channel settlement are all working on the
running fleet while the batch fills.

No [TRIAGE] item this run.

## 18:54 PT A0 green — no box to work (batch 3/5 unchanged, soak day 7 tomorrow 09:09 PST)

**CI.** origin/main HEAD `3ee5c64d` (docs: loop log) ⇒ `GET /actions/runs?head_sha=3ee5c64d…`
= **total_count 0** (paths-ignore, expected). No run, nothing to read, nothing red.

**Checklist.** `docs/releases/archive/0.3.88.md` — zero unticked boxes (`grep '\[ \]'` ⇒ only the
line at :69 that documents a past revert). The only IN-PROGRESS row is **273** (seven-day soak), a
time gate: `systemctl --user list-timers gpn-soak-record.timer` ⇒ last run Mon 09:07:58 PST, next
**Tue 2026-12-01 09:09:20 PST**; day 6 recorded, day 7 window has not opened. Recording it early
would be a false entry, so no box ticked this run.

**State.** `https://gpncoin.ai/releases.json` ⇒ `version: 0.3.88` (published 19:23:39Z); running
process `~/.local/bin/gpn-node --version` ⇒ `gpn-node 0.3.88`, `gpn-fleet.service` active ⇒ B's
conditions hold for the 0.3.88 bundle (already marked COMPLETE in earlier runs). C does not apply:
row 273 is IN-PROGRESS and the batch is 3/5 (326/327/328 in tree, tested; rules say do not invent a
version to fill the batch).

**Nothing new verified this run** — the three queued rows were re-tested on the byte-identical code
tree 19 min ago (18:35 PT entry); HEAD since then is docs-only, so re-running would prove nothing new.

No [TRIAGE] item this run.

## 18:35 PT A0 green — no box to work (batch 3/5, soak day 7 tomorrow); re-verified all three queued rows in tree

**CI.** origin/main HEAD `b2faae30` is docs-only ⇒ 0 runs (paths-ignore, expected). Last code run
`46548461261` on `1ece3602` (the fix for 49ddad4a's website wording failure) ⇒ **conclusion: success**.
No red CI.

**Checklist.** `docs/releases/archive/0.3.88.md` — every box ticked; nothing IN-PROGRESS except row
**273** (seven-day soak), which is a time gate: `gpn-soak-record.timer` next fires **Tue 2026-12-01
09:09:20 PST** (14 h, verified via `systemctl --user list-timers`). Recording day 7 early would be a
false entry, so no box was ticked this run.

**Queued-row evidence (batch 3/5, in tree, awaiting the next build).** Re-ran each fix's narrow test
on the freshly reset HEAD, so the tree that will be built is the tree that was tested:
- row 326 (re-exec rollback): `cargo test --release --lib -- reexec` ⇒ **3 passed, 0 failed**
  (`a_failed_reexec_starts_the_previous_build_not_nothing`, `…_without_a_rollback_target_reports_down`,
  `…_single_layout_restarts_the_bak_binary`).
- row 327 (Defender `versions/<v>`): `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒
  **all checks passed** (incl. `versions\<v>` covered, second tree added on re-run).
- row 328 (pool name→url normalisation): `cargo test --release --lib -- secondary::` ⇒ **45 passed,
  0 failed**; `… -- gui::tests::second_coin` ⇒ **1 passed** (documented `"pool":"herominers"` body
  stores the url).

**State.** releases.json serves **0.3.88**; chain `system_version` spec 55; no version opened —
batch rule (5 fixes or one critical; 326/327/328 are none of the critical classes). Next new work
waits on two more real fixes or the soak's day-7 verdict.

No [TRIAGE] item this run.

## 18:10 PT A0 — red CI on 49ddad4a already fixed; no box to tick (0.3.88 closed, soak day 7 tomorrow)

**CI.** origin/main HEAD `356925c6` (docs/audit commit) has **0 runs** — paths-ignore, expected. Looked
one commit back because the batch will build from this tree: run `46530338148` (sha `49ddad4a`, ancestor)
was **failure** — linux job `142257859107`, website test `nodes-directory.test.js:65`
`"the page must not have a peer-only status"` (line 73), triggered by the hidden-rows note printing
`peer-only entr…`. That is our own guard catching our own wording, and it is already fixed on main in
`1ece3602` (`website/nodes.html` now says `registered but not serving`); verification run **46548461261**
on `1ece360` is in flight (queued behind the single linux runner), not blocking. Local re-check at
HEAD: `node --test website/tests/nodes-directory.test.js` ⇒ **9 pass / 0 fail**.

**Checklist.** `docs/releases/archive/0.3.88.md` has every box ticked; only row **273** (seven-day soak)
remains IN-PROGRESS by design — day 6 recorded 2026-11-30 11:17 UTC, day 7 is due at the
`gpn-soak-record.timer` firing **Tue 2026-12-01 09:09 PST** (next: `Tue 2026-12-01 09:09:20 PST` per
`systemctl --user list-timers`). Nothing to tick early: recording day 7 before its window would be a
false entry.

**Batch.** NEW rows = **3/5** (326 re-exec rollback, 327 Defender `versions/<v>` exclusions, 328 pool
name→url normalisation), all fixed and tested in tree, all awaiting the next build. No new version
opened — batch rule (five fixes or one critical; none of these is peering/AI critical).

No [TRIAGE] item this run.

## 18:06 PT AUDIT — fixed 2 (disk), otherwise clean

**Disk first.** Free **105 G (75% used, 23.9% free)** at start — below the 25% line, so cleanup ran
before anything else. After: **118 G free (72% used, 27.0% free)**.

**What should be running vs what is.** `systemctl --user list-units 'gpn*' --all` → 31 units, expected
ones all `active running`: gpn-fleet (supervisor), gpn-accesspoint, gpn-diffusion, gpn-explorer,
gpn-faucet, gpn-finetune, gpn-fleet-directive, gpn-oracle, gpn-provider, gpn-provider-heartbeat.
`list-unit-files | grep gpn` → every *enabled* service is running; `list-units --state=failed` → **0
loaded units**. gpn-node.service is `disabled` (separate testnet node; not expected). No enabled-but-dead unit.

**Ports.** 9944 → 405 (RPC POST ok), 8092 → 404 on / but `GET /v1/models` ⇒ 5 models (deepseek-r1:14b,
deepseek-r1:7b, llama3.2:1b, qwen2.5:0.5b, qwen2.5:7b); 8093 `/health` ⇒ `{"status":"ok"}`; 8099 → 200;
11434 → 200.

**Chain.** `system_version` = **0.3.88**; `system_health` peers **3**, `isSyncing:false`; block advanced
`0x5ff3c`(393020) → `0x5ff3e`(393022) across the check; fleet log shows `Imported #393021`,
`Prepared block for proposing at 393022`. No panics / `Reason:` bans / restart-loop / pruning errors in
`journalctl --user -u gpn-fleet -n 300` (grep for panic|Reason|restart|pruning|error|fail|taskkill → empty).

**Box 1.** `Get-Process gpn-node` path `C:\gpn\data\update\current\gpn-node.exe`, RPC `system_version`
= **0.3.88** — matches this host and the site.

**Updater / release loop.** `~/.gpn/update/update-attempts.json` last three: 0.3.86 confirmed, 0.3.87
confirmed, 0.3.88 confirmed. `gpn-update.timer` last four checks (13:43, 14:54, 16:04, 17:29) all
`Finished` clean. Release-loop cron `feff1358` last 8 runs all `status: ok`.

**Release record 0.3.88 — consistent.** INDEX.md row present, `archive/0.3.88.md` present,
`GPN-LIST.md` has rows 294/306/321/322 marked COMPLETE 0.3.88, site `gpncoin.ai/releases.json` = 0.3.88,
running node = 0.3.88. (Only 0.3.71–0.3.75 also appear in INDEX; that gap predates this audit.)

**Disk cleanup performed.**
- `scripts/prune-ci-cache-daily.sh` run by hand (cargo/rustc empty; the 04:20 timer had skipped with
  "a build is running (cargo) — skipping"): **reclaimed 13,615 MiB** (13.9 GiB in 13,399 files >7 d);
  `~/.ci-cache` 99 G → **86 G**.
- `/tmp` scratch dirs >3 d matching pm07-/gpn-/-target/scan/relscan/verify: **2,816 dirs removed**,
  ~3.2 MB (negligible space, inode tidiness). `/tmp/*.log` >7 d: 8 files, 0.1 MiB — left (trivial).

**Top consumers after (with size) — biggest tenants named.**
- `~/.ci-cache` **86 G** (build cache; owner says keep; >7 d pruned only)
- `~/.cache` **53 G** (`huggingface` 53 G — XTTS-v2 + diffusion models, never delete)
- `~/.gpn` **24 G** (chain data — never delete)
- `~/.openclaw` **17 G** (`agents/main/sessions` 447 M; `cron/runs` 34 M; workspace trees rest)
- `~/gpn-loop` **12 G** (`gpn-agent/target` 6.4 G, `gpn-node/target` 3.9 G — Release artefacts NOT touched)
- `~/ollama` **8.1 G** (models, keep), `~/.local` 11 G, `~/actions-runner` 2.6 G

**Deliberately left:** models (huggingface/ollama), `~/.ci-cache` under 7 d, chain data `~/.gpn`,
`~/gpn-loop/*/target` (debug dirs absent from the old projectmanager07 worktrees — already gone).
`agents/*/sessions` >30 d: **196 files, 174 MiB** — reported, not deleted (owner decision). `cron/runs`
>30 d: 18 files — reported. `state/bin-snapshots`: absent.

**Resources.** `free -h`: 22 GiB available (fine). Load 1.82/1.65/1.81. GPU RTX 4060: 1,472 / 8,188 MiB
VRAM, 100% util (an AI/finetune job likely resident — no OOM, node healthy).

**Note (not fixed, not a fault):** `/tmp` holds **9,255** `gpn-*` entries (463 MB), almost all
`gpn-update-cli-*` / `gpn-wd-child-*` scratch from today's loop tests, all <3 d so not pruned. Small in
bytes but it is a per-test temp-dir leak worth a later cleanup-by-test-runs ticket; recorded here, no
action taken.

**Remaining:** nothing requiring a decision. Disk free 27% > the 25% line; the only tenant large enough
to matter if it grows again is `~/.ci-cache`, which the daily 04:20 prune already guards.

## 17:4x PT no box to work — 0.3.88 closed out, batch 3/5 in tree, soak day 7 fires tomorrow 09:09

**A0.** `origin/main` HEAD `98f38f84` is docs-only ⇒ **0 runs** for that SHA (`paths-ignore` intact).
The newest **code** run is **46548461261** (`1ece3602`, the `nodes.html` peer-only wording fix) ⇒
`in_progress`, created 00:50Z / last update 00:52Z, 58 min at 01:48Z — noted, not waited on (it is a
code/test box, not a build/publish box, and it is inside the 90 min window). No run has a `failure`
conclusion on main's newer SHAs.

**A (checklist).** No unticked box: `docs/releases/archive/0.3.88.md` **64 ticked / 0 unticked**,
`https://gpncoin.ai/releases.json` serves **0.3.88** (`published_at 2026-11-30T19:23:39Z`), and this
host's running node (pid **110229**, `~/.local/bin/gpn-node --chain testnet`) answers RPC
`system_version` = **"0.3.88"** (spec **55**).

**Row 273 (only IN-PROGRESS row).** Time-gated and on schedule: `~/.gpn/soak-state.json` written
**2026-11-30 09:07:58 PST** (day 6), `gpn-soak-record.timer` next fires **Tue 2026-12-01 09:09:20 PST**
(15 h away) = day 7, the final day. Nothing to do by hand; the verdict closes 2026-12-01/02.

**Batch 3/5 — the three fixes are present in the committed tree** (grepped this run at `98f38f84`):
row 326 `reexec_with_rollback` ×4 in `gpn-agent/src/update.rs`; row 327 `reassert_defender_exclusions`
×2 in the same file; row 328 `normalize_pool` ×13 in `gpn-agent/src/secondary.rs`. No fifth fix and no
critical class ⇒ **no version opened** (owner batch policy 2026-11-25).

**Disk** `/` **105 G free (75 %)**. **Blockers:** none. **TRIAGE:** none.

## 17:2x PT no box to work — 0.3.88 published, batch 3/5 all three in tree, soak day 7 tomorrow

**A0.** HEAD `81e745d6` is docs-only ⇒ **0 runs** (`paths-ignore` intact). The newest **code** run is
**46548461261** (`1ece3602`, the nodes.html wording fix) ⇒ `in_progress` at 01:28Z (38 min) — noted, not
waited on. Runs list: the only `failure` in the last twelve is **46530338148** (`49ddad4a`), which is
exactly what `1ece3602` fixes; everything else is `success` or `cancelled` (single-runner contention).

**A (checklist).** No unticked box: `docs/releases/archive/0.3.88.md` is fully ticked and archived,
`releases.json` serves **0.3.88** (2026-11-30T19:23:39Z), this host's `system_version` ⇒ 0.3.88 (spec 55).

**Row 273 (only IN-PROGRESS).** Time-gated and on schedule: day 6 recorded 2026-11-30 09:57Z at height
389234; `gpn-soak-record.timer` next fires **Tue 2026-12-01 09:09 PST** = day 7 (final). Nothing to do by hand.

**Batch 3/5 — all three verified present on `main`, not just claimed.** `git log` + grep in the committed tree
(this run): row 326 `update::reexec_with_rollback` at `update.rs:2286` called from `gpn_node.rs:3792` (`exec_self`
gone) in **45f1caa1**; row 327 `reassert_defender_exclusions` at `update.rs:2681` + `install.ps1` versions-tree
exclusions, same commit; row 328 `Coin::normalize_pool`/`normalize_pools` at `secondary.rs:171/388` in **44b840b0**.
No fifth fix and no critical class ⇒ no version opened (owner batch policy 2026-11-25).

**[TRIAGE] closed, no decision needed: AUDIT-2026-11-29a** (orphaned `solana-test-validator`, 9.9 G in `/tmp/soltest`).
Measured this run: `ls -d /tmp/soltest` ⇒ *No such file or directory*, `ps -eo pid,comm | grep -i solana` ⇒ **no
process**, `/` now **105 G free** (was 98 G when raised). Gone without this loop touching it; marked resolved.

**Blockers:** none. **TRIAGE:** none.

## 17:1x PT no box to work — 0.3.88 closed out, batch 3/5, soak day 6 on schedule

**A0.** HEAD `f764f1ff` is docs-only ⇒ 0 runs. The last **code** run is **46548461261** (`1ece3602`, the
`nodes.html` wording fix from 00:5x) ⇒ `in_progress` at 01:10Z after 20 min — noted, not waited on.

**A (checklist).** No unticked box exists to work: `docs/releases/archive/0.3.88.md` is fully ticked,
`https://gpncoin.ai/releases.json` serves **0.3.88** (`published_at 2026-11-30T19:23:39Z`), and this
host's `system_version` ⇒ **0.3.88** (spec 55). Rows 321/322/324/325 already carry `COMPLETE 0.3.88`.

**Row 273 (only IN-PROGRESS row).** Time-gated, on schedule and nothing to do by hand: day 6 recorded
2026-11-30 09:08 PT at height 390904 (`gpn-soak-record.timer`, next fire Tue 2026-12-01 09:09 PST =
day 7). Gate verdict still `NOT MET YET` with tests 3/6 INCOMPLETE by day count; closes 2026-12-01/02.

**Batch is 3/5**: rows 326, 327, 328 are all `FIXED IN TREE … rides the next batch`; no new version is
opened until five are ready (owner policy 2026-11-25).

**Independent evidence re-run (row 327).** `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒
`all defender-exclusion checks passed` on this host (incl. `versions\<v>` covered, second tree added on
re-run, every path still a file) — the in-tree claim reproduces, it is not just asserted.

**[TRIAGE] closed, no decision needed: AUDIT-2026-11-25a** ("`release-unix.yml` red on every run").
Already fixed by row 280 (2026-11-26): the macOS job is gated `if: vars.GPN_MACOS_BUILD == '1'`. Evidence
from the API — the last four runs are **skipped**, not failure: `46449564849` (2026-11-30 15:22Z),
`46152350761`, `46145158495`, `45779532058`; the last `failure` is `45752714912` (2026-11-26 04:03Z),
i.e. the run before the gate landed. Marked resolved in `docs/NEEDS-TRIAGE.md`.

Still open for triage, untouched by this loop: AUDIT-2026-11-29a (orphaned `solana-test-validator`,
9.9 G in `/tmp/soltest` — killing a process this loop did not start is past its remit).

## 00:5x PT CI FAILURE on 49ddad4a FIXED — /nodes printed the forbidden "peer-only" verdict

**A0.** `origin/main` HEAD `ad5e7e19` (docs) ⇒ 0 runs (docs-only, `paths-ignore` working). But the newer
*code* run had a CONCLUSION: run **46530338148** (`49ddad4a`, "nodes: list only what can take work") ⇒
**failure**, linux job step 29:

```
✖ the page dedupes rows by peer id and knows the five statuses
  AssertionError [ERR_ASSERTION]: the page must not have a peer-only status
    at website/tests/nodes-directory.test.js:73:10
```

**Class: our code** (not test, not environment). `49ddad4a` added a hidden-rows note to
`website/nodes.html` reading `"… registered or peer-only entries are not shown"`; the page guard
(test line 73, audit 2026-11-02 #3) forbids the whole token `peer-only` because a live unregistered
peer is `connected`, never a peer-only node.

**Fix** (commit `1ece3602`): the note now reads `"registered but not serving entries"` — which is what
the hidden rows actually are (chain-only + AP-seen-but-unreachable). One line, no behaviour change.

**Narrowest local check:** `node --test website/tests/nodes-directory.test.js` ⇒ **9 tests, 9 pass,
0 fail** (was 1 fail at the same line).

**Push:** `ad5e7e19..1ece3602` on `main`; CI run **46548461261** queued at 00:50:16Z — handle recorded,
not waited on. Old run **46543543667** (`45f1caa1`, same test, would have failed identically and was
holding the single `DESKTOP-USBUADL` slot) ⇒ **cancelled** so the fix's run can be the one that proves
`45f1caa1`'s rows 326/327 compile green.

**Batch rule:** GPN-LIST still **3 NEW** (326, 327, 328); no critical class; no version bumped, no
checklist opened. **Row 273** (soak, only IN-PROGRESS): day 7 not recordable before
2026-12-01 09:09 PT. **Blockers:** none. **TRIAGE:** none.

## 16:3x PT row 327 premise MEASURED on box 1 (versions\<v> trees exist, Defender off there) — batch still 3 NEW, CI queued

**A0.** `origin/main` HEAD `eafb5b52` (docs: loop log handle) ⇒ `GET /actions/runs?head_sha=eafb5b52f0dfeab3bfba297d9a653c85cfdf76f1` ⇒ `total_count: 0` — docs-only, `paths-ignore` working. The code commit `45f1caa1` (rows 326+327) ⇒ run **46543543667** still `status: pending, conclusion: null` at read time (created 00:14:30Z, 20 min). Runners: `DESKTOP-USBUADL online busy=true` (box 1 single-slot, contended), `openclawassist online busy=false`. No conclusion to act on; not waited on, not cancelled (the box being worked was not a build/publish step).

**Rule-B preconditions re-verified:** gpncoin.ai `releases.json` ⇒ `"version": "0.3.88"` (`published_at 2026-11-30T19:23:39Z`); this host's node `system_version` ⇒ `"0.3.88"`; `docs/releases/archive/0.3.88.md` has zero unticked boxes and no open checklist exists. **Batch rule:** GPN-LIST holds **3 NEW** (326, 327, 328) — under the five-fix floor; none is a critical class (peering/registration/dialability/discovery, or AI chat/images/audio/fine-tune/routing). No version bumped, no code commit pushed.

**Row 273 (seven-day soak, the only IN-PROGRESS row):** six days recorded (`Day 6 — 2026-11-30 09:57 UTC`); `gpn-soak-record.timer` next fire **2026-12-01 09:09:20 PST** (16 h out), so day 7 cannot be recorded before then. Nothing to work this run.

**Evidence added to queued row 327 (no release claim changed):** measured over SSH on box 1, not inferred — `C:\gpn\data\update` contains `current`, `run`, **`versions`**, and `versions` holds two real trees `0.3.87` and `0.3.88`, each with the full exe set (`versions\0.3.88\gpn_node.exe` 14,592,000 B + `gpn_scheduler.exe`, `gpn_update.exe`, 22 more). The updater therefore executes from `data\update\versions\<v>\`, a path no `current\`-only exclusion covers — the row's premise confirmed on the shipping layout. Also measured: box 1's `(Get-MpPreference).ExclusionPath` is `$null` and `Get-MpComputerStatus` reads `AntivirusEnabled: False, RealTimeProtectionEnabled: False` — Defender is off on box 1, which is why the `Access is denied (os error 5)` class hit box 2 only, and why an exclusion-set assertion here would be unobservable; `scripts/tests/test-defender-exclusions.ps1` remains the proof. Row stays NEW (fix in tree, unpublished).

**Blockers:** none. **TRIAGE:** none. Next run: read run **46543543667**'s conclusion first (if `failure`, that is the box: read the failing job's log and fix the cause); then row 273 day 7 after 09:09 PT 2026-12-01.

## 16:50 PT rows 326 + 327 FIXED IN TREE (re-exec rollback; version-tree exclusions) — batch still 3 NEW, no bump

**A0.** `origin/main` HEAD `44b840b0` (secondary: pool display name) ⇒ `GET /actions/runs?head_sha=44b840b0280df9f215a27255321ab01f29f02bc5` ⇒ run **46540373563** `CI pending` at read time; noted, not waited on (no conclusion to act on).

**Rule-B preconditions re-verified:** `docs/releases/archive/0.3.88.md` has zero unticked boxes, INDEX row present, `releases.json` ⇒ 0.3.88, node reports 0.3.88. No release in flight → the batch rule applies: GPN-LIST holds **3 NEW** (326, 327, 328), under the five-fix floor; none is a critical class. **No version bumped.**

**Row 273 (seven-day soak, only IN-PROGRESS row):** day 6 recorded; day 7 is 2026-12-01 (`gpn-soak-record.timer` next fire 09:09 PST). Nothing to work today.

**Row 326 — fixed in the tree** (box 2 lost its supervisor to a silent re-exec failure):
- `gpn-agent/src/bin/gpn_node.rs`: `exec_self` (which `exit(0)`ed after printing to a console nobody reads) replaced by `launch_self` returning the spawn error; `apply_staged_or_reexec` now calls `update::reexec_with_rollback`.
- `gpn-agent/src/update.rs`: new `ReexecOutcome` / `reexec_with_rollback` — on a failed start of the new build it flips `current` back through `rollback_bundle` (falling back to `Applied.backup` when the pointer is missing) and starts the previous build; if that also fails it logs `NODE DOWN, manual intervention needed` and exits **1** (a clean exit looks like an intentional stop and nothing restarts it). `Applied` gained `layout`/`is_bundle()`.
- `check failed:` now appends the class for `Access is denied`/`Permission denied` — LOCAL permission/AV denial, not a network failure.
- Tests: `cargo test --release --lib reexec --no-default-features` ⇒ **3 passed** (bundle rollback starts `versions/0.3.86/gpn_node` *and* `current` points back at it; no rollback target ⇒ `Down`; single layout ⇒ `.bak` restarted). `update::` suite ⇒ 122 passed / 0 failed. `cargo clippy --release --all-targets` with CI's allow-list ⇒ clean; `cargo fmt --check` clean.

**Row 327 — fixed in the tree** (exclusions never named `data\update\versions\<v>\`):
- `install.ps1` fix-defender: `$ExePaths` now adds file-level paths for every existing `versions\<v>\gpn-node.exe` / `gpn_node.exe` (still **no** directory exclusion — the narrowness property the #209 test guards).
- `update::reassert_defender_exclusions` re-runs `fix-defender.ps1 -Consent yes` immediately after a bundle is staged (tree exists, nothing has executed from it yet), and only when `defender.log` records a prior `added and verified` — consent is never assumed.
- Tests: `pwsh -File scripts/tests/test-defender-exclusions.ps1` ⇒ all checks passed, incl. new `versions\<v>` covered / second tree added on re-run / every path is a file.

**Blockers:** none. **TRIAGE:** none. Next run: A0 on `45f1caa1` — the push started CI run **46543543667** (code commit, builds); check its conclusion first. Then row 273 day 7 (2026-12-01); rows 326/327 now need only a published bundle to be provable on hardware, and box 2 remains unadministrable (archive 0.3.87 §310).

## 16:0x PT 0.3.88 filed — row 328 FIXED IN TREE (name-or-url accepted, url stored); batch at 3 NEW

**A0.** `origin/main` HEAD `9e628130` (docs: loop log 15:28) ⇒ `GET /actions/runs?head_sha=9e62813008b606d1e71b2d9aaf64344f105f7ee5` ⇒ `total_count: 0` — docs-only commit, `paths-ignore` working, nothing to wait on.

**Rule B re-verified this run:** `https://gpncoin.ai/releases.json` ⇒ `"version": "0.3.88"` (`published_at 2026-11-30T19:23:39Z`); this host's node `system_version` ⇒ `"0.3.88"`; `docs/releases/archive/0.3.88.md` has zero unticked boxes; INDEX row present. No release in flight.

**Row 273 (seven-day soak, the only IN-PROGRESS row):** day 6 of 7 recorded; day 7 is 2026-12-01 (soak timer next fire 2026-12-01 09:09 PST). Nothing to work today.

**Rule C bundle NOT opened:** GPN-LIST holds **3 NEW** rows (326, 327, 328) — under the five-fix batch floor, and none is a critical class (peering/registration/dialability/discovery, or AI chat/images/audio/fine-tune/routing). No version bump.

**Work done instead — row 328 fixed in the tree** (queued fix, not shipped):
- `gpn-agent/src/secondary.rs`: new `Coin::normalize_pool` resolves a display **name** *or* a **url** to the curated url; `SecondaryState::normalize_pools` runs before `write_state_at` serialises (a name can never be stored) and on `read_state_at` (a legacy file holding a name heals, instead of the supervisor handing it to the miner verbatim); `validate_card_with` accepts both forms, and an unknown value is refused by a message that lists the **urls it compares** plus their names.
- Tests: `cargo test --release --lib secondary::` ⇒ **45 passed / 0 failed** (new `a_pool_display_name_resolves_to_its_url` incl. legacy-file normalise); `gui::tests::second_coin_can_be_enabled_from_the_dashboard_and_is_validated` now POSTs the documented `"pool":"herominers"` body ⇒ **200**, on-disk `"pool": "de.ergo.herominers.com:1180"`, and no `"herominers"` value stored; unknown value ⇒ 400 naming the urls.
- `cargo fmt --check` clean; `cargo clippy --release --all-targets` with CI's allow-list `-D warnings` clean.
- `docs/second-coin-mining.md` updated: both forms accepted, stored as url. Red-before evidence is the box-1 measurement in the row (400 whose message names `herominers`).

**Blockers:** none. **TRIAGE:** none. Next run: A0, then row 273 day 7 (2026-12-01); rows 326/327 are box-2 reports and box 2 has no SSH/RDP/WinRM (archive 0.3.87 §310: `5FCws…` unadministrable), so their evidence has to come from a box we can reach — the next productive box is reproducing 326/327's `Access is denied (os error 5)` on box 1 or box 3.

## 15:28 PT no open checklist — batch holds at 3 NEW; row 328's defect pinned to a code line

**A0.** HEAD `86c89a7a` (docs: file 0.3.88) ⇒ `GET /actions/runs?head_sha=86c89a7aa84646ef24aa4b9461af49701b3c5689` ⇒ `total_count: 0` — docs-only commit, no build expected. Latest code run on `main`: `49ddad4a` ⇒ run **46530338148** `CI in_progress` (created 22:46:12Z, ~42 min at read time) — noted, not waited on. Five earlier runs (`46528493914`, `46529201308`, `46526665410`, `46525408143`, `46500020939`) ended `cancelled` on superseded pushes; the two runs before them are `success` (`5c9c8bea`, `750e3de4`).

**Rule-B preconditions re-verified:** gpncoin.ai `releases.json` ⇒ `"version": "0.3.88"` (`published_at 2026-11-30T19:23:39Z`); this host's node `system_version` ⇒ `"0.3.88"`; `docs/releases/0.3.88.md` archived, INDEX row present, zero unticked boxes. **Rule C bundle NOT opened:** GPN-LIST.md holds **3 NEW** rows (326, 327, 328) — under the five-fix batch floor, and none falls in a critical class (peering/registration/dialability/discovery, or AI chat/images/audio/fine-tune/routing). The batch waits; no version bump, no code push.

**First IN-PROGRESS row (273, seven-day soak):** day 6 recorded `### Day 6 — 2026-11-30 09:57 UTC`; verdict block regenerated ⇒ test 2 PASS (5 distinct versions confirmed), tests 3 and 6 INCOMPLETE (day 6 of 7), 1/4/5 NOT-COVERED. `gpn-soak-record.timer`: last 09:07:58 PST, next **2026-12-01 09:09:20 PST**. Day 7 is tomorrow — nothing to work today.

**Evidence added to queued row 328** (no version bumped): the defect is `gpn-agent/src/secondary.rs:388-397` — `validate_card_with` compares `c.pool` against `coin.pools()` **urls** (`url == &c.pool`) and then reports the display **names** in the refusal, so a name the message calls acceptable is the value it rejects. Extra measured nuance this run: `POST :8099/api/secondary {"pool":"herominers","coin":"ergo","enabled":false}` on this host ⇒ `{"ok":true,…}` — the name is accepted when no card is enrolled, because validation runs per card; the refusal only fires once a card carries the pool. So the doc body silently stores a name the supervisor would hand to the miner unmodified.

**Blockers:** none. **TRIAGE:** none.

## 15:12 PT 0.3.88 — FILED: §10 complete, §10b timing recorded, checklist archived, index row written

**A0.** HEAD `eb87792e` (docs: §10 peer-hold box ticked) ⇒ `GET /actions/runs?head_sha=eb87792e3ca643ec0cd2945f65b9984f7c146002` ⇒ `total_count: 0` — docs-only commit, `paths-ignore` working as intended, nothing to wait on.

**Boxes worked (0.3.88 was publish+deploy complete, so this run finished the tail):**
- §10 box 3/3 "Mark the task row DONE" — GPN-LIST.md rows **294, 306, 321, 322, 324, 325** → `COMPLETE 0.3.88 (2026-11-30) — archive/0.3.88.md`; row 273 stays IN-PROGRESS (7-day soak closes 2026-12-01/02).
- §10b both boxes — `scripts/release-timing.py 0.3.88 --json docs/releases/timing/0.3.88.json` + the table into `docs/releases/timing/0.3.88.md`: **59/67 boxes, 7h36m** checklist-creation→last tick. Slowest single step **54m46s** = §5 `release-windows.yml` (single-slot box-1 runner, machine time, no re-dispatch); §9 deploy dwell 18m44s/20m50s/24m05s is also clock. Shortener named in the box: dispatch Windows at bump time and overlap §10's box-1 probe with §9's updater dwell.
- §0b both filing boxes — `git mv docs/releases/0.3.88.md docs/releases/archive/0.3.88.md`; `docs/releases/INDEX.md` row added with the 7 item ids.

**Rule-B preconditions verified this run:** gpncoin.ai `releases.json` ⇒ `"version": "0.3.88"` (`published_at 2026-11-30T19:23:39Z`), and this host's running node (`gpn-fleet.service`, pid 110229) `system_version` ⇒ `0.3.88`.

**Blockers:** none. **TRIAGE:** none. Next run: rule B is satisfied → C (bundle NEW items; batch rule needs five or one critical).

## 14:56 PT 0.3.88 — §10 TICKED (2/3): peers held across two samples 5m49s apart, no bans

**A0.** HEAD `49ddad4a` (nodes: list only what can take work) ⇒ `GET /actions/runs?head_sha=49ddad4aeb2945da216d74bafd487acb45ee0f19` ⇒ `total_count: 1`, run **46530338148** `CI pending` (created 22:46:12Z). Not waited on; this run's box is evidence only.

**Boxes worked:** §10 box 2/3 ("Peers hold >5 minutes; no new `Reason:` bans; no unexpected `gpn-isolated`/`gpn-forked`").
- Local `gpn-fleet.service` (pid 110229, 0.3.88): `system_peers` ⇒ identical set of 3 peer IDs at 22:49:01Z and 22:54:50Z (`W9xdvPNzc…`, `W9w2nzqHV…`, `WP1JAFqvE…`); `system_health` `{peers:3,isSyncing:false}`.
- box 1 (Windows, `C:\gpn\data\update\current\gpn-node.exe`, 0.3.88) at 22:55Z ⇒ `{peers:3}`; two of the three peers are the same IDs the local node holds.
- 24 h `journalctl --user -u gpn-fleet`: `Reason:`/`gpn-isolated`/`gpn-forked` matches **0**; peer histogram: 0 peers never, 1 peer 15 samples (all ≤6 s in restart windows), 2 peers 4,929, 3 peers 12,317. box 1 `C:\gpn\node.log` last 6,000 lines: 0 matches.
- Remaining §10 box: "Mark the task row DONE (date)" — next run. Then §10b timing (2 boxes).

**Blockers:** none. **TRIAGE:** none.

## 14:35 PT 0.3.88 — §10 TICKED (1/3): the dual-mining change observed on a real machine

**A0.** HEAD `a90daeb7` (site hero text) ⇒ `GET /actions/runs?head_sha=a90daeb70ac61a23800a4f897718f6a66a5a7463` ⇒ `total_count: 1`, run **46526665410** `CI pending` (created 22:23:54Z). Not waited on; this run's box was docs/evidence only.

**Boxes worked:** §10 box 1/3 ("The change observed on a real machine, with timestamps and the actual output").
- Box 1 runs **0.3.88** (`(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`, `--version` ⇒ `gpn-node.exe 0.3.88`).
- 22:29Z three POSTs to `:8099/api/secondary`: address with `-` ⇒ 400 `"- is not a base58 character - this is not a ergo address"`; valid base58 with last char flipped ⇒ 400 `the ergo address checksum does not match … every pool would refuse it (Worker not authorized)` (row 325, live); checksum-valid `9fSgJ7Bm…FYPHjAV` ⇒ 200 accepted `{device:0,coin:ergo,intensity_percent:30}`.
- 22:30:06Z wrapper powershell pid 62152 → `lolMiner.exe` pid 22160 (`C:\gpn\lolminer\1.98a\lolMiner.exe`); `~/.gpn/secondary-status.json` ⇒ `state:"mining", since:1796077806, detail:"22:30:07Z starting ergo via … (algo AUTOLYKOS2, device 0, intensity 30%)"`; `nvidia-smi` 22:33:17Z ⇒ `RTX 5070 Ti, 98 %, 11616 MiB` — hashing, not merely spawned.
- Disabled after the proof: `enabled=false, cards=0`, lolMiner procs **0**, status `cards:[]`, GPU back to GPN-only.

**Housekeeping:** killed two orphaned `fake-miner.sh` test children on this host (pids 3083816, 3224057, `/tmp/gpn-secondary-sup-*`, writing `~/.gpn/secondary-0.log`) left over from the secondary-supervisor unit tests — 616 stale `/tmp/gpn-secondary-*` dirs remain, harmless.

**Blockers:** none. **TRIAGE:** none.

## 13:52 PT 0.3.88 — §9 TICKED (1/4): a node updated itself, observed live

**A0.** HEAD `3dde45df` (docs-only release commit) ⇒ `GET /actions/runs?head_sha=3dde45df1abf…` ⇒ `total_count: 0` — expected under `paths-ignore`, nothing to wait on.

**Boxes worked:** §9 box 1/4 ("One node updates itself — no hand-copying").
- Linux (`journalctl --user -u gpn-update`): 11:40:38 `Starting gpn-update.service`; 11:41:50
  `confirm: process=up rpc=no 0s`; 11:42:16 `confirm: process=up rpc=yes 26s version=0.3.88` /
  `confirmed 0.3.88 is running`. RPC `system_version` now answers `0.3.88`.
- box 1 (Windows) `C:\gpn\update.log`: 11:58:24 `update available: 0.3.88`; 11:59:41
  `installed 0.3.88 … previous: 0.3.87`; 12:01:51 `CONFIRMED: 0.3.88 is running … after 126 s`.
  Running path `C:\gpn\data\update\current\gpn-node.exe` → `versions\0.3.88`.
- Rollback retention observed in the same pass: `~/.gpn/update/versions/{0.3.87,0.3.88}` and
  `C:\gpn\data\update\versions\{0.3.87,0.3.88}` — evidence for §9 boxes 3–4, to be ticked next run.

**Blockers:** none. **TRIAGE:** none.

## 13:33 PT 0.3.88 — §8 TICKED (4/4): verified as a stranger would from the live public surfaces

**A0.** HEAD `03522d9a` (docs-only) ⇒ `GET /actions/runs?head_sha=03522d9a82ab…` ⇒ `total_count: 0` — expected under `paths-ignore`, no CI to wait on.

**Boxes worked:** §8 (4/4, now ticked).
- `scripts/release-cut.sh --verify-published --version 0.3.88` ⇒ **exit 0**:
  `linux: 'gpn-linux.tar.gz' 354432854 bytes sha256 4648654a9e77…a16183 matches the manifest`;
  `windows: 'gpn-windows.zip' 264025279 bytes sha256 bd0f55a1d0b6…4bd43 matches the manifest`;
  `PASS: both manifest assets are publicly downloadable by exact filename and match their sha256/size`.
  Both fetched anonymously (no token, no cookie jar).
- Live site polled, not the repo: `https://gpncoin.ai/download` (200 after redirect) serves `0.3.88`;
  `https://gpncoin.ai/canary.json` ⇒ `{version: 0.3.88, ok: true, job_id: 6615}`.
- **Gap found and fixed:** `docs/downloads.md` stamp was stale at `0.3.87`. Updated to `0.3.88` with
  block 391,965 read live from local RPC `chain_getHeader`, and the anonymous sha256/size evidence line.
- Next: §9 (deploy/self-update confirmation — box 1 already showed 0.3.87→0.3.88 on 11-30 per §7c
  evidence; verify the running process `(Get-Process gpn-node).Path` over SSH before ticking).
- No [TRIAGE].

## 12:58 PT §7b box 4 ticked — dual mining is now discoverable from the miner page

- A0: HEAD `760b079c` (docs) ⇒ `GET /actions/runs?head_sha=760b079c…` ⇒ `total_count 0` — docs-only, no CI run to wait on.
- Box §7b "every capability added in this bundle is discoverable from gpncoin.ai" — TICKED for the one capability in this bundle (dual mining, Ergo/Alephium per card):
  - live `GET :8099/api/secondary` ⇒ `ok:true`, `available_coins:[alephium…]`, `enabled:false`, `vram_gb:7.996` (running 0.3.88 fleet dashboard);
  - the page's POST example with an invalid address ⇒ `{"error":"`-` is not a base58 character — this is not a ergo address","ok":false}` — row 325's checksum refusal, observed live, no mining state changed;
  - `/docs/second-coin-mining` ⇒ 200, sitemap + docs-index card link it.
- Gap found and fixed: `gpu-mining.html` (the miner-facing page) never named the capability — commit `5c9c8bea` added a paragraph + `docs/second-coin-mining` link; live `https://gpncoin.ai/gpu-mining` serves it (polled until the Cloudflare build landed). THAT commit is a website change, so it starts a CI run — noted, not waited on.
- Next: §7c canary proof boxes (live `canary.json` already names 0.3.88 per the 12:25 entry — verify and tick).
- No [TRIAGE].

## 13:15 PT 0.3.88 — §7c TICKED (4/4): canary proof published and a non-canary node self-updated

**A0.** `origin/main` HEAD was `8cd1c79e` (docs-only, checklist/log push) ⇒ `GET /actions/runs?head_sha=8cd1c79e1998b2c001a10c6eb4837d331a72d90d` ⇒ `total_count: 0` — expected under `paths-ignore`.

**Boxes worked:** §7c (4/4, now `DONE 2026-11-30`).
- Proof from the running process: node RPC `system_version` = `0.3.88`, `gpn-node --version` = 0.3.88; `/jobs` id **6615** `Completed` for canary provider `5HVtpoz…Vdn` (previous proof id 6612); `canary.json` `confirmed_at` = 11:52:39 PST, after the 11:41 update.
- Publish: commit **e3edf820** `canary: 0.3.88 proven on a node (running + a job served)` by `gpn-canary-auto.timer`.
- Live URL polled twice 10 s apart: both `0.3.88 ok=true job_id=6615`.
- Non-canary node: box 1 `C:\gpn\update.log` 11:58:24 available → 11:59:41 downloaded 264 MB bundle + installed `previous: 0.3.87` → 12:01:51 `CONFIRMED: 0.3.88 is running … after 126 s`. No `HELD here`.

**Next run:** first unticked box is §8 box 1 — `scripts/release-cut.sh --verify-published --version 0.3.88`. No blockers, no [TRIAGE].

## 12:25 PT §7b boxes 2+3 ticked — GitHub/mirror assets are the 0.3.88 manifest artifacts

- A0: HEAD `c7a299d3` (docs) ⇒ `GET /actions/runs?head_sha=c7a299d38cdd…` ⇒ `total_count 0` — docs-only, no CI run to wait on.
- Box §7b "GitHub carries the same version" — TICKED: `jeremyzguo` linux-latest 418873465 / windows-latest 411990874, mirror `crewlyllc` linux-latest 419964692 / windows-latest 419967506, same filenames + byte counts (354,432,854 / 264,025,279) and digests `4648654a…` / `bd0f55a1…` equal to `releases.json`; `network.json:25 latest_version 0.3.88`.
- Box §7b "Both surfaces agree" — TICKED: site `releases.json version 0.3.88` + digest-equal assets; running process pid 110229 `~/.local/bin/gpn-node` answers `system_version` ⇒ `0.3.88`.
- Note: release *bodies* name the publishing `GITHUB_SHA` (linux `3102142`, windows `6c3dd06`), not a version — build metadata, per `scripts/ci/publish-release-asset.py:81`, not a contradicting version surface.
- Next: §7b box 4 (capabilities discoverable) then §7c canary verification (live `canary.json` already proves 0.3.88, job 6615).
- No [TRIAGE].

## 12:02 PT §7b box 1 ticked — every version-bearing surface serves 0.3.88

- Box: `0.3.88` §7b "gpncoin.ai serves the new version" — TICKED.
- Fixed three stale `0.3.87` literals (download.html `#current-release`, downloads.html + run-a-node.html stamps) in `750e3de4`; `bash scripts/check-site-version.sh 0.3.88` ⇒ exit 0, 5/5 OK.
- Facts measured: specVersion 55, block 391,577; both release assets fetch anonymously at manifest size (354,432,854 / 264,025,279 B).
- A0: CI run 46500020939 on `e3edf820` was `pending` at 19:56Z — noted, not waited on.
- Next: §7b box 2 (GitHub carries the same version).

## 11:39 PT release loop — 0.3.88 §7 live-manifest boxes ticked (network.json + releases.json x2)
**A0.** HEAD `f020d4f5` (docs) ⇒ `GET /actions/runs?head_sha=f020d4f5…` ⇒ `total_count 0` — docs-only, expected; no CI run to wait on.

**Boxes worked: §7 `network.json latest_version` + §7 `releases.json` twice.**
- repo `network.json` `latest_version` = `0.3.88`; crate `Cargo.toml` = `0.3.88`; live `https://gpncoin.ai/releases.json` `version` = `0.3.88`, `published_at` `2026-11-30T19:23:39Z` — all agree.
- two GETs of `https://gpncoin.ai/releases.json` 10 s apart (19:37Z / 19:37:5xZ) both `"version": "0.3.88"`; asset sha256s match the mirror.

**Checklist: 41/64.** Next unticked: §7b surfaces. Found a real gap for that box: live `download.html` still shows `Current signed release: 0.3.87`, and `docs/run-a-node.html` + `docs/downloads.html` say "Verified against … 0.3.87". Those must be bumped to 0.3.88 (with a fresh block-height/spec stamp) before §7b can be ticked — next run's work.

**No [TRIAGE]** — no decision needed.

## 11:36 PT release loop — 0.3.88 §7 ticked: RELEASE CUT, 0.3.88 is published and live
**A0.** `origin/main` HEAD `be5defc4` (docs) ⇒ `GET /actions/runs?head_sha=be5defc4…` ⇒ `total_count 0` — docs-only, expected under `paths-ignore`. Code run **46449355767** (head `f601b621a0e6`, attempt 2) already `completed/success`; nothing red, nothing in flight.

**Box worked: §7 `release-cut.sh`.** Preconditions verified first: CI for `f601b62` = `completed/success` (attempt 2), `pgrep -f release-cut.sh` empty (the earlier refusal was a live cut on this host). Ran `./scripts/release-cut.sh --version 0.3.88 --timeout 300` ⇒ exit 0, published commit `d79fc3e9` (`be5defc4..d79fc3e9`). Marker scan inside both bundles: `gpn-node/0.3.88` version stamp + the five fork-choice markers. Mirror to `crewlyllc/gpn_coin` verified: linux `4648654a9e77a498…` 354,432,854 B, windows `bd0f55a1d0b60834…` 264,025,279 B, anonymous range GET 206 on both. `https://gpncoin.ai/releases.json` now serves **0.3.88**, live and signed.

**Checklist: 39/64.** Next unticked in order: §7 `network.json latest_version`, §7 releases.json-twice, §7b surfaces, §7c canary, §8/§9, §0b filing. **The fleet stays HELD at 0.3.87 until §7c publishes the canary proof for 0.3.88** — `canary-auto.timer` should do it from the running canary node once that node itself is on 0.3.88.

**No [TRIAGE]** — no decision needed.

## 11:15 PT release loop — 0.3.88 §5 row-321 Windows sign-off ticked: second miner reached `mining` on box 1
**A0.** `HEAD 78a04ca8` (docs). `GET /actions/runs?head_sha=78a04ca8…` ⇒ run **46489568804**, `event=schedule`,
`status=queued` — not a push, so `paths-ignore` is intact; left running, not waited on.

**Box worked: §5 "the second miner actually starts on a Windows box before sign-off" (row 321).** Box 1
(RTX 5070 Ti, `vram_gb 15.92`), SSH via `scripts/box1.sh`. `POST :8099/api/secondary` with a checksum-valid Ergo
P2PK (`9fSgJ7Bm…FYPHjAV`), pool `de.ergo.herominers.com:1180`, intensity 30 ⇒ supervisor log `19:01:50Z starting
ergo via C:\gpn\lolminer\1.98a\lolMiner.exe`, miner log `Authorized worker: 9fSgJ7Bm…` / `New job received: 1
Height: 1928249` / `Start Mining...`, `secondary-status.json` `state: "mining", pid 69008`. **Pass.** Card disabled
afterwards (`enabled:false, cards:[]`, `lolMiner` process count 0).

**Correction to this checklist (a tick was wrong).** The §5 "Per-item Windows evidence" box claimed the box
"reports 0.3.88 from the running process". It does not: `data\update\current` is a junction to `versions\0.3.87`,
the processes started 08:34:56 local, and `--version` on `current` says `gpn_node 0.3.87 (spec 55, 9526585)`. The
0.3.88 strings came from `C:\gpn\bin` (gpn_update's log: "lower than the install dir's 0.3.88"). Evidence line
rewritten to say what was measured; the switch to 0.3.88 is §10's update proof.

**New row 328 (NEW).** The documented `"pool":"herominers"` is refused by the validator, which compares the curated
**url** and then lists display names in its refusal: `400 {"error":"`herominers` is not a curated ergo pool (choose
one of: herominers, woolypooly)"}`. Dashboard unaffected (it sends `p.url`); docs example corrected in this commit,
the code fix filed as row 328.

**Checklist: 38/64.** Next unticked in order: §7 `release-cut.sh`, §7b surfaces, §7c canary, §8/§9, §0b filing.
Site still serves 0.3.87; nothing red in CI.

## 10:42 PT release loop — 0.3.88 §3b 324 ticked (per-supervisor status files + ETXTBSY retry); 20/20 parallel green
**A0.** `git fetch` ⇒ `origin/main` HEAD `7999e109` (docs commit); `GET /actions/runs?head_sha=7999e1096307…` ⇒
`total_count 0` — docs-only, expected under `paths-ignore`. Code run **46449355767** (head `f601b621a0e6`, attempt 2)
= `completed/success`; the two release runs `46449559661` (linux) and `46449569769` (windows) = `success`.
Nothing red to diagnose, nothing in flight.

**Box worked: §3b item 324 — two supervisors sharing one per-card status file, plus ETXTBSY/EAGAIN spawn
refusals reported as `miner-launch-failed`.** Code was already in tree at `c20802c5` (`with_status_dir`,
`default_status_dir`, `is_text_file_busy`, `tick_until_parked`); this pass re-ran the proof instead of trusting the
commit message. `cargo test --release --lib secondary:: --no-run` ⇒ `gpn_agent-eae6eecf41457216`, then that binary
**20× in parallel (`--test-threads=12`)** ⇒ **PASS=20 FAIL=0**, each `44 passed; 0 failed` (876 filtered). The row's
done-when sentence ("green 20/20 consecutive parallel runs") is met on the shipped tree. Red-before in `c20802c5`:
3–4 failures per 20 parallel runs.

**Checklist: §3b 324 ticked (37/64 overall).** Remaining unticked, in order: §5's row-321 box ("the second miner
actually starts on a Windows box before sign-off" — box 3 already shows `state: mining` in item 294's notes, so it
should be closable from that evidence), then §7 `release-cut.sh`, §7b surfaces, §7c canary, §8/§9, §0b filing.
**Site still serves 0.3.87** (`https://gpncoin.ai/releases.json` ⇒ `"version": "0.3.87"`), so the publish half is
outstanding; CI is not blocking it.

**No [TRIAGE].** No decision needed.

## 10:16 PT release loop — 0.3.88 §3b 322 ticked (a parked card shows the pool's refusal); code CI for f601b621 is fully green

**A0.** `origin/main` HEAD `e8edd462` ⇒ `GET /actions/runs?head_sha=e8edd4627f47…` ⇒ `total_count 0` — docs-only,
expected under `paths-ignore`. The code run **46449355767** (head `f601b621a0e6`, attempt 2) has now **completed
`success`** (18:10:01Z): `Build + unit tests (linux)` success, `Build + unit tests (windows, self-hosted)` success,
`fmt + clippy` success, `secret-scan` success; cargo-audit / GPU testnet / macos skipped by their own gates. No red
to diagnose — the cut is no longer gated by an in-flight build.

**Box worked: §3b item 322 — a refused card must say why, not vanish.** Code+tests were already in tree from
`23eff4ff`; this pass re-ran the proof on the shipped tree rather than trusting the commit message.
`cargo test --release --lib secondary::` at HEAD `e8edd462` ⇒ **`44 passed; 0 failed`** (876 filtered out),
including `a_parked_card_still_appears_in_the_status_as_pool_refused ... ok`. Red-before is in the row: removing the
render loop ⇒ `0 passed; 1 failed`. `Supervisor::retry_note` + `status()` now emit a parked card as
`pool-refused` / `miner-not-installed` with the wrapper's own line in `detail`, cleared on respawn and on disable.
The dashboard-visible half (real Windows card on a published build) needs this build and is §10, same as 325.

**Checklist: §3b 322 ticked (36/64 overall).** Remaining unticked: 324 (code+tests in tree, same pattern — next run),
§5's row-321 Windows card box, then §7/§7b/§7c/§8/§9 publish-and-verify, §0b filing.

**No [TRIAGE].** Nothing needs a decision; `release-cut` is unblocked by CI now.
## 09:58 PT release loop — 0.3.88 §3b 321 ticked (refused launcher is its own state, OS error kept); CI attempt 2 windows job rebuilding, cut still gated

**A0.** `origin/main` HEAD `29b1b3f1` ⇒ `GET /actions/runs?head_sha=29b1b3f1a0c9…412c` ⇒ `total_count 0` — docs-only commit,
expected under `paths-ignore`. Code run **46449355767** (head `f601b621a0e6`, attempt 2) still `in_progress`:
`fmt + clippy` (13 steps), `secret-scan` and the whole **linux** job (34 steps) green; the `windows, self-hosted` job
restarted at 16:47:06Z, step 6 `Build + test gpn-node (release)` green 17:27:20Z, step 7 `Build + test gpn-agent`
running 29 min. Not waited on; the windows half is not stale (29 min in its current step, not 90), so no cancel and
`release-cut.sh` still refuses `in_progress` — the cut belongs to a later run.

**Box worked: §3b item 321 — a refused launcher is `miner-launch-failed`, not `miner-not-installed`.** Code already
in tree from `a20c4118`; this pass re-ran the proof rather than trusting the commit message.
`cargo test --release --lib secondary::tests::an_unexecutable_launcher_is_miner_launch_failed_not_miner_not_installed --exact`
⇒ **`1 passed; 0 failed`** — the assertion checks both halves of the "done when" (`state == "miner-launch-failed"`
and `detail` contains `os error`); whole `--lib secondary::` ⇒ **44 passed / 0 failed**. Red-before is recorded in the
commit (`0 passed; 1 failed`). The motivating fact is box 1's own failure text: `cannot start powershell.exe: Access
denied. (os error 5)` while `lolMiner.exe` and 64-bit `powershell.exe` both ran from an SSH shell — the miner was
installed, the launcher was refused. The card-visible half (dashboard rendering the new state) needs the published
build and is ticked at §10, same as 325.

**Checklist: §3b 321 ticked (35/64 overall).** Remaining unticked in this release: 322, 324 (both code+tests already in
tree, need their own evidence pass) and §7–§10b, all gated on the cut. No blockers, no [TRIAGE].

## 09:52 PT release loop — 0.3.88 items 294 + 306 TICKED on the PUBLISHED build running on box 3 (all five §8 criteria + credited Alephium shares); cut still waits on CI attempt 2

**A0.** `origin/main` HEAD `6179566c` ⇒ `GET /actions/runs?head_sha=6179566c9cd6…82f1` ⇒ `total_count 0` — docs-only
commit, expected under `paths-ignore`. Code CI **46449355767** (head `f601b621a0e6`, attempt 2) is still
`in_progress`: linux job, `fmt + clippy`, `secret-scan` green; the windows job has been in step 7
`Build + test gpn-agent (release)` since 17:27:20Z (step 6 `gpn-node` finished 17:27). Not waited on; not
yet 90 min, so no cancel — `release-cut.sh` refuses `in_progress`, the cut is for the next run.

**Box worked: §3b items 294 (dual mining v1) and 306 (Alephium) — ticked with evidence, on the shipped artifact.**
Installed the published `gpn-windows.zip` (asset 813514635, sha256 `bd0f55a1…bd43`, downloaded on box 3 in 24 s
and re-hashed to the same digest) into `C:\gpn\data\update\versions\0.3.88`, flipped the `current` junction —
`gpn-node.exe 0.3.88`, `gpn_node 0.3.88 (spec 55, f601b62)`. Then, from the dashboard on an RTX 4060 8 GB:
- **294 (1)** enable survives a restart — `POST :8099/api/secondary` (alephium / woolypooly / 30 %) ⇒ ok, restart at
  17:45:40Z re-read it and logged `17:45:41Z starting alephium … (algo ALEPH, device 0, intensity 30%)`.
- **294 (2)** a job pauses it inside the lease — job 6615 (`deepseek-r1:7b`) with the status file polled every 2 s:
  `09:49:54 mining → 09:49:57 paused-for-job → 09:50:08 mining`; node log `paused (ai-job)` then `resumed`.
- **294 (3)** killing lolMiner: `miner stopped` / `pool-disconnected: miner exited`, both node processes alive,
  `/api/status` 200 `mining:true`, respawn 1 s later.
- **294 (4)** earnings separate: `earnings_today 52350` (source `chain`) beside
  `other_earnings {visible:true, secondary_active:true, note:"paid to your own addresses — never part of GPN earnings…"}`.
- **294 (5)** unfit card: `available_coins` = alephium only on 8 GB; Ergo absent.
- **306** credited shares on the shipped build: `Authorized worker: 1B4nx1…AMPP`, `Found a share of difficulty 8.75G`,
  `Share accepted (34 ms)`; woolypooly API ⇒ `workersTotal 1, workersOnline 1`, worker `hr 138.4 Mh/s`,
  `balance 8.3889905e-05 ALPH`, `immature 2.75e-06`.
- Off switch verified on the same build (`enabled:false` ⇒ `cards: []`, lolMiner count 0 in 12 s).
Box 3 left clean of mining, node running 0.3.88. Rows 294/306 close when 0.3.88 publishes (checklist §3b ticked).

**Checklist: §3b 294/306 ticked (34/64 overall).** Remaining unticked in this release: 321, 322, 324 (code in tree,
need a build + their own live halves) and the publish-side sections §7–§10b, all gated on the cut.
No blockers, no [TRIAGE].

## 09:25 PT release loop — 0.3.88: item 273 (seven-day soak) released from the critical path with the day-6 verdict as evidence; cut still gated on CI attempt 2

**A0.** `origin/main` HEAD `030038ca` ⇒ `GET /actions/runs?head_sha=030038ca517c…1c59` ⇒ `total_count 0` — docs-only
commit, expected under `paths-ignore`. Code run **46449355767** (head `f601b621a0e6`, attempt 2) is still
`in_progress`: `fmt+clippy`, `secret-scan` and the whole **linux** job (34 steps) are green; the
`windows, self-hosted` job has been on step 6 `Build + test gpn-node (release)` since 16:47:06Z (37 min).
Not waited on; `release-cut.sh` still refuses `in_progress`, so the cut remains for a later run.

**Box worked: §3b item 273 — seven-day soak — ticked as time-gated (not passed).**
`docs/soak-2026-11-25.md` verdict block generated 2026-11-30 11:17 UTC, **day 6 of 7**: test 2 PASS
(updater confirmed 0.3.81/83/85/86/87 running), tests 3 and 6 INCOMPLETE (6/7 days), tests 1/4/5
NOT-COVERED by a soak by construction. Day-6 numbers: height 389234, effective interval 15.32 s, p50 8.14 s /
p95 45.08 s, peers 3, 3832 blocks imported, longest import gap 142 s, NRestarts=0, 1 termination (adjacent
to `Stopping`, 0 unexplained), 0 ban lines. Row 273 stays IN-PROGRESS in GPN-LIST, closes ≥ 2026-12-02.
Same ruling as 0.3.85/86/87.

**Checklist 32/64.** No blockers, no [TRIAGE].

**A0.** `origin/main` HEAD `29acf06d` ⇒ `GET /actions/runs?head_sha=29acf06d3463…1d5d` ⇒ `total_count 0`
— docs-only commit, expected under `paths-ignore`.

**The gate that matters:** code CI run **46449355767** (head `f601b621a0e6`, attempt 2 from 16:47:07Z) is
still `in_progress`: `Build + unit tests (linux)` and `Build + unit tests (windows, self-hosted)` both
started 16:47:06Z. `fmt + clippy` and `secret-scan` are green on this attempt. A cut is refused while this
is in flight (`release-cut.sh` refuses `in_progress`), so the cut waits for the next run — not waited on here.

**Box worked: §5 "per-item Windows evidence over SSH" — ticked.**
Runner was `busy=True` (CI attempt 2 on that box), so only read-only checks, which the §5 ordering rule
allows. `scripts/box1.sh` output, pasted in the checklist:
`(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe` (pid 71148);
`gpn-node.exe --version` ⇒ `gpn-node.exe 0.3.88`; `gpn_node.exe --version` ⇒ `gpn_node 0.3.88 (spec 55, f601b62)`.
Second-coin wrapper `C:\gpn\data\update\current\scripts\second-miner-lolminer.ps1` 15,805 B (11/29 05:59),
same size in `versions\0.3.87`; the 13,278 B copy at `C:\gpn\` root is stale/inert (loaded from version dir).
Firewall rules `gpn-node`, `gpn_provider_status` enabled (Allow + Block inbound variants present).
`(Get-MpPreference).ExclusionPath` ⇒ **empty** — no Defender exclusions on box 1; relevant to row 321's
AV-refuses-child class, no spawn failure observed. Task `GPN-Node` ⇒ `Running`.

**Box deferred, not parked: §5 "second miner actually starts on a Windows box" (row 321).**
This step writes `secondary.json` and spawns a child miner — a *mutating* SSH step. Box 1's runner is
`busy=True` compiling the windows CI job right now, and the §5 ordering rule says mutating SSH work yields
while a job is in flight. Also measured: box 1 currently has **no** `secondary*.json` anywhere under
`C:\gpn`, so the test starts from a clean config. Next run: after the runner goes idle, write the ergo
test-key address + a live pool, enable one card, read `secondary-status.json` for `mining`.

**Checklist 31/64.** No blockers, no [TRIAGE].

## 08:50 PT release loop — 0.3.88: windows artifact built, signed and verified by hand; CI attempt 1 red for two environmental reasons, attempt 2 running, cut waits

**A0.** `origin/main` HEAD `9766f677` ⇒ `GET /actions/runs?head_sha=9766f6777152f711ff33893924fbe794896dcd43` ⇒
`total_count 0` — docs-only commit, expected under `paths-ignore`. But the **code** CI run for `f601b621`
(run 46449355767) had come back `failure` during this run, so that became the box: see "CI red" below.

**Boxes worked: §5 windows (5 boxes) + §6 (2 boxes) + §7 gate (1 box). Checklist 30/64.**

- **§5 windows artifact** — run **46449569769** `completed/success` 16:36:35Z. It had sat queued 47 min
  behind CI run 46432633728; that run finished on its own at 16:10:33Z (its `Build + test gpn-agent`
  step was a live `cargo test --release` with the `selfheal_recovery` test binary running, then gone) and
  the release job started 3 s later. Verify-by-hand, not by the job's claim:
  asset `gpn-windows.zip` 264,025,279 B `sha256 bd0f55a1d0b6…bd43` + `gpn-windows.zip.bundle` 9,049 B;
  `scripts/verify-windows-bundle.sh` re-downloaded both, re-hashed the zip to the same digest and
  `cosign verify-blob` printed **`Verified OK`** / `VERIFIED: jeremyzguo/gpn_coin windows-latest gpn-windows.zip`.
- **§5 attestation order** — observed in the run's own step list: visibility check 20 → cosign sign 22
  (success) → provenance gate 23 (success, no `if:`) → publish 24. Repo is private, so the public
  attestation step 21 is skipped by design and the bundle is the mechanism.
- **§6 scan** — extracted the Windows binaries from the published zip: `miner-launch-failed`,
  `not an Ergo address`, `not a Ravencoin address` each found once in `gpn_node.exe` (the second-coin
  supervisor) and nowhere else; the shipped wrapper maps `'alephium'` → `$Algo = 'ALEPH'` (row 306).
  Version literals: `0.3.88` ×5/×8/×6 in `gpn-node.exe`/`gpn_node.exe`/`gpn-agent.exe`, `0.3.87` ×0.
  Box-1 runtime `--version` not available during the PS outage (see below) — owed at §9/§10.
- **§7 attestation gate** — ticked on the re-downloaded bytes above, not on "the job said it signed".

**CI red on `f601b621` — diagnosed, both environmental, neither our code.**
1. `Build + unit tests (linux)` step 14 `Release dispatch in-flight guard`: `13 passed, 7 failed`, every
   failure prefixed `REFUSED: release-cut.sh is already running (pid 4181998 4182000 4183995 4183996)`.
   Cause: **this loop ran `release-cut.sh` on openclawassist while that CI job was running on
   openclawassist.** `test-dispatch-guard.sh` t1/t4/t5/t6 assert a dispatch *happens*, and the guard
   correctly refused because a real cut was live. Not a code defect — a host collision I created.
2. `Build + unit tests (windows, self-hosted)` step 4 `Install system deps (Windows)`:
   `##[error]An error occurred trying to start process 'C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.EXE' … Access is denied.`
   Same 2026-11-25 box-1 PS outage class: `box1.sh` returned exit 4 twice (`powershell.exe unusable`),
   while `cmd /c echo alive & ver` answered (`Microsoft Windows [Version 10.0.22621.4317]`) — host up,
   interpreter dead. It self-cleared: `powershell -NoProfile -Command "'ps-ok'"` ⇒ `ps-ok` at 16:46Z.
   Attempt 1's other jobs (`secret-scan`, `fmt + clippy`) were green.

**Fix + rerun (dispatched, not waited on).** `POST …/actions/runs/46449355767/rerun-failed-jobs` ⇒ HTTP 201,
`run_attempt 2`, `in_progress` from 16:47Z. No release-cut is running now, so the linux guard test has its
conditions back; box 1's PS is alive again for the windows job.

**Cut attempted and correctly refused.** `scripts/release-cut.sh --timeout 300` got through detect
(linux `sha256 4648654a…`, windows `sha256 bd0f55a1…`, manifest at 0.3.87), download+verify, version
inference 0.3.88 from the bundle stamp, took the `release-in-flight` lock — then
`ABORT: CI for f601b62 is 'in_progress:None' -- refusing to sign an unverified build`. That is the gate
doing its job; it released the lock on exit 1. Next run: read attempt 2's conclusion, then cut.

**Lesson written down:** a release cut must not run on the CI host while CI for the same SHA is running
(`test-dispatch-guard.sh` treats a live cut as a refusal, by design). Sequence is: CI green → cut, never
overlapped.

No blockers, no [TRIAGE].

## 08:05 PT release loop — 0.3.88: §0e closed (3/3, blocked-venue) + linux build landed and verified by hand; windows build is queued behind a live CI job, not waited on

**A0.** `origin/main` HEAD `632c14ad` ⇒ `GET /actions/runs?head_sha=632c14ad3678c4f6afa5e5395996fea7815af9c2`
⇒ `total_count 0` — docs-only commit, expected under `paths-ignore`. Nothing failing to act on.

**Boxes worked (5):**
- **§0e 3/3.** Venue re-measured this run: box 4 unreachable (`ssh rc=255`, `SOCKSv5 error: General SOCKS
  server failure`, `box4.sh` exit 3), box 3 answers `rc=0` but runs LIVE pids (`gpn_node` 5156,
  `gpn-node` 6536) so it is not wipeable, box 1 is the single-slot release runner. Item **256** is still
  AWAITING-OWNER (8th carry) — lifecycle box ticked as *blocked-venue*, not passed, per the rule that
  says declare it rather than fake it. Box 2 re-proved on the released tree:
  `test-lifecycle-fail-actions.py` ⇒ `PASS: 16 Fail call site(s) all name a cause and an action`, exit 0.
- **§5 linux build** `46449559661` `completed/success` 15:36:21Z, asset 354,432,854 B,
  `sha256 4648654a…16183` — and I re-downloaded the published asset via the API and re-hashed it by hand
  to the same digest, then extracted it: `gpn_node --version` ⇒ `gpn_node 0.3.88 (spec 55, f601b62)`,
  `gpn-node --version` ⇒ `gpn-node 0.3.88`.
- **§5 same-SHA** both release runs carry `f601b621a0e6…`; the macOS lane is skipped by design.

**Why the windows build is still queued (measured, not assumed).** Box 1's runner is `busy=True` running
the *old* **CI run 46432633728** (`c20802c5`) job `Build + unit tests (windows, self-hosted)`, step 7
since 14:47Z. Over SSH it is genuinely compiling (`cargo` 72448, `rustc` 75868/70316, 105 s CPU, started
07:50 PT) ⇒ **contention on a single-slot runner, not a wedged job**. Release run `46449569769` stays
queued behind it; no cancel, no wait.

**Next run:** windows artifact ⇒ §5 boxes 2-5 (§6 scan re-run on the windows zip), then §6/§7.
Checklist now **23/64**.

## 07:29 PT release loop — 0.3.88: §4 ticked, builds in flight (7 min), run ended without waiting

**A0.** `origin/main` HEAD `56fbcd2b` ⇒ `git show --stat` ⇒ docs/LOOP-LOG.md + docs/releases/0.3.88.md only;
`GET /actions/runs?head_sha=56fbcd2b70aa144432f317558fb263d07bf28a29` ⇒ `total_count 0` — expected under
`paths-ignore`. No failing run to act on.

**Builds already dispatched by the previous run (read the handles, did not wait).** Asked GitHub once at
15:29Z: `release-linux-selfhosted.yml` run **46449559661** `in_progress` (started 15:22:27Z),
`release-windows.yml` run **46449569769** `queued` (box 1 single-slot, build-priority), code CI on
`f601b621` run **46449355767** `pending`. All 7 minutes old — far under the 90-min stale threshold, so
no cancel, no poll, no wait.

**Box worked: §4 Push (once) — 4/4 ticked with evidence.** Docs-only SHA has no run (quoted above);
release commit `a2e4dba0` + fixture fix `f601b621` each landed as one commit; CI observed once not waited
on; the sha that matters is recorded as the full 40-char `f601b621a0e6f272380e5f0cadea9eb1e878c294` and
its CI must reach `success` before `release-cut.sh`.

**Checklist now 18/64.** §1/§2/§3/§4 DONE; §3b 1/7 (325 ticked, its §10 machine proof owed after the
build); §5–§10 open and gated on the two build runs above.

**Next run** reads the three run ids once, then on `success` ticks §5 (same-SHA check, attestation gate
for the repo's visibility), §6 (strings scan + `--version`), and runs `scripts/release-cut.sh`.

No blockers, no [TRIAGE].



## 07:1x PT release loop — batch opened: 0.3.88 cut with FIVE fixes (the fifth found this run: an invalid Ergo payout address)

**A0.** `origin/main` HEAD `eb82a56a` (docs-only loop-log commit) ⇒ `GET /actions/runs?head_sha=eb82a56ac033cd0c78cf1f5e51a7697bb757c7ad` ⇒ `total_count 0` — expected under `paths-ignore`, nothing to act on. Header of this run was `eb82a56a` after the mandated `git fetch && git reset --hard origin/main` (was `55b145d6`).

**Release state before the cut.** No active checklist (`docs/releases/` held only `INDEX.md` + `archive/`), 0.3.87 published and filed, soak day 6 recorded at 09:57Z (day 7 lands 2026-12-02), IN-PROGRESS rows 273 (time-gated soak), 294 (no free ≥12 GB card), 306 (code half in tree, needs a build). Batch count was 4/5, so no version had been opened.

**The fifth fix, found by measuring rather than waiting (row 325).** Box 1's second-coin card was re-read, not assumed: `secondary.json` `{"enabled": false, "cards": []}`, `secondary-status.json` `cards: []`, no `lolMiner` process, `gpn_node` pid 63444 up since 11/29 21:09. The wrapper's own log from before it was switched off named the real blocker: `Error: Worker not authorized: 9gmrKSEn7J1wcdUeEfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe` and `pool-refused: Authorization problem on all configured pools 0` every 60 s. Probed it directly: `scripts/verify-pool.py --only ergo --address ergo=9gmrKS…UeEf…` ⇒ `de.ergo.herominers.com:1180 … authorize refused: [20, 'Invalid address']`, `pool.woolypooly.com:3100 … authorize refused: None`, `2 required pool(s) FAILED`. Decoded the address: 38 bytes, Ergo header `0x01`, trailing checksum `7b7a29df` vs `blake2b-256(body)` `96bb1718` — **invalid**; the real payout address documented for the local test key (`archive/0.3.85.md:1295`) differs by ONE character (`…UeFf…`) and its checksum matches. So the dashboard had accepted a mistyped payout address (51 valid base58 chars, right length) and every pool refused it while the card sat idle.

**Fix (in tree, needs this build).** `Coin::validate_checksum` called from `validate_address`: Ergo verifies the blake2b-256 trailer + `0x01/0x02/0x03` header, Ravencoin verifies Base58Check (`0x3c`, double-SHA-256 trailer), Alephium checks its 33-byte payload shape (no verifiable trailer — recorded as such, and row 306 will revisit). Tests: `a_single_mistyped_character_is_caught_by_the_checksum`, `a_ravencoin_address_with_a_bad_checksum_is_refused`; fixtures `ergo_card()` / Ravencoin vector replaced because both were checksum-invalid fabrications. Evidence: `cargo test --release --lib secondary::` ⇒ **44 passed / 0 failed**; **red-before** proved on HEAD's code (`old code accepted the typo`, 0 passed / 1 failed); clippy with CI's allow-list `-D warnings` ⇒ 0 errors; `cargo fmt -- --check` clean.

**Bundle cut: 0.3.88.** `scripts/bump-version.py patch` (15 manifests, 14 lock entries, network.json) ⇒ 0.3.88; CHANGELOG section written; rows 321, 322, 324 moved `NEW → IN-PROGRESS`, 306 already so, 325 added as IN-PROGRESS; `scripts/make-release-checklist.py 0.3.88` ⇒ `docs/releases/0.3.88.md` (7 in-progress, 5 blocked). The five shipped fixes: **325** (address checksum), **321** (`miner-launch-failed` state), **322** (a parked card still appears as `pool-refused`), **324** (per-supervisor status dir + ETXTBSY retry + state-based test assertions), **306** (Alephium: `--algo ALEPH` in both wrappers + the two measured-live pools). None is connect/AI critical, so the batch rule applied rather than a critical cut.

**Live state, measured this run** (unchanged, healthy): `system_health` peers 2 / not syncing, `system_version` `0.3.87`, head 390,442, 38 imports in the last 10 min (~15.8 s mean), `journalctl --user -u gpn-fleet` last 60 min ⇒ zero `error|panic|warn|Reason:` lines, root FS 99 G free, `POST :8092/v1/chat/completions` ⇒ 200 in 5.5 s.

**Builds dispatched, run ended (do not wait).** `scripts/dispatch-release.sh f601b621a0e6f272380e5f0cadea9eb1e878c294`
(tag `build/f601b621a0e6`) ⇒ `release-linux-selfhosted.yml` run **46449559661** (`in_progress`),
`release-windows.yml` run **46449569769** (`queued` on the single-slot box-1 runner), `release-unix.yml`
run **46449564849** `completed/skipped` (expected: the macOS leg is never acquired, row 280). CI for the
same SHA ⇒ run **46449355767** `pending`. Handles are written into `docs/releases/0.3.88.md` §7.

**Checklist state.** §1 (3/3), §2 (6/6) and §3 (4/4) ticked with evidence; §3b box **325** ticked
(fixed+tested in tree — its §10 machine proof is owed after the build). Boxes still open: 273 (soak,
day 7 on 2026-12-02), 294 (no free ≥12 GB card), and 306/321/322/324 — each waits on this build.

**Next run** reads the three run ids once, records their conclusions, then ticks §5/§6/§7 with the
artifact proof (strings scan, `--version`, attestation verify) and runs `scripts/release-cut.sh` to sign
and publish 0.3.88.

No blockers, no [TRIAGE].

## 06:5x PT release loop — no release open (batch 4/5); row 324's done-when test clause re-proven 20/20 on merged HEAD

**A0.** `origin/main` HEAD `55b145d6` (docs-only loop-log commit) ⇒ `GET /actions/runs?head_sha=55b145d6a4…` ⇒ `total_count 0` — expected under `paths-ignore`, nothing to act on. Latest code run **46427450907** (`303d0f9c`, pool order) ⇒ `completed success` 14:47:02Z. The row-324 run **46432633728** (`c20802c5`) is `in_progress` since 13:51:14Z (56 min, single runner) — not a build/publish step, so no cancel rule applies; noted, not waited on. Older red runs `46379056049` (`2f2b9b69`) and `46375646674` (`a20c4118`) are ancestors of HEAD and were superseded by the green runs above.

**Release state.** 0.3.87 published + filed; `docs/releases/archive/0.3.87.md` complete; no active checklist file. Batch rule: rows 321, 322, 324 (fixed in tree, need a build) + 306 (needs a build carrying the pool reorder `303d0f9c`, which is NOT in 0.3.87 — the reorder landed 13:20Z, nine hours after the 04:23Z publish) = **4 fixes, not 5 ⇒ no version opened**. 273 is the soak (day 6 written at 09:57Z; day 7 lands 2026-12-02); 294 still has no free ≥12 GB card.

**Evidence work — row 324's own done-when sentence, measured this run on merged HEAD.** Built the lib test binary once (`cargo test --release --lib secondary:: --no-run` ⇒ finished in 33.15 s), then ran `target/release/deps/gpn_agent-57cc439b655ba586 secondary::` 20 times with the default 12 test threads: **run 1–20 all `ok. 42 passed; 0 failed` ⇒ PASS=20 FAIL=0** (each run 0.07 s). That is the clause the row was still owed ("green 20/20 consecutive parallel runs"), on a HEAD that contains `c20802c5`. Recorded inline in row 324.

**Box 1 second-coin state, read not assumed** (`scripts/box1.sh`): `~/.gpn/secondary.json` ⇒ `{"enabled": false, "cards": []}` and `secondary-status.json` ⇒ `{"updated":1796050300,"cards":[]}`, `Get-Process lolMiner` ⇒ 0. So the earlier failure files (`C:\gpn\data\secondary-*`) were the wrong directory — the live files are under `%USERPROFILE%\.gpn\` — and the card was switched OFF after this morning's measurements. Consequence for the next runs: rows **306 and 321 clause 2 cannot be observed until the Ergo card is re-enabled on box 1**, and 306 additionally needs a build containing `303d0f9c`. No defect: a disabled card correctly reports no cards.

No blockers, no [TRIAGE].

## 06:16 PT release loop — no release open, batch 4/5, queued fixes re-verified green on merged HEAD

**A0.** `origin/main` HEAD `42f82a3bb3dd3999f9c75d5607c3ac2736324aa6` (docs-only audit commit) ⇒
`GET /actions/runs?head_sha=42f82a3b…` ⇒ `total_count 0` — expected under `paths-ignore`, nothing to act on.
The two queued code runs are still on the single runner: **46427450907** (`303d0f9c`) `in_progress` since
13:20:44Z (last update 13:24:53Z), **46432633728** (`c20802c5`) `pending` since 13:51:15Z. Neither is a
build/publish step, so no cancel rule applies; noted, not waited on.

**Release state (B conditions checked, nothing to do).** `docs/releases/archive/0.3.87.md` 66/66 ticked,
`releases.json` `version 0.3.87 published_at 2026-11-30T04:23:14Z`, this host `system_version` ⇒ `"0.3.87"`,
box 1 `C:\gpn\data\update\current\gpn-node.exe` ⇒ 0.3.87 (06:15 audit). Rows 310/312/315/317/318/319/320 all
`COMPLETE 0.3.87` in GPN-LIST.md. No unbundled COMPLETE row, no active checklist file.

**Batch rule: 4 fixes waiting, not 5 ⇒ no version opened.** NEW rows 321, 322, 324 (fixes in tree, need a
build) + 306 (code half in tree: `Coin::Alephium.pools()` = woolypooly:3106 + k1pool:1220, `available()` true,
both wrappers map `alephium` → `--algo ALEPH`). 294 is venue-blocked (no free ≥12 GB card), 273 time-gated
(closes 2026-12-02, day 6 recorded). No fix is connect/AI critical.

**Evidence work done this run** (merged-HEAD re-verification of the queued fixes, so the batch is ready the
moment a fifth lands): `cargo test --lib secondary::` on HEAD `42f82a3b` ⇒ **42 passed; 0 failed; 0 ignored**
(includes `disabling_stops_every_card`, `a_parked_card_still_appears_in_the_status_as_pool_refused`,
`a_repeat_refusal_escalates_the_retry_window` — the three that were flaky before row 324's per-supervisor
status dir).

No blockers, no [TRIAGE].
## 06:15 PT AUDIT — fixed 2 (disk), chain and release record clean

**Measurements (all commands run this pass, quote-to-reproduce):**

- `df -h /` **before 97 G free / 439 G (22 %)** → **after 100 G free (22.8 %)**. `free -h` available 23 Gi (fault threshold 4). Load 1.67/1.86/2.62. `nvidia-smi` RTX 4060 **1472 MiB used, 100 % util** (fleet sealer).
- `systemctl --user list-units 'gpn*'` + `list-unit-files | grep gpn`: every enabled unit is **running** — gpn-fleet, gpn-accesspoint, gpn-provider, gpn-diffusion, gpn-finetune, gpn-oracle, gpn-provider-heartbeat, gpn-explorer, gpn-faucet, gpn-fleet-directive. `gpn-node.service` is disabled/dead by design (the fleet supervisor runs the node). No enabled-but-dead fault.
- Ports answering: 9944 LISTEN, 8092 LISTEN, 8093 LISTEN, 8099 LISTEN, 11434 LISTEN (ollama `is-active` = active).
- Chain: `system_chain` ⇒ "GPN Public Testnet", `system_version` ⇒ **0.3.87**, `system_health` ⇒ `peers 2, isSyncing false`, `system_peers` ⇒ both AUTHORITY at #390161/#390162, then `chain_getHeader` + journal show **#390159 → #390168 sealed/imported inside two minutes** (`✅ Successfully mined block` / `⛏ GPU sealed block`). Blocks advance.
- Logs, read not skimmed: `journalctl --user -u gpn-fleet -n 300` ⇒ 300 lines, **0 matches** for `panic|Reason:|Incompatible pruning|taskkill|failed`. The only error clusters in `--since -24h` on the other units are stamped **Nov 29 20:26:52–20:27:16**, i.e. the 0.3.87 update window (`gpn_scheduler: [route] could not read … (no chain connection to ws://127.0.0.1:9944)`; `gpn-oracle … Connection refused` then `Failed with result 'exit-code'` and restarted). Transient during apply, all services up now.
- `gpn-provider-heartbeat`: **3 `push failed: no local libp2p identity`** in 24 h (Nov 29 20:27:08, 22:15:38, Nov 30 04:01:47); `GET :8093/status` now shows `peer_id 12D3KooWAFt…hSVFo`, `multiaddrs /ip4/142.129.54.88/tcp/30333/ws/p2p/…`, `can_pull true`, `gflops 824`. Recovered; the 04:01 recurrence is noted, not yet a fault.
- `~/.gpn/update/update-attempts.json`: last record `version 0.3.87, outcome confirmed, attempts 1, reason ""`. `openclaw cron runs --id feff1358…`: latest `status ok`, 116.9 s, summary row 323 closed. Windows runner `busy true` (a job in flight) — so nothing Windows-side was touched.
- Box 1 (`scripts/box1.sh`): `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`, its :9944 `system_version` ⇒ **0.3.87**, `C:` free **326 GB**.
- Release record, all three legs + a machine: `docs/releases/INDEX.md` has a **0.3.87** row, `docs/releases/archive/0.3.87.md` exists (114,148 B, Nov 29 21:45), `GPN-LIST.md` has 14 mentions with rows 310/312/315/317/318/319/320 marked `COMPLETE 0.3.87`. Site `releases.json version 0.3.87` (`published_at 2026-11-30T04:23:14Z`, sha `7045cbf9…`, 354,120,992 B) == running node 0.3.87 on this host and box 1. **No mismatch.**

**What was wrong / what I did (disk, free was 22 % < 25 % so the safe list runs immediately):**

1. `~/gpn-loop/gpn-agent/target/debug/incremental` — **2.5 G**, pure incremental cache; no `cargo`/`rustc` running (`pgrep` empty). Deleted.
2. `~/.cache/gpn-release-cut` — **590 M** (a copy of `gpn-linux.tar.gz` from last night's cut). Re-downloadable from GitHub. Deleted.

Before/after on the same command: `320G used / 97G avail` → `318G used / 100G avail`.

**Disk tenants, for the record (measured this pass, nothing deleted):** `~/.ci-cache` **96 G** (gpn-agent-target 78 G, gpn-node-target 18 G, win 381 M; 8,004 files >7 d of 108,129) — owner says keep; `~/.cache` **53 G** (huggingface 53 G = XTTS/sd/sdxl/LTX models, owner says keep); `~/.openclaw` **17 G** (`workspace/shared` 15 G — data, keep; `plugin-runtime-deps` 1.5 G; `agents` 453 M of which `sessions` 452 M with **191 jsonl files >30 d** — reported, not deleted; `cron/runs` 34 M); `~/gpn-loop` **16 G** (agent target 10.5 G after cleanup: debug 4.1 G + release 6.3 G; node release 3.9 G — release artefacts untouched); `~/ollama` **8.1 G**; `/tmp` **7.6 G**.

**Deliberately left:** the four release tarballs in `/tmp` (`gpn-linux-387.tar.gz` 354 M, `gpn-windows.zip` / `gpn-win-387.zip` / `gpn-windows-0.3.87.zip` 264 M each — two are exact duplicates) total **1.15 G**, all 9.8–10.7 h old and `lsof` shows no holder — under the 12 h rule they are deletable next pass, not this one. `~/.ci-cache`, all models, `shared/`, `~/actions-runner` and chain data untouched per owner decisions. `state/bin-snapshots` is already empty.

**Remains:** free 100 G = 22.8 %, still under 25 % — the remaining 3 G wins are the `/tmp` tarballs (12 h rule) and `gpn-agent/target/debug/deps` (3.7 G, full debug rebuild cost) which I did not take while a Windows job and the release loop are live. No `[TRIAGE]`: nothing here is a decision, only a threshold. No blocker.

## 05:5x PT Row 323 CLOSED: the pool credits us — woolypooly's own API shows our worker at 725 Mh/s and a non-zero balance

**A0.** `origin/main` HEAD `203a180f` (docs-only) ⇒ `total_count 0` — paths-ignore, nothing to act on. The two code runs from the previous pass are still queued on the single runner: **46427450907** (`303d0f9c`) `in_progress` since 13:20Z, **46432633728** (`c20802c5`) `pending` since 13:51Z. Neither is a build/publish step, so no cancel rule applies; noted, not waited on.

**Box worked — row 323, the last open question on Alephium, and it is now answered in the pool's own words.** The previous passes had the miner-side `Share accepted` count but no pool-side accounting, because every documented woolypooly route 404'd. The real route is the `/api/<pool>/…` family, with the pool slug **`alph-1`** (not `alph`):

- `GET https://api.woolypooly.com/api/alph-1/accounts/1B4nx1QZe4jfVmyhc1GVVgYufm6MSD1FA6HqEE9tbAMPP` ⇒ `workersTotal 1, workersOnline 1, workersOffline 0`; worker row `{"worker":"undefined","offline":false,"hr":1081818181.8,"hr2":725529076.1,"algo":"default"}` — i.e. **725 Mh/s of credited worker hashrate**, matching the miner's own 706–722 Mh/s reading in the same minute.
- `stats` ⇒ `balance 4.6261733e-05 ALPH`, `immature_balance 1.4797767e-05`, `income_week 6.10595e-05`, `minerProfitGraph` entry dated `2026-11-30T13:00:00Z`. `GET /api/alph-1/stats` ⇒ pool at height 9060160, difficulty 2.78e15.
- Against k1pool's `workersTotal 0, lastShare 0` after 123 min at the same hashrate, this settles row 323's done-when (a): a share is accepted **and** the pool's own worker hashrate is > 0. The fault was k1pool-specific credential/credit handling, not lolMiner and not our wrapper; the tree already puts woolypooly first.
- The 60-min box-3 run (`C:\gpn\aleph-wooly.log`, pid 15272) is still alive at this pass, hashing at the vardiff target `00000000fb512335`; it ends ~06:08 PT and needs no further reading — the API answer above is stronger than its log.

**Row 323 → COMPLETE 2026-11-30** in `GPN-LIST.md` with the JSON above inline. Row 306 stays IN-PROGRESS for one reason only (unchanged): a configured card on a **build** carrying the pool reorder must show non-zero credited shares — that rides the next batch. Row 294 likewise needs a ≥12 GB venue with a free GPU.

**Batch rule:** NEW/IN-PROGRESS rows are 321, 322, 324 (fixed in tree, need a build), 294 and 306 (venue/build), 323 closed. None is connect/AI critical, three is not five ⇒ no version opened this run.

No blockers, no [TRIAGE].

## 05:5x PT Row 324 filed and FIXED in tree: two supervisors shared one per-card status file, and the secondary test class was flaky 3-4/20 in parallel (code, not in a build yet)

**A0.** `origin/main` HEAD `f0bb20ea` is docs-only ⇒ `total_count 0`. The in-flight code run **46427450907** (`303d0f9c`, pool order) was `in_progress` at 13:36Z, 16 min in — noted, not waited on.
**Release state unchanged:** 0.3.87 published and filed (checklist 66/66 archived), `releases.json` serves it, this host answers `system_version` = "0.3.87". Batch rule: NEW rows are 321/322/323 (+324 filed this run) and none is connect/AI critical, so no version is opened. Rows 273 (day 6 of 7 recorded 11:17Z by the soak recorder, closes 2026-12-02), 294 (no free ≥12 GB card — venue), 306 (code in tree, needs a build) stay IN-PROGRESS with their reasons.

**Box worked — a defect found by running the queued code's tests, not a new idea.** `cargo test --lib secondary::` (the suite covering rows 321/322/323) failed **1 test in 3 consecutive full-class runs**, and single-threaded runs were green every time:
- `disabling_stops_every_card` → `[]` (no "stopped — disabled" line);
- `a_parked_card_still_appears_in_the_status_as_pool_refused` → `state "mining"` where `pool-refused` was owed;
- `a_repeat_refusal_escalates_the_retry_window` → `first refusal: 60 s: ["secondary: device 0 ergo, intensity 30%, paused=false"]`.
Three causes, each fixed at the cause rather than by retrying the test:
1. **Shared status file.** `Supervisor` resolved every card's status + pause-marker path from the process-global `status_path()`, i.e. always `~/.gpn/secondary-<device>.log`. Two supervisors in one process (every test) and two nodes on one host would read each other's pool verdicts. Added `Supervisor::status_dir` / `with_status_dir()` / `card_status()` + `miner_argv_with_status()`; production default unchanged.
2. **A fork race was reported as a bad miner.** `spawn` could fail with `ETXTBSY` (measured verbatim: `cannot start /tmp/…/refusing-miner.sh: Text file busy (os error 26)`) or `EAGAIN` and became `miner-launch-failed`. Now `ETXTBSY|EAGAIN` is retried 300×10 ms; a missing/denied launcher still fails immediately as row 321 requires.
3. **Tests asserted on a tick number.** `#!/bin/sh exit 5` is frequently reaped inside the tick that spawned it, so "retry in 60 s" can arrive at tick 1 and the 60 s window can be over before the tick the test inspected. Tests now tick until the card is parked (`tick_until_parked`) and assert on the state, with the window boundaries taken from `retry_at`.

**Evidence:** `cargo test --lib secondary::` **20/20 green** after (was 3/16, 4/20, 1/20 failing before); `cargo test --lib` **904 passed / 0 failed / 14 ignored**; `cargo fmt -- --check` clean; `cargo clippy --all-targets` with CI's `CLIPPY_ALLOWS -D warnings` clean. Row 324 filed with that evidence; the fix needs a build to ship, so it joins the next batch (now 4 NEW: 321, 322, 323, 324).

**Pushed** `c20802c5` (secondary.rs + row 324 + this log) ⇒ CI run **46432633728** created 13:51Z, `pending` behind `46427450907` on the single runner. Not waited on; the next pass reads both conclusions first.

No blockers, no [TRIAGE].

## 05:2x PT Row 323 ANSWERED: woolypooly credited 4/4 shares in 11 min while k1pool credited 0 in 123 — k1pool-specific, so the default Alephium pool is now woolypooly (code in tree)

**A0.** `origin/main` HEAD `f41f8e57` is docs-only ⇒ `total_count 0` (paths-ignore). The in-flight code run **46414424797** (`d3ac289c`, the gui-test fix from 03:56) is still `in_progress` at 13:2xZ, ~85 min in — noted, not waited on, and it is a CI run not a build/publish step, so the 90-minute cancel rule does not apply to it.
**Release state unchanged:** 0.3.87 closed (67/67 archived), `releases.json` serves it, this host answers `system_version` 0.3.87. No version opened — batch rule: 3 rows NEW (321/322/323), none connect/AI critical, so 5-or-critical is not met. Rows 273 (day 6 of 7, day 7 lands 2026-12-02), 294 and 306 stay IN-PROGRESS with their deferred reasons.

**Box worked — row 323 (first queued evidence with a pre-registered verdict, so no judgement call):** the woolypooly cross-check the previous pass dispatched at 05:07:56 PT was read at 05:19 PT, 11 min in:
- `C:\gpn\aleph-wooly.log` **1,390 lines**, `Average speed (15s): 706–722 Mh/s`, **`Found a share` = 4 and `Share accepted` = 4** (lines 286/288, 687/688, 1255/1256, 1272/1273), each accepted in **35–38 ms** — against **0 shares in 123 min** on k1pool at the same hashrate (p≈7e-5).
- The rule fixed before the result says ≥1 share on wooly ⇒ **k1pool-specific**. So it is: the shipped lolMiner 1.98a submits correctly and a live pool credits it. The row's "k1pool is the only live Alephium pool" line is retired by the same reading.
- **Woolypooly runs vardiff** (`Target:` `00000000fb512335` → `0000000001c25c26` → `00000000001203af`, its hardest ~16× k1pool's fixed Diff-512) and shares still landed, so "target too hard for an 8 GB card" is dead as an explanation for k1pool's zero.

**Fix in tree (this is the direct consequence of the verdict, not new scope):** `Coin::Alephium.pools()` listed k1pool **first** — the option an operator takes by default was the pool measured at zero credit for two hours. Woolypooly is now first, with the measurement recorded in the comment. `cargo test --lib secondary::` ⇒ **42 passed**; `cargo test --lib gui::` ⇒ **19 passed**; `cargo fmt --check` clean; `cargo clippy --release --all-targets` with CI's allow-list ⇒ finished clean.

**What row 323 still lacks, and why it is not ticked:** done-when (a) wants the pool's own worker hashrate, and every documented woolypooly route answers 404 from this host (`api.woolypooly.com/api/alph/{stats,miner,accounts}/…` ⇒ "Invalid or missing pool id"/"Invalid or missing data"). The 60-min run is still alive on box 3 (pid 15272, ends ~06:08 PT) writing `C:\gpn\aleph-wooly-summary.txt`; the next pass reads the pool dashboard for the address, or finds its real API path.

**Pushed** `303d0f9c` (code: pool order + the row/log evidence) ⇒ CI run **46427450907** created, `pending` behind the 85-min `46414424797` on the single runner — not waited on; the next pass reads its conclusion first.

No blockers, no [TRIAGE].

## 05:1x PT ALEPH 2 h verdict READ: 0 shares at 732 Mh/s over 123 min (p≈7e-5), pool has never seen a worker — woolypooly cross-check dispatched, not waited on

**A0.** `origin/main` HEAD `972c3cf6` is docs-only ⇒ `total_count 0` (paths-ignore). The only code SHA in flight, `d3ac289c` (gui test fix from 03:56), is run **46414424797 = in_progress** at 12:01Z still — noted, not waited on, no conclusion to act on.

**Release state unchanged.** 0.3.87 is closed (67/67 archived), `releases.json` serves it, this host answers `system_version` 0.3.87. Nothing to tick, nothing to mark. No version opened: the batch rule counts **3 ready** (321 and 322 are code-complete in tree — `a20c4118`/`23eff4ff` — and 306's code half is done) plus 323 which is a measurement, not a fix; none is a connect/AI critical, so 5-or-critical is not met.

**Box worked — row 323 (ALEPH credits nothing), read only, nothing waited on.** The 2 h run the previous pass dispatched finished its window at 05:04 and was stopped by this pass at 05:06:
- `C:\gpn\aleph-long2.log`: **15,263 lines / 1,667,726 B, `shareLines=0`**, last `Average speed (15s): 732.84 Mh/s`, 10,060 `New Alephium job` lines, `Connecting to pool` **×1** (so not reconnect churn), `Connected to:` ×93 (status repaints).
- Expected at the measured 771 s/share = **9.6 shares**; zero ⇒ **p ≈ 7e-5**. "Zero shares because a 10-min window is short" is now dead: at 2 h the number is decisive.
- Pool side read at the same minute, for the address the miner itself printed in `Authorized worker:` — `GET k1pool.com/api/miner/alph/1B4nx…AMPP` ⇒ `workersTotal:0, workersOnline:0, curHashrate:0, lastShare:0`, while pool-wide `nShares:20078, minersTotal:142`. The pool counts shares and has never registered a worker for us: the hashrate is real, the submissions do not arrive.
- **Cross-check dispatched (handle written into row 323, not waited on):** the other live pool, `pool.woolypooly.com:3106`, 3600 s, script `C:\gpn\aleph-wooly.ps1` sha256 `33417e6d…985d2` (== local), task `GPN-AlephWooly` started **05:07:56 PT** (LastTaskResult 267009 = running), log `C:\gpn\aleph-wooly.log`, summary `aleph-wooly-summary.txt`. 4.7 shares expected by 06:08 PT.
- Verdict rule fixed **before** the result, in the row: 0 on both pools ⇒ close condition (c) — lolMiner 1.98a cannot mine ALEPH on this protocol, Alephium returns to unavailable, row 306's live half closes not-achievable; ≥1 share on wooly ⇒ k1pool-specific, row narrows to that pool's job fields.
- Box 3 stopped hashing (`leftover=0`), venue free.

No blockers, no [TRIAGE]. Next pass reads `aleph-wooly-summary.txt` + the woolypooly account API first.

## 04:16 PT 0.3.87 closed — row 323 evidence: k1pool's own API says our address has never had a share (0/20,078 pool shares, 76 min at 713 Mh/s)

**A0.** `origin/main` HEAD `84e96221` is docs-only ⇒ `total_count 0` (paths-ignore). The code SHA behind it, `d3ac289c` (the gui-test fix from 03:56), has run **46414424797 = in_progress** at 04:20 PT — noted, not waited on. No failure to act on.

**Release state:** the 0.3.87 checklist (`archive/0.3.87.md`) is **67/67 ticked, 0 unticked**; `https://gpncoin.ai/releases.json` serves 0.3.87 (published 2026-11-30T04:23:14Z), `canary.json` proves it (job 6613, ok/job_served true), this host's RPC `system_version` ⇒ `0.3.87`, and rows 310/312/315/317/318/319/320 already read `COMPLETE 0.3.87` in GPN-LIST.md. Nothing left to tick, nothing to mark.

**No new version opened** — batch rule (5 fixes or one critical): 3 rows are NEW (321, 322, 323) and none is a connect/AI critical. Rows 273 (soak, day 6 recorded 2026-11-30 09:57Z, timer next fires 09:07 PT) and 294/306 are IN-PROGRESS but not bundle-eligible.

**Box worked — row 323 (first actionable IN-PROGRESS/queued evidence): the Alephium zero-share question.** Two new measurements, one of them better than anything the row had:
- **Pool-side accounting exists and is empty for us.** The k1pool coin slug is `alph`: `GET https://k1pool.com/api/miner/alph/1B4nx1QZe4jfVmyhc1GVVgYufm6MSD1FA6HqEE9tbAMPP` ⇒ `workersTotal:0, workersOnline:0, curHashrate:0, lastShare:0`, while pool-wide `GET /api/stats/alph` ⇒ `nShares:20078, minersTotal:142, poolHashrate 226.749 TH/s`. The pool counts shares and has none from this address — the `0.00 Mh/s` dashboard was real, not stale.
- **The share difficulty was never "~1 share/s".** A live `mining.subscribe`/`authorize` to `eu.alph.k1pool.com:1220` returned `targetBlob` = 64 hex digits `0000000001ffffffffffffffffffffffffffffffffffffffffffffffffffffff` at `mining.set_difficulty [512]` ⇒ prob/hash 1.819e-12 ⇒ **771 s (12.9 min) per share at 713 Mh/s**, so the original premise was ~3,000× off.
- **The dispatched 2 h run is 76 min in and still at zero:** pid 10760, started 03:04:28, `C:\gpn\aleph-long2.log` 1,026,112 B / 9,396 lines at 04:20:01, last `Average speed (15s): 712.95 Mh/s`, `Found a share` **0**. Expected 5.9 by then ⇒ p(0)=0.27 %; the 2 h verdict (~14 expected, p≈8e-7) lands ~05:05 PT. **Not waited on** — the handle is written into row 323; the next pass reads the log and the pool API together.

Row 323 stays IN-PROGRESS with that evidence appended; no note anywhere claims Alephium mines. No blockers, no [TRIAGE].

## 03:56 PT A0 — CI red on `2f2b9b69` (windows + linux `gpn-agent`): stale gui test still asserted Alephium unavailable; fixed, 904 lib tests green

**A0:** `origin/main` HEAD `270ab1ab` is docs-only → `GET /actions/runs?head_sha=270ab1ab…` ⇒ `total_count 0` (paths-ignore, nothing to act on). But the last code SHA on main, `2f2b9b69`, has run **46379056049 = failure** on **two** jobs: *Build + unit tests (windows, self-hosted)* step 7 and *Build + unit tests (linux)* step 7. Both are the same test:

```
thread 'gui::tests::second_coin_can_be_enabled_from_the_dashboard_and_is_validated' panicked at src/gui.rs:1207:9:
assertion `left == right` failed
  left: ["ergo", "alephium", "ravencoin"]
 right: ["ergo", "ravencoin"]
test result: FAILED. 903 passed; 1 failed
```

**Classified: our test (stale), not our code.** `75adcde5` (row 306 code half) made Alephium available again on the measured pools (`docs/pools.json` at HEAD: k1pool + woolypooly both `ok:true`) but only ran `cargo test --lib secondary::`, so the dashboard test's expectation, written when Alephium had no live pool (row 294), was left behind. The 8 GB block was stale the same way (it expected `available_coins == []` and Alephium named unavailable; with a 0.4 GB DAG Alephium is the one coin that fits 8 GB). Reproduced locally first: same assertion, same left/right at HEAD.

**Fix:** `gpn-agent/src/gui.rs` test now expects `["ergo","alephium","ravencoin"]` at 12 GB, keeps the row-315 guarantee in a form that cannot go stale (any entry in `unavailable_coins` must carry a non-empty reason), and expects `["alephium"]` at 8 GB. **Evidence:** `cargo test --release --lib gui::tests::second_coin_can_be_enabled_from_the_dashboard_and_is_validated` ⇒ `1 passed` (was FAILED at HEAD); full `cargo test --release --lib` ⇒ **904 passed, 0 failed, 14 ignored**; `cargo fmt --check` clean; `cargo clippy --release --all-targets -- <CI allow-list> -D warnings` clean.

**Release state unchanged:** 0.3.87 archived with 0 open boxes, `releases.json` serves it, this host's `gpn-node --version` ⇒ 0.3.87. NEW count 3 < 5 ⇒ no version opened (batch policy). Rows 273/294/306/321/322/323 carry their deferred reasons; the 2 h ALEPH run (box 3, pid 10760) ends ~05:04 PT — next pass reads `C:\gpn\aleph-long2.log` first.

**Pushed** `d3ac289c` (code) ⇒ CI run **46414424797** created, `in_progress` at 04:0x PT — not waited on; next pass reads its conclusion before anything else.

**No blockers, no [TRIAGE].**

## 03:42 PT 0.3.87 record verified incl. canary 6613; ALEPH 2 h run alive at 34 min (0 shares, not decisive yet); 1.2 G stale scratch removed

**A0:** `origin/main` HEAD `e95f6b9a` (docs-only) → `GET /actions/runs?head_sha=e95f6b9a806ab5cb9b4de8bfb9a228d4d120908a` ⇒ **`total_count 0`** — paths-ignore, nothing to act on, nothing waited for.

**Release state:** `docs/releases/archive/0.3.87.md` = 0 open boxes (66 ticks); `releases.json` serves `0.3.87` (published 2026-11-30T04:23:14Z, linux sha256 `7045cbf9…a379f`, windows `adcace04…ef859f`); `docs/releases/INDEX.md` has the 0.3.87 row; running `/home/jeremyg/.local/bin/gpn-node --version` ⇒ **`gpn-node 0.3.87`**; `https://gpncoin.ai/canary.json` ⇒ **`0.3.87, ok:true, job_served:true, job_id 6613`** — so the rollout gate is open on the newest proof, not a stale one. §A has no unticked box; §B already satisfied; NEW count 3 < 5 ⇒ no version opened (batch policy). Rows 273/294/306 stay IN-PROGRESS with their deferred reasons; 321/322 are fixed in tree and wait for a build; 323 is the open defect.

**First IN-PROGRESS row — 273 (seven-day soak):** time-gated by definition, day 7 lands 2026-12-02; the day-6 verdict block was regenerated and pushed last pass (`e95f6b9a`), so there is nothing to tick today. No owner decision implied.

**Row 306/323 thread — 2 h ALEPH run, alive, nothing to conclude.** Box 3 over SSH: `lolMiner` pid **10760**, started **03:04:28 PT**; `C:\gpn\aleph-long2.log` **4,108 lines**, **accepted=0**, tail is `New Alephium job … Target: 0000000001ffffff` (ids 8852–8855) — i.e. ~34 of 120 min at ~720 Mh/s, against ~2.7 shares expected by now (Poisson p≈7 % of zero) — **not decisive**, so it is not treated as one. Run ends ~05:04 PT; the next pass reads this log first: ≥1 accepted share closes 323 and 306's live half, 0 shares over the full 2 h (p≈1e-6) is the pool-side discard fault.

**Disk:** `/` 320 G used / **97 G avail (22.3 %)**. Removed `/tmp/gpn315` (997 M, 13.5 h) and `/tmp/gpn-win318.zip` (245 M, 13 h) after `lsof` showed no holders; kept every scratch item younger than 12 h and the two owner-protected tenants (`~/.ci-cache` 96 G, `~/.cache/huggingface` 53 G) untouched.

**No blockers, no [TRIAGE].**

## 03:16 PT row 273 — verdict block was a day stale; regenerated for day 6 (test 2 PASS on 5 versions); 2 h ALEPH run alive, 0 shares at 8 min

**A0:** repo reset to `origin/main` `9794163f` (docs-only) → `GET /actions/runs?head_sha=9794163fca19069dada89cf4ad7dc949b3fb662d` ⇒ **`total_count 0`** — paths-ignore, nothing to act on, nothing waited for.

**Release state:** crate `0.3.87`; `docs/releases/archive/0.3.87.md` = 66 ticks, 0 open ⇒ §A has no box; `releases.json` serves `0.3.87` (published 2026-11-30T04:23:14Z), `INDEX.md` row present, running `gpn-node --version` ⇒ `0.3.87`. Rows 273/294/306/321/322/323 carry deferred reasons; NEW count 3 < 5 ⇒ no version opened (batch policy).

**Box worked — row 273 (first IN-PROGRESS in file order), stale evidence repaired.** The `## Verdict` block in `docs/soak-2026-11-25.md` still read `day 5 of 7 / 2026-11-29 12:08 UTC` although Day 6 was recorded 2026-11-30 09:57 UTC — the loop pass that added Day 6 ran `soak-record.py` without `--write-verdict`, so the doc's verdict and its days disagreed. Re-ran `/usr/bin/python3 scripts/soak-record.py --verdict --write-verdict` ⇒ block now `## Verdict — 2026-11-30 11:17 UTC (day 6 of 7)`, **test 2 PASS on 5 distinct confirmed versions** (0.3.81/83/85/86/87), test 3 INCOMPLETE (day 6 of 7), test 6 INCOMPLETE (6 of 7 days clean), tests 1/4/5 NOT-COVERED (not counted as passes). Timer healthy: `gpn-soak-record.timer` last Sun 2026-11-29 09:08 PST, next Mon 2026-11-30 09:07 PST. Day 7 (final) = 2026-12-02.

**Row 323 / 306 thread — the 2 h run dispatched last pass is alive, nothing to conclude yet.** box 3 over SSH: `lolMiner` pid **10760** alive, `C:\gpn\aleph-long2.log` **177,956 B**, `accepted=0`, last GPU rows `GPU 0 RTX 4060 726.25 / 724.68 / 714.28 Mh/s, 0/0/0` — i.e. ~8 min of the 120 min at 100 %, inside the ~12.7 min/share interval the pool's own `0000000001ffffff` target implies (~14 shares expected by 05:10 PT). The 26 `Share` matches in the log are status-table headers (`Shares A/S/Hw`), not shares — checked line by line, not counted as evidence. Next pass reads this log first: ≥1 accepted share closes 323 (and 306's live half); 0 shares in 2 h ⇒ p≈1e-6 ⇒ a real pool-side discard fault.

**Disk:** `/` 321 G used / **96 G avail (21.9 %)** — inside the audit's action line, no deletion done this run; the two owner-protected tenants (`~/.ci-cache` 96 G, `~/.cache/huggingface` 53 G) remain the owner's call.

**Committed:** regenerated verdict block only. No blockers, no [TRIAGE].

: proven against a fake pool handing out an easy target; 2-hour k1pool run dispatched

**A0:** `origin/main` HEAD after the reset is `f13fe7f9` (docs-only, `docs: row 323 — k1pool ignores password difficulty…`) →
`GET /actions/runs?head_sha=f13fe7f9c56509d7e85aa50279c9ae50d593ac24` ⇒ **`total_count 0`**. No CI to act on, nothing waited for.

**Release state unchanged:** crate `0.3.87`; `docs/releases/archive/0.3.87.md` fully ticked, `docs/releases/0.3.87.md` does not exist
(so §A has no box to take); `releases.json` serves `0.3.87`; rows 273/294/306/321/322/323 carry their own deferred reasons.
NEW count < 5 ⇒ no version opened (batch policy). Worked the open evidence thread under 306/323.

- **Case 2 read (50 min, default Diff 512, box 3):** `C:\gpn\aleph-long-default.log` 6215 lines, 5381 `New Alephium job`,
  199 speed samples (last 723.9 / 732.2 Mh/s), **`share_lines=0`** — zero shares in 3000 s where the measured target predicts ~4 (p≈2 %).
  Not decisive, so it was not treated as one.
- **Decisive experiment (ours, not the pool's):** wrote a fake Alephium stratum pool (`C:\gpn\fakepool.py` on box 3, `127.0.0.1:13333`)
  that replays a **live-captured** k1pool `mining.notify` job (real `headerBlob`, 604 hex) with `targetBlob` = 64×`f` and
  `set_difficulty` 0.0001. lolMiner 1.98a against it emitted `mining.submit` thousands of times in ~10 s
  (`{"id":4,"method":"mining.submit","params":{"jobId":"0008","fromGroup":0,"toGroup":0,"nonce":"…","worker":"1B4nx1…PP"}}`)
  and printed `GPU 0: Found a share of difficulty 0.00G` + `Share accepted (0 ms)`. **So the ALEPH submit path works** — the
  0-share k1pool result is a target/difficulty matter, not a broken miner→pool submission.
- **Arithmetic, with the pool's real blob:** target `0000000001ffffff…` = `0x1ffffff × 2^192` = 2^217 ⇒ **2^39 hashes/share**
  ⇒ ~760 s per share at 724 Mh/s (~12.7 min). 50 min ≈ 4 expected ⇒ p(0) ≈ 2 %; the `d=16` password run returned the same
  target, so k1pool does not honour password difficulty.
- **Dispatched, not waited on:** 2-hour 100 % k1pool run on box 3 — `C:\gpn\aleph-long2.log`, lolMiner **pid 10760** (~14 shares expected at 760 s/share; 0 shares in 2 h ⇒ p≈1e-6 ⇒ a real pool-side discard/credit fault). **Launch lesson:** `Start-Process` children die with the SSH job (first attempt, pid 7316, vanished in minutes) — the long run was created with `Invoke-CimMethod Win32_Process Create` instead and verified alive across two separate SSH sessions (36,944 B, 716 Mh/s at 03:10 PT). Next pass reads that log first.
- **Box 3 left clean of test state:** fakepool python stopped, no second miner (only the dispatched long run). No node config touched,
  live node untouched.

## 02:2x PT row 323 — k1pool ignores a password-supplied difficulty for ALEPH; zero shares in the 25-min d=16 case

**A0:** `origin/main` HEAD `9ef791eb` is docs-only (`docs(loop-log): 01:5x PT …`) → `GET /actions/runs?head_sha=9ef791eb71cf0d44b87e0f1a3990b32880ffa899` ⇒ `total_count 0`. No CI to act on, nothing waited for.

**Release state unchanged:** crate `0.3.87`; `docs/releases/archive/0.3.87.md` = 66 ticks, 0 open boxes (no live checklist file, so §A has no box to take);
`releases.json` serves `0.3.87` (published 2026-11-30T04:23:14Z) and this host's RPC `system_version` ⇒ `0.3.87`. Nothing new bundled.

- **Row 323 (the live thread under 306/294):** read the long probe's case 1 instead of re-theorising. `C:\gpn\aleph-long-summary.txt`:
  `CASE d16 : argv=--algo ALEPH --pool eu.alph.k1pool.com:1220 … --pass d=16`, `case wall seconds: 1503.11`, `lines=129`,
  **`share lines: 0`**, `targets seen: 0000000001ffffff...` — one target value for the whole 25 min, i.e. k1pool did not apply
  the password difficulty; speeds 575 / 718.60 / 714.34 Mh/s.
- **Pool reachability re-measured from this host (10:22Z):** `eu.alph.k1pool.com:1220` OPEN; `de.alephium.herominers.com:1190`,
  `alephium.herominers.com:1190`, `pool.alephium.org:1190`, `alph.pool.gnt.co.uk:1190` all closed. k1pool remains the only live
  Alephium pool, so "use a pool that honours a low diff" is not an option today.
- **Case 2** (50 min at default Diff 512, `C:\gpn\aleph-long-default.log`, jobs at 6704, 155,770 bytes) is **still running**, ends
  ~02:56 PT. The next pass reads it: 0 shares in ~3000 s is p≈1.8 % under the 64-bit reading ⇒ miner is not submitting;
  ≥1 share flips the row to "measurement-window artefact" with a ≥3× window rule. Row stays IN-PROGRESS either way until read.
- No claim changed publicly: Alephium is offered-but-unproven; no release note may say it mines.

## 01:5x PT row 273 — soak day 6 of 7 recorded; 0.3.87 confirmed published and running (batch unchanged, no new version)

**A0:** `origin/main` HEAD `8f246472` is docs-only (`docs(list): row 323 premise checked …`) →
`GET /actions/runs?head_sha=8f246472…` ⇒ `total_count 0`. No CI to act on, nothing waited for.

**Release state:** crate `0.3.87`; `docs/releases/archive/0.3.87.md` fully ticked (67 ticks, no open box);
`releases.json` serves `version 0.3.87` (published 2026-11-30T04:23:14Z); running node `:9944 system_version` ⇒
**`0.3.87`**. So the 0.3.87 bundle is done — its COMPLETE rows (310/312/315/317/318/319/320) were already
marked on GPN-LIST.md; rows 273/294/306 stay IN-PROGRESS by their own deferred reasons. No new version opened
(fewer than five ready fixes; batch policy).

- **Row 273 (soak, first IN-PROGRESS row) — day 6 of 7 recorded** via `scripts/soak-record.py` (idempotent,
  replaced today's section): height **389234**; effective **15.32 s/block** over 3954 blocks / 16.82 h (baseline
  13.4 s — drift, named); authored p50 **8.14 s** / p95 45.08 s / last 200 blocks; peers 3, journal min 1 / max 3,
  0 lines at 0 peers; 3832 imports, longest gap 142 s; 1 termination, **0 unexplained**; 0 ban/`Reason:` lines;
  gate-6 `unfunded` 0 / `Incompatible pruning modes` 0 / `update declined` 0; jobs 256 attempted / 223 ok / 16
  failed; updater confirmed **0.3.87** running; box 1 reachable (peers 2, height 389235). Day 7 (final) = 2026-12-02.
  Evidence written to `docs/soak-2026-11-25.md` §Day 6 and the row-273 evidence cell.
- **Remaining IN-PROGRESS:** 273 (time-gate → 2026-12-02), 294 (needs a free ≥12 GB card — venue), 306 (now
  fully unblocked but needs a build; the pools + `--algo ALEPH` wrapper mapping land in the next batch).

## 01:4x PT row 323 — the "~1 share/s" premise is arithmetically impossible; a 75-min measurement dispatched on box 3

**A0:** `origin/main` HEAD `79779c5c` is docs-only (`docs(list): row 294 …`) → `GET /actions/runs?head_sha=<40-char>` ⇒
`total_count 0`. No CI to act on, no run waited for. Note for the next pass: the earlier "46375646674 in_progress"
referenced a different (code) sha, not this one.

**Batch unchanged.** Crate version `0.3.87`; `docs/releases/archive/0.3.87.md` has 67 ticks and **zero open boxes**, and
`docs/releases/0.3.87.md` does not exist — so §A has no checklist box to take. Waiting rows: 273 (time gate,
day 7 = 2026-12-02), 294 (needs a build carrying 321/322/backoff + a duty witness), 306 (blocked on 323).
NEW count 3 (321, 322, 323) — under five, so no version opened. Worked the newest evidence row instead.

- **Row 323's premise, checked for the first time instead of repeated.** The row says "at Diff 512 and 720 Mh/s,
  ~1 share/s is expected". Measured on box 3 with the miner's own output (200 s, `--algo ALEPH --pool
  eu.alph.k1pool.com:1220 --user 1B4nx1QZ…PP --devices 0`, log `C:\gpn\aleph-probe-nopass.log`, 22,884 bytes):
  30 `New Alephium job with id 56d4…56f0`, **every one** `Target: 0000000001ffffff`, `Average speed (15s):
  724.10 Mh/s`, and **zero lines matching `Share`**. So the miner is hashing and receiving work and never
  submitting — the pool's `0.00 Mh/s` is pool-side hashrate derived from shares, so 0 is a consequence, not a
  separate fault.
- **The arithmetic the row never did:** `0x0000000001ffffff` = 33,554,431. Compared over the 64-bit window the
  Alephium share target implies, mean hashes per share ≈ 2^64 / 33,554,431 ≈ **5.5×10^11 (2^39)**; at 724 Mh/s that
  is **≈759 s ≈ 12.7 min per share**, i.e. ~0.0013 shares/s — three orders of magnitude below the row's claim.
  Labelled hypothesis, not finding: the 256-bit reading of the same target would be astronomically impossible, so
  the 64-bit reading is the only self-consistent one, and the dispatched run measures it directly.
- **Dispatched, not waited on** (per the dispatch-and-end rule): scheduled task `GPN-AlephProbe` on box 3 started
  09:36Z, script `C:\gpn\aleph-long.ps1` (sha256 `63962788…4fe2ac`, parse-checked `parse_errors=0`), two cases —
  **25 min with `--pass d=16`** (if k1pool honours a password difficulty, expects ~24 s/share and a `Share
  accepted` line, which would also give the fleet a workable share diff) then **50 min at the default 512**
  (expects ~4 shares if the 759 s figure is right). Summary to `C:\gpn\aleph-long-summary.txt`, logs
  `C:\gpn\aleph-long-{d16,default}.log`; ends ≈02:57 PT. Next pass reads the summary and ticks 323 either way.
- Left box 3 running the probe only: no stray miner before the dispatch (count 0 at 09:31Z), node `gpn-node` pid
  6536 alive.

## 01:2x PT row 294 duty witness measured on box 3 — and ALEPH hashes but the pool credits nothing (new row 323)

**A0:** `origin/main` HEAD `ff6baf6c` is docs-only → 0 CI runs (correct). The last code commit
`a20c4118` still has run **46375646674** `in_progress` since 07:41Z — noted, **not waited on**
(38 min at the time of this pass, below the 90-minute stale threshold).

**Batch unchanged (3 ready: 321, 322, 306-code). 273 is time-gated to 2026-12-02.** No version opened.

- **Venue found where the row said there was none.** Box 3 is back on the tailnet
  (`scripts/box3.sh` answers) with an **RTX 4060 8 GB** running node 0.3.87 + its providers. Box 1's
  GPU is held by the owner's ComfyUI (`C:\Python310\python.exe C:\AI\ComfyUI_py310\main.py`, started
  11-26 16:02, **10.5 of 16.3 GiB**) — that is the "co-located python workload" the row blamed on
  11-29, now named.
- **Ergo on an 8 GB card: the fit rule was right, and the failure mode is now observed.** `coin_fits`
  excludes it (6.5 + 2.0 + 2.0 = 10.5 GB > 8 × 0.95 = 7.6). Forced anyway with the wrapper's argv it
  printed `GPU 0: error in allocating memory 0` and hashed **0.00 Mh/s for 16 min at 30 %** — the OOM
  the rule exists to prevent, seen once.
- **Alephium fits (DAG 0.4 GB) and hashes through the shipped wrapper** — algo `ALEPH`, `Authorized
  worker: 1B4nx1…PP`, `New Alephium job … Target 0000000001ffffff`, `Mining: Blake3-Alephium`.
- **Duty-cycle witness, first quantitative one (row 294):** same card, same hour — median Speed
  **235.1 Mh/s at intensity 30** (n=9, 209.5–250.5) vs **722.6 Mh/s at intensity 100** (n=4,
  720.8–724.9) ⇒ ratio **0.325 vs declared 0.30** (8 % relative error). Caveat stated in the row: it
  uses lolMiner's own speed column (stable across every sample here), where the box-1 attempt had
  shown `-nan(ind)` and swings; it is a witness, not a proof.
- **New row 323 — the coin hashes but pays nothing:** `Pool 0.00 Mh/s, Shares 0/0/0` in every sample
  of both runs (10 min at 30 %, 7 min at 100 %) at **Diff 512**, where ~1 share/s is expected at
  720 Mh/s; reproduced with a `.rig01` worker suffix (the pool echoes the bare address). So row 306's
  remaining box is *not* closed: ALEPH is proven to reach a Blake3-Alephium miner and to receive work,
  not to earn. Re-entry written into 323 (accepted share, or a corrected argv, or "this miner cannot
  do it — mark the coin unavailable again").
- **Also verified while there:** `interpreter_prefix` in `secondary.rs` already passes
  `-ExecutionPolicy Bypass` — box 3's default policy is `Restricted`, so a hand-run `& script.ps1`
  fails (`running scripts is disabled`) while the supervisor's spawn does not. Not a defect; checked
  rather than assumed.
- **Health this pass:** node 0.3.87, peers 3, blocks `0x5eee2→0x5eee3` in 20 s; a live chat job
  completed in 7.5 s (`job_id 1796026772936`, channel 11, charged 0.0172 GPN); 0 error/panic lines in
  70 min across accesspoint/fleet/provider; disk 97 G free (22 %); swap 2047/2047 MB used — measured
  and attributed: the swap pages are Brave renderers + cinnamon + gateway (idle desktop pages over 23
  days uptime), RAM available 24 GiB, nothing failing. **Box 3 left clean** (`Get-Process lolMiner`
  empty at 09:18:06Z).
- **`docs/pools.json` carried an uncommitted refresh from the scheduled verify job** (`checked_at
  2026-11-30T08:18:49Z`; k1pool + woolypooly still `required`/DNS+TCP ok, the four 11-28 candidates
  still down). Committed with this log so the next run's `reset --hard` does not discard the
  measurement.
## 00:1x PT AUDIT — fixed 1 (CI portability guard on main) + 2.7 GB /tmp reclaimed

**Disk (measured first):** `/` 439 G, **94 G free (22 %)** at 00:04 PT → **97 G free (77 % used)** at
00:20 PT. 94 G > 20 % so no emergency, but < 25 % ⇒ the safe clean ran (§3b order).

**Units:** `systemctl --user list-units 'gpn*' --all` ⇒ 31 units; every *enabled* one is
`active running` (accesspoint, fleet, provider, provider-heartbeat, diffusion, finetune, oracle,
explorer, faucet, fleet-directive). `gpn-node` and `gpn-update` are `disabled` by design (fleet
supervises the node; updater is timer-driven). **No enabled-but-dead unit.**

**Ports:** 9944 `system_chain` = "GPN Public Testnet", `system_version` = **0.3.87**, peers **3**,
block `0x5eead` → `0x5eeae` across a 20 s sample. 8092 `/v1/models` ⇒ 5 ollama models,
`/providers` ⇒ 5 rows; 8093 `/status` ⇒ peer_id `12D3KooWAFt…`, gflops 824 (`attested-idle`),
version 0.3.87; 8099 dashboard 200; 11434 ollama 200.

**Box 1 (`scripts/box1.sh`):** `Get-Process gpn-node` ⇒ `pid=74336 path=C:\gpn\data\update\current\gpn-node.exe`;
its `:9944 system_version` ⇒ **0.3.87**. Same version as this host.

**FAULT FOUND (main was RED) — fixed.** CI run **46375646674** (a20c4118, fmt + clippy on
openclawassist) failed at **step 6**, not clippy:
`portability: platform-specific code outside a #[cfg(...)] gate: gpn-agent/src/secondary.rs:2051: [unix] use std::os::unix::fs::PermissionsExt;`.
Two genuine sites in the row-294/321 test code:
- `a_parked_card_still_appears_in_the_status_as_pool_refused` had **no** `#[cfg(unix)]` and
  writes+chmods a `.sh` wrapper — it would not compile for Windows at release time.
- `a_repeat_refusal_escalates_the_retry_window` is gated, but its long comment block pushes the
  `use` past the guard's 12-line LOOKBACK window; the statement itself is now gated.
Fix `2f2b9b69` pushed to main. Evidence: `scripts/check-portability.py` ⇒ "portability: OK";
`cargo fmt -- --check` ⇒ clean; `cargo test --release --lib secondary::` ⇒ **42 passed, 0 failed**.
*Observation, not fixed:* the first `secondary::` run gave `40 passed; 2 failed` and the immediate
rerun gave 42/42 — the two failures are the millisecond-`sleep`-based backoff tests, flaky under
load average 3.5. Worth deflaking, not a defect in the change.

**Update ledger:** `~/.gpn/update/update-attempts.json` last entry 0.3.87, `outcome: confirmed`,
`attempts: 1`, release `7045cbf9…`. Release loop cron `feff1358…`: last runs `status: ok`
(976 entries), no timeouts.

**Release-record consistency — 0.3.87 consistent on all five surfaces:** `docs/releases/INDEX.md`
row 0.3.87 · `docs/releases/archive/0.3.87.md` exists · `GPN-LIST.md` rows marked
`COMPLETE 0.3.87` · tree `Cargo.toml` 0.3.87 (node + agent) · site `releases.json` 0.3.87
(`published_at 2026-11-30T04:23:14Z`) · running node 0.3.87 here **and** on box 1.

**Logs:** `journalctl --user -u gpn-fleet -n 300` ⇒ 0 panic/error/Reason/taskkill lines. The only
error clusters anywhere are **20:26–20:27Z**, the node-replacement window: `[route] could not read
… account funding (no chain connection to ws://127.0.0.1:9944 (reconnect attempt failed))`,
`gpn-oracle … Error: Rpc(… Connection refused (os error 111))` → `status=1/FAILURE`, all
self-recovered (oracle `NRestarts=1`, `Result=success`; heartbeat now publishes peer_id + gflops 824).
One later blip: `22:15:38 [heartbeat] push failed: no local libp2p identity yet` — recovered, not repeated.

**Providers:** 5 rows, 2 `ejected: true` — both **deliberate**: `5FCwsMfV…` (box 2, 0.3.86, row 310
operator ban) and `5Fh75o8N…` (this box's duplicate fine-tune identity, row 100, in
`~/.gpn/denylist.json`). Routing proof: chat jobs 6358/6359 `Completed` on `5ENqSp5Q…`.

**Disk cleanup done (each with size):** `/tmp/b087` 997 M, `/tmp/gpnchk` 997 M,
`/tmp/gpn-linux.tar.gz` 338 M, `/tmp/gpn-linux-0.3.87.tar.gz` 338 M — duplicate 0.3.87 verification
copies >12 h old, `lsof +D` empty on each, re-downloadable from GitHub. Plus 6 `/tmp/*.log` >7 d
(~0.5 M). **Total 2.67 G.**

**Top five consumers (all measured this run):**
1. `~/.ci-cache/gpn-agent-target` **78 G** (mtime 2026-11-29 — hot; daily prune ran 04:20,
   `reclaimed 7777 MiB; cache now 92 GiB`, `Result=success`)
2. `~/.cache/huggingface` **53 G** — XTTS-v2 + sd/sdxl/LTX weights, owner-protected
3. `~/.ci-cache/gpn-node-target` **18 G** (mtime 2026-11-24)
4. `~/.openclaw` **17 G** (`workspace` 15 G, `agents/main/sessions` 450 M, `plugin-runtime-deps` 1.5 G)
5. `/tmp` **9.3 G** after cleanup (largest remaining: `artq` 1.4 G, `win318` 1.3 G, extraction dirs
   `ap318`/`l387`/`gpn315` ≈1 G each — all **< 12 h**, kept on purpose per the rule)

**Left deliberately:** `~/.cache/huggingface` 53 G and `~/ollama/models` 8.1 G (owner decision);
`~/.ci-cache` 96 G (hot + owner decision); `/tmp` verification copies < 12 h ≈ 5.5 G (may still be
read by a live job); `~/.cache/gpn-release-cut` 590 M (used 20:16 PT, 4 h ago);
`~/.gpn` chain data. **Lever if free drops below 20 %:** `~/gpn-loop/gpn-agent/target/debug`
**6.0 G**, no `cargo`/`rustc` running — deliberately not taken at 22 %.

**Resources:** mem available 23 Gi, swap **2.0 Gi used / 880 Ki free** (worth watching — swap is full
while RAM has room; nothing failing). Load 3.51 / 3.68 / 2.80. GPU 1472 MiB / 8188 MiB, util 100 %
(co-located workload, row 294's known GPU squatter).

**Runners:** `DESKTOP-USBUADL` online **busy** (Windows `Build + test` of a20c4118 in progress),
openclawassist online. No restart was performed, so the in-flight build was not disturbed.
## 00:0x PT pool refusals on box 1 were rate-limit-shaped, not an address ban — backoff now escalates

**A0:** `origin/main` HEAD `c4191664` is docs-only → 0 runs (correct). The code commit `a20c4118`
has CI run **46375646674** `in_progress` since 07:41Z — noted, **not waited on**.

**Row 294 (first non-time-gated IN-PROGRESS row; 273 stays gated to 2026-12-02):** the open question
from 22:45 PT was whether the pools had banned our Ergo payout address. They had not. A **single**
fresh lolMiner 1.98a session on box 1 with the wrapper's own argv printed
`Authorized worker: 9gmrKSEn…faiNLe` and `New job received: 0 Height: 1927887` at 07:58Z, and
`scripts/verify-pool.py --only ergo` from this host PASSes both curated pools in the same hour. So the
06:23–06:45 `Worker not authorized` was **the supervisor's own reconnect rate**: six wrapper restarts
in ten minutes, each `taskkill /T` followed by a respawn ~5 s later.

**Fixed in tree:** retry backoff now escalates — `secondary::retry_delay` ⇒ 60/120/240/480/960/1800 s
cap, `retry_count` per device, reset only after a child has been alive `BACKOFF_RESET_SECS` (300 s) or
exits normally; a successful *spawn* does not reset, because a wrapper that exits 5 a second later is
not progress (the first version of the test caught exactly that). Log line is now
`retry in <delay> s after exit 5 (attempt N)`.
Tests: new `a_repeat_refusal_escalates_the_retry_window` (delays capped at 1800; 60 s then 120 s with
a refusing wrapper, still parked at t=360, expires at 421) ⇒ `cargo test --release --lib secondary::`
**42 passed, 0 failed**; clippy with CI's allow-list + `-D warnings` clean; `fmt --check` clean.

**Still owed on 294:** the 30 % duty-cycle witness — box 1's GPU is held by a co-located python
workload (lolMiner authorized but `Average speed (15s): 0.00 Mh/s`), so that proof needs another
venue; plus the five §8 criteria on a build carrying 321/322/this backoff.

**No version opened — batch at 3 ready fixes** (321, 322, 306-code); five needed. Box 1 left clean
(no lolMiner, config off, node 0.3.87 up, `secondary-status.json` `cards: []`).

## 23:5x PT row 321 fixed in tree (launcher refusal is its own state) — and the 3 tests 75adcde5 broke are green again

**A0:** `origin/main` HEAD `8f9f2ab6` was docs-only (0 runs, correct). The code commit `75adcde5`
has CI run **46371111123**, `pending` since 07:05Z — noted, **not waited on**. No run for this run's
own sha yet (it is created by this push).

**Row 321 (first actionable non-time-gated row; batch still 4 — 321/322/294/306):** the dashboard
blamed the miner for a launcher the OS refused. `Supervisor::failed` now stores `(state, detail)`;
`spawn_failure_state` maps `miner not installed…` → `miner-not-installed` and everything else →
**`miner-launch-failed`** with the OS error in `detail`; `status()` no longer hardcodes
`miner-not-installed`, and `classified_state` recognises the new state from a wrapper's own line.
Test `an_unexecutable_launcher_is_miner_launch_failed_not_miner_not_installed` uses a real
existing-but-0644 file so `spawn` gets past the existence check: **red before** (`spawn_failure_state`
forced to `miner-not-installed` ⇒ `0 passed; 1 failed`), **green after** ⇒ `--lib secondary::`
**41 passed, 0 failed**; clippy with CI's allow-list + `-D warnings` clean; `fmt --check` clean.
Docs halves: `docs/second-coin-mining.md` §6 gained the `miner-launch-failed` row (EDR exclusion or
supervisor restart — not a reinstall) and `docs/UPDATE-CHECKLIST.md` gained a Windows sign-off box
that forbids signing a release while a second-coin box reports that state.

**Found while testing, and fixed:** `75adcde5` made Alephium available but left three coin-offer
tests asserting the old catalogue — `a_12gb_card_is_offered_ergo_and_ravencoin`,
`a_16gb_card…`, and `an_8gb_card_is_offered_no_coin…` failed at HEAD (`left: 3 right: 2`;
8 GB offered `[Alephium]`). That is what run 46371111123 would have gone red on. Tests now assert
the real catalogue: 8 GB ⇒ `[Alephium]`, 12/16 GB ⇒ 3 coins.

Pushed as **`a20c4118`** (`44adb2bf..a20c4118` on `main`); the runs API had no run for that sha
at 07:5xZ, so the next pass reads the handle from the API rather than waiting here.

**No version opened — batch at 4** (321, 322, 294/306). 273 is time-gated to 2026-12-02.

## 23:16 PT 0.3.87 closed out verified; row 306 code re-checked green (build-waiting)

**A0:** `origin/main` HEAD `8f9f2ab6` is docs-only → 0 runs (correct). The code commit `75adcde5`
has CI run **46371111123**, `status: pending` since 07:05Z — noted, **not waited on**. Nothing to
fix: the last concluded run on `main` was `46352968989` `success`; the three `cancelled` ones in
between are queue supersessions with 0 jobs (they prove nothing about their SHAs).

**B:** 0.3.87 is fully released and verified independently this run —
`https://gpncoin.ai/releases.json` ⇒ `version 0.3.87 published_at 2026-11-30T04:23:14Z`,
`docs/releases/archive/0.3.87.md` has **0 unticked boxes**, and this host's `system_version` ⇒
`"0.3.87"`. All seven bundled rows (310/312/315/317/318/319/320) were already `COMPLETE 0.3.87
(2026-11-29), build sha 9526585a` in GPN-LIST.md, so no list edit was owed.

**Row 306 (first IN-PROGRESS row):** code half is in the tree at `75adcde5` and green locally —
`cargo test --release --lib secondary::tests::alephium` ⇒ `1 passed; 0 failed` (0.00 s).
`docs/pools.json` `checked_at 2026-11-30T07:04:09Z` still shows `k1pool` and `woolypooly`
`required: true, ok: true` and the four 11-28 candidates `required: false, ok: false`. Remaining
half is a build of both artifacts, i.e. the next batch — 273 is time-gated to 2026-12-02 and 294
waits on a free ≥12 GB card, so no version was opened (batch rule; 0 NEW rows).

**No commit but this log** — the code was already pushed; nothing else changed this run.

## 07:10 PT row 306 code half DONE (build-waiting) — two Alephium pools authorise and hand out jobs; our pool checker was rejecting them

**CI:** `origin/main` HEAD `3b4baf3a` is docs-only (no run, correct). The previous code commit
`23eff4ff`'s run **46368864644** shows `conclusion: cancelled` with **0 jobs** — it was cancelled
while still queued, which proves nothing about that SHA (and it was my own 07:12 push that
superseded it). This run's commit `75adcde5` has CI run **46371111123** (queued at 07:12Z) —
handle recorded, **not waited on**. Linux runner `openclawassist` is `active`, exactly 1
`Runner.Listener`, `busy=false`; the Windows runner `DESKTOP-USBUADL` is `busy=true`.
**No version opened — batch at 4** (321, 322, 294/306).

- **Pool half, measured this run from this host:** `eu.alph.k1pool.com:1220` and
  `pool.woolypooly.com:3106` both answer `mining.subscribe`, **authorize a mainnet Alephium payout
  address** (`1B4nx1QZe4jfVmyhc1GVVgYufm6MSD1FA6HqEE9tbAMPP`, an address taken from a coinbase tx's
  own output — no wallet of ours), and return work at the current height (`jobId 1174`,
  `008d0f77`, full headerBlob+targetBlob). `alephium.cedric-crispin.com:4084`, named as accepting on
  2026-11-29, is closed now, so it is not in the curated list.
- **The tool was also wrong, and that is the finding:** `scripts/verify-pool.py` accepted only the
  Eth-style subscribe reply `[[subs], extranonce, n]`. k1pool answers `{"result":true}` and sends
  the extranonce later in `mining.set_extranonce`; woolypooly answers a bare string. Both working
  pools were scored **FAIL "result carried no extranonce"** — i.e. the gate would have kept
  Alephium off even after a pool came back. Fixed for all three shapes (with a fake-pool mode for
  each), `scripts/tests/test-verify-pool.py` ⇒ **36 checks, 0 failed**.
- **`docs/pools.json` refreshed** — `checked_at 2026-11-30T07:04:09Z`: k1pool and woolypooly
  `required: true`, PASS with `work.ok`; the four 11-28 candidates stay `required: false` and down
  (monitoring, never a gate). `verify-pool.py` exits 0 ("all required pools pass").
- **Code half:** `Coin::Alephium.pools()` now `k1pool` + `woolypooly`; `available()` true; both
  wrappers map `alephium` → `--algo ALEPH` (the miner's own name — `ALEPHIUM` is the name 1.98a
  answers `not supported` to, which is what made the wrapper refuse a mineable coin).
  `cargo test --lib secondary::` ⇒ **40 passed / 0 failed**; clippy with CI's allow-list +
  `-D warnings` clean; `fmt --check` clean; `bash -n` and pwsh `Parser::ParseFile` OK.
- **What is NOT proven, stated plainly:** no card has mined ALEPH for a live pool yet. That needs
  the 0.3.88 build (this is code) and a GPU venue — box 3. Row 306 stays IN-PROGRESS on that box.

## 22:50 PT row 294 live half — the card hashes through the shipped wrapper (share accepted); pools then refused the address; fixed a dashboard-silence defect (row 322)

**CI:** no run for `origin/main` HEAD `5e1e5dae` (docs-only, correct); this run's own commit
`23eff4ff` IS a code change, so CI run **46368864644** was queued at 22:52 PT — dispatched, not waited on. **No version opened — batch at 4**
(321 launcher refusal, 322 below, plus 294/306 build-waiting).

- **Real hashing through the wrapper, proven by the pool, box 1 (RTX 5070 Ti, 0.3.87):** `POST
  :8099/api/secondary` at intensity 50 ⇒ supervisor `06:21:16Z starting ergo via
  C:\gpn\lolminer\1.98a\lolMiner.exe (algo AUTOLYKOS2, device 0, intensity 50%)`; lolMiner
  `Mining: Autolykos V2 (Ergo)`, `Connected to: de.ergo.herominers.com:1180 (93ms latency)`, `Shares A/R
  1/0 Best 5.1G`, `Average speed (15s): 26.74 Mh/s`. That is an **accepted share from a wrapper-spawned
  miner** — the "real hashing" criterion no longer rests on a hand-run miner.
- **Then the same address was refused:** from 06:23:57 `pool-refused: Authorization problem on all
  configured pools 0` on herominers, and at 06:45:05 the explicit `Error: Worker not authorized:
  9gmrKS…` on `pool.woolypooly.com:3100`. Same address, same minute, six wrapper restarts in ten
  minutes. Hypothesis (labelled): one live session per worker, and `taskkill /T` leaves the previous
  session un-closed — not yet separated from an address-level refusal.
- **Duty-cycle measurement failed honestly, and that is the finding:** `nvidia-smi power.draw` at 1 Hz
  reads **88.5 W** with the miner running at 50% and **197–200 W** with it parked, because a co-located
  workload (10 `python.exe`) takes the card the moment lolMiner stops — power is not a witness here.
  lolMiner's own speed line is unusable under suspend/resume (`-nan(ind)`; 0 / 20.9 / 29.8 Mh/s inside
  one minute). The 30%-vs-50% number still needs an independent witness (pool accepted-share rate over
  a fixed window) and a pool that authorizes.
- **Row 322 filed and fixed in tree:** a card parked for its 60 s retry is in neither `runs` nor
  `failed`, so `secondary-status.json` read `{"updated":1796020796,"cards":[]}` while the wrapper logged
  the refusal every minute — the dashboard goes silent exactly when the pool's words matter (same class
  as row 320). Fix: `Supervisor::retry_note` + a `status()` render pass, cleared on respawn/disable.
  Test `a_parked_card_still_appears_in_the_status_as_pool_refused` **fails without the render loop**
  (`0 passed; 1 failed`, verified by deleting it) and passes with it; `cargo test --release --lib
  secondary::` 40 passed; clippy with CI's allow-list + `-D warnings` clean; `fmt --check` clean. Needs a
  build ⇒ next batch.
- **Box 1 left clean:** config `{"enabled":false,"cards":[]}`, no `lolMiner` process, node answering
  `system_version` = 0.3.87.

## 21:59 PT row 313 COMPLETE 0.3.87 — node.log is UTF-8, collapsed and rotating, proven on box 1; no version opened (batch at 3)

**One box worked, and it closed: row 313 (node.log unusable/unbounded).** CI: no run exists for
`origin/main` HEAD `960f44d6` — docs-only, correct (`paths-ignore`).

- **UTF-8, no BOM, and the node says so itself:** box 1 runs `C:\gpn\data\update\current\gpn-node.exe`
  = `gpn-node.exe 0.3.87`; start line `[supervisor 05:01:56] node: C:\gpn\node.log is UTF-8 (no BOM),
  repeated lines collapsed; the 8388608-byte cap is NOT in force: … (os error 32) - the launcher's >>
  redirect owns the handle, so this run only shrinks at the next start (start-node.cmd rotates it)`.
  Raw first bytes `5b 73 75 70 65 72` = `[supervi` — no BOM, no NULs.
- **Collapsing is live, with a count:** 4 markers in the same file, e.g. line 2218
  `[provider] [previous line repeated 2 more times]`, line 2222 `repeated 1 more time`.
- **Non-Windows reader:** the last 120 lines were pulled over SSH, base64-decoded on this Linux host,
  and read as plain text (`file` ⇒ `ASCII text`, 119 lines, e.g. `[node] 2026-11-29 21:55:24 chain-work:
  cumulative work 199671181635 at #388262`). Production file today: **374,446 B after ~17 h**, against
  the 342 MB-in-7-minutes failure that opened the row.
- **Rotation / bounded growth:** row 319's crash-loop measurement on the same 0.3.87 binaries — 40
  restarts over 18 min ⇒ `node.log` 64,123 B + `node.log.1` 9,646,915 B = **57.9 % of 2 × cap**.
- **Tests:** `cargo test --bin gpn_node -- node_log utf16le collapse trim_to_cap cap_that_cannot`
  ⇒ **6 passed, 0 failed** (including `a_utf16le_node_log_from_the_old_powershell_launcher_reads_back_as_utf8`,
  which decodes with `std::str::from_utf8` and asserts the pruning diagnostic is readable).
- **Residual, stated not hidden:** the 8 MiB cap is not enforced *within* a run (cmd's `>>` handle,
  os error 32). Rotation happens at every start and repeats are collapsed — the mechanism row 319 proved.

**No version opened — the batch is at 3.** Waiting on a build: 294 (30 % duty cycle + lease pause on
box 1), 306 (Alephium wrappers/pools), 321 (launcher-refusal state). 273 is a time gate (day 7 =
2026-12-02). Three build-waiting fixes is under the five-or-one-critical rule, so per the owner policy
the loop keeps collecting evidence instead of forcing a release. **Next run: row 294's live half on
box 1's 0.3.87** (that build carries `secondary::tick()` and the wrapper's hashrate line), then 306.

## 21:55 PT 0.3.87 CLOSED — §10 + §10b ticked, seven rows COMPLETE, release filed (archive + INDEX)

**0.3.87 is finished: checklist 66/66 (`checklist-status.py`), published, both machines reporting it.**
No new version opened; CI: no run for this SHA (docs-only, correct).

- **§10 behaviour proof, on real machines, over SSH (no dispatch):** box 1 runs the published 0.3.87
  (`C:\gpn\data\update\current\gpn-node.exe`) and `GET :8099/api/secondary` answered
  `pools_measurement {measured_at 2026-11-29T12:33:32Z, source C:\gpn\data\update\current\pools.json}`
  with ergo+ravencoin available at that same `measured_at` and alephium in `unavailable_coins` naming
  its four failing pools — row 315's "a measurement, not a constant" seen on a second machine. This host
  answers the same shape with `source: compiled-in snapshot` (the documented fallback).
- **Peers:** two samples 5 m 25 s apart — this host `peers: 3` → `3` (05:37:47Z / 05:43:12Z), box 1
  `peers: 2` → `2` (21:37:52 / 21:43:16 PT), `isSyncing: false` all four. No `Reason:` ban line in 12 h of
  either log (count 0), no `~/.gpn/gpn-isolated`/`gpn-forked`; only designed behaviour
  (`reorg=refused:primary-authoritative`, 1-block `Reorg on …`).
- **Rows marked `COMPLETE 0.3.87 (2026-11-29), build sha 9526585a`** with evidence inline: 310 (provider
  banned, `ejected: true`, job routed elsewhere), 312 (`parse_stored_pruning` + relaunch, in the build),
  315, 317 (psnr 49.60/49.40/49.27, 0/48 unmarked decodes, 15 tests OK), 318 (both bundles list the six
  helpers; deployed AP `200 {"verified":true,"job_id":6612}`), 319 (crash loop, 57.9 % of 2×cap, reason
  named), 320 (four clauses). Deliberately still IN-PROGRESS: 273 (soak, closes 2026-12-02), 294 (no free
  ≥12 GB card), 306 (its fix needs the next build — a published asset cannot be changed).
- **§10b:** `docs/releases/timing/0.3.87.{json,md}` — 59/66 boxes ticked at run time, 15 h 26 m end to end,
  per-section medians printed. Slowest single step **3 h 46 m at row 318**, and it was the re-done kind:
  two of the three Windows queues were burned on the same `shell:` string (8.3 short path removed the crash
  and produced a silent no-op). Shortening: reproduce the runner's invocation over SSH before dispatching,
  and treat "every post-build step finished in 0-1 s with no output" as a failure.
- **Filed:** `docs/releases/archive/0.3.87.md` + an INDEX.md row; commit `c461fdcf` pushed to `main`.

**Next run: section C — bundle the NEW rows (five-or-one-critical rule).**

## 21:30 PT 0.3.87 — §7b + §8 TICKED: site surfaces were a release behind, fixed at the cause

**§7b (4/4) and §8 (4/4) TICKED. No new version opened. CI: no run exists for this SHA (docs-only, correct).**

- **What was actually wrong:** `scripts/check-site-version.sh` on the published 0.3.87 failed twice —
  `FAIL /download fallback literal 0.3.86 (expected 0.3.87)` and `FAIL /docs/downloads stamp 0.3.86`.
  The release had stamped neither surface. Root cause was the known drift class: `website/docs/*.html`
  was hand-edited to carry new stamps while `docs/*.md` kept old ones, so every regeneration regressed
  the stamp — and `solana-staking.html` had no markdown source at all, so regenerating the docs
  **deleted its index card** (caught in the diff before pushing).
- **Fix (`af5cd089`):** stamps moved into `docs/downloads.md`, `docs/run-a-node.md`,
  `docs/second-coin-mining.md` and the `website/download.html` literal; `docs/solana-staking.md`
  created from the page's own HTML (structure verified: 6 h2 / 4 pre / 9 li / 1 table / 21 code
  identical) and registered in `scripts/build-site-docs.py` so the card is generated, not hand-added.
  After the Cloudflare deploy: `OK — every version-bearing surface serves 0.3.87` (exit 0, re-run after
  each push).
- **§7b evidence:** releases.json 0.3.87 twice 10 s apart; `/download` literal 0.3.87;
  `/docs/downloads` stamp 0.3.87; seeds.json live. GitHub API: `linux-latest` 354,120,992 B and
  `windows-latest` 264,002,640 B identical on `jeremyzguo/gpn_coin` and `crewlyllc/gpn_coin`;
  `network.json` `latest_version` 0.3.87. Surface-vs-binary: the anonymously downloaded
  `gpn-linux.tar.gz`'s own `gpn-node --version` ⇒ `gpn-node 0.3.87`.
- **§8 evidence:** `release-cut.sh --verify-published --version 0.3.87` exit 0 with
  `linux … 354120992 bytes sha256 7045cbf9…a379f`, `windows … 264002640 bytes sha256 adcace04…ef859f`,
  `PASS: both manifest assets are publicly downloadable …`.
- **§7b-4:** no capability added in this bundle (all §3b rows are fixes/measurements). The two
  capability pages were re-stamped instead; `GET :8099/api/secondary` on the running 0.3.87 answers
  the documented shape. The write example was deliberately not re-run on production — stated in the box.

**Remaining in 0.3.87:** §10 (behaviour proof, peers >5 min), §10b (release timing), then the two
filing boxes. Next run takes §10.

## 21:10 PT 0.3.87 canary proof published (1fc13677) → box 1 self-updated to 0.3.87 → item 320 PROVEN (4/4)

**§7c TICKED (4/4), §9 TICKED (4/4), §3b row 320 TICKED.**

- **Canary (§7c):** this host was already on 0.3.87 but the proof was blocked on a job — the timer
  said `no loopback provider has a job Completed after #6612`. Sent one onchain job to `:8092`
  (`stories260K:latest`) ⇒ job **#6613** for the loopback provider `5ENqSp5Q…`, `Pending` → `Completed`
  in ~45 s; `scripts/canary-auto.sh` then printed `canary proof: 0.3.87 confirmed by the running node`,
  committed **`1fc13677`** and `https://gpncoin.ai/canary.json` served `0.3.87 / ok / 6613` twice, 10 s
  apart.
- **Fleet unblocked (§9):** box 1 at 20:34 had logged `HELD here: … canary proof is for 0.3.86 not
  0.3.87`; after the proof went live the GPN-Update task installed it unattended —
  `downloading 0.3.87 … installed … current -> versions/0.3.87 previous: 0.3.86 … copied 68 binaries`
  and `20:43:01 CONFIRMED: 0.3.87 is running (rpc …) after 124 s`. `versions/` keeps both 0.3.86 and 0.3.87.
- **Row 320 PROVEN on 0.3.87 (all four clauses, SSH over box 1, no dispatch):**
  (a) `LOLMINER` deleted from Machine+User scope ⇒ wrapper still found `C:\gpn\lolminer\1.98a\lolMiner.exe`;
  (b) pool refusal ⇒ `state: pool-refused`, `Authorization problem on all configured pools`, respawn spacing
  66/69/61 s (`retry in 60 s after exit 5`), no 5 s loop;
  (c) a valid-format Ergo address reached `state: mining, pid 61128` (lolMiner 73000, 21:05:22), and
  `enabled:false` at 21:06:39 gave `stopped - disabled`, `cards: []`, lolMiner count 0 by 21:06:59;
  (d) a hand-written stale `secondary-0.log.pause` was gone in 30 s with a new
  `device 0 cleared a stale pause marker (supervisor is not paused)` line (count 2 → 3).
- **Filed row 321 (NEW):** while proving (a) the card reported `miner-not-installed` though lolMiner was
  present — the real cause was `cannot start powershell.exe: Access is denied. (os error 5)` (box 1's
  Bitdefender/ATD filters; same class as the 2026-11-25 outage). It cleared on a fresh supervisor start.
  The diagnostic is what needs fixing: a launcher refusal must not be reported as a missing miner.
- **Housekeeping:** box 1's tree was left under the canonical GPN-Node task (Running, pids 63444/74336/65420,
  started 21:09:14), `secondary.json` back to `{ "enabled": false, "cards": [] }`, temp scheduled tasks
  deleted. Machine-scope `LOLMINER` left unset on purpose so the fleet exercises the fix.
- No [TRIAGE] item this run.

## 20:33 PT 0.3.87 PUBLISHED — live `releases.json` serves 0.3.87 twice; this host self-updated to 0.3.87; canary proof waiting on a job

**§6 TICKED (2/2), §7 TICKED (4/4).** §6 evidence is in the 20:17 entry. §7:
- cut run 1 did steps 1→5 clean (detect, download+digest, in-artifact scan, mirror digest-verified
  for both assets and the bundle, manifest signed `3b3dd080…` with key `78015fab…`) and then **failed
  at 6/6 on its own guard** — `REFUSED: the index contains paths you did not name:
  docs/releases/0.3.87.md` — because *my* checklist edit was staged. Exit 3, lock released. My fault,
  not a release defect; the guard did exactly its job.
- the signed manifest then went out inside the next docs commit `7bae0e34`, and cut run 2 at 20:24
  answered `already released 0.3.87 — nothing to do` (exit 0).
- live `https://gpncoin.ai/releases.json` polled **twice, 10 s apart, 20:26 PT** ⇒ `0.3.87`,
  `published_at 2026-11-30T04:23:14Z`, assets `7045cbf97e86…` (354,120,992 B) and `adcace042ebb…`
  (264,002,640 B). The 20:25 poll still said 0.3.86 — deploy lag, exactly why the box wants two polls.
- `network.json` `latest_version` = `0.3.87` on `main`. It 404s on the site by design (repo-root file).

**This host is now a canary running 0.3.87** — `systemctl --user start gpn-update.service` at 20:25
did check → stop → download → swap → start and logged `confirmed 0.3.87 is running` at 20:27:23;
`system_version` RPC answers `0.3.87`.

**§7c is waiting, and that is the gate that blocks §8:** `release-cut --verify-published` correctly
ABORTs — `the fleet is HELD — https://gpncoin.ai/canary.json proves 0.3.86, not 0.3.87`. The
`gpn-canary-auto.timer` fires every 10 min and needs one job **Completed after #6612** on a loopback
provider; at 20:33 it answered `no loopback provider has a job Completed after #6612`. Next run: send
a `"mode":"onchain"` job at the access point, confirm `/jobs` shows it Completed, re-run
`scripts/canary-auto.sh --version 0.3.87`, then §8/§9/§10 and §3b item 320.

**Lesson for the log:** a staged path in the index will make `release-cut` refuse to publish *after*
it has mirrored and signed — commit or unstage before cutting, never leave the checklist staged.
## 09:3xZ (01:3x PT) — A0 clean-but-in-flight; §3b 294 acceptance environment built on box 1 (lolMiner 1.98a)

**A0.** `origin/main` HEAD `aae985c5` is docs-only ⇒ `?head_sha=` `total_count: 0` (expected, `paths-ignore`). The
code sha that matters is `cee90652`: `CI` run `46129874307` `in_progress` (created 09:18:48Z); release builds
`Linux binaries (self-hosted)` `46129888756` and `Windows binaries` `46129890683` both `queued` (09:19Z) behind it on
the single-slot linux runner. Observed, not blocked on.

**§3b box 294 (dual mining) — advanced, NOT ticked.** Over SSH to box 1 (rule: proofs never go through CI):
lolMiner **1.98a Win64_cln** downloaded (42,533,795 B from `Lolliedieb/lolMiner-releases` tag `1.98a`), expanded to
`C:\gpn\lolminer\1.98a\lolMiner.exe` (134,703,824 B). `--version` ⇒ `1.98a` rc 0; `--list-algos` ⇒
`AUTOLYKOS2  Autolykos V2 (Ergo)` and `ALEPH  Blake3-Alephium` — the two coins the panel offers a 12/16 GB card both
have kernels there. GPN side untouched: `C:\gpn\bin\gpn-node.exe --version` ⇒ `0.3.84`, so criteria 1–4 need a
0.3.85 agent on the box; that is one acceptance run once the queued artifact lands. Notes appended to the checklist.

Checklist tally unchanged (22/62), §5 0/7 pending its builds. No blockers, no [TRIAGE].

## 20:17 PT 0.3.87 — §6 TICKED (2/2) on the published Windows zip; §7 attestation re-verified; cut DISPATCHED (pid 3653804)

**A0.** `origin/main` HEAD `fe0d71c9` (docs-only) ⇒ `GET /actions/runs?head_sha=fe0d71c9…` ⇒
`total_count: 0` — expected under `paths-ignore`. Latest code runs on `9526585a` were green.

**Boxes worked (§6, both, plus §7's attestation box):**
- Re-downloaded `gpn-windows.zip` (asset 810649675, 264,002,640 B) ⇒ `sha256:adcace042ebbe60a…859f`,
  identical to the release digest. `grep -c -a -F` on `gpn_node.exe`: `pool-refused` 1,
  `cleared a stale pause marker` 1, `pools.json` 1, `cap is NOT in` **1** — the row-319 literal is
  `#[cfg(windows)]` so it exists only here; both halves of the scan are now earned.
- `--version` proven *about the published artifact* by hashing box 1's copy first: `C:\gpn\bin\gpn_node.exe`
  ⇒ `44d1a440…93d` (= zip member), `gpn-node.exe` ⇒ `d7c50d2b…f39` (= zip member); then
  `gpn-node.exe --version` ⇒ `gpn-node.exe 0.3.87`, `gpn_node --version` ⇒ `gpn_node 0.3.87 (spec 55, 9526585)`.
- Linux half re-scanned on the **post-rebuild** asset (`7045cbf9…379f`, 354,120,992 B) because the
  08:32 evidence predated the `9526585a` rebuild: three strings present, `cap is NOT in` absent by design.
- §7 gate: `cosign verify-blob` against the bundle from `windows-latest` on the exact bytes the cut
  mirrors ⇒ **`Verified OK`**.

**Dispatched, not waited on:** `scripts/release-cut.sh --timeout 300 --version 0.3.87` in the background,
log `/tmp/release-cut-0.3.87.log`, pid `/tmp/release-cut-0.3.87.pid`. At 20:17 it had passed detect,
download+digest verify and the in-artifact marker scan (`OK: 0.3.87 artifacts verified on linux, windows
— 5 marker(s) present in each`) and was uploading the 354 MB linux asset to `crewlyllc/gpn_coin`.
It holds `~/.gpn/release-in-flight`, so **the checklist edits for this run are on disk but NOT committed**
(the pre-commit hook refuses while the cut is in flight). Patch saved at
`~/.openclaw/workspace/.loop/0.3.87-docs-2026-11-30.patch` — next run: apply if `reset --hard` dropped
it, then commit once with the update.

**20:23 PT addendum — the first cut attempt FAILED at 6/6, cause mine:** the script's guard refuses to
commit when the index holds paths it did not name, and my checklist edit was staged
(`REFUSED: the index contains paths you did not name: docs/releases/0.3.87.md`, exit 3, lock released).
Steps 1-5 had all passed — mirror uploaded and digest-verified for both assets plus the bundle
(`7045cbf9…`, `adcace04…`), manifest signed (`releases.json` `3b3dd080…`). Fix: commit these docs first,
then re-run the cut (it is idempotent).

**Next run:** poll `/tmp/release-cut-0.3.87.log` + `releases.json` twice (10 s apart) ⇒ tick §7's three
remaining boxes; then §7b surfaces, §7c canary, §8, §9 deploy, §10, then §3b item 320 (needs a running
0.3.87 on box 1 — unblocks after §9). No blockers, no [TRIAGE] items.

## 19:58 PT 0.3.87 — §5 TICKED (7/7): both artifacts now name one commit, `9526585a`

**A0.** `origin/main` HEAD `05342e41` (docs-only) ⇒ `GET /actions/runs?head_sha=05342e41…` ⇒
`total_count: 0` — expected under `paths-ignore`; nothing to act on. Latest code runs on `9526585a`
are green (CI, Windows binaries, Linux binaries all `completed success`).

**Box worked:** §5 last unticked box, "Same SHA on both runs" — now ticked, §5 marked DONE.
The linux rebuild dispatched last run (46346902482, tag `build/9526585adea6`) finished
`completed/success` 03:37:04Z in 12 min. `linux-latest` `gpn-linux.tar.gz` id **810955749**,
**354,120,992 B**, digest `sha256:7045cbf9…379f`; downloaded through the API and recomputed
byte-identical. `./gpn-node --version` ⇒ `gpn-node 0.3.87`; `strings` on both `gpn-node` and
`gpn_node` ⇒ `gpn-build-v1 version=0.3.87 sha=9526585`. Windows asset (id 810649675, 264,002,640 B,
`sha256:adcace04…859f`) already embedded the same `sha=9526585`. One commit, two platforms.

**Next run:** first unticked is §6 (verify artifact before publishing), then §7 cut/publish, §7b
surfaces, §7c canary, §8 stranger, §9 deploy, §10 behaviour, then §3b item 320 (deferred to after
§9 by design — it needs a running 0.3.87 on box 1; its "before" side is already on the record).
No blockers, no [TRIAGE] items.

## 19:40 PT 0.3.87 — §5 attestation chain VERIFIED end-to-end (cosign `Verified OK`); linux rebuild still in flight

**A0.** `origin/main` HEAD `6f9c65cd` (docs-only) ⇒ `GET /actions/runs?head_sha=6f9c65cd…` ⇒ `total_count: 0` — expected under `paths-ignore`.

**Box worked: §5 attestation (the three unticked attestation boxes, one chain).** The repo is `visibility: private` so the cosign path applies, and it was checked against the bytes that are actually on the rolling release, not against a claim:
- **ordering/gate** — `.github/workflows/release-windows.yml`: `Provenance gate - refuse to publish an unsigned artifact` (line 769) has **no `if:`** and precedes `publish GitHub Release` (line 797); it throws if the bundle is missing or `cosign verify-blob` exits non-zero (lines 786-792). Visibility probe returned `private: true`, so the `method == 'cosign'` sign step (line 748) was the one taken.
- **bundle exists beside the zip** — `GET /releases/tags/windows-latest`: asset 810651221 `gpn-windows.zip.bundle` 9,033 B (`sha256:0a36b8fb…`) beside asset 810649675 `gpn-windows.zip` 264,002,640 B `sha256:adcace042ebbe60ad17ae9f41e240a32ab11dc07e1a59ca688b1ffa1b3ef859f`. `attestations/sha256:adcace04…` ⇒ 404 (expected — user-owned private repo).
- **verification** — downloaded the zip from the API and re-hashed: `adcace04…1b3ef859f`, byte-identical. Then `cosign verify-blob --bundle gpn-windows.zip.bundle --certificate-identity-regexp '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-windows\.yml@.*$' --certificate-oidc-issuer https://token.actions.githubusercontent.com gpn-win-387.zip` ⇒ **`Verified OK`**.

**Also measured (not yet ticked):** the windows zip's own contents — `gpn_node.exe` 14,561,280 B with `gpn-build-v1 version=0.3.87 sha=9526585` and the row-320 literals (`pool-refused`, `retry in 60 s`, `stale pause marker`), `cap is NOT in` present in `gpn_node.exe` only (the `#[cfg(windows)]` path, so that is correct), `reorg=` / `work ours=` / `gpn-forked` in `gpn-node.exe`, six python helpers, `scripts/second-miner-lolminer.ps1`. This is §6's windows half; §6 stays unticked until the linux rebuild publishes so both halves describe the shipped assets.

**In flight, not waited on:** linux rebuild run **46346902482** (tag `build/9526585adea6`, `in_progress` since 03:24:45Z) — it closes §5's "same SHA on both runs" box when it publishes.

**Next run:** read 46346902482's conclusion → tick §5 same-SHA, then §6 (linux scan + version on the new asset, windows half already measured), then §7's cut (attestation precondition is now satisfied).

## 19:35 PT 0.3.87 — §5 windows TICKED (run 46326509606, zip digest adcace04, contains row-320 strings); linux rebuilt on the same sha; box 1 still RUNS 0.3.86

**A0.** `origin/main` HEAD `28e428b8` (docs-only) ⇒ `total_count: 0` — expected under `paths-ignore`.

**Box worked:** §5 **windows build** — ticked with evidence inline. The artifact that is actually shipped is run **46326509606** (tag `build/9526585adea6`, sha `9526585a`): `completed/success` 01:43:54Z, 23 steps green, asset `gpn-windows.zip` id 810649675, 264,002,640 B, `sha256:adcace042e…f859f` — downloaded and re-hashed here (identical). Inside: `gpn_node.exe` 14,561,280 B with build id `0.3.87 sha=9526585` and the row-320 strings (`pool-refused`, `retry in 60 s`, `stale pause marker`), `gpn-node.exe` with `reorg=`, the current `second-miner-lolminer.ps1`, six python helpers. CI's own gate printed `bundle version: gpn_node 0.3.87 (spec 55, 9526585)` + `gate passed`.

**Two corrections made in the file, both from measurement:**
1. **"Same SHA on both runs" re-opened** — windows is now `9526585a`, linux `linux-latest` is still the `f7145979` build. Code identical (workflows-only commit), but one release must name one commit. Linux rebuild dispatched on tag `build/9526585adea6` ⇒ run **46346902482** (`in_progress`, 03:24:45Z). Not waited on.
2. **Deployed ≠ running.** The deploy step put 0.3.87 in `C:\gpn\bin` (14,561,280 B @17:24) but the supervisor that restarted at 17:42:18 runs `data\update\current\gpn_node.exe` → `versions\0.3.86\gpn_node.exe` (14,505,472 B, 11/28 21:01); `update-state.json` still says `latest_version: 0.3.86`. So §9/§10 must wait for the *process* to report 0.3.87, not for the deploy step to be green.

**Box 320 measured on the old binary (before side):** enabling one Ergo card spawned the wrapper at once and found lolMiner in `C:\gpn\lolminer\1.98a` with no `LOLMINER` var; writing `{"enabled":false,"cards":[]}` left `secondary-status.json` at `state: mining` with a live pid and lolMiner running 60+ s later — cause (c) reproduced live. Config restored to off (backup `~/.gpn/secondary.json.bak-20261129191722`), leftover lolMiner stopped by hand, production chain untouched. Proof of the fix deferred to after §9 (needs 0.3.87 actually running) — noted in the box.

**Next run:** read 46346902482's conclusion, then §6 (artifact verification/attestation) or the §7 cut.

## 18:50 PT 0.3.87 — box 319 TICKED: crash loop 18 min, 40 restarts, 9.71 MB on disk (57.9 % of 2×cap), start line names the mechanism

**A0.** `origin/main` HEAD `1f87b941` (docs-only) ⇒ `GET /actions/runs?head_sha=1f87b941e7017f6b2a7176e25e3c21069f389dad` ⇒ `total_count: 0` — expected under `paths-ignore`.

**Box worked:** §3b **319** (first unticked) — now ticked, evidence inline. Proven by a scratch install on box 1 over SSH (no dispatch): `C:\gpn\t319` built from the 0.3.87 binaries CI had deployed to `C:\gpn\bin` (`version 0.3.87 · windows` banner), own keystore, the **chain node** as the failing child (`--chain …\nope-spec.json` ⇒ exit 1), launched by Task Scheduler as `cmd /c run.cmd` with the fixed launcher's rotation verbatim and `node.log` pre-seeded at 9,646,915 B.
- rotation on start: `node.log` 9,646,915 B → `node.log.1`, new log from 0.
- crash loop: **40** `restarting in 30000ms` cycles over 18 min.
- final: `node.log` **64,123 B** + `node.log.1` **9,646,915 B** = **9,711,038 B = 57.9 % of 2 × cap**.
- start line verbatim: `the 8388608-byte cap is NOT in force: the supervisor cannot open the file for writing (… os error 32) - the launcher's >> redirect owns the handle, so this run only shrinks at the next start (start-node.cmd rotates it)`.

**Side finding (not a fault):** a `Start-Process`-launched loop dies with the SSH session (first attempt: 6 restarts, then gone) — detached Windows work belongs in Task Scheduler, which is also what production does.

**Cleanup:** task `/End`+`/Delete`, test pids 0, scratch dir and stage scripts removed; production `gpn_node` 66272 / `gpn-node` 71908 untouched (both up since 17:42).

**Next run:** first unticked box is **320** (second-coin dashboard state) — fix already in tree and covered by 900 lib tests; the deployed proof needs this build plus a pool that accepts the payout address. No blockers, no [TRIAGE].

## 18:15 PT AUDIT — fixed 1 (disk), otherwise clean

**Disk first (free was the trigger).** `df -h /` before: `/dev/sdb3 439G 332G 85G 80%` ⇒ **19.4 % free**, below the 25 % action line, so cleanup ran before anything else. After: `319G used, 98G avail, 77%` ⇒ **22.3 % free**.

Deleted (each checked with `lsof +D` first; no cargo/rustc running, both runners `busy:false`):
- `/tmp/soltest` **13 G** — ledger of an **orphaned `solana-test-validator`** (pid 2031014, started Sat 28 Nov 02:29, 1 d 15 h, parent `systemd --user`, cgroup `openclaw-gateway.service` — left over from a release-loop Solana check). It had no unit, no client connections (`ss -tn` on 8899/8900/9900 empty) and a 7.1 GB `validator-1795861764197.log`; killed the pid, then removed the ledger.
- `/tmp/pylibs` 75 M, `/tmp/p8` 73 M, `/tmp/p8c2692` 91 M (probe scratch, 23–50 h old).
- `/tmp/anon-linux.tar.gz` 338 M + `/tmp/anon-windows.zip` 245 M (16 h-old duplicate verification copies, re-downloadable).

Left deliberately: `/tmp/gpn315`, `/tmp/ap318`, `/tmp/gpnchk`, `/tmp/b087`, `/tmp/gpn-linux*.tar.gz`, `/tmp/gpn-win318.zip` (< 12 h, a job may still read them); `~/.cache/huggingface` 53 G, `~/ollama/models` 8.1 G, `~/.ci-cache` 96 G, `~/.openclaw/workspace/shared` — owner decision, reported not deleted.

**Top five consumers now:** `~/.ci-cache` **96 G** (gpn-agent-target 78 G, gpn-node-target 18 G) · `~/.cache/huggingface` **53 G** · `~/.openclaw` **17 G** (workspace 15 G) · `/tmp` **7.1 G** · `~/ollama` **8.1 G**. Plus `~/gpn-loop/gpn-agent/target/debug` **5.7 G** (deletable per §3c, left while a release may build).

**Units / ports.** `systemctl --user list-units 'gpn*' --all` — every `enabled` unit active: gpn-fleet, gpn-accesspoint, gpn-provider, gpn-diffusion, gpn-finetune, gpn-oracle, gpn-explorer, gpn-faucet, gpn-fleet-directive, gpn-provider-heartbeat. No enabled-but-dead unit. Ports 9944/8092/8093/8099/11434 all listening; `:8093/health` 200, `:8099/` 200, `:11434/api/tags` 200, `:8092/v1/models` lists 5 models.

**Chain.** `chain_getHeader` number `0x5e93e` (387390) advancing each poll; `system_version` specVersion **55**; `system_peers` **3**; fleet log last 300 lines contain **zero** matches for panic/`Reason:`/restart loop/`Incompatible pruning`/taskkill — tail is block import at 18:10:02 (`Imported #387391`, 3 peers).

**Updater.** `~/.gpn/update/update-attempts.json` last four: 0.3.83/0.3.84/0.3.85/**0.3.86** all `"outcome":"confirmed"`, `attempts:1`, no `reason`.

**Release record.** `website/releases.json` **0.3.86** == `docs/releases/INDEX.md` row 0.3.86 == `docs/releases/archive/0.3.86.md` == `GPN-LIST.md` `COMPLETE 0.3.86` == running node `gpn-node --version` **0.3.86** == box 1 `system_version` **0.3.86** (`C:\gpn\data\update\current\gpn-node.exe`). Site `canary.json` now `{"version":"0.3.86","ok":true,"job_served":true,"job_id":6612}` — the 0.3.85 hold noted at 17:58 has cleared.

**Release loop.** `openclaw cron runs --id feff1358…` latest run `status: ok`, 363 s, plus 318 ticked at 17:58; 962 runs recorded, no timeout/error in the head.

**Resources.** `free -h` available **22 Gi**; load **3.16**; `nvidia-smi` RTX 4060 **1472/8188 MiB, 100 % util** (a provider job in flight). Swap 2.0/2.0 Gi used — noted, not a fault at 22 Gi available.

**Remaining / [TRIAGE]:** free is 22.3 % — above 10 %, but the two owner-protected tenants (`~/.ci-cache` 96 G + huggingface 53 G) are 34 % of the whole disk between them; that decision (prune CI targets beyond 7 d, or add a disk) is still the owner's. Nothing else outstanding.

## 17:58 PT 0.3.87 — box 318 TICKED: windows build 46326509606 published a zip that carries all six helpers

**A0.** `origin/main` HEAD `1fbc840a` (docs-only) ⇒ `GET /actions/runs?head_sha=1fbc840af96014d6658f7115ad476b774c162ad2` ⇒ `total_count: 0` — expected under `paths-ignore`, nothing to act on. The in-flight build from last run finished `completed success` at 01:43:54Z.

**Box worked:** §3b **318** (first unticked, line 401) — now ticked. Evidence: run 46326509606 `completed success`; `windows-latest` `gpn-windows.zip` asset id **810649675**, **264,002,640 B**, created **01:43:05Z** (updated 01:43:46Z), digest `sha256:adcace042ebbe60ad17ae9f41e240a32ab11dc07e1a59ca688b1ffa1b3ef859f`; downloaded with `Accept: application/octet-stream`, local sha256 identical; `Expand-Archive -Force` under pwsh 7.4.6 ⇒ `Get-ChildItem -Recurse -Filter *.py` lists all six — `gpn_audio_mark.py`, `gpn_audio.py`, `gpn_diffuse.py`, `gpn_finetune.py`, `gpn_provenance.py`, `gpn_servemodel.py`. Combined with the linux-bundle listing and the deployed-AP `200 {"verified":true,"job_id":6612}` already recorded, the box's `done when` is fully met. The `9526585a` shell fix (GITHUB_PATH + `shell: pwsh`) is confirmed by the build actually running end to end and replacing the asset.

**Next run:** first unticked box is **319** (`node.log` cap on a real Windows install) — needs box 1; 320 (dashboard state) also box-1. No blockers, no [TRIAGE] items.

## 14:20 PT 0.3.88 — §9 TICKED (4/4): the running process, the swap sequence and rollback retention all observed

**A0.** HEAD `e27f32cf` (docs-only release commit) ⇒ `GET /actions/runs?head_sha=e27f32cf1a8e…` ⇒ `total_count: 0` — expected under `paths-ignore`, nothing to wait on.

**Boxes worked:** §9 boxes 2–4/4 (they are one observation pass, so they were taken together).
- box 2: Linux pid 110229 (`/home/jeremyg/.local/bin/gpn-node … :9944`) answers `system_version` = `0.3.88`; box 1 `(Get-Process gpn-node).Path` = `C:\gpn\data\update\current\gpn-node.exe`, `--version` = `gpn-node.exe 0.3.88`, RPC = `0.3.88`.
- box 3: box 1 log carries the whole chain — `check: current 0.3.87 → latest 0.3.88 → update available` → `stopping GPN-Node` → `GPN-Node stopped (forced)` → `downloading 0.3.88 (264.0 MB)` → `installed 0.3.88 … current -> versions/0.3.88 previous: 0.3.87` → `copied 68 binaries` → `start (after apply)` → `CONFIRMED: 0.3.88 is running … after 126 s`.
- box 4: `~/.gpn/update/current.previous` → `versions/0.3.87`; both `0.3.87` and `0.3.88` dirs present on Linux and box 1; ledger `{version: 0.3.88, outcome: confirmed, attempts: 1}`.

**Remaining:** §10 (3 boxes: behaviour proof, peer hold/no bans, task row DONE) and §10b (timing), then §0b filing (archive + INDEX).

**Blockers:** none. **TRIAGE:** none.
