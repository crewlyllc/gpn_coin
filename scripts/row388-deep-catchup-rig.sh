#!/bin/bash
# Row 388 live half — DEEP-fork catch-up convergence (behind node adopts a >288-deep
# heavier branch in one pass, with no "not asking again" deadlock).
#
# Shape (loopback only, spare ports; the production node on 30333/9944 is never touched):
#   * mine a shared prefix PREFIX blocks on node S, with a WITNESS connected (a node
#     that sees 0 peers pauses sealing by design, row 384 — the witness is what keeps
#     the seal running);
#   * copy the data dir to A and B, delete each copy's libp2p secret so the two nodes
#     get DIFFERENT peer ids (else they refuse to peer with themselves);
#   * A mines slowly (CPU light-cache miner, 2 cores) to A_TARGET, with its own witness;
#   * B mines fast (GPU, most cores) to B_TARGET, with its own witness, so it is both
#     TALLER and HEAVIER;
#   * stop A, restart it in STANDBY (no sealing) with B as its reserved peer; B adds A
#     as a reserved peer; A must download B's branch via catch_up:
#       same block hash at the check height, peers >= 1 throughout,
#       ZERO "not asking again" lines.
#
# Acceptance for row 388 is live convergence, not a green unit test.
# Run detached:  setsid scripts/row388-deep-catchup-rig.sh &   (logs to $ROOT/rig.log)
# Verdict:       $ROOT/status + $ROOT/ROW388-VERDICT.md
set -u
ROOT=${ROOT:-/tmp/row388/rig}
BIN=${BIN:-/home/jeremyg/.ci-cache/gpn-node-target/release/gpn-node}
SPEC=${SPEC:-$ROOT/raw.json}
PREFIX=${PREFIX:-24}
A_TARGET=${A_TARGET:-40}
B_TARGET=${B_TARGET:-340}       # >= 288 + A_TARGET so depth > 288 at reconnect
MINING_TIMEOUT=${MINING_TIMEOUT:-9000}   # seconds to reach the targets
CATCHUP_TIMEOUT=${CATCHUP_TIMEOUT:-1800} # done-when: <= 30 min
MINDEPTH=${MINDEPTH:-288}                # required A-vs-B height gap (smoke tests set this low)
A_RPC=9781; B_RPC=9783; WA_RPC=9782; WB_RPC=9784; SS_RPC=9780; WSR_RPC=9785
A_PORT=30781; B_PORT=30783; WA_PORT=30782; WB_PORT=30784; SS_PORT=30780; WSR_PORT=30785
A_CPUS=${A_CPUS:-0-1}
NPROC=$(nproc)
B_CPUS=${B_CPUS:-2-$(( NPROC - 1 ))}
W_CPUS=${W_CPUS:-0-1}
ALL_CPUS="0-$(( NPROC - 1 ))"

mkdir -p "$ROOT"
# kill only this rig's nodes (match on the unique base path)
for d in /proc/[0-9]*; do
  pid=${d#/proc/}
  [ "$pid" = "$$" ] && continue
  c=$(tr '\0' ' ' < "$d/cmdline" 2>/dev/null) || continue
  case "$c" in *"--base-path $ROOT"*) kill -9 "$pid" 2>/dev/null;; esac
done
sleep 4
rm -rf "$ROOT"; mkdir -p "$ROOT"
exec >> "$ROOT/rig.log" 2>&1
status() { echo "$1" > "$ROOT/status"; echo "=== STATUS: $1"; }
status RUNNING
echo "=== rig start $(date -u +%FT%TZ) bin=$BIN nproc=$NPROC"

rpc() { curl -s -m 6 -H 'Content-Type: application/json' \
  -d "{\"id\":1,\"jsonrpc\":\"2.0\",\"method\":\"$2\",\"params\":${3:-[]}}" \
  "http://127.0.0.1:$1"; }
jid() { rpc "$1" system_localPeerId | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"])
except Exception: print("")'; }
wait_jid() { local rpcp=$1 t=${2:-240} i=0 id=""
  while [ "$i" -lt "$t" ]; do id=$(jid "$rpcp"); [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 2; i=$((i+2)); done; echo ""; return 1; }
height() { rpc "$1" chain_getHeader | python3 -c 'import sys,json
try: print(int(json.load(sys.stdin)["result"]["number"],16))
except Exception: print(-1)'; }
headoftip() { rpc "$1" chain_getHeader | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"]["parentHash"])
except Exception: print("")'; }
hash_at() { rpc "$1" chain_getBlockHash "[$2]" | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"])
except Exception: print("")'; }
peers() { rpc "$1" system_health | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"]["peers"])
except Exception: print(0)'; }
workof() { python3 -c 'import json,sys
try:
  d=json.load(open(sys.argv[1])); print(d.get("work",0), d.get("height",0))
except Exception: print(0,0)' "$1/chain-work.json" 2>/dev/null; }

node() { # dir port rpcport keyfile cpus standby reserved [extra-env] [logtag]
  local dir=$1 port=$2 rpcp=$3 key=$4 cpus=$5 standby=$6 reserved=${7:-} xenv=${8:-} logtag=${9:-}
  mkdir -p "$dir"
  rm -f "$dir/chains/gpn_dev/network/secret_ed25519" 2>/dev/null
  local extra=()
  [ -n "$reserved" ] && extra+=(--reserved-nodes "$reserved")
  env $xenv GPN_REQUIRE_DIALABLE=0 GPN_STANDBY="$standby" GPN_SEAL_LEASE=1 \
  taskset -c "$cpus" "$BIN" \
    --chain "$SPEC" --base-path "$dir" --name "r388-$(basename "$dir")" \
    --node-key-file "$key" --listen-addr "/ip4/127.0.0.1/tcp/$port" \
    --no-mdns --no-seed --no-discoverable --no-upnp --no-telemetry --no-prometheus \
    --rpc-port "$rpcp" --rpc-methods unsafe --rpc-cors all \
    --sync full --force-authoring --in-peers 8 --out-peers 8 --reserved-only \
    --database paritydb -l "info,runtime::gpu-pow=debug,fork_choice=debug" \
    "${extra[@]}" \
    > "$ROOT/${logtag:-$(basename "$dir")}.log" 2>&1 &
  echo $!
}
wait_height() { local rpcp=$1 target=$2 t=$3 i=0 h
  while [ "$i" -lt "$t" ]; do h=$(height "$rpcp"); [ "$h" -ge "$target" ] && return 0
    sleep 5; i=$((i+5)); done; return 1; }
attach() { # node_rpc node_port node_key witness_rpc witness_port witness_key tag
  local nrpc=$1 nport=$2 nkey=$3 wrpc=$4 wport=$5 wkey=$6 tag=$7
  local nid wid
  nid=$(wait_jid "$nrpc" 240); wid=$(wait_jid "$wrpc" 240)
  echo "  [$tag] node=$nid witness=$wid"
  rpc "$nrpc" system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$wport/p2p/$wid\"]" >/dev/null
  rpc "$wrpc" system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$nport/p2p/$nid\"]" >/dev/null
  echo "$wid"
}

# ---- spec: build a dev raw spec from THIS binary, no boot nodes / telemetry ----
if [ ! -s "$SPEC" ]; then
  "$BIN" build-spec --chain dev --raw > "$ROOT/raw.tmp" 2>>"$ROOT/rig.log" || { status FAILED-spec; exit 2; }
  python3 - "$ROOT/raw.tmp" "$SPEC" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
d['bootNodes']=[]
if 'telemetryEndpoints' in d: d['telemetryEndpoints']=None
json.dump(d,open(sys.argv[2],'w'))
PY
fi

mkdir -p /tmp/row388/no-icd
CPU_ONLY="OCL_ICD_VENDORS=/tmp/row388/no-icd"
SELF="/ip4/127.0.0.1/tcp/30999/p2p/12D3KooWKiDgAJ53LdVn8vCJcwBPVZNfKEAfYV6QT3XYfLyiPGQe"

for k in S WS A B WA WB; do head -c 32 /dev/urandom > "$ROOT/key$k"; done

echo "--- phase 1: prefix to #$PREFIX on S (witness WS)"
PS=$(node "$ROOT/S" "$SS_PORT" "$SS_RPC" "$ROOT/keyS" 0-1 0 "$SELF" "" S)
PWS=$(node "$ROOT/WS" "$WSR_PORT" "$WSR_RPC" "$ROOT/keyWS" 0-1 1 "" "" WS)
attach "$SS_RPC" "$SS_PORT" keyS "$WSR_RPC" "$WSR_PORT" keyWS p1 >/dev/null
sleep 20; echo "  p1 peers S=$(peers "$SS_RPC") WS=$(peers "$WSR_RPC")"
wait_height "$SS_RPC" "$PREFIX" 3600 && echo "prefix at #$(height "$SS_RPC")" || echo "PREFIX TIMEOUT at #$(height "$SS_RPC")"
hS=$(height "$SS_RPC")
kill "$PS" "$PWS" 2>/dev/null; sleep 10
read -r wS _ < <(workof "$ROOT/S"); echo "prefix end: #$hS work=$wS"
if [ "$hS" -lt "$PREFIX" ]; then status FAILED-prefix; exit 3; fi

cp -a "$ROOT/S" "$ROOT/A"; cp -a "$ROOT/S" "$ROOT/B"

echo "--- phase 2a: A (full machine) mines its own divergent branch to #$A_TARGET"
PA=$(node "$ROOT/A" "$A_PORT" "$A_RPC" "$ROOT/keyA" "$ALL_CPUS" 0 "$SELF" "" A)
PWA=$(node "$ROOT/WA" "$WA_PORT" "$WA_RPC" "$ROOT/keyWA" "$W_CPUS" 1 "" "" WA)
attach "$A_RPC" "$A_PORT" keyA "$WA_RPC" "$WA_PORT" keyWA p2a >/dev/null
sleep 20; echo "  p2a peers A=$(peers "$A_RPC") WA=$(peers "$WA_RPC")"
wait_height "$A_RPC" "$A_TARGET" "$MINING_TIMEOUT" && echo "A at #$(height "$A_RPC")" || echo "A TIMEOUT at #$(height "$A_RPC")"
hA=$(height "$A_RPC")
kill "$PA" "$PWA" 2>/dev/null; sleep 10
read -r wA _ < <(workof "$ROOT/A")
if [ "$hA" -lt "$A_TARGET" ]; then echo "--- A never reached #$A_TARGET (stuck at $hA)"; status FAILED-Ashort; exit 3; fi

echo "--- phase 2b: B (full machine) mines the heavier branch to #$B_TARGET"
PB=$(node "$ROOT/B" "$B_PORT" "$B_RPC" "$ROOT/keyB" "$ALL_CPUS" 0 "$SELF" "" B)
PWB=$(node "$ROOT/WB" "$WB_PORT" "$WB_RPC" "$ROOT/keyWB" "$W_CPUS" 1 "" "" WB)
attach "$B_RPC" "$B_PORT" keyB "$WB_RPC" "$WB_PORT" keyWB p2b >/dev/null
sleep 20; echo "  p2b peers B=$(peers "$B_RPC") WB=$(peers "$WB_RPC")"

t=0; stallB=0; lastB=-1; hB=-1
while [ "$t" -lt "$MINING_TIMEOUT" ]; do
  sleep 30; t=$((t+30))
  hB=$(height "$B_RPC")
  echo "mine t=${t}s A=#$hA | B=#$hB"
  [ "$hB" = "$lastB" ] && stallB=$((stallB+30)) || { lastB=$hB; stallB=0; }
  if [ "$stallB" -ge 600 ]; then echo "--- B STALLED at #$hB for ${stallB}s — aborting"
    kill -9 "$PB" "$PWB" 2>/dev/null; status FAILED-Bstall; exit 4; fi
  [ "$hB" -ge "$B_TARGET" ] && break
done
read -r wB _ < <(workof "$ROOT/B")
DEPTH=$((hB - hA))
echo "--- freeze: A=#$hA work=$wA | B=#$hB work=$wB | depth=$DEPTH"
echo "A tip=$(headoftip "$A_RPC")"
echo "B tip=$(headoftip "$B_RPC")"
if [ "$DEPTH" -lt "$MINDEPTH" ]; then echo "--- depth $DEPTH < $MINDEPTH: not deep enough"; kill -9 "$PA" "$PWA" "$PB" "$PWB" 2>/dev/null; status FAILED-shallow; exit 5; fi
if [ "$wB" -le "$wA" ]; then echo "--- B not heavier ($wB <= $wA)"; kill -9 "$PA" "$PWA" "$PB" "$PWB" 2>/dev/null; status FAILED-notheavier; exit 6; fi

CHECK_H=$((hB - 3))
CHECK_HASH=$(hash_at "$B_RPC" "$CHECK_H")
FROZEN_A_H=$hA; FROZEN_B_H=$hB
echo "--- check height #$CHECK_H hash=$CHECK_HASH (B's branch)"
kill "$PA" "$PWA" 2>/dev/null; sleep 10

echo "--- phase 3: A restarts in STANDBY, syncs from B (must catch up $DEPTH blocks)"
PIDA=$(node "$ROOT/A" "$A_PORT" "$A_RPC" "$ROOT/keyA" "$A_CPUS" 1 "" "$CPU_ONLY" A2)
PEERA=$(wait_jid "$A_RPC" 240); PEERB=$(jid "$B_RPC")
echo "A peer id: $PEERA ; B peer id: $PEERB"
rpc "$A_RPC" system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$B_PORT/p2p/$PEERB\"]" >/dev/null
rpc "$B_RPC" system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$A_PORT/p2p/$PEERA\"]" >/dev/null
sleep 20; echo "peers: A=$(peers "$A_RPC") B=$(peers "$B_RPC")"

t=0; peerlow=0; ok=0; same=NO
while [ "$t" -lt "$CATCHUP_TIMEOUT" ]; do
  sleep 20; t=$((t+20))
  hA=$(height "$A_RPC"); hB=$(height "$B_RPC"); p=$(peers "$A_RPC")
  [ "$p" -lt 1 ] && peerlow=$((peerlow+1))
  same=NO; [ "$hA" -ge "$CHECK_H" ] && { a=$(hash_at "$A_RPC" "$CHECK_H"); [ "$a" = "$CHECK_HASH" ] && same=YES; }
  echo "catchup t=${t}s A=#$hA | B=#$hB | peers=$p | match@#$CHECK_H=$same"
  if [ "$same" = "YES" ]; then ok=1; break; fi
done

NAG=$(grep -c "not asking again" "$ROOT/A2.log" 2>/dev/null || true)
ADOPT=$(grep -c "catch-up: adopted" "$ROOT/A2.log" 2>/dev/null || true)
: "${NAG:=0}"; : "${ADOPT:=0}"
{
  echo "# ROW 388 deep catch-up verdict — $(date -u +%FT%TZ)"
  echo
  echo "- build: $("$BIN" --version 2>/dev/null)"
  echo "- split: A #$FROZEN_A_H (work $wA) vs B #$FROZEN_B_H (work $wB), depth $DEPTH (>=$MINDEPTH required)"
  echo "- check height #$CHECK_H hash $CHECK_HASH (B branch)"
  echo "- converged within ${CATCHUP_TIMEOUT}s: $([ "$ok" = 1 ] && echo YES || echo NO) at t=${t}s"
  echo "- peers-below-1 samples: $peerlow"
  echo "- 'not asking again' lines in A2.log: $NAG"
  echo "- 'catch-up: adopted' lines: $ADOPT"
  echo "- A tip: $(headoftip "$A_RPC")"
  echo "- B tip: $(headoftip "$B_RPC")"
  echo "- RESULT: $([ "$ok" = 1 ] && [ "$NAG" -eq 0 ] && echo PASS || echo FAIL)"
} > "$ROOT/ROW388-VERDICT.md"
cat "$ROOT/ROW388-VERDICT.md"
if [ "$ok" = 1 ] && [ "$NAG" -eq 0 ]; then status DONE; RC=0; else status FAILED-catchup; RC=7; fi
kill "$PIDA" "$PB" "$PWB" 2>/dev/null
echo "=== rig end $(date -u +%FT%TZ) rc=$RC"
exit $RC
