#!/usr/bin/env python3
"""Cadence gate for rows 217/218 — asserts the acceptance wording decided 2026-11-20.

Acceptance (docs/NEEDS-TRIAGE.md, items 217/218; assistant decision A, revised 2026-11-20
after the arithmetic showed an absolute ceiling is unsatisfiable on a healthy chain):

  over a 100-block window on the live testnet, using each block's *authored*
  `Timestamp::Now` (chain time, not our import time):

    1. no inter-block gap exceeds 10 x the window mean  (blunt detector), AND
    2. every gap large enough to be *significant* has a *cause in the node's own output*
       inside that window: a sealer heartbeat, a slow-solve WARN, a blocked-submit WARN,
       a GPU error, a panic, a restart, or a self-heal window. "Significant" is derived
       from the window size (EXPLAIN_ALPHA), not fixed at 3x: see the note below.

Why clause 2 is attribution and not an absolute ceiling: at a 15-16 s mean a memoryless
hashing race produces a gap >45 s about 5.4 % of the time, i.e. ~5 offending gaps per 99 and
a 0.4 % chance of a clean window. Both live samples (11:12 PT: 4 violations, 12:05 PT: 6)
matched that prediction exactly, so an absolute ceiling measures the arrival process, not us.
What is *ours* to answer for is the silent stop: a 153 s hole with nothing in the log is a
failure, and a 153 s hole with `SealWatch ... unsolved 153 s` in the log is explained.

That reasoning applies to the *threshold* too, and clause 2 originally did not (fixed
2026-12-02, row 339): "every gap above 3x the mean needs a cause" demands attribution for
n*e^-3 = ~5 ordinary gaps per 99-gap window, so a healthy chain failed it most runs (03:00
PT 2026-12-02: 6 suspects, 5 unexplained, mean 15.5 s and no stall anywhere). A gap is now
*required* to be explained only when a memoryless chain would produce one that large in
fewer than EXPLAIN_ALPHA windows (~1 in 20); gaps between the reporting floor and that
ratio are printed for context and never fail the gate. The 153 s silent stop is unaffected:
at a 16 s mean it is 9.3x, well above the ~7.6x explain threshold for a 99-gap window.

Exit codes: 0 pass, 1 fail (with the offending gaps printed), 2 RPC/collection error.

Usage:
  scripts/check-block-cadence.py                  # last 100 blocks from the local node
  scripts/check-block-cadence.py --journal-unit gpn-fleet   # attribute gaps from the node log
  scripts/check-block-cadence.py --log node.log    # attribute from a captured log file
  scripts/check-block-cadence.py --blocks 100 --rpc http://127.0.0.1:9944
  scripts/check-block-cadence.py --json out.json   # also write the raw sample for evidence
  scripts/check-block-cadence.py --self-test       # clause logic against synthetic windows
"""
import argparse
import datetime as dt
import json
import math
import re
import struct
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.request

M64 = 0xFFFFFFFFFFFFFFFF


def _xxh64(data, seed=0):
    """Real xxHash64. (Until 2026-12-02 this ignored `seed` and started from `len(data)`,
    so `twox128` returned xxh64(d,0) twice and every `state_getStorage` key built from it
    was wrong -- reads returned null and the null was misread as "the runtime has no such
    storage". Vectors: _xxh64(b"") == 0xef46db3751d8e999,
    twox128(b"System") == 26aa394eea5630e07c48ae0c9558cef7.)"""
    P1 = 0x9E3779B185EBCA87
    P2 = 0xC2B2AE3D27D4EB4F
    P3 = 0x165667B19E3779F9
    P4 = 0x85EBCA77C2B2AE63
    P5 = 0x27D4EB2F165667C5

    def rotl(x, r):
        return ((x << r) | (x >> (64 - r))) & M64

    def rnd(acc, inp):
        acc = (acc + inp * P2) & M64
        return (rotl(acc, 31) * P1) & M64

    def merge(acc, val):
        acc ^= rnd(0, val)
        return (acc * P1 + P4) & M64

    n = len(data)
    i = 0
    if n >= 32:
        v1 = (seed + P1 + P2) & M64
        v2 = (seed + P2) & M64
        v3 = seed
        v4 = (seed - P1) & M64
        while i + 32 <= n:
            v1 = rnd(v1, int.from_bytes(data[i:i + 8], 'little')); i += 8
            v2 = rnd(v2, int.from_bytes(data[i:i + 8], 'little')); i += 8
            v3 = rnd(v3, int.from_bytes(data[i:i + 8], 'little')); i += 8
            v4 = rnd(v4, int.from_bytes(data[i:i + 8], 'little')); i += 8
        b = (rotl(v1, 1) + rotl(v2, 7) + rotl(v3, 12) + rotl(v4, 18)) & M64
        b = merge(b, v1); b = merge(b, v2); b = merge(b, v3); b = merge(b, v4)
    else:
        b = (seed + P5) & M64
    b = (b + n) & M64
    while i + 8 <= n:
        b ^= rnd(0, int.from_bytes(data[i:i + 8], 'little'))
        b = (rotl(b, 27) * P1 + P4) & M64
        i += 8
    if i + 4 <= n:
        b ^= (int.from_bytes(data[i:i + 4], 'little') * P1) & M64
        b = (rotl(b, 23) * P2 + P3) & M64
        i += 4
    while i < n:
        b ^= (data[i] * P5) & M64
        b = (rotl(b, 11) * P1) & M64
        i += 1
    b ^= b >> 33
    b = (b * P2) & M64
    b ^= b >> 29
    b = (b * P3) & M64
    b ^= b >> 32
    return b


def twox128(d):
    return struct.pack('<Q', _xxh64(d, 0)) + struct.pack('<Q', _xxh64(d, 1))


TS_KEY = "0x" + twox128(b"Timestamp").hex() + twox128(b"Now").hex()

RPC = "http://127.0.0.1:9944"

# A line that explains a long gap. Kept to literals a human writes in code, not module
# names: the heartbeat and the two WARNs are what branch fix/218-sealer-heartbeat emits.
CAUSE_RE = re.compile(
    r"(sealer: still searching|sealer: slow solve|seal submit for pre_hash|"
    r"no template from consensus|gpu (?:error|fault|reset)|sealing failed|"
    r"panic|"
    # Row 410 (2026-12-12): `self-heal` alone is NOT a cause. The fleet prints a
    # divergence check every 300 s on a healthy node -- "self-heal: divergence
    # verdict: match", "self-heal: armed", "divergence check: ..." -- so a bare
    # `self-heal` alternative marked almost any long gap explained (measured: the
    # 22:00:42 PT gate quoted a benign verdict: match line as the cause of a
    # 309.97 s gap). Only a self-heal that actually ACTED is a cause; a restart is
    # still matched by the plain `restart` alternative below.
    r"self[- ]?heal: (?:divergence verdict: (?:mismatch|differs|diverged|no match)|"
    r"reorg|rebuild|recover|repair)|"
    r"node (?:start|exit)|restart)",
    re.IGNORECASE,
)

LOG_TIME_RE = re.compile(r"(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2})")

# Row 338: a gap caused by OUR OWN restart is invisible to the child-output scan,
# because the child is not running while it is down. systemd writes the lifecycle
# lines into the same unit journal, so they are read and matched separately.
RESTART_EVENT_RE = re.compile(
    r"(?:Stopping (?P<stop>[\w@.\-]+\.service)|Started (?P<start>[\w@.\-]+\.service)|"
    r"\bversion (?P<ver>\d+\.\d+\.\d+)\b|(?P<paused>block sealing is PAUSED))"
)


def rpc(method, params=None, timeout=20, attempts=3):
    """One JSON-RPC call, retried on a transient stall.

    Why (2026-12-11, measured): the hourly `timeshift --check --scripted` snapshot at
    xx:00 stalls disk IO for tens of seconds, and one 10 s read timeout failed the entire
    100-block collection with exit 2 at exactly 04:00:37 (2026-12-09) and 04:00:57
    (2026-12-11). The node itself was healthy in both windows (`sealer: still searching
    template …` in its own journal, gate re-run by hand ⇒ PASS). A collection probe must
    not be able to call a healthy chain failed because a backup job touched the disk, so a
    timed-out/refused call is retried with backoff before it is allowed to raise.
    """
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method,
                       "params": params or []}).encode()
    last = None
    for attempt in range(max(1, attempts)):
        if attempt:
            time.sleep(0.5 * (2 ** (attempt - 1)))
        try:
            req = urllib.request.Request(
                RPC, data=body, headers={"Content-Type": "application/json"})
            return json.load(urllib.request.urlopen(req, timeout=timeout)).get("result")
        except (urllib.error.URLError, TimeoutError, ConnectionError, OSError) as e:
            last = e
    raise last


def block_timestamp_ms(block_hash):
    """pallet_timestamp::Now as set by the block itself: the first extrinsic is
    `timestamp.set(now)` (pallet 40, call 5, era/immortal header, then a compact u64).
    Reading it from the block body is version-independent; `state_getStorage` on
    TS_KEY returned None for every block on spec 52, so it is no longer relied on.
    (2026-12-02: that None was not the runtime. `twox128` ignored its seed, so the key
    was wrong -- see `_xxh64`. State reads work now; this path stays because it is
    cheaper and needs no key.)"""
    b = rpc("chain_getBlock", [block_hash])
    exs = (b or {}).get("block", {}).get("extrinsics", [])
    if not exs:
        return None
    ex = bytes.fromhex(exs[0][2:]) if isinstance(exs[0], str) else bytes(exs[0])
    i = 4  # pallet index, call index, era/immortal + sign bit, then compact
    if len(ex) <= i:
        return None
    b0 = ex[i]
    mode = b0 & 3
    if mode == 0:
        return b0 >> 2
    if mode == 1:
        if len(ex) < i + 2:
            return None
        return int.from_bytes(ex[i:i + 2], 'little') >> 2
    if mode == 2:
        if len(ex) < i + 4:
            return None
        return int.from_bytes(ex[i:i + 4], 'little') >> 2
    n = (b0 >> 2) + 4
    if len(ex) < i + 1 + n:
        return None
    return int.from_bytes(ex[i + 1:i + 1 + n], 'little')


def parse_log_lines(text):
    """-> [(datetime, line)] for every line carrying an ISO-ish timestamp."""
    out = []
    for ln in text.splitlines():
        m = LOG_TIME_RE.search(ln)
        if not m:
            continue
        try:
            t = dt.datetime.strptime(m.group(1) + " " + m.group(2), "%Y-%m-%d %H:%M:%S")
        except ValueError:
            continue
        out.append((t, ln))
    return out


def parse_restart_events(text):
    """-> [{'t': datetime, 'kind': 'stop'|'start'|'version'|'paused', 'text': line}]

    Read from the SAME captured output as the cause scan. systemd's 'Stopping X.service'
    and 'Started X.service' are the only record of a restart from the child's journal:
    the child writes nothing while it is not running (row 338).
    """
    out = []
    for t, line in parse_log_lines(text):
        m = RESTART_EVENT_RE.search(line)
        if not m:
            continue
        kind = ('stop' if m.group('stop') else 'start' if m.group('start')
                else 'version' if m.group('ver') else 'paused')
        out.append({'t': t, 'kind': kind, 'text': line.strip(),
                    'version': m.group('ver')})
    return out


def _restart_summary(events):
    """One line naming the stop/start times, the version change, and the PAUSED span."""
    hhmmss = lambda e: e['t'].strftime('%H:%M:%S')
    stops = [e for e in events if e['kind'] == 'stop']
    starts = [e for e in events if e['kind'] == 'start']
    vers = [e for e in events if e['kind'] == 'version']
    pauses = [e for e in events if e['kind'] == 'paused']
    parts = []
    if stops or starts:
        bits = []
        if stops:
            bits.append('stopped ' + ','.join(hhmmss(e) for e in stops[:2]))
        if starts:
            bits.append('started ' + ','.join(hhmmss(e) for e in starts[:2]))
        parts.append(' / '.join(bits))
    if vers:
        parts.append('version ' + ','.join(sorted({e['version'] for e in vers})))
    if pauses:
        span = hhmmss(pauses[0])
        if len(pauses) > 1:
            span += '..' + hhmmss(pauses[-1])
        parts.append(f'sealing PAUSED {span}')
    if not parts:
        return ''
    return 'host restart: ' + '; '.join(parts)


def read_journal(unit, since_s):
    since = (dt.datetime.now() - dt.timedelta(seconds=since_s)).strftime("%Y-%m-%d %H:%M:%S")
    p = subprocess.run(["journalctl", "--user", "-u", unit, "--since", since,
                        "--no-pager", "-o", "short-iso"],
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"journalctl --user -u {unit} failed: {p.stderr.strip()[:200]}")
    return p.stdout


# --- clause 1 threshold: sample-size aware -------------------------------------
# A PoW chain with n miners is (to a very good approximation) a memoryless aggregate:
# each gap is Exponential(mean) and the median is 0.693 x the mean. Measured on
# 4,892 live gaps on 2026-12-01 (mean 15.81 s, median 11.00 s) the tail matched the
# exponential to within 1 % out to 10x: 204 gaps in 3-5x (211 predicted), 36 in 5-10x
# (33 predicted). So a fixed "no gap may exceed 10x the mean" rule fails on sampling
# noise alone: P(gap > 10x) = e^-10 = 4.5e-5 per gap, ~4.5e-3 per 99-gap window, i.e.
# roughly once every 4.6 days (48 windows/day) on a perfectly healthy chain.
#
# Clause 1 is therefore a threshold tied to a false-alarm budget: the largest gap may
# not exceed the value that a memoryless chain would exceed only FA_TARGET times per
# window. Clause 3 is the complement -- it is the *correlation* detector, because a
# fleet that stalls together fattens the mid-tail counts (5x+) even when no single gap
# looks extreme.
FA_TARGET = 1e-3        # windows in which clause 1 is allowed to fire by chance
TAIL_RATIO = 5.0        # the band whose count clause 3 tests
TAIL_ALPHA = 1e-3       # Poisson tail probability for clause 3
MIN_RATIO = 6.0         # never set clause 1 below the historic fixed ceiling/1.7
EXPLAIN_ALPHA = 0.05    # windows in which a memoryless chain may produce a gap that big


def auto_max_ratio(n_gaps):
    """Gap/mean ceiling such that a memoryless chain trips clause 1 FA_TARGET per window."""
    n = max(1, int(n_gaps))
    p = FA_TARGET / n
    if p >= 1.0:
        p = 1.0
    return max(MIN_RATIO, -math.log(p))


def derive_explain_ratio(n_gaps, floor=3.0):
    """Gap/mean above which clause 2 *requires* a cause.

    A memoryless chain produces n*e^-r gaps above r x the mean per window, so r =
    ln(n/EXPLAIN_ALPHA) is the ratio an ordinary window exceeds only EXPLAIN_ALPHA of the
    time. Below it a gap is reported but not held against the node; above it, silence is a
    finding.
    """
    n = max(1, int(n_gaps))
    p = min(1.0, EXPLAIN_ALPHA / n)
    if p >= 1.0:
        return float(floor)
    return max(floor, -math.log(p))


def poisson_sf(k, lam):
    """P(X >= k) for X ~ Poisson(lam)."""
    if k <= 0:
        return 1.0
    term = math.exp(-lam)
    cdf = term
    for i in range(1, k):
        term *= lam / i
        cdf += term
    return max(0.0, 1.0 - cdf)


def analyse(rows, max_ratio=None, attribute_ratio=3.0, log_lines=None,
            restart_events=None):
    """Pure function: blocks -> verdict. `rows` is [{'number','hash','ts'}].

    `max_ratio=None` means "derive it from the gap count" (see auto_max_ratio).
    `restart_events` are systemd lifecycle entries (parse_restart_events): a gap
    containing one is attributed to the host restart even though the child was
    silent -- that silence is the restart, not an unexplained stall.
    """
    gaps = []
    for a, b in zip(rows, rows[1:]):
        gaps.append({"from": a["number"], "to": b["number"],
                     "t_from": a["ts"], "t_to": b["ts"],
                     "gap": round(b["ts"] - a["ts"], 2)})
    mean = statistics.fmean(g["gap"] for g in gaps)
    median = statistics.median(g["gap"] for g in gaps)
    mx = max(gaps, key=lambda g: g["gap"])
    auto = max_ratio is None
    if auto:
        max_ratio = auto_max_ratio(len(gaps))
    over_ratio = [g for g in gaps if g["gap"] > max_ratio * mean]
    # clause 3: is the mid-tail fatter than a memoryless aggregate would produce?
    tail_obs = sum(1 for g in gaps if g["gap"] > TAIL_RATIO * mean)
    tail_lam = len(gaps) * math.exp(-TAIL_RATIO)
    tail_p = poisson_sf(tail_obs, tail_lam)
    tail_fail = tail_p < TAIL_ALPHA
    suspect = [g for g in gaps if g["gap"] > attribute_ratio * mean]
    explain_ratio = derive_explain_ratio(len(gaps), attribute_ratio)
    for g in suspect:
        g["must_explain"] = g["gap"] > explain_ratio * mean

    for g in suspect:
        causes = []
        if log_lines:
            for t, line in log_lines:
                if g["t_from"] < t.timestamp() <= g["t_to"] and CAUSE_RE.search(line):
                    causes.append(line.strip())
                    if len(causes) == 3:
                        break
        inside = [e for e in (restart_events or [])
                  if g["t_from"] < e["t"].timestamp() <= g["t_to"]]
        if inside:
            g["restart_events"] = inside
            # A lifecycle event is a cause even with no child log line; keep the
            # child lines too, but put the restart first -- it names the mechanism.
            causes = [_restart_summary(inside)] + causes
        g["causes"] = causes
        g["unexplained"] = not causes

    # Only a statistically significant gap is held against the node. `suspect` stays
    # whole so the render can show the ordinary mid-tail for context.
    unexplained = [g for g in suspect if g["unexplained"] and g["must_explain"]]
    return {
        "rows": rows, "gaps": gaps, "mean": mean, "median": median,
        "max_gap": mx["gap"], "over_ratio": over_ratio, "suspect": suspect,
        "unexplained": unexplained,
        "attribution_available": log_lines is not None,
        "restart_attribution_available": restart_events is not None,
        "explain_ratio": explain_ratio,
        "max_ratio": max_ratio, "max_ratio_auto": auto,
        "false_alarm_per_window": len(gaps) * math.exp(-max_ratio),
        "attribute_ratio": attribute_ratio,
        "tail_ratio": TAIL_RATIO, "tail_observed": tail_obs,
        "tail_expected": tail_lam, "tail_p": tail_p, "tail_fail": tail_fail,
        "pass": not over_ratio and not unexplained and not tail_fail,
    }


def render(rep):
    out = []
    rows = rep["rows"]
    out.append(f"window          : blocks {rows[0]['number']}..{rows[-1]['number']} "
               f"({len(rows)} blocks, {len(rep['gaps'])} gaps)")
    out.append(f"authored span   : {rows[-1]['ts'] - rows[0]['ts']:.1f} s "
               f"({(rows[-1]['ts'] - rows[0]['ts']) / 3600:.2f} h)")
    out.append(f"mean gap        : {rep['mean']:.2f} s   median {rep['median']:.2f} s")
    out.append(f"max gap         : {rep['max_gap']:.2f} s")
    out.append(f"clause 1 (<= {rep['max_ratio']:.2f}x mean = "
               f"{rep['max_ratio'] * rep['mean']:.1f} s"
               f"{', auto: 1-in-%d-window false-alarm budget' % round(1 / rep['false_alarm_per_window']) if rep['max_ratio_auto'] and rep['false_alarm_per_window'] > 0 else ''})... "
               f"{len(rep['over_ratio'])} violation(s)")
    for g in rep["over_ratio"]:
        out.append(f"   FAIL #{g['from']} -> #{g['to']}  {g['gap']:.2f} s "
                   f"({g['gap'] / rep['mean']:.2f}x mean)")
    if not rep["attribution_available"]:
        out.append(f"clause 2 (> {rep['attribute_ratio']:g}x mean must be explained): "
                   f"{len(rep['suspect'])} suspect gap(s), NO LOG SUPPLIED — "
                   "every one counts as unexplained")
    else:
        out.append(f"clause 2 (> {rep['attribute_ratio']:g}x mean reported, "
                   f"> {rep['explain_ratio']:.2f}x mean must be explained): "
                   f"{len(rep['suspect'])} suspect gap(s), "
                   f"{sum(1 for g in rep['suspect'] if g.get('must_explain'))} must-explain, "
                   f"{len(rep['unexplained'])} unexplained")
    for g in rep["suspect"]:
        ratio = g["gap"] / rep["mean"]
        if g["unexplained"] and g.get("must_explain"):
            out.append(f"   FAIL #{g['from']} -> #{g['to']}  {g['gap']:.2f} s ({ratio:.2f}x) "
                       "— nothing in the node's output explains it")
        elif g["unexplained"]:
            out.append(f"   info #{g['from']} -> #{g['to']}  {g['gap']:.2f} s ({ratio:.2f}x) "
                       "— no cause line, below the significance threshold (memoryless tail)")
        else:
            out.append(f"   ok   #{g['from']} -> #{g['to']}  {g['gap']:.2f} s ({ratio:.2f}x) "
                       f"— explained: {g['causes'][0][:110]}")
    out.append(f"clause 3 (> {rep['tail_ratio']:g}x mean is the correlation test): "
               f"observed {rep['tail_observed']}, memoryless expects "
               f"{rep['tail_expected']:.2f}, P(X>={rep['tail_observed']}) = "
               f"{rep['tail_p']:.3g}")
    if rep["tail_fail"]:
        out.append(f"   FAIL a fat tail means the miners stall TOGETHER — "
                   f"{rep['tail_observed']} gaps over {rep['tail_ratio']:g}x where a "
                   f"memoryless aggregate expects {rep['tail_expected']:.2f}")
    out.append("")
    if rep["pass"]:
        out.append("RESULT: PASS — cadence acceptance (217 restated + 218 attribution, "
                   "2026-11-20) is met")
    else:
        out.append("RESULT: FAIL — cadence acceptance (217 restated + 218 attribution, "
                   "2026-11-20) is not met")
    return "\n".join(out)


T0 = 1_700_000_000.0  # synthetic epoch shared by synthetic() and _log()


def synthetic(window):
    """window: list of gaps in seconds -> rows with synthetic chain timestamps."""
    t = T0
    rows = [{"number": 1000, "hash": "0xsynthetic", "ts": t}]
    for i, gap in enumerate(window):
        t += gap
        rows.append({"number": 1001 + i, "hash": "0xsynthetic", "ts": t})
    return rows


def _log(lines):
    """('2026-11-20 11:12:00', text) -> [(datetime, line)] like parse_log_lines."""
    base = dt.datetime.fromtimestamp(T0)
    out = []
    for offset, text in lines:
        out.append((base + dt.timedelta(seconds=offset),
                    f"2026-11-20 11:12:00 {text}"))
    return out


def self_test():
    """Clause logic against fixed windows. Fails loudly; prints one line per case."""
    failures = 0
    cases = 0
    steady = [15.0] * 99

    def check(name, rep, want_pass):
        nonlocal failures, cases
        cases += 1
        got = rep["pass"]
        tag = "ok  " if got == want_pass else "FAIL"
        if got != want_pass:
            failures += 1
        print(f"  {tag} {name}: pass={got} (wanted {want_pass}), "
              f"clause1={len(rep['over_ratio'])}, "
              f"unexplained={len(rep['unexplained'])}/{len(rep['suspect'])}")

    # 1. a healthy window with nothing odd in it
    check("steady 15 s window", analyse(synthetic(steady)), True)

    # 2. one 153 s silent stop: 9.95x mean, so clause 1 alone would let it through;
    #    the attribution clause must fail it because no log line explains it.
    stall = [15.0] * 40 + [153.0] + [15.0] * 58
    rep = analyse(synthetic(stall))
    check("153 s stop, no log", rep, False)
    assert rep["over_ratio"] == [], "153 s stop must not trip the 10x clause (it is 9.95x)"
    assert len(rep["unexplained"]) == 1

    # 3. the same stop, with the sealer heartbeat inside the window: explained -> pass
    heart = _log([
        (40 * 15 + 20, "sealer: still searching template 0xab after 20.0s "
                       "(4 nonce window(s) searched, GPU healthy, submit not yet attempted)"),
        (40 * 15 + 140, "sealer: still searching template 0xab after 140.0s "
                        "(28 nonce window(s) searched, GPU healthy, submit not yet attempted)"),
    ])
    rows = synthetic(stall)
    rep = analyse(rows, log_lines=heart)
    check("153 s stop, heartbeat explains it", rep, True)
    assert len(rep["unexplained"]) == 0

    # 4. a log line outside the window must not be borrowed as a cause
    outside = [(t, ln) for t, ln in heart
               if t < dt.datetime.fromtimestamp(T0) + dt.timedelta(seconds=200)]
    check("cause outside the gap does not count", analyse(rows, log_lines=outside), False)

    # 4b. row 408 (2026-12-11): the block was authored by box 1, so the stall that made
    #     the gap is in THAT machine's node.log, never in this host's journal. Its line
    #     has to parse with the '[node] ' prefix and count as a cause when supplied.
    foreign_line = ("[node] 2026-11-20 11:12:40 seal submit for pre_hash=0x897cc2e0"
                    " (nonce=12603157) blocked 144607 ms before returning ok=true")
    cases += 1
    parsed = parse_log_lines(foreign_line)
    if len(parsed) != 1:
        failures += 1
        print(f"  FAIL box-1 blocked-submit line parses to one timestamped entry, got {len(parsed)}")
    else:
        print("  ok   box-1 blocked-submit line parses with its '[node] ' prefix")
    rep = analyse(rows, log_lines=_log([
        (40 * 15 + 20, "seal submit for pre_hash=0x897cc2e0 (nonce=12603157) "
                       "blocked 144607 ms before returning ok=true")]))
    check("box 1's blocked-submit line explains the gap", rep, True)
    assert len(rep["unexplained"]) == 0

    # 5. a 20x gap fails clause 1 even when the log explains it
    huge = [15.0] * 40 + [300.0] + [15.0] * 58
    rows_h = synthetic(huge)
    rep = analyse(rows_h, log_lines=_log(
        [(40 * 15 + 60, "sealer: slow solve — template 0xab took 60.0s to find a nonce")]))
    check("300 s gap fails clause 1 regardless of cause", rep, False)
    assert len(rep["over_ratio"]) == 1

    # 6. no log supplied at all: suspects are treated as unexplained, never as passes
    check("no log supplied cannot pass with suspects", analyse(synthetic(stall)), False)

    # 7. the ordinary bursty distribution (many 40 s gaps at a 15 s mean) stays a pass
    bursty = [15.0] * 60 + [40.0] * 39
    rep = analyse(synthetic(bursty), log_lines=_log(
        [(i * 15 + 5, "sealer: still searching template 0xab after 5.0s") for i in range(100)]))
    check("40 s gaps (2.4x mean) are not suspects", rep, True)

    # 8. the storage-key hash. This is what makes any state read possible: a broken
    #    twox128 returns null from state_getStorage and the null reads as "absent".
    want = bytes.fromhex("26aa394eea5630e07c48ae0c9558cef7")
    got = twox128(b"System")
    ok = got == want and _xxh64(b"") == 0xef46db3751d8e999
    if not ok:
        failures += 1
    print(f"  {'ok  ' if ok else 'FAIL'} twox128/xxh64 known vectors: "
          f"twox128(System)={got.hex()}")

    # 9. clause 1 is sample-size aware: the same 10.5x spike is noise in a 99-gap
    #    window and a real signal in a 9-gap window.
    spike = [15.0] * 50 + [160.0] + [15.0] * 48   # 160 / 16.46 = 9.7x
    rep = analyse(synthetic(spike))
    n99 = rep["max_ratio"]
    check("9.7x spike in 99 gaps is not clause 1 under auto", rep, False)  # still fails clause 2, no log
    assert rep["over_ratio"] == [], "auto must not flag 9.7x in a 99-gap window"
    assert 9.0 < n99 < 14.0, f"auto threshold for 99 gaps should be ~11.5, got {n99:.2f}"
    n9 = auto_max_ratio(9)
    assert n9 < n99, "fewer gaps means fewer chances, so the multiple can be smaller"
    rep_explicit = analyse(synthetic(spike), max_ratio=10.0)
    assert rep_explicit["over_ratio"] == [], "9.7x is below an explicit 10x too"
    rep_low = analyse(synthetic(spike), max_ratio=8.0)
    assert len(rep_low["over_ratio"]) == 1, "8x must flag the same spike"
    print(f"  ok   auto threshold: 99 gaps -> {n99:.2f}x, 9 gaps -> {n9:.2f}x")

    # 10. the fleet stalls TOGETHER: no single gap is extreme, but the 5x+ band is fat.
    #     This is the case the old fixed-10x rule could never see.
    herd = [15.0] * 90 + [200.0] * 9       # 9 x >5x mean, no clause-1 violation
    rep = analyse(synthetic(herd), log_lines=_log(
        [(i, "sealer: still searching template 0xab after 5.0s") for i in range(0, 2000, 60)]))
    assert rep["over_ratio"] == [], "the herd window must not trip clause 1"
    assert rep["tail_fail"], "the herd window must trip clause 3 (fat tail)"
    check("a fleet that stalls together fails clause 3", rep, False)

    # 11. ... and a healthy memoryless window does NOT trip clause 3
    import random
    random.seed(7)
    expo = [round(random.expovariate(1 / 15.0), 2) for _ in range(99)]
    expo = [max(1.0, g) for g in expo]
    rep = analyse(synthetic(expo), log_lines=_log(
        [(i, "sealer: still searching template 0xab after 5.0s") for i in range(0, 2000, 60)]))
    check("an exponential window is not a fat tail", rep, rep["pass"])
    assert not rep["tail_fail"], "an exponential sample must not fail clause 3"

    # 12. row 338: the gap IS our own update. The child writes nothing while it is
    #     down, so only the systemd lifecycle lines explain it -- and they must.
    base = dt.datetime.fromtimestamp(T0)

    def _jline(off, text):
        return (base + dt.timedelta(seconds=off)).strftime("%Y-%m-%d %H:%M:%S") + " " + text

    raw = "\n".join([
        _jline(610, "Stopping gpn-fleet.service..."),
        _jline(611, "Stopped gpn-fleet.service."),
        _jline(612, ":robot: version 0.3.90"),
        _jline(613, "Started gpn-fleet.service - GPN fleet."),
        _jline(660, "[WARN] No peers - block sealing is PAUSED. This node is not"),
        _jline(700, "[WARN] No peers - block sealing is PAUSED. This node is not"),
    ])
    rep = analyse(rows, log_lines=parse_log_lines(raw),
                  restart_events=parse_restart_events(raw))
    check("153 s stop caused by our own restart", rep, True)
    assert len(rep["unexplained"]) == 0
    cause = rep["suspect"][0]["causes"][0]
    for want in ("stopped", "started", "0.3.90", "sealing PAUSED"):
        assert want in cause, f"{want!r} missing from {cause!r}"
    print(f"  ok   restart attribution text: {cause[:150]}")

    # 13. a lifecycle event OUTSIDE the gap must not be borrowed as its cause
    far_raw = "\n".join([_jline(-3600, "Stopping gpn-fleet.service..."),
                         _jline(-3599, "Started gpn-fleet.service")])
    check("restart outside the gap does not count",
          analyse(rows, restart_events=parse_restart_events(far_raw)), False)

    # 14. a plain 'Stopping' with no 'Started' yet is still a host restart
    half_raw = _jline(610, "Stopping gpn-fleet.service...")
    check("stop without start still explains the gap",
          analyse(rows, restart_events=parse_restart_events(half_raw)), True)

    # 15. no restart supplied at all: the same gap stays unexplained (no silent pass)
    check("no restart evidence keeps the gap unexplained", analyse(rows), False)

    # 16. row 339: clause 2's threshold is statistical, not absolute. The 03:00 PT
    #     2026-12-02 run FAILed with mean 15.51 s and five ordinary gaps in the 3-5x band
    #     (50.6, 55.2, 66.0, 76.8, 56.8 s) -- n*e^-3 = ~5 such gaps per window is exactly
    #     what a memoryless chain produces, so demanding a cause for each is a false alarm.
    ordinary = [15.0] * 94 + [50.6, 55.2, 66.0, 76.8, 56.8]
    rep = analyse(synthetic(ordinary), log_lines=_log([(0, "fleet: heartbeat ok")]))
    check("five ordinary 3-5x gaps do not fail clause 2", rep, True)
    assert len(rep["suspect"]) >= 4, rep["suspect"]
    assert rep["unexplained"] == [], rep["unexplained"]
    assert 7.0 < rep["explain_ratio"] < 8.2, rep["explain_ratio"]

    # 17. ... but a single significant silent gap still fails, with a log supplied
    rep = analyse(synthetic(stall), log_lines=_log([(0, "fleet: heartbeat ok")]))
    check("a 9.3x silent stop still fails with an unrelated log", rep, False)
    assert len(rep["unexplained"]) == 1

    # 18. the explain threshold scales with the window: fewer gaps, fewer chances
    assert derive_explain_ratio(99) > derive_explain_ratio(20) > derive_explain_ratio(4)
    print(f"  ok   explain ratio: 99 gaps -> {derive_explain_ratio(99):.2f}x, "
          f"20 -> {derive_explain_ratio(20):.2f}x, 4 -> {derive_explain_ratio(4):.2f}x")

    # 19. row 410 (2026-12-12): a BENIGN periodic self-heal line must not explain a
    #     gap. Measured: the 22:00:42 PT gate quoted "[fleet] self-heal: divergence
    #     verdict: match (…)" as the explanation of a 309.97 s gap, but that line is
    #     printed every 300 s on a healthy node, so it silenced clause 2 for a stall
    #     it had nothing to do with (the real cause was the GPU starved on box 1).
    benign = _log([(40 * 15 + 60,
                    "openclawassist run-fleet.sh[2203708]: [fleet] self-heal: "
                    "divergence verdict: match (local 0x926142f1 vs checkpoint 0x926142f1)")])
    rep = analyse(synthetic(stall), log_lines=benign)
    check("a benign self-heal match does not explain a stall", rep, False)
    assert len(rep["unexplained"]) == 1

    # 20. ... but a self-heal that actually acted (mismatch / reorg / restart) does.
    acted = _log([(40 * 15 + 60,
                   "[fleet] self-heal: divergence verdict: mismatch at #454007 "
                   "- reorging and restarting the node")])
    rep = analyse(synthetic(stall), log_lines=acted)
    check("a self-heal that actually restarted explains the stall", rep, True)
    assert len(rep["unexplained"]) == 0

    print(f"self-test: {'FAILED' if failures else 'PASSED'} "
          f"({cases - failures}/{cases} cases)")
    return 1 if failures else 0


def _parse_ratio(v):
    if v is None or v == "auto" or v == "":
        return None
    return float(v)


def main():
    global RPC
    ap = argparse.ArgumentParser()
    ap.add_argument("--blocks", type=int, default=100, help="window size (default 100)")
    ap.add_argument("--rpc", default=RPC)
    ap.add_argument("--max-ratio", default="auto",
                    help="clause 1: gap / window-mean ceiling, or 'auto' (default) to derive it "
                         "from the gap count so a healthy chain trips it ~1 window in 1000")
    ap.add_argument("--attribute-ratio", type=float, default=3.0,
                    help="clause 2: gaps above this multiple of the mean are reported; those "
                         "above the derived significance ratio (EXPLAIN_ALPHA) need a logged "
                         "cause")
    ap.add_argument("--log", default=None,
                    help="captured node log to attribute gaps from; combine with "
                         "--journal-unit to attribute from two machines at once")
    ap.add_argument("--journal-unit", default=None,
                    help="systemd --user unit to read for attribution (e.g. gpn-fleet)")
    ap.add_argument("--json", default=None, help="write the raw sample here")
    ap.add_argument("--self-test", action="store_true", help="run the clause logic self-test")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    RPC = args.rpc
    try:
        head = rpc("chain_getHeader")
        head_num = int(head["number"], 16)
        first = max(1, head_num - args.blocks + 1)
        rows = []
        for num in range(first, head_num + 1):
            bh = rpc("chain_getBlockHash", [num])
            if not bh:
                continue
            ms = block_timestamp_ms(bh)
            if ms is None:
                continue
            rows.append({"number": num, "hash": bh, "ts": ms / 1000.0})
    except Exception as e:
        print(f"ERROR: could not collect blocks from {RPC}: {e}", file=sys.stderr)
        return 2

    if len(rows) < 10:
        print(f"ERROR: only {len(rows)} blocks collected, need at least 10", file=sys.stderr)
        return 2

    # Attribution may come from MORE THAN ONE source (2026-12-11, row 408): the blocks
    # collected from this node were authored by a different machine (box 1 mines the
    # canonical chain), so the stall that created a 145 s gap is written in *that*
    # node's log and nowhere in this host's journal. Reading only the local journal
    # made a fully-explained stall score "unexplained" and held the gate red. `--log`
    # and `--journal-unit` now combine instead of the second replacing the first.
    sources = []
    if args.journal_unit:
        try:
            sources.append(read_journal(args.journal_unit, 2 * 3600))
        except Exception as e:
            print(f"ERROR: could not read {args.journal_unit}: {e}", file=sys.stderr)
            return 2
    if args.log:
        try:
            with open(args.log, "r", errors="replace") as f:
                sources.append(f.read())
        except OSError as e:
            print(f"ERROR: could not read {args.log}: {e}", file=sys.stderr)
            return 2
    log_lines = None
    restart_events = None
    if sources:
        raw = "\n".join(sources)
        log_lines = parse_log_lines(raw)
        restart_events = parse_restart_events(raw)

    rep = analyse(rows, _parse_ratio(args.max_ratio), args.attribute_ratio, log_lines,
                  restart_events)
    print(render(rep))

    if args.json:
        payload = {k: v for k, v in rep.items() if k not in ("rows", "gaps")}
        payload["blocks"] = rows
        payload["gaps"] = [{k: v for k, v in g.items() if k != "causes"} for g in rep["gaps"]]
        with open(args.json, "w") as f:
            # datetimes (e.g. a restart event's parsed time) are not JSON-native; the
            # file is a diagnostic sample, so ISO-8601 via default=str is the right shape.
            json.dump(payload, f, indent=1, default=str)
        print(f"\nsample written  : {args.json}")

    return 0 if rep["pass"] else 1


if __name__ == "__main__":
    sys.exit(main())
