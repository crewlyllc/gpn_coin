//! gpn_provider_status — a tiny HTTP heartbeat for a provider, polled by the
//! access-point scheduler to learn capabilities + load + latency.
//!
//! `GET /status` → `{ address, gflops, models[], capabilities[], can_pull, active, capacity, vram_mb, ram_mb, gpu_class, tflops, disk_free_mb, disk_total_mb, disk_free_pct, peer_id?, multiaddrs[]?, p2p_port?, listen_addrs[]?, ref? }`
//!
//! `ref` is the referral code this node was installed with — a 4–32 char
//! `[A-Za-z0-9_-]` token chosen by whoever referred the operator. It is read
//! from `$GPN_PREFIX/referral` (write-once; see `gpn_agent::referral`) on every
//! request. The field is **omitted entirely** when the node has no code, so a
//! node installed without `--ref` publishes byte-identical JSON to before.
//!
//! `capabilities[]` lists the JOB TYPES this node serves — `LLMInference`,
//! `ImageGeneration`, `VideoGeneration`, `MLInference`, `FineTuning`. A GPN
//! node is equipped to serve **every** job type by design ("one GPU, one job"
//! means one job *at a time* — mutual exclusion — NOT a restriction on job
//! types). Advertised so the scheduler routes every kind of job here. Override
//! with `--capabilities` (env `CAPABILITIES`); a constrained box that opts a
//! provider out narrows the list.
//!
//! `vram_mb`/`ram_mb` advertise this box's hardware so the scheduler can gate a
//! job that declares a VRAM/RAM floor (item 14 — e.g. video needs a big-VRAM box).
//! They are auto-detected (nvidia-smi / /proc/meminfo on Linux, nvidia-smi /
//! GlobalMemoryStatusEx on Windows) and can be overridden with
//! `--vram-mb`/`--ram-mb` (env `VRAM_MB`/`RAM_MB`); **0 = unknown and is
//! published as `null`, never as `0`** — a `0` would read as a measured fact
//! ("no RAM") and fail every floor, a `null` says "this box did not measure it".
//!
//! `gpu_class` (`discrete`|`integrated`|`unknown`) + `tflops` advertise whether
//! this box has a real (discrete) GPU (item 19 — a CPU/APU integrated GPU must
//! not earn unless it clears an FP32-TFLOPS floor). Auto-detected (nvidia-smi /
//! lspci on Linux, Win32_VideoController on Windows); override with
//! `--gpu-class`/`--tflops` (env `GPU_CLASS`/`TFLOPS`); tflops 0 = unknown.
//!
//! `models[]` is read LIVE from the local Ollama (`GET /api/tags`), so the network
//! always sees what this machine actually has. `can_pull` = Ollama is reachable,
//! i.e. this provider could download a requested model on demand.
//!
//! `peer_id` / `multiaddrs` / `p2p_port` (peer-id publication) let the public
//! directory (`https://gpncoin.ai/seeds.json`) turn this provider into a
//! **dialable** libp2p peer instead of an informational HTTP endpoint. The peer
//! id + listen addresses are read from the node over JSON-RPC
//! (`system_localPeerId` / `system_localListenAddresses`) on **every** publish
//! (bounded by a 5 s TTL, never a long-lived cache).
//!
//! # Identity endpoint vs chain endpoint (2026-10-23 fix)
//!
//! `--endpoint` / `GPN_ENDPOINT` is the *chain* RPC: it may be remote (a public
//! RPC or another box's node) and is used for `state_getStorage` attestation
//! reads. The *identity* — `peer_id` and `system_localListenAddresses` — MUST
//! come from the node that actually serves this provider's p2p port:
//! `--node-endpoint` / `GPN_NODE_ENDPOINT`, default `ws://127.0.0.1:9944`.
//!
//! These used to be the same setting. On box1 the provider script defaulted
//! `GPN_ENDPOINT` to the **seed** node (`ws://gpn-testnet.duckdns.org:9944`),
//! so the heartbeat read the seed's peer id and published
//! `/ip4/23.241.109.255/tcp/30333/p2p/<seed id>` — a healthy-looking provider
//! advertising an identity that cannot complete a handshake on that host. Every
//! peer that trusted it failed to dial. Identity is therefore now read from a
//! dedicated, local-first endpoint, logged at startup, and a failed read
//! publishes `peer_id: null` + `multiaddrs: []` rather than anything cached.
//!
//! # Publishing a dialable address
//!
//! `multiaddrs` must contain **only** endpoints a stranger can dial: never
//! loopback, RFC1918, CGNAT (`100.64/10`) or link-local. The public endpoint is
//! chosen by the same evidence ladder the node's dialability gate uses, in
//! descending order of trust:
//!
//! 1. `GPN_PUBLIC_ADDR` / `--public-addr` — the operator says so.
//! 2. The node's own dialability state file (`GPN_DIALABILITY_STATE`, default
//!    `$HOME/.gpn/dialability.json`) — written by `gpn-node` after the gate
//!    either observed an inbound peer or mapped a port (UPnP-IGD / NAT-PMP).
//! 3. A public listen address — the classic VPS case (bound to a public IP).
//! 4. A STUN-mapped address **on the listen port** (port-preserving NAT).
//!
//! If no rung yields anything, `multiaddrs` is `[]` and every rejected rung is
//! logged with its reason, so an operator can see exactly what to fix instead of
//! guessing why the directory never lists their box.
//!
//! # listen_addrs are diagnostic, never dialable claims
//!
//! Current litep2p builds report `system_localListenAddresses` already carrying
//! `/p2p/<peer_id>` — and some report it **doubled** (`/p2p/<id>/p2p/<id>`,
//! upstream cosmetic bug). Relaying that verbatim made the access point's
//! sanitizer (which correctly requires exactly one trailing `/p2p/<own id>`)
//! reject every address, so the provider looked peer-less. Listen addresses are
//! therefore normalised to `<proto>/<host>/tcp/<port>` before publication and the
//! peer id is appended exactly once, by us.
//!
//! Usage:
//!   gpn_provider_status --listen <ip:port> --address <ss58> --gflops <n>
//!                       [--models <m1,m2>] [--capacity <n>] [--active <n>]
//!                       [--ollama http://127.0.0.1:11434]
//!                       [--capabilities <LLMInference,ImageGeneration,…>]
//!                       [--endpoint <chain rpc>] [--node-endpoint ws://127.0.0.1:9944]
//!                       [--public-addr <ip:port>]
//! Env: LISTEN, ADDRESS, GFLOPS, MODELS, CAPACITY, ACTIVE, GPN_OLLAMA, CAPABILITIES,
//!      GPN_ENDPOINT, GPN_PUBLIC_ADDR

use gpn_agent::chain::signer::Sr25519Signer;
use gpn_agent::disk::{disk_space, LOW_DISK_PERCENT};
use gpn_agent::gpu::{detect_gpu_capability, detect_vram_mb};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use tiny_http::{Header, Method, Response, Server};

fn opt(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

/// How long a model-inventory answer is reused. The access point polls
/// `/status` every ~5 s, so an uncached live probe here meant one blocking
/// `ollama /api/tags` GET every 5 s forever (~12 req/min of pure noise) — the
/// same class as item #48 in `gpn_llm_provider`. Short enough that a freshly
/// pulled model still appears almost immediately.
const MODELS_TTL: Duration = Duration::from_secs(10);

/// How long a peer-id snapshot is reused.
///
/// This is deliberately SHORT. The peer id is the one field that must never be
/// served from a long-lived cache: a stale id makes the box look healthy while
/// being undialable (2026-10-23: box1 published the *seed node's* peer id in
/// its multiaddr for hours because the identity came from a cached/remote
/// read). `/status` is polled every ~5 s, so a 5 s TTL means an effectively
/// live read at no measurable cost to a local node RPC.
const P2P_TTL: Duration = Duration::from_secs(5);
/// A failed read is retried at this interval (the node may not be up yet).
/// Failures are never masked by an older success — see [`p2p_info`].
const P2P_RETRY_TTL: Duration = Duration::from_secs(10);

/// How long a hardware measurement (VRAM / RAM / GPU class / TFLOPS) is reused.
/// Hardware is static in practice, but re-probing keeps a box honest after a
/// hot-swap or VM migration, and — the point — means a number is never served
/// indefinitely after a measurement stops working.
const HARDWARE_TTL: Duration = Duration::from_secs(60);

/// How long a STUN result is reused. A NAT mapping can change (router reboot,
/// lease expiry); a few minutes is cheap and fresh enough.
const STUN_TTL: Duration = Duration::from_secs(300);

/// Default STUN server for the last rung of the evidence ladder.
const DEFAULT_STUN_SERVER: &str = "stun.l.google.com:19302";

/// What the directory needs to publish this provider as a dialable peer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct P2pInfo {
    peer_id: String,
    /// Dialable, public multiaddrs (already carrying `/p2p/<peer_id>`).
    multiaddrs: Vec<String>,
    /// The libp2p TCP port peers can dial (advertised even when the listen
    /// address itself is `0.0.0.0`, so the AP can combine the peer id + port
    /// with the host it already reached us on).
    p2p_port: Option<u16>,
    /// `system_localListenAddresses`, normalised to base addresses (no
    /// `/p2p/…` suffix) for diagnostics.
    listen_addrs: Vec<String>,
    /// Which rung of the evidence ladder produced `multiaddrs` ("none" when
    /// empty) — surfaced in `/status` so an operator can see WHY.
    address_source: String,
    /// SPEC 47 tier: `"backbone"` or `"leaf"`.
    reachability: String,
    /// Site-gateway role (`GPN_SITE_GATEWAY=1`).
    gateway: bool,
    /// The only published path is IPv6. An explicit marker instead of an
    /// implied "dialable by anyone": an IPv4-only peer cannot reach this box
    /// (2026-11-16 — both machines behind one router published IPv6-only and
    /// half the fleet could not dial that LAN).
    v6_only: bool,
}

/// The node's dialability state file, parsed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DialState {
    /// Evidence-backed public endpoints (no `/p2p/` yet).
    addrs: Vec<String>,
    /// `"backbone"` / `"leaf"` when the writer said so.
    reachability: Option<String>,
    gateway: bool,
    /// The peer id this verdict belongs to (`peer_id` in the record).
    ///
    /// `None` for a legacy file written before 2026-11-12, which is treated as
    /// **Unknown**: it may not decide any node's tier. A verdict that belongs
    /// to one node must never be published by another — that is exactly how
    /// the live seed came to report `leaf` with `multiaddrs: []` while holding
    /// `GPN_PUBLIC_ADDR` and an open, forwarded port.
    owner_peer_id: Option<String>,
}

impl DialState {
    /// May this record decide `self_peer_id`'s tier?
    ///
    /// Only when the record names that peer. An unkeyed legacy record is
    /// Unknown, never a borrowed verdict.
    fn trusts(&self, self_peer_id: &str) -> bool {
        self.owner_peer_id.as_deref() == Some(self_peer_id)
    }
    /// The tier to publish. Older writers have no field: infer backbone only
    /// when they also published a dialable endpoint.
    fn reachability(&self) -> &'static str {
        match self.reachability.as_deref() {
            Some("leaf") => "leaf",
            Some("backbone") => "backbone",
            _ if self.addrs.is_empty() => "leaf",
            _ => "backbone",
        }
    }
}

/// Convert a `ws(s)://` / `http(s)://` endpoint to plain HTTP for JSON-RPC and
/// issue one call. Any failure is `None` — callers treat that as "unknown".
fn rpc_call(endpoint: &str, method: &str, params: Value) -> Option<Value> {
    let http_url = endpoint
        .replace("ws://", "http://")
        .replace("wss://", "https://");
    let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()?;
    let v: Value = client
        .post(&http_url)
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    v.get("result").cloned()
}

/// Print `msg` only when it differs from the last message printed through this
/// helper. `/status` is polled every ~5 s and the identity/hardware snapshots
/// refresh on that order, so an unconditional line here would be a log storm.
fn log_change_once(msg: &str) {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    if let Ok(mut last) = LAST.lock() {
        if last.as_deref() == Some(msg) {
            return;
        }
        eprintln!("{msg}");
        *last = Some(msg.to_string());
    }
}

/// Is this RPC endpoint on the machine we are running on?
///
/// Only a loopback endpoint can be *proved* local; anything else could be
/// another box's node (the box1 defect). We do not refuse to publish for a
/// non-loopback endpoint — a containerised/remote-managed node is legitimate —
/// but we say so loudly at startup, because the peer id we publish then belongs
/// to that node, not necessarily to the host serving the multiaddr.
fn endpoint_is_loopback(endpoint: &str) -> bool {
    let rest = endpoint
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(endpoint);
    let host = rest.split('/').next().unwrap_or(rest);
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    // Strip the port; keep bracketed IPv6 intact.
    let host = if let Some(h) = host.strip_prefix('[') {
        h.split(']').next().unwrap_or(h).to_string()
    } else {
        host.rsplit_once(':')
            .map(|(h, _)| h.to_string())
            .unwrap_or_else(|| host.to_string())
    };
    matches!(
        host.as_str(),
        "127.0.0.1" | "localhost" | "::1" | "0.0.0.0" | "[::1]"
    )
}

// ─── Hardware snapshot (live, TTL-bounded) ─────────────────────────────────
//
// VRAM / RAM / GPU class / TFLOPS were read exactly once at startup and then
// republished verbatim for the life of the process. That is fine for a card
// that cannot change, but it silently froze *another machine's* numbers on a
// box whose service file was copied between hosts (2026-10-23: box1 reported
// `gflops: 188`, `mem_bw_gbps: 250.0`, `tflops: 44.0` unchanged across many
// restarts). Hardware is now re-measured at most every [`HARDWARE_TTL`], and a
// measurement that fails publishes 0 ("unknown") — never a remembered value.

/// Operator-fixed hardware values (`--vram-mb` etc.). `Some` wins over any
/// measurement; `None` means "measure it".
#[derive(Debug, Clone, Default)]
struct HardwareSpec {
    vram_mb: Option<u64>,
    ram_mb: Option<u64>,
    gpu_class: Option<String>,
    tflops: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
struct Hardware {
    vram_mb: u64,
    ram_mb: u64,
    gpu_class: String,
    tflops: f64,
}

impl Hardware {
    /// Blend the measured snapshot with the operator's overrides.
    fn with_overrides(self, spec: &HardwareSpec) -> Hardware {
        Hardware {
            vram_mb: spec.vram_mb.unwrap_or(self.vram_mb),
            ram_mb: spec.ram_mb.unwrap_or(self.ram_mb),
            gpu_class: spec.gpu_class.clone().unwrap_or(self.gpu_class),
            tflops: spec.tflops.unwrap_or(self.tflops),
        }
    }
}

/// Take a real measurement of this box. 0 / "unknown" means the probe failed —
/// deliberately not a fallback constant.
fn measure_hardware() -> Hardware {
    let (gpu_class, tflops) = detect_gpu_capability();
    Hardware {
        vram_mb: detect_vram_mb(),
        ram_mb: detect_ram_mb(),
        gpu_class,
        tflops,
    }
}

/// Cached measurement, refreshed when older than `ttl`. `measure` is injectable
/// so the TTL behaviour is testable without a GPU.
fn resolve_hardware_with(
    spec: &HardwareSpec,
    cache: &std::sync::Mutex<Option<(Instant, Hardware)>>,
    ttl: Duration,
    now: Instant,
    measure: &dyn Fn() -> Hardware,
) -> Hardware {
    let mut fresh: Option<Hardware> = None;
    if let Ok(guard) = cache.lock() {
        if let Some((at, hw)) = guard.as_ref() {
            // `now` is passed in (not `Instant::now()`) so a test can move the
            // clock; `checked_duration_since` keeps a future stamp from
            // panicking and simply forces a refresh.
            match now.checked_duration_since(*at) {
                Some(age) if age < ttl => fresh = Some(hw.clone()),
                _ => {}
            }
        }
    }
    let hw = match fresh {
        Some(hw) => hw,
        None => {
            let hw = measure();
            if let Ok(mut guard) = cache.lock() {
                *guard = Some((now, hw.clone()));
            }
            hw
        }
    };
    let resolved = hw.with_overrides(spec);
    log_unmeasured(&resolved);
    resolved
}

/// Row 351: the named GPU condition as JSON, or `null` when the card was read
/// (or no vendor tool exists). Computed fresh from the probe of record so the
/// sentence names driver vs module rather than a bare `vram: null`.
fn gpu_condition_json() -> serde_json::Value {
    match gpn_agent::gpu::last_condition() {
        Some(c) => serde_json::json!(c.sentence()),
        None => serde_json::Value::Null,
    }
}

fn hardware_cache() -> &'static std::sync::Mutex<Option<(Instant, Hardware)>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Option<(Instant, Hardware)>>> =
        std::sync::OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

fn resolve_hardware(spec: &HardwareSpec) -> Hardware {
    resolve_hardware_with(
        spec,
        hardware_cache(),
        HARDWARE_TTL,
        Instant::now(),
        &measure_hardware,
    )
}

/// Say it once per process when a hardware figure is unknown — a silent 0 looks
/// like a deliberate configuration, and the AP gates on these numbers.
fn log_unmeasured(hw: &Hardware) {
    fn note(msg: &str) {
        static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        if let Ok(mut seen) = SEEN.lock() {
            if !seen.iter().any(|s| s == msg) {
                seen.push(msg.to_string());
                eprintln!("{msg}");
            }
        }
    }
    if hw.vram_mb == 0 {
        note("[status] vram_mb=0 (unmeasurable — published as null; the VRAM model gate is off)");
    }
    if let Some(c) = gpn_agent::gpu::last_condition() {
        note(&format!("[status] {}", c.sentence()));
    }
    if hw.ram_mb == 0 {
        note("[status] ram_mb=0 (unmeasurable — published as null, no RAM floor can be met)");
    }
    if hw.tflops <= 0.0 {
        note("[status] tflops=0 (GPU capability unmeasurable — a job with min_tflops cannot be routed here)");
    }
    if hw.gpu_class == "unknown" {
        note("[status] gpu_class=unknown (no nvidia-smi/rocm-smi/lspci evidence)");
    }
}

// ─── Attested compute (queue #65) ───────────────────────────────────────────
//
// `/status.gflops` is what an access point routes on (`min_gflops`), while the
// CHAIN enforces `attested_gflops >= min_gflops` when a provider accepts a job.
// Those two numbers used to be independent: the heartbeat advertised a
// hand-typed `--gflops` (default **0**) that nothing reconciled with the
// attestation. So box1 advertised 0 GFLOPS — unroutable for any gated job —
// while the chain held a real attestation for it; and the reverse (advertising
// more than was ever attested) only shows up later as an `accept_job` rejection
// that strands the job.
//
// Resolve it from the chain instead, and never advertise more than the chain
// will accept: `min(operator, attested)` when both are known.

/// How long a chain-read attestation stays authoritative in `/status`.
const ATTEST_TTL: Duration = Duration::from_secs(60);
/// Retry sooner when the last read returned "never attested".
const ATTEST_RETRY_TTL: Duration = Duration::from_secs(30);
/// Retry fastest when the read failed outright — the node may just be starting.
const ATTEST_UNKNOWN_TTL: Duration = Duration::from_secs(5);

fn attest_cache(
) -> &'static std::sync::Mutex<Option<(gpn_agent::strict::Strict<Option<u64>>, Instant)>> {
    static C: std::sync::OnceLock<
        std::sync::Mutex<Option<(gpn_agent::strict::Strict<Option<u64>>, Instant)>>,
    > = std::sync::OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

/// ss58 or `0x`-hex → 32-byte account id.
fn account_pubkey(address: &str) -> Option<[u8; 32]> {
    use sp_core::crypto::Ss58Codec;
    let a = address.trim();
    if let Some(hexpart) = a.strip_prefix("0x") {
        let bytes = hex::decode(hexpart).ok()?;
        return bytes.as_slice().try_into().ok();
    }
    let id = sp_core::crypto::AccountId32::from_ss58check(a).ok()?;
    Some(id.into())
}

/// Storage key for `GPUAttestation::Attestations[who]`.
fn attestation_key(pubkey: &[u8; 32]) -> String {
    let mut k = Vec::with_capacity(64);
    k.extend_from_slice(&sp_core::hashing::twox_128(b"GPUAttestation"));
    k.extend_from_slice(&sp_core::hashing::twox_128(b"Attestations"));
    k.extend_from_slice(&sp_core::hashing::blake2_128(pubkey));
    k.extend_from_slice(pubkey); // `blake2_128_concat` = hash ++ key
    format!("0x{}", hex::encode(k))
}

/// `AttestationRecord` → `compute_gflops`.
///
/// Fixed-width SCALE prefix, so the offset is stable:
/// `submitted_at u32 (0..4)` · `gpu_info_hash [u8;32] (4..36)` ·
/// `challenge_response [u8;32] (36..68)` · `gpu_count u8 (68)` ·
/// `compute_gflops u64 (69..77)`.
fn decode_attested_gflops(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 77 {
        return None;
    }
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[69..77]);
    Some(u64::from_le_bytes(b))
}

/// The provider's on-chain attested GFLOPS.
///
/// Three states, not two (the #108/#110/#105 family):
///
/// * `Known(Some(g))` — the chain has an attestation record for this address.
/// * `Known(None)` — the read worked and this address has never attested.
/// * `Unknown(reason)` — the chain was not read. This used to be published as
///   "never attested", which then fell through to the hand-typed `--gflops`
///   bound — a number no chain ever confirmed, advertised to the router.
///
/// Retried before it is declared unknown: `/status` is polled every 5 s and a
/// node that is restarting is "not yet", not "never" (#105/#111).
/// Cached briefly: the chain value only changes when the provider re-attests.
fn attested_gflops(endpoint: &str, address: &str) -> gpn_agent::strict::Strict<Option<u64>> {
    use gpn_agent::strict::{retry_read_blocking, RetryPolicy, Strict};
    if let Ok(guard) = attest_cache().lock() {
        if let Some((v, at)) = guard.as_ref() {
            let ttl = match v {
                Strict::Known(Some(_)) => ATTEST_TTL,
                Strict::Known(None) => ATTEST_RETRY_TTL,
                Strict::Unknown(_) => ATTEST_UNKNOWN_TTL,
            };
            if at.elapsed() < ttl {
                return v.clone();
            }
        }
    }
    let answer = retry_read_blocking(
        "provider_status.chain_attestation",
        RetryPolicy {
            attempts: 3,
            base: Duration::from_millis(200),
            max: Duration::from_secs(1),
        },
        || {
            let pk = account_pubkey(address)
                .ok_or_else(|| format!("{address} is not a valid SS58/hex account id"))?;
            let v = rpc_call(endpoint, "state_getStorage", json!([attestation_key(&pk)]))
                .ok_or_else(|| format!("no answer from {endpoint} for state_getStorage"))?;
            // A JSON null is the chain saying "no record" — a real answer.
            let hex_str = match v.as_str() {
                Some(s) => s,
                None if v.is_null() => return Ok(None),
                None => return Err(format!("state_getStorage returned {:?}", v)),
            };
            let bytes = hex::decode(hex_str.trim_start_matches("0x"))
                .map_err(|e| format!("undecodable storage value: {e}"))?;
            decode_attested_gflops(&bytes).map(Some).ok_or_else(|| {
                format!(
                    "attestation record is {} bytes, expected >= 77",
                    bytes.len()
                )
            })
        },
    );
    if let Ok(mut guard) = attest_cache().lock() {
        *guard = Some((answer.clone(), Instant::now()));
    }
    answer
}

/// What to advertise: never more than the chain will accept, and never nothing
/// when either source knows a real number.
fn resolve_advertised_gflops(operator: u64, attested: Option<u64>) -> (u64, &'static str) {
    match (operator > 0, attested.filter(|g| *g > 0)) {
        (true, Some(a)) => (operator.min(a), "chain attestation (min with --gflops)"),
        (false, Some(a)) => (a, "chain attestation"),
        (true, None) => (operator, "--gflops (chain attestation unreadable)"),
        (false, None) => (0, "none"),
    }
}

/// Item #97: a hand-typed `--gflops` is an **upper bound**, not a measurement.
/// If it is implausible against what this box actually measured on an idle GPU
/// (more than 1.5x), it is a number in the wrong unit or for a different box —
/// advertise the measurement instead and say so. `--gflops 30000` on a 15 TFLOPS
/// card is exactly the fiction that made the AP route this box as a 30 000
/// GFLOPS machine.
///
/// When there is no local measurement, the operator value is left alone (it may
/// be a legitimate bound on a box that has not re-attested yet), but it is
/// published under its own `gflops_source`, which the AP treats as unverified.
fn clamp_operator_gflops(
    operator: u64,
    measured: Option<u64>,
    card: &str,
    source: &'static str,
) -> (u64, &'static str) {
    let Some(m) = measured.filter(|m| *m > 0) else {
        return (operator, source);
    };
    let ceiling = m.saturating_mul(3) / 2;
    if operator > ceiling && notice_once(&format!("operator-implausible:{operator}:{m}")) {
        eprintln!(
            "[status] ⚠ --gflops {operator} is implausible for {card}: this box measured {m} GFLOPS \
             on an idle GPU with the {unit} method (ceiling {ceiling} = 1.5x). Advertising the \
             measurement instead. A hand-typed number in the right ballpark is 800-1000 for this \
             class of card, not 30000.",
            unit = gpn_agent::compute_unit::UNIT_NAME
        );
        return (m, "local idle measurement (--gflops implausible)");
    }
    (operator, source)
}

/// Item #99: emit a `<state>` notice **once per distinct state**, not once per
/// `/status` request.
///
/// The access point polls `/status` every ~3 s. The #97 sanity checks warned
/// from inside the *value resolver*, so this box wrote one identical line (two,
/// while the resolver was called twice per request) on every poll: measured
/// **1 808 lines an hour — 100 % of the unit's journal** — which buried every
/// other message the heartbeat emits and grew the journal without bound (#42's
/// class, one layer up). The condition is a **state** (a legacy chain record
/// that disagrees with this box's own measurement), so it belongs on the
/// transition: log when it appears, and again only when the state changes (a
/// fresh attestation accepted, a new measurement, a different operator bound).
///
/// The key carries the values, so a change re-logs; an unchanged poll logs
/// nothing. Same shape as `vram_filter_logged`'s `SEEN` book in this file.
static NOTICE_SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Pure: may `key` be announced given what has already been announced?
fn notice_is_new(seen: &[String], key: &str) -> bool {
    !seen.iter().any(|s| s == key)
}

/// Announce `key` at most once. Returns `true` when the caller should log.
fn notice_once(key: &str) -> bool {
    match NOTICE_SEEN.lock() {
        Ok(mut seen) => {
            if !notice_is_new(&seen, key) {
                return false;
            }
            seen.push(key.to_string());
            // A box that re-attests repeatedly must not grow the book without
            // bound; keep the last 32 distinct states.
            if seen.len() > 32 {
                seen.remove(0);
            }
            true
        }
        // A poisoned book must never suppress a warning silently for the rest
        // of the process: log this one and keep going.
        Err(_) => true,
    }
}

/// The advertised value, with the operator bound **and the chain record**
/// sanity-checked against this box's own idle measurement (item #97).
///
/// A chain record that is implausible for this card (this host: `30000` on a
/// 15.1 TFLOPS card) is a pre-units-fix artefact. Republishing it is what made
/// the AP route a 4060 as a 30 000 GFLOPS machine, so the heartbeat advertises
/// the **measurement** instead and says why. The value is deliberately not
/// labelled `attested-idle`: it has not been accepted on chain yet, so the AP
/// keeps treating it as unverified.
fn advertised_gflops(
    operator: u64,
    attested: gpn_agent::strict::Strict<Option<u64>>,
) -> (u64, &'static str) {
    use gpn_agent::strict::Strict;
    let measured = gpn_agent::attest_idle::read_state().map(|s| s.measured_gflops);
    let (op, _src) = clamp_operator_gflops(operator, measured, "this box", "operator bound");
    let attested: Option<u64> = match attested {
        Strict::Known(a) => a,
        // A failed chain read is NOT "never attested". Publishing the typed
        // `--gflops` here is what let a box advertise a number the chain never
        // accepted; publishing 0 makes the access point route no gated job to
        // it, which is the honest state while the chain cannot be read.
        Strict::Unknown(reason) => {
            log_change_once(&format!(
                "[status] ⚠ chain attestation UNKNOWN ({reason}) — advertising gflops=0 \
                 (no typed bound, no stale record) until the chain answers"
            ));
            return (0, "unreadable (chain attestation not read)");
        }
    };
    let attested_was = attested;
    let (attested, implausible) = clamp_chain_record(attested, measured);
    if implausible
        && notice_once(&format!(
            "chain-implausible:{}:{}",
            attested_was.unwrap_or(0),
            measured.unwrap_or(0)
        ))
    {
        eprintln!(
            "[status] ⚠ on-chain attestation disagrees with this box's idle measurement — the \
             record is a legacy/contended artefact. Advertising the measurement; the AP will not \
             route gated jobs here until a fresh attestation is accepted."
        );
    }
    if attested.is_none() && op == 0 {
        if let Some(m) = measured.filter(|m| *m > 0) {
            return (
                m,
                "local idle measurement (chain record implausible or absent)",
            );
        }
    }
    resolve_advertised_gflops(op, attested)
}

/// Drop a chain record that is more than 1.5x this box's own idle measurement:
/// a value no measurement of this card could produce (this host: 30 000 for a
/// 825 GFLOPS reading). Returns `(record, dropped)`.
fn clamp_chain_record(attested: Option<u64>, measured: Option<u64>) -> (Option<u64>, bool) {
    match (attested.filter(|a| *a > 0), measured.filter(|m| *m > 0)) {
        (Some(a), Some(m)) if a > m.saturating_mul(3) / 2 => (None, true),
        (a, _) => (a, false),
    }
}

/// `compute_gflops` unit banner. Printed at boot so an operator (and the deploy
/// script's `--expect-marker`) can see which unit this build speaks.
fn print_compute_unit() {
    // Plain literals (no format args) so `strings`/the deploy marker finds them.
    println!("[status] gflops-unit-v97-status: gflops_source is earned, not typed");
    println!("[status] {}", gpn_agent::compute_unit::describe());
    println!(
        "[status] eligibility floor {} — {}",
        gpn_agent::compute_unit::MIN_ELIGIBLE_GFLOPS,
        gpn_agent::compute_unit::floor_derivation()
    );
}

/// #201: this binary's release version and commit, as published in `/status`
/// (and therefore carried into the AP's directory by the poll/push lanes).
/// `version` is always present — it is `CARGO_PKG_VERSION`, which cannot be
/// unknown. `git_sha` is `null` when the build could not tell (a crate built
/// outside a git work tree): unknown is published as unknown, never as a
/// fabricated string.
fn attach_build(body: &mut Value) {
    body["version"] = json!(gpn_agent::firstrun::build_version());
    body["git_sha"] = match gpn_agent::firstrun::git_sha_opt() {
        Some(sha) => json!(sha),
        None => Value::Null,
    };
}

#[cfg(test)]
mod build_field_tests {
    use super::*;

    /// #201: the number a stranger's box is judged by must be on the wire, and
    /// `git_sha` must be a string or an explicit `null` — never the literal
    /// `"unknown"` dressed up as a commit.
    #[test]
    fn status_publishes_this_build() {
        let mut body = json!({"address": "5X"});
        attach_build(&mut body);
        let version = body["version"].as_str().expect("version must be a string");
        assert!(!version.is_empty() && version != "unknown", "{body}");
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        match &body["git_sha"] {
            Value::String(sha) => {
                assert!(!sha.is_empty() && sha != "unknown", "{body}");
                assert!(sha.len() <= 64, "{body}");
            }
            Value::Null => {}
            other => panic!("git_sha must be a string or null, got {other}"),
        }
    }
}

/// Item #93: attach the *conditions* of the last attestation measurement, so an
/// operator can tell a number this box measured on an idle GPU from a stale or
/// contention-contaminated one. Adds nothing when no state file exists (a fresh
/// box, or one that never attested).
///
/// Fields: `gflops_source` becomes `"attested-idle"` when the advertised value
/// is this box's idle measurement and either we submitted it or the chain record
/// agrees with it (#143); `gflops_samples` /
/// `gflops_spread_pct` / `gflops_measured_at` / `gflops_conditions` describe the
/// measurement; `gflops_stale_warning` names a record that disagrees with it.
fn attach_attest_conditions(
    body: &mut Value,
    advertised: u64,
    chain: Option<u64>,
    source: &'static str,
) {
    let state = gpn_agent::attest_idle::read_state();
    let (idle_source, warning) =
        gpn_agent::attest_idle::status_gflops_source(advertised, chain, state.as_ref());
    body["gflops_source"] = json!(if idle_source.is_empty() {
        source
    } else {
        idle_source
    });
    if let Some(st) = state {
        body["gflops_measured"] = json!(st.measured_gflops);
        body["gflops_samples"] = json!(st.samples);
        body["gflops_spread_pct"] = json!((st.spread_pct * 10.0).round() / 10.0);
        body["gflops_conditions"] = json!(st.conditions);
        body["gflops_measured_at"] = json!(st.at_unix);
        body["gflops_util_percent"] = json!(st.util_percent);
        if let Some(w) = warning {
            body["gflops_stale_warning"] = json!(w);
        }
    }
}

/// Accept only a plausible libp2p peer id (base58-ish, ed25519 `12D3Koo…` or
/// legacy multihash `Qm…`). Anything else is dropped rather than relayed.
fn normalize_peer_id(raw: &str) -> Option<String> {
    let s = raw.trim();
    if !(40..=64).contains(&s.len()) {
        return None;
    }
    if !s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if s.starts_with("12D3Koo") || s.starts_with("Qm") {
        Some(s.to_string())
    } else {
        None
    }
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                // 100.64.0.0/10 carrier-grade NAT is not globally routable.
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1])))
        }
        std::net::IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // Global unicast is 2000::/3 only. Reject link-local, ULA,
            // loopback/unspecified, multicast, IPv4-mapped, and documentation
            // (2001:db8::/32) exactly like the node's dialability gate.
            (first & 0xe000) == 0x2000
                && !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.to_ipv4_mapped().is_some()
                    || (v6.segments()[0] == 0x2001 && v6.segments()[1] == 0x0db8))
        }
    }
}

/// `/ip4/1.2.3.4/tcp/30333` | `/dns4/node.example/tcp/30333` |
/// `/ip4/1.2.3.4/tcp/30333/ws` | `1.2.3.4:30333` → a base multiaddr (no peer
/// id). Returns `None` for anything that is not a single host + TCP port
/// (optionally followed by the `/ws` or `/wss` transport).
///
/// The transport is part of the address, not decoration: a node listening with
/// websocket framing does not answer a raw Noise prologue, so `/tcp/<port>`
/// alone describes a socket that accepts then goes silent (2026-11-13).
fn base_multiaddr(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('/') {
        // expected /<proto>/<host>/tcp/<port>[/ws|/wss]
        let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty()).collect();
        if !(parts.len() == 4 || parts.len() == 5) || parts[2] != "tcp" {
            return None;
        }
        if !matches!(parts[0], "ip4" | "ip6" | "dns" | "dns4" | "dns6") {
            return None;
        }
        let port: u32 = parts[3].parse().ok()?;
        if !(1..=65535).contains(&port) {
            return None;
        }
        let transport = match parts.get(4).copied() {
            None => "",
            Some("ws") => "/ws",
            Some("wss") => "/wss",
            Some(_) => return None,
        };
        let host = if matches!(parts[0], "dns" | "dns4" | "dns6") {
            parts[1].to_lowercase()
        } else {
            parts[1].to_string()
        };
        return Some(format!("/{}/{host}/tcp/{port}{transport}", parts[0]));
    }
    // bare `host:port` (optionally with a scheme — stripped off)
    let text = s.rsplit_once("://").map(|(_, rest)| rest).unwrap_or(s);
    let authority = text.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        (h, tail.strip_prefix(':')?)
    } else {
        host_port.rsplit_once(':')?
    };
    let port: u32 = port.parse().ok()?;
    if host.is_empty() || !(1..=65535).contains(&port) {
        return None;
    }
    let kind = if host.parse::<std::net::Ipv4Addr>().is_ok() {
        "ip4"
    } else if host.parse::<std::net::Ipv6Addr>().is_ok() {
        "ip6"
    } else {
        "dns4"
    };
    Some(format!("/{kind}/{}/tcp/{port}", host.to_lowercase()))
}

/// The transport a base address names beyond TCP, if any (`/ws`, `/wss`).
fn transport_of(base: &str) -> Option<&'static str> {
    match base.rsplit('/').next()? {
        "ws" => Some("/ws"),
        "wss" => Some("/wss"),
        _ => None,
    }
}

/// Append `transport` to a base that does not already name one.
fn with_transport(base: &str, transport: Option<&str>) -> String {
    match (transport_of(base), transport) {
        (None, Some(t)) => format!("{base}{t}"),
        _ => base.to_string(),
    }
}

/// The transport the node actually listens on, derived from its own
/// `system_localListenAddresses` — never assumed. `None` means either the node
/// reported nothing or it listens on raw TCP, in which case a base address is
/// published as-is (a validator-mode node listens on raw TCP by design:
/// polkadot-sdk `network_params.rs` picks `/tcp` for validator/dev and `/ws`
/// otherwise).
fn listen_transport(listen: &[String]) -> Option<&'static str> {
    listen.iter().find_map(|ma| transport_of(ma))
}

fn port_of(multiaddr: &str) -> Option<u16> {
    let (_, rest) = multiaddr.split_once("/tcp/")?;
    let port: u32 = rest.split('/').next()?.parse().ok()?;
    if (1..=65535).contains(&port) {
        Some(port as u16)
    } else {
        None
    }
}

/// Normalise one `system_localListenAddresses` entry to a base address, dropping
/// any `/p2p/<peer-id>` suffix the node already appended (litep2p does, and
/// some builds emit it **twice**). Keeps the transport (`/ws`, `/wss`) — see
/// [`base_multiaddr`]. Returns `None` for an address we cannot express as
/// `<proto>/<host>/tcp/<port>[/ws]` (e.g. WebRTC).
fn base_of_listen_addr(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Everything from the first `/p2p/` on is identity, not transport.
    let head = s.split("/p2p/").next().unwrap_or(s);
    base_multiaddr(head)
}

/// True when the address carries the doubled `/p2p/<id>/p2p/<id>` suffix that
/// upstream litep2p emits. Used only to log the upstream bug once.
fn has_doubled_p2p(raw: &str) -> bool {
    raw.matches("/p2p/").count() > 1
}

/// Which rung of the evidence ladder produced the published endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrSource {
    /// `GPN_PUBLIC_ADDR` / `--public-addr`.
    Configured,
    /// The node's dialability state file (inbound peer / port mapping).
    NodeEvidence,
    /// A listen address bound directly to a public IP (the VPS case).
    PublicListen,
    /// A STUN binding on the listen port (port-preserving NAT).
    Stun,
    /// Nothing dialable — publish `[]`.
    None,
}

impl AddrSource {
    fn label(self) -> &'static str {
        match self {
            AddrSource::Configured => "GPN_PUBLIC_ADDR",
            AddrSource::NodeEvidence => "node-dialability-state",
            AddrSource::PublicListen => "public-listen-address",
            AddrSource::Stun => "stun-mapped-address",
            AddrSource::None => "none",
        }
    }
}

/// A validated public base address + where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PublicBase {
    base: String,
    source: AddrSource,
}

/// Reject a base whose host is not globally routable. `/dns*` names are
/// accepted as-is (we cannot classify a name without resolving it, and the
/// gate on the node side already checked it).
fn base_is_dialable(base: &str) -> bool {
    let parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    match parts.first().copied() {
        Some("ip4") | Some("ip6") => match parts.get(1).and_then(|h| h.parse().ok()) {
            Some(ip) => is_public_ip(ip),
            None => false,
        },
        Some("dns") | Some("dns4") | Some("dns6") => true,
        _ => false,
    }
}

/// Pick the public base address from the evidence ladder.
///
/// Pure so it is unit-testable: the caller supplies the node's state-file
/// endpoint and the STUN result (both `None` when unavailable). `notes`
/// accumulates one human-readable line per rung that was considered and
/// rejected, so the operator sees why nothing was published.
fn choose_public_base(
    configured: Option<&str>,
    listen_addrs: &[String],
    node_evidence: Option<&str>,
    stun: impl FnOnce() -> Option<String>,
    notes: &mut Vec<String>,
) -> Option<PublicBase> {
    // 1. Operator-configured address.
    if let Some(raw) = configured {
        match base_multiaddr(raw) {
            Some(base) if base_is_dialable(&base) => {
                return Some(PublicBase {
                    base,
                    source: AddrSource::Configured,
                })
            }
            _ => notes.push(format!(
                "GPN_PUBLIC_ADDR {raw:?} is not a public <proto>/<host>/tcp/<port> address — ignoring it"
            )),
        }
    } else {
        notes.push("GPN_PUBLIC_ADDR unset (no operator-declared endpoint)".into());
    }

    // 2. The node's own dialability verdict (inbound peer observed, or a
    //    UPnP-IGD/NAT-PMP mapping the router confirmed).
    if let Some(raw) = node_evidence {
        match base_multiaddr(raw) {
            Some(base) if base_is_dialable(&base) => {
                return Some(PublicBase {
                    base,
                    source: AddrSource::NodeEvidence,
                })
            }
            _ => notes.push(format!(
                "node dialability state {raw:?} is not a public address — ignoring it"
            )),
        }
    } else {
        notes.push(
            "no node dialability state (node never observed an inbound peer or mapped a port)"
                .into(),
        );
    }

    // 3. A listen address on a public IP. RFC 6724 sorts IPv6 first, so a
    //    dual-stack box would otherwise publish the address half its peers
    //    cannot use: IPv4 wins when both are available.
    let mut saw_private = Vec::new();
    let mut v6_public: Option<String> = None;
    for ma in listen_addrs {
        let Some(base) = base_of_listen_addr(ma) else {
            notes.push(format!("listen address {ma:?} is not a dialable TCP base"));
            continue;
        };
        if base_is_dialable(&base) {
            if base.starts_with("/ip6/") {
                v6_public.get_or_insert(base);
                continue;
            }
            return Some(PublicBase {
                base,
                source: AddrSource::PublicListen,
            });
        }
        saw_private.push(base);
    }
    if let Some(base) = v6_public {
        return Some(PublicBase {
            base,
            source: AddrSource::PublicListen,
        });
    }
    if !saw_private.is_empty() {
        notes.push(format!(
            "node listens only on non-routable addresses ({}); set GPN_PUBLIC_ADDR to the forward",
            saw_private.join(", ")
        ));
    }

    // 4. STUN mapping on the listen port — probed **lazily**, only now that
    //    every cheaper rung has failed. Asked eagerly it cost a network round
    //    trip on every refresh and told healthy, TCP-dialable nodes to publish
    //    a UDP-derived port.
    if let Some(raw) = stun() {
        match base_multiaddr(&raw) {
            Some(base) if base_is_dialable(&base) => {
                return Some(PublicBase {
                    base,
                    source: AddrSource::Stun,
                })
            }
            _ => notes.push(format!(
                "STUN mapping {raw:?} is not usable (private/port-rewritten)"
            )),
        }
    } else {
        notes.push("STUN probing unavailable or not port-preserving".into());
    }

    None
}

/// Build the published peer information. `public_addr` is authoritative when
/// configured (a NATed box listening on `0.0.0.0` cannot infer its own public
/// IP); otherwise the evidence ladder in [`choose_public_base`] decides.
/// Convenience wrapper used by tests: [`build_p2p_info_with`] with no extra
/// evidence rungs.
#[cfg(test)]
fn build_p2p_info(
    peer_id: String,
    public_addr: Option<&str>,
    listen_addrs: Vec<String>,
) -> P2pInfo {
    build_p2p_info_with(peer_id, public_addr, listen_addrs, &[], &|| None)
}

/// [`build_p2p_info`] with the extra evidence rungs (node state file + STUN).
///
/// `node_evidence` is the node's published endpoint list: the first entry is
/// the IPv4/base address used by the ladder, and any additional entry (the
/// IPv6 address) is published **in addition** when it validates.
fn build_p2p_info_with(
    peer_id: String,
    public_addr: Option<&str>,
    listen_addrs: Vec<String>,
    node_evidence: &[String],
    stun: &dyn Fn() -> Option<String>,
) -> P2pInfo {
    // Normalise BEFORE anything is published: the node may hand us
    // `/…/tcp/30333/p2p/<id>` (or even `/p2p/<id>/p2p/<id>`). Re-emitting that
    // verbatim is what made every access point reject our addresses.
    let mut clean_listen: Vec<String> = Vec::new();
    let mut doubled = false;
    for ma in &listen_addrs {
        let norm = base_of_listen_addr(ma).unwrap_or_else(|| {
            // Keep an unparseable listener for diagnostics, minus identity.
            ma.split("/p2p/").next().unwrap_or(ma).trim().to_string()
        });
        if has_doubled_p2p(ma) {
            doubled = true;
        }
        if !norm.is_empty() && !clean_listen.contains(&norm) {
            clean_listen.push(norm);
        }
    }
    if doubled {
        // /status is polled every ~5 s and the identity snapshot is refreshed
        // that often, so this must not repeat verbatim forever.
        log_change_once(
            "[p2p] node RPC reported a doubled /p2p/<id>/p2p/<id> listen address (upstream \
             litep2p bug) — normalised before publication",
        );
    }

    // IPv4 first. A node with a working IPv4 forward must publish the IPv4
    // form: IPv6 is an additional path, never the only one implied dialable.
    // The node's state file lists whichever endpoint it saw first, which on a
    // dual-stack host was the IPv6 one.
    let ordered_evidence: Vec<String> = {
        let is_v6 = |ma: &String| ma.trim_start().starts_with("/ip6/");
        let mut v: Vec<String> = node_evidence
            .iter()
            .filter(|m| !is_v6(m))
            .cloned()
            .collect();
        v.extend(node_evidence.iter().filter(|m| is_v6(m)).cloned());
        v
    };
    let node_evidence: &[String] = &ordered_evidence;

    let mut notes: Vec<String> = Vec::new();
    let chosen = choose_public_base(
        public_addr,
        &clean_listen,
        node_evidence.first().map(String::as_str),
        stun,
        &mut notes,
    );
    let (mut bases, source) = match &chosen {
        Some(p) => (vec![p.base.clone()], p.source),
        None => (Vec::new(), AddrSource::None),
    };
    // Dual-stack: a validated second (IPv6) node-evidence base is published in
    // addition to the primary one. Never instead of it, and never unvalidated.
    if !bases.is_empty() {
        for extra in node_evidence.iter().skip(1) {
            if let Some(base) = base_multiaddr(extra) {
                if base_is_dialable(&base) && !bases.contains(&base) {
                    bases.push(base);
                }
            } else {
                notes.push(format!(
                    "node dialability state {extra:?} is not a public address — ignoring it"
                ));
            }
        }
    }

    // The published address must name the transport this node actually listens
    // on. A node bound to `/ip4/…/tcp/<port>/ws` never answers a raw Noise
    // prologue, so a dialer handed the `/tcp/<port>` form connects, sends ~62
    // bytes and waits forever — the 2026-11-13 "second box off the network"
    // symptom. Derived from the listen addresses, so a validator-mode node that
    // listens on raw TCP keeps publishing raw TCP.
    let node_transport = listen_transport(&clean_listen);
    let mut multiaddrs: Vec<String> = bases
        .into_iter()
        .map(|b| format!("{}/p2p/{peer_id}", with_transport(&b, node_transport)))
        .collect();
    // Fail closed on identity/address disagreement. Normally a no-op (we append
    // `peer_id` ourselves), but it also covers an operator-supplied base that
    // already carries somebody else's `/p2p/<id>`: the AP's sanitizer drops
    // those, and publishing them would be a lie either way.
    let suffix = format!("/p2p/{peer_id}");
    let before = multiaddrs.len();
    multiaddrs.retain(|ma| ma.ends_with(&suffix) && ma.matches("/p2p/").count() == 1);
    if multiaddrs.len() != before {
        eprintln!(
            "[p2p] dropped {} address(es) whose /p2p/ identity was not {peer_id}",
            before - multiaddrs.len()
        );
    }
    multiaddrs.sort();
    multiaddrs.dedup();

    let p2p_port = multiaddrs
        .first()
        .and_then(|m| port_of(m))
        .or_else(|| clean_listen.iter().find_map(|m| port_of(m)));

    // Explain an empty publication once per change — an operator seeing
    // `multiaddrs: []` in the directory must not have to guess.
    if multiaddrs.is_empty() {
        // Deduped: the reason only changes when the ladder's inputs do.
        let mut msg = format!(
            "[p2p] publishing NO public address for peer {peer_id} — peers cannot dial this box:"
        );
        for n in &notes {
            msg.push_str("\n[p2p]   - ");
            msg.push_str(n);
        }
        msg.push_str(
            "\n[p2p]   fix: set GPN_PUBLIC_ADDR=/ip4/<wan-ip>/tcp/<port> (or enable UPnP) and restart \
             the heartbeat",
        );
        log_change_once(&msg);
    }

    // Default inference; [`p2p_info`] overwrites this from the node's
    // dialability state file when a tier was published there.
    let reachability = if peer_has_dialable(&multiaddrs) {
        "backbone".to_string()
    } else {
        "leaf".to_string()
    };
    let v6_only = !multiaddrs.is_empty()
        && multiaddrs
            .iter()
            .all(|ma| ma.trim_start().starts_with("/ip6/"));
    if v6_only {
        log_change_once(&format!(
            "[p2p] publishing ONLY IPv6 for peer {peer_id} — an IPv4-only peer cannot dial this \
             box. Set GPN_PUBLIC_ADDR=/ip4/<wan-ip>/tcp/<port> to publish the forward."
        ));
    }
    P2pInfo {
        peer_id,
        multiaddrs,
        p2p_port,
        listen_addrs: clean_listen,
        address_source: source.label().to_string(),
        reachability,
        gateway: false,
        v6_only,
    }
}

fn peer_has_dialable(multiaddrs: &[String]) -> bool {
    !multiaddrs.is_empty()
}

impl P2pInfo {
    /// Apply the node's declared tier — **only if the record names this node**.
    ///
    /// A record that does not carry our peer id is Unknown: it is ignored
    /// entirely (no tier, no address, no gateway flag), and the caller's own
    /// evidence ladder stands. A leaf publishes NO dialable address, even if
    /// the evidence ladder found one (the gate may have demoted after this
    /// snapshot was built).
    fn apply_dial(&mut self, dial: &DialState, self_peer_id: &str) {
        if !dial.trusts(self_peer_id) {
            // Unknown — never a borrowed verdict. Say so once per change so an
            // operator can see why the file was not used.
            let why = match dial.owner_peer_id.as_deref() {
                Some(owner) => format!(
                    "[p2p] ignoring dialability state written by peer {owner} — it is not this \
                     node ({self_peer_id}); re-measuring from the node's own evidence"
                ),
                None => "[p2p] ignoring UNKEYED dialability state (no peer_id) — re-measuring \
                         from the node's own evidence"
                    .to_string(),
            };
            log_change_once(&why);
            return;
        }
        self.reachability = dial.reachability().to_string();
        self.gateway = dial.gateway;
        if self.reachability == "leaf" {
            self.multiaddrs.clear();
            self.p2p_port = None;
        }
    }
}

/// RPC-agnostic core of the identity read — injectable so tests can mock the
/// node without a socket.
fn p2p_info_from_rpc(
    rpc: &dyn Fn(&str) -> Option<Value>,
    public_addr: Option<&str>,
) -> Option<P2pInfo> {
    p2p_info_from_rpc_evidence(rpc, public_addr, &[], &|| None)
}

fn p2p_info_from_rpc_evidence(
    rpc: &dyn Fn(&str) -> Option<Value>,
    public_addr: Option<&str>,
    node_evidence: &[String],
    stun: &dyn Fn() -> Option<String>,
) -> Option<P2pInfo> {
    let peer_id = rpc("system_localPeerId").and_then(|v| v.as_str().map(normalize_peer_id))??;
    let listen_addrs = rpc("system_localListenAddresses")
        .and_then(|v| {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
        })
        .unwrap_or_default();
    Some(build_p2p_info_with(
        peer_id,
        public_addr,
        listen_addrs,
        node_evidence,
        stun,
    ))
}

/// Attach the peer-id fields to a `/status` body.
///
/// With no live identity the fields are published **empty** (`null` / `[]`),
/// not omitted and above all not stale. `null` is unambiguous: "I have no peer
/// identity right now", which a consumer can act on (skip this provider); an
/// omitted key is indistinguishable from an old heartbeat that never had the
/// feature, and a cached id is the bug this replaced.
/// Classify a stored referral value for publication: a `GPN…` code is checked
/// and published in canonical display form, anything else must pass the legacy
/// 4–32 char rule. An unusable value is dropped with a warning — the heartbeat
/// must never fail because of it.
pub fn publishable_referral(raw: &str) -> Result<String, String> {
    match gpn_agent::referral::parse_code(raw) {
        Ok(compact) => Ok(gpn_agent::referral::display_form(&compact)),
        Err(gpn_agent::referral::CodeError::NotDerived) => {
            gpn_agent::referral::validate(raw).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Attach the referral code (and the referrer's address, when known) to a
/// `/status` body — **only when one is set**.
///
/// `ref_address` is what makes the code checkable on the AP side: the AP
/// recomputes the code from it and records `invalid_for_address` when it does
/// not match. It is the REFERRER's address, so it is published only when the
/// install supplied one.
fn attach_referral(body: &mut Value, code: Option<&str>, ref_address: Option<&str>) {
    if let Some(c) = code.map(str::trim).filter(|c| !c.is_empty()) {
        body["ref"] = json!(c);
    }
    if let Some(a) = ref_address.map(str::trim).filter(|a| !a.is_empty()) {
        body["ref_address"] = json!(a);
    }
}

/// #W49: the push thread → `/status` handoff. `None` = the last push landed.
type PushState = std::sync::Arc<std::sync::Mutex<Option<PushBlocked>>>;

/// #W49: why the signed push lane is not landing right now.
///
/// Written by the push thread, read by `/status`. Without it a provider whose
/// heartbeats the access point rejects looks exactly like a provider that is
/// simply broken (and exactly like one that is healthy, on every aggregate
/// check that reads the AP's side): the failure only ever appeared as a
/// rate-limited line in **this** process's journal, which nobody watches.
#[derive(Clone, Debug, PartialEq)]
struct PushBlocked {
    /// Short machine-readable slug (`ap-rejected-unregistered`, …).
    reason: String,
    /// The raw error, for the operator.
    detail: String,
    /// When the loop will try again (unix secs). `0` = no retry (disabled).
    retry_at: u64,
    /// The action the AP's own refusal body named, when it named one (row 451).
    action: Option<String>,
}

/// Map a push error string onto a reason slug.
///
/// The AP's status code is the most useful thing we know, so it decides the
/// slug first: `403` is the "you are not a registered provider" answer, `503`
/// is the resolver's cache-miss, `429` is the AP's own rate limiter — three
/// very different operator actions, all of which used to log as the same
/// generic `push failed`.
/// Row 446: build + emit the `heartbeat-refused` connect-report. Queued at
/// `<base>/connect-report.json` first; an `Err` means "queued, AP did not
/// answer" — the operator can still read the file.
/// Row 446: which base dir the heartbeat-refused report belongs in.
/// `GPN_BASE_PATH` (what the supervisor passes its children, row 440) wins,
/// then `GPN_NODE_DATA` (the fleet lane's export), then the default — the
/// same precedence the node's own base-path resolution uses.
fn connect_report_base_dir(
    base_path: Option<String>,
    node_data: Option<String>,
) -> std::path::PathBuf {
    let chosen = base_path
        .filter(|s| !s.trim().is_empty())
        .or_else(|| node_data.filter(|s| !s.trim().is_empty()));
    match chosen {
        Some(s) => std::path::PathBuf::from(s),
        None => gpn_agent::firstrun::default_base_path(),
    }
}

fn emit_heartbeat_refused_report(
    client: &reqwest::blocking::Client,
    ap: &str,
    addr: &str,
    detail: &str,
    started_at: u64,
) -> Result<(), String> {
    let base = connect_report_base_dir(
        std::env::var("GPN_BASE_PATH").ok(),
        std::env::var("GPN_NODE_DATA").ok(),
    );
    let path = gpn_agent::connect_report::path_for(&base);
    let log_path = std::env::var("GPN_NODE_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| base.join("node.log"));
    let input = gpn_agent::connect_report::ReportInput {
        node_version: gpn_agent::firstrun::build_version().to_string(),
        git_sha: gpn_agent::firstrun::git_sha_opt().map(str::to_string),
        peer_id: None,
        account: addr.to_string(),
        base_path: base.display().to_string(),
        pruning_mode: "unknown".to_string(),
        peers_seen: 0,
        last_peer_errors: vec![detail.to_string()],
        last_connect_attempts: vec![format!(
            "POST {}/provider/heartbeat",
            ap.trim_end_matches('/')
        )],
        disk_free_gb: None,
        uptime_secs: now_secs().saturating_sub(started_at),
        log_tail: gpn_agent::connect_report::read_log_tail(
            &log_path,
            gpn_agent::connect_report::LOG_TAIL_LINES,
        ),
    };
    let report =
        gpn_agent::connect_report::build_report(now_secs(), "heartbeat-refused", &input, &[]);
    let url = gpn_agent::connect_report::url_for(ap);
    gpn_agent::connect_report::emit(client, &url, &path, &report)
}

/// Row 451: pull the AP's refusal body apart — `(reason, action)` as the AP
/// itself named them. The body rides the push error string after
/// `AP returned <code>: `, because that is what both the journal line and
/// `/status`'s `blocked_detail` carry.
fn ap_refusal_fields(err: &str) -> (Option<String>, Option<String>) {
    let Some(json_str) = err
        .split_once("AP returned ")
        .and_then(|(_, t)| t.split_once(": "))
        .map(|(_, j)| j)
    else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str.trim()) else {
        return (None, None);
    };
    let s = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string)
    };
    (s("reason").or_else(|| s("error")), s("action"))
}

fn classify_push_failure(err: &str) -> &'static str {
    if let Some(code) = err.rsplit("AP returned ").next().and_then(|t| {
        t.split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|d| d.parse::<u16>().ok())
    }) {
        return match code {
            401 | 403 => "ap-rejected-unregistered",
            404 => "ap-endpoint-missing",
            429 => "ap-rate-limited",
            503 => "ap-lookup-pending",
            500..=599 => "ap-server-error",
            _ => "ap-rejected",
        };
    }
    if err.contains("no local libp2p identity") {
        "node-rpc-unreachable"
    } else if err.contains("does not belong to the signer key") {
        "address-signer-mismatch"
    } else if err.contains("invalid JSON") {
        "ap-rejected-invalid-json"
    } else {
        "ap-unreachable"
    }
}

/// Render the operator-facing string: `ap-rejected-unregistered (retry in 4m)`.
fn blocked_reason_text(b: &PushBlocked, now: u64) -> String {
    // Row 451: an AP that refuses the heartbeat because the account is not a
    // registered provider must read as exactly that on the dashboard — not as
    // a bare slug the operator cannot act on.
    let base = if b.reason == "ap-rejected-unregistered" {
        format!("not registered — {}", b.reason)
    } else {
        b.reason.clone()
    };
    if b.retry_at == 0 {
        return base;
    }
    let secs = b.retry_at.saturating_sub(now);
    let mins = secs.div_ceil(60).max(1);
    format!("{base} (retry in {mins}m)")
}

/// Attach `blocked_reason` (+ the raw detail) to a `/status` body.
///
/// Omitted entirely when the push lane is healthy, so a working provider's
/// `/status` stays byte-identical — the same rule `attach_referral` follows.
fn attach_blocked_reason(body: &mut Value, blocked: Option<&PushBlocked>, now: u64) {
    if let Some(b) = blocked {
        body["blocked_reason"] = json!(blocked_reason_text(b, now));
        body["blocked_detail"] = json!(b.detail);
        body["blocked_retry_at"] = json!(b.retry_at);
        if let Some(a) = &b.action {
            body["blocked_action"] = json!(a);
        }
    }
}

// ── #203: the updater's retry state, on `/status` ────────────────────────

/// Directory the updater keeps `update-attempts.json` in.
///
/// Row 348: same resolver as the writer and the supervisor, so `/status` cannot
/// report retry state from a directory the updater never writes. Reported only
/// when the ledger is actually there — never a guessed path.
fn update_state_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok();
    let mut env = gpn_agent::update::LayoutEnv::default();
    let mut input = gpn_agent::update::UpdateLayoutInput {
        exe: exe.as_deref(),
        ..Default::default()
    };
    gpn_agent::update::update_layout_from_env(&mut input, &mut env);
    let layout = gpn_agent::update::update_dir_for(&input);
    layout
        .state_dir
        .join(gpn_agent::update::ATTEMPTS_FILE)
        .is_file()
        .then_some(layout.state_dir)
}

/// Attach the updater's retry state (#203).
///
/// Omitted entirely when the last attempt did not fail — a healthy box's
/// `/status` must stay byte-identical. While a retry is pending, the line the
/// operator needs is `update_declined`: until when, and why the last attempt
/// failed. A pending retry that is already due keeps the facts but no
/// `update_declined`, because nothing is being declined at that moment.
fn attach_update_retry(body: &mut Value, state_dir: Option<&std::path::Path>, now: u64) {
    let Some(dir) = state_dir else { return };
    let Some(v) = gpn_agent::update::update_retry_view(dir) else {
        return;
    };
    body["update_pending_version"] = json!(v.version);
    body["update_attempts"] = json!(v.attempts);
    body["update_last_attempt_at"] = json!(v.last_attempt_at);
    body["update_retry_at"] = json!(v.next_retry_at);
    body["update_last_reason"] = json!(if v.last_reason.trim().is_empty() {
        Value::Null
    } else {
        json!(v.last_reason)
    });
    if v.next_retry_at > now {
        body["update_declined"] = json!(gpn_agent::update::declined_text(
            v.next_retry_at,
            &v.last_reason
        ));
    }
}

// ── row 360: the PQ exposure metric, on `/status` ────────────────────────

/// Where `scripts/pq-exposure-metric.py` keeps its record + history.
///
/// Default `$HOME/.gpn/pq-exposure.json`, overridable with
/// `GPN_PQ_EXPOSURE` — mirroring the writer so `/status` cannot publish a
/// figure from a file nothing writes.
fn pq_exposure_path() -> String {
    if let Ok(p) = std::env::var("GPN_PQ_EXPOSURE") {
        return p;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    format!("{home}/.gpn/pq-exposure.json")
}

/// What `/status` can say about PQ exposure.
#[derive(Debug, PartialEq, Eq)]
enum PqExposure {
    /// No file: this box never ran the metric — omit the field entirely.
    Absent,
    /// A record the metric wrote; published verbatim (the fields an operator reads).
    Present(Value),
    /// The file exists but cannot be read or parsed — publish `null` + the reason.
    Unknown(String),
}

fn read_pq_exposure(path: &str) -> PqExposure {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PqExposure::Absent,
        Err(e) => return PqExposure::Unknown(format!("read {path}: {e}")),
    };
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return PqExposure::Unknown(format!("{path} is not a PQ exposure record: {e}")),
    };
    let Some(latest) = v.get("latest").filter(|l| l.is_object()) else {
        return PqExposure::Unknown(format!("{path} has no `latest` record"));
    };
    let field = |k: &str| latest.get(k).cloned().unwrap_or(Value::Null);
    PqExposure::Present(json!({
        "at_iso": field("at_iso"),
        "at": field("at"),
        "share_of_issuance": field("share_of_issuance"),
        "bound": field("bound"),
        "distinct_signers": field("distinct_signers"),
        "revealed_held": field("revealed_held"),
        "total_issuance": field("total_issuance"),
        "migration_complete": field("migration_complete"),
        "alarm": field("alarm"),
        "verdict": field("verdict"),
        "full_history": field("full_history"),
    }))
}

/// Staleness bound: the timer runs daily, so two missed days is a dead metric.
const PQ_EXPOSURE_STALE_SECS: u64 = 48 * 3600;

/// Attach `pq_exposure` to a `/status` body (row 360).
///
/// Three states, like every other published fact here: omitted when this box has
/// never run the metric (a healthy older box keeps a byte-identical `/status`),
/// the record itself when it has, and `null` + `pq_exposure_error` when the file
/// is corrupt — a corrupt metric must never read as "no exposure". A record older
/// than [`PQ_EXPOSURE_STALE_SECS`] is still published, with `pq_exposure_stale`
/// naming its age, because a two-day-old figure is a fact and a silently fresh
/// `0 %` would be a lie.
fn attach_pq_exposure(body: &mut Value, state: &PqExposure, now: u64) {
    match state {
        PqExposure::Absent => {}
        PqExposure::Present(rec) => {
            body["pq_exposure"] = rec.clone();
            if let Some(at) = rec.get("at").and_then(|v| v.as_u64()) {
                if now > at && now - at > PQ_EXPOSURE_STALE_SECS {
                    body["pq_exposure_stale"] = json!(format!(
                        "measured {} h ago ({}), older than the {} h bound",
                        (now - at) / 3600,
                        rec.get("at_iso")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown"),
                        PQ_EXPOSURE_STALE_SECS / 3600
                    ));
                }
            }
        }
        PqExposure::Unknown(why) => {
            body["pq_exposure"] = Value::Null;
            body["pq_exposure_error"] = json!(why);
        }
    }
}

/// #W78: how many peers THIS box's node is connected to, read live.
///
/// Three-state, like every other published fact here: `Some(n)` is a real
/// measurement (0 is a legitimate answer for a node with no peers), `None`
/// means the node RPC could not be read and is published as `null` — never as
/// `0`, which a consumer would read as "this node is not peered".
fn live_peer_count(rpc: &dyn Fn(&str) -> Option<Value>) -> Option<u64> {
    rpc("system_peers").and_then(|v| v.as_array().map(|a| a.len() as u64))
}

/// Attach the peer count to a `/status` body (`null` when unknown).
///
/// The directory used to infer "peered" from membership in THIS node's peer
/// list, so a node peered to a different member of the mesh (box 1, syncing
/// from box 2) was rendered "not peered". A count the node reports about
/// itself is the fact the reader actually wants.
fn attach_peers(body: &mut Value, peers: Option<u64>) {
    body["peers"] = match peers {
        Some(n) => json!(n),
        None => Value::Null,
    };
}

// ── #157: self-heal ledger (`gpn_snapshot heal`) ──────────────────────────

/// Where `gpn_snapshot heal` keeps its one-recovery-per-24 h record.
///
/// `heal` defaults it to `<base-path>/last-recovery.json`, and the node's base
/// path is `GPN_NODE_DATA` (else `$HOME/.gpn`) — so this mirrors the writer
/// exactly. Reading a different path would report "never healed" about a node
/// that had just healed itself, which is the worst possible answer here.
fn recovery_state_path() -> String {
    if let Ok(p) = std::env::var("GPN_RECOVERY_STATE") {
        return p;
    }
    let base = std::env::var("GPN_NODE_DATA").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/.gpn")
    });
    format!("{base}/last-recovery.json")
}

/// What `/status` can say about a self-heal (#157).
#[derive(Debug, PartialEq, Eq)]
enum ForkRecovery {
    /// No ledger at all: this node has never set a forked chain DB aside.
    Never,
    /// A recovery was attempted; the record travels to the operator verbatim.
    Healed(Value),
    /// The ledger exists but cannot be read or parsed — publish `null`.
    Unknown(String),
}

fn read_fork_recovery(path: &str) -> ForkRecovery {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ForkRecovery::Never,
        Err(e) => return ForkRecovery::Unknown(format!("read {path}: {e}")),
    };
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return ForkRecovery::Unknown(format!("{path} is not a recovery record: {e}")),
    };
    if !v.is_object() {
        return ForkRecovery::Unknown(format!("{path} is not a recovery record"));
    }
    // Only the fields an operator needs; unknown/missing ones stay `null`
    // rather than being invented.
    let field = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    ForkRecovery::Healed(json!({
        "recovered_at_iso": field("recovered_at_iso"),
        "completed": field("completed"),
        "checkpoint_block": field("checkpoint_block"),
        "fork_dir": field("fork_dir"),
        "detail": field("detail"),
    }))
}

/// Attach `recovered_from_fork` to a `/status` body.
///
/// Three states, like every other published fact here: `false` is a real
/// answer (a ledger that does not exist means no repair ever ran), `true`
/// carries the record — `fork_recovery.completed: false` says the import was
/// still in flight, i.e. the node is not back up yet — and `null` (plus
/// `fork_recovery_error`) means the ledger could not be read. A corrupt ledger
/// must never publish `false`: that is the "no data published as a negative"
/// mistake (#141/#144), and it would hide a half-finished recovery.
fn attach_fork_recovery(body: &mut Value, state: &ForkRecovery) {
    match state {
        ForkRecovery::Never => body["recovered_from_fork"] = json!(false),
        ForkRecovery::Healed(rec) => {
            body["recovered_from_fork"] = json!(true);
            body["fork_recovery"] = rec.clone();
        }
        ForkRecovery::Unknown(why) => {
            body["recovered_from_fork"] = Value::Null;
            body["fork_recovery_error"] = json!(why);
        }
    }
}

/// The subset of the node's listen addresses that a **remote** peer may use.
///
/// Queue #195 (2026-11-15): litep2p reports a wildcard bind as
/// `/ip4/127.0.0.1/tcp/30333` + `/ip6/::1/tcp/30333`, and the heartbeat
/// republished both verbatim. Every consumer persisted them as a dialable peer
/// and dialled them, which on the dialling box means its OWN local node —
/// box 1 logged 2,833 self-dial lines in a 4,000-line window. The wildcard
/// forms `0.0.0.0` / `::` are dropped for the same reason: on Linux dialling
/// `0.0.0.0:30333` reaches the local stack.
///
/// Private RFC1918 addresses are kept: a LAN peer is a real peer.
fn published_listen_addrs(addrs: &[String]) -> Vec<String> {
    addrs
        .iter()
        .filter(|ma| !addr_is_self(ma))
        .cloned()
        .collect()
}

/// Loopback, link-local or wildcard — never an address a peer can reach.
fn addr_is_self(multiaddr: &str) -> bool {
    let parts: Vec<&str> = multiaddr.split('/').filter(|p| !p.is_empty()).collect();
    for (i, part) in parts.iter().enumerate() {
        match *part {
            "ip4" => {
                let Some(host) = parts.get(i + 1) else {
                    return false;
                };
                let Ok(ip) = host.parse::<std::net::Ipv4Addr>() else {
                    return false;
                };
                return ip.is_loopback() || ip.is_unspecified() || ip.is_link_local();
            }
            "ip6" => {
                let Some(host) = parts.get(i + 1) else {
                    return false;
                };
                let Ok(ip) = host.parse::<std::net::Ipv6Addr>() else {
                    return false;
                };
                return ip.is_loopback()
                    || ip.is_unspecified()
                    || (ip.segments()[0] & 0xffc0) == 0xfe80;
            }
            _ => {}
        }
    }
    false
}

fn attach_p2p(body: &mut Value, info: Option<&P2pInfo>) {
    match info {
        Some(p2p) => {
            body["peer_id"] = json!(p2p.peer_id);
            body["multiaddrs"] = json!(p2p.multiaddrs);
            body["p2p_port"] = json!(p2p.p2p_port);
            body["listen_addrs"] = json!(published_listen_addrs(&p2p.listen_addrs));
            body["address_source"] = json!(p2p.address_source);
            body["reachability"] = json!(p2p.reachability);
            if p2p.v6_only {
                body["v6_only"] = json!(true);
            }
            if p2p.gateway {
                body["gateway"] = json!(true);
            }
        }
        None => {
            body["peer_id"] = Value::Null;
            body["multiaddrs"] = json!([]);
            body["p2p_port"] = Value::Null;
            body["listen_addrs"] = json!([]);
            body["address_source"] = json!("none");
            body["reachability"] = json!("leaf");
        }
    }
}

// ── Evidence rungs: node state file + STUN ─────────────────────────────

/// Read the public endpoint the node's dialability gate settled on.
///
/// `gpn-node` writes `{ base_path }/dialability.json` (and honours
/// `GPN_DIALABILITY_STATE`) after the gate passes or a port mapping succeeds.
/// Accepted shapes: `{"public_endpoint": "/ip4/…/tcp/…"}`, `{"public_addr": …}`
/// or `{"multiaddrs": ["…"]}`. Anything unreadable is simply absent — the
/// heartbeat never fails because the node's state file is missing.
fn read_dialability_state() -> DialState {
    let path = std::env::var("GPN_DIALABILITY_STATE").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/.gpn/dialability.json")
    });
    let Ok(text) = std::fs::read_to_string(&path) else {
        return DialState::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return DialState::default();
    };
    let mut out = DialState {
        reachability: v
            .get("reachability")
            .and_then(|x| x.as_str())
            .map(str::to_string),
        gateway: v.get("gateway").and_then(|x| x.as_bool()).unwrap_or(false),
        // The record's owner. Absent on legacy writers (pre-2026-11-12): those
        // are Unknown and may not decide any node's tier.
        owner_peer_id: v
            .get("peer_id")
            .and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        ..Default::default()
    };
    // The canonical list (IPv4 first, IPv6 in addition). Older writers only
    // emitted a single scalar; keep accepting every historical shape.
    if let Some(arr) = v.get("multiaddrs").and_then(|x| x.as_array()) {
        for s in arr.iter().filter_map(|s| s.as_str()) {
            let s = s.trim();
            if !s.is_empty() && !out.addrs.iter().any(|x| x == s) {
                out.addrs.push(s.to_string());
            }
        }
    }
    for key in [
        "public_endpoint",
        "public_endpoint_v6",
        "public_addr",
        "public_address",
    ] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            let s = s.trim();
            if !s.is_empty() && !out.addrs.iter().any(|x| x == s) {
                out.addrs.push(s.to_string());
            }
        }
    }
    out
}

/// One STUN binding request from a UDP socket bound to `port` (the node's p2p
/// port — UDP and TCP ports are independent, so this does not disturb the
/// node's TCP listener). Returns the mapped `(ip, port)` the NAT reports.
///
/// Only the standard Binding Request + XOR-MAPPED-ADDRESS path is implemented:
/// that is all the ladder needs, and pulling in a STUN crate for one packet is
/// not worth it.
fn stun_binding(port: u16, server: &str, timeout: Duration) -> Option<(std::net::IpAddr, u16)> {
    use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket};
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).ok()?;
    sock.set_read_timeout(Some(timeout)).ok()?;
    let addr = server.to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;

    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    req[2..4].copy_from_slice(&0u16.to_be_bytes()); // length
    req[4..8].copy_from_slice(&0x2112_A442u32.to_be_bytes()); // magic cookie
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((port as u64) << 32)
        ^ (&req as *const _ as u64);
    let mut x = seed | 1;
    for b in req[8..20].iter_mut() {
        // xorshift64 — a transaction id needs unpredictability, not crypto.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = (x & 0xff) as u8;
    }

    sock.send_to(&req, addr).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    let msg = &buf[..n];
    if msg.len() < 20 || u16::from_be_bytes([msg[0], msg[1]]) != 0x0101 {
        return None;
    }
    if u32::from_be_bytes([msg[4], msg[5], msg[6], msg[7]]) != 0x2112_A442 {
        return None;
    }
    let attrs = &msg[20..];
    let mut i = 0usize;
    while i + 4 <= attrs.len() {
        let kind = u16::from_be_bytes([attrs[i], attrs[i + 1]]);
        let len = u16::from_be_bytes([attrs[i + 2], attrs[i + 3]]) as usize;
        let val = attrs.get(i + 4..i + 4 + len)?;
        // 0x0020 = XOR-MAPPED-ADDRESS (0x0001 is the obsolete MAPPED-ADDRESS).
        if (kind == 0x0020 || kind == 0x0001) && val.len() >= 8 {
            let xor = kind == 0x0020;
            let fam = val[1];
            let raw_port = u16::from_be_bytes([val[2], val[3]]);
            let mapped_port = if xor { raw_port ^ 0x2112 } else { raw_port };
            if fam == 0x01 {
                let mut o = [val[4], val[5], val[6], val[7]];
                if xor {
                    let c = 0x2112_A442u32.to_be_bytes();
                    for k in 0..4 {
                        o[k] ^= c[k];
                    }
                }
                return Some((IpAddr::V4(Ipv4Addr::from(o)), mapped_port));
            }
            return None; // IPv6 NAT is not a supported deployment
        }
        i += 4 + len + ((4 - (len % 4)) % 4);
    }
    None
}

/// Cached STUN evidence as a base multiaddr, or `None`.
///
/// A STUN answer is only usable as a *published* address when the NAT is
/// port-preserving (mapped port == listen port): otherwise peers must dial a
/// different port than we listen on, and only the router (UPnP/NAT-PMP) or the
/// operator can tell us which one. In that case we log the observed mapping and
/// publish nothing.
///
/// **The probe is UDP, the publication is TCP.** NATs rewrite the two
/// transports independently (this host maps UDP/30333 to a fresh random port on
/// every probe while TCP/30333 is a working static forward), so a UDP mapping
/// can never *prove* anything about the TCP address peers dial. It is kept as a
/// last-resort rung only, and its verdict is worded as what it is — an
/// observation, not a port to publish. Callers must ask for it lazily (see
/// `choose_public_base`), so a node that already has verified evidence never
/// pays for the round trip nor logs a verdict about a port it does not use.
fn stun_evidence(port: Option<u16>) -> Option<String> {
    if std::env::var("GPN_STUN")
        .map(|v| v.eq_ignore_ascii_case("off"))
        .unwrap_or(false)
    {
        return None;
    }
    let port = port?;
    static CACHE: std::sync::Mutex<Option<(Instant, Option<String>)>> = std::sync::Mutex::new(None);
    if let Ok(g) = CACHE.lock() {
        if let Some((at, val)) = g.as_ref() {
            if at.elapsed() < STUN_TTL {
                return val.clone();
            }
        }
    }
    let server =
        std::env::var("GPN_STUN_SERVER").unwrap_or_else(|_| DEFAULT_STUN_SERVER.to_string());
    let answer = match stun_binding(port, &server, Duration::from_millis(1200)) {
        Some((ip, mapped_port)) => {
            if !is_public_ip(ip) {
                eprintln!("[p2p] STUN via {server} reports {ip} (not public) — no forward works");
                None
            } else if mapped_port != port {
                // Deliberately NOT "set GPN_PUBLIC_ADDR=…:tcp/{mapped_port}": this
                // number is a UDP mapping, the published address is TCP, and on a
                // rewriting NAT the value changes per probe. Publishing it would
                // trade a working static TCP forward for a port nothing forwards.
                eprintln!(
                    "[p2p] STUN via {server} observed udp/{port} mapped to {ip}:{mapped_port} \
                     (port-rewriting NAT) — this describes UDP only, so it is not used as \
                     evidence for the published tcp/{port}; keep GPN_PUBLIC_ADDR or confirm the \
                     TCP forward/UPnP instead"
                );
                None
            } else {
                Some(format!("/ip4/{ip}/tcp/{port}"))
            }
        }
        None => {
            eprintln!("[p2p] STUN via {server} did not answer — skipping that rung");
            None
        }
    };
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((Instant::now(), answer.clone()));
    }
    answer
}

fn p2p_cache() -> &'static std::sync::Mutex<Option<(Instant, Option<P2pInfo>)>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Option<(Instant, Option<P2pInfo>)>>> =
        std::sync::OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

/// Cached [`p2p_info_cached`]. Never blocks the heartbeat for long: the RPC
/// calls are time-bounded at 1.5 s and a miss (node not up yet) is retried in
/// 10 s.
///
/// A cache **miss** always re-reads the node; a failed read stores `None` and
/// therefore publishes no peer id at all. A previously successful snapshot is
/// only ever reused inside [`P2P_TTL`] (5 s), so a node whose identity changed
/// (key file replaced, or the endpoint reassigned to another node) cannot be
/// advertised with the old id for longer than one poll.
/// Dial-back gate: **an address is not published on the strength of a string**.
///
/// Each candidate multiaddr is verified by completing a libp2p handshake and
/// comparing the peer id that answers. `verify` is injected so the policy is
/// testable without a network.
///
/// Modes (see [`gpn_agent::dialcheck::Mode`]):
/// * `wrongpeer` (default) — drop an address that **positively** answers as a
///   different peer id (the 2026-11-12 double-claim), keep an unreachable one
///   on the old evidence (today's behaviour, so a working node cannot lose its
///   address because a hairpin failed).
/// * `strict` — publish only an address whose handshake returned our peer id.
/// * `off` — no check.
///
/// A leaf must never come out of this looking dialable, so when every address
/// is dropped the tier drops to `leaf` too.
fn gate_publication(
    info: &mut P2pInfo,
    mode: gpn_agent::dialcheck::Mode,
    verify: &dyn Fn(&str, &str) -> gpn_agent::dialcheck::Outcome,
) {
    if mode == gpn_agent::dialcheck::Mode::Off || info.multiaddrs.is_empty() {
        return;
    }
    let peer = info.peer_id.clone();
    let mut kept: Vec<String> = Vec::new();
    for ma in std::mem::take(&mut info.multiaddrs) {
        let out = verify(&ma, &peer);
        if mode.allows(&out) {
            kept.push(ma);
        } else {
            log_change_once(&format!(
                "[p2p] NOT publishing {ma}: {}{}",
                out.summary(),
                if out.code() == "wrong-peer" {
                    " — this socket is forwarded to another machine"
                } else {
                    ""
                }
            ));
        }
    }
    info.multiaddrs = kept;
    if info.multiaddrs.is_empty() && info.reachability != "leaf" {
        info.reachability = "leaf".to_string();
        info.p2p_port = None;
        info.address_source = "dialback-unverified".to_string();
        log_change_once(
            "[p2p] publishing NO public address: no candidate survived dial-back \
             verification (GPN_DIALCHECK=off disables this check)",
        );
    }
}

/// Cached dial-back for the publish gate.
///
/// A handshake per status refresh would be wasteful, and hairpin latency is not
/// free; a 5-minute cache is far inside the re-check cadence that matters.
fn dialback_cached(multiaddr: &str, peer_id: &str) -> gpn_agent::dialcheck::Outcome {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::OnceLock;
    use std::time::Instant;
    const TTL: Duration = Duration::from_secs(300);
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, gpn_agent::dialcheck::Outcome)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{multiaddr}|{peer_id}");
    if let Ok(guard) = cache.lock() {
        if let Some((at, out)) = guard.get(&key) {
            if at.elapsed() < TTL {
                return out.clone();
            }
        }
    }
    // No `--egress` here on purpose: this is the node's own vantage. Reaching a
    // *different* peer id disproves the claim; reaching our own is evidence
    // for it. The same-egress skip belongs to third-party verifiers (the AP).
    let out = gpn_agent::dialcheck::verify(multiaddr, peer_id, None, Duration::from_secs(3));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, (Instant::now(), out.clone()));
    }
    out
}

fn p2p_info(endpoint: &str, public_addr: Option<&str>) -> Option<P2pInfo> {
    let mut dial = read_dialability_state();
    // Trust gate BEFORE the record is used as evidence, not after: an addrs
    // list from someone else's record must never reach the ladder either.
    let self_peer_id = rpc_call(endpoint, "system_localPeerId", json!([]))
        .and_then(|v| v.as_str().and_then(normalize_peer_id))?;
    if !dial.trusts(&self_peer_id) {
        dial = DialState {
            owner_peer_id: dial.owner_peer_id.take(),
            ..Default::default()
        };
    }
    // The STUN rung needs the node's listen port. Probe the RPC once for it
    // (cheap, and the answer is cached right below with the rest).
    let listen_port = rpc_call(endpoint, "system_localListenAddresses", json!([]))
        .and_then(|v| v.as_array().cloned())
        .and_then(|a| a.iter().filter_map(|x| x.as_str()).find_map(port_of));
    // Last rung only: probed when the ladder actually reaches it, not on every
    // refresh (see `stun_evidence` for why an eager UDP verdict is misleading).
    let stun_probe = || stun_evidence(listen_port);
    let mut info = p2p_info_cached(
        public_addr,
        Instant::now(),
        p2p_cache(),
        &|method| rpc_call(endpoint, method, json!([])),
        &dial.addrs,
        &stun_probe,
    )?;
    info.apply_dial(&dial, &self_peer_id);
    // Last line before publication: prove the socket answers as THIS peer id.
    gate_publication(
        &mut info,
        gpn_agent::dialcheck::Mode::from_env(),
        &|ma, peer| dialback_cached(ma, peer),
    );
    Some(info)
}

/// The caching/TTL core of [`p2p_info`], with the clock, the cache and the RPC
/// injected so the "never serve a stale identity" rule is unit-testable.
fn p2p_info_cached(
    public_addr: Option<&str>,
    now: Instant,
    cache: &std::sync::Mutex<Option<(Instant, Option<P2pInfo>)>>,
    rpc: &dyn Fn(&str) -> Option<Value>,
    evidence: &[String],
    stun: &dyn Fn() -> Option<String>,
) -> Option<P2pInfo> {
    let mut hit: Option<Option<P2pInfo>> = None;
    if let Ok(guard) = cache.lock() {
        if let Some((at, info)) = guard.as_ref() {
            let ttl = if info.is_some() {
                P2P_TTL
            } else {
                P2P_RETRY_TTL
            };
            // `checked_duration_since` treats a future stamp as expired
            // instead of panicking (a test clock can move either way).
            if matches!(now.checked_duration_since(*at), Some(age) if age < ttl) {
                hit = Some(info.clone());
            }
        }
    }
    if let Some(info) = hit {
        return info;
    }
    // Miss (or expired): read the node again. A failure here yields `None` and
    // is stored as such — an old success is never resurrected into a publish.
    let answer = p2p_info_from_rpc_evidence(rpc, public_addr, evidence, stun);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((now, answer.clone()));
    }
    answer
}

/// The Ollama call's own budget. It must stay **below** the budget of the one
/// reader that polls `/status` (`assign_pull::fetch_heartbeat`, 1500 ms) — see
/// [`ModelsCache`]. A read that can outlive its reader is indistinguishable
/// from an outage, and it costs the caller the whole poll.
pub(crate) const OLLAMA_TAGS_TIMEOUT_MS: u64 = 1200;

/// #182: the guard that keeps the line above honest must be compiled by *every*
/// build, not only by `cargo test`/`--all-targets`. It used to live inside
/// `mod tests`, so a plain `cargo build --release` (or `cargo clippy --bin`)
/// accepted a budget above the reader's 1500 ms — the exact mistake #175 was
/// about — while `bbb7d92`'s commit message claimed the file would not compile.
/// At module scope this is evaluated for the bin target too.
const _OLLAMA_READER_BUDGET_GUARD: () = assert!(
    OLLAMA_TAGS_TIMEOUT_MS < 1500,
    "an Ollama read that outlives its reader is an outage by construction"
);

/// What `/status` should do about the model inventory on this request.
///
/// Split out from the cache so the decision is testable without a server: the
/// 2026-11-14 defect (#175) was a *timing* decision, not a parsing bug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModelsRead {
    /// Cached and young enough — answer with it, touch nothing.
    Fresh(Vec<String>, bool),
    /// Cached but stale — answer with this **now** and refresh behind the
    /// request, so a slow Ollama can never blank the box's capabilities.
    Stale(Vec<String>, bool),
    /// Nothing to serve yet — this request has to read it (bounded).
    Cold,
}

/// Decide from the cache's present contents alone.
pub(crate) fn plan_models_read(
    last: Option<&(Vec<String>, bool, Instant)>,
    now: Instant,
    ttl: Duration,
) -> ModelsRead {
    match last {
        Some((models, can_pull, at)) if gpn_agent::llm::infer::cache_is_fresh(*at, now, ttl) => {
            ModelsRead::Fresh(models.clone(), *can_pull)
        }
        Some((models, can_pull, _)) => ModelsRead::Stale(models.clone(), *can_pull),
        None => ModelsRead::Cold,
    }
}

/// Stale-while-revalidate cache for the Ollama model inventory (#175).
///
/// Why this shape: the status server serves `:8093/status` from a
/// **single-threaded** loop, and the inventory read used to happen inline with
/// a 2500 ms timeout. The reader gives up at 1500 ms, so a 2 s Ollama stall
/// made every provider polling in that window publish *no caps* — measured
/// live on 2026-11-14 23:31:48, when the LLM, finetune **and** diffusion
/// providers all logged `local /status unreadable` in the same second, i.e.
/// exactly when the GPU was busy and the marketplace most wanted an answer.
///
/// With this cache the request never waits for Ollama once a good answer
/// exists; a refresh runs on its own thread and is single-flighted, so N
/// concurrent polls still cause one `/api/tags` call per TTL rather than N.
#[derive(Clone)]
pub(crate) struct ModelsCache {
    // `Arc` so a background refresh can own a handle instead of a `'static`
    // pointer to the global.
    inner: std::sync::Arc<std::sync::Mutex<ModelsInner>>,
}

#[derive(Default)]
struct ModelsInner {
    last: Option<(Vec<String>, bool, Instant)>,
    /// When a background refresh started, so a thread that dies before storing
    /// cannot wedge the cache in "refreshing forever".
    refreshing_since: Option<Instant>,
}

impl ModelsCache {
    pub(crate) fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(ModelsInner::default())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ModelsInner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    pub(crate) fn cached(&self) -> Option<(Vec<String>, bool, Instant)> {
        self.lock().last.clone()
    }

    fn plan(&self, now: Instant, ttl: Duration) -> ModelsRead {
        let last = self.lock().last.clone();
        plan_models_read(last.as_ref(), now, ttl)
    }

    /// Should *this* caller start the refresh? Single-flighted: while one is in
    /// flight (and younger than `ttl`), nobody else starts another.
    fn begin_refresh(&self, now: Instant, ttl: Duration) -> bool {
        let mut g = self.lock();
        match g.refreshing_since {
            Some(t) if gpn_agent::llm::infer::cache_is_fresh(t, now, ttl) => false,
            _ => {
                g.refreshing_since = Some(now);
                true
            }
        }
    }

    /// Store a read. A **failed** read never erases a real inventory: the names
    /// from the last successful read are still installed, so they stay, while
    /// `can_pull` drops to `false` — which is exactly the honest claim ("I know
    /// what is on disk; I cannot confirm pulling right now").
    fn store(&self, models: Vec<String>, can_pull: bool, now: Instant) {
        let mut g = self.lock();
        g.refreshing_since = None;
        if !can_pull {
            if let Some((prev, _, _)) = g.last.as_ref() {
                if !prev.is_empty() {
                    let kept = prev.clone();
                    g.last = Some((kept, false, now));
                    return;
                }
            }
        }
        g.last = Some((models, can_pull, now));
    }

    /// Serve an answer for one `/status` request.
    ///
    /// `fetch` is only ever called on the cold path (this thread, bounded by
    /// [`OLLAMA_TAGS_TIMEOUT_MS`]) or on the background thread — never on the
    /// request path once a good answer exists.
    pub(crate) fn answer<F>(&self, now: Instant, ttl: Duration, fetch: F) -> (Vec<String>, bool)
    where
        F: FnOnce() -> (Vec<String>, bool) + Send + 'static,
    {
        match self.plan(now, ttl) {
            ModelsRead::Fresh(models, can_pull) => (models, can_pull),
            ModelsRead::Stale(models, can_pull) => {
                if self.begin_refresh(now, ttl) {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        let (m, c) = fetch();
                        me.store(m, c, Instant::now());
                    });
                }
                (models, can_pull)
            }
            ModelsRead::Cold => {
                let (m, c) = fetch();
                self.store(m.clone(), c, Instant::now());
                (m, c)
            }
        }
    }

    /// Same cache, but for a field that is allowed to be **unknown** and must
    /// never be paid for on the request path (item 272).
    ///
    /// Never blocks: a fresh answer is served, a stale one is served while a
    /// background refresh runs, and a cold cache answers `None` ("not read
    /// yet") instead of making `/status` wait on a second Ollama call. The
    /// 1500 ms reader budget in `assign_pull` has to cover this route too —
    /// a second blocking call on the cold path is exactly the #175 defect.
    pub(crate) fn answer_opt<F>(&self, now: Instant, ttl: Duration, fetch: F) -> Option<Vec<String>>
    where
        F: FnOnce() -> (Vec<String>, bool) + Send + 'static,
    {
        let (names, known) = match self.plan(now, ttl) {
            ModelsRead::Fresh(models, can_pull) => (models, can_pull),
            ModelsRead::Stale(models, can_pull) => {
                if self.begin_refresh(now, ttl) {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        let (m, c) = fetch();
                        me.store(m, c, Instant::now());
                    });
                }
                (models, can_pull)
            }
            ModelsRead::Cold => {
                if self.begin_refresh(now, ttl) {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        let (m, c) = fetch();
                        me.store(m, c, Instant::now());
                    });
                }
                return None;
            }
        };
        if known {
            Some(names)
        } else {
            None
        }
    }
}

/// Stale-while-revalidate cache for a field that is read **from the node's RPC**
/// on the `/status` path (row 402).
///
/// Why: `/status` is served from a single-threaded loop, and `p2p_info` plus
/// `live_peer_count` each issue blocking loopback JSON-RPC calls with a 1500 ms
/// timeout — up to three calls, i.e. up to 4.5 s, on a route the provider polls
/// with a 1500 ms budget. When the node's RPC stalls (block import, a sync
/// burst, a GC pause) every provider publishing in that window logs
/// `local /status unreadable` and the marketplace goes blind exactly while the
/// chain is unwell. Measured 2026-12-09 04:00:2x PT: the fleet logged
/// `self-heal: local unreadable @ #?` and the heartbeat logged `node RPC
/// unreachable` in the same 20 s window in which all three local providers
/// published no caps.
///
/// Semantics match [`ModelsCache::answer_opt`]: a fresh value is served, a stale
/// value is served while a refresh runs on its own thread, and a cold cache
/// answers `None` ("unknown") instead of making the request wait. `None` is
/// already the honest value for every caller here — an unread identity is
/// published as absent, never as a stale or invented one.
#[derive(Clone)]
pub(crate) struct FieldCache<T> {
    inner: std::sync::Arc<std::sync::Mutex<FieldInner<T>>>,
    /// `true`: a failed refresh keeps the last good value. `false`: it blanks
    /// the field (the platform rule for the peer identity).
    keep_on_failure: bool,
}

struct FieldInner<T> {
    last: Option<(T, Instant)>,
    refreshing_since: Option<Instant>,
}

impl<T: Clone + Send + 'static> FieldCache<T> {
    pub(crate) fn new() -> Self {
        Self::with_failure_policy(true)
    }

    pub(crate) fn with_failure_policy(keep_on_failure: bool) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(FieldInner {
                last: None,
                refreshing_since: None,
            })),
            keep_on_failure,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FieldInner<T>> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// Never blocks on `fetch`: fresh is served, stale is served while a
    /// background refresh runs, cold starts the refresh and answers `None`.
    pub(crate) fn get<F>(&self, now: Instant, ttl: Duration, fetch: F) -> Option<T>
    where
        F: FnOnce() -> Option<T> + Send + 'static,
    {
        let (serve, need_refresh) = {
            let g = self.lock();
            match g.last.as_ref() {
                Some((v, at)) if gpn_agent::llm::infer::cache_is_fresh(*at, now, ttl) => {
                    (Some(v.clone()), false)
                }
                Some((v, _)) => (Some(v.clone()), true),
                None => (None, true),
            }
        };
        if need_refresh && self.begin_refresh(now, ttl) {
            let me = self.clone();
            std::thread::spawn(move || {
                let got = fetch();
                let mut g = me.lock();
                g.refreshing_since = None;
                // A failed refresh keeps the last good value: the fields are
                // descriptive, and a momentarily unreachable RPC is not
                // evidence that the identity or peer count changed.
                if let Some(v) = got {
                    g.last = Some((v, Instant::now()));
                } else if !me.keep_on_failure {
                    // The existing rule for the identity: a failed read
                    // publishes no id at all, so a node whose key was replaced
                    // cannot be advertised with the old one. Peer count is
                    // descriptive, so it keeps its last value instead.
                    g.last = None;
                }
            });
        }
        serve
    }

    fn begin_refresh(&self, now: Instant, ttl: Duration) -> bool {
        let mut g = self.lock();
        match g.refreshing_since {
            Some(t) if gpn_agent::llm::infer::cache_is_fresh(t, now, ttl) => false,
            _ => {
                g.refreshing_since = Some(now);
                true
            }
        }
    }
}

/// How long a `/status` field read from the node's RPC is reused (row 402).
/// Short enough that a peer that just connected is published promptly, long
/// enough that a 2 s poll loop does not issue three RPC calls per request.
const RPC_FIELD_TTL: Duration = Duration::from_secs(5);

fn p2p_field_cache() -> &'static FieldCache<P2pInfo> {
    static C: std::sync::OnceLock<FieldCache<P2pInfo>> = std::sync::OnceLock::new();
    C.get_or_init(|| FieldCache::with_failure_policy(false))
}

fn peers_cache() -> &'static FieldCache<u64> {
    static C: std::sync::OnceLock<FieldCache<u64>> = std::sync::OnceLock::new();
    C.get_or_init(FieldCache::new)
}

/// Chain-attestation cache for the `/status` path (row 414).
///
/// Why: [`attested_gflops`] retries `state_getStorage` three times at a 1500 ms
/// timeout, i.e. up to **5.1 s** on a chain RPC that accepts and never answers.
/// Measured 2026-12-13 on the shipped 0.3.105 binary against a blackhole socket:
/// the first read took 2.72 s and, once the 5 s `ATTEST_UNKNOWN_TTL` lapsed,
/// **every** subsequent `/status` took 5.12 s — 3.4× the 1500 ms budget the
/// providers poll with, on the single-threaded loop row 402 fixed for the
/// node-RPC fields. Consequence (2026-12-13 04:00:35 PT, on 0.3.105): all three
/// local providers plus the scheduler logged `/status` unreadable in the same
/// three seconds while the node's RPC was stalled.
///
/// This wrapper keeps the same honesty rule — the number published is either
/// read from the chain or the last value the chain gave — while never making a
/// request wait: fresh is served, stale is served while a background read runs,
/// and a cold cache answers `Unknown` ("not read yet"), not a guess.
fn chain_gflops_cache() -> &'static FieldCache<gpn_agent::strict::Strict<Option<u64>>> {
    static C: std::sync::OnceLock<FieldCache<gpn_agent::strict::Strict<Option<u64>>>> =
        std::sync::OnceLock::new();
    C.get_or_init(FieldCache::new)
}

fn cached_attested_gflops(endpoint: &str, address: &str) -> gpn_agent::strict::Strict<Option<u64>> {
    cached_attested_gflops_with(chain_gflops_cache(), endpoint, address, Instant::now())
}

fn cached_attested_gflops_with(
    cache: &FieldCache<gpn_agent::strict::Strict<Option<u64>>>,
    endpoint: &str,
    address: &str,
    now: Instant,
) -> gpn_agent::strict::Strict<Option<u64>> {
    use gpn_agent::strict::Strict;
    let ep = endpoint.to_string();
    let addr = address.to_string();
    cache
        .get(now, RPC_FIELD_TTL, move || {
            match attested_gflops(&ep, &addr) {
                // A real answer replaces the cache; a failed read returns `None`
                // so the cache keeps the last value the chain actually gave
                // (a `Strict::Unknown` here would throw away a good number).
                s @ Strict::Known(_) => Some(s),
                Strict::Unknown(_) => None,
            }
        })
        .unwrap_or_else(|| Strict::Unknown("chain attestation not read yet (row 414)".to_string()))
}

fn cached_p2p_info(endpoint: &str, public_addr: Option<&str>) -> Option<P2pInfo> {
    let ep = endpoint.to_string();
    let pa = public_addr.map(str::to_string);
    p2p_field_cache().get(Instant::now(), RPC_FIELD_TTL, move || {
        p2p_info(&ep, pa.as_deref())
    })
}

fn cached_peer_count(endpoint: &str) -> Option<u64> {
    let ep = endpoint.to_string();
    peers_cache().get(Instant::now(), RPC_FIELD_TTL, move || {
        live_peer_count(&|method| rpc_call(&ep, method, json!([])))
    })
}

fn models_cache() -> &'static ModelsCache {
    static C: std::sync::OnceLock<ModelsCache> = std::sync::OnceLock::new();
    C.get_or_init(ModelsCache::new)
}

/// Live model inventory from Ollama, cached for [`MODELS_TTL`]. Returns
/// (models, can_pull). Never blocks a request on a slow Ollama once a good
/// answer exists (#175).
fn ollama_models(base: &str, fallback: &[String]) -> (Vec<String>, bool) {
    let base = base.to_string();
    let fallback = fallback.to_vec();
    models_cache().answer(Instant::now(), MODELS_TTL, move || {
        ollama_models_uncached(&base, &fallback)
    })
}

fn ollama_models_uncached(base: &str, fallback: &[String]) -> (Vec<String>, bool) {
    let cli = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(OLLAMA_TAGS_TIMEOUT_MS))
        .build();
    match cli.and_then(|c| c.get(format!("{base}/api/tags")).send()) {
        Ok(r) => {
            let v: serde_json::Value = r.json().unwrap_or_default();
            let names: Vec<String> = v["models"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|m| m["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if names.is_empty() {
                (fallback.to_vec(), true)
            } else {
                (names, true)
            }
        }
        Err(_) => (fallback.to_vec(), false),
    }
}

// ── item 272: warm-up state ─────────────────────────────────────────────────
//
/// How long after this heartbeat process starts an un-loaded model counts as
/// **warming up** rather than "not served".
///
/// The window exists because a restart is the only time the model is provably
/// about to be loaded: measured 2026-11-25, the first `POST :8092/v1/chat/
/// completions` after an update restart timed out at the client's own 10 s
/// budget twice, then answered in **0.193 s** — the ~13 s Ollama model load was
/// paid inside the caller's request. Outside this window the AP must route as
/// it always did: a model ollama unloaded after `keep_alive` expiry is not a
/// restart, and answering `not ready` for it forever would be a worse bug than
/// the one being fixed.
const WARMUP_WINDOW: Duration = Duration::from_secs(180);

/// When this process started, for the warm-up window.
fn process_start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Models Ollama currently has **in memory** (`GET /api/ps`), or `None` when the
/// read has not succeeded (unknown — never "nothing is loaded").
fn ollama_loaded(base: &str) -> Option<Vec<String>> {
    let base = base.to_string();
    loaded_cache().answer_opt(Instant::now(), LOADED_TTL, move || {
        ollama_loaded_uncached(&base)
    })
}

fn loaded_cache() -> &'static ModelsCache {
    static C: std::sync::OnceLock<ModelsCache> = std::sync::OnceLock::new();
    C.get_or_init(ModelsCache::new)
}

/// How long a `/api/ps` answer is reused. Short: this is the field that decides
/// whether a stranger is told `not ready`, so a stale "still loading" is worse
/// than a slightly early "ready".
const LOADED_TTL: Duration = Duration::from_secs(2);

fn ollama_loaded_uncached(base: &str) -> (Vec<String>, bool) {
    let cli = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(OLLAMA_TAGS_TIMEOUT_MS))
        .build();
    match cli.and_then(|c| c.get(format!("{base}/api/ps")).send()) {
        Ok(r) => {
            let v: serde_json::Value = r.json().unwrap_or_default();
            let names: Vec<String> = v["models"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|m| m["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            (names, true)
        }
        Err(_) => (Vec::new(), false),
    }
}

/// Item 272: is this box inside its post-restart warm-up window **with none of
/// the models it serves in memory**?
///
/// Pure so the rule can be tested without a clock or an Ollama. Every input is
/// a fact, and every unknown fails **open**:
///   • `loaded == None` (the `/api/ps` read has not answered) ⇒ not warming —
///     the AP must not refuse a request on a missing field;
///   • past the window ⇒ not warming — a model ollama dropped after
///     `keep_alive` is a load the network has always paid, not a restart;
///   • any served model already resident ⇒ not warming — we cannot say which
///     model the next request names, so we must not speak for it.
fn warming_now(uptime: Duration, served: &[String], loaded: Option<&[String]>) -> bool {
    if uptime >= WARMUP_WINDOW {
        return false;
    }
    let Some(loaded) = loaded else {
        return false;
    };
    // A box that advertises no model has nothing to be cold about, and `all()`
    // over an empty list is vacuously true — the test caught exactly that.
    if served.is_empty() {
        return false;
    }
    served.iter().all(|m| {
        !loaded
            .iter()
            .any(|l| l == m || l.split(':').next() == m.split(':').next())
    })
}

/// Total system RAM (MiB); 0 if unknown.
///
/// Linux reads `/proc/meminfo`; Windows asks `GlobalMemoryStatusEx`. Before
/// #W48 this was Linux-only, so every Windows provider published `ram_mb: 0`
/// — indistinguishable from "this box has no RAM" and enough to fail every
/// `min_ram_mb` floor. 0 still means *unmeasured*, and the heartbeat now says
/// `null` for it rather than `0`.
#[cfg(windows)]
fn detect_ram_mb() -> u64 {
    detect_ram_mb_windows()
}

#[cfg(not(windows))]
fn detect_ram_mb() -> u64 {
    detect_ram_mb_unix()
}

#[cfg(windows)]
fn detect_ram_mb_windows() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut st: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `st` is a correctly-sized, zeroed MEMORYSTATUSEX and we check the
    // BOOL result before reading the fields it fills in.
    let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
    if ok == 0 {
        return 0;
    }
    st.ullTotalPhys / (1024 * 1024)
}

#[cfg(not(windows))]
fn detect_ram_mb_unix() -> u64 {
    if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
        for line in s.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb: u64 = rest
                    .trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse()
                    .unwrap_or(0);
                return kb / 1024;
            }
        }
    }
    0
}

/// `Some(v)` only when the box actually measured `v`.
///
/// An unmeasured hardware field must publish `null`, never `0`: `0` reads as a
/// fact ("this box has no RAM / no GPU memory") and silently fails every
/// `min_vram_mb`/`min_ram_mb` floor, while `null` says "unknown" — the same
/// three-state rule as #141 and #147 (#W48).
fn measured_u64(v: u64) -> Option<u64> {
    (v > 0).then_some(v)
}

fn measured_f64(v: f64) -> Option<f64> {
    (v > 0.0).then_some(v)
}

/// Drop models that cannot fit this box's VRAM, logging each skip **once** (the
/// access point polls `/status` every ~5 s; a per-poll warning would be noise).
fn vram_filter_logged(models: &[String], vram_mb: u64) -> Vec<String> {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut out = Vec::with_capacity(models.len());
    for m in models {
        let fit = gpn_agent::models::check_model_vram(m, vram_mb);
        if let Some(reason) = fit.skip_reason(m) {
            let new = match SEEN.lock() {
                Ok(mut seen) => {
                    let new = !seen.contains(&reason);
                    if new {
                        seen.push(reason.clone());
                    }
                    new
                }
                Err(_) => false,
            };
            if new {
                eprintln!(
                    "[models] {reason} — not advertised (override: GPN_MODEL_VRAM_OVERRIDE={m})"
                );
            }
            continue;
        }
        out.push(m.clone());
    }
    out
}

/// The route path of a request target: everything before the query string.
///
/// `tiny_http` hands us the raw target (`/status?ts=1`), and this server matches
/// routes by exact string, so without this a caller that appends any query gets
/// a 404 — including from the AP's own reachability poll.
fn request_path(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolve the account key used to sign push heartbeats.
///
/// Precedence mirrors the rest of the agent: `--signer` / `GPN_SIGNER`, then
/// `GPN_SIGNER_FILE`, then `~/.gpn/keystore.json`. No signer means no push — the
/// node stays poll-only rather than sending data the AP would (correctly)
/// refuse.
fn resolve_push_signer_local(args: &[String]) -> Option<Sr25519Signer> {
    let explicit = opt(args, "--signer").or_else(|| std::env::var("GPN_SIGNER").ok());
    if let Some(uri) = explicit
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        match Sr25519Signer::from_uri(&uri) {
            Ok(s) => return Some(s),
            Err(e) => eprintln!("[heartbeat] GPN_SIGNER is unusable: {e} — push disabled"),
        }
    }
    let path = std::env::var("GPN_SIGNER_FILE")
        .ok()
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let home = std::env::var("HOME").ok()?;
            let p = std::path::PathBuf::from(format!("{home}/.gpn/keystore.json"));
            p.exists().then_some(p)
        });
    let path = path?;
    match gpn_agent::firstrun::read_keystore(&path) {
        Ok(ks) => match Sr25519Signer::from_uri(&ks.mnemonic) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!(
                    "[heartbeat] keystore {} cannot sign: {e} — push disabled",
                    path.display()
                );
                None
            }
        },
        Err(e) => {
            eprintln!(
                "[heartbeat] keystore {} unreadable: {e} — push disabled",
                path.display()
            );
            None
        }
    }
}

/// Row 443: a local PQ keystore can disagree with the chain (a leftover key
/// from another ceremony or machine). `Sr25519Signer::from_uri` trusts the
/// local `pq-rekey.json`; when `PqAccounts::AuthorisedKeys(account)` names a
/// different key, every signed heartbeat is rejected `bad signature or
/// unregistered account` forever (box 3, 23,533 rejections over 3 days).
/// Compare once before the push loop starts; on a definite mismatch, fall
/// back to the sr25519 overlap and log it loudly.
fn reconcile_push_signer_pq_key(signer: &mut Sr25519Signer, endpoint: &str) {
    if !signer.has_pq_key() || signer.is_pq_native() {
        return;
    }
    let account = signer.public_key();
    let key_hex = format!(
        "0x{}",
        hex::encode(gpn_agent::pq::authorised_key_storage_key(&account))
    );
    let Some(res) = rpc_call(endpoint, "state_getStorage", json!([key_hex])) else {
        // Chain RPC unreachable at startup: keep current behaviour (the push
        // loop reports the AP rejection) rather than strip a key we could
        // not check.
        return;
    };
    let authorised: Option<(u8, u8, Vec<u8>)> = match res.as_str() {
        Some(h) if !h.trim().is_empty() => {
            let bytes = match hex::decode(h.trim().trim_start_matches("0x")) {
                Ok(b) if !b.is_empty() => b,
                _ => return,
            };
            match gpn_agent::pq::parse_authorised_key(&bytes) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!(
                        "[heartbeat] WARNING: AuthorisedKeys(account) unreadable ({e}) \
                         — keeping the local PQ key"
                    );
                    return;
                }
            }
        }
        _ => None,
    };
    let auth_ref = authorised
        .as_ref()
        .map(|(sch, slt, pk)| (*sch, *slt, pk.as_slice()));
    let before = signer.pq_key_ss58().unwrap_or_default();
    if signer.drop_unauthorised_pq_key(auth_ref) {
        let chain = authorised
            .as_ref()
            .map(|(sch, slt, pk)| {
                gpn_agent::pq::ss58(&gpn_agent::pq::pq_account_id(*sch, *slt, pk))
            })
            .unwrap_or_else(|| "none".to_string());
        eprintln!(
            "[heartbeat] PQ KEYSTORE MISMATCH (row 443): local PQ key {before} is not \
             PqAccounts::AuthorisedKeys({}) (chain={chain}) — falling back to the sr25519 \
             overlap so this provider still serves. Restore the authorised pq-keystore.json \
             (or re-authorise this key on chain).",
            gpn_agent::provider_heartbeat::pubkey_to_ss58(&account)
        );
    }
}

fn resolve_push_signer(args: &[String], endpoint: &str) -> Option<Sr25519Signer> {
    let mut signer = resolve_push_signer_local(args)?;
    reconcile_push_signer_pq_key(&mut signer, endpoint);
    Some(signer)
}

/// One signed POST to `<AP>/provider/heartbeat`.
///
/// Non-2xx responses are errors (the loop logs them and retries); a 429 is the
/// AP's rate limiter doing its job and is not treated as fatal either.
#[allow(clippy::too_many_arguments)]
fn push_once(
    client: &reqwest::blocking::Client,
    ap_url: &str,
    signer: &Sr25519Signer,
    address: &str,
    peer: &P2pInfo,
    mut models: Vec<String>,
    vram_mb: u64,
    capacity: u64,
    active_jobs: u64,
    started_at: u64,
) -> Result<(), String> {
    models.truncate(gpn_agent::provider_heartbeat::MAX_MODELS);
    let mut multiaddrs = peer.multiaddrs.clone();
    multiaddrs.truncate(gpn_agent::provider_heartbeat::MAX_MULTIADDRS);
    let mut hb = gpn_agent::provider_heartbeat::Heartbeat {
        peer_id: peer.peer_id.clone(),
        address: address.to_string(),
        multiaddrs,
        models,
        vram_mb,
        capacity,
        active_jobs,
        started_at,
        // SPEC 47: publish the tier the node proved at startup. A leaf has
        // already had its multiaddrs cleared by `apply_dial`, so this can
        // never advertise a dialable address for a leaf.
        reachability: Some(peer.reachability.clone()),
        gateway: if peer.gateway { Some(true) } else { None },
        // #201: the build goes on the signed heartbeat too, so a push-only box
        // (one that never serves `/status` to the AP) is still identifiable.
        version: Some(gpn_agent::firstrun::build_version().to_string()),
        git_sha: gpn_agent::firstrun::git_sha_opt().map(str::to_string),
        // Row 351: an unreadable card is published with its reason, so the
        // directory can say why this box shows no VRAM.
        gpu_condition: gpn_agent::gpu::last_condition().map(|c| c.sentence()),
        // Row 450 phase 4: this node's own access-point token (self-minted on
        // the AP's first boot). Published so the directory can hand each
        // node's token to the site proxy. Never generates one here.
        ap_token: gpn_agent::ap_token::existing(),
        ts: now_secs(),
        sig: String::new(),
    };
    gpn_agent::provider_heartbeat::sign_in_place(signer, &mut hb);
    let url = format!("{}/provider/heartbeat", ap_url.trim_end_matches('/'));
    let res = client
        .post(&url)
        .json(&hb)
        .send()
        .map_err(|e| format!("POST {url}: {e}"))?;
    let code = res.status().as_u16();
    if code == 200 || code == 204 {
        Ok(())
    } else {
        // Row 451: keep the AP's refusal body. It names the reason and the
        // action (e.g. `{"error":"unregistered","action":"run gpn_register
        // --entry"}`), so the journal line and `/status` can carry both.
        let body = res.text().unwrap_or_default();
        let body = body.trim();
        if body.is_empty() {
            Err(format!("POST {url}: AP returned {code}"))
        } else {
            Err(format!("POST {url}: AP returned {code}: {body}"))
        }
    }
}

fn main() {
    if let Err(e) = run_main() {
        let detail = format!("the provider heartbeat/status server could not start: {e}");
        let kind = gpn_agent::exit_report::kind_for_text(&detail);
        gpn_agent::exit_report::fatal(
            kind,
            detail,
            "run `gpn_node --diagnose`; the usual cause is another process holding port 8093 \
             (LISTEN / GPN_LISTEN), or a chain RPC that never answers (GPN_ENDPOINT)",
        );
    }
}

fn run_main() -> Result<(), Box<dyn std::error::Error>> {
    // Item 272: start the warm-up window at process start, not at the first
    // `/status` request.
    let _ = process_start();
    let args: Vec<String> = std::env::args().collect();
    let listen = opt(&args, "--listen")
        .or_else(|| std::env::var("LISTEN").ok())
        .unwrap_or_else(|| "0.0.0.0:8093".into());
    let address = opt(&args, "--address")
        .or_else(|| std::env::var("ADDRESS").ok())
        .unwrap_or_default();
    let operator_gflops: u64 = opt(&args, "--gflops")
        .or_else(|| std::env::var("GFLOPS").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let models_csv = opt(&args, "--models")
        .or_else(|| std::env::var("MODELS").ok())
        .unwrap_or_else(|| "llama3.2:1b".into());
    let capacity: u64 = opt(&args, "--capacity")
        .or_else(|| std::env::var("CAPACITY").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let active: u64 = opt(&args, "--active")
        .or_else(|| std::env::var("ACTIVE").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let ollama = opt(&args, "--ollama")
        .or_else(|| std::env::var("GPN_OLLAMA").ok())
        .unwrap_or_else(|| "http://127.0.0.1:11434".into());
    // Peer-id publication: read the local node's libp2p identity over RPC so
    // the public directory can publish this provider as a dialable peer. The
    // node RPC defaults to the same box (`ws://127.0.0.1:9944`); a remote
    // endpoint can be given with `GPN_ENDPOINT` / `--endpoint`.
    let endpoint = opt(&args, "--endpoint")
        .or_else(|| std::env::var("GPN_ENDPOINT").ok())
        .unwrap_or_else(|| "ws://127.0.0.1:9944".into());
    // Identity RPC — the node that serves THIS provider's p2p port. Kept
    // separate from `--endpoint` because the chain RPC is often remote while
    // the peer id is inherently local (2026-10-23: box1 read the seed node's
    // identity through `GPN_ENDPOINT` and published an undialable multiaddr).
    let node_endpoint = opt(&args, "--node-endpoint")
        .or_else(|| std::env::var("GPN_NODE_ENDPOINT").ok())
        .unwrap_or_else(|| "ws://127.0.0.1:9944".into());
    // The address peers should dial — REQUIRED for a box behind NAT that
    // listens on 0.0.0.0. Accepts a multiaddr (`/ip4/1.2.3.4/tcp/30333`) or
    // `host:port`.
    let public_addr = opt(&args, "--public-addr").or_else(|| std::env::var("GPN_PUBLIC_ADDR").ok());
    // Referral code (data collection only): read from the node's write-once
    // file so a restart with a different env cannot change it. `GPN_REF` is
    // accepted as a boot-time fallback for a hand-run heartbeat, but the file
    // wins once it exists. An invalid value is dropped with a warning — the
    // heartbeat must never fail because of it.
    let referral_path = gpn_agent::referral::default_path();
    let referral_code = match gpn_agent::referral::read(&referral_path) {
        Some(code) => match publishable_referral(&code) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!(
                    "[referral] ignoring {}: {e} (fix or remove the file)",
                    referral_path.display()
                );
                None
            }
        },
        None => std::env::var("GPN_REF")
            .ok()
            .and_then(|raw| match publishable_referral(&raw) {
                Ok(c) => Some(c),
                Err(e) => {
                    eprintln!("[referral] ignoring GPN_REF: {e}");
                    None
                }
            }),
    };
    // The REFERRER's address, written beside the code by the installer. Only a
    // derived code can be checked against it, and only when it parses as an
    // account; a legacy code publishes the code alone.
    let referral_address =
        gpn_agent::referral::read(&gpn_agent::referral::address_path(&referral_path))
            .filter(|a| gpn_agent::firstrun::ss58_to_public(a).is_ok());
    if let Some(c) = referral_code.as_deref() {
        match referral_address.as_deref() {
            Some(a) => println!("[referral] publishing ref={c} ref_address={a}"),
            None => println!("[referral] publishing ref={c}"),
        }
    }
    // Job-type capabilities this node serves. A GPN node serves EVERY job type
    // by design ("one GPU, one job" = one job *at a time*, mutual exclusion —
    // NOT a limit on job types). Advertised so the scheduler can route
    // LLM/image/video/ML/fine-tune jobs here. Filtered to what this box
    // actually runs (a constrained box may opt a provider out).
    let caps_default = "LLMInference,ImageGeneration,VideoGeneration,MLInference,FineTuning";
    let capabilities_csv = opt(&args, "--capabilities")
        .or_else(|| std::env::var("CAPABILITIES").ok())
        .unwrap_or_else(|| caps_default.into());
    // Real compute economics for the rate card:
    //   --tok-per-s          the provider's MEASURED throughput (tokens/sec)
    //   --owner-cost-usd-hr  the provider's own cost/hr ($/kWh + amortized GPU)
    let tok_per_s: f64 = opt(&args, "--tok-per-s")
        .or_else(|| std::env::var("GPN_TOK_PER_S").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(40.0);
    let owner_cost_usd_hr: f64 = opt(&args, "--owner-cost-usd-hr")
        .or_else(|| std::env::var("GPN_OWNER_COST_USD_HR").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.03);
    // Memory bandwidth (GB/s) — the other half of the roofline. A hardware spec
    // that we CANNOT measure, so it is operator-declared or unknown (0). The
    // old default was a hardcoded 250.0, which is a number from somebody else's
    // card: it made every box look like the same machine on the rate card.
    let mem_bw_gbps: Option<f64> = opt(&args, "--mem-bw-gbps")
        .or_else(|| std::env::var("GPN_MEM_BW_GBPS").ok())
        .and_then(|s| s.parse().ok());
    if mem_bw_gbps.is_none() {
        eprintln!(
            "[status] mem_bw_gbps=0 (not measurable — pass --mem-bw-gbps/GPN_MEM_BW_GBPS with \
             this card's spec; 0 means unknown, never a default borrowed from another box)"
        );
    }
    // Hardware capability (item 14): advertise VRAM/RAM so a job's `min_vram_mb`/
    // `min_ram_mb` floor can be enforced *off-chain* by the scheduler. 0 =
    // unknown (explicitly NOT filtered against, so pre-item-14 boxes keep working).
    // `Some` here = operator override; `None` = re-measured every HARDWARE_TTL.
    let hw_spec = HardwareSpec {
        vram_mb: opt(&args, "--vram-mb")
            .or_else(|| std::env::var("VRAM_MB").ok())
            .and_then(|s| s.parse().ok()),
        ram_mb: opt(&args, "--ram-mb")
            .or_else(|| std::env::var("RAM_MB").ok())
            .and_then(|s| s.parse().ok()),
        gpu_class: opt(&args, "--gpu-class").or_else(|| std::env::var("GPU_CLASS").ok()),
        tflops: opt(&args, "--tflops")
            .or_else(|| std::env::var("TFLOPS").ok())
            .and_then(|s| s.parse().ok()),
    };
    // Boot measurement (also warms the cache and logs anything unmeasurable).
    let boot_hw = resolve_hardware(&hw_spec);
    let mem_bw: f64 = mem_bw_gbps.unwrap_or(0.0);
    let models: Vec<String> = models_csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let capabilities: Vec<String> = capabilities_csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    // Row 222: the advertisement is a matrix — word → models — not a flat
    // capability list. It is DERIVED here from the two things the operator
    // already states (`--models`, `--capabilities`), so a box cannot advertise a
    // word it has no model for: each word gets exactly the models this box
    // listed whose family serves it (jobkind::model_kind), and the words come
    // from the capabilities. `limits` is declared per word by the operator
    // (`--task-limits-json`, opaque to the AP which enforces them server-side).
    let advertised_words: Vec<&'static str> = {
        let mut w: Vec<&'static str> = Vec::new();
        for cap in &capabilities {
            for t in gpn_agent::tasks::tasks_for_capability(cap) {
                if t.endpoint.is_some() && !w.contains(&t.word) {
                    w.push(t.word);
                }
            }
        }
        w
    };
    // Rebuilt per request from the LIVE model list (see the handler), because
    // the AP routes on `models_now`, not on what the box had at boot.
    fn task_matrix_now(
        models: &[String],
        advertised_words: &[&'static str],
    ) -> std::collections::BTreeMap<&'static str, Vec<String>> {
        let mut m: std::collections::BTreeMap<&'static str, Vec<String>> =
            std::collections::BTreeMap::new();
        for model in models {
            let Some(kind) = gpn_agent::jobkind::model_kind(model) else {
                continue;
            };
            let Some(word) = gpn_agent::tasks::word_for_kind(kind) else {
                continue;
            };
            if advertised_words.contains(&word) {
                m.entry(word).or_default().push(model.clone());
            }
        }
        m
    }
    let task_limits: serde_json::Value = opt(&args, "--task-limits-json")
        .or_else(|| std::env::var("GPN_TASK_LIMITS_JSON").ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));

    let server = Server::http(&listen).map_err(|e| format!("cannot bind {listen}: {e}"))?;

    // ── Push heartbeat (NAT-friendly liveness) ────────────────────────────────
    // The AP's 5 s `/status` poll only reaches a provider with an inbound port.
    // This loop POSTs a SIGNED heartbeat outbound every ~10 s, so a box behind
    // NAT is still counted as serving. Unset/0 disables it; failures are
    // non-fatal and never stop the status server.
    let push_settings = gpn_agent::provider_heartbeat::PushSettings::from_env();
    let push_ap_url = gpn_agent::assign_pull::ap_url_from_env()
        .url()
        .map(str::to_string);
    let push_signer = if push_settings.enabled {
        resolve_push_signer(&args, &endpoint)
    } else {
        None
    };
    let push_address = match &push_signer {
        None => None,
        Some(s) => {
            let derived = gpn_agent::provider_heartbeat::pubkey_to_ss58(&s.public_key());
            if address.is_empty() {
                Some(derived)
            } else {
                match gpn_agent::provider_heartbeat::ss58_to_pubkey(&address) {
                    Some(pk) if pk == s.public_key() => Some(address.clone()),
                    _ => {
                        eprintln!(
                            "[heartbeat] --address {} does not belong to the signer key — push disabled",
                            gpn_agent::provider_heartbeat::abbreviated(&address)
                        );
                        None
                    }
                }
            }
        }
    };
    // #W49: shared with `/status` so a provider that is not landing says why.
    let push_state: PushState = std::sync::Arc::new(std::sync::Mutex::new(None));
    let disable_push = |reason: &str, detail: String| {
        eprintln!("[heartbeat] {detail}");
        if let Ok(mut g) = push_state.lock() {
            *g = Some(PushBlocked {
                reason: reason.to_string(),
                detail,
                retry_at: 0,
                action: None,
            });
        }
    };
    if !push_settings.enabled {
        disable_push(
            "push-disabled",
            "push disabled (GPN_HEARTBEAT_PUSH)".to_string(),
        );
    } else if push_signer.is_none() {
        disable_push(
            "push-disabled-no-signer",
            "no signer available (GPN_SIGNER / GPN_SIGNER_FILE) — push disabled, \
             this node is poll-only (inbound :8093 required to be counted)"
                .to_string(),
        );
    } else if push_ap_url.is_none() {
        disable_push(
            "push-disabled-no-ap-url",
            "no access point URL (GPN_AP_URL=) — push disabled".to_string(),
        );
    }
    if let (Some(ap), Some(signer), Some(addr)) = (
        push_ap_url.clone(),
        push_signer.clone(),
        push_address.clone(),
    ) {
        let node_endpoint = node_endpoint.clone();
        let public_addr = public_addr.clone();
        let ollama = ollama.clone();
        let fallback_models = models.clone();
        let hw_spec = hw_spec.clone();
        let settings = push_settings.clone();
        let interval = settings.interval_secs;
        let state = push_state.clone();
        eprintln!(
            "[heartbeat] push enabled — ap={ap} interval={interval}s (±{}s jitter)",
            gpn_agent::provider_heartbeat::JITTER_SECS
        );
        std::thread::spawn(move || {
            let client = match reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()
            {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("[heartbeat] cannot build HTTP client: {e} — push disabled");
                    return;
                }
            };
            let started_at = now_secs();
            let mut refused_since: Option<std::time::Instant> = None;
            let mut last_refused_report: Option<std::time::Instant> = None;
            gpn_agent::provider_heartbeat::run_push_loop(
                &settings,
                None,
                || {
                    let Some(peer) = p2p_info(&node_endpoint, public_addr.as_deref()) else {
                        // The node RPC may still be starting up. Not fatal; the
                        // loop's once-a-minute error log keeps it visible.
                        return Err(
                            "no local libp2p identity yet (node RPC unreachable)".to_string()
                        );
                    };
                    let hw = resolve_hardware(&hw_spec);
                    let (models_now, _) = ollama_models(&ollama, &fallback_models);
                    let models_now = vram_filter_logged(&models_now, hw.vram_mb);
                    // #W49: record WHY the last push failed, so `/status` can
                    // say "ap-rejected-unregistered (retry in 4m)" instead of
                    // staying silent. Cleared the moment one push lands.
                    let attempt = push_once(
                        &client, &ap, &signer, &addr, &peer, models_now, hw.vram_mb, capacity,
                        active, started_at,
                    );
                    if let Ok(mut g) = state.lock() {
                        *g = match &attempt {
                            Ok(()) => None,
                            Err(e) => Some(PushBlocked {
                                reason: classify_push_failure(e).to_string(),
                                detail: e.clone(),
                                retry_at: now_secs().saturating_add(interval),
                                action: ap_refusal_fields(e).1,
                            }),
                        };
                    }
                    // Row 446: a heartbeat refused/unreachable for REFUSED_SECS
                    // leaves a connect-report — queued locally first, then sent
                    // to `<AP>/api/node-report`; retried at most every 30 min.
                    match &attempt {
                        Ok(()) => refused_since = None,
                        Err(e) => {
                            let since = *refused_since.get_or_insert_with(std::time::Instant::now);
                            let held = since.elapsed().as_secs();
                            let due = last_refused_report
                                .map(|t| t.elapsed() >= Duration::from_secs(1800))
                                .unwrap_or(true);
                            if gpn_agent::connect_report::trigger_for(0, held)
                                == Some("heartbeat-refused")
                                && due
                            {
                                last_refused_report = Some(std::time::Instant::now());
                                match emit_heartbeat_refused_report(
                                    &client, &ap, &addr, e, started_at,
                                ) {
                                    Ok(()) => eprintln!(
                                        "[heartbeat] connect-report sent (heartbeat-refused held {held}s)"
                                    ),
                                    Err(err) => eprintln!(
                                        "[heartbeat] connect-report QUEUED locally: {err}"
                                    ),
                                }
                            }
                        }
                    }
                    attempt
                },
                std::thread::sleep,
            );
        });
    }
    // #65: `gflops` is what the access point routes on, so advertise the CHAIN's
    // attested value (capped by `--gflops`) instead of a hand-typed number.
    let boot_chain = if address.is_empty() {
        gpn_agent::strict::Strict::Known(None)
    } else {
        attested_gflops(&endpoint, &address)
    };
    let boot_chain_gflops: Option<u64> = boot_chain.clone().into_option().flatten();
    let (gflops, gflops_source) = advertised_gflops(operator_gflops, boot_chain.clone());
    // #93: prefer "attested-idle" when the value is one this box measured on an
    // idle GPU (state file written by the provider at attestation time).
    let gflops_source = {
        let mut meta = json!({});
        attach_attest_conditions(&mut meta, gflops, boot_chain_gflops, gflops_source);
        meta["gflops_source"]
            .as_str()
            .unwrap_or(gflops_source)
            .to_string()
    };
    println!("GPN provider heartbeat on http://{listen} — address={address} gflops={gflops} ({gflops_source}) models={:?} active={active}/{capacity} capabilities={:?}", models, capabilities);
    print_compute_unit();
    println!(
        "[status] hardware: vram_mb={} ram_mb={} gpu_class={} tflops={} mem_bw_gbps={} (re-measured every {}s)",
        boot_hw.vram_mb,
        boot_hw.ram_mb,
        boot_hw.gpu_class,
        boot_hw.tflops,
        mem_bw,
        HARDWARE_TTL.as_secs()
    );
    // Identity source, logged once at startup: with this line alone an operator
    // can answer "which node am I publishing?" — the question that took hours
    // on box1, where `peer_id` belonged to the seed node.
    println!("[status] identity RPC = {node_endpoint} (chain RPC = {endpoint})");
    if !endpoint_is_loopback(&node_endpoint) {
        eprintln!(
            "[status] WARNING: identity RPC {node_endpoint} is NOT loopback. The published \
             peer_id will be THAT node's identity, and every multiaddr we emit will be dialled \
             as that peer on this host's IP. Point --node-endpoint/GPN_NODE_ENDPOINT at this \
             box's own node (ws://127.0.0.1:9944) unless the node really is remote."
        );
    }
    match rpc_call(&node_endpoint, "system_localPeerId", json!([]))
        .and_then(|v| v.as_str().and_then(normalize_peer_id))
    {
        Some(id) => println!("[status] peer_id={id} (from node RPC {node_endpoint})"),
        None => eprintln!(
            "[status] ERROR: node RPC {node_endpoint} did not answer system_localPeerId — \
             /status will publish peer_id=null and multiaddrs=[] until it does (a cached or \
             guessed id would be undialable, which is worse than none)"
        ),
    }
    if gflops == 0 {
        // Item 5: a 0 here reaches the marketplace as "no compute". Say so at
        // boot instead of letting a silent 0 look like a healthy heartbeat.
        eprintln!(
            "⚠ gflops=0: this heartbeat advertises NO compute throughput. The access point's \
             min_gflops filter will only route jobs that require none, and the on-chain \
             attestation tier is Bronze-0. Either let the provider attest (it measures and \
             submits on startup when the record is missing/stale) or measure it yourself \
             (`gpn_agent --attest` prints the measured FP32 GFLOPS) and pass it with \
             --gflops/GFLOPS, or set GPN_GFLOPS. If the measurement itself returns 0, the \
             OpenCL/CUDA device could not be opened — check the provider log for \
             'measure_gflops failed'."
        );
    }
    if !models.is_empty() {
        let usable = vram_filter_logged(&models, boot_hw.vram_mb);
        if usable.len() != models.len() {
            println!(
                "[models] advertising {}/{} configured model(s) after the VRAM gate (vram={} MiB)",
                usable.len(),
                models.len(),
                boot_hw.vram_mb
            );
        }
    }

    // Item #43: warn LOUDLY at startup if the filesystem holding our data is
    // nearly full — a full disk silently halts the chain (2026-10-19 ENOSPC
    // block-persist failure). 0 = unknown, never treated as full.
    let disk_path = std::env::var("GPN_DATA_DIR")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    let boot_disk = disk_space(&disk_path);
    if let Some(pct) = boot_disk.free_percent() {
        if pct < LOW_DISK_PERCENT {
            eprintln!(
                "⚠ LOW DISK: {pct}% free on {disk_path} ({} MiB of {} MiB) — below {LOW_DISK_PERCENT}%; the chain will halt if this reaches 0 (see docs/run-a-node.md \"Disk headroom\")",
                boot_disk.free_mb, boot_disk.total_mb
            );
        }
    }

    let hdr = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    for req in server.incoming_requests() {
        // A query string is not part of the path. `tiny_http` hands us the raw
        // request target, so an exact `== "/status"` match 404s any caller
        // that appends one (`/status?ts=1`, a monitor's cache-buster) — and
        // this route is what the access point polls to decide whether this box
        // is reachable at all. Strip the query once, here.
        let path = request_path(req.url());
        let (body, code) = match (req.method(), path) {
            (Method::Get, "/status") => {
                // Hardware is re-measured at most every HARDWARE_TTL — never
                // carried over from a previous machine/process lifetime.
                let hw_now = resolve_hardware(&hw_spec);
                let (models_now, can_pull) = ollama_models(&ollama, &models);
                // Item 3: never advertise a model this box's VRAM cannot hold —
                // the access point routes on `models`, so an unfittable entry is
                // a promise the box will OOM on.
                let models_now = vram_filter_logged(&models_now, hw_now.vram_mb);
                let task_models_now = task_matrix_now(&models_now, &advertised_words);
                // Item 272: which models Ollama has IN MEMORY right now, and —
                // while this process is inside its post-restart window with none
                // of the served models resident — the `warming` claim the AP
                // turns into a retryable `not ready` instead of a 10 s timeout.
                // The read never blocks `/status` (see `answer_opt`), and an
                // unread `/api/ps` publishes no `loaded_models` and no
                // `warming` claim at all rather than a false "cold".
                let loaded_now = ollama_loaded(&ollama);
                let warming = warming_now(
                    process_start().elapsed(),
                    &models_now,
                    loaded_now.as_deref(),
                );
                // Item #43: report free space so a monitor can alert before
                // ENOSPC silently halts block production. 0/null = unknown.
                let disk = disk_space(
                    &std::env::var("GPN_DATA_DIR")
                        .or_else(|_| std::env::var("HOME"))
                        .unwrap_or_else(|_| ".".into()),
                );
                // #65: re-resolve per request so a provider that re-attests
                // while this heartbeat runs is picked up without a restart; the
                // value never exceeds what the chain will accept. Row 414: the
                // read is behind a non-blocking cache — the raw call retries 3×
                // at 1500 ms and blocked every poll for 5.1 s on a stalled RPC.
                let chain_now = if address.is_empty() {
                    gpn_agent::strict::Strict::Known(None)
                } else {
                    cached_attested_gflops(&endpoint, &address)
                };
                let chain_known: Option<u64> = chain_now.clone().into_option().flatten();
                let (gflops_now, gflops_src) =
                    advertised_gflops(operator_gflops, chain_now.clone());
                let mut body = json!({
                    "address": address, "gflops": gflops_now, "models": models_now,
                    "can_pull": can_pull, "active": active, "capacity": capacity.max(1),
                    "capabilities": capabilities,
                    // Row 222: the same advertisement as a matrix — the words this
                    // box serves and the models it will serve each one with. The
                    // AP routes on this (and refuses a model pinned to another
                    // word); `capabilities` above stays for older readers.
                    "tasks": advertised_words,
                    "task_models": task_models_now,
                    "limits": task_limits,
                    "tok_per_s": tok_per_s, "owner_cost_usd_hr": owner_cost_usd_hr,
                    "mem_bw_gbps": measured_f64(mem_bw),
                    "vram_mb": measured_u64(hw_now.vram_mb),
                    // Row 351: an unreadable card is named, never a bare dash.
                    // `null` = the card was read (or no vendor tool exists);
                    // the sentence says driver vs module and the fix.
                    "gpu_condition": gpu_condition_json(),
                    "ram_mb": measured_u64(hw_now.ram_mb),
                    "gpu_class": hw_now.gpu_class, "tflops": hw_now.tflops,
                    "disk_free_mb": disk.free_mb, "disk_total_mb": disk.total_mb,
                    "disk_free_pct": disk.free_percent()
                });
                // #201: publish which build this is. An operator's box — or one
                // we are not allowed to log into — must answer "is it up to
                // date?" from network-visible data alone.
                attach_build(&mut body);
                // Item 272: the loaded set as a fact, and the warm-up claim that
                // depends on it. Absent `loaded_models` = "not read" (unknown),
                // which is distinct from `[]` = "nothing resident".
                if let Some(loaded) = &loaded_now {
                    body["loaded_models"] = json!(loaded);
                }
                body["warming"] = json!(warming);
                // #93: measurement conditions (samples, spread, "attested-idle"
                // provenance, stale-record warning) — so a low number can be
                // told apart from one taken under contention.
                attach_attest_conditions(&mut body, gflops_now, chain_known, gflops_src);
                // A failed chain read is stated, never smoothed over: the
                // router must be able to tell "this box has no attestation"
                // from "this box's attestation was not read".
                if let gpn_agent::strict::Strict::Unknown(reason) = &chain_now {
                    body["chain_attestation"] = json!("unknown");
                    body["chain_read_error"] = json!(reason);
                }
                // Peer-id publication: read from THIS box's node, through the
                // RPC field cache (row 402). On a cold cache or a failed read
                // the fields are published empty (null / []) — never a cached
                // value from a different identity.
                attach_p2p(
                    &mut body,
                    cached_p2p_info(&node_endpoint, public_addr.as_deref()).as_ref(),
                );
                // #W78: this node's own peer count, via the RPC field cache
                // (row 402): a stalled node RPC must not block `/status`, and
                // the number still refreshes every 5 s.
                attach_peers(&mut body, cached_peer_count(&node_endpoint));
                // Referral attribution: the AP records this once, per provider
                // address. Omitted (not null) when unset — an old node's
                // `/status` must stay byte-identical.
                // #157: did this node repair itself after landing on a fork?
                // Read from the ledger `gpn_snapshot heal` writes; `null` (never
                // `false`) when that ledger cannot be read.
                attach_fork_recovery(&mut body, &read_fork_recovery(&recovery_state_path()));
                attach_referral(
                    &mut body,
                    referral_code.as_deref(),
                    referral_address.as_deref(),
                );
                // #W49: "not serving" must stop looking identical to "broken".
                // Omitted when the push lane is healthy (byte-identical JSON).
                let blocked = push_state.lock().ok().and_then(|g| g.clone());
                attach_blocked_reason(&mut body, blocked.as_ref(), now_secs());
                // #203: "is this box behind, and if so why isn't it updating?"
                // must be answerable from the network, not only from a log on
                // the box. Omitted when the last attempt succeeded.
                attach_update_retry(&mut body, update_state_dir().as_deref(), now_secs());
                // Row 360: the PQ exposure metric, so the revealed-key share of
                // issuance is on the node page instead of only in a one-off report.
                // Omitted when this box never ran the metric (byte-identical for
                // an older box), `null` + error when the record is corrupt.
                attach_pq_exposure(
                    &mut body,
                    &read_pq_exposure(&pq_exposure_path()),
                    now_secs(),
                );
                (body, 200)
            }
            (Method::Get, "/health") => (json!({"status":"ok"}), 200),
            // `POST /assign` was REMOVED in #46 Phase 3 step 2. The access point
            // never pushes work: delivery is the provider's `GET /assignments`
            // long-poll on the AP itself, so a provider behind NAT/CGNAT needs no
            // inbound port. Keeping a "one release" no-op would preserve the exact
            // inbound surface (and the shared secret) the pull transport exists to
            // remove, so an old AP's push gets a real 404 and the job is picked up
            // by the poll (which is written before any delivery attempt).
            _ => (json!({"error":"not found"}), 404),
        };
        let _ = req.respond(
            Response::from_string(body.to_string())
                .with_header(hdr.clone())
                .with_status_code(code),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // The former `POST /assign` auth-gate tests were removed with the endpoint
    // itself (#46 Phase 3 step 2): the heartbeat no longer accepts assignments,
    // so there is nothing to authenticate — the pull endpoint on the AP is the
    // only delivery surface and it carries its own `GPN_ASSIGN_TOKEN` gate.

    use super::*;

    /// #175: the `:8093/status` handler must never make a request wait on a
    /// slow Ollama once it has a good inventory. Ladder: fresh ⇒ serve;
    /// stale ⇒ serve now + refresh behind; nothing ⇒ this request must read.
    #[test]
    fn the_models_read_is_decided_by_age_not_by_asking_ollama() {
        let now = Instant::now();
        let ttl = Duration::from_secs(10);
        assert_eq!(plan_models_read(None, now, ttl), ModelsRead::Cold);

        let fresh = Some((vec!["a:1b".to_string()], true, now - Duration::from_secs(3)));
        assert_eq!(
            plan_models_read(fresh.as_ref(), now, ttl),
            ModelsRead::Fresh(vec!["a:1b".to_string()], true)
        );

        // One second past the TTL is stale, and stale must NOT mean "block".
        let stale = Some((
            vec!["a:1b".to_string()],
            true,
            now - ttl - Duration::from_secs(1),
        ));
        assert_eq!(
            plan_models_read(stale.as_ref(), now, ttl),
            ModelsRead::Stale(vec!["a:1b".to_string()], true)
        );
    }

    /// Row 402: `/status` must not wait on a stalled node RPC. A cold cache
    /// answers `None` immediately (the caller publishes the field as absent)
    /// and the read happens on a background thread; a warm cache keeps serving
    /// through a failed refresh rather than blanking the field.
    #[test]
    fn a_stalled_rpc_field_read_never_blocks_the_status_request() {
        let cache: FieldCache<u64> = FieldCache::new();
        let t0 = Instant::now();
        let first = cache.get(t0, RPC_FIELD_TTL, || {
            std::thread::sleep(Duration::from_millis(2000));
            Some(7)
        });
        assert_eq!(first, None, "a cold read answers 'unknown', never waits");
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "the request path returned before the fetch could finish"
        );
        // The background thread stores when it eventually answers.
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let now = Instant::now();
            if let Some(n) = cache.get(now, RPC_FIELD_TTL, || unreachable!()) {
                assert_eq!(n, 7);
                break;
            }
            assert!(Instant::now() < deadline, "background refresh never stored");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Row 414: the chain-attestation read must never hold the `/status` loop.
    ///
    /// The socket here accepts and never answers — the exact shape measured on
    /// 0.3.105, where `/status` took 5.12 s per request once the attest TTL
    /// lapsed. The fix must answer promptly with "not read yet" and let the
    /// read finish on its own thread.
    #[test]
    fn a_stalled_chain_rpc_never_blocks_the_attestation_field() {
        use gpn_agent::strict::Strict;
        // A listener that accepts and never replies.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind blackhole");
        let port = listener.local_addr().unwrap().port();
        let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held_thread = held.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                held_thread.lock().unwrap().push(c);
            }
        });
        let endpoint = format!("http://127.0.0.1:{port}");
        let cache: FieldCache<Strict<Option<u64>>> = FieldCache::new();
        let t0 = Instant::now();
        let first = cached_attested_gflops_with(
            &cache,
            &endpoint,
            "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj",
            t0,
        );
        assert!(
            matches!(first, Strict::Unknown(_)),
            "a cold read answers 'not read yet', never a guess: {first:?}"
        );
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "/status waited {:?} on an unattested chain RPC — that is row 414",
            t0.elapsed()
        );
        // A value the chain already gave is served instantly and survives a
        // failed refresh (an unreachable RPC is not evidence gflops changed).
        // Fresh cache: the phase-1 read is still in flight on `cache`, and the
        // single-flight slot would swallow this store.
        let warm: FieldCache<Strict<Option<u64>>> = FieldCache::new();
        let t1 = Instant::now();
        assert_eq!(
            warm.get(t1, RPC_FIELD_TTL, || Some(Strict::Known(Some(188)))),
            None
        );
        let deadline = Instant::now() + Duration::from_secs(4);
        while warm.get(t1, RPC_FIELD_TTL, || unreachable!()) != Some(Strict::Known(Some(188))) {
            assert!(Instant::now() < deadline, "warm value never stored");
            std::thread::sleep(Duration::from_millis(20));
        }
        let stale_now = t1 + RPC_FIELD_TTL + Duration::from_secs(1);
        let started = Instant::now();
        let kept = cached_attested_gflops_with(&warm, &endpoint, "x", stale_now);
        assert_eq!(
            kept,
            Strict::Known(Some(188)),
            "a failed refresh must keep the last attested value"
        );
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "a stale-but-known value must not make the request wait"
        );
    }

    /// Row 402: a refresh that fails keeps the last good value — an unreachable
    /// RPC is not evidence that the identity or peer count changed.

    /// #175: a cold read failure is honest and not repeated on the next request.
    #[test]
    fn a_cold_read_failure_is_honest_and_not_repeated_on_the_next_request() {
        let cache = ModelsCache::new();
        let (models, can_pull) = cache.answer(Instant::now(), MODELS_TTL, || {
            (vec!["configured:1b".to_string()], false)
        });
        assert_eq!(models, vec!["configured:1b".to_string()]);
        assert!(!can_pull, "an unread inventory must not claim can_pull");
        // It is now cached, so the next request does not stall a second time.
        assert!(matches!(
            cache.plan(Instant::now(), MODELS_TTL),
            ModelsRead::Fresh(_, _)
        ));
    }

    /// #175: a failed refresh must never erase a real inventory — the names
    /// were measured, and a slow Ollama does not uninstall models. Only
    /// `can_pull` drops, which is the honest half.
    #[test]
    fn a_failed_refresh_keeps_the_measured_names_and_drops_only_can_pull() {
        let cache = ModelsCache::new();
        cache.store(
            vec!["qwen2.5:0.5b".to_string()],
            true,
            Instant::now() - MODELS_TTL - Duration::from_secs(5),
        );
        let (models, can_pull) = cache.answer(Instant::now(), MODELS_TTL, || {
            (vec!["fallback:1b".to_string()], false)
        });
        assert_eq!(models, vec!["qwen2.5:0.5b".to_string()]);
        assert!(
            can_pull,
            "the stale answer still carries its original claim"
        );
        // Give the background thread a moment, then check what it stored.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let last = cache.cached().expect("cache keeps a record");
            if !last.1 {
                assert_eq!(last.0, vec!["qwen2.5:0.5b".to_string()]);
                break;
            }
            assert!(Instant::now() < deadline, "refresh never stored a failure");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Item 272: the warm-up claim is a **fact about this box**, and every
    /// unknown fails open. A request may be refused only on a self-declared
    /// transient state — never because a field was missing or because ollama
    /// dropped an idle model after `keep_alive`.
    #[test]
    fn the_warming_claim_is_only_made_inside_the_window_and_only_when_cold() {
        let served = vec!["llama3.2:1b".to_string(), "qwen2.5:0.5b".to_string()];
        let empty: Vec<String> = vec![];
        let loaded = vec!["qwen2.5:0.5b".to_string()];

        // Inside the window, nothing resident ⇒ warming.
        assert!(warming_now(Duration::from_secs(2), &served, Some(&empty)));
        // Past the window ⇒ never claimed, even with nothing resident: an idle
        // unload is the load the network always paid, not a restart.
        assert!(!warming_now(WARMUP_WINDOW, &served, Some(&empty)));
        // A served model is resident ⇒ the box can answer ⇒ no claim.
        assert!(!warming_now(Duration::from_secs(2), &served, Some(&loaded)));
        // `/api/ps` never answered ⇒ unknown ⇒ no claim (fail open).
        assert!(!warming_now(Duration::from_secs(2), &served, None));
        // Nothing served ⇒ there is nothing to be cold about.
        assert!(!warming_now(Duration::from_secs(2), &empty, Some(&empty)));
    }

    /// Item 272: `/api/ps` is parsed as the loaded set, and a failed read is
    /// `None` (unknown) rather than an empty list ("nothing loaded").
    #[test]
    fn a_loaded_model_read_is_unknown_when_it_fails() {
        let (names, ok) = ollama_loaded_uncached("http://127.0.0.1:1");
        assert!(!ok, "an unreachable ollama is not a claim");
        assert!(names.is_empty());

        let stub = StubOllama::start_with_ps(
            vec!["qwen2.5:0.5b".to_string()],
            vec!["qwen2.5:0.5b".to_string()],
        );
        let (names, ok) = ollama_loaded_uncached(&stub.base());
        assert!(ok, "/api/ps answered");
        assert_eq!(names, vec!["qwen2.5:0.5b".to_string()]);
    }

    /// A stub Ollama whose `/api/tags` takes `delay` to answer — the shape that
    /// made all three local providers go blind at the same second.
    struct StubOllama {
        port: u16,
        hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl StubOllama {
        fn start(delay: Duration, models: Vec<String>) -> Self {
            Self::start_full(delay, models, Vec::new())
        }

        /// Item 272: `/api/tags` (installed) and `/api/ps` (resident) answer
        /// different lists, because they are different facts.
        fn start_with_ps(models: Vec<String>, loaded: Vec<String>) -> Self {
            Self::start_full(Duration::from_millis(0), models, loaded)
        }

        fn start_full(delay: Duration, models: Vec<String>, loaded: Vec<String>) -> Self {
            let server = tiny_http::Server::http("127.0.0.1:0").expect("bind stub ollama");
            let port = server.server_addr().to_ip().expect("ip addr").port();
            let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let tags_body = serde_json::json!({
                "models": models
                    .iter()
                    .map(|m| serde_json::json!({ "name": m }))
                    .collect::<Vec<_>>()
            })
            .to_string();
            let ps_body = serde_json::json!({
                "models": loaded
                    .iter()
                    .map(|m| serde_json::json!({ "name": m }))
                    .collect::<Vec<_>>()
            })
            .to_string();
            let (h, s) = (hits.clone(), stop.clone());
            let handle = std::thread::spawn(move || {
                while !s.load(std::sync::atomic::Ordering::SeqCst) {
                    match server.recv_timeout(Duration::from_millis(50)) {
                        Ok(Some(req)) => {
                            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            std::thread::sleep(delay);
                            let body = if req.url().starts_with("/api/ps") {
                                ps_body.clone()
                            } else {
                                tags_body.clone()
                            };
                            let _ = req.respond(tiny_http::Response::from_string(body));
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                hits,
                stop,
                handle: Some(handle),
            }
        }

        fn base(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn hits(&self) -> usize {
            self.hits.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for StubOllama {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    /// #175 acceptance: with a slow `/api/tags` and a stale cache, one `/status`
    /// request answers well inside the reader's 1500 ms budget, keeps the last
    /// known inventory, and still kicks off a refresh.
    #[test]
    fn a_slow_ollama_never_delays_a_status_that_has_a_last_good_answer() {
        let stub = StubOllama::start(Duration::from_millis(2500), vec!["slow:1b".to_string()]);
        let cache = ModelsCache::new();
        cache.store(
            vec!["good:1b".to_string()],
            true,
            Instant::now() - MODELS_TTL - Duration::from_secs(2),
        );
        let base = stub.base();
        let started = Instant::now();
        let (models, can_pull) = cache.answer(Instant::now(), MODELS_TTL, move || {
            ollama_models_uncached(&base, &[])
        });
        let elapsed = started.elapsed();
        assert_eq!(models, vec!["good:1b".to_string()]);
        assert!(can_pull);
        assert!(
            elapsed < Duration::from_millis(500),
            "/status waited {elapsed:?} on a 2500 ms Ollama — that is the #175 defect"
        );
        // The refresh really went out (it will time out at OLLAMA_TAGS_TIMEOUT_MS
        // — that is the failure path, and it must not blank the inventory).
        let deadline = Instant::now() + Duration::from_secs(3);
        while stub.hits() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(stub.hits() >= 1, "no background refresh was attempted");
        // The refresh will time out at OLLAMA_TAGS_TIMEOUT_MS; wait for it to
        // store that failure (it must keep the names and drop `can_pull`).
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let last = cache.cached().expect("record");
            assert_eq!(last.0, vec!["good:1b".to_string()]);
            if !last.1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "a timed-out refresh must not keep claiming can_pull"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// #175: the background refresh actually lands, and N concurrent polls cost
    /// **one** `/api/tags` call — the single-flight half.
    #[test]
    fn a_background_refresh_lands_and_is_single_flighted() {
        let stub = StubOllama::start(Duration::from_millis(100), vec!["fresh:7b".to_string()]);
        let cache = ModelsCache::new();
        cache.store(
            vec!["old:1b".to_string()],
            true,
            Instant::now() - MODELS_TTL - Duration::from_secs(2),
        );
        for _ in 0..4 {
            let base = stub.base();
            let (models, _) = cache.answer(Instant::now(), MODELS_TTL, move || {
                ollama_models_uncached(&base, &[])
            });
            assert_eq!(models, vec!["old:1b".to_string()], "stale answer served");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((models, can_pull, _)) = cache.cached() {
                if models == vec!["fresh:7b".to_string()] {
                    assert!(can_pull);
                    break;
                }
            }
            assert!(Instant::now() < deadline, "refresh never landed");
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            stub.hits(),
            1,
            "4 polls must single-flight to one /api/tags"
        );
    }

    /// #175: the reader's budget and the writer's must not be inverted again.
    ///
    /// The check itself is a **compile-time** assertion on purpose: if someone
    /// raises [`OLLAMA_TAGS_TIMEOUT_MS`] past the reader's budget the build
    /// fails, which is louder than a red test nobody reads. (CI caught the first
    /// version of this as `clippy::assertions_on_constants` — the lint was right:
    /// an `assert!` on two constants can never be a runtime observation. The
    /// fix was to make it a `const`, but it stayed inside `mod tests`, so only
    /// `--all-targets` builds compiled it — #182; it now lives at module scope.)
    ///
    /// The 1500 ms is `assign_pull::fetch_heartbeat`'s client timeout
    /// (`gpn-agent/src/assign_pull.rs:562`); it is a literal there, so this is a
    /// copy of that number, not a link to it — see #178.
    ///
    /// This test only has to show the constants it names are still the ones the
    /// reader and the writer use; the guard proves the inequality. (No
    /// `assert!` on the constants here — `clippy::assertions_on_constants` is
    /// right that a constant comparison is not a runtime observation, and CI
    /// runs it with `-D warnings`.)
    #[test]
    fn the_ollama_budget_fits_inside_the_reader_budget() {
        let _ = _OLLAMA_READER_BUDGET_GUARD;
    }

    /// 2026-11-14 (live): `GET /status?ts=1` answered 404 because the route was
    /// matched against the raw request target including the query. The AP polls
    /// this route to decide whether the box is reachable, so a proxy or monitor
    /// that appends anything would have made a healthy provider look down.
    #[test]
    fn the_query_string_is_not_part_of_the_route_path() {
        assert_eq!(request_path("/status"), "/status");
        assert_eq!(request_path("/status?ts=1"), "/status");
        assert_eq!(request_path("/health?cache=0"), "/health");
        assert_eq!(request_path("/status?"), "/status");
        // A query value containing `/` must not invent a path.
        assert_eq!(request_path("/status?next=/health"), "/status");
        // Unknown routes stay unknown — the fix must not turn 404s into 200s.
        assert_eq!(request_path("/modelz?x=1"), "/modelz");
    }

    /// Row 351: an unreadable card is published with its reason. `null` (the
    /// old shape) is indistinguishable from "not measured yet", so a
    /// driver/library mismatch left `/providers` showing a dash and no cause.
    #[test]
    fn an_unreadable_gpu_publishes_its_reason_not_a_bare_null() {
        gpn_agent::gpu::record_condition(Some(gpn_agent::gpu::GpuCondition {
            detail: "driver 580.196 vs module 580.178.04".to_string(),
            fix: "reboot, or reload the module".to_string(),
        }));
        let body = json!({
            "vram_mb": measured_u64(0),
            "gpu_condition": gpu_condition_json(),
        });
        assert!(body["vram_mb"].is_null());
        let s = body["gpu_condition"]
            .as_str()
            .expect("the condition is published, not null");
        assert_eq!(
            s,
            "gpu: unreadable — driver 580.196 vs module 580.178.04, reboot, or reload the module"
        );

        // A readable box clears it: `null`, never a stale sentence.
        gpn_agent::gpu::record_condition(None);
        assert!(gpu_condition_json().is_null());
    }

    /// #W48: an unmeasured hardware field must leave the JSON as `null`, not
    /// `0`. `0` was indistinguishable from a real measurement, so every Windows
    /// provider (which could not read `/proc/meminfo`) advertised `ram_mb: 0`
    /// and failed every `min_ram_mb` floor while looking healthy.
    #[test]
    fn unmeasured_hardware_publishes_null_not_zero() {
        let body = json!({
            "vram_mb": measured_u64(0),
            "ram_mb": measured_u64(0),
            "mem_bw_gbps": measured_f64(0.0),
        });
        assert!(body["vram_mb"].is_null(), "unmeasured vram must be null");
        assert!(body["ram_mb"].is_null(), "unmeasured ram must be null");
        assert!(
            body["mem_bw_gbps"].is_null(),
            "unmeasured mem_bw must be null"
        );

        // A real measurement still travels as a number (no behaviour change on
        // a box that can measure, incl. the new Windows path).
        let measured = json!({
            "vram_mb": measured_u64(16_303),
            "ram_mb": measured_u64(31_983),
            "mem_bw_gbps": measured_f64(272.0),
        });
        assert_eq!(measured["vram_mb"], json!(16_303));
        assert_eq!(measured["ram_mb"], json!(31_983));
        assert_eq!(measured["mem_bw_gbps"], json!(272.0));
    }

    /// #W48: every platform must agree on the "0 means unmeasured" contract,
    /// and the probe must never invent a number.
    /// #157: a node that has never healed says `false` — a real answer, and
    /// byte-identical in shape to the healed case so a reader never has to
    /// guess whether the field is absent because the box is old or clean.
    #[test]
    fn a_missing_recovery_ledger_publishes_false() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-157-status-missing-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("last-recovery.json");
        let mut body = json!({ "address": "5X" });
        attach_fork_recovery(&mut body, &read_fork_recovery(path.to_str().unwrap()));
        assert_eq!(body["recovered_from_fork"], json!(false));
        assert!(
            body.get("fork_recovery").is_none(),
            "a clean node carries no recovery record: {body}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #157: a healed node publishes the record — including `completed: false`,
    /// which is how an operator learns the import did not finish and the unit is
    /// still down. `true` means "a repair was attempted", not "the node is fine".
    #[test]
    fn a_healed_node_publishes_the_record_even_when_the_import_is_unfinished() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-157-status-healed-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("last-recovery.json");
        // Exactly the shape `gpn_snapshot heal` writes.
        std::fs::write(
            &path,
            serde_json::json!({
                "recovered_at": 1_791_000_000u64,
                "recovered_at_iso": "2026-11-10T16:00:00Z",
                "checkpoint_block": 279_000u64,
                "checkpoint_hash": "0xabc",
                "local_hash": "0xdef",
                "fork_dir": "/home/x/.gpn/chains-fork-1791000000",
                "snapshot": "/home/x/snapshot.tar.zst",
                "completed": false,
                "detail": "import failed: no space left on device"
            })
            .to_string(),
        )
        .unwrap();
        let mut body = json!({});
        attach_fork_recovery(&mut body, &read_fork_recovery(path.to_str().unwrap()));
        assert_eq!(body["recovered_from_fork"], json!(true));
        assert_eq!(body["fork_recovery"]["completed"], json!(false));
        assert_eq!(body["fork_recovery"]["checkpoint_block"], json!(279_000));
        assert_eq!(
            body["fork_recovery"]["detail"],
            json!("import failed: no space left on device")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #157: a ledger that exists but cannot be parsed is **unknown**, never
    /// `false`. Publishing `false` there would report a clean bill of health
    /// about a repair nobody could read — and would hide the one case that
    /// matters (a crash mid-recovery leaves a half-written record).
    #[test]
    fn an_unreadable_ledger_publishes_null_never_false() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-157-status-corrupt-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("last-recovery.json");
        std::fs::write(&path, "{\"recovered_at\": 12, \"trunc").unwrap();
        let mut body = json!({});
        attach_fork_recovery(&mut body, &read_fork_recovery(path.to_str().unwrap()));
        assert!(
            body["recovered_from_fork"].is_null(),
            "a corrupt ledger must not read as 'never healed': {body}"
        );
        assert!(
            body["fork_recovery_error"].is_string(),
            "the reader must be able to tell unknown from clean: {body}"
        );

        // Non-JSON and non-object bodies are the same answer, not a panic.
        std::fs::write(&path, "[]").unwrap();
        assert!(matches!(
            read_fork_recovery(path.to_str().unwrap()),
            ForkRecovery::Unknown(_)
        ));
        std::fs::write(&path, "not json at all").unwrap();
        assert!(matches!(
            read_fork_recovery(path.to_str().unwrap()),
            ForkRecovery::Unknown(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ram_probe_reports_a_plausible_total_or_zero() {
        let mb = detect_ram_mb();
        assert!(
            mb == 0 || mb >= 128,
            "a measured total of {mb} MiB is implausible — 0 is the only \
             allowed 'unknown' value"
        );
    }

    /// #W49: a provider the AP is rejecting must SAY so on `/status`.
    #[test]
    fn blocked_reason_names_the_ap_rejection_and_the_retry_window() {
        let b = PushBlocked {
            reason: classify_push_failure("POST http://ap/provider/heartbeat: AP returned 403")
                .to_string(),
            detail: "AP returned 403".to_string(),
            retry_at: 1_000 + 240,
            action: None,
        };
        assert_eq!(b.reason, "ap-rejected-unregistered");
        assert_eq!(
            blocked_reason_text(&b, 1_000),
            "not registered — ap-rejected-unregistered (retry in 4m)"
        );
        // Time passes → the window shrinks, never below 1m.
        assert_eq!(
            blocked_reason_text(&b, 1_200),
            "not registered — ap-rejected-unregistered (retry in 1m)"
        );
        assert_eq!(
            blocked_reason_text(&b, 5_000),
            "not registered — ap-rejected-unregistered (retry in 1m)"
        );
        let mut body = json!({"address": "5Abc"});
        attach_blocked_reason(&mut body, Some(&b), 1_000);
        assert_eq!(
            body["blocked_reason"],
            json!("not registered — ap-rejected-unregistered (retry in 4m)")
        );
        assert_eq!(body["blocked_detail"], json!("AP returned 403"));
        assert_eq!(body.get("blocked_action"), None);
    }

    /// Row 451: the AP's 403 body names the reason and the action; the node
    /// keeps both (journal line + `/status`) instead of a bare status code.
    #[test]
    fn an_ap_refusal_body_names_the_reason_and_action() {
        let err = "POST http://ap/provider/heartbeat: AP returned 403: \
                   {\"error\":\"unregistered\",\"reason\":\"not a registered provider\",\
                   \"action\":\"run gpn_register --entry (or restart the node)\"}";
        assert_eq!(classify_push_failure(err), "ap-rejected-unregistered");
        let (reason, action) = ap_refusal_fields(err);
        assert_eq!(reason.as_deref(), Some("not a registered provider"));
        assert_eq!(
            action.as_deref(),
            Some("run gpn_register --entry (or restart the node)")
        );
        // A body with only `error` still yields a reason, and no action.
        let (r2, a2) = ap_refusal_fields("POST http://ap/x: AP returned 400: {\"error\":\"bad\"}");
        assert_eq!(r2.as_deref(), Some("bad"));
        assert_eq!(a2, None);
        // No body at all: nothing invented.
        assert_eq!(ap_refusal_fields("AP returned 403"), (None, None));
        assert_eq!(ap_refusal_fields("AP returned 403: not json"), (None, None));
        let b = PushBlocked {
            reason: "ap-rejected-unregistered".to_string(),
            detail: err.to_string(),
            retry_at: 1_240,
            action,
        };
        let mut body = json!({"address": "5Abc"});
        attach_blocked_reason(&mut body, Some(&b), 1_000);
        assert_eq!(
            body["blocked_action"],
            json!("run gpn_register --entry (or restart the node)")
        );
    }

    /// A healthy push lane must leave `/status` byte-identical.
    #[test]
    fn a_healthy_push_lane_adds_nothing_to_status() {
        let mut body = json!({"address": "5Abc"});
        let before = body.to_string();
        attach_blocked_reason(&mut body, None, 1_000);
        assert_eq!(body.to_string(), before);
        assert_eq!(body.get("blocked_reason"), None);
    }

    /// #203: a box whose last update failed must say when it will try again and
    /// why it did not update — from the network, without reading its log.
    #[test]
    fn a_pending_update_retry_is_on_status_and_a_success_adds_nothing() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-203-status-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // No ledger → nothing published at all (byte-identical).
        let mut body = json!({"address": "5Abc"});
        let before = body.to_string();
        attach_update_retry(&mut body, Some(&dir), 1_000);
        assert_eq!(body.to_string(), before);

        // A failed attempt → the decline line, until when and why.
        let now = gpn_agent::update::now_unix();
        gpn_agent::update::record_attempt_outcome(
            &dir,
            "0.3.58",
            "boot-a",
            gpn_agent::update::OUTCOME_ROLLED_BACK,
            "abc",
            "0.3.58 did not come up (rpc did not answer within 360 s)",
        )
        .unwrap();
        let mut body = json!({"address": "5Abc"});
        attach_update_retry(&mut body, Some(&dir), now);
        assert_eq!(body["update_pending_version"], json!("0.3.58"));
        assert_eq!(body["update_attempts"], json!(1));
        let line = body["update_declined"].as_str().unwrap_or_default();
        assert!(line.starts_with("update declined until "), "{line}");
        assert!(line.contains("(last: 0.3.58 did not come up"), "{line}");

        // Once the clock has run out nothing is being declined — but the facts
        // (version, attempts, reason) stay visible.
        let mut body = json!({"address": "5Abc"});
        attach_update_retry(&mut body, Some(&dir), now + 86_400);
        assert_eq!(body.get("update_declined"), None);
        assert_eq!(body["update_attempts"], json!(1));

        // A success is the newest record → the fields disappear again.
        gpn_agent::update::record_attempt_outcome(
            &dir,
            "0.3.58",
            "boot-a",
            gpn_agent::update::OUTCOME_CONFIRMED,
            "abc",
            "",
        )
        .unwrap();
        let mut body = json!({"address": "5Abc"});
        let before = body.to_string();
        attach_update_retry(&mut body, Some(&dir), now);
        assert_eq!(body.to_string(), before, "a confirmed update adds nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each AP answer is a different operator action, so each gets its own slug.
    #[test]
    fn push_failures_are_classified_by_cause() {
        let cases = [
            (
                "POST http://ap/provider/heartbeat: AP returned 403",
                "ap-rejected-unregistered",
            ),
            (
                "POST http://ap/provider/heartbeat: AP returned 401",
                "ap-rejected-unregistered",
            ),
            (
                "POST http://ap/provider/heartbeat: AP returned 429",
                "ap-rate-limited",
            ),
            (
                "POST http://ap/provider/heartbeat: AP returned 503",
                "ap-lookup-pending",
            ),
            (
                "POST http://ap/provider/heartbeat: AP returned 500",
                "ap-server-error",
            ),
            (
                "no local libp2p identity yet (node RPC unreachable)",
                "node-rpc-unreachable",
            ),
            (
                "POST http://ap/provider/heartbeat: error sending request",
                "ap-unreachable",
            ),
        ];
        for (err, want) in cases {
            assert_eq!(classify_push_failure(err), want, "{err}");
        }
        // A disabled lane has no retry window, so the text carries none.
        let off = PushBlocked {
            reason: "push-disabled-no-signer".to_string(),
            detail: "no signer available".to_string(),
            retry_at: 0,
            action: None,
        };
        assert_eq!(blocked_reason_text(&off, 1_000), "push-disabled-no-signer");
    }

    #[test]
    fn status_json_gets_the_fields_when_the_rpc_answers() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let rpc = |method: &str| -> Option<Value> {
            match method {
                "system_localPeerId" => Some(json!(pid)),
                "system_localListenAddresses" => Some(json!([
                    "/ip4/0.0.0.0/tcp/30333",
                    "/ip4/127.0.0.1/tcp/30333"
                ])),
                _ => None,
            }
        };
        let info = p2p_info_from_rpc(&rpc, Some("/ip4/203.0.113.7/tcp/30333"));
        assert!(info.is_some());
        let mut body = json!({"address": "5Abc", "gflops": 1});
        attach_p2p(&mut body, info.as_ref());
        assert_eq!(body["peer_id"], json!(pid));
        assert_eq!(body["p2p_port"], json!(30333));
        assert_eq!(
            body["multiaddrs"],
            json!([format!("/ip4/203.0.113.7/tcp/30333/p2p/{pid}")])
        );
        // #195: the wildcard listen address is evidence, not a published
        // address — a peer dialling 0.0.0.0 reaches its own local stack.
        assert_eq!(body["listen_addrs"], json!([]));
    }

    /// #195: the heartbeat used to republish every entry of
    /// `system_localListenAddresses`, including the loopback/link-local ones
    /// litep2p reports for a `0.0.0.0` bind. Every peer then learned them,
    /// persisted them as a dialable peer and re-dialled them — box 1's self-dial
    /// storm (2,833 lines). What is *published* must be reachable by a remote
    /// peer; anything else is not an address a peer can use.
    #[test]
    fn published_listen_addrs_exclude_self_addresses() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let rpc = |method: &str| -> Option<Value> {
            match method {
                "system_localPeerId" => Some(json!(pid)),
                "system_localListenAddresses" => Some(json!([
                    "/ip4/127.0.0.1/tcp/30333",
                    "/ip6/::1/tcp/30333",
                    "/ip4/169.254.13.9/tcp/30333",
                    "/ip6/fe80::1/tcp/30333",
                    "/ip4/0.0.0.0/tcp/30333",
                    "/ip4/203.0.113.7/tcp/30333"
                ])),
                _ => None,
            }
        };
        let info = p2p_info_from_rpc(&rpc, Some("/ip4/203.0.113.7/tcp/30333")).unwrap();
        // The transport evidence keeps every entry (it is what tells us the
        // node speaks /ws); only what is PUBLISHED is filtered.
        assert_eq!(info.listen_addrs.len(), 6);
        let mut body = json!({});
        attach_p2p(&mut body, Some(&info));
        let published: Vec<&str> = body["listen_addrs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(published, vec!["/ip4/203.0.113.7/tcp/30333"]);
    }

    #[test]
    fn status_json_omits_the_fields_when_the_rpc_is_down() {
        let rpc = |_method: &str| -> Option<Value> { None };
        assert!(p2p_info_from_rpc(&rpc, None).is_none());
        let mut body = json!({"address": "5Abc"});
        attach_p2p(&mut body, None);
        // Publish the absence explicitly: `null` + `[]` is actionable ("no peer
        // identity right now"), while an omitted key is ambiguous.
        assert_eq!(body["peer_id"], Value::Null);
        assert_eq!(body["multiaddrs"], json!([]));
        assert_eq!(body["p2p_port"], Value::Null);
        assert_eq!(body["listen_addrs"], json!([]));
        assert_eq!(body["address_source"], json!("none"));
        // The heartbeat still has its normal fields.
        assert_eq!(body["address"], json!("5Abc"));
    }

    /// THE box1 regression (2026-10-23): the heartbeat published
    /// `peer_id = <seed node id>` with `/ip4/23.241.109.255/tcp/30333/p2p/<seed
    /// id>`. Whatever id the *node RPC* answers must appear in `peer_id` AND in
    /// every published multiaddr's trailing `/p2p/` component — one identity,
    /// no mixing.
    #[test]
    fn published_identity_matches_every_multiaddr_suffix() {
        for id in [
            "12D3KooWRmEpPduYCn29uAAUF7WDnbsTXooPXA7YGRWCC7C7feJm",
            "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo",
        ] {
            let rpc = move |method: &str| -> Option<Value> {
                match method {
                    "system_localPeerId" => Some(json!(id)),
                    "system_localListenAddresses" => Some(json!([
                        "/ip4/0.0.0.0/tcp/30333",
                        "/ip4/192.168.1.20/tcp/30333"
                    ])),
                    _ => None,
                }
            };
            let info = p2p_info_from_rpc(&rpc, Some("/ip4/203.0.113.9/tcp/30333")).unwrap();
            let mut body = json!({});
            attach_p2p(&mut body, Some(&info));
            assert_eq!(body["peer_id"], json!(id));
            let addrs = body["multiaddrs"].as_array().unwrap();
            assert!(!addrs.is_empty());
            for ma in addrs {
                let ma = ma.as_str().unwrap();
                assert!(
                    ma.ends_with(&format!("/p2p/{id}")),
                    "multiaddr {ma} must carry the live peer id {id}"
                );
                assert_eq!(
                    ma.rsplit_once("/p2p/").unwrap().1,
                    body["peer_id"].as_str().unwrap(),
                    "peer_id and multiaddrs disagree: {ma}"
                );
            }
        }
    }

    /// A cached snapshot older than [`P2P_TTL`] must be re-read even when the
    /// node's identity changed underneath us (key file replaced): serving the
    /// old id is exactly the undialable-but-green failure.
    #[test]
    fn an_expired_identity_snapshot_is_re_read_and_a_failure_publishes_nothing() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Mutex;
        let cache: Mutex<Option<(Instant, Option<P2pInfo>)>> = Mutex::new(None);
        let rpc_up = AtomicBool::new(true);
        let id = Mutex::new("12D3KooWRmEpPduYCn29uAAUF7WDnbsTXooPXA7YGRWCC7C7feJm".to_string());
        let rpc = |method: &str| -> Option<Value> {
            if !rpc_up.load(Ordering::SeqCst) {
                return None;
            }
            match method {
                "system_localPeerId" => Some(json!(id.lock().unwrap().clone())),
                "system_localListenAddresses" => Some(json!(["/ip4/0.0.0.0/tcp/30333"])),
                _ => None,
            }
        };
        let t0 = Instant::now();
        let addr = Some("/ip4/203.0.113.9/tcp/30333");

        // First read: id A.
        let first = p2p_info_cached(addr, t0, &cache, &rpc, &[], &|| None).unwrap();
        assert!(first.multiaddrs[0]
            .ends_with("/p2p/12D3KooWRmEpPduYCn29uAAUF7WDnbsTXooPXA7YGRWCC7C7feJm"));

        // Inside the TTL the (still valid) cached snapshot is reused.
        let cached = p2p_info_cached(addr, t0 + P2P_TTL / 2, &cache, &rpc, &[], &|| None).unwrap();
        assert_eq!(cached.peer_id, first.peer_id);

        // Node restarts with a new key; past the TTL we must publish the NEW id.
        *id.lock().unwrap() = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".to_string();
        let refreshed = p2p_info_cached(
            addr,
            t0 + P2P_TTL + Duration::from_secs(1),
            &cache,
            &rpc,
            &[],
            &|| None,
        )
        .unwrap();
        assert_eq!(
            refreshed.peer_id,
            "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"
        );
        assert!(refreshed.multiaddrs[0].ends_with(&format!("/p2p/{}", refreshed.peer_id)));

        // The node goes away: past the TTL nothing at all is published — never
        // the last known identity.
        rpc_up.store(false, Ordering::SeqCst);
        let gone = p2p_info_cached(addr, t0 + P2P_TTL * 4, &cache, &rpc, &[], &|| None);
        assert!(
            gone.is_none(),
            "a failed read must never resurrect a stale id"
        );
        let mut body = json!({});
        attach_p2p(&mut body, gone.as_ref());
        assert_eq!(body["peer_id"], Value::Null);
        assert_eq!(body["multiaddrs"], json!([]));
    }

    // ── Hardware: live, TTL-bounded, never borrowed ─────────────────────

    #[test]
    fn hardware_is_re_measured_once_the_ttl_expires() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Mutex;
        let cache: Mutex<Option<(Instant, Hardware)>> = Mutex::new(None);
        let calls = AtomicU32::new(0);
        let measure = || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            Hardware {
                vram_mb: if n == 0 { 8188 } else { 16303 },
                ram_mb: 15879,
                gpu_class: "discrete".into(),
                tflops: 15.1,
            }
        };
        let t0 = Instant::now();
        let spec = HardwareSpec::default();

        let first = resolve_hardware_with(&spec, &cache, HARDWARE_TTL, t0, &measure);
        assert_eq!(first.vram_mb, 8188);
        // Inside the TTL: no new measurement.
        let again =
            resolve_hardware_with(&spec, &cache, HARDWARE_TTL, t0 + HARDWARE_TTL / 2, &measure);
        assert_eq!(again.vram_mb, 8188);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Past the TTL: a fresh read (the card changed under us).
        let later = resolve_hardware_with(
            &spec,
            &cache,
            HARDWARE_TTL,
            t0 + HARDWARE_TTL + Duration::from_secs(1),
            &measure,
        );
        assert_eq!(later.vram_mb, 16303);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn unmeasurable_hardware_publishes_zero_and_operator_overrides_win() {
        let cache = std::sync::Mutex::new(None);
        let measure = || Hardware {
            vram_mb: 0,
            ram_mb: 0,
            gpu_class: "unknown".into(),
            tflops: 0.0,
        };
        let spec = HardwareSpec::default();
        let hw = resolve_hardware_with(&spec, &cache, HARDWARE_TTL, Instant::now(), &measure);
        // 0 / "unknown" — NOT a borrowed constant (the old code froze 250 GB/s
        // and another box's TFLOPS here).
        assert_eq!(hw.vram_mb, 0);
        assert_eq!(hw.ram_mb, 0);
        assert_eq!(hw.tflops, 0.0);
        assert_eq!(hw.gpu_class, "unknown");

        let cache = std::sync::Mutex::new(None);
        let spec = HardwareSpec {
            vram_mb: Some(24576),
            ram_mb: Some(65536),
            gpu_class: Some("discrete".into()),
            tflops: Some(82.6),
        };
        let hw = resolve_hardware_with(&spec, &cache, HARDWARE_TTL, Instant::now(), &measure);
        assert_eq!(hw.vram_mb, 24576);
        assert_eq!(hw.ram_mb, 65536);
        assert_eq!(hw.tflops, 82.6);
    }

    #[test]
    fn only_loopback_identity_endpoints_are_provable_local() {
        assert!(endpoint_is_loopback("ws://127.0.0.1:9944"));
        assert!(endpoint_is_loopback("http://localhost:9944"));
        assert!(endpoint_is_loopback("ws://[::1]:9944"));
        // box1's actual setting: the SEED node's RPC — not this box.
        assert!(!endpoint_is_loopback("ws://gpn-testnet.duckdns.org:9944"));
        assert!(!endpoint_is_loopback("ws://192.168.1.20:9944"));
    }

    #[test]
    fn garbage_peer_id_from_rpc_publishes_nothing() {
        let rpc = |method: &str| -> Option<Value> {
            match method {
                "system_localPeerId" => Some(json!("../../etc/passwd")),
                "system_localListenAddresses" => Some(json!([])),
                _ => None,
            }
        };
        assert!(p2p_info_from_rpc(&rpc, Some("1.2.3.4:30333")).is_none());
    }

    #[test]
    fn peer_id_is_whitelisted() {
        let id = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        assert_eq!(normalize_peer_id(id).as_deref(), Some(id));
        assert_eq!(normalize_peer_id(&format!(" {id} ")).as_deref(), Some(id));
        assert_eq!(
            normalize_peer_id("QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG"),
            Some("QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG".into())
        );
        assert!(normalize_peer_id("").is_none());
        assert!(normalize_peer_id("12D3Koo/../../etc").is_none());
        assert!(normalize_peer_id("notapeeridbutlongenoughxxxxxxxxxxxxxxxxxxxxxxxx").is_none());
    }

    #[test]
    fn base_multiaddr_parses_the_operator_shapes() {
        assert_eq!(
            base_multiaddr("/ip4/1.2.3.4/tcp/30333").as_deref(),
            Some("/ip4/1.2.3.4/tcp/30333")
        );
        assert_eq!(
            base_multiaddr("1.2.3.4:30333").as_deref(),
            Some("/ip4/1.2.3.4/tcp/30333")
        );
        assert_eq!(
            base_multiaddr("https://Node.Example.org:30333/x").as_deref(),
            Some("/dns4/node.example.org/tcp/30333")
        );
        assert_eq!(
            base_multiaddr("[2001:db8::1]:30333").as_deref(),
            Some("/ip6/2001:db8::1/tcp/30333")
        );
        assert!(base_multiaddr("/ip4/1.2.3.4/tcp/30333/p2p/12D3KooWx").is_none());
        assert!(base_multiaddr("host-without-port").is_none());
        assert!(base_multiaddr("1.2.3.4:0").is_none());
        assert!(base_multiaddr("").is_none());

        // The transport is preserved, and an unknown one is refused.
        assert_eq!(
            base_multiaddr("/ip4/1.2.3.4/tcp/30333/ws").as_deref(),
            Some("/ip4/1.2.3.4/tcp/30333/ws")
        );
        assert_eq!(
            base_multiaddr("/dns4/Node.Example.org/tcp/30333/wss").as_deref(),
            Some("/dns4/node.example.org/tcp/30333/wss")
        );
        assert!(base_multiaddr("/ip4/1.2.3.4/tcp/30333/webrtc").is_none());
    }

    // ── 2026-11-13: published /tcp vs listened /ws ───────────────────────────

    /// THE regression test for the "second box off the network" symptom: the
    /// node listens on `/ws`, `GPN_PUBLIC_ADDR` names the bare TCP socket, and
    /// the address we published was `/tcp/30333/p2p/<id>` — which a dialer
    /// connects to, sends ~62 bytes of Noise prologue into, and then waits.
    /// The published form must carry the transport the node actually listens
    /// on.
    #[test]
    fn published_address_carries_the_transport_the_node_listens_on() {
        let info = build_p2p_info(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec![
                "/ip4/0.0.0.0/tcp/30333/ws".into(),
                "/ip6/::/tcp/30333/ws".into(),
            ],
        );
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/ws/p2p/{PID}")]
        );
        // listen_addrs keep the transport too: they are the evidence for it.
        assert_eq!(
            info.listen_addrs,
            vec![
                "/ip4/0.0.0.0/tcp/30333/ws".to_string(),
                "/ip6/::/tcp/30333/ws".to_string(),
            ]
        );
    }

    // ── 2026-11-16: IPv4 first, IPv6 as an additional path ────────────────

    /// The 2026-11-16 fleet: two boxes behind one router published IPv6-only,
    /// so no IPv4-only peer could reach that LAN. When the node's evidence
    /// names an IPv4 endpoint at all, that is the address we publish — even if
    /// the state file listed the IPv6 one first.
    #[test]
    fn a_dual_stack_node_publishes_ipv4_first() {
        let info = build_p2p_info_with(
            PID.to_string(),
            None,
            vec![],
            &[
                "/ip6/2603:8002:e400:204f:c9b5:3fe4:ddb7:504/tcp/30333/ws".into(),
                "/ip4/172.117.107.91/tcp/30333/ws".into(),
            ],
            &|| None,
        );
        assert_eq!(info.multiaddrs.len(), 2, "{:?}", info.multiaddrs);
        assert!(
            info.multiaddrs[0].starts_with("/ip4/172.117.107.91/"),
            "IPv4 must be primary: {:?}",
            info.multiaddrs
        );
        assert!(
            info.multiaddrs[1].starts_with("/ip6/"),
            "IPv6 stays as an additional path: {:?}",
            info.multiaddrs
        );
        assert!(!info.v6_only);
        assert_eq!(info.reachability, "backbone");
    }

    /// A public IPv6 *listen* address must not beat a public IPv4 one.
    #[test]
    fn the_listen_rung_prefers_ipv4_over_ipv6() {
        let info = build_p2p_info(
            PID.to_string(),
            None,
            vec![
                "/ip6/2603:8002:e400:204f:c9b5:3fe4:ddb7:504/tcp/30333/ws".into(),
                "/ip4/172.117.107.91/tcp/30333/ws".into(),
            ],
        );
        assert!(
            info.multiaddrs[0].starts_with("/ip4/"),
            "{:?}",
            info.multiaddrs
        );
    }

    /// When IPv6 is genuinely all there is, say so explicitly instead of
    /// implying an ordinary peer can dial the box.
    #[test]
    fn an_ipv6_only_node_is_marked_as_such() {
        let info = build_p2p_info(
            PID.to_string(),
            None,
            vec!["/ip6/2603:8002:e400:204f:6c31:c9a2:4af2:2085/tcp/30333/ws".into()],
        );
        assert!(info.v6_only, "{:?}", info.multiaddrs);
        let mut body = json!({});
        attach_p2p(&mut body, Some(&info));
        assert_eq!(body["v6_only"], json!(true));
        assert_eq!(body["reachability"], json!("backbone"));
        // And a dual-stack node carries no marker at all (absent, not false).
        let dual = build_p2p_info(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333/ws".into()],
        );
        let mut body2 = json!({});
        attach_p2p(&mut body2, Some(&dual));
        assert!(body2.get("v6_only").is_none(), "{body2}");
    }

    /// Not hardcoded: a validator-mode node listens on raw TCP and must keep
    /// publishing the raw form (polkadot-sdk picks the transport by role).
    #[test]
    fn a_raw_tcp_listener_still_publishes_without_ws() {
        let info = build_p2p_info(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/p2p/{PID}")]
        );
    }

    /// A configured address that already names `/ws` is neither stripped nor
    /// doubled, and the node-evidence (IPv6) sibling gets the same transport.
    #[test]
    fn a_configured_ws_is_kept_and_applied_to_node_evidence() {
        let configured = build_p2p_info(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333/ws"),
            vec!["/ip4/0.0.0.0/tcp/30333/ws".into()],
        );
        assert_eq!(
            configured.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/ws/p2p/{PID}")]
        );

        let dual = build_p2p_info_with(
            PID.to_string(),
            None,
            vec!["/ip4/0.0.0.0/tcp/30333/ws".into()],
            &[
                "/ip4/203.0.113.7/tcp/30333".to_string(),
                "/ip6/2606:4700:4700::1111/tcp/30333".to_string(),
            ],
            &|| None,
        );
        assert_eq!(
            dual.multiaddrs,
            vec![
                format!("/ip4/203.0.113.7/tcp/30333/ws/p2p/{PID}"),
                format!("/ip6/2606:4700:4700::1111/tcp/30333/ws/p2p/{PID}"),
            ]
        );
    }

    /// The listen-transport normaliser must survive the same doubled-`/p2p/`
    /// litep2p bug the address normaliser already handles.
    #[test]
    fn a_listen_address_keeps_its_ws_and_loses_its_identity() {
        let info = build_p2p_info_with(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec![format!("/ip4/0.0.0.0/tcp/30333/ws/p2p/{PID}/p2p/{PID}")],
            &[],
            &|| None,
        );
        assert_eq!(
            info.listen_addrs,
            vec!["/ip4/0.0.0.0/tcp/30333/ws".to_string()]
        );
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/ws/p2p/{PID}")]
        );
    }

    #[test]
    fn public_addr_wins_and_carries_the_peer_id() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".to_string();
        let info = build_p2p_info(
            pid.clone(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        assert_eq!(info.peer_id, pid);
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/p2p/{pid}")]
        );
        assert_eq!(info.p2p_port, Some(30333));
        assert_eq!(
            info.listen_addrs,
            vec!["/ip4/0.0.0.0/tcp/30333".to_string()]
        );
    }

    #[test]
    fn a_wildcard_listener_publishes_the_port_but_no_fake_address() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".to_string();
        let info = build_p2p_info(pid, None, vec!["/ip4/0.0.0.0/tcp/30333".into()]);
        // No public address is knowable — the AP combines p2p_port with the
        // host it already reached this provider on.
        assert!(info.multiaddrs.is_empty());
        assert_eq!(info.p2p_port, Some(30333));
    }

    #[test]
    fn private_and_loopback_listeners_are_not_published() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".to_string();
        let info = build_p2p_info(
            pid.clone(),
            None,
            vec![
                "/ip4/127.0.0.1/tcp/30333".into(),
                "/ip4/192.168.1.5/tcp/30333".into(),
                "/ip4/100.64.1.2/tcp/30333".into(),
                "/ip6/::1/tcp/30333".into(),
                "/ip4/142.129.54.88/tcp/30334".into(),
            ],
        );
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/142.129.54.88/tcp/30334/p2p/{pid}")]
        );
        assert_eq!(info.p2p_port, Some(30334));
    }

    // ── Item 1: the emitter vs the access point's sanitizer ──────────────

    const PID: &str = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";

    /// THE regression test: live box2 emitted `listen_addrs` already carrying
    /// `/p2p/<id>` — doubled by an upstream litep2p bug — and the access point's
    /// sanitizer (`gpn_agent::seedlist::clean_published_multiaddr`, the same
    /// function the scheduler uses) rejected every one. Anything this emitter
    /// publishes must pass that gate.
    #[test]
    fn emitted_multiaddrs_round_trip_through_the_ap_sanitizer() {
        let info = build_p2p_info(
            PID.to_string(),
            Some("/ip4/142.129.54.88/tcp/30333"),
            vec![
                format!("/ip4/127.0.0.1/tcp/30333/p2p/{PID}/p2p/{PID}"),
                format!("/ip6/::1/tcp/30333/p2p/{PID}/p2p/{PID}"),
                format!("/ip4/192.168.1.20/tcp/30333/p2p/{PID}/p2p/{PID}"),
            ],
        );
        assert!(!info.multiaddrs.is_empty(), "must publish something");
        for ma in &info.multiaddrs {
            assert_eq!(
                gpn_agent::seedlist::clean_published_multiaddr(ma).as_deref(),
                Some(ma.as_str()),
                "the AP sanitizer must accept what we emit: {ma}"
            );
            // Exactly one /p2p/, and it is last.
            assert_eq!(ma.matches("/p2p/").count(), 1, "doubled suffix: {ma}");
            assert!(ma.ends_with(&format!("/p2p/{PID}")));
        }
        // listen_addrs are normalised too: no identity suffix at all.
        for ma in &info.listen_addrs {
            assert!(
                !ma.contains("/p2p/"),
                "listen_addrs must stay transport-only: {ma}"
            );
        }
        assert_eq!(
            info.listen_addrs,
            vec![
                "/ip4/127.0.0.1/tcp/30333".to_string(),
                "/ip6/::1/tcp/30333".to_string(),
                "/ip4/192.168.1.20/tcp/30333".to_string(),
            ]
        );
        assert_eq!(info.address_source, "GPN_PUBLIC_ADDR");
    }

    #[test]
    fn the_sanitizer_rejects_the_doubled_form_we_used_to_emit() {
        // Documents the failure mode: this is what box2 published and why the
        // access point dropped it. If the sanitizer ever accepted this, the
        // round-trip test above would stop meaning anything.
        let doubled = format!("/ip4/127.0.0.1/tcp/30333/p2p/{PID}/p2p/{PID}");
        assert!(gpn_agent::seedlist::clean_published_multiaddr(&doubled).is_none());
    }

    #[test]
    fn a_listener_with_one_p2p_suffix_is_collapsed_to_its_base() {
        let info = build_p2p_info_with(
            PID.to_string(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec![format!("/ip4/0.0.0.0/tcp/30333/p2p/{PID}")],
            &[],
            &|| None,
        );
        assert_eq!(
            info.listen_addrs,
            vec!["/ip4/0.0.0.0/tcp/30333".to_string()]
        );
        assert_eq!(
            info.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/p2p/{PID}")]
        );
    }

    #[test]
    fn node_evidence_publishes_ipv6_in_addition_to_ipv4() {
        let info = build_p2p_info_with(
            PID.to_string(),
            None,
            vec!["/ip4/0.0.0.0/tcp/30333".to_string()],
            &[
                "/ip4/203.0.113.7/tcp/30333".to_string(),
                "/ip6/2606:4700:4700::1111/tcp/30333".to_string(),
            ],
            &|| None,
        );
        assert_eq!(info.address_source, "node-dialability-state");
        assert_eq!(
            info.multiaddrs,
            vec![
                format!("/ip4/203.0.113.7/tcp/30333/p2p/{PID}"),
                format!("/ip6/2606:4700:4700::1111/tcp/30333/p2p/{PID}"),
            ]
        );

        // A non-public/invalid v6 entry is dropped, never published.
        let only_bad_v6 = build_p2p_info_with(
            PID.to_string(),
            None,
            vec!["/ip4/0.0.0.0/tcp/30333".to_string()],
            &[
                "/ip4/203.0.113.7/tcp/30333".to_string(),
                "/ip6/fd00::1/tcp/30333".to_string(),
            ],
            &|| None,
        );
        assert_eq!(
            only_bad_v6.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/p2p/{PID}")]
        );
        // IPv4-only evidence still yields exactly today's single entry.
        let v4_only = build_p2p_info_with(
            PID.to_string(),
            None,
            vec!["/ip4/0.0.0.0/tcp/30333".to_string()],
            &["/ip4/203.0.113.7/tcp/30333".to_string()],
            &|| None,
        );
        assert_eq!(
            v4_only.multiaddrs,
            vec![format!("/ip4/203.0.113.7/tcp/30333/p2p/{PID}")]
        );
    }

    // ── Item 2: never advertise a private address ───────────────────────

    #[test]
    fn every_private_range_is_filtered_from_the_ladder() {
        let private = [
            "/ip4/127.0.0.1/tcp/30333",
            "/ip4/10.1.2.3/tcp/30333",
            "/ip4/172.16.5.4/tcp/30333",
            "/ip4/172.31.255.254/tcp/30333",
            "/ip4/192.168.0.9/tcp/30333",
            "/ip4/100.64.0.1/tcp/30333",
            "/ip4/100.127.255.254/tcp/30333",
            "/ip4/169.254.1.1/tcp/30333",
            "/ip4/0.0.0.0/tcp/30333",
            "/ip6/::1/tcp/30333",
            "/ip6/fc00::1/tcp/30333",
            "/ip6/fe80::1/tcp/30333",
        ];
        let mut notes = Vec::new();
        let got = choose_public_base(None, &private.map(String::from), None, || None, &mut notes);
        assert!(
            got.is_none(),
            "no private address may be published: {got:?}"
        );
        assert!(notes.iter().any(|n| n.contains("non-routable")));
        // And the emitted form keeps the peer id out of it either way.
        let info = build_p2p_info(PID.to_string(), None, private.map(String::from).to_vec());
        assert!(info.multiaddrs.is_empty());
        assert_eq!(info.address_source, "none");
    }

    #[test]
    fn a_public_listen_address_is_published_without_configuration() {
        let mut notes = Vec::new();
        let got = choose_public_base(
            None,
            &["/ip4/142.129.54.88/tcp/30333".to_string()],
            None,
            || None,
            &mut notes,
        )
        .expect("a public listener is dialable");
        assert_eq!(got.base, "/ip4/142.129.54.88/tcp/30333");
        assert_eq!(got.source, AddrSource::PublicListen);
    }

    #[test]
    fn the_ladder_prefers_configured_then_node_evidence_then_stun() {
        let listen = ["/ip4/192.168.1.20/tcp/30333".to_string()];
        let mut notes = Vec::new();
        let configured = choose_public_base(
            Some("/ip4/203.0.113.7/tcp/30333"),
            &listen,
            Some("/ip4/198.51.100.9/tcp/30333"),
            || Some("/ip4/198.51.100.10/tcp/30333".to_string()),
            &mut notes,
        )
        .unwrap();
        assert_eq!(configured.source, AddrSource::Configured);

        let mut notes = Vec::new();
        let evidence = choose_public_base(
            None,
            &listen,
            Some("/ip4/198.51.100.9/tcp/30333"),
            || Some("/ip4/198.51.100.10/tcp/30333".to_string()),
            &mut notes,
        )
        .unwrap();
        assert_eq!(evidence.source, AddrSource::NodeEvidence);
        assert_eq!(evidence.base, "/ip4/198.51.100.9/tcp/30333");

        let mut notes = Vec::new();
        let stun = choose_public_base(
            None,
            &listen,
            None,
            || Some("/ip4/198.51.100.10/tcp/30333".to_string()),
            &mut notes,
        )
        .unwrap();
        assert_eq!(stun.source, AddrSource::Stun);
        assert_eq!(stun.base, "/ip4/198.51.100.10/tcp/30333");
    }

    /// The STUN probe is the last rung and must stay lazy: eager probing cost a
    /// network round trip per refresh and, worse, printed a UDP port-rewrite
    /// verdict (with a port to publish) at nodes that were already TCP-dialable.
    #[test]
    fn stun_is_only_probed_when_the_earlier_rungs_fail() {
        let listen = ["/ip4/192.168.1.20/tcp/30333".to_string()];
        let probed = std::cell::Cell::new(0u32);
        let mut notes = Vec::new();

        // Configured address decides ⇒ never probe.
        let got = choose_public_base(
            Some("/ip4/203.0.113.7/tcp/30333"),
            &listen,
            Some("/ip4/198.51.100.9/tcp/30333"),
            || {
                probed.set(probed.get() + 1);
                Some("/ip4/198.51.100.10/tcp/30333".to_string())
            },
            &mut notes,
        )
        .unwrap();
        assert_eq!(got.source, AddrSource::Configured);
        assert_eq!(
            probed.get(),
            0,
            "a decided ladder must not touch the network"
        );

        // Node evidence decides ⇒ still never probe.
        let got = choose_public_base(
            None,
            &listen,
            Some("/ip4/198.51.100.9/tcp/30333"),
            || {
                probed.set(probed.get() + 1);
                None
            },
            &mut notes,
        )
        .unwrap();
        assert_eq!(got.source, AddrSource::NodeEvidence);
        assert_eq!(probed.get(), 0);

        // Nothing else can name a base ⇒ probe exactly once.
        let got = choose_public_base(
            None,
            &listen,
            None,
            || {
                probed.set(probed.get() + 1);
                Some("/ip4/198.51.100.10/tcp/30333".to_string())
            },
            &mut notes,
        )
        .unwrap();
        assert_eq!(got.source, AddrSource::Stun);
        assert_eq!(probed.get(), 1);
    }

    #[test]
    fn a_private_override_is_ignored_rather_than_published() {
        let mut notes = Vec::new();
        let got = choose_public_base(
            Some("127.0.0.1:30333"),
            &["/ip4/142.129.54.88/tcp/30333".to_string()],
            None,
            || None,
            &mut notes,
        )
        .unwrap();
        // Falls through to the public listener; the bad override is reported.
        assert_eq!(got.source, AddrSource::PublicListen);
        assert!(notes.iter().any(|n| n.contains("not a public")));
    }

    #[test]
    fn nothing_dialable_publishes_an_empty_list_with_reasons() {
        let mut notes = Vec::new();
        let got = choose_public_base(
            None,
            &["/ip4/192.168.1.20/tcp/30333".to_string()],
            None,
            || None,
            &mut notes,
        );
        assert!(got.is_none());
        assert!(
            notes.len() >= 3,
            "every rung must explain itself: {notes:?}"
        );
    }

    // ── Item 3: VRAM gating of the advertised inventory ──────────────────

    #[test]
    fn the_status_inventory_drops_models_that_cannot_fit() {
        let models: Vec<String> = ["llama3.2:1b", "qwen2.5:7b", "deepseek-r1:14b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let kept = vram_filter_logged(&models, 8188);
        assert_eq!(
            kept,
            vec!["llama3.2:1b".to_string(), "qwen2.5:7b".to_string()]
        );
        // Unknown VRAM (0) filters nothing — never block on ignorance.
        assert_eq!(vram_filter_logged(&models, 0).len(), 3);
    }

    // ── Queue #65: advertise what the chain will actually accept ──────────

    /// A real `AttestationRecord` read off the live chain for the local
    /// provider (30 000 GFLOPS, Bronze) — the exact bytes `/status` must decode.
    fn live_record(gflops: u64) -> Vec<u8> {
        let mut b = vec![0u8; 82];
        b[0] = 0x33; // submitted_at = 51
        b[68] = 1; // gpu_count
        b[69..77].copy_from_slice(&gflops.to_le_bytes());
        b[77] = 1; // tier = Bronze
        b
    }

    #[test]
    fn the_attestation_record_decodes_to_its_gflops() {
        assert_eq!(decode_attested_gflops(&live_record(30_000)), Some(30_000));
        assert_eq!(decode_attested_gflops(&live_record(188)), Some(188));
        assert_eq!(decode_attested_gflops(&live_record(0)), Some(0));
        // A short/garbage read is "unknown", never a fabricated 0.
        assert_eq!(decode_attested_gflops(&[]), None);
        assert_eq!(decode_attested_gflops(&[0u8; 76]), None);
    }

    #[test]
    fn the_storage_key_is_the_attestations_map_entry_for_the_account() {
        // ss58 and 0x-hex are the same account → the same key; a different
        // account gets a different one (otherwise every box would advertise
        // the first provider's attestation).
        let a = account_pubkey("5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj").unwrap();
        let b =
            account_pubkey("0x664c6e12d0eff26c646b764f733f0468d44deea02f856ab9f1b629af06993d01")
                .unwrap();
        assert_eq!(a, b);
        assert_eq!(attestation_key(&a), attestation_key(&b));
        let c = account_pubkey("5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty").unwrap();
        assert_ne!(attestation_key(&a), attestation_key(&c));
        assert!(attestation_key(&a).starts_with("0x"));
        assert_eq!(attestation_key(&a).len(), 2 + 80 * 2); // twox128 + twox128 + blake2_128_concat
        assert!(account_pubkey("not-an-address").is_none());
    }

    /// THE other half of #65/#108: an unreadable chain must NOT fall through to
    /// `--gflops`. The router advertises `gflops` and routes on it; publishing a
    /// hand-typed bound because the node was down is a capability claim no chain
    /// ever confirmed. Nothing is claimed (0) and the reason is published.
    #[test]
    fn an_unreadable_chain_attestation_advertises_zero_not_the_typed_bound() {
        use gpn_agent::strict::Strict;
        let unknown: Strict<Option<u64>> =
            Strict::unknown("provider_status.chain_attestation", "connection refused");
        let (gflops, src) = advertised_gflops(2500, unknown);
        assert_eq!(gflops, 0, "advertised the typed bound off a failed read");
        assert!(src.contains("unreadable"), "{src}");

        // The three readable states still behave as before.
        let (g, _) = advertised_gflops(2500, Strict::Known(Some(188)));
        assert_eq!(g, 188);
        let (g, _) = advertised_gflops(2500, Strict::Known(None));
        assert_eq!(
            g, 2500,
            "never-attested still falls back to the typed bound"
        );
    }

    #[test]
    fn advertised_gflops_never_exceeds_what_the_chain_accepts() {
        // box1's actual shape: the operator never passed a number.
        assert_eq!(resolve_advertised_gflops(0, Some(188)).0, 188);
        // Operator over-advertised (2500 typed, 188 attested): the chain gate
        // would reject the job at accept_job, so advertise the chain's number.
        assert_eq!(resolve_advertised_gflops(2500, Some(188)).0, 188);
        // Operator deliberately advertises less than attested: keep it.
        assert_eq!(resolve_advertised_gflops(100, Some(30_000)).0, 100);
        // Both real and equal: unchanged.
        assert_eq!(resolve_advertised_gflops(30_000, Some(30_000)).0, 30_000);
        // Chain unreadable / never attested: fall back to the operator value
        // (never silently to 0 when the operator knows a number).
        assert_eq!(resolve_advertised_gflops(2500, None).0, 2500);
        assert_eq!(resolve_advertised_gflops(2500, Some(0)).0, 2500);
        // Nothing known anywhere: 0, and the boot warning fires.
        assert_eq!(resolve_advertised_gflops(0, None).0, 0);
        assert_eq!(resolve_advertised_gflops(0, Some(0)).0, 0);
    }

    /// Item #97: `--gflops 30000` on a card that measures 825 is a number from
    /// another unit (or another box). It must be replaced by the measurement,
    /// not published to the AP, and the operator must be told why.
    #[test]
    fn an_implausible_operator_bound_is_replaced_by_the_local_measurement() {
        let (v, src) = clamp_operator_gflops(30_000, Some(825), "RTX 4060", "--gflops");
        assert_eq!(v, 825);
        assert!(src.contains("local idle measurement"), "{src}");

        // A plausible bound is left exactly as the operator set it (it is an
        // upper bound and may be deliberately below the measurement).
        let (v, src) = clamp_operator_gflops(800, Some(825), "RTX 4060", "--gflops");
        assert_eq!(v, 800);
        assert_eq!(src, "--gflops");

        // 1.5x headroom absorbs the power-state band (823 vs 912).
        let (v, _) = clamp_operator_gflops(1_200, Some(825), "RTX 4060", "--gflops");
        assert_eq!(v, 1_200);
        let (v, _) = clamp_operator_gflops(1_300, Some(825), "RTX 4060", "--gflops");
        assert_eq!(v, 825);

        // No local measurement: nothing to contradict the operator, so keep it
        // (the AP treats that source as unverified anyway).
        let (v, _) = clamp_operator_gflops(30_000, None, "RTX 4060", "--gflops");
        assert_eq!(v, 30_000);
        let (v, _) = clamp_operator_gflops(30_000, Some(0), "RTX 4060", "--gflops");
        assert_eq!(v, 30_000);
    }

    /// Item #97: the *chain record* can be the fiction too. `30000` must not be
    /// republished by a box that measures 825 — the AP would route on it.
    #[test]
    fn an_implausible_chain_record_is_not_republished() {
        assert_eq!(clamp_chain_record(Some(30_000), Some(825)), (None, true));
        // A plausible record (including the power-state band) is kept: it is what
        // the chain will enforce at accept_job.
        assert_eq!(clamp_chain_record(Some(825), Some(825)), (Some(825), false));
        assert_eq!(
            clamp_chain_record(Some(1_200), Some(825)),
            (Some(1_200), false)
        );
        assert_eq!(clamp_chain_record(Some(188), Some(825)), (Some(188), false));
        // No measurement → no basis to call anything implausible.
        assert_eq!(
            clamp_chain_record(Some(30_000), None),
            (Some(30_000), false)
        );
        assert_eq!(clamp_chain_record(None, Some(825)), (None, false));
        assert_eq!(clamp_chain_record(Some(0), Some(825)), (None, false));
    }

    /// Item #99: a `<state>` notice is announced on the transition, never on
    /// every `/status` poll.
    ///
    /// Live symptom this pins down: the #97 chain-record warning was emitted
    /// from the value resolver, which the `/status` handler called **twice** per
    /// request while the AP polls every ~3 s — 1 808 identical lines an hour,
    /// i.e. 100 % of `gpn-provider-heartbeat`'s journal.
    #[test]
    fn state_notices_are_announced_once_not_per_poll() {
        // The pure predicate is the whole decision; keep it value-based so a
        // changed state (fresh attestation, new measurement) re-logs.
        let seen = vec!["chain-implausible:30000:825".to_string()];
        assert!(!notice_is_new(&seen, "chain-implausible:30000:825"));
        assert!(notice_is_new(&seen, "chain-implausible:30000:912"));
        assert!(notice_is_new(&seen, "operator-implausible:30000:825"));
        assert!(notice_is_new(&[], "chain-implausible:30000:825"));

        // And the book itself: first call emits, every repeat is silent, a new
        // state emits, and the book is bounded.
        let key = "test-notice-once-99";
        assert!(notice_once(key));
        for _ in 0..100 {
            assert!(!notice_once(key), "a repeat poll must not log again");
        }
        assert!(notice_once("test-notice-once-99-second-state"));
        for i in 0..64 {
            notice_once(&format!("test-notice-bound-{i}"));
        }
        assert!(NOTICE_SEEN.lock().unwrap().len() <= 32 + 2);
    }

    // ── referral capture (data collection only) ─────────────────────────────

    /// A status body with every field the handler publishes, as a fixed
    /// reference. Used by the regression test below.
    fn full_status_body() -> Value {
        json!({
            "address": "5Abc", "gflops": 825, "models": ["llama3.2:1b"],
            "can_pull": true, "active": 0, "capacity": 1,
            "capabilities": ["LLMInference"],
            "tok_per_s": 40.0, "owner_cost_usd_hr": 0.03, "mem_bw_gbps": 0.0,
            "vram_mb": 8192, "ram_mb": 32768,
            "gpu_class": "discrete", "tflops": 15.0,
            "disk_free_mb": 100_000, "disk_total_mb": 200_000, "disk_free_pct": 50
        })
    }

    #[test]
    fn referral_field_is_published_when_set() {
        let mut body = full_status_body();
        attach_referral(&mut body, Some("team-alpha"), None);
        assert_eq!(body["ref"], json!("team-alpha"));
    }

    #[test]
    fn a_derived_code_is_published_in_display_form_with_its_address() {
        use gpn_agent::referral::{derive_code, display_form};
        const ALICE: &str = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";
        let compact = derive_code(ALICE).unwrap();
        let shown = display_form(&compact);
        assert_eq!(publishable_referral(&compact).unwrap(), shown);
        assert_eq!(publishable_referral(&shown).unwrap(), shown);
        let mut body = full_status_body();
        attach_referral(&mut body, Some(&shown), Some(ALICE));
        assert_eq!(body["ref"], json!(shown));
        assert_eq!(body["ref_address"], json!(ALICE));
        // A typo'd checksum is refused with the reason, not published.
        let mut typo: Vec<char> = compact.chars().collect();
        let last = *typo.last().unwrap();
        *typo.last_mut().unwrap() = if last == '2' { '3' } else { '2' };
        let typo: String = typo.into_iter().collect();
        let err = publishable_referral(&typo).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
    }

    #[test]
    fn referral_field_is_absent_when_unset_or_blank() {
        for none in [None, Some(""), Some("   ")] {
            let mut body = full_status_body();
            attach_referral(&mut body, none, none);
            assert!(
                body.get("ref").is_none(),
                "`ref` must be OMITTED (not null) when there is no code: {none:?}"
            );
        }
    }

    /// Regression: a node installed without `--ref` must publish exactly the
    /// JSON it published before referral capture existed.
    ///
    /// The only referral code on the `/status` path is the `attach_referral`
    /// call, so "the call is a byte-level no-op" is the whole property — a
    /// reordered key or an inserted `null` would both change the document the
    /// access point (and every snapshot of it) sees.
    #[test]
    fn a_node_without_a_referral_produces_byte_identical_status_json() {
        let before = full_status_body();
        let before_text = serde_json::to_string(&before).unwrap();
        let mut after = before.clone();
        attach_referral(&mut after, None, None);
        let after_text = serde_json::to_string(&after).unwrap();
        assert_eq!(before_text, after_text);
        assert!(!after_text.contains("\"ref\""), "{after_text}");
    }

    // ── SPEC 47: reachability tier publication ───────────────────────────

    static STATE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_state_file_tier_defaults_from_published_addrs() {
        // No tier field (older node): backbone only when an endpoint exists.
        let with_addr = DialState {
            addrs: vec!["/ip4/203.0.113.9/tcp/30333".into()],
            ..Default::default()
        };
        assert_eq!(with_addr.reachability(), "backbone");
        let empty = DialState::default();
        assert_eq!(empty.reachability(), "leaf");
        // An explicit tier always wins over inference.
        let explicit = DialState {
            addrs: vec!["/ip4/203.0.113.9/tcp/30333".into()],
            reachability: Some("leaf".into()),
            gateway: true,
            owner_peer_id: None,
        };
        assert_eq!(explicit.reachability(), "leaf");
    }

    #[test]
    fn read_dialability_state_carries_the_tier_and_gateway_flag() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-spec47-provider-status-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dialability.json");
        std::fs::write(
            &path,
            serde_json::json!({
                "peer_id": "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo",
                "multiaddrs": ["/ip4/203.0.113.9/tcp/30333"],
                "reachability": "leaf",
                "gateway": true
            })
            .to_string(),
        )
        .unwrap();
        let _guard = STATE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("GPN_DIALABILITY_STATE", &path);
        let dial = read_dialability_state();
        assert_eq!(dial.reachability.as_deref(), Some("leaf"));
        assert!(dial.gateway);
        assert_eq!(dial.addrs.len(), 1);
        assert_eq!(
            dial.owner_peer_id.as_deref(),
            Some("12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"),
            "the record must carry its owner"
        );
        assert!(dial.trusts("12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"));
        assert!(!dial.trusts("12D3KooWCy8vfsWwj8spm3vJA5skDUWq2htZM1EKQ3XnAtm4sD4q"));
        std::env::remove_var("GPN_DIALABILITY_STATE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unkeyed_legacy_state_file_is_unknown_not_a_borrowed_verdict() {
        // 2026-11-12: the live seed published `leaf` + `multiaddrs: []` because
        // `~/.gpn/dialability.json` was written by a DIFFERENT node on the same
        // host (peer WCy8vfs, port 30367) and contained no identity at all.
        // A record that does not name this node is Unknown — never a borrowed
        // verdict, in either direction.
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let mut info = build_p2p_info(
            pid.into(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        assert!(info.reachability == "backbone", "precondition");
        // Legacy/unkeyed record: no `peer_id` field.
        info.apply_dial(&DialState::default(), pid);
        assert_eq!(
            info.reachability, "backbone",
            "an unkeyed verdict must not be applied to any node"
        );
        assert!(
            !info.multiaddrs.is_empty(),
            "an unkeyed verdict must not erase this node's own evidence"
        );
    }

    #[test]
    fn a_state_file_written_by_another_node_is_ignored() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let mut info = build_p2p_info(
            pid.into(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        // The exact live defect: another peer's `leaf` verdict on the same host.
        let foreign = DialState {
            addrs: Vec::new(),
            reachability: Some("leaf".into()),
            gateway: false,
            owner_peer_id: Some("12D3KooWCy8vfsWwj8spm3vJA5skDUWq2htZM1EKQ3XnAtm4sD4q".into()),
        };
        info.apply_dial(&foreign, pid);
        assert_eq!(
            info.reachability, "backbone",
            "a foreign leaf verdict is not ours"
        );
        assert!(!info.multiaddrs.is_empty());

        // The same verdict IS applied when it names this node.
        let mine = DialState {
            owner_peer_id: Some(pid.into()),
            ..foreign.clone()
        };
        info.apply_dial(&mine, pid);
        assert_eq!(
            info.reachability, "leaf",
            "our own verdict is authoritative"
        );
        assert!(info.multiaddrs.is_empty());
    }

    // ── Dial-back before publication (2026-11-12 double claim) ──────────

    #[test]
    fn an_address_that_answers_as_another_peer_id_is_never_published() {
        use gpn_agent::dialcheck::{Mode, Outcome};
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let mut info = build_p2p_info(
            pid.into(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        assert_eq!(info.reachability, "backbone", "precondition");
        assert!(!info.multiaddrs.is_empty());
        // Box B's situation: the forward answers as box A.
        gate_publication(&mut info, Mode::WrongPeer, &|_ma, _peer| {
            Outcome::WrongPeer {
                expected: pid.into(),
                actual: "12D3KooWSomeoneElse".into(),
            }
        });
        assert!(info.multiaddrs.is_empty(), "wrong peer must not publish");
        assert_eq!(info.reachability, "leaf");
        assert_eq!(info.p2p_port, None);
        assert_eq!(info.address_source, "dialback-unverified");
    }

    #[test]
    fn a_verified_address_stays_and_an_unreachable_one_keeps_todays_behaviour() {
        use gpn_agent::dialcheck::{Mode, Outcome};
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let build = || {
            build_p2p_info(
                pid.into(),
                Some("/ip4/203.0.113.7/tcp/30333"),
                vec!["/ip4/0.0.0.0/tcp/30333".into()],
            )
        };
        // Verified ⇒ published.
        let mut ok = build();
        gate_publication(&mut ok, Mode::WrongPeer, &|_ma, peer| Outcome::Verified {
            peer_id: peer.into(),
        });
        assert_eq!(ok.reachability, "backbone");
        assert!(!ok.multiaddrs.is_empty());

        // Unreachable ⇒ default mode keeps the address (a hairpin failure must
        // not unpublish a working node), `strict` refuses it.
        let mut down = build();
        gate_publication(&mut down, Mode::WrongPeer, &|_ma, _p| {
            Outcome::Unreachable {
                reason: "timeout".into(),
            }
        });
        assert_eq!(down.reachability, "backbone");
        assert!(!down.multiaddrs.is_empty());

        let mut strict = build();
        gate_publication(&mut strict, Mode::Strict, &|_ma, _p| Outcome::Unreachable {
            reason: "timeout".into(),
        });
        assert!(strict.multiaddrs.is_empty());
        assert_eq!(strict.reachability, "leaf");

        // `off` never looks at the socket at all.
        let mut off = build();
        let before = off.multiaddrs.clone();
        gate_publication(&mut off, Mode::Off, &|_ma, _p| Outcome::WrongPeer {
            expected: "x".into(),
            actual: "y".into(),
        });
        assert_eq!(off.multiaddrs, before);
    }

    #[test]
    fn apply_dial_makes_a_leaf_unadvertisable_even_with_evidence() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let mut info = build_p2p_info(
            pid.into(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        assert!(
            !info.multiaddrs.is_empty(),
            "precondition: backbone evidence"
        );
        info.apply_dial(
            &DialState {
                addrs: vec!["/ip4/203.0.113.7/tcp/30333".into()],
                reachability: Some("leaf".into()),
                gateway: false,
                owner_peer_id: Some(pid.into()),
            },
            pid,
        );
        assert_eq!(info.reachability, "leaf");
        assert!(
            info.multiaddrs.is_empty(),
            "a leaf must not publish a dialable multiaddr"
        );
        assert_eq!(info.p2p_port, None);
    }

    #[test]
    fn attach_p2p_publishes_the_tier_and_only_a_true_gateway() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let mut info = build_p2p_info(
            pid.into(),
            Some("/ip4/203.0.113.7/tcp/30333"),
            vec!["/ip4/0.0.0.0/tcp/30333".into()],
        );
        info.gateway = true;
        let mut body = json!({});
        attach_p2p(&mut body, Some(&info));
        assert_eq!(body["reachability"], "backbone");
        assert_eq!(body["gateway"], true);

        // A non-gateway omits the flag entirely (no `false` noise on the wire).
        info.gateway = false;
        let mut body = json!({});
        attach_p2p(&mut body, Some(&info));
        assert!(body.get("gateway").is_none(), "{body}");
        // The tier is always present, so the AP never has to guess.
        assert_eq!(body["reachability"], "backbone");
    }

    /// #W78: the peer count is measured live, counted from `system_peers`, and
    /// a failed read is `null` — never `0`, which reads as "not peered".
    #[test]
    fn peer_count_is_measured_and_unknown_is_null() {
        // Two connected peers ⇒ 2.
        let rpc = |m: &str| match m {
            "system_peers" => Some(
                serde_json::from_str::<Value>(
                    r#"[{"peerId":"12D3KooWaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                        {"peerId":"12D3KooWbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]"#,
                )
                .unwrap(),
            ),
            _ => None,
        };
        let mut body = json!({});
        attach_peers(&mut body, live_peer_count(&rpc));
        assert_eq!(body["peers"], json!(2), "{body}");

        // A lone node is a real measurement of 0, not an error.
        let lone = |m: &str| (m == "system_peers").then(|| json!([]));
        let mut body = json!({});
        attach_peers(&mut body, live_peer_count(&lone));
        assert_eq!(body["peers"], json!(0), "{body}");

        // RPC down ⇒ unknown, published as null.
        let down = |_m: &str| None;
        let mut body = json!({});
        attach_peers(&mut body, live_peer_count(&down));
        assert!(body["peers"].is_null(), "unknown must be null: {body}");

        // A non-array answer is not a count either.
        let odd = |m: &str| (m == "system_peers").then(|| json!({"error":"boom"}));
        assert_eq!(live_peer_count(&odd), None);
    }

    // ── row 360: pq_exposure on /status ──────────────────────────────────

    fn pq_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gpn-360-status-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A box that never ran the metric keeps a byte-identical `/status`, and the
    /// record the timer writes is published with the number an operator reads.
    #[test]
    fn pq_exposure_is_omitted_when_absent_and_published_when_present() {
        let dir = pq_dir("present");
        let path = dir.join("pq-exposure.json");
        assert_eq!(read_pq_exposure(path.to_str().unwrap()), PqExposure::Absent);
        let mut body = json!({"address": "5X"});
        let before = body.to_string();
        attach_pq_exposure(&mut body, &PqExposure::Absent, 1_000);
        assert_eq!(body.to_string(), before, "absent must add nothing");
        assert_eq!(body.get("pq_exposure"), None);

        std::fs::write(
            &path,
            serde_json::to_string(&json!({
                "latest": {
                    "at": 1_000_u64, "at_iso": "2026-12-03T07:20:00Z",
                    "share_of_issuance": 0.9991, "bound": 0.995,
                    "distinct_signers": 25, "revealed_held": 18_471_018_u64,
                    "total_issuance": 18_486_749_u64,
                    "migration_complete": false, "alarm": true, "verdict": "fired",
                    "full_history": true
                },
                "history": []
            }))
            .unwrap(),
        )
        .unwrap();
        let st = read_pq_exposure(path.to_str().unwrap());
        let mut body = json!({"address": "5X"});
        attach_pq_exposure(&mut body, &st, 1_000);
        assert_eq!(body["pq_exposure"]["share_of_issuance"], json!(0.9991));
        assert_eq!(body["pq_exposure"]["verdict"], json!("fired"));
        assert_eq!(body["pq_exposure"]["distinct_signers"], json!(25));
        assert_eq!(body.get("pq_exposure_stale"), None, "fresh: not stale");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A corrupt metric must never read as "no exposure": `null` + the reason,
    /// and a two-day-old figure is published *as stale*, not as current.
    #[test]
    fn pq_exposure_corrupt_is_null_and_old_is_marked_stale() {
        let dir = pq_dir("corrupt");
        let path = dir.join("pq-exposure.json");
        std::fs::write(&path, "{not json").unwrap();
        let st = read_pq_exposure(path.to_str().unwrap());
        let mut body = json!({"address": "5X"});
        attach_pq_exposure(&mut body, &st, 1_000);
        assert!(body["pq_exposure"].is_null(), "{body}");
        assert!(body["pq_exposure_error"].as_str().is_some(), "{body}");

        // Right shape, no `latest` → still unknown, never "0 %".
        std::fs::write(&path, "{\"history\": []}").unwrap();
        match read_pq_exposure(path.to_str().unwrap()) {
            PqExposure::Unknown(why) => assert!(why.contains("latest"), "{why}"),
            other => panic!("expected Unknown, got {other:?}"),
        }

        // Old record: published, with the age named.
        let rec = PqExposure::Present(json!({
            "at": 1_000_u64, "at_iso": "2026-12-01T07:20:00Z", "share_of_issuance": 0.9991
        }));
        let mut body = json!({});
        attach_pq_exposure(&mut body, &rec, 1_000 + PQ_EXPOSURE_STALE_SECS + 3_600);
        assert_eq!(body["pq_exposure"]["share_of_issuance"], json!(0.9991));
        let stale = body["pq_exposure_stale"].as_str().unwrap();
        assert!(stale.contains("49 h ago"), "{stale}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 446: the heartbeat-refused report follows the node's base dir —
    /// GPN_BASE_PATH (what the supervisor passes) wins over GPN_NODE_DATA.
    #[test]
    fn connect_report_base_prefers_gpn_base_path_over_node_data() {
        assert_eq!(
            connect_report_base_dir(
                Some("/tmp/scratch".into()),
                Some("/home/x/.gpn/node".into())
            ),
            std::path::PathBuf::from("/tmp/scratch")
        );
        assert_eq!(
            connect_report_base_dir(Some("  ".into()), Some("/home/x/.gpn/node".into())),
            std::path::PathBuf::from("/home/x/.gpn/node")
        );
        assert_eq!(
            connect_report_base_dir(None, None),
            gpn_agent::firstrun::default_base_path()
        );
    }
}
