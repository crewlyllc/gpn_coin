#!/usr/bin/env python3
"""Behaviour tests for scripts/check-portability.py.

Why (0.3.92): the `fmt + clippy` job went red on
`gpn-agent/src/update.rs:8294 [unix] std::os::unix::fs::symlink(...)` while that
line sat inside a `#[cfg(unix)] { … }` block 18 lines long — the checker looked
back a fixed 12 lines and called a guarded line unguarded. A false positive here
stops every release, so the block scope must be measured, not assumed.

Run: python3 scripts/tests/test-check-portability.py
Exit: 0 all checks passed, 1 any failure.
"""

from __future__ import annotations

import importlib.util
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_portability", ROOT / "scripts" / "check-portability.py"
)
cp = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cp)  # type: ignore[union-attr]

FAILS: list[str] = []


def check(name: str, got, want) -> None:
    if got == want:
        print(f"  ok   {name}")
    else:
        FAILS.append(name)
        print(f"  FAIL {name}: got {got!r}, want {want!r}")


def scan_text(src: str) -> list[tuple[int, str, str]]:
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "sample.rs"
        p.write_text(src, encoding="utf-8")
        return cp.scan(p)


# 1. The regression: a unix-only call inside a gated block longer than the old
#    12-line lookback must NOT be a finding.
long_block = ["fn t() {", "    #[cfg(unix)]", "    {"]
long_block += [f'        println!("{i}");' for i in range(20)]
long_block += [
    "        std::os::unix::fs::symlink(&a, &b).unwrap();",
    "    }",
    "}",
]
check(
    "gated block longer than 12 lines is guarded",
    scan_text("\n".join(long_block) + "\n"),
    [],
)

# 2. Ungated unix API is still a finding.
check(
    "ungated unix API is reported",
    len(scan_text("fn t() {\n    std::os::unix::fs::symlink(&a, &b).unwrap();\n}\n")),
    1,
)

# 3. Single-statement gate (a `use`) is guarded.
check(
    "statement gate is guarded",
    scan_text("#[cfg(unix)]\nuse std::os::unix::fs::PermissionsExt;\n"),
    [],
)

# 4. After the gated block closes, an ungated use is a finding again.
after_block = "\n".join(long_block + ["fn u() {", "    std::os::unix::fs::symlink(&a, &b).unwrap();", "}"]) + "\n"
res = scan_text(after_block)
check(
    "line after the closed block is unguarded",
    (len(res), res[0][0] if res else None),
    (1, len(long_block) + 2),
)

# 5. A unix-only API inside a #[cfg(windows)] block is a Windows build break.
check(
    "unix API in a windows-only block is reported",
    len(
        scan_text(
            "#[cfg(windows)]\n{\n    std::os::unix::fs::symlink(&a, &b).unwrap();\n}\n"
        )
    ),
    1,
)

# 6. The real tree is clean with the new logic.
tracked = [
    ROOT / f
    for f in __import__("subprocess")
    .run(
        ["git", "-C", str(ROOT), "ls-files", "*.rs"],
        capture_output=True,
        text=True,
        check=True,
    )
    .stdout.split()
]
findings = []
for f in tracked:
    if "/target/" in str(f):
        continue
    findings += [(f, n) for n, _, _ in cp.scan(f)]
check("repo tree is clean", findings, [])

if FAILS:
    print(f"\n{len(FAILS)} check(s) FAILED: {', '.join(FAILS)}")
    sys.exit(1)
print("\nportability checker: all checks passed")
