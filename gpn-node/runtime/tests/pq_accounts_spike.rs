//! PQ accounts spike — an ML-DSA extrinsic is accepted end to end by `Checkable::check`, and
//! sr25519 extrinsics are unchanged. Rows 357/358 (0.3.93 batch).
//!
//! Run with: `cargo test -p gpn-runtime --release --features pq-accounts --test pq_accounts_spike`
//! The feature is OFF by default and the runtime `Signature` alias is unchanged without it.
#![cfg(feature = "pq-accounts")]

use codec::Encode;
use gpn_runtime::{
    pq, AccountId, Runtime, RuntimeCall, Signature, SignedExtra, UncheckedExtrinsic,
};
use sp_core::Pair as _;
use sp_runtime::generic::{ExtrinsicFormat, SignedPayload};
use sp_runtime::traits::Checkable;
use sp_runtime::traits::IdentityLookup;
use sp_runtime::BuildStorage;

fn new_test_ext() -> sp_io::TestExternalities {
    let storage = frame_system::GenesisConfig::<Runtime>::default()
        .build_storage()
        .expect("system genesis");
    let mut ext: sp_io::TestExternalities = storage.into();
    ext.execute_with(|| frame_system::Pallet::<Runtime>::set_block_number(1));
    ext
}

fn extra() -> SignedExtra {
    (
        frame_system::CheckSpecVersion::<Runtime>::new(),
        frame_system::CheckTxVersion::<Runtime>::new(),
        frame_system::CheckGenesis::<Runtime>::new(),
        frame_system::CheckEra::<Runtime>::from(sp_runtime::generic::Era::immortal()),
        frame_system::CheckNonce::<Runtime>::from(0u32),
        frame_system::CheckWeight::<Runtime>::default(),
        pallet_transaction_payment::ChargeTransactionPayment::<Runtime>::from(0u128),
    )
}

fn remark() -> RuntimeCall {
    RuntimeCall::System(frame_system::Call::remark {
        remark: b"pq spike".to_vec(),
    })
}

/// Exactly the payload `Checkable::check` will verify: SCALE of the signed payload, hashed with
/// blake2-256 when longer than 256 bytes (the same rule the extrinsic applies).
fn signing_payload(call: &RuntimeCall) -> Vec<u8> {
    let raw = SignedPayload::<RuntimeCall, SignedExtra>::new(call.clone(), extra())
        .expect("payload")
        .encode();
    if raw.len() > 256 {
        sp_io::hashing::blake2_256(&raw).to_vec()
    } else {
        raw
    }
}

#[test]
fn ml_dsa_extrinsic_is_accepted_and_bound_to_its_hashed_offcurve_address() {
    new_test_ext().execute_with(|| {
        let sk = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&ml_dsa::Seed::from([42u8; 32]));
        let mut pk = [0u8; pq::ML_DSA_65_PK_LEN];
        pk.copy_from_slice(sk.expanded_key().verifying_key().encode().as_slice());

        let (salt, account) = pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
        assert!(!pq::is_curve_point(&account), "address must be off-curve");

        let call = remark();
        let payload = signing_payload(&call);

        let mut sig = [0u8; pq::ML_DSA_65_SIG_LEN];
        sig.copy_from_slice(
            sk.expanded_key()
                .sign_deterministic(&payload, b"")
                .expect("sign")
                .encode()
                .as_slice(),
        );

        let signature = Signature::MlDsa65 {
            sch: pq::PQ_SCHEME_ML_DSA_65,
            slt: salt,
            pk,
            sig,
        };
        let xt = UncheckedExtrinsic::new_signed(call, account.clone(), signature, extra());
        let checked = xt
            .check(&IdentityLookup::<AccountId>::default())
            .expect("ML-DSA extrinsic accepted");
        match checked.format {
            ExtrinsicFormat::Signed(who, _) => assert_eq!(who, account),
            _ => panic!("expected a signed extrinsic"),
        }
    });
}

#[test]
fn tampered_ml_dsa_payload_is_rejected_by_the_extrinsic_check() {
    new_test_ext().execute_with(|| {
        let sk = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&ml_dsa::Seed::from([43u8; 32]));
        let mut pk = [0u8; pq::ML_DSA_65_PK_LEN];
        pk.copy_from_slice(sk.expanded_key().verifying_key().encode().as_slice());
        let (salt, account) = pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");

        let call = remark();
        let payload = signing_payload(&call);

        let mut sig = [0u8; pq::ML_DSA_65_SIG_LEN];
        sig.copy_from_slice(
            sk.expanded_key()
                .sign_deterministic(&payload, b"")
                .expect("sign")
                .encode()
                .as_slice(),
        );
        let signature = Signature::MlDsa65 {
            sch: pq::PQ_SCHEME_ML_DSA_65,
            slt: salt,
            pk,
            sig,
        };

        // Same signature, different call => different payload => BadProof.
        let other = RuntimeCall::System(frame_system::Call::remark {
            remark: b"tampered".to_vec(),
        });
        let xt = UncheckedExtrinsic::new_signed(other, account, signature, extra());
        assert!(
            xt.check(&IdentityLookup::<AccountId>::default()).is_err(),
            "a signature over a different payload must be rejected"
        );
    });
}

#[test]
fn sr25519_extrinsic_still_works_unchanged() {
    new_test_ext().execute_with(|| {
        let pair = sp_core::sr25519::Pair::from_seed(&[7u8; 32]);
        let account = AccountId::new(pair.public().0);

        let call = remark();
        let payload = signing_payload(&call);
        let signature = Signature::Sr25519(pair.sign(&payload));

        let xt = UncheckedExtrinsic::new_signed(call, account.clone(), signature, extra());
        let checked = xt
            .check(&IdentityLookup::<AccountId>::default())
            .expect("sr25519 still accepted");
        match checked.format {
            ExtrinsicFormat::Signed(who, _) => assert_eq!(who, account),
            _ => panic!("expected a signed extrinsic"),
        }
    });
}

#[test]
fn a_pq_signature_cannot_claim_someone_elses_account() {
    new_test_ext().execute_with(|| {
        let sk = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&ml_dsa::Seed::from([44u8; 32]));
        let mut pk = [0u8; pq::ML_DSA_65_PK_LEN];
        pk.copy_from_slice(sk.expanded_key().verifying_key().encode().as_slice());
        let (salt, _own_account) =
            pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");

        let call = remark();
        let payload = signing_payload(&call);
        let mut sig = [0u8; pq::ML_DSA_65_SIG_LEN];
        sig.copy_from_slice(
            sk.expanded_key()
                .sign_deterministic(&payload, b"")
                .expect("sign")
                .encode()
                .as_slice(),
        );
        let signature = Signature::MlDsa65 {
            sch: pq::PQ_SCHEME_ML_DSA_65,
            slt: salt,
            pk,
            sig,
        };

        // Name a victim account instead of the one derived from this key.
        let victim = AccountId::new([1u8; 32]);
        let xt = UncheckedExtrinsic::new_signed(call, victim, signature, extra());
        assert!(
            xt.check(&IdentityLookup::<AccountId>::default()).is_err(),
            "a key must not be able to spend from an account it does not derive"
        );
    });
}

// ── Row 357, second half: the rekey map (§3.2) ────────────────────────────────────────────────
//
// A pre-existing account was born as an sr25519 key, so its address is that public key. It cannot
// "become" a PQ account's hashed address. Rekeying stores `Account → authorised PQ key` and the
// runtime then accepts either signature — the address never changes and the old key keeps working.

fn ml_dsa_key(
    seed: u8,
) -> (
    ml_dsa::SigningKey<ml_dsa::MlDsa65>,
    [u8; pq::ML_DSA_65_PK_LEN],
) {
    let sk = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&ml_dsa::Seed::from([seed; 32]));
    let mut pk = [0u8; pq::ML_DSA_65_PK_LEN];
    pk.copy_from_slice(sk.expanded_key().verifying_key().encode().as_slice());
    (sk, pk)
}

fn ml_dsa_sign(
    sk: &ml_dsa::SigningKey<ml_dsa::MlDsa65>,
    salt: u8,
    pk: [u8; pq::ML_DSA_65_PK_LEN],
    payload: &[u8],
) -> Signature {
    let mut sig = [0u8; pq::ML_DSA_65_SIG_LEN];
    sig.copy_from_slice(
        sk.expanded_key()
            .sign_deterministic(payload, b"")
            .expect("sign")
            .encode()
            .as_slice(),
    );
    Signature::MlDsa65 {
        sch: pq::PQ_SCHEME_ML_DSA_65,
        slt: salt,
        pk,
        sig,
    }
}

/// Authorise a PQ key for `who` **through the pallet call**, signed by `who` — the same shape a
/// real account uses on chain.
fn authorise(
    who: &AccountId,
    sch: u8,
    salt: u8,
    pk: &[u8],
) -> Result<(), sp_runtime::DispatchError> {
    type MaxPk = sp_runtime::traits::ConstU32<4096>;
    let pk: sp_runtime::BoundedVec<u8, MaxPk> =
        sp_runtime::BoundedVec::try_from(pk.to_vec()).expect("bounded");
    gpn_runtime::PqAccounts::authorise_pq_key(
        gpn_runtime::RuntimeOrigin::signed(who.clone()),
        sch,
        salt,
        pk,
    )
}

#[test]
fn rekeyed_account_accepts_ml_dsa_signature_without_changing_its_address() {
    new_test_ext().execute_with(|| {
        // A legacy (sr25519-born) account: its address IS its classical public key.
        let pair = sp_core::sr25519::Pair::from_seed(&[21u8; 32]);
        let account = AccountId::new(pair.public().0);

        let (sk, pk) = ml_dsa_key(31);
        let (salt, _pq_address) =
            pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
        assert!(authorise(&account, pq::PQ_SCHEME_ML_DSA_65, salt, &pk).is_ok());

        // The address did not change and the map is keyed by it.
        assert_eq!(account, AccountId::new(pair.public().0));
        let stored = gpn_runtime::PqAccounts::authorised_key(&account).expect("authorised");
        assert_eq!(stored.sch, pq::PQ_SCHEME_ML_DSA_65);
        assert_eq!(stored.slt, salt);
        assert_eq!(stored.pk.as_slice(), &pk);

        // An ML-DSA signature from the authorised key now signs for the SAME address.
        let call = remark();
        let payload = signing_payload(&call);
        let signature = ml_dsa_sign(&sk, salt, pk, &payload);
        let xt = UncheckedExtrinsic::new_signed(call, account.clone(), signature, extra());
        let checked = xt
            .check(&IdentityLookup::<AccountId>::default())
            .expect("rekeyed account's ML-DSA signature accepted");
        match checked.format {
            ExtrinsicFormat::Signed(who, _) => assert_eq!(who, account),
            _ => panic!("expected a signed extrinsic"),
        }
    });
}

#[test]
fn sr25519_extrinsic_still_works_on_a_rekeyed_account() {
    new_test_ext().execute_with(|| {
        let pair = sp_core::sr25519::Pair::from_seed(&[22u8; 32]);
        let account = AccountId::new(pair.public().0);

        let (_sk, pk) = ml_dsa_key(32);
        let (salt, _) = pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
        assert!(authorise(&account, pq::PQ_SCHEME_ML_DSA_65, salt, &pk).is_ok());

        // §3.2 "the old key keeps working": nobody is locked out by rekeying.
        let call = remark();
        let payload = signing_payload(&call);
        let signature = Signature::Sr25519(pair.sign(&payload));
        let xt = UncheckedExtrinsic::new_signed(call, account.clone(), signature, extra());
        let checked = xt
            .check(&IdentityLookup::<AccountId>::default())
            .expect("classical signature still accepted after rekey");
        match checked.format {
            ExtrinsicFormat::Signed(who, _) => assert_eq!(who, account),
            _ => panic!("expected a signed extrinsic"),
        }
    });
}

#[test]
fn rekey_signed_by_a_wrong_key_is_rejected() {
    new_test_ext().execute_with(|| {
        // The victim never rekeys.
        let victim_pair = sp_core::sr25519::Pair::from_seed(&[23u8; 32]);
        let victim = AccountId::new(victim_pair.public().0);

        // An attacker authorises their own PQ key (for their own account — legitimate) …
        let attacker_pair = sp_core::sr25519::Pair::from_seed(&[24u8; 32]);
        let attacker = AccountId::new(attacker_pair.public().0);
        let (attacker_sk, attacker_pk) = ml_dsa_key(33);
        let (salt, _) =
            pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &attacker_pk).expect("salt");
        assert!(authorise(&attacker, pq::PQ_SCHEME_ML_DSA_65, salt, &attacker_pk).is_ok());

        // … and then presents that signature naming the victim. The map is keyed by the account,
        // so the victim has no authorised PQ key and the extrinsic must fail.
        let call = remark();
        let payload = signing_payload(&call);
        let signature = ml_dsa_sign(&attacker_sk, salt, attacker_pk, &payload);
        let xt = UncheckedExtrinsic::new_signed(call, victim.clone(), signature, extra());
        assert!(
            xt.check(&IdentityLookup::<AccountId>::default()).is_err(),
            "a PQ key authorised by another account must not spend from this one"
        );
        assert!(gpn_runtime::PqAccounts::authorised_key(&victim).is_none());
    });
}

#[test]
fn authorise_rejects_unknown_scheme_and_wrong_key_length() {
    new_test_ext().execute_with(|| {
        let pair = sp_core::sr25519::Pair::from_seed(&[25u8; 32]);
        let account = AccountId::new(pair.public().0);

        let (_sk, pk) = ml_dsa_key(34);
        let (salt, _) = pq::find_offcurve_salt(pq::PQ_SCHEME_ML_DSA_65, &pk).expect("salt");
        assert!(
            authorise(&account, 0xEE, salt, &pk).is_err(),
            "unknown scheme id must be rejected by name"
        );
        assert_eq!(
            authorise(&account, 0xEE, salt, &pk).unwrap_err(),
            pallet_gpn_pq_accounts::Error::<Runtime>::UnknownScheme.into(),
            "the rejection is the named UnknownScheme error, not a generic failure"
        );
        assert!(
            authorise(&account, pq::PQ_SCHEME_ML_DSA_65, salt, &pk[..32]).is_err(),
            "a truncated key must not be stored"
        );
        assert!(gpn_runtime::PqAccounts::authorised_key(&account).is_none());
    });
}
