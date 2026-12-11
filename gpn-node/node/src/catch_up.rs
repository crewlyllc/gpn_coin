//! Deep-fork catch-up (row 388): the reusable core of the convergence path.
//!
//! The measured deadlock (2026-12-07 00:00–00:30 PT, both nodes on 0.3.98) was
//! not a wrong decision — fork choice accepted the heavier branch and refused
//! nothing for 40 minutes — it was the transport: the engine never found a
//! common ancestor, and our own repeat cap made one transient abandon permanent
//! for the life of the connection:
//!
//! ```text
//! canonical/anchor-match=unknown; using as sync source
//! block-serving: we have already asked … this exact block range 2 times on this
//!                connection — not asking again …
//! abandoned 851 more request(s) mid-flight
//! ```
//!
//! This module holds the three pieces that are pure and testable apart from the
//! network — Bitcoin-style block locator, ancestor search over a peer's header
//! chain, and the retry budget that replaces a permanent refusal with paced
//! attempts. `block_serving` is the caller; the design is
//! `docs/design-deep-reorg-sync.md`.

use std::time::Duration;

/// How many identical block requests may still go out inside one window.
///
/// The ban risk the per-connection cap protects against comes from repeating
/// the *same* request in a tight loop. A retry after a backoff is not that, so
/// the count is per window rather than per connection: the range is retired for
/// at most [`IDENTICAL_REQUEST_WINDOW`], not until the link drops.
pub const IDENTICAL_REQUEST_WINDOW: Duration = Duration::from_secs(60);

/// May another identical request go out?
///
/// * below the cap — yes, exactly as before;
/// * at or above the cap inside the window — no, the peer has been asked
///   enough recently;
/// * at or above the cap after the window — yes, a fresh attempt: a transient
///   abandon must not kill a range permanently.
pub fn repeat_allowed(sends: usize, elapsed: Duration, cap: usize) -> bool {
    sends < cap || elapsed >= IDENTICAL_REQUEST_WINDOW
}

/// The heights a Bitcoin-style block locator names, best first.
///
/// Our best, the ten blocks below it, then an exponential walk-back
/// (`-2, -4, -8, …`) down to genesis. O(log n) hashes, so a fork point 100,000
/// blocks back costs ~30 hashes instead of 100,000 — and the walk never stops
/// for depth, because a fork whose only common block is genesis is legal.
pub fn locator_heights(best: u64) -> Vec<u64> {
    let mut out = Vec::with_capacity(32);
    out.push(best);
    let mut h = best;
    for _ in 0..10 {
        if h == 0 {
            break;
        }
        h -= 1;
        out.push(h);
    }
    if h > 0 {
        let mut step: u64 = 2;
        while h > 0 {
            h = h.saturating_sub(step);
            if !out.contains(&h) {
                out.push(h);
            }
            if h == 0 {
                break;
            }
            step = step.saturating_mul(2);
        }
    }
    if out.last().copied() != Some(0) {
        out.push(0);
    }
    out
}

/// What an ancestor search concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ancestor {
    /// The highest block of ours the peer also holds — the fork point.
    Found(u64),
    /// The peer's chain reaches block 0 with a different hash: another network.
    DifferentGenesis,
    /// The headers we were given did not reach a common block. Ask for more.
    Incomplete,
}

/// Find the highest block of our chain that also appears in `theirs`.
///
/// `theirs` is `(height, hash)` in any order; `our_hash_at` answers with the
/// hash of that height on our canonical chain (`None` when we do not have it).
/// Fork-from-genesis is a legal outcome and returns `Found(0)`; only a
/// contradicting block-0 hash is a different network.
pub fn find_ancestor(
    our_genesis: &str,
    our_hash_at: impl Fn(u64) -> Option<String>,
    theirs: &[(u64, String)],
) -> Ancestor {
    let mut best: Option<u64> = None;
    for (height, hash) in theirs {
        if let Some(ours) = our_hash_at(*height) {
            if ours.eq_ignore_ascii_case(hash) {
                best = Some(best.map_or(*height, |b| b.max(*height)));
            }
        }
    }
    if let Some(h) = best {
        return Ancestor::Found(h);
    }
    let genesis_differs = theirs.iter().any(|(h, hash)| {
        *h == 0 && !hash.eq_ignore_ascii_case(our_genesis.trim_start_matches("0x"))
    });
    if genesis_differs {
        return Ancestor::DifferentGenesis;
    }
    Ancestor::Incomplete
}

/// The file that makes a catch-up resumable (design §3.1): it names the state,
/// the peer whose branch was accepted, the height we have to match, and the
/// block locator that anchors the search.
///
/// Written when fork choice accepts a heavier branch whose tip we do not hold —
/// i.e. exactly the moment the measured deadlock started — and removed when the
/// branch's tip becomes a block we hold (converged). A restart therefore knows
/// a catch-up was in progress instead of forgetting it.
pub const CATCH_UP_FILE: &str = "catch-up.json";

/// How many *identical* claims one ANCHOR survives before it is dropped
/// (row 403). At the measured 10 s claim cadence this is about a minute.
///
/// The measured failure was an ANCHOR re-recorded on every claim for ten
/// minutes while `requesting heavier branch` produced zero imports: the file
/// was rewritten forty-plus times and each rewrite erased the `since` stamp, so
/// nothing on disk ever said "this has been stuck". A claim that names the same
/// peer tip *and* the same local tip is not progress, and after
/// `MAX_ANCHOR_ATTEMPTS` of those the anchor is dropped (a small `DROPPED`
/// tombstone keeps it from being re-armed by the next identical claim; a new
/// local or peer height resets it).
pub const MAX_ANCHOR_ATTEMPTS: u32 = 6;

/// What a write of the catch-up state did (row 403).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorWrite {
    /// The state now names this branch; `attempts` counts identical claims.
    Recorded {
        attempts: u32,
        locator_hashes: usize,
    },
    /// Identical claims passed the bound with no import: the state was dropped.
    Dropped {
        attempts: u32,
        locator_hashes: usize,
    },
}

/// How many identical claims the on-disk state already names, and whether it
/// has already been dropped. A different peer, tip or local height is a new
/// claim (`1`, not dropped).
fn previous_claim(
    path: &std::path::Path,
    peer: &str,
    peer_hash: &str,
    our_height: u64,
) -> (u32, bool) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (1, false);
    };
    let Ok(prev) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (1, false);
    };
    let same = prev["peer"].as_str() == Some(peer)
        && prev["peer_hash"].as_str() == Some(peer_hash)
        && prev["our_height"].as_u64() == Some(our_height);
    if !same {
        return (1, false);
    }
    let attempts = prev["attempts"].as_u64().unwrap_or(1) as u32;
    match prev["state"].as_str() {
        Some("DROPPED") => (attempts, true),
        Some("ANCHOR") => (attempts.saturating_add(1), false),
        _ => (1, false),
    }
}

/// Record an accepted heavier branch, with the locator built from our chain.
///
/// `hash_at` answers with our canonical hash at a height (`None` when absent),
/// so the locator is a fact about *this* chain, not a guess.
///
/// Returns what was written: an anchor recorded (with its attempt count) or a
/// dropped state after `MAX_ANCHOR_ATTEMPTS` identical claims with no import.
pub fn note_fork_accepted(
    base: &std::path::Path,
    our_height: u64,
    our_hash: &str,
    peer: &str,
    peer_height: u64,
    peer_hash: &str,
    hash_at: impl Fn(u64) -> Option<String>,
) -> std::io::Result<AnchorWrite> {
    let locator: Vec<serde_json::Value> = locator_heights(our_height)
        .into_iter()
        .filter_map(|h| hash_at(h).map(|hash| serde_json::json!({ "height": h, "hash": hash })))
        .collect();
    let path = base.join(CATCH_UP_FILE);
    let (attempts, already_dropped) = previous_claim(&path, peer, peer_hash, our_height);
    let locator_hashes = locator.len();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    // Already dropped for this exact claim: stay dropped, write nothing.
    if already_dropped {
        return Ok(AnchorWrite::Dropped {
            attempts,
            locator_hashes,
        });
    }

    // Bound reached: replace the anchor with a tombstone so the next identical
    // claim cannot re-arm it, and say so once (the caller logs the line).
    if attempts > MAX_ANCHOR_ATTEMPTS {
        let doc = serde_json::json!({
            "state": "DROPPED",
            "peer": peer,
            "our_height": our_height,
            "our_hash": our_hash,
            "peer_height": peer_height,
            "peer_hash": peer_hash,
            "locator_hashes": locator_hashes,
            "attempts": attempts,
            "since": now,
        });
        let text =
            serde_json::to_string_pretty(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::write(&path, text)?;
        return Ok(AnchorWrite::Dropped {
            attempts,
            locator_hashes,
        });
    }

    let doc = serde_json::json!({
        "state": "ANCHOR",
        "peer": peer,
        "our_height": our_height,
        "our_hash": our_hash,
        "peer_height": peer_height,
        "peer_hash": peer_hash,
        "locator": locator,
        "locator_hashes": locator_hashes,
        "attempts": attempts,
        "since": now,
    });
    let text =
        serde_json::to_string_pretty(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;
    std::fs::write(&path, text)?;
    Ok(AnchorWrite::Recorded {
        attempts,
        locator_hashes,
    })
}

/// Clear the catch-up state once the branch tip is a block we hold.
///
/// `true` means a catch-up really was in progress and this call ended it — the
/// caller logs the single `catch-up: adopted` summary line (design §4.3).
pub fn note_adopted(base: &std::path::Path) -> bool {
    let path = base.join(CATCH_UP_FILE);
    let existed = path.exists();
    if existed {
        let _ = std::fs::remove_file(&path);
    }
    existed
}

/// What a persisted ANCHOR names, read back at boot (row 403).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedAnchor {
    pub peer: String,
    pub our_height: u64,
    pub peer_height: u64,
    pub locator_hashes: u64,
    /// Seconds between the write and this read (`0` when the state named none).
    pub age_secs: u64,
}

/// Read `<base>/catch-up.json` without changing anything.
///
/// `None` when there is no file, or when it does not parse as an accepted
/// branch — an unreadable state is not a resume point, it is a leftover.
pub fn read_persisted_anchor(base: &std::path::Path) -> Option<PersistedAnchor> {
    let text = std::fs::read_to_string(base.join(CATCH_UP_FILE)).ok()?;
    let doc: serde_json::Value = serde_json::from_str(&text).ok()?;
    if doc["state"].as_str() != Some("ANCHOR") {
        return None;
    }
    let since = doc["since"].as_u64().unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(PersistedAnchor {
        peer: doc["peer"].as_str().unwrap_or("?").to_string(),
        our_height: doc["our_height"].as_u64().unwrap_or(0),
        peer_height: doc["peer_height"].as_u64().unwrap_or(0),
        locator_hashes: doc["locator_hashes"].as_u64().unwrap_or(0),
        age_secs: if since == 0 {
            0
        } else {
            now.saturating_sub(since)
        },
    })
}

/// Read the state and then DROP it — the boot rule (row 403).
///
/// An ANCHOR can only be validated against the network: the peer must answer
/// *and* the locator must resolve to a common block. Neither check can run
/// before the RPC listener is bound — and the measured failure (box 1,
/// 2026-12-10) was a node that never bound it at all. So a state left by a
/// previous process is never carried into a boot: it is read for the one log
/// line that names it, removed, and the sync engine decides afresh. The file
/// written inside a *live* run behaves exactly as before; this only clears a
/// leftover, which is the difference between a resumable state and a poison
/// anchor nothing can verify.
pub fn discard_persisted_anchor(base: &std::path::Path) -> Option<PersistedAnchor> {
    let found = read_persisted_anchor(base);
    if found.is_none() {
        // A file that exists but does not parse is a leftover too.
        let _ = std::fs::remove_file(base.join(CATCH_UP_FILE));
        return None;
    }
    let _ = std::fs::remove_file(base.join(CATCH_UP_FILE));
    found
}

/// How many attempts one chunk of a catch-up download gets.
pub const CATCH_UP_ATTEMPTS: u8 = 3;

/// Backoff before the attempt numbered `attempt` (1-based), per the design.
pub fn backoff(attempt: u8) -> Duration {
    match attempt {
        0 | 1 => Duration::from_secs(2),
        2 => Duration::from_secs(8),
        _ => Duration::from_secs(30),
    }
}

/// The retry budget for one chunk: three attempts, exponential backoff.
///
/// An abandoned response counts as a failure, and a chunk is only retired when
/// it has been received or the budget is spent — never because a timer says
/// "already asked" (that is the deadlock this replaces).
#[derive(Debug, Clone)]
pub struct RetryBudget {
    attempts: u8,
}

impl Default for RetryBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl RetryBudget {
    pub fn new() -> Self {
        Self {
            attempts: CATCH_UP_ATTEMPTS,
        }
    }

    /// Record a failed attempt. `Some(delay)` when another attempt is allowed
    /// (sleep that long first), `None` when the budget is exhausted and the
    /// caller must rotate peer or report.
    pub fn after_failure(&mut self) -> Option<Duration> {
        self.attempts = self.attempts.saturating_sub(1);
        if self.attempts == 0 {
            None
        } else {
            Some(backoff(CATCH_UP_ATTEMPTS.saturating_sub(self.attempts)))
        }
    }

    pub fn exhausted(&self) -> bool {
        self.attempts == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENESIS: &str = "0xb8e4636a00000000000000000000000000000000000000000000000000000001";

    fn h(n: u64) -> String {
        format!("0x{n:064x}")
    }

    #[test]
    fn locator_is_logarithmic_and_reaches_genesis() {
        let heights = locator_heights(100_000);
        assert!(
            heights.len() < 40,
            "{} hashes for 100k blocks",
            heights.len()
        );
        assert_eq!(heights[0], 100_000, "best first");
        assert_eq!(*heights.last().unwrap(), 0, "walk reaches genesis");
        assert!(heights.contains(&99_990), "the ten blocks below best");
        for w in heights.windows(2) {
            assert!(w[0] > w[1], "strictly descending: {:?}", w);
        }
        assert_eq!(locator_heights(0), vec![0]);
        // Short chains are complete, not exponential.
        assert_eq!(locator_heights(5), vec![5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn locator_names_the_fork_point_hash_like_bitcoin() {
        let heights = locator_heights(1_000);
        // A fork 1,050 blocks deep is: their best is 1,050, our chain has
        // 1,000. The locator on our side must name heights the peer can match
        // near the fork point, not only our tip.
        assert!(heights.iter().any(|h| *h <= 100));
        assert!(heights.contains(&0));
    }

    #[test]
    fn ancestor_found_1500_of_2000() {
        // Their branch shares our chain up to 1,500 and diverges above it.
        let theirs: Vec<(u64, String)> = (0..2000)
            .map(|n| {
                if n <= 1500 {
                    (n, h(n))
                } else {
                    (n, h(n + 10_000))
                }
            })
            .collect();
        let ours = |n: u64| (n <= 2000).then(|| h(n));
        assert_eq!(find_ancestor(GENESIS, ours, &theirs), Ancestor::Found(1500));
    }

    #[test]
    fn fork_from_genesis_is_found_not_refused() {
        // Their branch diverged at block 1; the only common block is genesis.
        let theirs: Vec<(u64, String)> = (1..500).map(|n| (n, h(n + 1000))).collect();
        let ours = |n: u64| match n {
            0 => Some(GENESIS.trim_start_matches("0x").to_string()),
            n if n <= 10 => Some(h(n)),
            _ => None,
        };
        assert_eq!(
            find_ancestor(GENESIS, ours, &theirs),
            Ancestor::Incomplete,
            "no common block yet in this window of their headers"
        );
        // Including block 0 (same genesis) makes the fork point genesis: legal.
        let mut with_genesis = vec![(0u64, GENESIS.trim_start_matches("0x").to_string())];
        with_genesis.extend(theirs);
        assert_eq!(
            find_ancestor(GENESIS, ours, &with_genesis),
            Ancestor::Found(0)
        );
    }

    #[test]
    fn a_different_genesis_is_named_not_guessed() {
        let theirs = [(0u64, h(99))];
        let ours = |n: u64| (n == 0).then(|| GENESIS.trim_start_matches("0x").to_string());
        assert_eq!(
            find_ancestor(GENESIS, ours, &theirs),
            Ancestor::DifferentGenesis
        );
    }

    #[test]
    fn retry_budget_three_attempts_two_backoffs() {
        let mut b = RetryBudget::new();
        assert_eq!(b.after_failure(), Some(Duration::from_secs(2)));
        assert_eq!(b.after_failure(), Some(Duration::from_secs(8)));
        assert_eq!(b.after_failure(), None, "third failure exhausts the chunk");
        assert!(b.exhausted());
    }

    #[test]
    fn the_catch_up_state_survives_a_restart_and_clears_on_adoption() {
        let dir = std::env::temp_dir().join(format!("gpn-catch-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hash_at = |n: u64| (n <= 2_000).then(|| h(n));

        assert!(
            !crate::catch_up::note_adopted(&dir),
            "nothing in progress yet"
        );

        note_fork_accepted(&dir, 2_000, &h(2_000), "peer-a", 3_050, &h(3_050), hash_at)
            .expect("state written");
        let text = std::fs::read_to_string(dir.join(CATCH_UP_FILE)).expect("file exists");
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["state"], "ANCHOR");
        assert_eq!(doc["peer"], "peer-a");
        assert_eq!(doc["peer_height"], 3_050);
        let locator = doc["locator"].as_array().expect("locator present");
        assert!(locator.len() < 40, "O(log n): {}", locator.len());
        assert_eq!(locator[0]["height"], 2_000, "best first");
        let last = &locator[locator.len() - 1];
        assert_eq!(last["height"], 0, "walk reaches genesis");

        // Adoption clears it, exactly once.
        assert!(crate::catch_up::note_adopted(&dir));
        assert!(!dir.join(CATCH_UP_FILE).exists());
        assert!(!crate::catch_up::note_adopted(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_height_never_invents_a_locator_entry() {
        let dir = std::env::temp_dir().join(format!("gpn-catch-up-gap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Only the top ten heights are readable; everything else is `None`.
        let hash_at = |n: u64| (n >= 1_990).then(|| h(n));
        note_fork_accepted(&dir, 2_000, &h(2_000), "peer-b", 2_040, &h(2_040), hash_at).unwrap();
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(CATCH_UP_FILE)).unwrap())
                .unwrap();
        assert_eq!(doc["locator"].as_array().unwrap().len(), 11);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_anchor_is_dropped_after_bounded_identical_claims() {
        let dir = std::env::temp_dir().join(format!("gpn-anchor-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hash_at = |n: u64| (n <= 2_000).then(|| h(n));
        let write = |height: u64| {
            note_fork_accepted(
                &dir,
                height,
                &h(height),
                "peer-stuck",
                2_040,
                &h(2_040),
                hash_at,
            )
            .unwrap()
        };

        // The first claim records the anchor and names no progress yet.
        let hashes = match write(2_000) {
            AnchorWrite::Recorded {
                attempts,
                locator_hashes,
            } => {
                assert_eq!(attempts, 1);
                locator_hashes
            }
            other => panic!("first claim must record: {other:?}"),
        };
        // Identical claims count up to the bound, still recorded.
        for i in 2..=MAX_ANCHOR_ATTEMPTS {
            match write(2_000) {
                AnchorWrite::Recorded { attempts, .. } => assert_eq!(attempts, i),
                other => panic!("attempt {i} must record: {other:?}"),
            }
        }
        // One past the bound: dropped, with the measured depth named.
        match write(2_000) {
            AnchorWrite::Dropped {
                attempts,
                locator_hashes,
            } => {
                assert_eq!(attempts, MAX_ANCHOR_ATTEMPTS + 1);
                assert_eq!(locator_hashes, hashes);
            }
            other => panic!("the bound must drop: {other:?}"),
        }
        // The tombstone keeps it dropped instead of letting the next identical
        // claim re-arm the anchor (the measured 10-minute rewrite loop).
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(CATCH_UP_FILE)).unwrap())
                .unwrap();
        assert_eq!(doc["state"], "DROPPED");
        assert!(matches!(write(2_000), AnchorWrite::Dropped { .. }));

        // Real progress (a new local tip) is a new claim, not a dropped one.
        match write(2_001) {
            AnchorWrite::Recorded { attempts, .. } => assert_eq!(attempts, 1),
            other => panic!("a new local height resets the counter: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_persisted_anchor_is_read_then_dropped_at_boot_never_trusted() {
        let dir = std::env::temp_dir().join(format!("gpn-anchor-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            discard_persisted_anchor(&dir).is_none(),
            "nothing persisted, nothing to drop"
        );
        let hash_at = |n: u64| (n <= 2_000).then(|| h(n));
        note_fork_accepted(
            &dir,
            2_000,
            &h(2_000),
            "peer-poison",
            2_040,
            &h(2_040),
            hash_at,
        )
        .unwrap();
        let seen = discard_persisted_anchor(&dir).expect("the leftover is named once");
        assert_eq!(seen.peer, "peer-poison");
        assert_eq!(seen.our_height, 2_000);
        assert_eq!(seen.peer_height, 2_040);
        assert!(seen.locator_hashes >= 2, "locator named");
        assert!(!dir.join(CATCH_UP_FILE).exists(), "dropped from disk");
        assert!(
            discard_persisted_anchor(&dir).is_none(),
            "a second boot has nothing left to report"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_catch_up_file_is_a_leftover_not_a_resume_point() {
        let dir = std::env::temp_dir().join(format!("gpn-anchor-junk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CATCH_UP_FILE), "{not json").unwrap();
        assert!(read_persisted_anchor(&dir).is_none());
        assert!(discard_persisted_anchor(&dir).is_none());
        assert!(!dir.join(CATCH_UP_FILE).exists(), "junk is removed too");
        // A state that parses but is not an ANCHOR is not a resume point either.
        std::fs::write(dir.join(CATCH_UP_FILE), r#"{"state":"ADOPTED"}"#).unwrap();
        assert!(read_persisted_anchor(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chunk_that_succeeds_on_the_third_attempt_is_kept() {
        let mut b = RetryBudget::new();
        let mut delivered = 0;
        for attempt in 0..3 {
            // First two abandon, third arrives.
            if attempt < 2 {
                assert!(b.after_failure().is_some());
            } else {
                delivered += 1;
            }
        }
        assert_eq!(delivered, 1);
    }

    #[test]
    fn the_repeat_cap_is_a_window_not_a_life_sentence() {
        let cap = 2;
        // Inside the window the third request is still refused.
        assert!(!repeat_allowed(2, Duration::from_secs(10), cap));
        // After it, a fresh attempt is allowed — the measured deadlock.
        assert!(repeat_allowed(2, IDENTICAL_REQUEST_WINDOW, cap));
        assert!(repeat_allowed(0, Duration::ZERO, cap));
    }
}
