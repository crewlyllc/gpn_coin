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

