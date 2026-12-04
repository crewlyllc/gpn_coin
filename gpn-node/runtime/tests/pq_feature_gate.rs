//! Row 363 — the `pq-accounts` feature boundary must gate the pallet, not just the signature.
//!
//! `pallet-gpn-pq-accounts` used to sit in `construct_runtime!` unconditionally, so a
//! **default-feature** node advertised `PqAccounts::authorise_pq_key` / `revoke_pq_key` in its
//! metadata while the verification half (`Signature = pq::GpnSignature`) was not compiled in.
//! A client that trusts the node's metadata can then submit a rekey call that the chain (whose
//! WASM contains no such pallet) rejects as unknown — and a stored key protects nothing until
//! the feature actually lands.
//!
//! Pallet presence must follow the same `#[cfg(feature = "pq-accounts")]` as `Signature`.
//! This test reads the runtime's own metadata, i.e. exactly what `state_getMetadata` serves.

use codec::Encode;

#[test]
fn metadata_pallet_list_follows_the_pq_accounts_feature() {
    let bytes = gpn_runtime::Runtime::metadata().encode();
    let needle = b"PqAccounts";
    let has = bytes.windows(needle.len()).any(|w| w == needle);

    if cfg!(feature = "pq-accounts") {
        assert!(
            has,
            "feature `pq-accounts` is ON but the runtime metadata does not list PqAccounts; \
             the pallet must be present when the feature is enabled"
        );
    } else {
        assert!(
            !has,
            "the default build advertises `PqAccounts` in metadata while the verification half \
             (`pq::GpnSignature`) is not compiled in: a client that trusts metadata can submit \
             a rekey call the chain rejects as unknown. The pallet's presence must follow the \
             feature (row 363)."
        );
    }
}
