#!/usr/bin/env bash
# test-package-bundle-helpers.sh — the shipped bundle must carry every Python
# helper the shipped binaries exec beside themselves.
#
# Why this exists (2026-11-29, row 302): 0.3.82 through 0.3.86 packaged the
# binaries but never the .py helpers, so every install answered
#   POST /v1/provenance/image -> 503 {"detail":"gpn_provenance.py is not installed"}
# The feature was "shipped" and could never run on a downloaded node. The
# packaging scripts now derive the helper list from the source literals; this
# test fails if a new helper literal appears and the packagers do not carry it.
#
# Checks:
#  1. every "gpn_*.py" literal under gpn-agent/src names a file in gpn-agent/
#  2. the Linux packager copies that set (derived, not hand-listed)
#  3. the Windows packager copies each one explicitly
#  4. gpn_provenance.py is hard-required by the Linux packager
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
LINUX_PKG="$ROOT/scripts/ci/package-linux-bundle.sh"
WIN_PKG="$ROOT/.github/workflows/release-windows.yml"
pass=0
fail=0
ok() { pass=$((pass+1)); printf 'ok   %s\n' "$1"; }
no() { fail=$((fail+1)); printf 'FAIL %s\n' "$1"; }

helpers=$(grep -rhoE '"gpn_[a-z0-9_]+\.py"' "$ROOT/gpn-agent/src" | tr -d '"' | sort -u)
if [ -z "$helpers" ]; then
  no "no helper literals found in gpn-agent/src (did the path change?)"
else
  ok "found $(echo "$helpers" | wc -l) helper literals in gpn-agent/src"
fi

for h in $helpers; do
  if [ -f "$ROOT/gpn-agent/$h" ]; then ok "$h exists in gpn-agent/"; else no "$h is named in src but missing from gpn-agent/"; fi
done

# 2. Linux packager derives the list from the literals and copies it
if grep -qE 'grep -rhoE .*gpn_\[a-z0-9_\]\+\\\.py' "$LINUX_PKG"; then
  ok "linux packager derives the helper list from src literals"
else
  no "linux packager does not derive the helper list from src literals"
fi
if grep -q 'cp "gpn-agent/$h" "$stage/"' "$LINUX_PKG"; then
  ok "linux packager copies each derived helper into the bundle root"
else
  no "linux packager does not copy the helpers into the bundle root"
fi
if grep -q 'bundle is missing gpn_provenance.py' "$LINUX_PKG"; then
  ok "linux packager hard-requires gpn_provenance.py"
else
  no "linux packager does not hard-require gpn_provenance.py"
fi

# 3. Windows packager names each helper explicitly (PowerShell cannot share the
#    bash derivation, so the list is explicit and this test keeps it complete)
for h in $helpers; do
  if grep -q "gpn-agent\\\\$h" "$WIN_PKG"; then ok "windows packager carries $h"; else no "windows packager does not carry $h"; fi
done

# 4. the packagers stay ASCII (the Windows workflow is decoded as ANSI by PS 5.1)
for f in "$LINUX_PKG" "$WIN_PKG"; do
  if LC_ALL=C grep -qP '[\x80-\xff]' "$f"; then no "$(basename "$f") contains non-ASCII bytes"; else ok "$(basename "$f") is pure ASCII"; fi
done

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
