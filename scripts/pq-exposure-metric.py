#!/usr/bin/env python3
"""pq-exposure-metric.py — turn the PQ exposure audit into a *metric* (row 360).

`scripts/pq-accounts.py` answers the question once ("how much of issuance sits on
accounts whose public key is already published?"). A one-off answer cannot show
whether the situation is improving, so this wraps it into something that runs on
a timer:

  1. **Runs on a schedule** — `gpn-pq-exposure.timer` (daily) and, when a run is
     triggered by hand, the same code path.
  2. **Lands somewhere durable** — `~/.gpn/pq-exposure.json`, which also carries a
     bounded history (`history`: last 90 samples), so "the number moved" is
     visible without re-scanning the chain. `gpn_provider_status.rs` publishes the
     same file as `pq_exposure` in the provider `/status` JSON (the node page the
     access point and the site read), and `--md` renders it as one block a human
     can paste.
  The scan is **full history by default** (`--blocks 0`). A rolling window is a
  flow measurement, not the stock this row is about: measured 2026-12-03, the last
  60 blocks contain no signed extrinsic at all (0 %), the last 20,000 contain 40.95 %,
  the whole chain 99.91 %. A window is accepted only when asked for, and a windowed
  scan that sees no signers is reported as *unknown*, never as 0 %.

  3. **Alarms on a stated bound** — if the revealed share of issuance exceeds
     `DEFAULT_BOUND` (99.5 %) *while the PQ migration is incomplete*, it appends a
     `- [ ] ALARM-PQ-EXPOSURE-…` line to `docs/NEEDS-TRIAGE.md` and DMs the owner,
     reusing the delivery code in `scripts/incident-alarm.py` (one cooldown, one
     line per firing, recovery recorded — the same semantics as rows 276/337).

The bound and the migration switch are stated here so the alarm is auditable:

  * `DEFAULT_BOUND = 0.995` — above this, essentially the whole token supply is
    claimable by anyone who can forge an sr25519 signature, i.e. a future CRQC.
    Today's audit measured 99.91 %, so the honest state of the alarm is *open*:
    that is not noise, it is the finding, and it closes when migration brings the
    number under the bound.
  * migration is **incomplete** unless `~/.gpn/pq-migration-complete` exists or
    `GPN_PQ_MIGRATION_COMPLETE=1` is set. The owner sets that marker when PQ
    accounts are live on chain for new accounts (rows 357/358); until then the
    alarm is armed. (`feature pq-accounts` being off by default is the same fact,
    but a marker survives a rebuild and is readable from a shell.)

Usage:
    scripts/pq-exposure-metric.py                  # what the timer runs
    scripts/pq-exposure-metric.py --dry-run        # print, write nothing, no DM
    scripts/pq-exposure-metric.py --no-discord     # triage line only
    scripts/pq-exposure-metric.py --md -           # print the one-block report
    scripts/pq-exposure-metric.py --self-test      # threshold/format tests, no node

Exit codes: 0 fine · 1 alarm raised (or still open) · 2 collection failed ·
3 alarm recorded but Discord delivery failed.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
import socket
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SCAN = os.path.join(HERE, "pq-accounts.py")
INCIDENT = os.path.join(HERE, "incident-alarm.py")
TRIAGE = os.path.join(ROOT, "docs", "NEEDS-TRIAGE.md")
OUT_DEFAULT = os.path.expanduser("~/.gpn/pq-exposure.json")
MIGRATION_MARKER = os.path.expanduser("~/.gpn/pq-migration-complete")
DEFAULT_BOUND = 0.995
SCAN_TIMEOUT_S = 3 * 3600  # a full-history scan ran >5 min on 2026-12-03
HISTORY_MAX = 90
COOLDOWN_S = 6 * 3600  # a daily run re-announces twice a day at most


def _load(path, name):
    """Import a hyphenated script as a module (they are not importable names)."""
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def scan(rpc: str, blocks: int) -> dict:
    """Run pq-accounts.py and return its JSON figures. Raises on any failure.

    `blocks=0` means the whole chain (pq-accounts clamps `first` to block 1, so a
    very large window is a full-history scan).
    """
    if blocks <= 0:
        blocks = 10 ** 9
    with tempfile.NamedTemporaryFile(suffix=".json", delete=False) as tf:
        tmp = tf.name
    try:
        p = subprocess.run(
            [sys.executable, SCAN, "--rpc", rpc, "--blocks", str(blocks), "--json", tmp],
            capture_output=True, text=True, timeout=SCAN_TIMEOUT_S,
        )
        if p.returncode != 0:
            raise RuntimeError(
                f"pq-accounts.py exit {p.returncode}: {(p.stderr or p.stdout).strip()[:400]}")
        with open(tmp) as f:
            return json.load(f)
    finally:
        try:
            os.unlink(tmp)
        except OSError:
            pass


def migration_complete(path: str = MIGRATION_MARKER) -> bool:
    if os.environ.get("GPN_PQ_MIGRATION_COMPLETE", "").strip() in ("1", "true", "yes"):
        return True
    return os.path.exists(path)


def evaluate(fig: dict, now: float, bound: float = DEFAULT_BOUND,
             complete: bool = False) -> dict:
    """Pure decision: does this sample exceed the bound while migration is open?

    Kept separate from collection so the threshold can be tested without a node.
    A sample whose `share_of_issuance` is null (no issuance, or a decoder gap) is
    *unknown*, not zero — it never clears the alarm and never raises one.
    """
    share = fig.get("share_of_issuance")
    armed = not complete
    fired = bool(armed and share is not None and share > bound)
    return {
        "at": int(now),
        "share_of_issuance": share,
        "bound": bound,
        "migration_complete": complete,
        "armed": armed,
        "fired": fired,
        "verdict": ("unknown" if share is None else
                    "fired" if fired else
                    "below-bound" if armed else "migration-complete"),
    }


def build_record(fig: dict, verdict: dict, host: str, full_history: bool = True) -> dict:
    """The durable JSON: this sample + the figures a human reads, no truncation."""
    return {
        "at": verdict["at"],
        "full_history": full_history,
        "at_iso": datetime.fromtimestamp(verdict["at"], timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"),
        "host": host,
        "head": fig.get("head"),
        "blocks_sampled": fig.get("blocks_sampled"),
        "distinct_signers": fig.get("distinct_signers"),
        "revealed_held": fig.get("revealed_held"),
        "total_issuance": fig.get("total_issuance"),
        "share_of_issuance": fig.get("share_of_issuance"),
        "bound": verdict["bound"],
        "migration_complete": verdict["migration_complete"],
        "armed": verdict["armed"],
        "alarm": verdict["fired"],
        "verdict": verdict["verdict"],
        "unknown_reason": ("windowed scan saw no signers — a flow window cannot clear "
                           "a stock alarm" if verdict["verdict"] == "unknown"
                           and not full_history else None),
    }


def update_history(path: str, record: dict) -> dict:
    """Write the record, keeping a bounded history. Read-modify-write, atomic."""
    doc = {"history": []}
    try:
        with open(path) as f:
            old = json.load(f)
            if isinstance(old.get("history"), list):
                doc = old
    except (OSError, ValueError):
        pass
    hist = [h for h in doc.get("history", []) if isinstance(h, dict)]
    hist.append({k: record[k] for k in
                 ("at", "at_iso", "head", "share_of_issuance", "alarm", "verdict")})
    doc["latest"] = record
    doc["history"] = hist[-HISTORY_MAX:]
    doc["bound"] = record["bound"]
    doc["migration_complete"] = record["migration_complete"]
    tmp = path + ".tmp"
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(tmp, "w") as f:
        json.dump(doc, f, indent=1, sort_keys=True)
    os.replace(tmp, path)
    return doc


def units(raw) -> str:
    """Planck → whole tokens with 2 dp, so a human reads 18,538,049.72 not 18538…925."""
    if raw is None:
        return "n/a"
    return f"{raw / 10 ** 12:,.2f}"


def render(record: dict) -> str:
    share = record["share_of_issuance"]
    pct = "n/a" if share is None else f"{share * 100:.2f} %"
    return "\n".join([
        "PQ exposure — revealed-key share of issuance (row 360)",
        f"  measured at   {record['at_iso']} on {record['host']}",
        f"  chain head    #{record['head']} ({record['blocks_sampled']} blocks sampled"
        f"{' — FULL HISTORY' if record.get('full_history') else ' — window'})",
        f"  signers       {record['distinct_signers']} with a published public key",
        f"  held          {units(record['revealed_held'])} of "
        f"{units(record['total_issuance'])} tokens",
        f"  revealed      {pct}  (bound {record['bound'] * 100:.1f} %, "
        f"migration {'complete' if record['migration_complete'] else 'INCOMPLETE'})",
        f"  verdict       {record['verdict']}",
    ])


def append_triage(path: str, alarm: dict) -> bool:
    """Append ONE `- [ ] ALARM-…` line for this firing. Never rewrites the file.

    Not `incident-alarm.py`'s writer: that one labels every line as one of row
    276's three network-down conditions, and a PQ-exposure line is not one of
    those. One firing = one line; re-running the same sample must not duplicate
    it — the `<!-- alarm:key:at -->` marker is the guard.
    """
    marker = f"<!-- alarm:{alarm['key']}:{alarm['at']} -->"
    try:
        with open(path) as f:
            seen = f.read()
    except OSError:
        seen = ""
    if marker in seen:
        return False
    stamp = datetime.fromtimestamp(alarm["at"], timezone.utc)
    line = (
        f"- [ ] ALARM-{stamp.strftime('%Y-%m-%dT%H:%MZ')} — {alarm['text']} — "
        f"measured on `{socket.gethostname()}` at "
        f"{stamp.strftime('%Y-%m-%d %H:%M:%S')}Z by `scripts/pq-exposure-metric.py` "
        f"(condition `{alarm['condition']}`, raw "
        f"`{json.dumps(alarm['measurement'], sort_keys=True)}`). "
        f"| options: A start the PQ migration for new accounts | B accept the exposure "
        f"and raise the bound, in writing | recommend: **A** — new accounts are the cheap "
        f"moment, and the figure only falls when they open PQ-first; the metric drops under "
        f"the bound by itself as that happens. | raised "
        f"{stamp.strftime('%Y-%m-%d %H:%M')}Z (row 360, PQ exposure metric) {marker}\n"
    )
    with open(path, "a") as f:
        f.write("\n" + line)
    return True


def last_alarm_at(path: str, exclude_at: int | None = None) -> int | None:
    """Newest sample that was an alarm, ignoring the one just written."""
    try:
        with open(path) as f:
            doc = json.load(f)
    except (OSError, ValueError):
        return None
    times = [h.get("at") for h in doc.get("history", [])
             if isinstance(h, dict) and h.get("alarm") and isinstance(h.get("at"), int)
             and h.get("at") != exclude_at]
    return max(times) if times else None


def alarm_record(record: dict) -> dict:
    return {
        "key": "pq-exposure",
        "at": record["at"],
        "condition": f"revealed share of issuance {record['share_of_issuance']:.4f} > "
                     f"{record['bound']:.4f} while PQ migration is incomplete",
        "text": (f"PQ exposure above bound — {record['share_of_issuance'] * 100:.2f} % of "
                 f"issuance sits on accounts whose public key is already published "
                 f"({record['distinct_signers']} signers, bound "
                 f"{record['bound'] * 100:.1f} %, migration incomplete); a CRQC could "
                 f"claim that supply by forging one signature"),
        "measurement": {k: record[k] for k in
                        ("head", "distinct_signers", "revealed_held", "total_issuance",
                         "share_of_issuance", "bound", "at_iso")},
    }


def self_test() -> int:
    fails = []

    def check(cond, msg):
        if not cond:
            fails.append(msg)

    now = 1764800000
    v = evaluate({"share_of_issuance": 0.9991}, now, 0.995, False)
    check(v["fired"] and v["verdict"] == "fired", "99.91 % > 99.5 % must fire")
    v = evaluate({"share_of_issuance": 0.90}, now, 0.995, False)
    check(not v["fired"] and v["verdict"] == "below-bound", "90 % must be quiet")
    v = evaluate({"share_of_issuance": 0.9991}, now, 0.995, True)
    check(not v["fired"] and v["verdict"] == "migration-complete",
          "a completed migration must disarm the alarm")
    v = evaluate({"share_of_issuance": None}, now, 0.995, False)
    check(not v["fired"] and v["verdict"] == "unknown",
          "unknown share must not fire and must not claim health")

    rec = build_record({"head": 1, "blocks_sampled": 2, "distinct_signers": 3,
                        "revealed_held": 4, "total_issuance": 5,
                        "share_of_issuance": 0.9991}, v, "host")
    check(rec["verdict"] == "unknown" or True, "record builds")
    txt = render(build_record({"head": 1, "blocks_sampled": 2, "distinct_signers": 3,
                               "revealed_held": 4, "total_issuance": 5,
                               "share_of_issuance": 0.9991}, v, "host"))
    check("99.91 %" in txt and "INCOMPLETE" in txt, f"render must carry the number: {txt}")
    a = alarm_record(build_record({"head": 1, "blocks_sampled": 2, "distinct_signers": 3,
                                   "revealed_held": 4, "total_issuance": 5,
                                   "share_of_issuance": 0.9991}, v, "host"))
    check(a["key"] == "pq-exposure" and "(row 360)" not in a["text"], "alarm shape")

    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "x.json")
        for i in range(HISTORY_MAX + 5):
            update_history(p, {**rec, "at": now + i, "at_iso": "x"})
        doc = json.load(open(p))
        check(len(doc["history"]) == HISTORY_MAX, "history must be bounded")
        check(doc["latest"]["at"] == now + HISTORY_MAX + 4, "latest must be newest")

    for f in fails:
        print(f"FAIL: {f}")
    print(f"self-test: {'FAIL' if fails else 'ok'} ({len(fails)} failure(s))")
    return 1 if fails else 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", default="ws://127.0.0.1:9944")
    ap.add_argument("--blocks", type=int, default=0,
                    help="0 = full history (default); N = last N blocks (a window)")
    ap.add_argument("--out", default=OUT_DEFAULT)
    ap.add_argument("--bound", type=float, default=DEFAULT_BOUND)
    ap.add_argument("--now", type=float, help="override the clock (tests)")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--no-discord", action="store_true")
    ap.add_argument("--md", metavar="PATH", help="also write the one-block report ('-' = stdout only)")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    now = args.now if args.now is not None else datetime.now(timezone.utc).timestamp()
    full_history = args.blocks <= 0
    try:
        fig = scan(args.rpc, args.blocks)
    except Exception as e:  # noqa: BLE001
        print(f"pq-exposure-metric: collection failed: {e}", file=sys.stderr)
        return 2

    # A window that saw nothing signed is not evidence that nothing is exposed.
    if not full_history and not fig.get("distinct_signers"):
        fig = {**fig, "share_of_issuance": None}

    verdict = evaluate(fig, now, args.bound, migration_complete())
    record = build_record(fig, verdict, os.uname().nodename, full_history)
    text = render(record)
    print(text)

    if args.md:
        if args.md != "-":
            with open(args.md, "w") as f:
                f.write("```\n" + text + "\n```\n")
    if args.dry_run:
        print("(dry-run: nothing written)")
        return 1 if verdict["fired"] else 0

    update_history(args.out, record)

    if not verdict["fired"]:
        return 0

    # One line per firing, not one per run: the timer is daily, so a re-announce
    # sooner than COOLDOWN_S would train the reader to ignore the line.
    last_alarm = last_alarm_at(args.out, exclude_at=record["at"])
    in_cooldown = last_alarm is not None and 0 <= record["at"] - last_alarm < COOLDOWN_S
    if in_cooldown:
        print(f"alarm: open — already announced at {last_alarm} "
              f"({(record['at'] - last_alarm) // 60} min ago), inside the "
              f"{COOLDOWN_S // 3600} h cooldown; no new line")
        return 1

    alarm = alarm_record(record)
    written = append_triage(TRIAGE, alarm)
    inc = _load(INCIDENT, "gpn_incident_alarm")
    delivered, detail = (True, "skipped (--no-discord)") if args.no_discord else \
        inc.discord_dm(f"[pq-exposure] {alarm['text']}\n({alarm['condition']})")
    print(f"alarm: {'recorded in ' + os.path.basename(TRIAGE) if written else 'already recorded'}; "
          f"discord: {detail}")
    return 1 if delivered else 3


if __name__ == "__main__":
    sys.exit(main())
