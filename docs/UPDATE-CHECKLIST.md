# Update checklist — every release, in this order

## Release policy (owner, 2026-11-16)

**A task is done only when every box in its checklist is ticked.** Each release gets its own
copy of this file at `docs/releases/<version>.md`; boxes are ticked only when genuinely
satisfied, and an item that does not apply is ticked as `n/a` with the reason. The task row
stays `IN-PROGRESS (blocked on <step>)` until the last box is ticked — and no new row starts
while one is unfinished.



- **A version combines everything that is finished but unreleased.** Never cut a release for a
  single change while others are sitting in the tree — the fleet then has to update twice for
  what is one batch, and each update is a restart, a risk and a wait.
- **Anything designed or started after that point goes into the NEXT version.** Once a release
  is cut, the batch is closed: new work accumulates for the following one. Do not reopen a
  release that is already published.
- **"Finished" means tested** (see the gate below), not merely committed. A change that cannot be
  tested stays out of the batch and is reported, not smuggled in.
- **One bump, one changelog entry, one push, one cut per batch.**


Order matters: **test first, then implement, then build, then publish, then prove.** Each line
names the failure it prevents. Copy this file to `docs/releases/<version>.md` when a release
starts and tick the boxes as they are actually satisfied — an untickable box means the release
is not ready.

---

## 0a. Sections get ticked, not just boxes

Every `##` section is itself an item. When **every box under a section is ticked**, rename the
section header to mark it done:

```
```
```text
## 2. Implement  DONE 2026-11-18  (3/3)
```

and when it is partially done, record the count so partial progress is visible without counting:

```
## 2. Implement  (2/3 - call-site unchecked)
```
```
```

Rules:
- A section is **not** done because its boxes look done — it is done when each box carries evidence.
- Never tick a section to make the file look finished. A half-ticked section is information.
- `scripts/checklist-status.py <file>` prints the per-section tally; use it rather than eyeballing.
- The final gate is still §9/§10: version published and a node reporting it. A fully ticked file
  with no published release is not done.

## 0d. Never regenerate a LIVE release checklist (owner rule, 2026-11-22)

`make-release-checklist.py <version>` is for a **new** version with no file yet. Once
`docs/releases/<version>.md` exists, it is the record of what was actually proven — **edit it,
never regenerate it.**

- On 2026-11-22 commit `bc724d6` re-ran the generator over the live `0.3.68.md` while "fixing §5".
  It replaced the file with a fresh template copy and deleted **245 lines of earned evidence**:
  §7 (cut), §7b (surfaces), §8 (stranger checks), §9 (deploy), §10 (proof) and §10b (timing) all
  reverted to `[ ]` on a release that was already published and deployed.
- The cost is not cosmetic: the next run would re-earn boxes already proven, or worse, "close" a
  release whose evidence had been silently discarded.
- If a section's *structure* is wrong, edit that section. If the file is genuinely lost, restore
  it from git (`git checkout <sha> -- docs/releases/<version>.md`) before touching anything else.
- Repair in the 0.3.68 case: restored the fully-ticked file from `86df377` and re-applied only the
  genuinely new ticks on top.

## 0c. BLOCKED is only for an owner decision (owner rule, 2026-11-19)

**An item may be marked `BLOCKED` for exactly one reason: it needs a design decision that is
Jeremy's to make.** Nothing else blocks an item.

- A missing tool, a red build, a failed test, a permissions problem, a flaky runner, a broken
  script, a wrong path, a missing credential on this machine: **solve it.** Install it, fix it,
  work around it, or replace the approach.
- If a design question arises in the middle of work, decide whether it is genuinely the owner's
  (a product, economic or trust decision) or an implementation choice (mine). Implementation
  choices do not block; make one, note it, move on.
- When something really is the owner's: state the question in one line, mark the item `BLOCKED`
  with that question as the reason, and carry on with other work. Do not stop the bundle.
- `BLOCKED` with any other reason ("no time", "tool missing", "needs a decision from me") is a
  mis-use of the state and must be converted into work.

## 0b. Every tick carries notes; every finished checklist is filed

**Notes.** A tick is not just a checkmark: append what happened, in this shape —

```
    [x] The test passes — 105 passed, 0 failed   (example, indented on purpose)
      notes: the confirm gate needed a 30 s start grace; without it a restart that was
             still spawning was declared dead at t=0.
```

Rules for notes:
- **One line after the box**, indented, prefixed `notes:` — why it passed, what was surprising,
  what was deferred, what broke and was fixed on the way.
- Keep it to the things a reader six months from now could not infer from the diff.
- Never leave a tick with no note at all — `— <command or value>` inline is the minimum.

**Filing.** When §10's last box is ticked and the version is published:
1. move the file to `docs/releases/archive/<version>.md`
2. add a row to `docs/releases/INDEX.md` — version, publish date, the item ids it carried
3. leave a one-line pointer in the list row (`COMPLETE 0.3.60 — archive/0.3.60.md`)

These are **checkboxes, not prose** (added 2026-11-20, after 0.3.61 and 0.3.62 were both
published and neither was filed — the instruction existed only as text, so nothing counted it):

- [ ] The finished checklist is in `docs/releases/archive/<version>.md`
- [ ] `docs/releases/INDEX.md` has a row for this version, with the item ids it carried

An unfiled checklist is a finished release nobody can find later.

## 0. Sequencing — the rule that binds the rest

- **Work the checklist in order.** You may not tick item N+1 while item N is unticked, and you
  may not start a new task shecklist while this one is unfinished.
- **While this checklist is open, nothing else may be committed.** Not docs, not fixes, not a
  small correction. The only permitted push is this release's own — every other commit cancels
  a queued CI run for the release that is in flight.
- **Exception — NEW rows are editable while a release is open (owner, 2026-12-15).**
  Only `IN-PROGRESS` work is locked. A commit whose staged changes are markdown only
  (`GPN-LIST.md`, `docs/**` — all `**/*.md` is paths-ignored by CI) cannot change the
  release being built and does not trigger a CI run, so the pre-commit hook allows it
  while `~/.gpn/release-in-flight` exists. Anything that touches code, scripts or
  another non-markdown path is still refused until the release publishes. The lock
  exists to protect the release's CI run, not to freeze the queue's bookkeeping.
- **Exception — the website is not the node (owner, 2026-12-14).** `website/**` changes are a
  separate lane and may be committed and pushed while a release checklist is open: the site
  deploys on push (Cloudflare Workers Builds) and cannot change a node, the chain or the fleet.
  The exception stops where the site stops being presentation: any change that affects how GPN
  *works* — access-point behaviour, node tracking, `/nodes` data, releases.json/seed/worker
  routes, the chat proxy, anything under `worker/` — is a GPN change and waits for the release
  like everything else.
- **Mechanical, not a promise:** `release-cut` and the driver take `~/.gpn/release-in-flight`;
  a `pre-commit` hook refuses any commit while it exists. Since row 424 the lock is taken when a
  version **opens**, not only at the cut: `scripts/bump-version.py` (a real bump) and
  `scripts/make-release-checklist.py` both take it, so the open→cut window is guarded. The
  opening commit (bump + CHANGELOG + IN-PROGRESS rows) is the release's own and is made with
  `--no-verify` (`scripts/commit-paths.sh --no-verify ...`); `release-lock.sh take` is
  idempotent for the same version, so `release-cut` re-takes it without refusing. If the hook
  is missing on a machine, say so rather than relying on discipline.
- **A tick is a claim with evidence**: version string, log line, or commit sha next to it.
  A box ticked without evidence is not ticked.

## 0d. Decisions go to the assistant first; only real ones reach Jeremy (owner rule, 2026-11-20)

Two stages, and the order matters:

1. **The loop escalates to the assistant, not to Jeremy.** When something looks like it needs a
   decision, write it to `docs/NEEDS-TRIAGE.md` (item id, the question in one sentence, the
   options with consequences, your recommendation) and announce the run to the Discord DM marked
   **`[TRIAGE]`**. The assistant reads that and decides.
2. **Only the assistant messages Jeremy**, and only when the answer changes *what we build*:
   product scope, economics, money, trust/security posture, which machine to use, or anything
   irreversible. Everything else the assistant decides and records.

Rules that follow from this:
- `AWAITING-OWNER` is only for a genuine owner decision that survived triage. Work Jeremy has
  already ordered is work — do it. (0.3.61: rows 215/216 were escalated although he had already
  said exactly what to do.)
- Never leave a decision in a file nobody reads: a `[TRIAGE]` item not picked up in one run must
  be re-announced louder, not silently dropped.
- A decision raised and not delivered is worse than no rule at all: it looks handled and is not.

## 0f. Batch size: five fixes, or one critical one (owner policy, 2026-11-25)

**Do not cut a release for every fix.** From 0.3.79 onward:

- **Wait for five fixes** in the queue before opening the next version, so one update carries a batch
  and machines restart once instead of five times.
- **Exception — cut immediately** if the fix is *critical*: **people cannot connect** (peering,
  registration, dialability, discovery) or **AI does not work** (chat, images, audio, fine-tuning,
  routing to providers). A critical fix does not wait for a batch.
- **Critical updates must not exclude new items (owner, 2026-12-16).**
- **A critical cut does NOT bundle alone (owner, 2026-12-16).** It jumps the waiting queue, but it
  still **bundles every item already in `NEW`** — marking them `IN-PROGRESS` with the critical fix and
  generating the one checklist for all of them. "Cut alone" was read as excluding new items (0.3.109
  shipped only row 434 while 13 `NEW` rows waited) and that is wrong: one restart carries the critical
  fix *and* everything queued behind it. Say which critical rule applied in the checklist, and list
  what else rode along.
- **Keep testing and collecting data meanwhile.** Testing, measurement, audits, proofs and
  investigations continue exactly as now; they simply *file rows* instead of bumping a version.
- A batch may include documentation, tests and cleanups only if they came with a fix; a batch of
  "tidying" is still not worth a fleet-wide restart.

When the fifth fix lands, the loop opens the next version, bundles everything `NEW`, and releases.

**Only four things start a new version (owner 2026-12-18; the 24-hour rule added 2026-12-28).**

1. **Five or more `NEW` items on the list** (`GPN-LIST.md` rows in state `NEW`).
2. **An emergency / critical item** — people cannot connect, or AI does not work (§0f above).
3. **The owner explicitly says to start one** — an instruction for *that* version only; it does
   not carry over to the next one. **"Explicitly" means the words say to start it** ("start the
   next version", "cut 0.3.118", "ship it now"). A remark that a problem "needs a new update" or
   "should be fixed in the next version" says where the fix belongs — it is **not** an instruction
   to open a version; ask if in doubt. (2026-12-28 20:39 PT: 0.3.118 was opened from *"so it
   needs to be a new update that solves this problem"*; the owner's reply: *"why did you start
   version 0.3.118? it didn't fit one of the conditions to start."* He let the version stand —
   1 NEW row, younger than 24 h — but the trigger was the assistant's reading, not his.)
4. **A `NEW` item that has waited 24 hours** (owner, 2026-12-28): *"if there are any NEW items
   that's been there for 24 hours or more, then start a new version. I don't want items to wait
   too long to start."* The age of a `NEW` row is the time its row was **first added** to
   `GPN-LIST.md` — `python3 scripts/new-item-age.py` prints each row's age and a `START`/`WAIT`
   verdict (`git log --reverse -S` on the row id, never the handwritten date cells; re-wording a
   row does not reset its clock). When the oldest `NEW` row is ≥ 24 h old, open the next version
   and bundle **everything `NEW`**, exactly as for a critical cut.

Anything else — two items younger than 24 h, a fix sitting in tree, a "we're already here" —
**waits**. A version was
opened on 2026-12-18 with two items and no critical rule by reading an earlier "start the next
version even if fewer than five" as a standing rule; it was not one. Opening a version is not a
free action: it bumps 16 manifests, takes the release lock and starts a build.

## 0e. A stranger must be able to join and stay joined (owner rule, 2026-11-23)

**A release is not publishable if the machines already running the previous release cannot reach it
unattended.** That rule exists because we lost an operator: he downloaded, installed, mined for two
days and never registered, and no signal told him why (2026-11-21/23).

- [ ] `scripts/stranger-lifecycle.ps1` passed on a clean Windows guest: install from the site snippet
      with no token, `--version` matches the manifest, register unattended, serve one job, self-update
      to the next version, still registered and serving afterwards.
- [ ] Every step failure names a cause a stranger can act on — no `BadProof`-style message that maps
      six conditions to one sentence.
- [ ] If the lifecycle cannot be run this release, say so in the checklist and why; do not tick it.

## 1. Test first (before any code is written)

- [ ] Name the behaviour in one sentence, and the machine-observable thing that proves it.
- [ ] **Write the test that fails now.** Paste the failing output. No fix starts without this.
- [ ] If the change cannot be tested, **stop and tell Jeremy** — what it is, why it cannot be
      tested, and what would be needed. Never proceed silently.

## 2. Implement

- [ ] The test passes.
- [ ] `cargo fmt --check` clean; clippy with CI's `-D warnings` clean.
- [ ] Full affected suites run, not just the new test.
- [ ] **A call site exists** for anything new — grep the caller, not the definition.
      *Election and self-heal were both "implemented" with no caller.*
- [ ] Nothing new is off by default behind a flag nobody sets.
- [ ] The change is in the tree you are about to release:
      `git log --oneline -3 -- <file>` *(`fork_choice.rs` shipped in 0.3.50 while the binaries
      contained none of its strings.)*

## 3b. Items in this release  <!-- generator inserts them here, do NOT hand-edit -->

<!-- make-release-checklist.py replaces this comment with one box per IN-PROGRESS row from
     GPN-LIST.md. Nothing else goes in this section: no blocked rows, no notes, no samples. -->

**The state words, copied here so the definition is adjacent to the decision** (added 2026-12-03,
after a finished-but-unreleased change was labelled `COMPLETE` and then `IN-PROGRESS` within ten
minutes — the table existed, eight lines up in `GPN-LIST.md`, and was not consulted):

| word | means | does **not** mean |
|---|---|---|
| `NEW` | added, not in any version | "not started" |
| `IN-PROGRESS` | bundled into a version being built/released | "I am working on it" |
| `COMPLETE` | published, checklist fully ticked, a node reports it | "the code is on main" |
| `BLOCKED` | needs an owner decision | "it is hard" |

Before writing a state word: **read this table, not the rows above it.** Neighbouring rows are not
the specification, and the loop reads `NEW` to decide when to open a batch — a wrong word hides
finished work from the thing that ships it.


## 3. Bump and record

- [ ] `scripts/bump-version.py patch`
- [ ] CHANGELOG section written — what a user notices, no `_TODO_`
- [ ] `scripts/bump-version.py --check` → `lockstep: 15 manifest(s) agree`
- [ ] Seed lists still agree across `network.json`, `seeds.json`, `install.ps1`, `install.sh`,
      `run-windows.cmd`, the launcher template and the release workflow (parity test green).

## 4. Push (once)

- [ ] **A docs-only commit must not start a build** — `ci.yml` ignores `docs/**`, `**/*.md`, the
      campaign queues and `brand/**`; anything that can change behaviour is *not* ignored. If a
      documentation push starts a CI run, `paths-ignore` has been broken and the runner is being
      spent on prose. (Added 2026-11-19: five docs commits in 40 minutes kept the runner busy and
      finished nothing, because each push superseded the previous run.)
- [ ] Batch documentation edits into ONE commit. One commit per question is how a single-slot
      runner spends an hour verifying nothing.

- [ ] **CI is observed, not waited on.** Ask GitHub once for the run on this exact SHA and act only
      on its `conclusion`: `failure` ⇒ read the failing job's log, quote the failing line, fix the
      cause, push once; `success` ⇒ carry on; `queued`/`in_progress` ⇒ **note the run id and keep
      working the checklist** — a build takes 40–75 min and a release driver that waits inside it is
      the stall that produced three consecutive run timeouts on 2026-11-18. Only a build/publish box
      (§5–§7) may wait, and only after the run has been in progress >90 min, at which point the stale
      run is cancelled and a fresh one dispatched. (Reworded 2026-11-23: the old text said "no push
      while CI runs for HEAD" and cost 0.3.70's slowest step — 1h02m in `archive/0.3.70.md` §4 —
      waiting on a single-slot runner that was going to take the same hour either way.)
- [ ] **The run that matters is the one for this SHA, and a docs-only SHA has none.** `ci.yml`
      `paths-ignore`s `docs/**`, `**/*.md`, the campaign queues and `brand/**`, so `total_count: 0`
      for a documentation SHA is the expected answer, not a red flag; for a code SHA the conclusion
      must be `success`. Query with the **full 40-char sha** (`git rev-parse HEAD`) — a short sha
      returns `total_count: 0` and is indistinguishable from "no run", which is how "docs-only, no
      run" got concluded about commits that had one.

## 5. Build both platforms

**The rule, in one line (owner, 2026-11-19):** the final build of every version for Windows is
done **through the runner** (so it carries an attestation); **everything else Windows is done over
SSH on box 1.** No per-attempt dispatches, no install tests through CI, no queue in the loop.

**The gate that makes that rule mechanical** (added 2026-12-04, after 0.3.95 was dispatched four
times in a day and the runner found a long-path failure and a failing test that a warm local build
finds in minutes):

- [ ] **Local prebuild is GREEN before the dispatch.** On box 1 over SSH (Tailscale):
      `powershell -ExecutionPolicy Bypass -File scripts/prebuild-windows.ps1`
      It builds `gpn-node` + `gpn-agent` (release), runs the lib tests and clippy with CI's exact
      `-D warnings` flags. **Red there means no dispatch** — fix, re-run, and only then dispatch.
- [ ] **The prebuild gate is the SSH build, and no CI job substitutes for it (owner, 2026-12-16).**
      The CI `build-windows` job was **removed from ci.yml** on 2026-12-16 — it ran on the
      self-hosted Windows runner for every push, and 0.3.105–0.3.109 used it as the prebuild proof
      ("same cold-checkout warm-build proof"); that is wrong. **Only the final release build goes
      through the runner; every other Windows build is done over SSH on box 1 (Tailscale)** —
      `scripts/prebuild-windows.ps1` on `C:\gpn-ci\gpn_coin`. Nothing is dispatched by the owner:
      the loop dispatches the one release build at §5.
- [ ] **Exactly one dispatch per version.** A second dispatch is allowed only after cancelling the
      first **and** recording why in this file. A fix that arrives mid-build becomes the next patch
      version; it does not get a re-dispatch.

**What the local build cannot prove, and why the runner still exists:** provenance/attestation bound
to a workflow run at a SHA, and a cold-checkout environment (long paths, encoding, missing tooling).
Local is for speed; the runner is for the claim.

**Ordering when both land on box 1:** SSH verification work **yields** while a release job is in
flight — that job builds, verifies, publishes, attests and then replaces `C:\gpn\bin`, so an
install test running at that moment would race the deploy. Check the runners API (`busy`) before
any mutating SSH step; read-only checks (firewall rules, `Get-MpPreference`, logs) are always safe.

Two different jobs use Windows, and they must not be confused (owner question, 2026-11-19):

| What | Route | Why |
|---|---|---|
| **Per-item Windows proof** (a box in §3b: firewall rules, Defender, install) | **SSH to box 1** — `scripts/box1.sh "<powershell>"` | seconds, not a queue. One single-slot runner means every dispatch waits behind whatever build is running there |
| **Release artifact build** (`gpn-windows.zip`) | **the runner**, once, at cut time | the artifact strangers download must come from the process that signs and publishes it |

- [ ] Per-item Windows evidence was collected **over SSH** (paste the PowerShell output), not by
      dispatching the runner for each iteration.
- [ ] **The second miner actually starts on a Windows box before sign-off** (row 321): enable one
      card, then read `secondary-status.json`. `mining` is the pass; `miner-launch-failed` means the
      OS refused to spawn the wrapper (usually an antivirus/EDR decision about a child of an
      unsigned binary) — record the exclusion or restart the supervisor, and never sign the
      release while a box that ships the second-coin feature reports that state. `miner-not-installed`
      here means something different: the wrapper is genuinely absent from the install directory.
- [ ] `release-linux-selfhosted.yml` → `gpn-linux.tar.gz` on `linux-latest`
- [ ] `release-windows.yml` on box 1's runner → `gpn-windows.zip` on `windows-latest`
- [ ] **Same SHA on both runs.** macOS is not required and is not in the manifest.
- [ ] **The attestation step runs BEFORE the publish step, and a failed attestation blocks the
      release.** GitHub never attests implicitly: no call, no attestation. Ordering is the
      substance here — 0.3.61 shipped with the step placed *after* publish, so a missing
      attestation could not stop anything (rows 215/216).
      **The mechanism depends on repository visibility — check it first**
      (`GET /repos/jeremyzguo/gpn_coin` → `visibility`). Do not write one mechanism into the
      checklist for a repo that cannot support it; that is how 215/216 sat unachievable.
      *public* → `actions/attest-build-provenance@v2` with `id-token: write` +
      `attestations: write`, subject = the zip.
      *private (user-owned)* → GitHub refuses (`Failed to persist attestation: Feature not
      available for user-owned private repositories`), so the job signs keyless with cosign
      (Fulcio/Rekor, Actions OIDC) and publishes `gpn-windows.zip.bundle` beside the zip.
      Either way a **provenance gate step with no `if:`** runs immediately before publish and
      throws when no signature exists for the exact sha256 being uploaded.
- [ ] **The attestation exists for the digest that is actually published** — take the windows
      `sha256` from `releases.json` (never a URL fetched from the site: `gpncoin.ai/gpn-windows.zip`
      returns ~2.6 KB of HTML and hashing that proves nothing).
      *public* → `GET /repos/jeremyzguo/gpn_coin/attestations/sha256:<digest>` ⇒ `count >= 1`.
      *private* → the release carries `gpn-windows.zip.bundle` and that bundle verifies the
      published zip (see the next box); the `attestations/sha256:` endpoint returns 404 there,
      so its absence is not a failure on this path.
- [ ] **Verify the downloaded artifact with the verifier that matches the mechanism**, against
      the digest in `releases.json`; paste the output. An unverifiable artifact means the release
      does not proceed.
      *public* → `gh attestation verify <zip> --repo jeremyzguo/gpn_coin` prints a verified subject.
      *private* → `cosign verify-blob --bundle gpn-windows.zip.bundle \
      --certificate-identity-regexp '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-windows\.yml@.*$' \
      --certificate-oidc-issuer https://token.actions.githubusercontent.com gpn-windows.zip`
      prints `Verified OK`.

## 6. Verify the artifact BEFORE publishing

- [ ] **Scan the built binaries for strings the change added.** Use literals from *code*:
      `reorg=`, `work ours=`, `gpn-forked` — never module or constant names.
- [ ] The binary's `--version` matches the version being released.

## 7. Cut and publish

- [ ] **Refuse to cut unless §5's attestation checks passed.** If the attestation is missing, stop —
      publishing first and verifying later is how an unattested release reaches strangers. Run the
      §5 verifier **by hand against the asset `release-cut.sh` step 2 downloads** (that step
      sha256-checks both assets against the API digest but does **not** call `cosign verify-blob`
      or `gh attestation verify` — checked 2026-11-20, `scripts/release-cut.sh` has no attestation
      call). "The job said it signed" is not the check; the re-downloaded bytes are.
- [ ] `scripts/release-cut.sh --timeout 300` — mirrors both assets into `crewlyllc/gpn_coin`,
      signs `website/releases.json`, publishes, re-downloads to verify.
- [ ] `network.json` `latest_version` equals the published version.
- [ ] `releases.json` serves the new version **twice**, ten seconds apart.

## 7b. Every surface that names a version must be updated

- [ ] **gpncoin.ai serves the new version** — `releases.json` version equals the crate version, polled twice; `download.html`, `docs/run-a-node` and `seeds.json` show the same version. The site is the version a stranger sees first.
- [ ] **GitHub carries the same version** — the `linux-latest` and `windows-latest` releases on `jeremyzguo/gpn_coin` hold the new assets, the mirror repo `crewlyllc/gpn_coin` holds the renamed copies the manifest points at, and `network.json`'s `latest_version` matches.
- [ ] **Both surfaces agree with each other and with the binaries** — site version == GitHub release version == `gpn-node --version` of the built artifact. A mismatch here is how "0.3.52 is live" and "the fleet runs 0.3.50" both end up true.
- [ ] **`sitemap.xml` lastmod is regenerated from git, not hand-edited** — `scripts/gen-sitemap-lastmod.py`,
      then `scripts/gen-sitemap-lastmod.py --check` exits 0. lastmod is Google's re-crawl hint, and a
      stale one says "nothing changed". (Added 2026-12-08, row 392: 25 of 26 entries were stale — five
      docs pages edited that day still claimed 2026-11-24, and four of them were stuck in "Discovered
      — currently not indexed".)
      **Run it AFTER the publish commit, not before.** The `release: publish` commit itself edits
      `/download` and `/docs/downloads`, so a regeneration done at 11:3x is stale by 19:2x — measured
      2026-12-12 on 0.3.104: this box was ticked "all 27 entries current", then `a74cfe3e` moved both
      pages and the live sitemap carried lastmods 2–3 days older than the real edit. Re-run
      `scripts/gen-sitemap-lastmod.py --check` at filing time; `scripts/check-site-version.sh` now
      fails on drift, so a stale sitemap fails the same check that certifies the version surfaces.

- [ ] **Every capability added in this bundle is discoverable from gpncoin.ai.** For each item that
      adds or changes a capability (chat, image, video, audio, fine-tuning, ML), the page that
      documents it exists, its example request actually works, and the capability is named in the
      site's own text — not only in the API. A shipped feature nobody can find is not shipped.
      (Added 2026-11-20: audio generation shipped in 0.3.61 and `grep -ri 'audio|speech|tts|voice'
      website/` returned zero matches two releases later.)
      **One box per capability, not one lumped box.** The generator emits a copy of this box for each
      capability the batch adds, titled with the capability name, so a release that ships two features
      cannot tick **one** of them and call the section complete. (Added 2026-11-20: 0.3.63 carried one
      capability — audio — and the single box hid two defects underneath it: the site proxy's 64 KB
      body cap rejected every real reference clip, and the raw-socket write truncated past ~64 KB.
      Both were only visible by **running the example with a real 5–15 s clip**, which is what the
      "example request actually works" clause means: paste the output, not the intent.)

## 7c. Publish the canary proof — without it the fleet cannot update

**The updater refuses to install a release on any non-canary node until
`https://gpncoin.ai/canary.json` proves THAT version** (`update::canary_gate`). Publishing the
proof is a release step, not an afterthought: 0.3.82 and 0.3.83 both shipped without it and the
whole fleet stayed pinned to 0.3.81 for two releases (found 2026-11-27 00:20 PT).

**Since row 290 this publishes itself**: `scripts/canary-auto.sh` runs from
`gpn-canary-auto.timer` every 10 minutes on the canary host — it reads the published version,
requires the RUNNING node to report it, takes the newest `Completed` job for a provider on that
host (id greater than the last proof's `job_id`), publishes, and polls the live URL. The boxes
below verify it happened; the commands are the manual fallback for when the timer is not running.
`release-cut.sh --verify-published` refuses to pass (and `release-status.sh` reports PROBLEM)
while `canary.json` names a different version.

- [ ] **Generate the proof from the RUNNING process, never from a file.**
      `scripts/canary-report.py --provider <canary provider account> --job-id <a job Completed on
      this version>` — it reads `system_version` from the node's own RPC and a `Completed` row in
      the AP's `/jobs`, and refuses to write anything if either is missing.
      notes: The job must have been served AFTER the update — a stale job from the previous
      version passes the script's checks and proves nothing. Send one with `"mode":"onchain"`
      and confirm `/jobs` shows that job id `Completed` for the canary's provider.
- [ ] **`scripts/canary-publish.sh --report <file>`** commits `website/canary.json` and pushes; it
      refuses anything not green. Quote the commit sha it prints.
- [ ] **`https://gpncoin.ai/canary.json` serves the new version twice, ten seconds apart** (the
      site deploys on push; poll until it does, and do not tick on the repo file alone).
- [ ] A non-canary node now updates unattended — `C:\gpn\update.log` (Windows) or
      `journalctl --user -u gpn-update` (Linux) shows it installing instead of `HELD here`.

## 8. Verify as a stranger would

**Run the command, do not hand-check** (queue #246). `archive/0.3.68.md` §8 was ticked green
against a Windows URL that returned 404 to anonymous callers; a hand-tick cannot tell a
reachable asset from a captive-portal page. This command takes no token and no cookie jar, and
fails unless every manifest filename exists verbatim in the release its URL points at:

```
scripts/release-cut.sh --verify-published --version <version>
```

- [ ] **`--verify-published` exits 0** for this version; paste its three lines (`linux: …`,
  `windows: …`, `PASS: …`) — they carry the byte counts and sha256 a stranger would get.
- [ ] Anonymous download of **both** assets from `gpncoin.ai` succeeds.
- [ ] **sha256 and size match** the manifest for both.
- [ ] Docs stamp and `downloads.md` show the same version; the live URL was polled, not the repo.

## 9. Deploy and confirm

- [ ] One node updates **itself** — no hand-copying.
- [ ] The **running process** reports the new version (check `(Get-Process gpn-node).Path` first).
- [ ] Log shows `check → stop → download → swap → start → CONFIRMED <version> running`.
- [ ] Previous version retained for rollback; a failed update leaves the node **running**, not down.

## 10. Prove the behaviour

- [ ] The change observed on a real machine, with timestamps and the actual output.
- [ ] Peers hold >5 minutes; no new `Reason:` bans; no unexpected `gpn-isolated`/`gpn-forked`.
- [ ] Mark the task row `DONE (date)` with version, commit sha and the evidence line.

---

## 10b. Record how long the steps took

- [ ] `scripts/release-timing.py <version> --json docs/releases/timing/<version>.json` and commit
      `docs/releases/timing/<version>.md`. It replays the checklist's git history and reports, per
      box, when it was ticked, elapsed since the checklist existed, and the gap since the previous
      tick — so the next estimate is measured rather than guessed.
- [ ] Name the slowest step and say what would shorten it. A step that is slow because it waits on
      a machine is not the same as one that is slow because it was re-done three times.

## 11. If a step is stuck — escalate, do not wait

Every step has a budget. **Exceeding it is a signal to stop and review that step, not to keep
waiting.** Waiting is what turned a 20-minute CI run into eight hours of silence.

| Step | Budget | When exceeded |
|---|---|---|
| 1-2 tests/implement | 2 h | the change is bigger than the row; split it or report |
| 3 bump/lockstep | 15 min | a manifest disagrees — find which one, do not bypass |
| 4 CI green | 60 min | read the failing job, or check the runner is online; a queued run with 0 jobs for 10 min is stuck |
| 5 both builds | 40 min | check the runner claimed the job; Windows cold build is 40-75 min, so re-check before declaring stuck |
| 6 artifact scan | 5 min | if the strings are missing, **stop the release** — do not publish a build without the change |
| 7 cut | 15 min | `release-cut` is idempotent; re-run with `--dry-run` first and read what it refuses |
| 8 anonymous download | 10 min | Cloudflare cache or a missing mirror; poll again, then check the asset exists |
| 9 deploy/confirm | 15 min | read `update.log` and `last-exit.json`; a failed update must have rolled back |
| 10 prove behaviour | 60 min | if it cannot be observed, say so and mark the row BLOCKED with the reason |

**When a budget is exceeded, do this — in order, and no guessing:**

1. **Read that step's own logs** (job log, `update.log`, `release-cut` output, node log). The
   step is failing for a reason it has already recorded.
2. **Check the version history around it** — did this step ever work, and what changed since?
3. **State the blocker in one line** in the release's checklist copy, with the timestamp.
4. **Choose a path**: retry once, work around it, or escalate to Jeremy with that one line.
5. **Never repeat the same attempt twice without new information.** A second identical try is a
   guess wearing a uniform.

**Escalate to Jeremy when**: a step is stuck past its budget twice, a decision is needed
(publish anyway? accept a degraded artifact?), or a step cannot be performed at all. One line:
what is stuck, since when, what it needs.

---

## Must never regress

- Private/LAN addresses in shipped defaults (0.3.29 broke every remote box)
- Loopback in advertised listen addresses (caused box 1's self-dial storm)
- Launcher execing a stale `bin\` copy instead of `versions/current`
- Env flags that silently disable a feature (`GPN_SITE_ELECT`, `GPN_SELF_HEAL`)
- Mechanisms with no caller — grep for a call site, not a definition
- A version that moves in `Cargo.toml` but not in `releases.json`, or vice versa

## Persistent working rules (carried into every release, and into the cron)

These live here, in the repo, so they survive any job being recreated. The cron reads this file;
it does not carry its own private copy of the rules.

### 0a. Check CI for HEAD before any box
Ask GitHub for the CI run on `origin/main`'s HEAD.
- **failure** → that is the box: read the failing job's log, **quote the exact error line**,
  classify it (our code / our test / environment / upstream), fix the cause, run the narrowest
  local check, push once. Nothing else proceeds while HEAD is red.
- **queued / in progress** → wait, say nothing.
- **success** → continue.

Reporting "CI is red" without the failing line is noise, not a status.

### 0c. An empty query result is not evidence of absence (added 2026-11-19)
A `Get-Service` that returns nothing, a `grep` with no matches, a `journalctl -u` that prints
nothing: each of these means *that command found nothing*, not *the thing is absent*. Before
claiming something is missing, ask it a different way:

- Is a Windows process running? `Get-Process`, `Get-CimInstance Win32_Process`, `Get-ScheduledTask`
  — not `Get-Service` (a per-user runner has no service entry).
- Is a CI runner available? the **GitHub API** (`/actions/runners`) — not anything local.
- Is a unit logging? `journalctl --user -u <unit>` — a non-`--user` query returns zero matches for
  a *healthy* user unit, which reads identically to a dead one.

**A queued job behind a busy single-slot runner is contention, not a fault.** Say which it is, with
the field that proves it (`status`, `busy`), before proposing a repair.

### 0b. When something fails, diagnose and fix — do not park it
A red CI, a failed build, a failed start, a failed update, a failed test, a failed publish: each
has a cause recorded somewhere.
1. **Read the failure itself** — job log, node log, `last-exit.json`, command output, the test's own
   assertion. Quote the line.
2. **Classify it** — our code, our test, environment (disk, offline runner, missing tool), upstream.
3. **Fix the cause** — change the code; correct or name the environment problem; add a guard on our
   side for upstream behaviour.
4. **Re-run the narrowest thing that proves it.**
5. Only if it genuinely cannot be fixed here: **stop and hand over instructions a person can follow**
   — see §0f below. "Needs a human" is a conclusion, not a shortcut past step 3.

### 0f. A fix makes it work; "stop and notify" is not a fix (owner rule, 2026-12-02)

**A fix is: work out what is actually wrong, then make it work correctly or as expected.** Exiting,
refusing to start, disabling the feature or telling the user to do it themselves are *not* fixes —
they are the failure with a better error message.

- **First** find the cause with evidence (log line, exit code, reproduced failure).
- **Then** make it behave correctly: repair the input, correct the assumption, add the fallback,
  retry the transient, resolve to a consistent state and continue.
- **Stopping is only legitimate when no software-side path exists** — a credential only the owner
  has, a machine that is off, a decision that is genuinely theirs, a venue that does not exist.
  Even then: the stop must come with **step-by-step instructions** (exact commands, expected output,
  what to do if that output differs), not "the owner must fix this".
- A node that exits because its state is inconsistent is **down**; a node that repairs itself to the
  newest consistent state is **fixed**. Prefer the second in every design decision.
- The same rule governs reports: "X is broken" is not a status. "X failed with <line>; I changed <Y>;
  it now does <Z>" is.

### 0c. Long steps are dispatched, not waited on
A build or deploy outlasts one run. Start it, **write the handle (run id / commit sha) into the
checklist box**, stop. The next run polls it once and continues. State lives in the checklist,
never in a run's memory.

### 0d. Evidence must be re-derivable
Tick with something a machine can re-run:
- good: `releases.json version=0.3.61 (polled 23:41Z)`, `Get-Process gpn* → MainWindowTitle blank`, a commit sha
- not a tick: "verified", "confirmed working", "looks right"

### 0e. Self-check the previous tick
Before starting a new box, re-run the previous tick's evidence line. If it no longer holds,
un-tick it and say which claim failed.
