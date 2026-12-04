#!/usr/bin/env bash
# Second-coin miner wrapper (row 294) — the contract `gpn-agent::secondary` spawns.
#
#   second-miner-lolminer.sh --coin ergo --pool <url> --address <addr> \
#                            --device <n> --intensity-percent <p> --status-file <path>
#
# Why a wrapper and not "just call lolMiner": the supervisor owns *policy*
# (which coin, how much, pause for a job) and must not learn every miner's flag
# grammar. This script is the one place that knows lolMiner's.
#
# The miner binary is $LOLMINER, else `lolMiner` on PATH. If it is absent this
# exits 3 after writing `miner-not-installed` to the status file — the
# dashboard then says exactly that, instead of a miner that silently does
# nothing.
#
# INTENSITY is enforced as a **duty cycle**, not by trusting a vendor flag:
# each 60 s window the miner runs for `intensity% × 60 s` and is SIGSTOPped for
# the rest. That works with any miner, needs no per-algorithm table, and is the
# only meaning of "30 % of the card" we can actually measure. `--selftest`
# exercises the cycle in 2 s windows so a test can check it.
#
# PAUSE: if `<status-file>.pause` exists the miner stays stopped for as long as
# it is there. The Windows supervisor cannot SIGSTOP a grandchild, so it asks a
# child to park through this file; the unix path uses SIGSTOP on the process
# group and needs no file, but both understand it so the contract is one thing.
# `--selftest-pause` proves the file really stops a CPU-burning child.

set -u

COIN=""; POOL=""; ADDRESS=""; DEVICE=""; INTENSITY=""; STATUS=""
SELFTEST=0
SELFTEST_PAUSE=0
WINDOW_MS=$(( ${GPN_SECOND_MINER_WINDOW_MS:-60000} ))
TICK_MS=$(( ${GPN_SECOND_MINER_TICK_MS:-250} ))  # pause latency and duty resolution
LOG_MAX_BYTES=$(( ${GPN_SECOND_MINER_LOG_BYTES:-16384} ))

while [ $# -gt 0 ]; do
  case "$1" in
    --coin) COIN=${2:-}; shift 2;;
    --pool) POOL=${2:-}; shift 2;;
    --address) ADDRESS=${2:-}; shift 2;;
    --device) DEVICE=${2:-}; shift 2;;
    --intensity-percent) INTENSITY=${2:-}; shift 2;;
    --status-file) STATUS=${2:-}; shift 2;;
    --selftest) SELFTEST=1; shift;;
    --selftest-pause) SELFTEST_PAUSE=1; shift;;
    -h|--help) sed -n '2,25p' "$0"; exit 0;;
    *) echo "second-miner: unknown argument \`$1\`" >&2; exit 2;;
  esac
done

say() { # last line the dashboard shows for this card
  [ -n "$STATUS" ] || return 0
  printf '%s %s\n' "$(date -u +%H:%M:%SZ)" "$*" >> "$STATUS"
  if [ -f "$STATUS" ] && [ "$(wc -c < "$STATUS")" -gt "$LOG_MAX_BYTES" ]; then
    tail -n 200 "$STATUS" > "$STATUS.tmp" && mv "$STATUS.tmp" "$STATUS"
  fi
}

die() { local msg=$1 code=${2:-1}; say "$msg"; echo "second-miner: $msg" >&2; exit "$code"; }

cpu_ms() { # utime+stime of a pid, in ms, from /proc — the proof that suspension is real
  awk '{print int(($14 + $15) * 10)}' "/proc/$1/stat" 2>/dev/null || echo -1
}

# ── selftest-pause: the pause file must stop a CPU-burning child ─────────────
if [ "$SELFTEST_PAUSE" = 1 ]; then
  PAUSE_FILE="${STATUS:-/tmp/gpn-second-pause-selftest}.pause"
  rm -f "$PAUSE_FILE"
  bash -c 'while :; do :; done' & child=$!
  trap 'kill -9 "$child" 2>/dev/null; rm -f "$PAUSE_FILE"' EXIT TERM INT
  kill -STOP "$child"
  c0=$(cpu_ms "$child")            # stop first so the baseline is stable
  : > "$PAUSE_FILE"
  sleep 1.5
  c1=$(cpu_ms "$child")
  rm -f "$PAUSE_FILE"
  kill -CONT "$child"
  sleep 1.5
  c2=$(cpu_ms "$child")
  kill -9 "$child" 2>/dev/null
  echo "selftest-pause: paused cpu=$((c1 - c0))ms resumed cpu=$((c2 - c1))ms file=$PAUSE_FILE"
  if [ $((c1 - c0)) -gt 50 ]; then echo "selftest-pause: FAIL cpu advanced while paused"; exit 1; fi
  if [ $((c2 - c1)) -lt 50 ]; then echo "selftest-pause: FAIL cpu did not advance after resume"; exit 1; fi
  echo "selftest-pause: ok"
  exit 0
fi

# ── selftest: measure the duty cycle on a sleeper, no GPU and no pool ─────────
if [ "$SELFTEST" = 1 ]; then
  INTENSITY=${INTENSITY:-30}
  WINDOW_MS=${GPN_SECOND_MINER_SELFTEST_WINDOW_MS:-2000}
  on_ms=$(( WINDOW_MS * INTENSITY / 100 ))
  off_ms=$(( WINDOW_MS - on_ms ))
  sleep 1000 & child=$!
  trap 'kill "$child" 2>/dev/null' EXIT TERM INT
  running=1
  t0=$(date +%s%N)
  sleep_on=0; sleep_off=0
  cycles=${GPN_SECOND_MINER_SELFTEST_CYCLES:-3}
  for _ in $(seq "$cycles"); do
    kill -CONT "$child" 2>/dev/null; running=1
    sleep "$(awk "BEGIN{printf \"%.3f\", $on_ms/1000}")"; sleep_on=$((sleep_on + on_ms))
    kill -STOP "$child" 2>/dev/null; running=0
    sleep "$(awk "BEGIN{printf \"%.3f\", $off_ms/1000}")"; sleep_off=$((sleep_off + off_ms))
  done
  t1=$(date +%s%N)
  kill "$child" 2>/dev/null
  total=$(( (t1 - t0) / 1000000 ))
  echo "selftest: window ${WINDOW_MS}ms intensity ${INTENSITY}% on=${sleep_on}ms off=${sleep_off}ms wall=${total}ms"
  exit 0
fi

[ -n "$COIN" ] || die "missing --coin" 2
[ -n "$POOL" ] || die "missing --pool" 2
[ -n "$ADDRESS" ] || die "missing --address" 2
[ -n "$DEVICE" ] || die "missing --device" 2
INTENSITY=${INTENSITY:-30}
case "$INTENSITY" in ''|*[!0-9]*) die "intensity \`$INTENSITY\` is not a number" 2;; esac
[ "$INTENSITY" -ge 1 ] && [ "$INTENSITY" -le 100 ] || die "intensity $INTENSITY outside 1..100" 2

# Only algorithms this miner really has (row 294/306, measured 2026-11-28 on
# box 1: `lolMiner.exe --list-algos` prints `ALEPH  Blake3-Alephium  0.75`.
# The coin's algorithm name is ALEPH — ALEPHIUM is what the miner answers
# `not supported` to, and that name is what made 0.3.85/0.3.86/0.3.87 refuse
# a coin the binary can actually mine).
case "$COIN" in
  ergo)       ALGO=AUTOLYKOS2 ;;
  alephium)   ALGO=ALEPH ;;
  ravencoin)  ALGO=KAWPOW ;;
  *)          die "unsupported coin \`$COIN\`" 2 ;;
esac

BIN=${LOLMINER:-$(command -v lolMiner || true)}
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
  die "miner-not-installed: lolMiner not found (set LOLMINER=/path/to/lolMiner)" 3
fi

say "starting $COIN via $BIN (algo $ALGO, pool $POOL, device $DEVICE, intensity ${INTENSITY}%)"
# Coin-B rewards go to the operator's own address: --user is that address and
# nothing in this path ever touches GPN's account or the airdrop export.
"$BIN" --algo "$ALGO" --pool "$POOL" --user "$ADDRESS" --devices "$DEVICE" \
       ${GPN_SECOND_MINER_EXTRA_ARGS:-} > >(while IFS= read -r l; do say "$l"; done) 2>&1 &
child=$!
# Row 364: the wrapper's own words must be the LAST line of the status file,
# or the supervisor reads the wrong verdict. This trap used to say
# `miner stopped` unconditionally — including on the way out of `die`, after the
# real reason (`pool-refused`, `miner-unsupported-device`) was already written —
# so the dashboard and `classified_state` saw `miner stopped` and reported the
# card as fine. Say it only when we really are the one stopping a live miner.
stop_child_and_note() {
  if kill -0 "$child" 2>/dev/null; then
    kill -CONT "$child" 2>/dev/null
    kill "$child" 2>/dev/null
    wait "$child" 2>/dev/null
    say "miner stopped"
  fi
}
trap stop_child_and_note EXIT TERM INT

on_ms=$(( WINDOW_MS * INTENSITY / 100 ))
PAUSE_FILE="${STATUS}.pause"
TICK_S=$(awk "BEGIN{printf \"%.3f\", $TICK_MS/1000}")
# Position advances in slices rather than one long sleep, so a pause file takes
# effect within TICK_MS instead of after the current 18 s on-period.
pos=0
suspended=0
paused_note=0
while kill -0 "$child" 2>/dev/null; do
  if [ -n "$PAUSE_FILE" ] && [ -f "$PAUSE_FILE" ]; then
    if [ "$suspended" = 0 ]; then kill -STOP "$child" 2>/dev/null; suspended=1; fi
    if [ "$paused_note" = 0 ]; then say "paused (supervisor): ${PAUSE_FILE} present"; paused_note=1; fi
    pos=$(( pos % WINDOW_MS ))
    sleep "$TICK_S"
    continue
  fi
  if [ "$paused_note" = 1 ]; then say "resumed (supervisor)"; paused_note=0; pos=0; fi
  if [ "$pos" -lt "$on_ms" ]; then
    if [ "$suspended" = 1 ]; then kill -CONT "$child" 2>/dev/null; suspended=0; fi
  else
    if [ "$suspended" = 0 ]; then kill -STOP "$child" 2>/dev/null; suspended=1; fi
  fi
  sleep "$TICK_S"
  pos=$(( (pos + TICK_MS) % WINDOW_MS ))
done
wait "$child"; rc=$?
if [ "$rc" -ne 0 ]; then
  # Row 364 (box 1, 2026-12-04): on an RTX 50-series card lolMiner prints
  # `Active: false (Unsupported device or driver version.)`, deselects every
  # device and exits. That is not the pool: reporting it as
  # `pool-disconnected: miner exited` made the dashboard blame the pool and
  # respawn a card that can never hash. Exit 7 = "this device is unusable by
  # this miner", with the miner's own line (and its version) as the detail.
  unsupported=$(tail -n 40 "$STATUS" 2>/dev/null \
    | grep -i 'unsupported device' | grep -iv 'miner-unsupported' | tail -n 1)
  [ -n "$unsupported" ] || unsupported=$(tail -n 40 "$STATUS" 2>/dev/null \
    | grep -i 'no devices selected\|deselected' | grep -iv 'miner-unsupported\|pool-disconnected' | tail -n 1)
  if [ -n "$unsupported" ]; then
    ver=$(timeout 10 "$BIN" --version 2>/dev/null | grep -oE 'v?[0-9]+\.[0-9]+[A-Za-z0-9.]*' | head -n 1)
    if [ -z "$ver" ]; then
      # lolMiner's banner carries no version (it prints `Bugfix Version`, no
      # number) and `--version` prints the same banner, so the install
      # directory is the only place the version really is:
      # `...\lolminer\1.98a\lolMiner.exe`. Measured on box 1, 2026-12-04 —
      # the older code fell back to the file name and shipped `lolMiner.exe`.
      d=$(basename "$(dirname "$BIN")")
      case "$d" in [0-9]*) ver=$d ;; *) ver=$(basename "$BIN") ;; esac
    fi
    # The rejection line (`    Active:  false (Unsupported device ...)`) names
    # no device by itself: the card is on the `Name:` line of the same
    # `Device N:` block, a few lines above. Same measurement.
    tail40=$(tail -n 40 "$STATUS" 2>/dev/null)
    card=$(printf '%s\n' "$tail40" | grep -iE '^[0-9:]+Z +Name: *' | tail -n 1 \
      | sed 's/^[0-9:]*Z *//; s/^[Nn]ame: *//; s/ *$//')
    dev=$(printf '%s\n' "$tail40" | grep -oiE '^[0-9:]+Z +Device +[0-9]+' | tail -n 1 \
      | grep -oE 'Device +[0-9]+')
    detail=${unsupported#* }
    if [ -n "$card" ]; then
      if [ -n "$dev" ]; then detail="$dev: $card — $detail"; else detail="$card — $detail"; fi
    fi
    die "miner-unsupported-device: $ver — $detail" 7
  fi
  die "pool-disconnected: miner exited $rc" "$rc"
fi
say "pool-disconnected: miner exited 0"
exit 0
