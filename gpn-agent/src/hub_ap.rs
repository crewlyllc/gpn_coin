//! AP-side hub-channel plumbing (item #2, `design-offchain-escrow-channels.md`
//! v2). Kept in its own module so the (already large) scheduler handler only
//! gains one small branch: "try the channel path, else fall through to the
//! on-chain escrow path".
//!
//! On-chain interaction is limited to:
//!   * `open_channel` — **once** per (AP, provider) pair, when no live channel
//!     exists (looked up via `ChannelIndex`, so a restart adopts rather than
//!     re-opens);
//!   * `close_channel` — cooperatively, when the provider balance crosses a
//!     threshold or the nonce gap is large.
//!
//! The job itself is: signed `Assignment` → HTTP POST to the provider's
//! `/channel/job` → signed `JobResultMsg` → local state update. Zero extrinsics.

use crate::chain::signer::Sr25519Signer;
use crate::chain::{ChainClient, OnChainChannel};
use crate::hub_channel::{
    now_ms, Assignment, ChannelState, HubChannel, HubRegistry, JobResultMsg, PubKey,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default per-job deadline for text/tool work. A chat completion on the
/// measured fleet is well under 2 s; 180 s is already enormous headroom.
pub const DEFAULT_JOB_DEADLINE_MS: u64 = 180_000;

/// Default per-job deadline for media work (image render, audio clip).
///
/// A cold sd-turbo render after a restart took **276 s** end to end
/// (2026-11-26 18:28:14 → 18:32:50 PT, model re-download included), so the
/// shared 180 s text deadline declared failure on a render that finished 96 s
/// later and was published. 900 s keeps a comfortable margin over the coldest
/// measured path; `GPN_HUB_MEDIA_DEADLINE_MS` overrides it.
pub const DEFAULT_MEDIA_DEADLINE_MS: u64 = 900_000;

/// Everything the handler needs to route a job off-chain.
pub struct HubCtx {
    pub enabled: bool,
    /// Value-based settlement policy (`settle` by default: expensive jobs go
    /// on chain, cheap ones batch over a channel).
    pub policy: crate::settle_policy::SettlePolicy,
    pub signer: Arc<Sr25519Signer>,
    pub registry: Mutex<HubRegistry>,
    pub path: std::path::PathBuf,
    /// Deposit locked when a new hub channel is opened (base units).
    ///
    /// This is **per (AP, provider) pair**, NOT per user: the AP aggregates every
    /// user onto one channel per provider, so peak *user* concurrency needs no
    /// extra capital. Total locked = (providers we hold a channel with) × this.
    pub deposit: u128,
    /// Channel TTL in blocks.
    pub ttl: u32,
    /// Scheduled (time-based) cooperative settlement interval, in seconds.
    /// The provider carries up to this much unredeemed credit — that is the
    /// accepted counterparty/FX exposure, shortened by the safety valves below
    /// or by an operator-initiated close.
    pub settle_secs: u64,
    /// Cooperative close when the provider's off-chain balance reaches this.
    /// A **safety valve** that can fire earlier than `settle_secs`.
    pub close_at: u128,
    /// ...or when this many off-chain updates have accumulated (safety valve).
    pub close_nonce: u64,
    /// Per-job wall-clock deadline for the provider (text/tool inference).
    pub job_deadline_ms: u64,
    /// Per-job wall-clock deadline for **media** jobs (image render, TTS clip).
    ///
    /// Separate from [`Self::job_deadline_ms`] because the two costs differ by
    /// two orders of magnitude: a chat completion is <2 s, while a cold
    /// sd-turbo render after a restart was measured at **276 s** (2026-11-26
    /// 18:28→18:32 PT). The single 180 s deadline gave up on work the provider
    /// then completed and published, so the caller saw "unavailable" (row 287).
    pub media_deadline_ms: u64,
    /// Providers whose `/channel/job` endpoint refused/failed, with a retry-after.
    pub unsupported: Mutex<HashMap<String, Instant>>,
    /// One submission gate per channel (keyed by provider address).
    ///
    /// `HubChannel::begin_job` prices the next state off `self.state`, which
    /// only advances when a *result* is applied — so two overlapping jobs would
    /// both sign `state_before = S(n)` and the provider would reject the second
    /// with `StaleStateBefore` (observed live as HTTP 409 on concurrent image
    /// submissions). Holding this gate across price → POST → apply makes
    /// concurrent jobs take turns instead of racing for the same nonce.
    pub submit_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// How many times a submission may be re-priced after the provider rejects it
/// with a stale pre-state before the job is declared unservable.
const STALE_STATE_ATTEMPTS: u32 = 3;

impl HubCtx {
    pub fn from_env(signer_uri: &str) -> Arc<Self> {
        let mode = std::env::var("GPN_ESCROW_MODE")
            .unwrap_or_else(|_| "settle".to_string())
            .to_ascii_lowercase();
        let deposit: u128 = std::env::var("GPN_HUB_CHANNEL_DEPOSIT")
            .ok()
            .and_then(|s| s.parse().ok())
            // 50 GPN per (AP, provider) pair. The AP aggregates ALL users onto
            // one channel per provider, so this is the capital cost of serving
            // one provider — not of serving one user.
            .unwrap_or(50_000_000_000_000);
        // TTL must comfortably exceed the settlement interval, or a channel
        // would expire (on-chain `expires_at`) before its scheduled settle:
        // 9000 blocks ≈ 30 h at the observed ~12 s median (~37 h at a 15 s
        // target), against a 24 h settle cadence. Blocks vary 3–90 s on this
        // testnet, so wall-clock TTL drifts — the block count is what the
        // pallet enforces.
        let ttl: u32 = std::env::var("GPN_HUB_CHANNEL_TTL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(9000);
        // Settlement is TIME-driven (24 h by default). `close_at`/`close_nonce`
        // remain as safety valves that may fire earlier.
        let settle_secs: u64 = std::env::var("GPN_HUB_SETTLE_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(86_400);
        // Settlement fires on whichever comes FIRST:
        //   * `close_at` — half the deposit (25 GPN of a 50 GPN channel). This
        //     is the load-driven trigger: under volume the channel tops out and
        //     settles early instead of carrying a big unredeemed balance.
        //   * `settle_secs` — the 24 h floor, for idle/low-volume channels.
        //   * `close_nonce` — a very high valve against a flood of tiny updates.
        let close_at: u128 = std::env::var("GPN_HUB_CLOSE_AT")
            .ok()
            .and_then(|s| s.parse().ok())
            // Half the 50 GPN deposit.
            .unwrap_or(25_000_000_000_000);
        let close_nonce: u64 = std::env::var("GPN_HUB_CLOSE_NONCE")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(50_000);
        let job_deadline_ms: u64 = std::env::var("GPN_HUB_JOB_DEADLINE_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_JOB_DEADLINE_MS);
        let media_deadline_ms: u64 = std::env::var("GPN_HUB_MEDIA_DEADLINE_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_MEDIA_DEADLINE_MS);
        let path = match std::env::var("GPN_HUB_STATE") {
            Ok(p) => std::path::PathBuf::from(p),
            Err(_) => {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                std::path::PathBuf::from(format!("{home}/.gpn/hub_channels.json"))
            }
        };
        let signer = Sr25519Signer::from_uri(signer_uri).expect("hub signer");
        // Channel capability is a *fact*, not a policy: it exists when the
        // operator has not turned the module off and there is a deposit.
        let mut policy = crate::settle_policy::SettlePolicy::from_env(true);
        let enabled = policy.mode != crate::settle_policy::EscrowMode::Off && deposit > 0;
        policy.channel_available = enabled;
        println!("{}", policy.banner());
        let registry = HubRegistry::load(&path);
        // Capital is per (AP, provider) pair — users share the channel — so the
        // total float is the sum of the *live channels'* deposits, not anything
        // multiplied by user count.
        let live = registry.channels.len();
        let locked: u128 = registry.channels.values().map(|c| c.deposit).sum();
        println!(
            "[hub] capital: {} channel(s) × {} GPN = {} GPN locked (per AP-provider pair; users share these)",
            live,
            deposit as f64 / crate::settle_policy::GPN_UNITS as f64,
            locked as f64 / crate::settle_policy::GPN_UNITS as f64,
        );
        if enabled {
            println!(
                "[hub] off-chain escrow ENABLED (mode={}, deposit={}, ttl={} blocks, settle_every={}s, close_at={}, state={})",
                mode,
                deposit,
                ttl,
                settle_secs,
                close_at,
                path.display()
            );
        } else {
            println!("[hub] off-chain escrow disabled (GPN_ESCROW_MODE={mode}, deposit={deposit}) — per-job on-chain escrow");
        }
        Arc::new(Self {
            enabled,
            policy,
            signer: Arc::new(signer),
            registry: Mutex::new(registry),
            path,
            deposit,
            ttl,
            settle_secs,
            close_at,
            close_nonce,
            job_deadline_ms,
            media_deadline_ms,
            unsupported: Mutex::new(HashMap::new()),
            submit_locks: Mutex::new(HashMap::new()),
        })
    }

    /// The submission gate for one channel (provider address). Cloned out of
    /// the map so the caller holds an `Arc` and never the map lock itself.
    pub fn submission_gate(&self, provider_hex: &str) -> Arc<Mutex<()>> {
        let mut m = self.submit_locks.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(provider_hex.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn mark_unsupported(&self, provider: &str) {
        self.unsupported.lock().unwrap().insert(
            provider.to_string(),
            Instant::now() + Duration::from_secs(60),
        );
    }

    fn is_unsupported(&self, provider: &str) -> bool {
        let mut m = self.unsupported.lock().unwrap();
        match m.get(provider) {
            Some(until) if *until > Instant::now() => true,
            Some(_) => {
                m.remove(provider);
                false
            }
            None => false,
        }
    }
}

/// The provider serves the channel endpoint one port above its `/status`
/// heartbeat (8093 → 8094), same convention as the passthrough `/infer` call.
pub fn channel_endpoint(status_url: &str) -> Option<String> {
    let u = status_url.trim_end_matches('/');
    let u = u.strip_suffix("/status").unwrap_or(u);
    let (scheme, rest) = u.split_once("://")?;
    let hostport = rest.split('/').next()?;
    let (host, port) = hostport.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    Some(format!(
        "{scheme}://{host}:{}/channel/job",
        port.checked_add(1)?
    ))
}

/// Why [`channel_endpoint`] could not produce a dialable URL (#181).
///
/// The two cases are **not** the same failure and must not read the same way in
/// the log. A `pull://` status URL means the box publishes no inbound port at
/// all: it pulls its work from the AP, so it can never be dialled. That is
/// structural — the box did not refuse anything, it is unreachable by design —
/// and an operator who reads "refused" will go looking for a firewall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelEndpointFailure {
    /// `status_url` is a `pull://` scheme: pull-only box, no dialable endpoint.
    PullOnly,
    /// The URL is not `pull://` but carries no usable `host:port`.
    Undialable,
}

pub fn channel_endpoint_failure(status_url: &str) -> ChannelEndpointFailure {
    let u = status_url.trim();
    if u.starts_with("pull://") {
        ChannelEndpointFailure::PullOnly
    } else {
        ChannelEndpointFailure::Undialable
    }
}

/// One honest line per pull-only box, instead of one per routed job.
///
/// Returns `true` the first time it is called for `provider` in this process.
/// The set is keyed by provider address so it is bounded by the number of
/// providers the AP has ever routed to, not by the job rate.
fn note_pull_only_once(provider: &str) -> bool {
    static NOTED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let set = NOTED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    set.lock()
        .map(|mut s| s.insert(provider.to_string()))
        .unwrap_or(false)
}

/// Ask the provider whether it serves the channel protocol, **before** the AP
/// opens (and funds) a channel. A provider on an older build 404s here, so no
/// deposit is ever locked against a peer that cannot use it.
/// Ask `GET {base}/channel/status` whether this endpoint speaks the channel
/// protocol before the AP opens and funds anything.
pub fn probe_channel_endpoint(job_url: &str) -> bool {
    let Some(base) = job_url.strip_suffix("/channel/job") else {
        return false;
    };
    let url = format!("{base}/channel/status");
    let Ok(c) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(2_500))
        .build()
    else {
        return false;
    };
    match c.get(&url).send() {
        Ok(r) if r.status().is_success() => r
            .json::<serde_json::Value>()
            .map(|v| v.get("channel").and_then(|x| x.as_bool()).unwrap_or(false))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn probe_channel_support(status_url: &str) -> bool {
    let Some(job_url) = channel_endpoint(status_url) else {
        return false;
    };
    probe_channel_endpoint(&job_url)
}

#[derive(Debug)]
pub struct ChannelJobOut {
    pub channel_id: u64,
    pub job_id: u64,
    pub text: String,
    pub usage: Option<(u32, u32)>,
    pub balance_provider: u128,
    /// What the provider actually charged for this job (item #63). Equals
    /// `ceiling` for a legacy provider or an unmeasured job.
    pub charge: u128,
}

/// Why a channel job did not complete.
///
/// The distinction is a **money-safety** one, not a cosmetic one:
///
/// * [`ChannelFail::NotAttempted`] — no value moved. The assignment never
///   reached a provider (hub disabled, no channel capacity, provider does not
///   speak the protocol, connect error) or the provider explicitly rejected it
///   at accept-time (HTTP 4xx), or it refunded the job after failing mid-run.
///   The caller **must** fall back to the on-chain path.
/// * [`ChannelFail::Ambiguous`] — the assignment was delivered and may have
///   been accepted. The provider holds the AP's pre-signed `sig_settle`, so it
///   can force-close and collect even if we never saw the result. Falling back
///   to on-chain here would charge the caller **twice**. The caller must
///   surface an error and leave the pending entry to expire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelFail {
    /// Nothing was paid; safe to use the on-chain escrow path instead.
    NotAttempted(String),
    /// Possibly accepted by the provider; do NOT pay a second time.
    Ambiguous(String),
}

impl ChannelFail {
    /// True when the caller may safely fall back to the on-chain path.
    pub fn fallback_ok(&self) -> bool {
        matches!(self, ChannelFail::NotAttempted(_))
    }
    pub fn reason(&self) -> &str {
        match self {
            ChannelFail::NotAttempted(s) | ChannelFail::Ambiguous(s) => s,
        }
    }
}

/// One channel job on the wire: text (legacy) or a diffusion render.
struct ChannelJobReq<'a> {
    provider_addr_hex: &'a str,
    status_url: &'a str,
    model: &'a str,
    prompt: &'a str,
    max_tokens: u32,
    price: u128,
    /// Per-token rates for actual-usage settlement; `None` = ceiling billing.
    billing: Option<crate::hub_channel::BillingRates>,
    /// Empty = text. `ImageGeneration`/`VideoGeneration` = render job.
    job_kind: &'a str,
    gen: Option<crate::hub_channel::GenParams>,
    /// Present on an audio (speech) job: consent + reference-clip hash.
    audio: Option<crate::hub_channel::AudioParams>,
    /// The reference clip for an audio job, base64 (used once, never stored).
    voice_ref_b64: Option<String>,
    /// Full `/channel/job` URL when the provider serves its generation endpoint
    /// on a different port than `status_url + 1` (the diffusion provider does:
    /// LLM channel = 8094, diffusion channel = 8095).
    endpoint: Option<String>,
}

/// Route one job through the hub channel, reporting *why* it failed.
///
/// `client` may be `None` when a live channel already exists in the registry
/// (no chain call is needed for a per-job settle); tests use that to exercise
/// the wire path with no node.
#[allow(clippy::too_many_arguments)]
pub fn try_channel_job_ex(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_addr_hex: &str,
    status_url: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    price: u128,
) -> Result<ChannelJobOut, ChannelFail> {
    try_channel_job_billed_ex(
        hub,
        rt,
        client,
        provider_addr_hex,
        status_url,
        model,
        prompt,
        max_tokens,
        price,
        None,
    )
}

/// [`try_channel_job_ex`] with per-token rates, so the provider settles at
/// `min(actual usage, price)` and the requestor is refunded the difference in
/// the same signed state update (item #63).
#[allow(clippy::too_many_arguments)]
pub fn try_channel_job_billed_ex(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_addr_hex: &str,
    status_url: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    price: u128,
    billing: Option<crate::hub_channel::BillingRates>,
) -> Result<ChannelJobOut, ChannelFail> {
    run_channel_job(
        hub,
        rt,
        client,
        ChannelJobReq {
            provider_addr_hex,
            status_url,
            model,
            prompt,
            max_tokens,
            price,
            billing,
            job_kind: "",
            gen: None,
            audio: None,
            voice_ref_b64: None,
            endpoint: None,
        },
    )
}

/// Route one **generation** job through the hub channel.
///
/// Identical money semantics to [`try_channel_job_ex`] — same signed
/// assignment, same `NotAttempted` vs `Ambiguous` split — but the assignment
/// carries the render parameters, and `endpoint` lets the caller address a
/// provider whose diffusion channel port differs from `status_url + 1`.
#[allow(clippy::too_many_arguments)]
pub fn try_channel_gen_job(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_addr_hex: &str,
    status_url: &str,
    endpoint: Option<String>,
    model: &str,
    prompt: &str,
    job_kind: &str,
    gen: crate::hub_channel::GenParams,
    price: u128,
) -> Result<ChannelJobOut, ChannelFail> {
    run_channel_job(
        hub,
        rt,
        client,
        ChannelJobReq {
            provider_addr_hex,
            status_url,
            model,
            prompt,
            max_tokens: 0,
            price,
            billing: None,
            job_kind,
            gen: Some(gen),
            audio: None,
            voice_ref_b64: None,
            endpoint,
        },
    )
}

/// Route one **audio** (text-to-speech) job through the hub channel.
///
/// Same money semantics as [`try_channel_gen_job`]: the assignment carries
/// [`crate::hub_channel::AudioParams`] (consent + the reference clip's sha256)
/// and the clip itself, and `price` is the ceiling the provider bills its
/// measured output seconds against.
#[allow(clippy::too_many_arguments)]
pub fn try_channel_audio_job(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_addr_hex: &str,
    status_url: &str,
    endpoint: Option<String>,
    model: &str,
    text: &str,
    audio: crate::hub_channel::AudioParams,
    voice_ref_b64: Option<String>,
    price: u128,
) -> Result<ChannelJobOut, ChannelFail> {
    run_channel_job(
        hub,
        rt,
        client,
        ChannelJobReq {
            provider_addr_hex,
            status_url,
            model,
            prompt: text,
            max_tokens: 0,
            price,
            billing: None,
            job_kind: "AudioGeneration",
            gen: None,
            audio: Some(audio),
            voice_ref_b64,
            endpoint,
        },
    )
}

fn run_channel_job(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    req: ChannelJobReq<'_>,
) -> Result<ChannelJobOut, ChannelFail> {
    let ChannelJobReq {
        provider_addr_hex,
        status_url,
        model,
        prompt,
        max_tokens,
        price,
        billing,
        job_kind,
        gen,
        audio,
        voice_ref_b64,
        endpoint,
    } = req;
    let no = |m: &str| Err(ChannelFail::NotAttempted(m.to_string()));
    if !hub.enabled {
        return no("hub disabled (GPN_ESCROW_MODE=onchain/off)");
    }
    if price == 0 {
        return no("channel price is zero");
    }
    let Some(provider_pub) = PubKey::parse(provider_addr_hex) else {
        return no("provider address is not a valid sr25519 key");
    };
    if hub.is_unsupported(provider_addr_hex) {
        return no("provider does not speak /channel (recently refused)");
    }
    let Some(endpoint) = endpoint.or_else(|| channel_endpoint(status_url)) else {
        // #181: say which kind of unreachable this is. A pull-only box is not
        // refusing the job — it has no address to refuse from — so the old
        // "cannot derive the … channel endpoint" wording sent an operator
        // hunting for a fault that does not exist.
        return match channel_endpoint_failure(status_url) {
            ChannelEndpointFailure::PullOnly => {
                if note_pull_only_once(provider_addr_hex) {
                    eprintln!(
                        "[hub] provider {provider_addr_hex} is pull-only (status_url {status_url}) — \
                         channel mode is dial-only, so this box cannot be sent a channel job at all. \
                         Not a refusal: it publishes no inbound endpoint. Channel-mode requests fall \
                         back to on-chain for it (#181). Logged once per box."
                    );
                }
                no("pull-only box (no dialable endpoint — channel mode is dial-only, not a refusal; #181)")
            }
            ChannelEndpointFailure::Undialable => {
                let msg = format!(
                    "cannot derive the provider's channel endpoint from its status URL ({status_url} has no usable host:port)"
                );
                no(&msg)
            }
        };
    };
    // Only pay for a channel open when the provider actually speaks the
    // protocol. Existing channels skip the probe (they already worked), which is
    // the normal case after the first job.
    let have_channel = {
        let reg = hub.registry.lock().unwrap();
        reg.channels
            .get(provider_addr_hex)
            .map(|c| c.state.balance_requestor > 0)
            .unwrap_or(false)
    };
    if !have_channel && !probe_channel_endpoint(&endpoint) {
        let msg = format!(
            "provider {provider_addr_hex} does not serve /channel/status — staying on-chain (no channel opened)"
        );
        eprintln!("[hub] {msg}");
        hub.mark_unsupported(provider_addr_hex);
        return Err(ChannelFail::NotAttempted(msg));
    }
    // Serialize this channel: the next state is priced off the channel's
    // current state, which only advances when a result is applied, so two
    // concurrent jobs would otherwise sign the same `state_before` and one of
    // them would be rejected `StaleStateBefore`. The gate is per channel (i.e.
    // per provider account), so different providers still run in parallel.
    let gate = hub.submission_gate(provider_addr_hex);
    let _gate = gate.lock().unwrap_or_else(|e| e.into_inner());

    let channel_id = match ensure_hub_channel(hub, rt, client, provider_addr_hex, &provider_pub) {
        Some(id) => id,
        None => return no("no usable channel (open/funding failed or channel settled on chain)"),
    };

    // Price → sign → submit. Re-priced (bounded) when the provider answers with
    // a stale pre-state: that is a *transient* condition — some other update
    // advanced the channel between our read and its `accept` — not proof that
    // the channel is unusable, so it must never be reported as a channel
    // failure on the first occurrence.
    let is_gen = gen.is_some() || audio.is_some();
    // Media work is not priced in seconds of text: a cold render is two orders
    // of magnitude slower than a chat completion, so it gets its own wall-clock
    // budget (row 287). One value for the whole attempt loop, so a stale-state
    // retry cannot shorten the job's deadline between attempts.
    let job_deadline_ms = if is_gen {
        hub.media_deadline_ms
    } else {
        hub.job_deadline_ms
    };
    let mut attempt: u32 = 0;
    let (job_id, resp) = loop {
        attempt += 1;

        // Price the job under the registry lock, then release it for the HTTP call.
        let assignment: Assignment = {
            let mut reg = hub.registry.lock().unwrap();
            let Some(ch) = reg.channels.get_mut(provider_addr_hex) else {
                return no("channel disappeared from the registry");
            };
            if ch.channel_id != channel_id {
                return no("channel id changed under us");
            }
            let job_id = next_job_id();
            let deadline = now_ms().saturating_add(job_deadline_ms);
            if let Some(au) = audio.clone() {
                match ch.begin_job_audio_for(
                    &hub.signer,
                    provider_pub,
                    job_id,
                    model,
                    prompt,
                    au,
                    voice_ref_b64.clone(),
                    price,
                    deadline,
                ) {
                    Ok(a) => {
                        let _ = reg.save(&hub.path);
                        a
                    }
                    Err(e) => {
                        eprintln!("[hub] cannot price audio job on channel {channel_id}: {e}");
                        return Err(ChannelFail::NotAttempted(format!(
                            "cannot price audio job on channel {channel_id}: {e}"
                        )));
                    }
                }
            } else if let Some(g) = gen.clone() {
                match ch.begin_job_gen_for(
                    &hub.signer,
                    provider_pub,
                    job_id,
                    model,
                    prompt,
                    job_kind,
                    g,
                    price,
                    deadline,
                ) {
                    Ok(a) => {
                        let _ = reg.save(&hub.path);
                        a
                    }
                    Err(e) => {
                        eprintln!("[hub] cannot price gen job on channel {channel_id}: {e}");
                        return Err(ChannelFail::NotAttempted(format!(
                            "cannot price gen job on channel {channel_id}: {e}"
                        )));
                    }
                }
            } else {
                let begun = match billing {
                    Some(rates) => ch.begin_job_billed_for(
                        &hub.signer,
                        provider_pub,
                        job_id,
                        model,
                        prompt,
                        max_tokens,
                        rates,
                        700,
                        price,
                        deadline,
                    ),
                    None => ch.begin_job_for(
                        &hub.signer,
                        provider_pub,
                        job_id,
                        model,
                        prompt,
                        max_tokens,
                        700,
                        price,
                        deadline,
                    ),
                };
                match begun {
                    Ok(a) => {
                        let _ = reg.save(&hub.path);
                        a
                    }
                    Err(e) => {
                        eprintln!("[hub] cannot price job on channel {channel_id}: {e}");
                        return Err(ChannelFail::NotAttempted(format!(
                            "cannot price job on channel {channel_id}: {e}"
                        )));
                    }
                }
            }
        };
        let job_id = assignment.job_id;

        let body = match serde_json::to_string(&assignment) {
            Ok(b) => b,
            Err(e) => {
                expire_pending(hub, provider_addr_hex, job_id);
                return no(&format!("assignment serialization failed: {e}"));
            }
        };
        let http = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(job_deadline_ms.max(5_000)))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                abort_pending(hub, provider_addr_hex, job_id);
                return no(&format!("http client: {e}"));
            }
        };
        let resp = match http.post(&endpoint).body(body).send() {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                let code = r.status().as_u16();
                let detail = r.text().unwrap_or_default();
                let msg = format!("provider {provider_addr_hex} /channel/job -> HTTP {code}");
                eprintln!("[hub] {msg}");
                // `StaleStateBefore`: the provider's channel moved between our read
                // and its `accept`. Nothing was committed (it refuses before it
                // charges), so drop the pending entry and re-price against the
                // fresh state instead of declaring the channel dead.
                let stale = code == 409
                    && (detail.contains("state_before") || detail.contains("StaleStateBefore"));
                if stale {
                    abort_pending(hub, provider_addr_hex, job_id);
                    // Row 288: the 409 body carries the provider's real state;
                    // adopt it, or the next attempt re-signs the same stale
                    // `state_before` and the channel wedges until a human
                    // edits `hub_channels.json`.
                    adopt_state_from_409(hub, provider_addr_hex, &detail);
                    if attempt >= STALE_STATE_ATTEMPTS {
                        eprintln!(
                        "[hub] job {job_id}: channel state still stale after {attempt} attempt(s) — \
                         not retrying further (nothing was charged)"
                    );
                        return Err(ChannelFail::NotAttempted(format!(
                            "{msg}: channel state stayed stale after {attempt} attempts ({detail})"
                        )));
                    }
                    let backoff_ms = 50u64 << (attempt - 1);
                    eprintln!(
                    "[hub] job {job_id}: stale channel state (attempt {attempt}/{STALE_STATE_ATTEMPTS}) \
                     — re-pricing against the fresh state in {backoff_ms} ms"
                );
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                    continue;
                }
                if (400..500).contains(&code) {
                    // Accept-time rejection: `ProviderChannel::accept` refused the
                    // assignment, so the provider committed nothing. Only an absent
                    // endpoint (404/405/501) is evidence the provider does not
                    // speak the protocol; a 4xx on a real endpoint is a per-job
                    // rejection and must not poison the provider for 60 s.
                    if matches!(code, 404 | 405 | 501) {
                        hub.mark_unsupported(provider_addr_hex);
                    }
                    abort_pending(hub, provider_addr_hex, job_id);
                    return Err(ChannelFail::NotAttempted(format!("{msg} ({detail})")));
                }
                // 5xx: the provider may have accepted and then crashed mid-run.
                // Keep the pending entry; do NOT let the caller pay again.
                return Err(ChannelFail::Ambiguous(format!(
                    "{msg} (work may have started; not falling back)"
                )));
            }
            Err(e) => {
                let msg = format!("provider {provider_addr_hex} /channel/job unreachable: {e}");
                eprintln!("[hub] {msg} — falling back");
                hub.mark_unsupported(provider_addr_hex);
                abort_pending(hub, provider_addr_hex, job_id);
                return Err(ChannelFail::NotAttempted(msg));
            }
        };
        break (job_id, resp);
    };
    let result: JobResultMsg = match resp.json() {
        Ok(v) => v,
        Err(e) => {
            // The provider answered 200 and we cannot read it: it may have run
            // the work and committed the state. Ambiguous by construction.
            let msg = format!("provider {provider_addr_hex} returned an unparsable result: {e}");
            eprintln!("[hub] {msg}");
            hub.mark_unsupported(provider_addr_hex);
            return Err(ChannelFail::Ambiguous(format!(
                "{msg} (job {job_id} left pending; it will expire)"
            )));
        }
    };

    // Row 429: a rekeyed provider signs the result with its authorised
    // ML-DSA-65 key; fetch the on-chain AuthorisedKeys once (outside the
    // registry lock) so `complete_job` can verify it.
    let provider_authorised: Option<(u8, u8, Vec<u8>)> = match (&result.sig_provider.0, client) {
        (crate::hub_channel::SigScheme::MlDsa65 { .. }, Some(c)) => rt
            .block_on(crate::pq::fetch_authorised_key(
                c.endpoint(),
                &result.provider.0,
            ))
            .ok()
            .flatten(),
        _ => None,
    };
    let mut reg = hub.registry.lock().unwrap();
    let applied = {
        let Some(ch) = reg.channels.get_mut(provider_addr_hex) else {
            return Err(ChannelFail::Ambiguous(
                "channel vanished before apply".into(),
            ));
        };
        let provider_before = ch.state.balance_provider;
        match ch.complete_job_with_authorised(
            &result,
            provider_authorised
                .as_ref()
                .map(|(sch, salt, pk)| (*sch, *salt, pk.as_slice())),
        ) {
            Ok(()) => Some((
                ch.channel_id,
                ch.state.nonce,
                ch.state.balance_provider,
                ch.state.balance_provider.saturating_sub(provider_before),
            )),
            Err(e) => {
                eprintln!(
                    "[hub] rejected provider result for job {}: {e}",
                    result.job_id
                );
                None
            }
        }
    };
    let Some((channel_id, nonce, balance_provider, charge)) = applied else {
        // We received a signed result we cannot apply. The provider may already
        // have advanced its own state, so the caller must not pay again.
        return Err(ChannelFail::Ambiguous(format!(
            "provider result for job {job_id} rejected; channel state not advanced"
        )));
    };
    let _ = reg.save(&hub.path);
    drop(reg);
    let usage = if result.prompt_tokens > 0 || result.completion_tokens > 0 {
        Some((result.prompt_tokens, result.completion_tokens))
    } else {
        None
    };
    // Billing observability (item #63): a short answer must be visibly cheaper
    // than the ceiling, and an unmeasured one must be visibly at the ceiling.
    // Row 415: a *refund* moved no value (`complete_job` reverted the state), so
    // it must never be reported as a charge or as a served job.
    if let Some((sink, line)) = billing_line(result.ok, result.job_id, charge, price, usage, is_gen)
    {
        match sink {
            LogSink::Stdout => println!("{line}"),
            LogSink::Stderr => eprintln!("{line}"),
        }
    }
    println!(
        "{}",
        settlement_line(
            result.ok,
            result.job_id,
            channel_id,
            nonce,
            balance_provider
        )
    );
    if !result.ok {
        // The provider signed a *refund*: balances reverted, nonce advanced.
        // No value moved, so the caller may safely try the on-chain path.
        return Err(ChannelFail::NotAttempted(format!(
            "provider refunded job {}: {}",
            result.job_id, result.output
        )));
    }
    // Row 386: this job settled off-chain, so it will never appear in the
    // chain's `JobState` that `GET /jobs` enumerates. Record it here — the one
    // point every lane (chat, /v1/jobs, image, audio) funnels through — so the
    // jobs listing and the canary proof can see work done on the channel lane.
    crate::channel_jobs::record(
        result.job_id,
        provider_addr_hex,
        channel_id,
        if job_kind.is_empty() { "llm" } else { job_kind },
    );
    Ok(ChannelJobOut {
        channel_id,
        job_id: result.job_id,
        text: result.output,
        usage,
        balance_provider,
        charge,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LogSink {
    Stdout,
    Stderr,
}

/// The billing line for one settled channel job (item #63, corrected by row 415).
///
/// Row 415: the refund check ran *after* this log, so a refunded job — balances
/// reverted, `charge == 0` — was announced as `charged the full ceiling`
/// (measured 2026-12-13 09:56:42 PT: job 1797184601797 refunded by the provider
/// with `token repeat limit reached`, AP logged `charged the full ceiling
/// 869903416` and `job served off-chain`, while no value moved).
fn billing_line(
    ok: bool,
    job_id: u64,
    charge: u128,
    price: u128,
    usage: Option<(u32, u32)>,
    is_gen: bool,
) -> Option<(LogSink, String)> {
    if !ok {
        let toks = match usage {
            Some((p, c)) => format!("; {p} prompt + {c} completion tokens reported"),
            None => String::new(),
        };
        return Some((
            LogSink::Stdout,
            format!(
                "[hub] job {job_id}: provider REFUNDED — nothing charged, the {price} ceiling was released{toks}"
            ),
        ));
    }
    match usage {
        Some((p, c)) if charge < price => Some((
            LogSink::Stdout,
            format!(
                "[hub] job {job_id} billed {charge} of the {price} ceiling ({p} prompt + {c} completion tokens)"
            ),
        )),
        Some(_) => None,
        // A generation job has no token usage and is billed its fixed price —
        // that is not a missing measurement, so do not cry wolf.
        None if is_gen => None,
        None => Some((
            LogSink::Stderr,
            format!(
                "[hub] job {job_id}: provider reported no usage — charged the full ceiling {price}"
            ),
        )),
    }
}

/// The settlement line for one settled channel job: `served` only when the
/// provider actually delivered a result; a refund says so (row 415).
fn settlement_line(
    ok: bool,
    job_id: u64,
    channel_id: u64,
    nonce: u64,
    balance_provider: u128,
) -> String {
    let verb = if ok { "served" } else { "refunded" };
    format!(
        "[hub] job {job_id} {verb} off-chain on channel {channel_id} (nonce {nonce}, provider balance {balance_provider})"
    )
}

/// Route one job through the hub channel. `None` = channel path unavailable or
/// failed; see [`try_channel_job_ex`] when the caller needs to know whether
/// falling back is safe (i.e. whether any money could have moved).
#[allow(clippy::too_many_arguments)]
pub fn try_channel_job(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: &ChainClient,
    provider_addr_hex: &str,
    status_url: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
    price: u128,
) -> Option<ChannelJobOut> {
    try_channel_job_ex(
        hub,
        rt,
        Some(client),
        provider_addr_hex,
        status_url,
        model,
        prompt,
        max_tokens,
        price,
    )
    .ok()
}

fn expire_pending(hub: &HubCtx, provider: &str, job_id: u64) {
    let mut reg = hub.registry.lock().unwrap();
    if let Some(ch) = reg.channels.get_mut(provider) {
        let _ = ch.expire_pending(job_id);
        let _ = reg.save(&hub.path);
    }
}

/// Row 288: the provider answered 409 because our `state_before` was stale, and
/// its body carries the state it actually holds. Adopt that state so the retry
/// is priced off the provider's copy instead of our own stale mirror — the
/// retry-from-mirror loop was the bug (`StaleStateBefore` forever, then every
/// later job on the channel 409s until a human edits the JSON).
///
/// Returns true when a state was adopted (and the retry is worth making).
fn adopt_state_from_409(hub: &HubCtx, provider: &str, detail: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Reject {
        state: Option<crate::hub_channel::ChannelState>,
    }
    let Some(state) = serde_json::from_str::<Reject>(detail)
        .ok()
        .and_then(|r| r.state)
    else {
        return false;
    };
    let mut reg = hub.registry.lock().unwrap();
    let Some(ch) = reg.channels.get_mut(provider) else {
        return false;
    };
    match ch.adopt_provider_state(state) {
        Ok(()) => {
            let (channel_id, nonce, balance) =
                (ch.channel_id, ch.state.nonce, ch.state.balance_provider);
            let _ = reg.save(&hub.path);
            println!(
                "[hub] adopted provider state on channel {channel_id}: nonce {nonce} (provider balance {balance}) — re-pricing from the provider's copy"
            );
            true
        }
        Err(e) => {
            eprintln!("[hub] provider 409 offered an unusable state: {e} (keeping our mirror)");
            false
        }
    }
}

/// Drop a pending entry whose assignment provably never reached a provider.
fn abort_pending(hub: &HubCtx, provider: &str, job_id: u64) {
    let mut reg = hub.registry.lock().unwrap();
    if let Some(ch) = reg.channels.get_mut(provider) {
        ch.abort_pending(job_id);
        let _ = reg.save(&hub.path);
    }
}

/// Monotone off-chain job id. Local to this AP (it never goes on chain), but
/// unique per process *and* across restarts via the millisecond component.
fn next_job_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let wall = now_ms();
    loop {
        let prev = LAST.load(Ordering::Relaxed);
        let cand = wall.max(prev + 1);
        if LAST
            .compare_exchange(prev, cand, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return cand;
        }
    }
}

/// Reuse the live channel for this provider, adopting one found on chain, or
/// open it (the single on-chain tx of the whole path).
fn ensure_hub_channel(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_hex: &str,
    provider_pub: &PubKey,
) -> Option<u64> {
    {
        let reg = hub.registry.lock().unwrap();
        if let Some(ch) = reg.channels.get(provider_hex) {
            if ch.state.balance_requestor > 0 {
                return Some(ch.channel_id);
            }
        }
    }

    // A channel that is not in the registry needs a chain read (and possibly an
    // `open_channel`). Without a chain client there is nothing safe to do.
    let client = client?;
    let ap_pub = hub.signer.public_key();
    let mut id = rt.block_on(client.get_channel_id(&ap_pub, &provider_pub.0));
    if id.is_none() {
        println!(
            "[hub] opening channel → {provider_hex} (deposit={} ttl={} blocks, once)",
            hub.deposit, hub.ttl
        );
        match rt.block_on(client.open_channel(provider_pub.0, hub.deposit, hub.ttl)) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("[hub] open_channel failed: {e}");
                return None;
            }
        }
        // Inclusion is confirmed by submit_signed; the index write is in the
        // same block, but allow a couple of reads for RPC head lag.
        id = rt.block_on(client.get_channel_id(&ap_pub, &provider_pub.0));
        for _ in 0..10 {
            if id.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            id = rt.block_on(client.get_channel_id(&ap_pub, &provider_pub.0));
        }
    }
    let channel_id = id?;

    let onchain: Option<OnChainChannel> = rt.block_on(client.get_channel(channel_id));
    let (deposit, state) = match onchain {
        Some(c) if c.is_open => {
            let deposit = c
                .deposit
                .max(c.balance_requestor.saturating_add(c.balance_provider));
            (
                deposit,
                ChannelState {
                    balance_requestor: c.balance_requestor,
                    balance_provider: c.balance_provider,
                    nonce: c.nonce,
                },
            )
        }
        Some(_) => {
            eprintln!("[hub] channel {channel_id} is settled on chain; will reopen next time");
            return None;
        }
        None => (hub.deposit, ChannelState::new(hub.deposit)),
    };

    let mut reg = hub.registry.lock().unwrap();
    reg.channels.insert(
        provider_hex.to_string(),
        HubChannel::with_state(channel_id, deposit, state),
    );
    let _ = reg.save(&hub.path);
    println!("[hub] channel {channel_id} ready for {provider_hex} (deposit {deposit})");
    Some(channel_id)
}

/// Row 438: keep a payment channel warm for a provider so the first job does
/// not pay the ~53 s `open_channel` confirmation wait.
///
/// Runs the exact path `run_channel_job` uses before pricing a job
/// (`probe_channel_endpoint` → `ensure_hub_channel`) on a background thread —
/// nothing about the money semantics changes. Returns `true` when the provider
/// already had, adopted, or just opened a funded channel in the registry;
/// `false` means nothing changed and the request path behaves as before. After
/// a scheduled settlement removes the channel, the next pass opens a fresh one
/// before a request needs it.
pub fn warm_channel(
    hub: &HubCtx,
    rt: &tokio::runtime::Runtime,
    client: Option<&ChainClient>,
    provider_addr_hex: &str,
    status_url: &str,
) -> bool {
    if !hub.enabled {
        return false;
    }
    let Some(provider_pub) = PubKey::parse(provider_addr_hex) else {
        return false;
    };
    {
        let reg = hub.registry.lock().unwrap();
        if reg
            .channels
            .get(provider_addr_hex)
            .map(|c| c.state.balance_requestor > 0)
            .unwrap_or(false)
        {
            return true;
        }
    }
    let Some(client) = client else {
        return false;
    };
    if hub.is_unsupported(provider_addr_hex) {
        return false;
    }
    let Some(endpoint) = channel_endpoint(status_url) else {
        return false;
    };
    if !probe_channel_endpoint(&endpoint) {
        hub.mark_unsupported(provider_addr_hex);
        return false;
    }
    let gate = hub.submission_gate(provider_addr_hex);
    let _gate = gate.lock().unwrap_or_else(|e| e.into_inner());
    let ok = ensure_hub_channel(hub, rt, Some(client), provider_addr_hex, &provider_pub).is_some();
    if ok {
        println!("[hub] channel warmed for {provider_addr_hex} (off the request path)");
    }
    ok
}

/// Periodic cooperative settlement: when the provider's off-chain balance (or
/// the update count) crosses the configured threshold, close on-chain with the
/// latest mutually-signed state and drop the channel from the registry. The next
/// job opens a fresh one.
pub fn spawn_settler(hub: Arc<HubCtx>, rt: Arc<tokio::runtime::Runtime>, client: Arc<ChainClient>) {
    if !hub.enabled {
        return;
    }
    // Row 373: a channel that never carried a job has no provider signature, so
    // `close_material` always errors and the old `.ok()` threw the error away
    // while the "due for scheduled settlement" line was printed every 60 s
    // forever (channel 8: 12,170 lines since 2026-10-22, 50 GPN still locked).
    // Untouched channels now go down the `refund_expired_channel` path; any
    // other channel that cannot be closed says why, once an hour.
    let mut quiet: HashMap<u64, Instant> = HashMap::new();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(60));
        // Row 288: a pending job whose deadline passed can never settle (the
        // provider was paid only if it answered, and the answer never came).
        // Leaving it in the registry blocks `pending_len() == 0` forever, so
        // sweep every channel before deciding what is due. A live registry
        // carried one dated 2026-10-23 — five weeks of no settlement.
        {
            let mut reg = hub.registry.lock().unwrap();
            let mut dropped = 0usize;
            for ch in reg.channels.values_mut() {
                let n = ch.expire_due_pending();
                if n > 0 {
                    println!(
                        "[hub] channel {}: expired {n} pending job(s) past their deadline (they can never settle)",
                        ch.channel_id
                    );
                }
                dropped += n;
            }
            if dropped > 0 {
                let _ = reg.save(&hub.path);
            }
        }
        enum Due {
            Settle(String, crate::hub_channel::CloseMaterial),
            Refund(String, u64),
        }
        let mut due: Vec<Due> = Vec::new();
        {
            let reg = hub.registry.lock().unwrap();
            for (provider, ch) in reg.channels.iter() {
                if ch.pending_len() != 0 {
                    continue;
                }
                // Scheduled settlement is TIME-driven (default 24 h).
                // `should_close` is only a safety valve: fire if the provider
                // has accumulated a large balance or a huge number of updates.
                let timed = ch.due_for_periodic_settle(hub.settle_secs);
                let valve = ch.should_close(hub.close_at, hub.close_nonce);
                if !(timed || valve) {
                    continue;
                }
                match ch.close_material(&hub.signer) {
                    Ok(m) => {
                        if timed {
                            println!(
                                "[hub] channel {} due for scheduled settlement ({}s interval)",
                                ch.channel_id, hub.settle_secs
                            );
                        } else {
                            println!(
                                "[hub] channel {} closing early (safety valve: balance={}, nonce={})",
                                ch.channel_id, ch.state.balance_provider, ch.state.nonce
                            );
                        }
                        due.push(Due::Settle(provider.clone(), m));
                    }
                    Err(_) if ch.is_untouched() => {
                        due.push(Due::Refund(provider.clone(), ch.channel_id));
                    }
                    Err(e) => {
                        let now = Instant::now();
                        let waited = quiet
                            .get(&ch.channel_id)
                            .map(|t| now.duration_since(*t))
                            .unwrap_or(Duration::from_secs(3600));
                        if waited >= Duration::from_secs(3600) {
                            quiet.insert(ch.channel_id, now);
                            eprintln!(
                                "[hub] channel {} is due for settlement but cannot close cooperatively ({}): nonce={}, provider balance={}",
                                ch.channel_id, e, ch.state.nonce, ch.state.balance_provider
                            );
                        }
                    }
                }
            }
        }
        for item in due {
            let (provider, m) = match item {
                Due::Settle(provider, m) => (provider, m),
                Due::Refund(provider, channel_id) => {
                    // Runtime constant `ChannelRefundDelay` (runtime/src/lib.rs):
                    // the provider's race-free window after the deadline.
                    const CHANNEL_REFUND_DELAY: u64 = 300;
                    let head = rt.block_on(client.head_block_number());
                    let onchain = rt.block_on(client.get_channel(channel_id));
                    let mut not_yet = |at: u64| {
                        let now = Instant::now();
                        let waited = quiet
                            .get(&channel_id)
                            .map(|t| now.duration_since(*t))
                            .unwrap_or(Duration::from_secs(3600));
                        if waited >= Duration::from_secs(3600) {
                            quiet.insert(channel_id, now);
                            println!(
                                "[hub] channel {channel_id} is untouched and never settled; refund is available at block {at}"
                            );
                        }
                    };
                    match (head, onchain) {
                        (Some(head), Some(ch)) if ch.is_open => {
                            let refund_at =
                                (ch.deadline as u64).saturating_add(CHANNEL_REFUND_DELAY);
                            if head < refund_at {
                                not_yet(refund_at);
                            } else if rt
                                .block_on(client.refund_expired_channel(channel_id))
                                .is_ok()
                            {
                                let mut reg = hub.registry.lock().unwrap();
                                reg.channels.remove(&provider);
                                let _ = reg.save(&hub.path);
                                quiet.remove(&channel_id);
                                println!(
                                    "[hub] channel {channel_id}: refunded an untouched channel past its deadline (escrow {} returned)",
                                    ch.deposit
                                );
                            } else {
                                eprintln!(
                                    "[hub] refund_expired_channel {channel_id} failed (will retry)"
                                );
                            }
                        }
                        (_, Some(ch)) if !ch.is_open => {
                            let mut reg = hub.registry.lock().unwrap();
                            reg.channels.remove(&provider);
                            let _ = reg.save(&hub.path);
                            quiet.remove(&channel_id);
                            println!(
                                "[hub] channel {channel_id} is already closed on chain; dropping the local record"
                            );
                        }
                        // Chain unreachable: keep the record, retry next minute.
                        _ => {}
                    }
                    continue;
                }
            };
            println!(
                "[hub] settling channel {} (nonce {}, provider {})",
                m.channel_id, m.state.nonce, m.state.balance_provider
            );
            // Row 429: when both signatures are the classical sr25519 form use
            // the original call (worked before the chain gained PQ settle);
            // otherwise submit `close_channel_v2` with the SCALE-encoded
            // `GpnSignature` envelopes the runtime's extended verifier reads.
            let ok = match (m.sig_requestor.as_sr25519(), m.sig_provider.as_sr25519()) {
                (Some(sig_requestor), Some(sig_provider)) => rt
                    .block_on(client.close_channel(
                        m.channel_id,
                        m.state.balance_requestor,
                        m.state.balance_provider,
                        m.state.nonce,
                        sig_requestor,
                        sig_provider,
                    ))
                    .is_ok(),
                _ => rt
                    .block_on(client.close_channel_v2(
                        m.channel_id,
                        m.state.balance_requestor,
                        m.state.balance_provider,
                        m.state.nonce,
                        m.sig_requestor.to_chain_bytes(),
                        m.sig_provider.to_chain_bytes(),
                    ))
                    .is_ok(),
            };
            if ok {
                let mut reg = hub.registry.lock().unwrap();
                reg.channels.remove(&provider);
                let _ = reg.save(&hub.path);
                println!("[hub] channel {} settled on chain", m.channel_id);
            } else {
                eprintln!("[hub] close_channel {} failed (will retry)", m.channel_id);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 415: a refunded job moved no value, and the old code said it was
    /// charged the full ceiling and served. Both lines must tell the truth.
    #[test]
    fn a_refunded_job_is_never_reported_as_charged_or_served() {
        let (sink, line) = billing_line(false, 1797184601797, 0, 869_903_416, None, false)
            .expect("a refund must be logged");
        assert_eq!(sink, LogSink::Stdout, "a refund is not an alarm");
        assert!(
            line.contains("provider REFUNDED") && line.contains("nothing charged"),
            "the refund line must say nothing was charged: {line}"
        );
        assert!(
            line.contains("869903416") && line.contains("ceiling was released"),
            "the released ceiling must be named with its amount: {line}"
        );
        assert!(
            !line.contains("charged the full ceiling") && !line.contains("billed "),
            "a refund must never be phrased as a charge: {line}"
        );
        // Token counts the provider did report are still shown on a refund.
        let (_, with_tokens) = billing_line(false, 7, 0, 100, Some((12, 34)), false).unwrap();
        assert!(
            with_tokens.contains("12 prompt + 34 completion tokens"),
            "{with_tokens}"
        );
        // The settlement line says refunded, not served.
        let s = settlement_line(false, 1797184601797, 22, 385, 234_195_017_842);
        assert!(
            s.contains("refunded off-chain on channel 22") && !s.contains("served"),
            "{s}"
        );
        let s = settlement_line(true, 1797184566220, 22, 372, 226_262_335_041);
        assert!(s.contains("served off-chain on channel 22"), "{s}");
        // And the paid branches are unchanged.
        let (_, billed) =
            billing_line(true, 5, 698_957_232, 710_589_709, Some((136, 256)), false).unwrap();
        assert_eq!(
            billed,
            "[hub] job 5 billed 698957232 of the 710589709 ceiling (136 prompt + 256 completion tokens)"
        );
        let (sink, at_ceiling) =
            billing_line(true, 6, 710_589_709, 710_589_709, None, false).unwrap();
        assert_eq!(sink, LogSink::Stderr);
        assert!(at_ceiling.contains("charged the full ceiling 710589709"));
        assert!(
            billing_line(true, 8, 9, 9, None, true).is_none(),
            "gen jobs stay silent"
        );
    }

    #[test]
    fn channel_endpoint_derives_from_status_url() {
        assert_eq!(
            channel_endpoint("http://127.0.0.1:8093/status").as_deref(),
            Some("http://127.0.0.1:8094/channel/job")
        );
        assert_eq!(
            channel_endpoint("http://127.0.0.1:8093").as_deref(),
            Some("http://127.0.0.1:8094/channel/job")
        );
        // Any port works: the channel server is heartbeat_port + 1.
        assert_eq!(
            channel_endpoint("http://host:9090/status").as_deref(),
            Some("http://host:9091/channel/job")
        );
        assert_eq!(channel_endpoint("http://host/status"), None);
    }

    #[test]
    fn job_ids_are_strictly_increasing() {
        let a = next_job_id();
        let b = next_job_id();
        assert!(b > a);
    }

    /// TTL / close_at / policy come from the environment and the defaults are
    /// the ones the runbook documents (300 blocks ≈ 60 min, 5 GPN).
    /// The early trigger fires when the provider's unredeemed credit reaches
    /// half the deposit. Tested with a tiny deposit — the rule is "half the
    /// deposit", so no 25 GPN of traffic is needed to prove it; the production
    /// numbers (50 GPN deposit / 25 GPN trigger) are asserted below.
    #[test]
    fn early_settle_fires_at_half_the_deposit() {
        let deposit = 1_000u128;
        let trigger = deposit / 2;
        let mut ch = crate::hub_channel::HubChannel::new(9, deposit);
        assert!(!ch.should_close(trigger, 50_000), "starts at zero credit");
        ch.state.balance_provider = trigger - 1;
        assert!(!ch.should_close(trigger, 50_000), "below half the deposit");
        ch.state.balance_provider = trigger;
        assert!(
            ch.should_close(trigger, 50_000),
            "credit reached half the deposit"
        );
    }

    /// Row 438: the warmer reuses an already-funded channel without a chain
    /// read, never acts on a disabled hub, and never targets a bad address.
    #[test]
    fn warm_channel_reuses_an_existing_channel_and_respects_the_hub_switch() {
        let _g = crate::test_env::lock_env();
        let saved = std::env::var("GPN_ESCROW_MODE").ok();
        for k in ["GPN_ESCROW_MODE", "GPN_HUB_CHANNEL_TTL", "GPN_HUB_DISABLED"] {
            std::env::remove_var(k);
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let addr = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"; // //Alice

        std::env::set_var("GPN_ESCROW_MODE", "onchain");
        let off = HubCtx::from_env("//Alice");
        assert!(!off.enabled);
        assert!(!warm_channel(
            &off,
            &rt,
            None,
            addr,
            "http://127.0.0.1:8093/status"
        ));
        drop(off);
        std::env::remove_var("GPN_ESCROW_MODE");

        let hub = HubCtx::from_env("//Alice");
        assert!(hub.enabled);
        // No channel in the registry and no chain client: nothing changed.
        assert!(!warm_channel(
            &hub,
            &rt,
            None,
            addr,
            "http://127.0.0.1:8093/status"
        ));
        // A funded channel already in the registry is "warm" with no chain read.
        {
            let mut reg = hub.registry.lock().unwrap();
            reg.channels
                .insert(addr.to_string(), HubChannel::new(42, 1_000));
        }
        assert!(warm_channel(
            &hub,
            &rt,
            None,
            addr,
            "http://127.0.0.1:8093/status"
        ));
        // An unparseable provider address is never a channel target.
        assert!(!warm_channel(
            &hub,
            &rt,
            None,
            "not-an-address",
            "http://127.0.0.1:8093/status"
        ));
        drop(hub);
        match saved {
            Some(v) => std::env::set_var("GPN_ESCROW_MODE", v),
            None => std::env::remove_var("GPN_ESCROW_MODE"),
        }
    }

    /// The `close_nonce` flood valve still works on its own.
    #[test]
    fn nonce_valve_is_independent() {
        let mut ch = crate::hub_channel::HubChannel::new(10, 1_000_000);
        ch.state.nonce = 49_999;
        assert!(!ch.should_close(0, 50_000));
        ch.state.nonce = 50_000;
        assert!(ch.should_close(0, 50_000));
    }

    #[test]
    fn hub_env_defaults_and_overrides() {
        let _g = crate::test_env::lock_env();
        for k in [
            "GPN_ESCROW_MODE",
            "GPN_HUB_CHANNEL_TTL",
            "GPN_HUB_CLOSE_AT",
            "GPN_HUB_CHANNEL_DEPOSIT",
            "GPN_HUB_SETTLE_SECS",
            "GPN_SETTLE_MIN_GPN",
        ] {
            std::env::remove_var(k);
        }
        let d = HubCtx::from_env("//Alice");
        assert_eq!(d.ttl, 9000, "≈30 h at 12 s blocks, > 24 h settle interval");
        assert_eq!(d.deposit, 50_000_000_000_000, "50 GPN per (AP, provider)");
        assert_eq!(d.settle_secs, 86_400, "settle every 24 h");
        assert_eq!(
            d.close_at, 25_000_000_000_000,
            "25 GPN = half of a 50 GPN deposit"
        );
        assert_eq!(d.close_at * 2, d.deposit);
        assert_eq!(d.close_nonce, 50_000);
        assert!(
            d.ttl as u64 * 12 >= d.settle_secs,
            "TTL at 12 s blocks must exceed the settle interval"
        );
        assert!(d.enabled);
        assert_eq!(d.policy.mode, crate::settle_policy::EscrowMode::Settle);
        assert_eq!(
            d.policy.min_gpn,
            crate::settle_policy::DEFAULT_SETTLE_MIN_GPN
        );
        drop(d);

        std::env::set_var("GPN_HUB_CHANNEL_TTL", "720");
        std::env::set_var("GPN_HUB_CLOSE_AT", "1000000000000");
        std::env::set_var("GPN_HUB_SETTLE_SECS", "3600");
        std::env::set_var("GPN_HUB_CHANNEL_DEPOSIT", "7000000000000");
        std::env::set_var("GPN_ESCROW_MODE", "onchain");
        let o = HubCtx::from_env("//Alice");
        assert_eq!(o.ttl, 720);
        assert_eq!(o.close_at, 1_000_000_000_000);
        assert_eq!(o.settle_secs, 3_600);
        assert_eq!(o.deposit, 7_000_000_000_000);
        assert!(!o.enabled);
        assert!(!o.policy.channel_available);
        drop(o);

        for k in [
            "GPN_ESCROW_MODE",
            "GPN_HUB_CHANNEL_TTL",
            "GPN_HUB_CLOSE_AT",
            "GPN_HUB_SETTLE_SECS",
            "GPN_HUB_CHANNEL_DEPOSIT",
        ] {
            std::env::remove_var(k);
        }
    }

    /// #181: a pull-only box is not a box that refused. `channel_endpoint`
    /// returns `None` for both kinds of undialable status URL, so the caller
    /// used to blame the provider for a structural limit of channel mode.
    #[test]
    fn a_pull_only_status_url_is_classified_as_pull_only_not_undialable() {
        // The live shape: remote boxes publish `pull://<provider address>`.
        assert_eq!(
            channel_endpoint_failure("pull://5HVtpozGCNDMxHqYhm4DfSHgMVdnExampleAddr"),
            ChannelEndpointFailure::PullOnly
        );
        assert_eq!(
            channel_endpoint("pull://5HVtpozGCNDMxHqYhm4DfSHgMVdnExampleAddr"),
            None
        );
        // Missing port / no scheme: broken URL, not a pull-only box.
        assert_eq!(
            channel_endpoint_failure("http://host/status"),
            ChannelEndpointFailure::Undialable
        );
        assert_eq!(
            channel_endpoint_failure("garbage"),
            ChannelEndpointFailure::Undialable
        );
        // Guard the precondition: the dialable form must never reach the
        // failure classifier, or the message would be wrong for a good box.
        assert!(channel_endpoint("http://127.0.0.1:8093/status").is_some());
    }

    /// The once-per-box notice must fire exactly once per provider, and not
    /// swallow a second, different provider.
    #[test]
    fn the_pull_only_notice_is_emitted_once_per_box() {
        assert!(note_pull_only_once("5AAA-pull-only-first"));
        assert!(!note_pull_only_once("5AAA-pull-only-first"));
        assert!(!note_pull_only_once("5AAA-pull-only-first"));
        assert!(note_pull_only_once("5BBB-pull-only-second"));
    }

    /// The periodic settle must not fire before its interval, and must fire
    /// after it — with `0` meaning "disabled".
    #[test]
    fn periodic_settlement_is_time_based() {
        let mut ch = crate::hub_channel::HubChannel::new(7, 50_000_000_000_000);
        ch.opened_at_ms = crate::hub_channel::now_ms().saturating_sub(3_600_000);
        assert!(!ch.due_for_periodic_settle(86_400));
        assert!(ch.due_for_periodic_settle(3_600));
        assert!(!ch.due_for_periodic_settle(0));
        // A fresh channel is never immediately due.
        let fresh = crate::hub_channel::HubChannel::new(8, 1);
        assert!(!fresh.due_for_periodic_settle(1));
    }
}
