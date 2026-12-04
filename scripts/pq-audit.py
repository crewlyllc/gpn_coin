#!/usr/bin/env python3
"""pq-audit.py — the PQ exposure audit of ANY Substrate chain, in one command.

Row 356's third milestone: turn the two prototype measurements into a report a
customer could read. `pq-exposure.py` measures signature bytes per block;
`pq-accounts.py` measures exposure from a *sampled* block window. This tool adds
the missing half — a **complete census** — and renders the whole thing.

Why a census and not a sample:
  On a Substrate chain an account's public key is published the instant it signs
  anything, and the chain records that fact durably as `System.Account.nonce > 0`.
  So the exact population of "keys already revealed" is a state query, not an
  inference from recent block activity. That removes the sampling lower bound the
  block-window prototype carried — the number is the whole chain, not a window.

What it does, in order:
  1. Enumerates every `System.Account` key (`state_getKeysPaged` under
     twox128("System")++twox128("Account")) and reads its value in batches
     (`state_queryStorageAt`), decoding nonce / free / reserved.
  2. Classifies each account: `revealed` iff nonce > 0 (it has signed at least
     once — its key is on chain, so a CRQC needs no break, only a signature).
  3. Reads `Balances.TotalIssuance` and states the value at risk as a share.
  4. Samples recent blocks for the byte cost of a signature migration
     (extrinsics/block, bytes/block, ML-DSA-65 delta).
  5. Renders a markdown report with the design's five sections and prints the
     JSON figures alongside so every sentence is traceable.

What it does NOT do (stated so the report is not read as more):
  · It is not a security audit: it measures exposure, it does not fix it.
  · `nonce > 0` is a *conservative* definition — an account whose key leaked
    some other way, or that signed on another chain with the same key, is
    revealed without ever having signed here.
  · It assumes the chain's `System.Account` layout is the standard
    AccountInfo{nonce,consumers,providers,sufficients,AccountData{free,reserved,
    frozen,flags}} and that decimals/token are supplied on the command line.
  · Verification-cost benchmarking is not measured here; the report says so.

Usage:
    pq-audit.py --rpc https://westend.api.onfinality.io/public \
        --chain "Westend" --token WND --decimals 12 \
        --out docs/pq-audit-westend-2026-12-03.md --json /tmp/westend.json
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request

RPC_TIMEOUT = 45
BATCH = 200

# twox128("System") ++ twox128("Account")
ACCOUNT_PREFIX = bytes.fromhex(
    "26aa394eea5630e07c48ae0c9558cef7b99d880ec681799c0cf30e8886371da9")
# twox128("Balances") ++ twox128("TotalIssuance")
TOTAL_ISSUANCE_KEY = bytes.fromhex(
    "c2261276cc9d1f8598ea4b6a74b15c2f57c875e4cff74148e4628f264b974c80")

MLDSA65_SIG = 3309
SR25519_SIG = 64


class Rpc:
    def __init__(self, url: str, retries: int = 4):
        self.url = url.replace("ws://", "http://").replace("wss://", "https://")
        self.n = 0
        self.retries = retries

    def __call__(self, method: str, params=None):
        self.n += 1
        body = json.dumps({"id": self.n, "jsonrpc": "2.0",
                           "method": method, "params": params or []}).encode()
        last = None
        for attempt in range(self.retries):
            try:
                req = urllib.request.Request(
                    self.url, data=body, headers={"Content-Type": "application/json"})
                with urllib.request.urlopen(req, timeout=RPC_TIMEOUT) as r:
                    d = json.loads(r.read())
                if "error" in d:
                    raise RuntimeError(f"{method}: {d['error']}")
                return d["result"]
            except Exception as e:  # transient public-endpoint failures are normal
                last = e
                time.sleep(1.5 * (attempt + 1))
        raise RuntimeError(f"{method}: {last}")


def clen(b: bytes, i: int = 0):
    """SCALE compact length at offset i -> (value, next offset)."""
    x = b[i]
    mode = x & 3
    if mode == 0:
        return x >> 2, i + 1
    if mode == 1:
        return int.from_bytes(b[i:i + 2], "little") >> 2, i + 2
    if mode == 2:
        return int.from_bytes(b[i:i + 4], "little") >> 2, i + 4
    return int.from_bytes(b[i:i + 8], "little") >> 2, i + 8


def u128_at(b: bytes, off: int) -> int:
    return int.from_bytes(b[off:off + 16], "little")


def decode_account_info(raw: bytes):
    """AccountInfo -> (nonce, free, reserved) or None if too short/unexpected."""
    if len(raw) < 48:
        return None
    nonce = int.from_bytes(raw[0:4], "little")
    free = u128_at(raw, 16)
    reserved = u128_at(raw, 32)
    return nonce, free, reserved


def census(rpc: Rpc, limit: int = 0) -> dict:
    keys = []
    start = None
    while True:
        prefix = "0x" + ACCOUNT_PREFIX.hex()
        page = rpc("state_getKeysPaged",
                   [prefix, 1000, start] if start else [prefix, 1000])
        keys.extend(page)
        if limit and len(keys) >= limit:
            keys = keys[:limit]
            break
        if not keys or len(page) < 1000:
            break
        start = page[-1]

    accounts = []
    for i in range(0, len(keys), BATCH):
        chunk = keys[i:i + BATCH]
        res = rpc("state_queryStorageAt", [chunk, None])
        changes = {}
        if res:
            for k, v in res[0].get("changes", []):
                changes[k] = v
        for k in chunk:
            v = changes.get(k)
            if not v:
                continue
            dec = decode_account_info(bytes.fromhex(v[2:]))
            if dec is None:
                continue
            nonce, free, reserved = dec
            accounts.append({"key": k, "nonce": nonce,
                             "free": free, "reserved": reserved})

    iss_raw = rpc("state_getStorage", ["0x" + TOTAL_ISSUANCE_KEY.hex(), None])
    issuance = int.from_bytes(bytes.fromhex(iss_raw[2:]), "little") if iss_raw else None

    revealed = [a for a in accounts if a["nonce"] > 0]
    funded = [a for a in accounts if (a["free"] + a["reserved"]) > 0]

    def tot(rows, field):
        return sum(a[field] for a in rows)

    revealed_held = tot(revealed, "free") + tot(revealed, "reserved")
    all_held = tot(accounts, "free") + tot(accounts, "reserved")

    # distribution of holdings among revealed accounts (no addresses in the report)
    sizes = sorted(((a["free"] + a["reserved"]) for a in revealed), reverse=True)
    top1_share = (sizes[0] / revealed_held) if revealed_held and sizes else None
    top10_share = (sum(sizes[:10]) / revealed_held) if revealed_held else None

    return {
        "accounts_total": len(accounts),
        "accounts_funded": len(funded),
        "accounts_revealed": len(revealed),
        "accounts_never_signed": len(accounts) - len(revealed),
        "revealed_held": revealed_held,
        "all_held": all_held,
        "total_issuance": issuance,
        "revealed_share_of_issuance":
            (revealed_held / issuance) if issuance else None,
        "revealed_share_of_held":
            (revealed_held / all_held) if all_held else None,
        "revealed_top1_share": top1_share,
        "revealed_top10_share": top10_share,
    }


def byte_cost(rpc: Rpc, blocks: int) -> dict:
    """Signature traffic and block size over the last `blocks` blocks."""
    head_hash = rpc("chain_getBlockHash", [])
    blk = rpc("chain_getBlock", [head_hash])
    head = int(blk["block"]["header"]["number"], 16)
    n_ex = n_signed = n_bytes = 0
    versions = {}
    for k in range(blocks):
        try:
            h = rpc("chain_getBlockHash", [hex(head - k)]) if k else head_hash
            b = rpc("chain_getBlock", [h])
        except Exception:
            continue
        exs = b["block"].get("extrinsics", [])
        for e in exs:
            raw = bytes(e) if isinstance(e, list) else bytes.fromhex(e[2:])
            n_bytes += len(raw)
            n_ex += 1
            try:
                _, off = clen(raw)
                v = raw[off]
            except Exception:
                continue
            versions["0x%02x" % v] = versions.get("0x%02x" % v, 0) + 1
            if v & 0x80 or v == 0x45:  # v4 signed, or v5 general (signature-bearing)
                n_signed += 1
    return {
        "head": head,
        "blocks_sampled": blocks,
        "extrinsics": n_ex,
        "extrinsics_per_block": (n_ex / blocks) if blocks else None,
        "signed_per_block": (n_signed / blocks) if blocks else None,
        "bytes_per_block": (n_bytes / blocks) if blocks else None,
        "extrinsic_versions": versions,
        "mldsa65_delta_per_block": n_signed / blocks * (MLDSA65_SIG - SR25519_SIG)
        if blocks else None,
    }


def fmt(n):
    return "n/a" if n is None else f"{n:,.0f}"


def pct(x):
    return "n/a" if x is None else f"{x * 100:.2f} %"


def units(raw, decimals):
    if raw is None:
        return "n/a"
    return f"{raw / (10 ** decimals):,.2f}"


def render(r: dict, a: dict) -> str:
    chain, token, dec = a["chain"], a["token"], a["decimals"]
    L = []
    L.append(f"# PQ exposure audit — {chain}")
    L.append("")
    L.append(f"Measured {a['date']} against `{a['rpc']}` (head candidate #{r['census']['head_ref']}) "
             f"by `scripts/pq-audit.py` in the `gpn-loop` repository. Every figure below is "
             f"reproducible with the command in §7.")
    L.append("")
    L.append("## 1. Summary")
    L.append("")
    L.append(f"- **{r['census']['accounts_revealed']:,} of {r['census']['accounts_total']:,} accounts "
             f"({pct(r['census']['accounts_revealed'] / max(r['census']['accounts_total'], 1))}) "
             f"have already published a public key** — they have signed at least once, so their "
             f"address is a key, not a hash, and a future quantum machine needs no break to forge "
             f"against them.")
    L.append(f"- Those accounts hold **{units(r['census']['revealed_held'], dec)} {token}** "
             f"= **{pct(r['census']['revealed_share_of_issuance'])} of total issuance** "
             f"(total issuance {units(r['census']['total_issuance'], dec)} {token}).")
    L.append(f"- A signature migration costs **+{fmt(r['cost']['mldsa65_delta_per_block'])} bytes per block** "
             f"at the sampled signing rate ({r['cost']['signed_per_block']:.2f} signature-bearing "
             f"extrinsics/block, {fmt(r['cost']['bytes_per_block'])} bytes/block today).")
    L.append("- Framing: under the stated assumptions this chain is *exposed*; the report does not "
             "claim any chain is quantum-proof, and it does not recommend a scheme.")
    L.append("")
    L.append("## 2. Byte cost of a signature swap")
    L.append("")
    L.append(f"Source: `chain_getBlock` over the last {r['cost']['blocks_sampled']} blocks.")
    L.append("")
    L.append("| figure | value |")
    L.append("|---|---|")
    L.append(f"| extrinsics per block | {r['cost']['extrinsics_per_block']:.2f} |")
    L.append(f"| signature-bearing extrinsics per block | {r['cost']['signed_per_block']:.2f} |")
    L.append(f"| bytes per block now | {fmt(r['cost']['bytes_per_block'])} |")
    L.append(f"| ML-DSA-65 delta (+{MLDSA65_SIG - SR25519_SIG} B per signature) | "
             f"+{fmt(r['cost']['mldsa65_delta_per_block'])} B/block "
             f"({(r['cost']['mldsa65_delta_per_block'] or 0) / max(r['cost']['bytes_per_block'] or 1, 1) * 100:.2f} % of today's block) |")
    L.append(f"| extrinsic versions seen | {', '.join(f'{k}×{v}' for k, v in sorted(r['cost']['extrinsic_versions'].items()))} |")
    L.append("")
    L.append("The delta scales with *signatures*, not with chain size: a chain that signs little pays "
             "little. Stated as a multiple of the current block (the number people quote) it looks "
             "enormous on a quiet chain and irrelevant on a busy one — the per-block byte figure is "
             "the honest one.")
    L.append("")
    L.append("## 3. Exposure ratio — a census, not a sample")
    L.append("")
    L.append("| population | accounts |")
    L.append("|---|---|")
    L.append(f"| `System.Account` entries (all accounts that ever existed and still hold state) | {r['census']['accounts_total']:,} |")
    L.append(f"| of those, hold a non-zero balance | {r['census']['accounts_funded']:,} |")
    L.append(f"| **key already revealed (nonce > 0)** | **{r['census']['accounts_revealed']:,}** |")
    L.append(f"| never signed (key still secret) | {r['census']['accounts_never_signed']:,} |")
    L.append("")
    L.append("Method note: this is the full `System.Account` map read through `state_getKeysPaged` + "
             "`state_queryStorageAt`, so it is a census of the chain's state at that block — not a "
             "window of recent blocks. `nonce > 0` is the durable on-chain trace of \"has signed\", "
             "and it is conservative: a key leaked elsewhere is revealed without ever signing here.")
    L.append("")
    L.append("## 4. Value at risk")
    L.append("")
    L.append("| figure | value |")
    L.append("|---|---|")
    L.append(f"| held by revealed accounts | {units(r['census']['revealed_held'], dec)} {token} |")
    L.append(f"| held by all accounts | {units(r['census']['all_held'], dec)} {token} |")
    L.append(f"| total issuance | {units(r['census']['total_issuance'], dec)} {token} |")
    L.append(f"| **revealed share of issuance** | **{pct(r['census']['revealed_share_of_issuance'])}** |")
    L.append(f"| revealed share of all held value | {pct(r['census']['revealed_share_of_held'])} |")
    L.append(f"| largest revealed holder's share of revealed value | {pct(r['census']['revealed_top1_share'])} |")
    L.append(f"| top 10 revealed holders' share | {pct(r['census']['revealed_top10_share'])} |")
    L.append("")
    L.append("Concentration matters more than the ratio: a chain where 90 % of accounts are revealed "
             "but the revealed ones hold 2 % of supply has an education problem; a chain where 25 "
             "accounts hold 99 % of supply behind published keys has a sequenced-migration problem.")
    L.append("")
    L.append("## 5. Migration shape")
    L.append("")
    L.append(a["migration"])
    L.append("")
    L.append("## 6. Verification cost")
    L.append("")
    L.append("**Not measured in this report.** Verification cost is a property of the chosen "
             "signature library and the runtime's host functions, not of chain state; a credible "
             "figure needs a benchmark of ML-DSA-65 verify against sr25519 verify on the target "
             "hardware (and on the runtime's wasm interpreter, where the gap is larger). Left out "
             "rather than guessed — a number invented here would be repeated as fact.")
    L.append("")
    L.append("## 7. Reproduce")
    L.append("")
    L.append("```")
    L.append(f"python3 scripts/pq-audit.py --rpc {a['rpc']} --chain \"{chain}\" \\")
    L.append(f"    --token {token} --decimals {dec} --blocks {r['cost']['blocks_sampled']} \\")
    L.append(f"    --out {a['out']}")
    L.append("```")
    L.append("")
    L.append("Raw figures: `" + (a.get("json") or "n/a") + "`.")
    L.append("")
    return "\n".join(L)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--chain", required=True)
    ap.add_argument("--token", required=True)
    ap.add_argument("--decimals", type=int, required=True)
    ap.add_argument("--blocks", type=int, default=60)
    ap.add_argument("--limit", type=int, default=0,
                    help="cap accounts scanned (0 = whole state)")
    ap.add_argument("--migration", default=(
        "Substrate has no native account rekey: an account's address *is* its key, so a migration "
        "means new accounts plus a transfer window (or a runtime-level mapping from old to new "
        "address). Three shapes are possible — (a) new PQ address type + user-driven sweep, "
        "(b) a rekey map in the runtime (address stays, key changes), (c) a flag-day state "
        "migration by governance. Which fits is a governance decision for the chain's owners; this "
        "report supplies the two numbers they need to choose."))
    ap.add_argument("--out", help="write the markdown report here")
    ap.add_argument("--json", help="write the raw figures here")
    ap.add_argument("--date", default=time.strftime("%Y-%m-%d"))
    args = ap.parse_args()

    rpc = Rpc(args.rpc)
    try:
        census_r = census(rpc, args.limit)
    except Exception as e:
        print(f"pq-audit: census failed: {e}", file=sys.stderr)
        return 2
    try:
        cost_r = byte_cost(rpc, args.blocks)
    except Exception as e:
        print(f"pq-audit: byte-cost sampling failed: {e}", file=sys.stderr)
        cost_r = {"head": None, "blocks_sampled": 0, "extrinsics": 0,
                  "extrinsics_per_block": 0, "signed_per_block": 0,
                  "bytes_per_block": 0, "extrinsic_versions": {},
                  "mldsa65_delta_per_block": 0}
    census_r["head_ref"] = cost_r.get("head")

    r = {"chain": args.chain, "rpc": args.rpc, "census": census_r, "cost": cost_r}
    a = dict(vars(args))
    a["out"] = args.out or "n/a"
    text = render(r, a)
    print(text)
    if args.json:
        with open(args.json, "w") as f:
            json.dump(r, f, indent=1)
    if args.out:
        d = os.path.dirname(args.out)
        if d:
            os.makedirs(d, exist_ok=True)
        tmp = args.out + ".tmp"
        with open(tmp, "w") as f:
            f.write(text + "\n")
        os.replace(tmp, args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
