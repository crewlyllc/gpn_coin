#!/usr/bin/env python3
"""Count resolved inbound internal links per page across the built site.

Motivation (row 392, 2026-12-08): every page Google has indexed has >=8
inbound internal links; the pages stuck at "Discovered - currently not
indexed" had 2 (one nav link + one docs-index card). The measurement is the
evidence, so it lives in the repo instead of in a run's transcript.

Usage:
  scripts/internal-link-graph.py [--site website] [--min N] [--json]

Exit code 1 when any page is below --min (default 8) inbound links.
"""
import argparse
import json
import os
import re
import sys

HREF = re.compile(r'href="([^"#?]+)(?:[#?][^"]*)?"', re.I)


def page_url(rel):
    # The site serves clean URLs: docs/wallet.html -> /docs/wallet, index.html -> /
    if rel == "index.html":
        return "/"
    if rel.endswith("/index.html"):
        return "/" + rel[: -len("/index.html")] + "/" if rel != "index.html" else "/"
    if rel.endswith(".html"):
        return "/" + rel[: -len(".html")]
    return "/" + rel


def resolve(base_path, href):
    if href.startswith(("http://", "https://", "mailto:", "javascript:", "tel:")):
        if "gpncoin.ai" not in href:
            return None
        href = href.split("gpncoin.ai", 1)[1] or "/"
    if not href.startswith("/"):
        href = os.path.normpath(os.path.join(os.path.dirname(base_path), href))
        if not href.startswith("/"):
            href = "/" + href
    href = href.split("#")[0].split("?")[0]
    if href.endswith(".html"):
        href = href[: -len(".html")]
    if href.endswith("/index"):
        href = href[: -len("index")]
    return href


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--site", default="website")
    ap.add_argument("--min", type=int, default=8)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    root = args.site
    pages = {}
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if not d.startswith((".", "assets", "tests"))]
        for fn in filenames:
            if fn.endswith(".html"):
                rel = os.path.relpath(os.path.join(dirpath, fn), root).replace(os.sep, "/")
                pages[rel] = page_url(rel)

    known = set(pages.values())
    inbound = {u: set() for u in known}
    for rel, url in pages.items():
        try:
            text = open(os.path.join(root, rel), encoding="utf-8", errors="ignore").read()
        except OSError:
            continue
        for href in HREF.findall(text):
            target = resolve(url, href)
            if target is None:
                continue
            if target in known and target != url:
                inbound[target].add(url)

    rows = sorted(((len(src), dst) for dst, src in inbound.items()), key=lambda r: (r[0], r[1]))
    if args.json:
        print(json.dumps([{"url": d, "inbound": n} for n, d in rows], indent=2))
    else:
        for n, dst in rows:
            print(f"{n:4d}  {dst}")
        print(f"\n{len(rows)} pages measured; {sum(1 for n, _ in rows if n < args.min)} below {args.min} inbound")
    return 1 if any(n < args.min for n, _ in rows) else 0


if __name__ == "__main__":
    sys.exit(main())
