# Design — PQ exposure audit (a product GPN can sell, starting with itself)

**Status:** prototype measuring the byte cost exists (`scripts/pq-exposure.py`); the account-exposure
half is the next milestone. Owner asked 2026-12-03: "other chains face this too — is there a product?"

Related: `docs/design-post-quantum.md` (GPN's own migration plan).

---

## 1. The gap this fills

Every public chain has the same problem and nobody publishes the numbers:

- **Which accounts are already forgeable** — their public key is on chain, so a future quantum
  machine needs no break, only a signature.
- **What migration costs** — ML-DSA-65 signatures are 3,309 B against 64 B for sr25519. That is a
  block-size, fee and sync-time decision, and a treasury needs the figure before it needs the plan.
- **Where the value sits** — a chain can be 90 % exposed accounts and still be safe if those hold
  2 % of supply.

Algorand solved migration with **rekeying** (an account authorises a new PQ key, keeps its address).
Solana has an opt-in hash-based vault. Bitcoin and Ethereum have proposals and no migration. **Nobody
sells the measurement**, which is the part every one of them needs first.

## 2. What the audit reports

| Section | Question answered | Source |
|---|---|---|
| **Byte cost** | what does a signature swap do to block size and fees? | block extrinsics (public RPC) |
| **Exposure ratio** | how many accounts have a revealed public key? | state + events |
| **Value at risk** | what fraction of held value is in exposed accounts? | balances (public) |
| **Migration shape** | rekey, new address type, or flag day — which fits? | per-chain analysis |
| **Verification cost** | how much slower is verification per signature? | benchmark, per curve library |

**Honest framing for the report:** "resistant under these assumptions", never "quantum-proof".

## 3. Prototype result on GPN itself (2026-12-03)

`scripts/pq-exposure.py --blocks 500` against the live testnet:

```
blocks sampled            500
extrinsics per block      1.0
average block size        11.3 B
```

**What that actually says, and what it does not:** GPN's blocks are essentially empty (one tiny
extrinsic each), so an ML-DSA swap adds ~3.3 KB per signed extrinsic — **~272× the current block
size only because the current block is 11 bytes.** The multiple is arithmetic noise; the useful
number is **absolute**: every signed transaction grows by ~3.2 KB, which is what matters for
throughput and fees on a busy chain.

This is exactly the failure mode a naive audit would publish ("272× bigger blocks!") and exactly why
the report must state the base it is multiplying.


### 3b. First real finding — GPN's exposure is 100 %, and it cannot be hidden (2026-12-03)

Sampled the live chain:

```
accounts with state (System.Account keys)   42
signed extrinsics in the last 3 blocks      0   (blocks carry one unsigned inherent)
```

Two results, one of which corrects the assumption in `design-post-quantum.md`:

1. **Substrate's `AccountId32` *is* the sr25519 public key** — not a hash of it. The state key of every
   account contains the public key verbatim, so **all 42 accounts are already forgeable against by a
   future quantum machine**, whether they have ever transacted or not. There is no "hash-only" hiding
   period as there is with Bitcoin's P2PKH.
2. **This makes the exposure ratio trivially 100 %** on any Substrate chain, and it means migration
   *must* be rekey-based (the Algorand shape): a new PQ key authorised by the old one, address
   preserved. A flag day is impossible — you cannot ask 42 holders to move to a new address when the
   old address is itself the compromised key.

**Consequence for the product:** the interesting number is not "what fraction is exposed" on chains
that publish keys, it is **how many chains hide keys at all** and **what value sits behind the exposed
set**. Bitcoin (P2PKH), and chains with stealth/one-time addresses, have a real hiding period worth
quantifying; AccountId-as-pubkey chains do not, and that difference is the audit's headline.

## 4. Milestones

1. **Byte cost, measured** — done for GPN (`pq-exposure.py`).
2. **Account exposure** — enumerate accounts with revealed keys: Substrate via extrinsic signers +
   `System::Account`; EVM via `eth_getTransactionByHash` senders; Solana via account owner history.
3. **Value at risk** — join balances to the exposed set.
4. **Report generator** — one markdown/PDF per chain, reproducible from a commit and a block range.
5. **Second chain** — run the audit on a chain we do not control, publish it, and let it be judged.

**Gate for calling it a product:** milestone 5. If the audit cannot produce a credible report about
a chain nobody on this team runs, it is not a product — it is a script with a README.

### 4a. The metric, not the report (row 360)

A one-off audit cannot show whether exposure is shrinking, so the number runs on a timer:

- `scripts/pq-exposure-metric.py` — full-history scan by default (a rolling window is a *flow*: the
  last 60 blocks hold no signed extrinsic at all, so a window would report 0 % against a real 99.91 %).
- `gpn-pq-exposure.timer` (daily 07:20, `scripts/systemd/`) writes `~/.gpn/pq-exposure.json` with the
  latest sample and a 90-sample history; `gpn_provider_status.rs` publishes it as `pq_exposure` in the
  provider `/status` JSON, so the figure is on the node page rather than in a filed report.
- The alarm is armed while the PQ migration is incomplete (no `~/.gpn/pq-migration-complete` marker):
  revealed share of issuance above **99.5 %** appends `ALARM-PQ-EXPOSURE-…` to `docs/NEEDS-TRIAGE.md`
  and DMs the owner, with the measurement in the line. At the 2026-12-03 baseline (99.91 %) the alarm
  is open — that is the finding, and it closes when migration moves the number under the bound.

## 5. Why this belongs to GPN

- We have to do the migration ourselves anyway; the tooling is a by-product, not a detour.
- The AI side gives a second, sharper product: **job payloads are confidential**, so
  harvest-now-decrypt-later is a real threat to a GPN customer in a way it is not to a Bitcoin holder.
  PQ-secured job channels (ML-KEM, keys never on chain) pair naturally with the provenance work:
  confidentiality and attribution are the same purchase.
