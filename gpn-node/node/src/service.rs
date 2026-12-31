//! Service and ServiceFactory implementation for the GPN PoW node.

use codec::Decode;
use futures::FutureExt;
use gpn_runtime::{self, Block, RuntimeApi};
use sc_basic_authorship::ProposerFactory;
use sc_client_api::Backend;
use sc_client_api::BlockBackend;
use sc_client_api::StorageProvider;
use sc_consensus::{BlockImport, ImportQueue, LongestChain};
use sc_consensus_pow::{start_mining_worker, PowAlgorithm, PowBlockImport, PowImportQueue};
use sc_network::config::MultiaddrWithPeerId;
use sc_network::service::traits::{NotificationEvent, ValidationResult};
use sc_network::{
    NetworkPeers, NetworkStateInfo, NetworkStatusProvider, NetworkSyncForkRequest, ReputationChange,
};
use sc_network_sync::SyncingService;
use sc_service::{error::Error as ServiceError, Configuration, TaskManager};
use sc_telemetry::{Telemetry, TelemetryWorker};
use sc_transaction_pool_api::OffchainTransactionPoolFactory;
use sp_blockchain::HeaderBackend;
use sp_consensus_pow::Seal;
use sp_core::storage::StorageKey;
use sp_core::U256;
use sp_io::hashing::twox_128;
use sp_runtime::generic::BlockId;
use sp_runtime::traits::Block as BlockT;
use sp_runtime::traits::Header as HeaderT;
use std::{sync::Arc, sync::Mutex, sync::OnceLock, time::Duration};

use crate::gpu_miner::EthashGpuMiner;

/// Where the *verified* signed checkpoints live, relative to the node base path.
///
/// Written by `gpn_fleet`'s self-heal after it verifies `snapshot.json` with the
/// compiled-in release key (see `gpn_agent::selfheal`), so the node reads a file
/// whose contents were checked by a process that has the key — the node itself
/// does not carry the signer. An absent or unreadable file yields no anchors,
/// which means every peer is `Unknown`: nothing is rejected on a guess.
pub const ANCHORS_FILE: &str = "verified-anchors.json";

pub(crate) type FullClient = sc_service::TFullClient<
    Block,
    RuntimeApi,
    sc_executor::WasmExecutor<sp_io::SubstrateHostFunctions>,
>;

/// First four bytes of a hash, for a log line (`0x1234abcd`).
fn short_hash<H: std::fmt::Debug>(h: &H) -> String {
    let s = format!("{:?}", h);
    let s = s.trim_start_matches("0x");
    format!("0x{}", s.chars().take(8).collect::<String>())
}

/// Read our own chain state for the `gpn/chain/1` announcement (GPN #159).
///
/// `None` means the tip could not be read as a real 32-byte hash, in which case
/// the caller announces **nothing** — an unreadable tip must never be published
/// as a fact, and a stale height would be worse than silence (#141/#144 rule).
fn local_chain_state(client: &FullClient) -> Option<crate::chain_state::ChainState> {
    let info = client.chain_info();
    crate::chain_state::ChainState::new(
        &format!("{:?}", info.genesis_hash),
        &format!("{:?}", info.best_hash),
        u64::from(info.best_number),
    )
}

// ── Heaviest-chain fork choice (owner decision 2026-11-16) ──────────────────
//
// Pure policy lives in [`crate::fork_choice`]. This section is the wiring: the
// cumulative-work index over our own chain, the shared "we are forked" state
// that pauses sealing, and the `gpn-forked` marker the miner loops read (the
// same mechanism as the existing `gpn-isolated` guard).

/// The file the miner checks before submitting a seal while a heavier chain is
/// known but not applied. Same shape and intent as `gpn-isolated`.
pub const FORKED_MARKER: &str = "gpn-forked";
/// The file the cumulative-work index is cached in (restart cost is otherwise a
/// full header walk; the cache is validated against the canonical chain first).
pub const WORK_CACHE_FILE: &str = "chain-work.json";

/// State shared by the work tracker, the chain-state task and the miner loops.
#[derive(Default)]
struct ForkShared {
    /// The tip our cumulative work was measured on: `(height, best hash, work)`.
    /// The number may only be announced or compared while the tip still matches
    /// (see `fork_choice::work_for_tip`): the index is rebuilt every 30 s while a
    /// syncing node's best block moves several times a second, and attaching an
    /// old measurement to a new tip states more work than the chain carries.
    our_work_measured: Option<(u64, String, u128)>,
    /// Peer -> reason, for every announced heavier chain we have not applied
    /// (pending reorg, or refused as deeper than the bound). Non-empty means
    /// sealing is paused.
    pending: std::collections::HashMap<String, &'static str>,
    /// Peer -> `(requested tip hash, requested height, requested at)` for every
    /// fork download this node has asked the sync engine for and not yet seen
    /// arrive. Row 403's 2026-12-10 wedge (box 1) logged `requesting heavier
    /// branch` 18 times in ten minutes with **zero** `import: fork block` lines:
    /// the import side speaks per block, the request side had no expectation
    /// attached, so a download that never delivered was silent.
    fork_downloads: std::collections::HashMap<String, ForkDownload>,
}

/// A requested-but-not-yet-delivered fork download.
type ForkDownload = (String, u64, std::time::Instant);

/// How long a requested fork download may deliver nothing before it is named
/// in the log. The measured anchor cadence is one claim every 10 s, so two
/// minutes is twelve missed claims — long enough not to fire on a slow peer,
/// short enough that the next wedge is attributable from the log alone.
const FORK_DOWNLOAD_SILENCE_SECS: u64 = 120;

/// Drop downloads whose branch has arrived (our tip reached the requested
/// height) and name — once each — the ones silent past
/// [`FORK_DOWNLOAD_SILENCE_SECS`], so "the download stopped" is a log line and
/// not an inference from a missing one (row 403).
fn expire_fork_downloads(
    downloads: &mut std::collections::HashMap<String, ForkDownload>,
    local_height: u64,
    now: std::time::Instant,
) -> Vec<String> {
    let mut silent = Vec::new();
    downloads.retain(|who, (hash, number, at)| {
        if local_height >= *number {
            return false;
        }
        let waited = now.saturating_duration_since(*at).as_secs();
        if waited >= FORK_DOWNLOAD_SILENCE_SECS {
            silent.push(format!(
                "fork-choice: no block arrived for the branch at #{number} requested from {who} \
                 {waited}s ago (tip {hash}) — the download, not the import, is where it stopped (row 403)"
            ));
            return false;
        }
        true
    });
    silent
}

/// Persisted cumulative-work checkpoint.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct WorkCache {
    genesis: String,
    height: u64,
    hash: String,
    work: u128,
}

/// Parse a `0x…` block hash, as printed by `Debug`.
fn parse_block_hash(s: &str) -> Option<<Block as BlockT>::Hash> {
    let hex = s.trim_start_matches("0x");
    hex::decode(hex)
        .ok()
        .and_then(|b| <Block as BlockT>::Hash::decode(&mut &b[..]).ok())
}

/// The stored difficulty **target** at one block (None if unreadable).
fn difficulty_target_at(client: &FullClient, hash: <Block as BlockT>::Hash) -> Option<U256> {
    let data = client
        .storage(hash, &difficulty_storage_key())
        .ok()
        .flatten()?;
    let limbs = <[u64; 4]>::decode(&mut &data.0[..]).ok()?;
    Some(limbs_to_u256(limbs))
}

/// `LastAdjustmentBlock` at one block: the most recent difficulty-retarget
/// boundary at or below it. `None` if unreadable.
fn last_adjustment_at(client: &FullClient, hash: <Block as BlockT>::Hash) -> Option<u64> {
    let mut key = Vec::with_capacity(32);
    key.extend_from_slice(&twox_128(GPU_POW_PREFIX));
    key.extend_from_slice(&twox_128(b"LastAdjustmentBlock"));
    let data = client.storage(hash, &StorageKey(key)).ok().flatten()?;
    let limb = u32::decode(&mut &data.0[..]).ok()?;
    Some(u64::from(limb))
}

/// How many recent blocks the announced cumulative work covers.
///
/// The ideal metric is work from genesis, but `--state-pruning` discards old
/// state (the `Difficulty` value lives in state, not in the header), so only the
/// most recent blocks are readable. This window is **512** blocks: larger than
/// [`crate::fork_choice::MAX_REORG_DEPTH`] (288), so the entire divergent region
/// of any reorg this rule is allowed to apply is inside the window and the
/// comparison is exact on the part that decides. It is real per-block
/// difficulty accounting (never height), and every upgraded node computes it the
/// same way, so the figures are comparable.
pub const WORK_WINDOW: u64 = 512;

/// The lowest height both branches must be measured from.
///
/// Row 333 (measured 2026-12-02): a *per-tip* window is not comparable between
/// two branches. With a sliding window of a fixed block COUNT ending at each
/// tip, a branch that is 5 blocks ahead has dropped 5 expensive (harder) blocks
/// out of its window and added 5 cheap (easier) ones — so the LONGER branch
/// sums to LESS work and loses the comparison. That is not hypothetical: at
/// 11:27:04 PT on 2026-12-01 this node reorged 5 blocks BACKWARDS onto a branch
/// that had been stuck for 405 s (`import: the branch at #397033 … carries work
/// 268581666240 vs our best #397038 267825589790` → `Reorg on #397038 … to
/// #397033`), which is exactly the 405.8 s cadence gap row 333 is chasing.
///
/// The fix is to measure both branches from the same low height: `base` is
/// derived from the SHORTER of the two tips, so the longer branch always
/// contains everything the shorter one does plus its extra blocks.
pub(crate) fn common_work_base(our_tip: u64, their_tip: u64) -> u64 {
    our_tip.min(their_tip).saturating_sub(WORK_WINDOW)
}

/// Work credited to one constant-target span `[lo, p]`.
fn span_work(target: U256, p: u64, lo: u64) -> u128 {
    if lo > p {
        return 0;
    }
    crate::fork_choice::block_work(target).saturating_mul((p - lo + 1) as u128)
}

/// Exact cumulative work of the last [`WORK_WINDOW`] blocks ending at
/// `best_height` (a per-tip window, used for the observability cache only —
/// comparisons must use [`chain_work_from`] with a [`common_work_base`]).
fn chain_work(client: &FullClient, best_height: u64) -> Option<u128> {
    chain_work_from(client, best_height, best_height.saturating_sub(WORK_WINDOW))
}

/// Exact cumulative work of the blocks in `[base, best_height)` on our chain.
///
/// `pallet-gpu-pow` stores a **target** and only rewrites it on a retarget
/// boundary (`LastAdjustmentBlock`), so work is constant between boundaries.
/// We walk boundaries backwards and multiply each constant-target span by its
/// length. A block's PoW is sealed against the target stored at its PARENT, so
/// the sum is over parent heights.
fn chain_work_from(client: &FullClient, best_height: u64, base: u64) -> Option<u128> {
    let mut work = 0u128;
    let Some(mut p) = best_height.checked_sub(1) else {
        return Some(0);
    };
    loop {
        if p < base {
            break;
        }
        let hash_p = client.hash(u32::try_from(p).ok()?).ok().flatten()?;
        let target_p = difficulty_target_at(client, hash_p)?;
        let boundary = last_adjustment_at(client, hash_p).unwrap_or(0);
        let lo = boundary.max(base);
        work = work.saturating_add(span_work(target_p, p, lo));
        if boundary <= base || boundary == 0 {
            break;
        }
        p = boundary - 1;
    }
    Some(work)
}

/// Cumulative work over the last [`WORK_WINDOW`] blocks of an **arbitrary**
/// branch, ending at `tip` (#228, second half).
///
/// Identical accounting to [`chain_work`] — the same spans, the same
/// [`crate::fork_choice::block_work`] per target — but a side branch has no
/// canonical numbers to look up with `client.hash`, so the walk goes by parent
/// hash from the tip. A fork deeper than [`WORK_WINDOW`] is compared on its own
/// last-WORK_WINDOW work against ours, which is exact on the region that
/// decides for every depth this node will ever accept
/// ([`crate::fork_choice::MAX_REORG_DEPTH`] is 288).
fn branch_work(client: &FullClient, tip: <Block as BlockT>::Hash) -> Option<u128> {
    let tip_header = client.header(tip).ok().flatten()?;
    let tip_number = u64::from(*tip_header.number());
    branch_work_from_parent(
        client,
        tip_number,
        *tip_header.parent_hash(),
        tip_number.saturating_sub(WORK_WINDOW),
    )
}

/// The same walk with the tip supplied from the caller (run 9, 05:36:42: inside
/// `WorkFirstImport::import_block` the block being imported is **not in the
/// database yet**, so `client.header(hash)` returned `None` for every block and
/// `branch_work` was `None` on all 23 fork imports the wrapper saw — the
/// decision could never be made). `tip_number` is the tip's height and
/// `tip_parent` its parent hash, exactly the pair the walk needs.
fn branch_work_from_parent(
    client: &FullClient,
    tip_number: u64,
    tip_parent: <Block as BlockT>::Hash,
    base: u64,
) -> Option<u128> {
    let mut p = tip_number.checked_sub(1)?;
    let mut hash_p = tip_parent;
    let mut work = 0u128;
    loop {
        if p < base {
            break;
        }
        let target_p = difficulty_target_at(client, hash_p)?;
        let boundary = last_adjustment_at(client, hash_p).unwrap_or(0);
        let lo = boundary.max(base);
        work = work.saturating_add(span_work(target_p, p, lo));
        if boundary <= base || boundary == 0 {
            break;
        }
        // Step back along THIS branch to the block just above the earlier
        // retarget boundary (a side branch has no canonical #N to ask for).
        let mut h = hash_p;
        let mut n = p;
        while n > boundary - 1 {
            h = *client.header(h).ok().flatten()?.parent_hash();
            n -= 1;
        }
        hash_p = h;
        p = boundary - 1;
    }
    Some(work)
}

/// Row 228: is this import the point where a heavier fork becomes our best?
///
/// Only a *true fork* (`is_fork == true`, i.e. the parent is not our best) is a candidate — a normal
/// extension is left to the SDK, and a branch whose own work is not greater is
/// left as a side block. This is the decision the SDK cannot make: it compares
/// the sum of `PowAlgorithm::Difficulty`, and our difficulty is a target.
fn force_branch_best(is_fork: bool, theirs: u128, ours: u128) -> bool {
    is_fork && theirs > ours
}

/// Row 228, gate lifetime: when does an accepted-fork verdict stop applying?
///
/// `reorg` is *this* claim's verdict; `peer_tip_held` says the peer's announced
/// best is a block we already hold, i.e. its branch has been imported and the
/// download is done. Between those two events the peer keeps announcing and
/// every claim evaluates to `Keep` (its tip is still not ours), so clearing on
/// a non-Reorg verdict would end the accept before the sync engine's next
/// request. Run 6 (04:28:57) measured exactly that: accept at `.791`, cleared by
/// the peer's next claim, download never sent. Only "the branch is now ours" or
/// a link close (cleared at the call site) may end it.
fn next_accepted_fork(current: bool, reorg: bool, peer_tip_held: bool) -> bool {
    if reorg {
        true
    } else if peer_tip_held {
        false
    } else {
        current
    }
}

/// Row 228, second half: **the SDK's PoW fork choice sums raw targets**.
///
/// `PowBlockImport` decides "is this block better?" by comparing
/// `PowAux::total_difficulty`, which is the sum of whatever
/// `PowAlgorithm::Difficulty` returns. Ours returns the pallet's *target*, and a
/// target is an **inverse** difficulty: a harder block stores a smaller number.
/// So a heavier branch sums *lower* and every fork import is classified
/// non-best — exactly what the 2026-11-21 04:01 rig observed: fork choice
/// accepted depth 55, the branch was downloaded whole (the first half of this
/// fix), imported as `🆕` and our own lighter chain stayed best.
///
/// This wrapper repairs that single decision and nothing else. It acts only
/// when the SDK would decide one — `fork_choice.is_none()` — and only for a
/// block whose parent is **not** our best (i.e. a true fork; a plain extension
/// is always best and is left to the SDK). When our own work accounting says
/// the incoming branch is heavier, it sets the verdict explicitly; otherwise it
/// leaves the SDK's answer alone.
pub struct WorkFirstImport {
    inner: sc_consensus::BoxBlockImport<Block>,
    client: Arc<FullClient>,
}

impl WorkFirstImport {
    pub fn new(inner: sc_consensus::BoxBlockImport<Block>, client: Arc<FullClient>) -> Self {
        Self { inner, client }
    }
}

#[async_trait::async_trait]
impl BlockImport<Block> for WorkFirstImport {
    type Error = sp_consensus::Error;

    async fn check_block(
        &self,
        block: sc_consensus::BlockCheckParams<Block>,
    ) -> Result<sc_consensus::ImportResult, Self::Error> {
        self.inner.check_block(block).await
    }

    async fn import_block(
        &self,
        mut block: sc_consensus::BlockImportParams<Block>,
    ) -> Result<sc_consensus::ImportResult, Self::Error> {
        // Run 7 (04:54:50) → run 9 (05:36:42) settled the mechanism with lines
        // from the nodes, not from reading: this wrapper is **outside**
        // `PowBlockImport` (the queue calls us first), so `fork_choice` is
        // `None` here — the earlier claim that the SDK had already set it was
        // wrong. What actually stopped the decision was `branch_work`: the
        // block being imported is not yet in the database, so looking its
        // header up returned `None` (B.log, run 9: 23 × `branch_work=None`,
        // `chain_work=Some(7774021)`). Measure from the header in hand.
        {
            let info = self.client.info();
            let parent = *block.header.parent_hash();
            if parent != info.best_hash {
                let hash = block.post_hash.unwrap_or_else(|| block.header.hash());
                let number = u64::from(*block.header.number());
                // Row 333: both branches are measured from ONE low height, the
                // shorter tip's window. Per-tip windows are not comparable when
                // difficulty moves — the longer branch drops expensive blocks
                // out of its window and sums LOWER, which is how a branch that
                // was stuck for 405 s beat a 5-block-longer chain at 11:27:04.
                let base = common_work_base(u64::from(info.best_number), number);
                let ours = chain_work_from(&self.client, u64::from(info.best_number), base);
                let theirs = branch_work_from_parent(&self.client, number, parent, base);
                // Run 8 (05:17:15) again produced no decision line. Whether that
                // is a wrapper that is never called or a measurement that
                // returns `None` cannot be told from a silent guard, so say
                // which, per block. Cheap, and it is the experiment.
                log::info!(
                    "import: fork block #{number} (parent {parent:?}, best #{best}, work base #{base}) — \
                     branch_work={theirs:?} chain_work={ours:?} (#228)",
                    best = info.best_number
                );
                if let (Some(theirs), Some(ours)) = (theirs, ours) {
                    if force_branch_best(parent != info.best_hash, theirs, ours) {
                        log::info!(
                            "import: the branch at #{number} ({hash:?}) carries work {theirs} vs \
                             our best #{best} {ours} — importing it as best, not as a side block \
                             (the SDK sums raw targets, which inverts for a harder chain) (#228)",
                            best = info.best_number
                        );
                        block.fork_choice = Some(sc_consensus::ForkChoiceStrategy::Custom(true));
                    }
                }
            }
        }
        self.inner.import_block(block).await
    }
}

/// Write (or clear) `<base-path>/gpn-forked` from the shared pending map. The
/// content names the peer and reason, so an operator reading the file learns
/// *why* sealing stopped without grepping the journal.
fn refresh_forked_marker(base_path: &std::path::Path, shared: &ForkShared) {
    let path = base_path.join(FORKED_MARKER);
    if shared.pending.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let mut text = String::from("block sealing paused: a heavier canonical chain is known\n");
    for (peer, reason) in &shared.pending {
        text.push_str(&format!("  peer={peer} reason={reason}\n"));
    }
    let _ = std::fs::write(path, text);
}

/// Compute the cumulative work of our canonical chain and persist the last
/// figure to `<base>/chain-work.json` (observability only; the value is cheap
/// enough to recompute every tick from the retarget boundaries).
fn compute_chain_work(client: &FullClient, base: &std::path::Path) -> Option<(u128, WorkCache)> {
    let info = client.chain_info();
    let genesis = format!("{:?}", info.genesis_hash);
    let best_height = u64::from(info.best_number);
    let best_hash = format!("{:?}", info.best_hash);
    let started = std::time::Instant::now();
    let work = chain_work(client, best_height)?;
    let cache = WorkCache {
        genesis,
        height: best_height,
        hash: best_hash,
        work,
    };
    if let Ok(text) = serde_json::to_string(&cache) {
        let _ = std::fs::write(base.join(WORK_CACHE_FILE), text);
    }
    log::info!(
        "chain-work: cumulative work {work} at #{best_height} (retarget-boundary scan, {} ms)",
        started.elapsed().as_millis()
    );
    Some((work, cache))
}

// ── Dialability state publication ────────────────────────────────────────
//
// The provider heartbeat (`gpn_provider_status`) publishes `multiaddrs` to the
// access point, but it is a SEPARATE process: it cannot see this node's
// dialability verdict (an inbound peer observed, a UPnP-IGD/NAT-PMP mapping the
// router confirmed, a STUN mapping). The gate therefore writes its conclusion
// to the state file the heartbeat reads (see
// [`crate::dialability::write_state_file`]). It carries the reachability tier
// too, so the AP can count backbone vs leaf and a leaf never republishes a
// dialable address.
type FullBackend = sc_service::TFullBackend<Block>;
type FullSelectChain = LongestChain<FullBackend, Block>;

/// Dev/testnet PoW *target* (hash < target = valid, so HIGHER = EASIER).
///
/// This is the convention `sc_consensus_pow` uses and the one `pallet-gpu-pow`
/// follows internally. NOTE: it is the inverse of Ethereum's "difficulty"
/// (where higher = harder). Here 2^240 gives P ~ 1.5e-5 per hash — a CPU
/// miner using the light cache finds a block in tens of seconds on the dev
/// chain.
///
/// This is now a **fallback only**: the live difficulty is read from
/// `pallet-gpu-pow`'s stored `Difficulty` target (genesis = 2^244), which the
/// chain self-tunes every block. `initial_target()` is used only if that
/// storage read fails.
fn initial_target() -> U256 {
    // 2^244: byte[1] = 0x10, rest 0. Slightly easier than 2^240 so the
    // light-cache CPU miner produces blocks at a reasonable dev cadence.
    let mut buf = [0u8; 32];
    buf[1] = 0x10;
    U256::from_big_endian(&buf)
}

/// Storage prefix for `pallet-gpu-pow` as named in `construct_runtime!`
/// (`GPUPoW: pallet_gpu_pow` in the runtime).
const GPU_POW_PREFIX: &[u8] = b"GPUPoW";
/// Storage item name of the pallet's difficulty target.
const DIFFICULTY_ITEM: &[u8] = b"Difficulty";

/// Convert the pallet's `[u64; 4]` little-endian-limbed target into a
/// `sp_core::U256` (same numeric value).
fn limbs_to_u256(limbs: [u64; 4]) -> U256 {
    let mut bytes = [0u8; 32];
    for (i, limb) in limbs.iter().enumerate() {
        bytes[i * 8..i * 8 + 8].copy_from_slice(&limb.to_le_bytes());
    }
    U256::from_little_endian(&bytes)
}

/// The twox128-prefixed storage key for `pallet-gpu-pow::Difficulty`.
fn difficulty_storage_key() -> StorageKey {
    let mut key = Vec::with_capacity(32);
    key.extend_from_slice(&twox_128(GPU_POW_PREFIX));
    key.extend_from_slice(&twox_128(DIFFICULTY_ITEM));
    StorageKey(key)
}

/// Dev chain uses Ethash epoch 0 (smallest cache, 16 MB) so light-cache CPU
/// mining is feasible without loading the full ~1 GB dataset.
const DEV_EPOCH: usize = 0;

/// The Ethash seal layout: 8-byte little-endian nonce ++ 32-byte mix hash.
const SEAL_NONCE_LEN: usize = 8;
const SEAL_MIX_LEN: usize = 32;
/// The miner's AccountId (32 bytes) appended so the runtime can pay the block
/// PRODUCER (Bitcoin-style coinbase). Legacy/external seals without it still
/// verify (author then unknown → beneficiary fallback).
const SEAL_AUTHOR_LEN: usize = 32;
/// Legacy seal (nonce + mix) — the minimum `verify_seal` accepts.
const SEAL_MIN_LEN: usize = SEAL_NONCE_LEN + SEAL_MIX_LEN;
const SEAL_LEN: usize = SEAL_NONCE_LEN + SEAL_MIX_LEN + SEAL_AUTHOR_LEN;

/// Lazily-built Ethash light cache for the dev epoch. Verification on every
/// block import and mining both share this cache.
pub(crate) fn ethash_cache() -> &'static [u8] {
    static CACHE: OnceLock<Vec<u8>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let seed = ethash::get_seedhash(DEV_EPOCH);
        let cache_size = ethash::get_cache_size(DEV_EPOCH);
        let mut cache = vec![0u8; cache_size];
        ethash::make_cache(&mut cache, seed);
        cache
    })
}

/// Full dataset size for the dev epoch (used only to size hashimoto lookups;
/// light mode computes dataset items from the cache on the fly).
pub(crate) fn ethash_full_size() -> usize {
    ethash::get_full_size(DEV_EPOCH)
}

/// A real Ethash PoW algorithm for GPN.
///
/// Blocks are sealed with a genuine Ethash solution (nonce + mix_hash) and
/// verified via the standard `hashimoto_light`. The same algorithm a GPU
/// miner targets with the full dataset — GPU-compatible by construction.
///
/// Difficulty is **self-tuning**: `difficulty()` reads the `Difficulty`
/// target stored by `pallet-gpu-pow` at the parent block (which the pallet
/// adjusts every block toward the target block time), instead of returning a
/// fixed placeholder.
#[derive(Clone)]
pub struct GPNPowAlgorithm {
    client: Arc<FullClient>,
}

/// Verify a seal: parse nonce + mix_hash, recompute Ethash over the block
/// pre-hash, and require the computed mix hash to match AND the final hash to
/// be below the target.
fn verify_seal(pre_hash: &<Block as BlockT>::Hash, seal: &Seal, target: U256) -> bool {
    // Accept a legacy seal (nonce+mix = 40 bytes) or one that also carries the
    // miner's account (72 bytes). Reject anything else.
    if seal.len() != SEAL_MIN_LEN && seal.len() != SEAL_LEN {
        return false;
    }
    let nonce = u64::from_le_bytes(seal[..SEAL_NONCE_LEN].try_into().unwrap());
    let mut mix = [0u8; SEAL_MIX_LEN];
    mix.copy_from_slice(&seal[SEAL_NONCE_LEN..SEAL_MIN_LEN]);

    let header_hash = ethereum_types::H256::from_slice(pre_hash.as_ref());
    let (computed_mix, result) = ethash::hashimoto_light(
        header_hash,
        ethereum_types::H64::from_low_u64_be(nonce),
        ethash_full_size(),
        ethash_cache(),
    );

    if computed_mix.as_bytes() != mix {
        return false;
    }
    U256::from_little_endian(result.as_bytes()) < target
}

impl PowAlgorithm<Block> for GPNPowAlgorithm {
    type Difficulty = U256;

    fn difficulty(
        &self,
        parent: <Block as BlockT>::Hash,
    ) -> Result<Self::Difficulty, sc_consensus_pow::Error<Block>> {
        // Read the pallet's stored difficulty target at the parent block. The
        // pallet self-tunes it each block toward the target block time.
        let data = self
            .client
            .storage(parent, &difficulty_storage_key())
            .ok()
            .flatten();
        if let Some(data) = data {
            if let Ok(limbs) = <[u64; 4]>::decode(&mut &data.0[..]) {
                return Ok(limbs_to_u256(limbs));
            }
        }
        // Fallback (shouldn't happen post-genesis): a dev-friendly target.
        Ok(initial_target())
    }

    fn verify(
        &self,
        _parent: &BlockId<Block>,
        pre_hash: &<Block as BlockT>::Hash,
        _pre_digest: Option<&[u8]>,
        seal: &Seal,
        difficulty: Self::Difficulty,
    ) -> Result<bool, sc_consensus_pow::Error<Block>> {
        Ok(verify_seal(pre_hash, seal, difficulty))
    }
}

/// Is a solved seal still worth submitting?
///
/// `sc-consensus-pow`'s `MiningHandle::submit` verifies the seal against the
/// **current** build's `pre_hash`, not the one it was solved for. On a chain
/// with more than one authority two miners routinely prepare a block at the
/// same height; the loser's solution then reaches `submit()` after the winner's
/// block has already been imported, so it fails verification and is logged as
/// `Unable to import mined block: seal is invalid` — which reads like a broken
/// sealer and has been mistaken for the cause of slow blocks. Such a seal can
/// never be useful: its parent is no longer the head, so the header (and hence
/// the hash the seal commits to) is dead. Drop it and re-read the template.
fn seal_still_wanted(
    solved_for: &<Block as BlockT>::Hash,
    live_template: Option<&<Block as BlockT>::Hash>,
) -> bool {
    live_template == Some(solved_for)
}

/// The inherent data providers for this chain: timestamp only.
///
/// Returns a closure (rather than a named fn) so the future's error type is
/// inferred from the caller's `CreateInherentDataProviders` bound.
fn create_inherent_data_providers() -> impl Fn(
    <Block as BlockT>::Hash,
    (),
) -> futures::future::BoxFuture<
    'static,
    Result<sp_timestamp::InherentDataProvider, Box<dyn std::error::Error + Send + Sync>>,
> {
    move |_parent: <Block as BlockT>::Hash, _data: ()| {
        Box::pin(async move { Ok(sp_timestamp::InherentDataProvider::from_system_time()) })
    }
}

pub type Service = sc_service::PartialComponents<
    FullClient,
    FullBackend,
    FullSelectChain,
    PowImportQueue<Block>,
    sc_transaction_pool::TransactionPoolHandle<Block, FullClient>,
    (
        GPNPowAlgorithm,
        Option<Telemetry>,
        // Shared slot the external-miner RPC reads the worker from. Populated
        // in `new_full` once the authority mining worker starts.
        Arc<Mutex<Option<MiningWorker>>>,
    ),
>;

pub fn new_partial(config: &Configuration) -> Result<Service, ServiceError> {
    let telemetry = config
        .telemetry_endpoints
        .clone()
        .filter(|x| !x.is_empty())
        .map(|endpoints| -> Result<_, sc_telemetry::Error> {
            let worker = TelemetryWorker::new(16)?;
            let telemetry = worker.handle().new_telemetry(endpoints);
            Ok((worker, telemetry))
        })
        .transpose()?;

    let executor = sc_service::new_wasm_executor::<sp_io::SubstrateHostFunctions>(&config.executor);

    let (client, backend, keystore_container, task_manager) =
        sc_service::new_full_parts::<Block, RuntimeApi, _>(
            config,
            telemetry.as_ref().map(|(_, telemetry)| telemetry.handle()),
            executor,
            Vec::new(),
        )?;
    let client = Arc::new(client);

    let telemetry = telemetry.map(|(worker, telemetry)| {
        task_manager
            .spawn_handle()
            .spawn("telemetry", None, worker.run());
        telemetry
    });

    let select_chain = LongestChain::new(backend.clone());

    let transaction_pool = Arc::from(
        sc_transaction_pool::Builder::new(
            task_manager.spawn_essential_handle(),
            client.clone(),
            config.role.is_authority().into(),
        )
        .with_options(config.transaction_pool.clone())
        .with_prometheus(config.prometheus_registry())
        .build(),
    );

    let algorithm = GPNPowAlgorithm {
        client: client.clone(),
    };

    // Shared slot that the authority mining worker is parked into later, so
    // the external-miner RPC can reach it lazily at call time.
    let miner_worker_slot: Arc<Mutex<Option<MiningWorker>>> = Arc::new(Mutex::new(None));

    let block_import = PowBlockImport::new(
        client.clone(),
        client.clone(),
        algorithm.clone(),
        0u32.into(),
        select_chain.clone(),
        create_inherent_data_providers(),
    );

    // Row 228: wrap the PoW importer so a branch our own work accounting calls
    // heavier is imported as best (the SDK's target-sum comparison inverts it).
    let block_import = WorkFirstImport::new(Box::new(block_import), client.clone());

    let import_queue = sc_consensus_pow::import_queue(
        Box::new(block_import),
        None,
        algorithm.clone(),
        &task_manager.spawn_essential_handle(),
        config.prometheus_registry(),
    )?;

    Ok(sc_service::PartialComponents {
        client,
        backend,
        task_manager,
        import_queue,
        keystore_container,
        select_chain,
        transaction_pool,
        other: (algorithm, telemetry, miner_worker_slot),
    })
}

/// Merge every peer-discovery source into `config.network.boot_nodes` before the
/// network is built. Sources, in priority order:
/// 1. the already-configured static bootnodes (`--bootnodes` / chain-spec /
///    compiled-in registry) — kept as the hard fallback;
/// 2. the persisted peer store (`<base-path>/gpn-peers.json`) — Bitcoin-style
///    addrman, so known-good peers are re-dialed on restart;
/// 3. `--bootnodes-dns` DNS seeds;
/// 4. `--bootnodes-url` published seed lists.
///
/// Every extra source is best-effort: failures are logged and ignored, so a
/// dead DNS seed or unreachable seed URL can never abort startup.
pub async fn prepare_network_config(
    mut config: Configuration,
    sources: &crate::discovery::SeedSources,
) -> Configuration {
    let base = config.base_path.path().to_path_buf();

    // Existing bootnodes + the compiled-in registry fallback. The registry
    // carries both the legacy `bootnodes[]` list and "Source A" — the
    // hardcoded ≤5 `bootstrap_seeds[]`, which are a *floor*: they must work
    // with no DNS, no HTTP and no chain (see design §3.0/§3.1).
    let registry = crate::network_registry::load_registry();
    let mut existing: Vec<String> = config
        .network
        .boot_nodes
        .iter()
        .map(|b| b.to_string())
        .collect();
    existing.extend(registry.bootnodes);
    existing.extend(crate::discovery::bootstrap_seed_addrs(
        &registry.bootstrap_seeds,
    ));

    // The refresh task reuses exactly these sources, so record them once.
    crate::discovery::set_active_sources(sources);

    // Resolve each extra source independently (each returns Result, never panics).
    let mut results: Vec<Result<Vec<String>, String>> = Vec::new();
    let mut from_network: Vec<String> = Vec::new();
    for name in &sources.dns {
        let r = crate::discovery::resolve_dns_seed(name).await;
        if let Ok(v) = &r {
            from_network.extend(v.clone());
        }
        results.push(r);
    }
    for url in &sources.urls {
        let r = crate::discovery::fetch_seed_url(url).await;
        if let Ok(v) = &r {
            from_network.extend(v.clone());
        }
        results.push(r);
    }
    // Fresh network results are the last-good cache for the next start: if the
    // publisher is down later, the node still knows who to dial (design §3.3).
    if !from_network.is_empty() {
        if let Err(e) = crate::discovery::write_seed_cache(&base, &from_network) {
            log::debug!("peer-discovery: seed cache write failed: {e}");
        }
    } else {
        // Nothing fetched: fall back to the cached list (bounded age).
        let cached =
            crate::discovery::read_seed_cache(&base, crate::discovery::SEED_CACHE_MAX_AGE_SECS);
        if !cached.is_empty() {
            log::info!(
                "peer-discovery: seed sources unavailable — using {} cached seed(s)",
                cached.len()
            );
            results.push(Ok(cached));
        }
    }
    // The persisted peer store acts as one more (always-available) source.
    results.push(Ok(crate::discovery::read_persisted_peers(&base)));

    let merged = crate::discovery::merge_sources_lossy(&existing, results);
    // Reject self-addresses from EVERY source (#195): a seed list, a persisted
    // store or an on-chain endpoint that says 127.0.0.1/::1/fe80::/0.0.0.0 is
    // not a peer — dialling it reaches our own listener. Filtered here so no
    // source can inject one, even if a publisher is wrong.
    let mut dropped_self = 0usize;
    let dialable: Vec<String> = merged
        .iter()
        .filter(|ma| {
            let keep = !crate::discovery::is_self_dialable(ma);
            if !keep {
                dropped_self += 1;
            }
            keep
        })
        .cloned()
        .collect();
    if dropped_self > 0 {
        log::info!(
            "peer-discovery: dropped {dropped_self} self-address(es) (loopback/link-local) from \
             the bootnode set — dialling those reaches this node (#195)"
        );
    }
    let bootnodes: Vec<MultiaddrWithPeerId> =
        dialable.iter().filter_map(|s| s.parse().ok()).collect();

    log::info!(
        "peer-discovery: {} bootnode(s) after merging static + persisted + {} DNS + {} URL source(s)",
        bootnodes.len(),
        sources.dns.len(),
        sources.urls.len()
    );
    if bootnodes.is_empty() {
        log::warn!(
            "peer-discovery: no dialable bootnodes — this node may be unable to join the \
             network. Configure --bootnodes, --bootnodes-dns or --bootnodes-url."
        );
    }

    config.network.boot_nodes = bootnodes;

    // ---- Tier 0 (oracle seeds) get reserved slots (design §1, GPN #154) ----
    // A reserved peer is exempt from the peer-count cap, is never evicted, and
    // the network layer keeps re-dialling it. Only the compiled-in seeds are
    // tier 0 — a peer learned from a seed list or the chain never is.
    // Our own peer id must never be an oracle seed: a node that reserves a slot
    // for itself dials itself, wastes the slot, and inflates the "tier-0
    // connected" count. Observed 2026-11-10 (box 1 listed its own id twice).
    let own_peer_id = config
        .network
        .node_key
        .clone()
        .into_keypair()
        .ok()
        .map(|k| k.public().to_peer_id().to_string());
    let oracle_ids: Vec<String> = crate::peer_priority::oracle_peer_ids(&registry.bootstrap_seeds)
        .into_iter()
        .filter(|id| own_peer_id.as_deref() != Some(id.as_str()))
        .collect();
    if config.network.default_peers_set.reserved_nodes.is_empty() && !oracle_ids.is_empty() {
        let reserved: Vec<MultiaddrWithPeerId> = config
            .network
            .boot_nodes
            .iter()
            .filter(|m| oracle_ids.iter().any(|id| id == &m.peer_id.to_string()))
            .cloned()
            .collect();
        if !reserved.is_empty() {
            log::info!(
                "peer-priority: {} tier-0 oracle seed(s) reserved (never evicted, re-dialled \
                 every {}s): {}",
                reserved.len(),
                crate::peer_priority::REDIAL_INTERVAL_SECS,
                oracle_ids.join(", ")
            );
            config.network.default_peers_set.reserved_nodes = reserved;
        }
    }

    config
}

/// Read the GPN on-chain peer registry: every endpoint declared by a registered
/// full node (`gpn-liveness::Endpoints`) and every registered compute provider
/// (`ComputeMarketplace::ProviderEndpoints`), converted to a multiaddress.
///
/// Best-effort: any read error yields fewer (or zero) endpoints, never a panic.
fn read_chain_endpoints(client: &FullClient) -> Vec<String> {
    use sc_client_api::StorageProvider;

    let info = client.chain_info();
    let mut out = Vec::new();
    let maps: [(&[u8], &[u8]); 2] = [
        (b"Liveness", b"Endpoints"),
        (b"ComputeMarketplace", b"ProviderEndpoints"),
    ];
    for (pallet, item) in maps {
        let prefix = StorageKey(crate::discovery::storage_prefix(pallet, item));
        match client.storage_pairs(info.best_hash, Some(&prefix), None) {
            Ok(pairs) => {
                for (_key, value) in pairs {
                    if let Some(bytes) = crate::discovery::decode_bytes_value(&value.0) {
                        if let Ok(text) = String::from_utf8(bytes) {
                            if let Some(ma) = crate::discovery::endpoint_to_multiaddr(&text) {
                                out.push(ma);
                            }
                        }
                    }
                }
            }
            Err(e) => log::debug!("chain-discovery: read of {pallet:?}::{item:?} failed: {e}"),
        }
    }
    out
}

/// Force the "a GPN node always mines" invariants onto a [`Configuration`]:
/// the Authority role AND `force_authoring`. Idempotent.
///
/// Applied on the CLI runner config in `command.rs` (so the startup banner
/// prints `Role: AUTHORITY` before anything reads it) and again here in
/// [`new_full`] for every other service entry point.
pub(crate) fn force_mining(config: &mut sc_service::Configuration) {
    config.role = sc_service::Role::Authority;
    config.force_authoring = true;
}

/// True for a development/local chain (`--dev`, `--alice`-style), where the
/// dialability gate must never be a reason to refuse to start.
fn is_dev_chain(config: &sc_service::Configuration) -> bool {
    use sc_chain_spec::ChainType;
    matches!(
        config.chain_spec.chain_type(),
        ChainType::Development | ChainType::Local
    ) || config.chain_spec.id().to_ascii_lowercase().contains("dev")
}

/// The **single decision** that gates the seal-producing miner.
///
/// A GPN node whose role is `Authority` always mines: the block *proposer*
/// (the `sc_consensus_pow` mining worker) is started under exactly this
/// condition, so the seal-producing *miner* MUST be started under it too. If
/// the two are gated on different predicates the node exhibits the classic PoW
/// gate bug — the proposer logs `Prepared block for proposing at #N` forever
/// while no miner exists to seal it, and the node idles at the same best block.
///
/// `--force-authoring` is deliberately **not** part of this decision. On this
/// Substrate rev sc-service never reads `Configuration::force_authoring` for a
/// PoW node (it only feeds Aura/Babe), so it is an *unused, CLI-derived* input
/// that can silently diverge from the role: `--alice`/`--validator`/a keyring
/// set `role = Authority` but leave `force_authoring = false`, which previously
/// left the proposer running with no miner to seal behind it.
pub(crate) fn miner_should_run(role: sc_service::Role) -> bool {
    role.is_authority()
}

/// `GPN_STANDBY=1` — the supervisor (`gpn_node`) has established that this
/// build is **below the network's published `min_version`**.
///
/// In standby the node keeps syncing (its data stays useful, and it can be
/// upgraded in place) but it must not author or mine: an outdated node can
/// produce blocks that the upgraded network rejects, which looks like a chain
/// stall to everyone else. Announcing is suppressed by the supervisor with
/// `--no-seed --no-discoverable`.
///
/// Deliberately an env var and not a flag: it is set by the supervisor from a
/// *signature-verified* release manifest, never by hand-tuned CLI.
pub(crate) fn standby_requested() -> bool {
    matches!(
        std::env::var("GPN_STANDBY")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// The role this process actually runs with: standby downgrades an authority
/// to a plain full node, so neither the proposer nor the miner starts.
pub(crate) fn effective_role(requested: sc_service::Role, standby: bool) -> sc_service::Role {
    if standby {
        sc_service::Role::Full
    } else {
        requested
    }
}

/// Builds a new service for a full client.
pub async fn new_full<
    N: sc_network::NetworkBackend<Block, <Block as sp_runtime::traits::Block>::Hash>,
>(
    config: Configuration,
) -> Result<TaskManager, ServiceError> {
    // ── A GPN node ALWAYS mines: mining is structural, not an opt-in flag. ──
    // Just like "a node is always a provider", every node is also a miner.
    // We force the authority role + block authoring here, so a *plain*
    // `gpn-node` launch (no `--force-authoring`, no `--validator`, no keyring)
    // mines and serves blocks by default. Substrate otherwise derives the role
    // from `--validator`/`--dev`/a keyring only, which left a fresh box at
    // `Role: FULL` → no mining worker, no GPU-miner lines, no rewards.
    // The flags remain *accepted* (harmless) for backward compatibility.
    let mut config = config;
    if standby_requested() {
        // Below the minimum version: sync only. Logged as a hard warning so it
        // shows up in journalctl and in the supervisor's [node] stream.
        log::warn!(
            "  UPGRADE REQUIRED (GPN_STANDBY=1): this node is below the network's \
             minimum version. It will SYNC but NOT MINE and NOT AUTHOR. Install the \
             current release (or set GPN_AUTO_UPDATE=1) and restart."
        );
        config.role = effective_role(config.role, true);
        config.force_authoring = false;
    } else {
        force_mining(&mut config);
    }

    let sc_service::PartialComponents {
        client,
        backend,
        mut task_manager,
        import_queue,
        keystore_container,
        select_chain,
        transaction_pool,
        other: (algorithm, mut telemetry, miner_worker_slot),
    } = new_partial(&config)?;

    // Captured before `config` is moved: used by the persistent peer store.
    let base_path = config.base_path.path().to_path_buf();

    // ---- Row 403: a persisted catch-up ANCHOR is never trusted at boot -------
    // The ANCHOR state exists to make a catch-up resumable, but it can only be
    // validated against the network (peer reachable *and* the locator resolving
    // to a common block) — checks that cannot run before the RPC listener is
    // bound. The measured failure (box 1, 2026-12-10 19:1x PT) was a node that
    // never bound it at all, leaving `catch-up.json` on disk naming a branch
    // nothing could verify. So a leftover from a previous process is read for
    // one line that names it, then dropped, and the sync engine decides afresh.
    if let Some(anchor) = crate::catch_up::discard_persisted_anchor(&base_path) {
        log::info!(
            "catch-up: dropped a persisted ANCHOR for {} (our #{}, their #{}, {} locator \
             hash(es), {}s old) before the RPC is bound — it cannot be verified here, so the \
             sync engine decides afresh instead (row 403)",
            anchor.peer,
            anchor.our_height,
            anchor.peer_height,
            anchor.locator_hashes,
            anchor.age_secs
        );
    }

    // ---- Automatic NAT port mapping (design §5.1 step 3, §5.5) -----------
    // A home node behind a NAT router cannot be dialable without a forwarded
    // port. Rather than making every operator find their router admin page, we
    // ask the router (UPnP-IGD, then NAT-PMP) to open exactly one TCP port.
    //
    // This runs BEFORE `build_network` on purpose: libp2p's announced address
    // set is fixed at construction, so the external `ip:port` the router
    // reports has to be known now to be advertised. The learnt address is also
    // the address the dialability gate then tries to confirm by observation.
    //
    // Consent: on by default (`GPN_UPNP=auto`), never silent (one log line on
    // attempt, one on the result), fully disabled by `GPN_UPNP=off`/`--no-upnp`.
    let mut gate_cfg = crate::dialability::GateConfig::from_env(&config.network.public_addresses);

    // ---- IPv6: listen + announce (owner decision 2026-11-02) -----------
    // IPv6 is the answer to CGNAT: there is no NAT, so a node behind a
    // carrier-grade-NATed IPv4 line is still dialable when the ISP routes a
    // global prefix. Addressing and firewalling are separate gates — a global
    // address only makes the node a *candidate*; the same evidence gate below
    // must still pass before the address is published externally.
    let seed_port = crate::dialability::listen_port(&config.network.listen_addresses)
        .unwrap_or(crate::dialability::DEFAULT_SEED_PORT);
    let configured_v6: Option<sc_network::multiaddr::Multiaddr> = gate_cfg
        .public_addr
        .as_ref()
        .filter(|a| crate::dialability::is_v6_endpoint(a))
        .cloned();
    let mut detected_v6: Option<crate::dialability::V6Selection> = None;
    if gate_cfg.require && gate_cfg.discoverable {
        // An operator-configured `/ip6` or `/dns6` endpoint wins: announce it
        // verbatim (the gate validates it later). Still bind the wildcard v6
        // listener so inbound connections can arrive.
        if configured_v6.is_none() {
            detected_v6 = crate::dialability::detect_public_ipv6();
            if let Some(sel) = detected_v6.as_ref() {
                if sel.used_temporary {
                    log::warn!(
                        "dialability: IPv6 has only a TEMPORARY (privacy) address on {}; using \
                         it (it will rotate with the ISP's privacy timer) — pin a stable address \
                         or disable privacy extensions for a permanent endpoint",
                        sel.temporary_only_ifaces.join(", ")
                    );
                }
                if let Some(best) = sel.best() {
                    log::info!(
                        "dialability: IPv6 global address {} on '{}' (default-route iface={}, \
                         temporary={})",
                        best.addr,
                        best.iface,
                        best.default_route,
                        best.temporary
                    );
                }
            }
        }
        let have_v6 = configured_v6.is_some() || detected_v6.is_some();
        if have_v6 {
            config.network.listen_addresses = crate::dialability::plan_listen_addresses(
                &config.network.listen_addresses,
                true,
                seed_port,
            );
            // Candidate announcement inside libp2p. External publication (the
            // dialability state file read by the heartbeat) happens only after
            // the evidence gate below.
            let candidate = configured_v6.clone().or_else(|| {
                detected_v6
                    .as_ref()
                    .and_then(|s| s.addr())
                    .and_then(|a| crate::dialability::v6_base(&a, seed_port))
            });
            if let Some(addr) = candidate {
                if !config.network.public_addresses.contains(&addr) {
                    config.network.public_addresses.push(addr);
                }
            }
        }
    }
    // A GPN_PUBLIC_ADDR supplied via the environment is not in
    // `config.network.public_addresses` (only `--public-addr` is); announce it
    // so both stacks behave identically.
    if let Some(cfg_addr) = gate_cfg.public_addr.clone() {
        if !config.network.public_addresses.contains(&cfg_addr) {
            config.network.public_addresses.push(cfg_addr);
        }
    }

    let mut portmap_session: Option<crate::portmap::MappingSession> = None;
    // Row 452: the access point's own port (8092) is mapped alongside the seed
    // port — a backbone whose :30333 is forwarded but whose :8092 is not is not
    // a usable public access point.
    let mut ap_portmap_session: Option<crate::portmap::MappingSession> = None;
    // SPEC 47: the mapping outcome is carried into the degradation notice so
    // "the port is not open" always says WHY.
    let mut portmap_hint = crate::dialability::PortMapHint::Unknown;
    {
        let listen_port = seed_port;
        let pm_cfg = crate::portmap::PortMapConfig::from_env(Some(listen_port));
        let configured = gate_cfg.public_addr.clone();
        if !gate_cfg.require {
            log::debug!("portmap: skipped (dialability probe disabled)");
        } else if !gate_cfg.discoverable {
            log::debug!("portmap: skipped (--no-discoverable / GPN_DISCOVERABLE=0)");
        } else if configured.is_some() {
            // Ladder step 1: an explicit address wins; never touch the router.
            log::info!("portmap: skipped (public address configured)");
            portmap_hint = crate::dialability::PortMapHint::Skipped;
        } else if !pm_cfg.enabled {
            // `GPN_UPNP=off` / `--no-upnp`: never contact the router.
            crate::portmap::log_outcome(&crate::portmap::MapOutcome::Disabled, pm_cfg.port);
            portmap_hint = crate::dialability::PortMapHint::Disabled;
        } else {
            match crate::dialability::detect_lan_ipv4() {
                Some(lan) => {
                    let session = crate::portmap::start(&pm_cfg, lan).await;
                    crate::portmap::log_outcome(&session.outcome, pm_cfg.port);
                    portmap_hint = crate::portmap::hint_of(&session.outcome);
                    if let Some(mapping) = session.mapping() {
                        // Advertise the router-reported external ip:port. This
                        // is correct even when external != internal port, and
                        // it becomes the address the gate must see observed.
                        let advertised = crate::portmap::advertised_address(
                            gate_cfg.public_addr.as_ref(),
                            Some(mapping),
                        );
                        if let Some(addr) = advertised {
                            if !config.network.public_addresses.contains(&addr) {
                                config.network.public_addresses.push(addr.clone());
                            }
                            log::info!(
                                "portmap: advertising public address {addr} (from {} mapping)",
                                mapping.method
                            );
                            // The gate must verify THIS address, not a stale one.
                            gate_cfg.public_addr = Some(addr);
                        }
                    }
                    portmap_session = Some(session);
                    if pm_cfg.port != crate::portmap::AP_PORT {
                        let ap_cfg = crate::portmap::PortMapConfig {
                            port: crate::portmap::AP_PORT,
                            ..pm_cfg.clone()
                        };
                        let ap_session = crate::portmap::start(&ap_cfg, lan).await;
                        crate::portmap::log_outcome(&ap_session.outcome, ap_cfg.port);
                        ap_portmap_session = Some(ap_session);
                    }
                }
                None => {
                    log::warn!(
                        "portmap: no private/public LAN IPv4 found - cannot ask the router to \
                         forward TCP {}; skipping automatic mapping",
                        pm_cfg.port
                    );
                    portmap_hint = crate::dialability::PortMapHint::Refused(
                        "no LAN IPv4 address on this host".to_string(),
                    );
                }
            }
        }
    }

    // Every announced public address must name the transport this node listens
    // on: `/public-addr`, UPnP and Identify all describe a bare host:port, and
    // a `/ws` listener never answers a raw Noise prologue (2026-11-13).
    crate::dialability::align_public_addresses(
        &mut config.network.public_addresses,
        &config.network.listen_addresses,
    );

    // ---- Identify carries the network identity (GPN #159) --------------
    // `identify`'s agent version is `<client_version> (<node_name>)`, fixed at
    // construction. Putting the chain id + genesis prefix in the node name means
    // even a peer that never opens a GPN protocol can see at the handshake that
    // it is talking to a different network — the human-visible half of #159.
    // The live height cannot live here (identify is not re-pushed per block), so
    // it travels in `gpn/chain/1` below, where it is always read fresh.
    {
        let info = client.chain_info();
        let registry = crate::network_registry::load_registry();
        let tag = format!(
            " [{}:{}]",
            registry.chain_id,
            short_hash(&info.genesis_hash)
        );
        if !config.network.node_name.ends_with(&tag) {
            config.network.node_name.push_str(&tag);
        }
    }

    // ---- Same-LAN discovery (D3) ---------------------------------------
    // mDNS is the mechanism (a private bogus seed is not), and whether it can
    // deliver depends on the backend: the libp2p backend drops the discovered
    // (peer, address) pairs on this rev, so "mdns = on" there is a silent
    // no-op. Say so once, out loud, before the network is built.
    crate::lan_discovery::log_posture(&config.network);

    let mut net_config = sc_network::config::FullNetworkConfiguration::<
        Block,
        <Block as sp_runtime::traits::Block>::Hash,
        N,
    >::new(&config.network, config.prometheus_registry().cloned());
    let metrics = N::register_notification_metrics(config.prometheus_registry());

    // ---- Peer-exchange notification protocol (GPN #155, design §2) --------
    // `gpn/peers/1` rides the existing connections, so it needs no dialling of
    // its own: the ranked re-dial loop below owns who we are connected to, and
    // this protocol only says who *else* exists. Registration must happen
    // before `build_network`; the protocol task is spawned after it.
    let peer_exchange_service: Box<dyn sc_network::NotificationService> = {
        let (protocol_config, service) = N::notification_config(
            sc_network::ProtocolName::from(crate::peer_exchange::PEERS_PROTOCOL),
            Vec::new(),
            crate::peer_exchange::MAX_GOSSIP_BYTES as u64,
            None,
            sc_network::config::SetConfig {
                // Gossip rides on whatever connections the node already has; a
                // bounded substream budget keeps a hostile peer from opening
                // an unbounded number of them.
                in_peers: 64,
                out_peers: 64,
                reserved_nodes: Vec::new(),
                non_reserved_mode: sc_network::config::NonReservedPeerMode::Accept,
            },
            metrics.clone(),
            net_config.peer_store_handle(),
        );
        net_config.add_notification_protocol(protocol_config);
        service
    };

    // ---- Chain-state announcement protocol (GPN #159) -------------------
    // Four facts on the connection itself: genesis + best hash @ height. A
    // peer on another network is named the moment the substream opens, and a
    // peer at our height with a different block is the observed fork shape —
    // both are visible without waiting for the next daily checkpoint refresh.
    let chain_state_service: Box<dyn sc_network::NotificationService> = {
        let (protocol_config, service) = N::notification_config(
            sc_network::ProtocolName::from(crate::chain_state::CHAIN_STATE_PROTOCOL),
            Vec::new(),
            crate::chain_state::MAX_BYTES as u64,
            None,
            sc_network::config::SetConfig {
                // One tiny message per peer per announce; a modest substream
                // budget is enough because we never stream and never keep a
                // long-lived send open.
                in_peers: 64,
                out_peers: 64,
                reserved_nodes: Vec::new(),
                non_reserved_mode: sc_network::config::NonReservedPeerMode::Accept,
            },
            metrics.clone(),
            net_config.peer_store_handle(),
        );
        net_config.add_notification_protocol(protocol_config);
        service
    };

    // Peer tips outlive the connection and the process: a peer's own repeat
    // counter does, and we must not send a request blind after a restart (see
    // `block_serving::PeerTips`).
    let peer_tips = crate::block_serving::PeerTips::loaded(base_path.join("peer-tips.json"));

    // ---- Cumulative-work index (heaviest-chain fork choice, 2026-11-16) ---
    // Our own chain's work is computed from the real per-block difficulty
    // targets (never height). It is rebuilt from a cached checkpoint on start
    // and extended in the background; until the first pass completes we
    // announce only `gpncs/1` (work unavailable), so fork choice simply keeps
    // current behaviour. See `fork_choice` for the policy and its bounds.
    //
    // The index is refreshed **whenever the best block changes**, not on a fixed
    // 30 s timer (2026-11-24, row 194). Measured on box 3: a node syncing up our
    // chain announced `best=#192 work=1730389292` — the work of the branch it had
    // just left — and the peer answered `reorg=accepted depth=95` and then could
    // request nothing, because the announced tip was a block it already held. A
    // 30 s timer cannot describe a chain that moves every 15 s; the walk itself
    // costs 0-3 ms (it is a retarget-boundary scan, not a header replay), so
    // paying it once per best-block change is cheap, and `work_for_tip` still
    // refuses to attach a stale number to a new tip.
    let fork_shared = Arc::new(Mutex::new(ForkShared::default()));
    {
        let client = client.clone();
        let shared = fork_shared.clone();
        let base = base_path.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-chain-work", None, async move {
                let mut measured: Option<(u64, String)> = None;
                loop {
                    let info = client.chain_info();
                    let tip = (u64::from(info.best_number), format!("{:?}", info.best_hash));
                    if measured.as_ref() != Some(&tip) {
                        let c = client.clone();
                        let b = base.clone();
                        let computed =
                            tokio::task::spawn_blocking(move || compute_chain_work(&c, &b))
                                .await
                                .ok()
                                .flatten();
                        if let Some((work, cache)) = computed {
                            shared.lock().unwrap().our_work_measured =
                                Some((cache.height, cache.hash, work));
                            measured = Some(tip);
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            });
    }

    // ---- Block serving (GPN #158 enforcement point) ---------------------
    // The SDK's handler calls the third identical block request from a peer
    // `Rep::new_fatal` — which is how a peer that is merely *behind on a
    // branch we do not hold* (box 1, D8) got banned 2 s after every connect,
    // before it could sync or be healed. We keep the SDK's downloader and the
    // protocol's wire format verbatim and replace only the serving side.
    //
    // Owner decision 2026-11-14: the ban for repeated block requests is gone
    // for **every** peer, not only diverged ones. A repeat now costs a small
    // report charged against a per-peer lifetime budget (~1,450× below the
    // peer store's ban threshold), and a peer that keeps asking the same range
    // is *throttled* — unanswered for that range until a 60 s window expires —
    // never banned, never disconnected. Protocol violations (undecodable
    // payload, unknown attribute bits, unencodable response) stay fatal. See
    // `block_serving.rs` for the rule and for what is deliberately left alone.
    //
    // The SDK downloader needs a network handle before the network exists, so
    // it gets one from a provider we drive ourselves once `build_network`
    // returns (queued requests are delivered then; the channel is unbounded).
    let block_relay = {
        use sc_network_sync::block_relay_protocol::BlockRelayParams;

        let net_service_provider = sc_network_sync::service::network::NetworkServiceProvider::new();
        let protocol_id = config.protocol_id();
        let fork_id = config.chain_spec.fork_id().map(|s| s.to_string());
        let peers_hint = config.network.default_peers_set.in_peers as usize
            + config.network.default_peers_set.out_peers as usize;

        let sdk = sc_network_sync::block_request_handler::BlockRequestHandler::new::<N>(
            net_service_provider.handle(),
            &protocol_id,
            fork_id.as_deref(),
            client.clone(),
            peers_hint,
        );
        // Keep only the download half: its server and its protocol config are
        // for a queue nobody will read, and ours replaces them.
        //
        // The downloader is wrapped so we never send the same block request to
        // one peer three times on a connection: the receiving side bans on the
        // third, and our own ancestor search was doing exactly that to box 1.
        let downloader: std::sync::Arc<
            dyn sc_network_sync::block_relay_protocol::BlockDownloader<Block>,
        > = std::sync::Arc::new(crate::block_serving::PoliteDownloader::new(
            sdk.downloader,
            crate::block_serving::ChainTipSource::<Block, FullClient>::arc(
                client.clone(),
                peer_tips.clone(),
            ),
        ));
        drop(sdk.server);
        drop(sdk.request_response_config);

        let (server, request_response_config) =
            crate::block_serving::DivergenceTolerantBlockServer::<Block, FullClient>::build::<N>(
                client.clone(),
                &protocol_id,
                fork_id.as_deref(),
                peers_hint,
                peer_tips.clone(),
            )?;

        let params: BlockRelayParams<Block, N> = BlockRelayParams {
            server,
            downloader,
            request_response_config,
        };
        (params, net_service_provider)
    };
    let (block_relay_params, block_relay_provider) = block_relay;

    // ---- Syncing strategy (release 0.3.48 item F) -----------------------
    // `sc_service::build_network` builds the sync strategy itself, with no
    // way to wrap it, so we spell out the same construction here: stock
    // `sc_service` pieces, stock block downloader, and our own decorator
    // ([`crate::sync_tolerance::TolerantSyncStrategy`]) around the strategy.
    //
    // The decorator removes exactly one fatal report: the SDK's "Peer
    // disconnected with inflight after backoffs", which banned a healthy peer
    // on its third mid-flight disconnect (66 such bans in our journal on
    // 2026-11-14). Everything else — bad message, malformed block request,
    // invalid justification, genesis mismatch — still goes through `DropPeer`
    // untouched. Nothing about chain selection, repeat accounting or the
    // downloader changes; we only filter the strategy's output actions.
    //
    // This mirrors `build_network` (`sc-service/src/builder.rs:1040-1140`) so
    // the network itself is still built by the SDK.
    let (network, system_rpc_tx, tx_handler_controller, sync_service) = {
        use sc_network_sync::strategy::SyncingStrategy;

        let protocol_id = config.protocol_id();
        let fork_id = config.chain_spec.fork_id();
        let metrics_registry = config.prometheus_config.as_ref().map(|c| &c.registry);
        let block_announce_validator =
            Box::new(sp_consensus::block_validation::DefaultBlockAnnounceValidator);

        // Same two steps `build_network` performs on the relay params: install
        // the request-response protocol and spawn the serving side.
        let sc_network_sync::block_relay_protocol::BlockRelayParams {
            mut server,
            downloader,
            request_response_config,
        } = block_relay_params;
        net_config.add_request_response_protocol(request_response_config);
        task_manager.spawn_handle().spawn(
            "block-request-handler",
            Some("networking"),
            async move { server.run().await },
        );

        let inner = sc_service::build_polkadot_syncing_strategy(
            protocol_id.clone(),
            fork_id,
            &mut net_config,
            None, // no warp sync, same as `warp_sync_config: None`
            downloader,
            client.clone(),
            &task_manager.spawn_handle(),
            metrics_registry,
            config.blocks_pruning.is_archive(),
        )?;
        let strategy: Box<dyn SyncingStrategy<Block>> =
            Box::new(crate::sync_tolerance::TolerantSyncStrategy::new(inner));

        let network_service_provider =
            sc_network_sync::service::network::NetworkServiceProvider::new();
        let (syncing_engine, sync_service, block_announce_config) =
            sc_network_sync::engine::SyncingEngine::new(
                sc_network::config::Roles::from(&config.role),
                client.clone(),
                metrics_registry,
                metrics.clone(),
                &net_config,
                protocol_id.clone(),
                fork_id,
                block_announce_validator,
                strategy,
                network_service_provider.handle(),
                import_queue.service(),
                net_config.peer_store_handle(),
            )?;
        task_manager
            .spawn_handle()
            .spawn_blocking("syncing", None, syncing_engine.run());

        sc_service::build_network_advanced(sc_service::BuildNetworkAdvancedParams {
            role: config.role,
            protocol_id,
            fork_id,
            announce_block: config.announce_block,
            net_config,
            client: client.clone(),
            transaction_pool: transaction_pool.clone(),
            spawn_handle: task_manager.spawn_handle(),
            spawn_essential_handle: task_manager.spawn_essential_handle(),
            import_queue,
            sync_service,
            block_announce_config,
            network_service_provider,
            metrics_registry,
            metrics,
            blocks_pruning: config.blocks_pruning,
        })?
    };

    // Drive the provider the block downloader talks through. Without this the
    // downloader's requests would sit in an unbounded queue forever, so this
    // is essential, not decorative.
    {
        let net = network.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-block-download-provider", None, async move {
                block_relay_provider.run(std::sync::Arc::new(net)).await;
            });
    }

    // ---- Connection sampler (2026-11-11) -------------------------------
    // The event stream in this SDK revision delivers nothing for connection
    // lifecycle, so poll the connected-peer count and log every CHANGE with a
    // timestamp. A remote box completes TCP and is closed within ~2 s; that
    // spike must be visible here if libp2p ever counted it.
    //
    // It samples the **live connection table**, not the sync engine's counter:
    // `sync_num_connected()` reads 0 while a peer is connected but between sync
    // sessions, so sampling it reported "0 peers" while a peer was importing
    // blocks (2026-12-06 16:16 PT: `conn: connected peers = 0`/`1` alternating
    // ~8x/min with 145 blocks imported in 30 min). The line now carries both.
    {
        let net = network.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-conn-sampler", None, async move {
                let mut last: Option<(usize, usize)> = None;
                loop {
                    let sync = net.sync_num_connected();
                    let live = net
                        .network_state()
                        .await
                        .map(|s| s.connected_peers.len())
                        .unwrap_or(sync);
                    if last != Some((sync, live)) {
                        log::info!("conn: connected peers = {live} (sync {sync})");
                        last = Some((sync, live));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            });
    }

    // ---- Keep the NAT mapping alive, and re-detect a router when there is
    // none (design §5.5 / §5.3) ------------------------------------------
    // A live rule is renewed at half its lease. When there is **no** rule the
    // loop re-runs UPnP-IGD -> NAT-PMP discovery every 10 minutes, so an
    // operator who enables UPnP after starting the node, or a router that
    // rebooted and dropped the rule, recovers without a node restart.
    // Logging is edge-triggered inside the loop (no per-retry nag).
    if let Some(session) = portmap_session {
        if session.config.enabled {
            task_manager
                .spawn_handle()
                .spawn("gpn-portmap-maintain", None, async move {
                    crate::portmap::run_maintenance(session).await;
                });
        }
    }
    if let Some(session) = ap_portmap_session {
        if session.config.enabled {
            task_manager
                .spawn_handle()
                .spawn("gpn-portmap-maintain-ap", None, async move {
                    crate::portmap::run_maintenance(session).await;
                });
        }
    }

    // ---- Network identity banner + peer guard ----------------------------
    // (design-network-identity-fork-tolerance.md). Print chain-id + genesis +
    // spec_version, classify the running chain against the canonical registry,
    // and warn loudly — never forbid — when isolated (0 peers) or outdated.
    // Explicitly NO 0-peer mining ban: identity is defined by genesis + chain-id.
    {
        let info = client.chain_info();
        let spec_version = gpn_runtime::VERSION.spec_version;
        let running_version = env!("CARGO_PKG_VERSION");
        let genesis_hex = format!("{:?}", info.genesis_hash);
        let st = crate::network_registry::classify(&genesis_hex, spec_version, running_version);
        log::info!("==============================================================");
        log::info!("GPN network identity");
        log::info!("  network  : {}", st.name);
        log::info!("  chain-id : {}", st.chain_id);
        log::info!("  genesis  : {}", genesis_hex);
        log::info!("  spec     : {} (node v{})", spec_version, running_version);
        log::info!("  identity : {}", st.summary);
        log::info!("==============================================================");
    }
    // ---- Dialability: capability probe, NOT a membership gate (queue #46) ----
    // Soft mode is the DEFAULT: a node that cannot be dialled prints the full
    // operator notice once (with the exact port-forward fix) and keeps syncing,
    // mining and serving as a non-discoverable participant, re-checking every
    // 10 min and printing NOW DIALABLE when the forward works (design §5.3).
    // `--require-backbone` / `GPN_REQUIRE_BACKBONE=1` is the opt-in legacy hard
    // gate that exits EXIT_NOT_DIALABLE instead.
    {
        if gate_cfg.require {
            if gate_cfg.site_gateway {
                log::info!(
                    "dialability: GPN_SITE_GATEWAY=1 — this machine is the advertised gateway \
                     for its LAN/egress (it must forward TCP and will publish a dialable address)"
                );
            }
            log::info!(
                "dialability: probing inbound reachability within {}s — seed={} discoverable={} \
                 require_backbone={} (GPN_PUBLIC_ADDR={})",
                gate_cfg.timeout.as_secs(),
                gate_cfg.seed,
                gate_cfg.discoverable,
                gate_cfg.require_backbone,
                gate_cfg
                    .public_addr
                    .as_ref()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "unset".into()),
            );
            let verdict = crate::dialability::wait_for_dialability(&network, &gate_cfg).await;
            let state_source = verdict
                .evidence
                .as_ref()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "none".into());

            // IPv6 publication is evidence-gated exactly like IPv4: configured
            // by the operator, observed by a peer, or an inbound connection
            // that arrived over v6. A detected interface address alone is a
            // candidate, not proof.
            let observed_now = network.external_addresses();
            let inbound_v6_now = network
                .network_state()
                .await
                .map(|s| crate::dialability::inbound_v6_peer_count(&s))
                .unwrap_or(0);
            let detected_addr = detected_v6.as_ref().and_then(|s| s.addr());
            let observed_addr = crate::dialability::observed_v6(&observed_now, seed_port);
            let v6_endpoint: Option<sc_network::multiaddr::Multiaddr> = if let Some(cfg) =
                configured_v6.clone()
            {
                Some(cfg)
            } else if let Some(o) = observed_addr {
                // Prefer the detected address when it is the one observed;
                // otherwise publish what a peer actually saw.
                let chosen = match detected_addr {
                    Some(d)
                        if crate::dialability::prefix64(&d) == crate::dialability::prefix64(&o) =>
                    {
                        d
                    }
                    _ => o,
                };
                crate::dialability::v6_base(&chosen, seed_port)
            } else if inbound_v6_now > 0 {
                detected_addr.and_then(|d| crate::dialability::v6_base(&d, seed_port))
            } else {
                None
            };

            let v4_endpoint = gate_cfg
                .public_addr
                .clone()
                .filter(|a| !crate::dialability::is_v6_endpoint(a));

            // Gateway role (SPEC 47 §5, design-lan-topology §3.1): one
            // verified public gateway per public IP.
            //
            // * `GPN_SITE_ELECT` off (default): exactly the old rule — the
            //   operator names the gateway with `GPN_SITE_GATEWAY`.
            // * on: the role requires a LIVE VERIFIED claim on our own socket,
            //   read from the verifier's claims file. Election only ranks
            //   verified claimants behind one public IP; it never grants
            //   ownership. Two boxes behind one NAT therefore cannot both be
            //   the gateway — the loser demotes on its own next cycle.
            let self_peer_id = network.local_peer_id().to_string();
            let self_socket = v4_endpoint.as_ref().and_then(|a| {
                crate::dialability::host_port_of(a).and_then(|(host, port)| match host {
                    crate::dialability::Host::Ip(ip) => Some(format!("{ip}:{port}")),
                    // A /dns name is resolved at check time; the claim names
                    // the resolved IP, so a name is not a socket here.
                    crate::dialability::Host::Dns(_) => None,
                })
            });
            let claims =
                crate::dialability::read_claims_file(&crate::dialability::claims_state_path());
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let role = crate::dialability::gateway_role(
                &gate_cfg,
                &self_peer_id,
                self_socket.as_deref(),
                &claims,
                &[],
                now_unix,
            );
            let gateway_flag = role.is_gateway();
            // With election off the gate's verdict is used verbatim (today's
            // behaviour). With election on an unverified node publishes
            // nothing, whatever its own evidence says.
            let dialable = if gate_cfg.site_elect {
                verdict.dialable && role.is_dialable()
            } else {
                verdict.dialable
            };
            if gate_cfg.site_elect {
                log::info!(
                    "dialability: site election → role={} (verified claims: {}, socket: {})",
                    role.as_str(),
                    claims.len(),
                    self_socket.as_deref().unwrap_or("none")
                );
            }

            // The endpoint set the heartbeat may publish *if* this node is a
            // backbone. `write_state_file` drops it for a leaf, so the tier
            // and the address can never disagree.
            let publication = crate::dialability::StatePublication {
                public: v4_endpoint.clone(),
                public6: v6_endpoint.clone(),
                source: state_source.clone(),
                peer_id: Some(self_peer_id.clone()),
                probe_peer_id: None,
            };

            // Publish the outcome for the provider heartbeat (SPEC 47: the
            // reachability tier is part of the verdict, not a separate flag).
            // The address is only written when the gate has EVIDENCE for it.
            crate::dialability::write_state_file(
                &publication,
                dialable,
                gateway_flag,
                &verdict.detail,
            );

            // Prefix rotation: ISPs renumber. Re-detect on the existing
            // 10-minute loop; on a change, drop the stale address and publish
            // the new one (once). The local libp2p announce set is fixed at
            // startup in this SDK, so the state file is the live channel.
            //
            // Only for auto-detected endpoints: an operator-configured `/ip6`
            // or `/dns6` endpoint is authoritative and must never be replaced
            // by an interface guess (a `/dns6` name re-resolves by itself).
            if gate_cfg.require && gate_cfg.discoverable && configured_v6.is_none() {
                let watch_net = network.clone();
                let watch_v4 = v4_endpoint.clone();
                let watch_initial = v6_endpoint
                    .as_ref()
                    .and_then(crate::dialability::ip6_of)
                    .or(detected_addr);
                // Continuity is only granted to an endpoint that was itself
                // proven over v6 at startup — either a peer reported it, or a
                // peer actually connected to us over v6. "The v4 gate passed"
                // is not v6 evidence (design §5).
                let trusted =
                    watch_initial.is_some() && (observed_addr.is_some() || inbound_v6_now > 0);
                let source = state_source.clone();
                let detail = verdict.detail.clone();
                // Captured for the `move` closure below; `dialable` and
                // `gateway_flag` were computed once above and must not change
                // with a later re-check of the v4 gate.
                let gateway = gateway_flag;
                let peer_id = self_peer_id.clone();
                task_manager
                    .spawn_handle()
                    .spawn("gpn-ipv6-prefix-watch", None, async move {
                        crate::dialability::watch_ipv6_prefix(
                            watch_v4,
                            watch_initial,
                            seed_port,
                            move |new| {
                                // The new address must be observed by a peer,
                                // or the node must already have a proven v6
                                // inbound path (same router, same pinhole).
                                trusted
                                    || crate::dialability::observed_v6(
                                        &watch_net.external_addresses(),
                                        seed_port,
                                    ) == Some(*new)
                            },
                            move |action| {
                                let v4 = action
                                    .bases
                                    .iter()
                                    .find(|a| !crate::dialability::is_v6_endpoint(a));
                                let v6 = action
                                    .bases
                                    .iter()
                                    .find(|a| crate::dialability::is_v6_endpoint(a));
                                crate::dialability::write_state_file(
                                    &crate::dialability::StatePublication {
                                        public: v4.cloned(),
                                        public6: v6.cloned(),
                                        source: source.clone(),
                                        peer_id: Some(peer_id.clone()),
                                        probe_peer_id: None,
                                    },
                                    dialable,
                                    gateway,
                                    &detail,
                                );
                            },
                        )
                        .await;
                    });
            }
            if verdict.dialable {
                log::info!(
                    "✅ dialability: this node IS dialable — {} ({}) [tier: {}]",
                    verdict
                        .evidence
                        .as_ref()
                        .map(|e| e.to_string())
                        .unwrap_or_default(),
                    verdict.detail,
                    gate_cfg.intended_tier(true),
                );
            } else {
                let hard = gate_cfg.require_backbone;
                let port = crate::dialability::listen_port(&network.listen_addresses())
                    .unwrap_or(crate::dialability::DEFAULT_SEED_PORT);
                match crate::dialability::degradation_notice(
                    crate::dialability::detect_lan_ipv4(),
                    port,
                    gate_cfg.seed,
                    hard,
                    &portmap_hint,
                ) {
                    Some(notice) => {
                        for line in notice.lines() {
                            if hard {
                                log::error!("{line}");
                            } else {
                                log::warn!("{line}");
                            }
                        }
                    }
                    // Only reachable with --no-seed; never fail silently.
                    None => log::error!(
                        "dialability: this node is NOT dialable ({}) — see \
                         https://gpncoin.ai/docs/run-a-node#make-your-node-dialable",
                        verdict.detail
                    ),
                }

                if hard {
                    // Default path: refuse to run a node nobody can dial —
                    // UNLESS that refusal would take down the last authoring
                    // node (or a dev/solo chain). The gate protects the mesh;
                    // it must never halt the chain (2026-10-20 incident).
                    let safety_ctx = crate::dialability::SafetyContext {
                        is_authority: config.role.is_authority(),
                        connected_peers: network.sync_num_connected(),
                        authority_count: 0, // PoW chain: no on-chain authority set
                        dev_chain: is_dev_chain(&config),
                    };
                    let override_reason = if gate_cfg.safety {
                        crate::dialability::safety_valve(&safety_ctx)
                    } else {
                        None
                    };

                    if let Some(reason) = override_reason {
                        for line in
                            crate::dialability::safety_valve_notice(reason, &verdict.detail).lines()
                        {
                            log::warn!("{line}");
                        }
                        log::warn!(
                            "dialability: continuing in degraded mode [tier: {}] — the hard \
                             gate was overridden to keep the chain alive",
                            gate_cfg.intended_tier(false)
                        );
                        let watch_cfg = gate_cfg.clone();
                        let watch_net = network.clone();
                        let watch_pub = publication.clone();
                        task_manager.spawn_handle().spawn(
                            "gpn-dialability-watch",
                            None,
                            async move {
                                crate::dialability::watch_dialability(
                                    watch_net, watch_cfg, false, watch_pub,
                                )
                                .await;
                            },
                        );
                    } else if crate::dialability::hard_gate_must_exit(hard, false) {
                        log::error!("   reason: {}", verdict.detail);
                        // Distinct exit code so `gpn_node` can report
                        // `node=down(not dialable)` instead of a generic crash.
                        std::process::exit(crate::dialability::EXIT_NOT_DIALABLE);
                    }
                }

                // Soft mode (--no-require-backbone): keep syncing/mining/serving.
                log::warn!(
                    "dialability: continuing in degraded mode [tier: {}] — participation is \
                     unaffected",
                    gate_cfg.intended_tier(false)
                );

                // Periodic re-check (design §5.3): edge-triggered only. The startup
                // verdict seeds `last_dialable`, so nothing repeats until the state
                // actually changes (not dialable -> dialable prints NOW DIALABLE).
                let watch_cfg = {
                    let mut c = gate_cfg.clone();
                    // The re-check loop republishes the same role; with election
                    // on, that role came from verified claims, not the operator
                    // flag.
                    c.site_gateway = gateway_flag;
                    c
                };
                let watch_net = network.clone();
                let start_dialable = dialable;
                let watch_pub = publication.clone();
                task_manager
                    .spawn_handle()
                    .spawn("gpn-dialability-watch", None, async move {
                        crate::dialability::watch_dialability(
                            watch_net,
                            watch_cfg,
                            start_dialable,
                            watch_pub,
                        )
                        .await;
                    });
            }
        } else {
            log::warn!(
                "dialability: probe DISABLED (GPN_REQUIRE_DIALABLE=0) — inbound \
                 reachability is not checked, so require_backbone={} cannot be enforced; \
                 local/single-node testing only",
                gate_cfg.require_backbone
            );
            // No evidence means leaf. Publish that, so a stale backbone verdict
            // from a previous run cannot keep a non-probed node in seed lists.
            crate::dialability::write_state_file(
                &crate::dialability::StatePublication {
                    source: "probe-disabled".into(),
                    peer_id: Some(network.local_peer_id().to_string()),
                    ..Default::default()
                },
                false,
                gate_cfg.site_gateway,
                "dialability probe disabled by configuration",
            );
        }
    }

    // ---- Clock / NTP skew check (roadmap item 8) -------------------------
    // A skewed wall clock can wedge a node (block timestamps + timing-based
    // difficulty reject otherwise-valid blocks; the Windows box was ~57 s off).
    // Best-effort, non-fatal, and non-blocking: runs once on a background task.
    task_manager
        .spawn_handle()
        .spawn("gpn-clock-check", None, async move {
            let _ = tokio::task::spawn_blocking(crate::clock::run_startup_check).await;
        });
    {
        let net = network.clone();
        let base_for_watch = base_path.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-peer-watch", None, async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                tick.tick().await; // consume the immediate first tick
                loop {
                    tick.tick().await;
                    let sync_peers = net.sync_num_connected();
                    let live_peers = net
                        .network_state()
                        .await
                        .ok()
                        .map(|s| s.connected_peers.len());
                    let isolated = isolation_verdict(sync_peers, live_peers);
                    if isolated {
                        // 2026-11-09 (owner decision): a node that cannot see the
                        // network must not extend it. Box 1 spent days mining a
                        // 117k-block fork alone -- six healthy children, a green
                        // dashboard, and a chain nobody else had. "Identity is
                        // genesis + chain-id" is still true, but extending a
                        // private chain is indistinguishable from working until
                        // somebody compares heights, so sealing pauses instead.
                        let _ = std::fs::write(
                            base_for_watch.join("gpn-isolated"),
                            b"no peers: block sealing paused\n",
                        );
                        log::warn!(
                            "⚠️ No peers — block sealing is PAUSED. This node is not \
                             connected to the GPN network; it will resume mining as soon as a \
                             peer connects. (Marker: <base-path>/gpn-isolated)"
                        );
                    } else {
                        log::debug!(
                            "peer-watch: connected (sync={sync_peers}, live={live_peers:?}) — \
                             sealing allowed"
                        );
                        let _ = std::fs::remove_file(base_for_watch.join("gpn-isolated"));
                    }
                }
            });
    }

    // ---- Ranked peer book (GPN #154, design §1) --------------------------
    // Every discovery source writes here; the ranked re-dial loop below is the
    // single place that decides dial order, slot usage and backoff.
    // Declared before the fork-tolerance task because that task protects a
    // diverged peer in the book (D8) and the re-dial loop honours the flag.
    let peer_book = std::sync::Arc::new(crate::peer_priority::PeerBook::new());

    // Peers whose tip is on a branch we do not have, as last seen by the
    // fork-tolerance task. Read by the ranked re-dial loop, which refuses to
    // back them off into an 8-minute hole after a repeat-request ban.
    let divergence_protection =
        std::sync::Arc::new(crate::peer_priority::DivergenceProtection::new());

    // Consecutive dial failures per peer, shared with the gossip policy so an
    // address that has stopped answering stops being advertised (design §2).
    let dial_failures: std::sync::Arc<Mutex<std::collections::HashMap<String, u32>>> =
        Default::default();

    // ---- Fork tolerance (#158, D8): divergence is not misbehaviour ------
    // A peer whose best block is not on our chain has done nothing wrong: it
    // is on a side branch (at the same height, or *behind* on a branch we do
    // not have) and the cure is to stay connected and keep serving canonical
    // blocks, not to drop it. `sc-network-sync` cannot tell that apart from a
    // protocol violation -- a repeated block request is a *fatal* report
    // (`-(1 << 31)`) that disconnects on the spot -- so this task owns the
    // local repair: on a detected divergence it credits reputation back, at
    // most once per window per peer, never above zero (module `fork_tolerance`),
    // and it marks the peer as protection-worthy so the ranked re-dial loop
    // keeps dialling it after the ban drops instead of backing it off to 8 min.
    // It never disconnects and never changes chain selection.
    {
        let sync = sync_service.clone();
        let net = network.clone();
        let client = client.clone();
        let book = peer_book.clone();
        let protection = divergence_protection.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-fork-tolerance", None, async move {
                use crate::fork_tolerance;
                let mut guard = fork_tolerance::DivergenceGuard::default();
                let start = std::time::Instant::now();
                let mut tick =
                    tokio::time::interval(Duration::from_secs(fork_tolerance::SCAN_INTERVAL_SECS));
                tick.tick().await; // consume the immediate first tick
                loop {
                    tick.tick().await;
                    let ours = client.chain_info();
                    let Ok(peers) = sync.peers_info().await else {
                        continue;
                    };
                    let now_secs = start.elapsed().as_secs();
                    let now_unix = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    for (peer_id, info) in peers {
                        // The numbers alone cannot tell a lagging peer on our
                        // chain from one stuck behind its own fork: for the
                        // behind shape, ask the client whether we hold its
                        // best block. One header lookup per behind peer per
                        // 30 s tick -- and none for the equal-height case,
                        // which needs no lookup.
                        let tip_known = if info.best_number < ours.best_number
                            && info.best_hash != ours.best_hash
                        {
                            // Behind on some branch: do we hold its best block?
                            Some(
                                client
                                    .number(info.best_hash)
                                    .map(|n| n.is_some())
                                    .unwrap_or(false),
                            )
                        } else {
                            // Not a behind peer: the answer is irrelevant to
                            // the verdict, so do not guess one.
                            None
                        };
                        let key = peer_id.to_string();
                        let current = net.peer_reputation(&peer_id);
                        let repair = fork_tolerance::decide_repair(
                            ours.best_number,
                            &ours.best_hash,
                            info.best_number,
                            &info.best_hash,
                            tip_known,
                            current,
                        );
                        if !repair.keep_link {
                            // Back on (or ahead of) our chain: no longer
                            // protection-worthy. Re-dial backoff applies again.
                            protection.clear(&key);
                            continue;
                        }
                        // Remember the address while it is still connected, so
                        // the re-dial loop has something to dial after the
                        // disconnect. Best effort: no state, no address.
                        if let Ok(state) = net.network_state().await {
                            if let Some(p) = state
                                .connected_peers
                                .iter()
                                .find(|(id, _)| id.to_string() == key)
                                .map(|(_, p)| p)
                            {
                                if let Some(addr) = p.known_addresses.iter().next() {
                                    book.upsert(crate::peer_priority::Candidate::new(
                                        &format!("{addr}/p2p/{key}"),
                                        crate::peer_priority::Tier::Unknown,
                                        None,
                                    ));
                                }
                            }
                        }
                        protection.protect(&key, now_unix);
                        if !guard.should_repair(&key, now_secs) {
                            continue;
                        }
                        if repair.credit > 0 {
                            net.report_peer(
                                peer_id,
                                ReputationChange::new(
                                    repair.credit,
                                    "chain divergence is not misbehaviour (#158)",
                                ),
                            );
                        }
                        log::info!(
                            "fork-tolerance: peer {} is on a different chain (#{}, ours #{}, \
                             their tip {} is {}) -- keeping the link, protecting it from \
                             backoff and serving canonical blocks; reputation {} -> {} \
                             (divergence is not a protocol violation)",
                            key,
                            info.best_number,
                            ours.best_number,
                            crate::service::short_hash(&info.best_hash),
                            if info.best_number < ours.best_number {
                                "behind on a branch we do not have"
                            } else {
                                "a same-height fork"
                            },
                            current,
                            current.saturating_add(repair.credit)
                        );
                    }
                }
            });
    }

    // ---- Persistent peer store (Bitcoin-style addrman) -------------------
    // Snapshot the addresses of peers we are *connected to* into
    // `<base-path>/gpn-peers.json`. On the next start these are merged into the
    // bootnode set (see `prepare_network_config`), so known-good peers are
    // re-dialed even if the static bootnodes are down.
    {
        let net = network.clone();
        let base = base_path.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-peer-store", None, async move {
                let mut tick = tokio::time::interval(Duration::from_secs(60));
                loop {
                    tick.tick().await;
                    let Ok(state) = net.network_state().await else {
                        continue;
                    };
                    let mut addrs = Vec::new();
                    for (peer, info) in &state.connected_peers {
                        for addr in &info.known_addresses {
                            // `known_addresses` omit the peer id; add it back so the
                            // stored entry is a dialable bootnode.
                            addrs.push(format!("{addr}/p2p/{peer}"));
                        }
                    }
                    if !addrs.is_empty() {
                        if let Err(e) = crate::discovery::write_persisted_peers(&base, &addrs) {
                            log::debug!("peer-store: persist failed: {e}");
                        }
                    }
                }
            });
    }

    // ---- On-chain discovery (GPN-native top-up) --------------------------
    // Read the full-node registry + provider endpoints from chain and dial
    // them. Bootstrap chicken-and-egg: wait until we have at least one peer
    // (bounded) before the first scan; never blocks startup.
    //
    // Since GPN #154 the endpoints are fed into the ranked peer book (tier 1,
    // "on chain") and dialled by the ranked re-dial loop below — order and cap
    // are decided in one place. Chain records carry no first-seen block, so
    // tenure is unknown and peers tie-break on peer id (see `peer_priority`).
    {
        let net = network.clone();
        let client = client.clone();
        let book = peer_book.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-chain-discovery", None, async move {
                {
                    let mut gate = tokio::time::interval(Duration::from_secs(30));
                    for _ in 0..10 {
                        if net.sync_num_connected() > 0 {
                            break;
                        }
                        gate.tick().await;
                    }
                }
                let mut tick = tokio::time::interval(Duration::from_secs(600));
                loop {
                    tick.tick().await;
                    let endpoints = read_chain_endpoints(&client);
                    let mut added = 0usize;
                    for ma in endpoints {
                        if let Ok(mw) = ma.parse::<MultiaddrWithPeerId>() {
                            book.upsert(crate::peer_priority::Candidate::new(
                                &ma,
                                crate::peer_priority::Tier::Ranked,
                                None,
                            ));
                            added += 1;
                        }
                    }
                    if added > 0 {
                        log::info!(
                            "chain-discovery: {added} on-chain peer(s) added to the ranked list"
                        );
                    } else {
                        log::debug!("chain-discovery: no dialable on-chain endpoints");
                    }
                }
            });
    }

    // ---- Periodic seed-list refresh (design §3.3) ------------------------
    // Startup resolution is a snapshot: a publisher that adds seeds, a DNS
    // seed that changes, or a long-running node that drifts down to zero peers
    // would otherwise never re-read it. Refresh at 15 min while short of
    // peers / 1 h otherwise, with ±15 % jitter and a backoff multiplier on
    // consecutive failures. Since GPN #154 the results go into the ranked peer
    // book (tier 0 only for a compiled-in oracle seed, otherwise tier 2) and
    // are dialled by the ranked re-dial loop — the shuffle is gone, because
    // two nodes shuffling differently is exactly how the fleet split into two
    // pairs on 2026-11-09.
    if let Some(sources) = crate::discovery::active_sources() {
        if !(sources.dns.is_empty() && sources.urls.is_empty()) {
            let net = network.clone();
            let base = base_path.clone();
            let sources = sources.clone();
            let book = peer_book.clone();
            let oracle_ids = crate::peer_priority::oracle_peer_ids(
                &crate::network_registry::load_registry().bootstrap_seeds,
            );
            task_manager
                .spawn_handle()
                .spawn("gpn-seed-refresh", None, async move {
                    let mut failures: u32 = 0;
                    let fast = crate::discovery::fast_refresh_secs();
                    loop {
                        let connected = net.sync_num_connected();
                        let sample = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.subsec_nanos() as u64)
                            .unwrap_or(0);
                        let jitter = (sample / 10) % 100;
                        let wait = crate::discovery::refresh_interval_secs_with(
                            connected, failures, jitter, fast,
                        );
                        tokio::time::sleep(Duration::from_secs(wait)).await;

                        match crate::discovery::fetch_all_seeds(&sources).await {
                            Ok(addrs) => {
                                failures = 0;
                                if let Err(e) = crate::discovery::write_seed_cache(&base, &addrs) {
                                    log::debug!("seed-refresh: cache write failed: {e}");
                                }
                                let mut known = 0usize;
                                for ma in addrs {
                                    let tier = match crate::peer_priority::peer_id_of(&ma) {
                                        Some(id) if oracle_ids.iter().any(|o| o == id) => {
                                            crate::peer_priority::Tier::OracleSeed
                                        }
                                        Some(_) => crate::peer_priority::Tier::Unknown,
                                        None => continue,
                                    };
                                    book.upsert(crate::peer_priority::Candidate::new(
                                        &ma, tier, None,
                                    ));
                                    known += 1;
                                }
                                log::info!(
                                    "seed-refresh: {known} seed(s) re-read from {} source(s) \
                                     into the ranked list (peers {connected}); next refresh in {}s",
                                    sources.dns.len() + sources.urls.len(),
                                    crate::discovery::refresh_interval_secs_with(
                                        connected, 0, jitter, fast
                                    )
                                );
                            }
                            Err(e) => {
                                failures = failures.saturating_add(1);
                                // Quiet while retrying: a down publisher is
                                // expected and must not spam the operator.
                                log::debug!(
                                    "seed-refresh: source(s) unavailable ({e}); \
                                     attempt {failures}, backing off"
                                );
                            }
                        }
                    }
                });
        }
    }

    // ---- Ranked peer re-dial (GPN #154, design §1) -----------------------
    // The one place that decides who to dial and in what order:
    //   * tier 0 — oracle seeds: every 60 s while disconnected, always dialled,
    //     never capped and never evicted (also reserved in the network config);
    //   * tier 1 — on-chain peers, ranked by tenure (unknown tenure last);
    //   * tier 2 — unknown peers, only while non-reserved slots remain.
    // A failed dial backs off 30 s → 8 min (capped) but never removes the peer,
    // because the peer that is down today is the peer that holds the history
    // tomorrow. Connectivity comes from `network_state()`, so a connected peer
    // is never re-dialled and a successful one resets its backoff.
    {
        let net = network.clone();
        let book = peer_book.clone();
        let base = base_path.clone();
        let shared_failures = dial_failures.clone();
        let protection = divergence_protection.clone();
        let oracle_ids = crate::peer_priority::oracle_peer_ids(
            &crate::network_registry::load_registry().bootstrap_seeds,
        );
        task_manager
            .spawn_handle()
            .spawn("gpn-peer-redial", None, async move {
                use crate::peer_priority::{self, Tier};
                let max_peers = peer_priority::max_peers_from_env();
                log::info!(
                    "peer-priority: ranked re-dial active — {max_peers} non-reserved slot(s), \
                     {} oracle seed(s), {}s tick",
                    oracle_ids.len(),
                    peer_priority::REDIAL_INTERVAL_SECS / 2
                );
                let mut last_attempt: std::collections::HashMap<String, u64> = Default::default();
                let mut failures: std::collections::HashMap<String, u32> = Default::default();
                // Seed the book with what this node already knows, so the very
                // first tick can rank and dial without waiting for a refresh:
                // compiled-in bootnodes, the persisted peer store and the
                // last-good seed cache.
                let mut known: Vec<crate::peer_priority::Candidate> = Vec::new();
                for ma in crate::network_registry::load_registry().bootnodes {
                    let tier = match crate::peer_priority::peer_id_of(&ma) {
                        Some(id) if oracle_ids.iter().any(|o| o == id) => Tier::OracleSeed,
                        Some(_) => Tier::Unknown,
                        None => continue,
                    };
                    known.push(crate::peer_priority::Candidate::new(&ma, tier, None));
                }
                for ma in crate::discovery::read_persisted_peers(&base)
                    .into_iter()
                    .chain(crate::discovery::read_seed_cache(
                        &base,
                        crate::discovery::SEED_CACHE_MAX_AGE_SECS,
                    ))
                {
                    known.push(crate::peer_priority::Candidate::new(
                        &ma,
                        Tier::Unknown,
                        None,
                    ));
                }
                book.upsert_all(known);
                log::debug!("peer-priority: book seeded with {} peer(s)", book.len());
                let mut tick = tokio::time::interval(Duration::from_secs(
                    peer_priority::REDIAL_INTERVAL_SECS / 2,
                ));
                loop {
                    tick.tick().await;
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let connected: std::collections::HashSet<String> =
                        match net.network_state().await {
                            Ok(state) => state
                                .connected_peers
                                .keys()
                                .map(|p| p.to_string())
                                .collect(),
                            Err(_) => Default::default(),
                        };
                    // Tier-0 is defined by the compiled-in seed set, not by
                    // whoever wrote the entry into the book.
                    let mut candidates = book.snapshot();
                    for c in candidates.iter_mut() {
                        if oracle_ids.iter().any(|o| o == &c.peer_id) {
                            c.tier = Tier::OracleSeed;
                        }
                    }
                    if candidates.is_empty() {
                        continue;
                    }
                    let plan = peer_priority::dial_plan(&candidates, max_peers);
                    let mut dialled = 0usize;
                    for c in &plan.dial {
                        if connected.contains(&c.peer_id) {
                            last_attempt.insert(c.peer_id.clone(), now);
                            failures.insert(c.peer_id.clone(), 0);
                            continue;
                        }
                        // A peer on a branch we do not have is the one peer
                        // we must not give up on: it can only rejoin the
                        // canonical chain through us. The repeat-request ban
                        // refuses its dials for ~70 s; if those failures
                        // counted, backoff would push the next attempt to 8
                        // min and the fork would never heal (D8).
                        let protected = protection.is_protected(&c.peer_id, now);
                        let since = last_attempt
                            .get(&c.peer_id)
                            .map(|t| now.saturating_sub(*t))
                            .unwrap_or(u64::MAX);
                        let f = *failures.get(&c.peer_id).unwrap_or(&0);
                        let due = if protected {
                            peer_priority::due_for_redial_protected(since)
                        } else {
                            peer_priority::due_for_redial(c.tier, since, f)
                        };
                        if !due {
                            continue;
                        }
                        if let Ok(mw) = c.addr.parse::<MultiaddrWithPeerId>() {
                            net.add_known_address(mw.peer_id, mw.multiaddr);
                            dialled += 1;
                        }
                        last_attempt.insert(c.peer_id.clone(), now);
                        failures.insert(
                            c.peer_id.clone(),
                            if protected {
                                f
                            } else {
                                f.saturating_add(1).min(8)
                            },
                        );
                    }
                    // Publish the failure record for the gossip policy. A peer
                    // that has failed three dials in a row is not re-advertised.
                    if let Ok(mut shared) = shared_failures.lock() {
                        *shared = failures.clone();
                    }
                    if dialled > 0 {
                        let reserved = plan
                            .dial
                            .iter()
                            .filter(|c| c.tier == Tier::OracleSeed)
                            .count();
                        log::info!(
                            "{}",
                            peer_priority_dial_line(
                                dialled,
                                plan.dial.len(),
                                reserved,
                                plan.skipped.len(),
                                connected.len(),
                                max_peers
                            )
                        );
                    }
                }
            });
    }

    // ---- Peer-exchange gossip (GPN #155, design §2) ----------------------
    // A node that only knows the seed pairs off with whoever dials it — that is
    // exactly how the fleet became two disjoint pairs on 2026-11-09. Every 5 min
    // we tell each connected peer who else we know (≤32 entries, ≤8 KB), and
    // anything we learn enters the ranked book as tier 2, so gossip can never
    // displace a peer the chain vouched for. Best effort by construction: a
    // malformed message yields nothing, never an error the node acts on.
    {
        let book = peer_book.clone();
        let failures = dial_failures.clone();
        task_manager
            .spawn_handle()
            .spawn("gpn-peer-exchange", None, async move {
                use crate::peer_exchange as px;
                let mut service = peer_exchange_service;
                let mut open: std::collections::HashSet<sc_network::PeerId> = Default::default();
                let mut learned: std::collections::HashMap<String, u64> = Default::default();
                let mut ticker =
                    tokio::time::interval(Duration::from_secs(px::GOSSIP_INTERVAL_SECS));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                log::info!(
                    "peer-exchange: {} active — ≤{} entries / {} B every {}s",
                    px::PEERS_PROTOCOL,
                    px::MAX_GOSSIP_ENTRIES,
                    px::MAX_GOSSIP_BYTES,
                    px::GOSSIP_INTERVAL_SECS
                );
                loop {
                    tokio::select! {
                        event = service.next_event() => {
                            let Some(event) = event else {
                                log::warn!(
                                    "peer-exchange: notification stream ended — gossip stopped"
                                );
                                break;
                            };
                            match event {
                                NotificationEvent::ValidateInboundSubstream {
                                    result_tx, handshake, ..
                                } => {
                                    // Our handshake is empty; a peer sending a
                                    // large one is not speaking this protocol.
                                    let _ = result_tx.send(if handshake.len() <= 64 {
                                        ValidationResult::Accept
                                    } else {
                                        ValidationResult::Reject
                                    });
                                }
                                NotificationEvent::NotificationStreamOpened { peer, .. } => {
                                    open.insert(peer);
                                    // INFO on purpose (2026-11-11): the handshake
                                    // outcome is otherwise invisible. A peer that
                                    // reaches this line completed Noise + multistream;
                                    // a peer that never appears here died in the
                                    // transport upgrade. Release builds compile out
                                    // DEBUG, so this must be INFO to be observable.
                                    log::info!(
                                        "peer-exchange: substream open with {peer} ({} peer(s))",
                                        open.len()
                                    );
                                }
                                NotificationEvent::NotificationStreamClosed { peer } => {
                                    if open.remove(&peer) {
                                        log::info!(
                                            "peer-exchange: substream closed with {peer} ({} peer(s))",
                                            open.len()
                                        );
                                    }
                                }
                                NotificationEvent::NotificationReceived {
                                    peer, notification, ..
                                } => {
                                    let now = now_unix();
                                    let before = book.len();
                                    let added = px::ingest(
                                        &notification,
                                        &book,
                                        before,
                                        &mut learned,
                                        now,
                                    );
                                    if added > 0 {
                                        log::info!(
                                            "peer-exchange: learned {added} new peer(s) from \
                                             {peer} ({} known total)",
                                            book.len()
                                        );
                                    }
                                }
                            }
                        }
                        _ = ticker.tick() => {
                            if open.is_empty() {
                                continue;
                            }
                            let now = now_unix();
                            let candidates = book.snapshot();
                            let fail = failures
                                .lock()
                                .map(|g| g.clone())
                                .unwrap_or_default();
                            let mut sent = 0usize;
                            for peer in &open {
                                let who = peer.to_string();
                                let entries = px::select_entries(
                                    &candidates,
                                    &learned,
                                    &fail,
                                    Some(who.as_str()),
                                    now,
                                );
                                if entries.is_empty() {
                                    continue;
                                }
                                let bytes = px::encode(&entries, now);
                                if bytes.is_empty() {
                                    continue;
                                }
                                service.send_sync_notification(peer, bytes);
                                sent += 1;
                            }
                            if sent > 0 {
                                log::debug!(
                                    "peer-exchange: gossiped peer list to {sent}/{} peer(s)",
                                    open.len()
                                );
                            }
                        }
                    }
                }
            });
    }

    // ---- Chain-state announcement (GPN #159) -----------------------------
    // Sent to a peer the moment its substream opens, then again only when our
    // best height actually advanced: a node that is idle is silent, and a node
    // that is syncing is never more than `chain_state::TICK_SECS` stale. The
    // comparison is edge-triggered per peer (`StateLog`), so a peer parked on a
    // fork produces one loud line, not one per tick.
    {
        let client = client.clone();
        // The block server (GPN #158) asks this registry one question when a
        // peer repeats itself: is that peer's claimed tip a block we hold? The
        // claim is already decoded and compared here, so it is recorded here
        // and nowhere else.
        let peer_tips = peer_tips.clone();
        // Two more consumers of the same claim, added 2026-11-15:
        //  * the ranked re-dial reads `best`/`anchor` so a laggard prefers the
        //    furthest *canonical* peer instead of whoever answered first;
        //  * the download gate refuses a peer whose claim contradicts a signed
        //    anchor, so a newcomer never inherits a fork.
        let peer_book = peer_book.clone();
        // Heaviest-chain fork choice (2026-11-16): the shared work figure, the
        // pending-fork map / sealing marker, the primary's last claim, and the
        // sync handle used to request a heavier branch.
        let fork_shared = fork_shared.clone();
        let sync = sync_service.clone();
        let base_for_fork = base_path.clone();
        let anchors = crate::sync_source::Anchors::from_json(
            &std::fs::read_to_string(base_path.join(ANCHORS_FILE)).unwrap_or_default(),
        );
        task_manager
            .spawn_handle()
            .spawn("gpn-chain-state", None, async move {
                use crate::chain_state as cs;
                use crate::sync_source as ss;
                let mut service = chain_state_service;
                let mut open: std::collections::HashSet<sc_network::PeerId> = Default::default();
                let mut announced: std::collections::HashMap<sc_network::PeerId, u64> =
                    Default::default();
                let mut log_state = cs::StateLog::default();
                let mut decisions = ss::DecisionLog::default();
                // Edge-trigger for fork-choice actions/lines: (result, their work).
                let mut fork_log: std::collections::HashMap<String, (String, Option<u128>)> =
                    Default::default();
                let mut ticker = tokio::time::interval(Duration::from_secs(cs::TICK_SECS));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                log::info!(
                    "chain-state: {} active — genesis:hash@height on connect and on every \
                     tip advance ({}s tick); {} signed anchor(s) for source selection",
                    cs::CHAIN_STATE_PROTOCOL,
                    cs::TICK_SECS,
                    anchors.len()
                );
                loop {
                    tokio::select! {
                        event = service.next_event() => {
                            let Some(event) = event else {
                                log::warn!(
                                    "chain-state: notification stream ended — announcements stopped"
                                );
                                break;
                            };
                            match event {
                                NotificationEvent::ValidateInboundSubstream {
                                    result_tx, handshake, ..
                                } => {
                                    // Our handshake is empty; a peer sending a
                                    // large one is not speaking this protocol.
                                    let _ = result_tx.send(if handshake.len() <= 64 {
                                        ValidationResult::Accept
                                    } else {
                                        ValidationResult::Reject
                                    });
                                }
                                NotificationEvent::NotificationStreamOpened { peer, .. } => {
                                    open.insert(peer);
                                    // Announce immediately: this is the whole
                                    // point — no waiting for a checkpoint.
                                    if let Some(local) = crate::service::local_chain_state(&client) {
                                        if let Some(bytes) = cs::encode(&local) {
                                            service.send_sync_notification(&peer, bytes);
                                            announced.insert(peer, local.height);
                                        }
                                        // v2 carries cumulative work for fork choice;
                                        // sent in addition to v1 so 0.3.49 peers keep
                                        // parsing our claim. The number is only sent
                                        // when it was measured on THIS tip — a stale
                                        // one describes a chain we are no longer on
                                        // (2026-11-24, row 194).
                                        let work = crate::fork_choice::work_for_tip(
                                            fork_shared
                                                .lock()
                                                .unwrap()
                                                .our_work_measured
                                                .as_ref()
                                                .map(|(h, hash, w)| (*h, hash.as_str(), *w)),
                                            local.height,
                                            &local.best_hash,
                                        );
                                        if let Some(bytes) =
                                            cs::encode_with_work(&local.clone().with_work(work))
                                        {
                                            service.send_sync_notification(&peer, bytes);
                                        }
                                    }
                                    log::debug!(
                                        "chain-state: substream open with {peer} ({} peer(s))",
                                        open.len()
                                    );
                                }
                                NotificationEvent::NotificationStreamClosed { peer } => {
                                    open.remove(&peer);
                                    announced.remove(&peer);
                                    log_state.forget(&peer.to_string());
                                    decisions.forget(&peer.to_string());
                                    fork_log.remove(&peer.to_string());
                                    {
                                        let mut f = fork_shared.lock().unwrap();
                                        f.pending.remove(&peer.to_string());
                                    }
                                    refresh_forked_marker(&base_for_fork, &fork_shared.lock().unwrap());
                                    // A closed connection's fork verdict is not a
                                    // fact about the next one: the gate re-learns
                                    // it from the next claim.
                                    peer_tips.set_anchor_mismatch(peer, false);
                                    peer_tips.set_accepted_fork(peer, false);
                                }
                                NotificationEvent::NotificationReceived {
                                    peer, notification, ..
                                } => {
                                    let Some(remote) = cs::decode(&notification) else {
                                        log::debug!(
                                            "chain-state: ignored an undecodable claim from {peer}"
                                        );
                                        continue;
                                    };
                                    // Read our own tip fresh: an unreadable tip
                                    // publishes nothing (never a stale fact).
                                    let Some(local) = crate::service::local_chain_state(&client) else {
                                        continue;
                                    };
                                    let verdict = cs::compare(&local, &remote);
                                    peer_tips.set(peer, remote.clone());
                                    // The one fact the numbers cannot carry: does
                                    // this peer's claimed tip exist in OUR chain?
                                    // `None` when the hash will not decode or the
                                    // lookup fails — never evidence.
                                    let held = {
                                        let hex = remote.best_hash.trim_start_matches("0x");
                                        hex::decode(hex).ok().and_then(|bytes| {
                                            <Block as BlockT>::Hash::decode(&mut &bytes[..])
                                                .ok()
                                                .map(|hash| {
                                                    client.header(hash).ok().flatten().is_some()
                                                })
                                        })
                                    };
                                    // Which of the two roles is this peer fit
                                    // for? (no claim above = nothing to say)
                                    let (use_, anchor) = ss::decide_with_tip(
                                        local.height,
                                        &local.genesis,
                                        Some(&remote),
                                        &anchors,
                                        held,
                                    );
                                    // Only a proven contradiction with a signed
                                    // anchor closes the sync link. A peer that is
                                    // merely behind stays askable per #158.
                                    peer_tips.set_anchor_mismatch(peer, use_ == ss::Use::Fork);
                                    // Feed the dial ranking: furthest canonical
                                    // peer first, a fork never as a source.
                                    peer_book.set_progress(
                                        &peer.to_string(),
                                        Some(remote.height),
                                        anchor,
                                    );
                                    let who = peer.to_string();
                                    // ---- heaviest-chain fork choice (2026-11-16) ----
                                    // Pure policy in `crate::fork_choice`; here we
                                    // apply it: request the heavier branch through
                                    // the sync engine's sanctioned fork request, and
                                    // pause sealing while it is pending or refused.
                                    {
                                        use crate::fork_choice as fc;
                                        // The peer announces the work of ITS own
                                        // WORK_WINDOW-block window ending at its tip;
                                        // our cached figure is our window ending at OUR
                                        // tip. Comparing those two is row 334's
                                        // inversion again whenever the tips differ in
                                        // height: measured 2026-12-15 06:20:28 PT —
                                        // `work ours=55241169637 theirs=55316254433 …
                                        // reorg=accepted depth=2` rolled the node back
                                        // onto its own ancestor #472958 and it mined
                                        // nothing for 178 s (cadence gate FAIL). So when
                                        // the peer's tip is at or below ours, measure
                                        // OUR work over the SAME height range
                                        // `[their_height - WORK_WINDOW, their_height)`.
                                        // Equal heights ⇒ identical to the cached per-tip
                                        // window; a taller peer (PeerAhead path) keeps
                                        // the cached figure since we have no block at
                                        // their height.
                                        let work = if remote.work.is_some()
                                            && remote.height <= local.height
                                        {
                                            chain_work_from(
                                                &client,
                                                remote.height,
                                                common_work_base(local.height, remote.height),
                                            )
                                        } else {
                                            fc::work_for_tip(
                                                fork_shared
                                                    .lock()
                                                    .unwrap()
                                                    .our_work_measured
                                                    .as_ref()
                                                    .map(|(h, hash, w)| (*h, hash.as_str(), *w)),
                                                local.height,
                                                &local.best_hash,
                                            )
                                        };
                                        let ours = fc::Tip {
                                            genesis: local.genesis.clone(),
                                            height: local.height,
                                            hash: local.best_hash.clone(),
                                            // Same rule as the announce: a work figure
                                            // that was measured on another tip is not
                                            // evidence about this one.
                                            work,
                                        };
                                        let theirs = fc::Tip {
                                            genesis: remote.genesis.clone(),
                                            height: remote.height,
                                            hash: remote.best_hash.clone(),
                                            work: remote.work,
                                        };
                                        // Row 383 residual: `held` is what tells a
                                        // taller-but-divergent tip from forward sync.
                                        let decision = fc::evaluate_with_hold(&ours, &theirs, held);
                                        // Row 228: an accepted heavier branch makes
                                        // this peer the one source that can give us
                                        // that branch. The download gate and the
                                        // repeat rule both refuse it by default; the
                                        // verdict is what opens them, and nothing
                                        // else does. Any other decision closes it
                                        // again on the same claim.
                                        // Row 228, run 6 (04:28:57): the verdict
                                        // must OUTLIVE this claim. `evaluate` says
                                        // "their tip is heavier"; every later claim
                                        // from the same peer before that branch has
                                        // landed evaluates to Keep (their tip is not
                                        // a block we hold), and clearing on it killed
                                        // the accept before the sync engine's next
                                        // request — B announced its way up our chain
                                        // in the same 30 s. Hold the accept until the
                                        // peer's announced tip is a block we hold
                                        // (branch imported) or the link closes.
                                        let peer_tip_held = parse_block_hash(&remote.best_hash)
                                            .map(|h| client.header(h).ok().flatten().is_some())
                                            .unwrap_or(false);
                                        // Row 388: make the catch-up resumable and
                                        // observable. The moment an accepted heavier
                                        // branch's tip is NOT a block we hold is the
                                        // moment the measured deadlock began; write the
                                        // ANCHOR state (with the O(log n) block locator
                                        // over OUR chain) so a restart resumes instead of
                                        // forgetting, and clear it with one summary line
                                        // once the branch has actually landed.
                                        let was_accepted = peer_tips.accepted_fork(&peer);
                                        if matches!(decision, fc::Decision::Reorg { .. })
                                            && !peer_tip_held
                                        {
                                            let hash_at = |height: u64| {
                                                client
                                                    .hash(height as u32)
                                                    .ok()
                                                    .flatten()
                                                    .map(|h| format!("{h:?}"))
                                            };
                                            match crate::catch_up::note_fork_accepted(
                                                &base_for_fork,
                                                local.height,
                                                &local.best_hash,
                                                &who,
                                                remote.height,
                                                &remote.best_hash,
                                                hash_at,
                                            ) {
                                                Ok(crate::catch_up::AnchorWrite::Recorded {
                                                    attempts,
                                                    locator_hashes,
                                                }) => log::info!(
                                                    "catch-up: ANCHOR state recorded for {who} — our tip #{}, their #{}, {locator_hashes} locator hash(es), attempt {attempts} (row 388)",
                                                    local.height,
                                                    remote.height
                                                ),
                                                Ok(crate::catch_up::AnchorWrite::Dropped {
                                                    attempts,
                                                    locator_hashes,
                                                }) => log::warn!(
                                                    "catch-up: dropped the ANCHOR for {who} after {attempts} identical claims with no import (our tip #{}, their #{}, {locator_hashes} locator hash(es)) — the sync engine continues without it (row 403)",
                                                    local.height,
                                                    remote.height
                                                ),
                                                Err(e) => log::warn!(
                                                    "catch-up: could not record the ANCHOR state 
                                                     in {}: {e} (the sync attempt continues)",
                                                    base_for_fork
                                                        .join(crate::catch_up::CATCH_UP_FILE)
                                                        .display()
                                                ),
                                            }
                                        }
                                        if was_accepted
                                            && peer_tip_held
                                            && crate::catch_up::note_adopted(&base_for_fork)
                                        {
                                            log::info!(
                                                "catch-up: adopted the heavier branch from {who} 
                                                 — its tip #{} is now a block we hold (row 388)",
                                                remote.height
                                            );
                                        }
                                        peer_tips.set_accepted_fork(
                                            peer,
                                            next_accepted_fork(
                                                peer_tips.accepted_fork(&peer),
                                                matches!(decision, fc::Decision::Reorg { .. }),
                                                peer_tip_held,
                                            ),
                                        );
                                        {
                                            // Row 262: a `deep-fork` refusal is held
                                            // until the fork is actually over — see
                                            // `fork_choice::next_pending`. A claim that
                                            // carries no work figure (row 194) says
                                            // nothing about the fork and must not
                                            // release the sealing pause.
                                            let mut f = fork_shared.lock().unwrap();
                                            let next = fc::next_pending(
                                                f.pending.get(&who).copied(),
                                                decision,
                                                peer_tip_held,
                                            );
                                            match next {
                                                Some(reason) => {
                                                    f.pending.insert(who.clone(), reason);
                                                }
                                                None => {
                                                    f.pending.remove(&who);
                                                }
                                            }
                                        }
                                        refresh_forked_marker(
                                            &base_for_fork,
                                            &fork_shared.lock().unwrap(),
                                        );
                                        let key =
                                            (decision.result_slug().to_string(), theirs.work);
                                        if fork_log.get(&who) != Some(&key) {
                                            fork_log.insert(who.clone(), key);
                                            if !matches!(decision, fc::Decision::Keep(_)) {
                                                log::info!(
                                                    "fork-choice: {}",
                                                    fc::line(&ours, &theirs, &who, decision)
                                                );
                                                if let fc::Decision::Reorg { depth } = decision {
                                                    if let Some(hash) =
                                                        parse_block_hash(&remote.best_hash)
                                                    {
                                                        log::info!(
                                                            "fork-choice: requesting heavier branch 
                                                             from {who} at #{} (provable depth {depth})",
                                                            remote.height
                                                        );
                                                        sync.set_sync_fork_request(
                                                            vec![peer],
                                                            hash,
                                                            (remote.height as u32).into(),
                                                        );
                                                        // Row 403: remember what
                                                        // was asked for, so a
                                                        // download that delivers
                                                        // nothing is named instead
                                                        // of inferred.
                                                        fork_shared
                                                            .lock()
                                                            .unwrap()
                                                            .fork_downloads
                                                            .insert(
                                                                who.clone(),
                                                                (
                                                                    format!("{hash:?}"),
                                                                    remote.height,
                                                                    std::time::Instant::now(),
                                                                ),
                                                            );
                                                    } else {
                                                        log::warn!(
                                                            "fork-choice: peer {who} announced more 
                                                             work but its tip hash did not decode; 
                                                             not requesting that branch"
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    // A loud line only when the claim is
                                    // actionable (divergence, wrong network, a
                                    // peer ahead); otherwise the decision line is
                                    // the whole record.
                                    if verdict.is_notable()
                                        && log_state.record(&who, verdict, &remote).is_some()
                                    {
                                        log::warn!(
                                            "{}",
                                            cs::describe(&who, &local, &remote, verdict)
                                        );
                                    }
                                    // The decision line: once per peer per state
                                    // change (2026-11-15 owner requirement).
                                    if decisions
                                        .record(&who, use_, anchor, &remote)
                                        .is_some()
                                    {
                                        let decision = ss::decision_line(
                                            &who,
                                            local.height,
                                            &remote,
                                            use_,
                                            anchor,
                                        );
                                        if use_.is_notable() {
                                            log::warn!("{decision}");
                                        } else {
                                            log::info!("{decision}");
                                        }
                                    }
                                }
                            }
                        }
                        _ = ticker.tick() => {
                            // Row 403: a requested fork download that delivers
                            // nothing is the part of the wedge the log used to be
                            // silent about. Check before the peer/announce early
                            // returns so it fires even when the peer directory
                            // has dropped the peer that promised the branch.
                            {
                                let height = crate::service::local_chain_state(&client)
                                    .map(|l| l.height);
                                if let Some(height) = height {
                                    let lines = {
                                        let mut f = fork_shared.lock().unwrap();
                                        expire_fork_downloads(
                                            &mut f.fork_downloads,
                                            height,
                                            std::time::Instant::now(),
                                        )
                                    };
                                    for line in lines {
                                        log::warn!("{line}");
                                    }
                                }
                            }
                            if open.is_empty() {
                                continue;
                            }
                            let Some(local) = crate::service::local_chain_state(&client) else {
                                continue;
                            };
                            let Some(bytes) = cs::encode(&local) else {
                                continue;
                            };
                            let work = crate::fork_choice::work_for_tip(
                                fork_shared
                                    .lock()
                                    .unwrap()
                                    .our_work_measured
                                    .as_ref()
                                    .map(|(h, hash, w)| (*h, hash.as_str(), *w)),
                                local.height,
                                &local.best_hash,
                            );
                            let mut sent = 0usize;
                            for peer in &open {
                                if !cs::announce_due(
                                    announced.get(peer).copied(),
                                    local.height,
                                ) {
                                    continue;
                                }
                                service.send_sync_notification(peer, bytes.clone());
                                if let Some(v2) = cs::encode_with_work(&local.clone().with_work(work)) {
                                    service.send_sync_notification(peer, v2);
                                }
                                announced.insert(*peer, local.height);
                                sent += 1;
                            }
                            if sent > 0 {
                                log::debug!(
                                    "chain-state: announced #{} to {sent}/{} peer(s)",
                                    local.height,
                                    open.len()
                                );
                            }
                        }
                    }
                }
            });
    }

    if config.offchain_worker.enabled {
        let offchain_workers =
            sc_offchain::OffchainWorkers::new(sc_offchain::OffchainWorkerOptions {
                runtime_api_provider: client.clone(),
                is_validator: config.role.is_authority(),
                keystore: Some(keystore_container.keystore()),
                offchain_db: backend.offchain_storage(),
                transaction_pool: Some(OffchainTransactionPoolFactory::new(
                    transaction_pool.clone(),
                )),
                network_provider: Arc::new(network.clone()),
                enable_http_requests: true,
                custom_extensions: |_| vec![],
            })?;
        task_manager.spawn_handle().spawn(
            "offchain-workers-runner",
            "offchain-worker",
            offchain_workers
                .run(client.clone(), task_manager.spawn_handle())
                .boxed(),
        );
    }

    let role = config.role;
    let prometheus_registry = config.prometheus_registry().cloned();

    let rpc_extensions_builder = {
        let client = client.clone();
        let miner_worker_slot = miner_worker_slot.clone();
        let pool = transaction_pool.clone();
        Box::new(move |_| {
            Ok(crate::rpc::create_full_rpc(
                miner_worker_slot.clone(),
                client.clone(),
                pool.clone(),
            ))
        })
    };

    let _rpc_handlers = sc_service::spawn_tasks(sc_service::SpawnTasksParams {
        network: Arc::new(network.clone()),
        client: client.clone(),
        keystore: keystore_container.keystore(),
        task_manager: &mut task_manager,
        transaction_pool: transaction_pool.clone(),
        rpc_builder: rpc_extensions_builder,
        backend,
        system_rpc_tx,
        tx_handler_controller,
        sync_service: sync_service.clone(),
        config,
        telemetry: telemetry.as_mut(),
        tracing_execute_block: None,
    })?;

    if role.is_authority() {
        let proposer_factory = ProposerFactory::new(
            task_manager.spawn_handle(),
            client.clone(),
            transaction_pool.clone(),
            prometheus_registry.as_ref(),
            telemetry.as_ref().map(|x| x.handle()),
        );

        // Reconstruct the PoW block import for the miner (not Clone, so rebuilt here).
        let block_import = PowBlockImport::new(
            client.clone(),
            client.clone(),
            algorithm.clone(),
            0u32.into(),
            select_chain.clone(),
            create_inherent_data_providers(),
        );

        let (worker, task) = start_mining_worker(
            Box::new(block_import),
            client.clone(),
            select_chain,
            algorithm,
            proposer_factory,
            sync_service.clone(),
            sync_service,
            // The node's payout account goes in the block's PRE-runtime digest, so
            // it's known deterministically at execution time → the block producer
            // is paid (Bitcoin-style coinbase), gated by attestation. Row 400: the
            // payload also carries the lease-support marker, so other nodes can
            // tell a lease-aware holder from a pre-lease one.
            mining_account(keystore_container.keystore().as_ref())
                .map(crate::seal_slot::lease_digest_payload),
            create_inherent_data_providers(),
            Duration::from_secs(2),
            Duration::from_secs(1),
        );

        task_manager
            .spawn_essential_handle()
            .spawn("pow-mining-worker", None, task);

        // Park a clone of the worker in the shared slot so external miners can
        // fetch templates and submit seals over RPC.
        *miner_worker_slot.lock().unwrap() = Some(worker.clone());

        // Wire the seal-producing miner from the SAME predicate that started
        // the proposer above (`miner_should_run(role)`), NOT from the unused
        // `--force-authoring` flag. A plain `gpn-node` — including one launched
        // with `--alice`/`--validator`/a keyring, which set role=Authority but
        // leave force_authoring=false — therefore always gets a miner to seal
        // the blocks its proposer builds.
        if miner_should_run(role) {
            // The node's own wallet is its block-reward payout address (Bitcoin-style).
            let author = mining_account(keystore_container.keystore().as_ref());
            log::info!(
                "⛏  Mining enabled (role={role}): starting seal-producing miner 
                 (no --force-authoring required)"
            );
            // Idle survives a restart: the miner thread still starts (it is what
            // resumes at the deadline) but parks immediately and says so loudly,
            // so "why is my node not sealed for an hour?" is answered in the log.
            let idled = idle_requested();
            if !mining_allowed(role, idled) {
                log::warn!(
                    "⏸  IDLE MODE is in force ({}) — the miner starts PARKED: no nonce search. \
                     The node keeps syncing/peering and will resume mining automatically at the \
                     deadline (or on `gpn_node resume`).",
                    idle_file_path().display()
                );
            }
            spawn_miner(worker, author, base_path.clone(), client.clone());
        }
    }

    Ok(task_manager)
}

pub(crate) type MiningWorker =
    sc_consensus_pow::MiningHandle<Block, GPNPowAlgorithm, Arc<SyncingService<Block>>>;

/// How many nonces the GPU searches per `worker.metadata()` poll. Large enough
/// to find a dev-difficulty solution in one shot, but bounded so we regularly
/// re-check for a newer block build.
const GPU_BATCH: usize = 1 << 20;

/// How long the miner parks (and re-checks the yield flag) while an AI job runs.
/// While the flag is held the miner does **no** nonce search at all (full stop);
/// this is only the poll interval, so mining resumes within this bound once the
/// job signals completion (kept short for a snappy resume).
const GPU_YIELD_SLEEP_MS: u64 = 500;

/// True when the local provider has asked the GPU to yield (an inference job is
/// running). A file flag lets the separate provider process signal us with no IPC:
/// presence of `$GPN_GPU_YIELD` or `~/.gpn/gpu-yield`.
fn gpu_yield_requested() -> bool {
    if let Ok(p) = std::env::var("GPN_GPU_YIELD") {
        return std::path::Path::new(&p).exists();
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&format!("{home}/.gpn/gpu-yield")).exists()
}

// ─────────────────────────────────────────────────────────────────────────────
// Idle mode (the miner half)
// ─────────────────────────────────────────────────────────────────────────────
//
// Idle is the operator's "let me play a game" switch: **mining and AI job
// claiming pause, the node keeps syncing/peering/serving the chain**. The
// supervisor (`gpn_node`) and the providers are separate processes, so the
// contract is a file — `$GPN_IDLE_FILE`, else `~/.gpn/idle.json`, written by the
// GUI / `gpn_node idle` and read here on every miner iteration (the same
// mechanism as the GPU-yield flag above).
//
// Semantics fixed by the file format: `{"until": <unix>, "reason": ...,
// "started": <unix>}`. A file whose `until` is in the past is **expired** — it
// must read as "active", never as "idle forever", so a node that was off past
// the deadline starts mining again.

/// Path of the idle state file (env-aware, matching `gpn_agent::idle`).
fn idle_file_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("GPN_IDLE_FILE") {
        if !p.trim().is_empty() {
            return std::path::PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&home).join(".gpn").join("idle.json")
}

/// Pure deadline test — `until > now` means idle is in force.
///
/// The boundary is inclusive of the deadline: **at** `until` the node is active
/// again ("resume at 18:00" means 18:00 is mining).
pub(crate) fn idle_active(until: Option<u64>, now: u64) -> bool {
    matches!(until, Some(u) if now < u)
}

/// Unix seconds now (0 before the epoch — never panic in a miner loop).
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A missing/corrupt/half-written state file must never park the miner, so any
/// parse problem is treated as "active".
fn read_idle_until(path: &std::path::Path) -> Option<u64> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("until")?.as_u64()
}

/// True while the operator has the node idled.
fn idle_requested() -> bool {
    let path = idle_file_path();
    idle_active(read_idle_until(&path), now_unix())
}

/// Why the miner is parked this iteration (`None` = mine).
///
/// One GPU = one thing at a time: an AI job (yield flag) and an operator idle
/// window both mean "search no nonces", but they are reported separately so the
/// log says which one it is.
fn park_reason() -> Option<&'static str> {
    if idle_requested() {
        Some("idle")
    } else if gpu_yield_requested() {
        Some("ai-job")
    } else {
        None
    }
}

/// The miner's gate: role **and** the runtime idle state.
///
/// [`miner_should_run`] stays a pure role predicate because the miner thread must
/// be spawned even when the node starts idle (that thread is what resumes at the
/// deadline); this is the "may we search nonces right now" question.
pub(crate) fn mining_allowed(role: sc_service::Role, idle: bool) -> bool {
    miner_should_run(role) && !idle
}

/// How long the consensus worker may hand the miner **no template** before we
/// say so out loud.
///
/// `worker.metadata()` is `None` while `sc-consensus-pow` has no fresh proposal
/// for us — normal for a few hundred ms after every import. A *long* spell of it
/// was the one authoring stall the miner loop reported **nothing** about: it just
/// slept 100 ms and retried. That made a 97 s gap unattributable in the journal —
/// no seal line (we were not solving), no park line (we were not idled) and no
/// warning either, so the debug crons could only *infer* a cause (see #52/#54).
/// 30 s is comfortably above a normal inter-block gap at the 15 s target and well
/// below the 60 s+ tail that clients feel.
const TEMPLATE_GAP_WARN_MS: u128 = 30_000;

/// One line to emit about a template gap: `true` = warn (a stall), `false` = info
/// (it recovered).
struct GapLine {
    warn: bool,
    text: String,
}

/// Edge-triggered template-gap tracker: one WARN when the miner has had no work
/// for `TEMPLATE_GAP_WARN_MS`, one INFO when a template arrives again, silent in
/// between (the loop runs many times a second).
struct TemplateGap {
    /// Millisecond timestamp of the first iteration without a template.
    since_ms: Option<u128>,
    warned: bool,
}

impl TemplateGap {
    fn new() -> Self {
        Self {
            since_ms: None,
            warned: false,
        }
    }

    /// Feed one loop iteration.
    ///
    /// `has_template` is `worker.metadata().is_some()`; `now_ms` is milliseconds
    /// since the miner thread started (monotonic, so a backwards wall clock can
    /// never fabricate a gap).
    fn update(&mut self, has_template: bool, now_ms: u128) -> Option<GapLine> {
        if has_template {
            let started = self.since_ms.take()?;
            if !self.warned {
                // A short wait between blocks is normal — say nothing.
                return None;
            }
            self.warned = false;
            let secs = now_ms.saturating_sub(started) as f64 / 1000.0;
            return Some(GapLine {
                warn: false,
                text: format!(
                    "miner: consensus template available again after {secs:.1}s without work"
                ),
            });
        }

        let started = *self.since_ms.get_or_insert(now_ms);
        if self.warned {
            return None;
        }
        let waited = now_ms.saturating_sub(started);
        if waited < TEMPLATE_GAP_WARN_MS {
            return None;
        }
        self.warned = true;
        let secs = waited as f64 / 1000.0;
        Some(GapLine {
            warn: true,
            text: format!(
                "miner has had NO consensus template for {secs:.1}s (not parked, not solving): \
                 the authoring gap is on the proposer/consensus side, not the sealer"
            ),
        })
    }
}

/// How often the sealer says, out loud, that it is still searching while the
/// *same* template stays unsolved.
///
/// Row 218: two network stalls of 153 s and 232 s left **no** line in the
/// journal — no `GPU sealed block`, no park line, no template-gap line, no error.
/// The stop could therefore not be attributed to the GPU, to the consensus
/// worker, or to the submit path, and the incident could only be guessed at.
/// Once the miner has held one template for this long, the silence itself is a
/// bug: every 20 s it prints what it has searched.
const SEAL_HEARTBEAT_MS: u128 = 20_000;

/// A solved template that took longer than this is reported at WARN, because a
/// gap like that is exactly what row 218 says must have a cause in our output.
const SLOW_SOLVE_WARN_MS: u128 = 45_000;

/// Fingerprint of a template's `pre_hash` for change detection.
pub(crate) fn template_fp(pre_hash: &[u8]) -> u128 {
    let mut b = [0u8; 16];
    let n = pre_hash.len().min(16);
    b[..n].copy_from_slice(&pre_hash[..n]);
    u128::from_le_bytes(b)
}

/// Edge-triggered sealer heartbeat.
///
/// Feed it, once per miner iteration, the template currently being searched
/// (`None` = consensus handed us no work) and how many nonce windows have been
/// searched for it. It returns a line to log at most once per `period_ms` for
/// an unsolved template, and one line when that template is finally solved.
/// Nothing is returned for the normal sub-second case, so the log stays quiet.
/// Row 340: a beat below this fraction of the session peak is a collapse.
const RATE_COLLAPSE_RATIO: f64 = 0.25;

/// Row 340, second half: a collapse line that only reports our own rate leaves
/// the operator exactly where the 2026-12-02 event left us — `0.6 Mhash/s,
/// 37.7x below peak` and no way to tell a shared card from a starved host.
/// So when a collapse is logged, ask `nvidia-smi` what the card itself says:
/// its clocks, temperature, power and throttle state, and every other process
/// holding a CUDA context. `None` when the driver cannot be asked (no
/// `nvidia-smi`, AMD, a container without the device), so a platform we cannot
/// probe stays silent instead of printing a guess.
pub(crate) fn gpu_collapse_context(own_pid: u32) -> Option<String> {
    let clients = nvidia_smi_csv(&[
        "--query-compute-apps=pid,process_name,used_memory",
        "--format=csv,noheader",
    ]);
    let clocks = nvidia_smi_csv(&[
        "--query-gpu=clocks.sm,clocks.max.sm,temperature.gpu,power.draw,clocks_throttle_reasons.active",
        "--format=csv,noheader",
    ]);
    if clients.is_none() && clocks.is_none() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(raw) = clocks.as_deref() {
        parts.push(format_clock_state(raw));
    }
    if let Some(raw) = clients.as_deref() {
        parts.push(format!(
            "other CUDA clients: {}",
            format_compute_clients(raw, own_pid)
        ));
    }
    Some(parts.join("; "))
}

/// Row 413: the slow-solve line states the multiple of *this miner's* expected
/// time but not who else is holding the card, so a 449 s solve on a box that is
/// also serving an LLM read as plain bad luck. Appends the same GPU state row
/// 407 puts on a blocked submit. With no readable driver the line is
/// byte-identical to the pre-413 form, so old and new logs grep the same way.
pub(crate) fn with_gpu_context(line: String, gpu: Option<&str>) -> String {
    match gpu {
        Some(ctx) => format!("{line} — GPU: {ctx}"),
        None => line,
    }
}

/// The `seal submit … blocked N ms` line, with the GPU state appended when one
/// could be read. Kept a pure function so the format is testable without a
/// blocked runtime: the no-context form is exactly the line that existed before
/// row 407, so older logs and new ones are greppable the same way.
pub(crate) fn seal_submit_stall_line(
    pre_hash: &str,
    nonce: u64,
    submit_ms: u128,
    ok: bool,
    gpu: Option<&str>,
) -> String {
    let mut line = format!(
        "seal submit for pre_hash={pre_hash} (nonce={nonce}) blocked {submit_ms} ms before returning ok={ok}"
    );
    if let Some(ctx) = gpu {
        line.push_str(" — GPU: ");
        line.push_str(ctx);
    }
    line
}

fn nvidia_smi_csv(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("nvidia-smi")
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Render `--query-compute-apps=pid,process_name,used_memory` output, naming
/// every client that is not this process. Our own pid is called out
/// separately so "no other CUDA clients" can never be confused with "the
/// node itself is using the card, as it should be".
pub(crate) fn format_compute_clients(raw: &str, own_pid: u32) -> String {
    let mut others: Vec<String> = Vec::new();
    let mut own: Option<String> = None;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split(',');
        let pid = fields.next().unwrap_or("").trim();
        let name = fields.next().unwrap_or("").trim();
        let mem = fields.next().unwrap_or("").trim();
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
        if pid == own_pid {
            own = Some(format!("{base} (this node, {mem})"));
        } else {
            others.push(format!("{pid} {base} ({mem})"));
        }
    }
    match (others.is_empty(), own) {
        (true, Some(o)) => format!("none besides {o}"),
        (true, None) => "none".to_string(),
        (false, _) => others.join(", "),
    }
}

/// Render `--query-gpu=clocks.sm,clocks.max.sm,temperature.gpu,power.draw,
/// clocks_throttle_reasons.active` into the one phrase an operator needs:
/// is the card held back by its own power/thermal management, or not?
pub(crate) fn format_clock_state(raw: &str) -> String {
    let f: Vec<&str> = raw
        .lines()
        .next()
        .unwrap_or(raw)
        .split(',')
        .map(str::trim)
        .collect();
    let get = |i: usize| f.get(i).copied().filter(|s| !s.is_empty()).unwrap_or("?");
    let active = get(4);
    let throttle = if active == "0x0000000000000000" || active.eq_ignore_ascii_case("not active") {
        "not throttled".to_string()
    } else {
        format!("throttled ({active})")
    };
    format!(
        "{throttle}, clocks {}/{} MHz, {}C, {}",
        strip_unit(get(0), "MHz"),
        strip_unit(get(1), "MHz"),
        get(2),
        get(3)
    )
}

/// `nvidia-smi --query-gpu=clocks.sm` answers `2730 MHz`, not `2730`, so the
/// formatter's own ` MHz` suffix doubled the unit in every live line
/// (`clocks 2730 MHz/3120 MHz MHz` — row 419). Strip a trailing unit when the
/// driver supplied one; a bare number is unchanged.
fn strip_unit<'a>(value: &'a str, unit: &str) -> &'a str {
    let t = value.trim();
    match t.get(t.len().saturating_sub(unit.len())..) {
        Some(tail) if tail.eq_ignore_ascii_case(unit) => t[..t.len() - unit.len()].trim_end(),
        _ => t,
    }
}
/// ...and one warning per five minutes is enough to make it visible.
const RATE_COLLAPSE_WARN_MS: u128 = 300_000;

pub(crate) struct SealWatch {
    template: Option<u128>,
    since_ms: u128,
    last_beat_ms: u128,
    /// Windows searched at the previous beat, so each beat reports a *measured*
    /// throughput for its own interval rather than repeating a claim.
    last_batches: u64,
    /// The last throughput this sealer actually measured (Mhash/s), kept so a
    /// slow solve can be compared with what its own target implies (row 333
    /// part 2: a duration alone is not attributable — `220 s` means nothing
    /// until it is divided by the expected time for this miner at this target).
    last_mhash_s: f64,
    /// Best throughput this sealer has measured in this session (Mhash/s). A
    /// collapse is only meaningful as a fraction of what the same card did
    /// here minutes ago, so the baseline is this process's own peak, not a
    /// constant (row 340: box 1's card ran 22.6 → 0.6 Mhash/s and nothing
    /// said so, while the chain lost a 183.9 s no-block window).
    peak_mhash_s: f64,
    /// When this sealer last warned about a collapse (`None` = never), so the
    /// first collapse warns immediately and later ones at most every 5 min.
    last_collapse_warn_ms: Option<u128>,
    /// Set while the slot check is handing us no template (a lease flicker,
    /// row 417), so the paused interval is subtracted instead of restarting
    /// the search clock — which silenced a 444 s solve's WARN.
    hidden_since_ms: Option<u128>,
    period_ms: u128,
}

impl SealWatch {
    fn new(period_ms: u128) -> Self {
        Self {
            template: None,
            since_ms: 0,
            last_beat_ms: 0,
            last_batches: 0,
            last_mhash_s: 0.0,
            peak_mhash_s: 0.0,
            last_collapse_warn_ms: None,
            hidden_since_ms: None,
            period_ms,
        }
    }

    /// One miner iteration. `batches` counts nonce windows searched for the
    /// current template (the caller resets it when the template changes).
    fn update(&mut self, template: Option<u128>, now_ms: u128, batches: u64) -> Option<String> {
        let Some(fp) = template else {
            // No template: the `TemplateGap` tracker owns that story, but the
            // search clock must NOT be discarded. The slot check hands a
            // template back a moment later, and measured on this host every
            // such flicker restarted the clock (template 0x3e543296… printed
            // "after 20.1s" six times across one 444 s search) and left the
            // solve with no slow-solve WARN at all (row 417). Remember when
            // the pause began and subtract it when the same template returns.
            if self.template.is_some() && self.hidden_since_ms.is_none() {
                self.hidden_since_ms = Some(now_ms);
            }
            return None;
        };
        if self.template != Some(fp) {
            self.template = Some(fp);
            self.since_ms = now_ms;
            self.last_beat_ms = now_ms;
            self.last_batches = batches;
            self.hidden_since_ms = None;
            return None;
        }
        if let Some(hidden_at) = self.hidden_since_ms.take() {
            self.since_ms = self
                .since_ms
                .saturating_add(now_ms.saturating_sub(hidden_at));
        }
        if now_ms.saturating_sub(self.last_beat_ms) < self.period_ms {
            return None;
        }
        let win_ms = now_ms.saturating_sub(self.last_beat_ms);
        let win_secs = win_ms as f64 / 1000.0;
        let delta = batches.saturating_sub(self.last_batches);
        self.last_beat_ms = now_ms;
        self.last_batches = batches;
        let secs = now_ms.saturating_sub(self.since_ms) as f64 / 1000.0;
        // Row 333 (2026-12-01): the old line asserted "GPU healthy" as a literal —
        // it named a health check the sealer never performs, so a GPU that stopped
        // returning batches printed the same words as a healthy one. Report what
        // was actually measured for this interval instead: the batch rate, and a
        // distinct line when the sealer got nothing back at all.
        if delta == 0 {
            return Some(format!(
                "sealer: still searching template 0x{fp:032x} after {secs:.1}s \
                 ({batches} nonce window(s) searched, NO batch returned in the last \
                 {win_secs:.1}s — the GPU is not completing work)"
            ));
        }
        let mhash_s = (delta as f64 * GPU_BATCH as f64) / win_secs / 1e6;
        self.last_mhash_s = mhash_s;
        if mhash_s > self.peak_mhash_s {
            self.peak_mhash_s = mhash_s;
        }
        // Row 340: report a card that is still completing batches but at a
        // fraction of its own rate. Silent slowdowns are the expensive ones —
        // the sealer keeps printing, the chain just stops producing blocks.
        if self.peak_mhash_s >= 1.0
            && mhash_s < self.peak_mhash_s * RATE_COLLAPSE_RATIO
            && self
                .last_collapse_warn_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= RATE_COLLAPSE_WARN_MS)
        {
            self.last_collapse_warn_ms = Some(now_ms);
            let ratio = self.peak_mhash_s / mhash_s.max(0.001);
            return Some(format!(
                "sealer: throughput collapsed — {mhash_s:.1} Mhash/s over the last \
                 {win_secs:.1}s, {ratio:.1}x below this session's {:.1} Mhash/s peak; \
                 the card is being shared or throttled and the chain's block rate \
                 falls with it (row 340)",
                self.peak_mhash_s
            ));
        }
        Some(format!(
            "sealer: still searching template 0x{fp:032x} after {secs:.1}s \
             ({batches} nonce window(s) searched, {mhash_s:.1} Mhash/s measured over the \
             last {win_secs:.1}s, no seal yet)"
        ))
    }

    /// Record that a solution was found for `template`. Returns a WARN-level
    /// line when the search took longer than `SLOW_SOLVE_WARN_MS` (row 218:
    /// a gap that long must be attributable from our own output).
    ///
    /// Row 426: this does NOT clear the template. A seal can be found and then
    /// discarded (superseded, isolated, forked) while the searcher stays on the
    /// same template — measured 2026-12-15 07:44–07:47 PT on `openclawassist`:
    /// 19 discarded seals, and each one reset the search clock, so eight beats
    /// all said "after 20.1s" while 1204 windows were searched, the slow-solve
    /// WARN never fired, and the rate read 7.7 Mhash/s against a real 6.0.
    /// Call [`SealWatch::finished`] only when a seal was actually accepted.
    /// The mean time this miner needs to find a nonce at `target`, from the
    /// throughput it measured for itself. `None` when either side is unknown,
    /// so the line never invents a multiple.
    fn expected_secs_at(&self, target: U256) -> Option<f64> {
        if target.is_zero() || self.last_mhash_s <= 0.0 {
            return None;
        }
        // Expected tries = 2^256 / target (the target is a threshold, not a
        // difficulty; see `initial_target`). At this rate that is the mean
        // solve time for ONE miner — the fleet mean block interval is a
        // different number and using it is what made row 333's "13.7x" wrong.
        let tries = (U256::MAX / target).as_u128() as f64;
        let secs = tries / (self.last_mhash_s * 1e6);
        (secs > 0.0).then_some(secs)
    }

    fn solved(
        &mut self,
        template: Option<u128>,
        now_ms: u128,
        target: Option<U256>,
        batches: u64,
    ) -> Option<String> {
        let fp = template?;
        let looked = self.template == Some(fp);
        let secs = now_ms.saturating_sub(self.since_ms) as f64 / 1000.0;
        if !looked || now_ms.saturating_sub(self.since_ms) < SLOW_SOLVE_WARN_MS {
            return None;
        }
        // Row 418: a 444 s solve consumed 2748 one-Mi-nonce windows, ~23x the
        // ~117 windows this target expects — a figure the tail of a memoryless
        // search cannot reach (P ~ 1e-10), so the work itself, not the tail,
        // has to be explained. State the window count against the count the
        // target implies, in the same line: the next occurrence is then
        // attributable from the log alone, without a reboot onto a new build.
        let expected_windows = target.map(|t| {
            if t.is_zero() {
                0.0
            } else {
                (U256::MAX / t).as_u128() as f64 / GPU_BATCH as f64
            }
        });
        let context = match target.and_then(|t| self.expected_secs_at(t)) {
            Some(expected) => format!(
                " ({:.1}x the {:.1}s this target expects at {:.1} Mhash/s measured; \
                 {batches} nonce window(s) vs the {:.0} this target expects)",
                secs / expected,
                expected,
                self.last_mhash_s,
                expected_windows.unwrap_or(0.0)
            ),
            None => format!(" ({batches} nonce window(s) searched)"),
        };
        Some(format!(
            "sealer: slow solve — template 0x{fp:032x} took {secs:.1}s to find a nonce{context}"
        ))
    }

    /// The seal for this template was accepted and submitted (row 426): the
    /// search is over, so the next one starts a fresh clock. Called on the
    /// success path only — a discarded seal keeps the clock running.
    fn finished(&mut self) {
        self.template = None;
        self.hidden_since_ms = None;
    }
}

/// Emit a [`GapLine`] at the level it asks for.
fn log_gap_line(line: GapLine) {
    if line.warn {
        log::warn!("{}", line.text);
    } else {
        log::info!("{}", line.text);
    }
}

/// Emits one log line per parking transition (never one per 500 ms poll).
struct ParkLog {
    state: Option<&'static str>,
}

impl ParkLog {
    fn new() -> Self {
        Self { state: None }
    }

    /// Returns the line to log for this transition, if any.
    fn update(&mut self, reason: Option<&'static str>) -> Option<String> {
        if reason == self.state {
            return None;
        }
        let previous = self.state;
        self.state = reason;
        Some(match (previous, reason) {
            (Some("idle"), None) => "idle ended, resuming mining".to_string(),
            (Some("idle"), Some(_)) => {
                "idle ended, resuming — the GPU goes to an ai-job first".to_string()
            }
            (_, Some("idle")) => "\u{23f8}  idle mode: miner parked (no nonce search); the node keeps syncing, peering and serving the chain".to_string(),
            (_, Some("ai-job")) => "miner parked: GPU yielded to an AI job".to_string(),
            (_, None) => "miner resuming: GPU is free again".to_string(),
            (_, Some(_)) => "miner parked: GPU unavailable".to_string(),
        })
    }
}

// ---------- row 337: the miner reports which backend it actually runs ----------

/// The CPU fallback is stated on a timer, not once at boot (row 337): an
/// operator reading a log hours later must still see the box is on CPU.
const CPU_FALLBACK_WARN_SECS: u64 = 1800;
/// How often a persistently failing GPU seam reports itself (row 337).
const GPU_ERROR_REPEAT_SECS: u64 = 120;

/// The two NVIDIA driver versions a box is running: the **loaded kernel
/// module** (from `/proc/driver/nvidia/version`) and the **userspace clients**
/// (from the installed `libnvidia-*.so.<ver>` libraries). They diverge whenever
/// a package upgrade lands without a module reload — the failure behind row 337.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NvidiaVersions {
    pub kernel: Option<String>,
    pub userspace: Option<String>,
}

impl NvidiaVersions {
    /// `Some((kernel, userspace))` only when both are known AND differ. An
    /// unknown side is not a mismatch — it is an unknown, and saying otherwise
    /// would put a version pair in a log line that nobody measured.
    pub fn mismatch(&self) -> Option<(&str, &str)> {
        match (&self.kernel, &self.userspace) {
            (Some(k), Some(u)) if k != u => Some((k.as_str(), u.as_str())),
            _ => None,
        }
    }
}

/// `580.178.04` — three dot-separated numeric components, nothing else.
pub fn is_driver_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Pull the loaded module's version out of `/proc/driver/nvidia/version`:
/// `NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.178.04  Wed Nov 12 …`
pub fn parse_nvrm_kernel(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.contains("Kernel Module"))?;
    let after = line.split("Kernel Module").nth(1)?;
    after
        .split_whitespace()
        .next()
        .filter(|v| is_driver_version(v))
        .map(str::to_string)
}

/// The userspace driver version from installed library names:
/// `libnvidia-compute.so.580.196.07`, `libnvidia-glcore.so.580.196.07`.
/// Newest wins when several are present (an upgrade leaves the old one too).
pub fn parse_userspace_driver(names: &[&str]) -> Option<String> {
    let mut found: Vec<String> = names
        .iter()
        .filter_map(|n| {
            let file = n.rsplit('/').next()?;
            if !file.starts_with("libnvidia-") {
                return None;
            }
            let v = file.split(".so.").nth(1)?;
            is_driver_version(v).then(|| v.to_string())
        })
        .collect();
    found.sort_by_key(|v| {
        let mut nums = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (nums.next(), nums.next(), nums.next())
    });
    found.pop()
}

#[cfg(target_os = "linux")]
fn live_nvidia_versions() -> NvidiaVersions {
    let kernel = std::fs::read_to_string("/proc/driver/nvidia/version")
        .ok()
        .and_then(|t| parse_nvrm_kernel(&t));
    let mut names: Vec<String> = Vec::new();
    for dir in ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib"] {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in rd.flatten() {
            if let Some(n) = e.file_name().to_str() {
                if n.starts_with("libnvidia-") && n.contains(".so.") {
                    names.push(n.to_string());
                }
            }
        }
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    NvidiaVersions {
        kernel,
        userspace: parse_userspace_driver(&refs),
    }
}

#[cfg(not(target_os = "linux"))]
fn live_nvidia_versions() -> NvidiaVersions {
    NvidiaVersions::default()
}

/// Is an NVIDIA display device physically present? Answer from PCI, not from
/// the driver: the whole point of row 337 is that the card can be there while
/// its backend is unusable.
#[cfg(target_os = "linux")]
fn gpu_present() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/bus/pci/devices") else {
        return false;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(vendor) = std::fs::read_to_string(p.join("vendor")) else {
            continue;
        };
        if !vendor.trim().eq_ignore_ascii_case("0x10de") {
            continue;
        }
        if let Ok(class) = std::fs::read_to_string(p.join("class")) {
            if class.trim().starts_with("0x03") {
                return true;
            }
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn gpu_present() -> bool {
    false
}

/// One line per ranked re-dial pass.
///
/// The last count is the **connected peer set**, never the number of dials this
/// pass issued. The old wording printed `plan.dial.len()/max_peers slot(s)
/// filled`, so a pass that dialled three addresses and connected nothing logged
/// `3/8 slot(s) filled` while the peer heartbeat two lines later said
/// `Idle (0 peers)` — measured 2026-12-02 01:52:13Z on 0.3.90, after which the
/// node sat peerless for 73 s with `block sealing is PAUSED`.
fn peer_priority_dial_line(
    dialled: usize,
    planned: usize,
    reserved: usize,
    skipped: usize,
    connected: usize,
    max_peers: usize,
) -> String {
    format!(
        "peer-priority: dialled {dialled}/{planned} ranked peer(s) — {reserved} reserved, \
         {} on-chain/unknown, {skipped} with no slot this round; \
         {connected}/{max_peers} peer slot(s) connected now",
        planned - reserved
    )
}

/// One record of what the miner is doing and why — the same JSON the dashboard
/// and the incident alarm read, so all three see the node's own words.
pub fn miner_backend_json(
    backend: &str,
    gpu_present: bool,
    cause: &str,
    nv: &NvidiaVersions,
    detail: &str,
    at: u64,
) -> String {
    serde_json::json!({
        "backend": backend,
        "gpu_present": gpu_present,
        "cause": cause,
        "kernel_driver": nv.kernel,
        "userspace_driver": nv.userspace,
        "detail": detail,
        "at": at,
        "version": env!("CARGO_PKG_VERSION"),
    })
    .to_string()
}

/// Write the record next to the node's other state. Staged then renamed, so a
/// reader never sees half a file.
fn write_miner_backend(base: &std::path::Path, json: &str) {
    let _ = std::fs::create_dir_all(base);
    let tmp = base.join(".miner-backend.json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, base.join("miner-backend.json"));
    }
}

/// Which cause does an unusable GPU backend have — asked once, so boot and the
/// timer never disagree.
pub fn classify_backend_failure(gpu: bool, nv: &NvidiaVersions) -> (&'static str, String) {
    if let Some((k, u)) = nv.mismatch() {
        return (
            "driver_module_mismatch",
            format!(
                "GPU present but the loaded NVIDIA module ({k}) does not match the \
                 userspace driver ({u}) — NVRM API mismatch (an upgrade landed without a \
                 module reload)"
            ),
        );
    }
    if gpu {
        (
            "gpu_backend_failed",
            "GPU present but no OpenCL platform could be initialised".to_string(),
        )
    } else {
        (
            "no_gpu",
            "no NVIDIA display device on the PCI bus — CPU mining is expected".to_string(),
        )
    }
}

/// The repeatable CPU-fallback warning. Reads the record so the line names the
/// same cause the boot line gave; a missing record still produces a line, marked
/// unknown rather than guessed.
pub fn cpu_fallback_line(base: &std::path::Path, mins: u64) -> String {
    let path = base.join("miner-backend.json");
    let rec = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let cause = rec
        .as_ref()
        .and_then(|r| r.get("cause"))
        .and_then(|c| c.as_str())
        .unwrap_or("unknown");
    let pair = match (
        rec.as_ref()
            .and_then(|r| r.get("kernel_driver"))
            .and_then(|v| v.as_str()),
        rec.as_ref()
            .and_then(|r| r.get("userspace_driver"))
            .and_then(|v| v.as_str()),
    ) {
        (Some(k), Some(u)) if k != u => format!("kernel {k} vs userspace {u}; "),
        _ => String::new(),
    };
    format!(
        "CPU light-cache miner still online after {mins} min ({cause}: {pair}no GPU backend) \
         — this box is sealing at CPU speed"
    )
}

/// Spawn a dedicated miner thread: poll `worker.metadata()`, run real Ethash
/// mining to find a valid nonce + mix_hash, then submit the seal. Runs on its
/// own OS thread because the submit future holds a non-`Send` mutex guard
/// across an await.
///
/// Tries the **GPU OpenCL miner first** (full dataset on the GPU). If no
/// OpenCL GPU is available, falls back to the light-cache CPU miner so the
/// node still produces blocks on machines without a GPU.
fn spawn_miner(
    worker: MiningWorker,
    author: Option<[u8; 32]>,
    base_path: std::path::PathBuf,
    client: Arc<FullClient>,
) {
    log::info!(
        "⛏  miner start: probing GPU (device 0); author={} — will seal every block the proposer builds",
        match author {
            Some(_) => "set",
            None => "none (runtime BlockRewardBeneficiary fallback)",
        }
    );
    let gpu = gpu_present();
    let nv = live_nvidia_versions();
    match EthashGpuMiner::new(0) {
        Ok(_) => {
            write_miner_backend(
                &base_path,
                &miner_backend_json(
                    "opencl",
                    gpu,
                    "ok",
                    &nv,
                    "OpenCL device 0 initialised",
                    now_unix(),
                ),
            );
            spawn_gpu_miner(worker, author, base_path, client)
        }
        Err(e) => {
            let (cause, detail) = classify_backend_failure(gpu, &nv);
            write_miner_backend(
                &base_path,
                &miner_backend_json("cpu", gpu, cause, &nv, &detail, now_unix()),
            );
            // Row 337: the alarm has to read these two lines. Name the version
            // pair only when the pair is what is wrong.
            if let Some((k, u)) = nv.mismatch() {
                log::warn!(
                    "GPU present but the NVIDIA driver is split: loaded kernel module {k}, \
                     userspace {u} — NVRM API mismatch. Falling back to CPU light-cache miner"
                );
            } else {
                log::warn!("GPU backend unusable: {detail}");
            }
            log::warn!("GPU miner unavailable ({e}); falling back to CPU light-cache miner");
            spawn_cpu_miner(worker, author, base_path, client);
        }
    }
}

/// Row 389: the author stamped into a block's pre-runtime digest, and (row 400)
/// whether that author's node honours the lease. The parsing lives in
/// `seal_slot` so it is unit-tested; both values come from one digest item.
fn header_lease_view(header: &<Block as BlockT>::Header) -> (Option<[u8; 32]>, Option<bool>) {
    crate::seal_slot::lease_view_from_digests(
        header
            .digest()
            .logs()
            .iter()
            .filter_map(|d| d.as_pre_runtime()),
    )
}

/// The `Timestamp::Now` value at one block, in seconds. The timestamp is a
/// runtime value (an inherent), not a header field, so it is read from storage.
fn block_timestamp_secs(client: &FullClient, hash: <Block as BlockT>::Hash) -> Option<u64> {
    let mut key = Vec::with_capacity(32);
    key.extend_from_slice(&twox_128(b"Timestamp"));
    key.extend_from_slice(&twox_128(b"Now"));
    let data = client.storage(hash, &StorageKey(key)).ok().flatten()?;
    let ms = u64::decode(&mut &data.0[..]).ok()?;
    Some(ms / 1000)
}

/// Row 389 — may this node seal the height on top of `parent`?
///
/// Reads the parent header's author (the lease holder) and its timestamp. Both
/// nodes read the same header, so they agree on the holder with no handshake.
/// A read failure, or a parent with no author digest, answers **yes** — a chain
/// must never halt because a local read failed; the gate only refuses a height
/// that is provably under a live lease held by another authority.
fn seal_right_here(
    client: &FullClient,
    me: Option<[u8; 32]>,
    parent: <Block as BlockT>::Hash,
    last_log: &mut Option<std::time::Instant>,
) -> bool {
    use crate::seal_slot;

    // Escape hatch, for an operator who needs the old "everyone may seal"
    // behaviour (e.g. while a fleet is mid-handover): `GPN_SEAL_LEASE=0`.
    if std::env::var("GPN_SEAL_LEASE").is_ok_and(|v| v == "0") {
        return true;
    }

    // 2026-12-07 field defect: this used to receive the caller's
    // `metadata.pre_hash` as the parent. That value is the hash of the block
    // being *proposed* (it is the pre-image the miner hashes), so
    // `header(pre_hash)` never resolved, the gate answered `Open`, and every
    // authority kept sealing every height — the lease never held in the field
    // (measured: authors 664c/f063/8afd alternating block by block after both
    // nodes ran 0.3.100). `MiningMetadata` carries the real parent as
    // `best_hash`; the call sites pass that.
    let Ok(Some(header)) = client.header(parent) else {
        return true;
    };
    let height = u64::from(*header.number()) + 1;
    let (parent_author, holder_supports_lease) = header_lease_view(&header);
    let age = block_timestamp_secs(client, parent)
        .map(|t| now_unix().saturating_sub(t))
        .unwrap_or(0);

    // Row 396: a lease held by a node that is alive but crawling (or that has no
    // lease code) never trips the 900 s silence window, so the chain runs at that
    // node's pace. Measure the recent rate and let the deterministic successor
    // take the lease.
    let recent_per_hour = recent_block_rate_per_hour(client, parent, 10);
    // Row 400: `holder_supports_lease` is read off the parent's own digest
    // (`gpnlease` marker after the author) instead of the hard-coded `None` that
    // made `HolderWithoutLease` unreachable. A pre-lease holder stamps a bare
    // 32-byte author, so the deterministic successor can take a lease that would
    // otherwise only be broken by the 60 blocks/hour floor — a floor a 110/h
    // holder never trips.
    let right = seal_slot::decide_with(
        me,
        parent_author,
        age,
        recent_per_hour,
        holder_supports_lease,
    );
    if right.may_seal() {
        return true;
    }
    let line = format!(
        "[slot] height {height}: {}",
        right.hold_reason().unwrap_or_default()
    );
    let due = last_log.is_none_or(|t: std::time::Instant| t.elapsed().as_secs() >= 60);
    if due {
        *last_log = Some(std::time::Instant::now());
        log::info!("{line}");
    } else {
        log::debug!("{line}");
    }
    false
}

/// Row 398 — what the sealer heartbeat is allowed to see for this height.
///
/// A node that is deferring to another author's lease searches **no** nonces, so
/// feeding its template to [`SealWatch`] produced the exact line that sent an
/// operator hunting a broken GPU (`NO batch returned in the last 20.0s — the GPU
/// is not completing work`) while `nvidia-smi` read 0 % / 210 MHz on a card that
/// was simply never asked to hash. The heartbeat only ever sees a template when
/// this node may seal the height; the lease refusal is already logged by
/// `seal_right_here` as `[slot] … not sealing this height`.
fn watch_template_for(may_seal_here: bool, fp: Option<u128>) -> Option<u128> {
    if may_seal_here {
        fp
    } else {
        None
    }
}

/// Blocks per hour over the last `n` parents, or `None` when the walk fails.
///
/// Row 396: the takeover decision needs a rate, not a single age — a holder
/// producing one block every two minutes resets the silence timer forever.
fn recent_block_rate_per_hour(
    client: &FullClient,
    parent: <Block as BlockT>::Hash,
    n: usize,
) -> Option<u32> {
    let mut hash = parent;
    let mut newest: Option<u64> = None;
    let mut oldest: Option<u64> = None;
    for i in 0..=n {
        let header = client.header(hash).ok().flatten()?;
        let t = block_timestamp_secs(client, hash)?;
        if i == 0 {
            newest = Some(t);
        }
        oldest = Some(t);
        if i == n {
            break;
        }
        hash = *header.parent_hash();
    }
    let span = newest?.saturating_sub(oldest?);
    if span == 0 {
        return None;
    }
    Some(((n as u64).saturating_mul(3600) / span).min(u32::MAX as u64) as u32)
}

/// Append the miner's account to a legacy (40-byte) seal so the runtime can
/// credit the block producer. No-op if the seal already carries it or no author
/// is known.
fn seal_with_author(mut seal: Vec<u8>, author: Option<[u8; 32]>) -> Vec<u8> {
    if let Some(a) = author {
        if seal.len() == SEAL_MIN_LEN {
            seal.extend_from_slice(&a);
        }
    }
    seal
}

/// The node's own mining payout account: `GPN_MINER_ACCOUNT` (0x-hex) if set,
/// else the first sr25519 key in its keystore. `None` → the runtime falls back to
/// the configured `BlockRewardBeneficiary`.
fn mining_account(keystore: &dyn sp_keystore::Keystore) -> Option<[u8; 32]> {
    if let Ok(h) = std::env::var("GPN_MINER_ACCOUNT") {
        if let Ok(b) = hex::decode(h.trim_start_matches("0x")) {
            if let Ok(a) = <[u8; 32]>::try_from(b.as_slice()) {
                return Some(a);
            }
        }
    }
    for id in [*b"aura", *b"gran", *b"babe", *b"gpu!", *b"acco", *b"imol"] {
        if let Some(p) =
            sp_keystore::Keystore::sr25519_public_keys(keystore, sp_core::crypto::KeyTypeId(id))
                .first()
        {
            return Some(p.0);
        }
    }
    None
}

/// GPU miner: build the full Ethash dataset on the GPU once, then loop over
/// `worker.metadata()` and search nonce batches in parallel on the GPU.
/// The node's `verify_seal` recomputes with `hashimoto_light`, so the GPU's
/// full-DAG solution is accepted as long as mix + result match (they do — the
/// miner self-validates against the `ethash` crate reference).
fn spawn_gpu_miner(
    worker: MiningWorker,
    author: Option<[u8; 32]>,
    base_path: std::path::PathBuf,
    client: Arc<FullClient>,
) {
    std::thread::Builder::new()
        .name("gpn-gpu-miner".into())
        .spawn(move || {
            let miner = match EthashGpuMiner::new(0) {
                Ok(m) => m,
                Err(e) => {
                    // Never leave the proposer without a miner: fall back to CPU.
                    // Row 337: the record must say the GPU path failed, not that
                    // this box has no card.
                    let nv = live_nvidia_versions();
                    let (cause, detail) = classify_backend_failure(gpu_present(), &nv);
                    write_miner_backend(
                        &base_path,
                        &miner_backend_json("cpu", gpu_present(), cause, &nv, &detail, now_unix()),
                    );
                    log::error!("GPU miner init failed: {e}; falling back to CPU light-cache miner");
                    spawn_cpu_miner(worker, author, base_path.clone(), client);
                    return;
                }
            };
            log::info!("GPU Ethash miner online: {}", miner.device_name());

            // Build the epoch-0 light cache + full DAG on the GPU.
            let seed = ethash::get_seedhash(DEV_EPOCH);
            let cache_size = ethash::get_cache_size(DEV_EPOCH);
            let full_size = ethash::get_full_size(DEV_EPOCH);
            let mut cache = vec![0u8; cache_size];
            ethash::make_cache(&mut cache, seed);
            let dag = match miner.build_dag(&cache, full_size) {
                Ok(d) => d,
                Err(e) => {
                    // e.g. OpenCL OOM when the GPU is busy with an inference job:
                    // keep producing blocks via the CPU miner rather than idling.
                    let nv = live_nvidia_versions();
                    write_miner_backend(
                        &base_path,
                        &miner_backend_json(
                            "cpu",
                            gpu_present(),
                            "gpu_dag_failed",
                            &nv,
                            &format!("GPU device initialised but its DAG build failed: {e}"),
                            now_unix(),
                        ),
                    );
                    log::error!(
                        "GPU DAG build failed: {e}; falling back to CPU light-cache miner"
                    );
                    spawn_cpu_miner(worker, author, base_path.clone(), client);
                    return;
                }
            };

            let mut last_pre_hash: Option<<Block as BlockT>::Hash> = None;
            let mut nonce: u64 = 0;
            // Row 389: rate limit for the "[slot] not our height" line.
            let mut slot_log: Option<std::time::Instant> = None;
            let mut park = ParkLog::new();
            let started_at = std::time::Instant::now();
            let mut gap = TemplateGap::new();
            // Row 218: never let a long search be silent.
            let mut watch = SealWatch::new(SEAL_HEARTBEAT_MS);
            let mut batches: u64 = 0;
            let mut watch_fp: Option<u128> = None;
            // Row 337: a GPU that keeps erroring is a different failure from one
            // that never initialised — report it, repeatedly, with the backend
            // record saying so.
            let mut gpu_err_since: Option<std::time::Instant> = None;
            let mut gpu_err_last_report: Option<std::time::Instant> = None;
            loop {
                // Full stop when the GPU belongs to something else: an AI job
                // (the provider holds the yield flag) or an operator idle window
                // (idle.json — mining AND job claiming paused, the node still
                // syncs/peers/serves). No nonce search in either case; the thread
                // stays alive and parked, so resume is immediate with no
                // process/thread restart. One GPU = one thing at a time.
                let reason = park_reason();
                if let Some(line) = park.update(reason) {
                    log::info!("{line}");
                }
                if reason.is_some() {
                    std::thread::sleep(Duration::from_millis(GPU_YIELD_SLEEP_MS));
                    continue;
                }
                // Attribute a long absence of work instead of leaving it silent.
                let metadata = worker.metadata();
                // Attribute a long *search* the same way: one INFO line every
                // SEAL_HEARTBEAT_MS while one template stays unsolved, so a
                // 2.5-minute stop can never again be invisible (row 218).
                //
                // Row 398: but decide the slot FIRST. When this node is deferring
                // to another author's lease it is not hashing at all, and the
                // heartbeat must stay silent — a card that was never asked to work
                // is not a card that failed to complete work.
                let raw_fp = metadata.as_ref().map(|m| template_fp(m.pre_hash.as_ref()));
                let may_seal_here = match (&metadata, raw_fp.is_some()) {
                    (Some(m), true) => {
                        seal_right_here(&client, author, m.best_hash, &mut slot_log)
                    }
                    _ => true,
                };
                let fp = watch_template_for(may_seal_here, raw_fp);
                if fp != watch_fp {
                    watch_fp = fp;
                    batches = 0;
                }
                // Row 426: sample the clock AFTER the slot check's RPC. The stamp
                // taken before it excluded that call from every beat window, so a
                // 25.7 s wall interval printed as 20.1 s and 151 windows read as
                // 7.7 Mhash/s against the 6.0 they were.
                let now_ms = started_at.elapsed().as_millis();
                if let Some(line) = gap.update(metadata.is_some(), now_ms) {
                    log_gap_line(line);
                }
                if let Some(line) = watch.update(fp, now_ms, batches) {
                    if line.contains("throughput collapsed") {
                        // Row 340 part 2: name what else is on the card. A card
                        // that is not throttled and has no other CUDA client is
                        // being starved by the host, not shared — the one
                        // distinction that took a 13-minute box-1 investigation
                        // to rule out by hand.
                        match gpu_collapse_context(std::process::id()) {
                            Some(ctx) => log::warn!("{line} — GPU: {ctx}"),
                            None => log::warn!("{line}"),
                        }
                    } else {
                        log::info!("{line}");
                    }
                }
                if let Some(metadata) = metadata {
                    let pre_hash = metadata.pre_hash;
                    let target = metadata.difficulty;

                    // Row 389: only the height's leader may seal it. Checked
                    // above, before any nonce is searched, so a node that does
                    // not own the slot spends no GPU work on it. The parent is
                    // `metadata.best_hash` — `pre_hash` is the hash of the
                    // block being proposed, not its parent.
                    if !may_seal_here {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        continue;
                    }

                    // On a new block build, restart the nonce window.
                    if Some(pre_hash) != last_pre_hash {
                        nonce = 0;
                        last_pre_hash = Some(pre_hash);
                    }

                    let header: [u8; 32] = pre_hash.as_ref().try_into().expect("hash is 32 bytes");
                    let seal_fp = template_fp(pre_hash.as_ref());
                    // The pallet stores a *target* (hash < target = valid).
                    // GPU kernel compares little-endian, matching U256::to_little_endian.
                    let target_le: [u8; 32] = target.to_little_endian();

                    match miner.mine_batch(&dag, &header, &target_le, nonce, GPU_BATCH) {
                        Ok(Some(seal)) => {
                            let sealing_nonce = seal.nonce;
                            // Row 426: a seal that is going to be discarded is not the
                            // end of the search. Record it in the watchdog only when it
                            // is actually submitted (below), so a discarded seal neither
                            // restarts the search clock nor silences the slow-solve WARN,
                            // and the nonce keeps advancing instead of re-searching the
                            // windows that already produced this seal.
                            //
                            // Another authority may have imported a block on this same
                            // parent while we were solving. `submit()` verifies the seal
                            // against the *current* template's `pre_hash`, so a solution
                            // that lost that race comes back as "seal is invalid" — an
                            // alarming message for a perfectly healthy miner (three debug
                            // crons mis-attributed ~42 s block gaps to it). Drop the
                            // doomed submission and re-read the template instead.
                            if !seal_still_wanted(&pre_hash, worker.metadata().as_ref().map(|m| &m.pre_hash)) {
                                log::debug!(
                                    "superseded while solving (pre_hash={pre_hash:?}, nonce={sealing_nonce}); restarting on the current template"
                                );
                                nonce = nonce.wrapping_add(GPU_BATCH as u64);
                                continue;
                            }
                            // Owner decision 2026-11-09: never extend a chain we
                            // cannot see the network on. The peer-watch task writes
                            // <base-path>/gpn-isolated when connected peers hit 0;
                            // dropping the seal keeps the work spent (the DAG stays
                            // warm) without publishing a block into a private fork.
                            if base_path.join("gpn-isolated").exists() {
                                log::debug!("isolated (0 peers): not submitting this seal");
                                nonce = nonce.wrapping_add(GPU_BATCH as u64);
                                std::thread::sleep(std::time::Duration::from_secs(5));
                                continue;
                            }
                            // Heaviest-chain rule (2026-11-16): a node must
                            // never extend a branch it knows is losing. While a
                            // heavier canonical chain is pending or refused as
                            // too deep, `gpn-forked` exists and the seal is
                            // dropped after a short pause and re-read.
                            if base_path.join(FORKED_MARKER).exists() {
                                log::debug!(
                                    "forked (heavier chain known, not applied): not submitting this seal"
                                );
                                nonce = nonce.wrapping_add(GPU_BATCH as u64);
                                std::thread::sleep(std::time::Duration::from_secs(5));
                                continue;
                            }
                            if let Some(line) =
                                watch.solved(
                                    Some(seal_fp),
                                    started_at.elapsed().as_millis(),
                                    Some(target),
                                    batches,
                                )
                            {
                                // Row 413: name the other client holding the card
                                // when the driver can be asked (ollama, ComfyUI, a
                                // second miner), so a slow solve is attributable.
                                let line = with_gpu_context(
                                    line,
                                    gpu_collapse_context(std::process::id()).as_deref(),
                                );
                                log::warn!("{line}");
                            }
                            let seal_bytes = seal_with_author(seal.to_seal_bytes(), author);
                            // Row 218's second silence candidate: the seal exists but
                            // `submit` waits on the node's runtime. Time it, so a
                            // blocked submit is a log line and not a hole.
                            let submit_started = std::time::Instant::now();
                            let ok = futures::executor::block_on(worker.submit(seal_bytes));
                            let submit_ms = submit_started.elapsed().as_millis();
                            if submit_ms > 2_000 {
                                // Row 407 (2026-12-11): box 1's submit blocked
                                // 144,607 ms at #452405 while ComfyUI held the
                                // card, and the line named no cause. Attach the
                                // same evidence a throughput collapse carries
                                // (row 340 part 2) so a blocked submit is
                                // attributable from the box's own log.
                                let gpu = gpu_collapse_context(std::process::id());
                                log::warn!(
                                    "{}",
                                    seal_submit_stall_line(
                                        &format!("{pre_hash:?}"),
                                        sealing_nonce,
                                        submit_ms,
                                        ok,
                                        gpu.as_deref(),
                                    )
                                );
                            }
                            if ok {
                                watch.finished();
                                log::info!(
                                    "⛏  GPU sealed block: nonce={sealing_nonce} pre_hash={pre_hash:?}"
                                );
                            } else if seal_still_wanted(
                                &pre_hash,
                                worker.metadata().as_ref().map(|m| &m.pre_hash),
                            ) {
                                log::warn!(
                                    "GPU seal for pre_hash={pre_hash:?} (nonce={sealing_nonce}) was rejected by the node; retrying"
                                );
                            } else {
                                log::debug!(
                                    "seal for pre_hash={pre_hash:?} (nonce={sealing_nonce}) arrived after the template moved on; restarting"
                                );
                                nonce = nonce.wrapping_add(GPU_BATCH as u64);
                                continue;
                            }
                            nonce = nonce.wrapping_add(GPU_BATCH as u64);
                        }
                        Ok(None) => {
                            // No solution in this window — advance and retry.
                            nonce = nonce.wrapping_add(GPU_BATCH as u64);
                            batches = batches.saturating_add(1);
                        }
                        Err(e) => {
                            log::error!("GPU mine error: {e}");
                            let now = std::time::Instant::now();
                            let since = *gpu_err_since.get_or_insert(now);
                            let due = gpu_err_last_report.is_none_or(|t| {
                                now.duration_since(t).as_secs() >= GPU_ERROR_REPEAT_SECS
                            });
                            if due && now.duration_since(since).as_secs() >= 10 {
                                gpu_err_last_report = Some(now);
                                let nv = live_nvidia_versions();
                                write_miner_backend(
                                    &base_path,
                                    &miner_backend_json(
                                        "opencl",
                                        gpu_present(),
                                        "gpu_error",
                                        &nv,
                                        &format!(
                                            "GPU backend has returned errors for {}s; last: {e}",
                                            now.duration_since(since).as_secs()
                                        ),
                                        now_unix(),
                                    ),
                                );
                                log::warn!(
                                    "GPU backend failing for {}s ({e}) — no batch is \
                                     completing; this box is not sealing",
                                    now.duration_since(since).as_secs()
                                );
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        })
        .expect("failed to spawn GPU miner thread");
}

/// Light-cache CPU miner fallback (no GPU available).
fn spawn_cpu_miner(
    worker: MiningWorker,
    author: Option<[u8; 32]>,
    base_path: std::path::PathBuf,
    client: Arc<FullClient>,
) {
    std::thread::Builder::new()
        .name("gpn-cpu-miner".into())
        .spawn(move || {
            let cache = ethash_cache();
            let full_size = ethash_full_size();
            log::info!("CPU light-cache miner online (epoch {DEV_EPOCH}); no GPU backend");
            // Row 337: this used to be one line at boot. State it again on a
            // timer so a box that silently came up on CPU hours ago is still
            // visible in today's log.
            let cpu_started = std::time::Instant::now();
            let mut cpu_warned_at: u64 = 0;
            let mut nonce: u64 = 0;
            let mut park = ParkLog::new();
            let started_at = std::time::Instant::now();
            let mut gap = TemplateGap::new();
            // Row 389: rate limit for the "[slot] not our height" line.
            let mut slot_log: Option<std::time::Instant> = None;
            loop {
                if cpu_started.elapsed().as_secs() >= CPU_FALLBACK_WARN_SECS
                    && cpu_started.elapsed().as_secs() - cpu_warned_at >= CPU_FALLBACK_WARN_SECS
                {
                    cpu_warned_at = cpu_started.elapsed().as_secs();
                    log::warn!("{}", cpu_fallback_line(&base_path, cpu_warned_at / 60));
                }
                // Full stop (same contract as the GPU miner): an AI job's yield
                // flag or an operator idle window means we search no nonces at
                // all, then resume the instant it clears. Thread stays alive.
                let reason = park_reason();
                if let Some(line) = park.update(reason) {
                    log::info!("{line}");
                }
                if reason.is_some() {
                    std::thread::sleep(Duration::from_millis(GPU_YIELD_SLEEP_MS));
                    continue;
                }
                // Same gap attribution as the GPU path.
                let metadata = worker.metadata();
                if let Some(line) = gap.update(metadata.is_some(), started_at.elapsed().as_millis())
                {
                    log_gap_line(line);
                }
                if let Some(metadata) = metadata {
                    let pre_hash = metadata.pre_hash;
                    let target = metadata.difficulty;
                    // Row 389: refuse a height another authority owns, before
                    // searching a single nonce for it. Parent = the template's
                    // own parent (`best_hash`).
                    //
                    // Row 398: a hold is a refusal for THIS height, not the end of
                    // the miner — `break` here killed the CPU miner thread on the
                    // first height somebody else held, so a box that fell back to
                    // CPU stopped sealing for good after one lease deferral.
                    if !seal_right_here(&client, author, metadata.best_hash, &mut slot_log) {
                        std::thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                    let header_hash = ethereum_types::H256::from_slice(pre_hash.as_ref());
                    // Search a bounded window so we re-check for a new build.
                    for _ in 0..200_000 {
                        let (mix, result) = ethash::hashimoto_light(
                            header_hash,
                            ethereum_types::H64::from_low_u64_be(nonce),
                            full_size,
                            cache,
                        );
                        if U256::from_little_endian(result.as_bytes()) < target {
                            let mut seal = Vec::with_capacity(SEAL_LEN);
                            seal.extend_from_slice(&nonce.to_le_bytes());
                            seal.extend_from_slice(mix.as_bytes());
                            if let Some(a) = author {
                                seal.extend_from_slice(&a);
                            }
                            let nonce_found = nonce;
                            // Same race as the GPU path: a solution for a template a peer
                            // already built on is reported by `submit()` as "seal is
                            // invalid". Skip it rather than alarming the operator.
                            if !seal_still_wanted(
                                &pre_hash,
                                worker.metadata().as_ref().map(|m| &m.pre_hash),
                            ) {
                                log::debug!(
                                    "superseded while solving (pre_hash={pre_hash:?}, nonce={nonce_found}); restarting on the current template"
                                );
                                break;
                            }
                            // Never extend a losing branch (same rule as GPU).
                            if base_path.join("gpn-isolated").exists()
                                || base_path.join(FORKED_MARKER).exists()
                            {
                                log::debug!(
                                    "isolated or forked: not submitting this CPU seal"
                                );
                                break;
                            }
                            let ok = futures::executor::block_on(worker.submit(seal));
                            if ok {
                                log::info!(
                                    "⛏  CPU sealed block: nonce={nonce_found} pre_hash={pre_hash:?}"
                                );
                            } else if seal_still_wanted(
                                &pre_hash,
                                worker.metadata().as_ref().map(|m| &m.pre_hash),
                            ) {
                                log::warn!(
                                    "CPU seal for pre_hash={pre_hash:?} (nonce={nonce_found}) was rejected by the node; retrying"
                                );
                            }
                            nonce = nonce.wrapping_add(1);
                            break;
                        }
                        nonce = nonce.wrapping_add(1);
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .expect("failed to spawn CPU miner thread");
}

/// Is this node isolated from the network?
///
/// `sync_num_connected()` alone is **not** the answer, and using it alone cost
/// 274 s of block production (row 384). It counts the peers the *sync engine*
/// is talking to, so it reads 0 while a peer is connected but between sync
/// sessions (mid handshake, or a peer whose branch we refuse to sync from —
/// row 158's fork tolerance deliberately keeps exactly those links alive).
///
/// Measured 2026-12-06 15:33:44 → 15:38:18 PT on the live authority: the only
/// peer stayed connected throughout (`conn: connected peers = 1`, 145 blocks
/// imported in 30 min, and box 3 was importing our blocks), while this counter
/// read 0, so `gpn-isolated` was written at 15:34:14–15:37:45 and every seal in
/// that window was discarded — **274 s with zero blocks network-wide**.
///
/// Isolation therefore needs BOTH sources to say zero. A failed or slow status
/// call is not evidence of isolation: `live_peers == None` never pauses
/// sealing, because pausing on an RPC hiccup is the same defect wearing a
/// different cause.
pub(crate) fn isolation_verdict(sync_peers: usize, live_peers: Option<usize>) -> bool {
    sync_peers == 0 && live_peers == Some(0)
}

#[cfg(test)]
mod isolation_verdict_tests {
    use super::isolation_verdict;

    /// THE regression (2026-12-06): the sync counter read 0 while the network
    /// service held one live connection, and sealing paused for 274 s.
    #[test]
    fn a_live_connection_outranks_the_sync_counters_zero() {
        assert!(
            !isolation_verdict(0, Some(1)),
            "a connected peer is not isolation, even when the sync engine counts none"
        );
    }

    #[test]
    fn both_sources_at_zero_are_isolation() {
        assert!(isolation_verdict(0, Some(0)));
    }

    #[test]
    fn a_peer_the_sync_engine_counts_is_enough() {
        assert!(!isolation_verdict(1, Some(0)));
        assert!(!isolation_verdict(1, Some(1)));
    }

    /// A status call that failed tells us nothing; it must not pause the chain.
    #[test]
    fn an_unknown_connection_table_never_pauses_sealing() {
        assert!(!isolation_verdict(0, None));
    }
}

#[cfg(test)]
mod seal_tests {
    use super::*;

    /// Build a genuine Ethash seal (nonce + mix_hash) below the given target
    /// using the light cache, exactly as `verify_seal` recomputes it.
    fn make_seal(pre_hash: &[u8; 32], target: U256) -> Vec<u8> {
        let header_hash = ethereum_types::H256::from_slice(pre_hash);
        let cache = ethash_cache();
        let full_size = ethash_full_size();
        let mut nonce: u64 = 0;
        loop {
            let (mix, result) = ethash::hashimoto_light(
                header_hash,
                ethereum_types::H64::from_low_u64_be(nonce),
                full_size,
                cache,
            );
            if U256::from_little_endian(result.as_bytes()) < target {
                let mut seal = Vec::with_capacity(SEAL_LEN);
                seal.extend_from_slice(&nonce.to_le_bytes());
                seal.extend_from_slice(mix.as_bytes());
                return seal;
            }
            nonce = nonce.wrapping_add(1);
        }
    }

    /// A valid, node-verifiable seal must pass `verify_seal`.
    #[test]
    fn valid_seal_passes_verify() {
        let pre_hash = [0xabu8; 32];
        // Very easy target (2^255) so a nonce is found quickly.
        let target = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[0] = 0x7f;
            b
        });
        let seal = make_seal(&pre_hash, target);
        assert_eq!(seal.len(), SEAL_MIN_LEN, "legacy seal is nonce+mix");
        assert!(
            verify_seal(&pre_hash.into(), &seal, target),
            "valid seal rejected"
        );
    }

    /// A seal with the wrong mix_hash must be rejected even if the nonce is
    /// otherwise valid.
    #[test]
    fn wrong_mix_rejected() {
        let pre_hash = [0xabu8; 32];
        let target = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[0] = 0x7f;
            b
        });
        let mut seal = make_seal(&pre_hash, target);
        let last = seal.len() - 1;
        seal[last] ^= 0xff; // corrupt the mix hash
        assert!(
            !verify_seal(&pre_hash.into(), &seal, target),
            "corrupt mix accepted"
        );
    }

    /// Seals of the wrong length must always be rejected (no panic on short
    /// or long input).
    #[test]
    fn wrong_length_rejected() {
        let pre_hash = [0xabu8; 32];
        let target = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[0] = 0x7f;
            b
        });
        let good = make_seal(&pre_hash, target);

        // Too short (39 bytes).
        let short: Vec<u8> = good[..SEAL_MIN_LEN - 1].to_vec();
        assert!(
            !verify_seal(&pre_hash.into(), &short, target),
            "short seal accepted"
        );

        // Too long (41 bytes).
        let mut long = good.clone();
        long.push(0u8);
        assert!(
            !verify_seal(&pre_hash.into(), &long, target),
            "long seal accepted"
        );
    }

    /// A genuine seal must be rejected when the target is below the produced
    /// hash (i.e. the block doesn't meet the required difficulty).
    #[test]
    fn above_target_rejected() {
        let pre_hash = [0xabu8; 32];
        // Start with an easy target to find a seal, then verify against a
        // much harder target (2^8) that the found hash will never satisfy.
        let easy = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[0] = 0x7f;
            b
        });
        let seal = make_seal(&pre_hash, easy);
        let hard = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[31] = 0xff; // tiny target 2^8
            b
        });
        assert!(
            !verify_seal(&pre_hash.into(), &seal, hard),
            "too-hard seal accepted"
        );
    }

    /// A different block header (pre-hash) must invalidate an otherwise valid
    /// seal — seals are bound to a specific block.
    #[test]
    fn wrong_header_rejected() {
        let pre_hash = [0xabu8; 32];
        let other_pre_hash = [0xcd_u8; 32];
        let target = U256::from_big_endian(&{
            let mut b = [0u8; 32];
            b[0] = 0x7f;
            b
        });
        let seal = make_seal(&pre_hash, target);
        assert!(
            !verify_seal(&other_pre_hash.into(), &seal, target),
            "seal bound to wrong header accepted"
        );
    }
}

#[cfg(test)]
mod mining_gate_tests {
    use super::*;
    use sc_service::Role;

    /// THE regression this fix addresses: a node whose role is Authority must
    /// spawn the seal-producing miner **even with no `--force-authoring`**.
    ///
    /// Before the fix the miner spawn was gated on `config.force_authoring`,
    /// a separate (and, for PoW, *unused*) CLI-derived flag. `--alice` /
    /// `--validator` / a keyring set role=Authority but leave
    /// force_authoring=false, so the proposer ran while no miner existed to
    /// seal its proposals → the node idled at the same best block forever.
    #[test]
    fn authority_without_force_authoring_still_runs_miner() {
        // The decision ignores force_authoring entirely; it is driven by role.
        assert!(
            miner_should_run(Role::Authority),
            "an Authority node must always spawn a miner (no --force-authoring needed)"
        );
    }

    /// A plain full node does not mine (the proposer is not started either).
    #[test]
    fn full_node_does_not_run_miner() {
        assert!(!miner_should_run(Role::Full));
    }

    /// Losing a mining race must be recognised as such: a seal is submitted only
    /// while the template it was solved for is still the live one. This is what
    /// keeps a healthy miner from logging `seal is invalid` (and paying a doomed
    /// verify+import) when a peer authority's block lands first.
    #[test]
    fn a_seal_is_only_submitted_for_the_live_template() {
        type Hash = <Block as BlockT>::Hash;
        let ours: Hash = [0x11u8; 32].into();
        let theirs: Hash = [0x22u8; 32].into();

        assert!(
            seal_still_wanted(&ours, Some(&ours)),
            "the template we solved for is still live -- submit"
        );
        assert!(
            !seal_still_wanted(&ours, Some(&theirs)),
            "a peer's block replaced the template -- the seal is dead, drop it"
        );
        assert!(
            !seal_still_wanted(&ours, None),
            "no live template (consumed by submit) -- nothing to submit against"
        );
    }

    /// The minimum-version cutoff, node side: `GPN_STANDBY=1` must downgrade an
    /// authority to a full node so neither the proposer nor the miner starts.
    /// The control case proves the decision is not vacuous.
    #[test]
    fn standby_downgrades_an_authority_to_full() {
        assert!(
            matches!(effective_role(Role::Authority, true), Role::Full),
            "standby must run as a full node"
        );
        assert!(
            !miner_should_run(effective_role(Role::Authority, true)),
            "an out-of-date node must not mine"
        );

        assert!(
            matches!(effective_role(Role::Authority, false), Role::Authority),
            "a supported node keeps its authority role"
        );
        assert!(
            miner_should_run(effective_role(Role::Authority, false)),
            "a supported node mines exactly as before"
        );
    }
}

#[cfg(test)]
mod idle_mode_tests {
    use super::*;
    use sc_service::Role;

    /// The deadline boundary is the whole contract: just-before is idle, **at**
    /// the deadline the node is active again, after it stays active.
    #[test]
    fn idle_boundary_is_inclusive_of_the_deadline() {
        assert!(idle_active(Some(1_000), 999), "one second before → idle");
        assert!(!idle_active(Some(1_000), 1_000), "at the deadline → active");
        assert!(!idle_active(Some(1_000), 1_001), "after → active");
        assert!(!idle_active(None, 1_000), "no state file → active");
    }

    /// A restart with an expired file must **mine**, not stay parked: the node
    /// cannot know the process was down, it only sees `until` in the past.
    #[test]
    fn expired_state_file_means_mining_resumes() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("gpn-node-idle-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("idle.json");

        // Written by the GUI/an operator; deadline already passed.
        std::fs::write(&p, r#"{"until":1000,"reason":"gaming","started":400}"#).unwrap();
        assert!(!idle_active(read_idle_until(&p), 2_000));

        // A live one parks the miner.
        std::fs::write(&p, r#"{"until":99999,"reason":"gaming","started":1000}"#).unwrap();
        assert!(idle_active(read_idle_until(&p), 2_000));

        // Corrupt / half-written / missing must never park the miner.
        std::fs::write(&p, b"{not json").unwrap();
        assert!(!idle_active(read_idle_until(&p), 2_000));
        std::fs::write(&p, b"{}").unwrap();
        assert!(!idle_active(read_idle_until(&p), 2_000));
        assert!(!idle_active(
            read_idle_until(&dir.join("absent.json")),
            2_000
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Idle must respect the existing role gate — it only ever *removes*
    /// permission to mine, never grants it (a full node stays a full node).
    #[test]
    fn the_miner_gate_respects_idle_and_the_role() {
        assert!(mining_allowed(Role::Authority, false));
        assert!(
            !mining_allowed(Role::Authority, true),
            "idle parks an authority"
        );
        assert!(!mining_allowed(Role::Full, false));
        assert!(!mining_allowed(Role::Full, true));
    }

    /// One log line per transition, never one per poll (the loop runs at 500 ms).
    #[test]
    fn parking_logs_only_on_transitions() {
        let mut log = ParkLog::new();
        // Entering idle: one line.
        assert!(log
            .update(Some("idle"))
            .expect("entering idle must log")
            .contains("idle mode"));
        // Still idle a million polls later: silent.
        assert_eq!(log.update(Some("idle")), None);
        // Resume: says so explicitly.
        let line = log.update(None).expect("leaving idle must log");
        assert!(line.contains("idle ended, resuming mining"), "{line}");
        assert_eq!(log.update(None), None);
        // A job taking the GPU is reported as such, not as idle.
        assert!(log
            .update(Some("ai-job"))
            .expect("yield must log")
            .contains("AI job"));
        // Idle ending *into* a job must not claim mining resumed.
        let mut log2 = ParkLog::new();
        log2.update(Some("idle"));
        let line = log2.update(Some("ai-job")).unwrap();
        assert!(line.contains("ai-job"), "{line}");
        assert!(!line.contains("resuming mining"), "{line}");
    }

    /// The one authoring stall that used to leave **no** trace: the miner had no
    /// work for 97 s and the journal said nothing at all. One warning at the
    /// threshold, no nagging while it lasts, one line when it recovers.
    #[test]
    fn a_long_template_gap_is_warned_once_and_its_recovery_is_reported() {
        let mut gap = TemplateGap::new();
        // Gap begins: normal inter-block waiting says nothing.
        assert!(gap.update(false, 0).is_none());
        assert!(gap.update(false, 5_000).is_none());
        // Threshold crossed: exactly one warning, carrying the elapsed time.
        let line = gap
            .update(false, TEMPLATE_GAP_WARN_MS)
            .expect("warn at 30 s");
        assert!(line.warn, "a stall must be a warning");
        assert!(line.text.contains("30.0s"), "{}", line.text);
        assert!(line.text.contains("NO consensus template"), "{}", line.text);
        // Thousands of iterations later: silent, never per-iteration.
        for t in [31_000u128, 60_000, 90_000, 96_000] {
            assert!(gap.update(false, t).is_none(), "must not nag at {t}ms");
        }
        // Recovery is reported with the total gap.
        let line = gap.update(true, 97_500).expect("recovery must log");
        assert!(!line.warn, "recovery is informational");
        assert!(line.text.contains("97.5s"), "{}", line.text);
        // …and then quiet again.
        assert!(gap.update(true, 98_000).is_none());
    }

    /// A short wait between blocks (and a clock that never moves) is silent, and
    /// a backwards jump can never manufacture a stall.
    #[test]
    fn short_or_clamped_template_gaps_stay_silent() {
        let mut gap = TemplateGap::new();
        for t in [0u128, 200, 1_000, 12_000, 29_999] {
            assert!(gap.update(false, t).is_none(), "{t}ms is normal");
        }
        // Template arrives under the threshold: nothing at all is logged.
        assert!(gap.update(true, 29_999).is_none());
        // A clock that appears to run backwards cannot fabricate a gap.
        let mut back = TemplateGap::new();
        assert!(back.update(false, 50_000).is_none());
        assert!(back.update(false, 1_000).is_none());
        assert!(
            back.update(true, 2_000).is_none(),
            "no warning ⇒ no recovery line"
        );
    }
}

#[cfg(test)]
mod seal_watch_tests {
    use super::*;

    /// Row 218: a template must never be searched in silence for longer than
    /// the heartbeat period. This is the regression test for the 153 s and
    /// 232 s stalls that produced *no* log line at all.
    #[test]
    fn heartbeat_fires_once_per_period_while_one_template_is_unsolved() {
        let mut w = SealWatch::new(20_000);
        let t = Some(0xabcdu128);
        // First sighting: nothing to say yet.
        assert!(w.update(t, 0, 0).is_none(), "no line at t=0");
        // Below the period: still quiet (normal sub-second solves stay silent).
        assert!(w.update(t, 19_999, 7).is_none(), "quiet before the period");
        let line = w.update(t, 20_000, 8).expect("one heartbeat at the period");
        assert!(line.contains("still searching"), "line: {line}");
        assert!(line.contains("after 20.0s"), "line: {line}");
        assert!(line.contains("8 nonce window(s)"), "line: {line}");
        // Not one line per iteration — the next beat is a full period later.
        assert!(w.update(t, 25_000, 9).is_none(), "no spam inside a period");
        let line2 = w.update(t, 40_000, 11).expect("second heartbeat");
        assert!(line2.contains("after 40.0s"), "line: {line2}");
    }

    /// A new template resets the clock: a busy chain must not emit heartbeats.
    #[test]
    fn template_change_resets_the_heartbeat() {
        let mut w = SealWatch::new(20_000);
        assert!(w.update(Some(1), 0, 0).is_none());
        assert!(
            w.update(Some(1), 25_000, 3).is_some(),
            "beat for template 1"
        );
        assert!(
            w.update(Some(2), 30_000, 0).is_none(),
            "template 2 is fresh"
        );
        assert!(
            w.update(Some(2), 49_000, 2).is_none(),
            "15 s into template 2 — not a heartbeat yet"
        );
        assert!(
            w.update(Some(2), 50_000, 3).is_some(),
            "20 s into template 2"
        );
    }

    /// Row 333: the beat must report a *measured* rate for its own interval. The
    /// old line asserted "GPU healthy" unconditionally, which is a claim the
    /// sealer never checks — a 220 s stall on 2026-12-01 printed it eleven times
    /// while finding no seal at ~13x the expected number of windows.
    #[test]
    fn heartbeat_reports_the_rate_it_measured_not_a_health_claim() {
        let mut w = SealWatch::new(20_000);
        let t = Some(0x1234u128);
        w.update(t, 0, 0);
        // 2 windows in 20 s = 2 * 1 MiB / 20 s = 0.1 Mhash/s.
        let line = w.update(t, 20_000, 2).expect("first beat");
        assert!(line.contains("Mhash/s measured"), "line: {line}");
        assert!(line.contains("0.1 Mhash/s"), "line: {line}");
        assert!(!line.contains("GPU healthy"), "no unverified claim: {line}");
        // The next beat measures its own interval (4 windows in the next 20 s).
        let line = w.update(t, 40_000, 6).expect("second beat");
        assert!(line.contains("0.2 Mhash/s"), "line: {line}");
    }

    /// A beat that got no batch back at all is the signal row 218/333 needed:
    /// silence from the GPU during a stall is named, not dressed up as health.
    #[test]
    fn a_beat_with_no_batch_back_names_the_stall() {
        let mut w = SealWatch::new(20_000);
        let t = Some(0x9999u128);
        w.update(t, 0, 40);
        let line = w.update(t, 20_000, 40).expect("stalled beat is emitted");
        assert!(line.contains("NO batch returned"), "line: {line}");
        assert!(!line.contains("GPU healthy"), "no unverified claim: {line}");
    }

    /// Row 340: a card that keeps completing batches at a fraction of its own
    /// measured peak is named. Measured on box 1 2026-12-02: 22.6 Mhash/s at
    /// 04:05, 0.6 at 04:19–04:23 (silent), and a 183.88 s window with no block.
    #[test]
    fn a_throughput_collapse_is_reported_against_the_session_peak() {
        let mut w = SealWatch::new(20_000);
        let t = Some(0x77u128);
        w.update(t, 0, 0);
        // 431 windows in 20 s = 22.6 Mhash/s: this is the baseline.
        let line = w.update(t, 20_000, 431).expect("healthy beat");
        assert!(
            line.contains("still searching"),
            "healthy beat is not a warning: {line}"
        );
        assert!(
            !line.contains("throughput collapsed"),
            "no warning while healthy: {line}"
        );
        // 12 windows in 20 s = 0.6 Mhash/s: the card is ~38x slower than it was.
        let line = w.update(t, 40_000, 443).expect("collapsed beat is emitted");
        assert!(line.contains("throughput collapsed"), "line: {line}");
        assert!(line.contains("0.6 Mhash/s"), "line: {line}");
        assert!(
            line.contains("below this session's 22.6 Mhash/s peak"),
            "line: {line}"
        );
        // One warning per five minutes, not one per beat.
        let line2 = w.update(t, 60_000, 455).expect("beat still emitted");
        assert!(
            !line2.contains("throughput collapsed"),
            "no repeat inside 5 min: {line2}"
        );
        let line3 = w.update(t, 400_000, 683).expect("warned again after 5 min");
        assert!(line3.contains("throughput collapsed"), "line: {line3}");
    }

    /// A slow card with no faster history is not a collapse — a box that has
    /// only ever managed 0.2 Mhash/s must not be told it collapsed.
    #[test]
    fn a_collapse_needs_a_peak_to_compare_against() {
        let mut w = SealWatch::new(20_000);
        let t = Some(0x11u128);
        w.update(t, 0, 0);
        let line = w.update(t, 20_000, 4).expect("beat");
        assert!(!line.contains("throughput collapsed"), "line: {line}");
        let line = w.update(t, 40_000, 6).expect("beat");
        assert!(!line.contains("throughput collapsed"), "line: {line}");
    }

    /// No template (consensus gave us nothing) is `TemplateGap`'s story, not ours.
    #[test]
    fn no_template_says_nothing() {
        let mut w = SealWatch::new(20_000);
        for ms in [0u128, 60_000, 600_000] {
            assert!(w.update(None, ms, 0).is_none());
        }
    }

    /// A solve slower than the slow-solve threshold is reported at WARN — this is
    /// the line that makes a >45 s inter-block gap attributable after the fact.
    #[test]
    fn slow_solve_is_reported_and_fast_solve_is_not() {
        let mut w = SealWatch::new(20_000);
        // Fast solve: silent.
        w.update(Some(7), 1_000, 1);
        assert!(
            w.solved(Some(7), 2_000, None, 0).is_none(),
            "2 s solve stays quiet"
        );
        // Slow solve: one line naming the template and the time.
        w.update(Some(8), 10_000, 1);
        let line = w
            .solved(Some(8), 60_000, None, 0)
            .expect("50 s solve must be logged");
        assert!(line.contains("slow solve"), "line: {line}");
        assert!(line.contains("took 50.0s"), "line: {line}");
    }

    /// Row 413: a slow solve must carry the GPU state when the driver answers,
    /// and must be byte-identical to the old line when it does not.
    #[test]
    fn a_slow_solve_carries_the_gpu_state_when_one_can_be_read() {
        let base = "sealer: slow solve — template 0x48bc9f6e took 449.6s to find a nonce \
                    (34.6x the 13.0s this target expects at 7.7 Mhash/s measured)"
            .to_string();
        assert_eq!(
            super::with_gpu_context(base.clone(), None),
            base,
            "no driver ⇒ the pre-413 line, unchanged"
        );
        let line = super::with_gpu_context(
            base.clone(),
            Some("not throttled, clocks 2730 MHz/3120 MHz, 63C; other CUDA clients: 3017727 llama-server"),
        );
        assert!(line.starts_with(&base), "line: {line}");
        assert!(line.contains(" — GPU: not throttled"), "line: {line}");
        assert!(line.contains("llama-server"), "line: {line}");
    }

    /// Row 333 part 2: a duration is not an attribution. When the target and a
    /// measured rate are known, the line must divide one by the other and state
    /// the multiple against **this miner's** expected solve time — not against
    /// the fleet's block interval, which made an ordinary tail read as 13.7x.
    #[test]
    fn slow_solve_states_the_multiple_of_this_miners_expected_time() {
        let mut w = SealWatch::new(20_000);
        w.update(Some(11), 0, 147);
        // 147 windows in 20.1 s = 7.67 Mhash/s measured for this sealer.
        w.update(Some(11), 20_100, 294);
        // Target ~2^227.7 => ~3.2e8 expected tries => ~41.7 s at 7.67 Mhash/s.
        let target = U256::MAX / U256::from(3_200_000_000u64);
        let line = w
            .solved(Some(11), 145_000, Some(target), 294)
            .expect("145 s solve must be logged");
        assert!(line.contains("slow solve"), "line: {line}");
        assert!(
            line.contains("Mhash/s measured"),
            "names the measured rate: {line}"
        );
        assert!(line.contains("x the"), "states the multiple: {line}");
        // Row 418: the window count is stated against what the target implies,
        // so a solve that cost far more windows than the target allows is
        // visible in the one line that survives it.
        assert!(
            line.contains("294 nonce window(s) vs the 3052 this target expects"),
            "names windows vs expected: {line}"
        );
        // 145 / 41.7 = 3.5x, i.e. an ordinary tail — not 13.7x.
        assert!(
            !line.contains("13."),
            "must not repeat the fleet-mean error: {line}"
        );
    }

    /// Without a target or a measured rate the multiple is omitted rather than
    /// guessed — the same rule as the heartbeat's "never print a check you did
    /// not run".
    #[test]
    fn slow_solve_without_target_or_rate_states_no_multiple() {
        let mut w = SealWatch::new(20_000);
        w.update(Some(12), 0, 5);
        let line = w
            .solved(Some(12), 50_000, None, 0)
            .expect("50 s solve must be logged");
        assert!(!line.contains("x the"), "no invented multiple: {line}");
        assert!(!line.contains("Mhash/s"), "no invented rate: {line}");
    }

    /// Row 417: a transient "no template" between beats is a pause, not a new
    /// search. Measured 2026-12-13 19:44:08–19:51:32 PT on `openclawassist`:
    /// template `0x3e543296…` was searched for 444 s (2748 nonce windows at
    /// 7.7 Mhash/s), the heartbeat printed "after 20.1s" six times because the
    /// clock restarted on every flicker, and the solve emitted no slow-solve
    /// line at all — the one line row 218/413 exists to produce.
    #[test]
    fn a_slot_flicker_does_not_restart_the_search_or_silence_the_solve() {
        let mut w = SealWatch::new(20_000);
        w.update(Some(21), 0, 0);
        let beat = w.update(Some(21), 25_000, 100).expect("first beat");
        assert!(beat.contains("after 25.0s"), "beat: {beat}");
        // The slot check briefly hands back no template, then the same one.
        assert!(w.update(None, 26_000, 100).is_none());
        assert!(w.update(Some(21), 27_000, 110).is_none());
        // 1 s was paused: at 47.1 s wall the search is 46.1 s old, not 20.1 s.
        let beat = w.update(Some(21), 47_100, 300).expect("second beat");
        assert!(beat.contains("after 46.1s"), "beat: {beat}");
        let line = w
            .solved(Some(21), 449_600, None, 300)
            .expect("448 s solve must be logged");
        assert!(line.contains("took 448.6s"), "line: {line}");
    }

    /// Row 426: a seal that is found and then DISCARDED (superseded, isolated,
    /// forked) is not the end of the search. Measured 2026-12-15 07:44–07:47 PT on
    /// `openclawassist` (0.3.107): 19 discarded seals, and each one reset the search
    /// clock — eight beats all read "after 20.1s" while the window counter climbed
    /// 147 -> 1204 and no slow-solve WARN fired. `solved()` must leave the clock
    /// alone; only an accepted seal (`finished()`) ends the search.
    #[test]
    fn a_discarded_seal_does_not_restart_the_search_clock() {
        let mut w = SealWatch::new(20_000);
        w.update(Some(31), 0, 0);
        let beat = w.update(Some(31), 20_100, 147).expect("first beat");
        assert!(beat.contains("after 20.1s"), "beat: {beat}");
        // A seal is found for this template and then discarded (not submitted).
        assert!(
            w.solved(Some(31), 26_000, None, 190).is_none(),
            "a 26 s solve is quiet"
        );
        // Still the same template: the clock keeps its 46 s, and the rate is
        // measured over the real 26 s interval (153 windows ≈ 6.2 Mhash/s), not
        // over a 20 s window that never happened.
        let beat = w.update(Some(31), 46_100, 300).expect("second beat");
        assert!(beat.contains("after 46.1s"), "no 20.1 s reset: {beat}");
        assert!(beat.contains("6.2 Mhash/s"), "real-rate: {beat}");
        // A search that keeps finding only discarded seals still warns at 45 s.
        let line = w
            .solved(Some(31), 120_000, None, 800)
            .expect("a 120 s search must be logged");
        assert!(line.contains("took 120.0s"), "line: {line}");
        // An accepted seal ends the search; the next template starts fresh.
        w.finished();
        assert!(w.update(Some(32), 121_000, 0).is_none());
        let beat = w
            .update(Some(32), 141_000, 100)
            .expect("fresh template beats");
        assert!(beat.contains("after 20.0s"), "fresh clock: {beat}");
    }

    /// The watchdog is keyed on the template record, so a solve that belongs to a
    /// template we never watched cannot fabricate a duration.
    #[test]
    fn solve_for_an_unwatched_template_says_nothing() {
        let mut w = SealWatch::new(20_000);
        assert!(w.solved(Some(9), 100_000, None, 0).is_none());
    }

    // ── row 398: a lease deferral is not a GPU fault ──────────────────────

    /// The wiring, not only the watchdog: while the slot decision is `Follow`,
    /// the heartbeat sees no template at all, so the 2026-12-08 line
    /// `NO batch returned in the last 20.0s — the GPU is not completing work`
    /// (0 % utilisation, 210 MHz on an idle card) cannot be produced.
    #[test]
    fn a_lease_deferral_never_reports_the_gpu_as_failing() {
        let fp = Some(0x4c590370u128);
        // Allowed to seal: the heartbeat gets the template as usual.
        assert_eq!(watch_template_for(true, fp), fp);
        // Deferring to the holder's lease: no template, so no beat.
        assert_eq!(watch_template_for(false, fp), None);

        let mut w = SealWatch::new(20_000);
        // Two minutes of deferral, fed exactly as the miner loop feeds it.
        for now in [0u128, 20_000, 40_000, 60_000, 120_000] {
            assert!(
                w.update(watch_template_for(false, fp), now, 0).is_none(),
                "a leased-out height must stay silent at {now}ms"
            );
        }
        // The same feed WITHOUT the row-398 gate is what the operator saw.
        let mut bug = SealWatch::new(20_000);
        bug.update(fp, 0, 0);
        let line = bug.update(fp, 20_100, 0).expect("the old path logged");
        assert!(line.contains("NO batch returned"), "line: {line}");
    }
}

#[cfg(test)]
mod accepted_fork_tests {
    use super::next_accepted_fork;

    /// Run 6 (04:28:57): the accept survived only until the peer's next claim.
    /// A claim that does NOT repeat the Reorg verdict, while the peer's tip is
    /// still off our chain, must not close the gate.
    #[test]
    fn a_non_reorg_claim_keeps_an_accepted_branch_open() {
        assert!(next_accepted_fork(true, false, false));
    }

    /// Once the branch has landed the peer's announced best is a block we hold,
    /// and the exception has done its job — it must close.
    #[test]
    fn an_accepted_branch_closes_once_its_tip_is_ours() {
        assert!(!next_accepted_fork(true, false, true));
    }

    /// A Reorg verdict always opens the gate, even with no prior accept.
    #[test]
    fn a_reorg_verdict_opens_the_gate() {
        assert!(next_accepted_fork(false, true, false));
        assert!(next_accepted_fork(false, true, true));
        assert!(next_accepted_fork(true, true, true));
    }

    /// Nothing is invented: an ordinary claim that never had an accept and is
    /// not one now leaves the gate closed.
    #[test]
    fn an_ordinary_claim_starts_and_stays_closed() {
        assert!(!next_accepted_fork(false, false, false));
        assert!(!next_accepted_fork(false, false, true));
    }
}

#[cfg(test)]
mod work_window_tests {
    use super::{common_work_base, span_work, WORK_WINDOW};
    use sp_core::U256;

    /// Per-block work for the target in force at every height in `[base, tip)`.
    fn work_at_each(target: impl Fn(u64) -> U256, tip: u64, base: u64) -> u128 {
        let mut sum = 0u128;
        for p in base..tip {
            sum = sum.saturating_add(span_work(target(p), p, p));
        }
        sum
    }

    /// A realistic `Difficulty` target: the pallet stores a 4-limb `U256` and
    /// `stored[3]` (the top limb) is the figure the ADJUST log prints, ~3-6e10.
    fn target_for(limb3: u64) -> U256 {
        U256::from(limb3) << 192
    }

    /// The measured 2026-12-01 11:27:04 inversion, as arithmetic: the target was
    /// being EASED (raised) at each retarget, so blocks get cheaper over time.
    /// A branch 5 blocks longer, measured on its own 512-block window, drops 5
    /// expensive blocks and adds 5 cheap ones and therefore sums LOWER.
    #[test]
    fn a_per_tip_window_inverts_when_difficulty_is_easing() {
        let target = |h: u64| target_for(30_000_000_000 + 20_000_000 * h.saturating_sub(396_000));
        let (ours_tip, theirs_tip) = (397_038u64, 397_033u64);
        let ours_per_tip = work_at_each(target, ours_tip, ours_tip - WORK_WINDOW);
        let theirs_per_tip = work_at_each(target, theirs_tip, theirs_tip - WORK_WINDOW);
        assert!(
            ours_per_tip < theirs_per_tip,
            "the old per-tip window must reproduce the inversion: ours={ours_per_tip} theirs={theirs_per_tip}"
        );
    }

    /// With both branches measured from the SHORTER tip's window, the branch
    /// that is 5 blocks longer can never sum lower — it contains every block the
    /// shorter one does, plus five more.
    #[test]
    fn a_shared_base_never_prefers_the_shorter_branch() {
        let target = |h: u64| target_for(30_000_000_000 + 20_000_000 * h.saturating_sub(396_000));
        let (ours_tip, theirs_tip) = (397_038u64, 397_033u64);
        let base = common_work_base(ours_tip, theirs_tip);
        assert_eq!(base, theirs_tip - WORK_WINDOW);
        let ours = work_at_each(target, ours_tip, base);
        let theirs = work_at_each(target, theirs_tip, base);
        assert!(ours > theirs, "ours={ours} theirs={theirs} base={base}");
    }

    /// The ANNOUNCE path (2026-12-15 06:20:28 PT, cadence-gate FAIL #472961 →
    /// #472962 178.34 s): the peer announced the work of ITS 512-block window
    /// ending at #472958 while our cached figure was OUR window ending at
    /// #472960 — the taller tip had rolled two expensive blocks out of the
    /// window, so `theirs > ours` bought a spurious `reorg=accepted depth=2`
    /// onto our own ancestor and the node sealed nothing for 3 minutes.
    /// Measuring our side over the SAME height range as the claim makes an
    /// ancestor equal (not heavier) and a genuine fork still comparable.
    #[test]
    fn an_announce_claim_is_compared_over_the_same_height_range_not_a_shifted_window() {
        let target = |h: u64| target_for(30_000_000_000 + 20_000_000 * h.saturating_sub(396_000));
        let (ours_tip, theirs_tip) = (397_038u64, 397_036u64);
        // Old comparison: our per-tip window vs the peer's per-tip window.
        let ours_per_tip = work_at_each(target, ours_tip, ours_tip - WORK_WINDOW);
        let theirs = work_at_each(target, theirs_tip, theirs_tip - WORK_WINDOW);
        assert!(
            theirs > ours_per_tip,
            "the shifted windows must invert: ours={ours_per_tip} theirs={theirs}"
        );
        // Fix: our work over the peer's own height range.
        let ours_at_theirs =
            work_at_each(target, theirs_tip, common_work_base(ours_tip, theirs_tip));
        assert_eq!(ours_at_theirs, theirs);
        assert!(
            theirs <= ours_at_theirs,
            "a peer whose tip is our ancestor must never read as heavier"
        );
    }

    #[test]
    fn the_base_is_the_shorter_tips_window() {
        assert_eq!(common_work_base(1010, 1010), 1010 - WORK_WINDOW);
        assert_eq!(common_work_base(1010, 900), 900 - WORK_WINDOW);
        // Near genesis it saturates instead of underflowing.
        assert_eq!(common_work_base(10, 3), 0);
    }
}

#[cfg(test)]
mod force_branch_best_tests {
    use super::force_branch_best;

    /// Run 7 (04:54:50): the SDK set `Custom(false)` on every block of a branch
    /// whose measured work is 10.7M against our 281k. That is the case this
    /// decision exists for.
    #[test]
    fn a_heavier_fork_is_forced_to_best() {
        assert!(force_branch_best(true, 10_768_460, 281_429));
    }

    /// A normal extension (parent is our best) is never touched.
    #[test]
    fn an_extension_is_left_to_the_sdk() {
        assert!(!force_branch_best(false, 10_768_460, 281_429));
    }

    /// A fork that is not heavier stays a side block.
    #[test]
    fn a_lighter_fork_stays_a_side_block() {
        assert!(!force_branch_best(true, 281_429, 10_768_460));
        assert!(!force_branch_best(true, 5, 5));
    }
}

/// Row 403: a fork download that delivers nothing must be named, once, instead
/// of being inferred from a missing `import: fork block` line.
#[cfg(test)]
mod fork_download_tests {
    use super::{expire_fork_downloads, ForkDownload};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    fn one(at: Instant) -> HashMap<String, ForkDownload> {
        let mut m = HashMap::new();
        m.insert(
            "12D3KooW9w2poison".to_string(),
            ("0xabc".to_string(), 447_795u64, at),
        );
        m
    }

    /// The wedge: 18 requests in ten minutes, zero imports. Two minutes of
    /// silence is named with the peer, the height and the tip; the entry is
    /// dropped so the same download cannot spam.
    #[test]
    fn a_silent_download_is_named_once() {
        let start = Instant::now();
        let mut d = one(start);
        let lines = expire_fork_downloads(&mut d, 447_786, start + Duration::from_secs(120));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("#447795"), "{}", lines[0]);
        assert!(lines[0].contains("12D3KooW9w2poison"), "{}", lines[0]);
        assert!(lines[0].contains("120s"), "{}", lines[0]);
        assert!(d.is_empty(), "the entry is dropped, not re-reported");
        assert!(expire_fork_downloads(&mut d, 447_786, start).is_empty());
    }

    /// A slow peer inside the window is not a defect and must stay quiet.
    #[test]
    fn a_fresh_download_is_not_reported() {
        let start = Instant::now();
        let mut d = one(start);
        assert!(expire_fork_downloads(&mut d, 447_786, start + Duration::from_secs(30)).is_empty());
        assert_eq!(d.len(), 1);
    }

    /// The branch arrived: our tip reached the requested height, so the entry is
    /// cleared without a word.
    #[test]
    fn a_delivered_download_is_cleared_silently() {
        let start = Instant::now();
        let mut d = one(start);
        assert!(expire_fork_downloads(&mut d, 447_795, start).is_empty());
        assert!(d.is_empty());
    }
}

/// Row 341: the ranked re-dial line must report connections, not attempts.
#[cfg(test)]
mod peer_priority_line_tests {
    use super::*;

    /// The 2026-12-02 01:52:13Z pass: three dials issued, nothing connected.
    #[test]
    fn a_pass_that_connected_nothing_says_zero() {
        let line = peer_priority_dial_line(3, 3, 1, 0, 0, 8);
        assert!(line.contains("0/8 peer slot(s) connected now"), "{line}");
        assert!(line.contains("dialled 3/3 ranked peer(s)"), "{line}");
        assert!(line.contains("1 reserved, 2 on-chain/unknown"), "{line}");
        assert!(
            !line.contains("3/8 slot(s) filled"),
            "attempts must not be reported as filled slots: {line}"
        );
    }

    /// A pass where the peer set really is populated reports it.
    #[test]
    fn connected_peers_are_reported_as_connected() {
        let line = peer_priority_dial_line(2, 4, 0, 1, 3, 8);
        assert!(line.contains("3/8 peer slot(s) connected now"), "{line}");
        assert!(line.contains("0 reserved, 4 on-chain/unknown"), "{line}");
    }
}

/// Row 337: the miner's own report must name the backend and the cause, and it
/// must be able to tell "no card" from "card present, driver split" from "card
/// errored mid-run". These are the parsers and classifiers behind that report.
#[cfg(test)]
mod miner_backend_tests {
    use super::*;

    #[test]
    fn nvrm_kernel_version_parses_the_real_proc_line() {
        let text = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.178.04  Wed Nov 12 09:14:22 UTC 2025\n\
                    GCC version:  gcc version 13.3.0\n";
        assert_eq!(parse_nvrm_kernel(text).as_deref(), Some("580.178.04"));
    }

    #[test]
    fn nvrm_kernel_version_is_none_when_absent_or_malformed() {
        assert_eq!(parse_nvrm_kernel(""), None);
        assert_eq!(parse_nvrm_kernel("no driver here\n"), None);
        // A word where the version belongs is not a version.
        assert_eq!(
            parse_nvrm_kernel("NVRM version: NVIDIA UNIX Kernel Module  unknown\n"),
            None
        );
    }

    #[test]
    fn userspace_driver_takes_the_newest_installed_library() {
        let names = [
            "libnvidia-compute.so.580.178.04",
            "libnvidia-glcore.so.580.196.07",
            "libnvidia-ml.so.580.196.07",
            "libcuda.so.1",
            "libnvidia-egl-wayland.so.1.1.13",
        ];
        assert_eq!(
            parse_userspace_driver(&names).as_deref(),
            Some("580.196.07")
        );
        assert_eq!(parse_userspace_driver(&["libcuda.so.1"]), None);
        assert_eq!(parse_userspace_driver(&[]), None);
        // Full paths are accepted too.
        assert_eq!(
            parse_userspace_driver(&["/usr/lib/x86_64-linux-gnu/libnvidia-ml.so.580.178.04"])
                .as_deref(),
            Some("580.178.04")
        );
    }

    #[test]
    fn a_mismatch_needs_both_sides_and_they_must_differ() {
        let split = NvidiaVersions {
            kernel: Some("580.178.04".into()),
            userspace: Some("580.196.07".into()),
        };
        assert_eq!(split.mismatch(), Some(("580.178.04", "580.196.07")));
        let agree = NvidiaVersions {
            kernel: Some("580.196.07".into()),
            userspace: Some("580.196.07".into()),
        };
        assert_eq!(agree.mismatch(), None);
        // One unknown side is an unknown, never a mismatch.
        let half = NvidiaVersions {
            kernel: Some("580.178.04".into()),
            userspace: None,
        };
        assert_eq!(half.mismatch(), None);
    }

    #[test]
    fn classification_distinguishes_no_card_split_driver_and_failed_backend() {
        let split = NvidiaVersions {
            kernel: Some("580.178.04".into()),
            userspace: Some("580.196.07".into()),
        };
        let (cause, detail) = classify_backend_failure(true, &split);
        assert_eq!(cause, "driver_module_mismatch");
        assert!(detail.contains("580.178.04"), "{detail}");
        assert!(detail.contains("580.196.07"), "{detail}");

        let same = NvidiaVersions {
            kernel: Some("580.196.07".into()),
            userspace: Some("580.196.07".into()),
        };
        assert_eq!(
            classify_backend_failure(true, &same).0,
            "gpu_backend_failed"
        );
        // No card at all is expected behaviour, not a fault.
        assert_eq!(classify_backend_failure(false, &same).0, "no_gpu");
    }

    #[test]
    fn the_record_carries_every_field_the_dashboard_and_alarm_read() {
        let nv = NvidiaVersions {
            kernel: Some("580.178.04".into()),
            userspace: Some("580.196.07".into()),
        };
        let s = miner_backend_json(
            "cpu",
            true,
            "driver_module_mismatch",
            &nv,
            "detail text",
            1_764_000_000,
        );
        let v: serde_json::Value = serde_json::from_str(&s).expect("valid json");
        assert_eq!(v["backend"], "cpu");
        assert_eq!(v["gpu_present"], true);
        assert_eq!(v["cause"], "driver_module_mismatch");
        assert_eq!(v["kernel_driver"], "580.178.04");
        assert_eq!(v["userspace_driver"], "580.196.07");
        assert_eq!(v["at"], 1_764_000_000u64);
    }

    #[test]
    fn the_repeatable_cpu_line_names_the_version_pair_from_the_record() {
        let dir = std::env::temp_dir().join(format!("gpn-row337-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let nv = NvidiaVersions {
            kernel: Some("580.178.04".into()),
            userspace: Some("580.196.07".into()),
        };
        write_miner_backend(
            &dir,
            &miner_backend_json("cpu", true, "driver_module_mismatch", &nv, "d", 1),
        );
        let line = cpu_fallback_line(&dir, 30);
        assert!(line.contains("still online after 30 min"), "{line}");
        assert!(line.contains("driver_module_mismatch"), "{line}");
        assert!(
            line.contains("kernel 580.178.04 vs userspace 580.196.07"),
            "{line}"
        );
        assert!(line.contains("CPU speed"), "{line}");
        // No record at all: still a line, marked unknown rather than invented.
        let empty = dir.join("none");
        let line = cpu_fallback_line(&empty, 60);
        assert!(line.contains("unknown"), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Row 340 part 2: the collapse line must say *what else is on the card*, so a
/// reader can tell "a CUDA tenant took it" from "the host starved the sealer".
#[cfg(test)]
mod gpu_collapse_context_tests {
    use super::{format_clock_state, format_compute_clients, seal_submit_stall_line};

    /// Box 1's real answer on 2026-12-02: ComfyUI's python and the ChatGPT
    /// on-device model beside our own node.
    #[test]
    fn other_clients_are_named_with_pid_and_memory() {
        let raw = "46568, C:\\Python310\\python.exe, N/A\n\
                   15448, C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0\\app\\ChatGPT.exe, N/A\n\
                   23948, C:\\gpn\\data\\update\\versions\\0.3.90\\gpn-node.exe, 512 MiB";
        let line = format_compute_clients(raw, 23948);
        assert_eq!(
            line, "46568 python.exe (N/A), 15448 ChatGPT.exe (N/A)",
            "own pid must not be listed as someone else"
        );
    }

    /// Our own process alone is not a "client" — the node is supposed to be
    /// using the card. Saying "none" here is what makes a later tenant obvious.
    #[test]
    fn own_process_only_is_none_besides_this_node() {
        let raw = "23948, C:\\gpn\\bin\\gpn-node.exe, 512 MiB";
        let line = format_compute_clients(raw, 23948);
        assert_eq!(line, "none besides gpn-node.exe (this node, 512 MiB)");
    }

    /// No CUDA context at all (the driver still answers) — a real state on a
    /// box where the sealer is starved by host CPU, and the discriminator the
    /// 2026-12-02 investigation needed.
    #[test]
    fn no_clients_reads_as_none() {
        assert_eq!(format_compute_clients("", 23948), "none");
        assert_eq!(format_compute_clients("\n\n", 23948), "none");
    }

    /// Garbage does not panic and does not invent a client.
    #[test]
    fn unparseable_rows_are_skipped() {
        let raw = "No running processes found\n, , \nnotapid, x, y";
        assert_eq!(format_compute_clients(raw, 1), "none");
    }

    #[test]
    fn throttle_free_card_says_so_and_names_the_clock_pair() {
        let line = format_clock_state("2805, 3090, 66, 223.19 W, 0x0000000000000000");
        assert_eq!(line, "not throttled, clocks 2805/3090 MHz, 66C, 223.19 W");
    }

    /// Row 419: the real `nvidia-smi` shape carries the units, so the old
    /// formatter printed `clocks 2730 MHz/3120 MHz MHz` on every live card.
    #[test]
    fn the_drivers_own_units_are_not_doubled() {
        let line = format_clock_state("2730 MHz, 3120 MHz, 62, [N/A], 0x0000000000000000");
        assert_eq!(line, "not throttled, clocks 2730/3120 MHz, 62C, [N/A]");
        assert!(!line.contains("MHz MHz"), "{line}");
    }

    /// Live probe: only meaningful on a host whose driver is loaded. Run
    /// `cargo test --release -p gpn-node --bin gpn-node -- gpu_collapse_context --include-ignored --nocapture`.
    /// On a host with the row-337 split driver `nvidia-smi` fails outright
    /// (`Failed to initialize NVML: Driver/library version mismatch`, exit 18),
    /// so the probe must report that instead of inventing a context — and the
    /// collapse line then stays unadorned, which is correct: a CPU-fallback
    /// miner has no card to attribute.
    #[test]
    #[ignore]
    fn live_probe_against_this_hosts_driver() {
        match super::gpu_collapse_context(std::process::id()) {
            Some(ctx) => {
                println!("gpu_collapse_context => {ctx}");
                assert!(ctx.contains("clocks "), "names clocks: {ctx}");
                assert!(
                    ctx.contains("other CUDA clients: "),
                    "names the clients: {ctx}"
                );
            }
            None => {
                println!(
                    "nvidia-smi did not answer this host (row-337 split driver?) — \
                     the collapse line would carry no GPU context, by design"
                );
            }
        }
    }

    /// Box 1's verbatim `--query-compute-apps` answer at 09:05 PT 2026-12-02,
    /// pasted as captured (CSV header off, Windows paths, `[N/A]` memory), so a
    /// change in how the driver prints cannot silently break the parse.
    #[test]
    fn box1_verbatim_output_parses() {
        let raw = "15448, C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0\\app\\ChatGPT.exe, [N/A]\n\
                   46568, C:\\Python310\\python.exe, [N/A]\n\
                   23948, C:\\gpn\\data\\update\\versions\\0.3.90\\gpn-node.exe, [N/A]";
        let line = format_compute_clients(raw, 23948);
        assert_eq!(line, "15448 ChatGPT.exe ([N/A]), 46568 python.exe ([N/A])");
    }

    /// Row 407: box 1's real stall line, with and without GPU evidence.
    #[test]
    fn blocked_submit_names_the_card_when_one_can_be_read() {
        let plain = seal_submit_stall_line("0x897cc2e0", 12603157, 144_607, true, None);
        assert_eq!(
            plain,
            "seal submit for pre_hash=0x897cc2e0 (nonce=12603157) blocked 144607 ms before returning ok=true"
        );
        let with_gpu = seal_submit_stall_line(
            "0x897cc2e0",
            12603157,
            144_607,
            true,
            Some("not throttled, clocks 2805/3090 MHz, 66C, 223.19 W; other CUDA clients: 21836 python.exe (N/A)"),
        );
        assert!(
            with_gpu.starts_with(&plain)
                && with_gpu.ends_with("other CUDA clients: 21836 python.exe (N/A)"),
            "{with_gpu}"
        );
        assert!(with_gpu.contains(" — GPU: not throttled"), "{with_gpu}");
    }

    #[test]
    fn active_throttle_is_named_with_its_reason_bits() {
        let line = format_clock_state("1500, 3090, 89, 300.00 W, 0x0000000000000004");
        assert!(
            line.starts_with("throttled (0x0000000000000004), clocks 1500/3090 MHz"),
            "{line}"
        );
    }
}
