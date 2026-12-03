#!/usr/bin/env python3
"""pq-exposure.py — how much a chain would pay, in bytes, to move to post-quantum signatures.

This is the *measurement* half of a PQ migration audit. It answers three questions
with numbers taken from the chain itself, not from documentation:

  1. How many extrinsics per block carry a signature (i.e. how much signature
     traffic exists at all)?
  2. What would those signatures cost under ML-DSA-65 instead of the current
     64-byte sr25519 signature — in bytes per block, and as a multiple?
  3. What is the chain's average block size now, so the delta can be stated as a
     percentage rather than a scary absolute?

What it does NOT do (stated here so nobody mistakes the output for more):
  · It does not enumerate accounts and decide which have *revealed* a public key.
    That needs state/event decoding per chain (Substrate: `System::Account` plus
    extrinsic signer extraction); it is the next milestone, not this one.
  · It does not weight by value at risk. That needs balances, i.e. state reads.

The point of shipping this half first: the byte cost is the number that decides
whether a migration is feasible, and it needs no cooperation from anyone.

Usage:
    pq-exposure.py --rpc ws://127.0.0.1:9944 --blocks 200
    pq-exposure.py --rpc ... --json report.json --md report.md
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
import urllib.request

# Sizes, from the NIST standards (bytes).
SR25519_SIG = 64
SR25519_PK = 32
MLDSA65_SIG = 3309
MLDSA65_PK = 1952
SLHDSA128S_SIG = 7856  # for comparison only


class Rpc:
    def __init__(self, url: str):
        self.url = url.replace("ws://", "http://").replace("wss://", "https://")
        self.n = 0

    def __call__(self, method: str, params=None):
        self.n += 1
        body = json.dumps({"id": self.n, "jsonrpc": "2.0",
                           "method": method, "params": params or []}).encode()
        req = urllib.request.Request(self.url, data=body,
                                     headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=30) as r:
            d = json.loads(r.read())
        if "error" in d:
            raise RuntimeError(f"{method}: {d['error']}")
        return d["result"]


def hex_len(s) -> int:
    """Byte length of an extrinsic, in either encoding this node has used:
    a `0x…` hex string, or a JSON array of byte values."""
    if isinstance(s, list):
        return len(s)
    if isinstance(s, str):
        return max(0, (len(s) - 2) // 2) if s.startswith("0x") else len(s) // 2
    if isinstance(s, dict) and isinstance(s.get("bytes"), list):
        return len(s["bytes"])
    return 0


def sample(rpc: Rpc, blocks: int) -> dict:
    head = int(rpc("chain_getHeader")["number"], 16)
    first = max(1, head - blocks + 1)
    per_block = []
    total_ext = 0
    total_bytes = 0
    for h in range(first, head + 1):
        bh = rpc("chain_getBlockHash", [h])
        blk = rpc("chain_getBlock", [bh])
        if not blk:
            continue
        extrinsics = blk["block"].get("extrinsics", [])
        size = sum(hex_len(e) for e in extrinsics)
        # Every extrinsic in this chain is signed except free-entry registrations.
        # We report the raw count and treat all as "at most this many signatures".
        per_block.append({"h": h, "n": len(extrinsics), "bytes": size})
        total_ext += len(extrinsics)
        total_bytes += size
    n_blocks = len(per_block) or 1
    ext_per_block = total_ext / n_blocks
    bytes_per_block = total_bytes / n_blocks

    # Projection: replace each 64-byte signature with an ML-DSA-65 one.
    delta_sig = (MLDSA65_SIG - SR25519_SIG) * ext_per_block
    # Public keys live in state, not in the extrinsic, so they are excluded here.
    projected = bytes_per_block + delta_sig
    return {
        "head": head,
        "sampled_blocks": n_blocks,
        "extrinsics_per_block": round(ext_per_block, 2),
        "avg_block_bytes": round(bytes_per_block, 1),
        "avg_extrinsic_bytes": round(bytes_per_block / ext_per_block, 1) if ext_per_block else 0,
        "mldsa65": {
            "signature_bytes": MLDSA65_SIG,
            "added_bytes_per_block": round(delta_sig, 1),
            "projected_block_bytes": round(projected, 1),
            "block_size_multiple": round(projected / bytes_per_block, 2) if bytes_per_block else None,
        },
        "reference": {"sr25519_sig": SR25519_SIG, "sr25519_pk": SR25519_PK,
                      "mldsa65_pk": MLDSA65_PK, "slhdsa128s_sig": SLHDSA128S_SIG},
    }


def render(r: dict) -> str:
    m = r["mldsa65"]
    lines = [
        "PQ exposure — byte cost of a signature migration",
        "",
        f"  chain head                 #{r['head']}",
        f"  blocks sampled             {r['sampled_blocks']}",
        f"  extrinsics per block       {r['extrinsics_per_block']}",
        f"  average block size         {r['avg_block_bytes']:.0f} B",
        f"  average extrinsic          {r['avg_extrinsic_bytes']:.0f} B",
        "",
        "  if every signature became ML-DSA-65 (3,309 B instead of 64 B):",
        f"    added per block          +{m['added_bytes_per_block']:.0f} B",
        f"    projected block size     {m['projected_block_bytes']:.0f} B",
        f"    block size multiple      {m['block_size_multiple']}×",
        "",
        "  not measured here: accounts whose public key is already revealed,",
        "  balances at risk, and per-chain signature verification cost.",
    ]
    return "\n".join(lines)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", default="ws://127.0.0.1:9944")
    ap.add_argument("--blocks", type=int, default=200)
    ap.add_argument("--json", help="write the raw figures here")
    ap.add_argument("--md", help="write the rendered report here")
    args = ap.parse_args()

    try:
        r = sample(Rpc(args.rpc), args.blocks)
    except Exception as e:
        print(f"pq-exposure: {e}", file=sys.stderr)
        return 2

    out = render(r)
    print(out)
    if args.json:
        with open(args.json, "w") as f:
            json.dump(r, f, indent=1)
    if args.md:
        with open(args.md, "w") as f:
            f.write("```\n" + out + "\n```\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
