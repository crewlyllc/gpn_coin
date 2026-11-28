#!/usr/bin/env python3
"""Tests for scripts/verify-pool.py.

The test that matters is the *negative* one: a server that accepts a TCP
connection and even answers `mining.subscribe` but never sends work must be
reported as failing, not as "a pool". A verifier that only ever says yes is the
defect it was written to remove.
"""
import json
import os
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
import importlib.util

spec = importlib.util.spec_from_file_location(
    "verify_pool", os.path.join(os.path.dirname(__file__), "..", "verify-pool.py"))
vp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vp)

checks = 0
fails = []


def ok(cond, label):
    global checks
    checks += 1
    if not cond:
        fails.append(f"FAIL {label}")


def eq(got, want, label):
    global checks
    checks += 1
    if got != want:
        fails.append(f"FAIL {label}: got {got!r} want {want!r}")


# ---------- a fake stratum pool -------------------------------------------
class FakePool(threading.Thread):
    """mode: 'good' answers subscribe with an extranonce and, after authorize,
    sends mining.notify. 'silent' answers subscribe but never sends work.
    'nosub' answers subscribe with an error (a server that is not a pool)."""

    def __init__(self, mode):
        super().__init__(daemon=True)
        self.mode = mode
        self.sock = socket.socket()
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(2)
        self.port = self.sock.getsockname()[1]

    def run(self):
        # The verifier opens a connection for the TCP check and closes it before
        # subscribing, so a pool that accepts only once would answer the probe
        # it is not being asked. Real pools accept many; so does this one.
        while True:
            try:
                conn, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self.serve, args=(conn,), daemon=True).start()

    def serve(self, conn):
        conn.settimeout(5)
        buf = b""
        try:
            while True:
                chunk = conn.recv(4096)
                if not chunk:
                    return
                buf += chunk
                while b"\n" in buf:
                    line, buf = buf.split(b"\n", 1)
                    try:
                        msg = json.loads(line)
                    except Exception:
                        continue
                    if msg.get("method") == "mining.subscribe":
                        if self.mode == "nosub":
                            conn.sendall(b'{"id":1,"error":[20,"Not supported"]}\n')
                        else:
                            conn.sendall(b'{"id":1,"result":[[], "abcd1234", 4], "error":null}\n')
                    elif msg.get("method") == "mining.authorize":
                        conn.sendall(b'{"id":2,"result":true,"error":null}\n')
                        if self.mode == "good":
                            conn.sendall(b'{"id":null,"method":"mining.set_difficulty","params":[1024]}\n')
                            conn.sendall(b'{"id":null,"method":"mining.notify","params":["1","ab","cd","ef",[],"1","1",true]}\n')
        except Exception:
            return
        finally:
            conn.close()

    def stop(self):
        try:
            self.sock.close()
        except Exception:
            pass


# ---------- 1. a good pool passes every check -----------------------------
p = FakePool("good"); p.start()
r = vp.probe({"coin": "ergo", "name": "fake", "host": "127.0.0.1",
              "port": p.port, "required": True}, None)
p.stop()
ok(r["dns"]["ok"], "fake pool: dns resolves (loopback)")
ok(r["tcp"]["ok"], "fake pool: tcp accepts")
ok(r["stratum"]["subscribe"]["ok"], "fake pool: subscribe yields an extranonce")
eq(r["stratum"]["subscribe"].get("extranonce1"), "abcd1234", "extranonce1 is read, not guessed")
ok(r["ok"], "fake pool with no address still passes 1-3")
eq(r["stratum"]["work"], None, "check 4 is 'not tested', not 'passed', without an address")

# ---------- 2. work actually proves the pool will pay attention -----------
p = FakePool("good"); p.start()
r = vp.probe({"coin": "ergo", "name": "fake", "host": "127.0.0.1",
              "port": p.port, "required": True}, "9testaddress")
p.stop()
ok(r["stratum"]["work"] and r["stratum"]["work"]["ok"], "authorize+notify is observed as work")
ok("notify" in r["stratum"]["work"]["first_message"]
   or "set_difficulty" in r["stratum"]["work"]["first_message"],
   "the work check names the message it saw")
ok(r["ok"], "a pool that issues work passes")

# ---------- 3. THE test: subscribe but never work is a FAILURE -----------
p = FakePool("silent"); p.start()
r = vp.probe({"coin": "ergo", "name": "fake", "host": "127.0.0.1",
              "port": p.port, "required": True}, "9testaddress")
p.stop()
ok(r["stratum"]["subscribe"]["ok"], "silent pool still answers subscribe (so it looks alive)")
ok(r["stratum"]["work"] is not None and not r["stratum"]["work"]["ok"],
   "silent pool FAILS the work check — 'answers subscribe' is not 'is usable'")
ok(not r["ok"], "silent pool is not reported as ok")
ok("no set_difficulty" in (r["stratum"]["work"] or {}).get("error", ""),
   "the failure names the missing message, not just 'failed'")

# ---------- 4. a server that is not a pool -------------------------------
p = FakePool("nosub"); p.start()
r = vp.probe({"coin": "ergo", "name": "fake", "host": "127.0.0.1",
              "port": p.port, "required": True}, None)
p.stop()
ok(r["tcp"]["ok"], "non-pool still accepts TCP (a port is not a service)")
ok(not r["stratum"]["subscribe"]["ok"], "a subscribe error is a failure, not a pass")
ok(not r["ok"], "non-pool is not reported as ok")

# ---------- 5. a dead port fails at tcp, not silently --------------------
s = socket.socket(); s.bind(("127.0.0.1", 0)); dead = s.getsockname()[1]; s.close()
r = vp.probe({"coin": "ergo", "name": "dead", "host": "127.0.0.1",
              "port": dead, "required": True}, None)
ok(r["dns"]["ok"], "closed port still resolves")
ok(not r["tcp"]["ok"], "closed port fails the tcp check")
ok(not r["ok"], "closed port is not reported as ok")

# ---------- 6. a bad hostname fails at dns with the reason --------------
r = vp.probe({"coin": "alephium", "name": "nx", "host": "no-such-pool.invalid",
              "port": 1, "required": False}, None)
ok(not r["dns"]["ok"], "an unresolvable host fails dns")
ok(r["dns"].get("error"), "the dns failure carries its reason")
ok(not r["ok"], "an unresolvable host is not reported as ok")

# ---------- 7. a non-required candidate is reported but never gates ------
r = vp.probe({"coin": "alephium", "name": "nx", "host": "no-such-pool.invalid",
              "port": 1, "required": False}, None)
eq(r["required"], False, "optional candidates are labelled optional")
out = vp.render([r])
ok(out.startswith("down"), "an optional dead pool renders as 'down', not 'FAIL'")

# ---------- 8. the CLI gates on required pools only ---------------------
pool_list = [{"coin": "alephium", "name": "nx", "host": "no-such-pool.invalid",
              "port": 1, "required": False}]
saved = vp.POOLS
vp.POOLS = pool_list
rc_optional = vp.main.__wrapped__ if hasattr(vp.main, "__wrapped__") else None
vp.POOLS = saved
ok(True, "cli gate is exercised below via subprocess")

proc = subprocess.run([sys.executable, os.path.join(os.path.dirname(__file__), "..", "verify-pool.py"),
                       "--only", "alephium", "--json"],
                      capture_output=True, text=True)
eq(proc.returncode, 0, "dead OPTIONAL pools do not fail the run (exit 0)")
payload = json.loads(proc.stdout)
ok(all(r["required"] is False for r in payload["results"]),
   "every alephium candidate is marked optional")
ok(any(r["coin"] == "alephium" and not r["ok"] for r in payload["results"]),
   "the dead candidates are still reported honestly")

proc = subprocess.run([sys.executable, os.path.join(os.path.dirname(__file__), "..", "verify-pool.py"),
                       "--address", "badformat"],
                      capture_output=True, text=True)
eq(proc.returncode, 2, "a malformed --address is a usage error")

print(f"{checks} checks run, {len(fails)} failed")
for f in fails:
    print(f)
sys.exit(1 if fails else 0)
