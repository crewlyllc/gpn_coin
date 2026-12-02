## 19:22 PT — 0.3.89 §8 (verify as a stranger) boxes 1-4 ticked — `--verify-published` exit 0

**Box worked: §8 box 1 (`release-cut.sh --verify-published`) — and boxes 2-4 satisfied by the same run.**

- `scripts/release-cut.sh --verify-published --version 0.3.89` ⇒ **exit 0**, anonymous (no token, no
  cookie jar): linux 354,179,875 B `91e2c631…6aa03`, windows 264,063,682 B `4c1a571f…3d48a`, both
  "matches the manifest" ⇒ `PASS: both manifest assets are publicly downloadable by exact filename
  and match their sha256/size`. Also printed `canary proof: … proves 0.3.89 — the fleet may update`
  and `stranger check: …/releases.json serves version 0.3.89`.
- Box 4 needed a fix, not just a poll: `docs/downloads.md:3` still stamped **0.3.88**. Restamped to
  0.3.89 with this run's real numbers (2026-12-02 03:20Z, block 398,811 from `chain_getHeader`).
  Live polls: `https://gpncoin.ai/docs/downloads` ⇒ 200 serving `0.3.89`, `releases.json` ⇒ `0.3.89`,
  `website/download.html` ⇒ `Current signed release: 0.3.89`.
- A0: HEAD `120b85a1` is docs-only ⇒ `total_count: 0` runs (paths-ignore intact, expected).
- Next run: §9 box 1 (one node updates itself). Box 1's 18:30 unattended tick to 0.3.89 already
  provides that evidence (`CONFIRMED: 0.3.89 is running` at 18:33:47) — verify and tick, don't redo.

