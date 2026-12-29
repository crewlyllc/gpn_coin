#!/usr/bin/env python3
"""Prepend one entry to docs/LOOP-LOG.md — newest first, no anchor needed.

Why this exists (AUDIT-2026-12-28b, 18:04 PT): the release loop wrote its entry with an
`edit` whose oldText was the *previous* heading. When two idle runs produced the identical
heading line, that text appeared 2-4 times and the edit tool refused ("The text must be
unique"), so the run ended in `error` and the log entry was lost (5 of the last 100 loop
runs: 2026-12-27 22:34, 2026-12-28 03:14, 05:54, 06:14, 12:44 PT).

Usage:
  python3 scripts/looplog-add.py --file docs/LOOP-LOG.md --entry-file /tmp/entry.md
  python3 scripts/looplog-add.py --file docs/LOOP-LOG.md <<'EOF'
  ## 18:20 PT (2026-12-28) RELEASE LOOP — ...
  EOF

The entry text is inserted at the top, followed by a `\\n---\\n\\n` separator (the file's own
style). Safe under concurrent writers: an flock on a sidecar lockfile plus a tmp+rename write.
"""
import argparse
import fcntl
import os
import sys
import tempfile


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--file", default="docs/LOOP-LOG.md")
    ap.add_argument("--entry-file", default=None)
    args = ap.parse_args()

    entry = open(args.entry_file, encoding="utf-8").read() if args.entry_file else sys.stdin.read()
    entry = entry.strip("\n").rstrip()
    if not entry:
        print("looplog-add: empty entry, nothing written", file=sys.stderr)
        return 2
    if not entry.startswith("## "):
        print("looplog-add: entry must start with '## '", file=sys.stderr)
        return 2
    # strip a trailing separator if the caller copied the file's style
    while entry.endswith("---"):
        entry = entry[:-3].rstrip()

    path = os.path.abspath(args.file)
    # lock lives in /tmp, not next to the file: a sidecar .lock in the repo shows up as an
    # untracked file and dirties the tree the next loop run has to reason about.
    lock_path = os.path.join(tempfile.gettempdir(), "looplog-" + str(abs(hash(path)) % 10**10) + ".lock")
    lock = open(lock_path, "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    try:
        old = open(path, encoding="utf-8").read() if os.path.exists(path) else ""
        new = entry + "\n\n---\n\n" + old
        d = os.path.dirname(path)
        fd, tmp = tempfile.mkstemp(dir=d, prefix=".looplog-")
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(new)
        os.replace(tmp, path)
    finally:
        fcntl.flock(lock, fcntl.LOCK_UN)
        lock.close()
    print(f"looplog-add: prepended {len(entry)} bytes to {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
