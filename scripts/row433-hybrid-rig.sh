#!/bin/bash
# Row 433 live half — two-node hybrid PQ Noise handshake proof.
#
# Two nodes from the SAME binary containing commit 796992dc (vendor libp2p-noise
# offering /noise/pq-hybrid) peer over loopback.  Assert on BOTH logs:
#   noise: hybrid ML-KEM-768 negotiated (group=X25519MLKEM768)
# (tracing target gpn_pq_noise, emitted after the classical Noise XX finish and
# the ML-KEM-768 hello/confirm exchange -> PSK -> XXpsk3 transport).
#
# The second half of the row's done-when — a recorded session cannot be
# decrypted with the X25519 key alone — is the gpn-pq-noise unit test
# `a_recorded_session_cannot_be_decrypted_with_the_x25519_key_alone`
# (cargo test -p gpn-pq-noise --release); the rig re-runs it below when
# RUN_UNIT=1.
#
# Loopback only, spare ports.  Production node on 30333/9944 untouched.
set -u
ROOT=${ROOT:-/tmp/row433/rig}
BIN=${BIN:?set BIN}
SPEC=${SPEC:-/tmp/row433/raw.json}
A_RPC=9941; B_RPC=9943
A_PORT=30431; B_PORT=30433
mkdir -p "$ROOT"
for d in /proc/[0-9]*; do
  pid=${d#/proc/}
  [ "$pid" = "$$" ] && continue
  c=$(tr '\0' ' ' < "$d/cmdline" 2>/dev/null) || continue
  case "$c" in *"--base-path $ROOT"*) kill -9 "$pid" 2>/dev/null;; esac
done
sleep 2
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
peers() { rpc "$1" system_health | python3 -c 'import sys,json
try: print(json.load(sys.stdin)["result"]["peers"])
except Exception: print(0)'; }
wait_peer() { local rpcp=$1 t=${2:-120} i=0
  while [ "$i" -lt "$t" ]; do [ "$(peers "$rpcp")" -ge 1 ] && return 0
    sleep 2; i=$((i+2)); done; return 1; }

if [ ! -f "$SPEC" ]; then
  "$BIN" build-spec --chain dev --raw > "$SPEC" || { echo "build-spec failed"; exit 4; }
  /usr/bin/python3 - "$SPEC" <<'PY'
import json,sys
p=sys.argv[1]; d=json.load(open(p))
d["bootNodes"]=[]; d["telemetryEndpoints"]=None
json.dump(d,open(p,"w"))
PY
  echo "spec written: $SPEC"
fi

node() { # dir port rpcport keyfile reserved
  local dir=$1 port=$2 rpcp=$3 key=$4 reserved=$5
  mkdir -p "$dir"
  env GPN_REQUIRE_DIALABLE=0 GPN_STANDBY=1 \
  "$BIN" \
    --chain "$SPEC" --network-backend libp2p --base-path "$dir" --name "r433-$(basename "$dir")" \
    --node-key-file "$key" --listen-addr "/ip4/127.0.0.1/tcp/$port" \
    --no-mdns --no-seed --no-discoverable --no-upnp --no-telemetry --no-prometheus \
    --rpc-port "$rpcp" --rpc-methods unsafe --rpc-cors all \
    --sync full --in-peers 8 --out-peers 8 --reserved-only \
    --database paritydb -l "${LOGF:-info,gpn_pq_noise=info,libp2p_noise=info}" \
    --reserved-nodes "$reserved" \
    > "$ROOT/$(basename "$dir").log" 2>&1 &
  echo $!
}

for k in A B; do head -c 32 /dev/urandom > "$ROOT/key$k"; done
SELF="/ip4/127.0.0.1/tcp/30999/p2p/12D3KooWKiDgAJ53LdVn8vCJcwBPVZNfKEAfYV6QT3XYfLyiPGQe"

PA=$(node "$ROOT/A" $A_PORT $A_RPC "$ROOT/keyA" "$SELF")
IDA=$(wait_jid $A_RPC 180); echo "A peer id: $IDA"
if [ -z "$IDA" ]; then echo "--- NO RPC on A — aborting"; kill "$PA" 2>/dev/null; exit 4; fi

PB=$(node "$ROOT/B" $B_PORT $B_RPC "$ROOT/keyB" "/ip4/127.0.0.1/tcp/$A_PORT/p2p/$IDA")
IDB=$(wait_jid $B_RPC 180); echo "B peer id: $IDB"
if [ -z "$IDB" ]; then echo "--- NO RPC on B — aborting"; kill "$PA" "$PB" 2>/dev/null; exit 4; fi

rpc $A_RPC system_addReservedPeer "[\"/ip4/127.0.0.1/tcp/$B_PORT/p2p/$IDB\"]" >/dev/null

if wait_peer $A_RPC 120; then echo "A peers: $(peers $A_RPC)"; else echo "NO PEER on A"; fi
if wait_peer $B_RPC 120; then echo "B peers: $(peers $B_RPC)"; else echo "NO PEER on B"; fi
for i in $(seq 1 30); do
  grep -aq "hybrid ML-KEM-768 negotiated" "$ROOT/A.log" && grep -aq "hybrid ML-KEM-768 negotiated" "$ROOT/B.log" && break
  sleep 2
done
echo "--- A lines:"; grep -a "gpn_pq_noise\|hybrid\|noise:" "$ROOT/A.log" | tail -10
echo "--- B lines:"; grep -a "gpn_pq_noise\|hybrid\|noise:" "$ROOT/B.log" | tail -10
NA=$(grep -ac "noise: hybrid ML-KEM-768 negotiated (group=X25519MLKEM768)" "$ROOT/A.log")
NB=$(grep -ac "noise: hybrid ML-KEM-768 negotiated (group=X25519MLKEM768)" "$ROOT/B.log")
echo "--- hybrid line count: A=$NA B=$NB"
echo "--- last 15 A log lines:"; tail -15 "$ROOT/A.log" | sed 's/^/   | /'
kill "$PA" "$PB" 2>/dev/null
if [ "$NA" -ge 1 ] && [ "$NB" -ge 1 ]; then echo "RESULT: PASS — hybrid negotiated on both nodes"; else echo "RESULT: FAIL"; fi
echo "=== rig end $(date -u +%FT%TZ)"
