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
- the runtime stores `Account → authorised PQ key` in a new map (`pallet-gpn-pq-accounts`);
- from then on, the runtime accepts **either** a valid sr25519 signature from the account key **or** a
  valid ML-DSA signature from the authorised PQ key.

_Implementation note (2026-12-03): this turned out **not** to need a `TransactionExtension`._
`Verify::verify` runs inside the runtime, where storage is already readable, so the map lookup is
just a storage read inside the signature check and `Address` stays `AccountId`._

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

_Status 2026-12-03: steps 1 and 3 are implemented behind the `pq-accounts` feature (runtime
`pq` module + `pallet-gpn-pq-accounts` rekey map, 8 integration tests green). Step 2 (wallet/CLI)
is filed as GPN-LIST row 362; step 4 needs the owner's key-custody decision; step 5 follows the
dashboard work._

### 6.1 Who sets `pq-accounts`, and when (the flag is OFF, not forgotten)

The feature is off by default **on purpose**: turning it on changes `Signature`
(`runtime/src/lib.rs:108-111`), which changes the transaction format, so it needs a runtime
(WASM) rebuild and a spec bump — never a plain binary release. It is set by the owner, at the
trigger in `docs/design-post-quantum.md` §4 (**a major chain or standards body ships PQ
signatures in production, or credible estimates put a CRQC inside 10 years**), and not before
step 2 (wallet/CLI signing, row 362) exists — otherwise no user could produce an ML-DSA extrinsic.

When the trigger fires, the person doing it runs:

```bash
# 1. build the runtime WITH the feature (this is the "setting")
cargo build --release -p gpn-runtime --features pq-accounts
# 2. rebuild the committed canonical WASM at a new spec_version
cargo run --release -p gpn-node -- build-spec --chain gpn_dev ...   # standard spec build
# 3. enact by governance (2-of-3 committee), then verify on chain
#    system_getRuntimeVersion ⇒ specVersion matches the new one
```

The signal that says the trigger is getting close is already running: `gpn-pq-exposure.timer`
(`scripts/systemd/gpn-pq-exposure.timer`, daily 07:20) measures how much issuance still sits on
curve-addressable keys and raises a triage line above the bound (row 360). So the flag has an
owner, a written condition, and a live instrument — it is not "a flag nobody sets".

**Known transitional wart (row 363):** `pallet-gpn-pq-accounts` is in `construct_runtime!`
unconditionally, so a default build advertises `PqAccounts` extrinsics whose verification half is
not compiled in. They are inert until the feature lands; gate the pallet at the feature boundary
when it is next touched.


---

## 7. What the field says (researched online, 2026-12-03)

Sources read directly: Algorand's post-quantum account documentation (v42 consensus, algod 5.0.0),
arXiv:2501.11798 (blockchain quantum risk assessment, IEEE COMST 2025), and ePrint 2025/1626
("The Grand Challenge of PQC Migration", Dec 2025).

### 7.1 Algorand is the reference implementation, and it solves a trap we had not noticed

Their `pqsig` envelope is scheme-agnostic — `sch` (scheme id), `slt` (one-byte salt), `pk`, `sig` — with
schemes registered and gated by consensus parameters, each with its own fee contribution. **That is
cryptographic agility designed in**, not bolted on: a scheme can be retired later without changing the
transaction format.

**The trap:** a post-quantum address must not also be a valid Ed25519 public key. If it were, a quantum
attacker could derive the Ed25519 private key for that address and spend with an ordinary signature —
defeating the whole point. Algorand avoids this by deriving the address as

```
address = SHA512-256("PQA" || scheme || salt || public key)
```

and searching for a salt that makes the result **off-curve**. The salt exists purely to rule out that
attack, and they note it is a *tooling convention*, not a consensus rule (consensus accepts any salt).

**What this means for GPN:** our account id is a bare sr25519 public key, so we cannot retro-hash
existing accounts. But **new** PQ accounts should be hashed the same way — address = hash(scheme ||
salt || pq_pk), with an off-curve search — rather than "the PQ public key truncated to 32 bytes".
Otherwise we recreate exactly the attack Algorand engineered against.

### 7.2 Rekeying, not replacement, is the consensus answer

Algorand's migration path for existing accounts is rekeying, with PQ accounts living alongside Ed25519
accounts indefinitely. Nothing in the literature recommends a flag day; ePrint 2025/1626 argues that
decentralised migration is blocked less by cryptography than by **incentives** — miners, holders and
exchanges each have a reason to defer, and a migration that requires everyone to act at once never
happens.

**Design consequence for GPN:** the overlap window is not a compromise, it is the only mechanism that
survives contact with real stakeholders. Write it in as permanent, not transitional.

### 7.3 The consensus recommendation across sources

| Recommendation | Source |
|---|---|
| Plan for **hybrid** during transition (classical + PQ), never a hard cut | arXiv:2501.11798; PQCC roadmap |
| Design **agility** in: scheme ids, per-scheme fees, retireable | Algorand v42 |
| **Do not** rely on QKD for a public chain | consensus across the literature |
| Treat **key management and ceremony** as the hard part, not the algorithm | ePrint 2025/1626; Mastercard migration paper |
| Migrate **high-value, low-frequency** keys first | arXiv:2501.11798 |

### 7.4 Two amendments to this design

1. **Add a scheme id and salt to our own PQ envelope from day one** (`sch`, `slt`, `pk`, `sig`), so a
   future scheme (or a weakened one) can be added or retired without a transaction-format change.
2. **New PQ accounts get a hashed, off-curve address** — not a truncated public key. Existing accounts
   migrate by the rekey map in §3.2; the two coexist.
