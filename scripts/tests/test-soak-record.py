#!/usr/bin/env python3
"""Tests for scripts/soak-record.py (row 273).

The recorder's two fallible pieces that are not "ask the node a question" are:
  * decoding `Timestamp::Now` — a big-endian decode silently yields a year-2256 value
  * splicing a day's section — run several times a day, it must replace, not stack

Both are exercised here with no node and no journal. Run:
  python3 scripts/tests/test-soak-record.py
"""
import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(os.path.dirname(HERE), "soak-record.py")

spec = importlib.util.spec_from_file_location("soak_record", SRC)
sr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sr)

fails = []
checks = 0


def eq(got, want, label):
    global checks
    checks += 1
    if got != want:
        fails.append(f"FAIL {label}: got {got!r}, want {want!r}")


# ---- Timestamp::Now decoding -------------------------------------------------
# real value read from the live node at block 364394 (2026-11-25T23:37:36.381Z)
eq(sr.ts_from_storage_hex("0x7d631215a2010000"), 1795649856381,
   "LE decode of a real Timestamp::Now value")
eq(sr.ts_from_storage_hex("7d631215a2010000"), 1795649856381,
   "decodes with or without the 0x prefix")
eq(sr.ts_from_storage_hex("0x0000000000000000"), 0, "zero decodes to zero")
eq(sr.ts_from_storage_hex(None), None, "absent storage key is None, not 0")
# the wrong (big-endian) reading of the same bytes, kept as the regression it is
eq(int("7d631215a2010000", 16) == 1795649856381, False,
   "big-endian would NOT have given the right answer")

# ---- storage key ------------------------------------------------------------
# twox128(x) = xxh64(x, 0) ++ xxh64(x, 1). Checked against published xxhash64 vectors
# so a broken hash would be caught before it silently reads the wrong storage item.
eq(len(sr.TS_KEY), 64, "storage key is 32 bytes of hex")
eq(sr._xxh64(b""), 0xEF46DB3751D8E999, "xxh64('') reference vector")
eq(sr._xxh64(b"a"), 0xD24EC4F1A98C6E5B, "xxh64('a') reference vector")
eq(sr._xxh64(b"abc"), 0x44BC2CF5AD770999, "xxh64('abc') reference vector")
eq(sr.TS_KEY, sr.twox128(b"Timestamp").hex() + sr.twox128(b"Now").hex(),
   "key is twox128('Timestamp') ++ twox128('Now')")

# ---- day splicing -----------------------------------------------------------
header = "# Soak 2026-11-25\n\nprotocol text\n"
day1 = "### Day 1 — 2026-11-25 10:00 UTC\n\n- height: **100**"
day1b = "### Day 1 — 2026-11-25 22:00 UTC\n\n- height: **200**"

doc = sr.splice_day("", header, day1)
eq(doc.count("### Day 1"), 1, "first write has exactly one day section")
eq("protocol text" in doc, True, "header is kept on first write")
eq("- height: **100**" in doc, True, "first reading is present")

doc2 = sr.splice_day(doc, header, day1b)
eq(doc2.count("### Day 1"), 1, "second write replaces the day, does not stack it")
eq("- height: **200**" in doc2, True, "second write wins")
eq("- height: **100**" in doc2, False, "the superseded reading is gone")
eq("protocol text" in doc2, True, "header survives a replacement")
eq(doc2.endswith("\n"), True, "file ends with a newline")

# ---- effective interval (the stall catcher) ---------------------------------
# Day 1 on 2026-11-25 printed "0.08 s" for 83 blocks in 0.29 h — that is
# 83/1044, i.e. blocks per second, printed as seconds per block. A stall would
# make the real figure LARGE, so the inverted number could never catch one.
eq(round(sr.effective_interval_secs(364404, 1795654020.0, 364487, 1795654020.0 + 1044), 2),
   12.58, "83 blocks in 1044 s is 12.58 s/block, not 0.08")
eq(sr.effective_interval_secs(None, None, 364487, 1795654020.0), None,
   "no previous record is None, not a fabricated number")
eq(sr.effective_interval_secs(364487, 1795654020.0, 364487, 1795654020.0 + 600), None,
   "no forward progress is None (a stall is reported by peers/imports, not 0 s)")
eq(sr.effective_interval_secs(364487, 1795654020.0, 364500, 1795654020.0 + 30), None,
   "a window under min_dt is not measured")
eq(sr.effective_interval_secs(100, 1000.0, 200, 7000.0), 60.0,
   "a 300 s block gap reads as a drift-scale number, not 0.0167")

# a day-2 section must not eat the day-1 section
day2 = "### Day 2 — 2026-11-26 10:00 UTC\n\n- height: **300**"
doc3 = sr.splice_day(doc2, header, day2)
eq(doc3.count("### Day 1"), 1, "adding day 2 keeps day 1")
eq(doc3.count("### Day 2"), 1, "day 2 is written once")
eq("- height: **200**" in doc3, True, "day 1's last reading survives day 2")
eq(doc3.index("### Day 1") < doc3.index("### Day 2"), True, "days stay in order")
eq("protocol text" in doc3, True, "header survives across days")

doc4 = sr.splice_day(doc3, header, "### Day 2 — 2026-11-26 22:00 UTC\n\n- height: **400**")
eq(doc4.count("### Day 2"), 1, "day 2 appears once after a rewrite")
eq("- height: **400**" in doc4, True, "the rewrite is what day 2 shows")
eq("- height: **300**" in doc4, False, "day 2's superseded reading is gone")
eq(doc4.count("### Day 1"), 1, "day 1 is untouched by a day-2 rewrite")
eq("- height: **200**" in doc4, True, "day 1 content still intact")

# three days, out of order on input, land 1-2-3
doc5 = sr.splice_day(doc4, header, "### Day 3 — 2026-11-27 07:00 UTC\n\n- height: **500**")
eq([doc5.index(f"### Day {n}") for n in (1, 2, 3)] ==
   sorted(doc5.index(f"### Day {n}") for n in (1, 2, 3)), True, "three days in ascending order")
eq(doc5.count("### Day"), 3, "exactly three day sections")

# ---- anything that is not a day is not the last day's tail -------------------
# Measured 2026-11-26: a 13:19Z same-day refresh deleted two hand-written `### Note`
# sections because the splitter only knew `### Day ` as a boundary. A refresh must
# replace the day's numbers and touch nothing else.
with_note = sr.splice_day(doc5, header, "### Day 3 — 2026-11-27 08:00 UTC\n\n- height: **501**")
with_note += "\n### Note (2026-11-27) — a hand-written note\n\nkeep me\n"
rewritten = sr.splice_day(with_note, header, "### Day 3 — 2026-11-27 09:00 UTC\n\n- height: **502**")
eq("keep me" in rewritten, True, "a note under a day survives that day's rewrite")
eq(rewritten.count("### Note"), 1, "the note is not duplicated")
eq("- height: **502**" in rewritten, True, "the day is still refreshed")
eq(rewritten.index("### Day 3") < rewritten.index("### Note"), True, "notes stay below the days")

# a level-2 section written above the first day (the baseline) stays above them
baseline = "## Written baseline, day 1\n\n- p50 13.4 s\n"
layered = sr.splice_day(baseline + "\n" + doc5, header, "### Day 3 — 2026-11-27 10:00 UTC\n\n- height: **503**")
eq(layered.index("## Written baseline") < layered.index("### Day 1"), True,
   "a `##` section above the days is not sorted below them")
eq("p50 13.4 s" in layered, True, "the baseline body survives")
eq(layered.count("### Day"), 3, "still three days")

# ---- restart audit: planned stops vs a node that died on its own -------------
# Real shapes, taken from the journal on 2026-11-26 (3 days, 13 events, 12 preceded by
# systemd's Stopping line). A restart column that cannot tell these apart reads every
# stop as a choice and hides a crash.
planned = [
    "2026-11-25 02:57:19 \U0001f4a4 Idle (3 peers), best: #361471",
    "Stopping gpn-fleet.service - GPN fleet supervisor (node on the directive's target network)...",
    "2026-11-25 02:57:19 Essential task `txpool-background` failed. Shutting down service.",
]
eq(sr.restart_audit(planned), (1, 1, 0), "a systemd stop is planned, not a crash")

eq(sr.restart_audit(["2026-11-25 03:18:48 peer 12D3KooWP1 best=#361540 vs ours #361540",
                     "2026-11-25 03:18:48 Essential task `txpool-background` failed. Shutting down service."]),
   (1, 0, 1), "a termination with no Stopping line is unexplained — counted, not assumed away")

eq(sr.restart_audit([]), (0, 0, 0), "no journal is zero of everything, not a false clean")
eq(sr.restart_audit(["Stopping gpn-fleet.service ..."]), (0, 0, 0),
   "a stop with no termination line is not a termination")
# the window is measured on both sides: 12 of 13 planned events put the stop line 1-2 lines
# BEFORE the node's line, the 13th (an updater apply) put it 1 line AFTER
TERM = "Essential task `txpool-background` failed. Shutting down service."
STOP = "Stopping gpn-fleet.service - GPN fleet supervisor (node on the directive's target network)..."
eq(sr.restart_audit([TERM, STOP]), (1, 1, 0),
   "a stop line AFTER the termination is planned too — the updater signals the node "
   "directly, so the node's line is written before systemd records the stop "
   "(measured 2026-11-25 21:05:49)")
eq(sr.restart_audit([STOP, "a", TERM]), (1, 1, 0),
   "a stop 2 lines before is planned (the common suite-stop shape)")
eq(sr.restart_audit(["Stopping gpn-fleet.service ...", "a", "b",
                     "Essential task `txpool-background` failed. Shutting down service."]),
   (1, 0, 1), "a stop 4 lines earlier is outside the measured window")
eq(sr.restart_audit([TERM, "a", "b", "c", STOP]), (1, 0, 1),
   "a stop 4 lines later is outside the window too — the window must not grow into "
   "'any stop in the day means the day was planned'")

# ---- select_prev: a same-day re-run must not destroy the day's effective interval ----
_prev_state = {"last": {"height": 367023, "ts": 1795689648.0},
               "day_first": {"2026-11-26": {"height": 366977, "ts": 1795688520.0}}}
eq(sr.select_prev(_prev_state, "2026-11-26"), {"height": 366977, "ts": 1795688520.0},
   "a re-run on the same day measures from the day's FIRST reading, not the run 2 min ago")
eq(sr.select_prev({"last": {"height": 364401, "ts": 1.0}}, "2026-11-27"),
   {"height": 364401, "ts": 1.0},
   "the first run of a new day measures from the previous record (yesterday's last)")
eq(sr.select_prev({}, "2026-11-25"), {}, "no state at all is an empty prev, not a crash")
eq(sr.effective_interval_secs(366977, 1795688520.0, 367023, 1795689900.0), 1380 / 46,
   "46 blocks in 23 min is 30 s/block — the stall number, not its reciprocal")

# ---- the 2026-11-26 defect: a 65-second window was printed as the day's cadence ----
# Real state: a loop pass made day 2's first reading at 13:19:24Z (367623), the timer's
# 13:20:29Z record measured from it, and day 2 read "2 blocks in 0.02 h = 32.53 s/block,
# slower than the 13.4 s baseline". Truth day-over-day was 3,138 blocks in 13.38 h.
_day2_state = {"last": {"height": 367625, "ts": 1795699229.0},
               "day_first": {"2026-11-26": {"height": 367623, "ts": 1795699164.0}},
               "day_last": {"2026-11-25": {"height": 364487, "ts": 1795651020.0},
                            "2026-11-26": {"height": 367625, "ts": 1795699229.0}}}
eq(sr.select_prev(_day2_state, "2026-11-26"),
   {"height": 364487, "ts": 1795651020.0},
   "day 2 measures from day 1's last reading, not from a loop pass 65 s earlier")
eq(round(sr.effective_interval_secs(364487, 1795651020.0, 367625, 1795699229.0), 2),
   15.36, "the day-over-day number is 15.36 s/block (3,138 blocks in 13.39 h)")
eq(sr.effective_interval_secs(367623, 1795699164.0, 367625, 1795699229.0), None,
   "a 65 s window is not a cadence figure — it is n/a, not 32.53 s")
eq(sr.effective_interval_secs(367623, 1795699164.0, 367625, 1795699164.0 + 62), None,
   "2 blocks in 62 s was the exact number printed; it must now be rejected")
# a legacy state file with no day_last still prefers an earlier day's `last`
eq(sr.select_prev({"last": {"height": 364401, "ts": 1795651020.0},
                   "day_first": {"2026-11-26": {"height": 367623, "ts": 1795699164.0}}},
                  "2026-11-26"),
   {"height": 364401, "ts": 1795651020.0},
   "legacy state (no day_last) still measures from yesterday, not today's first pass")
eq(sr._entry_day({"height": 1, "ts": 1795651020.0}), "2026-11-25",
   "_entry_day reads the UTC date off the entry's ts")
eq(sr._entry_day({}), None, "_entry_day on an entry with no ts is None, not a crash")

# ---- per-node telemetry (row 274) -------------------------------------------
# The audit must be able to TREND, not just print prose: one small JSON per node
# per day, and a report that flags a metric moving >25% week over week.
import json
import shutil
import tempfile

required = ["node", "date", "recorded_at", "height", "peers", "block_interval_p50",
            "block_interval_p95", "restarts_24h", "jobs", "update", "disk_free_gb"]

tmpdir = tempfile.mkdtemp(prefix="soak-telemetry-")
try:
    payload = sr.telemetry_payload(
        height=364401, peers=3, intervals=[10.0, 11.0, 12.0], restarts_24h=4,
        jobs=(256, 229, 7), update="no update activity in the last 24 h",
        disk_free_gb=41.5, node="openclawassist",
        now=__import__("datetime").datetime(2026, 11, 25, 23, 39, tzinfo=__import__("datetime").timezone.utc))
    for k in required:
        eq(k in payload, True, f"telemetry payload carries `{k}`")
    eq(payload["date"], "2026-11-25", "payload date is the UTC date")
    eq(payload["height"], 364401, "payload height is the measured height")
    eq(payload["jobs"]["succeeded"], 229, "payload keeps job counts")
    eq(round(payload["block_interval_p50"], 2), 11.0, "payload keeps the interval p50")

    p1 = sr.write_telemetry(payload, tmpdir)
    eq(os.path.basename(p1), "2026-11-25.json", "telemetry file is named for the UTC date")
    eq(len(os.listdir(tmpdir)), 1, "one file per node per day")
    with open(p1) as f:
        eq(json.load(f)["height"], 364401, "file on disk parses back to the payload")
    payload2 = dict(payload, height=364500)
    sr.write_telemetry(payload2, tmpdir)
    eq(len(os.listdir(tmpdir)), 1, "a second reading the same day replaces, not stacks")
    with open(p1) as f:
        eq(json.load(f)["height"], 364500, "the later reading wins")

    # 7 consecutive days, one metric up 30% and one up 10%
    base = __import__("datetime").datetime(2026, 11, 25, tzinfo=__import__("datetime").timezone.utc)
    for i in range(7):
        d = (base + __import__("datetime").timedelta(days=i)).strftime("%Y-%m-%d")
        sr.write_telemetry(sr.telemetry_payload(
            height=364401 + i * 100, peers=3, intervals=[10.0, 12.0] if i < 6 else [11.0, 13.2],
            restarts_24h=4,
            jobs=(256, 229, 7), update="none", disk_free_gb=41.5 if i < 6 else 45.65,
            node="openclawassist", now=base + __import__("datetime").timedelta(days=i)), tmpdir)
        # p50 11.0 -> 12.1 (+10%); disk free 41.5 -> 45.65 (+10%)
    text, flags = sr.trend_report(tmpdir)
    eq(len(flags), 0, "a 10% move is not a drift flag")
    eq("trend" in text.lower(), True, "the report prints a trend line")
    eq("2026-11-25" in text and "2026-12-01" in text, True, "the trend names both ends of the week")

    # now make p50 30% worse week over week -> must flag
    shutil.rmtree(tmpdir)
    os.makedirs(tmpdir)
    for i in range(7):
        d = (base + __import__("datetime").timedelta(days=i))
        sr.write_telemetry(sr.telemetry_payload(
            height=364401, peers=3, intervals=[10.0, 10.0] if i == 0 else [13.0, 13.0],
            restarts_24h=4,
            jobs=(256, 229, 7), update="none", disk_free_gb=41.5, node="openclawassist", now=d), tmpdir)
    text, flags = sr.trend_report(tmpdir)
    eq(any("block_interval_p50" in f for f in flags), True,
       "a >25% week-over-week move is flagged, naming the metric")
    eq(any("30" in f or "30.0" in f for f in flags), True, "the flag states the size of the move")

    # fewer than 7 consecutive days -> not a trend yet, and no false flags
    shutil.rmtree(tmpdir)
    os.makedirs(tmpdir)
    for i in range(6):
        d = (base + __import__("datetime").timedelta(days=i))
        sr.write_telemetry(sr.telemetry_payload(
            height=364401, peers=3, intervals=[10.0, 12.0], restarts_24h=4, jobs=(256, 229, 7),
            update="none", disk_free_gb=41.5, node="openclawassist", now=d), tmpdir)
    text, flags = sr.trend_report(tmpdir)
    eq(flags, [], "six days produce no week-over-week flags")
    eq("insufficient" in text.lower() or "6" in text, True, "the report says it is short of a week")

    # a gap in the middle means they are not 7 consecutive days
    shutil.rmtree(tmpdir)
    os.makedirs(tmpdir)
    for i in [0, 1, 2, 4, 5, 6, 7]:
        d = (base + __import__("datetime").timedelta(days=i))
        sr.write_telemetry(sr.telemetry_payload(
            height=364401, peers=3, intervals=[10.0, 10.0] if i == 0 else [13.0, 13.0], restarts_24h=4,
            jobs=(256, 229, 7), update="none", disk_free_gb=41.5, node="openclawassist", now=d), tmpdir)
    text, flags = sr.trend_report(tmpdir)
    eq(flags, [], "a missing day breaks the week — no flags from non-consecutive files")
finally:
    shutil.rmtree(tmpdir, ignore_errors=True)

# ---- update line: the journal is the update outcome, last-exit.json is not (row 281) ----
# Two soak days quoted a fake `corrupt-key` record (written by a TEST) as "the update
# outcome". The recorder must say what the update unit did, and label any exit report
# as a node exit report so the two can never be read as one thing again.
tmpdir = tempfile.mkdtemp(prefix="soak-update-")
try:
    exit_log = os.path.join(tmpdir, "last-exit.json")
    with open(exit_log, "w", encoding="utf-8") as f:
        f.write('{"ts":"2026-11-25T15:33:35Z","ts_unix":1795630415,"code":3,'
                '"kind":"corrupt-key","detail":"older fake record"}\n')
        f.write('{"ts":"2026-11-26T08:03:49Z","ts_unix":1795689829,"code":3,'
                '"kind":"corrupt-key","detail":"keystore /tmp/tmp.pSZHHdyHwe/data/keystore.json"}\n')
    real_exit, real_journal = sr.EXIT_LOG, sr.update_journal_lines
    try:
        sr.EXIT_LOG = exit_log
        sr.update_journal_lines = lambda *a, **k: [
            "Starting gpn-update.service - GPN signed-release updater (one check + apply)...",
            "  confirm: process=up rpc=yes 24s version=0.3.80",
            "  confirmed 0.3.80 is running",
            "Finished gpn-update.service - GPN signed-release updater (one check + apply)."]
        got = sr.update_outcome()
        joined = "; ".join(got)
        eq("gpn-update.service" in joined, True, "the update outcome quotes the update unit")
        eq("confirmed 0.3.80 is running" in joined, True, "the update outcome carries the real result line")
        eq("1 fire(s)" in joined, True, "the outcome counts the fires, so 'fired' != 'did something'")
        eq("Starting gpn-update.service" in joined, False,
           "systemd's Starting line is not quoted as the outcome")
        eq("NOT an update result" in joined, True,
           "the node exit report is labelled as one, not as the update outcome")
        eq(joined.index("gpn-update.service") < joined.index("corrupt-key"), True,
           "the update unit is stated before any node exit report")
        eq("older fake record" in joined, False, "only the newest exit record is quoted")

        # a day of fires that changed nothing must not read as an outcome it did not have
        sr.update_journal_lines = lambda *a, **k: [
            "Starting gpn-update.service - GPN signed-release updater (one check + apply)...",
            "Finished gpn-update.service - GPN signed-release updater (one check + apply).",
            "gpn-update.service: Consumed 1.2s CPU time.",
            "Starting gpn-update.service - GPN signed-release updater (one check + apply)...",
            "Finished gpn-update.service - GPN signed-release updater (one check + apply)."]
        quiet = "; ".join(sr.update_outcome())
        eq("2 fire(s)" in quiet, True, "quiet fires are counted")
        eq("up to date" in quiet, True, "quiet fires are described as up to date, not as a change")
    finally:
        sr.EXIT_LOG, sr.update_journal_lines = real_exit, real_journal

    # no journal available (not a systemd host) => say nothing rather than invent
    try:
        sr.EXIT_LOG = os.path.join(tmpdir, "absent.json")
        sr.update_journal_lines = lambda *a, **k: None
        eq(sr.update_outcome(), ["no update activity in the last 24 h"],
           "no journal and no log is 'no activity', not a claim")
    finally:
        sr.EXIT_LOG, sr.update_journal_lines = real_exit, real_journal

    # newest record wins even when the file is out of order
    got = sr.newest_exit_record(exit_log)
    eq(got[1]["detail"].startswith("keystore /tmp/tmp.pSZHHdyHwe"), True,
       "newest_exit_record picks the newest ts_unix, not the last line")
    eq(sr.newest_exit_record(os.path.join(tmpdir, "nope.json")), None,
       "a missing exit log is None, not an exception")
finally:
    shutil.rmtree(tmpdir, ignore_errors=True)

# ---- verdict wording --------------------------------------------------------
eq(sr.day_index(__import__("datetime").datetime(2026, 11, 25, tzinfo=__import__("datetime").timezone.utc),
                __import__("datetime").datetime(2026, 11, 25, 23, tzinfo=__import__("datetime").timezone.utc)),
   1, "the first day of the soak is day 1")
eq(sr.day_index(__import__("datetime").datetime(2026, 11, 25, tzinfo=__import__("datetime").timezone.utc),
                __import__("datetime").datetime(2026, 12, 1, tzinfo=__import__("datetime").timezone.utc)),
   7, "seven days after the start is day 7")

# ---- day-7 verdict (row 273: one verdict per STABILITY-GATE test) ------------
# Day 7 must not be hand-written from seven prose sections; these fixtures are why.
def _stamp_for(n, *, start="2026-11-25 09:00", hours_per_day=24):
    """A real UTC stamp for day n, so span arithmetic is exercised, not skipped."""
    base = __import__("datetime").datetime.strptime(start, "%Y-%m-%d %H:%M")
    return (base + __import__("datetime").timedelta(hours=hours_per_day * (n - 1)))


def _day(n, *, unexplained=0, zero_peers=0, peer_min=3, peers=3,
         gate6=None, update="`gpn-update.service` (24 h, 1 fire(s)): confirmed 0.3.80 is running",
         bans=0, hours_per_day=24, start="2026-11-25 09:00", stamp=None):
    g6 = gate6 if gate6 is not None else {"unfunded": 0, "Incompatible pruning modes": 0,
                                         "update declined": 0}
    if stamp is None:
        stamp = _stamp_for(n, start=start, hours_per_day=hours_per_day).strftime("%Y-%m-%d %H:%M UTC")
    return (f"### Day {n} — {stamp}\n\n"
            f"- height: **{1000 + n}**\n"
            "- effective block interval since previous record (83 blocks in 0.29 h): **12.60 s**\n"
            "- authored interval over the last 200 blocks: p50 **10.61 s**, p95 **41.04 s**\n"
            f"- peers now: **{peers}**, isSyncing=False; journal 24 h: 900 idle lines, "
            f"min **{peer_min}** / max 3, lines at 0 peers: **{zero_peers}**\n"
            "- imports in 24 h: **3790** blocks, longest gap between imports **144 s** (ending 08:17 UTC)\n"
            f"- node terminations in 24 h: **{unexplained}** (0 adjacent to a systemd `Stopping`, "
            f"**{unexplained} unexplained**) — prose\n"
            "- gpn-fleet.service: NRestarts=0, state=running, active since x, "
            "**2 systemd starts / 2 stops in 24 h**\n"
            "- jobs: attempted=256, succeeded=228, failed=12 (AP :8092/jobs)\n"
            f"- update: {update}\n"
            f"- `Reason:`/ban lines in 24 h: **{bans}**\n"
            "- gate 6 (silent failures) in 24 h: "
            + ", ".join(f"`{k}` **{v}**" for k, v in g6.items()) + "\n"
            "- box 1: peers=2 syncing=False height=1001\n")


d = sr.parse_day(_day(3))
eq(d["day"], 3, "parse_day reads the day number")
eq(d["height"], 1003, "parse_day reads the height")
eq(d["eff"], 12.6, "parse_day reads the effective interval as a float")
eq(d["p50"], 10.61, "parse_day reads p50")
eq(d["zero_peers"], 0, "parse_day reads the 0-peer line count")
eq(d["unexplained"], 0, "parse_day reads the unexplained terminations")
eq(d["jobs_ok"], 228, "parse_day reads succeeded jobs from the same line")
eq(d["gate6"]["unfunded"], 0, "parse_day reads the gate-6 counts as numbers")
eq(d["starts"], ("2", "2"), "parse_day keeps starts and stops")
eq(sr.parse_day("### Day 4 — x\n\n- height: **9**\n").get("p50"), None,
   "a field the section does not carry is None, not 0")

seven = sr.parse_days("# Soak\n\n" + "\n\n".join(_day(n) for n in range(1, 8)))
eq(len(seven), 7, "parse_days finds all seven days")
eq([x["day"] for x in seven], list(range(1, 8)), "days come back ascending")

v = {r[0]: r[2] for r in sr.soak_verdict(seven)}
eq(v[3], "PASS", "seven clean consecutive days pass test 3")
eq(v[6], "PASS", "seven clean days pass test 6")
eq(v[1], "NOT-COVERED", "the soak does not claim the clean-install test")
eq(v[4], "NOT-COVERED", "the soak does not claim remote-job attribution")
eq(v[5], "NOT-COVERED", "the soak does not claim self-heal")

eq({r[0]: r[2] for r in sr.soak_verdict(seven[:6])}[3], "INCOMPLETE",
   "six of seven days is INCOMPLETE, not a pass")
eq({r[0]: r[2] for r in sr.soak_verdict(seven)[:8]}[6], "PASS", "gate 6 covered by seven days")

# a defect in the numbers must fail the gate, and the evidence must name the day
bad3 = sr.soak_verdict(sr.parse_days("\n\n".join([_day(n) for n in range(1, 7)] + [_day(7, unexplained=1)])))
row = [r for r in bad3 if r[0] == 3][0]
eq(row[2], "FAIL", "one unexplained termination fails test 3")
eq("1 unexplained" in row[3], True, "the failure evidence quotes the count")

zero = sr.soak_verdict(sr.parse_days("\n\n".join(_day(n) for n in range(1, 8)).replace(
    "min **3** / max 3, lines at 0 peers: **0**", "min **0** / max 3, lines at 0 peers: **4**", 1)))
eq([r for r in zero if r[0] == 3][0][2], "FAIL", "a 0-peer day fails test 3 even over seven days")

g6 = sr.soak_verdict(sr.parse_days("\n\n".join(
    [_day(n) for n in range(1, 8)][:6]
    + [_day(7, gate6={"unfunded": 2, "Incompatible pruning modes": 0, "update declined": 0})])))
row = [r for r in g6 if r[0] == 6][0]
eq(row[2], "FAIL", "a non-zero gate-6 string fails test 6")
eq("day 7" in row[3] and "unfunded" in row[3], True,
   "the gate-6 failure names the day and the string")

# test 2 counts distinct confirmed versions, because the gate asks for two updates
one = sr.soak_verdict(seven)
eq([r for r in one if r[0] == 2][0][2], "INCOMPLETE",
   "one confirmed version is not two unattended updates")
two = sr.soak_verdict(sr.parse_days("\n\n".join(
    [_day(n) for n in range(1, 5)]
    + [_day(5, update="`gpn-update.service`: confirmed 0.3.81 is running")]
    + [_day(n) for n in range(6, 8)])))
eq([r for r in two if r[0] == 2][0][2], "PASS", "two distinct confirmed versions pass test 2")

jump = sr.soak_verdict(sr.parse_days("\n\n".join(_day(n) for n in range(1, 8)).replace(
    "### Day 4 ", "### Day 9 ", 1)))
eq([r for r in jump if r[0] == 3][0][2], "FAIL", "seven sections that skip a day number fail test 3")

# ---- a closed gate must not be re-opened by later extension days (2026-12-12) -----
# Live record: days 1-8 consecutive (green on day 8, row 273 COMPLETE), days 9-17 lost
# to the 2026-12-01 reset (docs/soak-2026-11-25.md), then day 18 appended. The old rule
# `nums == 1..N` printed "GATE RED — test 3 (day numbers [1..8, 18] are not seven
# consecutive days)" every day over a soak that had observed its seven.
_ext = sr.parse_days("\n\n".join([_day(n) for n in range(1, 9)] + [_day(18)]))
_ext_v = {r[0]: r for r in sr.soak_verdict(_ext)}
eq(_ext_v[3][2], "PASS",
   "a completed 8-day run still passes after a gap + one extension day")
eq("days 1-8" in _ext_v[3][3], True, "the evidence names the run that passed")
eq("not part of the closed gate" in _ext_v[3][3], True,
   "the extension day is named, not silently dropped")
eq(_ext_v[6][2], "PASS", "gate 6 passes on the same closed run")
_sec_ext, _overall_ext = sr.verdict_section(_ext)
eq(_overall_ext.startswith("GATE RED"), False,
   "extension days do not paint a closed soak red")
eq("(day 18 of 7 — extension beyond the gate)" in _sec_ext, True,
   "the header names the real day number, not the section count")
# a gap that leaves no qualifying run is still a FAIL, not a pass
_short_run = sr.parse_days("\n\n".join([_day(n) for n in range(1, 4)]
                                        + [_day(n) for n in range(10, 14)]))
eq({r[0]: r[2] for r in sr.soak_verdict(_short_run)}[3], "FAIL",
   "seven sections in two short runs still fail test 3")
eq("longest run 4" in {r[0]: r[3] for r in sr.soak_verdict(_short_run)}[3], True,
   "the failure names the longest run it found")

# overall wording must never print a green tick the numbers cannot support
sec, overall = sr.verdict_section(seven)
eq(overall.startswith("GATE NOT MET YET"), True,
   "one confirmed version keeps the overall verdict unmet, even with 3 and 6 passing")
seven2 = sr.parse_days("\n\n".join(
    [_day(n) for n in range(1, 5)]
    + [_day(5, update="`gpn-update.service`: confirmed 0.3.81 is running")]
    + [_day(n) for n in range(6, 8)]))
sec2, overall2 = sr.verdict_section(seven2)
eq(overall2.startswith("SOAK GREEN, GATE STILL OPEN"), True,
   "all soaked tests passing is not 'gate green' while 1/4/5 are uncovered")
eq("tests 1, 4, 5" in overall2, True, "the open tests are named in the overall verdict")
eq("| 3 | Seven days peered | **PASS**" in sec2, True, "the table carries the pass row")
sec_bad, overall_bad = sr.verdict_section(sr.parse_days("\n\n".join(
    [_day(n) for n in range(1, 7)] + [_day(7, unexplained=2)])))
eq(overall_bad.startswith("GATE RED"), True, "a FAIL makes the overall verdict red")

# ---- span, not section count (2026-12-01): seven sections are not seven days -------
# The real doc recorded day 1 at 2026-11-25 23:57 UTC (18 min after the soak started) and
# would have had a 7th section at 2026-12-01 17:07 UTC. Seven sections, 5 d 17 h of wall
# time: counting sections called that "7 consecutive days PASS". The gate asks for seven
# days of observation, so the span decides.
_real = sr.parse_days("\n\n".join([
    _day(1, stamp="2026-11-25 23:57 UTC"),
    _day(2, stamp="2026-11-26 17:07 UTC"),
    _day(3, stamp="2026-11-27 17:07 UTC"),
    _day(4, stamp="2026-11-28 17:07 UTC"),
    _day(5, stamp="2026-11-29 17:07 UTC"),
    _day(6, stamp="2026-11-30 17:07 UTC"),
    _day(7, stamp="2026-12-01 17:07 UTC"),
]))
_real_v = {r[0]: r for r in sr.soak_verdict(_real)}
eq(_real_v[3][2], "INCOMPLETE",
   "seven sections spanning 6 d 17 h do not pass the seven-day test")
eq("span only 6 d 17.2 h" in _real_v[3][3], True,
   "the shortfall is named in hours, not implied")
eq("6.8 h short of the 7 days asked for" in _real_v[3][3], True,
   "the owed hours are stated, not left to the reader to subtract")
eq(_real_v[6][2], "INCOMPLETE",
   "gate 6 is not passed on wall time the soak does not have")

_compressed = sr.parse_days("\n\n".join(_day(n, hours_per_day=20) for n in range(1, 8)))
_cv = {r[0]: r for r in sr.soak_verdict(_compressed)}
eq(_cv[3][2], "INCOMPLETE", "seven sections 20 h apart = 6 days, not 7")

_eight = sr.parse_days("\n\n".join(_day(n) for n in range(1, 9)))
_ev = {r[0]: r[2] for r in sr.soak_verdict(_eight)}
eq(_ev[3], "PASS", "eight daily sections span a full seven days and pass")

_nostamp = sr.parse_days("\n\n".join(
    sr.re.sub(r"^### Day (\d+) — .*$", r"### Day \1 — (no stamp)", _day(n), flags=sr.re.M)
    for n in range(1, 8)))
eq({r[0]: r[2] for r in sr.soak_verdict(_nostamp)}[3], "INCOMPLETE",
   "unreadable stamps are an unknown span, never a pass")

# 'day 6 of 7 recorded' states the counts but not the distance. The gate is a wall-time
# question, so the evidence column must name the span measured and the hours still owed
# (measured live 2026-12-01: the column read only "day 6 of 7 recorded").
_six = sr.parse_days("\n\n".join(_day(n) for n in range(1, 7)))
_six_v = {r[0]: r for r in sr.soak_verdict(_six)}
eq("h short of 7 days" in _six_v[3][3], True,
   "the day-6-of-7 evidence names the shortfall in hours")
eq("span so far" in _six_v[3][3], True,
   "the day-6-of-7 evidence names the span measured so far")
eq("h short of 7 days" in _six_v[6][3], True,
   "gate 6 names the same shortfall rather than an unqualified 'clean so far'")
_full_v = {r[0]: r for r in sr.soak_verdict(sr.parse_days(
    "\n\n".join(_day(n) for n in range(1, 8))))}
eq("h short" in _full_v[3][3], False,
   "seven full days never print a shortfall")

# the verdict block is one block: writing it twice must not stack, and days survive
base = "# Soak 2026-11-25\n\nprotocol\n\n" + "\n\n".join(_day(n) for n in range(1, 3))
one_write = sr.replace_verdict(base, "## Verdict — a\n\nold")
two_writes = sr.replace_verdict(one_write, "## Verdict — b\n\nnew")
eq(two_writes.count("## Verdict"), 1, "a re-written verdict replaces the earlier one")
eq("## Verdict — b" in two_writes, True, "the newest verdict is the one kept")
eq(two_writes.count("### Day "), 2, "the day sections survive a verdict write")

# ---- job buckets: a dropped category is a job that vanished (2026-11-30) ----------
# The recorded day read `attempted=256, succeeded=223, failed=16` while the API held
# 17 `Cancelled` rows. Print every bucket, and say so when one is not classified.
eq(sr.jobs_line(256, 223, 16, 17, 0),
   "- jobs: attempted=256, succeeded=223, failed=16, cancelled=17 (AP :8092/jobs)",
   "cancelled jobs are printed, not dropped from the gate's evidence")
eq("cancelled=0" in sr.jobs_line(4, 3, 1, 0, 0), True,
   "a zero cancelled count is still printed")
eq("other=" in sr.jobs_line(5, 3, 1, 0, 1), True,
   "an unclassified state is named rather than silently omitted")
eq(sr.jobs_line(None, None, None, None, None),
   "- jobs: n/a (AP :8092/jobs unreachable)", "an unreachable API says n/a, never zeros")
eq("jobs_cancel" in sr._DAY_FIELDS, True, "parse_day can read the cancelled count")


class _FakeResp:
    def __init__(self, body):
        import io
        self._b = io.BytesIO(body)

    def read(self, *a):
        return self._b.read(*a)


def _fake_api(rows):
    import json as _json
    return lambda req, timeout=0: _FakeResp(_json.dumps({"jobs": rows}).encode())


_real_urlopen = sr.urllib.request.urlopen
sr.urllib.request.urlopen = _fake_api([
    {"state": "Completed"}, {"state": "completed"}, {"state": "Failed"},
    {"state": "Cancelled"}, {"state": "Pending"},
])
eq(sr.jobs_numbers(), (5, 2, 1, 1, 1),
   "jobs_numbers buckets every row: completed/failed/cancelled/other reconcile to attempted")
sr.urllib.request.urlopen = _real_urlopen

if fails:
    print("\n".join(fails))
    print(f"{checks - len(fails)} passed, {len(fails)} failed")
    sys.exit(1)
print(f"{checks} checks passed, 0 failed")
