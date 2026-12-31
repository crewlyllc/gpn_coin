//! gpn_finetune_provider — provider-side on-network fine-tuning executor.
//!
//! Polls the chain for `FineTuning` jobs that are `Running` and assigned to this
//! signer, reads the dataset/model/params from the off-chain store, shells out
//! to the local LoRA fine-tuner (`gpn_finetune.py`, HF transformers + PEFT on
//! CUDA), stores the produced adapter artifact + its sha256, and settles the job
//! on-chain (`submit_result` then `complete_job`). The chain only sees the hash.
//!
//! Usage:
//!   gpn_finetune_provider [endpoint] [signer_uri] [poll_ms]
//! Env: ENDPOINT, SIGNER_URI, POLL_MS, GPN_FINETUNE_SCRIPT

use gpn_agent::chain::ChainClient;
use gpn_agent::llm::{get_job, LlmStore};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// A fine-tune that fails must never leave the job `Running` on chain with the
/// escrow locked — that is the #78 class in the one provider bin that still had
/// it: the old code wrote the error to the off-chain store only, so the chain
/// kept the job `Running` (and this provider, seeing `Running` + itself as the
/// provider, re-ran the whole training job every poll until the on-chain
/// deadline). Two shapes of failure, two treatments:
///
/// * the helper **ran and reported** `ok:false` — a verdict about this job's
///   dataset/model, so retrying cannot change it: fail on chain immediately;
/// * the helper **could not run at all** (missing script, wrong python, no
///   verdict, unparsable output) — an environment problem worth a bounded
///   number of retries before the job is failed instead of burning GPU forever.
const MAX_FT_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtFailure {
    /// The helper ran and returned a verdict (`ok:false`).
    Reported,
    /// No verdict at all: spawn/exit/output problem.
    Raw,
}

/// Whether this failure should be settled on chain now (`true`) or retried.
/// `Reported` is always terminal for the job; `Raw` is terminal once the bounded
/// budget is spent. The budget is floored at 1 so a misconfigured `0` cannot
/// turn every job into a single-attempt failure.
pub fn should_fail_now(kind: FtFailure, attempt: u32, max_attempts: u32) -> bool {
    match kind {
        FtFailure::Reported => true,
        FtFailure::Raw => attempt >= max_attempts.max(1),
    }
}

/// Bounded retries for settling an **already-trained** adapter.
///
/// The training is the expensive half; the settlement is two extrinsics. The
/// old code had no resume path at all: a `submit_result`/`complete_job` failure
/// propagated out of `run_job`, the job stayed `Running` and assigned to us, the
/// next pass saw it again and **re-ran the whole fine-tune** — and the first
/// thing a re-run does is `remove_dir_all(out_dir)`, i.e. it destroyed the
/// adapter it had already produced. A transient chain error therefore cost a
/// full GPU training run, every pass, until the on-chain deadline.
///
/// A resume retries only the two extrinsics, so the budget can be generous; it
/// is still bounded so a permanently unsettleable job does not spin forever
/// (the on-chain deadline refunds the requestor either way).
const MAX_SETTLE_ATTEMPTS: u32 = 20;

/// A settled-or-resumable outcome recovered from the off-chain store, so a
/// restart or a settlement failure does not throw the trained adapter away.
///
/// `status == "done"` is written by `complete_artifact` **before** the
/// settlement extrinsics, so it means "the adapter exists and is hashed", not
/// "the chain knows about it" — exactly the state a resume has to act on. The
/// hash must still be a real 32-byte hex digest and the adapter must still be on
/// disk; anything less is not resumable and the job is trained normally.
pub fn resumable_settlement(
    status: &str,
    hash: &str,
    artifact: &str,
    artifact_exists: bool,
) -> bool {
    status == "done"
        && !artifact.is_empty()
        && artifact_exists
        && hex::decode(hash).map(|b| b.len() == 32).unwrap_or(false)
}

/// Parse the fine-tuner's verdict out of its output.
///
/// `transformers`' `Trainer` prints progress dicts to stdout, so the verdict is
/// the **last non-empty line** — and it is a verdict even when the process
/// exited non-zero (the helper reports budget/data errors through JSON). Only
/// when nothing on the output is a JSON object carrying `ok` is the run treated
/// as having produced no verdict at all.
pub fn helper_verdict(
    stdout: &str,
    exit_ok: bool,
    stderr: &str,
) -> Result<serde_json::Value, String> {
    let last = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    match serde_json::from_str::<serde_json::Value>(last.trim()) {
        Ok(v) if v.get("ok").is_some() => Ok(v),
        other => {
            let tail = |s: &str| {
                let t: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
                t[t.len().saturating_sub(3)..].join(" | ")
            };
            Err(format!(
                "finetune helper produced no verdict (exit_ok={exit_ok}, parse={:?}): stdout[{}] stderr[{}]",
                other.err().map(|e| e.to_string()),
                tail(stdout),
                tail(stderr)
            ))
        }
    }
}

fn ft_script() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_FINETUNE_SCRIPT") {
        return PathBuf::from(p);
    }
    PathBuf::from("gpn_finetune.py")
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    let endpoint = args
        .get(1)
        .cloned()
        .or_else(|| std::env::var("ENDPOINT").ok())
        .unwrap_or_else(|| "ws://127.0.0.1:9944".to_string());
    let signer_uri = args
        .get(2)
        .cloned()
        .or_else(|| std::env::var("SIGNER_URI").ok())
        .unwrap_or_else(|| "//Alice".to_string());
    let poll_ms: u64 = args
        .get(3)
        .and_then(|s| s.parse().ok())
        .or_else(|| std::env::var("POLL_MS").ok().and_then(|s| s.parse().ok()))
        .unwrap_or(4000);

    // Row 369: one machine publishes ONE provider account. Refuse to serve
    // with a signer that is not the account this machine's node signs with
    // (two seeds on one host registered a phantom provider, 2026-12-04).
    if let Err(e) = gpn_agent::provider_identity::assert_provider_matches_node(&signer_uri) {
        eprintln!("[finetune] ! {e}");
        std::process::exit(78);
    }

    let client = ChainClient::new(&endpoint).await?.with_signer(&signer_uri);
    let me = {
        use subxt::tx::Signer as _;
        let s = gpn_agent::chain::signer::Sr25519Signer::from_uri(&signer_uri)?;
        let aid = s.account_id();
        let b: &[u8] = aid.as_ref();
        format!("0x{}", hex::encode(b))
    };

    println!(
        "GPN finetune provider running — endpoint={} signer={} poll={}ms script={}",
        endpoint,
        me,
        poll_ms,
        ft_script().display()
    );

    // Row 452 (c): local-first fine-tune. The node's own access point on this
    // box calls a loopback-only unbilled endpoint; no escrow, no chain, no
    // lease. Started before the poll loop so the endpoint is up with the
    // provider.
    spawn_local_server();

    // #46 Phase 1 — pull assignments from the AP (works behind NAT; see
    // gpn_agent::assign_pull). Push remains active unless GPN_ASSIGN_SOURCE=pull.
    if let Some(cfg) = gpn_agent::assign_pull::PullConfig::from_env(&me) {
        // #100: fine-tune only. This provider runs under its OWN wallet, so
        // without this filter it registered as a second, fully-capable
        // identity for this box (same peer id, same models) that could never
        // claim a chat or image job routed to it.
        gpn_agent::assign_pull::spawn(cfg.with_capabilities(&["FineTuning"]));
    }

    loop {
        // IDLE gate: while the operator idles the node we take no new job.
        // The pass below claims and runs in one go, so a job already started
        // finishes normally; what stops is the *next* claim.
        if !gpn_agent::idle::claims_allowed() {
            tokio::time::sleep(Duration::from_millis(poll_ms.max(1000))).await;
            continue;
        }
        if let Err(e) = process_once(&client, &me).await {
            eprintln!("[provider] cycle error: {e}");
        }
        tokio::time::sleep(Duration::from_millis(poll_ms)).await;
    }
}

/// How many trailing jobs to consider for self-claim each pass. A full
/// `0..next` scan every poll pegs the RPC once the ledger grows (same lesson as
/// the LLM provider), and fine-tune jobs are only ever newly created.
const CLAIM_WINDOW: u64 = 64;

async fn process_once(client: &ChainClient, me: &str) -> Result<(), Box<dyn std::error::Error>> {
    let next = client.get_next_job_id().await;

    // 0. Self-claim Pending fine-tune jobs. There is no AP/scheduler routing
    //    path for `FineTuning` yet, so this provider is the only consumer: it
    //    accepts + starts any recent Pending finetune job that has an off-chain
    //    payload here. `accept_job` is gated on-chain by the min_gflops
    //    attestation check, so an under-provisioned provider is rejected there.
    for id in next.saturating_sub(CLAIM_WINDOW)..next {
        let is_ft = get_job(id).map(|j| j.kind == "finetune").unwrap_or(false);
        if !is_ft {
            continue;
        }
        if let Some((state, _price, _req, provider)) = client.get_job_state(id).await {
            if state == "Pending" && provider.is_none() {
                if let Err(e) = client.accept_job(id).await {
                    eprintln!("[provider] accept #{id} failed: {e}");
                    continue;
                }
                if let Err(e) = client.start_job(id).await {
                    eprintln!("[provider] start #{id} failed: {e}");
                }
            }
        }
    }

    for id in 0..next {
        let job = match get_job(id) {
            Some(j) if j.kind == "finetune" => j,
            _ => continue,
        };
        if let Some((state, _price, _req, provider)) = client.get_job_state(id).await {
            if state == "Running" && provider.as_deref() == Some(me) {
                run_job(client, id, job).await?;
            }
        }
    }
    Ok(())
}

/// Per-job attempt counter for `Raw` (no-verdict) failures. In-process only:
/// a restart gets a fresh budget, which is intended — a restart is exactly when
/// the environment may have been fixed.
fn attempt_counters() -> &'static Mutex<HashMap<u64, u32>> {
    static COUNTERS: OnceLock<Mutex<HashMap<u64, u32>>> = OnceLock::new();
    COUNTERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bump_attempt(id: u64) -> u32 {
    let mut m = attempt_counters().lock().unwrap_or_else(|e| e.into_inner());
    let n = m.entry(id).or_insert(0);
    *n += 1;
    *n
}

fn clear_attempts(id: u64) {
    attempt_counters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

/// Per-job settlement counter, separate from the training budget: a resume must
/// not consume the training retries (and vice versa).
fn settle_counters() -> &'static Mutex<HashMap<u64, u32>> {
    static COUNTERS: OnceLock<Mutex<HashMap<u64, u32>>> = OnceLock::new();
    COUNTERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bump_settle_attempt(id: u64) -> u32 {
    let mut m = settle_counters().lock().unwrap_or_else(|e| e.into_inner());
    let n = m.entry(id).or_insert(0);
    *n += 1;
    *n
}

fn clear_settle_attempts(id: u64) {
    settle_counters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

/// `submit_result` + `complete_job` for an adapter that already exists. Split
/// out so the fresh-run path and the resume path settle exactly the same way.
async fn settle_adapter(
    client: &ChainClient,
    id: u64,
    hash: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut hb = [0u8; 32];
    hb.copy_from_slice(&hex::decode(hash)?);
    client.submit_result(id, hb, 0).await?;
    client.complete_job(id).await?;
    Ok(())
}

/// Settle an unpayable fine-tune on chain so the escrow refunds and the
/// capacity slot frees now instead of at the deadline. Reason 5 = the provider
/// cannot produce a result for this job (same code the LLM/diffusion providers
/// use for "owns it, provably cannot run it").
async fn fail_on_chain(client: &ChainClient, id: u64, why: &str) {
    match client.fail_job(id, 5).await {
        Ok(()) => println!(
            "[job {id}] failed on-chain ({why}) — escrow refunded, slot freed"
        ),
        Err(e) => eprintln!(
            "[job {id}] fail_job after '{why}' did not land: {e} (the on-chain deadline path still refunds)"
        ),
    }
}

async fn run_job(
    client: &ChainClient,
    id: u64,
    job: gpn_agent::llm::LlmJob,
) -> Result<(), Box<dyn std::error::Error>> {
    let dataset = job.dataset.unwrap_or_default();
    let n_examples = dataset.matches("\"prompt\"").count();
    println!(
        "[job {id}] fine-tune — model={} examples={} lora_r={} epochs={}",
        job.model,
        n_examples,
        job.lora_r.unwrap_or(16),
        job.epochs.unwrap_or(2)
    );
    // #95(a) — resume an already-trained adapter instead of re-training it.
    // `complete_artifact` writes `status:"done"` + the hash BEFORE the
    // settlement extrinsics, so a job that is `Running` and assigned to us with
    // a done record in this provider's store already has its adapter on disk:
    // only the two settlement extrinsics are missing. Re-training here would
    // `remove_dir_all` that adapter (the first thing a run does) and burn the
    // GPU again on every poll.
    if let Some(prev) = LlmStore::new().get(id) {
        let hash = prev.result_hash.clone().unwrap_or_default();
        let artifact = prev.artifact_path.clone().unwrap_or_default();
        let exists = !artifact.is_empty() && std::path::Path::new(&artifact).exists();
        if resumable_settlement(&prev.status, &hash, &artifact, exists) {
            let attempt = bump_settle_attempt(id);
            if attempt > MAX_SETTLE_ATTEMPTS {
                eprintln!(
                    "[job {id}] settlement still failing after {MAX_SETTLE_ATTEMPTS} attempts — leaving the job to the on-chain deadline (the adapter {artifact} is kept on disk)"
                );
                return Ok(());
            }
            println!(
                "[job {id}] resuming settlement (attempt {attempt}/{MAX_SETTLE_ATTEMPTS}) — adapter {artifact} is already on disk, not re-training"
            );
            settle_adapter(client, id, &hash).await?;
            clear_settle_attempts(id);
            println!(
                "[job {id}] done (resumed) — adapter {artifact} hash {:.16}…",
                hash
            );
            return Ok(());
        }
    }

    let _ = LlmStore::new().set_status(id, "running");

    let out_dir = gpn_agent::utils::temp_dir()
        .join(format!("gpn_artifacts/job_{id}_ft"))
        .to_string_lossy()
        .to_string();
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir)?;

    let req_json = json!({
        "model": job.model,
        "dataset": serde_json::from_str::<serde_json::Value>(&dataset)
            .unwrap_or_else(|_| serde_json::json!([])),
        "output": out_dir,
        "lora_r": job.lora_r.unwrap_or(16),
        "epochs": job.epochs.unwrap_or(2),
    });
    let req_file = gpn_agent::utils::temp_path(&format!("gpn_ft_req_{}.json", id));
    std::fs::write(&req_file, serde_json::to_string(&req_json)?)?;

    let script = ft_script();
    let req_file2 = req_file.clone();
    let outcome = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
        let child = std::process::Command::new("python3")
            .arg(&script)
            .arg(&req_file2)
            .output()
            .map_err(|e| format!("spawn python3: {e}"))?;
        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        helper_verdict(&stdout, child.status.success(), &stderr)
    })
    .await;

    // Normalise the three failure limbs into (kind, message): a helper verdict,
    // a helper that produced no verdict, or the blocking task panicking.
    let (kind, message, out) = match outcome {
        Ok(Ok(v)) if v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false) => {
            (None, String::new(), Some(v))
        }
        Ok(Ok(v)) => {
            let err = v
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("unknown finetune error")
                .to_string();
            (Some(FtFailure::Reported), err, None)
        }
        Ok(Err(msg)) => (Some(FtFailure::Raw), msg, None),
        Err(join) => (
            Some(FtFailure::Raw),
            format!("finetune task failed: {join}"),
            None,
        ),
    };

    if let Some(kind) = kind {
        // Never leave a failed tune `Running` on chain with the escrow locked.
        let _ = LlmStore::new().set_error(id, &message);
        let attempt = bump_attempt(id);
        if should_fail_now(kind, attempt, MAX_FT_ATTEMPTS) {
            eprintln!(
                "[job {id}] fine-tune {} (attempt {attempt}/{MAX_FT_ATTEMPTS}): {message}",
                if kind == FtFailure::Reported {
                    "reported an error — not retrying"
                } else {
                    "could not run — out of retries"
                }
            );
            fail_on_chain(client, id, "the fine-tune cannot produce a result").await;
            // Only a terminal failure clears the budget; a retry must keep
            // counting or the job is retried forever (the very defect here).
            clear_attempts(id);
        } else {
            eprintln!(
                "[job {id}] fine-tune could not run (attempt {attempt}/{MAX_FT_ATTEMPTS}): {message} — retrying on the next pass"
            );
        }
        let _ = std::fs::remove_file(&req_file);
        return Ok(());
    }

    let out = out.expect("a successful verdict produced a json body");
    clear_attempts(id);

    {
        let artifact = out["artifact"].as_str().unwrap_or("").to_string();
        let media = out["media_type"]
            .as_str()
            .unwrap_or("application/zip")
            .to_string();
        let hash = out["sha256"].as_str().unwrap_or("").to_string();
        let loss = out["loss"].as_f64().unwrap_or(0.0);
        // Recorded before settlement on purpose: if the next two calls fail, the
        // resume path above settles this adapter instead of re-training it.
        let _ = LlmStore::new().complete_artifact(id, &artifact, &media, &hash);
        settle_adapter(client, id, &hash).await?;
        clear_settle_attempts(id);
        println!("[job {id}] done — adapter {artifact} loss={loss:.3} hash {hash:.16}…");
        // Auto-register the tuned model for serving (tuned-<jobid>): merge LoRA
        // -> GGUF -> ollama create, detached so the poll loop isn't blocked.
        spawn_servemodel(id, &job.model, &out_dir);
    }
    let _ = std::fs::remove_file(&req_file);
    Ok(())
}

/// Spawn gpn_servemodel.py (detached) to register the tuned adapter as an
/// ollama model named `tuned-<job_id>`. Uses the same training template so the
/// served model answers in the format it was fine-tuned on.
fn spawn_servemodel(job_id: u64, base_model: &str, adapter_dir: &str) {
    let script =
        std::env::var("GPN_SERVEMODEL_SCRIPT").unwrap_or_else(|_| "gpn_servemodel.py".to_string());
    let req = json!({
        "base_model": base_model,
        "adapter_dir": adapter_dir,
        "name": format!("tuned-{}", job_id),
    });
    let req_file = gpn_agent::utils::temp_path(&format!("gpn_serve_req_{}.json", job_id));
    if let Ok(js) = serde_json::to_string(&req) {
        if let Err(e) = std::fs::write(&req_file, js) {
            eprintln!("[job {job_id}] servemodel: cannot write req: {e}");
            return;
        }
    } else {
        eprintln!("[job {job_id}] servemodel: serialization failed");
        return;
    }
    let script2 = script.clone();
    let req_file2 = req_file.clone();
    let name = format!("tuned-{job_id}");
    std::thread::spawn(move || {
        let out = std::process::Command::new("python3")
            .arg(&script2)
            .arg(&req_file2)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        match out {
            Ok(mut child) => {
                // Detach: wait briefly; if still running, leave it (it will finish on its own).
                let _ = child.wait();
                println!(
                    "[job {job_id}] servemodel registration finished — model {name} (if ok:true)"
                );
            }
            Err(e) => eprintln!("[job {job_id}] servemodel spawn failed: {e}"),
        }
        let _ = std::fs::remove_file(&req_file2);
    });
}

/// Row 452 (c): loopback-only HTTP endpoint for local-first fine-tunes.
///
/// `POST /local/job` `{id, model, dataset, lora_r, epochs}` spawns the same
/// `gpn_finetune.py` helper the channel path uses and records progress in the
/// shared off-chain store (`~/.gpn`) under the caller-chosen id; the AP polls
/// `GET /v1/finetunes/<id>` from that store. Nothing here touches the chain.
/// `GET /local/status` answers `{ok:true, kind:"finetune"}` so the AP can
/// probe the endpoint before accepting a request.
fn local_port() -> u16 {
    std::env::var("GPN_FINETUNE_LOCAL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8096)
}

fn spawn_local_server() {
    let port = local_port();
    let listen = format!("127.0.0.1:{port}");
    let server = match tiny_http::Server::http(&listen) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[finetune] local endpoint {listen} not available: {e}");
            return;
        }
    };
    println!("[finetune] local endpoint http://{listen}/local/job (loopback only, unbilled)");
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            std::thread::spawn(move || handle_local_request(req));
        }
    });
}

fn handle_local_request(mut req: tiny_http::Request) {
    let json_hdr =
        tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    let loopback = req
        .remote_addr()
        .map(|a| a.ip().is_loopback())
        .unwrap_or(false);
    if !loopback {
        let _ = req.respond(
            tiny_http::Response::from_string(
                json!({"ok": false, "error": "loopback only"}).to_string(),
            )
            .with_header(json_hdr)
            .with_status_code(403),
        );
        return;
    }
    let path = req.url().split('?').next().unwrap_or("/").to_string();
    if req.method() == &tiny_http::Method::Get && path == "/local/status" {
        let _ = req.respond(
            tiny_http::Response::from_string(
                json!({"ok": true, "kind": "finetune", "local_port": local_port()}).to_string(),
            )
            .with_header(json_hdr),
        );
        return;
    }
    if req.method() == &tiny_http::Method::Post && path == "/local/job" {
        let mut body = String::new();
        if let Err(e) = std::io::Read::read_to_string(req.as_reader(), &mut body) {
            let _ = req.respond(
                tiny_http::Response::from_string(
                    json!({"ok": false, "error": format!("cannot read body: {e}")}).to_string(),
                )
                .with_header(json_hdr)
                .with_status_code(400),
            );
            return;
        }
        if !gpn_agent::idle::claims_allowed() {
            let _ = req.respond(
                tiny_http::Response::from_string(
                    json!({"ok": false, "error": "local GPU is busy (idle mode)"}).to_string(),
                )
                .with_header(json_hdr)
                .with_status_code(503),
            );
            return;
        }
        let v: serde_json::Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                let _ = req.respond(
                    tiny_http::Response::from_string(
                        json!({"ok": false, "error": format!("bad request: {e}")}).to_string(),
                    )
                    .with_header(json_hdr)
                    .with_status_code(400),
                );
                return;
            }
        };
        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let model = v
            .get("model")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let dataset = v
            .get("dataset")
            .map(|d| {
                d.as_str()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| d.to_string())
            })
            .unwrap_or_else(|| "[]".to_string());
        let lora_r = v.get("lora_r").and_then(|x| x.as_u64()).unwrap_or(16) as u32;
        let epochs = v.get("epochs").and_then(|x| x.as_u64()).unwrap_or(2) as u32;
        if id == 0 || model.is_empty() {
            let _ = req.respond(
                tiny_http::Response::from_string(
                    json!({"ok": false, "error": "missing id or model"}).to_string(),
                )
                .with_header(json_hdr)
                .with_status_code(400),
            );
            return;
        }
        let job = gpn_agent::llm::LlmJob::new_finetune(&model, &dataset, lora_r, epochs);
        if let Err(e) = LlmStore::new().put(id, job.clone()) {
            let _ = req.respond(
                tiny_http::Response::from_string(
                    json!({"ok": false, "error": format!("cannot record job: {e}")}).to_string(),
                )
                .with_header(json_hdr)
                .with_status_code(500),
            );
            return;
        }
        println!("[job {id}] local-first fine-tune accepted — model={model} lora_r={lora_r} epochs={epochs} (unbilled)");
        std::thread::spawn(move || local_train(id, job));
        let _ = req.respond(
            tiny_http::Response::from_string(json!({"ok": true, "id": id}).to_string())
                .with_header(json_hdr)
                .with_status_code(202),
        );
        return;
    }
    if req.method() == &tiny_http::Method::Get {
        if let Some(rest) = path.strip_prefix("/local/job/") {
            if let Ok(id) = rest.parse::<u64>() {
                match LlmStore::new().get(id) {
                    Some(j) if j.kind == "finetune" => {
                        let body = json!({
                            "ok": true,
                            "id": id,
                            "status": j.status,
                            "result_hash": j.result_hash,
                            "artifact_path": j.artifact_path,
                            "artifact_media_type": j.artifact_media_type,
                            "error": j.error,
                        });
                        let _ = req.respond(
                            tiny_http::Response::from_string(body.to_string())
                                .with_header(json_hdr),
                        );
                    }
                    _ => {
                        let _ = req.respond(
                            tiny_http::Response::from_string(
                                json!({"ok": false, "error": "unknown local fine-tune id"})
                                    .to_string(),
                            )
                            .with_header(json_hdr)
                            .with_status_code(404),
                        );
                    }
                }
                return;
            }
        }
    }
    let _ = req.respond(
        tiny_http::Response::from_string(json!({"ok": false, "error": "not found"}).to_string())
            .with_header(json_hdr)
            .with_status_code(404),
    );
}

/// Run the fine-tune helper for one local-first job and record the outcome in
/// the shared off-chain store — the channel path's training half without any
/// chain settlement.
fn local_train(id: u64, job: gpn_agent::llm::LlmJob) {
    let store = LlmStore::new();
    let _ = store.set_status(id, "running");
    let dataset = job.dataset.clone().unwrap_or_default();
    let out_dir = gpn_agent::utils::temp_dir()
        .join(format!("gpn_artifacts/job_{id}_ft"))
        .to_string_lossy()
        .to_string();
    let _ = std::fs::remove_dir_all(&out_dir);
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        let _ = store.set_error(id, &format!("cannot create output dir: {e}"));
        return;
    }
    let req_json = json!({
        "model": job.model,
        "dataset": serde_json::from_str::<serde_json::Value>(&dataset).unwrap_or(json!([])),
        "output": out_dir,
        "lora_r": job.lora_r.unwrap_or(16),
        "epochs": job.epochs.unwrap_or(2),
    });
    let req_file = gpn_agent::utils::temp_path(&format!("gpn_ft_local_req_{id}.json"));
    if let Err(e) = std::fs::write(
        &req_file,
        serde_json::to_string(&req_json).unwrap_or_default(),
    ) {
        let _ = store.set_error(id, &format!("cannot write helper request: {e}"));
        return;
    }
    let script = ft_script();
    let outcome = std::process::Command::new("python3")
        .arg(&script)
        .arg(&req_file)
        .output();
    let _ = std::fs::remove_file(&req_file);
    match outcome {
        Ok(child) => {
            let stdout = String::from_utf8_lossy(&child.stdout);
            let stderr = String::from_utf8_lossy(&child.stderr);
            match helper_verdict(&stdout, child.status.success(), &stderr) {
                Ok(v) if v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false) => {
                    let artifact = v["artifact"].as_str().unwrap_or("").to_string();
                    let media = v["media_type"]
                        .as_str()
                        .unwrap_or("application/zip")
                        .to_string();
                    let hash = v["sha256"].as_str().unwrap_or("").to_string();
                    let loss = v["loss"].as_f64().unwrap_or(0.0);
                    let _ = store.complete_artifact(id, &artifact, &media, &hash);
                    println!("[job {id}] local fine-tune done — adapter {artifact} loss={loss:.3} hash {hash:.16}…");
                    spawn_servemodel(id, &job.model, &out_dir);
                }
                Ok(v) => {
                    let err = v["error"].as_str().unwrap_or("unknown finetune error");
                    eprintln!("[job {id}] local fine-tune reported an error: {err}");
                    let _ = store.set_error(id, err);
                }
                Err(msg) => {
                    eprintln!("[job {id}] local fine-tune could not run: {msg}");
                    let _ = store.set_error(id, &msg);
                }
            }
        }
        Err(e) => {
            let msg = format!("spawn python3: {e}");
            eprintln!("[job {id}] local fine-tune could not run: {msg}");
            let _ = store.set_error(id, &msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_helper_error_is_terminal_on_the_first_attempt() {
        assert!(should_fail_now(FtFailure::Reported, 1, MAX_FT_ATTEMPTS));
        assert!(should_fail_now(FtFailure::Reported, 99, MAX_FT_ATTEMPTS));
    }

    #[test]
    fn a_helper_that_could_not_run_is_bounded_then_terminal() {
        assert!(!should_fail_now(FtFailure::Raw, 1, MAX_FT_ATTEMPTS));
        assert!(!should_fail_now(FtFailure::Raw, 2, MAX_FT_ATTEMPTS));
        assert!(should_fail_now(FtFailure::Raw, 3, MAX_FT_ATTEMPTS));
        // A zero budget must not make every job single-shot.
        assert!(!should_fail_now(FtFailure::Raw, 0, 0));
        assert!(should_fail_now(FtFailure::Raw, 1, 0));
    }

    #[test]
    fn a_retry_keeps_its_count_and_only_a_terminal_failure_clears_it() {
        // The counter is the only thing that makes the retry bounded: if a
        // retry path cleared it, attempt would read 1/3 forever (observed
        // live on job #6532 before this was fixed).
        clear_attempts(9001);
        let mut seen = Vec::new();
        for _ in 0..MAX_FT_ATTEMPTS {
            let n = bump_attempt(9001);
            seen.push(n);
            if should_fail_now(FtFailure::Raw, n, MAX_FT_ATTEMPTS) {
                clear_attempts(9001);
            }
        }
        assert_eq!(seen, vec![1, 2, 3]);
        assert_eq!(bump_attempt(9001), 1, "a terminal failure frees the slot");
        clear_attempts(9001);
    }

    #[test]
    fn a_trained_adapter_is_resumed_instead_of_retrained() {
        // The resume predicate is the whole fix for #95(a): only a job whose
        // adapter is recorded, hashed and still on disk may skip training.
        let hash = "ab".repeat(32);
        let artifact = "/tmp/gpn_artifacts/job_1_ft/adapter.zip";
        assert!(resumable_settlement("done", &hash, artifact, true));
        // Not trained yet / still training / failed: never resume.
        for status in ["queued", "running", "error", ""] {
            assert!(
                !resumable_settlement(status, &hash, artifact, true),
                "{status}"
            );
        }
        // A recorded adapter that the disk no longer holds cannot be settled.
        assert!(!resumable_settlement("done", &hash, artifact, false));
        assert!(!resumable_settlement("done", &hash, "", true));
        // A malformed / truncated digest is not a result hash.
        assert!(!resumable_settlement("done", "", artifact, true));
        assert!(!resumable_settlement("done", "zz", artifact, true));
        assert!(!resumable_settlement(
            "done",
            &"ab".repeat(31),
            artifact,
            true
        ));
    }

    #[test]
    fn the_settlement_budget_is_separate_from_the_training_budget() {
        // A resume must not eat the training retries: #95's whole point is that
        // a settlement failure leaves the trained adapter reusable.
        clear_attempts(9002);
        clear_settle_attempts(9002);
        assert_eq!(bump_settle_attempt(9002), 1);
        assert_eq!(bump_settle_attempt(9002), 2);
        assert_eq!(bump_attempt(9002), 1, "training budget is untouched");
        // Compile-time assertion: the bound is a constant, so clippy's
        // `assertions_on_constants` asks for a const block. Same invariant,
        // enforced at build time instead of on every test run.
        const { assert!(MAX_SETTLE_ATTEMPTS >= 1, "the budget must be bounded") };
        clear_settle_attempts(9002);
        assert_eq!(bump_settle_attempt(9002), 1, "a successful settle frees it");
        clear_attempts(9002);
        clear_settle_attempts(9002);
    }

    #[test]
    fn the_verdict_is_the_last_json_line_even_after_trainer_progress_noise() {
        let stdout = concat!(
            "{'loss': 2.1, 'epoch': 0.5}\n",
            "{'loss': 2.0, 'epoch': 1.0}\n",
            "{\"ok\": false, \"error\": \"dataset has no completions\"}\n"
        );
        let v = helper_verdict(stdout, false, "").expect("a verdict was printed");
        assert_eq!(v["ok"], serde_json::json!(false));
        assert_eq!(v["error"], serde_json::json!("dataset has no completions"));
    }

    #[test]
    fn a_run_with_no_verdict_reports_the_tails_and_is_not_a_failure_verdict() {
        let v = helper_verdict(
            "starting…\ntraceback (most recent call last)\n",
            false,
            "CUDA OOM",
        );
        let msg = v.expect_err("no verdict must be an error, not ok:false");
        assert!(msg.contains("no verdict"), "{msg}");
        assert!(msg.contains("traceback"), "{msg}");
        assert!(msg.contains("CUDA OOM"), "{msg}");
    }

    #[test]
    fn a_parsed_json_line_without_an_ok_field_is_no_verdict() {
        assert!(helper_verdict("{\"loss\": 1.9}\n", true, "").is_err());
        assert!(helper_verdict("", true, "").is_err());
    }

    #[test]
    fn attempt_counters_advance_and_clear() {
        clear_attempts(4242);
        assert_eq!(bump_attempt(4242), 1);
        assert_eq!(bump_attempt(4242), 2);
        clear_attempts(4242);
        assert_eq!(bump_attempt(4242), 1);
        clear_attempts(4242);
    }
}
