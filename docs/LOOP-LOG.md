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

