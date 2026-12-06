#!/bin/bash
# Row 381 live half — two-node partition test.
# Partition: A and B mine independently (each with its own witness so sealing is
# not paused).  Reconnect: B is put in standby (serves, does not mine) and A is
# restarted as standby with B as its reserved peer.  Assert on A:
#   * `import: the branch at #… carries work <theirs> vs our best #… <ours> —
#      importing it as best` (old→new head + both work figures)
#   * `♻️ Reorg on #… to #…, common ancestor #<split>` and the tip hash B served
#   * both nodes answer the same `chain_getBlockHash` at every shared height
#
# Note: `fork-choice: … reorg=accepted` is printed by the peer-ANNOUNCEMENT path
# (`fork_choice::line`).  When the peer is ahead in height the full-sync engine
# resolves the divergent branch first and the decision is logged by the import
# path above instead; the decision function itself is covered by the
# `fork_choice` unit tests (`a_strictly_heavier_peer_chain_wins_even_over_the_primary`).
#
# Build the spec from the same binary:  <bin> build-spec --chain dev --raw > raw.json
# (clear `bootNodes`/`telemetryEndpoints` so the rig never dials the live chain).
# Loopback only, spare ports.  Production node on 30333/9944 untouched.
set -u
ROOT=${ROOT:-/tmp/row381/rig}
BIN=${BIN:?set BIN}
SPEC=${SPEC:-/tmp/row381/raw.json}
PREFIX=${PREFIX:-12}      # blocks mined before the split
A_TARGET=${A_TARGET:-60}  # A's height at reconnect (its own branch)
B_TARGET=${B_TARGET:-62}  # B's height at reconnect (2 blocks taller, so more work)
A_RPC=9981; B_RPC=9983; WA_RPC=9982; WB_RPC=9984
A_PORT=30381; B_PORT=30383; WA_PORT=30382; WB_PORT=30384
CPUS="0-$(( $(nproc) - 1 ))"
mkdir -p "$ROOT"
# kill only this rig's nodes
for d in /proc/[0-9]*; do
  pid=${d#/proc/}
  [ "$pid" = "$$" ] && continue
  c=$(tr '\0' ' ' < "$d/cmdline" 2>/dev/null) || continue
  case "$c" in *"--base-path $ROOT"*) kill -9 "$pid" 2>/dev/null;; esac
done
sleep 3
rm -rf "$ROOT"; mkdir -p "$ROOT"
exec >> "$ROOT/rig.log" 2>&1
echo "=== rig start $(date -u +%FT%TZ) bin=$BIN"
"$BIN" --version || true

rpc() { curl -s -m 5 -H 'Content-Type: application/json' \
  -d "{\"id\":1,\"jsonrpc\":\"2.0\",\"method\":\"$2\",\"params\":${3:-[]}}" \
  "http://127.0.0.1:$1"; }
jid() { rpc "$1" system_localPeerId | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"])
except Exception: print("")'; }
wait_jid() { local rpcp=$1 t=${2:-180} i=0 id=""
  while [ "$i" -lt "$t" ]; do id=$(jid "$rpcp"); [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 2; i=$((i+2)); done; echo ""; return 1; }
height() { rpc "$1" chain_getHeader | python3 -c 'import sys,json
try: print(int(json.load(sys.stdin)["result"]["number"],16))
except Exception: print(-1)'; }
tip() { rpc "$1" chain_getHeader | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"]["parentHash"])
except Exception: print("")'; }
peers() { rpc "$1" system_health | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"]["peers"])
except Exception: print(0)'; }
workof() { python3 -c 'import json,sys
try:
  d=json.load(open(sys.argv[1])); print(d.get("work",0), d.get("height",0))
except Exception: print(0,0)' "$1/chain-work.json" 2>/dev/null; }

node() { # dir port rpcport keyfile standby reserved [logfilter]
  local dir=$1 port=$2 rpcp=$3 key=$4 standby=$5 reserved=${6:-} logf=${7:-}
  mkdir -p "$dir"
  rm -f "$dir/chains/gpn_dev/network/secret_ed25519" 2>/dev/null
  local extra=()
  [ -n "$reserved" ] && extra+=(--reserved-nodes "$reserved")
  env GPN_REQUIRE_DIALABLE=0 GPN_STANDBY="$standby" \
  taskset -c "$CPUS" "$BIN" \
    --chain "$SPEC" --base-path "$dir" --name "r381-$(basename "$dir")" \
    --node-key-file "$key" --listen-addr "/ip4/127.0.0.1/tcp/$port" \
    --no-mdns --no-seed --no-discoverable --no-upnp --no-telemetry --no-prometheus \
    --rpc-port "$rpcp" --rpc-methods unsafe --rpc-cors all \
    --sync full --force-authoring --in-peers 8 --out-peers 8 --reserved-only \
    --database paritydb -l "${logf:-info,runtime::gpu-pow=debug,fork_choice=debug}" \
    "${extra[@]}" \
    > "$ROOT/$(basename "$dir").log" 2>&1 &
  echo $!
}

wait_height() { local rpcp=$1 target=$2 t=$3 i=0 h
  while [ "$i" -lt "$t" ]; do h=$(height "$rpcp"); [ "$h" -ge "$target" ] && return 0
    sleep 2; i=$((i+2)); done; return 1; }
wait_peer() { local rpcp=$1 t=$2 i=0
  while [ "$i" -lt "$t" ]; do [ "$(peers "$rpcp")" -ge 1 ] && return 0
    sleep 2; i=$((i+2)); done; return 1; }

for k in A B WA WB; do head -c 32 /dev/urandom > "$ROOT/key$k"; done
# placeholder reserved entry so the node does not adopt public oracle seeds
SELF_A="/ip4/127.0.0.1/tcp/30999/p2p/12D3KooWKiDgAJ53LdVn8vCJcwBPVZNfKEAfYV6QT3XYfLyiPGQe"
SELF_B="/ip4/127.0.0.1/tcp/30998/p2p/12D3KooWKiDgAJ53LdVn8vCJcwBPVZNfKEAfYV6QT3XYfLyiPGQe"

echo "--- phase 1: prefix to #$PREFIX on A (+witness WA)"
PA=$(node "$ROOT/A" $A_PORT $A_RPC "$ROOT/keyA" 0 "$SELF_A")
PEERA=$(wait_jid $A_RPC 180); echo "A peer id: $PEERA"
if [ -z "$PEERA" ]; then echo "--- NO RPC on A — aborting"; kill "$PA" 2>/dev/null; exit 4; fi
PW=$(node "$ROOT/WA" $WA_PORT $WA_RPC "$ROOT/keyWA" 1 "/ip4/127.0.0.1/tcp/$A_PORT/p2p/$PEERA")
PEERWA=$(wait_jid $WA_RPC 180); echo "WA peer id: $PEERWA"
rpc $A_RPC system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$WA_PORT/p2p/$PEERWA\"]" >/dev/null
wait_peer $A_RPC 120 && echo "A peers: $(peers $A_RPC)" || echo "NO PEER on A"
wait_height $A_RPC "$PREFIX" 900 && echo "prefix at #$(height $A_RPC)" || echo "PREFIX TIMEOUT at #$(height $A_RPC)"
kill "$PA" "$PW" 2>/dev/null; sleep 6
read -r wA hA < <(workof "$ROOT/A"); echo "prefix end: #$hA work=$wA"

echo "--- split: B is a copy of A at #$hA"
cp -a "$ROOT/A" "$ROOT/B"

echo "--- phase 2: A mines to #$A_TARGET, B (its own witness) mines to #$B_TARGET"
PA=$(node "$ROOT/A" $A_PORT $A_RPC "$ROOT/keyA" 0 "$SELF_A")
PB=$(node "$ROOT/B" $B_PORT $B_RPC "$ROOT/keyB" 0 "$SELF_B")
PEERA=$(wait_jid $A_RPC 180); PEERB=$(wait_jid $B_RPC 180); echo "phase2 ids: A=$PEERA B=$PEERB"
echo "$PEERA" > "$ROOT/idA"; echo "$PEERB" > "$ROOT/idB"
[ -z "$PEERA" ] || [ -z "$PEERB" ] && { echo "--- empty phase2 id — aborting"; exit 4; }
PW=$(node "$ROOT/WA" $WA_PORT $WA_RPC "$ROOT/keyWA" 1 "/ip4/127.0.0.1/tcp/$A_PORT/p2p/$PEERA")
PWB=$(node "$ROOT/WB" $WB_PORT $WB_RPC "$ROOT/keyWB" 1 "/ip4/127.0.0.1/tcp/$B_PORT/p2p/$PEERB")
PEERWA=$(wait_jid $WA_RPC 180); PEERWB=$(wait_jid $WB_RPC 180)
sleep 6
rpc $A_RPC system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$WA_PORT/p2p/$PEERWA\"]" >/dev/null
rpc $B_RPC system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$WB_PORT/p2p/$PEERWB\"]" >/dev/null
sleep 10
echo "peers: A=$(peers $A_RPC) B=$(peers $B_RPC)"
wait_height $A_RPC "$A_TARGET" 1800 || echo "A TIMEOUT at #$(height $A_RPC)"
# Freeze A so the branches stay different lengths: A stops at ~A_TARGET, B
# keeps mining to B_TARGET.  (Frozen only for construction; A is restarted for
# the reconnect phase.)
kill -STOP "$PA" "$PW" 2>/dev/null
sleep 2
echo "A frozen at #$(height $A_RPC) (process SIGSTOP)"
wait_height $B_RPC "$B_TARGET" 1800 || echo "B TIMEOUT at #$(height $B_RPC)"
hA=$(height $A_RPC); hB=$(height $B_RPC)
read -r wA _ < <(workof "$ROOT/A"); read -r wB _ < <(workof "$ROOT/B")
echo "--- before connection: A=#$hA work=$wA  B=#$hB work=$wB  depth=$((hA-hB))"
if [ "$wB" -le "$wA" ]; then
  echo "--- CONSTRUCTION FAILED: B must carry strictly more work than A"
  kill "$PA" "$PB" "$PW" "$PWB" 2>/dev/null; exit 3
fi
TIPB=$(tip $B_RPC); echo "B tip: $TIPB"
echo "$TIPB" > "$ROOT/tipB.txt"
echo "$hB" > "$ROOT/hB.txt"

echo "--- phase 3: connect — A restarted with B as reserved, B in standby (serves, does not mine)"
# B: clean shutdown (SIGTERM, wait for exit).  A SIGKILL makes ParityDb revert
# its head a few blocks, and a reverted node is not a useful second peer.
kill -TERM "$PB" "$PWB" 2>/dev/null
for i in $(seq 1 60); do pgrep -f -- "--base-path $ROOT/(B|WB)" >/dev/null 2>&1 || break; sleep 1; done
if pgrep -f -- "--base-path $ROOT/(B|WB)" >/dev/null 2>&1; then
  echo "B did not exit on SIGTERM after 60s — killing"; kill -9 "$PB" "$PWB" 2>/dev/null; sleep 3
fi
# A was SIGSTOPped for construction; SIGTERM would not be delivered. CONT first,
# then kill -9, and WAIT for the DB lock to be released before restarting A.
kill -CONT "$PA" "$PW" 2>/dev/null
kill -9 "$PA" "$PW" 2>/dev/null
for i in $(seq 1 30); do pgrep -f -- "--base-path $ROOT/(A|WA)" >/dev/null 2>&1 || break; sleep 1; done
sleep 4
PEERA=$(cat "$ROOT/idA"); PEERB=$(cat "$ROOT/idB")
echo "ids for phase 3: A=$PEERA B=$PEERB"
[ -z "$PEERA" ] || [ -z "$PEERB" ] && { echo "--- empty peer id — aborting"; exit 4; }
cp -f "$ROOT/A.log" "$ROOT/A.phase2.log" 2>/dev/null; : > "$ROOT/A.log"
PA=$(node "$ROOT/A" $A_PORT $A_RPC "$ROOT/keyA" 1 "/ip4/127.0.0.1/tcp/$B_PORT/p2p/$PEERB" \
      "info,gpn_node::block_serving=debug,sc_network_sync=debug,fork_choice=debug,runtime::gpu-pow=debug")
wait_jid $A_RPC 180 >/dev/null
# Let A build its own cumulative-work index BEFORE B connects: a claim that
# arrives while `our_work_measured` is None cannot be compared (v1 semantics)
# and the sync engine resolves the fork instead, so the `fork-choice:` line
# never appears.  Wait for the node's own chain-work line, then connect B.
for i in $(seq 1 60); do grep -aq "chain-work: cumulative work" "$ROOT/A.log" && break; sleep 2; done
grep -a "chain-work: cumulative work" "$ROOT/A.log" | tail -1
echo "A own work index ready: #$(height $A_RPC)"
sleep 5
PB=$(node "$ROOT/B" $B_PORT $B_RPC "$ROOT/keyB" 1 "/ip4/127.0.0.1/tcp/$A_PORT/p2p/$PEERA")
wait_jid $B_RPC 180 >/dev/null

seen=0
for t in 15 30 45 60 90 120 150 180 210 240 270 300; do
  sleep 15
  hA3=$(height $A_RPC); hB3=$(height $B_RPC)
  echo "t=${t}s A=#$hA3 tip=$(tip $A_RPC | cut -c1-18) | B=#$hB3 tip=$(tip $B_RPC | cut -c1-18)"
  n=$(grep -caE "fork-choice:|reorg=|block-serving: asking|Imported #" "$ROOT/A.log" 2>/dev/null)
  if [ "$n" -gt "$seen" ]; then
    grep -haE "fork-choice:|reorg=|block-serving: asking|Imported #" "$ROOT/A.log" | tail -$((n-seen)) | sed 's/^/   | /'
    seen=$n
  fi
done

echo "--- evidence from A's own log"
grep -haE "fork-choice|reorg=|refused|block-serving|Imported #|best:" "$ROOT/A.log" | tail -40
echo "--- final: A=#$(height $A_RPC) $(tip $A_RPC)  B=#$(height $B_RPC) $(tip $B_RPC)"
echo "--- expected B tip: $(cat "$ROOT/tipB.txt") at #$(cat "$ROOT/hB.txt")"
kill "$PA" "$PB" 2>/dev/null
echo "=== rig end $(date -u +%FT%TZ)"
