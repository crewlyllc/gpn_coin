//! Spec 43 — GPU identity + one-GPU-one-provider enforcement.
//!
//! **No economics change.** `MinAttestationStake` and `deposit_stake` are
//! untouched (identity + reputation, not capital, are the gate); staking
//! remains an optional reward booster exactly as before. This suite pins that.
//!
//! It also exercises the storage migration: existing attestations keep their
//! (legacy, model+VRAM) fingerprint and are *grandfathered* into `GpuOwner`
//! — never retro-rejected — while the second run is a no-op.

use frame_support::traits::{OnRuntimeUpgrade, StorageVersion};
use gpn_runtime::{
    migrations::GrandfatherGpuOwner, AccountId, GPUAttestation, RequireGpuIdentity, Runtime,
    System, VERSION,
};
use pallet_gpu_attestation::{AttestationRecord, AttestationTier};
use sp_runtime::BuildStorage;

fn acct(raw: u8) -> AccountId {
    AccountId::new([raw; 32])
}

fn new_test_ext() -> sp_io::TestExternalities {
    let storage = frame_system::GenesisConfig::<Runtime>::default()
        .build_storage()
        .expect("system genesis");
    let mut ext: sp_io::TestExternalities = storage.into();
    ext.execute_with(|| System::set_block_number(1));
    ext
}

fn record(hash: [u8; 32]) -> AttestationRecord {
    AttestationRecord {
        submitted_at: 1,
        gpu_info_hash: hash,
        challenge_response: [1u8; 32],
        gpu_count: 1,
        compute_gflops: 1_000,
        tier: AttestationTier::Bronze,
        missed_count: 0,
    }
}

/// Pins the source tree's spec version so a `set_code` cannot be prepared
/// against a stale build. Bump this **in the same commit** as the runtime
/// `spec_version`, deliberately.
///
/// 48 zero existential deposit · 49 entry call unconditionally `Pays::No`
/// 50 unsigned proof-of-work entry · 51 `provides` tag on the unsigned entry
/// (an unsigned extrinsic without a tag is rejected by the pool: "No tags
/// provided") · 52 every provider-owned job transition is fee-free, so a
/// zero-balance provider can walk accept -> start -> submit -> complete
/// (#205; the pool checks `pays_fee` per call, so accept alone was not enough)
/// · 53 `register_provider` (call_index 0) is `Pays::No` — the last paid path
/// to registration, so no registration path can charge a fee (#231).
/// · 54 a refused unsigned entry is reported as its real reason
/// (`InvalidTransaction::Custom(n)`) instead of `BadProof` => "Transaction has
/// a bad signature" (#243).
/// · 55 free entry is repeatable once per `FreeEntryCooldown` (5 760 blocks) per
/// GPU fingerprint — `FreeEntryGpuLastEntry` + `FreeEntryGpuRateLimited` (#251).
/// · 56 post-quantum accounts: ML-DSA-65 signatures + `PqAccounts` pallet (#428).
/// · 57 chain-side PQ channel settle: `close_channel_v2`/`force_close_channel_v2` + `verify_ext` (#429).
#[test]
fn spec_version_matches_live_chain() {
    assert_eq!(VERSION.spec_version, 57);
}

/// `testnet-no-stake` actually flips the runtime constant to zero; the default
/// build keeps the owner-decided placeholder (never silently zero).
#[cfg(feature = "testnet-no-stake")]
#[test]
fn testnet_build_has_zero_minimum_stake() {
    assert_eq!(
        <Runtime as pallet_gpu_attestation::Config>::MinAttestationStake::get(),
        0,
        "testnet-no-stake must pin the minimum to 0"
    );
}

#[cfg(not(feature = "testnet-no-stake"))]
#[test]
fn default_build_attests_with_no_stake() {
    // Owner decision 2026-11-04: the stake is 0 on every network. The premise
    // ("no staking prerequisite to earn") has no network qualifier, so a mainnet
    // stake would make it false. Staking remains opt-in for tier/rewards only.
    assert_eq!(
        <Runtime as pallet_gpu_attestation::Config>::MinAttestationStake::get(),
        0,
        "attestation must be free on mainnet too"
    );
}

/// Mainnet requires hardware identity; the lenient testnet feature does not.
#[cfg(not(feature = "testnet-lenient-identity"))]
#[test]
fn mainnet_requires_gpu_identity() {
    assert!(RequireGpuIdentity::get());
}

#[cfg(feature = "testnet-lenient-identity")]
#[test]
fn testnet_build_may_relax_gpu_identity() {
    assert!(!RequireGpuIdentity::get());
}

#[test]
fn migration_grandfathers_existing_attestations() {
    new_test_ext().execute_with(|| {
        let alice = acct(1);
        let bob = acct(2);
        let zero = acct(3);
        // Legacy records: model+VRAM digests, one of them a shared collision.
        pallet_gpu_attestation::Attestations::<Runtime>::insert(alice.clone(), record([0xAA; 32]));
        pallet_gpu_attestation::Attestations::<Runtime>::insert(bob.clone(), record([0xAA; 32]));
        pallet_gpu_attestation::Attestations::<Runtime>::insert(zero.clone(), record([0u8; 32]));
        assert_eq!(
            StorageVersion::get::<GPUAttestation>(),
            StorageVersion::new(0)
        );

        GrandfatherGpuOwner::<Runtime>::on_runtime_upgrade();

        // Records are untouched (grandfathered, not rewritten).
        assert_eq!(
            pallet_gpu_attestation::Attestations::<Runtime>::get(&alice)
                .unwrap()
                .gpu_info_hash,
            [0xAA; 32]
        );
        assert!(pallet_gpu_attestation::Attestations::<Runtime>::get(&zero).is_some());

        // First writer wins the shared legacy digest; the zero key is never owned.
        let owner = pallet_gpu_attestation::GpuOwner::<Runtime>::get([0xAA; 32]);
        assert!(owner == Some(alice) || owner == Some(bob));
        assert_eq!(
            pallet_gpu_attestation::GpuOwner::<Runtime>::get([0u8; 32]),
            None
        );

        // Stamped, so a re-run cannot churn storage.
        assert_eq!(
            StorageVersion::get::<GPUAttestation>(),
            StorageVersion::new(1)
        );
        GrandfatherGpuOwner::<Runtime>::on_runtime_upgrade();
        assert_eq!(
            pallet_gpu_attestation::GpuOwner::<Runtime>::get([0xAA; 32]),
            owner
        );
    });
}
