# GPN procedures — read this first

One page for "review your procedures". Every rule here has an owner file where the detail lives;
if this page and the owner file disagree, **the owner file wins**.

## The 300-token version (read this every time, before touching the repo)

```
BEFORE ANY COMMIT OR PUSH
  [ ] cat ~/.gpn/release-in-flight        → if it exists, a release is open: STOP (§0)
  [ ] ls docs/releases/*.md | latest      → unticked checklist = a release is OPEN → STOP (§0)
  [ ] is my change website/** only?       → allowed while a release is open (§0 exception);
                                            worker/, /nodes, releases.json, AP behaviour are NOT
  [ ] does this change need a row?        → GPN-LIST.md, state per the table (see below)
  [ ] have I read the gate this touches?  → AGENTS.md: Fix / Evidence / Status-Word / Testing

BEFORE SAYING "DONE"
  [ ] published in a version?  checklist fully ticked?  a node reports the version?
      all three → COMPLETE <version>. Otherwise it is NEW or IN-PROGRESS. Never "done".
```

If a step here is wrong or missing, fix this file — it is the only summary anyone reads.

## The four states (`GPN-LIST.md` is the only queue)

| state | means | does **not** mean |
|---|---|---|
| `NEW` | added, not in any version | "not started" |
| `IN-PROGRESS` | bundled into a version being built/released | "I am working on it" |
| `COMPLETE` | published, checklist fully ticked, a node reports it | "the code is on main" |
| `BLOCKED` | needs an owner decision | "it is hard" |

Owner file: `GPN-LIST.md`, copied into `docs/UPDATE-CHECKLIST.md` §3b and `AGENTS.md`.

## Release sequencing (`docs/UPDATE-CHECKLIST.md` §0)

1. Work the checklist in order. Never tick N+1 while N is unticked.
2. **While a checklist is open, nothing else may be committed** — every extra push cancels the
   CI run for the release in flight.
3. **Exception (owner, 2026-12-14):** `website/**` presentation changes are a separate lane and may
   be pushed while a release is open. Anything that changes how GPN *works* (`worker/`, `/nodes`,
   `releases.json`, seeds, AP behaviour, the chat proxy) is a GPN change and waits.
4. Mechanical guard: `~/.gpn/release-in-flight` + `.git/hooks/pre-commit`. If the lock is missing
   while a checklist is open, **say so** (row 424: the lock is not taken at open).
5. A tick is a claim with evidence: version string, log line or commit sha next to it.

## Batch size (`docs/UPDATE-CHECKLIST.md` §0f)

- Wait for **five fixes** before opening the next version.
- **Only four things start a new version (owner, 2026-12-18; 24 h added 2026-12-28):** five or more
  `NEW` items on the list · an emergency/critical item · **the owner explicitly says so for that
  version** (never a standing carry-over from an earlier one) · **a `NEW` item that has waited 24
  hours** (`python3 scripts/new-item-age.py` → `START`/`WAIT`). On any of them, bundle **everything
  `NEW`**.
- **Exception — cut immediately** for a critical fix: people cannot connect (peering, registration,
  dialability, discovery) or AI does not work (chat, images, audio, fine-tuning, routing).
  **Critical updates must not exclude new items (owner, 2026-12-16).**
  **A critical cut still bundles every `NEW` item with it** — it jumps the queue, it does not
  exclude the queue (owner, 2026-12-16).
- Testing, measurement and audits continue meanwhile — they file **rows**, not versions.

## Gates (`~/.openclaw/workspace/AGENTS.md` — injected every session)

| gate | one line |
|---|---|
| **Evidence** | a claim needs output produced in this same turn; paste it, or say "I haven't checked" |
| **Fix** | find the cause with evidence, then *make it work*. Exiting/refusing/disabling is not a fix. Stop only when no software path exists — and then with exact commands |
| **Status word** | read the state table in `GPN-LIST.md` before writing a state word (see above) |
| **Testing** | exercise the change the way a user would; if it cannot be tested, tell Jeremy before claiming done |
| **Diagnosis order** | read the logs first, then `git log` for the failing area. Never guess between the two |
| **Website is not the node** | website presentation = separate lane; behaviour changes are GPN changes |

## Decisions (`docs/UPDATE-CHECKLIST.md` §0d)

- The loop escalates to **the assistant** via `docs/NEEDS-TRIAGE.md` (options + recommendation).
- **Only the assistant messages Jeremy**, and only when the answer changes what we build:
  product scope, economics, money, trust/security posture, which machine, anything irreversible.
- `AWAITING-OWNER` is only for a decision that survived triage.

## The one-box rule is abolished — tick as many as you can, correctly (owner, 2026-12-16)

Every run works the checklist **in order** and ticks **as many boxes as it can genuinely complete
and verify** in that run, each with evidence from that run. It stops only when: the next box
starts a long-running thing you must not block on (a build dispatch, CI, a node's self-update →
dispatch and end the run); the next box needs a code change not yet done (make it, push once, stop);
~15 minutes have passed; or a decision needs Jeremy. **"Done correctly" is the constraint — not one
box per 20-minute slot.** Measured 2026-12-16: 0.3.109 published 11:17 PT and 21 filing boxes were
still open at 14:22 PT because the old "stop after one box" rule was applied to one-API-call
verification boxes.

## Filing work

- Every change is a **row in `GPN-LIST.md`** with: what is wrong (measured, with the number), what
  was done (commit sha), and **done when** (the observable that closes it).
- Fixes with code in tree but no release are `NEW` — never `COMPLETE`.
- The loop picks `NEW` rows when it opens the next version.

## Where the detail lives

| topic | file |
|---|---|
| the queue and states | `GPN-LIST.md` |
| release procedure, §0–§10 | `docs/UPDATE-CHECKLIST.md` |
| the loop, one list, escalation | `docs/PROCEDURE.md` |
| publish checks | `docs/PUBLISH-CHECKLIST.md` |
| stability gate | `docs/STABILITY-GATE.md` |
| alarms | `docs/incident-response.md` |
| owner rules and gates | `~/.openclaw/workspace/AGENTS.md` |
| which machine is allowed | `~/.openclaw/workspace/OPS-ACCESS.md` |
