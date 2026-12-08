## 13:08 PT 0.3.103 §5 — linux asset published (run success); windows build 30 min in; row-321 re-measured on box 3

- **A0 CI**: HEAD `94ded068` is docs-only ⇒ no run (expected). Release code SHA CI `48125215696`
  already `success` (20:28:51Z).
- **Linux binaries run `48155524419` on `6cf925e0` ⇒ completed success 20:49:11Z**; `linux-latest`
  now carries `gpn-linux.tar.gz` 355,582,551 B (20:49:03Z) + `.bundle` 8,881 B (20:49:06Z). §5 linux
  box ticked with that evidence.
- **Windows binaries run `48155528381`** on the same SHA: `in_progress` (created 20:35:34Z, 30 min at
  check), steps 1–10 green, step 11 `build node` running. Within the 40–75 min cold-build budget ⇒
  no cancel, no re-dispatch. Handle recorded in the checklist box; run ended without polling.
- **§5 per-item Windows evidence box ticked** — collected over SSH on **box 3** (`scripts/box3.sh`),
  zero dispatches for item evidence. Box 1 remains unreachable (ssh rc=255, SOCKSv5 failure).
- **§5 second-miner box ticked** — row-321 re-measure 13:01 PT on box 3 (`gpn-node.exe 0.3.102`):
  `POST :8099/api/secondary` with an alephium card ⇒ `C:\Users\iqneg\.gpn\secondary-status.json`
  `state: "mining"`, pid 5352, lolMiner child pid 9560 at intensity 30 %; off switch ⇒ `cards: []`,
  lolMiner count 0, node still 0.3.102. Box left clean. (Note: the status file lives under the
  *node user's* profile `C:\Users\iqneg\.gpn\`, not `C:\gpn\state\` — the old path in earlier
  checklists was wrong for this box.)
- **Next run**: read run `48155528381` once; `success` ⇒ tick the windows box + same-SHA box, then §6
  artifact scan/`--version`, §5 attestation checks, §7 cut. `failure` ⇒ quote the failing step.
- No new [TRIAGE]; `389-lease-liveness` remains the open owner question.



- **A0 CI**: HEAD `6cf925e0` is docs-only ⇒ no run (expected). Release code SHA `594fc4ec` → CI
  `48125215696` **completed success** 20:28:51Z (windows self-hosted job incl. `Build + test gpn-agent
  (release)` passed).
- **§5 box 1 ticked** on that CI gate (box 1 still unreachable; the box's own note names this gate as
  the equivalent). **§5 box 2 ticked**: exactly one dispatch per workflow, same SHA.
- **Dispatched** on `main`/`6cf925e0`: Linux binaries `48155524419`, Windows binaries `48155528381`
  (20:35:33Z / 20:35:34Z). Runners: openclawassist online/idle, DESKTOP-DPJR60M-build online/idle.
- **Run ended immediately** per the dispatch-and-end rule — next run reads those run ids and ticks §5
  build boxes (§6 verify, §7 cut) as their conclusions land.
- No new [TRIAGE]; `389-lease-liveness` remains the open owner question.

## 12:1x PT 0.3.103 §5 — CI windows job CONFIRMED ALIVE (rustc burning CPU on box 3); not cancelled, no dispatch

- **A0 CI**: HEAD `eb5b8ee5` (audit 12:04 PT) is docs-only ⇒ `total_count: 0` (expected, no wait).
  Release code SHA `594fc4ec` → `CI 48125215696` **in_progress**, created 18:01:23Z ⇒ **133 min**;
  `fmt + clippy` ✅, `secret-scan` ✅, `Build + unit tests (linux)` ✅ 19:20:02Z (36/36 steps),
  `Build + unit tests (windows, self-hosted)` → step 7 `Build + test gpn-node (release)` ✅ 19:33:41Z
  (44 min), step 8 `Build + test gpn-agent (release)` in_progress since 19:33:41Z (~41 min).
- **Staleness measured, not assumed** (the >90-min cancel rule requires proof, and cancelling would
  throw away a finished 44-min node build): over SSH to box 3 (`DESKTOP-DPJR60M`) —
  `cargo` pid 15356 (started 11:59:38 local), `rustc` pid 5476 CPU **5.30s → 20.38s in 15 s**, a
  third `rustc` pid 15504 spawned mid-probe, `Win32_Processor.LoadPercentage 44`. Runner API:
  `DESKTOP-DPJR60M-build online busy=True`. **Actively compiling ⇒ NOT stale ⇒ cancel deliberately not
  applied.**
- **Nothing dispatched**: both single-slot Windows venues are accounted for (box 3 owns the CI job;
  box 1 offline, `DESKTOP-USBUADL offline`, ssh rc 255). A release dispatch now would queue a duplicate
  behind the same SHA's in-flight job — the 0.3.102 precedent is one dispatch per version.
- **No box ticked** (§5 box 1 gate is this job's conclusion). No new [TRIAGE]; `389-lease-liveness`
  remains the open owner question.
- **Next run**: re-read `48125215696`. `success` ⇒ tick §5 box 1 citing both release builds, dispatch
  `release-linux-selfhosted` + `release-windows` **once each on `main`**, record the run ids, END.
  `failure` ⇒ quote the failing line, classify, fix, push once. If the agent step is still on the same
  step **and** its rustc CPU has stopped advancing, then it is stale — cancel and dispatch fresh.

## 12:04 PT AUDIT — fixed 1 (disk), needs-attention (box1 offline) — every-6h run

**Disk (measured first, per brief):** `/` 90% used, 45G free at start — below the 20% target, above the 10% fault. Cleaned the §3b/§3c safe list:
- `~/gpn-loop/gpn-agent/target/debug` 12G + `~/gpn-loop/gpn-node/target/debug` 17G deleted (cargo/rustc both empty; local Linux runner idle; CI was on the Windows runner). Release targets **not touched**.
- `/tmp/rel102` (1.6G re-downloadable Linux+Windows release tarballs, no open handles) deleted.
- **Result: 45G → 75G free (90% → 83% used).** Freed 30G. Still <20% free by design: the remaining top consumers are owner-protected — `~/.ci-cache` **121G**, `~/.cache/huggingface` **53G**, `~/.gpn/models` **16G**, `~/ollama/models` 2.6G. Not deleting per owner rule 2026-11-20.

**Hidden space (§3c, every run):** top five — `~/.ci-cache` 121G, `~/.cache/huggingface` 53G, `~/.gpn` 24G (models 16G, node 2.3G, update 2.0G), `~/gpn-loop` 54G (now 25G after debug prune; `gpn-agent/target/release` 13G + `gpn-node/target/release` 11G kept), `~/.openclaw` 17G (workspace 15G incl. `shared/artifacts` 15G data). `state/bin-snapshots` empty (0). Sessions >30d: **225 files / 210M** — reported, not deleted (owner decision).

**Runtime:** all enabled gpn user units active (`gpn-fleet`, `gpn-accesspoint`, `gpn-diffusion`, `gpn-explorer`, `gpn-faucet`, `gpn-finetune`, `gpn-fleet-directive`, `gpn-oracle`, `gpn-provider`, `gpn-provider-heartbeat`). `gpn-node.service` disabled by design (fleet supervises the node). No enabled-but-dead unit.

**Chain:** `system_chain` "GPN Public Testnet", `system_version` **0.3.102**, `system_health` peers **2**, `chain_getHeader` #434493→#434504 advancing during the audit. Ports: 9944 (405=up), 8092 /v1/models returns 4 models, 8093 (404=up), 8099 (200), 11434 (200). GPU RTX 4060 1.6G/8G, 0% util. Mem available 22G. Load 0.9.

**Logs:** `gpn-fleet` last 300 lines — 0 panics / 0 `Reason:` bans / 0 pruning-mode errors / 0 taskkill; idle 2 peers, proposing blocks. `update-attempts.json` last entry **0.3.102 confirmed, attempts 1, reason ""**. `gpn-update` unit ran clean at 12:03. Release-loop cron `feff1358` last run **ok**, 64s.

**Release record:** latest published **0.3.102** — site `releases.json` = 0.3.102, `docs/releases/archive/0.3.102.md` present, `INDEX.md` has 0.3.102, running node 0.3.102. **Consistent.** `0.3.103.md` exists as an unreleased draft (release loop §5 in flight, CI `48125215696` still building the Windows job) — not a fault, not touched.

**NEEDS-ATTENTION — box 1 offline:** `desktop-usbuadl` (100.105.22.111) shows `offline, tx 13024 rx 0` in `tailscale status`; `box1.sh` ⇒ ssh rc=255, `SOCKSv5 error: General SOCKS server failure`. The machine is down/disconnected, not a local fault (proxy :1055 healthy, box 3 reachable). Its GitHub runner `DESKTOP-USBUADL` is offline as a consequence. No software-side fix here — the box must be powered/brought back onto the tailnet. Cross-referenced in the release loop's §5 gate; release has a venue on `DESKTOP-DPJR60M-build`, so this does not block publishing.

**Remaining:** box 1 offline (owner/hardware); disk 17% free — fine for now, but `~/gpn-loop` debug targets will regrow on the next local build (release targets kept).
## 11:5x PT 0.3.103 §5 — CI windows job still building (gpn-node green, gpn-agent 21 min in); not stale, not cancelled

- **A0 CI**: HEAD `e784c48` is docs-only (`LOOP-LOG`), `total_count: 0` (expected). Release code SHA `594fc4ec` → `CI 48125215696` still **in_progress** (created 18:01:23Z ⇒ 113 min). Job detail: `fmt + clippy` ✅ 18:49Z, `secret-scan` ✅ 18:50Z, `Build + unit tests (linux)` ✅ 19:20:02Z (28 min); `Build + unit tests (windows, self-hosted)` in_progress — step 7 `Build + test gpn-node (release)` **completed success 19:33:41Z** (44 min), step 8 `Build + test gpn-agent (release)` **started 19:33:41Z**, running 21 min. **Actively progressing ⇒ not a stale run; the >90-min cancel is deliberately not applied** (would discard a finished node build + in-flight agent build).
- **§5 box 1 (prebuild gate) still open**: box 1 is unreachable — `~/.openclaw/workspace/scripts/box1.sh` ⇒ ssh rc=255 after 2 attempts, `SOCKSv5 error: General SOCKS server failure`; runner `DESKTOP-USBUADL` remains **offline**. Gate is therefore the CI windows job on `DESKTOP-DPJR60M-build` (runner 23, `busy: true`, holds the `Windows` label) for the same SHA — still in progress.
- **Nothing dispatched**: a release dispatch now would queue a duplicate build behind the single-slot box-3 runner that is already building this SHA.
- **Next run**: read `48125215696`. `success` ⇒ tick §5 box 1 citing the windows job (node+agent release builds green), then dispatch `release-linux-selfhosted` + `release-windows` **once each on `main`**, record run ids, END. `failure` ⇒ quote the failing line, classify, fix, push once.

## 11:3x PT 0.3.103 §5 — CI windows job alive at 95 min (step 7 finished 19:33:41Z); not cancelled, no dispatch yet

- **A0 CI**: HEAD `2af1dc02` is docs-only (`LOOP-LOG`), no run expected/needed. Release code SHA `594fc4ec` → `CI 48125215696` still `in_progress` (created 18:01:23Z ⇒ 95 min, past the 90-min mark) — **but not stale**: job detail shows `Build + test gpn-node (release)` completed `success` at 19:33:41Z after 44 min, and `Build + test gpn-agent (release)` started the same second. `Build + unit tests (linux)` 36/36 success; `fmt + clippy`, `secret-scan` success. Cancelling now would throw away 95 min of build and require another full run, so the 90-min cancel is deliberately NOT applied — recorded with evidence instead.
- **Environment**: box 1 unreachable (`scripts/box1.sh` ⇒ ssh rc=255; `100.105.22.111:22` and `23.241.109.255:22` both *General SOCKS server failure*), its runner `DESKTOP-USBUADL` **offline**. Proxy is healthy (`tailscale-userspace.service` active, `:1055` listening; box 3 `100.110.139.101:22` reachable). The §5 windows release still has a venue — `release-windows.yml` is `runs-on: [self-hosted, Windows]` and `DESKTOP-DPJR60M-build` carries that label (busy with this CI run).
- **§5 not started**: gate = CI windows job `success` (box-1 local prebuild impossible tonight, noted in the checklist). Both single-slot runners are otherwise occupied, so a dispatch now would only queue behind the same SHA's job.
- **Next run**: read `48125215696`. `success` ⇒ tick the §5 prebuild gate citing the windows job, then dispatch `release-linux-selfhosted` + `release-windows` **once each on `main`** (never a sha ref), record both run ids in the boxes, END. `failure` ⇒ quote the failing line, classify, fix, push once.

## 11:14 PT 0.3.103 §5 — CI build of the release SHA still in progress (73 min), noted not waited

- **A0 CI**: `git fetch` + reset to `e596fa28` (docs: §4 ticks). `head_sha=e596fa28…` ⇒ `total_count: 0` (docs-only, expected). Release code SHA `594fc4ec` → `CI 48125215696` **in_progress**, created 18:01:23Z, `updated_at 18:51:50Z` ⇒ **73 min** at 19:14Z. Jobs: `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` in_progress (step 8/34 `Test gpn_update CLI`), `Build + unit tests (windows, self-hosted)` in_progress (step 7/17 `Build + test gpn-node (release)`).
- **§5 Build**: this is a build/publish box, and the run is under the 90-min ceiling ⇒ no cancel, no dispatch (a second dispatch would queue a duplicate build behind the same single-slot runners). The CI windows job IS the §5 prebuild gate, so §5 box 1 stays open until it concludes `success`.
- **Next run** (or any run after 19:31Z): still `in_progress` past 90 min ⇒ cancel 48125215696 and dispatch fresh, recording why. `success` ⇒ tick the prebuild gate, dispatch `release-linux-selfhosted` + `release-windows` once each on `main`, record the run ids, END. `failure` ⇒ quote the failing line, fix, push once. No decision needed.

## 10:5x PT 0.3.103 §4 — CI-observed / docs-SHA / batch boxes ticked (4/4); §5 waits on the CI build of the release SHA

- **A0 CI**: `git fetch` + reset to `1967fa68` (docs: §4 paths-ignore tick). `actions/runs?head_sha=1967fa68…` ⇒ `total_count: 0` (docs-only, expected). The release code SHA `594fc4ec` has `CI 48125215696` **in_progress** (~55 min, `updated_at 18:51:50Z`); jobs `fmt + clippy` and `secret-scan` **success**, `Build + unit tests (linux)` and `(windows, self-hosted)` **in_progress**. Not cancelled (under 90 min), not dispatched yet.
- **§4 Push — all four boxes DONE (4/4)**: box 2 (one docs commit — this run's ticks + this log ship together), box 3 (CI observed-not-waited — run 48125215696 noted), box 4 (docs-SHA `1967fa68` ⇒ total_count 0; code SHA has a run). Box 1 was ticked last run.
- **§5 not started by design**: the §5 prebuild gate is the CI `Build + unit tests (windows, self-hosted)` job on box 1 **for this exact SHA** (`prebuild-windows.ps1` still can't run standalone — 0.3.102 §5 note: it wants a root `Cargo.toml` and exits 2). That job is `in_progress`, and both single-slot runners are busy building the same SHA (CI), so a release dispatch now would only queue a duplicate build behind it. Per the 0.3.102 precedent (one dispatch per version, gate = CI windows job): **no dispatch until the CI job is `success`**.
- **Next run**: read `48125215696`'s conclusion — `success` ⇒ tick the §5 prebuild gate with the windows-job proof, then dispatch `release-linux-selfhosted` + `release-windows` **once each on `main`** (a sha ref 422s), record both run ids as handles, and END (do not wait inside them). `failure` ⇒ read the failing job log, quote the line, fix, push once. No decision needed.

## 10:3x PT 0.3.103 §4 — `paths-ignore` verified (box 1/4)

- **A0 CI**: `git fetch` + reset to `0f0ee9c5` (docs: §3 ticks). `actions/runs?head_sha=0f0ee9c5…` ⇒ `total_count: 0` (docs-only, expected). The code SHA `594fc4ec` has `CI 48125215696` **pending** — noted, not waited on (A0).
- **§4 box 1 ticked**: last three docs-only SHAs `0f0ee9c5` / `2b0d7693` / `abfa2fa2` ⇒ `total_count: 0` each; the code SHAs around them each have 1 run (`594fc4ec`→48125215696, `27f0cce2`→1, `18d91d54`→48119693447). `ci.yml` `paths-ignore` still works.
- Stopped after the box; §4 boxes 2–4 and §5 (dispatch the two release workflows) are next. No decision needed.

## 10:1x PT 0.3.103 §3 — bump/lockstep/seed parity ticked (all four boxes)

- **A0 CI**: `git fetch` + reset to `594fc4e` (`row 400: derive holder_supports_lease…`). `actions/runs?head_sha=594fc4e…` ⇒ `CI 48125215696`, **pending** (created 18:01Z, 13 min old). Not a build/publish box and well under 90 min, so per A0 noted and not waited on / not cancelled.
- **§3 Bump and record — done and ticked (4/4)**: `Cargo.toml` 0.3.103, `network.json` `latest_version` 0.3.103 (commit `7201fe8f`); CHANGELOG `## [0.3.103] - 2026-12-08` at line 11, 0 `_TODO_`; `/usr/bin/python3 scripts/bump-version.py --check` ⇒ `lockstep: 16 manifest(s) and 15 lockfile entr(ies) agree`, exit 0; `/usr/bin/python3 scripts/tests/test-seed-parity.py` ⇒ `seed parity: PASSED (7/7 files match)`, exit 0.
- **§3b** was already fully ticked in earlier runs (rows 397 blocked-owner, 398/399/400 done). Next box is **§5 Build both platforms** — dispatch the two release workflows, which the next run takes (dispatch-and-end, no waiting).
- Stopped after §3; §4 push boxes stay open (the code-SHA CI conclusion is still `pending`).

## 09:5x–10:0x PT 0.3.103 box 4 — row 400 wired, `HolderWithoutLease` is reachable

- **A0 CI**: `git fetch` + reset to `2b0d7693`; check-runs on that sha ⇒ `Workers Builds: gpn-coin completed success`. Nothing to act on.
- **Box 4 = row 400, done for real**: the seal gate was calling `decide_with(…, None)`, so the `HolderWithoutLease` branch
  could never fire in a shipped binary — measured today the head block's digest is a bare 32-byte author from box 2 (0.3.99),
  i.e. exactly the case the branch exists for, while the chain runs at ~110 blocks/h (above the 60/h floor).
  - Lease-aware nodes now stamp `author32 || b"gpnlease"` (40 B) in the pre-runtime digest (`lease_digest_payload`, applied at
    the single `start_mining_worker` call site); the gate reads the parent's digest via `lease_view_from_digests` and passes the
    derived value through. 32 B ⇒ `Some(false)`, 40 B + marker ⇒ `Some(true)`, any other shape ⇒ `None` (no takeover on a
    shape we do not understand). No runtime change, no spec bump — `GpnPowAuthor::find_author` reads `data[..32]` and the author
    is the head of the new payload.
  - Evidence: `cargo test --release -p gpn-node --bin gpn-node -- seal_slot` ⇒ **15 passed** incl.
    `a_real_header_wires_the_lease_support_value_into_the_gate` (real `Header` → `as_pre_runtime()` → `decide_with`:
    lease-aware holder ⇒ `Follow`, pre-lease holder ⇒ `Takeover{HolderWithoutLease}`, plus an inline control showing the old
    hard-coded `None` leaves the branch dead); full bin suite ⇒ **368 passed / 0 failed / 3 ignored**; `cargo fmt --all -- --check`
    exit 0; `cargo clippy --release --workspace --all-targets` with CI's allow-list and `-D warnings` ⇒ Finished.
- **Residual, named**: takeover is deterministic (only the lower-sorted account takes over), so if the pre-lease holder is the
  *lowest* account nothing changes for it — that case still needs box 2 stopped or upgraded (row 397 / triage `389-lease-liveness`).
  The live half of row 400 rides §9's deploy of 0.3.103.
- Stopped after the box; §3 (bump record) and §4 (push) are next.

## 09:5x PT 0.3.103 box 3 — row 399 fixed (a successful apply no longer prints `FAILED: start GPN-Node`)

- **A0 CI**: `git fetch` + reset to `abfa2fa2` (docs/checklist commit) ⇒ `actions/runs?head_sha=abfa2fa2…` = `total_count: 0`, as expected for a docs SHA. `18d91d54` (row-398 code) has `CI 48119693447` queued and `7201fe8f` `CI 48112116550` in progress — noted, not waited on (A0 rule).
- **Box 3 = row 399, code done**: `Start-NodeAfterStop` gained `-AcceptVersion` + `Get-RunningNodeVersion` — when a `gpn*` tree survives the stop grace, the wrapper reads `system_version` from it and, if it matches the version just installed, logs `start not needed (after apply): the replacement is already running - pid <pid> answers RPC with <version>` and succeeds instead of printing `FAILED: start GPN-Node`.  A tree on a *different* version is still refused, with both versions named. Tests F/G added to `test-update-start-after-stop.ps1` (24/24 PASS); five sibling update suites PASS; install.ps1 parse ok. Live proof rides the first 0.3.103 apply on box 3.
- Stopped after the box; §3b box 4 (400) is next.

## 09:4x PT [TRIAGE] 0.3.103 box 2 — row 398 fixed (lease deferral no longer reads as a GPU fault); row 397 blocked on `389-lease-liveness` again

- **A0 CI**: `git fetch` + reset to `7201fe8f`; `actions/runs?head_sha=7201fe8f…` ⇒ `CI 48112116550`, `in_progress`
  (the version-bump commit — a code change, so a run is expected). Not waited on; worked the checklist instead.
- **Box 1 = row 397**: `blocked — owner decision`, ticked with the reason. The code half shipped in 0.3.102 and is live on both
  authorities, but measured 07:0x PT the chain still runs at **110.6 blocks/h** (window 433190–433289, mean gap 32.6 s, 20/20
  authors `8afdd4ed…` = box 2 on 0.3.99, `ejected: true`). ≥200/h with box 2 still up needs either that box stopped
  (`142.129.54.88:30334`, household NAT — unreachable from here) or takeover from a node that ignores the lease (forks every
  height until it is gone). **[TRIAGE] `389-lease-liveness` is open in `docs/NEEDS-TRIAGE.md` (options A–D, recommend D: stop
  box 2), raised 06:1xZ, still unanswered** — this is the second release the same box has been blocked on, so it is called out
  rather than silently re-ticked.
- **Box 2 = row 398, done for real (`18d91d54`)**: the sealer heartbeat sat *before* the slot decision, so a node deferring to
  another author's lease still fed its template to `SealWatch` and printed `NO batch returned in the last 20.0s — the GPU is not
  completing work` while `nvidia-smi` read 0 % / 210 MHz (measured 01:56–02:11 PT). Now the slot decision runs first and
  `watch_template_for(may_seal_here, fp)` hands the heartbeat a template only when this node may seal, so a held height emits the
  existing `[slot] … not sealing this height` line and no sealer beat. Same bug class found in the CPU fallback: `break` on a hold
  ended the CPU miner thread for good — now `continue`.
- **Evidence**: `cargo test -p gpn-node --bin gpn-node seal_watch_tests` ⇒ 12 passed incl. the new
  `a_lease_deferral_never_reports_the_gpu_as_failing` (unguarded feed reproduces the exact line, guarded feed silent over 2 min);
  full bin suite ⇒ 365 passed / 0 failed / 3 ignored; `cargo fmt --all -- --check` exit 0; clippy with CI's allow-list and
  `-D warnings` clean (a bare `-D warnings` fails on the pre-existing FRAME `let_unit_value` lint in `pallet-gpn-liveness`, which
  CI explicitly allows).
- Pushed once, `7201fe8f..18d91d54`. Stopped after the box; §3b boxes 3 (399) and 4 (400) are next.

## 09:0x PT opened 0.3.103 — five-fix batch (397, 398, 399, 400 bundled)

- **A0 CI**: `git fetch` + reset to `04ef89e4`; `actions/runs?head_sha=04ef89e4…` ⇒ `total_count: 0` — the HEAD is
  the docs-only loop-log/row-392 commit, `paths-ignore` working, nothing to act on.
- **No IN-PROGRESS row** (`grep -E '^\| [0-9]+ \| IN-PROGRESS'` ⇒ none) and 0.3.102 is published/archived/filed, so
  this run is the bundle step (§C), and the batch rule (§0f) is now satisfied: five `NEW` rows were waiting.
- **0.3.103 opened** (`scripts/bump-version.py patch` → 16 manifests + 15 lockfile entries + `network.json`
  latest_version; `CHANGELOG.md` section written; `docs/releases/0.3.103.md` generated ⇒ 4 in-progress, 8 blocked).
- **Bundled 397, 398, 399, 400** (state `NEW` → `IN-PROGRESS`, "BUNDLED 0.3.103" note in the evidence cell):
  397 lease takeover (live half still needs the `389-lease-liveness` decision), 398 sealer watchdog under a
  lease deferral, 399 Windows wrapper reporting FAILED for a successful update, 400 `holder_supports_lease` never
  computed (`service.rs:4062` passes `None`, so `HolderWithoutLease` was dead code in every shipped build).
- **Row 397's table row was malformed** (state cell `NEW`, item cell literally `IN-PROGRESS`, description in the
  evidence column — left by the previous run's IN-PROGRESS→NEW correction). Repaired to `| 397 | IN-PROGRESS | text | evidence |`
  so the generated §3b box carries the title instead of the word "IN-PROGRESS".
- **392 deliberately NOT bundled**: it is website work that deploys on push to `main`; its fix shipped in `d0cda696` and it
  closes on the weekly `scripts/sitemap-index-status.py` (28-day Search Console window). A node restart buys it nothing.
- Not a critical cut: the `slow_chain` alarms filed 06:56–07:06Z are the open `389-lease-liveness` question (box 2, 0.3.99,
  unreachable, sets ~110 blocks/h), and the durable half of that answer is row 400, which is now queued.
- Stopped after generating the checklist (§C.3). Next run works §3b box 1 (row 397).

## 08:5x PT row 392 — "thin content" was the wrong diagnosis; five docs pages were orphaned (2 inbound links each)

- **A0 CI**: `git fetch` + reset to `f6902a2a`; `actions/runs?head_sha=f6902a2a…` ⇒ `total_count: 0` — docs-only
  close-out commit, `paths-ignore` working, nothing to act on.
- **No open release**: `docs/releases/archive/0.3.102.md` is fully ticked + archived, `INDEX.md` has the row, so there
  are no checklist boxes to work. Rows 392 and 397 were stale `IN-PROGRESS` (their bundle is published); both corrected
  to `NEW` with the reason in the evidence column.
- **Worked the first such row, 392 (SEO, zero-impression sitemap URLs)** — and found the recorded premise wrong:
  `docs/updates.html` is **9,099 words** and is still `Discovered - currently not indexed`, while `docs/wallet.html` is
  **1,028 words** and is indexed. Content depth is not the differentiator. Internal links are: counting resolved inbound
  internal links across all 32 site pages, every indexed page has **≥8** (`run-a-node` 27, `wallet` 25, `docs/index` 15,
  `downloads` 12) and each of the five unindexed docs pages had exactly **2**.
- **Fix shipped** (`d0cda696`): `## Related` clusters added to `docs/wallet.md`, `docs/run-a-node.md`,
  `docs/GPN-TECHNICAL-OVERVIEW.md`, `docs/downloads.md`, cross-links between the five orphans, and a `Related docs` nav
  on `ai.html`, `ai-inference.html`, `gpu-mining.html`, `earn-with-gpu.html`; site regenerated with
  `build-site-docs.py --date 2026-12-08`. Inbound after: `provider-address-and-models` 2→11, `second-coin-mining` 2→9,
  `updates` 2→5, `node-gui-and-idle` 2→5, `solana-staking` 2→3. All 9 `website/tests/*.test.js` PASS.
- **Live check**: `https://gpncoin.ai/docs/solana-staking` now serves `<h2 id="related">` and `/gpu-mining` serves the
  `Related docs` nav (Cloudflare Git deploy, ~2 min after push).
- **Still open on 392**: the acceptance is a 28-day Search Console window — closed by the weekly
  `scripts/sitemap-index-status.py` (exit 1 while any sitemap URL is unindexed). No decision needed from Jeremy.
- Not touched this run: rows 398/399/400 (NEW code defects, 3 of the 5 the batch rule wants before the next version).

## 08:2x PT 0.3.102 closed out — peers held, timing recorded, filed, row 396 COMPLETE

- **A0 CI**: no workflow run for `HEAD 0f48bb03` (docs-only checklist commit — `paths-ignore` working). The
  only in-flight run (`CI 48075734953`, `f7256ddd`) is for another SHA; not blocking.
- **§10.2 peers**: `system_health` on `:9944` polled 6× at 60 s spacing (08:15:10→08:20:10 PT) ⇒ `peers: 2,
  isSyncing: false` every sample; zero `Reason:`/ban lines in `journalctl --user` over 60 min; zero
  `gpn-isolated`/`gpn-forked` lines in `gpn-fleet` over 90 min and no such file in `~/.gpn`. Ticked.
- **§10b timing**: `release-timing.py 0.3.102 --json docs/releases/timing/0.3.102.json` + `timing/0.3.102.md`;
  57/63 boxes at generation, 6h19m to the §10 tick, slowest single step **2h40m** = §5 local prebuild on
  box 1 (a machine wait — shortened only by a warm target dir or reusing runner artifacts, not by process).
- **§0b filing**: checklist moved to `docs/releases/archive/0.3.102.md`; `INDEX.md` row added (391, 392, 396, 397).
- **Row 396 ⇒ COMPLETE 0.3.102 (2026-12-08)**: the 0.3.102 binary re-derived the wrapper from the bundle on box 3
  (`wrapper: re-derived from the bundle (exit 0, …)`, marker 1⇒0, `--prepare` ×2) and `--prepare` staged 264.6 MB
  with the node never stopped (pid 16760 throughout).
- Rows 392 and 397 remain IN-PROGRESS with blocked reasons in §3b: 392's acceptance is a 28-day Search Console
  window (content work; 20/26 sitemap URLs already indexed); 397's live half is the open owner decision
  `389-lease-liveness` (`[TRIAGE]`, NEEDS-TRIAGE.md) — box 2 (ejected, 0.3.99, unreachable) sets the pace at ~110/h.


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

## 15:5x UTC 0.3.102 §10 first box ticked — row 396's wrapper refresh observed on box 3

- **A0 CI**: no workflow run for `HEAD c8057796` (docs-only checklist commit, `paths-ignore` working) — nothing to act on.
- **Worked the first unticked box, §10.1 "the change observed on a real machine".** Only observable change in
  this bundle is row 396 (391 = no defect, 392 = content/28-day, 397 = blocked — owner). Re-derived over SSH on
  box 3 with the published 0.3.102 binary: `update.log` 06:03:06 `check: current 0.3.101` → 06:11:35 `apply:
  installed 0.3.102` → 06:12:37 `CONFIRMED: 0.3.102 is running … after 0 s` → 07:02:57 `check: current 0.3.102`;
  wrapper `LastWriteTime` 2026-12-08 06:24:19, `ROW396-STALE-MARKER` 1 ⇒ 0, `--prepare` ×2; box 3 `system_version`
  ⇒ `0.3.102`. Ticked with that evidence inline.
- Remaining in 0.3.102: §10.2 (peers/bans), §10.3 (mark rows), §10b (timing), §0b filing. No blockers new this run.

## 07:4x PT 0.3.102 §7c non-canary unattended-update box ticked (box 3, live log)

- **A0 CI**: no workflow run exists for `HEAD f28bd62d` — docs-only (loop-log/checklist) commit, `paths-ignore`
  working; nothing to act on.
- **Worked §7c's last open box: "a non-canary node now updates unattended".** Box 3 (non-canary Windows,
  `C:\gpn`) over SSH, `C:\gpn\update.log`, today 06:03–06:12 PT: `06:03:06 check: latest 0.3.102` →
  `-> update available: 0.3.102` → `06:03:41 prepare: staged 0.3.102 … the node was NOT stopped` →
  `06:11:35 apply: installed 0.3.102` / `current -> versions/0.3.102 previous: 0.3.101` →
  `06:12:37 CONFIRMED: 0.3.102 is running (rpc http://127.0.0.1:9944) after 0 s`, and the 07:02 cycle reports
  `current 0.3.102 -> up to date`. **No `HELD here` line** — the canary gate opened and the node installed by
  itself. Ticked with that evidence inline.
- Note on the same cycle: `FAILED: start GPN-Node (exit 1)` printed one second *before* the CONFIRMED — the node
  was already up on 0.3.102, so it is a wrapper reporting defect, not a failed update. Already filed as row 399
  (NEW); not fixed here, per one-box-per-run.
- **Remaining open boxes in 0.3.102**: §10 prove-behaviour (2), §10b timing (2), §0b filing (2). No new
  [TRIAGE] this run; `389-lease-liveness` / row 397 owner question remains open.
- **Next run**: §10 prove-behaviour (row 391 runtime alignment / chain pace on a real machine), then §10b, then
  file to `archive/0.3.102.md` + INDEX row.

## 07:20 PT 0.3.102 §5 attestation-ordering box ticked with run 48064938768 step evidence

- **A0 CI**: no workflow run exists for `HEAD a62a9020` — docs-only (checklist) commit, `paths-ignore` working; the only check-run is Cloudflare "Workers Builds" `success`. Nothing to act on.
- **Worked the first open §5 box: "attestation step runs BEFORE publish".** Repo is `visibility: private`, so the cosign path applies. `release-windows.yml` step order is (20) Check attestation availability → (22) Sign keyless → (23) Provenance gate (no `if:`, throws on missing/<200 B bundle or non-zero `cosign verify-blob`) → (24) publish. Observed in run **48064938768** job `windows`: 20 `success`, 21 skipped (public path), 22 `success`, 23 `success`, 24 `success`. Ticked with that evidence.
- **Remaining open boxes**: §7c non-canary unattended update, §10 prove-behaviour (2), §10b timing, §0b filing. No [TRIAGE] raised this run.
- **Next run**: §7c (non-canary unattended update), then §10/§10b, then file to archive + INDEX.
## 07:05 PT [TRIAGE] 0.3.102 row 397 box ticked `blocked — owner decision`; row 400 filed (dead takeover fast path)

- **A0 CI**: no workflow run exists for `HEAD 96469a38` — docs/audit commit, `paths-ignore` working; nothing to act on.
- **Worked the first open §3b box: 397 (lease holder sets the chain pace).** Both live authorities are on
  0.3.102 (`system_version` here ⇒ `0.3.102`; box 3's node 0.3.102), and `:8092/providers` lists three
  providers: two 0.3.102 (`c6eaae63`, `ejected: false`) and box 2 at **0.3.99** (`ce7b6e48`, `ejected: true`,
  `operator: out of service (denylist)`). Sampled every 5th block over heights 433190–433289 ⇒ **20/20
  authored by `8afdd4ed…` (box 2)**; both 0.3.102 nodes log `[slot] … the lease is held by 0x8afdd4ed…; not
  sealing this height` at every height. Last 100 imported blocks: mean gap 32.6 s, median 23.5 s, max 176 s
  ⇒ **110.6 blocks/h** (26/100 gaps >45 s), against the ≥200/h acceptance.
- **Ticked 397 `blocked — owner decision`** in `docs/releases/0.3.102.md` §3b with that evidence so the release
  can file; row 397 stays IN-PROGRESS in GPN-LIST.
- **Filed row 400 (NEW)**: the `holder_supports_lease == false` takeover branch is dead code — `service.rs:4062`
  passes `None` because nothing computes holder lease support, so a pre-lease holder is only escaped by the
  60/h floor, which a 110/h holder never trips. This is why 0.3.102 cannot reach row 397's done-when.
- **[TRIAGE]** `389-lease-liveness` updated in `docs/NEEDS-TRIAGE.md` with today's numbers: the only path to
  ≥200/h without perpetual forks is stopping box 2 (an owner machine behind a household NAT the loop cannot
  reach); alternatives are accepting ~110/h or `GPN_SEAL_LEASE=0` (forks return). Recommendation: stop/suspend
  box 2's node; if it stays up, wire the fast path and accept healable forks.
- **Next run**: read the triage answer; then §5 attestation-ordering box, then §7c/§9/§10/§10b and §0b filing.

## 06:29 PT 0.3.102 box 396 proven live on box 3 (wrapper re-derived by the binary); row 399 filed

- **A0 CI**: no workflow run exists for `HEAD c527ecda` — it is the docs/audit commit, `paths-ignore`
  working as designed; nothing to act on.
- **Working the first open §3b box, 396 (wrapper never refreshed on a self-updating Windows box).**
  The 06:11 PT self-update on box 3 was applied by the box's *pre-396* `C:\gpn\bin\gpn_update.exe`,
  so `update.log` rightly had no `wrapper:` line. Ran the 0.3.102 binary by hand with a scratch state
  (`--state-dir C:\gpn\data\update-row396 --target-dir C:\gpn-row396\bin`, `versions`/`current`
  junctions onto the real staged trees so the 264 MB asset was reused) after appending a
  `# ROW396-STALE-MARKER` to `C:\gpn\update-and-restart.ps1`:
  `wrapper: re-derived from the bundle (exit 0, installer reported the wrapper)`; wrapper mtime
  06:18:29 → 06:24:19, 61,333 B, marker 1 ⇒ 0, `--prepare` count 2, `GPN-Update` still runs it.
  Second clause: `gpn_update --prepare` staged 264.6 MB in 40 s with the node never stopped
  (`pid=16760` unchanged, height 0x69c4e → 0x69c4f). Live node untouched at 0.3.102 throughout;
  scratch dirs and junctions removed, `versions\0.3.101/0.3.102` + `current` intact.
- **Ticked**: `docs/releases/0.3.102.md` §3b box 396 (evidence inline) and §9's "per-item Windows
  evidence over SSH" box (same evidence, no runner dispatch).
- **Filed row 399 (NEW)**: box 3's real 06:11 update printed `FAILED: start GPN-Node` (with
  `start refused … gpn processes are still present after 60 s`) while the node was up on 0.3.102 —
  `confirm: rpc port 9944 is already held by 0.3.102 (pid 16760)` one second later. 8 min down,
  success reported as failure.
- **Next run**: §3b box 397 (lease-holder pacing) — live half needs both authorities on 0.3.102;
  cadence floor ≥200/h with the slow box still up. Baseline recorded in the checklist.

## 06:07 PT AUDIT — fixed 1 (disk), chain slow (known 389-liveness), no unit down

**Units** — `systemctl --user list-units 'gpn*' --all` + `list-unit-files | grep gpn`: every enabled
service is `active (running)` (accesspoint, diffusion, explorer, faucet, finetune, fleet-directive,
fleet, oracle, provider-heartbeat, provider); all 12 timers `waiting/running`; `gpn-node.service`
disabled+dead by design (gpn-fleet runs the node). No enabled-but-dead unit, nothing to restart.

**Ports** — 9944/8092/8093/8099/11434 all connect. `:8092/v1/models` serves 3 models;
`:8099` ⇒ HTTP 200; `:11434/api/tags` ⇒ qwen2.5:14b etc.; `:8093/status` ⇒ `version 0.3.102`,
`git_sha c6eaae63…`, `peers 1`, `disk_free_pct 23`.

**Chain** — `chain_getHeader` 06:05:24 ⇒ `0x69c29` (433193), 06:06:24 ⇒ `0x69c2c` (433196): +3
blocks/min, advancing. `system_health` ⇒ `{"peers":1,"isSyncing":false}`; `system_version` ⇒
`0.3.102`. Rate over the last hour is 25–27 blocks/h (`ALARM-2026-12-08T07:0xZ … per_hour 25.4`),
below the 48/h floor: the known 389-lease-liveness cause, not a new fault.

**Known-defect lines still present** (row 398, expected on a lease-deferring node; not new):
`[slot] height 433197: the lease is held by 0x8afdd4ed… (parent author); not sealing this height`
paired with `sealer: still searching template 0xce716886… after 60.0s (0 nonce window(s) searched,
NO batch returned …)`.

**Logs** — `journalctl --user -u gpn-fleet -n 300` ⇒ 300 lines, 0 matching
panic|Reason:|Incompatible pruning|update fail|taskkill|error. `gpn-provider -n 200`: one transient
`[assign] pull failed (attempt 1)` at 05:50:21Z to :8092, then `startup adoption … 0 non-terminal`
after its 05:51 restart — recovered, no repeat. `gpn-accesspoint -n 200`: no errors, only the
`[ap] handlers=7/512 … stuck=0` beat. Updater: `~/.gpn/update/update-attempts.json` last entry
`version 0.3.102, outcome confirmed, attempts 1, reason ""`. Release loop cron
`feff1358…`: last run `status ok`, published 0.3.102, next run scheduled.

**DISK — measured first, cleaned (free was 23 % < 25 % → clean immediately)**
- before: `/dev/sdb3 439G 315G 102G 76%`; after: `439G 314G 104G 76%` (+2.0 G, 23 % → 24 %).
- removed (all `lsof +D` clean, all older than 12 h):
  `/tmp/w101` 782 M (Dec 7 18:59, stale verification copy of the 0.3.101 assets),
  `/tmp/a101` 443 M (Dec 7 19:18, same for 0.3.100),
  `/tmp/row388` 57 M (Dec 7 20:58 scratch), `/tmp/gpn-linux.tar.gz.bundle` 12 K (Dec 7 21:37).
- kept: `/tmp/rel102` 1.6 G — today's 0.3.102 verification tree, 25 min old (< 12 h) and the
  release assets are still being read by the publish path.
- **Deliberately not touched:** `~/.ci-cache` 62 G (gpn-agent-target 46 G + gpn-node-target 17 G,
  owner decision 2026-11-20: keep, report growth), `~/.cache/huggingface` 53 G, `~/ollama` 8.1 G,
  `~/.gpn` 24 G.

**Top five consumers (hidden space included)**
`~/.ci-cache` 62 G (agent-target 46 G, node-target 17 G, win-target 12 M) · `~/.cache` 54 G
(huggingface 53 G + release-cut 592 M) · `~/.gpn` 24 G · `~/.openclaw` 17 G (workspace 15 G,
plugin-runtime-deps 1.5 G, agents/main/sessions 493 M) · `~/ollama` 8.1 G. `/tmp` now 1.8 G.
Reclaimable-but-blocked this run: `~/gpn-loop/gpn-node/target/debug` 17 G and
`gpn-agent/target/debug` 12 G — a `cargo test --release` is live (pid 277779, runner work tree),
so the "no cargo/rustc running" precondition fails; deferred to the next audit after it finishes.
`~/.openclaw/agents/*/sessions`: 225 `.jsonl` older than 30 d (493 M total) — reported, not deleted
(owner decision). `state/bin-snapshots` is 0 B.

**Resources** — load 2.65/2.63/2.17 on 31 Gi (available 22 Gi), swap 1.9 G/2.0 G used,
GPU 3120/8188 MiB, 0 % util.

**Release record** — site `releases.json version 0.3.102` == running node `0.3.102` == network.json.
`docs/releases/0.3.102.md` exists, but **`docs/releases/archive/0.3.102.md` and the INDEX.md row do
not yet exist** — that is the filing step the loop does when the checklist closes (0.3.102 is 50/63,
§10 behaviour open), so it is in-flight, not a defect. `grep -c 'COMPLETE 0.3.102' GPN-LIST.md` = 0,
consistent with the unfinished checklist.

**Box 1** — `scripts/box1.sh` ⇒ `ssh rc=255` (SOCKSv5 general failure, 2 attempts); GitHub runners:
`DESKTOP-DPJR60M-build online busy=True`, `openclawassist online busy=True`, `DESKTOP-USBUADL offline`.
Unchanged from 378b's note; runner-watch is firing as designed.

**Alarm-noise check** — `journalctl --user -u gpn-incident-alarm --since today` shows the last
alarms 30–50 min apart (01:23, 02:02, 02:35, 02:52, 03:02 PT), and a two-run probe through
`evaluate()` at +70 s raises nothing on the persisted `fired` map — the per-minute repeats of
yesterday 23:0xZ predate `b81633ee`/`8e91835f` and are not recurring. 06:04:56 run: `peers=1
height=433193 jobs_seen=369` → `ok: no incident conditions`.

**Remains** — 389-lease-liveness needs the owner's pick (queue already carries it); chain pace stays
~26 blocks/h until row 397/398 ship in a release; ~29 G of debug targets wait for the CI run to end.

## 05:5x PT 0.3.102 PUBLISHED + deployed to canary; checklist 50/63

- **A0 (CI):** HEAD was docs-only ⇒ no CI run (expected, paths-ignore).
- **§5 Windows build:** run **48064938768** concluded `success` 13:36:00Z; `windows-latest` serves
  `gpn-windows.zip` 264,584,624 B + `.bundle`. Both release runs on `c6eaae63` ⇒ §5 boxes ticked.
- **§5 attestation:** private repo ⇒ cosign path. `cosign verify-blob` ⇒ `Verified OK` on both the
  published windows zip (`d7ff1c23…`) and linux tarball. Boxes ticked.
- **§6 scan + version:** row-397 literals (`not sealing this height`, `taking the lease`, `does not
  implement the lease; taking it`) present in `gpn-node`; row-396 `wrapper: re-derived from the
  bundle` present in `gpn_update`; `gpn-node --version` = `gpn_update --version` = 0.3.102.
- **§7 PUBLISHED:** `release-cut.sh --version 0.3.102 --yes` ⇒ exit 0; mirrored to `crewlyllc/gpn_coin`,
  signed manifest (key 78015fab…), commit `1e7cc356`, live 0.3.102, stranger check green.
  `network.json latest_version=0.3.102`; releases.json serves 0.3.102 twice 10 s apart.
- **§7b surfaces:** site==GitHub==binary all 0.3.102; `download.html` dynamic; run-a-node/downloads
  stamps updated to 0.3.102 @ block 433,182. Capability box n/a (no user-facing feature this bundle).
- **§7c canary:** canary node (openclawassist) self-updated to 0.3.102 (`confirm: process=up rpc=yes
  22s version=0.3.102`); sent a channel chat (job 1796737964866, provider 5ENqSp…, Completed);
  `canary-auto.sh` published proof commit `c500f83e`; live canary.json serves 0.3.102.
- **§8 stranger:** `--verify-published` ⇒ **PASS** (both assets anonymous, sha256/size match).
- **§9 deploy:** node self-updated, running process reports 0.3.102, previous version 0.3.101
  retained, node never down. Boxes ticked.
- **Owed (NOT ticked):** §10 behaviour — row 397 done-when needs the SECOND live authority on 0.3.102
  and a measured rate ≥200 blocks/h; §5 per-item Windows SSH evidence for row 396 (needs a Windows
  0.3.102 apply); §7c non-canary unattended update. §0b filing + §10b timing after §10 closes.
- Committed docs `f7256ddd`. TOTAL 50/63.
## 05:2x PT linux artifact landed; windows release build still in flight

- **A0 (CI):** HEAD `7480794d` is docs-only ⇒ no CI run (paths-ignore, expected).
- **Linux release:** run **48064923118** concluded `success` 13:10:30Z; `linux-latest` now serves
  `gpn-linux.tar.gz` (355,588,714 B) + `.bundle`, updated 13:10:23Z/13:10:25Z. §5 linux box ticked.
- **One dispatch per version:** confirmed via `runs?head_sha=c6eaae63…` ⇒ exactly two runs (one per
  platform), no re-dispatch. Box ticked.
- **Windows release:** run **48064938768** still `in_progress` (started 12:57:13Z, 19 min at check).
  Not waited on — §9/§3b 396/397 live halves and §6/§7 publish need this build.
- **Next run:** check 48064938768 once; `success` ⇒ §6 scan/`--version` on both assets, §5 cosign
  bundle verify, then §7 `release-cut.sh`; `failure` ⇒ read the failing step, fix, dispatch once.

## 04:5x PT §5 gate PASSED — release 0.3.102 dispatched once each (linux 48064923118, windows 48064938768)

- **A0 (CI):** origin/main HEAD `c6eaae63` is docs-only ⇒ `total_count 0` (paths-ignore, expected).
- **Gate:** run **48046466468** (`CI`, `6bb0614c`) **concluded `success` 12:45:16Z** (99 min):
  windows `Build + test gpn-agent (release)` success 11:50:26Z→12:45:11Z, linux job success
  11:34:47Z, fmt+clippy + secret-scan success. §5 prebuild box ticked on that output.
- **Dispatched** `release-linux-selfhosted` → run **48064923118** and `release-windows` → run
  **48064938768**, both on `main` = `c6eaae63` (docs-only ahead of gate sha; code identical),
  created 12:57:08Z / 12:57:13Z, `in_progress`. One dispatch per version holds. A 40-char sha is
  rejected as a dispatch ref (422), hence `main`.
- **Next run:** read both release runs' conclusions. `success` ⇒ §6 artifact scan + `--version`,
  then §5 attestation (private repo ⇒ cosign bundle path), then §7 `release-cut.sh`. `failure` ⇒
  quote the failing line, classify, fix.

## 04:3x PT A0 — §5 gate still in flight at **90 min** but NOT stale (rustc spawned seconds before the check); no cancel, no dispatch

- **A0 (CI):** origin/main HEAD `40213a24` (docs-only checklist note) ⇒ `total_count 0` (paths-ignore,
  expected; not a fault). The §5 gate is run **48046466468** (`CI`, head `6bb0614c`, started
  11:06:37Z): `fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` success
  (11:34:47Z), `Build + unit tests (windows, self-hosted)` **in_progress** at step 8
  `Build + test gpn-agent (release)` (started 11:50:26Z).
- **Ceiling check:** the run crossed 90 min, so I tested staleness rather than cancelling blind. Over
  SSH on the runner host (`scripts/box3.sh`): `cargo` pid 6872 (started 12:16:33Z) plus **two `rustc`
  pids 5992/7188 started 12:37:26Z/12:37:31Z** ⇒ actively compiling. Not stale ⇒ **no cancel, no
  dispatch.** Live log 404s (BlobNotFound) for in-progress jobs, so the process table is the proof.
- **Boxes:** nothing new ticable — 396/397 defer their live half to §9 (needs a deployed 0.3.102);
  392 is a 28-day Search Console window. All await the windows gate conclusion.
- **Next run:** read 48046466468's conclusion. `success` ⇒ dispatch `release-linux-selfhosted` +
  `release-windows` once each, record handles, end. `failure` ⇒ read the failing job's log and quote
  the failed line. Still `in_progress` past 90 min **and** the runner shows no live cargo/rustc ⇒
  cancel and re-dispatch once, recording why.


- **A0 (CI):** origin/main HEAD `5a12ee3d` (docs-only) has no runs ⇒ `total_count 0` (paths-ignore,
  expected). The §5 gate is run **48046466468** (`CI`, head `6bb0614c`, started 11:06:37Z): at
  12:16Z (70 min) `fmt + clippy` **success**, `secret-scan` **success**, `Build + unit tests (linux)`
  **success** (11:34:47Z), `Build + unit tests (windows, self-hosted)` **in_progress** at step 8
  `Build + test gpn-agent (release)`. Under the 90-min ceiling ⇒ not cancelled, not re-dispatched.
- **Box worked: §5 gate — still not ticable.** Boxes 396 and 397 both defer their live half to
  §9, which needs a deployed 0.3.102; 392's acceptance is a 28-day Search Console window. Nothing
  else is completable until the windows gate concludes.
- **Read-only evidence (no build on box 3 while the CI job owns that runner):** cadence over the
  last 32 gaps, blocks #433046→#433078 (`journalctl --user -u gpn-fleet`) ⇒ **mean 79.6 s, median
  66 s, max 295 s, min 3 s ⇒ 45.2 blocks/hour**, 21/32 gaps >45 s, 0 under 3 s. Faster than the
  04:0x baseline (27.8/h, mean 129.3 s) but still far under row 397's ≥200/h done-when.
- **Live node:** `system_version` ⇒ `0.3.101`; `GET :8092/providers` answers with one provider
  (`5ENqSp5Q…`, gflops 916, git_sha `5e57125c…`); no `handler(s) stuck on POST /v1/chat/completions`
  line in the last 60 min.
- **Next run:** read 48046466468's conclusion. `success` ⇒ dispatch `release-linux-selfhosted` +
  `release-windows` once each, record the handles, end the run. Still `in_progress` past 90 min ⇒
  cancel and re-dispatch once, recording why here. `failure` ⇒ read the failing job's log, quote the
  line, classify, fix, push once.

## 04:0x PT A0 — gate run `48046466468` still in flight at 51 min (windows job); chain measured at **27.8 blocks/h** as row-397's pre-release baseline; no dispatch, no code commit

- **A0 (CI):** origin/main HEAD `caa150f7` (docs-only commit) has no runs ⇒ `total_count 0`
  (paths-ignore, expected). The §5 gate is run **48046466468** (`CI`, head `6bb0614c`, started
  11:06:37Z): at 11:57Z (51 min) `fmt + clippy` **success**, `secret-scan` **success**,
  `Build + unit tests (linux)` **success**, `Build + unit tests (windows, self-hosted)`
  **still in_progress** on `DESKTOP-DPJR60M-build`. Under the 90-min ceiling ⇒ not cancelled,
  not re-dispatched (one dispatch per version).
- **Box worked: §5 gate — still not ticable.** The two remaining §3b boxes (396, 397) both defer
  their live half to §9, which needs a deployed 0.3.102. Nothing else in the checklist is
  completable while the windows gate runs.
- **Read-only evidence collected instead (no build on box 3 while the CI job owns that runner):**
  the row-397 pre-release baseline re-measured from the live authority — `journalctl --user -u
  gpn-fleet` imports #433034…#433063 (30 gaps): **mean 129.3 s, median 86.0 s, max 679 s ⇒
  27.8 blocks/hour**, 22 of 30 gaps >45 s, 0 under 3 s. That is the same failure the 0.3.102 §0f
  critical cut cites (29 blocks/h, mean 126 s) — so the chain condition persists and the release
  is still the fix, not a stale measurement.
- **AP health:** `GET :8092/providers` answers (provider `5ENqSp5Q…`, gflops 916, git_sha
  `5e57125c…`); no `handler(s) stuck on POST /v1/chat/completions` line in the last hour (the
  last is 01:37 PT). Not evidence the chat path is fixed — nobody requested one — only that the
  directory itself is healthy.
- **Next run:** read `48046466468`'s conclusion. `success` ⇒ tick the §5 gate box with the run id
  and its job states, dispatch `release-linux-selfhosted` + `release-windows` once each, write both
  run ids into the boxes, end. `failure` ⇒ quote the failing job's exact line, classify, fix, one
  push. At >90 min in progress, cancel and dispatch fresh instead.
- **No new [TRIAGE]:** `389-lease-liveness` (row 397) remains the standing question.

## 03:3x PT A0 — gate run `48046466468` still in flight at 32 min (not blocked, no dispatch); `prebuild-windows.ps1` rewritten and tested offline (2-workspace bug), parked for after the release

- **A0 (CI):** run **48046466468** (`CI`, `6bb0614c`, started 11:06:37Z) at 11:38Z, i.e. **32 min in
  progress** — under the 90-min ceiling, so neither cancelled nor re-dispatched (§5: one dispatch per
  version). Job states from `GET /actions/runs/48046466468/jobs`: `fmt + clippy` **success** (14 steps,
  both rustfmt + both clippy), `secret-scan` **success**, `Build + unit tests (linux)` **success**,
  `Build + unit tests (windows, self-hosted)` **in_progress** on `DESKTOP-DPJR60M-build`. The windows job
  is the §5 gate; macOS/GPU/audit jobs `skipped` as designed.
- **Box worked: §5 gate — cannot be ticked this run** (its own words: "Next run reads 48046466468's
  conclusion and, if `success`, dispatches …"). The two remaining §3b boxes (396, 397) both defer their
  live half to §9, which needs a deployed 0.3.102 build. So nothing in the checklist is completable
  while the windows build is in flight; nothing was dispatched.
- **Productive work done instead (no repo commit, deliberately):** the §5 gate script has been broken
  since 2026-12-04 — `scripts/prebuild-windows.ps1` requires a **root `Cargo.toml`** and `exit 2`s, but
  this repo is two workspaces (`gpn-node/`, `gpn-agent/`) with no root manifest. Rewritten at
  `~/.openclaw/workspace/scratch/prebuild-windows-fixed.ps1`: discovers both workspaces and runs CI's
  exact command set per workspace (`fmt --all -- --check`; node `clippy --release --workspace
  --all-targets`, `build --release --workspace`, `test --release --workspace`; agent `clippy --release
  --all-targets`, `build --release`, `test --release -- --test-threads=1`, `test --test
  gpn_update_cli`), with CI's `CLIPPY_ALLOWS` list copied verbatim, `-PreflightOnly` and `-SkipClippy`
  switches, and pure-ASCII text (PS 5.1 ANSI-decode guard).
- **Tested, not assumed:** (a) `[Parser]::ParseFile` on pwsh 7.4.6 ⇒ `PARSE_OK`; (b) `-PreflightOnly`
  against the real tree ⇒ `environment: HEAD 7934001a workspaces gpn-node+gpn-agent dirty False` /
  `PREFLIGHT OK`, exit 0; (c) nonexistent repo ⇒ exit **2**; (d) a synthetic two-workspace repo
  (`/tmp/fk`, bare origin) ⇒ full run `EXIT=0` with every step `PASS ... RESULT: GREEN`; (e) same repo
  with a dirty tree / unformatted source ⇒ `FAIL git state is clean and fetched: working tree is dirty:
  ...` and `FAIL gpn-node : rustfmt --check: exit code 1`, `EXIT=1`, `RESULT: FAILED`. Red and green
  paths both behave.
- **Why it is not committed yet:** a `scripts/` commit is a code change (§0 of the checklist) and would
  start a new CI run on a new SHA, superseding the very gate run this release waits on — exactly what
  cost the last two runs (`48036452391` cancelled, then `c9425f2c` superseded). It goes in as the first
  tooling commit after 0.3.102 ships; the path above is the source of truth until then.
- **Next run:** read `48046466468`'s conclusion. `success` ⇒ tick the gate box with that evidence and
  dispatch `release-linux-selfhosted` + `release-windows` once each, write both run ids into the boxes,
  end the run. `failure` ⇒ read the failing job's exact line, classify, fix, one push.
- **No new [TRIAGE]:** `389-lease-liveness` (row 397) remains the standing question.

## 03:2x PT A0 — HEAD `6bb0614c` CI run in flight; §5 gate note corrected (old gate was cancelled); no dispatch yet

- **A0 (CI):** origin/main HEAD `6bb0614c` has one run — **48046466468** (`CI`, started 11:06:37Z,
  `in_progress`). Job breakdown: `fmt + clippy` **success**, `secret-scan` **success**,
  `Build + unit tests (linux)` and `Build + unit tests (windows, self-hosted)` both `in_progress`
  on `DESKTOP-DPJR60M-build`. In progress ~14 min ⇒ <90 min, so neither cancelled nor re-dispatched.
  Not waited on.
- **First unticked box stays §3b 396/397**; both defer their live half to §9, which needs a deployed
  0.3.102 build. The release is at §5 (build both platforms), gated on the CI run above.
- **Corrected a stale note in §5:** the previous run logged run **48036452391** (`c9425f2c`) as "the
  gate this run waits on", but it is now `conclusion=cancelled` (superseded — the tree advanced to
  `6bb0614c` with the row-396 bundle fix). §5 box now names **48046466468** as the live gate.
- **§0e self-check (re-ran previous tick's evidence on this tree):**
  `cargo test --release --lib -p gpn-agent -- the_wrapper_is_rederived_from_the_bundle_installer` ⇒
  `1 passed; 0 failed` — the row-396 fix is present at `6bb0614c` as recorded.
- **Next run:** read 48046466468's `conclusion`; if `success`, dispatch `release-linux-selfhosted` +
  `release-windows` once each and end (one dispatch/version, §5); if `failure`, read the failing job's
  line and fix it.
- **No new [TRIAGE]:** `389-lease-liveness` (row 397) remains the standing question.

## 03:0x PT 0.3.102 §3b 396 — the row-396 code was a silent no-op on the very box the row came from; fixed and proven live
- **A0 (CI):** origin/main HEAD `b79fae11` is docs-only ⇒ `total_count 0` (paths-ignore, expected). The §5 gate run
  **48036452391** (`c9425f2c`) is `in_progress` since 10:07Z: `fmt + clippy` **success** (all 14 steps incl. rustfmt and
  both clippy runs), `secret-scan` success, `Build + unit tests (linux)` in progress at `cargo build gpn-agent`, and
  `Build + unit tests (windows, self-hosted)` on `DESKTOP-DPJR60M-build` in progress (started 10:47Z). Not waited on.
- **First unticked box = §3b 396.** Working it for real found a **defect in the code that was already ticked as landed**:
  - Over SSH on box 3: `Test-Path C:\gpn\install.ps1` ⇒ **`False`** — the install dir carries `fix-firewall.ps1` but no
    installer. The bundle's installer is at `C:\gpn\data\update\versions\0.3.101\install.ps1`.
  - `refresh_update_wrapper(install)` keyed on `install.join("install.ps1")` ⇒ returned `None` on box 3, i.e. the
    post-swap wrapper refresh logged **nothing** and did **nothing**. And on a box that does have the file, it is the
    installer from the box's first setup, which writes the **old** wrapper straight back — the row unfixed in the shape
    that matters.
  - **Fix:** `refresh_update_wrapper(install, bundle)` prefers `<bundle>/install.ps1`, falls back to the install dir;
    `run_apply` now passes the staged `source` tree it just installed from (`gpn-agent/src/bin/gpn_update.rs:1504`).
  - **Red→green:** `the_wrapper_is_rederived_from_the_bundle_installer_not_the_stale_one_beside_the_install` ⇒
    `FAILED. 0 passed; 1 failed` on the install-only lookup, `2 passed; 0 failed` after. `cargo fmt --check` rc 0 both
    workspaces; clippy with CI's exact `CLIPPY_ALLOWS -D warnings` rc 0 for `gpn-agent --all-targets` (one
    `question_mark` lint my first draft introduced was fixed before the clean run).
- **Live half proven on box 3 (02:58 PT):** prepended `# ROW396-STALE-MARKER` to `C:\gpn\update-and-restart.ps1`, then ran
  `powershell -NoProfile -ExecutionPolicy Bypass -File C:\gpn\data\update\versions\0.3.101\install.ps1 -UpdateTaskOnly
  -InstallDir C:\gpn` — wrapper rewritten (mtime 12/07 21:59 → 12/08 02:58, 61,333 B), marker count **1 ⇒ 0**,
  `--prepare` count 2, `schtasks /Query /TN GPN-Update` answers. Backup kept: `update-and-restart.ps1.row396bak`.
- **Consequence for §5:** this is a **code** push, so gate run `48036452391` covers a superseded tree — the next run must
  read the CI run for this SHA before dispatching release-linux-selfhosted / release-windows (one dispatch each), then
  end the run. §9 still owes the observation that the *binary* logs `wrapper: re-derived …` on the 0.3.102 apply.
- **No new [TRIAGE]:** `389-lease-liveness` (row 397) remains the standing question.

## 02:5x PT A0 — a REAL red found and already fixed: `rustfmt` failed on `b5f98631`; stale red run cancelled; 0.3.102 §5 gate now riding the `c9425f2c` CI run

- **A0 (CI):** HEAD `f8182125` is docs-only ⇒ no run (paths-ignore, expected). But the older code SHA **`b5f98631` had a genuine red**: run **48020200869** job `fmt + clippy` ⇒ `rustfmt (check)` **failure**, `##[error]Process completed with exit code 1`, with `Diff in …/gpn-node/node/src/seal_slot.rs:106` — `TakeoverCause::SlowChain { per_hour } => format!(` on one line, rustfmt wanting the 3-line `{ format!(…) }` form (also :329, :347).
- **Fix status: already in tree, not pushed by me.** The very next commit **`c9425f2c`** reformatted `seal_slot.rs` (that diff is exactly what that commit contains). Verified on this host with CI's pinned toolchain: `rustc 1.98.1`, `rustfmt 1.9.0-stable` (same as `RUST_TOOLCHAIN: 1.98.1`), `cargo fmt --check` ⇒ **rc 0 in both `gpn-node` and `gpn-agent`**. So `b5f98631`'s failure cannot recur on HEAD; nothing to push.
- **Cancelled the stale red run** `48020200869` (HTTP 202) — its `fmt` job had already failed, so its conclusion was fixed at `failure` and its still-running Windows job was verifying a superseded tree, holding the single runner slot for 70+ min. The successor run **48036452391** (`CI`, `c9425f2c`) was `pending` and is now `in_progress`.
- **§5 gate:** no dispatch this run. Box 1 off the tailnet; box 3 up but its `C:\gpn-ci\gpn_coin` was absent and has no git on PATH — staged a 774 MB tree copy (no `target/`) at `f8182125`, `git rev-parse` verified (dirty=CRLF from `core.autocrlf=true`). Found `scripts/prebuild-windows.ps1` **stale**: it asserts a root `Cargo.toml`, but the repo is two workspaces — it exits 2, so the documented gate cannot run as written; repair goes to the next bundle's tooling (§0 forbids a `scripts/` push while this checklist is open). Recorded the equivalent gate: CI run `48036452391`'s Windows job builds both workspaces on `DESKTOP-DPJR60M-build` for this exact tree.
- **Next run:** read `48036452391`'s conclusion — `success` ⇒ dispatch `release-linux-selfhosted.yml` + `release-windows.yml` once (§5, write handles, end run); `failure` ⇒ quote the failing step, fix, push once.

## 02:2x PT 0.3.102 §3b 392 ticked `blocked` (28-day GSC window); the release SHA's CI run was superseded, not red

- **A0 (CI):** HEAD `91faea3e` (list/log commit) ⇒ `total_count: 0`, expected (paths-ignore). The release SHA `43ec5f98` ⇒ run **48031218613** `completed`, `conclusion=cancelled`, with **zero jobs** — cancelled while queued because the newer code push `c9425f2c` (`48036452391`, `pending`) superseded it. Cancelled-while-queued is not a red: nothing compiled, nothing failed. `b5f98631` run `48020200869` still `in_progress` since 08:30Z, but no build/publish box is worked this run.
- **Checklist box ticked (1):** §3b **392** — `blocked — the acceptance is a 28-day Search Console window, which cannot elapse before this release ships`; no site change is withheld by it. Evidence (measured 2026-12-08 01:1x PT, URL Inspection API on `sc-domain:gpncoin.ai`): 20/26 sitemap URLs indexed; of the 12 zero-impression URLs 7 ARE indexed (`/referrals`, `/docs/wallet`, `/buy`, `/earn-with-gpu`, `/ai-inference`, `/gpu-mining`, `/chat`) so removal would be the wrong fix; 4 are `Discovered - currently not indexed` (thin content); `/docs/node-gui-and-idle` was a stale 404 crawled 2026-11-21 (200 now); `/abuse` unknown to Google. Sitemap re-submitted 09:14Z (`HTTP 204`, `isPending: true`); repeatable check `~/.openclaw/workspace/scripts/sitemap-index-status.py` (26 URLs, exit 1 while any unindexed). `/chat` deliberately NOT added (indexed, ranking pos 7.1 without sitemap membership; `website/tests/chat.test.js` asserts the exclusion). Row 392 stays IN-PROGRESS with content-depth work as the residual.
- **Next run:** §5 — local prebuild (box 3; box 1 is off the tailnet), then exactly one release dispatch for 0.3.102. §3b 396/397 live halves are §9 work.

## 02:1x PT 0.3.102 §0e–§4 ticked; row 391 DISPROVED (no runtime change); row 396 wrapper-refresh code+test; 13-min chain stall measured and recovered

- **A0 (CI):** HEAD `43ec5f98` (the 0.3.102 cut) ⇒ run **48031218613** `pending` (created 09:36:55Z; the box was busy with 48020200869 `in_progress` since 08:30Z). Noted, not waited on. Docs-only SHAs `f17dd956` / `0272f56c` / `ca0d1926` ⇒ `total_count: 0` each, so `paths-ignore` still works.
- **Checklist boxes ticked with evidence (21/63):** §0e 3/3 (no clean Windows venue: box 3 = live install + GPNBUILD runner, box 1 ssh rc=255, box 4 SOCKS failure; `test-lifecycle-fail-actions.py` ⇒ PASS 17 call sites), §1 3/3, §2 6/6, §3 4/4 (`bump-version --check` lockstep 16/15, seed parity 7/7), §4 4/4.
- **Row 391 DISPROVED — no runtime change, no spec bump.** Live header 433003's pre-runtime log is `0x06`(PreRuntime variant) `706f775f`(pow_) `0x80`(**SCALE compact length = 32**) + exactly 32 bytes of author ⇒ the runtime's `data` is 32 bytes and `find_author`'s `data[..32]` reads the **correct** account. `state_getKeys` over `twox128(GPUPoW)+twox128(BlocksAuthored)` lists six real accounts, **none 0x80-prefixed** (`664c6e12…`=78,652 … `8afdd4ed…`=7,766). The row had read the length prefix as digest data. GPN-LIST row 391 ⇒ `COMPLETE (no defect)`; the `seal_slot` doc comment corrected.
- **Row 396 code landed:** `update::refresh_update_wrapper` re-runs the bundle's own `install.ps1 -UpdateTaskOnly -InstallDir <install>` after the swap (same shape as row 352's firewall reassert), called from `run_apply`; test `the_updater_refreshes_the_wrapper_from_the_bundle_it_just_installed` ⇒ 1 passed. Live half (an apply observed writing the wrapper) is §9.
- **Verification:** `seal_slot` 12/12; `update::` 144/144; `cargo fmt --check` clean both workspaces; clippy with CI's exact `CLIPPY_ALLOWS -D warnings` ⇒ rc 0 for `gpn-agent` and `gpn-node --workspace --all-targets`.
- **INCIDENT (measured, recovered):** chain stalled at #433003 from 01:56 to 02:11 PT — lease held by `0x8afdd4ed…` (pre-lease box 2), both 0.3.101 authorities correctly deferring, parent aged out at 900 s and blocks 433004→433008 landed 02:09–02:11. `gpn-fleet` restarted 02:03:53 (the earlier instance died with `Essential task txpool-background failed`); the restart did **not** change the sealer output, which is why the diagnosis is a diagnostics defect, not a GPU fault — filed as **row 398** (`NO batch returned … the GPU is not completing work` is printed while the node is deferring and never submits work; `nvidia-smi` 0 %, 210 MHz, 38 C).
- **Push:** one commit `c9425f2c` (code + checklist + GPN-LIST + seal_slot comment; also carries the incident-alarm's own NEEDS-TRIAGE append).
- **Next run:** §5 — prebuild on box 3 (box 1 is off the tailnet) once its single-slot runner is free of 48020200869, then exactly one release dispatch. §3b 392/396/397 stay open with their live halves (28-day GSC window / apply-observed wrapper / ≥200 blocks/h on both authorities).

## 01:5x PT [TRIAGE] 0.3.102 CUT — critical (§0f): chat hangs because the chain runs at 29 blocks/h; 4 NEW bundled

- **A0 (CI):** origin/main HEAD `f17dd956` (row-392 list commit) ⇒ **no run for that SHA** (docs/list, paths-ignore). In flight, noted not waited on: `48020200869` `pending` (sha `b5f98631`), `48004289048` `in_progress` (`b75ae143`); last completed `47997244574` **success** (`5a6c35fa`). Box worked this run is not a build step.
- **State:** no `IN-PROGRESS` row. `NEW` = 391, 392, 396, 397 (4). A previous run held the batch at "4 < 5, not critical"; **this run measured the critical class directly and it now applies**.
- **Critical evidence (this run, 01:31–01:47 PT):**
  - `curl -m 90 -X POST :8092/v1/chat/completions` ⇒ **empty body, killed at 90 s**; AP log `[ap] 1 handler(s) stuck >63s on POST /v1/chat/completions` — i.e. a chat request does not answer.
  - The `open_channel` extrinsic it waits on was still in `author_pendingExtrinsics` five minutes later: it needs a block to include it, and blocks are minutes apart.
  - Blocks 432937→432996 (last 60, timestamps decoded from each block's `Timestamp.set` extrinsic): **mean gap 126 s, max 558 s ⇒ 29 blocks/hour** vs ~240/h. Authors in that window: `8afdd4ed47f4` ×39, `f063394e1c8b` ×21.
  - Cause is row 397's defect — a pre-lease (0.3.99) authority on the operator's out-of-service denylist authors every height it can, and the lease-aware nodes hold as designed. The fix (`b5f98631`, `holder_supports_lease == false` ⇒ take the lease immediately; floor 60/h; stall 300 s) needs **no access to that box**.
- **Action taken:** bundled all four `NEW` rows → `IN-PROGRESS`, `bump-version.py patch` ⇒ **0.3.102** (16 manifests + `network.json` `latest_version`), CHANGELOG section written with the critical citation, checklist generated at `docs/releases/0.3.102.md` (4 in-progress). One commit, one push. §3b box 1 is row 391 (runtime author decode), box 2/3/4 are 392/396/397.
- **No build dispatched this run** (the cut is the bump + checklist; the next run works box 1). Triage item `389-lease-liveness` updated: this cut is the B/C-over-A choice, and **STOP before the build drops the bump unbuilt** if A is preferred.
- **Still true and not touched:** box 2 (`5FCwsMfVbP…`, 0.3.99) remains unreachable from this loop, so nothing on that machine changed.
## 01:1x PT row 392 DIAGNOSED — 7 of its 12 "zero-impression" URLs are indexed; sitemap re-submitted; no version opened (4 NEW < 5)

- **A0 (CI):** origin/main HEAD `0272f56c` ("list: row 389 COMPLETE 0.3.101") ⇒ **no workflow run for that SHA** (list/docs commit, paths-ignore, expected). Runs in flight, noted not waited on: `48020200869` (`pending`, sha `b5f98631` — the row-397 lease fix) and `48004289048` (`in_progress`, `b75ae143`). No box worked this run is a build step.
- **State:** no `IN-PROGRESS` row (389 closed last run at 0.3.101). `NEW` = 391, 392, 396, 397 (4) — below the five-fix batch threshold and none in the critical classes ⇒ no version opened, per batch policy. So this run took **evidence for a queued row** (row 392), which is the loop's stated job while the batch fills.
- **Row 392 — the premise was half wrong, measured.** With the Search Console URL Inspection API (`sc-domain:gpncoin.ai`, `siteFullUser`): **20/26 sitemap URLs indexed**. Of the 12 zero-impression URLs, 7 are **indexed** (`/referrals`, `/docs/wallet`, `/buy`, `/earn-with-gpu`, `/ai-inference`, `/gpu-mining`, `/chat`) — for those, zero impressions is a demand/ranking fact, and removing them from the sitemap (what the row prescribed) would be the wrong fix. The real defect is the other 5 + `/abuse`: `/docs/updates`, `/docs/provider-address-and-models`, `/docs/second-coin-mining`, `/docs/solana-staking` ⇒ `Discovered - currently not indexed` (all HTTP 200 — thin-content signal); `/docs/node-gui-and-idle` ⇒ `Not found (404)` **crawled 2026-11-21**, five days before row 257 published it (200 now, never re-crawled); `/abuse` ⇒ `URL is unknown to Google` despite being in the sitemap since 11-28.
- **Action:** sitemap **re-submitted** via the Search Console API (`PUT …/sitemaps/<feed>` ⇒ **HTTP 204**, `lastSubmitted` `2026-11-17T23:06Z` → `2026-12-08T09:14Z`, `isPending: true`) — that is what asks Google to re-read the file and re-crawl the stale-404 and the undiscovered URL. New repeatable check: `~/.openclaw/workspace/scripts/sitemap-index-status.py` (26 URLs, per-URL verdict/coverage/last-crawl, exit 1 while any is unindexed) so the weekly block measures instead of guessing. Both it and `gsc.py` live in the workspace, not the repo, deliberately: a `scripts/*.py` commit would start a CI build on the single-slot runner for a measurement tool (precedent: `gsc.py` has always lived there).
- **Rejected, with reasons recorded in the row:** removing the 12 (they are indexed); adding `/chat` (indexed and ranking at pos 7.1 *without* sitemap membership — direct evidence membership is not the lever — and `website/tests/chat.test.js` asserts the deliberate exclusion).
- **Row 392 stays `NEW`:** the remaining work is content depth on the four thin docs pages, and the acceptance needs a 28-day window. Done-when corrected in the row to "indexed, or removed for a stated reason".
- **No decision needed from this run.** 389 → 397 lease-liveness/economics triage items stand unchanged (chain pace still gated by the ejected 0.3.99 box; nothing on the live nodes touched).

## 00:5x PT row 389 CLOSED as COMPLETE 0.3.101 (B path); lease fork-fix shipped+proven, pace residual is row 397; no version opened (4 NEW < 5)

- **A0 (CI):** origin/main HEAD `ca0d1926` ⇒ **no workflow run for that SHA** (docs/list commit, paths-ignore, expected). Nothing to wait on.
- **B applied — 0.3.101 conditions all met:** every box ticked (`archive/0.3.101.md` 66/66), `releases.json` ⇒ `0.3.101 published 2026-12-08T05:44:08Z` (linux `cd467698…`, windows `cb070c50…`), running node `system_version` ⇒ `0.3.101`, `system_health` ⇒ `peers 2`. So the bundled item **389** is marked **COMPLETE 0.3.101**. Its lease half is observed (both 0.3.101 authorities log `[slot] … the lease is held by <parent author>; not sealing`; fork prevention among lease-aware nodes). The pace/liveness defect is *not* 389's scope — it is row **397** (NEW).
- **Why 389 could finally close:** row 397 was split out (`b5f98631` + `ca0d1926`) as the explicit residual — a slow or lease-unaware (pre-lease, e.g. the ejected 0.3.99 box `12D3KooWEYMEt8…`) holder sets the chain's pace. That is a separate row, so 389 is no longer held hostage and meets the Status-Word gate (shipped/published/node-reports).
- **Chain still slow (397 live):** head `432980` at 08:50Z, flat over a 20 s probe; `432928` ~07:10Z → `432980` ≈ 31 blocks/h vs 48/h floor. Cause unchanged: the ejected 0.3.99 box seals every height it can; our two 0.3.101 nodes hold as designed.
- **Batch:** `NEW` rows now **391, 392, 396, 397 = 4** (< five, none in the peering/AI critical list) ⇒ **no version opened**, per batch policy. Row 397's fix (`b5f98631`, seal-slot 12 tests green, incident-alarm 63 checks) is in tree but unreleased — shipping it is the `389-lease-liveness` safety-vs-liveness decision (under alarm), so it waits for the owner rather than being cut silently.
- **Tree:** clean; the concurrent-writer dirty tree noted last run is now committed (`b5f98631`→`ca0d1926`), nothing lost.
- **389-lease-liveness decision now maps to row 397** (keep the triage item open). No new decision needed beyond that standing one.

## 00:07 PT AUDIT [TRIAGE] — health clean, freed 4.7 G of stale verification scratch; disk still 19.8 % (protected tenants); cadence gate FAIL = the standing 389 slow-chain (no new fault)

- **Disk (measured first):** `df -h /` ⇒ **83 G free / 439 G (18.9 %)** at start. Cleaned the duplicated v0.3.101 release-verification scratch in `/tmp` (all `lsof +D` clear, the release is published+confirmed so these are re-downloadable), **before 83 G → after 87 G (19.8 %)** — removed `/tmp/scan03100` 2.1 G, `/tmp/rel100` 1.6 G, `/tmp/cutcheck` 592 M, `/tmp/wv` 253 M, `/tmp/row381` 119 M. Kept `/tmp/a101` (distinct-size artifact) and `/tmp/w101` (recent). Deliberately left: `~/.ci-cache` 85 G (**hot** — `cargo build --release`+`check` active into `gpn-agent-target`, `cargo`/`rustc` pids present, do-not-force when hot), `gpn-loop/*/target` 47 G (**active build**, `/tmp` targets untouched while rustc runs), `~/.cache/huggingface` 53 G + `~/ollama` 8.1 G (**owner-protected models**). Still <20 %, but the remaining tenants are exactly the protected/active set — not a disk emergency (fault line is 10 %).
- **Services:** all expected units running (`gpn-fleet`, `gpn-accesspoint`, `gpn-provider`, `gpn-provider-heartbeat`, `gpn-diffusion`, `gpn-finetune`, `gpn-oracle`, `gpn-explorer`, `gpn-faucet`, `gpn-fleet-directive`). Ports 9944/8092/8093/8099/11434 all OPEN. Enabled-but-dead: none.
- **One `failed` unit — `gpn-cadence-gate.service` — is the alarm working, not a crash.** Last run 00:00:01 exit 1: `clause 3 … observed 5, memoryless expects 0.67, P(X>=5)=0.000634 … FAIL a fat tail means the miners stall TOGETHER`. Sample `~/.gpn/cadence-gate-sample.json` ⇒ `mean 81.5 s`, causes `"sealer: still searching template … after 400.2s (the GPU is not comp…)` — i.e. the known **389-lease-liveness** stall (ejected 0.3.99 remote sealer sealing regardless of lease). No restart made (a one-shot check re-fails in 30 min until the rate recovers; restarting is not a fix). Escalation already stands in `NEEDS-TRIAGE 389-lease-liveness` — no re-file.
- **Chain health:** `chain_getHeader` number `0x69b35` (=432949) advancing; `system_version` `0.3.101`; `system_health` `peers 2, isSyncing false`; `system_peers` includes the ejected `12D3KooWEYM…` (AUTHORITY, bestNumber 432947). Rate still below the 48/h floor — the same 389 condition, not new.
- **Updater ledger:** `~/.gpn/update/update-attempts.json` last entry `0.3.101 … outcome confirmed, attempts 1` (release_id `cd467698…`). No failures.
- **Release loop:** `openclaw cron runs --id feff1358…` last ⇒ `finished / ok`, duration 417 s, next run set. Healthy.
- **Release record consistent:** site `releases.json` ⇒ `0.3.101` (published 2026-12-08T05:44:08Z) == running node `0.3.101` == `GPN-LIST.md` rows `COMPLETE 0.3.101` == `docs/releases/archive/0.3.101.md` + `INDEX.md` row. No missing leg. No 0.3.102 bundle open (the active cargo build is the in-flight row-396 lease fix — not touched).
- **`gpn-fleet` log (last 300):** 0 lines matching panic/`Reason:`/ban/`Incompatible pruning`/taskkill/ERROR/FATAL. **`gpn-deploy-drift`:** passing (ran 00:01:07, `Finished`, no drift).
- **box1 (desktop-usbuadl 100.105.22.111):** genuinely **offline** in the tailnet (`tailscale status ⇒ offline, tx 1184 rx 0`; ping 100 % loss; `box1.sh` ssh rc=255). Not a local proxy bug (tailscaled up on :1055) — the box is off/asleep. Cannot verify its node this run; no remote fix, and it is not the primary chain.
- **Hidden-space top consumers (size / age):** `~/.ci-cache` 85 G; `~/.cache/huggingface` 53 G (models, untouched since 2026-05-29, protected); `gpn-loop/gpn-node/target` 24 G + `gpn-agent/target` 23 G (active build); `~/.openclaw/workspace` 15 G; `~/ollama` 8.1 G (protected); `~/.openclaw/agents` 494 M; `cron/runs` 35 M. Sessions >30 d: **225 files, 209 MB** (report-only, not deleted); `cron/runs` >30 d: 19 files (report-only). **Biggest tenant is `.ci-cache` (85 G) + models (61 G) — both owner-protected; the tenant to watch for growth is `.ci-cache`.**
- **Verdict: health clean; fixed disk cleanup (1). No new decision needed from this run — [TRIAGE] 389-lease-liveness / 389-lease-economics stand (assistant already engaged).**

## 00:0x PT ejected 0.3.99 sealer identified — reachable only over libp2p, option D still not executable; 389 AWAITING-OWNER; row 396 fix in flight in another session; no version

- **A0 (CI):** origin/main HEAD `feb7cab9` (docs loop-log commit) ⇒ **no workflow run for that SHA** (paths-ignore, expected). Nothing to wait on; the box worked is investigation/docs.
- **0.3.101 state re-verified:** `releases.json` ⇒ `0.3.101 published 2026-12-08T05:44:08Z` (linux `cd467698…`, windows `cb070c50…`); running node `system_version` ⇒ `0.3.101`; `system_health peers 2`; `archive/0.3.101.md` **0 unticked boxes**. Rows 385/386/387/388/390/394 already COMPLETE. Only **389** stays IN-PROGRESS + AWAITING-OWNER (`NEEDS-TRIAGE 389-lease-liveness`); `389-lease-economics` also open. No checklist box to work.
- **Live incident re-measured (389 consequence, unchanged):** head `432947` frozen ≥4 min at 07:56–08:00Z, then `432947 → 432949` by 08:03Z (~2 blocks / 5 min ≈ 24 blocks/h vs the 48/h floor). `system_peers` ⇒ the ejected peer `12D3KooWEYM…` (0.3.99, `git_sha ce7b6e48`) is connected as AUTHORITY with `bestNumber 432947`; our two 0.3.101 nodes hold as designed.
- **NEW factual correction to the 389-lease-liveness item — the ejected sealer's advertised endpoint is not a machine this loop can reach, and 142.129.54.88 is THIS host.** `/providers` advertises it at `/ip4/142.129.54.88/tcp/30334`, but `142.129.54.88` is openclawassist's own egress IP (`curl http://142.129.54.88:9944 system_localPeerId` ⇒ `12D3KooWAFt…`, this node) and **nothing on this host listens on 30334** (`ss -ltnp` ⇒ only 30333/9944, pid 28721). An nmap sweep of `192.168.1.0/24` for 30334 found **zero** hosts. The live libp2p connection comes from **`172.117.107.91:64539`**; every port there (22/30333/30334/9944/8092) is **closed** to us. Conclusion: the ejected sealer is a remote machine reachable only as a libp2p peer, so option D (stop it) is still **not executable from this loop** — confirmed by measurement now, not inherited from the last run.
- **Code path is in flight elsewhere:** another session is editing `gpn-node/node/src/service.rs` right now (pid 87077, 23:54 PT) to let a deterministic successor take a lease from a holder whose *block rate* is crawling (comment cites "row 396", but GPN-LIST row 396 is the Windows-updater row — the lease work needs its own row id before it is bundled). This run did **not** touch the same files, to avoid the two-clone/two-editor collisions documented on 2026-11-23/24.
- **Batch:** ready `NEW` rows = 391, 392, 396 (3), below the five-fix threshold, none met the critical rule ⇒ no version opened. 389 remains the only IN-PROGRESS row and is owner-gated.
- No new decision needed from this run; **[TRIAGE] 389-lease-liveness / 389-lease-economics stand** (assistant already engaged).

## 23:4x PT row 393 RESOLVED (lease predates ejection, provider-side PTX crash); 3 fixes queued; 389 still AWAITING-OWNER; no version

- **A0 (CI):** origin/main HEAD `3ff4e59f` (docs loop-log commit) ⇒ **no workflow run for that SHA** (paths-ignore, expected). In-flight runs are `48004289048` (`pending`) and `47997244574` (`in_progress`) — noted, not waited on; the box I worked is an investigation/tooling row, no build.
- **Row 393 RESOLVED → COMPLETE (tooling, no release).** The four jobs named an ejected provider, but the leases **all predate the ejection and all took the normal route path**: `journalctl --user -u gpn-accesspoint` ⇒ `Nov 28 08:18:42 [route] handing job to 5FCwsMfVbP…` (#6605), `08:23:36 …5FCws…` (#6607), `08:19:48 …5Fh75…` (#6606), `Nov 29 00:49:12 …5FCws…` (#6610), each `[route] handing job to` = `route_candidates`/`base_ok` (gpn_scheduler.rs:2978), **not** the push path. `~/.gpn/denylist.json` (which carries `5FCwsMfVbP…`) has mtime **2026-11-29 13:12 PT** — hours *after* every lease — so the box was correctly admitted at lease time. The failures are provider-side, from `llm_store.json`: `llama-server process has terminated: exit status 0xc0000409 … CUDA error: the provided PTX was compiled with an incompatible …` on box 2 (0.3.99). #6606 is separate: `[janitor] cancelled stale Pending #6606 … waited >120s` because `5Fh75` has no `channel_url` (row 369). The 15:49 alarm was re-stamping old terminal states; already fixed on main (`9bf50ab6`/`8e91835f`/`b81633ee` — write-once first-terminal-observation + `job_known_ids`), and no `jobs` alarm has re-fired for these ids since 20:10 PT. Residual (stop the 0.3.99 box) is 389's operational half.
- **Batch:** queued `NEW` fixes are now **391, 392, 396 = 3** (< five-fix threshold), none critical ⇒ no version opened, per policy. 389 stays `IN-PROGRESS` + `AWAITING-OWNER` (`NEEDS-TRIAGE 389-lease-liveness`, [TRIAGE] stands — chain still slow, head 432941 → ~28 blocks/hour, gated by the ejected 0.3.99 sealer).
- No new decision needed from this run.

## 23:3x PT queued row 391 phantom-author CONFIRMED from a live block; chain still gated by the ejected 0.3.99 box (389-lease triage stands); no version

- **A0 (CI):** origin/main HEAD `fda06bde` (docs loop-log commit) ⇒ **no workflow run for this SHA** — a docs-only push, expected per `ci.yml` paths-ignore. Nothing to wait on.
- **0.3.101 state re-verified (it is filed, not in flight):** `releases.json` ⇒ `0.3.101 published 2026-12-08T05:44:08Z`; running node `system_version` ⇒ `"0.3.101"`; `system_health` ⇒ `peers: 2, isSyncing:false`; `archive/0.3.101.md` 66/66 boxes. Rows 385/386/387/388/390/394 are COMPLETE; only **389** remains, `IN-PROGRESS` + `AWAITING-OWNER` (the lease liveness/economics decision, `NEEDS-TRIAGE 389-lease-liveness`).
- **Chain is slow, cause unchanged and re-measured:** head `432932 → 432933` over ~60 s (~45–60 s/block vs 15 s target). Decoded the head block `0x69b26` (=432934): its PreRuntime author is `0x8afdd4ed47f40c27…b145` — the **ejected, out-of-service 0.3.99 box** (`5FCwsMfVbP…`, no lease code) is still sealing, and our two 0.3.101 authorities correctly refuse (`[slot] … lease is held by 0x8afdd4ed…; not sealing`). This is exactly the open **389-lease-liveness** question; the durable fix (stop that box / refuse to follow an age-stale-or-ejected author) is an owner/design call and **nothing on the live nodes was changed this run**. `[TRIAGE]` stands.
- **Evidence collected for queued row 391 (phantom block-author) — CONFIRMED, not assumed.** Live decode of head block `0x69b26`: `digest.logs[0]` = `0x06 706f775f 80 8afdd4ed…b145` ⇒ `DigestItem::PreRuntime` (`0x06`), engine `pow_`, SCALE compact `0x80`(=32), then the 32-byte account. So the `find_author` data slice is `[0x80, author32]` = **33 bytes**; the runtime's `find_author` takes `data[..32]` = phantom `0x80||author[0..31]`, while the node-side `seal_slot::author_from_pow_pre_runtime` takes the tail (`data[n-32..]`) and its unit test already asserts the correct tail. Row 391 is therefore bundle-ready; the runtime fix + spec bump + WASM rebuild ride the next batch (enactment needs the owner sudo key, same path as 205/231). No code changed this run.
- **No new version opened:** ready `NEW` rows are 391/392/393/396 = **4** (389 is shipped-IN-PROGRESS + owner-gated), below the five-fix threshold, and none meets the critical rule (peering/registration/AI). Per the batch policy the loop waits; 389 stays IN-PROGRESS/AWAITING-OWNER.
- No new decision needed from this run.

## 23:0x PT 0.3.100 FILED + slow-chain alarm answered — the lease is gated by a peer that does not implement it; [TRIAGE]

- **A0 (CI):** origin/main HEAD `b75ae143` ⇒ one run, `48004289048` (`CI`), **`pending`** (created 06:41Z, not started). Not waited on: the box worked this run is documentation/filing only, which starts no build (and `ci.yml` paths-ignore would not run for it anyway).
- **§0b FILING — 0.3.100 is filed** (it was found unfiled last run): `docs/releases/archive/0.3.100.md` 66/66 boxes, `INDEX.md` row added with items 385–390. §10 ticked honestly as **superseded** — 0.3.100's own field run proved the *defect* in its lease wiring (`metadata.pre_hash`, row 394) and the corrected behaviour is observed on 0.3.101 §10, so the row marks COMPLETE on 0.3.101's evidence rather than leaving a release unfiled. §10b timing recorded: `docs/releases/timing/0.3.100.{json,md}` — 12h18m total, slowest single step 2h43m (§5 Windows build waiting on box 1's single-slot runner).
- **[TRIAGE] Live incident answered, cause attributed — `ALARM-2026-12-08T06:56Z` (slow chain, 25 blocks/h vs 48 floor).** Decoded the chain's own pre-runtime author digest: 432924–432926 author `0x664c6e12…` (this host), then **432927/432928/432929/432930 all author `0x8afdd4ed…`** — the **ejected, out-of-service** box `5FCwsMfVbP…` (`ejected: true`, "operator: out of service (denylist)", `git_sha ce7b6e48`, **version 0.3.99**, `/ip4/142.129.54.88/tcp/30334`). That build predates 0.3.100, so it has no lease code and seals regardless of the parent author; our two 0.3.101 nodes hold as designed (`[slot] height 432929: the lease is held by 0x8afdd4ed…; not sealing this height` every 60 s) and are therefore waiting on a protocol the only other sealer ignores. Measured: head `432928` frozen >14 min (gaps 6m16s / 3m54s; 90 s probe saw no change). Venue ruled out, measured: box 3 has one node only (pid 5024, `C:\gpn`, 0.3.101, 30333/9944, **no 30334**), box 1 `ssh rc=255` ⇒ the 30334 authority is not on any box this loop reaches, so option D (stop it) is not executable from here. Recorded in `NEEDS-TRIAGE` `389-lease-liveness` with a revised recommendation: the durable fix is (1) that machine must not be a sealer (stop it / pull its key — owner) and (2) the lease must not follow an author whose build predates it. **I did not flip `GPN_SEAL_LEASE=0`**: it would restore ~15 s blocks but re-create the forks row 389 exists to remove, and that trade is the open question. Nothing on the live nodes was changed.
- **Post-check at 23:07 PT:** head advanced `432928 → 432931` (~6 min/block), then a 60 s probe saw **no** movement ⇒ the stall is ongoing, not a one-off gap. The alarm item in `NEEDS-TRIAGE` stays open until the rate recovers.
- **No new version opened:** 4 `NEW` rows (391, 392, 393, 396) — below the five-fix batch threshold, and none meets the critical rule (peering/registration/AI). 389 stays IN-PROGRESS/AWAITING-OWNER; its 0.3.101 box remains ticked `blocked — owner decision`.

## 22:5x PT 0.3.101 FILED — row 321 second-miner re-measured PASS on box 3, 389 ticked blocked-owner, archive + INDEX done; 0.3.100 found UNFILED (next run)

- **A0 (CI):** origin/main HEAD `c927697f` (filing/loop-log docs commit) ⇒ **0 runs for that SHA** (paths-ignore, expected). One run *is* in flight for `5a6c35fa` (CI `47997244574`, `in_progress` since 05:49Z, jobs claimed 06:20Z: `fmt + clippy` success, `Build + unit tests (windows)` + `(linux)` building). Not waited on — the box worked this run is a §5 SSH item whose job has no deploy step, so there is no race with `C:\gpn\bin`.
- **§5 row 321 (second miner actually starts on a Windows box) — TICKED, PASS, on box 3** (`RTX 4060 8 GB`, `gpn-node.exe 0.3.101`, supervisor live). `POST :8099/api/secondary {"enabled":true,"cards":[{"device":0,"coin":"alephium","address":"1B4nx1QZ…tbAMPP","pool":"pool.woolypooly.com:3106","intensity_percent":30}]}` ⇒ `secondary-status.json` `{"device":0,"coin":"alephium","state":"mining","pid":14056,"intensity_percent":30,"detail":"06:39:20Z starting alephium via C:\gpn\lolminer\1.98a\1.98a\lolMiner.exe (algo ALEPH, pool pool.woolypooly.com:3106, device 0, intensity 30%)"}`, `(Get-Process lolMiner).Count` ⇒ **1**. Off switch exercised in the same pass ⇒ `cards: []`, lolMiner **0**, `secondary.json` `{"enabled":false,"cards":[]}`, node still `0.3.101`. Box left clean. (Deferred twice before on "runner busy" — that reason did not hold: the in-flight job is `ci.yml`, no deploy step, and a 30 %-duty GPU miner does not race a `cargo` build.)
- **§3b 389 ticked `blocked — owner decision on lease liveness`.** Safety half proven live (one author per height, non-holders refuse, no second chain); the partition half cannot be measured while a third authority holds the lease; the liveness half is `NEEDS-TRIAGE` `389-lease-liveness` (**[TRIAGE]**, raised 06:1xZ, no re-file). Row 389 stays IN-PROGRESS + AWAITING-OWNER, re-bundles with that fix.
- **§10 "Mark the task row DONE" ticked; rows 385, 386, 387, 388, 390, 394 ⇒ `COMPLETE 0.3.101 (2026-12-07)`** in `GPN-LIST.md`, each with the publish digests (linux `cd467698…`, windows `cb070c50…`), build sha `5e57125c`, and its own evidence line.
- **§0b filing done: `docs/releases/archive/0.3.101.md` (66/66 boxes) + `INDEX.md` row 0.3.101.** 0.3.101 is filed.
- **Found: 0.3.100 was published 2026-12-07 and is UNFILED** — its checklist still sits at `docs/releases/0.3.100.md` with §10 (743–745) and §10b (751/755) unticked, and it has **no INDEX row**. It cannot pass its own §10: the lease it shipped was fed `metadata.pre_hash` in the field, so its acceptance belongs to 0.3.101 (row 394 fixed the wiring, §10 proves it). **Next run's first job:** tick 0.3.100 §10/§10b as `superseded — behaviour proven on 0.3.101 §10 after row 394`, `git mv` it to `archive/`, add the INDEX row (items 389, 394 + the 0.3.100 bundle ids), and note it in 389's evidence chain. An unfiled release is not done.
- **Chain state (unchanged, the 389 consequence):** head `432911 → 432914` over ~11 min, `system_health peers 2`, refusals every 60 s naming `0x8afdd4ed…` as lease holder. Slow, not stalled, and the `no_block` alarm is explained by the same ejected holder — the open owner question, not a new defect.
- No new decision needed from this run; **[TRIAGE] stands for 389-lease-liveness**.

## 22:3x PT 0.3.101 publication record reconciled — §5/§7/§10/§10b ticks; row 321 enable deferred (runner busy); 389-lease triage stands

- **A0 (CI):** origin/main HEAD `70a852f1` (docs) ⇒ no run for that SHA (paths-ignore). A newer run `5a6c35fae` is `pending` and box 3's runner `DESKTOP-DPJR60M-build` is `busy=True` (mid-build) — noted, not waited on; it is not the box I worked.
- **0.3.101 is published + deployed** (`releases.json` 0.3.101, node `system_version` ⇒ `"0.3.101"`, fleet up since 21:47:48 PT). This run **reconciled boxes that had completed evidence recorded inline but were still unticked**:
  - **§5 — attestation exists for the published digest** (ticked; windows `cb070c50…` == verified bundle, private-repo cosign path).
  - **§7 — refuse-to-cut attestation gate** and **`release-cut.sh` rc 0** (both ticked; cut log `/tmp/release-cut-0.3.101.log` rc 0, signed manifest 0.3.101, anonymous re-download 206 matched).
  - **§10 — peers hold >5 min, no bans, no isolated/forked**: verified now — `system_health` peers 2, `system_peers` 2 AUTHORITY peers, journal grep `Reason:|ban|gpn-isolated|gpn-forked|Reorg` over 12 min ⇒ 0 hits, no `~/.gpn/gpn-forked*`; fleet up ~37 min. Ticked.
  - **§10b — timing**: `scripts/release-timing.py 0.3.101` ⇒ 55/66 boxes, total 4h32m; wrote `docs/releases/timing/0.3.101.{json,md}`; slowest step named (1h11m §3b row 388, machine-bound). Both §10b boxes ticked.
- **Row 321 (second miner starts on Windows) — NOT ticked, deferred by the §5 yield rule.** Box 3 is the Windows runner and is `busy=True` building (`cargo` pid 6520 live); a mutating GPU-enable now would race the build. Recipe is ready (0.3.98 precedent: write `%USERPROFILE%\.gpn\secondary.json` with card 0 alephium `eu.alph.k1pool.com:1220` intensity 30, read `secondary-status.json` for `state:"mining"`, restore `enabled:false`). Next run, when the runner is idle: enable → confirm `mining` + a live `lolMiner` child → restore.
- **Row 389 lease liveness** stays AWAITING-OWNER (`NEEDS-TRIAGE` `389-lease-liveness`); chain still slow (head 432908 on both peers), not re-filed.
- **Remaining to file 0.3.101:** §5 row-321 (above), §3b 389 (owner), §10 `Mark the task row DONE`, then §0b filing (archive + INDEX).
- No blockers needing Jeremy; **[TRIAGE]** already stands for 389-lease-liveness.

## 22:1x PT 0.3.101 §5 TICKED — per-item Windows evidence collected over SSH to box 3; chain alive but slow (389-lease triage stands)

- **A0 (CI):** origin/main HEAD `dbf48b6b` (GPN-LIST row-396 docs commit) ⇒ **no workflow run for this SHA** — a docs-only push, expected per paths-ignore. Nothing to wait on.
- **0.3.101 is published + deployed:** `releases.json` ⇒ `0.3.101 published 2026-12-08T05:44:08Z` (linux `cd467698…4288f7`, windows `cb070c50…4b3d9`); the running node `system_version` ⇒ `"0.3.101"`.
- **§5 first open box TICKED — "per-item Windows evidence over SSH, not by runner dispatch".** Collected this run over SSH to box 3 (`DESKTOP-DPJR60M`, `scripts/box3.sh`): `& 'C:\gpn\bin\gpn-node.exe' --version` ⇒ `gpn-node.exe 0.3.101`; `(Get-ScheduledTask -TaskName GPN-Update).State` ⇒ `Ready`; row 390's forced-stop-restart proof (`schtasks /Run /TN GPN-Update` → `CONFIRMED: 0.3.101 is running after 16 s`) is the Windows evidence; row 394's mirror lease-refusal is live in the same box's log (`22:11:24 [slot] height 432908: the lease is held by 0x8afdd4ed… (parent author); not sealing this height`). No diagnostic went through a workflow.
- **Chain alive but slow (the 389-lease consequence, already triaged).** Measured this run: height `432903 → 432907` over ~5 min (≈6-min blocks), `system_health` ⇒ `peers:2, isSyncing:false`. The `no_block` alarm (`432903` frozen 5.7 min) is explained by the lease holder being an ejected out-of-service box; the 900 s fallback is what advances the chain. This is the open owner question **389-lease-liveness** in `docs/NEEDS-TRIAGE.md` — bounded lease (option C) would restore ~15 s blocks. **[TRIAGE]** already filed; no new decision needed from this run.
- **Next box:** §5 line 454 (row 321 second-miner on a Windows box — mutating, deferred to a run that can enable a card on a shipping box); then §5 line 505 (attestation digest), §7 552/567, §10 730/731, §10b 737/741, then §0b filing (archive + INDEX). Row 389's checklist box stays open pending the lease decision.

## 21:32 PT 0.3.101 §3b row 388 TICKED — depth-300 fork catch-up proven live (A converged in 20 s)

- **A0 (CI):** origin/main HEAD `309eb376` ⇒ CI run `47990662669` `pending` — noted, not waited on (the box worked is §3b rig work, not a build/publish step).
- **§3b row 388 (deep fork accepted but never downloaded) — TICKED with live verdict.** Read the rig dispatched last run: `gpn-node 0.3.101`, split A #40 (work 792,723,475) vs B #340 (work 6,237,199,570), **depth 300 (>=288 required)**, check height #337 hash `0xd11c8754…3ccd` on B's branch. A restarted in standby with B reserved ⇒ `catchup t=20s A=#346 | B=#346 | peers=1 | match@#337=YES`; verdict `converged within 1800s: YES at t=20s`, `peers-below-1 samples: 0`, `not asking again`: 0, A tip == B tip `0x908f7007…ac38a`, `RESULT: PASS`, rc=0, rig end 05:31:36Z. No `not asking again` line and no deadlock on the retry cap — the defect does not reproduce on the 0.3.101 catch-up path.
- **Which path actually ran (read from `A2.log`, not assumed):** `catch-up: ANCHOR state recorded … our tip #40, their #341, locator walked back to genesis (row 388)` → `fork-choice: requesting heavier branch … at #341 (provable depth 0)` → `import: fork block #25…#38` → `Reorg on #40 … to #38, common ancestor #24` → head #346. So the row-388 anchor/locator path executed and the branch downloaded; the earlier smoke run's single `catch-up: adopted` line did not recur here (0), which is why the box was ticked on the done-when evidence (same tip hash, `peers>=1`, no `not asking again`) rather than on that log string.
- **Evidence filed:** `docs/releases/evidence/row388-0.3.101-2026-12-08.md` (verdict copied from the rig); checklist box notes carry the same numbers; row 388's GPN-LIST evidence appended. Row stays IN-PROGRESS until 0.3.101 is published and a node reports it.
- **Rig cleaned up:** no `row388` process, no `gpn-node` left on 3078x; production :9944 untouched throughout.
- **Next box:** 389 (two independent sealers fork on link blink) — notes field is still empty, so it starts with a design read of the producer lease.
- No blockers, no [TRIAGE].

- **A0 (CI):** HEAD `43d781fe` (docs) — CI run on origin/main HEAD `43d781fe` ⇒ `completed/success` (`Workers Builds: gpn-coin`). Continued.
- **§3b row 388 (deep fork accepted but never downloaded) — box NOT ticked; live proof dispatched.** Wrote `scripts/row388-deep-catchup-rig.sh`: loopback-only 0.3.101 rig (ports 30780-30785, production :9944 untouched) that mines a shared prefix #24, then branch A to #40 and a real fork branch B (a second copy, own libp2p key) to #340 — B taller and strictly heavier — then restarts A in standby with B as reserved peer and asserts A imports B's branch (`catch-up: adopted`, same hash at the check height, `peers>=1`, zero `not asking again`).
- **Harness pre-validated at smoke scale** (PREFIX 8 / A 14 / B 26) end-to-end on the 0.3.101 binary: `converged: YES at t=20s`, `catch-up: adopted` ×1, `not asking again` ×0, peers never 0 — so the mechanics are sound before the long run. Found + fixed two rig bugs on the way (sealing pauses with 0 peers ⇒ each mining branch needs a witness; `chain-work.json` height lags one block ⇒ guard on the RPC height).
- **Real run dispatched and the run ended:** `setsid scripts/row388-deep-catchup-rig.sh` started 04:58Z; verdict at `/tmp/row388/rig/ROW388-VERDICT.md`, status `/tmp/row388/rig/status`. Mining ~316 blocks at the 15 s target is 60-80 min, so per the dispatch-and-end rule this run did not wait.
- **Next run:** read `/tmp/row388/rig/status` + `ROW388-VERDICT.md`; PASS ⇒ tick 388 with the verdict; FAILED-* ⇒ read `rig.log`'s last phase and fix. Then rows 389/390/394.
- No blockers, no [TRIAGE].

## 20:2x PT 0.3.101 §3b row 387 ticked — `--stop` with no lock refuses the name sweep (and an outage I caused proving it)

- **A0 (CI):** HEAD `b81633ee` (docs) ⇒ 1 run `47983621608` `pending` — noted, not waited on; the box worked is §3b code, not a build/publish step.
- **§3b box 387 ticked:** fix was already in the tree — `5281048d` adds `may_sweep_by_name`/`no_lock_refusal` and the early return in `run_stop`; `git merge-base --is-ancestor 5281048d 5e57125c210d` ⇒ true (in build sha). `cargo test --release --bin gpn_node -- row_387 stop_clears` ⇒ 2 passed/0 failed.
- **Live proof + control:** real binary (`cargo build --release --bin gpn_node`, `strings` confirms the text), temp base with no lock ⇒ `[stop] no /tmp/row387-mumv/supervisor.lock — nothing recorded to stop; pass --force to sweep…`, **exit 2**, production untouched. Control on the pre-fix binary: same command swept **10 live processes** — defect reproduced verbatim.
- **Incident (my error, repaired):** I first ran a STALE `target/release/gpn_node` because I had only run `cargo test --bin`, which per TOOLS.md builds the test harness, not the bin. That stale binary swept the production tree (10 procs). systemd `Restart=` restored all units in ~40 s — node 0.3.100, `:9944` importing, `:8092` 200, pids 4166314/4166200. Recorded in memory + TOOLS lesson.
- Remaining: §3b rows 388/389/390/394, §5 attestation, §7 cut, §7b/§7c/§8/§9/§10. Next unticked box is **388** (deep fork accepted but never downloaded).
- No blockers, no [TRIAGE].

## 20:05 PT 0.3.101 §3b row 386 ticked — the canary proof is now earned by a channel-lane job (proven live)

- **A0 (CI):** HEAD `bdb8d725` (docs commit) ⇒ 0 runs (expected, paths-ignore). Code sha `5e57125c` run `47964172178` not re-checked this run — the box worked was §3b code, not a build/publish step.
- **§3b box 386 ticked:** the live proof exists and is itself the fix — `https://gpncoin.ai/canary.json` ⇒ `{"version":"0.3.100","payment":"channel","channel_id":17,"job_id":1796691460010}`, published with no human step by `gpn-canary-auto.timer` (commit `0ae55fde`, author `gpn-canary`). The old refusal (`no loopback provider has a job Completed after #6624`) is gone from the timer journal. AP (0.3.100) on this host: `GET :8092/jobs` merges `payment:"channel"` rows beside `payment:"onchain"` chain rows; `~/.gpn/channel-jobs.json` 13,951 B. Code-in-tree: `850e895d` ancestor of build sha `5e57125c210d`.
- Checklist 32/66. Remaining: §3b rows 387/388/389/390/394, §5 attestation-for-published-digest, §7 cut, §7b/§7c/§8/§9/§10.
- **Next run:** first unticked box is 387 (`--stop` with no lock file must refuse the name sweep).
- No blockers, no [TRIAGE].

## 03:4x PT 0.3.101 §3b row 385 ticked — operator `peers` reads the network table (code + tests + live surface)

- **A0 (CI):** HEAD `a4685d0a` (docs commit) ⇒ 0 runs (expected, paths-ignore). Code sha `5e57125c` run `47964172178` still **in_progress** (started 01:37:55Z, updated 02:55:46Z — windows `Build + test gpn-node (release)`); ~2 h but the box worked this run is §3b code, not a build/publish step, so **not cancelled, not waited on**.
- **§3b box 385 ticked:** `0f38d637` is an ancestor of build sha `5e57125c` (verify merge-base). `cargo test --lib -- nodestatus` ⇒ 7 passed/0 failed (incl. live-1-vs-sync-0); `scripts/tests/test-incident-alarm.py` ⇒ 57 checks/0 failed. Alarm exercised on the exact regression state via a fake RPC (`system_health peers:0`, `system_peers` 2) ⇒ `peers=2 … ok: no incident conditions`; negative control (`system_peers []`) ⇒ `ALARM peers … peers 0 < 2`. Live: `GET :8093/status` ⇒ `peers: 2` while height moved 432394→432396.
- Checklist now 31/66; §5 (attestation-for-published-digest), §7 cut and §7b/§7c/§8/§9/§10 remain, plus §3b rows 386–390/394.
- **Next run:** poll `47964172178` once — if `completed/success`, run `scripts/release-cut.sh`; else continue §3b (386 next).
- No blockers, no [TRIAGE].

## 19:2x PT 0.3.101 §5 cosign verify ticked; cut attempted and correctly refused by the CI guard

- **A0 (CI):** HEAD `274092b3` (docs commit) ⇒ 0 runs (expected, paths-ignore). Code sha `5e57125c` run `47964172178` is **in_progress**: job `147150126381` `Build + unit tests (windows, self-hosted)` started 02:55:45Z on `DESKTOP-DPJR60M-build`, step 7 `Build + test gpn-node (release)` in progress — **~30 min in, not stale** (<90 min), so not cancelled, not waited on. All other jobs of that run green (secret-scan, fmt+clippy, linux build+test 34 steps).
- **§5 box ticked — cosign `verify-blob` both assets:** windows zip sha256 `cb070c50…fb3d9` ⇒ `Verified OK`; linux tar.gz sha256 `cd467698…b4288f7` ⇒ `Verified OK` (keyless, private-repo path, workflow-identity regexp). Checklist now 30/66.
- **§7 cut attempted:** `scripts/release-cut.sh --version 0.3.101 --timeout 300 --yes` ran steps 1–3 (both assets downloaded and sha256-matched the API digests, version read from the bundle stamp = 0.3.101) and then **aborted by design**: `ABORT: CI for 5e57125 is 'in_progress:None' -- refusing to sign an unverified build` (rc 1; lock released). That is the guard doing its job, not a failure — the cut waits for the windows CI job.
- **Next run:** poll `47964172178` once; when `completed/success` re-run the cut, then §5 attestation-for-published-digest, §7b/§7c/§8 (`--verify-published`), §9, §10 + §3b live proofs (rows 385–390, 394).
- No blockers, no [TRIAGE].

## 18:5x PT 0.3.101 windows build COMPLETE — §5 build/attestation verified, ended before cut

- **A0 (CI):** HEAD `8e91835f` — one run `47974215346` `pending` (docs-commit CI, single-slot). Not blocked on; per A0 note and continue.
- **§5 windows build box ticked:** `release-windows.yml` run `47964318852` **completed success** (01:38:59Z→02:55:44Z). `windows-latest` `gpn-windows.zip` **264,582,582 B** (02:55:37Z) + `.bundle` 9,033 B; downloaded+hashed ⇒ sha256 `cb070c505159d33710b06d63d06…`; extracted `gpn-node.exe` 71,235,584 B carries `GPN_SEAL_LEASE` ×1, `[slot] height `, `0.3.101` ×5.
- **Same-SHA box ticked:** linux `47964312987` and windows `47964318852` both `head_sha 5e57125c210d…075d`.
- **Attestation-ordering box ticked:** repo `visibility=private` ⇒ cosign path; run steps 22 sign → **23 provenance gate** → 24 publish, gate precedes publish and is unconditional.
- **cosign verify-blob against the published zip bundle ⇒ `Verified OK`** (rc 0, keyless/private path, `certificate-identity-regexp` on `release-windows.yml`).
- **Not ticked yet (need §7 publish):** §5 attestation-exists/verify-against-`releases.json` boxes, and §7/§7b/§7c/§8/§9/§10. Checklist 28/66; §5 6/10.
- **Ended before the cut** per stop-after-one-box + dispatch-and-end; **next run: §7 cut** (`release-cut.sh`), then §7b/§7c/§8/§9/§10 (rows 385–390 + 394 live proofs).
- No blockers, no [TRIAGE]. Docs-only commit, no CI run spent (the pending run is the earlier docs commit).


- **A0 (CI):** HEAD `d6d0ca61` is the audit docs commit ⇒ **0 runs** (expected). Code sha `5e57125c` CI `47964172178` — the single-slot runner was busy; the earlier CI `47954607010` (sha `1909c3b3`) **completed success at 02:13:28Z**, freeing it.
- **§5 windows box:** `release-windows.yml` run `47964318852` is now **in_progress since 02:13:30Z** on `DESKTOP-DPJR60M-build` (online, busy=true). It was queued for 35 min behind box 3's CI, not stalled. Build takes 40–75 min ⇒ **not waited on** per the dispatch-and-end rule. Box 1 (`DESKTOP-USBUADL`) still `offline` (known 378b).
- **No tick, no dispatch, no cut this run** — the box being worked (windows build) started 4 min ago (<90 min, not stale), so no cancel/re-dispatch. Next run polls `47964318852` once; on success → §5 same-SHA/attestation, then §7 cut → §7b/§7c/§8/§9 → §3b/§10 live proofs (rows 385–390 + 394).
- No blockers, no [TRIAGE]. Docs-only commit.

## 18:1x PT AUDIT — fixed 1 (disk), 1 known-attention (box 1 offline)

**Verdict: clean/fixed.** Everything that should run is running; chain advancing; disk cleaned 3 G. Box 1 offline is the known 378b condition, unchanged. 0.3.100 not yet filed is deliberate (its §10 rides 0.3.101), not a fault.

- **Disk (measured first):** `/` **108 G free / 439 G (75 %) → 111 G free (74 %)** — cleaned 3.0 G. Removed `/tmp/gpn098` (1.4 G, 0.3.98 verification extraction, 22 h old, `lsof +D` empty), `/tmp/rel099` (1.1 G, 0.3.99 Windows artifacts, 15.5 h old, superseded by published 0.3.100, `lsof` empty), `~/.cache/gpn-release-cut` (592 M, re-downloadable). Deliberately kept: `/tmp/scan03100` (2.1 G), `/tmp/rel100` (1.6 G), `/tmp/cutcheck` (592 M), `/tmp/wv` (253 M) — all <12 h; `/tmp/a101` (443 M) is the **in-flight 0.3.101 build**. `~/.ci-cache` 61 G untouched (owner: keep). No `cargo`/`rustc` running; no `target/debug` touched (free was ≥20 %).
- **Units:** 10 enabled GPN services all `active running` (accesspoint, diffusion, explorer, faucet, finetune, fleet-directive, fleet, oracle, provider-heartbeat, provider). No enabled-but-dead unit. `gpn-node.service` disabled (expected).
- **Ports:** 9944 / 8092 / 8093 / 8099 / 11434 all LISTEN; `:8093/status` and `/health` → 200; `:8099/` → 200; `:11434/api/version` → 0.34.3.
- **Chain:** `system_chain`⇒"GPN Public Testnet", `system_version`⇒**0.3.100**, block **432001→432002→…→432011** advancing, **2 peers**, journal shows `Idle (2 peers)`, `Imported #432011`, sealer active (`Prepared block for proposing at 432012`).
- **Logs:** `journalctl --user -u gpn-fleet -n 300` → 300 lines, 0 matches for panic/Reason:/banned/Incompatible pruning/taskkill/error/fail. `~/.gpn/update/update-attempts.json` last = **0.3.100 confirmed, 1 attempt, reason ""**. Release loop cron `feff1358…` last run **status ok**.
- **Resources:** free mem 24 Gi (31 Gi total), load 1.89, GPU 1556/8188 MiB @ 100 % (providers working). No fault.
- **Release record:** site `releases.json` 0.3.100 (published 00:32Z), running node 0.3.100, GPN-LIST has 7 `0.3.100` rows, `docs/releases/0.3.100.md` exists with **7 §10 boxes open**. 0.3.100 is **not** in INDEX/archive — expected: its §10 (388/389 proofs) rides 0.3.101, which is the live build now (`Cargo.toml` 0.3.101, Windows runner `busy=true`). Not filing a checklist with open boxes.
- **Box 1 / runners:** `scripts/box1.sh` → `ssh rc=255` (SOCKSv5 general failure) — box 1 off the tailnet since 2026-12-06, known 378b, no change; `DESKTOP-USBUADL` offline, `DESKTOP-DPJR60M-build` online busy=true (0.3.101 build). Recorded, not re-filed.
- **Top 5 hidden consumers (measured):** `~/.ci-cache` 61 G · `~/gpn-loop/gpn-node/target` 22 G (debug 12 G / release 11 G) · `~/gpn-loop/gpn-agent/target` 22 G (debug 8.8 G / release 13 G) · `~/.cache/huggingface/hub` 53 G (models, owner: keep) · `~/.openclaw/workspace/shared` 15 G. `agents/main/sessions` 491 M, `cron/runs` 35 M, `/tmp` 7.6 G→4.6 G. No decision needed — free is 25 %.
- **Did not act:** release build in flight (Windows runner busy) ⇒ no service restart, no verification tarball a live job may read, no publish. No `[TRIAGE]`; box-1 outage already tracked in NEEDS-TRIAGE.

## 18:0x PT 0.3.101 §0e/§1/§2/§3/§4/§5(2)/§6 ticked — linux artifact verified, windows build still queued

- **A0 (CI):** HEAD `9cd80979` is docs-only ⇒ **0 runs** (expected). Code sha `5e57125c` ⇒ CI `47964172178` **pending, 0 jobs** — queued behind box 3's single-slot runner, which is `busy=true` finishing CI `47954607010` (sha `1909c3b3`) job `147101235016` step 8 `Build + test gpn-agent (release)`, `in_progress` since 01:18:15Z and progressing. Contention, not a fault; not waited on, not cancelled.
- **§0e (3/3), §1 (3/3), §2 (6/6), §3 (4/4), §4 (4/4) ticked** with evidence: stranger gate n/a (box 3 live on 0.3.100, box 1/box 4 off the tailnet — re-measured); `cargo test --release -p gpn-node --bin gpn-node -- seal_slot` ⇒ 7 passed; `cargo fmt --all -- --check` rc 0 both crates; `bump-version.py --check` ⇒ `lockstep: 16 manifest(s) and 15 lockfile entries agree`; `test-seed-parity.py` ⇒ PASSED 7/7; both call sites grep as `seal_right_here(…, metadata.best_hash, …)` (`service.rs:4242`, `:4437`).
- **§5:** linux build `47964312987` **completed success** (13m44s); `linux-latest` asset `gpn-linux.tar.gz` 355,662,355 B, sha256 `cd467698…b4288f7`. Windows `47964318852` **still queued** — box 1's runner `offline`, box 3's runner busy. No second dispatch.
- **§6 (2/2):** extracted `gpn-node` from the published asset ⇒ `gpn-node 0.3.101`; contains `GPN_SEAL_LEASE` (×1) and `[slot] height `.
- **Next run:** poll `47964318852` once; on success §5 remaining (same-SHA/attestation), then §7 cut, §7b/§7c/§8/§9/§10 (rows 385–390 + 394 live proofs ride §10).
- No blockers, no [TRIAGE]. Checklist 25/66; docs-only commit, no CI run spent.

## 17:5x PT 0.3.101 CRITICAL cut — row 389's lease never held in the field; wiring fixed

- **A0 (CI):** HEAD `71a6e587` (canary docs) ⇒ 0 runs. New code sha `5e57125c` has CI run `47964172178` **pending** (single-slot runner busy) — not waited on.
- **0.3.100 §7c boxes 2–3 ticked:** auto-timer published `website/canary.json` in commit `0ae55fde`; live URL returned `"version":"0.3.100"` twice, 10 s apart.
- **0.3.100 §8 ticked (all 4):** `release-cut.sh --verify-published --version 0.3.100` exit 0 — linux 355,484,390 B `3a2fd6d3…f6ca06`, windows 264,578,291 B `65655eaa…f3b2da`, `PASS`. `download.html` live serves 0.3.100.
- **0.3.100 §9 ticked (all 4):** box 3 (non-canary) self-updated 17:07→17:12 PT (`C:\gpn\update.log`: check → forced stop → install versions/0.3.100 → copied 68 binaries → `CONFIRMED 0.3.100 is running … after 18 s`); `(Get-Process gpn-node).Path` = update/current; RPC `system_version`⇒0.3.100; versions dir holds both 0.3.100 and 0.3.99.
- **§10 live acceptance caught a real defect (row 389/394):** on 0.3.100, block authors still alternate `664c…`/`f063…`/`8afd…` block by block (heights 431836–431850; 431846 built on 8afd's 431845 by 664c). Cause from the node's own log: `metadata.pre_hash` = the **proposed block's own hash** (`GPU sealed block: pre_hash=0x7d7d7f87…` equals `Prepared block for proposing at 431672 hash: 0x7d7d7f87…`), so `client.header(pre_hash)` never resolved and `seal_right_here` always answered `Open`.
- **Fix + critical cut 0.3.101 (commit `5e57125c`):** both miner loops now pass `MiningMetadata::best_hash` (the real parent). `cargo check` clean; seal_slot 7/7; CI-flag clippy exit 0. Bumped 0.3.100→0.3.101, CHANGELOG written, checklist generated, **build dispatched** (linux `47964312987`, unix `47964316043` skipped/macos, windows `47964318852`) — end of run, no waiting.
- **Still open on 0.3.100:** §10 boxes 1–3 (they need 388 catch-up convergence and a 389 partition test, now only provable on 0.3.101) — 0.3.101 carries rows 385–390 + 394; its own checklist drives the remaining proofs.
- No [TRIAGE]. Box 1 remains offline (tailnet + public IP unreachable); box 3's runner is the only Windows runner right now.

## 16:57 PT 0.3.100 §7c box 1 — canary proof generated from the RUNNING node, first channel-lane proof

- **A0 (CI):** HEAD `229efb3d` (loop-log docs commit) is docs-only ⇒ 0 runs (expected).
- **§7c box 1 ticked with evidence:** the canary node now runs `system_version` ⇒ `0.3.100` (self-updated since the 16:46 note). Sent a post-update **channel** job `POST :8092/v1/chat/completions {"model":"llama3.2:1b","mode":"channel","max_tokens":8}` ⇒ `{"gpn":{"payment":"channel","job_id":"1796691460010","channel_id":17}}`. `canary-report.py --auto --min-job-id 6628` ⇒ `canary proof: 0.3.100 confirmed by the running node (system_version)` + `job #1796691460010 is Completed for 5ENqSp5Q… (channel lane)`, wrote `{"version":"0.3.100","payment":"channel","job_id":1796691460010}`. This is the **first proof earned on the channel lane** — before it, `canary-auto.sh` logged `no Completed job after #6628`; the AP now merges `channel_jobs` rows into `GET /jobs` with `payment:channel` (row 386's fix, live on the 0.3.100 AP).
- **Next:** §7c box 2 (`canary-publish.sh --report`, quote commit sha) — the `gpn-canary-auto.timer` (next tick 16:57/17:07) will publish it automatically now that a qualifying job exists; box 3 polls the live URL. Then §8 verify-published, §9 fleet self-update, §10 sign-off, §10b timing, §0b filing.
- No blockers, no [TRIAGE], nothing needs Jeremy.

## 16:46 PT 0.3.100 §7b DONE — every version surface agrees on 0.3.100

- **A0 (CI):** HEAD `8cc3b3b8` is docs-only ⇒ 0 runs (expected). Previous release run `47901621966` completed `success`.
- **§7b, four boxes ticked with evidence (commit `111b1325`, docs-only):**
  - `releases.json` ⇒ `0.3.100` polled twice 10 s apart; `download.html` static fallback bumped 0.3.99→0.3.100; `docs/run-a-node` + `docs/downloads` stamps moved to release 0.3.100 / spec 55 / block 431,667 (2026-12-08 00:37Z) and regenerated with `scripts/build-site-docs.py` (diff = the two stamp lines only); `seeds.json` has no version field (n/a).
  - GitHub: `jeremyzguo` and mirror `crewlyllc` both serve `gpn-linux.tar.gz` 355,484,390 B `3a2fd6d3…` and `gpn-windows.zip` 264,578,291 B `65655eaa…`; `network.json` `latest_version` = 0.3.100.
  - Surfaces agree with the binary: the asset extracted from the manifest's own bytes reports `gpn-node 0.3.100`.
  - No capability in this bundle (rows 385–390 are all fixes) ⇒ discoverability box n/a.
  - Live re-poll after the Cloudflare deploy: `download.html` ⇒ `0.3.100`, `docs/run-a-node` ⇒ `release 0.3.100`.
- **Next run:** §7c canary proof. `canary.json` still names `0.3.99` (job 6628) and the canary host's node runs 0.3.99, so `canary-auto.sh` cannot publish 0.3.100 until the canary node itself updates — that is §9's first instance. Then §8 verify-published, §9 fleet self-update, §10 sign-off, §10b timing, §0b filing.
- No blockers, no [TRIAGE], nothing needs Jeremy.

## 16:35 PT 0.3.100 §7 CUT AND PUBLISHED — releases.json serves 0.3.100

- **A0 (CI):** HEAD `0cfafaf0` is docs-only ⇒ 0 runs (expected). Run `47901621966` (sha `febb6a87`) was `in_progress` at the start (windows job 75 min); runner `DESKTOP-DPJR60M-build` online+busy and box 3 SSH showed live `rustc` children at 16:19 PT ⇒ progressing, no cancel. It reached **`completed: success` at 00:26Z** (step 7 node 46 min, step 8 agent ~57 min).
- **§7 — three boxes ticked with evidence:** `scripts/release-cut.sh --version 0.3.100 --timeout 300` exit 0, `released 0.3.100 — https://gpncoin.ai/releases.json`. Both assets mirrored to `crewlyllc/gpn_coin` with digests re-verified (`3a2fd6d3…` linux 355,484,390 B; `65655eaa…` windows 264,578,291 B), 4c anonymous GET 206 + sha256 match on both, signed manifest commit **`1909c3b3`** pushed. `network.json` line 25 ⇒ `0.3.100` in the pushed tree. `releases.json` polled 00:34:14Z and 00:34:24Z ⇒ `0.3.100` both times.
- Checklist ticks committed as `9d95876d` (docs-only, no build).
- **Next run:** §7b (site/GitHub version surfaces, capability discoverability), then §7c canary, §8 verify-published, §9 self-update, §10 sign-off.
- No blockers, no [TRIAGE], nothing needs Jeremy.

## 15:38 PT 0.3.100 §7 still gated on CI — windows job healthy and mid-agent-build, nothing tickable

- **A0 (CI):** HEAD `daab32f5` is docs-only ⇒ `total_count 0` runs (expected, no wait). Release run `47901621966` (sha `febb6a87`) is still **in_progress** at 23:38Z. Job detail from the API: `fmt + clippy`, `secret-scan`, `linux`, `audit`, `GPU testnet` all `success`; `Build + unit tests (macos, manual)` `success` 22:43:20Z→23:18:38Z; `Build + unit tests (windows, self-hosted)` id `147040309564` **in_progress** on `DESKTOP-DPJR60M-build` — step 7 `Build + test gpn-node (release)` **success** 22:44:23Z→23:30:04Z (46 min), step 8 `Build + test gpn-agent (release)` started 23:30:04Z, 8 min in. That is normal progress, not a stall (the first attempt's node step took 41 min, so 46 is in range).
- **§7 `release-cut` — first unticked box, not tickable.** `scripts/release-cut.sh` line 494 refuses any verdict but `completed:success`; run is 55 min in, under the 90-minute stale threshold, so no cancel/redispatch. Every remaining 0.3.100 box (§7/§7b/§7c/§8/§9/§10) consumes the cut's artefacts.
- **Next run:** ask GitHub once for run `47901621966`; on `completed:success` run `scripts/release-cut.sh --version 0.3.100 --timeout 300` in the background and end the run; on `failure` read the failing job's log, quote the line, classify and fix.
- No [TRIAGE], nothing needs Jeremy.

## 15:20 PT 0.3.100 §7 still gated on the release-run's two remaining jobs — nothing tickable, run ended

- **A0 (CI):** HEAD `9004004f` is docs-only ⇒ no run for it (expected). Run `47901621966` (sha `febb6a87`) is **in_progress**, 35 min in: `windows, self-hosted` on `DESKTOP-DPJR60M-build` (runner online, busy — started 22:43:17Z) and `macos, manual` (continue-on-error); the five other jobs are `success`.
- **§7 `release-cut` — not ticked, and cannot be yet.** `scripts/release-cut.sh` line 494 aborts on any verdict other than `completed:success`; with the run in progress it aborts by design. 35 min < the 90-minute stale threshold, so no cancel/redispatch — waiting is correct here.
- **All remaining 0.3.100 boxes are §7/§8 publish steps** (release-cut, network.json, releases.json ×2, site/GitHub version surfaces, canary, --verify-published, self-update). Every one consumes the cut's artefacts, so none can be worked while the run is incomplete. No code/docs work is permitted mid-release.
- **Box 1 runner `DESKTOP-USBUADL` still offline** (environment): runners API shows `offline`, and the old `scripts/box1.sh` helper is no longer in the tree. Not blocking this release — the windows build is on box 3's runner.
- **Next run:** ask GitHub once for run `47901621966`; on `completed:success` run `scripts/release-cut.sh --version 0.3.100 --timeout 300` in the background and end the run; on `failure` read the failing job's log, quote the line, classify and fix.
- No [TRIAGE], nothing needs Jeremy.

## 15:03 PT 0.3.100 §7 release-cut still gated on CI — re-run in flight, nothing to tick

- **A0 (CI):** HEAD `9c8b612d` docs-only ⇒ no run for it (expected). The release build's run `47901621966` (sha `febb6a87`) is **in_progress**, 15 min in: `windows, self-hosted` re-run on `DESKTOP-DPJR60M-build` (started 22:43:17Z), `macos, manual` on a GitHub-hosted runner (continue-on-error); the other five jobs (fmt+clippy, secret-scan, linux, audit, GPU testnet) are already `success`.
- **§7 `release-cut` — not ticked, cannot be.** `scripts/release-cut.sh` line 494 refuses any verdict other than `completed:success` (`ABORT: CI for febb6a8 is '<status>'`), so with the run in_progress the cut aborts by design. Not a failure: waiting on the re-run, per A0 no blocking. Dispatching would only re-abort.
- **Box 1 is still down** (environment): `box1.sh hostname` ⇒ `unreachable over the tailnet (ssh rc=255)` after 2 attempts; SOCKSv5 general failure. Harmless for this run (the windows re-run is on box 3's runner), but the final windows build of later versions still wants box 1.
- **Next run:** ask GitHub once for run `47901621966`; if `completed:success`, run `scripts/release-cut.sh --version 0.3.100 --timeout 300` in the background and end the run (it takes ~15 min); if `failure`, read the failing job log, quote the line, fix, re-run.
- No [TRIAGE], nothing needs Jeremy.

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

## 21:3x PT 0.3.101 §7 attestation hand-check green; release-cut dispatched (detached)
- §7 box 1 ticked: cosign verify-blob `Verified OK` on both cached assets against the API digests
  (`windows cb070c50…`, `linux cd467698…`); CI `47964172178` on build sha `5e57125c210d` success.
- `scripts/release-cut.sh` launched detached (`/tmp/release-cut-0.3.101.log`, rc file
  `/tmp/release-cut-0.3.101.rc`). Not waited on: next run reads the result and ticks §7/§7b.
- Next: 0.3.101 published ⇒ deploy both boxes ⇒ tick §3b 389 (10-min partition), 390 (Windows
  updater restart), 394 (one author per height), then §8–§10.
## 22:1x PT [TRIAGE] 0.3.101 published + deployed on both boxes; lease holds, but it stalls the chain
- Published: `scripts/release-cut.sh --version 0.3.101` rc 0 — signed commit `37350857`, mirror verified
  (linux 355,662,355 B `cd467698…`, windows 264,582,582 B `cb070c50…`). §7/§7b/§8 green
  (`--verify-published` rc 0, site + GitHub + binaries agree 0.3.101).
- Deployed: canary host updated itself 21:46→21:48 (`confirm: process=up rpc=yes 24s version=0.3.101`,
  `confirmed 0.3.101 is running`); canary proof job #1796702523598 (channel) → `canary.json` 0.3.101
  commit `5a6c35fa`; box 3 updated unattended 21:52→21:57 (`CONFIRMED: 0.3.101 is running … after 16 s`).
- Ticked: §5 attestation box, §7 (4), §7b (4), §7c (4), §8 (4), §9 (4), §3b 394, §10 box 1.
- Row 390 ticked: forced-stop→restart→CONFIRMED observed on box 3. Residual found + repaired:
  `C:\gpn\update-and-restart.ps1` was dated 2026-11-20 (updates never rewrote it, so the `--prepare`
  download-while-running fix never reached the box); ran `install.ps1 -UpdateTaskOnly` — wrapper now has
  `$updater --prepare` before the stop. Follow-up row needed: the updater itself should refresh the wrapper.
- **[TRIAGE] 389-lease-liveness**: the lease works (`[slot] height … the lease is held by 0x… (parent author);
  not sealing this height` on BOTH boxes) but it is "parent author", so the chain runs at the holder's rate —
  the holder is `5FCwsMfVbP…`/`0x8afdd4ed…`, the EJECTED out-of-service box on an old build. Measured import
  gaps 406 s then 336 s, head 432905 frozen >10 min vs a 15 s target. Options: A keep (stalls), B bound the
  window to ~2 block times, C B + no lease for ejected providers (recommended), D stop the ejected box's node.
  Row 389 stays IN-PROGRESS/AWAITING-OWNER; the 10-min partition rig is written (`/tmp/row389-rig.sh`) but not
  run — a third authority holds the lease, so it would measure nothing.

## 00:2x PT A0 + status — 0.3.101 filed, nothing to tick; stall re-measured; tree busy elsewhere
- **A0 (CI):** HEAD `ae2ce3a8` is docs-only ⇒ `total_count 0` runs (expected, no wait).
- **0.3.101:** `docs/releases/archive/0.3.101.md` has **0 unticked boxes**, `releases.json` serves
  `0.3.101` (published 2026-12-08T05:44:08Z), host `system_version` ⇒ `0.3.101`. Section A has no
  box to work; section B's items were already marked COMPLETE.
- **389 (IN-PROGRESS, AWAITING-OWNER `389-lease-liveness`):** re-measured live, still stalling —
  head froze at `432952`→`432953` for >3 min (0 blocks in a 90 s probe at 08:18–08:20Z);
  `journalctl --user -u gpn-fleet` shows **25** `[slot] height 43295x: the lease is held by
  0x8afdd4ed… (parent author); not sealing this height` lines in 25 min. Holder is still the
  ejected 0.3.99 box. No live change made (the safety/liveness trade is the open question).
- **Batch:** 3 NEW rows (391, 392, 396) < 5 ⇒ no version opened, per the five-fix policy.
- **Tree note (not mine):** `gpn-node/node/src/{service,seal_slot}.rs`, `docs/NEEDS-TRIAGE.md`,
  `docs/pools.json` are dirty in `~/gpn-loop` from a **concurrent writer** (a `cargo check` under
  pid 115917, parent = openclaw-gateway, started 00:19:50) implementing the lease takeover
  (`LEASE_TAKEOVER_FLOOR_PER_HOUR` / `LEASE_STALL_SECS`). Nothing committed or reset this run, so
  that work is intact — next run must NOT `git reset --hard` without checking `git status` first,
  and must not commit someone else's half-finished tree.
- No new [TRIAGE]; `389-lease-liveness` (raised 06:1xZ) remains the open question.
