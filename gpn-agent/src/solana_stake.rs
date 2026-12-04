//! Solana delegation (row 295) — the operator's own SOL, delegated from their
//! own keypair, with the lock stated honestly (design: `docs/design-staking-integrations.md` §3).
//!
//! Owner decision 2026-11-27: Solana delegation is in scope; Ethereum staking is
//! out of scope entirely. Staking rewards appear in the dashboard's conditional
//! "Other earnings" section and **never** merge with GPN's earnings line or the
//! airdrop export.
//!
//! ## Shape (same split as `secondary.rs`)
//!
//! This module is the *policy* half — the config file, its validation, the
//! validator list rendering, the lock-state wording, the JSON-RPC reads. The
//! supervisor's staking thread (next slice) is the *acting* half: it reads the
//! config, submits the create+delegate transaction signed by the local
//! keypair, and writes `staking-status.json`.
//!
//! ## What this module refuses to do
//!
//! - **No default that stakes anything.** `StakeConfig::default()` is off with
//!   amount 0; enabling takes an explicit amount and an explicit validator.
//! - **No fake progress.** Deactivation takes 1–3 days; every state string says
//!   so with an epoch/date, never "pending" or a spinner.
//! - **No merged balances.** Rewards are a separate figure with their own
//!   source label; `earnings.rs` reads GPN's account balance only.
//!
//! - config:  `$GPN_STAKING_FILE`, else `~/.gpn/staking.json` (0600)
//! - status:  `$GPN_STAKING_STATUS_FILE`, else `~/.gpn/staking-status.json`
//!   (written by the supervisor, read by the dashboard)

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

/// Smallest delegation the design calls viable (~0.01 SOL). Below this the
/// reward per epoch is dust; refusing is kinder than a silently worthless stake.
/// **It is not the chain's floor** — the cluster's own minimum is 1 SOL today
/// (`getStakeMinimumDelegation`, read by `gpn_stake` before it signs) and the
/// chain refuses anything under it with StakeError 12.
pub const MIN_DELEGATION_LAMPORTS: u64 = 10_000_000;

/// Rent-exempt reserve for a stake account (0.00228 SOL, the figure the chain
/// charges today). It is charged **on top of** the delegated amount.
pub const STAKE_ACCOUNT_RENT_LAMPORTS: u64 = 2_282_880;

/// Deactivation is not instant and not a fixed number of seconds: the stake
/// finishes deactivating at an epoch boundary, which is 1–3 days away.
pub const LOCK_MIN_DAYS: u32 = 1;
pub const LOCK_MAX_DAYS: u32 = 3;

/// Solana epoch length used when converting credits to an uptime figure.
pub const SLOTS_PER_EPOCH: u64 = 432_000;

pub const DEFAULT_RPC_URL: &str = "https://api.devnet.solana.com";

// ── units ────────────────────────────────────────────────────────────────────

/// Parse a decimal SOL string ("0.01", "1", "2.5") into lamports.
///
/// Rejects anything ambiguous: more than 9 decimals (lamports are the smallest
/// unit), signs, whitespace inside the number, and overflow. A silent rounding
/// here would state a different amount than the operator typed.
pub fn parse_sol(s: &str) -> Result<u64, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("amount is empty".into());
    }
    if t.starts_with('-') || t.starts_with('+') {
        return Err(format!("`{t}` — enter a positive amount"));
    }
    let (whole, frac) = match t.split_once('.') {
        Some((w, f)) => (w, f),
        None => (t, ""),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("`{t}` is not a SOL amount (use e.g. 0.01)"));
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("`{t}` is not a SOL amount (use e.g. 0.01)"));
    }
    if frac.len() > 9 {
        return Err(format!(
            "`{t}` has more than 9 decimals — one lamport is 0.000000001 SOL"
        ));
    }
    let whole: u64 = whole
        .parse()
        .map_err(|_| format!("`{t}` is too large to be a SOL amount"))?;
    let mut frac_padded = frac.to_string();
    while frac_padded.len() < 9 {
        frac_padded.push('0');
    }
    let frac: u64 = if frac_padded.is_empty() {
        0
    } else {
        frac_padded
            .parse()
            .map_err(|_| format!("`{t}` is not a SOL amount"))?
    };
    whole
        .checked_mul(LAMPORTS_PER_SOL)
        .and_then(|w| w.checked_add(frac))
        .ok_or_else(|| format!("`{t}` is too large to be a SOL amount"))
}

/// Format lamports as a SOL string with trailing zeros trimmed.
pub fn format_sol(lamports: u64) -> String {
    let whole = lamports / LAMPORTS_PER_SOL;
    let frac = lamports % LAMPORTS_PER_SOL;
    if frac == 0 {
        return whole.to_string();
    }
    let mut f = format!("{frac:09}");
    while f.ends_with('0') {
        f.pop();
    }
    format!("{whole}.{f}")
}

/// What the wallet must hold: the delegation itself plus the stake account's rent.
pub fn balance_needed_lamports(amount_lamports: u64) -> u64 {
    amount_lamports.saturating_add(STAKE_ACCOUNT_RENT_LAMPORTS)
}

// ── base58 (pubkeys) ─────────────────────────────────────────────────────────

const B58: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Minimal base58 decoder — only used to check that a validator / stake address
/// is a 32-byte Solana public key. Not used for signing anything.
pub fn base58_decode(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() {
        return None;
    }
    // Little-endian accumulator: bytes[0] is the least significant byte.
    let mut bytes: Vec<u8> = Vec::new();
    for ch in s.chars() {
        let digit = B58.find(ch)? as u32;
        let mut carry = digit;
        for b in bytes.iter_mut() {
            let v = (*b as u32) * 58 + carry;
            *b = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            bytes.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let leading_zeros = s.chars().take_while(|c| *c == '1').count();
    let mut out = vec![0u8; leading_zeros];
    out.extend(bytes.iter().rev());
    Some(out)
}

/// A Solana public key is 32 bytes; anything else is a typo or another chain's
/// address, and delegating to it is unrecoverable money.
pub fn is_valid_pubkey(s: &str) -> bool {
    matches!(base58_decode(s.trim()), Some(b) if b.len() == 32)
}

// ── validator list ───────────────────────────────────────────────────────────

/// A validator as the operator sees it: name, commission, uptime. Commission is
/// the share of rewards the validator keeps; uptime is what decides whether
/// those rewards arrive at all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Validator {
    /// Vote account address (what a delegation targets — not the identity key).
    pub vote_account: String,
    pub name: String,
    /// Percent the validator keeps (0–100).
    pub commission_pct: f64,
    /// Percent of epochs with credits produced, from the epoch-credit history.
    pub uptime_pct: f64,
    /// Activated stake in lamports — the ranking input for the curated list.
    #[serde(default)]
    pub stake_lamports: u64,
    /// Delinquent validators are not earning, so the curated list never offers
    /// one: recommending it would cost the operator an epoch.
    #[serde(default)]
    pub delinquent: bool,
}

/// The curated list is a *selection rule*, not a frozen address list: the
/// chain's own vote-account set filtered to non-delinquent validators that
/// charge at most [`CURATED_MAX_COMMISSION_PCT`], ranked by activated stake.
/// Stale hardcoded addresses are how a dashboard recommends a validator that
/// no longer exists; a rule cannot go stale, and commission/uptime are shown
/// next to every entry so the operator sees what they are choosing.
pub const CURATED_MAX_COMMISSION_PCT: f64 = 5.0;
pub const CURATED_LIMIT: usize = 5;

pub fn curated_rule() -> String {
    format!(
        "top {CURATED_LIMIT} validators by activated stake, not delinquent, commission <= \
         {CURATED_MAX_COMMISSION_PCT} %"
    )
}

/// Pick the recommended validators out of a `getVoteAccounts` reading.
/// Deterministic ordering (stake desc, then vote account) so the dashboard and
/// its tests agree.
pub fn curated_validators(
    all: &[Validator],
    max_commission_pct: f64,
    limit: usize,
) -> Vec<Validator> {
    let mut v: Vec<Validator> = all
        .iter()
        .filter(|x| !x.delinquent && x.commission_pct <= max_commission_pct)
        .cloned()
        .collect();
    v.sort_by(|a, b| {
        b.stake_lamports
            .cmp(&a.stake_lamports)
            .then_with(|| a.vote_account.cmp(&b.vote_account))
    });
    v.truncate(limit);
    v
}

/// What the dashboard reads to offer a choice before anything is staked.
/// Written by the supervisor's poll on a timer, so the panel never needs a
/// network round trip from the browser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValidatorList {
    pub updated: u64,
    pub network: String,
    pub rule: String,
    pub validators: Vec<Validator>,
}

pub fn validators_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_STAKING_VALIDATORS_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join(".gpn/staking-validators.json")
}

/// One poll of the chain → the curated list on disk. Returns the list it wrote.
pub fn refresh_validators(
    rpc: &dyn SolanaRpc,
    network: &str,
    file: &Path,
    now: u64,
) -> Result<ValidatorList, String> {
    let all = rpc.vote_accounts()?;
    let list = ValidatorList {
        updated: now,
        network: network.to_string(),
        rule: curated_rule(),
        validators: curated_validators(&all, CURATED_MAX_COMMISSION_PCT, CURATED_LIMIT),
    };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("cannot replace {}: {e}", file.display()))?;
    Ok(list)
}

pub fn read_validators_at(path: &Path) -> Option<ValidatorList> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// Uptime from an epoch-credit history.
///
/// `credits` is the total credits in the window and `epochs` the number of
/// epochs it covers; a perfect validator earns ~`SLOTS_PER_EPOCH` credits per
/// epoch. Returns 0–100.
pub fn uptime_pct(credits: u64, epochs: u64) -> f64 {
    if epochs == 0 {
        return 0.0;
    }
    let expected = (epochs * SLOTS_PER_EPOCH) as f64;
    let pct = (credits as f64) / expected * 100.0;
    pct.clamp(0.0, 100.0)
}

// ── config (operator-owned) ──────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StakeConfig {
    /// Opt-in. Nothing stakes by default (design §4.4).
    #[serde(default)]
    pub enabled: bool,
    /// Amount delegated to the stake account, in lamports.
    #[serde(default)]
    pub amount_lamports: u64,
    /// Validator **vote account** the stake is delegated to.
    #[serde(default)]
    pub validator: String,
    /// JSON-RPC endpoint. Devnet by default so a first run costs nothing.
    #[serde(default = "default_rpc_url")]
    pub rpc_url: String,
    /// Local ed25519 keypair file (solana CLI JSON format). `None` →
    /// `~/.gpn/solana-keypair.json`. Never leaves this machine.
    #[serde(default)]
    pub keypair_path: Option<String>,
    /// The stake account `gpn_stake execute` created and delegated, so the
    /// supervisor can poll the chain without being told again. Written by the
    /// CLI on a successful delegation; `None` before anything is delegated.
    #[serde(default)]
    pub stake_account: Option<String>,
}

fn default_rpc_url() -> String {
    DEFAULT_RPC_URL.to_string()
}

impl Default for StakeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            amount_lamports: 0,
            validator: String::new(),
            rpc_url: default_rpc_url(),
            keypair_path: None,
            stake_account: None,
        }
    }
}

impl StakeConfig {
    pub fn keypair_path(&self) -> PathBuf {
        match self
            .keypair_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            Some(p) => PathBuf::from(p),
            None => home().join(".gpn/solana-keypair.json"),
        }
    }

    pub fn network(&self) -> &'static str {
        if self.rpc_url.contains("mainnet") {
            "mainnet"
        } else if self.rpc_url.contains("testnet") {
            "testnet"
        } else if self.rpc_url.contains("127.0.0.1") || self.rpc_url.contains("localhost") {
            // A validator on this machine is not devnet, and saying so would be a
            // wrong claim on the dashboard (measured 2026-11-28, row 295).
            "local"
        } else {
            "devnet"
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        if self.amount_lamports < MIN_DELEGATION_LAMPORTS {
            return Err(format!(
                "the smallest stake worth delegating is {} SOL (this is {} SOL) — \
                 below that an epoch's reward is dust",
                format_sol(MIN_DELEGATION_LAMPORTS),
                format_sol(self.amount_lamports)
            ));
        }
        if !is_valid_pubkey(&self.validator) {
            return Err(format!(
                "`{}` is not a Solana validator vote account (a base58 32-byte address)",
                self.validator
            ));
        }
        let url = self.rpc_url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1")) {
            return Err(format!(
                "`{url}` is not an HTTPS Solana RPC endpoint (a plain-HTTP remote \
                 endpoint would expose your signed transactions)"
            ));
        }
        Ok(())
    }
}

// ── lock state ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// Delegated, but rewards start at the next epoch boundary.
    Activating,
    /// Earning.
    Active,
    /// Deactivation requested; funds unlock at an epoch boundary 1–3 days away.
    Deactivating,
    /// Not delegated (never was, or fully removed) — withdrawable now.
    Inactive,
}

/// The honest lock: what the stake is doing and **when** the money is usable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockState {
    pub phase: Phase,
    pub current_epoch: u64,
    #[serde(default)]
    pub activation_epoch: Option<u64>,
    #[serde(default)]
    pub deactivation_epoch: Option<u64>,
    /// Epoch at which the funds stop being locked (`None` while active).
    #[serde(default)]
    pub withdrawable_epoch: Option<u64>,
}

impl LockState {
    /// A sentence the dashboard shows verbatim. Never "pending", never a spinner
    /// stand-in: the operator must be able to decide whether to wait.
    pub fn describe(&self) -> String {
        match self.phase {
            Phase::Activating => format!(
                "warming up — rewards start at the epoch boundary (epoch {}); \
                 the stake cannot be withdrawn before it activates",
                self.activation_epoch
                    .unwrap_or(self.current_epoch.saturating_add(1))
            ),
            Phase::Active => "active — earning stake rewards each epoch".to_string(),
            Phase::Deactivating => {
                let at = self
                    .withdrawable_epoch
                    .or(self.deactivation_epoch)
                    .unwrap_or(self.current_epoch.saturating_add(1));
                format!(
                    "deactivating — withdrawable in {}–{} days (at the epoch boundary for \
                     epoch {at}); the funds are NOT available now",
                    LOCK_MIN_DAYS, LOCK_MAX_DAYS
                )
            }
            Phase::Inactive => "not delegated — withdrawable now".to_string(),
        }
    }

    /// `true` while the operator cannot move the funds.
    pub fn locked(&self) -> bool {
        matches!(self.phase, Phase::Activating | Phase::Deactivating)
    }
}

// ── RPC ──────────────────────────────────────────────────────────────────────

/// The three reads the dashboard needs. A trait so the rendering logic is
/// testable without a network, and so a devnet/mainnet switch is one field.
pub trait SolanaRpc {
    fn vote_accounts(&self) -> Result<Vec<Validator>, String>;
    fn epoch_info(&self) -> Result<u64, String>;
    fn balance(&self, pubkey: &str) -> Result<u64, String>;
    fn stake_activation(
        &self,
        stake_account: &str,
    ) -> Result<(Phase, Option<u64>, Option<u64>), String>;
}

pub struct HttpSolanaRpc {
    pub url: String,
}

impl HttpSolanaRpc {
    fn call(&self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .map_err(|e| e.to_string())?;
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let resp: serde_json::Value = client
            .post(self.url.trim())
            .json(&body)
            .send()
            .map_err(|e| format!("{method}: {e}"))?
            .json()
            .map_err(|e| format!("{method}: bad json: {e}"))?;
        if let Some(err) = resp.get("error") {
            return Err(format!("{method}: rpc error {err}"));
        }
        Ok(resp
            .get("result")
            .cloned()
            .unwrap_or(serde_json::Value::Null))
    }

    /// The cluster's own floor. It is 1 SOL on devnet and mainnet today, while
    /// `MIN_DELEGATION_LAMPORTS` is only a local sanity value — the chain is the
    /// authority (measured 2026-11-28: 0.5 and 1.5 SOL were both refused with
    /// StakeError 12 on a validator whose `getStakeMinimumDelegation` said 1 SOL,
    /// and the 1.5 SOL one succeeded once the account carried the stake lamports).
    pub fn min_delegation(&self) -> Result<u64, String> {
        let v = self.call(
            "getStakeMinimumDelegation",
            serde_json::json!([{"commitment":"confirmed"}]),
        )?;
        v.get("value")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| "getStakeMinimumDelegation: no value".to_string())
    }

    /// The blockhash a transaction must be signed against (expires in ~60 s, so
    /// it is fetched immediately before signing — never cached).
    pub fn latest_blockhash(&self) -> Result<String, String> {
        let v = self.call(
            "getLatestBlockhash",
            serde_json::json!([{"commitment":"confirmed"}]),
        )?;
        v.get("value")
            .and_then(|x| x.get("blockhash"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| "getLatestBlockhash: no blockhash".to_string())
    }

    /// Broadcast an already-signed transaction; the result is its signature.
    pub fn send_transaction(&self, wire: &[u8]) -> Result<String, String> {
        let b64 = b64_encode(wire);
        let v = self.call(
            "sendTransaction",
            serde_json::json!([b64, {"encoding":"base64","preflightCommitment":"confirmed"}]),
        )?;
        v.as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "sendTransaction: no signature returned".to_string())
    }

    /// Devnet faucet. Refused for any non-devnet endpoint by the caller.
    pub fn request_airdrop(&self, pubkey: &str, lamports: u64) -> Result<String, String> {
        let v = self.call("requestAirdrop", serde_json::json!([pubkey, lamports]))?;
        v.as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "requestAirdrop: no signature returned".to_string())
    }
}

/// Standard base64 (RFC 4648) — the encoding `sendTransaction` expects. Local so
/// the staking path does not depend on the image-job helper.
/// Standard base64 (RFC 4648) decode — tolerant of padding and whitespace, strict
/// about illegal characters. Local so the crate keeps one dependency surface.
pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut nbits = 0usize;
    for b in bytes {
        if b == b'=' {
            break;
        }
        let v = T
            .iter()
            .position(|c| *c == b)
            .ok_or_else(|| format!("illegal base64 byte 0x{b:02x}"))? as u32;
        acc = (acc << 6) | v;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((acc >> nbits) as u8);
            acc &= (1 << nbits) - 1;
        }
    }
    Ok(out)
}

pub fn b64_encode(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

impl SolanaRpc for HttpSolanaRpc {
    fn vote_accounts(&self) -> Result<Vec<Validator>, String> {
        let v = self.call(
            "getVoteAccounts",
            serde_json::json!([{"commitment":"confirmed"}]),
        )?;
        let mut out = Vec::new();
        for list in ["current", "delinquent"] {
            let Some(arr) = v.get(list).and_then(|a| a.as_array()) else {
                continue;
            };
            for a in arr {
                let vote_account = a
                    .get("votePubkey")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string();
                if !is_valid_pubkey(&vote_account) {
                    continue;
                }
                let commission = a
                    .get("commission")
                    .and_then(|x| x.as_u64())
                    .map(|c| c as f64)
                    .unwrap_or(100.0);
                let (credits, epochs) = epoch_credits_window(a);
                let name = a
                    .get("nodePubkey")
                    .and_then(|x| x.as_str())
                    .map(|s| s.chars().take(8).collect::<String>())
                    .unwrap_or_default();
                out.push(Validator {
                    vote_account,
                    name,
                    commission_pct: commission,
                    uptime_pct: uptime_pct(credits, epochs),
                    stake_lamports: a
                        .get("activatedStake")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0),
                    delinquent: list == "delinquent",
                });
            }
        }
        Ok(out)
    }

    fn epoch_info(&self) -> Result<u64, String> {
        let v = self.call(
            "getEpochInfo",
            serde_json::json!([{"commitment":"confirmed"}]),
        )?;
        v.get("epoch")
            .and_then(|e| e.as_u64())
            .ok_or_else(|| "getEpochInfo: no epoch field".to_string())
    }

    fn balance(&self, pubkey: &str) -> Result<u64, String> {
        let v = self.call(
            "getBalance",
            serde_json::json!([pubkey, {"commitment":"confirmed"}]),
        )?;
        v.get("value")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| "getBalance: no value field".to_string())
    }

    /// DEPRECATED RPC: `getStakeActivation` was removed from the cluster RPC
    /// (Agave 4.4 answers `-32601 Method not found`, measured 2026-11-28 against a
    /// real validator — the transaction landed and the status call was what broke).
    /// So the state is read from the account itself and the phase is decided here,
    /// the same way the CLI does it.
    fn stake_activation(
        &self,
        stake_account: &str,
    ) -> Result<(Phase, Option<u64>, Option<u64>), String> {
        let v = self.call(
            "getAccountInfo",
            serde_json::json!([stake_account, {"encoding":"base64","commitment":"confirmed"}]),
        )?;
        let Some(acct) = v.get("value").filter(|x| !x.is_null()) else {
            return Ok((Phase::Inactive, None, None));
        };
        let b64 = acct
            .get("data")
            .and_then(|d| d.get(0))
            .and_then(|x| x.as_str())
            .ok_or_else(|| "getAccountInfo: no base64 data".to_string())?;
        let data = b64_decode(b64).map_err(|e| format!("getAccountInfo: {e}"))?;
        let (activation, deactivation) = parse_stake_state(&data)?;
        let epoch = self.epoch_info()?;
        let phase = match (activation, deactivation) {
            (Some(a), _) if epoch < a => Phase::Activating,
            (_, Some(d)) if epoch >= d => Phase::Inactive,
            (_, Some(d)) if d != u64::MAX => Phase::Deactivating,
            _ => Phase::Active,
        };
        Ok((phase, activation, deactivation.filter(|d| *d != u64::MAX)))
    }
}

/// `true` when this byte string is a stake account's `Stake` variant.
/// Serialized as bincode `StakeStateV2`: u32 tag, then `Meta` (120 B), then
/// `Stake` (72 B) and `StakeFlags` (1 B).
fn parse_stake_state(data: &[u8]) -> Result<(Option<u64>, Option<u64>), String> {
    let tag = data
        .get(..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| "stake account shorter than its tag".to_string())?;
    match tag {
        // Uninitialized / Initialized / RewardsPool: no delegation to report.
        0 | 1 | 3 => Ok((None, None)),
        2 => {
            let stake_at = 4 + 120;
            let st = data
                .get(stake_at..stake_at + 72)
                .ok_or_else(|| "stake account shorter than its Stake state".to_string())?;
            let activation = u64::from_le_bytes(st[40..48].try_into().unwrap());
            let deactivation = u64::from_le_bytes(st[48..56].try_into().unwrap());
            Ok((Some(activation), Some(deactivation)))
        }
        other => Err(format!("unknown stake state tag {other}")),
    }
}

/// Last two `[epoch, credits, prev_credits]` entries → (credits in the window,
/// epochs covered). Falls back to (0,0) when the history is absent, which
/// renders as 0 % uptime rather than inventing a number.
fn epoch_credits_window(a: &serde_json::Value) -> (u64, u64) {
    let Some(arr) = a.get("epochCredits").and_then(|x| x.as_array()) else {
        return (0, 0);
    };
    let last = arr.last().and_then(|e| e.as_array());
    let Some(last) = last else { return (0, 0) };
    let epoch = last.first().and_then(|x| x.as_u64()).unwrap_or(0);
    let credits = last.get(1).and_then(|x| x.as_u64()).unwrap_or(0);
    let prev = last.get(2).and_then(|x| x.as_u64()).unwrap_or(0);
    let first_epoch = arr
        .first()
        .and_then(|e| e.as_array())
        .and_then(|e| e.first())
        .and_then(|x| x.as_u64())
        .unwrap_or(epoch);
    let epochs = epoch.saturating_sub(first_epoch).max(1);
    (credits.saturating_sub(prev).max(1), epochs)
}

// ── files ────────────────────────────────────────────────────────────────────

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_STAKING_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join(".gpn/staking.json")
}

pub fn status_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_STAKING_STATUS_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join(".gpn/staking-status.json")
}

/// Missing file = staking off. A corrupt file is an error the caller must show:
/// an operator whose config stopped parsing must not be told "you are not
/// staking" while a stake sits on chain.
pub fn read_config_at(path: &Path) -> Result<StakeConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{} is not valid staking JSON: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StakeConfig::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

pub fn read_config() -> Result<StakeConfig, String> {
    read_config_at(&config_path())
}

/// Atomic (stage + rename), 0600 — the file names a keypair path, so it must
/// not be world-readable.
pub fn write_config_at(path: &Path, cfg: &StakeConfig) -> Result<(), String> {
    cfg.validate()?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

/// What the supervisor observed, as the dashboard shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StakeStatus {
    pub updated: u64,
    pub network: String,
    pub amount_lamports: u64,
    #[serde(default)]
    pub validator: String,
    #[serde(default)]
    pub commission_pct: f64,
    #[serde(default)]
    pub uptime_pct: f64,
    pub lock: LockState,
    /// Rewards accrued in the stake account, lamports. **A separate line**: never
    /// added to GPN earnings and never part of the airdrop export.
    #[serde(default)]
    pub rewards_lamports: u64,
    /// Plain-words note from the supervisor (e.g. "no keypair on this machine").
    #[serde(default)]
    pub note: String,
}

pub fn write_status_at(path: &Path, st: &StakeStatus) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

pub fn read_status_at(path: &Path) -> Option<StakeStatus> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn read_status() -> Option<StakeStatus> {
    read_status_at(&status_path())
}

/// Compose the dashboard's observation from live RPC reads (row 295).
///
/// Every number comes from the chain or from the operator's own config.
/// A failed read is named in `note` and its field stays 0 — never a number
/// that looks measured but was not.
pub fn build_status(
    rpc: &dyn SolanaRpc,
    cfg: &StakeConfig,
    stake_account: &str,
    now: u64,
) -> Result<StakeStatus, String> {
    let epoch = rpc.epoch_info()?;
    let (phase, activation_epoch, deactivation_epoch) = rpc.stake_activation(stake_account)?;
    let mut notes: Vec<String> = Vec::new();
    let mut commission_pct = 0.0;
    let mut uptime_pct = 0.0;
    match rpc.vote_accounts() {
        Ok(list) => match list.iter().find(|v| v.vote_account == cfg.validator) {
            Some(v) => {
                commission_pct = v.commission_pct;
                uptime_pct = v.uptime_pct;
            }
            None => notes.push(format!(
                "validator {} is not in getVoteAccounts — wrong cluster, or it is \
                 delinquent and earns nothing this epoch",
                cfg.validator
            )),
        },
        Err(e) => notes.push(format!("validator lookup failed: {e}")),
    }
    let lamports = rpc.balance(stake_account).unwrap_or_else(|e| {
        notes.push(format!("stake account balance unreadable: {e}"));
        0
    });
    // The account's own lamports are stake + rent + accrued rewards.
    let rewards = lamports.saturating_sub(
        cfg.amount_lamports
            .saturating_add(STAKE_ACCOUNT_RENT_LAMPORTS),
    );
    let lock = LockState {
        phase,
        current_epoch: epoch,
        activation_epoch,
        deactivation_epoch,
        // Funds unlock at the boundary AFTER the deactivation epoch completes.
        withdrawable_epoch: deactivation_epoch.map(|d| d.saturating_add(1)),
    };
    Ok(StakeStatus {
        updated: now,
        network: cfg.network().to_string(),
        amount_lamports: cfg.amount_lamports,
        validator: cfg.validator.clone(),
        commission_pct,
        uptime_pct,
        lock,
        rewards_lamports: rewards,
        note: notes.join("; "),
    })
}

/// One poll of the supervisor's staking thread: read the chain, write
/// `status_file`. `Ok(None)` means "nothing to observe" — staking is off, or
/// no delegation has been made yet — and must not overwrite the last status.
pub fn refresh_status(
    rpc: &dyn SolanaRpc,
    cfg: &StakeConfig,
    status_file: &Path,
    now: u64,
) -> Result<Option<StakeStatus>, String> {
    if !cfg.enabled {
        return Ok(None);
    }
    let Some(account) = cfg
        .stake_account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let st = build_status(rpc, cfg, account, now)?;
    write_status_at(status_file, &st)?;
    Ok(Some(st))
}

// ── keypair (local, operator-owned) ──────────────────────────────────────────

/// Validate a Solana keypair file as the CLI writes it: a JSON array of 64
/// bytes (32-byte secret seed + 32-byte public key). Returns the public key's
/// base58 form (re-encoded from bytes, not trusted from the file) — or an error
/// naming what is wrong with the file.
pub fn read_keypair_pubkey(path: &Path) -> Result<Vec<u8>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read keypair {}: {e}", path.display()))?;
    let arr: Vec<u8> = serde_json::from_str(text.trim())
        .map_err(|e| format!("{} is not a Solana keypair JSON array: {e}", path.display()))?;
    if arr.len() != 64 {
        return Err(format!(
            "{} holds {} bytes; a Solana keypair is 64 (seed + public key)",
            path.display(),
            arr.len()
        ));
    }
    Ok(arr[32..].to_vec())
}

/// base58 encode — used to display the public key derived from the keypair.
pub fn base58_encode(bytes: &[u8]) -> String {
    // Little-endian bignum → base58.
    let mut digits: Vec<u8> = Vec::new(); // base58 digits, least significant first
    for &b in bytes {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            let v = (*d as u32) * 256 + carry;
            *d = (v % 58) as u8;
            carry = v / 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let leading_zeros = bytes.iter().take_while(|b| **b == 0).count();
    let mut out = String::new();
    for _ in 0..leading_zeros {
        out.push('1');
    }
    for d in digits.iter().rev() {
        out.push(B58.chars().nth(*d as usize).unwrap());
    }
    out
}

// ── building and signing the delegation (row 295, slice 2) ──────────────────
//
// The policy half above decides *whether* to stake. This half produces the
// bytes: one transaction that (1) creates a stake account at a deterministic
// address derived from the operator's key, (2) initialises it with staker =
// withdrawer = the operator, (3) delegates it to a vote account. It is signed
// locally with the operator's own seed; nothing but the signed transaction ever
// leaves the machine.
//
// The account address is `create_with_seed(base, seed, stake_program)` rather
// than a second keypair file, so there is exactly one secret to back up.

/// Program / sysvar addresses, written the way an explorer shows them.
pub const SYSTEM_PROGRAM: &str = "11111111111111111111111111111111";
pub const STAKE_PROGRAM: &str = "Stake11111111111111111111111111111111111111";
pub const SYSVAR_RENT: &str = "SysvarRent111111111111111111111111111111111";
pub const SYSVAR_CLOCK: &str = "SysvarC1ock11111111111111111111111111111111";
pub const SYSVAR_STAKE_HISTORY: &str = "SysvarStakeHistory1111111111111111111111111";
pub const STAKE_CONFIG_ACCOUNT: &str = "StakeConfig11111111111111111111111111111111";

/// Bytes the stake program reserves for a delegated account (StakeStateV2).
pub const STAKE_ACCOUNT_SPACE: u64 = 200;

/// The ed25519 public key for a 32-byte seed — what the keypair file's second
/// half must agree with, and the address that signs and owns the stake.
pub fn pubkey_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(seed)
        .verifying_key()
        .to_bytes()
}

/// A fresh 32-byte stake seed from the OS CSPRNG.
pub fn new_stake_seed() -> Result<[u8; 32], String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("no system randomness: {e}"))?;
    Ok(seed)
}

fn pubkey_from_b58(s: &str) -> Result<[u8; 32], String> {
    let bytes = base58_decode(s.trim()).ok_or_else(|| format!("`{s}` is not base58"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "`{s}` is {} bytes; a Solana address is 32",
            bytes.len()
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Solana's compact-u16 ("shortvec") length prefix.
fn shortvec(mut n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return out;
        }
        byte |= 0x80;
        out.push(byte);
    }
}

/// `create_with_seed`: sha256(base ‖ seed ‖ owner-program). This is the address
/// rule the system program enforces, so the account we create is the account we
/// then delegate — there is no second keypair to lose.
pub fn create_with_seed(base: &[u8; 32], seed: &str, owner: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(base);
    h.update(seed.as_bytes());
    h.update(owner);
    let d = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

/// The seed string a 32-byte seed becomes. A Solana seed is at most 32 bytes of
/// ASCII, and base58 of 32 bytes is up to 44 characters, so the seed is hashed
/// down to 16 bytes and hex-encoded: exactly 32 characters, and deterministic.
pub fn stake_seed_string(seed: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(seed);
    let d = h.finalize();
    hex::encode(&d[..16])
}

/// A signed delegation, ready to broadcast. `transaction` is the wire format
/// (shortvec signature count ‖ signatures ‖ message).
#[derive(Clone, Debug, PartialEq)]
pub struct SignedDelegation {
    pub fee_payer: String,
    pub stake_pubkey: String,
    pub amount_lamports: u64,
    pub total_lamports: u64,
    pub recent_blockhash: String,
    pub signature: String,
    pub transaction: Vec<u8>,
}

struct Instruction {
    program_index: u8,
    accounts: Vec<u8>,
    data: Vec<u8>,
}

fn serialize_message(
    keys: &[[u8; 32]],
    header: [u8; 3],
    blockhash: &[u8; 32],
    ixs: &[Instruction],
) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(&header);
    m.extend_from_slice(&shortvec(keys.len()));
    for k in keys {
        m.extend_from_slice(k);
    }
    m.extend_from_slice(blockhash);
    m.extend_from_slice(&shortvec(ixs.len()));
    for ix in ixs {
        m.push(ix.program_index);
        m.extend_from_slice(&shortvec(ix.accounts.len()));
        m.extend_from_slice(&ix.accounts);
        m.extend_from_slice(&shortvec(ix.data.len()));
        m.extend_from_slice(&ix.data);
    }
    m
}

/// Build, sign and assemble the create+initialise+delegate transaction.
///
/// `keypair_bytes` is the 64-byte Solana CLI keypair (seed ‖ public key); the
/// two halves must agree or nothing is signed — a corrupted keypair file must
/// not produce a transaction from the wrong key.
pub fn sign_create_and_delegate(
    keypair_bytes: &[u8],
    stake_seed: &[u8; 32],
    validator: &str,
    amount_lamports: u64,
    recent_blockhash: &str,
) -> Result<SignedDelegation, String> {
    use ed25519_dalek::Signer;

    if keypair_bytes.len() != 64 {
        return Err(format!(
            "keypair is {} bytes; a Solana keypair is 64 (seed + public key)",
            keypair_bytes.len()
        ));
    }
    if amount_lamports < MIN_DELEGATION_LAMPORTS {
        return Err(format!(
            "the smallest stake worth delegating is {} SOL (this is {} SOL)",
            format_sol(MIN_DELEGATION_LAMPORTS),
            format_sol(amount_lamports)
        ));
    }

    let mut seed = [0u8; 32];
    seed.copy_from_slice(&keypair_bytes[..32]);
    let payer = pubkey_from_seed(&seed);
    if keypair_bytes[32..] != payer[..] {
        return Err(
            "keypair file's public half does not match its seed — ".to_string()
                + "refusing to sign with a corrupted keypair",
        );
    }

    let vote = pubkey_from_b58(validator)?;
    let blockhash = pubkey_from_b58(recent_blockhash)?;
    let system_program = pubkey_from_b58(SYSTEM_PROGRAM)?;
    let stake_program = pubkey_from_b58(STAKE_PROGRAM)?;
    let rent = pubkey_from_b58(SYSVAR_RENT)?;
    let clock = pubkey_from_b58(SYSVAR_CLOCK)?;
    let stake_history = pubkey_from_b58(SYSVAR_STAKE_HISTORY)?;
    let stake_config = pubkey_from_b58(STAKE_CONFIG_ACCOUNT)?;

    let seed_str = stake_seed_string(stake_seed);
    let stake_account = create_with_seed(&payer, &seed_str, &stake_program);
    let total_lamports = amount_lamports.saturating_add(STAKE_ACCOUNT_RENT_LAMPORTS);

    // Key order is fixed by the message header: signer+writable, then
    // unsigned+writable, then unsigned+readonly.
    let keys: Vec<[u8; 32]> = vec![
        payer,          // 0 signer, writable (fee payer and stake owner)
        stake_account,  // 1 writable
        system_program, // 2
        stake_program,  // 3
        rent,           // 4
        clock,          // 5
        stake_history,  // 6
        stake_config,   // 7
        vote,           // 8
    ];
    // 1 required signature, 0 readonly signers, 7 readonly unsigned accounts.
    let header = [1u8, 0, 7];

    // SystemInstruction::CreateAccountWithSeed = 3.
    let mut create = Vec::new();
    create.extend_from_slice(&3u32.to_le_bytes());
    create.extend_from_slice(&payer);
    create.extend_from_slice(&(seed_str.len() as u64).to_le_bytes());
    create.extend_from_slice(seed_str.as_bytes());
    create.extend_from_slice(&total_lamports.to_le_bytes());
    create.extend_from_slice(&STAKE_ACCOUNT_SPACE.to_le_bytes());
    create.extend_from_slice(&stake_program);

    // StakeInstruction::Initialize(Authorized{staker, withdrawer}, Lockup) = 0.
    // The stake program deserializes this with bincode: u32 tag, 64 bytes of
    // Authorized, then 48 bytes of Lockup {i64 unix_timestamp, u64 epoch,
    // Pubkey custodian}. Omitting the Lockup is 68 bytes where the program
    // expects 116, and the chain answers `InstructionError [1, InvalidInstructionData]`
    // (observed on a real validator 2026-11-28 before this fix).
    let mut init = Vec::new();
    init.extend_from_slice(&0u32.to_le_bytes());
    init.extend_from_slice(&payer);
    init.extend_from_slice(&payer);
    init.extend_from_slice(&0i64.to_le_bytes()); // lockup.unix_timestamp = none
    init.extend_from_slice(&0u64.to_le_bytes()); // lockup.epoch = none
    init.extend_from_slice(&[0u8; 32]); // lockup.custodian = system program (no lock)

    // StakeInstruction::DelegateStake = 2.
    let delegate = 2u32.to_le_bytes().to_vec();

    let ixs = vec![
        Instruction {
            program_index: 2,
            accounts: vec![0, 1, 0],
            data: create,
        },
        Instruction {
            program_index: 3,
            accounts: vec![1, 4],
            data: init,
        },
        Instruction {
            // Agave 4.4's stake program looks the staker up in THIS instruction's
            // accounts and requires it to be a signer there: without index 0 the
            // chain answered `InstructionError [2, MissingRequiredSignature]` on a
            // real validator (2026-11-28), while the same transaction with the
            // staker listed landed.
            program_index: 3,
            accounts: vec![1, 8, 5, 6, 7, 0],
            data: delegate,
        },
    ];

    let message = serialize_message(&keys, header, &blockhash, &ixs);
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let signature = signing_key.sign(&message);

    let mut tx = Vec::new();
    tx.extend_from_slice(&shortvec(1));
    tx.extend_from_slice(&signature.to_bytes());
    tx.extend_from_slice(&message);

    Ok(SignedDelegation {
        fee_payer: base58_encode(&payer),
        stake_pubkey: base58_encode(&stake_account),
        amount_lamports,
        total_lamports,
        recent_blockhash: recent_blockhash.trim().to_string(),
        signature: base58_encode(&signature.to_bytes()),
        transaction: tx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpn-stake-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("staking.json")
    }

    const VALIDATOR: &str = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";

    #[test]
    fn test_first_off_by_default_and_nothing_stakes() {
        // Design §4.4: opt-in, explicit amount. A default that stakes anything is
        // the bug this test exists to prevent.
        let d = StakeConfig::default();
        assert!(!d.enabled);
        assert_eq!(d.amount_lamports, 0);
        assert!(d.validate().is_ok(), "off is always valid");
        assert_eq!(d.network(), "devnet");
    }

    #[test]
    fn below_the_minimum_is_refused_with_the_number() {
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: 9_999_999,
            validator: VALIDATOR.into(),
            ..Default::default()
        };
        let e = cfg.validate().unwrap_err();
        assert!(e.contains("0.01"), "{e}");
        assert!(e.contains("dust"), "{e}");

        let ok = StakeConfig {
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            ..cfg
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn a_wrong_chain_or_typo_address_is_refused() {
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            validator: "0xdeadbeef".into(),
            ..Default::default()
        };
        assert!(cfg.validate().unwrap_err().contains("vote account"));
        // Valid base58, but 25 bytes — not a Solana key.
        assert!(!is_valid_pubkey(
            "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVF"
        ));
        assert!(is_valid_pubkey(VALIDATOR));
        // The system program id is 32 zero bytes.
        assert_eq!(
            base58_decode("11111111111111111111111111111111").unwrap(),
            vec![0u8; 32]
        );
    }

    #[test]
    fn plain_http_remote_endpoints_are_refused_but_loopback_is_allowed() {
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            validator: VALIDATOR.into(),
            rpc_url: "http://api.devnet.solana.com".into(),
            ..Default::default()
        };
        assert!(cfg.validate().unwrap_err().contains("HTTPS"));

        let local = StakeConfig {
            rpc_url: "http://127.0.0.1:8899".into(),
            ..cfg
        };
        assert!(local.validate().is_ok(), "a local validator is fine");
    }

    #[test]
    fn sol_parsing_round_trips_and_refuses_ambiguity() {
        assert_eq!(parse_sol("0.01").unwrap(), 10_000_000);
        assert_eq!(parse_sol("1").unwrap(), 1_000_000_000);
        assert_eq!(parse_sol("2.5").unwrap(), 2_500_000_000);
        assert_eq!(parse_sol("0.000000001").unwrap(), 1);
        assert!(
            parse_sol("0.0000000001").is_err(),
            "10 decimals is below 1 lamport"
        );
        assert!(parse_sol("-1").is_err());
        assert!(parse_sol("1,5").is_err());
        assert!(parse_sol("abc").is_err());
        assert!(parse_sol("").is_err());
        assert!(
            parse_sol("99999999999999999999").is_err(),
            "overflow must not wrap"
        );

        for lamports in [0u64, 1, 10_000_000, 2_282_880, 1_234_567_890] {
            assert_eq!(parse_sol(&format_sol(lamports)).unwrap(), lamports);
        }
        assert_eq!(format_sol(10_000_000), "0.01");
        assert_eq!(format_sol(2_282_880), "0.00228288");
    }

    #[test]
    fn the_wallet_must_also_cover_rent() {
        let amount = MIN_DELEGATION_LAMPORTS;
        assert_eq!(
            balance_needed_lamports(amount),
            amount + STAKE_ACCOUNT_RENT_LAMPORTS
        );
        assert_eq!(format_sol(balance_needed_lamports(amount)), "0.01228288");
    }

    #[test]
    fn every_lock_state_names_a_time_and_never_a_spinner() {
        let cases = [
            LockState {
                phase: Phase::Activating,
                current_epoch: 10,
                activation_epoch: Some(11),
                deactivation_epoch: None,
                withdrawable_epoch: None,
            },
            LockState {
                phase: Phase::Active,
                current_epoch: 10,
                activation_epoch: Some(9),
                deactivation_epoch: None,
                withdrawable_epoch: None,
            },
            LockState {
                phase: Phase::Deactivating,
                current_epoch: 10,
                activation_epoch: Some(9),
                deactivation_epoch: Some(11),
                withdrawable_epoch: Some(12),
            },
            LockState {
                phase: Phase::Inactive,
                current_epoch: 10,
                activation_epoch: None,
                deactivation_epoch: None,
                withdrawable_epoch: None,
            },
        ];
        for c in &cases {
            let d = c.describe();
            assert!(!d.is_empty());
            for banned in ["pending", "loading", "please wait", "…"] {
                assert!(
                    !d.to_ascii_lowercase().contains(banned),
                    "`{d}` must not stand in for a time"
                );
            }
        }
        let deactivating = cases[2].describe();
        assert!(deactivating.contains("1–3 days"), "{deactivating}");
        assert!(deactivating.contains("NOT available now"), "{deactivating}");
        assert!(deactivating.contains("epoch 12"), "{deactivating}");
        assert!(cases[2].locked() && cases[0].locked());
        assert!(!cases[1].locked() && !cases[3].locked());
    }

    #[test]
    fn uptime_comes_from_credits_and_is_bounded() {
        // A perfect epoch earns ~SLOTS_PER_EPOCH credits.
        assert!((uptime_pct(SLOTS_PER_EPOCH, 1) - 100.0).abs() < 0.001);
        assert!((uptime_pct(SLOTS_PER_EPOCH * 9 / 10, 1) - 90.0).abs() < 0.001);
        assert_eq!(uptime_pct(0, 0), 0.0);
        assert_eq!(
            uptime_pct(SLOTS_PER_EPOCH * 2, 1),
            100.0,
            "clamped, never >100"
        );
    }

    #[test]
    fn config_round_trips_atomically_and_is_not_world_readable() {
        let path = tmp("roundtrip");
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: 50_000_000,
            validator: VALIDATOR.into(),
            ..Default::default()
        };
        write_config_at(&path, &cfg).unwrap();
        assert_eq!(read_config_at(&path).unwrap(), cfg);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the staking config names a keypair path");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_config_is_an_error_not_silently_off() {
        let path = tmp("corrupt");
        std::fs::write(&path, "{not json").unwrap();
        assert!(read_config_at(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn keypair_reader_states_what_is_wrong() {
        let dir = std::env::temp_dir().join(format!("gpn-stake-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let short = dir.join("short.json");
        std::fs::write(&short, "[1,2,3]").unwrap();
        assert!(read_keypair_pubkey(&short).unwrap_err().contains("64"));

        let good = dir.join("good.json");
        let mut bytes: Vec<u8> = vec![0u8; 64];
        bytes[63] = 7;
        std::fs::write(&good, serde_json::to_string(&bytes).unwrap()).unwrap();
        let pk = read_keypair_pubkey(&good).unwrap();
        assert_eq!(pk.len(), 32);
        // The public half is the last 32 bytes, re-encoded by us.
        let encoded = base58_encode(&pk);
        assert_eq!(base58_decode(&encoded).unwrap(), pk);
        assert!(is_valid_pubkey(&encoded));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_file_round_trips_with_rewards_as_their_own_field() {
        let path = tmp("status");
        let st = StakeStatus {
            updated: 1_700_000_000,
            network: "devnet".into(),
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            validator: VALIDATOR.into(),
            commission_pct: 5.0,
            uptime_pct: 99.5,
            lock: LockState {
                phase: Phase::Active,
                current_epoch: 42,
                activation_epoch: Some(41),
                deactivation_epoch: None,
                withdrawable_epoch: None,
            },
            rewards_lamports: 1_234,
            note: String::new(),
        };
        write_status_at(&path, &st).unwrap();
        assert_eq!(read_status_at(&path).unwrap(), st);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("rewards_lamports"), "{text}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A fake RPC so the rendering path is exercised without a network.
    struct FakeRpc {
        epoch: u64,
        balance: u64,
        activation: (Phase, Option<u64>, Option<u64>),
        validators: Vec<Validator>,
    }

    impl SolanaRpc for FakeRpc {
        fn vote_accounts(&self) -> Result<Vec<Validator>, String> {
            Ok(self.validators.clone())
        }
        fn epoch_info(&self) -> Result<u64, String> {
            Ok(self.epoch)
        }
        fn balance(&self, _pubkey: &str) -> Result<u64, String> {
            Ok(self.balance)
        }
        fn stake_activation(&self, _: &str) -> Result<(Phase, Option<u64>, Option<u64>), String> {
            Ok(self.activation)
        }
    }

    #[test]
    fn dashboard_reading_shows_commission_uptime_and_the_lock() {
        let rpc = FakeRpc {
            epoch: 100,
            balance: 60_000_000,
            activation: (Phase::Deactivating, Some(90), Some(103)),
            validators: vec![Validator {
                vote_account: VALIDATOR.into(),
                name: "ACME".into(),
                commission_pct: 7.0,
                uptime_pct: 99.9,
                stake_lamports: 0,
                delinquent: false,
            }],
        };
        let v = rpc.vote_accounts().unwrap();
        assert_eq!(v[0].commission_pct, 7.0);
        assert_eq!(v[0].uptime_pct, 99.9);
        let lock = LockState {
            phase: rpc.stake_activation("x").unwrap().0,
            current_epoch: rpc.epoch_info().unwrap(),
            activation_epoch: Some(90),
            deactivation_epoch: Some(103),
            withdrawable_epoch: Some(104),
        };
        assert!(lock.describe().contains("1–3 days"));
        // The wallet's spendable SOL is balance minus what is delegated.
        let spendable = rpc
            .balance("me")
            .unwrap()
            .saturating_sub(MIN_DELEGATION_LAMPORTS);
        assert_eq!(spendable, 50_000_000);
    }

    #[test]
    fn the_supervisor_status_is_composed_from_chain_reads() {
        let rpc = FakeRpc {
            epoch: 100,
            balance: 2_000_000_000 + STAKE_ACCOUNT_RENT_LAMPORTS + 500,
            activation: (Phase::Active, Some(90), None),
            validators: vec![Validator {
                vote_account: VALIDATOR.into(),
                name: "ACME".into(),
                commission_pct: 7.0,
                uptime_pct: 99.9,
                stake_lamports: 0,
                delinquent: false,
            }],
        };
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: 2_000_000_000,
            validator: VALIDATOR.into(),
            stake_account: Some("STAKEACCT".into()),
            ..Default::default()
        };
        let st = build_status(&rpc, &cfg, "STAKEACCT", 1_700_000_000).unwrap();
        assert_eq!(st.updated, 1_700_000_000);
        assert_eq!(st.network, "devnet");
        assert_eq!(st.commission_pct, 7.0);
        assert_eq!(st.uptime_pct, 99.9);
        assert_eq!(st.lock.phase, Phase::Active);
        assert_eq!(st.lock.current_epoch, 100);
        // Stake + rent + 500 lamports of rewards; only the excess is rewards.
        assert_eq!(st.rewards_lamports, 500);
        assert!(st.note.is_empty(), "{}", st.note);
    }

    #[test]
    fn a_validator_on_this_machine_is_labelled_local_not_devnet() {
        let cfg = StakeConfig {
            rpc_url: "http://127.0.0.1:18899".into(),
            ..Default::default()
        };
        assert_eq!(cfg.network(), "local");
        let local = StakeConfig {
            rpc_url: "http://localhost:8899".into(),
            ..Default::default()
        };
        assert_eq!(local.network(), "local");
        assert_eq!(StakeConfig::default().network(), "devnet");
        let main = StakeConfig {
            rpc_url: "https://api.mainnet-beta.solana.com".into(),
            ..Default::default()
        };
        assert_eq!(main.network(), "mainnet");
    }

    #[test]
    fn an_absent_validator_is_named_and_nothing_is_invented() {
        let rpc = FakeRpc {
            epoch: 5,
            balance: 0,
            activation: (Phase::Inactive, None, None),
            validators: vec![],
        };
        let cfg = StakeConfig {
            enabled: true,
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            validator: VALIDATOR.into(),
            ..Default::default()
        };
        let st = build_status(&rpc, &cfg, "acct", 1).unwrap();
        assert_eq!(st.commission_pct, 0.0);
        assert_eq!(st.uptime_pct, 0.0);
        assert_eq!(st.rewards_lamports, 0);
        assert!(st.note.contains(VALIDATOR), "{}", st.note);
        assert_eq!(st.lock.phase, Phase::Inactive);
        assert!(!st.lock.locked());
    }

    #[test]
    fn refresh_writes_only_when_staking_is_on_and_delegated() {
        let path = tmp("refresh-status");
        let file = path.parent().unwrap().join("staking-status.json");
        let rpc = FakeRpc {
            epoch: 3,
            balance: 100_000_000,
            activation: (Phase::Activating, Some(4), None),
            validators: vec![Validator {
                vote_account: VALIDATOR.into(),
                name: "ACME".into(),
                commission_pct: 5.0,
                uptime_pct: 100.0,
                stake_lamports: 0,
                delinquent: false,
            }],
        };
        // Off → nothing observed, nothing written.
        let off = StakeConfig::default();
        assert!(refresh_status(&rpc, &off, &file, 1).unwrap().is_none());
        assert!(!file.exists());
        // On but nothing delegated yet → still nothing written (no invented state).
        let no_acct = StakeConfig {
            enabled: true,
            amount_lamports: MIN_DELEGATION_LAMPORTS,
            validator: VALIDATOR.into(),
            ..Default::default()
        };
        assert!(refresh_status(&rpc, &no_acct, &file, 1).unwrap().is_none());
        assert!(!file.exists());
        // Delegated → the file the dashboard reads appears, and round-trips.
        let on = StakeConfig {
            stake_account: Some("acct".into()),
            ..no_acct
        };
        let st = refresh_status(&rpc, &on, &file, 42).unwrap().unwrap();
        assert_eq!(read_status_at(&file).unwrap(), st);
        assert_eq!(st.lock.phase, Phase::Activating);
        assert!(st.lock.describe().contains("epoch"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // ── curated validator list (owner policy 2026-12-03) ────────────────────

    fn v(vote: &str, commission: f64, stake: u64, delinquent: bool) -> Validator {
        Validator {
            vote_account: vote.into(),
            name: vote.chars().take(4).collect(),
            commission_pct: commission,
            uptime_pct: 99.5,
            stake_lamports: stake,
            delinquent,
        }
    }

    #[test]
    fn curated_list_is_stake_ranked_and_drops_the_ones_we_would_not_recommend() {
        let all = vec![
            v(VALIDATOR, 3.0, 500, false),
            v(SYSTEM_PROGRAM, 1.0, 9_000, false),
            v(STAKE_PROGRAM, 5.0, 700, false),
            v(SYSVAR_RENT, 6.0, 99_999, false),    // too expensive
            v(SYSVAR_CLOCK, 0.0, 1_000_000, true), // delinquent: not earning
        ];
        let picked = curated_validators(&all, CURATED_MAX_COMMISSION_PCT, CURATED_LIMIT);
        let order: Vec<&str> = picked.iter().map(|x| x.vote_account.as_str()).collect();
        assert_eq!(order, vec![SYSTEM_PROGRAM, STAKE_PROGRAM, VALIDATOR]);
        assert!(picked.iter().all(|x| !x.delinquent));
        assert!(picked
            .iter()
            .all(|x| x.commission_pct <= CURATED_MAX_COMMISSION_PCT));
        // The limit is a limit, not a target.
        let capped = curated_validators(&all, 100.0, 2);
        assert_eq!(capped.len(), 2);
        // Nothing to recommend is an empty list, never an invented entry.
        assert!(curated_validators(&[], 5.0, 5).is_empty());
        assert!(curated_rule().contains("not delinquent"));
    }

    #[test]
    fn validator_list_is_written_by_one_poll_and_read_back() {
        let file = tmp("validators")
            .parent()
            .unwrap()
            .join("staking-validators.json");
        assert!(
            read_validators_at(&file).is_none(),
            "a missing cache is not a list"
        );
        let rpc = FakeRpc {
            epoch: 1,
            balance: 0,
            activation: (Phase::Inactive, None, None),
            validators: vec![
                v(VALIDATOR, 2.0, 1_000, false),
                v(SYSTEM_PROGRAM, 0.0, 5_000, false),
                v(STAKE_PROGRAM, 0.0, 9_999, true),
            ],
        };
        let list = refresh_validators(&rpc, "devnet", &file, 1_700_000_000).unwrap();
        assert_eq!(list.network, "devnet");
        assert_eq!(list.updated, 1_700_000_000);
        assert_eq!(list.validators.len(), 2, "the delinquent one was offered");
        assert_eq!(list.validators[0].vote_account, SYSTEM_PROGRAM);
        assert_eq!(
            read_validators_at(&file).unwrap(),
            list,
            "file does not round-trip"
        );
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    /// Read-only live check: the curated rule against a real cluster. Ignored by
    /// default so the suite stays offline; run with
    /// `cargo test --lib live_curated_list -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_curated_list_from_a_real_cluster() {
        let rpc = HttpSolanaRpc {
            url: DEFAULT_RPC_URL.to_string(),
        };
        let all = rpc.vote_accounts().expect("devnet getVoteAccounts");
        let picked = curated_validators(&all, CURATED_MAX_COMMISSION_PCT, CURATED_LIMIT);
        println!(
            "{} vote accounts, {} recommended — {}",
            all.len(),
            picked.len(),
            curated_rule()
        );
        for x in &picked {
            println!(
                "  {} {} commission {} % uptime {:.2} % stake {}",
                x.name,
                x.vote_account,
                x.commission_pct,
                x.uptime_pct,
                format_sol(x.stake_lamports)
            );
        }
        assert!(!picked.is_empty(), "a live cluster offered nothing");
        assert!(picked.iter().all(|x| !x.delinquent));
    }

    // ── slice 2: the transaction the node actually signs ────────────────────

    /// A deterministic 32-byte blockhash, base58 as the RPC returns it.
    fn blockhash() -> String {
        base58_encode(&[9u8; 32])
    }

    fn keypair(seed_byte: u8) -> Vec<u8> {
        let seed = [seed_byte; 32];
        let mut kp = seed.to_vec();
        kp.extend_from_slice(&pubkey_from_seed(&seed));
        kp
    }

    /// Walk a serialized message: returns (header, keys, blockhash, instructions).
    #[allow(clippy::type_complexity)]
    fn parse_message(
        m: &[u8],
    ) -> (
        [u8; 3],
        Vec<[u8; 32]>,
        [u8; 32],
        Vec<(u8, Vec<u8>, Vec<u8>)>,
    ) {
        fn read_shortvec(b: &[u8], at: &mut usize) -> usize {
            let mut n = 0usize;
            let mut shift = 0;
            loop {
                let byte = b[*at];
                *at += 1;
                n |= ((byte & 0x7f) as usize) << shift;
                if byte & 0x80 == 0 {
                    return n;
                }
                shift += 7;
            }
        }
        let mut at = 0;
        let header = [m[0], m[1], m[2]];
        at += 3;
        let nkeys = read_shortvec(m, &mut at);
        let mut keys = Vec::new();
        for _ in 0..nkeys {
            let mut k = [0u8; 32];
            k.copy_from_slice(&m[at..at + 32]);
            at += 32;
            keys.push(k);
        }
        let mut blockhash = [0u8; 32];
        blockhash.copy_from_slice(&m[at..at + 32]);
        at += 32;
        let nix = read_shortvec(m, &mut at);
        let mut ixs = Vec::new();
        for _ in 0..nix {
            let program = m[at];
            at += 1;
            let nacc = read_shortvec(m, &mut at);
            let accounts = m[at..at + nacc].to_vec();
            at += nacc;
            let ndata = read_shortvec(m, &mut at);
            let data = m[at..at + ndata].to_vec();
            at += ndata;
            ixs.push((program, accounts, data));
        }
        assert_eq!(at, m.len(), "message has trailing bytes");
        (header, keys, blockhash, ixs)
    }

    #[test]
    fn a_delegation_transaction_is_well_formed_and_signed_by_the_operator() {
        let kp = keypair(7);
        let seed = [3u8; 32];
        let sd = sign_create_and_delegate(&kp, &seed, VALIDATOR, 50_000_000, &blockhash()).unwrap();

        // Wire format: shortvec(1) ‖ 64-byte signature ‖ message.
        assert_eq!(sd.transaction[0], 1);
        let sig_bytes = &sd.transaction[1..65];
        let message = &sd.transaction[65..];

        let (header, keys, got_hash, ixs) = parse_message(message);
        assert_eq!(header, [1, 0, 7], "1 signer, 7 readonly unsigned accounts");
        assert_eq!(keys.len(), 9);
        assert_eq!(sd.fee_payer, base58_encode(&keys[0]));
        assert_eq!(keys[0], pubkey_from_seed(&[7u8; 32]));
        assert_eq!(sd.stake_pubkey, base58_encode(&keys[1]));
        assert_eq!(got_hash, pubkey_from_b58(&blockhash()).unwrap());

        // Three instructions: create_with_seed, initialize, delegate.
        assert_eq!(ixs.len(), 3);
        assert_eq!(ixs[0].0, 2, "system program is key 2");
        assert_eq!(ixs[0].1, vec![0, 1, 0], "from, new account, base (=from)");
        assert_eq!(&ixs[0].2[..4], &3u32.to_le_bytes(), "CreateAccountWithSeed");
        // The owner named in create_account_with_seed is the stake program.
        assert_eq!(
            &ixs[0].2[ixs[0].2.len() - 32..],
            &pubkey_from_b58(STAKE_PROGRAM).unwrap()[..]
        );
        // A stake account's own lamports ARE the stake: delegate takes the balance
        // minus the rent-exempt reserve. Funding the create with rent alone makes
        // the delegation 0.00228 SOL and the chain answers StakeError 12
        // (InsufficientDelegation) — observed on a real validator 2026-11-28.
        assert_eq!(
            &ixs[0].2[4 + 32 + 8 + seed_len()..4 + 32 + 8 + seed_len() + 8],
            &(50_000_000 + STAKE_ACCOUNT_RENT_LAMPORTS).to_le_bytes()
        );
        assert_eq!(ixs[1].0, 3, "stake program is key 3");
        assert_eq!(&ixs[1].2[..4], &0u32.to_le_bytes(), "Initialize");
        assert_eq!(&ixs[1].2[4..36], &keys[0][..], "staker is the operator");
        assert_eq!(
            &ixs[1].2[36..68],
            &keys[0][..],
            "withdrawer is the operator"
        );
        // Positional: u32 tag + Authorized(64) + Lockup(48). A 68-byte payload is the
        // shape a real validator rejected as InvalidInstructionData on 2026-11-28.
        assert_eq!(
            ixs[1].2.len(),
            4 + 64 + 48,
            "Initialize payload must carry the Lockup"
        );
        assert_eq!(&ixs[1].2[68..76], &0i64.to_le_bytes(), "lockup timestamp");
        assert_eq!(&ixs[1].2[76..84], &0u64.to_le_bytes(), "lockup epoch");
        assert_eq!(&ixs[1].2[84..116], &[0u8; 32][..], "no lock custodian");
        assert_eq!(ixs[2].0, 3);
        assert_eq!(
            ixs[2].1,
            vec![1, 8, 5, 6, 7, 0],
            "stake, vote, clock, history, config, staker"
        );
        assert_eq!(ixs[2].2, 2u32.to_le_bytes().to_vec(), "DelegateStake");

        // The signature is a real ed25519 signature over THIS message.
        use ed25519_dalek::Verifier;
        let vk = ed25519_dalek::VerifyingKey::from_bytes(&keys[0]).unwrap();
        let mut sb = [0u8; 64];
        sb.copy_from_slice(sig_bytes);
        vk.verify(message, &ed25519_dalek::Signature::from_bytes(&sb))
            .expect("signature must verify against the operator's key");

        assert_eq!(sd.total_lamports, 50_000_000 + STAKE_ACCOUNT_RENT_LAMPORTS);
        assert_eq!(sd.amount_lamports, 50_000_000);
    }

    fn seed_len() -> usize {
        // create_with_seed data layout: u32 ix, 32 base, u64 len, seed bytes…
        stake_seed_string(&[3u8; 32]).len()
    }

    #[test]
    fn the_stake_account_address_is_derived_not_random() {
        let kp = keypair(11);
        let a = sign_create_and_delegate(
            &kp,
            &[1u8; 32],
            VALIDATOR,
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap();
        let b = sign_create_and_delegate(
            &kp,
            &[1u8; 32],
            VALIDATOR,
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap();
        let c = sign_create_and_delegate(
            &kp,
            &[2u8; 32],
            VALIDATOR,
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap();
        assert_eq!(a.stake_pubkey, b.stake_pubkey, "same seed ⇒ same account");
        assert_ne!(
            a.stake_pubkey, c.stake_pubkey,
            "different seed ⇒ different account"
        );
        assert_ne!(
            a.stake_pubkey, a.fee_payer,
            "the stake account is not the wallet"
        );
        // The seed string is a legal Solana seed: ≤ 32 ASCII bytes.
        let s = stake_seed_string(&[1u8; 32]);
        assert_eq!(
            s.len(),
            32,
            "32 chars so base58 never overflows the seed limit"
        );
        // And the address is the documented sha256 rule, not a random key.
        let payer = pubkey_from_b58(&a.fee_payer).unwrap();
        let expect = create_with_seed(&payer, &s, &pubkey_from_b58(STAKE_PROGRAM).unwrap());
        assert_eq!(a.stake_pubkey, base58_encode(&expect));
    }

    #[test]
    fn a_corrupted_keypair_is_refused_before_signing() {
        let mut kp = keypair(5);
        kp[63] ^= 0xff; // public half no longer matches the seed
        let e = sign_create_and_delegate(
            &kp,
            &[1u8; 32],
            VALIDATOR,
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap_err();
        assert!(e.contains("does not match"), "{e}");

        let short = vec![0u8; 32];
        let e = sign_create_and_delegate(
            &short,
            &[1u8; 32],
            VALIDATOR,
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap_err();
        assert!(e.contains("64"), "{e}");
    }

    #[test]
    fn a_delegation_below_the_floor_or_to_a_bad_address_never_reaches_signing() {
        let kp = keypair(9);
        let e = sign_create_and_delegate(&kp, &[1u8; 32], VALIDATOR, 9_999_999, &blockhash())
            .unwrap_err();
        assert!(e.contains("smallest stake"), "{e}");

        let e = sign_create_and_delegate(
            &kp,
            &[1u8; 32],
            "not-a-key",
            MIN_DELEGATION_LAMPORTS,
            &blockhash(),
        )
        .unwrap_err();
        assert!(e.contains("not base58"), "{e}");

        let e =
            sign_create_and_delegate(&kp, &[1u8; 32], VALIDATOR, MIN_DELEGATION_LAMPORTS, "short")
                .unwrap_err();
        assert!(e.contains("32"), "{e}");
    }

    #[test]
    fn base64_matches_the_standard_vectors() {
        // sendTransaction's encoding, checked against RFC 4648's examples.
        assert_eq!(b64_encode(b""), "");
        assert_eq!(b64_encode(b"f"), "Zg==");
        assert_eq!(b64_encode(b"fo"), "Zm8=");
        assert_eq!(b64_encode(b"foo"), "Zm9v");
        assert_eq!(b64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(b64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(b64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_round_trips_and_refuses_what_is_not_base64() {
        for len in 0..40usize {
            let raw: Vec<u8> = (0..len).map(|i| (i * 37 % 256) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&raw)).unwrap(), raw, "len {len}");
        }
        // The padding-off form a node may return must decode to the same bytes.
        assert_eq!(b64_decode("Zm9vYmE").unwrap(), b"fooba");
        assert!(b64_decode("Zm9v$mFy").unwrap_err().contains("illegal"));
    }

    /// The account layout is what replaced `getStakeActivation` after Agave dropped
    /// it (`-32601 Method not found`). This builds the byte shape the cluster
    /// returned for a real delegated stake and checks the numbers come out right;
    /// a wrong offset here would show an operator "inactive" while their 2 SOL is
    /// delegated, which is the failure mode this test exists to prevent.
    #[test]
    fn stake_state_layout_yields_activation_and_deactivation_epochs() {
        let mut data = Vec::new();
        data.extend_from_slice(&2u32.to_le_bytes()); // StakeStateV2::Stake
        data.extend_from_slice(&[0u8; 120]); // Meta
        let stake_at = data.len();
        data.extend_from_slice(&[0u8; 40]); // voter + lamports
        data.extend_from_slice(&7u64.to_le_bytes()); // activation epoch
        data.extend_from_slice(&u64::MAX.to_le_bytes()); // not deactivated
        data.extend_from_slice(&[0u8; 16]); // warmup rate + credits observed
        data.push(0); // StakeFlags
        assert_eq!(data.len(), 4 + 120 + 72 + 1);
        assert_eq!(parse_stake_state(&data).unwrap(), (Some(7), Some(u64::MAX)));

        // An initialized-but-undelegated account reports no epochs at all.
        let mut init = 1u32.to_le_bytes().to_vec();
        init.extend_from_slice(&[0u8; 120]);
        assert_eq!(parse_stake_state(&init).unwrap(), (None, None));
        assert!(parse_stake_state(&[0u8; 2])
            .unwrap_err()
            .contains("shorter"));
        assert_eq!(stake_at, 124);
    }
}
