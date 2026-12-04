# PQ exposure audit — Westend (Polkadot testnet)

Measured 2026-12-03 against `https://westend.api.onfinality.io/public` (head candidate #34022749) by `scripts/pq-audit.py` in the `gpn-loop` repository. Every figure below is reproducible with the command in §7.

## 1. Summary

- **814 of 3,069 accounts (26.52 %) have already published a public key** — they have signed at least once, so their address is a key, not a hash, and a future quantum machine needs no break to forge against them.
- Those accounts hold **14,341,344.30 WND** = **86.78 % of total issuance** (total issuance 16,525,249.45 WND).
- A signature migration costs **+324 bytes per block** at the sampled signing rate (0.10 signature-bearing extrinsics/block, 8,958 bytes/block today).
- Framing: under the stated assumptions this chain is *exposed*; the report does not claim any chain is quantum-proof, and it does not recommend a scheme.

## 2. Byte cost of a signature swap

Source: `chain_getBlock` over the last 100 blocks.

| figure | value |
|---|---|
| extrinsics per block | 2.10 |
| signature-bearing extrinsics per block | 0.10 |
| bytes per block now | 8,958 |
| ML-DSA-65 delta (+3245 B per signature) | +324 B/block (3.62 % of today's block) |
| extrinsic versions seen | 0x05×200, 0x84×10 |

The delta scales with *signatures*, not with chain size: a chain that signs little pays little. Stated as a multiple of the current block (the number people quote) it looks enormous on a quiet chain and irrelevant on a busy one — the per-block byte figure is the honest one.

## 3. Exposure ratio — a census, not a sample

| population | accounts |
|---|---|
| `System.Account` entries (all accounts that ever existed and still hold state) | 3,069 |
| of those, hold a non-zero balance | 2,947 |
| **key already revealed (nonce > 0)** | **814** |
| never signed (key still secret) | 2,255 |

Method note: this is the full `System.Account` map read through `state_getKeysPaged` + `state_queryStorageAt`, so it is a census of the chain's state at that block — not a window of recent blocks. `nonce > 0` is the durable on-chain trace of "has signed", and it is conservative: a key leaked elsewhere is revealed without ever signing here.

## 4. Value at risk

| figure | value |
|---|---|
| held by revealed accounts | 14,341,344.30 WND |
| held by all accounts | 16,523,663.60 WND |
| total issuance | 16,525,249.45 WND |
| **revealed share of issuance** | **86.78 %** |
| revealed share of all held value | 86.79 % |
| largest revealed holder's share of revealed value | 69.55 % |
| top 10 revealed holders' share | 99.70 % |

Concentration matters more than the ratio: a chain where 90 % of accounts are revealed but the revealed ones hold 2 % of supply has an education problem; a chain where 25 accounts hold 99 % of supply behind published keys has a sequenced-migration problem.

## 5. Migration shape

Substrate has no native account rekey: an account's address *is* its key, so a migration means new accounts plus a transfer window (or a runtime-level mapping from old to new address). Three shapes are possible — (a) new PQ address type + user-driven sweep, (b) a rekey map in the runtime (address stays, key changes), (c) a flag-day state migration by governance. Which fits is a governance decision for the chain's owners; this report supplies the two numbers they need to choose. For Westend specifically the exposure is already concentrated (814 accounts hold 86.78 % of issuance), so shape (b) — a runtime rekey map — is the only one that avoids asking ~800 holders to move funds by hand, at the cost of a state migration the runtime must ship and governance must enact.

## 6. Verification cost

**Not measured in this report.** Verification cost is a property of the chosen signature library and the runtime's host functions, not of chain state; a credible figure needs a benchmark of ML-DSA-65 verify against sr25519 verify on the target hardware (and on the runtime's wasm interpreter, where the gap is larger). Left out rather than guessed — a number invented here would be repeated as fact.

## 7. Reproduce

```
python3 scripts/pq-audit.py --rpc https://westend.api.onfinality.io/public --chain "Westend (Polkadot testnet)" \
    --token WND --decimals 12 --blocks 100 \
    --out docs/pq-audit-westend-2026-12-03.md
```

Raw figures: `docs/pq-audit-westend-2026-12-03.json`.

