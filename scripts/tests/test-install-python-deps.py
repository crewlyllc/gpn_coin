#!/usr/bin/env python3
"""test-install-python-deps.py — both installers must name the Python modules the
shipped helpers actually import.

Why this exists (2026-11-29, row 318): the release bundles now carry the .py
helpers, but a clean host has python without numpy/PIL/soundfile, so
    POST /v1/provenance/image -> 503 (provenance verifier unavailable)
and audio/image jobs crash with ImportError. Row 318's done-when says the
installers must "ensure the helpers' Python dependencies are present or fail
loudly naming them".

The required module list is derived from the helpers' own import lines, not
hand-listed, so a new third-party import in the provenance path cannot silently
go unprovisioned. The installers are checked as shipped text (the same pattern as
test-lifecycle-fail-actions.py): every required root module must appear in each
installer's dependency probe, and each probe must name the pip package and an
install command.

Scope is deliberate: only the two helpers that every node needs for provenance
(mark + verify) define the REQUIRED set. The multi-gigabyte generators
(gpn_diffuse/gpn_finetune/gpn_servemodel: torch, diffusers, transformers, TTS,
peft) are optional and must not be claimed as required -- but they must be named
as optional, so an operator is not left guessing why a media job failed.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HELPER_DIR = ROOT / "gpn-agent"
INSTALL_SH = ROOT / "install.sh"
INSTALL_PS1 = ROOT / "install.ps1"

STDLIB = {
    "io", "itertools", "json", "os", "sys", "hashlib", "zipfile", "subprocess",
    "tempfile", "glob", "collections", "types", "argparse", "re", "time",
    "pathlib", "base64", "struct", "math", "random", "traceback", "shutil",
    "urllib", "socket", "ssl", "threading", "queue", "datetime", "binascii",
    "textwrap", "unicodedata", "functools", "typing", "warnings", "copy",
}

# import name -> pip package name, where they differ
PIP_NAME = {"PIL": "pillow"}

IMPORT_RE = re.compile(r"^\s*(?:import|from)\s+([A-Za-z_][A-Za-z0-9_.]*)")

# The helpers every node executes for provenance (mark an image, verify one).
REQUIRED_HELPERS = ("gpn_provenance.py", "gpn_audio_mark.py")
# Multi-GB generation stack: optional, must be named as optional, never required.
OPTIONAL_MODULES = {"torch", "diffusers", "transformers", "TTS", "peft"}

pass_n = 0
fail_n = 0


def ok(msg: str) -> None:
    global pass_n
    pass_n += 1
    print(f"ok   {msg}")


def no(msg: str) -> None:
    global fail_n
    fail_n += 1
    print(f"FAIL {msg}")


def third_party_modules() -> dict[str, str]:
    """root import name -> pip package name, required by the provenance helpers."""
    mods: dict[str, str] = {}
    files = [HELPER_DIR / h for h in REQUIRED_HELPERS]
    missing_files = [f.name for f in files if not f.exists()]
    if missing_files:
        no(f"required helper(s) missing under gpn-agent/: {', '.join(missing_files)}")
        return mods
    for f in files:
        for line in f.read_text(encoding="utf-8", errors="replace").splitlines():
            m = IMPORT_RE.match(line)
            if not m:
                continue
            root = m.group(1).split(".")[0]
            if root in STDLIB or root == "__future__" or root.startswith("gpn_"):
                continue
            if root in OPTIONAL_MODULES:
                continue
            mods.setdefault(root, PIP_NAME.get(root, root))
    return mods


def probe_mentions(text: str, mods: dict[str, str]) -> tuple[list[str], list[str]]:
    """(missing import names, missing pip names) in one installer text."""
    missing_import, missing_pip = [], []
    for imp, pip_name in sorted(mods.items()):
        if re.search(rf"(?<![A-Za-z0-9_]){re.escape(imp)}(?![A-Za-z0-9_])", text, re.IGNORECASE) is None:
            missing_import.append(imp)
        if re.search(rf"(?<![A-Za-z0-9_-]){re.escape(pip_name)}(?![A-Za-z0-9_-])", text, re.IGNORECASE) is None:
            missing_pip.append(pip_name)
    return missing_import, missing_pip


def main() -> int:
    mods = third_party_modules()
    if mods:
        ok(f"derived {len(mods)} third-party module(s) from helper imports: {', '.join(sorted(mods))}")

    for path, name in ((INSTALL_SH, "install.sh"), (INSTALL_PS1, "install.ps1")):
        if not path.exists():
            no(f"{path.relative_to(ROOT)} is missing")
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        missing_import, missing_pip = probe_mentions(text, mods)
        if missing_import:
            no(f"{name} never names python module(s): {', '.join(missing_import)}")
        else:
            ok(f"{name} names every helper dependency ({', '.join(sorted(mods))})")
        if missing_pip:
            no(f"{name} never names pip package(s): {', '.join(missing_pip)}")
        else:
            ok(f"{name} names the pip package for each dependency")

        # The probe has to run and speak, not just list names in a comment.
        if re.search(r"pip install", text):
            ok(f"{name} carries an install command for the missing modules")
        else:
            no(f"{name} has no 'pip install' remedy line")

        # A failed probe must be loud and name the cause (warn/Error + the module).
        loud = re.search(
            r"(?:warn|Warn|Write-Warning|Error|Fail)[^\n]{0,200}"
            r"(?:cannot import|missing|not installed|absent)",
            text,
            re.IGNORECASE,
        )
        if loud:
            ok(f"{name} reports a missing dependency as a warning naming the cause")
        else:
            no(f"{name} has no loud 'cannot import' / 'missing' warning path")

        # The optional heavy stack must be named as optional, not silently ignored.
        if re.search(r"torch", text, re.IGNORECASE) and re.search(
            r"optional|media|image generation|audio", text, re.IGNORECASE
        ):
            ok(f"{name} names the optional media stack (torch) as optional")
        else:
            no(f"{name} does not tell the operator that torch/media deps are optional")

    print()
    if fail_n:
        print(f"FAIL: {fail_n} check(s) failed, {pass_n} passed")
        return 1
    print(f"PASS: {pass_n} checks passed, 0 failed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
