#!/usr/bin/env python3
"""Verify that a second-coin pool is actually usable — by measuring, not remembering.

Why this exists
---------------
`gpn-agent/src/secondary.rs` decides which coins the dashboard may offer with
`Coin::available()`, a **constant**:

    Coin::Ergo | Coin::Ravencoin => true,
    Coin::Alephium => false,

That is a belief recorded on 2026-11-28, not an observation. It cannot notice a
pool dying (operator configures a coin, restarts, gets silence) and it cannot
notice one coming back (Alephium stays off forever until someone edits code).

This script turns the belief into a dated measurement with four checks:

  1. dns        the name resolves                     — fails: NXDOMAIN, typo, dead
  2. tcp        something accepts a connection        — fails: port closed/filtered
  3. subscribe  it is a stratum pool for this coin    — fails: HTTP server, wrong chain
                (proved by an extranonce1 in the reply)
  4. work       it issues jobs for this payout address — needs an address you own
                (proved by mining.set_difficulty or mining.notify)

Check 3 is the one that is normally skipped: a TCP connect says "something is
listening", not "this is a pool". A connection that answers `mining.subscribe`
with an extranonce is a pool; anything else is a lucky port.

Usage
-----
    verify-pool.py                       # check every candidate in POOLS
    verify-pool.py --json                # machine-readable
    verify-pool.py --out docs/pools.json # write the dated measurement
    verify-pool.py --address ergo=9abc…  # also run check 4 for that coin
    verify-pool.py --only ergo           # one coin

Exit codes: 0 all required pools pass · 1 a required pool failed · 2 usage error.
A candidate marked `required: false` (Alephium today) is reported but never
fails the run — monitoring a dead pool must not require the pool to be alive.
"""
from __future__ import annotations

import argparse
import json
import socket
import sys
import time
from datetime import datetime, timezone

# Candidates, mirroring secondary.rs::pools() plus the Alephium pool candidates
# that the 2026-11-28 check found dead. `required` is what turns a report into a
# gate: it is true exactly for the coins the dashboard is allowed to offer.
POOLS = [
    {"coin": "ergo", "name": "herominers", "host": "de.ergo.herominers.com", "port": 1180, "required": True},
    {"coin": "ergo", "name": "woolypooly", "host": "pool.woolypooly.com", "port": 3100, "required": True},
    {"coin": "ravencoin", "name": "2miners", "host": "rvn.2miners.com", "port": 6060, "required": True},
    {"coin": "alephium", "name": "herominers", "host": "alephium.herominers.com", "port": 1190, "required": False},
    {"coin": "alephium", "name": "2miners", "host": "alephium.2miners.com", "port": 2020, "required": False},
    {"coin": "alephium", "name": "ironpool", "host": "alph.ironpool.io", "port": 5555, "required": False},
    {"coin": "alephium", "name": "kryptex", "host": "alephium.kryptex.network", "port": 7777, "required": False},
    # Measured live 2026-11-30 (row 306): the official Alephium pool guide names
    # hosts the 2026-11-28 pass never probed. Both authorise a mainnet payout
    # address and return a job at the current height, so Alephium is offerable
    # again and these two are now the gate.
    {"coin": "alephium", "name": "k1pool", "host": "eu.alph.k1pool.com", "port": 1220, "required": True},
    {"coin": "alephium", "name": "woolypooly", "host": "pool.woolypooly.com", "port": 3106, "required": True},
]

DNS_TIMEOUT = 6.0
TCP_TIMEOUT = 8.0
STRATUM_TIMEOUT = 10.0


def now_iso() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def check_dns(host: str, port: int) -> dict:
    try:
        infos = socket.getaddrinfo(host, port, proto=socket.IPPROTO_TCP)
        return {"ok": True, "addresses": sorted({i[4][0] for i in infos})[:4]}
    except Exception as e:  # NXDOMAIN, no A/AAAA, resolver down
        return {"ok": False, "error": f"{type(e).__name__}: {e}"}


def check_tcp(host: str, port: int) -> dict:
    try:
        s = socket.create_connection((host, port), timeout=TCP_TIMEOUT)
        s.close()
        return {"ok": True}
    except Exception as e:
        return {"ok": False, "error": f"{type(e).__name__}: {e}"}


def _read_json_lines(sock: socket.socket, deadline: float):
    """Yield parsed JSON messages until the deadline. Stratum is newline-delimited."""
    buf = b""
    while time.time() < deadline:
        sock.settimeout(max(0.2, deadline - time.time()))
        try:
            chunk = sock.recv(4096)
        except socket.timeout:
            return
        if not chunk:
            return
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            line = line.strip()
            if not line:
                continue
            try:
                yield json.loads(line)
            except Exception:
                continue  # a pool may send non-JSON noise; it is not a reply


def check_stratum(host: str, port: int, payout: str | None) -> dict:
    """Subscribe (check 3), and if a payout address is given, authorise and wait
    for work (check 4)."""
    out: dict = {"subscribe": {"ok": False}, "work": None}
    try:
        s = socket.create_connection((host, port), timeout=TCP_TIMEOUT)
    except Exception as e:
        out["subscribe"] = {"ok": False, "error": f"connect: {type(e).__name__}: {e}"}
        return out
    try:
        s.sendall(b'{"id":1,"method":"mining.subscribe","params":["gpn-verify/1.0"]}\n')
        deadline = time.time() + STRATUM_TIMEOUT
        extranonce = None
        work_seen = None
        for msg in _read_json_lines(s, deadline):
            if msg.get("id") == 1:
                res = msg.get("result")
                # Three real shapes (row 306, measured 2026-11-30):
                #   [subscriptions, extranonce]  Eth/Ergo style
                #   "<extranonce>"               woolypooly
                #   true                         k1pool — the extranonce arrives
                #                                later in mining.set_extranonce
                if isinstance(res, list) and len(res) >= 2 and res[1]:
                    extranonce = str(res[1])
                    out["subscribe"] = {"ok": True, "extranonce1": extranonce[:32]}
                elif isinstance(res, str) and res:
                    extranonce = res
                    out["subscribe"] = {"ok": True, "extranonce1": res[:32]}
                elif res is True:
                    out["subscribe"] = {"ok": True, "extranonce1": None,
                                        "note": "accepted; extranonce is sent separately"}
                elif msg.get("error"):
                    out["subscribe"] = {"ok": False, "error": str(msg["error"])[:160]}
                else:
                    out["subscribe"] = {"ok": False, "error": "result carried no extranonce"}
                if not payout:
                    break
                s.sendall(json.dumps({
                    "id": 2, "method": "mining.authorize",
                    "params": [f"{payout}.gpn-verify", "x"],
                }).encode() + b"\n")
            if msg.get("id") == 2 and msg.get("result") is not True:
                out["work"] = {"ok": False, "error": f"authorize refused: {msg.get('error')}"[:160]}
            method = msg.get("method") or ""
            if isinstance(method, str) and ("set_extranonce" in method or "set_difficulty" in method or "notify" in method):
                if "set_extranonce" in method:
                    # k1pool: subscribe answered `true`, the extranonce follows.
                    params = msg.get("params") or []
                    if out["subscribe"].get("ok") and params:
                        out["subscribe"]["extranonce1"] = str(params[0])[:32]
                    continue
                work_seen = method
                break
        if not out["subscribe"].get("ok") and "error" not in out["subscribe"]:
            out["subscribe"]["error"] = (
                f"no reply to mining.subscribe within {STRATUM_TIMEOUT:.0f}s")
        if payout:
            if work_seen:
                out["work"] = {"ok": True, "first_message": work_seen}
            elif out["work"] is None:
                out["work"] = {"ok": False,
                               "error": "authorised but no set_difficulty/notify within window"}
    except Exception as e:
        if not out["subscribe"].get("ok"):
            out["subscribe"] = {"ok": False, "error": f"{type(e).__name__}: {e}"}
    finally:
        s.close()
    return out


def probe(pool: dict, payout: str | None) -> dict:
    host, port = pool["host"], int(pool["port"])
    r = {"coin": pool["coin"], "name": pool["name"], "url": f"{host}:{port}",
         "required": pool["required"], "checked_at": now_iso()}
    dns = check_dns(host, port)
    r["dns"] = dns
    if not dns["ok"]:
        r["tcp"] = {"ok": False, "error": "skipped (no address)"}
        r["stratum"] = {"subscribe": {"ok": False, "error": "skipped (no address)"}, "work": None}
        r["ok"] = False
        return r
    r["tcp"] = check_tcp(host, port)
    if not r["tcp"]["ok"]:
        r["stratum"] = {"subscribe": {"ok": False, "error": "skipped (tcp failed)"}, "work": None}
        r["ok"] = False
        return r
    r["stratum"] = check_stratum(host, port, payout)
    # Required only as far as we measured it: without an address, check 4 is
    # simply not part of the verdict (and says so), never a silent pass.
    bad = not r["stratum"]["subscribe"]["ok"]
    if payout and r["stratum"]["work"] is not None and not r["stratum"]["work"]["ok"]:
        bad = True
    r["ok"] = not bad
    return r


def render(results: list[dict]) -> str:
    lines = []
    for r in results:
        mark = "PASS" if r["ok"] else ("FAIL" if r["required"] else "down")
        dns = ",".join(r["dns"].get("addresses", []))[:40] if r["dns"]["ok"] else r["dns"]["error"][:40]
        sub = r["stratum"]["subscribe"]
        sub_s = f"extranonce={sub.get('extranonce1')}" if sub.get("ok") else sub.get("error", "?")[:40]
        work = r["stratum"].get("work")
        work_s = ("not tested (no address)" if work is None
                  else ("ok:" + work.get("first_message", "") if work.get("ok") else work.get("error", "?")[:40]))
        lines.append(f"{mark:4} {r['coin']:10} {r['url']:42} {dns:40} {sub_s:28} {work_s}")
    return "\n".join(lines)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--out", help="write the measurement here (docs/pools.json)")
    ap.add_argument("--only", help="check one coin")
    ap.add_argument("--address", action="append", default=[],
                    metavar="COIN=ADDRESS",
                    help="payout address enabling check 4 for that coin")
    args = ap.parse_args()

    addrs: dict[str, str] = {}
    for a in args.address:
        if "=" not in a:
            print("--address needs COIN=ADDRESS", file=sys.stderr)
            return 2
        coin, addr = a.split("=", 1)
        addrs[coin.strip().lower()] = addr.strip()

    pools = [p for p in POOLS if not args.only or p["coin"] == args.only]
    if not pools:
        print(f"no candidates for --only {args.only}", file=sys.stderr)
        return 2

    results = [probe(p, addrs.get(p["coin"])) for p in pools]
    failed_required = [r for r in results if r["required"] and not r["ok"]]

    if args.json:
        print(json.dumps({"checked_at": now_iso(), "results": results}, indent=1))
    else:
        print(render(results))
        if failed_required:
            print(f"\n{len(failed_required)} required pool(s) FAILED — a coin offered by the "
                  f"dashboard cannot currently be mined.")
        else:
            print("\nall required pools pass")

    if args.out:
        payload = {
            "checked_at": now_iso(),
            "method": "verify-pool.py — dns, tcp, stratum subscribe, optional authorize+notify",
            "note": "presence in this file is a measurement, not a promise; re-run to refresh",
            "results": results,
        }
        with open(args.out, "w") as f:
            json.dump(payload, f, indent=1)
            f.write("\n")
        print(f"wrote {args.out}")

    return 1 if failed_required else 0


if __name__ == "__main__":
    sys.exit(main())
