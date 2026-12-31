//! gpn_node — the **single-node supervisor** (task #25).
//!
//! One command, one config, one node. `gpn_node` starts and supervises the
//! whole GPN node — the chain node/miner, the provider heartbeat, and the
//! provider loop(s) — as **separate child processes** (fault isolation kept)
//! but presents the operator with **one** entry point: one command, one
//! prefixed log stream, one aggregated status line, and one clean shutdown.
//!
//! **A GPN node is always both a miner and an AI provider.** There is no role
//! option: every start brings up the chain node/miner *and* the AI serving
//! stack together. The node mines and serves AI, auto-yielding the one GPU to
//! a job while it runs (#24: full stop mining during a job, resume after).
//!
//! **“One GPU, one job” = MUTUAL EXCLUSION (one job *at a time*), NOT a limit on
//! job types.** Every node is equipped by design to serve **every** job type —
//! LLM chat · image · video · ML inference · fine-tune — and advertises all of
//! them. A default start brings up *all* providers; per-capability OPT-OUT envs
//! exist for constrained boxes (`GPN_DIFFUSION=0`, `GPN_ML=0`,
//! `GPN_FINETUNE=0`) but the default is “everything available”.
//!
//! ```text
//!   gpn_node                 # starts: node + heartbeat + all 5 providers (default)
//! ```
//!
//! ## Children (all started by default)
//! - the chain node/miner (`gpn-node …` — mines by default) — log `[node]`
//! - the heartbeat (`gpn_provider_status … :8093`) — log `[heartbeat]`
//! - the LLM provider loop (`gpn_llm_provider …`) — log `[provider]`
//! - the image/video provider (`gpn_diffusion_provider …`) — log `[diffuse]`
//!   (opt-out: `GPN_DIFFUSION=0`)
//! - the ML-inference provider (`gpn_ml_provider …`) — log `[ml]`
//!   (opt-out: `GPN_ML=0`)
//! - the fine-tune provider (`gpn_finetune_provider …`) — log `[finetune]`
//!   (opt-out: `GPN_FINETUNE=0`)
//!
//! A missing model/dependency for one optional provider is **non-fatal**: the
//! node logs a clear warning and keeps the node + the other providers healthy;
//!
//! **Ollama, however, is REQUIRED.** A node is miner *and* AI provider, so
//! `gpn_node` probes `GPN_OLLAMA` at startup, attempts the automated bootstrap
//! (install → `ollama serve` → pull the baseline), and **refuses to start**
//! (exit 69, `node=down(no ollama)`) if ollama is still unreachable.
//! `gpn_node --setup` runs that bootstrap explicitly; `GPN_REQUIRE_OLLAMA=0`
//! is the documented opt-out (degraded, mining-only). See `docs/run-a-node.md`.
//!
//! ## Config (small TOML file) + env overrides
//! The file is `--config <path>`, else `$GPN_CONFIG`, else `$GPN_PREFIX/node.toml`
//! (`$GPN_PREFIX` defaults to `~/.gpn`), else `./gpn-node.toml`. Every field has
//! an env override (`GPN_CHAIN`, `GPN_SIGNER`, `GPN_ENDPOINT`, …).
//! Secrets (the assign token, the signer/seed) are read from env / the file and
//! are **never** written anywhere by this supervisor.
//!
//! ## Idle mode + local dashboard
//! `--gui` / `GPN_GUI=1` serves a loopback-only control panel on
//! `127.0.0.1:8099` (embedded HTML, no build step): status, a big **Go idle**
//! button (30 m … 6 h) and **Resume now**. Idle pauses mining **and** new AI
//! job claims while the node keeps syncing/peering/serving the chain, and
//! resumes automatically at the deadline. `gpn_node idle <minutes>` and
//! `gpn_node resume` do the same from a shell. See docs/node-gui-and-idle.md.
//!
//! ## Supervise / shutdown / status
//! - Each child runs in its own supervisor thread; its stdout/stderr is
//!   forwarded with a `[node]`/`[heartbeat]`/`[provider]`/`[diffuse]`/`[ml]`/
//!   `[finetune]` prefix.
//! - A child that exits unexpectedly is restarted with bounded backoff
//!   (1s → 30s), and every lifecycle event is logged.
//! - On Ctrl-C / SIGTERM every child is stopped gracefully (SIGTERM → wait →
//!   SIGKILL) and the supervisor exits.
//! - Every `GPN_STATUS_SECS` (default 15) one aggregated line is printed:
//!   child up/down + the node's best block (read cheaply from its RPC).

use gpn_agent::exit_report::{self, ExitKind};
use gpn_agent::ollama;
use gpn_agent::onboard::{
    EntryOutcome, EntryParams, FailureReason, LiveEntryChain, ProviderRequirements, SharedSealer,
};
use gpn_agent::update;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Marker written (once) when automatic onboarding has SUCCEEDED (registered,
/// or found already registered). The file name is historical: before spec 48
/// it was written at attempt start, which meant a failed attempt never retried.
/// It is now written only on success; a failure leaves no marker.
const ONBOARD_ATTEMPTED: &str = "onboard-attempted";

// ─────────────────────────────────────────────────────────────────────────────
// Config
// ─────────────────────────────────────────────────────────────────────────────

/// The optional TOML config file. All fields optional → env fills the rest.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    chain: Option<String>,
    signer: Option<String>,
    /// Path to an sr25519 JSON keystore (owner-only). Written by `--setup`
    /// and read silently on every later start; never contains the secret in
    /// this file.
    signer_file: Option<String>,
    account: Option<String>,
    endpoint: Option<String>,
    base_path: Option<String>,
    rpc_port: Option<u16>,
    node_key: Option<String>,
    /// File holding the node's libp2p secret (hex, 64 chars). Preferred over
    /// `node_key` for anything a human copies between machines: the file can be
    /// generated per box (`gpn-node key generate-node-key --file …`) and never
    /// leaks into a shared `run-fleet.sh`.
    node_key_file: Option<String>,
    bootnodes: Option<Vec<String>>,
    /// `--reserved-nodes`: peers that always keep a connection slot and are
    /// re-dialled aggressively. Bootnodes alone are dialled at start and then
    /// retried on a slow backoff; on 2026-11-06 two boxes stayed disconnected
    /// for 40 minutes after this host restarted, because they had no reason to
    /// consider the seed special. A reserved peer is the mechanism that makes
    /// "always reconnect to the seed" true rather than hoped-for.
    reserved_peers: Option<Vec<String>>,
    /// Published seed-list URLs (`--bootnodes-url`). Empty → the node uses its
    /// built-in default, the live directory at https://gpncoin.ai/seeds.json.
    bootnodes_url: Option<Vec<String>>,
    public_addr: Option<String>,
    /// Authority short name passed as `--<author>` (e.g. `"alice"`).
    author: Option<String>,
    /// Extra raw args appended to the `gpn-node` command.
    node_args: Option<Vec<String>>,
    provider_endpoint: Option<String>,
    assign_token: Option<String>,
    ollama: Option<String>,
    listen: Option<String>,
    gflops: Option<u64>,
    capacity: Option<u64>,
    poll_ms: Option<u64>,
    diffusion: Option<bool>,
    diffusion_poll_ms: Option<u64>,
    /// Serve speech (TTS with voice cloning, item #202). Off unless the box has
    /// the engine: `GPN_AUDIO=1` / `audio = true`.
    audio: Option<bool>,
    ml: Option<bool>,
    ml_poll_ms: Option<u64>,
    finetune: Option<bool>,
    finetune_poll_ms: Option<u64>,
    /// Row 450: every node is an access point — supervise `gpn_scheduler` on
    /// this box. ON by default; `GPN_AP=0` / `ap = false` opts out.
    ap: Option<bool>,
    /// Where the node's own access point listens (`GPN_AP_LISTEN`). Empty →
    /// loopback unless the node is dialable (then all interfaces, `:8092`).
    ap_listen: Option<String>,
    bin_dir: Option<String>,
    /// Informational only: the operator intends to install a service unit.
    autostart: Option<bool>,
    /// How often the aggregated status line is printed (seconds).
    status_secs: Option<u64>,
    /// Opt out of automatic updates with `GPN_AUTO_UPDATE=0`. Default **true**.
    auto_update: Option<bool>,
    /// Signed release manifest URL (`GPN_UPDATE_URL`).
    update_url: Option<String>,
    /// Hours between auto-update checks (`GPN_UPDATE_CHECK_HOURS`).
    update_check_hours: Option<u64>,
    /// Max seconds to wait before downloading a found update
    /// (`GPN_UPDATE_SPREAD_SECS`; 0 disables the stagger).
    update_spread_secs: Option<u64>,
    /// Restart automatically to apply a staged update (`GPN_UPDATE_RESTART`).
    update_restart: Option<bool>,
    /// Fetch the manifest at all (`GPN_UPDATE_CHECK=0` for air-gapped hosts).
    update_check: Option<bool>,
    /// This node is the fleet canary: it updates FIRST and the rest hold
    /// until its success is published (`GPN_CANARY=1` / `canary = true`).
    canary: Option<bool>,
    /// Where the published canary proof is read from (`GPN_CANARY_URL`).
    canary_url: Option<String>,
    /// Enforce `min_version` by refusing to mine/announce (`GPN_MIN_VERSION_ENFORCE`).
    min_version_enforce: Option<bool>,
    /// Serve the local dashboard (`--gui` / `GPN_GUI=1`). Loopback only.
    gui: Option<bool>,
    /// Dashboard bind address (`--gui-listen` / `GPN_GUI_LISTEN`).
    gui_listen: Option<String>,
    /// Bypass the sole-authority idle valve (`--force-idle` / `GPN_IDLE_FORCE=1`).
    force_idle: Option<bool>,
}

#[derive(Clone)]
struct Config {
    chain: String,
    signer: String,
    account: String,
    endpoint: String,
    base_path: PathBuf,
    rpc_port: u16,
    node_key: Option<String>,
    node_key_file: Option<String>,
    bootnodes: Vec<String>,
    reserved_peers: Vec<String>,
    bootnodes_url: Vec<String>,
    public_addr: Option<String>,
    author: Option<String>,
    node_args: Vec<String>,
    provider_endpoint: Option<String>,
    assign_token: String,
    ollama: String,
    listen: String,
    gflops: u64,
    capacity: u64,
    poll_ms: u64,
    diffusion: bool,
    diffusion_poll_ms: u64,
    /// Advertise and serve `AudioGeneration` (needs the TTS engine on the box).
    audio: bool,
    ml: bool,
    ml_poll_ms: u64,
    finetune: bool,
    finetune_poll_ms: u64,
    /// Row 450: run this node's own access point (loopback by default).
    ap: bool,
    /// Explicit listen address for the node's own access point (empty → auto).
    ap_listen: String,
    bin_dir: PathBuf,
    status_secs: u64,
    /// Informational: the config asks for boot-start.
    autostart: bool,
    /// Opt-in auto-update (never on unless the operator asked).
    auto_update: bool,
    /// Signed release manifest URL.
    update_url: String,
    /// Hours between update checks (the base: the real schedule is
    /// `interval ± jitter`, offset by a per-node phase).
    update_check_hours: u64,
    /// Max seconds between "an update exists" and starting the download, so a
    /// release day does not have the whole fleet pull at once (0 = no stagger).
    update_spread_secs: u64,
    /// Restart automatically to apply a staged update (a short outage).
    update_restart: bool,
    /// Whether to fetch the manifest at all (off = air-gapped).
    update_check: bool,
    /// This node is the canary: it updates first, never waits for a proof.
    canary: bool,
    /// URL of the published canary proof (row 275).
    canary_url: String,
    /// Whether `min_version` is enforced (emergency escape hatch, default on).
    min_version_enforce: bool,
    /// Set at startup when this build is below `min_version`: sync, don't
    /// mine, don't announce.
    standby: bool,
    /// The config file that was read (None when defaults are in use).
    config_path: Option<PathBuf>,
    /// `--gui` / `GPN_GUI=1`: serve the local dashboard (loopback only).
    gui: bool,
    /// `--gui-listen` / `GPN_GUI_LISTEN` (must be loopback).
    gui_listen: String,
    /// `--force-idle` / `GPN_IDLE_FORCE=1`: bypass the sole-authority valve.
    force_idle: bool,
}

/// Split a comma/space separated list (bootnodes / node args).
fn env_str(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|s| !s.trim().is_empty())
}
fn env_u64(k: &str) -> Option<u64> {
    env_str(k).and_then(|s| s.parse().ok())
}
fn env_u16(k: &str) -> Option<u16> {
    env_str(k).and_then(|s| s.parse().ok())
}
fn env_bool(k: &str) -> Option<bool> {
    env_str(k).map(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}
/// Value of `--flag <value>` or `--flag=<value>` in argv, if present.
fn flag_value(argv: &[String], flag: &str) -> Option<String> {
    if let Some(i) = argv.iter().position(|a| a == flag) {
        return argv.get(i + 1).cloned();
    }
    let prefix = format!("{flag}=");
    argv.iter()
        .find_map(|a| a.strip_prefix(&prefix).map(str::to_string))
}

/// Split a comma/space separated list (bootnodes / node args).
fn split_list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

// ─────────────────────────────────────────────────────────────────────────────
// Console encoding safety (legacy Windows consoles)
// ─────────────────────────────────────────────────────────────────────────────

/// When true, every line the supervisor prints is sanitised to ASCII (`?`/
/// tokens in place of emoji) so it survives a legacy Windows console and a
/// PowerShell `Tee-Object` pipeline that round-trips the text through the OEM
/// code page — otherwise UTF-8 emoji mojibake (`ΓÜá∩╕Å`, `≡ƒÆñ`), even with
/// `chcp 65001`. Off on Unix (modern terminals render UTF-8 fine).
static ASCII_MODE: AtomicBool = AtomicBool::new(false);

/// Turn ASCII-safe console output on/off (set once at startup).
fn set_ascii_mode(on: bool) {
    ASCII_MODE.store(on, Ordering::Relaxed);
}

/// Whether the supervisor is sanitising console output to ASCII.
fn ascii_mode() -> bool {
    ASCII_MODE.load(Ordering::Relaxed)
}

/// Decide the ASCII-console default: `--no-emoji` or `GPN_ASCII_LOG=1` force it
/// on; `GPN_ASCII_LOG=0` forces it off; otherwise it defaults **on** on Windows
/// (legacy consoles mojibake UTF-8) and **off** elsewhere.
fn ascii_mode_default(argv: &[String]) -> bool {
    if argv.iter().any(|a| a == "--no-emoji") {
        return true;
    }
    match env_str("GPN_ASCII_LOG") {
        Some(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        None => cfg!(windows),
    }
}

/// Map (or drop) a non-ASCII char to a safe ASCII token. Known symbols get a
/// readable token; variation selectors / zero-width joiners are dropped; any
/// other non-ASCII (e.g. an emoji) becomes `?`. Always returns ASCII.
fn ascii_token(ch: char) -> &'static str {
    match ch {
        '⚠' => "!",
        'ℹ' => "i",
        '✅' => "[ok]",
        '❌' | '✖' => "[x]",
        '🚀' => "[go]",
        '📦' => "[pkg]",
        '🏆' => "[win]",
        '💤' => "[zzz]",
        '🔧' => "[fix]",
        '🛑' => "[stop]",
        '⛏' => "[mine]",
        '🎁' => "[blk]",
        '🔨' => "[pow]",
        // common typography → ASCII look-alikes (keeps messages readable)
        '—' | '–' | '·' => "-",
        '…' => "...",
        '’' | '‘' => "'",
        '“' | '”' => "\"",
        '│' => "|",
        '→' => "->",
        '×' => "x",
        // invisible/formatting code points: drop them
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' => "",
        c if ('\u{FE00}'..='\u{FE0F}').contains(&c) => "", // variation selectors
        _ => "?",
    }
}

/// Return `s` unchanged if it is already ASCII, else a copy with every
/// non-ASCII char replaced by a safe ASCII token (see [`ascii_token`]).
fn to_ascii_safe(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            out.push_str(ascii_token(ch));
        }
    }
    out
}

/// `asciiprintln!` that honours ASCII mode. Used for **all** supervisor output so a
/// legacy Windows console never shows mojibake.
macro_rules! asciiprintln {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        if crate::ascii_mode() {
            ::std::println!("{}", crate::to_ascii_safe(&line));
        } else {
            ::std::println!("{line}");
        }
    }};
}

/// `asciiprint!` (no newline) that honours ASCII mode.
macro_rules! asciiprint {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        if crate::ascii_mode() {
            ::std::print!("{}", crate::to_ascii_safe(&line));
        } else {
            ::std::print!("{line}");
        }
        let _ = ::std::io::Write::flush(&mut ::std::io::stdout());
    }};
}

/// `asciieprintln!` that honours ASCII mode.
macro_rules! asciieprintln {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        if crate::ascii_mode() {
            ::std::eprintln!("{}", crate::to_ascii_safe(&line));
        } else {
            ::std::eprintln!("{line}");
        }
    }};
}

// ─────────────────────────────────────────────────────────────────────────────
// Base path + DB-pruning detection
// ─────────────────────────────────────────────────────────────────────────────

/// The pinned default node base path used when neither `GPN_BASE_PATH` nor the
/// config file's `base_path` is set.
///
/// **Why pinned at all?** Substrate, with no `--base-path`, writes to an
/// OS-default data dir (`%LOCALAPPDATA%\gpn-node.exe\data` on Windows,
/// `~/.local/share/gpn-node` on Unix). A guard that only inspects an *explicit*
/// base path therefore looks at the WRONG directory when none is set — the node
/// creates/reads its DB somewhere else — and can force `archive` onto a legacy
/// DB → `Incompatible pruning modes` → crash-loop. Pinning a single path makes
/// the DB-existence check and the node's `--base-path` agree.
fn default_base_path() -> PathBuf {
    gpn_agent::firstrun::default_base_path()
}

/// The node's **OS-default** data dir (what Substrate uses with no
/// `--base-path`). Used only for backward-compat detection of a DB created
/// before we pinned a base path. Windows: `%LOCALAPPDATA%\gpn-node.exe\data`.
fn os_default_node_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var("LOCALAPPDATA")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|la| PathBuf::from(la).join("gpn-node.exe").join("data"))
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|h| PathBuf::from(h).join(".local/share/gpn-node"))
    }
}

/// True if any `<base>/chains/*/db` already exists (a pre-existing DB).
fn db_exists_at(base: &Path) -> bool {
    let chains = base.join("chains");
    let Ok(rd) = std::fs::read_dir(&chains) else {
        return false;
    };
    rd.flatten().any(|e| e.path().join("db").is_dir())
}

/// Marker file we drop next to a DB **we** created with archive pruning.
/// Its presence is the only thing that lets us safely request `archive` on an
/// existing DB (Substrate locks the mode at creation; a legacy/unknown DB would
/// hard-fail `Incompatible pruning modes`).
const PRUNING_MARKER: &str = ".gpn-pruning-archive";

fn has_archive_marker(base: &Path) -> bool {
    base.join(PRUNING_MARKER).is_file()
}

fn write_archive_marker(base: &Path) {
    // Best-effort: a missing marker only means the next start leaves pruning
    // alone (safe), never a crash.
    let _ = std::fs::create_dir_all(base);
    let _ = std::fs::write(base.join(PRUNING_MARKER), b"archive\n");
}

/// Resolve the effective base path the node will actually use.
///
/// **Row 382:** an explicit base path (`--config` / `base_path` / `GPN_BASE_PATH`)
/// is ALWAYS authoritative. It used to lose to the OS-default legacy DB when the
/// configured directory had no DB yet: on box 3 (2026-12-05) that silently
/// started an ancient chain from `%LOCALAPPDATA%\gpn-node.exe\data` while the
/// config pointed at `C:\gpn\data`. The legacy directory is now only ever
/// *reported*, never adopted; when nothing is configured and the only DB is the
/// legacy one, [`legacy_db_conflict`] refuses the start with the exact fix.
fn resolve_effective_base(explicit: Option<PathBuf>) -> PathBuf {
    resolve_effective_base_with(explicit, os_default_node_dir())
}

/// Refuse to start when nothing is configured and the only chain DB on the box
/// is the legacy OS-default one (row 382). Returns `(legacy, pinned)`.
fn legacy_db_conflict(
    explicit: &Option<PathBuf>,
    legacy: Option<PathBuf>,
) -> Option<(PathBuf, PathBuf)> {
    legacy_db_conflict_with(explicit, legacy, default_base_path())
}

/// Testable core of [`legacy_db_conflict`] (the pinned default is injected).
fn legacy_db_conflict_with(
    explicit: &Option<PathBuf>,
    legacy: Option<PathBuf>,
    pinned: PathBuf,
) -> Option<(PathBuf, PathBuf)> {
    if explicit.is_some() {
        return None;
    }
    let legacy = legacy?;
    if legacy != pinned && db_exists_at(&legacy) && !db_exists_at(&pinned) {
        Some((legacy, pinned))
    } else {
        None
    }
}

/// `gpn_node --ensure-wallet` — provision the **money identity** (queue #96).
///
/// Runs before `Config::load()`, so it touches nothing but the filesystem: no
/// chain spec fetch, no ollama probe, no interactive wizard. Safe on every
/// start:
///
/// * keystore exists → validated and reused, byte-for-byte unchanged;
/// * keystore missing → a fresh sr25519 keystore is written owner-only;
/// * keystore unusable → **exit 3** without touching it (replacing it would
///   silently change the payout address);
/// * `GPN_SIGNER`/`GPN_ACCOUNT` set → honoured, logged as an override, and no
///   keystore is created.
///
/// Exit codes: `0` ok · `3` wallet could not be provisioned · `4` cannot
/// create the base directory.

/// `--ensure-node-key [--file <path>]` — guarantee a usable per-machine node key.
///
/// Exit 0 = a valid key is on disk (created if it was absent).
/// Exit 3 = the path exists but is not a usable key (wrong size, unreadable,
///          or held open by another process). The message names the OS error.

/// For every `/ip4/<addr>/tcp/<port>/p2p/<id>` bootnode that lives on the SAME
/// subnet as this machine, return the equivalent multiaddr using our own local
/// address, so traffic stays on the LAN instead of looping through the router.
///
/// "Same subnet" is measured, not assumed: a UDP socket is `connect`ed to the
/// seed address (no packet is sent for UDP) and the kernel reports which local
/// address it would use. If that address shares the first three octets with the
/// seed, the two hosts are on one /24 and the LAN multiaddr is the right one.
fn same_subnet_bootnodes(bootnodes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for bn in bootnodes {
        let parts: Vec<&str> = bn.trim().split('/').collect();
        // ["", "ip4", "1.2.3.4", "tcp", "30333", "p2p", "<id>"]
        if parts.len() < 7 || parts[1] != "ip4" || parts[3] != "tcp" || parts[5] != "p2p" {
            continue;
        }
        let (seed, port, peer) = (parts[2], parts[4], parts[6]);
        let Ok(seed_ip) = seed.parse::<std::net::Ipv4Addr>() else {
            continue;
        };
        if seed_ip.is_loopback() || seed_ip.is_link_local() {
            continue;
        }
        let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if sock
            .connect((seed_ip, port.parse::<u16>().unwrap_or(30333)))
            .is_err()
        {
            continue;
        }
        let Ok(local) = sock.local_addr() else {
            continue;
        };
        let std::net::IpAddr::V4(local_ip) = local.ip() else {
            continue;
        };
        let s = seed_ip.octets();
        let l = local_ip.octets();
        if l[0] == s[0] && l[1] == s[1] && l[2] == s[2] {
            let lan = format!("/ip4/{local_ip}/tcp/{port}/p2p/{peer}");
            asciiprintln!(
                "  seed {seed} is on this subnet -- dialling it at {local_ip} (LAN, not the router)"
            );
            out.push(lan);
        }
    }
    out
}

// ─────────────────────────────────────────────────────────────────────────────
// Row 346: one supervisor per data directory, and a stop that kills by pid
// ─────────────────────────────────────────────────────────────────────────────
//
// Box 2, 2026-12-02: after `FAILED: gpn_update --apply` the restart fell back
// to `Win32_Process.Create` while the old tree was still alive. The next
// minutes were `Failed to create lock file .../db/full/LOCK: being used by
// another process` and `cannot bind 0.0.0.0:8093 ... os error 10048`: two
// supervisors, one DB, one port. The stop path that was supposed to have
// removed the old tree depended on a scheduled task (`schtasks /End`) that had
// already exited 1 with "the node may not have been running".
//
// The lock is the structural fix: whichever process wins the exclusive lock on
// `<base>/supervisor.lock` may spawn children; a second start exits 76 with the
// holder's pid instead of fighting it. The same file is the state `--stop`
// reads, so the stop path kills the pid it started rather than guessing from a
// process name.

/// Name of the single-instance lock, inside the node's data directory.
const SUPERVISOR_LOCK_FILE: &str = "supervisor.lock";

/// Bytes at the head of `supervisor.lock` that are NOT covered by the Windows
/// byte-range lock, because that is where the holder line lives.
///
/// Windows locks are enforced on reads, not just on other locks: with the lock
/// taken over `0..MAX` a second process that opens the file successfully still
/// gets "another process has locked a portion of the file" from `ReadFile`, so
/// the supervisor that must name the holder (`--stop`, the ALREADY_RUNNING
/// message) could not read the pid it was refusing on — and the Windows test
/// `a_second_supervisor_cannot_spawn_a_tree_while_the_first_holds_the_datadir`
/// failed at `read_lock_holder(..).unwrap()` (CI run 47056830572, job
/// 144082193840, `gpn_node.rs:8122`).
///
/// Proven on box 1, 2026-12-03, with a PowerShell LockFileEx harness:
/// - lock `offset=0, len=MAX` → header read fails, "locked a portion";
/// - lock `offset=4096, len=4 GiB` → 60-byte header read OK, a second lock of the
///   same range still fails with `ERROR_LOCK_VIOLATION` (33), and the lock
///   survives the owner's `set_len(0)` + rewrite.
///
/// Unix `flock` is advisory and does not block plain reads, so the offset only
/// matters on Windows — but the reader is bounded on both for symmetry.
const SUPERVISOR_LOCK_HEADER: u64 = 4096;

/// Exclusive, non-blocking lock held for the lifetime of the supervisor.
///
/// The lock is tied to the open file description (`flock` on Unix,
/// `LockFileEx` on Windows), so it disappears with the process even when the
/// process is killed — there is no stale-lock cleanup to get wrong.
struct SupervisorLock {
    file: std::fs::File,
}

impl SupervisorLock {
    fn path_for(base: &Path) -> PathBuf {
        base.join(SUPERVISOR_LOCK_FILE)
    }

    /// Try to become THE supervisor for `base`.
    ///
    /// `Ok(Some(lock))` — we own it (hold the value for the whole run).
    /// `Ok(None)` — another live supervisor owns it; read [`Self::holder`] to
    ///              name it to the operator.
    fn acquire(base: &Path) -> std::io::Result<Option<SupervisorLock>> {
        std::fs::create_dir_all(base)?;
        let path = Self::path_for(base);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        if try_lock_exclusive(&file)? {
            Ok(Some(SupervisorLock { file }))
        } else {
            Ok(None)
        }
    }

    /// Write `pid= … started= … exe= …` into the lock file.
    ///
    /// Diagnostic only — the lock itself is the exclusion. Written after the
    /// lock is taken, so a reader that sees a line is looking at the holder
    /// (or at a holder that has since died, which the lock check will show).
    fn publish_owner(&mut self) -> std::io::Result<()> {
        // `set_len(0)` is safe with the lock held from SUPERVISOR_LOCK_HEADER:
        // proven on box 1 that truncating does not release the range lock, and
        // the new holder line is written back at offset 0 inside the unlocked
        // header region.
        use std::io::{Seek, SeekFrom, Write};
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "(unknown)".into());
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!(
            "pid={} started={} version={} exe={exe}\n",
            std::process::id(),
            started,
            env!("CARGO_PKG_VERSION")
        );
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(line.as_bytes())?;
        self.file.flush()
    }
}

/// The `pid=` recorded by the current holder, if the file names one.
fn lock_holder_pid(line: &str) -> Option<u32> {
    line.split_whitespace()
        .find_map(|tok| tok.strip_prefix("pid="))
        .and_then(|v| v.trim().parse::<u32>().ok())
}

/// Read the holder line written by the owner of the lock at `path`.
fn read_lock_holder(path: &Path) -> Option<String> {
    // Read ONLY the header region: on Windows a whole-file read touches the
    // locked byte range and fails with ERROR_LOCK_VIOLATION, which is exactly
    // how the refusal path lost the holder's pid.
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut body = String::new();
    file.take(SUPERVISOR_LOCK_HEADER)
        .read_to_string(&mut body)
        .ok()?;
    let line = body.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

#[cfg(unix)]
fn try_lock_exclusive(f: &std::fs::File) -> std::io::Result<bool> {
    use std::os::unix::io::AsRawFd;
    loop {
        let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(code) if code == libc::EWOULDBLOCK || code == libc::EAGAIN => return Ok(false),
            Some(libc::EINTR) => continue,
            _ => return Err(e),
        }
    }
}

#[cfg(windows)]
fn try_lock_exclusive(f: &std::fs::File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    // Lock from the end of the header region, not from 0: a lock over the whole
    // file also blocks other processes' reads of the holder line (see
    // SUPERVISOR_LOCK_HEADER). 4 GiB of range is far more than this file can
    // ever hold, and locking past EOF is legal on Windows.
    ov.Anonymous.Anonymous.Offset = SUPERVISOR_LOCK_HEADER as u32;
    ov.Anonymous.Anonymous.OffsetHigh = (SUPERVISOR_LOCK_HEADER >> 32) as u32;
    let h = f.as_raw_handle() as HANDLE;
    let ok = unsafe {
        LockFileEx(
            h,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            0,
            &mut ov,
        )
    };
    if ok != 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(e)
    }
}

/// Where `--stop` and the lock refusal look for the running tree.
///
/// `GPN_BASE_PATH` wins (the same override the node honours), then the config
/// file the node would read (`--config` / `$GPN_CONFIG` / `$GPN_PREFIX/node.toml`
/// / `./gpn-node.toml`) — row 382: a config-only start must be stoppable, and a
/// `--stop` that looked elsewhere left the lock and the tree behind. Malformed
/// config is ignored here on purpose: `--stop` must work on the machine whose
/// config is the thing that is broken; it then falls back to the pinned default.
fn stop_base_path() -> PathBuf {
    if let Some(s) = env_str("GPN_BASE_PATH").filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(expand_tilde(&s));
    }
    config_base_path_from_file().unwrap_or_else(default_base_path)
}

/// The `base_path` a config file names, best-effort (row 382).
fn config_base_path_from_file() -> Option<PathBuf> {
    let argv: Vec<String> = std::env::args().collect();
    let explicit = argv
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| argv.get(i + 1).cloned())
        .or_else(|| env_str("GPN_CONFIG"));
    let candidates: Vec<String> = match explicit {
        Some(p) => vec![expand_tilde(&p)],
        None => {
            let prefix = expand_tilde(&env_str("GPN_PREFIX").unwrap_or_else(|| "~/.gpn".into()));
            vec![format!("{prefix}/node.toml"), "gpn-node.toml".to_string()]
        }
    };
    for c in candidates {
        let Ok(text) = std::fs::read_to_string(&c) else {
            continue;
        };
        let Ok(file) = toml::from_str::<FileConfig>(&text) else {
            continue;
        };
        if let Some(b) = file.base_path.filter(|s| !s.trim().is_empty()) {
            return Some(PathBuf::from(expand_tilde(&b)));
        }
    }
    None
}

/// Remove a supervisor lock file that no live process holds (row 382: `--stop`
/// clears the lock it owns). Only deletes when we can take the exclusive lock
/// ourselves — a live holder keeps its file and we say nothing.
fn clear_stale_lock(base: &Path) -> bool {
    let path = SupervisorLock::path_for(base);
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
    else {
        return false;
    };
    match try_lock_exclusive(&file) {
        Ok(true) => {
            drop(file); // releases the lock before the unlink
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    asciiprintln!("[stop] cleared stale lock {}", path.display());
                    true
                }
                Err(e) => {
                    asciiprintln!("[stop] could not remove {}: {e}", path.display());
                    false
                }
            }
        }
        _ => false,
    }
}

/// Is a pid still there? Used to wait for the tree instead of assuming a
/// successful `kill`/`taskkill` means it exited.
fn pid_alive(pid: u32) -> bool {
    if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .map(|o| {
                let s = String::from_utf8_lossy(&o.stdout);
                s.contains(&format!(",\"{pid}\","))
            })
            .unwrap_or(true)
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

/// Kill one pid and, where the OS supports it, its child tree.
fn kill_pid_tree(pid: u32) -> bool {
    if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    } else {
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

/// May `--stop` fall through to the by-name sweep (row 387)?
///
/// The lock file is the only record that this data directory started a tree.
/// With no lock, nothing attributes a `gpn*` process to this directory, and the
/// sweep kills a live tree the caller does not own — measured on box 3
/// (2026-12-06 23:40 PT): a `--stop` from a scratch base path whose start had
/// died before writing a lock printed `7 process(es) stopped` and took down the
/// box's live node and four providers. `--force` is the explicit opt-in to the
/// old behaviour.
fn may_sweep_by_name(lock_exists: bool, force: bool) -> bool {
    lock_exists || force
}

/// The refusal line, naming the fix (row 387).
fn no_lock_refusal(lock_path: &Path) -> String {
    format!(
        "[stop] no {} \u{2014} nothing recorded to stop; pass --force to sweep every gpn* process by name",
        lock_path.display()
    )
}

/// `--stop` — kill the tree recorded in this data directory, then any orphan.
///
/// The first path is by PID from our own state (`supervisor.lock`), because a
/// process name is whoever wrote it: `schtasks /End` ends wscript and leaves
/// the node, and a name-based sweep misses a tree whose binaries were renamed
/// by a bundle update. The prefix sweep stays as the last resort for children
/// whose supervisor is already gone.
///
/// By PREFIX, not by a list of names. The first version enumerated exact names
/// (`gpn_provider`, `gpn_finetune`, …) and reported "not running" for a tree of
/// four live children whose real names are `gpn_llm_provider`,
/// `gpn_finetune_provider`, `gpn_ml_provider`, `gpn_provider_status` — a stop
/// command that says "nothing to stop" while files stay locked is worse than no
/// command at all (box 1, 2026-11-09).
fn run_stop() -> i32 {
    let me = std::process::id();

    // ── 1. The tree this data directory says it started. ─────────────────
    let base = stop_base_path();
    let lock_path = SupervisorLock::path_for(&base);
    let force = std::env::args().any(|a| a == "--force");
    let lock_exists = lock_path.exists();
    if !may_sweep_by_name(lock_exists, force) {
        // Row 387: no lock means no proof this data dir owns a gpn* process.
        // Refuse before enumerating anything.
        asciiprintln!("{}", no_lock_refusal(&lock_path));
        return 2;
    }
    if !lock_exists {
        asciiprintln!(
            "[stop] --force: nothing recorded at {} \u{2014} sweeping every gpn* process by name",
            lock_path.display()
        );
    }
    let mut stopped_own_tree = false;
    if lock_exists {
        if let Some(line) = read_lock_holder(&lock_path) {
            match lock_holder_pid(&line) {
                Some(pid) if pid != me && kill_pid_tree(pid) => {
                    // Wait for it to actually go. A `kill` that returns success is
                    // not an exit, and starting the next tree against a dying one
                    // is the row-346 failure again.
                    let deadline = Instant::now() + Duration::from_secs(15);
                    while pid_alive(pid) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    if pid_alive(pid) {
                        asciiprintln!(
                        "[stop] supervisor pid {pid} (from {}): signalled but still alive after \
                         15 s — falling back to a name sweep",
                        lock_path.display()
                    );
                    } else {
                        asciiprintln!(
                            "[stop] supervisor pid {pid} (from {}): stopped with its tree",
                            lock_path.display()
                        );
                        stopped_own_tree = true;
                    }
                }
                Some(pid) => asciiprintln!(
                    "[stop] {} names pid {pid}, which is not running (stale record) — scanning",
                    lock_path.display()
                ),
                None => asciiprintln!(
                    "[stop] {} has no readable pid — scanning by name",
                    lock_path.display()
                ),
            }
        }
    }
    if stopped_own_tree {
        // Nothing else on the machine belongs to this data directory. A name
        // sweep here is how a unit test of `--stop` once killed every GPN
        // service on the host: the tree we owned was already down, and the
        // prefix sweep then killed the unrelated production fleet.
        clear_stale_lock(&base);
        asciiprintln!("[stop] done — the recorded tree is down (no name sweep)");
        return 0;
    }

    // Enumerate via the OS, then kill by PID: names are whoever wrote them.
    let listing = if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .output()
    } else {
        std::process::Command::new("ps")
            .args(["-eo", "pid=,comm="])
            .output()
    };

    let mut targets: Vec<(u32, String)> = Vec::new();
    if let Ok(out) = listing {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let (pid_s, name) = if cfg!(windows) {
                // "gpn_node.exe","22852","Console","1","12,345 K"
                // "gpn_node.exe","22852","Console","1","12,345 K"
                // Column 0 is the IMAGE NAME, column 1 is the PID. The first
                // version read them the other way round, so it compared
                // "22852" against the "gpn" prefix, found nothing, and told the
                // operator "no gpn* process is running" while six were running
                // (box 1, 2026-11-11).
                let cols: Vec<String> = line
                    .split(',')
                    .map(|c| c.trim_matches('"').to_string())
                    .collect();
                (cols.get(1).cloned(), cols.first().cloned())
            } else {
                let mut it = line.split_whitespace();
                (
                    it.next().map(|s| s.to_string()),
                    it.next().map(|s| s.to_string()),
                )
            };
            let (Some(pid_s), Some(name)) = (pid_s, name) else {
                continue;
            };
            if !name.to_ascii_lowercase().starts_with("gpn") {
                continue;
            }
            if let Ok(pid) = pid_s.trim().parse::<u32>() {
                if pid != me {
                    targets.push((pid, name));
                }
            }
        }
    }

    if targets.is_empty() {
        clear_stale_lock(&base);
        if stopped_own_tree {
            asciiprintln!("[stop] the recorded tree is down; no gpn* orphans remain");
        } else {
            asciiprintln!("[stop] no gpn* process is running");
        }
        return 0;
    }

    // Children first: the supervisor respawns anything it still owns.
    targets.sort_by_key(|(_, n)| n.to_ascii_lowercase().contains("gpn_node"));
    for (pid, name) in &targets {
        let status = if cfg!(windows) {
            std::process::Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .output()
        } else {
            std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .output()
        };
        match status {
            Ok(o) if o.status.success() => asciiprintln!("[stop] {name} (pid {pid}): stopped"),
            Ok(_) => {
                asciiprintln!("[stop] {name} (pid {pid}): could not stop (in use or not ours)")
            }
            Err(e) => asciiprintln!("[stop] {name} (pid {pid}): could not signal ({e})"),
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(1500));
    clear_stale_lock(&base);
    asciiprintln!(
        "[stop] {} process(es) stopped. Start again with the launcher.",
        targets.len()
    );
    0
}

fn run_ensure_node_key(argv: &[String]) -> i32 {
    let path = argv
        .iter()
        .position(|a| a == "--file")
        .and_then(|i| argv.get(i + 1))
        .map(|s| PathBuf::from(expand_tilde(s)))
        .or_else(|| env_str("GPN_NODE_KEY_FILE").map(|s| PathBuf::from(expand_tilde(&s))))
        .unwrap_or_else(|| PathBuf::from(expand_tilde("~/.gpn/node-key")));

    let looks_valid = |body: &str| {
        let t = body.trim();
        t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
    };

    match std::fs::read_to_string(&path) {
        Ok(body) if looks_valid(&body) => {
            asciiprintln!("[key] node identity present: {}", path.display());
            0
        }
        Ok(body) => {
            asciiprintln!(
                "[key] ERROR: {} exists but is not a 64-hex node key ({} bytes)",
                path.display(),
                body.trim().len()
            );
            asciiprintln!(
                "[key]        move it aside to let this machine create a new identity: \
                 ren \"{}\" node-key.bad",
                path.display()
            );
            3
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    asciiprintln!("[key] ERROR: cannot create {}: {e}", parent.display());
                    return 3;
                }
            }
            // Key generation lives in the *chain* binary (`gpn-node`, hyphen);
            // this supervisor is `gpn_node` (underscore) and has no `key`
            // subcommand — calling itself would just start a node. Use the
            // sibling when it is there, and say so plainly when it is not.
            let self_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("gpn_node"));
            let sibling = self_exe.with_file_name(if cfg!(windows) {
                "gpn-node.exe"
            } else {
                "gpn-node"
            });
            let exe = if sibling.is_file() {
                sibling
            } else {
                asciiprintln!(
                    "[key] ERROR: no node key at {} and key generation needs the chain binary \
                     ({}) which is not next to this one",
                    path.display(),
                    sibling.display()
                );
                return 3;
            };
            let out = std::process::Command::new(&exe)
                .arg("key")
                .arg("generate-node-key")
                .arg("--file")
                .arg(&path)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    asciiprintln!(
                        "[key] created this machine's node identity: {}",
                        path.display()
                    );
                    0
                }
                Ok(o) => {
                    asciiprintln!(
                        "[key] ERROR: key generation failed ({}): {}",
                        o.status,
                        String::from_utf8_lossy(&o.stderr).trim()
                    );
                    3
                }
                Err(e) => {
                    asciiprintln!("[key] ERROR: cannot run key generation: {e}");
                    3
                }
            }
        }
        Err(e) => {
            // Permission denied, sharing violation, ... — the launcher's
            // `if not exist` used to report this as "no key" and then blame the
            // identity. Name the real error instead.
            asciiprintln!("[key] ERROR: cannot read {}: {e}", path.display());
            asciiprintln!(
                "[key]        if another gpn process is running, stop it first \
                 (taskkill /IM gpn_node.exe /F) and try again"
            );
            3
        }
    }
}

/// Which account this machine's referral code belongs to.
///
/// Same order of authority as the wallet row of `--diagnose`: an explicit
/// keystore, then `GPN_SIGNER`, then the fleet payout account. Never invents
/// one — a machine with no wallet has no code, and saying so is the answer.
fn operator_account(base: &Path) -> Result<(String, &'static str), String> {
    let keystore = env_str("GPN_SIGNER_FILE")
        .map(|s| PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(|| gpn_agent::firstrun::default_keystore_path(base));
    if keystore.is_file() {
        match gpn_agent::firstrun::read_keystore(&keystore) {
            Ok(ks) => return Ok((ks.address, "local keystore")),
            Err(e) => return Err(format!("keystore {} is unusable: {e}", keystore.display())),
        }
    }
    if let Some(signer) = env_str("GPN_SIGNER").filter(|s| !s.trim().is_empty()) {
        return match gpn_agent::firstrun::ss58_of_uri(&signer) {
            Ok(a) => Ok((a, "GPN_SIGNER")),
            Err(e) => Err(format!("GPN_SIGNER is unusable: {e}")),
        };
    }
    if let Some((addr, source)) = fleet_payout_account() {
        return Ok((addr, source));
    }
    Err(format!(
        "no wallet on this machine yet (looked for {} and GPN_SIGNER) — run `gpn_node \
         --ensure-wallet` to create this machine's payout identity",
        keystore.display()
    ))
}

/// `gpn_node --referral [--json]` — print the operator's own code and link.
///
/// Exit 0 in both the configured and the no-wallet case (the done-when for row
/// 224 says "exit 0 and no RPC listener"); `--json` carries `wallet: false` so a
/// caller can tell the difference without parsing prose.
fn run_referral(argv: &[String]) -> i32 {
    // The same base the node itself will use (including the legacy-DB redirect),
    // so `--referral` can never report "no wallet" for a keystore the node is
    // actively signing with — that divergence is how a money question gets a
    // wrong answer.
    let base = resolve_effective_base(
        env_str("GPN_BASE_PATH")
            .filter(|s| !s.trim().is_empty())
            .map(|s| PathBuf::from(expand_tilde(&s))),
    );
    let json = argv.iter().any(|a| a == "--json");

    match operator_account(&base) {
        Ok((address, source)) => match gpn_agent::referral::derive_code(&address) {
            Ok(compact) => {
                let display = gpn_agent::referral::display_form(&compact);
                let link = gpn_agent::referral::share_link(&compact);
                if json {
                    println!(
                        "{{\"wallet\":true,\"address\":\"{address}\",\"source\":\"{source}\",\
                         \"code\":\"{display}\",\"compact\":\"{compact}\",\"display\":\"{display}\",\
                         \"link\":\"{link}\"}}"
                    );
                } else {
                    asciiprintln!("[referral] your code: {display}");
                    asciiprintln!("[referral] address  : {address}  ({source})");
                    asciiprintln!("[referral] share    : {link}");
                    asciiprintln!(
                        "[referral] this code is derived from the address — back up the keystore or the code is gone with it"
                    );
                }
                0
            }
            Err(e) => {
                if json {
                    println!("{{\"wallet\":true,\"address\":\"{address}\",\"error\":\"{e}\"}}");
                } else {
                    asciiprintln!(
                        "[referral] {address} cannot produce a code: {e} — is it an ss58 account?"
                    );
                }
                0
            }
        },
        Err(e) => {
            if json {
                println!("{{\"wallet\":false,\"error\":\"{e}\"}}");
            } else {
                asciiprintln!("[referral] {e}");
                asciiprintln!(
                    "[referral] once a wallet exists, `gpn_node --referral` prints the code and its share link"
                );
            }
            0
        }
    }
}

/// One startup line, so an operator who never opens the dashboard still learns
/// their code and where to copy it. Silent when there is no account to derive
/// from (a fleet node with nothing configured) — never a guessed code.
fn print_referral_line(cfg: &Config) {
    if cfg.account.trim().is_empty() {
        return;
    }
    let Ok(compact) = gpn_agent::referral::derive_code(&cfg.account) else {
        return;
    };
    asciiprintln!(
        "  referral: {}  ·  share {}  ·  copy it from the dashboard or `gpn_node --referral`",
        gpn_agent::referral::display_form(&compact),
        gpn_agent::referral::share_link(&compact)
    );
}

fn run_ensure_wallet() -> i32 {
    let base_path =
        resolve_effective_base(env_str("GPN_BASE_PATH").map(|s| PathBuf::from(expand_tilde(&s))));
    if let Err(e) = std::fs::create_dir_all(&base_path) {
        return exit_report::emit(
            ExitKind::BASE_PATH,
            format!("cannot create the node data directory {}: {e}", base_path.display()),
            format!(
                "create it by hand and re-run: mkdir -p '{}'  (or set GPN_BASE_PATH to a writable folder)",
                base_path.display()
            ),
        );
    }
    let keystore = env_str("GPN_SIGNER_FILE")
        .map(|s| PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(|| gpn_agent::firstrun::default_keystore_path(&base_path));

    // A box that already has a chain DB but no keystore was started by an older
    // bundle that pinned a shared account (queue #96: `GPN_SIGNER=//Bob`). It is
    // about to start mining to a brand-new address — say so, loudly, once.
    let had_db_first = db_exists_at(&base_path) && !keystore.exists();

    let provisioned = match gpn_agent::firstrun::provision_wallet(
        &keystore,
        env_str("GPN_SIGNER").as_deref(),
        env_str("GPN_ACCOUNT").as_deref(),
    ) {
        Ok(p) => p,
        Err(e) => {
            return exit_report::emit(
                ExitKind::CORRUPT_KEY,
                format!("the wallet keystore is not usable: {e}"),
                "restore the keystore from backup, or (only if you accept a NEW payout account) delete \
                 it on purpose and re-run `gpn_node --ensure-wallet`",
            );
        }
    };
    let address = provisioned.address().to_string();

    // Always one stable, machine-readable line — install scripts parse it.
    asciiprintln!(
        "[gpn_node] payout account: {address} ({})",
        if provisioned.was_created() {
            "new keystore created on this machine"
        } else if provisioned.is_override() {
            "GPN_SIGNER/GPN_ACCOUNT override"
        } else {
            "existing keystore, preserved"
        }
    );

    if provisioned.was_created() {
        let bar = "=".repeat(72);
        asciiprintln!("\n{bar}");
        asciiprintln!("  WALLET CREATED — this is this machine's money identity");
        asciiprintln!("  this node mines and is paid to {address}");
        asciiprintln!(
            "  back up the keystore at {} — it holds the ONLY copy of the key",
            keystore.display()
        );
        asciiprintln!("  never copy it (or its phrase) to another node");
        if had_db_first {
            asciiprintln!("");
            asciiprintln!(
                "  NOTE: this data folder already held a chain database but no wallet, so an\n  \
                 older bundle mined here with a SHARED test account. From now on this box\n  \
                 mines to the address above. To keep the old account instead, restore its\n  \
                 key as {} or set GPN_SIGNER/GPN_ACCOUNT.",
                keystore.display()
            );
        }
        asciiprintln!("{bar}\n");
    } else if provisioned.is_override() {
        asciiprintln!(
            "[gpn_node] GPN_SIGNER/GPN_ACCOUNT OVERRIDES the local keystore{} — \
             this install signs/pays as the operator-supplied account, not the one on disk",
            if keystore.is_file() {
                format!(" {}", keystore.display())
            } else {
                "".to_string()
            }
        );
    } else {
        asciiprintln!(
            "[gpn_node] keystore: {} (owner-only; unchanged — never overwritten)",
            keystore.display()
        );
    }
    0
}

/// One line of the `--diagnose` screen.
///
/// Not every FAIL means "the node cannot start": a shared fleet node key or a
/// port held by another program is worth saying out loud, but on a
/// fleet-managed box the first is deliberate and the second may be the running
/// node itself. `blocking` keeps the two classes apart so the exit code and the
/// verdict line stay true (item #130).
struct Check {
    name: &'static str,
    pass: bool,
    /// Only meaningful when `pass` is false: does this failure prevent a start?
    blocking: bool,
    detail: String,
    fix: Option<String>,
}

impl Check {
    fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            pass: true,
            blocking: false,
            detail: detail.into(),
            fix: None,
        }
    }
    /// A FAIL that stops the node from starting.
    fn fail(name: &'static str, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            name,
            pass: false,
            blocking: true,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
    /// A FAIL worth reporting that does not prevent a start (advisory).
    fn advisory(name: &'static str, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            name,
            pass: false,
            blocking: false,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
    fn blocks_start(&self) -> bool {
        !self.pass && self.blocking
    }
}

/// The node key shipped in the fleet template. A box using it advertises the
/// same peer id as every other box that copied it.
const SHARED_FLEET_NODE_KEY: &str =
    "4ecac9dd3ce8f61ac2216dec9c366fb490a0d946db37947e05a4dc4de6ab543c";

/// `gpn_node --diagnose` — re-check every prerequisite, print one PASS/FAIL
/// screen with the exact fix per line, and exit 0 only when all pass.
///
/// Read-only on purpose: it never installs, pulls or probes the network beyond
/// loopback. This is the first command an operator is told to run when "the
/// node won't start".
fn run_diagnose() -> i32 {
    // Use the configured base path verbatim: `--diagnose` must inspect what the
    // node will use, and must not silently redirect to a legacy DB directory.
    let base = env_str("GPN_BASE_PATH")
        .filter(|s| !s.trim().is_empty())
        .map(|s| PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(gpn_agent::firstrun::default_base_path);
    let ollama_url = env_str("GPN_OLLAMA")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ollama::DEFAULT_ENDPOINT.to_string());
    let chain = env_str("GPN_CHAIN").unwrap_or_else(|| "testnet".to_string());

    asciiprintln!("gpn_node --diagnose — every prerequisite on one screen");
    asciiprintln!("  data dir : {}", base.display());
    asciiprintln!("  chain    : {chain}\n");

    let mut checks = vec![
        check_ollama(&ollama_url),
        check_vc_runtime(),
        check_gpu(),
        check_antivirus(),
        check_firewall(&base),
        check_wallet(&base),
        check_node_key(),
    ];
    checks.extend(check_ports());
    checks.push(check_chain(&base, &chain));
    checks.push(check_disk(&base));

    let failed = checks.iter().filter(|c| !c.pass).count();
    let blocking = checks.iter().filter(|c| c.blocks_start()).count();
    for c in &checks {
        asciiprintln!(
            "  [{}] {:<14} {}",
            match (c.pass, c.blocking) {
                (true, _) => "PASS",
                (false, true) => "FAIL",
                (false, false) => "WARN",
            },
            c.name,
            c.detail
        );
        if let Some(fix) = &c.fix {
            for line in wrap_at(fix, 96) {
                asciiprintln!("         fix: {line}");
            }
        }
    }
    asciiprintln!("");
    let passed = checks.len() - failed;
    if failed == 0 {
        asciiprintln!(
            "  result: all {} checks passed — the node can start.",
            checks.len()
        );
        0
    } else if blocking == 0 {
        asciiprintln!(
            "  result: {passed} passed, {failed} warning(s) — nothing here prevents a start.",
        );
        asciiprintln!("          the node will run; fix the warnings above when convenient.");
        0
    } else {
        asciiprintln!(
            "  result: {passed} passed, {failed} FAILED ({blocking} of them prevent a start) — \
             the node will not start until those are fixed.",
        );
        if failed > blocking {
            asciiprintln!(
                "          the remaining {} warning(s) are advisory and do not block a start.",
                failed - blocking
            );
        }
        1
    }
}

fn wrap_at(text: &str, width: usize) -> Vec<String> {
    exit_report::wrap(text, width)
}

fn check_ollama(endpoint: &str) -> Check {
    match ollama::probe_endpoint(endpoint) {
        ollama::Probe::Serving { models } if !models.is_empty() => Check::pass(
            "ollama",
            format!("serving at {endpoint} ({} model(s): {})", models.len(), models.join(", ")),
        ),
        ollama::Probe::Serving { .. } => Check::fail(
            "ollama",
            format!("serving at {endpoint} but NO model is present — a node with no model cannot serve"),
            "ollama pull llama3.2:1b   (or `gpn_node --setup`, which installs and pulls it)",
        ),
        other => Check::fail(
            "ollama",
            format!("not reachable at {endpoint} — {}", other.detail()),
            "gpn_node --setup   (Windows: winget install Ollama.Ollama · Linux: scripts/install-ollama.sh)",
        ),
    }
}

fn check_vc_runtime() -> Check {
    if !cfg!(windows) {
        return Check::pass("visual-c++", "not applicable on this OS");
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let sys32 = PathBuf::from(root).join("System32");
    let missing: Vec<&str> = ["vcruntime140.dll", "msvcp140.dll"]
        .into_iter()
        .filter(|d| !sys32.join(d).is_file())
        .collect();
    if missing.is_empty() {
        Check::pass(
            "visual-c++",
            "the Visual C++ 2015-2022 runtime is installed",
        )
    } else {
        Check::fail(
            "visual-c++",
            format!(
                "missing {} — without it every GPN .exe dies at load with 0xC0000135 and prints nothing",
                missing.join(", ")
            ),
            "download https://aka.ms/vs/17/release/vc_redist.x64.exe and run it \
             (or, if winget exists: winget install --id Microsoft.VCRedist.2015+.x64 -e)",
        )
    }
}

/// Row 350: every AV product Windows has registered, on the same screen as
/// every other prerequisite. A third-party scanner is the one that silently
/// turns a good download into `Access is denied. (os error 5)` — Defender's
/// exclusions do nothing for it, and a folder exclusion may not stop its
/// Behaviour Shield — so its presence is a warning, not a pass.
/// Row 351: a GPU that no tool can read is a *named condition*, not a zero.
///
/// `vram: unknown` on its own was indistinguishable from "not measured yet";
/// on openclawassist the driver (580.196) and the loaded kernel module
/// (580.178.04) disagreed, `nvidia-smi` failed, and the box advertised
/// `vram_mb: null` with no reason while `gflops` kept serving a cached
/// attestation. Advisory, not blocking: a node without a readable GPU can
/// still mine/relay, it just cannot be routed GPU work.
fn check_gpu() -> Check {
    let probe = gpn_agent::gpu::detect_vram();
    if let Some(c) = gpn_agent::gpu::last_condition() {
        // The detail and the remedy are separate columns on this screen; the
        // `/status` sentence glues them together.
        return Check::advisory(
            "gpu",
            format!("{} — {}", gpn_agent::gpu::GPU_UNREADABLE_PREFIX, c.detail),
            c.fix,
        );
    }
    if probe.total_mb == 0 {
        return Check::advisory(
            "gpu",
            "no VRAM figure could be read (no nvidia-smi/rocm-smi answer and no usable adapter record) — the VRAM model gate is off",
            "install the vendor driver (nvidia-smi / rocm-smi), or check `lspci -nn | grep -i -E 'vga|3d'` names a real card",
        );
    }
    let source = match probe.source {
        gpn_agent::gpu::VramSource::NvidiaSmi => "nvidia-smi",
        gpn_agent::gpu::VramSource::RocmSmi => "rocm-smi",
        gpn_agent::gpu::VramSource::Registry => "registry qwMemorySize",
        gpn_agent::gpu::VramSource::AdapterRam => {
            "AdapterRAM (32-bit capped — value may understate)"
        }
        gpn_agent::gpu::VramSource::None => "unknown source",
    };
    Check::pass("gpu", format!("{} MiB via {source}", probe.total_mb))
}

fn check_antivirus() -> Check {
    match gpn_agent::update::av_products_from_inventory() {
        None => Check::pass("antivirus", "not applicable on this OS"),
        Some(list) if list.is_empty() => Check::pass(
            "antivirus",
            "no antivirus product is registered (SecurityCenter2 is empty)",
        ),
        Some(list) => {
            let all = list.join(", ");
            let others = gpn_agent::update::third_party_av(&list);
            if others.is_empty() {
                Check::pass("antivirus", format!("registered: {all} (the only scanner)"))
            } else {
                let names = others.join(", ");
                Check::advisory(
                    "antivirus",
                    format!(
                        "registered: {all} — a third-party product ({names}) can block a new \
                         binary with a bare `Access is denied. (os error 5)`; Defender \
                         exclusions do not cover it"
                    ),
                    format!(
                        "add the install folder and gpn_update.exe to {names}'s exceptions \
                         (file + process, not only the folder — Behaviour Shield ignores \
                         folder exclusions)"
                    ),
                )
            }
        }
    }
}

/// Row 352: the firewall rules are keyed to one image path each, so a bundle
/// update used to leave the node covered by nothing but the 30333 port rule.
/// This row names what the rules actually cover, for the version this box runs,
/// so a node that is unreachable but healthy has a sentence instead of a
/// mystery.
fn check_firewall(base: &Path) -> Check {
    let install = base.parent().unwrap_or(base);
    match gpn_agent::update::firewall_coverage(install) {
        None => Check::pass("firewall", "not applicable on this OS"),
        Some(cov) if cov.expected.is_empty() => Check::pass(
            "firewall",
            format!(
                "no GPN binary under {} — this box does not run an installed bundle",
                install.display()
            ),
        ),
        Some(cov) if cov.complete() => Check::pass("firewall", cov.sentence()),
        Some(cov) => Check::advisory(
            "firewall",
            cov.sentence(),
            format!(
                "run: powershell -ExecutionPolicy Bypass -File \"{}\" (elevated) — until then \
                 this node can be reachable from other machines only through TCP 30333",
                install.join("fix-firewall.ps1").display()
            ),
        ),
    }
}

fn check_wallet(base: &Path) -> Check {
    let keystore = env_str("GPN_SIGNER_FILE")
        .map(|s| PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(|| gpn_agent::firstrun::default_keystore_path(base));
    if keystore.is_file() {
        return match gpn_agent::firstrun::read_keystore(&keystore) {
            Ok(ks) => Check::pass(
                "wallet",
                format!("{} ({})", keystore.display(), ks.address),
            ),
            Err(e) => Check::fail(
                "wallet",
                format!("keystore {} is unusable: {e}", keystore.display()),
                "restore the keystore from backup, or delete it ON PURPOSE and run `gpn_node --ensure-wallet`",
            ),
        };
    }
    if let Some(signer) = env_str("GPN_SIGNER").filter(|s| !s.trim().is_empty()) {
        return match gpn_agent::firstrun::ss58_of(&signer) {
            Ok(a) => Check::pass("wallet", format!("GPN_SIGNER override -> {a}")),
            Err(e) => Check::fail(
                "wallet",
                format!("GPN_SIGNER is unusable: {e}"),
                "fix GPN_SIGNER (a mnemonic or dev URI), or unset it and run `gpn_node --ensure-wallet`",
            ),
        };
    }
    // A fleet-managed node pays out to an account it was *configured* with —
    // `gpn_node` exports GPN_PAYOUT_ACCOUNT to its children and `--payout` may
    // be in GPN_NODE_ARGS — rather than to a local supervisor keystore. That is
    // a working configuration, not a missing prerequisite (item #130).
    if let Some((addr, source)) = fleet_payout_account() {
        return Check::pass(
            "wallet",
            format!(
                "fleet payout {addr} (via {source}; no local keystore — signers come from \
                 GPN_SIGNER / the per-service env files)"
            ),
        );
    }
    Check::fail(
        "wallet",
        format!("no keystore at {}", keystore.display()),
        "gpn_node --ensure-wallet   (creates this machine's payout identity, headless)",
    )
}

/// The payout account a fleet-managed node is configured with, if any.
///
/// Mirrors the node's own precedence rather than inventing a new one: an
/// explicit payout env var, then the config file's `account`, then the miner
/// account / `--payout` / `--account` in `GPN_NODE_ARGS`, and finally an
/// authority dev flag (`--alice`, …) which *is* the signing identity on a
/// fleet box. Returns `(ss58, where it came from)`; an unparseable value is
/// skipped so the caller still reports the real keystore problem rather than a
/// confusing half-answer.
fn fleet_payout_account() -> Option<(String, &'static str)> {
    let account_ok = |raw: &str| gpn_agent::firstrun::ss58_of_account(raw.trim()).ok();

    for (var, label) in [
        ("GPN_PAYOUT_ACCOUNT", "GPN_PAYOUT_ACCOUNT"),
        ("GPN_ACCOUNT", "GPN_ACCOUNT"),
        ("GPN_MINER_ACCOUNT", "GPN_MINER_ACCOUNT"),
    ] {
        if let Some(raw) = env_str(var).filter(|s| !s.trim().is_empty()) {
            if let Some(a) = account_ok(&raw) {
                return Some((a, label));
            }
        }
    }

    // The config file the node will actually read (`--config` / GPN_CONFIG, else
    // $GPN_PREFIX/node.toml). A file that fails to parse is ignored here — the
    // node reports that itself with a much better message.
    let cfg_path = env_str("GPN_CONFIG").map(PathBuf::from).or_else(|| {
        let prefix = expand_tilde(&env_str("GPN_PREFIX").unwrap_or_else(|| "~/.gpn".into()));
        let p = PathBuf::from(prefix).join("node.toml");
        p.is_file().then_some(p)
    });
    if let Some(path) = cfg_path {
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(file) = toml::from_str::<FileConfig>(&text) {
                if let Some(raw) = file.account.as_deref() {
                    if let Some(a) = account_ok(raw) {
                        return Some((a, "account in node.toml"));
                    }
                }
            }
        }
    }

    let args = env_str("GPN_NODE_ARGS").unwrap_or_default();
    let toks: Vec<&str> = args.split_whitespace().collect();
    let mut i = 0;
    while i < toks.len() {
        let tok = toks[i];
        let value = if let Some(v) = tok
            .strip_prefix("--payout=")
            .or_else(|| tok.strip_prefix("--account="))
        {
            Some(v.to_string())
        } else if tok == "--payout" || tok == "--account" {
            i += 1;
            toks.get(i).map(|v| v.to_string())
        } else {
            None
        };
        if let Some(v) = value {
            if let Some(a) = account_ok(&v) {
                return Some((a, "--payout/--account in GPN_NODE_ARGS"));
            }
        }
        i += 1;
    }

    // `--alice`, `--bob`, …: the authority's dev URI is the signing identity, so
    // the payout account is its public key. Only used when nothing explicit was
    // configured above.
    for tok in &toks {
        let Some(name) = tok.strip_prefix("--") else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "alice" | "bob" | "charlie" | "dave" | "eve" | "ferdie"
        ) {
            continue;
        }
        let uri = format!("//{}", {
            let mut c = lower.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => continue,
            }
        });
        if let Ok(a) = gpn_agent::firstrun::ss58_of_uri(&uri) {
            return Some((a, "authority flag in GPN_NODE_ARGS"));
        }
    }
    None
}

fn check_node_key() -> Check {
    if let Some(k) = env_str("GPN_NODE_KEY").filter(|s| !s.trim().is_empty()) {
        if k.trim().eq_ignore_ascii_case(SHARED_FLEET_NODE_KEY) {
            return Check::advisory(
                "node-key",
                "GPN_NODE_KEY is the shared fleet key — every box using it advertises the SAME \
                 peer id, so peers cannot tell two boxes apart (deliberate for a single-node \
                 fleet, wrong the moment a second box joins)",
                "gpn-node key generate-node-key --file ~/.gpn/node-key, then set GPN_NODE_KEY_FILE \
                 and unset GPN_NODE_KEY — only if this is not the one designated fleet identity",
            );
        }
        return Check::pass(
            "node-key",
            "inline GPN_NODE_KEY set (not the shared fleet key)",
        );
    }
    let path = env_str("GPN_NODE_KEY_FILE")
        .filter(|s| !s.trim().is_empty())
        .map(|s| PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(|| PathBuf::from(expand_tilde("~/.gpn/node-key")));
    match std::fs::read_to_string(&path) {
        Ok(body) if body.trim().len() >= 32 => {
            if body.trim().eq_ignore_ascii_case(SHARED_FLEET_NODE_KEY) {
                Check::advisory(
                    "node-key",
                    format!(
                        "{} contains the shared fleet key — this box advertises the fleet peer id; \
                         fine for the designated identity, ambiguous as soon as another box joins",
                        path.display()
                    ),
                    "only for a second box: gpn-node key generate-node-key --file ~/.gpn/node-key \
                     (and remove the shared copy)",
                )
            } else {
                Check::pass("node-key", format!("per-machine key at {}", path.display()))
            }
        }
        Ok(_) => Check::fail(
            "node-key",
            format!("{} is empty or too short", path.display()),
            format!("gpn-node key generate-node-key --file \"{}\"", path.display()),
        ),
        Err(_) => Check::fail(
            "node-key",
            format!("no node key at {}", path.display()),
            format!(
                "gpn-node key generate-node-key --file \"{}\"  (then set GPN_NODE_KEY_FILE to that path)",
                path.display()
            ),
        ),
    }
}

/// Ports the node needs. `(port, label, http_probe)`.
const NODE_PORTS: &[(u16, &str)] = &[
    (9944, "rpc"),
    (30333, "p2p"),
    (8093, "heartbeat"),
    (8094, "node-gui"),
    (8099, "dashboard"),
    (8092, "access point"),
];

fn check_ports() -> Vec<Check> {
    // `GPN_DIAGNOSE_PORTS=9944,30333,...` narrows the check (used by the test
    // suite so it never collides with a node that is actually running).
    let ports: Vec<(u16, &str)> = match env_str("GPN_DIAGNOSE_PORTS") {
        Some(raw) => raw
            .split(',')
            .filter_map(|p| p.trim().parse::<u16>().ok())
            .map(|p| (p, "port"))
            .collect(),
        None => NODE_PORTS.to_vec(),
    };
    let rpc_ours = http_contains(
        9944,
        "{\"id\":1,\"jsonrpc\":\"2.0\",\"method\":\"system_localPeerId\",\"params\":[]}",
        "",
    );
    let node_running = rpc_ours || http_contains(8099, "GET / HTTP/1.0\r\n\r\n", "gpn");

    ports
        .iter()
        .map(|(port, label)| {
            if port_free(*port) {
                return Check::pass("port", format!("{port} ({label}) is free"));
            }
            let ours = match *port {
                9944 => rpc_ours,
                8093 => http_contains(8093, "GET /status HTTP/1.0\r\n\r\n", "gflops"),
                8099 => http_contains(8099, "GET / HTTP/1.0\r\n\r\n", "gpn"),
                8092 => http_contains(8092, "GET /health HTTP/1.0\r\n\r\n", "\"status\":\"ok\""),
                // No HTTP identity on the p2p / node-gui port: if our node is
                // already up, these are ours by definition.
                _ => node_running,
            };
            if ours {
                Check::pass("port", format!("{port} ({label}) held by the running GPN node"))
            } else {
                Check::advisory(
                    "port",
                    format!("{port} ({label}) is held by another process"),
                    format!(
                        "stop the other program, or set GPN_RPC_PORT / GPN_LISTEN / GPN_GUI_LISTEN away from {port}"
                    ),
                )
            }
        })
        .collect()
}

fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("0.0.0.0", port)).is_ok()
}

/// One tiny HTTP request to a loopback port; true when any response contains
/// `needle` (case-insensitive). Used only for "is this our node?" ownership.
fn http_contains(port: u16, request: &str, needle: &str) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(800)));
    let _ = s.set_write_timeout(Some(std::time::Duration::from_millis(800)));
    if s.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 4096];
    let mut total = Vec::new();
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        total.extend_from_slice(&buf[..n]);
        if total.len() > 16 * 1024 {
            break;
        }
    }
    let body = String::from_utf8_lossy(&total).to_ascii_lowercase();
    body.contains(&needle.to_ascii_lowercase())
}

fn check_chain(base: &Path, chain: &str) -> Check {
    let spec_path = if chain.trim().to_ascii_lowercase().ends_with(".json") {
        Some(PathBuf::from(expand_tilde(chain.trim())))
    } else if base.join(gpn_agent::firstrun::DEFAULT_SPEC_FILE).is_file() {
        Some(base.join(gpn_agent::firstrun::DEFAULT_SPEC_FILE))
    } else {
        None
    };
    let Some(path) = spec_path else {
        // No downloaded spec: the binary carries the built-in spec, whose
        // genesis is compiled in. That is a valid, verified identity.
        return Check::pass(
            "chain-spec",
            format!(
                "built-in `{chain}` spec (pinned genesis {})",
                &gpn_agent::chainspec::EXPECTED_GENESIS_HASH[..18]
            ),
        );
    };
    let Ok(body) = std::fs::read_to_string(&path) else {
        return Check::fail(
            "chain-spec",
            format!("cannot read {}", path.display()),
            "delete it and re-run `gpn_node` (it re-fetches the verified spec), or set GPN_CHAIN=testnet",
        );
    };
    match gpn_agent::chainspec::verify_genesis(&body) {
        Ok(_) => Check::pass(
            "chain-spec",
            format!("{} matches the pinned GPN genesis", path.display()),
        ),
        Err(e) => Check::fail(
            "chain-spec",
            e,
            "delete the spec file and re-run `gpn_node` to fetch the verified one; never hand-edit genesis",
        ),
    }
}

fn check_disk(base: &Path) -> Check {
    // `GPN_DISK_MIN_PERCENT` lets a box with a deliberately small volume set
    // its own floor (and lets the test suite be hermetic on a full CI disk).
    let min: u64 = env_str("GPN_DISK_MIN_PERCENT")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(10);
    // `df` fails on a path that does not exist yet (a fresh install). Probe the
    // nearest existing ancestor instead: it is the same filesystem.
    let mut probe = base;
    while !probe.exists() {
        match probe.parent() {
            Some(p) => probe = p,
            None => break,
        }
    }
    let space = gpn_agent::disk::disk_space(&probe.to_string_lossy());
    match space.free_percent() {
        Some(p) if p >= min => Check::pass(
            "disk",
            format!(
                "{}% free ({} MiB of {} MiB; floor {}%)",
                p, space.free_mb, space.total_mb, min
            ),
        ),
        Some(p) => Check::fail(
            "disk",
            format!(
                "only {p}% free ({} MiB) — below the {min}% floor; writes will start failing",
                space.free_mb
            ),
            "free space (chain DB + models live here), or lower GPN_DISK_MIN_PERCENT if this volume is intentionally small; `gpn-node purge-chain` only if you accept a re-sync",
        ),
        None => Check::pass("disk", "free space could not be probed on this OS (skipped)"),
    }
}

/// Testable core of [`resolve_effective_base`].
///
/// Row 382: the legacy OS-default DB is never returned. A configured base path
/// wins unconditionally (with a note that the legacy dir is being ignored); an
/// unconfigured start still resolves to the pinned default here — the loud
/// refusal happens in `Config::load` via [`legacy_db_conflict`], so read-only
/// commands (`--diagnose`, `--referral`) keep working.
fn resolve_effective_base_with(explicit: Option<PathBuf>, legacy: Option<PathBuf>) -> PathBuf {
    let configured = explicit.is_some();
    let pinned = explicit.unwrap_or_else(default_base_path);
    if let Some(legacy) = legacy {
        if legacy != pinned && db_exists_at(&legacy) {
            if configured {
                asciieprintln!(
                    "[gpn_node] ignoring the legacy OS-default node DB at {} — the configured \
                     base path {} is authoritative; move the legacy directory aside to reclaim it",
                    legacy.display(),
                    pinned.display()
                );
            } else {
                asciieprintln!(
                    "[gpn_node] found a legacy OS-default node DB at {} — it is NOT used unless \
                     GPN_BASE_PATH names it explicitly (row 382)",
                    legacy.display()
                );
            }
        }
    }
    pinned
}

/// What pruning flags (if any) gpn_node should append for the node child.
#[derive(Debug, PartialEq, Eq)]
enum PruningPlan {
    /// Fresh DB → request archive (+ write the marker).
    Archive,
    /// Existing DB with our marker → request archive (safe: we created it).
    ArchiveKeep,
    /// Existing legacy/unknown DB → request NO pruning flags (fall back to the
    /// node's compiled defaults / the DB's stored mode) so it can never
    /// hard-fail with `Incompatible pruning modes`.
    LeaveAlone,
    /// Operator set pruning explicitly (GPN_NODE_ARGS / node_args) → don't touch.
    Explicit,
}

/// Decide the pruning plan WITHOUT side effects (unit-testable).
fn pruning_plan(node_args: &[String], base: &Path) -> PruningPlan {
    if has_flag(node_args, "--state-pruning")
        || has_flag(node_args, "--blocks-pruning")
        || has_flag(node_args, "--pruning")
    {
        return PruningPlan::Explicit;
    }
    if db_exists_at(base) {
        if has_archive_marker(base) {
            PruningPlan::ArchiveKeep
        } else {
            PruningPlan::LeaveAlone
        }
    } else {
        PruningPlan::Archive
    }
}

/// Does the node-args list already contain this flag (exact or `flag=`)?
fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter()
        .any(|a| a == flag || a.starts_with(&format!("{flag}=")))
}

/// Expand a leading `~` to `$HOME`.
fn expand_tilde(p: &str) -> String {
    gpn_agent::firstrun::expand_tilde(p)
}

impl Config {
    fn load() -> Result<Config, String> {
        let argv: Vec<String> = std::env::args().collect();
        // --config <path>
        let cfg_path = argv
            .iter()
            .position(|a| a == "--config")
            .and_then(|i| argv.get(i + 1).cloned())
            .or_else(|| env_str("GPN_CONFIG"));

        let (file, config_path) = match &cfg_path {
            Some(p) => {
                let p = expand_tilde(p);
                let text = std::fs::read_to_string(&p)
                    .map_err(|e| format!("cannot read config '{p}': {e}"))?;
                let parsed = toml::from_str::<FileConfig>(&text)
                    .map_err(|e| format!("invalid config '{p}': {e}"))?;
                (parsed, Some(PathBuf::from(p)))
            }
            None => {
                // Default locations: $GPN_PREFIX/node.toml then ./gpn-node.toml.
                let prefix =
                    expand_tilde(&env_str("GPN_PREFIX").unwrap_or_else(|| "~/.gpn".into()));
                let candidates = [format!("{prefix}/node.toml"), "gpn-node.toml".to_string()];
                match candidates.iter().find(|p| std::path::Path::new(p).exists()) {
                    Some(p) => {
                        let text = std::fs::read_to_string(p)
                            .map_err(|e| format!("cannot read config '{p}': {e}"))?;
                        let parsed = toml::from_str::<FileConfig>(&text)
                            .map_err(|e| format!("invalid config '{p}': {e}"))?;
                        (parsed, Some(PathBuf::from(p)))
                    }
                    None => (FileConfig::default(), None),
                }
            }
        };

        // bin dir: env GPN_BIN > file > dir of this exe > $HOME/.local/bin
        let bin_dir = env_str("GPN_BIN")
            .or(file.bin_dir.clone())
            .map(|s| PathBuf::from(expand_tilde(&s)))
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
            })
            .unwrap_or_else(|| PathBuf::from(expand_tilde("~/.local/bin")));

        let endpoint = env_str("GPN_ENDPOINT")
            .or(file.endpoint.clone())
            .unwrap_or_else(|| "ws://127.0.0.1:9944".to_string());
        let rpc_port = env_u16("GPN_RPC_PORT").or(file.rpc_port).unwrap_or(9944);

        // ── 1. Base path: explicit → config → OS default (created) ─────────
        // `~/.gpn/node` (Unix) / `C:\gpn\data` (Windows) holds the chain DB
        // AND the wallet — the one directory that makes a second run
        // zero-config. It is created here, before anything needs it.
        let explicit_base = env_str("GPN_BASE_PATH")
            .or(file.base_path.clone())
            .map(|s| PathBuf::from(expand_tilde(&s)));
        let base_is_default = explicit_base.is_none();
        // Row 382: never silently start on a legacy OS-default DB. If nothing
        // is configured and that is the only chain on the box, stop here with
        // the exact two ways forward.
        if let Some((legacy, pinned)) = legacy_db_conflict(&explicit_base, os_default_node_dir()) {
            return Err(format!(
                "refusing to start: the only node DB on this machine is the legacy OS-default one \
                 at {}\n\
                 no base path is configured, so starting would silently pick an old chain (row 382).\n\
                 choose explicitly, then start again:\n\
                 \x20 set GPN_BASE_PATH={}   (keep using the legacy chain)\n\
                 \x20 set GPN_BASE_PATH={}   (use the standard data dir)\n\
                 or move the legacy directory aside if it is stale.",
                legacy.display(),
                legacy.display(),
                pinned.display()
            ));
        }
        let base_path = resolve_effective_base(explicit_base);
        std::fs::create_dir_all(&base_path)
            .map_err(|e| format!("cannot create base path {}: {e}", base_path.display()))?;
        asciiprintln!(
            "[gpn_node] base path: {} ({} — this is the directory the node uses; database + wallet)",
            base_path.display(),
            if base_is_default {
                "default"
            } else {
                "configured"
            }
        );

        // ── 2. Chain spec: explicit → <base>/testnet-spec.json → auto-fetch ─
        // A first run with no GPN_CHAIN downloads the canonical spec from the
        // public access point and pins it in the base dir (no prompt).
        let chain = gpn_agent::firstrun::resolve_chain(
            env_str("GPN_CHAIN").or(file.chain.clone()),
            &base_path,
        )
        .chain;

        // ── 3. Signer: env → config signer → keystore env/config → default
        //       keystore → first-run wizard (or a clear non-TTY refusal). ────
        let keystore_path = gpn_agent::firstrun::default_keystore_path(&base_path);
        let configured_keystore = env_str("GPN_SIGNER_FILE")
            .or(file.signer_file.clone())
            .map(|s| PathBuf::from(expand_tilde(&s)));
        let local_keystore = configured_keystore
            .clone()
            .or_else(|| keystore_path.is_file().then(|| keystore_path.clone()));
        let signer_from_env = env_str("GPN_SIGNER");
        let signer = if let Some(uri) = signer_from_env.clone().or(file.signer.clone()) {
            // An explicit signer is an operator/fleet override (queue #96). It is
            // legitimate — a fleet install passes `--signer-uri <seed>` — but it
            // must be visible: the local keystore is then NOT what signs.
            if let Some(p) = local_keystore.as_ref().filter(|p| p.is_file()) {
                asciiprintln!(
                    "[gpn_node] GPN_SIGNER is set ({}) — it OVERRIDES the local keystore {} \
                     (that keystore will not sign and is not paid)",
                    if signer_from_env.is_some() {
                        "environment"
                    } else {
                        "config file"
                    },
                    p.display()
                );
            }
            uri
        } else if let Some(path) = local_keystore.clone() {
            gpn_agent::firstrun::secret_from_keystore(&path)?
        } else if chain == "dev" || chain == "local" || chain.is_empty() {
            // Dev chains are throwaway: the well-known dev key is the default
            // (and the wizard is never triggered for them).
            "//Alice".to_string()
        } else {
            let is_tty = std::io::stdin().is_terminal();
            gpn_agent::firstrun::ensure_interactive(is_tty)?;
            asciiprintln!(
                "[gpn_node] no wallet configured — starting the one-time wallet setup \
                 (stores {}; owner-only)",
                keystore_path.display()
            );
            let mut stdin = std::io::stdin().lock();
            let mut stdout = std::io::stdout();
            gpn_agent::firstrun::wallet_wizard(&mut stdin, &mut stdout, &keystore_path)?.mnemonic
        };

        // Payout account: derived from the wallet when not set explicitly, so
        // earnings can never be sent to a default/placeholder address.
        let mut account = env_str("GPN_ACCOUNT")
            .or(file.account.clone())
            .unwrap_or_default();
        if account.is_empty() {
            // Queue #65: a testnet box signs with a dev URI (`//Bob`), which
            // `ss58_of` rejects by design — that left `account` empty, so the
            // heartbeat was started without `--address` and could not read the
            // on-chain attestation (it advertised gflops 0 forever). Accept URI
            // forms here; this only *names* the configured account.
            if let Ok(addr) = gpn_agent::firstrun::ss58_of_uri(&signer) {
                account = addr;
            }
        }

        // ── 4. Zero-config second run: write the config file once. ──────────
        // Only when no config file existed (never overwrite an operator's
        // file) and never at a `--config` path we were told to read.
        if config_path.is_none() {
            let prefix = expand_tilde(&env_str("GPN_PREFIX").unwrap_or_else(|| "~/.gpn".into()));
            let target = PathBuf::from(prefix).join("node.toml");
            let body = gpn_agent::firstrun::config_toml(
                &base_path,
                &chain,
                keystore_path.is_file().then_some(keystore_path.as_path()),
            );
            match gpn_agent::firstrun::write_config_if_missing(&target, &body) {
                Ok(true) => asciiprintln!(
                    "[gpn_node] config written: {} (second run is zero-config)",
                    target.display()
                ),
                Ok(false) => {}
                Err(e) => asciieprintln!("[gpn_node] ! could not write config: {e}"),
            }
        }

        Ok(Config {
            chain,
            signer,
            account,
            endpoint,
            base_path,
            rpc_port,
            node_key: env_str("GPN_NODE_KEY").or(file.node_key),
            node_key_file: env_str("GPN_NODE_KEY_FILE").or(file.node_key_file),
            bootnodes: env_str("GPN_BOOTNODES")
                .map(|s| split_list(&s))
                .or(file.bootnodes)
                .unwrap_or_default(),
            reserved_peers: env_str("GPN_RESERVED_PEERS")
                .map(|s| split_list(&s))
                .or(file.reserved_peers)
                .unwrap_or_default(),
            bootnodes_url: env_str("GPN_BOOTNODES_URL")
                .or_else(|| env_str("GPN_SEEDS_URL"))
                .map(|s| split_list(&s))
                .or(file.bootnodes_url)
                .unwrap_or_default(),
            public_addr: env_str("GPN_PUBLIC_ADDR").or(file.public_addr),
            author: env_str("GPN_AUTHOR").or(file.author),
            node_args: env_str("GPN_NODE_ARGS")
                .map(|s| split_list(&s))
                .or(file.node_args)
                .unwrap_or_default(),
            provider_endpoint: env_str("GPN_PROVIDER_ENDPOINT").or(file.provider_endpoint),
            assign_token: env_str("GPN_ASSIGN_TOKEN")
                .or(file.assign_token)
                .unwrap_or_default(),
            ollama: env_str("GPN_OLLAMA")
                .or(file.ollama)
                .unwrap_or_else(|| "http://127.0.0.1:11434".into()),
            listen: env_str("GPN_LISTEN")
                .or(file.listen)
                .unwrap_or_else(|| "0.0.0.0:8093".into()),
            gflops: env_u64("GPN_GFLOPS").or(file.gflops).unwrap_or(0),
            capacity: env_u64("GPN_CAPACITY").or(file.capacity).unwrap_or(1),
            poll_ms: env_u64("GPN_POLL_MS").or(file.poll_ms).unwrap_or(300),
            // ── Optional providers: ON by design, opt OUT per capability ──────
            // A GPN node serves EVERY job type by default. The GPU still runs
            // only ONE job at a time (mutual exclusion ≠ a limit on job types).
            // A constrained box can disable a capability with `GPN_*=0` (env)
            // or `<capability> = false` (config file).
            diffusion: env_bool("GPN_DIFFUSION").or(file.diffusion).unwrap_or(true),
            diffusion_poll_ms: env_u64("GPN_DIFFUSION_POLL_MS")
                .or(file.diffusion_poll_ms)
                .unwrap_or(2000),
            // Speech is OFF by default even though every other optional provider
            // is on: the capability means "this box has a working TTS engine",
            // and advertising it without one would route clips to a box that
            // can only refund them (item #202, owner decision: billed on actual
            // output). `GPN_AUDIO=1` once the engine is installed.
            audio: env_bool("GPN_AUDIO").or(file.audio).unwrap_or(false),
            ml: env_bool("GPN_ML").or(file.ml).unwrap_or(true),
            ml_poll_ms: env_u64("GPN_ML_POLL_MS")
                .or(file.ml_poll_ms)
                .unwrap_or(2000),
            finetune: env_bool("GPN_FINETUNE").or(file.finetune).unwrap_or(true),
            finetune_poll_ms: env_u64("GPN_FINETUNE_POLL_MS")
                .or(file.finetune_poll_ms)
                .unwrap_or(4000),
            // Row 450: every node is an access point, on by default.
            ap: env_bool("GPN_AP").or(file.ap).unwrap_or(true),
            ap_listen: env_str("GPN_AP_LISTEN")
                .or(file.ap_listen)
                .unwrap_or_default(),
            bin_dir,
            status_secs: env_u64("GPN_STATUS_SECS")
                .or(file.status_secs)
                .unwrap_or(15),
            // ── Local dashboard (ON unless explicitly disabled) ─────────────
            // 2026-11-10 (owner): the dashboard is the only place a node's state
            // is visible -- the console just scrolls. Opt-in meant a restart from
            // a context that forgot GPN_GUI=1 silently produced a node with no
            // panel, which reads as "the node is broken" (box 1, 2026-11-10).
            // It binds loopback only, so defaulting it on exposes nothing.
            //   GPN_GUI=0 / --no-gui  → off
            //   GPN_GUI=1 / --gui     → on (explicit, wins over config)
            gui: match env_bool("GPN_GUI") {
                Some(v) => v,
                None if argv.iter().any(|a| a == "--no-gui") => false,
                None if argv.iter().any(|a| a == "--gui") => true,
                None => file.gui.unwrap_or(true),
            },
            gui_listen: env_str("GPN_GUI_LISTEN")
                .or_else(|| flag_value(&argv, "--gui-listen"))
                .or(file.gui_listen)
                .unwrap_or_else(|| gpn_agent::gui::DEFAULT_LISTEN.to_string()),
            force_idle: env_bool("GPN_IDLE_FORCE").unwrap_or(false)
                || argv.iter().any(|a| a == "--force-idle")
                || file.force_idle.unwrap_or(false),
            autostart: env_bool("GPN_AUTOSTART")
                .or(file.autostart)
                .unwrap_or(false),
            // ── Updates: ON by default (opt out with GPN_AUTO_UPDATE=0). ──────
            auto_update: match env_str("GPN_AUTO_UPDATE") {
                Some(v) => update::auto_update_enabled(Some(&v)),
                None => file.auto_update.unwrap_or(true),
            },
            update_url: env_str("GPN_UPDATE_URL")
                .or(file.update_url)
                .unwrap_or_else(|| update::MANIFEST_URL.to_string()),
            update_check_hours: env_u64("GPN_UPDATE_CHECK_HOURS")
                .or(file.update_check_hours)
                // #161: one constant, not a second literal — this is what makes
                // `update::DEFAULT_CHECK_HOURS` a live value instead of a
                // latent default nothing reads (2026-11-18).
                .unwrap_or(update::DEFAULT_CHECK_HOURS),
            update_spread_secs: env_u64("GPN_UPDATE_SPREAD_SECS")
                .or(file.update_spread_secs)
                .unwrap_or(update::DEFAULT_SPREAD_SECS),
            update_restart: env_bool("GPN_UPDATE_RESTART")
                .or(file.update_restart)
                .unwrap_or(true),
            update_check: env_bool("GPN_UPDATE_CHECK")
                .or(file.update_check)
                .unwrap_or(true),
            // ── Canary rollout (row 275) ───────────────────────────────────
            // Off by default: exactly ONE node in the fleet sets this. A node
            // that is a canary skips the install spread and is never gated by
            // a proof it is supposed to produce; every other node HOLDS on the
            // old version until the canary's success is published.
            canary: update::canary_mode(env_str("GPN_CANARY").as_deref())
                || file.canary.unwrap_or(false),
            canary_url: env_str("GPN_CANARY_URL")
                .or(file.canary_url)
                .unwrap_or_else(|| update::CANARY_STATE_URL.to_string()),
            min_version_enforce: env_bool("GPN_MIN_VERSION_ENFORCE")
                .or(file.min_version_enforce)
                .unwrap_or(true),
            standby: false,
            config_path,
        })
    }

    /// Resolve a child binary by name: prefer `<bin_dir>/<name>`, else `$PATH`.
    fn resolve(&self, name: &str) -> String {
        let p = self.bin_dir.join(name);
        if p.exists() {
            p.to_string_lossy().into_owned()
        } else {
            name.to_string()
        }
    }

    /// Where updater bookkeeping lives (staged marker, cached cutoff).
    ///
    /// Row 348: this used to be `base_path.join("update")` alone, so the
    /// supervisor and `gpn_update` could read different directories (measured:
    /// supervisor on `~/.gpn/node/update` at 0.3.26 while the timer-written
    /// `~/.gpn/update` was 0.3.91). One resolver now answers for both, honouring
    /// `GPN_UPDATE_DIR` and preferring the newest real install.
    fn update_dir(&self) -> PathBuf {
        self.update_layout().state_dir
    }

    /// The resolved update layout (row 348), for the startup line and tests.
    fn update_layout(&self) -> update::UpdateLayout {
        let exe = std::env::current_exe().ok();
        let mut env = update::LayoutEnv::default();
        let mut input = update::UpdateLayoutInput {
            exe: exe.as_deref(),
            base_path: Some(&self.base_path),
            ..Default::default()
        };
        update::update_layout_from_env(&mut input, &mut env);
        update::update_dir_for(&input)
    }

    /// A stable, non-secret identity for the fleet-spread schedule.
    ///
    /// The payout account is the natural choice: every node has its own, it
    /// survives restarts and upgrades, and it is already public. A node with no
    /// account yet (dev chain, or before the wallet exists) falls back to its
    /// base path, which is unique per box. The signer is deliberately NOT used:
    /// it can be a secret URI, and a hash of a secret is still a secret-derived
    /// value we have no reason to compute.
    fn update_identity(&self) -> String {
        let account = self.account.trim();
        if !account.is_empty() {
            format!("account:{account}")
        } else {
            format!("path:{}", self.base_path.display())
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// A supervised child
// ─────────────────────────────────────────────────────────────────────────────

/// One child process to supervise: a label, a log prefix, and a builder that
/// produces a fresh `Command` (called again on every restart).
struct ChildSpec {
    label: &'static str,
    prefix: &'static str,
    argv: Vec<String>,
    envs: Vec<(String, String)>,
    /// For the chain node only: the base path whose pruning mode must be read
    /// **at every spawn**, not once at startup.
    ///
    /// Substrate locks the pruning mode into the DB at creation. A self-heal
    /// replaces that DB, so the mode that was right at 09:00 can be the mode that
    /// crash-loops at 09:05 (box 1, 2026-11-13: startup planned `archive`, the
    /// heal imported a 256-constrained snapshot, and the next respawn asked for
    /// archive forever). Recomputing per spawn is what makes a heal survivable.
    prune_base: Option<PathBuf>,
    /// The operator passed explicit pruning flags (`node_args`): never touch them.
    explicit_pruning: bool,
    /// What this child's own output has taught us about the DB it opens.
    ///
    /// Substrate locks the pruning mode into the DB at creation and a start that
    /// asks for a different one dies at once (`Incompatible pruning modes`).
    /// `pruning_plan` decides from what the *directory* looks like — marker,
    /// `chains/*/db` — and a marker left behind by a heal or by an imported
    /// snapshot can disagree with the DB (box 2, 2026-11-28: marker says
    /// archive, DB stores 256 → the supervisor respawned the same wrong flags
    /// forever). So the child's own error is the authority: the stored mode is
    /// parsed out of it and the next spawn asks for exactly that.
    prune_learn: Option<Arc<PruneLearning>>,
}

/// What a failed start taught us about the pruning mode stored in the DB.
#[derive(Default)]
struct PruneLearning {
    /// The mode the DB reported, once a start failed naming it.
    stored: Mutex<Option<String>>,
    /// So the learn line is logged once, not once per stderr line.
    announced: AtomicBool,
}

impl PruneLearning {
    /// Feed one line of the node child's output. Returns true if it taught us.
    fn observe(&self, line: &str) -> bool {
        if !line
            .to_ascii_lowercase()
            .contains("incompatible pruning modes")
        {
            return false;
        }
        let Some(mode) = update::parse_stored_pruning(line) else {
            return false;
        };
        *self.stored.lock().unwrap() = Some(mode.clone());
        if !self.announced.swap(true, Ordering::SeqCst) {
            log_event(
                "node",
                &format!(
                    "the database reported `Incompatible pruning modes`: it stores `{mode}` — \
                     the next start asks for `--state-pruning {mode} --blocks-pruning {mode}`"
                ),
            );
        }
        true
    }

    /// The learned mode, or `None` before the first mismatch.
    fn mode(&self) -> Option<String> {
        self.stored.lock().unwrap().clone()
    }
}

/// Live status for one labeled child, shared with the status printer.
#[derive(Default, Clone)]
struct ChildStatus {
    up: bool,
    pid: u32,
    restarts: u64,
    /// Exit code of the most recent crash, if it exited with one. Used to
    /// surface a distinct `down(not dialable)` state (node exit code 78).
    last_exit: Option<i32>,
}

type Shared = Arc<Mutex<BTreeMap<&'static str, ChildStatus>>>;

fn set_status(shared: &Shared, label: &'static str, up: bool, pid: u32) {
    let mut m = shared.lock().unwrap();
    let e = m.entry(label).or_default();
    e.up = up;
    e.pid = pid;
    if up {
        // A fresh (or restarted) child starts with a clean slate.
        e.last_exit = None;
    } else {
        e.restarts += 1;
    }
}

/// Record the exit code of a crashed child (drives `down(not dialable)`).
fn set_exit_code(shared: &Shared, label: &'static str, code: Option<i32>) {
    let mut m = shared.lock().unwrap();
    if let Some(e) = m.get_mut(label) {
        e.last_exit = code;
    }
}

/// Exit code the node uses when the dialability gate fails (`EXIT_NOT_DIALABLE`,
/// sysexits `EX_CONFIG`). Keep in sync with `gpn-node`'s
/// `dialability::EXIT_NOT_DIALABLE`.
const NODE_EXIT_NOT_DIALABLE: i32 = 78;

// ─────────────────────────────────────────────────────────────────────────────
// Console lifetime
// ─────────────────────────────────────────────────────────────────────────────
//
// 2026-11-04, box 1: the installer started the node with
// `Start-Process -WindowStyle Hidden`, so the node inherited the installer's
// console. When that window closed, Windows delivered `CTRL_CLOSE_EVENT` to
// every process attached to it and the supervisor and both children died with
// `0xC000013A` — after 35 minutes of successful mining (`best: #247120`).
//
// The real fix is to start console-less (see `install.ps1`'s
// `Start-NodeDetached`). These handlers are the belt-and-braces half: if a node
// still ends up attached to a console, it should say so and, where the OS still
// allows it, keep running.

/// What a `CTRL_SHUTDOWN_EVENT` actually means (#234).
///
/// Windows delivers this one control event for two unrelated situations: the
/// machine is really going down, and the console this process is attached to was
/// destroyed under it. Our own update stop (`taskkill /T /F` on the whole tree,
/// #206) does the second one — so a perfectly healthy box that was updating was
/// diagnosed as "the machine is shutting down", which is what misled the
/// diagnosis of the 5th machine on 2026-11-21.
///
/// The OS answers the question itself: `GetSystemMetrics(SM_SHUTTINGDOWN)` is
/// non-zero only while a session is actually ending. No heuristics, no guessing
/// from our own stop having run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownMeaning {
    /// The OS says the session is ending. Nothing to fix.
    MachineShutdown,
    /// The console was torn down under us while the OS was *not* shutting down.
    ConsoleTeardown,
}

/// Classify a `CTRL_SHUTDOWN_EVENT` from `GetSystemMetrics(SM_SHUTTINGDOWN)`.
///
/// Kept free of `cfg(windows)` so the rule is testable on every platform: the
/// handler is Windows-only, the decision is not.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn classify_shutdown_event(sm_shuttingdown: i32) -> ShutdownMeaning {
    if sm_shuttingdown != 0 {
        ShutdownMeaning::MachineShutdown
    } else {
        ShutdownMeaning::ConsoleTeardown
    }
}

/// Windows: install a handler for console control events.
///
/// - `CTRL_CLOSE_EVENT` (window closed) and `CTRL_LOGOFF_EVENT` (user logged
///   off): log, record a `console-closed` reason in `last-exit.json` (so the
///   launcher can explain the stop even if Windows terminates us anyway), and
///   return TRUE.
/// - `CTRL_SHUTDOWN_EVENT`: ask the OS which event this is (#234).
///   `SM_SHUTTINGDOWN != 0` means the machine is going down — log it and return
///   TRUE (Windows terminates a process for this event regardless; TRUE only
///   stops further handlers and lets the shutdown proceed promptly).
///   `SM_SHUTTINGDOWN == 0` means the machine is *not* shutting down and the
///   console was destroyed under us — record `console-teardown` in
///   `last-exit.json` and say so, instead of printing a shutdown message that
///   misleads every future diagnosis.
/// - Everything else (`CTRL_C_EVENT`, `CTRL_BREAK_EVENT`) is left to the normal
///   path: Ctrl-C must still stop the node gracefully.
#[cfg(windows)]
fn install_console_control_handler() {
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

    unsafe extern "system" fn handler(event: u32) -> i32 {
        match event {
            CTRL_CLOSE_EVENT => {
                record_console_close("the console this node was started from was closed");
                asciiprintln!(
                    "[supervisor] CTRL_CLOSE_EVENT: this node was attached to a console that is \
                     closing. Start it detached (install.ps1 does) or as a scheduled task."
                );
                1
            }
            CTRL_LOGOFF_EVENT => {
                asciiprintln!("[supervisor] CTRL_LOGOFF_EVENT ignored - the node keeps running");
                1
            }
            CTRL_SHUTDOWN_EVENT => {
                // SAFETY: GetSystemMetrics is a side-effect-free query.
                let gate = unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) };
                match classify_shutdown_event(gate) {
                    ShutdownMeaning::MachineShutdown => {
                        record_shutdown_meaning(
                            exit_report::ExitKind::SYSTEM_SHUTDOWN,
                            &format!("the machine is shutting down (SM_SHUTTINGDOWN={gate})"),
                        );
                        asciiprintln!(
                            "[supervisor] CTRL_SHUTDOWN_EVENT: the machine is shutting down \
                             (SM_SHUTTINGDOWN={gate}) - allowing termination"
                        );
                    }
                    ShutdownMeaning::ConsoleTeardown => {
                        record_shutdown_meaning(
                            exit_report::ExitKind::CONSOLE_TEARDOWN,
                            &format!(
                                "{} (SM_SHUTTINGDOWN={gate}); the usual cause is our own update \
                                 stop tearing down the console tree",
                                exit_report::CONSOLE_TEARDOWN_DETAIL
                            ),
                        );
                        asciiprintln!(
                            "[supervisor] CTRL_SHUTDOWN_EVENT: this is a CONSOLE TEARDOWN, not a \
                             machine shutdown (SM_SHUTTINGDOWN={gate}) - the console this node was \
                             attached to was destroyed, most likely by our own update stop"
                        );
                    }
                }
                1
            }
            _ => 0,
        }
    }

    // SAFETY: the handler has 'static lifetime and only touches our own state.
    let ok = unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
    if ok == 0 {
        asciieprintln!(
            "[supervisor] warning: could not install the console-control handler; a closed \
             window may stop this node - start it detached"
        );
    }
}

/// #234 — leave both the distinction and its cause in `last-exit.json` while the
/// handler still has its few seconds.
#[cfg(windows)]
fn record_shutdown_meaning(kind: exit_report::ExitKind, detail: &str) {
    let r = exit_report::new_report(kind, detail, exit_report::default_fix(kind));
    let _ = exit_report::record_at(&exit_report::default_path(), &r);
}

/// Leave a reason while the console-close handler still has its few seconds.
#[cfg(windows)]
fn record_console_close(detail: &str) {
    let r = exit_report::new_report(
        ExitKind::CONSOLE_CLOSED,
        detail,
        exit_report::CONSOLE_CLOSED_REMEDIATION,
    );
    let _ = exit_report::record_at(&exit_report::default_path(), &r);
}

/// Nothing to do off Windows: SIGHUP is handled in `wait_for_signal`.
#[cfg(not(windows))]
fn install_console_control_handler() {}

// ─────────────────────────────────────────────────────────────────────────────
// Windows: a supervisor that is killed must not leave its children behind
// ─────────────────────────────────────────────────────────────────────────────
//
// Row 291, measured on box 1 2026-11-27 00:35 PT: `schtasks /End /Run /TN
// GPN-Node` terminated the task tree (wscript -> cmd -> gpn_node.exe), but the
// five provider children survived. They kept `C:\gpn\node.log` open, so the new
// worker died on its `>> node.log` redirect with "The process cannot access the
// file because it is being used by another process", and nothing reported a
// failure: hidden-launch.vbs exited 0, Task Scheduler logged LastTaskResult 0.
//
// The ordered-shutdown path (SIGTERM -> wait -> SIGKILL) cannot help here: a
// killed process runs no code. The OS has to do it, and it can — a job object
// with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` kills every member when the last
// handle to the job closes, which is exactly when this process dies, however it
// dies. Children inherit membership because `std::process::Command` does not set
// `CREATE_BREAKAWAY_FROM_JOB`.

/// Windows: put this process (and therefore every child it spawns) into a job
/// object that dies with it. Keeping the returned value alive for the lifetime
/// of `main` is what holds the handle open; dropping it early would kill the
/// children.
///
/// Failure is reported and survivable: a machine where the job cannot be
/// created still runs the node, it just does not get the orphan guarantee.
#[cfg(windows)]
fn attach_kill_on_close_job() -> Option<SupervisorJob> {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: all four calls are given valid, owned handles and a correctly
    // sized struct; no pointer outlives this function.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            log_event(
                "node",
                "could not create the supervisor job object - provider children will NOT be \
                 killed if this process is killed",
            );
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *mut std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set == 0 {
            log_event(
                "node",
                "could not set KILL_ON_JOB_CLOSE on the supervisor job - provider children will \
                 NOT be killed if this process is killed",
            );
            return None;
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            // Windows 8+ supports nested jobs, so this normally succeeds even
            // when a task or the installer already put us in a job. Say so when
            // it does not, rather than pretending the guarantee holds.
            log_event(
                "node",
                "could not put this supervisor into its own job - provider children will NOT be \
                 killed if this process is killed",
            );
            return None;
        }
        Some(SupervisorJob(job))
    }
}

/// Owns the job handle. Dropping it closes the handle, which (with
/// KILL_ON_JOB_CLOSE) terminates every member — so this is dropped only when
/// `main` returns, i.e. on a deliberate exit.
#[cfg(windows)]
struct SupervisorJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SupervisorJob {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateJobObjectW and is closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Off Windows there is nothing to attach: children are killed by the normal
/// signal path, and `PR_SET_PDEATHSIG` is not equivalent (it is per-child and
/// does not survive an `exec`).
#[cfg(not(windows))]
fn attach_kill_on_close_job() -> Option<SupervisorJob> {
    None
}

#[cfg(not(windows))]
struct SupervisorJob;

/// `--job-selftest`: prove the orphan guarantee on the machine it matters on,
/// without touching the chain, the wallet, the ports or the installed node.
///
/// Starts a harmless long-lived child (`ping` for a minute), prints its pid,
/// then exits immediately via `std::process::exit` — i.e. exactly like a killed
/// supervisor: no shutdown code runs. The caller then checks that the child is
/// gone. Exit 0 = the mechanism that was installed (see the printed line).
fn run_job_selftest() -> i32 {
    let job = attach_kill_on_close_job();
    asciiprintln!(
        "job-selftest: kill-on-close job {}",
        if job.is_some() {
            "attached"
        } else {
            "NOT attached"
        }
    );
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/c", "ping", "-n", "60", "127.0.0.1"]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sleep");
        c.arg("60");
        c
    };
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            asciiprintln!("job-selftest: could not start the probe child: {e}");
            return 2;
        }
    };
    asciiprintln!("job-selftest: child pid {}", child.id());
    // Keep both alive and exit WITHOUT running any destructor or child cleanup:
    // `std::process::exit` skips Drop, so whatever happens to the child next is
    // the OS's doing (job-object close), not ours.
    let _keep_job = job;
    let _keep_child = child;
    std::process::exit(0);
}

/// Send SIGTERM on Unix (taskkill on Windows) so the child can shut down cleanly.
fn send_term(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Collapse runs of the *same* consecutive line into one line plus a count.
///
/// A crash loop repeats one line thousands of times a second (box 2, 2026-11-28:
/// 342 MB in 7 minutes, almost all of it one `claim pass skipped` line). The
/// first occurrence is printed as-is; when the run ends, one line says how many
/// more times it repeated. Pure state machine so it is testable without a pipe.
#[derive(Default)]
struct RepeatCollapser {
    last: Option<String>,
    repeats: u64,
}

impl RepeatCollapser {
    /// Feed one line; push what should actually be printed into `out`.
    fn feed(&mut self, line: &str, out: &mut Vec<String>) {
        if self.last.as_deref() == Some(line) {
            self.repeats += 1;
            return;
        }
        if self.last.is_some() && self.repeats > 0 {
            out.push(format!(
                "[previous line repeated {} more {}]",
                self.repeats,
                if self.repeats == 1 { "time" } else { "times" }
            ));
        }
        out.push(line.to_string());
        self.last = Some(line.to_string());
        self.repeats = 0;
    }

    /// Emit the pending "repeated N more times" summary, if any, at end of stream.
    fn finish(&mut self, out: &mut Vec<String>) {
        if self.repeats > 0 {
            out.push(format!(
                "[previous line repeated {} more {}]",
                self.repeats,
                if self.repeats == 1 { "time" } else { "times" }
            ));
            self.repeats = 0;
        }
    }
}

/// Forward a child's stdout/stderr, line by line, with `[prefix] ` prepended.
///
/// `silence` is the chain node's output clock when this pump belongs to the
/// node child (row 336): the silence watchdog reads it to tell a wedge from a
/// slow start.
fn pump<R: std::io::Read + Send + 'static>(
    r: R,
    prefix: &'static str,
    learn: Option<Arc<PruneLearning>>,
    silence: Option<Arc<NodeSilence>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let reader = BufReader::new(r);
        let mut collapser = RepeatCollapser::default();
        let mut emit: Vec<String> = Vec::new();
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if let Some(clock) = &silence {
                        clock.observe(&l);
                    }
                    emit.clear();
                    collapser.feed(&l, &mut emit);
                    for e in &emit {
                        asciiprintln!("{prefix} {e}");
                    }
                    if let Some(learn) = &learn {
                        learn.observe(&l);
                    }
                }
                Err(_) => break,
            }
        }
        emit.clear();
        collapser.finish(&mut emit);
        for e in &emit {
            asciiprintln!("{prefix} {e}");
        }
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// node.log hygiene (row 313)
// ─────────────────────────────────────────────────────────────────────────────
//
// The launcher appends the supervisor's own stdout/stderr to `node.log`
// (`gpn_node.exe >> node.log 2>&1`). Two things made that file useless on
// box 2: an older launcher wrote UTF-16LE through PowerShell's `Tee-Object`
// (so a default ANSI reader showed Latin-1 mojibake and hid the pruning error),
// and nothing capped it (342 MB in 7 minutes, mostly one repeated line).
//
// So on Windows, at every start the supervisor makes the file readable and
// bounded: UTF-16LE content is transcoded to UTF-8 *without* a BOM (and the
// format is stated in a log line at every start), a file over the cap is trimmed
// to its last whole line, and a 60 s thread keeps it under the cap while running.
// Repeated child lines are collapsed by `RepeatCollapser` above.
#[cfg_attr(not(windows), allow(dead_code))] // the Windows startup path is the only caller;
                                            // kept cross-platform so the tests run here
mod nodelog {
    use std::fs;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};

    pub const NODE_LOG: &str = "node.log";
    pub const ENV_PATH: &str = "GPN_NODE_LOG";
    pub const ENV_MAX_BYTES: &str = "GPN_NODE_LOG_MAX_BYTES";
    pub const DEFAULT_MAX_BYTES: u64 = 8 * 1024 * 1024;

    /// The cap: `GPN_NODE_LOG_MAX_BYTES`, default 8 MiB. `0` disables trimming.
    pub fn max_bytes() -> u64 {
        std::env::var(ENV_MAX_BYTES)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_MAX_BYTES)
    }

    /// Join a Windows install dir with the log name, keeping the separator the
    /// caller used (the tests run on Linux and must still see `C:\gpn\node.log`).
    fn join_dir(dir: &str, sep: char) -> PathBuf {
        PathBuf::from(format!("{dir}{sep}{NODE_LOG}"))
    }

    /// Where the launcher writes, by the same rule `gpn_update` uses: the
    /// `GPN_NODE_LOG` override, then `<install>/node.log` for the two installed
    /// Windows layouts (`<install>\bin\gpn_node.exe` and
    /// `<install>\data\update\<current>\gpn_node.exe`), else `<base>/node.log`.
    pub fn path_for(base_path: &Path, exe: Option<&Path>) -> PathBuf {
        if let Ok(p) = std::env::var(ENV_PATH) {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
        if let Some(exe) = exe {
            let s = exe.display().to_string();
            let sep = if s.contains('\\') { '\\' } else { '/' };
            let trimmed = s.trim_end_matches(['\\', '/']);
            let mut parts: Vec<&str> = trimmed.split(['\\', '/']).collect();
            parts.pop(); // the executable itself
            if let Some(last) = parts.last() {
                if last.eq_ignore_ascii_case("bin") {
                    let install = parts[..parts.len() - 1].join(&sep.to_string());
                    if !install.trim().is_empty() {
                        return join_dir(&install, sep);
                    }
                }
            }
            let n = parts.len();
            if n >= 3
                && parts[n - 2].eq_ignore_ascii_case("update")
                && parts[n - 3].eq_ignore_ascii_case("data")
            {
                let install = parts[..n - 3].join(&sep.to_string());
                if !install.trim().is_empty() {
                    return join_dir(&install, sep);
                }
            }
        }
        base_path.join(NODE_LOG)
    }

    /// UTF-16LE without a BOM is what PowerShell 5.1's `Tee-Object` produced.
    /// A BOM settles it; otherwise treat a log whose high bytes are mostly zero
    /// as UTF-16LE (ASCII in UTF-16LE is half NULs; UTF-8 text is none).
    pub fn looks_utf16le(b: &[u8]) -> bool {
        if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE {
            return true;
        }
        if b.len() < 8 {
            return false;
        }
        let n = b.len().min(4096);
        let sample = &b[..n - (n % 2)];
        let (units, _) = sample.as_chunks::<2>();
        let zeros = units.iter().filter(|c| c[1] == 0).count();
        zeros * 4 >= units.len()
    }

    /// First index at/after `from` that starts a whole line.
    fn start_of_whole_line(b: &[u8], from: usize) -> usize {
        if from >= b.len() {
            return b.len();
        }
        match b[from..].iter().position(|&c| c == b'\n') {
            Some(i) => from + i + 1,
            None => from,
        }
    }

    /// Make the bytes readable and bounded. Pure, so the test can hand it the
    /// exact byte shape PowerShell wrote and read the result back with a
    /// non-Windows reader.
    pub fn normalize_bytes(raw: &[u8], cap: u64) -> (Vec<u8>, Vec<String>) {
        let mut notes = Vec::new();
        let mut bytes = raw.to_vec();
        if looks_utf16le(&bytes) {
            let data: &[u8] = if bytes.starts_with(&[0xFF, 0xFE]) {
                &bytes[2..]
            } else {
                &bytes[..]
            };
            let (pairs, _) = data.as_chunks::<2>();
            let units: Vec<u16> = pairs
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let text = String::from_utf16_lossy(&units);
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
            notes.push(format!(
                "transcoded {} bytes of UTF-16LE to UTF-8 (no BOM)",
                raw.len()
            ));
            bytes = text.into_bytes();
        }
        if std::str::from_utf8(&bytes).is_err() {
            bytes = String::from_utf8_lossy(&bytes).into_owned().into_bytes();
            notes.push("replaced invalid UTF-8 sequences (lossy)".to_string());
        }
        if cap > 0 && bytes.len() as u64 > cap {
            let start = start_of_whole_line(&bytes, bytes.len() - cap as usize);
            notes.push(format!(
                "trimmed {start} bytes from the front (cap {cap} bytes)"
            ));
            bytes.drain(..start);
        }
        (bytes, notes)
    }

    /// Read at most the tail we need, normalize, and rewrite only when there is
    /// something to say. Returns the note to log, if any.
    pub fn normalize_file(path: &Path, cap: u64) -> std::io::Result<Option<String>> {
        let len = match fs::metadata(path) {
            Ok(m) => m.len(),
            Err(_) => return Ok(None), // no log yet: nothing to do
        };
        let mut raw: Vec<u8> = Vec::new();
        {
            let mut f = fs::File::open(path)?;
            // A 342 MB log must not be read whole: keep 2x the cap (enough to
            // trim) and start on a UTF-16 unit boundary.
            let keep: u64 = if cap > 0 {
                (cap.saturating_mul(2)).min(len)
            } else {
                len
            };
            let mut start = len - keep;
            if start % 2 == 1 {
                start += 1;
            }
            f.seek(SeekFrom::Start(start))?;
            f.read_to_end(&mut raw)?;
        }
        let head_was_dropped = cap > 0 && len > cap.saturating_mul(2);
        let (bytes, notes) = normalize_bytes(&raw, cap);
        if !head_was_dropped && notes.is_empty() && bytes == raw {
            return Ok(None);
        }
        let mut out = bytes;
        if !out.is_empty() && out.last() != Some(&b'\n') {
            out.push(b'\n');
        }
        fs::write(path, &out)?;
        Ok(Some(format!(
            "node.log {}: {}",
            path.display(),
            if notes.is_empty() {
                "rewritten as UTF-8".to_string()
            } else {
                notes.join("; ")
            }
        )))
    }

    /// Keep the file under `cap` by dropping whole lines from the front.
    /// Truncate-then-write, so a `>>` handle from cmd.exe keeps appending at EOF.
    pub fn trim_to_cap(path: &Path, cap: u64) -> std::io::Result<u64> {
        if cap == 0 {
            return Ok(0);
        }
        let len = match fs::metadata(path) {
            Ok(m) => m.len(),
            Err(_) => return Ok(0),
        };
        if len <= cap {
            return Ok(0);
        }
        let mut tail = Vec::new();
        {
            let mut f = fs::File::open(path)?;
            f.seek(SeekFrom::Start(len - cap))?;
            f.read_to_end(&mut tail)?;
        }
        let off = start_of_whole_line(&tail, 0);
        let keep = &tail[off.min(tail.len())..];
        let mut w = fs::OpenOptions::new().write(true).open(path)?;
        w.set_len(0)?;
        w.write_all(keep)?;
        w.flush()?;
        Ok(len - keep.len() as u64)
    }

    /// Can this process open the log for writing at all?
    ///
    /// The Windows launcher hands the supervisor its stdout through
    /// `cmd /c … >> node.log`, and the handle cmd opened denies write sharing
    /// for the whole life of the process. Measured on box 1, 2026-11-29
    /// 02:28 PT (row 317): `OPEN_WRITE_FAIL: … being used by another process`
    /// while the same file opened for read fine, with 536,189,180 bytes on disk
    /// against an 8 MiB cap. So `trim_to_cap`/`normalize_file` can only ever
    /// succeed when the supervisor is NOT started through that redirect.
    pub fn writable(path: &Path) -> std::io::Result<()> {
        let f = fs::OpenOptions::new().write(true).open(path)?;
        drop(f);
        Ok(())
    }

    /// The start-up line about the log. It must never claim a cap that is not
    /// in force: the 0.3.86 line said "capped at 8388608 bytes" on box 1 while
    /// the file was 536 MB and could not be opened for writing at all.
    pub fn cap_line(path: &Path, cap: u64, probe: &std::io::Result<()>) -> String {
        if cap == 0 {
            return format!(
                "{} is UTF-8 (no BOM); size cap disabled (GPN_NODE_LOG_MAX_BYTES=0)",
                path.display()
            );
        }
        match probe {
            Ok(()) => format!(
                "{} is UTF-8 (no BOM), repeated lines collapsed, capped at {cap} bytes \
                 (GPN_NODE_LOG_MAX_BYTES)",
                path.display()
            ),
            Err(e) => format!(
                "{} is UTF-8 (no BOM), repeated lines collapsed; the {cap}-byte cap is NOT in \
                 force: the supervisor cannot open the file for writing ({e}) — the launcher's \
                 `>>` redirect owns the handle, so this run only shrinks at the next start \
                 (start-node.cmd rotates it) ",
                path.display()
            ),
        }
    }

    /// Called once, after the config is known and before any child is spawned.
    /// Windows-only: on Linux the log sink is the journal, not `node.log`.
    #[cfg(windows)]
    pub fn prepare_and_watch(base_path: &Path) {
        let cap = max_bytes();
        let path = path_for(base_path, std::env::current_exe().ok().as_deref());
        let probe = writable(&path);
        match normalize_file(&path, cap) {
            Ok(Some(note)) => crate::log_event("node", &note),
            Ok(None) => {}
            Err(e) => crate::log_event(
                "node",
                &format!("could not normalize {}: {e}", path.display()),
            ),
        }
        crate::log_event("node", &cap_line(&path, cap, &probe));
        if cap == 0 || probe.is_err() {
            // Nothing can be trimmed while the redirect owns the handle; saying
            // so once is the whole point. Rotation happens at the next start.
            return;
        }
        let p = path.clone();
        std::thread::spawn(move || {
            // One line per failure burst, and one line when it recovers — a
            // silent `if let Ok(..)` is how 90 minutes of failed trimming went
            // unreported on box 1.
            let mut failing: Option<String> = None;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                match trim_to_cap(&p, cap) {
                    Ok(n) => {
                        if let Some(why) = failing.take() {
                            crate::log_event(
                                "node",
                                &format!("node.log trim works again after: {why}"),
                            );
                        }
                        if n > 0 {
                            crate::log_event(
                                "node",
                                &format!("node.log trimmed {n} bytes from the front (cap {cap})"),
                            );
                        }
                    }
                    Err(e) => {
                        let why = e.to_string();
                        if failing.as_deref() != Some(why.as_str()) {
                            crate::log_event(
                                "node",
                                &format!("node.log trim FAILED (cap {cap} not in force): {why}"),
                            );
                            failing = Some(why);
                        }
                    }
                }
            }
        });
    }
}

/// The exact argv a spawn will use, pruning flags included.
///
/// `std::process::Command` keeps its argv private, so the builder and the test
/// that proves the learned-mode remediation share this one function.
fn effective_argv(spec: &ChildSpec) -> Vec<String> {
    let mut args: Vec<String> = spec.argv[1..].to_vec();
    if let Some(base) = &spec.prune_base {
        if !spec.explicit_pruning {
            let learned = spec.prune_learn.as_ref().and_then(|l| l.mode());
            apply_pruning(&mut args, base, learned.as_deref());
        }
    }
    args
}

fn build_command(spec: &ChildSpec) -> Command {
    let mut cmd = Command::new(&spec.argv[0]);
    let args = effective_argv(spec);
    cmd.args(&args);
    for (k, v) in &spec.envs {
        cmd.env(k, v);
    }
    cmd
}

/// Decide the node's pruning flags **now**, from the DB that exists now.
///
/// Substrate locks the pruning mode into the DB at creation: asking for a mode
/// the DB does not have is a hard start failure (`Incompatible pruning modes`),
/// not a fallback. The old code decided this once at supervisor startup, so a
/// self-heal that replaced the DB left the next respawn asking for the previous
/// DB's mode — a fork repaired into a crash loop (box 1, 2026-11-13).
fn apply_pruning(args: &mut Vec<String>, base: &Path, learned: Option<&str>) {
    // A start that already failed names the mode the DB actually stores; that
    // beats anything the directory looks like (row 312, box 2, 2026-11-28).
    if let Some(mode) = learned {
        args.push("--state-pruning".into());
        args.push(mode.to_string());
        args.push("--blocks-pruning".into());
        args.push(mode.to_string());
        log_event(
            "node",
            &format!(
                "starting with `--state-pruning {mode} --blocks-pruning {mode}` — the mode the \
                 database reported when the previous start failed with `Incompatible pruning \
                 modes` (the directory alone said something else)"
            ),
        );
        return;
    }
    let plan = pruning_plan(&[], base);
    match plan {
        PruningPlan::Archive | PruningPlan::ArchiveKeep => {
            if matches!(plan, PruningPlan::Archive) {
                write_archive_marker(base);
            }
            args.push("--state-pruning".into());
            args.push("archive".into());
            args.push("--blocks-pruning".into());
            args.push("archive".into());
        }
        PruningPlan::LeaveAlone => {
            // A legacy 256 DB cannot be asked for archive; ask for what it stores.
            args.push("--state-pruning".into());
            args.push("256".into());
            args.push("--blocks-pruning".into());
            args.push("256".into());
            log_event(
                "node",
                &format!(
                    "existing DB at {} has no archive marker — leaving its pruning mode untouched \
                     (requesting archive would hard-fail: Substrate locks pruning at DB creation)",
                    base.display()
                ),
            );
        }
        PruningPlan::Explicit => {}
    }
}

/// Build the `last-exit.json` record for one unexpected child exit.
///
/// The child's name and raw exit code are always in `detail`: that is what was
/// missing on 2026-11-04, when the launcher could only say "the node exited 1
/// without writing a reason".
fn child_exit_report(label: &str, code: Option<i32>, ran_secs: u64) -> exit_report::Report {
    if let Some(c) = code {
        if exit_report::is_console_close(c) {
            return exit_report::new_report(
                ExitKind::CONSOLE_CLOSED,
                format!(
                    "child `{label}` stopped after {ran_secs}s with exit code {c} (0xC000013A): {}",
                    exit_report::CONSOLE_CLOSED_DETAIL
                ),
                exit_report::CONSOLE_CLOSED_REMEDIATION,
            );
        }
        let kind = exit_report::kind_for_exit_code(c).unwrap_or(ExitKind::PROVIDER);
        return exit_report::new_report(
            kind,
            format!(
                "child `{label}` exited unexpectedly after {ran_secs}s with exit code {c}; \
                 the supervisor restarts it"
            ),
            exit_report::default_fix(kind),
        );
    }
    exit_report::new_report(
        ExitKind::PROVIDER,
        format!(
            "child `{label}` was terminated by a signal after {ran_secs}s; \
             the supervisor restarts it"
        ),
        exit_report::default_fix(ExitKind::PROVIDER),
    )
}

/// Write one `last-exit.json` record the first time each child dies unexpectedly
/// in this supervisor run. Deduplicated per child+code so a crash loop cannot
/// flood the log; a different failure (or a different child) still gets its own
/// entry.
fn record_child_exit_once(
    label: &'static str,
    code: Option<i32>,
    ran_secs: u64,
    notified: &Arc<Mutex<Vec<(&'static str, Option<i32>)>>>,
    path: &Path,
) {
    let first = {
        let mut seen = notified.lock().unwrap();
        if seen.iter().any(|(l, c)| *l == label && *c == code) {
            false
        } else {
            seen.push((label, code));
            true
        }
    };
    if !first {
        return;
    }
    let r = child_exit_report(label, code, ran_secs);
    match exit_report::record_at(path, &r) {
        Ok(()) => log_event(
            label,
            &format!(
                "recorded the exit reason in {} (kind {})",
                path.display(),
                r.kind
            ),
        ),
        Err(e) => log_event(label, &format!("could not record the exit reason: {e}")),
    }
}

/// Supervise one child until `shutdown` is set: run it, stream its output,
/// restart on unexpected exit with bounded backoff, and stop it gracefully.
fn supervise(
    spec: ChildSpec,
    shared: Shared,
    shutdown: Arc<AtomicBool>,
    notified: Arc<Mutex<Vec<(&'static str, Option<i32>)>>>,
    hold: Arc<AtomicBool>,
) {
    let label = spec.label;
    let prefix = spec.prefix;
    let learn = spec.prune_learn.clone();
    // Only the chain node's wordless freeze matters (row 336); the other
    // children have their own progress watchdogs.
    let silence = if label == "node" {
        Some(node_silence())
    } else {
        None
    };
    let mut backoff_ms: u64 = 1000;
    const BACKOFF_MAX_MS: u64 = 30_000;

    while !shutdown.load(Ordering::SeqCst) {
        // Self-heal holds this while it moves `chains/` (a restart in the middle
        // of that rename would come back on a half-moved DB).
        while hold.load(Ordering::SeqCst) && !shutdown.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(200));
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let mut cmd = build_command(&spec);
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd.stdin(Stdio::null());

        let mut child: Child = match cmd.spawn() {
            Ok(c) => {
                log_event(label, &format!("started (pid {})", c.id()));
                c
            }
            Err(e) => {
                log_event(
                    label,
                    &format!("spawn failed: {e} — retrying in {backoff_ms}ms"),
                );
                sleep_or_shutdown(&shutdown, backoff_ms);
                backoff_ms = (backoff_ms * 2).min(BACKOFF_MAX_MS);
                continue;
            }
        };
        let pid = child.id();
        set_status(&shared, label, true, pid);

        if let Some(out) = child.stdout.take() {
            pump(out, prefix, learn.clone(), silence.clone());
        }
        if let Some(err) = child.stderr.take() {
            pump(err, prefix, learn.clone(), silence.clone());
        }

        // If this spawn used a mode learned from a failed start, say so once it
        // has actually held: a child that dies in 200 ms never proved anything.
        let learned_used = spec.prune_learn.as_ref().and_then(|l| l.mode());
        let mut logged_running = false;

        // Wait for exit (or shutdown), polling ~200ms so shutdown is prompt.
        let started = Instant::now();
        let status = loop {
            if shutdown.load(Ordering::SeqCst) {
                break None;
            }
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if !logged_running && started.elapsed() >= Duration::from_secs(30) {
                        if let Some(mode) = &learned_used {
                            log_event(
                                label,
                                &format!(
                                    "up 30s with `--state-pruning {mode} --blocks-pruning {mode}` \
                                     — the stored pruning mode was accepted (the previous start \
                                     failed with `Incompatible pruning modes`)"
                                ),
                            );
                        }
                        logged_running = true;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => {
                    log_event(label, &format!("try_wait error: {e}"));
                    break Some(std::process::ExitStatus::default());
                }
            }
        };

        if shutdown.load(Ordering::SeqCst) {
            // Clean shutdown: SIGTERM → wait up to 10s → SIGKILL.
            log_event(label, &format!("stopping (pid {pid})"));
            send_term(pid);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            log_event(label, "force-killed after grace period");
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(_) => break,
                }
            }
            set_status(&shared, label, false, 0);
            break;
        }

        // Unexpected exit → restart with backoff.
        let ran = started.elapsed();
        let code = status.as_ref().and_then(|st| st.code());
        let detail = match status {
            Some(st) => st
                .code()
                .map(|c| format!("exit code {c}"))
                .unwrap_or_else(|| "terminated by signal".to_string()),
            None => "unknown".to_string(),
        };
        if code == Some(NODE_EXIT_NOT_DIALABLE) {
            log_event(
                label,
                "NOT DIALABLE: the node refused to join the network (no inbound/reachable public \
                 address). Set `public_addr` / GPN_PUBLIC_ADDR to /ip4/<public-ip>/tcp/<port> and \
                 forward that port on the router. Retrying with backoff — the status line shows \
                 `node=down(not dialable)`.",
            );
        }
        log_event(
            label,
            &format!(
                "exited ({detail}) after {}s — restarting in {backoff_ms}ms",
                ran.as_secs()
            ),
        );
        set_status(&shared, label, false, 0);
        set_exit_code(&shared, label, code);
        // Leave a reason a launcher can read after this process is gone.
        record_child_exit_once(
            label,
            code,
            ran.as_secs(),
            &notified,
            &exit_report::default_path(),
        );

        // A child that had been healthy for a while → reset the backoff —
        // EXCEPT for a not-dialable exit, which is a configuration error that
        // will persist until the operator forwards the port.
        if ran.as_secs() >= 60 && code != Some(NODE_EXIT_NOT_DIALABLE) {
            backoff_ms = 1000;
        }
        // A not-dialable node will stay not-dialable until the operator fixes
        // the port forward; use the existing bounded backoff but never the
        // tight 1-2 s ramp that would hammer the router/NAT.
        if code == Some(NODE_EXIT_NOT_DIALABLE) {
            backoff_ms = backoff_ms.max(30_000);
        }
        // A child that exited because self-heal stopped it must not be
        // respawned into the middle of a DB swap: wait for the repair to finish
        // (it clears `hold` right before the import completes).
        while hold.load(Ordering::SeqCst) && !shutdown.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(200));
        }
        sleep_or_shutdown(&shutdown, backoff_ms);
        backoff_ms = (backoff_ms * 2).min(BACKOFF_MAX_MS);
    }
    log_event(label, "supervisor thread exiting");
}

fn sleep_or_shutdown(shutdown: &Arc<AtomicBool>, ms: u64) {
    let step = 100;
    let mut left = ms;
    while left > 0 && !shutdown.load(Ordering::SeqCst) {
        let s = step.min(left);
        std::thread::sleep(Duration::from_millis(s));
        left -= s;
    }
}

fn log_event(label: &str, msg: &str) {
    let ts = now_stamp();
    asciiprintln!("[supervisor {ts}] {label}: {msg}");
}

/// The value `HOME` should take, or `None` when it already points somewhere.
///
/// Pure so the decision is testable without touching the process environment.
fn adopt_home_from_userprofile(home: Option<&str>, userprofile: Option<&str>) -> Option<String> {
    let home_usable = home.map(|h| !h.trim().is_empty()).unwrap_or(false);
    if home_usable {
        return None;
    }
    userprofile
        .map(|u| u.trim_end_matches(['/', '\\']).to_string())
        .filter(|u| !u.trim().is_empty())
}

// ─────────────────────────────────────────────────────────────────────────────
// Updates: signed manifest, opt-in auto-update, minimum-version cutoff
// ─────────────────────────────────────────────────────────────────────────────

fn user_agent() -> String {
    format!(
        "gpn_node/{} ({}/{})",
        env!("CARGO_PKG_VERSION"),
        update::platform_os(),
        update::platform_arch()
    )
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent())
        .build()
        .map_err(|e| e.to_string())
}

/// Fetch the manifest and **verify the signature** before anything else is done
/// with it. There is no unverified path: a manifest that fails verification is
/// an error, never a "best effort".
fn fetch_verified_manifest(cfg: &Config) -> Result<update::ReleaseManifest, String> {
    let client = http_client(Duration::from_secs(15))?;
    let resp = client
        .get(&cfg.update_url)
        .send()
        .map_err(|e| format!("{}: {e}", cfg.update_url))?;
    if !resp.status().is_success() {
        return Err(format!("{} -> HTTP {}", cfg.update_url, resp.status()));
    }
    let body = resp.bytes().map_err(|e| e.to_string())?;
    update::verify_manifest(&body, update::RELEASE_PUBKEY_HEX).map_err(|e| e.to_string())
}

fn download_asset(url: &str, timeout: Duration) -> Result<Vec<u8>, String> {
    let client = http_client(timeout)?;
    let resp = client
        .get(url)
        .send()
        .map_err(|e| format!("download {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download {url} -> HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().map_err(|e| format!("download body: {e}"))?;
    Ok(bytes.to_vec())
}

/// Stream a download to disk instead of buffering it.
///
/// A release bundle is ~331 MB: holding it in RAM on top of the extraction is
/// how a small VPS gets OOM-killed mid-update, which is exactly the situation in
/// which a half-applied update would be unrecoverable.
fn download_to_file(url: &str, dest: &Path, timeout: Duration) -> Result<u64, String> {
    use std::io::{Read, Write};
    let client = http_client(timeout)?;
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| format!("download {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download {url} -> HTTP {}", resp.status()));
    }
    let expected = resp.content_length().unwrap_or(0);
    let mut f =
        std::fs::File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut total: u64 = 0;
    let mut next_report: u64 = 64 << 20;
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("download body: {e}"))?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])
            .map_err(|e| format!("write {}: {e}", dest.display()))?;
        total += n as u64;
        if total >= next_report {
            log_event(
                "update",
                &format!(
                    "downloaded {}/{} MiB",
                    total / (1 << 20),
                    if expected > 0 {
                        (expected / (1 << 20)).to_string()
                    } else {
                        "?".into()
                    }
                ),
            );
            next_report += 64 << 20;
        }
    }
    f.flush()
        .map_err(|e| format!("flush {}: {e}", dest.display()))?;
    f.sync_all().ok();
    Ok(total)
}

/// The loud, unmissable "this build is too old" block.
fn log_upgrade_required(current: &str, min: &str, enforcing: bool) {
    asciieprintln!("");
    asciieprintln!("  ============================================================");
    asciieprintln!("  !! UPGRADE REQUIRED — this node is {current}, the network requires >= {min}");
    asciieprintln!("  ============================================================");
    if enforcing {
        asciieprintln!("  This node will SYNC (so its data stays useful) but will NOT MINE and");
        asciieprintln!(
            "  will NOT ANNOUNCE itself. An out-of-date node can otherwise produce blocks"
        );
        asciieprintln!("  the rest of the network rejects — and that looks like a chain stall.");
        asciieprintln!("  Fix: install the current release from https://gpncoin.ai/downloads");
        asciieprintln!("       (or set GPN_AUTO_UPDATE=1 and restart — it updates itself).");
    } else {
        asciieprintln!("  GPN_MIN_VERSION_ENFORCE=0 — mining anyway. This is NOT supported:");
        asciieprintln!("  blocks this node seals may be rejected by upgraded peers.");
    }
    asciieprintln!("");
}

/// Run a blocking job (the updater uses `reqwest::blocking`) on a plain thread.
///
/// `reqwest::blocking` builds its own runtime and **panics if it is created or
/// dropped inside an async context** ("Cannot drop a runtime in a context where
/// blocking is not allowed"). Both the supervisor's `main` and the `--setup`
/// path are inside `#[tokio::main]`, so every blocking call must go through a
/// thread — exactly like the ollama gate does.
fn on_plain_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    std::thread::spawn(f).join().unwrap_or(fallback)
}

/// One manifest check at startup.
///
/// Sets `cfg.standby` when this build is below the signed `min_version`. A
/// network failure is never fatal: the last verified cutoff is cached on disk
/// and keeps applying while offline.
fn startup_update_check(cfg: &mut Config) {
    let dir = cfg.update_dir();
    if !cfg.update_check {
        asciiprintln!(
            "  update: manifest checks DISABLED (GPN_UPDATE_CHECK=0) — the minimum-version \
             cutoff cannot be evaluated on this host"
        );
        return;
    }

    let cached = update::load_state(&dir);
    let mut min_version = cached
        .as_ref()
        .map(|s| s.min_version.clone())
        .unwrap_or_default();
    let mut latest = cached
        .as_ref()
        .map(|s| s.latest_version.clone())
        .unwrap_or_default();

    match fetch_verified_manifest(cfg) {
        Ok(m) => {
            asciiprintln!(
                "  update: manifest verified ({}): latest={} min={}",
                cfg.update_url,
                m.version,
                m.min_version
            );
            // Say what would actually be installed: a release is a *bundle* of
            // ~60 binaries, not one file, and swapping one file would leave the
            // supervisor and its children on different versions.
            match update::select_asset(&m, update::platform_os(), update::platform_arch()) {
                Ok(a) => {
                    let layout = update::asset_layout(a);
                    asciiprintln!(
                        "  update: asset {}/{} layout={} {} bytes sha256={}",
                        a.os,
                        a.arch,
                        layout,
                        a.size,
                        &a.sha256[..a.sha256.len().min(16)]
                    );
                    if layout == update::LAYOUT_BUNDLE {
                        if update::bundle_installed(&dir, &m.version) {
                            asciiprintln!(
                                "  update: {} is already installed at {} — nothing to do",
                                m.version,
                                update::version_dir(&dir, &m.version).display()
                            );
                        } else {
                            asciiprintln!(
                                "  update: bundle {} is NOT installed here (auto-update {})",
                                m.version,
                                if cfg.auto_update { "ON" } else { "off" }
                            );
                        }
                    }
                }
                Err(_) => asciiprintln!(
                    "  update: no asset for {}/{} in this manifest",
                    update::platform_os(),
                    update::platform_arch()
                ),
            }
            min_version = m.min_version.clone();
            latest = m.version.clone();
            let staged = update::read_pending(&dir).map(|p| p.version);
            let _ = update::save_state(
                &dir,
                &update::UpdateState {
                    last_check: update::now_unix(),
                    latest_version: latest.clone(),
                    min_version: min_version.clone(),
                    staged_version: staged,
                },
            );
        }
        Err(e) => {
            asciieprintln!(
                "  update: manifest check failed ({e}) — keeping the last verified cutoff \
                 '{min_version}'"
            );
        }
    }

    if update::min_version_decision(env!("CARGO_PKG_VERSION"), &min_version)
        == update::Support::UpgradeRequired
    {
        log_upgrade_required(
            env!("CARGO_PKG_VERSION"),
            &min_version,
            cfg.min_version_enforce,
        );
        cfg.standby = cfg.min_version_enforce;
    } else if !latest.is_empty() && update::is_newer(&latest, env!("CARGO_PKG_VERSION")) {
        asciiprintln!(
            "  update: {latest} is available (this node is {}); auto-update is {}",
            env!("CARGO_PKG_VERSION"),
            if cfg.auto_update { "ON" } else { "off" }
        );
    }
}

/// Download → verify in memory → stage on disk → verify on disk.
///
/// Two shapes:
/// * `layout: "bundle"` (the normal case) — stream the archive to a temp file,
///   verify its sha256, extract it into `versions/<version>.tmp-*`, prove the
///   extracted `gpn_node`/`gpn-node` build stamps are that version, then rename
///   the directory into `versions/<version>`.
/// * `layout: "single"` — the historical one-binary flow.
fn download_and_stage(
    cfg: &Config,
    m: &update::ReleaseManifest,
) -> Result<update::PendingUpdate, String> {
    let asset = update::select_asset(m, update::platform_os(), update::platform_arch())
        .map_err(|e| e.to_string())?;
    let layout = update::asset_layout(asset);
    log_event(
        "update",
        &format!(
            "downloading {} ({}/{}, layout={}) sha256={} size={}",
            m.version, asset.os, asset.arch, layout, asset.sha256, asset.size
        ),
    );

    if layout == update::LAYOUT_BUNDLE {
        let dir = cfg.update_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = update::bundle_temp_path(&dir, &m.version, asset);
        let staged = download_to_file(&asset.url, &tmp, Duration::from_secs(3600)).and_then(|_| {
            update::stage_bundle_file(&dir, &m.version, asset, &tmp).map_err(|e| e.to_string())
        });
        let _ = std::fs::remove_file(&tmp);
        let pending = staged?;
        log_event(
            "update",
            &format!(
                "staged bundle {} at {} — archive sha256 verified, build stamps matched, \
                 previous version kept for rollback",
                pending.version, pending.staged
            ),
        );
        return Ok(pending);
    }

    let bytes = download_asset(&asset.url, Duration::from_secs(300))?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let pending = update::stage_bytes(&cfg.update_dir(), &exe, &m.version, asset, &bytes)
        .map_err(|e| e.to_string())?;
    log_event(
        "update",
        &format!(
            "staged {} at {} — signature OK, sha256 verified twice",
            pending.version, pending.staged
        ),
    );
    Ok(pending)
}

fn fetch_canary_state(cfg: &Config) -> Option<update::CanaryState> {
    let client = match http_client(Duration::from_secs(15)) {
        Ok(c) => c,
        Err(e) => {
            log_event("update", &format!("canary: no HTTP client ({e}) — holding"));
            return None;
        }
    };
    let resp = match client.get(&cfg.canary_url).send() {
        Ok(r) => r,
        Err(e) => {
            log_event(
                "update",
                &format!(
                    "canary: could not read {} ({e}) — holding on the current version",
                    cfg.canary_url
                ),
            );
            return None;
        }
    };
    if !resp.status().is_success() {
        log_event(
            "update",
            &format!(
                "canary: {} -> HTTP {} (no proof published yet) — holding on the current version",
                cfg.canary_url,
                resp.status()
            ),
        );
        return None;
    }
    match resp.bytes() {
        Ok(body) => match update::parse_canary_state(&body) {
            Ok(st) => Some(st),
            Err(e) => {
                log_event(
                    "update",
                    &format!(
                        "canary: the proof at {} is not readable ({e}) — holding",
                        cfg.canary_url
                    ),
                );
                None
            }
        },
        Err(e) => {
            log_event(
                "update",
                &format!("canary: proof body failed to read ({e}) — holding"),
            );
            None
        }
    }
}

/// Name the failure class beside the message.
///
/// #326: box 2 logged `update: check failed: Access is denied. (os error 5)`
/// twice, and the same words were used for a network or manifest failure. The
/// remediation differs completely — a denied path is a local ACL / antivirus
/// exclusion problem, not a connectivity one — so say which it is.
fn classify_update_error(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("access is denied") || l.contains("permission denied") || l.contains("os error 5")
    {
        format!(
            "{e} — LOCAL permission/antivirus denial (not a network failure): check the Defender \
             exclusions and the ACLs on the install and data directories"
        )
    } else {
        e.to_string()
    }
}

/// One full check cycle (used at startup-with-auto-update and on a timer).
///
/// `seed` is the node's fleet-spread seed and `spread` the configured install
/// stagger: if this check finds a newer release, the **download** waits a random
/// `[0, spread]` first, so a fleet that checks together does not pull 300 MB
/// together. The wait is interruptible, so shutdown never hangs on it.
fn update_once(
    cfg: &Config,
    restart: &AtomicBool,
    shutdown: &AtomicBool,
    seed: &[u8; 32],
    spread: Duration,
) -> Result<(), String> {
    let m = fetch_verified_manifest(cfg)?;

    // The cutoff can tighten between checks as well as at start.
    if update::min_version_decision(env!("CARGO_PKG_VERSION"), &m.min_version)
        == update::Support::UpgradeRequired
    {
        log_upgrade_required(
            env!("CARGO_PKG_VERSION"),
            &m.min_version,
            cfg.min_version_enforce,
        );
    }

    if !update::is_newer(&m.version, env!("CARGO_PKG_VERSION")) {
        return Ok(());
    }

    // Row 275: canary rollout. The canary installs first; every other node
    // HOLDS on its current version until one node's success is published —
    // running the target version AND having served a job on it. This is the
    // whole point of the row: a bad release must not reach the fleet in one
    // window, and a FAILED canary must leave everyone where they are.
    if !cfg.canary {
        let proof = fetch_canary_state(cfg);
        match update::canary_gate(proof.as_ref(), &m.version, cfg.canary) {
            update::CanaryGate::Go => log_event(
                "update",
                &format!("canary proof for {} is green — installing", m.version),
            ),
            update::CanaryGate::Hold(why) => {
                log_event("update", &format!("canary hold: {why}"));
                return Ok(());
            }
        }
    }

    // The canary never waits out the fleet spread — it IS the proof everyone
    // else is waiting for, so a delay here only lengthens the whole rollout.
    let delay = if cfg.canary {
        log_event(
            "update",
            &format!(
                "canary: {0} is available — updating first, before the fleet",
                m.version
            ),
        );
        Duration::ZERO
    } else {
        update::spread_delay(spread, seed, &m.version)
    };
    if delay > Duration::ZERO {
        log_event(
            "update",
            &format!(
                "{} is available — waiting {} before downloading so the fleet does not \
                 stampede the release host (GPN_UPDATE_SPREAD_SECS={}s, chosen for this node \
                 and version from its identity; 0 disables)",
                m.version,
                fmt_mins(delay),
                spread.as_secs()
            ),
        );
        if sleep_interruptible(delay, shutdown) {
            return Ok(());
        }
    }

    let pending = download_and_stage(cfg, &m)?;

    // #327: the version tree now exists, so the exclusion list can name it. Run
    // before anything executes from it (the re-exec happens at the restart).
    if let Some(line) = update::reassert_defender_exclusions(&cfg.base_path) {
        log_event("update", &line);
    }

    // Cache the staged version so a restart knows what to expect.
    let _ = update::save_state(
        &cfg.update_dir(),
        &update::UpdateState {
            last_check: update::now_unix(),
            latest_version: m.version.clone(),
            min_version: m.min_version.clone(),
            staged_version: Some(pending.version.clone()),
        },
    );

    if cfg.update_restart {
        log_event(
            "update",
            &format!(
                "restarting to apply {} — this is a SHORT OUTAGE: children stop cleanly, the \
                 binary is swapped atomically and the node comes back up (chain sync resumes)",
                pending.version
            ),
        );
        restart.store(true, Ordering::SeqCst);
    } else {
        log_event(
            "update",
            &format!(
                "{} is staged; it will be applied on the next restart \
                 (GPN_UPDATE_RESTART=0)",
                pending.version
            ),
        );
    }
    Ok(())
}

/// Sleep `total`, waking early when shutdown is requested. Returns true when
/// the caller should stop.
fn sleep_interruptible(total: Duration, shutdown: &AtomicBool) -> bool {
    let mut left = total;
    while left > Duration::ZERO {
        if shutdown.load(Ordering::SeqCst) {
            return true;
        }
        let step = Duration::from_millis(500).min(left);
        std::thread::sleep(step);
        left = left.saturating_sub(step);
    }
    shutdown.load(Ordering::SeqCst)
}

/// Render a duration as `12m 34s` for the update log.
fn fmt_mins(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// The auto-update thread. Only spawned when the operator opted in.
///
/// **Schedule** (see `docs/updates.md`):
///
/// * first check at `start + phase`, where the phase is derived from the node's
///   identity (account, else base path) and covers `[0, interval)`;
/// * then every `interval ± jitter` (5–10 %), so a fleet the same age drifts
///   apart instead of checking in lock step;
/// * a found update is downloaded after a further `[0, GPN_UPDATE_SPREAD_SECS]`.
///
/// The whole thing lives on its own thread, so a starting node never waits for
/// the phase or the spread — the supervisor is already supervising children
/// while this thread is still asleep.
fn spawn_auto_updater(
    cfg: Config,
    shutdown: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    let interval = update::check_interval(Some(cfg.update_check_hours));
    let spread = update::spread_max(Some(cfg.update_spread_secs));
    let seed = update::schedule_seed(&cfg.update_identity());
    let identity = cfg.update_identity();
    let phase = update::check_phase(&seed, interval, update::now_unix());
    std::thread::spawn(move || {
        log_event(
            "update",
            &format!(
                "auto-update ON — checking {} every {}h ±5–10% jitter, first check in {} \
                 (phase from {identity}; install spread {}; restart_to_apply={})",
                cfg.update_url,
                cfg.update_check_hours,
                fmt_mins(phase),
                if spread.is_zero() {
                    "off".to_string()
                } else {
                    format!("0–{}s", spread.as_secs())
                },
                cfg.update_restart
            ),
        );
        if sleep_interruptible(phase, &shutdown) {
            return;
        }
        let mut counter = 0u64;
        loop {
            if update::read_pending(&cfg.update_dir()).is_none() {
                if let Err(e) = update_once(&cfg, &restart, &shutdown, &seed, spread) {
                    log_event(
                        "update",
                        &format!("check failed: {}", classify_update_error(&e)),
                    );
                }
            }
            if restart.load(Ordering::SeqCst) {
                return;
            }
            counter = counter.saturating_add(1);
            let jitter = update::check_jitter(&seed, counter, interval);
            let wait = update::next_interval(interval, jitter);
            log_event(
                "update",
                &format!(
                    "next check in {} ({}{}s)",
                    fmt_mins(wait),
                    if jitter >= 0 { "+" } else { "-" },
                    jitter.unsigned_abs()
                ),
            );
            if sleep_interruptible(wait, &shutdown) {
                return;
            }
        }
    })
}

/// The Solana staking poller (row 295). Opt-in: it does nothing at all unless
/// the operator saved an enabled config that names a delegated stake account.
/// Each poll asks the chain and writes `~/.gpn/staking-status.json`, which is the
/// only source the dashboard's staking panel reads — so the panel shows the
/// chain's own numbers rather than "waiting for the first reading" forever.
fn spawn_staking_poller(shutdown: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    const POLL_SECS: u64 = 120;
    // The dashboard has to offer a choice before anything is staked, so the
    // curated validator list is refreshed on its own, slower cadence and does
    // not depend on `enabled` (owner policy 2026-12-03: curated by default).
    const VALIDATORS_REFRESH_SECS: u64 = 600;
    std::thread::spawn(move || {
        let mut last_phase: Option<String> = None;
        loop {
            let cfg_path = gpn_agent::solana_stake::config_path();
            let cfg_now = gpn_agent::solana_stake::read_config_at(&cfg_path)
                .unwrap_or_else(|_| gpn_agent::solana_stake::StakeConfig::default());
            let vfile = gpn_agent::solana_stake::validators_path();
            let stale = gpn_agent::solana_stake::read_validators_at(&vfile)
                .map(|v| update::now_unix().saturating_sub(v.updated) > VALIDATORS_REFRESH_SECS)
                .unwrap_or(true);
            if stale {
                let rpc = gpn_agent::solana_stake::HttpSolanaRpc {
                    url: cfg_now.rpc_url.clone(),
                };
                if let Err(e) = gpn_agent::solana_stake::refresh_validators(
                    &rpc,
                    cfg_now.network(),
                    &vfile,
                    update::now_unix(),
                ) {
                    log_event("staking", &format!("validator list refresh failed: {e}"));
                }
            }
            match gpn_agent::solana_stake::read_config_at(&cfg_path) {
                Ok(cfg) if cfg.enabled => {
                    let rpc = gpn_agent::solana_stake::HttpSolanaRpc {
                        url: cfg.rpc_url.clone(),
                    };
                    let status_file = gpn_agent::solana_stake::status_path();
                    match gpn_agent::solana_stake::refresh_status(
                        &rpc,
                        &cfg,
                        &status_file,
                        update::now_unix(),
                    ) {
                        Ok(Some(st)) => {
                            // Log transitions, not every poll: a phase change is the news.
                            let phase = st.lock.describe();
                            if last_phase.as_deref() != Some(phase.as_str()) {
                                log_event(
                                    "staking",
                                    &format!(
                                        "{} SOL on {} ({}): {}",
                                        gpn_agent::solana_stake::format_sol(st.amount_lamports),
                                        st.validator,
                                        st.network,
                                        phase
                                    ),
                                );
                                last_phase = Some(phase);
                            }
                        }
                        // Enabled but nothing delegated yet: no state, no file.
                        Ok(None) => {}
                        Err(e) => log_event("staking", &format!("status refresh failed: {e}")),
                    }
                }
                _ => last_phase = None,
            }
            if sleep_interruptible(Duration::from_secs(POLL_SECS), &shutdown) {
                return;
            }
        }
    })
}

/// Replace this process with the freshly staged binary.
///
/// Returns `Err` only when the program could not be started; on success the
/// process is replaced (unix) or the parent waits for the replacement and exits
/// with its status (windows — it must stay alive, see row 443). A silent exit
/// here is the #326 failure: the caller must log the error and roll back.
fn launch_self(exe: &Path) -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(std::process::Command::new(exe).args(&args).exec())
    }
    #[cfg(not(unix))]
    {
        spawn_and_wait_replacement(exe, &args, &[])
    }
}

/// Windows: spawn the replacement and STAY ALIVE as its parent until it exits
/// (row 443).
///
/// 0.3.114 spawned the replacement and exited at once. This process is a member
/// of the kill-on-close supervisor job (`attach_kill_on_close_job`) and every
/// child inherits that membership, so the exit closed the last job handle and
/// the kernel killed the freshly spawned binary before it could write its first
/// line — both Windows boxes went down after the unattended update with no
/// further log line. Waiting keeps the job open for the lifetime of the
/// replacement. A replacement that dies inside `REEXEC_MIN_ALIVE_SECS` with a
/// failure is returned as `Err` so `reexec_with_rollback` restores the previous
/// build; once it has run as the node, this process exits with its status.
#[cfg(not(unix))]
fn spawn_and_wait_replacement(
    exe: &Path,
    args: &[String],
    env: &[(&str, &str)],
) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn()?;
    let status = child.wait().map_err(|e| {
        std::io::Error::other(format!(
            "could not wait for the replacement {}: {e}",
            exe.display()
        ))
    })?;
    if let Some(why) = update::replacement_died_early(start.elapsed(), status.success()) {
        return Err(std::io::Error::other(format!(
            "{} ({status}) — {why}",
            exe.display()
        )));
    }
    // The replacement ran the node and has now exited: this task is over.
    std::process::exit(status.code().unwrap_or(1));
}

/// Re-exec into `target`, carrying the guard that stops a switch loop.
///
/// On Unix `exec` replaces this process; on Windows the child is spawned and
/// this one waits for it (row 443).
fn reexec_into_bundle(target: &Path, version: &str) -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new(target);
        cmd.args(&args).env(BUNDLE_REEXEC_ENV, version);
        Err(cmd.exec())
    }
    #[cfg(not(unix))]
    {
        // Row 443: same kill-on-close job as launch_self — wait instead of
        // exiting, or the replacement is killed before its first log line.
        // The guard env travels with the child so a failed switch cannot loop.
        spawn_and_wait_replacement(target, &args, &[(BUNDLE_REEXEC_ENV, version)])
    }
}

/// Guard variable recording the bundle we already re-exec'd into once.
const BUNDLE_REEXEC_ENV: &str = "GPN_BUNDLE_REEXEC";

/// Row 343 — a supervisor runs ONE bundle, and a skew is resolved by moving to
/// the newest installed version, not by refusing to start.
///
/// Box 2, 2026-12-02: `C:\gpn\bin\gpn_node.exe` (0.3.85) supervised a chain node
/// resolved through `bin_dir` to `data\update\current` (0.3.88). Two sources of
/// truth, no comparison, so the updater could never converge. Order:
///
/// 1. a newer complete bundle is installed → re-exec into it (both supervisor
///    and children), one log line saying it switched;
/// 2. otherwise the children are taken from the supervisor's **own directory**,
///    never from a `bin_dir` that names a different version;
/// 3. if a skew remains unresolved, log `kind: version-skew` naming both
///    versions and the exact command that fixes it — and keep running.
fn cohere_bundle(cfg: &mut Config) {
    let own_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log_event(
                "update",
                &format!("cannot resolve own path: {e} — bundle coherence skipped"),
            );
            return;
        }
    };
    let own_dir = own_exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let own_version = env!("CARGO_PKG_VERSION");
    let plan = update::plan_bundle(&cfg.update_dir(), &own_dir, own_version, &cfg.bin_dir);

    if let Some(line) = update::switch_log_line(own_version, &plan) {
        let Some(bundle) = plan.switch_to.as_ref() else {
            return;
        };
        log_event("update", &line);
        asciiprintln!("{line}");
        if env_str(BUNDLE_REEXEC_ENV).as_deref() == Some(bundle.version.as_str()) {
            log_event(
                "update",
                &format!(
                    "kind: version-skew: re-exec into {} did not take (this process still reports \
                     {own_version}) — running the consistent set from {} instead of mixing versions",
                    bundle.dir.display(),
                    plan.run_from.display()
                ),
            );
        } else {
            let target = update::node_bin(&bundle.dir);
            if let Err(e) = reexec_into_bundle(&target, &bundle.version) {
                log_event(
                    "update",
                    &format!(
                        "kind: version-skew: could not re-exec {} ({e}) — running the consistent set \
                         from {} instead of mixing versions",
                        target.display(),
                        plan.run_from.display()
                    ),
                );
            }
        }
    }

    // One tree for the supervisor and every child it spawns. This is the line
    // that makes the box-2 mix impossible: `bin_dir` no longer decides.
    if cfg.bin_dir != plan.run_from {
        log_event(
            "update",
            &format!(
                "bin_dir {} -> {} (one bundle for the supervisor and every child)",
                cfg.bin_dir.display(),
                plan.run_from.display()
            ),
        );
        cfg.bin_dir = plan.run_from.clone();
    }

    if let Some(line) = update::skew_log_line(own_version, &plan) {
        log_event("update", &line);
        asciiprintln!("{line}");
    }
}

/// Swap in a staged update (if any) and re-exec into it.
///
/// Called at startup and after an auto-update restart. Only returns when there
/// is nothing to apply (or the swap was deferred by the OS).
fn apply_staged_or_reexec(cfg: &Config) {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log_event(
                "update",
                &format!("cannot resolve own path: {e} — skipping staged swap"),
            );
            return;
        }
    };
    match update::apply_pending(&cfg.update_dir(), &exe) {
        Ok(Ok(Some(applied))) => {
            log_event(
                "update",
                &format!(
                    "{} verified and switched in; previous build kept at {} (rollback: point {} at \
                     it and restart); re-exec into {} — short outage",
                    applied.version,
                    if applied.backup.as_os_str().is_empty() {
                        "(none — first bundle install)".to_string()
                    } else {
                        applied.backup.display().to_string()
                    },
                    update::current_link(&cfg.update_dir()).display(),
                    applied.exec.display()
                ),
            );
            match update::reexec_with_rollback(&cfg.update_dir(), &applied, launch_self) {
                update::ReexecOutcome::Started(_) => {}
                update::ReexecOutcome::RolledBack {
                    failed,
                    error,
                    running,
                } => log_event(
                    "update",
                    &format!(
                        "re-exec failed: {error} ({}) — rolled back to {} and started it; the box \
                         keeps running the previous build",
                        failed.display(),
                        running.display()
                    ),
                ),
                update::ReexecOutcome::Down {
                    failed,
                    error,
                    rollback_error,
                } => {
                    log_event(
                        "update",
                        &format!(
                            "re-exec failed: {error} ({}) AND the rollback did not start \
                             ({rollback_error}) — NODE DOWN, manual intervention needed",
                            failed.display()
                        ),
                    );
                    // Never exit 0 on a dead node: a supervisor that exits cleanly
                    // looks like an intentional stop and nothing restarts it.
                    std::process::exit(1);
                }
            }
        }
        Ok(Ok(None)) => {}
        Ok(Err(deferred)) => log_event(
            "update",
            &format!(
                "staged {} could not be switched in while running ({}); it will be applied on the \
                 next start",
                deferred.version, deferred.reason
            ),
        ),
        Err(e) => log_event(
            "update",
            &format!("staged update REJECTED at swap time: {e} — staying on the current build"),
        ),
    }
}

/// `--setup` question: "Keep this node auto-updated? [Y/n]".
///
/// Default is **yes** (opt-out). The answer is written to the config file so the
/// next start honours it without any env var.
fn ask_auto_update(cfg: &Config) -> Option<bool> {
    let mut stdin = std::io::stdin().lock();
    if !std::io::stdin().is_terminal() {
        asciiprintln!(
            "  auto-update: unchanged ({}); no TTY to ask — set GPN_AUTO_UPDATE=1 or \
             `auto_update = true` in the config",
            if cfg.auto_update { "ON" } else { "off" }
        );
        return None;
    }
    asciiprintln!("");
    asciiprintln!("  Keep this node auto-updated? [Y/n]");
    asciiprintln!("    yes: verify + install GPN releases automatically (signed manifest,");
    asciiprintln!("         ed25519), restarting briefly when one is published. Recommended:");
    asciiprintln!("         the network drops nodes that fall below the minimum version, and an");
    asciiprintln!("         old node cannot mine.");
    asciiprintln!("    no : you update manually. This node will REFUSE TO MINE once its");
    asciiprintln!("         version is below the published minimum (it keeps syncing).");
    asciiprintln!(
        "  Currently: {}",
        if cfg.auto_update { "ON" } else { "off" }
    );
    asciiprint!("  > ");
    let mut line = String::new();
    if stdin.read_line(&mut line).is_err() {
        return None;
    }
    let ans = line.trim().to_ascii_lowercase();
    if ans.is_empty() {
        asciiprintln!(
            "  auto-update: unchanged ({})",
            if cfg.auto_update { "ON" } else { "off" }
        );
        return None;
    }
    let enable = matches!(ans.as_str(), "y" | "yes");
    match persist_auto_update(cfg, enable) {
        Ok(path) => {
            asciiprintln!(
                "  auto-update: {} (written to {})",
                if enable { "ON" } else { "off" },
                path.display()
            );
            Some(enable)
        }
        Err(e) => {
            asciieprintln!(
                "  ! could not write the config ({e}); set GPN_AUTO_UPDATE={} instead",
                if enable { "1" } else { "0" }
            );
            None
        }
    }
}

/// Write `auto_update` into the config file (creating a minimal one when none
/// exists) so the choice survives restarts.
fn persist_auto_update(cfg: &Config, enabled: bool) -> Result<PathBuf, String> {
    let path = cfg.config_path.clone().unwrap_or_else(|| {
        let prefix = expand_tilde(&env_str("GPN_PREFIX").unwrap_or_else(|| "~/.gpn".into()));
        PathBuf::from(prefix).join("node.toml")
    });
    let body = if path.is_file() {
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?
    } else {
        let ks = gpn_agent::firstrun::default_keystore_path(&cfg.base_path);
        gpn_agent::firstrun::config_toml(
            &cfg.base_path,
            &cfg.chain,
            ks.is_file().then_some(ks.as_path()),
        )
    };
    let updated = update::set_toml_bool(&body, "auto_update", enabled);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), std::process::id()));
    std::fs::write(&tmp, updated).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// `YYYY-MM-DD HH:MM:SS` from a unix timestamp, UTC, **always** (civil-from-days).
///
/// Pure and dependency-free so it is testable without a clock.
fn date_time_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3600, (rem / 60) % 60, rem % 60);
    // Howard Hinnant's `civil_from_days`, with the epoch shifted to 1970-01-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// The supervisor's own log stamp.
///
/// Row 336 burned an hour of a run because this used to be a bare `HH:MM:SS` in
/// **UTC** while every child line in the same file carried a **local**
/// `YYYY-MM-DD HH:MM:SS` (box 1: `[supervisor 03:51:20]` sat between child lines
/// stamped `2026-12-01 19:51:20`, so the supervisor looked 8 h off and the gap
/// looked like it had two different owners). A stamp now carries its date and
/// says which base it is in; child lines keep their own local format.
fn now_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}Z", date_time_utc(secs))
}

// ─────────────────────────────────────────────────────────────────────────────
// Status
// ─────────────────────────────────────────────────────────────────────────────

/// Cheaply read the node's best block number from its own HTTP JSON-RPC.
fn best_block(rpc_port: u16) -> Option<u64> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()?;
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"chain_getHeader","params":[]});
    let resp: serde_json::Value = client
        .post(format!("http://127.0.0.1:{rpc_port}"))
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let hex = resp.get("result")?.get("number")?.as_str()?;
    u64::from_str_radix(hex.trim_start_matches("0x"), 16).ok()
}

/// Cheaply read the node's live connected-peer count from its own HTTP
/// JSON-RPC. Row 385: prefer `system_peers` (the network service's connection
/// table) over `system_health` (the sync engine's session counter, which reads
/// 0 while a peer is connected but between sync sessions).
fn peer_count(rpc_port: u16) -> Option<u64> {
    gpn_agent::nodestatus::live_peers(rpc_port).or_else(|| health(rpc_port).map(|(peers, _)| peers))
}

/// `system_health` → (peers, is_syncing). `None` when the RPC is unreachable
/// (node starting, crashed, or bound to another port).
fn health(rpc_port: u16) -> Option<(u64, bool)> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()?;
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"system_health","params":[]});
    let resp: serde_json::Value = client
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

/// Sleep `ms` in small steps so shutdown stays prompt (returns early if set).
fn sleep_steps(shutdown: &Arc<AtomicBool>, ms: u64) {
    let mut left = ms;
    while left > 0 && !shutdown.load(Ordering::SeqCst) {
        let s = 200.min(left);
        std::thread::sleep(Duration::from_millis(s));
        left -= s;
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Silence watchdog (row 336)
// ─────────────────────────────────────────────────────────────────────────────
//
// The node child can stop dead — every thread of it — and say nothing at all:
// box 1, 2026-12-01, 486 s between two `[zzz] Idle` beats, RPC unanswerable the
// whole time (`best=?` in the supervisor's status line), then one burst of
// catch-up and `[blk] Prepared block for proposing at 398973 (546098 ms)`. The
// supervisor had a stall watchdog, but it resets its clock whenever the RPC does
// not answer ("starting / restarting"), so an 8-minute wedge read as "still
// starting" and nothing was logged. This watchdog is the missing signal: it
// watches what the child actually *said*, which is the one thing a wedged node
// stops doing, and names the last line when it stops.

/// Last output seen from the chain-node child, and that line.
#[derive(Default)]
struct NodeSilence {
    last: Mutex<Option<(Instant, String)>>,
}

impl NodeSilence {
    fn observe(&self, line: &str) {
        if let Ok(mut g) = self.last.lock() {
            *g = Some((Instant::now(), line.to_string()));
        }
    }

    /// How long since the child last wrote, and the line it wrote.
    fn snapshot(&self) -> Option<(Duration, String)> {
        self.last
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|(t, l)| (t.elapsed(), l.clone())))
    }
}

fn node_silence() -> Arc<NodeSilence> {
    static CLOCK: std::sync::OnceLock<Arc<NodeSilence>> = std::sync::OnceLock::new();
    CLOCK
        .get_or_init(|| Arc::new(NodeSilence::default()))
        .clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SilenceVerdict {
    /// Nothing worth saying: the child is down (the supervise loop reports
    /// exits), too young to judge, or simply still talking.
    Quiet,
    /// No output for a while, but the node answers RPC — a raised log level or
    /// a slow block, not a wedge. Said once per episode.
    SilentRpcOk,
    /// No output **and** no RPC while the process is up: the row-336 signature.
    Wedged,
    /// Process up for longer than any legitimate start, and the RPC has never
    /// answered once — the row-403 signature (a child that is not starting,
    /// it is blocked: measured on box 1 2026-12-10, 17 min with no `[node]`
    /// line, ports 9944/30333 unbound, supervisor printing `node=up best=?`).
    NeverBound,
}

/// Pure so the thresholds are testable without a node.
fn silence_verdict(
    node_up: bool,
    silent_for: Duration,
    had_rpc: bool,
    rpc_ok: bool,
) -> SilenceVerdict {
    const WARN_AFTER: Duration = Duration::from_secs(60);
    // Row 403: a first start after an update rebuilds the DAG, and the updater
    // waits up to 900 s for the RPC (`CONFIRM_FIRST_START_SECS`). That is the
    // longest a legitimate start can be quiet *and* RPC-less; past it, "still
    // starting" is a claim with no evidence. The measured box-1 hang produced
    // no `[node]` line and no listener for 17 min while the supervisor said
    // `node=up best=?` — i.e. healthy, which is the one thing it was not.
    const STARTUP_GRACE: Duration = Duration::from_secs(900);
    if !node_up || silent_for < WARN_AFTER {
        return SilenceVerdict::Quiet;
    }
    // A node that has *had* a working RPC and lost it is the row-336 wedge.
    if !had_rpc {
        return if rpc_ok {
            SilenceVerdict::SilentRpcOk
        } else if silent_for >= STARTUP_GRACE {
            SilenceVerdict::NeverBound
        } else {
            SilenceVerdict::Quiet
        };
    }
    if rpc_ok {
        SilenceVerdict::SilentRpcOk
    } else {
        SilenceVerdict::Wedged
    }
}

/// Should a child that has been silent this long be restarted? (row 404)
///
/// Box 1, 2026-12-10 21:11 PT: the node produced no `[node]` line for 205 s, its
/// RPC accepted TCP and answered nothing, the pid stayed up — and it recovered
/// only because nothing restarted it. A wedge that outlives the grace period is
/// not going to heal itself, and the supervisor already restarts an exited child
/// with bounded backoff, so the repair is to make the child exit.
///
/// `NeverBound` gets twice the window: the updater itself waits
/// `CONFIRM_FIRST_START_SECS` (900 s) for a first start's RPC, so killing at that
/// exact boundary would kill a slow but legitimate start.
fn wedge_restart_due(verdict: SilenceVerdict, silent_for: Duration, after: Duration) -> bool {
    match verdict {
        SilenceVerdict::Wedged => silent_for >= after,
        SilenceVerdict::NeverBound => silent_for >= after * 2,
        _ => false,
    }
}

/// What the watchdog measures at the moment a node goes silent (row 404).
///
/// The measured event left `node.log` naming no subsystem, so the only honest
/// record was "cause not established". These numbers tell the shapes apart at the
/// time it happens, instead of by hand afterwards:
///
/// - a busy loop burns a core (child cpu near 100 %); a process blocked in a
///   syscall — or a whole box frozen — burns almost none;
/// - host cpu + load say whether something else owned the machine;
/// - the disk queue says whether the box was stuck in IO, the shape a whole-box
///   freeze and a process stall share;
/// - threads and RSS say whether the process was whole or already torn down
///   (the box-1 "unkillable" reading was 1 thread / 15 MB).
#[derive(Debug, Default, Clone, PartialEq)]
struct StallProbe {
    child_cpu_pct: Option<f32>,
    child_threads: Option<usize>,
    child_rss_mb: Option<u64>,
    host_cpu_pct: Option<f32>,
    host_load_1m: Option<f32>,
    free_mem_mb: Option<u64>,
    /// Windows: Current Disk Queue Length. Unix: the busiest device's io_ticks
    /// delta as a percentage of wall time (field 13 of `/proc/diskstats`).
    disk_queue: Option<f32>,
}

/// One line, every field named, an absent measurement said to be absent.
fn format_stall_probe(p: &StallProbe) -> String {
    let child_cpu = match p.child_cpu_pct {
        Some(v) => format!("{v:.1}% of a core"),
        None => "unknown".to_string(),
    };
    let threads = match p.child_threads {
        Some(v) => format!("{v} threads"),
        None => "threads unknown".to_string(),
    };
    let rss = match p.child_rss_mb {
        Some(v) => format!("{v} MB rss"),
        None => "rss unknown".to_string(),
    };
    let host_cpu = match p.host_cpu_pct {
        Some(v) => format!("{v:.0}%"),
        None => "unknown".to_string(),
    };
    let load = match p.host_load_1m {
        Some(v) => format!("{v:.2}"),
        None => "unknown".to_string(),
    };
    let free = match p.free_mem_mb {
        Some(v) => format!("{v} MB free"),
        None => "free memory unknown".to_string(),
    };
    let disk = match p.disk_queue {
        Some(v) if cfg!(windows) => format!("disk queue {v:.1}"),
        Some(v) => format!("disk {v:.0}% busy"),
        None => "disk unknown".to_string(),
    };
    format!(
        "probe: child cpu {child_cpu}, {threads}, {rss} | host cpu {host_cpu}, load {load}, \
         {free} | {disk}"
    )
}

/// Sample the machine now. Never fails: a value that cannot be read is `None`.
fn collect_stall_probe(pid: u32) -> StallProbe {
    let mut out = StallProbe::default();
    let mut sys = sysinfo::System::new();
    // CPU percentages need two refreshes separated by the crate's minimum
    // interval; one refresh reports 0 % for everything.
    sys.refresh_cpu_usage();
    sys.refresh_processes();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sys.refresh_cpu_usage();
    sys.refresh_processes();
    sys.refresh_memory();
    if let Some(p) = sys.process(sysinfo::Pid::from_u32(pid)) {
        out.child_cpu_pct = Some(p.cpu_usage());
        out.child_threads = p.tasks().map(|t| t.len());
        out.child_rss_mb = Some(p.memory() / 1_048_576);
    }
    out.host_cpu_pct = Some(sys.global_cpu_info().cpu_usage());
    let la = sysinfo::System::load_average();
    // Windows has no load average; sysinfo answers zeros there — say unknown
    // rather than report a busy machine as idle.
    out.host_load_1m = if la.one > 0.0 {
        Some(la.one as f32)
    } else {
        None
    };
    out.free_mem_mb = Some(sys.available_memory() / 1_048_576);
    out.disk_queue = disk_queue_now();
    out
}

#[cfg(unix)]
fn disk_queue_now() -> Option<f32> {
    fn io_ticks() -> Option<Vec<(String, u64)>> {
        let text = std::fs::read_to_string("/proc/diskstats").ok()?;
        let mut v = Vec::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            // major minor name … ios_in_progress ms_doing_io → io_ticks is field 13.
            if f.len() < 13 {
                continue;
            }
            if let Ok(ticks) = f[12].parse::<u64>() {
                v.push((f[2].to_string(), ticks));
            }
        }
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }
    let a = io_ticks()?;
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_millis(250));
    let b = io_ticks()?;
    let elapsed_ms = t0.elapsed().as_millis().max(1) as f64;
    let mut busiest = 0.0f64;
    for (name, ta) in &a {
        if let Some((_, tb)) = b.iter().find(|(n, _)| n == name) {
            let pct = tb.saturating_sub(*ta) as f64 / elapsed_ms * 100.0;
            if pct > busiest {
                busiest = pct;
            }
        }
    }
    Some(busiest as f32)
}

#[cfg(windows)]
fn disk_queue_now() -> Option<f32> {
    // `Current Disk Queue Length` is instantaneous, so one sample is enough.
    // A PowerShell start costs ~1 s: acceptable at a 60 s+ watchdog, but the
    // wait is bounded — a hung perf-counter query must never hang the watchdog.
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-Counter '\\PhysicalDisk(_Total)\\Current Disk Queue Length')\
             .CounterSamples[0].CookedValue",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_string(&mut text);
    }
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn spawn_silence_watchdog(
    cfg: &Config,
    shared: Shared,
    shutdown: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    let port = cfg.rpc_port;
    let clock = node_silence();
    std::thread::spawn(move || {
        let check = Duration::from_secs(env_u64("GPN_SILENCE_CHECK_SECS").unwrap_or(15).max(5));
        // Row 404: how long a wedge may last before the supervisor stops the
        // child so it is restarted. `0` disables the restart (data still logged).
        let restart_after_secs = env_u64("GPN_WEDGE_RESTART_SECS").unwrap_or(900);
        let restart_after = Duration::from_secs(restart_after_secs);
        let mut seen_pid: u32 = 0;
        let mut had_rpc = false;
        let mut prev: Option<SilenceVerdict> = None;
        let mut last_emit_secs: u64 = 0;
        // Restart state for the current episode, cleared when the pid changes.
        let mut restart_sent_for: u32 = 0;
        let mut restart_at: Option<Instant> = None;
        let mut restart_escalated = false;
        while !shutdown.load(Ordering::SeqCst) {
            sleep_steps(&shutdown, check.as_millis() as u64);
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            let (node_up, pid) = {
                let m = shared.lock().unwrap();
                m.get("node").map(|s| (s.up, s.pid)).unwrap_or((false, 0))
            };
            if pid != seen_pid {
                // A new child: forget everything the previous one taught us.
                if restart_sent_for != 0 && restart_sent_for != pid {
                    log_event(
                        "node",
                        &format!("the restart request on pid {restart_sent_for} took effect (new pid {pid})"),
                    );
                }
                seen_pid = pid;
                had_rpc = false;
                prev = None;
                last_emit_secs = 0;
                restart_sent_for = 0;
                restart_at = None;
                restart_escalated = false;
            }
            let rpc_ok = node_up && best_block(port).is_some();
            if rpc_ok {
                had_rpc = true;
            }
            let (silent_for, last_line) = match clock.snapshot() {
                Some(v) => v,
                None => (Duration::ZERO, String::new()),
            };
            let verdict = silence_verdict(node_up, silent_for, had_rpc, rpc_ok);
            let secs = silent_for.as_secs();

            // Row 404 self-repair: a wedge past the grace period is not going to
            // heal itself. Stop the child and let `supervise` respawn it (the
            // same path a crash takes), with the measured evidence in the line.
            if restart_after_secs > 0 && restart_sent_for == 0 {
                if wedge_restart_due(verdict, silent_for, restart_after) {
                    let probe = format_stall_probe(&collect_stall_probe(pid));
                    log_event(
                        "node",
                        &format!(
                            "RESTARTING a node that is not going to heal itself: pid {pid} has \
                             been up but silent for {secs}s with no RPC (threshold \
                             {restart_after_secs}s, GPN_WEDGE_RESTART_SECS=0 disables). \
                             Stopping it so the supervisor starts a fresh one. {probe}"
                        ),
                    );
                    send_term(pid);
                    restart_sent_for = pid;
                    restart_at = Some(Instant::now());
                }
            } else if restart_sent_for == pid && !restart_escalated {
                // A node stuck in exit (box 1, 2026-12-10: `taskkill /F` refused
                // for 5 min) must not leave the supervisor waiting forever.
                if restart_at
                    .map(|t| t.elapsed() >= Duration::from_secs(120))
                    .unwrap_or(false)
                    && pid_alive(pid)
                {
                    log_event(
                        "node",
                        &format!(
                            "pid {pid} did not exit within 120s of the restart request — forcing it"
                        ),
                    );
                    kill_pid_tree(pid);
                    restart_escalated = true;
                }
            }
            let changed = prev != Some(verdict);
            // Wedged/NeverBound repeat every 5 min so a long stall shows its length.
            let due = matches!(verdict, SilenceVerdict::Wedged | SilenceVerdict::NeverBound)
                && secs >= last_emit_secs + 300;
            if verdict != SilenceVerdict::Quiet && (changed || due) {
                let tail = last_line.trim();
                let tail: String = tail.chars().take(180).collect();
                match verdict {
                    SilenceVerdict::Wedged => {
                        // Row 404: the numbers that make the next event
                        // attributable, captured when it fires.
                        let probe = format_stall_probe(&collect_stall_probe(pid));
                        log_event(
                            "node",
                            &format!(
                                "WEDGED: no output for {secs}s and the RPC on :{port} does not \
                                 answer, while pid {pid} is up — the process is stalled, not \
                                 starting. {probe} Last line: {tail}"
                            ),
                        );
                    }
                    SilenceVerdict::SilentRpcOk => log_event(
                        "node",
                        &format!(
                            "silent for {secs}s but the RPC answers (pid {pid}) — a slow block or a \
                             raised log level, not a wedge. Last line: {tail}"
                        ),
                    ),
                    // Row 403: never bound, long past any legitimate start. Name
                    // the cause the measurement showed, not just the symptom —
                    // a predecessor still in exit holds the data-dir lock and the
                    // new child blocks in database open, silently.
                    SilenceVerdict::NeverBound => log_event(
                        "node",
                        &format!(
                            "NEVER BOUND RPC: pid {pid} has been up {secs}s, no output and no \
                             listener on :{port} — this is not a slow start. Check for a \
                             predecessor gpn-node still in exit holding the data-dir lock \
                             (`gpn_node --status`), and for an unreadable/locked base path. \
                             Last line: {tail}"
                        ),
                    ),
                    SilenceVerdict::Quiet => {}
                }
                prev = Some(verdict);
                last_emit_secs = secs;
            } else if verdict == SilenceVerdict::Quiet && changed && prev.is_some() {
                log_event(
                    "node",
                    &format!("output resumed after {secs}s of silence (pid {pid})"),
                );
                prev = Some(verdict);
            }
        }
        log_event("node", "silence watchdog exiting");
    })
}

/// Row 342: name a third-party CUDA client once, from the supervisor itself.
///
/// Measured 2026-12-02 on box 1: ComfyUI (28.86 GB working set) and a ChatGPT
/// on-device model held CUDA contexts on the sealer's RTX 5070 Ti; the sealer
/// fell from 22.6 to 0.3 Mhash/s and the only mention was a rate collapse.
/// This thread probes `nvidia-smi --query-compute-apps` (present on every
/// Windows/Mac/Linux box we ship) every minute, drops our own process tree,
/// logs one line per newly-seen tenant, and stores the report for the
/// dashboard (`gpu_other_clients`). No driver ⇒ no line, no invented tenant.
fn spawn_gpu_tenant_watch(
    shared: Shared,
    shutdown: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let every = Duration::from_secs(env_u64("GPN_GPU_TENANT_SECS").unwrap_or(60).max(15));
        let mut announced: std::collections::BTreeSet<(u32, String)> = Default::default();
        while !shutdown.load(Ordering::SeqCst) {
            let own: Vec<u32> = {
                let m = shared.lock().unwrap();
                let mut v = vec![std::process::id()];
                for st in m.values() {
                    if st.pid > 0 {
                        v.push(st.pid);
                    }
                }
                v
            };
            let report = gpn_agent::gputenant::probe(&own);
            gpn_agent::gputenant::store_report(report.clone());
            if let Some(r) = &report {
                let now: std::collections::BTreeSet<(u32, String)> =
                    r.clients.iter().map(|t| (t.pid, t.name.clone())).collect();
                let fresh: Vec<gpn_agent::gputenant::GpuTenant> = r
                    .clients
                    .iter()
                    .filter(|t| !announced.contains(&(t.pid, t.name.clone())))
                    .cloned()
                    .collect();
                if !fresh.is_empty() {
                    let seen = gpn_agent::gputenant::GpuTenantReport {
                        clients: fresh,
                        total_vram_mb: r.total_vram_mb,
                    };
                    log_event(
                        "gpu",
                        &format!(
                            "a third-party process is holding the card beside the sealer: {} \
                             — a shared card seals at a fraction of its rate; stop it to get the \
                             full card back",
                            seen.summary()
                        ),
                    );
                }
                if now.is_empty() && !announced.is_empty() {
                    log_event(
                        "gpu",
                        "the card is clear again — no third-party CUDA clients",
                    );
                }
                announced = now;
            }
            sleep_steps(&shutdown, every.as_millis() as u64);
        }
        log_event("gpu", "GPU tenant watchdog exiting");
    })
}

/// Sync-stall watchdog ("never silently wedge again"). GPN has no finality, so a
/// node can stay p2p-connected while its best block silently freezes (a
/// state/block request loop → the sync peer bans it → it can't sync from its
/// only peer). If the node's best is unchanged for `GPN_STALL_SECS` (default
/// 300s) while ≥1 peer is connected, log a clear alert and restart the node
/// child (via SIGTERM — the supervisor then restarts it with backoff, and it
/// re-syncs). Normal syncing advances `best` every check, so it never triggers;
/// a node whose RPC isn't answering yet resets the clock rather than counting.
fn spawn_stall_watchdog(
    cfg: &Config,
    shared: Shared,
    shutdown: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    let port = cfg.rpc_port;
    std::thread::spawn(move || {
        let stall = Duration::from_secs(env_u64("GPN_STALL_SECS").unwrap_or(300).max(60));
        let check = Duration::from_secs(env_u64("GPN_STALL_CHECK_SECS").unwrap_or(60).max(10));
        let mut last_best: Option<u64> = None;
        let mut last_change = Instant::now();
        while !shutdown.load(Ordering::SeqCst) {
            sleep_steps(&shutdown, check.as_millis() as u64);
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            match best_block(port) {
                None => {
                    // RPC not ready (starting / restarting) — don't count as stall.
                    last_change = Instant::now();
                }
                Some(b) => {
                    if last_best != Some(b) {
                        last_best = Some(b);
                        last_change = Instant::now();
                    } else if last_change.elapsed() >= stall {
                        let (node_up, pid) = {
                            let m = shared.lock().unwrap();
                            m.get("node").map(|s| (s.up, s.pid)).unwrap_or((false, 0))
                        };
                        let peers = peer_count(port).unwrap_or(0);
                        if node_up && peers >= 1 && pid != 0 {
                            log_event(
                                "watchdog",
                                &format!(
                                    "SYNC STALL: best frozen at #{b} for {}s with {peers} peer(s) connected \
                                     — restarting node child (pid {pid}) to re-sync (GPN has no finality; see \
                                     docs/run-a-node.md)",
                                    last_change.elapsed().as_secs()
                                ),
                            );
                            send_term(pid);
                        } else {
                            log_event(
                                "watchdog",
                                &format!(
                                    "best frozen at #{b} for {}s but peers={peers} node_up={node_up} — not restarting",
                                    last_change.elapsed().as_secs()
                                ),
                            );
                        }
                        // Reset so we don't immediately re-trigger while it restarts.
                        last_change = Instant::now();
                    }
                }
            }
        }
        log_event("watchdog", "stall watchdog exiting");
    })
}

/// Row 446 — **connect-report** watchdog. A node that cannot connect must leave
/// a trace instead of vanishing: when the node is up and has had 0 peers for
/// `connect_report::ZERO_PEER_SECS`, build the report (secrets scrubbed) and
/// queue it to `<base>/connect-report.json`, then POST it to `<AP>/api/node-report`.
/// Pending reports are retried every check until a 2xx answers, so a node that
/// cannot reach the AP still leaves the file for the operator.
fn spawn_connect_report_watch(
    cfg: &Config,
    shared: Shared,
    shutdown: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    let port = cfg.rpc_port;
    let base = cfg.base_path.clone();
    let account = cfg.account.clone();
    let bootnodes = cfg.bootnodes.clone();
    let node_args = cfg.node_args.clone();
    let signer = cfg.signer.clone();
    std::thread::spawn(move || {
        use gpn_agent::connect_report as cr;
        let check = Duration::from_secs(15);
        let repeat = Duration::from_secs(1800);
        let report_path = cr::path_for(&base);
        let log_path = nodelog::path_for(&base, std::env::current_exe().ok().as_deref());
        let pruning_mode = match pruning_plan(&node_args, &base) {
            PruningPlan::Archive | PruningPlan::ArchiveKeep => "archive",
            PruningPlan::Explicit => {
                if node_args.iter().any(|a| a.contains("archive")) {
                    "archive"
                } else {
                    "explicit"
                }
            }
            PruningPlan::LeaveAlone => "default",
        };
        let start = Instant::now();
        let mut zero_since: Option<Instant> = None;
        let mut last_report: Option<Instant> = None;
        let mut last_flush_log: Option<Instant> = None;
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .ok();
        let ap_url = gpn_agent::assign_pull::ap_url_from_env()
            .url()
            .map(str::to_string);
        while !shutdown.load(Ordering::SeqCst) {
            sleep_steps(&shutdown, check.as_millis() as u64);
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            let node_up = {
                let m = shared.lock().unwrap();
                m.get("node").map(|s| s.up).unwrap_or(false)
            };
            if !node_up {
                zero_since = None;
                continue;
            }
            // Retry any queued report first (best effort).
            if let (Some(client), Some(ap)) = (client.as_ref(), ap_url.as_ref()) {
                let url = cr::url_for(ap);
                if let Err(e) = cr::flush(client, &url, &report_path) {
                    let due = last_flush_log
                        .map(|t| t.elapsed() >= Duration::from_secs(600))
                        .unwrap_or(true);
                    if due {
                        log_event(
                            "connect-report",
                            &format!("queued report not yet delivered: {e}"),
                        );
                        last_flush_log = Some(Instant::now());
                    }
                }
            }
            let peers = peer_count(port);
            match peers {
                Some(0) => {
                    let since = *zero_since.get_or_insert_with(Instant::now);
                    let held = since.elapsed().as_secs();
                    let due = last_report.map(|t| t.elapsed() >= repeat).unwrap_or(true);
                    if cr::trigger_for(held, 0) == Some("no-peers") && due {
                        let free_gb = {
                            let d = gpn_agent::disk::disk_space(&base.display().to_string());
                            d.is_known().then(|| d.free_mb as f64 / 1024.0)
                        };
                        let input = cr::ReportInput {
                            node_version: gpn_agent::firstrun::build_version().to_string(),
                            git_sha: gpn_agent::firstrun::git_sha_opt().map(str::to_string),
                            peer_id: None,
                            account: account.clone(),
                            base_path: base.display().to_string(),
                            pruning_mode: pruning_mode.to_string(),
                            peers_seen: 0,
                            last_peer_errors: Vec::new(),
                            last_connect_attempts: bootnodes.clone(),
                            disk_free_gb: free_gb,
                            uptime_secs: start.elapsed().as_secs(),
                            log_tail: cr::read_log_tail(&log_path, cr::LOG_TAIL_LINES),
                        };
                        let report = cr::build_report(
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0),
                            "no-peers",
                            &input,
                            std::slice::from_ref(&signer),
                        );
                        let outcome = match (client.as_ref(), ap_url.as_ref()) {
                            (Some(client), Some(ap)) => {
                                cr::emit(client, &cr::url_for(ap), &report_path, &report)
                            }
                            _ => cr::enqueue(&report_path, &report),
                        };
                        match outcome {
                            Ok(()) => log_event(
                                "connect-report",
                                &format!(
                                    "no peers for {held}s with node up — connect-report sent (trigger=no-peers, file {})",
                                    report_path.display()
                                ),
                            ),
                            Err(e) => log_event(
                                "connect-report",
                                &format!(
                                    "no peers for {held}s with node up — connect-report QUEUED at {}: {e}",
                                    report_path.display()
                                ),
                            ),
                        }
                        last_report = Some(Instant::now());
                    }
                }
                _ => zero_since = None,
            }
        }
        log_event("connect-report", "connect-report watchdog exiting");
    })
}

/// Unconditional kill, used only after a graceful stop was ignored. The DB being
/// discarded is a fork we are about to set aside, so an unclean exit costs
/// nothing we keep.
fn force_kill(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .arg("-KILL")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string(), "/T"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

// --------------------------------------------------------------- self-heal

/// `gpn_snapshot` next to this executable (the release ships them together).
fn snapshot_bin() -> Option<PathBuf> {
    if let Some(p) = env_str("GPN_SNAPSHOT_BIN") {
        return Some(PathBuf::from(p));
    }
    let mut p = std::env::current_exe().ok()?;
    p.set_file_name(if cfg!(windows) {
        "gpn_snapshot.exe"
    } else {
        "gpn_snapshot"
    });
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

/// Stops/starts the node **child this supervisor owns**.
///
/// The CLI's `--apply` path stops a systemd unit instead; both go through
/// `selfheal::perform_recovery`, so the sequence and the ledger are one.
struct SupervisedNode {
    shared: Shared,
    hold: Arc<AtomicBool>,
}

impl SupervisedNode {
    fn node_state(&self) -> (bool, u32) {
        let m = self.shared.lock().unwrap();
        m.get("node").map(|s| (s.up, s.pid)).unwrap_or((false, 0))
    }
}

impl gpn_agent::selfheal::NodeControl for SupervisedNode {
    fn stop(&self) -> Result<(), String> {
        // Hold first: the supervise thread respawns on exit, and a respawn
        // between the stop and the rename would reopen the DB we are moving.
        self.hold.store(true, Ordering::SeqCst);
        let (up, pid) = self.node_state();
        if up && pid != 0 {
            send_term(pid);
        }
        // Escalate once, then give up. Windows `taskkill` without `/F` posts
        // WM_CLOSE, which a console process with no window never sees (box 1,
        // 2026-11-13: the node was still alive 60 s later, so the DB was left
        // alone and the run recorded no recovery). Recovery must never rename a
        // live RocksDB, so the choice is force-kill or refuse.
        let soft = Instant::now() + Duration::from_secs(20);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut forced = false;
        loop {
            let (up_now, _) = self.node_state();
            if !up_now {
                return Ok(());
            }
            if Instant::now() >= deadline {
                self.hold.store(false, Ordering::SeqCst);
                return Err(format!(
                    "node child (pid {pid}) did not stop within 60s — refusing to move a live DB"
                ));
            }
            if !forced && Instant::now() >= soft {
                log_event(
                    "self-heal",
                    &format!("node child (pid {pid}) ignored a graceful stop — forcing"),
                );
                force_kill(pid);
                forced = true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    fn start(&self) -> Result<(), String> {
        // Nothing to spawn: the supervisor thread is parked on `hold` and starts
        // the child the moment it clears.
        self.hold.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// Divergence self-heal (#157): check the signed checkpoint at startup and every
/// [`gpn_agent::selfheal::CHECK_INTERVAL_SECS`], and repair a fork by importing
/// the signed snapshot.
///
/// Why the supervisor owns this: it owns the node process, so it can stop it
/// (recovery must never rename a live RocksDB), and it is the only component
/// that exists on every platform — a Windows box has no systemd unit to stop.
///
/// Gates, in order (all of them default to *doing nothing*):
/// * `GPN_SELF_HEAL=0` disables it outright;
/// * no readable RPC ⇒ no verdict (a starting node is not a forked node);
/// * a GPU job in flight ⇒ skip this tick (never interrupt a job to heal);
/// * unverifiable/unfetchable metadata ⇒ no verdict, reason logged;
/// * genesis mismatch ⇒ never repaired (different network, not a fork);
/// * ledger inside 24 h ⇒ refuse and log (a loop is worse than a fork).
fn spawn_self_heal_watchdog(
    cfg: &Config,
    shared: Shared,
    shutdown: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    // ON by default. There is no launcher line, flag or env var required for a
    // node to be able to repair itself: the signed snapshot URL is compiled in,
    // and `GPN_SELF_HEAL=0` exists only so a debugger can park the loop.
    let enabled = !matches!(
        env_or_lower("GPN_SELF_HEAL").as_deref(),
        Some("0") | Some("false") | Some("off") | Some("no")
    );
    let meta_src = env_str("GPN_SNAPSHOT_META_URL")
        .unwrap_or_else(|| gpn_agent::selfheal::DEFAULT_SNAPSHOT_META_URL.to_string());
    let base = cfg.base_path.clone();
    let rpc = format!("http://127.0.0.1:{}", cfg.rpc_port);
    let check_secs = env_u64("GPN_SELF_HEAL_CHECK_SECS")
        .unwrap_or(gpn_agent::selfheal::CHECK_INTERVAL_SECS)
        .max(60);
    let start_delay = env_u64("GPN_SELF_HEAL_START_SECS").unwrap_or(120);
    let snap = snapshot_bin();
    let snapshot_dir = base.join("snapshots");

    std::thread::spawn(move || {
        if !enabled {
            log_event("self-heal", "disabled (GPN_SELF_HEAL=0)");
            return;
        }
        let Some(bin) = snap else {
            // Not a silent no-op: a node that cannot import a snapshot cannot
            // heal itself, and the operator must know before the fork happens.
            log_event(
                "self-heal",
                "DISABLED: gpn_snapshot is not next to this binary, so a fork could not be \
                 repaired (set GPN_SNAPSHOT_BIN; the release bundle ships it alongside)",
            );
            return;
        };

        let wc = gpn_agent::selfheal::WatchConfig {
            check: gpn_agent::selfheal::CheckConfig {
                rpc,
                base: base.clone(),
                meta_src,
                pubkey_hex: gpn_agent::update::RELEASE_PUBKEY_HEX.to_string(),
                ledger: None,
            },
            snapshot_dir,
            interval_secs: check_secs,
            start_delay_secs: start_delay,
        };
        let control = SupervisedNode {
            shared: shared.clone(),
            hold: hold.clone(),
        };
        let import = move |snapshot: &Path, base: &Path| {
            // The pruning mode is decided by the snapshot's own manifest; what
            // we must NOT do is let a default claim a mode the DB does not have
            // (box 1, 2026-11-13: import stamped `archive` on a 256-constrained
            // DB and the node could never start again).
            let mut cmd = std::process::Command::new(&bin);
            cmd.arg("import")
                .arg("--snapshot")
                .arg(snapshot)
                .arg("--base-path")
                .arg(base);
            let out = cmd
                .output()
                .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
            if out.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "{} import exited {}: {}",
                    bin.display(),
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            }
        };
        let node_up = {
            let shared = shared.clone();
            move || {
                let m = shared.lock().unwrap();
                m.get("node").map(|s| s.up).unwrap_or(false)
            }
        };
        let busy = || gpn_agent::selfheal::job_in_flight();
        let stop = shutdown.clone();
        let sleep = |secs: u64| sleep_steps(&shutdown, secs * 1000);
        let log = |line: &str| {
            // The lib's lines already name themselves (`self-heal: …`,
            // `divergence …`); do not stutter the tag.
            let line = line.strip_prefix("self-heal: ").unwrap_or(line);
            log_event("self-heal", line)
        };
        gpn_agent::selfheal::watch(wc, &control, &import, &node_up, &busy, &stop, &sleep, &log);
    })
}

/// Lower-cased env value (`None` when unset/empty).
fn env_or_lower(k: &str) -> Option<String> {
    std::env::var(k)
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
}

fn status_line(cfg: &Config, shared: &Shared) -> String {
    let m = shared.lock().unwrap();
    let mut parts: Vec<String> = Vec::new();
    for label in [
        "node",
        "heartbeat",
        "provider",
        "diffuse",
        "ml",
        "finetune",
        "ap",
    ] {
        if let Some(st) = m.get(label) {
            if st.up {
                parts.push(format!("{label}=up(pid {})", st.pid));
            } else if st.last_exit == Some(NODE_EXIT_NOT_DIALABLE) {
                parts.push(format!(
                    "{label}=down(not dialable, restarts {})",
                    st.restarts
                ));
            } else {
                parts.push(format!("{label}=down(restarts {})", st.restarts));
            }
        }
    }
    let mut line = format!("[status] children={}", parts.len());
    for p in &parts {
        line.push(' ');
        line.push_str(p);
    }
    match best_block(cfg.rpc_port) {
        Some(b) => line.push_str(&format!(" best=#{b}")),
        None => line.push_str(" best=?"),
    }
    line
}

// ─────────────────────────────────────────────────────────────────────────────
// Local dashboard (--gui) + idle control verbs
// ─────────────────────────────────────────────────────────────────────────────

/// GPU name + VRAM as one-line strings for the dashboard.
///
/// `GPUMonitor` falls back to a placeholder when no tool answers, so an
/// "Unknown GPU" is reported as *not detected* rather than as hardware.
fn gpu_summary() -> (String, String, f64) {
    let Ok(mon) = gpn_agent::gpu::GPUMonitor::new() else {
        return ("not detected".into(), String::new(), 0.0);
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
        _ => ("not detected".into(), String::new(), 0.0),
    }
}

/// Row 337: which backend the **chain node** is sealing with, from the record it
/// writes at `<base>/miner-backend.json` (or `<base>/node/miner-backend.json`).
/// A missing record is "unknown" — never a guessed "cpu" or "opencl".
fn miner_backend_doc(base: &std::path::Path) -> serde_json::Value {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok();
    let raw = read(base.join("miner-backend.json"))
        .or_else(|| read(base.join("node").join("miner-backend.json")));
    parse_miner_backend(raw.as_deref())
}

/// Pure half of [`miner_backend_doc`], so the absent-record case has a test.
fn parse_miner_backend(raw: Option<&str>) -> serde_json::Value {
    use serde_json::{json, Value};
    let Some(v) = raw.and_then(|t| serde_json::from_str::<Value>(t).ok()) else {
        return json!({
            "backend": "unknown",
            "cause": "no record",
            "gpu_present": Value::Null,
        });
    };
    json!({
        "backend": v.get("backend").cloned().unwrap_or(json!("unknown")),
        "cause": v.get("cause").cloned().unwrap_or(json!("unknown")),
        "gpu_present": v.get("gpu_present").cloned().unwrap_or(Value::Null),
        "kernel_driver": v.get("kernel_driver").cloned().unwrap_or(Value::Null),
        "userspace_driver": v.get("userspace_driver").cloned().unwrap_or(Value::Null),
        "as_of": v.get("at").cloned().unwrap_or(Value::Null),
    })
}

/// Models the local ollama reports as present (best effort, short timeout —
/// the dashboard must never hang on a slow engine).
fn ollama_models(ollama_url: &str) -> Vec<String> {
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(700))
        .build()
    else {
        return Vec::new();
    };
    let url = format!("{}/api/tags", ollama_url.trim_end_matches('/'));
    let Ok(resp) = client.get(url).send() else {
        return Vec::new();
    };
    let Ok(v) = resp.json::<serde_json::Value>() else {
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

/// Did the previous status tick see a job running? Used to notice the moment a
/// job FINISHES (the yield flag goes away), which is the only signal an idle
/// tick can give that work was actually served.
static CANARY_JOB_WAS_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Maintain this node's canary proof (row 275).
///
/// Only runs in canary mode. The proof says two things and both must be true
/// before the fleet is released: the canary is RUNNING the new version
/// (`ok`, stamped the first tick after the restart) and the canary has SERVED A
/// JOB on it (`job_served`, set when the GPU yield flag goes from held to
/// released). Publishing the file is `scripts/canary-publish.sh`; this function
/// only ever writes the local report, so a node that can't publish says nothing
/// rather than lying to the fleet.
fn canary_tick(cfg: &Config, job_running: bool) {
    use std::sync::atomic::Ordering;
    if !cfg.canary {
        return;
    }
    let dir = cfg.update_dir();
    let me = env!("CARGO_PKG_VERSION");
    let prev = update::read_canary_report(&dir);
    let mut st = match &prev {
        // A report for the version we are running: keep its history.
        Some(p) if p.version.trim() == me => p.clone(),
        // First tick on a new version: this IS the confirmation.
        _ => {
            log_event(
                "update",
                &format!(
                    "canary: confirmed running {me} — proof will be publishable once a job is served"
                ),
            );
            update::CanaryState {
                version: me.to_string(),
                ok: true,
                job_served: false,
                confirmed_at: update::now_unix(),
                failed_at: 0,
                reason: String::new(),
            }
        }
    };
    let was_running = CANARY_JOB_WAS_RUNNING.swap(job_running, Ordering::SeqCst);
    if was_running && !job_running && !st.job_served {
        st.job_served = true;
        log_event(
            "update",
            &format!("canary: served a job on {me} — the proof is now green (publish it to release the fleet)"),
        );
    }
    if prev.as_ref() != Some(&st) {
        if let Err(e) = update::write_canary_report(&dir, &st) {
            log_event("update", &format!("canary: could not write the proof: {e}"));
        }
    }
}

/// The JSON document behind `GET /api/status`.
fn status_doc(cfg: &Config, shared: &Shared) -> serde_json::Value {
    use serde_json::json;

    let children: Vec<serde_json::Value> = {
        let m = shared.lock().unwrap();
        let order = [
            "node",
            "heartbeat",
            "provider",
            "diffuse",
            "ml",
            "finetune",
            "ap",
        ];
        order
            .iter()
            .filter_map(|label| m.get(label).map(|st| (label, st)))
            .map(|(label, st)| {
                json!({
                    "label": label,
                    "up": st.up,
                    "pid": st.pid,
                    "restarts": st.restarts,
                    "detail": if st.up { String::new() } else {
                        match st.last_exit {
                            Some(NODE_EXIT_NOT_DIALABLE) => "not dialable (restarting)".to_string(),
                            Some(c) => format!("exit {c} · restarts {}", st.restarts),
                            None => format!("restarts {}", st.restarts),
                        }
                    },
                })
            })
            .collect()
    };

    let node_up = {
        let m = shared.lock().unwrap();
        m.get("node").map(|s| s.up).unwrap_or(false)
    };
    // Row 385: `peers` is the network service's live count; `system_health`'s
    // sync-session count is reported beside it as `peers_sync`.
    let sync = health(cfg.rpc_port);
    let peers_sync = sync.map(|(s, _)| s);
    let syncing = sync.map(|(_, sy)| sy).unwrap_or(false);
    let peers = gpn_agent::nodestatus::live_peers(cfg.rpc_port).or(peers_sync);
    let best = best_block(cfg.rpc_port);
    let idle = gpn_agent::idle::current();
    let idle_active = idle.is_some();
    // Mining is on when the node is up, not idle, and not in version standby.
    let mining = node_up && !idle_active && !cfg.standby;
    let (gpu, vram, vram_gb) = gpu_summary();
    // One GPU, one job: the provider holds this flag for a job's whole duration.
    let job_running = gpn_agent::gpu_yield::yield_flag_path().exists();
    // Row 275: the canary proves itself in two steps — running the new version,
    // then serving a job on it. This sees both from the same status tick.
    canary_tick(cfg, job_running);
    let job = if job_running {
        json!({"kind": "ai job", "id": null, "model": ""})
    } else {
        serde_json::Value::Null
    };
    // Item #212: the same persisted day ledger, keyed on this node's base path.
    let (earnings, earnings_note) =
        match gpn_agent::nodestatus::account_snapshot(cfg.rpc_port, &cfg.account) {
            Some((balance, nonce)) => gpn_agent::earnings::sample(
                &cfg.base_path,
                gpn_agent::earnings::now_ms(),
                balance,
                nonce,
            ),
            None => (
                None,
                "no figure: the node did not answer a balance read".to_string(),
            ),
        };
    let earnings_value = earnings.map_or(serde_json::Value::Null, |b| json!(b));

    json!({
        "node": if node_up { "up" } else { "down" },
        "peers": peers,
        // Row 385: live count plus the sync engine's own count beside it.
        "peers_live": peers,
        "peers_sync": peers_sync,
        "syncing": syncing,
        "best": best,
        "mining": mining,
        "standby": cfg.standby,
        "gpu": gpu,
        "vram": vram,
        // Nominal card VRAM in GB — the second-coin fit rule is computed from
        // this in the dashboard (row 294: an unfit card is never offered a coin).
        "gpu_vram_gb": vram_gb,
        // Row 337: the miner's own account of its backend (cpu/opencl), the
        // cause when it is not the intended one, and the NVIDIA version pair
        // when that pair is the reason. Read from the node's record file.
        "miner_backend": miner_backend_doc(&cfg.base_path),
        // Row 342: every process holding a CUDA context that is not ours, with
        // its VRAM share. `measured: false` means the driver could not be
        // asked — never read as "the card is clear".
        "gpu_other_clients": gpn_agent::gputenant::cached_doc(),
        "current_job": job,
        "models": ollama_models(&cfg.ollama),
        "children": children,
        // Is this box actually receiving AI work? Derived from the pull loop's
        // own 2xx evidence, never guessed — see assign_pull::serving_status.
        "serving": gpn_agent::assign_pull::serving_status(
            gpn_agent::assign_pull::unix_now()
        ),
        "chain": cfg.chain,
        "rpc_port": cfg.rpc_port,
        "account": cfg.account,
        // Row 430: the completed auto-rekey (old address + new PQ identity),
        // null before any rekey — the dashboard shows it only when present.
        "pq_rekey": gpn_agent::pq::read_rekey_record(&cfg.base_path),
        // Item #212: a chain-observed figure with its source and window, or a
        // dash plus the reason. Never a fabricated number.
        "earnings_today": earnings_value,
        "earnings_source": "chain",
        "earnings_window": gpn_agent::earnings::WINDOW_LABEL,
        "earnings_note": earnings_note,
        // Item #211 (b): the total an operator actually asks for. Same read as
        // the fleet dashboard uses, so both panels say the same number.
        "total_balance": gpn_agent::nodestatus::total_balance_gpn(cfg.rpc_port, &cfg.account)
            .map_or(serde_json::Value::Null, |b| json!(b)),
        "balance_note": "free balance on chain, read from this node's RPC",
        "spec": env!("CARGO_PKG_VERSION"),
        // Row 344: the status card shows supervisor, node and latest from three
        // separate sources; `latest` comes from the updater's cached state so a
        // box that has not checked yet shows a dash, not a guess.
        "versions": gpn_agent::nodestatus::versions_doc(
            env!("CARGO_PKG_VERSION"),
            gpn_agent::nodestatus::node_version(cfg.rpc_port).as_deref(),
            update::load_state(&cfg.update_dir())
                .map(|s| s.latest_version)
                .as_deref(),
        ),
    })
}

/// Print the dashboard hint (always one line, so operators discover `--gui`).
fn print_dashboard_hint(cfg: &Config) {
    if cfg.gui {
        asciiprintln!(
            "  dashboard: starting on http://{} (loopback only)",
            cfg.gui_listen
        );
    } else {
        asciiprintln!("{}", gpn_agent::gui::startup_hint("gpn_node"));
    }
}

/// The chain binary (`gpn-node`, hyphen) owns subcommands this supervisor does
/// not have. Passing one here must **fail loudly**, never start a stack: an
/// older `--ensure-node-key` re-exec'd `current_exe()` and left two 4-hour-old
/// parents blocked on `.output()` plus four duplicate providers each (queue
/// #145). Returns the verb when argv[1] is one of the chain binary's verbs.
fn chain_binary_verb(argv: &[String]) -> Option<String> {
    let first = argv.get(1)?.as_str();
    matches!(
        first,
        "key" | "build-spec" | "check-block" | "purge-chain" | "export-blocks" | "import-blocks"
    )
    .then(|| first.to_string())
}

/// `gpn_node idle <minutes>` / `gpn_node resume` — one-shot operator verbs.
///
/// Returns `Some(exit_code)` when a verb was handled (the caller exits), `None`
/// for a normal start. These run **before** the ollama/update gates: pausing the
/// machine must never depend on the network or on a GPU probe.
fn run_control_verb(cfg: &Config, argv: &[String]) -> Option<i32> {
    let pos = argv.iter().position(|a| a == "idle" || a == "resume")?;
    let verb = argv[pos].as_str();
    let path = gpn_agent::idle::idle_path();

    match verb {
        "resume" => {
            let was = gpn_agent::idle::clear_at(&path);
            asciiprintln!(
                "idle: {}",
                if was {
                    "cleared — mining and job claiming resume (the node applies this within a second)"
                } else {
                    "node was already active"
                }
            );
            Some(0)
        }
        "idle" => {
            let minutes: u64 = match argv.get(pos + 1).map(|s| s.parse()) {
                Some(Ok(m)) => m,
                _ => {
                    asciieprintln!(
                        "usage: gpn_node idle <minutes>   (1 … {} = 6 h)",
                        gpn_agent::idle::MAX_IDLE_MINUTES
                    );
                    return Some(2);
                }
            };
            if let Err(e) = gpn_agent::idle::validate_minutes(minutes) {
                asciieprintln!("idle: {e}");
                return Some(2);
            }
            // Safety valve: never idle the only block producer.
            let peers = peer_count(cfg.rpc_port);
            if let Some(why) = gpn_agent::idle::refusal_reason(peers, cfg.force_idle) {
                asciieprintln!("idle: REFUSED — {why}");
                return Some(3);
            }
            match gpn_agent::idle::start_at(&path, minutes, "cli", gpn_agent::idle::now_unix()) {
                Ok(st) => {
                    asciiprintln!(
                        "idle: mining + job claiming paused for {} min (until {}, unix).\n  \
                         the node keeps syncing and serving the chain.\n  \
                         resume with: gpn_node resume   (or the dashboard button)",
                        minutes,
                        st.until
                    );
                    Some(0)
                }
                Err(e) => {
                    asciieprintln!("idle: {e}");
                    Some(2)
                }
            }
        }
        _ => None,
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// main
// ─────────────────────────────────────────────────────────────────────────────

fn build_children(cfg: &Config) -> Vec<ChildSpec> {
    let mut specs = Vec::new();

    // Resolve the access point once: unset → canonical default (the node logs
    // the notice at startup), explicit → authoritative, empty → disabled and
    // forwarded empty so the providers' own one-time warning fires.
    let ap_env = gpn_agent::assign_pull::ap_url_from_env()
        .url()
        .unwrap_or("")
        .to_string();

    // Item 6: a libp2p node key copied from another machine gives BOTH boxes the
    // same peer id — peers dial the wrong host, the directory collapses the two
    // into one entry, and neither can be reached reliably. The key below is the
    // one shipped in the fleet template; warn loudly rather than silently
    // running a duplicate identity.
    if let Some(k) = &cfg.node_key {
        if k.trim() == SHARED_FLEET_NODE_KEY {
            asciieprintln!(
                "[gpn_node] !!!! node key is the SHARED fleet key — this box will advertise the \
                 SAME peer id as any other box using it (peers will dial the wrong host).\n\
                 [gpn_node] Fix: gpn-node key generate-node-key --file ~/.gpn/node-key, then set \
                 GPN_NODE_KEY_FILE=~/.gpn/node-key and unset GPN_NODE_KEY, then restart."
            );
        }
    }

    // A GPN node is always both: mine + serve. Every node starts the chain
    // node/miner, the provider heartbeat, and the provider loop(s).
    {
        let mut argv = vec![cfg.resolve("gpn-node"), "--chain".into(), cfg.chain.clone()];
        // ---- Network backend is PINNED, never left to the platform default.
        // 2026-11-11: our Linux nodes ran litep2p while the Windows build ran
        // rust-libp2p. litep2p expects a Noise handshake immediately; libp2p
        // opens with `/multistream/1.0.0`, so litep2p received 28 bytes it could
        // not parse and closed the connection after writing nothing. Identical
        // versions and spec, no log line on either side, and it kept one box
        // isolated for two days. Pinned on both sides so this cannot recur.
        if std::env::var_os("GPN_NETWORK_BACKEND").is_none() {
            argv.push("--network-backend".into());
            argv.push("libp2p".into());
        }
        // Mining is structural: `gpn-node` is an authority + authoring miner by
        // default (see service::new_full). We deliberately do NOT pass
        // `--force-authoring` here — a plain node launch must mine on its own.
        argv.push("--rpc-port".into());
        argv.push(cfg.rpc_port.to_string());
        if let Some(a) = &cfg.author {
            argv.push(format!("--{a}"));
        }
        if let Some(k) = &cfg.node_key {
            argv.push("--node-key".into());
            argv.push(k.clone());
        } else if let Some(f) = &cfg.node_key_file {
            // Preferred shape: a per-machine key file, generated once with
            // `gpn-node key generate-node-key --file <path>`.
            argv.push("--node-key-file".into());
            argv.push(f.clone());
        }
        // Always pass `--base-path` — the SAME path the DB-existence check
        // uses, so the guard can never inspect a different dir than the node.
        argv.push("--base-path".into());
        argv.push(cfg.base_path.to_string_lossy().into_owned());
        // Same-subnet seeds get a LAN address, computed HERE.
        //
        // 2026-11-06: two boxes on this LAN dialled the seed's PUBLIC address,
        // the router looped it back (hairpin NAT), TCP completed, and libp2p
        // discarded the connection as a self-dial -- so the peer never appeared
        // and both boxes forked away mining alone. Doing this at runtime (not in
        // the installer) means auto-updated machines get it too: the launcher's
        // bootnode list is never rewritten by an update.
        for bn in same_subnet_bootnodes(&cfg.bootnodes) {
            argv.push("--bootnodes".into());
            argv.push(bn);
        }
        for bn in &cfg.bootnodes {
            argv.push("--bootnodes".into());
            argv.push(bn.clone());
        }
        for rp in &cfg.reserved_peers {
            argv.push("--reserved-nodes".into());
            argv.push(rp.clone());
        }
        // Explicit URLs replace the node's built-in default; leaving the list
        // empty lets gpn-node use https://gpncoin.ai/seeds.json on its own.
        for url in &cfg.bootnodes_url {
            argv.push("--bootnodes-url".into());
            argv.push(url.clone());
        }
        if let Some(pa) = &cfg.public_addr {
            argv.push("--public-addr".into());
            argv.push(pa.clone());
        }
        // Below `min_version`: stay synced, but do not announce and (via
        // GPN_STANDBY) do not mine. An outdated node must never be able to
        // gossip itself as a peer or seal a block the network rejects.
        if cfg.standby {
            argv.push("--no-seed".into());
            argv.push("--no-discoverable".into());
        }

        // ── Sync-robustness defaults (see docs/run-a-node.md, "node connected
        //    but not syncing"). GPN has NO finality gadget (finalized head stays
        //    #0). That breaks the two things a node relies on to sync:
        //      * the *finality-relative* default pruning (state-pruning=256,
        //        blocks-pruning=archive-canonical) discards state/bodies almost
        //        immediately, so a peer that asks for them gets nothing →
        //        "State already discarded" → the peer bans us → best freezes; and
        //      * the fast/warp sync modes need a finalized block for their proof.
        //    So we default to the one reliable combination and keep it
        //    overridable (GPN_NODE_ARGS / node_args wins):
        //      --sync full
        //      --state-pruning archive --blocks-pruning archive
        //    Archive is cheap here (~0.4 GB testnet DB) and is the only mode that
        //    never discards served state on a chain with no finality.
        //
        //    CAVEAT: Substrate locks the state-pruning mode into the DB at first
        //    creation; requesting `archive` on a legacy `256` DB HARD-FAILS
        //    ("Incompatible pruning modes"). So apply the archive default only to
        //    a FRESH db dir, or to a dir WE previously created with archive (a
        //    `.gpn-pruning-archive` marker). On any legacy/unknown existing DB we
        //    request NO pruning flags (fall back to the node's compiled defaults,
        //    which match the stored mode) and warn — the node must never
        //    crash-loop on `Incompatible pruning modes`.
        // Pruning is applied in `build_command`, at every spawn, against the DB
        // that exists then (see `ChildSpec::prune_base`).
        let explicit_pruning = has_flag(&cfg.node_args, "--state-pruning")
            || has_flag(&cfg.node_args, "--blocks-pruning")
            || has_flag(&cfg.node_args, "--pruning");
        if !has_flag(&cfg.node_args, "--sync") {
            argv.push("--sync".into());
            argv.push("full".into());
        }

        argv.extend(cfg.node_args.iter().cloned());

        let mut envs = Vec::new();
        if !cfg.account.is_empty() {
            envs.push(("GPN_PAYOUT_ACCOUNT".to_string(), cfg.account.clone()));
        }
        envs.push(("GPN_SIGNER".to_string(), cfg.signer.clone()));
        if cfg.standby {
            envs.push(("GPN_STANDBY".to_string(), "1".to_string()));
        }

        specs.push(ChildSpec {
            label: "node",
            prefix: "[node]",
            argv,
            envs,
            prune_base: Some(cfg.base_path.clone()),
            explicit_pruning,
            prune_learn: Some(Arc::new(PruneLearning::default())),
        });
    }

    {
        // Heartbeat (:8093): advertises capability + load to the scheduler.
        // Advertise EVERY capability this node serves so the scheduler routes
        // LLM/image/video/ML/fine-tune jobs to it. One GPU still runs one job
        // at a time (mutual exclusion), but the node is equipped for them all.
        let mut caps: Vec<&str> = vec!["LLMInference"];
        if cfg.diffusion {
            caps.push("ImageGeneration");
            caps.push("VideoGeneration");
        }
        if cfg.audio {
            // Item #202: speech is served by the same media provider process
            // (one GPU, one artifact channel), so it rides the diffusion child.
            caps.push("AudioGeneration");
        }
        if cfg.ml {
            caps.push("MLInference");
        }
        if cfg.finetune {
            caps.push("FineTuning");
        }
        let mut argv = vec![
            cfg.resolve("gpn_provider_status"),
            "--listen".into(),
            cfg.listen.clone(),
            "--gflops".into(),
            cfg.gflops.to_string(),
            "--capacity".into(),
            cfg.capacity.to_string(),
            "--ollama".into(),
            cfg.ollama.clone(),
            "--capabilities".into(),
            caps.join(","),
        ];
        if !cfg.account.is_empty() {
            argv.push("--address".into());
            argv.push(cfg.account.clone());
        }
        // The heartbeat reads the node's libp2p peer-id over the node RPC.
        // Pass the configured endpoint explicitly (GPN_ENDPOINT) — the child
        // otherwise falls back to ws://127.0.0.1:9944, which is wrong when the
        // node's RPC runs on a non-default port (e.g. box #2 uses 9945).
        if !cfg.endpoint.is_empty() {
            argv.push("--endpoint".into());
            argv.push(cfg.endpoint.clone());
        }
        let mut envs = Vec::new();
        if !cfg.assign_token.is_empty() {
            envs.push(("GPN_ASSIGN_TOKEN".to_string(), cfg.assign_token.clone()));
        }
        // Signed push heartbeat (NAT-friendly liveness): the status process
        // signs with this node's account key and POSTs to the AP. Both are the
        // same resolved values the provider children already get.
        envs.push(("GPN_SIGNER".to_string(), cfg.signer.clone()));
        envs.push(("GPN_AP_URL".to_string(), ap_env.clone()));
        // Row 446: the heartbeat-refused connect-report is queued at
        // `<base>/connect-report.json`; give the child the SAME resolved base
        // the node ended up with (a --base-path / config-file node is not the
        // ~/.gpn default, and the report landed in the default dir without it).
        envs.push((
            "GPN_BASE_PATH".to_string(),
            cfg.base_path.to_string_lossy().into_owned(),
        ));
        specs.push(ChildSpec {
            label: "heartbeat",
            prefix: "[heartbeat]",
            argv,
            envs,
            prune_base: None,
            prune_learn: None,
            explicit_pruning: false,
        });

        // Provider loop: claims + runs + settles assigned jobs.
        let node_base_env = cfg.base_path.to_string_lossy().into_owned();
        let mut penvs = vec![
            ("OLLAMA_URL".to_string(), cfg.ollama.clone()),
            ("SIGNER_URI".to_string(), cfg.signer.clone()),
            // Row 440: the identity check reads the same base path the node
            // writes, so a scratch base-path node is checked against its own file.
            ("GPN_BASE_PATH".to_string(), node_base_env.clone()),
            // One resolved AP URL for the whole supervision tree. Resolved here
            // (unset → canonical) rather than in each child so the "defaulting"
            // line is logged ONCE by the node, not five times; an explicit
            // `GPN_AP_URL=` is forwarded as empty so the children warn (a node
            // that will not serve must say so, not quietly re-default).
            ("GPN_AP_URL".to_string(), ap_env.clone()),
        ];
        if let Some(pe) = &cfg.provider_endpoint {
            penvs.push(("GPN_PROVIDER_ENDPOINT".to_string(), pe.clone()));
        }
        specs.push(ChildSpec {
            label: "provider",
            prefix: "[provider]",
            argv: vec![
                cfg.resolve("gpn_llm_provider"),
                cfg.endpoint.clone(),
                cfg.signer.clone(),
                cfg.poll_ms.to_string(),
            ],
            envs: penvs,
            prune_base: None,
            prune_learn: None,
            explicit_pruning: false,
        });

        if cfg.diffusion {
            if optional_provider_available(cfg, "gpn_diffusion_provider") {
                specs.push(ChildSpec {
                    label: "diffuse",
                    prefix: "[diffuse]",
                    argv: vec![
                        cfg.resolve("gpn_diffusion_provider"),
                        cfg.endpoint.clone(),
                        cfg.signer.clone(),
                        cfg.diffusion_poll_ms.to_string(),
                    ],
                    envs: vec![
                        ("SIGNER_URI".to_string(), cfg.signer.clone()),
                        ("GPN_AP_URL".to_string(), ap_env.clone()),
                        ("GPN_BASE_PATH".to_string(), node_base_env.clone()),
                        // Item #202: the media provider only SERVES speech when
                        // this box advertises the engine, and that engine's
                        // interpreter is a venv path, not the system python3.
                        (
                            "GPN_AUDIO".to_string(),
                            if cfg.audio {
                                "1".to_string()
                            } else {
                                "0".to_string()
                            },
                        ),
                    ],
                    prune_base: None,
                    prune_learn: None,
                    explicit_pruning: false,
                });
            } else {
                log_event(
                    "diffuse",
                    "gpn_diffusion_provider not found — image/video capability DISABLED on this node \n                     (node + other providers stay healthy). Install the provider binary or set GPN_DIFFUSION=0 to silence this.",
                );
            }
        }

        // ML-inference provider (job type `MLInference`) — ON by default.
        if cfg.ml {
            if optional_provider_available(cfg, "gpn_ml_provider") {
                specs.push(ChildSpec {
                    label: "ml",
                    prefix: "[ml]",
                    argv: vec![
                        cfg.resolve("gpn_ml_provider"),
                        cfg.endpoint.clone(),
                        cfg.signer.clone(),
                        cfg.ml_poll_ms.to_string(),
                    ],
                    envs: vec![
                        ("SIGNER_URI".to_string(), cfg.signer.clone()),
                        ("OLLAMA_URL".to_string(), cfg.ollama.clone()),
                        ("GPN_AP_URL".to_string(), ap_env.clone()),
                        ("GPN_BASE_PATH".to_string(), node_base_env.clone()),
                    ],
                    prune_base: None,
                    prune_learn: None,
                    explicit_pruning: false,
                });
            } else {
                log_event(
                    "ml",
                    "gpn_ml_provider not found — ML-inference capability DISABLED on this node \n                     (node + other providers stay healthy). Install the provider binary or set GPN_ML=0 to silence this.",
                );
            }
        }

        // Fine-tune provider (job type `FineTuning`) — ON by default.
        if cfg.finetune {
            if optional_provider_available(cfg, "gpn_finetune_provider") {
                specs.push(ChildSpec {
                    label: "finetune",
                    prefix: "[finetune]",
                    argv: vec![
                        cfg.resolve("gpn_finetune_provider"),
                        cfg.endpoint.clone(),
                        cfg.signer.clone(),
                        cfg.finetune_poll_ms.to_string(),
                    ],
                    envs: vec![
                        ("SIGNER_URI".to_string(), cfg.signer.clone()),
                        ("GPN_AP_URL".to_string(), ap_env.clone()),
                        ("GPN_BASE_PATH".to_string(), node_base_env.clone()),
                    ],
                    prune_base: None,
                    prune_learn: None,
                    explicit_pruning: false,
                });
            } else {
                log_event(
                    "finetune",
                    "gpn_finetune_provider not found — fine-tune capability DISABLED on this node \n                     (node + other providers stay healthy). Install the provider binary or set GPN_FINETUNE=0 to silence this.",
                );
            }
        }
    }

    // Row 450: every node is an access point. The supervisor runs the
    // `gpn_scheduler` child on this box — loopback by default (the operator's
    // own gate to the network: no token, OpenAI-compatible on :8092), all
    // interfaces only when the node is dialable so the directory can publish
    // its URL. The binary ships in the release bundle; if it is absent we
    // warn and the node keeps mining/serving (same rule as optional providers).
    if cfg.ap {
        if optional_provider_available(cfg, "gpn_scheduler") {
            let listen = ap_listen_addr(&cfg.ap_listen, &dialability_state_path());
            specs.push(ChildSpec {
                label: "ap",
                prefix: "[ap]",
                argv: vec![
                    cfg.resolve("gpn_scheduler"),
                    "--listen".into(),
                    listen,
                    "--signer-uri".into(),
                    cfg.signer.clone(),
                    "--endpoint".into(),
                    cfg.endpoint.clone(),
                ],
                envs: vec![
                    (
                        "GPN_BASE_PATH".to_string(),
                        cfg.base_path.to_string_lossy().into_owned(),
                    ),
                    ("GPN_AP_URL".to_string(), ap_env.clone()),
                ],
                prune_base: None,
                prune_learn: None,
                explicit_pruning: false,
            });
        } else {
            log_event(
                "ap",
                "gpn_scheduler not found — this node will not serve an access point \n                     (node + providers stay healthy). Install the bundle or set GPN_AP=0 to silence this.",
            );
        }
    }

    specs
}

/// Port every node's own access point binds (`:8092` everywhere, row 450).
const AP_PORT: u16 = 8092;
/// Loopback bind for a leaf node (the operator's personal gate to the network).
const AP_LOOPBACK_LISTEN: &str = "127.0.0.1:8092";
/// All-interfaces bind for a dialable node (the directory publishes its URL).
const AP_PUBLIC_LISTEN: &str = "0.0.0.0:8092";

/// Where the dialability record lives — `$GPN_DIALABILITY_STATE`, else
/// `$HOME/.gpn/dialability.json` (the same path `gpn-node` writes).
fn dialability_state_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_DIALABILITY_STATE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".gpn").join("dialability.json")
}

/// `true` when the dialability record says `"dialable": true`.
fn dialable_record(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("dialable").and_then(|d| d.as_bool()))
        .unwrap_or(false)
}

/// Listen address for the node's own access point: an explicit setting wins;
/// otherwise loopback, and all interfaces only when the node is dialable.
fn ap_listen_addr(explicit: &str, dialability_path: &Path) -> String {
    let e = explicit.trim();
    if !e.is_empty() {
        return e.to_string();
    }
    if dialable_record(dialability_path) {
        AP_PUBLIC_LISTEN.to_string()
    } else {
        AP_LOOPBACK_LISTEN.to_string()
    }
}

/// Is an *optional* provider binary present (in `bin_dir`, or on `$PATH`)?
///
/// A missing optional provider must be **non-fatal**: we log a clear warning
/// and simply don't start that child, rather than crash-loop it. The node and
/// its other providers stay fully healthy — a box without (say) the diffusion
/// binary still mines and serves LLM/ML/fine-tune jobs.
fn optional_provider_available(cfg: &Config, name: &str) -> bool {
    if cfg.bin_dir.join(name).is_file() {
        return true;
    }
    if cfg.bin_dir.join(format!("{name}.exe")).is_file() {
        return true;
    }
    on_path(name)
}

/// Whether `name` (or `name.exe`) resolves on `$PATH`.
fn on_path(name: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(name).is_file() || dir.join(format!("{name}.exe")).is_file() {
                return true;
            }
        }
    }
    false
}

/// What `--ref` looked like on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RefArg {
    /// `--ref CODE` / `--ref=CODE`.
    Code(String),
    /// A bare `--ref` with nothing after it.
    MissingValue,
}

/// Find `--ref CODE` or `--ref=CODE` in a full `argv` (index 0 is skipped).
///
/// The LAST occurrence wins, matching the usual "later flags override" rule.
/// Pure: no filesystem, no env — the caller decides whether to store it.
pub(crate) fn ref_from_argv(argv: &[String]) -> Option<RefArg> {
    let mut found: Option<RefArg> = None;
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        if let Some(v) = a.strip_prefix("--ref=") {
            found = Some(RefArg::Code(v.to_string()));
        } else if a == "--ref" {
            match argv.get(i + 1) {
                Some(v) => {
                    found = Some(RefArg::Code(v.clone()));
                    i += 1;
                }
                None => found = Some(RefArg::MissingValue),
            }
        }
        i += 1;
    }
    found
}

/// Record the `--ref` code, once, at `path`.
///
/// This is deliberately **non-fatal** in every direction: a code that is
/// already set, malformed, or an unwritable prefix only produces a log line — a
/// referral never stops a node from starting. Write-once lives in
/// [`gpn_agent::referral::write_once`], so a second `--ref` cannot rewrite the
/// first.
fn apply_ref_arg(argv: &[String], path: &std::path::Path) {
    use gpn_agent::referral::{write_once, WriteOutcome};
    let arg = match ref_from_argv(argv) {
        Some(a) => a,
        None => return,
    };
    let raw = match arg {
        RefArg::Code(c) => c,
        RefArg::MissingValue => {
            asciieprintln!(
                "[referral] --ref needs a code (GPN… or 4-32 chars [A-Za-z0-9_-]) — continuing without a referral"
            );
            return;
        }
    };
    // `--ref CODE@ADDRESS` (row 223): the address is the REFERRER's, and it is
    // what lets the access point recompute the code instead of trusting it.
    // Stored beside the code, also write-once, so a later flag cannot re-point
    // the attribution at a different wallet.
    let (raw, ref_address) = match raw.split_once('@') {
        Some((code, addr)) => (code.to_string(), Some(addr.trim().to_string())),
        None => (raw, None),
    };
    // A `GPN…` code must parse (including its checksum) before it is stored:
    // a typo that got past it would attribute the install to a wallet that
    // does not exist, and the checksum exists precisely to catch that here.
    if let Err(
        e @ (gpn_agent::referral::CodeError::BadLength(_)
        | gpn_agent::referral::CodeError::BadChar(_)
        | gpn_agent::referral::CodeError::Checksum { .. }),
    ) = gpn_agent::referral::parse_code(&raw)
    {
        asciieprintln!("[referral] invalid code '{raw}': {e} — continuing WITHOUT a referral");
        return;
    }

    if let Some(addr) = ref_address.as_deref() {
        let valid_address = gpn_agent::firstrun::ss58_to_public(addr).is_ok();
        let derived_ok = match gpn_agent::referral::derive_code(addr) {
            Ok(expect) => gpn_agent::referral::parse_code(&raw)
                .map(|c| c == expect)
                .unwrap_or(false),
            Err(_) => false,
        };
        if !valid_address {
            asciieprintln!(
                "[referral] --ref address '{addr}' is not an ss58 account — storing the code only"
            );
        } else if !derived_ok {
            // Not fatal: a legacy typed code has no derivation to check. Say so
            // rather than silently recording an unverifiable pair.
            asciieprintln!(
                "[referral] code '{raw}' does not derive from {addr}; storing both, the access point will mark it invalid_for_address"
            );
        }
        if valid_address {
            let addr_path = gpn_agent::referral::address_path(path);
            match gpn_agent::referral::store_once(&addr_path, addr) {
                Ok(WriteOutcome::Written(a)) => asciiprintln!(
                    "[referral] recorded referrer address '{a}' -> {}",
                    addr_path.display()
                ),
                Ok(WriteOutcome::AlreadySet(a)) => asciiprintln!(
                    "[referral] referrer address already set to '{a}'; ignoring '{addr}'"
                ),
                Ok(WriteOutcome::Invalid(e)) => {
                    asciieprintln!("[referral] unusable referrer address: {e}")
                }
                Err(e) => asciieprintln!("[referral] could not write {}: {e}", addr_path.display()),
            }
        }
    }
    match write_once(path, &raw) {
        Ok(WriteOutcome::Written(code)) => asciiprintln!(
            "[referral] recorded '{code}' -> {} (write-once; used for the mainnet testnet-participation allocation)",
            path.display()
        ),
        Ok(WriteOutcome::AlreadySet(have)) => asciiprintln!(
            "[referral] already set to '{have}'; ignoring --ref '{raw}'"
        ),
        Ok(WriteOutcome::Invalid(e)) => asciieprintln!(
            "[referral] invalid code '{raw}': {e} — continuing WITHOUT a referral"
        ),
        Err(e) => asciieprintln!(
            "[referral] could not write {}: {e} — continuing WITHOUT a referral",
            path.display()
        ),
    }
}

/// `gpn_node --setup` — one-shot bootstrap of the REQUIRED ollama component.
///
/// Installs (if absent), starts `ollama serve` detached, waits for `/api/tags`,
/// and pulls the baseline model(s). Exit 0 when ollama is serving, otherwise
/// [`gpn_agent::ollama::EXIT_NO_OLLAMA`].
fn run_setup(cfg: &Config) -> i32 {
    asciiprintln!("gpn_node --setup — preparing the REQUIRED ollama component");
    asciiprintln!("  endpoint={}", cfg.ollama);

    let opts = ollama::SetupOpts::from_env(&cfg.ollama, true);
    asciiprintln!("  baseline={}", opts.baseline.join(", "));
    let outcome = ollama::ensure(&opts);

    asciiprintln!(
        "  attempted_install={} installed={}",
        outcome.attempted_install,
        outcome.installed
    );
    if outcome.models.is_empty() {
        asciiprintln!("  models: (none reported)");
    } else {
        asciiprintln!("  models: {}", outcome.models.join(", "));
    }

    // Opt-in auto-update: asked once, here, and persisted to the config file.
    // Asked even when ollama failed — the answer is independent of it.
    ask_auto_update(cfg);

    if outcome.serving {
        if outcome.model_ready {
            asciiprintln!("  [ok] {}", outcome.detail);
        } else {
            asciieprintln!(
                "  ! ollama is up, but not every baseline model is present: {}",
                outcome.detail
            );
        }
        asciiprintln!("  setup complete — a normal `gpn_node` start will pass the ollama gate.");
        print_setup_summary(cfg);
        0
    } else {
        exit_report::emit(
            ExitKind::NO_OLLAMA,
            format!(
                "ollama is required but not reachable at {} — {}",
                cfg.ollama, outcome.detail
            ),
            "gpn_node --setup  (installs, starts and pulls the baseline model; \
             Windows: winget install Ollama.Ollama · Linux: scripts/install-ollama.sh)",
        )
    }
}

/// The last thing `--setup` prints: what is configured, what is automatic, and
/// the one command to run next. The dialability sentence is the actionable one
/// from the NOT-DIALABLE notice, reduced to what a fresh install needs.
fn print_setup_summary(cfg: &Config) {
    asciiprintln!("\n  node data   : {}", cfg.base_path.display());
    asciiprintln!("  chain spec  : {}", cfg.chain);
    match gpn_agent::firstrun::ss58_of(&cfg.signer) {
        Ok(addr) => asciiprintln!("  wallet      : {addr}"),
        Err(_) => asciiprintln!("  wallet      : {} (dev URI)", cfg.signer),
    }
    asciiprintln!("  payout      : {}", cfg.account);
    // Item #211 (a): one RPC read, so a fresh install can see what it has
    // without running anything else. Unreadable is a dash, never a 0.
    let balance = if cfg.account.trim().is_empty() {
        None
    } else {
        gpn_agent::chain::read_balance_blocking(&cfg.endpoint, &cfg.account, Duration::from_secs(3))
            .ok()
            .map(|i| i.balance)
    };
    asciiprintln!("  balance     : {}", balance_summary_line(balance));
    asciiprintln!(
        "  public addr : {}",
        cfg.public_addr.as_deref().unwrap_or("<auto>")
    );
    asciiprintln!(
        "\n  Network reachability is automatic: configured address -> public-IP detection -> \
         UPnP/NAT-PMP port mapping (on by default). If UPnP is disabled on your router, \
         forward TCP 30333 to this machine — the node prints the exact rule if it cannot get in."
    );
    asciiprintln!(
        "\n  Updates: {}. A node below the published minimum version refuses to mine\n  \
         (it keeps syncing). Auto-update is opt-in: GPN_AUTO_UPDATE=1 or the\n  \
         `auto_update = true` config key; see docs/updates.md.",
        if cfg.auto_update {
            "auto-update ON"
        } else {
            "manual"
        }
    );
    asciiprintln!("\n  Start the node:  {}\n", exe_hint());
}

/// The `balance` row of the install summary (item #211 (a)): the number, or an
/// explicit dash that names the one command that asks again. Never `0`.
fn balance_summary_line(balance: Option<f64>) -> String {
    match balance {
        Some(b) => format!("{b:.6} GPN (free, on chain)"),
        None => {
            "— (no balance read; is the node running? `gpn_wallet balance` asks again)".to_string()
        }
    }
}

/// `./gpn_node` (Unix) / `gpn_node.exe` (Windows) for the final hint.
fn exe_hint() -> &'static str {
    if cfg!(windows) {
        "gpn_node.exe"
    } else {
        "./gpn_node"
    }
}

/// The REQUIRED-ollama gate, run on every start.
///
/// Probes `GPN_OLLAMA`; if missing, attempts the automated bootstrap (unless
/// `GPN_OLLAMA_SETUP=0`). If ollama is still unreachable and
/// `GPN_REQUIRE_OLLAMA` is on (the default), the node **refuses to start** —
/// it never silently runs miner-only.
fn enforce_ollama_gate(cfg: &Config) -> i32 {
    let require = ollama::require_ollama(env_str("GPN_REQUIRE_OLLAMA").as_deref());
    let opts = ollama::SetupOpts::from_env(&cfg.ollama, false);
    let outcome = ollama::ensure(&opts);

    match ollama::gate(require, outcome.serving) {
        ollama::GateDecision::Allow => {
            asciiprintln!("  ollama: {}", outcome.detail);
            0
        }
        ollama::GateDecision::AllowDegraded => {
            asciieprintln!(
                "\n  ! ollama NOT reachable at {} and GPN_REQUIRE_OLLAMA=0 — starting in DEGRADED mode:",
                cfg.ollama
            );
            asciieprintln!("      the node will MINE, but it CANNOT serve LLM jobs.");
            asciieprintln!(
                "      Startup will not be blocked, but this is NOT a supported production node."
            );
            asciieprintln!("      Fix: gpn_node --setup\n");
            0
        }
        ollama::GateDecision::Refuse => exit_report::emit(
            ExitKind::NO_OLLAMA,
            format!(
                "ollama is REQUIRED and is not reachable at {} — {}. \
                 A GPN node is miner AND AI provider; miner-only is not valid.",
                cfg.ollama, outcome.detail
            ),
            "gpn_node --setup  (one-shot install + serve + pull). Special cases only: \
             GPN_REQUIRE_OLLAMA=0 starts degraded (mining, no LLM serving)",
        ),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// First-run proof-of-work onboarding (spec 47)
// ─────────────────────────────────────────────────────────────────────────────

/// Whether this start should attempt onboarding.
///
/// **Owner rule 2026-11-05: testnet and mainnet behave identically** (only
/// governance may differ). So the rule is chain-independent: attempt whenever
/// the account is not registered and no success marker exists. `chain` is kept
/// for diagnostics/symmetry only — behaviour must not depend on it.
fn should_auto_onboard(_chain: &str, marker_exists: bool, explicit: bool) -> bool {
    explicit || !marker_exists
}

/// True once onboarding has nothing left to do: registered already, or now.
/// Only these outcomes write the success marker; a `Failed` or `AlreadyAttested`
/// attempt leaves no marker, so the next start retries.
fn onboard_is_done(outcome: &EntryOutcome) -> bool {
    matches!(
        outcome,
        EntryOutcome::AlreadyRegistered
            | EntryOutcome::Registered
            | EntryOutcome::RegisteredViaFallback
            | EntryOutcome::RegisteredDirect
    )
}

/// Kick off onboarding in the background: the chain node has not started yet,
/// so the flow first waits (bounded) for its RPC.
/// Row 430: automatic ML-DSA-65 rekey of a legacy node wallet (see
/// `gpn_agent::pq::auto_rekey_from_secret`). Runs in the background; a
/// failure never takes the node down and is retried on the next start.
fn spawn_auto_rekey(cfg: Config) {
    if cfg.chain == "dev" || cfg.chain == "local" || cfg.chain.is_empty() {
        return; // throwaway dev chains keep their dev URI
    }
    if cfg.signer.trim().starts_with("//") {
        return; // an explicit dev/fleet URI is not a legacy wallet to rekey
    }
    std::thread::Builder::new()
        .name("gpn-auto-rekey".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    asciieprintln!("[rekey] could not start the auto-rekey runtime: {e}");
                    return;
                }
            };
            let outcome = rt.block_on(async {
                // The chain node is a child that starts after us: wait up to
                // 15 min for its RPC to answer before giving up on this start.
                let mut last = String::new();
                for _ in 0..180 {
                    match gpn_agent::pq::auto_rekey_from_secret(
                        &cfg.endpoint,
                        &cfg.base_path,
                        &cfg.signer,
                    )
                    .await
                    {
                        Ok(o) => return Ok(o),
                        Err(e) => {
                            last = e;
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        }
                    }
                }
                Err(format!("RPC did not answer within 15 min: {last}"))
            });
            match outcome {
                Ok(gpn_agent::pq::AutoRekey::SkippedBeforeSpec56(spec)) => asciiprintln!(
                    "[rekey] skipped: runtime spec {spec} < {} (no PqAccounts pallet yet)",
                    gpn_agent::pq::PQ_ACCOUNTS_SPEC_VERSION
                ),
                Ok(gpn_agent::pq::AutoRekey::AlreadyRekeyed) => {
                    asciiprintln!("[rekey] wallet already rekeyed to ML-DSA-65")
                }
                Ok(gpn_agent::pq::AutoRekey::Rekeyed {
                    tx_hash,
                    pq_address,
                }) => asciiprintln!(
                    "[rekey] legacy wallet rekeyed to ML-DSA-65: PQ identity {} (tx {})",
                    pq_address,
                    tx_hash
                ),
                Ok(gpn_agent::pq::AutoRekey::Conflict {
                    existing_pq_address,
                }) => asciieprintln!(
                    "[rekey] ! this account already authorised a DIFFERENT PQ key ({}) — \
                     refusing to overwrite",
                    existing_pq_address
                ),
                Err(e) => asciieprintln!("[rekey] ! auto-rekey did not complete: {e}"),
            }
        })
        .ok();
}

/// Row 451: backoff between background onboarding attempts when the last one
/// did not register the node. Caps at 30 min; the node keeps serving and
/// mining while it waits, so a stranger's box joins on its own instead of
/// knocking at the AP's door every 12 s unregistered forever.
const ONBOARD_RETRY_BACKOFF_SECS: [u64; 3] = [120, 600, 1800];

/// How long to wait before the next background onboarding attempt. `None`
/// means stop: registration succeeded, or the chain gave a reason no retry
/// can change (the GPU already used its free entry, the account already spent
/// its entry, a machine with no usable GPU).
fn onboard_retry_delay(result: &Result<EntryOutcome, String>, failures: usize) -> Option<u64> {
    match result {
        Ok(o) if o.succeeded() => None,
        Ok(EntryOutcome::Failed(reason, _)) => match reason {
            FailureReason::GpuAlreadyOwned
            | FailureReason::FreeEntryAccountUsed
            | FailureReason::FreeEntryGpuUsed
            | FailureReason::NoProviderAccount
            | FailureReason::GpuIdentityMissing
            | FailureReason::BelowEligibilityFloor => None,
            // Transient: chain read failed, the pool rate-limited us, the
            // per-block cap was full, a submit was rejected, mining cancelled.
            _ => {
                Some(ONBOARD_RETRY_BACKOFF_SECS[failures.min(ONBOARD_RETRY_BACKOFF_SECS.len() - 1)])
            }
        },
        // Any Err is transient (RPC not up yet, chain read failed), and so is
        // anything that did not succeed and is not one of the terminal reasons.
        _ => Some(ONBOARD_RETRY_BACKOFF_SECS[failures.min(ONBOARD_RETRY_BACKOFF_SECS.len() - 1)]),
    }
}

fn spawn_onboard(cfg: Config, explicit: bool) {
    std::thread::Builder::new()
        .name("gpn-onboard".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    asciieprintln!("[onboard] could not start the onboarding runtime: {e}");
                    return;
                }
            };
            let mut failures = 0usize;
            loop {
                let result = rt.block_on(onboard_flow(&cfg, explicit));
                match &result {
                    Ok(outcome) => {
                        asciiprintln!("[onboard] {}", outcome.summary());
                        if matches!(outcome, EntryOutcome::Registered) {
                            asciiprintln!(
                                "[onboard] this node is registered — it paid 0 coins and bought its \
                                 entry with computation"
                            );
                        }
                    }
                    Err(e) => {
                        // A failed onboarding must never take the node down: the
                        // node still syncs, mines and serves. It is just not a
                        // registered provider, and the reason is recorded loudly.
                        asciieprintln!("[onboard] ! onboarding did not complete: {e}");
                        // The line above names the mechanism; this line names the action (row 258).
                        if e.contains("GFLOPS benchmark") || e.contains("GPU") {
                            asciieprintln!(
                                "[onboard]   what to do: {}",
                                gpn_agent::gpu::gpu_error_advice(e)
                            );
                        }
                        let report = exit_report::new_report(
                            ExitKind::ONBOARD,
                            e,
                            "gpn_register --entry  (retry manually; `gpn_node --diagnose` shows the \
                             GPU/identity/chain state). Registering costs nothing on any path: if this \
                             account or GPU already used its free entry, re-register through the \
                             unsigned `register_provider_entry_unsigned` path or the fee-free \
                             `register_provider` call — no fee, no deposit.",
                        );
                        let _ = exit_report::record_at(&exit_report::default_path(), &report);
                    }
                }
                // Row 451: one attempt per start left a node unregistered for
                // days while it kept knocking at the AP. Retry in the background
                // until registered, or until the chain says no retry can help.
                let Some(delay) = onboard_retry_delay(&result, failures) else {
                    return;
                };
                failures += 1;
                let mins = delay / 60;
                asciieprintln!(
                    "[onboard] not registered yet — retrying in {mins}m \
                     (background attempt {}; the node keeps syncing and serving)",
                    failures + 1
                );
                rt.block_on(tokio::time::sleep(std::time::Duration::from_secs(delay)));
            }
        })
        .ok();
}

/// The onboarding flow shared with `gpn_register --entry`.
async fn onboard_flow(cfg: &Config, _explicit: bool) -> Result<EntryOutcome, String> {
    let say = |m: &str| asciiprintln!("[onboard] {m}");

    say(&format!(
        "waiting for the chain RPC at {} (the node may still be starting; up to 15 min)…",
        cfg.endpoint
    ));
    let ready = gpn_agent::chain::signer::wait_until_ready(
        &cfg.endpoint,
        std::time::Duration::from_secs(900),
        std::time::Duration::from_secs(2),
    )
    .await;
    if !ready.reachable {
        return Err(format!(
            "the chain RPC at {} never answered — the node did not start",
            cfg.endpoint
        ));
    }
    say(&format!(
        "chain is up at block {} — checking whether this account is registered",
        ready.head_block
    ));

    let chain = LiveEntryChain::connect(&cfg.endpoint, &cfg.signer)
        .await
        .map_err(|e| format!("could not connect to the chain: {e}"))?;
    let account = chain.account()?;
    say(&format!("account: {account}"));

    let state = chain
        .state(&account)
        .await
        .map_err(|e| format!("could not read chain state: {e}"))?;
    if state.registered {
        return Ok(EntryOutcome::AlreadyRegistered);
    }

    let genesis = chain
        .genesis_hash()
        .await
        .ok_or_else(|| "the chain did not report a genesis hash".to_string())?;
    // `cfg.gflops` is an operator override; 0 means "measure it".
    let gflops_override = (cfg.gflops > 0).then_some(cfg.gflops);
    say("probing this machine's GPU identity and FP32 throughput…");
    // Row 370 (re-measured 2026-12-05): a machine with no usable GPU cannot
    // join. The free proof-of-work entry needs a real fingerprint, and the
    // signed `register_provider` is refused by `frame_system::CheckNonce` for an
    // account that does not exist yet (`InvalidTransaction::Payment`) — so
    // trying it on a fresh machine only produced a fee-shaped error that had
    // nothing to do with fees (GPN-209, 0.3.96). The honest answer is a named
    // refusal with the next step in it; `run_entry` also maps any such refusal
    // that still reaches the pool to `entry-no-provider-account`.
    let gpu = match gpn_agent::onboard::probe_local_gpu_for_genesis(gflops_override, None, &genesis)
    {
        Ok(g) => Some(g),
        Err(e) => {
            say(&format!("GPU probe failed: {e}"));
            say(
                "this machine has no usable GPU, so it cannot become a provider: the free entry \
                 needs a real GPU fingerprint, and a brand-new account cannot submit the signed \
                 registration (the chain rejects it before dispatch). The node will still sync \
                 and mine; attach a GPU that clears the compute floor to serve AI jobs.",
            );
            None
        }
    };
    let (params, want_entry) = match gpu {
        Some(gpu) => {
            say(&format!(
                "GPU: {} — {} GFLOPS, fingerprint {}",
                gpu.gpu_name,
                gpu.compute_gflops,
                if gpu.weak_fingerprint {
                    "WEAK (no hardware UUID; the free entry needs a real fingerprint)"
                } else {
                    "strong (hardware UUID)"
                }
            ));
            (
                EntryParams {
                    challenge_response: state.challenge,
                    gpu_info_hash: gpu.gpu_info_hash,
                    gpu_count: gpu.gpu_count.max(1),
                    compute_gflops: gpu.compute_gflops,
                    requirements: ProviderRequirements::default(),
                },
                true,
            )
        }
        None => (
            gpn_agent::onboard::cpu_only_entry_params(state.challenge),
            false,
        ),
    };
    let miner = SharedSealer::default();
    let mut log = |line: &str| asciiprintln!("[onboard] {line}");
    // The explicit/auto decision is already made by the caller; both use the
    // same path here (proof-of-work entry when a GPU is measurable, the
    // fee-free direct registration when it is not).
    let outcome =
        gpn_agent::onboard::run_entry(&chain, &miner, &account, &params, want_entry, &mut log)
            .await;

    // Write the once-only marker **only on success**. A failed attempt must
    // retry on the next start (and an explicit `--onboard` always attempts).
    if onboard_is_done(&outcome) {
        let marker = cfg.base_path.join(ONBOARD_ATTEMPTED);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Err(e) = std::fs::write(&marker, format!("{stamp}\n")) {
            log::warn!("could not write {}: {e}", marker.display());
        }
    }

    Ok(outcome)
}

#[tokio::main]
async fn main() {
    env_logger::init();
    // Before anything can spawn: a console close must not take the node
    // (and its children) down silently. No-op off Windows.
    install_console_control_handler();

    // ── State anchor: adopt USERPROFILE as HOME when HOME is absent. ────────
    // A Task-Scheduler-started process on Windows gets no HOME (verified on
    // box 1: `[Environment]::GetEnvironmentVariable('HOME','User')` empty, and
    // the task action carries no WorkingDirectory). Every module that builds
    // `~/.gpn/...` then fell back to "." — the CWD — which for a task is
    // `C:\Windows\System32`, where a limited token cannot write. The LLM
    // ledger silently stopped accepting payloads and every pulled lease was
    // "payload missing" (#185, 2026-11-15). Resolve it ONCE here, before any
    // child is spawned, so node + providers + heartbeat agree on one absolute
    // directory.
    if let Some(home) = adopt_home_from_userprofile(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
    ) {
        std::env::set_var("HOME", &home);
        log_event(
            "node",
            &format!("HOME is unset - using USERPROFILE ({home}) as the state anchor for this node and every provider it starts"),
        );
    }
    let argv: Vec<String> = std::env::args().collect();
    set_ascii_mode(ascii_mode_default(&argv));

    // ── Row 291: whatever kills this process, its children go with it. ──────
    // Attached before `Config::load()` so even an early exit (a bad config, a
    // failed first-run check) leaves nothing behind.
    let _supervisor_job = attach_kill_on_close_job();

    // `--job-selftest`: prove the mechanism on the machine itself. Touches no
    // chain, wallet, port or installed file — see `run_job_selftest`.
    if argv.iter().any(|a| a == "--job-selftest") {
        std::process::exit(run_job_selftest());
    }

    // ── Referral capture: `--ref CODE` / `--ref=CODE` (write-once). ─────────
    // Applied before the informational flags so a `--help`/`--version` probe
    // can double as a cheap, side-effect-free-otherwise way to record a code
    // (nothing else in the node has run yet: no config, no network, no wallet).
    // Without `--ref` this is a no-op and the node behaves exactly as before.
    apply_ref_arg(&argv, &gpn_agent::referral::default_path());

    // ── Informational flags, answered BEFORE first-run/setup detection. ────
    // `--version`/`-V` and `--help`/`-h` must never enter `Config::load()`
    // (that creates the base dir, may fetch the chain spec and can run the
    // wallet wizard). Pure output, exit 0.
    match gpn_agent::firstrun::info_request(&argv) {
        Some(gpn_agent::firstrun::InfoRequest::Version) => {
            println!("{}", gpn_agent::firstrun::version_line());
            std::process::exit(0);
        }
        Some(gpn_agent::firstrun::InfoRequest::Help) => {
            print!("{}", gpn_agent::firstrun::help_text());
            std::process::exit(0);
        }
        None => {}
    }

    // ── `--referral` (row 224): this machine's code, printable and copyable. ─
    // Read-only and answered before `Config::load()`, so it opens no RPC
    // listener, starts no child and works on a machine whose chain is broken —
    // the operator's first question ("what is my code?") must never need a
    // running node. `--json` is for the dashboard and install scripts.
    if argv.iter().any(|a| a == "--referral") {
        std::process::exit(run_referral(&argv));
    }

    // ── `--diagnose`: one PASS/FAIL screen with the fix per line. ────────────
    // Answered before `Config::load()` on purpose: it must run even when the
    // config is the thing that is broken. Read-only (no install, no fetch).
    if argv.iter().any(|a| a == "--diagnose") || env_str("GPN_DIAGNOSE").as_deref() == Some("1") {
        // On a plain thread: the ollama probe uses reqwest's *blocking* client,
        // which must not be created/dropped inside the tokio runtime.
        let code = std::thread::spawn(run_diagnose).join().unwrap_or(1);
        std::process::exit(code);
    }

    // ── `--ensure-wallet` (queue #96): headless money-identity provisioning. ─
    // A service has no TTY, so the wizard cannot run. The launcher calls this
    // before the real start on EVERY start: it reuses an existing keystore,
    // creates one on first run, and refuses (loudly) to replace a corrupt one.
    // Answered before `Config::load()`: no network, no chain spec, no ollama.
    if argv.iter().any(|a| a == "--ensure-wallet")
        || env_str("GPN_ENSURE_WALLET").as_deref() == Some("1")
    {
        std::process::exit(run_ensure_wallet());
    }

    // The launcher used to decide "is the node key present?" with cmd's
    // `if not exist`, which reports a present, readable, unlocked file as
    // MISSING under some conditions (measured on box 2, 2026-11-06: the same
    // file answered EXISTS and MISSING within minutes, and the launcher then
    // printed "refusing to start a node with a shared/default identity" —
    // three wrong diagnoses in a row). File-system truth belongs here, where we
    // can open the file and read the actual OS error.
    // `--stop`: end the WHOLE tree, not just the supervisor.
    //
    // Stopping the supervisor (or `schtasks /End`) leaves its children running:
    // they keep the GPU and ports 9943/8092/8093 bound, so the next start dies
    // with `port-in-use` (75) and the operator sees a node that "won't start"
    // for no visible reason. That trap cost box 2 and box 1 an evening each.
    if argv.iter().any(|a| a == "--stop") {
        std::process::exit(run_stop());
    }

    if argv.iter().any(|a| a == "--ensure-node-key")
        || env_str("GPN_ENSURE_NODE_KEY").as_deref() == Some("1")
    {
        std::process::exit(run_ensure_node_key(&argv));
    }

    // ── A chain-binary verb must never start a stack (queue #145). ─────────
    // `key generate-node-key` (and the other chain verbs) belong to the chain
    // binary `gpn-node` (hyphen). This supervisor has no subcommands except
    // `idle`/`resume`, so an unknown verb used to be *ignored* and the whole
    // node+provider stack started instead. That is how an older
    // `--ensure-node-key` (which re-exec'd `current_exe()`) left two 4-hour-old
    // key-provisioning parents blocked on `.output()` with four duplicate
    // provider processes each on this host — a phantom provider identity on
    // `/providers` competing for one GPU. Refuse loudly, start nothing.
    if let Some(verb) = chain_binary_verb(&argv) {
        exit_report::fatal(
            ExitKind::BAD_CONFIG,
            format!(
                "`{verb}` is a chain-binary verb, not a supervisor verb — this binary always \
                 starts a node that is miner + AI provider"
            ),
            format!(
                "run it against `gpn-node` (hyphen, not underscore), e.g. `gpn-node {verb} …`. \
                 Nothing was started and no key was touched."
            ),
        );
    }

    let mut cfg = match Config::load() {
        Ok(c) => c,
        Err(e) => exit_report::fatal(
            ExitKind::BAD_CONFIG,
            format!("gpn_node could not load its configuration: {e}"),
            "fix GPN_CONFIG / $GPN_PREFIX/node.toml, or run `gpn_node --diagnose` to see which \
             prerequisite is missing",
        ),
    };

    // Row 343: one bundle for the supervisor and every child. Runs before the
    // banner so the printed `bin_dir` is the one actually used, and before
    // anything is spawned (a newer installed bundle re-execs here).
    cohere_bundle(&mut cfg);

    asciiprintln!("gpn_node — single-node supervisor (a node is always miner + AI provider)");
    asciiprintln!(
        "  chain={} endpoint={} rpc_port={} bin_dir={}",
        cfg.chain,
        cfg.endpoint,
        cfg.rpc_port,
        cfg.bin_dir.display()
    );
    // Row 313: the launcher appends our stdout to node.log — make that file
    // UTF-8, repeat-collapsed and capped before anything else writes to it.
    #[cfg(windows)]
    nodelog::prepare_and_watch(&cfg.base_path);
    if cfg.account.is_empty() {
        asciiprintln!("  account=<unset> (payout address not advertised)");
    } else {
        asciiprintln!("  account={}", cfg.account);
    }
    asciiprintln!(
        "  heartbeat listen={} ollama={} gflops={}",
        cfg.listen,
        cfg.ollama,
        cfg.gflops
    );
    asciiprintln!(
        "  base_path={} (node database + wallet)",
        cfg.base_path.display()
    );
    // Row 348: name the update dir and any disagreement at startup, so a box
    // with two state trees shows it in the first twenty lines of node.log.
    asciiprintln!("  {}", cfg.update_layout().describe());
    if let Some(p) = &cfg.config_path {
        asciiprintln!("  config={}", p.display());
    }
    if cfg.autostart {
        asciiprintln!(
            "  autostart=true (informational — install a service unit; see docs/run-a-node.md)"
        );
    }
    asciiprintln!(
        "  updates: auto={} every {}h restart_to_apply={} manifest={}",
        if cfg.auto_update {
            "ON (opt-in)"
        } else {
            "off (manual)"
        },
        cfg.update_check_hours,
        cfg.update_restart,
        if cfg.update_check {
            cfg.update_url.as_str()
        } else {
            "disabled"
        }
    );

    // ── Operator control verbs: `idle <minutes>` / `resume` (one-shot). ─────
    // Answered before the update/ollama gates on purpose: pausing the machine
    // for a game must never depend on a network probe or a GPU check.
    // Run on a plain thread: `peer_count` uses reqwest's *blocking* client, which
    // must not be created/dropped inside the tokio runtime.
    let verb_code = {
        let cfg = cfg.clone();
        let argv = argv.clone();
        on_plain_thread(move || run_control_verb(&cfg, &argv), None)
    };
    if let Some(code) = verb_code {
        std::process::exit(code);
    }

    // ── Access point (AI serving) ────────────────────────────────────────
    // A node that cannot reach an AP receives no jobs — and before this it
    // logged nothing that said so. Resolve once here: unset → canonical
    // default (say so), explicit → authoritative, empty → loud warning.
    {
        let ap = gpn_agent::assign_pull::ap_url_from_env();
        if let Some(msg) = gpn_agent::assign_pull::default_notice(&ap) {
            asciiprintln!("{msg}");
        }
        if ap.is_disabled() {
            asciiprintln!("{}", gpn_agent::assign_pull::NO_AP_WARNING);
        } else {
            asciiprintln!("  access point: {}", ap.url().unwrap_or(""));
        }
    }

    print_dashboard_hint(&cfg);
    print_referral_line(&cfg);

    // ── Apply a staged update first: it must be swapped in before any child is
    //    spawned, so this process can be replaced cleanly (short outage). ─────
    apply_staged_or_reexec(&cfg);

    // ── `--check-updates`: answer "is this build still allowed to mine?" and
    //    exit. Read-only: fetches nothing but the manifest, installs nothing.
    if argv.iter().any(|a| a == "--check-updates") {
        let mut probe = cfg.clone();
        let standby = on_plain_thread(
            move || {
                startup_update_check(&mut probe);
                probe.standby
            },
            false,
        );
        let dir = cfg.update_dir();
        let live = update::installed_version(&dir);
        asciiprintln!(
            "\n  result: this node ({}) {} — installed bundle: {}",
            env!("CARGO_PKG_VERSION"),
            if standby {
                "is BELOW the minimum version — it would SYNC but NOT MINE"
            } else {
                "is supported — it would mine"
            },
            live.as_deref()
                .unwrap_or("(none — not installed from a bundle)")
        );
        std::process::exit(0);
    }

    // ── `--setup`: explicit one-shot bootstrap of the REQUIRED ollama part. ──
    // Run on a plain thread: the ollama probe/pull use reqwest's *blocking*
    // client, which must not be created/dropped inside the async runtime.
    if argv.iter().any(|a| a == "--setup") {
        let cfg = cfg.clone();
        let code = std::thread::spawn(move || run_setup(&cfg))
            .join()
            .unwrap_or(ollama::EXIT_NO_OLLAMA);
        std::process::exit(code);
    }

    // ── Minimum-version cutoff: one signed-manifest check at startup. ────────
    // Independent of the auto-update OPT-IN: a manual updater still has to be
    // told that its build is too old to mine. Runs on a plain thread: the
    // blocking HTTP client must not be created inside the async runtime.
    cfg.standby = {
        let mut probe = cfg.clone();
        on_plain_thread(
            move || {
                startup_update_check(&mut probe);
                probe.standby
            },
            false,
        )
    };

    // ── Ollama is a REQUIRED first-class component (not optional): probe, try
    //    the automated bootstrap, then HARD-FAIL if it is still unreachable.
    //    A GPN node is always miner + AI provider; miner-only is not valid. ──
    let gate_code = {
        let cfg = cfg.clone();
        std::thread::spawn(move || enforce_ollama_gate(&cfg))
            .join()
            .unwrap_or(ollama::EXIT_NO_OLLAMA)
    };
    if gate_code != 0 {
        std::process::exit(gate_code);
    }

    // ── First-run proof-of-work onboarding (spec 47) ────────────────────────
    // A fresh node has no coins: its first attestation/registration must be
    // bought with computation. **Testnet and mainnet behave identically**
    // (owner rule 2026-11-05): on any first run without a success marker (or
    // with an explicit `--onboard` / `GPN_ONBOARD=1`) a background thread
    // waits for this node's RPC, then runs the same entry flow as
    // `gpn_register --entry` exactly once. The marker is written only on
    // success, so a failed attempt retries on the next start. The chain node
    // may still be syncing, so the attempt is bounded and every step is logged.
    {
        let explicit_onboard =
            argv.iter().any(|a| a == "--onboard") || env_str("GPN_ONBOARD").as_deref() == Some("1");
        // 2026-11-06: the local `onboard-attempted` marker is NOT evidence that the
        // account is registered — it is a local file, and registration is chain
        // state. On box 1 the marker (written 2026-11-04) made the supervisor skip
        // onboarding silently for two days while the account did not exist on
        // chain, and the box looked healthy because it was still mining.
        // Always ask the chain. `spawn_onboard` reads the account's state first and
        // returns immediately when it is already attested, so this costs one
        // storage read per start, not a proof of work per start.
        let marker_exists = cfg.base_path.join(ONBOARD_ATTEMPTED).exists();
        if marker_exists && !explicit_onboard {
            asciiprintln!(
                "  onboarding: marker present from an earlier run — verifying against the chain \
                 (the marker alone is not proof of registration)"
            );
        }
        if explicit_onboard || true {
            if !explicit_onboard && !marker_exists {
                asciiprintln!(
                    "  onboarding: first run — a free proof-of-work entry will be attempted \
                     once in the background (no coins needed)"
                );
            }
            spawn_onboard(cfg.clone(), explicit_onboard);
        }
    }

    // ── Row 430: legacy (sr25519) wallet rekeys itself to ML-DSA-65 ─────────
    // A background thread waits for this node's RPC, then — only on a spec
    // 56+ runtime — generates an ML-DSA-65 key beside the wallet, submits
    // `PqAccounts::authorise_pq_key` signed by the old key, confirms the map
    // entry and records the addresses for the dashboard. Idempotent and
    // non-fatal: the old key stays valid during the overlap.
    spawn_auto_rekey(cfg.clone());

    // ── Mining identity: the machine's OWN account ──────────────────────────
    // The block reward goes to whoever signed the seal (FindAuthor over the
    // pre-runtime digest), so a node that mines under a shared/dev key pays
    // somebody else. That is exactly what happened until 2026-11-06: 95,454
    // blocks authored by the dev seed "Alice" and ZERO by any real box, so every
    // machine's wallet stayed at 0 GPN while it mined for days.
    // Children inherit this env var; the chain node resolves GPN_MINER_ACCOUNT
    // before falling back to its keystore's dev keys.
    if env_str("GPN_MINER_ACCOUNT")
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        let keystore_path = env_str("GPN_SIGNER_FILE")
            .map(|s| PathBuf::from(expand_tilde(&s)))
            .unwrap_or_else(|| gpn_agent::firstrun::default_keystore_path(&cfg.base_path));
        match gpn_agent::firstrun::read_keystore(&keystore_path) {
            Ok(ks) => {
                // The keystore's `address` is the ss58 form; re-derive the raw
                // 32 bytes so the miner can sign as exactly that account.
                match gpn_agent::firstrun::ss58_to_public(&ks.address) {
                    Ok(public) => {
                        std::env::set_var("GPN_MINER_ACCOUNT", hex::encode(public));
                        asciiprintln!(
                            "  mining as this machine's account: {} (block rewards go here)",
                            ks.address
                        );
                    }
                    Err(e) => asciiprintln!(
                        "  WARNING: cannot derive the mining account from {}: {e} -- block \
                         rewards may go to a shared key",
                        keystore_path.display()
                    ),
                }
            }
            Err(e) => asciiprintln!(
                "  WARNING: no readable keystore at {} ({e}) -- the chain node will fall back \
                 to its own keys and block rewards may not reach this machine",
                keystore_path.display()
            ),
        }
    }

    // ── Row 346: one supervisor per data directory. Take the exclusive lock
    //    BEFORE `build_children` and before any child is spawned. A second
    //    start (the failed-apply fallback that used `Win32_Process.Create`
    //    while the old tree lived) must not get as far as opening the DB.
    let mut supervisor_lock = match SupervisorLock::acquire(&cfg.base_path) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            let holder = read_lock_holder(&SupervisorLock::path_for(&cfg.base_path))
                .unwrap_or_else(|| "(holder did not record a pid)".to_string());
            exit_report::fatal(
                ExitKind::ALREADY_RUNNING,
                format!(
                    "another supervisor already owns {} — {holder}",
                    cfg.base_path.display()
                ),
                format!(
                    "one tree per data dir: stop the running one with `{} --stop` (it kills \
                     the pid recorded in supervisor.lock), then start this one. Starting both \
                     gives one DB two writers and two binds on the same ports",
                    std::env::current_exe()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|_| "gpn_node".into())
                ),
            );
        }
        Err(e) => exit_report::fatal(
            ExitKind::BASE_PATH,
            format!(
                "cannot take the supervisor lock {}: {e}",
                SupervisorLock::path_for(&cfg.base_path).display()
            ),
            "check that the data directory exists and is writable by this user",
        ),
    };
    if let Err(e) = supervisor_lock.publish_owner() {
        log_event(
            "node",
            &format!("could not record this pid in supervisor.lock: {e}"),
        );
    }

    // ── Row 369: record the account THIS machine's node signs with. A provider
    //    child started with a different seed (2026-12-04: `provider.env` and
    //    `finetune.env` disagreed) then refuses to start instead of registering
    //    a second account under this machine's peer id — the phantom that the
    //    directory listed as a provider that could never serve (job 6606).
    {
        let node_account = if !cfg.account.trim().is_empty() {
            cfg.account.clone()
        } else {
            gpn_agent::firstrun::ss58_of_uri(&cfg.signer).unwrap_or_default()
        };
        // Row 440: publish inside THIS node's own base path, never `<prefix>` —
        // a scratch node started with `--base-path` used to overwrite the real
        // node's `~/.gpn/node-account.json` and make the fleet provider
        // crash-loop `status=78/CONFIG` (2026-12-17 08:42 PT).
        if let Err(e) =
            gpn_agent::provider_identity::publish_node_account_at(&node_account, &cfg.base_path)
        {
            asciieprintln!(
                "[gpn_node] ! could not record the node account at {} ({e}) — providers will \
                 not be checked for a duplicate identity this run",
                gpn_agent::provider_identity::node_account_path_in(&cfg.base_path).display()
            );
        }
    }

    let specs = build_children(&cfg);
    if specs.is_empty() {
        exit_report::fatal(
            ExitKind::NO_CHILDREN,
            "the supervisor computed an empty child set: nothing would run",
            "check GPN_DIFFUSION / GPN_ML / GPN_FINETUNE and the bin dir; run `gpn_node --diagnose`",
        );
    }
    let labels: Vec<&'static str> = specs.iter().map(|s| s.label).collect();
    asciiprintln!("  children: {}", labels.join(", "));

    // ── Idle state survives a restart: report it once at startup. ────────────
    // (The miner and the providers read the same file themselves; this is the
    // operator-visible line, and it tells them the countdown is still running.)
    if let Some(st) = gpn_agent::idle::current() {
        let left = st.until.saturating_sub(gpn_agent::idle::now_unix());
        asciiprintln!(
            "  IDLE: resuming in {}m {:02}s (until {}) — mining + job claiming are paused; \
             the node still syncs and serves the chain",
            left / 60,
            left % 60,
            st.until
        );
    }

    let shared: Shared = Arc::new(Mutex::new(BTreeMap::new()));
    let shutdown = Arc::new(AtomicBool::new(false));
    // (child label, exit code) pairs already written to last-exit.json.
    let notified: Arc<Mutex<Vec<(&'static str, Option<i32>)>>> = Arc::new(Mutex::new(Vec::new()));

    // One supervisor thread per child.
    // `hold` keeps a child from being respawned while self-heal swaps its DB.
    let hold = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for spec in specs {
        let shared = shared.clone();
        let shutdown = shutdown.clone();
        let notified = notified.clone();
        let hold = hold.clone();
        handles.push(std::thread::spawn(move || {
            supervise(spec, shared, shutdown, notified, hold)
        }));
    }

    // Status printer.
    let status_shared = shared.clone();
    let status_shutdown = shutdown.clone();
    let status_cfg = cfg.clone();
    let status_handle = std::thread::spawn(move || {
        let interval = Duration::from_secs(status_cfg.status_secs.max(1));
        while !status_shutdown.load(Ordering::SeqCst) {
            // Sleep in small steps so shutdown is prompt.
            let mut left = interval;
            while left > Duration::ZERO && !status_shutdown.load(Ordering::SeqCst) {
                let s = Duration::from_millis(200).min(left);
                std::thread::sleep(s);
                left = left.saturating_sub(s);
            }
            if status_shutdown.load(Ordering::SeqCst) {
                break;
            }
            asciiprintln!("{}", status_line(&status_cfg, &status_shared));
            // Item #212: fold a chain sample into today's ledger even when
            // nobody has the dashboard open, so the day has no gaps.
            if let Some((balance, nonce)) =
                gpn_agent::nodestatus::account_snapshot(status_cfg.rpc_port, &status_cfg.account)
            {
                let _ = gpn_agent::earnings::sample(
                    &status_cfg.base_path,
                    gpn_agent::earnings::now_ms(),
                    balance,
                    nonce,
                );
            }
        }
    });

    // Auto-idle sampler (#94): steps aside when *foreign* GPU work appears
    // (a game, another model, a renderer). Opt-in via `GPN_IDLE_AUTO=1` or the
    // dashboard toggle; the thread always runs so the toggle can turn it on at
    // runtime. It reads the same idle.json the manual path writes, so the
    // miner and every provider react identically.
    let auto_cfg = gpn_agent::idle_auto::AutoIdleConfig::from_env();
    let auto_enabled = gpn_agent::idle_auto::initial_enabled();
    let auto_shared = std::sync::Arc::new(gpn_agent::idle_auto::AutoIdleShared::new(
        auto_cfg.clone(),
        auto_enabled,
        gpn_agent::idle_auto::toggle_path(),
    ));
    let auto_idle_shared = auto_shared.clone();
    let auto_peers_port = cfg.rpc_port;
    let auto_idle_handle = gpn_agent::idle_auto::spawn(gpn_agent::idle_auto::RunOptions {
        idle_path: gpn_agent::idle::idle_path(),
        force: cfg.force_idle,
        peers: std::sync::Arc::new(move || health(auto_peers_port).map(|(p, _)| p)),
        probe: Box::new(gpn_agent::idle_auto::NvidiaProbe::new(0)),
        tick_secs: auto_cfg.busy_sample_secs,
        stop: shutdown.clone(),
        shared: auto_idle_shared,
    });
    asciiprintln!(
        "  auto-idle: {} — steps aside for non-GPN GPU work when util ≥ {}% for {} samples \
         ({}-min window; manual idle always wins)",
        if auto_enabled { "ON" } else { "off" },
        auto_cfg.util_percent,
        auto_cfg.busy_samples,
        auto_cfg.minutes
    );

    // Secondary coin mining (row 294) — the operator's own second coin beside
    // GPN. One child per enabled card, stopped whenever a GPN AI job or an
    // operator idle window owns the GPU (the SAME `~/.gpn/gpu-yield` flag and
    // idle.json the GPN miner itself parks for, so the two can never disagree
    // about who owns the card). Configured from the dashboard; the choices live
    // in ~/.gpn/secondary.json and the live state in secondary-status.json.
    let secondary_handle = {
        let sec_stop = shutdown.clone();
        std::thread::Builder::new()
            .name("gpn-secondary".into())
            .spawn(move || {
                use gpn_agent::secondary as sec;
                let mut sup = sec::Supervisor::new(sec::default_miner());
                let mut last_err = String::new();
                let mut announced_off = false;
                let state_path = sec::state_path();
                let status_path = sec::status_path();
                while !sec_stop.load(Ordering::SeqCst) {
                    let now = sec::now();
                    // `sec::tick` reconciles on every tick — including a disabled
                    // choice, which is what stops a card that is still running.
                    // A guard in this loop (`if st.enabled { ... }`) skipped the
                    // stop branch entirely, so switching dual mining off from the
                    // dashboard left lolMiner hashing and the status file still
                    // saying `mining` (box 1, 2026-11-29).
                    let pause = sec::pause_reason(
                        sec::yield_flag_path().exists(),
                        gpn_agent::idle::is_idle(),
                    );
                    match sec::tick(&mut sup, &state_path, &status_path, pause, now) {
                        Ok(t) => {
                            last_err.clear();
                            for line in t.lines {
                                asciiprintln!("[secondary] {line}");
                            }
                            if sec::is_off(&t.state) && !announced_off {
                                announced_off = true;
                                asciiprintln!(
                                    "[secondary] off — no second coin configured \
                                     (dashboard ▸ Mining ▸ Second coin)"
                                );
                            } else if !sec::is_off(&t.state) {
                                announced_off = false;
                            }
                        }
                        Err(e) => {
                            // A corrupt config is said out loud once, never
                            // silently treated as "off" (that would mine the
                            // wrong coin or none while the file says otherwise).
                            if e != last_err {
                                asciieprintln!(
                                    "[secondary] {e} — no second coin will run until it parses"
                                );
                                last_err = e;
                            }
                        }
                    }
                    // 5 s: fast enough to pause before an AI job's first token,
                    // cheap enough to read two small files.
                    let mut left = Duration::from_secs(5);
                    while left > Duration::ZERO && !sec_stop.load(Ordering::SeqCst) {
                        let step = Duration::from_millis(200).min(left);
                        std::thread::sleep(step);
                        left = left.saturating_sub(step);
                    }
                }
                for line in sup.shutdown() {
                    asciiprintln!("[secondary] {line}");
                }
            })
            .ok()
    };
    // Local dashboard (opt-in). A dashboard failure must never take the node
    // down: bind errors are a warning, and the supervisor keeps supervising.
    let gui_handle = if cfg.gui {
        let opts = gpn_agent::gui::GuiOptions {
            listen: cfg.gui_listen.clone(),
            force_idle: cfg.force_idle,
            idle_path: None,
            auto_idle: Some(auto_shared.clone()),
            secondary_path: None,
            staking_path: None,
            staking_status_path: None,
            staking_validators_path: None,
            // Row 450 (phase 1b): the Chat page proxies to this node's own
            // access point on loopback (every node's AP binds :8092).
            ap_url: None,
        };
        let src_cfg = cfg.clone();
        let src_shared = shared.clone();
        let source: Arc<dyn gpn_agent::gui::StatusSource> =
            Arc::new(move || status_doc(&src_cfg, &src_shared));
        match gpn_agent::gui::spawn(opts, source) {
            Ok(h) => {
                asciiprintln!(
                    "  dashboard: {} (loopback only — open it in a browser)",
                    h.url()
                );
                Some(h)
            }
            Err(e) => {
                asciieprintln!(
                    "[gpn_node] dashboard not started: {e} (the node keeps running; \
                     fix --gui-listen or set GPN_GUI=0)"
                );
                None
            }
        }
    } else {
        None
    };

    // Sync-stall watchdog (auto-recover a silently wedged node).
    let watchdog_handle = spawn_stall_watchdog(&cfg, shared.clone(), shutdown.clone());

    // Row 446: a node that cannot connect must leave a trace (connect-report).
    let connect_report_handle = spawn_connect_report_watch(&cfg, shared.clone(), shutdown.clone());

    // Silence watchdog (row 336): a node that stops *speaking* while its RPC is
    // also dead is wedged, and says so in the log instead of passing silently.
    let silence_handle = spawn_silence_watchdog(&cfg, shared.clone(), shutdown.clone());

    // Row 342: a third-party CUDA client (ComfyUI, an on-device model) shares
    // the sealer's card and nothing said so. Probe standing, name it once.
    let gpu_tenant_handle = spawn_gpu_tenant_watch(shared.clone(), shutdown.clone());

    // Divergence self-heal (#157): a node on a fork cannot sync out of it, and
    // being banned by peers does not fix it either. Check the signed checkpoint
    // at startup and every 5 minutes; repair only on a verified mismatch.
    let selfheal_handle =
        spawn_self_heal_watchdog(&cfg, shared.clone(), shutdown.clone(), hold.clone());

    // Auto-update thread — only when the operator opted in.
    let restart = Arc::new(AtomicBool::new(false));
    let updater_handle = if cfg.auto_update {
        Some(spawn_auto_updater(
            cfg.clone(),
            shutdown.clone(),
            restart.clone(),
        ))
    } else {
        None
    };

    // Solana staking poller (row 295) — self-checks the config, so it is safe to
    // spawn unconditionally; it stays silent and idle while staking is off.
    let staking_handle = spawn_staking_poller(shutdown.clone());

    // Wait for Ctrl-C / SIGTERM — or for a verified update to ask for a restart.
    let restart_wait = restart.clone();
    tokio::select! {
        _ = wait_for_signal() => {
            asciiprintln!("\n[supervisor] shutdown requested — stopping children…");
        }
        _ = async move {
            while !restart_wait.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        } => {
            asciiprintln!("\n[supervisor] update: applying a staged release — stopping children…");
        }
    }
    shutdown.store(true, Ordering::SeqCst);

    for h in handles {
        let _ = h.join();
    }
    if let Some(h) = gui_handle {
        h.stop();
    }
    let _ = auto_idle_handle.join();
    let _ = status_handle.join();
    let _ = watchdog_handle.join();
    let _ = connect_report_handle.join();
    let _ = silence_handle.join();
    let _ = gpu_tenant_handle.join();
    let _ = selfheal_handle.join();
    if let Some(h) = secondary_handle {
        let _ = h.join();
    }
    if let Some(h) = updater_handle {
        let _ = h.join();
    }
    let _ = staking_handle.join();

    // If an update asked for the restart, swap the binary and re-exec. This is
    // the only place the live binary is ever replaced, and only after the
    // staged file was hash-verified again.
    if restart.load(Ordering::SeqCst) {
        // Row 443: on Windows the parent now WAITS for the replacement, so the
        // exclusive supervisor lock must be released first or the replacement
        // exits 76 (ALREADY_RUNNING) instead of taking over.
        drop(supervisor_lock);
        apply_staged_or_reexec(&cfg);
        log_event(
            "update",
            "staged update could not be applied now — it will be applied on the next start",
        );
    }
    asciiprintln!("[supervisor] all children stopped — exiting");
}

#[cfg(unix)]
async fn wait_for_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    let mut intr = signal(SignalKind::interrupt()).expect("install SIGINT handler");
    let mut hup = signal(SignalKind::hangup()).expect("install SIGHUP handler");
    // SIGHUP is *not* a shutdown request: a terminal or SSH session closing must
    // not stop a node that is mining. Log it and keep waiting. SIGTERM/SIGINT
    // still stop the node gracefully.
    loop {
        tokio::select! {
            _ = term.recv() => {
                asciiprintln!("[supervisor] SIGTERM - shutting down gracefully");
                return;
            }
            _ = intr.recv() => {
                asciiprintln!("[supervisor] SIGINT - shutting down gracefully");
                return;
            }
            _ = tokio::signal::ctrl_c() => return,
            _ = hup.recv() => {
                asciiprintln!(
                    "[supervisor] SIGHUP ignored - a closed terminal does not stop this node"
                );
            }
        }
    }
}

#[cfg(not(unix))]
async fn wait_for_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

// ─────────────────────────────────────────────────────────────────────────────
// Tests
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal unique temp dir (no external crate).
    fn td(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p =
            std::env::temp_dir().join(format!("gpn-node-test-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn mk_db(base: &Path) {
        std::fs::create_dir_all(base.join("chains/gpn_testnet/db/full")).unwrap();
    }
    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ── row 451: background onboarding retries with 2m→10m→30m backoff ──

    #[test]
    fn onboarding_retries_a_failed_attempt_with_backoff_and_stops_when_done() {
        // Done outcomes stop the loop.
        assert_eq!(onboard_retry_delay(&Ok(EntryOutcome::Registered), 0), None);
        assert_eq!(
            onboard_retry_delay(&Ok(EntryOutcome::AlreadyRegistered), 0),
            None
        );
        assert_eq!(
            onboard_retry_delay(&Ok(EntryOutcome::RegisteredDirect), 0),
            None
        );
        // A terminal chain refusal stops too — retrying cannot change it.
        for r in [
            FailureReason::GpuAlreadyOwned,
            FailureReason::FreeEntryAccountUsed,
            FailureReason::FreeEntryGpuUsed,
            FailureReason::NoProviderAccount,
            FailureReason::GpuIdentityMissing,
            FailureReason::BelowEligibilityFloor,
        ] {
            assert_eq!(
                onboard_retry_delay(&Ok(EntryOutcome::Failed(r, "no".into())), 0),
                None,
                "{r:?} must be terminal"
            );
        }
        // Transient failures: 2m, 10m, then 30m forever.
        let err: Result<EntryOutcome, String> = Err("RPC did not answer".into());
        assert_eq!(onboard_retry_delay(&err, 0), Some(120));
        assert_eq!(onboard_retry_delay(&err, 1), Some(600));
        assert_eq!(onboard_retry_delay(&err, 2), Some(1800));
        assert_eq!(onboard_retry_delay(&err, 9), Some(1800));
        let busy = Ok(EntryOutcome::Failed(
            FailureReason::FreeEntryGpuRateLimited,
            "busy".into(),
        ));
        assert_eq!(onboard_retry_delay(&busy, 0), Some(120));
        let chain = Ok(EntryOutcome::Failed(
            FailureReason::ChainReadFailed,
            "rpc".into(),
        ));
        assert_eq!(onboard_retry_delay(&chain, 1), Some(600));
    }

    // ── row 337: the dashboard names the miner's backend ──────────────────

    #[test]
    fn a_missing_backend_record_reads_unknown_not_a_guess() {
        let v = parse_miner_backend(None);
        assert_eq!(v["backend"], "unknown");
        assert_eq!(v["cause"], "no record");
        // And from a real path with no file, the same answer.
        let d = td("mb-absent");
        let v = miner_backend_doc(&d);
        assert_eq!(v["backend"], "unknown");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_dashboard_doc_carries_the_pair_that_explains_the_fallback() {
        let raw = r#"{"backend":"cpu","gpu_present":true,
            "cause":"driver_module_mismatch","kernel_driver":"580.178.04",
            "userspace_driver":"580.196.07","at":1764000000}"#;
        let v = parse_miner_backend(Some(raw));
        assert_eq!(v["backend"], "cpu");
        assert_eq!(v["gpu_present"], true);
        assert_eq!(v["cause"], "driver_module_mismatch");
        assert_eq!(v["kernel_driver"], "580.178.04");
        assert_eq!(v["userspace_driver"], "580.196.07");
        assert_eq!(v["as_of"], 1_764_000_000u64);
    }

    // ── row 336: a wedged node must never be silent again ───────────────────

    #[test]
    fn the_supervisor_stamp_carries_its_date_and_its_time_base() {
        // Known-answer values, so a broken civil-from-days cannot pass by being
        // "a string that looks like a date".
        assert_eq!(date_time_utc(0), "1970-01-01 00:00:00");
        assert_eq!(date_time_utc(1_795_549_580), "2026-11-24 19:46:20");
        assert_eq!(date_time_utc(1_796_153_840), "2026-12-01 19:37:20");
        // Leap day: 2028-02-29.
        assert_eq!(date_time_utc(1_835_395_200), "2028-02-29 00:00:00");
        let stamp = now_stamp();
        assert!(stamp.ends_with('Z'), "stamp must name its base: {stamp}");
        assert_eq!(
            stamp.len() - 1,
            "1970-01-01 00:00:00".len(),
            "stamp must carry a date, not a bare HH:MM:SS: {stamp}"
        );
    }

    #[test]
    fn a_silent_node_with_a_dead_rpc_is_reported_wedged() {
        let s = |n| std::time::Duration::from_secs(n);
        // The row-336 case: process up, 8 min without a word, RPC dead.
        assert_eq!(
            silence_verdict(true, s(486), true, false),
            SilenceVerdict::Wedged
        );
        // Over the 60 s line, RPC dead.
        assert_eq!(
            silence_verdict(true, s(61), true, false),
            SilenceVerdict::Wedged
        );
        // Under it: quiet (a 20 s block is normal).
        assert_eq!(
            silence_verdict(true, s(59), true, false),
            SilenceVerdict::Quiet
        );
        // Silent but still answering: a slow block / raised log level, said once.
        assert_eq!(
            silence_verdict(true, s(120), true, true),
            SilenceVerdict::SilentRpcOk
        );
        // A child that has never answered RPC is *starting* (first boot after an
        // update rebuilds the DAG; the updater's own window is 900 s).
        assert_eq!(
            silence_verdict(true, s(600), false, false),
            SilenceVerdict::Quiet
        );
        // Row 403: past that window it is not starting, it is blocked — and the
        // measured hang was 17 min with `node=up best=?` and no listener.
        assert_eq!(
            silence_verdict(true, s(1_020), false, false),
            SilenceVerdict::NeverBound
        );
        // A node that never *said* anything but answers RPC is fine.
        assert_eq!(
            silence_verdict(true, s(1_020), false, true),
            SilenceVerdict::SilentRpcOk
        );
        // A down child is the supervise loop's business, not this watchdog's.
        assert_eq!(
            silence_verdict(false, s(600), true, false),
            SilenceVerdict::Quiet
        );
    }

    // ── row 404: a wedge is measured when it fires, and outliving it restarts ──

    #[test]
    fn a_wedged_node_is_restarted_only_after_its_grace_and_never_when_it_answers() {
        let s = |n| std::time::Duration::from_secs(n);
        let after = s(900);
        // A wedge heals or it does not; the grace is the only judgement.
        assert!(!wedge_restart_due(SilenceVerdict::Wedged, s(899), after));
        assert!(wedge_restart_due(SilenceVerdict::Wedged, s(900), after));
        // Never restart something that is talking or answering: a raised log
        // level and a slow block both look silent, and both are healthy.
        assert!(!wedge_restart_due(
            SilenceVerdict::SilentRpcOk,
            s(5_000),
            after
        ));
        assert!(!wedge_restart_due(SilenceVerdict::Quiet, s(5_000), after));
        // A child that never bound RPC gets twice the window: the updater's own
        // first-start allowance is 900 s, so killing exactly there would kill a
        // legitimate slow start.
        assert!(!wedge_restart_due(
            SilenceVerdict::NeverBound,
            s(1_500),
            after
        ));
        assert!(wedge_restart_due(
            SilenceVerdict::NeverBound,
            s(1_800),
            after
        ));
    }

    #[test]
    fn the_stall_probe_names_each_measurement_and_invents_none() {
        let p = StallProbe {
            child_cpu_pct: Some(0.2),
            child_threads: Some(35),
            child_rss_mb: Some(69),
            host_cpu_pct: Some(4.0),
            host_load_1m: Some(0.31),
            free_mem_mb: Some(36_900),
            disk_queue: Some(12.0),
        };
        let line = format_stall_probe(&p);
        for want in [
            "child cpu 0.2% of a core",
            "35 threads",
            "69 MB rss",
            "host cpu 4%",
            "load 0.31",
            "36900 MB free",
            // Windows renders a queue length ("disk queue 12.0"), unix a busy
            // percentage ("disk 12% busy"). Assert the form this platform
            // actually emits: "disk 12" matches neither of them. (This is what
            // turned run 48722583078 red on the Windows runner.)
            if cfg!(windows) {
                "disk queue 12"
            } else {
                "disk 12% busy"
            },
        ] {
            assert!(line.contains(want), "{want:?} missing from {line}");
        }
        // The box-1 hung process read 1 thread / 15 MB; that must be visible.
        let torn = StallProbe {
            child_threads: Some(1),
            child_rss_mb: Some(15),
            ..Default::default()
        };
        let line = format_stall_probe(&torn);
        assert!(line.contains("1 threads") && line.contains("15 MB rss"));
        // No measurement is never rendered as a measurement of zero.
        let none = format_stall_probe(&StallProbe::default());
        assert!(none.contains("unknown"), "{none}");
        assert!(!none.contains("0.0% of a core"), "{none}");
        assert!(!none.contains("0 MB"), "{none}");
    }

    #[test]
    fn the_stall_probe_reads_a_live_process() {
        // Our own pid is always there: RSS and host CPU must be real numbers,
        // and the disk figure must be present on a machine that has disks.
        let p = collect_stall_probe(std::process::id());
        assert!(p.child_rss_mb.unwrap_or(0) > 0, "{p:?}");
        assert!(p.host_cpu_pct.is_some(), "{p:?}");
        assert!(p.free_mem_mb.unwrap_or(0) > 0, "{p:?}");
    }

    #[test]
    fn the_output_clock_remembers_the_last_line_and_its_age() {
        let clock = NodeSilence::default();
        assert!(clock.snapshot().is_none());
        clock.observe("2026-12-01 19:43:14 [zzz] Idle (1 peers), best: #398975");
        let (age, line) = clock.snapshot().expect("a line was observed");
        assert!(age < std::time::Duration::from_secs(5));
        assert!(line.contains("best: #398975"), "{line}");
        clock.observe("19:51:23 Timeout while trying to acquire a write lock");
        assert!(clock.snapshot().unwrap().1.contains("write lock"));
    }

    // ── #326: an update-check failure must name its class ───────────────────

    #[test]
    fn access_denied_update_failure_is_named_as_a_local_denial() {
        // Box 2 logged exactly this and it was read as a network problem.
        let m = classify_update_error("Access is denied. (os error 5)");
        assert!(m.contains("Access is denied. (os error 5)"), "{m}");
        assert!(m.contains("LOCAL permission/antivirus denial"), "{m}");
        assert!(m.contains("Defender exclusions"), "{m}");
        // The io::Error path and the Win32-code path both classify.
        let m = classify_update_error("permission denied");
        assert!(m.contains("LOCAL permission/antivirus denial"), "{m}");
        let m = classify_update_error("failed to stat: os error 5");
        assert!(m.contains("LOCAL permission/antivirus denial"), "{m}");
    }

    #[test]
    fn a_network_update_failure_is_not_mislabelled_as_a_permission_problem() {
        let e =
            "error sending request for url (https://gpncoin.ai/releases.json): connection refused";
        let m = classify_update_error(e);
        assert_eq!(m, e, "a connectivity failure is passed through unchanged");
        assert!(!m.contains("permission"), "{m}");
        // A manifest/signature failure is likewise not a local denial.
        let m = classify_update_error("manifest signature did not verify");
        assert!(!m.contains("LOCAL permission"), "{m}");
    }

    #[test]
    fn home_is_adopted_from_userprofile_only_when_missing() {
        // Already set: leave it alone (a POSIX box must keep its HOME).
        assert_eq!(
            adopt_home_from_userprofile(Some("/home/tester"), Some("C:\\U")),
            None
        );
        // The Windows task case (#185): no HOME, USERPROFILE present.
        assert_eq!(
            adopt_home_from_userprofile(None, Some("C:\\Users\\Jeremy Guo")),
            Some("C:\\Users\\Jeremy Guo".to_string())
        );
        // Empty HOME counts as missing; a trailing separator is trimmed.
        assert_eq!(
            adopt_home_from_userprofile(Some(""), Some("C:\\Users\\tester\\")),
            Some("C:\\Users\\tester".to_string())
        );
        // Nothing to adopt: unchanged behaviour, and no spurious log line.
        assert_eq!(adopt_home_from_userprofile(None, None), None);
        assert_eq!(adopt_home_from_userprofile(Some(" "), Some("  ")), None);
    }

    /// A fully-populated config for tests that must not touch the real
    /// environment (no `Config::load`, no network, no wallet).
    pub(super) fn test_config() -> Config {
        Config {
            chain: "dev".into(),
            signer: "//Alice".into(),
            account: "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY".into(),
            endpoint: "ws://127.0.0.1:9944".into(),
            base_path: PathBuf::from("/tmp/gpn-test-base"),
            rpc_port: 9944,
            node_key: None,
            node_key_file: None,
            bootnodes: vec![],
            reserved_peers: vec![],
            bootnodes_url: vec![],
            public_addr: None,
            author: None,
            node_args: vec![],
            provider_endpoint: None,
            assign_token: String::new(),
            ollama: "http://127.0.0.1:11434".into(),
            listen: "0.0.0.0:8093".into(),
            gflops: 0,
            capacity: 1,
            poll_ms: 300,
            diffusion: false,
            diffusion_poll_ms: 2000,
            audio: false,
            ml: false,
            ml_poll_ms: 2000,
            finetune: false,
            finetune_poll_ms: 4000,
            ap: false,
            ap_listen: String::new(),
            bin_dir: PathBuf::from("/tmp/gpn-test-bin"),
            status_secs: 15,
            autostart: false,
            auto_update: true,
            update_url: update::MANIFEST_URL.to_string(),
            update_check_hours: 6,
            update_spread_secs: 0,
            update_restart: true,
            update_check: true,
            // Row 275: a test config is not a canary and defers to the
            // published proof like any ordinary node.
            canary: false,
            canary_url: update::CANARY_STATE_URL.to_string(),
            min_version_enforce: true,
            standby: false,
            config_path: None,
            gui: false,
            gui_listen: gpn_agent::gui::DEFAULT_LISTEN.to_string(),
            force_idle: false,
        }
    }

    /// The spread schedule is only as unique as its seed: the payout account is
    /// per-node and survives upgrades, and a node with no account yet must fall
    /// back to something unique rather than to a constant.
    #[test]
    fn update_identity_is_per_node_and_not_the_signer() {
        let mut cfg = test_config();
        cfg.account = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY".into();
        cfg.signer = "//Alice".into();
        cfg.base_path = PathBuf::from("/home/a/.gpn");
        let a = cfg.update_identity();
        assert!(a.starts_with("account:"), "the account wins: {a}");
        assert!(!a.contains("Alice"), "the signer must never be hashed: {a}");

        cfg.account = "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty".into();
        assert_ne!(a, cfg.update_identity(), "two nodes, two phases");

        // No account (dev chain, pre-wallet): the base path distinguishes nodes.
        cfg.account = "  ".into();
        cfg.base_path = PathBuf::from("/home/a/.gpn");
        let p1 = cfg.update_identity();
        cfg.base_path = PathBuf::from("/home/b/.gpn");
        assert!(p1.starts_with("path:"), "{p1}");
        assert_ne!(p1, cfg.update_identity());
    }

    fn node_spec(cfg: &Config) -> ChildSpec {
        build_children(cfg)
            .into_iter()
            .find(|s| s.label == "node")
            .expect("a node child is always built")
    }

    /// The cutoff must actually change what the child is launched with: an
    /// out-of-date node keeps syncing but never announces itself, and tells the
    /// node binary (via `GPN_STANDBY`) not to mine.
    #[test]
    fn standby_node_neither_announces_nor_mines() {
        let mut cfg = test_config();
        cfg.standby = true;
        let spec = node_spec(&cfg);
        assert!(
            spec.argv.iter().any(|a| a == "--no-seed"),
            "standby must not advertise as a seed: {:?}",
            spec.argv
        );
        assert!(
            spec.argv.iter().any(|a| a == "--no-discoverable"),
            "standby must not accept/publish an endpoint: {:?}",
            spec.argv
        );
        assert!(
            spec.envs
                .iter()
                .any(|(k, v)| k == "GPN_STANDBY" && v == "1"),
            "the node must be told to skip the miner: {:?}",
            spec.envs
        );
        // It still syncs: nothing about --sync / --chain is dropped.
        assert!(spec.argv.iter().any(|a| a == "--sync"));
        assert!(spec.argv.iter().any(|a| a == "dev"));
    }

    #[test]
    fn a_supported_node_announces_and_mines() {
        let cfg = test_config();
        assert!(!cfg.standby);
        let spec = node_spec(&cfg);
        assert!(!spec.argv.iter().any(|a| a == "--no-seed"));
        assert!(!spec.argv.iter().any(|a| a == "--no-discoverable"));
        assert!(!spec.envs.iter().any(|(k, _)| k == "GPN_STANDBY"));
    }

    /// Both the config default and the `GPN_AUTO_UPDATE` env helper are
    /// **opt-out**: auto-update is on unless explicitly disabled.
    #[test]
    fn auto_update_env_helper_is_opt_out() {
        let cfg = test_config();
        assert!(cfg.auto_update);
        assert!(update::auto_update_enabled(None));
        assert!(!update::auto_update_enabled(Some("0")));
        assert!(update::auto_update_enabled(Some("1")));
    }

    #[test]
    fn fresh_dir_requests_archive() {
        let b = td("fresh");
        assert!(!db_exists_at(&b));
        assert_eq!(pruning_plan(&[], &b), PruningPlan::Archive);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn legacy_db_is_left_alone() {
        let b = td("legacy");
        mk_db(&b);
        // No marker → legacy/unknown (e.g. old --state-pruning 256) → do NOT
        // force archive (that would crash-loop 'Incompatible pruning modes').
        assert_eq!(pruning_plan(&[], &b), PruningPlan::LeaveAlone);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn pruning_flags_are_chosen_from_the_db_that_exists_now() {
        // The heal replaces the DB, so the mode that was right at startup can be
        // wrong at the next spawn. `apply_pruning` is called per spawn for exactly
        // that reason (box 1, 2026-11-13: fork healed into a 256 DB while the
        // supervisor still asked for archive, and the node never started again).
        let legacy = td("spawn-legacy");
        mk_db(&legacy);
        let mut args = Vec::new();
        apply_pruning(&mut args, &legacy, None);
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--state-pruning" && w[1] == "256"),
            "a marker-less DB must be asked for 256, got {args:?}"
        );
        assert!(!args.iter().any(|a| a == "archive"));

        // …and once the base carries the archive marker (fresh or imported
        // archive DB), the same call asks for archive.
        std::fs::write(legacy.join(".gpn-pruning-archive"), b"archive\n").unwrap();
        let mut args = Vec::new();
        apply_pruning(&mut args, &legacy, None);
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--state-pruning" && w[1] == "archive"),
            "a marked DB must be asked for archive, got {args:?}"
        );
        let _ = std::fs::remove_dir_all(&legacy);
    }

    /// Row 312, box 2 (2026-11-28): the DB stores `Constrained(256)` while the
    /// directory carries an archive marker (left by a heal / an imported
    /// snapshot), so `pruning_plan` says archive and the node dies on every
    /// respawn with `Incompatible pruning modes`. The child's own error has to
    /// be the authority — learn the stored mode and ask for it on the next spawn.
    #[test]
    fn a_failed_start_teaches_the_next_spawn_the_mode_the_db_stores() {
        let b = td("learned-pruning");
        mk_db(&b);
        write_archive_marker(&b); // what the directory says…
        let mut cfg = test_config();
        cfg.base_path = b.clone();
        let spec = node_spec(&cfg);

        // …and what the supervisor would ask for before it has been told: archive,
        // i.e. the exact flags that crash-loop that DB.
        let before = effective_argv(&spec);
        assert!(
            before
                .windows(2)
                .any(|w| w[0] == "--state-pruning" && w[1] == "archive"),
            "the directory-only plan must show the defect being fixed: {before:?}"
        );

        // What the node prints when it dies (box 2's exact text, 2026-11-28).
        let learn = spec
            .prune_learn
            .clone()
            .expect("the chain-node child learns from its own output");
        assert!(learn.observe(
            "Error: Service(State Database error: Incompatible pruning modes \
             [stored: Constrained(Constraints { max_blocks: Some(256) }); requested: ArchiveAll])"
        ));

        // The next spawn — the same spec, the same DB, the same directory — now
        // asks for the mode the DB actually stores, and nothing else.
        let after = effective_argv(&spec);
        assert!(
            after
                .windows(2)
                .any(|w| w[0] == "--state-pruning" && w[1] == "256"),
            "the learned mode must be requested: {after:?}"
        );
        assert!(
            after
                .windows(2)
                .any(|w| w[0] == "--blocks-pruning" && w[1] == "256"),
            "state and blocks pruning must agree: {after:?}"
        );
        assert!(
            !after.iter().any(|a| a == "archive"),
            "the mode that crashed the DB must be gone: {after:?}"
        );

        // Lines that are not the mismatch teach nothing.
        assert!(!learn.observe("[node] idle"));
        assert_eq!(learn.mode().as_deref(), Some("256"));
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The remediation depends on the child's stderr actually reaching the
    /// learner — the plumbing, not just the parser. A real child, a real pipe.
    #[cfg(unix)]
    #[test]
    fn the_output_pump_learns_the_stored_mode_from_a_real_child() {
        let learn = Arc::new(PruneLearning::default());
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(
                "echo 'Error: Incompatible pruning modes [stored: Constrained(Constraints { \
                 max_blocks: Some(256) }); requested: ArchiveAll]' >&2",
            )
            .stderr(Stdio::piped())
            .spawn()
            .expect("sh runs on this host");
        let err = child.stderr.take().expect("stderr piped");
        pump(err, "[test]", Some(learn.clone()), None)
            .join()
            .unwrap();
        let _ = child.wait();
        assert_eq!(learn.mode().as_deref(), Some("256"));
    }

    // ── row 313: node.log encoding, repeats, size ─────────────────────────────

    /// Encode text the way Windows PowerShell 5.1's `Tee-Object` wrote
    /// `node.log`: UTF-16LE, NO BOM (box 2's 342 MB file, 2026-11-28).
    fn utf16le_no_bom(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    #[test]
    fn a_utf16le_node_log_from_the_old_powershell_launcher_reads_back_as_utf8() {
        let line = "[diffuse] [provider] claim pass skipped: attestation record UNKNOWN (no chain connection to ws://127.0.0.1:9944)";
        // What box 2 showed: the same line repeated, plus the pruning error that
        // a default-ANSI reader could not see.
        let text = format!(
            "{line}\r\n{line}\r\n{line}\r\nError: Incompatible pruning modes [stored: Constrained(Constraints {{ max_blocks: Some(256) }}); requested: ArchiveAll]\r\n"
        );
        let raw = utf16le_no_bom(&text);
        assert!(
            nodelog::looks_utf16le(&raw),
            "the fixture must look like the real file"
        );

        let (out, notes) = nodelog::normalize_bytes(&raw, 0);

        // A non-Windows reader: plain UTF-8 bytes, no BOM, no NULs.
        assert_eq!(out.first(), Some(&b'['), "no UTF-8 BOM, no UTF-16 marker");
        assert!(!out.contains(&0), "no UTF-16 NUL bytes survive");
        let read_back = std::str::from_utf8(&out).expect("valid UTF-8 for any reader");
        assert_eq!(read_back, text);
        assert!(
            read_back.contains("Incompatible pruning modes"),
            "the diagnostic line must be readable: {read_back}"
        );
        assert!(
            notes.iter().any(|n| n.contains("UTF-16LE")),
            "the reason for the rewrite is recorded: {notes:?}"
        );
    }

    #[test]
    fn a_node_log_over_the_cap_keeps_a_whole_line_tail() {
        let mut raw = String::new();
        for i in 0..200 {
            raw.push_str(&format!("[node] line {i:03} padding padding padding\n"));
        }
        let (out, notes) = nodelog::normalize_bytes(raw.as_bytes(), 500);
        assert!(out.len() as u64 <= 500, "cap honoured: {} bytes", out.len());
        let text = std::str::from_utf8(&out).unwrap();
        assert!(
            text.starts_with("[node] line "),
            "starts on a whole line: {text:.40}"
        );
        assert!(text.ends_with('\n'), "ends on a line boundary");
        assert!(text.contains("line 199"), "the newest line survives");
        assert!(!text.contains("line 000"), "the oldest lines are gone");
        assert!(!notes.is_empty(), "the trim is reported");
    }

    #[test]
    fn trim_to_cap_leaves_the_newest_whole_lines_on_disk() {
        let d = td("logtrim");
        let p = d.join("node.log");
        let mut body = String::new();
        for i in 0..1000 {
            body.push_str(&format!("line {i:04} xxxxxxxxxxxxxxxxxxxxxxxxx\n"));
        }
        std::fs::write(&p, &body).unwrap();
        let removed = nodelog::trim_to_cap(&p, 1000).expect("trim works on a real file");
        assert!(removed > 0);
        let after = std::fs::read_to_string(&p).expect("still valid UTF-8");
        assert!(after.len() as u64 <= 1000);
        assert!(after.starts_with("line "));
        assert!(after.contains("line 0999"), "the tail is kept");
        // Second call on a file under the cap is a no-op.
        assert_eq!(nodelog::trim_to_cap(&p, 1000).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn repeated_identical_child_lines_are_collapsed_with_a_count() {
        let mut c = RepeatCollapser::default();
        let mut out = Vec::new();
        for _ in 0..4321 {
            c.feed(
                "[diffuse] claim pass skipped: attestation record UNKNOWN",
                &mut out,
            );
        }
        c.feed("[node] idle", &mut out);
        c.finish(&mut out);
        assert_eq!(out.len(), 3, "one line + count + the next line: {out:?}");
        assert_eq!(
            out[0],
            "[diffuse] claim pass skipped: attestation record UNKNOWN"
        );
        assert_eq!(out[1], "[previous line repeated 4320 more times]");
        assert_eq!(out[2], "[node] idle");
    }

    #[test]
    fn the_windows_install_layouts_put_node_log_beside_start_node_cmd() {
        // GPN_NODE_LOG is not set in this test process; the layouts decide.
        let base = PathBuf::from("/home/tester/.gpn");
        assert_eq!(
            nodelog::path_for(&base, Some(Path::new("C:\\gpn\\bin\\gpn_node.exe")))
                .display()
                .to_string(),
            "C:\\gpn\\node.log"
        );
        assert_eq!(
            nodelog::path_for(
                &base,
                Some(Path::new("C:\\gpn\\data\\update\\0.3.86\\gpn_node.exe"))
            )
            .display()
            .to_string(),
            "C:\\gpn\\node.log"
        );
        // A plain Unix build (this host): the state dir's own node.log.
        assert_eq!(
            nodelog::path_for(&base, Some(Path::new("/opt/gpn/target/release/gpn_node"))),
            base.join("node.log")
        );
    }

    /// Row 317, measured on box 1: the launcher's `>>` handle denies write, so
    /// the cap cannot be applied for the whole run. The start-up line must say
    /// that, not "capped at N bytes" while the file is 536 MB.
    #[test]
    fn a_cap_that_cannot_be_enforced_is_not_announced_as_enforced() {
        let p = Path::new("C:\\gpn\\node.log");
        let denied = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The process cannot access the file because it is being used by another process. \
             (os error 32)",
        );
        let bad = nodelog::cap_line(
            p,
            8388608,
            &Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "The process cannot access the file because it is being used by another process. \
                 (os error 32)",
            )),
        );
        assert!(
            bad.contains("NOT in force"),
            "must not claim the cap: {bad}"
        );
        assert!(!bad.contains("capped at"), "no false claim: {bad}");
        assert!(bad.contains("os error 32"), "carries the OS reason: {bad}");

        let good = nodelog::cap_line(p, 8388608, &Ok(()));
        assert!(good.contains("capped at 8388608 bytes"), "{good}");
        assert!(!good.contains("NOT in force"), "{good}");

        let off = nodelog::cap_line(p, 0, &Err(denied));
        assert!(off.contains("size cap disabled"), "{off}");
    }

    /// The probe has to distinguish "writable" from "held by the launcher".
    #[test]
    fn the_write_probe_reports_a_file_it_cannot_write() {
        let b = td("logprobe");
        std::fs::create_dir_all(&b).unwrap();
        let p = b.join("node.log");
        std::fs::write(&p, b"x\n").unwrap();
        assert!(
            nodelog::writable(&p).is_ok(),
            "a plain file must be writable"
        );
        let missing = b.join("nope.log");
        assert!(
            nodelog::writable(&missing).is_err(),
            "a missing log is not silently reported as writable"
        );
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn marked_archive_db_keeps_archive() {
        let b = td("marked");
        mk_db(&b);
        write_archive_marker(&b);
        assert_eq!(pruning_plan(&[], &b), PruningPlan::ArchiveKeep);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn explicit_node_args_respected() {
        let b = td("explicit");
        mk_db(&b); // even with an existing DB, explicit flags win
        assert_eq!(
            pruning_plan(&args(&["--state-pruning", "256"]), &b),
            PruningPlan::Explicit
        );
        assert_eq!(
            pruning_plan(&args(&["--pruning=256"]), &b),
            PruningPlan::Explicit
        );
        assert_eq!(
            pruning_plan(&args(&["--blocks-pruning", "archive"]), &b),
            PruningPlan::Explicit
        );
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn explicit_base_wins_over_legacy_db() {
        // Row 382: the configured dir is authoritative even when it is empty and
        // the OS-default legacy dir holds a DB. This used to return `legacy`,
        // which is how box 3 restarted onto an ancient chain.
        let pinned = td("pinned-empty");
        let legacy = td("legacy-os");
        mk_db(&legacy);
        assert_eq!(
            resolve_effective_base_with(Some(pinned.clone()), Some(legacy.clone())),
            pinned
        );
        let _ = std::fs::remove_dir_all(&pinned);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[test]
    fn unconfigured_legacy_only_db_is_detected_for_refusal() {
        // Nothing configured + only the legacy DB exists -> refused, never
        // silently adopted. Pinned default injected so the test is deterministic.
        let pinned = td("pinned-absent");
        let legacy = td("legacy-only");
        mk_db(&legacy);
        assert_eq!(
            legacy_db_conflict_with(&None, Some(legacy.clone()), pinned.clone()),
            Some((legacy.clone(), pinned.clone()))
        );
        // Configured explicitly -> never a conflict, whatever the legacy holds.
        assert!(legacy_db_conflict_with(
            &Some(pinned.clone()),
            Some(legacy.clone()),
            pinned.clone()
        )
        .is_none());
        let _ = std::fs::remove_dir_all(&pinned);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[test]
    fn configured_base_never_refuses_even_with_legacy_db() {
        let pinned = td("cfg-pinned");
        let legacy = td("cfg-legacy");
        mk_db(&legacy);
        assert!(legacy_db_conflict(&Some(pinned.clone()), Some(legacy.clone())).is_none());
        let _ = std::fs::remove_dir_all(&pinned);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[test]
    fn pinned_db_wins_over_empty_legacy() {
        let pinned = td("pinned-db");
        mk_db(&pinned);
        let legacy = td("legacy-empty");
        assert_eq!(
            resolve_effective_base_with(Some(pinned.clone()), Some(legacy.clone())),
            pinned
        );
        let _ = std::fs::remove_dir_all(&pinned);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[test]
    fn the_install_summary_states_the_balance_or_a_dash() {
        // Item #211 (a): a number when the read worked, an explicit dash naming
        // the next command when it did not — never a fabricated 0.
        let line = balance_summary_line(Some(2386909.263740634));
        assert_eq!(line, "2386909.263741 GPN (free, on chain)");
        let dash = balance_summary_line(None);
        assert!(dash.starts_with('—'), "{dash}");
        assert!(dash.contains("gpn_wallet balance"), "{dash}");
        assert!(!dash.contains("0.000000"), "{dash}");
    }

    #[test]
    fn row_387_no_lock_refuses_the_name_sweep_without_force() {
        // With no lock file the sweep must not run: nothing attributes a live
        // `gpn*` process to this data dir (box 3, 2026-12-06 killed a live
        // node this way). `--force` is the only opt-in.
        assert!(!may_sweep_by_name(false, false));
        assert!(may_sweep_by_name(false, true));
        assert!(may_sweep_by_name(true, false));
        assert!(may_sweep_by_name(true, true));
        let line = no_lock_refusal(Path::new("C:/base/supervisor.lock"));
        assert!(line.contains("supervisor.lock"), "{line}");
        assert!(line.contains("--force"), "the fix must be named: {line}");
    }

    #[test]
    fn stop_clears_a_stale_lock_but_not_a_held_one() {
        let base = td("lock-clear");
        let path = SupervisorLock::path_for(&base);
        std::fs::write(&path, "pid=999999 started=0 version=0 exe=x\n").unwrap();
        assert!(
            clear_stale_lock(&base),
            "a lock nobody holds must be cleared"
        );
        assert!(!path.exists());

        std::fs::write(&path, "pid=1 started=0 version=0 exe=x\n").unwrap();
        let held = SupervisorLock::acquire(&base)
            .unwrap()
            .expect("take the lock");
        assert!(!clear_stale_lock(&base), "a held lock must survive --stop");
        assert!(path.exists());
        drop(held);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn default_base_path_is_pinned() {
        // Sanity: a pinned default exists on both platforms (never empty).
        assert!(!default_base_path().as_os_str().is_empty());
    }

    #[test]
    fn ascii_no_emoji_flag_forces_ascii() {
        // `--no-emoji` is deterministic regardless of the host OS / env.
        assert!(ascii_mode_default(&args(&["--no-emoji"])));
    }

    #[test]
    fn ascii_safe_leaves_ascii_untouched() {
        assert_eq!(to_ascii_safe("plain ascii 123"), "plain ascii 123");
    }

    #[test]
    fn ascii_safe_replaces_emoji_and_keeps_text() {
        // The mojibake sources: warning sign + variation selector, and emoji.
        assert_eq!(to_ascii_safe("\u{26a0}\u{fe0f}  ollama"), "!  ollama");
        assert_eq!(to_ascii_safe("sleep \u{1f4a4} now"), "sleep [zzz] now");
        // Unknown emoji → `?` (still ASCII, never mojibake).
        assert_eq!(to_ascii_safe("trophy \u{1f3c6}"), "trophy [win]");
        assert_eq!(to_ascii_safe("mystery \u{1f47d}"), "mystery ?");
    }

    #[test]
    fn ascii_safe_output_is_always_ascii() {
        let s = "\u{26a0}\u{fe0f} \u{1f680} \u{2705} \u{2014} \u{2026} \u{2022}";
        assert!(to_ascii_safe(s).is_ascii());
    }

    // ── referral flag (`--ref`) ────────────────────────────────────────────

    #[test]
    fn ref_flag_is_parsed_in_every_published_form() {
        // `--ref CODE`
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--ref", "abc123"])),
            Some(RefArg::Code("abc123".into()))
        );
        // `--ref=CODE`
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--ref=abc123"])),
            Some(RefArg::Code("abc123".into()))
        );
        // The exact Windows snippet order: --setup then --ref.
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--setup", "--ref", "abc123"])),
            Some(RefArg::Code("abc123".into()))
        );
        // …and the other order, and with other flags around it.
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--ref", "abc123", "--setup"])),
            Some(RefArg::Code("abc123".into()))
        );
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--gui", "--ref=abc123", "--setup"])),
            Some(RefArg::Code("abc123".into()))
        );
        // A bare --ref (nothing after it) is reported, not silently dropped.
        assert_eq!(
            ref_from_argv(&args(&["gpn_node", "--ref"])),
            Some(RefArg::MissingValue)
        );
        // No flag at all: nothing to do (the pre-referral world).
        assert_eq!(ref_from_argv(&args(&["gpn_node", "--setup"])), None);
        assert_eq!(ref_from_argv(&args(&["gpn_node"])), None);
    }

    #[test]
    fn apply_ref_arg_writes_once_and_never_fails() {
        let dir = td("ref-apply");
        let p = dir.join("referral");

        // First write wins.
        apply_ref_arg(&args(&["gpn_node", "--setup", "--ref", "team-alpha"]), &p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "team-alpha\n");

        // A different code later changes nothing (log line only, no panic).
        apply_ref_arg(&args(&["gpn_node", "--ref=other-team"]), &p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "team-alpha\n");
    }

    #[test]
    fn apply_ref_arg_records_the_referrer_address_beside_a_derived_code() {
        use gpn_agent::referral::{address_path, derive_code, display_form, read};
        const ALICE: &str = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";
        let dir = td("ref-derived");
        let p = dir.join("referral");
        let code = display_form(&derive_code(ALICE).unwrap());

        // The operator copies `--ref GPN-…@<referrer address>` from /join.
        apply_ref_arg(
            &args(&["gpn_node", "--ref", &format!("{code}@{ALICE}")]),
            &p,
        );
        assert_eq!(read(&p).as_deref(), Some(code.as_str()));
        assert_eq!(read(&address_path(&p)).as_deref(), Some(ALICE));

        // Reinstalling the same wallet reproduces the same code: derivation is
        // a pure function of the address, so re-running it changes nothing.
        let again = display_form(&derive_code(ALICE).unwrap());
        assert_eq!(again, code);
        apply_ref_arg(
            &args(&["gpn_node", "--ref", &format!("{again}@{ALICE}")]),
            &p,
        );
        assert_eq!(read(&p).as_deref(), Some(code.as_str()));

        // A later, different referrer cannot re-point the attribution.
        apply_ref_arg(&args(&["gpn_node", "--ref", "other-team"]), &p);
        assert_eq!(read(&p).as_deref(), Some(code.as_str()));
        assert_eq!(read(&address_path(&p)).as_deref(), Some(ALICE));
    }

    #[test]
    fn apply_ref_arg_rejects_bad_codes_without_creating_the_file() {
        let dir = td("ref-bad");
        let p = dir.join("referral");

        for bad in ["abc", "has space", "quote\"d", "<script>", ""] {
            apply_ref_arg(&args(&["gpn_node", "--ref", bad]), &p);
            assert!(!p.exists(), "{bad:?} must not create the referral file");
        }
        apply_ref_arg(&args(&["gpn_node", "--ref"]), &p);
        assert!(!p.exists(), "a bare --ref must not create the file");
    }

    /// Every provider child must be told where the access point is: a child
    /// left with `GPN_AP_URL` unset would (now) default correctly, but the
    /// supervisor resolves it once so the "defaulting" line is logged once
    /// rather than five times. An explicit empty value is forwarded as empty,
    /// which is what makes "disabled" stay disabled.
    #[test]
    fn provider_children_inherit_the_resolved_access_point() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = std::env::var_os("GPN_AP_URL");
        let ap_of = |specs: &[ChildSpec]| {
            specs
                .iter()
                .find(|s| s.label == "provider")
                .expect("provider child")
                .envs
                .iter()
                .find(|(k, _)| k == "GPN_AP_URL")
                .map(|(_, v)| v.clone())
                .expect("provider child must carry GPN_AP_URL")
        };

        std::env::remove_var("GPN_AP_URL");
        assert_eq!(
            ap_of(&build_children(&test_config())),
            gpn_agent::assign_pull::DEFAULT_AP_URL,
            "unset -> canonical default"
        );

        std::env::set_var("GPN_AP_URL", "http://ap.test:9000/");
        assert_eq!(
            ap_of(&build_children(&test_config())),
            "http://ap.test:9000",
            "explicit value wins (normalised)"
        );

        std::env::set_var("GPN_AP_URL", "");
        assert_eq!(
            ap_of(&build_children(&test_config())),
            "",
            "explicit empty stays empty -> children warn, no silent default"
        );

        match old {
            Some(v) => std::env::set_var("GPN_AP_URL", v),
            None => std::env::remove_var("GPN_AP_URL"),
        }
    }

    #[test]
    fn every_node_supervises_a_loopback_access_point() {
        let dir = td("ap-child");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gpn_scheduler"), b"stub").unwrap();

        let mut cfg = test_config();
        cfg.bin_dir = dir;
        cfg.ap = true;
        cfg.ap_listen = String::new();

        let specs = build_children(&cfg);
        let ap = specs.iter().find(|s| s.label == "ap").expect("ap child");
        assert_eq!(ap.prefix, "[ap]");
        let listen = ap
            .argv
            .windows(2)
            .find(|w| w[0] == "--listen")
            .map(|w| w[1].clone())
            .expect("ap child must carry --listen");
        // A leaf binds loopback only; a dialable node binds all interfaces.
        // Which one applies depends on this host's dialability record, so
        // assert the invariant rather than the host-specific value.
        assert!(
            listen == AP_LOOPBACK_LISTEN || listen == AP_PUBLIC_LISTEN,
            "ap listens on :{AP_PORT} — got {listen}"
        );
        assert!(ap.argv.iter().any(|a| a == "--signer-uri"));
        assert!(ap.argv.iter().any(|a| a == "--endpoint"));

        // The listen choice: loopback unless the record says dialable.
        let dial = td("ap-dial");
        std::fs::create_dir_all(&dial).unwrap();
        let path = dial.join("dialability.json");
        std::fs::write(&path, r#"{"dialable": true}"#).unwrap();
        assert_eq!(ap_listen_addr("", &path), "0.0.0.0:8092");
        std::fs::write(&path, r#"{"dialable": false}"#).unwrap();
        assert_eq!(ap_listen_addr("", &path), "127.0.0.1:8092");
        // A missing or garbage record is a leaf, never public.
        assert_eq!(
            ap_listen_addr("", &dial.join("nope.json")),
            "127.0.0.1:8092"
        );
        // An explicit setting always wins.
        assert_eq!(ap_listen_addr("127.0.0.1:9999", &path), "127.0.0.1:9999");

        // Opt-out: no ap child at all.
        cfg.ap = false;
        assert!(build_children(&cfg).iter().all(|s| s.label != "ap"));
    }

    #[test]
    fn console_close_child_exit_is_recorded_once_with_child_and_code() {
        let dir = td("exit-record");
        let path = dir.join("last-exit.json");
        let notified: Arc<Mutex<Vec<(&'static str, Option<i32>)>>> =
            Arc::new(Mutex::new(Vec::new()));

        // The measured 2026-11-04 facts: `diffuse` and `heartbeat` both died
        // with 0xC000013A (signed -1073741510).
        record_child_exit_once("diffuse", Some(-1_073_741_510), 2_137, &notified, &path);
        record_child_exit_once("heartbeat", Some(-1_073_741_510), 2_137, &notified, &path);
        // A restart loop must not append the same reason again.
        record_child_exit_once("diffuse", Some(-1_073_741_510), 1, &notified, &path);

        let reports = exit_report::read_reports(&path);
        assert_eq!(
            reports.len(),
            2,
            "one record per child+code, not per restart"
        );
        assert_eq!(reports[0].kind, "console-closed");
        assert_eq!(reports[0].code, -1_073_741_510);
        assert!(reports[0].detail.contains("diffuse"));
        assert!(reports[0].detail.contains("-1073741510"));
        assert!(!reports[0].remediation.trim().is_empty());
        assert!(reports[0].remediation.contains("detached"));
        assert_eq!(reports[1].kind, "console-closed");
        assert!(reports[1].detail.contains("heartbeat"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── #234: a console teardown is not a machine shutdown ───────────────────

    /// The discriminator must be the OS's own answer, and both readings must be
    /// distinct. Before #234 the handler printed "the machine is shutting down"
    /// for every `CTRL_SHUTDOWN_EVENT`, so an update that tore down the console
    /// tree looked like a machine shutdown (5th machine, 2026-11-21).
    #[test]
    fn a_console_teardown_is_not_a_machine_shutdown() {
        assert_eq!(
            classify_shutdown_event(0),
            ShutdownMeaning::ConsoleTeardown,
            "SM_SHUTTINGDOWN=0 means the OS is NOT shutting down -> teardown"
        );
        assert_eq!(
            classify_shutdown_event(1),
            ShutdownMeaning::MachineShutdown,
            "SM_SHUTTINGDOWN=1 is a real session end"
        );
    }

    /// Both readings must survive in `last-exit.json` as different slugs with a
    /// readable cause, so a support engineer can tell them apart after the fact.
    #[test]
    fn teardown_and_shutdown_get_distinct_slugs_in_the_exit_ledger() {
        let dir = td("exit-shutdown-meaning");
        let path = dir.join("last-exit.json");

        for (kind, detail) in [
            (
                exit_report::ExitKind::CONSOLE_TEARDOWN,
                exit_report::CONSOLE_TEARDOWN_DETAIL,
            ),
            (
                exit_report::ExitKind::SYSTEM_SHUTDOWN,
                "the machine is shutting down (SM_SHUTTINGDOWN=1)",
            ),
        ] {
            let r = exit_report::new_report(kind, detail, exit_report::default_fix(kind));
            exit_report::record_at(&path, &r).expect("record the shutdown meaning");
        }

        let reports = exit_report::read_reports(&path);
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].kind, "console-teardown");
        assert_eq!(reports[1].kind, "system-shutdown");
        assert_ne!(
            reports[0].kind, reports[1].kind,
            "one slug for both events is the defect"
        );
        assert!(
            reports[0].detail.contains("not a machine shutdown"),
            "the teardown record must say what it is not: {}",
            reports[0].detail
        );
        assert!(reports[0].remediation.contains("nothing to fix"));
        assert!(reports[1].remediation.contains("nothing to fix"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_binary_verb_never_starts_a_stack() {
        // The exact invocation an old `--ensure-node-key` produced (queue #145).
        assert_eq!(
            chain_binary_verb(&args(&[
                "gpn_node",
                "key",
                "generate-node-key",
                "--file",
                "x"
            ]))
            .as_deref(),
            Some("key")
        );
        // The supervisor's own verbs and flags are untouched.
        assert_eq!(chain_binary_verb(&args(&["gpn_node", "resume"])), None);
        assert_eq!(chain_binary_verb(&args(&["gpn_node", "idle", "30"])), None);
        assert_eq!(
            chain_binary_verb(&args(&["gpn_node", "--ensure-node-key", "--file", "x"])),
            None
        );
        assert_eq!(chain_binary_verb(&args(&["gpn_node"])), None);
    }

    #[test]
    fn ordinary_child_death_is_recorded_as_a_provider_failure() {
        let r = child_exit_report("provider", Some(1), 12);
        assert_eq!(r.kind, "provider");
        assert!(r.detail.contains("provider"));
        assert!(r.detail.contains("exit code 1"));
        assert!(!r.remediation.trim().is_empty());

        let not_dialable = child_exit_report("node", Some(78), 5);
        assert_eq!(not_dialable.kind, "not-dialable");
        assert!(not_dialable.detail.contains("node"));

        let signal = child_exit_report("ml", None, 3);
        assert_eq!(signal.kind, "provider");
        assert!(signal.detail.contains("signal"));
    }
    // ── row 346: one supervisor per data dir, one listener, one lock holder ──

    /// Helper process for the test below. Run as its own process (libtest
    /// `--exact … --ignored`), it behaves like the supervisor's start path:
    /// take the lock, then bind the heartbeat port. If the lock is held it
    /// exits 76 **without binding** — the failed-apply restart that used to
    /// produce a second tree.
    #[test]
    #[ignore]
    fn lock_helper_runs_one_tree() {
        let base = PathBuf::from(std::env::var("GPN_LOCK_TEST_BASE").unwrap());
        let port: u16 = std::env::var("GPN_LOCK_TEST_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let mut lock = match SupervisorLock::acquire(&base) {
            Ok(Some(l)) => l,
            Ok(None) => {
                eprintln!("lock held — refusing to start a second tree");
                std::process::exit(76);
            }
            Err(e) => panic!("lock error: {e}"),
        };
        lock.publish_owner().unwrap();
        let _listener = std::net::TcpListener::bind(("127.0.0.1", port))
            .unwrap_or_else(|e| panic!("the single tree must own the port: {e}"));
        std::fs::write(base.join("ready"), std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(20));
    }

    #[test]
    fn a_second_supervisor_cannot_spawn_a_tree_while_the_first_holds_the_datadir() {
        let base = td("sup-lock");
        // An ephemeral port stands in for 8093; the invariant is the same and
        // the test must never touch the production heartbeat port.
        let port = {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        let exe = std::env::current_exe().unwrap();
        let helper = |base: &Path| {
            Command::new(&exe)
                .args([
                    "--exact",
                    "tests::lock_helper_runs_one_tree",
                    "--ignored",
                    "--nocapture",
                ])
                .env("GPN_LOCK_TEST_BASE", base)
                .env("GPN_LOCK_TEST_PORT", port.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };

        let mut first = helper(&base);
        let ready = base.join("ready");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !ready.exists() {
            if Instant::now() > deadline {
                let _ = first.kill();
                panic!("the first tree never got the lock and the port");
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        // The failed-apply restart: start a second tree while the first lives.
        let second = helper(&base);
        let out = second.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(76),
            "a second supervisor must exit already-running (76), not start: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // One lock holder, and it is the first tree.
        let line = read_lock_holder(&SupervisorLock::path_for(&base)).unwrap();
        assert_eq!(lock_holder_pid(&line), Some(first.id()));

        // One listener: the port is still held, so a bind must fail.
        assert!(
            std::net::TcpListener::bind(("127.0.0.1", port)).is_err(),
            "a second listener appeared on the heartbeat port"
        );

        let _ = first.kill();
        let _ = first.wait();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_stale_lock_record_names_a_pid_but_does_not_block_the_next_start() {
        let base = td("sup-lock-stale");
        std::fs::write(
            SupervisorLock::path_for(&base),
            "pid=999999 started=1 version=0.0.0 exe=/nonexistent\n",
        )
        .unwrap();
        // No process holds it, so the next supervisor gets it.
        let lock = SupervisorLock::acquire(&base).unwrap();
        assert!(lock.is_some(), "a dead holder must not keep the lock");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod idle_cli_tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// `isolate()` points the idle state at a per-test file through the
    /// **process-global** `GPN_IDLE_FILE` env var, so these tests are *not*
    /// independent: running in parallel, one test's `set_var` retargets
    /// another's write and its state file "goes missing".
    /// `..._writes_state_and_resume_clears_it_with_force` failed ~1 run in 4
    /// this way (CI red 2026-10-27 on `--bin gpn_node`). Serialize them; a
    /// test panicking while holding the lock must not poison the rest.
    fn serial() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Point the idle state at a per-test file so the CLI verbs under test can
    /// never touch the operator's real `~/.gpn/idle.json`.
    fn isolate(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("gpn-node-cli-{tag}-{n}.json"));
        std::env::set_var("GPN_IDLE_FILE", &p);
        let _ = std::fs::remove_file(&p);
        p
    }

    /// A port nothing listens on: `peer_count` returns `None`, which is the
    /// "cannot prove another authority exists" case.
    fn dead_port_cfg(tag: &str, force_idle: bool) -> Config {
        let mut c = super::tests::test_config();
        c.rpc_port = 1; // nothing listens on :1
        c.force_idle = force_idle;
        c.config_path = Some(PathBuf::from(format!("/nonexistent/{tag}")));
        c
    }

    #[test]
    fn idle_verb_refuses_an_over_long_window() {
        let _serial = serial();
        let p = isolate("toolong");
        let cfg = dead_port_cfg("toolong", true);
        let argv = vec![
            "gpn_node".to_string(),
            "idle".to_string(),
            "600".to_string(),
        ];
        assert_eq!(run_control_verb(&cfg, &argv), Some(2));
        assert!(
            !p.exists(),
            "a rejected request must not write a state file"
        );

        let argv0 = vec!["gpn_node".to_string(), "idle".to_string(), "0".to_string()];
        assert_eq!(run_control_verb(&cfg, &argv0), Some(2));
    }

    #[test]
    fn idle_verb_refuses_when_the_node_is_the_only_authority() {
        let _serial = serial();
        let p = isolate("sole");
        let cfg = dead_port_cfg("sole", false);
        let argv = vec!["gpn_node".to_string(), "idle".to_string(), "60".to_string()];
        // Exit 3 = refused by the safety valve; nothing is written.
        assert_eq!(run_control_verb(&cfg, &argv), Some(3));
        assert!(!p.exists(), "a refused idle must not write a state file");
    }

    #[test]
    fn idle_verb_writes_state_and_resume_clears_it_with_force() {
        let _serial = serial();
        let p = isolate("force");
        let cfg = dead_port_cfg("force", true);
        let argv = vec!["gpn_node".to_string(), "idle".to_string(), "45".to_string()];
        assert_eq!(run_control_verb(&cfg, &argv), Some(0));
        let st = gpn_agent::idle::read_state_at(&p).expect("state written");
        assert_eq!(st.reason, "cli");
        assert!(st.until > gpn_agent::idle::now_unix());
        assert!(!gpn_agent::idle::claims_allowed());

        let resume = vec!["gpn_node".to_string(), "resume".to_string()];
        assert_eq!(run_control_verb(&cfg, &resume), Some(0));
        assert!(!p.exists());
        assert!(gpn_agent::idle::claims_allowed());

        // Resuming an active node is a no-op success, not an error.
        assert_eq!(run_control_verb(&cfg, &resume), Some(0));
    }

    #[test]
    fn onboarding_rule_is_identical_on_testnet_and_mainnet() {
        // Parity (owner rule 2026-11-05): the chain name must not change the
        // decision. First run with no success marker → attempt on every chain.
        for chain in [
            "testnet",
            "gpn-testnet",
            "/opt/gpn/testnet-spec.json",
            "dev",
            "mainnet",
            "gpn",
            "/opt/gpn/mainnet-spec.json",
        ] {
            assert!(
                should_auto_onboard(chain, false, false),
                "{chain}: a first run with no success marker must attempt onboarding"
            );
            assert!(
                !should_auto_onboard(chain, true, false),
                "{chain}: a success marker must suppress the automatic retry"
            );
            assert!(
                should_auto_onboard(chain, true, true),
                "{chain}: an explicit --onboard always attempts"
            );
        }
    }

    #[test]
    fn failed_onboarding_leaves_no_success_marker() {
        use gpn_agent::onboard::{EntryOutcome, FailureReason};
        // Successes are done: registering them again is pointless.
        for outcome in [
            EntryOutcome::Registered,
            EntryOutcome::RegisteredViaFallback,
            EntryOutcome::RegisteredDirect,
            EntryOutcome::AlreadyRegistered,
        ] {
            assert!(
                onboard_is_done(&outcome),
                "{outcome:?} must write the marker"
            );
        }
        // A failure (and an account that cannot use a free entry) must retry.
        for outcome in [
            EntryOutcome::Failed(FailureReason::SubmitRejected, "rejected".into()),
            EntryOutcome::Failed(FailureReason::PowMiningCancelled, "cancelled".into()),
            EntryOutcome::AlreadyAttested,
        ] {
            assert!(
                !onboard_is_done(&outcome),
                "{outcome:?} must NOT write the marker"
            );
        }
    }

    #[test]
    fn a_normal_start_runs_no_control_verb() {
        let _serial = serial();
        let _ = isolate("normal");
        let cfg = dead_port_cfg("normal", false);
        let argv = vec!["gpn_node".to_string(), "--gui".to_string()];
        assert_eq!(run_control_verb(&cfg, &argv), None);
    }
}
