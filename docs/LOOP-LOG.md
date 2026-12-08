## 14:44 PT row 392 — sitemap lastmod was stale on 25/26 URLs; regenerated from git + re-submitted

- **A0 CI**: HEAD `d669a9c1` (docs-only release commit) has run `48175835701`
  `pending` since 22:23Z — not blocked on it, per the no-wait rule. 0.3.103 is
  published, archived, and served by `releases.json`; no release work outstanding.
- **Bundle state**: 0 IN-PROGRESS, 1 NEW (row 392), 9 BLOCKED ⇒ nothing to
  bundle under the five-fix rule. Row 392 worked as the queued row.
- **Row 392**: `sitemap-index-status.py` still 20/26 indexed (same six URLs as
  yesterday, 4 h after the first re-submission). Root cause of the useless
  re-submission: `sitemap.xml` lastmod was hand-maintained and **25 of 26
  entries were stale** — five docs pages edited that day (`d0cda696`) still said
  `2026-11-24`. New `scripts/gen-sitemap-lastmod.py` derives every `<lastmod>`
  from git (`--check` fails on drift) and `UPDATE-CHECKLIST.md` §7b gained the
  box; sitemap regenerated, audit 0 problems, website tests pass, commit
  `a3a8f3f0`, sitemap re-submitted (HTTP 204). Row stays NEW: acceptance is the
  28-day window plus content depth on four thin pages.
- **Open**: `389-lease-liveness` [TRIAGE] (row 397 BLOCKED) — unchanged,
  still awaiting an answer; nothing else needs Jeremy.

## 14:45 PT 0.3.103 RELEASED — all 63 boxes ticked, box 3 + this host on 0.3.103, canary published

- **A0 CI**: HEAD `aab876ed` = "Workers Builds: gpn-coin" `completed / success`. Windows release
  run `48155528381` finished `success` at 21:17:19Z on `6cf925e0` (same sha as linux `48155524419`).
- **§5/§6**: `gpn-windows.zip` 264,571,296 B + `.bundle` 8,705 B published; `cosign verify-blob`
  ⇒ `Verified OK` on a fresh download; local sha256 == GitHub digest `b22fda3d…`; `gpnlease`,
  `not sealing this height`, `Get-RunningNodeVersion` found in the artifacts; `--version` ⇒ 0.3.103.
- **§7 cut + publish**: `scripts/release-cut.sh` ⇒ `released 0.3.103`, release commit `ecac0479`;
  mirror digests verified; `releases.json` serves 0.3.103; `--verify-published` PASS (both assets
  downloaded anonymously, sha256/size match).
- **§7b surfaces**: `check-site-version.sh` flagged two stale surfaces (download fallback literal,
  `/docs/downloads` stamp, both 0.3.101) — fixed in this run, re-verified after deploy.
- **§7c canary**: `canary-auto.sh` ⇒ 0.3.103 confirmed from the running node, job
  `#1796742937635` Completed, commit `1e5bf9e5`; live `canary.json` 0.3.103 twice, 10 s apart.
- **§9 deploy**: this host self-updated 13:48–13:51 (`confirmed 0.3.103 is running`); box 3
  (non-canary) self-updated via `GPN-Update` at 14:14:50 → `system_version` ⇒ 0.3.103, no
  `HELD here`, no `FAILED: start GPN-Node` (first apply of row 399's fix). Rollback retains 0.3.102.
- **§10 prove**: 0 `NO batch returned` in the 30 min after this host's restart while deferral lines
  read `[slot] … not sealing this height`, then authoring #435342–#435345; peers 3, no `Reason:`
  bans, no isolated/forked markers.
- **Rows**: 398/399/400 → `COMPLETE 0.3.103`; **397 → BLOCKED** on the owner decision
  `389-lease-liveness` (chain still 110.6 blocks/h with an ejected 0.3.99 holder authoring 20/20).
- **Checklist** archived (`archive/0.3.103.md`), INDEX row added, timing recorded
  (`timing/0.3.103.json`, total 4h20m, slowest §5 prebuild 1h39m).
- [TRIAGE] still open: `389-lease-liveness` (row 397) — awaiting an answer; nothing else needs Jeremy.

## 13:18 PT 0.3.103 §0e — stranger lifecycle closed n/a (no clean Windows venue); windows build still in flight

- **A0 CI**: HEAD `f7e348e0` is docs-only ⇒ no run (expected, paths-ignore). Release code SHA
  `6cf925e0`: linux `48155524419` success; windows `48155528381` `in_progress` (created 20:35:34Z,
  ~43 min) — steps 1–13 green incl. `build node`, step 19 `package release artifact` running.
  Within the 40–75 min cold-build budget ⇒ no cancel, no re-dispatch; handle stays in the §5 box.
- **§0e stranger-lifecycle closed n/a** (first unticked section that is workable): re-measured
  13:2x PT — `scripts/box1.sh` ⇒ `unreachable over the tailnet (ssh rc=255)`, SOCKSv5 general
  failure; only reachable Windows box is box 3 (`gpn-node.exe 0.3.102`), a live fleet node, not a
  clean guest. Same disposition as archive/0.3.102.md §0e. §0b filing boxes stay open until publish.
- **§5 windows box untouched** — pending the run id, per the no-wait rule.
- No new [TRIAGE]; `389-lease-liveness` remains the open question (row 397's box already carries it).

