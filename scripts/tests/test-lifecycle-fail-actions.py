#!/usr/bin/env python3
"""Every Fail() in scripts/stranger-lifecycle.ps1 must say what to do next.

Row 256 / checklist 0.3.86 §0e box 2: "Every step failure names a cause a
stranger can act on". A cause without an action is the BadProof failure mode
one layer up: the operator learns the machine refused, not what to change.

This test is static on purpose. It parses the script, finds every Fail call
site, and requires four arguments: step, name, cause, action. It also requires
the action to name something the operator can do (one verb from ACTION_VERBS),
so "unknown error" or "try again" alone does not pass.

Run: python3 scripts/tests/test-lifecycle-fail-actions.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "scripts" / "stranger-lifecycle.ps1"

ACTION_VERBS = (
    "re-run", "rerun", "run ", "check", "start", "restart", "install",
    "re-download", "redownload", "close", "pull", "fix", "read", "open",
    "wait", "set ", "confirm",
)


def split_args(text, pos):
    """Consume up to 4 top-level arguments starting at pos. Returns (args, end)."""
    args = []
    n = len(text)
    while len(args) < 4:
        while pos < n and text[pos] in " \t\r\n`":
            pos += 1
        if pos >= n:
            break
        if text[pos] == "'":
            start = pos
            pos += 1
            while pos < n:
                if text[pos] == "'":
                    if pos + 1 < n and text[pos + 1] == "'":
                        pos += 2
                        continue
                    pos += 1
                    break
                pos += 1
            args.append(text[start:pos])
        elif text[pos] == '"':
            start = pos
            pos += 1
            while pos < n:
                if text[pos] == "\\":
                    pos += 2
                    continue
                if text[pos] == '"':
                    pos += 1
                    break
                pos += 1
            args.append(text[start:pos])
        elif text[pos] == "(":
            depth = 0
            start = pos
            while pos < n:
                c = text[pos]
                if c == "'":
                    pos += 1
                    while pos < n:
                        if text[pos] == "'":
                            if pos + 1 < n and text[pos + 1] == "'":
                                pos += 2
                                continue
                            break
                        pos += 1
                elif c == "(":
                    depth += 1
                elif c == ")":
                    depth -= 1
                    if depth == 0:
                        pos += 1
                        break
                pos += 1
            args.append(text[start:pos])
        else:
            # bare token or $var, ends at whitespace or closing brace/paren
            start = pos
            while pos < n and text[pos] not in " \t\r\n})":
                pos += 1
            args.append(text[start:pos])
        # a following newline continues the call only if indented further;
        # be permissive: a `}` or `;` ends the argument list.
        j = pos
        while j < n and text[j] in " \t\r\n":
            j += 1
        if j >= n or text[j] in "});":
            break
        pos = j
    return args, pos


def main():
    src = SCRIPT.read_text(encoding="utf-8")
    failures = []
    checked = 0
    for m in re.finditer(r"\bFail(?=\s+\d)", src):
        line_no = src.count("\n", 0, m.start()) + 1
        args, _ = split_args(src, m.end())
        checked += 1
        label = f"line {line_no}"
        if len(args) < 4:
            failures.append(f"{label}: Fail has {len(args)} argument(s), needs 4 "
                            f"(step, name, cause, action)")
            continue
        action = args[3]
        words = action.lower()
        if len(words.strip(" '\"()")) < 10:
            failures.append(f"{label}: action argument is empty or too short: {action}")
            continue
        if not any(v in words for v in ACTION_VERBS):
            failures.append(f"{label}: action names no operator step "
                            f"(expected one of {ACTION_VERBS}): {action}")
    if checked == 0:
        failures.append("no Fail call sites found -- parser or script changed shape")

    # The rendered failure line must carry the action, not just swallow it.
    for needle in ('What to do:', 'Cause:'):
        if needle not in src:
            failures.append(f"the rendered failure line no longer contains {needle!r}")

    if failures:
        print(f"FAIL: {len(failures)} problem(s) in {SCRIPT} "
              f"({checked} Fail call site(s) checked)")
        for f in failures:
            print("  " + f)
        return 1
    print(f"PASS: {checked} Fail call site(s) all name a cause and an action to take")
    return 0


if __name__ == "__main__":
    sys.exit(main())
