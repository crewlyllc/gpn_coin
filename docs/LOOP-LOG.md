## 15:15 PT nothing to bundle (1 NEW, 0 IN-PROGRESS); chain cadence PASS, chat 2.1 s — 389 acute condition cleared

- **A0 CI**: `origin/main` HEAD `b5bd66da` is docs-only ⇒ no run (paths-ignore, expected).
  The earlier run on `d669a9c1` (`48175835701`) completed **`cancelled`** at 22:41Z, not
  `failure` — no failing job to read. 0.3.103 remains published/archived/served; no release work.
- **Bundle state**: 0 IN-PROGRESS, 1 NEW (392), 9 BLOCKED ⇒ per the five-fix rule (0.3.79+)
  there is nothing to cut. Chain health was therefore the productive work this run.
- **Chain / 389-lease-liveness**: cadence **PASS** — window 435380..435479, mean 19.11 s
  (~188 blocks/h), median 11.61 s, max 124.65 s, 6 gaps >3× mean / 0 unexplained. Last 60
  block authors: 54 this host (`0x664c6e12…`, 0.3.103) / 6 the ejected 0.3.99 box
  (`0x8afdd4ed…`) — the lease is now being taken from the pre-lease holder in practice.
  Chat end-to-end: `POST :8092/v1/chat/completions` ⇒ answer in **2.1 s**, `channel_id 18`,
  `job_id 1796770862953`, `payment: channel` (the path that returned no body at 01:47 PT).
  Consistent with 0.3.103's row-400 fast path (`594fc4ec`); box 2 going quiet would look the
  same, so causality is unproven. No live node touched.
- **Row 392 (sitemap/indexing)**: still 20/26 indexed, same six — 5.5 h after the lastmod
  regeneration Google has not re-crawled, so nothing is decidable yet. Two things now proven:
  `gen-sitemap-lastmod.py --check` ⇒ all 26 current (exit 0), and live `sitemap.xml` URL/lastmod
  set is identical to `website/sitemap.xml` (26/26). All four thin pages are linked from
  `/docs/`; the remaining lever is content depth.
- **[TRIAGE]** `389-lease-liveness` (row 397 BLOCKED) — still unanswered, but its
  `NEEDS-TRIAGE.md` entry now carries today's measurement: it is a durability decision, not an
  outage, and **D** (stop box 2) is no longer a rescue. Nothing else needs Jeremy.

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

