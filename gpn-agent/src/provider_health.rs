//! Provider standing: route **away** from a provider that keeps failing (row 309).
//!
//! The 2026-11-28 18:50Z alarm: 4/10 jobs died in an hour, 7 `Failed`, all on one
//! address (`5FCws…`, box 2) whose `/status` kept answering `healthy: true` — so
//! the scheduler kept handing it work. "Answers a heartbeat" is a statement about
//! the *process*, not about the *work*: a box whose model process dies on every
//! request (`llama-server process has terminated: exit status 0xc0000409`) is
//! alive and useless at the same time.
//!
//! This ledger records **terminal job outcomes** per provider address and derives
//! three standings:
//!
//! * `Healthy` — routed normally.
//! * `Probation` — was ejected, has since produced a **successful heartbeat**;
//!   it is only routed when no healthy candidate exists, i.e. its next lease is
//!   the probe that proves it can finish work again.
//! * `Ejected` — not routed at all, with the reason published on `/providers`.
//!
//! Transitions:
//!
//! | from | event | to |
//! |---|---|---|
//! | Healthy | failure reaching the policy threshold | Ejected |
//! | Ejected | successful `/status` heartbeat | Probation |
//! | Probation | successful job | Healthy (counters cleared) |
//! | Probation | failure | Ejected (a probe that failed is not a probe) |
//!
//! The policy is deliberately visible and adjustable, not a hidden constant:
//! `GPN_PROVIDER_FAILS_BEFORE_EJECTION` (default 3 consecutive terminal
//! failures) and `GPN_PROVIDER_FAIL_RATE_PERCENT` / `_MIN_ATTEMPTS` (default
//! 50 % of at least 4 outcomes) over a `GPN_PROVIDER_FAIL_WINDOW_SECS` window
//! (default 3600). A window with no outcomes decays: failures older than the
//! window are not counted, so a box is not ejected forever for one bad hour.
//!
//! What this ledger is **not**: a reputation score. It never rewards a provider,
//! never reorders two healthy providers (FCFS still decides), and it is keyed by
//! the account address the AP leased to — not by IP, so a re-addressed box is a
//! new row rather than an inherited punishment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Eject after this many consecutive terminal failures (default).
pub const DEFAULT_CONSECUTIVE_FAILURES: u32 = 3;
/// Only outcomes inside this window count toward the rate rule (default).
pub const DEFAULT_WINDOW_SECS: u64 = 3600;
/// Rate rule: at least this many outcomes before a percentage means anything.
pub const DEFAULT_RATE_MIN_ATTEMPTS: u32 = 4;
/// Rate rule: eject at or above this failure percentage.
pub const DEFAULT_RATE_PERCENT: u32 = 50;

/// Where a provider stands for routing purposes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    #[default]
    Healthy,
    /// Recovering: may serve only as the probe when nothing healthy is left.
    Probation,
    /// Not routed; `reason` says why and `ejected_at` says since when.
    Ejected,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Healthy => "healthy",
            Standing::Probation => "probation",
            Standing::Ejected => "ejected",
        }
    }
}

/// One provider's recorded outcomes. Serialised, so an AP restart does not
/// resurrect a box that was ejected seconds before the restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Row {
    #[serde(default)]
    pub consecutive_failures: u32,
    /// Terminal outcomes (success + failure) inside the current window.
    #[serde(default)]
    pub attempts_in_window: u32,
    #[serde(default)]
    pub failures_in_window: u32,
    /// Start of the current window (unix seconds).
    #[serde(default)]
    pub window_start: u64,
    #[serde(default)]
    pub standing: Standing,
    /// Human-readable why, empty when healthy.
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub ejected_at: Option<u64>,
    #[serde(default)]
    pub last_failure_at: Option<u64>,
    #[serde(default)]
    pub last_heartbeat_ok_at: Option<u64>,
    #[serde(default)]
    pub last_success_at: Option<u64>,
}

impl Row {
    fn is_ejected(&self) -> bool {
        self.standing == Standing::Ejected
    }
}

/// Ejection policy, read from the environment once per AP start.
#[derive(Clone, Debug)]
pub struct Policy {
    pub consecutive: u32,
    pub window_secs: u64,
    pub rate_min_attempts: u32,
    pub rate_percent: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            consecutive: DEFAULT_CONSECUTIVE_FAILURES,
            window_secs: DEFAULT_WINDOW_SECS,
            rate_min_attempts: DEFAULT_RATE_MIN_ATTEMPTS,
            rate_percent: DEFAULT_RATE_PERCENT,
        }
    }
}

impl Policy {
    /// `GPN_PROVIDER_FAILS_BEFORE_EJECTION=0` disables ejection entirely (a
    /// deliberate operator choice, e.g. while debugging a single provider).
    pub fn from_env() -> Self {
        let d = Policy::default();
        let num = |k: &str, fallback: u64| -> u64 {
            std::env::var(k)
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(fallback)
        };
        Self {
            consecutive: num("GPN_PROVIDER_FAILS_BEFORE_EJECTION", d.consecutive as u64) as u32,
            window_secs: num("GPN_PROVIDER_FAIL_WINDOW_SECS", d.window_secs).max(60),
            rate_min_attempts: num(
                "GPN_PROVIDER_FAIL_RATE_MIN_ATTEMPTS",
                d.rate_min_attempts as u64,
            ) as u32,
            rate_percent: num("GPN_PROVIDER_FAIL_RATE_PERCENT", d.rate_percent as u64) as u32,
        }
    }

    fn enabled(&self) -> bool {
        self.consecutive > 0
    }
}

/// Canonical key for an account string: lowercase hex when the input is a valid
/// ss58 address or 32-byte hex, otherwise the trimmed lowercase string.
///
/// The AP sees a provider as ss58 (`lease_providers`, the registry) and the chain
/// as hex (`ComputeMarketplace::JobProvider`), so both must land on one key.
pub fn canonical_address(addr: &str) -> String {
    use sp_core::crypto::Ss58Codec;
    let t = addr.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Ok(a) = sp_core::crypto::AccountId32::from_ss58check(t) {
        return format!("0x{}", hex::encode(<[u8; 32]>::from(a)));
    }
    let h = t.strip_prefix("0x").unwrap_or(t);
    if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return format!("0x{}", h.to_ascii_lowercase());
    }
    t.to_ascii_lowercase()
}

/// The per-provider outcome ledger.
pub struct Ledger {
    policy: Policy,
    rows: BTreeMap<String, Row>,
    path: Option<PathBuf>,
}

/// A provider's published standing (what `/providers` shows).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub standing: Standing,
    pub reason: String,
    pub consecutive_failures: u32,
    pub failures_in_window: u32,
    pub attempts_in_window: u32,
}

impl Ledger {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            rows: BTreeMap::new(),
            path: None,
        }
    }

    /// A ledger backed by `path`: existing state is loaded (best effort — an
    /// unreadable file is "no history", never a startup failure), and every
    /// mutation is persisted by [`Ledger::save`].
    pub fn with_path(policy: Policy, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let rows = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, Row>>(&s).ok())
            .unwrap_or_default();
        Self {
            policy,
            rows,
            path: Some(path),
        }
    }

    /// Default on-disk location (`GPN_PROVIDER_HEALTH_PATH` overrides it).
    pub fn default_path() -> PathBuf {
        if let Some(p) = std::env::var_os("GPN_PROVIDER_HEALTH_PATH") {
            return PathBuf::from(p);
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        Path::new(&home).join(".gpn").join("provider-health.json")
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Should this address be routed at all? (`Probation` is routable only as the
    /// last-resort probe — see [`Ledger::is_probation`].)
    pub fn should_route(&self, addr: &str) -> bool {
        self.rows
            .get(&canonical_address(addr))
            .map(|r| !r.is_ejected())
            .unwrap_or(true)
    }

    /// Is the next lease to this address a probe (recovering provider)?
    pub fn is_probation(&self, addr: &str) -> bool {
        self.rows
            .get(&canonical_address(addr))
            .map(|r| r.standing == Standing::Probation)
            .unwrap_or(false)
    }

    pub fn detail(&self, addr: &str) -> Detail {
        let key = canonical_address(addr);
        match self.rows.get(&key) {
            Some(r) => Detail {
                standing: r.standing,
                reason: r.reason.clone(),
                consecutive_failures: r.consecutive_failures,
                failures_in_window: r.failures_in_window,
                attempts_in_window: r.attempts_in_window,
            },
            None => Detail {
                standing: Standing::Healthy,
                reason: String::new(),
                consecutive_failures: 0,
                failures_in_window: 0,
                attempts_in_window: 0,
            },
        }
    }

    fn row_mut(&mut self, addr: &str, now: u64) -> Option<&mut Row> {
        let key = canonical_address(addr);
        if key.is_empty() {
            return None;
        }
        let window = self.policy.window_secs;
        let row = self.rows.entry(key).or_default();
        if row.window_start == 0 {
            row.window_start = now;
        } else if now > row.window_start && now - row.window_start > window {
            // A stale window is not evidence: start a new one, streak too. A
            // provider that failed twice and then behaved for an hour must be
            // judged on what it does next, not on ancient history.
            row.window_start = now;
            row.attempts_in_window = 0;
            row.failures_in_window = 0;
            row.consecutive_failures = 0;
        }
        Some(row)
    }

    /// Record a terminal failure (the provider reported `error`, or the job it
    /// held went `Failed` while leased to it).
    ///
    /// Returns `Some(reason)` **exactly when this call ejected the provider** —
    /// the caller logs the alarm once, naming the provider and the cause,
    /// instead of repeating a percentage on every pass.
    pub fn record_failure(&mut self, addr: &str, now: u64) -> Option<String> {
        if !self.policy.enabled() {
            return None;
        }
        let consecutive_limit = self.policy.consecutive;
        let min_attempts = self.policy.rate_min_attempts;
        let rate_percent = self.policy.rate_percent;
        let window_secs = self.policy.window_secs;
        let row = self.row_mut(addr, now)?;
        row.consecutive_failures = row.consecutive_failures.saturating_add(1);
        row.failures_in_window = row.failures_in_window.saturating_add(1);
        row.attempts_in_window = row.attempts_in_window.saturating_add(1);
        row.last_failure_at = Some(now);

        let by_streak = row.consecutive_failures >= consecutive_limit;
        let by_rate = row.attempts_in_window >= min_attempts
            && (row.failures_in_window as u64) * 100
                >= (row.attempts_in_window as u64) * rate_percent as u64;

        if by_streak || by_rate {
            let trigger = if by_streak {
                format!(
                    "{} consecutive terminal failures ({} of {} in the last {} min)",
                    row.consecutive_failures,
                    row.failures_in_window,
                    row.attempts_in_window,
                    window_secs / 60
                )
            } else {
                format!(
                    "{} of {} terminal jobs failed in the last {} min ({} %)",
                    row.failures_in_window,
                    row.attempts_in_window,
                    window_secs / 60,
                    row.failures_in_window * 100 / row.attempts_in_window.max(1)
                )
            };
            let reason = if row.standing == Standing::Probation {
                format!("failed its recovery probe: {trigger}")
            } else {
                trigger
            };
            let newly = row.standing != Standing::Ejected;
            row.standing = Standing::Ejected;
            row.reason = reason.clone();
            if newly {
                row.ejected_at = Some(now);
            }
            self.save();
            // A repeated failure while already ejected updates the counters but
            // must not re-announce the same ejection.
            return if newly { Some(reason) } else { None };
        }
        self.save();
        None
    }

    /// Record a job this provider completed. Clears the streak, returns the
    /// standing to `Healthy` (a successful probe is the proof that ends it), and
    /// keeps the window counters so the rate rule still has its history.
    pub fn record_success(&mut self, addr: &str, now: u64) {
        let Some(row) = self.row_mut(addr, now) else {
            return;
        };
        row.consecutive_failures = 0;
        row.attempts_in_window = row.attempts_in_window.saturating_add(1);
        row.last_success_at = Some(now);
        if row.standing != Standing::Healthy {
            row.standing = Standing::Healthy;
            row.reason = String::new();
            row.ejected_at = None;
        }
        self.save();
    }

    /// Record that this provider answered a `/status` heartbeat. That is the
    /// *only* thing that lifts an ejection, and only to `Probation`: a heartbeat
    /// says the process is alive, which is precisely what box 2 was saying while
    /// every job died. Work — a successful probe — is what makes it healthy.
    pub fn record_heartbeat(&mut self, addr: &str, now: u64) {
        let Some(row) = self.row_mut(addr, now) else {
            return;
        };
        row.last_heartbeat_ok_at = Some(now);
        if row.standing == Standing::Ejected {
            row.standing = Standing::Probation;
            row.reason = format!(
                "heartbeat is back; awaiting a successful probe job (ejected: {})",
                row.reason
            );
            self.save();
        }
    }

    /// Best-effort persist: a broken write must never take the AP down, and a
    /// partial file must never be read as history (stage then rename).
    fn save(&self) {
        let Some(path) = &self.path else { return };
        let Ok(body) = serde_json::to_string_pretty(&self.rows) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// The process-wide ledger the scheduler and the HTTP handlers share.
pub type SharedLedger = std::sync::Arc<Mutex<Ledger>>;

/// Build the shared ledger from the environment (policy + default path).
pub fn shared_from_env() -> SharedLedger {
    std::sync::Arc::new(Mutex::new(Ledger::with_path(
        Policy::from_env(),
        Ledger::default_path(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj";

    fn ledger() -> Ledger {
        Ledger::new(Policy::default())
    }

    #[test]
    fn three_consecutive_failures_eject_and_the_reason_names_the_evidence() {
        let mut l = ledger();
        assert!(l.should_route(A));
        assert_eq!(l.record_failure(A, 1_000), None);
        assert_eq!(l.record_failure(A, 1_010), None);
        assert!(l.should_route(A), "two failures is not an ejection");
        let reason = l
            .record_failure(A, 1_020)
            .expect("the third failure must eject");
        assert!(reason.contains("3 consecutive"), "{reason}");
        assert!(!l.should_route(A), "an ejected provider is not routed");
        let d = l.detail(A);
        assert_eq!(d.standing, Standing::Ejected);
        assert_eq!(d.consecutive_failures, 3);
        assert!(d.reason.contains("3 consecutive"));
    }

    #[test]
    fn a_heartbeat_only_moves_an_ejected_provider_to_probation() {
        let mut l = ledger();
        for t in [1_000, 1_001, 1_002] {
            l.record_failure(A, t);
        }
        assert!(!l.should_route(A));
        l.record_heartbeat(A, 1_100);
        // Probation is routable *as a probe*, and only as one.
        assert!(l.should_route(A));
        assert!(l.is_probation(A));
        let d = l.detail(A);
        assert_eq!(d.standing, Standing::Probation);
        assert!(
            d.reason.contains("awaiting a successful probe job"),
            "{:?}",
            d.reason
        );

        // The probe succeeds: healthy again, with a clean streak.
        l.record_success(A, 1_200);
        assert!(!l.is_probation(A));
        let d = l.detail(A);
        assert_eq!(d.standing, Standing::Healthy);
        assert_eq!(d.consecutive_failures, 0);
        assert!(d.reason.is_empty());
    }

    #[test]
    fn a_probe_that_fails_ejects_again_immediately() {
        let mut l = ledger();
        for t in [1_000, 1_001, 1_002] {
            l.record_failure(A, t);
        }
        l.record_heartbeat(A, 1_100);
        assert!(l.is_probation(A));
        let reason = l
            .record_failure(A, 1_200)
            .expect("a failed probe must be reported");
        assert!(reason.starts_with("failed its recovery probe"), "{reason}");
        assert!(!l.should_route(A));
    }

    #[test]
    fn a_failure_rate_window_ejects_without_a_streak() {
        let mut l = ledger();
        // f, s, f, f => 3 of 4 = 75 %, streak only 2 (< the 3-failure rule).
        l.record_failure(A, 1_000);
        l.record_success(A, 1_010);
        l.record_failure(A, 1_020);
        assert!(l.should_route(A), "2 of 3 is short of the 4-attempt floor");
        // 3 of 4 clears both the 4-attempt floor and the 50 % rate.
        let reason = l
            .record_failure(A, 1_030)
            .expect("3 of 4 must eject on the rate rule");
        assert!(reason.contains("3 of 4"), "{reason}");
        assert!(!l.should_route(A));
    }

    #[test]
    fn old_failures_decay_out_of_the_window() {
        let mut l = ledger();
        l.record_failure(A, 1_000);
        l.record_failure(A, 1_001);
        // Window is 1 h; the next event is two hours later and must not eject.
        assert_eq!(l.record_failure(A, 1_001 + 7_200), None);
        assert!(l.should_route(A));
        assert_eq!(l.detail(A).consecutive_failures, 1);
    }

    #[test]
    fn ss58_and_hex_forms_are_one_provider() {
        let hex_form = canonical_address(A);
        assert!(hex_form.starts_with("0x") && hex_form.len() == 66);
        let mut l = ledger();
        assert!(
            l.record_failure(&hex_form, 1_000).is_none(),
            "one failure does not eject"
        );
        l.record_failure(A, 1_001);
        let reason = l
            .record_failure(A, 1_002)
            .expect("the streak spans both address forms");
        assert!(reason.contains("3 consecutive"), "{reason}");
        assert!(!l.should_route(&hex_form));
        assert!(!l.should_route(A));
    }

    #[test]
    fn a_restart_does_not_resurrect_an_ejected_provider() {
        let dir = std::env::temp_dir().join(format!("gpn-health-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("provider-health.json");
        let _ = std::fs::remove_file(&path);
        {
            let mut l = Ledger::with_path(Policy::default(), &path);
            for t in [1_000, 1_001, 1_002] {
                l.record_failure(A, t);
            }
            assert!(!l.should_route(A));
        }
        let reloaded = Ledger::with_path(Policy::default(), &path);
        assert!(!reloaded.should_route(A), "ejection must survive a restart");
        assert_eq!(reloaded.detail(A).standing, Standing::Ejected);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn ejection_can_be_disabled_by_policy() {
        let mut l = Ledger::new(Policy {
            consecutive: 0,
            ..Policy::default()
        });
        for t in 0..10 {
            assert_eq!(l.record_failure(A, 1_000 + t), None);
        }
        assert!(l.should_route(A));
    }
}
