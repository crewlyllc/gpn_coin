//! Post-quantum (ML-DSA-65) wallet support — GPN-LIST row 362.
//!
//! Row 357 proved the runtime accepts an ML-DSA-signed extrinsic (feature
//! `pq-accounts`) and that a rekeyed legacy account can authorise a PQ key.
//! This module is the missing other half: **something a user holds** can
//! generate an ML-DSA-65 key, derive its hashed off-curve address, sign a
//! transaction with it, and build the `PqAccounts::authorise_pq_key` /
//! `revoke_pq_key` calls.
//!
//! The rules mirror `gpn-node/runtime/src/pq.rs` exactly:
//!
//! * address = `blake2_256("PQA" || scheme || salt || pk)`, salt searched so
//!   the result is not a valid Ed25519 point (off-curve);
//! * signature envelope = `{sch, slt, pk, sig}` with SCALE variant byte `3`
//!   in the runtime's `GpnSignature` enum;
//! * the signed-extension tuple, its encoding order and the "hash the payload
//!   when longer than 256 bytes" rule match `runtime::SignedExtra`.
//!
//! The PQ transaction format only exists on a runtime built with
//! `--features pq-accounts` (it changes `Signature`), so this code deliberately
//! prints raw extrinsic hex and only submits when asked; against a default
//! runtime the chain will reject the format, and the error says why.

use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65, Seed, Signature, SigningKey};
use sp_core::sr25519;

/// Scheme id for ML-DSA-65 (FIPS 204), identical to the runtime constant.
pub const PQ_SCHEME_ML_DSA_65: u8 = 1;
/// FIPS 204 ML-DSA-65 public key length.
pub const ML_DSA_65_PK_LEN: usize = 1952;
/// FIPS 204 ML-DSA-65 signature length.
pub const ML_DSA_65_SIG_LEN: usize = 3309;
/// Domain separator used by the runtime's address derivation.
pub const PQ_ADDRESS_DOMAIN: &[u8; 3] = b"PQA";

/// SCALE variant index of `GpnSignature::Sr25519` (classical variant).
const SIG_VARIANT_SR25519: u8 = 1;
/// SCALE variant index of `GpnSignature::MlDsa65` in the runtime enum.
const SIG_VARIANT_ML_DSA65: u8 = 3;
/// Substrate signed-extrinsic version byte (version 4, signed bit set).
pub const SIGNED_EXTRINSIC_VERSION: u8 = 0x84;

// ── Address rule ────────────────────────────────────────────────────────────

/// `blake2_256("PQA" || scheme || salt || pk)` — the account id a PQ key controls.
pub fn pq_account_id(scheme: u8, salt: u8, pk: &[u8]) -> [u8; 32] {
    let mut buf: Vec<u8> = Vec::with_capacity(PQ_ADDRESS_DOMAIN.len() + 2 + pk.len());
    buf.extend_from_slice(PQ_ADDRESS_DOMAIN);
    buf.push(scheme);
    buf.push(salt);
    buf.extend_from_slice(pk);
    sp_core::hashing::blake2_256(&buf)
}

/// Is this 32-byte value a valid compressed Ed25519 point (i.e. curve-addressable)?
pub fn is_curve_point(account: &[u8; 32]) -> bool {
    ed25519_dalek::VerifyingKey::from_bytes(account).is_ok()
}

/// Search salt `0..=255` for an account id that is **not** a valid Ed25519 point.
pub fn find_offcurve_salt(scheme: u8, pk: &[u8]) -> Option<(u8, [u8; 32])> {
    for salt in 0u8..=255 {
        let account = pq_account_id(scheme, salt, pk);
        if !is_curve_point(&account) {
            return Some((salt, account));
        }
    }
    None
}

/// Verify an ML-DSA-65 signature over `msg` with `pk` (same code path as the runtime).
pub fn verify_ml_dsa_65(msg: &[u8], pk: &[u8], sig: &[u8]) -> bool {
    use ml_dsa::signature::Verifier as _;
    let enc_pk = match EncodedVerifyingKey::<MlDsa65>::try_from(pk) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let enc_sig = match EncodedSignature::<MlDsa65>::try_from(sig) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(sig) = Signature::<MlDsa65>::decode(&enc_sig) else {
        return false;
    };
    let vk = ml_dsa::VerifyingKey::<MlDsa65>::decode(&enc_pk);
    vk.verify(msg, &sig).is_ok()
}

// ── Keys ────────────────────────────────────────────────────────────────────

/// An ML-DSA-65 keypair plus the salt that puts its address off-curve.
pub struct PqKey {
    /// 32-byte FIPS 204 seed — this IS the secret; the keystore keeps it 0600.
    pub seed: [u8; 32],
    /// Off-curve salt that participates in the address derivation.
    pub salt: u8,
    /// The derived account id (hashed, never a truncated key).
    pub account: [u8; 32],
    /// FIPS 204 public key.
    pub pk: Vec<u8>,
    sk: SigningKey<MlDsa65>,
}

impl PqKey {
    /// Rebuild a key from its seed (deterministic; the salt search is deterministic too).
    pub fn from_seed(seed: [u8; 32]) -> Result<Self, String> {
        let sk = SigningKey::<MlDsa65>::from_seed(&Seed::from(seed));
        let pk = sk
            .expanded_key()
            .verifying_key()
            .encode()
            .as_slice()
            .to_vec();
        let (salt, account) = find_offcurve_salt(PQ_SCHEME_ML_DSA_65, &pk)
            .ok_or("could not find an off-curve salt for this key (probability ~2^-256)")?;
        Ok(Self {
            seed,
            salt,
            account,
            pk,
            sk,
        })
    }

    /// Generate a fresh key from 32 CSPRNG bytes.
    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).map_err(|e| format!("CSPRNG unavailable: {e}"))?;
        Self::from_seed(seed)
    }

    /// Detached ML-DSA-65 signature over `msg` (3,309 bytes).
    pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
        self.sk
            .expanded_key()
            .sign_deterministic(msg, b"")
            .expect("ML-DSA signing cannot fail for an in-range key")
            .encode()
            .as_slice()
            .to_vec()
    }

    /// The encoded `GpnSignature::MlDsa65{..}` variant for `sig` over `msg`.
    pub fn signature_scale(&self, sig: &[u8]) -> Vec<u8> {
        ml_dsa_signature_scale(PQ_SCHEME_ML_DSA_65, self.salt, &self.pk, sig)
    }
}

/// Row 431: signer-URI form of a PQ-native account (`pq:0x<32-byte seed>`),
/// accepted anywhere a signer string is (`GPN_SIGNER`, a keystore's `mnemonic`,
/// the node/provider `signer_uri`). The seed sits in the same owner-only file
/// an sr25519 mnemonic protects — no new secret store.
pub const PQ_URI_PREFIX: &str = "pq:";

pub fn pq_secret_uri(key: &PqKey) -> String {
    format!("{PQ_URI_PREFIX}0x{}", hex::encode(key.seed))
}

/// Parse a `pq:0x<seed>` signer URI. `Ok(None)` for anything that is not a PQ
/// URI (sr25519 mnemonics/seeds/dev URIs pass through untouched). A malformed
/// PQ URI is an error, never a silent sr25519 fallback — that would mine to a
/// different account than the keystore names.
pub fn pq_key_from_uri(uri: &str) -> Result<Option<PqKey>, String> {
    let trimmed = uri.trim();
    let Some(rest) = trimmed.strip_prefix(PQ_URI_PREFIX) else {
        return Ok(None);
    };
    let hexpart = rest
        .strip_prefix("0x")
        .or_else(|| rest.strip_prefix("0X"))
        .unwrap_or(rest);
    let bytes = hex::decode(hexpart).map_err(|e| format!("invalid PQ signer URI seed: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "PQ signer URI seed must be 32 bytes (64 hex chars), got {}",
            bytes.len()
        ));
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&bytes);
    Ok(Some(PqKey::from_seed(seed)?))
}

/// Keystore JSON for a PQ key: `{address, crypto, seed, salt}` (seed = secret).
pub fn pq_keystore_json(key: &PqKey) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "address": format!("0x{}", hex::encode(key.account)),
        "crypto": "ml-dsa-65",
        "seed": format!("0x{}", hex::encode(key.seed)),
        "salt": key.salt,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// Parse a PQ keystore and recompute the key (the salt is re-derived, and a
/// stored salt that disagrees is a corrupted file, not a quiet fallback).
pub fn pq_keystore_from_json(raw: &str) -> Result<PqKey, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid keystore JSON: {e}"))?;
    let crypto = v
        .get("crypto")
        .and_then(|c| c.as_str())
        .ok_or("keystore missing `crypto`")?;
    if crypto != "ml-dsa-65" {
        return Err(format!(
            "keystore crypto is `{crypto}`, not `ml-dsa-65` — this command only signs with PQ keys"
        ));
    }
    let seed_hex = v
        .get("seed")
        .and_then(|s| s.as_str())
        .ok_or("keystore missing `seed`")?
        .trim_start_matches("0x");
    let seed_bytes = hex::decode(seed_hex).map_err(|e| format!("invalid seed hex: {e}"))?;
    if seed_bytes.len() != 32 {
        return Err(format!("seed must be 32 bytes (got {})", seed_bytes.len()));
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&seed_bytes);
    let key = PqKey::from_seed(seed)?;
    if let Some(stored) = v.get("salt").and_then(|s| s.as_u64()) {
        if stored as u8 != key.salt {
            return Err(format!(
                "keystore salt {stored} disagrees with the derived salt {} — refusing a \
                 half-corrupted key",
                key.salt
            ));
        }
    }
    Ok(key)
}

// ── SCALE encoding for the PQ transaction format ────────────────────────────

/// Parameters a signed extrinsic commits to. `genesis_hash` is the hash of block 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtrinsicParams {
    pub spec_version: u32,
    pub tx_version: u32,
    pub genesis_hash: [u8; 32],
    pub nonce: u32,
}

/// SCALE compact encoding (used for the call length, nonce and tip).
fn compact(n: u128) -> Vec<u8> {
    if n < 1 << 6 {
        // single-byte mode: 0b00 in the low two bits, value in the upper six
        // (missing the `<< 2` wrote 26 as 0x1a instead of 0x68 and no runtime
        // could decode the remark call — found on the spec-56 dev chain)
        vec![(n as u8) << 2]
    } else if n < 1 << 14 {
        (((n as u16) << 2) | 0b01).to_le_bytes().to_vec()
    } else if n < 1 << 30 {
        (((n as u32) << 2) | 0b10).to_le_bytes().to_vec()
    } else {
        // Big-integer mode: little-endian bytes, length encoded in the prefix.
        let mut out = n.to_le_bytes().to_vec();
        while out.len() > 4 && *out.last().unwrap() == 0 {
            out.pop();
        }
        let prefix = (((out.len() as u8) - 4) << 2) | 0b11;
        let mut v = vec![prefix];
        v.extend_from_slice(&out);
        v
    }
}

/// `System::remark(remark)` call bytes: pallet 0, call 0, compact length, bytes.
pub fn remark_call(message: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8, 0u8];
    out.extend_from_slice(&compact(message.len() as u128));
    out.extend_from_slice(message);
    out
}

/// The encoded signed-extension *extra*: immortal era, nonce, zero tip.
fn extra_bytes(p: &ExtrinsicParams) -> Vec<u8> {
    let mut out = Vec::with_capacity(8);
    out.push(0x00); // Era::immortal()
    out.extend_from_slice(&compact(p.nonce as u128));
    out.extend_from_slice(&compact(0)); // ChargeTransactionPayment tip
    out
}

/// The `AdditionalSigned` half: spec/tx version and the genesis hash for both
/// `CheckGenesis` and `CheckEra`.
fn additional_signed(p: &ExtrinsicParams) -> Vec<u8> {
    let mut out = Vec::with_capacity(72);
    out.extend_from_slice(&p.spec_version.to_le_bytes());
    out.extend_from_slice(&p.tx_version.to_le_bytes());
    out.extend_from_slice(&p.genesis_hash);
    out.extend_from_slice(&p.genesis_hash);
    out
}

/// Exactly what the signature commits to: `call ++ extra ++ additional`, blake2-256
/// hashed when longer than 256 bytes (the runtime's own rule).
pub fn signing_payload(call: &[u8], p: &ExtrinsicParams) -> Vec<u8> {
    let mut raw = Vec::with_capacity(call.len() + 64);
    raw.extend_from_slice(call);
    raw.extend_from_slice(&extra_bytes(p));
    raw.extend_from_slice(&additional_signed(p));
    if raw.len() > 256 {
        sp_core::hashing::blake2_256(&raw).to_vec()
    } else {
        raw
    }
}

/// Encode `GpnSignature::MlDsa65{sch,slt,pk,sig}`.
pub fn ml_dsa_signature_scale(sch: u8, salt: u8, pk: &[u8], sig: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + pk.len() + sig.len());
    out.push(SIG_VARIANT_ML_DSA65);
    out.push(sch);
    out.push(salt);
    out.extend_from_slice(pk);
    out.extend_from_slice(sig);
    out
}

/// Encode `GpnSignature::Sr25519(sig)` — needed because a PQ-enabled runtime
/// expects every extrinsic, including classical ones, in that enum.
pub fn sr25519_signature_scale(sig: &[u8; 64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(65);
    out.push(SIG_VARIANT_SR25519);
    out.extend_from_slice(sig);
    out
}

/// Assemble the signed extrinsic: version byte, signer account, signature, extra, call.
///
/// The returned bytes are the full SCALE encoding of `UncheckedExtrinsic`, whose
/// `Decode` is a `Vec<u8>` envelope: a compact length prefix followed by the
/// version byte and the body. Submitting the body without the prefix fails as
/// "Invalid transaction version" (found on the spec-56 dev chain).
pub fn build_extrinsic(
    account: &[u8; 32],
    signature_scale: &[u8],
    call: &[u8],
    p: &ExtrinsicParams,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + 32 + signature_scale.len() + 16 + call.len());
    body.push(SIGNED_EXTRINSIC_VERSION);
    body.extend_from_slice(account);
    body.extend_from_slice(signature_scale);
    body.extend_from_slice(&extra_bytes(p));
    body.extend_from_slice(call);
    let mut out = compact(body.len() as u128);
    out.extend_from_slice(&body);
    out
}

/// Build an arbitrary call extrinsic signed by a PQ key. `signer` overrides the
/// account the extrinsic is *from* — that is the rekey path, where the account
/// id is a pre-existing (sr25519-born) address and the PQ key is merely
/// authorised for it. `None` means the key's own hashed off-curve address
/// (a brand-new PQ wallet, row 431).
pub fn pq_signed_call_extrinsic(
    key: &PqKey,
    signer: Option<[u8; 32]>,
    call: &[u8],
    p: &ExtrinsicParams,
) -> Vec<u8> {
    let payload = signing_payload(call, p);
    let sig = key.sign(&payload);
    let account = signer.unwrap_or(key.account);
    build_extrinsic(&account, &key.signature_scale(&sig), call, p)
}

/// Build an arbitrary call extrinsic signed by a PQ key from the key's own
/// hashed address (e.g. `Balances.transfer_allow_death`).
pub fn pq_call_extrinsic(key: &PqKey, call: &[u8], p: &ExtrinsicParams) -> Vec<u8> {
    pq_signed_call_extrinsic(key, None, call, p)
}

/// Build a `remark` extrinsic signed by a PQ key (see [`pq_signed_call_extrinsic`]).
pub fn pq_remark_extrinsic(
    key: &PqKey,
    signer: Option<[u8; 32]>,
    message: &[u8],
    p: &ExtrinsicParams,
) -> Vec<u8> {
    pq_signed_call_extrinsic(key, signer, &remark_call(message), p)
}

/// Build an arbitrary call extrinsic signed by an sr25519 pair, encoded in the
/// PQ-enabled runtime's `GpnSignature` enum (variant 1).
pub fn sr25519_call_extrinsic(pair: &sr25519::Pair, call: &[u8], p: &ExtrinsicParams) -> Vec<u8> {
    use sp_core::crypto::Pair as _;
    let payload = signing_payload(call, p);
    let sig = pair.sign(&payload);
    build_extrinsic(&pair.public().0, &sr25519_signature_scale(&sig.0), call, p)
}

/// ss58 rendering of a raw 32-byte account (the same convention the rest of
/// `gpn_wallet` prints; ss58 is just base58 of the bytes plus a network prefix).
pub fn ss58(account: &[u8; 32]) -> String {
    use sp_core::crypto::Ss58Codec as _;
    sr25519::Public::from_raw(*account).to_ss58check()
}

// ── Chain parameters over plain JSON-RPC ────────────────────────────────────

/// One JSON-RPC call against the endpoint's HTTP twin (`ws://` → `http://`).
pub async fn rpc_call(
    endpoint: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let url = endpoint
        .replace("ws://", "http://")
        .replace("wss://", "https://");
    let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let resp: serde_json::Value = reqwest::Client::new()
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("cannot reach {url}: {e}"))?
        .json()
        .await
        .map_err(|e| format!("invalid JSON from {url}: {e}"))?;
    if let Some(err) = resp.get("error") {
        return Err(format!("{method} failed: {err}"));
    }
    resp.get("result")
        .cloned()
        .ok_or_else(|| format!("{method} returned no `result`"))
}

/// Read spec version, transaction version, genesis hash and nonce from the node.
pub async fn fetch_params(
    endpoint: &str,
    account: &[u8; 32],
    nonce: Option<u32>,
) -> Result<ExtrinsicParams, String> {
    let rv = rpc_call(endpoint, "state_getRuntimeVersion", serde_json::json!([])).await?;
    let spec_version = rv
        .get("specVersion")
        .and_then(|v| v.as_u64())
        .ok_or("runtime version has no specVersion")? as u32;
    let tx_version = rv
        .get("transactionVersion")
        .and_then(|v| v.as_u64())
        .ok_or("runtime version has no transactionVersion")? as u32;
    let genesis_hex = rpc_call(endpoint, "chain_getBlockHash", serde_json::json!([0]))
        .await?
        .as_str()
        .ok_or("chain_getBlockHash(0) returned no hash")?
        .trim_start_matches("0x")
        .to_string();
    let genesis = hex::decode(genesis_hex).map_err(|e| format!("invalid genesis hash: {e}"))?;
    if genesis.len() != 32 {
        return Err(format!(
            "genesis hash must be 32 bytes (got {})",
            genesis.len()
        ));
    }
    let mut genesis_hash = [0u8; 32];
    genesis_hash.copy_from_slice(&genesis);
    let nonce = match nonce {
        Some(n) => n,
        None => match rpc_call(
            endpoint,
            "system_accountNextIndex",
            serde_json::json!([ss58(account)]),
        )
        .await
        {
            Ok(v) => v
                .as_u64()
                .ok_or("system_accountNextIndex returned no number")? as u32,
            Err(e) => {
                // This node's RPC does not implement system_accountNextIndex
                // (it answers `Method not found`), so read the nonce straight from
                // System.Account{nonce: u32} at the key twox128("System") + twox128("Account")
                // + blake2_128_concat(account).
                let mut key = sp_core::hashing::twox_128(b"System").to_vec();
                key.extend_from_slice(&sp_core::hashing::twox_128(b"Account"));
                key.extend_from_slice(&crate::gov::blake2_128_concat(account));
                let raw = rpc_call(
                    endpoint,
                    "state_getStorage",
                    serde_json::json!([format!("0x{}", hex::encode(&key))]),
                )
                .await
                .map_err(|e2| format!("{e}; state_getStorage nonce fallback also failed: {e2}"))?;
                match raw.as_str() {
                    Some(h) => {
                        let b = hex::decode(h.trim_start_matches("0x"))
                            .map_err(|e| format!("invalid System.Account storage hex: {e}"))?;
                        if b.len() < 4 {
                            return Err(format!(
                                "System.Account storage too short for a nonce ({} bytes)",
                                b.len()
                            ));
                        }
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                    }
                    None => 0,
                }
            }
        },
    };
    Ok(ExtrinsicParams {
        spec_version,
        tx_version,
        genesis_hash,
        nonce,
    })
}

/// Submit a raw extrinsic by hex; returns the tx hash the node reports.
pub async fn submit_extrinsic(endpoint: &str, xt: &[u8]) -> Result<String, String> {
    let hex_xt = format!("0x{}", hex::encode(xt));
    rpc_call(
        endpoint,
        "author_submitExtrinsic",
        serde_json::json!([hex_xt]),
    )
    .await?
    .as_str()
    .map(|s| s.to_string())
    .ok_or_else(|| "author_submitExtrinsic returned no hash".to_string())
}

// ── Rekey calls (the runtime's `pallet-gpn-pq-accounts`) ───────────────────

/// Encode `PqAccounts::authorise_pq_key(sch, salt, pk)` from the chain's own
/// metadata, so the pallet/call indices cannot be guessed. On a runtime that
/// does not carry the pallet (the default build — `pq-accounts` is a feature),
/// the error names the reason instead of sending a call the chain cannot route.
pub async fn authorise_pq_key_call(
    client: &subxt::OnlineClient<crate::chain::signer::GpnConfig>,
    key: &PqKey,
) -> Result<Vec<u8>, String> {
    let call = subxt::dynamic::tx(
        "PqAccounts",
        "authorise_pq_key",
        vec![
            subxt::dynamic::Value::u128(PQ_SCHEME_ML_DSA_65 as u128),
            subxt::dynamic::Value::u128(key.salt as u128),
            subxt::dynamic::Value::from_bytes(&key.pk),
        ],
    );
    client.tx().call_data(&call).map_err(|e| {
        format!(
            "this chain does not offer PqAccounts::authorise_pq_key — the runtime must be \
             built with --features pq-accounts (default builds gate the pallet out): {e}"
        )
    })
}

/// Encode `PqAccounts::revoke_pq_key()` from the chain's own metadata.
pub async fn revoke_pq_key_call(
    client: &subxt::OnlineClient<crate::chain::signer::GpnConfig>,
) -> Result<Vec<u8>, String> {
    let call = subxt::dynamic::tx(
        "PqAccounts",
        "revoke_pq_key",
        Vec::<subxt::dynamic::Value>::new(),
    );
    client.tx().call_data(&call).map_err(|e| {
        format!(
            "this chain does not offer PqAccounts::revoke_pq_key — the runtime must be \
             built with --features pq-accounts: {e}"
        )
    })
}

// ── Row 430: automatic rekey of a legacy node wallet on upgrade ─────────────

/// File in the node base path holding the auto-generated ML-DSA-65 key.
pub const PQ_KEYSTORE_FILE: &str = "pq-keystore.json";
/// File recording the completed auto-rekey (addresses + tx) for the dashboard.
pub const PQ_REKEY_RECORD_FILE: &str = "pq-rekey.json";
/// First runtime spec version that carries `PqAccounts` (row 428).
pub const PQ_ACCOUNTS_SPEC_VERSION: u32 = 56;

pub fn pq_keystore_path(base: &std::path::Path) -> std::path::PathBuf {
    base.join(PQ_KEYSTORE_FILE)
}

pub fn pq_rekey_record_path(base: &std::path::Path) -> std::path::PathBuf {
    base.join(PQ_REKEY_RECORD_FILE)
}

/// Directory the node's PQ keystore and rekey record live in: `GPN_BASE_PATH`,
/// then `GPN_PREFIX`, then `~/.gpn` — the same precedence as
/// `provider_identity::prefix_dir` (row 440), so a scratch `--base-path` node
/// reads only its own tree.
pub fn pq_base_dir() -> std::path::PathBuf {
    let chosen = std::env::var("GPN_BASE_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("GPN_PREFIX")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "~/.gpn".to_string());
    let raw = chosen.trim();
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return std::path::PathBuf::from(home).join(rest);
        }
    }
    std::path::PathBuf::from(raw)
}

/// Row 429: load the ML-DSA-65 key authorised for `account` when `base` holds a
/// **completed** PQ rekey for that same account.
///
/// `pq-rekey.json` is written only after `AuthorisedKeys(account)` confirmed
/// the key on chain (see `auto_rekey_from_secret`), so its presence is the
/// signal that this account's PQ signing path is live. It must name the same
/// account and the same PQ address as the keystore — anything else is a
/// different node's tree and returns `None` rather than signing for the wrong
/// account (the runtime would reject it anyway, but silently).
pub fn load_authorised_pq_key(base: &std::path::Path, account: &str) -> Option<PqKey> {
    let record = std::fs::read_to_string(pq_rekey_record_path(base)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&record).ok()?;
    if v.get("account").and_then(|s| s.as_str())? != account {
        return None;
    }
    let raw = std::fs::read_to_string(pq_keystore_path(base)).ok()?;
    let key = pq_keystore_from_json(&raw).ok()?;
    if let Some(stored) = v.get("pq_address").and_then(|s| s.as_str()) {
        if stored != ss58(&key.account) {
            return None;
        }
    }
    Some(key)
}

/// The completed auto-rekey, as the dashboard shows it. `account` is the
/// existing address, which never changes on a rekey; `pq_address` is the PQ
/// identity derived from the ML-DSA-65 key authorised to sign for it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PqRekeyRecord {
    pub account: String,
    pub pq_address: String,
    pub pq_pk_hex: String,
    pub scheme: u8,
    pub salt: u8,
    pub tx_hash: String,
    pub rekeyed_at: u64,
}

/// What an auto-rekey attempt should do, given the chain's spec version and
/// the account's current `AuthorisedKeys` value (rows 429/430).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RekeyDecision {
    /// The runtime has no `PqAccounts` pallet yet.
    RefuseBeforeSpec56,
    /// This exact PQ key is already authorised — idempotent no-op.
    AlreadyAuthorised,
    /// A DIFFERENT PQ key is already authorised — never overwrite it.
    Conflict,
    /// Safe to submit `authorise_pq_key` signed by the legacy key.
    Authorise,
}

pub fn rekey_decision(
    spec_version: u32,
    authorised: Option<(u8, u8, &[u8])>,
    key: &PqKey,
) -> RekeyDecision {
    if spec_version < PQ_ACCOUNTS_SPEC_VERSION {
        return RekeyDecision::RefuseBeforeSpec56;
    }
    match authorised {
        Some((sch, slt, pk))
            if sch == PQ_SCHEME_ML_DSA_65 && slt == key.salt && pk == key.pk.as_slice() =>
        {
            RekeyDecision::AlreadyAuthorised
        }
        Some(_) => RekeyDecision::Conflict,
        None => RekeyDecision::Authorise,
    }
}

/// Read the stored rekey record for the dashboard. `None` before any rekey.
pub fn read_rekey_record(base: &std::path::Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(pq_rekey_record_path(base)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_private(path: &std::path::Path, contents: &str) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

async fn fetch_spec_version(endpoint: &str) -> Result<u32, String> {
    let rv = rpc_call(endpoint, "state_getRuntimeVersion", serde_json::json!([])).await?;
    rv.get("specVersion")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .ok_or_else(|| "runtime version has no specVersion".to_string())
}

/// Decode `PqPublicKey { sch: u8, slt: u8, pk: BoundedVec<u8> }`.
pub fn parse_authorised_key(b: &[u8]) -> Result<(u8, u8, Vec<u8>), String> {
    if b.len() < 3 {
        return Err(format!(
            "AuthorisedKeys value too short ({} bytes)",
            b.len()
        ));
    }
    let (sch, slt) = (b[0], b[1]);
    let mut i = 2usize;
    let n = crate::gov::decode_compact_u32(b, &mut i)? as usize;
    if i + n > b.len() {
        return Err(format!(
            "AuthorisedKeys pk length {n} does not fit ({} bytes)",
            b.len()
        ));
    }
    Ok((sch, slt, b[i..i + n].to_vec()))
}

/// Storage key for `PqAccounts::AuthorisedKeys(account)` (row 443: shared by
/// the async reader and the heartbeat's sync mismatch check).
pub fn authorised_key_storage_key(account: &[u8; 32]) -> Vec<u8> {
    let mut key = sp_core::hashing::twox_128(b"PqAccounts").to_vec();
    key.extend_from_slice(&sp_core::hashing::twox_128(b"AuthorisedKeys"));
    key.extend_from_slice(&crate::gov::blake2_128_concat(account));
    key
}

/// Read `PqAccounts::AuthorisedKeys(account)` over JSON-RPC. `None` when empty.
pub async fn fetch_authorised_key(
    endpoint: &str,
    account: &[u8; 32],
) -> Result<Option<(u8, u8, Vec<u8>)>, String> {
    let key = authorised_key_storage_key(account);
    let raw = rpc_call(
        endpoint,
        "state_getStorage",
        serde_json::json!([format!("0x{}", hex::encode(&key))]),
    )
    .await?;
    let Some(h) = raw.as_str() else {
        return Ok(None);
    };
    let b = hex::decode(h.trim_start_matches("0x"))
        .map_err(|e| format!("invalid AuthorisedKeys hex: {e}"))?;
    if b.is_empty() {
        return Ok(None);
    }
    Ok(Some(parse_authorised_key(&b)?))
}

/// Outcome of an automatic rekey attempt (row 430).
#[derive(Clone, Debug, PartialEq)]
pub enum AutoRekey {
    SkippedBeforeSpec56(u32),
    AlreadyRekeyed,
    Rekeyed { tx_hash: String, pq_address: String },
    Conflict { existing_pq_address: String },
}

/// Row 430: a node whose signer is a legacy sr25519 wallet rekeys itself to
/// ML-DSA-65 on start, once the runtime is spec 56+.
///
/// Idempotent: an existing `<base>/pq-keystore.json` is reused, and an account
/// whose `AuthorisedKeys` already holds this key is left alone. It never
/// creates a key before spec 56 and never overwrites a different authorised
/// key. The old sr25519 key stays valid (the runtime keeps both — the
/// permanent overlap), so nothing is locked out if this fails.
pub async fn auto_rekey_from_secret(
    endpoint: &str,
    base: &std::path::Path,
    secret: &str,
) -> Result<AutoRekey, String> {
    use sp_core::crypto::Pair as _;
    let pair = sr25519::Pair::from_string(secret, None)
        .map_err(|e| format!("cannot derive the legacy sr25519 signer for auto-rekey: {e:?}"))?;
    let account = pair.public().0;
    let spec = fetch_spec_version(endpoint).await?;
    if spec < PQ_ACCOUNTS_SPEC_VERSION {
        return Ok(AutoRekey::SkippedBeforeSpec56(spec));
    }
    let kpath = pq_keystore_path(base);
    let key = if kpath.is_file() {
        let raw = std::fs::read_to_string(&kpath)
            .map_err(|e| format!("cannot read {}: {e}", kpath.display()))?;
        pq_keystore_from_json(&raw)?
    } else {
        let k = PqKey::generate()?;
        write_private(&kpath, &pq_keystore_json(&k))?;
        k
    };
    let pq_address = ss58(&key.account);
    let authorised = fetch_authorised_key(endpoint, &account).await?;
    let decision = rekey_decision(
        spec,
        authorised.as_ref().map(|(s, t, p)| (*s, *t, p.as_slice())),
        &key,
    );
    let make_record = |tx_hash: String| PqRekeyRecord {
        account: ss58(&account),
        pq_address: pq_address.clone(),
        pq_pk_hex: format!("0x{}", hex::encode(&key.pk)),
        scheme: PQ_SCHEME_ML_DSA_65,
        salt: key.salt,
        tx_hash,
        rekeyed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    match decision {
        RekeyDecision::RefuseBeforeSpec56 => Ok(AutoRekey::SkippedBeforeSpec56(spec)),
        RekeyDecision::Conflict => {
            let existing = authorised
                .as_ref()
                .map(|(s, t, p)| ss58(&pq_account_id(*s, *t, p)))
                .unwrap_or_default();
            Ok(AutoRekey::Conflict {
                existing_pq_address: existing,
            })
        }
        RekeyDecision::AlreadyAuthorised => {
            if !pq_rekey_record_path(base).is_file() {
                let rec = make_record("already-authorised".to_string());
                write_private(
                    &pq_rekey_record_path(base),
                    &serde_json::to_string_pretty(&rec).unwrap_or_default(),
                )?;
            }
            Ok(AutoRekey::AlreadyRekeyed)
        }
        RekeyDecision::Authorise => {
            let client = crate::chain::signer::connect(endpoint)
                .await
                .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
            let call = authorise_pq_key_call(&client, &key).await?;
            let p = fetch_params(endpoint, &account, None).await?;
            let xt = sr25519_call_extrinsic(&pair, &call, &p);
            let tx_hash = submit_extrinsic(endpoint, &xt).await?;
            let mut confirmed = false;
            for _ in 0..20 {
                if let Ok(Some((sch, slt, pk))) = fetch_authorised_key(endpoint, &account).await {
                    if sch == PQ_SCHEME_ML_DSA_65 && slt == key.salt && pk == key.pk {
                        confirmed = true;
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            }
            if !confirmed {
                return Err(format!(
                    "pq-authorise tx {tx_hash} submitted but AuthorisedKeys(account) did not \
                     confirm it within 30 s"
                ));
            }
            let rec = make_record(tx_hash.clone());
            write_private(
                &pq_rekey_record_path(base),
                &serde_json::to_string_pretty(&rec).unwrap_or_default(),
            )?;
            Ok(AutoRekey::Rekeyed {
                tx_hash,
                pq_address,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(seed_byte: u8) -> PqKey {
        PqKey::from_seed([seed_byte; 32]).expect("key")
    }

    fn params() -> ExtrinsicParams {
        ExtrinsicParams {
            spec_version: 55,
            tx_version: 1,
            genesis_hash: [9u8; 32],
            nonce: 7,
        }
    }

    /// Drop the SCALE `Vec<u8>` length prefix that `UncheckedExtrinsic::encode`
    /// starts with (compact single/two/four-byte modes).
    fn strip_len_prefix(xt: &[u8]) -> &[u8] {
        let n = match xt[0] & 0b11 {
            0b00 => 1,
            0b01 => 2,
            0b10 => 4,
            _ => panic!("unexpected compact mode in test fixture"),
        };
        &xt[n..]
    }

    #[test]
    fn compact_matches_parity_scale_codec() {
        // Literal encodings from parity-scale-codec's Compact<u128>:
        // single-byte mode is (n << 2) | 0b00.
        let cases: [(u128, &[u8]); 9] = [
            (0, &[0x00]),
            (1, &[0x04]),
            (26, &[0x68]),
            (63, &[0xfc]),
            (64, &[0x01, 0x01]),
            (300, &[0xb1, 0x04]),
            (16_383, &[0xfd, 0xff]),
            (16_384, &[0x02, 0x00, 0x01, 0x00]),
            (1_000_000, &[0x02, 0x09, 0x3d, 0x00]),
        ];
        for (n, want) in cases {
            assert_eq!(compact(n), want, "n={n}");
        }
    }

    #[test]
    fn remark_call_decodes_as_the_runtime_expects() {
        // System::remark: pallet 0, call 0, compact len, bytes — the same shape
        // the runtime's `frame_system::Call::remark` round-trips.
        let call = remark_call(b"spec56 rehearsal pq-remark");
        assert_eq!(call[2], 26 << 2, "compact length byte for 26 bytes is 0x68");
    }

    #[test]
    fn address_is_a_hash_and_lands_off_curve() {
        let k = key(42);
        assert_eq!(k.pk.len(), ML_DSA_65_PK_LEN);
        assert_eq!(k.account, pq_account_id(PQ_SCHEME_ML_DSA_65, k.salt, &k.pk));
        assert!(!is_curve_point(&k.account), "address must be off-curve");
        assert_ne!(&k.account[..], &k.pk[..32], "never a truncated key");
        // Derivation is deterministic: the same seed rebuilds the same address.
        assert_eq!(PqKey::from_seed([42u8; 32]).unwrap().account, k.account);
        assert_ne!(
            key(43).account,
            k.account,
            "different seed, different address"
        );
    }

    #[test]
    fn signature_verifies_over_a_message_and_rejects_tampering() {
        let k = key(7);
        let sig = k.sign(b"gpn pq wallet");
        assert_eq!(sig.len(), ML_DSA_65_SIG_LEN);
        assert!(verify_ml_dsa_65(b"gpn pq wallet", &k.pk, &sig));
        assert!(!verify_ml_dsa_65(b"gpn pq walleX", &k.pk, &sig));
        let mut bad = sig.clone();
        bad[0] ^= 1;
        assert!(!verify_ml_dsa_65(b"gpn pq wallet", &k.pk, &bad));
    }

    #[test]
    fn remark_extrinsic_is_signed_by_the_derived_address_and_verifies() {
        let k = key(11);
        let p = params();
        let xt = pq_remark_extrinsic(&k, None, b"hello from a PQ wallet", &p);
        let xt = strip_len_prefix(&xt);

        // Shape: version, 32-byte account, GpnSignature::MlDsa65{sch,slt,pk,sig}.
        assert_eq!(xt[0], SIGNED_EXTRINSIC_VERSION);
        let mut account = [0u8; 32];
        account.copy_from_slice(&xt[1..33]);
        assert_eq!(account, k.account, "signer is the hashed PQ address");
        assert_eq!(xt[33], SIG_VARIANT_ML_DSA65);
        assert_eq!(xt[34], PQ_SCHEME_ML_DSA_65);
        assert_eq!(xt[35], k.salt);
        let pk = &xt[36..36 + ML_DSA_65_PK_LEN];
        let sig = &xt[36 + ML_DSA_65_PK_LEN..36 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN];
        assert_eq!(pk, k.pk.as_slice());
        assert_eq!(sig.len(), ML_DSA_65_SIG_LEN);

        // The signature covers the payload the runtime will rebuild.
        let call = remark_call(b"hello from a PQ wallet");
        let msg = b"hello from a PQ wallet";
        let mut expected_call = vec![0u8, 0u8];
        expected_call.extend_from_slice(&compact(msg.len() as u128));
        expected_call.extend_from_slice(msg);
        assert_eq!(call, expected_call);
        let payload = signing_payload(&call, &p);
        assert!(
            verify_ml_dsa_65(&payload, pk, sig),
            "signature must verify over call ++ extra ++ additional"
        );

        // Extrinsic tail = extra (era, nonce, tip) then the call.
        let tail = &xt[36 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN..];
        assert_eq!(tail, [extra_bytes(&p), call].concat());
    }

    #[test]
    fn call_extrinsic_signs_any_call_from_the_pq_address() {
        // Row 431: a brand-new PQ wallet submits a real call (Balances transfer
        // shape: pallet 4, call 0, dest, amount) from its own hashed address.
        let k = key(31);
        let p = params();
        let call = vec![4u8, 0u8, 0xAB, 0xCD];
        let xt = pq_call_extrinsic(&k, &call, &p);
        let xt = strip_len_prefix(&xt);
        let mut account = [0u8; 32];
        account.copy_from_slice(&xt[1..33]);
        assert_eq!(account, k.account, "signer is the PQ wallet's own address");
        let pk = &xt[36..36 + ML_DSA_65_PK_LEN];
        let sig = &xt[36 + ML_DSA_65_PK_LEN..36 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN];
        let payload = signing_payload(&call, &p);
        assert!(
            verify_ml_dsa_65(&payload, pk, sig),
            "the ML-DSA-65 signature covers the arbitrary call"
        );
        let tail = &xt[36 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN..];
        assert_eq!(tail, [extra_bytes(&p), call].concat());
    }

    #[test]
    fn rekeyed_account_keeps_its_address_while_the_pq_key_signs() {
        let k = key(13);
        let legacy = [0xABu8; 32]; // a pre-existing (sr25519-born) account id
        let p = params();
        let xt = pq_remark_extrinsic(&k, Some(legacy), b"rekeyed", &p);
        let xt = strip_len_prefix(&xt);
        let mut account = [0u8; 32];
        account.copy_from_slice(&xt[1..33]);
        assert_eq!(account, legacy, "the address never changes on rekey");
        let pk = &xt[36..36 + ML_DSA_65_PK_LEN];
        let sig = &xt[36 + ML_DSA_65_PK_LEN..36 + ML_DSA_65_PK_LEN + ML_DSA_65_SIG_LEN];
        let payload = signing_payload(&remark_call(b"rekeyed"), &p);
        assert!(
            verify_ml_dsa_65(&payload, pk, sig),
            "the authorised PQ key signs for the legacy account"
        );
    }

    #[test]
    fn payload_over_256_bytes_is_hashed() {
        let p = params();
        let call = remark_call(&vec![b'x'; 300]);
        let payload = signing_payload(&call, &p);
        assert_eq!(payload.len(), 32, "long payloads are blake2-256 hashed");
    }

    #[test]
    fn keystore_roundtrips_and_refuses_a_wrong_crypto() {
        let k = key(17);
        let js = pq_keystore_json(&k);
        let back = pq_keystore_from_json(&js).expect("parse");
        assert_eq!(back.account, k.account);
        assert_eq!(back.seed, k.seed);
        let bad = js.replace("ml-dsa-65", "sr25519");
        assert!(pq_keystore_from_json(&bad).is_err());
    }

    #[test]
    fn auto_rekey_refuses_before_spec_56_and_never_overwrites_a_different_key() {
        let k = key(21);
        assert_eq!(
            rekey_decision(55, None, &k),
            RekeyDecision::RefuseBeforeSpec56
        );
        assert_eq!(rekey_decision(56, None, &k), RekeyDecision::Authorise);
        assert_eq!(
            rekey_decision(56, Some((PQ_SCHEME_ML_DSA_65, k.salt, &k.pk)), &k),
            RekeyDecision::AlreadyAuthorised,
            "the same PQ key already authorised is an idempotent no-op"
        );
        let other = key(22);
        assert_eq!(
            rekey_decision(56, Some((PQ_SCHEME_ML_DSA_65, other.salt, &other.pk)), &k),
            RekeyDecision::Conflict,
            "a different authorised key is a conflict, never an overwrite"
        );
    }

    #[test]
    fn authorised_keys_storage_value_decodes() {
        // PqPublicKey { sch: 1, slt: 7, pk: 4 bytes } with a SCALE compact len.
        let raw = [1u8, 7, 4u8 << 2, b'p', b'k', b'1', b'2'];
        let (sch, slt, pk) = parse_authorised_key(&raw).expect("decode");
        assert_eq!((sch, slt), (1, 7));
        assert_eq!(pk, b"pk12");
        assert!(parse_authorised_key(&[1, 2]).is_err());
        assert!(parse_authorised_key(&[1, 2, 4u8 << 2, b'x']).is_err());
    }

    #[test]
    fn rekey_record_roundtrips_under_the_base_path() {
        let dir = std::env::temp_dir().join(format!("gpn-pq-rekey-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let rec = PqRekeyRecord {
            account: "5Old".into(),
            pq_address: "5New".into(),
            pq_pk_hex: "0x00".into(),
            scheme: 1,
            salt: 3,
            tx_hash: "0xabc".into(),
            rekeyed_at: 7,
        };
        write_private(
            &pq_rekey_record_path(&dir),
            &serde_json::to_string(&rec).unwrap(),
        )
        .expect("write record");
        let back: PqRekeyRecord =
            serde_json::from_value(read_rekey_record(&dir).expect("record present")).unwrap();
        assert_eq!(back, rec);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_authorised_pq_key_only_for_the_account_its_record_names() {
        let dir = std::env::temp_dir().join(format!("gpn-pq-load-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let k = key(9);
        write_private(&pq_keystore_path(&dir), &pq_keystore_json(&k)).expect("keystore");
        let acct = ss58(&[3u8; 32]);
        let rec = PqRekeyRecord {
            account: acct.clone(),
            pq_address: ss58(&k.account),
            pq_pk_hex: format!("0x{}", hex::encode(&k.pk)),
            scheme: PQ_SCHEME_ML_DSA_65,
            salt: k.salt,
            tx_hash: "0xabc".into(),
            rekeyed_at: 7,
        };
        write_private(
            &pq_rekey_record_path(&dir),
            &serde_json::to_string(&rec).unwrap(),
        )
        .expect("record");
        let loaded = load_authorised_pq_key(&dir, &acct).expect("matching account loads");
        assert_eq!(loaded.account, k.account);
        assert!(load_authorised_pq_key(&dir, &ss58(&[4u8; 32])).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
