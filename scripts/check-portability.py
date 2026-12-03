#!/usr/bin/env python3
"""Fail on platform-specific code that is not inside a #[cfg(...)] gate.

Why this exists (2026-11-03): the Windows release build broke on
`use std::os::unix::fs::PermissionsExt;` in `gpn_update`. It compiles perfectly on
Linux; it only surfaced when the Windows job ran, which is at *release* time. The
same class bit us earlier with a non-ASCII PowerShell script and with a
`Copy-Item` that copied a file onto itself.

Cross-compiling in CI is not available on this host (no mingw, no MSVC), so this
is a fast static check that catches the recurring class: an unguarded
unix-only or windows-only API in code that must build for both.

Usage:  scripts/check-portability.py [paths…]      (default: tracked .rs files)
Exit:   0 clean, 1 findings
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

# Imports/paths that only exist on one platform.
PATTERNS = [
    re.compile(r"\bstd::os::unix\b"),
    re.compile(r"\bstd::os::windows\b"),
    re.compile(r"\buse\s+std::os::(unix|windows)\b"),
    re.compile(r"\bstd::os::fd\b"),  # unix-only alias since 1.66
]

# A gate on the same or a previous line within this window counts as guarded.
LOOKBACK = 12
GATE = re.compile(r"#\[cfg\((?P<body>[^\]]*(unix|windows)[^\]]*)\)\]")


def is_gate(body: str, platform: str) -> bool:
    """True if this cfg body *guards for* `platform` (i.e. may contain it)."""
    body = body.replace(" ", "")
    # cfg(unix), cfg(windows), cfg(any(unix, …)), cfg(target_os = "…")
    if f"not({platform})" in body:
        return False
    return platform in body


def _strip_comment(line: str) -> str:
    """Drop a trailing `//` comment so braces in prose do not skew the count."""
    idx = line.find("//")
    return line if idx < 0 else line[:idx]


def gate_extent(lines: list[str], i: int) -> int:
    """Last line (1-based) covered by the `#[cfg(...)]` attribute on line `i`.

    Two shapes count, and both were being mis-read by the old fixed 12-line
    lookback (row: 0.3.92 CI, `fmt + clippy` failed on `update.rs` where a
    `#[cfg(unix)] { … }` block is longer than 12 lines):

    * **block gate** — the attribute guards a `{ … }` block (a bare block, a
      `fn`, an `impl`, a `mod`): the extent is the matching close brace.
    * **statement gate** — the attribute guards a single item (`use …;`,
      `let …;`): the extent is the line that ends that statement, capped at
      LOOKBACK lines past the attribute as before.
    """
    last = min(len(lines), i + LOOKBACK)
    depth = 0
    opened = False
    for k in range(i + 1, min(len(lines), i + 400) + 1):
        code = _strip_comment(lines[k - 1]).strip()
        if not code or code.startswith("#[") or code.startswith("//"):
            continue
        for ch in code:
            if ch == "{":
                depth += 1
                opened = True
            elif ch == "}":
                depth -= 1
        if opened:
            if depth <= 0:
                return k
            last = max(last, k)
            continue
        if code.endswith(";"):
            return k
        if k - i >= LOOKBACK:
            return k
    return max(last, i + LOOKBACK) if not opened else min(len(lines), i + 400)


def scan(path: Path) -> list[tuple[int, str, str]]:
    out: list[tuple[int, str, str]] = []
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return out
    gates: list[tuple[int, int, str]] = []  # (start, end, cfg body)
    for i, line in enumerate(lines, start=1):
        m = GATE.search(line)
        if m:
            gates.append((i, gate_extent(lines, i), m.group("body")))
    for i, line in enumerate(lines, start=1):
        for pat in PATTERNS:
            if not pat.search(line):
                continue
            platform = "unix" if "unix" in line or "fd" in line else "windows"
            # Only a gate that actually *selects* this platform covers the
            # line: a `#[cfg(windows)]` block containing a unix-only API is a
            # build break on Windows, not a pass.
            guarded = any(
                start <= i <= end and is_gate(body, platform)
                for start, end, body in gates
            )
            if not guarded:
                out.append((i, line.strip(), platform))
            break
    return out


def main(argv: list[str]) -> int:
    root = Path(__file__).resolve().parent.parent
    if len(argv) > 1:
        files = [Path(a) for a in argv[1:]]
    else:
        tracked = subprocess.run(
            ["git", "-C", str(root), "ls-files", "*.rs"],
            capture_output=True, text=True, check=True,
        ).stdout.split()
        files = [root / f for f in tracked]

    findings = []
    for f in files:
        if "/target/" in str(f) or f.name.endswith(".generated.rs"):
            continue
        for lineno, text, platform in scan(f):
            findings.append((f, lineno, text, platform))

    if not findings:
        print("portability: OK (no unguarded platform-specific code)")
        return 0
    print("portability: platform-specific code outside a #[cfg(...)] gate:\n", file=sys.stderr)
    for f, lineno, text, platform in findings:
        print(f"  {f}:{lineno}: [{platform}] {text}", file=sys.stderr)
    print(
        "\nFix: wrap it in #[cfg(unix)] (or #[cfg(windows)]) and provide the other "
        "platform's version, or use a cfg!() branch.",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
