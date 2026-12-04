//! The pallet-index ABI, pinned.
//!
//! `construct_runtime!` numbers pallets by their position in the list, and that number is the
//! first byte of every `RuntimeCall`. Two different runtimes read those bytes:
//!
//!  * the **canonical WASM** on chain, which *executes* the call, and
//!  * the **native runtime** compiled into `gpn-node`, which *decodes* an extrinsic handed to
//!    `author_submitExtrinsic` before it ever reaches the WASM.
//!
//! Clients (the access point, `gpn_*` tools) encode using the metadata the node serves, i.e. the
//! WASM's numbering. So if a pallet is inserted anywhere but the END of `construct_runtime!`,
//! the native table shifts, decode succeeds against the wrong pallet and the submission dies.
//!
//! That is not hypothetical: 0.3.93 inserted `PqAccounts` at position 8 and every
//! `create_job` with `payment: onchain` failed with
//! `ServerError(1001) Extrinsic has invalid format: Invalid length prefix`
//! (2026-12-04 01:16 UTC, first occurrence in seven days, immediately after the node restarted
//! on 0.3.93). `payment: channel` kept working because it never submits an extrinsic.
//!
//! This test pins the numbering of the published spec-55 WASM. Adding a pallet at the end is
//! fine; moving an existing one is a transaction-format change and needs a spec bump plus a
//! rebuilt canonical WASM.

use frame_support::traits::PalletInfoAccess;

/// (index, expected pallet) in the order of `gpn_runtime` at spec 55.
const CANONICAL: &[(usize, &str)] = &[
    (0, "System"),
    (1, "RandomnessCollectiveFlip"),
    (2, "Timestamp"),
    (3, "Balances"),
    (4, "TransactionPayment"),
    (5, "Sudo"),
    (6, "GpnGovernance"),
    (7, "GpnBridge"),
    (8, "GPUPoW"),
    (9, "GPUAttestation"),
    (10, "Liveness"),
    (11, "ComputeMarketplace"),
    (12, "ProfitabilityOracle"),
    (13, "GPNToken"),
    (14, "GPNTreasury"),
    (15, "ShieldedPool"),
];

fn actual() -> Vec<(usize, String)> {
    use gpn_runtime as rt;
    macro_rules! row {
        ($ty:ty) => {
            (
                <$ty as PalletInfoAccess>::index(),
                <$ty as PalletInfoAccess>::name().to_string(),
            )
        };
    }
    vec![
        row!(rt::System),
        row!(rt::RandomnessCollectiveFlip),
        row!(rt::Timestamp),
        row!(rt::Balances),
        row!(rt::TransactionPayment),
        row!(rt::Sudo),
        row!(rt::GpnGovernance),
        row!(rt::GpnBridge),
        row!(rt::GPUPoW),
        row!(rt::GPUAttestation),
        row!(rt::Liveness),
        row!(rt::ComputeMarketplace),
        row!(rt::ProfitabilityOracle),
        row!(rt::GPNToken),
        row!(rt::GPNTreasury),
        row!(rt::ShieldedPool),
    ]
}

#[test]
fn canonical_pallet_indices_are_unchanged() {
    let got = actual();
    for (i, (want_idx, want_name)) in CANONICAL.iter().enumerate() {
        let (idx, name) = &got[i];
        assert_eq!(
            idx, want_idx,
            "{} is at call index {} but the published WASM has it at {} — every extrinsic \
             encoded from chain metadata will fail to decode (`Invalid length prefix`). \
             A pallet was inserted before it in construct_runtime!; append new pallets at the END.",
            want_name, idx, want_idx
        );
        assert_eq!(&name, want_name, "pallet {} changed identity", want_idx);
    }
}

// Row 363: `PqAccounts` only exists in `construct_runtime!` when the `pq-accounts` feature is
// on, so this half of the ABI pin is gated with it. The 16 published pallets above are pinned in
// both configurations.
#[test]
#[cfg(feature = "pq-accounts")]
fn pq_accounts_is_appended_last_and_never_in_the_middle() {
    use gpn_runtime as rt;
    let idx = <rt::PqAccounts as PalletInfoAccess>::index();
    assert!(
        idx >= 16usize,
        "PqAccounts sits at call index {idx}. The published spec-55 WASM does not contain this \
         pallet at all, so it must be appended after ShieldedPool (index 15); anywhere earlier \
         shifts a pallet the chain does have."
    );
    assert_eq!(
        <rt::PqAccounts as PalletInfoAccess>::index(),
        CANONICAL.len(),
        "PqAccounts must be the last pallet in construct_runtime!"
    );
}
