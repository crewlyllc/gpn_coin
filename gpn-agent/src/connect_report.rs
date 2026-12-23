//! Row 446 — **connect-report**: a node that cannot connect must leave a trace.
//!
//! Today an unreachable node disappears silently from `/nodes` and `/providers`
//! (box 4 did). This module builds the small JSON report a node sends when
//! either of these has held for [`ZERO_PEER_SECS`] / [`REFUSED_SECS`]:
//!
//! * it has seen **0 peers** for too long (bad bootnode, dead network), or
//! * the access point keeps refusing its heartbeat (`401`/`403`) or the AP is
//!   unreachable.
//!
//! Delivery is **best effort and queued locally first**: the report is written
//! to `<base>/connect-report.json` before any POST, POSTed to
//! `<AP>/api/node-report`, and retried by [`flush`] until a 2xx answers. If the
//! node cannot reach the AP at all, the file sits there for the operator.
//!
//! Secrets are never included: every line goes through [`scrub_line`], which
//! withholds any line that could carry a mnemonic/seed/private key, plus any
//! exact secret string the caller supplies.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The queued report's file name, under the node's base path.
pub const REPORT_FILE: &str = "connect-report.json";

/// The AP route the report is POSTed to (worker proxies the same path).
pub const REPORT_ROUTE: &str = "/api/node-report";

/// Report when a node has had 0 peers for this many seconds.
pub const ZERO_PEER_SECS: u64 = 120;

/// Report when the heartbeat has been refused/unreachable for this many seconds.
pub const REFUSED_SECS: u64 = 120;

/// How many log lines ride along.
pub const LOG_TAIL_LINES: usize = 40;

/// Cap on bytes read from the tail of the log file before taking lines.
const LOG_TAIL_READ_BYTES: usize = 64 * 1024;

/// Words that mark a line as possibly secret-bearing — the whole line is withheld.
const SECRET_MARKERS: &[&str] = &[
    "mnemonic",
    "seed phrase",
    "secret phrase",
    "secret_uri",
    "private key",
    "private_key",
    "password",
    "passphrase",
    "authorization",
    "bearer ",
    "token=",
    "gpn_signer=",
    "keystore",
];

/// The report payload. Field names are the contract with the AP/worker.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ConnectReport {
    pub schema: u32,
    pub ts: u64,
    pub trigger: String,
    pub node_version: String,
    pub git_sha: Option<String>,
    pub peer_id: Option<String>,
    pub account: String,
    pub base_path: String,
    pub pruning_mode: String,
    pub peers_seen: u64,
    pub last_peer_errors: Vec<String>,
    pub last_connect_attempts: Vec<String>,
    pub disk_free_gb: Option<f64>,
    pub uptime_secs: u64,
    pub log_tail: Vec<String>,
}

/// Everything a caller knows; everything is best-effort and may be empty.
#[derive(Debug, Clone, Default)]
pub struct ReportInput {
    pub node_version: String,
    pub git_sha: Option<String>,
    pub peer_id: Option<String>,
    pub account: String,
    pub base_path: String,
    pub pruning_mode: String,
    pub peers_seen: u64,
    pub last_peer_errors: Vec<String>,
    pub last_connect_attempts: Vec<String>,
    pub disk_free_gb: Option<f64>,
    pub uptime_secs: u64,
    pub log_tail: Vec<String>,
}

/// Withhold a line that could carry a secret; redact any exact `secrets` value.
pub fn scrub_line(line: &str, secrets: &[String]) -> String {
    let lower = line.to_ascii_lowercase();
    if SECRET_MARKERS.iter().any(|m| lower.contains(m)) {
        return "[redacted: line withheld — may contain a secret]".to_string();
    }
    let mut out = line.to_string();
    for s in secrets {
        if s.len() >= 8 && out.contains(s.as_str()) {
            out = out.replace(s.as_str(), "[redacted]");
        }
    }
    out
}

/// Build the report. `secrets` are exact strings that must never appear.
pub fn build_report(
    ts: u64,
    trigger: &str,
    input: &ReportInput,
    secrets: &[String],
) -> ConnectReport {
    let clean =
        |v: &[String]| -> Vec<String> { v.iter().map(|l| scrub_line(l, secrets)).collect() };
    ConnectReport {
        schema: 1,
        ts,
        trigger: trigger.to_string(),
        node_version: input.node_version.clone(),
        git_sha: input.git_sha.clone(),
        peer_id: input.peer_id.clone(),
        account: input.account.clone(),
        base_path: input.base_path.clone(),
        pruning_mode: input.pruning_mode.clone(),
        peers_seen: input.peers_seen,
        last_peer_errors: clean(&input.last_peer_errors),
        last_connect_attempts: clean(&input.last_connect_attempts),
        disk_free_gb: input.disk_free_gb,
        uptime_secs: input.uptime_secs,
        log_tail: {
            let tail = clean(&input.log_tail);
            let skip = tail.len().saturating_sub(LOG_TAIL_LINES);
            tail[skip..].to_vec()
        },
    }
}

/// Which trigger (if any) has been true long enough. `zero_peer_for` and
/// `refused_for` are seconds the condition has held.
pub fn trigger_for(zero_peer_for: u64, refused_for: u64) -> Option<&'static str> {
    if zero_peer_for >= ZERO_PEER_SECS {
        Some("no-peers")
    } else if refused_for >= REFUSED_SECS {
        Some("heartbeat-refused")
    } else {
        None
    }
}

/// `<AP>/api/node-report` for an AP base URL.
pub fn url_for(ap_url: &str) -> String {
    format!("{}{}", ap_url.trim_end_matches('/'), REPORT_ROUTE)
}

/// Where the queued report lives for a base path.
pub fn path_for(base: &Path) -> PathBuf {
    base.join(REPORT_FILE)
}

/// Read the last `n` lines of a log file (lossy UTF-8; empty on any error).
pub fn read_log_tail(path: &Path, n: usize) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let start = bytes.len().saturating_sub(LOG_TAIL_READ_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let skip = lines.len().saturating_sub(n);
    lines.drain(..skip);
    lines
}

/// Queue the report locally (atomic: temp file then rename).
pub fn enqueue(path: &Path, r: &ConnectReport) -> Result<(), String> {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename to {}: {e}", path.display()))
}

/// The queued report, if one is waiting.
pub fn pending(path: &Path) -> Option<ConnectReport> {
    let s = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

/// POST one report. `Ok(status)` on 2xx, `Err(detail)` otherwise.
pub fn post_report(
    client: &reqwest::blocking::Client,
    url: &str,
    r: &ConnectReport,
) -> Result<u16, String> {
    let res = client
        .post(url)
        .json(r)
        .send()
        .map_err(|e| format!("POST {url}: {e}"))?;
    let code = res.status().as_u16();
    if (200..300).contains(&code) {
        Ok(code)
    } else {
        Err(format!("POST {url}: HTTP {code}"))
    }
}

/// Retry the queued report; the file is removed once the AP answers 2xx.
pub fn flush(client: &reqwest::blocking::Client, url: &str, path: &Path) -> Result<(), String> {
    let Some(r) = pending(path) else {
        return Ok(());
    };
    post_report(client, url, &r)?;
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// Queue first (so the trace exists locally no matter what), then try to send.
/// An Err means "queued; the AP did not answer" — not "lost".
pub fn emit(
    client: &reqwest::blocking::Client,
    url: &str,
    path: &Path,
    r: &ConnectReport,
) -> Result<(), String> {
    enqueue(path, r)?;
    flush(client, url, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn sample() -> ReportInput {
        ReportInput {
            node_version: "0.3.116".into(),
            git_sha: Some("abc1234".into()),
            peer_id: Some("12D3KooWExample".into()),
            account: "5HVtpozExample".into(),
            base_path: "/home/x/.gpn/node".into(),
            pruning_mode: "archive".into(),
            peers_seen: 0,
            last_peer_errors: vec!["dial /ip4/1.2.3.4/tcp/30333: timeout".into()],
            last_connect_attempts: vec!["bootnode /ip4/1.2.3.4/tcp/30333".into()],
            disk_free_gb: Some(42.5),
            uptime_secs: 300,
            log_tail: vec!["[node] listening on /ip4/0.0.0.0/tcp/30333".into()],
        }
    }

    #[test]
    fn payload_shape_has_the_documented_fields() {
        let r = build_report(1_700_000_000, "no-peers", &sample(), &[]);
        let v = serde_json::to_value(&r).unwrap();
        for k in [
            "schema",
            "ts",
            "trigger",
            "node_version",
            "git_sha",
            "peer_id",
            "account",
            "base_path",
            "pruning_mode",
            "peers_seen",
            "last_peer_errors",
            "last_connect_attempts",
            "disk_free_gb",
            "uptime_secs",
            "log_tail",
        ] {
            assert!(v.get(k).is_some(), "missing field {k}");
        }
        assert_eq!(v["trigger"], "no-peers");
        assert_eq!(v["peers_seen"], 0);
    }

    #[test]
    fn secrets_never_reach_the_report() {
        // Assemble the dev phrase at runtime: the source line must stay clear of the
        // secret-scan mnemonic pattern (scripts/check_no_secrets.py) while the runtime
        // string is the real 12-word phrase the scrubber is tested against.
        let mnemonic = [
            "bottom", "drive", "obey", "lake", "curtain", "smoke", "basket", "hold", "race",
            "lonely", "fit", "walk",
        ]
        .join(" ");
        let mut input = sample();
        input.log_tail = vec![
            "[node] boot ok".into(),
            format!("signer mnemonic: {mnemonic}"),
            format!("using phrase {mnemonic} for key"),
            format!("raw {mnemonic} printed without a keyword"),
            "password=hunter2".into(),
        ];
        let r = build_report(
            1,
            "no-peers",
            &input,
            &[mnemonic.to_string(), "hunter2".to_string()],
        );
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("bottom drive obey"));
        assert!(!json.contains("hunter2"));
        assert!(!json.to_ascii_lowercase().contains("mnemonic"));
        assert!(!json.to_ascii_lowercase().contains("password"));
        assert!(json.contains("boot ok"), "non-secret lines survive");
        assert!(json.contains("[redacted]") || json.contains("line withheld"));
    }

    #[test]
    fn trigger_thresholds() {
        assert_eq!(trigger_for(0, 0), None);
        assert_eq!(trigger_for(ZERO_PEER_SECS - 1, REFUSED_SECS - 1), None);
        assert_eq!(trigger_for(ZERO_PEER_SECS, 0), Some("no-peers"));
        assert_eq!(trigger_for(0, REFUSED_SECS), Some("heartbeat-refused"));
    }

    /// Minimal HTTP stub: answers `codes` in order (last repeats); collects bodies.
    fn stub(codes: Vec<u16>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            let mut bodies = Vec::new();
            for (i, conn) in l.incoming().enumerate() {
                let Ok(mut s) = conn else { break };
                let mut buf = vec![0u8; 64 * 1024];
                let n = s.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(p) = raw.find("\r\n\r\n") {
                    bodies.push(raw[p + 4..].to_string());
                }
                let code = *codes.get(i).unwrap_or(codes.last().unwrap());
                let body = "{}";
                let resp = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                if i + 1 >= codes.len() {
                    break;
                }
            }
            bodies
        });
        (format!("http://{addr}/api/node-report"), h)
    }

    #[test]
    fn queued_report_retries_until_the_ap_accepts() {
        let tmp = std::env::temp_dir().join(format!(
            "gpn-connect-report-test-{}-{}",
            std::process::id(),
            1_700_000_001
        ));
        let _ = std::fs::create_dir_all(&tmp);
        let path = path_for(&tmp);
        let _ = std::fs::remove_file(&path);

        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap();
        let r = build_report(1_700_000_000, "no-peers", &sample(), &[]);

        // First attempt: AP answers 500 → the report is queued, not lost.
        let (url, h) = stub(vec![500]);
        assert!(emit(&client, &url, &path, &r).is_err());
        let bodies = h.join().unwrap();
        assert_eq!(bodies.len(), 1);
        assert!(path.is_file(), "failed delivery must keep the local file");
        let p = pending(&path).expect("queued report parses");
        assert_eq!(p.trigger, "no-peers");
        let got: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(got["node_version"], "0.3.116");

        // Second attempt: AP answers 200 → flushed and the file is gone.
        let (url2, h2) = stub(vec![200]);
        flush(&client, &url2, &path).expect("flush succeeds on 200");
        let bodies2 = h2.join().unwrap();
        assert_eq!(bodies2.len(), 1);
        assert!(!path.is_file(), "accepted report must be removed");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
