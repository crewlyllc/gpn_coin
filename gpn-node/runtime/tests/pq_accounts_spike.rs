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
