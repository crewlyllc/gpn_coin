#!/usr/bin/env python3
"""Three incident alarms for row 276 — because everything else is just a log line.

Owner direction 2026-11-25: no alerting existed for the three conditions that actually
mean the network is down. This is that alerting, and the three conditions are:

  peers   < 2                  for 10 min   (nobody to talk to)
  no block                     for  2 min   (the chain stopped sealing)
  job success < 90 % over 1 h              (the product stopped working)

Each alarm carries **the measurement that triggered it** ("peers 1 for 10 min at
00:41Z", not "network down"), goes to two places that survive a restart — a
`- [ ] ALARM-…` line appended to `docs/NEEDS-TRIAGE.md` and a Discord DM — and is
proven by injecting the condition, not by reasoning about the code.

Design notes that matter:

  * Durations live in the state file, so a one-minute tick cannot raise an alarm on a
    one-minute blip: the condition has to hold.
  * A dead RPC is not silence. If the node does not answer, peers are unknown and the
    height is frozen — both alarms fire and the peer line says "no answer", because a
    node that stopped answering is the most total form of down.
  * A firing condition re-announces once per cooldown (30 min) instead of every tick,
    and a recovery is recorded, so "it came back" is evidence too.
  * Exit codes: 0 healthy, 1 alarms raised (or raised earlier and still open),
    2 collection failed in a way that is itself an alarm (RPC dead > threshold),
    3 alarm raised but Discord delivery failed (the triage line is still written).

Usage:
  scripts/incident-alarm.py                 # one evaluation (what the timer runs)
  scripts/incident-alarm.py --dry-run       # print the verdict, write nothing
  scripts/incident-alarm.py --no-discord    # triage line only
  scripts/incident-alarm.py --now 2026-11-26T01:00:00Z   # override the clock (tests)
  scripts/incident-alarm.py --self-test     # thresholds/format sanity, no node
"""
import argparse
import json
import os
import socket
import subprocess
import sys
import urllib.error
import urllib.request
from datetime import datetime, timedelta, timezone

RPC = "http://127.0.0.1:9944"
AP = "http://127.0.0.1:8092"
STATE = os.path.expanduser("~/.gpn/alarm-state.json")
TRIAGE = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                      "docs", "NEEDS-TRIAGE.md")
COOLDOWN_S = 1800
TERMINAL = ("Completed", "Failed", "Cancelled")

DEFAULT_THRESHOLDS = {
    "peers": {"min": 2, "for_s": 600},
        # Stall threshold is 5 min, not 2 (owner-facing tuning, 2026-12-05). Measured: the chain
    # averages ~15 s/block but with 3 miners the tail is fat — 40 gaps over 45 s in three hours,
    # one 95 s, and a 2.3 min gap tripped a 120 s alarm on a chain that was sealing normally.
    # 5 min is ~20× the mean: a real stall, not a coin toss landing badly. The rate alarm below
    # is what catches "slow", which a gap threshold never can.
    "blocks": {"stall_s": 300, "min_per_hour": 48, "min_peers_for_rate": 2},
    # min_sample: a rate over three jobs is not a rate. 10 keeps a two-job hour from
    # paging anyone while still catching a real 20 % failure rate within an hour.
    "jobs": {"min_success": 0.90, "window_s": 3600, "min_sample": 10},
    # Row 337: a GPU box that came up on the CPU backend must hold that state
    # for 10 min before it pages — a restart's first seconds are not news.
    "gpu": {"for_s": 600},
}

# Causes that mean "the card is there but this box cannot use it". A box with no
# card at all (`no_gpu`) is expected behaviour and never alarms.
GPU_BAD_CAUSES = (
    "driver_module_mismatch",  # an upgrade landed without a module reload
    "gpu_backend_failed",      # no OpenCL platform could be initialised
    "gpu_dag_failed",          # device initialised but the DAG build failed
    "gpu_error",               # the backend started failing mid-run
)


# ---------- collection ------------------------------------------------------
def rpc(method, params=None, url=None, timeout=5):
    body = json.dumps({"id": 1, "jsonrpc": "2.0", "method": method,
                       "params": params or []}).encode()
    req = urllib.request.Request(url or RPC, data=body,
                                 headers={"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        d = json.loads(r.read().decode())
    if d.get("error"):
        raise RuntimeError(f"{method}: {d['error']}")
    return d.get("result")


def miner_backend_path():
    """Where the chain node writes its own backend record (row 337)."""
    explicit = os.environ.get("GPN_MINER_BACKEND")
    if explicit:
        return explicit
    base = os.environ.get("GPN_BASE_PATH") or os.path.expanduser("~/.gpn")
    for p in (os.path.join(base, "miner-backend.json"),
              os.path.join(base, "node", "miner-backend.json")):
        if os.path.exists(p):
            return p
    return os.path.join(base, "node", "miner-backend.json")


def collect(rpc_url=None, ap_url=None):
    """One sample. Missing pieces are None, never a made-up zero."""
    s = {"peers": None, "peers_sync": None, "height": None, "jobs": []}
    # Row 385: `system_health.peers` is the sync engine's session counter and
    # reads 0 while a peer is connected but between sync sessions. The honest
    # operator figure is `system_peers` (the network service's connection
    # table). Keep the sync count beside it as peers_sync; the peers alarm below
    # uses the live count, falling back to sync only when system_peers fails.
    try:
        h = rpc("system_health", url=rpc_url) or {}
        s["peers_sync"] = h.get("peers")
        s["peers"] = s["peers_sync"]
    except Exception as e:  # noqa: BLE001
        s["rpc_error"] = f"system_health: {e}"
    try:
        live = rpc("system_peers", url=rpc_url)
        if isinstance(live, list):
            s["peers"] = len(live)
    except Exception as e:  # noqa: BLE001
        s.setdefault("rpc_error", f"system_peers: {e}")
    try:
        hdr = rpc("chain_getHeader", url=rpc_url) or {}
        if hdr.get("number"):
            s["height"] = int(hdr["number"], 16)
    except Exception as e:  # noqa: BLE001
        s.setdefault("rpc_error", f"chain_getHeader: {e}")
    try:
        with urllib.request.urlopen((ap_url or AP) + "/jobs", timeout=8) as r:
            d = json.loads(r.read().decode())
        s["jobs"] = d.get("jobs") or []
    except Exception as e:  # noqa: BLE001
        s["ap_error"] = f"/jobs: {e}"
    # Row 337: the node's own account of its mining backend. Absent is None —
    # an older node without the record is not a fault, it is no measurement.
    try:
        with open(miner_backend_path()) as f:
            s["miner_backend"] = json.load(f)
    except Exception:  # noqa: BLE001
        s["miner_backend"] = None
    return s


# ---------- the gate itself (pure, clock injected) ---------------------------
def _num_iso(ts):
    return datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _mins(sec):
    m = sec / 60.0
    return f"{int(m)} min" if abs(m - int(m)) < 1e-9 else f"{m:.1f} min"


def evaluate(now, sample, state, thresholds=None, cooldown_s=COOLDOWN_S):
    """Return (alarms, new_state, recovered). No I/O, no wall clock."""
    th = json.loads(json.dumps(DEFAULT_THRESHOLDS))
    for k, v in (thresholds or {}).items():
        th.setdefault(k, {}).update(v)
    ts = now.timestamp()
    st = json.loads(json.dumps(state or {}))
    fired = st.setdefault("fired", {})
    alarms, recovered = [], []

    muted = {c.strip() for c in os.environ.get("GPN_ALARM_MUTE", "").split(",") if c.strip()}

    def raise_alarm(key, condition, text, measurement):
        if condition in muted:
            # Owner pause (2026-12-07): evaluate and record the measurement, but
            # do not page. Used while a known cause is being fixed, so a real
            # second failure is not buried under a known one.
            print(f"muted: {condition} — {text}")
            return
        prev = fired.get(key)
        if prev and (ts - float(prev.get("at", 0))) < cooldown_s:
            return
        fired[key] = {"at": ts, "text": text}
        alarms.append({"key": key, "condition": condition, "text": text,
                       "measurement": measurement, "at": ts})

    def clear(key, text):
        if fired.pop(key, None) is not None:
            recovered.append({"key": key, "text": text, "at": ts})

    # ---- peers < 2 for 10 min ---------------------------------------------
    p = th["peers"]
    peers = sample.get("peers")
    node_down = peers is None
    if node_down or peers < p["min"]:
        since = float(st.get("peers_since") or ts)
        st["peers_since"] = since
        dur = ts - since
        if dur >= p["for_s"]:
            who = ("the node did not answer system_health"
                   if node_down else f"peers {peers} < {p['min']}")
            raise_alarm(
                "peers", "peers_below_min",
                f"no peers for {_mins(dur)}: {who}"
                + (sample.get("rpc_error") and f" ({sample['rpc_error']})" or ""),
                {"peers": peers, "since": _num_iso(since), "for_s": dur})
    else:
        st.pop("peers_since", None)
        clear("peers", f"peers back to {peers}")

    # ---- no block for 2 min ------------------------------------------------
    b = th["blocks"]
    height = sample.get("height")
    if isinstance(height, int):
        if st.get("height") != height:
            if isinstance(st.get("height"), int) and height < st["height"]:
                st["height_reset"] = {"from": st["height"], "to": height, "at": ts}
            st["height"] = height
            st["height_since"] = ts
    # first sighting of this node (or of a node that never answers): the stall is
    # measured from when we first looked, not from the current call.
    st.setdefault("height_since", ts)
    hsince = float(st["height_since"])
    stall = ts - hsince
    if stall >= b["stall_s"]:
        known = st.get("height")
        raise_alarm(
            "blocks", "no_block",
            f"no block for {_mins(stall)}: height "
            + (f"{known} unchanged since {_num_iso(hsince)}"
               if isinstance(known, int) else "unknown")
            + ("" if isinstance(height, int) else " (RPC did not answer chain_getHeader)"),
            {"height": known, "since": _num_iso(hsince), "stall_s": stall})
    else:
        clear("blocks", f"chain sealing again at height {st.get('height')}")

    # ---- chain rate: blocks per hour (the alarm a gap threshold cannot be) --
    # A 2-minute gap can be a coin toss on a 15 s chain; a chain sealing at 40 s/block is genuinely
    # sick. This measures the mean, not the tail.
    if isinstance(height, int):
        samples = st.setdefault("rate_samples", [])
        # Row 447 (2026-12-22): a deliberate re-create/resync (or a big reorg) moves the
        # height backwards. Samples from before the drop describe a different chain, so
        # the rate window must restart at the reset — otherwise the alarm reads
        # "chain is slow: -270162 blocks/hour" and judges the new chain on old evidence.
        reset = st.get("height_reset")
        if isinstance(reset, dict) and reset.get("at") is not None:
            r_at = float(reset["at"])
            samples = [x for x in samples if float(x[0]) >= r_at]
        samples.append([ts, height])
        st["rate_samples"] = [x for x in samples if float(x[0]) >= ts - 3600]
        span = st["rate_samples"]
        if len(span) >= 2:
            t0, h0 = float(span[0][0]), int(span[0][1])
            t1, h1 = float(span[-1][0]), int(span[-1][1])
            elapsed = t1 - t0
            if elapsed >= 1200:                      # 20 min of evidence before judging
                per_hour = (h1 - h0) * 3600.0 / elapsed
                floor = b.get("min_per_hour", 48)
                # Owner, 2026-12-05: box 1 is off for days, so the fleet is one miner down.
                # A chain sealing slowly *because it has fewer miners* is not an incident — it is
                # the network having less hashrate, and paging about it once an hour trains us to
                # ignore the alarm. Report it (below) but only alarm when the peers are there and
                # the chain is still slow: that is the state that means something is wrong.
                peers_needed = b.get("min_peers_for_rate", 2)
                understaffed = isinstance(peers, int) and peers < peers_needed
                if per_hour < floor and understaffed:
                    clear("blocks_slow",
                          f"chain {per_hour:.0f} blocks/hour with {peers} peer(s) — "
                          f"slowness explained by missing miners, not a fault")
                elif per_hour < floor:
                    reset = st.get("height_reset")
                    note = ""
                    if (isinstance(reset, dict) and reset.get("at") is not None
                            and float(reset["at"]) >= ts - 3600):
                        note = (f" [rate window restarted after height reset "
                                f"{reset.get('from')}->{reset.get('to')} at "
                                f"{_num_iso(float(reset['at']))}]")
                    raise_alarm(
                        "blocks", "slow_chain",
                        f"chain is slow: {per_hour:.0f} blocks/hour over "
                        f"{elapsed/60:.0f} min (floor {floor}/hour, ~15 s target){note}",
                        {"per_hour": round(per_hour, 1), "elapsed_s": elapsed,
                         "floor": floor, "height": h1,
                         "height_reset": reset if note else None})
                else:
                    clear("blocks_slow", f"chain rate back to {per_hour:.0f} blocks/hour")

    # ---- job success < 90 % over an hour ----------------------------------
    j = th["jobs"]
    events = st.setdefault("job_events", {})
    seen = [job for job in (sample.get("jobs") or [])
            if isinstance(job, dict) and job.get("state") in TERMINAL]
    baseline = st.get("baseline_ids")
    if baseline is None:
        # First sighting: the AP serves its whole history and hands us no completion
        # timestamps, so the age of those jobs is UNKNOWN. Counting them would invent
        # a "last hour" rate out of months of records (it read 89 % on our own store).
        # They become the baseline; only jobs we watch arrive or change can be dated.
        st["baseline_ids"] = sorted(str(job.get("id")) for job in seen)
        st["baseline_at"] = ts
        baseline = st["baseline_ids"]
    baseline = set(baseline)
    # 2026-12-07 20:10: pruning below drops events older than two windows, and the
    # AP keeps serving its whole history — so a failure pruned at T+2h came back
    # at T+3h looking NEW and was stamped with a fresh timestamp (measured: 6610
    # stamped 19:52, 6625 at 20:02 and 6627 at 19:15, each hours after they
    # settled, re-raising the same alarm). A job id, once dated, is dated
    # forever: `job_known_ids` remembers membership even after the event row is
    # pruned, so a re-observation is never new evidence.
    known = list(st.get("job_known_ids") or [])
    known_set = set(known)
    for job in seen:
        jid = str(job.get("id"))
        if jid in baseline or jid in known_set:
            continue
        if jid not in events:
            # WRITE-ONCE (2026-11-28): the first terminal observation fixes the
            # job's position in time. A job is never re-stamped, because a
            # re-observation is not new evidence — refreshing it slid failures
            # from an hour ago back into "the last hour" and re-raised the same
            # 6/4-of-10 alarm three times with no job submitted in between.
            events[jid] = {"state": job["state"], "at": ts}
        # A terminal state is final for our purposes: Completed/Failed/Cancelled
        # all settle here, and the only thing a later reading could change is
        # which of the two unhappy words applies — which does not move a rate.
    cutoff = ts - j["window_s"] * 2
    st["job_events"] = {k: v for k, v in events.items()
                        if float(v.get("at", 0)) >= cutoff}
    for k in st["job_events"]:
        if k not in known_set:
            known.append(k)
            known_set.add(k)
    if len(known) > 5000:  # a busy month cannot grow the state file forever
        known = known[-5000:]
    st["job_known_ids"] = known
    if len(st["job_events"]) > 5000:  # a busy hour cannot grow the state file forever
        keep = sorted(st["job_events"].items(), key=lambda kv: kv[1].get("at", 0))[-5000:]
        st["job_events"] = dict(keep)
    win = [(k, v) for k, v in st["job_events"].items()
           if float(v.get("at", 0)) >= ts - j["window_s"]]
    done = sum(1 for _k, v in win if v["state"] == "Completed")
    n = len(win)
    # 2026-12-08: a sliding window over a batch that has stopped arriving
    # re-raises the same alarm every cooldown (30 min) with identical evidence —
    # measured 15:49, 16:19 and 18:25 PT with the same 14 job ids and no new
    # submission in between. The failures were real once; the repeat was not new
    # information, and an alarm that cries wolf hourly gets ignored.
    # So a jobs alarm pages only when the window contains a job id it has not
    # already paged about. The rate is still computed and still clears normally.
    alerted = set(st.get("job_alerted_ids") or [])
    bad_ids = sorted(k for k, v in win if v["state"] != "Completed")
    if n == 0:
        # Idle is not a 60 % success rate. With no terminal job in the window
        # there is no measurement to make, so there is nothing to alarm about.
        clear("jobs", "idle: no terminal job in the last hour (no traffic, not a rate)")
    elif n >= j["min_sample"]:
        rate = done / n
        if rate < j["min_success"]:
            fresh = [i for i in bad_ids if i not in alerted]
            already = "jobs" in fired
            if fresh or not already:
                raise_alarm(
                    "jobs", "job_success_low",
                    f"job success {rate * 100:.0f}% over the last hour "
                    f"({done} Completed / {n - done} Failed or Cancelled of {n}, "
                    f"threshold {j['min_success'] * 100:.0f}%)",
                    {"rate": rate, "completed": done, "failed": n - done,
                     "sample": n, "new_failures": fresh})
            else:
                # Same failing ids as last time: keep the alarm standing (so it
                # still clears when the rate recovers) but do not page again.
                fired["jobs"]["at"] = ts
                fired["jobs"]["text"] = (
                    f"job success {rate * 100:.0f}% over the last hour "
                    f"({done}/{n}) — same {len(bad_ids)} failing job(s) as before, "
                    "no new traffic")
            st["job_alerted_ids"] = sorted(alerted.union(bad_ids))[-500:]
        else:
            # Recovered: retire the standing alarm and forget the paged ids.
            st.pop("job_alerted_ids", None)
            clear("jobs", f"job success back to {rate * 100:.0f}% ({done}/{n})")

    # ---- GPU present but the miner is not using it -------------------------
    # Row 337: an unattended driver upgrade left the loaded kernel module behind,
    # the node came back on the CPU miner, and nothing in the fleet said so — it
    # quietly fell from 37 % of blocks to 11 %. The node now records its backend;
    # this is the page.
    g = th["gpu"]
    mb = sample.get("miner_backend")
    gpu_bad = None
    if isinstance(mb, dict):
        if mb.get("gpu_present") and mb.get("cause") in GPU_BAD_CAUSES:
            gpu_bad = mb
    if gpu_bad is not None:
        since = float(st.get("gpu_since") or ts)
        st["gpu_since"] = since
        dur = ts - since
        if dur >= g["for_s"]:
            cause = gpu_bad.get("cause")
            backend = gpu_bad.get("backend") or "unknown"
            k, u = gpu_bad.get("kernel_driver"), gpu_bad.get("userspace_driver")
            pair = (f"; loaded kernel module {k} vs userspace driver {u}"
                    f" (NVRM API mismatch)" if k and u and k != u else "")
            raise_alarm(
                "gpu", "gpu_backend_unusable",
                f"GPU present but the miner is on the {backend} backend for "
                f"{_mins(dur)} (cause {cause}{pair}) — this box is sealing at "
                f"CPU speed",
                {"backend": backend, "cause": cause,
                 "kernel_driver": k, "userspace_driver": u,
                 "since": _num_iso(since), "for_s": dur})
    else:
        st.pop("gpu_since", None)
        if isinstance(mb, dict):
            clear("gpu", f"miner backend {mb.get('backend') or 'unknown'}"
                  + (" (no GPU present)" if not mb.get("gpu_present") else ""))

    st["last"] = {"at": ts, "peers": peers, "height": st.get("height"),
                  "jobs_window": n, "jobs_completed": done,
                  "miner_backend": (mb.get("backend") if isinstance(mb, dict) else None)}
    return alarms, st, recovered


# ---------- delivery --------------------------------------------------------
def append_triage(path, alarms, now, already=None):
    """Append one `- [ ] ALARM-…` line per alarm. Never rewrites the file."""
    if not alarms:
        return []
    already = set(already or ())
    try:
        seen = open(path).read()
    except OSError:
        seen = ""
    lines, written = [], []
    for a in alarms:
        # one firing of one condition = one line; a second pass over the same
        # firing must not append it again (the timer runs every minute).
        marker = f"<!-- alarm:{a['key']}:{int(a['at'])} -->"
        if a["key"] in already or marker in seen:
            continue
        stamp = datetime.fromtimestamp(a["at"], timezone.utc)
        lines.append(
            f"- [ ] ALARM-{stamp.strftime('%Y-%m-%dT%H:%MZ')} — {a['text']} "
            f"— measured on `{socket.gethostname()}` at "
            f"{stamp.strftime('%Y-%m-%d %H:%M:%S')}Z by `scripts/incident-alarm.py` "
            f"(condition `{a['condition']}`, raw `{json.dumps(a['measurement'], sort_keys=True)}`). "
            f"| options: A investigate now | recommend: **A** — this is one of the three "
            f"conditions the owner defined as the network being down; react while the "
            f"measurement is still current. | raised {stamp.strftime('%Y-%m-%d %H:%M')}Z "
            f"(incident alarm, row 276) {marker}\n")
        written.append(a["key"])
    if lines:
        with open(path, "a") as f:
            f.write("\n" + "\n".join(lines))
    return written


def _token():
    t = os.environ.get("DISCORD_BOT_TOKEN")
    if t:
        return t.strip()
    for p in (os.path.expanduser("~/.openclaw/credentials/discord-bot-token.txt"),
              os.path.expanduser("~/.openclaw/credentials/discord-alarm-token.txt")):
        try:
            return open(p).read().strip()
        except OSError:
            continue
    return None


def _recipient():
    r = os.environ.get("GPN_ALARM_DISCORD_USER")
    if r:
        return r.strip()
    try:
        d = json.load(open(os.path.expanduser(
            "~/.openclaw/credentials/discord-default-allowFrom.json")))
        if d.get("allowFrom"):
            return str(d["allowFrom"][0])
    except Exception:  # noqa: BLE001
        pass
    return None


def discord_dm(text, token=None, user_id=None, timeout=10):
    """Open (or reuse) the DM channel and post. Returns (ok, detail)."""
    token = token or _token()
    user_id = user_id or _recipient()
    if not token:
        return False, "no bot token (DISCORD_BOT_TOKEN or credentials file)"
    if not user_id:
        return False, "no recipient id (GPN_ALARM_DISCORD_USER or allowFrom file)"
    hdrs = {"Authorization": f"Bot {token}", "Content-Type": "application/json",
            "User-Agent": "gpn-incident-alarm/1.0"}

    def post(url, payload):
        req = urllib.request.Request(url, data=json.dumps(payload).encode(), headers=hdrs,
                                     method="POST")
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read().decode())

    try:
        ch = post("https://discord.com/api/v10/users/@me/channels",
                  {"recipient_id": user_id})
        cid = ch["id"]
        post(f"https://discord.com/api/v10/channels/{cid}/messages",
             {"content": text[:1900]})
        return True, f"dm channel {cid}"
    except urllib.error.HTTPError as e:
        body = ""
        try:
            body = e.read().decode()[:200]
        except Exception:  # noqa: BLE001
            pass
        return False, f"HTTP {e.code} {body}".strip()
    except Exception as e:  # noqa: BLE001
        return False, f"{type(e).__name__}: {e}"


# ---------- state -----------------------------------------------------------
def load_state(path=STATE):
    try:
        with open(path) as f:
            return json.load(f)
    except Exception:  # noqa: BLE001
        return {}


def save_state(st, path=STATE):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(st, f, indent=1, sort_keys=True)
    os.replace(tmp, path)


def self_test():
    """Format sanity that does not need a node: what a reader would see."""
    now = datetime(2026, 11, 26, 0, 41, 0, tzinfo=timezone.utc)
    st = {"peers_since": now.timestamp() - 600, "height": 364500,
          # 6 min frozen height: the stall threshold is 300 s since 2026-12-05, so a
          # 3-minute fixture would (correctly) no longer page.
          "height_since": now.timestamp() - 360,
          "job_events": {str(i): {"state": "Completed", "at": now.timestamp()}
                         for i in range(4)}}
    st["job_events"].update({f"x{i}": {"state": "Failed", "at": now.timestamp()}
                             for i in range(6)})
    alarms, _, _ = evaluate(now, {"peers": 1, "height": 364500,
                                  "jobs": [{"id": i, "state": "Completed"} for i in range(4)]},
                            st)
    for a in alarms:
        print(f"{a['key']}: {a['text']}")
    ok = len(alarms) == 3
    print(f"self-test: {len(alarms)} of 3 alarms raised -> {'PASS' if ok else 'FAIL'}")
    return 0 if ok else 1


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", default=RPC)
    ap.add_argument("--ap", default=AP)
    ap.add_argument("--state", default=STATE)
    ap.add_argument("--triage", default=TRIAGE)
    ap.add_argument("--now", help="ISO8601 UTC, override the clock (tests)")
    ap.add_argument("--dry-run", action="store_true", help="print, write nothing")
    ap.add_argument("--no-discord", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    now = (datetime.fromisoformat(args.now.replace("Z", "+00:00"))
           if args.now else datetime.now(timezone.utc))

    sample = collect(args.rpc, args.ap)
    state = load_state(args.state)
    alarms, state, recovered = evaluate(now, sample, state)

    print(f"peers={sample.get('peers')} height={sample.get('height')} "
          f"jobs_seen={len(sample.get('jobs') or [])}"
          + (f" rpc_error={sample['rpc_error']}" if sample.get("rpc_error") else "")
          + (f" ap_error={sample['ap_error']}" if sample.get("ap_error") else ""))
    for r in recovered:
        print(f"recovered: {r['text']}")
    for a in alarms:
        print(f"ALARM {a['key']}: {a['text']}")

    if not alarms and not recovered:
        if not args.dry_run:
            save_state(state, args.state)
        print("ok: no incident conditions")
        return 0

    if args.dry_run:
        print(f"dry run: {len(alarms)} alarm(s) would be raised, nothing written")
        return 1 if alarms else 0

    written = append_triage(args.triage, alarms, now)
    save_state(state, args.state)
    if written:
        print(f"triage: {len(written)} line(s) appended to {args.triage}")

    if not alarms:
        return 0
    if args.no_discord or not written and not alarms:
        return 1

    text = "**GPN incident alarm**\n" + "\n".join(f"- {a['text']}" for a in alarms) \
        + f"\n_raised {now.strftime('%Y-%m-%dT%H:%MZ')} on {socket.gethostname()}; "
    text += "recorded in docs/NEEDS-TRIAGE.md_"
    ok, detail = discord_dm(text)
    print(f"discord: {'sent' if ok else 'FAILED'} ({detail})")
    if ok:
        return 1
    return 1 if not os.environ.get("GPN_ALARM_STRICT") else 3


if __name__ == "__main__":
    sys.exit(main())
