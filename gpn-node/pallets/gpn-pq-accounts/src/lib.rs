//! # GPN PQ Accounts Pallet — the rekey map for post-quantum accounts
//!
//! Row 357 (`docs/design-pq-accounts.md` §3.2). A Substrate `AccountId32` **is** the public
//! key, so an account cannot change its address to a post-quantum one. Rekeying is the
//! Algorand shape: the account submits **one** extrinsic signed by its current key, naming a
//! PQ key; the runtime stores `Account → authorised PQ key`; from then on a valid ML-DSA
//! signature from the authorised key is accepted **in addition to** the original sr25519
//! signature.
//!
//! Critical property: the old key keeps working. An operator who never rekeys is never locked
//! out, and the map is per-account so migration can proceed one account at a time.
//!
//! This pallet only owns the map and its validation. The acceptance half lives in
//! `gpn_runtime::pq::GpnSignature::verify`, which consults [`AuthorisedKeys`] when the
//! signature's derived address is not the signer (i.e. a rekeyed legacy account).

#![cfg_attr(not(feature = "std"), no_std)]

pub use pallet::*;

use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;

/// Scheme id for ML-DSA-65 (FIPS 204). Scheme 0 is reserved for "none".
pub const PQ_SCHEME_ML_DSA_65: u8 = 1;

/// FIPS 204 ML-DSA-65 public key length, measured (`ml-dsa 0.1.2`).
pub const ML_DSA_65_PK_LEN: usize = 1952;

/// Domain separator for address derivation ("Post-Quantum Account").
pub const PQ_ADDRESS_DOMAIN: &[u8; 3] = b"PQA";

/// Longest public key this map will store. ML-DSA-65 is 1,952 B; the headroom is for one
/// future scheme without a storage-format change.
pub const MAX_PQ_PK_LEN: u32 = 4096;

/// Scheme registry: `(id, name, public-key length)`. The stored key already carries `sch` and
/// `slt`, so adding or retiring a scheme is a row here — never a storage-format change.
pub const PQ_SCHEMES: &[(u8, &str, usize)] =
    &[(PQ_SCHEME_ML_DSA_65, "ML-DSA-65", ML_DSA_65_PK_LEN)];

/// The public-key length a scheme id expects, or `None` for an id this runtime does not accept.
pub fn scheme_pk_len(sch: u8) -> Option<usize> {
    PQ_SCHEMES
        .iter()
        .find(|(id, _, _)| *id == sch)
        .map(|(_, _, len)| *len)
}

/// The account id a PQ key controls: `blake2_256("PQA" || scheme || salt || pk)`.
pub fn pq_account_id(scheme: u8, salt: u8, pk: &[u8]) -> [u8; 32] {
    let mut buf: sp_std::vec::Vec<u8> = sp_std::vec::Vec::with_capacity(3 + 2 + pk.len());
    buf.extend_from_slice(PQ_ADDRESS_DOMAIN);
    buf.push(scheme);
    buf.push(salt);
    buf.extend_from_slice(pk);
    sp_io::hashing::blake2_256(&buf)
}

/// Is this 32-byte value a valid compressed Ed25519 point? `true` means a quantum attacker
/// could derive that curve's private key and spend with an ordinary signature.
pub fn is_curve_point(account: &[u8; 32]) -> bool {
    ed25519_dalek::VerifyingKey::from_bytes(account).is_ok()
}

/// An authorised post-quantum public key, as stored per account.
#[derive(
    Clone, Eq, PartialEq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen, Debug,
)]
pub struct PqPublicKey {
    /// Scheme id — `PQ_SCHEME_ML_DSA_65` today.
    pub sch: u8,
    /// Off-curve salt that participates in the address derivation.
    pub slt: u8,
    /// Scheme public key bytes (1,952 for ML-DSA-65).
    pub pk: sp_runtime::BoundedVec<u8, sp_runtime::traits::ConstU32<MAX_PQ_PK_LEN>>,
}

#[frame_support::pallet]
pub mod pallet {
    use super::*;
    use frame_support::pallet_prelude::*;
    use frame_system::pallet_prelude::*;

    #[pallet::config]
    pub trait Config: frame_system::Config<RuntimeEvent: From<Event<Self>>> {}

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    /// `Account → authorised PQ key`. The account's address never changes; this map is the
    /// only thing that lets a second (post-quantum) key authorise on its behalf.
    #[pallet::storage]
    pub type AuthorisedKeys<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, PqPublicKey, OptionQuery>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        /// An account authorised a PQ key to sign on its behalf (its address is unchanged).
        PqKeyAuthorised { who: T::AccountId, sch: u8, slt: u8 },
        /// An account revoked its authorised PQ key; only the classical key signs again.
        PqKeyRevoked { who: T::AccountId },
    }

    #[pallet::error]
    pub enum Error<T> {
        /// Scheme id is not one this runtime accepts.
        UnknownScheme,
        /// Public key length is wrong for the declared scheme.
        BadKeyLength,
        /// The salt produced a curve point; search another salt.
        SaltLandsOnCurve,
        /// No PQ key is authorised for this account.
        NotAuthorised,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Authorise a post-quantum key for the caller's own account.
        ///
        /// Signed by the **current** key (classical or a previously authorised PQ key), so a
        /// third party cannot rekey someone else's account. The account address is unchanged;
        /// the old key keeps working forever (§3.2: "the old key keeps working").
        #[pallet::call_index(0)]
        #[pallet::weight(Weight::from_parts(25_000_000, 8192))]
        pub fn authorise_pq_key(
            origin: OriginFor<T>,
            sch: u8,
            slt: u8,
            pk: sp_runtime::BoundedVec<u8, sp_runtime::traits::ConstU32<MAX_PQ_PK_LEN>>,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;

            // Unknown scheme ids are rejected **by name** (UnknownScheme), so a client can tell
            // "this runtime does not know that scheme" from "that key is malformed".
            let expected_len = scheme_pk_len(sch).ok_or(Error::<T>::UnknownScheme)?;
            if pk.len() != expected_len {
                return Err(Error::<T>::BadKeyLength.into());
            }
            if is_curve_point(&pq_account_id(sch, slt, &pk)) {
                return Err(Error::<T>::SaltLandsOnCurve.into());
            }

            AuthorisedKeys::<T>::insert(&who, PqPublicKey { sch, slt, pk });
            Self::deposit_event(Event::PqKeyAuthorised { who, sch, slt });
            Ok(())
        }

        /// Revoke the caller's authorised PQ key. The classical key is untouched, so the
        /// account stays spendable — this only removes the second signing path.
        #[pallet::call_index(1)]
        #[pallet::weight(Weight::from_parts(10_000_000, 1024))]
        pub fn revoke_pq_key(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(
                AuthorisedKeys::<T>::contains_key(&who),
                Error::<T>::NotAuthorised
            );
            AuthorisedKeys::<T>::remove(&who);
            Self::deposit_event(Event::PqKeyRevoked { who });
            Ok(())
        }
    }

    impl<T: Config> Pallet<T> {
        /// The PQ key authorised to sign for `who`, if any.
        pub fn authorised_key(who: &T::AccountId) -> Option<PqPublicKey> {
            AuthorisedKeys::<T>::get(who)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_registry_names_a_known_scheme_and_refuses_an_unknown_one() {
        assert_eq!(scheme_pk_len(PQ_SCHEME_ML_DSA_65), Some(ML_DSA_65_PK_LEN));
        assert_eq!(scheme_pk_len(0xEE), None);
    }

    #[test]
    fn stored_key_carries_scheme_and_salt_so_a_second_scheme_needs_no_format_change() {
        // A dummy second scheme id, as a future SLH-DSA/Falcon row would be: the stored struct
        // already holds `sch`+`slt`, so it round-trips with the same encoding.
        const DUMMY: u8 = 0x7E;
        let stored = PqPublicKey {
            sch: DUMMY,
            slt: 7,
            pk: sp_runtime::BoundedVec::try_from(vec![1u8, 2, 3]).expect("bounded"),
        };
        let bytes = stored.encode();
        let back = PqPublicKey::decode(&mut &bytes[..]).expect("decodes unchanged");
        assert_eq!(back, stored);
        assert_ne!(
            pq_account_id(PQ_SCHEME_ML_DSA_65, 7, &[1u8, 2, 3]),
            pq_account_id(DUMMY, 7, &[1u8, 2, 3]),
            "the scheme id participates in the address"
        );
    }

    #[test]
    fn address_derivation_is_deterministic_and_salt_sensitive() {
        let pk = [7u8; ML_DSA_65_PK_LEN];
        let a = pq_account_id(PQ_SCHEME_ML_DSA_65, 3, &pk);
        assert_eq!(a, pq_account_id(PQ_SCHEME_ML_DSA_65, 3, &pk));
        let b = pq_account_id(PQ_SCHEME_ML_DSA_65, 4, &pk);
        assert_ne!(a, b, "the salt must move the address");
        let c = pq_account_id(PQ_SCHEME_ML_DSA_65, 3, &[8u8; ML_DSA_65_PK_LEN]);
        assert_ne!(a, c, "the key must move the address");
    }
}
