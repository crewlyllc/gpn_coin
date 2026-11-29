#!/usr/bin/env python3
"""Fail if any workflow step's `run:` script exceeds GitHub's 21,000-char cap.

GitHub counts the ESCAPED form of a step script, i.e. len(script) + count("'").
Over the limit, `workflow_dispatch` returns 422 and -- worse -- a `push` that
triggers the workflow registers a run that is `completed / failure` with
**zero jobs**, so nothing runs and no log exists to explain it. That is exactly
how 0.3.86's release-windows run 46253227431 failed on 2026-11-29: the inline
deploy step had grown to 21,509 escaped characters.

Run: python3 scripts/check-workflow-run-size.py [--limit N]
Exit 0 = every step fits; 1 = at least one does not (each is printed).
"""
import glob
import os
import sys

import yaml

LIMIT = 21000


def escaped_len(text: str) -> int:
    return len(text) + text.count("'")


def main() -> int:
    limit = LIMIT
    args = sys.argv[1:]
    if "--limit" in args:
        limit = int(args[args.index("--limit") + 1])

    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    files = sorted(glob.glob(os.path.join(root, ".github", "workflows", "*.yml")))
    if not files:
        print("no workflow files found", file=sys.stderr)
        return 1

    bad = []
    biggest = (0, "")
    unparsable = []
    for path in files:
        rel = os.path.relpath(path, root)
        with open(path, encoding="utf-8") as fh:
            try:
                doc = yaml.safe_load(fh)
            except yaml.YAMLError as exc:
                # A workflow that does not parse registers as completed/failure
                # with ZERO jobs -- no log, nothing to read. Say so in one line.
                where = getattr(exc, "problem_mark", None)
                spot = "" if where is None else " (line %d, column %d)" % (
                    where.line + 1, where.column + 1)
                unparsable.append((rel, "%s%s" % (getattr(exc, "problem", exc), spot)))
                continue
        if not isinstance(doc, dict):
            continue
        for job_name, job in (doc.get("jobs") or {}).items():
            for idx, step in enumerate(job.get("steps") or []):
                if not isinstance(step, dict):
                    continue
                script = step.get("run")
                if not isinstance(script, str):
                    continue
                size = escaped_len(script)
                label = "%s: %s: step %d (%s)" % (
                    os.path.relpath(path, root),
                    job_name,
                    idx,
                    (step.get("name") or "")[:60],
                )
                if size > biggest[0]:
                    biggest = (size, label)
                if size > limit:
                    bad.append((size, label))

    for rel, why in unparsable:
        print("YAML INVALID  %s: %s" % (rel, why))
    for size, label in sorted(bad, reverse=True):
        print("TOO LONG  %6d > %d  %s" % (size, limit, label))
    print("largest step script: %d escaped chars (limit %d)  %s" % (
        biggest[0], limit, biggest[1]))
    if unparsable:
        print("FAIL: %d workflow file(s) are not valid YAML." % len(unparsable))
        return 1
    if bad:
        print("FAIL: %d step script(s) over GitHub's per-step limit." % len(bad))
        return 1
    print("OK: every workflow step script fits GitHub's per-step limit.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
