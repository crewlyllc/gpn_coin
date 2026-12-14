//! Abuse & safety guardrails (item #22) — build-order **step 4: report path + ban lists**.
//!
//! Steps 1–3 shipped the Acceptable Use Policy, the access-point input
//! moderation and the provider-side policy hooks (`crate::moderation`,
//! `crate::provider_policy`). This module is the *supporting machinery* from
//! `design-abuse-safety-guardrails.md` §3:
//!
//! - a **report / flag path** — anyone (user, provider, AP, third party) can
//!   report an account / provider / job; reports are appended to a JSONL log
//!   that AP + provider ops read; and
//! - a **denylist** — accounts / providers / IPs an operator can *enforce* at
//!   the access point (refuse service) and at the provider (refuse to run a
//!   banned requestor's job). The design's "account + provider bans" + "per-AP
//!   denylists".
//!
//! Everything here is **off-chain and dependency-free** — no genesis, no runtime,
//! no `set_code`. A self-hosted node's own GPU is out of reach (design §0), so
//! this is an operator-owned policy layer, not a network-wide one.
//!
//! **Privacy (design §5):** a report records the *target* + a category — never
//! the prompt or response text. Ban lists hold identifiers only.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The kinds of target a report / ban may name.
pub const KINDS: &[&str] = &["account", "provider", "job", "ip"];

/// Canonicalise an account (or provider address) for comparison. An `0x`-prefixed
/// 32-byte hex chain key becomes its ss58 form (so a ban file may hold either
/// form and still match whatever the caller or the chain hands us); anything else
/// is returned trimmed.
pub fn canonical_account(s: &str) -> String {
    let t = s.trim();
    if t.len() == 66 && (t.starts_with("0x") || t.starts_with("0X")) {
        if let Ok(bytes) = hex::decode(&t[2..]) {
            if bytes.len() == 32 {
                use sp_core::crypto::Ss58Codec;
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                return sp_core::sr25519::Public::from_raw(arr).to_ss58check();
            }
        }
    }
    t.to_string()
}

/// An operator-owned denylist. Persisted as a small JSON file; also extendable
/// from the environment so a deploy can seed bans without editing files.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Denylist {
    /// Banned account ids (ss58 or `0x` hex; normalised on add).
    #[serde(default)]
    pub accounts: Vec<String>,
    /// Banned provider addresses (same form as accounts).
    #[serde(default)]
    pub providers: Vec<String>,
    /// Banned client IPs (exact match).
    #[serde(default)]
    pub ips: Vec<String>,
}

impl Denylist {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// True when nothing is banned.
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.providers.is_empty() && self.ips.is_empty()
    }

    /// The default denylist file: `GPN_DENY_FILE` or `~/.gpn/denylist.json`.
    pub fn default_path() -> PathBuf {
        if let Ok(p) = std::env::var("GPN_DENY_FILE") {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(format!("{home}/.gpn/denylist.json"))
    }

    /// Load from `path`. A missing or malformed file yields an empty list (a
    /// ban list must never crash the AP/provider — fail *open* to "no bans",
    /// which the caller can surface as a warning).
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Denylist>(&s).ok())
            .unwrap_or_default()
    }

    /// Load the default file **and** merge `GPN_DENY_ACCOUNTS` /
    /// `GPN_DENY_PROVIDERS` / `GPN_DENY_IPS` (comma-separated) on top.
    pub fn from_env() -> Self {
        let mut d = Self::load(&Self::default_path());
        d.merge_env();
        d
    }

    /// Merge the `GPN_DENY_*` environment variables into this list.
    pub fn merge_env(&mut self) {
        for v in parse_env_list(std::env::var("GPN_DENY_ACCOUNTS").ok()) {
            self.add_account(&v);
        }
        for v in parse_env_list(std::env::var("GPN_DENY_PROVIDERS").ok()) {
            self.add_provider(&v);
        }
        for v in parse_env_list(std::env::var("GPN_DENY_IPS").ok()) {
            self.add_ip(&v);
        }
    }

    /// Add an account to the denylist. Returns true if it was newly added.
    pub fn add_account(&mut self, a: &str) -> bool {
        push_unique(&mut self.accounts, canonical_account(a))
    }

    /// Add a provider to the denylist. Returns true if it was newly added.
    pub fn add_provider(&mut self, p: &str) -> bool {
        push_unique(&mut self.providers, canonical_account(p))
    }

    /// Add an IP to the denylist. Returns true if it was newly added.
    pub fn add_ip(&mut self, ip: &str) -> bool {
        push_unique(&mut self.ips, ip.trim().to_string())
    }

    /// Remove an account / provider / IP. Returns true if something was removed.
    pub fn remove(&mut self, kind: &str, value: &str) -> bool {
        let (v, vv) = match kind {
            "account" => (canonical_account(value), &mut self.accounts),
            "provider" => (canonical_account(value), &mut self.providers),
            "ip" => (value.trim().to_string(), &mut self.ips),
            _ => return false,
        };
        let before = vv.len();
        vv.retain(|x| x != &v);
        vv.len() != before
    }

    /// True when `a` (any form) is a banned account.
    pub fn is_account_banned(&self, a: &str) -> bool {
        let c = canonical_account(a);
        !c.is_empty() && self.accounts.iter().any(|x| x == &c)
    }

    /// True when `p` (any form) is a banned provider.
    pub fn is_provider_banned(&self, p: &str) -> bool {
        let c = canonical_account(p);
        !c.is_empty() && self.providers.iter().any(|x| x == &c)
    }

    /// True when `ip` is a banned client IP.
    pub fn is_ip_banned(&self, ip: &str) -> bool {
        let c = ip.trim();
        !c.is_empty() && self.ips.iter().any(|x| x == c)
    }

    /// Persist to `path` (creates the parent directory). Compact JSON.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let s = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        std::fs::write(path, s)
    }
}

/// Push `v` if non-empty and not already present. Returns whether it was added.
fn push_unique(v: &mut Vec<String>, val: String) -> bool {
    if val.is_empty() || v.iter().any(|x| x == &val) {
        return false;
    }
    v.push(val);
    true
}

/// Split a comma-separated env list into trimmed, non-empty entries.
fn parse_env_list(v: Option<String>) -> Vec<String> {
    v.unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A single abuse report. Content-free by construction (design §5).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Report {
    /// Opaque id for follow-up.
    pub report_id: String,
    /// Unix seconds.
    pub ts: u64,
    /// What kind of target: `account` | `provider` | `job` | `ip`.
    pub kind: String,
    /// The target (address / status URL / job id / IP).
    pub target: String,
    /// Optional prohibited-use category (e.g. `csam`, `weapons_mass_casualty`).
    #[serde(default)]
    pub category: Option<String>,
    /// Optional free-text reason (operator-supplied; never prompt content).
    #[serde(default)]
    pub reason: Option<String>,
    /// Who filed it (reporter IP or `loopback`).
    #[serde(default)]
    pub source: Option<String>,
}

impl Report {
    /// Validate the report's shape. `Ok(())` when it may be recorded.
    pub fn validate(&self) -> Result<(), String> {
        if self.target.trim().is_empty() {
            return Err("report target is required".into());
        }
        if !KINDS.contains(&self.kind.as_str()) {
            return Err(format!(
                "unknown report kind '{}' (expected one of {})",
                self.kind,
                KINDS.join(", ")
            ));
        }
        Ok(())
    }
}

/// Unix seconds.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A short opaque report id (8 random bytes, hex; time-based fallback).
pub fn new_report_id() -> String {
    use std::io::Read;
    let mut buf = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return hex::encode(buf);
        }
    }
    // No `/dev/urandom` (Windows, or a sandbox that hides it). The old fallback
    // was the epoch in seconds, so two reports filed in the same second got the
    // *same* id — on Windows that is every paired submission. Mix an OS-seeded
    // per-instance key (`RandomState`) with a process-wide counter and the
    // clock instead: distinct on every platform, no new dependency.
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// The default reports file: `GPN_REPORTS_FILE` or `~/.gpn/reports.jsonl`.
pub fn reports_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_REPORTS_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(format!("{home}/.gpn/reports.jsonl"))
}

/// Append one report as a JSON line (creates the parent directory).
pub fn append_report(path: &Path, r: &Report) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let line = serde_json::to_string(r).unwrap_or_default();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")?;
    Ok(())
}

/// Read up to `limit` most-recent reports, newest first. Malformed lines are
/// skipped. A missing file yields an empty list.
pub fn read_reports(path: &Path, limit: usize) -> Vec<Report> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<Report> = s
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Report>(l).ok())
        .collect();
    out.reverse();
    out.truncate(limit);
    out
}

/// Read **all** reports (no truncation), oldest first — for the transparency
/// summary, which needs the full population and the time range.
pub fn read_all_reports(path: &Path) -> Vec<Report> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Report>(l).ok())
        .collect()
}

/// A transparency summary of abuse-handling activity: report counts by kind and
/// by category, the time range, and the number of *active* bans. Content-free
/// (design §5) — it counts metadata, never prompts. Pure, so it is unit-tested
/// and the same function backs the `gpn_abuse_report` operator CLI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Total reports on file.
    pub total_reports: usize,
    /// Reports by `kind` (account/provider/job/ip), sorted by count desc.
    pub by_kind: Vec<(String, usize)>,
    /// Reports by `category`, sorted by count desc (uncategorised grouped as `""`).
    pub by_category: Vec<(String, usize)>,
    /// Oldest report timestamp (unix secs), 0 when none.
    pub first_ts: u64,
    /// Newest report timestamp (unix secs), 0 when none.
    pub last_ts: u64,
    /// Active banned accounts.
    pub banned_accounts: usize,
    /// Active banned providers.
    pub banned_providers: usize,
    /// Active banned IPs.
    pub banned_ips: usize,
}

/// Build a [`Summary`] from the reports and the current denylist. Ties in the
/// counts are broken alphabetically so the output is deterministic.
pub fn summarize(reports: &[Report], denylist: &Denylist) -> Summary {
    use std::collections::BTreeMap;
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_category: BTreeMap<String, usize> = BTreeMap::new();
    let mut first_ts = 0u64;
    let mut last_ts = 0u64;
    for r in reports {
        *by_kind.entry(r.kind.clone()).or_insert(0) += 1;
        *by_category
            .entry(r.category.clone().unwrap_or_default())
            .or_insert(0) += 1;
        if first_ts == 0 || r.ts < first_ts {
            first_ts = r.ts;
        }
        if r.ts > last_ts {
            last_ts = r.ts;
        }
    }
    let rank = |m: BTreeMap<String, usize>| {
        let mut v: Vec<(String, usize)> = m.into_iter().collect();
        // Highest count first; alphabetical tiebreak (already sorted by key).
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    Summary {
        total_reports: reports.len(),
        by_kind: rank(by_kind),
        by_category: rank(by_category),
        first_ts,
        last_ts,
        banned_accounts: denylist.accounts.len(),
        banned_providers: denylist.providers.len(),
        banned_ips: denylist.ips.len(),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Row 304 — the accountability registry (design `docs/design-provenance-watermark.md`
// §8). The mark on an artifact carries a job id; this registry is what turns that
// id into an answerable record: requester, provider, model, a **prompt hash**
// (never the prompt), and the time. Everything here is off-chain: no genesis, no
// runtime, no `set_code`.
// ─────────────────────────────────────────────────────────────────────────────

/// How long a job record is kept. Pinned to the public promise on
/// `https://gpncoin.ai/abuse` (12 months) — a registry that forgets sooner
/// cannot answer a complaint filed in month two.
pub const RETENTION_DAYS: u64 = 365;

/// The stated answer deadline for a report, in business days (the same 5 days
/// `https://gpncoin.ai/abuse` promises).
pub const RESPONSE_DEADLINE_BUSINESS_DAYS: u32 = 5;

/// One accountability record per created job. Content-free by construction:
/// the prompt is stored as a SHA-256 digest **only**, never as text — a hash
/// proves what was investigated without retaining possibly-unlawful content.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobRecord {
    pub job_id: u64,
    /// `ImageGeneration` / `AudioGeneration` / `LLMInference` / …
    pub job_kind: String,
    /// The provider that served it (ss58 or `0x` hex, as the AP knew it).
    pub provider: String,
    pub model: String,
    /// `sha256:<64 hex>` of the prompt — never the prompt itself.
    pub prompt_sha256: String,
    /// Character count, so a hash can be matched against a known prompt.
    pub prompt_chars: usize,
    /// Unix seconds at job creation.
    pub created_at: u64,
    /// The IP address the request came from (owner decision, 2026-12-14): a job
    /// id resolves to where the request was made, not only to which provider
    /// served it. `None` when the AP could not read a peer address (loopback
    /// tests, proxied paths) — the record is still written without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requestor_ip: Option<String>,
}

impl JobRecord {
    /// Attach the requestor's IP (row 423).
    pub fn with_ip(mut self, ip: Option<String>) -> Self {
        self.requestor_ip = ip.filter(|s| !s.trim().is_empty());
        self
    }

    /// Build a record, hashing the prompt and discarding its text.
    pub fn new(
        job_id: u64,
        job_kind: &str,
        provider: &str,
        model: &str,
        prompt: &str,
        created_at: u64,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(prompt.as_bytes());
        Self {
            job_id,
            job_kind: job_kind.to_string(),
            provider: provider.trim().to_string(),
            model: model.trim().to_string(),
            prompt_sha256: format!("sha256:{}", hex::encode(h.finalize())),
            prompt_chars: prompt.chars().count(),
            created_at,
            requestor_ip: None,
        }
    }
}

/// A report filed against an artifact. Holds a digest of the artifact, the
/// detection verdict and (when the mark verified) the job id it carried — never
/// the artifact's bytes and never an identity.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactReport {
    pub report_id: String,
    pub ts: u64,
    /// `image` or `audio`.
    pub artifact_kind: String,
    /// `sha256:<hex>` of the reported bytes, so a later export can prove the
    /// reported artifact is the one that was investigated.
    pub artifact_sha256: String,
    /// The detection endpoint's verdict for this artifact.
    pub mark_verified: bool,
    /// The job id the mark decoded to, when it verified.
    #[serde(default)]
    pub job_id: Option<u64>,
    /// Optional reporter note (operator-supplied; never artifact content).
    #[serde(default)]
    pub note: Option<String>,
}

/// Default registry file: `GPN_ABUSE_REGISTRY` or `~/.gpn/abuse-registry.jsonl`.
pub fn registry_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_ABUSE_REGISTRY") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(format!("{home}/.gpn/abuse-registry.jsonl"))
}

/// Default artifact-report file: `GPN_ABUSE_ARTIFACT_REPORTS` or
/// `~/.gpn/abuse-artifact-reports.jsonl`.
pub fn artifact_reports_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_ABUSE_ARTIFACT_REPORTS") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(format!("{home}/.gpn/abuse-artifact-reports.jsonl"))
}

fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    writeln!(f, "{line}")?;
    Ok(())
}

/// Record one created job, then prune anything past the retention window.
/// A failure to record is the caller's to log and to decide on; it must never
/// silently vanish, so it is returned.
pub fn record_job(path: &Path, rec: &JobRecord) -> std::io::Result<()> {
    let line = serde_json::to_string(rec).unwrap_or_default();
    append_line(path, &line)?;
    let _ = prune_registry(path, now_secs(), RETENTION_DAYS);
    Ok(())
}

/// Read every job record (oldest first). Malformed lines are skipped, not fatal.
pub fn read_job_records(path: &Path) -> Vec<JobRecord> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<JobRecord>(l).ok())
        .collect()
}

/// Resolve a job id to its record. The last record for an id wins (a re-created
/// or re-routed job supersedes the earlier row).
pub fn lookup_job(path: &Path, job_id: u64) -> Option<JobRecord> {
    read_job_records(path)
        .into_iter()
        .rev()
        .find(|r| r.job_id == job_id)
}

/// Drop records older than `retention_days`, rewriting the file atomically.
/// Returns how many were dropped. A missing file is zero, not an error.
pub fn prune_registry(path: &Path, now: u64, retention_days: u64) -> std::io::Result<usize> {
    let records = read_job_records(path);
    if records.is_empty() {
        return Ok(0);
    }
    let cutoff = now.saturating_sub(retention_days.saturating_mul(86_400));
    let kept: Vec<&JobRecord> = records.iter().filter(|r| r.created_at >= cutoff).collect();
    let dropped = records.len() - kept.len();
    if dropped == 0 {
        return Ok(0);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut body = String::new();
    for r in kept {
        body.push_str(&serde_json::to_string(r).unwrap_or_default());
        body.push('\n');
    }
    std::fs::write(&tmp, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
    Ok(dropped)
}

/// Append one artifact report.
pub fn append_artifact_report(path: &Path, r: &ArtifactReport) -> std::io::Result<()> {
    let line = serde_json::to_string(r).unwrap_or_default();
    append_line(path, &line)
}

/// Read all artifact reports (oldest first).
pub fn read_artifact_reports(path: &Path) -> Vec<ArtifactReport> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<ArtifactReport>(l).ok())
        .collect()
}

/// Look up one artifact report by its id.
pub fn lookup_artifact_report(path: &Path, report_id: &str) -> Option<ArtifactReport> {
    read_artifact_reports(path)
        .into_iter()
        .rev()
        .find(|r| r.report_id == report_id)
}

/// `sha256:<hex>` of an artifact's bytes (used to bind a report to the file).
pub fn sha256_tag(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// The canonical text an evidence package is signed over. Fixed field order and
/// label — never `serde_json`'s (unordered) map rendering.
pub fn canonical_evidence_text(pkg: &serde_json::Value) -> String {
    let s = |k: &str| -> String {
        pkg.get(k)
            .map(|v| match v {
                serde_json::Value::String(x) => x.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default()
    };
    let reports = pkg
        .get("report_ids")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    format!(
        "gpn-evidence-v1\njob_id={}\njob_kind={}\nprovider={}\nrequestor={}\nmodel={}\nprompt_sha256={}\nprompt_chars={}\ncreated_at={}\nexported_at={}\ngpn_version={}\nreport_ids={}",
        s("job_id"),
        s("job_kind"),
        s("provider"),
        s("requestor"),
        s("model"),
        s("prompt_sha256"),
        s("prompt_chars"),
        s("created_at"),
        s("exported_at"),
        s("gpn_version"),
        reports
    )
}

/// Build an unsigned evidence package for one job.
pub fn evidence_package(
    rec: &JobRecord,
    requestor: Option<&str>,
    gpn_version: &str,
    report_ids: &[String],
    exported_at: u64,
) -> serde_json::Value {
    serde_json::json!({
        "format": "gpn-evidence-v1",
        "job_id": rec.job_id,
        "job_kind": rec.job_kind,
        "provider": rec.provider,
        "requestor": requestor.unwrap_or(""),
        "model": rec.model,
        "prompt_sha256": rec.prompt_sha256,
        "prompt_chars": rec.prompt_chars,
        "prompt_stored": false,
        "created_at": rec.created_at,
        "exported_at": exported_at,
        "gpn_version": gpn_version,
        "report_ids": report_ids,
        "retention_days": RETENTION_DAYS,
        "identity_resolution": "operator only — https://gpncoin.ai/abuse",
    })
}

/// Sign an evidence package with an ed25519 secret (hex, 32 or 64 bytes) and
/// attach `signing_key` + `signature`. Production passes the GPN release key, so
/// an export verifies against the same key a node already trusts.
pub fn sign_evidence(pkg: &mut serde_json::Value, secret_hex: &str) -> Result<(), String> {
    use ed25519_dalek::Signer;
    let raw = hex::decode(secret_hex.trim().trim_start_matches("0x"))
        .map_err(|e| format!("signing key is not hex: {e}"))?;
    let sk = match raw.len() {
        32 => {
            let mut seed = [0u8; 32];
            seed.copy_from_slice(&raw);
            ed25519_dalek::SigningKey::from_bytes(&seed)
        }
        64 => {
            let mut kp = [0u8; 64];
            kp.copy_from_slice(&raw);
            ed25519_dalek::SigningKey::from_keypair_bytes(&kp)
                .map_err(|e| format!("signing key is malformed: {e}"))?
        }
        n => return Err(format!("signing key must be 32 or 64 bytes, got {n}")),
    };
    let text = canonical_evidence_text(pkg);
    let sig = sk.sign(text.as_bytes());
    pkg["signing_key"] = serde_json::json!(hex::encode(sk.verifying_key().to_bytes()));
    pkg["signature"] = serde_json::json!(hex::encode(sig.to_bytes()));
    Ok(())
}

/// Verify an evidence package against a public key. Returns false on any
/// mismatch — a tampered field, a wrong key, a missing signature.
pub fn verify_evidence(pkg: &serde_json::Value, pubkey_hex: &str) -> bool {
    use ed25519_dalek::Verifier;
    let key = pkg
        .get("signing_key")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sig_hex = pkg.get("signature").and_then(|v| v.as_str()).unwrap_or("");
    let expect = pubkey_hex
        .trim()
        .trim_start_matches("0x")
        .to_ascii_lowercase();
    if key.is_empty() || sig_hex.is_empty() || key.to_ascii_lowercase() != expect {
        return false;
    }
    let Ok(key_bytes) = hex::decode(key) else {
        return false;
    };
    let Ok(key_arr) = <[u8; 32]>::try_from(key_bytes.as_slice()) else {
        return false;
    };
    let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&key_arr) else {
        return false;
    };
    let Ok(sig_bytes) = hex::decode(sig_hex) else {
        return false;
    };
    let Ok(sig_arr) = <[u8; 64]>::try_from(sig_bytes.as_slice()) else {
        return false;
    };
    let sig = ed25519_dalek::Signature::from_bytes(&sig_arr);
    vk.verify(canonical_evidence_text(pkg).as_bytes(), &sig)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "gpn-abuse-test-{}-{}.json",
            name,
            std::process::id()
        ));
        p
    }

    #[test]
    fn canonical_account_converts_hex_to_ss58_and_passes_through() {
        let hex = "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d";
        let ss58 = canonical_account(hex);
        assert!(ss58.starts_with('5'), "expected ss58, got {ss58}");
        // Idempotent on an ss58 value.
        assert_eq!(canonical_account(&ss58), ss58);
        // Non-address text is just trimmed.
        assert_eq!(canonical_account("  hello  "), "hello");
    }

    #[test]
    fn denylist_add_dedup_and_empty_is_rejected() {
        let mut d = Denylist::new();
        assert!(d.is_empty());
        assert!(d.add_account("alice"));
        assert!(!d.add_account("alice"), "duplicate must not re-add");
        assert!(!d.add_account("   "), "blank entry must not be added");
        assert_eq!(d.accounts.len(), 1);
    }

    #[test]
    fn denylist_membership_hex_and_ss58_match() {
        let mut d = Denylist::new();
        let hex = "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d";
        d.add_account(hex);
        // The ss58 form of the same key must match the hex ban.
        assert!(d.is_account_banned(&canonical_account(hex)));
        assert!(d.is_account_banned(hex));
        assert!(!d.is_account_banned("5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty"));
    }

    #[test]
    fn denylist_provider_and_ip_and_removal() {
        let mut d = Denylist::new();
        d.add_provider("5EnqSp5Q");
        d.add_ip("203.0.113.7");
        assert!(d.is_provider_banned("5EnqSp5Q"));
        assert!(d.is_ip_banned("203.0.113.7"));
        assert!(!d.is_ip_banned("198.51.100.1"));
        assert!(d.remove("ip", "203.0.113.7"));
        assert!(!d.is_ip_banned("203.0.113.7"));
        assert!(!d.remove("ip", "203.0.113.7"), "second removal is a no-op");
        assert!(!d.is_empty());
    }

    #[test]
    fn denylist_roundtrips_through_a_file() {
        let path = tmp("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut d = Denylist::new();
        d.add_account("alice");
        d.add_ip("10.0.0.9");
        d.save(&path).unwrap();
        let back = Denylist::load(&path);
        assert_eq!(back, d);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn denylist_load_missing_file_is_empty_not_fatal() {
        let path = tmp("missing");
        let _ = std::fs::remove_file(&path);
        assert!(Denylist::load(&path).is_empty());
    }

    #[test]
    fn empty_strings_are_never_banned() {
        let d = Denylist::new();
        assert!(!d.is_account_banned(""));
        assert!(!d.is_provider_banned("  "));
        assert!(!d.is_ip_banned(""));
    }

    #[test]
    fn report_validate_checks_kind_and_target() {
        let mut r = Report {
            report_id: "abc".into(),
            ts: 0,
            kind: "account".into(),
            target: "5Alice".into(),
            category: Some("csam".into()),
            reason: None,
            source: None,
        };
        assert!(r.validate().is_ok());
        r.kind = "nonsense".into();
        assert!(r.validate().is_err());
        r.kind = "account".into();
        r.target = "   ".into();
        assert!(r.validate().is_err());
    }

    #[test]
    fn reports_roundtrip_newest_first() {
        let path = tmp("reports");
        let _ = std::fs::remove_file(&path);
        for (i, id) in ["a", "b", "c"].iter().enumerate() {
            let r = Report {
                report_id: (*id).to_string(),
                ts: i as u64,
                kind: "job".into(),
                target: format!("{i}"),
                category: None,
                reason: None,
                source: Some("loopback".into()),
            };
            append_report(&path, &r).unwrap();
        }
        let back = read_reports(&path, 10);
        assert_eq!(
            back.iter()
                .map(|r| r.report_id.as_str())
                .collect::<Vec<_>>(),
            vec!["c", "b", "a"]
        );
        assert_eq!(read_reports(&path, 2).len(), 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn summarize_counts_kinds_categories_range_and_bans() {
        let mk = |id: &str, ts: u64, kind: &str, cat: Option<&str>| Report {
            report_id: id.into(),
            ts,
            kind: kind.into(),
            target: format!("t-{id}"),
            category: cat.map(|c| c.to_string()),
            reason: None,
            source: None,
        };
        let reports = vec![
            mk("a", 100, "account", Some("csam")),
            mk("b", 300, "account", Some("csam")),
            mk("c", 200, "ip", Some("weapons_mass_casualty")),
            mk("d", 400, "job", None),
        ];
        let mut d = Denylist::new();
        d.add_account("alice");
        d.add_provider("bob");
        d.add_ip("10.0.0.1");
        let s = summarize(&reports, &d);
        assert_eq!(s.total_reports, 4);
        assert_eq!(
            s.by_kind,
            vec![("account".into(), 2), ("ip".into(), 1), ("job".into(), 1)]
        );
        assert_eq!(
            s.by_category,
            vec![
                ("csam".into(), 2),
                ("".into(), 1),
                ("weapons_mass_casualty".into(), 1)
            ]
        );
        assert_eq!((s.first_ts, s.last_ts), (100, 400));
        assert_eq!(
            (s.banned_accounts, s.banned_providers, s.banned_ips),
            (1, 1, 1)
        );
    }

    #[test]
    fn summarize_empty_is_zeroed() {
        let s = summarize(&[], &Denylist::new());
        assert_eq!(s, Summary::default());
        assert_eq!(s.total_reports, 0);
    }

    #[test]
    fn read_all_reports_preserves_order_and_skips_malformed() {
        let path = tmp("all-reports");
        let _ = std::fs::remove_file(&path);
        std::fs::write(
            &path,
            "{\"report_id\":\"a\",\"ts\":1,\"kind\":\"job\",\"target\":\"1\"}\nnot json\n\n{\"report_id\":\"b\",\"ts\":2,\"kind\":\"ip\",\"target\":\"2\"}\n",
        )
        .unwrap();
        let all = read_all_reports(&path);
        assert_eq!(
            all.iter().map(|r| r.report_id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn row_304_a_job_record_keeps_a_prompt_hash_and_never_the_prompt() {
        let rec = JobRecord::new(
            7,
            "ImageGeneration",
            "5FCwsMfV",
            "sdxl",
            "a secret prompt",
            1000,
        );
        assert_eq!(rec.prompt_chars, 15);
        assert!(rec.prompt_sha256.starts_with("sha256:"));
        assert_eq!(rec.prompt_sha256.len(), 7 + 64);
        let line = serde_json::to_string(&rec).unwrap();
        assert!(
            !line.contains("secret"),
            "the prompt text must not be stored: {line}"
        );
    }

    // Row 423 (owner, 2026-12-14): a job id must say WHERE the request came
    // from, not only who served it.
    #[test]
    fn row_423_a_job_record_carries_the_requestor_ip_and_old_records_still_parse() {
        let rec = JobRecord::new(9, "ImageGeneration", "5FCws", "sdxl", "p", 1000)
            .with_ip(Some("203.0.113.7".to_string()));
        assert_eq!(rec.requestor_ip.as_deref(), Some("203.0.113.7"));
        let line = serde_json::to_string(&rec).unwrap();
        assert!(line.contains("\"requestor_ip\":\"203.0.113.7\""), "{line}");
        // No IP → the field is omitted, the record is still valid.
        let no_ip = JobRecord::new(10, "ImageGeneration", "5FCws", "sdxl", "p", 1000);
        let line2 = serde_json::to_string(&no_ip).unwrap();
        assert!(!line2.contains("requestor_ip"), "{line2}");
        // A record written before this change (no field) parses to None.
        let old = r#"{"job_id":1,"job_kind":"ImageGeneration","provider":"p","model":"m","prompt_sha256":"sha256:00","prompt_chars":1,"created_at":1}"#;
        let parsed: JobRecord = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.requestor_ip, None);
    }

    #[test]
    fn row_304_lookup_resolves_the_latest_record_and_prune_drops_expired() {
        let path = tmp("registry-304");
        let _ = std::fs::remove_file(&path);
        // 400 days ago, then today for the same job id.
        let old = now_secs().saturating_sub(400 * 86_400);
        record_job(
            &path,
            &JobRecord::new(11, "AudioGeneration", "5ENqSp5Q", "qwen", "early", old),
        )
        .unwrap();
        record_job(
            &path,
            &JobRecord::new(
                11,
                "AudioGeneration",
                "5ENqSp5Q",
                "qwen",
                "later",
                now_secs(),
            ),
        )
        .unwrap();
        let hit = lookup_job(&path, 11).unwrap();
        assert!(hit.created_at >= old);
        assert_eq!(hit.model, "qwen");
        // The 400-day-old row was pruned by record_job's own retention sweep.
        let dropped = prune_registry(&path, now_secs(), RETENTION_DAYS).unwrap();
        assert_eq!(dropped, 0, "nothing older than the window should remain");
        assert_eq!(read_job_records(&path).len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn row_304_an_evidence_package_round_trips_and_detects_a_tampered_field() {
        let sk_hex = "0548bf0977ec0a1c7048aafb82fc0a8d706024a72dec17dd6547f27609692ffd";
        let rec = JobRecord::new(42, "ImageGeneration", "5FCwsMfV", "sdxl", "p", 1000);
        let mut pkg = evidence_package(&rec, Some("5Ft5q2AV"), "0.3.86", &["r1".into()], 2000);
        sign_evidence(&mut pkg, sk_hex).unwrap();
        let pk = pkg["signing_key"].as_str().unwrap().to_string();
        assert!(verify_evidence(&pkg, &pk), "a signed package must verify");
        // Any changed field breaks the signature.
        let mut tampered = pkg.clone();
        tampered["requestor"] = serde_json::json!("5SomethingElse");
        assert!(!verify_evidence(&tampered, &pk));
        // A different key is refused even with a valid signature over the same text.
        assert!(!verify_evidence(&pkg, &"00".repeat(32)));
        // No identity leaks into the canonical text by default: an empty requestor
        // renders as an empty value, not as null literal.
        let bare = evidence_package(&rec, None, "0.3.86", &[], 2000);
        assert!(canonical_evidence_text(&bare).contains("requestor=\n"));
    }

    #[test]
    fn new_report_id_is_nonempty_and_varies() {
        let a = new_report_id();
        let b = new_report_id();
        assert!(!a.is_empty());
        assert_ne!(a, b, "ids should differ across calls");
        // Burst uniqueness: the Windows fallback used to be a one-second
        // timestamp, so any two reports in the same second collided.
        let ids: std::collections::HashSet<String> = (0..1_000).map(|_| new_report_id()).collect();
        assert_eq!(ids.len(), 1_000, "ids must be unique within one second");
    }
}
