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

