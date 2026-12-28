#!/usr/bin/env python3
"""Age of every `NEW` row in GPN-LIST.md (owner rule, 2026-12-28).

The owner's rule: if any `NEW` item has been waiting 24 hours or more, open a
new version anyway — items must not sit in the queue for more than a day
(docs/UPDATE-CHECKLIST.md §0f, trigger 4).

Age is measured from when the row's id was **first added** to GPN-LIST.md, read
from git (`git log --reverse -S '| <id> |' -- GPN-LIST.md`). It is deliberately
NOT read from the row's free-text date cells: those are handwritten and fuzzy
("2026-12-22 19:5x PT"), and editing a row must not reset its clock.

Usage:
    python3 scripts/new-item-age.py            # table + WAIT/START verdict
    python3 scripts/new-item-age.py --json     # machine-readable
    python3 scripts/new-item-age.py --now 1798400000 --repo /tmp/x   # tests

Exit status is always 0: this prints a fact, the loop makes the decision.
"""
import argparse
import json
import re
import subprocess
import sys
import time
from pathlib import Path

HOUR = 3600
LIMIT_HOURS = 24


def new_ids(text):
    """The ids of rows whose state cell is exactly NEW (in file order)."""
    out = []
    for line in text.splitlines():
        m = re.match(r"^\|\s*(\d+)\s*\|\s*([^|]+?)\s*\|", line)
        if m and m.group(2).strip() == "NEW":
            out.append(int(m.group(1)))
    return out


def first_added_epoch(repo, item_id):
    """Epoch seconds of the first commit that added `| <id> |` to GPN-LIST.md."""
    try:
        r = subprocess.run(
            ["git", "-C", str(repo), "log", "--reverse", "--format=%ct",
             "-S", f"| {item_id} |", "--", "GPN-LIST.md"],
            capture_output=True, text=True, timeout=60,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    for tok in r.stdout.split():
        if tok.isdigit():
            return int(tok)
    return None


def rows_for(repo, list_path, now):
    text = Path(list_path).read_text(encoding="utf-8")
    rows = []
    for i in new_ids(text):
        t = first_added_epoch(repo, i)
        rows.append({
            "id": i,
            "first_added": t,
            "age_hours": None if t is None else round((now - t) / HOUR, 1),
        })
    rows.sort(key=lambda r: (r["first_added"] is None, r["first_added"] or 0))
    return rows


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parent.parent))
    ap.add_argument("--list", dest="list_path", default=None)
    ap.add_argument("--now", type=float, default=None, help="epoch seconds (default: now)")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    repo = Path(a.repo)
    list_path = Path(a.list_path) if a.list_path else repo / "GPN-LIST.md"
    now = a.now if a.now is not None else time.time()

    rows = rows_for(repo, list_path, now)
    if not rows:
        print("no NEW rows")
        return 0

    oldest = rows[0]
    over = [r for r in rows if r["age_hours"] is not None and r["age_hours"] >= LIMIT_HOURS]
    verdict = "START" if over else "WAIT"

    if a.json:
        print(json.dumps({"verdict": verdict, "rows": rows, "limit_hours": LIMIT_HOURS}))
        return 0

    for r in rows:
        if r["first_added"] is None:
            print(f"#{r['id']}  NEW, age unknown (no git commit found)")
            continue
        stamp = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(r["first_added"]))
        print(f"#{r['id']}  NEW for {r['age_hours']:.1f}h  (first added {stamp})")

    if over:
        print(
            f"START: #{oldest['id']} has been NEW for {oldest['age_hours']:.1f}h "
            f"(>= {LIMIT_HOURS}h) - open the next version and bundle every NEW item"
        )
    elif oldest["age_hours"] is not None:
        print(
            f"WAIT: oldest NEW #{oldest['id']} is {oldest['age_hours']:.1f}h old "
            f"(< {LIMIT_HOURS}h); {len(rows)} NEW"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
