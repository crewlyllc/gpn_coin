# Design: deep-fork catch-up (converge two chains that diverged long ago)

Status: proposed, row 387. Version target 0.3.99 (or 0.4.0 if the state machine
needs a new module).
Owner decision needed: none for the mechanism; the *outcome* (which chain survives)
is decided by cumulative work, as it has been since row 383.

## 1. What happens today (measured, 2026-12-07 00:00–00:30 PT)

Both nodes run 0.3.98. Fork-choice no longer refuses anything:

```
fork-choice: work ours=53799667432 theirs=56128355814 peer=12D3KooW9w2nzq…; requesting heavier branch
(0 refusals in 40 minutes: no primary-override, no deep-fork, no NotHeavier)
```

So the *decision* is correct and the transport is what fails. The evidence, in
order of appearance:

```
peer 12D3KooW9w2nzq… best=#427890 vs ours #427880; canonical/anchor-match=unknown; using as sync source
block-serving: we have already asked 12D3KooW9w2nzq… this exact block range 2 times on this
               connection — not asking again (a third identical request is what makes the other
               side ban US). Replaying the earlier answer.
sync: peer 12D3KooW9w2nzq… abandoned 851 more request(s) mid-flight since the last report
system_health: peers 0 on both nodes
```

Three separate facts, each necessary for the deadlock:

1. **`anchor-match=unknown`.** The engine cannot name a common ancestor, so the
   peer is treated as a forward-only sync source. A fork 1,050 blocks deep is
   never walked back to a block we hold.
2. **Identical requests are refused permanently after two sends**
   (`MAX_IDENTICAL_REQUESTS_PER_CONNECTION = 2`, `block_serving.rs:1028`). That
   cap exists for a good reason (a third identical request invites a ban), but it
   is keyed to the *connection* and has no time component: after two abandons the
   range is dead until the link closes. A deep download that hits one transient
   abandon therefore cannot finish, no matter how many times the engine retries.
3. **The link keeps dropping** (`peers: 0` while announcements arrive). Each drop
   resets the dedupe, the fork request is re-issued, the first two attempts
   abandon again, and the cycle repeats — ~851 abandons per report window.

`download_accepted_fork` (`block_serving.rs:1238`, row 228) already paginates a
descending branch download in chunks of `MAX_BLOCKS_IN_RESPONSE` **when it is
reached** — but it only engages for a descending request from a hash tip with
`max > MAX_BLOCKS_IN_RESPONSE`, and the requests we see are repeating identical
small ranges, i.e. the engine never gets that far.

## 2. Goal

When a peer's chain carries strictly more work and our own fork-choice has
accepted it, **this node converges without human action, without a database
delete, and without depending on the link never blinking.**

Concretely: a node 1,000+ blocks behind on a fork adopts the heavier branch in
one pass, logging a single summary, with no per-block refusal and no permanent
dedupe deadlock.

## 3. Design

### 3.1 One explicit catch-up state machine, owned by the node

Replace "issue a fork request and hope" with an explicit, resumable sequence that
the node drives rather than the generic sync engine:

```
IDLE ──(fork-choice accepts a heavier branch, anchor unknown)──▶ ANCHOR
ANCHOR:    request descending from peer best in chunks of 128
           stop at the first block whose hash we hold  → ancestor height h_c
           (bounded: at most MAX_ANCHOR_DEPTH = 20,000 blocks or 10 minutes)
DOWNLOAD:  request ascending from h_c+1 in chunks of 128, import each chunk
           progress persisted (h_c, next_height) in the data dir so a restart resumes
VERIFY:    compare head hash with the peer's announced best
           equal → emit one summary line, clear the fork marker, IDLE
           different → back to ANCHOR once; then give up and report (never silent)
```

State lives beside the chain DB (`<base>/catch-up.json`), so a restart mid-catch-up
continues instead of starting over.

### 3.2 Retry budget replaces the permanent refusal

`MAX_IDENTICAL_REQUESTS_PER_CONNECTION` stays as the ban-avoidance guard for
*ordinary* sync, but the catch-up path gets its own budget:

- each chunk: 3 attempts, exponential backoff 2 s / 8 s / 30 s
- an abandoned response counts as an attempt, not as an answer
- after 3 failures on a peer, rotate to the next peer that serves the same branch
- a chunk is only retired when it has been *received*, never because a timer says
  "already asked"

This removes the deadlock without hammering a peer: the ban risk the cap protects
against comes from repeating the *same* request in a tight loop; a 30-second
backoff with a different range each time does not.

### 3.3 Link stability is part of the fix, not a separate bug

`peers: 0` while announcements arrive means the link closes after each exchange.
The catch-up state machine must be **indifferent** to that (it resumes), but a
dropping link still halves throughput, so this design also requires:

- one log line per disconnect with the reason the substrate side gives
  (`protocol`, `timeout`, `peer closed`, `refused`), once per peer per state
  change — not once per event
- no disconnect caused by our own sync bookkeeping: an abandoned request is the
  peer's choice and must not close the link (row 384 removed the isolation
  misread; this removes the remaining self-inflicted churn if it exists)

### 3.4 Bounds and refusals that remain

- `MAX_ANCHOR_DEPTH = 20,000` blocks. Beyond that the node does not attempt a
  reorg; it logs `catch-up: refused, fork deeper than 20,000 blocks (h_c unknown)`
  once and stays out of service for sealing (it is on a minority chain and should
  not pretend otherwise).
- Work, not length, decides which branch is downloaded — unchanged from row 383.
- No depth-based refusal below the bound: 1,050 and 10,000 are treated identically.

## 4. Tests

1. **Unit — anchor search:** given a fake header chain of 2,000 blocks and a
   common ancestor at 1,500, `find_ancestor` returns 1,500; given no common block,
   it returns `None` after `MAX_ANCHOR_DEPTH`.
2. **Unit — retry budget:** a chunk that fails twice and succeeds on the third
   attempt is imported; a chunk that fails three times retires its peer and moves
   to the next one; the dedupe map never blocks the catch-up path.
3. **Integration — partition rig (extends `scripts/row381-partition-rig.sh`):**
   two nodes from a shared prefix, partitioned until one is 600 blocks ahead
   (> the old 288 cap), reconnect, assert convergence on the heavier branch and
   exactly one `catch-up: adopted` summary line.
4. **Live acceptance (the only one that closes the row):** the real fleet.
   Whichever node is behind reaches the same head hash as the other within
   30 minutes of installing the build, `peers ≥ 1` throughout, and no
   `already asked … not asking again` line during the catch-up.

## 5. What this does not fix

- **Finality.** GPN still has `finalized #0` forever. Catching up across 1,050
  blocks is safe *because* nothing is final; once a finality gadget exists, this
  path must refuse to cross a finalized block.
- **Frequent forks.** Convergence is a repair. If the two authorities keep
  sealing independently whenever a link blinks, the repair runs constantly. The
  structural answer stays slot-leader rotation (or a checkpoint), row 388.

## 6. Rollout

1. Implement the state machine + retry budget behind `catch_up_v1` (default on).
2. Ship in the next release with row 387; no version bump beyond the next one.
3. Deploy to both boxes (both run 0.3.98 today, so the difference is one build).
4. Close the row only on the live acceptance in §4.4.
