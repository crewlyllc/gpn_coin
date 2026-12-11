#!/usr/bin/env bash
# cadence-gate-watch.sh — the CALL SITE for scripts/check-block-cadence.py.
#
# Why this exists (0.3.63, row 217/218 call-site box): the gate was written, self-tested
# and run by hand three times, but nothing invoked it on a schedule — so it could only
# report when a human remembered. Same failure mode as check-deploy-drift.sh before
# deploy-drift-watch.sh: a correct checker with no caller.
#
# What it does, no alerting (that is an owner/assistant decision, same as deploy-drift):
#   1. run the gate against the local node, attributing gaps from the node's own journal,
#   2. keep the raw 100-block sample next to the state file as re-derivable evidence,
#   3. write ~/.gpn/cadence-gate.state as one JSON object:
#        {"checked_at":"<ISO8601 Z>","exit":0,"violations":0,"max_gap_s":15.2,"message":"…"}
#   4. exit with the gate's code (0 pass, 1 fail, 2 collection/RPC error) so that
#      `systemctl --user show gpn-cadence-gate.service -p Result` is truthful.
#
# Installed as `gpn-cadence-gate.timer` (every 30 min, user unit) on the fleet host.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/.." && pwd)"
state="${GPN_CADENCE_STATE:-$HOME/.gpn/cadence-gate.state}"
sample="${GPN_CADENCE_SAMPLE:-$HOME/.gpn/cadence-gate-sample.json}"
unit="${GPN_CADENCE_UNIT:-gpn-fleet}"
rpc="${GPN_CADENCE_RPC:-http://127.0.0.1:9944}"

# the fleet supervisor may not be the unit name on every box; fall back to log-less
# attribution rather than failing collection over a unit name.
unit_args=()
if systemctl --user cat "$unit" >/dev/null 2>&1; then
  unit_args=(--journal-unit "$unit")
fi

# 2026-12-11 (row 408): the blocks come from THIS node's RPC, but on the live testnet the
# canonical chain is authored by box 1 (a GPU box), so a stall that creates a gap is
# written in box 1's node.log and nowhere in this host's journal — the gate called a
# fully-explained 145 s gap "unexplained" and stayed red. When a foreign log and a fetch
# command are configured, refresh the mirror (best effort: a fetch failure must never
# fail the gate) and attribute from both machines.
foreign_log="${GPN_CADENCE_FOREIGN_LOG:-}"
foreign_fetch="${GPN_CADENCE_FOREIGN_FETCH:-}"
if [ -n "$foreign_fetch" ] && [ -n "$foreign_log" ]; then
  mkdir -p "$(dirname "$foreign_log")"
  if timeout 30 bash -c "$foreign_fetch" > "$foreign_log.tmp.$$" 2>/dev/null \
     && [ -s "$foreign_log.tmp.$$" ]; then
    mv -f "$foreign_log.tmp.$$" "$foreign_log"
  else
    rm -f "$foreign_log.tmp.$$"
    echo "cadence gate: foreign log fetch failed ($foreign_fetch) - attributing from local sources only" >&2
  fi
fi
log_args=()
if [ -n "$foreign_log" ] && [ -s "$foreign_log" ]; then
  log_args=(--log "$foreign_log")
fi

out="$(python3 "$repo/scripts/check-block-cadence.py" --rpc "$rpc" --json "$sample" "${unit_args[@]}" "${log_args[@]}" 2>&1)"
code=$?

mkdir -p "$(dirname "$state")"
tmp="$state.tmp.$$"
# NOTE: the output travels in an env var, not on stdin — the heredoc owns stdin.
GATE_OUT="$out" python3 - "$state" "$tmp" "$code" <<'PY'
import json, os, re, sys, datetime
state, tmp, code = sys.argv[1], sys.argv[2], int(sys.argv[3])
msg = os.environ.get("GATE_OUT", "")
flat = " | ".join(l.strip() for l in msg.splitlines() if l.strip())[:2048]
m = re.search(r"max gap\s*:\s*([0-9.]+)\s*s", msg)
# clause 2 line (2026-12-02, row 339): "N suspect gap(s), K must-explain, M unexplained"
# Older output was "N suspect gap(s), M unexplained"; accept both, and treat only
# *unexplained* as the failure count (a reported-but-ordinary gap is information).
ratio = re.search(r"([0-9]+) suspect gap\(s\), ([0-9]+)(?: must-explain, ([0-9]+))? unexplained", msg)
if ratio:
    viol = int(ratio.group(3) if ratio.group(3) is not None else ratio.group(2))
    must_explain = int(ratio.group(2)) if ratio.group(3) is not None else None
else:
    ratio = re.search(r"([0-9]+) violation\(s\)", msg)
    viol = int(ratio.group(1)) if ratio else None
    must_explain = None
# clause 3 (the correlation test) has no count form: it either failed or it did not.
tail = re.search(r"FAIL a fat tail means", msg)
tail_fail = bool(tail)
tail_stat = re.search(r"clause 3 \(> [0-9.]+x mean is the correlation test\): "
                     r"observed ([0-9]+), memoryless expects ([0-9.]+), P\(X>=\d+\) = (\S+)", msg)
payload = {
    "checked_at": datetime.datetime.now(datetime.timezone.utc)
                  .replace(microsecond=0).isoformat().replace("+00:00", "Z"),
    "exit": code,
    "violations": viol,
    "must_explain": must_explain,
    "max_gap_s": float(m.group(1)) if m else None,
    "tail_fail": tail_fail,
    "tail_observed": int(tail_stat.group(1)) if tail_stat else None,
    "tail_expected": float(tail_stat.group(2)) if tail_stat else None,
    "tail_p": float(tail_stat.group(3)) if tail_stat else None,
    "message": flat,
}
with open(tmp, "w") as f:
    json.dump(payload, f)
    f.write("\n")
PY
rc=$?
if [ $rc -eq 0 ]; then
  mv -f "$tmp" "$state"
else
  rm -f "$tmp"
fi

# stdout only when it is worth a journal line
if [ "$code" -ne 0 ]; then
  echo "cadence gate: exit $code — $out"
fi
exit "$code"
