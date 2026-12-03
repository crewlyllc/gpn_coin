/// GPU monitoring module
/// Interfaces with nvidia-smi or rocm-smi to get GPU telemetry
use serde::{Deserialize, Serialize};
use std::process::Command;

pub mod ethash_miner;
pub mod matmul;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GPUInfo {
    pub model_name: String,
    pub driver_version: String,
    pub vram_total_bytes: u64,
    pub vram_used_mb: u64,
    pub temperature_celsius: f32,
    pub gpu_utilization_percent: u8,
    pub current_hashrate_mhs: f64,
    pub compute_capability: String,
    pub cuda_version: Option<String>,
    pub gpu_count: u8,
    /// Driver-reported hardware identity of the primary card (`GPU-…` from
    /// `nvidia-smi --query-gpu=uuid`, or the ROCm unique id). **Never
    /// serialized**: the raw UUID must not leave this machine (it is not in
    /// logs, status endpoints or the chain). Only the derived fingerprint
    /// ([`gpu_fingerprint`]) is ever submitted.
    #[serde(default, skip)]
    pub gpu_uuid: Option<String>,
}

#[derive(Clone)]
pub struct GPUMonitor;

impl GPUMonitor {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self)
    }

    pub fn get_gpu_info(&self) -> Result<GPUInfo, Box<dyn std::error::Error>> {
        // Try nvidia-smi first, fall back to ROCm (AMD).
        if let Ok(info) = Self::query_nvidia_smi() {
            return Ok(info);
        }
        if let Ok(info) = Self::query_rocm_smi() {
            return Ok(info);
        }
        // Last resort: the OS display-adapter list. This is the only path that
        // can see an Intel iGPU (queue #293): the modal stranger laptop has
        // working OpenCL but no nvidia-smi/rocm-smi, so the two probes above
        // fail and enrolment used to refuse a machine that can serve jobs.
        // `gpu_info_from_adapters` returns None for an adapter list with no
        // recognisable GPU, so this cannot invent hardware.
        if let Some(info) = Self::query_display_adapters() {
            return Ok(info);
        }

        // **No fabrication.** This used to return a plausible-looking device
        // ("Unknown GPU", 8 GB VRAM, compute capability 8.0) when both probes
        // failed. On box 4 that invented a GPU on a machine that had none, and
        // any attestation built on it would have been a lie about hardware.
        // A failed read is an error, never a default (owner rule: Unknown, not
        // a plausible number).
        Err("no compute GPU detected: nvidia-smi and rocm-smi both unavailable, and the display-adapter list names no usable GPU".into())
    }

    /// Fold the OS display-adapter list into a `GPUInfo` (see
    /// [`gpu_info_from_adapters`]).
    fn query_display_adapters() -> Option<GPUInfo> {
        #[cfg(windows)]
        let rows = win_adapter_records();
        #[cfg(not(windows))]
        let rows = unix_adapter_records();
        gpu_info_from_adapters(&rows)
    }

    fn query_nvidia_smi() -> Result<GPUInfo, Box<dyn std::error::Error>> {
        let output = Command::new("nvidia-smi")
            .args(["--query-gpu=name,driver_version,memory.total,memory.used,temperature.gpu,utilization.gpu,compute_cap",
                   "--format=csv,noheader,nounits"])
            .output()?;

        if !output.status.success() {
            // Row 351: a failed read is a named condition, not just "no GPU".
            let blob = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let module = nvidia_module_version();
            record_condition(Some(
                nvml_condition_from_output(&blob, module.as_deref())
                    .unwrap_or_else(|| generic_failure(&blob)),
            ));
            return Err("nvidia-smi failed or not found".into());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout.lines().next().ok_or("No GPU data")?;
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();

        Ok(GPUInfo {
            model_name: parts.first().unwrap_or(&"Unknown").to_string(),
            driver_version: parts.get(1).unwrap_or(&"unknown").to_string(),
            vram_total_bytes: parse_mem(parts.get(2).unwrap_or(&"0")) * 1024 * 1024,
            vram_used_mb: parse_mem(parts.get(3).unwrap_or(&"0")),
            temperature_celsius: parts.get(4).unwrap_or(&"50").parse()?,
            gpu_utilization_percent: parts.get(5).unwrap_or(&"0").parse()?,
            current_hashrate_mhs: 0.0,
            compute_capability: parts.get(6).unwrap_or(&"8.0").to_string(),
            cuda_version: Self::get_cuda_version(),
            gpu_count: stdout.lines().count() as u8,
            gpu_uuid: None,
        })
    }

    fn get_cuda_version() -> Option<String> {
        if let Ok(output) = Command::new("nvidia-smi").arg("--version").output() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            stdout
                .lines()
                .find(|l| l.contains("CUDA Version"))
                .map(|l| l.split(':').next_back().unwrap_or("").trim().to_string())
        } else {
            None
        }
    }

    /// AMD telemetry via `rocm-smi` (the ROCm/OpenCL vendor CLI). Model +
    /// total VRAM are authoritative; the instantaneous metrics (temp/util) are
    /// left at 0 when unavailable rather than invented.
    fn query_rocm_smi() -> Result<GPUInfo, Box<dyn std::error::Error>> {
        let name_out = Command::new("rocm-smi").arg("--showproductname").output()?;
        if !name_out.status.success() {
            return Err("rocm-smi failed or not found".into());
        }
        let name = parse_rocm_smi_name(&String::from_utf8_lossy(&name_out.stdout))
            .ok_or("rocm-smi: no AMD GPU product name")?;
        let vram_mb = Command::new("rocm-smi")
            .args(["--showmeminfo", "vram"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_rocm_smi_vram_mb(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(0);
        Ok(GPUInfo {
            model_name: name,
            driver_version: Self::get_rocm_version().unwrap_or_else(|| "rocm".to_string()),
            vram_total_bytes: vram_mb * 1024 * 1024,
            vram_used_mb: 0,
            temperature_celsius: 0.0,
            gpu_utilization_percent: 0,
            current_hashrate_mhs: 0.0,
            compute_capability: String::new(),
            cuda_version: None,
            gpu_count: 1,
            gpu_uuid: None,
        })
    }

    /// ROCm driver version via `rocm-smi --showdriverversion`, if present.
    fn get_rocm_version() -> Option<String> {
        let o = Command::new("rocm-smi")
            .arg("--showdriverversion")
            .output()
            .ok()?;
        if !o.status.success() {
            return None;
        }
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find(|l| l.to_ascii_lowercase().contains("driver version"))
            .and_then(last_colon_value)
    }

    /// Compute a GPU challenge for attestation (placeholder)
    pub async fn compute_challenge(
        &self,
        challenge: &[u8; 32],
    ) -> Result<[u8; 32], Box<dyn std::error::Error>> {
        // In production: run actual GPU computation (matrix multiply, etc.)
        // For development: use SHA-256 as placeholder
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(challenge);
        let result = hasher.finalize();
        Ok(result.into())
    }
}

/// Measure real FP32 compute throughput (GFLOPS) with a short dense-GEMM
/// benchmark on the given OpenCL device. This is the number submitted on-chain
/// as the **attestable compute metric** (`AttestationRecord::compute_gflops`),
/// tying the AI-compute leg to the marketplace's `min_gflops` requirement.
///
/// What this number is, and is not — see [`crate::compute_unit`] for the
/// canonical definition (queue items #87 and #97):
/// * It is real FP32 GFLOP/s but **not FP32 peak**: the shipped 16x16 tile is
///   shared-memory bound, so it reaches ~5–7 % of a discrete card's peak.
///   Measured on this host (24-CU RTX 4060, 15.1 TFLOPS peak): 822–912 GFLOPS
///   across power states, best-of-N idle. Register-blocked variants measured
///   200–430, i.e. worse; see the kernel header. An integrated GPU lands at
///   ~50–110, so the metric separates device classes, which is what routing
///   needs.
/// * It is only comparable when the device is right, the GPU is not contended
///   and the sample is not a cold first launch. All three are handled here:
///   device order from [`matmul::enumerate_gpus`] (discrete cards first, so
///   index 0 is the card that also mines and serves), one warm-up run, best of
///   five, and the miner's yield flag held for the duration.
/// * Before those fixes a Windows box attested **188 GFLOPS for a 16 GB RTX
///   5070 Ti** (iGPU-class) while this host's chain carried **30 000 GFLOPS for
///   a 15.1 TFLOPS card** (2x its own hardware peak — an artefact of the
///   pre-2026-10 units bug). Either kind of record makes `min_gflops` routing
///   meaningless, and neither could be replaced: `attest_measurement_useful`
///   only ever accepted an upward move. Both are now treated as unverified by
///   the AP and replaced by an idle measurement (`GPN_ATTEST_FORCE=1` for a
///   wrong-but-plausible record).
///
/// What the operator should **do** about a GPU probe failure (row 258).
///
/// The raw errors name a mechanism, not an action: `DLOPEN_RUNTIME_LOAD_FAILED`,
/// `no OpenCL platforms` and `no OpenCL GPU device found` are three different
/// situations that a stranger (broken driver / VM with no GPU passthrough /
/// unsupported card) cannot tell apart, and none of them says what to try next.
/// Measured 2026-11-24 on a clean Hyper-V guest: the whole onboarding outcome
/// was `GFLOPS benchmark: open GPU matmul: no OpenCL platforms:
/// DLOPEN_RUNTIME_LOAD_FAILED` — truthful, useless.
///
/// This maps each class we have actually observed to one sentence an operator
/// can act on, and falls back to the diagnostic command for anything unknown.
pub fn gpu_error_advice(err: &str) -> &'static str {
    let e = err.to_ascii_lowercase();
    if e.contains("dlopen_runtime_load_failed") || e.contains("no opencl platforms") {
        "this machine has no usable OpenCL runtime: install or repair the vendor GPU driver \
         (NVIDIA/AMD/Intel) and reboot, or, if this is a virtual machine, give it GPU \
         passthrough — a guest without a real GPU cannot register as a provider"
    } else if e.contains("no opencl gpu device found") || e.contains("no gpu device") {
        "OpenCL is installed but reports no GPU device: check that the card is enabled in the \
         BIOS/driver and is not reserved by another process (a headless server with an iGPU-only \
         device may still pass — run `gpn_node --diagnose` to see what was enumerated)"
    } else if e.contains("permission") || e.contains("access denied") {
        "the GPU is present but this account cannot open it: add the user to the `video`/`render` \
         group on Linux, or run once as an administrator on Windows so the driver ACLs are applied"
    } else {
        "run `gpn_node --diagnose` — it prints the GPU enumeration, the fingerprint and the chain \
         state this failure came from; if the card is present and the driver healthy, report the \
         diagnose output with this line"
    }
}

/// The error text plus the operator action, in one string.
pub fn gpu_error_with_advice(err: &str) -> String {
    format!("{err}\n  what to do: {}", gpu_error_advice(err))
}

pub fn measure_gflops(device_index: usize) -> Result<u64, String> {
    // Ask the co-located miner to stand down for the measurement (best-effort:
    // a contended reading is still a reading, and must not fail the call).
    // NOTE: `attest_idle` (item #93) does NOT use this path — it takes the lock
    // itself, verifies the device is idle, and calls
    // [`measure_gflops_samples_locked`], precisely because a contended reading
    // must never be submitted as an attestation.
    let _yield =
        crate::gpu_yield::GpuYieldGuard::acquire_with_timeout(std::time::Duration::from_secs(10))
            .ok();
    let mut mm =
        matmul::GpuMatmul::new(device_index, 1024).map_err(|e| format!("open GPU matmul: {e}"))?;
    let best_flops = mm
        .run_bench(5)
        .map_err(|e| format!("GEMM benchmark: {e}"))?;
    let gflops = (best_flops / 1_000_000_000.0).round() as u64;
    // Name the device the number belongs to: an attestation that cannot be
    // matched to a card is not verifiable (the #87 confusion in one line).
    log::info!(
        "GPU benchmark: {gflops} GFLOPS (FP32 GEMM, best of 5) on device {device_index}: {}",
        mm.device_name()
    );
    Ok(gflops)
}

/// Same GEMM benchmark as [`measure_gflops`], but returns **every** run
/// separately instead of the single best one, and takes no lock: the caller
/// already owns the GPU (`attest_idle::RealProbe` does, and holds the miner's
/// yield flag while measuring). Taking the lock again here would deadlock
/// against the caller's own `flock` for the whole 10 s acquisition timeout.
///
/// Returns GFLOPS per run (rounded), zeros preserved so the caller can see a
/// run that produced nothing.
pub fn measure_gflops_samples_locked(device_index: usize, runs: usize) -> Result<Vec<u64>, String> {
    let mut mm =
        matmul::GpuMatmul::new(device_index, 1024).map_err(|e| format!("open GPU matmul: {e}"))?;
    let samples = mm
        .run_samples(runs.max(1))
        .map_err(|e| format!("GEMM benchmark: {e}"))?;
    let gflops: Vec<u64> = samples
        .iter()
        .map(|f| (f / 1_000_000_000.0).round().max(0.0) as u64)
        .collect();
    log::info!(
        "GPU benchmark samples: {gflops:?} GFLOPS (FP32 GEMM, {} run(s)) on device {device_index}: {}",
        runs.max(1),
        mm.device_name()
    );
    Ok(gflops)
}

/// Legacy GPU-info digest: `sha256(serde_json(GPUInfo))` = model + VRAM +
/// driver/telemetry fields.
///
/// This is NOT a hardware identity: two identical cards produce the same
/// digest, and one card can produce several digests (driver/telemetry churn).
/// It is kept only as the **weak fallback** fingerprint when no hardware UUID
/// can be read (see [`gpu_fingerprint`]).
///
/// Note: `GPUInfo::gpu_uuid` is `#[serde(skip)]`, so the serialized form — and
/// therefore this digest — is byte-identical to the pre-UUID version.
pub fn hash_gpu_info(info: &GPUInfo) -> [u8; 32] {
    let serialized = serde_json::to_vec(info).unwrap_or_default();
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(&serialized);
    hasher.finalize().into()
}

// ── Hardware identity → on-chain fingerprint ────────────────────────────────
//
// One physical GPU must map to one provider account (`GpuOwner` on chain). The
// model+VRAM hash cannot do that: two 4090s are indistinguishable (false
// collision) and one 4090 hashes differently after a driver update (false
// split). The driver's persistent GPU UUID is the hardware identity.
//
// The fingerprint is `sha256(DOMAIN || uuid || genesis_hash)`:
// * the genesis hash binds it to one chain, so the same card on two chains is
//   unlinkable (and cannot copy an attestation across networks);
// * the domain tag separates this use of SHA-256 from every other digest;
// * the raw UUID never leaves the machine — only this digest is submitted.
//
// If no UUID is available we fall back to the legacy digest and mark the
// fingerprint **weak** (callers log it; it still works on testnet).

/// Domain separator for the GPU identity fingerprint (v1).
pub const GPU_ID_DOMAIN: &[u8] = b"GPN-GPU-ID-V1";

/// Where a hardware identity came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuIdSource {
    /// `nvidia-smi --query-gpu=uuid`.
    NvidiaSmi,
    /// `rocm-smi --showuniqueid`.
    RocmSmi,
    /// No UUID: the legacy model+VRAM digest is used (weak).
    None,
}

/// An attestation fingerprint plus how strong it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuFingerprint {
    /// Value submitted on-chain as `gpu_info_hash`.
    pub hash: [u8; 32],
    /// True when `hash` is the legacy model+VRAM digest (no UUID available):
    /// identical cards collide and a driver change can move it.
    pub weak: bool,
    pub source: GpuIdSource,
}

/// Normalise a driver-reported GPU UUID, rejecting placeholders.
///
/// Trims whitespace/quotes and lowercases (NVIDIA reports lowercase already;
/// lowercasing makes the digest stable if a driver ever changes case).
/// `N/A`, `[N/A]`, `unknown`, empty and the all-zero id are *not* identities.
pub fn normalize_gpu_uuid(raw: &str) -> Option<String> {
    let v = raw.trim().trim_matches('"').trim();
    if v.is_empty() {
        return None;
    }
    let lower = v.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "n/a" | "[n/a]" | "na" | "unknown" | "none" | "null" | "0"
    ) {
        return None;
    }
    // An all-zero UUID is what some virtualised drivers return.
    if let Some(hex) = lower.strip_prefix("0x") {
        if !hex.is_empty() && hex.chars().all(|c| c == '0') {
            return None;
        }
    }
    Some(lower)
}

/// Parse `nvidia-smi --query-gpu=uuid --format=csv,noheader` output.
/// One UUID per GPU, first valid one wins (`N/A` rows are skipped).
///
/// ```text
/// GPU-18f2b349-8dcf-c788-fdd7-655e082874de
/// ```
pub fn parse_nvidia_smi_uuid(out: &str) -> Option<String> {
    for line in out.lines() {
        // Rows may be `GPU-…` or (older drivers) `0` for the board serial.
        if let Some(u) = normalize_gpu_uuid(line) {
            // A bare PCI index (`0`, `1`), a log line or a `command not
            // found` message is not an identity — require NVIDIA's UUID form
            // (`GPU-…`; MIG devices report `MIG-…`).
            if u.starts_with("gpu-") || u.starts_with("mig-") {
                return Some(u);
            }
        }
    }
    None
}

/// Parse `rocm-smi --showuniqueid --csv` output (classic line or CSV/JSON).
///
/// ```text
/// device,Unique ID
/// card0,0x9a1b2c3d4e5f6071
/// ```
/// or the classic form `GPU[0] : Unique ID: 0x9a1b2c3d4e5f6071`.
pub fn parse_rocm_smi_uuid(out: &str) -> Option<String> {
    let mut csv_mode = false;
    for line in out.lines() {
        let l = line.to_ascii_lowercase();
        if l.contains("unique id") {
            if line.contains(':') {
                // Classic / JSON form: the value follows the marker.
                if let Some(v) = value_after_marker(line, "unique id") {
                    if let Some(u) = normalize_gpu_uuid(&v) {
                        return Some(u);
                    }
                }
            } else {
                // Header row of the CSV form — values are on following lines.
                csv_mode = true;
            }
            continue;
        }
        if csv_mode {
            // `card0,0x…` (or `0x…` alone).
            if let Some(cell) = line.split(',').next_back() {
                if let Some(u) = normalize_gpu_uuid(cell) {
                    if u.len() >= 8 {
                        return Some(u);
                    }
                }
            }
        }
    }
    None
}

/// Run a vendor CLI, returning its stdout only on success.
fn cli_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Candidate program names for a vendor CLI. On Windows the tool is normally
/// on `PATH`, but a service account can have a stripped `PATH`; NVIDIA also
/// installs into `C:\Windows\System32` on some driver packages.
fn cli_candidates(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        vec![
            name.to_string(),
            format!(r"C:\Windows\System32\{name}.exe"),
            format!(r"C:\Program Files\NVIDIA Corporation\NVSMI\{name}.exe"),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

fn run_first_available(name: &str, args: &[&str]) -> Option<String> {
    for prog in cli_candidates(name) {
        if let Some(s) = cli_stdout(&prog, args) {
            return Some(s);
        }
    }
    None
}

/// Best-effort hardware identity of the **primary** (index 0) GPU.
///
/// Order: `nvidia-smi` → `rocm-smi`. Returns `(uuid, source)`; `(None, None)`
/// when neither tool yields a UUID (missing tool, no GPU, virtualised driver).
pub fn collect_gpu_identity() -> (Option<String>, GpuIdSource) {
    if let Some(out) =
        run_first_available("nvidia-smi", &["--query-gpu=uuid", "--format=csv,noheader"])
    {
        if let Some(u) = parse_nvidia_smi_uuid(&out) {
            return (Some(u), GpuIdSource::NvidiaSmi);
        }
    }
    if let Some(out) = run_first_available("rocm-smi", &["--showuniqueid", "--csv"]) {
        if let Some(u) = parse_rocm_smi_uuid(&out) {
            return (Some(u), GpuIdSource::RocmSmi);
        }
    }
    (None, GpuIdSource::None)
}

/// The genesis hash used to bind fingerprints to a chain.
///
/// Override with `GPN_GENESIS_HASH` (32-byte hex, `0x` optional); otherwise the
/// canonical network registry (`network.json`, or `GPN_NETWORK_REGISTRY`).
pub fn canonical_genesis_bytes() -> Option<[u8; 32]> {
    if let Ok(s) = std::env::var("GPN_GENESIS_HASH") {
        if let Some(b) = parse_hex_32(&s) {
            return Some(b);
        }
    }
    let r = crate::network_registry::load_registry();
    if r.genesis_is_placeholder() {
        return None;
    }
    parse_hex_32(&r.genesis_hash)
}

/// Decode a 32-byte hex string (`0x` optional).
fn parse_hex_32(s: &str) -> Option<[u8; 32]> {
    let s = s.trim().trim_start_matches("0x");
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// `sha256(DOMAIN || uuid || genesis_hash)` — the strong fingerprint.
pub fn fingerprint_from_uuid(uuid: &str, genesis_hash: &[u8; 32]) -> Option<[u8; 32]> {
    let uuid = normalize_gpu_uuid(uuid)?;
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(GPU_ID_DOMAIN);
    h.update(uuid.as_bytes());
    h.update(genesis_hash);
    Some(h.finalize().into())
}

/// Compute the on-chain fingerprint from an already-collected identity.
///
/// `strong = sha256(DOMAIN || uuid || genesis_hash)`;
/// when `info.gpu_uuid` is `None`/invalid, falls back to [`hash_gpu_info`] and
/// marks the result weak. `source` is unknown here (the UUID may have come from
/// any driver); use [`resolve_fingerprint`] to also classify the source.
pub fn gpu_fingerprint(info: &GPUInfo, genesis_hash: &[u8; 32]) -> GpuFingerprint {
    match info
        .gpu_uuid
        .as_deref()
        .and_then(|u| fingerprint_from_uuid(u, genesis_hash))
    {
        Some(hash) => GpuFingerprint {
            hash,
            weak: false,
            source: GpuIdSource::None,
        },
        None => GpuFingerprint {
            hash: hash_gpu_info(info),
            weak: true,
            source: GpuIdSource::None,
        },
    }
}

/// Compute the fingerprint, probing the vendor CLIs when `info.gpu_uuid` was
/// not populated (e.g. `GPUInfo` came from deserialized telemetry).
pub fn resolve_fingerprint(info: &GPUInfo, genesis_hash: &[u8; 32]) -> GpuFingerprint {
    if let Some(uuid) = info.gpu_uuid.as_deref().and_then(normalize_gpu_uuid) {
        return match fingerprint_from_uuid(&uuid, genesis_hash) {
            Some(hash) => GpuFingerprint {
                hash,
                weak: false,
                source: GpuIdSource::None,
            },
            None => GpuFingerprint {
                hash: hash_gpu_info(info),
                weak: true,
                source: GpuIdSource::None,
            },
        };
    }
    let (uuid, source) = collect_gpu_identity();
    match uuid.and_then(|u| fingerprint_from_uuid(&u, genesis_hash)) {
        Some(hash) => GpuFingerprint {
            hash,
            weak: false,
            source,
        },
        None => GpuFingerprint {
            hash: hash_gpu_info(info),
            weak: true,
            source: GpuIdSource::None,
        },
    }
}

fn parse_mem(s: &str) -> u64 {
    s.replace("MiB", "")
        .replace("MiB/s", "")
        .trim()
        .parse()
        .unwrap_or(0)
}

// ── Minimum GPU capability gate (queue item 19) ─────────────────────────────
//
// GPN must be served by a *real* (discrete) GPU. A CPU/APU **integrated** GPU
// may only earn if it clears an objective FP32-TFLOPS floor. The authoritative
// compute metric is the *measured* GFLOPS attested on-chain; the figures here
// are an advisory best-effort hint for the heartbeat / routing gate:
//   gpu_class ∈ { "discrete", "integrated", "unknown" }
//   tflops    = estimated FP32 TFLOP/s (0.0 = unknown)
//
// `classify_gpu_name` / `estimate_tflops` are pure (unit-tested); the OS probes
// just feed them a model string (`nvidia-smi` / `lspci` on Linux,
// `Win32_VideoController` on Windows).

/// Classify a GPU model name as `"discrete"`, `"integrated"` or `"unknown"`.
///
/// Heuristic on vendor + model substring. Discrete: NVIDIA GeForce/Quadro/Tesla
/// (RTX/GTX), AMD Radeon RX/Pro/Instinct, Intel Arc. Integrated: Intel
/// UHD/HD/Iris graphics, AMD Radeon *Graphics* / Vega* APUs. Anything else
/// (incl. virtual/softwarerenders) stays `unknown` and must clear the TFLOPS
/// floor to be eligible.
pub fn classify_gpu_name(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.is_empty() {
        return "unknown";
    }
    // Integrated first (some APU names also contain "radeon").
    if n.contains("intel") && (n.contains("uhd") || n.contains("hd graphics") || n.contains("iris"))
    {
        return "integrated";
    }
    if n.contains("radeon")
        && (n.contains("graphics")
            || n.contains("vega")
            || n.contains("660m")
            || n.contains("680m")
            || n.contains("780m")
            || n.contains("760m"))
    {
        return "integrated";
    }
    if n.contains("apple")
        && (n.contains("m1") || n.contains("m2") || n.contains("m3") || n.contains("m4"))
    {
        return "integrated";
    }
    if n.contains("tegra") || n.contains("mali") || n.contains("adreno") {
        return "integrated";
    }
    // Discrete.
    if n.contains("geforce")
        || n.contains("rtx")
        || n.contains("gtx")
        || n.contains("quadro")
        || n.contains("tesla")
        || n.contains(" radeon rx")
        || n.contains("radeon pro")
        || n.contains("instinct")
        || n.contains("arc a")
        || n.contains("arc b")
        || n.contains("data center gpu")
        || n.contains("nvidia a")
        || n.contains("nvidia h")
        || n.contains("nvidia l")
        || n.contains("nvidia t4")
        || n.contains("nvidia v100")
        || n.contains("nvidia p100")
    {
        return "discrete";
    }
    "unknown"
}

/// Rough datasheet **FP32** TFLOP/s for a GPU model name (0.0 = unknown).
///
/// Deliberately coarse — it exists only so the heartbeat/scheduler can reject
/// obvious integrated parts; the on-chain, challenge-backed `compute_gflops`
/// remains the authoritative figure. Matched by longest substring first.
pub fn estimate_tflops(name: &str) -> f64 {
    let n = name.to_ascii_lowercase();
    // (substring, FP32 TFLOP/s) — longest/most-specific first so e.g. "5090"
    // isn't shadowed by "50".
    const TABLE: &[(&str, f64)] = &[
        // NVIDIA RTX 50-series
        ("5090", 105.0),
        ("5080", 56.0),
        ("5070 ti", 44.0),
        ("5070", 30.0),
        ("5060", 18.0),
        // NVIDIA RTX 40-series
        ("4090", 82.6),
        ("4080", 48.7),
        ("4070 ti", 40.0),
        ("4070", 29.1),
        ("4060 ti", 22.0),
        ("4060", 15.1),
        // NVIDIA RTX 30-series
        ("3090", 35.6),
        ("3080 ti", 34.1),
        ("3080", 29.8),
        ("3070 ti", 21.7),
        ("3070", 20.3),
        ("3060 ti", 16.2),
        ("3060", 12.7),
        // NVIDIA RTX 20-series / GTX 16
        ("2080 ti", 13.4),
        ("2080", 10.1),
        ("2070", 7.5),
        ("2060", 6.5),
        ("1660 ti", 5.4),
        ("1660", 5.0),
        ("1650", 2.9),
        // Data-center NVIDIA
        ("h100", 67.0),
        ("a100", 19.5),
        ("l40", 90.0),
        ("v100", 15.7),
        ("t4", 8.1),
        ("p100", 9.3),
        ("a10", 31.2),
        // AMD Radeon RX 7000-series (RDNA3) — specific SKU before the bare
        // family number so e.g. "7900 XTX" (61) isn't shadowed by "7900".
        ("7900 xtx", 61.0),
        ("7900 xt", 52.0),
        ("7900", 52.0),
        ("7800 xt", 37.0),
        ("7800", 37.0),
        ("7700 xt", 35.0),
        ("7700", 35.0),
        ("7600 xt", 22.0),
        ("7600", 21.7),
        // AMD Radeon RX 6000-series (RDNA2)
        ("6950 xt", 23.0),
        ("6950", 23.0),
        ("6900 xt", 23.0),
        ("6900", 23.0),
        ("6800 xt", 20.7),
        ("6800", 20.7),
        ("6700 xt", 13.2),
        ("6700", 13.2),
        ("6650 xt", 11.4),
        ("6600 xt", 10.6),
        ("6600", 8.9),
        // AMD Radeon RX 5000-series (RDNA1)
        ("5700 xt", 9.8),
        ("5700", 7.9),
        ("5600 xt", 7.2),
        ("5600", 6.4),
        // AMD Vega (discrete) + Radeon Pro / Instinct (workstation dGPU)
        ("vega 64", 12.6),
        ("vega 56", 10.5),
        ("radeon pro", 20.0),
        ("instinct mi250", 45.3),
        ("instinct mi210", 22.6),
        ("instinct mi100", 23.1),
        ("instinct", 23.0),
        // Intel Arc (discrete)
        ("arc a770", 19.2),
        ("arc a750", 17.2),
        ("arc a380", 3.9),
        // Integrated (APU) reference figures — never clear a ~3 TFLOPS floor.
        ("iris xe", 2.0),
        ("iris", 1.8),
        ("uhd", 0.5),
        ("hd graphics", 0.4),
        ("vega 11", 1.8),
        ("vega 10", 1.7),
        ("vega 8", 1.6),
        ("vega 7", 1.5),
        ("radeon 890m", 4.3),
        ("radeon 880m", 4.0),
        ("radeon 780m", 4.3),
        ("radeon 760m", 3.4),
        ("radeon 680m", 3.4),
        ("radeon 660m", 1.7),
        ("radeon graphics", 1.8),
        ("780m", 4.3),
        ("680m", 3.4),
    ];
    for (key, val) in TABLE {
        if n.contains(key) {
            return *val;
        }
    }
    0.0
}

/// Best-effort `(gpu_class, tflops)` probe for the local box.
///
/// Linux: `nvidia-smi` (a discrete NVIDIA ⇒ class `discrete`), else an `lspci`
/// VGA/3D scan classified by model name. Windows: `Win32_VideoController` via
/// PowerShell/CIM. Unknown hardware returns `("unknown", 0.0)` — the caller
/// decides whether that is acceptable (the routing gate fails closed on it when
/// a floor is set; the attestation path requires a measured floor anyway).
pub fn detect_gpu_capability() -> (String, f64) {
    #[cfg(windows)]
    {
        win_detect()
    }
    #[cfg(not(windows))]
    {
        unix_detect()
    }
}

#[cfg(not(windows))]
fn unix_detect() -> (String, f64) {
    // 1. A working `nvidia-smi` means a discrete NVIDIA card is present.
    if let Ok(o) = Command::new("nvidia-smi")
        .args(["--query-gpu=name", "--format=csv,noheader"])
        .output()
    {
        if o.status.success() {
            if let Some(line) = String::from_utf8_lossy(&o.stdout).lines().next() {
                let n = line.trim();
                if !n.is_empty() {
                    return ("discrete".to_string(), estimate_tflops(n));
                }
            }
        }
    }
    // 2. AMD: `rocm-smi` (installed with the ROCm/OpenCL runtime) reports the
    //    product name directly — the authoritative AMD model string.
    if let Some(name) = rocm_smi_name() {
        return (classify_gpu_name(&name).to_string(), estimate_tflops(&name));
    }
    // 3. Fall back to an `lspci` display-controller scan (covers AMD + Intel
    //    integrated APUs even when neither vendor CLI is installed).
    if let Ok(o) = Command::new("lspci").output() {
        if o.status.success() {
            let s = String::from_utf8_lossy(&o.stdout);
            return scan_display_lines(s.lines());
        }
    }
    ("unknown".to_string(), 0.0)
}

#[cfg(not(windows))]
fn rocm_smi_name() -> Option<String> {
    let o = Command::new("rocm-smi")
        .args(["--showproductname"])
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    parse_rocm_smi_name(&String::from_utf8_lossy(&o.stdout))
}

/// Extract the value that immediately follows `marker` on a line. Handles the
/// classic `… : Card series: <value>` form and the JSON `"Card series": "<value>"`
/// form (value ends at the next `,` or quote), skipping an optional `:` and
/// interleaved `(B)`-style tokens.
fn value_after_marker(line: &str, marker: &str) -> Option<String> {
    let idx = line.to_ascii_lowercase().find(marker)? + marker.len();
    let rest = &line[idx..];
    // The value starts after the next ':' (classic and JSON both use one).
    let after = match rest.find(':') {
        Some(c) => &rest[c + 1..],
        None => rest,
    };
    let after = after.trim_start();
    let val = if let Some(s) = after.strip_prefix('"') {
        s.split('"').next().unwrap_or("")
    } else {
        after.split([',', '"']).next().unwrap_or("")
    };
    let v = val.trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// Parse `rocm-smi --showproductname` output into a GPU model string.
///
/// Handles both the classic line format
/// `GPU[0] : Card series: Navi 31 [Radeon RX 7900 XTX]`
/// and the newer `--json` form `"Card series": "Navi 31 [Radeon RX 7900 XTX]"`.
/// Prefers *Card series* (human name) over *Card model* (a raw PCI id).
pub fn parse_rocm_smi_name(out: &str) -> Option<String> {
    let mut model: Option<String> = None;
    for line in out.lines() {
        if line.to_ascii_lowercase().contains("card series") {
            if let Some(v) = value_after_marker(line, "card series") {
                return Some(v);
            }
        } else if line.to_ascii_lowercase().contains("card model") && model.is_none() {
            model = value_after_marker(line, "card model");
        }
    }
    model
}

/// Parse `rocm-smi --showmeminfo vram` output into total VRAM MiB.
///
/// Classic: `GPU[0] : VRAM Total Memory (B): 25753026560`; newer JSON:
/// `"VRAM Total Memory (B)": 25753026560`. (`VRAM Total Used Memory` is ignored.)
pub fn parse_rocm_smi_vram_mb(out: &str) -> Option<u64> {
    for line in out.lines() {
        if line.to_ascii_lowercase().contains("vram total memory") {
            if let Some(v) = value_after_marker(line, "vram total memory") {
                let bytes: u64 = v.trim().trim_end_matches(',').parse().ok()?;
                return Some(bytes / (1024 * 1024));
            }
        }
    }
    None
}

/// Split one CSV line into fields, honouring double-quoted fields (so a
/// `DriverDesc` containing a comma stays one cell) and `""` escapes.
fn split_csv_fields(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            '"' => in_quotes = true,
            ',' if !in_quotes => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Parse a byte/second count that may be written as a plain integer or, for a
/// few Windows drivers, in float/exponent form (`8.589934592E+09`). Returns
/// `None` for `N/A`, empty, non-numeric or non-positive values.
fn parse_size_number(s: &str) -> Option<u64> {
    let s = s.trim().trim_matches('"').trim();
    if s.is_empty() || s.eq_ignore_ascii_case("n/a") || s.eq_ignore_ascii_case("null") {
        return None;
    }
    if let Ok(v) = s.parse::<u64>() {
        return (v > 0).then_some(v);
    }
    let f: f64 = s.parse().ok()?;
    if !f.is_finite() || f <= 0.0 {
        return None;
    }
    let v = f as u64;
    (v > 0).then_some(v)
}

/// Parse `wmic path win32_VideoController get name,AdapterRAM /format:csv`
/// output (or the equivalent `Get-CimInstance … | ConvertTo-Csv` form) into
/// `(name, vram_mb)` pairs. Header-order agnostic (CSV columns are located by
/// name). **Caveat:** Windows exposes `AdapterRAM` as a **uint32**, so it
/// saturates at 4,294,967,295 bytes = **4095 MiB**: a 12 GB or 24 GB card
/// reports ~4 GB here. This is a *last-resort* source only — prefer
/// `nvidia-smi`/`rocm-smi` ([`parse_nvidia_smi_vram_mb`]) or the registry
/// `HardwareInformation.qwMemorySize` ([`parse_registry_qwmemorysize_mb`]).
pub fn parse_wmic_videocontroller(out: &str) -> Vec<(String, u64)> {
    let mut rows: Vec<(String, u64)> = Vec::new();
    let mut name_idx: Option<usize> = None;
    let mut ram_idx: Option<usize> = None;
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cells = split_csv_fields(line);
        if name_idx.is_none() {
            // Header row: locate the columns by name.
            for (i, c) in cells.iter().enumerate() {
                let cl = c.to_ascii_lowercase();
                if cl == "name" {
                    name_idx = Some(i);
                } else if cl.contains("adapterram") {
                    ram_idx = Some(i);
                }
            }
            if name_idx.is_some() {
                continue;
            }
        }
        let (Some(ni), Some(ri)) = (name_idx, ram_idx) else {
            continue;
        };
        let Some(name) = cells.get(ni) else { continue };
        if name.is_empty() {
            continue;
        }
        let ram_bytes: u64 = cells
            .get(ri)
            .and_then(|s| parse_size_number(s))
            .unwrap_or(0);
        rows.push((name.clone(), ram_bytes / (1024 * 1024)));
    }
    rows
}

/// Largest plausible single-GPU VRAM, in MiB (1 TiB). Anything above this is a
/// wrapped/garbage registry value, not a real card.
const VRAM_SANITY_MAX_MB: u64 = 1024 * 1024;

/// Parse `nvidia-smi --query-gpu=memory.total --format=csv,noheader,nounits`
/// (or the ROCm `rocm-smi --showmeminfo vram` view, via
/// [`parse_rocm_smi_vram_mb`]) into the **largest** GPU's total VRAM in MiB.
/// The value is a true 64-bit figure — no 4 GiB cap. `N/A`, empty and
/// non-numeric lines (a driver that cannot report) are skipped.
pub fn parse_nvidia_smi_vram_mb(out: &str) -> Option<u64> {
    let mut best: Option<u64> = None;
    for line in out.lines() {
        // One row per GPU; take the biggest (a box may mix sizes).
        let Some(mb) = parse_size_number(line) else {
            continue;
        };
        if mb > VRAM_SANITY_MAX_MB {
            continue;
        }
        best = Some(best.map_or(mb, |b: u64| b.max(mb)));
    }
    best
}

/// Parse the PowerShell CSV for the display-class registry key
/// `…\Control\Class\{4d36e968-…}\0*` with columns
/// `DriverDesc, HardwareInformation.qwMemorySize` into the largest **discrete**
/// adapter's VRAM in MiB.
///
/// `qwMemorySize` is a **REG_QWORD** (64-bit), so unlike `AdapterRAM` it reports
/// 12 GiB / 24 GiB / 48 GiB cards correctly. Rows whose `DriverDesc`
/// classifies as integrated (APU/iGPU share system RAM and report a bogus small
/// value) are dropped, as are zero, `N/A` and implausible (>1 TiB) values.
pub fn parse_registry_qwmemorysize_mb(out: &str) -> Option<u64> {
    let mut desc_idx: Option<usize> = None;
    let mut size_idx: Option<usize> = None;
    let mut best: Option<u64> = None;
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cells = split_csv_fields(line);
        if size_idx.is_none() {
            for (i, c) in cells.iter().enumerate() {
                let cl = c.to_ascii_lowercase();
                if cl == "driverdesc" {
                    desc_idx = Some(i);
                } else if cl.contains("qwmemorysize") {
                    size_idx = Some(i);
                }
            }
            if size_idx.is_some() {
                continue; // header consumed
            }
        }
        let Some(si) = size_idx else { continue };
        let Some(bytes) = cells.get(si).and_then(|s| parse_size_number(s)) else {
            continue;
        };
        let mb = bytes / (1024 * 1024);
        if mb == 0 || mb > VRAM_SANITY_MAX_MB {
            continue;
        }
        // Ignore iGPUs: they report a BIOS-reserved slice, not real VRAM.
        if let Some(di) = desc_idx {
            if let Some(desc) = cells.get(di) {
                if classify_gpu_name(desc) == "integrated" {
                    continue;
                }
            }
        }
        best = Some(best.map_or(mb, |b: u64| b.max(mb)));
    }
    best
}

/// Row 351: the prefix every named GPU condition carries.
pub const GPU_UNREADABLE_PREFIX: &str = "gpu: unreadable";

/// Row 351: a named reason the card could not be read, replacing a bare
/// `vram: unknown` / `null`.
///
/// `null` on its own is indistinguishable from "not measured yet", so a box
/// whose driver and kernel module disagree looked healthy-but-unmeasured while
/// every tool on it was blind, and `gflops` kept serving a cached attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuCondition {
    /// The measured fact, e.g. `driver 580.196 vs module 580.178.04`.
    pub detail: String,
    /// What the operator can do about it, imperative.
    pub fix: String,
}

impl GpuCondition {
    /// The single sentence published on `/status`, `/providers` and
    /// `--diagnose`.
    pub fn sentence(&self) -> String {
        format!("{GPU_UNREADABLE_PREFIX} — {}, {}", self.detail, self.fix)
    }
}

/// The first version-like token (`<digits>.<digits>[.<digits>]`) within the
/// ~80 characters after `phrase`.
///
/// Not simply the token immediately after the phrase: `/proc/driver/nvidia/version`
/// reads `… Kernel Module for x86_64  580.196.07  Release Build  …`, and dmesg
/// wraps the sentence across lines, so a fixed offset finds nothing.
fn version_after(hay: &str, phrase: &str) -> Option<String> {
    let lower = hay.to_ascii_lowercase();
    let at = lower.find(&phrase.to_ascii_lowercase())? + phrase.len();
    let window = &hay[at..at + hay[at..].len().min(120)];
    let bytes = window.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut dots = 0;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            let tok = window[start..i].trim_end_matches('.');
            // A bare integer (a year, a count) is not a driver version.
            if dots >= 1 && !tok.is_empty() {
                return Some(tok.to_string());
            }
            continue;
        }
        i += 1;
    }
    None
}

/// The loaded NVIDIA kernel module's version, from `/proc/driver/nvidia/version`
/// (e.g. `NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.178.04  …`).
///
/// `nvidia-smi`'s terse `Driver/library version mismatch` line names no
/// versions, so this is the only local source for the module half.
pub fn nvidia_module_version() -> Option<String> {
    let text = std::fs::read_to_string("/proc/driver/nvidia/version").ok()?;
    version_after(&text, "Kernel Module")
}

/// Recognise a failed `nvidia-smi`/NVML probe from its own output and name it.
///
/// `text` is whatever the tool printed (stdout and stderr joined);
/// `module_version` is the loaded kernel module's version when known, used to
/// fill in the terse `Driver/library version mismatch` form. Returns `None`
/// when the text is not a recognisable NVML failure (the caller then reports a
/// generic condition rather than silently publishing `null` again).
pub fn nvml_condition_from_output(
    text: &str,
    module_version: Option<&str>,
) -> Option<GpuCondition> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("api mismatch") {
        let client = version_after(text, "the client has the version");
        let module = version_after(text, "this kernel module has the version")
            .or_else(|| module_version.map(str::to_string));
        let detail = match (client, module) {
            (Some(c), Some(m)) => format!("driver {c} vs module {m}"),
            (Some(c), None) => format!(
                "the userland driver is {c} and the loaded kernel module is a different build"
            ),
            (None, Some(m)) => {
                format!("the loaded module is {m} and the userland driver is a different build")
            }
            (None, None) => {
                "the userland driver and the loaded kernel module are different builds".to_string()
            }
        };
        return Some(GpuCondition {
            detail,
            fix: "reboot, or reload the module (`modprobe -r nvidia && modprobe nvidia`)"
                .to_string(),
        });
    }
    if lower.contains("driver/library version mismatch")
        || lower.contains("driver/library mismatch")
    {
        let detail = match version_after(text, "kernel module")
            .or_else(|| module_version.map(str::to_string))
        {
            Some(m) => format!(
                "the loaded kernel module is {m} and the userland NVML library is a different build"
            ),
            None => "the NVML userland library and the loaded kernel module are different builds"
                .to_string(),
        };
        return Some(GpuCondition {
            detail,
            fix: "reboot (or reload the nvidia kernel module) so both halves match".to_string(),
        });
    }
    if lower.contains("couldn't communicate with the nvidia driver")
        || lower.contains("could not communicate with the nvidia driver")
    {
        return Some(GpuCondition {
            detail: "nvidia-smi cannot talk to the NVIDIA driver (the kernel module is not loaded)"
                .to_string(),
            fix: "load it (`modprobe nvidia`) or reboot; if it persists the card is bound to another driver (nouveau)"
                .to_string(),
        });
    }
    if lower.contains("no devices were found") {
        return Some(GpuCondition {
            detail: "the NVIDIA driver is loaded but reports no GPU".to_string(),
            fix: "check `lspci -nn | grep -i -E 'vga|3d'` — the card may be unseated or bound to another driver"
                .to_string(),
        });
    }
    None
}

/// A failed probe whose message is not one of the known shapes: still named,
/// so the operator gets the tool's own first line instead of a bare dash.
fn generic_failure(text: &str) -> GpuCondition {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("nvidia-smi failed with no output");
    GpuCondition {
        detail: format!("nvidia-smi failed: {line}"),
        fix: "run `nvidia-smi` as the node's user to see the full error".to_string(),
    }
}

fn condition_slot() -> &'static std::sync::Mutex<Option<GpuCondition>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Option<GpuCondition>>> =
        std::sync::OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

/// The named GPU condition the most recent [`detect_vram`] observed in this
/// process (`None` when the card was readable, or no vendor tool exists).
pub fn last_condition() -> Option<GpuCondition> {
    condition_slot().lock().ok().and_then(|g| g.clone())
}

/// The kernel log's own account of a driver/module mismatch, when it is
/// readable (`dmesg` needs `kernel.dmesg_restrict=0` or CAP_SYSLOG).
///
/// `nvidia-smi`'s terse line names no versions; the kernel's `NVRM: API
/// mismatch: the client has the version X, but this kernel module has the
/// version Y` names both, which is the sentence the row asks for.
fn kernel_mismatch_text() -> Option<String> {
    let o = Command::new("dmesg").output().ok()?;
    if !o.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&o.stdout);
    let lower = text.to_ascii_lowercase();
    let at = lower
        .rfind("api mismatch")
        .or_else(|| lower.rfind("mismatch"))?;
    let start = at.saturating_sub(200);
    let end = (at + 400).min(text.len());
    Some(text[start..end].to_string())
}

/// Run the NVIDIA probe and separate "the tool is absent" (not a fault) from
/// "the tool exists and cannot read the card" (a named condition, row 351).
fn probe_nvidia_smi() -> (Option<u64>, Option<GpuCondition>) {
    let out = Command::new("nvidia-smi")
        .args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"])
        .output();
    match out {
        Err(_) => (None, None),
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).to_string();
            if o.status.success() {
                return (parse_nvidia_smi_vram_mb(&stdout), None);
            }
            let blob = format!("{stdout}\n{stderr}");
            let module = nvidia_module_version();
            let mut cond = nvml_condition_from_output(&blob, module.as_deref())
                .unwrap_or_else(|| generic_failure(&blob));
            // The terse form names no versions; the kernel log usually names
            // both halves, which is what makes the sentence actionable.
            if cond.detail.contains("different build") {
                if let Some(kmsg) = kernel_mismatch_text() {
                    if let Some(better) = nvml_condition_from_output(&kmsg, module.as_deref())
                        .filter(|c| !c.detail.contains("different build"))
                    {
                        cond = better;
                    }
                }
            }
            (None, Some(cond))
        }
    }
}

/// Where a Windows VRAM figure came from. Ordered by trustworthiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VramSource {
    /// `nvidia-smi --query-gpu=memory.total` — true 64-bit value.
    NvidiaSmi,
    /// `rocm-smi --showmeminfo vram` — true 64-bit value.
    RocmSmi,
    /// Registry `HardwareInformation.qwMemorySize` — 64-bit, per adapter.
    Registry,
    /// `Win32_VideoController.AdapterRAM` — **uint32, caps at 4095 MiB**.
    AdapterRam,
    /// Nothing usable was found.
    None,
}

/// Result of a VRAM probe: the figure plus where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VramProbe {
    pub total_mb: u64,
    pub source: VramSource,
}

/// Message emitted when only the 32-bit `AdapterRAM` field was usable.
pub const ADAPTERRAM_CAP_WARNING: &str = "[gpu] VRAM from AdapterRAM (32-bit, capped at 4095 MiB) — value may understate the real total; models larger than 4 GB may be wrongly excluded";

/// Message emitted when nothing at all could be detected.
pub const VRAM_ZERO_WARNING: &str = "[gpu] VRAM detection returned 0 MiB (no nvidia-smi, rocm-smi, registry qwMemorySize or AdapterRAM value) — VRAM is NOT advertised and the VRAM model gate is disabled, so oversized models will not be blocked";

impl VramProbe {
    pub fn unknown() -> Self {
        Self {
            total_mb: 0,
            source: VramSource::None,
        }
    }

    /// True when the figure came from the capped 32-bit field.
    pub fn is_capped(&self) -> bool {
        self.total_mb > 0 && self.source == VramSource::AdapterRam
    }

    /// Emit the operator-facing warning for a degraded probe (capped or zero).
    /// Deduped per process so a heartbeat loop does not spam the log.
    pub fn warn_if_degraded(&self) {
        use std::sync::Once;
        static CAPPED: Once = Once::new();
        static ZERO: Once = Once::new();
        static CONDITION: Once = Once::new();
        if let Some(c) = last_condition() {
            // A named condition is more useful than the generic zero warning.
            CONDITION.call_once(|| log::warn!("[gpu] {}", c.sentence()));
            return;
        }
        if self.is_capped() {
            CAPPED.call_once(|| log::warn!("{}", ADAPTERRAM_CAP_WARNING));
        } else if self.total_mb == 0 {
            ZERO.call_once(|| log::warn!("{}", VRAM_ZERO_WARNING));
        }
    }
}

/// Windows detection order, first success wins: `nvidia-smi` → `rocm-smi` →
/// registry `qwMemorySize` → `AdapterRAM`. Each input is the *already
/// validated* (`> 0`) figure from that source for the **largest** adapter.
///
/// Split out as a pure function so the ordering is unit-testable on Linux CI,
/// where the `cfg(windows)` probes cannot run.
pub fn choose_windows_vram(
    nvidia_smi_mb: Option<u64>,
    rocm_smi_mb: Option<u64>,
    registry_mb: Option<u64>,
    adapterram_mb: Option<u64>,
) -> VramProbe {
    let pick = |mb: Option<u64>, source: VramSource| {
        mb.filter(|v| *v > 0)
            .map(|total_mb| VramProbe { total_mb, source })
    };
    pick(nvidia_smi_mb, VramSource::NvidiaSmi)
        .or_else(|| pick(rocm_smi_mb, VramSource::RocmSmi))
        .or_else(|| pick(registry_mb, VramSource::Registry))
        .or_else(|| pick(adapterram_mb, VramSource::AdapterRam))
        .unwrap_or_else(VramProbe::unknown)
}

/// PowerShell: per-adapter 64-bit VRAM from the display driver class key.
#[cfg(windows)]
const PS_QW_MEMORY_SIZE: &str = "Get-ItemProperty -Path 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}\\0*' -ErrorAction SilentlyContinue | Where-Object { $_.'HardwareInformation.qwMemorySize' -ne $null } | Select-Object DriverDesc, 'HardwareInformation.qwMemorySize' | ConvertTo-Csv -NoTypeInformation";

/// PowerShell: adapter names only (`AdapterRAM` deliberately not requested —
/// classification never needs it, and the field is 32-bit capped).
/// One display adapter as the OS lists it. `vram_mib` is 0 when the platform
/// does not report it (Intel iGPUs share system RAM; AdapterRAM is absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterRecord {
    pub name: String,
    pub vram_mib: u64,
    pub driver_version: String,
}

/// Fold enumerated display adapters into a `GPUInfo`.
///
/// Preferred adapter: discrete beats integrated; within a class the first one
/// wins. Returns `None` when no adapter classifies as a known GPU — that is the
/// anti-fabrication rule: "Microsoft Basic Display Adapter" and friends are a
/// machine with no usable GPU, not a device we may name.
pub fn gpu_info_from_adapters(rows: &[AdapterRecord]) -> Option<GPUInfo> {
    let mut best: Option<&AdapterRecord> = None;
    let mut best_rank = 0u8; // 0 = unknown, 1 = integrated, 2 = discrete
    let mut usable: u8 = 0;
    for r in rows {
        let rank = match classify_gpu_name(&r.name) {
            "discrete" => 2,
            "integrated" => 1,
            _ => 0,
        };
        if rank == 0 || r.name.trim().is_empty() {
            continue;
        }
        usable = usable.saturating_add(1);
        if rank > best_rank {
            best_rank = rank;
            best = Some(r);
        }
    }
    let r = best?;
    Some(GPUInfo {
        model_name: r.name.clone(),
        driver_version: r.driver_version.clone(),
        vram_total_bytes: r.vram_mib.saturating_mul(1024 * 1024),
        vram_used_mb: 0,
        temperature_celsius: 0.0,
        gpu_utilization_percent: 0,
        current_hashrate_mhs: 0.0,
        // Not a vendor compute capability: says which probe produced this row.
        compute_capability: "adapter-probe".to_string(),
        cuda_version: None,
        gpu_count: usable.max(1),
        gpu_uuid: None,
    })
}

/// Parse `Name,DriverVersion,AdapterRAM` CSV in any column order (CIM or wmic).
pub fn parse_adapter_records(out: &str) -> Vec<AdapterRecord> {
    let mut rows = Vec::new();
    let mut name_idx: Option<usize> = None;
    let mut drv_idx: Option<usize> = None;
    let mut ram_idx: Option<usize> = None;
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cells = split_csv_fields(line);
        if name_idx.is_none() {
            for (i, c) in cells.iter().enumerate() {
                let cl = c.to_ascii_lowercase();
                if cl == "name" {
                    name_idx = Some(i);
                } else if cl.contains("adapterram") {
                    ram_idx = Some(i);
                } else if cl.contains("driverversion") {
                    drv_idx = Some(i);
                }
            }
            if name_idx.is_some() {
                continue;
            }
            continue; // a first line with no header is not a data row
        }
        let Some(name) = cells.get(name_idx.unwrap_or(0)) else {
            continue;
        };
        if name.trim().is_empty() || name.eq_ignore_ascii_case("name") {
            continue;
        }
        let vram_mib = ram_idx
            .and_then(|i| cells.get(i))
            .and_then(|s| parse_size_number(s))
            .map(|b| b / (1024 * 1024))
            .unwrap_or(0);
        let driver_version = drv_idx
            .and_then(|i| cells.get(i))
            .cloned()
            .unwrap_or_default();
        rows.push(AdapterRecord {
            name: name.clone(),
            vram_mib,
            driver_version,
        });
    }
    rows
}

#[cfg(windows)]
const PS_ADAPTER_NAMES: &str =
    "Get-CimInstance Win32_VideoController | Select-Object Name | ConvertTo-Csv -NoTypeInformation";

#[cfg(windows)]
fn run_powershell(script: &str) -> Option<String> {
    let o = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).to_string())
}

/// The value after the final `:` on a line, with surrounding quotes/commas
/// stripped (works for both the classic and the JSON `rocm-smi` forms).
fn last_colon_value(line: &str) -> Option<String> {
    let v = line
        .rsplit(':')
        .next()?
        .trim()
        .trim_matches('"')
        .trim_end_matches(',')
        .trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// Best-effort total VRAM (MiB) of the local GPU, vendor-agnostic, plus the
/// source it came from. Detection order (first success wins, largest GPU wins):
///
/// 1. `nvidia-smi --query-gpu=memory.total` — true 64-bit value.
/// 2. `rocm-smi --showmeminfo vram` — true 64-bit value (AMD).
/// 3. Windows only: registry `HardwareInformation.qwMemorySize` (REG_QWORD,
///    64-bit) per display adapter, iGPUs skipped.
/// 4. Windows only: `Win32_VideoController.AdapterRAM` — **uint32, caps at
///    4095 MiB**, used only as a last resort and always flagged as capped.
///
/// `total_mb == 0` means nothing could be detected (the heartbeat then treats
/// VRAM as "not advertised"). Degraded probes are logged, never silent.
pub fn detect_vram() -> VramProbe {
    #[cfg(not(windows))]
    let probe = {
        let (nv, cond) = probe_nvidia_smi();
        record_condition(cond);
        let amd = Command::new("rocm-smi")
            .args(["--showmeminfo", "vram"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_rocm_smi_vram_mb(&String::from_utf8_lossy(&o.stdout)));
        choose_windows_vram(nv, amd, None, None)
    };
    #[cfg(windows)]
    let probe = {
        let (nv, cond) = probe_nvidia_smi();
        record_condition(cond);
        let amd = Command::new("rocm-smi")
            .args(["--showmeminfo", "vram"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_rocm_smi_vram_mb(&String::from_utf8_lossy(&o.stdout)));
        // 64-bit per-adapter value; the only trustworthy Windows source when no
        // vendor CLI is installed.
        let reg =
            run_powershell(PS_QW_MEMORY_SIZE).and_then(|s| parse_registry_qwmemorysize_mb(&s));
        // Last resort: 32-bit, caps at 4095 MiB.
        let cached = run_powershell("Get-CimInstance Win32_VideoController | Select-Object Name,AdapterRAM | ConvertTo-Csv -NoTypeInformation")
            .and_then(|s| {
                parse_wmic_videocontroller(&s)
                    .into_iter()
                    .map(|(_, mb)| mb)
                    .filter(|mb| *mb > 0)
                    .max()
            });
        choose_windows_vram(nv, amd, reg, cached)
    };
    probe.warn_if_degraded();
    probe
}

/// Record the condition observed by a probe (latest wins), so `/status`,
/// `/providers` and `--diagnose` in this process can publish it.
pub fn record_condition(cond: Option<GpuCondition>) {
    if let Ok(mut g) = condition_slot().lock() {
        *g = cond;
    }
}

/// Best-effort total VRAM in MiB. See [`detect_vram`] for the detection order;
/// `0` means unknown (the heartbeat treats 0 as "not advertised").
pub fn detect_vram_mb() -> u64 {
    detect_vram().total_mb
}

/// Adapter names reported by Windows (`Win32_VideoController`), used only for
/// class/TFLOPS classification. Deliberately **does not** request `AdapterRAM`:
/// that field is 32-bit capped and must never be paired with a name as if it
/// were the card's real VRAM.
#[cfg(windows)]
fn win_adapter_names() -> Vec<String> {
    if let Some(s) = run_powershell(PS_ADAPTER_NAMES) {
        let rows: Vec<String> = parse_wmic_videocontroller(&s)
            .into_iter()
            .map(|(n, _)| n)
            .filter(|n| !n.is_empty())
            .collect();
        if !rows.is_empty() {
            return rows;
        }
        // CIM name-only CSV has no AdapterRAM column, so parse the plain CSV.
        let names: Vec<String> = s
            .lines()
            .skip(1)
            .filter_map(|l| split_csv_fields(l).into_iter().next())
            .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("name"))
            .collect();
        if !names.is_empty() {
            return names;
        }
    }
    // Fallback: the classic `wmic` CSV form (older Windows without CIM).
    let o = Command::new("wmic")
        .args([
            "path",
            "win32_VideoController",
            "get",
            "name",
            "/format:csv",
        ])
        .output();
    if let Ok(o) = o {
        if o.status.success() {
            let names: Vec<String> = String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| split_csv_fields(l).into_iter().last())
                .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("Name"))
                .collect();
            if !names.is_empty() {
                return names;
            }
        }
    }
    Vec::new()
}

#[cfg(windows)]
fn win_detect() -> (String, f64) {
    // `Win32_VideoController` lists every video adapter (dGPU + iGPU). Only the
    // names are needed here — the VRAM figure comes from `detect_vram()`, which
    // does not rely on the 32-bit-capped `AdapterRAM` field.
    let names = win_adapter_names();
    if !names.is_empty() {
        return scan_names(names.iter().map(|n| n.as_str()));
    }
    ("unknown".to_string(), 0.0)
}

#[cfg(windows)]
const PS_ADAPTER_RECORDS: &str = "Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,AdapterRAM | ConvertTo-Csv -NoTypeInformation";

#[cfg(windows)]
fn win_adapter_records() -> Vec<AdapterRecord> {
    if let Some(s) = run_powershell(PS_ADAPTER_RECORDS) {
        let rows = parse_adapter_records(&s);
        if !rows.is_empty() {
            return rows;
        }
    }
    // Older Windows without CIM: classic wmic CSV (Node,AdapterRAM,Name).
    if let Ok(o) = Command::new("wmic")
        .args([
            "path",
            "win32_VideoController",
            "get",
            "name,adapterram",
            "/format:csv",
        ])
        .output()
    {
        if o.status.success() {
            let rows = parse_adapter_records(&String::from_utf8_lossy(&o.stdout));
            if !rows.is_empty() {
                return rows;
            }
        }
    }
    Vec::new()
}

/// Non-Windows fallback: `lspci` display-controller lines (covers Intel iGPUs
/// and AMD APUs when neither vendor CLI is installed). No driver version or
/// VRAM is reported by lspci without elevated commands, so those stay empty.
#[cfg(not(windows))]
fn unix_adapter_records() -> Vec<AdapterRecord> {
    let Ok(o) = Command::new("lspci").output() else {
        return Vec::new();
    };
    if !o.status.success() {
        return Vec::new();
    }
    adapter_records_from_lspci(&String::from_utf8_lossy(&o.stdout))
}

/// Parse `lspci` output for display controllers (pure, so it is testable).
#[cfg(not(windows))]
pub fn adapter_records_from_lspci(s: &str) -> Vec<AdapterRecord> {
    let mut rows = Vec::new();
    for line in s.lines() {
        let l = line.to_ascii_lowercase();
        if !(l.contains("vga compatible controller")
            || l.contains("3d controller")
            || l.contains("display controller"))
        {
            continue;
        }
        let name = match line.split_once("controller:") {
            Some((_, rest)) => rest.trim(),
            None => continue,
        };
        // Drop the PCI id suffix (`… [8086:46a6]`) — it is not a model name.
        let name = match name.rsplit_once(" [") {
            Some((head, tail)) if tail.ends_with(']') => head.trim(),
            _ => name,
        };
        rows.push(AdapterRecord {
            name: name.to_string(),
            vram_mib: 0,
            driver_version: String::new(),
        });
    }
    rows
}

/// Classify raw `lspci` lines; keep the strongest (discrete beats integrated).
#[cfg(not(windows))]
fn scan_display_lines<'a>(lines: impl Iterator<Item = &'a str>) -> (String, f64) {
    let mut names: Vec<&str> = Vec::new();
    for line in lines {
        let l = line.to_ascii_lowercase();
        if l.contains("vga compatible controller")
            || l.contains("3d controller")
            || l.contains("display controller")
        {
            // `00:02.0 VGA compatible controller: Intel Corporation …`
            if let Some(name) = line.split_once(':').map(|x| x.1) {
                names.push(name.trim());
            }
        }
    }
    scan_names(names.into_iter())
}

/// Fold a set of GPU model names into a single `(class, tflops)`: a discrete
/// adapter anywhere wins (a box with both a dGPU and an iGPU is still usable),
/// and we take the max TFLOPS seen.
fn scan_names<'a>(names: impl Iterator<Item = &'a str>) -> (String, f64) {
    let mut class = "unknown";
    let mut tflops = 0.0f64;
    for name in names {
        match classify_gpu_name(name) {
            "discrete" => {
                class = "discrete";
                tflops = tflops.max(estimate_tflops(name));
            }
            "integrated" => {
                if class != "discrete" {
                    class = "integrated";
                    tflops = tflops.max(estimate_tflops(name));
                }
            }
            _ => {}
        }
    }
    (class.to_string(), tflops)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 351: the exact failure this host hit must become a named condition,
    /// not a null. `nvidia-smi` on openclawassist (2026-12-02) printed the
    /// terse form, while dmesg carried the two versions.
    #[test]
    fn a_nvml_mismatch_becomes_a_named_condition_not_a_null() {
        let terse = "Failed to initialize NVML: Driver/library version mismatch";
        let c = nvml_condition_from_output(terse, Some("580.178.04"))
            .expect("the mismatch line must be recognised");
        assert!(c.detail.contains("580.178.04"), "{}", c.detail);
        assert!(c.detail.contains("different build"));
        let s = c.sentence();
        assert!(s.starts_with("gpu: unreadable — "), "{s}");
        assert!(s.contains("reboot"), "{s}");

        // The kernel log form names both halves; those are preferred over the
        // separately-supplied module version.
        let dmesg = "NVRM: API mismatch: the client has the version 580.196, but\n\
                     this kernel module has the version 580.178.04.  Please reboot.";
        let c = nvml_condition_from_output(dmesg, None).unwrap();
        assert_eq!(c.detail, "driver 580.196 vs module 580.178.04");
        assert_eq!(
            c.sentence(),
            "gpu: unreadable — driver 580.196 vs module 580.178.04, reboot, or reload the module (`modprobe -r nvidia && modprobe nvidia`)"
        );
    }

    #[test]
    fn other_nvml_failures_are_named_and_a_clean_run_is_not() {
        let timeout = nvml_condition_from_output(
            "Unable to determine the device handle for GPU0000:01:00.0: Unknown Error",
            None,
        );
        assert!(timeout.is_none(), "an unknown message must not be invented");

        let not_loaded = nvml_condition_from_output(
            "NVIDIA-SMI has failed because it couldn't communicate with the NVIDIA driver.\n\
             Make sure that the latest NVIDIA driver is installed and running.",
            None,
        )
        .unwrap();
        assert!(
            not_loaded.detail.contains("not loaded"),
            "{}",
            not_loaded.detail
        );

        let none = nvml_condition_from_output("No devices were found", None).unwrap();
        assert!(none.detail.contains("no GPU"));

        // A successful query is not a condition.
        assert!(nvml_condition_from_output("8188", None).is_none());

        // Unrecognised failure text still gets a sentence with the tool's line.
        let g = generic_failure("Segmentation fault\n");
        assert!(
            g.sentence().contains("Segmentation fault"),
            "{}",
            g.sentence()
        );
    }

    #[test]
    fn classify_discrete_vs_integrated() {
        // Discrete.
        assert_eq!(classify_gpu_name("NVIDIA GeForce RTX 4060"), "discrete");
        assert_eq!(classify_gpu_name("NVIDIA GeForce RTX 5070 Ti"), "discrete");
        assert_eq!(classify_gpu_name("NVIDIA Quadro RTX 6000"), "discrete");
        assert_eq!(classify_gpu_name("AMD Radeon RX 7900 XTX"), "discrete");
        assert_eq!(classify_gpu_name("Intel Arc A770 Graphics"), "discrete");
        assert_eq!(classify_gpu_name("NVIDIA A100-SXM4-80GB"), "discrete");
        // Integrated (CPU/APU).
        assert_eq!(classify_gpu_name("Intel(R) UHD Graphics 630"), "integrated");
        assert_eq!(classify_gpu_name("Intel Iris Xe Graphics"), "integrated");
        assert_eq!(classify_gpu_name("AMD Radeon(TM) Graphics"), "integrated");
        assert_eq!(
            classify_gpu_name("AMD Radeon Vega 8 Graphics"),
            "integrated"
        );
        assert_eq!(classify_gpu_name("Apple M2 Pro"), "integrated");
        // Unknown / nonsense.
        assert_eq!(classify_gpu_name(""), "unknown");
        assert_eq!(
            classify_gpu_name("Microsoft Basic Display Adapter"),
            "unknown"
        );
    }

    #[test]
    fn tflops_estimates_are_ordered_and_igpus_stay_low() {
        // A 4090 out-rates a 4060; both are well above an iGPU.
        assert!(
            estimate_tflops("NVIDIA GeForce RTX 4090") > estimate_tflops("NVIDIA GeForce RTX 4060")
        );
        assert!(
            estimate_tflops("RTX 4060") >= 3.0,
            "discrete budget card clears a 3 TFLOPS floor"
        );
        // Integrated parts never clear the ~3 TFLOPS floor.
        for igpu in [
            "Intel(R) UHD Graphics 630",
            "Intel Iris Xe Graphics",
            "AMD Radeon(TM) Graphics",
        ] {
            assert!(
                estimate_tflops(igpu) < 3.0,
                "{igpu} must stay under the floor"
            );
        }
        assert_eq!(estimate_tflops("Some Unknown Adapter"), 0.0);
    }

    #[test]
    fn scan_names_prefers_discrete_when_both_present() {
        // A laptop with an iGPU + a dGPU must classify as discrete.
        let (class, tflops) = scan_names(
            [
                "Intel(R) Iris Xe Graphics",
                "NVIDIA GeForce RTX 4060 Laptop GPU",
            ]
            .into_iter(),
        );
        assert_eq!(class, "discrete");
        assert!(tflops >= 3.0);
        // Integrated-only box (no discrete present).
        let (class2, tflops2) = scan_names(["Intel(R) UHD Graphics 620"].into_iter());
        assert_eq!(class2, "integrated");
        assert!(tflops2 < 3.0);
    }

    #[test]
    fn test_hash_gpu_info() {
        let info = GPUInfo {
            model_name: "NVIDIA RTX 4090".into(),
            driver_version: "535.154.05".into(),
            vram_total_bytes: 24_000_000_000,
            vram_used_mb: 1024,
            temperature_celsius: 65.0,
            gpu_utilization_percent: 95,
            current_hashrate_mhs: 120.5,
            compute_capability: "8.9".into(),
            cuda_version: Some("12.2".into()),
            gpu_count: 1,
            gpu_uuid: None,
        };
        let hash = hash_gpu_info(&info);
        assert_eq!(hash.len(), 32);
    }

    // ── AMD support (queue item #27) ────────────────────────────────────────

    #[test]
    fn amd_name_maps_to_class_and_tflops() {
        // Discrete AMD dGPUs → "discrete" + datasheet FP32 TFLOPS.
        let discrete = [
            ("AMD Radeon RX 7900 XTX", 61.0),
            ("AMD Radeon RX 7900 XT", 52.0),
            ("AMD Radeon RX 7800 XT", 37.0),
            ("AMD Radeon RX 7700 XT", 35.0),
            ("AMD Radeon RX 7600", 21.7),
            ("AMD Radeon RX 6900 XT", 23.0),
            ("AMD Radeon RX 6800 XT", 20.7),
            ("AMD Radeon RX 6700 XT", 13.2),
            ("AMD Radeon RX 6600", 8.9),
            ("AMD Radeon Pro W6800", 20.7),
            ("AMD Instinct MI250X", 45.3),
        ];
        for (name, tf) in discrete {
            assert_eq!(classify_gpu_name(name), "discrete", "{name}");
            assert!(
                (estimate_tflops(name) - tf).abs() < 0.05,
                "{name} → {} (want {tf})",
                estimate_tflops(name)
            );
        }
        // Integrated AMD APUs → "integrated". Older/Basic APUs sit well under
        // the 3 TFLOPS floor; a modern RDNA3 iGPU (Radeon 780M ≈4.3) is still
        // low but can clear it — the gate is `discrete OR tflops≥floor`.
        let integrated = [
            "AMD Radeon(TM) Graphics",
            "AMD Radeon Vega 8 Graphics",
            "AMD Radeon Graphics (Ryzen 7000)",
            "AMD Radeon 780M",
            "AMD Radeon 680M",
        ];
        for name in integrated {
            assert_eq!(classify_gpu_name(name), "integrated", "{name}");
            assert!(
                estimate_tflops(name) < 5.0,
                "{name} is an iGPU (low TFLOPS)"
            );
        }
        for apu in ["AMD Radeon(TM) Graphics", "AMD Radeon Vega 8 Graphics"] {
            assert!(
                estimate_tflops(apu) < 3.0,
                "{apu} must stay under the floor"
            );
        }
        // an unknown AMD-ish string stays unknown (must clear the floor to earn).
        assert_eq!(classify_gpu_name("AMD Something"), "unknown");
    }

    #[test]
    fn amd_discrete_clears_floor_but_amdgpu_igpu_does_not() {
        // The min-GPU gate (#19) `discrete OR tflops≥floor`: an AMD dGPU is
        // admitted by the class flag alone; an AMD APU is excluded by both.
        let (class, tf) = scan_names(["AMD Radeon RX 7900 XTX"].into_iter());
        assert_eq!(class, "discrete");
        assert!(tf >= 3.0);
        let (class, tf) = scan_names(["AMD Radeon Graphics (Ryzen 7000)"].into_iter());
        assert_eq!(class, "integrated");
        assert!(tf < 3.0);
    }

    #[test]
    fn parse_rocm_smi_name_reads_card_series() {
        // Classic line format.
        let classic = "============================ ROCm System Management Interface ============================\n\
GPU[0]\t\t: Card series: \t\tNavi 31 [Radeon RX 7900 XTX]\n\
GPU[0]\t\t: Card model: \t\t0x744c\n\
GPU[0]\t\t: Card vendor: \t\tAdvanced Micro Devices, Inc. [AMD/ATI]\n";
        assert_eq!(
            parse_rocm_smi_name(classic).as_deref(),
            Some("Navi 31 [Radeon RX 7900 XTX]")
        );
        // Newer JSON form.
        let json =
            r#"{"card0": {"Card series": "Navi 32 [Radeon RX 7800 XT]", "Card model": "0x747e"}}"#;
        assert_eq!(
            parse_rocm_smi_name(json).as_deref(),
            Some("Navi 32 [Radeon RX 7800 XT]")
        );
        // Only a model id available.
        let model_only = "GPU[0]: Card model: 0x67df";
        assert_eq!(parse_rocm_smi_name(model_only).as_deref(), Some("0x67df"));
        assert_eq!(parse_rocm_smi_name("no gpu here"), None);
    }

    #[test]
    fn parse_rocm_smi_vram_reads_total_mib() {
        let classic = "GPU[0]\t\t: VRAM Total Memory (B): 25753026560\n\
GPU[0]\t\t: VRAM Total Used Memory (B): 12345678\n";
        // 25753026560 / 1048576 = 24560 MiB.
        assert_eq!(parse_rocm_smi_vram_mb(classic), Some(24560));
        let json = r#"{"card0": {"VRAM Total Memory (B)": "17163091968"}}"#;
        assert_eq!(parse_rocm_smi_vram_mb(json), Some(16368));
        assert_eq!(parse_rocm_smi_vram_mb("nothing"), None);
    }

    // ── Windows adapter-probe fallback (queue #293) ─────────────────────────

    #[test]
    fn adapter_probe_accepts_an_intel_only_machine() {
        // The modal stranger laptop: Intel iGPU, OpenCL works, no CUDA/ROCm.
        let rows = parse_adapter_records(
            "\"Name\",\"DriverVersion\",\"AdapterRAM\"\n\
             \"Intel(R) Iris(R) Xe Graphics\",\"31.0.101.4502\",\"1073741824\"\n\
             \"Microsoft Basic Render Driver\",\"10.0.22621.1\",\"\"\n",
        );
        assert_eq!(rows.len(), 2);
        let info = gpu_info_from_adapters(&rows).expect("an Intel iGPU must be usable");
        assert!(info.model_name.contains("Intel"), "{}", info.model_name);
        assert_eq!(info.driver_version, "31.0.101.4502");
        assert_eq!(info.vram_total_bytes, 1024 * 1024 * 1024);
        assert_eq!(info.compute_capability, "adapter-probe");
        assert!(info.gpu_uuid.is_none(), "no fabricated hardware identity");
    }

    #[test]
    fn adapter_probe_refuses_a_machine_with_no_real_gpu() {
        // Anti-fabrication: a software display driver is not a GPU.
        let rows = parse_adapter_records(
            "\"Name\",\"DriverVersion\",\"AdapterRAM\"\n\
             \"Microsoft Basic Display Adapter\",\"10.0.19041.1\",\"\"\n",
        );
        assert!(gpu_info_from_adapters(&rows).is_none());
        assert!(gpu_info_from_adapters(&[]).is_none());
    }

    #[test]
    fn adapter_probe_prefers_discrete_over_integrated() {
        let rows = vec![
            AdapterRecord {
                name: "Intel(R) UHD Graphics 630".into(),
                vram_mib: 128,
                driver_version: "27.20.100.9316".into(),
            },
            AdapterRecord {
                name: "NVIDIA GeForce RTX 4060".into(),
                vram_mib: 8192,
                driver_version: "551.23".into(),
            },
        ];
        let info = gpu_info_from_adapters(&rows).unwrap();
        assert_eq!(info.model_name, "NVIDIA GeForce RTX 4060");
        assert_eq!(info.gpu_count, 2);
    }

    #[test]
    #[cfg(not(windows))]
    fn lspci_adapter_records_parse_intel_igpu() {
        // Shape of a real `lspci` line; the PCI id suffix is stripped.
        let text = "\
00:02.0 VGA compatible controller: Intel Corporation Raptor Lake-P [Iris Xe Graphics] (rev 04)\n\
01:00.0 3D controller: NVIDIA Corporation AD106M [GeForce RTX 4070 Max-Q] (rev a1) [10de:2860]\n\
00:1f.0 ISA bridge: Intel Corporation Device 519d (rev 01)\n";
        let rows = adapter_records_from_lspci(text);
        assert_eq!(rows.len(), 2, "only display controllers: {rows:?}");
        assert!(rows[0].name.contains("Intel Corporation"));
        assert!(
            !rows[1].name.contains("[10de:2860]"),
            "pci id stripped: {}",
            rows[1].name
        );
        let info = gpu_info_from_adapters(&rows).expect("Intel iGPU via lspci");
        assert_eq!(info.compute_capability, "adapter-probe");
    }

    /// Live data path: the real `lspci` on this host folds into a usable
    /// `GPUInfo`. Skips silently on a box with no display controller (a
    /// headless CI container), so it never turns hardware absence into red.
    #[test]
    #[cfg(not(windows))]
    fn live_lspci_folds_into_a_gpu_info() {
        let Ok(o) = Command::new("lspci").output() else {
            return;
        };
        if !o.status.success() {
            return;
        }
        let rows = adapter_records_from_lspci(&String::from_utf8_lossy(&o.stdout));
        if rows.is_empty() {
            return; // no display controller on this host
        }
        let info = gpu_info_from_adapters(&rows).expect("a listed display adapter must fold");
        assert!(!info.model_name.is_empty());
        assert_eq!(info.compute_capability, "adapter-probe");
    }

    #[test]
    fn parse_wmic_videocontroller_reads_name_and_ram() {
        // wmic /format:csv (Node,AdapterRAM,Name — alphabetical).
        let csv = "Node,AdapterRAM,Name\n\
DESKTOP-ABC,4294967295,AMD Radeon RX 7900 XTX\n\
DESKTOP-ABC,2147483648,AMD Radeon(TM) Graphics\n";
        let v = parse_wmic_videocontroller(csv);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "AMD Radeon RX 7900 XTX");
        assert_eq!(v[0].1, 4095); // 4294967295 B ≈ 4095 MiB (32-bit cap)
        assert_eq!(v[1].0, "AMD Radeon(TM) Graphics");
        assert_eq!(v[1].1, 2048);
        // Get-CimInstance | ConvertTo-Csv order (Name,AdapterRAM).
        let cim = "\"Name\",\"AdapterRAM\"\n\"NVIDIA GeForce RTX 4060\",\"8589934592\"\n";
        let v = parse_wmic_videocontroller(cim);
        assert_eq!(v, vec![("NVIDIA GeForce RTX 4060".to_string(), 8192)]);
        // Empty / header-only input yields no rows.
        assert!(parse_wmic_videocontroller("Node,AdapterRAM,Name\n").is_empty());
    }

    // ── Windows VRAM detection order (4095 MiB AdapterRAM cap fix) ───────────

    #[test]
    fn nvidia_smi_vram_parses_true_values_above_4gb() {
        // The whole point: 32-bit-era 4095 is NOT a ceiling here.
        for (out, want) in [
            ("4096\n", 4096u64),
            ("8192\n", 8192),
            ("12288\n", 12288),
            ("24576\n", 24576),
            (" 24576 \r\n", 24576),
        ] {
            assert_eq!(parse_nvidia_smi_vram_mb(out), Some(want), "{out:?}");
        }
        // Multi-GPU: the largest card wins.
        assert_eq!(parse_nvidia_smi_vram_mb("8192\n24576\n"), Some(24576));
        assert_eq!(parse_nvidia_smi_vram_mb("24576\n8192\n"), Some(24576));
    }

    #[test]
    fn nvidia_smi_vram_ignores_garbage_and_zeros() {
        assert_eq!(parse_nvidia_smi_vram_mb(""), None);
        assert_eq!(parse_nvidia_smi_vram_mb("N/A\n"), None);
        assert_eq!(parse_nvidia_smi_vram_mb("[N/A]\n"), None);
        assert_eq!(parse_nvidia_smi_vram_mb("0\n"), None);
        assert_eq!(parse_nvidia_smi_vram_mb("unknown\n\n  \n"), None);
        // A mixed stream keeps only the usable rows.
        assert_eq!(parse_nvidia_smi_vram_mb("N/A\n12288\n"), Some(12288));
    }

    #[test]
    fn registry_qwmemorysize_handles_12gb_and_24gb() {
        // PowerShell `Select-Object DriverDesc,'HardwareInformation.qwMemorySize'`
        // piped through ConvertTo-Csv.
        let csv = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"NVIDIA GeForce RTX 3060\",\"12884901888\"\n\
\"Intel(R) UHD Graphics 630\",\"134217728\"\n";
        // 12884901888 B = 12288 MiB (12 GiB) — impossible via AdapterRAM.
        assert_eq!(parse_registry_qwmemorysize_mb(csv), Some(12288));

        let csv24 = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"NVIDIA GeForce RTX 4090\",\"25769803776\"\n";
        // 25769803776 B = 24576 MiB (24 GiB).
        assert_eq!(parse_registry_qwmemorysize_mb(csv24), Some(24576));
    }

    #[test]
    fn registry_qwmemorysize_skips_igpus_zeros_and_garbage() {
        // iGPU-only values must not be reported for the box.
        let igpu = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"Intel(R) Iris Xe Graphics\",\"1073741824\"\n\
\"AMD Radeon(TM) Graphics\",\"536870912\"\n";
        assert_eq!(parse_registry_qwmemorysize_mb(igpu), None);
        // dGPU + iGPU → the dGPU wins.
        let mixed = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"Intel(R) UHD Graphics 630\",\"134217728\"\n\
\"AMD Radeon RX 7800 XT\",\"17179869184\"\n";
        assert_eq!(parse_registry_qwmemorysize_mb(mixed), Some(16384));
        // Zero / N/A / empty / non-numeric rows are ignored.
        let junk = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"Microsoft Basic Display Adapter\",\"0\"\n\
\"NVIDIA GeForce RTX 4060\",\"N/A\"\n\
\"Some Adapter\",\"\"\n\
\"Other Adapter\",\"not-a-number\"\n";
        assert_eq!(parse_registry_qwmemorysize_mb(junk), None);
        // No header at all → nothing parsed (fail closed, no blind guess).
        assert_eq!(parse_registry_qwmemorysize_mb("garbage line"), None);
        // Comma inside DriverDesc must not shift the numeric column.
        let comma = "\"DriverDesc\",\"HardwareInformation.qwMemorySize\"\n\
\"NVIDIA GeForce RTX 4090, OEM\",\"25769803776\"\n";
        assert_eq!(parse_registry_qwmemorysize_mb(comma), Some(24576));
    }

    #[test]
    fn adapterram_is_flagged_capped_and_is_last_resort() {
        let csv = "\"Name\",\"AdapterRAM\"\n\"NVIDIA GeForce RTX 4090\",\"4294967295\"\n";
        let rows = parse_wmic_videocontroller(csv);
        let mb = rows.iter().map(|(_, m)| *m).max();
        let probe = choose_windows_vram(None, None, None, mb);
        assert_eq!(probe.total_mb, 4095);
        assert_eq!(probe.source, VramSource::AdapterRam);
        assert!(probe.is_capped(), "AdapterRAM-sourced VRAM must be flagged");
        // Sanity: the exact operator-facing line.
        assert_eq!(
            ADAPTERRAM_CAP_WARNING,
            "[gpu] VRAM from AdapterRAM (32-bit, capped at 4095 MiB) — value may understate the real total; models larger than 4 GB may be wrongly excluded"
        );
    }

    #[test]
    fn detection_order_prefers_nvidia_smi_then_registry_then_adapterram() {
        // nvidia-smi beats everything (true 24 GB, not the capped 4095).
        let p = choose_windows_vram(Some(24576), Some(12288), Some(24576), Some(4095));
        assert_eq!((p.total_mb, p.source), (24576, VramSource::NvidiaSmi));
        assert!(!p.is_capped());
        // rocm-smi beats the Windows-only paths.
        let p = choose_windows_vram(None, Some(16384), Some(24576), Some(4095));
        assert_eq!((p.total_mb, p.source), (16384, VramSource::RocmSmi));
        // No vendor CLI → registry (64-bit) beats AdapterRAM.
        let p = choose_windows_vram(None, None, Some(12288), Some(4095));
        assert_eq!((p.total_mb, p.source), (12288, VramSource::Registry));
        assert!(!p.is_capped());
        // Nothing else → AdapterRAM, capped.
        let p = choose_windows_vram(None, None, None, Some(2048));
        assert_eq!((p.total_mb, p.source), (2048, VramSource::AdapterRam));
        assert!(p.is_capped());
        // Zero is never a "success" — it must not mask a missing probe.
        let p = choose_windows_vram(None, None, Some(0), Some(0));
        assert_eq!(p, VramProbe::unknown());
        assert_eq!(p.source, VramSource::None);
        assert_eq!(p.total_mb, 0);
    }

    #[test]
    fn wmic_names_fold_into_a_capability() {
        // A Windows AMD box (dGPU + iGPU) → discrete, AMD dGPU TFLOPS.
        let csv = "Node,AdapterRAM,Name\n\
PC,4294967295,AMD Radeon RX 7800 XT\n\
PC,2147483648,AMD Radeon(TM) Graphics\n";
        let rows = parse_wmic_videocontroller(csv);
        let (class, tflops) = scan_names(rows.iter().map(|(n, _)| n.as_str()));
        assert_eq!(class, "discrete");
        assert!((tflops - 37.0).abs() < 0.05);
    }

    // ── Hardware identity → fingerprint (one physical GPU = one provider) ───

    fn test_info(uuid: Option<&str>) -> GPUInfo {
        GPUInfo {
            model_name: "NVIDIA GeForce RTX 4060".into(),
            driver_version: "560.94".into(),
            vram_total_bytes: 8 << 30,
            vram_used_mb: 0,
            temperature_celsius: 40.0,
            gpu_utilization_percent: 0,
            current_hashrate_mhs: 0.0,
            compute_capability: "8.9".into(),
            cuda_version: None,
            gpu_count: 1,
            gpu_uuid: uuid.map(|s| s.to_string()),
        }
    }

    #[test]
    fn nvidia_smi_uuid_is_parsed() {
        // Verified value from this host.
        assert_eq!(
            parse_nvidia_smi_uuid("GPU-18f2b349-8dcf-c788-fdd7-655e082874de\n").as_deref(),
            Some("gpu-18f2b349-8dcf-c788-fdd7-655e082874de")
        );
        // Multi-GPU: first valid row wins; `N/A` skipped.
        assert_eq!(
            parse_nvidia_smi_uuid("N/A\nGPU-aaaa-bbbb-cccc-dddd-eeeeeeeeeeee\n").as_deref(),
            Some("gpu-aaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
        // No GPU / tool missing / placeholder output.
        assert_eq!(parse_nvidia_smi_uuid(""), None);
        assert_eq!(parse_nvidia_smi_uuid("N/A\n"), None);
        assert_eq!(parse_nvidia_smi_uuid("[N/A]\n"), None);
        assert_eq!(parse_nvidia_smi_uuid("0\n"), None);
        assert_eq!(
            parse_nvidia_smi_uuid("nvidia-smi: command not found\n"),
            None
        );
    }

    #[test]
    fn rocm_smi_uuid_is_parsed() {
        let classic = "GPU[0]\t\t: Unique ID: 0x9a1b2c3d4e5f6071\n";
        assert_eq!(
            parse_rocm_smi_uuid(classic).as_deref(),
            Some("0x9a1b2c3d4e5f6071")
        );
        let csv = "device,Unique ID\ncard0,0xdeadbeefcafebabe\n";
        assert_eq!(
            parse_rocm_smi_uuid(csv).as_deref(),
            Some("0xdeadbeefcafebabe")
        );
        let json = r#"{"card0": {"Unique ID": "0x0011223344556677"}}"#;
        assert_eq!(
            parse_rocm_smi_uuid(json).as_deref(),
            Some("0x0011223344556677")
        );
        // Warnings / empty / placeholder output.
        assert_eq!(parse_rocm_smi_uuid(""), None);
        assert_eq!(
            parse_rocm_smi_uuid("WARNING: No AMD GPUs specified\n"),
            None
        );
        assert_eq!(parse_rocm_smi_uuid("device,Unique ID\ncard0,N/A\n"), None);
    }

    #[test]
    fn normalize_uuid_rejects_placeholders() {
        assert_eq!(
            normalize_gpu_uuid("  \"GPU-ABC-123\"  ").as_deref(),
            Some("gpu-abc-123")
        );
        for junk in ["", " ", "N/A", "[N/A]", "unknown", "null", "0", "0x0000"] {
            assert_eq!(normalize_gpu_uuid(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn fingerprint_is_stable_and_chain_bound() {
        let chain_a = [0x11u8; 32];
        let chain_b = [0x22u8; 32];
        let info = test_info(Some("GPU-18f2b349-8dcf-c788-fdd7-655e082874de"));

        let a1 = gpu_fingerprint(&info, &chain_a);
        let a2 = gpu_fingerprint(&info, &chain_a);
        assert_eq!(a1.hash, a2.hash, "fingerprint must be stable across runs");
        assert!(!a1.weak);

        // Same card, different chain → unlinkable.
        let b = gpu_fingerprint(&info, &chain_b);
        assert_ne!(a1.hash, b.hash, "same card must not link across chains");

        // Different card, same chain → different fingerprint.
        let other = test_info(Some("GPU-ffffffff-0000-1111-2222-333333333333"));
        assert_ne!(a1.hash, gpu_fingerprint(&other, &chain_a).hash);

        // Exact construction: sha256(domain || uuid || genesis).
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(GPU_ID_DOMAIN);
        h.update(b"gpu-18f2b349-8dcf-c788-fdd7-655e082874de");
        h.update(chain_a);
        let want: [u8; 32] = h.finalize().into();
        assert_eq!(a1.hash, want);
    }

    #[test]
    fn no_uuid_falls_back_to_weak_legacy_hash() {
        let genesis = [0x33u8; 32];
        let info = test_info(None);
        let fp = gpu_fingerprint(&info, &genesis);
        assert!(fp.weak, "no UUID must be marked weak");
        assert_eq!(fp.hash, hash_gpu_info(&info), "legacy digest kept");
        assert_eq!(fp.source, GpuIdSource::None);

        // A placeholder UUID is the same as no UUID.
        let placeholder = test_info(Some("N/A"));
        assert!(gpu_fingerprint(&placeholder, &genesis).weak);
    }

    #[test]
    fn legacy_hash_is_unchanged_by_the_uuid_field() {
        // `gpu_uuid` is `#[serde(skip)]`, so pre-existing model+VRAM digests do
        // not move when the field is populated — that is what keeps old
        // attestations (and the weak fallback) stable.
        let without = test_info(None);
        let with = test_info(Some("GPU-18f2b349-8dcf-c788-fdd7-655e082874de"));
        assert_eq!(hash_gpu_info(&without), hash_gpu_info(&with));
        // And the UUID never appears in the serialized telemetry.
        let json = serde_json::to_string(&with).unwrap();
        assert!(!json.to_ascii_lowercase().contains("18f2b349"));
    }

    #[test]
    fn genesis_hex_parsing() {
        let h = "0xb8e4636a65d0c812abb437c38dd7e937bd7c3355c54c54d63060f26a33519a5c";
        let b = parse_hex_32(h).unwrap();
        assert_eq!(b[0], 0xb8);
        assert_eq!(b[31], 0x5c);
        assert!(parse_hex_32("0x00").is_none());
        assert!(parse_hex_32("zz").is_none());
    }

    /// Row 258: a GPU probe failure must name an action, not just a mechanism.
    #[test]
    fn gpu_errors_name_an_action() {
        // The exact line a clean Hyper-V guest produced on 2026-11-24.
        let vm = "open GPU matmul: no OpenCL platforms: DLOPEN_RUNTIME_LOAD_FAILED";
        let a = gpu_error_advice(vm);
        assert!(a.contains("driver"), "must name the driver: {a}");
        assert!(
            a.contains("virtual machine") || a.contains("passthrough"),
            "must name the VM case: {a}"
        );
        // OpenCL present, no GPU device.
        let none = gpu_error_advice("no OpenCL GPU device found");
        assert!(none.contains("--diagnose"), "{none}");
        // Unknown failure still names the next command.
        let unknown = gpu_error_advice("something new");
        assert!(unknown.contains("--diagnose"), "{unknown}");
        // The composed string keeps the original error text (evidence) and adds the action.
        let s = gpu_error_with_advice(vm);
        assert!(s.contains("DLOPEN_RUNTIME_LOAD_FAILED"), "{s}");
        assert!(s.contains("what to do:"), "{s}");
    }

    /// Row 258 end to end: the string the operator reads, from the onboarding path.
    #[test]
    fn onboarding_benchmark_failure_names_an_action() {
        let guest = "open GPU matmul: no OpenCL platforms: DLOPEN_RUNTIME_LOAD_FAILED";
        let msg = crate::onboard::benchmark_error(guest);
        assert!(msg.starts_with("GFLOPS benchmark: "), "{msg}");
        assert!(msg.contains("DLOPEN_RUNTIME_LOAD_FAILED"), "{msg}");
        assert!(msg.contains("what to do:"), "no action in: {msg}");
        assert!(msg.contains("driver"), "no remedy in: {msg}");
    }
}
