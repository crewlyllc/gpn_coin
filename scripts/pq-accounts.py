#!/usr/bin/env python3
"""pq-accounts.py — which accounts have already published their public key, and what they hold.

The second milestone of the PQ exposure audit (row 356). `pq-exposure.py` measures the
*byte* cost of a signature migration; this measures the *exposure*: an account's
public key becomes public the first time it signs anything, so on a Substrate chain
every account that has ever submitted an extrinsic is already forgable against by a
future CRQC — its funds are not protected by the hash, only by the signature scheme.

What it does:
  1. Samples the last N blocks and extracts the signer of every signed extrinsic.
     For a v4 signed extrinsic the layout is: [0x80|version][MultiAddress][signature]…
     with MultiAddress::Id = 0x00 followed by the 32-byte AccountId32 — which on this
     chain IS the sr25519 public key (measured: row 356 / commit f5dd3d85).
  2. Reads System::Account for each distinct signer and decodes AccountData
     (free, reserved) from AccountInfo.
  3. Reports: distinct signers seen, their combined balance, and that sum as a share
     of total issuance.

What it does NOT do (stated so the output is not mistaken for more):
  · It does not enumerate *every* account in state. state_getKeysPaged over
    System.Account would list accounts that have never signed (their key may still be
    secret); the exposure question is about keys already revealed, so signers are the
    right population for the first pass.
  · It does not value the exposure in money, only in units of the chain's own token.
  · Sampling N blocks only sees signers active in that window; the sampled share of
    issuance is a lower bound on what a full history scan would find.

Usage:
    pq-accounts.py --rpc ws://127.0.0.1:9944 --blocks 500
    pq-accounts.py --blocks 500 --json out.json --md out.md
"""
from __future__ import annotations

import argparse
import hashlib
import json
import sys
import urllib.request

RPC_TIMEOUT = 30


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
        with urllib.request.urlopen(req, timeout=RPC_TIMEOUT) as r:
            d = json.loads(r.read())
        if "error" in d:
            raise RuntimeError(f"{method}: {d['error']}")
        return d["result"]


def twox128(s: str) -> bytes:
    """xxhash64 with seeds 0 and 1 — Substrate's twox_128 for storage prefixes.
    Implemented here so the script has no external dependency."""
    return xxhash64(s.encode(), 0) + xxhash64(s.encode(), 1)


def xxhash64(data: bytes, seed: int) -> bytes:
    P1, P2, P3, P4, P5 = (11400714785074694791, 14029467366897019727, 1609587929392839161,
                          9650029242287828579, 2870177450012600261)
    M = (1 << 64) - 1

    def rotl(x, r):
        return ((x << r) | (x >> (64 - r))) & M

    n = len(data)
    i = 0
    if n >= 32:
        v1 = (seed + P1 + P2) & M
        v2 = (seed + P2) & M
        v3 = seed
        v4 = (seed - P1) & M
        while i <= n - 32:
            for v in ("v1", "v2", "v3", "v4"):
                pass
            v1 = (rotl((v1 + int.from_bytes(data[i:i + 8], "little") * P2) & M, 31) * P1) & M
            v2 = (rotl((v2 + int.from_bytes(data[i + 8:i + 16], "little") * P2) & M, 31) * P1) & M
            v3 = (rotl((v3 + int.from_bytes(data[i + 16:i + 24], "little") * P2) & M, 31) * P1) & M
            v4 = (rotl((v4 + int.from_bytes(data[i + 24:i + 32], "little") * P2) & M, 31) * P1) & M
            i += 32
        h = (rotl(v1, 1) + rotl(v2, 7) + rotl(v3, 12) + rotl(v4, 18)) & M
        for v in (v1, v2, v3, v4):
            h ^= (rotl((v * P2) & M, 31) * P1) & M
            h = (h * P1 + P4) & M
    else:
        h = (seed + P5) & M
    h = (h + n) & M
    while i <= n - 8:
        k = (rotl((int.from_bytes(data[i:i + 8], "little") * P2) & M, 31) * P1) & M
        h ^= k
        h = (rotl(h, 27) * P1 + P4) & M
        i += 8
    if i <= n - 4:
        h ^= (int.from_bytes(data[i:i + 4], "little") * P1) & M
        h = (rotl(h, 23) * P2 + P3) & M
        i += 4
    while i < n:
        h ^= (data[i] * P5) & M
        h = (rotl(h, 11) * P1) & M
        i += 1
    h ^= h >> 33
    h = (h * P2) & M
    h ^= h >> 29
    h = (h * P3) & M
    h ^= h >> 32
    return h.to_bytes(8, "little")


def blake2_128_concat(b: bytes) -> bytes:
    return hashlib.blake2b(b, digest_size=16).digest() + b


def account_key(account: bytes) -> str:
    return "0x" + (twox128("System") + twox128("Account") + blake2_128_concat(account)).hex()


def total_issuance_key() -> str:
    return "0x" + (twox128("Balances") + twox128("TotalIssuance")).hex()


def extrinsic_bytes(e) -> bytes:
    if isinstance(e, list):
        return bytes(e)
    if isinstance(e, str):
        return bytes.fromhex(e[2:] if e.startswith("0x") else e)
    if isinstance(e, dict) and isinstance(e.get("bytes"), list):
        return bytes(e["bytes"])
    return b""


def compact_len(b: bytes, off: int = 0):
    """Decode a SCALE compact integer; return (value, bytes_consumed)."""
    if off >= len(b):
        return None, 0
    mode = b[off] & 0b11
    if mode == 0:
        return b[off] >> 2, 1
    if mode == 1:
        if off + 2 > len(b):
            return None, 0
        return (int.from_bytes(b[off:off + 2], "little") >> 2), 2
    if mode == 2:
        if off + 4 > len(b):
            return None, 0
        return (int.from_bytes(b[off:off + 4], "little") >> 2), 4
    if off + 8 > len(b):
        return None, 0
    return (int.from_bytes(b[off:off + 8], "little") >> 2), 8


SCHEME_NAMES = {0: "ed25519", 1: "sr25519", 2: "ecdsa", 3: "mldsa65"}


def authorised_keys_key(account: bytes) -> str:
    """Storage key of PqAccounts::AuthorisedKeys(account) (row 429 rekey map)."""
    return "0x" + (twox128("PqAccounts") + twox128("AuthorisedKeys")
                   + blake2_128_concat(account)).hex()


def has_authorised_pq_key(rpc, account: bytes) -> bool:
    return bool(rpc("state_getStorage", [authorised_keys_key(account), None]))


def signed_scheme_candidates(e: bytes):
    """(AccountId32, scheme-name) candidates of a signed extrinsic.

    Same two address layouts as `signer_candidates`, plus the scheme byte that
    follows the address: Substrate's MultiSignature enum tag (0 ed25519, 1
    sr25519, 2 ecdsa, 3 MlDsa65). The caller resolves the account against
    System::Account, so a wrong layout guess is discarded.
    """
    n, used = compact_len(e, 0)
    if not used or n is None or used + 1 >= len(e):
        return []
    if not (e[used] & 0x80):        # unsigned extrinsic (inherent) — no signer
        return []
    start = used + 1
    out = []
    if len(e) >= start + 33:        # bare AccountId32 + scheme tag
        out.append((e[start:start + 32], SCHEME_NAMES.get(e[start + 32], f"0x{e[start + 32]:02x}")))
    if len(e) >= start + 34 and e[start] == 0x00:  # MultiAddress::Id + scheme tag
        out.append((e[start + 1:start + 33], SCHEME_NAMES.get(e[start + 33], f"0x{e[start + 33]:02x}")))
    return out

def signer_candidates(e: bytes):
    """AccountId32 candidates of a signed extrinsic.

    Layout is [compact len][version byte][address][signature]…, and the address type
    differs between runtime generations: this chain uses a bare AccountId32, while
    polkadot-sdk 1.x uses MultiAddress (0x00 + 32 B Id). Both are emitted here; the
    caller validates each candidate against System::Account, so a wrong guess is
    discarded rather than reported as a signer.
    """
    n, used = compact_len(e, 0)
    if not used or n is None or used + 1 >= len(e):
        return []
    if not (e[used] & 0x80):        # unsigned extrinsic (inherent) — no signer
        return []
    start = used + 1
    out = []
    if len(e) >= start + 32:        # bare AccountId32
        out.append(e[start:start + 32])
    if len(e) >= start + 33 and e[start] == 0x00:  # MultiAddress::Id
        out.append(e[start + 1:start + 33])
    return out


def u128_at(b: bytes, off: int):
    return int.from_bytes(b[off:off + 16], "little") if len(b) >= off + 16 else None


def scan(rpc: Rpc, blocks: int) -> dict:
    head = int(rpc("chain_getHeader")["number"], 16)
    first = max(1, head - blocks + 1)
    signers = {}
    schemes = {}
    signed_ext = 0
    unresolved = 0
    seen_blocks = 0
    seen_ext = 0
    for h in range(first, head + 1):
        bh = rpc("chain_getBlockHash", [h])
        if not bh:
            continue
        blk = rpc("chain_getBlock", [bh])
        if not blk:
            continue
        seen_blocks += 1
        for e in blk["block"].get("extrinsics", []):
            seen_ext += 1
            cands = signed_scheme_candidates(extrinsic_bytes(e))
            if not cands:
                continue
            signed_ext += 1
            acct = None
            scheme = None
            for c, sc in cands:
                if rpc("state_getStorage", [account_key(c), None]):
                    acct, scheme = c, sc
                    break
            if acct is None:
                unresolved += 1
                continue
            signers[acct] = signers.get(acct, 0) + 1
            if scheme:
                schemes.setdefault(acct, set()).add(scheme)

    rows = []
    total_free = 0
    total_reserved = 0
    for acct, n in sorted(signers.items(), key=lambda kv: -kv[1]):
        raw = rpc("state_getStorage", [account_key(acct), None])
        free = reserved = 0
        if raw:
            st = bytes.fromhex(raw[2:])
            # AccountInfo: nonce u32, consumers u32, providers u32, sufficients u32,
            # then AccountData { free u128, reserved u128, frozen/flags u128 }
            free = u128_at(st, 16) or 0
            reserved = u128_at(st, 32) or 0
        total_free += free
        total_reserved += reserved
        rows.append({"account": "0x" + acct.hex(), "extrinsics": n,
                     "free": free, "reserved": reserved,
                     "schemes": sorted(schemes.get(acct, set())),
                     "pq_key_authorised": has_authorised_pq_key(rpc, acct)})

    ti_raw = rpc("state_getStorage", [total_issuance_key(), None])
    issuance = int.from_bytes(bytes.fromhex(ti_raw[2:]), "little") if ti_raw else None
    held = total_free + total_reserved
    return {
        "head": head,
        "blocks_sampled": seen_blocks,
        "extrinsics_seen": seen_ext,
        "signed_extrinsics": signed_ext,
        "unresolved_signers": unresolved,
        "distinct_signers": len(rows),
        "total_free": total_free,
        "total_reserved": total_reserved,
        "revealed_held": held,
        "total_issuance": issuance,
        "share_of_issuance": (held / issuance) if issuance else None,
        "signers_with_authorised_pq_key": sum(1 for r in rows if r["pq_key_authorised"]),
        "signers_signing_mldsa": sum(1 for r in rows if "mldsa65" in r["schemes"]),
        "signers_still_signing_sr25519": sum(1 for r in rows if "sr25519" in r["schemes"]),
        "accounts": rows,
    }


def render(r: dict) -> str:
    share = "n/a" if r["share_of_issuance"] is None else f"{r['share_of_issuance'] * 100:.2f} %"
    lines = [
        "PQ exposure — accounts whose public key is already revealed",
        "",
        f"  chain head                 #{r['head']}",
        f"  blocks sampled             {r['blocks_sampled']}",
        f"  extrinsics seen            {r['extrinsics_seen']}",
        f"  signed extrinsics          {r['signed_extrinsics']}",
        f"  unresolved signs           {r['unresolved_signers']}",
        f"  distinct signers           {r['distinct_signers']}",
        f"  signers with authorised PQ key  {r.get('signers_with_authorised_pq_key', 0)}",
        f"  signers signing ML-DSA     {r.get('signers_signing_mldsa', 0)}",
        f"  signers still signing sr25519  {r.get('signers_still_signing_sr25519', 0)}",
        "",
        "  held by those signers:",
        f"    free                     {r['total_free']}",
        f"    reserved                 {r['total_reserved']}",
        f"    total                    {r['revealed_held']}",
        f"  total issuance             {r['total_issuance']}",
        f"  revealed share             {share}",
        "",
        "  lower bound: a full history scan finds every signer ever, this samples a window.",
        "  'unresolved' counts signed extrinsics whose address did not match any",
        "  System::Account entry — a decoder gap, not an absence of exposure.",
    ]
    return "\n".join(lines)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", default="ws://127.0.0.1:9944")
    ap.add_argument("--blocks", type=int, default=500)
    ap.add_argument("--json", help="write the raw figures here")
    ap.add_argument("--md", help="write the rendered report here")
    args = ap.parse_args()
    try:
        r = scan(Rpc(args.rpc), args.blocks)
    except Exception as e:
        print(f"pq-accounts: {e}", file=sys.stderr)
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
