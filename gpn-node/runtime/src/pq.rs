//! Post-quantum accounts — ML-DSA-65 signature variant and hashed, off-curve addresses.
//!
//! Feature-flagged spike (`--features pq-accounts`), per `docs/design-pq-accounts.md` §3/§6
//! and `docs/design-post-quantum.md` §7.4. Nothing here is active in a default build: the
//! runtime's `Signature` alias stays `sp_runtime::MultiSignature` unless the feature is on,
//! so the committed canonical WASM and every existing signer are untouched.
//!
//! Two design points, both taken from the research pass:
//!
//! 1. **The envelope is `{sch, slt, pk, sig}`** (Algorand's `pqsig` shape), not `{pk, sig}`.
//!    A scheme id and salt from day one means a future scheme (or a retirement) costs no
//!    transaction-format change. `slt` is a one-byte salt with a single job: make the account
//!    id land **off-curve**.
//!
//! 2. **A PQ account's address is a hash, never a truncated key**:
//!    `address = blake2_256("PQA" || scheme || salt || pk)`. If the address were also a valid
//!    sr25519/Ed25519 public key, a quantum attacker could derive that curve's private key for
//!    the address and spend with an ordinary signature — defeating the migration. The salt is
//!    searched until the resulting account id does not decompress to a valid Ed25519 point.
//!
//! Because the address is derived from the key material inside the signature, verification is
//! **stateless for a PQ-native account**: `Verify::verify` can check an ML-DSA signature without
//! reading storage. That is what makes this variant wireable at the `UncheckedExtrinsic` level at
//! all. A *pre-existing* (sr25519-born) account cannot change its address, so its PQ key cannot
//! derive it — that second signing path is bounded by the rekey map in
//! `pallet-gpn-pq-accounts` (`AuthorisedKeys`), which `verify` consults when the derived address
//! is not the signer.

use alloc::vec::Vec;
use codec::{Decode, DecodeWithMemTracking, Encode};
use scale_info::TypeInfo;
use sp_core::{ecdsa, ed25519, sr25519};
use sp_runtime::traits::{IdentifyAccount, Lazy, Verify};

use crate::AccountId;

/// Scheme id for ML-DSA-65 (FIPS 204). Scheme 0 is reserved for "none".
pub const PQ_SCHEME_ML_DSA_65: u8 = 1;

/// FIPS 204 ML-DSA-65 public key length, measured (`ml-dsa 0.1.2`).
pub const ML_DSA_65_PK_LEN: usize = 1952;
/// FIPS 204 ML-DSA-65 signature length, measured (`ml-dsa 0.1.2`).
pub const ML_DSA_65_SIG_LEN: usize = 3309;

/// Domain separator for address derivation ("Post-Quantum Account").
pub const PQ_ADDRESS_DOMAIN: &[u8; 3] = b"PQA";

/// The account id a PQ key controls: `blake2_256("PQA" || scheme || salt || pk)`.
///
/// This is the whole address rule. It is a hash of the key material, so the address can never
/// be mistaken for — or attacked as — a curve public key, because it is not one.
pub fn pq_account_id(scheme: u8, salt: u8, pk: &[u8]) -> AccountId {
    let mut buf: Vec<u8> = Vec::with_capacity(PQ_ADDRESS_DOMAIN.len() + 2 + pk.len());
    buf.extend_from_slice(PQ_ADDRESS_DOMAIN);
    buf.push(scheme);
    buf.push(salt);
    buf.extend_from_slice(pk);
    AccountId::new(sp_io::hashing::blake2_256(&buf))
}

/// Is this 32-byte value a valid compressed Ed25519 point (i.e. a usable curve public key)?
///
/// `true` means *on* curve — an account id like that would be spendable by whoever holds the
/// Ed25519 private key for it, which is exactly the hazard the salt exists to remove.
pub fn is_curve_point(account: &AccountId) -> bool {
    ed25519_dalek::VerifyingKey::from_bytes(account.as_ref()).is_ok()
}

/// Search salt 0..=255 for an account id that is **not** a valid Ed25519 point.
///
/// Returns `None` only if all 256 salts produce curve points (probability ~2^-256 per key).
pub fn find_offcurve_salt(scheme: u8, pk: &[u8]) -> Option<(u8, AccountId)> {
    for salt in 0u8..=255 {
        let account = pq_account_id(scheme, salt, pk);
        if !is_curve_point(&account) {
            return Some((salt, account));
        }
    }
    None
}

/// One entry in the post-quantum scheme registry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PqScheme {
    /// Wire scheme id, carried in the signature envelope.
    pub id: u8,
    /// Human name, for logs and error text.
    pub name: &'static str,
    /// Public-key length this scheme signs with.
    pub pk_len: usize,
}

/// Schemes this runtime implements, in one table.
///
/// Onboarding a scheme — or retiring a weakened one — is an edit to this table: the envelope
/// (`{sch, slt, pk, sig}`), the address rule and the `UncheckedExtrinsic` format all stay as
/// they are. That agility is the reason `sch` is in the envelope from day one. A scheme is only
/// listed once its verification exists, so an id present here always verifies.
pub const PQ_SCHEMES: &[PqScheme] = &[PqScheme {
    id: PQ_SCHEME_ML_DSA_65,
    name: "ML-DSA-65",
    pk_len: ML_DSA_65_PK_LEN,
}];

/// Look a scheme id up in `table`. `None` means "not a scheme this runtime accepts" — the named
/// rejection the pallet surfaces as `Error::UnknownScheme`.
pub fn lookup_scheme(table: &[PqScheme], sch: u8) -> Option<&PqScheme> {
    table.iter().find(|s| s.id == sch)
}

/// Verify an ML-DSA-65 signature over `msg` with `pk`. Stateless; no host RNG needed.
pub fn verify_ml_dsa_65(msg: &[u8], pk: &[u8], sig: &[u8]) -> bool {
    use ml_dsa::signature::Verifier as _;

    let enc_pk = match ml_dsa::EncodedVerifyingKey::<ml_dsa::MlDsa65>::try_from(pk) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let enc_sig = match ml_dsa::EncodedSignature::<ml_dsa::MlDsa65>::try_from(sig) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(sig) = ml_dsa::Signature::<ml_dsa::MlDsa65>::decode(&enc_sig) else {
        return false;
    };
    let vk = ml_dsa::VerifyingKey::<ml_dsa::MlDsa65>::decode(&enc_pk);
    vk.verify(msg, &sig).is_ok()
}

/// Signer carried alongside the signature, so `UncheckedExtrinsic` can keep
/// `Address = AccountId` unchanged for every scheme.
#[derive(Clone, Eq, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo, Debug)]
pub struct GpnSigner(pub AccountId);

impl IdentifyAccount for GpnSigner {
    type AccountId = AccountId;
    fn into_account(self) -> AccountId {
        self.0
    }
}

/// GPN's signing enum: the three classical variants plus ML-DSA-65 behind an envelope that
/// carries its scheme id and salt.
///
/// SCALE layout: `0x00` Ed25519 | `0x01` Sr25519 | `0x02` Ecdsa | `0x03` MlDsa65{sch,slt,pk,sig}.
/// Existing variants keep their exact current encoding, so a classical extrinsic is byte-identical
/// to today's.
// The PQ variant is inherently ~5 KB (measured: pk 1,952 B + sig 3,309 B). The size spread
// between variants is the point, not an accident — the fee model must price it by bytes.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Eq, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo, Debug)]
pub enum GpnSignature {
    /// An Ed25519 signature.
    Ed25519(ed25519::Signature),
    /// An Sr25519 signature (the chain's native scheme; stays valid forever).
    Sr25519(sr25519::Signature),
    /// An ECDSA signature (Blake2-256 of the compressed pubkey is the account).
    Ecdsa(ecdsa::Signature),
    /// ML-DSA-65, with the post-quantum envelope `{sch, slt, pk, sig}`.
    MlDsa65 {
        /// Scheme id — `PQ_SCHEME_ML_DSA_65` today; unknown ids simply fail to verify.
        sch: u8,
        /// Off-curve salt that participates in the address derivation.
        slt: u8,
        /// FIPS 204 public key.
        pk: [u8; ML_DSA_65_PK_LEN],
        /// FIPS 204 signature.
        sig: [u8; ML_DSA_65_SIG_LEN],
    },
}

impl Verify for GpnSignature {
    type Signer = GpnSigner;

    fn verify<L: Lazy<[u8]>>(&self, mut msg: L, signer: &AccountId) -> bool {
        let who: [u8; 32] = *signer.as_ref();
        match self {
            Self::Ed25519(sig) => sig.verify(msg, &who.into()),
            Self::Sr25519(sig) => sig.verify(msg, &who.into()),
            Self::Ecdsa(sig) => {
                let m = sp_io::hashing::blake2_256(msg.get());
                matches!(
                    sp_io::crypto::secp256k1_ecdsa_recover_compressed(sig.as_ref(), &m),
                    Ok(pubkey) if sp_io::hashing::blake2_256(&pubkey) == who
                )
            }
            Self::MlDsa65 { sch, slt, pk, sig } => {
                // Only schemes in the registry are acceptable; an unregistered id fails closed
                // (the pallet names it `UnknownScheme`, this trait can only answer yes/no).
                if lookup_scheme(PQ_SCHEMES, *sch).is_none() {
                    return false;
                }
                // The address is derived from the envelope itself, so a signature under a
                // different key simply does not match a PQ-native signer.
                if pq_account_id(*sch, *slt, pk) == *signer {
                    return verify_ml_dsa_65(msg.get(), pk, sig);
                }
                // Rekeyed legacy account (§3.2): its address was born as a classical key, so
                // the PQ key cannot derive it. Accept the signature only if this account has
                // authorised exactly this envelope — the map lookup is what bounds it.
                match crate::PqAccounts::authorised_key(signer) {
                    Some(k)
                        if k.sch == *sch && k.slt == *slt && k.pk.as_slice() == pk.as_slice() =>
                    {
                        verify_ml_dsa_65(msg.get(), pk, sig)
                    }
                    _ => false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keypair(seed: u8) -> (ml_dsa::SigningKey<ml_dsa::MlDsa65>, [u8; ML_DSA_65_PK_LEN]) {
        let sk = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&ml_dsa::Seed::from([seed; 32]));
        let pk_enc = sk.expanded_key().verifying_key().encode();
        let mut pk = [0u8; ML_DSA_65_PK_LEN];
        pk.copy_from_slice(pk_enc.as_slice());
        (sk, pk)
    }

    #[test]
    fn a_second_scheme_costs_a_registry_row_not_a_format_change() {
        // A dummy id, exactly as a future SLH-DSA/Falcon entry would appear. The envelope struct
        // does not change: the same `MlDsa65{sch,slt,pk,sig}` encodes and decodes a new scheme,
        // and the scheme id moves the derived address. Nothing but the registry row is new.
        const DUMMY: u8 = 0x7E;
        let mut table = PQ_SCHEMES.to_vec();
        table.push(PqScheme {
            id: DUMMY,
            name: "dummy-test-scheme",
            pk_len: ML_DSA_65_PK_LEN,
        });
        assert!(
            lookup_scheme(&table, DUMMY).is_some(),
            "a registered scheme is found"
        );
        assert!(
            lookup_scheme(PQ_SCHEMES, DUMMY).is_none(),
            "an unregistered id is refused until its row exists"
        );

        let pk = [3u8; ML_DSA_65_PK_LEN];
        let mut sig = [0u8; ML_DSA_65_SIG_LEN];
        sig[0] = 9;
        let env = GpnSignature::MlDsa65 {
            sch: DUMMY,
            slt: 5,
            pk,
            sig,
        };
        let bytes = env.encode();
        let decoded = GpnSignature::decode(&mut &bytes[..])
            .expect("the existing envelope decodes a scheme it did not know");
        assert_eq!(
            decoded, env,
            "wire format carries the scheme id through unchanged"
        );
        assert_ne!(
            pq_account_id(PQ_SCHEME_ML_DSA_65, 5, &pk),
            pq_account_id(DUMMY, 5, &pk),
            "one key under two schemes is two distinct accounts"
        );
    }

    #[test]
    fn address_is_a_hash_and_lands_off_curve() {
        let (_sk, pk) = keypair(7);
        let (salt, account) = find_offcurve_salt(PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
        assert!(
            !is_curve_point(&account),
            "derived address must not be a curve point"
        );
        let acc_bytes: &[u8; 32] = account.as_ref();
        assert_ne!(
            acc_bytes,
            &pk[..32],
            "address must never be a truncated key"
        );
        assert_eq!(account, pq_account_id(PQ_SCHEME_ML_DSA_65, salt, &pk));
    }

    #[test]
    fn channel_auth_verify_ext_accepts_ml_dsa65_and_keeps_sr25519() {
        use crate::Sr25519ChannelAuth;
        use pallet_compute_marketplace::ChannelSignatureVerifier;
        sp_io::TestExternalities::default().execute_with(|| {
            let (sk, pk) = keypair(17);
            let (salt, account) = find_offcurve_salt(PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
            let payload = [0x5Au8; 32];
            let sig_enc = sk
                .expanded_key()
                .sign_deterministic(&payload, b"")
                .expect("sign")
                .encode();
            let mut sig = [0u8; ML_DSA_65_SIG_LEN];
            sig.copy_from_slice(sig_enc.as_slice());
            let env = GpnSignature::MlDsa65 {
                sch: PQ_SCHEME_ML_DSA_65,
                slt: salt,
                pk,
                sig,
            };
            let bytes = env.encode();
            assert_eq!(bytes.len(), 3 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN);
            assert!(
                Sr25519ChannelAuth::verify_ext(&account, &payload, &bytes),
                "a SCALE-encoded ML-DSA-65 envelope must verify for its account"
            );
            assert!(!Sr25519ChannelAuth::verify_ext(
                &account,
                &[0x5Bu8; 32],
                &bytes
            ));
            let mut bad = bytes.clone();
            *bad.last_mut().unwrap() ^= 1;
            assert!(!Sr25519ChannelAuth::verify_ext(&account, &payload, &bad));
            // The raw 64-byte classical form still verifies unchanged.
            use sp_core::crypto::Pair as _;
            let pair = sp_core::sr25519::Pair::from_seed_slice(&[3u8; 32]).unwrap();
            let sig64 = pair.sign(&payload).0;
            let who = AccountId::from(pair.public().0);
            assert!(Sr25519ChannelAuth::verify_ext(&who, &payload, &sig64));
        });
    }

    #[test]
    fn ml_dsa_signature_verifies_and_rejects_tampering() {
        // `Verify` consults `PqAccounts::authorised_key` when the derived address is not the
        // signer, so even the rejection paths need storage; run inside externalities.
        sp_io::TestExternalities::default().execute_with(|| {
            let (sk, pk) = keypair(9);
            let (salt, account) = find_offcurve_salt(PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
            let msg = b"gpn pq spike payload";
            let sig_enc = sk
                .expanded_key()
                .sign_deterministic(msg, b"")
                .expect("sign")
                .encode();
            let mut sig = [0u8; ML_DSA_65_SIG_LEN];
            sig.copy_from_slice(sig_enc.as_slice());

            let good = GpnSignature::MlDsa65 {
                sch: PQ_SCHEME_ML_DSA_65,
                slt: salt,
                pk,
                sig,
            };
            assert!(
                good.verify(msg.as_slice(), &account),
                "valid ML-DSA signature must verify"
            );

            // Tampered payload.
            assert!(!good.verify(b"gpn pq spike payloaX".as_slice(), &account));

            // Tampered signature.
            let mut bad_sig = sig;
            bad_sig[0] ^= 1;
            let tampered = GpnSignature::MlDsa65 {
                sch: PQ_SCHEME_ML_DSA_65,
                slt: salt,
                pk,
                sig: bad_sig,
            };
            assert!(!tampered.verify(msg.as_slice(), &account));

            // A different key cannot claim this account.
            let (sk2, pk2) = keypair(11);
            let sig2_enc = sk2
                .expanded_key()
                .sign_deterministic(msg, b"")
                .expect("sign")
                .encode();
            let mut sig2 = [0u8; ML_DSA_65_SIG_LEN];
            sig2.copy_from_slice(sig2_enc.as_slice());
            let wrong_key = GpnSignature::MlDsa65 {
                sch: PQ_SCHEME_ML_DSA_65,
                slt: salt,
                pk: pk2,
                sig: sig2,
            };
            assert!(
                !wrong_key.verify(msg.as_slice(), &account),
                "wrong key must be rejected"
            );

            // An unknown scheme id is rejected by name (no silent downgrade).
            let unknown = GpnSignature::MlDsa65 {
                sch: 0xEE,
                slt: salt,
                pk,
                sig,
            };
            assert!(
                !unknown.verify(msg.as_slice(), &account),
                "unknown scheme id must be rejected"
            );
        });
    }
}
