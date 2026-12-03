## 22:10 PT (06:10Z) A0 clean (docs SHA); both builds success; artifacts attested+verified; release cut dispatched

- **A0:** `git rev-parse origin/main` = `2e973a5b` (docs-only) ⇒ `GET /actions/runs?head_sha=` gives
  `total_count 0`, which is the expected answer for a docs SHA. No CI work needed.
- **§5 DONE (8/8):** `release-windows` run **47036827457** `completed success` 05:47:31Z and
  `release-linux-selfhosted` **47036817836** `completed success` 04:53:08Z, both head `9710dfa1`.
  Published assets re-downloaded anonymously-by-token and hashed: windows `a478fe38…fb74`
  (264,311,723 B), linux `13a0517e…4d3b` (354,426,447 B) — equal to the release asset digests.
  `cosign verify-blob` against both `.bundle` files ⇒ **`Verified OK`** (repo is private, cosign path).
- **§6 DONE (2/2):** `grep -a` in the artifact binaries finds every §3b marker (`bundle-switch`,
  `version-skew`, `a third-party AV is registered`, `gpu: unreadable`, `[stage: `, `rolled back`,
  `version=0.3.92`). Ran the published linux binaries: `gpn-node 0.3.92`,
  `gpn_node 0.3.92 (spec 55, 9710dfa1…)`, `gpn_update 0.3.92`.
- **§7 cut DISPATCHED, run ended without waiting:** `scripts/release-cut.sh --version 0.3.92
  --timeout 300`, detached (pid 139157), log `~/.gpn/loop/release-cut-0.3.92.log`. Last seen:
  "1/6 detect" then downloading. Next run reads the log tail / live `releases.json` and ticks
  §7's remaining three boxes (mirror+sign+publish, `network.json`, two polls 10 s apart).
- No blockers, no [TRIAGE] item.

## 21:45 PT (05:45Z) A0 clean; §4 run-verification box still gated on CI; linux artifact pre-verified

- **A0:** HEAD `99d2ffab` (the portability-guard fix) is a code SHA ⇒ CI run **47041676539** exists.
  Jobs so far: `secret-scan` success, `fmt + clippy` **success** (the fix is confirmed green in CI),
  `Build + unit tests (linux)` in_progress, `Build + unit tests (windows)` queued behind the Windows
  release build. Not waited on; the previous code SHA's run 47034771711 was `cancelled` at 05:19
  (superseded by this push), which is a replacement, not a red.
- **First unticked box (§4 "the run that matters is the one for this SHA") is not tickable yet**: it
  requires a code-SHA `conclusion == success`, and 47041676539 cannot finish until its Windows job
  gets box-1's single runner after the release build. Left unticked rather than ticked on partial
  evidence.
- **Windows release build 47036827457 is now RUNNING** (queued 04:39Z → started 05:21Z). Steps 1–10
  green (`encoding guard`, `deps`, `rust`, `build agent` 05:27Z); step 11 `build node` in progress.
  Attestation/sign/gate/publish steps (20–24) still pending — expected order intact.
- **Linux artifact pre-verified** (evidence for §6, next run): downloaded asset 825574235 to
  `/tmp/rel392`, `sha256 = 13a0517e7439f5a04170fec58051e9a99300ae0b6a11d2e569479284c1ca4d3b`
  (= release asset digest), `./gpn-node --version` ⇒ `gpn-node 0.3.92`, and the code literals are
  present exactly once/twice each: `reorg=` ×1, `work ours=` ×1, `gpn-forked` ×2
  (incl. "block sealing paused: a heavier canonical chain is known"). Windows half of §6 waits on
  the zip.
- `gpncoin.ai/releases.json` still serves **0.3.91** (published 2026-12-02T22:47Z) — correct; §7 has
  not run.
- Run ended without waiting on the build, per the dispatch rule.

