# PQ exposure — who has already published a public key, and what they hold

Measured 2026-12-03 14:33–14:38 PT against the live chain (`ws://127.0.0.1:9944`,
`system_version` ⇒ `0.3.92`). Method and script: `scripts/pq-accounts.py`.

## Why this is the number that matters

On a Substrate chain an account's public key goes public the first time it signs an
extrinsic — `AccountId32` **is** the sr25519 public key (measured earlier today, commit
`f5dd3d85`). So every account that has ever submitted a transaction is already forgable
against by a future CRQC, no matter how long its key was secret beforehand. The byte-cost
report (`pq-exposure.py`) says what a migration costs in bandwidth; this says how much
value currently sits behind already-revealed keys.

## Result — full history, every block

| figure | value |
|---|---|
| blocks scanned | 409,013 (genesis → head #409013) |
| extrinsics seen | 559,724 |
| signed extrinsics | 150,699 |
| **distinct signers** | **25** |
| signed extrinsics whose address did not resolve to a `System::Account` entry | 0 |
| held by those 25 accounts (free + reserved) | 18,471,018,219,954,836,238 |
| total issuance | 18,486,749,720,079,429,055 |
| **revealed share of issuance** | **99.91 %** |

Decoder validated itself: 150,699 signed extrinsics, zero unresolved addresses. A false
address layout would have produced a large "unresolved" count, not a clean zero.

Largest holders among the revealed accounts (extrinsics signed → free balance in raw units):

```
79,923 → 3,349,660,480,928,845,591
62,463 →   271,539,790,901,682,716
 7,468 →     8,245,545,927,742,323
   391 →       199,957,710,562,258
   123 → 3,954,401,987,778,243,334
```

25 signers over 409k blocks is a very concentrated chain: this is a testnet with a handful
of operators, and essentially all of the supply sits in accounts whose keys are already
public. For a *product* claim the interesting comparison is a chain we do not run — one
where the number of revealed accounts is large and value is spread, so the migration has to
be sequenced rather than done in one `set_code`.

## Account population — revealed vs existing

The design doc (`docs/design-pq-accounts.md`) speaks of "the 42 existing accounts". Measured
the same day by enumerating `System.Account` with `state_getKeysPaged` over the
`twox128("System") + twox128("Account")` prefix:

| figure | value |
|---|---|
| `System.Account` entries | **42** |
| of those, with a non-zero free/reserved balance | **35** |
| of those, whose public key is already revealed (signed at least one extrinsic) | **25** |
| issuance held by the 25 revealed accounts | **99.91 %** |

So "42 accounts" is right, and the sharper statement is: **25 of 42 accounts have already
published their public key, and those 25 hold essentially every unit of the supply.** The
17 that have never signed are the ones still protected by a secret key — which is exactly the
population a PQ migration would strand last rather than first.

## Honest limits

- "Revealed" here means "signed an extrinsic". An account whose key was revealed only via
  other state (e.g. an identity field, a multisig member list) is not counted.
- Balances are read at the current head, not at the time of first signature; an account
  that received funds after revealing its key is counted at today's balance, which is the
  number that matters for exposure.
- Full history is a real scan here only because the chain is 409k blocks and one
  `chain_getBlock` per block takes ~0.8 ms locally; on a chain of tens of millions of
  blocks this needs an indexer, not an RPC loop.
- Raw units are reported because the script deliberately does not assume the chain's
  `decimals`. Multiply by `10^-decimals` for token amounts.

## Reproduction

```
/usr/bin/python3 scripts/pq-accounts.py --blocks 409013 \
    --json docs/pq-accounts-2026-12-03.json
```

Runtime: 5 m 25 s wall, 150,699 + 409,013 RPC calls, head #409013.
