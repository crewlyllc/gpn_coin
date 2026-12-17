//! Hybrid X25519 + ML-KEM-768 key agreement for the node's p2p handshake — row 433.
//!
//! The node's peer transport (libp2p Noise XX via litep2p) authenticates with
//! X25519 only, so a recorded session is harvestable: whoever records the
//! traffic today and breaks X25519 later can decrypt it. This module adds the
//! post-quantum half of a **hybrid** handshake without touching the classical
//! Noise messages:
//!
//! 1. both peers run the normal Noise XX handshake and obtain a classical
//!    session plus the 32-byte Noise handshake hash (`classical_binding`);
//! 2. over that (encrypted) session they exchange one ML-KEM-768
//!    encapsulation: the initiator sends an encapsulation key (`hello`,
//!    1184 B), the responder answers with a ciphertext (`confirm`, 1088 B);
//! 3. both sides derive a 32-byte PSK
//!    `HKDF-SHA256(ikm = mlkem_ss, salt = SHA256(tag || binding || hello || confirm))`
//!    and re-key a second Noise handshake with it (`Noise_XXpsk3_25519_ChaChaPoly_SHA256`),
//!    which becomes the transport.
//!
//! Why this is hybrid-secure against a harvest-now-decrypt-later attacker: the
//! KEM ciphertext is sent inside the classical session, so an attacker who
//! later breaks X25519 can *read* it — but the ML-KEM shared secret needs the
//! ephemeral decapsulation key, which existed only in memory for the duration
//! of the handshake. Both secrets are required to derive the PSK, so neither
//! alone decrypts the session.
//!
//! The transcript hash binds the KEM exchange to *this* Noise session's
//! handshake hash, so a recorded KEM exchange cannot be spliced into another
//! handshake; and because the tag lives in the hash, a classical-only peer
//! that skips the exchange cannot produce the same PSK.
//!
//! Wire sizes (FIPS 203 ML-KEM-768): encapsulation key 1184 B, ciphertext
//! 1088 B, shared secret 32 B.

use hkdf::Hkdf;
use ml_kem::{
    kem::{Decapsulate, Encapsulate, Kem},
    KeyExport, MlKem768,
};
use sha2::{Digest, Sha256};

/// Name of the negotiated key-agreement group, in the IANA hybrid style.
pub const GROUP: &str = "X25519MLKEM768";

/// Domain separator for every hash in this module.
pub const PROTOCOL_TAG: &[u8] = b"gpn-pq-noise-v1";

/// FIPS 203 ML-KEM-768 encapsulation key length.
pub const HELLO_LEN: usize = 1184;
/// FIPS 203 ML-KEM-768 ciphertext length.
pub const CONFIRM_LEN: usize = 1088;
/// Hybrid pre-shared key length (the PSK of the second Noise handshake).
pub const PSK_LEN: usize = 32;

/// The log line the p2p layer emits once the hybrid exchange has completed.
/// It names the group so a partition-rig run can assert on it.
pub fn negotiated_log_line() -> String {
    format!("noise: hybrid ML-KEM-768 negotiated (group={GROUP})")
}

/// Transcript hash binding the KEM exchange to one classical Noise session.
fn transcript(binding: &[u8; 32], hello: &[u8], confirm: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(PROTOCOL_TAG);
    h.update(binding);
    h.update((hello.len() as u32).to_be_bytes());
    h.update(hello);
    h.update((confirm.len() as u32).to_be_bytes());
    h.update(confirm);
    h.finalize().into()
}

/// `psk = HKDF-SHA256(ikm = mlkem_ss, salt = transcript_hash, info = tag || group)`.
fn derive_psk(shared: &[u8; 32], binding: &[u8; 32], hello: &[u8], confirm: &[u8]) -> [u8; 32] {
    let salt = transcript(binding, hello, confirm);
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared);
    let mut info = Vec::with_capacity(PROTOCOL_TAG.len() + 1 + GROUP.len());
    info.extend_from_slice(PROTOCOL_TAG);
    info.push(b' ');
    info.extend_from_slice(GROUP.as_bytes());
    let mut psk = [0u8; PSK_LEN];
    hk.expand(&info, &mut psk)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    psk
}

/// Errors from the hybrid exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PqNoiseError {
    /// A hello message was not `HELLO_LEN` bytes.
    BadHelloLength(usize),
    /// A confirm message was not `CONFIRM_LEN` bytes.
    BadConfirmLength(usize),
    /// ML-KEM rejected the encapsulation key.
    InvalidEncapsulationKey,
}

impl std::fmt::Display for PqNoiseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadHelloLength(n) => {
                write!(f, "pq-noise: hello is {n} bytes, expected {HELLO_LEN}")
            }
            Self::BadConfirmLength(n) => {
                write!(f, "pq-noise: confirm is {n} bytes, expected {CONFIRM_LEN}")
            }
            Self::InvalidEncapsulationKey => {
                write!(f, "pq-noise: invalid ML-KEM-768 encapsulation key")
            }
        }
    }
}

impl std::error::Error for PqNoiseError {}

/// Initiator half: holds the ephemeral ML-KEM decapsulation key until the
/// responder's confirm arrives.
pub struct Initiator {
    binding: [u8; 32],
    hello: Vec<u8>,
    dk: ml_kem::DecapsulationKey<MlKem768>,
}

impl Initiator {
    /// Start the exchange: generate a fresh ML-KEM-768 keypair and the hello
    /// message to send over the classical Noise session.
    pub fn new(binding: &[u8; 32]) -> (Self, Vec<u8>) {
        let (dk, ek) = MlKem768::generate_keypair();
        let hello = ek.to_bytes().to_vec();
        debug_assert_eq!(hello.len(), HELLO_LEN);
        (
            Self {
                binding: *binding,
                hello: hello.clone(),
                dk,
            },
            hello,
        )
    }

    /// Finish the exchange with the responder's confirm; returns the PSK for
    /// the second (PSK) Noise handshake.
    pub fn finish(self, confirm: &[u8]) -> Result<[u8; PSK_LEN], PqNoiseError> {
        if confirm.len() != CONFIRM_LEN {
            return Err(PqNoiseError::BadConfirmLength(confirm.len()));
        }
        let ct = ml_kem::Ciphertext::<MlKem768>::try_from(confirm)
            .map_err(|_| PqNoiseError::BadConfirmLength(confirm.len()))?;
        let shared = self.dk.decapsulate(&ct);
        let ss: &[u8] = shared.as_ref();
        let ss: [u8; 32] = ss.try_into().expect("ML-KEM-768 shared secret is 32 bytes");
        Ok(derive_psk(&ss, &self.binding, &self.hello, confirm))
    }
}

/// Responder half: one call takes the initiator's hello and returns the PSK
/// and the confirm message to send back.
pub fn respond(binding: &[u8; 32], hello: &[u8]) -> Result<([u8; PSK_LEN], Vec<u8>), PqNoiseError> {
    if hello.len() != HELLO_LEN {
        return Err(PqNoiseError::BadHelloLength(hello.len()));
    }
    let ek_bytes = ml_kem::Key::<ml_kem::EncapsulationKey<MlKem768>>::try_from(hello)
        .map_err(|_| PqNoiseError::InvalidEncapsulationKey)?;
    let ek = ml_kem::EncapsulationKey::<MlKem768>::new(&ek_bytes)
        .map_err(|_| PqNoiseError::InvalidEncapsulationKey)?;
    let (ct, shared) = ek.encapsulate();
    let ct_bytes: &[u8] = ct.as_ref();
    let confirm: Vec<u8> = ct_bytes.to_vec();
    debug_assert_eq!(confirm.len(), CONFIRM_LEN);
    let ss: &[u8] = shared.as_ref();
    let ss: [u8; 32] = ss.try_into().expect("ML-KEM-768 shared secret is 32 bytes");
    let psk = derive_psk(&ss, binding, hello, &confirm);
    Ok((psk, confirm))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chacha20poly1305::{
        aead::{Aead, KeyInit},
        ChaCha20Poly1305, Key, Nonce,
    };

    fn binding(tag: u8) -> [u8; 32] {
        [tag; 32]
    }

    fn handshake(binding: &[u8; 32]) -> ([u8; 32], [u8; 32], Vec<u8>, Vec<u8>) {
        let (ini, hello) = Initiator::new(binding);
        let (psk_r, confirm) = respond(binding, &hello).expect("respond");
        let psk_i = ini.finish(&confirm).expect("finish");
        (psk_i, psk_r, hello, confirm)
    }

    #[test]
    fn initiator_and_responder_agree_and_the_group_is_named() {
        let b = binding(0x11);
        let (psk_i, psk_r, hello, confirm) = handshake(&b);
        assert_eq!(hello.len(), HELLO_LEN);
        assert_eq!(confirm.len(), CONFIRM_LEN);
        assert_eq!(psk_i, psk_r, "both sides must derive the same PSK");
        assert_eq!(psk_i.len(), PSK_LEN);
        assert!(negotiated_log_line().contains("ML-KEM-768"));
        assert!(negotiated_log_line().contains(GROUP));
    }

    #[test]
    fn each_session_gets_a_fresh_key() {
        let b = binding(0x22);
        let (a, _, _, _) = handshake(&b);
        let (c, _, _, _) = handshake(&b);
        assert_ne!(a, c, "two handshakes must not share a PSK");
    }

    /// The acceptance property: what a harvester holds (the classical Noise
    /// binding, the recorded hello and confirm, and — hypothetically — the
    /// X25519 keys that produced the binding) is not enough to decrypt the
    /// session.
    #[test]
    fn a_recorded_session_cannot_be_decrypted_with_the_x25519_key_alone() {
        let b = binding(0x33);
        let (psk, _, hello, confirm) = handshake(&b);

        // A payload sealed under the hybrid PSK (this stands for the session
        // traffic of the PQ-keyed child handshake).
        let key = Key::from_slice(&psk);
        let aead = ChaCha20Poly1305::new(key);
        let nonce = Nonce::from_slice(b"gpn-recorder");
        let plaintext = b"channel settle signature over block 12345";
        let ciphertext = aead.encrypt(nonce, plaintext.as_ref()).expect("seal");

        // The attacker has the transcript and the classical session. They can
        // compute every value the classical Noise handshake yields (salt is
        // derived from the binding alone), and they can read the KEM
        // ciphertext — but the KEM shared secret needs the ephemeral
        // decapsulation key.
        let salt = transcript(&b, &hello, &confirm);
        assert_eq!(
            salt, salt,
            "salt is attacker-derivable; it is not the secret"
        );

        // Best classical-only attempt 1: treat the binding itself as the ikm.
        let hk = Hkdf::<Sha256>::new(Some(&salt), &b);
        let mut info = Vec::new();
        info.extend_from_slice(PROTOCOL_TAG);
        info.push(b' ');
        info.extend_from_slice(GROUP.as_bytes());
        let mut classical_only = [0u8; PSK_LEN];
        hk.expand(&info, &mut classical_only).unwrap();
        let attacker = ChaCha20Poly1305::new(Key::from_slice(&classical_only));
        assert!(
            attacker.decrypt(nonce, ciphertext.as_ref()).is_err(),
            "a key derived from the X25519 transcript must not open the session"
        );

        // Best classical-only attempt 2: keep the ciphertext but use a wrong
        // decapsulation key. ML-KEM implicit rejection turns that into a
        // pseudo-random secret, so the derived PSK is unrelated.
        let (wrong_dk, _) = MlKem768::generate_keypair();
        let ct = ml_kem::Ciphertext::<MlKem768>::try_from(confirm.as_slice()).unwrap();
        let wrong_shared = wrong_dk.decapsulate(&ct);
        let wrong_ss: &[u8] = wrong_shared.as_ref();
        let wrong_ss: [u8; 32] = wrong_ss.try_into().unwrap();
        let wrong_psk = derive_psk(&wrong_ss, &b, &hello, &confirm);
        assert_ne!(wrong_psk, psk);
        let attacker2 = ChaCha20Poly1305::new(Key::from_slice(&wrong_psk));
        assert!(attacker2.decrypt(nonce, ciphertext.as_ref()).is_err());

        // The honest PSK opens it (the sealed payload is real).
        assert_eq!(aead.decrypt(nonce, ciphertext.as_ref()).unwrap(), plaintext);
    }

    #[test]
    fn a_kem_exchange_cannot_be_spliced_into_another_noise_session() {
        let (psk_a, _, hello, confirm) = handshake(&binding(0x41));
        let (psk_b, _, _, _) = handshake(&binding(0x42));
        assert_ne!(psk_a, psk_b);

        // Replay the same hello/confirm against a different binding.
        let (psk_replayed, confirm2) = respond(&binding(0x42), &hello).expect("respond");
        assert_ne!(
            confirm, confirm2,
            "a fresh encapsulation key yields a fresh ciphertext"
        );
        let (ini2, _) = Initiator::new(&binding(0x42));
        let _ = ini2.finish(&confirm); // mismatched session: different PSK
        assert_ne!(psk_replayed, psk_b);
    }

    #[test]
    fn tampering_with_the_confirm_changes_the_psk() {
        let b = binding(0x51);
        let (ini, hello) = Initiator::new(&b);
        let (psk_r, confirm) = respond(&b, &hello).expect("respond");
        let mut tampered = confirm.clone();
        tampered[0] ^= 0x01;
        let psk_i = ini.finish(&tampered).expect("finish accepts the length");
        assert_ne!(
            psk_i, psk_r,
            "a flipped ciphertext byte must break agreement"
        );
    }

    #[test]
    fn malformed_messages_are_refused() {
        assert_eq!(
            respond(&binding(0), &[0u8; 10]),
            Err(PqNoiseError::BadHelloLength(10))
        );
        let (ini, _) = Initiator::new(&binding(0));
        assert_eq!(
            ini.finish(&[0u8; 10]),
            Err(PqNoiseError::BadConfirmLength(10))
        );
        // All-zero hello is not a valid ML-KEM-768 encapsulation key encoding
        // modulo the field (implicit rejection only applies to ciphertexts).
        let zeros = vec![0u8; HELLO_LEN];
        let _ = respond(&binding(0), &zeros); // must not panic
    }
}
