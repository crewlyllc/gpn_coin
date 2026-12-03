# Design — post-quantum accounts (ML-DSA), measured before designed

**Status:** measured spike done; implementation not started. Owner 2026-12-03: "move onto those now,
we have no real customers yet, so we can still move quickly."

Numbers below were produced on this host with `ml-dsa 0.1.2` (FIPS 204 reference implementation), not
copied from a blog.

---

## 1. The measurements

```
ml-dsa-65   public key  1,952 B
            signature   3,309 B
            verify      0.124 ms/op     (~8,100 verifications/second, single core)
            sign        2.931 ms/op
```

For comparison, sr25519 is 32 B key / 64 B signature, and verify is tens of microseconds.

**Verification cost is not the problem.** 124 µs per signature is affordable: a block with 20 signed
extrinsics spends ~2.5 ms verifying, against a 15 s target block time. **The cost is bytes**, not CPU.

## 2. What "no customers" buys us

Two doors are open that close later:

1. **New accounts can use a PQ key from day one.** No migration, no overlap window, no stranded
   holders — because there is nobody to strand.
2. **The 42 existing accounts can be rekeyed in a controlled way**, with the treasury/sudo keys first,
   while the cost of getting it wrong is small.

After the first real operator joins, both become much more expensive. **This is the cheapest moment
this migration will ever be.**

## 3. Design

### 3.1 A new signature variant (not a new chain)

`MultiSignature` gains a variant carrying an ML-DSA-65 public key and signature. sr25519 stays valid
forever — the point is to *add* an option, never to invalidate anyone.

```
enum MultiSignature {
    Ed25519(..), Sr25519(..), Ecdsa(..),
    MlDsa65 { pk: [u8; 1952], sig: [u8; 3309] },   // new
}
```

**Consequence to accept up front:** an extrinsic signed with ML-DSA is ~5.3 KB before the call body.
Block limits and fees must account for it, and the wallet UI must say so. That is a product decision,
not a technical one.

### 3.2 Rekey (the Algorand shape)

Because `AccountId32` *is* the public key (§3b of the exposure audit), an account cannot change its
address. Rekeying therefore means:

- an account submits **one** extrinsic signed by its **current** key, naming a new PQ key;
- the runtime stores `Account → authorised PQ key` in a new map;
- from then on, the runtime accepts **either** a valid sr25519 signature from the account key **or** a
  valid ML-DSA signature from the authorised PQ key.

**Critical property:** the old key keeps working. An operator who never rekeys is never locked out.
The map is per-account, so the migration can proceed one account at a time, forever if necessary.

**Honest risk:** while both keys are valid, an attacker who forges the old key can also rekey to
their own. That's unavoidable — the whole point of a rekey window is that it closes when PQ keys are
universal. The mitigation is a documented cut-off (see §5).

### 3.3 What gets protected first

Order by loss magnitude:

1. **Sudo / treasury** — existential loss, used rarely. Rekey these first, with a ceremony and a
   recorded transcript.
2. **Provider / operator accounts** — income, reversible by re-registration.
3. **Ordinary holders** — every account, whenever they choose.

## 4. Tests that must exist before this ships

| Test | What it proves |
|---|---|
| ML-DSA signed extrinsic is accepted and charged the right fee | the variant is wired, not just declared |
| sr25519 extrinsic still works on a rekeyed account | nobody is locked out |
| A rekey signed by a wrong key is rejected | the map cannot be stolen |
| An ML-DSA signature over a tampered payload is rejected | verification is real |
| Block with N ML-DSA extrinsics stays inside the weight limit | the byte cost is priced |

## 5. Open decisions (owner)

1. **Fee model:** charge ML-DSA extrinsics by *bytes* (probably correct) or by a flat multiplier?
2. **Cut-off:** do we ever stop accepting sr25519? Recommendation: **not within this decade**; decide
   on evidence, not a date.
3. **Treasury ceremony:** who holds the PQ key, and where? This is the one that needs a human process,
   not code.

## 6. Implementation order

1. **Spike into the runtime** — add the variant behind a feature flag on a dev chain, measure
   block-building with real ML-DSA extrinsics.
2. **Wallet/CLI** — `gpn_wallet` can generate and use an ML-DSA key; the address stays the same.
3. **Rekey extrinsic + map** — with the four tests above.
4. **Treasury rekey** — the first real use, recorded.
5. **Docs + dashboard** — an account shows which key type is authorised, and when.
