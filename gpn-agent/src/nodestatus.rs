//! Status probes + status-document builder shared by the local dashboards.
//!
//! `gpn_node` (single-binary supervisor) and `gpn_fleet` (fleet supervisor) are
//! two different launchers, but the dashboard should say the same thing on
//! both: node/peer/height/GPU/job state, read over the node's own JSON-RPC and
//! the local GPU probe. This module holds those reads so neither supervisor
//! grows its own copy of the HTTP plumbing.
//!
//! Everything here is **best effort and short-timeout**: a dashboard must never
//! hang or lie because the node is starting, the GPU probe is slow, or ollama
//! is down. Unreachable ⇒ `None`/empty, rendered as `—`/`null` by the page.

use std::time::Duration;

/// Cheap HTTP client builder: the dashboard polls, so keep the timeout small.
fn client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()
}

/// `system_health` → `(peers, is_syncing)`. `None` when the RPC is unreachable.
pub fn health(rpc_port: u16) -> Option<(u64, bool)> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"system_health","params":[]});
    let resp: serde_json::Value = client()?
        .post(format!("http://127.0.0.1:{rpc_port}"))
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let r = resp.get("result")?;
    let peers = r.get("peers")?.as_u64()?;
    let syncing = r
        .get("isSyncing")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some((peers, syncing))
}

/// Live connected-peer count from `system_peers` (the **network service's**
/// connection table), not `system_health`.
///
/// `system_health.peers` is the sync engine's session counter: it reads 0 while
/// a peer is connected but between sync sessions (row 385, measured 2026-12-06:
/// one connected peer importing blocks, `system_health` ⇒ `peers: 0`).
/// `system_peers` returns the networks' connected peers, so it is the honest
/// number an operator reads. `None` when the RPC did not answer — never a 0 we
/// invented.
pub fn live_peers(rpc_port: u16) -> Option<u64> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"system_peers","params":[]});
    let resp: serde_json::Value = client()?
        .post(format!("http://127.0.0.1:{rpc_port}"))
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let arr = resp.get("result")?.as_array()?;
    Some(arr.len() as u64)
}

/// Pick the operator-visible peer count: the network service's live count wins
/// over the sync engine's session count; fall back to sync only when live could
/// not be read (row 385). This is the regression's heart, kept pure so it can be
/// tested without an RPC: a live 1 is never replaced by the sync engine's 0.
pub fn resolve_peers(live: Option<u64>, sync: Option<u64>) -> Option<u64> {
    live.or(sync)
}

/// Best block number from `chain_getHeader`.
pub fn best_block(rpc_port: u16) -> Option<u64> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"chain_getHeader","params":[]});
    let resp: serde_json::Value = client()?
        .post(format!("http://127.0.0.1:{rpc_port}"))
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let hex = resp.get("result")?.get("number")?.as_str()?;
    u64::from_str_radix(hex.trim_start_matches("0x"), 16).ok()
}

/// The version the RUNNING node process reports over `system_version`.
///
/// `None` when the RPC is unreachable, or when the answer is empty — the panel
/// must never substitute the supervisor's own number for the node's (row 344:
/// that substitution is exactly how a stale supervisor printed a version that
/// was false of every other process on the box).
pub fn node_version(rpc_port: u16) -> Option<String> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"system_version","params":[]});
    let resp: serde_json::Value = client()?
        .post(format!("http://127.0.0.1:{rpc_port}"))
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let raw = resp.get("result")?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    // Substrate answers `0.3.91` on this fork, but a future build may answer
    // `gpn-node 0.3.91-abcdef`; take the leading digit-looking token.
    let token = raw
        .split_whitespace()
        .find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or(raw);
    Some(token.to_string())
}

/// The three versions an operator has to see side by side (row 344).
///
/// `supervisor` is the binary serving the page, `node` is what `system_version`
/// answered, `latest` is the newest version the updater has seen. A skew is the
/// one condition the page must not hide: it is marked, and the `fix` names the
/// command that starts the newest installed bundle.
pub fn versions_doc(
    supervisor: &str,
    node: Option<&str>,
    latest: Option<&str>,
) -> serde_json::Value {
    use serde_json::json;

    let node_known = node.filter(|n| !n.trim().is_empty()).map(str::trim);
    let mut newest = supervisor.trim();
    if let Some(n) = node_known {
        if crate::update::is_newer(n, newest) {
            newest = n;
        }
    }
    if let Some(l) = latest.filter(|l| !l.trim().is_empty()).map(str::trim) {
        if crate::update::is_newer(l, newest) {
            newest = l;
        }
    }
    let node_differs = node_known.is_some_and(|n| n != supervisor.trim());
    let supervisor_behind = latest
        .filter(|l| !l.trim().is_empty())
        .is_some_and(|l| crate::update::is_newer(l.trim(), supervisor.trim()));
    let skew = node_differs || supervisor_behind;

    json!({
        "supervisor": supervisor.trim(),
        "node": node_known,
        "latest": latest.map(str::trim),
        "newest": newest,
        "skew": skew,
        // The command from the row: start the newest installed bundle. Only a
        // skew gets one; a consistent box shows nothing to do.
        "fix": skew.then(|| format!("start data\\update\\versions\\{newest}\\gpn_node.exe")),
    })
}

/// Row 351: the sentence the dashboard's VRAM slot shows when no tool can read
/// the card. `None` = the card was measured, or no vendor tool exists.
pub fn unreadable_vram_note() -> Option<String> {
    crate::gpu::last_condition().map(|c| c.sentence())
}

/// GPU name + VRAM/utilisation as one-line strings for the dashboard.
///
/// `GPUMonitor` falls back to a placeholder when no tool answers, so an
/// "Unknown GPU" is reported as *not detected* rather than as hardware.
pub fn gpu_summary() -> (String, String, f64) {
    // Row 351: when no tool can read the card, show the measured reason in the
    // same slot the dashboard uses for `VRAM used/total MiB` — a bare dash is
    // what made a driver/library mismatch look like "not measured yet".
    let unreadable = || unreadable_vram_note().unwrap_or_default();
    let Ok(mon) = crate::gpu::GPUMonitor::new() else {
        return ("not detected".into(), unreadable(), 0.0);
    };
    match mon.get_gpu_info() {
        Ok(info) if info.model_name != "Unknown GPU" => {
            let used = info.vram_used_mb;
            let total = info.vram_total_bytes / (1024 * 1024);
            let total_gb = info.vram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            (
                info.model_name,
                format!(
                    "VRAM {used}/{total} MiB · {}% util · {}C",
                    info.gpu_utilization_percent, info.temperature_celsius as u32
                ),
                total_gb,
            )
        }
        _ => ("not detected".into(), unreadable(), 0.0),
    }
}

/// The account's **total free balance** (item #211 (b)) — the number an
/// operator needs next to "Earnings today", which is a delta and cannot answer
/// "how much do I have?".
///
/// Read over the node's own RPC (subxt, `System::Account`) with a short
/// timeout, cached for [`BALANCE_TTL`] so a page polling every couple of
/// seconds is not a stream of websocket handshakes. `None` = could not read
/// (node starting, RPC down) and the page renders `—`; it never guesses.
pub fn total_balance_gpn(rpc_port: u16, account: &str) -> Option<f64> {
    account_snapshot(rpc_port, account).map(|(balance, _nonce)| balance)
}

/// One cached `System::Account` read shared by the balance card and the
/// earnings ledger (item #211/#212) — two panels, one RPC call.
pub fn account_snapshot(rpc_port: u16, account: &str) -> Option<(f64, u64)> {
    use std::sync::Mutex;
    use std::time::Instant;
    static CACHE: Mutex<Option<(Instant, String, Option<(f64, u64)>)>> = Mutex::new(None);

    if account.trim().is_empty() {
        return None;
    }
    let mut cache = match CACHE.lock() {
        Ok(c) => c,
        Err(p) => p.into_inner(),
    };
    if let Some((at, who, val)) = cache.as_ref() {
        let ttl = if val.is_some() {
            BALANCE_TTL
        } else {
            BALANCE_RETRY
        };
        if who == account && at.elapsed() < ttl {
            return *val;
        }
    }
    let endpoint = format!("ws://127.0.0.1:{rpc_port}");
    let read = crate::chain::read_balance_blocking(&endpoint, account, BALANCE_TIMEOUT)
        .ok()
        .map(|i| (i.balance, i.nonce));
    *cache = Some((Instant::now(), account.to_string(), read));
    read
}

/// How long a dashboard balance read is reused.
const BALANCE_TTL: Duration = Duration::from_secs(30);
/// How soon a failed read may be retried: subxt's first connect fetches
/// metadata, so a cold read legitimately takes seconds, and a node that has
/// just come up must not show a stale dash for a whole minute.
const BALANCE_RETRY: Duration = Duration::from_secs(5);
/// A dashboard poll must never hang on a starting node.
const BALANCE_TIMEOUT: Duration = Duration::from_secs(5);

/// Today's earnings (item #212): chain balance growth since the day's baseline,
/// or the reason there is no usable figure.
///
/// The figure is folded into a persisted day ledger ([`crate::earnings`]) on
/// every call, so a node that is running accumulates the day even when nobody
/// has the dashboard open. `(value, note)` — `None` means "show a dash".
pub fn earnings_today(rpc_port: u16, account: &str) -> (Option<f64>, String) {
    match account_snapshot(rpc_port, account) {
        Some((balance, nonce)) => {
            crate::earnings::sample(&earnings_base(), crate::earnings::now_ms(), balance, nonce)
        }
        None => (
            None,
            "no figure: the node did not answer a balance read".to_string(),
        ),
    }
}

/// Where the day ledger lives: `GPN_BASE_PATH` if set (the same override the
/// node honours), else the OS default base path.
fn earnings_base() -> std::path::PathBuf {
    std::env::var("GPN_BASE_PATH")
        .ok()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(crate::firstrun::default_base_path)
}

/// Models the local ollama reports as present (best effort, short timeout).
pub fn ollama_models(ollama_url: &str) -> Vec<String> {
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(700))
        .build()
    else {
        return Vec::new();
    };
    let url = format!("{}/api/tags", ollama_url.trim_end_matches('/'));
    let Some(v) = client
        .get(url)
        .send()
        .ok()
        .and_then(|r| r.json::<serde_json::Value>().ok())
    else {
        return Vec::new();
    };
    let mut out: Vec<String> = v
        .get("models")
        .and_then(|m| m.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out.truncate(12);
    out
}

/// Inputs the supervisor knows that the probes cannot infer.
pub struct StatusParams<'a> {
    /// Is the node child process up? (supervisor-owned)
    pub node_up: bool,
    /// Active network / chain name.
    pub chain: &'a str,
    /// Node JSON-RPC port.
    pub rpc_port: u16,
    /// Balance/identity account shown on the panel.
    pub account: &'a str,
    /// Version-standby: syncing but not mining (update cutoff).
    pub standby: bool,
    /// Per-child rows for the panel (label/up/pid/…). May be empty.
    pub children: Vec<serde_json::Value>,
    /// ollama base URL for the model inventory.
    pub ollama: &'a str,
}

/// The JSON document behind `GET /api/status` (the dashboard page's data).
pub fn status_doc(p: &StatusParams<'_>) -> serde_json::Value {
    use serde_json::json;

    // Row 385: `peers` is the network service's live connection count;
    // `system_health`'s sync-session count is reported beside it as
    // `peers_sync`, so the honest figure is not replaced by the sync engine's 0.
    // If `system_peers` cannot be read, fall back to the sync count rather than
    // showing nothing; if neither answers, peers is null.
    let sync = health(p.rpc_port);
    let peers_sync = sync.map(|(s, _)| s);
    let syncing = sync.map(|(_, sy)| sy).unwrap_or(false);
    let peers = resolve_peers(live_peers(p.rpc_port), peers_sync);
    let best = best_block(p.rpc_port);
    let idle = crate::idle::current();
    let idle_active = idle.is_some();
    // Mining is on when the node is up, not idle, and not in version standby.
    let mining = p.node_up && !idle_active && !p.standby;
    let (gpu, vram, vram_gb) = gpu_summary();
    // One GPU, one job: the provider holds this flag for a job's whole duration.
    let job_running = crate::gpu_yield::yield_flag_path().exists();
    let job = if job_running {
        json!({"kind": "ai job", "id": null, "model": ""})
    } else {
        serde_json::Value::Null
    };
    // Item #212: one cached chain read for the panel's earnings figure.
    let (earnings, earnings_note) = earnings_today(p.rpc_port, p.account);
    let earnings_value = earnings.map_or(serde_json::Value::Null, |b| json!(b));

    json!({
        "node": if p.node_up { "up" } else { "down" },
        "peers": peers,
        // Row 385: the network service's live count, and the sync engine's own
        // count beside it, so a 0 from `system_health` is visible, not hidden.
        "peers_live": peers,
        "peers_sync": peers_sync,
        "syncing": syncing,
        "best": best,
        "mining": mining,
        "standby": p.standby,
        "gpu": gpu,
        "vram": vram,
        // Row 351: the machine-readable reason when `vram` is the condition
        // sentence rather than a measurement.
        "gpu_condition": crate::gpu::last_condition().map(|c| c.sentence()),
        // Nominal card VRAM in GB. The dashboard's second-coin fit rule reads
        // this field (row 294); without it `available_coins` is empty and an
        // operator on a fleet-supervised node is offered no coin at all.
        "gpu_vram_gb": vram_gb,
        "current_job": job,
        "models": ollama_models(p.ollama),
        "children": p.children,
        "chain": p.chain,
        "rpc_port": p.rpc_port,
        "account": p.account,
        // Item #212: a chain-observed figure with its source and window, or a
        // dash plus the reason. `earnings_today` is null when unreadable — the
        // page never invents a number and never shows a plausible zero.
        "earnings_today": earnings_value,
        "earnings_source": "chain",
        "earnings_window": crate::earnings::WINDOW_LABEL,
        "earnings_note": earnings_note,
        // Item #211 (b): a *total* beside the delta, read from the chain.
        "total_balance": total_balance_gpn(p.rpc_port, p.account)
            .map_or(serde_json::Value::Null, |b| serde_json::json!(b)),
        "balance_note": "free balance on chain, read from this node's RPC",
        "spec": env!("CARGO_PKG_VERSION"),
        // Row 344: all three versions, from their own sources — never one
        // number standing in for another process.
        "versions": versions_doc(
            env!("CARGO_PKG_VERSION"),
            node_version(p.rpc_port).as_deref(),
            None,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 351: the dashboard's VRAM slot shows the measured reason when the
    /// card cannot be read, and an empty slot (never a stale sentence) when it
    /// can. Before this, `--vram: unknown` rendered as a bare dash.
    #[test]
    fn an_unreadable_gpu_shows_its_reason_in_the_vram_slot() {
        crate::gpu::record_condition(Some(crate::gpu::GpuCondition {
            detail: "driver 580.196 vs module 580.178.04".to_string(),
            fix: "reboot".to_string(),
        }));
        assert_eq!(
            unreadable_vram_note().as_deref(),
            Some("gpu: unreadable — driver 580.196 vs module 580.178.04, reboot")
        );
        crate::gpu::record_condition(None);
        assert_eq!(unreadable_vram_note(), None);
    }

    // Row 344: a consistent box shows three equal numbers and no skew; the
    // stale-supervisor case (the one that actually happened) shows all three
    // and names the fix. The version the page prints must come from the
    // source that owns it — never one process's number for another's.
    #[test]
    fn versions_doc_shows_all_three_and_marks_the_skew() {
        let same = versions_doc("0.3.90", Some("0.3.90"), Some("0.3.90"));
        assert_eq!(same["skew"], false, "{same}");
        assert!(
            same["fix"].is_null(),
            "a consistent box has nothing to fix: {same}"
        );
        assert_eq!(same["node"], "0.3.90");

        // The observed defect: page 0.3.85, node 0.3.88, published 0.3.90.
        let skew = versions_doc("0.3.85", Some("0.3.88"), Some("0.3.90"));
        assert_eq!(skew["skew"], true, "{skew}");
        assert_eq!(skew["supervisor"], "0.3.85");
        assert_eq!(skew["node"], "0.3.88");
        assert_eq!(skew["latest"], "0.3.90");
        assert_eq!(skew["newest"], "0.3.90");
        assert_eq!(
            skew["fix"], r"start data\update\versions\0.3.90\gpn_node.exe",
            "the fix must name the newest installed bundle: {skew}"
        );

        // Supervisor newer than the node is still a skew (the node is stale).
        let node_lag = versions_doc("0.3.90", Some("0.3.85"), None);
        assert_eq!(node_lag["skew"], true, "{node_lag}");

        // Node unreachable: a dash, not the supervisor's number repeated, and
        // no skew claim the page cannot support.
        let down = versions_doc("0.3.90", None, None);
        assert!(down["node"].is_null(), "{down}");
        assert_eq!(down["skew"], false, "{down}");
    }

    #[test]
    fn unreachable_rpc_is_none_not_a_panic() {
        // Port 1 is never a Substrate RPC; both probes must degrade quietly.
        assert!(health(1).is_none());
        assert!(live_peers(1).is_none());
        assert!(best_block(1).is_none());
    }

    /// THE regression (row 385, 2026-12-06): the sync engine counted 0 while a
    /// peer was connected and importing. The operator-visible `peers` must be
    /// the network service's live count, not the sync counter — a live 1 is
    /// never replaced by a sync 0, and sync is only a fallback when live is
    /// unknown.
    #[test]
    fn live_peer_count_outranks_the_sync_counters_zero() {
        assert_eq!(resolve_peers(Some(1), Some(0)), Some(1));
        assert_eq!(resolve_peers(Some(0), Some(0)), Some(0));
    }

    #[test]
    fn sync_count_is_the_fallback_when_live_is_unreadable() {
        assert_eq!(resolve_peers(None, Some(3)), Some(3));
        assert_eq!(resolve_peers(None, None), None);
    }

    /// Live probe, opt-in: `GPN_TEST_ACCOUNT=<ss58> cargo test --release --lib
    /// live_status_doc -- --ignored --nocapture`. Prints the real numbers the
    /// panel would show, twice, so the ledger's delta can be compared to the
    /// chain balance's delta.
    #[test]
    #[ignore = "reads the live local node; opt in with GPN_TEST_ACCOUNT"]
    fn live_status_doc_carries_chain_balance_and_earnings() {
        let Ok(account) = std::env::var("GPN_TEST_ACCOUNT") else {
            eprintln!("GPN_TEST_ACCOUNT not set — nothing to probe");
            return;
        };
        let dir = std::env::temp_dir().join(format!("gpn-live-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("GPN_BASE_PATH", &dir);
        let p = StatusParams {
            node_up: true,
            chain: "testnet",
            rpc_port: 9944,
            account: &account,
            standby: false,
            children: vec![],
            ollama: "http://127.0.0.1:1",
        };
        let first = status_doc(&p);
        println!(
            "t0 total_balance={:?} earnings={:?} note={:?} window={:?}",
            first["total_balance"],
            first["earnings_today"],
            first["earnings_note"],
            first["earnings_window"]
        );
        std::thread::sleep(std::time::Duration::from_secs(40));
        let second = status_doc(&p);
        println!(
            "t1 total_balance={:?} earnings={:?} note={:?}",
            second["total_balance"], second["earnings_today"], second["earnings_note"]
        );
        assert!(first["earnings_window"].as_str().unwrap().contains("UTC"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 294 / §7b: the dashboard's second-coin panel builds its coin list
    /// from `gpu_vram_gb`. This document is the one `gpn_fleet` serves, and it
    /// used to omit the field entirely — measured 2026-11-28: `GET
    /// /api/secondary` on this host's fleet dashboard answered
    /// `"vram_gb":0.0,"available_coins":[]` while `/api/status` said `RTX 4060
    /// … 8188 MiB`. A missing field is not "no card": it is a panel that offers
    /// nothing, so the asserting half lives here.
    #[test]
    fn status_doc_carries_nominal_vram_for_the_second_coin_fit_rule() {
        let p = StatusParams {
            node_up: true,
            chain: "testnet",
            rpc_port: 1,
            account: "5Test",
            standby: false,
            children: vec![],
            ollama: "http://127.0.0.1:1",
        };
        let v = status_doc(&p);
        let gb = v
            .get("gpu_vram_gb")
            .expect("status document must carry gpu_vram_gb (row 294 fit rule)");
        assert!(gb.is_number(), "gpu_vram_gb must be a number, got {gb:?}");
        assert!(gb.as_f64().unwrap() >= 0.0);
    }

    #[test]
    fn status_doc_reports_a_down_node_as_down_and_not_mining() {
        let p = StatusParams {
            node_up: false,
            chain: "testnet",
            rpc_port: 1,
            account: "5Test",
            standby: false,
            children: vec![],
            ollama: "http://127.0.0.1:1",
        };
        let v = status_doc(&p);
        assert_eq!(v["node"], "down");
        assert_eq!(v["mining"], false);
        assert_eq!(v["peers"], serde_json::Value::Null);
        assert_eq!(v["peers_sync"], serde_json::Value::Null);
        assert_eq!(v["best"], serde_json::Value::Null);
        // The dashboard must never invent earnings.
        assert_eq!(v["earnings_today"], serde_json::Value::Null);
        assert!(v["earnings_note"]
            .as_str()
            .unwrap()
            .starts_with("no figure:"));
        assert_eq!(v["earnings_window"], crate::earnings::WINDOW_LABEL);
        // Item #211: the total is present and unreadable-⇒-null (port 1 has no
        // RPC), so the page shows a dash rather than a fabricated 0 GPN.
        assert_eq!(v["total_balance"], serde_json::Value::Null);
        assert!(v["balance_note"].as_str().unwrap().contains("chain"));
        assert!(v["models"].as_array().unwrap().is_empty());
    }
}
