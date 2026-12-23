#!/usr/bin/env python3
"""Tests for scripts/incident-alarm.py (row 276).

Three conditions, each with a duration, so the state machine — not the threshold —
is what these tests pin:

  * peers   < 2     for 10 min
  * no block        for 2 min
  * job success < 90 % over 1 h

Every case is a clock and a sample; no node, no AP, no network. Run:
  python3 scripts/tests/test-incident-alarm.py
"""
import importlib.util
import json
import os
import sys
import tempfile
from datetime import datetime, timedelta, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(os.path.dirname(HERE), "incident-alarm.py")

spec = importlib.util.spec_from_file_location("incident_alarm", SRC)
ia = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ia)

fails = []
checks = 0


def eq(got, want, label):
    global checks
    checks += 1
    if got != want:
        fails.append(f"FAIL {label}: got {got!r}, want {want!r}")


def ok(cond, label):
    eq(bool(cond), True, label)


T0 = datetime(2026, 11, 26, 0, 0, 0, tzinfo=timezone.utc)


def sample(peers=3, height=364500, jobs=None, mins=0, mb=None, step=4):
    """A sample at minute `mins`.

    The height advances at `step` blocks per minute — 4 ≈ the chain's 15 s target.
    A `step=1` fixture (1 block/min = 60/hour) would trip the chain-rate alarm, which
    is the right behaviour for a real chain and the wrong behaviour for a fixture.
    Pass `step=0` to freeze the height when testing the stall alarm.
    """
    return {"peers": peers, "height": None if height is None else height + mins * step,
            "jobs": jobs or [], "miner_backend": mb}


def run(samples):
    """Feed (offset_minutes, sample) pairs through the gate, returning all alarms."""
    state, out = {}, []
    for mins, s in samples:
        alarms, state, recovered = ia.evaluate(T0 + timedelta(minutes=mins), s, state)
        out.append((alarms, recovered, state))
    return out


# ---- 1. a healthy node raises nothing ---------------------------------------
res = run([(0, sample()), (1, sample(mins=1)), (2, sample(mins=2))])
eq([a for alarms, _, _ in res for a in alarms], [], "healthy node: no alarm")
eq([r for _, rec, _ in res for r in rec], [], "healthy node: nothing to recover")

# ---- 2. peers < 2 must hold for 10 MINUTES, not 10 seconds ------------------
res = run([(0, sample(peers=1)), (9, sample(peers=1, mins=9))])
eq([a for alarms, _, _ in res for a in alarms], [],
   "9 min at 1 peer: no alarm yet (the duration is the threshold)")
alarms = run([(0, sample(peers=1)), (10, sample(peers=1, mins=10))])[-1][0]
eq([a["key"] for a in alarms], ["peers"],
   "10 min at 1 peer: the peer alarm and nothing else")
eq(alarms[0]["key"], "peers", "peer alarm names its condition")
ok("1" in alarms[0]["text"] and "10 min" in alarms[0]["text"],
   f"peer alarm quotes the measurement it triggered on: {alarms[0]['text']!r}")

# ---- 3. recovery is recorded, and the timer restarts ------------------------
res = run([(0, sample(peers=1)), (10, sample(peers=1, mins=10)), (11, sample(peers=3, mins=11)),
           (12, sample(peers=1, mins=12)), (15, sample(peers=1, mins=15))])
eq([r["key"] for r in res[2][1]], ["peers"], "peers back: a recovery line is emitted")
eq(res[4][0], [], "peer timer restarted after recovery: 3 min at 1 peer is not yet 10")

# ---- 4. no block for 5 min (threshold raised 2026-12-05) --------------------
# A 2-minute gap is a coin toss on a ~15 s chain (40 gaps >45 s in three hours, one 95 s),
# so the stall alarm is now 300 s and this fixture uses 6 minutes.
res = run([(0, sample(step=0)), (6, sample(step=0))])
eq([a["key"] for a in res[1][0]], ["blocks"], "height frozen 6 min: the block alarm")
res2 = run([(0, sample(step=0)), (2, sample(step=0))])
eq(res2[1][0], [], "height frozen 2 min: no alarm any more (that was the false positive)")
eq(res[1][0][0]["key"], "blocks", "block alarm names its condition")
ok("364500" in res[1][0][0]["text"], f"block alarm quotes the frozen height: {res[1][0][0]['text']!r}")
res = run([(0, sample()), (1, sample())])
eq(res[1][0], [], "height frozen 1 min: below threshold, no alarm")
res = run([(0, sample()), (5, sample(mins=5))])
eq(res[1][0], [], "height advancing: no alarm even after 5 min")

# ---- 5. a dead RPC is a stall, not silence ----------------------------------
st = {}
alarms, st, _ = ia.evaluate(T0, {"peers": None, "height": None, "jobs": [],
                                 "rpc_error": "system_health: refused"}, st)
eq(alarms, [], "RPC dead at T0: nothing is old enough yet, and nothing is invented")
alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=6), {"peers": None, "height": None,
                                                        "jobs": [], "rpc_error": "refused"}, st)
eq([a["key"] for a in alarms], ["blocks"],
   "RPC dead 6 min: the block alarm fires (5 min is its threshold since 2026-12-05)")
ok("did not answer" in alarms[0]["text"],
   f"dead-RPC block alarm says the RPC did not answer: {alarms[0]['text']!r}")
alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=10), {"peers": None, "height": None,
                                                         "jobs": []}, st)
eq([a["key"] for a in alarms], ["peers"], "RPC dead 10 min: the peer alarm joins in")
ok("did not answer system_health" in alarms[0]["text"],
   "dead-RPC peer alarm says the node did not answer, not that it had 0 peers")

# ---- 6. job success rate over an hour --------------------------------------
def jobs(n_done, n_bad, start_id=7000):
    out = [{"id": start_id + i, "state": "Completed"} for i in range(n_done)]
    out += [{"id": start_id + n_done + i, "state": "Failed"} for i in range(n_bad)]
    return out


def job_case(n_done, n_bad, start=7000):
    """Baseline first (the AP's history has no timestamps), then a fresh batch."""
    _, st, _ = ia.evaluate(T0, sample(jobs=[{"id": 1, "state": "Completed",
                                             "old": True}]), {})
    return ia.evaluate(T0 + timedelta(minutes=1), sample(mins=1, jobs=jobs(n_done, n_bad, start)),
                       st)[0]


eq(job_case(9, 1), [], "90 % exactly: not below 90 %, no alarm")
a = job_case(8, 2)
eq(len(a), 1, "80 % success: one alarm")
eq(a[0]["key"], "jobs", "job alarm names its condition")
ok("80%" in a[0]["text"].replace(" ", ""), f"job alarm quotes the rate: {a[0]['text']!r}")
eq(job_case(1, 1), [], "2 jobs is too small a sample to call a rate")
eq(job_case(5, 4), [], "9 jobs is still below the 10-job sample floor — no rate is called")

# the AP serves its whole history with no completion timestamps; those jobs are
# undateable, so the first sighting must not be read as "the last hour"
res = run([(0, sample(jobs=jobs(3, 7)))])
eq(res[0][0], [], "first sighting of the job store: no rate, its ages are unknown")
ok(res[0][2].get("baseline_ids") is not None, "the first sighting becomes the baseline")

# ---- 7. jobs leave the hourly window ---------------------------------------
_, st, _ = ia.evaluate(T0, sample(jobs=[{"id": 1, "state": "Completed"}]), {})
alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=1),
                            sample(mins=1, jobs=jobs(5, 5, 8000)), st)
eq(len([x for x in alarms if x["key"] == "jobs"]), 1, "5 of 10 failing: the job alarm fires")
alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=123), sample(mins=123, jobs=[]), st)
eq(alarms, [], "jobs older than the 1 h window stop counting (no stale rate)")
eq(st["job_events"], {}, "expired job events are pruned from state, not accumulated forever")

# ---- 8. one alarm per cooldown, not one per minute --------------------------
res = run([(0, sample(peers=1)), (10, sample(peers=1, mins=10)),
           (11, sample(peers=1, mins=11)), (12, sample(peers=1, mins=12))])
eq(len([a for alarms, _, _ in res for a in alarms if a["key"] == "peers"]), 1,
   "a condition that persists fires once per cooldown, not every tick")
res = run([(0, sample(peers=1)), (10, sample(peers=1, mins=10)),
           (41, sample(peers=1, mins=41))])
eq(len([a for alarms, _, _ in res for a in alarms if a["key"] == "peers"]), 2,
   "still down after the cooldown: it says so again instead of going quiet")

# ---- 9. the triage file gets one line per alarm, with the measurement ------
tmp = tempfile.mkdtemp()
triage = os.path.join(tmp, "NEEDS-TRIAGE.md")
open(triage, "w").write("# NEEDS-TRIAGE\n\n")
alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=10), sample(peers=1, mins=10),
                            ia.evaluate(T0, sample(peers=1), {})[1])
wrote = ia.append_triage(triage, alarms, T0 + timedelta(minutes=10))
body = open(triage).read()
eq(len(wrote), 1, "append_triage reports what it wrote")
ok("- [ ] ALARM-" in body, "triage line carries the ALARM marker")
ok("1" in body and "peers" in body, "triage line carries the measurement, not a bare 'down'")
ok(body.startswith("# NEEDS-TRIAGE"), "existing triage content is preserved, not overwritten")
eq(ia.append_triage(triage, alarms, T0 + timedelta(minutes=10)), [],
   "re-appending an already-recorded alarm key is a no-op")
eq(open(triage).read().count("ALARM-"), 1, "no duplicate alarm line in the triage file")

# ---- 10. thresholds are data, not scattered constants ----------------------
_, st, _ = ia.evaluate(T0, sample(peers=1), {})
alarms, _, _ = ia.evaluate(T0 + timedelta(minutes=3), sample(peers=1, mins=3), st,
                           thresholds={"peers": {"min": 2, "for_s": 120}})
eq([a["key"] for a in alarms], ["peers"],
   "a tightened peer threshold is honoured (testability of the real gate)")


# ---- 11. a terminal job is stamped ONCE (row 314) -------------------------
# Three alarms on identical 6/4-of-10 numbers with no job submitted between them
# were caused by re-stamping old events, which slid them back into the window.
jobs_a = [{"id": 1, "state": "Completed"}, {"id": 2, "state": "Failed"}]
# First sighting only establishes the baseline (pre-existing history is undated).
_, st, _ = ia.evaluate(T0, sample(jobs=[]), {})
_, st, _ = ia.evaluate(T0 + timedelta(minutes=1), sample(jobs=jobs_a, mins=1), st)
seen_a = dict(st["job_events"])
eq(sorted(seen_a), ["1", "2"], "both terminal jobs are dated on first sighting")
# The same two jobs are still on the AP an hour later. They must NOT move.
_, st2, rec = ia.evaluate(T0 + timedelta(minutes=70), sample(jobs=jobs_a, mins=70), st)
eq(st2["job_events"], seen_a, "re-observing a known job does not re-stamp it")
eq([v["at"] for v in st2["job_events"].values()],
   [v["at"] for v in seen_a.values()], "the recorded times are unchanged")
alarms, _, _ = ia.evaluate(T0 + timedelta(minutes=70), sample(jobs=jobs_a, mins=70), st2)
eq([a["key"] for a in alarms], [], "an old failure cannot re-raise after it ages out")
eq(st2["last"]["jobs_window"], 0,
   "no terminal job in the window is an empty sample, not a 60% success rate")

# A job that arrives later still counts — the window is not frozen.
alarms, st3, _ = ia.evaluate(T0 + timedelta(minutes=71),
                             sample(jobs=jobs_a + [{"id": 3, "state": "Failed"}], mins=71), st2)
eq(sorted(st3["job_events"]), ["1", "2", "3"], "a newly observed job is still dated")

# ---- row 337: a GPU box that came up on the CPU backend ---------------------
def mb(cause="driver_module_mismatch", backend="cpu", gpu=True,
       k="580.178.04", u="580.196.07"):
    return {"backend": backend, "cause": cause, "gpu_present": gpu,
            "kernel_driver": k, "userspace_driver": u, "at": 1764000000}


# 9 min is not yet news; 10 min is.
res = run([(0, sample(mb=mb())), (9, sample(mb=mb(), mins=9))])
eq([a for alarms, _, _ in res for a in alarms], [],
   "GPU fallback for 9 min: no alarm yet (the duration is the threshold)")
alarms = run([(0, sample(mb=mb())), (10, sample(mb=mb(), mins=10))])[-1][0]
eq([a["key"] for a in alarms], ["gpu"], "GPU fallback for 10 min: the gpu alarm fires")
ok("580.178.04" in alarms[0]["text"] and "580.196.07" in alarms[0]["text"],
   f"the alarm names the driver version pair: {alarms[0]['text']!r}")
ok("CPU speed" in alarms[0]["text"], "the alarm says what the box is actually doing")

# A box with no card is expected behaviour, not a fault.
res = run([(0, sample(mb=mb("no_gpu", gpu=False, k=None, u=None))),
           (30, sample(mb=mb("no_gpu", gpu=False, k=None, u=None), mins=30))])
eq([a for alarms, _, _ in res for a in alarms], [],
   "no GPU present: CPU mining is expected, never an alarm")

# No record at all (an older node) is no measurement, not a fault.
res = run([(0, sample(mb=None)), (30, sample(mb=None, mins=30))])
eq([a for alarms, _, _ in res for a in alarms], [],
   "a node without a backend record raises nothing")

# A working GPU backend is silent.
res = run([(0, sample(mb=mb("ok", "opencl"))), (30, sample(mb=mb("ok", "opencl"), mins=30))])
eq([a for alarms, _, _ in res for a in alarms], [], "opencl backend: no alarm")

# A GPU that started failing mid-run is its own cause.
alarms = run([(0, sample(mb=mb("gpu_error", "opencl"))),
              (10, sample(mb=mb("gpu_error", "opencl"), mins=10))])[-1][0]
eq([a["key"] for a in alarms], ["gpu"], "a GPU failing mid-run raises the gpu alarm")

# Recovery: back on the GPU is recorded, and the clock restarts.
res = run([(0, sample(mb=mb())), (10, sample(mb=mb(), mins=10)),
           (11, sample(mb=mb("ok", "opencl"), mins=11)),
           (12, sample(mb=mb(), mins=12))])
eq([r["key"] for r in res[2][1]], ["gpu"], "back on opencl: a recovery line is emitted")
eq([a for a in res[3][0]], [], "a later fallback must hold 10 min again before it pages")

# ---- 12. slow chain: understaffed is not an incident (owner, 2026-12-05) ----
# Box 1 off for days => one miner => ~60 blocks/hour. That must NOT page; a chain that is slow
# with peers present MUST page.
st = {}
res = []
for mins, peers, h in [(0, 1, 1000), (30, 1, 1030), (60, 1, 1060)]:
    alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=mins),
                                {"peers": peers, "height": h, "jobs": []}, st)
    res.append(alarms)
eq([a for a in res[-1] if a.get("condition") == "slow_chain"], [],
   "60 blocks/hour with 1 peer: not an alarm (missing miners explain it)")

st = {}
res = []
for mins, h in [(0, 1000), (30, 1010), (60, 1020)]:
    alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=mins),
                                {"peers": 3, "height": h, "jobs": []}, st)
    res.append(alarms)
ok(any(a.get("condition") == "slow_chain" for a in res[-1]),
   f"20 blocks/hour with 3 peers: alarms (the chain really is slow): {res[-1]}")

# 2026-12-08: the same failing batch must page once, not every cooldown.
def _twice(jobs1, jobs2, gap_min=31):
    _, st, _ = ia.evaluate(T0, {"peers": 3, "height": 400000, "jobs": [],
                                "miner_backend": "gpu"}, {})
    a1, st, _ = ia.evaluate(T0 + timedelta(minutes=1), sample(mins=1, jobs=jobs1), st)
    a2, st, _ = ia.evaluate(T0 + timedelta(minutes=1 + gap_min),
                            sample(mins=1 + gap_min, jobs=jobs2), st)
    # Only the jobs condition is under test: a fixed height also trips the stall alarm.
    return ([a for a in a1 if a.get("key") == "jobs"],
            [a for a in a2 if a.get("key") == "jobs"])


a1, a2 = _twice(jobs(5, 5, start_id=8000), jobs(5, 5, start_id=8000))
eq(len(a1), 1, "first evaluation pages on 10/50%")
eq(len(a2), 0, "same 10 job ids a cooldown later must NOT page again")

a1, a2 = _twice(jobs(5, 5, start_id=8100),
                jobs(5, 5, start_id=8100) + [{"id": 8199, "state": "Failed"}])
eq(len(a1), 1, "first evaluation pages")
eq(len(a2), 1, "a NEW failing id pages again")

# 2026-12-07 20:10: a pruned event must not come back as new evidence.
_, st, _ = ia.evaluate(T0, {"peers": 3, "height": 400000, "jobs": [],
                            "miner_backend": "gpu"}, {})
early = jobs(8, 2, start_id=9000)
a1, st, _ = ia.evaluate(T0 + timedelta(minutes=1), sample(mins=1, jobs=early), st)
eq(len([a for a in a1 if a.get("key") == "jobs"]), 1, "the first bad job pages")
# 3 hours later the event rows are pruned, but the AP still serves the same ids.
a2, st, _ = ia.evaluate(T0 + timedelta(hours=3), sample(mins=180, jobs=early), st)
eq(len([a for a in a2 if a.get("key") == "jobs"]), 0, "a job pruned from the window must not be re-stamped and paged again")

# ---- 13. a height reset restarts the rate window (row 447) ----------------
# Measured 2026-12-22: an intentional archive DB re-create dropped the height
# 514,7xx -> 4,030 and the alarm reported "chain is slow: -270162 blocks/hour".
st = {}
res = []
for mins, h in [(0, 514700), (10, 514710), (20, 514720), (21, 4030),
                (31, 4030 + 40), (41, 4030 + 80), (42, 4030 + 84)]:
    alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=mins),
                                {"peers": 3, "height": h, "jobs": []}, st)
    res.append(alarms)
slow = [a for a in res[-1] if a.get("condition") == "slow_chain"]
eq(slow, [], "height reset: no slow_chain alarm from pre-reset samples")
eq(int(st["rate_samples"][0][1]) >= 4030, True,
   f"rate window starts at/after the reset height: {st['rate_samples'][0]!r}")

# ...and if the chain is genuinely slow AFTER re-accumulating, the alarm says
# the window was restarted by a reset.
st = {}
res = []
for mins, h in [(0, 514700), (10, 514710), (20, 514720), (21, 4030),
                (31, 4033), (41, 4036), (42, 4037)]:
    alarms, st, _ = ia.evaluate(T0 + timedelta(minutes=mins),
                                {"peers": 3, "height": h, "jobs": []}, st)
    res.append(alarms)
slow = [a for a in res[-1] if a.get("condition") == "slow_chain"]
ok(len(slow) == 1, f"20 blocks/hour after the reset still alarms: {res[-1]}")
if slow:
    ok("height reset" in slow[0]["text"] and "514720->4030" in slow[0]["text"],
       f"the alarm text notes the reset: {slow[0]['text']!r}")
    ok("-" not in slow[0]["text"].split("blocks/hour")[0],
       f"the rate is not negative: {slow[0]['text']!r}")

for f in fails:
    print(f)

print(f"{checks} checks run, {len(fails)} failed")
sys.exit(1 if fails else 0)
