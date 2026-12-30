//! The local node dashboard (`http://127.0.0.1:8099`).
//!
//! A tiny `tiny_http` server — the same HTTP stack the scheduler already uses —
//! that serves one self-contained HTML page plus three JSON endpoints:
//!
//! | method | path           | meaning                                    |
//! |--------|----------------|--------------------------------------------|
//! | GET    | `/`            | the dashboard (embedded, no CDN, no build) |
//! | GET    | `/api/status`  | node + idle status as JSON                 |
//! | GET    | `/api/referral`| this node's own referral code + share link |
//! | POST   | `/api/idle`    | `{"minutes": n, "reason": "..."}`          |
//! | POST   | `/api/resume`  | leave idle now                             |
//!
//! **Loopback only.** The bind address is validated before the socket is
//! created: a dashboard that can be reached from the LAN would be an
//! unauthenticated remote control for the miner. `127.0.0.1` (or `localhost`)
//! only — no `0.0.0.0`, no LAN IPs, ever.
//!
//! The routing logic is a **pure function** ([`handle`]) so the endpoint shapes
//! can be tested without a socket; [`spawn`] only does I/O.

use crate::idle;
use crate::idle_auto::{AutoIdleShared, AUTO_REASON_PREFIX};
use serde_json::{json, Value};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use tiny_http::{Header, Response, Server};

/// The embedded dashboard page (one file, no external requests).
pub const INDEX_HTML: &str = include_str!("gui/index.html");

/// Where the GUI listens by default.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8099";

/// Anything that can describe the node to the dashboard.
///
/// The supervisor owns the real implementation (child states, RPC height,
/// peers, GPU); tests use a closure. Keeping it a trait is what makes the
/// endpoints testable without a chain.
pub trait StatusSource: Send + Sync {
    fn status(&self) -> Value;
}

impl<F> StatusSource for F
where
    F: Fn() -> Value + Send + Sync,
{
    fn status(&self) -> Value {
        self()
    }
}

/// The `GET /api/referral` body: the operator's code and share link.
///
/// No wallet is a **state**, not an error: `{wallet:false, error:"…"}` with the
/// sentence the card shows, because the dashboard must be honest about a
/// machine that has not been provisioned yet rather than print a placeholder
/// code. Derivation lives in [`crate::referral`] — one implementation only.
/// The dashboard's `account` is sometimes the miner's **raw** account bytes as a
/// `0x…` hex string (the fleet lane sets `GPN_MINER_ACCOUNT=0x…`), and
/// `referral::derive_code` takes 42-char ss58. Measured 2026-12-18 12:54 PT: on
/// this host `/api/referral` answered `not an ss58 account: Base 58 requirement
/// is violated` and the "Share your node" button stayed disabled, so the owner
/// reported the button missing. Accept both forms here: an ss58 passes through,
/// a 32-byte hex is re-encoded to ss58 (same 32 bytes, same code).
fn account_as_ss58(a: &str) -> String {
    let t = a.trim();
    if let Some(hexpart) = t.strip_prefix("0x") {
        if hexpart.len() == 64 {
            if let Ok(bytes) = hex::decode(hexpart) {
                let mut b = [0u8; 32];
                b.copy_from_slice(&bytes);
                use sp_core::crypto::Ss58Codec;
                return sp_core::sr25519::Public(b).to_ss58check();
            }
        }
    }
    t.to_string()
}

fn referral_json(status: &Value) -> Value {
    let raw_address = status
        .get("account")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let address = account_as_ss58(&raw_address);
    if raw_address.is_empty() {
        return json!({
            "wallet": false,
            "error": "this node has no payout account yet, so it has no referral code — run `gpn_node --ensure-wallet` (or `gpn_node --setup`) to create the wallet"
        });
    }
    // Row 430: the completed auto-rekey (if any) rides along so the dashboard
    // can show the PQ identity beside the wallet address that was rekeyed.
    let pq = status
        .get("pq_rekey")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    match crate::referral::derive_code(&address) {
        Ok(compact) => json!({
            "wallet": true,
            "address": address,
            "code": crate::referral::display_form(&compact),
            "compact": compact,
            "link": crate::referral::share_link(&compact),
            "pq_rekey": pq,
        }),
        Err(e) => json!({
            "wallet": true,
            "address": address,
            "error": e.to_string(),
        }),
    }
}

/// The `GET /api/share` body (row 437): a ready-to-paste post built from the
/// node's own referral link and only the stats the status actually measured.
///
/// Unknown stats are **omitted**, never filled in: the row forbids invented
/// numbers, so a box that has not reported a GPU / height / peer count yet
/// simply gets a shorter post. The link comes from [`referral_json`] so the
/// dashboard and the post can never advertise two different codes.
fn share_json(status: &Value) -> Value {
    let refj = referral_json(status);
    if refj.get("wallet").and_then(Value::as_bool) != Some(true) {
        return json!({
            "ok": false,
            "wallet": false,
            "error": refj
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("this node has no referral code yet"),
        });
    }
    let link = refj.get("link").and_then(Value::as_str).unwrap_or("");
    let code = refj.get("code").and_then(Value::as_str).unwrap_or("");

    let mut facts: Vec<String> = Vec::new();
    let mut stats = serde_json::Map::new();
    let mut gpu_name: Option<String> = None;

    // GPU model — the status card's own string; "—" is the dashboard's
    // placeholder for unknown and must not leak into a post. It goes into the
    // hook ("I'm running a GPN node on <gpu>"), not the stats line.
    if let Some(gpu) = status
        .get("gpu")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "\u{2014}")
    {
        gpu_name = Some(gpu.to_string());
        stats.insert("gpu".into(), json!(gpu));
    }
    // Chain height and peers — measured numbers, shown only when numeric.
    if let Some(best) = status.get("best").and_then(Value::as_u64) {
        facts.push(format!("block #{best}"));
        stats.insert("height".into(), json!(best));
    }
    if let Some(peers) = status.get("peers").and_then(Value::as_u64) {
        facts.push(format!(
            "{} peer{}",
            peers,
            if peers == 1 { "" } else { "s" }
        ));
        stats.insert("peers".into(), json!(peers));
    }
    // AI serving — only when the pull loop's own evidence says ok.
    if status
        .get("serving")
        .and_then(|s| s.get("reason"))
        .and_then(Value::as_str)
        == Some("ok")
    {
        facts.push("serving AI".to_string());
        stats.insert("serving".into(), json!(true));
    }
    // Version — the running supervisor's own reading (row 344), not a
    // compiled-in guess.
    if let Some(v) = status
        .get("versions")
        .and_then(|v| v.get("supervisor"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        facts.push(format!("v{v}"));
        stats.insert("version".into(), json!(v));
    }

    // The post (2026-12-28): a hook that says what a node does — and, when the
    // node knows its card, *what it is running on* (owner 13:11 PT: the model
    // has to sit behind "I'm running" or the name means nothing) — one line of
    // the stats this node actually measured, then the referral link. The stats
    // line is omitted entirely when nothing has been measured yet — never a
    // placeholder.
    let hook = share_hook(gpu_name.as_deref());
    let mut text = hook.clone();
    if !facts.is_empty() {
        text.push('\n');
        text.push_str(&facts.join(" \u{00b7} "));
    }
    text.push_str(&format!("\nWhat are you running? Join the network: {link}"));

    // Row 441: each platform gets its own shape, all built from the same
    // measured facts above — never a second source of numbers.
    let variants = share_variants(link, &facts, &text, gpu_name.as_deref());
    json!({
        "ok": true,
        "wallet": true,
        "code": code,
        "link": link,
        "stats": Value::Object(stats),
        "text": text,
        "variants": variants,
    })
}

/// The first line of every share post (2026-12-28). Says what a node *does* —
/// the one-card-two-jobs pitch — instead of repeating the link twice; the owner
/// asked for the two optional extras (a second coin, Solana staking) to be named
/// here too (2026-12-28 13:04 PT), and for the card to sit behind "I'm running"
/// (13:11 PT: "otherwise it kind feels meaningless").
const SHARE_HOOK: &str =
    "I'm running a GPN node \u{2014} it mines GPN and serves AI jobs on the same GPU. \
It can also mine a second coin and stake Solana.";

/// The hook with the node's own card named: `I'm running a GPN node on <gpu> —`.
/// With no GPU known it falls back to [`SHARE_HOOK`] — never a placeholder.
fn share_hook(gpu: Option<&str>) -> String {
    match gpu {
        Some(g) => format!(
            "I'm running a GPN node on {g} \u{2014} it mines GPN and serves AI jobs on the same GPU. It can also mine a second coin and stake Solana."
        ),
        None => SHARE_HOOK.to_string(),
    }
}

/// Per-platform share shapes for `GET /api/share` (row 441).
///
/// Every variant is derived from the same `facts` list and `link` the plain
/// post uses, so a platform can never advertise a number the node did not
/// measure. `url` is a prefilled intent URL; Discord has no web intent, so it
/// carries the copyable markdown text only.
fn share_variants(link: &str, facts: &[String], full: &str, gpu: Option<&str>) -> Value {
    use crate::assign_pull::urlencode;
    let enc_link = urlencode(link);

    // X counts the whole tweet against 280 characters, link included: keep the
    // hook and the link, then add as many measured facts as still fit.
    let x_hook = match gpu {
        Some(g) => format!(
            "I'm running a GPN node on {g} \u{2014} mines GPN, serves AI on the same GPU; it can also mine a second coin and stake Solana."
        ),
        None => "I'm running a GPN node \u{2014} mines GPN, serves AI on the same GPU; it can also mine a second coin and stake Solana.".to_string(),
    };
    let x_link = format!("What are you running? Join the network: {link}");
    let mut x = format!("{x_hook}\n{x_link}");
    for n in (1..=facts.len()).rev() {
        let cand = format!("{x_hook}\n{}\n{x_link}", facts[..n].join(" \u{00b7} "));
        if cand.chars().count() <= 280 {
            x = cand;
            break;
        }
    }

    let reddit_title = match gpu {
        Some(g) => format!(
            "I'm running a GPN node on {g} \u{2014} mining GPN, serving AI, mining a second coin and staking Solana"
        ),
        None => "I'm running a GPN node \u{2014} mining GPN, serving AI, mining a second coin and staking Solana".to_string(),
    };
    let reddit_body = if facts.is_empty() {
        format!("What are you running? Join the network: {link}")
    } else {
        format!(
            "{}\nWhat are you running? Join the network: {link}",
            facts.join(" \u{00b7} ")
        )
    };
    let discord_text = if facts.is_empty() {
        format!(
            "**Running a GPN node** \u{2014} it mines GPN and serves AI on the same GPU, and can also mine a second coin and stake Solana.\nWhat are you running? Join the network: {link}"
        )
    } else {
        format!(
            "**Running a GPN node** \u{2014} it mines GPN and serves AI on the same GPU, and can also mine a second coin and stake Solana.\n{}\nWhat are you running? Join the network: {link}",
            facts.join(" \u{00b7} ")
        )
    };
    let discord_text = match gpu {
        Some(g) => discord_text.replace(
            "**Running a GPN node**",
            &format!("**Running a GPN node** on {g}"),
        ),
        None => discord_text,
    };
    let t = urlencode(full);
    json!({
        "x": {
            "text": x,
            "url": format!("https://twitter.com/intent/tweet?text={}", urlencode(&x)),
        },
        "facebook": {
            "text": full,
            "url": format!(
                "https://www.facebook.com/sharer/sharer.php?u={enc_link}&quote={t}"
            ),
        },
        "linkedin": {
            "text": full,
            "url": format!("https://www.linkedin.com/sharing/share-offsite/?url={enc_link}"),
        },
        "reddit": {
            "title": reddit_title,
            "text": reddit_body,
            "url": format!(
                "https://www.reddit.com/submit?url={enc_link}&title={}",
                urlencode(&reddit_title)
            ),
        },
        "telegram": {
            "text": full,
            "url": format!("https://t.me/share/url?url={enc_link}&text={t}"),
        },
        "whatsapp": {
            "text": full,
            "url": format!("https://wa.me/?text={t}"),
        },
        "discord": {
            "text": discord_text,
        },
    })
}

/// GUI runtime options.
#[derive(Debug, Clone)]
pub struct GuiOptions {
    /// `host:port`. Must be loopback (validated by [`check_loopback`]).
    pub listen: String,
    /// `--force-idle` / `GPN_IDLE_FORCE=1`: bypass the sole-authority valve.
    pub force_idle: bool,
    /// Idle state file. `None` → [`idle::idle_path`] (`$GPN_IDLE_FILE`/`~/.gpn`).
    pub idle_path: Option<PathBuf>,
    /// Auto-idle toggle + last reading, when the sampler thread is running.
    /// `None` in tests and in supervisors without the sampler.
    pub auto_idle: Option<Arc<AutoIdleShared>>,
    /// Second-coin state file (row 294). `None` → [`secondary::state_path`].
    pub secondary_path: Option<PathBuf>,
    /// Solana staking config file (row 295). `None` → [`solana_stake::config_path`].
    pub staking_path: Option<PathBuf>,
    /// Solana staking status file (written by the supervisor). `None` →
    /// [`solana_stake::status_path`].
    pub staking_status_path: Option<PathBuf>,
    /// Curated validator list (written by the supervisor's poll). `None` →
    /// [`solana_stake::validators_path`].
    pub staking_validators_path: Option<PathBuf>,
    /// Row 450 (phase 1b): the URL of THIS node's own access point — what the
    /// Chat page proxies to. `None` → `http://127.0.0.1:8092` (every node's AP
    /// binds :8092; the AP child listens on loopback unless the node is
    /// dialable). Tests point this at a fake AP.
    pub ap_url: Option<String>,
}

impl Default for GuiOptions {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN.to_string(),
            force_idle: force_idle_env(),
            idle_path: None,
            auto_idle: None,
            secondary_path: None,
            staking_path: None,
            staking_status_path: None,
            staking_validators_path: None,
            ap_url: None,
        }
    }
}

/// Row 450 (phase 1b): the node's own access point URL. This is always the
/// LOCAL AP (`127.0.0.1:8092`) — not `GPN_AP_URL`, which a fleet provider may
/// point at a remote AP; the Chat page is this computer's own front door.
pub const OWN_AP_URL: &str = "http://127.0.0.1:8092";

fn own_ap_url(opts: &GuiOptions) -> String {
    opts.ap_url
        .clone()
        .unwrap_or_else(|| OWN_AP_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

/// Forward one request to this node's own AP and hand the reply back as JSON.
/// Same-origin for the browser (the dashboard proxies), so the Chat page needs
/// no CORS change on the AP and the loopback rule on the dashboard still
/// holds: nothing here is reachable from another machine.
fn proxy_ap(opts: &GuiOptions, method: &str, path: &str, body: &str, timeout: Duration) -> Reply {
    let base = own_ap_url(opts);
    let url = format!("{base}{path}");
    let client = match reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return Reply::json(
                502,
                json!({"error": {"message": format!("cannot build HTTP client: {e}"), "type": "gpn_ap_unreachable"}}),
            )
        }
    };
    let sent = if method == "POST" {
        client
            .post(&url)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
    } else {
        client.get(&url).send()
    };
    match sent {
        Ok(resp) => {
            let code = resp.status().as_u16();
            let text = resp.text().unwrap_or_default();
            match serde_json::from_str::<Value>(&text) {
                Ok(v) => Reply::json(code, v),
                Err(_) => Reply::json(
                    502,
                    json!({"error": {"message": format!("the access point at {base} answered non-JSON (HTTP {code})"), "type": "gpn_ap_bad_reply"}}),
                ),
            }
        }
        Err(e) => Reply::json(
            502,
            json!({"error": {"message": format!("the node's access point is not answering at {base}: {e}"), "type": "gpn_ap_unreachable"}}),
        ),
    }
}

/// `GPN_IDLE_FORCE=1` — documented override of the sole-authority valve.
pub fn force_idle_env() -> bool {
    matches!(
        std::env::var("GPN_IDLE_FORCE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// One HTTP reply, decoupled from `tiny_http` so it can be asserted in tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl Reply {
    fn json(code: u16, v: Value) -> Self {
        Self {
            code,
            content_type: "application/json",
            body: v.to_string(),
        }
    }
    fn html(body: &str) -> Self {
        Self {
            code: 200,
            content_type: "text/html; charset=utf-8",
            body: body.to_string(),
        }
    }
    fn error(code: u16, msg: impl Into<String>) -> Self {
        Self::json(code, json!({"ok": false, "error": msg.into()}))
    }
}

/// Reject anything that is not a loopback bind address.
///
/// Returns the address to hand to `tiny_http` (`127.0.0.1:port`, with
/// `localhost` normalised). Deliberately explicit rather than "0.0.0.0 but
/// firewalled": the operator's firewall is not our security model.
pub fn check_loopback(listen: &str) -> Result<String, String> {
    let listen = listen.trim();
    // Normalise `localhost` → 127.0.0.1 (it can resolve to ::1, and we want a
    // predictable v4 loopback for the printed hint).
    let normalised = if let Some(port) = listen.strip_prefix("localhost:") {
        format!("127.0.0.1:{port}")
    } else {
        listen.to_string()
    };
    let addr: SocketAddr = normalised
        .parse()
        .map_err(|_| format!("invalid --gui-listen address {listen:?} (expected HOST:PORT)"))?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "refusing to bind the dashboard to {}: it only ever listens on 127.0.0.1 \
             (a LAN-reachable dashboard would be an unauthenticated remote control for the miner)",
            addr.ip()
        ));
    }
    Ok(normalised)
}

/// The idle portion of the status document.
fn idle_json(path: &std::path::Path, now: u64) -> Value {
    match idle::state_at(path, now) {
        Some(st) => json!({
            "active": true,
            "until": st.until,
            "started": st.started,
            "reason": st.reason,
            "auto": st.reason.starts_with(AUTO_REASON_PREFIX),
            "remaining_secs": st.until.saturating_sub(now),
        }),
        None => json!({
            "active": false,
            "until": Value::Null,
            "started": Value::Null,
            "reason": "",
            "auto": false,
            "remaining_secs": 0,
        }),
    }
}

/// The second-coin block for the dashboard (row 294): the operator's saved
/// choices, the coins this card may be offered, and what each miner is doing
/// right now. Read from files, never from GUI state — the supervisor is the
/// only writer of the status file, so the dashboard cannot show a second
/// miner that is not actually running.
fn secondary_json(vram_gb: f64, now: u64, state_path: Option<&std::path::Path>) -> Value {
    use crate::secondary as sec;
    let state = state_path
        .map(sec::read_state_at)
        .unwrap_or_else(sec::read_state)
        .unwrap_or_default();
    let status = sec::read_status();
    let cards: Vec<Value> = status
        .cards
        .iter()
        .map(|c| {
            json!({
                "device": c.device,
                "coin": c.coin,
                "state": c.state,
                "pid": c.pid,
                "intensity_percent": c.intensity_percent,
                "since": c.since,
                "for_secs": now.saturating_sub(c.since),
                "detail": c.detail,
            })
        })
        .collect();
    // Row 315: the picker follows the dated measurement in `docs/pools.json`,
    // not the built-in constant. A coin whose measured pools all fail is listed
    // in `unavailable_coins` with the reason, so it disappears from the picker
    // without vanishing for no stated cause.
    let availability = sec::pool_availability(vram_gb);
    let coins: Vec<Value> = availability
        .iter()
        .filter(|a| a.available)
        .map(|a| {
            let c = a.coin;
            json!({
                "coin": c.as_str(),
                "dag_gb": c.dag_gb(),
                "pools": c.pools().iter().map(|(n, u)| json!({"name": n, "url": u})).collect::<Vec<_>>(),
                "measured_at": a.measured_at,
            })
        })
        .collect();
    let unavailable: Vec<Value> = availability
        .iter()
        .filter(|a| !a.available)
        .map(|a| {
            json!({
                "coin": a.coin.as_str(),
                "reason": a.reason,
                "measured_at": a.measured_at,
                "stale": a.stale,
                "source": a.source,
            })
        })
        .collect();
    let measurement = availability.first().map(|a| {
        json!({
            "measured_at": a.measured_at,
            "age_secs": a.age_secs,
            "stale": a.stale,
            "source": a.source,
        })
    });
    json!({
        "enabled": state.enabled,
        "cards": state.cards,
        "vram_gb": vram_gb,
        "available_coins": coins,
        "unavailable_coins": unavailable,
        "pools_measurement": measurement,
        "min_intensity": sec::MIN_INTENSITY,
        "max_intensity": sec::MAX_INTENSITY,
        "default_intensity": sec::DEFAULT_INTENSITY,
        "status": {"updated": status.updated, "cards": cards},
    })
}

/// The Solana staking block for the dashboard (row 295): the saved config, and
/// the supervisor's last observation when one exists. Off by default; nothing
/// is delegated until the operator sets an amount and a validator.
/// The curated validator list the dashboard offers. Read from the file the
/// supervisor's poll writes, so a browser page load never makes a network call;
/// `stale` says when the last successful poll is old enough to distrust.
fn validators_json(path: Option<&std::path::Path>, network: &str, now: u64) -> Value {
    use crate::solana_stake as ss;
    let cached = path
        .map(ss::read_validators_at)
        .unwrap_or_else(|| ss::read_validators_at(&ss::validators_path()));
    match cached {
        Some(v) => json!({
            "updated": v.updated,
            "age_secs": now.saturating_sub(v.updated),
            "stale": now.saturating_sub(v.updated) > VALIDATORS_STALE_SECS,
            "network": v.network,
            "rule": v.rule,
            "list": v.validators.iter().map(|x| json!({
                "vote_account": x.vote_account,
                "name": x.name,
                "commission_pct": x.commission_pct,
                "uptime_pct": x.uptime_pct,
                "stake_sol": ss::format_sol(x.stake_lamports),
            })).collect::<Vec<_>>(),
        }),
        None => json!({
            "updated": 0,
            "age_secs": 0,
            "stale": true,
            "network": network,
            "rule": ss::curated_rule(),
            "list": [],
        }),
    }
}

/// A cached validator list older than this is shown as stale: the operator is
/// about to point real money at it, so commission and uptime must be current.
const VALIDATORS_STALE_SECS: u64 = 3_600;

fn staking_json(
    cfg_path: Option<&std::path::Path>,
    status_path: Option<&std::path::Path>,
    validators_file: Option<&std::path::Path>,
    now: u64,
) -> Value {
    use crate::solana_stake as ss;
    let (cfg, config_error) = match cfg_path
        .map(ss::read_config_at)
        .unwrap_or_else(ss::read_config)
    {
        Ok(c) => (c, Value::Null),
        Err(e) => (ss::StakeConfig::default(), json!(e)),
    };
    let status = status_path
        .map(ss::read_status_at)
        .unwrap_or_else(ss::read_status);
    let status_json = match &status {
        Some(s) => json!({
            "updated": s.updated,
            "network": s.network,
            "amount_sol": ss::format_sol(s.amount_lamports),
            "validator": s.validator,
            "commission_pct": s.commission_pct,
            "uptime_pct": s.uptime_pct,
            "phase": s.lock.phase,
            "lock_sentence": s.lock.describe(),
            "locked": s.lock.locked(),
            "rewards_sol": ss::format_sol(s.rewards_lamports),
            "note": s.note,
        }),
        None => Value::Null,
    };
    json!({
        "enabled": cfg.enabled,
        "network": cfg.network(),
        "rpc_url": cfg.rpc_url,
        "validator": cfg.validator,
        "amount_sol": ss::format_sol(cfg.amount_lamports),
        "amount_lamports": cfg.amount_lamports,
        "min_amount_sol": ss::format_sol(ss::MIN_DELEGATION_LAMPORTS),
        "rent_sol": ss::format_sol(ss::STAKE_ACCOUNT_RENT_LAMPORTS),
        "balance_needed_sol": ss::format_sol(ss::balance_needed_lamports(cfg.amount_lamports)),
        "lock_days": [ss::LOCK_MIN_DAYS, ss::LOCK_MAX_DAYS],
        "keypair_path": cfg.keypair_path().display().to_string(),
        "config_error": config_error,
        "status": status_json,
        // The curated list is the DEFAULT choice; naming another vote account
        // is allowed and carries this warning verbatim (owner policy 2026-12-03).
        "custom_warning": "You are choosing the validator yourself. We show its commission and \
                            uptime but make no other check, and a validator can raise its \
                            commission later.",
        "validators": validators_json(validators_file, cfg.network(), now),
    })
}

/// The conditional **Other earnings** panel (owner decision 2026-11-27): it
/// exists only while the operator is staking or mining a second coin, and it
/// never merges with GPN's own earnings line or the airdrop export.
fn other_earnings_json(secondary: &Value, staking: &Value) -> Value {
    let staking_active = staking.get("enabled").and_then(Value::as_bool) == Some(true);
    let secondary_active = secondary
        .get("status")
        .and_then(|s| s.get("cards"))
        .and_then(Value::as_array)
        .map(|cards| {
            cards.iter().any(|c| {
                c.get("state")
                    .and_then(Value::as_str)
                    .map(|s| s == "mining" || s.starts_with("paused"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    json!({
        "visible": staking_active || secondary_active,
        "note": "paid to your own addresses — never part of GPN earnings or the airdrop export",
        "staking_active": staking_active,
        "secondary_active": secondary_active,
    })
}

/// Pure request router: `(status_code, content_type, body)`.
///
/// `now` is injected so the auto-resume boundary is testable.
pub fn handle(
    method: &str,
    path: &str,
    body: &str,
    source: &dyn StatusSource,
    opts: &GuiOptions,
    now: u64,
) -> Reply {
    let path = path.split('?').next().unwrap_or(path);
    let idle_path = opts.idle_path.clone().unwrap_or_else(idle::idle_path);

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => Reply::html(INDEX_HTML),

        ("GET", "/api/status") => {
            let mut status = source.status();
            if let Some(obj) = status.as_object_mut() {
                obj.insert("idle".into(), idle_json(&idle_path, now));
                obj.insert("now".into(), json!(now));
                obj.insert("max_idle_minutes".into(), json!(idle::MAX_IDLE_MINUTES));
                obj.insert("durations".into(), json!([30, 60, 120, 240, 360]));
                obj.insert("force_idle".into(), json!(opts.force_idle));
                obj.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
                // Row 344: supervisor / node / latest side by side. A source
                // that already answered gets to keep its own reading; this only
                // guarantees the field exists so the page never prints a blank.
                if obj.get("versions").is_none() {
                    obj.insert(
                        "versions".into(),
                        crate::nodestatus::versions_doc(env!("CARGO_PKG_VERSION"), None, None),
                    );
                }
                let vram_gb = obj
                    .get("gpu_vram_gb")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let secondary = secondary_json(vram_gb, now, opts.secondary_path.as_deref());
                let staking = staking_json(
                    opts.staking_path.as_deref(),
                    opts.staking_status_path.as_deref(),
                    opts.staking_validators_path.as_deref(),
                    now,
                );
                let other = other_earnings_json(&secondary, &staking);
                obj.insert("secondary".into(), secondary);
                obj.insert("other_earnings".into(), other);
                obj.insert("staking".into(), staking);
                obj.insert(
                    "dashboard".into(),
                    json!({"listen": opts.listen, "loopback": true}),
                );
                // Auto-idle: on/off + why it is engaged. Present whenever the
                // sampler thread runs (which is always, in gpn_node).
                if let Some(auto) = &opts.auto_idle {
                    obj.insert("auto_idle".into(), auto.status_json(now));
                }
            }
            Reply::json(200, status)
        }

        // GET /api/referral (row 224) — this node's own code, for the card.
        // Derived from the account the status already reports, so the dashboard
        // can never advertise a code the node itself would not publish.
        ("GET", "/api/referral") => Reply::json(200, referral_json(&source.status())),

        // GET /api/share (row 437) — the "Share your node" post: the node's
        // own referral link plus the stats its status actually reported.
        ("GET", "/api/share") => Reply::json(200, share_json(&source.status())),

        // Row 450 (phase 1b): the Chat page. The browser stays on :8099 and
        // these two proxy to the node's own access point (127.0.0.1:8092) so
        // nothing needs CORS and no token is exposed to the page.
        ("GET", "/api/models") => proxy_ap(opts, "GET", "/v1/models", "", Duration::from_secs(3)),
        ("POST", "/api/chat") => proxy_ap(
            opts,
            "POST",
            "/v1/chat/completions",
            body,
            Duration::from_secs(95),
        ),

        // POST /api/idle/auto {"enabled": true|false} — the dashboard toggle.
        ("POST", "/api/idle/auto") => {
            let Some(auto) = &opts.auto_idle else {
                return Reply::error(
                    409,
                    "auto-idle is not running in this process (start gpn_node with --gui)",
                );
            };
            let parsed: Value =
                match serde_json::from_str(if body.trim().is_empty() { "{}" } else { body }) {
                    Ok(v) => v,
                    Err(e) => return Reply::error(400, format!("invalid JSON body: {e}")),
                };
            let Some(on) = parsed.get("enabled").and_then(Value::as_bool) else {
                return Reply::error(400, "missing boolean \"enabled\"");
            };
            auto.set_enabled(on);
            println!(
                "[gui] auto-idle {} — {} (threshold {}% util, window {} min)",
                if on { "ON" } else { "OFF" },
                if on {
                    "will step aside when the GPU is busy with non-GPN work"
                } else {
                    "never idles on its own; manual idle still works"
                },
                auto.cfg.util_percent,
                auto.cfg.minutes
            );
            Reply::json(200, json!({"ok": true, "auto_idle": auto.status_json(now)}))
        }

        ("POST", "/api/idle") => {
            let parsed: Value =
                match serde_json::from_str(if body.trim().is_empty() { "{}" } else { body }) {
                    Ok(v) => v,
                    Err(e) => return Reply::error(400, format!("invalid JSON body: {e}")),
                };
            let Some(minutes) = parsed.get("minutes").and_then(Value::as_u64) else {
                return Reply::error(
                    400,
                    "missing or non-integer \"minutes\" (1 … 360); the dashboard sends 30/60/120/240/360",
                );
            };
            if let Err(e) = idle::validate_minutes(minutes) {
                return Reply::error(400, e.to_string());
            }
            let reason = parsed
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("dashboard")
                .to_string();

            // Safety valve: idling the only block producer halts the chain.
            let peers = source.status().get("peers").and_then(Value::as_u64);
            if let Some(why) = idle::refusal_reason(peers, opts.force_idle) {
                eprintln!("[gui] REFUSED idle request: {why}");
                return Reply::json(
                    409,
                    json!({
                        "ok": false,
                        "error": why,
                        "refused": "sole-authority",
                        "peers": peers,
                        "force_hint": "--force-idle / GPN_IDLE_FORCE=1",
                    }),
                );
            }

            match idle::start_at(&idle_path, minutes, &reason, now) {
                Ok(st) => {
                    println!(
                        "[gui] idle for {minutes} min (until {}), reason={reason:?} — \
                         mining and job claiming paused, node keeps syncing",
                        st.until
                    );
                    Reply::json(
                        200,
                        json!({
                            "ok": true,
                            "minutes": minutes,
                            "until": st.until,
                            "started": st.started,
                            "reason": st.reason,
                            "idle": idle_json(&idle_path, now),
                        }),
                    )
                }
                Err(e) => Reply::error(500, e.to_string()),
            }
        }

        ("POST", "/api/resume") => {
            let was = idle::clear_at(&idle_path);
            println!(
                "[gui] resume requested — {}",
                if was {
                    "idle ended, resuming mining + job claiming"
                } else {
                    "node was already active"
                }
            );
            Reply::json(
                200,
                json!({
                    "ok": true,
                    "resumed": was,
                    "idle": idle_json(&idle_path, now),
                }),
            )
        }

        // ── second coin (row 294) ──────────────────────────────────────────
        // GET returns the saved state + the live status; POST replaces the
        // operator's choices (validated here, so the API can never accept what
        // the supervisor would refuse to run).
        ("GET", "/api/secondary") => {
            let vram_gb = source
                .status()
                .get("gpu_vram_gb")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            Reply::json(
                200,
                json!({"ok": true, "secondary": secondary_json(vram_gb, now, opts.secondary_path.as_deref())}),
            )
        }
        ("POST", "/api/secondary") => {
            use crate::secondary as sec;
            let sec_path = opts.secondary_path.clone().unwrap_or_else(sec::state_path);
            let parsed: Value =
                match serde_json::from_str(if body.trim().is_empty() { "{}" } else { body }) {
                    Ok(v) => v,
                    Err(e) => return Reply::error(400, format!("invalid JSON body: {e}")),
                };
            let enabled = parsed
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let cards: Vec<sec::CardConfig> = match parsed.get("cards") {
                Some(Value::Array(a)) => {
                    match serde_json::from_value::<Vec<sec::CardConfig>>(Value::Array(a.clone())) {
                        Ok(v) => v,
                        Err(e) => return Reply::error(400, format!("cards: {e}")),
                    }
                }
                None => Vec::new(),
                _ => return Reply::error(400, "\"cards\" must be a list"),
            };
            let state = sec::SecondaryState { enabled, cards };
            if let Err(e) = state.validate() {
                return Reply::json(400, json!({"ok": false, "error": e}));
            }
            if let Err(e) = sec::write_state_at(&sec_path, &state) {
                return Reply::error(500, e);
            }
            println!(
                "[gui] second coin: {} — {} card(s) (supervisor applies within 5 s)",
                if enabled { "enabled" } else { "disabled" },
                state.cards.len()
            );
            let vram_gb = source
                .status()
                .get("gpu_vram_gb")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            Reply::json(
                200,
                json!({"ok": true, "secondary": secondary_json(vram_gb, now, opts.secondary_path.as_deref())}),
            )
        }

        // ── Solana staking (row 295) ──────────────────────────────────────
        // GET returns the saved config + the supervisor's last observation.
        // POST replaces the operator's choice, validated here so the API can
        // never accept a delegation the supervisor would refuse to sign.
        ("GET", "/api/staking") => Reply::json(
            200,
            json!({"ok": true, "staking": staking_json(
                opts.staking_path.as_deref(),
                opts.staking_status_path.as_deref(),
                opts.staking_validators_path.as_deref(),
                now,
            )}),
        ),
        ("POST", "/api/staking") => {
            use crate::solana_stake as ss;
            let cfg_path = opts.staking_path.clone().unwrap_or_else(ss::config_path);
            let parsed: Value =
                match serde_json::from_str(if body.trim().is_empty() { "{}" } else { body }) {
                    Ok(v) => v,
                    Err(e) => return Reply::error(400, format!("invalid JSON body: {e}")),
                };
            let enabled = parsed
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let amount_lamports = match parsed.get("amount_sol") {
                Some(Value::String(s)) => match ss::parse_sol(s) {
                    Ok(v) => v,
                    Err(e) => return Reply::json(400, json!({"ok": false, "error": e})),
                },
                Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
                None => 0,
                _ => return Reply::error(400, "\"amount_sol\" must be a string like \"0.01\""),
            };
            // The dashboard replaces the operator's CHOICE; it must not erase
            // what only the chain and the CLI know — the stake account the
            // delegation created (that would blind the supervisor's poller).
            let saved = ss::read_config_at(&cfg_path).unwrap_or_default();
            let cfg = ss::StakeConfig {
                enabled,
                amount_lamports,
                validator: parsed
                    .get("validator")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                rpc_url: parsed
                    .get("rpc_url")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| ss::DEFAULT_RPC_URL.to_string()),
                keypair_path: parsed
                    .get("keypair_path")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                stake_account: saved.stake_account,
            };
            if let Err(e) = cfg.validate() {
                return Reply::json(400, json!({"ok": false, "error": e}));
            }
            if let Err(e) = ss::write_config_at(&cfg_path, &cfg) {
                return Reply::error(500, e);
            }
            println!(
                "[gui] staking: {} — {} SOL on {} ({})",
                if enabled { "enabled" } else { "disabled" },
                ss::format_sol(cfg.amount_lamports),
                if cfg.validator.is_empty() {
                    "no validator"
                } else {
                    &cfg.validator
                },
                cfg.network()
            );
            Reply::json(
                200,
                json!({"ok": true, "staking": staking_json(
                    Some(&cfg_path),
                    opts.staking_status_path.as_deref(),
                    opts.staking_validators_path.as_deref(),
                    now,
                )}),
            )
        }

        ("GET", _) | ("POST", _) => Reply::error(404, format!("no route for {method} {path}")),
        _ => Reply::error(
            405,
            format!("method {method} not allowed (use GET or POST)"),
        ),
    }
}

/// Bind, serve, and return the bound address plus a stop switch.
///
/// The returned handle owns the accept loop; set the `AtomicBool` to stop it
/// (tests do this; the supervisor just leaks it for the process lifetime).
pub fn spawn(opts: GuiOptions, source: Arc<dyn StatusSource>) -> Result<GuiHandle, String> {
    let listen = check_loopback(&opts.listen)?;
    let server = Server::http(&listen).map_err(|e| format!("cannot bind {listen}: {e}"))?;
    let addr = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| format!("{listen} did not resolve to an IP socket"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let opts_thread = opts.clone();
    let handle = std::thread::Builder::new()
        .name("gpn-gui".into())
        .spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                // Poll with a timeout so `stop` is honoured promptly.
                match server.recv_timeout(Duration::from_millis(250)) {
                    Ok(Some(req)) => serve_one(req, &*source, &opts_thread),
                    Ok(None) => continue,
                    Err(_) => break, // server closed
                }
            }
        })
        .map_err(|e| format!("cannot start the dashboard thread: {e}"))?;
    Ok(GuiHandle {
        addr,
        stop,
        thread: Some(handle),
    })
}

fn serve_one(mut req: tiny_http::Request, source: &dyn StatusSource, opts: &GuiOptions) {
    let method = req.method().as_str().to_string();
    let path = req.url().to_string();
    let mut body = String::new();
    // Bounded read: the dashboard only ever sends a few bytes, and an unauthenticated
    // local listener should not accept an unbounded upload.
    let _ = req.as_reader().take(8 * 1024).read_to_string(&mut body);
    let reply = handle(&method, &path, &body, source, opts, idle::now_unix());
    let mut resp = Response::from_string(reply.body).with_status_code(reply.code);
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], reply.content_type.as_bytes()) {
        resp = resp.with_header(h);
    }
    if let Ok(h) = Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]) {
        resp = resp.with_header(h);
    }
    let _ = req.respond(resp);
}

/// A running dashboard.
pub struct GuiHandle {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl GuiHandle {
    /// URL to print at startup.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
    /// Stop the accept loop and join the thread.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for GuiHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Do not join on drop: the supervisor drops this at shutdown while the
        // thread is already being torn down (joining could block on a request).
    }
}

/// The one-line hint printed at node startup when the GUI is NOT enabled.
pub fn startup_hint(_bin: &str) -> String {
    // Only reached when the dashboard is OFF (opt-out). The default is now on.
    format!("  dashboard: off (GPN_GUI=0 / --no-gui) — re-enable with --gui on {DEFAULT_LISTEN}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn opts(tag: &str) -> GuiOptions {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("gpn-gui-test-{tag}-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        GuiOptions {
            listen: DEFAULT_LISTEN.into(),
            force_idle: false,
            idle_path: Some(dir.join("idle.json")),
            auto_idle: None,
            secondary_path: Some(dir.join("secondary.json")),
            staking_path: Some(dir.join("staking.json")),
            staking_status_path: Some(dir.join("staking-status.json")),
            staking_validators_path: Some(dir.join("staking-validators.json")),
            ap_url: None,
        }
    }

    fn source(peers: Option<u64>) -> impl StatusSource {
        move || json!({"node": "up", "peers": peers, "best": 42})
    }

    #[test]
    fn index_is_served_from_the_binary() {
        let r = handle("GET", "/", "", &source(Some(1)), &opts("index"), 1_000);
        assert_eq!(r.code, 200);
        assert!(r.content_type.starts_with("text/html"));
        assert!(r.body.contains("<html"), "the page must be embedded");
        // No CDN: the page must not reference any external URL. (Row 450: the
        // Chat page's snippets legitimately name this machine's own loopback
        // endpoints, so only loopback http:// URLs are allowed.)
        for (i, _) in r.body.match_indices("http://") {
            let rest = &r.body[i + 7..];
            assert!(
                rest.starts_with("127.0.0.1"),
                "external URL in the dashboard: http://{}",
                &rest[..rest.len().min(40)]
            );
        }
        assert!(!r.body.contains("https://"));
    }

    #[test]
    fn the_dashboard_has_a_chat_page_one_and_a_node_page_two() {
        // Row 450 (phase 1b): owner 2026-12-30 09:49 — chat is page 1, the
        // existing cards are page 2; the chat page also explains code + OpenClaw.
        let r = handle("GET", "/", "", &source(Some(1)), &opts("chatpage"), 1_000);
        let b = &r.body;
        assert!(b.contains("id=\"tabChat\""), "missing the Chat tab");
        assert!(b.contains("id=\"tabNode\""), "missing the Node tab");
        assert!(b.contains("id=\"pageChat\""), "missing the Chat page");
        assert!(b.contains("id=\"pageNode\""), "missing the Node page");
        assert!(b.contains("id=\"chatInput\""), "missing the chat input");
        assert!(b.contains("/api/chat"), "chat must post to /api/chat");
        assert!(
            b.contains("/api/models"),
            "models must come from /api/models"
        );
        assert!(
            b.contains("http://127.0.0.1:8092"),
            "the endpoint snippet must name the own AP"
        );
        assert!(b.contains("Connect OpenClaw"), "missing the OpenClaw block");
        assert!(
            b.contains("openai-completions"),
            "missing the OpenClaw provider snippet"
        );
        // Chat is the default page: the Node panel is hidden on load.
        assert!(b.contains("id=\"pageNode\" role=\"tabpanel\" aria-labelledby=\"tabNode\" hidden"));
    }

    /// A fake access point on a loopback port: records the path it saw, answers
    /// with one JSON body. Returns (base url, seen-path handle, stop handle).
    fn fake_ap(
        reply_path: &'static str,
        reply: Value,
    ) -> (
        String,
        Arc<std::sync::Mutex<Vec<String>>>,
        Arc<AtomicBool>,
        JoinHandle<()>,
    ) {
        let server = Server::http("127.0.0.1:0").expect("bind fake AP");
        let addr = server.server_addr().to_ip().unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_t = seen.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let h = std::thread::spawn(move || {
            while !stop_t.load(Ordering::SeqCst) {
                if let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) {
                    let mut body = String::new();
                    let _ = req.as_reader().read_to_string(&mut body);
                    seen_t
                        .lock()
                        .unwrap()
                        .push(format!("{} {} {}", req.method(), req.url(), body));
                    let resp = Response::from_string(reply.to_string()).with_header(
                        Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap(),
                    );
                    let _ = req.respond(resp);
                }
            }
        });
        (format!("http://{}", addr), seen, stop, h)
    }

    #[test]
    fn the_chat_page_proxies_to_this_nodes_own_access_point() {
        // Row 450 (phase 1b): the dashboard posts to its own origin and the GUI
        // forwards the body to the node's AP — the browser never leaves :8099.
        let (base, seen, stop, h) = fake_ap(
            "/v1/chat/completions",
            json!({
                "choices": [{"message": {"role": "assistant", "content": "hi from the fake ap"}}],
                "gpn": {"payment": "passthrough", "route": "local"}
            }),
        );
        let mut o = opts("chatproxy");
        o.ap_url = Some(base);
        let body = r#"{"model":"m","messages":[{"role":"user","content":"hello"}]}"#;
        let r = handle("POST", "/api/chat", body, &source(Some(1)), &o, 1_000);
        assert_eq!(r.code, 200, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["gpn"]["route"], "local");
        assert_eq!(v["choices"][0]["message"]["content"], "hi from the fake ap");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one upstream request: {seen:?}");
        assert!(
            seen[0].starts_with("POST /v1/chat/completions "),
            "{seen:?}"
        );
        assert!(
            seen[0].contains("hello"),
            "the body must be forwarded: {seen:?}"
        );
        stop.store(true, Ordering::SeqCst);
        let _ = h.join();
    }

    #[test]
    fn the_models_endpoint_proxies_to_the_own_access_point() {
        let (base, seen, stop, h) = fake_ap(
            "/v1/models",
            json!({"object": "list", "data": [{"id": "qwen2.5:7b"}]}),
        );
        let mut o = opts("modelsproxy");
        o.ap_url = Some(base);
        let r = handle("GET", "/api/models", "", &source(Some(1)), &o, 1_000);
        assert_eq!(r.code, 200, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["data"][0]["id"], "qwen2.5:7b");
        assert!(seen.lock().unwrap()[0].starts_with("GET /v1/models "));
        stop.store(true, Ordering::SeqCst);
        let _ = h.join();
    }

    #[test]
    fn a_dead_access_point_is_reported_not_invented() {
        // Row 450: a node whose AP is not up (or not yet started) says so —
        // the dashboard must never show a blank reply as an answer.
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead); // nothing listens there now
        let mut o = opts("apdead");
        o.ap_url = Some(format!("http://127.0.0.1:{port}"));
        let r = handle(
            "POST",
            "/api/chat",
            r#"{"messages":[]}"#,
            &source(Some(1)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 502);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["error"]["type"], "gpn_ap_unreachable");
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not answering"),
            "{v}"
        );
        assert!(v["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&port.to_string()));
    }

    #[test]
    fn the_dashboard_shows_supervisor_node_and_latest_side_by_side() {
        // Row 344: the status card must carry all three, each from its own
        // source, and the page must render them and name the fix on a skew.
        let src = || {
            json!({
                "node": "up",
                "versions": crate::nodestatus::versions_doc(
                    "0.3.85", Some("0.3.88"), Some("0.3.90")
                ),
            })
        };
        let r = handle("GET", "/api/status", "", &src, &opts("versions"), 1_000);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["versions"]["supervisor"], "0.3.85", "{v}");
        assert_eq!(v["versions"]["node"], "0.3.88", "{v}");
        assert_eq!(v["versions"]["latest"], "0.3.90", "{v}");
        assert_eq!(v["versions"]["skew"], true, "{v}");
        assert!(
            v["versions"]["fix"]
                .as_str()
                .unwrap_or("")
                .contains("gpn_node.exe"),
            "the skew must carry the fix: {v}"
        );

        let page = handle("GET", "/", "", &src, &opts("versions-page"), 1_000);
        assert!(page.body.contains("renderVersions"), "missing the renderer");
        assert!(
            page.body.contains("supervisor "),
            "missing the supervisor label"
        );
        assert!(page.body.contains("id=\"verFix\""), "missing the fix line");
        assert!(
            page.body.contains("version skew"),
            "the mismatch must be said out loud"
        );
    }

    #[test]
    fn the_dashboard_renders_the_ai_serving_card() {
        // The card is driven by `serving.reason` — the operator must be able to
        // tell "receiving work" from "configured but nothing confirmed"
        // without reading the journal.
        let r = handle("GET", "/", "", &source(Some(1)), &opts("serving"), 1_000);
        assert!(r.body.contains("AI serving"), "missing the AI serving card");
        assert!(r.body.contains("s.serving"), "the card must read serving.*");
        assert!(
            r.body.contains("servingSub"),
            "the card must show the reason"
        );
    }

    #[test]
    fn the_dashboard_shows_the_operators_own_referral_code() {
        // Row 224, owner point 2026-11-20: the operator has to be able to FIND
        // and COPY their own code. Both halves are asserted here: the card is
        // in the page, and the value it shows comes from the payout account.
        let r = handle("GET", "/", "", &source(Some(1)), &opts("ref"), 1_000);
        assert!(r.body.contains("Your referral code"), "missing the card");
        assert!(
            r.body.contains("id=\"refCode\""),
            "missing the code element"
        );
        assert!(
            r.body.contains("id=\"refCopy\"") && r.body.contains("navigator.clipboard"),
            "the card must have a working Copy button"
        );
        assert!(
            r.body.contains("/api/referral"),
            "the card must read the code from the API, not compute one"
        );
    }

    #[test]
    fn referral_endpoint_derives_the_code_from_the_payout_account() {
        let src =
            || json!({"node": "up", "account": "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"});
        let r = handle("GET", "/api/referral", "", &src, &opts("refjson"), 1_000);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["wallet"], true, "{v}");
        assert_eq!(v["code"], "GPN-AX3R-YC7C-KV", "{v}");
        assert_eq!(v["compact"], "GPNAX3RYC7CKV", "{v}");
        assert_eq!(
            v["link"], "https://gpncoin.ai/join?ref=GPN-AX3R-YC7C-KV",
            "the link must be /join, never a download URL: {v}"
        );
    }

    #[test]
    fn referral_endpoint_accepts_a_hex_miner_account_and_derives_the_same_code() {
        // Fleet lane sets GPN_MINER_ACCOUNT=0x<32 bytes>; the dashboard must not
        // answer "not an ss58 account" and disable "Share your node" (2026-12-18).
        let src = || {
            json!({"node": "up",
                   "account": "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"})
        };
        let r = handle("GET", "/api/referral", "", &src, &opts("refhex"), 1_000);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["wallet"], true, "{v}");
        assert_eq!(v["code"], "GPN-AX3R-YC7C-KV", "{v}");
        assert_eq!(v["compact"], "GPNAX3RYC7CKV", "{v}");
    }

    #[test]
    fn referral_endpoint_says_so_when_there_is_no_wallet() {
        // No account: a state, not an error, and never a placeholder code.
        let r = handle(
            "GET",
            "/api/referral",
            "",
            &source(Some(1)),
            &opts("noref"),
            1_000,
        );
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["wallet"], false, "{v}");
        assert!(v.get("code").is_none(), "no code may be invented: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap_or("")
                .contains("--ensure-wallet"),
            "the message must name the fix: {v}"
        );
    }

    #[test]
    fn share_endpoint_builds_a_post_from_the_nodes_own_stats() {
        // Row 437: the post carries the live referral link and the stats the
        // status actually reported — never copied from a template.
        let src = || {
            json!({
                "node": "up",
                "account": "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY",
                "gpu": "RTX 4060 8 GB",
                "best": 481353,
                "peers": 2,
                "serving": {"reason": "ok"},
                "versions": crate::nodestatus::versions_doc("0.3.110", Some("0.3.110"), None),
            })
        };
        let r = handle("GET", "/api/share", "", &src, &opts("share"), 1_000);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(
            v["link"], "https://gpncoin.ai/join?ref=GPN-AX3R-YC7C-KV",
            "{v}"
        );
        assert_eq!(v["stats"]["gpu"], "RTX 4060 8 GB", "{v}");
        assert_eq!(v["stats"]["version"], "0.3.110", "{v}");
        assert_eq!(v["stats"]["height"], 481353, "{v}");
        assert_eq!(v["stats"]["peers"], 2, "{v}");
        assert_eq!(v["stats"]["serving"], true, "{v}");
        let text = v["text"].as_str().unwrap();
        assert!(
            text.contains("https://gpncoin.ai/join?ref=GPN-AX3R-YC7C-KV"),
            "{text}"
        );
        assert!(
            text.contains("I'm running a GPN node on RTX 4060 8 GB"),
            "the GPU name must sit behind 'I'm running': {text}"
        );
        assert!(text.contains("0.3.110"), "{text}");
        assert!(text.contains("#481353"), "{text}");
        assert!(text.contains("2 peers"), "{text}");
        assert!(
            text.contains("What are you running?"),
            "the post must ask what they are running: {text}"
        );
        assert!(
            text.contains("second coin") && text.contains("Solana"),
            "the post must name the second coin and Solana staking: {text}"
        );
    }

    #[test]
    fn share_endpoint_omits_unknown_stats_instead_of_inventing_them() {
        // A box that has reported nothing but its wallet gets a shorter post:
        // no placeholders, no null/None words, no zeroes standing in for data.
        let src =
            || json!({"node": "up", "account": "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"});
        let r = handle("GET", "/api/share", "", &src, &opts("sharebare"), 1_000);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["stats"], json!({}), "{v}");
        let text = v["text"].as_str().unwrap();
        for bad in [
            "null",
            "None",
            "undefined",
            "0 peers",
            "RTX",
            "version",
            "height",
            "\u{00b7}",
        ] {
            assert!(!text.contains(bad), "post invented {bad:?}: {text}");
        }
    }

    #[test]
    fn share_endpoint_refuses_without_a_wallet() {
        // No account: no link may be built from a placeholder.
        let r = handle(
            "GET",
            "/api/share",
            "",
            &source(Some(1)),
            &opts("shareno"),
            1_000,
        );
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["ok"], false, "{v}");
        assert!(v.get("link").is_none(), "{v}");
        assert!(v.get("text").is_none(), "{v}");
    }

    #[test]
    fn the_dashboard_has_the_share_button_and_a_one_click_copy() {
        let r = handle("GET", "/", "", &source(Some(1)), &opts("sharehtml"), 1_000);
        assert!(r.body.contains("id=\"shareBtn\""), "missing the button");
        assert!(r.body.contains("Share your node"), "missing the label");
        assert!(
            r.body.contains("/api/share"),
            "must read the post from the API"
        );
        assert!(
            r.body.contains("id=\"shareText\""),
            "missing the post textarea"
        );
        assert!(
            r.body.contains("id=\"shareCopy\"") && r.body.contains("navigator.clipboard"),
            "the post must be copyable in one click"
        );
        // 2026-12-28: sharing is its own panel, not a second button beside the
        // referral code.
        assert!(
            r.body.contains("class=\"sharepanel\""),
            "sharing must be its own panel, separate from the referral code"
        );
    }

    #[test]
    fn share_endpoint_offers_a_prefilled_variant_for_every_platform() {
        // Row 441: the post is not one blob — every platform gets its own
        // shape and a prefilled intent URL, all derived from the same
        // measured payload (never invented numbers).
        let src = || {
            json!({
                "node": "up",
                "account": "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY",
                "gpu": "RTX 4060 8 GB",
                "best": 481353,
                "peers": 2,
                "serving": {"reason": "ok"},
                "versions": crate::nodestatus::versions_doc("0.3.113", Some("0.3.113"), None),
            })
        };
        let r = handle("GET", "/api/share", "", &src, &opts("sharevariants"), 1_000);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        let variants = v["variants"]
            .as_object()
            .expect("variants must be an object");
        for p in [
            "x", "facebook", "linkedin", "reddit", "telegram", "whatsapp", "discord",
        ] {
            let var = variants
                .get(p)
                .unwrap_or_else(|| panic!("missing platform {p}"));
            let text = var["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{p} has no text"));
            assert!(!text.is_empty(), "{p} text is empty");
            assert!(
                text.contains("GPN-AX3R-YC7C-KV"),
                "{p} must carry the node's own link: {text}"
            );
            if p != "discord" {
                let url = var["url"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{p} has no intent url"));
                assert!(url.starts_with("https://"), "{p}: {url}");
                assert!(
                    url.contains("GPN-AX3R-YC7C-KV"),
                    "{p} url must preset the link: {url}"
                );
            }
        }
        // X counts the link against 280 characters.
        let x = variants["x"]["text"].as_str().unwrap();
        assert!(
            x.chars().count() <= 280,
            "X variant is {} chars: {x}",
            x.chars().count()
        );
        // The Reddit post is a title + self text pair.
        let rtitle = variants["reddit"]["title"].as_str().unwrap();
        assert!(!rtitle.is_empty(), "reddit needs a title");
        assert!(
            rtitle.chars().count() <= 300,
            "reddit title too long: {rtitle}"
        );
        // Same facts everywhere; nothing invented.
        for p in ["x", "telegram", "whatsapp", "discord"] {
            let t = variants[p]["text"].as_str().unwrap();
            assert!(!t.contains("null") && !t.contains("None"), "{p}: {t}");
        }
    }

    #[test]
    fn share_variants_omit_unknown_stats_and_the_dashboard_has_every_button() {
        // A box with only a wallet gets valid variants that invent nothing...
        let bare =
            || json!({"node": "up", "account": "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"});
        let r = handle(
            "GET",
            "/api/share",
            "",
            &bare,
            &opts("sharevariantsbare"),
            1_000,
        );
        let v: Value = serde_json::from_str(&r.body).unwrap();
        let variants = v["variants"].as_object().expect("variants");
        for (p, var) in variants {
            let t = var["text"].as_str().unwrap();
            assert!(!t.contains("RTX"), "{p} invented a GPU: {t}");
            assert!(!t.contains("0 peers"), "{p} invented peers: {t}");
            assert!(!t.contains("\u{00b7}"), "{p} invented a stats line: {t}");
            assert!(
                t.chars().count() <= 280
                    || p == "telegram"
                    || p == "whatsapp"
                    || p == "discord"
                    || p == "linkedin",
                "{p}: {t}"
            );
        }
        // ...and the dashboard renders one button per platform.
        let html = handle("GET", "/", "", &source(Some(1)), &opts("sharehtml2"), 1_000);
        assert!(
            html.body.contains("id=\"sharePlatforms\""),
            "missing platform row"
        );
        for p in [
            "x", "facebook", "linkedin", "reddit", "telegram", "whatsapp", "discord",
        ] {
            assert!(
                html.body.contains(&format!("data-platform=\"{p}\"")),
                "missing button for {p}"
            );
        }
        assert!(
            html.body.contains("variants"),
            "the dashboard must use the server variants"
        );
    }

    #[test]
    fn status_includes_idle_block_and_the_dashboard_metadata() {
        let o = opts("status");
        let r = handle("GET", "/api/status", "", &source(Some(2)), &o, 1_000);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["peers"], 2);
        assert_eq!(v["best"], 42);
        assert_eq!(v["idle"]["active"], false);
        assert_eq!(v["max_idle_minutes"], 360);
        assert_eq!(v["durations"], json!([30, 60, 120, 240, 360]));
        assert_eq!(v["dashboard"]["loopback"], true);
    }

    #[test]
    fn idle_then_resume_is_a_200_round_trip() {
        let o = opts("roundtrip");
        let r = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":60}"#,
            &source(Some(3)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 200, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["until"], 1_000 + 3_600);
        assert_eq!(v["idle"]["active"], true);

        // Status now reports the countdown.
        let s: Value = serde_json::from_str(
            &handle("GET", "/api/status", "", &source(Some(3)), &o, 1_500).body,
        )
        .unwrap();
        assert_eq!(s["idle"]["active"], true);
        assert_eq!(s["idle"]["remaining_secs"], 3_100);

        // Resume clears it.
        let r = handle("POST", "/api/resume", "", &source(Some(3)), &o, 1_600);
        assert_eq!(r.code, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["resumed"], true);
        assert_eq!(v["idle"]["active"], false);

        // Resume again is idempotent (200, resumed=false).
        let v: Value = serde_json::from_str(
            &handle("POST", "/api/resume", "", &source(Some(3)), &o, 1_700).body,
        )
        .unwrap();
        assert_eq!(v["resumed"], false);
    }

    #[test]
    fn auto_resume_at_the_deadline_is_visible_in_status() {
        let o = opts("deadline");
        handle(
            "POST",
            "/api/idle",
            r#"{"minutes":1}"#,
            &source(Some(1)),
            &o,
            10_000,
        );
        // Just before: idle.
        let s: Value = serde_json::from_str(
            &handle("GET", "/api/status", "", &source(Some(1)), &o, 10_059).body,
        )
        .unwrap();
        assert_eq!(s["idle"]["active"], true);
        assert_eq!(s["idle"]["remaining_secs"], 1);
        // At the boundary: active, and the file is gone.
        let s: Value = serde_json::from_str(
            &handle("GET", "/api/status", "", &source(Some(1)), &o, 10_060).body,
        )
        .unwrap();
        assert_eq!(s["idle"]["active"], false);
        assert!(!o.idle_path.as_ref().unwrap().exists());
    }

    #[test]
    fn idle_rejects_zero_long_and_malformed_requests_with_400() {
        let o = opts("bad");
        for body in [
            r#"{"minutes":0}"#,
            r#"{"minutes":361}"#,
            r#"{"minutes":1440}"#,
            r#"{"minutes":"60"}"#,
            r#"{}"#,
            r#"not json"#,
        ] {
            let r = handle("POST", "/api/idle", body, &source(Some(2)), &o, 1_000);
            assert_eq!(
                r.code, 400,
                "body {body} must be a 400, got {} {}",
                r.code, r.body
            );
            assert!(
                !o.idle_path.as_ref().unwrap().exists(),
                "a 400 must not write state"
            );
        }
    }

    #[test]
    fn over_long_idle_names_the_maximum() {
        let o = opts("toolong");
        let r = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":600}"#,
            &source(Some(2)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 400);
        assert!(r.body.contains("360"), "{}", r.body);
    }

    #[test]
    fn a_lone_node_is_refused_with_409_and_can_be_forced() {
        let o = opts("sole");
        let r = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":60}"#,
            &source(Some(0)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 409, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["refused"], "sole-authority");
        assert!(!o.idle_path.as_ref().unwrap().exists());

        // Unreadable peer count (node starting / RPC down) is refused too.
        let r = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":60}"#,
            &source(None),
            &o,
            1_000,
        );
        assert_eq!(r.code, 409);

        // Force override.
        let forced = GuiOptions {
            force_idle: true,
            ..o.clone()
        };
        let r = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":60}"#,
            &source(Some(0)),
            &forced,
            1_000,
        );
        assert_eq!(r.code, 200, "{}", r.body);
    }

    #[test]
    fn auto_idle_block_and_toggle_endpoint() {
        use crate::idle_auto::{AutoIdleConfig, AutoIdleShared};
        let o = opts("auto");
        let dir = o
            .idle_path
            .as_ref()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let shared = Arc::new(AutoIdleShared::new(
            AutoIdleConfig::default(),
            false,
            dir.join("idle-auto.json"),
        ));
        let o = GuiOptions {
            auto_idle: Some(shared.clone()),
            ..o
        };

        // Status advertises the toggle (off by default).
        let s: Value = serde_json::from_str(
            &handle("GET", "/api/status", "", &source(Some(2)), &o, 1_000).body,
        )
        .unwrap();
        assert_eq!(s["auto_idle"]["enabled"], false);
        assert_eq!(s["auto_idle"]["threshold_pct"], 40);
        assert_eq!(s["auto_idle"]["minutes"], 30);

        // Toggle on → persisted + visible.
        let r = handle(
            "POST",
            "/api/idle/auto",
            r#"{"enabled":true}"#,
            &source(Some(2)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 200, "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["auto_idle"]["enabled"], true);
        assert!(shared.enabled());

        // Bad body → 400, unchanged.
        let r = handle(
            "POST",
            "/api/idle/auto",
            r#"{}"#,
            &source(Some(2)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 400);
        assert!(shared.enabled());

        // Toggle off.
        let r = handle(
            "POST",
            "/api/idle/auto",
            r#"{"enabled":false}"#,
            &source(Some(2)),
            &o,
            1_000,
        );
        assert_eq!(r.code, 200);
        assert!(!shared.enabled());

        // A dashboard-written auto window reports its reason.
        let _ = handle(
            "POST",
            "/api/idle",
            r#"{"minutes":5,"reason":"auto: foreign GPU load 87%"}"#,
            &source(Some(2)),
            &o,
            1_000,
        );
        let s: Value = serde_json::from_str(
            &handle("GET", "/api/status", "", &source(Some(2)), &o, 1_100).body,
        )
        .unwrap();
        assert_eq!(s["idle"]["active"], true);
        assert_eq!(s["idle"]["auto"], true);
        assert!(s["idle"]["reason"]
            .as_str()
            .unwrap()
            .contains("foreign GPU load"));

        // Without a sampler (tests, fleet-less runs) the toggle is a 409.
        let plain = opts("auto-none");
        let r = handle(
            "POST",
            "/api/idle/auto",
            r#"{"enabled":true}"#,
            &source(Some(2)),
            &plain,
            1_000,
        );
        assert_eq!(r.code, 409);
    }

    #[test]
    fn unknown_routes_are_404_and_other_methods_405() {
        let o = opts("routes");
        assert_eq!(
            handle("GET", "/nope", "", &source(Some(1)), &o, 1).code,
            404
        );
        assert_eq!(
            handle("POST", "/api/status", "", &source(Some(1)), &o, 1).code,
            404
        );
        assert_eq!(
            handle("DELETE", "/api/idle", "", &source(Some(1)), &o, 1).code,
            405
        );
    }

    #[test]
    fn query_strings_do_not_break_routes() {
        let o = opts("query");
        assert_eq!(
            handle("GET", "/api/status?x=1", "", &source(Some(1)), &o, 1).code,
            200
        );
    }

    #[test]
    fn second_coin_can_be_enabled_from_the_dashboard_and_is_validated() {
        let dir = std::env::temp_dir().join(format!("gpn-gui-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let o = GuiOptions {
            secondary_path: Some(dir.join("secondary.json")),
            ..Default::default()
        };
        let src = || json!({"peers": 3, "gpu_vram_gb": 12.0});

        // Off by default, and a 12 GB card is offered all three coins: Ergo and
        // Ravencoin fit, and Alephium has live measured pools again (row 306
        // code half: k1pool + woolypooly, docs/pools.json).
        let r = handle("GET", "/api/secondary", "", &src, &o, 100);
        assert_eq!(r.code, 200);
        let body = r.body;
        let v: Value = serde_json::from_str(&body).unwrap();
        let sec = &v["secondary"];
        let offered: Vec<&str> = sec["available_coins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["coin"].as_str().unwrap())
            .collect();
        assert_eq!(offered, vec!["ergo", "alephium", "ravencoin"], "{body}");
        // Row 315: nothing is silently missing — every coin whose measured
        // pools all fail must be named here with its reason. With all three
        // pools passing there is nothing to explain, but the field must exist
        // and any entry must carry a non-empty reason.
        let unavail = sec["unavailable_coins"].as_array().unwrap();
        for c in unavail {
            let reason = c["reason"].as_str().unwrap_or_default();
            assert!(
                !reason.is_empty(),
                "unavailable coin without a reason: {body}"
            );
        }
        assert!(
            sec["pools_measurement"]["measured_at"].is_string(),
            "{body}"
        );
        assert!(body.contains("\"enabled\":false"), "{body}");

        // The measured card — 8 GB — cannot fit Ergo's > 5.9 GB DAG beside the
        // node and a model (2026-11-28), so only Alephium is offered there.
        let small = || json!({"peers": 3, "gpu_vram_gb": 8.0});
        let r = handle("GET", "/api/secondary", "", &small, &o, 100);
        assert_eq!(r.code, 200);
        let body = r.body;
        let v: Value = serde_json::from_str(&body).unwrap();
        let sec = &v["secondary"];
        // At 8 GB the Ergo and Ravencoin DAGs do not fit and are dropped from
        // the catalogue entirely; Alephium's 0.4 GB DAG does fit and is offered
        // (measured hashing on the 4060, row 294/306).
        let offered_small: Vec<&str> = sec["available_coins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["coin"].as_str().unwrap())
            .collect();
        assert_eq!(offered_small, vec!["alephium"], "{body}");

        // Row 354: intensity is fixed at 30 %, so an out-of-band value from an
        // older client is coerced on write, not refused.
        let stale = json!({"enabled": true, "cards": [{
            "device": 0, "coin": "ergo",
            "address": "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe",
            "pool": "de.ergo.herominers.com:1180", "intensity_percent": 90
        }]})
        .to_string();
        let r = handle("POST", "/api/secondary", &stale, &src, &o, 100);
        assert_eq!(r.code, 200, "{}", r.body);
        assert!(r.body.contains("\"intensity_percent\":30"), "{}", r.body);

        // A valid choice is saved (the supervisor picks it up from the file).
        let good = json!({"enabled": true, "cards": [{
            "device": 0, "coin": "ergo",
            "address": "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe",
            "pool": "de.ergo.herominers.com:1180", "intensity_percent": 30
        }]})
        .to_string();
        let r = handle("POST", "/api/secondary", &good, &src, &o, 100);
        assert_eq!(r.code, 200, "{}", r.body);
        assert!(r.body.contains("\"enabled\":true"), "{}", r.body);
        let saved = std::fs::read_to_string(dir.join("secondary.json")).unwrap();
        assert!(saved.contains("de.ergo.herominers.com:1180"), "{saved}");

        // Row 328: the documented body uses the pool's display name. It must be
        // accepted AND stored as the url, because the supervisor hands `pool`
        // to the miner verbatim — a stored name never connects.
        let named = json!({"enabled": true, "cards": [{
            "device": 0, "coin": "ergo",
            "address": "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe",
            "pool": "herominers", "intensity_percent": 30
        }]})
        .to_string();
        let r = handle("POST", "/api/secondary", &named, &src, &o, 100);
        assert_eq!(
            r.code, 200,
            "the documented body must be accepted: {}",
            r.body
        );
        let saved = std::fs::read_to_string(dir.join("secondary.json")).unwrap();
        assert!(
            saved.contains("\"pool\": \"de.ergo.herominers.com:1180\""),
            "the display name must be stored as its url: {saved}"
        );
        assert!(!saved.contains("\"pool\": \"herominers\""), "{saved}");

        // An unknown value is still refused, and the message names the urls it
        // compares (the old one rejected the names it offered).
        let bogus = named.replace("\"herominers\"", "\"not-a-pool\"");
        let r = handle("POST", "/api/secondary", &bogus, &src, &o, 100);
        assert_eq!(r.code, 400, "{}", r.body);
        assert!(r.body.contains("de.ergo.herominers.com:1180"), "{}", r.body);

        // Row 332: `enabled:false` skips one rule only ("no card configured").
        // A card that is present is still validated, so the same invalid body
        // that is refused when on must be refused when off — the file must not
        // hold a value the API would reject the moment it is enabled.
        let off_bad = json!({"enabled": false, "cards": [{
            "device": 0, "coin": "ergo",
            "address": "9fSgJ7Bm-xUxBQJ454",
            "pool": "herominers", "intensity_percent": 30
        }]})
        .to_string();
        let r = handle("POST", "/api/secondary", &off_bad, &src, &o, 100);
        assert_eq!(
            r.code, 400,
            "a disabled invalid card must be refused: {}",
            r.body
        );
        assert!(r.body.contains("base58"), "{}", r.body);

        // Switching mining off (no card configured) still saves — that is the
        // dashboard's off switch and it must not regress.
        let off_empty = json!({"enabled": false, "cards": []}).to_string();
        let r = handle("POST", "/api/secondary", &off_empty, &src, &o, 100);
        assert_eq!(r.code, 200, "{}", r.body);
        let saved = std::fs::read_to_string(dir.join("secondary.json")).unwrap();
        assert!(
            !saved.contains("9fSgJ7Bm"),
            "the refused address reached disk: {saved}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The chain as the poller sees it, without a network (row 295 write→read seam).
    struct FakeStakeRpc;

    impl crate::solana_stake::SolanaRpc for FakeStakeRpc {
        fn vote_accounts(&self) -> Result<Vec<crate::solana_stake::Validator>, String> {
            Ok(vec![crate::solana_stake::Validator {
                vote_account: "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin".into(),
                name: "ACME".into(),
                commission_pct: 4.0,
                uptime_pct: 99.0,
                stake_lamports: 0,
                delinquent: false,
            }])
        }
        fn epoch_info(&self) -> Result<u64, String> {
            Ok(100)
        }
        fn balance(&self, _pubkey: &str) -> Result<u64, String> {
            Ok(60_000_000)
        }
        fn stake_activation(
            &self,
            _stake_account: &str,
        ) -> Result<(crate::solana_stake::Phase, Option<u64>, Option<u64>), String> {
            Ok((crate::solana_stake::Phase::Active, Some(90), None))
        }
    }

    #[test]
    fn staking_is_off_by_default_and_refuses_what_it_cannot_sign() {
        let dir = std::env::temp_dir().join(format!("gpn-gui-stake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let o = GuiOptions {
            staking_path: Some(dir.join("staking.json")),
            staking_status_path: Some(dir.join("staking-status.json")),
            ..Default::default()
        };
        let src = || json!({"peers": 3, "gpu_vram_gb": 12.0});

        // Off by default, nothing staked, and the minimum + rent stated.
        let r = handle("GET", "/api/staking", "", &src, &o, 100);
        assert_eq!(r.code, 200);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(body["staking"]["enabled"], false);
        assert_eq!(body["staking"]["network"], "devnet");
        assert_eq!(body["staking"]["min_amount_sol"], "0.01");
        assert_eq!(body["staking"]["rent_sol"], "0.00228288");

        // Below the minimum: refused with the number.
        let bad = json!({"enabled": true, "amount_sol": "0.001",
            "validator": "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin"})
        .to_string();
        let r = handle("POST", "/api/staking", &bad, &src, &o, 100);
        assert_eq!(r.code, 400, "{}", r.body);
        assert!(r.body.contains("0.01"), "{}", r.body);

        // A non-Solana address is refused.
        let bad = json!({"enabled": true, "amount_sol": "0.05", "validator": "0xdead"}).to_string();
        let r = handle("POST", "/api/staking", &bad, &src, &o, 100);
        assert_eq!(r.code, 400, "{}", r.body);
        assert!(r.body.contains("vote account"), "{}", r.body);

        // A valid choice is saved, and the dashboard reports the balance needed
        // (delegation + stake-account rent).
        //
        // The config on disk first carries what only the CLI/chain knows — the
        // stake account `gpn_stake execute` created. A dashboard save must
        // replace the CHOICE and leave that field alone, or the supervisor's
        // poller (row 295) goes blind on the next save.
        let cfg_path = dir.join("staking.json");
        crate::solana_stake::write_config_at(
            &cfg_path,
            &crate::solana_stake::StakeConfig {
                enabled: true,
                amount_lamports: 2_000_000_000,
                validator: "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin".into(),
                stake_account: Some("StakeAcct1111111111111111111111111111111".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let good = json!({"enabled": true, "amount_sol": "0.05",
            "validator": "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin"})
        .to_string();
        let r = handle("POST", "/api/staking", &good, &src, &o, 100);
        assert_eq!(r.code, 200, "{}", r.body);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(body["staking"]["enabled"], true);
        assert_eq!(body["staking"]["balance_needed_sol"], "0.05228288");
        let saved = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(
            saved.contains("9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin"),
            "{saved}"
        );
        let after: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            after["stake_account"], "StakeAcct1111111111111111111111111111111",
            "a dashboard save wiped the delegated stake account"
        );

        // The Other earnings panel appears only while staking / second coin is
        // on, and says which addresses the money goes to.
        let st = || json!({"peers": 3});
        let r = handle("GET", "/api/status", "", &st, &o, 100);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(body["other_earnings"]["visible"], true);
        assert_eq!(body["other_earnings"]["staking_active"], true);
        assert!(body["other_earnings"]["note"]
            .as_str()
            .unwrap()
            .contains("never part of GPN earnings"));

        // The supervisor's poll (row 295) writes the status file; the dashboard
        // must serve that observation verbatim — this is the write→read seam.
        let cfg_now = crate::solana_stake::read_config_at(&cfg_path).unwrap();
        crate::solana_stake::refresh_status(
            &FakeStakeRpc,
            &cfg_now,
            &dir.join("staking-status.json"),
            1_700_000_000,
        )
        .unwrap();
        let r = handle("GET", "/api/staking", "", &src, &o, 100);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(body["staking"]["status"]["phase"], "active");
        assert_eq!(body["staking"]["status"]["commission_pct"], 4.0);
        assert_eq!(body["staking"]["status"]["amount_sol"], "0.05");
        assert!(body["staking"]["status"]["lock_sentence"]
            .as_str()
            .unwrap()
            .contains("earning"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dashboard_offers_the_curated_list_and_warns_on_a_custom_validator() {
        let dir = std::env::temp_dir().join(format!("gpn-gui-stake-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vfile = dir.join("staking-validators.json");
        let o = GuiOptions {
            staking_path: Some(dir.join("staking.json")),
            staking_status_path: Some(dir.join("staking-status.json")),
            staking_validators_path: Some(vfile.clone()),
            ..Default::default()
        };
        let src = || json!({"peers": 3});

        // Nothing polled yet: an empty list and `stale`, never an invented entry.
        let r = handle("GET", "/api/staking", "", &src, &o, 100);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(
            body["staking"]["validators"]["list"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(body["staking"]["validators"]["stale"], true);
        assert!(body["staking"]["validators"]["rule"]
            .as_str()
            .unwrap()
            .contains("activated stake"));

        // After one supervisor poll the list is served with commission/uptime.
        crate::solana_stake::refresh_validators(&FakeStakeRpc, "devnet", &vfile, 90).unwrap();
        let r = handle("GET", "/api/staking", "", &src, &o, 100);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        let list = body["staking"]["validators"]["list"].as_array().unwrap();
        // The shipped page carries the picker and the custom path, not just
        // the API: a list nothing renders would be invisible to the operator.
        assert!(INDEX_HTML.contains("id=\"stakeValidator\""));
        assert!(INDEX_HTML.contains("chosenValidator"));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["commission_pct"], 4.0);
        assert_eq!(list[0]["uptime_pct"], 99.0);
        assert_eq!(body["staking"]["validators"]["stale"], false);
        assert!(body["staking"]["custom_warning"]
            .as_str()
            .unwrap()
            .contains("choosing the validator yourself"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_loopback_binds_are_refused() {
        assert!(check_loopback("127.0.0.1:8099").is_ok());
        assert!(check_loopback("127.0.0.1:0").is_ok());
        assert_eq!(check_loopback("localhost:8099").unwrap(), "127.0.0.1:8099");
        assert!(check_loopback("[::1]:8099").is_ok());
        for bad in [
            "0.0.0.0:8099",
            "192.168.1.10:8099",
            "10.0.0.5:8099",
            "example.com:8099",
        ] {
            assert!(check_loopback(bad).is_err(), "{bad} must be refused");
        }
        assert!(check_loopback("nonsense").is_err());
    }

    /// End-to-end over a real socket: bind :0, fetch the page and the API, and
    /// drive one idle/resume cycle through actual HTTP.
    #[test]
    fn serves_over_http_and_stops_cleanly() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpStream;

        fn get(addr: SocketAddr, req: &str) -> (u16, String) {
            let mut s = TcpStream::connect(addr).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut raw = Vec::new();
            s.read_to_end(&mut raw).unwrap();
            // Decode lossily and keep the byte count in every failure message:
            // a body cut mid-UTF-8 (Windows closes the socket a hair early on
            // some runs) must fail the assertions below, not this line —
            // `read_to_string` reported it as "stream did not contain valid
            // UTF-8" with no request, no length and nothing to act on.
            let text = String::from_utf8_lossy(&raw).into_owned();
            let buf = if text.len() == raw.len() {
                text
            } else {
                format!("{text}\n[read {} bytes, some not valid UTF-8]", raw.len())
            };
            let code = buf
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let body = buf.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
            (code, body)
        }

        let o = GuiOptions {
            listen: "127.0.0.1:0".into(),
            ..opts("socket")
        };
        let handle = spawn(o, Arc::new(source(Some(5)))).expect("bind ephemeral port");
        let addr = handle.addr;
        assert!(handle.url().starts_with("http://127.0.0.1:"));

        let (code, body) = get(
            addr,
            "GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(code, 200);
        assert!(body.contains("\"peers\":5"), "{body}");
        // The staking route is served over real HTTP, and the Other earnings
        // panel is present in the status payload (hidden while nothing is on).
        assert!(body.contains("\"other_earnings\""), "{body}");
        let (code, body) = get(
            addr,
            "GET /api/staking HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(code, 200);
        assert!(body.contains("\"min_amount_sol\":\"0.01\""), "{body}");
        assert!(body.contains("\"enabled\":false"), "{body}");

        let payload = r#"{"minutes":30}"#;
        let (code, body) = get(
            addr,
            &format!(
                "POST /api/idle HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            ),
        );
        assert_eq!(code, 200, "{body}");
        assert!(body.contains("\"active\":true"), "{body}");

        let (code, body) = get(
            addr,
            "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(code, 200);
        assert!(body.contains("<title>"), "index page body: {body}");

        // Row 224 over a real socket: the code the browser will copy.
        let (code, body) = get(
            addr,
            "GET /api/referral HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(code, 200, "{body}");
        assert!(
            body.contains("\"wallet\":false") && body.contains("--ensure-wallet"),
            "the socket must answer the wallet state honestly: {body}"
        );

        handle.stop();
        // tiny_http's listener is closed when the accept thread exits; the
        // socket can take a moment to disappear, so poll briefly instead of
        // racing the OS.
        let mut closed = false;
        for _ in 0..50 {
            if TcpStream::connect(addr).is_err() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(closed, "the dashboard must stop listening after stop()");
    }

    #[test]
    fn concurrent_requests_do_not_serialise_on_a_poisoned_lock() {
        // The router holds no locks; this is a smoke test that two threads can
        // call it with different sources without interference.
        let hits = Arc::new(AtomicUsize::new(0));
        let mut hs = Vec::new();
        for i in 0..4u64 {
            let hits = hits.clone();
            hs.push(std::thread::spawn(move || {
                let o = opts(&format!("thread{i}"));
                let r = handle("GET", "/api/status", "", &source(Some(i)), &o, 1);
                assert_eq!(r.code, 200);
                hits.fetch_add(1, Ordering::SeqCst);
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(hits.load(Ordering::SeqCst), 4);
    }
}
