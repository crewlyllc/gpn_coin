## 13:20 PT 0.3.100 §5 COMPLETE — windows build green on febb6a87, zip + bundle published and cosign-verified

- **A0 (CI):** HEAD `60eaf0df` is docs-only ⇒ no run (`total_count 0`, expected). Code sha `febb6a87` CI `47901621966`: audit ✓, fmt+clippy ✓, secret-scan ✓, linux build+unit ✓ 21:14:40Z, GPU testnet ✓, macOS manual job cancelled (not in manifest); windows job `146955661814` still in progress on `DESKTOP-USBUADL` — noted, not waited on. The 19:22Z `startup_failure` on that sha is GitHub-side (0 jobs, unchanged `ci.yml`) and the dispatch run on the same sha is executing its full job set, so it carries no code signal.
- **§5 windows — GREEN, ticked.** Run `47901781432` completed **success** 21:19:33Z (job `146916403426` on `DESKTOP-DPJR60M-build`; `build node` green 21:17:03Z, keyless sign green, publish green). Read from the release, not the log: `windows-latest` `gpn-windows.zip` **264,578,291 B**, `sha256:65655eaa304cc402aa1368f0ba26597d72149db8f9b48c8b4879b15749f3b2da`, `updated_at 21:19:27Z` (newer than the 19:38:51Z dispatch ⇒ the `febb6a87` build, replacing the superseded `09bb9d74` 264,333,351 B one) + `.bundle` 9,049 B at 21:19:28Z.
- **§5 same-SHA confirmed:** linux `47901775431` (19:58:07Z) and windows `47901781432` (21:19:33Z) both `head_sha febb6a87`.
- **§5 attestation ordering ticked from the run's own job steps, not the file:** package → visibility check → attest(public)=skipped → keyless sign(private) ✓ → provenance gate (no `if:`) → publish. Repo is `private`, so cosign is the mechanism.
- **§5 attestation-exists + verify-artifact ticked:** re-downloaded both assets by asset id with `Accept: application/octet-stream`; `sha256sum` matches the published digest and size; `cosign verify-blob --bundle … --certificate-identity-regexp '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-windows\.yml@.*$' --certificate-oidc-issuer https://token.actions.githubusercontent.com` ⇒ **Verified OK**. `GET /attestations/sha256:65655eaa…` ⇒ 404, the documented answer on the private path.
- **Next run:** §6 — extract the zip, scan binaries for the batch's code literals (387's `nothing recorded to stop`, 388's `catch-up:`, 390's `--prepare`) and confirm `0.3.100` in the binaries; then §7 `release-cut.sh`, re-verify the digest against `releases.json` after the cut, then §7b/§7c.
- Stopped after §5 per the one-box rule. No [TRIAGE], nothing needs Jeremy.

## 12:35 PT 0.3.100 — cancelled the doomed 95-min CI run on the old sha; the release Windows build now has the runner

- **Cause of the stall, measured:** the single-slot Windows runner was executing CI run `47896952371` (`f69feaa2`, started 18:58:45Z, its Windows job 19:04:38Z). That run could not end green — its own `Dependency audit` job failed at 19:01Z (`error: 13 vulnerabilities found!`), fixed later by `febb6a87` — and `f69feaa2` is an ancestor of HEAD. It was 90+ min old (95 min as a run), so under the loop's stale-run rule it was **cancelled**: `POST /actions/runs/47896952371/cancel` ⇒ 202, then `status completed, conclusion cancelled`.
- **Effect (observed, not assumed):** 60 s later the runner `DESKTOP-DPJR60M-build` picked up **the release build** — `47901781432` (`febb6a87`, Windows, tag `build/febb6a8756a2`) is `in_progress`. CI `47901621966` remains `queued` and will start behind it or on the freed jobs; it is not on this box's critical path for the artifact.
- **Why cancel was right and not "killing live work":** the job was still advancing (step 8 `Build + test gpn-agent`), but the run's conclusion was already failure and its sha is superseded — completing it produced no information the release needs, only ~75 more minutes of serialised runner time ahead of the artifact this loop is waiting on.
- **§5 windows box:** handle and acceptance test updated in `docs/releases/0.3.100.md` (green + zip `updated_at` newer than 19:38:51Z + sha256 from the release asset). Not ticked — the build is running.
- No [TRIAGE], nothing needs Jeremy.

## 12:2x PT 0.3.100 §5 windows still queued — the runner is on three serial Windows jobs; cancel deadline 20:34:38Z

- **A0 (CI on origin/main HEAD `bcd5b6ca`):** no run exists for that SHA (`head_sha=bcd5b6ca…` ⇒ `total_count 0`) — docs-only commit, expected per `ci.yml` paths-ignore. Nothing to act on.
- **Also checked (not HEAD):** CI `47900254973` on `febb6a87` ⇒ `startup_failure` with **0 jobs** at 19:22:29Z — GitHub-side startup failure on an unchanged `ci.yml`, already re-dispatched as `47901621966` (workflow_dispatch, still `queued`, blocked by the `ci-refs/heads/main` concurrency group). No code signal in it.
- **§5 windows box — handle read, still not ticked.** Run `47901781432` (`febb6a87`) `queued` since 19:38:51Z. `windows-latest` still serves the superseded `09bb9d74` zip (264,333,351 B, `updated_at 19:04:29Z`). Runner `DESKTOP-DPJR60M-build` `busy=True` on CI job `146902011393` (`f69feaa2`), started 19:04:38Z — **73 min** at 20:18Z and *advancing* (step 7 `Build + test gpn-node` green 19:51:07Z, step 8 `Build + test gpn-agent` in_progress since 19:51:27Z), so not stalled.
- **Queue ordering measured (the real delay):** `CI f69feaa2` (running) → `CI 47901621966` (`febb6a87`, held by `ci.yml` `concurrency: group ci-${{ github.ref }}, cancel-in-progress: false`) → release `47901781432`. Three serial ~75-min Windows jobs.
- **Decision recorded, not taken: 73 min < the 90-min stale-run threshold** in the loop rules, so `47896952371` was NOT cancelled this run. It is nevertheless pure tail loss — `f69feaa2` is an ancestor of HEAD and its only red (13 RustSec advisories) was fixed by `febb6a87` — so the **next run cancels it once it passes 20:34:38Z (90 min)** to let CI `47901621966` start. Written into the §5 box so the decision does not have to be re-derived.
- Repo is `private` (attestation path = cosign keyless) and `cosign` is present at `~/.local/bin/cosign` — §5 attestation boxes' prerequisites are in place for when the zip lands.
- No [TRIAGE], nothing needs Jeremy.

## 12:06 PT AUDIT — clean (disk healthy, chain mining, all enabled units up; box1 off-tailnet known, one transient loop edit error)

- **Disk first (owner rule):** `df -h /` ⇒ **117G avail / 439G (26.6% free)** — above the 25% immediate-clean threshold, so no cleanup forced. `free -h` ⇒ **23Gi available**; load 1.87; GPU 6270/8188 MiB @ 100% (mining, expected).
- **Top 5 consumers (measured):** `~/.ci-cache` **57G**, `~/.cache/huggingface/hub` **53G** (models — not touched per owner rule), `~/.openclaw` **17G** (of which `workspace/shared` **15G**, `agents/main/sessions` 494M, `state` 28M), `~/ollama` **8.1G**, `/tmp` **2.7G** (stale `gpn-*` scratch dirs >3d are only **4.3M** — the rest is other files, not mine to sweep). All models/caches left in place as instructed.
- **Units vs enabled:** all ten enabled `gpn*` units are `active/running` (accesspoint, diffusion, explorer, faucet, finetune, fleet, fleet-directive, oracle, provider, provider-heartbeat). `gpn-node` disabled = supervised by `gpn-fleet` (expected). No enabled-but-dead unit.
- **Ports:** 9944 RPC (405 = POST-only, ok), 8092 `/v1/models` ⇒ 4 models listed, 8093 `/status` ⇒ active, 8099 dashboard 200, 11434 ollama 200.
- **Chain:** `system_version` ⇒ **0.3.99**; `system_peers` ⇒ **1** (ok, ≥1); `system_health` peers 1, not syncing; blocks advancing **#430656 → #430660** over ~2 min with `⛏ GPU sealed block` lines — mining live.
- **Logs:** `journalctl --user -u gpn-fleet -n 1000` ⇒ **0** `panic`/`Reason:` hits; `gpn-update.service` finished clean each hourly fire; `~/.gpn/update/update-attempts.json` last entry `0.3.99 outcome:confirmed release_id f0114dd…`.
- **Release record:** 0.3.99 has an `INDEX.md` row, `archive/0.3.99.md` (70,275 B), **3** `COMPLETE 0.3.99` rows in `GPN-LIST.md`; `site releases.json version 0.3.99` == running node **0.3.99** == tree. Consistent. (0.3.98 shows 0 `COMPLETE` rows — superseded the same day, doc row still labelled COMPLETE 0.3.97 lineage; not a live fault, noted.)
- **Release loop:** `openclaw cron runs` total **1477**, active, working 0.3.100. Most recent entry `status:error` — `⚠️ 📝 Edit: in ~/gpn-loop/docs/releases/0.3.100.md failed` (a mid-release edit race while the bundle is open); the nine runs before it are `ok` and the loop retries each cycle. Not escalated — loop-owned, non-repeated. Left release docs/units untouched while 0.3.100 is in flight.
- **Box 1:** `scripts/box1.sh` ⇒ unreachable over the tailnet (`ssh rc=255`, SOCKS general failure). Known watch item (off-tailnet, box1 lane documented in NEEDS-TRIAGE); no tailscale CLI on this host to re-heal it. No new action; recorded.
- No [TRIAGE], nothing that needs a decision.

## 11:58 PT 0.3.100 §5 linux rebuilt and re-ticked; windows still queued behind CI on the single-slot runner

- **A0 (CI on origin/main HEAD `ddbafadd`):** no run exists for that SHA (`GET /actions/runs?head_sha=ddbafadd…` ⇒ `total_count 0`) — it is a docs-only commit (`ci.yml` paths-ignore), so no run is expected. CI run `47901621966` on `febb6a87` is not a HEAD run and was not waited on.
- **§5 linux box — completed for real.** Rebuild run `47901775431` (`febb6a87`) ⇒ **completed success** at 19:58:07Z (started 19:38:48Z). Artifact verified on the release: `GET /releases/tags/linux-latest` ⇒ `gpn-linux.tar.gz` **355,484,390 B**, `sha256:3a2fd6d34b9db63cc0e360093cae8171e725ce3d469556a4f456d3dffaf6ca06`, `updated_at 19:57:16Z`, plus `.bundle` (9,209 B, 19:57:18Z). Both post-date the dispatch ⇒ this is the `febb6a87` build, replacing the superseded `09bb9d74` one. Box re-ticked with that evidence.
- **§5 windows box — handle read, not ticked.** Run `47901781432` still `queued` at 19:58Z, and that is contention not a fault: `DESKTOP-DPJR60M-build` is `busy=True` running CI run `47896952371` (`f69feaa2`, started 18:58:45Z) on a single-slot runner. `windows-latest` still serves the superseded zip (264,333,351 B, `updated_at 19:04:29Z`), so the box stays open with the handle and the acceptance test written into it (green + zip newer than 19:38:51Z).
- **Next run:** read `47901781432` once; if green tick §5 windows + same-SHA, then the three attestation boxes on the new zip, §6 literal scan + `--version`, dispatch `release-cut.sh` and end.
- **Queue depth seen at 11:59 PT:** CI run `47896952371` (`f69feaa2`) still `in_progress` after 61 min on the Windows runner, and CI `47901621966` (`febb6a87`, the green CI `release-cut` needs) is `pending` behind it, with the windows build third in line. Not yet the 90-min point that authorises a cancel; next run checks it again before dispatching anything new.
- No [TRIAGE], nothing needs Jeremy.

## 11:41 PT 0.3.100 §5 rebuilt from febb6a87 — old artifacts predated the RustSec fix; dispatched and ended

- **A0 (CI on origin/main HEAD `febb6a87`):** push run `47900254973` ⇒ `startup_failure`, **0 jobs** on an *unchanged* `ci.yml` (identical to the one that passed at 16:05 on `09bb9d74`) — not a code signal, a GitHub-side startup failure. Rerun refused (`"This workflow run cannot be retried"`), so re-dispatched CI on `main`: run `47901621966` now `pending` on `febb6a87`. That run is also what gives `release-cut` a green CI for the same sha later.
- **Root cause of the *real* problem — SHA drift:** §5's windows build `47889633719` (sha `09bb9d74`) completed **success** 19:04Z, publishing `gpn-windows.zip` (264,333,351 B) + `.bundle` (9,033 B) to `windows-latest`; linux `47889606996` likewise green. BUT both artifacts are from `09bb9d74`, whose `Cargo.lock` still carries **snow 0.9.6 / serde_json 1.0.151 / wasmtime 36.0.23** — the exact advisories that `febb6a87` (landed 19:19Z, *after* the builds) was written to clear (`git show 09bb9d74:gpn-agent/Cargo.lock` vs `febb6a87`). `09bb9d74` is an ancestor of HEAD, 0.3.100 is unpublished (`releases.json` = 0.3.99), so shipping the old zip ships the bugs main claims to fix.
- **Fix:** rebuilt both platforms from `febb6a87` — `dispatch-release.sh` tagged `build/febb6a8756a2`; linux `47901775431` (in_progress), windows `47901781432` (queued), unix/macOS `47901778421` (skipped). Handles written into §5 linux/windows/same-SHA boxes; commit `7d810e4` pushed (docs-only). **Ended the run per the dispatch rule** — no in-run waiting.
- **Next run:** read `47901621966` (CI) + `47901775431`/`47901781432` once. If all green: tick the rebuilt §5 linux+windows boxes and same-SHA, then §5 attestation-order / same-digest / `cosign verify-blob` on the *new* zip, §6 literal scan + `--version`, then dispatch `release-cut.sh` and end.
- No [TRIAGE], nothing needs Jeremy.

## 11:2x PT 0.3.100 CI red fixed — 13 new RustSec advisories (dep audit)

- **A0:** `origin/main` HEAD `f69feaa2` check-runs ⇒ `Dependency audit (cargo-audit / cargo-deny)` **completed failure**; other checks green/in_progress. Job log `146902011252`: step `cargo-audit (gpn-node)` ⇒ exact line `error: 13 vulnerabilities found!`, `Scanning Cargo.lock for vulnerabilities (1051 crate dependencies)`.
- **Classified:** upstream — RustSec published 13 advisories for crates on 2026-11-29/12-04 that no prior run could have seen. Which crates: curve25519-dalek 4.1.3 (RUSTSEC-2026-0620), serde_json 1.0.151 ×2 (0649/0650), snow 0.9.6 (0626), wasmtime 36.0.23 ×9 (0633/0634/0637/0638/0639/0640/0642/0646/0648).
- **Fixed the fixable, not ignored them:** patched both locks — `cargo update -p serde_json --precise 1.0.157`, `-p snow --precise 0.9.7`, gpn-node `-p wasmtime --precise 36.0.24` (all wasmtime-internal-*/winch at 36.0.24).
- **Ignored only the pinned parents, with mechanism:** RUSTSEC-2026-0620 needs dalek 5.1 (= ed25519-dalek 3 + polkadot-sdk bump) but the advisory itself scopes the bug to nightly-only AVX-512 builds (1.1–3.2: nightly `simd_backend` + `target_feature=+avx512ifma`; 4.0–4.1.3: nightly + avx512ifma/avx512vl CPU), and every release here builds stable 1.98.1 with no `target-cpu=native` — so the backend is not compiled in. The 9 wasmtime-8 ids are the same sp-core 28 pin already ignored 26 times (gpn-agent executes no wasm). Entries added to `gpn-node/.cargo/audit.toml`, `gpn-agent/.cargo/audit.toml`, `deny.toml`.
- **Narrowest local check, all four CI steps reproduced:** `cargo audit` gpn-node exit **0** (37 allowed warnings), gpn-agent exit **0** (20); `cargo deny --config ../deny.toml check advisories bans licenses sources` gpn-node exit **0** (`advisories ok, bans ok, licenses ok, sources ok`), gpn-agent exit **0**. `cargo metadata --locked` exit 0 on both workspaces.
- **Stop after one push** per A0. Release checklist 0.3.100 untouched (its §5 windows run `47889633719` still the open box for the next run).
- No [TRIAGE], nothing needs Jeremy.

## 10:56 PT 0.3.100 windows build still running (35 min) — attestation mechanism confirmed = cosign keyless

- **CI (A0):** `origin/main` HEAD `526b352b` is docs-only ⇒ `total_count: 0` for that sha (paths-ignore intact). Preceding code sha `09bb9d74` CI run `47862123136` = success.
- **§5 windows box still open (correctly):** run `47889633719` (sha `09bb9d74`) `in_progress` since 18:21:25Z (≈35 min). Steps 1–10 green (encoding guard, rust, build agent, polkadot-sdk pre-checkout); step 11 `build node` running; attest/publish steps pending. Not stale (<90 min) ⇒ no cancel, no re-dispatch, no in-run waiting per dispatch rule.
- **Attestation mechanism resolved ahead of time:** `GET /repos/jeremyzguo/gpn_coin` ⇒ `"visibility": "private"`, `private: true`. So §5's private path applies: cosign keyless (Fulcio/Rekor via Actions OIDC) + `gpn-windows.zip.bundle` beside the zip; the `attestations/sha256:` endpoint will 404 there and that is not a failure.
- **Current published state unchanged:** `https://gpncoin.ai/releases.json` ⇒ `version 0.3.99` (linux sha256 `f0114ddc…`), i.e. 0.3.100 not yet cut — correct, §6/§7 are gated on the windows zip.
- **Next run:** read `47889633719` once. If green: tick windows + attestation-ordering + same-digest boxes, run §6 literal scan/`--version`, verify the zip with `cosign verify-blob --bundle …` against the `releases.json` digest, then dispatch `release-cut.sh` and end the run. If red: quote the failing step's line and fix per the failure rule.
- No [TRIAGE], nothing needs Jeremy.

## 10:38 PT 0.3.100 linux build GREEN and banked; windows still mid-build — run ended per dispatch rule

- **CI (A0):** `origin/main` HEAD `d4cf2c79` is docs-only ⇒ `total_count: 0` for that sha (paths-ignore intact), nothing to read.
- **§5 linux box TICKED:** run `47889606996` (`release-linux-selfhosted.yml`, sha `09bb9d74`) ⇒ **completed success** at 18:36Z. Asset verified at the release, not the log: `GET /releases/tags/linux-latest` ⇒ `gpn-linux.tar.gz` 353,732,538 B `sha256:bd0be24e…db349`, `updated_at 18:36:34Z`, plus `gpn-linux.tar.gz.bundle` 9,229 B.
- **§5 same-SHA box TICKED:** both runs report `head_sha 09bb9d74c2…` via the API (`47889606996`, `47889633719`); `release-unix.yml` `47889612747` = macOS, skipped, not in manifest.
- **§5 windows box still open (correctly):** run `47889633719` `in_progress`, 18:21:25Z start (~17 min) — steps 1–10 green, step 11 `build node` running, attestation/publish steps pending. Not stale (<90 min), so no cancel/re-dispatch.
- **Nothing else advanceable:** the next boxes (attestation, §6 scan/`--version`, §7 cut) all need the windows zip. Batch rule respected (no new bundling while 0.3.100 is in flight).
- **Next run:** read `47889633719` once. If green, tick the windows + attestation + same-digest boxes, take §6's literal scan/`--version`/`cosign verify-blob` on the published zip, then dispatch `release-cut.sh` and end the run.
- No [TRIAGE], nothing needs Jeremy.

## 10:35 PT 0.3.100 §5 gate GREEN, both platforms dispatched — §1/§2/§5 boxes ticked, run ended

- **CI (A0):** no run for docs HEAD `a7e19587` (`total_count: 0`, docs-only — expected).
- **§5 prebuild gate: GREEN.** CI run `47862123136` (release sha `09bb9d74`) ⇒ `completed success`:
  fmt+clippy ✓, secret-scan ✓, linux build+test ✓, windows job `146801905389` on
  `DESKTOP-DPJR60M-build` ⇒ step 7 (gpn-node release) ✓, step 8 (gpn-agent release) ✓. Sampled box 3
  mid-flight (`Get-CimInstance Win32_Process` ⇒ cargo running `diagnose_cli` test binaries) to prove
  it was progressing rather than stalled, instead of waiting in-run.
- **§5 dispatched once, handles recorded:** tag `build/09bb9d74c217` — linux `47889606996`,
  unix/macOS `47889612747` (not in the manifest), windows `47889633719`. Dispatch-and-end: the next
  run reads the conclusions, verifies digests/attestation (§5–§6), then `release-cut.sh` (§7).
- **§1/§2 ticked with fresh evidence at HEAD:** node `seal_slot`+`catch_up` 17 passed; agent
  `nodestatus` 7, `channel_jobs` 2, `row_386` 1, `row_387` 1, `gpn_update` 16, canary-report.py 24;
  `cargo fmt --check` exit 0 in both workspaces; pre-fix absence quoted per row
  (`git show <fix>^` ⇒ 0 refs / file absent); all six call sites grepped; six fix commits in tree.
- **§5 box 4 + second miner (row 321) re-measured over SSH on box 3:** secondary miner enabled ⇒
  `state: mining` (pid 9272, lolMiner live), then disabled ⇒ `cards: []`, 0 lolMiner, node still
  0.3.99. Noted separately: that box's 04:49 miner runs ended `pool-refused: Authorization problem`
  (pool credential, not wrapper launch — filed here, not a release blocker).
- **Remaining:** released-build verification (§5 attestation/$6 strings, §7 cut, §7b surfaces, §7c
  canary, §8 stranger, §9 deploy, §10 live halves of rows 385–390, then §0b filing).
- No [TRIAGE], nothing needs Jeremy.

## 09:56 PT 0.3.100 §5 gate still building (step 8 gpn-agent, 32 min in) — noted, ended run

- **CI (A0):** no run for docs HEAD `f33be31f` (`total_count: 0`, docs-only — expected).
- **Gate run `47862123136`** (release sha `09bb9d74`) `in_progress`, started 16:37:14Z (~79 min):
  `fmt + clippy` ✓, `secret-scan` ✓, `Build + unit tests (linux)` ✓ (17:02:48Z). Windows job
  `146801905389` on `DESKTOP-DPJR60M-build`: steps 1–6 green, **step 7 `Build + test gpn-node
  (release)` ✓ 17:23:57Z**, **step 8 `Build + test gpn-agent (release)` in_progress since
  17:23:57Z (32 min)**, post-checkout pending. Under the 90-minute stale line, so no cancel —
  and a Windows release build of gpn-agent is 15–40 min, so it is progressing, not stuck.
- **First unticked box §5 prebuild gate** stays open — needs that windows job green. Next run
  reads the conclusion and, if green, ticks §5 box 1 then dispatches `release-linux-selfhosted.yml`
  + `release-windows.yml`.
- Nothing else to work: §3b items (385–390) all ticked; all remaining boxes are §5+ build/publish
  steps gated on this run. No [TRIAGE], nothing needs Jeremy.

## 09:36 PT 0.3.100 §5 gate still building (step 7 green, step 8 running) — noted, ended run

- **CI (A0):** no run for docs HEAD `5ef45c2f` (`total_count: 0`, docs-only — expected; paths-ignore intact).
- **Gate run `47862123136`** (release sha `09bb9d74`) `in_progress`, 16:37:14Z start (~59 min):
  `fmt + clippy` ✓, `secret-scan` ✓, `Build + unit tests (linux)` ✓ (finished 17:02:48Z).
  Windows job `146801905389` on `DESKTOP-DPJR60M-build`: steps 1–6 setup green, **step 7
  `Build + test gpn-node (release)` ✓**, **step 8 `Build + test gpn-agent (release)` in_progress**,
  post-checkout pending. This is exactly the prebuild content (node + agent release builds + tests).
  Runner 23 `DESKTOP-DPJR60M-build` online/busy=True. A Windows build is 40–75 min; 59 min in, not stale.
- **First unticked box §5 prebuild gate** stays open — needs that windows job green. Not waited on
  (dispatch-and-rule); next run reads the conclusion and, if green, ticks §5 box 1 then dispatches
  `release-linux-selfhosted.yml` + `release-windows.yml`.
- Box 1 `DESKTOP-USBUADL` still offline (runners API `offline`); venue remains box 3's runner, as recorded.
- Nothing else to work: §3b items (385–390) all ticked; all remaining boxes are §5+ build/publish steps
  that wait on this run. No [TRIAGE], nothing needs Jeremy.

## 09:16 PT 0.3.100 §5 gate still building — noted, ended run

- **CI (A0):** no run for docs HEAD `83d51972` (`total_count: 0`, docs-only — expected).
- **Gate run `47862123136`** (release sha `09bb9d74`) still `in_progress` (~38 min): `fmt + clippy` ✓,
  `secret-scan` ✓, `Build + unit tests (linux)` ✓; `Build + unit tests (windows, self-hosted)` on
  `DESKTOP-DPJR60M-build` building `Build + test gpn-node (release)` since 16:37Z. A Windows build is
  40–75 min, so not tiling. Not waited on — next run reads the conclusion and dispatches
  `release-windows.yml` if green.
- **First unticked box §5 prebuild gate** remains open — needs that windows job green.
- Nothing else to work: §3b items all ticked, remaining boxes are §5+ build/publish steps that wait on
  this run. No [TRIAGE], nothing needs Jeremy.

## 08:56 PT 0.3.100 §5 gate still building — noted, not waited on

- **CI (A0):** no run for docs HEAD `d59e3902` (`total_count: 0`, docs-only — expected).
- **First unticked box is §5 prebuild gate**, whose substitute is CI run `47862123136` on release sha
  `09bb9d74`. Polled once: `in_progress` — `fmt + clippy` ✓, `secret-scan` ✓, `Build + unit tests
  (windows, self-hosted)` building `gpn-node (release)` on `DESKTOP-DPJR60M-build`, `Build + unit tests
  (linux)` running its test list on `openclawassist`. Started 16:37Z, ~19 min in — a Windows build is
  40–75 min, so not tiling. Ended the run per dispatch-and-end; next run reads the conclusion and
  dispatches `release-windows.yml` if green.
- Superseded run `47856700223` is now `cancelled` (the 08:38 action took effect).
- Nothing else to work: §3b items all ticked, all remaining boxes are §5+ build/publish steps that wait
  on this run. No [TRIAGE], nothing needs Jeremy.

## 08:38 PT 0.3.100 §5 gate unblocked — cancelled a stale superseded CI run holding the runner

- **CI (A0):** no run for HEAD `3ccdf2b7` (`total_count: 0`, docs-only — expected).
- **§5 prebuild gate was blocked by contention, not a fault:** run `47862123136` (this release's code
  sha `09bb9d74`) sat `pending` ~31 min behind run `47856700223`, which was CI for the **superseded
  ancestor** `9c671437` (`git merge-base --is-ancestor 9c671437 HEAD` ⇒ true). The single-slot
  `DESKTOP-DPJR60M-build` runner was `busy=True` on the stale run.
- **Fixed it:** cancelled `47856700223` (`POST .../cancel` ⇒ HTTP 202; runner `busy=False`). Gate run
  `47862123136` started `in_progress`: `fmt + clippy` ✓, `secret-scan` ✓, `Build + unit tests (windows,
  self-hosted)` in_progress on `DESKTOP-DPJR60M-build`, `Build + unit tests (linux)` in_progress on
  `openclawassist`. Not waited on — next run polls the conclusion.
- **§5 box 1 still unticked** (needs the windows job green). No `release-windows.yml` dispatch yet.
- No [TRIAGE], nothing needs Jeremy.

## 08:2x PT 0.3.100 §3/§4 green; §5 prebuild venue is box 3, waiting on CI at this sha

- **CI (A0):** no run for the docs sha `b1950109` (`total_count: 0`, expected — short shas must not be
  used, the full sha is required). The code sha `09bb9d74` has run **`47862123136`**, `pending`
  (queued 16:05:46Z) behind run `47856700223`'s windows job at `9c671437` on box 3. Noted, not waited on.
- **§3 all four boxes ticked with evidence:** version bumped 0.3.100 (`gpn-agent/Cargo.toml`),
  `CHANGELOG.md` section present for 385–390, `scripts/bump-version.py --check` ⇒
  `lockstep: 16 manifest(s) and 15 lockfile entr(ies) agree` / `gpn version: 0.3.100`,
  `scripts/tests/test-seed-parity.py` ⇒ `seed parity: PASSED (7/7 files match)`.
- **§4 ticked:** the docs-only sha has no run (`total_count: 0`), the CI run at this release's code sha
  is recorded by id, and this run's checklist edits go in one docs commit.
- **§5 box 1 NOT ticked — the venue does not exist and the substitute's verdict is pending.** Box 1
  `DESKTOP-USBUADL` is off-network (runners API `offline`, tailnet `SOCKSv5 ... General SOCKS server
  failure`, `ping 23.241.109.255` 100 % loss), off since 2026-12-06; no power path from here. Windows
  builds live on box 3's runner now, and the same build+unit-test the prebuild script performs is
  already queued for this exact sha as CI run `47862123136`. Handle written into the box; the
  `release-windows.yml` dispatch waits on that conclusion.
- **No dispatch this run** — dispatching the release before the prebuild's substitute is green is the
  exact burn the 2026-12-04 gate exists to prevent.
- No [TRIAGE], nothing needs Jeremy.

## 08:05 PT 0.3.100 box 6 — row 390 done: the Windows update pre-stages the download while the node runs

- **Box ticked:** 0.3.100 §3b row 390 (`docs/releases/0.3.100.md`), evidence inline. All six 0.3.100 items (385-390) now ticked; the release moves to §3 bump / §4 push / §5 build next run.
- **What was wrong (measured):** the wrapper stopped the node BEFORE `--apply`, so the whole 264 MB download+extract happened with the box offline (box 3, 0.3.99: stop 03:03:29, install 03:07:01).
- **Fix (1) pre-stage:** new `gpn_update --prepare` downloads/verifies/unpacks into `versions/<new>` while the node runs and never touches `current`, the install dir or any process; `--apply` reuses the staged tree (verify-only, seconds). `install()`/`install_single()` gained a `stage_only` flag. The `update-and-restart.ps1` template runs `& $updater --prepare` before `Stop-NodeTree`; a failed prepare leaves the node running and retries next cycle.
- **Fix (2) stop budget:** measured that `schtasks /End` does not stop the detached supervisor tree at all — box 3 `/End` returned 0 and all seven gpn* processes were alive with identical PIDs past a 150 s budget — so the old 60 s wait was pure outage. Main-stop grace 60 → 15 s (the force-kill is the real stop).
- **Tests:** `cargo test --bin gpn_update` ⇒ 16 passed / 0 failed (new `prepare_is_a_recognised_action`, `prepare_refuses_an_unidentified_install`); `cargo fmt` clean; CI's exact clippy allow-list + `-D warnings` on `gpn-agent --bin gpn_update` ⇒ exit 0; `scripts/tests/test-update-shutdown.ps1` ⇒ RESULT PASS incl. new G2 pre-stage ordering checks; wrapper template parses and is pure ASCII.
- **Live acceptance deferred** to the 0.3.100 build's apply on a Windows box (§9/§10): pre-stage can only be exercised against a NEWER release, which does not exist until this version is published (same deferral as 385/386/388/389).
- **Box 3 left healthy** at 0.3.99 (`system_version` ⇒ 0.3.99, all 7 processes up) after the shutdown measurement; no second tree started.
- **Pushed** `09bb9d74`, one release-own commit. No [TRIAGE], nothing needs Jeremy.

## 08:1x PT [TRIAGE] 0.3.100 box 5 — row 389 done: the seal right is a producer lease, so a partition can no longer make a second chain

- **Box ticked:** 0.3.100 §3b row 389 (`docs/releases/0.3.100.md`), evidence inline.
- **Decision (implementation call, made not delegated):** rotation vs finality gadget vs lease. A finality gadget is a runtime+consensus redesign and does not belong in a patch release. Round-robin rotation was **implemented first and then rejected on mechanism**: with any ring member unreachable (box 1 offline is routine, 2026-12-05) the chain stops on that member's first slot and stays stopped until the fallback — every table of turns; a dead box would cost one fallback window per block.
- **What shipped:** `gpn-node/node/src/seal_slot.rs` (pure decision + 7 tests, incl. a live-digest vector) and `seal_right_here()` in `node/src/service.rs`, wired into **both** miner loops before any nonce is searched. The author of the **parent** block holds the lease; any other authority refuses that height until the parent is 900 s old, then anyone may seal. Both nodes read the same header, so no handshake is needed. `GPN_SEAL_LEASE=0` restores the old behaviour.
- **Tests:** `cargo test -p gpn-node --bin gpn-node -- seal_slot` => 7 passed / 0 failed; full bin suite **359 passed / 0 failed / 3 ignored**; `cargo fmt` clean (also re-formatted `catch_up.rs`, which was not fmt-clean on `main`); CI's exact clippy allow-list `-D warnings`, `gpn-node --all-targets --release` => EXIT 0.
- **Live acceptance** (10-minute partition between openclawassist and box 3 ⇒ no second chain, both agree at every height) owed at §9/§10 after the 0.3.100 build — same deferral as rows 385/386/388.
- **Found while doing it (new row 391, NEW):** the runtime's `GpnPowAuthor::find_author` slices `data[..32]` of a 33-byte digest whose first byte is the SCALE length (`0x80`), so the account it pays/counts is `0x80 || author[0..31]` — a phantom account. Measured on block 429539 (digest vs seal bytes); consequence to be settled on chain (row 391).
- **[TRIAGE]** `docs/NEEDS-TRIAGE.md` → `389-lease-economics`: the lease prevents forks but concentrates block rewards on the holder (the other boxes still serve AI jobs and verify). Recommend A (keep the lease for 0.3.100, plan the finality gadget as its own release).
- **CI (A0):** run 47849673557 for HEAD `20b45c10` was `pending` at 15:05Z — noted, not waited on. This push starts a fresh run for the new SHA (docs+code, so it does build).

## 06:5x PT 0.3.100 box 4 — row 388 done: deep-fork catch-up no longer deadlocks on its own retry cap

- **Box ticked:** 0.3.100 §3b row 388 (`docs/releases/0.3.100.md`), evidence inline.
- **What the measured failure was** (2026-12-07 00:00-00:30, both nodes 0.3.98): fork choice accepted the heavier branch (0 refusals in 40 min) but no blocks arrived: `canonical/anchor-match=unknown`, `we have already asked ... this exact block range 2 times on this connection — not asking again` (permanent per connection), `abandoned 851 more request(s) mid-flight`.
- **Code:** new `gpn-node/node/src/catch_up.rs` — Bitcoin-style block locator (O(log n), no depth limit, reaches genesis), ancestor search (`Found(0)` for fork-from-genesis, `DifferentGenesis` only on a contradicting block 0), `RetryBudget` (3 attempts, 2 s then 8 s), and a 60 s window for the identical-request cap. `PoliteDownloader`: dedupe is per-window (`SentRecord.window`), and `download_accepted_fork` retries each 128-block chunk instead of returning on the first abandon. `service.rs`: writes `<base>/catch-up.json` (ANCHOR state + locator over our own chain) when an accepted heavier tip is not held, clears it with exactly one `catch-up: adopted the heavier branch from <peer>` line; the downloader now logs the join point (`joins our chain at #N`) or `DifferentGenesis` from the headers it received.
- **Tests:** `cargo test -p gpn-node --bin gpn-node -- catch_up` => 10 passed; full bin suite 352 passed / 3 ignored; `cargo fmt --check` exit 0; CI's exact clippy allow-list + `-D warnings` on `gpn-node --all-targets --release` EXIT=0.
- **Live acceptance** (behind node reaches the peer's head within 30 min, `peers >= 1`, no `not asking again`) follows the 0.3.100 build at §9/§10, same deferral as rows 385/386.
- **CI (A0):** run 47841037979 for the previous HEAD `5281048d` was still pending (not blocking); this push starts a fresh CI run for the new SHA.

## 06:4x PT 0.3.100 box 3 — row 387 done: `--stop` without a lock refuses instead of sweeping the host

- **Box ticked:** 0.3.100 §3b row 387 (`docs/releases/0.3.100.md`), evidence inline. `run_stop` now gates the by-name sweep on `may_sweep_by_name(lock_exists, --force)`: no lock + no `--force` => `[stop] no <base>/supervisor.lock — nothing recorded to stop; pass --force to sweep every gpn* process by name`, exit 2, before enumerating anything. Lock present keeps row-346 behaviour (recorded pid only, "no name sweep"); `--force` is the only opt-in. Installer advice + `--help` updated.
- **Tests:** `cargo test --bin gpn_node -- row_387` => 1 passed; full bin suite 56 passed/1 ignored; firstrun 38 passed; fmt + CI-flag release clippy (`--all-targets -D warnings`) clean.
- **Live proof (both halves, openclawassist):** empty base => refusal + exit 2, nothing killed; temp `supervisor.lock` naming `sleep 300` => `stopped with its tree` … `done — the recorded tree is down (no name sweep)`, prod node pid 3609444 unchanged.
- **Incident during the work (owned):** the first live attempt ran the STALE `target/debug/gpn_node` (`cargo test` builds the harness, not the bin) and swept 10 production processes (faucet, scheduler, providers, fleet, node). All enabled user units restarted via `Restart=` within ~40 s; verified afterwards: RPC `0.3.99`, :8092 404 (alive), :8093 `/status` 200. Rule re-learned: `cargo build --bin gpn_node` before ever executing that binary.
- **CI:** no run exists for HEAD `84414b09` (docs/audit commit, paths-ignore) — A0 nothing to act on.

## 06:0x PT AUDIT — fixed 6 (disk), needs-attention 1 (box 1 offline 35.7 h) [TRIAGE: none new]


**Verdict: network healthy, disk cleaned +5 G, box 1 still down (already row 378b), one Windows build in flight on box 3.**

- **Disk before → after:** `df -h /` ⇒ 439G, 317G used, **101G free (76%)** → 311G used, **106G free (75%)**. Free was 23% (< the 25% clean-now line), so the safe §3b list ran.
- **Deleted (each measured first):** `/tmp` scratch dirs >3 d matching `gpn-*`/`*-target`/`verify*` (the accumulated row-352/update-CLI test trees, ~0.9 G across ~700 dirs) · `~/.cache/gpn-release-cut` 590 M (re-downloadable) · `~/tmp/rel082linux` 1.3 G (Nov-26 release-verification copy, re-downloadable) · `*/target/debug/incremental` 2.2 G + 412 M (no `cargo`/`rustc` running) · old `/tmp` verification tarballs `gpn-linux-097.tar.gz` 338 M, `gpn-windows-097.zip` 252 M, `gpn-win-0397.zip` 252 M, `gpn-verify-windows-latest` 335 M, `.bundle` files, `wintest`, `jn_c2708` (all >12 h, re-downloadable). **/tmp 3.9 G → 2.7 G.**
- **Deliberately left:** `~/.ci-cache` 73 G (owner rule; 53 267 files newer than 3 d ⇒ hot, prune buys nothing), `~/.cache/huggingface` 53 G + `~/ollama` 8.1 G (models), `~/.openclaw/workspace/shared`, `gpn-loop/*/target/debug` rlib tree 21 G + 21 G (kept so the every-20-min loop does not pay a cold rebuild; only `incremental/` removed).
- **Top five consumers (hidden space measured, §3c):** `~/.ci-cache` 73 G · `~/.cache/huggingface` 53 G · `~/gpn-loop/gpn-agent/target` 21 G (debug 7.8 G) · `~/gpn-loop/gpn-node/target` 21 G (debug 11 G) · `~/.openclaw` 17 G (`agents/main/sessions` 494 M, `cron/runs` 35 M) · `~/ollama` 8.1 G.
- **Running vs expected:** all enabled `gpn*` user units active; `gpn-node.service` disabled/dead is correct (gpn-fleet supervises node+providers); `gpn-canary-auto`/`gpn-runner-watch` are oneshot (dead between timer ticks). `systemctl --user list-unit-files | grep gpn` shows no enabled-but-dead unit.
- **Ports answered:** 9944 (405 on GET = RPC alive), 8092 `/v1/models` ⇒ 200 with 4 models, 8093 `/status` ⇒ 200 (`disk_free_pct 22`), 8099 ⇒ 200, 11434 ⇒ 200.
- **Chain:** `system_version` ⇒ `0.3.99`; `system_health` ⇒ `{peers:1, isSyncing:false}`; journal 06:02:58→06:04:48 imported #429249→#429254 (5 blocks/110 s); peer `12D3KooW9w2…` anchor-match true, 1/8 slots.
- **Journal (24 h, `grep -ciE 'panic|Reason:|restart loop|Incompatible pruning|taskkill|error'` = 4):** 2 × `💔 Error importing block … unknown parent` (12-06 12:22/12:24, orphan blocks), 1 × `revalidation_queue … Closed(..)` (12-06 15:25), 1 × `Unable to import mined block: … invalid seal` (12-07 04:14). All one-offs, no restart loop; fleet PID 3441709 stable since the 0.3.99 update.
- **Updater:** `~/.gpn/update/update-attempts.json` last entry `0.3.99`, outcome `confirmed`, attempts 1, release `f0114ddc…` = the sha in `gpncoin.ai/releases.json`.
- **Release record:** `0.3.99` in `docs/releases/INDEX.md` (1 row), `docs/releases/archive/0.3.99.md` present, 3 rows `COMPLETE 0.3.99` (382, 383, 384); site version 0.3.99 == running node 0.3.99. 0.3.100 rows 385–390 IN-PROGRESS with 385/386/387/390 worked. Consistent.
- **Cron release loop:** last run `status: ok` (277 s, `0.3.100 §3b item 386`), next run scheduled — no timeouts/errors.
- **Resources:** `free -h` ⇒ 24 Gi available; load 1.62; GPU `RTX 4060 1601/8188 MiB, 100% util` (provider work); no `cargo`/`rustc` running.
- **Box 1 (row 378b, unchanged):** `scripts/box1.sh` ⇒ `ssh rc=255` / SOCKSv5 general failure; GitHub runner 21 `DESKTOP-USBUADL offline` (2141 min). **Box 3's `DESKTOP-DPJR60M-build` is online and `busy=True` ⇒ a Windows build is in flight** — audit touched nothing while it runs. No new decision needed; Plan-B remains the owner's call in 378b.
- **Jobs:** last 30 `GET /jobs` ⇒ 23 Completed / 4 Failed / 3 Cancelled (87%, alarms at 07:45Z + 11:38Z). Sampled failure #6599 ⇒ `state: Failed, provider: null` (never leased by a provider) — an expiry/unmatched job, not a provider fault; AP journal's only error line is a 02:55 `[pricing] feed source: UNREADABLE` during the 0.3.99 restart, which kept last-good prices and recovered.

## 06:1x PT 0.3.100 box 2 — row 386 implemented: channel-settled jobs now appear in GET /jobs, canary proof accepts either lane

- **A0 CI:** HEAD `bfb8e9f2` docs-only ⇒ no run (paths-ignore intact). CI `47832903605` on the bundle sha `0f38d637` is `pending` — noted, not waited on.
- **Box worked: 0.3.100 §3b item 386.** A channel job never reaches `JobState`, so `GET /jobs` could not show off-chain work and `canary-report.py --auto` refused a release whose only traffic was channel-settled (0.3.98, job `1796621120300` ch 17). New `gpn-agent/src/channel_jobs.rs` records completed channel jobs (id/provider/channel_id/kind/state`Completed`/payment`channel`) to `~/.gpn/channel-jobs.json`; written from the one funnel `hub_ap::run_channel_job` so chat, `/v1/jobs`, image and audio all land. `GET /jobs` merges them (`payment: channel`; chain rows `payment: onchain`; id-ordered; chain-window ids never double-listed); `GET /job/{id}` falls back to the record. `canary-report.py` accepts either lane and writes `payment` (+ `channel_id`) into the proof.
- **Tests:** `cargo test --lib -- channel_jobs` ⇒ 2/2; `cargo test --bin gpn_scheduler -- row_386` ⇒ 1/1; `scripts/tests/test-canary-report.py` ⇒ 24/24 (new channel-lane accept + unfinished-channel refuse); `cargo fmt --check` clean; `cargo clippy --release --all-targets` with CI allow-list + `-D warnings` clean.
- **Pushed** `850e895d`. Live acceptance (a 0.3.100 channel job listed as `payment: channel` and a bridge from it) is observed at §7c/§8 after the §5 build.

## 05:5x PT 0.3.100 box 1 — row 385 implemented: operator `peers` reads the network connection table, not the sync counter

- **A0 CI:** `main` HEAD `f1845337` is docs-only (loop-log commit) ⇒ no CI run for it, `paths-ignore docs/**` intact. `CI 47829380387` on the 0.3.100 bundle sha `c8b79c0e` is still `pending` — noted, not waited on.
- **Box worked: 0.3.100 §3b item 385.** The sync engine's `system_health.peers` reads 0 while a peer is connected but between sync sessions, so the operator figure lied (measured 2026-12-06 on 0.3.98). Fixed on every surface we control: `nodestatus::live_peers()` reads `system_peers` (network connection table), `status_doc` emits `peers` (live) + `peers_live` + `peers_sync`; `gpn_node`'s local `status_doc`/`peer_count` use the same live-first rule; `incident-alarm.py` `collect()` reads `system_peers` for the `peers_below_min` alarm and keeps the sync count as `peers_sync`. `:8093/status` already read `system_peers` since #W78.
- **Tests:** `cargo test --lib -- nodestatus` ⇒ 7 passed / 0 failed (incl. regression test `live_peer_count_outranks_the_sync_counters_zero`: live 1 is never replaced by sync 0); `cargo build --bin gpn_node` clean; `cargo fmt --check` exit 0; `incident-alarm.py --self-test` ⇒ 3/3 PASS.
- **Committed/pushed** `0f38d637`, one release-own commit. Live acceptance (`:8093/status` & `gpn_status` ⇒ peers>=1, alarm silent) is observed at §9/§10 after the 0.3.100 build — not provable on a running node before §5.
- **Next run:** box 2 = item 386 (canary proof on either lane). No [TRIAGE], nothing needs Jeremy.

## 05:25 PT 0.3.99 CLOSED AND FILED — the fork healed on both nodes, §10 met by observation, row 383 COMPLETE; 0.3.100 opened (385–390)

- **A0 CI:** `main` HEAD `73938131` (0.3.99 §7c docs commit) ⇒ `total_count: 0` — no run, expected (`paths-ignore docs/**`). No failure to work.
- **The 4-run deadlock dissolved instead of being filed around.** The carried `[TRIAGE] 0.3.99-close` said §10 could never pass because convergence needed row 388. Re-measured rather than re-reasoned: the peer link came back at 04:07 PT and the fork healed. Both nodes (this host and box 3) on the published 0.3.99 (`ce7b6e486a34`, spec 55) now return **identical block hashes at the same height** — `chain_getBlockHash(428800)` ⇒ `0xac4e9699885dbbbd92fdb85bc90f638fd936c34c61ca53ea2b04679994f11fc9`, `chain_getBlockHash(429000)` ⇒ `0x867e9a49bc439826563baccb68f4d95108ff32c4379bee7f6592ce08e04bd315`; heads `#429066` / `#429068`.
- **Box 3 log shows the heal itself:** `04:07:40 Reorg on #428748,0x06c4...6c55 to #428748,0x58f2...141c, common ancestor #428747` and `04:08:04 Reorg on #428754,... to #428755,...`; then `canonical/anchor-match=true; using as sync source` every 30 s 04:59:41 → 05:17:41, and the supervisor's `divergence verdict: match ... at #428712`.
- **Peers held and nothing banned:** this host `Idle (1 peers)` 420 journal lines 04:43:28 → 05:18:23 (~35 min), box 3 `system_health` ⇒ `peers=1`; local journal last 35 min 0 matches for `gpn-isolated|gpn-forked|ban|Reason:`; box 3 `C:\gpn\node.log` 04:00→05:20 0 matches. (The last `gpn-isolated` on box 3 was 02:55, before its 03:07 install, with no peer.)
- **Ticked:** 0.3.99 §10 (3 boxes) with the hashes/timestamps inline; §10b timing boxes (`total: 6h00m`, slowest single step `55m34s` = the Windows build — lever: dispatch Windows as soon as the version is bumped so the queues overlap; the bigger cost was the 2h02m `blocked` wait, now filed as row 388); §0b filing (2 boxes).
- **Filed:** `git mv docs/releases/0.3.99.md docs/releases/archive/0.3.99.md`, INDEX row added (`382, 383, 384`), `timing/0.3.99.{json,md}` committed. Two commits: `ce289c2e` (§10/383), `afae091a` (filing/timing).
- **Row 383 → `COMPLETE 0.3.99 (2026-12-07)`** with the hashes, reorg lines and peer-hold evidence in the cell. Row 388 stays NEW — it is still a real defect (deep-fork catch-up), it simply did not gate this healing.
- **[TRIAGE] resolved:** `0.3.99-close` struck through in NEEDS-TRIAGE.md as dissolved by observation — no owner decision needed.
- **Self-check caught a premature file:** §1/§2's nine generic gates were still unticked when I moved the checklist to `archive/`. Ticked them properly afterwards (`6e3cbec7`) by re-deriving, not re-quoting: `cargo test --release -p gpn-node --bin gpn-node -- fork_choice` ⇒ 18 passed / 0 failed; full bin suite ⇒ 342 passed / 0 failed / 3 ignored; `cargo fmt --all -- --check` ⇒ exit 0; **CI's exact clippy invocation** (workspace `--all-targets` + the documented allow-list from `ci.yml:97` + `-D warnings`) ⇒ `EXIT=0`; call site `node/src/service.rs:2886 sync.set_sync_fork_request(`; `51c66914` in the 0.3.99 build (`ce7b6e48`). `grep -c '^- \[ \]' archive/0.3.99.md` now 0. Only the "test fails now" box cites a recorded measurement rather than a fresh one — re-deriving it means reverting the fix, and the note says so.
- **CI for 0.3.100 (`c8b79c0e`):** run `47829380387` (`CI`) `pending` — noted, not waited on (A0). The archive commit `6e3cbec7` is docs-only, no run, as expected.
- **0.3.100 OPENED (batch policy, six rows ≥ five):** 385 (operator `peers` figure), 386 (canary proof on either lane), 387 (`--stop` name sweep with no lock), 388 (deep-fork catch-up deadlock), 389 (independent sealing forks on every link blink), 390 (Windows updater leaves the box down). Rows marked IN-PROGRESS, `bump-version.py patch` ⇒ 16 manifests + 15 lockfiles agree at 0.3.100, CHANGELOG section written, `docs/releases/0.3.100.md` generated. Commit `c8b79c0e`, pushed once. Next run: box 1 of 0.3.100.

## 05:05 PT 0.3.99 — §7c box 4 (non-canary unattended update) worked on box 3; gate proven, restart half ticked blocked → row 390 corrected with the real mechanism

- **A0 CI:** `main` HEAD `e1d8dba` check-runs ⇒ `Workers Builds: gpn-coin completed success`, `total_count: 1`. No failure to work.
- **Box worked: 0.3.99 §7c box 4 — non-canary node updates unattended.** Read box 3 (`C:\gpn\update.log`) over SSH. **Gate half PROVEN:** `02:53:56 -> update available 0.3.99 but HELD here: … the published canary proof is for 0.3.98 not 0.3.99 — holding`; after `canary.json` went 0.3.99 (03:00:03 PT) the next cycle `03:02:28 -> update available: 0.3.99` → `03:03:29 GPN-Node stopped (forced)` → `03:07:01 apply: installed 0.3.99`. So it INSTALLS instead of staying HELD.
- **Restart half NOT proven → box ticked `blocked`:** `03:07:02 confirm: rpc port 9944 is already held by 0.3.99 (pid 4340) … CONFIRMED … after 0 s` — a fresh DAG rebuild is minutes not 1 s, so pid 4340 was started BY HAND in the 03:03→03:07 download window (the previous pass's observation). Wrapper `update-and-restart.ps1` does unconditionally run `schtasks /Run /TN GPN-Node` after apply, so the node would restart unattended — but this instance can't prove it. Re-tick green after row 390 lands + a clean unattended comeback is observed.
- **Row 390 CORRECTED (mechanism, not just symptom):** the wrapper is not missing a restart step; the real defects are (1) **it stops the node BEFORE the 264 MB download**, so the box is down through the whole download+install (~3.5 min, 03:03:29→03:07:01) — fix: pre-stage download into `versions/<new>` while running, then short stop→swap→start; (2) graceful stop exceeds 60 s (forced `taskkill /T /F`). Row stays NEW (next batch), scope narrowed.
- **Remaining in 0.3.99:** §10 (3 boxes, row 388 peers/heal), §10b timing, §0b filing. §7c now has no unticked box that is not ticked-blocked.
- **[TRIAGE] carries over (03:39 PT, unanswered): 0.3.99-close** — §10 needs `peers >= 1` + healed fork = row 388, not in the 0.3.99 artifacts. Recommend A: file 0.3.99 on 382 + 384-sealing, defer convergence to 388 in the next batch.

## 04:38 PT 0.3.99 — §7c live double-poll box ticked (site serves 0.3.99 twice, 11 s apart); [TRIAGE] 0.3.99-close still unanswered

- **A0 CI:** `main` HEAD `22d093d1` (docs-only loop-log commit) ⇒ `total_count: 0` — no run, expected (`paths-ignore docs/**`). No `failure` conclusion to work.
- **First unticked box worked: 0.3.99 §7c box 3 — live `https://gpncoin.ai/canary.json` must serve the new version twice, ten seconds apart.** Polled the live URL (not the repo file) twice with a `?cb=` cache-buster: `12:36:53Z` and `12:37:04Z` both ⇒ `{"version":"0.3.99","ok":true,"job_served":true,"job_id":6628,"confirmed_at":1796641203,"failed_at":0}`. Ticked with the timestamps and body inline.
- **Remaining in 0.3.99:** §7c box 4 (non-canary unattended update — box 3's 0.3.99 install did not restart, row 390), §1/§2 generic gates (evidence in archive/0.3.98.md), §10 (row 388), §10b timing, §0b filing.
- **[TRIAGE] carries over (raised 03:39 PT, still unanswered): 0.3.99-close** — §10 needs `peers >= 1` + healed fork = row 388, which is not in the 0.3.99 artifacts. Recommend A: file 0.3.99 on 382 + 384-sealing, defer convergence to 388 in the next batch (385/386/387/388/389 = five NEW).

## 04:16 PT 0.3.99 — §7c canary-publish box ticked (commit 026b1fe0); live double-poll + non-canary restart still open

- **A0 CI:** `main` HEAD `b83d7c83` (docs-only loop-log commit) ⇒ `total_count: 0` — no run, expected (`paths-ignore docs/**`). No `failure` conclusion to work.
- **First unticked box worked: 0.3.99 §7c box 2 — `scripts/canary-publish.sh --report <file>` commits `website/canary.json` and pushes.** The systemd timer (`canary-auto.sh`, row 290) published it at 03:00:03 PT: commit `026b1fe0` "canary: 0.3.99 proven on a node (running + a job served)" (author gpn-canary, only `website/canary.json`, 3+/3-), confirmed on `origin/main` via `git branch -r --contains 026b1fe0`. Commit message is exactly the script's format; `scripts/canary-publish.sh --dry-run` still exits 0 with `canary proof for 0.3.98 is green` (this host's local report is the older 0.3.98 one — publishing it would regress the file, so the dry-run verdict is the check). Repo file == live `https://gpncoin.ai/canary.json` ⇒ `{version: 0.3.99, ok: true, job_served: true, job_id: 6628}`.
- **Remaining in 0.3.99:** §7c box 3 (live URL twice 10 s apart), §7c box 4 (non-canary unattended update — box 3's 0.3.99 install did not restart, row 390), §1/§2 generic gates (evidence in archive/0.3.98.md), §10 (row 388), §10b timing, filing.
- **[TRIAGE] carries over (raised 03:39 PT, still unanswered): 0.3.99-close** — §10 needs `peers >= 1` + healed fork = row 388, which is not in the 0.3.99 artifacts. Recommend A: file 0.3.99 on 382 + 384-sealing, defer convergence to 388 in the next batch.

## 04:05 PT 0.3.99 — §5 second-miner sign-off box closed on box 3; [TRIAGE] 0.3.99-close still unanswered (row 388 deadlock)

- **A0 CI:** `main` HEAD `1c30acf1` (docs-only §0e/log commit) ⇒ `total_count: 0` — no run, expected (`paths-ignore docs/**`). No `failure` conclusion to work.
- **First unticked box worked: 0.3.99 §5 "the second miner actually starts on a Windows box before sign-off" (row 321).** Box 3 (RTX 4060 8 GB, published `gpn_node 0.3.99`, spec 55, `ce7b6e48`): `POST :8099/api/secondary {"enabled":true,"cards":[{"device":0,"coin":"alephium","address":"1B4nx1QZ…AMPP","pool":"eu.alph.k1pool.com:1220","intensity_percent":30}]}` ⇒ `ok:true`; `C:\Users\iqneg\.gpn\secondary-status.json` ⇒ `state:"mining"`, pid 6092, detail `11:57:30Z starting alephium via …lolMiner.exe (algo ALEPH, pool eu.alph.k1pool.com:1220, device 0, intensity 30%)`; `C:\gpn\node.log` same minute: `[secondary] secondary: device 0 alephium, intensity 30%, paused=false` + `gpu: … 10644 lolMiner.exe …`. Pass condition is `mining` — not `miner-launch-failed`. Off switch re-exercised (`enabled:false` ⇒ `cards: []`, `(Get-Process lolMiner).Count` ⇒ 0); box left clean, node still 0.3.99. Ticked with the values inline; committed + pushed `f95cd8ff` (docs-only, no CI run).
- **§5 is now 10/10.**
- **[TRIAGE] carries over (raised 03:39 PT, still unanswered):** 0.3.99 is published+deployed but §10's behaviour gate needs `peers >= 1` + a healed fork, which is row 388 — not in the 0.3.99 artifacts. Recommend **A**: file 0.3.99 on 382 + 384-sealing, defer live convergence to 388 in the next batch (385/386/387/388/389 = five NEW). B deadlocks: nothing new is bundled while a release is in flight.
- **Remaining in 0.3.99:** §1/§2 generic gates (their evidence is archive/0.3.98.md §1 for the same three rows), §7c boxes 2–4 (canary publish sha / live double-poll / non-canary update — box 3's `update.log` did install 0.3.99 but did not restart, row 390), §10 (blocked on 388), §10b timing, filing.

## 03:39 PT 0.3.99 — §0e stranger-lifecycle gate closed (venue n/a, re-measured); [TRIAGE] 0.3.99 cannot pass §10 until row 388 ships, and the loop cannot start row 388 while 0.3.99 is in flight

- **A0 CI:** `main` HEAD `d7d231d2` (docs-only loop-log commit) ⇒ `total_count: 0`, no run — expected (`paths-ignore docs/**`). No `failure` conclusion.
- **First unticked box worked: 0.3.99 §0e (stranger must be able to join).** No runnable clean Windows venue, re-measured this run (not assumed): box 3 `box3.sh` ⇒ `Test-Path C:\gpn` = `True`, 1 live `gpn-node`, `gpn_node 0.3.99 (ce7b6e48…)` — production, not a clean guest; box 1 `tailscale status` ⇒ `desktop-usbuadl 100.105.22.111 … offline` (ssh rc=255); box 4 `box4.sh` ⇒ `unreachable over the tailnet (ssh rc=255)`; box 2 is owner-run handover only. Box 2 of §0e: `python3 scripts/tests/test-lifecycle-fail-actions.py` ⇒ `PASS: 17 Fail call site(s) all name a cause and an action`. Section marked DONE 2026-12-07 (3/3 — venue n/a, reason recorded), same disposition as archive/0.3.97.md and archive/0.3.98.md. Gate itself stays open on row 256.
- **[TRIAGE] 0.3.99 is published+deployed but its own §10 closes a deadlock.** §10 needs `peers >= 1` and the fork healed — now blocked behind row 388 (deep-fork catch-up deadlocks), which is a NEW row NOT in the 0.3.99 artifacts (`ce7b6e48`). So 0.3.99 can never satisfy §10; and the loop cannot open the next version while 0.3.99 is in flight. Live state measured this run: `system_health` ⇒ `peers: 0`, `system_version` ⇒ `0.3.99`. Written to NEEDS-TRIAGE.md with options A (file 0.3.99 on what it provably fixes 382/384-sealing, defer peer-convergence to 388 in the next batch — which is right there: rows 385/386/387/388/389 = five NEW) vs B (keep 0.3.99 open, which is the current deadlock). Recommendation A. No message to Jeremy made directly.
- **Remaining in 0.3.99:** §1/§2 generic gates (done work, need ticking), §5 second-miner box (row 321, needs a Windows box), §7c boxes 2–4 (canary publish/live-poll/non-canary update — partially claimed in the 03:20 entry but boxes unticked), §10 (blocked on 388), §10b timing, filing.

## 03:2x PT 0.3.99 — §7c canary box ticked on re-verified RUNNING-process evidence

- **A0 CI:** `main` HEAD was `6b73115c` (docs-only §7b commit) ⇒ `total_count: 0`, no run — expected (`paths-ignore docs/**`). No `failure` conclusion.
- **First unticked box worked: 0.3.99 §7c "Generate the proof from the RUNNING process"** — re-verified rather than trusted: `system_version` on `:9944` ⇒ `0.3.99`; `GET :8092/jobs` ⇒ job `6628` `state: Completed` for `5ENqSp5Q…`; live `https://gpncoin.ai/canary.json` ⇒ `{version: 0.3.99, ok: true, job_served: true, job_id: 6628, confirmed_at: 1796641203}` (2026-12-07 03:00:03 PT, after the update, on-chain lane). Ticked with the values inline; committed + pushed `f95bb454` (docs-only, no CI run).
- **Remaining in 0.3.99:** §7c boxes 2–4 (publish/live-poll/non-canary-update), §10 live proof (blocked behind rows 388/389 — peers 0), §0e/§1/§2 generic boxes, §10b timing, and filing.
- No [TRIAGE]; no owner decision needed.

## 03:20 PT 0.3.99 — canary bridged (this release is no longer fleet-gated), both nodes now on 0.3.99, box 383 measured: fork does NOT heal (row 388)

- **A0 CI:** `main` HEAD `46e4edfb` (docs/loop-log only) ⇒ `total_count: 0`, no run — expected (`paths-ignore`). No `failure` conclusion.
- **Canary proof for 0.3.99 PUBLISHED (this was the blocker):** this host self-updated to 0.3.99 (`gpn-update.service` `confirmed 0.3.99 is running`, 22 s) and served an on-chain chat job (`POST :8092/v1/chat/completions` `mode:onchain` ⇒ job `6628`, `payment: onchain`, 200 in ~1 s). `scripts/canary-auto.sh --version 0.3.99` ⇒ `job #6628 is Completed for 5ENqSp5Q…`, committed `026b1fe0`, live `https://gpncoin.ai/canary.json` serves `0.3.99` twice 10 s apart. Row 386's channel-lane gap avoided by forcing the on-chain lane.
- **§7b/§8/§9 ticked (10 boxes):** stale site stamps found and fixed (`website/download.html` + `docs/downloads.md` + `docs/run-a-node.md` 0.3.98→0.3.99; `check-site-version.sh` now OK); `release-cut.sh --verify-published --version 0.3.99` ⇒ `PASS` (linux 353,935,353 B `f0114ddc…`, windows 264,243,537 B `7563fe2a…`); both GitHub repos carry both assets; this host updated itself; box 3 updated to 0.3.99 (binary + RPC).
- **Box 383 ticked `blocked` — the acceptance is NOT met on 0.3.99, and the cause is row 388.** Both nodes on 0.3.99: local `#428514 0x04780f7d…` vs box 3 `#428505 0xfe560a2b…`; different hashes at the same heights; both `peers: 0`; box 3 logs `Reserved peer 12D3KooWAFtUN… disconnected` continuously and sits idle while local advances. 383's own depth-refusal defect is gone in code (`51c66914`, `fork_choice` 18 passed); the fork cannot converge while the catch-up path (row 388) deadlocks and the reserved link thrashes. Row 383 stays IN-PROGRESS.
- **Row 382 and 384 marked COMPLETE 0.3.99** (382's hardware proof on the 0.3.98 artifact + 0.3.99 published/running; 384's sealing half live, reporting half explicitly row 385).
- **New defect filed, row 390:** box 3's scheduled apply stopped the node (forced taskkill after 60 s) and then logged `up to date - nothing to do (node NOT restarted)` — the box stayed DOWN until `schtasks /Run /TN GPN-Node`. §9's last box ticked with that half called out.
- **Remaining in 0.3.99:** §10 live proof (peers must hold >5 min; currently 0) — cannot be ticked while the link thrashes (rows 388/389), plus §0e/§1/§2 generic boxes and §10b timing. Not filed yet.
- No [TRIAGE]; no owner decision needed.

## 02:50 PT 0.3.99 — RELEASED: windows build green, artifact verified, release-cut published 0.3.99 (site surfaces still 0.3.98)

- **A0 CI:** `main` HEAD `eac05592` (loop-log only) ⇒ `total_count: 0`, no run — expected (`paths-ignore`). No `failure` conclusion anywhere.
- **Windows build `47776340590` finished `success` 10:27:01Z** (24 steps; build node → package zip → `22` sign keyless → `23` provenance gate → `24` publish all `success`; steps 14–18 deploy skipped). Published asset `gpn-windows.zip` 264,243,537 B sha256 `7563fe2a40d7ae657ad4f2ffbfd34b718a07b099488cee4debd03096bd2a6405` == API digest; bundle `d698f32a…`.
- **§5 ticked (4 boxes) with evidence:** repo visibility `private` ⇒ cosign path; step order sign→gate→publish read from the jobs API; `cosign verify-blob --bundle … --certificate-identity-regexp '…/release-windows.yml@.*'` on the hand-downloaded asset ⇒ **`Verified OK`**.
- **§6 ticked:** `gpn-node.exe` from the published zip — literals `reorg=` 1, `work ours=` 1, `gpn-forked` 1, `0.3.99` ×5; the same exe copied to box 3 (`C:\gpn-test\bench099`, sha256 `BF7A1FDC…E717`) answers **`gpn-node.exe 0.3.99`** on real Windows; box 3's live install untouched at 0.3.98.
- **§7 ticked (4 boxes):** `scripts/release-cut.sh --timeout 300 --version 0.3.99` exit 0 — version stamp + content scan inside both bundles, mirrored to `crewlyllc/gpn_coin`, signed (`key 78015fab541c9a62…`), commit `17efb625` pushed (`eac05592..17efb625`), `live manifest is 0.3.99`, anonymous GET 206 + sha256 match on both assets, stranger check passed. `network.json latest_version 0.3.99`; `releases.json` polled twice 12 s apart ⇒ `0.3.99` / `published_at 2026-12-07T10:46:51Z`.
- **NOT done, and not faked:** §7b surfaces still name **0.3.98** (`website/download.html:61` literal, `docs/downloads.md:3` verification line, `/docs/run-a-node`), §7c canary, §8 stranger verification, §9/§10, then rows 382/383/384 live acceptance. `scripts/check-site-version.sh` is the gate for §7b.
- **Batch rule:** rows 385–389 stay `NEW`; nothing bundled while 0.3.99 was in flight.
- No [TRIAGE], nothing needs Jeremy.

## 02:12 PT 0.3.99 — Windows build advancing (step 11/24, 17 min); nothing tickable before the zip; run ended per the dispatch rule

- **A0 CI:** `main` HEAD `af86ac90` (0.3.99 checklist + loop-log commit) is docs-only ⇒ `total_count: 0`, no run, correct (`paths-ignore` intact). No `failure` conclusion anywhere ⇒ nothing to fix.
- **Windows release build `47776340590` (sha `ce7b6e48`) is `in_progress`, advancing:** steps 1–10 green (setup → checkout → pwsh 7 → encoding guard → deps → rust → build agent → polkadot-sdk checkout completed 09:57:45Z), step 11 `build node` started 09:58:25Z (17 min in at 10:15Z), steps 12–24 pending. Inside the normal 40–75 min window ⇒ young and advancing, not stale, not cancelled.
- **Linux half already banked:** `47776334592` completed `success` 08:16:47Z; `gpn-linux.tar.gz` sha256 `f0114ddc…` matches the API digest, binary answers `gpn-node 0.3.99`, change literals present (§5 box ticked 09:5xZ).
- **Nothing ticked this run, and none faked.** Every remaining unticked box is downstream of the Windows zip: §5 windows build, §6 scan/`--version`, §5 attestation boxes, §7 `release-cut.sh`, §7b/7c, §9/§10, then rows 382/383/384 live acceptance (§3b box 383 is explicitly "cannot be worked before §5"). Enabling the second miner on box 3 (row 321 §5 box) is a mutating SSH step and box 3's single-slot runner is mid-build — deferred per the §5 ordering rule.
- **Batch rule respected:** rows 385–389 are `NEW`; nothing new is bundled while 0.3.99 is in flight.
- **Next run:** read `47776340590` once. Success ⇒ download the zip (API octet-stream), sha256 vs the API digest, unzip, take §6 scan (`reorg=`, `work ours=`, `gpn-forked`) + `--version` + `cosign verify-blob` (private-repo path), tick §6 and §7 box 1, then dispatch `release-cut.sh --timeout 300 --version 0.3.99` and end the run.
- No [TRIAGE], nothing needs Jeremy.

## 01:53 PT 0.3.99 — CI gate came back GREEN; §5 prebuild + one-dispatch boxes ticked; Windows build finally running (8 min in), nothing to wait on

- **A0 CI:** `main` HEAD `d2dc3634` is docs-only ⇒ `total_count: 0`, no run, correct (`paths-ignore` intact). No `failure` conclusion anywhere ⇒ nothing to fix.
- **The gate `CI 47770794162` (sha `3b1c2ecb`) finished `success` at 09:42:47Z** — `fmt + clippy` 08:00:26Z, `Build + unit tests (windows, self-hosted)` 09:42:46Z on `DESKTOP-DPJR60M-build`, `Build + unit tests (linux)` 08:51:41Z. That is the verdict §5's prebuild box was waiting on (box 1 unreachable over the tailnet; the CI job is the same tree, same runner, and serialises ahead of the release build). Ticked with the evidence.
- **Serialisation held, and it is observable:** the windows release job (`47776340590`) opened its first step at 09:43:54Z — 68 s after the CI windows job closed at 09:42:46Z on the same runner. It is now at step 9/24 `build agent` (started 09:44:11Z, 8 min elapsed, inside the normal 40–75 min window) ⇒ young and advancing, not stale, so not cancelled.
- **§5 "Exactly one dispatch per version" ticked:** for tag `build/ce7b6e486a34` there are exactly two release runs, one per platform (linux `47776334592`, windows `47776340590`), no cancellation, no re-dispatch; the cancelled `CI` runs in the list are push-superseded `main` CI on other shas.
- **Nothing else was workable:** §6's scan/`--version` for windows needs the zip; `release-cut.sh` needs the zip + attestation; row 383's acceptance needs published 0.3.99. Enabling the second miner on box 3 (row 321 box) is a **mutating** SSH step and box 3's single-slot runner is running the release build — deferred, per the §5 ordering rule.
- **Next run:** read `47776340590` + `47776334592` once. Successful windows run ⇒ download the zip, sha256 vs API digest, unzip, re-take §6 scan (`reorg=`, `work ours=`, `gpn-forked`) + `--version` + `cosign verify-blob` (private repo path), tick §6/§7 box 1, then dispatch `release-cut.sh --timeout 300 --version 0.3.99` and end the run.
- No [TRIAGE], nothing needs Jeremy.

## 01:32 PT 0.3.99 — CI gate still compiling (verified live, not assumed); no box workable before the Windows artifact

- **A0 CI:** main HEAD `64b6f20b` (docs/checklist commit) ⇒ `total_count: 0` Actions runs — expected, `paths-ignore` working. No `failure` conclusion anywhere ⇒ nothing to fix.
- **The gate run `47770794162` is NOT stale, so it was not cancelled — proven, not assumed.** It has been `in_progress` since 07:18:43Z (2h14m), which trips the >90 min cancel rule on the clock alone. The runner's own process table is the contrary evidence: over SSH on box 3 (the single-slot Windows runner, `DESKTOP-DPJR60M-build`, `busy=true`), `cargo` pid 16264 running since 01:14:07 PT and two `rustc` children (4704, 12396) spawned at 01:33:21/01:33:26 PT — i.e. the `Build + test gpn-agent (release)` step is issuing new compiler work as this run reads it. Cancelling would have thrown away ~93 min of a live build and the release's substitute prebuild gate. History over config: left running, noted only.
- **Windows release build `47776340590` still `queued`** (since 07:59Z, 93 min) behind that CI job on the same slot. Nothing to do but wait for the slot; not re-dispatched (one-dispatch rule).
- **No box ticked this run, and none faked.** Every remaining unticked box is downstream of the Windows artifact: §5 prebuild (needs the CI verdict), §6 zip scan, §7 `release-cut.sh`, §7b surfaces, §7c canary, §9/§10, then rows 382/383/384 live acceptance. §3b box 383 is explicitly "cannot be worked before §5". Booting a fork rig on box 3 now would contend with the release build on the same machine, so it was not started.
- **Host health:** `df /` ⇒ 98 G avail (77 %, 22.4 % free) — above the 25 % line's margin of error but worth watching; nothing deleted while a build runs.
- **Still needed for 0.3.99:** CI `47770794162` verdict → §5 prebuild tick → Windows artifact → §6 scan → §7 cut → §7b → §7c → §9/§10 → rows 382/383/384 live acceptance (same block hash at same height, `peers>=1` 10 min).
- No [TRIAGE] this run.

## 01:12 PT 0.3.99 — Windows build still behind the same-slot CI gate; §5 boxes "same SHA" and "per-item evidence over SSH" ticked on API evidence

- **A0 CI:** main HEAD `ee1e1508` ⇒ check-runs `Workers Builds: gpn-coin completed success` (docs-only commit, no Actions run). No `failure` conclusion anywhere ⇒ nothing to fix.
- **Windows release build `47776340590` is still `queued`** (since 07:59Z, 73 min). Not a stall: box 3's single-slot runner is busy with CI `47770794162` (`3b1c2ecb`, `in_progress` since 07:18Z) whose Windows job started 07:59Z and is at **step 8/16 `Build + test gpn-agent (release)`** — step 7 (`gpn-node`) `completed success`. That CI run is also the substitute gate for §5's prebuild box (box 1 unreachable over the tailnet, recorded in that box's notes), so it is load-bearing, not contention to cancel.
- **§5 "Same SHA on both runs" ticked:** API reports `head_branch=build/ce7b6e486a34`, `head_sha=ce7b6e486a343274534656a6c6a300208d031b3b` for both `47776334592` (release-linux-selfhosted) and `47776340590` (release-windows); `git ls-remote --tags` confirms the tag points at the same sha.
- **§5 "per-item Windows evidence over SSH" ticked:** the only two dispatches in this tree's run list are the two cut-time release builds; the batch's one Windows item proof (382) came from remote PowerShell on box 3 and is pasted in §3b.
- **Still needed for 0.3.99:** Windows artifact → §6 zip scan → §7 `release-cut.sh` → §7b surfaces → §7c canary → §9/§10, then rows 382/383/384 live acceptance (same block hash at same height, `peers>=1` 10 min).
- No [TRIAGE] this run.

## 00:52 PT 0.3.99 — §3 and §4 closed on evidence; §3b box 384 ticked (sealing half proven, reporting half is row 385); Windows build still queued

- **A0 CI:** main HEAD `ba335ae0` ⇒ `total_count: 0` (docs-only: `GPN-LIST.md` + `docs/design-deep-reorg-sync.md`). No `failure` conclusion exists for any sha this release touches, so nothing to fix. The code gate `47770794162` (`3b1c2ecb`) is `in_progress` at 94 min, and its Windows job is genuinely working — step 7 `Build + test gpn-node (release)` success 08:00Z, step 8 `gpn-agent` started 08:46Z. That is a single-slot runner doing its job, not a stall: nothing cancelled.
- **§3 Bump and record DONE (4/4):** `bump-version.py --check` ⇒ `lockstep: 16 manifest(s) and 15 lockfile entr(ies) agree` (box text's "15" is stale — the check now covers 16); `test-seed-parity.py` ⇒ `PASSED (7/7 files match)` incl. the live `gpncoin.ai/seeds.json`; CHANGELOG `[0.3.99]` 34 lines, `grep -c _TODO_` ⇒ 0.
- **§4 Push DONE (4/4):** `ce7b6e48` is 4 `*.md` files and produced **no** CI run — `paths-ignore` verified working, not assumed.
- **§3b box 384 ticked — and a previous run's audit corrected.** The audit's 00:15 PT entry called 16 `block sealing is PAUSED` lines "the same sync_num_connected bug". Folding every PAUSED against the last `conn: connected peers =` sample: **14 with live counter 0, 2 with 1 — and both "=1" lines are pid `3052014`, the pre-update 0.3.97**. On 0.3.98 (pid `3238376` from 21:24:05, `3307310` from 23:06:23) all 14 pauses follow a live table of 0 (22:01:26→22:01:44, 23:40:41→23:40:55) — real 2-minute link drops where pausing is correct. So the sealing half is proven and the old binary still shows the bug signature, which is what makes it discriminating. `cargo test … -- isolation_verdict` ⇒ `4 passed; 0 failed`.
- **Reporting half is out of this release:** `system_health` still answers `{"peers":0}` on a connected node (measured `:9944` this run) — that is row **385**, un-bundled in `0dc284c5` because no code exists. Box 384's `peers >= 1` clause is tracked there; row 384 stays IN-PROGRESS until 0.3.99's binary is deployed and the correlation is re-read.
- **Still needed for 0.3.99:** Windows build `47776340590` (queued behind CI `47770794162` on box 3's single-slot runner) → §6 zip scan → §7 `release-cut.sh` → §7b → §7c canary → §9/§10. Then rows 382/383/384 live acceptance (same block hash at the same height, `peers>=1` 10 min).
- No [TRIAGE] this run.

## 00:30 PT 0.3.99 — rows 385/386 were bundled without code; un-bundled, CHANGELOG corrected, linux artifact verified

- **A0 CI:** main HEAD `e21d5812` is a docs/audit commit ⇒ `total_count: 0` runs, expected. The only in-flight run is `47770794162` (CI for `3b1c2ecb`, `in_progress` since 07:18Z, 58 min) — noted, not waited on.
- **§5 linux box ticked on evidence I produced:** run `47776334592` `completed success` 08:16:47Z; re-downloaded `gpn-linux.tar.gz` (353,935,353 B, `sha256 f0114ddc…f3c3`) == the API digest, cosign bundle present; extracted `gpn-node --version` ⇒ `0.3.99 (spec 55, ce7b6e486a34…)`; change literals present (`reorg=`, `gpn-forked`, `work ours=`).
- **Found: rows 385 and 386 have no code, and the CHANGELOG said they shipped.** `grep -rn peers_sync --include=*.rs .` ⇒ 0 matches; `peers_below_min` exists only in `scripts/incident-alarm.py` + docs; `gpn-agent/src/nodestatus.rs:317` still reports `system_health`'s own counter as `peers`; `scripts/canary-report.py` has no channel lane (only `channel_url` loopback discovery, :169); `strings` on both 0.3.99 binaries ⇒ 0 × `peers_sync`. The 0.3.99 artifacts (`ce7b6e48`) physically cannot carry them.
- **Fixed the record, not the symptom:** 385/386 → `NEW` with the verification pasted into the row; §3b boxes ticked `n/a — moved out of 0.3.99` with the reason so the release is not held hostage; CHANGELOG's two false "Changed" bullets replaced by an explicit "Deferred (were listed here, then found unimplemented)" section. Per the batch rule the mid-build arriving fix goes to the NEXT version, not a re-dispatch.
- **Root cause of the mis-sequence:** the generator inserts §3b *before* §3/§4/§5, so the last run read "box 1 done" and dispatched `ce7b6e48` while two bundled items were still unimplemented. Worth fixing in `make-release-checklist.py`: §3b rows must not be workable until §1/§2 are ticked. Not edited this run (0.3.99 open).
- **Still needed for 0.3.99:** Windows build `47776340590` (queued behind CI) → §6 scan on the zip → §7 `release-cut.sh` → §7b surfaces → §9/§10, then rows 382/383/384 need their live acceptance (same block hash at the same height, `peers>=1` 10 min) before any COMPLETE.

## 00:15 PT AUDIT — needs-attention (disk freed 9.2 G; cadence gate flapping on the known peer-count bug)

- **Disk first.** `df -h /` before: 439 G total, **326 G used / 91 G avail (79 %, 20.7 % free — under the 25 % line)**, so I cleaned before anything else. After: **318 G used / 99 G avail (77 %, 22.5 % free)**. Freed **9.2 G** by deleting the 0.3.97 re-downloadable verification copies in `/tmp` (all `lsof +D` empty, all ≥12 h old): `gpn097-linux` 1.4 G, `verify097` 997 M, `rec0397` 996 M, `lin0397` 996 M, `gpn0397-linux-8921159` 996 M, `chkmark` 996 M, `win0397` 781 M, `win0397b` 781 M, `gpn-linux-0397.tar.gz` 338 M, `gpn-linux-8921159.tar.gz` 338 M, `gpn-linux-rec0397.tar.gz` 338 M, `gpn-windows.zip` 252 M. Deliberately kept: `gpn098`/`gpn-verify-windows-latest`/`gpn-linux-097.tar.gz` (3–15 h old, under the 12 h rule), `~/.cache/huggingface/hub` 53 G, `~/ollama/models` 2.6 G, `~/.ci-cache` 80 G, `~/.gpn` 24 G, `~/gpn-loop` 38 G — the first four are owner-protected, the last two are in-use chain data and an in-flight build.
- **A release build IS running:** `pgrep -a -x cargo` ⇒ pid 3344809 `cargo build --release --manifest-path gpn-agent/Cargo.toml --bins` into `~/.ci-cache/gpn-agent-target` (0.3.99 bundle, `docs/releases/0.3.99.md` open, box 3 runner `busy`). So I did **not** touch any `target/` or `~/.ci-cache` this run — `gpn-node/target` 20 G and `gpn-agent/target` 17 G stay until the build is idle.
- **Units:** `systemctl --user list-units 'gpn*' --all` ⇒ 35 loaded. Every `enabled` service is `active`: fleet, accesspoint, provider, provider-heartbeat, diffusion, finetune, explorer, faucet, oracle, fleet-directive. `gpn-node.service` is `disabled/dead` by design (the fleet supervisor runs its own node). One `failed`: `gpn-cadence-gate.service`, and it is a **one-shot verification that exited 1 on a real violation**, not a dead service.
- **Ports:** 9944, 8092, 8093, 8099, 11434 all LISTEN. `:8092/v1/models` returns the model list; `:8099/` and `:8093/status` and `:11434/api/tags` all 200.
- **Chain:** `system_version` ⇒ `0.3.98`; `chain_getHeader` advanced `#427797` → `#427803` across the run; `system_health` ⇒ `peers 0, isSyncing false` while the node log shows `conn: connected peers = 1 (sync 1)` and `Imported #427797`. That 0-vs-1 is **row 385** (the RPC counter is the sync engine's), already bundled into 0.3.99 — named, not fixed here.
- **Logs:** `journalctl --user -u gpn-fleet -n 300` ⇒ 300 lines, **0** panic / `Reason:` ban / `Incompatible pruning` / update-failure / `taskkill` lines. `journalctl --user --since '21:00' | grep -ciE 'panic|Out of memory|No space left'` ⇒ **0**. The only `fatal kind=corrupt-key` lines are the wallet fault-injection tests under `/tmp/gpn-diag-*`/`/tmp/tmp.*`, not production.
- **Cadence gate (the one failed unit):** `journalctl --user -u gpn-cadence-gate -n 40` ⇒ timer ran 22:31 OK, **23:00 FAIL**, 23:31 OK, **00:01 FAIL**: `FAIL #427715 -> #427716 205.31 s (13.77x mean)`, explained `host restart: sealing PAUSED 23:40:55..23:42:55`. Cause in the fleet log: **16 `⚠️ No peers — block sealing is PAUSED` lines since 21:00** (`Marker: <base-path>/gpn-isolated`) — the same `sync_num_connected()==0`-while-a-peer-is-live bug as rows 384/385. Sealing pauses 2 min, the gap trips the gate. Fix already rides 0.3.99; nothing safe to change on 0.3.98.
- **Updater:** `~/.gpn/update/update-attempts.json` last entry `0.3.98 … outcome: confirmed, attempts: 1`; `gpn-update` journal 21:24 `confirmed 0.3.98 is running`. No failed attempts.
- **Release loop:** `openclaw cron runs --id feff1358…` last two runs `status: ok` (334 s and 556 s). 0.3.99 in flight, so no doc edits made.
- **Release record:** `releases.json` 0.3.98 == `docs/releases/INDEX.md` newest row 0.3.98 == `archive/0.3.98.md` present (73 KB) == running node 0.3.98. **But `grep -c 'COMPLETE 0.3.98' GPN-LIST.md` ⇒ 0** — 0.3.98 shipped and its only bundled rows (382/383/384) are `IN-PROGRESS` re-bundled into 0.3.99 because their live acceptance missed. That is the release loop's intentional re-bundle (23:3x note), but it means a published version has no COMPLETE row in the list — named for the record, not edited while 0.3.99 builds.
- **Box 1:** `scripts/box1.sh` ⇒ `unreachable over the tailnet (ssh rc=255)`, runner `DESKTOP-USBUADL offline`. Known (NEEDS-TRIAGE 378b, box 1 needs physical power/console).
- **Hidden space, top five (measured):** `~/.ci-cache` **80 G** (owner decision: keep, report only) · `~/.cache/huggingface/hub` **53 G** (models in use by audio/diffusion providers — keep) · `~/gpn-loop` **38 G** (`gpn-node/target` 20 G + `gpn-agent/target` 17 G, build in flight) · `~/.gpn` **24 G** (chain data) · `~/.openclaw` **17 G** (`workspace/shared` 15 G). Also `~/.local` 11 G, `~/.cargo` 8.3 G, `~/.lint-cache` 7.2 G, `/var/log` 4.3 G (journal needs root — noted, not attempted). `agents/main/sessions` 491 M with **224 jsonl >30 d** and `cron/runs` **19 files >30 d** — counted, not deleted (conversation record, owner decision).
- **Remaining:** cadence flapping and peers=0 are rows 384/385 in 0.3.99; box 1 offline (378b); 0.3.98 lacks a COMPLETE row. Free is 22.5 % — under 25 % until the in-flight build finishes and `target/` can be pruned.

## 00:05 PT 0.3.99 builds dispatched (fork-heal acceptance is next) — stale 2h15m CI run cancelled

- **A0:** HEAD `ce7b6e48` is docs-only (`checklist: §3b box 1 …`) ⇒ `?head_sha=ce7b6e48…` `total_count: 0`,
  the expected answer for a docs SHA.
- **Stale run cancelled:** `47758139937` (CI on `b6e445f8`, an ancestor of HEAD, 2h15m old, Windows job
  still in `Build + test gpn-agent`) held the single-slot Windows runner and was blocking the HEAD CI
  run `47770794162` (queued since 07:18Z). Nothing about `b6e445f8` can differ from HEAD: it is in
  main's history. Cancelled so the HEAD run — the real gate — can start.
- **First unticked box is 383 (fork heals), which cannot be worked before §5:** its done-when needs a
  release carrying `51c66914` installed on both nodes. So §5 was started.
- **Prebuild gate has no venue as written:** box 1 is unreachable (`box1.sh` ⇒ `unreachable over the
  tailnet (ssh rc=255)`, `nc: SOCKS server failure`); box 3 has no `C:\gpn-ci\gpn_coin` checkout and is
  busy building. Substituted mechanically, recorded in the checklist: CI `47770794162` is the same
  build+test of the same tree on the same single-slot runner and queued FIRST, so the runner itself
  serialises the gate ahead of the release build; a red CI means the queued release run is cancelled,
  not burned.
- **Dispatched** `scripts/dispatch-release.sh` at HEAD (`ce7b6e486a34`, tag `build/ce7b6e486a34`):
  Linux `47776334592`, Windows `47776340590`, Unix `47776337889` (skipped — hosted-runner gate, as designed).
- Handles written into `docs/releases/0.3.99.md` §3b/§5. Next run: CI verdict → tick the prebuild box,
  then the two build boxes when the runs land, then `release-cut`, then box 383's live acceptance on
  both nodes. No [TRIAGE].

## 23:52 PT 0.3.99 §3b box 1 — row 382 hardware proof on box 3; new row 387 (a lock-less --stop killed the live node)

- **A0:** HEAD `3b1c2ecb` ⇒ one run `47770794162` (`CI`) **queued/pending** — noted, not waited on.
- **Box 1 of §3b (row 382, Windows two data dirs):** proven on box 3 with the published 0.3.98
  supervisor (`C:\gpn\bin\gpn_node.exe` 0.3.98, spec 55, `87b88a59`). Scratch config
  `C:\gpn\t382\node.toml` → `base_path C:\gpn\t382\A`, legacy DB present at
  `C:\Users\iqneg\AppData\Local\gpn-node.exe\data`:
  `[gpn_node] base path: C:\gpn\t382\A (configured …)` and
  `[gpn_node] ignoring the legacy OS-default node DB … the configured base path … is authoritative`;
  storage created under A (`chains\`, `chain-work.json`, `peer-tips.json`, `keystore.json`), legacy
  untouched (mtime 2026-12-05T21:02:05, 0 writes). `--stop --config` with the lock present ⇒
  `stopped with its tree` / `cleared stale lock` / `no name sweep`, and the live node survived
  (`8008:gpn_node,3760:gpn-node` before and after). `schtasks /End` + `/Run /TN GPN-Node` restarts
  the node from the detached task context (0.3.98, height 427,718).
- **What went wrong on the way (mine, stated plainly):** the first scratch start died `bad-config`
  (no wallet, no TTY) **before** writing a lock, and the follow-up `--stop` then swept every `gpn*`
  by name and killed box 3's live node + four providers. Recovered in ~3 min via
  `schtasks /Run /TN GPN-Node`. Filed as **row 387** (NEW): a lock-less stop must refuse to sweep.
- Row 382 stays IN-PROGRESS (code+hardware proven; closes when 0.3.99 publishes). One box this run;
  next run starts at §3b box 2 (383 fork-heal acceptance on the 0.3.99 build). No [TRIAGE].

## 23:35 PT 0.3.99 opened — batch of five (382/383/384 residuals, 385, 386)

- **A0:** HEAD `b99dec36` is docs-only (`docs: row 383/384 … loop log`) ⇒
  `?head_sha=b99dec36…` returned no workflow runs. Nothing to wait on, nothing red.
- **0.3.98 is closed:** `releases.json` serves `0.3.98` (`published_at 2026-12-07T05:17:56Z`),
  checklist archived at `docs/releases/archive/0.3.98.md`, INDEX row present.
- **Why cut now rather than wait for five:** the batch already counts five, and the top two are
  critical class — the fleet is still split into two chains (rows 383/384), and 0.3.98's live
  acceptance proved the remaining cause: a *taller* branch we do not hold answered
  `Keep(PeerAhead)` and was never requested (`51c66914` fixes it, unreleased).
- **Bundled 0.3.99:** 382 (Windows data-dir proof owed on hardware), 383 (taller-fork adoption,
  live acceptance), 384 (reporting half → 385), 385 (operator-visible `peers`), 386 (canary proof
  via a channel-lane job). `scripts/bump-version.py patch` ⇒ 0.3.98 → 0.3.99, 16 manifests +
  15 lockfile entries + `network.json`; CHANGELOG section written (no `_TODO_`).
- **Checklist:** `docs/releases/0.3.99.md` generated — 5 boxes in §3b, first unticked is 382.
- Next run starts at §3b box 1. No [TRIAGE].

## 23:15 PT 0.3.98 §10 box 4 — fork-heal acceptance FAILED on the live fleet; root cause fixed (unreleased)

- **A0:** HEAD `bdb09d1b` (0.3.98 filing, docs-only) ⇒ `?head_sha=bdb09d1b…` `total_count: 0`. Nothing to wait on.
- **First unticked box:** §10 box 4 (mark the task rows DONE). Its precondition — the §10 order to observe
  "same block hash at the same height on both nodes" — is NOT met, so rows 382/383/384 stay IN-PROGRESS.
- **Measured 22:43–23:10 PT, both nodes on 0.3.98:** local `#427535 0xee81…` vs box 3 `#427549 0x55cc…`;
  `@427530` is `0x8bb6…` here and `0x0338…` there. `fork-choice: … reorg=accepted depth=25..2` eleven
  times 22:43:43→22:49:13 with our head frozen at `#427504 0xcc2d…` (decision taken, branch never
  imported); after box 3's branch became the taller one, no accepted line at all — only
  `chain-state: … is ahead at #427536 (ours #427525) — syncing from it` every 30 s.
- **Cause:** `fork_choice::evaluate` treats ANY taller tip as forward sync (`Keep(PeerAhead)`) and defers to
  the height-based sync engine — which counts sync-session peers only (`conn: connected peers = 1 (sync 0)`
  flapping every second while `system_health` reads `peers: 0`, row 385). A taller fork was therefore neither
  followed nor requested.
- **Fix (unreleased, rides 0.3.99):** `fork_choice::evaluate_with_hold(ours, theirs, theirs_held)` — a taller
  tip we do not hold, carrying strictly more work, is `Reorg`, so `service.rs` issues
  `sync.set_sync_fork_request`. Tests: `cargo test --release -p gpn-node --bin gpn-node -- fork_choice`
  ⇒ 18 passed; the new `a_taller_heavier_branch_we_do_not_hold_is_adopted` fails with the branch disabled
  (`left: Keep(PeerAhead), right: Reorg { depth: 0 }`); full bin suite 342 passed / 0 failed; fmt clean.
- **§10 box 4** ticked `blocked — fork-heal acceptance not met on 0.3.98; cause measured and fixed this run,
  owed on 0.3.99`, per the checklist's own rule that a red box must not hold the pipeline hostage.
- **A restart does NOT heal it (measured this run):** `systemctl --user restart gpn-fleet` at 23:06:25 PT resumed
  from this host's own best `#427568`; the peer substream opened at 23:06:33 and from then on the journal carried
  only `chain-state: peer 12D3KooW9w2… is ahead at #427587 (ours #427580) — syncing from it` every 30 s —
  zero `fork-choice` lines (a `Keep` is silent) and zero imports. Hashes still differ: `@427575` local
  `0x1b69…` vs box 3 `0x8643…`, `@427581` `0x34c6…` vs `0x8b7e…`. So the split needs the code fix, not
  a restart; it heals the moment either node runs the build carrying `evaluate_with_hold`.
- **Fleet health while split:** `POST :8092/v1/chat/completions` ⇒ `200` in 1.9 s, `GET :8093/status` ⇒ 200,
  `gpn-fleet`/`gpn-accesspoint`/`gpn-provider` all `active`; both authorities keep sealing and are connected.
  What diverges is settlement: jobs posted on the AP sit on this branch while box 3 seals its own.
- Batch now counts five (382/383/384 residual, 385, 386) ⇒ next run opens 0.3.99. No [TRIAGE].

## 22:45 PT 0.3.98 §0b filing ticked (2/2) — checklist archived, INDEX row added

- **A0:** HEAD `ce3428ce` is docs-only ⇒ `?head_sha=ce3428ce` `total_count: 0`. No CI to act on.
- **First unticked box:** §0b filing. `git mv docs/releases/0.3.98.md docs/releases/archive/0.3.98.md`;
  `docs/releases/INDEX.md` row `| 0.3.98 | 2026-12-06 | 382, 383, 384 | archive/0.3.98.md |`.
  releases.json already serves 0.3.98 (`published_at 2026-12-07T05:17:56Z`) and §8's
  `--verify-published` was green at 22:22.
- **Remaining:** one box — §10 "Mark the task row DONE (date)" — i.e. flipping rows 382/383/384 to
  COMPLETE in GPN-LIST.md, which is section B (needs the release served + a node reporting 0.3.98).
  Note §10's own notes say the fork-heal half of row 383 still wants box 3 on 0.3.98 before the row
  is called COMPLETE; that check comes before the flip, not with it.
- No blockers, no [TRIAGE].

## 22:22 PT 0.3.98 §8 ticked (4/4) — --verify-published green, docs/downloads.md re-stamped

- **A0:** HEAD `55e5484c` docs-only ⇒ `?head_sha=55e5484c…` `total_count: 0`. Nothing to wait on.
- **First unticked box:** §8 (verify as a stranger would). `scripts/release-cut.sh --verify-published
  --version 0.3.98` ⇒ rc 0: canary.json proves 0.3.98, releases.json serves 0.3.98 anonymously,
  linux 353,957,069 B `8e7c7999…f49a0e`, windows 264,240,657 B `17c4f68e…ad363f`, both matching the
  signed manifest; `PASS: both manifest assets are publicly downloadable by exact filename and match
  their sha256/size`. Live polls: download.html and /docs/run-a-node ⇒ 0.3.98; /downloads ⇒ stamp
  0.3.98 (05:22Z, block 427,173). Repo mirror `docs/downloads.md` was still on 0.3.97 ⇒ re-stamped to
  0.3.98 (06:20Z, block 427,404, same digests).
- **Still open in 0.3.98:** §10 fork-heal half of row 383 (box 3 now runs 0.3.98 — same height/hash
  observation is next run's first job), §10 box 4 (mark task rows DONE), §0b filing (archive +
  INDEX.md row).
- No blockers, no [TRIAGE].

## 22:12 PT 0.3.98 §7c box 4 ticked — a non-canary node (box 3, Windows) updated itself unattended

- **A0:** HEAD `fe17efad` docs-only ⇒ `?head_sha=fe17efad` `total_count: 0`. Nothing to wait on.
- **First unticked box:** §7c box 4 (non-canary unattended update). Box 3's `GPN-Update` scheduled task
  (hourly, next 22:02) did it alone: at 22:00:25 it saw `latest 0.3.98 published 2026-12-07T05:17:56Z`
  (no `HELD here` — canary.json 0.3.98/job 6626 opened the gate), force-stopped the worker tree at
  22:01:25 (node did not exit in 60 s), `installed 0.3.98 … current -> versions/0.3.98 previous: 0.3.97`,
  `copied 68 binaries to C:\gpn\bin`, then `confirm: process=up rpc=yes 17s version=0.3.98` /
  `CONFIRMED: 0.3.98 is running` / `update cycle complete` at 22:05:12. `gpn-node.exe --version` ⇒ 0.3.98.
- **Residual, not this box:** box 3's post-swap firewall re-derive still logs `missing 183 of 183
  program rule(s)` — unelevated task, same on 0.3.97, pre-existing; does not affect the update proof.
- **Still open in 0.3.98:** §8 (verify-published), §10 box 3 (fork heal: box 3 now runs 0.3.98, same
  height/hash check is next), §0b filing, §10 box 4 (mark task row DONE).
- No blockers, no [TRIAGE].

## 21:45 PT canary proof for 0.3.98 PUBLISHED — §7c 1-3 ticked; the fleet gate is open

- **A0:** HEAD `47d3d518` is docs-only ⇒ `?head_sha=47d3d518…` returns `total_count: 0`. Nothing to wait on.
- **Why the timer could not do it:** `canary-auto.sh` needs a job in `GET :8092/jobs` (on-chain ids only);
  the canary's work since the update had all gone down the channel lane (row 386). Fixed this run by
  *sending the on-chain job myself* instead of waiting for third-party traffic.
- **Job #6626 (on-chain, canary host):** `POST :8092/v1/chat/completions {"model":"tuned-6542:latest","mode":"onchain"}`
  — the AP logged `[route] handing job to 5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj — next in line`
  and `[result] remote provider returned #6626 (done)`; `/jobs` ⇒ `id 6626, provider 5ENqSp5Q…, state Completed`.
  Key detail: a `qwen2.5:0.5b` on-chain request was leased to box 3's provider and sat `Pending` (its lease is
  a `pull://` box 3 is not draining); pinning a model only the canary advertises routed it to this host.
- **Proof generated from the RUNNING process:** `canary-report.py --auto --min-job-id 6624` ⇒
  `0.3.98 confirmed by the running node (system_version)` + `job #6626 is Completed for 5ENqSp5Q…`.
- **Published:** `scripts/canary-publish.sh` ⇒ commit **b6e445f8**, pushed `47d3d518..b6e445f8`.
- **Live:** `https://gpncoin.ai/canary.json` went 0.3.97 → `0.3.98` at 21:42:33; two reads 10 s apart both
  `{"version":"0.3.98","ok":true,"job_served":true,"job_id":6626}`.
- **Still open in 0.3.98:** §7c box 4 (a non-canary node updating unattended), §8 `--verify-published`,
  §10 box 3 (fork heal — box 3 must run 0.3.98 and converge on the same hash).
- **No blockers, no [TRIAGE] items.**
## 21:45 PT 0.3.98 PUBLISHED — §5 closed (both platforms), §6 verified, §7 cut live, §7b surfaces stamped, canary host self-updated to 0.3.98, §9 + §10(1-2) ticked

- **A0:** HEAD `ab4c2ff4` is docs-only ⇒ `?head_sha=ab4c2ff4…&per_page=5` returns `total_count: 0`
  (paths-ignore behaving). Nothing to wait on, so the run went straight to §5.
- **§5 closed (9/9):** windows run **47745010541** `completed / success` 03:49:33Z→04:31:45Z, steps
  1-13 + 19-24 success (14-18, the box-1 deploy gate, `skipped` — box 1 still off the tailnet);
  asset `gpn-windows.zip` 264,240,657 B `sha256:17c4f68e…363f` + `.bundle` 8,705 B. Both runs report
  `head_sha 87b88a5928cd…`. Attestation ordering read from the steps themselves: sign 04:30:28→
  04:30:49, provenance gate **success** 04:30:49→04:30:52, publish 04:30:52.
- **§6 (2/2):** strings scanned on the *shipped windows zip* (`work ours=`/`reorg=`/`block sealing is
  PAUSED`/`gpn-isolated` in `gpn-node.exe`; `base path: `/`is authoritative` in `gpn_node.exe`),
  linux `./gpn-node --version` ⇒ `gpn-node 0.3.98`.
- **§7 cut:** `scripts/verify-windows-bundle.sh` ⇒ `Verified OK` on the published digest **before**
  the cut; `scripts/release-cut.sh --version 0.3.98 --timeout 300` rc 0 — content scan
  `OK: 0.3.98 artifacts verified on linux, windows`, mirror digests `8e7c7999…`/`17c4f68e…` verified,
  release commit **a6d42b04**, `released 0.3.98`, stranger re-download 206 + sha256 match.
- **§7b (3/3 + n/a):** `download.html` and `docs/run-a-node`+`docs/downloads.html` stamps were stale
  at 0.3.97 — updated with facts measured at 05:22Z (spec 55, block 427,173). `seeds.json` has no
  version field by design. Capability box n/a (bundle adds no capability).
- **§9 (4/4):** canary host updated **itself** at 21:22:37→21:24:15 (`confirm: process=up rpc=no 0s` →
  `rpc=yes 10s version=0.3.98` → `confirmed 0.3.98 is running`); `system_version` ⇒ `"0.3.98"`,
  `~/.gpn/update/versions/` keeps 0.3.97 beside it.
- **§10 boxes 1-2 ticked:** post-update journal shows `conn: connected peers = 1 (sync 0)` with
  sealing continuing (#427180→#427187, 10 imports) and **0** `PAUSED` / **0** `gpn-isolated` — the
  row-384 regression case, live. 14 min later the peer still pings, 0 `Reason:` bans.
- **NEW row 385 filed (this is the residual, not a blocker):** `system_health` and our own
  `:8093/status` still report `peers: 0` while `system_unstable_networkState.connectedPeers` lists
  the peer with a 28 ms ping. Substrate's `system_health.peers` is the sync-session counter, so our
  own surfaces must read the network table instead (and the incident alarm must stop firing
  `peers_below_min` on it).
- **Still open:** §7c canary proof — `canary-auto.sh` refuses until a **loopback provider has a job
  Completed after #6624**; the chat I sent went down the channel lane (job id `1796621120300`, no
  on-chain job), so the proof must wait for the next on-chain job (the 10-min timer publishes it
  automatically). §8 (`--verify-published`) is correctly **refused** until that proof exists. §10's
  fork-heal box needs box 3 on 0.3.98 and same-hash convergence — next run's first job.
- **No blockers, no [TRIAGE] items.**
- **Addendum 22:00 PT (canary):** `canary-auto.sh` still refuses — `no loopback provider has a job
  Completed after #6624`, because our 0.3.98 work went down the **channel lane**
  (`payment: channel`, job `1796621120300`, 2 completion tokens, answered in 1.0 s) and
  `canary-report.py --auto` only scans on-chain ids in `GET :8092/jobs`. Filed as **row 386**
  (canary proof is unreachable from channel-lane work ⇒ the bridge waits on third-party traffic).
  The proof will land from the next on-chain job — the 10-min timer publishes it unattended — so
  0.3.98 is not blocked, only delayed. Box 3 stays on 0.3.97 until then, because its own updater
  correctly refuses to install without a canary proof (the gate working as designed).
- **Website note:** `download.html` / `docs/run-a-node` still served 0.3.97 a minute after the
  stamp commit `37d4aeb0` (Cloudflare build lag); re-check next run — the source of truth is the
  commit, and `docs/downloads.html` carries the same stamp.


## 20:52 PT 0.3.98 — row-321 second-miner box TICKED on hardware (box 3, state `mining`); windows release run completed success with published asset (that box not ticked yet, one-box rule)

- **A0:** HEAD `b81341fc` is docs-only -> `?head_sha=b81341fc` returns `total_count: 0` (paths-ignore
  behaving). No CI-bearing sha this run.
- **§5 row-321 box TICKED:** over SSH to box 3 (`DESKTOP-DPJR60M`, RTX 4060 8 GB, driver 621.14,
  `gpn-node.exe 0.3.97`) — enabled card 0 (`alephium`, intensity 30) by writing
  `%USERPROFILE%\.gpn\secondary.json`; supervisor picked it up with no restart and wrote
  `state: mining`, wrapper pid 11924, child `lolMiner` pid 13824 started 20:49:54 PT. Same pid and
  same `mining` state at +75 s and +165 s (not the row-364 flicker). Config restored to
  `enabled:false` afterwards, `Get-Process lolMiner` empty — box 3 left as found.
- **§5 windows box — ready, NOT ticked (one-box rule):** run **47745010541** on `head_sha 87b88a59`
  is now **completed / success** (04:31:45Z, 42 min); `windows-latest` carries
  `gpn-windows.zip` 264,240,657 B `sha256:17c4f68e69e08aeaf5d2c521053fa15e42391a2c7cc3cd8384ef0438fbad363f`
  (created 04:30:55Z) + `gpn-windows.zip.bundle` 8,705 B `sha256:a1bcacc7…937`. **Steps 14-18
  (ollama pre-flight, legacy task retire, hidden launcher, deploy to `C:\gpn\bin`, launcher verify)
  were all `skipped`** — so this run published an artifact but did not deploy it to box 3; the
  deploy-observation boxes are still open and must be worked next. Next run ticks the windows box
  and the same-SHA box, then drives the deploy.
- **No blockers, no [TRIAGE] items.**

## 20:28 PT 0.3.98 — windows release build still running (step 11 `build node`, 39 min); nothing dispatched, nothing waited on

- **A0:** HEAD `1bfc03d4` is docs-only -> `?head_sha=1bfc03d4` returns `total_count: 0`
  (paths-ignore behaving). The CI-bearing gate `47728489225` on `38a68edc` is still completed/success.
- **§5 windows box — observed once, not ticked:** run **47745010541** `in_progress`,
  `head_sha 87b88a59`, job `windows` started 03:49:36Z; steps 1-10 success (encoding guard, rust,
  `build agent`, polkadot-sdk pre-checkout); step **11 `build node` in_progress**; 12-24 pending
  (deploy, attestation, provenance gate, publish). 39 min < 90-min stale limit => no cancel,
  no re-dispatch, no polling loop. Next run reads the conclusion.
- **Other boxes not started, by the sequencing rule:** §6 string scan is measured (already recorded
  from the published linux tarball) but stays unticked while N (§5 windows) is open; the row-321
  second-miner box needs box 3, which is simultaneously this job's runner and deploy target
  (step 17 restarts the node) — enabling a card now would race the deploy.
- **No blockers, no [TRIAGE] items.**

## 20:11 PT 0.3.98 — linux build SUCCESS + asset verified (sha256 re-downloaded); windows build still running (step 11); §5 per-item Windows evidence taken over SSH on box 3; §6 string scan measured, awaiting §5 close

- **A0:** docs-only HEAD `3eb0ddb4` ⇒ no CI runs for that sha (expected: `docs/**` paths-ignored). Last
  CI-bearing gate `47728489225` on `38a68edc` remains completed/success.
- **§5 linux box TICKED:** `release-linux-selfhosted.yml` run **47744994367** ⇒ completed/success.
  `GET /releases/tags/linux-latest` ⇒ `gpn-linux.tar.gz` **353,957,069 B**,
  `sha256:8e7c7999b887455163f2eb8bbe3dfdea1753d511db7f7b3d1a0421cd56f49a0e`, created 04:00:38Z
  (+ `.bundle` 8,873 B). Re-downloaded the asset through the API and `sha256sum` reproduced the same
  digest — the published bytes are the ones the workflow signed.
- **§5 per-item Windows evidence box TICKED (over SSH, no dispatch):** box 3 (`scripts/box3.sh`) ⇒
  `DESKTOP-DPJR60M`, exe `C:\gpn\data\update\current\gpn-node.exe`, `gpn-node.exe 0.3.97`;
  row-382 hazard on hardware: `C:\gpn\data\chains` = **458,642,200 B** vs
  `%LOCALAPPDATA%\gpn-node.exe\data\chains` = **177,215,331 B** (two same-named chain trees).
  Read-only only: box 3 is the same host as the Windows runner, which is mid-`build node`.
- **§6 measured, not ticked (no N+1 before N):** extracted the published tarball ⇒
  `./gpn-node --version` = **0.3.98**; `work ours=`(1), `reorg=`(1), `block sealing is PAUSED`(2),
  `gpn-isolated`(5) in `gpn-node`; `base path: `(1) and `is authoritative`(2) in `gpn_node`.
  Both halves of rows 382/383/384 are in the shipped binaries.
- **Windows build `47745010541` in_progress** (steps 1-10 success, step 11 `build node` running) —
  observed once, not waited on, not cancelled. Next run reads its conclusion.
- **Second-miner box (row 321) left unticked and unblocked:** box 3 is simultaneously the busy runner
  and that job's deploy target (step 17 restarts the node); enabling a card now would race the
  build/deploy. Run it right after the deploy lands 0.3.98.
- Nothing needs Jeremy; no [TRIAGE].
## 19:49 PT 0.3.98 — §5 gate CLEARED (CI 47728489225 success), both release builds dispatched once, run ended without waiting

- **A0:** docs-only HEAD `87b88a59` ⇒ no CI runs for that sha (expected, `docs/**` paths-ignored). The gate, `CI 47728489225` on the release code `38a68edc`, is now **completed / success** (GitHub runs API, 2026-12-07T03:40:08Z): `secret-scan` success, `fmt + clippy` success (14 guards + `-D warnings` both crates), `Build + unit tests (linux)` 35/35, Windows self-hosted `Build + test gpn-node (release)` success + `Build + test gpn-agent (release)` success. Duration 2 h 19 m — inside this repo's normal ~103 min band once the cold Windows release build is counted.
- **§5 prebuild box ticked on that evidence** (box 1 still off the tailnet: `box1.sh` ⇒ ssh rc=255, row 378b — the CI Windows job is the same SHA, same crates, same release flags, so it stands as the prebuild).
- **Both release workflows dispatched exactly once**, at `main` = `87b88a59` (release code `38a68edc` + docs-only commits; release-cut's docs-only gap check covers the absent CI run — nearest CI-bearing ancestor is green):
  - `release-linux-selfhosted.yml` → run **47744994367**
  - `release-windows.yml` → run **47745010541**
  Both `in_progress` at dispatch; ids recorded in the §5 boxes and the "same SHA" box.
- **Dispatch-and-end rule followed:** nothing was polled; the run ended immediately after recording the handles. Next run reads the two conclusions — success ⇒ tick §5 linux/windows boxes with asset size + digest from `/releases/tags/*-latest` and proceed to §6; failure ⇒ quote the failing line and fix first.
- Nothing needs Jeremy; no [TRIAGE].

## 19:3x PT 0.3.98 — gate still building at ~91 min and that IS normal (~103 min is this repo's full-CI duration); not cancelled, not waited, no dispatch

- **A0:** docs-only HEAD `1aef4210` ⇒ **no workflow runs for that sha** (correct: `docs/**` paths-ignored). The run that matters is `47728489225` on the release code `38a68edc`: **in_progress**, execution started 01:58Z (record created 01:21Z, sat *pending* behind the 96-min stale run until it was cancelled), so ~91 min of execution at this tick. `secret-scan` success, `fmt + clippy` success (14 guards + `-D warnings` both crates, ~1 min), `Build + unit tests (linux)` **success 35/35**. Windows `Build + unit tests (windows, self-hosted)` in step 8 `Build + test gpn-agent (release)` since 02:44Z (~45 min); step 7 `Build + test gpn-node (release)` success at 02:44Z.
- **Not stale, deliberately not cancelled.** The two most recent *green* full CI runs on `main` — `47712406651` and `47693557661` — each ran **103 min** (GitHub runs API). A ~91-min, actively-building run on a live busy runner (`DESKTOP-DPJR60M-build` online+busy) is inside the normal band, not the superseded-run case the 90-min heuristic targets. Cancelling would throw away the Windows gpn-agent build that is itself the prebuild evidence and force a full ~90-100 min redo. Left running; this run waited on nothing.
- **Box 1 still off the tailnet:** `scripts/box1.sh` ⇒ `unreachable over the tailnet (ssh rc=255) … SOCKS server failure`. So §5's "local prebuild on box 1" box cannot run on box 1; the CI Windows job stands in as the prebuild evidence, and it is not yet concluded, so the box is **not** ticked.
- **No dispatch this run, deliberately:** the §5 gate (green prebuild before dispatch) is not concluded. Next run reads `47728489225`'s conclusion: **success** ⇒ tick the §5 prebuild box citing the CI run + dispatch `release-linux-selfhosted.yml` + `release-windows.yml` once at `38a68edc`, record both ids, end; **failure** ⇒ quote the failing line and fix first.
- Nothing needs Jeremy; no [TRIAGE].

## 19:15 PT 0.3.98 — §0e ticked (venue n/a, four venues re-measured); CI gate `47728489225` still building, no dispatch, no waiting

- **A0:** docs-only HEAD `ad716955` ⇒ **no workflow runs for that sha** (correct: `docs/**` is paths-ignored). The run that matters is `47728489225` on the release code `38a68edc`: **in_progress** at 03:09Z — `secret-scan` success, `fmt + clippy` success (14 guards + clippy `-D warnings` both crates), `Build + unit tests (linux)` **success 35/35**, `secret-scan` success. Windows job started 01:58Z: step 7 `Build + test gpn-node (release)` **success 02:44Z**, step 8 `Build + test gpn-agent (release)` running since 02:44Z (~26 min). Job age 71 min (< 90-min stale limit) ⇒ left alone.
- **§0e 3/3, ticked with a recorded reason (not silently skipped).** Venues re-measured this run: box 3 `C:\gpn` = True with 1 `gpn-node` running (live install); box 4 ssh rc=255; **box 1 is off the tailnet entirely** — `tailscale status` ⇒ `desktop-usbuadl 100.105.22.111 … offline`, ssh rc=255, and `23.241.109.255:22/5985` ⇒ `No route to host`; box 2 is owner-run only (OPS-ACCESS). `test-lifecycle-fail-actions.py` ⇒ `PASS: 17 Fail call site(s) all name a cause and an action to take`. Row 256 stays BLOCKED on the owner-run handover.
- **Pre-release state (row 384/383 baseline, still 0.3.97 live):** `system_health` ⇒ `{"peers":0,"isSyncing":false}` while the journal logs `conn: connected peers = 1`; 18 `PAUSED` + 18 `gpn-isolated` in the last 2 h; blocks are still being authored (`Imported #426651` 19:09:09), so the bug is intermittent, not a total stall.
- **No dispatch this run, deliberately:** CI's Windows job *is* the prebuild evidence (same SHA, same builds, same flags) and box 1 — where the prebuild script runs — is offline at the network level. Next run reads `47728489225`'s conclusion and either dispatches both release workflows once or fixes the failing line.
- Nothing needs Jeremy; no [TRIAGE].

## 18:50 PT 0.3.98 — §1 and §2 ticked with this run's own output (19 targeted + 339 whole-suite green, fmt clean); CI on the release SHA still building, so no dispatch this run

- **A0:** docs-only HEAD `99cf00ad` ⇒ `total_count 0` runs for that sha (expected). The run that matters is `47728489225` at the release code `38a68edc`: **in progress**, started 01:21Z, `updated_at 01:59Z`. `secret-scan` **success**, `fmt + clippy` **success** (16/16, incl. clippy `-D warnings` on both crates), `Build + unit tests (linux)` **success** (36/36). Windows job is at step 8/9 `Build + test gpn-agent (release)`, which started 02:44Z after `Build + test gpn-node (release)` passed at 02:44Z — i.e. it is *working*, not stale, and well under the 90-min-per-step signal. Left alone, not polled.
- **§1 Test first 3/3** and **§2 Implement 6/6** ticked with output produced this run at `99cf00ad`: `cargo test --release -p gpn-node --bin gpn-node -- isolation_verdict fork_choice` ⇒ **19 passed / 0 failed**; whole bin target ⇒ **339 passed / 0 failed / 3 ignored**; `cargo fmt --check` ⇒ clean; clippy cited from CI run `47728489225` job `fmt + clippy` (success at `38a68edc`). Call sites verified by grep: `isolation_verdict` `service.rs:4350` ← `:1970`, `fc::evaluate` `:2810`, `resolve_effective_base_with` `gpn_node.rs:486` ← `Config::load`. No `feature = ""` gate on the new behaviour. These two sections were the only 0/N sections ahead of §5 that do not need box 1.
- **No dispatch this run, deliberately.** The §5 gate is "local prebuild GREEN before the dispatch", and box 1 is the machine both for that prebuild and for the Windows build the CI run is currently executing — a second release build there would contend with the very job whose conclusion we need. Independently, `scripts/box1.sh` still reports `unreachable over the tailnet (ssh rc=255) … SOCKS server failure` (the known box-1 SSH outage from the 18:07 audit), so the prebuild could not run even if the runner were idle. Next run: if `47728489225` concludes **success**, the CI job *is* the prebuild evidence (same SHA, same builds, same flags) ⇒ dispatch `release-linux-selfhosted.yml` + `release-windows.yml` once at `38a68edc`, record both run ids in §5, end the run. If it concludes **failure**, quote the failing line and fix it first.
- Nothing needs Jeremy; no [TRIAGE].

## 18:17 PT 0.3.98 — box 384 code half ticked (evidence re-run at HEAD), live half assigned to §10; release build gate observed, not waited on

- **A0:** HEAD `edc05bbf` is docs-only ⇒ no CI runs for that sha (`total_count 0`). The run that matters is `47728489225` on the release code `38a68edc`: **in progress**, 25 min old — `secret-scan` and `fmt + clippy` **success**, Windows `Build + unit tests` started 01:58Z and is inside `Build + test gpn-agent (release)`, Linux job in progress; both runners `busy: true`. Under the 90-min stale limit ⇒ left alone, not polled.
- **§3b box 384 ticked (code half):** `isolation_verdict` present at `gpn-node/node/src/service.rs:4350`, call site `:1970`; `cargo test --release -p gpn-node --bin gpn-node -- isolation_verdict` ⇒ **4 passed / 0 failed** this run at HEAD `edc05bbf`.
- **Pre-release baseline captured** (so §10 can prove the change): live node on 0.3.97 ⇒ 6/6 `system_health` calls `peers: 0` while the journal logs `conn: connected peers = 1` and `⚠️ No peers — block sealing is PAUSED`; **21 `gpn-isolated` events in 2 h**. Peers still flap 0↔1 every few seconds.
- **§5 left un-dispatched on purpose:** no local box-1 prebuild was run either — that single-slot box is compiling this exact release build, so a second build there would contend with the gate. Next run reads `47728489225`'s conclusion, then dispatches both release workflows once.
- Nothing needs Jeremy; no [TRIAGE].

## 18:07 PT AUDIT — fixed 1 (disk): chain healthy, 0 panics, 0.3.97 consistent end-to-end; cleared 3.6 G of stale /tmp verification copies

- **Disk (measured first):** `/` **90 G → 92 G free (20.5% → 22%)**, 78% used. Cleaned **3 of 11** `/tmp` release-verification dirs older than 12 h with no open handle (`lsof +D` = 0 each): `rel397` (1.4 G, 16 h), `rel396` (1.4 G, 29 h), `rel396w` (783 M, 28 h) = **3.6 G**. Left the other 8 (`gpn097-linux`, `verify097`, `rec0397`, `lin0397`, `gpn0397-linux-8921159`, `chkmark`, `win0397`, `win0397b`, all 3–11.5 h) and 4 tarballs (3–10 h) — under 12 h, re-downloadable, may be read by the in-flight Windows build (`DESKTOP-DPJR60M-build` busy=True).
- **Top 5 consumers (hidden included):** `~/.ci-cache` 77 G (owner: keep), `~/.cache/huggingface` 53 G (XTTS/sd models, keep), `~/.openclaw` 17 G (`workspace/shared` 15 G = data, keep; `plugin-runtime-deps` 1.5 G), `/tmp` 14 G → 11 G, `~/ollama` 8.1 G (keep). No action possible to reach 25% without touching protected dirs — 22% stands and is above the 20% floor.
- **Cargo/rustc running** (3+ pid each) ⇒ `*/target/debug` untouched by rule.
- **Chain:** `system_version` 0.3.97, block advanced **426405 → 426406 → 426408** in ~90 s (sealing, GPU nonce searches logged). `system_health` peers **0–1** — known **box-1 outage (row 378b)**, not a chain fault: `scripts/box1.sh` ⇒ `unreachable over the tailnet (ssh rc=255)`, matching the NEEDS-TRIAGE 378b note. Peers can only be 1 in a two-node fleet; block production confirms health.
- **Ports:** 9944 open · 8092 open (`/v1/models` lists 4 ollama models) · 8093 open (`/health`=200, `/status`=200) · 8099 open (200) · 11434 open (200).
- **Units:** `gpn-fleet` active 2h39m; AP, echo/explorer/faucet/oracle/provider/diffusion/finetune/heartbeat all active. `gpn-node`/`gpn-update` disabled-dead = expected (fleet runs the node). `gpn-incident-alarm` fires clean each 70 s (`peers=0 height=426406 jobs_seen=256 ok: no incident conditions`).
- **Fleet log:** 0 `panic|banned|Reason:|Incompatible pruning` in last 300 lines; last lines are block imports at #426408.
- **Updater:** `update-attempts.json` last = **0.3.97 confirmed**, attempts 1, reason ""; journal `confirmed 0.3.97 is running`. Clean.
- **Release record:** site `releases.json` = **0.3.97** = running node 0.3.97; tree Cargo.toml **0.3.98** and `docs/releases/0.3.98.md` exist = **in-progress, not published** (expected). `archive/0.3.97.md` present (103 KB), INDEX row present, 7 `0.3.97` rows in GPN-LIST. Consistent.
- **Cron release loop:** last run **error** `Edit: in ~/gpn-loop/docs/releases/0.3.98.md failed` (transient), **9 prior runs ok**; it is ticking 0.3.98 checklist boxes. Not intervened — release loop owns that file and will retry in 20 min; a build is in flight (2 runners busy).
- **VRAM:** RTX 4060 1619 MiB / 8188 MiB, 100% util (providers working). Load avg 4.2; RAM 24 G available.
- **Nothing needs Jeremy; no new [TRIAGE].** Box-1 tailnet loss remains tracked under row 378b.

## 18:05 PT 0.3.98 — stale CI unblocked: the release code's run was queued behind a 96-minute superseded run; cancelled it, real CI now running. §3 + §4 ticked with measured evidence

- **A0:** HEAD `b81e1256` is docs-only ⇒ `total_count 0` (paths-ignore intact). The run that mattered,
  `47728489225` on the release code `38a68edc`, was **pending since 01:21Z** behind CI run
  `47722028621` on `ecce5a18` — an ancestor five commits behind HEAD, superseded by
  `f0053c7d`/`38a68edc`, in progress **96 min** (only its Windows `Build + test gpn-agent` step left;
  successful CI runs take ~103 min, so it was slow, not stuck).
  - **Action:** cancelled `47722028621` (a >90-minute run whose conclusions cannot apply to the
    shipped tree, blocking the single-slot Windows runner). `47728489225` started at **01:58Z** on both
    runners — `secret-scan` green, `Build + unit tests (windows)` + `fmt + clippy` in progress,
    linux job queued. Not waited on.
- **Checklist §3 (Bump and record) ticked 4/4** — `bump-version.py --check` ⇒ `lockstep: 16
  manifest(s) and 15 lockfile entr(ies) agree`, `gpn version: 0.3.98`, rc 0; CHANGELOG `[0.3.98]`
  present with no `_TODO_`; `scripts/tests/test-seed-parity.py` ⇒ `seed parity: PASSED (7/7)`.
- **Checklist §4 (Push) ticked 3/3** — docs-only SHA `b81e1256` ⇒ 0 runs, code SHA `38a68edc` ⇒ 1
  run (full-40-char queries); one batched docs commit this run; CI observed, never waited on.
- **§5 (Build both platforms): NOT dispatched yet, by design** — dispatching the release pair before
  `47728489225` reports would spend 40-75 min of the same single-slot Windows runner on a tree CI may
  reject, and row 382's 238-line `gpn_agent` change has never been through CI. The checklist now
  carries the explicit next-run instruction: `success` ⇒ dispatch both release workflows once at
  `38a68edc` and record the ids; `failure` ⇒ quote and fix the failing line first.
- **State:** 382/383/384 stay IN-PROGRESS (all three code halves done; acceptance needs the published
  build running). Nothing needs Jeremy; no [TRIAGE].

## 18:05 PT 0.3.98 — §3b box 383 ticked (code half): deep reorg is applied, not refused; 19 fork_choice + isolation_verdict tests green, fmt clean

- **A0:** CI run `47728489225` on `38a68edc` is **pending** at 17:36 PT — noted, not waited on (no build/publish box worked this run).
- **First unticked box (§3b item 383, "fork choice refused a deep reorg"):**
  - Implementation `1967dc0c` in this tree: `evaluate()` returns `Decision::Reorg{depth}` for `depth > MAX_REORG_DEPTH (288)`, `Decision::is_deep()` drives a `deep-reorg` log line, and sealing pauses only while a reorg is pending — the indefinite `Refused{DeepFork}` freeze is gone.
  - The two stale tests that made `main` red at `1967dc0c` were aligned in `ecce5a18`; re-verified here rather than trusted.
- **Evidence:** `cargo test --release -p gpn-node --bin gpn-node -- isolation_verdict fork_choice` ⇒ **19 passed / 0 failed** (incl. `a_reorg_deeper_than_the_bound_is_applied_and_flagged_deep`, `a_strictly_heavier_peer_chain_wins_even_over_the_primary`, `the_bound_itself_is_still_accepted`, `a_live_connection_outranks_the_sync_counters_zero`); `cargo fmt --check` clean.
- **Not ticked:** item 384 (live-peer isolation) and the §10 acceptance of 383 — both need the published 0.3.98 running. Box 383's checklist note now names that requirement explicitly so the row cannot be closed on the unit proof.
- **State:** 382/383/384 stay IN-PROGRESS. One box per run: stopped here.
- No [TRIAGE], nothing needs Jeremy.

## 17:45 PT 0.3.98 — §3b box 382 IMPLEMENTED (configured base path always wins, legacy OS-default DB refused, `--stop` clears its lock, `schtasks /Run` 0x80070420 recovered); agent tests 55/0, clippy+fmt clean

- **A0:** `origin/main` HEAD `c150123f` is docs-only ⇒ `total_count 0` (paths-ignore intact, no run to read). Nothing in flight.
- **First actionable box (§3b item 382, "two data dirs and a launcher that silently fails"):**
  - `resolve_effective_base_with` no longer adopts the legacy OS-default DB. A configured base path always wins and logs that the legacy dir at `%LOCALAPPDATA%\gpn-node.exe\data` is being **ignored**; where nothing is configured and that is the only chain, `legacy_db_conflict` **refuses the start** with both exact fixes (`set GPN_BASE_PATH=<legacy>` or the standard dir), instead of silently starting an ancient chain.
  - Startup now always logs the authoritative resolved path and its source (`base path: … (configured|default …)`).
  - `--stop` resolves the same dir a config-only start used (`config_base_path_from_file`; env still wins) and `clear_stale_lock` removes a lock no live process holds — a held lock survives.
  - `install.ps1 Start-NodeAfterStop`: the measured `schtasks /Run` **0x80070420** (stale instance, nothing started) is now Query-status → `/End` → wait 3 s → retry once → detached wscript fallback, every branch logged.
- **Evidence:** `cargo test --release --bin gpn_node` ⇒ **55 passed / 0 failed**; new tests `explicit_base_wins_over_legacy_db`, `unconfigured_legacy_only_db_is_detected_for_refusal`, `configured_base_never_refuses_even_with_legacy_db`, `stop_clears_a_stale_lock_but_not_a_held_one`. The old test `legacy_os_default_db_is_detected` **asserted the buggy contract** and was replaced. `cargo fmt --check` clean; clippy with CI's allow-list `-D warnings` clean. install.ps1 parses (pwsh 7.4.6); `test-start-node-fail-loudly.ps1` 10 checks / 0 failed.
- **Box 3 (read-only):** `C:\gpn\data\chains\gpn_testnet` 365,894,786 B vs legacy `%LOCALAPPDATA%\gpn-node.exe\data\chains\gpn_testnet` 175,959,319 B + `gpn_test` 1,256,012 B — two same-named chains; `GPN-Node` task Running. The on-hardware start-with-A-while-B-exists proof rides §5/§6/§10 with the 0.3.98 Windows artifact.
- **State:** 382/383/384 stay IN-PROGRESS; one box ticked this run (stop-after-one). Next run: §1/§2 gate boxes, then §3 bump/record; §3b 383/384 acceptance is live, not unit.
- No [TRIAGE], nothing needs Jeremy.

## 16:58 PT 0.3.98 OPENED — rows 382/383/384 bundled under the critical clause (deep-reorg heal + live-peer isolation); version bumped, checklist generated, one push, run ends

- **A0:** `origin/main` HEAD was `0f23c5ec` (docs only) ⇒ no CI run for it (`total_count 0`, paths-ignore intact). The newest code commit `ecce5a18` has run `47722028621` **in_progress** (linux + windows build jobs running, fmt/clippy green) — noted, not waited on. Four runs before it (`1967dc0c`, `99cc7748`, `4a7a1772`, `ba1b9673`) are `cancelled` with **0 jobs**, i.e. cancelled before a job started (superseded in the `ci-refs/heads/main` group, the §7 shortener already recorded in the 0.3.97 timing table). Not a red build.
- **State at start:** 0 IN-PROGRESS, 3 NEW (382/383/384), 8 BLOCKED. 0.3.97 published 22:55:24Z, filed, rows 376–381 COMPLETE ⇒ nothing in flight.
- **Section C, with the batch-policy override:** three items, not five — but 383 and 384 are peering class, so the "cut immediately" clause applies: 383 = a split deeper than `MAX_REORG_DEPTH` was refused by depth before any work comparison, so the 4,300-block Linux↔box-3 partition could never heal; 384 = isolation read `sync_num_connected()` alone, so a connected peer counted as none and sealing paused network-wide for **274 s with zero blocks** (15:33:44–15:38:18 PT). Row 382 (Windows two data dirs / task returning `0x80070420`) rides along as the third.
- **Bundled:** `bump-version.py patch` 0.3.97 → **0.3.98** across 16 manifests + `network.json` + 15 lockfile entries; `--check` ⇒ `lockstep: 16 manifest(s) and 15 lockfile entr(ies) agree`. CHANGELOG §0.3.98 written (no `_TODO_`). Row 382's bullet is written in advance — flagged in the checklist box to amend or drop against what actually lands.
- **Checklist:** `scripts/make-release-checklist.py 0.3.98` ⇒ `docs/releases/0.3.98.md` (3 in-progress, 8 blocked); §0f note records which critical rule applied.
- **Rows:** 382/383/384 `NEW` → `IN-PROGRESS` with the bundle note in the evidence column.
- **Push:** one commit `f0053c7d` (`0f23c5ec..f0053c7d main`). No build dispatched — row 382 is not implemented yet and §5 builds only after the code boxes.
- **Next run:** §1/§2/§3b — first unticked box is 382's implementation (383/384 are code-complete and green at 339 passed).
- No [TRIAGE], nothing needs Jeremy.

## 16:50 PT 0.3.97 FILED — all five remaining boxes closed (archive, INDEX, rows DONE, timing + slowest-step), 376–381 marked COMPLETE; nothing left in the release

- **A0:** `origin/main` HEAD `ecce5a18` has one CI run (`47722028621`) **in_progress** — noted, not waited on. Docs-only work does not need it.
- **First unticked box was §0b filing** (117) — 0.3.97 was published 2026-12-06T22:55:24Z, `releases.json` serves 0.3.97 twice 10 s apart, and the running node answers `system_version` ⇒ `0.3.97`, yet the checklist was still sitting at `docs/releases/0.3.97.md` and `INDEX.md` had no row — an unfiled release, the exact defect the 2026-11-20 rule was written for.
  - `git mv docs/releases/0.3.97.md docs/releases/archive/0.3.97.md`; `INDEX.md` row added after 0.3.96 with items 376–381 and their one-line outcomes (378 flagged `blocked: box 1 off the tailnet`).
- **§10 box 3:** rows 376–381 flipped `IN-PROGRESS` → `COMPLETE 0.3.97 (2026-12-06)`, each carrying version, build sha `c1d806af`, release commit `ba1b9673`, the `releases.json` + `system_version` evidence, and its residual **named on the row rather than hidden**: 376's GPU-less live half rides row 370's clean-guest venue (box 1 offline ⇒ no GPN-209 today); 381's fleet-healing residual is rows 383/384.
- **§10b timing:** `scripts/release-timing.py 0.3.97 --json docs/releases/timing/0.3.97.json` ⇒ 60 of 67 boxes, **total span 19h45m**; table saved to `docs/releases/timing/0.3.97.md`. Slowest single step **6h29m — §7 `release-cut.sh --timeout 300`**, decomposed from the box's own notes: first cut aborted correctly at 3/6 (`no CI run for a9621ad`) forcing a full re-cut; the re-cut then queued behind a superseded 2h46m `in_progress` CI run holding the `ci-refs/heads/main` group and box 1's single slot; Windows rebuild landed mid-afternoon. Shorteners recorded: move `release-cut.sh`'s green-CI guard to the top (fail in 30 s, not a build cycle), `concurrency: cancel-in-progress` on CI, a second runner slot.
- **Chain health right now (unrelated to the box, checked because row 384's bug stops sealing):** `chain_getHeader` #426064 → #426070 in 45 s (+6) — producing blocks; live node 0.3.97.
- **Next run:** no rows are IN-PROGRESS ⇒ section C. Bundle 382/383/384 (0.3.98). Row 384 is the critical one by policy — a live peer link reads as isolation, sealing pauses, and the whole network stops producing blocks; 383 is the same-class follow-on (deep reorg must not be refused by depth).
- No [TRIAGE], nothing needs Jeremy.

## 16:45 PT 0.3.97 — §10 box 2 measured and FAILED for a real reason: the node did not count a live peer, wrote `gpn-isolated`, and block production stopped 274 s. Cause found and fixed in code (row 384); `main` was also red from two stale row-383 tests, now green (339/0).

- **A0:** `origin/main` HEAD `39b79c1e` is docs-only ⇒ no CI run for it (`total_count 0`). The newest code commit `1967dc0c` (row 383) has a CI run **queued** — not waited on — but a local run proved it red: `2 failed / 337 passed` in `fork_choice`.
- **First unticked box (§10 box 2, peers hold / bans / markers) → measured, FAILED on clause 1, cause fixed.** `system_health` ⇒ `peers: 0` on 6/6 samples (16:17:12–16:18:02 PT) while `conn: connected peers` alternated 0/1 **231× in 30 min** and 145 `Imported #` landed; box 3 was importing our blocks throughout and logged `Reserved peer 12D3KooWAFtUN… disconnected` several times a second. The 30 s peer-watch then wrote `gpn-isolated` and the chain went **274 s with zero blocks** (15:33:44 → 15:38:18), under seven `⚠️ No peers — block sealing is PAUSED` lines 15:34:14–15:37:45. Clauses 2/3 pass: `Reason:` **0**, `gpn-isolated`/`gpn-forked` **0** in the window.
- **Cause (our code, `service.rs:1953`):** isolation was decided from `sync_num_connected()` alone — the *sync engine's* counter, which reads 0 while a peer is connected but between sync sessions (exactly the case for a peer whose branch we refuse to sync from, row 158). Fixed: `isolation_verdict(sync_peers, live_peers)` requires **both** the sync counter and `network_state().connected_peers` to be zero; a failed status call never pauses. Conn sampler now logs both (`conn: connected peers = 1 (sync 0)`). 4 new tests, the regression case `isolation_verdict(0, Some(1)) == false` was `true` before.
- **Also fixed (A0's red tree):** `1967dc0c` left two `fork_choice` tests asserting the pre-row-383 contract. Aligned: a deep reorg is `Reorg{depth}`, `is_deep()` for the log line, and it pauses sealing only as long as any pending reorg (`pauses_sealing()` stays true for every `Reorg`; the indefinite `Refused{DeepFork}` freeze is what is gone). The now-unreachable `DeepFork` hold keeps its coverage by constructing the decision directly.
- **Verified:** `cargo test --release -p gpn-node --bin gpn-node` ⇒ **339 passed / 0 failed / 3 ignored**; `cargo clippy --release -p gpn-node --bin gpn-node --all-targets <CI allow-list> -D warnings` clean; `cargo fmt -- --check` clean.
- **State:** rows 376–381 stay `IN-PROGRESS` (0.3.97 published and deployed; §10 box 2 is the only box that did not pass, ticked `blocked — row 384` per step 4). New row **384** = the fix, state `NEW` (implemented, unreleased). Row 383 annotated with the red-main correction.
- **Next run:** §10 box 2 re-measure needs a build carrying row 384; §10 box 3 (`Mark the task row DONE`) then §0b filing (archive + INDEX), which are the last two boxes of 0.3.97.
- No [TRIAGE], nothing needs Jeremy.

## 15:58 PT 0.3.97 — §10 box 1 ticked: row 379's throttling observed live on 0.3.97 (0 per-abort lines in 30 min, 3,550 folded into 5 summary lines) and row 381's live partition reorg; peers/ban gate (§10 box 2) still open

- **A0:** `origin/main` HEAD `4ef64d3f` is docs-only ⇒ no CI run (paths-ignore intact), nothing in flight.
- **First unticked box (§10 box 1, behaviour on a real machine) → CLOSED.** This host runs 0.3.97 (`system_version` ⇒ `"0.3.97"`, pid 3052014 from the 15:25 updater, `/proc/3052014/exe -> ~/.local/bin/gpn-node` = `gpn-node 0.3.97`). Row 379 live: `grep -c 'abandoned a request mid-flight'` over the last 30 min ⇒ **0** (only the 3-of-3 verbatim lines at 15:25:54–15:25:56 after the restart); the folded lines appear once per ~5 min with counts 769 / 358 / 798 / 801 / 824 = 3,550 aborts in 5 lines, vs **11,013 lines/h** measured on 0.3.96. Row 381 live: 08:08 PT partition rig converged on the heavier branch (§3b box 381c); `reorg=refused` in this host's last 60 min ⇒ **0**. Liveness: 226 `Imported #` in 60 min.
- **Not claimed:** row 376's GPU-less live proof still needs a reachable GPU-less box (box 1 offline; GPN-209 venue not driven this run).
- **§10 box 2 left open and it is real, not cosmetic:** `system_health` returns `peers: 0` while a sync source is actively feeding blocks (`chain-state: peer … is ahead at #425881 … syncing from it`), `conn: connected peers` flaps 0/1 every second, and `No peers — block sealing is PAUSED` fired 10× in the 60 min window (last 15:43:14). This is the pre-existing row 380 network-state defect (peer connected but not counted), not a 0.3.97 regression; the box cannot be ticked as written until it is measured holding >5 min.
- **Next run:** re-measure §10 box 2 (peers hold / bans / markers); if still flapping, file it as its own row rather than tick the box.
- No [TRIAGE], nothing needs Jeremy.

## 15:55 PT 0.3.97 — §7 network/releases, §7b site+GitHub+binary agreement, §7c canary proof, §8 stranger check and §9 deploy all ticked with live evidence; only §10 behaviour proofs and filing remain

- **A0:** `origin/main` HEAD `f3b7706d` is docs-only ⇒ no CI run (paths-ignore intact). Nothing in flight.
- **Site surfaces (§7b box 1–3, `4a7a1772`):** download fallback literal was `0.3.96`, docs stamps were still at the 0.3.95 source value — restamped `docs/downloads.md` + `docs/run-a-node.md` at the source (spec 55, block 425,710, 23:10Z), regenerated with `build-site-docs.py` (only the “Last generated” date moved on 16 other pages). `scripts/check-site-version.sh 0.3.97` ⇒ `OK — every version-bearing surface serves 0.3.97`. GitHub: both repos' `linux-latest`/`windows-latest` assets identical (354,005,713 B / 264,205,150 B); `network.json latest_version` 0.3.97; anonymous download → `./gpn-node --version` ⇒ `gpn-node 0.3.97`.
- **Canary (§7c, `99cc7748`):** canary host self-updated at 15:25:45 (`confirm: process=up rpc=yes 28s version=0.3.97`); sent a real onchain job AFTER the update (`POST /v1/chat/completions mode=onchain` ⇒ job **6624**, Completed, 14.3 s), then `canary-auto.sh --version 0.3.97` ⇒ proof green, published, `bridged: https://gpncoin.ai/canary.json serves 0.3.97`.
- **Non-canary install (§7c box 4):** box 3 log at 15:00:25 said `HELD … canary proof is for 0.3.96`; after the proof, `GPN-Update` ran → `15:37:10 installed 0.3.97 … previous: 0.3.96` → `15:37:31 CONFIRMED: 0.3.97 is running … after 21 s`.
- **Stranger check (§8):** `release-cut.sh --verify-published --version 0.3.97` exit 0 — both assets downloaded anonymously, sha256/size match, `PASS`.
- **Deploy (§9):** running process reports `"0.3.97"` (canary) and box 3 confirms the same; `~/.gpn/update/versions/` keeps both 0.3.96 and 0.3.97 for rollback.
- **Next run:** §10 (rows 376–381 behaviour on a real machine; row 378 stays blocked on box 1 offline), then archive the checklist and mark the rows COMPLETE. Row 382 remains NEW (batch rule).
- No [TRIAGE], nothing needs Jeremy.

## 14:57 PT 0.3.97 PUBLISHED (22:55:24Z) — §7 box 2 ticked; release-cut 6/6 exit 0, mirror + anonymous downloads verified

- **A0:** unchanged — `origin/main` before the publish commit was `777d9c30` (the gate fix, pushed this run); release-sha CI `47693557661` (`0395aaef`) green.
- **Box (§7 box 2, `release-cut.sh`) CLOSED:** re-dispatch pid 3018930, log `/tmp/release-cut-0.3.97-b.log` ⇒ exit 0, steps 1–6 green. Signed manifest `0.3.97` (min 0.1.0, key `78015fab…`), linux `07c9c6ae…` 354,005,713 B / windows `b672ecd8…` 264,205,150 B = the §6-verified `0395aaef` bytes; release commit `ba1b9673`.
- **Evidence:** `live manifest is 0.3.97`; `linux: 07c9c6ae… matches the signed manifest (354005713 bytes), anonymous GET 206` + windows equivalent; stranger check (`anonymous, no token, no cookie jar`) passed; **mirror updated** — `crewlyllc/gpn_coin@linux-latest`/`@windows-latest` API digests equal the manifest (0.3.96's mirror was stale, this one is not); `curl https://gpncoin.ai/releases.json` ⇒ `0.3.97 2026-12-06T22:55:24Z` twice, 10 s apart; `release-lock: released (0.3.97)`.
- **Also fixed this run:** stale artifact marker (`primary-authoritative` removed by row 381a) → `work ours=` in `777d9c30`; without it 3b/6 aborted the publish.
- **Next run:** §7b/§8/§9/§10 — `network.json` `latest_version`, site/docs/seeds agreement, canary-publish, a node updating itself + reporting 0.3.97 from the running process, then mark rows 376–381 COMPLETE and archive the checklist; row 382 stays NEW (batch rule).
- No [TRIAGE], nothing needs Jeremy.

## 14:33 PT 0.3.97 — release-cut 14:29 FAILED at 3b/6 on a STALE artifact marker (`primary-authoritative`, removed by row 381a); fixed in `777d9c30`, re-dispatched (pid 3018930), run ends per dispatch rule

- **A0:** `origin/main` HEAD `b6ce15aa` — `check-runs` ⇒ `Workers Builds: gpn-coin completed success` only (docs sha, no CI by design). Release-sha CI `47693557661` (`0395aaef`) was green (banked).
- **First unticked box (§7 box 2, `release-cut.sh`) → read the handle's log:** `/tmp/release-cut-0.3.97.log` ⇒ `FAIL: the artifact does not carry the code it claims: - linux:gpn-node: 'primary-authoritative' … - windows:gpn-node.exe: 'primary-authoritative'` → `ABORT … (exit 1)`, lock released.
- **Cause (measured):** `git log -S'primary-authoritative'` ⇒ `da104b8c` "fork-choice: heaviest chain wins — remove the primary-authoritative refusal (row 381a)" deleted `PRIMARY_AUTHORITATIVE`; `grep -rn` showed the literal survives only in a comment and a test assertion, so it can never be in a binary. `scripts/verify-release-artifact.py:80` still required it — the gate was blocking the release it exists to protect.
- **Fix `777d9c30`:** marker replaced with `work ours=` (the `fork_choice::line` format-string literal that proves the heaviest-chain comparison is compiled in); tests `test_verify_release_artifact.py` / `test-release-cut.sh` updated. `strings` on the 0395aaef linux bundle: `work ours=` x1, `primary-authoritative` x0.
- **Verification:** `verify-release-artifact.py --no-manifest` on both 0395aaef bundles ⇒ `OK: 0.3.97 artifacts verified on linux, windows — 5 marker(s) present in each`, exit 0; unittest ⇒ Ran 9 tests OK; `test-release-cut.sh` ⇒ exit 0. Pushed once.
- **RE-DISPATCHED 14:33 PT** — pid 3018930, log `/tmp/release-cut-0.3.97-b.log`; 3b/6 passed both bundles, at run end it was in 4/6 (mirroring to `crewlyllc/gpn_coin`). Handle recorded in the §7 box. Ended the run without waiting.
- No [TRIAGE], nothing needs Jeremy.

## 14:29 PT 0.3.97 — windows half re-taken and verified on the `0395aaef` pair (both assets 0.3.97, CI green); `release-cut.sh --timeout 300` dispatched (pid 3007637) — run ends per dispatch rule

- **A0:** `origin/main` HEAD `6794c4fa` is docs-only — `GET /commits/6794c4fa/check-runs` ⇒ only `Workers Builds: gpn-coin completed success`; docs commits start no CI. The run that matters: `CI 47693557661` (sha `0395aaef…`) = `completed success` 21:30:16Z — all jobs green (fmt+clippy, secret-scan, linux build+test, windows build+test), 3 skipped by design.
- **§6 windows half RE-TAKEN:** `Windows binaries 47693610918` = `success` 22:13:44Z. `windows-latest` carries `gpn-windows.zip` 264,205,150 B `sha256:b672ecd8…3a9b` + bundle 8,705 B `f2cf0cc0…ea60d` (both == API digest after octet-stream download). Unzipped: `gpn_node.exe` embedded stamp `gpn-build-v1 version=0.3.97 sha=0395aaefb7cf…dcc37 spec=55`; §6 literal scan on `gpn-node.exe` — `reorg=` 1, `work ours=` 1, `gpn-forked` 1, `delta=` 1, `abandoned a request mid-flight` 2; `gpn_node.exe` `entry-no-provider-account` 1; `install.ps1` `IsInputRedirected` 1, `defender exclusions skipped (no consent)` 1. `cosign verify-blob` (windows identity) ⇒ `Verified OK`, exit 0.
- **Guard met** (green CI for stamped sha + both assets self-report 0.3.97/`0395aaef`) ⇒ **`release-cut.sh --timeout 300 --version 0.3.97` DISPATCHED 14:29 PT**, pid 3007637, log `/tmp/release-cut-0.3.97.log`. Step 1 detected both verified digests, step 2 downloading at dispatch. Handle recorded in the §7 box; run ended without waiting.
- **Next run:** read `/tmp/release-cut-0.3.97.log` to its conclusion. If published: tick §7 box 2 + §7b/8/9/10 boxes with the published manifest + mirror digests, else read the failing step and fix it (guard failures are code/CI; mirror/publish failures are script or credential).
- No [TRIAGE], nothing needs Jeremy.

## 14:07 PT 0.3.97 — windows job step 11 `build node` 21 min in and advancing; CI `0395aaef` green; release-cut still gated (zip not paired yet) — run ends per dispatch rule

- **A0:** `origin/main` HEAD `6d8575a2` is docs-only (`docs/LOOP-LOG.md`, 9 lines) — `GET /actions/runs?head_sha=6d8575a2…` ⇒ `total_count 0`, paths-ignore intact. The run that matters is `CI 47693557661` on release sha `0395aaef…` = `completed success` 21:30:16Z (banked).
- **Windows artifact:** `Windows binaries 47693610918` job `windows` on `DESKTOP-DPJR60M-build` started 21:31:23Z. Steps 1–10 success (step 9 `build agent` 13.7 min, step 10 `pre-checkout polkadot-sdk` 40 s); **step 11 `build node` in_progress since 21:46:05Z** — 21 min of actual build work (the ~2h run age is queue time behind the CI windows job on runner 23's single slot). Steps 12–24 (prune, upload, ollama pre-flight, supervisor retire, launcher, deploy, verify, package, attest, sign, provenance gate, publish) pending. Advancing ⇒ no cancel, no re-dispatch.
- **First unticked box (§7 box 2 — `release-cut.sh --timeout 300`) stays open, correctly:** its guard needs the `0395aaef` windows zip in `windows-latest`; the release still serves the `c1d806af` pair (`gpn-windows.zip` 264,205,050 B, `sha256:a2e24a12…63dc2a`, updated 17:29:24Z). A dispatch now is a measured guaranteed abort.
- **Nothing ticked; nothing to tick.** No change to GPN-LIST (row 382 stays `NEW`, batch rule respected — 0.3.97 in flight).
- **Next run:** read `Windows binaries 47693610918` once. If `success` and `windows-latest` reports 0.3.97/`0395aaef`: download via API octet-stream, `sha256sum` vs API digest, unzip, re-take §6 literal scan + `--version` + `cosign verify-blob` (windows identity) on the new digest, tick §6 + §7 box 1, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 13:47 PT 0.3.97 — windows zip build actively on step 11 (job started 21:31Z, 16 min); CI `0395aaef` green; release-cut still gated — nothing dispatchable, run ends

- **A0:** `origin/main` HEAD `a23eb0c0` is docs-only — `GET /actions/runs?head_sha=a23eb0c0…` ⇒ `total_count 0` (paths-ignore intact). Release-sha `CI 47693557661` on `0395aaef` = `completed success` 21:30:16Z (banked last run).
- **Windows artifact:** `Windows binaries 47693610918` job `windows` on `DESKTOP-DPJR60M-build` **started 21:31:23Z**; steps 1–10 green, **step 11 `build node` in_progress since 21:46:05Z**, steps 12–24 (prune, upload, ollama pre-flight, deploy, package, attest, sign, publish) pending. The *run* is 2h old but that is queue time behind the CI windows job on runner 23's single slot; actual build work is 16 min old ⇒ not stale, no cancel/re-dispatch.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, correctly:** guard needs the `0395aaef` windows zip in `windows-latest`; it still serves the `c1d806af` zip (`sha256:a2e24a12…63dc2a`, 17:28:41Z). A dispatch now is a guaranteed abort (no CI run for a sha with no pair). Linux half already re-taken on `0395aaef` (12:1x PT notes in the box). §7b/7c/8/9 all depend on the publish.
- **Nothing ticked; nothing to tick.** No change to GPN-LIST (row 382 stays `NEW`, batch rule respected — 0.3.97 in flight).
- **Next run:** read `Windows binaries 47693610918` once. If `success` and `windows-latest` reports 0.3.97/`0395aaef`: download via octet-stream, `sha256sum` vs API digest, unzip, re-take §6 literal scan + `--version` + `cosign verify-blob` (windows identity) on the new digests, tick §6 + §7 box 1, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 13:30 PT 0.3.97 — CI `0395aaef` GREEN (21:30:16Z); windows zip now building on runner 23; release-cut still gated, run ends per dispatch rule

- **A0:** `origin/main` HEAD `bd7b13c9` is docs-only — `GET /actions/runs?head_sha=bd7b13c9…` ⇒ `total 0`, paths-ignore intact. The release-sha run `CI 47693557661` on `0395aaef` moved `in_progress` → **`completed success` 2026-12-06T21:30:16Z**; every job green, including `Build + unit tests (windows, self-hosted)`.
- **The previous red is fixed, with the cause quoted.** `c1d806af` CI `47673345988` failed in windows step 8 on three tests: `thread 'tests::watchdog_returns_output_on_success' panicked at src\bin\gpn_diffusion_provider.rs:2422` → `spawn: program not found` (same for `:2432`, `:2448`). Cause: the watchdog tests ran `sh -c` unconditionally and Windows CI has no `sh`. Fixed at `89211593` — `sh()` now builds `cmd /C` under `cfg!(windows)` with per-platform payloads; rustfmt follow-up `0395aaef`. The green `0395aaef` run is the proof.
- **Artifacts:** `Linux binaries 47693608425` success 19:59:17Z. `Windows binaries 47693610918` went `queued` → **`in_progress`** on runner 23 once the CI windows job released the single slot (21:31Z). `windows-latest` still serves the `c1d806af` zip (`sha256:a2e24a12…63dc2a`, 17:28:41Z) — no `0395aaef` windows asset yet.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open:** guard needs both a green CI (now ✓) and the `0395aaef` windows zip (building). Nothing dispatched, nothing waited on — handle is the already-queued run. Checklist §5 header carries this run's evidence.
- **Next run:** read `Windows binaries 47693610918` once. If success, download the zip via API octet-stream, `sha256sum` vs the API digest, unzip and re-take §6's literal scan + `--version` + `cosign verify-blob` (windows identity), tick §6 and §7 box 1 on the new digests, then dispatch `release-cut.sh --timeout 300 --version 0.3.97` and end the run immediately.
- No [TRIAGE], nothing needs Jeremy.

## 13:07 PT 0.3.97 — CI `0395aaef` windows job still step 8/8 and advancing (81 min total, 33 min into step 8 of ~49); release-cut still gated; no dispatch, no wait

- **A0:** `origin/main` HEAD `9b294201` is docs-only — no run for that sha (paths-ignore intact). The run that matters is `CI 47693557661` on release sha `0395aaef…`: **`in_progress`** since 19:47:10Z (81 min); jobs `fmt + clippy` success (20:01:12Z), `secret-scan` success (19:59:18Z), `Build + unit tests (linux)` success (20:01:14→20:31:43Z). Only `Build + unit tests (windows, self-hosted)` running: step 7 `Build + test gpn-node (release)` success, step 8 `Build + test gpn-agent (release)` in progress since 20:34:10Z (33 min vs the 49 min observed on the last green windows job ⇒ expected ~21:23Z). Advancing, not stale ⇒ no cancel, no re-dispatch. `Linux binaries 47693608425` success 19:59:17Z; `Windows binaries 47693610918` **queued** behind it on runner 23's single slot.
- **Runners:** `GET /actions/runners` ⇒ 23 `DESKTOP-DPJR60M-build` online/busy=True, 21 `DESKTOP-USBUADL` **offline**/busy=False, 22 `openclawassist` online. `scripts/box1.sh 'hostname'` this run ⇒ `ssh rc=255` / `SOCKSv5 General SOCKS server failure` — box 1 outage unchanged (NEEDS-TRIAGE 378b), so §5's box-1-dependent items stay ticked `blocked` and row 378 cannot advance.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, correctly:** its guard needs a green `CI` for `0395aaef` **and** a windows zip from the same sha; `windows-latest` still serves the `c1d806af` zip and the windows build has not started. Dispatching now is a measured guaranteed abort ⇒ nothing dispatched.
- **Work done this run:** status read once + runner/box-1 attribution only; the linux half of §6/§7 was already re-taken on `0395aaef` at 12:1x PT, and no box can advance without the windows job concluding.
- **Next run:** read `CI 47693557661` and `Windows binaries 47693610918` once. If CI green and the windows zip reports 0.3.97/`0395aaef`, re-take the windows half of §6 + cosign on the new digest, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 12:47 PT 0.3.97 — CI `0395aaef` windows job on step 8/8 and advancing on runner 23 (`DESKTOP-DPJR60M-build`); release-cut still gated; no dispatch, no wait

- **A0:** `origin/main` HEAD `96c1221b` is docs-only — `GET /actions/runs?head_sha=96c1221b…` ⇒ **0 runs**, paths-ignore intact. The run that matters is `CI 47693557661` on release sha `0395aaef…`: **`in_progress`**, jobs `fmt + clippy` success (20:01:12Z), `secret-scan` success, `Build + unit tests (linux)` success (20:01:14→20:31:43Z). Only `Build + unit tests (windows, self-hosted)` running: job `146221462082`, started 19:47:46Z, step 7 `Build + test gpn-node (release)` **completed success** 20:34:10Z (45.5 min), step 8 `Build + test gpn-agent (release)` in progress since 20:34:10Z. Last green windows job took step 8 = 49 min ⇒ completion expected ~21:23Z. Advancing, not stale ⇒ no cancel.
- **Runner corrected in the record:** the windows CI job is on **runner 23 `DESKTOP-DPJR60M-build`** (`runner_name` from the API; `busy=True`), not box 1 — runner 21 `DESKTOP-USBUADL` is still `offline`. `scripts/box1.sh 'hostname'` this run ⇒ `ssh rc=255` / `SOCKSv5 General SOCKS server failure`, so box 1 remains a machine-level outage (NEEDS-TRIAGE 378b unchanged).
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, correctly:** its guard needs a green `CI` for `0395aaef` **and** a windows zip from the same sha; `windows-latest` still serves the old 264,205,050 B `gpn-windows.zip` (updated 17:29:24Z, the `c1d806af` pair) and `Windows binaries 47693610918` is `queued` behind the CI job on runner 23's single slot. Dispatching now is a measured guaranteed abort — nothing dispatched.
- **Work done this run:** status read + runner attribution only; no box could advance without the windows job concluding, and the linux half of §6/§7 was already re-taken on `0395aaef` at 12:1x PT.
- **Next run:** read `CI 47693557661` and `Windows binaries 47693610918` once. If CI green and the windows zip reports 0.3.97/`0395aaef`, re-take the windows half of §6 + cosign, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 12:1x PT 0.3.97 — `0395aaef` pair progressing (CI `in_progress`, all jobs green so far; windows binary build still queued); LINUX HALF of §6/§7 re-taken and verified on the new artifact; release-cut still gated

- **A0:** `origin/main` HEAD `844eab38` is docs-only (no CI run for it — paths-ignore intact). The run that matters is `CI 47693557661` on release sha `0395aaef…`: **`in_progress`**, 19:47Z start; `fmt + clippy` and `secret-scan` green, `Build + unit tests (windows, self-hosted)` running, `Build + unit tests (linux)` started 20:01Z. `Linux binaries 47693608425` **`success`** 19:59:17Z; `Windows binaries 47693610918` **`queued`** behind box 1's single-slot runner. No conclusion ⇒ no CI box to work, per A0; nothing red, run only 20 min old so no cancel.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, correctly.** Its guard needs a green CI for the stamped sha **and** a windows zip from the same sha; `windows-latest` still serves the `c1d806af` zip (`a2e24a12…`, 17:29Z). Dispatching is a measured guaranteed abort (`ABORT: no CI run for …`, exit 1 at step 3/6) — nothing dispatched.
- **Work done this run: linux half of the pair re-taken on `0395aaef`.** `linux-latest` fresh 19:59:05Z: `gpn-linux.tar.gz` 354,005,713 B `sha256 07c9c6ae…48fb229` == API digest; bundle 8,873 B `sha256 65eaf2fb…62378ce` == API digest (both fetched through the API octet-stream). Extracted: `gpn-node 0.3.97`; `gpn_node 0.3.97 (spec 55, 0395aaefb7cf047b8e23712af095b01d8c7dcc37)`. §6 scan: `reorg=` 1, `work ours=` 1, `gpn-forked` 2, `delta=` 3, `abandoned a request mid-flight` 2, `entry-no-provider-account` 1, `still rejecting pulls` 1, `more since the last notice` 2, `IsInputRedirected` 1, `defender exclusions skipped (no consent)` 1. `cosign verify-blob` with the `release-linux-selfhosted.yml` identity ⇒ `Verified OK`, exit 0. Evidence written inline in §7 box 2's notes.
- **Next run:** read `CI 47693557661` and `Windows binaries 47693610918` once. If CI green and the windows zip reports 0.3.97/`0395aaef`, re-take the windows half of §6 + cosign, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 11:46 PT 0.3.97 — CI `8921159` concluded FAILURE at `fmt + clippy` (rustfmt indent); fixed as `0395aaef`, superseded pair cancelled, fresh CI+build pair dispatched — run ended without waiting

- **A0 read the run to a conclusion.** `CI 47689939104` (sha `8921159`) = `failure` at job `fmt + clippy`: `cargo fmt --all -- --check` (working-directory `gpn-agent`) reported `Diff in .../gpn-agent/src/bin/gpn_diffusion_provider.rs:2460:` — the added watchdog test's `.expect_err("expected a failure")` continuation was indented with 8 spaces instead of 12.
- **Classification: OUR CODE (formatting only).** The three-watchdog-test fix from 11:11 introduced the mis-indent; nothing behavioural. The other jobs on that run: `secret-scan` green, windows build+test in progress, rest skipped by design.
- **Fix (`0395aaef`):** corrected the indent. Narrowest local check: `cargo fmt --all -- --check` in `gpn-agent` ⇒ `FMT_OK`, and in `gpn-node` ⇒ `NODE_FMT_OK`. One commit, one push.
- **New stamped sha ⇒ whole pair re-cut.** Cancelled the superseded `CI 47689939104` and `Windows binaries 47689953129` (both sha `89211593`, HTTP 202) to free box 1's single-slot runner. Dispatched fresh on `0395aaef`: `CI 1263` `47693557661`, `Linux binaries (self-hosted) 144` `47693608425`, `Windows binaries 250` `47693610918` (linux in_progress at 19:46Z, others queued).
- **Handles written into §7 box 2's notes; run ended per the dispatch rule (no polling).**
- **Next run:** read those three once. If green, re-take §6 scan + `--version` + §7 cosign on the new digests (both assets must self-report 0.3.97 with stamp `sha=0395aaef…`), then dispatch `release-cut.sh --timeout 300 --version 0.3.97`.
- No [TRIAGE], nothing needs Jeremy.

## 11:3x PT 0.3.97 — CI `8921159` in flight (20 min, all jobs green so far); LINUX HALF of §6/§7 re-taken and verified on the new artifact; windows build still queued ⇒ release-cut still gated

- **A0:** `origin/main` HEAD `7d800c3a` is docs-only (no CI run for it — paths-ignore intact). The run that matters is `CI 47689939104` on release sha `892115933a926453c10e6df79b2b4fe77136845c`: **`in_progress`**, 19:11Z start, 20 min in, nothing red, not stale (`Linux binaries 47689948386` `success`, `Unix binaries` skipped by design, `Windows binaries 47689953129` **`queued`** behind box 1's single-slot runner). No conclusion ⇒ no CI box to work, per A0.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, deliberately.** Its guard needs a green `CI` for the stamped sha **and** both assets carrying 0.3.97 from that same sha; windows-latest still serves the `c1d806af` zip (`a2e24a12…`, 17:29Z). Dispatching now is a measured guaranteed abort — nothing dispatched.
- **Work done this run: the linux half of the pair re-taken on `8921159`** (evidence inline in §7 box 2's notes). `linux-latest` fresh at 19:23:42Z: `gpn-linux.tar.gz` 354,013,237 B `sha256 ec148659…8865d` == API digest (downloaded through the octet-stream endpoint — without `Accept: application/octet-stream` the API hands back the asset's JSON metadata, 1,813 B, which is not a download); bundle `bcc98544…7933e` == API digest. Extracted: `gpn-node 0.3.97`; `gpn_node 0.3.97 (spec 55, 89211593…)`; embedded stamp `sha=892115933a926453c10e6df79b2b4fe77136845c`. §6 scan: `reorg=` 1, `work ours=` 1, `gpn-forked` 2, `delta=` 3, `abandoned a request mid-flight` 2, `entry-no-provider-account` 1, `still rejecting pulls` 1, `more since the last notice` 2, `IsInputRedirected` 1, `defender exclusions skipped (no consent)` 1. `cosign verify-blob` with the **`release-linux-selfhosted.yml`** identity ⇒ `Verified OK`, exit 0.
- **Correction recorded:** row 379's output literal is `more since the last notice`, not `suppressed` — `suppressed` is an identifier and correctly reads 0 in a release binary. The earlier note that counted it was auditing a constant name, which the checklist forbids.
- **Next run:** read `CI 47689939104` once (and `Windows binaries 47689953129`). If CI is green and the windows zip reports 0.3.97/`8921159`, re-take the windows half of §6 + cosign, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, and end the run.
- No [TRIAGE], nothing needs Jeremy.

## 11:11 PT 0.3.97 — CI c1d806af concluded FAILURE at its last step: 3 watchdog tests spawn `sh` on a Windows runner; fixed, pushed, pair + CI re-dispatched

- **A0 read the run to a conclusion.** `CI 47673345988` (sha `c1d806af`) = **failure**. Only red job: `Build + unit tests (windows, self-hosted)` (job `146163064671`), step 8 `Build + test gpn-agent (release)`: `test result: FAILED. 20 passed; 3 failed` — `watchdog_returns_output_on_success`, `watchdog_kills_a_hung_helper_and_flags_wedge`, `watchdog_reports_nonzero_exit_without_calling_it_a_wedge`, each panicking at `src\bin\gpn_diffusion_provider.rs:2422/2432/2448` with `spawn: program not found`. fmt+clippy, secret-scan and the linux job (69/69 steps) were green.
- **Classification: OUR TEST (environment portability).** The test module's `sh()` helper always spawned `sh -c`; a Windows runner has no `sh`. Not a code defect — the tests never ran on Windows before this job was put on box 1's runner.
- **Fix (`8921159`):** `sh()` uses `cmd /C` when `cfg!(windows)`; the three scripts get Windows equivalents (`ping -n 31 127.0.0.1 >nul` for `sleep 30`, `echo boom 1>&2 & exit 3` for the POSIX form). cfg(test) only.
- **Local check:** `cargo test --bin gpn_diffusion_provider` (gpn-agent) ⇒ **23 passed; 0 failed**, all three watchdog tests green. Cross-`cargo check` for `x86_64-pc-windows-msvc` is impossible on this host (`lib.exe` missing), and box 1 was unreachable over the tailnet this run (`ssh rc=255`, SOCKS failure) — so the Windows proof is the re-run CI job, which is dispatched.
- **Dispatched against `8921159` (handles in §7 box 2):** `CI 47689939104` in_progress; `Linux binaries (self-hosted) 47689948386` in_progress; `Windows binaries 47689953129` queued behind box 1's single-slot runner; `Unix binaries 47689950705` skipped by design.
- **First unticked box (§7 box 2 — `release-cut.sh`) still open.** Its guard needs a green CI run for the *stamped* sha and both assets from that same sha; the published pair is still `c1d806af` (red CI), so next run re-takes §6 + cosign on the `8921159` digests, then dispatches release-cut.
- No [TRIAGE], nothing needs Jeremy.

## 10:46 PT 0.3.97 — CI windows job still step 8/8, advancing (30 min in vs 49 min typical); release-cut stays gated, no cancel, no wait

- **A0:** `origin/main` HEAD `b09787a1` is docs-only (LOOP-LOG commit; no CI run for it, paths-ignore intact). Release sha is `c1d806af`.
- **Measured, not assumed:** `CI 47673345988` (`c1d806af`) still `in_progress`. Job `Build + unit tests (windows, self-hosted)` started 17:29:32Z (77 min in); step 7 `Build + test gpn-node (release)` completed **success**; step 8 `Build + test gpn-agent (release)` **in_progress** since ~18:16Z (30 min in). Last green windows job took step 8 = 49 min ⇒ completion expected ~19:05Z. `fmt + clippy`, `secret-scan`, `Build + unit tests (linux)` all green; macos/GPU/dep-audit skipped by design.
- **Not stale, not cancelled:** every step is advancing; the 90-minute stale rule targets a run that does not move, and cancelling would restart ~96 min of compiling on the single-slot box-1 runner.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open deliberately.** Its guard needs a green `CI` run for `c1d806af`; both asset halves are already verified on that digest (§6 + `--version` + cosign, 09:20/09:5x PT). Dispatching now is a measured guaranteed abort.
- **Next run:** read `CI 47673345988` once; if `success`, dispatch `release-cut.sh --timeout 300 --version 0.3.97`, write the handle in §7 box 2, end the run. If it fails, read the failing step's log line and classify.
- No [TRIAGE], nothing needs Jeremy.

## 10:2x PT 0.3.97 — CI windows job on step 8/8 and advancing; release-cut still gated, no cancel, no wait

- **A0:** `origin/main` HEAD `c10e761e` is docs-only (no CI run for it; paths-ignore intact). The release sha is `c1d806af`; its `CI 47673345988` is still `in_progress` (started 16:29:36Z, 2 h in).
- **Measured advancement, not a stall:** the only running job is `Build + unit tests (windows, self-hosted)` (job 146163064671, started 17:29:32Z). Step 7 `Build + test gpn-node (release)` is now **completed success**; step 8 `Build + test gpn-agent (release)` is **in_progress** — i.e. it advanced past where the 10:06 PT run saw it (step 7, 36 min in). The last green windows job took step 7 = 47 min and step 8 = 49 min, so step 8 landed ~18:16Z and completion is expected ~19:05Z. `fmt + clippy`, `secret-scan`, `Build + unit tests (linux)` are all green; macos/GPU/dep-audit jobs skipped by design.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open deliberately.** Its guard needs a green `CI` run for the stamped sha `c1d806af`; dispatching now is a measured guaranteed abort (`no CI run … refusing to sign an unverified build`, 08:2x PT exit 1). Both asset halves are already re-verified on the `c1d806af` digests (§6 scan + `--version` + cosign, 09:20/09:5x PT).
- **No cancel:** every step is advancing and the 90-minute stale rule targets runs that do not move; cancelling would restart ~96 min of compiling on a single-slot runner.
- **Next run:** read `CI 47673345988` once; if `success`, dispatch `release-cut.sh --timeout 300 --version 0.3.97`, write the handle in §7 box 2, end the run. If it fails, read the failing step's log line and classify it.
- No [TRIAGE], nothing needs Jeremy.

## 10:06 PT 0.3.97 — CI is progressing, not stalled; release-cut still waits on it (read once, no cancel, no wait)

- **A0:** `origin/main` HEAD `f0c41a75` is docs-only (no CI run for it; paths-ignore intact).
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, deliberately.** Its guard needs a green `CI` run for the stamped sha. `CI 47673345988` (`c1d806af`) is `in_progress` since 16:47Z: `fmt + clippy`, `secret-scan`, `Build + unit tests (linux)` green; only `Build + unit tests (windows, self-hosted)` is running — job started 17:29:32Z, step 7 `Build + test gpn-node (release)` at 17:30:27Z (36 min in), step 8 (`gpn-agent`) pending.
- **Measured, not assumed:** the last green windows job (`47558997608`, 2026-12-05) took step 7 = 47 min and step 8 = 49 min (job 1 h 38 m), so this run's ~2 h is the normal cost on the single-slot box-1 runner. The 90-minute stale-run rule targets runs that do not advance (it fired last time on a superseded ancestor, sha `105831da`); every step here is advancing, and cancelling would restart ~96 min of compiling. No cancel. Expected completion ~19:05Z.
- **Not dispatched:** running `release-cut.sh` now is a guaranteed abort (guard: `no CI run for a9621ad` / unverified build — measured 08:2x PT, exit 1 at step 3/6).
- **Next run:** read `CI 47673345988` once; if `success`, dispatch `release-cut.sh --timeout 300 --version 0.3.97`, write the handle in the box, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 09:5x PT 0.3.97 — Windows half of the re-cut verified on `c1d806af`; CI still finishing, release-cut waits on it

- **A0:** `origin/main` HEAD `f6249de6` is docs-only (no CI run for it, paths-ignore intact).
- **Work banked (§7 box 2 — Windows half re-taken):** `Windows binaries 47673365120` **success** 17:29:30Z. `windows-latest` now carries `gpn-windows.zip` 264,205,050 B `digest sha256:a2e24a12…63dc2a` (created 17:28:41Z) + bundle 8,705 B `sha256:e8f0a30c…f93365`; API octet-stream download reproduces both digests exactly. Extracted `gpn_node.exe` carries stamp `gpn-build-v1 version=0.3.97 sha=c1d806af17b83e4924d4cd95e39ad2cfcafc5a2b spec=55` and `User-Agent: gpn-node/0.3.97`. §6 scan on `gpn-node.exe`: `reorg=` 1, `work ours=` 1, `gpn-forked` 1, `delta=` 1, `abandoned a request mid-flight` 2. `cosign verify-blob` with the `release-windows.yml` identity on the re-downloaded zip ⇒ `Verified OK`, exit 0. Both halves of the pair are now `0.3.97` from `c1d806af`.
- **Not ticked:** `CI 47673345988` (sha `c1d806af`) is still `in_progress` — `fmt + clippy`, `secret-scan`, `Build + unit tests (linux)` green, `Build + unit tests (windows, self-hosted)` still running. `release-cut.sh`'s guard needs that run green before it will sign, so the box stays open (did not dispatch into a guaranteed abort). Runner `DESKTOP-DPJR60M-build` online/busy (that CI job).
- **Next run:** read `CI 47673345988` once; if `success`, dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle in the box, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 09:20 PT 0.3.97 — Linux half of the re-cut verified and banked; Windows build still running, run ended without waiting

- **A0:** `origin/main` HEAD `c8468fd7` is a docs commit (no CI, paths-ignore intact). Release pair for `c1d806af`: `Linux binaries 47673362847` **success** 16:41:52Z; `Windows binaries 47673365120` **in_progress** at step 11/24 `build node` (started 16:47Z); `CI 47673345988` still `queued` behind it on the single box-1 runner. All three are inside the 90-minute stale threshold, so per the dispatch rule: read once, do not wait.
- **Work banked (first unticked box, §7 box 2 — Linux half re-taken on the new digest):** `linux-latest` now carries `gpn-linux.tar.gz` 354,008,053 B `sha256:0e9418b508aa0da6280d50415de455a5637505f4bbfe81fd2ec010b19d115bf6` (created 16:38:51Z) + bundle 8,881 B `sha256:1de9da63…284aa0`; downloaded both via API octet-stream ⇒ `sha256sum` equals the API digests. `./gpn-node --version` ⇒ `gpn-node 0.3.97`; `./gpn_node --version` ⇒ `gpn_node 0.3.97 (spec 55, c1d806af17b8…)`; embedded stamp `gpn-build-v1 version=0.3.97 sha=c1d806af17b83e4924d4cd95e39ad2cfcafc5a2b spec=55`. §6 scan: `reorg=` 1, `work ours=` 1, `gpn-forked` 2, `delta=` 3, `abandoned a request mid-flight` 2. `cosign verify-blob` on the re-downloaded tarball with the **`release-linux-selfhosted.yml`** identity ⇒ `Verified OK`, exit 0.
- **Correction recorded in the checklist:** the earlier §5/§7 notes verified Linux with the `release-linux.yml` identity regexp. The actual signing workflow is `release-linux-selfhosted.yml`, which that regexp does not match (measured: cosign reported the real subject and rejected the old regexp). The `a9621ad6` Linux signature itself is fine — the named identity was wrong. Use the selfhosted name for Linux from now on.
- **Not ticked:** the box needs both assets at `0.3.97` from `c1d806af`, and `release-cut.sh` additionally needs a green `CI` run for the stamped sha (`47673345988` is still queued). `windows-latest` still holds the `a9621ad6` zip (264,205,160 B `54d4b04f…`).
- **Next run:** read `Windows binaries 47673365120` and `CI 47673345988` once; if green, re-take the Windows half of §6 + the cosign check on the new zip digest, then dispatch `release-cut.sh --timeout 300 --version 0.3.97` and end the run.
- No [TRIAGE], nothing needs Jeremy.

## 09:0x PT 0.3.97 — cleared a stale CI run that was blocking the re-cut; both release runs now progressing

- **A0/§7 state:** `origin/main` HEAD `e318798a` is docs-only (no CI, expected). The release pair for `c1d806af`: `CI 47673345988`, linux `47673362847` (success), windows `47673365120`.
- **The blocker, quoted:** `CI 47673345988` was `pending` with **0 jobs** and `windows 47673365120` `queued` ~17 min after dispatch. Cause: superseded `CI 47658197886` (sha `105831da`, an ancestor of `c1d806af`) was `in_progress` since 14:00 UTC (2h46m), its `Build + unit tests (windows, self-hosted)` job mid-build on `DESKTOP-DPJR60M-build` — holding both the `ci-refs/heads/main` concurrency group and the single-slot box-1 runner.
- **Class: environment (stale superseded run), our control.** `git merge-base --is-ancestor 105831da c1d806af` true ⇒ `105831da` is not the release sha; its build is not needed. Cancelled `47658197886` via the API (HTTP 202 → `completed cancelled`). Within 20 s `CI` went `queued` and `windows binaries` `in_progress` on box 1; `openclawassist` busy with CI.
- **Nothing ticked** (this box needs CI green + both assets at `0.3.97` from `c1d806af`, not yet in hand). Handle recorded in `docs/releases/0.3.97.md` §7 box 2. Next run: read `CI 47673345988` + build runs; if green, re-take §6 scan/`--version` and the cosign check on the new digests, then re-dispatch `release-cut.sh`.
## 08:3x PT release 0.3.97 — `release-cut.sh` correctly refused the guard-branch pair (no CI for `a9621ad6`); guard merged to main, both builds + CI re-dispatched at `c1d806af`

- **The failure, quoted:** `release-cut.sh --timeout 300 --version 0.3.97` (pid 2795737, log `/tmp/release-cut-0.3.97.log`) downloaded both assets (digests matched the API), inferred `version 0.3.97` from the bundle stamp, then at 3/6: `ABORT: no CI run for a9621ad; its nearest verified ancestor 05a5770 is 'completed:cancelled' -- refusing to sign an unverified build` → exit 1, lock released.
- **Class: our process (build provenance), not the script.** `a9621ad6` existed only on `release-guard/0.3.97-windows-deploy-isolation` (merge-base check against `origin/main` false); its only runs are the two workflow_dispatch builds, so the `CI`-workflow gate had nothing to verify. The guard branch carried real code main lacked (release-windows deploy-isolation `if:` gates + choco-3010; `scripts/box3-runner-setup.ps1`), so accepting it on a twin-tree argument would have shipped workflow code CI never saw — that is the gate working.
- **Fix:** merged the guard branch into `main` (merge commit `c1d806af`; `-X ours` keeps main's docs; `git diff --name-only a9621ad6 c1d806af` ⇒ only `docs/LOOP-LOG.md`, `docs/NEEDS-TRIAGE.md`, `docs/releases/0.3.97.md` — zero code files), pushed. Then dispatched at that main commit: `CI` **47673345988**, linux **47673362847**, windows **47673365120**.
- **Checklist:** §5 header now carries the RE-CUT block and the third dispatch record; §7 box 2 carries the abort + what the next run must do. The §7 box-1 cosign evidence stands for the `a9621ad6` bytes; the published pair will be `c1d806af` and §6/§7 box 1 must be re-taken on it.
- **Why the branch existed:** it was cut while main's CI was red/cancelled from the box-1 runner outage. The durable process change recorded in §5: merge to main FIRST, then build from main — a build from a branch can never be signed.
- **Next run:** read CI `47673345988` once; if green and both builds succeed at `c1d806af`, re-verify §6 + §7 box 1 on the new digests and re-run `release-cut.sh`. Windows build queues behind CI's windows job on box 3 (single slot) — that is contention, not a fault.
- No [TRIAGE], nothing needs Jeremy.

## 08:2x PT release 0.3.97 — both build runs green; §5/§6 re-verified on the final `a9621ad6` artifacts; §7 attestation box ticked and `release-cut.sh` dispatched

- **A0 CI:** no run exists for `main` HEAD `37943e8f` (docs-only commit — paths-ignore intact), nothing to read.
- **Builds:** windows `47658216864` completed **success** 14:44Z, linux `47658213776` completed **success** 14:35Z, both at `a9621ad6` (green on the fourth Windows attempt, after the reserved-name `aux` sparse-checkout fix).
- **§7 box 1 (first unticked) ticked with evidence:** re-downloaded both assets from the API octet-stream (15:47-15:48Z, after the runs finished) — `gpn-linux.tar.gz` 354,009,957 B `839c8ae7…b9a0bb2`, `gpn-windows.zip` 264,205,160 B `54d4b04f…283672`, both equal the release API digests; both `.bundle` files equal their API digests; `cosign verify-blob` (keyless, `release-linux.yml` / `release-windows.yml` identity, GitHub OIDC issuer) ⇒ `Verified OK`, exit 0 on both. `gh` is not installed here, so `gh attestation verify` was not run — cosign keyless is the shipped provenance path.
- **§7 box 2 dispatched:** `scripts/release-cut.sh --timeout 300 --version 0.3.97`, pid 2795737, log `/tmp/release-cut-0.3.97.log`; step 1 saw published 0.3.96 vs the new digests and started the (resumable) download. Run ended after dispatch per the rule.
- **Next run:** read the log tail once — exit 0 + published 0.3.97 ⇒ tick §7 box 2 with the manifest sha and continue §7b; non-zero ⇒ quote the failing line and fix.
- No [TRIAGE], nothing needs Jeremy.

## 08:1x PT 0.3.97 §6 `--version` box ticked on the Windows artifact (read by running it, not by grepping)

- A0 CI: `main` HEAD `428238e0` is docs-only ⇒ no run (expected). The re-dispatched code run
  `47658197886` (attempt 2, sha `105831da`) is **in_progress** — noted, not waited on.
- §6 box **TICKED**: `/tmp/gpn-win-0397.zip` sha256 `54d4b04f…283672` == the `windows-latest` API
  digest; its `gpn-node.exe` (`sha256 528a7a8d…f13701a`) `scp`'d to box 3 (box 1 unreachable over the
  tailnet this run), `Get-FileHash` on box 3 identical, `& gpn-node.exe --version` ⇒ **`0.3.97`**.
  Linux half was already `gpn-node 0.3.97` / `gpn_node 0.3.97 (spec 55, …)`.
- Next run: §7 first box — confirm §5's cosign `Verified OK` against the bytes `release-cut.sh` downloads,
  then `scripts/release-cut.sh --timeout 300` (dispatch + record the handle, do not wait).
- No blockers, no [TRIAGE].

## 07:5x PT 0.3.97 §6 string-scan box ticked on both `a9621ad6` artifacts; main CI red = runner shutdown, re-run dispatched

- A0 CI: `main` HEAD `9df2c690` is docs-only ⇒ no run (expected). Latest code sha `105831da` run 47658197886
  concluded **failure**, but the log shows `##[error]The runner has received a shutdown signal` at
  14:44:58Z — the release workflow's watchdog stopped the box-3 on-demand runner while the queued CI job
  was mid-step (`taking ownership of C:\Rust\git\checkouts`). Class: environment, not code. Fixed: started
  `gpnbuild-runner` on box 3 (`Runner.Listener` pid 6172 ⇒ `DESKTOP-DPJR60M-build online`) and re-dispatched
  the failed jobs (`POST /runs/47658197886/rerun-failed-jobs` ⇒ 201). Not waiting; next run checks the conclusion.
- §6 box **TICKED** (string scan, both platforms, re-taken against the final `a9621ad6` assets):
  linux tarball 354,009,957 B `sha256:839c8ae7…`, on-disk == API digest, `gpn_node 0.3.97 (spec 55, a9621ad6…)`;
  windows zip 264,205,160 B `sha256:54d4b04f…`, on-disk == API digest, embedded `gpn-build-v1 version=0.3.97
  sha=a9621ad6 spec=55`. Literals all present: `reorg=`/`work ours=`/`gpn-forked`/`delta=` (row 381),
  `entry-no-provider-account` (376), `suppressed` + `abandoned a request mid-flight` (379),
  `IsInputRedirected` + `defender exclusions skipped (no consent)` (377).
- Next run: §6 next box — binary `--version` check on the Windows zip, then §7 cut/publish.
- No blockers, no [TRIAGE].

## 07:2x PT 0.3.97 §5 verify-with-verifier box ticked — `cosign verify-blob` ⇒ `Verified OK` on the published zip

- A0 CI: no runs for `4a145202` (docs-only §5 commit — paths-ignore, expected). Noted, continued.
- §5 box **TICKED**: re-downloaded `gpn-windows.zip` (264,205,160 B, `sha256:54d4b04f…83672`) and
  `.bundle` from `windows-latest` via the API; on-disk sha256 == API `digest`. Ran the box's exact
  `cosign verify-blob --bundle … --certificate-identity-regexp '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-windows\.yml@.*$' --certificate-oidc-issuer https://token.actions.githubusercontent.com gpn-windows.zip` ⇒ **`Verified OK`**.
  Note: `releases.json` still serves 0.3.96 (manifest is written by `release-cut.sh` in §7), so the digest
  checked is the GitHub release asset digest that §7 will publish.
- Next run: §6 — re-scan the windows zip for the required literals (`reorg=`, `work ours=`, `gpn-forked`, …)
  and read the zip's `--version`, then §7 cut/publish.
- No blockers, no [TRIAGE].

## 07:0x PT 0.3.97 §5 attestation verified against the published digest — bundle → zip `Verified OK`

- A0 CI: no runs for `52bb15ed` (docs-only §5 commit — paths-ignore, expected). Noted, continued.
- §5 box **TICKED** (private-repo attestation path): `windows-latest` asset `gpn-windows.zip`
  264,205,160 B `sha256:54d4b04f…83672` (+ `.bundle` 9,797 B), downloaded via the API and hashed on disk
  — identical to the API digest. `cosign verify-blob --bundle gpn-windows.zip.bundle` with the
  `release-windows.yml@…` identity regexp and GitHub OIDC issuer ⇒ **`Verified OK`**.
  `attestations/sha256:` 404 is expected on a private user-owned repo.
- Next run: tick the §5 "verify with the verifier that matches the mechanism" box citing the same output,
  then §6 re-scan the windows zip for the required literals + `--version`, then §7 cut.
- No blockers, no [TRIAGE].

## 06:4x PT release 0.3.97 — BOTH artifacts published from one sha `a9621ad6`; §5 complete (10/10)

- A0 CI: the only *completed* `ci.yml` run on main was **47656273864 @ `b7f9e389` ⇒ failure**, at step 6
  (`Windows long paths + pre-checkout polkadot-sdk`, the `aux` DOS-name checkout). Superseded by the newer
  sparse-checkout fix `a9621ad6`; the fix itself is observed working on Windows in the release run below
  (step 10 ⇒ success). The `ci.yml` run for `105831da` (**47658197886**) is still `in_progress` — noted, not
  waited on, per A0.
- §5 Windows box **TICKED**: `release-windows.yml` run **47658216864 @ `a9621ad6`** ⇒ completed / success
  14:44Z, job `146109528011`, steps 9→11 build green, 22 keyless sign → 23 provenance gate → 24 publish green;
  deploy steps 14–18 `skipped` (box-3 runner, by design). `windows-latest` ⇒ `gpn-windows.zip`
  **264,205,160 B** `sha256:54d4b04f…83672` + `.bundle` 9,797 B (14:44:05Z).
- Linux box note updated: run **47658213776 @ `a9621ad6`** ⇒ success 14:35Z; `linux-latest` ⇒
  `gpn-linux.tar.gz` **354,009,957 B** `sha256:839c8ae7…9a0bb2` + `.bundle` (14:35:01Z). Same sha both platforms.
- §5 header now 10/10. Next run: §5 attestation-verify boxes, then §6 re-scan the new tarball, then §7 cut.
- No blockers, no [TRIAGE].

## 06:2x PT release 0.3.97 — Windows build PAST the `aux` failure (step 11); both platforms building at `a9621ad6`

- A0 CI: no run exists yet for `origin/main` HEAD `b715bda1` (docs-only loop-log commit — expected).
  The `ci.yml` run for `105831da` (sparse-checkout script) is **queued** (47658197886) — noted, not waited on.
- First unticked §5 box is the Windows artifact. Checked the two ordered runs **once** (no polling):
  - windows run **47658216864** @ `a9621ad6` — `in_progress`; **step 10 (pre-checkout polkadot-sdk) ⇒ success**
    (the `aux` reserved-name sparse-checkout fix works), now **step 11 build node** in progress.
  - linux run **47658213776** @ `a9621ad6` — `in_progress`; step 5 build (waits for build.lock) in progress.
- No box tickable until artifacts land. §6–§8 need them. No blockers, no [TRIAGE].

## 06:1x PT release 0.3.97 — both builds in flight at one sha `a9621ad6`; nothing tickable until artifacts land

- A0 CI: no run exists for `origin/main` HEAD `973c8b45` (docs-only commit — expected, paths-ignore).
- First unticked §5 box is the Windows artifact build. Both ordered runs were dispatched 14:00Z on
  `release-guard/0.3.97-windows-deploy-isolation` @ `a9621ad6`: windows run **47658216864**
  (`in_progress`, `deps` ⇒ **success** — the 3010 fix works; `build agent` in progress),
  linux run **47658213776** (`queued`). Per the dispatch rule: checked once, no waiting.
- §6–§10 remain unticked; they need the artifacts. No blockers, no [TRIAGE].

## 06:05 PT AUDIT — clean (no new faults; disk 31% free; known box-1 outage unchanged)

**Checked, with commands:**
- Disk first: `df -h /` ⇒ `/dev/sdb3 439G 280G **137G avail, 31% used**`. `free -h` ⇒ 25 GiB available, swap 1.9/2.0 GiB used. Load 3.85 (a `cargo test --release` is live — the 0.3.97 Linux re-cut — so no cleanup/target/restart permitted).
- Units: `systemctl --user list-units 'gpn*' --all` ⇒ 35 listed; all enabled units active. `gpn-node.service` is `disabled`/`inactive` (expected — the supervisor `gpn-fleet` runs the node; box supersedes the standalone unit). Timers all `waiting`.
- Ports: 9944, 8092, 8093, 8099, 11434 all **LISTEN**. `:8092/v1/models` ⇒ deepseek-r1:7b, llama3.2:1b, qwen2.5:0.5b, qwen2.5:7b (http 200). `:8093/status` ⇒ address set, 6 capabilities, `disk_free_pct 31`. `:8099` http 200, ollama http 200.
- Chain: `system_version` ⇒ **0.3.96**; `chain_getHeader` 0x67704 → 0x67705 (+1 in 6 s); `system_health` ⇒ `peers 1, isSyncing false`; `system_peers` ⇒ 1 AUTHORITY peer at bestNumber 423684.
- Update ledger `~/.gpn/update/update-attempts.json`: last entry **0.3.96 confirmed** (release d25c069…, attempts 1); 0.3.91→0.3.96 all `confirmed`, no failures. `journalctl --user -u gpn-update` shows clean hourly `Finished` with one 0.3.96 confirm on 12-05 14:27.
- `journalctl --user -u gpn-fleet -n 300` ⇒ 300 lines, **0** matches for panic/Reason:/restart loop/pruning/update fail/taskkill/error/fatal.
- Release loop cron `feff1358…`: most recent runs `status ok`, dispatching 0.3.97 Windows+Linux at one sha (a9621ad6) per the 06:0x entry — healthy, in flight.
- Release record consistency: site `releases.json` version **0.3.96**, GPN-LIST/INDEX latest complete **0.3.96** with `archive/0.3.96.md` present, running node **0.3.96** ⇒ all three agree. 0.3.97 is unpublished-in-flight (has `0.3.97.md`, correctly no INDEX row yet).

**Not a new fault / carried:**
- **Box 1 (`DESKTOP-USBUADL`) still offline** — `scripts/box1.sh` ⇒ `ssh rc=255` / SOCKSv5 "General SOCKS server failure", twice. This is the machine-level outage already diagnosed in **NEEDS-TRIAGE row 378b** (Rx=0 since 02:20Z reboot; no software path from here; owner decision pending on box-1-at-screen vs box-3 runner). Not re-filed.
- **peers<2 alarms (through 14:01Z)** — expected symptom of the same two-node-fleet box-1 outage; chain is importing normally (~200–250 blocks/h observed). Clears when box 1 returns.

**Disk — top five consumers (measured every run):**
1. `~/.cache/huggingface/hub` **53 G** — models (XTTS-v2, sd/sdxl/LTX); never delete.
2. `~/.ci-cache` **54 G** — build cache; owner says keep; 15,929 files >7 d but cache is hot (release building).
3. `~/.openclaw/workspace/shared` **15 G** — data; keep.
4. `~/ollama` **8.1 G** — served weights; keep.
5. `/tmp` **3.7 G** — no directories >3 d old found (clean).
Also: `~/.openclaw` 17 G total (`agents/main/sessions` 456 M, `cron/runs` 35 M, `plugin-runtime-deps` 1.5 G).

**Did:** nothing destructive — release build in flight, so no cleanup/restart was either needed (31% free, above the 25%/20% triggers) or permitted. **Remaining:** box-1 return (row 378b), 0.3.97 publish (release loop). No [TRIAGE] added — the only open decision (box-1 vs box-3 runner) is already open in NEEDS-TRIAGE.

## 06:0x PT release 0.3.97 — Windows build failed a third time at step 10: git cannot create 'aux' on Windows; fixed with a sparse checkout and both platforms re-dispatched at `a9621ad6`

- **Failure, quoted:** run `47656315785` (`4ec6ee5d`) built the agent green (15m49s), then step 10:
  `fatal: cannot create directory at 'polkadot/node/test-sim/src/aux': Invalid argument` → `prepare-polkadot-sdk-checkout: git checkout da5c966 failed (rc=128)`.
- **Class: our workflow + the OS.** `aux` is a DOS device name. `core.protectNTFS=false` and `core.longpaths=true` do not help; the refusal comes from Windows' name parsing.
- **Investigated on box 3 (not guessed):** creating the directory through the `\\?\` prefix works and files inside read/write normally — but git still stats/mkdirs the normal path and dies, so pre-creation is not a fix. A **no-cone sparse checkout** excluding `polkadot/node/test-sim/src/aux/` does work: checkout rc 0, `git diff --quiet HEAD` rc 0, and `cargo fetch` in a crate depending on `frame-benchmarking` rc 0. Only one reserved segment exists in the whole polkadot-sdk tree (checked with `git ls-tree`).
- **Fix `a9621ad6`:** `scripts/prepare-polkadot-sdk-checkout.ps1` computes reserved-name directories from the tree, configures `sparse-checkout init --no-cone` with `!` exclusions before the git-CLI checkout, and makes stale-checkout removal reserved-name aware. pwsh 7 parse OK, pure ASCII, full script exercised end-to-end on box 3 ⇒ `OK: cargo fetch rc=0 after pre-checkout`.
- **Re-dispatched, same sha on both** (guard branch `release-guard/0.3.97-windows-deploy-isolation`): linux **47658213776**, windows **47658216864** at `a9621ad6`. Box-3 runner restarted (`gpnbuild-runner`), watchdog re-targeted to `RUN=47658216864`. Linux at `4ec6ee5d` (47656318469) had completed success but is re-cut for sha parity.
- **Checklist:** §5 header now `a9621ad6`; windows box carries all three failures and the fix; same-SHA box lists the new pair.
- Run ended after dispatch, per the rule. Next run: read `47658216864` + `47658213776` once; if green, tick §5 and start §6.
- No [TRIAGE], nothing needs Jeremy.

## 05:45 PT release 0.3.97 — both build runs still in flight at `4ec6ee5d`; checked once, no action

- **CI (A0):** no run exists for `main` HEAD `02b522b9` (docs-only commit — paths-ignore intact), so nothing to read.
- **§5 windows box (first unticked):** `GET /actions/runs/47656315785` ⇒ `in_progress` on `DESKTOP-DPJR60M-build` (job `windows`, sign/provenance/publish steps still pending); linux twin `47656318469` ⇒ `in_progress` on `openclawassist`, at the packaging/provenance steps. Both dispatched 13:40Z, ~5 min old — inside the normal 40–75 min build window.
- **Action:** none. Dispatch rule: the handle is already recorded in §5; no re-dispatch while a run is healthy and young. Neither box can be ticked from a status of `in_progress`.
- **Next run:** read both run ids once; if windows is green, complete §5's `--version`/scan/attestation boxes and start §6's Windows half against the published zip.
- No [TRIAGE], nothing needs Jeremy.

## 05:40 PT release 0.3.97 — second Windows failure found and fixed (cold-cache checkout, not the machine); both platforms re-dispatched at `4ec6ee5d`

- **Failure, quoted:** run `47654398657` (`c2364f3b`) built the agent **green in 15m49s**, then died at step 10 `pre-checkout polkadot-sdk via git CLI`:
  `error: failed to get \`frame-benchmarking\` as a dependency of package \`pallet-gpu-pow v0.3.97\`` → `cannot checkout to invalid path 'polkadot/node/test-sim/src/aux/availability_store.rs'; class=Checkout (20)` → `prepare-polkadot-sdk-checkout: cargo fetch failed (rc=101) in gpn-node`.
- **Class: our workflow.** `aux` is a Windows reserved device name, so cargo's libgit2 cannot check the polkadot-sdk tree out; `scripts/prepare-polkadot-sdk-checkout.ps1` exists for exactly this, but it ran `cargo fetch` first and threw on its rc — so it only ever worked on a machine whose cargo cache was already warm. On the fresh box-3 runner it could never run.
- **Fix (`4ec6ee5d`):** the script tolerates the expected cold-cache fetch failure, does the git-CLI checkout + `.cargo-ok` (longpaths, protectNTFS=false), then **re-runs `cargo fetch` and requires rc=0** — a real network/cache fault still fails. pwsh 7.4.6 parse OK, ASCII clean. Pushed to `main` and the guard branch.
- **Re-dispatched, same sha on both:** linux **47656318469**, windows **47656315785** at `4ec6ee5d` (13:40Z). The linux run at `c2364f3b` (`47654405568`) had already completed **success** in 18 min, but was re-cut so both artifacts share one sha (§5 box). Box-3 runner restarted (`Runner.Listener` pid 5548); watchdog re-targeted to `RUN=47656315785`.
- **Checklist:** §5 windows box carries both failures and the fix; "same SHA" box updated to the `4ec6ee5d` pair. §5 still 9/10 — the artifacts are the missing half.
- **Also:** committed the incident timer's uncommitted triage row (13:31Z peers alarm) to `main` with the annotation that it is the box-1 outage, expected, no new work — the timer writes uncommitted and a hard reset would have destroyed it.
- Run ended after dispatch, per the rule. Next run: read `47656315785` and `47656318469` once; if green, verify assets and continue §5/§6.
- No [TRIAGE], nothing needs Jeremy.

## 09:27 PT 0.3.97 — nothing new to bank: Windows re-cut build is mid-flight (step 11/24), run ended per the dispatch rule

- **A0:** `origin/main` HEAD `3446845f` is docs-only ⇒ no CI run for it (paths-ignore intact). Release pair for `c1d806af`: `Linux binaries 47673362847` **success** (16:41:52Z, half already banked at 09:20), `Windows binaries 47673365120` **in_progress** — steps 1–10 green (setup, checkout, pwsh 7, encoding guard, deps, refresh path, rust, build agent, pre-checkout polkadot-sdk), **step 11 `build node` started 17:01:49Z** (25 min elapsed, 57 min since job start 16:47:10Z), steps 12–24 pending. `CI 47673345988` still `queued` (0 jobs) behind it on the single-slot runner — contention, not a fault.
- **Nothing ticked.** The next unticked box (§7 box 2, `release-cut.sh`) needs the `c1d806af` Windows zip in `windows-latest` **and** a green `CI` run for the stamped sha; neither exists yet, and no box above it can be advanced without them. Box-1-dependent §5 items remain ticked `blocked` (runner 21 `DESKTOP-USBUADL` offline, checked again this run: `status=offline busy=false`), handover still in `docs/NEEDS-TRIAGE.md` §378b.
- **Batch rule respected:** row 382 is `NEW`; nothing new is bundled while 0.3.97 is in flight.
- **Not in the 90-minute window** (57 min since job start), so no cancel/re-dispatch — a re-dispatch would restart a 40-min build for nothing.
- **Next run:** read `Windows binaries 47673365120` + `CI 47673345988` once. Both green ⇒ download the zip via API octet-stream, `sha256sum` vs the API digest, unzip and re-take §6's literal scan + `--version` + `cosign verify-blob` with the `release-windows.yml` identity, tick §6 and §7 box 1 on the new digests, then dispatch `release-cut.sh --timeout 300 --version 0.3.97` and end the run immediately.
- No [TRIAGE], nothing needs Jeremy.
## 12:26 PT 0.3.97 — `0395aaef` pair still building (CI `in_progress` 39 min, advancing; windows binary build `queued` behind box 1's single-slot runner); release-cut still gated — nothing dispatchable

- **A0:** `origin/main` HEAD `fe4fb47c` is docs-only (no CI run for it — paths-ignore intact). `CI 47693557661` on release sha `0395aaef…` = **`in_progress`**, 19:47:46Z start (39 min, not stale): `fmt + clippy` + `secret-scan` green; windows job at step 7 `Build + test gpn-node (release)` (in_progress), linux job at step 8 `Test gpn_update CLI`. `Linux binaries 47693608425` **`success`** 19:59:17Z; `Windows binaries 47693610918` **`queued`**. No conclusion ⇒ no CI box to work, per A0.
- **Runners healthy for the queue:** `DESKTOP-DPJR60M-build` (id 23) online/busy=True (running the CI windows job); `openclawassist` (22) online/busy=True; `DESKTOP-USBUADL` (21) offline/idle (unused). The queued windows build will start when the CI windows job frees the single-slot runner.
- **First unticked box (§7 box 2 — `release-cut.sh`) stays open, correctly.** Guard needs green CI for `0395aaef` **and** a windows zip from that sha; `windows-latest` still serves the `c1d806af` zip. Dispatching is a guaranteed abort — nothing dispatched.
- **No work product this run beyond the re-check:** linux half already re-taken on `0395aaef` at 12:1x (evidence in §7 box 2's notes); windows half cannot be taken until the zip is rebuilt.
- **Next run:** read `CI 47693557661` + `Windows binaries 47693610918` once. If CI green and the windows zip reports 0.3.97/`0395aaef`, re-take the windows half of §6 + cosign, then dispatch `release-cut.sh --timeout 300 --version 0.3.97`, record the handle, end the run.
- No [TRIAGE], nothing needs Jeremy.

## 12:58 PT 0.3.100 — Windows release build running (24 min in); dispatch-and-end, nothing to wait on

- **A0 (CI on origin/main HEAD `d7b95bfa`):** no run exists for that SHA (docs-only commit — `ci.yml` paths-ignore), expected. The nearest CI run `47901621966` (`febb6a87`) is `in_progress`, not this HEAD; noted, not blocked on.
- **§5 windows box (run `47901781432`, tag `build/febb6a8756a2`):** `in_progress`, its Windows job `started_at 20:35:21Z` — 24 min of build at 20:59Z (the 19:38Z run start was queue time). **Not stale** (<90 min of actual build), so left running: dispatch-and-end per the loop rule. `DESKTOP-DPJR60M-build` busy=True on it; `DESKTOP-USBUADL` back online+busy (box 1 recovered).
- **Next run:** re-read the handle, tick once `gpn-windows.zip` is green and `updated_at` > 19:38:51Z with sha256 from the release asset (§5). Then §6 verify-artifact.
- No [TRIAGE], nothing needs Jeremy.
