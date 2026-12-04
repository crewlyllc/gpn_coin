# Design — post-quantum posture for GPN

**Status:** analysis + plan. Owner asked 2026-12-03 after press coverage of "quantum breaks
encryption". The free portion has been started (see §7). Nothing here is urgent; everything here is
cheap to plan and expensive to improvise.

---

## 1. What the news actually claims, and what it doesn't

Two different threats get collapsed into one headline:

| Algorithm | Breaks | Status |
|---|---|---|
| **Shor** | RSA, Diffie-Hellman, ECDSA, Ed25519, sr25519 — all **public-key** crypto | Requires a large fault-tolerant quantum computer. **None exists.** 2025 results are *resource estimates* (RSA-2048 "under a million qubits"), not machines |
| **Grover** | halves symmetric strength: AES-256 → ~128-bit, blake2-256 preimage → ~128-bit | Not a break; a 2× key-size margin answers it |

So: "encryption is broken" is almost always about **signatures and key exchange**, not about
symmetric encryption, and not about hashing. **GPN's PoW and block hashing are not the weak part.**

---

## 2. What GPN uses today

| Layer | Algorithm | Quantum status | Where |
|---|---|---|---|
| Account signatures | **sr25519** (Schnorrkel / Ristretto) | **Shor-vulnerable** | `runtime/src/lib.rs` MultiSignature |
| Escrow channel signatures | sr25519 over a domain-separated payload | **vulnerable** | `runtime/src/lib.rs:732` |
| PoW / block hashing | **blake2_256** | fine (Grover only) | `runtime/src/lib.rs:1009` |
| Node transport | libp2p Noise, X25519 | **harvest-now-decrypt-later** | node networking |
| Website | TLS 1.3, X25519 (ECDHE) | same | Cloudflare edge |

**Correction, 2026-12-03 (measured):** on Substrate the `AccountId32` *is* the sr25519 public key, so
every account's key is already in state — there is no hide-until-first-spend period. Everything below
was written assuming the opposite; the conclusion (migrate by rekeying) is unchanged, the urgency is
slightly higher. See `design-pq-exposure-audit.md` §3b.

**The exposure that matters for a chain, stated plainly:** an account's **public key
becomes public the first time it submits an extrinsic**. GPN accounts mine and settle continuously,
so their public keys are on chain forever. A future quantum machine would not need to "break
encryption" — it could **forge signatures for keys it can already read**. Never-used accounts keep
their key private (only the hash is published); active ones do not.

**Consequence:** the risk is not "someone reads my balance" — balances are public anyway — it is
**"someone else can move my funds"**, plus **retroactive decryption** of recorded TLS traffic.

---

## 3. What "quantum-resistant" would mean here, concretely

Four independent changes, in increasing cost:

### Option A — hybrid key agreement for transport (cheap, mostly done for us)
X25519 + ML-KEM-768 (the standardised hybrid, `X25519MLKEM768`). Browsers already offer it;
Cloudflare supports it at the edge. This defeats harvest-now-decrypt-later for anything in transit.
**Cost: a zone setting and a client-version floor. No protocol change.**

### Option B — post-quantum signatures for the chain (expensive, correct)
Add a `MultiSignature` variant carrying **ML-DSA-65** (Dilithium) or **SLH-DSA** (SPHINCS+).

| | sr25519 today | ML-DSA-65 |
|---|---|---|
| public key | 32 B | 1,952 B |
| signature | 64 B | 3,309 B |
| verify | fast | ~10–50× slower |

**~50× the bytes per signature, in every block that carries one.** That changes block limits,
extrinsic fees, sync time and wallet UX. Anyone presenting PQ migration as free is selling
something.

### Option C — protect the keys that matter first (medium, high value)
Treasury and sudo keys are used rarely and theft is existential. A PQ path for **those** keys is a
far smaller project than migrating every miner, and it removes the worst-case loss.

### Option D — nothing (defensible today)
No cryptographically relevant quantum computer exists. A rushed migration on a money chain is a
larger risk than the threat it answers.

---

## 4. Recommended sequencing

1. **Now (free)** — hybrid TLS at the edge; document the plan; keep the hashing margin at 256 bits.
2. **When cheap** — PQ hybrid in node transport (`libp2p` Noise with ML-KEM), so peer traffic is not
   harvestable. This is a dependency question, not a design question.
3. **Before mainnet, or at first credible CRQC signal** — Option C: PQ-capable accounts for
   treasury/sudo, behind a runtime upgrade, with old signatures still valid.
4. **Only then** — Option B for general accounts, with a long overlap window and a documented
   deprecation of sr25519 signing.

**Trigger, not a date** (owner rule): start Option B when **either**
- a major chain or standards body ships PQ signatures in production, **or**
- credible estimates put a cryptographically relevant quantum computer inside **10 years**.

Re-evaluate yearly regardless. A date invented today would be a guess wearing a schedule.

---

## 5. What must not happen

- **No flag day.** Signatures are the only thing standing between an account and its funds; a
  migration that invalidates existing keys is a theft of every inactive account.
- **No silent security theatre.** "Quantum-proof" is not a claim anyone can make — the correct words
  are *resistant under these assumptions*.
- **No shrinking the hash.** blake2-256 stays; Grover halves it to ~128 bits, which is the margin
  AES-256 has always relied on.

---

## 6. What an attacker would actually do, in order

1. **Record now, decrypt later** — TLS traffic to the site/API. Answered by Option A.
2. **Forge a signature** for a key it can read on chain — needs a CRQC. Answered by Option B, and
   mitigated for the worst keys by Option C.
3. **Nothing else.** Mining, block validity and balances are hash- and consensus-bound, not
   secret-bound.

---

## 7. Started 2026-12-03 (the free portion)

| Action | Status |
|---|---|
| `gpncoin.ai` minimum TLS raised from **1.0 → 1.2** (Cloudflare zone setting) | **done** — verified via API (`min_tls_version = 1.2`) |
| TLS 1.3 already on; ciphers suite default | verified |
| Hybrid PQ key agreement (X25519MLKEM768) | **done — negotiated and measured 2026-12-03** (see §8); every TLS connection to the site is already harvest-now-resistant |
| Node transport PQ | **blocked on a dependency, no local code path** — `libp2p-noise 0.45.0` is X25519-only (see §8); needs an upstream Noise-with-ML-KEM release, then a libp2p bump |
| Signature migration | design only (this document) — gated by the trigger in §4, not by work we can start today |

---

## 8. Measured 2026-12-03: the two transport questions, answered

**(A) Hybrid key agreement is live on the edge — confirmed, not assumed.** The earlier note said this
host could not verify it. That was true of the system OpenSSL (3.0.13, no ML-KEM) but not of Node 24,
which links OpenSSL **3.5.9**:

```
$ node -p "process.versions.openssl"            # 3.5.9
$ node scripts/pq_probe.js gpncoin.ai          # committed probe, row 355(A); see exit code 0
{"host":"gpncoin.ai","protocol":"TLSv1.3","cipher":"TLS_AES_256_GCM_SHA384",
 "ephemeral":{"type":"TLSGroup","name":"X25519MLKEM768"}}   <- negotiated group, getEphemeralKeyInfo()
```

(Re-run 2026-12-03 20:0x PT with the probe now committed as `scripts/pq_probe.js`; before that the
probe lived in `/tmp` and the claim could not be reproduced from the repo — fixed in that box.)

Control run on the same host, offering only classical X25519 (`--curve X25519`), negotiates `{"type":"ECDH","name":"X25519","size":253}`
— so the group above is a real selection, not a client-side label. `www.gpncoin.ai` behaves identically.
The zone settings behind it were re-read from the API this run: `min_tls_version = 1.2`, `tls_1_3 = on`.

Conclusion: **Option A is complete.** Traffic recorded from today onward is protected against a future
CRQC on the key-exchange half; only the *signature* half (Option B/C) remains open, and it is trigger-gated.

**(B) Node transport PQ is not ours to implement yet — and that is now a citation, not a guess.**
Both lockfiles pin `libp2p-noise 0.45.0`, whose own docs say the handshake is
"over a particular choice of Diffie–Hellman key agreement (currently only X25519)"
(`libp2p-noise-0.45.0/src/lib.rs:28`), with `x25519_dalek::{x25519, X25519_BASEPOINT_BYTES}` at
`src/protocol.rs:28` and `snow::params::DHChoice::Curve25519` at `src/protocol.rs:174` — there is no
ML-KEM code path to enable. The upgrade path is: wait for a `libp2p-noise` release that adds a hybrid
handshake, bump `libp2p`, and re-check the two-noise-peer handshake in the fork/lifecycle tests. No local
work can move this; re-check at the yearly re-evaluation in §4 or when the crate publishes.


**Note on the TLS 1.0 → 1.2 change:** it is the free, reversible part of "post-quantum posture" and
it is also just hygiene — TLS 1.0/1.1 are deprecated and removed from every current browser. Any
client that breaks was already unable to complete a modern handshake.
