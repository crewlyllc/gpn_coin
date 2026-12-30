//! Integration tests for idle mode + the local dashboard, driven through the
//! **public** API only (`gpn_agent::idle`, `gpn_agent::gui`).
//!
//! No chain, no GPU, no ollama: the whole point of the design is that idle is a
//! small, testable state machine plus one file, and the dashboard is a pure
//! router over a `StatusSource`.
//!
//! `GPN_IDLE_FILE` is process-global, so the one test that uses it owns a
//! serialisation lock and every other test passes an explicit path.

use gpn_agent::gui::{self, GuiOptions, StatusSource};
use gpn_agent::idle;
use serde_json::{json, Value};
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Unique temp path for one test.
fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("gpn-idle-it-{tag}-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("idle.json")
}

fn opts(path: PathBuf, force: bool) -> GuiOptions {
    GuiOptions {
        listen: "127.0.0.1:0".into(),
        force_idle: force,
        idle_path: Some(path),
        auto_idle: None,
        secondary_path: None,
        staking_path: None,
        staking_status_path: None,
        staking_validators_path: None,
        ap_url: None,
    }
}

fn src(peers: Option<u64>) -> Arc<dyn StatusSource> {
    Arc::new(move || {
        json!({
            "node": "up",
            "peers": peers,
            "best": 1234,
            "mining": true,
            "gpu": "test gpu",
            "models": ["llama3.2:1b"],
        })
    })
}

/// Minimal HTTP client (no extra dev-dependency).
///
/// Reads to `Content-Length` (or EOF) instead of `read_to_string`, and tolerates a
/// connection reset after the payload: on Windows the peer's close can surface as
/// `ECONNRESET` mid-read, and a plain `read_to_string` then fails or returns a
/// short body — the dashboard test needs the bytes that did arrive, not a panic
/// in the client.
fn http(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, String) {
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );

    // Every reply here is `Connection: close`, so read to EOF. The dashboard's
    // `/` page crossed tiny_http's chunked threshold when the second-coin and
    // staking panels were added (38 KB > threshold), so the body now arrives as
    // HTTP/1.1 chunks: the framing must be decoded, or a literal such as
    // "Idle mode" can be split across a chunk boundary and the assertion fails
    // on a page that is perfectly fine (CI red on e02e6fc8, rows 294/295).
    //
    // Windows loopback can reset a *fresh* connection before a single byte
    // arrives — observed on CI 2026-12-05 (job 145568296050): the previous
    // request on its own fresh socket returned 200, then GET /api/status read
    // nothing and parsed to code 0. The dashboard is up, so retry an empty
    // response a few times; a genuine error still comes back non-200 and fails
    // the caller's assertion.
    let mut raw: Vec<u8> = Vec::new();
    for attempt in 0..5 {
        let mut s = TcpStream::connect(addr).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut chunk = [0u8; 8 * 1024];
        loop {
            match s.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                // Payload already in hand, or the peer reset after writing it.
                Err(_) => break,
            }
        }
        if !raw.is_empty() {
            break;
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    let head_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| p + 4)
        .unwrap_or(0);
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let payload = &raw[head_end..];
    let chunked = head
        .lines()
        .any(|l| l.trim_start().starts_with("transfer-encoding:") && l.contains("chunked"));
    let bytes = if chunked {
        dechunk(payload)
    } else {
        let cl = head
            .lines()
            .find_map(|l| l.trim().strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok());
        match cl {
            Some(n) if n <= payload.len() => payload[..n].to_vec(),
            _ => payload.to_vec(),
        }
    };
    (code, String::from_utf8_lossy(&bytes).to_string())
}

/// Decode an HTTP/1.1 chunked body (`<hex size>[;ext]\r\n<data>\r\n` … `0\r\n\r\n`).
/// A malformed tail yields the bytes decoded so far rather than nothing.
fn dechunk(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let line_end = match b[i..].windows(2).position(|w| w == b"\r\n") {
            Some(p) => i + p,
            None => break,
        };
        let s = String::from_utf8_lossy(&b[i..line_end]);
        let size_str = s.split(';').next().unwrap_or("").trim();
        let size = match usize::from_str_radix(size_str, 16) {
            Ok(v) => v,
            Err(_) => break,
        };
        if size == 0 {
            break;
        }
        let start = line_end + 2;
        let end = (start + size).min(b.len());
        out.extend_from_slice(&b[start..end]);
        i = end + 2; // skip the CRLF that terminates the chunk data
    }
    out
}

/// The claim gate the providers use, end to end through the env override:
/// active → idle → auto-expire → active.
#[test]
fn idle_state_survives_reads_and_expires_to_active() {
    let _g = lock();
    let p = tmp("machine");
    std::env::set_var("GPN_IDLE_FILE", &p);
    let now = idle::now_unix();

    // Active to start with: providers may claim.
    assert!(idle::claims_allowed());
    assert!(idle::current().is_none());

    // Idle for 60 minutes.
    let st = idle::start_at(&p, 60, "gaming", now).unwrap();
    assert_eq!(st.until, now + 3_600);
    assert_eq!(idle::current().map(|s| s.until), Some(st.until));
    assert!(
        !idle::claims_allowed(),
        "providers must not claim while idle"
    );
    assert!(!idle::refusal_reason(Some(4), false).is_some());

    // Restarting the process does not lose it: the file is the state.
    assert_eq!(
        idle::current().map(|s| s.reason),
        Some("gaming".to_string())
    );

    // A file that expired while the node was down reads as ACTIVE and is pruned.
    idle::write_state(
        &p,
        &idle::IdleState {
            until: now.saturating_sub(1),
            reason: "old".into(),
            started: now.saturating_sub(3_601),
        },
    )
    .unwrap();
    assert!(
        idle::current().is_none(),
        "expired file must read as active"
    );
    assert!(idle::claims_allowed());
    assert!(!p.exists(), "expired file is pruned on read");

    std::env::remove_var("GPN_IDLE_FILE");
}

/// Six hours is the ceiling; longer is refused with a message naming it, and
/// zero is refused too.
#[test]
fn duration_limits_are_enforced() {
    let p = tmp("limits");
    assert!(idle::validate_minutes(360).is_ok());
    let err = idle::validate_minutes(361).unwrap_err();
    assert!(err.to_string().contains("360"));
    assert!(idle::validate_minutes(0).is_err());
    assert!(idle::start_at(&p, 361, "x", idle::now_unix()).is_err());
    assert!(!p.exists());
    // Config-sourced values are clamped instead (a default, not an instruction).
    assert_eq!(idle::clamp_minutes(10_000), 360);
}

/// The safety valve: a peer-less node may be the only block producer.
#[test]
fn sole_authority_idle_is_refused_unless_forced() {
    assert!(idle::refusal_reason(Some(0), false).is_some());
    assert!(idle::refusal_reason(None, false).is_some());
    assert!(idle::refusal_reason(Some(0), true).is_none());
    assert!(idle::refusal_reason(Some(1), false).is_none());
}

// ── the dashboard over real HTTP ───────────────────────────────────────────

#[test]
fn dashboard_endpoints_over_http() {
    let p = tmp("api");
    let h = gui::spawn(opts(p.clone(), false), src(Some(3))).expect("bind");
    let addr = h.addr;

    // GET / — the page itself (embedded, no external asset).
    let (code, body) = http(addr, "GET", "/", "");
    assert_eq!(code, 200);
    assert!(
        body.contains("Idle mode"),
        "page must render the idle panel (got {} bytes: {:?})",
        body.len(),
        body.chars().take(160).collect::<String>()
    );
    assert!(!body.contains("https://cdn"), "no CDN assets allowed");

    // GET /api/status — 200 with the status document + idle block.
    let (code, body) = http(addr, "GET", "/api/status", "");
    assert_eq!(code, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["peers"], 3);
    assert_eq!(v["best"], 1234);
    assert_eq!(v["idle"]["active"], false);
    assert_eq!(v["max_idle_minutes"], 360);

    // POST /api/idle — 200 and a countdown in status.
    let (code, body) = http(addr, "POST", "/api/idle", r#"{"minutes":120}"#);
    assert_eq!(code, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["minutes"], 120);
    assert!(v["until"].as_u64().unwrap() > idle::now_unix());
    let (_, s) = http(addr, "GET", "/api/status", "");
    let sv: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(sv["idle"]["active"], true);
    assert!(sv["idle"]["remaining_secs"].as_u64().unwrap() > 7_000);

    // POST /api/idle with a bad body — 400, state untouched.
    for bad in [
        r#"{"minutes":0}"#,
        r#"{"minutes":999}"#,
        r#"{"minutes":"1h"}"#,
    ] {
        let (code, body) = http(addr, "POST", "/api/idle", bad);
        assert_eq!(code, 400, "{bad} → {code} {body}");
        assert!(body.contains("\"ok\":false"));
    }

    // POST /api/resume — 200 and back to active.
    let (code, body) = http(addr, "POST", "/api/resume", "");
    assert_eq!(code, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["resumed"], true);
    assert_eq!(v["idle"]["active"], false);

    // Unknown route — 404 JSON.
    let (code, _) = http(addr, "GET", "/api/nope", "");
    assert_eq!(code, 404);

    h.stop();
}

/// A peer-less node cannot be idled from the dashboard either — 409 with a
/// machine-readable reason — unless the operator forced it.
#[test]
fn dashboard_refuses_to_idle_a_lone_authority() {
    let p = tmp("lone");
    let h = gui::spawn(opts(p.clone(), false), src(Some(0))).expect("bind");
    let (code, body) = http(h.addr, "POST", "/api/idle", r#"{"minutes":60}"#);
    assert_eq!(code, 409, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["refused"], "sole-authority");
    assert!(!p.exists(), "a refused request must not idle the node");
    h.stop();

    // Forced: the operator knows it is a single-box dev chain.
    let p2 = tmp("lone-forced");
    let h2 = gui::spawn(opts(p2.clone(), true), src(Some(0))).expect("bind");
    let (code, body) = http(h2.addr, "POST", "/api/idle", r#"{"minutes":60}"#);
    assert_eq!(code, 200, "{body}");
    h2.stop();
    assert!(idle::read_state_at(&p2).is_some());
}

/// The dashboard is a local control surface: it must never be bound to a
/// non-loopback address, because it can stop the miner.
#[test]
fn dashboard_refuses_non_loopback_binds() {
    let p = tmp("bind");
    for bad in ["0.0.0.0:8099", "192.168.0.5:8099", "10.1.2.3:8099"] {
        let o = GuiOptions {
            listen: bad.into(),
            force_idle: false,
            idle_path: Some(p.clone()),
            auto_idle: None,
            secondary_path: None,
            staking_path: None,
            staking_status_path: None,
            staking_validators_path: None,
            ap_url: None,
        };
        assert!(
            gui::spawn(o, src(Some(1))).is_err(),
            "{bad} must be refused"
        );
    }
}
