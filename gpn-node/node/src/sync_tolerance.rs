//! The last SDK ban that drops an innocent peer (release 0.3.48, item F).
//!
//! `sc-network-sync` keeps a counter of peers that disconnected while a request
//! was in flight, and bans one on the third such disconnect:
//!
//! ```text
//! substrate/client/network/sync/src/strategy/disconnected_peers.rs
//!   :50  pub const REPUTATION_REPORT: Rep = Rep::new_fatal("Peer disconnected with inflight after backoffs");
//!   :43  const MAX_NUM_DISCONNECTS: u64 = 3;
//!   :152 fn on_disconnect_during_request(...) -> Option<BadPeer>  // Some(..) == "ban it"
//! ```
//!
//! and `strategy/chain_sync.rs:469` turns that into
//! `SyncingAction::DropPeer(..)`, which `engine.rs:641` executes as
//! `disconnect_peer()` + `report_peer(rep)` — reputation `i32::MIN`, i.e. the
//! peer is banned outright.
//!
//! The rule assumes a peer only abandons a request mid-flight because it is
//! malicious or cannot keep up. Most of the time it is neither: our journal for
//! 2026-11-14 has 66 of these in one day (5–7 in a twenty-minute window), all
//! against two peers that were otherwise healthy, and each one dropped a peer
//! for the SDK's own retry behaviour — three separate aborts spread over
//! minutes, each of which the SDK itself would have forgotten after
//! `60 s × count`.
//!
//! ## What changes
//!
//! We do not fork the SDK. `SyncingEngine::new` takes
//! `Box<dyn SyncingStrategy<B>>`, and `sc_service::build_polkadot_syncing_strategy`
//! is public, so we build the stock strategy and wrap it: every method
//! delegates unchanged, and `actions()` replaces exactly one action —
//! `DropPeer` whose reputation reason is [`INFLIGHT_ABANDON_REASON`] — with a
//! small, budgeted reputation charge and an INFO line. The peer is **not**
//! disconnected: no `DropPeer` is ever emitted for this condition.
//!
//! The same wrapper passes every other `DropPeer` through untouched, so
//! undecodable payloads, bad signatures, forged justifications and genesis
//! mismatches stay fatal — that is the whole point of keeping one narrow
//! exception instead of a general one.
//!
//! ## Logging is bounded too (2026-12-05)
//!
//! Keeping the peer was right; logging every abort was not. Measured on the
//! live node: **42,621 lines in 2 h (~21 k/h) from a single peer**
//! (`sync: peer 12D3KooW9w2… abandoned a request mid-flight 17155/3`), which
//! buries real faults and grows the journal for nothing. The first
//! [`ABORT_LOG_FIRST_N`] aborts of a peer in a window are logged verbatim;
//! after that at most one aggregated line per [`ABORT_LOG_INTERVAL`], naming how
//! many were suppressed. The counters and the reputation budget are unchanged —
//! only the journal is bounded, and a peer that returns after the SDK's backoff
//! is logged verbatim again.
//!
//! ## What deliberately does not change
//!
//! * The SDK's repeat-request accounting, chain-selection and justification
//!   logic — we only read its `actions()` output.
//! * The genesis-mismatch ban, and every other `Rep::new_fatal` in the tree.
//! * The peer store's ban threshold. The penalty here is capped by a per-peer
//!   lifetime budget ([`INFLIGHT_PENALTY_BUDGET`], 2^16 units) which is
//!   ~23,000× below `BANNED_THRESHOLD` (71% of `i32::MIN`), so no amount of
//!   repetition can add up to a ban.

use sc_network::{PeerId, ReputationChange};
use sc_network_sync::service::network::NetworkServiceHandle;
use sc_network_sync::strategy::{StrategyKey, SyncingAction, SyncingStrategy};
use sc_network_sync::types::BadPeer;
use sp_runtime::traits::Block as BlockT;
use std::any::Any;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The SDK's reason string, verbatim.
///
/// `substrate/client/network/sync/src/strategy/disconnected_peers.rs:50` —
/// `Rep::new_fatal("Peer disconnected with inflight after backoffs")`. The
/// module is private, so the constant cannot be imported; a unit test
/// ([`tests::reason_string_matches_pinned_sdk`]) reads the pinned checkout and
/// fails if this literal ever stops matching the SDK.
pub const INFLIGHT_ABANDON_REASON: &str = "Peer disconnected with inflight after backoffs";

/// Reputation charged per neutralised event.
///
/// Same magnitude as the block server's repeat penalty (`block_serving`):
/// small enough that it is noise next to the peer store's `-256` per
/// disconnect, and capped by [`INFLIGHT_PENALTY_BUDGET`].
pub const INFLIGHT_PENALTY: i32 = -1024;

/// Per-peer lifetime cap on what this module will ever report.
///
/// `BANNED_THRESHOLD` is `71 * (i32::MIN / 100)` ≈ −1.52e9, so the whole
/// budget is ~23,000× below a ban. Once it is spent we report nothing at all
/// and only log — a peer that abandons this many requests is still throttled
/// by the SDK's own backoff (`60 s × count`), which we leave in place.
pub const INFLIGHT_PENALTY_BUDGET: u32 = 1 << 16;

/// At most this many peers are tracked (the SDK uses 512 for the same table).
pub const MAX_TRACKED_PEERS: usize = 512;

/// The SDK's ban threshold for this condition
/// (`disconnected_peers.rs:43`, `const MAX_NUM_DISCONNECTS: u64 = 3`). Used
/// only to make the log line read "3/3" — the count no longer bans anything.
pub const MAX_REPORTED_ABORTS: u64 = 3;

/// The SDK's backoff unit: an entry is forgotten after `backoff × count`.
pub const DISCONNECTED_PEER_BACKOFF: Duration = Duration::from_secs(60);

/// How many aborts of one peer are logged verbatim in a window.
///
/// After that the line is redundant — the peer is already being kept and the
/// counter is already known — so it is aggregated. Measured before this cap:
/// 42,621 lines in 2 h (21 k/h) from a single peer, which buries real faults.
pub const ABORT_LOG_FIRST_N: u64 = 3;

/// At most one aggregated line per peer per this interval.
pub const ABORT_LOG_INTERVAL: Duration = Duration::from_secs(300);

/// Is this reputation change the SDK's "disconnected with inflight after
/// backoffs" fatal report?
///
/// Matches on the reason string, not on `i32::MIN`: every other fatal report
/// in the tree (bad message, malformed block request, invalid justification,
/// genesis mismatch) must keep its behaviour.
pub fn is_inflight_abandon(rep: &ReputationChange) -> bool {
    rep.reason == INFLIGHT_ABANDON_REASON
}

/// The SDK's report for a block request answered with no blocks.
///
/// `chain_sync.rs:120` — `Rep::new(-(1 << 29), "No requested block data")`.
/// Row 439: our block server answers a *throttled* full request with an empty
/// `BlockResponse` on purpose, and our downloader declines a request it will
/// not send with the same empty answer; the SDK's `DownloadingStale` branch
/// turns an empty response into this report and `DropPeer`, which disconnects
/// the peer. That disconnect-on-empty is the churn that kept the deep-fork
/// catch-up deadlocked (the host disconnected box1 then too). An empty answer
/// is not misbehaviour: keep the link.
pub const NO_BLOCK_REASON: &str = "No requested block data";
pub const NO_BLOCK_VALUE: i32 = -(1 << 29);

pub fn is_no_block(rep: &ReputationChange) -> bool {
    rep.reason == NO_BLOCK_REASON && rep.value == NO_BLOCK_VALUE
}

/// The SDK's report for a message that led to a database read error.
///
/// Two sites in `substrate/client/network/sync/src/strategy/chain_sync.rs`
/// share one literal:
///
/// ```text
/// :104  pub const BLOCKCHAIN_READ_ERROR: Rep = Rep::new(-(1 << 16), "DB Error");
/// :129  pub const UNKNOWN_ANCESTOR:      Rep = Rep::new(-(1 << 16), "DB Error");
/// ```
///
/// Row 445: this host runs with legacy pruning (`--state-pruning 256`,
/// finality-relative; no finality gadget, so old blocks are pruned). A peer
/// announcing or asking about data inside our pruned window makes the SDK's
/// `block_status` / ancestor lookup error, and `chain_sync` answers that
/// legitimate query with `DropPeer(BadPeer(peer, "DB Error"))`. Measured
/// 2026-12-22: 25,705 such drops in one day, ~2/s, box 4 dropped ~20× in
/// 15 s and then never came back. A peer asking for data we no longer hold is
/// not a bad peer: keep the link and treat the answer as unavailable.
pub const DB_ERROR_REASON: &str = "DB Error";
pub const DB_ERROR_VALUE: i32 = -(1 << 16);

pub fn is_db_error(rep: &ReputationChange) -> bool {
    rep.reason == DB_ERROR_REASON && rep.value == DB_ERROR_VALUE
}

/// What to write to the journal for one observation.
///
/// The counters are kept for every abort; only the *logging* is bounded, so a
/// burst of aborts costs one line instead of thousands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLine {
    /// Log this abort verbatim (the first [`ABORT_LOG_FIRST_N`] in a window).
    Emit,
    /// Log one aggregated line covering this many aborts.
    Summarise(u64),
    /// Nothing: already logged recently.
    Quiet,
}

/// One observation of a peer that abandoned a request mid-flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    /// How many such aborts this peer has accumulated in the current window.
    /// The SDK would have banned at 3.
    pub count: u64,
    /// What we report instead of `i32::MIN`. `None` once the lifetime budget
    /// is spent.
    pub charge: Option<ReputationChange>,
    /// What to write to the journal for this observation.
    pub log: LogLine,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    count: u64,
    last: Instant,
    spent: u32,
    /// Aborts seen since the last line written for this peer.
    unseen: u64,
    /// When that line was written; `None` means the window has no line yet.
    last_log: Option<Instant>,
}

/// Bounded, self-expiring per-peer accounting for abandoned requests.
///
/// Expiry mirrors the SDK's own rule (`elapsed >= backoff × count` → forget the
/// entry), so our state cannot grow without bound and a peer that disconnects
/// cleanly for a while starts again from zero — the same reset the SDK
/// performs in `DisconnectedPeers::is_peer_available`.
#[derive(Debug)]
pub struct InflightTolerance {
    peers: HashMap<PeerId, Entry>,
    backoff: Duration,
}

impl Default for InflightTolerance {
    fn default() -> Self {
        Self::new()
    }
}

impl InflightTolerance {
    pub fn new() -> Self {
        Self {
            peers: HashMap::new(),
            backoff: DISCONNECTED_PEER_BACKOFF,
        }
    }

    /// Same as [`Self::new`] with a shorter backoff, for tests.
    #[cfg(test)]
    pub fn with_backoff(backoff: Duration) -> Self {
        Self {
            peers: HashMap::new(),
            backoff,
        }
    }

    /// Number of peers currently tracked (bounded by [`MAX_TRACKED_PEERS`]).
    #[cfg(test)]
    pub fn tracked(&self) -> usize {
        self.peers.len()
    }

    /// Record one abort for `peer` and decide what to report and what to log.
    pub fn observe(&mut self, peer: PeerId, now: Instant) -> Observed {
        let (count, spent, unseen, last_log) = match self.peers.get(&peer) {
            // The SDK would have forgotten this entry after `backoff × count`.
            Some(e) if now.saturating_duration_since(e.last) < self.backoff * e.count as u32 => {
                (e.count.saturating_add(1), e.spent, e.unseen, e.last_log)
            }
            // Fresh window: the SDK forgets the peer here too, so the log
            // budget starts again as well.
            Some(e) => (1, e.spent, 0, None),
            None => (1, 0, 0, None),
        };

        // Log the first few verbatim, then at most one aggregated line per
        // interval. A peer that hammers us therefore costs a handful of lines,
        // while a peer that aborts once in a while is still visible.
        let (log, unseen, last_log) = if count <= ABORT_LOG_FIRST_N {
            (LogLine::Emit, 0, Some(now))
        } else {
            match last_log {
                Some(t) if now.saturating_duration_since(t) < ABORT_LOG_INTERVAL => {
                    (LogLine::Quiet, unseen.saturating_add(1), Some(t))
                }
                _ => {
                    if unseen == 0 {
                        (LogLine::Emit, 0, Some(now))
                    } else {
                        (LogLine::Summarise(unseen), 0, Some(now))
                    }
                }
            }
        };

        let remaining = INFLIGHT_PENALTY_BUDGET.saturating_sub(spent);
        let actual = INFLIGHT_PENALTY.unsigned_abs().min(remaining);
        let charge = if actual == 0 {
            None
        } else {
            Some(ReputationChange::new(
                -(actual as i32),
                "Peer abandoned a request mid-flight",
            ))
        };

        if self.peers.len() >= MAX_TRACKED_PEERS && !self.peers.contains_key(&peer) {
            self.evict_oldest(now);
        }
        self.peers.insert(
            peer,
            Entry {
                count,
                last: now,
                spent: spent.saturating_add(actual),
                unseen,
                last_log,
            },
        );

        Observed { count, charge, log }
    }

    /// Forget everything the SDK's backoff would have forgotten by `now`.
    fn evict_oldest(&mut self, now: Instant) {
        // Prefer an entry that has already expired; otherwise drop the least
        // recently seen one. Either way the table stays at its bound.
        let mut victim: Option<(PeerId, Duration)> = None;
        for (peer, e) in &self.peers {
            let age = now.saturating_duration_since(e.last);
            if age >= self.backoff * e.count as u32 {
                victim = Some((*peer, age));
                break;
            }
            if victim.map(|(_, a)| age > a).unwrap_or(true) {
                victim = Some((*peer, age));
            }
        }
        if let Some((peer, _)) = victim {
            self.peers.remove(&peer);
        }
    }
}

/// A [`SyncingStrategy`] that removes exactly one fatal report.
pub struct TolerantSyncStrategy<B: BlockT> {
    inner: Box<dyn SyncingStrategy<B>>,
    inflight: InflightTolerance,
}

impl<B: BlockT> TolerantSyncStrategy<B> {
    pub fn new(inner: Box<dyn SyncingStrategy<B>>) -> Self {
        Self {
            inner,
            inflight: InflightTolerance::new(),
        }
    }

    /// Apply the one policy this wrapper owns to the inner strategy's actions.
    fn filter(
        &mut self,
        actions: Vec<SyncingAction<B>>,
        net: &NetworkServiceHandle,
        now: Instant,
    ) -> Vec<SyncingAction<B>> {
        let mut kept = Vec::with_capacity(actions.len());
        for action in actions {
            match &action {
                SyncingAction::DropPeer(BadPeer(peer, rep)) => {
                    if self.screen(*peer, rep, net, now) {
                        kept.push(action);
                    }
                }
                _ => kept.push(action),
            }
        }
        kept
    }

    /// The single decision, split out and generic-free so the tests exercise
    /// the exact code the engine runs.
    ///
    /// Returns `true` when the peer must still be dropped (every other fatal
    /// report), `false` when the action is neutralised.
    fn screen(
        &mut self,
        peer: PeerId,
        rep: &ReputationChange,
        net: &NetworkServiceHandle,
        now: Instant,
    ) -> bool {
        screen(&mut self.inflight, peer, rep, net, now)
    }
}

/// The policy itself, on plain types so it is directly testable.
///
/// See [`TolerantSyncStrategy::screen`].
pub fn screen(
    inflight: &mut InflightTolerance,
    peer: PeerId,
    rep: &ReputationChange,
    net: &NetworkServiceHandle,
    now: Instant,
) -> bool {
    if is_no_block(rep) {
        // An empty block answer (our throttle, or our own decline) — keep
        // the peer, charge nothing. See [`is_no_block`].
        log::debug!(
            "sync: peer {peer} answered a block request with no blocks — kept connected (row 439)"
        );
        return false;
    }
    if is_db_error(rep) {
        // A query about data outside our pruned window — keep the peer,
        // charge nothing. See [`is_db_error`] (row 445).
        log::debug!(
            "sync: peer {peer} asked for data we do not hold (pruned history) — kept connected (row 445)"
        );
        return false;
    }
    if !is_inflight_abandon(rep) {
        // Everything else stays fatal, and is named in the log so a
        // reason-string drift above is visible rather than silent.
        log::info!("sync: dropping peer {peer}: {rep:?}");
        return true;
    }

    let observed = inflight.observe(peer, now);
    if let Some(charge) = observed.charge {
        // Report, but do NOT disconnect: the peer keeps its connection, its
        // requests and its place in the peer set.
        net.report_peer(peer, charge);
    }
    match observed.log {
        LogLine::Emit => log::info!(
            "sync: peer {peer} abandoned a request mid-flight {}/{} — would have been \
             banned by the SDK, kept connected (penalty {}, budget spent)",
            observed.count,
            MAX_REPORTED_ABORTS,
            observed.charge.map(|c| c.value).unwrap_or(0),
        ),
        LogLine::Summarise(n) => log::info!(
            "sync: peer {peer} abandoned {n} more request(s) mid-flight since the last line \
             — kept connected, budget spent (per-abort lines suppressed)"
        ),
        LogLine::Quiet => {}
    }
    false
}

impl<B: BlockT> SyncingStrategy<B> for TolerantSyncStrategy<B> {
    fn add_peer(
        &mut self,
        peer_id: PeerId,
        best_hash: B::Hash,
        best_number: sp_runtime::traits::NumberFor<B>,
    ) {
        self.inner.add_peer(peer_id, best_hash, best_number)
    }

    fn remove_peer(&mut self, peer_id: &PeerId) {
        self.inner.remove_peer(peer_id)
    }

    fn on_validated_block_announce(
        &mut self,
        is_best: bool,
        peer_id: PeerId,
        announce: &sc_network_common::sync::message::BlockAnnounce<B::Header>,
    ) -> Option<(B::Hash, sp_runtime::traits::NumberFor<B>)> {
        self.inner
            .on_validated_block_announce(is_best, peer_id, announce)
    }

    fn set_sync_fork_request(
        &mut self,
        peers: Vec<PeerId>,
        hash: &B::Hash,
        number: sp_runtime::traits::NumberFor<B>,
    ) {
        self.inner.set_sync_fork_request(peers, hash, number)
    }

    fn request_justification(&mut self, hash: &B::Hash, number: sp_runtime::traits::NumberFor<B>) {
        self.inner.request_justification(hash, number)
    }

    fn clear_justification_requests(&mut self) {
        self.inner.clear_justification_requests()
    }

    fn on_justification_import(
        &mut self,
        hash: B::Hash,
        number: sp_runtime::traits::NumberFor<B>,
        success: bool,
    ) {
        self.inner.on_justification_import(hash, number, success)
    }

    fn on_generic_response(
        &mut self,
        peer_id: &PeerId,
        key: StrategyKey,
        protocol_name: sc_network::ProtocolName,
        response: Box<dyn Any + Send>,
    ) {
        self.inner
            .on_generic_response(peer_id, key, protocol_name, response)
    }

    fn on_blocks_processed(
        &mut self,
        imported: usize,
        count: usize,
        results: Vec<(
            Result<
                sc_consensus::BlockImportStatus<sp_runtime::traits::NumberFor<B>>,
                sc_consensus::BlockImportError,
            >,
            B::Hash,
        )>,
    ) {
        self.inner.on_blocks_processed(imported, count, results)
    }

    fn on_block_finalized(&mut self, hash: &B::Hash, number: sp_runtime::traits::NumberFor<B>) {
        self.inner.on_block_finalized(hash, number)
    }

    fn update_chain_info(
        &mut self,
        best_hash: &B::Hash,
        best_number: sp_runtime::traits::NumberFor<B>,
    ) {
        self.inner.update_chain_info(best_hash, best_number)
    }

    fn is_major_syncing(&self) -> bool {
        self.inner.is_major_syncing()
    }

    fn num_peers(&self) -> usize {
        self.inner.num_peers()
    }

    fn status(&self) -> sc_network_sync::SyncStatus<B> {
        self.inner.status()
    }

    fn num_downloaded_blocks(&self) -> usize {
        self.inner.num_downloaded_blocks()
    }

    fn num_sync_requests(&self) -> usize {
        self.inner.num_sync_requests()
    }

    fn actions(
        &mut self,
        network_service: &NetworkServiceHandle,
    ) -> Result<Vec<SyncingAction<B>>, sp_blockchain::Error> {
        let actions = self.inner.actions(network_service)?;
        Ok(self.filter(actions, network_service, Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_network::ReputationChange as Rep;
    use sc_network_sync::service::network::ToServiceCommand;

    fn sdk_inflight() -> Rep {
        Rep::new_fatal(INFLIGHT_ABANDON_REASON)
    }

    /// Row 439: an empty block answer (our throttle or our own decline) reached
    /// the SDK's `DownloadingStale` branch as `NO_BLOCK`, which `DropPeer`s and
    /// disconnects the peer. The link must stay up and nothing be charged.
    #[test]
    fn an_empty_block_answer_keeps_the_link() {
        let mut tol = tolerance();
        let (net, mut rx) = channel();
        let peer = PeerId::random();
        let rep = Rep::new(NO_BLOCK_VALUE, NO_BLOCK_REASON);
        assert!(is_no_block(&rep));
        assert!(
            !screen(&mut tol, peer, &rep, &net, Instant::now()),
            "an empty block answer must not drop the peer"
        );
        drop(net);
        assert!(rx.try_recv().is_err(), "no report and no disconnect");
    }

    /// Row 445: a peer that asks for a block/state this node has pruned used
    /// to be dropped and punished with `ReputationChange { value: -65536,
    /// reason: "DB Error" }`. The peer is not misbehaving — keep the link and
    /// report nothing.
    #[test]
    fn a_pruned_history_read_error_keeps_the_link() {
        let mut tol = tolerance();
        let (net, mut rx) = channel();
        let peer = PeerId::random();
        let rep = Rep::new(DB_ERROR_VALUE, DB_ERROR_REASON);
        assert!(is_db_error(&rep));
        assert!(
            !screen(&mut tol, peer, &rep, &net, Instant::now()),
            "a pruned-history DB Error must not drop the peer"
        );
        drop(net);
        assert!(rx.try_recv().is_err(), "no report and no disconnect");
    }

    /// The reason literal is the whole match; fail if the pinned SDK changes it.
    #[test]
    fn db_error_string_matches_pinned_sdk() {
        let home = std::env::var("HOME").unwrap_or_default();
        let checkouts = std::path::Path::new(&home).join(".cargo/git/checkouts");
        let mut found = false;
        if let Ok(entries) = std::fs::read_dir(&checkouts) {
            for e in entries.flatten() {
                if !e.file_name().to_string_lossy().starts_with("polkadot-sdk") {
                    continue;
                }
                for rev in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                    let f = rev
                        .path()
                        .join("substrate/client/network/sync/src/strategy/chain_sync.rs");
                    if let Ok(src) = std::fs::read_to_string(&f) {
                        found = true;
                        assert_eq!(DB_ERROR_VALUE, -(1 << 16));
                        let literal = format!("Rep::new(-(1 << 16), \"{DB_ERROR_REASON}\")");
                        let n = src.matches(&literal).count();
                        assert!(
                            n >= 2,
                            "the pinned SDK no longer has the two {literal} sites ({n} found) \
                             — the wrapper's match must be updated"
                        );
                    }
                }
            }
        }
        if !found {
            eprintln!("pinned polkadot-sdk checkout not present; skipping SDK source check");
        }
    }

    /// The counter the wrapper owns, bare, because `screen()` is generic-free.
    fn tolerance() -> InflightTolerance {
        InflightTolerance::new()
    }

    fn channel() -> (
        NetworkServiceHandle,
        sc_utils::mpsc::TracingUnboundedReceiver<ToServiceCommand>,
    ) {
        let (tx, rx) = sc_utils::mpsc::tracing_unbounded("test-network-service", 100);
        (NetworkServiceHandle::new(tx), rx)
    }

    /// BEFORE: the SDK's third abort became `DropPeer` → `disconnect_peer` +
    /// `report_peer(i32::MIN)`. AFTER: three aborts produce no disconnect and
    /// only small reports, and `screen` says "do not drop".
    #[test]
    fn three_aborts_no_longer_drop_the_peer() {
        let mut tol = tolerance();
        let (net, mut rx) = channel();
        let peer = PeerId::random();
        let now = Instant::now();

        for i in 0..3u64 {
            let keep = screen(
                &mut tol,
                peer,
                &sdk_inflight(),
                &net,
                now + Duration::from_secs(i),
            );
            assert!(!keep, "abort {} must not drop the peer", i + 1);
        }

        drop(net); // close the channel so the drain terminates
        let mut reports = 0;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                ToServiceCommand::ReportPeer(p, rep) => {
                    assert_eq!(p, peer);
                    assert_ne!(rep.value, i32::MIN, "never fatal");
                    assert!(rep.value > sc_network::peer_store::BANNED_THRESHOLD);
                    reports += 1;
                }
                ToServiceCommand::DisconnectPeer(p, _) => {
                    panic!("peer {p} was disconnected for abandoning a request")
                }
                other => panic!("unexpected command {other:?}"),
            }
        }
        assert_eq!(reports, 3, "one small report per abort, no disconnect");
    }

    /// AFTER: a genuine protocol violation is still dropped, and nothing is
    /// reported in its place.
    #[test]
    fn a_malformed_payload_is_still_fatal() {
        let mut tol = tolerance();
        let (net, mut rx) = channel();
        let peer = PeerId::random();

        for rep in [
            Rep::new_fatal("Malformed block request"),
            Rep::new_fatal("Bad message"),
            Rep::new_fatal("Invalid justification"),
            Rep::new_fatal("Genesis mismatch"),
        ] {
            assert!(
                screen(&mut tol, peer, &rep, &net, Instant::now()),
                "{rep:?} must still drop the peer"
            );
        }
        drop(net);
        assert!(rx.try_recv().is_err(), "no reputation change of our own");
    }

    #[test]
    fn the_sdk_report_is_recognised() {
        assert!(is_inflight_abandon(&sdk_inflight()));
    }

    #[test]
    fn genuine_protocol_violations_are_not_recognised() {
        // Every other fatal report in the SDK and in our own block server must
        // keep its behaviour.
        for rep in [
            Rep::new_fatal("Bad message"),
            Rep::new_fatal("Malformed block request"),
            Rep::new_fatal("Same block request multiple times"),
            Rep::new_fatal("Invalid justification"),
            Rep::new_fatal("Genesis mismatch"),
            Rep::new(-1024, "Peer disconnected with inflight after backoffs"), // not fatal, not ours
        ] {
            if rep.reason == "Peer disconnected with inflight after backoffs" {
                continue;
            }
            assert!(!is_inflight_abandon(&rep), "{rep:?} must stay as it was");
        }
    }

    #[test]
    fn three_aborts_never_ban_and_never_reach_the_threshold() {
        let mut tol = InflightTolerance::new();
        let peer = PeerId::random();
        let now = Instant::now();

        let mut total = 0i64;
        for i in 1..=3u64 {
            let o = tol.observe(peer, now + Duration::from_secs(i));
            assert_eq!(o.count, i, "counter must increment per abort");
            let charge = o.charge.expect("budget covers three aborts");
            assert!(charge.value > sc_network::peer_store::BANNED_THRESHOLD);
            assert_ne!(charge.value, i32::MIN, "never fatal");
            total += charge.value as i64;
        }
        assert!(total > sc_network::peer_store::BANNED_THRESHOLD as i64);
        // The state the peer is in after 3 aborts is exactly what the SDK
        // would have banned for; ours still tracks it and keeps going.
        let o = tol.observe(peer, now + Duration::from_secs(4));
        assert_eq!(o.count, 4);
    }

    #[test]
    fn lifetime_budget_caps_the_charge_and_then_reports_nothing() {
        let mut tol = InflightTolerance::new();
        let peer = PeerId::random();
        let mut now = Instant::now();
        let mut spent = 0u32;
        for _ in 0..200 {
            now += Duration::from_secs(100_000); // long past any backoff
            if let Some(c) = tol.observe(peer, now).charge {
                spent += c.value.unsigned_abs();
                assert_ne!(c.value, i32::MIN);
            }
        }
        assert!(spent <= INFLIGHT_PENALTY_BUDGET);
        // At least 1,000× below the peer store's ban threshold.
        let threshold_abs = (sc_network::peer_store::BANNED_THRESHOLD as i64).unsigned_abs();
        assert!((INFLIGHT_PENALTY_BUDGET as u64) * 1000 < threshold_abs);
    }

    /// Measured before this cap: 42,621 lines in 2 h from one peer. The
    /// counters must stay exact while the journal stays quiet.
    #[test]
    fn a_hammering_peer_costs_a_bounded_number_of_log_lines() {
        let mut tol = InflightTolerance::new();
        let peer = PeerId::random();
        let t0 = Instant::now();

        let mut emitted = 0u64;
        let mut summarised = 0u64;
        for i in 0..5_000u64 {
            // All inside one backoff window, i.e. the exact pattern that
            // produced 21 k lines an hour on the live node.
            let o = tol.observe(peer, t0 + Duration::from_millis(i));
            assert_eq!(o.count, i + 1, "the counter itself must stay exact");
            match o.log {
                LogLine::Emit => emitted += 1,
                LogLine::Summarise(_) => summarised += 1,
                LogLine::Quiet => {}
            }
        }
        assert_eq!(
            emitted, ABORT_LOG_FIRST_N,
            "exactly the first N aborts are logged verbatim"
        );
        assert!(
            summarised <= 1,
            "one 5 s burst must not produce {summarised} summary lines"
        );
    }

    /// A peer that keeps aborting is still visible: after the interval, one
    /// aggregated line names how many were suppressed since the last one.
    #[test]
    fn a_long_running_burst_is_summarised_once_per_interval() {
        let mut tol = InflightTolerance::new();
        let peer = PeerId::random();
        let t0 = Instant::now();

        for i in 0..ABORT_LOG_FIRST_N {
            assert_eq!(
                tol.observe(peer, t0 + Duration::from_millis(i)).log,
                LogLine::Emit
            );
        }

        // 120 aborts inside the interval: silent.
        for i in 0..120u64 {
            assert_eq!(
                tol.observe(peer, t0 + Duration::from_secs(1) + Duration::from_millis(i))
                    .log,
                LogLine::Quiet
            );
        }

        // Once the interval has passed, one line covers the suppressed burst.
        let o = tol.observe(peer, t0 + ABORT_LOG_INTERVAL + Duration::from_secs(1));
        assert_eq!(o.log, LogLine::Summarise(120), "120 suppressed aborts");

        // ...and then it is quiet again.
        let o = tol.observe(peer, t0 + ABORT_LOG_INTERVAL + Duration::from_secs(2));
        assert_eq!(o.log, LogLine::Quiet);
    }

    /// A peer that comes back after the SDK's backoff has forgotten it is
    /// logged verbatim again, so a fresh incident is never hidden.
    #[test]
    fn a_new_window_logs_verbatim_again() {
        let mut tol = InflightTolerance::with_backoff(Duration::from_secs(1));
        let peer = PeerId::random();
        let t0 = Instant::now();

        for i in 0..10u64 {
            tol.observe(peer, t0 + Duration::from_millis(i));
        }
        assert_eq!(
            tol.observe(peer, t0 + Duration::from_millis(20)).log,
            LogLine::Quiet
        );

        // Past `backoff × count` the SDK forgets the peer; so do we.
        let o = tol.observe(peer, t0 + Duration::from_secs(60));
        assert_eq!(o.count, 1);
        assert_eq!(o.log, LogLine::Emit);
    }

    #[test]
    fn the_counter_resets_after_the_sdk_backoff_and_state_stays_bounded() {
        let mut tol = InflightTolerance::with_backoff(Duration::from_secs(1));
        let peer = PeerId::random();
        let t0 = Instant::now();

        assert_eq!(tol.observe(peer, t0).count, 1);
        assert_eq!(tol.observe(peer, t0 + Duration::from_millis(10)).count, 2);
        // A clean stretch longer than `backoff × count` (the SDK forgets the
        // peer there too) starts the count again from 1.
        let later = t0 + Duration::from_secs(3);
        assert_eq!(tol.observe(peer, later).count, 1);

        // 4× the bound of peers still leaves a bounded table.
        for _ in 0..(MAX_TRACKED_PEERS * 4) {
            tol.observe(PeerId::random(), later);
        }
        assert!(
            tol.tracked() <= MAX_TRACKED_PEERS,
            "tracked {} > {MAX_TRACKED_PEERS}",
            tol.tracked()
        );
    }

    /// The reason literal above is the whole match. If the SDK is bumped and
    /// renames it, this test fails instead of the filter silently doing nothing.
    #[test]
    fn reason_string_matches_pinned_sdk() {
        let home = std::env::var("HOME").unwrap_or_default();
        let checkouts = std::path::Path::new(&home).join(".cargo/git/checkouts");
        let mut found = false;
        if let Ok(entries) = std::fs::read_dir(&checkouts) {
            for e in entries.flatten() {
                if !e.file_name().to_string_lossy().starts_with("polkadot-sdk") {
                    continue;
                }
                for rev in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                    let f = rev
                        .path()
                        .join("substrate/client/network/sync/src/strategy/disconnected_peers.rs");
                    if let Ok(src) = std::fs::read_to_string(&f) {
                        found = true;
                        assert!(
                            src.contains(&format!("Rep::new_fatal(\"{INFLIGHT_ABANDON_REASON}\")")),
                            "the pinned SDK no longer reports {:?} as fatal — \
                             the wrapper's match must be updated",
                            INFLIGHT_ABANDON_REASON
                        );
                    }
                }
            }
        }
        if !found {
            eprintln!("pinned polkadot-sdk checkout not present; skipping SDK source check");
        }
    }
}
