#!/usr/bin/env python3
"""Set every <lastmod> in website/sitemap.xml from the git history (row 392).

Why: lastmod is a re-crawl hint, and a hand-maintained one goes stale the moment
a page changes.  Measured 2026-12-08: five docs pages were edited that day
(commit d0cda696, "row 392: internal-link fix") while the sitemap still said
2026-11-24 -- which tells Google "nothing changed here", the exact wrong signal
for pages stuck in "Discovered - currently not indexed".

The date written is the committer date of the newest commit that touched the
page's file.  A URL's file is resolved the same way the Workers/static host
resolves it: `/` -> index.html, `/x` -> x.html, `/x/` -> x/index.html.

Usage:
  scripts/gen-sitemap-lastmod.py            # rewrite in place, print the changes
  scripts/gen-sitemap-lastmod.py --check    # exit 1 if any lastmod is stale
"""
import argparse
import os
import re
import subprocess
import sys

REPO = os.environ.get("GPN_REPO") or os.path.dirname(
    os.path.dirname(os.path.abspath(__file__)))
SITEMAP = os.path.join(REPO, "website", "sitemap.xml")
SITE = "https://gpncoin.ai"


def resolve(path):
    """'/docs/wallet' -> website/docs/wallet.html (or .../wallet/index.html)."""
    rel = path.lstrip("/")
    base = os.path.join(REPO, "website")
    if rel == "":
        return os.path.join(base, "index.html")
    if rel.endswith("/"):
        return os.path.join(base, rel, "index.html")
    for cand in (rel + ".html", os.path.join(rel, "index.html")):
        full = os.path.join(base, cand)
        if os.path.exists(full):
            return full
    return None


def last_commit_date(full):
    out = subprocess.run(
        ["git", "-C", REPO, "log", "-1", "--format=%cs", "--", full],
        capture_output=True, text=True, check=True,
    ).stdout.strip()
    if not out:
        raise SystemExit("no git history for %s" % full)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true",
                    help="report staleness and exit 1 instead of rewriting")
    args = ap.parse_args()

    with open(SITEMAP, encoding="utf-8") as fh:
        text = fh.read()

    changes, stale = [], []
    block = re.compile(r"(<loc>)(?P<loc>[^<]+)(</loc>\s*<lastmod>)(?P<date>[^<]+)(</lastmod>)")

    def fix(m):
        loc = m.group("loc")
        if not loc.startswith(SITE):
            return m.group(0)
        full = resolve(loc[len(SITE):] or "/")
        if full is None:
            return m.group(0)
        want = last_commit_date(full)
        if want != m.group("date"):
            stale.append((loc, m.group("date"), want))
            changes.append((loc, m.group("date"), want))
        return m.group(1) + loc + m.group(3) + want + m.group(5)

    new = block.sub(fix, text)

    for loc, old, want in changes:
        print("%-52s %s -> %s" % (loc, old, want))
    if not changes:
        print("sitemap lastmod: all %d entries current" %
              len(block.findall(new)))
        return 0
    if args.check:
        print("\nSTALE: %d lastmod(s) do not match the git history" % len(stale))
        return 1
    with open(SITEMAP, "w", encoding="utf-8") as fh:
        fh.write(new)
    print("\nupdated %d lastmod(s) in %s" % (len(changes), SITEMAP))
    return 0


if __name__ == "__main__":
    sys.exit(main())
