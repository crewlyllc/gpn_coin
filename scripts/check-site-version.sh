#!/usr/bin/env bash
# Fail if any public surface a stranger reads first shows a version OTHER than the
# one actually published.
#
# Why this exists (2026-11-29): website/download.html carries a literal fallback for
# `#current-release` that is only replaced after a successful `fetch('releases.json')`.
# With JS off, a blocked fetch, or a curl, the page shows the literal — and it had
# drifted one release behind (0.3.85 while 0.3.86 was published). The same page's own
# comment records the identical drift at 0.3.69/0.3.70 ("how this page said 0.3.68 for
# a whole release"). A stranger evaluating the network is exactly who sees the stale
# text, so the check belongs to the release, not to a code review.
#
# Usage:  bash scripts/check-site-version.sh [version]
#         version defaults to the crate version in gpn-agent/Cargo.toml.
# Exit:   0 all surfaces agree, 1 a mismatch (each one printed), 2 could not fetch.
set -uo pipefail
repo="${GPN_REPO_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
site="${GPN_SITE:-https://gpncoin.ai}"

want="${1:-$(grep -m1 '^version' "$repo/gpn-agent/Cargo.toml" | grep -oE '[0-9]+\.[0-9]+\.[0-9]+')}"
[ -n "$want" ] || { echo "::error::could not determine version" >&2; exit 2; }
echo "expecting version $want"

fail=0
check() { # name expected actual
  if [ "$2" = "$3" ]; then
    printf '  OK   %-28s %s\n' "$1" "$3"
  else
    printf '  FAIL %-28s %s (expected %s)\n' "$1" "$3" "$2"
    fail=1
  fi
}

# 1. releases.json, twice ten seconds apart: a CDN edge can serve a stale manifest.
r1=$(curl -s --max-time 20 "$site/releases.json" | /usr/bin/python3 -c 'import sys,json;print(json.load(sys.stdin).get("version",""))' 2>/dev/null)
sleep 10
r2=$(curl -s --max-time 20 "$site/releases.json" | /usr/bin/python3 -c 'import sys,json;print(json.load(sys.stdin).get("version",""))' 2>/dev/null)
[ -n "$r1" ] || { echo "::error::releases.json unreachable/invalid" >&2; exit 2; }
check "releases.json (1st)" "$want" "$r1"
check "releases.json (2nd, +10s)" "$want" "$r2"

# 2. The literal on the download page (what a no-JS client / crawler reads).
lit=$(curl -s --max-time 20 "$site/download" | grep -oE 'id="current-release"[^>]*>[^<]+' | grep -oE '[0-9]+\.[0-9]+\.[0-9]+')
[ -n "$lit" ] || { echo "::error::could not find #current-release on /download" >&2; fail=1; }
[ -n "$lit" ] && check "/download fallback literal" "$want" "$lit"

# 3. docs/downloads.html stamp (release facts this page was checked against).
dl=$(curl -s --max-time 20 "$site/docs/downloads" | grep -oE 'Verified against: chain spec [0-9]+ / release [0-9]+\.[0-9]+\.[0-9]+' | grep -oE '[0-9]+\.[0-9]+\.[0-9]+$')
[ -n "$dl" ] || { echo "::error::could not find the 'Verified against' stamp on /docs/downloads" >&2; fail=1; }
[ -n "$dl" ] && check "/docs/downloads stamp" "$want" "$dl"

# 4. sitemap.xml lastmod must match git (row 392's class, one layer out): the publish
# commit itself edits /download and /docs/downloads, so a §7b regeneration done BEFORE
# that commit is stale as soon as the release ships — measured 2026-12-12: 0.3.104's
# §7b said "all 27 entries current" at 11:3x PT, then a74cfe3e edited both pages and
# www served lastmods two days older than the real edit. Checking it here makes the
# drift fail the same command that certifies the version surfaces.
if [ -f "$repo/scripts/gen-sitemap-lastmod.py" ]; then
  if /usr/bin/python3 "$repo/scripts/gen-sitemap-lastmod.py" --check >/tmp/sitemap-check.$$ 2>&1; then
    printf '  OK   %-28s %s\n' "sitemap lastmod" "current from git"
  else
    grep -E 'do not match|STALE' /tmp/sitemap-check.$$ | sed 's/^/       /' >&2
    printf '  FAIL %-28s %s\n' "sitemap lastmod" "stale — run scripts/gen-sitemap-lastmod.py (after the publish commit)"
    fail=1
  fi
  rm -f /tmp/sitemap-check.$$
fi

# 5. seeds.json must at least be live (it names no version).
if curl -sf --max-time 20 "$site/seeds.json" | grep -q '"genesis"'; then
  printf '  OK   %-28s %s\n' "/seeds.json" "live (no version field)"
else
  printf '  FAIL %-28s %s\n' "/seeds.json" "unreachable"
  fail=1
fi

[ "$fail" -eq 0 ] && echo "OK — every version-bearing surface serves $want"
exit "$fail"
