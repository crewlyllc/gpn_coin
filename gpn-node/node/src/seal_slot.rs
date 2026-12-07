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
}

impl SealRight {
    /// May this node seal under this right?
    pub fn may_seal(self) -> bool {
        match self {
            SealRight::Leader | SealRight::Open | SealRight::Fallback { .. } => true,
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

/// The author carried by a `PreRuntime(POW_ENGINE_ID, data)` digest item.
///
/// Measured on the live chain 2026-12-07 (block 429539): `data` is 33 bytes —
/// `0x80` (SCALE compact length = 32) followed by the raw 32-byte account, which
/// is the same account that trails the block's seal. A bare 32-byte `data` is
/// also accepted.
///
/// Note for a later row: `GpnPowAuthor` in the runtime slices `data[..32]`
/// unconditionally, i.e. it reads `0x80 || author[0..31]` — a one-byte misaligned
/// account. This parser takes the correct tail so the lease compares like with
/// like; the runtime's own read is filed separately rather than changed here.
pub fn author_from_pow_pre_runtime(data: &[u8]) -> Option<[u8; 32]> {
    let bytes: &[u8] = match data.len() {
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
}
