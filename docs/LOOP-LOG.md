## 17:50 PT 0.3.107 checklist box 11 — §2 no off-by-default flags; 5/6

- **A0 CI:** `origin/main` HEAD `9a23b101` (docs checklist commit) — GitHub runs API for that full SHA ⇒ `total_count: 0` (docs-only by design, `ci.yml` paths-ignore); nothing red, nothing waited on.
- **Checklist 0.3.107 box 11 ticked:** §2 "Nothing new is off by default behind a flag nobody sets" — grepped the five item commits (77ee8c9e 416, f55cde12 417, e56331cc 418, b1050a66 419, 7a55211a 421): no added `env::var`, `cfg(feature…)`, `GPN_*` toggle, `ENABLE` or flag line; every change is unconditional on the live path. §2 now 5/6.
- No blockers, no triage. Next run works checklist box 12 (§2 change is in the tree about to be released).

## 17:32 PT 0.3.107 checklist box 10 — §2 call-site grep green; 4/6

- **A0 CI:** `origin/main` HEAD `1b67f528` (docs checklist commit) — GitHub runs API for that full SHA ⇒ run `49436940650` `CI` **in_progress** (not concluded, started 01:17 UTC); not waited on (box worked is docs/checklist, not a build/publish step).
- **Checklist 0.3.107 box 10 ticked:** §2 "A call site exists for anything new — grep the caller, not the definition" — every changed symbol has a live (non-test) caller: 416 `refine_legacy_refusal` at `gpn-agent/src/onboard.rs:598-600` in `run_entry` → `gpn-agent/src/bin/gpn_node.rs:6815` (+ `gpn_register.rs:296`); 417/418 `SealWatch::new` at `gpn-node/node/src/service.rs:4441` in `spawn_gpu_miner`, `watch.update` :4490, `watch.solved` :4535; 419 `format_clock_state` at `service.rs:3524` in `gpu_collapse_context`, called :4497/:4547/:4603; 421 `Write-HiddenUpdate` called at `install.ps1:3849` and :4308, task XML `<Command>wscript.exe</Command>` + `"__HIDDEN__"` (:2492-2493, replaced :2511). §2 now 4/6.
- No blockers, no triage. Next run works checklist box 11 (§2 nothing off by default behind a flag).

## 17:10 PT 0.3.107 checklist box 9 — §2 full affected suites green; 3/6

- **A0 CI:** `origin/main` HEAD `82c82cb7` (docs loop-log commit) — GitHub runs API for that full SHA ⇒ `total_count: 0` (docs-only by design, `ci.yml` paths-ignore); nothing red, nothing waited on.
- **Checklist 0.3.107 box 9 ticked:** §2 "Full affected suites run, not just the new test" — run this turn 2026-12-14 17:1x PT: gpn-agent lib suite ⇒ **983 passed / 0 failed** (16 ignored); gpn-node bin suite ⇒ **378 passed / 0 failed** (3 ignored); update-path PS suites (`test-update-confirm` FAILURES: 0, `test-update-defer`, `test-update-exit-cause`, `test-update-shutdown`, `test-update-start-after-stop`, `test-update-task-elevation`) ⇒ PASS; `test-autostart-installers.sh` ⇒ `all autostart/installer assertions passed`. §2 now 3/6.
- No blockers, no triage. Next run works checklist box 10 (§2 call-site grep).

## 16:55 PT 0.3.107 checklist box 8 — §2 fmt + clippy (-D warnings) clean; 2/6

- **A0 CI:** `origin/main` HEAD `6b583bde` (docs checklist commit) — GitHub runs API for that full SHA ⇒ `total_count: 0` (docs-only by design, `ci.yml` paths-ignore); nothing red, nothing waited on.
- **Checklist 0.3.107 box 8 ticked:** §2 "cargo fmt --check clean; clippy with CI's `-D warnings` clean" — re-run this turn 2026-12-14 16:5x PT on the release tree with CI's pinned rustc 1.98.1: `cargo fmt --all -- --check` in gpn-node ⇒ rc 0, in gpn-agent ⇒ rc 0; `cargo clippy --release --workspace --all-targets -- <CI CLIPPY_ALLOWS> -D warnings` (CARGO_TARGET_DIR=~/.ci-cache/gpn-node-target) ⇒ rc 0; gpn-agent `--release --all-targets` (gpn-agent-target) ⇒ rc 0. Previous tick self-checked: `cargo test --release --lib onboard::` ⇒ 23 passed / 0 failed; `cargo test --release --bin gpn-node -- a_slot_flicker` ⇒ 1 passed. §2 now 2/6.
- No blockers, no triage. Next run works checklist box 9 (§2 full affected suites).

## 16:27 PT 0.3.107 checklist box 7 — §2 "The test passes" ticked (1/6); all five rows' tests re-run green this turn

- **A0 CI:** `origin/main` HEAD `a1d15811` (docs checklist commit) — runs API for that SHA returned no workflow runs (docs-only by design, `ci.yml` paths-ignore); nothing concluded red, nothing waited on.
- **Checklist 0.3.107 box 7 ticked:** §2 "The test passes" — re-run this turn 2026-12-14 16:3x PT: `cargo test --lib onboard::` ⇒ **23 passed / 0 failed** (416); `cargo test --bin gpn-node -- tests::a_slot_flicker` ⇒ **1 passed** (417); `cargo test --bin gpn-node -- tests::the_drivers_own_units_are_not_doubled` ⇒ **1 passed** (419); `cargo test --bin gpn-node -- seal_watch_tests` ⇒ **15 passed / 0 failed** (418); `pwsh test-update-task-elevation.ps1` ⇒ `RESULT: PASS (all checks)`; `bash scripts/tests/test-autostart-installers.sh` ⇒ `all autostart/installer assertions passed` (421).
- No blockers, no triage. Next run works checklist box 8 (§2 fmt/clippy).

## 16:07 PT 0.3.107 checklist box 6 — §1 cannot-be-tested box ticked; §1 DONE (3/3), all five rows testable and re-run green

- **A0 CI:** `origin/main` HEAD `27ad81e3` (docs checklist commit) — runs API for that SHA returned no workflow runs (`total_count: 0`, docs-only by design, `ci.yml` paths-ignore); nothing concluded red, nothing waited on.
- **Checklist 0.3.107 box 6 ticked:** §1 "If the change cannot be tested, stop and tell Jeremy" — **n/a**, all five rows are testable and tested locally, re-run this turn: `cargo test --lib onboard::` ⇒ **23 passed / 0 failed** (416); `cargo test --bin gpn-node -- a_slot_flicker` ⇒ **1 passed** (417); `... -- the_drivers_own_units_are_not_doubled` ⇒ **1 passed** (419); `... -- seal_watch_tests` ⇒ **14 passed / 0 failed** (418); `pwsh test-update-task-elevation.ps1` ⇒ `RESULT: PASS (all checks)` and `test-autostart-installers.sh` ⇒ `all autostart/installer assertions passed` (421). §1 marked **DONE 2026-12-14 (3/3)**.
- No blockers, no triage. Next run works checklist box 7 (§2 Implement — test passes).

## 15:49 PT 0.3.107 checklist box 5 — §1 test-failing-output box ticked (2/3); red-before reproduced for row 419, tests re-run green for 416/417/418/421

- **A0 CI:** `origin/main` HEAD `76522ed5` (docs PROCEDURES commit) — runs API for that SHA `total_count: 0` (docs-only by design, `ci.yml` paths-ignore); nothing concluded red, nothing waited on.
- **Checklist 0.3.107 box 5 ticked:** §1 "Write the test that fails now. Paste the failing output." — **419 `the_drivers_own_units_are_not_doubled` red-before reproduced this turn**: temporarily reverted `strip_unit` to a no-op ⇒ `left: "not throttled, clocks 2730 MHz/3120 MHz MHz, 62C, [N/A]" / right: "not throttled, clocks 2730/3120 MHz, 62C, [N/A]"`, 0 passed / 1 failed; restored ⇒ 1 passed. Green re-runs this turn: `cargo test --lib onboard::` 23/0 (416), `cargo test --bin gpn-node -- a_slot_flicker seal_watch_tests the_drivers_own_units` 15+1 passed (417/418/419), `test-update-task-elevation.ps1` RESULT PASS + `test-autostart-installers.sh` all passed (421). 417/418/416/421 before-states cited from their own fix commits.
- No blockers, no triage. Next run works checklist box 6 (§1 cannot-be-tested statement).

## 15:27 PT 0.3.107 checklist box 4 — §1 behaviour-names box ticked (1/3); items 416/417/418/419/421 named with observable proofs

- **A0 CI:** `origin/main` HEAD `1d0bea4b` (docs §0 commit) — runs API for that SHA `total_count: 0` (docs-only by design, `ci.yml` paths-ignore); nothing concluded red, nothing waited on.
- **Checklist 0.3.107 box 4 ticked:** §1 "Name the behaviour in one sentence, and the machine-observable thing that proves it" — each bundled row mapped to its observable: 416 `refine_legacy_refusal` + `a_legacy_bad_proof_is_refined_into_the_cause_a_stranger_can_act_on`; 417 `a_slot_flicker_does_not_restart_the_search_or_silence_the_solve` (`service.rs:5445`); 418 `{batches} nonce window(s) vs the {M} this target expects` (`service.rs:3830`); 419 `format_clock_state` strips driver `MHz` (`service.rs:3620`); 421 `wscript.exe hidden-update.vbs` (`install.ps1:143`, test H checks). All six commits (`77ee8c9e`, `f55cde12`, `1eb5d5b9`, `e56331cc`, `b1050a66`, `7a55211a`) verified ancestors of HEAD `1d0bea4b`. §1 now `(1/3 - test-failing-output unchecked)`.
- No blockers, no triage. Next run works checklist box 5 (§1 test-failing-output box).

## 15:07 PT 0.3.107 checklist box 3 — §0e lifecycle-statement box ticked; §0e 3/3 DONE (no clean Windows guest, box1/box3 live at 0.3.106)

- **A0 CI:** `origin/main` HEAD `a255b1fd` (site FAQ commit) — run **49413949046** (`CI`) concluded **cancelled** (superseded by the concurrency group, not a failure); run **49405155992** on `ffde346c` still **in_progress** (~59 min) — not waited on (box worked is docs/checklist, not build/publish).
- **Checklist 0.3.107 box 3 ticked:** §0e "If the lifecycle cannot be run this release, say so in the checklist and why" — re-measured this turn 15:0x PT: box 1 ⇒ `gpn-node.exe 0.3.106`, box 3 ⇒ `gpn-node.exe 0.3.106`; both live fleet nodes, no clean guest. §0e marked **DONE (3/3)**.
- No blockers, no triage. Next run works checklist box 4 (§1 test first).

## 14:47 PT 0.3.107 checklist box 2 — §0e failure-cause box ticked (row 416 refinement in tree; 23/23 + 17/17)

- **A0 CI:** `origin/main` HEAD `c8296f18` (list commit, docs-only) — runs API `total_count: 0` by design (`ci.yml` paths-ignore); nothing concluded red, nothing waited on.
- **Checklist 0.3.107 box 2 ticked:** §0e "Every step failure names a cause a stranger can act on" — legacy `BadProof` refusal now refined from freshly re-read `EntryStatus` (`refine_legacy_refusal`/`is_legacy_refusal`, `gpn-agent/src/onboard.rs`, commit `77ee8c9e`, bundled as row 416). Evidence: `cargo test --lib onboard::` ⇒ 23 passed / 0 failed incl. `a_legacy_bad_proof_is_refined_into_the_cause_a_stranger_can_act_on`; `scripts/tests/test-lifecycle-fail-actions.py` ⇒ PASS 17 call sites.
- No blockers, no triage. Next run works checklist box 3 (§0e lifecycle-due-this-release box).

## 14:34 PT 0.3.107 checklist box 1 — §0e stranger-lifecycle n/a (no clean Windows guest; box1/box3 live at 0.3.106)

- **A0 CI:** `origin/main` HEAD `ffde346c` (release 0.3.107 bundle commit) — run **49405155992** `CI` is **queued** (not concluded) at 14:30 PT; not waited on (box worked is docs/checklist, not a build/publish step).
- **Checklist 0.3.107 box 1 ticked:** §0e `scripts/stranger-lifecycle.ps1` on a clean Windows guest ⇒ **n/a**, measured this turn: box 1 ⇒ `gpn-node.exe 0.3.106`, box 3 ⇒ `gpn-node.exe 0.3.106` — both are live fleet nodes; same disposition as 0.3.102–0.3.106 §0e.
- No blockers, no triage. Next run works checklist box 2 (§0e failure-cause box).

## 14:27 PT bundle 0.3.107 opened (416/417/418/419/421); row 421's installer change was NOT in tree — implemented in `7a55211a`

- **A0 CI:** `origin/main` HEAD `5344d756` (list commit) — no run for that SHA by design (`ci.yml` paths-ignore). Code run `172ea1ee` (site/installer) was **in_progress** at 13:47 PT (run 1372, ~80 min at 14:07) — not waited on; the box worked was not a build/publish step, so it was not cancelled.
- **Found + fixed (row 421):** the row claimed the hidden-update implementation was in tree at `172ea1ee`, but `git show --stat 172ea1ee` shows only `website/faq.html`; the update task XML still ran `powershell.exe -File update-and-restart.ps1`. Implemented in `7a55211a`: installer writes `hidden-update.vbs` (wscript, window style 0) on fresh install and `-UpdateTaskOnly`, task XML `<Command>wscript.exe</Command>`, uninstall removes it. Tests: `test-update-task-elevation.ps1` RESULT PASS (3 new row-421 checks), `test-autostart-installers.sh` all passed.
- **§C batch:** 5 ready fixes ⇒ opened **0.3.107** (`bump-version.py patch`; lockstep 16 manifests + 15 lockfiles), bundled 416/417/418/419/421 as IN-PROGRESS, CHANGELOG written, checklist `docs/releases/0.3.107.md` (5 in-progress, 9 blocked). Rows 392/420 (website/GSC) and 422 (waits on `pq-accounts`) left NEW.
- No blockers, no triage. Next run works checklist box 1.

## 13:47 PT no work available (0 IN-PROGRESS / 6 NEW, batch 4/5 code-ready, no bump); fleet clean at 0.3.106, cadence PASS; row 418 target read verified as non-stale by code path

- **A0 CI:** `origin/main` HEAD `43f0b752` (docs: 13:27 loop log) — no run for that SHA by design (`ci.yml` paths-ignore). Latest code run `172ea1ee` (site/installer) **in_progress** at 20:47Z — not waited on. Recent site-commit runs before it are `cancelled` by the `ci-${ref}` concurrency group (superseded by the next push), not failures; last concluded code runs are green: `b1050a66` → 49265607349 success (row 419, 85 min), `1eb5d5b9` → 49232485720 success (rows 417/418).
- **State (column-2 scan):** **0 `IN-PROGRESS`**, **6 `NEW`** (392, 416, 417, 418, 419, 420), 9 `BLOCKED`. No open checklist; `releases.json` serves **0.3.106**. Real fleet fixes in the batch: **4/5** (416/417/418/419 all code-ready + build-proven on main), none critical ⇒ no version opened (2026-11-25 five-fix policy); §C not triggered. 392/420 are website/GSC work.
- **Fleet probe (measured 13:47 PT):** RPC `system_version` => **0.3.106** == `releases.json` == `Cargo.toml`; `system_health` => peers **2**, `isSyncing:false`; chain head **#0x72852 (469074)**; `:8092/health` => 4 providers, `:8092/providers` non-empty, none ejected; **0 failed** `gpn*` user units; root FS **111 G free (74 % used)**; `pgrep -c -x Runner.Listener` => 1.
- **Cadence gate PASS** (`~/.gpn/cadence-gate.state`, 21:30:51Z => exit 0): window 468903..469002 (100 blocks), mean **15.45 s**, median 9.91 s, max 110.41 s (bound 177.7 s); clause 1 0 violations, clause 2 0 must-explain / 0 unexplained.
- **Log scan (90 min):** `gpn-fleet` / `gpn-accesspoint` / `gpn-provider` => **0** error/panic/fail/unreadable/no-candidate/janitor lines; 19 `slow solve` WARN and 120 `still searching` beats (normal distribution against the 45 s warn threshold). No new defect class.
- **Row 418 evidence (code read, measured):** the remaining candidate "transiently harder `metadata.difficulty`" was checked at the source — `PowAlgorithm::difficulty(parent)` (`gpn-node/node/src/service.rs:614-630`) reads `GPUPoW.Difficulty` **at the parent block's state** per template, and the mining loop takes `metadata.difficulty` straight from that template (`service.rs:4493`), so a single template cannot carry a target stale relative to its own parent; the chain-side target was already measured identical (2^229.13) across #464810–#464825. No further code change made; the instrument on main (`nonce window(s) vs the M this target expects`, CI green in 49232485720) is what makes the next occurrence attributable. Row stays NEW.
- No blockers, no triage. Docs-only commit (no CI run by design).

## 13:27 PT no work available (0 IN-PROGRESS / 6 NEW, batch 4/5 code-ready, no bump); fleet clean at 0.3.106, cadence PASS; row 420 given a query→page diagnosis

- **A0 CI:** `origin/main` HEAD `a563e8ed` (docs: 13:08 loop log) — runs API `total_count: 0` for that SHA (`ci.yml` paths-ignore, intended). Nothing failed, nothing in flight.
- **State (column-2 scan):** **0 `IN-PROGRESS`**, **6 `NEW`** (392, 416, 417, 418, 419, 420), 9 `BLOCKED`. No open checklist; `releases.json` serves **0.3.106** (published 2026-12-14T00:42:45Z). Real fleet fixes in the batch: 416/417/418/419 = **4/5**, all build-proven on main, none critical ⇒ no version opened (2026-11-25 five-fix policy); §C not triggered; nothing manufactured. Rows 392/420 are website/GSC work, not version-bound.
- **Fleet probe (measured 13:29 PT):** RPC `system_version` => **0.3.106** == `releases.json` == `gpn-agent/Cargo.toml`; `system_health` => peers **2**, `isSyncing:false`; chain head **#468991** (0x727ff); `:8092/health` => 4 providers, `:8092/providers` => 3 rows all 0.3.106, `healthy:true`, `ejected:false`; **0 failed** `gpn*` user units; `pgrep -c -x Runner.Listener` => **1**; root FS **111 G free (74 % used)**.
- **Cadence gate PASS** (`~/.gpn/cadence-gate.state`, checked 21:00:52Z => exit 0): window 468779..468878 (100 blocks), mean 14.58 s, median 10.87 s, max 63.91 s; 0 violations, 0 must-explain / 0 unexplained (all 3 suspect gaps explained by `sealer: still searching template`).
- **Log scan (90 min, 3937 lines):** `gpn-fleet` / `gpn-accesspoint` / `gpn-provider` => **0** error/panic/fail/unreadable/no-candidate/janitor lines. No new defect class.
- **Evidence for a queued row (420):** pulled the 28-day GSC query+page report. Brand queries land ONLY on `/` and it answers them at **pos 82.5 (`gpn`, 6 imp)** and **pos 86.0 (`gpn network`, 3 imp)**, while `/chat` holds pos 8.5/6.2 for `chat gpn`/`gpn chat` — so it is not cannibalisation, it is the homepage's own head-term authority (`<title>`/H1/description already carry "GPN", canonical + JSON-LD valid, title unchanged since `c8090a4d`). No markup change made: a rewrite is not supported by this evidence. Recorded in the row's evidence column.
- No blockers, no triage. Docs-only commit (no CI run by design).

