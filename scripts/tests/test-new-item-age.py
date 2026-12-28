#!/usr/bin/env python3
"""Tests for scripts/new-item-age.py — the 24-hour NEW-item clock (owner 2026-12-28).

The rule: if any NEW row has been waiting >= 24 h, a new version starts anyway.
The traps this guards:

  * age must come from the FIRST commit that added the row, not from the row's
    free-text date cells (those are handwritten, e.g. "2026-12-22 19:5x PT");
  * EDITING a row later must not reset its clock (a re-worded 30-hour-old row is
    still 30 hours old);
  * a young NEW row must print WAIT, not START.
"""
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
SCRIPT = os.path.join(REPO, "scripts", "new-item-age.py")

fails = []
checks = [0]


def ok(cond, why):
    checks[0] += 1
    if not cond:
        fails.append(f"FAIL {why}")
        print(f"FAIL {why}")


HEADER = """# GPN — List

| id | state | item | evidence / reason |
|---|---|---|---|
"""


def git(repo, *args, date):
    env = dict(os.environ)
    env["GIT_AUTHOR_NAME"] = env["GIT_COMMITTER_NAME"] = "t"
    env["GIT_AUTHOR_EMAIL"] = env["GIT_COMMITTER_EMAIL"] = "t@example.com"
    env["GIT_AUTHOR_DATE"] = env["GIT_COMMITTER_DATE"] = f"{date} +0000"
    subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True, env=env)


def make_repo(path, commits):
    os.makedirs(path, exist_ok=True)
    subprocess.run(["git", "init", "-q", path], check=True)
    for date, text in commits:
        open(os.path.join(path, "GPN-LIST.md"), "w").write(text)
        git(path, "add", "GPN-LIST.md", date=date)
        git(path, "commit", "-q", "-m", "x", date=date)


def run(repo, now):
    r = subprocess.run(
        [sys.executable, SCRIPT, "--repo", repo, "--now", str(now)],
        capture_output=True, text=True,
    )
    return r.stdout


DAY = 86400
NOW = 1800000000
DATE_OLD = NOW - 2 * DAY   # 48 h before NOW
DATE_NEW = NOW - 7200      # 2 h before NOW
DATE_EDIT = NOW - 600      # edited 10 min ago

# --- case 1: an old NEW row (48 h) + a fresh one (2 h) + a COMPLETE row
old_row = "| 100 | NEW | **old item** | measured 2020-01-01 00:00 | 2020-01-01 |\n"
fresh_row = "| 102 | NEW | **fresh item** | measured x | x |\n"
done_row = "| 101 | COMPLETE 0.3.1 | **done** | e | d |\n"
with tempfile.TemporaryDirectory() as d:
    make_repo(d, [
        (DATE_OLD, HEADER + old_row + done_row),
        (DATE_NEW, HEADER + old_row + done_row + fresh_row),
    ])
    out = run(d, NOW)
    ok("START: #100" in out, f"old NEW row must trigger START: {out!r}")
    ok("#100  NEW for 48.0h" in out, f"age must be 48h: {out!r}")
    ok("#102  NEW for 2.0h" in out, f"fresh row age must be 2h: {out!r}")
    ok("#101" not in out, f"COMPLETE rows must not appear: {out!r}")

    # --- case 2: editing the old row later must NOT reset its clock
    edited = "| 100 | NEW | **old item, reworded** | measured z | z |\n"
    open(os.path.join(d, "GPN-LIST.md"), "w").write(HEADER + edited + done_row + fresh_row)
    git(d, "add", "GPN-LIST.md", date=DATE_EDIT)
    git(d, "commit", "-q", "-m", "reword", date=DATE_EDIT)
    out2 = run(d, NOW)
    ok("#100  NEW for 48.0h" in out2, f"a reworded row keeps its original age: {out2!r}")
    ok("START: #100" in out2, f"reworded old row still starts: {out2!r}")

# --- case 3: everything fresh -> WAIT
with tempfile.TemporaryDirectory() as d:
    make_repo(d, [(DATE_NEW, HEADER + fresh_row)])
    out = run(d, NOW)
    ok("WAIT" in out and "START" not in out, f"young rows must WAIT: {out!r}")

# --- case 4: no NEW rows at all
with tempfile.TemporaryDirectory() as d:
    make_repo(d, [(DATE_OLD, HEADER + done_row)])
    out = run(d, NOW)
    ok("no NEW rows" in out, f"empty queue says so: {out!r}")

print(f"{checks[0]} checks, {len(fails)} failed")
sys.exit(1 if fails else 0)
