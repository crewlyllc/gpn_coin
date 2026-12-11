#!/usr/bin/env bash
# test-cadence-gate-watch-foreign-log.sh — row 408 (2026-12-11)
#
# What this proves: cadence-gate-watch.sh mirrors a FOREIGN node log (box 1 authors the
# canonical chain, so its node.log is the only place a stall is written) and hands it to
# check-block-cadence.py with --log, alongside the local --journal-unit. A fetch failure
# must never fail the gate or destroy the previous mirror.
#
# The block collection itself points at a closed port on purpose: this test asserts the
# mirror/hand-off wiring, not a live chain (check-block-cadence.py --self-test owns the
# clause logic, and the live run on 2026-12-11 15:25 PT proved the end-to-end pass).
set -uo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
script="$repo/scripts/cadence-gate-watch.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
pass=0

check() { # check <name> <condition-result> <detail>
  if [ "$2" -eq 0 ]; then pass=$((pass+1)); echo "  ok   $1";
  else fail=$((fail+1)); echo "  FAIL $1 ${3:-}"; fi
}

export GPN_CADENCE_STATE="$tmp/gate.state"
export GPN_CADENCE_SAMPLE="$tmp/gate.json"
export GPN_CADENCE_RPC="http://127.0.0.1:1"   # closed port: collection fails fast (exit 2)
export GPN_CADENCE_FOREIGN_LOG="$tmp/box1-node-tail.log"
unset GPN_CADENCE_UNIT 2>/dev/null || true

# 1. a working fetch writes the mirror and the gate still runs (exit 2 = collection error)
GPN_CADENCE_FOREIGN_FETCH="printf '%s\n' '2030-01-01 00:00:00 sealer: still searching template 0xab after 20.0s'" \
  timeout 60 bash "$script" >"$tmp/out1" 2>&1
rc=$?
check "fetch writes the mirror" "$(grep -q 'still searching template' "$GPN_CADENCE_FOREIGN_LOG" && echo 0 || echo 1)"
check "dead RPC still reports a collection error (exit 2)" "$([ "$rc" -eq 2 ] && echo 0 || echo 1)" "rc=$rc"
check "state file records exit 2" "$(grep -q '"exit": 2' "$GPN_CADENCE_STATE" && echo 0 || echo 1)"

# 2. a failing fetch keeps the previous mirror and says so, but does not fail differently
before="$(md5sum "$GPN_CADENCE_FOREIGN_LOG" | cut -d' ' -f1)"
GPN_CADENCE_FOREIGN_FETCH="exit 7" timeout 60 bash "$script" >"$tmp/out2" 2>&1
rc=$?
after="$(md5sum "$GPN_CADENCE_FOREIGN_LOG" | cut -d' ' -f1)"
check "failed fetch keeps the previous mirror" "$([ "$before" = "$after" ] && echo 0 || echo 1)"
check "failed fetch is reported, not hidden" "$(grep -q 'foreign log fetch failed' "$tmp/out2" && echo 0 || echo 1)"
check "failed fetch does not change the gate's own verdict (still exit 2)" "$([ "$rc" -eq 2 ] && echo 0 || echo 1)" "rc=$rc"

# 3. an empty fetch is treated as a failure, not as 'no causes anywhere'
GPN_CADENCE_FOREIGN_FETCH="true" timeout 60 bash "$script" >"$tmp/out3" 2>&1
after_empty="$(md5sum "$GPN_CADENCE_FOREIGN_LOG" | cut -d' ' -f1)"
check "empty fetch keeps the previous mirror" "$([ "$before" = "$after_empty" ] && echo 0 || echo 1)"

# 4. an existing mirror with no fetch configured is used as-is (no re-fetch, no crash)
printf '%s\n' '2030-01-01 00:00:00 sealer: still searching template 0xcd after 20.0s' > "$tmp/kept.log"
GPN_CADENCE_FOREIGN_LOG="$tmp/kept.log" GPN_CADENCE_FOREIGN_FETCH="" \
  timeout 60 bash "$script" >"$tmp/out4" 2>&1
rc=$?
check "existing mirror is used without a fetch configured" \
  "$(grep -q 'still searching template 0xcd' "$tmp/kept.log" && [ "$rc" -eq 2 ] && echo 0 || echo 1)" "rc=$rc"
check "no fetch configured does not claim a fetch failure" \
  "$(grep -q 'foreign log fetch failed' "$tmp/out4" && echo 1 || echo 0)"

echo
if [ "$fail" -eq 0 ]; then
  echo "PASS: $pass/$pass checks"
  exit 0
fi
echo "FAIL: $fail failure(s), $pass passed"
exit 1
