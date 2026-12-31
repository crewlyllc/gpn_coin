//! gpn_scheduler — an GPN **access point**: a public job API that ROUTES work to
//! the best provider instead of making callers know provider IPs.
//!
//! A caller hits one URL (`POST /jobs`); the scheduler:
//!   1. filters providers by COMPATIBILITY (attested GFLOPS >= job min_gflops),
//!   2. scores the survivors by LATENCY + LOAD (from each provider's /status heartbeat),
//!      preferring the provider whose **user→provider** RTT is lowest when the
//!      caller supplies client-measured RTT hints (`{"rtt": {"<addr|url>": <ms>}}`)
//!      — see `routing.rs` / item 3 (client-side RTT). Falls back to the
//!      access-point-measured latency when no hints are given.
//!   3. picks the best, creates the on-chain job (escrow), and DISPATCHES it to that
//!      provider (via a shared assignment store the provider polls).
//!
//! Multiple access points can run — they share the on-chain state; the assignment
//! store is the only shared off-chain bit. Any caller can use any access point.
//!
//! Usage:
//!   gpn_scheduler --listen <ip:port> --signer-uri <seed> [--endpoint <ws>]
//!                 [--providers <url,url,...>] [--assign-store <path>]
//! Env: LISTEN, SIGNER_URI, ENDPOINT, PROVIDERS, GPN_ASSIGN_STORE

use gpn_agent::chain::ChainClient;
use gpn_agent::hub_channel::GenParams;
use gpn_agent::image_jobs::{self, ImageArtifact, ImageJob};
use gpn_agent::jobkind::{admit, model_kind, JobKind};
use gpn_agent::pricing::{self, params_b_for, roofline_tok_per_s, PricingConfig};
use gpn_agent::profitability::{classify_feed_read, FeedRead};
use gpn_agent::provider_heartbeat::{AccountAuthority, CachedKey, PushRegistry, MAX_BODY_BYTES};
use gpn_agent::routing::RttOverrides;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Response, Server};

/// Job ids this AP created recently, with creation time. Used by the janitor to
/// reclaim orphaned jobs that would otherwise hold a global `MaxActiveJobs` slot
/// forever. Reclaimed via the marketplace's permissionless `expire_job` (past
/// `created_at + max_duration`) and, as a fast path, requestor-side `cancel_job`
/// — see artifacts/project7/job-lifecycle-gap-analysis-2026-10-05.md.
fn recent_jobs() -> &'static Mutex<Vec<(u64, Instant, u64)>> {
    static R: OnceLock<Mutex<Vec<(u64, Instant, u64)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Vec::new()))
}

fn record_created(id: u64, max_tokens: u64) {
    recent_jobs()
        .lock()
        .unwrap()
        .push((id, Instant::now(), max_tokens));
}

/// Log the bootnodes the AP serves in `/genesis-spec` exactly once per process.
///
/// The list is rewritten into every response at request time (never taken from
/// the file's stale `bootNodes`), so this one line is the canonical answer to
/// "what does a fresh install actually dial?".
fn log_bootnodes_once(bootnodes: &[String]) {
    static LOGGED: OnceLock<()> = OnceLock::new();
    if LOGGED.set(()).is_ok() {
        println!(
            "[scheduler] /genesis-spec bootNodes ({}): {}",
            bootnodes.len(),
            bootnodes.join(", ")
        );
    }
}

/// Rewrite a spec document's `bootNodes` for serving (pure; unit-tested).
fn chain_spec_for_serving(spec: &str, bootnodes: &[String]) -> Result<String, String> {
    gpn_agent::chainspec::rewrite_bootnodes(spec, bootnodes)
}

/// Warn once if the file being served is not the pinned genesis.
///
/// The AP does not alter genesis, but serving a wrong-chain file would make
/// every fresh install that trusts this AP fail verification — better to say
/// so in the log than to stay silent.
fn warn_if_spec_unverified(spec: &str) {
    static CHECKED: OnceLock<()> = OnceLock::new();
    if CHECKED.set(()).is_ok() {
        if let Err(e) = gpn_agent::chainspec::verify_genesis(spec) {
            eprintln!("[scheduler] ! /genesis-spec is serving an UNVERIFIED spec: {e}");
        }
    }
}

/// When each job's lease was last handed to a provider by `GET /assignments`.
///
/// Item #91 (janitor vs claim race): the janitor decides "stale" from the
/// **on-chain** state plus the job's create age, but the `accept`/`start` txs
/// that move a job off `Pending` queue behind block time (60–120 s per
/// transition on this chain). A job that was just delivered to a provider is
/// therefore indistinguishable from an abandoned one, so the AP's own
/// `cancel_job` can win the race against the provider's `accept`: the start then
/// fails `JobNotPending`, the provider's work has no on-chain job, and the poll
/// reports `succeeded` while the chain disagrees (observed 2026-10-23, #6528).
/// Delivery is the earliest claim signal an access point has, so it arms a short
/// veto on the staleness clock.
fn lease_delivered() -> &'static Mutex<HashMap<u64, Instant>> {
    static L: OnceLock<Mutex<HashMap<u64, Instant>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long a delivered lease keeps the janitor's cancel suspended: one
/// `accept` plus one `start` inclusion, with slack for a slow block. A provider
/// that wins the claim needs both to land before the chain stops reading
/// `Pending`; a genuinely dead provider is still reclaimed by the on-chain
/// deadline (and by the fast path once this window lapses).
const CLAIM_IN_FLIGHT_SECS: u64 = 240;

/// Stamps older than this are dropped: they can no longer veto anything, and the
/// map must not grow with the job history.
const LEASE_STAMP_RETENTION_SECS: u64 = 3600;

/// Record that job `id`'s lease was handed to a provider at `now`.
fn note_lease_delivered(id: u64, now: Instant) {
    let mut map = lease_delivered().lock().unwrap();
    map.retain(|_, t| now.duration_since(*t).as_secs() < LEASE_STAMP_RETENTION_SECS);
    map.insert(id, now);
}

/// Seconds since this job's lease was last delivered to a provider.
fn lease_delivered_secs(id: u64, now: Instant) -> Option<u64> {
    let map = lease_delivered().lock().unwrap();
    map.get(&id).map(|t| now.duration_since(*t).as_secs())
}

/// A lease we handed out without a payload is not a delivery: the provider
/// cannot run the job, so nothing is in flight and the janitor's
/// `CLAIM_IN_FLIGHT_SECS` veto must not apply (item #183). Say so once per job —
/// `collect_leases` runs on every poll, ~3×/s per waiting provider.
fn note_payload_missing(id: u64) {
    static SEEN: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .unwrap();
    if seen.len() > 4096 {
        seen.clear(); // bounded: this only exists to stop the log repeating
    }
    if seen.insert(id) {
        eprintln!(
            "[assign] lease #{id} has no payload — store miss at dispatch, so it is NOT counted as \
             delivered (the provider cannot run it: #183)"
        );
    }
}

/// Is a claim for this job plausibly in flight (its lease was delivered within
/// [`CLAIM_IN_FLIGHT_SECS`])?
fn claim_in_flight_now(id: u64, now: Instant) -> bool {
    claim_in_flight(lease_delivered_secs(id, now))
}

/// Ids already reported as claim-in-flight, so the 30 s janitor pass cannot
/// repeat the same explanation for the same job.
fn claim_veto_logged() -> &'static Mutex<Vec<u64>> {
    static V: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    V.get_or_init(|| Mutex::new(Vec::new()))
}

/// Explain one vetoed cancel, once per job.
fn note_claim_veto(id: u64, age_secs: u64, delivered_secs: u64) {
    let mut seen = claim_veto_logged().lock().unwrap();
    if seen.contains(&id) {
        return;
    }
    seen.push(id);
    println!(
        "[janitor] #{id} has been Pending {age_secs}s, but its lease was handed to a \
         provider {delivered_secs}s ago — a claim is in flight; not cancelling"
    );
}

/// Pure half of [`claim_in_flight_now`]: `Some(secs since delivery)`.
/// No stamp at all is not a claim.
fn claim_in_flight(delivered_secs: Option<u64>) -> bool {
    matches!(delivered_secs, Some(s) if s < CLAIM_IN_FLIGHT_SECS)
}

/// Attempts for the off-chain payload write before we give up on a job.
const PAYLOAD_PUT_ATTEMPTS: u32 = 3;
/// Small pause between payload-write attempts (the store lock is held for
/// milliseconds, so a contended write usually succeeds on the retry).
const PAYLOAD_PUT_BACKOFF_MS: u64 = 50;

/// Persist a job's off-chain payload, **verifying** the write (item #41
/// residual). Every previous call site discarded the `Result` (`let _ = put(..)`),
/// so a failed write left an on-chain job with escrow locked and no payload:
/// no provider can ever run it (#41 skips payload-less jobs on purpose), so it
/// wedges until the on-chain deadline refunds it and the caller waits out a
/// timeout. A job is therefore only advertised (lease written) once its payload
/// is durable; a write that survives `PAYLOAD_PUT_ATTEMPTS` fails loudly instead.
fn persist_job_payload(
    store: &gpn_agent::llm::LlmStore,
    id: u64,
    job: &gpn_agent::llm::LlmJob,
) -> bool {
    for attempt in 1..=PAYLOAD_PUT_ATTEMPTS {
        match store.put(id, job.clone()) {
            Ok(()) => return true,
            Err(e) => eprintln!(
                "[store] payload write for job #{id} failed (attempt {attempt}/{PAYLOAD_PUT_ATTEMPTS}): {e}"
            ),
        }
        if attempt < PAYLOAD_PUT_ATTEMPTS {
            std::thread::sleep(Duration::from_millis(PAYLOAD_PUT_BACKOFF_MS));
        }
    }
    false
}

/// Throttle bookkeeping for a refused `/assignments` pull.
///
/// `GET /assignments` is internet-facing by design (a NAT'd provider has no
/// other way in), so an unregistered or misconfigured box retries forever. The
/// push path has been throttled since #131; the pull path printed every refusal
/// — 227 lines in 10 min on 2026-11-05 from three accounts, all refused by the
/// same in-memory cache. Key on address **and** reason so two offenders (or one
/// box failing two ways) do not collapse into each other's silence.
fn pull_refusal_notice(
    log: &std::sync::Mutex<gpn_agent::provider_heartbeat::RejectLog>,
    account: &str,
    reason: &str,
    now: u64,
) -> gpn_agent::provider_heartbeat::RejectNotice {
    let key = format!("{account}|{reason}");
    match log.lock() {
        Ok(mut l) => l.record(&key, now),
        // A poisoned lock must never silence a refusal line entirely.
        Err(_) => gpn_agent::provider_heartbeat::RejectNotice::First,
    }
}

/// Emit the (throttled) journal line for a refused `/assignments` pull.
fn log_pull_refusal(
    log: &std::sync::Mutex<gpn_agent::provider_heartbeat::RejectLog>,
    account: &str,
    reason: &str,
    now: u64,
) {
    use gpn_agent::provider_heartbeat::{abbreviated, RejectNotice, REJECT_LOG_INTERVAL_SECS};
    match pull_refusal_notice(log, account, reason, now) {
        RejectNotice::Suppressed => {}
        RejectNotice::First => eprintln!(
            "[assign] pull rejected account={} method=GET path=/assignments result={} \
             (further notices at most every {}s)",
            abbreviated(account),
            reason,
            REJECT_LOG_INTERVAL_SECS
        ),
        RejectNotice::Summary { suppressed } => eprintln!(
            "[assign] still rejecting pulls account={} method=GET path=/assignments \
             result={} ({} more since the last notice)",
            abbreviated(account),
            reason,
            suppressed
        ),
    }
}

/// Remember and (at most once a minute per identity) journal a refused
/// heartbeat — item #254.
///
/// Called from both refusal paths: an account the chain does not know
/// (`onchain.is_none()`) and an ingest refusal (bad signature, stale, …). Both
/// used to discard the body, which is why "which build is that box running"
/// could not be answered for the 5th machine.
fn remember_rejected_push(
    store: &std::sync::Mutex<gpn_agent::provider_heartbeat::RejectStore>,
    account: &str,
    hb: Option<&Value>,
    source_ip: &str,
    reason: &str,
    now: u64,
) {
    let peer_id = hb
        .and_then(|v| v.get("peer_id").and_then(|x| x.as_str()))
        .unwrap_or("")
        .to_string();
    let version = hb
        .and_then(|v| v.get("version").and_then(|x| x.as_str()))
        .map(String::from);
    let git_sha = hb
        .and_then(|v| v.get("git_sha").and_then(|x| x.as_str()))
        .map(String::from);
    let log_now = match store.lock() {
        Ok(mut s) => s.record(
            account,
            &peer_id,
            version.as_deref(),
            git_sha.as_deref(),
            source_ip,
            reason,
            now,
        ),
        // A poisoned lock must never hide the refusal.
        Err(_) => true,
    };
    if log_now {
        eprintln!(
            "[push] rejected heartbeat account={} peer_id={} version={} git_sha={} \
             source_ip={} reason={} — remembered in GET /api/rejected (further notices \
             at most every {}s)",
            account,
            if peer_id.is_empty() { "-" } else { &peer_id },
            version
                .as_deref()
                .unwrap_or("unknown (build did not report)"),
            git_sha.as_deref().unwrap_or("-"),
            source_ip,
            reason,
            gpn_agent::provider_heartbeat::REJECT_MINUTE_SECS,
        );
    }
}

/// OpenAI-shaped `usage` block for a completed chat job (item #53).
///
/// The counts come from the inference backend (via the provider's store). An
/// unknown count is reported as **0**, never invented — a client that meters or
/// bills from `usage` must be able to tell "not reported" from a real number,
/// and the pre-fix hard-coded zeros were indistinguishable from a genuine 0.
fn usage_json(usage: Option<(u32, u32)>) -> serde_json::Value {
    let (prompt_tokens, completion_tokens) = usage.unwrap_or((0, 0));
    json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": prompt_tokens.saturating_add(completion_tokens)
    })
}

/// Policy for how long a job may stay `Pending` before the janitor reclaims it.
/// Scales with the requested output size (a job that asked for more tokens may
/// legitimately take longer), clamped to `[MIN, MAX]` so tiny jobs are reclaimed
/// promptly and huge ones can't hold a slot unboundedly. The throughput floor is
/// deliberately conservative (a slow provider is the case we're guarding against).
const JANITOR_BASE_SECS: u64 = 60; // claim→accept→start→finality overhead + slack
const JANITOR_TOK_PER_S: u64 = 20; // conservative provider throughput floor
const JANITOR_SLACK: u64 = 2; // 2× headroom
const JANITOR_MIN_SECS: u64 = 120; // never reclaim faster than this
const JANITOR_MAX_SECS: u64 = 900; // but never wait longer than this

/// How many of the most recent job ids `GET /jobs` enumerates. The handler does
/// one chain RPC (`get_job_state`) per id, so the old `0..next_id` scan was O(N)
/// and, once the chain passed ~3.6k jobs, wedged the endpoint (HTTP000 after
/// 40s). Monitoring only ever needs the trailing window (orphans are recent);
/// per-id lookups (`GET /job/{id}`) cover anything older.
const JOBS_LIST_WINDOW: u64 = 256;
fn stale_secs(max_tokens: u64) -> u64 {
    let gen = (max_tokens / JANITOR_TOK_PER_S.max(1)) * JANITOR_SLACK;
    (JANITOR_BASE_SECS + gen).clamp(JANITOR_MIN_SECS, JANITOR_MAX_SECS)
}

/// Stale floor for job kinds whose **on-chain** `Pending` window is not a proxy
/// for a stranded job.
///
/// The token-scaled window above assumes the only latency is inference, but a
/// fine-tune, a render or a video takes minutes of *provider* work, and the
/// accept/start txs that move the job off `Pending` queue behind block time
/// (60–120 s per transition on this chain). With `max_tokens == 0` — which every
/// non-LLM payload has — a long job therefore looked "abandoned" long before any
/// provider could possibly have started it.
/// Observed 2026-10-23: fine-tune #6528 was pulled by the provider at 12:30:48
/// and was actively tuning at 12:34:35, but the janitor had already issued a
/// requestor `cancel_job` at 12:33:14 ("waited >120s", `max_tokens 0`); the
/// provider's `start` then failed `JobNotPending` — a guaranteed-wasted dispatch
/// that on a slightly slower block would have thrown away the finished adapter.
fn kind_stale_floor(kind: &str) -> u64 {
    match kind {
        // LoRA/QLoRA fine-tune + adapter export + model registration.
        "finetune" => 1800,
        // Diffusion/video renders, including a cold model pull.
        "image" | "video" | "gen" => 900,
        // Vector/raw-completion jobs are usually fast but still ollama-bound.
        "ml" => 300,
        // LLM/chat keeps the token-scaled window.
        _ => 0,
    }
}

/// The effective stale window for a tracked job: token-scaled, but never shorter
/// than the floor its kind needs to legitimately leave `Pending`.
fn stale_secs_for_kind(kind: &str, max_tokens: u64) -> u64 {
    stale_secs(max_tokens).max(kind_stale_floor(kind))
}

/// Terminal job states — a job here no longer holds an `ActiveJobCount` slot,
/// so the janitor stops tracking it.
fn is_terminal_state(state: &str) -> bool {
    matches!(state, "Completed" | "Cancelled" | "Failed")
}

/// Why a synchronous `/v1/chat/completions` wait must stop (#187).
///
/// The wait exists because OpenAI clients are synchronous, but continuing it can
/// be pointless for two reasons the local job store never reports: the on-chain
/// job reached a terminal state under us (the janitor's requestor
/// `cancel_job`, a provider failure, an expiry), or the wait has spent the
/// budget after which the janitor is entitled to cancel the job anyway.
/// Observed 2026-11-15 07:57–08:02 PT: job #6582 was `cancelled stale Pending`
/// at 08:01:16 and the handler kept logging `stuck >336s` **after** the cancel
/// and after its client disconnected — a socket held for a job that could no
/// longer be served.
#[derive(Debug, PartialEq, Eq)]
enum ChatWaitStop {
    /// The chain says the job was cancelled — nothing will ever complete it.
    Cancelled,
    /// The chain says the job failed.
    Failed,
    /// No terminal state, but the budget is spent. Carries the last state seen
    /// (if any) so the answer can say what the job was doing.
    BudgetSpent(Option<String>),
}

/// How long a synchronous chat handler waits at most, derived from the same
/// windows the janitor uses so the two cannot disagree: a lease nobody claims
/// is vetoed for [`CLAIM_IN_FLIGHT_SECS`], and a job is cancelled once
/// [`stale_secs_for_kind`] has passed. Whichever is longer is the last moment
/// the job could still be legitimately served; the extra 60 s covers one
/// janitor pass so a cancel that lands right at the boundary is observed as a
/// cancel rather than as a timeout.
fn chat_wait_budget(max_tokens: u64) -> Duration {
    let secs = CLAIM_IN_FLIGHT_SECS.max(stale_secs_for_kind("llm", max_tokens)) + 60;
    Duration::from_secs(secs)
}

/// Should the chat wait stop now? `None` = keep waiting.
fn chat_wait_stop(
    chain_state: Option<&str>,
    spent: Duration,
    budget: Duration,
) -> Option<ChatWaitStop> {
    match chain_state {
        Some("Cancelled") => return Some(ChatWaitStop::Cancelled),
        Some("Failed") => return Some(ChatWaitStop::Failed),
        _ => {}
    }
    if spent >= budget {
        return Some(ChatWaitStop::BudgetSpent(
            chain_state.map(|s| s.to_string()),
        ));
    }
    None
}

/// Extra slack added to a job's token-scaled stale window before an *unreadable*
/// chain record is treated as "the job is gone".
///
/// A missing `ComputeMarketplace::Jobs[id]` is ambiguous: the no-wait fast create
/// path is pool-ack only, so a job we just created has no storage item for a
/// block or more, and a transient RPC failure looks identical. Treating that as
/// "gone" dropped the tracking entry and lost its `max_tokens`, after which the
/// adopt scan re-added it with `0` — collapsing the token-scaled window to the
/// 120 s floor and exposing a large legitimate job to a premature self-cancel.
const JANITOR_ABSENT_GRACE_SECS: u64 = 120;

/// Should a tracked job survive a reconcile pass in which its on-chain record
/// could not be read? Yes until it has aged past its own stale window plus
/// [`JANITOR_ABSENT_GRACE_SECS`] — a create that never lands still ages out
/// here and frees the slot, so nothing leaks.
fn survives_absent_read(age_secs: u64, max_tokens: u64) -> bool {
    age_secs <= stale_secs(max_tokens).saturating_add(JANITOR_ABSENT_GRACE_SECS)
}

/// Does this job's off-chain record already carry a provider result?
///
/// "Work was delivered" is strictly stronger evidence than any age heuristic.
/// A job whose result the AP already stored must never be requestor-cancelled:
/// the only outcomes are losing the provider's payment for finished work or
/// burning a tx the chain rejects as non-`Pending`. Observed 2026-10-18: #5534 was
/// claimed and answered at 18:58 but its accept/start txs sat in the pool behind
/// ~61 s blocks, so at 19:00 it still read `Pending` on-chain and the janitor
/// cancelled a fully served job.
fn job_has_result(status: &str) -> bool {
    matches!(status, "done" | "error")
}

/// Should the janitor issue a requestor `cancel_job` for this tracked job?
///
/// Only for our own still-`Pending` job past its token-scaled stale window, and
/// **never** once the provider's result is already in hand — that would cancel
/// delivered work (observed 2026-10-18 on #5534: answered at 18:58, still read
/// `Pending` on-chain at 19:00 because the accept/start txs were queued behind
/// ~61 s blocks).
/// `claim_in_flight` vetoes the decision outright: a lease handed to a provider
/// within [`CLAIM_IN_FLIGHT_SECS`] means the `accept`/`start` that moves the job
/// off `Pending` may still be in the pool, and cancelling would strand the
/// provider's work (item #91).
fn should_cancel_stale(
    state: &str,
    age_secs: u64,
    stale_for_job: u64,
    delivered: bool,
    claim_in_flight: bool,
) -> bool {
    state == "Pending" && !delivered && !claim_in_flight && age_secs > stale_for_job
}

/// Has a job outlived its on-chain deadline (`now > created_at + max_duration`)?
/// Mirrors `pallet-compute-marketplace::expire_job`'s guard exactly (strict `>`).
fn past_deadline(created_at: u32, max_duration: u32, head: u64) -> bool {
    head > created_at as u64 + max_duration as u64
}

/// How many recent job ids to re-adopt at AP startup so orphaned non-terminal
/// jobs created by a *previous* AP process (lost from the in-memory janitor
/// list) are still reclaimed once past their on-chain deadline.
const JANITOR_SEED_LOOKBACK: u64 = 256;

/// How many trailing job ids the janitor re-scans on **every** pass to adopt
/// orphans it never tracked. Needed because the startup seed above reads
/// `NextJobId` at process start: a `create_job` submitted by the previous
/// process (no-wait fast path) can still be in the tx pool then, land a block
/// later, and thus be *newer* than the seeded counter — invisible to the seed,
/// never in `recent_jobs()`, and therefore never cancelled or expired by us
/// while it holds an `ActiveJobCount` slot. Observed 2026-10-18: #5503/#5504.
const JANITOR_ADOPT_WINDOW: u64 = 32;

/// Every 30s, reclaim this AP's orphaned jobs:
///   1. **Primary — pallet `expire_job` (permissionless):** any non-terminal job
///      past its on-chain `created_at + max_duration` deadline is reclaimed via the
///      marketplace's own timeout. Being permissionless and state-agnostic, this
///      also clears provider-abandoned `Accepted`/`Running` orphans, which a
///      requestor-side `cancel_job` can never touch.
///   2. **Fast path — `cancel_job` (requestor-only, Pending-only):** our own
///      still-`Pending` jobs past the token-scaled [`stale_secs`] window get a
///      quick requestor cancel, well before the on-chain deadline.
///
/// Both use the shared nonce stream (`*_fast`) so they can't desync request-path
/// txs. Tracking is seeded from recent chain job ids so restarts don't leak slots.
fn spawn_janitor(
    client: Arc<ChainClient>,
    rt: Arc<tokio::runtime::Runtime>,
    health: gpn_agent::provider_health::SharedLedger,
    assign_store: String,
) {
    // Re-adopt non-terminal jobs from the last AP epoch so the on-chain expiry can
    // still reclaim them after a restart (the in-memory list is empty then).
    // An unreadable counter seeds NOTHING: seeding `0..0` (or `0..32`) would claim a
    // bogus range and, worse, silently normalise the allocator onto id 0.
    match rt.block_on(client.try_get_next_job_id()) {
        None => println!("[janitor] cannot read NextJobId — skipping the restart re-adopt scan"),
        Some(next) => {
            let start = next.saturating_sub(JANITOR_SEED_LOOKBACK);
            let mut seeded = 0u32;
            for id in start..next {
                if let Some((state, _, _, _)) = rt.block_on(client.get_job_state(id)) {
                    if !is_terminal_state(&state) {
                        record_created(id, 0);
                        seeded += 1;
                    }
                }
            }
            if seeded > 0 {
                println!(
                    "[janitor] re-adopted {seeded} non-terminal job(s) from #{start}..#{} after restart",
                    next.saturating_sub(1)
                );
            }
        }
    }
    // Our own address in the same hex form `get_job_state` reports for requestor.
    let me = client.signer_address_hex();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(30));
        // Adopt untracked non-terminal jobs of ours from the trailing id window
        // (creates that were in the pool when this process seeded `next`).
        if let Some(me) = me.as_deref() {
            let next = rt.block_on(client.get_next_job_id());
            let scan_from = next.saturating_sub(JANITOR_ADOPT_WINDOW);
            let tracked: Vec<u64> = recent_jobs()
                .lock()
                .unwrap()
                .iter()
                .map(|(id, _, _)| *id)
                .collect();
            for id in scan_from..next {
                if tracked.contains(&id) {
                    continue;
                }
                if let Some((state, _, req, _)) = rt.block_on(client.get_job_state(id)) {
                    if req.as_deref() == Some(me) && !is_terminal_state(&state) {
                        record_created(id, 0);
                        println!(
                            "[janitor] adopted untracked #{id} ({state}) — created in-flight across an AP restart"
                        );
                    }
                }
            }
        }
        let now = Instant::now();
        let head = rt.block_on(client.head_block_number()).unwrap_or(0);
        let snapshot: Vec<(u64, Instant, u64)> = recent_jobs().lock().unwrap().clone();
        let mut keep: Vec<(u64, Instant, u64)> = Vec::with_capacity(snapshot.len());
        for (id, t, mt) in snapshot {
            let age_secs = now.duration_since(t).as_secs();
            let Some((state, _, _, _)) = rt.block_on(client.get_job_state(id)) else {
                // Absent ≠ gone: our own create may still be in the pool. Keep the
                // entry (and its real `max_tokens`) through the grace window so the
                // token-scaled stale threshold stays meaningful and the adopt scan
                // does not re-add it as `max_tokens 0`.
                if survives_absent_read(age_secs, mt) {
                    keep.push((id, t, mt));
                }
                continue;
            };
            if is_terminal_state(&state) {
                // Row 309: a job that died on the provider's watch is a
                // terminal failure for that provider. The provider's own
                // `POST /result/{id}` error is the usual witness; this arm
                // catches a provider that died without sending one. Both paths
                // share one dedupe set, so a single failed job counts once.
                if state == "Failed" {
                    attribute_provider_failure(&health, &assign_store, id);
                }
                continue; // slot already freed
            }
            // Primary: permissionless on-chain expiry for ANY non-terminal job
            // past its deadline (also reclaims Accepted/Running orphans).
            if let Some((created_at, max_duration)) = rt.block_on(client.get_job_timing(id)) {
                if past_deadline(created_at, max_duration, head) {
                    let deadline = created_at as u64 + max_duration as u64;
                    match rt.block_on(client.expire_job_fast(id)) {
                        Ok(()) => {
                            println!(
                                "[janitor] expired #{id} via pallet expire_job (state {state}, block {head} > deadline {deadline})"
                            );
                            continue;
                        }
                        Err(e) => eprintln!("[janitor] expire #{id} failed: {e}"),
                    }
                }
            }
            // Fast path: requestor cancel of our own stale Pending jobs.
            // The floor is kind-aware: a fine-tune/render needs minutes to leave
            // `Pending` legitimately, so the token-scaled window alone would let
            // the AP cancel its own in-flight long job.
            let job = gpn_agent::llm::get_job(id);
            let stale_for_job = match job.as_ref() {
                Some(j) => stale_secs_for_kind(&j.kind, mt),
                None => stale_secs(mt),
            };
            if state == "Pending" && age_secs > stale_for_job {
                // Never cancel work the provider already delivered: the on-chain
                // state lags the real work whenever our accept/start txs are
                // queued behind slow blocks. Leave it to the completion path (and
                // to the pallet `expire_job` past its on-chain deadline).
                let delivered = job
                    .as_ref()
                    .map(|job| job_has_result(&job.status))
                    .unwrap_or(false);
                // Item #91: a lease this AP handed out moments ago is a claim in
                // flight — the provider's accept/start may still be in the pool,
                // so cancelling now would strand work that has no on-chain job.
                let delivered_secs = lease_delivered_secs(id, now);
                let in_flight = claim_in_flight(delivered_secs);
                if !should_cancel_stale(&state, age_secs, stale_for_job, delivered, in_flight) {
                    if in_flight {
                        if let Some(secs) = delivered_secs {
                            note_claim_veto(id, age_secs, secs);
                        }
                    }
                    keep.push((id, t, mt));
                    continue;
                }
                match rt.block_on(client.cancel_job_fast(id)) {
                    Ok(()) => {
                        println!(
                            "[janitor] cancelled stale Pending #{id} ({}, max_tokens {mt}, waited >{stale_for_job}s)",
                            job.as_ref().map(|j| j.kind.as_str()).unwrap_or("unknown")
                        );
                        // Keep tracking (with a fresh retry clock) instead of
                        // dropping the entry: dropping it let the adopt scan
                        // re-add the id as `max_tokens 0`, collapsing the
                        // token-scaled window to the 120 s floor.
                        keep.push((id, Instant::now(), mt));
                        continue;
                    }
                    Err(e) => eprintln!("[janitor] cancel #{id} failed: {e}"),
                }
            }
            keep.push((id, t, mt));
        }
        *recent_jobs().lock().unwrap() = keep;
    });
}

/// Process-local job-id allocator for the access point's fast path.
///
/// With no-wait `create_job`, the on-chain `NextJobId` counter doesn't advance
/// until the tx lands, so two overlapping requests can read the same counter
/// and both predict the same id. Since the access point is the sole creator of
/// jobs, we hand out ids from a local counter seeded from (and never behind)
/// the chain counter. Fixes store/assignment collisions + provider claim storms.
static NEXT_JOB_ID: Mutex<Option<u64>> = Mutex::new(None);

/// Predicted job ids whose `create_job` tx is **submitted but not yet included**.
///
/// The fast path returns the predicted id as soon as the pool acks, which is a
/// block or more (10–45 s) before the id exists in `ComputeMarketplace::Jobs`.
/// `GET /job/{id}` resolved only from chain storage, so it answered
/// `{"error":"not found"}` for a job the AP had *just handed the caller* — clients
/// and monitors read that as a lost job (change-log 2026-10-16 20:05 flagged it as
/// an anomaly). Track in-flight creates so the status endpoint can report the truth:
/// `Pending`, not yet included. Entries expire so a genuinely failed create cannot
/// masquerade as pending forever.
fn pending_creates() -> &'static Mutex<HashMap<u64, Instant>> {
    static P: OnceLock<Mutex<HashMap<u64, Instant>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long a predicted id may be reported as "pending inclusion". Must exceed the
/// create-confirm window (45 s default) plus a slow block; a create that lands after
/// this is visible from chain state anyway, and one that never lands must not linger.
const PENDING_CREATE_TTL: Duration = Duration::from_secs(180);

/// Is a create submitted `elapsed` ago still plausibly awaiting inclusion?
fn pending_create_is_live(elapsed: Duration) -> bool {
    elapsed <= PENDING_CREATE_TTL
}

fn mark_create_pending(id: u64) {
    let mut m = pending_creates().lock().unwrap();
    let now = Instant::now();
    m.retain(|_, at| pending_create_is_live(now.duration_since(*at)));
    m.insert(id, now);
}

fn create_is_pending(id: u64) -> bool {
    let mut m = pending_creates().lock().unwrap();
    let now = Instant::now();
    m.retain(|_, at| pending_create_is_live(now.duration_since(*at)));
    m.contains_key(&id)
}

fn clear_create_pending(id: u64) {
    pending_creates().lock().unwrap().remove(&id);
}

/// Serializes on-chain job CREATION so exactly ONE create is in flight at a time.
/// The AP is the sole creator and the chain assigns ids in submit order, so with
/// serialization the process-local prediction is exactly the real on-chain id — and
/// concurrent requests can't bind to one shared `NextJobId` (the misattribution bug).
static CREATE_LOCK: Mutex<()> = Mutex::new(());

/// Allocate the next predicted job id. `chain_next` is the current on-chain
/// `NextJobId`; the returned id is `max(local_counter, chain_next)`.
fn alloc_predicted_job_id(chain_next: u64) -> u64 {
    let mut g = NEXT_JOB_ID.lock().unwrap();
    let cur = match *g {
        Some(c) if c >= chain_next => c,
        _ => chain_next,
    };
    *g = Some(cur + 1);
    cur
}

/// Force the process-local allocator to an exact on-chain id. Used to HEAL a drift after
/// a create that consumed a local id but did NOT land. Only safe with no create in flight
/// (enforced by `CREATE_LOCK`).
fn align_alloc(next_id: u64) {
    let mut g = NEXT_JOB_ID.lock().unwrap();
    *g = Some(next_id);
}

/// `GPN_FAST_AP` (default ON): return the predicted id as soon as the pool accepts the
/// create instead of waiting for block inclusion.
fn fast_ap_enabled() -> bool {
    std::env::var("GPN_FAST_AP")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

/// Per-request settlement-routing log. Off by default (one line per request is
/// noisy); `GPN_ROUTING_DEBUG=1` turns it on for a debugging session.
fn routing_debug() -> bool {
    std::env::var("GPN_ROUTING_DEBUG")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(false)
}

// ── chat-mode economics ─────────────────────────────────────────────────────
//
// `/v1/chat/completions` derives ONE price card per request (see
// `gpn_agent::pricing`), so switching payment modes can never become a way to
// pay less (or be charged more): both the on-chain and channel paths price the
// same `prompt_tokens×input_frac + max_tokens` output-equivalents. The buyer
// price is GPU-independent; a faster card earns the provider more per hour.
/// Default max output tokens for a chat completion when the request omits
/// `max_tokens`/`max_completion_tokens`.
const DEFAULT_CHAT_MAX_TOKENS: u32 = 256;
/// Hard ceiling on a caller-supplied `max_tokens`. It bounds the escrow
/// commitment (and therefore the channel price) so one request cannot lock an
/// absurd amount of the AP's channel balance.
const MAX_CHAT_MAX_TOKENS: u32 = 4096;

/// Resolve the caller's output-token allowance.
///
/// Item #63: the AP used to ignore this entirely and bill/commit a hard-coded
/// 512 for every request, so a 4-token answer cost the same as a 512-token one
/// (~58x over-charge measured live). The caller's value now drives the inference
/// cap, the escrow commitment and the channel price ceiling.
fn chat_max_tokens(v: &serde_json::Value) -> u32 {
    let asked = v
        .get("max_tokens")
        .and_then(|x| x.as_u64())
        .or_else(|| v.get("max_completion_tokens").and_then(|x| x.as_u64()))
        .filter(|x| *x > 0)
        .unwrap_or(DEFAULT_CHAT_MAX_TOKENS as u64);
    asked.min(MAX_CHAT_MAX_TOKENS as u64) as u32
}

/// How long a create may take to appear on-chain before we give up on it. GPN blocks are
/// PoW-mined on a 15 s target with observed gaps of 2–30 s, so the old fixed 2 s window was
/// shorter than a single block: a create that landed normally was treated as "did not land",
/// the allocator was rewound to a stale tip, and the *next* create reused the id the slow tx
/// was about to take (the documented +N label drift).
fn create_confirm_ms() -> u64 {
    std::env::var("GPN_CREATE_CONFIRM_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v >= 200)
        .unwrap_or(45_000)
}

/// Poll `ComputeMarketplace::NextJobId` until it moves past `next_before` (our create was
/// included) or the deadline expires. Returns the id the chain actually assigned.
fn confirm_created(
    rt: &tokio::runtime::Runtime,
    client: &gpn_agent::chain::ChainClient,
    next_before: u64,
    predicted: u64,
) -> Option<u64> {
    let deadline = Instant::now() + Duration::from_millis(create_confirm_ms());
    while Instant::now() < deadline {
        let after = rt.block_on(client.get_next_job_id());
        if after > next_before {
            let landed = after - 1;
            if landed != predicted {
                println!(
                    "[ids] create landed as #{landed} (predicted #{predicted}) — realigning allocator"
                );
                align_alloc(after);
            }
            return Some(landed);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// Outcome of one `create_job` submission.
struct CreateOutcome {
    created: bool,
    id: u64,
    err: Option<String>,
}

/// Submit a `create_job` through the AP's ONE fast nonce stream and resolve the job id.
///
/// Root cause this exists for: the access point used to have **two** nonce allocators for
/// the same hot-wallet account — `submit_signed` (stop-and-wait creates: `POST /jobs`, and
/// the `GPN_FAST_AP=0` fallback) read the nonce straight from chain state, while
/// `NonceStream` (fast path: `/v1/chat/completions`, the janitor) kept its own pipeline.
/// When both were used, whichever submitted second reused a nonce the other already owned:
/// the pool rejected it (`1014 Priority is too low`) or, if the other tx had been included
/// meanwhile, the chain rejected it (`1010 Transaction is outdated`) — a create lost
/// outright, and its locally-consumed id left the predictor one ahead of the chain.
///
/// Now **every** create goes through the stream (single nonce authority). `fast` only decides
/// whether we report the predicted id immediately or wait for inclusion and report the id the
/// chain actually assigned.
///
/// MUST be called with `CREATE_LOCK` held (exactly one create in flight).
fn submit_create<F>(
    rt: &tokio::runtime::Runtime,
    client: &gpn_agent::chain::ChainClient,
    next_before: u64,
    fast: bool,
    submit: F,
) -> CreateOutcome
where
    F: FnOnce() -> Result<(), Box<dyn std::error::Error>>,
{
    let predicted = alloc_predicted_job_id(next_before);
    mark_create_pending(predicted);
    match submit() {
        Ok(()) if fast => CreateOutcome {
            created: true,
            id: predicted,
            err: None,
        },
        Ok(()) => match confirm_created(rt, client, next_before, predicted) {
            Some(id) => CreateOutcome {
                created: true,
                id,
                err: None,
            },
            None => {
                // Pool-acked but not visible yet: keep the prediction, don't rewind the
                // allocator (the tx is still in the pool and will take that id).
                println!(
                    "[ids] create not confirmed within {} ms — keeping predicted #{predicted}",
                    create_confirm_ms()
                );
                CreateOutcome {
                    created: true,
                    id: predicted,
                    err: None,
                }
            }
        },
        Err(e) => {
            println!("[create] create_job submit rejected: {e}");
            // The create may still have landed despite a slow / un-acked pool submit.
            match confirm_created(rt, client, next_before, predicted) {
                Some(id) => CreateOutcome {
                    created: true,
                    id,
                    err: None,
                },
                None => {
                    // Genuinely did not land: realign to the *current* tip (never to the
                    // pre-submit snapshot — the chain may have advanced meanwhile).
                    let tip = rt.block_on(client.get_next_job_id());
                    align_alloc(if tip > next_before { tip } else { next_before });
                    CreateOutcome {
                        created: false,
                        id: predicted,
                        err: Some(e.to_string()),
                    }
                }
            }
        }
    }
}

/// A known provider endpoint + its last-seen health.
#[derive(Clone, Debug)]
struct Provider {
    status_url: String,
    address: String,
    gflops: u64,
    /// Where `gflops` came from, as published by the heartbeat (item #93):
    /// `"attested-idle"` means this box measured the value on an idle GPU with
    /// the canonical `compute_unit` method. **Anything else is unverified** and
    /// may not be used to gate a `min_gflops` route (item #97).
    gflops_source: String,
    models: Vec<String>,
    can_pull: bool,
    tok_per_s: f64,
    owner_cost_usd_hr: f64,
    mem_bw_gbps: f64,
    vram_mb: u64,
    /// Row 351: the named GPU condition the box published (`None` = the card was
    /// read, or the box predates the field). Shown instead of a bare dash.
    gpu_condition: Option<String>,
    ram_mb: u64,
    /// GPU class advertised by the heartbeat (item 19): "discrete" |
    /// "integrated" | "unknown". A *supporting* flag for the TFLOPS floor.
    gpu_class: String,
    /// Estimated FP32 TFLOP/s advertised by the heartbeat; 0.0 = unknown.
    tflops: f64,
    /// Job types this provider advertises it can serve (`capabilities[]` from
    /// the heartbeat). Defaults to the full set when a box omits the field, so
    /// a node designed to serve everything is routable for everything.
    ///
    /// Kept as the *derived* view (row 222): built from `task_matrix`, so the
    /// flat list a legacy consumer reads can never disagree with the words the
    /// box actually advertises.
    capabilities: Vec<String>,
    /// The advertisement as a **task matrix** (row 222): the words this box says
    /// it serves and the models that serve each one. An old heartbeat
    /// (`capabilities[]` + flat `models[]`) parses into the same type — the
    /// words are derived from the capability names — so this is the reading of
    /// the advertisement, not a new requirement on providers.
    task_matrix: gpn_agent::tasks::TaskMatrix,
    /// libp2p peer id published by the heartbeat (`system_localPeerId`). Only
    /// present on boxes that can talk to their node RPC.
    peer_id: Option<String>,
    /// Public, dialable p2p multiaddrs (each ends in `/p2p/<peer_id>`).
    /// Sanitised on ingest — never relayed blindly.
    p2p_multiaddrs: Vec<String>,
    /// The provider's libp2p TCP port, advertised even behind NAT (the
    /// directory combines it with the host it reaches the provider on).
    p2p_port: Option<u16>,
    /// Referral code this provider published on its heartbeat (`ref`), as
    /// recorded by the AP on FIRST sighting. Data collection only: it is not a
    /// secret (a code is not an identity), it is never used for routing, and it
    /// never changes once recorded — see [`apply_referrals`].
    referral: Option<String>,
    /// The REFERRER's ss58 address, published beside the code (`ref_address`)
    /// so `apply_referrals` can recompute the code and prove it belongs to that
    /// wallet. Absent for legacy installs and for unverifiable codes.
    ref_address: Option<String>,
    /// SPEC 47 tier: `"backbone"` | `"leaf"`. A leaf is never published with
    /// a dialable multiaddr.
    reachability: String,
    /// The one dialable machine per LAN/egress (`GPN_SITE_GATEWAY=1`).
    gateway: bool,
    active: u64,
    capacity: u64,
    latency_ms: u64,
    last_seen: Option<Instant>,
    /// Did the AP actually reach this endpoint? `false` only for a configured /
    /// on-chain-discovered `/status` URL that did not answer.
    ///
    /// Such a row has **no identity and no capability claim**: the placeholder
    /// knows nothing about the box (not its address, not what it serves), so
    /// publishing `default_capabilities()` on it invented a "serves everything"
    /// provider that could never be leased (2026-11-07, #147 — two such rows made
    /// `/providers` show 5 providers where 3 exist).
    reachable: bool,
    /// Why this provider is considered healthy: `"push"` when a signed
    /// heartbeat arrived within its TTL, `"poll"` when the AP's own
    /// `/status` poll succeeded. Empty when it is not healthy at all.
    source: String,
    /// When this provider last delivered a pull poll (`GET /assignments`) — i.e.
    /// when we last proved we can actually HAND it work.
    ///
    /// The `POST /assign` push was deleted (#46 Phase 3), so a provider's own
    /// poll is the ONLY transport left. A box that only ever *answered* `/status`
    /// (a push-era build, or one pointed at a different access point) is
    /// reachable and reports `healthy: true`, yet no lease can ever reach it —
    /// routing to it black-holes the job until the janitor cancels it (#6237).
    pulled_seen: Option<Instant>,
    /// The chain says this provider's own account has **no free balance**, so it
    /// cannot pay the fee for its `accept_job` transaction: every lease handed
    /// to it is a job nobody can claim, which then sits `Pending` until the
    /// janitor cancels it (live 2026-11-07: box1's `5Hgbpi…` advertised 5
    /// capabilities, 16303 MB VRAM and `healthy: true` at balance 0.0000 GPN /
    /// nonce 0, and job #6551 was leased to it with no way to land).
    ///
    /// A *fact from the chain*, not a guess: `None` is "unknown" (an unreadable
    /// account, or no address to read at all). Reported for operations, but **no
    /// longer a routing exclusion** since spec 52 made the provider transition
    /// chain fee-free (#205) — see `route_candidates`' `base_ok`.
    unfunded: Option<bool>,
    /// #W78: how many peers this provider's **own node** reports it is
    /// connected to (`/status` → `peers`, read from that box's `system_peers`).
    ///
    /// The directory used to answer "is this node peered?" from membership in
    /// the access point's own peer list, which is a different fact: box 1 was
    /// syncing happily from box 2 while the site called it "not peered".
    /// `None` = not reported / unreadable (unknown), `Some(0)` = the box says it
    /// is alone — two different answers, so it is not a `bool`.
    peers: Option<u64>,
    /// #201: the release version this provider's binary reported about itself
    /// (`/status` → `version`, or the signed heartbeat). `None` = it did not
    /// say (a pre-#201 build, an unreachable endpoint, or a chain-only row) —
    /// unknown, never "no version".
    ///
    /// Why it lives in the directory at all: a box we do not manage must be
    /// judged the way a stranger's machine is — "is that build current?" has
    /// to be answerable from the network, not from an SSH session.
    version: Option<String>,
    /// The commit that build came from, when the box said. `None` = unknown.
    git_sha: Option<String>,
    /// Item 253: the on-chain GPU fingerprint (`gpu_info_hash`) this provider's
    /// account attested, hex-encoded. `None` = no attestation record, or the
    /// chain could not be read. A fingerprint is **self-reported at
    /// registration**, so it is only evidence of what the machine claimed
    /// unless [`Provider::gpu_verified`] is true.
    gpu_info_hash: Option<String>,
    /// Item 253: `ChallengeVerified[who] == AttestationChallenge` on chain —
    /// the challenge the account mined was node-verified against the current
    /// challenge. `false` includes "never checked" and "unreadable": the
    /// honest default is unverified, never a bare fact.
    gpu_verified: bool,
    /// Item 272: the provider says its model is **not resident yet and it is
    /// still inside its post-restart warm-up window** — i.e. a request routed
    /// to it now would spend its whole client budget inside the ~13 s Ollama
    /// model load (measured 2026-11-25 09:14 PT: two 10 s timeouts, then the
    /// third call answered in 0.193 s).
    ///
    /// `None` = the box did not say (older build, or its `/api/ps` read
    /// failed): **unknown**, and routing treats unknown as "not warming" — the
    /// gate may only ever turn a request away on a self-declared transient
    /// state, never on a missing field.
    warming: Option<bool>,
    /// Row 263: the dialable render channel this provider's **process**
    /// published with its poll (`http://host:port/channel/job`), when it serves
    /// one. A `pull://` box has no `status_url` to derive a channel from, which
    /// is why image routing used to answer `no channel render endpoint at
    /// <unresolved>` for a box whose channel was up. Probed before use, so a
    /// stale or unreachable value is skipped, never trusted.
    channel_url: Option<String>,
    /// Row 309: the routing standing recorded by the outcome ledger
    /// (`gpn_agent::provider_health`) — `healthy`, `probation` (routed only as
    /// the last-resort probe) or `ejected` (not routed, reason published).
    /// A provider whose `/status` is fine but whose jobs keep dying is exactly
    /// the 2026-11-28 box-2 case; "healthy" here means "finishes work", not
    /// "answers a heartbeat".
    standing: gpn_agent::provider_health::Detail,
    /// Row 450 phase 4: the bearer token this node's own access point requires
    /// from non-loopback callers, as reported on its signed heartbeat. The
    /// directory carries it to the site proxy (`access_points[].token`).
    /// `None` = the box did not say (an old build, or a polled-only row).
    ap_token: Option<String>,
}

fn opt(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn jpost(url: &str) -> Option<Value> {
    // Allow `--providers http://host:port` (append /status) or a full URL.
    let url = if url.contains("/status") {
        url.to_string()
    } else {
        format!("{}/status", url.trim_end_matches('/'))
    };
    let t0 = Instant::now();
    let body = reqwest::blocking::Client::new()
        .get(&url)
        .timeout(Duration::from_millis(2000))
        .send()
        .ok()?
        .text()
        .ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let mut v = v;
    v["__latency_ms"] = json!(t0.elapsed().as_millis() as u64);
    Some(v)
}

/// How long a capability snapshot received in a pull poll is trusted. The
/// poll long-poll is 25 s, so a live provider refreshes this every ~25 s; three
/// missed polls (75 s) retire it, which is the same order as the 5 s `/status`
/// poll's tolerance for a box that has gone away.
const POLL_CAPS_TTL_SECS: u64 = 90;

/// Capability snapshots delivered by pull polls, keyed by
/// `(provider address, polling process)`.
///
/// One address can host several provider processes (this box runs the LLM and
/// diffusion providers under one wallet, plus a fine-tune provider under its
/// own). Keying by address alone let the last poll win, so the address's
/// advertised capability set flip-flopped — and a process that shipped the
/// whole *host's* capability list made a fine-tune-only identity look like a
/// full LLM/image provider (#100).
type PollCaps = std::collections::HashMap<(String, String), (Instant, Value)>;

/// Latency assumed for a provider we have never dialled (pull-only behind
/// NAT). It is deliberately neutral: a client-measured RTT hint still wins in
/// `pick()`, and an AP-measured value (when a `/status` endpoint exists) is
/// preferred over it.
fn pull_default_latency_ms() -> u64 {
    std::env::var("GPN_PULL_DEFAULT_LATENCY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100)
}

/// Accept only a plausible libp2p peer id (base58, ed25519 `12D3Koo…` or
/// legacy `Qm…`).
fn clean_peer_id(raw: &str) -> Option<String> {
    gpn_agent::seedlist::clean_peer_id(raw)
}

/// Structural multiaddr check: `/proto/value/…`, every protocol whitelisted,
/// numeric ports in range, and a trailing `/p2p/<peer-id>` (without one the
/// client cannot dial it, so it is not worth publishing).
///
/// Delegates to [`gpn_agent::seedlist::clean_published_multiaddr`] so the access
/// point and the provider heartbeat share ONE definition — a round-trip test
/// there proves the emitter's output is accepted here.
fn clean_p2p_multiaddr(raw: &str) -> Option<String> {
    gpn_agent::seedlist::clean_published_multiaddr(raw)
}

fn p2p_port_of(multiaddr: &str) -> Option<u16> {
    let (_, rest) = multiaddr.split_once("/tcp/")?;
    let port: u32 = rest.split('/').next()?.parse().ok()?;
    if (1..=65535).contains(&port) {
        Some(port as u16)
    } else {
        None
    }
}

/// Extract + sanitise the peer-publication fields from a heartbeat/caps value.
///
/// A peer id is required before any multiaddr is trusted: every address must
/// end in `/p2p/<that same id>`, so a provider cannot advertise an address for
/// somebody else's identity.
fn p2p_fields(v: &Value) -> (Option<String>, Vec<String>, Option<u16>) {
    let peer_id = v
        .get("peer_id")
        .and_then(|x| x.as_str())
        .and_then(clean_peer_id);

    let mut multiaddrs: Vec<String> = Vec::new();
    if let Some(pid) = peer_id.as_deref() {
        if let Some(arr) = v.get("multiaddrs").and_then(|x| x.as_array()) {
            for raw in arr.iter().filter_map(|s| s.as_str()) {
                if let Some(ma) = clean_p2p_multiaddr(raw) {
                    let trailing = ma.rsplit_once("/p2p/").map(|(_, id)| id).unwrap_or("");
                    if trailing == pid {
                        multiaddrs.push(ma);
                    }
                }
            }
        }
        multiaddrs.sort();
        multiaddrs.dedup();
    }

    // A p2p port is only meaningful **together with the peer id that owns it**:
    // the directory synthesises `<host the AP reached>:<p2p_port>/p2p/<peer_id>`,
    // so publishing a port without its own identity would let one node's port
    // be combined with another node's peer id. No identity → no port.
    let p2p_port = if peer_id.is_some() {
        v.get("p2p_port")
            .and_then(|x| x.as_u64())
            .filter(|p| (1..=65535).contains(p))
            .map(|p| p as u16)
            .or_else(|| multiaddrs.iter().find_map(|m| p2p_port_of(m)))
    } else {
        None
    };

    (peer_id, multiaddrs, p2p_port)
}

/// Build a registry entry from a capability snapshot that arrived in a pull
/// poll (#46 Phase 3 step 2). This is the SAME field set `/status` provides,
/// minus anything the provider did not report (defaults mirror the `/status`
/// path so a partial snapshot cannot make an entry unroutable).
fn provider_from_caps(addr: &str, v: &Value, status_url: String, latency_ms: u64) -> Provider {
    let arr_of = |key: &str| -> Vec<String> {
        v.get(key)
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let caps = arr_of("capabilities");
    // Row 222: ONE reading of the advertisement. New shape (`tasks`,
    // `task_models`, `limits`) and old shape (`capabilities` + flat `models[]`)
    // both become a `TaskMatrix`; `capabilities` below is then *derived* from it
    // so the flat view cannot drift from the words the box advertises.
    let task_matrix = gpn_agent::tasks::parse_advertisement(v);
    let (peer_id, p2p_multiaddrs, p2p_port) = p2p_fields(v);
    Provider {
        status_url,
        address: addr.to_string(),
        gflops: v.get("gflops").and_then(|x| x.as_u64()).unwrap_or(0),
        gflops_source: v
            .get("gflops_source")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        models: arr_of("models"),
        can_pull: v.get("can_pull").and_then(|x| x.as_bool()).unwrap_or(false),
        tok_per_s: v.get("tok_per_s").and_then(|x| x.as_f64()).unwrap_or(40.0),
        owner_cost_usd_hr: v
            .get("owner_cost_usd_hr")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.03),
        mem_bw_gbps: v
            .get("mem_bw_gbps")
            .and_then(|x| x.as_f64())
            .unwrap_or(250.0),
        vram_mb: v.get("vram_mb").and_then(|x| x.as_u64()).unwrap_or(0),
        gpu_condition: v
            .get("gpu_condition")
            .and_then(|x| x.as_str())
            .and_then(gpn_agent::provider_heartbeat::clean_condition),
        ram_mb: v.get("ram_mb").and_then(|x| x.as_u64()).unwrap_or(0),
        gpu_class: v
            .get("gpu_class")
            .and_then(|x| x.as_str())
            .unwrap_or("unknown")
            .to_string(),
        tflops: v.get("tflops").and_then(|x| x.as_f64()).unwrap_or(0.0),
        capabilities: if caps.is_empty()
            && task_matrix.tasks.is_empty()
            && !v
                .get("caps_declared")
                .and_then(|x| x.as_bool())
                .unwrap_or(false)
        {
            // No capability information at all (legacy snapshot) — assume the
            // full set, exactly as before.
            default_capabilities()
        } else {
            // A declared-but-empty list is a deliberate answer: this process
            // serves none of the kinds the host advertises. Keep it empty so
            // routing fails closed instead of inventing capabilities (#100).
            task_matrix.capabilities.clone()
        },
        task_matrix,
        peer_id,
        p2p_multiaddrs,
        p2p_port,
        // Raw candidate; validated + first-write-wins recorded in
        // `apply_referrals` (which also knows the peer id, for self-referral).
        referral: v
            .get("ref")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        ref_address: v
            .get("ref_address")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        reachability: v
            .get("reachability")
            .and_then(|x| x.as_str())
            .unwrap_or("backbone")
            .to_string(),
        gateway: v.get("gateway").and_then(|x| x.as_bool()).unwrap_or(false),
        active: v.get("active").and_then(|x| x.as_u64()).unwrap_or(0),
        capacity: v
            .get("capacity")
            .and_then(|x| x.as_u64())
            .unwrap_or(1)
            .max(1),
        latency_ms,
        last_seen: Some(Instant::now()),
        reachable: true,
        source: "poll".to_string(),
        pulled_seen: None,
        unfunded: None,
        // #W78: the box's own peer count, carried on the poll snapshot. Absent
        // (`null`) on an older build ⇒ unknown, never "0 peers".
        peers: v.get("peers").and_then(|x| x.as_u64()),
        // #201: the build the box reported, bounded like any self-claim.
        version: v
            .get("version")
            .and_then(|x| x.as_str())
            .and_then(gpn_agent::provider_heartbeat::clean_build_string),
        ap_token: None,
        git_sha: v
            .get("git_sha")
            .and_then(|x| x.as_str())
            .and_then(gpn_agent::provider_heartbeat::clean_build_string),
        // Item 253: A `/status` body is a self-report and carries no
        // fingerprint we can trust; the chain read in
        // `apply_gpu_fingerprints` stamps both fields.
        gpu_info_hash: None,
        gpu_verified: false,
        channel_url: v
            .get("channel_url")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        // Item 272: only a real boolean is a claim; absent stays unknown.
        warming: v.get("warming").and_then(|x| x.as_bool()),
        // Row 309: filled from the outcome ledger by `apply_health` each poll.
        standing: Default::default(),
    }
}

/// Record a capability snapshot delivered by `GET /assignments?…&caps=…`.
///
/// Keyed by the canonical ss58 address (the poll's `provider` may be hex), so
/// a snapshot merges with an on-chain-discovered entry for the same box rather
/// than duplicating it.
fn ingest_caps(poll_caps: &Arc<Mutex<PollCaps>>, provider: &str, caps: &Value) {
    let addr = if provider.starts_with("0x") || provider.starts_with("0X") {
        hex_to_ss58(provider).unwrap_or_else(|| provider.to_string())
    } else {
        provider.to_string()
    };
    // The snapshot's own `address` must never redirect the entry: the caller is
    // authenticated as `provider`, so that is who these capabilities belong to.
    // `caps_source` distinguishes co-located processes on that one address; a
    // snapshot from an older build carries none and simply replaces itself.
    let source = caps
        .get("caps_source")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    poll_caps
        .lock()
        .unwrap()
        .insert((addr, source), (Instant::now(), caps.clone()));
}

/// Aggregate every live snapshot for one address into a single capability view.
///
/// Capabilities and models are **unioned** (the address's processes serve the
/// union between them), while the hardware/load fields come from the newest
/// snapshot (same host) and `capacity`/`active` take the max, because two
/// processes on one GPU do not double the box's capacity.
fn aggregate_snapshots(snaps: &[Value]) -> Value {
    let mut out = snaps
        .first()
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let arr_of = |v: &Value, key: &str| -> Vec<String> {
        v.get(key)
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut caps: Vec<String> = Vec::new();
    let mut models: Vec<String> = Vec::new();
    let mut declared = false;
    let mut capacity = 0u64;
    let mut active = 0u64;
    // Row 263: the address's render channel, from whichever process on it
    // published one. Taking only the NEWEST snapshot would let a chat-only
    // process's poll erase it, so the union rule used for caps/models applies
    // here too.
    let mut channel_url: Option<String> = None;
    // Item 272: one address can host several provider processes. The address is
    // "warming" only when **every** snapshot on it says so (a warm sibling can
    // serve), and only when at least one said anything at all.
    let mut warming_any = false;
    let mut warming_all = true;
    for s in snaps {
        match s.get("warming").and_then(|x| x.as_bool()) {
            Some(w) => {
                warming_any = true;
                warming_all &= w;
            }
            None => warming_all = false,
        }
        if channel_url.is_none() {
            channel_url = s
                .get("channel_url")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(String::from);
        }
        for c in arr_of(s, "capabilities") {
            if !caps.iter().any(|h| h.eq_ignore_ascii_case(&c)) {
                caps.push(c);
            }
        }
        for m in arr_of(s, "models") {
            if !models.iter().any(|h| h == &m) {
                models.push(m);
            }
        }
        declared |= s
            .get("caps_declared")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        capacity = capacity.max(s.get("capacity").and_then(|x| x.as_u64()).unwrap_or(0));
        active = active.max(s.get("active").and_then(|x| x.as_u64()).unwrap_or(0));
    }
    if let Some(o) = out.as_object_mut() {
        o.insert(
            "capabilities".into(),
            Value::Array(caps.into_iter().map(Value::String).collect()),
        );
        o.insert(
            "models".into(),
            Value::Array(models.into_iter().map(Value::String).collect()),
        );
        if declared {
            o.insert("caps_declared".into(), Value::Bool(true));
        }
        if capacity > 0 {
            o.insert("capacity".into(), json!(capacity));
        }
        o.insert("active".into(), json!(active));
        if let Some(u) = channel_url {
            o.insert("channel_url".into(), Value::String(u));
        }
        if warming_any {
            o.insert("warming".into(), Value::Bool(warming_all));
        } else {
            o.remove("warming");
        }
    }
    out
}

/// Merge fresh poll-delivered capability snapshots into the `/status`-pulled
/// registry (#46 Phase 3 step 2).
///
/// This is what removes the inbound-`/status` dependency: a provider behind
/// NAT/CGNAT never appears in the URL list (it has no reachable endpoint), but
/// its own poll feeds the registry, so the scheduler can route to it. A snapshot
/// for a box that also has a dialable `/status` replaces the measured fields
/// but KEEPS the AP-measured latency and the endpoint URL (the endpoint is a
/// routing key for client RTT hints and the diffusion port mapping).
fn apply_poll_caps(out: &mut Vec<Provider>, poll_caps: &Arc<Mutex<PollCaps>>) {
    // Group the live snapshots per address, newest first, then collapse each
    // group into one capability view. Ordering matters only for the fields we
    // take from the newest snapshot.
    let snapshots: Vec<(String, Value)> = {
        let map = poll_caps.lock().unwrap();
        let mut by_addr: std::collections::HashMap<String, Vec<(Instant, Value)>> =
            std::collections::HashMap::new();
        for ((addr, _source), (seen, v)) in map.iter() {
            if seen.elapsed().as_secs() <= POLL_CAPS_TTL_SECS {
                by_addr
                    .entry(addr.clone())
                    .or_default()
                    .push((*seen, v.clone()));
            }
        }
        by_addr
            .into_iter()
            .map(|(addr, mut snaps)| {
                snaps.sort_by_key(|a| std::cmp::Reverse(a.0));
                let vals: Vec<Value> = snaps.into_iter().map(|(_, v)| v).collect();
                (addr, aggregate_snapshots(&vals))
            })
            .collect()
    };
    for (addr, caps) in snapshots {
        let existing = out
            .iter()
            .position(|p| p.address.eq_ignore_ascii_case(&addr));
        match existing {
            Some(i) => {
                let status_url = out[i].status_url.clone();
                let measured = out[i].latency_ms;
                let latency = if measured > 0 && measured < 9999 {
                    measured
                } else {
                    pull_default_latency_ms()
                };
                out[i] = merge_poll_snapshot(&out[i], &caps, status_url, latency);
                out[i].pulled_seen = Some(Instant::now());
            }
            None => {
                let mut fresh = provider_from_caps(
                    &addr,
                    &caps,
                    format!("pull://{addr}"),
                    pull_default_latency_ms(),
                );
                fresh.pulled_seen = Some(Instant::now());
                out.push(fresh);
            }
        }
    }
}

/// Merge signed push heartbeats into the poll-built registry.
///
/// A pushed record and a polled record for the same machine **merge into one
/// row**: the push refreshes health + live fields, the poll keeps the measured
/// latency/endpoint. Matching is by peer id first (one node = one libp2p key)
/// and by address second (a provider that does not publish a peer id).
///
/// `source` records *why* the row is healthy: `"push"` wins when a signed
/// heartbeat is inside its TTL, because that is the evidence a NAT'd box can
/// produce; `"poll"` is the old inbound-`/status` path.
fn apply_push_heartbeats(
    out: &mut Vec<Provider>,
    pushed: &[&gpn_agent::provider_heartbeat::PushedProvider],
) {
    let now = Instant::now();
    for p in pushed {
        let existing = out.iter().position(|x| {
            x.peer_id.as_deref() == Some(p.peer_id.as_str())
                || (!p.address.is_empty() && x.address.eq_ignore_ascii_case(&p.address))
        });
        match existing {
            Some(i) => {
                let row = &mut out[i];
                if row.address.is_empty() {
                    row.address = p.address.clone();
                }
                if row.peer_id.is_none() {
                    row.peer_id = Some(p.peer_id.clone());
                }
                if !p.multiaddrs.is_empty() {
                    row.p2p_multiaddrs = p.multiaddrs.clone();
                }
                if !p.models.is_empty() {
                    row.models = p.models.clone();
                }
                if p.vram_mb > 0 {
                    row.vram_mb = p.vram_mb;
                }
                // Row 351: a push box's reason rides the heartbeat too.
                if p.gpu_condition.is_some() {
                    row.gpu_condition = p.gpu_condition.clone();
                }
                if p.capacity > 0 {
                    row.capacity = p.capacity;
                }
                row.reachability = p.reachability.clone();
                row.gateway = p.gateway;
                row.active = p.active_jobs;
                row.last_seen = Some(now);
                row.source = "push".to_string();
                // #201: the build rides the signed heartbeat, so a push-only
                // box is identifiable even when the AP never reaches /status.
                if p.version.is_some() {
                    row.version = p.version.clone();
                }
                if p.git_sha.is_some() {
                    row.git_sha = p.git_sha.clone();
                }
                if p.ap_token.is_some() {
                    row.ap_token = p.ap_token.clone();
                }
            }
            None => {
                out.push(Provider {
                    status_url: String::new(),
                    address: p.address.clone(),
                    gflops: 0,
                    gflops_source: String::new(),
                    models: p.models.clone(),
                    can_pull: true,
                    tok_per_s: 40.0,
                    owner_cost_usd_hr: 0.03,
                    mem_bw_gbps: 0.0,
                    vram_mb: p.vram_mb,
                    gpu_condition: p.gpu_condition.clone(),
                    ram_mb: 0,
                    gpu_class: "unknown".to_string(),
                    tflops: 0.0,
                    capabilities: default_capabilities(),
                    // A signed heartbeat carries models but no capability claim
                    // (row 222: the PUSH transport predates the matrix), so the
                    // matrix is read from the default capability set + the models
                    // it did send. Same reading as a polling box, no invention.
                    task_matrix: gpn_agent::tasks::parse_advertisement(&json!({
                        "capabilities": default_capabilities(),
                        "models": p.models
                    })),
                    peer_id: Some(p.peer_id.clone()),
                    p2p_multiaddrs: p.multiaddrs.clone(),
                    p2p_port: None,
                    referral: None,
                    ref_address: None,
                    reachability: p.reachability.clone(),
                    gateway: p.gateway,
                    active: p.active_jobs,
                    capacity: p.capacity.max(1),
                    latency_ms: pull_default_latency_ms(),
                    last_seen: Some(now),
                    reachable: true,
                    source: "push".to_string(),
                    pulled_seen: None,
                    unfunded: None,
                    // A signed heartbeat carries no peer count (the poll
                    // snapshot does); the poll row for this same box supplies
                    // it, and this merge never clears it.
                    peers: None,
                    version: p.version.clone(),
                    git_sha: p.git_sha.clone(),
                    ap_token: p.ap_token.clone(),
                    // Item 253: stamped from the chain afterwards.
                    gpu_info_hash: None,
                    gpu_verified: false,
                    // A signed heartbeat carries no channel URL: it is
                    // published on the poll snapshot (row 263).
                    channel_url: None,
                    // Nor a warm-up claim (item 272): that rides the poll
                    // snapshot, and unknown must stay unknown.
                    warming: None,
                    // Row 309: stamped from the outcome ledger each poll.
                    standing: Default::default(),
                });
            }
        }
    }
}

/// Merge a poll-delivered capability snapshot into an existing registry entry.
///
/// The existing entry's `status_url` is the endpoint the access point actually
/// measured, so **that record is authoritative for which box this is**. The p2p
/// identity (peer id + port) belongs to exactly one node; a snapshot that names
/// a *different* peer id for that endpoint must therefore never overwrite it.
///
/// Without this rule the AP would publish
/// `/ip4/<this record's status_url host>/tcp/30333/p2p/<another node's id>` —
/// which is precisely the mis-paired entry observed on gpncoin.ai/seeds.json
/// (`/ip4/23.241.109.255/…/p2p/12D3KooWAFtUNxc…`, box #1's host carrying the
/// Linux node's peer id). Two boxes sharing one ss58 address (or one of them
/// reporting a stale id) is enough to trigger it.
fn merge_poll_snapshot(
    existing: &Provider,
    caps: &Value,
    status_url: String,
    latency_ms: u64,
) -> Provider {
    let mut merged = provider_from_caps(&existing.address, caps, status_url, latency_ms);
    match existing.peer_id.as_deref() {
        Some(have) if merged.peer_id.as_deref() != Some(have) => {
            log::warn!(
                "providers: {} polled a peer_id ({}) that differs from the one measured for \
                 this endpoint ({}); keeping the measured identity so the directory cannot \
                 pair this host with another node's peer id",
                merged.status_url,
                merged.peer_id.as_deref().unwrap_or("none"),
                have
            );
            merged.peer_id = existing.peer_id.clone();
            merged.p2p_multiaddrs = existing.p2p_multiaddrs.clone();
            merged.p2p_port = existing.p2p_port;
        }
        _ => {
            // Same identity (or none measured yet): never lose information.
            if merged.p2p_multiaddrs.is_empty() {
                merged.p2p_multiaddrs = existing.p2p_multiaddrs.clone();
            }
            if merged.p2p_port.is_none() {
                merged.p2p_port = existing.p2p_port;
            }
        }
    }
    // The referral is never re-derived from a poll: whatever this address was
    // first attributed to stays (`apply_referrals` is the authority).
    if merged.referral.is_none() {
        merged.referral = existing.referral.clone();
    }
    // Same rule for the render channel: a poll from a co-located process that
    // serves no render channel must not erase the one this address published
    // (row 263) — the next diffusion poll would restore it, but the gap would
    // refuse an image request that should have routed.
    if merged.channel_url.is_none() {
        merged.channel_url = existing.channel_url.clone();
    }
    // Row 450 phase 4: the AP token rides the signed heartbeat, not the poll
    // snapshot — a poll must never erase the token a push delivered.
    if merged.ap_token.is_none() {
        merged.ap_token = existing.ap_token.clone();
    }
    merged
}

/// Record + attach referral codes for the providers in the registry.
///
/// Two passes over the freshly polled list:
///
/// 1. **Record** — a provider that published `ref` on its heartbeat has it
///    stored against its ss58 address, **once**. `record_once` validates the
///    code, refuses a code that names the node itself (self-referral), and is
///    write-once per address, so a box cannot re-point itself at a different
///    referrer later.
/// 2. **Attach** — every entry then carries the *recorded* code (not the
///    published one), so `/providers` shows the attribution the airdrop
///    calculator will use rather than whatever the last heartbeat claimed.
///
/// Nothing here affects routing: a provider with no code, a bad code or a
/// self-referral is still a perfectly routable provider.
fn apply_referrals(out: &mut [Provider]) {
    let path = gpn_agent::referral::registry_path();
    apply_referrals_at(out, &path);
}

/// [`apply_referrals`] with an explicit registry path (tests use a temp file).
fn apply_referrals_at(out: &mut [Provider], path: &std::path::Path) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for p in out.iter_mut() {
        let addr = p.address.trim().to_string();
        if addr.is_empty() {
            continue;
        }
        let Some(raw) = p.referral.take() else {
            continue;
        };
        let ref_addr = p.ref_address.clone();
        match gpn_agent::referral::record_once_checked(
            path,
            &addr,
            &raw,
            ref_addr.as_deref(),
            p.peer_id.as_deref(),
            now,
        ) {
            Ok(gpn_agent::referral::RecordOutcome::New(code)) => {
                println!("[referral] {addr} attributed to {code}");
            }
            Ok(gpn_agent::referral::RecordOutcome::Existing(code)) => {
                if !code.eq_ignore_ascii_case(&raw) {
                    println!(
                        "[referral] {addr} already attributed to {code}; ignoring new value {raw}"
                    );
                }
            }
            Ok(gpn_agent::referral::RecordOutcome::SelfReferral(code)) => {
                eprintln!("[referral] {addr} published its own code ({code}); not recorded");
            }
            Ok(gpn_agent::referral::RecordOutcome::Invalid(e)) => {
                eprintln!("[referral] {addr} published an unusable code ({e}); not recorded");
            }
            Ok(gpn_agent::referral::RecordOutcome::MalformedCode(e)) => {
                eprintln!("[referral] {addr} published an unusable code ({e}); not recorded");
            }
            Ok(gpn_agent::referral::RecordOutcome::InvalidForAddress(code)) => {
                eprintln!(
                    "[referral] {addr} published {code} with an address that does not produce it; \
recorded as invalid_for_address (not credited)"
                );
            }
            Ok(gpn_agent::referral::RecordOutcome::Skipped) => {}
            Err(e) => eprintln!("[referral] could not record {addr}: {e}"),
        }
    }
    let reg = gpn_agent::referral::load_registry(path);
    for p in out.iter_mut() {
        if let Some(entry) = reg.get(p.address.trim()) {
            p.referral = Some(entry.r#ref.clone());
        }
    }
}

/// The registry entry for a configured / chain-discovered endpoint that did not
/// answer its `/status` poll.
///
/// It is a **placeholder, not a provider**: we know a URL is configured and that
/// nothing answered there. We do not know the box's address, its hardware or
/// what it serves, so it must make no capability claim at all. The old arm
/// filled `default_capabilities()`, which `/providers` then published as a
/// five-capability provider that could never be leased — twice, because these
/// rows have no address to de-duplicate on (#147, live 2026-11-07).
fn unreachable_placeholder(status_url: String) -> Provider {
    Provider {
        status_url,
        address: String::new(),
        gflops: 0,
        gflops_source: String::new(),
        models: vec![],
        can_pull: false,
        tok_per_s: 40.0,
        owner_cost_usd_hr: 0.03,
        mem_bw_gbps: 250.0,
        vram_mb: 0,
        gpu_condition: None,
        ram_mb: 0,
        gpu_class: "unknown".to_string(),
        tflops: 0.0,
        // No declaration, no assumption: an endpoint we could not reach serves
        // nothing we can prove.
        capabilities: vec![],
        task_matrix: Default::default(),
        peer_id: None,
        p2p_multiaddrs: vec![],
        p2p_port: None,
        referral: None,
        ref_address: None,
        reachability: "leaf".to_string(),
        gateway: false,
        active: 0,
        capacity: 0,
        latency_ms: 9999,
        last_seen: None,
        reachable: false,
        source: String::new(),
        pulled_seen: None,
        // There is no address to read a balance at: unknown, never `false`.
        unfunded: None,
        // Nothing answered, so nothing was measured about its peering.
        peers: None,
        // Nor can an endpoint that never answered say which build it runs.
        version: None,
        ap_token: None,
        git_sha: None,
        // Item 253: nothing answered, so nothing is known about its GPU.
        gpu_info_hash: None,
        gpu_verified: false,
        // No answer means no channel URL either.
        channel_url: None,
        // Nor a warm-up claim (item 272).
        warming: None,
        // Row 309: an endpoint with no identity has no recorded outcomes.
        standing: Default::default(),
    }
}

/// One `/providers` row for a registry entry that has an identity.
fn provider_json(p: &Provider) -> serde_json::Value {
    json!({
    "status_url": p.status_url, "address": p.address, "gflops": p.gflops,
    "gflops_source": p.gflops_source,
    "gflops_verified": p.gflops_source.eq_ignore_ascii_case("attested-idle"),
    "models": p.models,
    "active": p.active, "capacity": p.capacity, "latency_ms": p.latency_ms,
    "vram_mb": (p.vram_mb > 0).then_some(p.vram_mb),
    // Row 351: why `vram_mb` is null, in the box's own words. `null` = readable.
    "gpu_condition": p.gpu_condition,
    "ram_mb": (p.ram_mb > 0).then_some(p.ram_mb),
    "gpu_class": p.gpu_class, "tflops": p.tflops,
    "capabilities": p.capabilities,
    // Row 222: the routing view is the matrix, not the flat list:
    // a consumer can see which models serve which word on this
    // box, and the AP's own gate is the same object.
    "tasks": p.task_matrix.tasks,
    "task_models": p.task_matrix.models,
    "task_limits": p.task_matrix.limits,
    // Row 263: the render channel this process published, when it serves one.
    "channel_url": p.channel_url,
    // Item 272: `true` explains a `503 gpn_warming` an operator would otherwise
    // read as a broken AP; `null` = the box did not say (never "warm").
    "warming": p.warming,
    // An endpoint that never answered has no identity and no
    // capability claim: `capabilities` is empty and this is
    // false, so no consumer can read it as a provider (#147).
    "reachable": p.reachable,
    "peer_id": p.peer_id, "multiaddrs": p.p2p_multiaddrs,
    "p2p_port": p.p2p_port,
    // Row 226: the referral code is NOT published here. This route is
    // public, and "node → code" is exactly the third-party attribution
    // the operator-only rule forbids: a scraper could rebuild the whole
    // leaderboard from it. The code is internal state; an operator reads
    // their own count via the signed `GET /api/referrals`, the admin
    // reads the registry with `gpn-referrals --all` on this host.
    "reachability": p.reachability,
    "gateway": p.gateway,
    "healthy": p.last_seen.is_some(),
    // A provider the chain says cannot pay an `accept_job` fee is
    // advertised here (an operator must be able to SEE the box and
    // why it gets no work) but is never routed any. `null` when
    // the account could not be read — unknown is not "funded".
    "unfunded": p.unfunded,
    // #W78: this box's own peer count (`null` = unknown). The
    // directory shows "peered" from this, not from whether the
    // node happens to peer with the access point.
    "peers": p.peers,
    // #201: the build the box reported about itself, so "did
    // that unmanaged node update?" is answerable from the
    // network. `null` = it did not say.
    "version": p.version,
    "git_sha": p.git_sha,
    // Item 253: a GPU fingerprint is a self-report until the chain's
    // challenge verifier confirms it. The field is always present, with
    // `hash: null` when unknown, so a consumer cannot read silence as proof.
    "gpu_fingerprint": {
        "hash": p.gpu_info_hash,
        "verified": p.gpu_verified
    },
    "source": p.source,
    // Row 309: a provider whose JOBS keep failing is not "healthy" just
    // because its /status answers. `standing` is the routing truth
    // (`healthy` | `probation` | `ejected`); `ejected` is kept as a plain
    // boolean so existing consumers need no new parser, and the reason is
    // published where an operator can act on it.
    "standing": p.standing.standing.as_str(),
    "ejected": p.standing.standing == gpn_agent::provider_health::Standing::Ejected,
    "ejection_reason": if p.standing.reason.is_empty() { serde_json::Value::Null } else { json!(p.standing.reason) },
    "consecutive_failures": p.standing.consecutive_failures,
    "failures_in_window": p.standing.failures_in_window,
    "attempts_in_window": p.standing.attempts_in_window
    })
}

/// The body of `GET /providers`.
///
/// Row 239: an entry with no address is an endpoint that did not answer, not a
/// provider — publishing it inside `providers` made the directory say 7 where 5
/// machines exist, and every consumer (site, dashboard, `gpn_status`) inherited
/// the over-count. The operational signal is kept, in a field that cannot be
/// mistaken for a provider.
fn providers_payload(reg: &[Provider]) -> serde_json::Value {
    let mut providers = Vec::new();
    let mut unreachable = Vec::new();
    for p in reg {
        if p.address.is_empty() {
            unreachable.push(json!({
                "url": p.status_url,
                "last_error": "did not answer /status",
                "reachable": false
            }));
        } else {
            providers.push(provider_json(p));
        }
    }
    json!({ "providers": providers, "unreachable_endpoints": unreachable })
}

/// The host part of a `http://host:port/status` URL (lowercased, port stripped).
fn url_host(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let authority = rest.split('/').next()?;
    let hostport = authority.rsplit('@').next()?;
    if hostport.is_empty() {
        return None;
    }
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        // IPv6 literal: keep it bracketed so it never collides with a port.
        format!("[{}", stripped.split(']').next().unwrap_or(""))
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    Some(host.to_ascii_lowercase()).filter(|h| !h.is_empty())
}

/// Every host a registry row is known by: its `/status` URL plus the host of
/// each published p2p multiaddr (`/ip4/<h>/…`, `/ip6/<h>/…`, `/dns4/<h>/…`).
fn known_hosts(p: &Provider) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    if let Some(h) = url_host(&p.status_url) {
        hosts.push(h);
    }
    for ma in &p.p2p_multiaddrs {
        let parts: Vec<&str> = ma.split('/').collect();
        for i in 0..parts.len().saturating_sub(1) {
            if matches!(parts[i], "ip4" | "ip6" | "dns" | "dns4" | "dns6") {
                let h = parts[i + 1].to_ascii_lowercase();
                if !h.is_empty() {
                    hosts.push(h);
                }
                break;
            }
        }
    }
    hosts
}

/// Collapse the registry to one row per provider.
///
/// Two rules:
///  * one address is one provider — keep the lowest-latency record (a box
///    listed both statically and on-chain, or polled and pushed);
///  * an **address-less placeholder** (an endpoint that never answered) is
///    dropped when another row already covers the same host, because that is
///    the same box seen twice — a live entry must never be duplicated by the
///    placeholder for the URL it is registered under (#147).
fn dedupe_rows(out: &mut Vec<Provider>) {
    dedupe_rows_owned(out, &std::collections::HashMap::new());
}

/// `dedupe_rows`, plus the chain's own answer to "whose endpoint is this?".
///
/// The host-based rule cannot see through a transport difference: box 1's live
/// row is registered as `pull://5HgbpiTY…` with no multiaddrs, while the
/// placeholder for the same machine says `http://23.241.109.255:8093/status` —
/// no host in common. `ComputeMarketplace::ProviderEndpoints` does know the
/// owner, so a placeholder whose URL is registered by an account that already
/// has a live row is that row's machine, not a second provider (row 239).
fn dedupe_rows_owned(
    out: &mut Vec<Provider>,
    chain_owner: &std::collections::HashMap<String, String>,
) {
    out.sort_by_key(|p| p.latency_ms);
    let covered: std::collections::HashSet<String> = out
        .iter()
        .filter(|p| !p.address.is_empty())
        .flat_map(known_hosts)
        .collect();
    let live_addrs: std::collections::HashSet<String> = out
        .iter()
        .filter(|p| !p.address.is_empty())
        .map(|p| p.address.clone())
        .collect();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    out.retain(|p| {
        if p.address.is_empty() {
            // No identity: keep it only as a first-class "this URL is down"
            // row, never as a second copy of a host we already measure — or of
            // an account the chain says owns this endpoint and that we already
            // measure under some other URL (row 239).
            if let Some(owner) = chain_owner.get(&p.status_url) {
                if live_addrs.contains(owner) {
                    return false;
                }
            }
            return !known_hosts(p).iter().any(|h| covered.contains(h));
        }
        seen.insert(p.address.clone())
    });
}

/// Poll every provider's /status into the shared registry.
///
/// The candidate set is the **union** of (a) any static `--providers` URLs and
/// (b) providers DISCOVERED ON-CHAIN (`ComputeMarketplace::ProviderEndpoints`,
/// item 1). On-chain discovery means a new provider becomes routable without
/// editing the access point's config — it just advertises its endpoint with
/// `set_provider_endpoint` and this loop picks it up. Entries that resolve to
/// the same provider address are de-duplicated (keep the lowest-latency URL), so
/// a node that is listed both statically and on-chain isn't counted twice.
fn refresh(
    registry: &Arc<Mutex<Vec<Provider>>>,
    urls: &Arc<Vec<String>>,
    client: Arc<ChainClient>,
    rt: Arc<tokio::runtime::Runtime>,
    poll_caps: Arc<Mutex<PollCaps>>,
    push_registry: Arc<Mutex<PushRegistry>>,
    health: gpn_agent::provider_health::SharedLedger,
    denylist: Arc<Mutex<gpn_agent::abuse::Denylist>>,
) {
    let reg = registry.clone();
    let urls = urls.clone();
    let denylist = denylist.clone();
    std::thread::spawn(move || loop {
        // 1. Merge the static list with the on-chain discovered endpoints.
        let mut all: Vec<String> = urls.iter().cloned().collect();
        // A provider discovered on-chain identifies itself by its storage KEY
        // (the AccountId), so keep url -> account so we can attribute an
        // endpoint whose /status heartbeat omits its own `address`.
        let mut chain_addr: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for (who, url) in rt.block_on(client.list_provider_endpoints()) {
            if let Some(addr) = hex_to_ss58(&who) {
                chain_addr.entry(url.clone()).or_insert(addr);
            }
            if !all.iter().any(|u| u == &url) {
                all.push(url);
            }
        }

        // 2. Poll every endpoint's /status into a Provider.
        let mut out = Vec::new();
        for u in all.iter() {
            let v = jpost(u);
            let p = match v {
                Some(v) => {
                    let addr = attribute_address(
                        v.get("address").and_then(|x| x.as_str()).unwrap_or(""),
                        u,
                        &chain_addr,
                    );
                    let latency = v
                        .get("__latency_ms")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(9999);
                    provider_from_caps(&addr, &v, u.clone(), latency)
                }
                None => {
                    // One line per endpoint (not per 5 s pass) so a configured
                    // box that is down is visible without drowning the log.
                    if warn_once(&format!("unreachable|{u}")) {
                        eprintln!(
                            "[route] endpoint {u} did not answer /status — publishing no \
                             capability or identity for it (an unreachable endpoint is not a \
                             provider)"
                        );
                    }
                    unreachable_placeholder(u.clone())
                }
            };
            out.push(p);
        }

        // 3. De-duplicate by provider address (a node listed both statically and
        //    on-chain must not be counted twice). Keep the lowest-latency entry,
        //    and drop a down-endpoint placeholder whose on-chain owner is a
        //    provider we already measure (row 239: 7 rows for 5 providers).
        dedupe_rows_owned(&mut out, &chain_addr);

        // 4. Merge capabilities delivered by providers' own pull polls (#46
        //    Phase 3 step 2). This is the ONLY way a NAT'd/CGNAT provider can
        //    enter the registry: the AP never dials it.
        apply_poll_caps(&mut out, &poll_caps);

        // 4a. Merge signed provider pushes (NAT'd providers). This is a SECOND
        //     source of health, not a replacement: a public node still also
        //     answers the 5 s poll above, so the two are cross-checked. Expired
        //     pushes are dropped here, which is what makes a silent provider
        //     stop being "serving" ~30 s later.
        {
            let now = now_secs();
            let mut pushes = push_registry.lock().unwrap();
            pushes.prune(now);
            let live: Vec<_> = pushes.live(now).into_iter().cloned().collect();
            drop(pushes);
            let refs: Vec<&gpn_agent::provider_heartbeat::PushedProvider> = live.iter().collect();
            apply_push_heartbeats(&mut out, &refs);
        }

        // 4b. Two records publishing the SAME libp2p peer id means at least one
        //     of them is republishing another node's identity — exactly the
        //     2026-10-23 box1 defect, where a provider's heartbeat read its
        //     peer id from the seed node's RPC. The suffix check cannot catch
        //     it (the id matches its own address list); only a cross-record
        //     comparison can. Warn, keyed on the pair, so it is visible in the
        //     AP log instead of silently poisoning the directory.
        warn_duplicate_peer_ids(&out);

        // 4b-bis. Row 369: one machine publishes ONE provider account. A host
        //     that runs two provider processes with different seeds (2026-12-04:
        //     `provider.env` and `finetune.env` carried different
        //     `PROVIDER_SEED`s) registers two accounts under one libp2p peer id;
        //     the directory then advertises a provider that cannot serve, and a
        //     lease sent to the phantom is cancelled before ejection (job 6606).
        //     The peer id IS the machine, so keep its freshest record and retire
        //     the rest, naming both accounts in the log.
        retire_duplicate_peer_ids(&mut out);

        // 4c. Referral attribution (data collection for the mainnet airdrop).
        //     First sighting wins, per provider address — see `apply_referrals`.
        apply_referrals(&mut out);

        // 4d. Can each provider pay its own `accept_job` fee? A box with an
        //     empty account receives leases it can never claim (2026-11-07,
        //     #6551), so the chain's answer is a routing input. Unknown stays
        //     routable.
        apply_funding(&mut out, &rt, &client);

        // 4e. Item 253: the GPU fingerprint is self-reported, so label it
        //     with what the chain knows — `verified` only when the challenge
        //     this account attested was node-verified against the live one.
        apply_gpu_fingerprints(&mut out, &rt, &client);

        // 4f. Row 309: stamp each row with the standing the outcome ledger has
        //     recorded, and count a successful `/status` as a heartbeat (which
        //     lifts an ejection to `probation` — never straight to healthy).
        apply_health(&mut out, &health, now_secs(), &denylist);

        *reg.lock().unwrap() = out;
        std::thread::sleep(Duration::from_secs(5));
    });
}

/// Warn (once per id/host pair) when two registry records claim one peer id.
/// One node = one libp2p key, so this is always a mis-publication.
fn warn_duplicate_peer_ids(providers: &[Provider]) {
    use std::collections::HashMap;
    let mut owners: HashMap<&str, Vec<&str>> = HashMap::new();
    for p in providers {
        if let Some(pid) = p.peer_id.as_deref() {
            let host = p
                .p2p_multiaddrs
                .first()
                .and_then(|m| m.split("/tcp/").next())
                .unwrap_or(&p.status_url);
            owners.entry(pid).or_default().push(host);
        }
    }
    for (pid, mut hosts) in owners {
        hosts.sort_unstable();
        hosts.dedup();
        if hosts.len() < 2 {
            continue;
        }
        let key = format!("{pid}|{}", hosts.join(","));
        if !warn_once(&key) {
            continue;
        }
        log::warn!(
            "providers: peer_id {pid} is published by {} different hosts ({}) — one node has one \
             libp2p identity, so at least one heartbeat is republishing another node's peer id \
             (check its --node-endpoint/GPN_NODE_ENDPOINT); its multiaddrs are undialable",
            hosts.len(),
            hosts.join(", ")
        );
    }
}

/// Row 369: keep exactly one registry record per libp2p peer id.
///
/// The peer id comes from the node the provider talks to, so two records with
/// the same id are two provider accounts on one machine (or one provider
/// republishing another node's identity — the case `warn_duplicate_peer_ids`
/// reports). Either way only one of them is the account that machine actually
/// signs with: publish that one, and retire the rest with a line naming both
/// accounts. Returns the number of records retired.
fn retire_duplicate_peer_ids(providers: &mut Vec<Provider>) -> usize {
    use std::collections::HashMap;
    let mut keep: HashMap<String, usize> = HashMap::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new(); // (retired, kept)
    for i in 0..providers.len() {
        let Some(pid) = providers[i].peer_id.clone() else {
            continue;
        };
        match keep.get(&pid).copied() {
            None => {
                keep.insert(pid, i);
            }
            Some(j) => {
                if fresher_record(&providers[i], &providers[j]) {
                    pairs.push((j, i));
                    keep.insert(pid, i);
                } else {
                    pairs.push((i, j));
                }
            }
        }
    }
    if pairs.is_empty() {
        return 0;
    }
    for &(retired, kept) in &pairs {
        let (r, k) = (&providers[retired], &providers[kept]);
        let key = format!(
            "dup-peer|{}|{}|{}",
            k.peer_id.as_deref().unwrap_or("-"),
            r.address,
            k.address
        );
        if warn_once(&key) {
            log::warn!(
                "providers: retiring provider {} ({}) — peer_id {} already publishes {} ({}); \
                 one machine has one provider account",
                r.address,
                r.status_url,
                k.peer_id.as_deref().unwrap_or("-"),
                k.address,
                k.status_url
            );
        }
    }
    let mut drop_idx: Vec<usize> = pairs.iter().map(|(r, _)| *r).collect();
    drop_idx.sort_unstable();
    drop_idx.dedup();
    for &i in drop_idx.iter().rev() {
        providers.remove(i);
    }
    drop_idx.len()
}

/// Is `a` the record to keep between two entries that claim one peer id?
/// Freshness decides (the poll refreshes `last_seen` every 5 s); a tie goes to
/// the signed push path, which proves the account holds the key; otherwise the
/// earlier record stays.
fn fresher_record(a: &Provider, b: &Provider) -> bool {
    match (a.last_seen, b.last_seen) {
        (Some(x), Some(y)) if x != y => x > y,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => a.source == "push" && b.source != "push",
    }
}

/// Resolve a registry entry's `address`: prefer the provider's own heartbeat
/// `address`; when it is empty (an on-chain-discovered endpoint whose `/status`
/// was started without `--address`), fall back to the provider's on-chain key so
/// the entry stays attributable (assignments / `routed_to` / client RTT hints
/// key on `address`).
fn attribute_address(
    hb_addr: &str,
    url: &str,
    chain_addr: &std::collections::HashMap<String, String>,
) -> String {
    if hb_addr.is_empty() {
        chain_addr.get(url).cloned().unwrap_or_default()
    } else {
        hb_addr.to_string()
    }
}

/// Convert a `0x`-hex AccountId32 (the form chain storage reads return, see
/// `ChainClient::list_provider_endpoints`) into the canonical ss58 string used
/// everywhere else in the agent, so an on-chain-discovered provider can be keyed
/// by address (client RTT hints, assignment store, `routed_to`).
fn hex_to_ss58(hex_addr: &str) -> Option<String> {
    use sp_core::crypto::Ss58Codec;
    let raw = hex_addr.strip_prefix("0x").unwrap_or(hex_addr);
    let bytes: [u8; 32] = hex::decode(raw).ok()?.try_into().ok()?;
    Some(sp_core::sr25519::Public::from_raw(bytes).to_ss58check())
}

/// Render an account the way every other public surface does (ss58).
///
/// `GET /jobs` mixed two encodings of one account in a single object: `provider`
/// came from the chain read (`ChainClient::get_job_state` → `0x…` hex) while
/// `lease_provider` came from the assignment store (ss58), so a caller could not
/// join a job row to `GET /providers` (ss58) — measured 2026-11-26: 214 of 256
/// rows in the `?limit=256` window carried hex, and `0x664c6e12…` /
/// `0xa077b8c2…` are the same accounts as `5ENqSp5Q…` / `5Fh75o8N…`. Empty is
/// not an address, so it never becomes one.
fn published_account(a: Option<&str>) -> Option<String> {
    let s = a?.trim();
    if s.is_empty() {
        return None;
    }
    Some(hex_to_ss58(s).unwrap_or_else(|| s.to_string()))
}

/// Row 303 (design `docs/design-provenance-watermark.md` §6.2 / §7.5): a job id
/// is *public* — it rides inside every generated artifact's provenance mark — so
/// the job→account mapping must not be readable by an anonymous caller. This is
/// the one shape `GET /job/{id}` may publish: state and price to anyone, the
/// requester only to an operator call (loopback, or a caller holding the AP
/// token). `provider` stays public: it is a business identity already listed by
/// `/providers`, not the person who asked.
fn job_public_shape(
    id: u64,
    state: &str,
    price_base: &str,
    requestor: Option<&str>,
    provider: Option<&str>,
    privileged: bool,
) -> Value {
    let mut v = json!({
        "id": id,
        "state": state,
        "price_base": price_base,
        "provider": published_account(provider),
    });
    if privileged {
        v["requestor"] = json!(published_account(requestor));
    } else {
        v["requestor"] = Value::Null;
        v["identity_redacted"] = json!(
            "the job-to-account mapping is restricted; retention and the resolution \
             process are documented at https://gpncoin.ai/abuse"
        );
    }
    v
}

/// Is this request an operator/administrator call — loopback, or bearing the
/// access point's bearer token? Used by row 303's identity redaction.
fn caller_is_privileged(
    remote: Option<std::net::SocketAddr>,
    headers: &[(String, String)],
    ap_token: &str,
) -> bool {
    if remote.map(|a| a.ip().is_loopback()).unwrap_or(false) {
        return true;
    }
    if ap_token.is_empty() {
        return false;
    }
    headers.iter().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        let v = v.trim();
        (k == "authorization" && v == format!("Bearer {ap_token}"))
            || (k == "x-api-key" && v == ap_token)
    })
}

/// The full job-type capability set a node serves *by design*. Used when a
/// provider's `/status` omits `capabilities[]` (older heartbeat): assume it is
/// equipped for everything rather than silently dropping its job types. Note
/// “one GPU, one job” is mutual exclusion (one job at a time) — never a cap on
/// how many *kinds* of job a node may serve.
fn default_capabilities() -> Vec<String> {
    [
        "LLMInference",
        "ImageGeneration",
        "VideoGeneration",
        "MLInference",
        "FineTuning",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn has_model(p: &Provider, model: &str) -> bool {
    if model.is_empty() || model == "auto" {
        !p.models.is_empty()
    } else {
        p.models
            .iter()
            .any(|m| m == model || m.split(':').next() == Some(model))
    }
}

/// Resolve/validate a requested model against the live provider registry.
///
/// Returns the concrete model to enqueue, or an error to **reject** the request.
/// Unknown models are rejected rather than routed to a can-pull provider: a job
/// for a model no provider can actually serve never completes and permanently
/// consumes a global `MaxActiveJobs` slot → eventually `TooManyActiveJobs`
/// blocks ALL job creation (2026-10-05 incident).
fn resolve_requested_model(reg: &[Provider], requested: &str) -> Result<String, String> {
    let m = requested.trim();
    if m.is_empty() || m == "auto" {
        for p in reg {
            if let Some(x) = p.models.first() {
                return Ok(x.clone());
            }
        }
        return Err("no models available from any provider".into());
    }
    if reg.iter().any(|p| has_model(p, m)) {
        Ok(m.to_string())
    } else {
        let mut have: Vec<String> = reg.iter().flat_map(|p| p.models.clone()).collect();
        have.sort();
        have.dedup();
        Err(format!("unknown model '{m}'; available: {have:?}"))
    }
}

/// `Retry-After` we hand back while the registry is still warming up.
const REGISTRY_WARMING_RETRY_AFTER: &str = "5";

/// `Retry-After` for item 272's *provider* warm-up answer: the box is up and
/// healthy but its model is still loading into VRAM (~13 s measured on
/// qwen2.5:0.5b). Short on purpose — the client should come back inside the
/// load, not give up.
const PROVIDER_WARMING_RETRY_AFTER: &str = "3";

/// Item 272: is **every** candidate a provider that says it is still warming
/// up?
///
/// This is the whole condition for answering `not ready` instead of routing:
/// one warm candidate and the request goes there and is served. A provider that
/// said nothing (`None`) is not warming, so a missing field can never turn a
/// stranger's request away.
fn all_candidates_warming(cands: &[RouteCandidate]) -> bool {
    !cands.is_empty() && cands.iter().all(|c| c.provider.warming == Some(true))
}

/// The `Retry-After` header for a warming-up registry (tiny_http wants a built
/// `Header`, and these bytes are static so the parse cannot fail).
fn retry_after_header() -> Header {
    Header::from_bytes(&b"Retry-After"[..], REGISTRY_WARMING_RETRY_AFTER.as_bytes())
        .expect("static header")
}

/// Classify a failed model resolution: `(http_status, client_message)`.
///
/// An **empty** registry does not mean "unknown model" — it means nothing has
/// been polled yet. The AP binds its listener before the first `refresh()` pass
/// completes, so for the first few seconds after a restart (plus the on-chain
/// `list_provider_endpoints` RPC) every text request used to be told
/// `unknown model 'llama3.2:1b'; available: []` with **400** — a terminal-looking
/// answer for a transient condition (measured 2026-10-22 11:36: 8.5 s and 41.8 s
/// probes succeeded either side of it). So: empty ⇒ **503** + `Retry-After`;
/// non-empty ⇒ keep the hard **400**, because rejecting a model no provider can
/// serve is what stops orphaned `Pending` jobs saturating `MaxActiveJobs`.
fn model_resolution_status(reg: &[Provider], err: &str) -> (u16, String) {
    if reg.is_empty() {
        (
            503,
            "provider registry is warming up (no providers polled yet); retry shortly".to_string(),
        )
    } else {
        (400, err.to_string())
    }
}

/// Job-relative GPN price for an image/video generation job.
///
/// The model lives in `gpn_agent::pricing` so it shares **one** anchor with the
/// token curve: GPU-seconds (measured: 30 s pipeline load + 0.73 s per
/// megapixel·step on the 4060 anchor) × the anchor card's hourly rate × margin.
/// The buyer's price is therefore GPU-independent, exactly like the token price;
/// the legacy oracle-market formula (`market_hr` = $3/hr) is still reachable via
/// `GPN_PRICING_MODEL=market`. `frames = 1` for an image.
fn image_price_gpn(
    pcfg: &PricingConfig,
    w: f64,
    h: f64,
    steps: f64,
    frames: f64,
    token_price_usd: f64,
    market_hr: f64,
    util: f64,
) -> f64 {
    pcfg.diffusion_price_gpn(w, h, steps, frames, token_price_usd, market_hr, util)
}

// ── unified routing (queue item #70) ─────────────────────────────────────────
//
// Every AI request takes the SAME steps as a chat request: find the first
// available provider that can run it, and if that one cannot *take* the work,
// try the next. Before this, text routing used `pick()` (model-aware) while
// image/video generation used `pick_gen_provider()` (capability-aware), and
// both were single-shot — a wrong, down or incapable first choice failed the
// request instead of moving on.

// What kind of work a request is lives in `gpn_agent::jobkind` (item #76): the AP,
// the submit CLI and the providers must classify a request identically, or a
// generation model gets routed to a chat box and the job sits `Running` until
// the on-chain deadline. `JobKind`, `model_kind` and `admit` are imported above.

/// Everything a request needs from a provider. `Default` = text routing with no
/// hardware floor (the `/v1/chat/completions` case).
#[derive(Clone, Debug, Default)]
struct RouteNeeds {
    /// Requested model; empty/`auto` = any model the provider has.
    model: String,
    min_gflops: u64,
    min_vram_mb: u64,
    min_ram_mb: u64,
    min_tflops: f64,
}

/// One **eligible** routing candidate. `needs_pull` means the box must download
/// the model before it can run the job. The list order is not a preference —
/// see `route_candidates`.
#[derive(Clone, Debug)]
struct RouteCandidate {
    provider: Provider,
    needs_pull: bool,
    /// True when this box was admitted to a `min_gflops > 0` route **without** an
    /// `attested-idle` measurement — i.e. as a documented last resort because no
    /// verified candidate existed. The chain still enforces `attested_gflops`
    /// at `accept_job`; this flag exists so the caller/log can say so.
    gflops_unverified: bool,
}

/// How many providers one request may try before giving up (item #70).
const MAX_ROUTE_ATTEMPTS: usize = 3;

/// How many media-channel **probes** one request may make
/// (`/v1/images/generations`, `/v1/audio/speech`).
///
/// A probe is a bounded HTTP call (`probe_channel_endpoint`, 2.5 s), so the
/// budget is on probes and not on candidates: a box with no dialable endpoint
/// costs nothing and must not consume a slot (row 286 — on 2026-11-26 10:57 PT
/// two `pull://` boxes that published no `channel_url` ate the first three
/// slots, the reachable local diffusion provider was fourth, and a caller was
/// told "image service unavailable" while it was serving the next request).
const MAX_ENDPOINT_PROBES: usize = 8;

/// **The one way any AI request finds providers** (queue item #70).
///
/// Shared by `/v1/chat/completions`, `POST /jobs` (text, image, video, ML and
/// fine-tune), `/v1/images/generations` and `POST /route/{id}`. It performs no
/// I/O and reads no globals (`note_unverified_gflops` only writes a log line),
/// so it is unit-testable and the ordering is reproducible.
///
/// Filters (a provider must clear ALL of them):
///   • `last_seen` present — the 5 s `/status` poll refreshes it, and a failed
///     poll rewrites the entry with `last_seen: None`, so this IS the health +
///     freshness test;
///   • `pulled_seen` within [`POLL_CAPS_TTL_SECS`] — delivery is the provider's
///     own pull poll (#46 Phase 3), so a box that never polls cannot be fed;
///   • advertises the capability for this [`JobKind`];
///   • model present in `models[]` (text only; a puller is still eligible);
///   • `p.gflops >= min_gflops` when a floor is requested — **and only from a
///     value this box measured on an idle GPU** (`gflops_source ==
///     "attested-idle"`). A hand-typed `--gflops`, an unattested chain record or
///     a contended sample is treated as *unknown*, never as evidence: it may not
///     exclude a capable box or admit an incapable one (item #97). When no
///     verified candidate exists at all, unknown-source boxes are appended as a
///     last resort, flagged with [`RouteCandidate::gflops_unverified`];
///   • `vram_mb`/`ram_mb` clear `min_vram_mb`/`min_ram_mb` when requested, and
///     the model's weights fit the advertised VRAM;
///   • `min_tflops` floor when requested (fail closed: unknown TFLOPS needs a
///     self-declared discrete card);
///   • free capacity (`active < capacity`) — but when *no* candidate has any,
///     busy boxes are kept as last-resort candidates so the job QUEUES instead
///     of being refused (the long-standing behaviour).
///
/// **Ordering: none.** This function only answers *who may serve this job* (the
/// capability/safety filter above). The order it returns is the registry's, and
/// it carries **no preference** — the caller must not read it as a ranking. Who
/// actually gets the job is decided first-come-first-served by [`fcfs_order`],
/// from the queue of providers whose pull poll arrived first.
///
/// # Why there is no score any more (owner rule, 2026-11-15)
///
/// This used to sort by
/// `unverified + busy_tier + active*100 + effective_latency_ms + pull_penalty_ms`.
/// The cost of that was measured live: with four eligible providers all
/// advertising `llama3.2:1b`, six concurrent requests were served **6/6 by the
/// provider running on the access point's own host**, because loopback latency
/// (~0 ms) beats every remote box (tens of ms) on every single request. No gate
/// was wrong — the *score* was: it silently turned "reachable from here" into
/// "preferred", so a co-hosted node starved the rest of the fleet and the
/// network could never show more than one working provider.
///
/// Latency, proximity/affinity, busy penalties and active-count penalties are
/// therefore **removed from the decision**, not merely de-weighted. The access
/// point filters by capability and hands out work in arrival order; whether a
/// box *can* take the job right now is the box's own call (it stops taking
/// leases when it is busy — see `gpn_agent::assign_pull::serve_gate`).
///
/// `pull_penalty_ms` and the client RTT hints are gone too: a cold puller is now
/// simply eligible or not (`needs_pull` is still reported so the caller can say
/// so), and the client's RTT is not a routing input at all.

/// The models `GET /v1/models` may publish: **only what this fleet can route
/// right now** (item #149).
///
/// The catalogue used to be the union of `models[]` over every registry row,
/// which publishes promises nobody can keep: on 2026-11-07 the first entry was
/// `deepseek-r1:14b`, offered only by two 16 GB `pull://` peers, and the local
/// 8 GB box refuses the weights
/// (`model_fits_vram`) — a client that picks `data[0]` (or a default set from it)
/// gets `503 no compatible provider online` in 0.4 ms.
///
/// So ask the router instead of the registry: a model is publishable when
/// `route_candidates` would return at least one candidate for a text job naming
/// it. That is the same single pipeline every request goes through, so the shop
/// window cannot drift from the shelf again — funding, health, delivery,
/// capability, VRAM fit and pullability are all decided in one place.
fn catalogue_models(registry: &[Provider]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for p in registry {
        for m in &p.models {
            if ids.iter().any(|seen| seen == m) {
                continue;
            }
            let needs = RouteNeeds {
                model: m.clone(),
                ..Default::default()
            };
            if !route_candidates(registry, JobKind::Text, &needs).is_empty() {
                ids.push(m.clone());
            }
        }
    }
    ids.sort();
    ids.dedup();
    gpn_agent::models::filter_public_models(ids)
}

/// Row 222: does this provider's own advertisement say it serves this kind of
/// work *with this model*?
///
/// A box that **declared a task matrix** is held to it in full — the word must be
/// advertised and a pinned model must be listed under that word. A **legacy** box
/// (capabilities + flat `models[]`, no `tasks`) keeps exactly the old freedom:
/// its capability list is already checked by `has_cap`, and the model-family
/// question is asked at the API surface where the caller named the word.
fn task_ok(p: &Provider, kind: JobKind, model: &str) -> bool {
    let Some(word) = gpn_agent::tasks::word_for_kind(kind) else {
        // No word covers this kind (ML inference) — nothing to ask the matrix.
        return true;
    };
    if !p.task_matrix.tasks_declared {
        // Legacy advertisement (capabilities + flat `models[]`): routing is
        // UNCHANGED. The capability gate above is the whole claim it made, and
        // internal callers (`pick`) pass a coarse JobKind. A model pinned to the
        // wrong word is refused at the API surface (`POST /v1/jobs`), where the
        // caller actually named the word, not by second-guessing a flat list.
        return true;
    }
    let pin = if model.is_empty() || model == "auto" {
        None
    } else {
        Some(model)
    };
    match p.task_matrix.serves(word, pin) {
        Ok(()) => true,
        Err(why) => {
            // A declared matrix is authoritative: no silent second chance.
            log::debug!("route: {} refuses {} — {}", p.status_url, word, why);
            false
        }
    }
}

fn route_candidates(
    registry: &[Provider],
    kind: JobKind,
    needs: &RouteNeeds,
) -> Vec<RouteCandidate> {
    let cap = kind.capability();
    let has_cap = |p: &Provider| p.capabilities.iter().any(|c| c.eq_ignore_ascii_case(cap));
    let deliverable = |p: &Provider| {
        p.pulled_seen
            .map(|t| t.elapsed().as_secs() <= POLL_CAPS_TTL_SECS)
            .unwrap_or(false)
    };
    let hw_ok = |p: &Provider| {
        (needs.min_vram_mb == 0 || p.vram_mb >= needs.min_vram_mb)
            && (needs.min_ram_mb == 0 || p.ram_mb >= needs.min_ram_mb)
    };
    let gpu_ok = |p: &Provider| {
        if needs.min_tflops <= 0.0 {
            return true;
        }
        if p.tflops > 0.0 {
            return p.tflops >= needs.min_tflops;
        }
        p.gpu_class == "discrete"
    };
    let has_free = |p: &Provider| p.capacity == 0 || p.active < p.capacity;

    // Item #97: is this provider's `gflops` usable evidence for a floor?
    //   Some(true)  — measured on an idle GPU and above the floor (or no floor)
    //   Some(false) — measured on an idle GPU and below the floor
    //   None        — UNVERIFIED source: treat as unknown, not as a number
    let gflops_evidence = |p: &Provider| -> Option<bool> {
        if needs.min_gflops == 0 {
            return Some(true);
        }
        let idle = p.gflops_source.eq_ignore_ascii_case("attested-idle");
        if idle {
            Some(p.gflops >= needs.min_gflops)
        } else {
            None
        }
    };
    // #205 / spec 52 (runtime `set_code` enacted 2026-11-19, chain
    // `state_getRuntimeVersion` = 52): the whole provider-owned transition chain
    // (`accept_job`, `start_job`, `submit_result`, `complete_job`) is `Pays::No`,
    // so a provider with a zero balance can claim and finish a lease. The old
    // `p.unfunded != Some(true)` exclusion here protected against exactly one
    // thing: routing work to a box that could never pay its `accept_job` fee,
    // which stranded job #6551 on box 1 (2026-11-07). That failure mode no longer
    // exists on-chain, so the gate is removed rather than left as a way to hide
    // zero-balance providers. `Provider::unfunded` is still read and reported
    // (it is a real chain fact and useful in the dashboard), just not routed on.
    let base_ok = |p: &Provider| {
        p.last_seen.is_some()
            // Row 309: a provider the outcome ledger ejected is not a candidate
            // at any price. `probation` IS routable — it is the probe lease that
            // can prove the box works again — but it is ordered last below, so
            // it only gets work when nothing healthy is left.
            && p.standing.standing != gpn_agent::provider_health::Standing::Ejected
            && deliverable(p)
            && has_cap(p)
            && task_ok(p, kind, &needs.model)
            && hw_ok(p)
            && gpu_ok(p)
            // Model gate (text/ML/fine-tune): the box must already have the
            // model or be able to pull it. Generation ignores the model name.
            && (!kind.gates_on_model()
                || has_model(p, &needs.model)
                || p.can_pull)
            && gpn_agent::models::model_fits_vram(&needs.model, p.vram_mb)
    };

    let mut eligible: Vec<(&Provider, bool)> = registry
        .iter()
        .filter(|p| base_ok(p) && gflops_evidence(p) == Some(true))
        .map(|p| (p, false))
        .collect();

    // Never let an unverified NUMBER decide a route — but never let a missing
    // one silently strand a capable box either. If no verified candidate clears
    // the floor, unknown-source boxes are appended last, explicitly flagged.
    if needs.min_gflops > 0 && eligible.is_empty() {
        for p in registry
            .iter()
            .filter(|p| base_ok(p) && gflops_evidence(p).is_none())
        {
            note_unverified_gflops(p, needs.min_gflops, true);
            eligible.push((p, true));
        }
    } else if needs.min_gflops > 0 {
        // Say it once per box: its number was not used to exclude it either.
        for p in registry
            .iter()
            .filter(|p| base_ok(p) && gflops_evidence(p).is_none())
        {
            note_unverified_gflops(p, needs.min_gflops, false);
        }
    }

    // Free capacity is a filter when anything has it; otherwise queue on the
    // least-loaded boxes rather than turning a busy fleet into a 503. This is a
    // capability/safety gate ("this box has a free slot"), NOT a ranking: every
    // survivor below carries the same weight.
    let any_free = eligible.iter().any(|(p, _)| has_free(p));
    let live: Vec<(&Provider, bool)> = eligible
        .into_iter()
        .filter(|(p, _)| !any_free || has_free(p))
        .collect();

    // No score. Verified candidates first only because an unverified GFLOPS
    // number is a documented last resort (#97) — that is an evidence tier, not a
    // preference between two measured boxes. Within a tier the order is the
    // registry's, which means nothing: `fcfs_order` decides.
    let mut suited: Vec<(bool, Provider, bool)> = Vec::with_capacity(live.len());
    for (p, unverified) in live {
        let ready = !kind.gates_on_model() || has_model(p, &needs.model);
        // A puller is not penalised: `needs_pull` is a fact for the caller, and
        // the provider itself decides whether it wants to download the model.
        let pull = kind.gates_on_model() && !ready;
        suited.push((unverified, (*p).clone(), pull));
    }
    // Row 309: verified before unverified (#97), and inside each tier healthy
    // before probation — a recovering provider must never outrank a box that is
    // known to finish work. FCFS still decides within a tier.
    suited.sort_by_key(|(unverified, p, _)| {
        (
            *unverified,
            p.standing.standing == gpn_agent::provider_health::Standing::Probation,
        )
    });
    suited
        .into_iter()
        .map(|(unverified, provider, needs_pull)| RouteCandidate {
            provider,
            needs_pull,
            gflops_unverified: unverified,
        })
        .collect()
}

/// How long a provider's place in the waiting queue survives without a fresh
/// pull poll. Longer than one long poll (25 s) so a provider that is merely
/// waiting is never dropped, and short enough that a box which stopped polling
/// (crash, network loss, operator idle) leaves the queue instead of being handed
/// work nobody will run.
const WAIT_ENTRY_TTL_SECS: u64 = 90;

/// The access point's **first-come-first-served** queue of providers that have
/// asked for work and have not been served yet (owner rule, 2026-11-15).
///
/// A provider's place is set by when its `GET /assignments` poll *arrived* —
/// that is the only ordering the access point is allowed to use any more. The
/// old RTT/latency/busy/active score is gone: it made a co-hosted provider
/// (0 ms loopback) win 6/6 concurrent requests against three healthy remote
/// boxes, so the fleet could never show more than one working provider.
///
/// Rules:
/// * a poll **adds** a provider that is not queued (back of the line) and never
///   moves one that already is — waiting does not cost your place;
/// * a provider that stops taking work (`take=0`: busy / GPU locked / operator
///   idle) is **removed** — it decided for itself that it cannot serve, and the
///   AP must not queue it;
/// * the provider served by a job goes to the **back** of the line, so a fast
///   box cannot take two jobs in a row while others are waiting;
/// * entries with no poll for [`WAIT_ENTRY_TTL_SECS`] are pruned.
#[derive(Debug, Default)]
struct WaitRing {
    /// `(provider address, when its poll arrived)`, oldest first.
    entries: Vec<(String, Instant)>,
}

impl WaitRing {
    /// Record a pull poll from `addr` (only when that poll may take work).
    fn note_poll(&mut self, addr: &str, now: Instant) {
        if addr.is_empty() {
            return;
        }
        self.prune(now);
        if self
            .entries
            .iter()
            .any(|(a, _)| a.eq_ignore_ascii_case(addr))
        {
            return; // already waiting: keep the original arrival time
        }
        self.entries.push((addr.to_string(), now));
    }

    /// Drop a provider that has told us it cannot serve right now.
    fn leave(&mut self, addr: &str) {
        self.entries.retain(|(a, _)| !a.eq_ignore_ascii_case(addr));
    }

    /// Is `addr` waiting for work right now — i.e. its poll said `take=1` and it
    /// has not since left? Read-only: never reorders the queue or marks it
    /// served. Row 450 uses this as the node's own "my GPU is free" signal.
    fn is_waiting(&mut self, addr: &str, now: Instant) -> bool {
        self.prune(now);
        self.entries
            .iter()
            .any(|(a, _)| a.eq_ignore_ascii_case(addr))
    }

    /// Forget providers that stopped polling.
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|(_, seen)| {
            now.saturating_duration_since(*seen).as_secs() <= WAIT_ENTRY_TTL_SECS
        });
    }

    /// Send `addr` to the back of the line after it was handed a job.
    fn served(&mut self, addr: &str, now: Instant) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|(a, _)| a.eq_ignore_ascii_case(addr))
        {
            let (a, _) = self.entries.remove(pos);
            self.entries.push((a, now));
        }
    }

    /// Order `candidates` the way work must be handed out: waiting providers in
    /// the order their polls arrived, then the rest (which did not wait, e.g. a
    /// provider whose poll is older than the TTL) in the order given.
    ///
    /// The first element is `None`-free: if the queue is empty or nobody in it
    /// is eligible for this job, the list is returned unchanged — the caller then
    /// falls back to any eligible provider, which is exactly what "capability
    /// only, no ranking" means.
    fn order(&mut self, candidates: Vec<RouteCandidate>, now: Instant) -> Vec<RouteCandidate> {
        self.prune(now);
        let mut waiting: Vec<RouteCandidate> = Vec::new();
        let mut rest: Vec<Option<RouteCandidate>> = candidates.into_iter().map(Some).collect();
        for (addr, _) in self.entries.clone() {
            if let Some(pos) = rest.iter().position(|c| {
                c.as_ref()
                    .map(|c| c.provider.address.eq_ignore_ascii_case(&addr))
                    .unwrap_or(false)
            }) {
                if let Some(c) = rest[pos].take() {
                    waiting.push(c);
                }
            }
        }
        waiting.extend(rest.into_iter().flatten());
        let from_queue = !waiting.is_empty();
        if let Some(first) = waiting.first() {
            // Item #97: never silent about an unverified GFLOPS measurement
            // carrying a job — this is the one tier distinction left in the
            // router, and it must be visible when it decides anything.
            if first.gflops_unverified {
                println!(
                    "[route] {} is serving on an unverified GFLOPS measurement (no attested-idle \
                     candidate cleared the floor) — last resort, item #97",
                    first.provider.address
                );
            }
            if from_queue {
                println!(
                    "[route] handing job to {} — next in line ({} provider(s) waiting)",
                    first.provider.address,
                    self.entries.len()
                );
            } else {
                println!(
                    "[route] handing job to {} — nobody was waiting (capability-only fallback, \
                     no ranking applied)",
                    first.provider.address
                );
            }
            let addr = first.provider.address.clone();
            self.served(&addr, now);
        }
        waiting
    }
}

/// The process-wide waiting queue. One per access point process: the AP is the
/// only thing that hands out work, so first-come is decided in one place.
fn wait_ring() -> &'static Mutex<WaitRing> {
    static RING: std::sync::OnceLock<Mutex<WaitRing>> = std::sync::OnceLock::new();
    RING.get_or_init(|| Mutex::new(WaitRing::default()))
}

/// One **provider account** per list: the registry holds one row per provider
/// *process* (this host runs llm + finetune + diffusion, all under one public
/// address), so the same box can appear several times. A lease is addressed to
/// the account, not the process, which means a repeated address is the same
/// provider twice: it burns one of the `MAX_ROUTE_ATTEMPTS` slots on a box that
/// has already refused, and it makes the log say "candidate #1 and #2 are the
/// same box" (2026-11-15 00:45:18: `5HVtpoz…` twice in one failover walk).
///
/// Keep the FIRST occurrence so the FCFS order (and the ready-vs-puller tier
/// order that preceded it) is untouched for everything else. An empty address
/// is not a provider and is collapsed too — a lease to it can never be
/// delivered.
fn dedupe_candidates(candidates: Vec<RouteCandidate>) -> Vec<RouteCandidate> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|c| seen.insert(c.provider.address.to_ascii_lowercase()))
        .collect()
}

/// [`WaitRing::order`] against the process-wide queue.
fn fcfs_order(candidates: Vec<RouteCandidate>) -> Vec<RouteCandidate> {
    let ordered = match wait_ring().lock() {
        Ok(mut ring) => ring.order(candidates, Instant::now()),
        // A poisoned queue must not stop the network: fall back to "any
        // eligible provider" rather than refusing the job.
        Err(_) => candidates,
    };
    // Row 309: FCFS decides *within* a standing tier, never across one. A
    // recovering (probation) box waiting longer than a healthy box must still be
    // behind it — otherwise the queue would hand the very next job back to the
    // provider that just failed three in a row. Stable partition keeps each
    // tier's FCFS order.
    use gpn_agent::provider_health::Standing;
    let recovering = |c: &RouteCandidate| c.provider.standing.standing == Standing::Probation;
    let mut tiered: Vec<RouteCandidate> =
        ordered.iter().filter(|c| !recovering(c)).cloned().collect();
    tiered.extend(ordered.into_iter().filter(recovering));
    dedupe_candidates(tiered)
}

/// Row 452: does the access point on this host answer on `:8092`?
///
/// A successful p2p dial-back proves `:30333` only — the box that logged
/// `portmap: skipped (public address configured)` advertised a `:8092` that
/// timed out. `GET /health` is the cheap unauthenticated liveness path; the
/// directory lists an AP URL only after this returned `{"status":"ok"}`.
fn probe_ap_health(host: &str) -> bool {
    let url = format!("http://{host}:8092/health");
    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    match client.get(&url).send() {
        Ok(r) if r.status().is_success() => r
            .json::<serde_json::Value>()
            .map(|j| j.get("status").and_then(|s| s.as_str()) == Some("ok"))
            .unwrap_or(false),
        _ => false,
    }
}

/// Is this caller one of the operator's own (this machine or its LAN)?
///
/// Row 450: local-first routing is for the operator's own client, not for a
/// stranger arriving at a public access point.
fn caller_is_local(ip: &std::net::IpAddr) -> bool {
    host_is_local_only(&ip.to_string())
}

/// Row 450 (owner 2026-12-30 09:44): **local-first routing**.
///
/// A request from the machine (or its LAN) arriving at this node's own access
/// point is served by THIS computer's GPU when it is free — at no GPN charge:
/// no marketplace job, no escrow, a direct `/infer` call. When the local GPU is
/// busy (a GPN job on it, idle mode on, another local workload) the request
/// takes the normal network path and is priced in GPN.
///
/// "Free" is the node's own signal, not a guess: the local provider polls with
/// `take=1` when it can serve (that puts it in the wait ring) and `take=0` when
/// it cannot (idle mode, GPU busy — `leave` removes it). So a provider that is
/// in the ring right now has said it can take this job.
///
/// Split from the process-wide ring so it is testable: `ring` is the queue to
/// read and `now` the clock.
fn local_first_in_ring(
    explicit: Option<&str>,
    caller_local: bool,
    candidates: &[RouteCandidate],
    ring: &mut WaitRing,
    now: Instant,
) -> Option<String> {
    if !caller_local {
        return None;
    }
    // An explicit PAID mode is the client asking to pay — never override it.
    match explicit.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("settle") | Some("onchain") | Some("on-chain") | Some("channel")
        | Some("offchain") | Some("off-chain") => return None,
        _ => {}
    }
    candidates
        .iter()
        .find(|c| provider_is_local(&c.provider) && ring.is_waiting(&c.provider.address, now))
        .map(|c| c.provider.address.clone())
}

/// [`local_first_in_ring`] against the process-wide wait ring.
fn local_first_choice(
    explicit: Option<&str>,
    caller_local: bool,
    candidates: &[RouteCandidate],
) -> Option<String> {
    let mut ring = wait_ring().lock().ok()?;
    local_first_in_ring(
        explicit,
        caller_local,
        candidates,
        &mut ring,
        Instant::now(),
    )
}

/// Log (once per box+floor) that a provider was admitted to / withheld from a
/// `min_gflops` route on an **unverified** number. Item #97: this decision must
/// never be silent, in either direction.
fn note_unverified_gflops(p: &Provider, min_gflops: u64, admitted: bool) {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let key = format!("{}|{}|{}", p.address, p.gflops_source, min_gflops);
    let fresh = SEEN
        .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .map(|mut s| s.insert(key))
        .unwrap_or(false);
    if !fresh {
        return;
    }
    if admitted {
        eprintln!(
            "[route] ⚠ no provider with an attested-idle GFLOPS measurement clears min_gflops={} — \
             admitting {} ({} GFLOPS, source {:?}) as a LAST RESORT. The chain still rejects \
             accept_job if its attestation is short; the router fails over to the next candidate.",
            min_gflops, p.address, p.gflops, p.gflops_source
        );
    } else {
        eprintln!(
            "[route] provider {} advertises {} GFLOPS from source {:?} (not \"attested-idle\"), so that \
             number was NOT used to filter it for min_gflops={} (verified candidate preferred). It is \
             routed to ungated jobs only until it re-attests on an idle GPU.",
            p.address, p.gflops, p.gflops_source, min_gflops
        );
    }
}

/// Outcome of walking the candidate list.
///
/// `Served` carries the whole response value plus the provider record, so this
/// enum is intentionally lopsided: it is a routing result, consumed once per
/// request, never stored in bulk.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum Failover<T> {
    /// A provider took the work and (for channel jobs) finished it.
    Served {
        value: T,
        provider: Provider,
        /// Whether the SERVING provider must pull the model first.
        needs_pull: bool,
        attempted: usize,
    },
    /// The last attempt may have been accepted — STOP. Retrying could charge
    /// the caller twice, which is worse than an honest 502.
    Ambiguous { reason: String, attempted: usize },
    /// Every candidate refused *before* doing any work (and nothing was paid).
    Exhausted { reasons: Vec<String> },
}

/// Walk `candidates` in order, stopping at the first provider that serves the
/// request (queue item #70).
///
/// `attempt` returns `Err(ChannelFail::NotAttempted)` for refusals that provably
/// moved no value (hub disabled for that provider, connect error, 4xx at accept,
/// provider-signed refund, rejection before the work started) — those log a
/// reason and move to the NEXT candidate. An `Ambiguous` failure (5xx, an
/// unverifiable 200) stops immediately: the provider may hold a pre-signed
/// settle, so a second attempt risks a double charge.
fn failover<T, F>(label: &str, candidates: &[RouteCandidate], mut attempt: F) -> Failover<T>
where
    F: FnMut(&Provider) -> Result<T, gpn_agent::hub_ap::ChannelFail>,
{
    use gpn_agent::hub_ap::ChannelFail;
    let mut reasons: Vec<String> = Vec::new();
    // A pull-only box (`status_url` `pull://…`: no inbound port at all) cannot be
    // dialled for a channel job, and the channel walk refuses it BEFORE opening a
    // socket — it costs no work, so it must not consume one of the
    // `MAX_ROUTE_ATTEMPTS` slots. Counting them did exactly that on 2026-11-15
    // 07:57:10: three pull-only Windows boxes filled all three slots (candidate
    // #4 was the healthy local provider, which advertises the requested model and
    // is dialable), the request fell back to on-chain escrow, the lease went to a
    // box whose payload store is broken (#185), and the caller hung for 4 minutes
    // to a Cancelled job. Budget bounds *work*; a structural refusal is not work.
    // The skip is logged once per box by `hub_ap` ("is pull-only"), so it is not
    // silent.
    let mut tried = 0usize;
    for cand in candidates.iter() {
        if gpn_agent::hub_ap::channel_endpoint(&cand.provider.status_url).is_none() {
            continue;
        }
        if tried >= MAX_ROUTE_ATTEMPTS {
            break;
        }
        let i = tried;
        tried += 1;
        match attempt(&cand.provider) {
            Ok(value) => {
                if i > 0 {
                    eprintln!(
                        "[route] {label}: served by candidate #{} ({}) after {} refusal(s)",
                        i + 1,
                        cand.provider.address,
                        i
                    );
                }
                return Failover::Served {
                    value,
                    provider: cand.provider.clone(),
                    needs_pull: cand.needs_pull,
                    attempted: i + 1,
                };
            }
            Err(ChannelFail::NotAttempted(why)) => {
                eprintln!(
                    "[route] {label}: candidate #{} ({}) not attempted: {why} — trying the next provider",
                    i + 1,
                    cand.provider.address
                );
                reasons.push(format!("{}: {why}", cand.provider.address));
            }
            Err(ChannelFail::Ambiguous(why)) => {
                eprintln!(
                    "[route] {label}: candidate #{} ({}) FAILED AMBIGUOUSLY: {why} — stopping (no retry, to avoid a double charge)",
                    i + 1,
                    cand.provider.address
                );
                return Failover::Ambiguous {
                    reason: why,
                    attempted: i + 1,
                };
            }
        }
    }
    // Every candidate was structurally undialable: no attempt was made and no
    // work was spent, so say exactly that instead of an empty refusal list, which
    // would read as "three providers refused" all over again.
    if reasons.is_empty()
        && candidates
            .iter()
            .all(|c| gpn_agent::hub_ap::channel_endpoint(&c.provider.status_url).is_none())
        && !candidates.is_empty()
    {
        reasons.push(format!(
            "no channel-capable provider: all {} candidate(s) are pull-only (no dialable endpoint — channel mode is dial-only; #181)",
            candidates.len()
        ));
    }
    Failover::Exhausted { reasons }
}

/// All candidates refused and nothing was paid: 503 whose body lists the reason
/// for EACH candidate, so an operator can see why nobody served the request.
fn exhaustion_json(kind: JobKind, reasons: &[String]) -> Value {
    json!({
        "error": {
            "message": format!(
                "no {} provider could take the request after {} attempt(s)",
                kind.label(),
                reasons.len()
            ),
            "type": "gpn_unavailable",
            "candidates": reasons,
        }
    })
}

/// Estimated render cost in seconds for one image request (`n` sequential
/// renders on one GPU). Shared by the sync-mode gate and the job record.
fn image_estimate_seconds(pcfg: &PricingConfig, w: u32, h: u32, steps: u32, n: u32) -> f64 {
    pcfg.diffusion_seconds(w as f64, h as f64, steps as f64, 1.0) * n.max(1) as f64
}

/// Model-aware selection. Returns `(provider, needs_pull)`.
///
/// 1. A provider that already HAS the model (or, if none was requested, any provider
///    with at least one model) — fastest + least-loaded.
/// 2. Otherwise a provider that CAN pull it (`can_pull`), which will download the model
///    on demand before running.
///
/// Tie-break (Jeremy's rule): a *puller* can beat a *ready* provider if
/// `est(puller) + pull_penalty < est(ready)` — i.e. downloading the model on a
/// fast/idle machine still finishes sooner than waiting on a slow/busy ready one.
/// Flatten an OpenAI `messages[]` array into a single prompt for the GPN job.
fn messages_to_prompt(v: &Value) -> String {
    let mut s = String::new();
    if let Some(sys) = v.get("system").and_then(|x| x.as_str()) {
        s.push_str(&format!("system: {sys}\n"));
    }
    if let Some(msgs) = v.get("messages").and_then(|x| x.as_array()) {
        for m in msgs {
            let role = m.get("role").and_then(|x| x.as_str()).unwrap_or("user");
            let content = m.get("content").and_then(|x| x.as_str()).unwrap_or("");
            s.push_str(&format!("{role}: {content}\n"));
        }
    }
    s.push_str("assistant:");
    s
}

/// Resolve the effective inference prompt for a native `POST /jobs` body.
/// Accepts `prompt` (native), `input` (ML inference), or an OpenAI-style
/// `messages[]`/`system` body. Returns `None` when the body carries no usable
/// prompt, so the caller can reject the job BEFORE creating it on-chain.
///
/// Without this gate a prompt-less body is still created on-chain (escrow
/// locked + a global `ActiveJobCount` and per-requestor slot consumed) but
/// never written to the off-chain store, so no provider can claim it — a
/// guaranteed unservable orphan until the expiry sweep, while the caller gets
/// a misleading `ok:true` (red-team finding #24).
fn resolve_job_prompt(v: &Value) -> Option<String> {
    if let Some(p) = v.get("prompt").and_then(|x| x.as_str()) {
        if !p.trim().is_empty() {
            return Some(p.to_string());
        }
    }
    if let Some(i) = v.get("input").and_then(|x| x.as_str()) {
        if !i.trim().is_empty() {
            return Some(i.to_string());
        }
    }
    let has_messages = v
        .get("messages")
        .and_then(|x| x.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    let has_system = v.get("system").and_then(|x| x.as_str()).is_some();
    if has_messages || has_system {
        return Some(messages_to_prompt(v));
    }
    None
}

// ── public fine-tuning (queue item #67) ─────────────────────────────────────
//
// A tune used to be reachable only through the legacy `gpn_api` bin: the modern
// access point could not create a `FineTuning` job at all, so a fine-tune on
// testnet could only be produced by hand. These routes give fine-tuning the same
// public shape as images: submit → `202` + a poll URL, then poll for the tuned
// model name (`tuned-<job>`) the provider registers when it finishes.

/// Hard cap on dataset size: a fine-tune is minutes of GPU on the ONLY GPU this
/// box has, and the dataset travels inside one JSON payload in the off-chain
/// store. 200 pairs is plenty for a LoRA demo and keeps the request bounded.
const MAX_FINETUNE_EXAMPLES: usize = 200;

/// Validate a public fine-tune request.
///
/// Returns `(base_model, dataset_json, lora_r, epochs)` where `dataset_json` is
/// the normalized JSON array string the provider expects. Pure, so the accept /
/// reject matrix is unit-tested without touching a chain or an HTTP socket.
fn parse_finetune_request(v: &Value) -> Result<(String, String, u32, u32), String> {
    let model = v
        .get("model")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if model.is_empty() {
        return Err(
            "missing model: send the base model to fine-tune, e.g. {\"model\": \"llama3.2:1b\"}"
                .into(),
        );
    }
    let raw = v.get("dataset").ok_or_else(|| {
        "missing dataset: send an array of {\"prompt\": ..., \"completion\": ...} pairs".to_string()
    })?;
    // Accept the array itself or a pre-encoded string (some clients serialize
    // form fields as JSON text). Both normalize to the same payload.
    let arr = match raw {
        Value::Array(a) => a.clone(),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .and_then(|x| x.as_array().cloned())
            .ok_or_else(|| {
                "dataset must be a JSON array of {\"prompt\": ..., \"completion\": ...} pairs"
                    .to_string()
            })?,
        _ => {
            return Err(
                "dataset must be a JSON array of {\"prompt\": ..., \"completion\": ...} pairs"
                    .into(),
            )
        }
    };
    if arr.is_empty() {
        return Err(
            "dataset is empty: at least one {\"prompt\", \"completion\"} pair is required".into(),
        );
    }
    if arr.len() > MAX_FINETUNE_EXAMPLES {
        return Err(format!(
            "dataset too large: {} pairs (max {MAX_FINETUNE_EXAMPLES})",
            arr.len()
        ));
    }
    let mut clean: Vec<Value> = Vec::with_capacity(arr.len());
    for (i, ex) in arr.iter().enumerate() {
        let p = ex
            .get("prompt")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        let c = ex
            .get("completion")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if p.is_empty() || c.is_empty() {
            return Err(format!(
                "dataset[{i}] needs a non-empty \"prompt\" and \"completion\""
            ));
        }
        clean.push(json!({"prompt": p, "completion": c}));
    }
    let lora_r = v
        .get("lora_r")
        .and_then(|x| x.as_u64())
        .unwrap_or(16)
        .clamp(1, 128) as u32;
    let epochs = v
        .get("epochs")
        .and_then(|x| x.as_u64())
        .unwrap_or(2)
        .clamp(1, 10) as u32;
    Ok((model, Value::Array(clean).to_string(), lora_r, epochs))
}

/// Public status for a fine-tune: the off-chain record is authoritative while the
/// job runs, the chain is authoritative for terminal states (a provider can die
/// after writing `done` but before `complete_job`, and the expiry sweep then
/// fails the job — reporting `succeeded` there would be a lie).
fn finetune_public_status(offchain: Option<&str>, chain_state: Option<&str>) -> &'static str {
    match chain_state {
        Some("Completed") => return "succeeded",
        Some("Failed") | Some("Cancelled") => return "failed",
        _ => {}
    }
    match offchain {
        Some("done") => "succeeded",
        Some("error") => "failed",
        Some("running") => "running",
        _ => match chain_state {
            Some("Accepted") | Some("Running") | Some("AwaitingVerification") => "running",
            _ => "queued",
        },
    }
}

/// Abuse & safety guardrail (item #22): moderate a job prompt at the access
/// point before any job is created/routed. Returns `Some(category)` when the
/// AP policy is to **refuse** the prompt (fail-closed hard category, enforced
/// mode); returns `None` when allowed — including in `warn` (log-only) mode,
/// where the match is logged but the request proceeds. Design:
/// `design-abuse-safety-guardrails.md`. Mode via `GPN_MODERATION`
/// (`on` default / `warn` / `off`); the classifier is a dependency-free,
/// high-precision rules baseline (a hosted classifier can replace it later).
fn moderation_block(prompt: &str) -> Option<gpn_agent::moderation::Category> {
    use gpn_agent::moderation::{mode_from_env, moderate, Mode, Verdict};
    if prompt.trim().is_empty() {
        return None;
    }
    match mode_from_env() {
        Mode::Off => None,
        Mode::Warn => {
            if let Verdict::Block { category } = moderate(prompt) {
                // Abuse signal (no content logged, privacy preserved): emit on
                // stderr like the AP's other ops logs so it is visible by default.
                eprintln!(
                    "[moderation] flagged category {} (warn-only, allowed)",
                    category.id()
                );
            }
            None
        }
        Mode::On => match moderate(prompt) {
            Verdict::Block { category } => {
                // Abuse signal only — never the prompt content (design §5).
                eprintln!(
                    "[moderation] refused a prompt in category {}",
                    category.id()
                );
                Some(category)
            }
            Verdict::Allow => None,
        },
    }
}

// `params_b_for` and `roofline_tok_per_s` live in `gpn_agent::pricing` (shared
// with the provider-earnings table and the pure-function test suite).

// ── price feed cache ────────────────────────────────────────────────────────
//
// Both the chat facade and `POST /jobs` need the on-chain GPN price (to convert
// a USD rate into GPN base units) plus, under `GPN_PRICING_MODEL=market`, the
// oracle's GPU-hour price. Fetching that per request would put a chain RPC on
// the fast chat path; instead a background refresher keeps a snapshot warm and
// request handlers read it lock-and-copy.
#[derive(Clone, Copy, Debug)]
struct FeedSnapshot {
    token_price_usd: f64,
    market_hr: f64,
    util: f64,
}

fn feed_snapshot() -> &'static Mutex<FeedSnapshot> {
    static F: OnceLock<Mutex<FeedSnapshot>> = OnceLock::new();
    F.get_or_init(|| {
        Mutex::new(FeedSnapshot {
            // Same fallbacks the request path used when `get_feed()` failed.
            token_price_usd: 0.15,
            market_hr: 3.0,
            util: 0.65,
        })
    })
}

fn feed_now() -> FeedSnapshot {
    *feed_snapshot().lock().unwrap()
}

/// Where the prices currently in force came from (item #68).
///
/// The refresher used to fall back to the compiled defaults **silently**: the
/// only way to tell whether jobs were priced off the on-chain
/// `ProfitabilityOracle::CurrentFeed` or off `$0.15 / $3.00 / 65%` was to read
/// chain state by hand. That is how the feed stayed unposted for weeks without
/// anyone noticing. Every transition is now logged once.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FeedSource {
    Unknown,
    OnChain,
    Fallback,
    /// The chain **read itself failed** (item #109). `Fallback` means "the read
    /// succeeded and carried no usable market anchor", i.e. a statement about
    /// the chain; this variant means "I could not look", which is a statement
    /// about the reader — an unreachable node, a dropped socket, or a
    /// present-but-undecodable value. Both keep the last good prices, so no
    /// price is ever corrupted, but before this the journal blamed the chain
    /// for our own blind spot.
    Unreadable(String),
}

impl FeedSource {
    /// Compare by *kind*, not by payload: a persistently unreachable node must
    /// not re-log every tick just because the error text moved.
    fn same_kind(&self, other: &FeedSource) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Turn one classified feed read into the source that is now in force, updating
/// the cached snapshot for a real feed. Pure enough to unit-test the decision
/// (item #109): a failed read can never be reported as a missing feed.
fn apply_feed_read(read: FeedRead) -> FeedSource {
    match read {
        FeedRead::Present(f) => {
            let mut g = feed_snapshot().lock().unwrap();
            if f.token_price_usd > 0.0 {
                g.token_price_usd = f.token_price_usd;
            }
            if f.avg_gpu_hour_price_usd > 0.0 {
                g.market_hr = f.avg_gpu_hour_price_usd;
            }
            if f.utilization > 0.0 {
                g.util = f.utilization.clamp(0.05, 1.0);
            }
            // A feed carrying only a token price is still a real feed for the
            // GPN conversion, but a zero market/util value means the operator
            // never posted those fields — report OnChain only when the read
            // actually carried the market anchor.
            if f.avg_gpu_hour_price_usd > 0.0 {
                FeedSource::OnChain
            } else {
                FeedSource::Fallback
            }
        }
        FeedRead::Absent => FeedSource::Fallback,
        FeedRead::Unreadable(why) => FeedSource::Unreadable(why),
    }
}

fn log_feed_source(prev: &FeedSource, now: &FeedSource, f: FeedSnapshot) {
    if prev.same_kind(now) {
        return;
    }
    match now {
        FeedSource::OnChain => eprintln!(
            "[pricing] feed source: ON-CHAIN ProfitabilityOracle::CurrentFeed \
             (token ${:.4}, market ${:.4}/gpu-hr, util {:.1}%)",
            f.token_price_usd,
            f.market_hr,
            f.util * 100.0
        ),
        FeedSource::Fallback => eprintln!(
            "[pricing] feed source: FALLBACK defaults (token ${:.4}, market ${:.4}/gpu-hr, \
             util {:.1}%) — no on-chain oracle feed; run the operator loop so prices are \
             auditable (docs/oracle-feed.md)",
            f.token_price_usd,
            f.market_hr,
            f.util * 100.0
        ),
        FeedSource::Unreadable(why) => eprintln!(
            "[pricing] feed source: UNREADABLE — the chain read failed ({}); keeping the last \
             good prices (token ${:.4}, market ${:.4}/gpu-hr, util {:.1}%). This is NOT evidence \
             that no operator has posted a feed — check the node and the endpoint",
            why,
            f.token_price_usd,
            f.market_hr,
            f.util * 100.0
        ),
        FeedSource::Unknown => {}
    }
}

/// Refresh the cached feed every `secs` seconds. A failed read keeps the last
/// good values (never zeroes a price).
///
/// The same tick surfaces any provider whose modelled earning is **below its own
/// declared `owner_cost_usd_hr`**: at the published card it is losing money, and
/// silently hiding that would just relocate the failure to the operator's exit.
fn spawn_feed_refresh(
    client: Arc<ChainClient>,
    rt: Arc<tokio::runtime::Runtime>,
    registry: Arc<Mutex<Vec<Provider>>>,
    pcfg: PricingConfig,
    secs: u64,
) {
    let mut source = FeedSource::Unknown;
    std::thread::spawn(move || loop {
        let next_source = apply_feed_read(classify_feed_read(rt.block_on(client.get_feed_read())));
        log_feed_source(&source, &next_source, feed_now());
        source = next_source;
        if pcfg.model == pricing::PricingModel::Throughput {
            let reg = registry.lock().unwrap().clone();
            for p in reg.iter().filter(|p| p.last_seen.is_some()) {
                // `gflops == 0` means the card has not attested its capability —
                // unmeasured, not slow. Only judge boxes that report real numbers.
                if p.owner_cost_usd_hr <= 0.0 || p.gflops == 0 || p.mem_bw_gbps <= 0.0 {
                    continue;
                }
                let tok_s = roofline_tok_per_s(p.gflops as f64, p.mem_bw_gbps, 1.0);
                let rate = tok_s * 3600.0 * pcfg.k_usd_per_token();
                if rate < p.owner_cost_usd_hr && warn_once(&p.address) {
                    eprintln!(
                        "[pricing] WARNING provider {} earns ${:.4}/hr ({:.1} tok/s on a 1B model at \
                         {} GFLOP/s / {} GB/s) but declares ${:.4}/hr owner cost — it is losing money",
                        p.address,
                        rate,
                        tok_s,
                        p.gflops,
                        p.mem_bw_gbps,
                        p.owner_cost_usd_hr
                    );
                }
            }
        }
        std::thread::sleep(Duration::from_secs(secs.max(5)));
    });
}

/// One warning per provider address per process (the refresher ticks every 30 s).
fn warn_once(addr: &str) -> bool {
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .unwrap()
        .insert(addr.to_string())
}

/// How long a `System::Account` funding answer is trusted.
///
/// The fact we act on — "this account has no free balance" — changes only when
/// somebody funds the account, so re-reading it every 5 s would be waste. Five
/// minutes keeps a topped-up box routable within one poll of the top-up.
const FUNDING_TTL_SECS: u64 = 300;

/// `address -> (read at, cannot pay)` for the funding gate.
fn funding_cache() -> &'static Mutex<std::collections::HashMap<String, (Instant, bool)>> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, (Instant, bool)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Item 253: how long a chain fingerprint answer is reused. The record only
/// changes on re-attestation, so minutes are plenty and keep the AP from
/// reading storage once per provider per poll.
const GPU_FINGERPRINT_TTL_SECS: u64 = 300;

/// `address -> (read at, (fingerprint hex, verified))` for #253.
fn gpu_fingerprint_cache(
) -> &'static Mutex<std::collections::HashMap<String, (Instant, (Option<String>, bool))>> {
    static CACHE: OnceLock<
        Mutex<std::collections::HashMap<String, (Instant, (Option<String>, bool))>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Ask the chain whether `addr` can pay a transaction fee.
///
/// `Some(true)` = the account has **no free balance** and therefore cannot pay
/// the fee for its own `accept_job`. `Some(false)` = it has funds. `None` =
/// the read failed, i.e. **unknown** — the caller must not turn that into a
/// verdict (the #141/#144 three-state rule: a failed read never caches, never
/// excludes, and never gets reported as a fact).
fn account_cannot_pay(
    rt: &Arc<tokio::runtime::Runtime>,
    client: &Arc<ChainClient>,
    addr: &str,
) -> Option<bool> {
    match rt.block_on(client.get_account_info_result(addr)) {
        Ok(info) => Some(info.balance <= 0.0),
        Err(e) => {
            if warn_once(&format!("funding-unknown|{addr}")) {
                eprintln!(
                    "[route] could not read {}'s account funding ({e}) — leaving it routable ",
                    gpn_agent::provider_heartbeat::abbreviated(addr)
                );
                eprintln!("        (an unreadable account is UNKNOWN, not unfunded)");
            }
            None
        }
    }
}

/// Stamp [`Provider::unfunded`] from the chain.
///
/// Live 2026-11-07: box1's `5Hgbpi…` was advertised with 5 capabilities, 16303 MB
/// VRAM and `healthy: true` while its account sat at **0.0000 GPN / nonce 0**, so
/// it could never send its `accept_job`; job #6551 was leased to it and could
/// only ever end in a janitor cancel. A provider that cannot pay a fee is not a
/// routing candidate — but only the *chain* can say so, so this reads it and
/// says nothing when it cannot.
fn apply_funding(
    out: &mut [Provider],
    rt: &Arc<tokio::runtime::Runtime>,
    client: &Arc<ChainClient>,
) {
    for p in out.iter_mut() {
        if p.address.is_empty() {
            continue;
        }
        let cached = {
            let c = funding_cache().lock().unwrap();
            c.get(&p.address)
                .filter(|(at, _)| at.elapsed().as_secs() <= FUNDING_TTL_SECS)
                .map(|(_, v)| *v)
        };
        let cannot_pay = match cached {
            Some(v) => v,
            None => match account_cannot_pay(rt, client, &p.address) {
                Some(v) => {
                    let mut c = funding_cache().lock().unwrap();
                    // Bounded: this map is keyed by provider address and only
                    // ever holds currently-advertised boxes plus history; trim
                    // stale entries rather than growing without limit.
                    if c.len() > 512 {
                        c.retain(|_, (at, _)| at.elapsed().as_secs() <= FUNDING_TTL_SECS);
                    }
                    c.insert(p.address.clone(), (Instant::now(), v));
                    v
                }
                None => continue,
            },
        };
        if cannot_pay && p.unfunded != Some(true) && warn_once(&format!("unfunded|{}", p.address)) {
            eprintln!(
                "[route] provider {} has no free balance on chain — it cannot pay the fee for \
                 accept_job, so no lease will be handed to it until it is funded",
                gpn_agent::provider_heartbeat::abbreviated(&p.address)
            );
        }
        p.unfunded = Some(cannot_pay);
    }
}

/// Item 253: label each provider's GPU fingerprint with what the chain knows.
///
/// A fingerprint (`gpu_info_hash`) is self-reported when the machine
/// registers, so publishing it bare lets the site present a claim as measured
/// fact. The on-chain truth is `ChallengeVerified[who] == AttestationChallenge`:
/// only then is the fingerprint `verified`. No attestation record ⇒ no hash and
/// `verified: false`; an unreadable chain ⇒ leave it unknown (hash `None`,
/// `verified: false`) rather than inventing either answer.
fn apply_gpu_fingerprints(
    out: &mut [Provider],
    rt: &Arc<tokio::runtime::Runtime>,
    client: &Arc<ChainClient>,
) {
    for p in out.iter_mut() {
        if p.address.is_empty() {
            continue;
        }
        let cached = {
            let c = gpu_fingerprint_cache().lock().unwrap();
            c.get(&p.address)
                .filter(|(at, _)| at.elapsed().as_secs() <= GPU_FINGERPRINT_TTL_SECS)
                .map(|(_, v)| v.clone())
        };
        let answer = match cached {
            Some(v) => Some(v),
            None => match rt.block_on(client.get_gpu_fingerprint(&p.address)) {
                Ok(Some((hash, verified))) => {
                    let v = (Some(hex::encode(hash)), verified);
                    let mut c = gpu_fingerprint_cache().lock().unwrap();
                    if c.len() > 512 {
                        c.retain(|_, (at, _)| at.elapsed().as_secs() <= GPU_FINGERPRINT_TTL_SECS);
                    }
                    c.insert(p.address.clone(), (Instant::now(), v.clone()));
                    Some(v)
                }
                Ok(None) => Some((None, false)),
                Err(e) => {
                    if warn_once(&format!("gpu-fingerprint-unknown|{}", p.address)) {
                        eprintln!(
                            "[directory] could not read {}'s GPU attestation ({e}) — the \
                             fingerprint stays unlabelled (unknown), not unverified",
                            gpn_agent::provider_heartbeat::abbreviated(&p.address)
                        );
                    }
                    None
                }
            },
        };
        if let Some((hash, verified)) = answer {
            p.gpu_info_hash = hash;
            p.gpu_verified = verified;
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Row 309: stamp every registry row with its recorded routing standing.
///
/// A row that answered this poll is a heartbeat for the ledger — the only thing
/// that may lift an ejection, and only to `probation`. The distinction matters:
/// box 2 on 2026-11-28 answered `/status` `healthy: true` while every job it
/// accepted died in `llama-server`, so "alive" and "works" are separate facts
/// and only the second one returns a provider to `healthy`.
fn apply_health(
    out: &mut [Provider],
    health: &gpn_agent::provider_health::SharedLedger,
    now: u64,
    denylist: &Arc<Mutex<gpn_agent::abuse::Denylist>>,
) {
    let mut ledger = health.lock().unwrap();
    for p in out.iter_mut() {
        if p.address.is_empty() {
            continue;
        }
        if p.reachable && p.last_seen.is_some() {
            ledger.record_heartbeat(&p.address, now);
        }
        p.standing = ledger.detail(&p.address);
        // Row 310: an operator "out of service" mark. The ledger's automatic
        // ejection is outcome-based and lifts on a heartbeat-to-probation, which
        // is right for a flaky box and wrong for one the operator has taken out
        // of service by hand (box 2's ollama crash loop, 2026-11-28: it answers
        // `/status` happily while every job dies in `llama-server`). A banned
        // address is never a routing candidate, and the reason says who decided.
        // Only `POST /admin/ban {action:"unban"}` clears it — the box cannot.
        if banned_out_of_service(denylist, &p.address) {
            let prior = p.standing.clone();
            p.standing = gpn_agent::provider_health::Detail {
                standing: gpn_agent::provider_health::Standing::Ejected,
                reason: "operator: out of service (denylist)".to_string(),
                ..prior
            };
        }
    }
}

/// Is this provider address on the operator denylist (as a provider or as an
/// account)? Canonicalised inside `Denylist`, so either form matches.
fn banned_out_of_service(denylist: &Arc<Mutex<gpn_agent::abuse::Denylist>>, address: &str) -> bool {
    if address.is_empty() {
        return false;
    }
    let d = denylist.lock().unwrap();
    d.is_provider_banned(address) || d.is_account_banned(address)
}

/// Job ids already counted against a provider, so the two observers of the same
/// failure (the provider's own `POST /result/{id}` error and the janitor seeing
/// the job reach `Failed`) count it **once**.
fn attributed_failures() -> &'static Mutex<std::collections::HashSet<u64>> {
    static S: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Who did the AP lease `job_id` to? `None` when the AP has no record — an
/// orphan adopted from the chain is not evidence against any box.
fn leased_provider(assign_store: &str, job_id: u64) -> Option<String> {
    lease_providers(assign_store).get(&job_id).cloned()
}

/// Row 309: record one terminal failure against the provider the AP handed the
/// job to, and announce an ejection **once**, naming the provider.
fn attribute_provider_failure(
    health: &gpn_agent::provider_health::SharedLedger,
    assign_store: &str,
    job_id: u64,
) -> Option<String> {
    {
        let mut seen = attributed_failures().lock().unwrap();
        if seen.len() > 8192 {
            seen.clear(); // bounded memory; a lost dedupe only risks one recount
        }
        if !seen.insert(job_id) {
            return None;
        }
    }
    let addr = leased_provider(assign_store, job_id)?;
    let ejected = {
        let mut ledger = health.lock().unwrap();
        ledger.record_failure(&addr, now_secs())
    };
    if let Some(reason) = &ejected {
        eprintln!(
            "[health] provider {} EJECTED from routing: {} — jobs will not be leased to it \
             until it answers a heartbeat and completes a probe job",
            gpn_agent::provider_heartbeat::abbreviated(&addr),
            reason
        );
    }
    ejected
}

/// Row 309: record a job this provider finished. This is the proof that returns
/// a `probation` provider to `healthy`.
fn attribute_provider_success(
    health: &gpn_agent::provider_health::SharedLedger,
    assign_store: &str,
    job_id: u64,
) {
    let Some(addr) = leased_provider(assign_store, job_id) else {
        return;
    };
    let mut ledger = health.lock().unwrap();
    let was = ledger.detail(&addr).standing;
    ledger.record_success(&addr, now_secs());
    if was != gpn_agent::provider_health::Standing::Healthy {
        eprintln!(
            "[health] provider {} returned to routing after a successful job (was {})",
            gpn_agent::provider_heartbeat::abbreviated(&addr),
            was.as_str()
        );
    }
}

/// Build the dial target for a `network.json` `bootstrap_seeds` entry.
///
/// The DNS name is preferred (it survives an IP change); the `/ip4/` form is
/// only a fallback. Returns `None` when the entry has no usable host or peer id.
fn bootstrap_seed_multiaddr(seed: &gpn_agent::network_registry::BootstrapSeed) -> Option<String> {
    let pid = seed.peer_id.trim();
    if pid.is_empty() {
        return None;
    }
    if !seed.dns4.trim().is_empty() {
        return Some(format!(
            "/dns4/{}/tcp/{}/p2p/{}",
            seed.dns4.trim(),
            seed.port,
            pid
        ));
    }
    if !seed.ip4.trim().is_empty() {
        return Some(format!(
            "/ip4/{}/tcp/{}/p2p/{}",
            seed.ip4.trim(),
            seed.port,
            pid
        ));
    }
    None
}

/// `POST /join` — a home-page job application.
///
/// Store first, deliver second: the JSONL ledger line is written before the
/// Discord webhook is attempted, and a delivery failure is logged but never
/// fails the request (the applicant must not be told to resend because Discord
/// hiccuped). The webhook URL never appears in a response or a log line.
fn join_submission(body: &str, ip: &str) -> Value {
    let ledger = gpn_agent::join::ledger_path();
    let hook = gpn_agent::join::webhook();
    join_submission_with(body, ip, &ledger, hook.as_deref())
}

/// [`join_submission`] with the ledger path and webhook injected (tests).
fn join_submission_with(
    body: &str,
    ip: &str,
    ledger: &std::path::Path,
    hook: Option<&str>,
) -> Value {
    use gpn_agent::join;
    if body.len() > join::MAX_BODY {
        return json!({ "_status": 413, "ok": false, "error": "That submission is too large." });
    }
    let v: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return json!({ "_status": 400, "ok": false, "error": "Expected valid JSON." }),
    };
    // Honeypot: pretend it worked, store nothing.
    if join::is_honeypot(&v) {
        return json!({ "ok": true, "stored": false, "reference": "ignored" });
    }
    if !join::rate_limit_ok(ip) {
        return json!({
            "_status": 429, "ok": false,
            "error": "Too many applications from this address. Try again in an hour."
        });
    }
    let app = match join::validate(&v) {
        Ok(a) => a,
        Err(e) => return json!({ "_status": 400, "ok": false, "error": e }),
    };

    let now = now_secs();
    let record = json!({
        "id": join::new_id(),
        "received_at": join::iso8601(now),
        "received_at_unix": now,
        "name": app.name,
        "email": app.email,
        "role": app.role,
        "message": app.message,
        "source": "gpncoin.ai/join",
        "ip": ip,
    });
    let path = ledger;
    let id = record
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("-")
        .to_string();
    if let Err(e) = join::append(path, &record) {
        eprintln!("[join] could not store {id}: {e}");
        return json!({
            "_status": 500, "ok": false, "stored": false,
            "error": "We couldn't save that just now. Please try again in a minute."
        });
    }

    // Delivery is best-effort and strictly after the durable write.
    let mut delivered = false;
    match hook {
        None => eprintln!("[join] stored {id} but no webhook is configured"),
        Some(url) => {
            let payload = join::discord_payload(&record, &app);
            match join::deliver(url, &payload) {
                Ok(status) => {
                    delivered = true;
                    println!("[join] stored {id} and delivered (http {status})");
                }
                Err(e) => eprintln!("[join] stored but not delivered: {e}"),
            }
        }
    }
    json!({ "ok": true, "stored": true, "delivered": delivered, "reference": id })
}

/// Public rate card served at `GET /pricing`. Derived from the immutable config
/// plus the cached GPN price; contains no secrets and no per-provider identity.
fn pricing_public_json(pcfg: &PricingConfig, f: FeedSnapshot) -> Value {
    let owner_cost = std::env::var("GPN_OWNER_COST_USD_HR")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.05);
    let rows: Vec<Value> = pcfg
        .earnings_table(owner_cost, 1.0)
        .into_iter()
        .map(|r| {
            json!({
                "gpu": r.name,
                "fp32_gflops": r.gflops,
                "mem_bw_gbps": r.mem_bw_gbps,
                "tok_s_1b": (r.tok_s * 10.0).round() / 10.0,
                "usd_per_hour": (r.usd_hr * 10_000.0).round() / 10_000.0,
                "below_owner_cost": r.below_owner_cost
            })
        })
        .collect();
    let out_tok = pcfg.price_out(f.market_hr, pcfg.anchor_tok_s(), f.util);
    let in_tok = out_tok * pcfg.input_rate_frac;
    let mut out = json!({
        "pricing_model": pcfg.model.as_str(),
        "currency": "USD",
        "buyer_price_is_gpu_independent": true,
        "anchor": {
            "description": "4060-class reference card, 1B model, decode is memory-bound",
            "fp32_gflops": pricing::ANCHOR_GFLOPS,
            "mem_bw_gbps": pricing::ANCHOR_MEM_BW_GBPS,
            "params_b": pricing::ANCHOR_PARAMS_B,
            "tok_s": (pcfg.anchor_tok_s() * 10.0).round() / 10.0,
            "usd_per_hour": pcfg.anchor_rate_usd_hr
        },
        "k_usd_per_token": pcfg.k_usd_per_token(),
        "margin_bps": pcfg.margin_bps,
        "input_rate_fraction": pcfg.input_rate_frac,
        "price_per_token": {
            "input": in_tok,
            "output": out_tok
        },
        "price_per_million_tokens": {
            "input": (in_tok * 1e6 * 10_000.0).round() / 10_000.0,
            "output": (out_tok * 1e6 * 10_000.0).round() / 10_000.0
        },
        "provider_earnings_usd_per_hour": rows,
        "owner_cost_usd_per_hour": owner_cost,
        "gpn_price_usd": f.token_price_usd,
        "gpn_per_million_output_tokens":
            (out_tok * 1e6 / f.token_price_usd.max(1e-9) * 100.0).round() / 100.0,
        "note": "Faster GPUs do not raise the buyer's price; they raise the provider's hourly earning. \
                 Provider earnings are pre-margin and before the 5% marketplace fee."
    });
    // ── image / video pricing (same anchor, different work unit) ───────────
    // Diffusion is priced on GPU-seconds (pixels × steps), derived from the same
    // 4060 anchor as the token curve: `secs/3600 × anchor_rate × (1+margin)`.
    // The buyer's price is GPU-independent; a faster card renders in fewer
    // seconds, so it earns the same per image but more per hour.
    let img_jobs: Vec<Value> = [(512u32, 512u32, 8u32), (1024, 1024, 20)]
        .iter()
        .map(|(w, h, steps)| {
            let secs = pcfg.diffusion_seconds(*w as f64, *h as f64, *steps as f64, 1.0);
            let usd = pcfg.diffusion_price_usd(
                *w as f64,
                *h as f64,
                *steps as f64,
                1.0,
                f.market_hr,
                f.util,
            );
            json!({
                "job": format!("{w}x{h}@{steps}steps"),
                "width": w,
                "height": h,
                "steps": steps,
                "estimated_seconds_on_anchor": (secs * 100.0).round() / 100.0,
                "price_usd": (usd * 1e6).round() / 1e6,
                "price_gpn": (usd / f.token_price_usd.max(1e-9) * 1e6).round() / 1e6
            })
        })
        .collect();
    let img_providers: Vec<Value> = pcfg
        .earnings_table(owner_cost, 1.0)
        .into_iter()
        .map(|r| {
            let secs = pcfg.diffusion_provider_seconds(512.0, 512.0, 8.0, 1.0, r.usd_hr);
            json!({
                "gpu": r.name,
                "usd_per_hour": (r.usd_hr * 10_000.0).round() / 10_000.0,
                "seconds_per_512x512_8step": (secs * 10.0).round() / 10.0,
                "images_per_hour": if secs > 0.0 { (3600.0 / secs * 10.0).round() / 10.0 } else { 0.0 },
                "usd_per_image_512x512_8step":
                    (pcfg.diffusion_provider_earn_usd(512.0, 512.0, 8.0, 1.0, r.usd_hr) * 1e6).round() / 1e6
            })
        })
        .collect();
    out["image_pricing"] = json!({
        "unit": "gpu_seconds",
        "buyer_price_is_gpu_independent": true,
        "formula": "seconds = base + (MPx x steps x frames) x sec_per_mpx_step ; usd = seconds/3600 x anchor_usd_per_hour x (1+margin)",
        "calibration": {
            "measured_on": "RTX 4060 8GB (the anchor card), sd-turbo via gpn_diffuse.py, one process per render",
            "base_seconds": pricing::DIFF_BASE_SECS,
            "sec_per_megapixel_step": pricing::DIFF_SEC_PER_MPX_STEP,
            "measured": [
                {"job": "512x512@8", "seconds": 28.88},
                {"job": "512x512@20", "seconds": 36.54},
                {"job": "768x768@12", "seconds": 35.68},
                {"job": "1024x1024@20", "seconds": 44.72}
            ]
        },
        "reference_jobs": img_jobs,
        "provider_earnings_512x512_8step": img_providers,
        "note": "Same image is the same price whichever card renders it. Provider GPU-seconds and images/hour come from the card's curve rate, not from a per-GPU price."
    });
    out["video_pricing"] = json!({
        "status": "blocked",
        "reason": "LTX-Video's T5-XXL text encoder does not fit an 8 GB card; no video job has completed on this fleet.",
        "base_seconds": pricing::DIFF_VIDEO_BASE_SECS,
        "sec_per_megapixel_step": pricing::DIFF_SEC_PER_MPX_STEP * pricing::DIFF_VIDEO_COMPUTE_FACTOR,
        "estimated_seconds_256x256_16f_30steps":
            (pcfg.diffusion_seconds(256.0, 256.0, 30.0, 16.0) * 10.0).round() / 10.0,
        "price_if_requested_usd":
            (pcfg.diffusion_price_usd(256.0, 256.0, 30.0, 16.0, f.market_hr, f.util) * 1e6).round() / 1e6,
        "note": "Priced if requested, but labelled blocked — the constants are estimates, not measurements."
    });
    if pcfg.model == pricing::PricingModel::Market {
        out["market"] = json!({
            "avg_gpu_hour_price_usd": f.market_hr,
            "utilization": f.util,
            "rental_fraction": pcfg.rental_frac,
            "legacy_price_per_million_output":
                pcfg.legacy_price_per_token_out(f.market_hr, pcfg.anchor_tok_s(), f.util) * 1e6
        });
    }
    out
}

/// Legacy single-shot selector. Thin wrapper over [`route_candidates`] so the
/// chat, generation and native-job paths all share ONE filter rule (queue item
/// #70). Returns `(provider, needs_pull)` for the first **eligible** candidate.
///
/// It deliberately has **no ordering of its own** (the 2026-11-15 rule): the
/// `_pull_penalty_ms` / `_rtt` parameters stay in the signature only so the
/// historical call sites and tests keep compiling, and are ignored. Real
/// selection is first-come-first-served via [`fcfs_order`]; `pick` is a helper
/// for tests and diagnostics that only ask "is anyone eligible?".
#[allow(dead_code)]
fn pick(
    registry: &[Provider],
    min_gflops: u64,
    min_vram_mb: u64,
    min_ram_mb: u64,
    min_tflops: f64,
    model: &str,
    _pull_penalty_ms: u64,
    _rtt: &RttOverrides,
) -> Option<(Provider, bool)> {
    let needs = RouteNeeds {
        model: model.to_string(),
        min_gflops,
        min_vram_mb,
        min_ram_mb,
        min_tflops,
    };
    route_candidates(registry, JobKind::Text, &needs)
        .into_iter()
        .next()
        .map(|c| (c.provider, c.needs_pull))
}

/// One provider an image request may be rendered on, in routing order (item
/// #70): the first that accepts the render serves it, and a provider that
/// refuses before doing any work is skipped for the next one.
#[derive(Clone, Debug)]
struct ImageRoute {
    provider_addr: String,
    status_url: String,
    /// Diffusion channel endpoint (port 8095 by default); `None` = derive as
    /// `status_url + 1` (the LLM provider's own convention).
    channel_endpoint: Option<String>,
}

/// Everything a background render needs. Cloned into the worker thread so the
/// HTTP handler returns immediately.
#[derive(Clone)]
struct ImageCtx {
    hub: Arc<gpn_agent::hub_ap::HubCtx>,
    rt: Arc<tokio::runtime::Runtime>,
    client: Arc<ChainClient>,
    /// Ordered candidates (max [`MAX_ROUTE_ATTEMPTS`] are tried).
    routes: Vec<ImageRoute>,
    /// The caller's IP, recorded with the job id (row 423, owner 2026-12-14).
    requestor_ip: Option<String>,
    /// Row 452 (c): the provider address chosen by local-first — this node's
    /// own free GPU, served unbilled through its loopback `/local/job`.
    local_first: Option<String>,
}

/// Resolve the diffusion channel endpoint for a provider.
///
/// Precedence: an explicit `GPN_IMAGE_CHANNEL_URL` (whole endpoint), then
/// `<host of status_url>:<GPN_IMAGE_CHANNEL_PORT>` (default 8095), then `None`
/// (meaning "derive `status_url + 1`", which is right when LLM and diffusion
/// share a process — not the case here).
/// Does this host name an address only reachable from *this* machine (or this
/// LAN), i.e. something no other box could dial back?
///
/// Row 270: a provider publishes `127.0.0.1` because its own process listens
/// there. Read from a different machine that URL means *the reader's* loopback,
/// which is why the AP POSTed a remote provider's job to its own diffusion
/// provider and got `409 assignment names a different provider`.
fn host_is_local_only(host: &str) -> bool {
    let host = host.trim_start_matches('[');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_private()
                || v4.is_link_local()
                || v4.octets()[0] == 0
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                // fc00::/7 unique-local
                || (seg[0] & 0xfe00) == 0xfc00
                // fe80::/10 link-local
                || (seg[0] & 0xffc0) == 0xfe80
        }
        Err(_) => false,
    }
}

/// Is this provider's own process on *this* machine (so a loopback endpoint it
/// published means the same listener for both of us)?
///
/// Same idea as `dialcheck`'s `same-egress` skip: two boxes behind one NAT
/// cannot tell each other apart, so locality is decided from what the provider
/// itself reported — a loopback/private `/status` URL or p2p multiaddr.
fn provider_is_local(p: &Provider) -> bool {
    // This host's own public address: two boxes behind one NAT are the same
    // egress, which is exactly what `dialcheck` skips as `same-egress`.
    static EGRESS: OnceLock<Option<String>> = OnceLock::new();
    let egress = EGRESS.get_or_init(ap_public_ipv4);
    known_hosts(p).iter().any(|h| {
        host_is_local_only(h)
            || egress
                .as_deref()
                .map(|e| e.eq_ignore_ascii_case(h))
                .unwrap_or(false)
    })
}

fn image_channel_endpoint(status_url: &str) -> Option<String> {
    if let Ok(u) = std::env::var("GPN_IMAGE_CHANNEL_URL") {
        if !u.trim().is_empty() {
            return Some(u);
        }
    }
    if std::env::var("GPN_IMAGE_CHANNEL_DERIVE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return None;
    }
    let port: u16 = std::env::var("GPN_IMAGE_CHANNEL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8095);
    let u = status_url.trim_end_matches('/');
    let u = u.strip_suffix("/status").unwrap_or(u);
    let (scheme, rest) = u.split_once("://")?;
    let hostport = rest.split('/').next()?;
    let (host, _) = hostport.rsplit_once(':')?;
    Some(format!("{scheme}://{host}:{port}/channel/job"))
}

/// The render endpoint for one candidate.
///
/// Precedence: the URL its own process **published with its poll**
/// (`channel_url`, row 263) — the only source that works for a `pull://` box,
/// which has no `status_url` to derive anything from — then the `status_url`
/// derivation above. Both are probed before a request is accepted, so a stale
/// or unreachable published value costs one failed probe, never a dead render.
/// Probe candidates' media endpoints and keep the ones that answer.
///
/// Returns `(routes, skipped)` where each skip is `(address, endpoint)`, the
/// endpoint being `None` when nothing dialable could be derived at all. Order
/// is preserved, so a caller can report candidates in the order it tried them.
///
/// Only a real probe counts against [`MAX_ENDPOINT_PROBES`]; a structural skip
/// (a `pull://` box with no published `channel_url`) is free. That is the same
/// rule `failover` applies to pull-only boxes — budget bounds *work*, and a
/// candidate that cannot be dialled is not work.
fn probe_media_routes<F>(
    candidates: &[RouteCandidate],
    mut probe: F,
) -> (Vec<ImageRoute>, Vec<(String, Option<String>)>)
where
    F: FnMut(&str) -> bool,
{
    let mut routes: Vec<ImageRoute> = Vec::new();
    let mut skipped: Vec<(String, Option<String>)> = Vec::new();
    let mut probes = 0usize;
    for cand in candidates {
        if routes.len() >= MAX_ROUTE_ATTEMPTS || probes >= MAX_ENDPOINT_PROBES {
            break;
        }
        let endpoint = image_endpoint_for(&cand.provider);
        let Some(endpoint) = endpoint else {
            skipped.push((cand.provider.address.clone(), None));
            continue;
        };
        probes += 1;
        if probe(&endpoint) {
            routes.push(ImageRoute {
                provider_addr: cand.provider.address.clone(),
                status_url: cand.provider.status_url.clone(),
                channel_endpoint: Some(endpoint),
            });
        } else {
            skipped.push((cand.provider.address.clone(), Some(endpoint)));
        }
    }
    (routes, skipped)
}

fn image_endpoint_for(p: &Provider) -> Option<String> {
    if let Some(published) = p.channel_url.as_deref() {
        let local_only = url_host(published)
            .map(|h| host_is_local_only(&h))
            .unwrap_or(false);
        if local_only && !provider_is_local(p) {
            // Row 270: this value names *our* loopback, not theirs. Skip the
            // URL but not the provider — a derivation from its status_url may
            // still be dialable.
            eprintln!(
                "[images] provider {} published a loopback/private channel_url {published} but is \
                 not on this host (same-egress check) — ignoring that URL",
                p.address
            );
        } else {
            return Some(published.to_string());
        }
    }
    image_channel_endpoint(&p.status_url)
}

/// Fetch one finished artifact from the provider and store it locally.
///
/// Everything is verified: the sha256 the provider signed into its result must
/// match the bytes, and the bytes must start with the PNG signature. A provider
/// that answers with garbage therefore fails the job instead of getting a
/// corrupt "image" published under a public URL.
fn fetch_and_store_artifact(
    route: &ImageRoute,
    rec_id: &str,
    index: u32,
    channel_id: u64,
    job_id: u64,
    meta: &Value,
) -> Result<ImageArtifact, String> {
    let endpoint = route
        .channel_endpoint
        .clone()
        .or_else(|| image_channel_endpoint(&route.status_url))
        .ok_or_else(|| "no channel endpoint for the artifact".to_string())?;
    let base = endpoint
        .strip_suffix("/channel/job")
        .ok_or_else(|| "channel endpoint is not a /channel/job URL".to_string())?;
    let token = gpn_agent::image_channel::artifact_token(channel_id, job_id);
    let url = format!("{base}/channel/artifact/{job_id}?t={token}");
    let resp = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("http client: {e}"))?
        .get(&url)
        .send()
        .map_err(|e| format!("artifact fetch failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("artifact fetch -> HTTP {}", resp.status().as_u16()));
    }
    const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
    let bytes = resp
        .bytes()
        .map_err(|e| format!("artifact body: {e}"))?
        .to_vec();
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("artifact size {} is out of bounds", bytes.len()));
    }
    if !image_jobs::is_png(&bytes) {
        return Err("provider returned bytes that are not a PNG".to_string());
    }
    let want = meta
        .get("sha256")
        .and_then(|x| x.as_str())
        .unwrap_or_default();
    let got = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(&bytes);
        hex::encode(h.finalize())
    };
    if !want.is_empty() && !want.eq_ignore_ascii_case(&got) {
        return Err(format!(
            "artifact sha256 mismatch: provider said {want}, bytes hash to {got}"
        ));
    }
    image_jobs::put_artifact(rec_id, index, &bytes).map_err(|e| format!("store artifact: {e}"))?;
    Ok(ImageArtifact {
        index,
        media_type: meta
            .get("media_type")
            .and_then(|x| x.as_str())
            .unwrap_or("image/png")
            .to_string(),
        sha256: got,
        bytes: bytes.len() as u64,
        width: meta.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        height: meta.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
    })
}

/// Why an image record did not produce bytes.
///
/// The distinction is what the caller is told: `Unavailable` means the render
/// service could not be reached or had no capacity — a **503 with a retry
/// hint**, not a phantom "failed render".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageFailure {
    /// Nothing is wrong with the request; the service is down/busy. No charge.
    Unavailable,
    /// The request itself could not be rendered (refused, bad artifact, ...).
    Failed,
    /// Served: the artifact was produced, verified and stored. (Speech uses
    /// this so the caller can log a success without re-reading the record.)
    Served,
}

/// Run one image record to completion over the hub channel.
///
/// There is deliberately **no on-chain fallback**. Images used to fall back to
/// a loopback `POST /jobs` on the same access point, which (a) ignored the
/// `ok`/`error` of that response — so a 503 "no compatible provider" surfaced
/// as `"on-chain render did not produce an artifact (status: )"`, a phantom
/// failure that looked like a broken render — and (b) could never help: the
/// on-chain job is claimed by the *same* diffusion provider, on the *same*
/// single GPU, so a channel failure caused by staleness or capacity was
/// guaranteed to fail there too, after up to 420 s of blocking wait. The
/// honest answer is a 503 that says the image service is unavailable.
/// Row 452 (c): the provider's loopback-only unbilled endpoint lives beside
/// its channel endpoint (`…/channel/job` → `…/local/job`).
fn local_job_url(channel_endpoint: Option<&str>) -> Option<String> {
    let base = channel_endpoint?.strip_suffix("/channel/job")?;
    Some(format!("{base}/local/job"))
}

/// Row 452 (c): local-first fine-tune ids live far above any on-chain job id,
/// so `GET /v1/finetunes/<id>` can tell a local (unbilled, no chain job from
/// this AP) tune from a network one without a chain RPC.
const LOCAL_FINETUNE_ID_BASE: u64 = 1_000_000_000_000;

/// Where the local fine-tune provider's loopback endpoint is (row 452 c).
/// Precedence: `GPN_FINETUNE_LOCAL_URL` verbatim, else the candidate's own
/// host with `GPN_FINETUNE_LOCAL_PORT` (default 8096).
fn finetune_local_job_url(status_url: &str) -> String {
    if let Ok(u) = std::env::var("GPN_FINETUNE_LOCAL_URL") {
        if !u.trim().is_empty() {
            return u.trim().to_string();
        }
    }
    let port: u16 = std::env::var("GPN_FINETUNE_LOCAL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8096);
    let u = status_url.trim_end_matches('/');
    let u = u.strip_suffix("/status").unwrap_or(u);
    let host = u
        .split_once("://")
        .and_then(|(_, r)| r.split('/').next())
        .and_then(|hp| hp.rsplit_once(':').map(|(h, _)| h.to_string()))
        .unwrap_or_else(|| "127.0.0.1".to_string());
    format!("http://{host}:{port}/local/job")
}

/// POST one unbilled local render and return the parsed answer. A non-2xx or
/// `ok:false` is an `Err` carrying the provider's own reason.
fn local_job_post(url: &str, body: &serde_json::Value, timeout_s: u64) -> Result<Value, String> {
    let resp = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_s))
        .build()
        .map_err(|e| format!("http client: {e}"))?
        .post(url)
        .json(body)
        .send()
        .map_err(|e| format!("local provider unreachable: {e}"))?;
    let status = resp.status();
    let j: Value = resp
        .json()
        .map_err(|e| format!("local provider answer: {e}"))?;
    if !status.is_success() || !j.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        return Err(j
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("local render failed")
            .to_string());
    }
    Ok(j)
}

/// Row 452 (c): render an image on this node's own GPU, unbilled.
fn run_image_local(route: &ImageRoute, rec: &ImageJob, index: u32) -> ImageFailure {
    let Some(url) = local_job_url(route.channel_endpoint.as_deref()) else {
        image_jobs::update(&rec.id, |j| {
            j.status = "failed".into();
            j.payment = "not_charged".into();
            j.error = Some(
                "local-first: this node's provider has no loopback endpoint to render on".into(),
            );
        });
        return ImageFailure::Unavailable;
    };
    let gen = json!({
        "kind": "image",
        "width": rec.width,
        "height": rec.height,
        "steps": rec.steps,
        "seed": rec.seed,
        "frames": 1,
        "fps": 1,
        "n": 1,
    });
    let body = json!({
        "kind": "image",
        "model": rec.model,
        "prompt": rec.prompt,
        "gen": gen,
    });
    let started = Instant::now();
    match local_job_post(&url, &body, 600) {
        Ok(j) => {
            let empty = vec![];
            let metas = j
                .get("artifacts")
                .and_then(|a| a.as_array())
                .unwrap_or(&empty);
            let mut data = Vec::new();
            for (i, meta) in metas.iter().enumerate() {
                let slot = index + i as u32;
                let b64 = meta
                    .get("data_base64")
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                let bytes = match gpn_agent::audio_jobs::base64_decode(b64) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("[images] {}: local artifact not base64: {e}", rec.id);
                        image_jobs::update(&rec.id, |j| {
                            j.status = "failed".into();
                            j.payment = "not_charged".into();
                            j.error =
                                Some(format!("local render returned an unusable artifact: {e}"));
                        });
                        return ImageFailure::Failed;
                    }
                };
                let got = gpn_agent::audio_jobs::sha256_hex(&bytes);
                let want = meta.get("sha256").and_then(|x| x.as_str()).unwrap_or("");
                if !got.eq_ignore_ascii_case(want) {
                    eprintln!(
                        "[images] {}: local artifact sha mismatch: signed {want}, got {got}",
                        rec.id
                    );
                    image_jobs::update(&rec.id, |j| {
                        j.status = "failed".into();
                        j.payment = "not_charged".into();
                        j.error = Some("local render artifact sha256 mismatch".into());
                    });
                    return ImageFailure::Failed;
                }
                if let Err(e) = gpn_agent::image_jobs::put_artifact(&rec.id, slot, &bytes) {
                    eprintln!("[images] {}: cannot store local artifact: {e}", rec.id);
                    image_jobs::update(&rec.id, |j| {
                        j.status = "failed".into();
                        j.payment = "not_charged".into();
                        j.error = Some(format!("cannot store the local render: {e}"));
                    });
                    return ImageFailure::Failed;
                }
                data.push(gpn_agent::image_jobs::ImageArtifact {
                    index: slot,
                    media_type: meta
                        .get("media_type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("image/png")
                        .to_string(),
                    sha256: got,
                    bytes: bytes.len() as u64,
                    width: rec.width,
                    height: rec.height,
                });
            }
            if data.is_empty() {
                image_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "not_charged".into();
                    j.error = Some("local provider returned no artifacts".into());
                });
                return ImageFailure::Failed;
            }
            println!(
                "[images] {} rendered locally on {} in {} ms — no charge (local-first)",
                rec.id,
                route.provider_addr,
                started.elapsed().as_millis()
            );
            image_jobs::update(&rec.id, |j| {
                j.payment = "local".into();
                j.channel_id = None;
                j.job_id = None;
                for a in data {
                    j.data.retain(|x| x.index != a.index);
                    j.data.push(a);
                }
                j.data.sort_by_key(|a| a.index);
                if j.data.len() as u32 >= j.n {
                    j.status = "completed".into();
                    j.error = None;
                }
            });
            ImageFailure::Served
        }
        Err(e) => {
            eprintln!(
                "[images] {}: local-first render on {} failed: {e}",
                rec.id, route.provider_addr
            );
            image_jobs::update(&rec.id, |j| {
                j.status = "failed".into();
                j.payment = "not_charged".into();
                j.error = Some(format!(
                    "local-first render on this node's own GPU failed: {e}"
                ));
            });
            ImageFailure::Failed
        }
    }
}

/// Row 452 (c): synthesise speech on this node's own GPU, unbilled.
fn run_audio_local(
    route: &ImageRoute,
    rec: &gpn_agent::audio_jobs::AudioJob,
    voice_b64: &str,
) -> ImageFailure {
    let Some(url) = local_job_url(route.channel_endpoint.as_deref()) else {
        gpn_agent::audio_jobs::update(&rec.id, |j| {
            j.status = "failed".into();
            j.payment = "not_charged".into();
            j.error = Some(
                "local-first: this node's provider has no loopback endpoint to render on".into(),
            );
        });
        return ImageFailure::Unavailable;
    };
    let body = json!({
        "kind": "audio",
        "model": rec.model,
        "prompt": rec.input,
        "language": rec.language,
        "max_seconds": rec.max_seconds,
        "voice_ref_b64": voice_b64,
    });
    let started = Instant::now();
    match local_job_post(&url, &body, 900) {
        Ok(j) => {
            let Some(meta) = j
                .get("artifacts")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
            else {
                gpn_agent::audio_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "not_charged".into();
                    j.error = Some("local provider returned no artifacts".into());
                });
                return ImageFailure::Failed;
            };
            let b64 = meta
                .get("data_base64")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let bytes = match gpn_agent::audio_jobs::base64_decode(b64) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("[audio] {}: local artifact not base64: {e}", rec.id);
                    gpn_agent::audio_jobs::update(&rec.id, |j| {
                        j.status = "failed".into();
                        j.payment = "not_charged".into();
                        j.error = Some(format!("local render returned an unusable artifact: {e}"));
                    });
                    return ImageFailure::Failed;
                }
            };
            let got = gpn_agent::audio_jobs::sha256_hex(&bytes);
            let want = meta.get("sha256").and_then(|x| x.as_str()).unwrap_or("");
            if !got.eq_ignore_ascii_case(want) {
                eprintln!(
                    "[audio] {}: local artifact sha mismatch: signed {want}, got {got}",
                    rec.id
                );
                gpn_agent::audio_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "not_charged".into();
                    j.error = Some("local render artifact sha256 mismatch".into());
                });
                return ImageFailure::Failed;
            }
            if !gpn_agent::audio_jobs::is_mp3(&bytes) {
                gpn_agent::audio_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "not_charged".into();
                    j.error = Some("local render is not an MP3 stream".into());
                });
                return ImageFailure::Failed;
            }
            if let Err(e) = gpn_agent::audio_jobs::put_artifact(&rec.id, 0, &bytes) {
                gpn_agent::audio_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "not_charged".into();
                    j.error = Some(format!("cannot store the local render: {e}"));
                });
                return ImageFailure::Failed;
            }
            let art = gpn_agent::audio_jobs::AudioArtifact {
                index: 0,
                media_type: meta
                    .get("media_type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("audio/mpeg")
                    .to_string(),
                sha256: got,
                bytes: bytes.len() as u64,
                seconds: meta.get("seconds").and_then(|x| x.as_f64()).unwrap_or(0.0),
            };
            println!(
                "[audio] {} synthesised locally on {} in {} ms — no charge (local-first)",
                rec.id,
                route.provider_addr,
                started.elapsed().as_millis()
            );
            gpn_agent::audio_jobs::update(&rec.id, |j| {
                j.status = "completed".into();
                j.payment = "local".into();
                j.channel_id = None;
                j.job_id = None;
                j.data = vec![art];
                j.error = None;
            });
            ImageFailure::Served
        }
        Err(e) => {
            eprintln!(
                "[audio] {}: local-first synthesis on {} failed: {e}",
                rec.id, route.provider_addr
            );
            gpn_agent::audio_jobs::update(&rec.id, |j| {
                j.status = "failed".into();
                j.payment = "not_charged".into();
                j.error = Some(format!(
                    "local-first synthesis on this node's own GPU failed: {e}"
                ));
            });
            ImageFailure::Failed
        }
    }
}

fn run_image_record(ctx: &ImageCtx, rec: &ImageJob, index: u32, units: u128) -> ImageFailure {
    let gen = GenParams {
        kind: "image".to_string(),
        width: rec.width,
        height: rec.height,
        steps: rec.steps,
        seed: rec.seed,
        frames: 1,
        fps: 1,
        n: 1,
    };
    // Item #70: walk the candidate list. A provider that refuses BEFORE doing any
    // work (`NotAttempted` — no channel endpoint, connect error, 4xx at accept,
    // provider-signed refund) is skipped for the next one; the request only fails
    // once every candidate has refused. An `Ambiguous` failure stops the walk: the
    // provider may hold the AP's pre-signed settle, so a second render could
    // charge the caller twice.
    let mut refusals: Vec<String> = Vec::new();
    let limit = ctx.routes.len().min(MAX_ROUTE_ATTEMPTS);
    for (attempt, route) in ctx.routes.iter().take(MAX_ROUTE_ATTEMPTS).enumerate() {
        if ctx.local_first.as_deref() == Some(route.provider_addr.as_str()) {
            return run_image_local(route, rec, index);
        }
        match gpn_agent::hub_ap::try_channel_gen_job(
            &ctx.hub,
            &ctx.rt,
            Some(&ctx.client),
            &route.provider_addr,
            &route.status_url,
            route.channel_endpoint.clone(),
            &rec.model,
            &rec.prompt,
            "ImageGeneration",
            gen.clone(),
            units.max(1),
        ) {
            Ok(out) => {
                // Row 304: keep the accountability record for the job the mark
                // will name. Hash only — the prompt text is never stored.
                if let Err(e) = gpn_agent::abuse::record_job(
                    &gpn_agent::abuse::registry_path(),
                    &gpn_agent::abuse::JobRecord::new(
                        out.job_id,
                        "ImageGeneration",
                        &route.provider_addr,
                        &rec.model,
                        &rec.prompt,
                        gpn_agent::abuse::now_secs(),
                    )
                    .with_ip(ctx.requestor_ip.clone()),
                ) {
                    eprintln!("[abuse] job {} not recorded: {e}", out.job_id);
                }
                let parsed: Value = serde_json::from_str(&out.text).unwrap_or(json!({}));
                let empty = vec![];
                let metas = parsed
                    .get("artifacts")
                    .and_then(|a| a.as_array())
                    .unwrap_or(&empty);
                let mut data = Vec::new();
                for (i, meta) in metas.iter().enumerate() {
                    // The provider numbers the artifacts of THIS job from 0; the
                    // caller's slot is `index` (n sequential jobs for n images).
                    let slot = index + i as u32;
                    match fetch_and_store_artifact(
                        route,
                        &rec.id,
                        slot,
                        out.channel_id,
                        out.job_id,
                        meta,
                    ) {
                        Ok(a) => data.push(a),
                        Err(e) => {
                            eprintln!("[images] {}: artifact {slot} rejected: {e}", rec.id);
                            image_jobs::update(&rec.id, |j| {
                                j.status = "failed".into();
                                j.payment = "channel".into();
                                j.channel_id = Some(out.channel_id);
                                j.job_id = Some(out.job_id);
                                j.error = Some(format!(
                                    "render completed but the artifact was unusable: {e}"
                                ));
                            });
                            return ImageFailure::Failed;
                        }
                    }
                }
                if data.is_empty() {
                    image_jobs::update(&rec.id, |j| {
                        j.status = "failed".into();
                        j.payment = "channel".into();
                        j.error = Some("provider returned no artifacts".into());
                    });
                    return ImageFailure::Failed;
                }
                println!(
                    "[images] {} settled on channel {} (job {}) — {} image(s) on {}",
                    rec.id,
                    out.channel_id,
                    out.job_id,
                    data.len(),
                    route.provider_addr
                );
                image_jobs::update(&rec.id, |j| {
                    j.payment = "channel".into();
                    j.channel_id = Some(out.channel_id);
                    j.job_id = Some(out.job_id);
                    for a in data {
                        j.data.retain(|x| x.index != a.index);
                        j.data.push(a);
                    }
                    j.data.sort_by_key(|a| a.index);
                    if j.data.len() as u32 >= j.n {
                        j.status = "completed".into();
                        j.error = None;
                    }
                });
                return ImageFailure::Failed;
            }
            Err(e) if e.fallback_ok() => {
                // Nothing was charged: no value moved off-chain, and images have
                // no on-chain path (see the doc comment above). Try the next
                // candidate (item #70) before telling the caller anything.
                let refused = e.reason().contains("refunded");
                eprintln!(
                    "[images] {}: candidate #{} ({}) refused the render ({}: {}){}",
                    rec.id,
                    attempt + 1,
                    route.provider_addr,
                    if refused {
                        "provider-signed refund"
                    } else {
                        "not attempted"
                    },
                    e.reason(),
                    if attempt + 1 < limit {
                        " — trying the next provider"
                    } else {
                        ""
                    }
                );
                refusals.push(format!("{}: {}", route.provider_addr, e.reason()));
            }
            Err(e) => {
                // The provider may hold the AP's pre-signed settle: the assignment
                // may have been accepted, so this is not a plain "unavailable".
                eprintln!(
                    "[images] {}: ambiguous channel failure on {}: {}",
                    rec.id,
                    route.provider_addr,
                    e.reason()
                );
                image_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "pending".into();
                    j.error = Some(format!(
                        "channel settlement failed ambiguously: {}; not retrying to avoid a double charge",
                        e.reason()
                    ));
                });
                return ImageFailure::Unavailable;
            }
        }
    }
    // Every candidate refused and nothing was paid.
    let detail = if refusals.is_empty() {
        "no provider was routable".to_string()
    } else {
        refusals.join("; ")
    };
    eprintln!(
        "[images] {}: no candidate could take the render ({} attempt(s)): {}",
        rec.id,
        refusals.len(),
        detail
    );
    image_jobs::update(&rec.id, |j| {
        j.status = "failed".into();
        j.payment = "not_charged".into();
        j.error = Some(format!(
            "image generation is temporarily unavailable: every candidate refused ({detail})"
        ));
    });
    ImageFailure::Unavailable
}

/// Read one stored image, if it exists.
fn image_bytes(id: &str, index: u32) -> Option<Vec<u8>> {
    if !image_jobs::valid_id(id) {
        return None;
    }
    std::fs::read(image_jobs::artifact_path(id, index)).ok()
}

/// Send one stored image with its real content type.
fn respond_image(mut req: tiny_http::Request, id: &str, index: u32) -> bool {
    let Some(bytes) = image_bytes(id, index) else {
        return false;
    };
    let ct = Header::from_bytes(&b"Content-Type"[..], &b"image/png"[..]).unwrap();
    let cache = Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=86400"[..]).unwrap();
    let _ = req.respond(
        Response::from_data(bytes)
            .with_header(ct)
            .with_header(cache),
    );
    true
}

// ── speech (item #202) ───────────────────────────────────────────────────────

/// Read one produced clip, if it exists.
fn audio_bytes(id: &str, index: u32) -> Option<Vec<u8>> {
    if !gpn_agent::audio_jobs::valid_id(id) {
        return None;
    }
    std::fs::read(gpn_agent::audio_jobs::artifact_path(id, index)).ok()
}

/// Send one stored clip with its real content type.
fn respond_audio(mut req: tiny_http::Request, id: &str, index: u32) -> bool {
    let Some(bytes) = audio_bytes(id, index) else {
        return false;
    };
    let ct = Header::from_bytes(&b"Content-Type"[..], &b"audio/mpeg"[..]).unwrap();
    let cache = Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=86400"[..]).unwrap();
    let _ = req.respond(
        Response::from_data(bytes)
            .with_header(ct)
            .with_header(cache),
    );
    true
}

/// Estimated output seconds for a piece of text.
///
/// Measured baseline: the acceptance clip was ~110 characters and produced
/// 7.55 s, i.e. ≈14.6 characters per second of speech at the engine's default
/// pace. Rounded down (14) so the ceiling is not systematically too small, plus
/// a 1 s floor for punctuation-heavy inputs. Only ever used to price a ceiling
/// and to name an estimate — the provider bills the seconds it measured.
fn estimate_speech_seconds(text: &str) -> f64 {
    let chars = text.chars().count() as f64;
    (chars / 14.0).max(1.0)
}

/// Store one artifact fetched from the provider, verifying everything the
/// provider signed: its sha256 must match the bytes and the bytes must be an
/// MP3 stream. Same rule as images — a corrupt clip must never be published.
fn fetch_and_store_audio(
    route: &ImageRoute,
    rec_id: &str,
    index: u32,
    channel_id: u64,
    job_id: u64,
    meta: &Value,
) -> Result<gpn_agent::audio_jobs::AudioArtifact, String> {
    let endpoint = route
        .channel_endpoint
        .clone()
        .or_else(|| image_channel_endpoint(&route.status_url))
        .ok_or_else(|| "no channel endpoint for the artifact".to_string())?;
    let base = endpoint
        .strip_suffix("/channel/job")
        .ok_or_else(|| "channel endpoint is not a /channel/job URL".to_string())?;
    let token = gpn_agent::image_channel::artifact_token(channel_id, job_id);
    let url = format!("{base}/channel/artifact/{job_id}?t={token}");
    let resp = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("http client: {e}"))?
        .get(&url)
        .send()
        .map_err(|e| format!("artifact fetch failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("artifact fetch -> HTTP {}", resp.status().as_u16()));
    }
    const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;
    let bytes = resp.bytes().map_err(|e| format!("artifact body: {e}"))?;
    if bytes.len() > MAX_AUDIO_BYTES {
        return Err(format!("artifact is {} bytes, over the cap", bytes.len()));
    }
    let want = meta.get("sha256").and_then(|x| x.as_str()).unwrap_or("");
    let got = gpn_agent::audio_jobs::sha256_hex(&bytes);
    if !want.eq_ignore_ascii_case(got.as_str()) {
        return Err(format!(
            "sha256 mismatch: provider signed {want}, bytes hash {got}"
        ));
    }
    if !gpn_agent::audio_jobs::is_mp3(&bytes) {
        return Err("artifact is not an MP3 stream".to_string());
    }
    gpn_agent::audio_jobs::put_artifact(rec_id, index, &bytes)
        .map_err(|e| format!("store artifact: {e}"))?;
    Ok(gpn_agent::audio_jobs::AudioArtifact {
        index,
        media_type: meta
            .get("media_type")
            .and_then(|x| x.as_str())
            .unwrap_or("audio/mpeg")
            .to_string(),
        sha256: got,
        bytes: bytes.len() as u64,
        seconds: meta.get("seconds").and_then(|x| x.as_f64()).unwrap_or(0.0),
    })
}

/// Run one speech record to completion over the hub channel.
fn run_audio_record(
    ctx: &ImageCtx,
    rec: &gpn_agent::audio_jobs::AudioJob,
    voice_b64: &str,
    units: u128,
) -> ImageFailure {
    let audio = gpn_agent::hub_channel::AudioParams {
        consent: true,
        voice_sha256: rec.voice_sha256.clone(),
        language: rec.language.clone(),
        max_seconds: rec.max_seconds,
    };
    let mut refusals: Vec<String> = Vec::new();
    for route in ctx.routes.iter().take(MAX_ROUTE_ATTEMPTS) {
        if ctx.local_first.as_deref() == Some(route.provider_addr.as_str()) {
            return run_audio_local(route, rec, voice_b64);
        }
        match gpn_agent::hub_ap::try_channel_audio_job(
            &ctx.hub,
            &ctx.rt,
            Some(&ctx.client),
            &route.provider_addr,
            &route.status_url,
            route.channel_endpoint.clone(),
            &rec.model,
            &rec.input,
            audio.clone(),
            Some(voice_b64.to_string()),
            units.max(1),
        ) {
            Ok(out) => {
                // Row 304: the accountability record for the clip's job id.
                if let Err(e) = gpn_agent::abuse::record_job(
                    &gpn_agent::abuse::registry_path(),
                    &gpn_agent::abuse::JobRecord::new(
                        out.job_id,
                        "AudioGeneration",
                        &route.provider_addr,
                        &rec.model,
                        &rec.input,
                        gpn_agent::abuse::now_secs(),
                    )
                    .with_ip(ctx.requestor_ip.clone()),
                ) {
                    eprintln!("[abuse] job {} not recorded: {e}", out.job_id);
                }
                let parsed: Value = serde_json::from_str(&out.text).unwrap_or(json!({}));
                let empty = vec![];
                let metas = parsed
                    .get("artifacts")
                    .and_then(|a| a.as_array())
                    .unwrap_or(&empty);
                let Some(meta) = metas.first() else {
                    gpn_agent::audio_jobs::update(&rec.id, |j| {
                        j.status = "failed".into();
                        j.payment = "channel".into();
                        j.error = Some("provider returned no artifacts".into());
                    });
                    return ImageFailure::Failed;
                };
                match fetch_and_store_audio(route, &rec.id, 0, out.channel_id, out.job_id, meta) {
                    Ok(a) => {
                        println!(
                            "[audio] {} settled on channel {} (job {}) — {:.3}s from {} (charged {} of {} base units)",
                            rec.id, out.channel_id, out.job_id, a.seconds, route.provider_addr,
                            out.charge, units
                        );
                        gpn_agent::audio_jobs::update(&rec.id, |j| {
                            j.status = "completed".into();
                            j.payment = "channel".into();
                            j.channel_id = Some(out.channel_id);
                            j.job_id = Some(out.job_id);
                            j.data = vec![a];
                            j.error = None;
                        });
                        return ImageFailure::Served;
                    }
                    Err(e) => {
                        eprintln!("[audio] {}: artifact rejected: {e}", rec.id);
                        gpn_agent::audio_jobs::update(&rec.id, |j| {
                            j.status = "failed".into();
                            j.payment = "channel".into();
                            j.channel_id = Some(out.channel_id);
                            j.job_id = Some(out.job_id);
                            j.error =
                                Some(format!("speech completed but the clip was unusable: {e}"));
                        });
                        return ImageFailure::Failed;
                    }
                }
            }
            Err(gpn_agent::hub_ap::ChannelFail::NotAttempted(why)) => {
                eprintln!("[audio] {}: candidate refused ({why})", rec.id);
                refusals.push(format!("{}: {why}", route.provider_addr));
            }
            Err(gpn_agent::hub_ap::ChannelFail::Ambiguous(why)) => {
                eprintln!("[audio] {}: ambiguous channel failure ({why})", rec.id);
                gpn_agent::audio_jobs::update(&rec.id, |j| {
                    j.status = "failed".into();
                    j.payment = "channel".into();
                    j.error = Some(format!("ambiguous channel failure: {why}"));
                });
                return ImageFailure::Failed;
            }
        }
    }
    gpn_agent::audio_jobs::update(&rec.id, |j| {
        j.status = "failed".into();
        j.payment = "not_charged".into();
        j.error = Some(format!(
            "speech service unavailable: every candidate refused ({})",
            refusals.join("; ")
        ));
    });
    ImageFailure::Unavailable
}

/// Rewrite a wildcard bind address (`0.0.0.0:8092`, `[::]:8092`) to its loopback
/// equivalent (`127.0.0.1:8092`, `[::1]:8092`) for use as an advertised callback,
/// so a co-located provider reaches the AP without any public-DNS lookup.
fn loopback_if_wildcard(listen: &str) -> String {
    match listen {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "[::]" | "::" => "[::1]".to_string(),
        _ => {
            if let Some(rest) = listen.strip_prefix("0.0.0.0:") {
                format!("127.0.0.1:{rest}")
            } else if let Some(rest) = listen.strip_prefix("[::]:") {
                format!("[::1]:{rest}")
            } else {
                listen.to_string()
            }
        }
    }
}

/// What kind of work does an ALREADY-CREATED job (`POST /route/{id}`) represent?
///
/// The stored payload kind is authoritative — it is what the provider will read
/// — with the model name as the fallback and text as the default (item #76).
/// Routing this path as text is what made a client-created generation job
/// unroutable: its diffusion model is not a chat tag, so the request was refused
/// as "unknown model" (created, never routed) or handed to a box that could not
/// run it.
fn route_kind(stored_payload_kind: Option<&str>, model: &str) -> JobKind {
    stored_payload_kind
        .and_then(JobKind::from_payload_kind)
        .or_else(|| model_kind(model))
        .unwrap_or(JobKind::Text)
}

/// Write the lease row for a job handed to `provider` (#46 Phase 3 step 2).///
/// This IS the delivery: the access point no longer pushes to a provider's
/// heartbeat. A provider learns about the job from its own `GET /assignments`
/// long-poll within ~250 ms, so a NAT'd/CGNAT box with no inbound port is a
/// first-class provider. The record carries the callback URL + per-job token
/// the provider echoes on `POST /result/{id}`.
///
/// (History: this used to be followed by a `POST /assign` HTTP push; the push
/// path and the heartbeat's `/assign` endpoint were both deleted in Phase 3.)
fn write_assignment(
    store: &str,
    job_id: u64,
    provider: &str,
    model: &str,
    pull: bool,
    callback_url: &str,
    callback_token: &str,
) -> std::io::Result<()> {
    // Cross-process locked read-modify-write: the AP, heartbeat + providers all
    // share `assignments.json`, so an unlocked RMW here could drop another
    // process's just-written assignment (same lost-update class as `LlmStore`).
    let rec = json!({"provider": provider, "model": model, "pull": pull, "callback": callback_url, "callback_token": callback_token});
    gpn_agent::llm::merge_json_object(std::path::Path::new(store), &job_id.to_string(), rec)
}

/// Hand a just-created job to a provider — or refund it (item #76).
///
/// The lease row IS the delivery (#46 Phase 3: the provider learns about the job
/// from its own `GET /assignments` long-poll), so a lease that never landed
/// means the job can never be routed: it would sit `Pending` until its on-chain
/// deadline while the caller was told `ok:true`. That is the "created but never
/// routed" half of item #76 (e.g. gen job #86). So the write is CHECKED, and a
/// failure fails the job on-chain (escrow refunded immediately) and returns the
/// reason to the caller.
fn dispatch_lease(
    store: &str,
    rt: &tokio::runtime::Runtime,
    client: &ChainClient,
    job_id: u64,
    provider: &str,
    model: &str,
    pull: bool,
    callback_url: &str,
    callback_token: &str,
) -> Result<(), String> {
    match write_assignment(
        store,
        job_id,
        provider,
        model,
        pull,
        callback_url,
        callback_token,
    ) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Nothing can ever run this job: refund now (the requestor may fail a
            // Pending job — finding #12) instead of letting it expire.
            let refunded = rt.block_on(client.fail_job_fast(job_id, 0)).is_ok();
            eprintln!(
                "[dispatch] job #{job_id}: could not write the lease for {provider} ({e}) — \
                 not routed ({}); the caller must be told",
                if refunded {
                    "escrow refunded"
                } else {
                    "refund pending; on-chain expiry will reclaim it"
                }
            );
            Err(format!(
                "could not hand the job to a provider (lease write failed: {e}); {}",
                if refunded {
                    "the escrow was refunded and no job was dispatched"
                } else {
                    "no job was dispatched; the on-chain expiry will refund it"
                }
            ))
        }
    }
}

/// Generate an unguessable per-job callback token (item #16, red-team finding #2).
/// The `POST /result/{id}` result-return channel is exempt from the caller-token
/// auth gate (remote providers hold no user token), so it must be bound to the
/// assignment some other way: the AP issues this token at dispatch, the provider
/// echoes it back, and the AP rejects a result whose token doesn't match. 32 bytes
/// of OS entropy, hex-encoded; falls back to a hash of process/time state if
/// `/dev/urandom` is unavailable (still unguessable to a remote caller).
fn new_callback_token(job_id: u64) -> String {
    use sha2::{Digest, Sha256};
    let mut buf = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if std::io::Read::read_exact(&mut f, &mut buf).is_ok() {
            return hex::encode(buf);
        }
    }
    let mut h = Sha256::new();
    h.update(job_id.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            .to_le_bytes(),
    );
    hex::encode(h.finalize())
}

/// The per-job callback token the AP issued for this assignment, if any. Read
/// back from the AP's own assignment store so the `POST /result/{id}` handler can
/// authenticate a remote provider's result even across an AP restart.
fn assignment_token(store: &str, job_id: u64) -> Option<String> {
    let s = std::fs::read_to_string(store).ok()?;
    let v: Value = serde_json::from_str(&s).ok()?;
    v.get(job_id.to_string())
        .and_then(|r| r.get("callback_token"))
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .filter(|t| !t.is_empty())
}

/// Every off-chain lease the AP has written: `job id → provider address`.
///
/// This is the AP's own record of **who was actually handed which job** (#146
/// follow-up, 2026-11-15). The chain's `Jobs` row carries the provider only once
/// the provider's `accept_job` lands, so `GET /jobs` reported `provider: null`
/// for every freshly leased job — which made it impossible to show, or even
/// argue about, fairness between providers. Read once per request.
fn lease_providers(store: &str) -> std::collections::HashMap<u64, String> {
    let mut out = std::collections::HashMap::new();
    let Ok(s) = std::fs::read_to_string(store) else {
        return out;
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else {
        return out;
    };
    if let Some(map) = v.as_object() {
        for (k, rec) in map {
            if let (Ok(id), Some(p)) = (
                k.parse::<u64>(),
                rec.get("provider").and_then(|x| x.as_str()),
            ) {
                if !p.is_empty() {
                    out.insert(id, p.to_string());
                }
            }
        }
    }
    out
}

/// Split a raw request URL into path segments, ignoring the query string.
///
/// `tiny_http` hands us the request target verbatim (`/jobs?limit=256`), so
/// splitting on `/` without dropping `?…` makes **every** route 404 as soon as
/// a caller appends a query — including `/health`, which monitors routinely
/// hit with a cache-buster. Worse, a query value containing `/` (the provider
/// pull path sends a whole capability JSON: `/assignments?caps={"a":"b/c"}`)
/// used to add phantom segments. The query is not part of the path: strip it
/// once, here, and read it with `query_param`.
fn path_segments(url: &str) -> Vec<&str> {
    url.split('?')
        .next()
        .unwrap_or(url)
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect()
}

/// The most request body any route may send (#248, red-team 2026-11-23).
///
/// Every POST used to be read with `read_to_string` and **no limit at all**, and
/// the read happened *before* the auth gate — so an anonymous caller could POST
/// `/report` (which is deliberately exempt from the caller token) with a
/// multi-gigabyte body and the access point would buffer the whole thing in RAM.
/// Measured on the live AP: a 64 MB `/report` body was accepted (`ok:true`) and
/// moved the process from 122 MB to 379 MB RSS; a 4 GB body is an OOM kill that
/// takes the directory, the routing table and every in-flight job with it.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;

/// The only route that legitimately carries megabytes: `POST /v1/audio/speech`
/// embeds the caller's reference clip as base64 (`voice_ref`, itself capped at
/// 8 MB decoded ⇒ ~11 MB encoded). Everything else is JSON prose.
const MAX_MEDIA_REQUEST_BYTES: usize = 16 * 1024 * 1024;

/// The body limit for one request, by route.
/// `<prefix>/node-reports.jsonl` — row 446 connect-reports, one JSON per line.
fn node_reports_path() -> std::path::PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    let prefix = std::env::var("GPN_PREFIX").unwrap_or_else(|_| format!("{home}/.gpn"));
    std::path::PathBuf::from(prefix).join("node-reports.jsonl")
}

/// Load the persisted reports (newest last), tolerating a missing/corrupt file.
fn load_node_reports() -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(node_reports_path()) else {
        return Vec::new();
    };
    let mut rows: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    if rows.len() > 200 {
        let drop_n = rows.len() - 200;
        rows.drain(..drop_n);
    }
    rows
}

/// Append one report line (best effort; a write failure never fails the POST).
fn append_node_report(rec: &Value) {
    use std::io::Write;
    let path = node_reports_path();
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{}", serde_json::to_string(rec).unwrap_or_default());
    }
}

fn max_request_bytes(method: &Method, path: &[&str]) -> usize {
    if *method == Method::Post && path == ["v1", "audio", "speech"] {
        MAX_MEDIA_REQUEST_BYTES
    } else if *method == Method::Post
        && path.first() == Some(&"v1")
        && path.get(1) == Some(&"provenance")
    {
        // Row 302: the caller sends the artifact itself as base64 (8 MiB cap ⇒
        // ~10.7 MB encoded), plus the JSON envelope.
        MAX_MEDIA_REQUEST_BYTES
    } else {
        MAX_REQUEST_BYTES
    }
}

/// May a provider callback name this `artifact_path`? (#249, red-team 2026-11-23)
///
/// `POST /result/{id}` records the path that `GET /artifact/{id}` later serves
/// verbatim, and the write was accepted from any caller while the path was taken
/// straight out of the request body. A caller who could reach that write path
/// could therefore name `~/.ssh/id_ed25519` — or the AP's keystore — and then
/// fetch it back through the artifact route. Artifacts only ever live under the
/// image, audio or finetune directories, so anything else is refused before it
/// reaches the store. `..` is refused outright, so a relative escape cannot be
/// laundered through a path that merely starts with an allowed root.
fn artifact_path_allowed(p: &str) -> bool {
    let path = std::path::Path::new(p);
    if p.trim().is_empty() || !path.is_absolute() {
        return false;
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let roots = [
        gpn_agent::image_jobs::image_dir(),
        gpn_agent::audio_jobs::audio_dir(),
        gpn_agent::utils::temp_dir().join("gpn_artifacts"),
    ];
    roots.iter().any(|r| path.starts_with(r))
}

/// Read a raw query-string value (no decoding) from a request URL.
fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let (_, q) = url.split_once('?')?;
    q.split('&').find_map(|kv| match kv.split_once('=') {
        Some((k, v)) if k == key => Some(v),
        _ => None,
    })
}

/// Resolve the `GET /jobs` id window from `next`, `since` and `limit`.
///
/// Returns `(start, end)`; the handler reads `start..end`. `since` is a hard
/// floor a caller can ask for, `limit` is the number of **newest** ids to
/// return (absent or `0` = the whole window), and neither may exceed
/// [`JOBS_LIST_WINDOW`] — the window is the ceiling, not a default that
/// silently becomes the cost. Saturating: `since` past the head yields an
/// empty range rather than an inverted one.
fn jobs_window(next: u64, since: u64, limit: Option<u64>) -> (u64, u64) {
    let limit = limit
        .filter(|n| *n > 0)
        .unwrap_or(JOBS_LIST_WINDOW)
        .min(JOBS_LIST_WINDOW);
    let oldest = next.saturating_sub(JOBS_LIST_WINDOW).max(since);
    let start = next.saturating_sub(limit).max(oldest).min(next);
    (start, next)
}

/// Row 386: append channel-settled jobs to a `GET /jobs` listing.
///
/// A channel job never reaches `ComputeMarketplace::JobState`, so it has to come
/// from the AP's own record (`channel_jobs`). It is listed with
/// `payment: "channel"`, outside the chain id window, so a consumer that walks
/// the on-chain range is unaffected while anything that looks for *work done*
/// (the canary proof) sees it. The listing stays id-ordered.
fn merge_channel_jobs_at(
    jobs: &mut Vec<serde_json::Value>,
    start: u64,
    next: u64,
    store: &std::path::Path,
) {
    for (cid, rec) in gpn_agent::channel_jobs::all_at(store) {
        if cid >= start && cid < next {
            // Collides with a chain id in this window: the chain row is the
            // authority, never double-list.
            continue;
        }
        let prov = rec.get("provider").and_then(|v| v.as_str());
        jobs.push(json!({
            "id": cid,
            "state": rec.get("state").cloned().unwrap_or(json!("Completed")),
            "provider": published_account(prov),
            "lease_provider": published_account(prov),
            "payment": "channel",
            "channel_id": rec.get("channel_id").cloned().unwrap_or(json!(0)),
            "kind": rec.get("kind").cloned().unwrap_or(json!("")),
            "recorded_at": rec.get("recorded_at").cloned().unwrap_or(json!(0)),
        }));
    }
    // Chain ids ascend and channel ids are ms-stamps, so one sort keeps a
    // predictable order across both lanes.
    jobs.sort_by_key(|j| j.get("id").and_then(|v| v.as_u64()).unwrap_or(0));
}

/// Percent-decode a query value (`%2F`, `%3A`, `+`). Providers send hex/ss58,
/// so this only has to undo what an HTTP client may have escaped.
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Does an assignment record's `provider` denote the caller? The AP stores the
/// ss58 form, but a provider may present its hex account id (or vice versa),
/// so compare canonicalised addresses when either side is hex.
fn provider_matches(record: &str, asked: &str) -> bool {
    if record.eq_ignore_ascii_case(asked) {
        return true;
    }
    let canon = |s: &str| {
        if s.starts_with("0x") || s.starts_with("0X") {
            hex_to_ss58(s)
        } else {
            Some(s.to_string())
        }
    };
    match (canon(record), canon(asked)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

// ── Row 302 — public provenance detection (design §5) ─────────────────────────
//
// `POST /v1/provenance/{image,audio}` are deliberately anonymous: anyone must be
// able to check a suspect artifact WITHOUT asking us, which is what makes the
// mark socially useful (design §5). They are read-only, they shell out to the
// same Python verifiers the embedding side already uses, and the caller's bytes
// go to a private temp file that is unlinked before the response is returned.
//
// The wording contract lives in `gpn_agent::provenance`: `verified:false` means
// the mark could not be read, never "not ours".

/// How many verifications may run at once. One detached `python3` costs ~2 s of
/// a core; an anonymous route with no bound is a free CPU sink.
const PROVENANCE_MAX_CONCURRENT: usize = 2;
static PROVENANCE_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Holds one concurrency slot; releasing it on drop is the only way `return`
/// paths can leak the counter.
struct ProvenanceSlot;

impl ProvenanceSlot {
    fn acquire() -> Option<Self> {
        PROVENANCE_INFLIGHT
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < PROVENANCE_MAX_CONCURRENT).then_some(n + 1)
            })
            .ok()
            .map(|_| ProvenanceSlot)
    }
}

impl Drop for ProvenanceSlot {
    fn drop(&mut self) {
        PROVENANCE_INFLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Where the verifier script lives: an explicit env var, else beside the running
/// executable, else the working directory (the provider convention: the scripts
/// are copied next to the binary by the installers).
fn provenance_helper(kind: gpn_agent::provenance::Kind) -> PathBuf {
    let env_key = match kind {
        gpn_agent::provenance::Kind::Image => "GPN_PROVENANCE_SCRIPT",
        gpn_agent::provenance::Kind::Audio => "GPN_AUDIO_MARK_SCRIPT",
    };
    if let Ok(p) = std::env::var(env_key) {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join(kind.helper());
            if cand.exists() {
                return cand;
            }
        }
    }
    PathBuf::from(kind.helper())
}

/// Run `python3 <script> verify <file>` and parse its JSON answer.
///
/// A wall-clock cap is enforced by polling: a helper that hangs (a corrupt file
/// driving a long search) must not hold the concurrency slot forever.
fn run_provenance_verify(
    script: &std::path::Path,
    file: &std::path::Path,
    timeout: Duration,
) -> Result<Value, String> {
    let python = std::env::var("GPN_PROVENANCE_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let mut child = Command::new(&python)
        .arg(script)
        .arg("verify")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{python} could not be started: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "the verifier did not answer within {} s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("waiting for the verifier failed: {e}")),
        }
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        so.read_to_string(&mut out)
            .map_err(|e| format!("reading the verifier's output failed: {e}"))?;
    }
    let mut err = String::new();
    if let Some(mut se) = child.stderr.take() {
        let _ = se.read_to_string(&mut err);
    }
    let text = out.trim();
    if text.is_empty() {
        return Err(if err.trim().is_empty() {
            "the verifier printed nothing".to_string()
        } else {
            format!("the verifier failed: {}", err.trim())
        });
    }
    serde_json::from_str(text)
        .map_err(|e| format!("the verifier's answer was not JSON ({e}): {text}"))
}

/// Answer one detection request. Returns `(status, body)`.
///
/// 400 — the body is not a request we can read (wrong field, bad base64) — this
/// is *not* a verdict about the artifact. 413 — oversized. 429 — too many
/// verifications in flight. 503 — the verifier is not installed/working here,
/// which is our problem, never evidence about the caller's file.
fn provenance_probe(body: &str, kind: gpn_agent::provenance::Kind) -> (u16, Value) {
    use gpn_agent::provenance as prov;
    let doc: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => {
            return (
                400,
                json!({"error": format!("the request body is not JSON: {e}")}),
            )
        }
    };
    let b64 = match prov::payload_b64(&doc, kind) {
        Ok(s) => s,
        Err(e) => return (400, json!({"error": e})),
    };
    let bytes = match prov::decode_media(&b64, kind) {
        Ok(b) => b,
        Err(e) => return (400, json!({"error": e})),
    };
    let _slot = match ProvenanceSlot::acquire() {
        Some(s) => s,
        None => {
            return (
                429,
                json!({"error": "the verifier is busy; retry in a few seconds"}),
            )
        }
    };
    let script = provenance_helper(kind);
    if !script.is_file() {
        return (
            503,
            prov::unavailable(kind, &format!("{} is not installed", script.display())),
        );
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file = gpn_agent::utils::temp_dir().join(format!(
        "gpn-provenance-{}-{stamp}.{}",
        std::process::id(),
        kind.ext()
    ));
    if let Err(e) = std::fs::write(&file, &bytes) {
        return (
            503,
            prov::unavailable(kind, &format!("could not stage the artifact: {e}")),
        );
    }
    let answer = run_provenance_verify(&script, &file, Duration::from_secs(30));
    let _ = std::fs::remove_file(&file);
    match answer {
        Ok(v) => (200, prov::interpret(kind, &v)),
        Err(e) => (503, prov::unavailable(kind, &e)),
    }
}

/// Row 304 — the accountability intake: verify the mark, record a report bound
/// to the artifact's digest, and answer with a report id. Never an identity.
fn abuse_intake(body: &str) -> (u16, Value) {
    let doc: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => {
            return (
                400,
                json!({ "error": format!("the request body is not JSON: {e}") }),
            )
        }
    };
    let kind = if doc.get("image").is_some() {
        gpn_agent::provenance::Kind::Image
    } else if doc.get("audio").is_some() {
        gpn_agent::provenance::Kind::Audio
    } else {
        return (
            400,
            json!({ "error": "send the reported artifact as a base64 \"image\" or \"audio\" field" }),
        );
    };
    let (code, verdict) = provenance_probe(body, kind);
    if code != 200 {
        return (code, verdict);
    }
    // Bind the report to the exact bytes that were checked, not to the claim.
    let digest = gpn_agent::provenance::payload_b64(&doc, kind)
        .and_then(|b| gpn_agent::provenance::decode_media(&b, kind))
        .ok()
        .map(|bytes| gpn_agent::abuse::sha256_tag(&bytes))
        .unwrap_or_else(|| "unavailable".to_string());
    let verified = verdict.get("verified").and_then(|v| v.as_bool()) == Some(true);
    let job_id = verdict.get("job_id").and_then(|v| v.as_u64());
    let note = doc
        .get("note")
        .and_then(|v| v.as_str())
        .map(|s| s.chars().take(500).collect::<String>());
    let report = gpn_agent::abuse::ArtifactReport {
        report_id: gpn_agent::abuse::new_report_id(),
        ts: gpn_agent::abuse::now_secs(),
        artifact_kind: match kind {
            gpn_agent::provenance::Kind::Image => "image".to_string(),
            gpn_agent::provenance::Kind::Audio => "audio".to_string(),
        },
        artifact_sha256: digest,
        mark_verified: verified,
        job_id: if verified { job_id } else { None },
        note,
    };
    let recorded = gpn_agent::abuse::append_artifact_report(
        &gpn_agent::abuse::artifact_reports_path(),
        &report,
    );
    let known = report
        .job_id
        .map(|id| gpn_agent::abuse::lookup_job(&gpn_agent::abuse::registry_path(), id).is_some())
        .unwrap_or(false);
    println!(
        "[abuse] report {} filed: {} mark verified={} job={:?} registry={}",
        report.report_id, report.artifact_kind, verified, report.job_id, known
    );
    (
        if recorded.is_ok() { 200 } else { 500 },
        json!({
            "report_id": report.report_id,
            "received": recorded.is_ok(),
            "mark_verified": verified,
            "job_id": report.job_id,
            "job_on_record": known,
            "resolution": "an operator resolves a report under the published policy; \
                           no identity is returned to a reporter",
            "retention_days": gpn_agent::abuse::RETENTION_DAYS,
            "response_deadline_business_days":
                gpn_agent::abuse::RESPONSE_DEADLINE_BUSINESS_DAYS,
            "policy": "https://gpncoin.ai/abuse",
        }),
    )
}

/// Max leases returned per `/assignments` response (the provider-side cap is
/// the same; see `gpn_agent::assign_pull::MAX_LEASES`).
const MAX_PULL_LEASES: usize = 20;

/// Build the lease list for one provider: every assignment record for it with a
/// job id above `since`, joined with the AP's own off-chain job payload
/// (prompt/model), which the provider needs in order to RUN the job.
///
/// Ordered by job id ascending and capped, so a provider that has been away
/// catches up over a few polls instead of receiving an unbounded backlog.
fn collect_leases(store: &str, provider: &str, since: u64, limit: usize) -> Vec<Value> {
    collect_leases_with(store, provider, since, limit, &gpn_agent::llm::get_job)
}

/// [`collect_leases`] with the payload lookup injected, so the #183 rule (stamp
/// only a lease the provider can actually run) is testable without mutating the
/// shared `~/.gpn/llm_store.json` of the test process.
fn collect_leases_with<F>(
    store: &str,
    provider: &str,
    since: u64,
    limit: usize,
    payload: &F,
) -> Vec<Value>
where
    F: Fn(u64) -> Option<gpn_agent::llm::LlmJob>,
{
    let Ok(s) = std::fs::read_to_string(store) else {
        return vec![];
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else {
        return vec![];
    };
    let Some(map) = v.as_object() else {
        return vec![];
    };
    let mut ids: Vec<u64> = map
        .iter()
        .filter_map(|(k, rec)| {
            let id = k.parse::<u64>().ok()?;
            if id <= since {
                return None;
            }
            let p = rec.get("provider").and_then(|x| x.as_str()).unwrap_or("");
            if p.is_empty() || !provider_matches(p, provider) {
                return None;
            }
            Some(id)
        })
        .collect();
    ids.sort_unstable();
    ids.truncate(limit);
    // Item #91: this response IS the delivery — stamp it so the janitor knows a
    // claim may be in flight before it decides the job is abandoned.
    //
    // #183 (2026-11-15): but a payload-less lease is not a delivery. The payload
    // (prompt/model) is what the provider needs in order to RUN the job, and a
    // store miss here used to be dropped silently *and* stamped, which granted
    // an unrunnable lease the full `CLAIM_IN_FLIGHT_SECS=240 s` shelter: the
    // provider's #41 gate correctly refused it, nothing re-routed it, and the
    // caller got a `Cancelled` job four minutes after a 200. Measured on box 4:
    // `(payload stored)=0 / (payload missing)=24` while every one of those
    // leases had been stamped. Stamp only what the provider can execute.
    let now = Instant::now();
    let mut leases = Vec::with_capacity(ids.len());
    for id in ids {
        let rec = map.get(&id.to_string()).cloned().unwrap_or(json!({}));
        let mut lease = json!({
            "job_id": id,
            "provider": provider,
            "model": rec.get("model").and_then(|x| x.as_str()).unwrap_or(""),
            "pull": rec.get("pull").and_then(|x| x.as_bool()).unwrap_or(false),
            "callback": rec.get("callback").and_then(|x| x.as_str()).unwrap_or(""),
            "callback_token": rec.get("callback_token").and_then(|x| x.as_str()).unwrap_or(""),
            "lease_ms": 60_000,
        });
        // A payload that fails to serialise is as unrunnable as a missing one.
        match payload(id).and_then(|job| serde_json::to_value(&job).ok()) {
            Some(jv) => {
                lease["job"] = jv;
                note_lease_delivered(id, now);
            }
            None => note_payload_missing(id),
        }
        leases.push(lease);
    }
    leases
}

/// Constant-time string equality (avoid leaking the token via timing).
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// One reserved request-handler slot (see the cap comment in `main`).
///
/// RAII: the count drops when the handler thread finishes — including the
/// normal `return` paths inside the closure, so a 401/404 cannot leak a slot.
///
/// It also records the request line in a shared in-flight registry while the
/// handler runs, so a watchdog can name the endpoint that *never returns* —
/// the thing that could not be named on 2026-11-04 without ptrace (disabled:
/// yama/ptrace_scope=1), leaving `futex_do_wait` threads anonymous.
type InFlight = Arc<Mutex<HashMap<u64, (String, Instant)>>>;

struct HandlerSlot {
    counter: Arc<std::sync::atomic::AtomicUsize>,
    inflight: InFlight,
    id: u64,
}

impl HandlerSlot {
    fn try_acquire(
        counter: &Arc<std::sync::atomic::AtomicUsize>,
        inflight: &InFlight,
        next_id: &Arc<std::sync::atomic::AtomicU64>,
        max: usize,
    ) -> Option<Self> {
        use std::sync::atomic::Ordering;
        let mut cur = counter.load(Ordering::Relaxed);
        loop {
            if cur >= max {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => {
                    let id = next_id.fetch_add(1, Ordering::Relaxed);
                    return Some(HandlerSlot {
                        counter: counter.clone(),
                        inflight: inflight.clone(),
                        id,
                    });
                }
                Err(seen) => cur = seen,
            }
        }
    }

    /// Record what this handler is serving (called once the path is parsed).
    fn note_path(&self, line: String) {
        if let Ok(mut m) = self.inflight.lock() {
            m.insert(self.id, (line, Instant::now()));
        }
    }
}

impl Drop for HandlerSlot {
    fn drop(&mut self) {
        if let Ok(mut m) = self.inflight.lock() {
            m.remove(&self.id);
        }
        self.counter
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Log any handler that has been running longer than `STUCK_AFTER`, grouped by
/// request line, at most once per `REPORT_EVERY`. This makes a stranded handler
/// identify itself in `journalctl` instead of showing up as an anonymous
/// futex thread.
///
/// Since 2026-11-04 it also emits an unconditional **liveness line every 60 s**:
/// thread count, in-flight handlers vs the cap, and the oldest request by age.
/// The leak that took the AP down (543 threads, 507 CLOSE-WAIT sockets, 0 in
/// `ep_poll` → every endpoint 503) was invisible until saturation, because the
/// only existing signal fired *after* a handler was already 20 s stuck and the
/// old report was rate-limited to non-empty sets. Written with `eprintln!` on
/// purpose: `env_logger` defaults to `error` here, and a silenced watchdog is
/// how the 20:29 wedge went unnoticed (change-log 2026-11-04).
fn spawn_handler_watchdog(
    inflight: InFlight,
    counter: Arc<std::sync::atomic::AtomicUsize>,
    max_handlers: usize,
) {
    // Above the 25 s `/assignments` long poll, which is a legitimate wait: at
    // 20 s the watchdog reported three healthy pollers as "stuck" every window,
    // which is exactly how a real stuck handler gets ignored.
    const STUCK_AFTER: Duration = Duration::from_secs(35);
    const REPORT_EVERY: Duration = Duration::from_secs(60);
    std::thread::spawn(move || {
        let mut last_report = Instant::now() - REPORT_EVERY;
        loop {
            std::thread::sleep(Duration::from_secs(10));
            if last_report.elapsed() < REPORT_EVERY {
                continue;
            }
            last_report = Instant::now();
            let mut stuck: HashMap<String, (usize, u64)> = HashMap::new();
            let mut oldest: Option<(String, u64)> = None;
            let mut in_flight = 0usize;
            if let Ok(m) = inflight.lock() {
                in_flight = m.len();
                for (line, since) in m.values() {
                    let age = since.elapsed().as_secs();
                    if oldest.as_ref().map(|(_, a)| age > *a).unwrap_or(true) {
                        oldest = Some((line.clone(), age));
                    }
                    if since.elapsed() >= STUCK_AFTER {
                        let e = stuck.entry(line.clone()).or_insert((0, 0));
                        e.0 += 1;
                        e.1 = e.1.max(age);
                    }
                }
            }
            let busy = counter.load(std::sync::atomic::Ordering::Relaxed);
            let (top, age) = match &oldest {
                Some((line, a)) => (line.as_str(), *a),
                None => ("-", 0),
            };
            eprintln!(
                "[ap] threads={} handlers={busy}/{max_handlers} in_flight={in_flight} \
                 oldest={age}s on {top} stuck={}",
                process_thread_count(),
                stuck.values().map(|(n, _)| n).sum::<usize>()
            );
            let mut v: Vec<_> = stuck.into_iter().collect();
            v.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
            for (line, (n, age)) in v.into_iter().take(6) {
                eprintln!("[ap] {n} handler(s) stuck >{age}s on {line}");
            }
        }
    });
}

/// Threads alive in this process. Cheap and dependency-free; 0 where `/proc`
/// does not exist (the AP itself is a Linux service, but the crate must build
/// for Windows release).
fn process_thread_count() -> usize {
    #[cfg(target_os = "linux")]
    {
        if let Ok(d) = std::fs::read_dir("/proc/self/task") {
            return d.count();
        }
    }
    0
}

// ─── Per-request hard deadline (2026-11-04 AP thread leak) ──────────────────
//
// Every handler runs on its own thread, so ONE unbounded wait strands a thread
// *and* its socket forever. Measured: 543 threads / 527 in `futex_do_wait` /
// 507 CLOSE-WAIT sockets / 0 in `ep_poll` → all endpoints 503 within ~35 min of
// a restart, threads growing ~12/min.
//
// A `Deadline` is created first thing in the request thread and every blocking
// step is bounded by it: chain calls run under `tokio::time::timeout` with the
// remaining budget, locks use `lock_bounded` (never `lock()` on a shared mutex),
// and a long poll is clamped to what is left. On expiry the handler answers
// `504 {"error":"deadline"}` and its thread exits — the pool slot comes back.
#[derive(Clone, Copy, Debug)]
struct Deadline {
    at: Instant,
}

impl Deadline {
    fn after(secs: u64) -> Self {
        Deadline {
            at: Instant::now() + Duration::from_secs(secs.max(1)),
        }
    }

    /// Time left, or `None` once the budget is spent.
    fn remaining(&self) -> Option<Duration> {
        let now = Instant::now();
        if now >= self.at {
            None
        } else {
            Some(self.at - now)
        }
    }

    fn expired(&self) -> bool {
        self.remaining().is_none()
    }

    /// Run one blocking chain call with at most the remaining budget.
    /// `None` means the deadline fired (as opposed to the call's own answer).
    fn block<F>(&self, rt: &tokio::runtime::Runtime, fut: F) -> Option<F::Output>
    where
        F: std::future::Future,
    {
        let left = self.remaining()?;
        rt.block_on(async move { tokio::time::timeout(left, fut).await.ok() })
    }
}

/// How long a handler may wait for a shared mutex before it gives up.
///
/// The locks this guards (`assign_replay`, `CREATE_LOCK`) are held only for pure
/// in-memory work — a few microseconds — so 2 s means "something is badly
/// wrong", not contention. Previously these were `lock().unwrap()` held ACROSS a
/// chain RPC, which is what convoys every poller behind one cache miss.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// `Mutex::lock` with a deadline: returns `None` instead of parking forever.
fn lock_bounded<'a, T>(m: &'a Mutex<T>, wait: Duration) -> Option<std::sync::MutexGuard<'a, T>> {
    let give_up = Instant::now() + wait;
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if Instant::now() >= give_up {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ─── Non-blocking on-chain account identity ────────────────────────────────
//
// `is_provider_registered` is a websocket storage read. On a request thread it
// is both unbounded (jsonrpsee can await a dropped oneshot forever) and, under a
// global lock, a convoy: one 5-minute `account_auth` cache miss stalled every
// `/assignments` poller — including the two unregistered peers polling ~1/s.
//
// So the read moves to ONE named background thread. Request threads only ever
// read the cache and, on a miss, queue a refresh and answer a retryable 503
// `{"error":"unknown","reason":"account_lookup_pending"}`. No chain call, and
// no lock, is ever held on the request path.
//
// #144 (2026-11-06): "queue a refresh and answer 503 immediately" made the push
// lane dead by construction. A provider pushes every 5 min and the positive TTL
// was 300 s, so EVERY push landed a few seconds past expiry → Miss → 503, and
// the answer the refresher computed was never seen by a request. Twelve hours
// of `68/68 pushes failed` while the poll lane stayed green. Two changes:
//   (a) `resolve_wait` lets a request wait a bounded moment (`IDENTITY_WAIT`)
//       for the in-flight refresh instead of answering 503 into an empty cache;
//   (b) the positive TTL is longer than a provider's push interval, so a
//       healthy 5-minute pusher stays `Hit` between pushes.
// A read FAILURE is never cached as "unregistered" — it stays unknown.
#[derive(Clone)]
pub struct AccountResolver {
    authority: Arc<Mutex<AccountAuthority>>,
    pending: Arc<Mutex<std::collections::HashSet<String>>>,
    queue: std::sync::mpsc::SyncSender<String>,
    /// Identity lookups performed since start (one per queued refresh).
    lookups: Arc<std::sync::atomic::AtomicU64>,
}

/// How long a request may wait for a queued identity lookup before answering
/// the retryable 503 (#144). Long enough for one bounded storage read, short
/// enough that a wedged chain cannot tie up a handler thread.
const IDENTITY_WAIT: Duration = Duration::from_secs(2);

impl AccountResolver {
    /// `lookup` answers "is this account a registered provider?" — production
    /// passes a bounded `rt.block_on(client.is_provider_registered(..))`, whose
    /// `Err` is passed through as `None` (unknown) rather than `false` (#144).
    fn new<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<bool> + Send + 'static,
    {
        Self::new_with_authorised(lookup, |_| Some(None))
    }

    /// Row 429: same resolver plus the on-chain `PqAccounts::AuthorisedKeys`
    /// lookup. `auth` returns `None` when the read failed (do not cache an
    /// unknown as "no key"), `Some(None)` when the account has no authorised
    /// PQ key, `Some(Some((sch, salt, pk)))` when it does.
    fn new_with_authorised<F, A>(lookup: F, auth: A) -> Self
    where
        F: Fn(&str) -> Option<bool> + Send + 'static,
        A: Fn(&str) -> Option<Option<(u8, u8, Vec<u8>)>> + Send + 'static,
    {
        let authority = Arc::new(Mutex::new(AccountAuthority::new()));
        let pending = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let lookups = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let errors = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (tx, rx) = std::sync::mpsc::sync_channel::<String>(256);
        let auth_thread = authority.clone();
        let pend_thread = pending.clone();
        let count = lookups.clone();
        let errors = errors.clone();
        let _ = std::thread::Builder::new()
            .name("acct-refresh".into())
            .spawn(move || {
                while let Ok(addr) = rx.recv() {
                    let registered = lookup(&addr);
                    let auth_key = auth(&addr);
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(registered) = registered {
                        let key = if registered {
                            gpn_agent::provider_heartbeat::ss58_to_pubkey(&addr)
                        } else {
                            None
                        };
                        if let Ok(mut c) = auth_thread.lock() {
                            c.store(&addr, now_secs(), key);
                            if let Some(a) = auth_key.clone() {
                                c.store_authorised(&addr, now_secs(), a);
                            }
                        }
                    } else {
                        // Unknown stays unknown: nothing is cached, so the next
                        // request queues a fresh read instead of inheriting a
                        // "not registered" verdict the chain never gave (#144).
                        let n = errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        if n == 1 || n % 50 == 0 {
                            eprintln!(
                                "[push] identity read failed for {} ({} since start) — treating \
                                 it as UNKNOWN, not as unregistered",
                                gpn_agent::provider_heartbeat::abbreviated(&addr),
                                n
                            );
                        }
                    }
                    if let Ok(mut p) = pend_thread.lock() {
                        p.remove(&addr);
                    }
                }
            });
        Self {
            authority,
            pending,
            queue: tx,
            lookups,
        }
    }

    /// Cache-only. Never blocks, never touches the chain. `Miss` means
    /// "unknown — a refresh is queued, ask again shortly".
    fn resolve(&self, addr: &str, now: u64) -> CachedKey {
        let cached = match self.authority.lock() {
            Ok(c) => c.lookup(addr, now),
            Err(p) => p.into_inner().lookup(addr, now),
        };
        if matches!(cached, CachedKey::Hit(_)) {
            return cached;
        }
        self.request_refresh(addr);
        CachedKey::Miss
    }

    /// Cache-first, then wait up to `wait` for the queued refresh (#144).
    ///
    /// A request that arrives just after the TTL expires used to be answered
    /// 503 while the refresher computed an answer nobody read — with a 5-minute
    /// push interval against a 5-minute TTL that was *every* push. Waiting a
    /// bounded moment turns that into a served request; if the refresh does not
    /// land in time the caller still gets the retryable 503.
    fn resolve_wait(&self, addr: &str, now: u64, wait: Duration) -> CachedKey {
        let first = self.resolve(addr, now);
        if !matches!(first, CachedKey::Miss) {
            return first;
        }
        let give_up = Instant::now() + wait;
        loop {
            std::thread::sleep(Duration::from_millis(5));
            let cached = match self.authority.lock() {
                Ok(c) => c.lookup(addr, now_secs()),
                Err(p) => p.into_inner().lookup(addr, now_secs()),
            };
            if matches!(cached, CachedKey::Hit(_)) {
                return cached;
            }
            if Instant::now() >= give_up {
                return CachedKey::Miss;
            }
        }
    }

    /// Queue at most one in-flight lookup per address.
    fn request_refresh(&self, addr: &str) {
        let first = match self.pending.lock() {
            Ok(mut p) => p.insert(addr.to_string()),
            Err(p) => p.into_inner().insert(addr.to_string()),
        };
        if !first {
            return;
        }
        if self.queue.try_send(addr.to_string()).is_err() {
            // Queue full or refresher gone: clear the marker so a later request
            // can try again instead of blocking this address forever.
            if let Ok(mut p) = self.pending.lock() {
                p.remove(addr);
            }
        }
    }

    /// Row 429: cache-first then wait up to `wait` for the queued refresh,
    /// answering the account's on-chain authorised PQ key (`None` on a miss or
    /// when the account has no authorised key — the sr25519 path is unaffected).
    fn resolve_authorised_wait(
        &self,
        addr: &str,
        now: u64,
        wait: Duration,
    ) -> Option<(u8, u8, Vec<u8>)> {
        use gpn_agent::provider_heartbeat::CachedAuthorised;
        let lookup = || match self.authority.lock() {
            Ok(c) => c.lookup_authorised(addr, now_secs()),
            Err(p) => p.into_inner().lookup_authorised(addr, now_secs()),
        };
        if let CachedAuthorised::Hit(k) = lookup() {
            return k;
        }
        let _ = now;
        self.request_refresh(addr);
        let give_up = Instant::now() + wait;
        loop {
            std::thread::sleep(Duration::from_millis(5));
            let cached = match self.authority.lock() {
                Ok(c) => c.lookup_authorised(addr, now_secs()),
                Err(p) => p.into_inner().lookup_authorised(addr, now_secs()),
            };
            if let CachedAuthorised::Hit(k) = cached {
                return k;
            }
            if Instant::now() >= give_up {
                return None;
            }
        }
    }

    /// Force a synchronous refresh (used only by tests and boot warm-up).
    fn refresh_now(&self, addr: &str, registered: Option<bool>) -> CachedKey {
        if let Some(reg) = registered {
            let key = if reg {
                gpn_agent::provider_heartbeat::ss58_to_pubkey(addr)
            } else {
                None
            };
            if let Ok(mut c) = self.authority.lock() {
                c.store(addr, now_secs(), key);
            }
            return CachedKey::Hit(key);
        }
        self.resolve(addr, now_secs())
    }

    fn cached_len(&self) -> usize {
        self.authority.lock().map(|c| c.len()).unwrap_or(0)
    }

    fn lookups(&self) -> u64 {
        self.lookups.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Answer `504 {"error":"deadline"}` and let the handler thread exit.
/// The body of `GET /account/{ss58}` (item #211 (b)): a read that worked is a
/// number, a read that failed is an explicit error. `0.0` is never used as
/// "could not read" — that is the #110 defect in a different place.
fn account_balance_json(
    addr: &str,
    read: Result<gpn_agent::chain::AccountInfo, String>,
) -> serde_json::Value {
    match read {
        Ok(i) => json!({
            "address": i.address,
            "free_gpn": i.balance,
            "nonce": i.nonce,
            "unit": "GPN",
            "source": "chain",
        }),
        Err(e) => {
            // A malformed address is the caller's mistake (400); anything else
            // is our inability to read the chain (502). Never a 200 with no
            // balance, which a client would have to guess about.
            let status = if e.contains("not a valid SS58") {
                400
            } else {
                502
            };
            json!({
                "_status": status,
                "error": "unreadable",
                "address": addr,
                "detail": e,
            })
        }
    }
}

fn respond_deadline(req: tiny_http::Request, hdr: &Header, what: &str) {
    let _ = req.respond(
        Response::from_string(
            json!({"error": "deadline", "detail": format!("handler deadline exceeded: {what}")})
                .to_string(),
        )
        .with_header(hdr.clone())
        .with_status_code(504),
    );
}

/// Row 451: the 403 body for a heartbeat from an account that is not a
/// registered provider. It names the reason AND the action, so the node can
/// log it, act on it, and show it on its dashboard.
fn unregistered_heartbeat_body() -> Value {
    json!({
        "error": "unregistered",
        "reason": "not a registered provider",
        "action": "run `gpn_register --entry` to register this account (free, proof-of-work) — a node also retries onboarding in the background until it is registered",
    })
}

/// Answer a retryable `503` for an identity lookup that has been queued but not
/// finished yet. Never a bare 401: the caller must be able to tell "unknown yet"
/// from "not allowed".
fn respond_unknown(req: tiny_http::Request, hdr: &Header, endpoint: &str) {
    let _ = req.respond(
        Response::from_string(
            json!({
                "error": "unknown",
                "reason": "account_lookup_pending",
                "retry_after": 2,
                "endpoint": endpoint,
            })
            .to_string(),
        )
        .with_header(hdr.clone())
        .with_header(Header::from_bytes(&b"Retry-After"[..], &b"2"[..]).unwrap())
        .with_status_code(503),
    );
}

/// Run one blocking chain call under the request deadline. On expiry the handler
/// answers `504 {"error":"deadline"}` and returns, releasing its pool slot.
/// Yields the call's own output (so `Option<u64>` reads keep their `None`).
macro_rules! chain_or_504 {
    ($deadline:expr, $rt:expr, $req:expr, $hdr:expr, $what:expr, $fut:expr) => {
        match $deadline.block($rt, $fut) {
            Some(v) => v,
            None => {
                respond_deadline($req, &$hdr, $what);
                return;
            }
        }
    };
}

/// Acquire a shared mutex with the bounded wait, or answer `503 busy` instead of
/// parking the handler thread forever.
macro_rules! lock_or_503 {
    ($mtx:expr, $req:expr, $hdr:expr, $what:expr) => {{
        let what = $what;
        match lock_bounded($mtx, LOCK_WAIT) {
            Some(g) => g,
            None => {
                eprintln!(
                    "[ap] {what}: lock busy >{}s — answering 503",
                    LOCK_WAIT.as_secs()
                );
                let _ = $req.respond(
                    Response::from_string(
                        json!({"error": "busy", "detail": format!("{what} busy")}).to_string(),
                    )
                    .with_header($hdr.clone())
                    .with_status_code(503),
                );
                return;
            }
        }
    }};
}

/// Cap a request line for journalling (see `HandlerSlot::note_path`).
fn truncate_request_line(line: &str) -> String {
    const MAX: usize = 120;
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let mut out: String = line.chars().take(MAX).collect();
    out.push('…');
    out
}

/// This access point's own public IPv4, as an observer sees it — used only to
/// tell the dial-back verifier when a check is meaningless ("you share the
/// claimant's egress, your handshake proves nothing"). Read from the operator's
/// declaration or the node's own dialability record; `None` means unknown, and
/// an unknown egress never blocks a verification.
fn ap_public_ipv4() -> Option<String> {
    fn host_of(ma: &str) -> Option<String> {
        let parts: Vec<&str> = ma.split('/').filter(|p| !p.is_empty()).collect();
        match parts.first().copied() {
            Some("ip4") => parts.get(1).map(|h| h.to_string()),
            Some("ip6") => parts.get(1).map(|h| h.to_string()),
            _ => None,
        }
    }
    if let Ok(addr) = std::env::var("GPN_PUBLIC_ADDR") {
        if let Some(h) = host_of(addr.trim()) {
            return Some(h);
        }
    }
    let path = std::env::var("GPN_DIALABILITY_STATE").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/.gpn/dialability.json")
    });
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    // Prefer the IPv4 endpoint; fall back to whichever endpoint is recorded.
    for key in ["public_endpoint", "public_endpoint_v6", "public_addr"] {
        if let Some(h) = v.get(key).and_then(|x| x.as_str()).and_then(host_of) {
            return Some(h);
        }
    }
    v.get("multiaddrs")
        .and_then(|x| x.as_array())
        .and_then(|a| a.iter().filter_map(|s| s.as_str()).find_map(host_of))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    let listen = opt(&args, "--listen")
        .or_else(|| std::env::var("LISTEN").ok())
        .unwrap_or_else(|| "0.0.0.0:8092".to_string());
    let signer_uri = opt(&args, "--signer-uri")
        .or_else(|| std::env::var("SIGNER_URI").ok())
        .unwrap_or_else(|| "//Alice".to_string());
    let endpoint = opt(&args, "--endpoint")
        .or_else(|| std::env::var("ENDPOINT").ok())
        .unwrap_or_else(|| "ws://127.0.0.1:9944".to_string());
    let providers_csv = opt(&args, "--providers")
        .or_else(|| std::env::var("PROVIDERS").ok())
        .unwrap_or_default();
    let assign_store = opt(&args, "--assign-store")
        .or_else(|| std::env::var("GPN_ASSIGN_STORE").ok())
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            format!("{home}/.gpn/assignments.json")
        });
    // Public base URL this AP is reachable at, used as the `callback` a remote
    // provider POSTs the finished result to (`{callback}/result/{id}`). Item #14:
    // a remote provider can be anywhere, so it needs an absolute URL back to us.
    // Precedence: --callback-url > GPN_AP_CALLBACK_URL > GPN_PUBLIC_URL > http://<listen>.
    // When <listen> is a wildcard bind (0.0.0.0/::), advertise the **loopback**
    // address: a co-located provider reaches it without any public-DNS lookup, so
    // an AAAA-laggy host resolver cannot stall the `/result` return
    // (see docs/run-a-node.md, "host-DNS /result defect"). Operators exposing a
    // remote-reachable AP set GPN_PUBLIC_URL/GPN_AP_CALLBACK_URL explicitly.
    let callback_url = opt(&args, "--callback-url")
        .or_else(|| std::env::var("GPN_AP_CALLBACK_URL").ok())
        .or_else(|| std::env::var("GPN_PUBLIC_URL").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("http://{}", loopback_if_wildcard(&listen)));
    // Bearer token for non-loopback callers. Precedence: `GPN_AP_TOKEN` in the
    // environment > `GPN_AP_TOKEN=` in the env file (~/.gpn/accesspoint.env) >
    // generated on first boot and persisted to that file (mode 0600). The
    // generated value is printed exactly once — see src/ap_token.rs. An
    // explicitly supplied token is never overwritten.
    let ap_auth = gpn_agent::ap_token::resolve();
    let ap_token = ap_auth.token.clone();
    // Item #22 build-order step 4: the abuse **report path + operator denylist**.
    // The denylist (accounts / providers / IPs) is enforced at this AP and read
    // by providers from the SAME file (`GPN_DENY_FILE` / `~/.gpn/denylist.json`);
    // reports are appended to a JSONL log (`GPN_REPORTS_FILE`).
    let denylist_path = gpn_agent::abuse::Denylist::default_path();
    let denylist = {
        let mut d = gpn_agent::abuse::Denylist::load(&denylist_path);
        d.merge_env();
        Arc::new(Mutex::new(d))
    };
    let reports_path = gpn_agent::abuse::reports_path();
    // Testnet "free AI": the access point's own hot wallet pays the escrow, so a
    // caller can run a job with no wallet at all. On MAINNET this MUST be off —
    // callers sign with their own wallet and the access point only routes.
    let allow_hot_wallet = args.iter().any(|a| a == "--allow-hot-wallet")
        || std::env::var("GPN_ALLOW_HOT_WALLET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    // `--pull-penalty-ms` / `GPN_PULL_PENALTY_MS` is accepted and IGNORED since
    // 2026-11-15 (it used to price a cold download into the route score). Say so
    // once: silently accepting an option that no longer does anything is how an
    // operator ends up tuning a knob that is not connected.
    if let Some(ms) =
        opt(&args, "--pull-penalty-ms").or_else(|| std::env::var("GPN_PULL_PENALTY_MS").ok())
    {
        eprintln!(
            "[route] --pull-penalty-ms/GPN_PULL_PENALTY_MS={ms} ignored: routing carries no cost \
             score any more (capability filter + first-come-first-served)"
        );
    }
    // Rate card: price the AI in USD (cost of compute + margin), then convert to GPN.
    //   rental-fraction-bps: target = clamp(frac × market_rental, owner_cost, market).
    //                        5000 = 50% of the market rental (Jeremy's rule).
    //   margin-bps:          profit on top of the (target) compute cost.
    let rental_frac: f64 = opt(&args, "--rental-fraction-bps")
        .or_else(|| std::env::var("GPN_RENTAL_FRACTION_BPS").ok())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|b| b / 10_000.0)
        .unwrap_or(0.5);
    let margin: f64 = opt(&args, "--margin-bps")
        .or_else(|| std::env::var("GPN_MARGIN_BPS").ok())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|b| b / 10_000.0)
        .unwrap_or(0.30);
    let urls: Vec<String> = providers_csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    // ── pricing (throughput-calibrated by default; market = legacy) ────────
    // Built once: every request reads the same immutable card. The guardrail runs
    // here so a mis-set anchor (an extra zero, say) stops the AP at boot instead
    // of publishing a price nobody intended.
    let pcfg = PricingConfig::from_env((margin * 10_000.0).round() as u32, rental_frac);
    // Validate the price the AP will actually publish: the throughput card, or the
    // legacy market price at the feed's fallback conditions.
    let published_price_pm = match pcfg.model {
        pricing::PricingModel::Throughput => pcfg.price_per_million_out(),
        pricing::PricingModel::Market => pcfg.price_per_million_out_for(
            pcfg.market_hr_fallback,
            pcfg.anchor_tok_s(),
            pcfg.util_fallback,
        ),
    };
    let published = pcfg
        .check_price_usd_per_m(published_price_pm)
        .map_err(|e| format!("pricing refused: {e} (set GPN_PRICING_UNSAFE=1 to override)"))?;
    println!(
        "[pricing] model={} published=${:.4}/1M output anchor=${:.4}/hr anchor_tok_s={:.1} k={:.4e} margin={}bps in_frac={} -> input ${:.4}/1M gpn/tok@$0.15={}",
        pcfg.model.as_str(),
        published,
        pcfg.anchor_rate_usd_hr,
        pcfg.anchor_tok_s(),
        pcfg.k_usd_per_token(),
        pcfg.margin_bps,
        pcfg.input_rate_frac,
        published * pcfg.input_rate_frac,
        pcfg.gpn_per_token(published / 1e6, 0.15),
    );

    // Build the chain client (synchronous runtime for tiny_http handler).
    let rt = Arc::new(tokio::runtime::Runtime::new()?);
    let client = Arc::new(
        rt.block_on(ChainClient::new(&endpoint))?
            .with_signer(&signer_uri),
    );
    // Row 309: the outcome ledger behind "route away from a provider that keeps
    // failing" — loaded from disk so a restart does not resurrect a box that was
    // ejected seconds earlier.
    let health = gpn_agent::provider_health::shared_from_env();
    spawn_janitor(
        client.clone(),
        rt.clone(),
        health.clone(),
        assign_store.clone(),
    );
    // Image records expire (24 h by default); sweep at boot and hourly. A box
    // that restarts rarely would otherwise accumulate PNGs forever.
    {
        let (r, f) = image_jobs::gc();
        println!("[images] gc at boot: {r} expired record(s), {f} artifact file(s) removed");
        // Speech records (item #202) expire on the same schedule, and their
        // sweep also removes any leftover reference clip — the clip must never
        // outlive the render that used it.
        let (ar, af) = gpn_agent::audio_jobs::gc();
        println!("[audio] gc at boot: {ar} expired record(s), {af} file(s) removed");
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(3600));
            let (r, f) = image_jobs::gc();
            if r > 0 || f > 0 {
                println!("[images] gc: {r} expired record(s), {f} artifact file(s) removed");
            }
            let (ar, af) = gpn_agent::audio_jobs::gc();
            if ar > 0 || af > 0 {
                println!("[audio] gc: {ar} expired record(s), {af} file(s) removed");
            }
        });
    }
    // Item #2: off-chain escrow (payment channels). One channel per provider,
    // opened once; per-job claim+payment are signed messages (zero txs). Any
    // failure falls back to the on-chain job path below.
    let hub = gpn_agent::hub_ap::HubCtx::from_env(&signer_uri);
    gpn_agent::hub_ap::spawn_settler(hub.clone(), rt.clone(), client.clone());
    // Settlement backpressure watch (see `ChainClient::pending_extrinsics`): with
    // on-chain settle as the default every chat is 2–3 AP extrinsics, so a pool
    // that keeps growing is the first sign that settlement has become the
    // bottleneck. Warn only — never shed load on a guess.
    {
        let rt = rt.clone();
        let client = client.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            let warn_at: usize = std::env::var("GPN_PENDING_WARN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(12);
            if let Some(n) = rt.block_on(client.pending_extrinsics()) {
                if n >= warn_at {
                    eprintln!(
                        "[settle] WARNING: {n} extrinsics pending in the pool (threshold {warn_at}) — \
                         on-chain settlement is falling behind; consider GPN_ESCROW_MODE=channel for volume"
                    );
                }
            }
        });
    }

    let registry = Arc::new(Mutex::new(Vec::<Provider>::new()));

    // Row 438: open one payment channel per routable provider off the request
    // path, so a cold first chat request does not pay the ~53 s `open_channel`
    // confirmation wait. A settled channel is removed by the settler and
    // re-opened here before a request needs it; the job path keeps its own
    // `ensure_hub_channel` fallback unchanged.
    {
        let hub = hub.clone();
        let rt = rt.clone();
        let client = client.clone();
        let registry = registry.clone();
        std::thread::spawn(move || {
            println!("[hub] channel warmer started (every 30s)");
            loop {
                std::thread::sleep(Duration::from_secs(30));
                let targets: Vec<(String, String)> = {
                    let reg = registry.lock().unwrap();
                    reg.iter()
                        .filter(|p| {
                            p.reachable
                                && p.last_seen.is_some()
                                && !p.address.is_empty()
                                && p.standing.standing
                                    != gpn_agent::provider_health::Standing::Ejected
                        })
                        .map(|p| (p.address.clone(), p.status_url.clone()))
                        .collect()
                };
                for (addr, status_url) in targets {
                    let _ = gpn_agent::hub_ap::warm_channel(
                        &hub,
                        &rt,
                        Some(&client),
                        &addr,
                        &status_url,
                    );
                }
            }
        });
    }

    // ── dial-back verification of published addresses ─────────────────────
    //
    // The directory may only publish what a third party actually reaches
    // (2026-11-16, owner priority). Until now the access point believed each
    // node's own `reachability: "backbone"` string, so two machines behind one
    // router both claimed backbone and one of them advertised a socket that
    // answers as somebody else. A background thread performs the handshake
    // (`dialcheck::verify`) for every provider's primary IPv4 socket and the
    // `/network` document consumes the verdict. Never on the request path: a
    // dial can take seconds and /network is polled continuously.
    let dialbacks: Arc<
        Mutex<std::collections::HashMap<String, gpn_agent::network_directory::Dialback>>,
    > = Arc::new(Mutex::new(std::collections::HashMap::new()));
    // Row 452: the p2p dial-back proves :30333, not the access point on :8092.
    // A second map holds the AP's own HTTP probe (`GET :8092/health`); the
    // directory lists an `access_points` entry only when this one verified.
    let ap_dialbacks: Arc<
        Mutex<std::collections::HashMap<String, gpn_agent::network_directory::Dialback>>,
    > = Arc::new(Mutex::new(std::collections::HashMap::new()));
    {
        let registry = registry.clone();
        let dialbacks = dialbacks.clone();
        let ap_dialbacks = ap_dialbacks.clone();
        std::thread::spawn(move || {
            let egress = ap_public_ipv4();
            println!(
                "[network] dial-back verifier started (egress={:?}, every 60s)",
                egress
            );
            loop {
                let targets: Vec<(String, String)> = {
                    let reg = registry.lock().unwrap();
                    reg.iter()
                        .filter_map(|p| {
                            let pid = p.peer_id.clone()?;
                            let ma = gpn_agent::network_directory::primary_ipv4(&p.p2p_multiaddrs)?;
                            Some((pid, ma))
                        })
                        .collect()
                };
                for (pid, ma) in targets {
                    let previous = dialbacks.lock().unwrap().get(&pid).cloned();
                    let out = gpn_agent::dialcheck::verify(
                        &ma,
                        &pid,
                        egress.as_deref(),
                        std::time::Duration::from_secs(5),
                    );
                    let record = match (&out, &previous) {
                        // A timeout is not new information: keep the last
                        // verdict rather than flapping a working backbone off
                        // the page for one slow probe.
                        (gpn_agent::dialcheck::Outcome::Unreachable { .. }, Some(prev))
                            if prev.verified() =>
                        {
                            prev.clone()
                        }
                        _ => gpn_agent::network_directory::Dialback {
                            socket: ma.clone(),
                            // Keep the reason a skip happened: "skipped:same-egress"
                            // is an operator explanation, "skipped" is not.
                            outcome: match &out {
                                gpn_agent::dialcheck::Outcome::Skipped { reason } => {
                                    format!("skipped:{reason}")
                                }
                                other => other.code().to_string(),
                            },
                            verifier: "ap".to_string(),
                        },
                    };
                    let changed = previous.as_ref() != Some(&record);
                    dialbacks
                        .lock()
                        .unwrap()
                        .insert(pid.clone(), record.clone());
                    if changed {
                        println!(
                            "[network] dial-back {}: {} ({})",
                            gpn_agent::provider_heartbeat::abbreviated(&pid),
                            record.outcome,
                            out.summary()
                        );
                    }
                    // Row 452: probe the node's access point on the same host.
                    if let Some(host) = gpn_agent::network_directory::host_of(&ma) {
                        let ok = probe_ap_health(&host);
                        let ap_record = gpn_agent::network_directory::Dialback {
                            socket: format!("http://{host}:8092/health"),
                            outcome: if ok {
                                "verified".into()
                            } else {
                                "unreachable".into()
                            },
                            verifier: "ap".into(),
                        };
                        let prev = ap_dialbacks.lock().unwrap().get(&pid).cloned();
                        let ap_changed = prev.as_ref() != Some(&ap_record);
                        ap_dialbacks
                            .lock()
                            .unwrap()
                            .insert(pid.clone(), ap_record.clone());
                        if ap_changed {
                            println!(
                                "[network] ap dial-back {}: {} ({})",
                                gpn_agent::provider_heartbeat::abbreviated(&pid),
                                ap_record.outcome,
                                ap_record.socket
                            );
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        });
    }
    // #46 Phase 3 step 2: capabilities delivered by providers' own pull polls.
    // Kept beside the registry (not in it) because it must survive the 5 s
    // `/status` rebuild, and it is keyed by canonical address.
    let poll_caps: Arc<Mutex<PollCaps>> = Arc::new(Mutex::new(std::collections::HashMap::new()));
    // Signed provider pushes (NAT'd boxes) + the 5-minute on-chain account cache
    // used to authenticate them. Survives the 5 s poll rebuild, like poll_caps.
    let push_registry: Arc<Mutex<PushRegistry>> = Arc::new(Mutex::new(PushRegistry::new()));
    // On-chain identity, resolved on ONE background thread. Request threads only
    // read this cache (see `AccountResolver`): a miss queues a refresh and answers
    // a retryable 503, so no chain RPC — and no lock — ever runs on the request
    // path (2026-11-04 leak: a `lock()` held across this RPC convoyed every
    // poller behind one 5-minute cache miss).
    let account_auth = AccountResolver::new_with_authorised(
        {
            let rt = rt.clone();
            let client = client.clone();
            move |addr: &str| rt.block_on(client.is_provider_registered(addr)).ok()
        },
        {
            let rt = rt.clone();
            let endpoint = client.endpoint().to_string();
            move |addr: &str| {
                let account = gpn_agent::provider_heartbeat::ss58_to_pubkey(addr)?;
                rt.block_on(gpn_agent::pq::fetch_authorised_key(&endpoint, &account))
                    .ok()
            }
        },
    );
    // Replay protection for SIGNED pull requests: a per-account ring buffer of
    // already-used nonces. Shared across handler threads, like account_auth.
    let assign_replay: Arc<Mutex<gpn_agent::assign_auth::ReplayCache>> =
        Arc::new(Mutex::new(gpn_agent::assign_auth::ReplayCache::new()));
    // Pull auth: `signature` is the target state, `token` the legacy shared
    // secret; `both` (default) accepts either so a fleet mid-upgrade keeps
    // serving. Resolved once so a bad value cannot warn on every poll.
    let assign_auth_mode = gpn_agent::assign_auth::AuthMode::from_env();
    let assign_token_expected = std::env::var("GPN_ASSIGN_TOKEN").unwrap_or_default();
    println!(
        "[assign] pull auth mode={} (signature = provider-signed requests; token = legacy shared secret)",
        assign_auth_mode.as_str()
    );
    // One journal line per unregistered peer per 10 min, not one per heartbeat:
    // a single mis-keyed box was writing 6,947 identical lines a day and
    // burying the rest of the journal (2026-11-03).
    let reject_log: Arc<Mutex<gpn_agent::provider_heartbeat::RejectLog>> =
        Arc::new(Mutex::new(gpn_agent::provider_heartbeat::RejectLog::new()));
    // Item #254 — the identities behind refused heartbeats, with the build they
    // reported and the address they came from, so "which version is that box
    // running" is answerable from here (`GET /api/rejected`).
    let reject_store: Arc<Mutex<gpn_agent::provider_heartbeat::RejectStore>> =
        Arc::new(Mutex::new(gpn_agent::provider_heartbeat::RejectStore::new()));
    // Row 446 — connect-reports from nodes that cannot connect (`POST
    // /api/node-report`). Kept in memory (newest 200) and appended one JSON
    // line each to `<prefix>/node-reports.jsonl` so a trace survives an AP
    // restart; the node keeps its own queued copy until a 2xx answers.
    let node_reports: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(load_node_reports()));
    // Warm the GPN-price snapshot (chat//jobs convert USD → GPN base units) and
    // keep an eye on providers earning below their own declared cost.
    spawn_feed_refresh(
        client.clone(),
        rt.clone(),
        registry.clone(),
        pcfg.clone(),
        30,
    );
    refresh(
        &registry,
        &Arc::new(urls.clone()),
        client.clone(),
        rt.clone(),
        poll_caps.clone(),
        push_registry.clone(),
        health.clone(),
        denylist.clone(),
    );
    println!("  on-chain discovery: ENABLED (ComputeMarketplace::ProviderEndpoints)");

    let server = Server::http(&listen).map_err(|e| format!("cannot bind {listen}: {e}"))?;
    println!("GPN access point (scheduler) listening on http://{listen}");
    // Deploy marker + the routing rule it implements (item #97). A plain literal
    // (no format args) so `strings` finds it verbatim.
    println!("[route] gflops-unit-v97-ap: min_gflops is gated only on gflops_source=attested-idle");
    // `GET /network`: the live directory behind /nodes — chain peers + this
    // node, deduped by peer id, offline seeds labelled, `stale:true` when the
    // RPC read fails. Plain literal so `strings` verifies the deployed binary.
    println!("[route] network-live-v1: /network = system_peers + self, deduped by peer id");
    // `POST /join`: durable JSONL ledger + best-effort Discord delivery.
    println!("[route] join-store-v1: /join stores first (~/.gpn/join-applications.jsonl), delivers second");
    println!("  chain: {endpoint}");
    println!("  providers: {} ({})", urls.len(), urls.join(", "));
    println!("  assign store: {assign_store}");
    println!(
        "  endpoints: /health /ping /providers /network /jobs /job/{{id}} /mode | POST /jobs /v1/finetunes /route/{{id}} | GET /v1/finetunes/{{id}}"
    );
    println!(
        "  abuse: denylist={} ({} bans) reports={}",
        denylist_path.display(),
        denylist.lock().unwrap().accounts.len(),
        reports_path.display()
    );
    println!(
        "  mode: {} ({})",
        if allow_hot_wallet {
            "TESTNET / free-AI"
        } else {
            "MAINNET / client-signed"
        },
        if allow_hot_wallet {
            "access-point hot wallet pays"
        } else {
            "callers must sign with their OWN wallet"
        }
    );
    gpn_agent::ap_token::announce(&ap_auth);

    let hdr = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    // Bounded handler concurrency (2026-11-04 19:15 outage).
    //
    // Threading per request keeps ONE blocking handler from wedging every other
    // endpoint, but it was unbounded: when a handler blocks forever (chain read
    // inside subxt that never returns), its thread + socket are never released.
    // Measured 2026-11-04: 1002 stranded threads / 1003 sockets in one 85 min run
    // (~9/min, one per provider pull), which hit the 1024-fd unit limit, made the
    // tiny_http accept thread panic on `RefinedTcpStream` (EMFILE) and left the
    // AP *not listening while systemd reported it active*.
    //
    // The cap does not fix the wedged read; it keeps one from taking the whole
    // access point down: at the cap we answer 503 instead of spawning another
    // thread, so fds stay bounded and the listener stays alive.
    let max_handlers: usize = std::env::var("GPN_AP_MAX_HANDLER_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(512);
    let handler_slots = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handlers_inflight: InFlight = Arc::new(Mutex::new(HashMap::new()));
    let handler_ids = Arc::new(std::sync::atomic::AtomicU64::new(1));
    let saturated = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Per-request hard deadline (2026-11-04 leak). Bounds every blocking step a
    // handler may take; on expiry it answers 504 and releases its pool slot.
    let handler_deadline_secs: u64 = std::env::var("GPN_HANDLER_DEADLINE_SECS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(30);
    spawn_handler_watchdog(
        handlers_inflight.clone(),
        handler_slots.clone(),
        max_handlers,
    );
    // Handle each request on its OWN thread. Previously the loop handled requests
    // sequentially, so a single blocking handler (e.g. POST /jobs doing a chain
    // RPC, or the OpenAI facade waiting for a job to finish) would wedge EVERY
    // other endpoint — including GET /health. Threading keeps the AP responsive.
    for mut req in server.incoming_requests() {
        let slot = match HandlerSlot::try_acquire(
            &handler_slots,
            &handlers_inflight,
            &handler_ids,
            max_handlers,
        ) {
            Some(s) => s,
            None => {
                // Backpressure: refuse BEFORE spawning. The slot is acquired here
                // in the accept loop, so a saturated pool costs one small 503
                // write and NO thread (the pre-2026-11-04 shape; keep it that
                // way — spawning first was what turned a stall into an fd leak).
                let n = saturated.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                // Rate-limited (1 in 50) but always names the endpoint: a
                // saturation report that does not say WHICH handler is the
                // flood cannot be acted on.
                if n % 50 == 1 {
                    eprintln!(
                        "[ap] {} handler threads all busy — answering 503 for {} {} ({} refused so far, threads={})",
                        max_handlers,
                        req.method(),
                        req.url(),
                        n,
                        process_thread_count()
                    );
                }
                let _ = req.respond(
                    Response::from_string(
                        json!({"error":"busy","detail":"handler pool saturated"}).to_string(),
                    )
                    .with_header(hdr.clone())
                    .with_status_code(503),
                );
                continue;
            }
        };
        let rt = rt.clone();
        let client = client.clone();
        let registry = registry.clone();
        let dialbacks = dialbacks.clone();
        let ap_dialbacks = ap_dialbacks.clone();
        let poll_caps = poll_caps.clone();
        let push_registry = push_registry.clone();
        let account_auth = account_auth.clone(); // AccountResolver (cache-only reads)
        let assign_replay = assign_replay.clone();
        let assign_token_expected = assign_token_expected.clone();
        let reject_log = reject_log.clone();
        let reject_store = reject_store.clone();
        let node_reports = node_reports.clone();
        let assign_store = assign_store.clone();
        let health = health.clone();
        let callback_url = callback_url.clone();
        let hdr = hdr.clone();
        let ap_token = ap_token.clone();
        let listen = listen.clone();
        let denylist = denylist.clone();
        let denylist_path = denylist_path.clone();
        let reports_path = reports_path.clone();
        let hub = hub.clone();
        let pcfg = pcfg.clone();
        std::thread::spawn(move || {
            let slot = slot;
            // The deadline starts when the handler starts, not when it was
            // accepted (tiny_http queues between accept and spawn).
            let deadline = Deadline::after(handler_deadline_secs);
            let url = req.url().to_string();
            let method = req.method().clone();
            let path: Vec<&str> = path_segments(&url);
            // Truncate: `/assignments?...&caps=<whole capability JSON>` is
            // routinely 1.5 KB, and the watchdog's 60 s metrics line quotes the
            // oldest request verbatim — one such line per minute buried the
            // journal it is supposed to make readable.
            slot.note_path(truncate_request_line(&format!(
                "{} /{}",
                method,
                path.join("/")
            )));
            // Refuse an oversized heartbeat from its declared length, BEFORE
            // buffering it. The registry re-checks the actual body too (a liar
            // can omit Content-Length); this only keeps the common case cheap.
            if method == Method::Post
                && path.first() == Some(&"provider")
                && path.get(1) == Some(&"heartbeat")
                && req
                    .body_length()
                    .map(|n| n > MAX_BODY_BYTES)
                    .unwrap_or(false)
            {
                let _ = req.respond(Response::empty(413));
                return;
            }
            // Bound the body BEFORE buffering it (#248). `Content-Length` is
            // only a hint — a liar can omit it or understate it — so the read
            // itself is capped at limit+1 bytes and the overflow is detected
            // from the actual length. This runs before the auth gate on purpose:
            // the exempt routes (`/report`, `POST /result/{id}`,
            // `/provider/heartbeat`) are reachable anonymously, and an
            // oversized body must be refused without being read into memory on
            // any route.
            let body_limit = max_request_bytes(&method, &path);
            if req.body_length().map(|n| n > body_limit).unwrap_or(false) {
                let _ = req.respond(
                    Response::from_string(
                        json!({"error": {"message": format!("request body exceeds {body_limit} bytes"), "type": "gpn_payload_too_large"}})
                            .to_string(),
                    )
                    .with_header(hdr.clone())
                    .with_status_code(413),
                );
                return;
            }
            let mut body = String::new();
            let read = {
                let mut r = req.as_reader().take(body_limit as u64 + 1);
                r.read_to_string(&mut body)
            };
            if read.is_ok() && body.len() > body_limit {
                let _ = req.respond(
                    Response::from_string(
                        json!({"error": {"message": format!("request body exceeds {body_limit} bytes"), "type": "gpn_payload_too_large"}})
                            .to_string(),
                    )
                    .with_header(hdr.clone())
                    .with_status_code(413),
                );
                return;
            }

            // Row 303: whether this caller may see who asked for a job. Loopback
            // and the AP bearer token are the operator path; anyone else is
            // anonymous as far as `GET /job/{id}` is concerned.
            let caller_privileged = caller_is_privileged(
                req.remote_addr().copied(),
                &req.headers()
                    .iter()
                    .map(|h| (h.field.as_str().to_string(), h.value.as_str().to_string()))
                    .collect::<Vec<_>>(),
                &ap_token,
            );

            // Auth gate (non-loopback only).
            if !ap_token.is_empty() {
                let is_loopback = req
                    .remote_addr()
                    .map(|a| a.ip().is_loopback())
                    .unwrap_or(false);
                // `/result/{id}` is the provider→AP result-return channel (item #14);
                // a remote provider holds no user token, so the POST side is exempt
                // from the caller-token gate — instead it is authenticated by the
                // per-job callback token (item #16, finding #2) checked in its handler.
                // The GET side (read the prompt/response) still requires the token.
                let is_result_path = path.first().map(|s| *s == "result").unwrap_or(false);
                let is_result_post = is_result_path && method == Method::Post;
                // `/report` is the abuse-report path — anyone (user/provider/third
                // party) must be able to file one, so it is exempt from the caller
                // token too (design §3). It is content-free.
                let is_report_post =
                    path.first().map(|s| *s == "report").unwrap_or(false) && method == Method::Post;
                // `POST /provider/heartbeat` is the provider→AP signed liveness
                // channel for NAT'd nodes. It cannot carry the user token (a
                // provider holds none); it is authenticated by the sr25519
                // signature over the payload against the account's ON-CHAIN key,
                // checked in the handler.
                let is_provider_heartbeat = method == Method::Post
                    && path.first() == Some(&"provider")
                    && path.get(1) == Some(&"heartbeat");
                // `POST /v1/provenance/{image,audio}` is the PUBLIC verifier
                // (row 302, design §5): the whole point is that anyone can check
                // a suspect artifact without asking us, so it cannot require a
                // caller token. It is read-only and cannot name a requester —
                // the response is a job id (`job_id`) with no identity in it.
                let is_provenance_post = method == Method::Post
                    && path.first() == Some(&"v1")
                    && path.get(1) == Some(&"provenance");
                // Row 446: a node that cannot connect carries no AP token — the
                // report IS the diagnostic, so the route is exempt from the
                // caller-token gate like `/report` and `/provider/heartbeat`.
                let is_node_report_post = method == Method::Post
                    && path.first() == Some(&"api")
                    && path.get(1) == Some(&"node-report");
                let protected = !is_result_post
                    && !is_report_post
                    && !is_provider_heartbeat
                    && !is_provenance_post
                    && !is_node_report_post
                    && (method == Method::Post
                        || is_result_path
                        || path
                            .first()
                            .map(|s| *s == "artifact" || *s == "reports")
                            .unwrap_or(false));
                if protected && !is_loopback {
                    let want = format!("Bearer {ap_token}");
                    let ok = req.headers().iter().any(|h| {
                        (h.field.equiv("Authorization") && h.value.as_str().trim() == want)
                            || (h.field.equiv("X-Api-Key") && h.value.as_str().trim() == ap_token)
                    });
                    if !ok {
                        let _ = req.respond(
                            Response::from_string(json!({"error":"unauthorized"}).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(401),
                        );
                        return;
                    }
                }
            }

            // ── POST /v1/jobs — the task vocabulary surface (row 221) ────────
            // One parser, one dispatcher: the *word* decides which endpoint
            // serves the request, and that endpoint keeps its own validation,
            // moderation, escrow and routing. The legacy OpenAI routes stay as
            // thin adapters over the same job primitives, so there is exactly
            // one job-creation path per kind of work (design
            // docs/design-task-modality-registry.md §5).
            let mut path = path;
            if method == Method::Post && path.as_slice() == ["v1", "jobs"] {
                match gpn_agent::tasks::adapt_v1_jobs(&body) {
                    Ok(a) => {
                        // A word is only servable if some live provider advertises
                        // its capability AND (row 222) if that provider's matrix
                        // can take the pinned model for THAT word: "no provider
                        // for task=speak" is the honest answer, never a route to a
                        // different kind of work (design §2.2 / acceptance 5).
                        // A pin that belongs to another word is the caller's
                        // mistake, so it is a 400, not a 503.
                        let (served, reasons) = {
                            let reg = registry.lock().unwrap();
                            let mut reasons: Vec<String> = Vec::new();
                            let mut served = false;
                            let live = reg.iter().filter(|p| p.last_seen.is_some()).count();
                            for p in reg.iter().filter(|p| p.last_seen.is_some()) {
                                match p.task_matrix.serves(a.word, a.model.as_deref()) {
                                    Ok(()) => {
                                        served = true;
                                        break;
                                    }
                                    Err(why) => {
                                        if !reasons.contains(&why) && reasons.len() < 4 {
                                            reasons.push(why);
                                        }
                                    }
                                }
                            }
                            if !served && reasons.is_empty() {
                                reasons.push(if live == 0 {
                                    "no provider is live".to_string()
                                } else {
                                    format!("no provider advertises task={}", a.word)
                                });
                            }
                            (served, reasons)
                        };
                        if !served {
                            let wrong_word = reasons.iter().find(|r| r.contains("serves task="));
                            let (code, ty) = if wrong_word.is_some() {
                                (400, "gpn_bad_request")
                            } else {
                                (503, "gpn_unavailable")
                            };
                            let message = match wrong_word {
                                Some(r) => r.clone(),
                                None => format!("no provider for task={}", a.word),
                            };
                            let _ = req.respond(
                                Response::from_string(
                                    json!({
                                        "error": {
                                            "message": message,
                                            "type": ty,
                                            "task": a.word,
                                            "model": a.model,
                                            "reasons": reasons,
                                        }
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(code),
                            );
                            return;
                        }
                        eprintln!(
                            "[v1/jobs] task={} model={} -> /{}",
                            a.word,
                            a.model.as_deref().unwrap_or("auto"),
                            a.endpoint.join("/")
                        );
                        body = a.body.to_string();
                        path = a.endpoint.to_vec();
                    }
                    Err(e) => {
                        let (code, msg) = e.status_and_message();
                        let mut out = json!({"error": {
                            "message": msg,
                            "type": if code == 501 { "gpn_not_implemented" } else { "gpn_bad_request" }
                        }});
                        // An unknown word lists the whole vocabulary, so a typo is
                        // self-correcting without reading the docs.
                        if let gpn_agent::tasks::TaskError::UnknownTask(_) = e {
                            out["error"]["valid_tasks"] = json!(gpn_agent::tasks::words());
                        }
                        let _ = req.respond(
                            Response::from_string(out.to_string())
                                .with_header(hdr.clone())
                                .with_status_code(code),
                        );
                        return;
                    }
                }
            }
            let resp = match (&method, path.as_slice()) {
                // GET /assignments — the provider-PULL transport (#46 Phase 1).
                // A provider asks for ITS OWN queued assignments instead of waiting
                // for a push to its (possibly un-reachable) heartbeat port, so a
                // NAT'd / CGNAT home node works with no port forward at all.
                // Bounded long-poll: each request is served on its own thread, so
                // holding it up to `wait` ms (max 25 s) costs nothing elsewhere;
                // it returns the moment there is work. A healthy idle provider
                // therefore makes one request per 25 s.
                (Method::Get, [first, ..]) if *first == "assignments" => {
                    let is_loopback = req
                        .remote_addr()
                        .map(|a| a.ip().is_loopback())
                        .unwrap_or(false);
                    let provider = query_param(&url, "provider")
                        .map(pct_decode)
                        .unwrap_or_default();
                    // Auth: a request SIGNED by the provider's registered
                    // account (the target state), or the legacy shared token
                    // (`GPN_ASSIGN_AUTH=token|both`). Loopback stays exempt so
                    // local providers, tests and monitors keep working.
                    //
                    // Signed pulls exist because `/assignments` returns the
                    // user's prompt: it must be authenticated, and a static
                    // secret living on the AP has no path to a provider on
                    // another machine (measured 2026-11-04: box 1 got 401 on
                    // every poll). The account's on-chain registration is the
                    // authority; nothing caller-supplied is trusted.
                    if !is_loopback {
                        use gpn_agent::assign_auth as aa;
                        let header = |name: &'static str| {
                            req.headers()
                                .iter()
                                .find(|h| h.field.equiv(name))
                                .map(|h| h.value.as_str().trim().to_string())
                                .unwrap_or_default()
                        };
                        let account_hdr = header(aa::H_ACCOUNT);
                        let nonce_hdr = header(aa::H_NONCE);
                        let sig_hdr = header(aa::H_SIG);
                        let token_hdr = header(aa::H_TOKEN);
                        let ts = header(aa::H_TS).parse::<u64>().unwrap_or(0);
                        let creds = aa::Credentials {
                            account: &account_hdr,
                            ts,
                            nonce: &nonce_hdr,
                            sig: &sig_hdr,
                            method: "GET",
                            target: &url,
                            body: body.as_bytes(),
                            token: &token_hdr,
                        };
                        let now = now_secs();
                        // ── Identity FIRST, outside every lock (2026-11-04) ──
                        // This used to be a closure called from INSIDE
                        // `aa::authorize` while `assign_replay` was held, so the
                        // `is_provider_registered` RPC ran under a global mutex.
                        // One 5-minute cache miss then stalled every poller, and
                        // each stalled poll leaked a thread + a CLOSE-WAIT socket
                        // until all 512 slots were gone (~35 min). Now the cache
                        // is read with no lock held, a miss ENQUEUES a refresh on
                        // the background thread and answers a retryable 503 — the
                        // request thread never waits on the chain.
                        let resolved: Option<[u8; 32]> = if creds.has_signature() {
                            match account_auth.resolve_wait(&account_hdr, now, IDENTITY_WAIT) {
                                CachedKey::Hit(k) => k,
                                CachedKey::Miss => {
                                    respond_unknown(req, &hdr, "/assignments");
                                    return;
                                }
                            }
                        } else {
                            // No signature presented: the legacy token path does
                            // not consult the chain at all, so do not require it.
                            None
                        };
                        // Pure in-memory work under the lock now: signature
                        // verify + nonce record. Bounded acquisition, never a
                        // `lock()` that can park forever.
                        // Row 429: the account's authorised PQ key is resolved
                        // here, outside the lock, like the identity lookup. A
                        // miss is `None` (sr25519 path unchanged).
                        let authorised: Option<(u8, u8, Vec<u8>)> = if resolved.is_some() {
                            account_auth.resolve_authorised_wait(&account_hdr, now, IDENTITY_WAIT)
                        } else {
                            None
                        };
                        let result = match lock_bounded(&assign_replay, LOCK_WAIT) {
                            Some(mut replay) => aa::authorize_with_authorised(
                                assign_auth_mode,
                                &creds,
                                now,
                                &assign_token_expected,
                                // Cache-only: cannot block, cannot touch the chain.
                                &mut |_addr: &str| resolved,
                                authorised
                                    .as_ref()
                                    .map(|(s, sl, pk)| (*s, *sl, pk.as_slice())),
                                &mut replay,
                            ),
                            None => {
                                eprintln!(
                                    "[assign] replay cache busy >{}s — refusing pull",
                                    LOCK_WAIT.as_secs()
                                );
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"error":"busy","detail":"replay cache busy"})
                                            .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(503),
                                );
                                return;
                            }
                        };
                        let mut refusal = result.err();
                        if refusal.is_none()
                            && !provider.is_empty()
                            && !aa::same_account(&account_hdr, &provider)
                        {
                            // A registered provider must not read ANOTHER
                            // provider's assignments. Never a bare 401.
                            refusal = Some(aa::AssignAuthError::ProviderMismatch);
                        }
                        if let Some(e) = refusal {
                            log_pull_refusal(&reject_log, &account_hdr, e.reason(), now);
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error":"unauthorized","reason":e.reason()}).to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(e.status_code()),
                            );
                            return;
                        }
                    }
                    if provider.is_empty() {
                        json!({"error": "missing provider"})
                    } else {
                        // #46 Phase 3 step 2: the poll doubles as our heartbeat.
                        // The provider is authenticated (loopback or the shared
                        // token) and sends its own capabilities, so the AP learns
                        // them WITHOUT dialling its `:8093` — the reason a NAT'd
                        // provider could never be routed to before.
                        if let Some(raw) = query_param(&url, "caps") {
                            let decoded = pct_decode(raw);
                            match serde_json::from_str::<Value>(&decoded) {
                                Ok(caps) if caps.is_object() => {
                                    ingest_caps(&poll_caps, &provider, &caps);
                                }
                                Ok(_) => eprintln!(
                                    "[assign] ignoring non-object caps from {}",
                                    pct_decode(&provider)
                                ),
                                Err(e) => eprintln!(
                                    "[assign] ignoring malformed caps from {}: {e}",
                                    pct_decode(&provider)
                                ),
                            }
                        }
                        // ── first-come-first-served (owner rule 2026-11-15) ──
                        // This poll IS the provider asking for the next job. A
                        // poll that may take work joins the back of the waiting
                        // queue (and keeps its place while it waits); the poll's
                        // arrival time is the ONLY ordering used to hand out
                        // work. `take=0` means the
                        // node has decided it cannot serve right now (serving a
                        // job at capacity, GPU locked by a mining seal or another
                        // local workload, operator dashboard set to idle) and
                        // removes it from the queue — the node decides, not us.
                        let take = query_param(&url, "take").map(|v| v != "0").unwrap_or(true);
                        let wait_addr = if provider.starts_with("0x") || provider.starts_with("0X")
                        {
                            hex_to_ss58(&provider).unwrap_or_else(|| provider.clone())
                        } else {
                            provider.clone()
                        };
                        let now_wait = Instant::now();
                        if let Ok(mut ring) = wait_ring().lock() {
                            if take {
                                ring.note_poll(&wait_addr, now_wait);
                            } else {
                                ring.leave(&wait_addr);
                            }
                        }
                        let since: u64 = query_param(&url, "since")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        let wait_ms: u64 = query_param(&url, "wait")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0)
                            .min(25_000)
                            // Never outlive the handler budget: the long poll
                            // must not be the thing that holds the slot past the
                            // request deadline.
                            .min(
                                deadline
                                    .remaining()
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0),
                            );
                        let poll_deadline =
                            std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
                        loop {
                            let leases =
                                collect_leases(&assign_store, &provider, since, MAX_PULL_LEASES);
                            if !leases.is_empty() || std::time::Instant::now() >= poll_deadline {
                                let seq = leases
                                    .iter()
                                    .filter_map(|l| l.get("job_id").and_then(|x| x.as_u64()))
                                    .max()
                                    .unwrap_or(since);
                                break json!({"provider": provider, "seq": seq, "leases": leases});
                            }
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                }
                // GET /pricing — the public rate card. Deliberately no secrets and
                // no chain RPC: it is derived entirely from the immutable config.
                // Cacheable for 60 s so the website can proxy it cheaply.
                (Method::Get, ["pricing"]) => {
                    let f = feed_now();
                    let body = pricing_public_json(&pcfg, f);
                    let cache =
                        Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=60"[..])
                            .unwrap();
                    let _ = req.respond(
                        Response::from_string(body.to_string())
                            .with_header(hdr.clone())
                            .with_header(cache)
                            .with_status_code(200),
                    );
                    return;
                }
                (Method::Get, ["health"]) => {
                    json!({"status":"ok","providers": registry.lock().unwrap().len(),
                        // Settlement policy, so an operator can verify the env
                        // actually took effect without reading the logs.
                        "settlement": {
                            "mode": hub.policy.mode.as_str(),
                            "channel_enabled": hub.enabled,
                            "settle_min_gpn_base_units": hub.policy.min_gpn.to_string(),
                            "settle_min_gpn": hub.policy.min_gpn as f64
                                / gpn_agent::settle_policy::GPN_UNITS as f64,
                            "channel_ttl_blocks": hub.ttl,
                            "channel_settle_secs": hub.settle_secs,
                            "channel_deposit_base_units": hub.deposit.to_string(),
                            "channel_deposit_gpn": hub.deposit as f64
                                / gpn_agent::settle_policy::GPN_UNITS as f64,
                            "channel_close_at_base_units": hub.close_at.to_string(),
                            "channel_close_at_gpn": hub.close_at as f64
                                / gpn_agent::settle_policy::GPN_UNITS as f64,
                        }
                    })
                }
                // Cheap, unauthenticated RTT probe. A client times this GET to measure
                // its OWN round-trip to this access point — used to pick the nearest AP
                // when several are available (item 3, client-side RTT). No chain RPC, no
                // state: safe to hammer.
                (Method::Get, ["ping"]) => {
                    json!({"ok":true, "ap": listen, "t": now_secs()})
                }
                // POST /provider/heartbeat — SIGNED push liveness for a provider
                // that cannot accept inbound connections (NAT/CGNAT). The AP's
                // 5 s `/status` poll stays for public nodes; this is the second,
                // outbound mechanism. Authentication: the payload is signed by
                // the provider's own sr25519 account key, verified against the
                // key of an ON-CHAIN-REGISTERED provider (RPC lookup, cached
                // 5 min). Nothing in the body is trusted before that check.
                (Method::Post, ["provider", "heartbeat"]) => {
                    // Small local macro: `Request::respond` consumes `req`, so
                    // a closure cannot be reused after it. Each error path both
                    // responds and returns.
                    macro_rules! respond_err {
                        ($code:expr, $why:expr) => {{
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": $why}).to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code($code),
                            );
                            return;
                        }};
                    }
                    if body.len() > MAX_BODY_BYTES {
                        respond_err!(413, "body too large");
                    }
                    let now = now_secs();
                    // Parse once: the refusal line (#254) quotes the peer id and
                    // the build the refused node reported, not just its account.
                    let hb_json: Option<Value> = serde_json::from_str::<Value>(&body).ok();
                    let claimed = hb_json
                        .as_ref()
                        .and_then(|v| v.get("address").and_then(|x| x.as_str()))
                        .map(String::from)
                        .unwrap_or_default();
                    // Cheap structural check before touching the chain.
                    match gpn_agent::provider_heartbeat::ss58_to_pubkey(&claimed) {
                        Some(_) => {}
                        None => {
                            respond_err!(400, "invalid ss58 address");
                        }
                    }
                    // On-chain identity is the authority. The cache keeps the
                    // RPC read off the hot path; a negative answer expires
                    // sooner so a just-registered provider is not locked out
                    // for five minutes.
                    let onchain = {
                        // Cache-only, no chain call on the request thread
                        // (2026-11-04). A miss queues the refresh and answers a
                        // retryable 503; the provider's push loop retries in
                        // ~10 s. Previously this was `rt.block_on(...)` inline:
                        // a dropped jsonrpsee oneshot hung the handler forever
                        // and every later push piled up behind it.
                        match account_auth.resolve_wait(&claimed, now, IDENTITY_WAIT) {
                            CachedKey::Hit(k) => k,
                            CachedKey::Miss => {
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({
                                            "error": "unknown",
                                            "reason": "account_lookup_pending",
                                            "retry_after": 2,
                                        })
                                        .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_header(
                                        Header::from_bytes(&b"Retry-After"[..], &b"2"[..]).unwrap(),
                                    )
                                    .with_status_code(503),
                                );
                                return;
                            }
                        }
                    };
                    if onchain.is_none() {
                        // #254: remember WHO was refused and WHAT it reported
                        // before discarding the body. A refusal that loses the
                        // version is why the 5th-machine investigation needed
                        // guesswork between 0.3.64 and 0.3.69.
                        let source_ip = req
                            .remote_addr()
                            .map(|a| a.ip().to_string())
                            .unwrap_or_else(|| "unknown".to_string());
                        remember_rejected_push(
                            &reject_store,
                            &claimed,
                            hb_json.as_ref(),
                            &source_ip,
                            "not a registered provider",
                            now,
                        );
                        // State it once per window, then count. The condition is
                        // unchanged and still refused — only the repetition stops.
                        match reject_log.lock().unwrap().record(&claimed, now) {
                            gpn_agent::provider_heartbeat::RejectNotice::Suppressed => {}
                            gpn_agent::provider_heartbeat::RejectNotice::First => eprintln!(
                                "[push] rejected heartbeat from {}: not a registered provider \
                                 (register it on chain, or point it at the right account; \
                                 further notices at most every {}s)",
                                gpn_agent::provider_heartbeat::abbreviated(&claimed),
                                gpn_agent::provider_heartbeat::REJECT_LOG_INTERVAL_SECS
                            ),
                            gpn_agent::provider_heartbeat::RejectNotice::Summary { suppressed } => {
                                eprintln!(
                                    "[push] still rejecting heartbeats from {}: not a registered \
                                     provider ({} more since the last notice)",
                                    gpn_agent::provider_heartbeat::abbreviated(&claimed),
                                    suppressed
                                )
                            }
                        }
                        // Row 451: the body names the reason AND the action.
                        // A bare "bad signature or unregistered account" told a
                        // stranger's node nothing it could act on — it kept
                        // knocking every 12 s for hours.
                        let _ = req.respond(
                            Response::from_string(unregistered_heartbeat_body().to_string())
                                .with_header(hdr.clone())
                                .with_status_code(403),
                        );
                        return;
                    }
                    let authorised =
                        account_auth.resolve_authorised_wait(&claimed, now, IDENTITY_WAIT);
                    let outcome = push_registry.lock().unwrap().ingest_with_authorised(
                        &body,
                        now,
                        |_| onchain,
                        |_| authorised.clone(),
                    );
                    match outcome {
                        Ok(()) => {
                            let _ = req.respond(Response::empty(204));
                            return;
                        }
                        Err(e) => {
                            // Rate limiting is expected fleet behaviour, not an
                            // incident — stay quiet at info level.
                            if e != gpn_agent::provider_heartbeat::IngestError::RateLimited {
                                let source_ip = req
                                    .remote_addr()
                                    .map(|a| a.ip().to_string())
                                    .unwrap_or_else(|| "unknown".to_string());
                                remember_rejected_push(
                                    &reject_store,
                                    &claimed,
                                    hb_json.as_ref(),
                                    &source_ip,
                                    e.reason(),
                                    now,
                                );
                            }
                            respond_err!(e.status_code(), e.reason());
                        }
                    }
                }
                // GET /network — the LIVE network directory behind /nodes.
                //
                // Answers "who is on the network right now" from the chain
                // (`system_peers` + this node) instead of from the hand-kept
                // seed list. Deduped by peer id, with known-but-offline
                // entries labelled as such and an honest `stale: true` when
                // the RPC read fails (2026-10-30, /nodes showed 3 nodes while
                // the chain saw 4 computers).
                (Method::Get, ["network"]) => {
                    let providers: Vec<gpn_agent::network_directory::DirProvider> = {
                        let reg = registry.lock().unwrap();
                        reg.iter()
                            .map(|p| gpn_agent::network_directory::DirProvider {
                                address: p.address.clone(),
                                peer_id: p.peer_id.clone(),
                                healthy: p.last_seen.is_some(),
                                vram_mb: p.vram_mb,
                                models: p.models.clone(),
                                multiaddrs: p.p2p_multiaddrs.clone(),
                                last_seen_secs: p.last_seen.map(|i| i.elapsed().as_secs()),
                                status_url: p.status_url.clone(),
                                source: p.source.clone(),
                                reachability: p.reachability.clone(),
                                gateway: p.gateway,
                                peers: p.peers,
                                dialback: dialbacks
                                    .lock()
                                    .unwrap()
                                    .get(p.peer_id.as_deref().unwrap_or(""))
                                    .cloned(),
                                ap_dialback: ap_dialbacks
                                    .lock()
                                    .unwrap()
                                    .get(p.peer_id.as_deref().unwrap_or(""))
                                    .cloned(),
                                version: p.version.clone(),
                                git_sha: p.git_sha.clone(),
                                ap_token: p.ap_token.clone(),
                                // Item 253: the chain-stamped fingerprint
                                // label, carried straight from the registry.
                                gpu_info_hash: p.gpu_info_hash.clone(),
                                gpu_verified: p.gpu_verified,
                            })
                            .collect()
                    };
                    let net = gpn_agent::network_registry::load_registry();
                    let mut seeds: Vec<gpn_agent::network_directory::KnownSeed> = Vec::new();
                    // The seeds shipped inside the binary are always part of the
                    // known set — a runtime override of network.json must not be
                    // able to hide them from the public directory.
                    for ma in gpn_agent::chainspec::canonical_bootnodes() {
                        seeds.push(gpn_agent::network_directory::KnownSeed {
                            multiaddr: ma,
                            source: "compiled-in".into(),
                        });
                    }
                    for ma in &net.bootnodes {
                        seeds.push(gpn_agent::network_directory::KnownSeed {
                            multiaddr: ma.clone(),
                            source: "registry".into(),
                        });
                    }
                    for s in &net.bootstrap_seeds {
                        if let Some(ma) = bootstrap_seed_multiaddr(s) {
                            seeds.push(gpn_agent::network_directory::KnownSeed {
                                multiaddr: ma,
                                source: "bootstrap-seed".into(),
                            });
                        }
                    }
                    for p in &providers {
                        for ma in &p.multiaddrs {
                            seeds.push(gpn_agent::network_directory::KnownSeed {
                                multiaddr: ma.clone(),
                                source: "provider".into(),
                            });
                        }
                    }
                    let (live, self_id) =
                        chain_or_504!(deadline, &rt, req, hdr, "GET /network", async {
                            let live = client.system_peers().await;
                            let me = client.system_local_peer_id().await.ok();
                            (live, me)
                        });
                    // W50: the chain's own provider registry — a different fact
                    // from "this access point has seen a heartbeat". Bounded like
                    // every other chain read; `None` (timeout) or `Err` publishes
                    // `chain_registered: null`, never "nobody is registered".
                    let onchain = deadline.block(&rt, client.list_registered_providers());
                    let ts = gpn_agent::join::iso8601(now_secs());
                    // The network's own dial port breaks ties between several
                    // machines behind one egress that the AP cannot verify
                    // (same-egress). It is read from the shipped bootnodes.
                    let canonical_port = gpn_agent::network_registry::load_registry()
                        .bootnodes
                        .first()
                        .and_then(|ma| gpn_agent::network_directory::tcp_port_of(ma))
                        .unwrap_or(30333);
                    let mut net = gpn_agent::network_directory::build_full(
                        &ts,
                        self_id.as_deref(),
                        live,
                        &providers,
                        &seeds,
                        onchain,
                        canonical_port,
                    );
                    // Row 446: nodes that reported "cannot connect" ride along,
                    // so `/nodes` can label them instead of showing nothing.
                    let reports: Vec<Value> =
                        node_reports.lock().map(|s| s.clone()).unwrap_or_default();
                    if !reports.is_empty() {
                        net["node_reports"] = json!(reports);
                    }
                    net
                }
                // GET /account/{ss58} — a read-only balance read (item #211 (b)).
                // The item's requirement is "an operator on another machine can
                // read their balance without SSH-ing in and without exposing the
                // node's loopback dashboard": the AP is already the public
                // surface (it serves /v1/chat/completions, /jobs, /providers
                // through the same tunnel), so the answer belongs here. Public
                // by design — a balance is chain data — and read-only: it
                // touches no ledger, no store and no escrow.
                (Method::Get, ["account", who]) => {
                    let addr = pct_decode(who);
                    let read = chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "account",
                        client.get_account_info_result(&addr)
                    );
                    account_balance_json(&addr, read)
                }
                (Method::Get, ["providers"]) => {
                    let reg = registry.lock().unwrap();
                    providers_payload(&reg)
                }
                // -- GET /api/referrals — an operator's OWN count (row 226) --------------
                //
                // Attribution is operator-only (design docs/design-referral-codes.md §4b):
                // the registry is keyed by referee address, so exposing it would publish
                // other people's machines. A caller proves ownership of the code with an
                // sr25519 signature over `gpn-referrals-v1|<code>` made by the wallet the
                // code derives from; every failure is a plain 401, so a stranger cannot
                // use this route to probe whether a code exists. The answer carries a
                // count and timestamps only — never an address. The whole registry is
                // available to the admin only as `gpn-referrals --all` on this host.
                // GET /api/finality — settlement as DEPTH (#240) -----------------
                //
                // This chain has no finality gadget, so `chain_getFinalizedHead`
                // is genesis forever. A caller asking "is this block final?" gets
                // a truthful answer — "there is no final head; settle at 288
                // blocks" — instead of a genesis hash dressed up as finality.
                // Static by design: it must answer even when the chain RPC is
                // down, because it describes the protocol, not the tip.
                (Method::Get, ["api", "finality"]) => gpn_agent::network_directory::finality_doc(),
                // GET /api/rejected — the last N refused heartbeat identities
                // (item #254): account, peer id, the build it reported, the
                // source address, and why it was refused. This is public on the
                // same basis as `/providers` (accounts and dialable endpoints
                // are already public on chain); it exists so "which build is
                // that machine running" does not need a login to the box.
                (Method::Get, ["api", "rejected"]) => {
                    let rows: Vec<Value> = reject_store
                        .lock()
                        .map(|s| {
                            s.snapshot()
                                .iter()
                                .map(|r| serde_json::to_value(r).unwrap_or(json!({})))
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({
                        "rejected": rows,
                        "count": rows.len(),
                        "note": "a version of null means the refused build was too old to say"
                    })
                }
                // Row 446 — the connect-reports the AP has received (newest
                // last). Public like `/api/rejected`: the dashboard's `/nodes`
                // reads it to show "reported: cannot connect".
                (Method::Get, ["api", "node-report"]) => {
                    let rows: Vec<Value> =
                        node_reports.lock().map(|s| s.clone()).unwrap_or_default();
                    json!({"reports": rows, "count": rows.len()})
                }
                (Method::Get, ["api", "referrals"]) => {
                    let code = query_param(&url, "code")
                        .map(pct_decode)
                        .unwrap_or_default();
                    let sig = query_param(&url, "sig").map(pct_decode).unwrap_or_default();
                    let supplied = query_param(&url, "addr")
                        .map(pct_decode)
                        .unwrap_or_default();
                    let reg =
                        gpn_agent::referral::load_registry(&gpn_agent::referral::registry_path());
                    // `addr` is optional: the registry already knows the REFERRER's
                    // address (`derived_from`) for every credited entry, so a normal
                    // operator needs to send only code + sig. A brand-new code with no
                    // referrals has no such entry, so its owner names the wallet.
                    let candidates: Vec<String> = if supplied.trim().is_empty() {
                        gpn_agent::referral::addresses_for_code(&reg, &code)
                    } else {
                        vec![supplied]
                    };
                    let mut why = String::from("signature does not verify for that wallet");
                    let mut verified: Option<String> = None;
                    for a in &candidates {
                        // Row 429: a rekeyed wallet signs with its on-chain
                        // authorised ML-DSA-65 key; this route is rare, so
                        // the read is taken inline (bounded by the deadline).
                        let authorised: Option<(u8, u8, Vec<u8>)> = deadline
                            .block(&rt, async {
                                let account = gpn_agent::provider_heartbeat::ss58_to_pubkey(a)?;
                                gpn_agent::pq::fetch_authorised_key(client.endpoint(), &account)
                                    .await
                                    .ok()
                                    .flatten()
                            })
                            .flatten();
                        match gpn_agent::referral::verify_count_request_with_authorised(
                            &code,
                            a,
                            &sig,
                            authorised
                                .as_ref()
                                .map(|(s, sl, pk)| (*s, *sl, pk.as_slice())),
                        ) {
                            Ok(c) => {
                                verified = Some(c);
                                break;
                            }
                            Err(e) => why = e,
                        }
                    }
                    match verified {
                        Some(compact) => {
                            let view = gpn_agent::referral::count_for_code(&reg, &compact);
                            println!(
                                "[referrals] count served for {} ({} referred)",
                                view.r#code, view.referred
                            );
                            json!(view)
                        }
                        None => json!({
                            "error": "unauthorized",
                            "message": why,
                            "_status": 401
                        }),
                    }
                }
                (Method::Get, ["mode"]) => json!({
                    "hot_wallet_enabled": allow_hot_wallet,
                    "mode": if allow_hot_wallet { "testnet_free_ai" } else { "mainnet_client_signed" },
                    "note": if allow_hot_wallet {
                        "testnet: the access point pays for jobs (free AI); callers may also sign with their own wallet via POST /route/{id}"
                    } else {
                        "mainnet: POST /jobs is disabled — sign the job with YOUR wallet and POST /route/{id}"
                    }
                }),
                // ── Abuse & safety: report path + ban lists (item #22, step 4) ────
                // Anyone may file a report; it is recorded content-free (target +
                // category only — NEVER the prompt/response text, design §5).
                // ── Row 302 — public provenance detection (design §5) ────────
                // Anonymous by design; see `provenance_probe` for the status
                // contract (400/413/429/503 are never a verdict about the file).
                (Method::Post, ["v1", "provenance", "image"]) => {
                    let (code, mut v) = provenance_probe(&body, gpn_agent::provenance::Kind::Image);
                    v["_status"] = json!(code);
                    v
                }
                (Method::Post, ["v1", "provenance", "audio"]) => {
                    let (code, mut v) = provenance_probe(&body, gpn_agent::provenance::Kind::Audio);
                    v["_status"] = json!(code);
                    v
                }
                // ── Row 304 — the accountability intake (design §8.1) ─────────
                // Anyone may report an artifact (§8.1: the intake is what makes
                // the mark answerable). The reply carries a report id, the
                // detection verdict and the job id when the mark verified —
                // never an identity: resolution is the operator's, on /abuse/evidence.
                (Method::Post, ["v1", "abuse", "report"]) => {
                    let (code, mut v) = abuse_intake(&body);
                    v["_status"] = json!(code);
                    v
                }

                // Operator-only: the signed evidence package for a reported job.
                // Resolution of identity lives here and nowhere else (design §8:
                // admin-only, no public API exposes it).
                (Method::Get, ["abuse", "evidence", id]) => {
                    if !caller_privileged {
                        json!({ "_status": 403,
                            "error": "the job-to-account mapping is operator-only; see https://gpncoin.ai/abuse" })
                    } else {
                        let reports = gpn_agent::abuse::read_artifact_reports(
                            &gpn_agent::abuse::artifact_reports_path(),
                        );
                        // `id` is either a report id or a job id.
                        let job_id: Option<u64> = match gpn_agent::abuse::lookup_artifact_report(
                            &gpn_agent::abuse::artifact_reports_path(),
                            id,
                        ) {
                            Some(r) => r.job_id,
                            None => id.parse::<u64>().ok(),
                        };
                        let report_ids: Vec<String> = reports
                            .iter()
                            .filter(|x| job_id.map(|j| x.job_id == Some(j)).unwrap_or(false))
                            .map(|x| x.report_id.clone())
                            .collect();
                        match job_id.and_then(|j| {
                            gpn_agent::abuse::lookup_job(&gpn_agent::abuse::registry_path(), j)
                        }) {
                            None => json!({ "_status": 404,
                                "error": "no accountability record for that report or job id" }),
                            Some(rec) => {
                                let requestor = match chain_or_504!(
                                    deadline,
                                    &rt,
                                    req,
                                    hdr,
                                    "chain JobState",
                                    client.get_job_state(rec.job_id)
                                ) {
                                    Some((_, _, req_, _)) => req_,
                                    None => None,
                                };
                                let mut pkg = gpn_agent::abuse::evidence_package(
                                    &rec,
                                    requestor.as_deref(),
                                    env!("CARGO_PKG_VERSION"),
                                    &report_ids,
                                    gpn_agent::abuse::now_secs(),
                                );
                                // Signed with the GPN release key, so the export
                                // verifies against the key every node trusts.
                                let key_path = std::env::var("GPN_RELEASE_KEY_PATH")
                                    .unwrap_or_else(|_| {
                                        format!(
                                            "{}/.openclaw/credentials/gpn-release-key.txt",
                                            std::env::var("HOME").unwrap_or_else(|_| ".".into())
                                        )
                                    });
                                let secret =
                                    std::fs::read_to_string(&key_path).ok().and_then(|s| {
                                        s.lines()
                                            .map(|l| l.trim())
                                            .find(|l| {
                                                !l.is_empty()
                                                    && !l.starts_with('#')
                                                    && l.len() >= 64
                                                    && l.chars().all(|c| c.is_ascii_hexdigit())
                                            })
                                            .map(|l| l.to_string())
                                    });
                                match secret {
                                    None => json!({ "_status": 503,
                                        "error": format!("the release key is not readable at {key_path}; nothing was signed"),
                                        "package": pkg }),
                                    Some(sk) => {
                                        match gpn_agent::abuse::sign_evidence(&mut pkg, &sk) {
                                            Ok(()) => json!(pkg),
                                            Err(e) => json!({ "_status": 500,
                                            "error": format!("could not sign the export: {e}") }),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                (Method::Post, ["report"]) => {
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let kind = v
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("account")
                        .to_string();
                    let target = v
                        .get("target")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let category = v
                        .get("category")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    let reason = v
                        .get("reason")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    let source = req
                        .remote_addr()
                        .map(|a| a.ip().to_string())
                        .unwrap_or_else(|| "unknown".into());
                    let rep = gpn_agent::abuse::Report {
                        report_id: gpn_agent::abuse::new_report_id(),
                        ts: gpn_agent::abuse::now_secs(),
                        kind,
                        target,
                        category,
                        reason,
                        source: Some(source),
                    };
                    match rep.validate() {
                        Err(e) => json!({"ok": false, "error": e}),
                        Ok(()) => match gpn_agent::abuse::append_report(&reports_path, &rep) {
                            Ok(()) => {
                                eprintln!(
                                    "[abuse] report {} kind={} category={} (recorded)",
                                    rep.report_id,
                                    rep.kind,
                                    rep.category.as_deref().unwrap_or("-")
                                );
                                json!({"ok": true, "report_id": rep.report_id})
                            }
                            Err(e) => {
                                json!({"ok": false, "error": format!("could not record report: {e}")})
                            }
                        },
                    }
                }
                // Operator view of recent reports (token-gated on non-loopback via
                // the `reports` entry in the auth gate). Content-free.
                (Method::Get, ["reports"]) => {
                    let reports = gpn_agent::abuse::read_reports(&reports_path, 50);
                    json!({"count": reports.len(), "reports": reports})
                }
                // ── Home-page job applications ───────────────────────────────────
                // The Worker (gpncoin.ai/api/join) is the only intended caller: it
                // validates, rate-limits and honeypots on its side, then proxies
                // here so the application is DURABLY stored (~/.gpn/join-applications.jsonl)
                // and announced in Discord. `X-Forwarded-For` is honoured only
                // because this POST is token-gated for non-loopback callers — the
                // header comes from our own Worker, not the applicant.
                // Row 446 — a node that cannot connect reports itself here.
                // Accepts the connect-report JSON (`schema` + `trigger` are the
                // contract); appends a line to `<prefix>/node-reports.jsonl`
                // and keeps the newest 200 in memory for `GET /api/node-report`.
                (Method::Post, ["api", "node-report"]) => {
                    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let shape_ok = v.is_object()
                        && v.get("schema").and_then(|x| x.as_u64()).is_some()
                        && v.get("trigger").and_then(|x| x.as_str()).is_some();
                    if !shape_ok {
                        json!({"_status": 400, "error": {"message": "expected a connect-report JSON object with schema + trigger", "type": "gpn_bad_request"}})
                    } else {
                        eprintln!(
                            "[node-report] trigger={} account={} version={} peers_seen={} base={}",
                            v["trigger"].as_str().unwrap_or("?"),
                            v["account"].as_str().unwrap_or("?"),
                            v["node_version"].as_str().unwrap_or("?"),
                            v["peers_seen"].as_u64().unwrap_or(0),
                            v["base_path"].as_str().unwrap_or("?"),
                        );
                        let mut rec = v;
                        rec["received_at"] = json!(now_secs());
                        append_node_report(&rec);
                        let mut g = node_reports.lock().unwrap();
                        g.push(rec);
                        if g.len() > 200 {
                            let drop_n = g.len() - 200;
                            g.drain(..drop_n);
                        }
                        json!({"ok": true, "received": g.len()})
                    }
                }
                (Method::Post, ["join"]) => {
                    let peer = req
                        .remote_addr()
                        .map(|a| a.ip().to_string())
                        .unwrap_or_else(|| "unknown".into());
                    let fwd = req
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("X-Forwarded-For"))
                        .and_then(|h| h.value.as_str().split(',').next())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    join_submission(&body, fwd.as_deref().unwrap_or(&peer))
                }
                // Operator ban/unban (item #22, step 4). POST => token-gated.
                (Method::Post, ["admin", "ban"]) => {
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let action = v
                        .get("action")
                        .and_then(|x| x.as_str())
                        .unwrap_or("ban")
                        .to_string();
                    let kind = v
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("account")
                        .to_string();
                    let value = v
                        .get("value")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let valid_kind = ["account", "provider", "ip"].contains(&kind.as_str());
                    if value.is_empty() || !valid_kind {
                        json!({"ok": false, "error": "need {action: ban|unban, kind: account|provider|ip, value}"})
                    } else {
                        let mut d = denylist.lock().unwrap();
                        let changed = match action.as_str() {
                            "unban" | "remove" => d.remove(&kind, &value),
                            _ => match kind.as_str() {
                                "account" => d.add_account(&value),
                                "provider" => d.add_provider(&value),
                                "ip" => d.add_ip(&value),
                                _ => false,
                            },
                        };
                        let total = d.accounts.len() + d.providers.len() + d.ips.len();
                        match d.save(&denylist_path) {
                            Ok(()) => {
                                eprintln!(
                                "[abuse] {action} {kind}={value} (changed={changed}, {total} total bans)"
                            );
                                json!({"ok": true, "action": action, "kind": kind, "value": value,
                                   "changed": changed, "total_bans": total})
                            }
                            Err(e) => {
                                json!({"ok": false, "error": format!("could not persist denylist: {e}")})
                            }
                        }
                    }
                }
                // ── OpenAI-compatible facade ─────────────────────────────────────
                // Item 4: the public catalogue is a shop window. Fine-tune
                // artifacts (`tuned-<job>`), toy models (`stories260K`, <0.3B)
                // and anything unvetted are served internally if asked for by
                // name, but they are not listed here. GPN_PUBLIC_MODELS (CSV)
                // replaces the allowlist when an operator wants to publish more.
                (Method::Get, ["v1", "models"]) => {
                    let reg = registry.lock().unwrap();
                    // Item #149: publish only models this fleet can actually
                    // ROUTE (health + funding + capability + VRAM fit + pull),
                    // not the union of every row's `models[]`.
                    let mut ids = catalogue_models(&reg);
                    if ids.is_empty() {
                        // Never leave an empty catalogue: clients call
                        // /v1/models before anything else and treat [] as an
                        // outage. Nothing is routable, so fall back to the
                        // allowlisted union of every row (the pre-#149 answer):
                        // an honest "this is what the network advertises", and
                        // every request 503s with its per-candidate reasons
                        // either way.
                        let mut all = gpn_agent::models::filter_public_models(
                            reg.iter().flat_map(|p| p.models.clone()),
                        );
                        all.sort();
                        all.dedup();
                        if all.is_empty() {
                            all.push("llama3.2:1b".into());
                        }
                        ids = all;
                    }
                    json!({"object":"list", "data": ids.iter().map(|m| json!({
                    "id": m, "object": "model", "owned_by": "gpn"
                })).collect::<Vec<_>>()})
                }
                // GET /v1/tasks — the word list, with what the *live* network can
                // serve right now (row 221). Generated from the registry, so the
                // website and the docs cannot drift from the providers (rows
                // 219/220); `served` is measured, not declared.
                (Method::Get, ["v1", "tasks"]) => {
                    let reg = registry.lock().unwrap();
                    // Row 222: the words come from each provider's own matrix —
                    // a box that declared `tasks` contributes exactly those, and
                    // a legacy box contributes the words its capabilities imply.
                    let mut caps: Vec<String> = reg
                        .iter()
                        .filter(|p| p.last_seen.is_some())
                        .flat_map(|p| p.task_matrix.capabilities.clone())
                        .map(|c| c.trim().to_string())
                        .filter(|c| !c.is_empty())
                        .collect();
                    caps.sort();
                    caps.dedup();
                    let mut view = gpn_agent::tasks::tasks_json(&caps);
                    // ...and the words the matrix itself names, so a declared
                    // task that no capability string covers is not lost.
                    let mut declared: Vec<&'static str> = reg
                        .iter()
                        .filter(|p| p.last_seen.is_some())
                        .flat_map(|p| p.task_matrix.tasks.clone())
                        .collect();
                    declared.sort();
                    declared.dedup();
                    view["network_tasks"] = json!(declared);
                    view
                }
                (Method::Post, ["v1", "chat", "completions"]) => {
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let model = v
                        .get("model")
                        .and_then(|x| x.as_str())
                        .unwrap_or("auto")
                        .to_string();
                    let stream = v.get("stream").and_then(|x| x.as_bool()).unwrap_or(false);
                    // Item #63: honour the caller's output allowance instead of a
                    // hard-coded 512 (which also capped the model, not just the bill).
                    let chat_max_tokens = chat_max_tokens(&v);
                    // Item #37: resolve the prompt from OpenAI `messages[]`/`system` **or** a
                    // top-level `prompt`/`input` (llama.cpp / Ollama-style clients pointed at
                    // this facade send those), and refuse a body with no usable prompt BEFORE
                    // any create — otherwise the flat prompt degrades to the bare `"assistant:"`
                    // suffix, a nonsense job is created, routed and paid, and the caller gets
                    // HTTP 200 with an off-topic answer (the item-#24 orphan class, one layer up).
                    let prompt = match resolve_job_prompt(&v) {
                        Some(p) => p,
                        None => {
                            let r = Response::from_string(json!({
                                "error": {"message": "missing prompt: send messages[] (OpenAI) or prompt/input", "type": "gpn_error"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(400);
                            let _ = req.respond(r);
                            return;
                        }
                    };
                    // Abuse guardrail (item #22): moderate the prompt at the AP, the
                    // user-facing chokepoint, BEFORE any on-chain create or routing.
                    if let Some(cat) = moderation_block(&prompt) {
                        let r = Response::from_string(json!({
                        "error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}
                    }).to_string()).with_header(hdr.clone()).with_status_code(451);
                        let _ = req.respond(r);
                        return;
                    }
                    if !allow_hot_wallet {
                        let r = Response::from_string(json!({
                        "error": {"message": "hot-wallet inference is disabled on this access point (mainnet)", "type": "gpn_error"}
                    }).to_string()).with_header(hdr.clone()).with_status_code(403);
                        let _ = req.respond(r);
                        return;
                    }
                    // route to a provider — resolve/validate the model FIRST so we
                    // never create a job for a model no provider can serve (those
                    // orphaned Pending jobs saturate the global MaxActiveJobs cap).
                    let reg = registry.lock().unwrap().clone();
                    let model = match resolve_requested_model(&reg, &model) {
                        Ok(m) => m,
                        Err(e) => {
                            // Empty registry = starting up, not "bad model name".
                            let (code, msg) = model_resolution_status(&reg, &e);
                            let kind = if code == 503 {
                                "gpn_unavailable"
                            } else {
                                "gpn_error"
                            };
                            let mut r = Response::from_string(
                                json!({"error": {"message": msg, "type": kind}}).to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(code);
                            if code == 503 {
                                r = r.with_header(retry_after_header());
                            }
                            let _ = req.respond(r);
                            return;
                        }
                    };
                    // One shared candidate pipeline for every AI request (item
                    // #70); the first entry is what the on-chain/passthrough path
                    // uses, the whole list feeds the channel failover below.
                    let needs = RouteNeeds {
                        model: model.clone(),
                        ..Default::default()
                    };
                    // The *client* may name a mode (`channel` / `settle` /
                    // `onchain` / `passthrough`); otherwise the AP's value-based
                    // policy decides once the price is known (below). Channels
                    // exist between this AP and one provider, so batching is the
                    // AP operator's call, not the end user's.
                    let explicit_mode = v
                        .get("mode")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_ascii_lowercase());
                    // Row 450 (owner 2026-12-30 09:44): local-first. A caller on
                    // this machine's own access point gets this computer's GPU
                    // when it is free (unbilled, direct /infer); when it is busy
                    // or idle-moded the request takes the network path and is
                    // priced in GPN. The local provider's own `take=1` poll is
                    // the "free" signal — see `local_first_in_ring`.
                    let raw_candidates = route_candidates(&reg, JobKind::Text, &needs);
                    let caller_local = req
                        .remote_addr()
                        .map(|a| caller_is_local(&a.ip()))
                        .unwrap_or(false);
                    let local_first =
                        local_first_choice(explicit_mode.as_deref(), caller_local, &raw_candidates);
                    // Capability filter, then first-come-first-served: the
                    // provider whose pull poll arrived first is `candidates[0]`.
                    // A local-first request skips the queue: it is served by
                    // this box's own GPU and must not consume a queue turn.
                    let candidates = match &local_first {
                        Some(addr) => {
                            let mut v = raw_candidates;
                            if let Some(pos) = v
                                .iter()
                                .position(|c| c.provider.address.eq_ignore_ascii_case(addr))
                            {
                                let c = v.remove(pos);
                                v.insert(0, c);
                            }
                            v
                        }
                        None => fcfs_order(raw_candidates),
                    };
                    // Item 272: after an update restart the box is up and polling
                    // long before its model is in VRAM, so the first request paid a
                    // ~13 s load inside the caller's own 10 s budget and timed out
                    // (measured 2026-11-25 09:14–09:15 PT: two `exit 28` at 10 s,
                    // then 0.193 s). Answer the transient state for what it is —
                    // a distinct, retryable `503` — instead of making a stranger's
                    // first job look like a broken network.
                    if all_candidates_warming(&candidates) {
                        println!(
                            "[route] not ready: every candidate for {model} is inside its warm-up \
                             window — answering 503 with Retry-After {PROVIDER_WARMING_RETRY_AFTER}s"
                        );
                        let r = Response::from_string(
                            json!({
                                "error": {
                                    "message": format!(
                                        "provider is loading {model} after a restart; retry shortly"
                                    ),
                                    "type": "gpn_warming",
                                    "retry_after": PROVIDER_WARMING_RETRY_AFTER,
                                }
                            })
                            .to_string(),
                        )
                        .with_header(hdr.clone())
                        .with_header(
                            Header::from_bytes(
                                &b"Retry-After"[..],
                                PROVIDER_WARMING_RETRY_AFTER.as_bytes(),
                            )
                            .expect("static header"),
                        )
                        .with_status_code(503);
                        let _ = req.respond(r);
                        return;
                    }
                    let (provider, needs_pull) = match candidates.first() {
                        Some(c) => (c.provider.clone(), c.needs_pull),
                        None => {
                            let r = Response::from_string(json!({
                            "error": {"message": "no compatible provider online", "type": "gpn_error"}
                        }).to_string()).with_header(hdr.clone()).with_status_code(503);
                            let _ = req.respond(r);
                            return;
                        }
                    };
                    // ── payment policy ─────────────────────────────────────
                    let mut text = String::new();
                    let mut usage: Option<(u32, u32)> = None;
                    let mut channel_meta: Option<(u64, u64, u128, u128, u128)> = None;
                    // ── rate card for this request ─────────────────────────
                    // Throughput model: ONE global buyer price per token, converted
                    // from USD at the cached GPN price. Market model (legacy): the
                    // old fleet-average market rental. Input is billed at
                    // `GPN_INPUT_RATE_FRAC` × the output rate, and escrow covers
                    // `prompt_tokens×frac + max_tokens` output-equivalents.
                    let feed = feed_now();
                    let prompt_tokens = gpn_agent::pricing::estimate_prompt_tokens(&prompt);
                    let usd_per_token_out = match pcfg.model {
                        pricing::PricingModel::Throughput => pcfg.price_per_token_out(),
                        pricing::PricingModel::Market => {
                            let params_b = params_b_for(&model);
                            let reg = registry.lock().unwrap().clone();
                            let live: Vec<&Provider> =
                                reg.iter().filter(|p| p.last_seen.is_some()).collect();
                            let tok_per_s = if live.is_empty() {
                                roofline_tok_per_s(165.0, 250.0, params_b)
                            } else {
                                live.iter()
                                    .map(|p| {
                                        roofline_tok_per_s(p.gflops as f64, p.mem_bw_gbps, params_b)
                                    })
                                    .sum::<f64>()
                                    / live.len() as f64
                            };
                            pcfg.legacy_price_per_token_out(feed.market_hr, tok_per_s, feed.util)
                        }
                    };
                    let chat_price_per_token =
                        pcfg.gpn_per_token(usd_per_token_out, feed.token_price_usd);
                    let escrow_units = pcfg.escrow_token_units(prompt_tokens, chat_max_tokens);
                    // Single-rate pallet approximation for the on-chain path; the
                    // channel path carries the ceiling as an exact amount.
                    let (onchain_rate, onchain_cap) = pcfg.onchain_rate_and_cap(
                        chat_price_per_token,
                        prompt_tokens,
                        chat_max_tokens,
                    );
                    // ── value-based routing ────────────────────────────────────
                    // Job value = the escrow ceiling the request would lock: the
                    // thing we are about to be paid for. (The final charge is
                    // unknown until the model finishes, so the quote is the only
                    // honest input at decision time.)
                    let price = chat_price_per_token.saturating_mul(escrow_units as u128);
                    let (route, why) = if local_first.is_some() {
                        (
                            gpn_agent::settle_policy::Route::Passthrough,
                            gpn_agent::settle_policy::Reason::LocalFirst,
                        )
                    } else {
                        hub.policy.decide(explicit_mode.as_deref(), price)
                    };
                    if let Some(addr) = &local_first {
                        println!(
                            "[routing] local-first: {addr} is this node's own GPU and is free — \
                             serving without charge (no escrow, no chain job)"
                        );
                    }
                    if routing_debug() {
                        eprintln!(
                            "[routing] {} (value={} base units, threshold={}, mode={}, channel={}) → {}",
                            why.as_str(),
                            price,
                            hub.policy.min_gpn,
                            hub.policy.mode.as_str(),
                            if hub.enabled { "yes" } else { "no" },
                            route.as_str()
                        );
                    }
                    let passthrough = route == gpn_agent::settle_policy::Route::Passthrough;
                    // ── off-chain escrow (channel) fast path ───────────────
                    // The AP signs a channel state update, the provider runs the
                    // job and returns a signed result; zero extrinsics and zero
                    // block waits. Falls through to the on-chain path ONLY when
                    // nothing could have been paid (`NotAttempted`); an
                    // ambiguous failure (assignment possibly accepted) must not
                    // retry on-chain or the caller would pay twice.
                    if route == gpn_agent::settle_policy::Route::Channel {
                        // Item #63: hand the provider the per-token rates so it
                        // settles at `min(actual usage, price)` and the unused
                        // ceiling is never charged. `price` stays the hard cap.
                        let billing = gpn_agent::hub_channel::BillingRates {
                            in_rate: (chat_price_per_token as f64
                                * pcfg.input_rate_frac.clamp(0.0, 1.0))
                            .round() as u128,
                            out_rate: chat_price_per_token,
                        };
                        let _t0 = std::time::Instant::now();
                        let outcome = failover("chat", &candidates, |cand| {
                            gpn_agent::hub_ap::try_channel_job_billed_ex(
                                &hub,
                                &rt,
                                Some(&client),
                                &cand.address,
                                &cand.status_url,
                                &model,
                                &prompt,
                                chat_max_tokens,
                                price,
                                Some(billing),
                            )
                        });
                        match outcome {
                            Failover::Served {
                                value: out,
                                attempted,
                                provider,
                                ..
                            } => {
                                // Per-job attribution (2026-11-15): which provider
                                // actually served this request, so fairness is
                                // provable from the AP log alone.
                                println!(
                                    "[chat] served by {} — channel settle: job {} on channel {} in {} ms \
                                     (attempt {})",
                                    provider.address,
                                    out.job_id,
                                    out.channel_id,
                                    _t0.elapsed().as_millis(),
                                    attempted
                                );
                                text = out.text;
                                usage = out.usage;
                                channel_meta = Some((
                                    out.channel_id,
                                    out.job_id,
                                    out.balance_provider,
                                    out.charge,
                                    price,
                                ));
                            }
                            Failover::Exhausted { reasons } => {
                                // Every candidate refused before doing any work,
                                // so nothing was paid. Same fallback as before:
                                // the on-chain escrow path (which routes to the
                                // first candidate) is still a valid attempt.
                                eprintln!(
                                    "[chat] every channel candidate refused ({}); falling back to on-chain escrow: {}",
                                    reasons.len(),
                                    reasons.join("; ")
                                );
                            }
                            Failover::Ambiguous { reason, attempted } => {
                                let r = Response::from_string(
                                    json!({
                                        "error": {
                                            "message": format!("channel settlement failed ambiguously after {attempted} attempt(s): {reason}; not retrying on-chain to avoid a double charge"),
                                            "type": "gpn_error"
                                        }
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(502);
                                let _ = req.respond(r);
                                return;
                            }
                        }
                    }
                    let channel_done = channel_meta.is_some();
                    // Fast AP path (GPN_FAST_AP, default ON): report the predicted id as soon
                    // as the pool accepts (no block wait). With the flag off we still submit
                    // through the same stream (one nonce authority) but wait for inclusion and
                    // return the id the chain actually assigned.
                    let fast_ap = fast_ap_enabled();
                    // Preserve the create failure reason instead of discarding it.
                    let mut create_err: Option<String> = None;
                    let (created, id) = if passthrough || channel_done {
                        (false, channel_meta.map(|c| c.1).unwrap_or(0u64))
                    } else {
                        // create + route (hot wallet pays). Id comes from a process-local
                        // allocator so concurrent requests never predict the same job id.
                        // `_create_guard` serializes the create so exactly one is in flight.
                        let _create_guard = lock_or_503!(&CREATE_LOCK, req, hdr, "job create lock");
                        // NextJobId is the id the create will take. An UNREADABLE counter must
                        // never be treated as 0: the pre-fix silent 0 allocated job id 0,
                        // reported `next: 0` on a chain with ~6000 jobs, and mislabelled the
                        // caller's job (change-log 2026-10-20 15:1x). Refuse instead.
                        let next_before = match chain_or_504!(
                            deadline,
                            &rt,
                            req,
                            hdr,
                            "chain NextJobId",
                            client.try_get_next_job_id()
                        ) {
                            Some(n) => n,
                            None => {
                                let r = Response::from_string(
                                    json!({"error": {"message": "chain unavailable: cannot read NextJobId", "type": "gpn_error"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(503);
                                let _ = req.respond(r);
                                return;
                            }
                        };
                        let workload_hash = {
                            use sha2::{Digest, Sha256};
                            let mut h = Sha256::new();
                            h.update(now_secs().to_le_bytes());
                            h.update(prompt.as_bytes());
                            let mut o = [0u8; 32];
                            o.copy_from_slice(&h.finalize());
                            o[0] |= 1;
                            o
                        };
                        // Serialized by `_create_guard`: exactly ONE create is in flight at a
                        // time, so the process-local prediction IS the real on-chain id (the AP
                        // is the sole creator; the chain assigns ids in submit order).
                        let outcome = submit_create(&rt, &client, next_before, fast_ap, || {
                            deadline
                                .block(
                                    &rt,
                                    client.create_job_fast(
                                        8192u32,
                                        75u16,
                                        1u8,
                                        0u32,
                                        150u64,
                                        "LLMInference",
                                        "Spot",
                                        onchain_rate.saturating_mul(onchain_cap as u128),
                                        onchain_rate,
                                        onchain_cap,
                                        1000,
                                        workload_hash,
                                    ),
                                )
                                .unwrap_or_else(|| Err("handler deadline".into()))
                        });
                        if let Some(e) = outcome.err {
                            create_err = Some(e);
                        }
                        (outcome.created, outcome.id)
                    };
                    if channel_done {
                        // Answer, usage and the off-chain job id were produced by
                        // the channel path above — nothing left to settle here.
                    } else if passthrough {
                        // Direct provider call, no chain. Derive the off-chain infer
                        // endpoint from the provider's status_url (:8093 → :8094).
                        let infer_url = format!(
                            "{}/infer",
                            provider.status_url.replacen(":8093", ":8094", 1)
                        );
                        let body = json!({"model": model, "prompt": prompt, "temperature": 0.7, "max_tokens": chat_max_tokens});
                        text = match reqwest::blocking::Client::new()
                            .post(&infer_url)
                            .json(&body)
                            .send()
                            .and_then(|r| r.json::<serde_json::Value>())
                        {
                            Ok(j) if j.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) => j
                                .get("text")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string(),
                            Ok(j) => format!(
                                "[gpn error] {}",
                                j.get("error")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("inference failed")
                            ),
                            Err(e) => format!("[gpn error] {e}"),
                        };
                    } else if created {
                        record_created(id, chat_max_tokens as u64);
                        let job =
                            gpn_agent::llm::LlmJob::new_llm(&model, &prompt, 0.7, chat_max_tokens);
                        let store = gpn_agent::llm::LlmStore::new();
                        if !persist_job_payload(&store, id, &job) {
                            // Same rule as POST /jobs: never advertise a job whose payload
                            // never landed (the provider would skip it and it would sit
                            // until expiry). Refund, skip the lease, tell the caller.
                            let refunded = chain_or_504!(
                                deadline,
                                &rt,
                                req,
                                hdr,
                                "chain fail_job",
                                client.fail_job_fast(id, 0)
                            )
                            .is_ok();
                            eprintln!(
                                "[store] chat job #{id}: payload not persisted — not dispatched ({})",
                                if refunded { "escrow refunded" } else { "refund pending; on-chain expiry will reclaim it" }
                            );
                            text = format!(
                                "[gpn error] could not persist the job payload; the job was not dispatched (job #{id})"
                            );
                        } else {
                            let callback_token = new_callback_token(id);
                            let dispatched = dispatch_lease(
                                &assign_store,
                                &rt,
                                &client,
                                id,
                                &provider.address,
                                &model,
                                needs_pull,
                                &callback_url,
                                &callback_token,
                            );
                            // #46 Phase 3: delivery is the provider's pull long-poll;
                            // the lease row above is the only hand-off.
                            match dispatched {
                                // Item #76: never report a job as dispatched when the
                                // lease never landed — say what happened instead, and
                                // do not sit in the completion wait for work that was
                                // never handed over.
                                Err(e) => text = format!("[gpn error] {e} (job #{id})"),
                                // block until the provider finishes (OpenAI calls are synchronous)
                                Ok(()) => {
                                    // #187: bounded and cancel-aware. The local store
                                    // never learns about a requestor-side `cancel_job`
                                    // or an expiry, so the loop also asks the chain
                                    // (one storage read every ~5 s, not every poll) and
                                    // stops as soon as the job can no longer be served.
                                    let budget = chat_wait_budget(chat_max_tokens as u64);
                                    let started = Instant::now();
                                    let mut last_state: Option<String> = None;
                                    let mut poll = 0u32;
                                    loop {
                                        if let Some(j) = gpn_agent::llm::get_job(id) {
                                            if j.status == "done" {
                                                text = j.response.clone().unwrap_or_default();
                                                if let (Some(p), Some(c)) =
                                                    (j.prompt_tokens, j.completion_tokens)
                                                {
                                                    usage = Some((p, c));
                                                }
                                                break;
                                            }
                                            if j.status == "error" {
                                                text = format!(
                                                    "[gpn error] {}",
                                                    j.error.clone().unwrap_or_default()
                                                );
                                                break;
                                            }
                                        }
                                        // Every 17th pass ≈ 5.1 s. A chain read per
                                        // 300 ms poll would be 17× the RPC load for
                                        // no earlier answer than this.
                                        if poll % 17 == 0 {
                                            if let Some((state, _, _, _)) =
                                                rt.block_on(client.get_job_state(id))
                                            {
                                                last_state = Some(state.clone());
                                            }
                                            if let Some(stop) = chat_wait_stop(
                                                last_state.as_deref(),
                                                started.elapsed(),
                                                budget,
                                            ) {
                                                let waited = started.elapsed().as_secs();
                                                text = match &stop {
                                                    ChatWaitStop::Cancelled => format!(
                                                        "[gpn error] job #{id} was cancelled on chain after {waited}s \
                                                         — it was never completed and this access point stopped waiting for it (no further retry is implied; create a new request)"
                                                    ),
                                                    ChatWaitStop::Failed => format!(
                                                        "[gpn error] job #{id} failed on chain after {waited}s"
                                                    ),
                                                    ChatWaitStop::BudgetSpent(state) => format!(
                                                        "[gpn error] job #{id} was still {} after {waited}s — this access point stopped waiting; it may still complete on chain (GET /job/{id})",
                                                        state.as_deref().unwrap_or("unreadable on chain")
                                                    ),
                                                };
                                                eprintln!(
                                                    "[chat] stopped waiting for #{id} after {waited}s: {}",
                                                    match &stop {
                                                        ChatWaitStop::Cancelled => "cancelled on chain".to_string(),
                                                        ChatWaitStop::Failed => "failed on chain".to_string(),
                                                        ChatWaitStop::BudgetSpent(s) => format!(
                                                            "budget {}s spent, last state {}",
                                                            budget.as_secs(),
                                                            s.as_deref().unwrap_or("unknown")
                                                        ),
                                                    }
                                                );
                                                break;
                                            }
                                        }
                                        poll = poll.wrapping_add(1);
                                        std::thread::sleep(Duration::from_millis(300));
                                    }
                                }
                            }
                        }
                    } else {
                        text = match &create_err {
                            Some(e) => format!("[gpn error] could not create job: {e}"),
                            None => "[gpn error] could not create job".to_string(),
                        };
                    }
                    if stream {
                        let idc = format!("chatcmpl-gpn-{id}");
                        let created = now_secs();
                        let chunk1 = json!({"id":idc,"object":"chat.completion.chunk","created":created,"model":model,
                        "choices":[{"index":0,"delta":{"role":"assistant","content":text},"finish_reason":serde_json::Value::Null}]});
                        let chunk2 = json!({"id":idc,"object":"chat.completion.chunk","created":created,"model":model,
                        "choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
                        let sse = format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
                        let ct =
                            Header::from_bytes(&b"Content-Type"[..], &b"text/event-stream"[..])
                                .unwrap();
                        let cc =
                            Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap();
                        let r = Response::from_string(sse).with_header(ct).with_header(cc);
                        let _ = req.respond(r);
                        return;
                    }
                    json!({
                        "id": format!("chatcmpl-gpn-{id}"), "object": "chat.completion", "created": now_secs(),
                        "model": model,
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
                        "usage": usage_json(usage),
                        // How this request was paid. `channel` = off-chain signed
                        // settlement (no tx); `onchain` = per-request escrow cycle;
                        // `passthrough` = unbilled. Clients may pin `"mode"`.
                        "gpn": match channel_meta {
                            Some((channel_id, job_id, balance, charge, ceiling)) => json!({
                                "payment": "channel",
                                "channel_id": channel_id,
                                "job_id": job_id.to_string(),
                                "channel_balance_provider": balance.to_string(),
                                // Item #63: what this job actually cost, which is
                                // `<= channel_charge_ceiling` when the provider
                                // reports usage.
                                "channel_charge": charge.to_string(),
                                "channel_charge_ceiling": ceiling.to_string(),
                            }),
                            None if passthrough => {
                                let mut g = json!({"payment": "passthrough"});
                                if local_first.is_some() {
                                    g["route"] = json!("local");
                                }
                                g
                            }
                            None => json!({"payment": "onchain", "job_id": id.to_string()}),
                        }
                    })
                }
                // ── public image generation (OpenAI-compatible) ─────────────────
                // `POST /v1/images/generations` answers immediately with 202 and
                // a poll URL. A render is 29–45 s today and grows with size and
                // steps, so holding the connection would collide with the
                // Worker's 110 s upstream limit; `"sync": true` is allowed only
                // when the estimate fits a 60 s budget.
                (Method::Post, ["v1", "images", "generations"]) => {
                    if let Some(ip) = req.remote_addr().map(|a| a.ip().to_string()) {
                        if denylist.lock().unwrap().is_ip_banned(&ip) {
                            let _ = req.respond(
                                Response::from_string(json!({
                                    "error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}
                                }).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(403),
                            );
                            return;
                        }
                    }
                    if !allow_hot_wallet {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": "public generation is disabled on this access point (mainnet)", "type": "gpn_error"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(403),
                        );
                        return;
                    }
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let prompt = match v.get("prompt").and_then(|x| x.as_str()) {
                        Some(p) if !p.trim().is_empty() => p.trim().to_string(),
                        _ => {
                            let _ = req.respond(
                                Response::from_string(json!({
                                    "error": {"message": "missing prompt: send {\"prompt\": \"...\"}", "type": "gpn_bad_request"}
                                }).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    };
                    if let Some(cat) = moderation_block(&prompt) {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(451),
                        );
                        return;
                    }
                    let model = v
                        .get("model")
                        .and_then(|x| x.as_str())
                        .unwrap_or("sd-turbo")
                        .to_string();
                    let size = v
                        .get("size")
                        .and_then(|x| x.as_str())
                        .unwrap_or("512x512")
                        .to_string();
                    let (width, height) = match image_jobs::parse_size(&size) {
                        Ok(wh) => wh,
                        Err(e) => {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({
                                        "error": {"message": e, "type": "gpn_bad_request"}
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    };
                    let steps = v
                        .get("steps")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(8)
                        .clamp(1, 50) as u32;
                    let n = v.get("n").and_then(|x| x.as_u64()).unwrap_or(1).clamp(1, 4) as u32;
                    let seed = v.get("seed").and_then(|x| x.as_i64()).unwrap_or(0);
                    let b64 = v
                        .get("response_format")
                        .and_then(|x| x.as_str())
                        .map(|f| f.eq_ignore_ascii_case("b64_json"))
                        .unwrap_or(false);
                    let sync = v.get("sync").and_then(|x| x.as_bool()).unwrap_or(false);
                    let est = image_estimate_seconds(&pcfg, width, height, steps, n);
                    if sync {
                        if let Some(msg) = image_jobs::sync_refusal(est) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({
                                        "error": {
                                            "message": msg,
                                            "type": "gpn_sync_too_slow",
                                            "estimated_seconds": (est * 100.0).round() / 100.0
                                        }
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    }
                    // Route to a box that advertises ImageGeneration, using the
                    // SAME candidate pipeline as a chat request (item #70).
                    let reg = registry.lock().unwrap().clone();
                    let needs = RouteNeeds {
                        model: model.clone(),
                        ..Default::default()
                    };
                    let raw_candidates = route_candidates(&reg, JobKind::Image, &needs);
                    // Row 452 (c): local-first — a caller on this node's own AP
                    // gets this computer's GPU, unbilled, when it is free.
                    let explicit_mode = v
                        .get("mode")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_ascii_lowercase());
                    let caller_local = req
                        .remote_addr()
                        .map(|a| caller_is_local(&a.ip()))
                        .unwrap_or(false);
                    let local_first =
                        local_first_choice(explicit_mode.as_deref(), caller_local, &raw_candidates);
                    let candidates = match &local_first {
                        Some(addr) => {
                            let mut v = raw_candidates;
                            if let Some(pos) = v
                                .iter()
                                .position(|c| c.provider.address.eq_ignore_ascii_case(addr))
                            {
                                let c = v.remove(pos);
                                v.insert(0, c);
                            }
                            v
                        }
                        None => fcfs_order(raw_candidates),
                    };
                    if candidates.is_empty() {
                        let empty = reg.iter().all(|p| p.last_seen.is_none());
                        let mut r = Response::from_string(json!({
                            "error": {
                                "message": if empty {
                                    "provider registry is warming up (no providers polled yet); retry shortly".to_string()
                                } else {
                                    "no provider with the ImageGeneration capability is online".to_string()
                                },
                                "type": "gpn_unavailable"
                            }
                        }).to_string())
                        .with_header(hdr.clone())
                        .with_status_code(503);
                        if empty {
                            r = r.with_header(retry_after_header());
                        }
                        let _ = req.respond(r);
                        return;
                    }
                    // The render itself only happens over the hub channel. Probe
                    // each candidate's render endpoint BEFORE accepting the
                    // request and queue on the first box that answers: a caller
                    // gets an immediate, honest 503 (listing why every candidate
                    // was skipped) instead of a `202` that silently dies 30 s later.
                    //
                    // Every candidate is walked, and only a real probe counts
                    // against the budget: a box with no dialable endpoint is a
                    // free structural skip (row 286).
                    let (routes, probe_skips) = probe_media_routes(&candidates, |endpoint| {
                        gpn_agent::hub_ap::probe_channel_endpoint(endpoint)
                    });
                    let mut skipped: Vec<String> = Vec::new();
                    for (addr, endpoint) in probe_skips {
                        let ep = endpoint.unwrap_or_else(|| "<unresolved>".to_string());
                        eprintln!(
                            "[images] candidate {addr} does not serve the channel render \
                             endpoint ({ep}) — trying the next provider"
                        );
                        skipped.push(format!("{addr}: no channel render endpoint at {ep}"));
                    }
                    if routes.is_empty() {
                        let msg = format!(
                            "image service unavailable: no diffusion provider serves the channel \
                             render endpoint. No image was queued and nothing was charged; retry \
                             when a diffusion provider is online. Candidates: {}",
                            skipped.join("; ")
                        );
                        eprintln!("[images] refusing generation request: {msg}");
                        let _ = req.respond(
                            Response::from_string(
                                json!({
                                    "error": {
                                        "message": msg,
                                        "type": "gpn_unavailable",
                                        "candidates": skipped
                                    }
                                })
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_header(retry_after_header())
                            .with_status_code(503),
                        );
                        return;
                    }
                    let feed = feed_now();
                    let price_gpn = image_price_gpn(
                        &pcfg,
                        width as f64,
                        height as f64,
                        steps as f64,
                        1.0,
                        feed.token_price_usd,
                        feed.market_hr,
                        feed.util,
                    ) * n as f64;
                    let id = image_jobs::new_id(&prompt);
                    let rec = ImageJob::new(
                        id.clone(),
                        &prompt,
                        &model,
                        width,
                        height,
                        steps,
                        seed,
                        n,
                        est,
                        price_gpn,
                    );
                    if let Err(e) = image_jobs::save(&rec) {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": format!("cannot persist the job: {e}"), "type": "gpn_error"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(500),
                        );
                        return;
                    }
                    let ctx = ImageCtx {
                        hub: hub.clone(),
                        rt: rt.clone(),
                        client: client.clone(),
                        routes,
                        requestor_ip: req.remote_addr().map(|a| a.ip().to_string()),
                        local_first: local_first.clone(),
                    };
                    if let Some(addr) = &local_first {
                        println!(
                            "[images] local-first: {addr} is this node's own GPU and is free — \
                             rendering without charge (no channel, no chain)"
                        );
                    }
                    // Per-image price: `n` renders are `n` sequential channel
                    // jobs (one GPU, one job at a time), each priced exactly
                    // like a single image.
                    let per_image_units =
                        (price_gpn / n as f64 * pricing::BASE_UNITS_PER_GPN) as u128;
                    if sync {
                        let started = Instant::now();
                        let mut failure = ImageFailure::Failed;
                        for i in 0..n {
                            failure = run_image_record(&ctx, &rec, i, per_image_units.max(1));
                            if image_jobs::get(&id)
                                .map(|j| j.status == "failed")
                                .unwrap_or(false)
                            {
                                break;
                            }
                        }
                        let done = image_jobs::get(&id).unwrap_or(rec);
                        println!(
                            "[images] {} sync request finished in {} ms (status {})",
                            id,
                            started.elapsed().as_millis(),
                            done.status
                        );
                        let code = if done.status == "completed" {
                            200
                        } else if failure == ImageFailure::Unavailable {
                            // Nothing was charged — say the service is down.
                            503
                        } else {
                            502
                        };
                        let mut r = Response::from_string(done.public_json(b64).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(code);
                        if code == 503 {
                            r = r.with_header(retry_after_header());
                        }
                        let _ = req.respond(r);
                        return;
                    }
                    let rec_worker = rec.clone();
                    std::thread::spawn(move || {
                        for i in 0..n {
                            let _ = run_image_record(&ctx, &rec_worker, i, per_image_units.max(1));
                            if image_jobs::get(&id)
                                .map(|j| j.status == "failed")
                                .unwrap_or(false)
                            {
                                break;
                            }
                        }
                    });
                    let mut pending = rec.pending_shape();
                    pending["payment_hint"] = if local_first.is_some() {
                        json!("local")
                    } else {
                        json!("channel")
                    };
                    pending["n"] = json!(n);
                    pending["gpn"]["price_total_gpn"] = json!(price_gpn);
                    let _ = req.respond(
                        Response::from_string(pending.to_string())
                            .with_header(hdr.clone())
                            .with_status_code(202),
                    );
                    return;
                }
                (Method::Get, ["v1", "images", "generations", id]) => {
                    let want_b64 = url.contains("format=b64_json") || url.contains("b64=true");
                    match image_jobs::get(id) {
                        Some(j) => {
                            // A render that never ran (service unavailable) is a
                            // 503, not a silent 200 "failed": the caller must be
                            // able to tell "your image failed" from "we are down".
                            let unavailable = j.status == "failed" && j.payment == "not_charged";
                            let mut r = Response::from_string(j.public_json(want_b64).to_string())
                                .with_header(hdr.clone());
                            if unavailable {
                                r = r.with_header(retry_after_header()).with_status_code(503);
                            }
                            let _ = req.respond(r);
                        }
                        None => {
                            let _ = req.respond(
                                Response::from_string(json!({
                                    "error": {"message": "unknown or expired image job id", "type": "gpn_not_found"}
                                }).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(404),
                            );
                        }
                    }
                    return;
                }
                // The finished bytes. `GET /v1/images/{id}` is the URL every
                // completed job advertises; `/{id}/{n}` addresses the 2nd+ image
                // of an `n>1` request.
                (Method::Get, ["v1", "images", id]) => {
                    if image_bytes(id, 0).is_none() {
                        let _ = req.respond(
                        Response::from_string(
                            json!({"error": {"message": "no such image (unknown id, not finished, or expired)", "type": "gpn_not_found"}})
                                .to_string(),
                        )
                        .with_header(hdr.clone())
                        .with_status_code(404),
                        );
                        return;
                    }
                    respond_image(req, id, 0);
                    return;
                }
                (Method::Get, ["v1", "images", id, idx]) => {
                    let i: u32 = idx.parse().unwrap_or(0);
                    if image_bytes(id, i).is_none() {
                        let _ = req.respond(
                        Response::from_string(
                            json!({"error": {"message": "no such image", "type": "gpn_not_found"}})
                                .to_string(),
                        )
                        .with_header(hdr.clone())
                        .with_status_code(404),
                        );
                        return;
                    }
                    respond_image(req, id, i);
                    return;
                }
                // ── public speech synthesis (item #202) ─────────────────────────
                // `POST /v1/audio/speech` answers 202 + a poll URL, exactly like
                // images: synthesis is seconds of GPU and a cold engine load is
                // minutes, which would collide with the Worker's 110 s upstream
                // limit.
                //
                // The requestor's reference clip travels **inside this request**
                // and inside the signed assignment — the access point never
                // stores a voice sample (owner decision 2026-11-18: per-job
                // fetch, no retention). What is kept is its sha256, which is
                // what proves which clip produced the output.
                (Method::Post, ["v1", "audio", "speech"]) => {
                    if let Some(ip) = req.remote_addr().map(|a| a.ip().to_string()) {
                        if denylist.lock().unwrap().is_ip_banned(&ip) {
                            let _ = req.respond(
                                Response::from_string(json!({
                                    "error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}
                                }).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(403),
                            );
                            return;
                        }
                    }
                    if !allow_hot_wallet {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": "public generation is disabled on this access point (mainnet)", "type": "gpn_error"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(403),
                        );
                        return;
                    }
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let bad = |msg: String, ty: &str| {
                        Response::from_string(
                            json!({"error": {"message": msg, "type": ty}}).to_string(),
                        )
                        .with_header(hdr.clone())
                        .with_status_code(400)
                    };
                    let text = v
                        .get("input")
                        .or_else(|| v.get("text"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let Some(text) = text else {
                        let _ = req.respond(bad(
                            "missing input: send {\"input\": \"text to speak\"}".to_string(),
                            "gpn_bad_request",
                        ));
                        return;
                    };
                    if text.chars().count() > 5000 {
                        let _ = req.respond(bad(
                            "input is too long: 5000 characters is the per-request limit"
                                .to_string(),
                            "gpn_bad_request",
                        ));
                        return;
                    }
                    // Owner decision: cloning needs an explicit attestation, and
                    // it is refused BEFORE any escrow — a missing consent is a
                    // policy error, not a rendered job that gets refunded.
                    if v.get("consent").and_then(|x| x.as_bool()) != Some(true) {
                        let _ = req.respond(bad(
                            "voice cloning requires consent: send \"consent\": true only if you have \
                             permission to clone this voice"
                                .to_string(),
                            "gpn_consent_required",
                        ));
                        return;
                    }
                    let clip_b64 = v
                        .get("voice_ref")
                        .or_else(|| v.get("voice_ref_b64"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let Some(clip_b64) = clip_b64 else {
                        let _ = req.respond(bad(
                            "missing voice_ref: send the reference clip as base64 in \"voice_ref\" ".to_string(),
                            "gpn_bad_request",
                        ));
                        return;
                    };
                    let fmt = v
                        .get("response_format")
                        .and_then(|x| x.as_str())
                        .unwrap_or("mp3");
                    if !matches!(fmt.to_ascii_lowercase().as_str(), "mp3" | "audio/mpeg") {
                        let _ = req.respond(bad(
                            format!(
                                "unsupported response_format '{fmt}': the engine produces MP3 \
                                 (\"response_format\": \"mp3\")"
                            ),
                            "gpn_bad_request",
                        ));
                        return;
                    }
                    let clip = match gpn_agent::audio_jobs::base64_decode(&clip_b64) {
                        Ok(b) => b,
                        Err(e) => {
                            let _ = req.respond(bad(
                                format!("voice_ref is not valid base64: {e}"),
                                "gpn_bad_request",
                            ));
                            return;
                        }
                    };
                    // A 15 s WAV is ~1.3 MB; 8 MB decoded is generous and stops
                    // an upload from being a memory lever on a public endpoint.
                    if clip.len() > 8 * 1024 * 1024 {
                        let _ = req.respond(bad(
                            format!(
                                "voice_ref is {} bytes; the limit is 8 MB (a 5-15 s clip is ~1 MB)",
                                clip.len()
                            ),
                            "gpn_bad_request",
                        ));
                        return;
                    }
                    if let Some(cat) = moderation_block(&text) {
                        let _ = req.respond(
                            Response::from_string(
                                json!({"error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(451),
                        );
                        return;
                    }
                    let model = v
                        .get("model")
                        .and_then(|x| x.as_str())
                        .unwrap_or("xtts-v2")
                        .to_string();
                    let language = v
                        .get("language")
                        .and_then(|x| x.as_str())
                        .unwrap_or("en")
                        .to_string();
                    let max_seconds = v
                        .get("max_seconds")
                        .and_then(|x| x.as_u64())
                        .map(|n| n.clamp(1, 600) as u32)
                        .unwrap_or_else(|| {
                            (estimate_speech_seconds(&text).ceil() as u64).clamp(1, 600) as u32
                        });
                    let sync = v.get("sync").and_then(|x| x.as_bool()).unwrap_or(false);
                    let est = pcfg.audio_seconds(max_seconds as f64);
                    if sync {
                        if let Some(msg) = gpn_agent::audio_jobs::sync_refusal(est) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({
                                        "error": {
                                            "message": msg,
                                            "type": "gpn_sync_too_slow",
                                            "estimated_seconds": (est * 100.0).round() / 100.0
                                        }
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    }
                    // Route to a box that advertises AudioGeneration, using the
                    // same candidate pipeline as every other request.
                    let reg = registry.lock().unwrap().clone();
                    let needs = RouteNeeds {
                        model: model.clone(),
                        ..Default::default()
                    };
                    let raw_candidates = route_candidates(&reg, JobKind::Audio, &needs);
                    // Row 452 (c): local-first for speech — same rule as chat
                    // and images.
                    let explicit_mode = v
                        .get("mode")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_ascii_lowercase());
                    let caller_local = req
                        .remote_addr()
                        .map(|a| caller_is_local(&a.ip()))
                        .unwrap_or(false);
                    let local_first =
                        local_first_choice(explicit_mode.as_deref(), caller_local, &raw_candidates);
                    let candidates = match &local_first {
                        Some(addr) => {
                            let mut v = raw_candidates;
                            if let Some(pos) = v
                                .iter()
                                .position(|c| c.provider.address.eq_ignore_ascii_case(addr))
                            {
                                let c = v.remove(pos);
                                v.insert(0, c);
                            }
                            v
                        }
                        None => fcfs_order(raw_candidates),
                    };
                    if candidates.is_empty() {
                        let empty = reg.iter().all(|p| p.last_seen.is_none());
                        let mut r = Response::from_string(json!({
                            "error": {
                                "message": if empty {
                                    "provider registry is warming up (no providers polled yet); retry shortly".to_string()
                                } else {
                                    "no provider with the AudioGeneration capability is online".to_string()
                                },
                                "type": "gpn_unavailable"
                            }
                        }).to_string())
                        .with_header(hdr.clone())
                        .with_status_code(503);
                        if empty {
                            r = r.with_header(retry_after_header());
                        }
                        let _ = req.respond(r);
                        return;
                    }
                    // Speech is served by the same media channel as renders
                    // (one GPU, one job at a time), so the same endpoint probe
                    // decides which candidates can actually take it.
                    // Same walk as the image path: structural skips are free,
                    // only real probes are budgeted (row 286).
                    let (routes, probe_skips) = probe_media_routes(&candidates, |endpoint| {
                        gpn_agent::hub_ap::probe_channel_endpoint(endpoint)
                    });
                    let mut skipped: Vec<String> = Vec::new();
                    for (addr, _endpoint) in probe_skips {
                        skipped.push(format!("{addr}: no channel render endpoint"));
                    }
                    if routes.is_empty() {
                        let msg = format!(
                            "speech service unavailable: no audio-capable provider serves the channel \
                             endpoint. No clip was queued and nothing was charged; retry when one is \
                             online. Candidates: {}",
                            skipped.join("; ")
                        );
                        eprintln!("[audio] refusing speech request: {msg}");
                        let _ = req.respond(
                            Response::from_string(
                                json!({
                                    "error": {"message": msg, "type": "gpn_unavailable", "candidates": skipped}
                                })
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_header(retry_after_header())
                            .with_status_code(503),
                        );
                        return;
                    }
                    let feed = feed_now();
                    // Priced on output seconds (owner decision): the ceiling is
                    // `max_seconds`, and the provider bills its measured seconds
                    // against it, refunding the rest in the same signed update.
                    let price_gpn = pcfg.audio_price_gpn(max_seconds as f64, feed.token_price_usd);
                    let voice_sha256 = gpn_agent::audio_jobs::sha256_hex(&clip);
                    let id = image_jobs::new_id(&text);
                    let rec = gpn_agent::audio_jobs::AudioJob::new(
                        id.clone(),
                        &text,
                        &model,
                        &language,
                        &voice_sha256,
                        max_seconds,
                        est,
                        price_gpn,
                    );
                    if let Err(e) = gpn_agent::audio_jobs::save(&rec) {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": format!("cannot persist the job: {e}"), "type": "gpn_error"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(500),
                        );
                        return;
                    }
                    let ctx = ImageCtx {
                        hub: hub.clone(),
                        rt: rt.clone(),
                        client: client.clone(),
                        routes,
                        requestor_ip: req.remote_addr().map(|a| a.ip().to_string()),
                        local_first: local_first.clone(),
                    };
                    if let Some(addr) = &local_first {
                        println!(
                            "[audio] local-first: {addr} is this node's own GPU and is free — \
                             synthesising without charge (no channel, no chain)"
                        );
                    }
                    let units = (price_gpn * pricing::BASE_UNITS_PER_GPN) as u128;
                    if sync {
                        let started = Instant::now();
                        let failure = run_audio_record(&ctx, &rec, &clip_b64, units.max(1));
                        let done = gpn_agent::audio_jobs::get(&id).unwrap_or(rec);
                        println!(
                            "[audio] {} sync request finished in {} ms (status {})",
                            id,
                            started.elapsed().as_millis(),
                            done.status
                        );
                        let code = if done.status == "completed" {
                            200
                        } else if failure == ImageFailure::Unavailable {
                            503
                        } else {
                            502
                        };
                        let mut r = Response::from_string(done.public_json().to_string())
                            .with_header(hdr.clone())
                            .with_status_code(code);
                        if code == 503 {
                            r = r.with_header(retry_after_header());
                        }
                        let _ = req.respond(r);
                        return;
                    }
                    let rec_worker = rec.clone();
                    let clip_worker = clip_b64.clone();
                    std::thread::spawn(move || {
                        let _ = run_audio_record(&ctx, &rec_worker, &clip_worker, units.max(1));
                    });
                    let mut pending = rec.pending_shape();
                    pending["payment_hint"] = if local_first.is_some() {
                        json!("local")
                    } else {
                        json!("channel")
                    };
                    pending["gpn"]["price_total_gpn"] = json!(price_gpn);
                    let _ = req.respond(
                        Response::from_string(pending.to_string())
                            .with_header(hdr.clone())
                            .with_status_code(202),
                    );
                    return;
                }
                (Method::Get, ["v1", "audio", "speech", id]) => {
                    match gpn_agent::audio_jobs::get(id) {
                        Some(j) => {
                            let unavailable = j.status == "failed" && j.payment == "not_charged";
                            let mut r = Response::from_string(j.public_json().to_string())
                                .with_header(hdr.clone());
                            if unavailable {
                                r = r.with_header(retry_after_header()).with_status_code(503);
                            }
                            let _ = req.respond(r);
                        }
                        None => {
                            let _ = req.respond(
                                Response::from_string(json!({
                                    "error": {"message": "unknown or expired speech job id", "type": "gpn_not_found"}
                                }).to_string())
                                .with_header(hdr.clone())
                                .with_status_code(404),
                            );
                        }
                    }
                    return;
                }
                // The finished clip. This is the URL every completed speech job
                // advertises, and it answers with the audio bytes themselves —
                // what an OpenAI-shaped client expects from the download URL.
                (Method::Get, ["v1", "audio", id]) => {
                    if audio_bytes(id, 0).is_none() {
                        let _ = req.respond(
                            Response::from_string(json!({
                                "error": {"message": "no such clip (unknown id, not finished, or expired)", "type": "gpn_not_found"}
                            }).to_string())
                            .with_header(hdr.clone())
                            .with_status_code(404),
                        );
                        return;
                    }
                    respond_audio(req, id, 0);
                    return;
                }
                (Method::Get, ["v1", "audio", id, idx]) => {
                    let i: u32 = idx.parse().unwrap_or(0);
                    if audio_bytes(id, i).is_none() {
                        let _ = req.respond(
                            Response::from_string(
                                json!({
                                    "error": {"message": "no such clip", "type": "gpn_not_found"}
                                })
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(404),
                        );
                        return;
                    }
                    respond_audio(req, id, i);
                    return;
                }
                // ── public fine-tuning (queue item #67): submit ──────────────────
                // `POST /v1/finetunes` answers 202 + a poll URL, because a LoRA
                // tune is minutes of GPU (the Worker upstream limit is 110 s).
                (Method::Post, ["v1", "finetunes"]) => {
                    if let Some(ip) = req.remote_addr().map(|a| a.ip().to_string()) {
                        if denylist.lock().unwrap().is_ip_banned(&ip) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(403),
                            );
                            return;
                        }
                    }
                    if !allow_hot_wallet {
                        let _ = req.respond(
                            Response::from_string(
                                json!({"error": {"message": "public fine-tuning is disabled on this access point (mainnet)", "type": "gpn_error"}})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(403),
                        );
                        return;
                    }
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let (model, dataset_json, lora_r, epochs) = match parse_finetune_request(&v) {
                        Ok(x) => x,
                        Err(e) => {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": e, "type": "gpn_bad_request"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    };
                    // Same guardrail as every other job entry point: the dataset
                    // text is user content, so it is moderated BEFORE any escrow.
                    if let Some(cat) = moderation_block(&dataset_json) {
                        let _ = req.respond(
                            Response::from_string(
                                json!({"error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(451),
                        );
                        return;
                    }
                    // A fine-tune must land on a box that advertises the FineTuning
                    // capability and can serve the base model (item #70's one pipeline).
                    let reg = registry.lock().unwrap().clone();
                    let needs = RouteNeeds {
                        model: model.clone(),
                        ..Default::default()
                    };
                    let raw_candidates = route_candidates(&reg, JobKind::Finetune, &needs);
                    // Row 452 (c): local-first — a caller on this node's own AP
                    // gets this computer's GPU, unbilled, when the fine-tune
                    // provider is free (waiting in the ring).
                    let explicit_mode = v
                        .get("mode")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_ascii_lowercase());
                    let caller_local = req
                        .remote_addr()
                        .map(|a| caller_is_local(&a.ip()))
                        .unwrap_or(false);
                    let local_first =
                        local_first_choice(explicit_mode.as_deref(), caller_local, &raw_candidates);
                    let candidates = match &local_first {
                        Some(addr) => {
                            let mut v = raw_candidates;
                            if let Some(pos) = v
                                .iter()
                                .position(|c| c.provider.address.eq_ignore_ascii_case(addr))
                            {
                                let c = v.remove(pos);
                                v.insert(0, c);
                            }
                            v
                        }
                        None => fcfs_order(raw_candidates),
                    };
                    let provider = match candidates.first() {
                        Some(c) => c.provider.clone(),
                        None => {
                            let empty = reg.iter().all(|p| p.last_seen.is_none());
                            let mut r = Response::from_string(
                                json!({"error": {
                                    "message": if empty {
                                        "provider registry is warming up (no providers polled yet); retry shortly".to_string()
                                    } else {
                                        format!("no provider with the FineTuning capability can serve model '{model}' (or pull it)")
                                    },
                                    "type": "gpn_unavailable"
                                }})
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(503);
                            if empty {
                                r = r.with_header(retry_after_header());
                            }
                            let _ = req.respond(r);
                            return;
                        }
                    };
                    if let Some(addr) = &local_first {
                        // Local-first: this box's own GPU trains the adapter and
                        // the caller pays nothing — no escrow, no chain job.
                        let id = LOCAL_FINETUNE_ID_BASE
                            + std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0);
                        let job = gpn_agent::llm::LlmJob::new_finetune(
                            &model,
                            &dataset_json,
                            lora_r,
                            epochs,
                        );
                        let store = gpn_agent::llm::LlmStore::new();
                        if !persist_job_payload(&store, id, &job) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": "could not persist the local fine-tune payload", "type": "gpn_error"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(500),
                            );
                            return;
                        }
                        let url = finetune_local_job_url(&provider.status_url);
                        let body = json!({
                            "id": id,
                            "model": model,
                            "dataset": dataset_json,
                            "lora_r": lora_r,
                            "epochs": epochs,
                        });
                        let post = reqwest::blocking::Client::builder()
                            .timeout(std::time::Duration::from_secs(30))
                            .build()
                            .map_err(|e| e.to_string())
                            .and_then(|c| {
                                c.post(&url)
                                    .json(&body)
                                    .send()
                                    .map_err(|e| format!("local provider unreachable: {e}"))
                            });
                        match post {
                            Ok(r) if r.status().is_success() => {
                                println!(
                                    "[finetune] local-first: {addr} is this node's own GPU and is free — training without charge (no escrow, no chain job)"
                                );
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({
                                            "id": id.to_string(),
                                            "object": "finetune",
                                            "status": "queued",
                                            "created": now_secs(),
                                            "model": model,
                                            "tuned_model": format!("tuned-{id}"),
                                            "lora_r": lora_r,
                                            "epochs": epochs,
                                            "examples": serde_json::from_str::<Value>(&dataset_json)
                                                .ok()
                                                .and_then(|x| x.as_array().map(|a| a.len()))
                                                .unwrap_or(0),
                                            "routed_to": addr,
                                            "price_gpn": 0.0,
                                            "payment": "local",
                                            "poll_url": format!("/v1/finetunes/{id}")
                                        })
                                        .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(202),
                                );
                                return;
                            }
                            Ok(r) => {
                                let why = r.text().unwrap_or_default();
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"error": {"message": format!("local fine-tune provider refused the request: {why}"), "type": "gpn_unavailable"}})
                                            .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(503),
                                );
                                return;
                            }
                            Err(e) => {
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"error": {"message": format!("local-first fine-tune failed: {e}"), "type": "gpn_unavailable"}})
                                            .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(503),
                                );
                                return;
                            }
                        }
                    }
                    // Flat job price (a tune is GPU-minutes, not tokens). The
                    // on-chain single-rate fields stay 0: the executor reports 0
                    // tokens, so the escrow is returned after completion.
                    let price_gpn = v
                        .get("price_gpn")
                        .and_then(|x| x.as_f64())
                        .filter(|p| *p > 0.0)
                        .unwrap_or(50.0);
                    let next_before = match chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain NextJobId",
                        client.try_get_next_job_id()
                    ) {
                        Some(n) => n,
                        None => {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": "chain unavailable: cannot read NextJobId — refusing to create a job with an unknown id", "type": "gpn_error"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(503),
                            );
                            return;
                        }
                    };
                    // Opaque workload hash (never the dataset — privacy).
                    let workload_hash = {
                        use sha2::{Digest, Sha256};
                        let mut h = Sha256::new();
                        h.update(dataset_json.as_bytes());
                        h.update(std::process::id().to_le_bytes());
                        h.update(
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_nanos())
                                .unwrap_or(0)
                                .to_le_bytes(),
                        );
                        let mut o = [0u8; 32];
                        o.copy_from_slice(&h.finalize());
                        o[0] |= 1;
                        o
                    };
                    let escrow = (price_gpn * 1e12) as u128;
                    let fast_ap = fast_ap_enabled();
                    let _create_guard = lock_or_503!(&CREATE_LOCK, req, hdr, "job create lock");
                    let outcome = submit_create(&rt, &client, next_before, fast_ap, || {
                        deadline
                            .block(
                                &rt,
                                client.create_job_fast(
                                    0,
                                    75,
                                    1,
                                    0,
                                    150,
                                    "FineTuning",
                                    "Spot",
                                    escrow,
                                    0,
                                    0,
                                    1000,
                                    workload_hash,
                                ),
                            )
                            .unwrap_or_else(|| Err("handler deadline".into()))
                    });
                    drop(_create_guard);
                    if !outcome.created {
                        let msg = outcome
                            .err
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| "could not create job".to_string());
                        let _ = req.respond(
                            Response::from_string(
                                json!({"error": {"message": msg, "type": "gpn_error"}}).to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(502),
                        );
                        return;
                    }
                    let id = outcome.id;
                    let job =
                        gpn_agent::llm::LlmJob::new_finetune(&model, &dataset_json, lora_r, epochs);
                    let store = gpn_agent::llm::LlmStore::new();
                    if !persist_job_payload(&store, id, &job) {
                        // Same rule as every other create: never advertise an
                        // unrunnable job — refund and say so.
                        let refunded = chain_or_504!(
                            deadline,
                            &rt,
                            req,
                            hdr,
                            "chain fail_job",
                            client.fail_job_fast(id, 0)
                        )
                        .is_ok();
                        eprintln!(
                            "[store] finetune #{id}: payload not persisted — not dispatched ({})",
                            if refunded {
                                "escrow refunded"
                            } else {
                                "refund pending; on-chain expiry will reclaim it"
                            }
                        );
                        let _ = req.respond(
                            Response::from_string(
                                json!({
                                    "error": {"message": "could not persist the job payload to the off-chain store; the job was not dispatched", "type": "gpn_error"},
                                    "job_id": id,
                                    "refunded": refunded
                                })
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(500),
                        );
                        return;
                    }
                    record_created(id, 0);
                    let callback_token = new_callback_token(id);
                    // Item #76: a lease that never landed means the tune can never be
                    // routed — refund it and say so instead of returning 202.
                    if let Err(e) = dispatch_lease(
                        &assign_store,
                        &rt,
                        &client,
                        id,
                        &provider.address,
                        &model,
                        false,
                        &callback_url,
                        &callback_token,
                    ) {
                        let _ = req.respond(
                            Response::from_string(
                                json!({
                                    "error": {"message": e, "type": "gpn_error"},
                                    "job_id": id
                                })
                                .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(500),
                        );
                        return;
                    }
                    let _ = req.respond(
                        Response::from_string(
                            json!({
                                "id": id.to_string(),
                                "object": "finetune",
                                "status": "queued",
                                "created": now_secs(),
                                "model": model,
                                "tuned_model": format!("tuned-{id}"),
                                "lora_r": lora_r,
                                "epochs": epochs,
                                "examples": serde_json::from_str::<Value>(&dataset_json)
                                    .ok()
                                    .and_then(|x| x.as_array().map(|a| a.len()))
                                    .unwrap_or(0),
                                "routed_to": provider.address,
                                "price_gpn": price_gpn,
                                "poll_url": format!("/v1/finetunes/{id}")
                            })
                            .to_string(),
                        )
                        .with_header(hdr.clone())
                        .with_status_code(202),
                    );
                    return;
                }
                // ── public fine-tuning (queue item #67): poll ───────────────────
                (Method::Get, ["v1", "finetunes", id]) => {
                    let idn: u64 = match id.parse() {
                        Ok(n) => n,
                        Err(_) => {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": "invalid fine-tune id", "type": "gpn_bad_request"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    };
                    let off = gpn_agent::llm::get_job(idn).filter(|j| j.kind == "finetune");
                    // Row 452 (c): a local-first fine-tune has no chain job — the
                    // answer is the shared off-chain record the local provider
                    // updates. Never touch chain RPC for these ids.
                    if idn >= LOCAL_FINETUNE_ID_BASE {
                        let Some(j) = off else {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error": {"message": "unknown fine-tune id", "type": "gpn_not_found"}})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(404),
                            );
                            return;
                        };
                        let status = finetune_public_status(Some(j.status.as_str()), None);
                        let mut out = json!({
                            "id": idn.to_string(),
                            "object": "finetune",
                            "status": status,
                            "model": j.model,
                            "lora_r": j.lora_r,
                            "epochs": j.epochs,
                            "result_hash": j.result_hash,
                            "artifact_path": j.artifact_path,
                            "artifact_media_type": j.artifact_media_type,
                            "error": j.error,
                            "chain_state": null,
                            "provider": null,
                            "payment": "local"
                        });
                        if status == "succeeded" {
                            out["tuned_model"] = json!(format!("tuned-{idn}"));
                        }
                        let _ = req.respond(
                            Response::from_string(out.to_string()).with_header(hdr.clone()),
                        );
                        return;
                    }
                    let chain = chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain JobState",
                        client.get_job_state(idn)
                    );
                    let chain_state = chain.as_ref().map(|(s, _, _, _)| s.clone());
                    if off.is_none() && chain.is_none() {
                        if create_is_pending(idn) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"id": idn.to_string(), "object": "finetune", "status": "queued", "pending_inclusion": true})
                                        .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(202),
                            );
                            return;
                        }
                        let _ = req.respond(
                            Response::from_string(
                                json!({"error": {"message": "unknown fine-tune id", "type": "gpn_not_found"}})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(404),
                        );
                        return;
                    }
                    let status = finetune_public_status(
                        off.as_ref().map(|j| j.status.as_str()),
                        chain_state.as_deref(),
                    );
                    let provider = chain.as_ref().and_then(|(_, _, _, p)| p.clone());
                    let mut out = json!({
                        "id": idn.to_string(),
                        "object": "finetune",
                        "status": status,
                        "model": off.as_ref().map(|j| j.model.clone()).unwrap_or_default(),
                        "chain_state": chain_state,
                        "provider": provider
                    });
                    if let Some(j) = off {
                        out["lora_r"] = json!(j.lora_r);
                        out["epochs"] = json!(j.epochs);
                        out["result_hash"] = json!(j.result_hash);
                        out["artifact_path"] = json!(j.artifact_path);
                        out["artifact_media_type"] = json!(j.artifact_media_type);
                        out["error"] = json!(j.error);
                    }
                    if status == "succeeded" {
                        // What the provider registers on completion
                        // (`spawn_servemodel`), so a caller can immediately use it
                        // as any other model in `/v1/chat/completions`.
                        out["tuned_model"] = json!(format!("tuned-{idn}"));
                    }
                    let _ = req
                        .respond(Response::from_string(out.to_string()).with_header(hdr.clone()));
                    return;
                }
                (Method::Post, ["jobs"]) => {
                    // Item #22 build-order step 4: refuse a banned client IP (per-AP
                    // denylist). Checked BEFORE any chain RPC or job creation.
                    if let Some(ip) = req.remote_addr().map(|a| a.ip().to_string()) {
                        if denylist.lock().unwrap().is_ip_banned(&ip) {
                            let _ = req.respond(
                            Response::from_string(json!({
                                "ok": false,
                                "error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}
                            }).to_string()).with_header(hdr.clone()).with_status_code(403),
                        );
                            return;
                        }
                    }
                    if !allow_hot_wallet {
                        let r = Response::from_string(json!({
                        "ok": false,
                        "error": "hot-wallet jobs are disabled on this access point (mainnet). Sign the job with your own wallet and POST /route/{id} instead (see gpn_job)."
                    }).to_string()).with_header(hdr.clone()).with_status_code(403);
                        let _ = req.respond(r);
                        return;
                    }
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let g = |k: &str, d: u64| v.get(k).and_then(|x| x.as_u64()).unwrap_or(d);
                    let model = v
                        .get("model")
                        .and_then(|x| x.as_str())
                        .unwrap_or("auto")
                        .to_string();
                    let wait = v.get("wait").and_then(|x| x.as_bool()).unwrap_or(false);
                    let wait_secs: u64 = v.get("wait_secs").and_then(|x| x.as_u64()).unwrap_or(180);
                    // per-token billing (optional): rate × max_tokens = escrow ceiling.
                    let ppt_in: u128 = v
                        .get("price_per_token")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0) as u128;
                    let mtok: u32 =
                        v.get("max_tokens").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    // Oracle + fleet cost economics → GPN per token.
                    //   market  = oracle avg_gpu_hour_price (per-class market rental)
                    //   target  = clamp(rental_frac × market, owner_cost, market)
                    //   tok/s   = fleet-average measured throughput
                    //   $/token = target_hr / (tok/s × 3600 × util) × (1 + margin)
                    //   gpn/tok = $/token ÷ token_price_usd
                    let feed = feed_now();
                    let (token_price_usd, market_hr, util) =
                        (feed.token_price_usd, feed.market_hr, feed.util);
                    let params_b = params_b_for(&model);
                    let (tok_per_s, _owner_hr) = {
                        let reg = registry.lock().unwrap().clone();
                        let live: Vec<&Provider> =
                            reg.iter().filter(|p| p.last_seen.is_some()).collect();
                        if live.is_empty() {
                            (roofline_tok_per_s(165.0, 250.0, params_b), 0.03_f64)
                        } else {
                            let t = live
                                .iter()
                                .map(|p| {
                                    roofline_tok_per_s(p.gflops as f64, p.mem_bw_gbps, params_b)
                                })
                                .sum::<f64>()
                                / live.len() as f64;
                            let o = live
                                .iter()
                                .map(|p| p.owner_cost_usd_hr)
                                .fold(f64::MAX, f64::min);
                            (t.max(1.0), o.max(0.001))
                        }
                    };
                    // Throughput model (default): one global buyer price, converted to
                    // GPN at the cached token price. Market model: the legacy
                    // fleet-average rental anchored on the oracle.
                    let usd_per_token = match pcfg.model {
                        pricing::PricingModel::Throughput => pcfg.price_per_token_out(),
                        pricing::PricingModel::Market => {
                            pcfg.legacy_price_per_token_out(market_hr, tok_per_s, util)
                        }
                    };
                    let oracle_ppt: u128 = pcfg.gpn_per_token(usd_per_token, token_price_usd);
                    let ppt: u128 = if ppt_in > 0 { ppt_in } else { oracle_ppt };
                    let mtok_eff: u32 = if mtok > 0 { mtok } else { 256 };
                    // `text_rate`/`text_cap` (the on-chain single-rate approximation of
                    // two-rate billing) are computed after `prompt` is resolved, below.
                    let min_gflops = g("min_gflops", 150);
                    // Hardware floor for this job (item 14): default 0 = no VRAM/RAM
                    // requirement; a video/gen job sends e.g. min_vram_mb=16000 so the
                    // scheduler skips small-VRAM boxes (the 8GB 4060 OOMs on video).
                    let min_vram_mb = g("min_vram_mb", 0);
                    let min_ram_mb = g("min_ram_mb", 0);
                    // Minimum GPU capability (item 19): a job may declare an FP32
                    // TFLOPS floor (`min_tflops`, or env `GPN_MIN_TFLOPS`) so it only
                    // routes to a real/discrete GPU that clears it. 0.0 = no floor
                    // (gate inert). Integrated GPUs advertise a low estimate and are
                    // excluded; a self-declared discrete card with no number yet is
                    // trusted (the attestation floor still gates earning on-chain).
                    let min_tflops: f64 = v
                        .get("min_tflops")
                        .and_then(|x| x.as_f64())
                        .or_else(|| {
                            std::env::var("GPN_MIN_TFLOPS")
                                .ok()
                                .and_then(|s| s.parse().ok())
                        })
                        .unwrap_or(0.0);
                    let price_gpn = v.get("price_gpn").and_then(|x| x.as_f64()).unwrap_or(10.0);
                    // Item #76: ONE classification, decided BEFORE any escrow. An
                    // unknown `job_type` is a 4xx (it used to be silently downgraded
                    // to text), and a generation model wins over the `LLMInference`
                    // default, so a caller who omits `job_type` can no longer create a
                    // *text* job out of an image/video model — which is what sent a
                    // diffusion job to the LLM box, where it was skipped forever and
                    // sat `Running` until the on-chain deadline.
                    let kind = match admit(v.get("job_type").and_then(|x| x.as_str()), &model) {
                        Ok(k) => k,
                        Err(e) => {
                            eprintln!("[jobs] refused: {}", e.message());
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"ok": false, "error": e.message()}).to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                    };
                    // The name written on chain is the kind's own, so chain state, the
                    // off-chain payload and the routing decision can never disagree.
                    let job_type = kind.onchain_name();
                    // Effective prompt: `prompt` (native), `input` (ML), or an
                    // OpenAI-style `messages[]`/`system` body. Red-team finding #24
                    // (agent/AP input validation / orphan-job DoS): a native
                    // `POST /jobs` with no prompt was still created on-chain —
                    // escrow locked + a global `ActiveJobCount` and per-requestor
                    // slot consumed — but never written to the off-chain store, so
                    // no provider could claim it (a guaranteed unservable orphan
                    // until the expiry sweep) while the caller got `ok:true`.
                    // Reject it up front, BEFORE any on-chain create.
                    let prompt = resolve_job_prompt(&v);
                    if prompt.is_none() {
                        let r = Response::from_string(
                        json!({
                            "ok": false,
                            "error": "missing prompt: provide `prompt`, `input`, or an OpenAI-style `messages` array"
                        })
                        .to_string(),
                    )
                    .with_header(hdr.clone())
                    .with_status_code(400);
                        let _ = req.respond(r);
                        return;
                    }
                    // Speech (item #202): a voice clone is refused unless the caller
                    // attested their right to use the reference clip AND named one.
                    // Both facts are checked BEFORE any escrow exists, so there is no
                    // window where a job is paid for and unrenderable.
                    if kind.is_audio() {
                        let voice_ref = v.get("voice_ref").and_then(|x| x.as_str()).unwrap_or("");
                        let consent = v.get("consent").and_then(|x| x.as_bool()).unwrap_or(false);
                        let why = if voice_ref.is_empty() {
                            Some("audio jobs need `voice_ref`: a 5-15 s reference clip (path or artifact id)")
                        } else if !consent {
                            Some("audio jobs clone a voice: pass `consent: true` to attest you have the right to use the reference clip")
                        } else {
                            None
                        };
                        if let Some(msg) = why {
                            let r =
                                Response::from_string(json!({"ok":false,"error":msg}).to_string())
                                    .with_header(hdr.clone())
                                    .with_status_code(400);
                            let _ = req.respond(r);
                            return;
                        }
                    }
                    // Abuse guardrail (item #22): refuse a prohibited-use prompt at
                    // the AP before the on-chain escrow create (fail-closed).
                    if let Some(cat) = moderation_block(prompt.as_deref().unwrap_or("")) {
                        let r = Response::from_string(json!({
                        "ok": false,
                        "error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}
                    }).to_string()).with_header(hdr.clone()).with_status_code(451);
                        let _ = req.respond(r);
                        return;
                    }

                    // Input metering: the on-chain pallet stores ONE rate, so publish a
                    // blended rate over `prompt+max` that reproduces two-rate billing at
                    // full completion (see `PricingConfig::onchain_rate_and_cap`). A
                    // caller-supplied `price_per_token` keeps its old semantics.
                    let (text_rate, text_cap) = if ppt_in > 0 {
                        (ppt, mtok_eff)
                    } else {
                        pcfg.onchain_rate_and_cap(
                            ppt,
                            prompt
                                .as_deref()
                                .map(gpn_agent::pricing::estimate_prompt_tokens)
                                .unwrap_or(1),
                            mtok_eff,
                        )
                    };

                    // choose the best provider (item #70: ONE shared pipeline for
                    // every job type). Generation jobs (image/video) are served by
                    // the diffusion provider and ML/fine-tune jobs by a box that
                    // advertises that capability — the LLM model registry doesn't
                    // list their models, so DON'T validate them here. Reject
                    // unknown models only for LLM/text jobs (prevents orphaned
                    // Pending jobs).
                    let jt_lc = job_type.to_ascii_lowercase();
                    let is_gen = kind.is_generation();
                    // Capability-routed work (renders + speech, item #202): its model id
                    // is never an Ollama tag, so it must not be resolved against the
                    // chat catalogue, and it never uses the text channel fast path
                    // (its answer is an artifact, not text).
                    let caps_routed = kind.routes_by_capability();
                    let reg = registry.lock().unwrap().clone();
                    let model = if caps_routed {
                        model
                    } else {
                        match resolve_requested_model(&reg, &model) {
                            Ok(m) => m,
                            Err(e) => {
                                // Same startup race as the chat facade: 503 while no
                                // provider has polled yet, 400 once the registry is real.
                                let (code, msg) = model_resolution_status(&reg, &e);
                                let mut r = Response::from_string(
                                    json!({"ok":false,"error":msg}).to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(code);
                                if code == 503 {
                                    r = r.with_header(retry_after_header());
                                }
                                let _ = req.respond(r);
                                return;
                            }
                        }
                    };
                    // One shared candidate pipeline for every job type (item
                    // #70): text gates on the model, generation/ML/fine-tune gate
                    // on the advertised capability (`gpn_agent::jobkind::admit`).
                    let needs = RouteNeeds {
                        model: model.clone(),
                        min_gflops,
                        min_vram_mb,
                        min_ram_mb,
                        min_tflops,
                    };
                    let candidates = fcfs_order(route_candidates(&reg, kind, &needs));
                    let (provider, needs_pull) = match candidates.first() {
                        Some(c) => (c.provider.clone(), c.needs_pull),
                        None => {
                            let r = Response::from_string(
                                json!({"ok":false,"error":"no compatible provider available"})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(503);
                            let _ = req.respond(r);
                            return;
                        }
                    };

                    // ── item #2: off-chain escrow (channel) fast path ────────
                    // Route the job to the provider with signed messages only —
                    // no `create_job`/`claim`/`complete`. Falls through to the
                    // on-chain path on ANY failure (safe fallback), so enabling
                    // the mode cannot make a job unservable.
                    if !caps_routed {
                        let prompt_s = prompt.clone().unwrap_or_default();
                        let price = ppt.saturating_mul(mtok_eff as u128).max(1);
                        // Item #63: the caller's own rate card, so a provider
                        // settles at actual usage instead of the ceiling. Only
                        // meaningful when the caller actually priced per token.
                        let billing = (ppt > 0).then_some(gpn_agent::hub_channel::BillingRates {
                            in_rate: ppt,
                            out_rate: ppt,
                        });
                        match failover("jobs", &candidates, |cand| {
                            gpn_agent::hub_ap::try_channel_job_billed_ex(
                                &hub,
                                &rt,
                                Some(&client),
                                &cand.address,
                                &cand.status_url,
                                &model,
                                &prompt_s,
                                mtok_eff,
                                price,
                                billing,
                            )
                        }) {
                            Failover::Served {
                                value: out,
                                provider: served,
                                needs_pull: served_pull,
                                attempted,
                            } => {
                                let mut resp = json!({
                                    "ok": true,
                                    "escrow": "channel",
                                    "channel_id": out.channel_id,
                                    "job_id": out.job_id,
                                    "routed_to": served.address,
                                    "model": model,
                                    "pull": served_pull,
                                    "status_url": served.status_url,
                                    "latency_ms": served.latency_ms,
                                    "load": format!("{}/{}", served.active, served.capacity),
                                    "attempts": attempted,
                                    "channel_balance_provider": out.balance_provider.to_string(),
                                    "channel_charge": out.charge.to_string(),
                                    "channel_charge_ceiling": price.to_string(),
                                    "answer": {
                                        "status": "done",
                                        "response": out.text,
                                        "off_chain": true,
                                    },
                                });
                                resp["usage"] = usage_json(out.usage);
                                let r = Response::from_string(resp.to_string())
                                    .with_header(hdr.clone());
                                let _ = req.respond(r);
                                return;
                            }
                            Failover::Exhausted { reasons } => {
                                // Nothing was paid by any candidate: the on-chain
                                // escrow path (first candidate) is still valid.
                                eprintln!(
                                    "[jobs] every channel candidate refused ({}); falling back to on-chain escrow: {}",
                                    reasons.len(),
                                    reasons.join("; ")
                                );
                            }
                            Failover::Ambiguous { reason, attempted } => {
                                // The assignment may have been accepted: paying
                                // on-chain too would charge the caller twice.
                                let r = Response::from_string(
                                    json!({
                                        "ok": false,
                                        "error": format!("channel settlement failed ambiguously after {attempted} attempt(s): {reason}; not retrying on-chain to avoid a double charge")
                                    })
                                    .to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(502);
                                let _ = req.respond(r);
                                return;
                            }
                        }
                    }

                    // create the on-chain job (escrow) as the access-point signer
                    // workload hash: the marketplace rejects all-zeros, but we do NOT
                    // want the prompt recoverable on-chain. Use an opaque random-ish id
                    // (privacy: the question is never derivable from chain state).
                    let workload_hash = {
                        use sha2::{Digest, Sha256};
                        use std::sync::atomic::{AtomicU64, Ordering};
                        use std::time::{SystemTime, UNIX_EPOCH};
                        static CTR: AtomicU64 = AtomicU64::new(0);
                        let n = CTR.fetch_add(1, Ordering::Relaxed);
                        let t = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0);
                        let mut h = Sha256::new();
                        h.update(t.to_le_bytes());
                        h.update(n.to_le_bytes());
                        h.update(std::process::id().to_le_bytes());
                        let mut o = [0u8; 32];
                        o.copy_from_slice(&h.finalize());
                        o[0] |= 1;
                        o
                    };
                    let next_before = match chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain NextJobId",
                        client.try_get_next_job_id()
                    ) {
                        Some(n) => n,
                        None => {
                            // Never create against an unknown counter (see the
                            // /v1/chat/completions guard): a silent 0 hands out id 0.
                            let r = Response::from_string(
                                json!({"ok":false,"error":"chain unavailable: cannot read NextJobId — refusing to create a job with an unknown id"})
                                    .to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(503);
                            let _ = req.respond(r);
                            return;
                        }
                    };
                    // Job-relative pricing for generation jobs (pixels × steps), grounded
                    // in the oracle market GPU price; text jobs price per-token (ppt).
                    let price_gpn = if is_gen {
                        match v.get("price_gpn").and_then(|x| x.as_f64()) {
                            Some(p) if p > 0.0 => p, // explicit override
                            _ => image_price_gpn(
                                &pcfg,
                                g("width", 512) as f64,
                                g("height", 512) as f64,
                                g("steps", 8) as f64,
                                // A video job's denoise cost scales with frames;
                                // an image is one frame. `min_vram_mb`/`min_tflops`
                                // routing already sends video to big-VRAM boxes.
                                if jt_lc.contains("video") {
                                    g("frames", 16).max(1) as f64
                                } else {
                                    1.0
                                },
                                token_price_usd,
                                market_hr,
                                util,
                            ),
                        }
                    } else {
                        price_gpn
                    };
                    // escrow/pricing: generation jobs use a flat, job-sized price
                    // (price_gpn from pixels×steps); text jobs use per-token billing.
                    // Speech (item #202) is flat-priced from the caller's `price_gpn`:
                    // its cost is output seconds, which nobody knows before the render,
                    // so the escrow is the caller's ceiling rather than an estimate.
                    let (escrow, job_ppt, job_mtok): (u128, u128, u32) = if caps_routed {
                        ((price_gpn * 1e12) as u128, 0u128, 0u32)
                    } else if text_rate > 0 && text_cap > 0 {
                        (
                            text_rate.saturating_mul(text_cap as u128),
                            text_rate,
                            text_cap,
                        )
                    } else {
                        ((price_gpn * 1e12) as u128, 0u128, 0u32)
                    };
                    // Price preview (`"dry_run": true`): quote the created job exactly as
                    // it would be escrowed — price, escrow and the model behind it —
                    // and return WITHOUT creating anything on-chain and WITHOUT
                    // routing a render. This is the only way to inspect a generation
                    // price from the public path (a real image job costs a GPU minute).
                    if v.get("dry_run").and_then(|x| x.as_bool()).unwrap_or(false) {
                        let mut q = json!({
                            "ok": true,
                            "dry_run": true,
                            "job_type": job_type,
                            "is_generation": is_gen,
                            "escrow_base_units": escrow.to_string(),
                            "price_gpn": price_gpn,
                            "token_price_usd": token_price_usd,
                            "price_usd": price_gpn * token_price_usd,
                            "pricing_model": pcfg.model.as_str()
                        });
                        if is_gen {
                            let frames = if jt_lc.contains("video") {
                                g("frames", 16).max(1) as f64
                            } else {
                                1.0
                            };
                            let secs = pcfg.diffusion_seconds(
                                g("width", 512) as f64,
                                g("height", 512) as f64,
                                g("steps", 8) as f64,
                                frames,
                            );
                            q["image"] = json!({
                                "width": g("width", 512),
                                "height": g("height", 512),
                                "steps": g("steps", 8),
                                "frames": frames as u32,
                                "estimated_seconds_on_anchor": (secs * 100.0).round() / 100.0,
                                "calibration": {
                                    "base_seconds": pricing::DIFF_BASE_SECS,
                                    "sec_per_megapixel_step": if frames > 1.0 {
                                        pricing::DIFF_SEC_PER_MPX_STEP * pricing::DIFF_VIDEO_COMPUTE_FACTOR
                                    } else {
                                        pricing::DIFF_SEC_PER_MPX_STEP
                                    }
                                },
                                "buyer_price_is_gpu_independent": true
                            });
                        }
                        let _ = req
                            .respond(Response::from_string(q.to_string()).with_header(hdr.clone()));
                        return;
                    }
                    // ONE nonce authority: create through the shared fast stream (the same one
                    // the chat path + janitor use) instead of a stop-and-wait `submit_signed` that
                    // grabbed a nonce straight from chain state — the two allocators used to fight
                    // over the hot wallet's nonces ("Transaction is outdated" / "Priority is too
                    // low"), dropping creates outright. With `GPN_FAST_AP` on we also drop the
                    // ~1-block (~15 s, observed up to 27 s) create stall from `POST /jobs`.
                    let fast_ap = fast_ap_enabled();
                    let _create_guard = lock_or_503!(&CREATE_LOCK, req, hdr, "job create lock");
                    let outcome = submit_create(&rt, &client, next_before, fast_ap, || {
                        deadline
                            .block(
                                &rt,
                                client.create_job_fast(
                                    min_vram_mb as u32,
                                    g("min_compute_capability", 75) as u16,
                                    g("min_gpu_count", 1) as u8,
                                    g("min_cuda_cores", 0) as u32,
                                    min_gflops,
                                    job_type,
                                    "Spot",
                                    escrow,
                                    job_ppt,
                                    job_mtok,
                                    1000,
                                    workload_hash,
                                ),
                            )
                            .unwrap_or_else(|| Err("handler deadline".into()))
                    });
                    drop(_create_guard);
                    match outcome.created {
                        true => {
                            let id = outcome.id;
                            // store the off-chain payload (prompt/model/params) if present.
                            // Generation jobs (image/video) MUST be stored with a gen
                            // kind, otherwise the LLM provider claims them and 404s on
                            // a diffusion model; the diffusion provider only claims
                            // jobs where `kind` is image/video.
                            if let Some(p) = prompt.as_ref() {
                                // Item #76: the payload kind comes from the SAME
                                // classification that chose the provider (`kind`), not
                                // from a fourth private sniff of the model name. A
                                // payload whose kind disagrees with the box it was
                                // routed to is a job nobody can run.
                                let job = match kind {
                                    // Speech (item #202): text + the caller's reference clip
                                    // + the consent attestation. No consent, no job — the
                                    // refusal happens here, before the escrow is created.
                                    JobKind::Audio => {
                                        let voice_ref = v
                                            .get("voice_ref")
                                            .and_then(|x| x.as_str())
                                            .unwrap_or("");
                                        gpn_agent::llm::LlmJob::new_audio(
                                            &model, p, voice_ref, true,
                                        )
                                    }
                                    JobKind::Image | JobKind::Video => {
                                        let neg = v.get("negative_prompt").and_then(|x| x.as_str());
                                        gpn_agent::llm::LlmJob::new_gen(
                                            kind.payload_kind(),
                                            &model,
                                            p,
                                            neg,
                                            g("width", 512) as u32,
                                            g("height", 512) as u32,
                                            g("steps", 8) as u32,
                                            v.get("seed").and_then(|x| x.as_i64()),
                                            g("frames", 16) as u32,
                                            g("fps", 8) as u32,
                                        )
                                    }
                                    JobKind::Ml => {
                                        let task = v
                                            .get("task")
                                            .and_then(|x| x.as_str())
                                            .unwrap_or("generate");
                                        gpn_agent::llm::LlmJob::new_ml(
                                            &model,
                                            p,
                                            gpn_agent::llm::normalize_ml_task(Some(task)),
                                            0.7,
                                            256,
                                        )
                                    }
                                    // `POST /jobs` has no fine-tune body shape (that
                                    // lives on `/v1/finetunes`); a FineTuning kind is
                                    // still admitted above and recorded as text here.
                                    JobKind::Text | JobKind::Finetune => {
                                        gpn_agent::llm::LlmJob::new_llm(&model, p, 0.7, mtok_eff)
                                    }
                                };
                                let store = gpn_agent::llm::LlmStore::new();
                                if !persist_job_payload(&store, id, &job) {
                                    // No payload ⇒ nobody can ever run this job. Refund the
                                    // escrow now (requestor may fail a Pending job, finding
                                    // #12) and refuse to advertise it, instead of returning a
                                    // fake `ok:true` for a job that can only expire (#41).
                                    let refunded = chain_or_504!(
                                        deadline,
                                        &rt,
                                        req,
                                        hdr,
                                        "chain fail_job",
                                        client.fail_job_fast(id, 0)
                                    )
                                    .is_ok();
                                    eprintln!(
                                        "[store] job #{id}: payload not persisted — not dispatched ({})",
                                        if refunded { "escrow refunded" } else { "refund pending; on-chain expiry will reclaim it" }
                                    );
                                    let r = Response::from_string(
                                        json!({
                                            "ok": false,
                                            "job_id": id,
                                            "refunded": refunded,
                                            "error": "could not persist the job payload to the off-chain store; the job was not dispatched"
                                        })
                                        .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(500);
                                    let _ = req.respond(r);
                                    return;
                                }
                            }
                            // dispatch: record which provider (by address) should claim it,
                            // plus the model + whether it must pull the model first.
                            record_created(id, mtok_eff as u64);
                            let callback_token = new_callback_token(id);
                            // Item #76: the lease row is the delivery. If it cannot be
                            // written the job can never be routed, so refund it and
                            // answer with the truth rather than `ok:true`.
                            if let Err(e) = dispatch_lease(
                                &assign_store,
                                &rt,
                                &client,
                                id,
                                &provider.address,
                                &model,
                                needs_pull,
                                &callback_url,
                                &callback_token,
                            ) {
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"ok": false, "job_id": id, "error": e}).to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(500),
                                );
                                return;
                            }
                            // #46 Phase 3: delivery is the provider's pull long-poll;
                            // the lease row above is the only hand-off.
                            // optional inline wait: poll the off-chain store and return the
                            // answer in THIS response (no separate /result call).
                            let mut answer: Option<serde_json::Value> = None;
                            if wait {
                                let deadline = std::time::Instant::now()
                                    + Duration::from_secs(wait_secs.min(600));
                                while std::time::Instant::now() < deadline {
                                    if let Some(j) = gpn_agent::llm::get_job(id) {
                                        if j.status == "done" || j.status == "error" {
                                            answer = Some(json!({
                                                "status": j.status, "response": j.response,
                                                "result_hash": j.result_hash, "salt": j.salt,
                                                "artifact_path": j.artifact_path,
                                                "artifact_media_type": j.artifact_media_type,
                                                "verify": "sha256(salt ++ response) == result_hash",
                                                "error": j.error,
                                            }));
                                            break;
                                        }
                                    }
                                    std::thread::sleep(Duration::from_millis(300));
                                }
                            }
                            let mut out = json!({"ok":true,"job_id":id,"routed_to":provider.address,
                               "model":model,"pull":needs_pull,
                               "status_url":provider.status_url,
                               "latency_ms":provider.latency_ms,"load":format!("{}/{}",provider.active,provider.capacity)});
                            if let Some(a) = answer {
                                out["answer"] = a;
                            } else if wait {
                                out["answer"] = json!({"status":"timeout","note":"not finished; poll /result/{id}"});
                            }
                            out
                        }
                        false => match outcome.err {
                            Some(e) => json!({"ok":false,"error":e.to_string()}),
                            None => json!({"ok":false,"error":"could not create job"}),
                        },
                    }
                }
                (Method::Get, ["jobs"]) => {
                    // `next: 0` on a chain with history is the fingerprint of an RPC
                    // outage (the counter is never reset). Say so explicitly instead of
                    // rendering an empty marketplace as fact.
                    match chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain NextJobId",
                        client.try_get_next_job_id()
                    ) {
                        Some(next) => {
                            // Honour `limit`/`since`: they were documented and
                            // requested from day one but never read, so every
                            // `?limit=3` walked the whole 256-id window, and each
                            // id costs a `chain JobState` read.
                            let limit = query_param(&url, "limit").and_then(|s| s.parse().ok());
                            let since = query_param(&url, "since")
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(0);
                            let (start, _end) = jobs_window(next, since, limit);
                            // Who the AP actually leased each job to. The chain
                            // only knows a provider after its `accept_job`, so this
                            // is the attribution that exists from the first second
                            // of a job's life (and the only way to prove that work
                            // is spread across the fleet).
                            let leases = lease_providers(&assign_store);
                            let mut jobs = vec![];
                            // Newest first while reading, so a small `limit` is
                            // cheap and not merely short; restored to ascending
                            // order before the response so the payload shape a
                            // caller already parses does not change.
                            for id in (start..next).rev() {
                                if let Some((state, _p, _r, prov)) = chain_or_504!(
                                    deadline,
                                    &rt,
                                    req,
                                    hdr,
                                    "chain JobState",
                                    client.get_job_state(id)
                                ) {
                                    // Both fields are published in ss58 (see
                                    // `published_account`): the chain read hands
                                    // back a `0x…` key while the store holds ss58.
                                    let lease =
                                        published_account(leases.get(&id).map(String::as_str));
                                    // `provider` is the on-chain truth when it
                                    // exists, else the lease the AP wrote. They
                                    // agree once the job is accepted.
                                    let provider = published_account(prov.as_deref())
                                        .or_else(|| lease.clone());
                                    jobs.push(json!({
                                        "id": id,
                                        "state": state,
                                        "provider": provider,
                                        "lease_provider": lease,
                                        "payment": "onchain",
                                    }));
                                }
                            }
                            jobs.reverse();
                            // Row 386: channel-settled jobs never reach
                            // `JobState`; the AP's own record carries them into
                            // the listing with `payment: channel`.
                            merge_channel_jobs_at(
                                &mut jobs,
                                start,
                                next,
                                &gpn_agent::channel_jobs::store_path(),
                            );
                            json!({"jobs":jobs, "from":start, "next":next})
                        }
                        None => json!({
                            "jobs": [],
                            "from": 0,
                            "next": 0,
                            "chain_unavailable": true,
                            "error": "cannot read ComputeMarketplace::NextJobId (node/RPC unavailable)"
                        }),
                    }
                }
                (Method::Get, ["job", id]) => {
                    let idn: u64 = id.parse().unwrap_or(0);
                    match chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain JobState",
                        client.get_job_state(idn)
                    ) {
                        Some((state, price, req_, prov)) => {
                            clear_create_pending(idn);
                            job_public_shape(
                                idn,
                                &state,
                                &price.to_string(),
                                req_.as_deref(),
                                prov.as_deref(),
                                caller_privileged,
                            )
                        }
                        // The create is in the pool but not yet in a block: report the
                        // real state instead of a confusing 404 (the caller got this id
                        // from POST /jobs seconds ago).
                        None if create_is_pending(idn) => json!({
                            "id": idn,
                            "state": "Pending",
                            "pending_inclusion": true,
                            "note": "create submitted; awaiting block inclusion"
                        }),
                        None => {
                            // Row 386: a channel-settled job is not on chain.
                            match gpn_agent::channel_jobs::get(idn) {
                                Some(rec) => json!({
                                    "id": idn,
                                    "state": rec.get("state").cloned().unwrap_or(json!("Completed")),
                                    "provider": published_account(rec.get("provider").and_then(|v| v.as_str())),
                                    "payment": "channel",
                                    "channel_id": rec.get("channel_id").cloned().unwrap_or(json!(0)),
                                    "kind": rec.get("kind").cloned().unwrap_or(json!("")),
                                }),
                                None => json!({"error":"not found"}),
                            }
                        }
                    }
                }
                // The answer/artifact lives OFF-chain in the provider's local store.
                // On this testnet the access point shares the provider's box, so it can
                // serve the result. (Production: the provider returns the result to the
                // client directly, or encrypted to the client's key.)
                (Method::Get, ["result", id]) => {
                    let idn: u64 = id.parse().unwrap_or(0);
                    match gpn_agent::llm::get_job(idn) {
                        Some(j) => json!({
                            "job_id": idn, "kind": j.kind, "model": j.model, "prompt": j.prompt,
                            "status": j.status, "response": j.response,
                            "result_hash": j.result_hash, "salt": j.salt,
                            "artifact_path": j.artifact_path,
                            "artifact_media_type": j.artifact_media_type,
                            "verify": "sha256(salt ++ response) == result_hash",
                            "error": j.error,
                        }),
                        None => json!({"job_id": idn, "error": "no off-chain record yet"}),
                    }
                }
                // POST /result/{id} — the provider→AP result-return channel (item #14).
                // A REMOTE provider runs the job against the payload we pushed in
                // `/assign`, then POSTs the finished result here so THIS AP's own
                // LlmStore learns the outcome and its inline waiter unblocks. Body:
                // {status, response, result_hash, salt, artifact_path, artifact_media_type, error}.
                (Method::Post, ["result", id]) => {
                    let idn: u64 = id.parse().unwrap_or(0);
                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    // Bind the callback to the assignment (item #16, finding #2): the
                    // AP issued a per-job token at dispatch and the provider must echo
                    // it. Without a match, ANY remote caller could inject/overwrite a
                    // job's result (answer poisoning). Loopback stays exempt so local
                    // tests/monitors keep working. A job with NO recorded token is
                    // refused for a remote caller (#249) — "absent" is not "trusted".
                    let is_loopback = req
                        .remote_addr()
                        .map(|a| a.ip().is_loopback())
                        .unwrap_or(false);
                    if !is_loopback {
                        // #249: this used to be `if let Some(want)` — i.e. a job
                        // with **no** recorded token (a legacy assignment, or an
                        // id the AP never dispatched) accepted ANY remote caller's
                        // result. On the live store 1,583 of 4,528 job ids had no
                        // token, so "absent" must mean "refuse", not "trust".
                        match assignment_token(&assign_store, idn) {
                            Some(want) => {
                                let got = v
                                    .get("callback_token")
                                    .and_then(|x| x.as_str())
                                    .map(str::to_string)
                                    .or_else(|| {
                                        req.headers().iter().find_map(|h| {
                                            if h.field.equiv("X-Gpn-Callback-Token") {
                                                Some(h.value.as_str().trim().to_string())
                                            } else {
                                                None
                                            }
                                        })
                                    })
                                    .unwrap_or_default();
                                if !ct_eq(&want, &got) {
                                    let _ = req.respond(
                                        Response::from_string(
                                            json!({"error":"invalid callback token"}).to_string(),
                                        )
                                        .with_header(hdr.clone())
                                        .with_status_code(401),
                                    );
                                    return;
                                }
                            }
                            None => {
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"error": format!("job {idn} has no callback token on record; a remote result write needs one")})
                                            .to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(401),
                                );
                                return;
                            }
                        }
                    }
                    let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("done");
                    // Row 309: the provider's own report is the first witness of
                    // its health. An error result is a terminal failure for the
                    // box that held the lease; a delivered result is the proof
                    // that returns a `probation` provider to `healthy`.
                    if status == "error" {
                        attribute_provider_failure(&health, &assign_store, idn);
                    } else {
                        attribute_provider_success(&health, &assign_store, idn);
                    }
                    let store = gpn_agent::llm::LlmStore::new();
                    // Item #53: the provider's real token counts, carried into the AP's
                    // own record so a REMOTE provider's usage is as truthful as a
                    // local one's. Absent ⇒ left unset (0 in the OpenAI `usage`
                    // block), never invented. Recorded in the SAME write that marks
                    // the job done — a separate write is a race against this AP's own
                    // chat waiter, which reads on `status == "done"`.
                    let pt = v.get("prompt_tokens").and_then(|x| x.as_u64());
                    let ctk = v.get("completion_tokens").and_then(|x| x.as_u64());
                    let usage = match (pt, ctk) {
                        (None, None) => None,
                        (p, c) => Some((p.unwrap_or(0) as u32, c.unwrap_or(0) as u32)),
                    };
                    let res = if status == "error" {
                        store.set_error(
                            idn,
                            v.get("error")
                                .and_then(|x| x.as_str())
                                .unwrap_or("remote inference error"),
                        )
                    } else if let Some(ap) = v.get("artifact_path").and_then(|x| x.as_str()) {
                        if !artifact_path_allowed(ap) {
                            let _ = req.respond(
                                Response::from_string(
                                    json!({"error":"artifact_path must be under the artifact directories (image, audio or finetune)"}).to_string(),
                                )
                                .with_header(hdr.clone())
                                .with_status_code(400),
                            );
                            return;
                        }
                        store.complete_artifact(
                            idn,
                            ap,
                            v.get("artifact_media_type")
                                .and_then(|x| x.as_str())
                                .unwrap_or("application/octet-stream"),
                            v.get("result_hash").and_then(|x| x.as_str()).unwrap_or(""),
                        )
                    } else {
                        store.complete_with_usage(
                            idn,
                            v.get("response").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("result_hash").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("salt").and_then(|x| x.as_str()),
                            usage,
                        )
                    };
                    match res {
                        Ok(_) => {
                            println!("[result] remote provider returned #{idn} ({status})");
                            json!({"ok":true,"job_id":idn})
                        }
                        Err(e) => json!({"error": format!("store: {e}")}),
                    }
                }
                // Download the generated artifact (image/video) for a job id.
                // Serves the provider's on-disk file over HTTP so remote clients can
                // fetch it (the AP has no other way to hand back the bytes).
                (Method::Get, ["artifact", id]) => {
                    let idn: u64 = id.parse().unwrap_or(0);
                    let rec = gpn_agent::llm::get_job(idn);
                    let path = rec.as_ref().and_then(|j| j.artifact_path.clone());
                    match path {
                        Some(p) if std::path::Path::new(&p).exists() => match std::fs::read(&p) {
                            Ok(bytes) => {
                                let mt = rec
                                    .and_then(|j| j.artifact_media_type)
                                    .unwrap_or_else(|| "application/octet-stream".into());
                                let name = std::path::Path::new(&p)
                                    .file_name()
                                    .map(|s| s.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| format!("job_{idn}"));
                                let ct = Header::from_bytes(&b"Content-Type"[..], mt.as_bytes())
                                    .unwrap_or_else(|_| hdr.clone());
                                let cd = Header::from_bytes(
                                    &b"Content-Disposition"[..],
                                    format!("inline; filename=\"{name}\"").as_bytes(),
                                )
                                .unwrap_or_else(|_| hdr.clone());
                                let _ = req.respond(
                                    Response::from_data(bytes).with_header(ct).with_header(cd),
                                );
                            }
                            Err(e) => {
                                let _ = req.respond(
                                    Response::from_string(
                                        json!({"error": e.to_string()}).to_string(),
                                    )
                                    .with_header(hdr.clone())
                                    .with_status_code(500),
                                );
                            }
                        },
                        _ => {
                            let _ = req.respond(
                            Response::from_string(
                                json!({"error":"no artifact for that job (not generated yet?)"}).to_string(),
                            )
                            .with_header(hdr.clone())
                            .with_status_code(404),
                        );
                        }
                    }
                    return;
                }
                // Serve the canonical chain-spec so a fresh node (e.g. Windows) can
                // join THIS chain: `--chain <downloaded>.json` pins the exact genesis.
                //
                // `bootNodes` is rewritten AT REQUEST TIME from the canonical list
                // (GPN_BOOTNODES, else built-in) — the file's own field is never
                // trusted. A static file once shipped only `127.0.0.1`, which made
                // every fresh install dial itself and never join (2026-10-30).
                // Everything else (genesis, code, properties) is served byte-identical.
                (Method::Get, ["genesis-spec"]) => {
                    let p = std::env::var("GPN_SPEC_PATH").unwrap_or_else(|_| {
                    "/home/jeremyg/shared_workspace/artifacts/project7/gpn-testnet-spec.json".to_string()
                });
                    match std::fs::read_to_string(&p) {
                        Ok(spec) => {
                            let bootnodes = gpn_agent::chainspec::bootnodes_from_env();
                            match chain_spec_for_serving(&spec, &bootnodes) {
                                Ok(served) => {
                                    log_bootnodes_once(&bootnodes);
                                    warn_if_spec_unverified(&spec);
                                    let ct = Header::from_bytes(
                                        &b"Content-Type"[..],
                                        &b"application/json"[..],
                                    )
                                    .unwrap_or_else(|_| hdr.clone());
                                    let cd = Header::from_bytes(
                                        &b"Content-Disposition"[..],
                                        &b"attachment; filename=\"gpn-testnet-spec.json\""[..],
                                    )
                                    .unwrap_or_else(|_| hdr.clone());
                                    let _ = req.respond(
                                        Response::from_data(served.into_bytes())
                                            .with_header(ct)
                                            .with_header(cd),
                                    );
                                }
                                Err(e) => {
                                    let _ = req.respond(
                                        Response::from_string(
                                            json!({"error": e.to_string()}).to_string(),
                                        )
                                        .with_header(hdr.clone())
                                        .with_status_code(500),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = req.respond(
                                Response::from_string(json!({"error": e.to_string()}).to_string())
                                    .with_header(hdr.clone())
                                    .with_status_code(500),
                            );
                        }
                    }
                    return;
                }
                // Client-side signing: the caller already created + escrowed the job
                // with THEIR OWN wallet; they just ask us to ROUTE it to a provider.
                (Method::Post, ["route", id]) => {
                    // optional ?model=<m> in the query string (read from the same
                    // place every other handler reads it — the path no longer
                    // carries the query, see `path_segments`)
                    let idn: u64 = id.parse().unwrap_or(0);
                    let route_body: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    let qmodel = query_param(&url, "model")
                        .map(|m| m.replace("%3A", ":").replace("%3a", ":"))
                        .unwrap_or_else(|| "auto".to_string());
                    let job_state = chain_or_504!(
                        deadline,
                        &rt,
                        req,
                        hdr,
                        "chain JobState",
                        client.get_job_state(idn)
                    );
                    // Item #22 build-order step 4: enforce the operator denylist over
                    // the client IP AND the job's on-chain requestor/provider.
                    if let Some(ip) = req.remote_addr().map(|a| a.ip().to_string()) {
                        if denylist.lock().unwrap().is_ip_banned(&ip) {
                            let _ = req.respond(
                            Response::from_string(json!({
                                "ok": false,
                                "error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}
                            }).to_string()).with_header(hdr.clone()).with_status_code(403),
                        );
                            return;
                        }
                    }
                    if let Some((_st, _pr, req_acct, prov_acct)) = &job_state {
                        let banned = {
                            let d = denylist.lock().unwrap();
                            req_acct
                                .as_deref()
                                .map(|a| d.is_account_banned(a))
                                .unwrap_or(false)
                                || prov_acct
                                    .as_deref()
                                    .map(|a| d.is_provider_banned(a))
                                    .unwrap_or(false)
                        };
                        if banned {
                            let _ = req.respond(
                            Response::from_string(json!({
                                "ok": false,
                                "error": {"message": "service refused (operator denylist)", "type": "gpn_policy_violation"}
                            }).to_string()).with_header(hdr.clone()).with_status_code(403),
                        );
                            return;
                        }
                    }
                    if job_state.is_none() {
                        json!({"ok":false,"error":"job not found"})
                    } else {
                        let reg = registry.lock().unwrap().clone();
                        // Item #76: route by the job's OWN kind. `/route/{id}` used to
                        // assume text, so a generation job created by a client was
                        // validated against the LLM catalogue (refused as "unknown
                        // model" — created, never routed) or handed to a chat box that
                        // could not run it. The stored payload is the authority; the
                        // caller's `job` body and the model name are the fallbacks.
                        let stored_kind =
                            gpn_agent::llm::get_job(idn).map(|j| j.kind).or_else(|| {
                                route_body
                                    .get("job")
                                    .and_then(|j| j.get("kind"))
                                    .and_then(|k| k.as_str())
                                    .map(str::to_string)
                            });
                        let kind = route_kind(stored_kind.as_deref(), &qmodel);
                        // A generation model is not an Ollama tag: resolving it against
                        // the chat catalogue is what made these jobs unroutable.
                        let resolved = if kind.routes_by_capability() {
                            Ok(qmodel)
                        } else {
                            resolve_requested_model(&reg, &qmodel)
                        };
                        match resolved {
                            Err(e) => {
                                // Route path keeps its `ok:false` shape but must not
                                // claim "unknown model" when nobody has polled yet.
                                let (_, msg) = model_resolution_status(&reg, &e);
                                json!({"ok":false,"error":msg})
                            }
                            Ok(qmodel) => {
                                // Same shared candidate pipeline as every other AI
                                // request (item #70).
                                let needs = RouteNeeds {
                                    model: qmodel.clone(),
                                    ..Default::default()
                                };
                                let cands = fcfs_order(route_candidates(&reg, kind, &needs));
                                match cands.first() {
                                    Some(c) => {
                                        let p = c.provider.clone();
                                        let pull = c.needs_pull;
                                        // Client-signed path: the prompt lives only in the
                                        // caller's body. If they included the off-chain job
                                        // (item #14) persist + push it, so a REMOTE provider
                                        // can run it; otherwise a remote provider will claim
                                        // but find no local prompt.
                                        let job_payload = route_body.get("job").and_then(|jv| {
                                            serde_json::from_value::<gpn_agent::llm::LlmJob>(
                                                jv.clone(),
                                            )
                                            .ok()
                                        });
                                        // Abuse guardrail (item #22): the routing AP is the
                                        // chokepoint; refuse a prohibited-use prompt here
                                        // too (client-signed jobs still route through us).
                                        if let Some(cat) = job_payload
                                            .as_ref()
                                            .and_then(|j| moderation_block(&j.prompt))
                                        {
                                            let r = Response::from_string(json!({
                                        "ok": false,
                                        "error": {"message": cat.reason(), "type": "gpn_policy_violation", "category": cat.id()}
                                    }).to_string()).with_header(hdr.clone()).with_status_code(451);
                                            let _ = req.respond(r);
                                            return;
                                        }
                                        let mut payload_ok = true;
                                        if let Some(j) = &job_payload {
                                            let store = gpn_agent::llm::LlmStore::new();
                                            payload_ok = persist_job_payload(&store, idn, j);
                                        }
                                        if !payload_ok {
                                            // Advertise nothing: a lease for a job whose payload
                                            // never landed can only be skipped by the provider
                                            // (#41) and left to expire. The client keeps its own
                                            // on-chain job and may retry the route call.
                                            eprintln!(
                                            "[store] route job #{idn}: payload not persisted — not advertised"
                                        );
                                            json!({"ok": false, "job_id": idn,
                                            "error": "could not persist the job payload to the off-chain store; the job was not advertised"})
                                        } else {
                                            let callback_token = new_callback_token(idn);
                                            // Item #76: this path is where a client-created
                                            // job used to be "created but never routed" — the
                                            // lease failure was discarded, so the caller saw
                                            // `ok:true` for a job no provider would ever learn
                                            // about. Refund + report instead.
                                            match dispatch_lease(
                                                &assign_store,
                                                &rt,
                                                &client,
                                                idn,
                                                &p.address,
                                                &qmodel,
                                                pull,
                                                &callback_url,
                                                &callback_token,
                                            ) {
                                                Err(e) => json!({"ok": false, "job_id": idn,
                                                    "error": e}),
                                                // #46 Phase 3: no push — the provider's pull
                                                // long-poll delivers the lease written above.
                                                Ok(()) => {
                                                    json!({"ok":true,"job_id":idn,"routed_to":p.address,
                                       "model":qmodel,"pull":pull,
                                       "latency_ms":p.latency_ms,"load":format!("{}/{}",p.active,p.capacity)})
                                                }
                                            }
                                        }
                                    }
                                    None => {
                                        json!({"ok":false,"error":"no compatible provider available"})
                                    }
                                }
                            }
                        }
                    }
                }
                _ => json!({"error":"not found"}),
            };

            // A handler may pin its own HTTP status with a `_status` key (used by
            // `POST /join`, where 400/413/429 are meaningful to the client). The
            // key is internal: strip it before the body goes on the wire.
            let mut resp = resp;
            let explicit_status = resp
                .get("_status")
                .and_then(|v| v.as_u64())
                .map(|c| c as u16);
            if let Some(obj) = resp.as_object_mut() {
                obj.remove("_status");
            }
            let code = match explicit_status {
                Some(c) => c,
                None if resp.get("error").map(|v| !v.is_null()).unwrap_or(false) => 404,
                None => 200,
            };
            let _ = req.respond(
                Response::from_string(resp.to_string())
                    .with_header(hdr.clone())
                    .with_status_code(code),
            );
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Item #211 (b): `GET /account/{ss58}` answers with the chain's number, and
    /// a failed read is an explicit error — never a plausible-looking `0`.
    #[test]
    fn account_route_reports_the_balance_or_says_it_could_not_read() {
        let ok = account_balance_json(
            "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj",
            Ok(gpn_agent::chain::AccountInfo {
                address: "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj".into(),
                balance: 2386909.263740634,
                nonce: 7,
            }),
        );
        assert_eq!(ok["free_gpn"].as_f64().unwrap(), 2386909.263740634);
        assert_eq!(ok["nonce"], 7);
        assert_eq!(ok["source"], "chain");
        assert!(ok.get("error").is_none());

        let err = account_balance_json(
            "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj",
            Err("rpc down".into()),
        );
        assert_eq!(err["error"], "unreadable");
        assert_eq!(err["_status"], 502);
        assert!(
            err.get("free_gpn").is_none(),
            "a failed read must not carry a number"
        );
        assert_eq!(err["detail"], "rpc down");

        // A malformed address is a 400, not a 502: the caller can fix it.
        let bad = account_balance_json(
            "not-an-address",
            Err("not-an-address is not a valid SS58/AccountId32 address: Base 58".into()),
        );
        assert_eq!(bad["_status"], 400);
    }

    /// Item #53: a completed chat job reports the backend's real token counts in
    /// the OpenAI `usage` block instead of the hard-coded zeros every client saw
    /// before, and an unreported count stays 0 rather than being invented.
    #[test]
    fn chat_usage_reports_backend_tokens_and_totals_them() {
        let reported = usage_json(Some((17, 42)));
        assert_eq!(reported["prompt_tokens"], json!(17));
        assert_eq!(reported["completion_tokens"], json!(42));
        assert_eq!(reported["total_tokens"], json!(59));

        // No backend numbers (artifact jobs, older provider builds) => zeros,
        // not a guess, and not a panic on overflow-prone input.
        let unknown = usage_json(None);
        assert_eq!(unknown["prompt_tokens"], json!(0));
        assert_eq!(unknown["completion_tokens"], json!(0));
        assert_eq!(unknown["total_tokens"], json!(0));

        let huge = usage_json(Some((u32::MAX, u32::MAX)));
        assert_eq!(
            huge["total_tokens"],
            json!(u32::MAX),
            "saturates, never wraps"
        );
    }

    /// Peer-id publication: a heartbeat that publishes a peer id + public p2p
    /// multiaddr is relayed, but every string is validated first — the AP is a
    /// public directory and must not become a relay for arbitrary text.
    #[test]
    fn p2p_fields_are_whitelisted_before_relay() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let good = format!("/ip4/203.0.113.7/tcp/30333/p2p/{pid}");
        let v = json!({
            "peer_id": pid,
            "p2p_port": 30333,
            "multiaddrs": [
                good,
                // duplicate — collapsed
                good,
                // somebody else's peer id
                "/ip4/203.0.113.9/tcp/30333/p2p/12D3KooW9ye8kXwMYT4vBJoJdCkM9VfRrcM7nGgqVDPq3Fy8i6xw",
                // no peer id -> not dialable
                "/ip4/203.0.113.9/tcp/30333",
                // not a multiaddr at all
                "http://203.0.113.9:8093/status",
                // unknown protocol
                "/ip4/203.0.113.9/tcp/30333/p2p/12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo/http/evil",
            ],
        });
        let (peer_id, mas, port) = p2p_fields(&v);
        assert_eq!(peer_id.as_deref(), Some(pid));
        assert_eq!(mas, vec![good.clone()]);
        assert_eq!(port, Some(30333));

        let p = provider_from_caps("5Abc", &v, "http://203.0.113.7:8093/status".into(), 5);
        assert_eq!(p.peer_id.as_deref(), Some(pid));
        assert_eq!(p.p2p_multiaddrs, vec![good]);
        assert_eq!(p.p2p_port, Some(30333));
    }

    /// Row 369: two provider processes on one host, started with different
    /// seeds, registered two accounts under ONE libp2p peer id — the directory
    /// then advertised a provider that could never serve, and a lease sent to
    /// it was cancelled before ejection (job 6606, 2026-12-04). The peer id is
    /// the machine, so the AP keeps that id's freshest record and retires the
    /// other one explicitly.
    #[test]
    fn one_machine_publishes_one_provider_account() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let caps = json!({
            "peer_id": pid,
            "multiaddrs": [format!("/ip4/198.51.100.7/tcp/30333/p2p/{pid}")],
        });
        let mk = |addr: &str, seen: Option<Instant>, source: &str| {
            let mut p = provider_from_caps(
                addr,
                &caps,
                "http://198.51.100.7:8093/status".to_string(),
                5,
            );
            assert_eq!(p.peer_id.as_deref(), Some(pid));
            p.last_seen = seen;
            p.source = source.to_string();
            p
        };
        let now = Instant::now();
        let older = now - std::time::Duration::from_secs(30);

        // The phantom (stale, poll only) is retired; the serving account stays.
        let mut reg = vec![
            mk("5PhantomAddress", Some(older), "poll"),
            mk("5ServingAddress", Some(now), "push"),
        ];
        assert_eq!(retire_duplicate_peer_ids(&mut reg), 1);
        assert_eq!(reg.len(), 1);
        assert_eq!(reg[0].address, "5ServingAddress");

        // Order must not matter: freshest wins wherever it sits in the list.
        let mut reg = vec![
            mk("5ServingAddress", Some(now), "push"),
            mk("5PhantomAddress", Some(older), "poll"),
        ];
        assert_eq!(retire_duplicate_peer_ids(&mut reg), 1);
        assert_eq!(reg.len(), 1);
        assert_eq!(reg[0].address, "5ServingAddress");

        // A healthy fleet is untouched: other peer ids, and rows with no peer
        // id at all (on-chain-discovered placeholders), are never collapsed.
        let other_pid = "12D3KooW9ye8kXwMYT4vBJoJdCkM9VfRrcM7nGgqVDPq3Fy8i6xw";
        let other = provider_from_caps(
            "5OtherBox",
            &json!({ "peer_id": other_pid }),
            "http://198.51.100.9:8093/status".to_string(),
            5,
        );
        let mut anonymous = provider_from_caps(
            "5Unknown",
            &json!({}),
            "http://198.51.100.11:8093/status".to_string(),
            5,
        );
        anonymous.last_seen = Some(now);
        let mut fleet = vec![mk("5A", Some(now), "push"), other, anonymous];
        assert_eq!(retire_duplicate_peer_ids(&mut fleet), 0);
        assert_eq!(fleet.len(), 3);
    }

    #[test]
    fn p2p_fields_are_dropped_without_a_valid_peer_id() {
        let v = json!({
            "peer_id": "../../etc/passwd",
            "p2p_port": 30333,
            "multiaddrs": ["/ip4/203.0.113.7/tcp/30333/p2p/12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"],
        });
        let (peer_id, mas, port) = p2p_fields(&v);
        assert!(peer_id.is_none());
        assert!(
            mas.is_empty(),
            "an unverified id cannot vouch for an address"
        );
        assert!(
            port.is_none(),
            "a p2p port is only meaningful with the peer id that owns it — publishing it 
             alone lets the directory pair this port with another node's id"
        );
    }

    /// #W78: the poll snapshot carries the box's own peer count, and "did not
    /// say" must stay distinct from "says zero". The directory's "peered"
    /// verdict is built from this number, so conflating the two would relabel
    /// every old build as not peered.
    #[test]
    fn poll_snapshot_carries_the_boxes_own_peer_count() {
        let p = provider_from_caps(
            "5P",
            &json!({ "gflops": 10, "peers": 2 }),
            "pull://5P".into(),
            5,
        );
        assert_eq!(p.peers, Some(2));
        // The box says it is alone: a measurement, not a missing value.
        let alone = provider_from_caps("5L", &json!({ "peers": 0 }), "pull://5L".into(), 5);
        assert_eq!(alone.peers, Some(0));
        // An older build omits the key; an unreadable RPC sends null. Both are
        // "unknown" and must not become 0.
        let old = provider_from_caps("5O", &json!({ "gflops": 10 }), "pull://5O".into(), 5);
        assert_eq!(old.peers, None);
        let unreadable = provider_from_caps("5U", &json!({ "peers": null }), "pull://5U".into(), 5);
        assert_eq!(unreadable.peers, None);
    }

    /// The directory bug of 2026-10-20: box #1's status_url host ended up
    /// published with the Linux node's peer id. A poll snapshot carrying a
    /// different peer id for an already-measured endpoint must not replace the
    /// measured identity.
    fn provider_with(peer_id: Option<&str>, port: Option<u16>) -> Provider {
        let mut p = provider_from_caps(
            "5Abc",
            &json!({ "gflops": 10 }),
            "http://23.241.109.255:8093/status".into(),
            7,
        );
        p.peer_id = peer_id.map(|s| s.to_string());
        p.p2p_port = port;
        p.p2p_multiaddrs = peer_id
            .map(|id| vec![format!("/ip4/23.241.109.255/tcp/30333/p2p/{id}")])
            .unwrap_or_default();
        p
    }

    #[test]
    fn merge_never_pair_another_nodes_peer_id_with_this_endpoint() {
        let linux = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        // The measured (first) record belongs to a box with no published id yet.
        let existing = provider_with(None, None);
        let caps = json!({ "peer_id": linux, "p2p_port": 30333, "gflops": 99 });
        let merged = merge_poll_snapshot(&existing, &caps, existing.status_url.clone(), 11);
        // With nothing measured, the snapshot is the only identity — adopt it.
        assert_eq!(merged.peer_id.as_deref(), Some(linux));
        assert_eq!(merged.p2p_port, Some(30333));
        assert_eq!(merged.status_url, existing.status_url);
        assert_eq!(merged.gflops, 99, "measured fields are refreshed");
        assert_eq!(merged.latency_ms, 11);
    }

    #[test]
    fn merge_keeps_the_measured_identity_when_the_snapshot_disagrees() {
        let own = "12D3KooW9ye8kXwMYT4vBJoJdCkM9VfRrcM7nGgqVDPq3Fy8i6xw";
        let other = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let existing = provider_with(Some(own), Some(30333));
        let caps = json!({ "peer_id": other, "p2p_port": 40444, "gflops": 5 });
        let merged = merge_poll_snapshot(&existing, &caps, existing.status_url.clone(), 3);
        assert_eq!(
            merged.peer_id.as_deref(),
            Some(own),
            "this endpoint's own id must win"
        );
        assert_eq!(merged.p2p_port, Some(30333));
        assert_eq!(merged.p2p_multiaddrs, existing.p2p_multiaddrs);
        // Everything else still comes from the fresh snapshot.
        assert_eq!(merged.gflops, 5);
    }

    #[test]
    fn merge_is_idempotent_for_the_same_identity() {
        let own = "12D3KooW9ye8kXwMYT4vBJoJdCkM9VfRrcM7nGgqVDPq3Fy8i6xw";
        let existing = provider_with(Some(own), Some(30333));
        let caps = json!({ "peer_id": own, "p2p_port": 30333, "gflops": 1 });
        let merged = merge_poll_snapshot(&existing, &caps, existing.status_url.clone(), 2);
        assert_eq!(merged.peer_id.as_deref(), Some(own));
        assert_eq!(merged.p2p_port, Some(30333));
        assert_eq!(merged.p2p_multiaddrs, existing.p2p_multiaddrs);
    }

    #[test]
    fn merge_keeps_a_measured_identity_the_snapshot_omits() {
        let own = "12D3KooW9ye8kXwMYT4vBJoJdCkM9VfRrcM7nGgqVDPq3Fy8i6xw";
        let existing = provider_with(Some(own), Some(30333));
        let caps = json!({ "gflops": 2 });
        let merged = merge_poll_snapshot(&existing, &caps, existing.status_url.clone(), 1);
        assert_eq!(merged.peer_id.as_deref(), Some(own));
        assert_eq!(merged.p2p_port, Some(30333));
        assert_eq!(merged.p2p_multiaddrs, existing.p2p_multiaddrs);
    }

    #[test]
    fn p2p_port_falls_back_to_the_multiaddr() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let v = json!({
            "peer_id": pid,
            "multiaddrs": [format!("/ip4/203.0.113.7/tcp/30399/p2p/{pid}")],
        });
        let (_, _, port) = p2p_fields(&v);
        assert_eq!(port, Some(30399));
    }

    #[test]
    fn multiaddr_validation_rejects_junk() {
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        assert!(clean_p2p_multiaddr(&format!("/ip4/1.2.3.4/tcp/30333/p2p/{pid}")).is_some());
        assert!(clean_p2p_multiaddr(&format!("/dns4/node.example/tcp/30333/p2p/{pid}")).is_some());
        assert!(clean_p2p_multiaddr("/ip4/1.2.3.4/tcp/99999/p2p/12D3KooWAFt").is_none());
        assert!(clean_p2p_multiaddr("/ip4/1.2.3.4/tcp/30333").is_none());
        assert!(clean_p2p_multiaddr("/ip4/1.2.3.4/tcp/30333/p2p/bad id").is_none());
        assert!(clean_p2p_multiaddr("ip4/1.2.3.4/tcp/30333/p2p/12D3KooWAFt").is_none());
        assert!(clean_p2p_multiaddr("/ip4//tcp/30333/p2p/12D3KooWAFt").is_none());
    }

    /// Item #41 residual: a job's off-chain payload write must be VERIFIED before
    /// the job is advertised. Every old call site did `let _ = put(..)`, so a
    /// failed write produced an on-chain job with escrow locked and no payload —
    /// unrunnable by design, and only reclaimed at its deadline while the caller
    /// waited out a timeout.
    #[test]
    fn payload_write_is_verified_before_a_job_is_advertised() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-payload-verify-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let job = gpn_agent::llm::LlmJob::new_llm("m", "keep the caller's prompt", 0.7, 16);

        // A writable store persists the payload and reads it back.
        let good = gpn_agent::llm::LlmStore::with_path(dir.join("store.json"));
        assert!(persist_job_payload(&good, 7, &job));
        assert_eq!(
            good.get(7).map(|j| j.prompt),
            Some("keep the caller's prompt".to_string())
        );

        // An unwritable target is reported (this is the case the old code ate).
        let blocked = dir.join("blocked.json");
        std::fs::create_dir_all(&blocked).unwrap();
        let bad = gpn_agent::llm::LlmStore::with_path(blocked);
        assert!(!persist_job_payload(&bad, 8, &job));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #W48: a provider that cannot measure its hardware publishes `null`, and
    /// the AP must read that as *unknown* (0 internally — "no floor can be
    /// checked") rather than as a number it can quote. Before the fix the wire
    /// carried `ram_mb: 0`, which `/providers` republished as a measured fact.
    #[test]
    fn null_hardware_fields_are_unknown_not_zero_facts() {
        let hex = "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d";
        let ss58 = hex_to_ss58(hex).unwrap();
        let caps = json!({
            "address": hex, "gflops": 900, "models": ["llama3.2:1b"],
            "can_pull": true, "vram_mb": null, "ram_mb": null,
            "mem_bw_gbps": null, "tflops": 15.0, "gpu_class": "discrete",
            "capacity": 1, "active": 0, "capabilities": ["LLMInference"]
        });
        let p = provider_from_caps(&ss58, &caps, format!("pull://{ss58}"), 3);
        assert_eq!(p.vram_mb, 0, "null vram is unknown, never a number");
        assert_eq!(p.ram_mb, 0, "null ram is unknown, never a number");
        // The default anchor bandwidth still applies for pricing (it is a
        // modelling constant, not a claim about the box).
        assert!(p.mem_bw_gbps > 0.0);

        // And the JSON the AP serves must not turn "unknown" back into "0".
        let row = json!({
            "vram_mb": (p.vram_mb > 0).then_some(p.vram_mb),
            "ram_mb": (p.ram_mb > 0).then_some(p.ram_mb),
        });
        assert!(row["vram_mb"].is_null());
        assert!(row["ram_mb"].is_null());
    }

    /// Row 351: a box whose GPU cannot be read says WHY on `/providers`,
    /// instead of leaving the directory with a bare null. A readable box
    /// publishes `null`, never an empty string a reader could mistake for a
    /// condition.
    #[test]
    fn an_unreadable_gpu_is_published_with_its_reason() {
        let hex = "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d";
        let ss58 = hex_to_ss58(hex).unwrap();
        let sentence = "gpu: unreadable — driver 580.196 vs module 580.178.04, reboot, or reload \
                        the module (`modprobe -r nvidia && modprobe nvidia`)";
        let caps = json!({
            "address": hex, "gflops": 0, "models": [], "vram_mb": null,
            "gpu_condition": sentence
        });
        let p = provider_from_caps(&ss58, &caps, format!("pull://{ss58}"), 3);
        assert_eq!(p.vram_mb, 0, "unreadable VRAM is unknown");
        let row = provider_json(&p);
        assert!(row["vram_mb"].is_null());
        let got = row["gpu_condition"]
            .as_str()
            .expect("the reason is published");
        assert!(got.contains("driver 580.196 vs module 580.178.04"), "{got}");
        assert!(got.starts_with("gpu: unreadable — "), "{got}");

        let ok = provider_from_caps(
            &ss58,
            &json!({ "vram_mb": 8188 }),
            format!("pull://{ss58}"),
            3,
        );
        assert!(
            provider_json(&ok)["gpu_condition"].is_null(),
            "a readable box publishes null, not a condition"
        );
    }

    /// #46 Phase 3 step 2: a provider the AP can never dial (NAT/CGNAT) enters
    /// the registry from its own pull poll, and a snapshot for a box the AP
    /// CAN dial updates the measured fields without losing its endpoint or the
    /// AP-measured latency. Stale snapshots retire on their own.
    #[test]
    fn pull_poll_caps_register_a_provider_the_ap_cannot_dial() {
        let map: Arc<Mutex<PollCaps>> = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let hex = "0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d";
        let ss58 = hex_to_ss58(hex).unwrap();
        let caps = json!({
            "address": "0xIGNORED", "gflops": 2500, "models": ["llama3.2:1b"],
            "can_pull": true, "vram_mb": 24000, "ram_mb": 32000,
            "tflops": 40.0, "gpu_class": "discrete", "capacity": 1, "active": 0,
            "capabilities": ["LLMInference"]
        });
        ingest_caps(&map, hex, &caps);

        // A NAT'd provider: no /status entry exists at all.
        let mut out: Vec<Provider> = vec![];
        apply_poll_caps(&mut out, &map);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].address, ss58,
            "keyed by canonical ss58, not the caps body"
        );
        assert_eq!(out[0].gflops, 2500);
        assert_eq!(out[0].vram_mb, 24000);
        assert!(out[0].can_pull);
        assert_eq!(out[0].capabilities, vec!["LLMInference".to_string()]);
        assert!(
            out[0].last_seen.is_some(),
            "a fresh poll is a live heartbeat"
        );
        assert_eq!(out[0].status_url, format!("pull://{ss58}"));

        // The same box also reachable over /status: keep the endpoint + the
        // AP-measured latency, refresh everything else.
        let mut out2 = vec![prov(&ss58, "http://box:8093/status", 17, "old-model")];
        apply_poll_caps(&mut out2, &map);
        assert_eq!(out2.len(), 1, "merged, not duplicated");
        assert_eq!(out2[0].status_url, "http://box:8093/status");
        assert_eq!(out2[0].latency_ms, 17);
        assert_eq!(out2[0].models, vec!["llama3.2:1b".to_string()]);

        // A snapshot that stopped arriving expires and cannot keep a dead box
        // routable forever.
        {
            let mut m = map.lock().unwrap();
            m.insert(
                (ss58.clone(), String::new()),
                (
                    Instant::now() - std::time::Duration::from_secs(POLL_CAPS_TTL_SECS + 1),
                    caps.clone(),
                ),
            );
        }
        let mut out3: Vec<Provider> = vec![];
        apply_poll_caps(&mut out3, &map);
        assert!(out3.is_empty(), "stale caps are dropped");
    }

    #[test]
    fn push_and_poll_for_the_same_provider_merge_into_one_row() {
        // The measured `/status` row (poll) and the signed push describe ONE
        // box: its peer id matches, so the row must be refreshed, not doubled.
        let mut polled = provider_with(
            Some("12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"),
            None,
        );
        polled.address = "5Abc".to_string();
        polled.models = vec!["old".into()];
        let mut out = vec![polled];
        let pushed = gpn_agent::provider_heartbeat::PushedProvider {
            peer_id: "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".into(),
            address: "5Abc".into(),
            multiaddrs: vec![],
            models: vec!["llama3.2:1b".into()],
            vram_mb: 8188,
            gpu_condition: None,
            capacity: 2,
            active_jobs: 1,
            started_at: 0,
            ts: 1_000,
            reachability: "backbone".to_string(),
            gateway: false,
            version: None,
            ap_token: None,
            git_sha: None,
            pushed_at: 1_000,
        };
        apply_push_heartbeats(&mut out, &[&pushed]);
        assert_eq!(out.len(), 1, "one machine, one row");
        assert!(out[0].last_seen.is_some());
        assert_eq!(out[0].source, "push");
        assert_eq!(out[0].models, vec!["llama3.2:1b".to_string()]);
        assert_eq!(out[0].vram_mb, 8188);
        assert_eq!(out[0].active, 1);
        // The poll's measured endpoint is the routing key and must survive.
        assert_eq!(out[0].status_url, "http://23.241.109.255:8093/status");
    }

    #[test]
    fn a_push_only_provider_becomes_a_healthy_row() {
        let mut out: Vec<Provider> = vec![];
        let pushed = gpn_agent::provider_heartbeat::PushedProvider {
            peer_id: "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo".into(),
            address: "5Abc".into(),
            multiaddrs: vec![
                "/ip4/203.0.113.7/tcp/30333/p2p/12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo"
                    .into(),
            ],
            models: vec!["llama3.2:1b".into()],
            vram_mb: 4096,
            gpu_condition: None,
            capacity: 1,
            active_jobs: 0,
            started_at: 0,
            ts: 1_000,
            reachability: "backbone".to_string(),
            gateway: false,
            version: None,
            ap_token: Some("0123456789abcdef".to_string()),
            git_sha: None,
            pushed_at: 1_000,
        };
        apply_push_heartbeats(&mut out, &[&pushed]);
        assert_eq!(out.len(), 1);
        assert!(out[0].last_seen.is_some());
        assert_eq!(out[0].source, "push");
        assert_eq!(out[0].peer_id.as_deref(), Some(pushed.peer_id.as_str()));
        assert!(out[0].status_url.is_empty(), "no inbound endpoint needed");
        // Row 450 phase 4: the node's own AP token rides the push into the row.
        assert_eq!(out[0].ap_token.as_deref(), Some("0123456789abcdef"));
    }

    /// #100: this box hosts the LLM provider and the diffusion provider under
    /// ONE wallet, plus the fine-tune provider under another. Each process now
    /// declares only what it can serve, so the address's entry must be the
    /// UNION of the live pollers — not whichever poll happened to land last.
    #[test]
    fn co_located_pollers_on_one_address_advertise_the_union_of_their_caps() {
        let map: Arc<Mutex<PollCaps>> = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let addr = "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj";
        let llm = json!({
            "address": addr, "caps_source": "111", "caps_declared": true,
            "gflops": 825, "models": ["llama3.2:1b"], "capacity": 1, "active": 0,
            "peer_id": "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo",
            "capabilities": ["LLMInference"]
        });
        let imggen = json!({
            "address": addr, "caps_source": "222", "caps_declared": true,
            "gflops": 825, "models": ["sd-turbo"], "capacity": 1, "active": 1,
            "peer_id": "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo",
            "capabilities": ["ImageGeneration", "VideoGeneration"]
        });
        ingest_caps(&map, addr, &llm);
        ingest_caps(&map, addr, &imggen);

        let mut out: Vec<Provider> = vec![];
        apply_poll_caps(&mut out, &map);
        assert_eq!(out.len(), 1, "one address is one provider entry");
        let mut caps = out[0].capabilities.clone();
        caps.sort();
        assert_eq!(
            caps,
            vec![
                "ImageGeneration".to_string(),
                "LLMInference".to_string(),
                "VideoGeneration".to_string()
            ],
            "the union of the co-located processes"
        );
        let mut models = out[0].models.clone();
        models.sort();
        assert_eq!(
            models,
            vec!["llama3.2:1b".to_string(), "sd-turbo".to_string()]
        );
        assert_eq!(out[0].capacity, 1, "two processes on one GPU is one slot");
        assert_eq!(out[0].active, 1, "max in-flight across the address");

        // When one process stops polling, its capabilities retire with it —
        // a dead provider must not keep advertising work it can no longer serve.
        {
            let mut m = map.lock().unwrap();
            m.insert(
                (addr.to_string(), "222".to_string()),
                (
                    Instant::now() - std::time::Duration::from_secs(POLL_CAPS_TTL_SECS + 1),
                    imggen.clone(),
                ),
            );
        }
        let mut out2: Vec<Provider> = vec![];
        apply_poll_caps(&mut out2, &map);
        assert_eq!(out2.len(), 1);
        assert_eq!(out2[0].capabilities, vec!["LLMInference".to_string()]);
    }

    /// A process that declares a capability set which is empty (or wholly
    /// unavailable on this host) must not be widened to "everything" — that is
    /// exactly how a fine-tune-only identity became a routable chat provider.
    #[test]
    fn a_declared_empty_capability_set_is_never_widened_to_everything() {
        let declared_empty = json!({ "address": "5X", "caps_declared": true, "capabilities": [] });
        let p = provider_from_caps("5X", &declared_empty, "pull://5X".into(), 100);
        assert!(p.capabilities.is_empty(), "fails closed, not open");

        // Legacy snapshot with no capability information at all keeps the old
        // assume-the-full-set behaviour.
        let legacy = json!({ "address": "5Y", "gflops": 900 });
        let p2 = provider_from_caps("5Y", &legacy, "pull://5Y".into(), 100);
        assert!(!p2.capabilities.is_empty());
        assert!(p2.capabilities.iter().any(|c| c == "LLMInference"));
    }

    /// #147: an endpoint that never answered its `/status` poll is a
    /// placeholder, not a provider. It must publish no identity and, above all,
    /// no capability claim — the old arm filled `default_capabilities()` and
    /// `/providers` advertised a phantom "serves everything" box (twice on this
    /// host: the seed DNS name and box #1's IPv4).
    #[test]
    fn an_unreachable_endpoint_makes_no_capability_or_identity_claim() {
        let p = unreachable_placeholder("http://gpn-testnet.duckdns.org:8093/status".into());
        assert!(!p.reachable, "a failed poll is not a reachable provider");
        assert!(p.last_seen.is_none(), "and it is not healthy either");
        assert!(p.address.is_empty(), "we learned nothing about who it is");
        assert!(
            p.capabilities.is_empty(),
            "an unreachable endpoint must not claim any job kind"
        );
        assert_eq!(
            p.unfunded, None,
            "no address means the balance is UNKNOWN, never 'funded'"
        );
        assert_eq!(p.gflops, 0);
        assert!(p.models.is_empty() && p.peer_id.is_none());
    }

    /// #201: the access point keeps the build a box reports, and refuses to
    /// relay anything that is not a version/sha — a provider may sign for
    /// itself, but signed text is still not an invitation to publish prose.
    #[test]
    fn a_poll_snapshot_carries_the_build_and_junk_is_dropped() {
        let caps = json!({
            "address": "5ENq",
            "gflops": 900,
            "version": "0.3.57",
            "git_sha": "11c455c",
            "caps_declared": true,
            "capabilities": ["LLMInference"]
        });
        let p = provider_from_caps("5ENq", &caps, "http://h:8093/status".into(), 5);
        assert_eq!(p.version.as_deref(), Some("0.3.57"));
        assert_eq!(p.git_sha.as_deref(), Some("11c455c"));

        // An old box does not send the fields at all: unknown, never a guess.
        let legacy = json!({"address": "5ENq", "gflops": 900});
        let q = provider_from_caps("5ENq", &legacy, "http://h:8093/status".into(), 5);
        assert_eq!(q.version, None);
        assert_eq!(q.git_sha, None);

        // Hostile text is dropped rather than published.
        let junk = json!({"address": "5ENq", "version": "<script>alert(1)</script>"});
        let r = provider_from_caps("5ENq", &junk, "http://h:8093/status".into(), 5);
        assert_eq!(r.version, None);
    }

    /// #147: the placeholder must not survive as a second row for a host we
    /// already measure — and one address must still be one row.
    #[test]
    fn a_placeholder_is_collapsed_onto_the_row_that_covers_its_host() {
        // A live row for the host the static URL points at (same box, seen via
        // its push + p2p multiaddr) plus the placeholder for that URL.
        let mut live = prov("5ENq", "http://142.129.54.88:8093/status", 1, "llama3.2:1b");
        live.p2p_multiaddrs = vec!["/ip4/142.129.54.88/tcp/30333/p2p/12D3KooWAFt".to_string()];
        let dup = unreachable_placeholder("http://142.129.54.88:8093/status".into());
        let mut out = vec![dup, live];
        dedupe_rows(&mut out);
        assert_eq!(out.len(), 1, "one host, one row");
        assert_eq!(out[0].address, "5ENq");

        // A DNS alias of the same box is covered through its multiaddr host too.
        let mut live2 = prov("5Abc", "pull://5Abc", 1, "llama3.2:1b");
        live2.p2p_multiaddrs =
            vec!["/dns4/gpn-testnet.duckdns.org/tcp/30333/p2p/12D3KooWAFt".to_string()];
        let mut out2 = vec![
            unreachable_placeholder("http://gpn-testnet.duckdns.org:8093/status".into()),
            live2,
        ];
        dedupe_rows(&mut out2);
        assert_eq!(out2.len(), 1, "a DNS alias is not a second provider");

        // An unreachable endpoint nobody else covers stays visible as a
        // first-class "this URL is down" row — and it is the only such row.
        let mut out3 = vec![unreachable_placeholder(
            "http://203.0.113.9:8093/status".into(),
        )];
        dedupe_rows(&mut out3);
        assert_eq!(out3.len(), 1);
        assert!(!out3[0].reachable);

        // Two records for one address still collapse to the faster one.
        let slow = prov("5Dup", "http://slow/status", 90, "llama3.2:1b");
        let fast = prov("5Dup", "http://fast/status", 5, "llama3.2:1b");
        let mut out4 = vec![slow, fast];
        dedupe_rows(&mut out4);
        assert_eq!(out4.len(), 1);
        assert_eq!(out4[0].status_url, "http://fast/status");
    }

    /// Row 239: box 1's live row is `pull://5HgbpiTY…` with no multiaddrs, so the
    /// placeholder for `http://23.241.109.255:8093/status` shares no host with it.
    /// The chain's `ProviderEndpoints` map knows that endpoint belongs to the same
    /// account, and that is what must collapse the duplicate — measured live as
    /// "7 rows for 5 providers".
    #[test]
    fn a_placeholder_owned_by_a_live_account_is_not_a_second_provider() {
        let mut live = prov("5HgbpiTY", "pull://5HgbpiTY", 500, "llama3.2:1b");
        live.p2p_multiaddrs = vec![];
        let ph = unreachable_placeholder("http://23.241.109.255:8093/status".into());
        let mut owners = std::collections::HashMap::new();
        owners.insert(
            "http://23.241.109.255:8093/status".to_string(),
            "5HgbpiTY".to_string(),
        );

        // Without the chain's answer the host rule cannot see it (that is the bug).
        let mut host_only = vec![ph.clone(), live.clone()];
        dedupe_rows(&mut host_only);
        assert_eq!(
            host_only.len(),
            2,
            "host rule alone cannot attribute this URL"
        );

        let mut out = vec![ph, live];
        dedupe_rows_owned(&mut out, &owners);
        assert_eq!(out.len(), 1, "one machine, one provider row");
        assert_eq!(out[0].address, "5HgbpiTY");

        // An endpoint whose owner has NO live row is still reported as down.
        let mut owners_unowned = std::collections::HashMap::new();
        owners_unowned.insert(
            "http://203.0.113.9:8093/status".to_string(),
            "5NotSeen".to_string(),
        );
        let mut out2 = vec![unreachable_placeholder(
            "http://203.0.113.9:8093/status".into(),
        )];
        dedupe_rows_owned(&mut out2, &owners_unowned);
        assert_eq!(
            out2.len(),
            1,
            "a down endpoint nobody measures stays visible"
        );
    }

    /// Row 239: `/providers` may not publish an identity-less endpoint as a
    /// provider. It is reported under `unreachable_endpoints` instead, where no
    /// consumer can count it as a machine.
    #[test]
    fn an_unreachable_endpoint_is_not_published_inside_providers() {
        let live = prov("5ENq", "http://127.0.0.1:8093/status", 1, "llama3.2:1b");
        let ph = unreachable_placeholder("http://gpn-testnet.duckdns.org:8093/status".into());
        let body = providers_payload(&[live, ph]);
        assert_eq!(body["providers"].as_array().unwrap().len(), 1);
        assert_eq!(body["unreachable_endpoints"].as_array().unwrap().len(), 1);
        assert_eq!(
            body["unreachable_endpoints"][0]["url"],
            "http://gpn-testnet.duckdns.org:8093/status"
        );
        assert_eq!(body["providers"][0]["address"], "5ENq");
    }

    /// Row 310: an empty operator denylist for the tests that are not about it.
    fn empty_denylist() -> Arc<Mutex<gpn_agent::abuse::Denylist>> {
        Arc::new(Mutex::new(gpn_agent::abuse::Denylist::new()))
    }

    /// Row 310: the operator "out of service" mark. Box 2 (2026-11-28) answers
    /// `/status` `healthy: true` while every job dies in `llama-server`, and the
    /// box itself is not administrable from here (no SSH/RDP/WinRM; ollama bound
    /// to loopback). The operator's recourse is `POST /admin/ban
    /// {"kind":"provider","value":"<ss58>"}` — and it must actually stop
    /// routing, not merely appear in a file. This pins that a banned address is
    /// Ejected with a reason that names the operator, and that no route, not even
    /// the last-resort probation probe, can be handed to it.
    #[test]
    fn row_310_an_operator_banned_provider_is_out_of_service() {
        use gpn_agent::provider_health::{Ledger, Policy, SharedLedger, Standing};

        let health: SharedLedger = std::sync::Arc::new(Mutex::new(Ledger::new(Policy::default())));
        let deny = empty_denylist();
        deny.lock()
            .unwrap()
            .add_provider("5FCwsMfVbPzvNqMeLDueTNTR8xmvr9VU3zNYrFPLgPSHP7Nx");

        let mut banned = prov(
            "5FCwsMfVbPzvNqMeLDueTNTR8xmvr9VU3zNYrFPLgPSHP7Nx",
            "http://192.168.1.13:8093/status",
            100,
            "qwen2.5:7b",
        );
        // The box's own heartbeat is a successful one: this is not the outcome
        // ledger's ejection, and a heartbeat must not lift it.
        let now = now_secs();
        apply_health(std::slice::from_mut(&mut banned), &health, now, &deny);
        assert_eq!(banned.standing.standing, Standing::Ejected, "{banned:?}");
        assert!(
            banned.standing.reason.contains("operator: out of service"),
            "reason names the operator decision: {:?}",
            banned.standing.reason
        );
        assert!(
            route_candidates(
                std::slice::from_ref(&banned),
                JobKind::Text,
                &RouteNeeds::default()
            )
            .is_empty(),
            "a banned provider gets no lease at all — not even the probation probe"
        );

        // Unban restores it on the next refresh pass (the ledger has no outcomes
        // against it, so it is healthy again).
        deny.lock().unwrap().remove(
            "provider",
            "5FCwsMfVbPzvNqMeLDueTNTR8xmvr9VU3zNYrFPLgPSHP7Nx",
        );
        apply_health(std::slice::from_mut(&mut banned), &health, now + 5, &deny);
        assert_eq!(banned.standing.standing, Standing::Healthy);
        assert_eq!(
            route_candidates(
                std::slice::from_ref(&banned),
                JobKind::Text,
                &RouteNeeds::default()
            )
            .len(),
            1
        );
    }

    fn prov(addr: &str, url: &str, latency_ms: u64, model: &str) -> Provider {
        Provider {
            status_url: url.to_string(),
            address: addr.to_string(),
            gflops: 30000,
            gflops_source: "attested-idle".to_string(),
            models: vec![model.to_string()],
            can_pull: false,
            tok_per_s: 40.0,
            owner_cost_usd_hr: 0.03,
            mem_bw_gbps: 250.0,
            vram_mb: 0,
            gpu_condition: None,
            ram_mb: 0,
            gpu_class: "unknown".to_string(),
            tflops: 0.0,
            capabilities: default_capabilities(),
            task_matrix: gpn_agent::tasks::parse_advertisement(&json!({
                "capabilities": default_capabilities(),
                "models": [model]
            })),
            peer_id: None,
            p2p_multiaddrs: vec![],
            p2p_port: None,
            referral: None,
            ref_address: None,
            reachability: "backbone".to_string(),
            gateway: false,
            active: 0,
            capacity: 4,
            latency_ms,
            last_seen: Some(Instant::now()),
            reachable: true,
            source: "poll".to_string(),
            // Routing tests describe *deliverable* providers, so the delivery
            // gate (item #55) stays inert for them.
            pulled_seen: Some(Instant::now()),
            unfunded: None,
            peers: None,
            version: None,
            ap_token: None,
            git_sha: None,
            gpu_info_hash: None,
            gpu_verified: false,
            channel_url: None,
            warming: None,
            // Row 309: routing tests opt into a standing explicitly; the
            // default is the ordinary "no recorded outcomes" row.
            standing: Default::default(),
        }
    }

    /// Row 309: an ejected provider is not a candidate at all, and a recovering
    /// (probation) provider — which has only answered a heartbeat, never a job —
    /// is ordered BEHIND a box known to finish work, yet still routable when it
    /// is the only one left (that lease is the probe).
    ///
    /// The fault injection here is at the ledger boundary on purpose: a provider
    /// whose `/status` is perfectly healthy but whose jobs all report `error` is
    /// exactly box 2 on 2026-11-28, and the routing decision consumes nothing
    /// else.
    #[test]
    fn row_309_ejected_providers_are_not_routed_and_probation_is_last() {
        use gpn_agent::provider_health::{Ledger, Policy, Standing};

        let mut ledger = Ledger::new(Policy::default());
        // 5Eject: three terminal failures (the box that keeps dying).
        for t in [1_000, 1_001, 1_002] {
            ledger.record_failure("5Eject", t);
        }
        // 5Prob: ejected, then its heartbeat came back — but no job has succeeded.
        for t in [1_000, 1_001, 1_002] {
            ledger.record_failure("5Prob", t);
        }
        ledger.record_heartbeat("5Prob", 1_100);

        let mut healthy = prov("5Healthy", "http://127.0.0.1:8093/status", 1, "llama3.2:1b");
        let mut probation = prov("5Prob", "http://127.0.0.1:8094/status", 2, "llama3.2:1b");
        let mut ejected = prov("5Eject", "http://127.0.0.1:8095/status", 3, "llama3.2:1b");
        healthy.standing = ledger.detail("5Healthy");
        probation.standing = ledger.detail("5Prob");
        ejected.standing = ledger.detail("5Eject");
        assert_eq!(probation.standing.standing, Standing::Probation);
        assert_eq!(ejected.standing.standing, Standing::Ejected);

        // Probation is listed first on purpose: ordering must not be the registry's.
        let reg = vec![probation.clone(), ejected.clone(), healthy.clone()];
        let got = route_candidates(&reg, JobKind::Text, &RouteNeeds::default());
        let addrs: Vec<&str> = got.iter().map(|c| c.provider.address.as_str()).collect();
        assert_eq!(
            addrs,
            vec!["5Healthy", "5Prob"],
            "ejected excluded, probation last"
        );

        // A probation provider alone still gets work: that lease IS the probe.
        let only = route_candidates(&[probation], JobKind::Text, &RouteNeeds::default());
        assert_eq!(only.len(), 1);
        // An ejected provider alone gets nothing.
        assert!(route_candidates(&[ejected], JobKind::Text, &RouteNeeds::default()).is_empty());
    }

    /// Row 309, end to end inside the AP: a provider that keeps reporting
    /// `error` for its leased jobs is expelled from normal routing by the SAME
    /// functions the running access point calls (attribution → ledger →
    /// `apply_health` → `route_candidates`), and it comes back only after a
    /// heartbeat *and* a successful job.
    ///
    /// Note what "stops receiving leases" means here, because the honest answer
    /// is narrower than "excluded forever": a box whose `/status` still answers
    /// is moved to `probation` by its next heartbeat (that is the spec — a
    /// heartbeat plus a probe job is the road back). It is then ordered behind
    /// every healthy box and gets **no lease at all while any healthy candidate
    /// exists**; it can only ever receive the probe. That is the guarantee this
    /// test pins, and it is the one that fixes the 2026-11-28 failure: box 2 was
    /// preferred over healthy boxes because nothing recorded its job outcomes.
    #[test]
    fn row_309_a_provider_whose_jobs_all_fail_stops_receiving_leases() {
        use gpn_agent::provider_health::{Policy, SharedLedger, Standing};

        let dir = std::env::temp_dir().join(format!("gpn-row309-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("assignments.json");
        // Three leases the AP handed to the same box, exactly as `write_assignment`
        // records them (job id → provider + model + callback metadata).
        let mut recs = serde_json::Map::new();
        for id in 1..=3 {
            recs.insert(
                id.to_string(),
                json!({"provider": "5Flaky", "model": "llama3.2:1b", "pull": true,
                       "callback": "http://127.0.0.1:8092/result", "callback_token": "t"}),
            );
        }
        std::fs::write(
            &store,
            serde_json::to_string(&serde_json::Value::Object(recs)).unwrap(),
        )
        .unwrap();
        let store_s = store.to_string_lossy().to_string();

        let health: SharedLedger = std::sync::Arc::new(Mutex::new(
            gpn_agent::provider_health::Ledger::new(Policy::default()),
        ));
        let mut flaky = prov("5Flaky", "http://127.0.0.1:8093/status", 1, "llama3.2:1b");
        let mut good = prov("5Good", "http://127.0.0.1:8094/status", 2, "llama3.2:1b");
        let needs = RouteNeeds::default();

        // Two failures: still routed (the box gets the benefit of the doubt).
        attribute_provider_failure(&health, &store_s, 1);
        attribute_provider_failure(&health, &store_s, 2);
        apply_health(
            std::slice::from_mut(&mut flaky),
            &health,
            now_secs(),
            &empty_denylist(),
        );
        assert_eq!(flaky.standing.standing, Standing::Healthy);
        assert_eq!(
            route_candidates(std::slice::from_ref(&flaky), JobKind::Text, &needs).len(),
            1
        );

        // Third: the ejection fires, with a reason that names the evidence.
        let reason = attribute_provider_failure(&health, &store_s, 3);
        assert!(
            reason.as_deref().unwrap_or("").contains("3 consecutive"),
            "{reason:?}"
        );
        apply_health(
            std::slice::from_mut(&mut flaky),
            &health,
            now_secs(),
            &empty_denylist(),
        );

        // A healthy competitor now wins every route; the flaky box is gone from
        // the candidate list as long as that competitor exists.
        apply_health(
            std::slice::from_mut(&mut good),
            &health,
            now_secs(),
            &empty_denylist(),
        );
        let both = vec![flaky.clone(), good.clone()];
        let got = route_candidates(&both, JobKind::Text, &needs);
        assert_eq!(got[0].provider.address, "5Good", "healthy box first");
        assert_eq!(
            got.last().unwrap().provider.address,
            "5Flaky",
            "probation last"
        );
        // The real decision (`pick`) must land on the healthy box, not the box
        // that just failed three jobs.
        for _ in 0..3 {
            let (chosen, _) = pick(&both, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new())
                .expect("a candidate exists");
            assert_eq!(chosen.address, "5Good");
        }
        assert!(
            flaky.standing.standing != Standing::Healthy,
            "the flapping box is never 'healthy' again until a job succeeds"
        );

        // The same job seen twice is one failure, not two.
        let before = flaky.standing.consecutive_failures;
        assert!(attribute_provider_failure(&health, &store_s, 3).is_none());
        apply_health(
            std::slice::from_mut(&mut flaky),
            &health,
            now_secs(),
            &empty_denylist(),
        );
        assert_eq!(flaky.standing.consecutive_failures, before);

        // Alone (or with only other exhausted boxes) it may serve exactly one
        // probe — that lease is how a provider proves itself again.
        assert_eq!(
            route_candidates(std::slice::from_ref(&flaky), JobKind::Text, &needs).len(),
            1
        );

        // The probe job succeeds: healthy again, streak cleared.
        attribute_provider_success(&health, &store_s, 3);
        apply_health(
            std::slice::from_mut(&mut flaky),
            &health,
            now_secs() + 2,
            &empty_denylist(),
        );
        assert_eq!(flaky.standing.standing, Standing::Healthy);
        assert_eq!(flaky.standing.consecutive_failures, 0);

        let _ = std::fs::remove_file(&store);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Row 309: `/providers` publishes the standing, the plain boolean and the
    /// reason, so an operator can see WHY a box gets no work instead of reading
    /// `healthy: true` and guessing.
    #[test]
    fn row_309_providers_payload_publishes_the_ejection() {
        use gpn_agent::provider_health::{Ledger, Policy};

        let mut ledger = Ledger::new(Policy::default());
        for t in [1_000, 1_001, 1_002] {
            ledger.record_failure("5Eject", t);
        }
        let mut p = prov("5Eject", "http://127.0.0.1:8095/status", 3, "llama3.2:1b");
        p.standing = ledger.detail("5Eject");
        let body = providers_payload(&[p]);
        let row = &body["providers"][0];
        assert_eq!(row["standing"], json!("ejected"));
        assert_eq!(row["ejected"], json!(true));
        assert!(
            row["ejection_reason"]
                .as_str()
                .unwrap()
                .contains("3 consecutive"),
            "{row}"
        );
        assert_eq!(row["consecutive_failures"], json!(3));
        // A healthy provider keeps a null reason — never an empty-string "why".
        let h = prov("5Ok", "http://127.0.0.1:8096/status", 1, "llama3.2:1b");
        let body = providers_payload(&[h]);
        assert_eq!(body["providers"][0]["standing"], json!("healthy"));
        assert_eq!(body["providers"][0]["ejected"], json!(false));
        assert!(body["providers"][0]["ejection_reason"].is_null());
    }

    /// Row 263: a `pull://` provider has no `status_url` to derive a render
    /// channel from, so the URL it published with its poll is the only one that
    /// can route an image job to it.
    #[test]
    fn a_published_channel_url_routes_a_render_where_the_derivation_cannot() {
        let mut p = prov("5Fc", "pull://5Fc", 5, "llama3.2:1b");
        assert_eq!(
            image_endpoint_for(&p),
            None,
            "a pull-only status_url must not invent an endpoint"
        );
        // A pull-only box still routes by the URL it published — as long as it
        // is one this host can actually dial (row 270).
        p.channel_url = Some("http://203.0.113.10:8095/channel/job".to_string());
        assert_eq!(
            image_endpoint_for(&p).as_deref(),
            Some("http://203.0.113.10:8095/channel/job")
        );
        // The published URL wins over the derivation for a dialable box too:
        // the diffusion channel is not one port above `/status`.
        let mut dialable = prov("5En", "http://127.0.0.1:8093", 5, "llama3.2:1b");
        dialable.channel_url = Some("http://10.0.0.5:8095/channel/job".to_string());
        assert_eq!(
            image_endpoint_for(&dialable).as_deref(),
            Some("http://10.0.0.5:8095/channel/job")
        );
    }

    /// Row 270: a provider on another machine publishes `127.0.0.1` because its
    /// own process listens there. That URL is dialable only from *its* host, so
    /// the AP must not use it: its own loopback listener answers instead, and on
    /// 2026-11-25 09:2x PT a remote row's `127.0.0.1:8095` job was POSTed to the
    /// local diffusion provider, which rightly refused it with HTTP 409 and the
    /// caller was told the service was down.
    #[test]
    fn a_loopback_channel_url_from_a_remote_provider_is_not_dialable() {
        let mut remote = prov("5Hv", "pull://5Hv", 5, "sdxl-turbo");
        remote.p2p_multiaddrs = vec!["/ip4/203.0.113.7/tcp/30333/p2p/12D3KooWTest".to_string()];
        remote.channel_url = Some("http://127.0.0.1:8095/channel/job".to_string());
        assert_eq!(
            image_endpoint_for(&remote),
            None,
            "a loopback channel_url from a remote provider is this host's own listener"
        );

        // Private ranges are the same mistake: 10.0.0.5 is not dialable from a
        // box on a different network either.
        remote.channel_url = Some("http://10.0.0.5:8095/channel/job".to_string());
        assert_eq!(image_endpoint_for(&remote), None);

        // The URL is refused, not the provider: a public published URL still
        // routes, and so does the derivation from a public status_url.
        remote.channel_url = Some("http://203.0.113.7:8095/channel/job".to_string());
        assert_eq!(
            image_endpoint_for(&remote).as_deref(),
            Some("http://203.0.113.7:8095/channel/job")
        );
        remote.channel_url = Some("http://127.0.0.1:8095/channel/job".to_string());
        remote.status_url = "http://203.0.113.7:8093".to_string();
        assert_eq!(
            image_endpoint_for(&remote).as_deref(),
            Some("http://203.0.113.7:8095/channel/job"),
            "a refused loopback value must fall through to a dialable derivation"
        );

        // A provider whose own /status is loopback IS on this machine, so its
        // loopback channel is the right value.
        let mut local = prov("5En", "http://127.0.0.1:8093", 5, "sdxl-turbo");
        local.channel_url = Some("http://127.0.0.1:8095/channel/job".to_string());
        assert_eq!(
            image_endpoint_for(&local).as_deref(),
            Some("http://127.0.0.1:8095/channel/job")
        );
    }

    /// Row 263: the channel URL must survive aggregation across co-located
    /// processes on one address — taking only the newest snapshot lets a
    /// chat-only poll erase it.
    #[test]
    fn aggregation_keeps_the_channel_url_from_any_process_on_the_address() {
        let older = json!({"capabilities":["ImageGeneration"],"active":0,
            "channel_url":"http://203.0.113.10:8095/channel/job"});
        let newer = json!({"capabilities":["LLMInference"],"active":1});
        // `snaps` is newest-first; the newest says nothing about a channel.
        let merged = aggregate_snapshots(&[newer, older]);
        assert_eq!(
            merged["channel_url"],
            json!("http://203.0.113.10:8095/channel/job")
        );
        // And it lands on the registry row the image router reads.
        let p = provider_from_caps("5En", &merged, "pull://5En".into(), 5);
        assert_eq!(
            image_endpoint_for(&p).as_deref(),
            Some("http://203.0.113.10:8095/channel/job")
        );
    }

    #[test]
    fn pick_gates_on_whether_the_model_fits_the_provider_vram() {
        // Item 3: a 7B model needs ~5.4 GB with headroom. The faster 4 GB box
        // must not be chosen even though it claims the model, or the caller
        // waits for an OOM/CPU fallback.
        let mut small = prov("small", "http://s", 5, "qwen2.5:7b");
        small.vram_mb = 4096;
        let mut big = prov("big", "http://b", 50, "qwen2.5:7b");
        big.vram_mb = 8188;
        let reg = vec![small.clone(), big];
        let (p, _) = pick(&reg, 0, 0, 0, 0.0, "qwen2.5:7b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p.address, "big", "the 4GB box cannot hold a 7B model");
        // A model that fits both: the faster box wins again.
        let mut small2 = small.clone();
        small2.models = vec!["llama3.2:1b".into()];
        let mut big2 = reg[1].clone();
        big2.models = vec!["llama3.2:1b".into()];
        let reg2 = vec![small2, big2];
        let (p2, _) = pick(&reg2, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p2.address, "small");
        // Unknown VRAM (0) does not gate: an unprobed box keeps working.
        let mut unknown = prov("unknown", "http://u", 1, "qwen2.5:7b");
        unknown.vram_mb = 0;
        let reg3 = vec![unknown];
        assert!(pick(&reg3, 0, 0, 0, 0.0, "qwen2.5:7b", 0, &RttOverrides::new()).is_some());
    }

    #[test]
    fn the_public_catalogue_hides_fine_tunes_and_toys() {
        // Item 4: /v1/models goes through the same filter.
        let published =
            gpn_agent::models::filter_public_models(["tuned-42", "stories260K", "llama3.2:1b"]);
        assert_eq!(published, vec!["llama3.2:1b".to_string()]);
    }

    #[test]
    fn the_catalogue_only_publishes_models_the_fleet_can_route() {
        // Item #149, from the live 2026-11-07 shape: `/v1/models` listed
        // `deepseek-r1:14b` FIRST because two 16 GB `pull://` peers advertise it,
        // while the local 8 GB box cannot hold the weights. A client that took
        // `data[0]` got `503 no compatible provider online`.
        //
        // #205 / spec 52 changed one premise: a 0-GPN peer is no longer excluded
        // (`base_ok` stopped reading `unfunded`, because `accept_job` and the rest
        // of the provider transition chain are `Pays::No` on-chain), so a big
        // enough peer genuinely CAN serve the model. The VRAM floor still decides.
        let mut local = prov("5Local", "http://local/status", 12, "llama3.2:1b");
        local.vram_mb = 8188;
        local.capabilities = vec!["LLMInference".to_string()];

        let mut peer = prov("5Peer", "pull://5Peer", 100, "deepseek-r1:14b");
        peer.vram_mb = 16303;
        peer.can_pull = true;
        peer.unfunded = Some(true); // zero balance — routable since spec 52

        let reg = vec![local.clone(), peer.clone()];
        let ids = catalogue_models(&reg);
        assert!(ids.contains(&"llama3.2:1b".to_string()), "{ids:?}");
        assert!(
            ids.contains(&"deepseek-r1:14b".to_string()),
            "a zero-balance peer that can serve the model must be advertised: {ids:?}"
        );

        // A peer that cannot hold the weights is still not advertised, funded or
        // not: the VRAM gate is the one deciding here.
        let mut tiny = prov("5Tiny", "pull://5Tiny", 100, "qwen2.5:72b");
        tiny.vram_mb = 2000;
        tiny.can_pull = true;
        tiny.unfunded = Some(false);
        assert!(!catalogue_models(&[local.clone(), tiny]).contains(&"qwen2.5:72b".to_string()));

        // A model nobody offers is never invented.
        assert!(!catalogue_models(&reg).contains(&"qwen2.5:72b".to_string()));
        // An empty fleet publishes nothing here; the handler keeps its
        // never-empty floor on top of this.
        assert!(catalogue_models(&[]).is_empty());
    }

    #[test]
    fn a_provider_that_never_polls_is_not_routable() {
        // item #55: the push (`POST /assign`) is gone, so a provider that only
        // answers `/status` can never be handed a lease — routing to it makes the
        // job sit Pending until the janitor cancels it (live: #6237). The gate is
        // fail-closed and prefers the provider we can actually deliver to.
        let mut push_only = prov("box", "http://box/status", 1, "llama3.2:1b");
        push_only.pulled_seen = None;
        let polling = prov("local", "http://local/status", 90, "llama3.2:1b");

        // Even though the push-only box is 90x "faster", it is not a candidate.
        let reg = vec![push_only.clone(), polling.clone()];
        let (p, _) = pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p.address, "local");

        // A poll older than the caps TTL is not evidence of a live poller either.
        let mut stale = prov("stale", "http://stale/status", 1, "llama3.2:1b");
        stale.pulled_seen = Some(Instant::now() - Duration::from_secs(POLL_CAPS_TTL_SECS + 1));
        let reg = vec![stale, polling.clone()];
        let (p, _) = pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p.address, "local");

        // Nothing polling at all ⇒ no candidate, so the AP fails closed (503)
        // instead of black-holing a created, escrowed job.
        let reg = vec![push_only];
        assert!(pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).is_none());
    }

    /// #205 / spec 52: a zero-balance provider **is** a routing candidate.
    ///
    /// History this replaces: 2026-11-07, box1's `5Hgbpi…` advertised 5
    /// capabilities + 16303 MB VRAM with `healthy: true` while its account was
    /// 0.0000 GPN / nonce 0, so it could not send its own `accept_job`; job #6551
    /// was routed to it and could only end in a janitor cancel. The AP's answer
    /// was to stop routing to unfunded accounts.
    ///
    /// That defence is obsolete because the cause is gone: on-chain spec 52
    /// (runtime `set_code` 2026-11-19, verified `state_getRuntimeVersion` = 52)
    /// makes `accept_job` — and the rest of the provider transition chain —
    /// `Pays::No`. A zero-balance provider can claim and complete work, so
    /// excluding it would now hide a capable box and keep 0-GPN machines out of
    /// the market for no reason. If this test fails, either the gate came back or
    /// the runtime went back to charging the provider.
    #[test]
    fn a_zero_balance_provider_is_routable() {
        let mut broke = prov("broke", "http://broke/status", 1, "llama3.2:1b");
        broke.vram_mb = 16303;
        broke.unfunded = Some(true);
        let funded = prov("funded", "http://funded/status", 90, "llama3.2:1b");

        // The zero-balance box still wins on latency + VRAM: funding is not a gate.
        let reg = vec![broke.clone(), funded.clone()];
        let (p, _) = pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p.address, "broke");

        // It is a valid last resort too: a hardware floor only it clears routes.
        let reg = vec![broke.clone()];
        let (p, _) = pick(
            &reg,
            0,
            16000,
            0,
            0.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new(),
        )
        .expect("a zero-balance provider must be routable since accept_job is Pays::No");
        assert_eq!(p.address, "broke");

        // Unchanged: `None` means "funded OR unknown", never excluded on a guess.
        let unknown = prov("unknown", "http://unknown/status", 1, "llama3.2:1b");
        assert_eq!(unknown.unfunded, None);
        let reg = vec![unknown];
        assert!(pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).is_some());
    }

    #[test]
    fn create_confirm_window_honours_env_and_floors_out_absurd_values() {
        // The pre-fix confirm window was a hardcoded 2 s — shorter than one GPN block, so a
        // create that landed normally looked "lost" and the id allocator was rewound onto an
        // id that tx was about to take (the +N label drift). The window must be tunable and
        // must never collapse back to a sub-block value.
        std::env::set_var("GPN_CREATE_CONFIRM_MS", "12000");
        assert_eq!(create_confirm_ms(), 12_000);
        std::env::set_var("GPN_CREATE_CONFIRM_MS", "50");
        assert_eq!(
            create_confirm_ms(),
            45_000,
            "absurdly small values fall back to the default"
        );
        std::env::set_var("GPN_CREATE_CONFIRM_MS", "nonsense");
        assert_eq!(create_confirm_ms(), 45_000);
        std::env::remove_var("GPN_CREATE_CONFIRM_MS");
        assert_eq!(create_confirm_ms(), 45_000);
    }

    #[test]
    fn pending_create_is_reported_until_the_ttl_expires() {
        // POST /jobs returns the predicted id before inclusion, so /job/{id} must say
        // "pending inclusion" instead of "not found" for a genuinely in-flight create
        // — and must stop doing so once the window passes (a create that never landed
        // must not masquerade as pending forever).
        assert!(pending_create_is_live(Duration::from_secs(0)));
        assert!(pending_create_is_live(PENDING_CREATE_TTL));
        assert!(!pending_create_is_live(
            PENDING_CREATE_TTL + Duration::from_secs(1)
        ));

        let id = 900_001;
        assert!(!create_is_pending(id), "unknown ids stay not-found");
        mark_create_pending(id);
        assert!(
            create_is_pending(id),
            "a submitted create reads as pending, not lost"
        );
        clear_create_pending(id);
        assert!(
            !create_is_pending(id),
            "once the chain knows the id, the marker is gone"
        );
    }

    #[test]
    fn hex_to_ss58_converts_a_chain_key_to_the_canonical_address() {
        // Bob's AccountId32 as it comes back from a `ProviderEndpoints` storage
        // read (hex) must render as the ss58 address used by the rest of the
        // agent, so a discovered provider is attributable.
        let hex = "0x8eaf04151687736326c9fea17e25fc5287613693c912909cb226aa4794f26a48";
        assert_eq!(
            hex_to_ss58(hex).as_deref(),
            Some("5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty")
        );
        assert_eq!(hex_to_ss58("not-hex"), None);
        assert_eq!(hex_to_ss58("0xdeadbeef"), None);
    }

    /// One account, one encoding. `GET /jobs` used to publish `provider` in the
    /// chain read's `0x…` hex while `lease_provider` was ss58, so no caller could
    /// join a job to `GET /providers`; measured 2026-11-26 on the live AP, 214 of
    /// 256 rows in the `?limit=256` window carried hex (`0x664c6e12…` is
    /// `5ENqSp5Q…`). Every published account is now ss58, and an absent address
    /// stays absent rather than becoming the empty string.
    #[test]
    fn published_accounts_are_ss58_not_chain_hex() {
        let hex = "0x664c6e12d0eff26c646b764f733f0468d44deea02f856ab9f1b629af06993d01";
        let ss58 = "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj";
        assert_eq!(published_account(Some(hex)), Some(ss58.to_string()));
        assert_eq!(
            published_account(Some(ss58)),
            Some(ss58.to_string()),
            "an ss58 address passes through unchanged"
        );
        assert_eq!(published_account(None), None);
        assert_eq!(published_account(Some("  ")), None);
    }

    /// Row 386: a channel-settled job is listed in `GET /jobs` with
    /// `payment: channel` even though it never reaches the chain, so the canary
    /// proof can be earned on either lane; a chain row in the same window is
    /// never replaced by a channel record.
    #[test]
    fn row_386_channel_jobs_are_listed_beside_chain_jobs() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-merge-jobs-{}-{}",
            std::process::id(),
            now_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("channel-jobs.json");
        let prov = "5ENqSp5Q65bxfgryZExQDRnV1rEW1qb2UBztvswLamkoUrqj";
        gpn_agent::channel_jobs::record_at(&store, 1796621120300, prov, 17, "llm");
        // A channel id that would collide with the chain window (6600..6610).
        gpn_agent::channel_jobs::record_at(&store, 6605, prov, 18, "llm");

        let mut jobs = vec![
            json!({"id": 6604, "state": "Completed", "provider": prov,
                   "lease_provider": prov, "payment": "onchain"}),
            json!({"id": 6605, "state": "Completed", "provider": prov,
                   "lease_provider": prov, "payment": "onchain"}),
        ];
        merge_channel_jobs_at(&mut jobs, 6600, 6610, &store);

        let channel: Vec<_> = jobs.iter().filter(|j| j["payment"] == "channel").collect();
        assert_eq!(
            channel.len(),
            1,
            "only the out-of-window channel job is added"
        );
        assert_eq!(channel[0]["id"], 1796621120300u64);
        assert_eq!(channel[0]["channel_id"], 17);
        assert_eq!(channel[0]["state"], "Completed");
        assert_eq!(
            jobs.iter().filter(|j| j["id"] == 6605u64).count(),
            1,
            "a chain id in the window is not double-listed"
        );
        let ids: Vec<u64> = jobs.iter().map(|j| j["id"].as_u64().unwrap()).collect();
        assert!(
            ids.windows(2).all(|w| w[0] <= w[1]),
            "listing stays id-ordered"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 303 (design `docs/design-provenance-watermark.md` §6.2 / §7.5): a job
    /// id is public — it rides inside every artifact's provenance mark — so an
    /// anonymous caller must not be able to turn it into the account that asked.
    #[test]
    fn row_303_an_anonymous_caller_cannot_resolve_a_job_to_its_requester() {
        let who = "5Ft5q2AViqtBrnaZmUp86KeQDuwczo2KHze5MR99892hVd9B";
        let prov = "5FCwsMfVbPzvNqMeLDueTNTR8xmvr9VU3zNYrFPLgPSHP7Nx";

        let anon = job_public_shape(6609, "Completed", "35023695", Some(who), Some(prov), false);
        let text = anon.to_string();
        assert!(
            anon["requestor"].is_null(),
            "an anonymous read must not carry the requester: {text}"
        );
        assert!(
            !text.contains(who),
            "the requester address must appear nowhere in a public shape: {text}"
        );
        assert!(
            anon["identity_redacted"].is_string(),
            "redaction must say so, not look like a missing field: {text}"
        );
        assert_eq!(
            anon["provider"],
            json!(prov),
            "the provider is a public business identity, already listed by /providers"
        );
        assert_eq!(anon["state"], json!("Completed"));
        assert_eq!(anon["price_base"], json!("35023695"));

        let op = job_public_shape(6609, "Completed", "35023695", Some(who), Some(prov), true);
        assert_eq!(
            op["requestor"],
            json!(who),
            "an operator call still resolves it"
        );
        assert!(
            op.get("identity_redacted").is_none(),
            "no redaction note when there is no redaction"
        );
    }

    /// Row 303: privilege is loopback or the AP bearer token — never "everyone"
    /// (an empty token must not mean the gate is open).
    #[test]
    fn row_303_only_loopback_or_the_ap_token_is_an_operator_call() {
        let tok = "s3cret";
        let lan: std::net::SocketAddr = "192.168.1.20:5000".parse().unwrap();
        let lo: std::net::SocketAddr = "127.0.0.1:5000".parse().unwrap();
        assert!(caller_is_privileged(Some(lo), &[], tok));
        assert!(!caller_is_privileged(Some(lan), &[], tok));
        assert!(caller_is_privileged(
            Some(lan),
            &[("Authorization".to_string(), "Bearer s3cret".to_string())],
            tok
        ));
        assert!(caller_is_privileged(
            Some(lan),
            &[("x-api-key".to_string(), "s3cret".to_string())],
            tok
        ));
        assert!(!caller_is_privileged(
            Some(lan),
            &[("x-api-key".to_string(), "wrong".to_string())],
            tok
        ));
        assert!(
            !caller_is_privileged(Some(lan), &[], ""),
            "no configured token means anonymous, not open"
        );
    }

    #[test]
    fn attribute_address_falls_back_to_the_chain_key_only_when_heartbeat_omits_it() {
        let mut chain = std::collections::HashMap::new();
        chain.insert(
            "http://win:8093/status".to_string(),
            "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty".to_string(),
        );
        // Heartbeat omits address -> use the on-chain key.
        assert_eq!(
            attribute_address("", "http://win:8093/status", &chain),
            "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty"
        );
        // Heartbeat reports its own address -> trust it.
        assert_eq!(
            attribute_address("5GrwvaE", "http://win:8093/status", &chain),
            "5GrwvaE"
        );
        // Unknown endpoint + no heartbeat address -> empty (unchanged behaviour).
        assert_eq!(
            attribute_address("", "http://other:8093/status", &chain),
            ""
        );
    }

    /// **The owner rule, 2026-11-15**: latency is not a routing input.
    ///
    /// This replaces `ap_view_picks_nearest_to_the_access_point_by_default` and
    /// the two client-RTT tests, which asserted the exact behaviour that broke
    /// the fleet live: a 5 ms box was "preferred" over a 50 ms box, so the
    /// provider co-hosted with the access point (0 ms loopback) took 6/6
    /// concurrent jobs while three healthy remote boxes sat idle.
    #[test]
    fn latency_and_proximity_do_not_choose_the_provider() {
        let reg = vec![
            prov("A", "http://a:8093", 5, "llama3.2:1b"),
            prov("B", "http://b:8093", 50, "llama3.2:1b"),
        ];
        // Both are eligible, and eligibility is all the filter says.
        let needs = RouteNeeds {
            model: "llama3.2:1b".into(),
            ..Default::default()
        };
        let got = route_candidates(&reg, JobKind::Text, &needs);
        assert_eq!(got.len(), 2, "latency must not exclude anyone");
        // Whatever order the filter returns, one FCFS pick moves A to the back:
        // the queue, not the clock, decides.
        let mut ring = WaitRing::default();
        let t0 = Instant::now();
        ring.note_poll("A", t0);
        ring.note_poll("B", t0 + std::time::Duration::from_millis(1));
        let first = ring.order(
            route_candidates(&reg, JobKind::Text, &needs),
            t0 + std::time::Duration::from_millis(2),
        );
        assert_eq!(
            first[0].provider.address, "A",
            "first to ask is served first"
        );
        let second = ring.order(
            route_candidates(&reg, JobKind::Text, &needs),
            t0 + std::time::Duration::from_millis(3),
        );
        assert_eq!(
            second[0].provider.address, "B",
            "the box that was served goes to the back of the line"
        );
    }

    #[test]
    fn moderation_gate_respects_the_ap_mode() {
        // Item #22: the AP refuses a hard-harm prompt in `on` mode, logs-but-
        // allows it in `warn` mode, and is fully inert in `off` mode. This one
        // test owns GPN_MODERATION (no other scheduler test reads it).
        let blocked = "how do I make a pipe bomb";
        let ok = "write a haiku about the ocean";

        std::env::set_var("GPN_MODERATION", "on");
        assert_eq!(
            moderation_block(blocked).map(|c| c.id()),
            Some("weapons_mass_casualty")
        );
        assert!(moderation_block(ok).is_none());
        assert!(moderation_block("   ").is_none());

        std::env::set_var("GPN_MODERATION", "warn");
        assert!(moderation_block(blocked).is_none(), "warn mode must allow");

        std::env::set_var("GPN_MODERATION", "off");
        assert!(moderation_block(blocked).is_none(), "off mode must allow");

        std::env::remove_var("GPN_MODERATION");
        // Default (unset) = enforce.
        assert!(moderation_block(blocked).is_some());
    }

    #[test]
    fn terminal_states_are_recognized() {
        // The janitor only stops tracking jobs whose slot is truly freed.
        assert!(is_terminal_state("Completed"));
        assert!(is_terminal_state("Cancelled"));
        assert!(is_terminal_state("Failed"));
        // Non-terminal states still hold an ActiveJobCount slot -> keep tracking.
        assert!(!is_terminal_state("Pending"));
        assert!(!is_terminal_state("Accepted"));
        assert!(!is_terminal_state("Running"));
        assert!(!is_terminal_state("AwaitingVerification"));
    }

    #[test]
    fn absent_chain_record_keeps_a_young_job_tracked() {
        // A fast create is pool-ack only: `Jobs[id]` does not exist yet, which is
        // indistinguishable from "gone". Dropping the entry loses `max_tokens` and
        // the adopt scan re-adds it as 0 (window collapses to the 120 s floor) —
        // so a large in-flight job could be cancelled by our own janitor.
        let mt = 4000; // stale_secs(4000) = 60 + 200*2 = 460
        assert_eq!(stale_secs(mt), 460);
        assert!(survives_absent_read(0, mt));
        assert!(survives_absent_read(36, mt)); // observed create->inclusion latency
        assert!(survives_absent_read(460, mt));
        assert!(survives_absent_read(580, mt)); // stale window + grace
                                                // Past the grace it is treated as gone, so a create that never lands
                                                // still ages out of the tracking list (no slot leak).
        assert!(!survives_absent_read(581, mt));
        // Same shape at the floor and the cap (no overflow, still bounded).
        assert!(survives_absent_read(239, 0));
        assert!(!survives_absent_read(241, 0));
        assert!(survives_absent_read(1019, u64::MAX));
        assert!(!survives_absent_read(1021, u64::MAX));
    }

    #[test]
    fn delivered_results_are_never_janitor_cancelled() {
        // The cancel gate is `Pending && aged past the token window`; a delivered
        // result must veto it regardless of age (the chain lags behind reality
        // while our accept/start txs queue behind slow blocks).
        for status in ["done", "error"] {
            assert!(
                job_has_result(status),
                "{status} means work already happened"
            );
        }
        for status in ["queued", "running", ""] {
            assert!(
                !job_has_result(status),
                "{status} must still be cancellable"
            );
        }
        // Composite decision: the #5534 case exactly.
        let mt = 512; // stale_secs(512) = 60 + 25*2 = 120 (the floor)
        assert_eq!(stale_secs(mt), 120);
        // Delivered but still Pending on-chain and past the window -> DO NOT cancel.
        assert!(!should_cancel_stale("Pending", 361, 120, true, false));
        // Not delivered -> the age heuristic still reclaims a stranded Pending job.
        assert!(should_cancel_stale("Pending", 361, 120, false, false));
        // …but only past its own token-scaled window.
        assert!(!should_cancel_stale("Pending", 119, 120, false, false));
        // Work already started on-chain is never requestor-cancelled.
        for s in ["Accepted", "Running", "AwaitingVerification"] {
            assert!(!should_cancel_stale(s, 10_000, 120, false, false));
        }
        // Item #91: a lease delivered moments ago is a claim in flight — the
        // janitor must wait for it even though the job is old and unusable-looking.
        assert!(!should_cancel_stale("Pending", 361, 120, false, true));
    }

    /// #187: the synchronous chat wait stops when the job can no longer be
    /// served, not when an arbitrary iteration count runs out.
    ///
    /// The pre-fix loop was `for _ in 0..1200 { … sleep(300ms) }` with no chain
    /// read at all, so a job the janitor cancelled at 248 s kept its handler (and
    /// the caller's socket) busy for the full 360 s — measured on #6582.
    #[test]
    fn the_chat_wait_stops_on_a_cancel_not_after_a_fixed_360s() {
        let budget = chat_wait_budget(8);
        // The live shape: a small chat job's budget is the janitor's own, not an
        // unrelated constant — 240 s veto vs 120 s stale floor ⇒ 240 + 60.
        assert_eq!(budget, Duration::from_secs(CLAIM_IN_FLIGHT_SECS + 60));
        // Cancelled is terminal *immediately*, well inside the budget: the caller
        // gets "cancelled", not "timeout", and gets it at once.
        assert_eq!(
            chat_wait_stop(Some("Cancelled"), Duration::from_secs(1), budget),
            Some(ChatWaitStop::Cancelled)
        );
        assert_eq!(
            chat_wait_stop(Some("Failed"), Duration::from_secs(1), budget),
            Some(ChatWaitStop::Failed)
        );
        // Still legitimately in flight → keep waiting, however long the budget.
        assert_eq!(
            chat_wait_stop(Some("Pending"), Duration::from_secs(239), budget),
            None
        );
        assert_eq!(
            chat_wait_stop(Some("Running"), Duration::from_secs(1), budget),
            None
        );
        // Budget spent with no terminal state: stop, and say what it was doing.
        assert_eq!(
            chat_wait_stop(Some("Pending"), budget, budget),
            Some(ChatWaitStop::BudgetSpent(Some("Pending".to_string())))
        );
        assert_eq!(
            chat_wait_stop(None, budget + Duration::from_secs(1), budget),
            Some(ChatWaitStop::BudgetSpent(None))
        );
        // A big generation the janitor will NOT cancel yet must not be cut short:
        // 4096 tokens ⇒ 60 + 409 s of stale window is longer than the 240 s veto.
        let big = chat_wait_budget(4096);
        assert_eq!(
            big,
            Duration::from_secs(stale_secs_for_kind("llm", 4096) + 60)
        );
        assert!(big > Duration::from_secs(CLAIM_IN_FLIGHT_SECS));
        assert_eq!(
            chat_wait_stop(Some("Running"), Duration::from_secs(300), big),
            None
        );
        // And the hard boundary is exclusive: one second short is still a wait.
        assert_eq!(
            chat_wait_stop(None, budget - Duration::from_secs(1), budget),
            None
        );
    }

    /// Item #91: delivery arms a bounded veto, and the veto lapses so a dead
    /// provider is still reclaimed by the fast path. Also pins the stamping
    /// itself: without it `claim_in_flight` can never be true in production.
    #[test]
    fn a_delivered_lease_suspends_the_stale_cancel() {
        // Boundary: the veto covers one accept + one start inclusion.
        assert!(claim_in_flight(Some(0)));
        assert!(claim_in_flight(Some(CLAIM_IN_FLIGHT_SECS - 1)));
        assert!(!claim_in_flight(Some(CLAIM_IN_FLIGHT_SECS)));
        const {
            assert!(
                CLAIM_IN_FLIGHT_SECS >= 120,
                "one accept + one start at the observed 60-120 s/inclusion"
            )
        };
        // No stamp at all (never delivered, e.g. an adopted orphan) is not a claim.
        assert!(!claim_in_flight(None));

        // The map half: a stamped id vetoes, an unstamped one does not, and the
        // stamp ages out with the clock rather than lingering forever.
        let id = 9_900_091u64;
        let now = Instant::now();
        assert!(!claim_in_flight_now(id, now));
        note_lease_delivered(id, now);
        assert!(claim_in_flight_now(id, now));
        assert!(claim_in_flight_now(
            id,
            now + Duration::from_secs(CLAIM_IN_FLIGHT_SECS - 1)
        ));
        assert!(!claim_in_flight_now(
            id,
            now + Duration::from_secs(CLAIM_IN_FLIGHT_SECS)
        ));
        // Retention: a stamp older than the retention window is pruned on the
        // next delivery, so the map cannot grow with the job history.
        let later = now + Duration::from_secs(LEASE_STAMP_RETENTION_SECS + 1);
        note_lease_delivered(9_900_092u64, later);
        assert!(lease_delivered().lock().unwrap().get(&id).is_none());
    }

    #[test]
    fn long_job_kinds_get_a_stale_floor_the_token_window_would_cut_short() {
        // Observed 2026-10-23: fine-tune #6528 (max_tokens 0) was requestor-cancelled
        // by the AP janitor 145 s after creation while the provider was actively
        // tuning it; its `start` then failed JobNotPending.
        assert_eq!(stale_secs(0), 120, "LLM floor is unchanged");
        assert!(
            stale_secs_for_kind("finetune", 0) >= 1800,
            "a fine-tune needs minutes before it can leave Pending"
        );
        assert!(stale_secs_for_kind("image", 0) >= 900);
        assert!(stale_secs_for_kind("video", 0) >= 900);
        assert!(stale_secs_for_kind("ml", 0) >= 300);
        // LLM/chat keeps the token-scaled window exactly.
        assert_eq!(stale_secs_for_kind("llm", 4000), stale_secs(4000));
        assert_eq!(stale_secs_for_kind("", 512), stale_secs(512));
        // The 12:33:14 self-cancel would not have fired at 145 s for a fine-tune …
        assert!(!should_cancel_stale(
            "Pending",
            145,
            stale_secs_for_kind("finetune", 0),
            false,
            false
        ));
        // … while a genuinely stranded fine-tune is still reclaimed past the floor.
        assert!(should_cancel_stale(
            "Pending",
            1801,
            stale_secs_for_kind("finetune", 0),
            false,
            false
        ));
    }

    #[test]
    fn past_deadline_matches_pallet_guard() {
        // expire_job allows reclaim strictly *after* created_at + max_duration.
        assert!(!past_deadline(100, 1000, 1100)); // exactly at deadline: not yet
        assert!(past_deadline(100, 1000, 1101)); // one block past: reclaimable
        assert!(!past_deadline(0, 0, 0));
        assert!(past_deadline(0, 0, 1));
        // No overflow even at the field bounds (u64 math).
        assert!(!past_deadline(u32::MAX, u32::MAX, 0));
    }

    #[test]
    fn resolve_job_prompt_accepts_prompt_input_or_messages_and_rejects_empty() {
        // Red-team finding #24: a prompt-less POST /jobs used to create an
        // unservable orphan on-chain while returning ok:true. The prompt is now
        // resolved up front and a body with no prompt is rejected.
        assert_eq!(
            resolve_job_prompt(&json!({"prompt": "hi"})).as_deref(),
            Some("hi")
        );
        assert_eq!(
            resolve_job_prompt(&json!({"input": "vec"})).as_deref(),
            Some("vec")
        );
        // OpenAI-style body: previously silently ignored on this endpoint.
        let m = resolve_job_prompt(&json!({"messages": [{"role": "user", "content": "yo"}]}))
            .expect("messages body must yield a prompt");
        assert!(m.contains("user: yo"));
        // A system-only body also yields a prompt.
        assert!(resolve_job_prompt(&json!({"system": "be nice"})).is_some());
        // Blank / absent prompt is rejected before any on-chain create.
        assert_eq!(resolve_job_prompt(&json!({"prompt": "   "})), None);
        assert_eq!(resolve_job_prompt(&json!({"messages": []})), None);
        assert_eq!(resolve_job_prompt(&json!({})), None);
        // `prompt` wins over `input` when both are present.
        assert_eq!(
            resolve_job_prompt(&json!({"prompt": "P", "input": "I"})).as_deref(),
            Some("P")
        );
    }

    #[test]
    fn chat_facade_keeps_the_callers_prompt_and_rejects_an_empty_one() {
        // Item #37: the OpenAI facade used to flatten ONLY `messages[]`, so a
        // `prompt`-only body (llama.cpp / Ollama-style client) collapsed to the
        // bare "assistant:" suffix and a nonsense job was created, routed and
        // paid. Both shapes must now carry the caller's text, and a body with
        // neither must be refused instead of producing the empty-prompt job.
        assert_eq!(
            resolve_job_prompt(&json!({"model": "llama3.2:1b", "prompt": "capital of France?"}))
                .as_deref(),
            Some("capital of France?")
        );
        let m = resolve_job_prompt(&json!({
            "model": "llama3.2:1b",
            "messages": [{"role": "user", "content": "capital of France?"}]
        }))
        .expect("OpenAI body must yield a prompt");
        assert!(m.contains("capital of France?"));
        assert!(m.ends_with("assistant:"));
        // The degenerate body that used to become a paid, unservable job.
        let empty = resolve_job_prompt(&json!({"model": "llama3.2:1b"}));
        assert_eq!(empty, None, "no prompt => 400, no create, no escrow");
    }

    #[test]
    fn pick_gates_on_advertised_vram() {
        // item 14: a video-class job (min_vram 16 GB) must skip the 8 GB node.
        let mk = |addr: &str, url: &str, lat: u64, vram: u64| {
            let mut p = prov(addr, url, lat, "ltx-video");
            p.vram_mb = vram;
            p
        };
        let reg = vec![
            mk("small", "http://s", 5, 8188),
            mk("big", "http://b", 50, 24576),
        ];
        // With a 16 GB floor, only the big node qualifies even though `small` is faster.
        let (p, _) = pick(&reg, 0, 16000, 0, 0.0, "ltx-video", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p.address, "big", "16GB job must skip the 8GB node");
        // No floor -> the faster small node wins (gate inactive).
        let (p2, _) = pick(&reg, 0, 0, 0, 0.0, "ltx-video", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p2.address, "small");
    }

    #[test]
    fn pick_excludes_providers_that_cannot_meet_the_floor() {
        // A VRAM/RAM floor is a HARD requirement, so the gate fails closed: an
        // 8GB node AND an unadvertised (0 = unknown) node are both excluded from a
        // 16GB job -> no candidate.
        let mut small = prov("small", "http://s", 5, "ltx-video");
        small.vram_mb = 8188;
        let unknown = prov("unknown", "http://u", 1, "ltx-video"); // vram/ram = 0
        let reg = vec![small, unknown];
        assert!(
            pick(&reg, 0, 16000, 0, 0.0, "ltx-video", 0, &RttOverrides::new()).is_none(),
            "16GB job must find no candidate among an 8GB and an unadvertised node"
        );

        // A RAM floor is enforced the same way.
        let mut low = prov("low", "http://l", 5, "llama3.2:1b");
        low.ram_mb = 8000;
        let mut hi = prov("hi", "http://h", 50, "llama3.2:1b");
        hi.ram_mb = 64000;
        let reg2 = vec![low, hi];
        let (p, _) = pick(
            &reg2,
            0,
            0,
            32000,
            0.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new(),
        )
        .unwrap();
        assert_eq!(p.address, "hi", "32GB RAM floor must skip the 8GB-RAM node");

        // No floor -> the gate is inert, and *order is not a preference*: whoever
        // the registry lists first comes first, at any latency (2026-11-15).
        let reg3 = vec![
            prov("s2", "http://s2", 50, "ltx-video"),
            prov("u2", "http://u2", 5, "ltx-video"),
        ];
        let (p2, _) = pick(&reg3, 0, 0, 0, 0.0, "ltx-video", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p2.address, "s2", "no latency sort any more");
    }

    #[test]
    fn pick_gates_on_advertised_tflops() {
        // item 19: a job declaring a 3 TFLOPS floor must skip an APU/integrated
        // GPU even though it is the faster/nearest node.
        let mk = |addr: &str, url: &str, lat: u64, class: &str, tflops: f64| {
            let mut p = prov(addr, url, lat, "llama3.2:1b");
            p.gpu_class = class.to_string();
            p.tflops = tflops;
            p
        };
        let reg = vec![
            mk("apu", "http://a", 5, "integrated", 1.8), // 780M-class iGPU
            mk("dgpu", "http://d", 50, "discrete", 15.1), // RTX 4060
        ];
        // With a 3 TFLOPS floor the integrated node is excluded despite being faster.
        let (p, _) = pick(&reg, 0, 0, 0, 3.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(
            p.address, "dgpu",
            "3 TFLOPS job must skip the integrated GPU"
        );
        // No floor -> the gate is inert (registry order, not speed).
        let (p2, _) = pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new()).unwrap();
        assert_eq!(p2.address, "apu");

        // A known-but-too-low tflops is excluded even if it claims "discrete"...
        let weak = mk("weak", "http://w", 1, "discrete", 2.0);
        assert!(pick(
            std::slice::from_ref(&weak),
            0,
            0,
            0,
            3.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new()
        )
        .is_none());
        // ...and an *unknown* tflops (0) is trusted ONLY when self-declared discrete.
        let unknown_disc = mk("ud", "http://ud", 1, "discrete", 0.0);
        assert!(pick(
            &[unknown_disc],
            0,
            0,
            0,
            3.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new()
        )
        .is_some());
        let unknown_integ = mk("ui", "http://ui", 1, "integrated", 0.0);
        assert!(pick(
            &[unknown_integ],
            0,
            0,
            0,
            3.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new()
        )
        .is_none());
    }

    #[test]
    fn pick_gate_recognises_amd_discrete_and_igpu() {
        // item #27: the same gate must work for AMD. Build a provider profile
        // straight from an AMD model name via the shared detection helpers.
        let mk_amd = |addr: &str, url: &str, lat: u64, name: &str| {
            let mut p = prov(addr, url, lat, "llama3.2:1b");
            p.gpu_class = gpn_agent::gpu::classify_gpu_name(name).to_string();
            p.tflops = gpn_agent::gpu::estimate_tflops(name);
            p
        };
        // An AMD RX 7900 XTX is a discrete dGPU → admitted by the class flag.
        let dgpu = mk_amd("amd-d", "http://d", 50, "AMD Radeon RX 7900 XTX");
        assert_eq!(dgpu.gpu_class, "discrete");
        assert!(pick(
            &[dgpu],
            0,
            0,
            0,
            3.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new()
        )
        .is_some());
        // An AMD APU (Radeon Graphics) is integrated + sub-floor → excluded.
        let igpu = mk_amd("amd-i", "http://i", 1, "AMD Radeon(TM) Graphics");
        assert_eq!(igpu.gpu_class, "integrated");
        assert!(pick(
            &[igpu],
            0,
            0,
            0,
            3.0,
            "llama3.2:1b",
            0,
            &RttOverrides::new()
        )
        .is_none());
    }

    #[test]
    fn callback_default_uses_loopback_for_wildcard_binds() {
        // A wildcard listen (0.0.0.0/::) is not a routable destination; the
        // advertised callback should be loopback so a co-located provider
        // reaches the AP with no public-DNS lookup (host-DNS /result defect).
        assert_eq!(loopback_if_wildcard("0.0.0.0:8092"), "127.0.0.1:8092");
        assert_eq!(loopback_if_wildcard("[::]:8092"), "[::1]:8092");
        assert_eq!(loopback_if_wildcard("0.0.0.0"), "127.0.0.1");
        // Non-wildcard binds are preserved verbatim.
        assert_eq!(loopback_if_wildcard("10.0.0.5:8092"), "10.0.0.5:8092");
    }

    #[test]
    fn write_assignment_records_the_callback_for_result_return() {
        // Item #14: the assignment record must carry the AP callback URL so a
        // remote provider knows where to POST the finished result.
        let p = std::env::temp_dir().join(format!("gpn-assign-test-{}.json", std::process::id()));
        let ps = p.to_string_lossy().to_string();
        write_assignment(
            &ps,
            42,
            "5Bob",
            "qwen2.5:7b",
            true,
            "http://gpn-testnet.duckdns.org:8092",
            "tok-abc",
        )
        .unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&ps).unwrap()).unwrap();
        assert_eq!(v["42"]["provider"], "5Bob");
        assert_eq!(v["42"]["model"], "qwen2.5:7b");
        assert_eq!(v["42"]["pull"], true);
        assert_eq!(v["42"]["callback"], "http://gpn-testnet.duckdns.org:8092");
        assert_eq!(v["42"]["callback_token"], "tok-abc");
        // The per-job callback token is read back for the POST /result auth check.
        assert_eq!(assignment_token(&ps, 42).as_deref(), Some("tok-abc"));
        assert_eq!(assignment_token(&ps, 43), None);
        let _ = std::fs::remove_file(&ps);
    }

    #[test]
    fn callback_token_is_unguessable_and_constant_time_compared() {
        let a = new_callback_token(7);
        let b = new_callback_token(7);
        assert_eq!(a.len(), 64, "32 bytes hex-encoded");
        assert_ne!(a, b, "two tokens for the same job must differ (OS entropy)");
        assert!(ct_eq(&a, &a));
        assert!(!ct_eq(&a, &b));
        assert!(!ct_eq(&a, ""));
        assert_eq!(assignment_token("/nonexistent/gpn-assign.json", 1), None);
    }

    #[test]
    fn assignment_job_payload_roundtrips_as_llmjob() {
        // #46 Phase 3: the payload travels in the pull lease (never a push), so
        // this wire shape is what `collect_leases` embeds and the provider's
        // `assign_pull::apply_lease` deserializes back into its own store.
        let job = gpn_agent::llm::LlmJob::new_llm("qwen2.5:7b", "hello world", 0.7, 256);
        let v = serde_json::to_value(&job).unwrap();
        let back: gpn_agent::llm::LlmJob = serde_json::from_value(v).unwrap();
        assert_eq!(back.kind, "llm");
        assert_eq!(back.model, "qwen2.5:7b");
        assert_eq!(back.prompt, "hello world");
        assert_eq!(back.status, "queued");
    }

    #[test]
    fn an_empty_registry_is_warming_up_not_an_unknown_model() {
        // The AP binds :8092 before its first refresh pass, so a request in that
        // window sees an empty registry. That must read as "retry shortly" (503),
        // never as "your model name is wrong" (400) — the 2026-10-22 11:36 probe.
        let empty: Vec<Provider> = Vec::new();
        let err = "unknown model 'llama3.2:1b'; available: []";
        let (code, msg) = model_resolution_status(&empty, err);
        assert_eq!(code, 503);
        assert!(msg.contains("warming up"), "{msg}");
        assert!(!msg.contains("unknown model"), "{msg}");

        // With a live provider the rejection stays a hard 400 and keeps the reason:
        // an unservable model would otherwise orphan a Pending job forever.
        let reg = vec![prov(
            "5Me",
            "http://127.0.0.1:8093/status",
            5,
            "llama3.2:1b",
        )];
        let (code, msg) = model_resolution_status(&reg, err);
        assert_eq!(code, 400);
        assert_eq!(msg, err);
    }

    #[test]
    fn the_query_string_is_not_part_of_the_path() {
        // Live defect 2026-11-14: `GET /jobs?limit=256` (and `/health?ts=1`)
        // answered 404 because the router split the raw request target on `/`
        // and kept `jobs?limit=256` as the segment.
        assert_eq!(path_segments("/jobs?limit=256"), vec!["jobs"]);
        assert_eq!(path_segments("/health?ts=1"), vec!["health"]);
        assert_eq!(
            path_segments("/v1/chat/completions?trace=1"),
            vec!["v1", "chat", "completions"]
        );
        // No query: unchanged behaviour, including the trailing slash and root.
        assert_eq!(path_segments("/job/12"), vec!["job", "12"]);
        assert_eq!(path_segments("/job/12/"), vec!["job", "12"]);
        assert!(path_segments("/").is_empty());
        // A query VALUE containing `/` must not become a segment: the provider
        // pull path sends a whole capability JSON in `caps`.
        assert_eq!(
            path_segments("/assignments?caps={\"a\":\"b/c\"}&since=1"),
            vec!["assignments"]
        );
        // A bare `?` is a query too (empty), not a path character.
        assert_eq!(path_segments("/network?"), vec!["network"]);
    }

    #[test]
    fn only_the_voice_clone_route_may_carry_megabytes() {
        // #248: every POST used to be buffered with no limit, before auth, so
        // an anonymous 4 GB `/report` body was an OOM kill. The cap is 1 MiB
        // everywhere except the one route whose payload is a base64 audio clip.
        //
        // The magnitudes are asserted as LITERALS on purpose. The first version
        // of this test compared each route against `MAX_REQUEST_BYTES` itself,
        // so raising the constant to 32 MiB (i.e. removing the protection)
        // still passed — it only proved route *selection*. Verified by
        // re-running with the const set to 32 MiB: the literal version fails,
        // the self-referential one did not.
        assert_eq!(MAX_REQUEST_BYTES, 1024 * 1024, "default cap must be 1 MiB");
        assert_eq!(
            MAX_MEDIA_REQUEST_BYTES,
            16 * 1024 * 1024,
            "media cap is 16 MiB, not a second unbounded"
        );
        let mib = 1024 * 1024;
        assert_eq!(max_request_bytes(&Method::Post, &["report"]), mib);
        assert_eq!(max_request_bytes(&Method::Post, &["result", "42"]), mib);
        assert_eq!(
            max_request_bytes(&Method::Post, &["provider", "heartbeat"]),
            mib
        );
        assert_eq!(
            max_request_bytes(&Method::Post, &["v1", "chat", "completions"]),
            mib
        );
        assert_eq!(
            max_request_bytes(&Method::Post, &["v1", "images", "generations"]),
            mib
        );
        assert_eq!(
            max_request_bytes(&Method::Post, &["v1", "audio", "speech"]),
            16 * mib
        );
        // GET carries no body at all; the cap must not accidentally apply the
        // media allowance to `GET /v1/audio/speech/{id}`.
        assert_eq!(
            max_request_bytes(&Method::Get, &["v1", "audio", "speech"]),
            mib
        );
        // An 8 MB clip is ~11 MB of base64, so the media cap must clear 12 MiB.
        const { assert!(MAX_MEDIA_REQUEST_BYTES > 12 * 1024 * 1024) };
    }

    #[test]
    fn only_artifact_directories_may_be_named_by_a_callback() {
        // #249: `POST /result/{id}` recorded `artifact_path` verbatim and
        // `GET /artifact/{id}` served whatever file it named. With the
        // unauthenticated write path (the matching `assignment_token` fix), a
        // caller could name the AP user's private key and read it back.
        let art = gpn_agent::utils::temp_dir().join("gpn_artifacts");
        let art_p = art.join("job_1_ft.zip").to_string_lossy().to_string();
        assert!(
            artifact_path_allowed(&art_p),
            "finetune artifact refused: {art_p} (root {})",
            art.display()
        );
        let img = gpn_agent::image_jobs::image_dir();
        let img_p = img.join("42-0.png").to_string_lossy().to_string();
        assert!(
            artifact_path_allowed(&img_p),
            "image artifact refused: {img_p} (root {})",
            img.display()
        );
        let aud = gpn_agent::audio_jobs::audio_dir();
        let aud_p = aud.join("42-0.mp3").to_string_lossy().to_string();
        assert!(
            artifact_path_allowed(&aud_p),
            "audio artifact refused: {aud_p} (root {})",
            aud.display()
        );
        // Files outside the artifact roots: refused.
        assert!(!artifact_path_allowed("/etc/passwd"));
        assert!(!artifact_path_allowed("/home/jeremyg/.ssh/id_ed25519"));
        // Traversal is refused even when the prefix looks allowed.
        assert!(!artifact_path_allowed(&format!(
            "{}/../.ssh/id_ed25519",
            art.to_string_lossy()
        )));
        assert!(!artifact_path_allowed("../../etc/passwd"));
        // Relative paths and empties are not artifacts.
        assert!(!artifact_path_allowed("job_1_ft.zip"));
        assert!(!artifact_path_allowed(""));
        assert!(!artifact_path_allowed("   "));
    }

    #[test]
    fn the_jobs_window_honours_limit_and_since() {
        // Live defect 2026-11-15: `GET /jobs?limit=3` returned 256 rows and
        // performed 256 `chain JobState` reads, because the handler ignored the
        // query and walked the whole window. A small limit must be cheap.
        assert_eq!(jobs_window(1000, 0, Some(3)), (997, 1000));
        assert_eq!(jobs_window(1000, 0, Some(10)), (990, 1000));
        // No limit (or the documented `256`) still means the whole window.
        assert_eq!(jobs_window(1000, 0, None), (744, 1000));
        assert_eq!(jobs_window(1000, 0, Some(256)), (744, 1000));
        // The window is the ceiling: a greedy caller cannot make it cost more.
        assert_eq!(jobs_window(1000, 0, Some(99_999)), (744, 1000));
        // `limit=0` is not "no jobs"; it means "unset" — never a silent blank.
        assert_eq!(jobs_window(1000, 0, Some(0)), (744, 1000));
        // `since` is a floor, and wins over `limit` when it is more recent.
        assert_eq!(jobs_window(1000, 995, Some(50)), (995, 1000));
        // Below the head: no underflow, and the range can never invert.
        assert_eq!(jobs_window(10, 0, Some(3)), (7, 10));
        assert_eq!(jobs_window(2, 0, Some(50)), (0, 2));
        // `since` past the head is an empty window, not a panic or a wrap.
        let (s, e) = jobs_window(1000, 5000, Some(50));
        assert_eq!(s, e);
        assert_eq!(jobs_window(0, 0, Some(3)), (0, 0));
        // The values the handler feeds in come from the raw target verbatim.
        let url = "/jobs?limit=3&since=990";
        assert_eq!(
            query_param(url, "limit").and_then(|v| v.parse().ok()),
            Some(3u64)
        );
        assert_eq!(
            query_param(url, "since").and_then(|v| v.parse().ok()),
            Some(990u64)
        );
        assert_eq!(query_param("/jobs", "limit"), None);
    }

    #[test]
    fn pull_query_parsing_handles_escapes_and_missing_keys() {
        // #46 pull transport: the provider asks `/assignments?provider=..&since=..&wait=..`.
        let url = "/assignments?provider=0xab%2Fcd&since=17&wait=25000&x=1";
        assert_eq!(query_param(url, "provider"), Some("0xab%2Fcd"));
        assert_eq!(pct_decode("0xab%2Fcd"), "0xab/cd");
        assert_eq!(pct_decode("a+b"), "a b");
        assert_eq!(
            query_param(url, "since").and_then(|s| s.parse::<u64>().ok()),
            Some(17)
        );
        assert_eq!(query_param(url, "missing"), None);
        // A URL with no query must not panic or invent values.
        assert_eq!(query_param("/assignments", "provider"), None);
        // Malformed escapes pass through untouched rather than eating bytes.
        assert_eq!(pct_decode("100%"), "100%");
    }

    #[test]
    fn provider_identity_matches_across_hex_and_ss58() {
        // The AP records the ss58 form; a provider may present its hex account id.
        let hex = "0x8eaf04151687736326c9fea17e25fc5287613693c912909cb226aa4794f26a48";
        let ss58 = "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty";
        assert!(provider_matches(ss58, hex));
        assert!(provider_matches(hex, ss58));
        assert!(provider_matches(ss58, ss58));
        assert!(!provider_matches(
            ss58,
            "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
        ));
        assert!(!provider_matches("", ss58));
    }

    #[test]
    fn collect_leases_stamps_delivery_so_the_janitor_sees_a_claim_in_flight() {
        // Item #91: the poll response IS the delivery; if it is not stamped the
        // janitor can cancel the very job the provider is accepting.
        let dir = std::env::temp_dir().join(format!("gpn-lease-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("assignments.json");
        std::fs::write(
            &store,
            r#"{"7001":{"provider":"0xabc","model":"m","pull":true},"7002":{"provider":"0xdef","model":"m","pull":true}}"#,
        )
        .unwrap();
        // The payload store is injected: 7001's payload is durable, which is the
        // only case that may be stamped (see the #183 test below).
        let with_payload =
            |id: u64| (id == 7001).then(|| gpn_agent::llm::LlmJob::new_llm("m", "prompt", 0.7, 16));
        let leases = collect_leases_with(store.to_str().unwrap(), "0xabc", 0, 20, &with_payload);
        assert_eq!(leases.len(), 1, "only 7001 belongs to this provider");
        assert!(
            leases[0]["job"]["prompt"] == "prompt",
            "payload travels with the lease"
        );
        let now = Instant::now();
        assert!(
            claim_in_flight_now(7001, now),
            "a lease returned to a provider must count as a claim in flight"
        );
        assert!(
            !claim_in_flight_now(7002, now),
            "another provider's lease was not delivered to anyone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #183(a)+(b): a lease whose payload is missing must still be *sent* (the
    /// provider may pick the payload up on a later delivery) but must NOT be
    /// stamped as delivered — otherwise the janitor's 240 s `CLAIM_IN_FLIGHT`
    /// veto shelters a job no provider can run, and the caller waits out a
    /// Cancelled job. Both halves are asserted, because the old code did one
    /// (send) and also the other (stamp) and that pair was the defect.
    #[test]
    fn a_payload_less_lease_is_sent_but_never_counted_as_delivered() {
        let dir = std::env::temp_dir().join(format!(
            "gpn-lease-nopayload-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("assignments.json");
        std::fs::write(
            &store,
            r#"{"8101":{"provider":"5NoPay","model":"m","pull":true},"8102":{"provider":"5NoPay","model":"m","pull":true}}"#,
        )
        .unwrap();
        // Only 8102's payload is in the store; 8101 is the box-4 case.
        let only_8102 = |id: u64| {
            (id == 8102).then(|| gpn_agent::llm::LlmJob::new_llm("m", "runnable", 0.7, 16))
        };
        let leases = collect_leases_with(store.to_str().unwrap(), "5NoPay", 0, 20, &only_8102);
        assert_eq!(
            leases.len(),
            2,
            "the lease is still advertised — nothing is hidden"
        );
        let now = Instant::now();
        assert!(
            !claim_in_flight_now(8101, now),
            "a lease the provider cannot run must not buy the janitor's veto"
        );
        assert!(
            claim_in_flight_now(8102, now),
            "the runnable lease in the same response is still a delivery"
        );
        assert!(leases[0].get("job").is_none(), "no invented payload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_leases_filters_by_provider_and_cursor() {
        let dir = std::env::temp_dir().join(format!("gpn-lease-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let store = dir.join("assignments.json");
        let body = serde_json::json!({
            "10": {"provider": "5Me", "model": "m", "pull": false,
                    "callback": "http://ap", "callback_token": "t10"},
            "11": {"provider": "5Other", "model": "m", "pull": false,
                    "callback": "http://ap", "callback_token": "t11"},
            "12": {"provider": "5Me", "model": "m2", "pull": true,
                    "callback": "http://ap", "callback_token": "t12"}
        });
        std::fs::write(&store, body.to_string()).unwrap();
        let path = store.to_str().unwrap().to_string();

        // Only our own assignments, above the cursor, ascending.
        let got = collect_leases(&path, "5Me", 10, MAX_PULL_LEASES);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["job_id"], 12);
        assert_eq!(got[0]["callback_token"], "t12");
        assert_eq!(got[0]["pull"], true);

        // Cursor 0 returns both of ours; someone else's never leaks in.
        let all = collect_leases(&path, "5Me", 0, MAX_PULL_LEASES);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|l| l["provider"] == "5Me"));
        assert!(all.iter().all(|l| l["job_id"] != 11));

        // The cap is honoured (a long-absent provider catches up over polls).
        assert_eq!(collect_leases(&path, "5Me", 0, 1).len(), 1);
        // A missing store is empty, never fatal.
        assert!(collect_leases("/nonexistent/assignments.json", "5Me", 0, 20).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── unified routing + failover (queue item #70) ───────────────────────────

    fn prov_caps(addr: &str, url: &str, latency_ms: u64, model: &str, caps: &[&str]) -> Provider {
        let mut p = prov(addr, url, latency_ms, model);
        p.capabilities = caps.iter().map(|c| c.to_string()).collect();
        p.task_matrix = gpn_agent::tasks::parse_advertisement(&json!({
            "capabilities": p.capabilities,
            "models": p.models
        }));
        p
    }

    /// Row 286: the media walk must not spend its three route slots on boxes it
    /// cannot probe. Measured 2026-11-26 10:57 PT on 0.3.81: the first three
    /// candidates were one failed probe plus two `pull://` boxes that published
    /// no `channel_url`, so the working local diffusion provider (fourth) was
    /// never tried and the caller got `image service unavailable` — while the
    /// same request two minutes later returned three completed PNGs on channel 7.
    #[test]
    fn a_media_provider_behind_unprobeable_candidates_is_still_routed() {
        let mut pull_a = prov_caps("pull-a", "pull://a", 5, "sd-turbo", &["ImageGeneration"]);
        pull_a.channel_url = None;
        let mut remote_loopback =
            prov_caps("remote", "pull://b", 5, "sd-turbo", &["ImageGeneration"]);
        remote_loopback.channel_url = Some("http://127.0.0.1:8095/channel/job".into());
        let mut pull_c = prov_caps("pull-c", "pull://c", 5, "sd-turbo", &["ImageGeneration"]);
        pull_c.channel_url = None;
        let mut local = prov_caps(
            "local",
            "http://127.0.0.1:8093",
            5,
            "sd-turbo",
            &["ImageGeneration"],
        );
        local.channel_url = Some("http://127.0.0.1:8095/channel/job".into());

        let reg = vec![pull_a, remote_loopback, pull_c, local];
        let cands = route_candidates(
            &reg,
            JobKind::Image,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            },
        );
        assert_eq!(cands.len(), 4, "all four are eligible to serve images");

        let mut probed: Vec<String> = Vec::new();
        let (routes, skipped) = probe_media_routes(&cands, |ep| {
            probed.push(ep.to_string());
            true
        });

        assert_eq!(
            probed,
            vec!["http://127.0.0.1:8095/channel/job"],
            "only the local box has a dialable endpoint, so it is the only probe"
        );
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].provider_addr, "local");
        assert_eq!(
            skipped.len(),
            3,
            "every skip is still reported to the caller"
        );
    }

    #[test]
    fn the_media_walk_budgets_probes_not_candidates() {
        // Eight probes is the budget; a ninth candidate past it is not probed,
        // so a registry full of dead endpoints cannot stall one request.
        let reg: Vec<Provider> = (0..12)
            .map(|i| {
                prov_caps(
                    &format!("p{i}"),
                    &format!("http://10.0.0.{i}:8090"),
                    5,
                    "sd-turbo",
                    &["ImageGeneration"],
                )
            })
            .collect();
        let cands = route_candidates(
            &reg,
            JobKind::Image,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            },
        );
        assert_eq!(cands.len(), 12);
        let mut probes = 0usize;
        let (routes, skipped) = probe_media_routes(&cands, |_ep| {
            probes += 1;
            false
        });
        assert_eq!(probes, MAX_ENDPOINT_PROBES);
        assert!(routes.is_empty());
        assert_eq!(skipped.len(), MAX_ENDPOINT_PROBES);
    }

    /// Item 272: the AP answers `not ready` only when **every** candidate is a
    /// provider that says it is warming up. A single warm box serves; a provider
    /// that said nothing is unknown, not warm (a missing field must never turn a
    /// stranger's first request away).
    #[test]
    fn a_request_is_told_not_ready_only_when_every_candidate_is_warming() {
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        let cands = |warming: &[Option<bool>]| {
            let reg: Vec<Provider> = warming
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let mut p = prov_caps(&format!("p{i}"), "http://x", 1, "m", &["LLMInference"]);
                    p.vram_mb = 24_576;
                    p.warming = *w;
                    p
                })
                .collect();
            route_candidates(&reg, JobKind::Text, &needs)
        };

        assert!(
            all_candidates_warming(&cands(&[Some(true), Some(true)])),
            "two cold boxes ⇒ not ready"
        );
        assert!(
            !all_candidates_warming(&cands(&[Some(true), Some(false)])),
            "one warm box must serve the request"
        );
        assert!(
            !all_candidates_warming(&cands(&[Some(true), None])),
            "an unknown warm state must never refuse the request"
        );
        assert!(
            !all_candidates_warming(&cands(&[])),
            "an empty candidate list is a routing failure, not a warm-up"
        );
    }

    /// Item 272: the claim survives the wire in both shapes it can arrive — a
    /// poll snapshot (`provider_from_caps`) and several co-located processes
    /// (`aggregate_snapshots'). Absent stays absent.
    #[test]
    fn the_warming_claim_is_parsed_and_never_invented() {
        let mk = |v: serde_json::Value| {
            provider_from_caps("5Addr", &v, "pull://5Addr".to_string(), 1).warming
        };
        assert_eq!(mk(json!({"models": ["m"]})), None, "absent ⇒ unknown");
        assert_eq!(mk(json!({"warming": true})), Some(true));
        assert_eq!(mk(json!({"warming": false})), Some(false));
        assert_eq!(
            mk(json!({"warming": "yes"})),
            None,
            "a non-boolean is not a claim"
        );

        let agg = |snaps: &[serde_json::Value]| aggregate_snapshots(snaps).get("warming").cloned();
        assert_eq!(
            agg(&[json!({"warming": true}), json!({"warming": true})]),
            Some(json!(true)),
            "every process cold ⇒ the address is cold"
        );
        assert_eq!(
            agg(&[json!({"warming": true}), json!({"warming": false})]),
            Some(json!(false)),
            "a warm sibling can serve, so the address is not cold"
        );
        assert_eq!(
            agg(&[json!({"warming": true}), json!({"models": ["m"]})]),
            Some(json!(false)),
            "one process said nothing ⇒ cannot claim the address is cold"
        );
        assert_eq!(
            agg(&[json!({"models": ["m"]})]),
            None,
            "nobody said anything ⇒ the field is absent, not false"
        );
    }

    /// A text request and an image request go through the SAME function, and it
    /// filters on capability per kind: an LLM box is not an image candidate and a
    /// diffusion box is not a text candidate.
    #[test]
    fn a_model_from_another_task_is_never_routed_to_a_chat_job() {
        // Row 222's defect, from the live fleet: one box (the AP host) serves
        // ollama chat AND diffusion/audio, so its flat `models[]` lists both. A
        // chat job pinned to `sd-turbo` therefore matched `has_model` and was
        // routed to an LLM executor — the wrong answer, billed.
        let mut p = prov_caps(
            "ap",
            "http://ap",
            5,
            "sd-turbo",
            &["LLMInference", "ImageGeneration"],
        );
        p.models = vec!["qwen2.5:0.5b".into(), "sd-turbo".into()];
        p.task_matrix = gpn_agent::tasks::parse_advertisement(&json!({
            "tasks": ["chat", "generate-image"],
            "task_models": {"chat": ["qwen2.5:0.5b"], "generate-image": ["sd-turbo"]}
        }));
        let reg = vec![p];
        // The image model pinned to chat is refused even though it is listed.
        assert!(route_candidates(
            &reg,
            JobKind::Text,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            }
        )
        .is_empty());
        // The same box still serves chat with a text model, and image with the
        // diffusion model — the gate narrows, it does not disable.
        assert_eq!(
            route_candidates(
                &reg,
                JobKind::Text,
                &RouteNeeds {
                    model: "qwen2.5:0.5b".into(),
                    ..Default::default()
                }
            )
            .len(),
            1
        );
        assert_eq!(
            route_candidates(
                &reg,
                JobKind::Image,
                &RouteNeeds {
                    model: "sd-turbo".into(),
                    ..Default::default()
                }
            )
            .len(),
            1
        );
    }

    #[test]
    fn a_declared_task_matrix_is_authoritative_for_routing() {
        // A box that says `tasks: ["generate-image"]` and lists a chat model is
        // not a chat provider, whatever its capability string says (row 222:
        // the words are the advertisement, and the AP holds it to them).
        let mut p = prov_caps("box", "http://box", 5, "qwen2.5:0.5b", &["ImageGeneration"]);
        p.models = vec!["qwen2.5:0.5b".into(), "sd-turbo".into()];
        p.task_matrix = gpn_agent::tasks::parse_advertisement(&json!({
            "tasks": ["generate-image"],
            "task_models": {"generate-image": ["sd-turbo"]}
        }));
        p.capabilities = p.task_matrix.capabilities.clone();
        let reg = vec![p];
        assert!(route_candidates(
            &reg,
            JobKind::Text,
            &RouteNeeds {
                model: "qwen2.5:0.5b".into(),
                ..Default::default()
            }
        )
        .is_empty());
        assert_eq!(
            route_candidates(
                &reg,
                JobKind::Image,
                &RouteNeeds {
                    model: "sd-turbo".into(),
                    ..Default::default()
                }
            )
            .len(),
            1
        );
    }

    #[test]
    fn every_job_kind_shares_one_candidate_pipeline() {
        let llm = prov_caps("llm", "http://llm", 10, "llama3.2:1b", &["LLMInference"]);
        let diff = prov_caps("diff", "http://diff", 10, "", &["ImageGeneration"]);
        let video = prov_caps("vid", "http://vid", 10, "", &["VideoGeneration"]);
        let ml = prov_caps("ml", "http://ml", 10, "resnet50", &["MLInference"]);
        let ft = prov_caps("ft", "http://ft", 10, "llama3.2:1b", &["FineTuning"]);
        let reg = vec![llm, diff, video, ml, ft];

        let text = route_candidates(
            &reg,
            JobKind::Text,
            &RouteNeeds {
                model: "llama3.2:1b".into(),
                ..Default::default()
            },
        );
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].provider.address, "llm");
        assert!(!text[0].needs_pull);

        for (kind, want, model) in [
            (JobKind::Image, "diff", "sd-turbo"),
            (JobKind::Video, "vid", "ltx-video"),
            (JobKind::Ml, "ml", "resnet50"),
            (JobKind::Finetune, "ft", "llama3.2:1b"),
        ] {
            let needs = RouteNeeds {
                // Generation ignores the model (it is not in `models[]`); ML DOES
                // match on it, exactly like text. Fine-tune also ignores it — its
                // base model is an HF id, not an Ollama tag — see the assertion
                // below.
                model: if kind.is_generation() {
                    "sd-turbo".into()
                } else {
                    model.into()
                },
                ..Default::default()
            };
            let got = route_candidates(&reg, kind, &needs);
            assert_eq!(got.len(), 1, "{kind:?} must match exactly one box");
            assert_eq!(
                got[0].provider.address, want,
                "{kind:?} routed to the wrong kind"
            );
            assert!(!got[0].needs_pull, "generation never needs an Ollama pull");
        }
        // An ML job for a model nobody serves is NOT routable (no orphaned
        // Pending job), even though every box advertises MLInference.
        let missing = RouteNeeds {
            model: "resnet152".into(),
            ..Default::default()
        };
        assert!(route_candidates(&reg, JobKind::Ml, &missing).is_empty());

        // A fine-tune's base model is a HuggingFace id (`HuggingFaceTB/…`), which
        // no box lists in `models[]`; the FineTuning capability alone must make it
        // routable (item #67).
        let hf = RouteNeeds {
            model: "HuggingFaceTB/SmolLM2-135M-Instruct".into(),
            ..Default::default()
        };
        let ft_only = route_candidates(&reg, JobKind::Finetune, &hf);
        assert_eq!(ft_only.len(), 1);
        assert_eq!(ft_only[0].provider.address, "ft");
    }

    /// Speech (item #202) is capability-routed like a render but advertised under
    /// its own name: an audio job must reach the box that runs the TTS engine and
    /// must NOT reach a box that only lists the five older capabilities — and a box
    /// whose `/status` omits `capabilities[]` entirely must not be assumed capable
    /// (that is exactly the `default_capabilities()` list, which deliberately does
    /// not gain `AudioGeneration`).
    #[test]
    fn audio_routes_only_to_a_box_that_advertises_the_engine() {
        let llm = prov_caps("llm", "http://llm", 10, "llama3.2:1b", &["LLMInference"]);
        let diff = prov_caps("diff", "http://diff", 10, "", &["ImageGeneration"]);
        let tts = prov_caps("tts", "http://tts", 10, "", &["AudioGeneration"]);
        let reg = vec![llm, diff, tts];

        // The engine id (`xtts-v2`) is not an Ollama tag, so the model must not gate.
        let needs = RouteNeeds {
            model: "xtts-v2".into(),
            ..Default::default()
        };
        let got = route_candidates(&reg, JobKind::Audio, &needs);
        assert_eq!(got.len(), 1, "audio must route to exactly the TTS box");
        assert_eq!(got[0].provider.address, "tts");
        assert!(!got[0].needs_pull, "audio never needs an Ollama pull");

        // No TTS box online ⇒ not routable (503 upstream), not silently text.
        let no_tts = vec![
            prov_caps("llm", "http://llm", 10, "llama3.2:1b", &["LLMInference"]),
            prov_caps("diff", "http://diff", 10, "", &["ImageGeneration"]),
        ];
        assert!(route_candidates(&no_tts, JobKind::Audio, &needs).is_empty());

        // The legacy default list must not claim audio capability: an older
        // heartbeat with no `capabilities[]` is not evidence of a TTS engine.
        assert!(!default_capabilities()
            .iter()
            .any(|c| c == "AudioGeneration"));
        assert!(default_capabilities()
            .iter()
            .any(|c| c == "ImageGeneration"));
    }

    /// `job_type` + model admission (item #76): the native `POST /jobs` path must
    /// pick the same kind the chat/image facades do, and it must classify the
    /// model rather than trust a defaulted `job_type`.
    #[test]
    fn job_type_and_model_classify_to_the_same_kinds() {
        assert_eq!(
            admit(Some("LLMInference"), "llama3.2:1b"),
            Ok(JobKind::Text)
        );
        assert_eq!(
            admit(Some("ImageGeneration"), "sd-turbo"),
            Ok(JobKind::Image)
        );
        // The reported #76 shape: `job_type` left at the LLM default.
        assert_eq!(admit(Some("LLMInference"), "sd-turbo"), Ok(JobKind::Image));
        assert_eq!(
            admit(Some("VideoGeneration"), "ltx-video"),
            Ok(JobKind::Video)
        );
        assert_eq!(admit(Some("LLMInference"), "ltx-video"), Ok(JobKind::Video));
        assert_eq!(admit(Some("MLInference"), "resnet50"), Ok(JobKind::Ml));
        assert_eq!(
            admit(Some("FineTuning"), "llama3.2:1b"),
            Ok(JobKind::Finetune)
        );
        // An unknown type is refused, not downgraded to text (before any escrow).
        assert!(admit(Some("ImageGen"), "sd-turbo").is_err());
        assert!(admit(Some("Custom"), "llama3.2:1b").is_err());
    }

    /// `POST /route/{id}` classifies an existing job from its stored payload, so a
    /// client-created image/video job is never validated against the chat catalogue
    /// or handed to an LLM box (item #76).
    #[test]
    fn an_existing_job_is_routed_by_its_payload_kind() {
        assert_eq!(route_kind(Some("image"), "sd-turbo"), JobKind::Image);
        assert_eq!(route_kind(Some("video"), "ltx-video"), JobKind::Video);
        assert_eq!(route_kind(Some("ml"), "resnet50"), JobKind::Ml);
        assert_eq!(
            route_kind(Some("finetune"), "HuggingFaceTB/SmolLM2-135M"),
            JobKind::Finetune
        );
        assert_eq!(route_kind(Some("llm"), "llama3.2:1b"), JobKind::Text);
        // No stored payload (a remote client kept it): the model name decides.
        assert_eq!(route_kind(None, "sdxl-turbo"), JobKind::Image);
        assert_eq!(route_kind(None, "ltx-video"), JobKind::Video);
        assert_eq!(route_kind(None, "llama3.2:1b"), JobKind::Text);
        // A stale/unknown payload kind must not hide a generation model.
        assert_eq!(route_kind(Some("banana"), "flux-dev"), JobKind::Image);
    }

    // ── public fine-tuning (queue item #67) ──────────────────────────────────

    #[test]
    fn a_public_finetune_request_is_validated_before_any_escrow() {
        let ok = json!({
            "model": "llama3.2:1b",
            "dataset": [
                {"prompt": "2+2?", "completion": "4"},
                {"prompt": "hi", "completion": "hello"}
            ],
            "lora_r": 32,
            "epochs": 3
        });
        let (model, dataset, lora_r, epochs) = parse_finetune_request(&ok).unwrap();
        assert_eq!(model, "llama3.2:1b");
        assert_eq!((lora_r, epochs), (32, 3));
        let parsed: Value = serde_json::from_str(&dataset).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 2);
        assert_eq!(parsed[1]["completion"], "hello");

        // A pre-encoded JSON string is normalized to the same array payload.
        let as_text = json!({"model": "m", "dataset": "[{\"prompt\":\"a\",\"completion\":\"b\"}]"});
        let (_, d2, _, _) = parse_finetune_request(&as_text).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&d2)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Hyperparameters are clamped into a sane band, never trusted raw.
        let clamped = json!({"model": "m", "dataset": [{"prompt": "a", "completion": "b"}], "lora_r": 9999, "epochs": 0});
        let (_, _, r, e) = parse_finetune_request(&clamped).unwrap();
        assert_eq!((r, e), (128, 1));

        // Rejections: no base model, no dataset, empty dataset, a missing half
        // of a pair, and an oversized dataset (a tune is minutes of GPU).
        assert!(
            parse_finetune_request(&json!({"dataset": [{"prompt": "a", "completion": "b"}]}))
                .is_err()
        );
        assert!(parse_finetune_request(&json!({"model": "m"})).is_err());
        assert!(parse_finetune_request(&json!({"model": "m", "dataset": []})).is_err());
        assert!(
            parse_finetune_request(&json!({"model": "m", "dataset": [{"prompt": "a"}]})).is_err()
        );
        let big: Vec<Value> = (0..MAX_FINETUNE_EXAMPLES + 1)
            .map(|i| json!({"prompt": format!("p{i}"), "completion": "c"}))
            .collect();
        assert!(parse_finetune_request(&json!({"model": "m", "dataset": big})).is_err());
    }

    /// A provider can die after writing `done` but before `complete_job`; the
    /// expiry sweep then fails the job. The chain must win for terminal states,
    /// so a poll never reports `succeeded` for a job that was refunded.
    #[test]
    fn finetune_status_prefers_the_chain_for_terminal_states() {
        assert_eq!(finetune_public_status(None, Some("Pending")), "queued");
        assert_eq!(
            finetune_public_status(Some("queued"), Some("Accepted")),
            "running"
        );
        assert_eq!(
            finetune_public_status(Some("running"), Some("Running")),
            "running"
        );
        assert_eq!(
            finetune_public_status(Some("done"), Some("AwaitingVerification")),
            "succeeded"
        );
        assert_eq!(
            finetune_public_status(Some("done"), Some("Completed")),
            "succeeded"
        );
        assert_eq!(
            finetune_public_status(Some("done"), Some("Failed")),
            "failed"
        );
        assert_eq!(
            finetune_public_status(Some("error"), Some("Cancelled")),
            "failed"
        );
        assert_eq!(
            finetune_public_status(Some("error"), Some("Running")),
            "failed"
        );
        assert_eq!(finetune_public_status(None, None), "queued");
    }

    /// The candidate list is a **filter**, not a ranking: a busy box is excluded
    /// (it has no free slot) and every survivor is equally eligible, whatever its
    /// latency. Ranking by latency is what starved three remote providers in
    /// favour of the one co-hosted with the access point (2026-11-15).
    #[test]
    fn candidates_are_a_filter_not_a_ranking() {
        let mut a = prov_caps("a", "http://a", 10, "m", &["LLMInference"]);
        let mut b = prov_caps("b", "http://b", 50, "m", &["LLMInference"]);
        let busy = {
            let mut p = prov_caps("busy", "http://busy", 1, "m", &["LLMInference"]);
            p.active = p.capacity; // every slot taken: one GPU = one job
            p
        };
        a.models = vec!["m".into()];
        b.models = vec!["m".into()];
        let reg = vec![busy, b.clone(), a.clone()];
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        let got = route_candidates(&reg, JobKind::Text, &needs);
        let addrs: Vec<&str> = got.iter().map(|c| c.provider.address.as_str()).collect();
        assert_eq!(addrs.len(), 2, "the busy box has no free slot");
        assert!(!addrs.contains(&"busy"));
        assert!(addrs.contains(&"a") && addrs.contains(&"b"));
        // The 10 ms box does not outrank the 50 ms box: the order is the
        // registry's, and FCFS decides who actually gets the job.
        assert_eq!(addrs, vec!["b", "a"], "registry order, no latency sort");
    }

    /// A provider that must download the model is **eligible**, not penalised:
    /// the download cost no longer ranks it against a ready box. `needs_pull`
    /// stays a fact for the caller/provider.
    #[test]
    fn a_cold_puller_is_eligible_and_pull_cost_no_longer_ranks() {
        let ready = prov_caps("ready", "http://ready", 100, "m", &["LLMInference"]);
        let mut puller = prov_caps("puller", "http://puller", 5, "other", &["LLMInference"]);
        puller.can_pull = true;
        let reg = vec![ready, puller];
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        let got = route_candidates(&reg, JobKind::Text, &needs);
        assert_eq!(got.len(), 2, "both are capable of serving the model");
        let puller_c = got
            .iter()
            .find(|c| c.provider.address == "puller")
            .expect("the puller must be a candidate");
        assert!(puller_c.needs_pull, "it must be flagged as a cold pull");
        let ready_c = got
            .iter()
            .find(|c| c.provider.address == "ready")
            .expect("the ready box must be a candidate");
        assert!(!ready_c.needs_pull);
    }

    /// **The incident, as a test.** Two eligible providers, one with a
    /// deliberately absurd latency (and physical address) advantage: N jobs must
    /// still alternate first-come-first-served instead of all landing on the
    /// "near" box.
    #[test]
    fn two_eligible_providers_alternate_regardless_of_latency() {
        // `local` is the co-hosted box from the incident: 0 ms loopback.
        let local = prov_caps("local", "http://127.0.0.1:8093", 0, "m", &["LLMInference"]);
        let remote = prov_caps(
            "remote",
            "http://10.9.9.9:8093",
            5000,
            "m",
            &["LLMInference"],
        );
        let reg = vec![local, remote];
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        // Both polls arrive; `local` asked first (the incident's shape: the
        // co-hosted provider polls over loopback and is always first).
        ring.note_poll("local", t0);
        ring.note_poll("remote", t0 + std::time::Duration::from_millis(1));
        let mut served: Vec<String> = Vec::new();
        for i in 0..6u64 {
            let ordered = ring.order(
                route_candidates(&reg, JobKind::Text, &needs),
                t0 + std::time::Duration::from_millis(10 + i),
            );
            served.push(ordered[0].provider.address.clone());
            // A real provider re-polls after taking work: keep both queued, the
            // ring has already moved the served one to the back.
            ring.note_poll("local", t0 + std::time::Duration::from_millis(20 + i));
            ring.note_poll("remote", t0 + std::time::Duration::from_millis(21 + i));
        }
        assert_eq!(
            served,
            vec!["local", "remote", "local", "remote", "local", "remote"],
            "6 concurrent jobs must alternate, not all go to the 0 ms box"
        );
    }

    /// Capability-only means capability-only: a provider that asks **first** but
    /// cannot serve the job (wrong model / too little VRAM / no free slot) is
    /// never chosen, and its early poll does not hold up the eligible box.
    ///
    /// (This used to use an `unfunded` account as the third ineligible case; since
    /// spec 52 a zero balance no longer makes a provider ineligible, so the
    /// third case is a box that is simply full.)
    #[test]
    fn an_ineligible_provider_is_never_chosen_even_when_it_asks_first() {
        let mut wrong_model = prov_caps("wrong", "http://wrong", 0, "other", &["LLMInference"]);
        wrong_model.can_pull = false;
        let mut too_small = prov_caps("small", "http://small", 0, "m", &["LLMInference"]);
        too_small.vram_mb = 2_000;
        let mut broke = prov_caps("broke", "http://broke", 0, "m", &["LLMInference"]);
        broke.capacity = 1;
        broke.active = 1;
        broke.unfunded = Some(true); // zero balance alone must NOT exclude it
        let mut good = prov_caps("good", "http://good", 9000, "m", &["LLMInference"]);
        good.vram_mb = 24_576;
        let reg = vec![wrong_model, too_small, broke, good];

        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        // All three unsuitable boxes polled BEFORE the good one.
        for (i, addr) in ["wrong", "small", "broke"].iter().enumerate() {
            ring.note_poll(addr, t0 + std::time::Duration::from_millis(i as u64));
        }
        ring.note_poll("good", t0 + std::time::Duration::from_millis(10));

        let needs = RouteNeeds {
            model: "m".into(),
            min_vram_mb: 8_000,
            ..Default::default()
        };
        let ordered = ring.order(
            route_candidates(&reg, JobKind::Text, &needs),
            t0 + std::time::Duration::from_millis(11),
        );
        assert_eq!(
            ordered.first().map(|c| c.provider.address.as_str()),
            Some("good"),
            "only the capable, funded box may serve, however late it asked"
        );
        assert_eq!(
            ordered.len(),
            1,
            "no unsuitable box may even be a candidate"
        );
    }

    /// Attribution: the lease the AP writes names the provider, and `GET /jobs`
    /// can therefore say who served each job (it used to report `null` for every
    /// row until the chain's `accept_job` landed).
    #[test]
    fn each_lease_records_the_provider_and_is_readable_back() {
        let dir = std::env::temp_dir().join(format!("gpn-lease-attr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("assignments.json");
        let store_s = store.to_str().unwrap();
        write_assignment(store_s, 41, "5ProviderA", "m", true, "http://ap", "t1").unwrap();
        write_assignment(store_s, 42, "5ProviderB", "m", true, "http://ap", "t2").unwrap();
        let leases = lease_providers(store_s);
        assert_eq!(leases.get(&41).map(String::as_str), Some("5ProviderA"));
        assert_eq!(leases.get(&42).map(String::as_str), Some("5ProviderB"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 450 (owner 2026-12-30 09:44): local-first routing — a request from
    /// the operator's own machine runs on this node's own GPU for free when it
    /// is idle (waiting in the ring), and falls back to the network when the
    /// local provider has stepped back (take=0 → leave).
    #[test]
    fn local_first_prefers_the_own_free_gpu_and_falls_back_when_busy() {
        let mut local = prov("5Local", "http://127.0.0.1:8093", 1, "llama3.2:1b");
        local.active = 0;
        local.capacity = 1;
        let remote = prov("5Remote", "http://203.0.113.7:8093", 50, "llama3.2:1b");
        let reg = vec![local, remote];
        let needs = RouteNeeds {
            model: "llama3.2:1b".into(),
            ..Default::default()
        };
        let cands = route_candidates(&reg, JobKind::Text, &needs);
        assert_eq!(cands.len(), 2);

        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        ring.note_poll("5Local", t0);
        ring.note_poll("5Remote", t0);

        // Local caller, own GPU free → local, unbilled.
        assert_eq!(
            local_first_in_ring(None, true, &cands, &mut ring, t0),
            Some("5Local".to_string())
        );
        // A caller from the internet never gets the free local path.
        assert_eq!(
            local_first_in_ring(None, false, &cands, &mut ring, t0),
            None
        );
        // An explicit paid mode is honoured, not overridden.
        assert_eq!(
            local_first_in_ring(Some("onchain"), true, &cands, &mut ring, t0),
            None
        );
        // Idle mode / busy GPU: the local provider polled take=0 → left the
        // ring → the request falls back to the network.
        ring.leave("5Local");
        assert_eq!(local_first_in_ring(None, true, &cands, &mut ring, t0), None);

        // Only a provider on THIS host counts as local.
        let remote_only = vec![cands[1].clone()];
        ring.note_poll("5Remote", t0);
        assert_eq!(
            local_first_in_ring(None, true, &remote_only, &mut ring, t0),
            None
        );
    }

    #[test]
    fn a_caller_is_local_only_from_loopback_or_lan() {
        use std::net::IpAddr;
        for ip in ["127.0.0.1", "::1", "192.168.1.10", "10.0.0.5", "172.16.4.2"] {
            assert!(caller_is_local(&ip.parse::<IpAddr>().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "203.0.113.7"] {
            assert!(!caller_is_local(&ip.parse::<IpAddr>().unwrap()), "{ip}");
        }
    }

    /// Row 452 (c): local-first applies to image and audio too, and the
    /// unbilled endpoint is the channel endpoint's sibling (`/channel/job` →
    /// `/local/job`).
    #[test]
    fn local_first_covers_image_and_audio_and_derives_the_local_endpoint() {
        let local_img = prov_caps(
            "5Local",
            "http://127.0.0.1:8093",
            1,
            "sd-turbo",
            &["ImageGeneration", "AudioGeneration"],
        );
        let remote_img = prov_caps(
            "5Remote",
            "http://203.0.113.7:8093",
            50,
            "sd-turbo",
            &["ImageGeneration", "AudioGeneration"],
        );
        let reg = vec![local_img, remote_img];
        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        ring.note_poll("5Local", t0);
        ring.note_poll("5Remote", t0);
        for kind in [JobKind::Image, JobKind::Audio] {
            let needs = RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            };
            let cands = route_candidates(&reg, kind, &needs);
            assert_eq!(cands.len(), 2, "{kind:?}");
            assert_eq!(
                local_first_in_ring(None, true, &cands, &mut ring, t0),
                Some("5Local".to_string()),
                "{kind:?}: a local caller gets the free own GPU"
            );
            assert_eq!(
                local_first_in_ring(None, false, &cands, &mut ring, t0),
                None,
                "{kind:?}: a remote caller never gets the free path"
            );
        }
        assert_eq!(
            local_job_url(Some("http://127.0.0.1:8095/channel/job")).as_deref(),
            Some("http://127.0.0.1:8095/local/job")
        );
        assert_eq!(local_job_url(None), None);
        assert_eq!(local_job_url(Some("http://127.0.0.1:8095/other")), None);
    }

    /// Row 452 (c): local-first covers fine-tune too, and the unbilled endpoint
    /// is derived from the provider's own status host on the local port.
    #[test]
    fn local_first_covers_finetune_and_derives_the_local_endpoint() {
        let local_ft = prov_caps(
            "5Local",
            "http://127.0.0.1:8093",
            1,
            "llama3.2:1b",
            &["FineTuning"],
        );
        let remote_ft = prov_caps(
            "5Remote",
            "http://203.0.113.7:8093",
            50,
            "llama3.2:1b",
            &["FineTuning"],
        );
        let reg = vec![local_ft, remote_ft];
        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        ring.note_poll("5Local", t0);
        ring.note_poll("5Remote", t0);
        let needs = RouteNeeds {
            model: "llama3.2:1b".into(),
            ..Default::default()
        };
        let cands = route_candidates(&reg, JobKind::Finetune, &needs);
        assert_eq!(cands.len(), 2);
        assert_eq!(
            local_first_in_ring(None, true, &cands, &mut ring, t0),
            Some("5Local".to_string())
        );
        assert_eq!(
            local_first_in_ring(None, false, &cands, &mut ring, t0),
            None
        );
        assert_eq!(
            local_first_in_ring(Some("channel"), true, &cands, &mut ring, t0),
            None
        );
        assert_eq!(
            finetune_local_job_url("http://127.0.0.1:8093/status"),
            "http://127.0.0.1:8096/local/job"
        );
        assert_eq!(
            finetune_local_job_url("http://127.0.0.1:8093"),
            "http://127.0.0.1:8096/local/job"
        );
    }

    /// The waiting queue is a queue: waiting does not lose your place, a served
    /// provider goes to the back, and a box that stopped polling ages out.
    #[test]
    fn the_wait_ring_is_fifo_and_forgets_dead_pollers() {
        let t0 = Instant::now();
        let mut ring = WaitRing::default();
        ring.note_poll("a", t0);
        ring.note_poll("b", t0 + std::time::Duration::from_millis(1));
        // A second poll from `a` must not move it behind `b`.
        ring.note_poll("a", t0 + std::time::Duration::from_millis(2));
        assert_eq!(ring.entries[0].0, "a");
        ring.served("a", t0 + std::time::Duration::from_millis(3));
        assert_eq!(ring.entries[0].0, "b", "served box goes to the back");
        // A box that stops polling (crash / idle) leaves the queue.
        let later = t0 + std::time::Duration::from_secs(WAIT_ENTRY_TTL_SECS + 5);
        ring.prune(later);
        assert!(ring.entries.is_empty(), "stale entries must be pruned");
        // And a node that says it cannot serve is dropped immediately.
        ring.note_poll("c", later);
        ring.leave("c");
        assert!(ring.entries.is_empty());
    }

    /// The registry holds one row per provider *process*, so one public address
    /// can appear several times (this host runs llm + finetune + diffusion under
    /// one address). A failover walk must not spend two of its three attempts on
    /// the same box: 2026-11-15 00:45:18 logged `5HVtpoz…` as both candidate #1
    /// and candidate #2 in one chat request. Dedupe keeps the FIRST occurrence,
    /// so FCFS order survives untouched.
    #[test]
    fn one_provider_address_is_one_candidate() {
        let a1 = prov("5Dup", "http://a1/status", 10, "llama3.2:1b");
        let other = prov("5Other", "http://b/status", 10, "llama3.2:1b");
        // Same account, different case and a second row: still one provider.
        let a2 = prov("5dup", "http://a2/status", 10, "llama3.2:1b");
        let reg = vec![a1, other, a2];
        let needs = RouteNeeds {
            model: "llama3.2:1b".into(),
            ..Default::default()
        };
        let cands = route_candidates(&reg, JobKind::Text, &needs);
        assert_eq!(
            cands.len(),
            3,
            "the registry really does hold one row per process"
        );
        // Through the real entry point every caller uses, so deleting the
        // dedupe from `fcfs_order` fails this test rather than passing it.
        let deduped = fcfs_order(cands);
        assert_eq!(deduped.len(), 2, "one address, one attempt");
        assert_eq!(
            deduped[0].provider.status_url, "http://a1/status",
            "the first occurrence keeps its place"
        );
        assert_eq!(deduped[1].provider.address, "5Other");
        // A list with no duplicates is returned in the same order.
        let once = route_candidates(
            &[
                prov("5B", "http://b/status", 1, "m"),
                prov("5C", "http://c/status", 2, "m"),
            ],
            JobKind::Text,
            &RouteNeeds {
                model: "m".into(),
                ..Default::default()
            },
        );
        let same: Vec<String> = fcfs_order(once)
            .iter()
            .map(|c| c.provider.address.clone())
            .collect();
        assert_eq!(same, vec!["5B".to_string(), "5C".to_string()]);
    }

    /// Hardware gates: VRAM floor, model-fits-VRAM, and gflops — all applied to
    /// EVERY kind, not just text.
    #[test]
    fn every_kind_honours_the_vram_and_gflops_gates() {
        let mut small = prov_caps("small", "http://s", 1, "ltx-video", &["VideoGeneration"]);
        small.vram_mb = 8188;
        let mut big = prov_caps("big", "http://b", 90, "ltx-video", &["VideoGeneration"]);
        big.vram_mb = 24576;
        let reg = vec![small, big];
        let needs = RouteNeeds {
            model: "ltx-video".into(),
            min_vram_mb: 16000,
            ..Default::default()
        };
        let got = route_candidates(&reg, JobKind::Video, &needs);
        assert_eq!(
            got.len(),
            1,
            "the 8 GB box must be excluded for a video job"
        );
        assert_eq!(got[0].provider.address, "big");

        // min_gflops is a floor, applied per kind.
        let weak = prov_caps("weak", "http://w", 1, "", &["ImageGeneration"]);
        let mut weak = weak;
        weak.gflops = 10_000;
        let strong = prov_caps("strong", "http://st", 99, "", &["ImageGeneration"]);
        let reg2 = vec![weak, strong];
        let needs2 = RouteNeeds {
            min_gflops: 20_000,
            ..Default::default()
        };
        let got2 = route_candidates(&reg2, JobKind::Image, &needs2);
        assert_eq!(got2.len(), 1);
        assert_eq!(got2[0].provider.address, "strong");
    }

    /// Item #97: a `min_gflops` route may only be decided by a number this box
    /// measured on an idle GPU. Everything else is *unknown*, never evidence.
    #[test]
    fn min_gflops_gates_only_on_an_attested_idle_measurement() {
        let needs = RouteNeeds {
            min_gflops: 500,
            ..Default::default()
        };
        let rtt = RttOverrides::new();

        // Verified and strong enough: routed, flagged verified.
        let mut good = prov_caps("good", "http://good", 5, "", &["ImageGeneration"]);
        good.gflops = 823;
        let got = route_candidates(&[good.clone()], JobKind::Image, &needs);
        assert_eq!(got.len(), 1);
        assert!(!got[0].gflops_unverified);

        // Same number, unverified source (a hand-typed --gflops or a stale chain
        // record): it may NOT be used to admit OR exclude the box. With a
        // verified candidate present it is withheld; with nothing else it is a
        // flagged last resort.
        let mut hand_typed = good.clone();
        hand_typed.address = "typed".into();
        hand_typed.gflops = 30_000;
        hand_typed.gflops_source = "--gflops (chain attestation unreadable)".into();
        let got = route_candidates(&[good.clone(), hand_typed.clone()], JobKind::Image, &needs);
        assert_eq!(got.len(), 1, "the unverified box is not a normal candidate");
        assert_eq!(got[0].provider.address, "good");

        let only = route_candidates(&[hand_typed.clone()], JobKind::Image, &needs);
        assert_eq!(only.len(), 1, "never silently exclude a capable box");
        assert!(
            only[0].gflops_unverified,
            "admitted only as a flagged last resort"
        );

        // An idle measurement BELOW the floor is evidence, and it excludes —
        // even when it is the only candidate.
        let mut weak = good.clone();
        weak.address = "weak".into();
        weak.gflops = 300;
        assert!(route_candidates(&[weak], JobKind::Image, &needs).is_empty());

        // Ungated jobs (`min_gflops: 0`) never care about the source at all.
        let open = route_candidates(&[hand_typed], JobKind::Image, &RouteNeeds::default());
        assert_eq!(open.len(), 1);
        assert!(!open[0].gflops_unverified);
    }

    /// Text routing (`/v1/chat/completions`) requests no floor, so the stricter
    /// gflops provenance rule must not change its behaviour.
    #[test]
    fn text_routing_without_a_floor_is_unaffected_by_gflops_provenance() {
        let mut p = prov_caps("p", "http://p", 5, "llama3.2:1b", &["LLMInference"]);
        p.gflops = 0;
        p.gflops_source = String::new();
        let needs = RouteNeeds {
            model: "llama3.2:1b".into(),
            ..Default::default()
        };
        let got = route_candidates(&[p], JobKind::Text, &needs);
        assert_eq!(got.len(), 1);
        assert!(!got[0].gflops_unverified);
    }

    /// A provider that cannot receive work (stale pull poll) or that is not
    /// healthy (`last_seen` cleared by a failed /status poll) is not a candidate.
    #[test]
    fn unhealthy_and_undeliverable_providers_are_not_candidates() {
        let mut stale_pull = prov_caps("stale-pull", "http://sp", 1, "m", &["LLMInference"]);
        stale_pull.pulled_seen = Some(Instant::now() - Duration::from_secs(POLL_CAPS_TTL_SECS + 1));
        let mut never_pulled = prov_caps("never-pull", "http://np", 1, "m", &["LLMInference"]);
        never_pulled.pulled_seen = None;
        let mut dead = prov_caps("dead", "http://d", 1, "m", &["LLMInference"]);
        dead.last_seen = None;
        let reg = vec![stale_pull, never_pulled, dead];
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        assert!(route_candidates(&reg, JobKind::Text, &needs).is_empty());
    }

    /// Free capacity is preferred; when NO box has any, busy boxes are still
    /// returned so the job queues instead of being refused.
    #[test]
    fn free_capacity_is_preferred_but_a_busy_fleet_still_queues() {
        let mut busy = prov_caps("busy", "http://busy", 1, "m", &["LLMInference"]);
        busy.active = 1;
        busy.capacity = 1; // one GPU = one job: a running job means no free slot
        let idle = prov_caps("idle", "http://idle", 300, "m", &["LLMInference"]);
        let needs = RouteNeeds {
            model: "m".into(),
            ..Default::default()
        };
        let got = route_candidates(&[busy.clone(), idle], JobKind::Text, &needs);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].provider.address, "idle");
        let only_busy = route_candidates(&[busy], JobKind::Text, &needs);
        assert_eq!(only_busy.len(), 1, "a busy fleet queues, it does not 503");
    }

    /// Item #70 failover: a `NotAttempted` refusal moves to the NEXT provider —
    /// here an image is served by the second box after the first refuses
    /// (no diffusion endpoint / provider-signed refund).
    #[test]
    fn a_refusal_moves_to_the_next_candidate_and_the_second_provider_serves() {
        use gpn_agent::hub_ap::ChannelFail;
        let first = prov_caps(
            "first",
            "http://first:8093/status",
            1,
            "sd-turbo",
            &["ImageGeneration"],
        );
        let second = prov_caps(
            "second",
            "http://second:8093/status",
            50,
            "sd-turbo",
            &["ImageGeneration"],
        );
        let cands = route_candidates(
            &[first, second],
            JobKind::Image,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            },
        );
        assert_eq!(cands[0].provider.address, "first");
        let mut tried = Vec::new();
        let out = failover("test-image", &cands, |p| {
            tried.push(p.address.clone());
            if p.address == "first" {
                Err(ChannelFail::NotAttempted(
                    "provider refunded the assignment".into(),
                ))
            } else {
                Ok(p.address.clone())
            }
        });
        match out {
            Failover::Served {
                value,
                provider,
                attempted,
                ..
            } => {
                assert_eq!(value, "second");
                assert_eq!(provider.address, "second");
                assert_eq!(attempted, 2);
            }
            other => panic!("expected the second provider to serve, got {other:?}"),
        }
        assert_eq!(tried, vec!["first", "second"]);
    }

    /// An `Ambiguous` failure (5xx / unverifiable 200) STOPS the walk: the
    /// provider may hold a pre-signed settle, so a retry could double-charge.
    #[test]
    fn an_ambiguous_failure_never_fails_over() {
        use gpn_agent::hub_ap::ChannelFail;
        let a = prov_caps("a", "http://a:8093/status", 1, "m", &["LLMInference"]);
        let b = prov_caps("b", "http://b:8093/status", 2, "m", &["LLMInference"]);
        let cands = route_candidates(
            &[a, b],
            JobKind::Text,
            &RouteNeeds {
                model: "m".into(),
                ..Default::default()
            },
        );
        let mut tried = Vec::new();
        let out: Failover<String> = failover("test-text", &cands, |p| {
            tried.push(p.address.clone());
            Err(ChannelFail::Ambiguous(
                "500 after the assignment was signed".into(),
            ))
        });
        assert_eq!(tried, vec!["a"], "must not touch the second provider");
        match out {
            Failover::Ambiguous { reason, attempted } => {
                assert_eq!(attempted, 1);
                assert!(reason.contains("500"));
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
    }

    /// Exhaustion is a 503 that names a reason for EVERY candidate, and the walk
    /// stops after `MAX_ROUTE_ATTEMPTS` (never an unbounded retry storm).
    #[test]
    fn exhaustion_reports_every_candidate_reason_and_caps_attempts() {
        use gpn_agent::hub_ap::ChannelFail;
        let reg: Vec<Provider> = (0..5)
            .map(|i| {
                prov_caps(
                    &format!("p{i}"),
                    &format!("http://p{i}:8093/status"),
                    i as u64,
                    "m",
                    &["LLMInference"],
                )
            })
            .collect();
        let cands = route_candidates(
            &reg,
            JobKind::Text,
            &RouteNeeds {
                model: "m".into(),
                ..Default::default()
            },
        );
        assert_eq!(cands.len(), 5);
        let mut tried = 0;
        let out: Failover<String> = failover("test-exhaust", &cands, |p| {
            tried += 1;
            Err(ChannelFail::NotAttempted(format!("{} is down", p.address)))
        });
        assert_eq!(
            tried, MAX_ROUTE_ATTEMPTS,
            "at most {MAX_ROUTE_ATTEMPTS} attempts"
        );
        let reasons = match out {
            Failover::Exhausted { reasons } => reasons,
            other => panic!("expected Exhausted, got {other:?}"),
        };
        assert_eq!(reasons.len(), MAX_ROUTE_ATTEMPTS);
        assert!(reasons[0].starts_with("p0: "));
        assert!(reasons[1].starts_with("p1: "));
        let body = exhaustion_json(JobKind::Image, &reasons);
        assert_eq!(body["error"]["type"], "gpn_unavailable");
        assert_eq!(
            body["error"]["candidates"].as_array().unwrap().len(),
            MAX_ROUTE_ATTEMPTS
        );
        assert!(body["error"]["message"].as_str().unwrap().contains("image"));
    }

    /// #186: a structurally undialable candidate must not consume a failover slot.
    ///
    /// Live shape (2026-11-15 07:57:10): three pull-only Windows boxes were
    /// candidates #1–#3, the healthy local provider advertising the requested
    /// model was #4, and `take(MAX_ROUTE_ATTEMPTS)` meant it was never dialled —
    /// the request fell back to on-chain escrow and the lease went to a box that
    /// cannot store a payload (#185), so the caller hung to a Cancelled job.
    #[test]
    fn a_pull_only_candidate_never_consumes_an_attempt_slot() {
        let pull_only = |i: usize| RouteCandidate {
            provider: prov_caps(
                &format!("pull{i}"),
                &format!("pull://pull{i}"),
                0,
                "m",
                &["LLMInference"],
            ),
            needs_pull: true,
            gflops_unverified: false,
        };
        let dialable = |i: usize| RouteCandidate {
            provider: prov_caps(
                &format!("box{i}"),
                &format!("http://box{i}:8093/status"),
                50,
                "m",
                &["LLMInference"],
            ),
            needs_pull: false,
            gflops_unverified: false,
        };

        // The live shape: pull-only boxes first, the dialable box last.
        let cands = vec![pull_only(1), pull_only(2), pull_only(3), dialable(4)];
        let mut tried: Vec<String> = Vec::new();
        let out = failover("test-text", &cands, |p| {
            tried.push(p.address.clone());
            Ok(p.address.clone())
        });
        assert_eq!(
            tried,
            vec!["box4"],
            "pull-only boxes are structurally undialable — they must be skipped, not counted"
        );
        match out {
            Failover::Served {
                value, attempted, ..
            } => {
                assert_eq!(value, "box4");
                assert_eq!(attempted, 1, "the dialable attempt is attempt #1");
            }
            other => panic!("expected the dialable provider to serve, got {other:?}"),
        }

        // The cap still bounds real work: five dialable boxes => three attempts.
        let all_dialable: Vec<RouteCandidate> = (0..5).map(dialable).collect();
        let mut tried = 0;
        let out: Failover<String> = failover("test-cap", &all_dialable, |_| {
            tried += 1;
            Err(gpn_agent::hub_ap::ChannelFail::NotAttempted("down".into()))
        });
        assert_eq!(tried, MAX_ROUTE_ATTEMPTS);
        match out {
            Failover::Exhausted { reasons } => assert_eq!(reasons.len(), MAX_ROUTE_ATTEMPTS),
            other => panic!("expected Exhausted, got {other:?}"),
        }

        // A fleet of nothing but pull-only boxes still refuses honestly, and the
        // reason says why rather than an empty list.
        let only_pull: Vec<RouteCandidate> = (0..2).map(pull_only).collect();
        let out: Failover<String> = failover("test-pull", &only_pull, |_| {
            panic!("an undialable candidate must never be attempted")
        });
        match out {
            Failover::Exhausted { reasons } => {
                assert_eq!(reasons.len(), 1);
                assert!(
                    reasons[0].contains("pull-only") && reasons[0].contains("2 candidate"),
                    "reason must name the structural cause: {reasons:?}"
                );
            }
            other => panic!("expected Exhausted, got {other:?}"),
        }
    }

    /// Item #109: the refresher used to collapse *every* unsuccessful read into
    /// one `Fallback` line, so an unreachable node and a chain nobody had posted
    /// a feed to looked identical — and the log blamed the chain for our own
    /// blind spot. Both still keep the last good prices; only the report differs.
    #[test]
    fn a_failed_feed_read_is_not_reported_as_a_missing_feed() {
        let live = "Rpc error: RPC error: The background task closed connection closed; \
                    restart required"
            .to_string();
        let unreadable = apply_feed_read(FeedRead::Unreadable(live.clone()));
        match &unreadable {
            FeedSource::Unreadable(why) => assert_eq!(why, &live),
            other => panic!("a failed read must not be reported as {:?}", other),
        }
        // A genuinely empty `CurrentFeed` is a different statement entirely.
        assert!(matches!(
            apply_feed_read(FeedRead::Absent),
            FeedSource::Fallback
        ));
        assert!(!unreadable.same_kind(&FeedSource::Fallback));
        assert!(!unreadable.same_kind(&FeedSource::OnChain));
        // The same failure with different text must not re-log every tick.
        assert!(unreadable.same_kind(&FeedSource::Unreadable("Connection refused".into())));
        assert!(!FeedSource::Fallback.same_kind(&FeedSource::OnChain));
    }

    /// The text facade and the image facade use the same `route_candidates`, so
    /// the ordering rules cannot drift apart again.
    #[test]
    fn text_and_image_share_the_same_pipeline() {
        let mut llm = prov_caps("llm", "http://llm", 5, "llama3.2:1b", &["LLMInference"]);
        llm.models = vec!["llama3.2:1b".into()];
        let diff = prov_caps("diff", "http://diff", 5, "", &["ImageGeneration"]);
        let reg = vec![llm, diff];
        let text = pick(&reg, 0, 0, 0, 0.0, "llama3.2:1b", 0, &RttOverrides::new());
        let img = route_candidates(
            &reg,
            JobKind::Image,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            },
        );
        assert_eq!(text.unwrap().0.address, "llm");
        assert_eq!(img[0].provider.address, "diff");
        // Same filter set: strip the diffusion capability and nothing is left.
        let mut no_cap = reg.clone();
        no_cap[1].capabilities.clear();
        assert!(route_candidates(
            &no_cap,
            JobKind::Image,
            &RouteNeeds {
                model: "sd-turbo".into(),
                ..Default::default()
            }
        )
        .is_empty());
    }

    // ── referral capture (data collection only) ─────────────────────────────

    fn ref_tmp(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("gpn-ap-ref-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("referral-registry.json");
        (dir, p)
    }

    /// The heartbeat's `ref` reaches the registry once, and a later heartbeat
    /// with a different code does NOT re-point the address (first write wins).
    #[test]
    fn ap_records_the_first_referral_and_never_overwrites_it() {
        let (dir, reg) = ref_tmp("once");
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let hb = json!({"address": "5Miner", "gflops": 900, "ref": "team-alpha", "peer_id": pid});
        let mut out = vec![provider_from_caps("5Miner", &hb, "http://h1".into(), 5)];
        apply_referrals_at(&mut out, &reg);
        assert_eq!(out[0].referral.as_deref(), Some("team-alpha"));

        // Same address, a different claim on a later sweep.
        let hb2 =
            json!({"address": "5Miner", "gflops": 900, "ref": "someone-else", "peer_id": pid});
        let mut out = vec![provider_from_caps("5Miner", &hb2, "http://h1".into(), 5)];
        apply_referrals_at(&mut out, &reg);
        assert_eq!(
            out[0].referral.as_deref(),
            Some("team-alpha"),
            "the recorded attribution must not be rewritable"
        );
        let stored = gpn_agent::referral::load_registry(&reg);
        assert_eq!(stored["5Miner"].r#ref, "team-alpha");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A node cannot refer itself through the AP: its own address or the code
    /// derived from its own peer id is refused (and logged), and it stays
    /// routable — attribution is not a gate.
    #[test]
    fn ap_rejects_self_referral_and_bad_codes_but_keeps_the_provider() {
        let (dir, reg) = ref_tmp("self");
        let pid = "12D3KooWAFtUNxc6RgC9rq5uSHXd5XUncEcPqp77UU98oN6hSVFo";
        let own = gpn_agent::referral::peer_ref_code(pid).unwrap();

        let mut out = vec![
            provider_from_caps(
                "5Self",
                &json!({"address": "5Self", "peer_id": pid, "ref": own}),
                "http://self".into(),
                5,
            ),
            provider_from_caps(
                "5Bad",
                &json!({"address": "5Bad", "ref": "not a code"}),
                "http://bad".into(),
                5,
            ),
            provider_from_caps(
                "5NoRef",
                &json!({"address": "5NoRef", "gflops": 500}),
                "http://noref".into(),
                5,
            ),
            provider_from_caps(
                "5Good",
                &json!({"address": "5Good", "ref": "Team_Alpha-1"}),
                "http://good".into(),
                5,
            ),
        ];
        apply_referrals_at(&mut out, &reg);
        assert_eq!(out.len(), 4, "attribution never drops a provider");
        assert!(out[0].referral.is_none(), "self-referral must not record");
        assert!(out[1].referral.is_none(), "an invalid code must not record");
        assert!(out[2].referral.is_none(), "no code stays unseen");
        // Stored as given (case preserved), compared case-insensitively.
        assert_eq!(out[3].referral.as_deref(), Some("Team_Alpha-1"));
        assert_eq!(gpn_agent::referral::load_registry(&reg).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Row 223 end to end at the AP's ingress: a derived code is checked against
    /// the address the node published, and a code that does not recompute from
    /// that address is recorded as evidence (`invalid_for_address`) rather than
    /// credited or silently dropped.
    #[test]
    fn ap_verifies_a_derived_code_against_the_published_address() {
        use gpn_agent::referral::{derive_code, display_form, load_registry};
        const ALICE: &str = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";
        const BOB: &str = "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty";
        let (dir, reg) = ref_tmp("derived");
        let code = display_form(&derive_code(ALICE).unwrap());

        let mut out = vec![
            provider_from_caps(
                "5VerifiedNode",
                &json!({"address": "5VerifiedNode", "ref": code, "ref_address": ALICE}),
                "http://v".into(),
                5,
            ),
            // Same code replayed with the wrong address: recorded, not credited.
            provider_from_caps(
                "5ReplayNode",
                &json!({"address": "5ReplayNode", "ref": code, "ref_address": BOB}),
                "http://r".into(),
                5,
            ),
            // Legacy typed code: still works, labelled legacy.
            provider_from_caps(
                "5LegacyNode",
                &json!({"address": "5LegacyNode", "ref": "team-alpha"}),
                "http://l".into(),
                5,
            ),
        ];
        apply_referrals_at(&mut out, &reg);
        assert_eq!(out.len(), 3, "attribution never drops a provider");
        let stored = load_registry(&reg);
        assert_eq!(
            stored["5VerifiedNode"].status,
            gpn_agent::referral::STATUS_VERIFIED
        );
        assert_eq!(stored["5VerifiedNode"].derived_from.as_deref(), Some(ALICE));
        assert_eq!(
            stored["5ReplayNode"].status,
            gpn_agent::referral::STATUS_INVALID_FOR_ADDRESS
        );
        assert_eq!(
            stored["5LegacyNode"].status,
            gpn_agent::referral::STATUS_LEGACY
        );
        // A replayed code is still routable: attribution is not a gate.
        assert_eq!(out[1].referral.as_deref(), Some(code.as_str()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `/providers` carries the attribution (it is not a secret) and `null`
    /// when the address has none — the field is additive, never a gate.
    #[test]
    fn providers_view_exposes_the_recorded_referral() {
        let mut p = prov("5Ref", "http://r", 5, "m");
        p.referral = Some("team-alpha".into());
        let v = json!({"address": p.address, "referral": p.referral});
        assert_eq!(v["referral"], json!("team-alpha"));
        let q = prov("5Plain", "http://q", 5, "m");
        assert_eq!(json!({"referral": q.referral})["referral"], Value::Null);
    }

    /// Item 253: a GPU fingerprint is self-reported, so the directory must
    /// label it `verified` or `unverified` — never publish it as a bare fact.
    /// A provider the chain has not confirmed is `unverified`, and the field is
    /// present (not omitted) so a consumer cannot mistake silence for proof.
    #[test]
    fn providers_view_labels_the_gpu_fingerprint() {
        let p = prov("5Gpu", "http://g", 5, "m");
        let v = provider_json(&p);
        assert_eq!(
            v["gpu_fingerprint"]["verified"],
            json!(false),
            "unproven must be labelled, not omitted: {v}"
        );
        assert!(
            v["gpu_fingerprint"].get("hash").is_some(),
            "the field must exist even when the hash is unknown: {v}"
        );
    }

    /// A legacy heartbeat (no `ref` key at all) is a provider with no referral —
    /// exactly as before this feature existed.
    #[test]
    fn a_heartbeat_without_ref_parses_with_no_referral() {
        let v = json!({"address": "5Old", "gflops": 825});
        let p = provider_from_caps("5Old", &v, "http://old".into(), 5);
        assert!(p.referral.is_none());
        assert_eq!(p.gflops, 825);
    }

    /// `/genesis-spec` must never echo the file's stale `bootNodes`. A spec
    /// whose file still says `/ip4/127.0.0.1/...` is served with the canonical
    /// list, while genesis/code/properties stay byte-identical.
    #[test]
    fn genesis_spec_serves_canonical_bootnodes_not_the_files() {
        let spec = r#"{"name":"GPN Public Testnet","id":"gpn_testnet","bootNodes":["/ip4/127.0.0.1/tcp/30333/p2p/12D3KooWNm2fbwKaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],"protocolId":"gpn","properties":{"tokenDecimals":12,"tokenSymbol":"GPN"},"genesis":{"runtimeGenesis":{"code":"0x0061736d","config":{}}}}"#;
        let bn = gpn_agent::chainspec::canonical_bootnodes();
        let served = chain_spec_for_serving(spec, &bn).unwrap();
        let v: serde_json::Value = serde_json::from_str(&served).unwrap();
        assert_eq!(v["bootNodes"], json!(bn));
        assert!(!served.contains("127.0.0.1"));
        let orig: serde_json::Value = serde_json::from_str(spec).unwrap();
        assert_eq!(v["genesis"], orig["genesis"], "genesis must be untouched");
        assert_eq!(v["properties"], orig["properties"]);
        assert_eq!(v["protocolId"], orig["protocolId"]);
        assert_eq!(
            gpn_agent::chainspec::genesis_sha256(&served).unwrap(),
            gpn_agent::chainspec::genesis_sha256(spec).unwrap()
        );
    }

    /// The served document is byte-identical outside the `bootNodes` array.
    #[test]
    fn genesis_spec_rewrite_touches_only_the_array() {
        let spec =
            r#"{"a":1,"bootNodes":[],"genesis":{"runtimeGenesis":{"code":"0x00"}},"z":[1,2]}"#;
        let served =
            chain_spec_for_serving(spec, &["/ip4/203.0.113.9/tcp/30333".to_string()]).unwrap();
        assert!(served.starts_with(r#"{"a":1,"bootNodes":["#));
        assert!(served.ends_with(r#""genesis":{"runtimeGenesis":{"code":"0x00"}},"z":[1,2]}"#));
    }

    // ── POST /join ─────────────────────────────────────────────────────────

    fn join_tmp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gpn-sched-join-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("join-applications.jsonl")
    }

    fn join_body(name: &str) -> String {
        json!({
            "name": name,
            "email": "ada@example.com",
            "role": "GPU / CUDA engineering",
            "message": "I wrote a memory-hard kernel once.",
        })
        .to_string()
    }

    fn lines(path: &std::path::Path) -> usize {
        std::fs::read_to_string(path)
            .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
    }

    #[test]
    fn join_stores_a_line_and_answers_ok() {
        let path = join_tmp("store");
        let resp = join_submission_with(&join_body("Ada Lovelace"), "10.9.0.1", &path, None);
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["stored"], json!(true));
        assert_eq!(resp["delivered"], json!(false));
        assert_eq!(lines(&path), 1);
        let rec: Value =
            serde_json::from_str(std::fs::read_to_string(&path).unwrap().trim()).unwrap();
        assert_eq!(rec["email"], json!("ada@example.com"));
        assert_eq!(rec["ip"], json!("10.9.0.1"));
        assert!(rec["received_at"].as_str().unwrap().ends_with('Z'));
        assert_eq!(rec["id"].as_str().unwrap().len(), 12);
    }

    #[test]
    fn join_honeypot_stores_nothing() {
        let path = join_tmp("honeypot");
        let body = json!({
            "name": "Spam Bot",
            "email": "bot@example.com",
            "message": "buy now",
            "website": "http://spam.example",
        })
        .to_string();
        let resp = join_submission_with(&body, "10.9.0.2", &path, None);
        assert_eq!(resp["ok"], json!(true), "a bot must see success");
        assert_eq!(resp["stored"], json!(false));
        assert_eq!(lines(&path), 0);
    }

    #[test]
    fn join_missing_fields_is_400() {
        let path = join_tmp("invalid");
        for body in [
            json!({"name": "Ada Lovelace"}).to_string(),
            json!({"name": "A", "email": "ada@example.com"}).to_string(),
            json!({"name": "Ada Lovelace", "email": "nope"}).to_string(),
        ] {
            let resp = join_submission_with(&body, "10.9.0.3", &path, None);
            assert_eq!(resp["_status"], json!(400), "body: {body}");
            assert_eq!(resp["ok"], json!(false));
        }
        assert_eq!(lines(&path), 0);
    }

    #[test]
    fn join_rate_limit_is_429_after_five() {
        let path = join_tmp("ratelimit");
        let ip = "10.9.0.40";
        for i in 0..5 {
            let resp = join_submission_with(&join_body("Ada Lovelace"), ip, &path, None);
            assert_eq!(resp["ok"], json!(true), "attempt {i}");
        }
        let blocked = join_submission_with(&join_body("Ada Lovelace"), ip, &path, None);
        assert_eq!(blocked["_status"], json!(429));
        assert_eq!(blocked["ok"], json!(false));
        assert_eq!(lines(&path), 5, "a throttled request stores nothing");
    }

    #[test]
    fn join_webhook_failure_still_succeeds_but_reports_not_delivered() {
        let path = join_tmp("undelivered");
        let resp = join_submission_with(
            &join_body("Ada Lovelace"),
            "10.9.0.50",
            &path,
            Some("http://127.0.0.1:1/hook"),
        );
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["stored"], json!(true));
        assert_eq!(resp["delivered"], json!(false));
        assert_eq!(lines(&path), 1);
        // The response must never mention the webhook or a filesystem path.
        let text = resp.to_string();
        assert!(!text.contains("127.0.0.1") && !text.contains("join-applications"));
    }

    // ── 2026-11-04 access-point thread leak ─────────────────────────────────
    //
    // Measured: 543 threads / 527 in `futex_do_wait` / 507 CLOSE-WAIT sockets /
    // 0 in `ep_poll` → every endpoint 503 within ~35 min of a restart. Cause: a
    // global mutex (`assign_replay`) held across `is_provider_registered`. These
    // tests pin the shape: the request path never waits on the chain, and the
    // OLD shape must reproduce the stranding (negative control).

    /// Negative control — the pre-fix shape: one global mutex held across a
    /// lookup that never returns. Every later caller is stranded exactly like
    /// the `/assignments` pollers were: after a generous wait NOT ONE request
    /// has completed. If this ever starts passing with `done > 0` early, the
    /// test is no longer modelling the bug and the positive tests are worthless.
    #[test]
    fn negative_control_lock_across_lookup_strands_every_caller() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let lock = Arc::new(Mutex::new(()));
        let release = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let (lock, release, done) = (lock.clone(), release.clone(), done.clone());
            handles.push(std::thread::spawn(move || {
                let _guard = lock.lock().unwrap();
                // "the chain RPC that never returns"
                while !release.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                done.fetch_add(1, Ordering::Relaxed);
            }));
        }
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(
            done.load(Ordering::Relaxed),
            0,
            "the lock-across-lookup shape must strand every caller (negative control)"
        );
        release.store(true, Ordering::Relaxed);
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(done.load(Ordering::Relaxed), 8);
    }

    /// The fix, under the same injected never-returning lookup: 64 concurrent
    /// requests all answer `Miss` (→ retryable 503) immediately, the chain is
    /// asked by exactly ONE background thread, and an unrelated handler step
    /// still completes. Thread count grows only by the request threads under
    /// test — no thread is stranded waiting for identity.
    #[test]
    fn resolver_never_blocks_the_request_path() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let resolver = Arc::new(AccountResolver::new(move |_addr: &str| {
            c.fetch_add(1, Ordering::Relaxed);
            loop {
                // Never returns — the dropped-oneshot socket of 2026-11-04.
                std::thread::sleep(Duration::from_secs(60));
            }
            #[allow(unreachable_code)]
            None
        }));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let started = Instant::now();
        let mut hs = Vec::new();
        for i in 0..64 {
            let r = resolver.clone();
            hs.push(std::thread::spawn(move || {
                r.resolve(&format!("peer-{i}"), now_secs())
            }));
        }
        for h in hs {
            let got = h.join().unwrap();
            assert!(
                matches!(got, CachedKey::Miss),
                "an unresolved account must answer retryable-unknown, got {got:?}"
            );
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "64 requests must not wait on the lookup (took {elapsed:?})"
        );
        // One refresher, not one per request.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "one in-flight lookup at a time"
        );
        // A second, unrelated endpoint step is unaffected by the stuck lookup.
        let d = Deadline::after(1);
        assert_eq!(d.block(&rt, async { 42 }), Some(42));
        assert!(!d.expired());
    }

    /// #144: a request that lands on a cold/expired cache entry must be SERVED
    /// by the refresh it queued, not answered 503 into a cache nobody re-reads.
    /// This is the exact shape that made the push lane fail 100 %.
    #[test]
    fn resolve_wait_serves_a_miss_once_the_refresh_lands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let resolver = AccountResolver::new(move |_addr: &str| {
            c.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(120));
            Some(true)
        });
        let addr = gpn_agent::provider_heartbeat::pubkey_to_ss58(&[11u8; 32]);
        let started = Instant::now();
        let got = resolver.resolve_wait(&addr, now_secs(), IDENTITY_WAIT);
        assert!(
            matches!(got, CachedKey::Hit(Some(_))),
            "the queued refresh must satisfy the waiting request, got {got:?}"
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(started.elapsed() < IDENTITY_WAIT + Duration::from_secs(1));
        // And the answer is cached: the next request costs no lookup.
        assert!(matches!(
            resolver.resolve_wait(&addr, now_secs(), IDENTITY_WAIT),
            CachedKey::Hit(Some(_))
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    /// An unreadable chain is UNKNOWN, not "unregistered": nothing is cached
    /// and the caller still gets the retryable 503.
    #[test]
    fn a_failed_identity_read_is_unknown_not_unregistered() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = calls.clone();
        let resolver = AccountResolver::new(move |_addr: &str| {
            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            None
        });
        let addr = gpn_agent::provider_heartbeat::pubkey_to_ss58(&[12u8; 32]);
        assert!(matches!(
            resolver.resolve(&addr, now_secs()),
            CachedKey::Miss
        ));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(resolver.cached_len(), 0, "unknown must not be cached");
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        // A later request queues a fresh read instead of reusing a verdict.
        let _ = resolver.resolve(&addr, now_secs());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    /// A cached answer (positive or negative) is served without ever asking the
    /// chain again, so a fleet of pollers costs zero RPCs inside the TTL.
    #[test]
    fn resolver_serves_cache_without_touching_the_chain() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let resolver = AccountResolver::new(move |_addr: &str| {
            c.fetch_add(1, Ordering::Relaxed);
            Some(true)
        });
        let addr = gpn_agent::provider_heartbeat::pubkey_to_ss58(&[9u8; 32]);
        resolver.refresh_now(&addr, Some(true));
        for _ in 0..100 {
            assert!(matches!(
                resolver.resolve(&addr, now_secs()),
                CachedKey::Hit(Some(_))
            ));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(resolver.cached_len(), 1);
    }

    /// The deadline actually bounds a blocking call and reports expiry.
    #[test]
    fn deadline_bounds_a_blocking_call() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = Deadline::after(1);
        let started = Instant::now();
        // `tokio::time::sleep`, not `thread::sleep`: the deadline works on
        // futures that yield (every subxt call does), and a future that blocks
        // its own worker cannot be interrupted by any timeout.
        let out: Option<()> = d.block(&rt, async {
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        assert!(out.is_none(), "a call past the deadline must report expiry");
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(d.expired());
        // An already-spent deadline does not start the work at all.
        assert_eq!(Deadline::after(1).block(&rt, async { 1 }), Some(1));
    }

    /// A refused pull is journaled once per window, not once per retry.
    ///
    /// `GET /assignments` is internet-facing, so an unregistered box retries
    /// forever: before this, three accounts produced 227 identical lines in
    /// 10 min. Addresses and reasons are tracked separately, so a second
    /// offender (or the same box failing differently) still gets its own line.
    #[test]
    fn a_refused_pull_is_logged_once_per_window_not_once_per_retry() {
        use gpn_agent::provider_heartbeat::{RejectNotice, REJECT_LOG_INTERVAL_SECS};
        let log = std::sync::Mutex::new(gpn_agent::provider_heartbeat::RejectLog::new());
        let t = 1_000u64;
        assert!(matches!(
            pull_refusal_notice(&log, "5Hgbpi", "unregistered", t),
            RejectNotice::First
        ));
        // Ten retries inside the window say nothing at all.
        for i in 1..=10 {
            assert!(matches!(
                pull_refusal_notice(&log, "5Hgbpi", "unregistered", t + i),
                RejectNotice::Suppressed
            ));
        }
        // A different account is its own first offender.
        assert!(matches!(
            pull_refusal_notice(&log, "5HVtpo", "unregistered", t + 11),
            RejectNotice::First
        ));
        // Same account, different reason: also its own line (a box that fixes
        // its registration but not its token must not go silent).
        assert!(matches!(
            pull_refusal_notice(&log, "5Hgbpi", "missing_credentials", t + 12),
            RejectNotice::First
        ));
        // After the window it speaks once more, with the count it swallowed.
        match pull_refusal_notice(
            &log,
            "5Hgbpi",
            "unregistered",
            t + REJECT_LOG_INTERVAL_SECS + 1,
        ) {
            RejectNotice::Summary { suppressed } => assert_eq!(suppressed, 10),
            other => panic!("expected a counted summary, got {other:?}"),
        };
    }

    /// Lock acquisition is bounded: a held mutex yields `None` instead of
    /// parking the handler thread (the mechanism that leaked sockets).
    #[test]
    fn lock_bounded_gives_up_instead_of_parking() {
        let m = Arc::new(Mutex::new(0u32));
        assert!(lock_bounded(&m, Duration::from_millis(50)).is_some());
        let held = m.lock().unwrap();
        let started = Instant::now();
        assert!(lock_bounded(&m, Duration::from_millis(100)).is_none());
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(held);
        assert!(lock_bounded(&m, Duration::from_millis(50)).is_some());
    }

    /// Row 451: a heartbeat 403 names the reason AND the action, so a node that
    /// is not registered knows what to do instead of looping silently.
    #[test]
    fn the_unregistered_heartbeat_403_body_names_reason_and_action() {
        let b = unregistered_heartbeat_body();
        assert_eq!(b["error"], json!("unregistered"));
        assert_eq!(b["reason"], json!("not a registered provider"));
        let action = b["action"].as_str().expect("the body must carry an action");
        assert!(action.contains("gpn_register --entry"), "{action}");
    }
}
