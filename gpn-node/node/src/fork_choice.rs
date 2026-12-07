//! Heaviest-chain fork choice (owner decision 2026-11-16).
//!
//! ## The failure this closes
//!
//! On 2026-11-16 box 1 was found forked at `#306,633` while the fleet was at
//! `#309,96x`. Neither `gpn_fleet` self-heal nor `gpn_snapshot heal` could see
//! it: the newest **signed** checkpoint was `#305,244`, *below* the fork. A node
//! whose fork sits above the last anchor therefore mines its own history
//! indefinitely, because every branch looks equally canonical to a fork choice
//! that only compares **height**, and the two branches were at the same height.
//!
//! The owner rejected the two obvious alternatives (2026-11-16):
//!
//! * **scheduled/hourly checkpoint signing** — that makes a publisher a
//!   dependency, and the network must not need one to agree with itself;
//! * **a witness quorum / diversity gate** — there are two public IPs today, so
//!   any diversity requirement stops mining outright.
//!
//! So fork choice is fixed instead: **a chain with greater cumulative work
//! wins**, as in Bitcoin. Authoring stays pure proof-of-work; attestation stays
//! informational. A diversity-based *sealing* gate is deferred, not designed
//! away.
//!
//! ## The three rules
//!
//! 1. **Heaviest wins.** When a peer offers a chain with the same genesis and
//!    strictly greater cumulative work, we reorg toward it. Equal work, or a
//!    peer whose work cannot be computed (a 0.3.49 peer's `gpncs/1` claim has
//!    no work field), keeps current behaviour exactly.
//! 2. **Bound the reorg.** A reorg deeper than [`MAX_REORG_DEPTH`] is *refused*,
//!    not applied: the operator gets a loud line and the snapshot/catch-up path
//!    has to do it. The constant and its reasoning are below.
//! 3. **Never seal a losing branch.** While a heavier known chain is pending or
//!    refused-as-deep, the node pauses sealing (`gpn-forked` marker), exactly
//!    like the existing 0-peer `gpn-isolated` guard.
//!
//! ## No primary override (row 381, 2026-12-05)
//!
//! The single-writer bootstrap stance (`PRIMARY_AUTHORITATIVE`, owner
//! constraint 2026-11-16) is **removed**. Measured live 2026-12-05 20:26 PT
//! with box 1 offline: this node held #421,293 (work 108,361,115,359) while
//! box 3 held #421,218 (work 121,997,446,369) — a strictly heavier branch 75
//! blocks shorter — and this node refused it with
//! `reorg=refused:primary-authoritative`. Consensus was therefore decided by
//! which node refused to reorg, not by work: two authorities sealed their own
//! chains for ~250 blocks (row 380). Whichever branch is canonical is now
//! decided by cumulative work alone, bounded only by [`MAX_REORG_DEPTH`].
//!
//! ## What "work" means here
//!
//! `pallet-gpu-pow::Difficulty` stores a **target** (higher = easier), retargeted
//! every `DifficultyAdjustmentWindow` from that branch's own timestamps. The work
//! of one block is therefore `2^256 / target`, and the cumulative work of a
//! branch is the sum over its blocks — [`block_work`] / [`cumulative`]. Height is
//! never used as a proxy for work; height only enters as the *reorg depth*.
//!
//! ## Honest limitation
//!
//! The reorg depth is computed from the two announced tips (`ours - theirs`).
//! That is a **provable floor** on how many of our blocks would be reverted: the
//! common ancestor cannot be above the shorter chain's tip. When the peer's tip
//! is at or above ours the floor is zero, and the actual depth is only known to
//! the sync engine once it has the fork's headers. The bound is therefore
//! enforced on what the claim can prove; the anchor gate
//! ([`crate::sync_source`]) independently prevents auto-crossing signed
//! history. This is deliberately not presented as a full ancestor proof.

use sp_core::U256;

/// Maximum number of our own blocks a reorg may revert without operator
/// action, before the node refuses and demands the snapshot/catch-up path.
///
/// **288 blocks** is the long-standing Bitcoin convention, and it fits GPN's
/// cadence: `TargetBlockTime` is 15 s and `DifficultyAdjustmentWindow` is 45
/// blocks, so 288 is 6.4 retarget windows (~72 minutes). That is comfortably
/// longer than any ordinary partition or restart blip that *should* heal by
/// itself, and far shorter than the multi-thousand-block private history that
/// stranded box 1 (a 4,700-block unanchored tail) — which is precisely the case
/// that must stop and say why instead of silently discarding sealed blocks.
///
/// Chosen over "any depth" because an automatic deep reorg can erase hours of
/// sealed, rewarded blocks with no operator in the loop; chosen over a small
/// number (e.g. 12) because a normal network partition can exceed that and then
/// the fleet would wedge waiting for a human.
pub const MAX_REORG_DEPTH: u64 = 288;

/// The proof-of-work value of one block sealed against `target`.
///
/// GPN's difficulty is a **target** (higher = easier), so a block's work is
/// `2^256 / target`. Targets are bounded by the runtime (`MinDifficulty` =
/// 2^204 .. `MaxDifficulty`), so a single block's work is at most 2^52 and the
/// sum for any real chain fits comfortably in `u128` (2^116 at 2^64 blocks).
/// Saturates rather than wraps: a nonsense target must never look like free
/// work.
pub fn block_work(target: U256) -> u128 {
    if target.is_zero() {
        return u128::MAX;
    }
    // `U256::MAX / target` is `floor(2^256-1 / target)`; the +1 keeps the
    // ideal 2^256/target without overflowing (target >= MinDifficulty here).
    let work = (U256::MAX / target).saturating_add(U256::one());
    if work > U256::from(u128::MAX) {
        u128::MAX
    } else {
        work.low_u128()
    }
}

/// Sum of [`block_work`] over a branch. Saturating: absurd input degrades to
/// "very heavy", never to a wrapped small number that would lose a fork.
pub fn cumulative<I: IntoIterator<Item = U256>>(targets: I) -> u128 {
    targets
        .into_iter()
        .fold(0u128, |acc, t| acc.saturating_add(block_work(t)))
}

/// One node's announced tip, as far as fork choice is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    pub genesis: String,
    pub height: u64,
    pub hash: String,
    /// Cumulative work, when the peer speaks `gpncs/2`. `None` = a 0.3.49
    /// `gpncs/1` claim: work unavailable, and fork choice keeps current
    /// behaviour (owner rule).
    pub work: Option<u128>,
}

/// What to do about one peer's claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Leave chain selection alone (and why).
    Keep(KeepReason),
    /// Follow the peer's heavier branch. `depth` is the provable reverted-block
    /// floor (`ours.height - theirs.height`).
    Reorg { depth: u64 },
    /// A heavier chain exists but must not be applied automatically.
    Refused { reason: RefuseReason, depth: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// A different genesis is a different network, never a heavier branch.
    DifferentGenesis,
    /// One side did not announce work (or announced zero): not comparable.
    WorkUnavailable,
    /// The peer is strictly ahead: that is ordinary forward sync by height, not
    /// a fork being resolved. The sync engine handles it as it always has.
    PeerAhead,
    /// Our chain is at least as heavy (or is the same tip). Ties keep the tip.
    NotHeavier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefuseReason {
    /// Deeper than [`MAX_REORG_DEPTH`]: needs the snapshot/catch-up path.
    DeepFork,
}

impl KeepReason {
    pub fn slug(self) -> &'static str {
        match self {
            KeepReason::DifferentGenesis => "different-genesis",
            KeepReason::WorkUnavailable => "work-unavailable",
            KeepReason::PeerAhead => "peer-ahead",
            KeepReason::NotHeavier => "not-heavier",
        }
    }
}

impl RefuseReason {
    pub fn slug(self) -> &'static str {
        match self {
            RefuseReason::DeepFork => "deep-fork",
        }
    }
}

impl Decision {
    /// Must sealing stop? True while a heavier branch is known but not (yet)
    /// ours: pending apply, or refused as too deep.
    pub fn pauses_sealing(self) -> bool {
        matches!(
            self,
            Decision::Reorg { .. }
                | Decision::Refused {
                    reason: RefuseReason::DeepFork,
                    ..
                }
        )
    }

    /// Deeper than the warning threshold? Row 383: this gates a log line, not
    /// a reorg — Bitcoin has no depth rule.
    pub fn is_deep(self) -> bool {
        matches!(self, Decision::Reorg { depth } if depth > MAX_REORG_DEPTH)
    }

    /// Stable text for the log line and tests.
    pub fn result_slug(self) -> &'static str {
        match self {
            Decision::Keep(r) => r.slug(),
            Decision::Reorg { .. } => "accepted",
            Decision::Refused { reason, .. } => reason.slug(),
        }
    }
}

/// The whole fork-choice decision, in one pure place.
pub fn evaluate(ours: &Tip, theirs: &Tip) -> Decision {
    if ours.genesis != theirs.genesis {
        return Decision::Keep(KeepReason::DifferentGenesis);
    }
    let (Some(our_work), Some(their_work)) = (ours.work, theirs.work) else {
        return Decision::Keep(KeepReason::WorkUnavailable);
    };
    if ours.height == theirs.height && ours.hash == theirs.hash {
        // Same tip: nothing to choose, whatever small difference a windowed
        // work metric shows between two nodes looking at the same block.
        return Decision::Keep(KeepReason::NotHeavier);
    }
    if their_work <= our_work {
        return Decision::Keep(KeepReason::NotHeavier);
    }
    // A peer that is strictly ahead is ordinary forward sync, not a fork this
    // rule resolves: the height-based sync engine already follows it.
    if theirs.height > ours.height {
        return Decision::Keep(KeepReason::PeerAhead);
    }
    // A provable floor on reverted blocks: the common ancestor is at or below
    // the shorter tip.
    // Bitcoin has no depth rule: a strictly heavier chain wins however deep the
    // reorg goes. Refusing beyond MAX_REORG_DEPTH is what kept a ~4,300-block
    // partition permanent (measured 2026-12-05/06): each node refused the other
    // for depth, so work was never compared. Depth is now a warning: the reorg
    // happens and the caller logs `deep-reorg`.
    let depth = ours.height.saturating_sub(theirs.height);
    Decision::Reorg { depth }
}

/// The whole decision, plus the one fact the numbers cannot carry: whether the
/// peer's announced tip is a block we already hold.
///
/// Row 383 residual, measured live 2026-12-06 22:43–23:10 PT: the Linux node and
/// box 3 diverged at #427515 while both kept sealing, and every 30 s the log said
/// `chain-state: peer … is ahead at #427536 (ours #427525) — syncing from it` and
/// nothing happened, for as long as the peer stayed taller. `evaluate` answered
/// `Keep(PeerAhead)` there because a taller tip was assumed to be ordinary
/// forward sync, which the height-based sync engine performs. That assumption is
/// false for a peer on a different branch: the sync engine only counts
/// sync-session peers (rows 384/385 — `system_health` read `peers: 0` on that
/// connected node the whole time), so a fork that is *taller* than ours was
/// neither followed by the sync engine nor requested by fork choice. The fork
/// only healed when the peer's tip happened to be caught up by a burst
/// (`22:52:43 reorg=accepted depth=0`) or by a restart.
///
/// So: a tip we hold is forward sync, and stays `Keep(PeerAhead)`. A tip we do
/// not hold, carrying strictly more work, is a fork — decided by work like every
/// other fork, which makes the caller issue the sanctioned fork request. The
/// depth is not guessed: the provable floor of reverted blocks is 0, because the
/// common ancestor is somewhere at or below our tip and one claim cannot say
/// where.
///
/// `theirs_held == None` (hash did not decode, lookup failed) is never evidence
/// and keeps the old behaviour.
pub fn evaluate_with_hold(ours: &Tip, theirs: &Tip, theirs_held: Option<bool>) -> Decision {
    let decision = evaluate(ours, theirs);
    if theirs_held == Some(false)
        && theirs.height > ours.height
        && matches!(decision, Decision::Keep(KeepReason::PeerAhead))
    {
        return Decision::Reorg { depth: 0 };
    }
    decision
}

/// The work we are allowed to announce (and to compare with) for a given tip.
///
/// The cumulative-work index is recomputed every 30 s, while a node that is
/// syncing has a *different* best block several times a second. Announcing the
/// cached number next to the current height is therefore a claim about a chain
/// that carries that work — and it was measured on 2026-11-24 (box 3, 0.3.74,
/// row 194) to produce exactly that lie: a node syncing up our chain announced
/// `best=#192 work=1730389292` — the work of its own abandoned #229 branch —
/// and the peer answered `fork-choice: work ours=573890 theirs=1730389292 …
/// reorg=accepted depth=95` and then could do nothing with it, because the tip
/// it had been pointed at was a block it already held.
///
/// So the work travels only with the tip it was computed for: a claim whose
/// height or hash no longer matches the cached measurement announces no work at
/// all (the `gpncs/2` field is omitted, i.e. the peer sees `gpncs/1` and fork
/// choice keeps current behaviour — the owner rule for unavailable work).
pub fn work_for_tip(
    measured: Option<(u64, &str, u128)>,
    height: u64,
    best_hash: &str,
) -> Option<u128> {
    match measured {
        Some((h, hash, work)) if h == height && hash == best_hash => Some(work),
        _ => None,
    }
}

/// The pending-fork entry for a peer after one of its claims.
///
/// Row 262 (measured on 0.3.75, box 3, 2026-11-24 17:26:15 PT): `pending[peer]
/// = deep-fork` was written by a refusal (ours #692, theirs #53, `depth=633`),
/// and the peer's *next* announce carried no work figure — row 194's rule,
/// because the cached measurement belongs to a different tip — so `evaluate`
/// answered `Keep(WorkUnavailable)` and the caller deleted the entry.
/// `gpn-forked` then vanished ~23 s later while that heavier branch was still
/// there, and sealing resumed underneath a fork that had not gone away.
///
/// So a `DeepFork` refusal survives a claim that measures nothing: an
/// unmeasured claim is not evidence that the heavier branch is gone. It is
/// released by
/// - a claim whose tip is a block we hold (the peer is on our own chain), or
/// - a claim that *does* measure the fork and answers not-heavier (the branch
///   no longer threatens us), or
/// - the link closing (the caller drops the entry on stream close).
///
/// Row 262, second measurement (box 3, 0.3.76, 2026-11-24 22:15:10.770 PT, run
/// `e176n`): the hold *was* inserted and *was* held across the work-less
/// claim, then died 56 s later when the same peer announced
/// `#769 (ours #692, same genesis)` — `Keep(PeerAhead)`. A peer that is ahead by
/// height is normally ordinary forward sync (`sync_source`), but for a peer we
/// have just refused as `DeepFork` it is the same heavier branch, now taller, and
/// releasing there resumed sealing underneath it (ours mined #692 → #779 while
/// their branch grew past #854). "Ahead" is therefore only a release once the
/// announced tip is a block we hold, i.e. its chain has actually landed here.
///
/// Other reasons keep the old per-claim behaviour: only `DeepFork` is held,
/// because only `DeepFork` names a fork that outlives one announcement.
pub fn next_pending(
    previous: Option<&str>,
    decision: Decision,
    peer_tip_held: bool,
) -> Option<&'static str> {
    if decision.pauses_sealing() {
        return Some(decision.result_slug());
    }
    let holding_deep_fork = previous == Some(RefuseReason::DeepFork.slug());
    if holding_deep_fork
        && !peer_tip_held
        && matches!(
            decision,
            Decision::Keep(KeepReason::WorkUnavailable) | Decision::Keep(KeepReason::PeerAhead)
        )
    {
        return Some(RefuseReason::DeepFork.slug());
    }
    None
}

/// The one INFO line per state change, shape fixed by the owner:
/// `work ours=X theirs=Y peer=P; reorg=<accepted/refused:reason>`.
/// Row 381(a) adds the old→new head and the work delta on the same line, so a
/// reorg that is followed later can be attributed from the log alone.
pub fn line(ours: &Tip, theirs: &Tip, peer: &str, decision: Decision) -> String {
    let show = |w: Option<u128>| match w {
        Some(w) => w.to_string(),
        None => "unavailable".to_string(),
    };
    let outcome = match decision {
        Decision::Keep(r) => format!("keep:{}", r.slug()),
        Decision::Reorg { depth } => format!("accepted depth={depth}"),
        Decision::Refused { reason, depth } => {
            format!("refused:{} depth={depth}", reason.slug())
        }
    };
    let delta = match (ours.work, theirs.work) {
        (Some(o), Some(t)) if t >= o => format!(" delta=+{}", t - o),
        (Some(o), Some(t)) => format!(" delta=-{}", o - t),
        _ => " delta=unavailable".to_string(),
    };
    format!(
        "work ours={} theirs={} peer={peer}; reorg={outcome}; head #{} {} -> #{} {}{delta}",
        show(ours.work),
        show(theirs.work),
        ours.height,
        ours.hash,
        theirs.height,
        theirs.hash,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENESIS: &str = "0xb8e4636a00000000000000000000000000000000000000000000000000000001";
    const OTHER: &str = "0xdeadbeef00000000000000000000000000000000000000000000000000000002";
    const H1: &str = "0x1111111100000000000000000000000000000000000000000000000000000001";
    const H2: &str = "0x2222222200000000000000000000000000000000000000000000000000000002";

    fn tip(genesis: &str, height: u64, hash: &str, work: Option<u128>) -> Tip {
        Tip {
            genesis: genesis.into(),
            height,
            hash: hash.into(),
            work,
        }
    }

    #[test]
    fn a_heavier_chain_wins_and_is_accepted() {
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 100, H2, Some(1_001));
        let d = evaluate(&ours, &theirs);
        assert_eq!(d, Decision::Reorg { depth: 0 });
        assert!(d.pauses_sealing());
        assert!(line(&ours, &theirs, "peer-A", d).contains("reorg=accepted"));
        assert!(line(&ours, &theirs, "peer-A", d)
            .starts_with("work ours=1000 theirs=1001 peer=peer-A;"));
    }

    #[test]
    fn equal_work_changes_nothing() {
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 120, H2, Some(1_000)); // taller, same work
        assert_eq!(
            evaluate(&ours, &theirs),
            Decision::Keep(KeepReason::NotHeavier)
        );
        // And a lighter one obviously does nothing.
        let lighter = tip(GENESIS, 130, H2, Some(999));
        assert_eq!(
            evaluate(&ours, &lighter),
            Decision::Keep(KeepReason::NotHeavier)
        );
    }

    #[test]
    fn work_that_cannot_be_computed_changes_nothing() {
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let no_work = tip(GENESIS, 200, H2, None);
        assert_eq!(
            evaluate(&ours, &no_work),
            Decision::Keep(KeepReason::WorkUnavailable)
        );
        let ours_unknown = tip(GENESIS, 100, H1, None);
        let heavy = tip(GENESIS, 100, H2, Some(9_999));
        assert_eq!(
            evaluate(&ours_unknown, &heavy),
            Decision::Keep(KeepReason::WorkUnavailable)
        );
    }

    #[test]
    fn a_different_genesis_is_never_heavier() {
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(OTHER, 1_000, H2, Some(u128::MAX));
        assert_eq!(
            evaluate(&ours, &theirs),
            Decision::Keep(KeepReason::DifferentGenesis)
        );
        assert!(!evaluate(&ours, &theirs).pauses_sealing());
    }

    #[test]
    fn a_reorg_deeper_than_the_bound_is_applied_and_flagged_deep() {
        let ours = tip(GENESIS, MAX_REORG_DEPTH + 1 + 50, H1, Some(1_000));
        let theirs = tip(GENESIS, 50, H2, Some(5_000));
        let d = evaluate(&ours, &theirs);
        assert_eq!(
            d,
            Decision::Reorg {
                depth: MAX_REORG_DEPTH + 1
            }
        );
        // Row 383 removed the depth refusal: a deep reorg is applied exactly
        // like a shallow one, so it pauses sealing only while it is pending —
        // the same `pauses_sealing()` any `Reorg` has (rule 3 in the module
        // docs), never the old indefinite `Refused{DeepFork}` freeze.
        assert!(
            d.pauses_sealing(),
            "a pending reorg pauses; it does not freeze"
        );
        assert!(d.is_deep());
        let text = line(&ours, &theirs, "peer-B", d);
        assert!(text.contains("reorg=accepted"), "{text}");
    }

    #[test]
    fn the_bound_itself_is_still_accepted() {
        // Exactly MAX_REORG_DEPTH is shallow by the rule; MAX+1 is not.
        let ours = tip(GENESIS, 500, H1, Some(1_000));
        let theirs = tip(GENESIS, 500 - MAX_REORG_DEPTH, H2, Some(2_000));
        assert_eq!(
            evaluate(&ours, &theirs),
            Decision::Reorg {
                depth: MAX_REORG_DEPTH
            }
        );
    }

    #[test]
    fn a_strictly_heavier_peer_chain_wins_even_over_the_primary() {
        // Row 381, measured live 2026-12-05 20:26 PT: ours #421293 work
        // 108,361,115,359 vs theirs #421218 work 121,997,446,369 — the peer's
        // branch is strictly heavier and 75 blocks shorter. It must be
        // followed: willingness to reorg is decided by work (bounded by
        // MAX_REORG_DEPTH), never by which node announced it.
        let ours = tip(GENESIS, 421_293, H1, Some(108_361_115_359));
        let theirs = tip(GENESIS, 421_218, H2, Some(121_997_446_369));
        let d = evaluate(&ours, &theirs);
        assert_eq!(d, Decision::Reorg { depth: 75 });
        assert!(line(&ours, &theirs, "peer-box3", d).contains("reorg=accepted depth=75"));
    }

    #[test]
    fn a_heavier_branch_wins_whatever_peer_announces_it() {
        // The primary-override tests went with the rule (row 381): a heavier
        // branch from any peer is followed, and the log names the outcome.
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 100, H2, Some(99_999));
        let d = evaluate(&ours, &theirs);
        assert_eq!(d, Decision::Reorg { depth: 0 });
        assert!(d.pauses_sealing());
    }

    #[test]
    fn a_peer_strictly_ahead_is_forward_sync() {
        // A claim strictly ahead is ordinary sync, not a reorg; the
        // height-based engine handles it.
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 120, H2, Some(2_000));
        assert_eq!(
            evaluate(&ours, &theirs),
            Decision::Keep(KeepReason::PeerAhead)
        );
    }

    #[test]
    fn a_taller_heavier_branch_we_do_not_hold_is_adopted() {
        // Row 383 residual (live, 2026-12-06 22:43–23:10 PT): both nodes sealing
        // on divergent branches; the peer taller at every tick, so `evaluate`
        // said PeerAhead and the branch was never requested — 10+ blocks apart
        // for as long as the gap stayed positive. A tip we do not hold is not
        // forward sync: it is the heavier branch, and it must be adopted.
        let ours = tip(GENESIS, 427_525, H1, Some(52_062_317_079));
        let theirs = tip(GENESIS, 427_536, H2, Some(52_673_230_549));
        let d = evaluate_with_hold(&ours, &theirs, Some(false));
        assert_eq!(d, Decision::Reorg { depth: 0 });
        assert!(d.pauses_sealing(), "adopting a branch must pause sealing");
        assert!(line(&ours, &theirs, "peer-box3", d).contains("reorg=accepted depth=0"));
    }

    #[test]
    fn a_taller_branch_we_already_hold_is_forward_sync() {
        // Ordinary catch-up: the peer's tip is our own block, so the height-based
        // engine owns it and nothing reorgs.
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 120, H1, Some(2_000));
        assert_eq!(
            evaluate_with_hold(&ours, &theirs, Some(true)),
            Decision::Keep(KeepReason::PeerAhead)
        );
    }

    #[test]
    fn an_unknown_hold_never_turns_ahead_into_a_reorg() {
        // An undecodable hash or a failed lookup is not evidence (owner rule):
        // the old behaviour stands.
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        let theirs = tip(GENESIS, 120, H2, Some(2_000));
        assert_eq!(
            evaluate_with_hold(&ours, &theirs, None),
            Decision::Keep(KeepReason::PeerAhead)
        );
        // And a taller claim that is NOT heavier stays ours whatever the hold.
        let lighter = tip(GENESIS, 120, H2, Some(500));
        assert_eq!(
            evaluate_with_hold(&ours, &lighter, Some(false)),
            Decision::Keep(KeepReason::NotHeavier)
        );
    }

    #[test]
    fn the_same_tip_is_never_a_reorg_however_the_window_shifts() {
        let ours = tip(GENESIS, 100, H1, Some(1_000));
        // Same block, slightly different windowed work figure (e.g. the two
        // nodes' windows end one block apart in time).
        let theirs = tip(GENESIS, 100, H1, Some(1_003));
        assert_eq!(
            evaluate(&ours, &theirs),
            Decision::Keep(KeepReason::NotHeavier)
        );
    }

    #[test]
    fn deeper_targets_are_more_work_and_work_sums() {
        // Higher target = easier = less work; lower target = harder.
        let easy = U256::one() << 232usize;
        let hard = U256::one() << 231usize;
        assert!(block_work(hard) > block_work(easy));
        assert_eq!(block_work(easy), 1u128 << 24); // 2^256 / 2^232
        assert_eq!(block_work(U256::zero()), u128::MAX);
        // 3 easy blocks + 2 hard blocks = 3*2^24 + 2*2^25.
        let total = cumulative([easy, easy, easy, hard, hard]);
        assert_eq!(total, 3 * (1u128 << 24) + 2 * (1u128 << 25));
    }

    #[test]
    fn cumulative_saturates_instead_of_wrapping() {
        let zero = U256::zero();
        assert_eq!(cumulative([zero, zero]), u128::MAX);
    }

    #[test]
    fn work_is_only_claimed_for_the_tip_it_was_measured_on() {
        let h = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let other = "0x2222222222222222222222222222222222222222222222222222222222222222";
        // Exact match: the measurement is about this tip, so it may be claimed.
        assert_eq!(work_for_tip(Some((287, h, 573_890)), 287, h), Some(573_890));
        // A syncing node moved on: the number belongs to a block we no longer
        // call our best, so claiming it would describe a different chain
        // (the 2026-11-24 `best=#192 work=1730389292` lie).
        assert_eq!(work_for_tip(Some((287, h, 573_890)), 288, h), None);
        assert_eq!(work_for_tip(Some((287, h, 573_890)), 287, other), None);
        // Nothing measured yet: nothing claimed.
        assert_eq!(work_for_tip(None, 287, h), None);
    }

    #[test]
    fn a_deep_fork_refusal_outlives_a_work_less_claim() {
        // Row 262, measured on box 3 at 2026-11-24 17:26:15 PT: the refusal
        // (`ours #692`, `theirs #53`, `depth=633`) inserted `pending[peer]`
        // `=deep-fork`, and the peer's next announce — which by row 194's rule
        // carries no work figure, because the cached measurement belongs to
        // another tip — evaluated to Keep(WorkUnavailable) and deleted the
        // entry, so `gpn-forked` vanished while the heavier branch was there.
        let ours = tip(GENESIS, 692, H1, Some(1_030_915));
        let theirs = tip(GENESIS, 53, H2, Some(2_364_454));
        // Since row 383 `evaluate` never refuses on depth, so this state can no
        // longer arise from a claim; it is constructed directly to keep the
        // hold logic itself covered for any future `Refused` reason.
        let refused = Decision::Refused {
            reason: RefuseReason::DeepFork,
            depth: ours.height - theirs.height,
        };
        assert_eq!(refused.result_slug(), "deep-fork");
        let held = next_pending(None, refused, false);
        assert_eq!(held, Some("deep-fork"));

        let mut later = theirs;
        later.work = None;
        let d2 = evaluate(&ours, &later);
        assert_eq!(d2, Decision::Keep(KeepReason::WorkUnavailable));
        assert!(!d2.pauses_sealing());
        // The claim measures nothing about the fork, so the pause stays.
        assert_eq!(next_pending(held, d2, false), Some("deep-fork"));
        // A claim whose tip is a block we hold is on our own chain: fork over.
        assert_eq!(next_pending(held, d2, true), None);
        // A claim that does measure the fork and is not heavier releases it.
        let lighter = tip(GENESIS, 53, H2, Some(1_000));
        let d3 = evaluate(&ours, &lighter);
        assert_eq!(d3, Decision::Keep(KeepReason::NotHeavier));
        assert_eq!(next_pending(held, d3, false), None);
        // A peer announcing a chain ahead by height is ordinary forward sync —
        // but for a peer we just refused as deep-fork it is the same branch,
        // taller. Measured 2026-11-24 22:15:10.770 PT (run e176n, box 3): the
        // hold died on exactly this claim and sealing resumed under the fork.
        let ahead = tip(GENESIS, 700, H2, Some(9_999_999));
        let d4 = evaluate(&ours, &ahead);
        assert_eq!(d4, Decision::Keep(KeepReason::PeerAhead));
        assert!(!d4.pauses_sealing());
        assert_eq!(next_pending(held, d4, false), Some("deep-fork"));
        // It releases the moment that ahead branch is a chain we hold.
        assert_eq!(next_pending(held, d4, true), None);
        // Every other reason keeps today's behaviour: only deep-fork is sticky.
        assert_eq!(next_pending(Some("primary-authoritative"), d2, false), None);
    }

    #[test]
    fn constants_are_pinned() {
        assert_eq!(MAX_REORG_DEPTH, 288);
    }
}
