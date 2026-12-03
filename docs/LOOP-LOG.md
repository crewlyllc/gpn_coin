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

