//! Shared Substrate signer plumbing for the GPN runtime.
//!
//! The GPN runtime declares `pub type Address = AccountId` (bare `AccountId32`),
//! so the default `SubstrateConfig` (which wraps the address in `MultiAddress`)
//! adds an extra SCALE variant byte that breaks extrinsic decoding on the node.
//! We therefore use a custom `GpnConfig` and a `Signer` backed by an
//! `sp_core::sr25519::Pair` (v28), which avoids the `substrate-compat` feature
//! (that would drag in a conflicting sp-core v31).
//!
//! This is the shared home for the plumbing originally introduced in
//! `gpn_seed_feed` (Cycle 22) so the agent's `ChainClient` can submit
//! *signed* extrinsics too (e.g. `GPUAttestation::submit_attestation`).

use sp_core::{crypto::Pair as _, sr25519};
use subxt::{
    backend::{legacy::LegacyRpcMethods, rpc::RpcClient},
    config::{
        substrate::{BlakeTwo256, SubstrateHeader, H256},
        Config, DefaultExtrinsicParams,
    },
    dynamic::Value,
    tx::{Payload, Signer},
    utils::AccountId32,
    OnlineClient,
};

/// The GPN runtime's `Signature` enum (`gpn-node/runtime/src/pq.rs`,
/// `GpnSignature`) — the three classical variants byte-identical to
/// `sp_runtime::MultiSignature`, plus `MlDsa65 { sch, salt, pk, sig }` as
/// SCALE variant 3, which exists on every spec-56+ chain (row 428).
///
/// subxt's `MultiSignature` has no variant 3, so a rekeyed account's
/// authorised ML-DSA-65 key could never sign an extrinsic the node accepts
/// (row 429). The encoding below mirrors the runtime enum exactly — the
/// fixed-size arrays are written raw, with NO length prefix (a `Vec`'s SCALE
/// encoding would add one and the runtime would decode the signature as
/// garbage).
#[derive(Clone, Debug)]
pub enum GpnSignature {
    Ed25519([u8; 64]),
    Sr25519([u8; 64]),
    Ecdsa([u8; 65]),
    MlDsa65 {
        sch: u8,
        salt: u8,
        pk: Vec<u8>,
        sig: Vec<u8>,
    },
}

impl subxt::ext::codec::Encode for GpnSignature {
    fn size_hint(&self) -> usize {
        match self {
            Self::Ed25519(_) | Self::Sr25519(_) => 65,
            Self::Ecdsa(_) => 66,
            Self::MlDsa65 { pk, sig, .. } => 3 + pk.len() + sig.len(),
        }
    }

    fn encode_to<T: subxt::ext::codec::Output + ?Sized>(&self, dest: &mut T) {
        match self {
            Self::Ed25519(s) => {
                dest.push_byte(0);
                dest.write(s);
            }
            Self::Sr25519(s) => {
                dest.push_byte(1);
                dest.write(s);
            }
            Self::Ecdsa(s) => {
                dest.push_byte(2);
                dest.write(s);
            }
            Self::MlDsa65 { sch, salt, pk, sig } => {
                dest.push_byte(3);
                dest.push_byte(*sch);
                dest.push_byte(*salt);
                dest.write(pk);
                dest.write(sig);
            }
        }
    }
}

/// Custom config matching the GPN runtime: `Address = AccountId32` (bare).
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum GpnConfig {}

impl Config for GpnConfig {
    type Hash = H256;
    type AccountId = AccountId32;
    type Address = AccountId32;
    type Signature = GpnSignature;
    type Hasher = BlakeTwo256;
    type Header = SubstrateHeader<u32, BlakeTwo256>;
    type ExtrinsicParams = DefaultExtrinsicParams<Self>;
    type AssetId = u32;
}

/// A `Signer` backed by an `sp_core::sr25519::Pair` (v28), mapped into the GPN
/// runtime's types (AccountId32 / GpnSignature).
///
/// Row 429: when the account has a completed PQ rekey record in the node's
/// base dir (`pq-rekey.json` + `pq-keystore.json`), this signer signs with the
/// **authorised ML-DSA-65 key** instead of sr25519 — the runtime accepts either
/// for a rekeyed account (the permanent overlap).
#[derive(Clone)]
pub struct Sr25519Signer {
    /// `None` for a PQ-native account (row 431): its address is derived from
    /// the ML-DSA-65 key, so there is no sr25519 pair to carry.
    pair: Option<sr25519::Pair>,
    pq_key: Option<std::sync::Arc<crate::pq::PqKey>>,
    /// The 32-byte account this signer speaks for. For a rekeyed legacy
    /// account this is the sr25519 address (authorised via `PqAccounts`);
    /// for a PQ-native account it is `pq_key.account`.
    account: [u8; 32],
}

impl Sr25519Signer {
    /// Build a signer from a Substrate dev URI (e.g. `//Alice`).
    ///
    /// Row 429: if the node's base dir holds a completed PQ rekey record for
    /// *this* account (`pq-rekey.json` + `pq-keystore.json`), the authorised
    /// ML-DSA-65 key is attached and used to sign from then on. A dev URI or
    /// an account with no rekey record is an ordinary sr25519 signer.
    pub fn from_uri(uri: &str) -> Result<Self, Box<dyn std::error::Error>> {
        // Row 431: a `pq:0x<seed>` signer URI names a PQ-native account.
        if let Some(key) = crate::pq::pq_key_from_uri(uri)
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?
        {
            return Ok(Self::from_pq_key(key));
        }
        let pair = sr25519::Pair::from_string(uri, None)
            .map_err(|e| format!("invalid signer URI '{}': {}", uri, e))?;
        let account = pair.public().0;
        let pq_key = crate::pq::load_authorised_pq_key(
            &crate::pq::pq_base_dir(),
            &crate::pq::ss58(&account),
        )
        .map(std::sync::Arc::new);
        Ok(Self {
            pair: Some(pair),
            pq_key,
            account,
        })
    }

    /// Build a signer for a **PQ-native** account (row 431): the account id
    /// is derived from the ML-DSA-65 key (`blake2_256("PQA"||scheme||salt||pk)`)
    /// and there is no sr25519 pair at all. `sign` emits the
    /// `GpnSignature::MlDsa65` envelope, which the runtime verifies
    /// statelessly against the derived address.
    pub fn from_pq_key(key: crate::pq::PqKey) -> Self {
        Self {
            pair: None,
            account: key.account,
            pq_key: Some(std::sync::Arc::new(key)),
        }
    }

    /// Attach an ML-DSA-65 key to this signer explicitly (tests, and callers
    /// that already hold the authorised key).
    pub fn with_pq_key(mut self, key: crate::pq::PqKey) -> Self {
        self.pq_key = Some(std::sync::Arc::new(key));
        self
    }

    /// True when this signer speaks for a PQ-native account (no sr25519 pair).
    pub fn is_pq_native(&self) -> bool {
        self.pair.is_none()
    }

    /// Build a signer from an already-constructed sr25519 pair (used by the
    /// off-chain channel manager when both parties co-sign in one process).
    pub fn from_pair(pair: sr25519::Pair) -> Self {
        Self {
            account: pair.public().0,
            pair: Some(pair),
            pq_key: None,
        }
    }

    /// Borrow the underlying sr25519 pair (for `Pair::verify` and public-key
    /// reads). `None` for a PQ-native signer — there is no sr25519 key.
    pub fn pair(&self) -> Option<&sr25519::Pair> {
        self.pair.as_ref()
    }

    /// Sign an arbitrary message for an off-chain verifier, returning the
    /// wire form that verifier accepts (row 429): the tagged
    /// `mldsa65:<salt>:<pk_hex>:<sig_hex>` when an authorised PQ key is
    /// attached, otherwise the bare hex sr25519 signature clients have always
    /// sent. Use this instead of `pair().sign(..)` so a rekeyed account never
    /// emits a classical signature its verifier must refuse.
    pub fn sign_message(&self, msg: &[u8]) -> String {
        if let Some(key) = &self.pq_key {
            let sig = key.sign(msg);
            return format!(
                "mldsa65:{}:{}:{}",
                key.salt,
                hex::encode(&key.pk),
                hex::encode(&sig)
            );
        }
        use sp_core::crypto::Pair as _;
        let pair = self
            .pair
            .as_ref()
            .expect("a signer with no PQ key is sr25519 by construction");
        hex::encode(pair.sign(msg).0)
    }
}

impl Sr25519Signer {
    /// Sign an arbitrary 32-byte payload with the raw sr25519 key, returning the
    /// 64-byte signature. Used by the off-chain escrow channel manager, whose
    /// signatures are verified directly on-chain by `ChannelAuth` (sr25519 over
    /// the domain-separated settle payload) — **not** wrapped in an extrinsic,
    /// so the subxt `Signer` trait's extrinsic-signing path does not apply.
    pub fn sign_raw(&self, payload: &[u8; 32]) -> [u8; 64] {
        use sp_core::crypto::Pair as _;
        self.pair
            .as_ref()
            .expect("sign_raw is sr25519-only; a PQ-native signer signs via pq_sign")
            .sign(payload)
            .0
    }

    /// Row 429: sign an arbitrary payload with the authorised ML-DSA-65 key
    /// when one is attached, returning `(salt, pk, sig)`; `None` for an
    /// un-rekeyed signer. Callers that wrap a signature in their own wire
    /// type (the off-chain channel's `Signature64`) use this so a rekeyed
    /// account never emits a classical signature its verifier must refuse.
    pub fn pq_sign(&self, payload: &[u8]) -> Option<(u8, Vec<u8>, Vec<u8>)> {
        let key = self.pq_key.as_ref()?;
        Some((key.salt, key.pk.clone(), key.sign(payload)))
    }

    /// The account's ss58-less 32-byte public key (for `Channel` party matching).
    pub fn public_key(&self) -> [u8; 32] {
        self.account
    }

    /// Row 443: does this signer carry an attached ML-DSA-65 key?
    pub fn has_pq_key(&self) -> bool {
        self.pq_key.is_some()
    }

    /// Row 443: the PQ address of the attached key, for the mismatch log.
    pub fn pq_key_ss58(&self) -> Option<String> {
        self.pq_key.as_ref().map(|k| crate::pq::ss58(&k.account))
    }

    /// Row 443: drop the attached PQ key when it is NOT what the chain's
    /// `PqAccounts::AuthorisedKeys(account)` holds, so the signer falls back
    /// to the sr25519 overlap (a rekeyed legacy account keeps both on chain)
    /// and the provider still serves instead of signing with an unauthorised
    /// key forever. A PQ-native signer (no sr25519 pair) is never stripped.
    /// Returns true when a key was dropped.
    pub fn drop_unauthorised_pq_key(&mut self, authorised: Option<(u8, u8, &[u8])>) -> bool {
        let Some(key) = self.pq_key.as_ref() else {
            return false;
        };
        let matches = matches!(
            authorised,
            Some((sch, slt, pk))
                if sch == crate::pq::PQ_SCHEME_ML_DSA_65
                    && slt == key.salt
                    && pk == key.pk.as_slice()
        );
        if matches || self.pair.is_none() {
            return false;
        }
        self.pq_key = None;
        true
    }
}

impl Signer<GpnConfig> for Sr25519Signer {
    fn account_id(&self) -> AccountId32 {
        AccountId32(self.account)
    }

    fn address(&self) -> AccountId32 {
        AccountId32(self.account)
    }

    fn sign(&self, signer_payload: &[u8]) -> GpnSignature {
        if let Some(key) = &self.pq_key {
            let sig = key.sign(signer_payload);
            return GpnSignature::MlDsa65 {
                sch: crate::pq::PQ_SCHEME_ML_DSA_65,
                salt: key.salt,
                pk: key.pk.clone(),
                sig,
            };
        }
        let pair = self
            .pair
            .as_ref()
            .expect("a signer with no PQ key is sr25519 by construction");
        let sig = pair.sign(signer_payload);
        GpnSignature::Sr25519(sig.0)
    }
}

/// Connect to the GPN chain with the runtime-correct config.
pub async fn connect(
    endpoint: &str,
) -> Result<OnlineClient<GpnConfig>, Box<dyn std::error::Error>> {
    connect_robust::<GpnConfig>(endpoint).await
}

/// Robustly construct an [`OnlineClient`] that tolerates a **pruned finalized
/// block** on PoW chains without a finality gadget (GRANDPA).
///
/// The default [`OnlineClient::from_url`] fetches the chain metadata at the
/// *latest finalized* block. On a PoW dev/testnet chain the finalized head
/// stays stuck at genesis (#0) forever, and once the node prunes state past
/// that block the metadata fetch fails with `UnknownBlock: State already
/// discarded for <genesis>`, which makes `from_url` return `Err` and every
/// downstream read silently fall back to placeholder defaults (nonce 0,
/// balance 0, "not staked").
///
/// Connect using the **best (head) block** metadata, falling back to the normal
/// `from_url` connection only if the head-block path fails.
///
/// Rationale: on this PoW chain the finalized head stays at genesis (#0), so
/// `from_url` fetches **genesis-era** metadata. Reads are fine, but dynamic
/// calls resolve their call index against that metadata — so after a runtime
/// upgrade a call to a *new* extrinsic (e.g. `ComputeMarketplace::fail_job`)
/// would encode the wrong index and be rejected ("variant doesn't exist").
/// Best-block metadata always matches the running runtime.
pub async fn connect_robust<T: Config>(
    endpoint: &str,
) -> Result<OnlineClient<T>, Box<dyn std::error::Error>> {
    remember_endpoint(endpoint);
    // Preferred: metadata at the best (head) block — always available and
    // matches the current runtime (survives forkless upgrades).
    if let Some(client) = connect_best_block::<T>(endpoint).await {
        return Ok(client);
    }
    // Fallback: normal connection (finalized-block metadata).
    Ok(OnlineClient::<T>::from_url(endpoint).await?)
}

/// Build an [`OnlineClient`] from best-block metadata. `None` on any RPC error.
async fn connect_best_block<T: Config>(endpoint: &str) -> Option<OnlineClient<T>> {
    let rpc = RpcClient::from_insecure_url(endpoint).await.ok()?;
    let methods = LegacyRpcMethods::<T>::new(rpc.clone());
    let genesis_hash = methods.genesis_hash().await.ok()?;
    let best_hash = methods.chain_get_block_hash(None).await.ok()??;
    // `state_get_runtime_version` returns the legacy RPC `RuntimeVersion`; the
    // client constructor wants the `subxt_core` one.
    let legacy_rt = methods
        .state_get_runtime_version(Some(best_hash))
        .await
        .ok()?;
    let runtime_version = subxt::client::RuntimeVersion {
        spec_version: legacy_rt.spec_version,
        transaction_version: legacy_rt.transaction_version,
    };
    let metadata = methods.state_get_metadata(Some(best_hash)).await.ok()?;
    OnlineClient::<T>::from_rpc_client_with(genesis_hash, runtime_version, metadata, rpc).ok()
}

/// Read the account's current on-chain nonce from the **head** block (so a
/// second+ tx from the same account isn't rejected as `Transaction is
/// outdated` — see `submit_signed`). Returns 0 if the chain is unreachable or
/// the account doesn't exist yet.
/// Current on-chain runtime `spec_version` via JSON-RPC. `None` if unreachable.
///
/// Used to detect a mid-run **runtime upgrade**: a long-lived client's metadata is
/// then stale and its dynamically-encoded calls are rejected/dropped, which (on the
/// pipelined path) silently diverges the nonce stream. On a change we re-seed the
/// stream (fresh best-block metadata + nonce).
pub async fn runtime_spec_version(endpoint: &str) -> Option<u32> {
    let http_url = endpoint
        .replace("ws://", "http://")
        .replace("wss://", "https://");
    let body =
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"state_getRuntimeVersion","params":[]});
    let resp = reqwest::Client::new()
        .post(&http_url)
        .json(&body)
        .send()
        .await
        .ok()?;
    let v: serde_json::Value = resp.json().await.ok()?;
    v.get("result")?
        .get("specVersion")?
        .as_u64()
        .map(|x| x as u32)
}

/// Snapshot of node RPC readiness, used by the **RPC-readiness gate** (queue
/// item 9c). See [`wait_until_ready`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeReadiness {
    /// The RPC answered at all.
    pub reachable: bool,
    /// Best (head) block number; `0` means the node is still at genesis.
    pub head_block: u64,
    /// Connected peers as reported by `system_health`.
    pub peers: u64,
    /// `system_health.isSyncing`.
    pub is_syncing: bool,
    /// `system_health.shouldHavePeers` — `false` on a single-node dev/testnet.
    pub should_have_peers: bool,
}

impl NodeReadiness {
    /// A node is **ready** once the RPC answers *and* it reports a live best
    /// block (head > 0) that is not syncing.
    ///
    /// We deliberately do NOT require `peers > 0`: a lone authority on a
    /// single-node testnet has no connected peers yet is fully healthy and
    /// producing blocks (requiring a peer would wedge that topology). But when
    /// the node itself says it *should* have peers and has none, it is still
    /// bootstrapping → not ready.
    pub fn is_ready(&self) -> bool {
        self.reachable
            && self.head_block > 0
            && !self.is_syncing
            && !(self.should_have_peers && self.peers == 0)
    }
}

/// Pure parser for the readiness snapshot: folds a `system_health` response, a
/// `chain_getHeader` response, and a `reachable` flag into a [`NodeReadiness`].
/// No I/O, so it is unit-testable without a live node.
pub fn parse_readiness(
    reachable: bool,
    health: Option<&serde_json::Value>,
    header: Option<&serde_json::Value>,
) -> NodeReadiness {
    fn field<'a>(v: Option<&'a serde_json::Value>, k: &str) -> Option<&'a serde_json::Value> {
        v.and_then(|x| x.get("result")).and_then(|r| r.get(k))
    }
    let peers = field(health, "peers").and_then(|x| x.as_u64()).unwrap_or(0);
    let is_syncing = field(health, "isSyncing")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let should_have_peers = field(health, "shouldHavePeers")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    // Header.number is a 0x-prefixed hex string.
    let head_block = field(header, "number")
        .and_then(|x| x.as_str())
        .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0);
    NodeReadiness {
        reachable,
        head_block,
        peers,
        is_syncing,
        should_have_peers,
    }
}

/// Probe the node RPC for readiness (two cheap JSON-RPC calls). Never fails:
/// an unreachable node simply yields `reachable = false`.
pub async fn check_node_ready(endpoint: &str) -> NodeReadiness {
    let http_url = endpoint
        .replace("ws://", "http://")
        .replace("wss://", "https://");
    let client = reqwest::Client::new();
    let post = |method: &str| {
        let url = http_url.clone();
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":[]});
        let client = client.clone();
        async move {
            client
                .post(&url)
                .json(&body)
                .send()
                .await
                .ok()?
                .json::<serde_json::Value>()
                .await
                .ok()
        }
    };
    let health = post("system_health").await;
    let header = post("chain_getHeader").await;
    let reachable = health.is_some() || header.is_some();
    parse_readiness(reachable, health.as_ref(), header.as_ref())
}

/// RPC-readiness gate: poll [`check_node_ready`] until the node is ready or
/// `timeout` elapses, then return the last snapshot. Callers gate their
/// startup / first writes on this so a long-lived client never fires
/// lifecycle txs at a node that is still booting or not yet producing blocks
/// (a not-ready node returns genesis-era state, which silently drops or
/// diverges the nonce stream — the documented post-restart / post-upgrade
/// stall). Non-fatal: on timeout the caller decides whether to proceed.
pub async fn wait_until_ready(
    endpoint: &str,
    timeout: std::time::Duration,
    poll: std::time::Duration,
) -> NodeReadiness {
    let start = std::time::Instant::now();
    loop {
        let r = check_node_ready(endpoint).await;
        if r.is_ready() || start.elapsed() >= timeout {
            return r;
        }
        tokio::time::sleep(poll).await;
    }
}

pub async fn current_nonce(
    client: &OnlineClient<GpnConfig>,
    endpoint: &str,
    account: &AccountId32,
) -> u64 {
    let addr = subxt::dynamic::storage(
        "System",
        "Account",
        vec![Value::from_bytes(account.as_ref() as &[u8; 32])],
    );
    // Resolve the best head block hash (JSON-RPC) so we don't read the stuck
    // finalized #0 on PoW dev chains.
    let http_url = endpoint
        .replace("ws://", "http://")
        .replace("wss://", "https://");
    let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "chain_getBlockHash", "params": [] });
    // Resolve the best head block hash asynchronously — a blocking reqwest
    // client inside the tokio runtime (the old `ureq_blocking_post`) triggered
    // a "Cannot drop a runtime in a context where blocking is not allowed"
    // panic at shutdown.
    let head_hash: Option<H256> = {
        async {
            let resp = reqwest::Client::new()
                .post(&http_url)
                .json(&body)
                .send()
                .await
                .ok()?;
            let v: serde_json::Value = resp.json().await.ok()?;
            let hex = v.get("result")?.as_str()?.trim_start_matches("0x");
            let bytes = hex::decode(hex).ok()?;
            if bytes.len() != 32 {
                None
            } else {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                Some(arr.into())
            }
        }
        .await
    };

    let fetch = async {
        let thunk = match head_hash {
            Some(h) => client.storage().at(h).fetch(&addr).await.ok()?,
            None => client
                .storage()
                .at_latest()
                .await
                .ok()?
                .fetch(&addr)
                .await
                .ok()?,
        }?;
        let v = thunk.to_value().ok()?.remove_context();
        // System::Account nonce is a Named composite with a `nonce` field.
        use subxt::ext::scale_value::ValueDef;
        if let ValueDef::Composite(c) = &v.value {
            if let subxt::ext::scale_value::Composite::Named(pairs) = c {
                if let Some((_, nv)) = pairs.iter().find(|(k, _)| k == "nonce") {
                    return nv.as_u128().map(|x| x as u64);
                }
            }
        }
        None
    };
    fetch.await.unwrap_or(0)
}

/// Should a long-lived submit loop heal its client and retry? Item #105: a
/// caller that holds one `OnlineClient` for hours (the oracle feed loop) must
/// reconnect when the socket died, but must NEVER retry a chain-level answer
/// (`UpdateTooSoon`, `NotAuthorized`, `BelowEligibilityFloor`, …) — the tx did
/// reach the node and re-sending it would be a second write with different
/// meaning. One heal per attempt, so a genuinely down RPC cannot hot-loop.
pub fn should_heal_and_retry(msg: &str, already_healed: bool) -> bool {
    !already_healed && super::is_connection_lost(msg)
}

/// Submit `call` from a **long-lived loop**: read the nonce, submit, and if the
/// RPC socket turns out to be dead (`RestartNeeded` / closed connection) rebuild
/// the client, re-read the nonce from the fresh connection and submit exactly
/// once more.
///
/// The returned client replaces the caller's, so the next iteration uses the
/// live one. A connection failure is not a rejection (the tx never reached the
/// node), so resubmitting the same call is safe; a chain-level error is returned
/// unchanged for the caller to interpret.
///
pub async fn submit_signed_reconnecting<Call>(
    client: &mut OnlineClient<GpnConfig>,
    endpoint: &str,
    call: &Call,
    signer: &Sr25519Signer,
) -> Result<(), Box<dyn std::error::Error>>
where
    Call: Payload,
{
    let nonce = current_nonce(&*client, endpoint, &signer.account_id()).await;
    match submit_signed(&*client, call, signer, nonce).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let msg = e.to_string();
            if !should_heal_and_retry(&msg, false) {
                return Err(e);
            }
            // `eprintln!` on purpose: `log` output is filtered out unless
            // `RUST_LOG` is set and the unit sets no filter — an invisible heal is
            // how the freeze in this item went unnoticed for 64 iterations.
            eprintln!("  ♻️ RPC socket lost ({msg}) — reconnecting and resubmitting once");
            match connect(endpoint).await {
                Ok(fresh) => {
                    *client = fresh;
                    let nonce = current_nonce(&*client, endpoint, &signer.account_id()).await;
                    submit_signed(&*client, call, signer, nonce).await
                }
                Err(ce) => {
                    // The node itself is down. Do NOT exit: a long-lived service
                    // keeps its cadence and tries again next cycle (the unit is
                    // `Restart=always`, but a restart would lose the loop state
                    // and hammer the RPC).
                    eprintln!(
                        "  ⚠️ reconnect failed ({ce}) — keeping the loop alive, retrying next cycle"
                    );
                    Err(e)
                }
            }
        }
    }
}

/// Submit a dynamic call signed by `signer` and wait for it to be **included and
/// dispatched successfully** on the best (not necessarily finalized) fork.
///
/// This is the Cycle-38 robustness fix: inclusion is NOT success. A tx that is
/// included but fails dispatch (e.g. `InsufficientBalance`, `InsufficientStake`)
/// still emits `System::ExtrinsicFailed` in the block — the old code broke on
/// `InBestBlock` and returned `Ok` unconditionally, so a failed extrinsic was
/// logged as "succeeded". This masked the `MinAttestationStake` unit bug (cycle
/// 38): the attestation deposit failed silently because the real stake was 1e21
/// raw = 1B GPN (unaffordable) rather than the intended 1,000 GPN.
///
/// We now call [`TxInBlock::wait_for_success`], which fetches the block events,
/// scans for `System::ExtrinsicFailed`, and returns the `DispatchError` if found.
/// It only decodes the event header + dispatch error (no fragile full dynamic
/// value decode), so it stays robust on the GPN runtime's custom `GpnConfig`.
///
/// Uses an **immortal** transaction — robust on fast-block dev chains where a
/// mortal 32-block window can expire before the tx is included.
///
/// `nonce` is the account's current on-chain nonce read from the **head** block.
/// It must be supplied explicitly: subxt's default reads the nonce from the
/// *finalized* block, which on a PoW dev chain with no finality gadget stays at
/// #0 — so a second+ tx from the same account would be rejected as
/// `Transaction is outdated` (stale nonce 0 vs. real nonce 1+).
/// Submit a signed call with nonce-retry/backoff for tx-pool collisions.
///
/// When two extrinsics from the same account are submitted back-to-back, the
/// second can read a stale nonce (the first is still in the node's tx pool, so
/// the on-chain `System::Account` nonce hasn't advanced yet) and collide —
/// surfacing as "Priority is too low" / "Transaction is outdated". We retry the
/// submission with an incremented nonce until the tx is accepted or a
/// non-nonce error is returned.
/// Submit an **unsigned** extrinsic and wait for inclusion.
///
/// Spec-50 entry: no account, no signature, no fee. `subxt`'s unsigned
/// `submit_and_watch` serialises the bytes as a JSON array, which this node
/// rejects (`invalid type: sequence, expected a hex string`), so the hex goes
/// to `author_submitExtrinsic` over plain JSON-RPC and inclusion is confirmed by
/// watching the pool.
pub async fn submit_unsigned<Call>(
    client: &OnlineClient<GpnConfig>,
    endpoint: &str,
    call: &Call,
) -> Result<(), Box<dyn std::error::Error>>
where
    Call: Payload,
{
    let unsigned = client.tx().create_unsigned(call)?;
    let bytes = unsigned.encoded();
    if std::env::var("GPN_TRACE_TX").ok().as_deref() == Some("1") {
        eprintln!("[trace-unsigned] hex={}", hex::encode(bytes));
    }
    let hex = format!("0x{}", hex::encode(bytes));

    // Substrate serves HTTP JSON-RPC on the same port as the websocket.
    let http = endpoint
        .replacen("ws://", "http://", 1)
        .replacen("wss://", "https://", 1);
    let rpc = |method: &'static str, params: serde_json::Value| {
        let http = http.clone();
        async move {
            let body = serde_json::json!({"id":1,"jsonrpc":"2.0","method":method,"params":params});
            let resp: serde_json::Value = reqwest::Client::new()
                .post(&http)
                .json(&body)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            if let Some(err) = resp.get("error") {
                return Err(format!("RPC error: {err}"));
            }
            Ok::<serde_json::Value, String>(resp)
        }
    };

    let submitted = rpc("author_submitExtrinsic", serde_json::json!([hex]))
        .await
        .map_err(|e| e.to_string())?;
    let _hash = submitted.get("result").cloned().unwrap_or_default();

    let started = std::time::Instant::now();
    loop {
        if started.elapsed() > std::time::Duration::from_secs(120) {
            return Err("unsigned extrinsic never left the pool (rejected or dropped)".into());
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let pending = rpc("author_pendingExtrinsics", serde_json::json!([]))
            .await
            .map_err(|e| e.to_string())?;
        let empty = pending
            .get("result")
            .and_then(|r| r.as_array())
            .map(|a| a.is_empty())
            .unwrap_or(true);
        if empty {
            return Ok(());
        }
    }
}

pub async fn submit_signed<Call>(
    client: &OnlineClient<GpnConfig>,
    call: &Call,
    signer: &Sr25519Signer,
    nonce: u64,
) -> Result<(), Box<dyn std::error::Error>>
where
    Call: Payload,
{
    const MAX_NONCE_RETRIES: u32 = 8;
    let mut nonce = nonce;
    for attempt in 0..MAX_NONCE_RETRIES {
        match submit_signed_once(client, call, signer, nonce).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if attempt + 1 < MAX_NONCE_RETRIES && is_nonce_collision(&e.to_string()) {
                    nonce += 1;
                    log::warn!(
                        "tx nonce collision; retrying with nonce {} (attempt {}/{})",
                        nonce,
                        attempt + 1,
                        MAX_NONCE_RETRIES
                    );
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err("nonce collision: exceeded maximum retries".into())
}

/// Strip the SCALE compact length prefix from an encoded extrinsic, yielding the
/// form a block body stores.
fn extrinsic_body(encoded: &[u8]) -> &[u8] {
    subxt::utils::strip_compact_prefix(encoded)
        .map(|(_, body)| body)
        .unwrap_or(encoded)
}

/// Decode one `chain_getBlock` body entry. The node returns these as arrays of
/// byte values (`[[40,5,2,...]]`), not hex strings; accept both.
fn json_extrinsic_bytes(v: &serde_json::Value) -> Option<Vec<u8>> {
    if let Some(s) = v.as_str() {
        let s = s.strip_prefix("0x").unwrap_or(s);
        return hex::decode(s).ok();
    }
    let arr = v.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for x in arr {
        out.push(u8::try_from(x.as_u64()?).ok()?);
    }
    Some(out)
}

/// Index of our own extrinsic in `block_hash`, or `None` if it cannot be
/// resolved. Uses the **raw** `chain_getBlock` because subxt's typed block-body
/// decode fails on this runtime (byte-array `extrinsics`), which is what made the
/// old code fall back to blaming any failure in the block on us.
async fn our_extrinsic_index(block_hash: &H256, our_body: &[u8]) -> Option<u32> {
    if our_body.is_empty() {
        return None;
    }
    let endpoint = known_endpoint()?;
    let rpc = RpcClient::from_insecure_url(&endpoint).await.ok()?;
    let raw: serde_json::Value = rpc
        .request(
            "chain_getBlock",
            subxt::backend::rpc::rpc_params![format!("{:?}", block_hash)],
        )
        .await
        .ok()?;
    let exts = raw.get("block")?.get("extrinsics")?.as_array()?;
    for (i, v) in exts.iter().enumerate() {
        let raw_ext = json_extrinsic_bytes(v)?;
        if is_our_extrinsic(our_body, extrinsic_body(&raw_ext)) {
            return Some(i as u32);
        }
    }
    None
}

/// The most recent endpoint this process connected to. Attribution needs a raw
/// RPC handle and `OnlineClient` deliberately exposes none; every client in this
/// process is built by [`connect`], which records the URL here.
fn known_endpoints() -> &'static std::sync::Mutex<Vec<String>> {
    static ENDPOINTS: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> =
        std::sync::OnceLock::new();
    ENDPOINTS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn remember_endpoint(endpoint: &str) {
    let book = known_endpoints();
    let mut v = book.lock().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|e| e == endpoint) {
        v.push(endpoint.to_string());
    }
}

fn known_endpoint() -> Option<String> {
    known_endpoints()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last()
        .cloned()
}

/// True when `candidate` is the very same extrinsic we submitted. Compares the
/// FULL signed bytes: the call bytes alone are identical for two different
/// senders of the same call (two providers racing `accept_job(N)`), so matching
/// on them can pick up the other party's extrinsic and inherit its failure.
fn is_our_extrinsic(our: &[u8], candidate: &[u8]) -> bool {
    !our.is_empty() && our == candidate
}

#[cfg(test)]
mod attribution_tests {
    use super::*;
    use subxt::ext::codec::Encode as _;

    #[test]
    fn only_the_exact_signed_extrinsic_is_ours() {
        // Two submissions of the SAME call (`accept_job(6528)`): identical call
        // bytes, different signature/nonce prefix. Only the first is ours.
        let ours = [0xAAu8, 0xBB, 0x0B, 0x0B, 0x84, 0x02];
        let theirs = [0xAAu8, 0xCC, 0x0B, 0x0B, 0x84, 0x02];
        assert_eq!(&ours[2..], &theirs[2..], "same call bytes by construction");
        assert!(is_our_extrinsic(&ours, &ours));
        assert!(!is_our_extrinsic(&ours, &theirs));
        // An empty expectation never matches anything (and never claims ours).
        assert!(!is_our_extrinsic(&[], &ours));
    }

    #[test]
    fn the_compact_prefix_is_stripped_before_comparison() {
        // A submitted extrinsic is `compact(len) ++ body`; a block-body one is
        // just `body`. Comparing the two raw forms never matches — which would
        // silently swallow every real dispatch failure (caught live: the
        // root-gate probe started reporting "ACCEPTED while signed").
        let body = [0x84u8, 0x04, 0x0B, 0x0B, 0x84, 0x02];
        let mut submitted = Vec::new();
        subxt::ext::codec::Compact(body.len() as u32).encode_to(&mut submitted);
        submitted.extend(body);
        assert_ne!(submitted.as_slice(), &body[..]);
        assert_eq!(extrinsic_body(&submitted), &body[..]);
        assert!(is_our_extrinsic(extrinsic_body(&submitted), &body));
    }

    #[test]
    fn both_block_body_encodings_are_read() {
        // The node hands back arrays of byte values; some nodes use hex strings.
        let body = [0x84u8, 0x04, 0x0B, 0x0B, 0x84, 0x02];
        let as_array = serde_json::json!(body.to_vec());
        assert_eq!(json_extrinsic_bytes(&as_array).unwrap(), body.to_vec());
        let as_hex = serde_json::json!(format!("0x{}", hex::encode(body)));
        assert_eq!(json_extrinsic_bytes(&as_hex).unwrap(), body.to_vec());
        // Junk never fabricates a match.
        assert!(json_extrinsic_bytes(&serde_json::json!("0xzz")).is_none());
        assert!(json_extrinsic_bytes(&serde_json::json!([1, 300])).is_none());
    }
}

/// True when an error string indicates a transaction-pool nonce collision.
fn is_nonce_collision(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("priority is too low")
        || m.contains("transaction is outdated")
        || m.contains("nonce is too low")
        || m.contains("already in pool")
        || m.contains("usurped")
        || m.contains("same nonce")
        || m.contains("duplicate")
}

async fn submit_signed_once<Call>(
    client: &OnlineClient<GpnConfig>,
    call: &Call,
    signer: &Sr25519Signer,
    nonce: u64,
) -> Result<(), Box<dyn std::error::Error>>
where
    Call: Payload,
{
    let params = subxt::config::DefaultExtrinsicParamsBuilder::<GpnConfig>::new()
        .nonce(nonce)
        .build();
    // Sign OFFLINE then submit_and_watch: the online `sign_and_submit_then_watch`
    // path routes through `refine_params`, which reads the account nonce + block
    // header at the *finalized* block. On a PoW chain without a finality gadget
    // the finalized head stays at genesis and its state is pruned, so that read
    // fails with "State already discarded". We resolve the nonce ourselves (see
    // `current_nonce`), so sign offline and submit the raw bytes directly.
    let signed = client.tx().create_signed_offline(call, signer, params)?;
    // #103 — keep the finished bytes of OUR extrinsic. Attribution of a
    // dispatch failure below must be exact: the *call* bytes are identical for
    // two different senders of the same call (e.g. two providers racing
    // `accept_job(6528)`), so matching on them can select the other party's
    // extrinsic. The signed bytes include the signature + nonce, so they are
    // unique to this submission.
    //
    // NOTE: `SubmittableExtrinsic::encoded()` carries the SCALE compact length
    // prefix, while a block-body extrinsic has it stripped — compare the BODIES.
    let our_extrinsic = extrinsic_body(signed.encoded()).to_vec();
    // GPN_TRACE_TX=1 prints the exact bytes handed to the pool. The pool judge
    // `pays_fee` from this encoded call BEFORE dispatch, so when a zero-balance
    // account is refused for fees while dispatch charges nothing, the only way
    // to tell "wrong bytes" from "wrong runtime" is to look at them.
    if std::env::var("GPN_TRACE_TX").ok().as_deref() == Some("1") {
        // `eprintln!` on purpose: log output is filtered unless RUST_LOG is set.
        eprintln!(
            "[trace-tx] len={} hex={}",
            our_extrinsic.len(),
            hex::encode(&our_extrinsic)
        );
    }
    let progress = signed.submit_and_watch().await?;

    // Wait for the tx to be included in a **best** block. We deliberately do
    // NOT wait for finalization (no GRANDPA gadget on a PoW chain, so
    // `finalized` stays at #0 forever).
    use subxt::tx::TxStatus;
    let mut progress = progress;
    // **Tx-inclusion timeout (Cycle 39 fix).** The old loop awaited
    // `progress.next()` with no bound: if a tx reached the pool but was never
    // included in a best block (evicted, subscription stall, node busy), the
    // loop hung forever and wedged the caller's accept/start lane — producing
    // the observed multi-minute claim→start gaps and follow-on
    // `JobNotRunning`/`MaxProviderCapacity` races. Bound it so the cycle can
    // recover instead of blocking the provider indefinitely.
    const TX_INCLUSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
    let included = match tokio::time::timeout(TX_INCLUSION_TIMEOUT, async {
        loop {
            match progress.next().await {
                Some(Ok(TxStatus::InBestBlock(ib))) => break Ok(ib),
                Some(Ok(TxStatus::Error { message })) => {
                    break Err(format!("tx error: {}", message))
                }
                Some(Ok(TxStatus::Invalid { message })) => {
                    break Err(format!("tx invalid: {}", message))
                }
                Some(Ok(TxStatus::Dropped { message })) => {
                    break Err(format!("tx dropped: {}", message))
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => break Err(e.to_string()),
                None => break Err("tx subscription dropped".to_string()),
            }
        }
    })
    .await
    {
        Ok(Ok(ib)) => ib,
        Ok(Err(msg)) => return Err(msg.into()),
        Err(_) => {
            return Err(format!(
                "tx inclusion timed out after {:?} (tx not in a best block)",
                TX_INCLUSION_TIMEOUT
            )
            .into());
        }
    };
    log::info!("tx included in best block {:?}", included.block_hash());

    // **Dispatch-outcome check (Cycle 38 robustness fix).** Inclusion in a block
    // is not success: a failing extrinsic still gets included, just with a
    // `System::ExtrinsicFailed` event. The OLD code broke on `InBestBlock` and
    // returned `Ok` unconditionally — a failed extrinsic was logged as
    // "succeeded" (this masked the `MinAttestationStake` unit bug in cycle 38).
    //
    // We read the block's `System::Events` storage via the proven dynamic-storage
    // path (the same `client.storage().at(hash).fetch()` used by `current_nonce`)
    // and decode it with `subxt::events::decode_from`, then scan for
    // `System::ExtrinsicFailed` and decode the pallet + error names from the raw
    // module-error bytes. We deliberately do NOT use `TxInBlock::wait_for_success`
    // or `TxInBlock::fetch_events`: both route through subxt's internal
    // `backend.storage_fetch_value` / `block_body` code, which hits a serde-JSON
    // conversion failure on the GPN runtime's custom types (`Serde json error:
    // ...`), yielding an unhelpful message even though the failure itself is
    // caught.
    let events_bytes = read_events_storage(client, included.block_hash()).await?;
    let events = subxt::events::Events::<GpnConfig>::decode_from(events_bytes, client.metadata());

    // **Dispatch-outcome check.** Inclusion in a block is not success: a failing
    // extrinsic still gets included, just with a `System::ExtrinsicFailed` event.
    //
    // #103 — attribution must be EXACT, because this chain packs several
    // providers' extrinsics into one block and the losers of an accept race
    // revert with `JobNotPending` every few seconds:
    //   * the previous code matched the *call* bytes, which are identical for
    //     two different senders of the same call (two providers racing
    //     `accept_job(6528)`), so it took the FIRST match — the other party's;
    //   * worse, `client.blocks().at(..).extrinsics()` ALWAYS fails here (the
    //     node returns `extrinsics` as arrays of byte values, not hex strings,
    //     so subxt's serde decode errors), so the index was never resolvable and
    //     the code fell through to "any failure in this block counts as ours".
    //     Observed consequence: `start #6528 failed: JobNotPending` — an error
    //     `start_job` cannot even raise (it raises `JobNotAccepted`) — while the
    //     job went `Running` in the same pass, i.e. our tx had succeeded.
    // Now: match the full signed bytes (signature + nonce + call ⇒ unique) from
    // the raw `chain_getBlock` body, and only do that work when the block
    // actually contains a failure.
    let failed_indexes: Vec<u32> = events
        .iter()
        .flatten()
        .filter(|ev| ev.pallet_name() == "System" && ev.variant_name() == "ExtrinsicFailed")
        .filter_map(|ev| match ev.phase() {
            subxt::events::Phase::ApplyExtrinsic(i) => Some(i),
            _ => None,
        })
        .collect();

    if failed_indexes.is_empty() {
        // Nothing failed in this block — our tx cannot have been the failure.
        log::info!(
            "tx dispatched successfully ({} event(s) in block)",
            events.len()
        );
        return Ok(());
    }

    let our_index = our_extrinsic_index(&included.block_hash(), &our_extrinsic).await;
    let blamed = match our_index {
        Some(ix) => failed_indexes.contains(&ix),
        None => {
            // We could not locate our own extrinsic, so we cannot prove either
            // outcome. Treat it as NOT failed — acting on a phantom failure is
            // strictly worse (it strands an accepted job, burns the #74
            // accept-retry budget, and can push the AP's job-id allocator off
            // the chain) — but say so, once per process.
            static UNRESOLVED: std::sync::Once = std::sync::Once::new();
            UNRESOLVED.call_once(|| {
                log::warn!(
                    "could not locate our own extrinsic in the included block — dispatch outcome unknown (treated as success; every caller's reconcile path repairs a genuinely missing transition)"
                );
            });
            false
        }
    };

    if !blamed {
        log::info!(
            "tx dispatched successfully ({} event(s) in block; {} failure(s) belonged to other senders)",
            events.len(),
            failed_indexes.len()
        );
        return Ok(());
    }

    let msg = events
        .iter()
        .flatten()
        .filter(|ev| ev.pallet_name() == "System" && ev.variant_name() == "ExtrinsicFailed")
        .find(|ev| matches!(ev.phase(), subxt::events::Phase::ApplyExtrinsic(i) if Some(i) == our_index))
        .map(|ev| describe_module_error(client, ev.field_bytes()))
        .unwrap_or_else(|| "ExtrinsicFailed (error not decodable)".to_string());
    let full = format!("tx included but FAILED dispatch: {}", msg);
    log::error!("{}", full);
    Err(full.into())
}

/// Submit a signed call and return as soon as the node has **accepted it into
/// the transaction pool** — WITHOUT waiting for block inclusion and WITHOUT
/// decoding the dispatch outcome.
///
/// This is the "untie from block time" primitive: a caller that needs a
/// *sequence* of state transitions (accept → start → submit_result → complete)
/// can assign them consecutive nonces and submit them back-to-back. Substrate's
/// tx pool orders per-account txs by nonce, so the chain dispatches them in
/// order even though we never block on a block. Cost per tx drops from
/// ~block-time (≈4s) to a pool-ack (≈ms).
///
/// Trade-off (deliberate): a tx that is included but fails dispatch is NOT
/// surfaced here. Correctness is repaired by the provider's reconcile loop,
/// which re-drives stragglers (see `gpn_llm_provider::process_once`). Use this
/// only for a signer account whose nonce stream is owned by this process.
pub async fn submit_signed_no_wait<Call>(
    client: &OnlineClient<GpnConfig>,
    call: &Call,
    signer: &Sr25519Signer,
    nonce: u64,
) -> Result<(), Box<dyn std::error::Error>>
where
    Call: Payload,
{
    let params = subxt::config::DefaultExtrinsicParamsBuilder::<GpnConfig>::new()
        .nonce(nonce)
        .build();
    // Sign offline (the online path routes through `refine_params`, which reads
    // the *finalized* block — stuck at genesis on a PoW chain). See
    // `submit_signed_once` for the full rationale.
    let mut progress = client
        .tx()
        .create_signed_offline(call, signer, params)?
        .submit_and_watch()
        .await?;

    // Await only until the node acknowledges the tx (Broadcast / Validated; we
    // may occasionally catch InBestBlock before we even look). Do NOT loop to
    // inclusion. A short timeout bounds the claim lane so a stalled pool can
    // never wedge the provider.
    use subxt::tx::TxStatus;
    const ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    let ack = tokio::time::timeout(ACK_TIMEOUT, async {
        loop {
            match progress.next().await {
                Some(Ok(TxStatus::Broadcasted { .. })) => break Ok(()),
                Some(Ok(TxStatus::Validated)) => break Ok(()),
                Some(Ok(TxStatus::InBestBlock(_))) => break Ok(()),
                Some(Ok(TxStatus::Error { message })) => break Err(format!("tx error: {message}")),
                Some(Ok(TxStatus::Invalid { message })) => {
                    break Err(format!("tx invalid: {message}"))
                }
                Some(Ok(TxStatus::Dropped { message })) => {
                    break Err(format!("tx dropped: {message}"))
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => break Err(e.to_string()),
                None => break Err("tx subscription dropped".to_string()),
            }
        }
    })
    .await;
    match ack {
        Ok(Ok(())) => Ok(()),
        Ok(Err(msg)) => Err(msg.into()),
        Err(_) => Err(format!(
            "tx ack timed out after {ACK_TIMEOUT:?} (tx not accepted into pool)"
        )
        .into()),
    }
}

/// A single-connection, nonce-serialized submitter used to **pipeline** a
/// provider's lifecycle txs without ever waiting for block inclusion.
///
/// One `OnlineClient` (no per-tx reconnect — unlike `submit_signed_call`, which
/// opens a fresh WS connection every call) plus an in-memory `next_nonce`
/// handed out in submission order. Because txs are immortal and nonce-ordered,
/// the chain dispatches `accept_job(n)` before `start_job(n+1)` even though the
/// caller never waits.
///
/// Ownership assumption: this process is the sole nonce source for the signer
/// account. If anything else signs for the same account, call [`NonceStream::resync`]
/// (or drop/recreate the stream) so the local counter doesn't lag the chain.
pub struct NonceStream {
    client: OnlineClient<GpnConfig>,
    signer: Sr25519Signer,
    next_nonce: u64,
    /// On-chain runtime `spec_version` at the time this stream connected. If the
    /// chain's spec changes (runtime upgrade), the caller re-seeds the stream.
    spec_version: u32,
}

impl NonceStream {
    /// Connect once and seed the nonce counter from the chain's head block.
    pub async fn new(endpoint: &str, signer_uri: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let client = connect(endpoint).await?;
        let signer = Sr25519Signer::from_uri(signer_uri)?;
        let acct = signer.account_id();
        let next_nonce = current_nonce(&client, endpoint, &acct).await;
        let spec_version = runtime_spec_version(endpoint).await.unwrap_or(0);
        Ok(Self {
            client,
            signer,
            next_nonce,
            spec_version,
        })
    }

    /// The runtime `spec_version` this stream connected with.
    pub fn spec_version(&self) -> u32 {
        self.spec_version
    }

    /// Submit `pallet::call(args)` with the next nonce and return as soon as the
    /// pool accepts it. Returns the nonce used (handy for logging/attribution).
    pub async fn submit(
        &mut self,
        pallet: &str,
        call_name: &str,
        args: Vec<Value>,
    ) -> Result<u64, Box<dyn std::error::Error>> {
        let call = subxt::dynamic::tx(pallet, call_name, args);
        // A pool collision here means the node already holds a tx at our next
        // nonce (typically one this process submitted before a restart or before
        // the stream was dropped, while the block that includes it is still
        // importing). Retrying the SAME nonce can never win — the pool rejects it
        // with 1014 "Priority is too low" every time and the caller re-seeds from
        // the head nonce, which is still behind the pool, so the storm repeats.
        // Step the local counter forward instead (same rule as `submit_signed`).
        const MAX_NONCE_RETRIES: u32 = 8;
        let mut last_err: Option<Box<dyn std::error::Error>> = None;
        for attempt in 0..MAX_NONCE_RETRIES {
            let nonce = self.next_nonce;
            match submit_signed_no_wait(&self.client, &call, &self.signer, nonce).await {
                Ok(()) => {
                    self.next_nonce = nonce + 1;
                    return Ok(nonce);
                }
                Err(e) => {
                    let msg = e.to_string();
                    if is_nonce_collision(&msg) && attempt + 1 < MAX_NONCE_RETRIES {
                        log::warn!(
                            "fast submit {}::{} nonce {} collision: {} — retrying at {}",
                            pallet,
                            call_name,
                            nonce,
                            msg,
                            nonce + 1
                        );
                        self.next_nonce = nonce + 1;
                        last_err = Some(e);
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| "nonce collision: exceeded maximum retries".into()))
    }

    /// Re-read the on-chain nonce and pull the local counter forward (never
    /// backward — a pending tx we already submitted must keep its slot).
    pub async fn resync(&mut self, endpoint: &str) -> u64 {
        let acct = self.signer.account_id();
        let on = current_nonce(&self.client, endpoint, &acct).await;
        if on > self.next_nonce {
            self.next_nonce = on;
        }
        self.next_nonce
    }
}

/// Read the `System::Events` SCALE bytes for a block via the **dynamic storage**
/// path (`client.storage().at(hash).fetch`), which is proven to work on the GPN
/// runtime (same as `current_nonce`). Returns an empty vec if the chain is
/// unreachable or storage is missing.
async fn read_events_storage(
    client: &OnlineClient<GpnConfig>,
    block_hash: H256,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let addr = subxt::dynamic::storage("System", "Events", vec![]);
    // Fall back to head if the given hash fails to resolve on a fast-block dev
    // chain (rare; the tx's block should still be queryable).
    let thunk = match client.storage().at(block_hash).fetch(&addr).await {
        Ok(Some(t)) => Some(t),
        _ => None,
    };
    Ok(match thunk {
        Some(t) => t.into_encoded(),
        None => Vec::new(),
    })
}

/// Best-effort decode of a `System::ExtrinsicFailed` event's field bytes into a
/// human-readable dispatch error.
///
/// The first field of `ExtrinsicFailed` is a SCALE-encoded `DispatchError`
/// enum. Variant `3` is `Module`, whose payload is a module error: byte[1] =
/// pallet index, byte[2] = error index (a legacy 2-byte form or the newer
/// 5-byte form — in both cases the pallet/error indices are at those offsets).
/// We resolve the pallet and error names from the runtime metadata. Falls back
/// to the raw variant index + hex bytes if decoding is ambiguous.
fn describe_module_error(client: &OnlineClient<GpnConfig>, field_bytes: &[u8]) -> String {
    // Variant index 3 = `Module` in `sp_runtime::DispatchError`.
    if field_bytes.len() >= 3 && field_bytes[0] == 3 {
        let pallet_idx = field_bytes[1];
        let error_idx = field_bytes[2];
        let meta = client.metadata();
        let name = &meta.pallet_by_index(pallet_idx).and_then(|p| {
            p.error_variant_by_index(error_idx)
                .map(|v| format!("{}::{}", p.name(), v.name))
        });
        match name {
            Some(n) => format!("ModuleError({n}) [pallet={pallet_idx} error={error_idx}]"),
            None => format!("ModuleError(pallet={pallet_idx} error={error_idx})"),
        }
    } else {
        // Non-module dispatch error (BadOrigin=2, Token=7, etc.): show raw bytes.
        let hex_str = field_bytes
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<Vec<_>>()
            .join("");
        format!(
            "DispatchError(variant={} bytes=0x{})",
            field_bytes.first().copied().unwrap_or(0),
            hex_str
        )
    }
}

#[cfg(test)]
mod tests {
    use super::should_heal_and_retry;

    /// Pure helper mirroring `describe_module_error`'s byte parsing, so the
    /// dispatch-error decode logic is unit-testable without a live node.
    fn parse_module_indices(bytes: &[u8]) -> Option<(u8, u8)> {
        // Variant 3 = `Module`; byte[1] = pallet index, byte[2] = error index.
        if bytes.len() >= 3 && bytes[0] == 3 {
            Some((bytes[1], bytes[2]))
        } else {
            None
        }
    }

    #[test]
    fn module_error_bytes_yield_pallet_and_error_indices() {
        // SCALE `DispatchError::Module([pallet=8, error=13, 0,0,0])` (5-byte form).
        let bytes = [3u8, 8, 13, 0, 0, 0];
        assert_eq!(parse_module_indices(&bytes), Some((8, 13)));
    }

    #[test]
    fn legacy_two_byte_module_error_parses() {
        // Legacy 2-byte form: [variant=3, pallet, error] (no trailing filler).
        let bytes = [3u8, 2, 7];
        assert_eq!(parse_module_indices(&bytes), Some((2, 7)));
    }

    #[test]
    fn non_module_dispatch_error_is_not_treated_as_module() {
        // BadOrigin = variant 2 → no module indices.
        assert_eq!(parse_module_indices(&[2u8]), None);
        // Too short (fewer than 3 bytes) → none.
        assert_eq!(parse_module_indices(&[3u8, 5]), None);
        // Empty → none.
        assert_eq!(parse_module_indices(&[]), None);
    }

    #[test]
    fn describe_module_error_resolves_names_via_metadata() {
        // Can't run against a live client here, but verify the byte path our
        // decoder relies on for a real job-not-found-style failure parses the
        // expected (pallet, error) pair. The live integration test
        // (`gpn_verify_dispatch`) exercises the metadata-name resolution.
        let bytes = [3u8, 8, 13, 0, 0, 0]; // Module(pallet=8, error=13)
        assert_eq!(parse_module_indices(&bytes), Some((8, 13)));
    }

    // ── RPC-readiness gate (item 9c) ──────────────────────────────────────

    use super::{parse_readiness, NodeReadiness};
    use serde_json::json;

    fn health(peers: u64, syncing: bool, should: bool) -> serde_json::Value {
        json!({"jsonrpc":"2.0","id":1,"result":{
            "peers": peers, "isSyncing": syncing, "shouldHavePeers": should
        }})
    }

    fn header(number: u64) -> serde_json::Value {
        json!({"jsonrpc":"2.0","id":1,"result":{
            "number": format!("0x{:x}", number)
        }})
    }

    #[test]
    fn readiness_true_when_reachable_and_head_advancing() {
        let r = parse_readiness(true, Some(&health(1, false, true)), Some(&header(93025)));
        assert_eq!(r.head_block, 93025);
        assert!(r.is_ready());
    }

    #[test]
    fn readiness_false_at_genesis() {
        // Reachable but still at genesis (head 0) → not ready.
        let r = parse_readiness(true, Some(&health(0, false, false)), Some(&header(0)));
        assert_eq!(r.head_block, 0);
        assert!(!r.is_ready());
    }

    #[test]
    fn readiness_false_when_unreachable() {
        let r = parse_readiness(false, None, None);
        assert!(!r.is_ready());
    }

    #[test]
    fn lone_authority_with_no_peers_is_ready() {
        // Single-node dev/testnet: shouldHavePeers=false, peers=0 is healthy.
        let r = parse_readiness(true, Some(&health(0, false, false)), Some(&header(7)));
        assert!(r.is_ready());
    }

    #[test]
    fn bootstrapping_node_that_should_have_peers_is_not_ready() {
        let r = parse_readiness(true, Some(&health(0, false, true)), Some(&header(7)));
        assert!(!r.is_ready());
    }

    #[test]
    fn syncing_node_is_not_ready() {
        let r = parse_readiness(true, Some(&health(3, true, true)), Some(&header(7)));
        assert!(!r.is_ready());
    }

    #[test]
    fn malformed_health_defaults_to_not_ready() {
        // Health present but empty result → peers/syncing default false, but a
        // missing head number parses to 0 → not ready.
        let r = parse_readiness(
            true,
            Some(&json!({"result":{}})),
            Some(&json!({"result":{}})),
        );
        assert_eq!(
            r,
            NodeReadiness {
                reachable: true,
                head_block: 0,
                peers: 0,
                is_syncing: false,
                should_have_peers: false,
            }
        );
        assert!(!r.is_ready());
    }

    /// Item #105: the oracle feed loop held one `OnlineClient` for the life of
    /// the process, so the first dropped RPC socket froze the feed forever while
    /// every 30-minute retry printed "will retry" (live: 64 consecutive
    /// failures, feed 3 040 blocks stale). The heal decision must reconnect on a
    /// dead socket exactly once and never on a chain-level answer.
    #[test]
    fn a_dead_socket_is_healed_once_but_chain_answers_are_final() {
        for dead in [
            "Rpc error: RPC error: The background task closed connection closed; restart required",
            "RestartNeeded",
            "connection reset by peer",
        ] {
            assert!(should_heal_and_retry(dead, false), "must heal: {dead}");
            assert!(
                !should_heal_and_retry(dead, true),
                "must not hot-loop the reconnect: {dead}"
            );
        }
        for chain in [
            "ModuleError(ProfitabilityOracle::UpdateTooSoon) [pallet=12 error=3]",
            "ModuleError(ProfitabilityOracle::NotAuthorized)",
            "ModuleError(GPUAttestation::BelowEligibilityFloor)",
            "1010 Transaction is outdated",
            "tx included but FAILED dispatch: ModuleError(ProfitabilityOracle::InvalidPrice)",
        ] {
            assert!(
                !should_heal_and_retry(chain, false),
                "a chain answer is not a dead socket: {chain}"
            );
        }
    }
}

#[cfg(test)]
mod pq_signature_tests {
    use super::*;
    use subxt::ext::codec::Encode as _;

    /// Row 429: an authorised ML-DSA-65 key signs through the standard subxt
    /// signer path, and the encoded signature is byte-identical to the envelope
    /// `pq::ml_dsa_signature_scale` produces — the same bytes accepted on the
    /// spec-56 testnet (block #480997).
    #[test]
    fn a_rekeyed_signer_signs_with_mldsa65_and_matches_the_runtime_encoding() {
        let key = crate::pq::PqKey::from_seed([7u8; 32]).expect("pq key");
        let salt = key.salt;
        let pk = key.pk.clone();
        let signer = Sr25519Signer::from_uri("//Alice")
            .expect("alice")
            .with_pq_key(key);
        let payload = b"gpn row 429 signing payload";
        let sig = signer.sign(payload);
        let GpnSignature::MlDsa65 {
            sch,
            salt: s,
            pk: p,
            sig: sig_bytes,
        } = &sig
        else {
            panic!("a signer with an authorised PQ key must sign ML-DSA-65");
        };
        assert_eq!(*sch, crate::pq::PQ_SCHEME_ML_DSA_65);
        assert_eq!(*s, salt);
        assert_eq!(*p, pk);
        assert!(crate::pq::verify_ml_dsa_65(payload, p, sig_bytes));
        assert!(!crate::pq::verify_ml_dsa_65(b"tampered", p, sig_bytes));

        // Same key, same deterministic signature, same bytes as the proven path.
        let expected = crate::pq::ml_dsa_signature_scale(
            crate::pq::PQ_SCHEME_ML_DSA_65,
            salt,
            &pk,
            &key_again_sign(&signer, payload),
        );
        assert_eq!(sig.encode(), expected);
        assert_eq!(sig.encoded_size(), 3 + 1952 + 3309);
    }

    fn key_again_sign(signer: &Sr25519Signer, payload: &[u8]) -> Vec<u8> {
        match signer.sign(payload) {
            GpnSignature::MlDsa65 { sig, .. } => sig,
            _ => panic!("expected ML-DSA-65"),
        }
    }

    /// Row 429: an off-chain message signature from a rekeyed signer carries
    /// the tagged ML-DSA-65 form and verifies with the on-chain authorised key
    /// (the heartbeat/assign-auth wire format).
    #[test]
    fn a_rekeyed_signers_message_signature_carries_the_mldsa65_tag() {
        let key = crate::pq::PqKey::from_seed([9u8; 32]).unwrap();
        let auth = (crate::pq::PQ_SCHEME_ML_DSA_65, key.salt, key.pk.clone());
        let account = Sr25519Signer::from_uri("//Alice").unwrap().public_key();
        let signer = Sr25519Signer::from_uri("//Alice").unwrap().with_pq_key(key);
        let msg = "gpn heartbeat signed message";
        let tagged = signer.sign_message(msg.as_bytes());
        assert!(tagged.starts_with("mldsa65:"));
        assert!(crate::provider_heartbeat::verify_signature_with_authorised(
            &tagged,
            msg,
            &account,
            Some((auth.0, auth.1, auth.2.as_slice())),
        ));
        // Without the authorised key it is refused, as before.
        assert!(
            !crate::provider_heartbeat::verify_signature_with_authorised(
                &tagged, msg, &account, None,
            )
        );
    }

    /// Row 431: a PQ-native account has no sr25519 pair — its address is the
    /// ML-DSA-65-derived hash, and its signature verifies statelessly against
    /// that address exactly as the runtime's `GpnSignature::verify` does.
    #[test]
    fn a_pq_native_signer_speaks_for_its_derived_account() {
        let key = crate::pq::PqKey::from_seed([11u8; 32]).expect("pq key");
        let account = key.account;
        let salt = key.salt;
        let pk = key.pk.clone();
        let signer = Sr25519Signer::from_pq_key(key);
        assert!(signer.is_pq_native());
        assert!(signer.pair().is_none());
        assert_eq!(signer.public_key(), account);
        assert_eq!(signer.account_id(), AccountId32(account));
        assert_eq!(signer.address(), AccountId32(account));

        let payload = b"gpn row 431 pq-native signing payload";
        let sig = signer.sign(payload);
        let GpnSignature::MlDsa65 {
            sch,
            salt: s,
            pk: p,
            sig: sig_bytes,
        } = &sig
        else {
            panic!("a PQ-native signer must sign ML-DSA-65");
        };
        assert_eq!(*sch, crate::pq::PQ_SCHEME_ML_DSA_65);
        assert_eq!(*s, salt);
        assert_eq!(*p, pk);
        assert!(crate::pq::verify_ml_dsa_65(payload, p, sig_bytes));
        // The runtime's stateless PQ-native branch: the envelope derives the
        // signer's account itself, so no AuthorisedKeys lookup is needed.
        let derived = crate::pq::pq_account_id(*sch, *s, p);
        assert_eq!(derived, account);

        // Off-chain message form carries the tag for a PQ-native signer too.
        let tagged = signer.sign_message(b"hello");
        assert!(tagged.starts_with("mldsa65:"));
        assert!(crate::provider_heartbeat::verify_signature(
            &tagged, "hello", &account
        ));
    }

    /// Row 443: a local PQ key that is NOT the chain's AuthorisedKeys must be
    /// dropped so the signer falls back to the sr25519 overlap — the provider
    /// keeps serving instead of signing with an unauthorised key forever.
    #[test]
    fn a_keystore_key_that_is_not_authorised_falls_back_to_sr25519() {
        let local = crate::pq::PqKey::from_seed([21u8; 32]).expect("local key");
        let chain_key = crate::pq::PqKey::from_seed([22u8; 32]).expect("chain key");
        let mut signer = Sr25519Signer::from_uri("//Alice")
            .expect("alice")
            .with_pq_key(local);
        assert!(signer.has_pq_key());

        // The chain names a DIFFERENT key: the local one is unauthorised.
        let authorised = Some((
            crate::pq::PQ_SCHEME_ML_DSA_65,
            chain_key.salt,
            chain_key.pk.as_slice(),
        ));
        assert!(signer.drop_unauthorised_pq_key(authorised));
        assert!(!signer.has_pq_key());

        // Still serves: the heartbeat now verifies as sr25519 against the account.
        let msg = "gpn-hb-v1|row-443|mismatch";
        let sig = signer.sign_message(msg.as_bytes());
        assert!(!sig.starts_with("mldsa65:"));
        assert!(crate::provider_heartbeat::verify_signature(
            &sig,
            msg,
            &signer.public_key()
        ));

        // A key that IS the authorised one is kept and still signs ML-DSA-65.
        let mut good = Sr25519Signer::from_uri("//Alice")
            .expect("alice")
            .with_pq_key(crate::pq::PqKey::from_seed([23u8; 32]).expect("good key"));
        let match_key = crate::pq::PqKey::from_seed([23u8; 32]).expect("good key");
        let auth = Some((
            crate::pq::PQ_SCHEME_ML_DSA_65,
            match_key.salt,
            match_key.pk.as_slice(),
        ));
        assert!(!good.drop_unauthorised_pq_key(auth));
        assert!(good.sign_message(b"m").starts_with("mldsa65:"));

        // A PQ-native signer has no sr25519 pair to fall back to: never stripped.
        let mut native = Sr25519Signer::from_pq_key(
            crate::pq::PqKey::from_seed([24u8; 32]).expect("native key"),
        );
        assert!(!native.drop_unauthorised_pq_key(None));
        assert!(native.has_pq_key());
    }

    /// The classical variants keep the exact `sp_runtime::MultiSignature`
    /// encoding the runtime had before spec 56 (variant byte + fixed array),
    /// so an un-rekeyed signer is unchanged on the wire.
    #[test]
    fn sr25519_signing_encodes_as_variant_one() {
        let signer = Sr25519Signer::from_uri("//Alice").expect("alice");
        match signer.sign(b"msg") {
            GpnSignature::Sr25519(s) => {
                assert_eq!(s.len(), 64);
                let enc = GpnSignature::Sr25519(s).encode();
                assert_eq!(enc.len(), 65);
                assert_eq!(enc[0], 1);
            }
            _ => panic!("no PQ key attached: a dev URI must sign sr25519"),
        }
    }
}
