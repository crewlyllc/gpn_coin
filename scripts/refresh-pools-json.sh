#!/usr/bin/env bash
# refresh-pools-json.sh — keep docs/pools.json a *dated measurement* (row 315).
#
# The dashboard reads this file (beside the executable on a deployed node, or in
# the clone on the fleet host) and refuses a measurement older than 14 days, so
# a silent operator-facing constant cannot come back. This is the call site that
# stops the file from ageing: run verify-pool.py (dns → tcp → stratum subscribe,
# optional authorize+notify) and write the result.
#
# Deliberately does NOT commit: a timer must not race the loop's commits. The
# file is committed by the next loop pass (`docs/pools.json` is data, and its
# `checked_at` is the evidence).
#
# Exit codes: 0 written; 2 the checker could not produce a document. A
# measurement where a required pool is dead is still a *successful measurement*
# (verify-pool returns 1 for it, and that is data, not a failure).
set -uo pipefail

repo="${GPN_POOLS_REPO:-$HOME/gpn-loop}"
log="${GPN_POOLS_LOG:-$HOME/.gpn/pools-refresh.log}"
out="$repo/docs/pools.json"

cd "$repo" || { echo "no clone at $repo" >&2; exit 2; }
mkdir -p "$(dirname "$log")"

# One refresh at a time; a second timer fire is a no-op, not a double fetch.
exec 9>"$(dirname "$log")/pools-refresh.lock"
flock -n 9 || { echo "refresh already running"; exit 0; }

tmp=$(mktemp "$repo/docs/.pools.XXXXXX.json")
trap 'rm -f "$tmp"' EXIT

/usr/bin/python3 "$repo/scripts/verify-pool.py" --out "$tmp" >> "$log" 2>&1
rc=$?
# 0 = every required pool up, 1 = at least one required pool down (still a
# measurement), 2+ = the checker itself failed.
if [ "$rc" -gt 1 ]; then
  printf '%s verify-pool rc=%s — no document written\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$rc" >> "$log"
  exit 2
fi

# Go through a temp file and rename, so a dashboard poll never reads a
# half-written document.
/usr/bin/python3 -c 'import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("checked_at"), "no checked_at"
assert isinstance(d.get("results"), list) and d["results"], "no results"' "$tmp" \
  || { printf '%s verify-pool produced no usable document\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >> "$log"; exit 2; }
chmod 644 "$tmp"
mv "$tmp" "$out"

live=$(/usr/bin/python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(sum(1 for r in d["results"] if r.get("ok")))' "$out")
total=$(/usr/bin/python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(len(d["results"]))' "$out")
line="refreshed $out — $live/$total pools answered (verify-pool rc=$rc)"
printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" >> "$log"
echo "$line"
