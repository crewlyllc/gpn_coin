#!/usr/bin/env python3
"""Seed-list parity (release checklist section 3, "Seed lists still agree").

Every place a stranger can be handed a bootnode must name the SAME seeds as
`network.json`. Drift here is invisible until someone copies a launcher and
cannot join: the 2026-11-14 access-points page shipped a 30334 port for weeks,
and on 2026-12-02 `release-windows.yml`'s inline launcher was found carrying
only the /dns4 seed while every other launcher carried /dns4 + /ip4 - i.e. a
node that could not peer at all if duckdns were down, inside the one script
that starts the Windows node at boot.

Checked files (the launchers, installers and the site's source of truth):

  network.json                          (the reference set)
  install.sh, install.ps1               (GPN_BOOTNODES defaults)
  scripts/run-windows.cmd               (bundled Windows launcher)
  scripts/gpn-autostart.sh              (systemd/autostart launcher)
  run-windows-provider.ps1              (provider launcher)
  .github/workflows/release-windows.yml (inline cmd launcher written on box 1)
  worker/worker.js                      (the site/API seed list)

Also checks the live https://gpncoin.ai/seeds.json when the network is
reachable (a mismatch there is what /access-points renders). Offline is a SKIP,
never a pass.

The live document is NOT a static copy of network.json: worker.js publishes
`multiaddrs` as the compiled-in bootnodes PLUS every live, dialable provider it
learnt from the access point (`source: "ap"`). So the live check is:
  1. every network.json seed must appear in the live `multiaddrs` (nothing lost),
  2. any extra live address must be one the document itself attributes to an
     AP-published provider row - an unexplained address is drift.
Treating the live list as an exact set makes the job red whenever the fleet has
any dialable provider at all (first seen 2026-12-03: provider 172.117.107.91
joined and the exact-match job failed while every launcher was still correct).

Pure stdlib, no deps: `python3 scripts/tests/test-seed-parity.py`.
"""

from __future__ import annotations

import json
import os
import re
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

# /dns4/host/tcp/30333/ws/p2p/<id>  and  /ip4/1.2.3.4/tcp/30333/p2p/<id>
MULTIADDR = re.compile(
    r"/(dns4|dns6|ip4|ip6)/[A-Za-z0-9\.\-:]+/tcp/\d+/(?:ws/|wss/)?p2p/[A-Za-z0-9]+"
)

FILES = [
    "install.sh",
    "install.ps1",
    "scripts/run-windows.cmd",
    "scripts/gpn-autostart.sh",
    "run-windows-provider.ps1",
    ".github/workflows/release-windows.yml",
    "worker/worker.js",
]


def norm(addr: str) -> str:
    """One canonical form: /ws/p2p/ and /wss/p2p/ are the same dial target."""
    addr = addr.strip()
    addr = addr.replace("/wss/p2p/", "/p2p/").replace("/ws/p2p/", "/p2p/")
    return addr


def extract(text: str) -> set[str]:
    out = set()
    for m in MULTIADDR.finditer(text):
        addr = m.group(0)
        # A truncated id in prose ("/ip4/23.241.109.255/tcp/30333/ws/p2p/12D3KooWAFtUNxc…")
        # is not a seed; refuse anything followed by an ellipsis.
        tail = text[m.end():m.end() + 1]
        if tail in ("\u2026", "\u202d"):
            continue
        out.add(norm(addr))
    return out


def reference() -> set[str]:
    with open(os.path.join(ROOT, "network.json"), encoding="utf-8") as fh:
        net = json.load(fh)
    seeds: set[str] = set()
    for addr in net.get("bootnodes", []):
        seeds.add(norm(addr))
    for s in net.get("bootstrap_seeds", []):
        if s.get("dns4"):
            seeds.add(norm(f"/dns4/{s['dns4']}/tcp/{s['port']}/p2p/{s['peer_id']}"))
        if s.get("ip4"):
            seeds.add(norm(f"/ip4/{s['ip4']}/tcp/{s['port']}/p2p/{s['peer_id']}"))
    return seeds


PEER = re.compile(r"/p2p/([A-Za-z0-9]+)$")


def peer_of(addr: str) -> str:
    m = PEER.search(norm(addr))
    return m.group(1) if m else ""


def live() -> tuple[set[str], set[str], set[str]] | None:
    """(dialable multiaddrs, addresses attributed to AP rows, peers of AP rows).

    The peer set matters as much as the address set: a provider that is reachable
    on both IPv4 and IPv6 publishes one row (the address the AP saw it on) while
    `multiaddrs` carries every dialable address it reported. The same peer on its
    second address is not drift - on 2026-12-04 that combination (row
    /ip4/172.117.107.91, extra /ip6/2603:8002:.../p2p/12D3KooWP1JAFq...) turned CI red
    on every SHA while every launcher and the site were correct.
    """
    try:
        req = urllib.request.Request(
            "https://gpncoin.ai/seeds.json",
            # Cloudflare 403s the default urllib UA.
            headers={"User-Agent": "gpn-seed-parity/1.0 (+https://gpncoin.ai)"},
        )
        with urllib.request.urlopen(req, timeout=15) as resp:
            doc = json.load(resp)
    except Exception as exc:  # offline / 5xx / DNS: a SKIP, not a pass
        print(f"  SKIP  live seeds.json unreachable ({type(exc).__name__}: {exc})")
        return None
    dialable = {norm(a) for a in doc.get("multiaddrs", [])}
    ap_published: set[str] = set()
    ap_peers: set[str] = set()
    for key in ("seeds", "nodes"):
        for row in doc.get(key) or []:
            if not isinstance(row, dict):
                continue
            ma = row.get("multiaddr")
            if isinstance(ma, str) and row.get("source") == "ap":
                ap_published.add(norm(ma))
            if row.get("source") == "ap":
                pid = row.get("peer_id") or (peer_of(ma) if isinstance(ma, str) else "")
                if pid:
                    ap_peers.add(pid)
    return dialable, ap_published, ap_peers


def main() -> int:
    want = reference()
    if not want:
        print("FAIL: network.json names no bootnodes - nothing to compare against")
        return 1
    print(f"reference (network.json): {len(want)} seed(s)")
    for a in sorted(want):
        print(f"        {a}")

    failures = 0
    for rel in FILES:
        path = os.path.join(ROOT, rel)
        if not os.path.exists(path):
            print(f"  FAIL  {rel}: file is missing")
            failures += 1
            continue
        with open(path, encoding="utf-8", errors="replace") as fh:
            got = extract(fh.read())
        if got == want:
            print(f"  OK    {rel} ({len(got)} seed(s))")
            continue
        failures += 1
        print(f"  FAIL  {rel}: {len(got)} seed(s)")
        for a in sorted(want - got):
            print(f"        missing: {a}")
        for a in sorted(got - want):
            print(f"        extra:   {a}")

    got_live = live()
    if got_live is not None:
        dialable, ap_published, ap_peers = got_live
        missing = want - dialable
        extra = dialable - want
        unexplained = {a for a in extra if a not in ap_published and peer_of(a) not in ap_peers}
        if missing or unexplained:
            failures += 1
            print(f"  FAIL  https://gpncoin.ai/seeds.json: {len(dialable)} dialable address(es)")
            for a in sorted(missing):
                print(f"        missing: {a}")
            for a in sorted(unexplained):
                print(f"        extra (not an AP-published provider row): {a}")
        else:
            print(
                f"  OK    https://gpncoin.ai/seeds.json ({len(dialable)} dialable, "
                f"{len(extra)} AP-published provider(s))"
            )

    print(
        f"seed parity: {'FAILED' if failures else 'PASSED'} "
        f"({len(FILES) - failures}/{len(FILES)} files match)"
    )
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
