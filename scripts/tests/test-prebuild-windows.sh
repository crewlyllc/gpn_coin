#!/usr/bin/env bash
# test-prebuild-windows.sh - static gate for scripts/prebuild-windows.ps1.
#
# The prebuild script is the mandatory local gate before any Windows release
# dispatch (docs/UPDATE-CHECKLIST.md section 5). On 2026-12-17 it could not run
# at all on box 1: it required a Cargo.toml at the repo root (the repo split
# into gpn-node/ + gpn-agent/ workspaces) and it built gpn-node without
# `--features pq-accounts` (the feature every release build of gpn-node carries
# from spec 56 on). This test pins the two-crate layout and the release flags.
#
# Usage: bash scripts/tests/test-prebuild-windows.sh
set -uo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
ps1="$repo/scripts/prebuild-windows.ps1"
fail=0
ok()  { printf '  ok   %s\n' "$*"; }
bad() { printf '  FAIL %s\n' "$*"; fail=1; }

[ -f "$ps1" ] || { echo "missing $ps1"; exit 1; }

grep -q "Join-Path \$RepoDir 'gpn-node'" "$ps1" && ok "checks/uses gpn-node workspace" || bad "no gpn-node workspace dir"
grep -q "Join-Path \$RepoDir 'gpn-agent'" "$ps1" && ok "checks/uses gpn-agent workspace" || bad "no gpn-agent workspace dir"
if grep -q "Join-Path \$RepoDir 'Cargo.toml'" "$ps1"; then bad "still requires Cargo.toml at repo root"; else ok "no repo-root Cargo.toml requirement"; fi
grep -q "cargo build --release -p gpn-node --features pq-accounts" "$ps1" && ok "node build carries --features pq-accounts" || bad "node build missing --features pq-accounts"
grep -q "cargo build --release --bins" "$ps1" && ok "agent build uses --bins (matches release-windows.yml)" || bad "agent build not --bins"
grep -q 'C:\\ci-cache\\gpn-node-target' "$ps1" && ok "node persistent target dir C:\\ci-cache\\gpn-node-target" || bad "node target dir not the runner cache path"
grep -q 'C:\\ci-cache\\gpn-agent-target' "$ps1" && ok "agent persistent target dir C:\\ci-cache\\gpn-agent-target" || bad "agent target dir not the runner cache path"
grep -q "CLIPPY_ALLOWS\|ClippyAllows" "$ps1" && ok "clippy allow-list present (CI flags)" || bad "no clippy allow-list"
grep -q -- "-D warnings" "$ps1" && ok "clippy is -D warnings" || bad "clippy missing -D warnings"
grep -q "cargo fmt --all -- --check" "$ps1" && ok "fmt --check present" || bad "fmt --check missing"
# 2026-12-17: box 1's test run left gpn-agent/.gpn/channel-jobs.json untracked; the
# dirty check refused to ff, and the script built stale HEAD anyway (second failed prebuild).
grep -q "git clean -fdq.*gpn-agent/.gpn" "$ps1" && ok "cleans test scratch gpn-agent/.gpn before dirty check" || bad "test scratch dir blocks ff"
grep -q "untracked-files=no" "$ps1" && ok "dirty check limited to tracked changes" || bad "dirty check still trips on untracked scratch"
grep -q "FAILED at git state" "$ps1" && ok "aborts instead of building a stale tree" || bad "continues building after git-state failure"

# ASCII only: Windows PowerShell 5.1 decodes the file as ANSI.
if LC_ALL=C grep -qP '[^\x00-\x7F]' "$ps1"; then bad "non-ASCII bytes in prebuild-windows.ps1"; else ok "ASCII only (PS 5.1 safe)"; fi

if [ "$fail" -eq 0 ]; then echo "PASS"; exit 0; else echo "FAIL"; exit 1; fi
