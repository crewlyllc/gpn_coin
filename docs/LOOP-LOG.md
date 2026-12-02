## 03:45Z (19:45 PT) — 0.3.89 §9/§10/§10b ticked, release FILED to archive (12/12 remaining boxes)

**Boxes worked: §9 (4/4), §10 (3/3), §10b (2/2), §0b filing (2/2).**

- §9: both nodes self-updated unattended — Linux `gpn-update.service` 18:11:33 PT start → units stopped
  18:12:38 → fleet re-exec `version 0.3.89` 18:12:46 → `confirmed 0.3.89 is running` 18:13:04;
  `update-attempts.json` record `{0.3.89, confirmed, attempts 1, release_id 91e2c631…}`. Box 1
  `C:\gpn\update.log`: 18:30:08 `update available: 0.3.89` → 18:31:09 `GPN-Node stopped (forced)` →
  18:31:25 `downloading 0.3.89 (264.1 MB)` → `current -> versions/0.3.89 previous: 0.3.88` →
  18:33:47 `CONFIRMED … after 139 s`. Rollback versions retained on both (0.3.88 + 0.3.89).
- §10 box 1: row 328 proven live on box 1's 0.3.89 — `pool:"notapool"` ⇒ 400 naming
  `de.ergo.herominers.com:1180 (herominers), pool.woolypooly.com:3100 (woolypooly)`; `herominers` stored as
  the url; `-` in an address still refused as non-base58.
- §10 box 2: local node held the same 2 peer IDs 5 m 23 s apart (03:31:02Z → 03:36:25Z), 0 `Reason:` /
  `gpn-isolated` / `gpn-forked` in >24 h of journal, no markers on disk. Box 1's only 2 matches are from
  2026-11-30 11:42 (before this release).
- §10 box 3: GPN-LIST rows 326-331 → COMPLETE 0.3.89; row 273 (seven-day soak) left IN-PROGRESS.
- Filed: `docs/releases/archive/0.3.89.md` + INDEX row.

**New row filed (not fixed — release is closed):** 332 — `SecondaryState::validate` returns `Ok(())` when
`enabled:false`, so `POST :8099/api/secondary` stores an invalid address/pool on a disabled config
(measured: `9fSgJ7Bm-xUxBQJ454` accepted with `enabled:false`, 400 with `enabled:true`). Cannot mine while
disabled; the file just holds a value the API would refuse.

**Watch, not a blocker:** box 1 is on 1 peer (`12D3KooWAFtUNxc…hSVFo`) where 0.3.88's proof saw 3. It is
importing blocks (`Imported #398953`) and sealing, so not isolated — but lower than yesterday.

**Finding for the next release:** Linux `gpn_update --apply --quiet` emits no check/download/swap lines, so
the platform that updates unattended most often has the least log of what it did. Consider dropping
`--quiet` for a per-step line at least on apply.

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

