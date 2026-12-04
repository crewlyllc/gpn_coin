#!/usr/bin/env bash
# test-second-miner-unsupported.sh — row 364: a device the miner refuses is not
# a pool outage.
#
# Measured on box 1, 2026-12-04 (RTX 5070 Ti, driver 610.88, lolMiner 1.98a):
# the miner printed `Active: false (Unsupported device or driver version.)`,
# deselected every device and exited; the wrapper wrote
# `pool-disconnected: miner exited <rc>`, so the dashboard blamed the pool and
# the supervisor respawned a card that can never hash, forever.
#
# What must be true:
#   * that output makes the wrapper exit 7, not the miner's own code;
#   * the status file's last line names the device AND the miner version and
#     says `miner-unsupported-device` (never `pool-disconnected`);
#   * a genuine pool failure is still `pool-disconnected` (no over-matching).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
WRAPPER="$HERE/../second-miner-lolminer.sh"
PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "  ok   — $1"; }
bad() { FAIL=$((FAIL+1)); echo "  FAIL — $1"; }

TMP="$(mktemp -d)"
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

# A fake lolMiner: prints the real banner and the real device-rejection line,
# then exits non-zero — exactly what 1.98a did on the 5070 Ti.
cat > "$TMP/lolminer-unsupported" <<'SH'
#!/bin/sh
echo "lolMiner 1.98a"
echo "Device 0: NVIDIA GeForce RTX 5070 Ti (16302 MByte) Active: false (Unsupported device or driver version.)"
echo "All devices deselected or failed compatiblity check. Closing lolMiner"
sleep 0.2
exit 134
SH
chmod +x "$TMP/lolminer-unsupported"

# A fake lolMiner with a real pool failure: no device line, a stratum drop.
cat > "$TMP/lolminer-pool" <<'SH'
#!/bin/sh
echo "lolMiner 1.98a"
echo "Lost connection to stratum server pool.woolypooly.com:3106"
sleep 0.2
exit 134
SH
chmod +x "$TMP/lolminer-pool"

run_card() { # $1 = miner binary, $2 = status file ⇒ exit code
  GPN_SECOND_MINER_WINDOW_MS=60000 GPN_SECOND_MINER_TICK_MS=50 \
  LOLMINER="$1" "$WRAPPER" --coin alephium \
    --pool eu.alph.k1pool.com:1220 --address 1BoatSLRHtKNngkdXEeobR76b53LETtpyT \
    --device 0 --intensity-percent 30 --status-file "$2" >/dev/null 2>&1
}

# ── 1. the 5070 Ti case ──────────────────────────────────────────────────────
STATUS="$TMP/secondary-0.log"
set +e
run_card "$TMP/lolminer-unsupported" "$STATUS"; rc=$?
set -e
[ "$rc" = 7 ] && ok "exit 7 for an unsupported device (got $rc)" \
              || bad "exit 7 for an unsupported device (got $rc)"
LAST="$(grep -v '^[0-9:]*Z starting ' "$STATUS" | tail -n 1)"
case "$LAST" in
  *miner-unsupported-device*) ok "status names miner-unsupported-device" ;;
  *) bad "status names miner-unsupported-device: $LAST" ;;
esac
case "$LAST" in
  *"5070 Ti"*) ok "status names the card" ;;
  *) bad "status names the card: $LAST" ;;
esac
case "$LAST" in
  *1.98a*) ok "status names the miner version" ;;
  *) bad "status names the miner version: $LAST" ;;
esac
case "$LAST" in
  *pool-disconnected*) bad "must not claim a pool fault: $LAST" ;;
  *) ok "does not claim a pool fault" ;;
esac

# ── 2. a real pool failure keeps its own verdict ─────────────────────────────
STATUS2="$TMP/secondary-0.pool.log"
set +e
run_card "$TMP/lolminer-pool" "$STATUS2"; rc2=$?
set -e
[ "$rc2" = 134 ] && ok "pool failure keeps the miner's exit code (got $rc2)" \
                 || bad "pool failure keeps the miner's exit code (got $rc2)"
LAST2="$(tail -n 1 "$STATUS2")"
case "$LAST2" in
  *pool-disconnected*) ok "pool failure still reports pool-disconnected" ;;
  *) bad "pool failure still reports pool-disconnected: $LAST2" ;;
esac
case "$LAST2" in
  *miner-unsupported-device*) bad "pool failure must not be a device fault: $LAST2" ;;
  *) ok "pool failure is not reported as a device fault" ;;
esac

echo
echo "second-miner-unsupported: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
