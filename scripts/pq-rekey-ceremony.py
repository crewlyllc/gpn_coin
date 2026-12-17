#!/usr/bin/env python3
"""pq-rekey-ceremony.py — rekey accounts to ML-DSA-65 via PqAccounts::authorise_pq_key.

Row 429 (owner 2026-12-15: rekey EVERY account to ML-DSA, exposed first). The
runtime half is live on testnet since spec 56 (`pallet-gpn-pq-accounts`,
`AuthorisedKeys: AccountId -> {sch, slt, pk}`). This script is the ceremony:

  1. read a manifest of accounts we hold keys for (label, secret, expected address),
  2. for each: reuse or generate a PQ keystore (`gpn_wallet pq-keygen`),
  3. if the account is not yet authorised on chain: sign + submit
     `PqAccounts::authorise_pq_key(sch, slt, pk)` with the account's current
     sr25519 key (`gpn_wallet pq-authorise`),
  4. poll the chain until `AuthorisedKeys(account)` holds a key whose derived PQ
     address equals this keystore's address (proves the right key was stored),
  5. write a before/after map (JSON + markdown) with the extrinsic hash and the
     account's balance before/after.

It never overwrites an existing different authorised key: if the on-chain key is
not this keystore's key the account is reported as `conflict` and left alone.

Manifest format — TSV, one account per line, '#' comments and blank lines ignored:
    label<TAB>secret<TAB>expected_ss58
`secret` is anything `gpn_wallet address` accepts (a mnemonic phrase or `//URI`);
`expected_ss58` is optional and, when present, the derived address must match or
the row is refused (guards against a wrong manifest line).

Usage:
    pq-rekey-ceremony.py --manifest ~/.gpn/pq-rekey-manifest.tsv \
        --pq-dir ~/.gpn/pq-keys-20261216 --report docs/pq-rekey-2026-12-16.json
    pq-rekey-ceremony.py --self-test
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import time
import urllib.request

RPC_TIMEOUT = 30
WALLET = os.path.expanduser("~/.local/bin/gpn_wallet")
DERIVATION_DOMAIN = b"PQA"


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


# ── storage key derivation (no external deps; same helpers as pq-accounts.py) ──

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


def twox128(s: str) -> bytes:
    return xxhash64(s.encode(), 0) + xxhash64(s.encode(), 1)


def blake2_128_concat(b: bytes) -> bytes:
    return hashlib.blake2b(b, digest_size=16).digest() + b


def authorised_keys_key(account: bytes) -> str:
    """Storage key of PqAccounts::AuthorisedKeys(account)."""
    return "0x" + (twox128("PqAccounts") + twox128("AuthorisedKeys")
                   + blake2_128_concat(account)).hex()


def pq_account_id(sch: int, slt: int, pk: bytes) -> bytes:
    return hashlib.blake2b(DERIVATION_DOMAIN + bytes([sch, slt]) + pk,
                           digest_size=32).digest()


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


def decode_pq_public_key(raw: bytes):
    """Decode `PqPublicKey { sch: u8, slt: u8, pk: BoundedVec<u8, 4096> }`."""
    if len(raw) < 3:
        raise ValueError("stored PqPublicKey is too short")
    sch, slt = raw[0], raw[1]
    n, used = compact_len(raw, 2)
    if n is None or 2 + used + n > len(raw):
        raise ValueError(f"stored PqPublicKey length {n} does not fit ({len(raw)} bytes)")
    pk = raw[2 + used:2 + used + n]
    return {"sch": sch, "slt": slt, "pk_len": n, "pk_hex": pk.hex(),
            "account_hex": pq_account_id(sch, slt, pk).hex()}


# ── ss58 ─────────────────────────────────────────────────────────────────────

B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58decode(s: str) -> bytes:
    n = 0
    for c in s:
        n = n * 58 + B58.index(c)
    b = n.to_bytes((n.bit_length() + 7) // 8, "big") if n else b""
    pad = len(s) - len(s.lstrip("1"))
    return b"\0" * pad + b


def ss58_to_account(ss58: str) -> bytes:
    raw = b58decode(ss58)
    # 1-byte prefix (42) + 32-byte account + 2-byte checksum
    return raw[1:33]


def run(cmd, check=True):
    p = subprocess.run(cmd, capture_output=True, text=True)
    if check and p.returncode != 0:
        raise RuntimeError(f"{' '.join(cmd[:2])} failed (rc {p.returncode}): "
                           f"{(p.stderr or p.stdout).strip()[:400]}")
    return p


def reader(rpc: Rpc, account_ss58: str):
    raw = rpc("state_getStorage", [authorised_keys_key(ss58_to_account(account_ss58)), None])
    if not raw:
        return None
    return decode_pq_public_key(bytes.fromhex(raw[2:]))


def account_balance(rpc: Rpc, account_ss58: str):
    acct = ss58_to_account(account_ss58)
    key = "0x" + (twox128("System") + twox128("Account")
                  + blake2_128_concat(acct)).hex()
    raw = rpc("state_getStorage", [key, None])
    if not raw:
        return {"nonce": 0, "free": 0}
    st = bytes.fromhex(raw[2:])
    nonce = int.from_bytes(st[0:4], "little")
    free = int.from_bytes(st[16:32], "little") if len(st) >= 32 else 0
    return {"nonce": nonce, "free": free}


def load_manifest(path: str):
    rows = []
    with open(path) as f:
        for ln, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) < 2:
                raise ValueError(f"{path}:{ln}: need label<TAB>secret[<TAB>expected_ss58]")
            rows.append({
                "label": parts[0].strip(),
                "secret": parts[1],
                "expected": parts[2].strip() if len(parts) > 2 else "",
            })
    return rows


def derive_account(wallet: str, secret: str) -> str:
    p = run([wallet, "address", secret])
    lines = [l.strip() for l in p.stdout.splitlines() if l.strip()]
    for l in lines:
        if l.startswith("5") and 40 <= len(l) <= 60:
            return l
    raise RuntimeError(f"gpn_wallet address printed no ss58: {p.stdout!r}")


def ensure_pq_keystore(wallet: str, pq_path: str):
    if not os.path.exists(pq_path):
        os.makedirs(os.path.dirname(pq_path) or ".", exist_ok=True)
        p = run([wallet, "pq-keygen", "--out", pq_path])
        try:
            os.chmod(pq_path, 0o600)
        except OSError:
            pass
        return False, p.stdout.strip()
    return True, ""


def pq_address_of(wallet: str, pq_path: str) -> str:
    p = run([wallet, "pq-address", pq_path])
    return p.stdout.splitlines()[0].strip()


def pq_keystore_hex(pq_path: str) -> str:
    """The derived PQ account as 0x hex, from the keystore file."""
    with open(pq_path) as f:
        return json.load(f)["address"].lower()


def self_test() -> int:
    # storage key derivation must be deterministic and 16+16+16+32 = 80 bytes
    k = authorised_keys_key(bytes(range(32)))
    assert k.startswith("0x") and len(k) == 2 + 2 * (16 + 16 + 16 + 32), k
    # round-trip a PqPublicKey with a 4-byte compact length (pk 1952)
    pk = (bytes(range(256)) * 8)[:1952]
    # compact mode 1 for 1952: (1952 << 2) | 1 = 7809 (0x1e81) -> little 2 bytes
    body = bytes([1, 3]) + (7809).to_bytes(2, "little") + pk
    d = decode_pq_public_key(body)
    assert d["sch"] == 1 and d["slt"] == 3 and d["pk_len"] == 1952
    assert d["account_hex"] == pq_account_id(1, 3, pk).hex()
    # ss58 round-trip with a known vector (//Alice public, prefix 42)
    alice = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
    assert ss58_to_account(alice).hex() == (
        "d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d")
    print("self-test: 3 checks passed")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--endpoint", default="ws://127.0.0.1:9944")
    ap.add_argument("--manifest")
    ap.add_argument("--pq-dir", default=os.path.expanduser("~/.gpn/pq-keys"))
    ap.add_argument("--report")
    ap.add_argument("--wallet", default=WALLET)
    ap.add_argument("--wait-secs", type=int, default=120)
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if args.self_test:
        return self_test()
    if not args.manifest:
        ap.error("--manifest is required")

    rpc = Rpc(args.endpoint)
    rows = load_manifest(args.manifest)
    results = []
    for row in rows:
        label, secret = row["label"], row["secret"]
        pq_path = os.path.join(args.pq_dir, f"{label}.json")
        out = {"label": label, "pq_keystore": pq_path}
        try:
            acct = derive_account(args.wallet, secret)
            out["account"] = acct
            if row["expected"] and row["expected"] != acct:
                raise RuntimeError(f"manifest expected {row['expected']} but the secret derives {acct}")
            existed, _ = ensure_pq_keystore(args.wallet, pq_path)
            out["pq_keystore_new"] = not existed
            pq_addr = pq_address_of(args.wallet, pq_path)
            pq_hex = pq_keystore_hex(pq_path)
            out["pq_address"] = pq_addr
            out["pq_address_hex"] = pq_hex
            before = account_balance(rpc, acct)
            out["before"] = before

            cur = reader(rpc, acct)
            if cur is not None:
                out["onchain_before"] = {k: cur[k] for k in ("sch", "slt", "pk_len", "account_hex")}
                if "0x" + cur["account_hex"] == pq_hex:
                    out["status"] = "already-authorised"
                else:
                    out["status"] = "conflict"
                    out["note"] = ("chain already holds a different PQ key for this account; "
                                   "left untouched (revoke first if this is intended)")
                out["after"] = before
                results.append(out)
                print(f"[{label}] {out['status']} {acct} pq={pq_addr}")
                continue

            p = run([args.wallet, "pq-authorise", args.endpoint, secret, pq_path])
            tx = ""
            for line in p.stdout.splitlines():
                if "authorise_pq_key submitted:" in line:
                    tx = line.split("submitted:")[-1].strip()
            out["tx_hash"] = tx
            deadline = time.time() + args.wait_secs
            after = None
            while time.time() < deadline:
                after = reader(rpc, acct)
                if after and "0x" + after["account_hex"] == pq_hex:
                    break
                time.sleep(3)
            if after is None:
                raise RuntimeError("authorise submitted but AuthorisedKeys(account) is still empty")
            out["onchain_after"] = {k: after[k] for k in ("sch", "slt", "pk_len", "account_hex")}
            if "0x" + after["account_hex"] != pq_hex:
                raise RuntimeError("AuthorisedKeys holds a different PQ address than this keystore")
            out["after"] = account_balance(rpc, acct)
            out["status"] = "rekeyed"
            print(f"[{label}] rekeyed {acct} -> pq={pq_addr} tx={tx}")
        except Exception as e:  # keep going: one failed row must not hide the others
            out["status"] = "error"
            out["error"] = str(e)
            print(f"[{label}] ERROR: {e}", file=sys.stderr)
        results.append(out)

    summary = {
        "endpoint": args.endpoint,
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "manifest": args.manifest,
        "accounts": results,
        "rekeyed": sum(1 for r in results if r.get("status") == "rekeyed"),
        "already": sum(1 for r in results if r.get("status") == "already-authorised"),
        "errors": sum(1 for r in results if r.get("status") in ("error", "conflict")),
    }
    if args.report:
        with open(args.report, "w") as f:
            json.dump(summary, f, indent=1)
        print(f"report written: {args.report}")
    print(f"SUMMARY: rekeyed={summary['rekeyed']} already={summary['already']} "
          f"errors={summary['errors']} of {len(results)}")
    return 0 if summary["errors"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
