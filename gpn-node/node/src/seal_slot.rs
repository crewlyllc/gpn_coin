//! Row 389 — **the seal right**: only one authority may extend the chain at a time.
//!
//! The defect this answers, measured 2026-12-07 00:30: every node in the fleet is
//! entitled to seal every block, so a partition does not produce one chain with a
//! gap — it produces **two chains**, one on each side, and the fork-choice work
//! (rows 387/388) then spends its life healing forks that were preventable. A
//! 10-minute link blink is enough.
//!
//! # Decision: producer lease (rotation was implemented first, and it deadlocks)
//!
//! The row asks for a choice between slot-leader rotation and a checkpoint /
//! finality gadget. A finality gadget is a runtime + consensus redesign
//! (justifications, votes, a real `finalized` notion) and does not belong in a
//! patch release; `finalized #0` forever is a symptom of the absence, not a bug
//! to fix here.
//!
//! Round-robin rotation was written first and then rejected on a mechanical
//! reading of this fleet: rotation gives each authority the heights where
//! `height % n` is its index, so a node whose turn it is not must hold. With any
//! ring member unreachable — box 1 offline is routine (2026-12-05) — the chain
//! stops on that member's first slot and stays stopped until the fallback, on
//! *every* table of turns. A dead box would cost one fallback window per block.
//! Rotation prevents a fork exactly when it also prevents progress.
//!
//! What ships instead is a **lease**: the authority that authored the parent
//! block holds the right to extend it. Everyone else refuses, so a partition
//! cannot produce a second chain (the non-leader holds), and the lease is
//! broken only after [`LEASE_SILENCE_SECS`] with no new block — so a box that
//! dies cannot halt the chain for longer than that. Both nodes read the same
//! parent header, so they agree on the holder with no handshake at all.
//!
//! Cost, stated plainly: while the lease holder is alive and connected it
//! authors every block, so the other authorities do not earn block rewards (they
//! still serve AI jobs and verify). That is an economics question, filed for
//! triage, not something this module can decide.
//!
//! A held seal is a *refusal*, not a loss: the node does not search nonces for a
//! height it may not seal, exactly as it already does for `gpn-isolated` and
//! `gpn-forked`.

/// After this long with no new parent block, the lease is considered abandoned
/// and any authority may seal.
///
/// 15 minutes is chosen so a **10-minute partition cannot produce a second
/// chain** (row 389's done-when) while a dead holder still cannot halt the chain
/// forever. Shortening it re-creates the exactly-simultaneous second chain this
/// row exists to remove.
pub const LEASE_SILENCE_SECS: u64 = 900;

/// Below this recent rate the lease is treated as *slow*, not merely held
/// (row 396, 2026-12-08).
///
/// The 900 s silence window covers a holder that dies; it does not cover a
/// holder that is alive and sealing badly. Measured live: box 2 on 0.3.99 (no
/// lease code) authored every height it could, one block every 2–3 minutes, so
/// the parent was never 900 s old and the fallback never fired — the chain ran
/// at 17–27 blocks/hour instead of ~240 for as long as that box stayed up.
pub const LEASE_TAKEOVER_FLOOR_PER_HOUR: u32 = 60;

/// Past this parent age any authority may seal: a stall is worse than a fork,
/// and forks heal (rows 383/388).
pub const LEASE_STALL_SECS: u64 = 300;

/// Row 397 option B (owner 2026-12-18): how long the **same template** (the
/// parent block unchanged) may be searched without a seal before the
/// deterministic successor takes the lease.
///
/// This is deliberately independent of the average chain rate. Measured
/// 2026-12-12: a single template was searched for 449.64 s on a chain averaging
/// ~225 blocks/h — the window's rate stayed healthy, so
/// [`LEASE_TAKEOVER_FLOOR_PER_HOUR`] never fired and the successor sat idle
/// while the holder's sealer kept beating on a card it shared with another
/// process. Unproductive time on *this* template is the observable, not
/// silence (the holder kept logging every 20 s) and not the average rate.
pub const LEASE_UNPRODUCTIVE_SECS: u64 = 300;

/// What this node is allowed to do with the height on top of the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealRight {
    /// We authored the parent: submit.
    Leader,
    /// Someone else's lease is live: hold.
    Follow { holder: [u8; 32] },
    /// The parent carries no author, so no lease can be read: submit.
    Open,
    /// The holder has been silent past the lease window: any authority may seal.
    Fallback { stale_secs: u64 },
    /// The holder is alive but the chain is crawling, or the holder's node does
    /// not implement the lease at all: the deterministic successor takes over.
    Takeover { cause: TakeoverCause },
}

/// Why a healthy-looking lease was taken away (row 396).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverCause {
    /// Recent block rate below [`LEASE_TAKEOVER_FLOOR_PER_HOUR`].
    SlowChain { per_hour: u32 },
    /// The holder's node predates the lease and seals regardless of it.
    HolderWithoutLease,
    /// The same template sat unsolved past [`LEASE_UNPRODUCTIVE_SECS`].
    UnproductiveTemplate { secs: u64 },
}

impl SealRight {
    /// May this node seal under this right?
    pub fn may_seal(self) -> bool {
        match self {
            SealRight::Leader
            | SealRight::Open
            | SealRight::Fallback { .. }
            | SealRight::Takeover { .. } => true,
            SealRight::Follow { .. } => false,
        }
    }

    /// The one-line reason for the log, or `None` when the seal may go out.
    pub fn hold_reason(self) -> Option<String> {
        match self {
            SealRight::Follow { holder } => Some(format!(
                "the lease is held by 0x{} (parent author); not sealing this height",
                hex32(&holder)
            )),
            SealRight::Takeover { cause } => Some(match cause {
                TakeoverCause::SlowChain { per_hour } => {
                    format!("lease holder is slow ({per_hour} blocks/hour); taking the lease")
                }
                TakeoverCause::HolderWithoutLease => {
                    "lease holder's node does not implement the lease; taking it".to_string()
                }
                TakeoverCause::UnproductiveTemplate { secs } => format!(
                    "lease holder searched the same template for {secs}s without a seal; taking the lease"
                ),
            }),
            _ => None,
        }
    }
}

fn hex32(a: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in a.iter() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Row 400 — the marker a lease-aware node appends to the pre-runtime digest
/// payload, right after its 32-byte payout account.
///
/// Without it the seal gate cannot tell a holder that honours the lease from one
/// whose node predates it: both stamp a bare 32-byte author, and a pre-lease
/// holder seals every height at its own pace (measured: box 2 on 0.3.99 authored
/// 110 blocks/hour while both 0.3.102 authorities held), so
/// [`TakeoverCause::HolderWithoutLease`] was dead code — `decide_with` was only
/// ever called with `None`.
///
/// The marker rides *inside* the existing digest payload rather than in a new
/// digest item, so a reader that only wants the author keeps reading the first
/// 32 bytes unchanged (the runtime's `GpnPowAuthor::find_author` does exactly
/// that, and needs no rebuild or spec bump).
pub const LEASE_MARKER: &[u8; 8] = b"gpnlease";

/// 32-byte author + [`LEASE_MARKER`].
pub const LEASE_DIGEST_LEN: usize = 32 + LEASE_MARKER.len();

/// The pre-runtime payload a lease-aware node stamps into every block it authors.
pub fn lease_digest_payload(author: [u8; 32]) -> Vec<u8> {
    let mut v = Vec::with_capacity(LEASE_DIGEST_LEN);
    v.extend_from_slice(&author);
    v.extend_from_slice(LEASE_MARKER);
    v
}

/// Row 400 — does the node that authored this block honour the lease?
///
/// * `Some(true)` — the payload carries [`LEASE_MARKER`].
/// * `Some(false)` — a bare 32-byte payload: the holder predates the lease and
///   seals regardless of it.
/// * `None` — an unexpected shape (e.g. the 33-byte form seen on the live chain
///   in 2026-12-08's raw SCALE read). Nothing is taken over on a shape we do not
///   understand; the 900 s silence window still frees the lease.
pub fn lease_support_from_pow_pre_runtime(data: &[u8]) -> Option<bool> {
    if data.len() == LEASE_DIGEST_LEN && &data[32..] == LEASE_MARKER {
        return Some(true);
    }
    if data.len() == 32 {
        return Some(false);
    }
    None
}

/// Row 400 — the lease view of one header: `(holder, holder_supports_lease)`.
///
/// This is the *wiring*: both `header_author` (who holds the lease) and the
/// gate's `holder_supports_lease` argument come from here, over the same digest
/// item, so the value `decide_with` sees is derived from the chain and not a
/// hard-coded `None`.
pub fn lease_view_from_digests<'a, I>(digests: I) -> (Option<[u8; 32]>, Option<bool>)
where
    I: IntoIterator<Item = (sp_runtime::ConsensusEngineId, &'a [u8])>,
{
    for (id, data) in digests {
        if id == sp_consensus_pow::POW_ENGINE_ID {
            let holder = author_from_pow_pre_runtime(data);
            let supports = lease_support_from_pow_pre_runtime(data);
            return (holder, supports);
        }
    }
    (None, None)
}

/// The author carried by a `PreRuntime(POW_ENGINE_ID, data)` digest item.
///
/// Measured on the live chain 2026-12-08 (block 433003, re-checked after row 391
/// claimed the opposite): the digest item's raw bytes are
/// `0x06 || pow_ || 0x80 || author32` — `0x06` is the SCALE variant tag for
/// `PreRuntime`, `0x80` is the SCALE **compact length** of the `Vec<u8>` (32), and
/// the bytes the runtime actually receives are the trailing 32-byte account.
/// So `GpnPowAuthor::find_author`'s `data[..32]` reads the correct author, and
/// `BlocksAuthored` counts the real miner (`state_getKeys` over the storage
/// prefix lists six real accounts, none prefixed `0x80`). Row 391's "33-byte
/// data / phantom account" was a misread of that length prefix.
///
/// This parser still accepts a bare 32-byte item and, defensively, any longer
/// item by taking its tail, so a future digest shape with a real leading tag
/// would compare like with like.
pub fn author_from_pow_pre_runtime(data: &[u8]) -> Option<[u8; 32]> {
    let bytes: &[u8] = match data.len() {
        // Row 400: a lease-aware payload is author + marker; the author is the
        // head, not the tail (the tail is the marker).
        LEASE_DIGEST_LEN if &data[32..] == LEASE_MARKER => &data[..32],
        32 => &data[..32],
        n if n > 32 => &data[n - 32..],
        _ => return None,
    };
    let mut b = [0u8; 32];
    b.copy_from_slice(bytes);
    Some(b)
}

/// The decision, as a pure function of what both nodes can read from the chain.
///
/// * `me` — this node's payout account (`None`: no identity, never silenced).
/// * `parent_author` — the author stamped in the parent block's pre-runtime
///   digest (`None`: legacy/foreign block, no lease readable).
/// * `parent_age_secs` — how long ago the parent block was authored.
pub fn decide(
    me: Option<[u8; 32]>,
    parent_author: Option<[u8; 32]>,
    parent_age_secs: u64,
) -> SealRight {
    let Some(me) = me else {
        return SealRight::Open;
    };
    let Some(holder) = parent_author else {
        return SealRight::Open;
    };
    if holder == me {
        return SealRight::Leader;
    }
    if parent_age_secs >= LEASE_SILENCE_SECS {
        return SealRight::Fallback {
            stale_secs: parent_age_secs,
        };
    }
    SealRight::Follow { holder }
}

/// Row 396: the decision also sees how fast the chain is moving and whether the
/// holder's node can honour a lease at all.
///
/// Takeover is **deterministic**: only the lower-sorted account takes a slow
/// lease, so the fleet agrees on the successor without a vote and cannot produce
/// two blocks at one height by all taking over at once. If that account is down
/// the parent keeps ageing and [`LEASE_SILENCE_SECS`] frees everyone; a real
/// stall past [`LEASE_STALL_SECS`] frees everyone earlier, because a stalled
/// chain is worse than a fork that rows 383/388 heal.
pub fn decide_with(
    me: Option<[u8; 32]>,
    parent_author: Option<[u8; 32]>,
    parent_age_secs: u64,
    recent_per_hour: Option<u32>,
    holder_supports_lease: Option<bool>,
) -> SealRight {
    let base = decide(me, parent_author, parent_age_secs);
    if !matches!(base, SealRight::Follow { .. }) {
        return base;
    }
    let (Some(me), Some(holder)) = (me, parent_author) else {
        return base;
    };
    if holder_supports_lease == Some(false) {
        return if me < holder {
            SealRight::Takeover {
                cause: TakeoverCause::HolderWithoutLease,
            }
        } else {
            base
        };
    }
    // Row 397 option B (owner 2026-12-18): a single template searched past the
    // bound without a seal lets the deterministic successor take the lease,
    // whatever the window's average rate says. Only the lower-sorted account
    // takes it, so the fleet still agrees on one sealer per height.
    if parent_age_secs >= LEASE_UNPRODUCTIVE_SECS && me < holder {
        return SealRight::Takeover {
            cause: TakeoverCause::UnproductiveTemplate {
                secs: parent_age_secs,
            },
        };
    }
    if let Some(per_hour) = recent_per_hour {
        if per_hour < LEASE_TAKEOVER_FLOOR_PER_HOUR {
            if me < holder {
                return SealRight::Takeover {
                    cause: TakeoverCause::SlowChain { per_hour },
                };
            }
            if parent_age_secs >= LEASE_STALL_SECS {
                return SealRight::Fallback {
                    stale_secs: parent_age_secs,
                };
            }
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(byte: u8) -> [u8; 32] {
        let mut x = [0u8; 32];
        x[0] = byte;
        x
    }

    #[test]
    fn the_parent_author_holds_the_lease_and_the_other_authority_holds_its_seal() {
        let holder = a(1);
        let other = a(2);
        assert_eq!(decide(Some(holder), Some(holder), 0), SealRight::Leader);
        let theirs = decide(Some(other), Some(holder), 15);
        assert_eq!(theirs, SealRight::Follow { holder });
        assert!(!theirs.may_seal());
        let reason = theirs.hold_reason().unwrap();
        assert!(reason.contains("not sealing this height"), "{reason}");
        assert!(reason.contains("0x01"), "{reason}");
    }

    #[test]
    fn a_ten_minute_partition_never_reaches_the_lease_window() {
        // Row 389's done-when: 600 s of partition must still hold the seal.
        // 600 s of partition, and the lease window is 900 s, so the seal holds.
        const { assert!(600 < LEASE_SILENCE_SECS) };
        assert_eq!(
            decide(Some(a(2)), Some(a(1)), 600),
            SealRight::Follow { holder: a(1) }
        );
    }

    #[test]
    fn an_abandoned_lease_hands_the_chain_to_any_authority() {
        assert_eq!(
            decide(Some(a(2)), Some(a(1)), LEASE_SILENCE_SECS - 1),
            SealRight::Follow { holder: a(1) }
        );
        assert_eq!(
            decide(Some(a(2)), Some(a(1)), LEASE_SILENCE_SECS),
            SealRight::Fallback {
                stale_secs: LEASE_SILENCE_SECS
            }
        );
        assert!(decide(Some(a(2)), Some(a(1)), LEASE_SILENCE_SECS).may_seal());
    }

    #[test]
    fn the_holder_keeps_the_lease_even_when_the_parent_is_stale() {
        assert_eq!(
            decide(Some(a(1)), Some(a(1)), LEASE_SILENCE_SECS * 4),
            SealRight::Leader
        );
    }

    #[test]
    fn no_identity_or_no_parent_author_is_open() {
        assert_eq!(decide(None, Some(a(1)), 0), SealRight::Open);
        assert_eq!(decide(Some(a(2)), None, 0), SealRight::Open);
        // A node with no account must never be silenced by an identity it
        // does not have; a legacy block must not freeze every miner.
        assert!(decide(None, Some(a(1)), 0).may_seal());
        assert!(decide(Some(a(2)), None, 0).may_seal());
    }

    #[test]
    fn a_brand_new_authority_waits_for_the_lease_and_then_takes_it() {
        // It is not the holder, so it holds while the holder is live …
        assert!(!decide(Some(a(9)), Some(a(1)), 30).may_seal());
        // … and it seals once the holder has gone quiet, which is also how it
        // gets to author anything at all on a single-holder chain.
        assert!(decide(Some(a(9)), Some(a(1)), LEASE_SILENCE_SECS).may_seal());
    }

    /// The live vector: block 429539's pre-runtime digest data, verbatim
    /// (`0x80` compact length + the 32-byte account).
    #[test]
    fn the_live_digest_parses_to_the_account_that_trails_the_seal() {
        let data =
            hex::decode("80664c6e12d0eff26c646b764f733f0468d44deea02f856ab9f1b629af06993d01")
                .unwrap();
        assert_eq!(data.len(), 33);
        let author = author_from_pow_pre_runtime(&data).unwrap();
        assert_eq!(
            hex32(&author),
            "664c6e12d0eff26c646b764f733f0468d44deea02f856ab9f1b629af06993d01"
        );
        // Bare 32-byte form is accepted too, and the two agree.
        assert_eq!(author_from_pow_pre_runtime(&data[1..]).unwrap(), author);
        // A short item names no author rather than reading out of bounds.
        assert_eq!(author_from_pow_pre_runtime(&data[..8]), None);
    }

    // ── row 396: a lease held by a slow or lease-unaware node ──────────────
    const LOW: [u8; 32] = [1u8; 32];
    const HIGH: [u8; 32] = [9u8; 32];

    #[test]
    fn a_slow_chain_lets_the_lower_account_take_the_lease() {
        let d = decide_with(Some(LOW), Some(HIGH), 120, Some(17), None);
        assert_eq!(
            d,
            SealRight::Takeover {
                cause: TakeoverCause::SlowChain { per_hour: 17 }
            }
        );
        assert!(d.may_seal());
        // Exactly one successor: the higher account still follows.
        let d = decide_with(Some(HIGH), Some(LOW), 120, Some(17), None);
        assert_eq!(d, SealRight::Follow { holder: LOW });
    }

    #[test]
    fn a_healthy_rate_keeps_the_lease() {
        let d = decide_with(Some(LOW), Some(HIGH), 16, Some(240), None);
        assert_eq!(d, SealRight::Follow { holder: HIGH });
        assert!(!d.may_seal());
    }

    #[test]
    fn a_holder_without_lease_code_is_taken_over() {
        let d = decide_with(Some(LOW), Some(HIGH), 5, Some(240), Some(false));
        assert_eq!(
            d,
            SealRight::Takeover {
                cause: TakeoverCause::HolderWithoutLease
            }
        );
        let d = decide_with(Some(HIGH), Some(LOW), 5, Some(240), Some(false));
        assert_eq!(d, SealRight::Follow { holder: LOW });
    }

    #[test]
    fn a_stall_frees_every_account_even_the_higher_one() {
        let d = decide_with(Some(HIGH), Some(LOW), 301, Some(11), None);
        assert!(matches!(d, SealRight::Fallback { .. }));
        assert!(d.may_seal());
    }

    /// Row 397 option B (owner 2026-12-18): measured 2026-12-12, a 449.64 s
    /// gap on a chain averaging ~225 blocks/h — the average rate stayed
    /// healthy, so the per-hour floor never fired while the holder searched
    /// the same template and the successor sat idle. Unproductive time on the
    /// same template is the bound, independent of the window's rate.
    #[test]
    fn an_unproductive_template_past_the_bound_lets_the_successor_take_the_lease() {
        // Before the bound the successor still holds.
        let d = decide_with(Some(LOW), Some(HIGH), 299, Some(225), Some(true));
        assert_eq!(d, SealRight::Follow { holder: HIGH });
        // Past the bound the deterministic successor takes the lease …
        let d = decide_with(Some(LOW), Some(HIGH), 300, Some(225), Some(true));
        assert_eq!(
            d,
            SealRight::Takeover {
                cause: TakeoverCause::UnproductiveTemplate { secs: 300 }
            }
        );
        assert!(d.may_seal());
        assert!(d.hold_reason().unwrap().contains("same template"));
        // … and the higher account still follows, so only one block is sealed.
        let d = decide_with(Some(HIGH), Some(LOW), 300, Some(225), Some(true));
        assert_eq!(d, SealRight::Follow { holder: LOW });
        // A holder that seals promptly (15 s at a healthy rate) is unaffected.
        let d = decide_with(Some(LOW), Some(HIGH), 15, Some(225), Some(true));
        assert_eq!(d, SealRight::Follow { holder: HIGH });
    }

    #[test]
    fn the_leader_always_seals_its_own_parent() {
        for rate in [Some(1u32), Some(240), None] {
            assert_eq!(
                decide_with(Some(LOW), Some(LOW), 600, rate, Some(false)),
                SealRight::Leader
            );
        }
    }

    // ── row 400: the wiring that makes HolderWithoutLease reachable ────────

    #[test]
    fn a_lease_aware_block_carries_the_marker_and_still_names_its_author() {
        let me = a(7);
        let payload = lease_digest_payload(me);
        assert_eq!(payload.len(), LEASE_DIGEST_LEN);
        // The author is the head of the payload …
        assert_eq!(author_from_pow_pre_runtime(&payload).unwrap(), me);
        // … and the marker is readable, distinguishing it from a pre-lease node.
        assert_eq!(lease_support_from_pow_pre_runtime(&payload), Some(true));
    }

    #[test]
    fn a_pre_lease_block_is_read_as_not_supporting_the_lease() {
        let bare = a(7);
        assert_eq!(author_from_pow_pre_runtime(&bare).unwrap(), a(7));
        assert_eq!(lease_support_from_pow_pre_runtime(&bare), Some(false));
        // An unknown shape is not guessed at: nothing is taken over on it.
        assert_eq!(lease_support_from_pow_pre_runtime(&bare[..20]), None);
    }

    /// The wiring itself: a real header, through the same `as_pre_runtime()`
    /// walk the seal gate and the reward path use, into `decide_with`. Before
    /// row 400 this path passed `None` and the branch was unreachable; the two
    /// cases below are the same chain seen from a lease-aware and a pre-lease
    /// holder, and they must decide differently.
    #[test]
    fn a_real_header_wires_the_lease_support_value_into_the_gate() {
        use sp_runtime::generic::Digest;
        use sp_runtime::traits::Header as _;
        use sp_runtime::DigestItem;

        fn header_with(
            payload: Vec<u8>,
        ) -> sp_runtime::generic::Header<u32, sp_runtime::traits::BlakeTwo256> {
            let mut digest = Digest::default();
            digest.push(DigestItem::PreRuntime(
                sp_consensus_pow::POW_ENGINE_ID,
                payload,
            ));
            sp_runtime::generic::Header::new(
                1,
                Default::default(),
                Default::default(),
                Default::default(),
                digest,
            )
        }

        let view = |h: &sp_runtime::generic::Header<u32, sp_runtime::traits::BlakeTwo256>| {
            lease_view_from_digests(h.digest().logs().iter().filter_map(|d| d.as_pre_runtime()))
        };

        // Holder is HIGH, we are LOW — the deterministic successor.
        let aware = header_with(lease_digest_payload(HIGH));
        let (holder, supports) = view(&aware);
        assert_eq!(holder, Some(HIGH));
        assert_eq!(supports, Some(true));
        assert_eq!(
            decide_with(Some(LOW), holder, 5, Some(240), supports),
            SealRight::Follow { holder: HIGH },
            "a lease-aware holder at a healthy rate keeps the lease"
        );

        // Same holder, pre-lease node: bare 32-byte payload.
        let unaware = header_with(HIGH.to_vec());
        let (holder, supports) = view(&unaware);
        assert_eq!(holder, Some(HIGH));
        assert_eq!(supports, Some(false));
        let d = decide_with(Some(LOW), holder, 5, Some(240), supports);
        // The pre-fix wiring: the same header with the hard-coded `None` that
        // `seal_right_here` used to pass — the branch below could never fire.
        assert_eq!(
            decide_with(Some(LOW), holder, 5, Some(240), None),
            SealRight::Follow { holder: HIGH },
            "control: with the old hard-coded None the takeover branch is dead"
        );
        assert_eq!(
            d,
            SealRight::Takeover {
                cause: TakeoverCause::HolderWithoutLease
            }
        );
        assert!(d.hold_reason().unwrap().contains("does not implement"));

        // … and any account above the holder still follows, so exactly one
        // successor takes the lease.
        let higher = a(200);
        assert_eq!(
            decide_with(Some(higher), holder, 5, Some(240), supports),
            SealRight::Follow { holder: HIGH }
        );

        // A header with no PoW digest names no holder and no opinion.
        assert_eq!(
            lease_view_from_digests(
                sp_runtime::generic::Header::<u32, sp_runtime::traits::BlakeTwo256>::new(
                    1,
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Digest::default(),
                )
                .digest()
                .logs()
                .iter()
                .filter_map(|d| d.as_pre_runtime())
            ),
            (None, None)
        );
    }
}
