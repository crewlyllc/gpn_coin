//! Channel-lane job records (row 386).
//!
//! A channel job is settled off-chain: the provider numbers it, the AP signs a
//! state update, and **nothing ever reaches the chain**. `GET /jobs` reads its
//! rows from `ComputeMarketplace::JobState`, so a job served on the channel lane
//! is invisible there — which is why `scripts/canary-report.py --auto` could not
//! bridge a release whose only work went down that lane (0.3.98: a real chat
//! request was served on channel 17, job `1796621120300`, and the canary
//! refused with "no job Completed").
//!
//! This module keeps the missing record: every channel job the AP served is
//! written to `channel-jobs.json` beside `assignments.json`, and the scheduler's
//! `GET /jobs` merges these rows in with `payment: "channel"` so a channel job
//! is an on-chain-equivalent entry for anything that reads the jobs listing.
//!
//! Only *completed* work is recorded. A refunded channel job (`ok: false`) moves
//! no value and must not be proof of anything.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where channel-served job records live. Overridable for tests and for an AP
/// whose state lives outside `$HOME`; else beside `assignments.json`.
pub fn store_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_CHANNEL_JOBS_STORE") {
        let p = p.trim();
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".gpn").join("channel-jobs.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Record one **completed** channel job. Best-effort: a failed write is muted to
/// stderr for the caller — losing the record must never fail a job the caller
/// was already charged for, it only keeps that job out of the canary proof.
pub fn record(job_id: u64, provider: &str, channel_id: u64, kind: &str) {
    record_at(&store_path(), job_id, provider, channel_id, kind);
}

/// [`record`] against an explicit store path (tests).
pub fn record_at(path: &Path, job_id: u64, provider: &str, channel_id: u64, kind: &str) {
    let rec = serde_json::json!({
        "state": "Completed",
        "payment": "channel",
        "channel_id": channel_id,
        "provider": provider,
        "kind": kind,
        "recorded_at": now_secs(),
    });
    if let Err(e) = crate::llm::merge_json_object(path, &job_id.to_string(), rec) {
        eprintln!(
            "[channel-jobs] job {job_id} served but not recorded at {}: {e}",
            path.display()
        );
    }
}

/// Every recorded channel job, keyed by id. Unreadable/absent store = empty.
pub fn all() -> Vec<(u64, serde_json::Value)> {
    all_at(&store_path())
}

pub fn all_at(path: &Path) -> Vec<(u64, serde_json::Value)> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(&s) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, serde_json::Value)> = m
        .into_iter()
        .filter_map(|(k, v)| k.parse::<u64>().ok().map(|id| (id, v)))
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out
}

/// One recorded channel job by id.
pub fn get(job_id: u64) -> Option<serde_json::Value> {
    all()
        .into_iter()
        .find(|(id, _)| *id == job_id)
        .map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_store(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "gpn-channel-jobs-{}-{}-{}",
            tag,
            std::process::id(),
            now_secs()
        ));
        let _ = std::fs::create_dir_all(&d);
        d.join("channel-jobs.json")
    }

    #[test]
    fn records_a_completed_channel_job_where_the_jobs_listing_reads_it() {
        let p = tmp_store("record");
        record_at(&p, 1796621120300, "5ENqSp", 17, "llm");
        let rows = all_at(&p);
        assert_eq!(rows.len(), 1);
        let (id, v) = &rows[0];
        assert_eq!(*id, 1796621120300);
        assert_eq!(v["state"], "Completed");
        assert_eq!(v["payment"], "channel");
        assert_eq!(v["channel_id"], 17);
        assert_eq!(v["provider"], "5ENqSp");
        assert!(get_at(&p, 1796621120300).is_some());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn absent_store_reads_as_empty_not_an_error() {
        let p = tmp_store("absent");
        assert!(all_at(&p).is_empty());
        assert!(get_at(&p, 1).is_none());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    fn get_at(path: &Path, job_id: u64) -> Option<serde_json::Value> {
        all_at(path)
            .into_iter()
            .find(|(id, _)| *id == job_id)
            .map(|(_, v)| v)
    }
}
