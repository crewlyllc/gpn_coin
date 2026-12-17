//! gpn_wallet — a lightweight, **node-free** GPN wallet.
//!
//! Lets an AI user / trader create, hold and move GPN **without running a full
//! GPN node**: an ML-DSA-65 post-quantum wallet by default (row 431; `--legacy`
//! makes the old sr25519 mnemonic wallet), an optional JSON keystore, balance
//! reads and signed transfers, plus raw signing so a client can authorize
//! off-chain job payments. The only network touch is a plain RPC endpoint (a
//! public access point / node); keygen/address/sign are pure-local and need no
//! connection at all.
//!
//! Standard Substrate key derivation for sr25519 ⇒ the address is interoperable
//! with any Substrate wallet (Polkadot.js, subkey, …); a PQ address is the
//! hashed off-curve account `blake2_256("PQA" || scheme || salt || pk)`.
//!
//! Usage:
//!   gpn_wallet keygen [--out <file>] [--legacy] [--words N] [--password <pw>]
//!   gpn_wallet address  <keystore.json|mnemonic|//URI> [--password <pw>]
//!   gpn_wallet balance  [<endpoint>] [<ss58|0xhex|keystore.json|//URI>] [--password <pw>]
//!     with no arguments it reads the local node and the local keystore.
//!   gpn_wallet send     <endpoint> <keystore.json|mnemonic|//URI> <dest-ss58|0xhex> <amount_gpn> [--password <pw>]
//!   gpn_wallet sign     <keystore.json|mnemonic|//URI> <message> [--hex] [--password <pw>]
//!
//! Env fallbacks: ENDPOINT (default `ws://127.0.0.1:9944`), GPN_WALLET_PASSWORD.
//!
//! `keygen`/`address`/`sign` are fully offline. `balance`/`send` use the given
//! RPC endpoint (`ws://` or `wss://`); the chain stays the escrow/settlement
//! layer, the wallet just talks to any node/access-point.

use gpn_agent::chain::signer;
use sp_core::crypto::{Pair, Ss58Codec};
use sp_core::sr25519;
use std::path::Path;
use std::str::FromStr;
use subxt::dynamic::Value;
use subxt::tx::Signer as _;
use subxt::utils::AccountId32;

const GPN_UNITS: f64 = 1_000_000_000_000.0;

/// The node every install runs locally; a bare `balance` uses it.
const DEFAULT_ENDPOINT: &str = "ws://127.0.0.1:9944";

/// `~/x` → the caller's home (the node does the same for `GPN_BASE_PATH`).
fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    }
    p.to_string()
}

/// A parsed wallet source: an mnemonic (or dev/derivation URI) + optional
/// password, optionally persisted in a JSON keystore.
#[derive(Debug, Clone, PartialEq)]
struct Keystore {
    address: String,
    mnemonic: String,
    crypto: String,
}

fn keystore_from_pair(pair: &sr25519::Pair, mnemonic: &str) -> Keystore {
    Keystore {
        address: pair.public().to_ss58check(),
        mnemonic: mnemonic.to_string(),
        crypto: "sr25519".to_string(),
    }
}

/// Serialize a keystore as pretty JSON (mnemonic is the secret — the caller
/// writes it 0600).
fn keystore_to_json(ks: &Keystore) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "address": ks.address,
        "crypto": ks.crypto,
        "mnemonic": ks.mnemonic,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// Parse a keystore JSON document (fields `address`/`crypto`/`mnemonic`).
fn keystore_from_json(raw: &str) -> Result<Keystore, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid keystore JSON: {e}"))?;
    let mnemonic = v
        .get("mnemonic")
        .and_then(|m| m.as_str())
        .ok_or("keystore missing `mnemonic`")?
        .to_string();
    let crypto = v
        .get("crypto")
        .and_then(|c| c.as_str())
        .unwrap_or("sr25519")
        .to_string();
    let address = v
        .get("address")
        .and_then(|a| a.as_str())
        .unwrap_or("")
        .to_string();
    Ok(Keystore {
        address,
        mnemonic,
        crypto,
    })
}

/// Decide whether an argument names an existing keystore file. A literal
/// mnemonic (spaces) or a dev URI (`//Alice`) is never a path we try to open.
fn looks_like_path(arg: &str) -> bool {
    arg.ends_with(".json") || arg.contains('/') || arg.contains('\\') || Path::new(arg).is_file()
}

/// Resolve a wallet source (file path | mnemonic | dev URI) into an sr25519 pair.
/// `password` is the optional Substrate SURI password.
fn load_pair(source: &str, password: Option<&str>) -> Result<sr25519::Pair, String> {
    let secret = if looks_like_path(source) && Path::new(source).is_file() {
        let raw = std::fs::read_to_string(source)
            .map_err(|e| format!("cannot read keystore '{source}': {e}"))?;
        keystore_from_json(&raw)?.mnemonic
    } else {
        source.to_string()
    };
    sr25519::Pair::from_string(&secret, password)
        .map_err(|e| format!("invalid wallet source '{}': {:?}", source, e))
}

/// Normalize a destination (ss58 or 0x-hex) into 32 raw bytes.
fn parse_dest(raw: &str) -> Result<[u8; 32], String> {
    let t = raw.trim();
    if t.starts_with("0x") || t.starts_with("0X") {
        let body = &t[2..];
        if body.len() != 64 {
            return Err(format!("hex address must be 64 chars (got {})", body.len()));
        }
        let bytes = hex::decode(body).map_err(|e| format!("invalid hex: {e}"))?;
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        Ok(out)
    } else {
        let acct = AccountId32::from_str(t).map_err(|e| format!("invalid ss58 '{t}': {e}"))?;
        Ok(acct.0)
    }
}

fn gpn_to_raw(amount_gpn: f64) -> Result<u128, String> {
    if !amount_gpn.is_finite() || amount_gpn <= 0.0 {
        return Err(format!(
            "amount must be a positive number (got {amount_gpn})"
        ));
    }
    Ok((amount_gpn * GPN_UNITS) as u128)
}

#[allow(dead_code)]
fn raw_to_gpn(raw: u128) -> f64 {
    raw as f64 / GPN_UNITS
}

/// Pop `--password <pw>` (or env) and the `--hex` flag out of an arg list,
/// leaving positional args in order.
fn extract_flags(args: &[String]) -> (Vec<String>, Option<String>, bool) {
    let mut positional = Vec::new();
    let mut password = std::env::var("GPN_WALLET_PASSWORD").ok();
    let mut hex_mode = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--password" | "-p" => {
                if let Some(v) = args.get(i + 1) {
                    password = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--hex" => {
                hex_mode = true;
                i += 1;
            }
            _ => {
                positional.push(args[i].clone());
                i += 1;
            }
        }
    }
    (positional, password, hex_mode)
}

/// Write a keystore file owner-only (0600 on Unix) and say so.
fn write_keyfile(path: &str, contents: &str) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("cannot write keystore '{path}': {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    println!("  keystore: {path} (mode 0600)");
    Ok(())
}

/// Create a brand-new wallet. **ML-DSA-65 by default** (row 431): once the
/// runtime is spec 56+ a new account should be post-quantum without the user
/// having to choose a scheme; `--legacy` is the explicit opt-in to sr25519.
fn generate_wallet(out: Option<&str>, legacy: bool) -> Result<String, String> {
    if legacy {
        let (pair, phrase, _seed) = sr25519::Pair::generate_with_phrase(None);
        let ks = keystore_from_pair(&pair, &phrase);
        println!("🔑 New GPN wallet (sr25519 legacy)");
        println!("  address : {}", ks.address);
        println!("  hex     : 0x{}", hex::encode(pair.public().0));
        println!("  mnemonic: {}", ks.mnemonic);
        println!("  ⚠  the mnemonic IS the private key — back it up offline, never share it.");
        if let Some(path) = out {
            write_keyfile(path, &keystore_to_json(&ks))?;
        }
        Ok(ks.address)
    } else {
        let key = gpn_agent::pq::PqKey::generate()?;
        let address = gpn_agent::pq::ss58(&key.account);
        println!("🔐 New GPN wallet (ML-DSA-65 post-quantum)");
        println!("  address : {address}");
        println!("  hex     : 0x{}", hex::encode(key.account));
        println!(
            "  scheme  : ML-DSA-65 (id {}), off-curve salt {}",
            gpn_agent::pq::PQ_SCHEME_ML_DSA_65,
            key.salt
        );
        println!("  ⚠  the keystore seed IS the private key — back it up offline, never share it.");
        if let Some(path) = out {
            write_keyfile(path, &gpn_agent::pq::pq_keystore_json(&key))?;
        }
        Ok(address)
    }
}

fn cmd_keygen(args: &[String]) -> Result<(), String> {
    let mut out: Option<String> = None;
    let mut words: usize = 12;
    let mut legacy = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => {
                out = args.get(i + 1).cloned();
                i += 2;
            }
            "--words" => {
                words = args.get(i + 1).and_then(|w| w.parse().ok()).unwrap_or(12);
                i += 2;
            }
            "--legacy" => {
                legacy = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    // sp-core's `generate_with_phrase` emits a 12-word phrase; document that
    // `--words` is accepted for forward-compat (non-12 values fall back to 12).
    let _ = words;
    generate_wallet(out.as_deref(), legacy)?;
    Ok(())
}

/// The PQ key in a keystore file, if it is one (row 431: `keygen` now writes
/// a PQ keystore by default, so every source-taking command must accept it).
fn pq_source(source: &str) -> Result<Option<gpn_agent::pq::PqKey>, String> {
    if !(looks_like_path(source) && Path::new(source).is_file()) {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(source)
        .map_err(|e| format!("cannot read keystore '{source}': {e}"))?;
    let v: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if v.get("crypto").and_then(|c| c.as_str()) != Some("ml-dsa-65") {
        return Ok(None);
    }
    Ok(Some(gpn_agent::pq::pq_keystore_from_json(&raw)?))
}

fn cmd_address(args: &[String]) -> Result<(), String> {
    let (pos, password, _hex) = extract_flags(args);
    let source = pos
        .first()
        .ok_or("usage: address <keystore.json|mnemonic|//URI>")?;
    if let Some(key) = pq_source(source)? {
        println!("{}", gpn_agent::pq::ss58(&key.account));
        return Ok(());
    }
    let pair = load_pair(source, password.as_deref())?;
    println!("{}", pair.public().to_ss58check());
    Ok(())
}

/// Where `balance` should read from, in the shortest form an operator can
/// type (item #211 (c)):
///
///   `gpn_wallet balance`                  → local node + local keystore
///   `gpn_wallet balance <addr|keystore>`  → local node
///   `gpn_wallet balance <endpoint> <who>` → as given
///
/// A single positional that contains `://` is an endpoint (an address never
/// does), so the old two-argument form keeps working unchanged.
fn balance_targets(
    pos: &[String],
    env_endpoint: Option<String>,
    default_keystore: &Path,
) -> Result<(String, String), String> {
    let local = || {
        env_endpoint
            .clone()
            .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string())
    };
    match pos.len() {
        0 => {
            let ks = default_keystore.display().to_string();
            if !default_keystore.is_file() {
                return Err(format!(
                    "no keystore at {ks} — run `gpn_node --ensure-wallet` on the node's own \
                     machine, or pass a keystore/address: \
                     `gpn_wallet balance <ss58|keystore.json>`"
                ));
            }
            Ok((local(), ks))
        }
        1 => {
            let only = pos[0].clone();
            if only.contains("://") {
                Ok((only, default_keystore.display().to_string()))
            } else {
                Ok((local(), only))
            }
        }
        _ => Ok((pos[0].clone(), pos[1].clone())),
    }
}

/// The local keystore a bare `gpn_wallet balance` reads: `<base>/keystore.json`,
/// with `GPN_BASE_PATH` honoured exactly as the node honours it.
fn default_keystore_path() -> std::path::PathBuf {
    let base = std::env::var("GPN_BASE_PATH")
        .ok()
        .map(|s| std::path::PathBuf::from(expand_tilde(&s)))
        .unwrap_or_else(gpn_agent::firstrun::default_base_path);
    gpn_agent::firstrun::default_keystore_path(&base)
}

async fn cmd_balance(args: &[String]) -> Result<(), String> {
    let (pos, password, _hex) = extract_flags(args);
    let (endpoint, target) = balance_targets(
        &pos,
        std::env::var("ENDPOINT").ok(),
        &default_keystore_path(),
    )?;
    let target = target.as_str();

    // Resolve the queried address: a wallet source derives it; an ss58/hex is
    // taken as-is.
    let addr32: [u8; 32] = if let Some(key) = pq_source(target)? {
        key.account
    } else if looks_like_path(target) && Path::new(target).is_file() {
        load_pair(target, password.as_deref())?.public().0
    } else if target.starts_with("0x") || target.starts_with("0X") {
        parse_dest(target)?
    } else if target.starts_with("//") || target.split_whitespace().count() > 1 {
        // dev URI or mnemonic → derive
        load_pair(target, password.as_deref())?.public().0
    } else {
        parse_dest(target)?
    };
    let ss58 = sr25519::Public::from_raw(addr32).to_ss58check();

    let client = gpn_agent::chain::ChainClient::new(&endpoint)
        .await
        .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
    let info = client
        .get_account_info(&ss58)
        .await
        .map_err(|e| format!("balance read failed: {e}"))?;
    println!("{ss58}");
    println!("  free balance: {:.6} GPN", info.balance);
    Ok(())
}

async fn cmd_send(args: &[String]) -> Result<(), String> {
    let (pos, password, _hex) = extract_flags(args);
    let endpoint = pos
        .first()
        .cloned()
        .or_else(|| std::env::var("ENDPOINT").ok())
        .unwrap_or_else(|| "ws://127.0.0.1:9944".to_string());
    let source = pos
        .get(1)
        .ok_or("usage: send <endpoint> <keystore|mnemonic|//URI> <dest> <amount_gpn>")?;
    let dest = pos.get(2).ok_or("missing <dest-ss58|0xhex>")?;
    let amount_gpn: f64 = pos
        .get(3)
        .ok_or("missing <amount_gpn>")?
        .parse()
        .map_err(|e| format!("bad amount: {e}"))?;

    let dest_bytes = parse_dest(dest)?;
    let amount_raw = gpn_to_raw(amount_gpn)?;

    // Row 431: a PQ keystore (the default from `keygen`) sends with the same
    // command — the user never chooses a scheme.
    if let Some(key) = pq_source(source)? {
        let from = gpn_agent::pq::ss58(&key.account);
        let client = signer::connect(&endpoint)
            .await
            .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
        let call = subxt::dynamic::tx(
            "Balances",
            "transfer_allow_death",
            vec![Value::from_bytes(dest_bytes), Value::u128(amount_raw)],
        );
        let call_data = client
            .tx()
            .call_data(&call)
            .map_err(|e| format!("cannot encode the transfer call: {e}"))?;
        let p = gpn_agent::pq::fetch_params(&endpoint, &key.account, None).await?;
        println!(
            "sending {amount_gpn} GPN from {from} → {dest} (nonce {}, ML-DSA-65)…",
            p.nonce
        );
        let xt = gpn_agent::pq::pq_call_extrinsic(&key, &call_data, &p);
        let hash = gpn_agent::pq::submit_extrinsic(&endpoint, &xt).await?;
        println!("✅ sent {amount_gpn} GPN → {dest} (tx {hash})");
        return Ok(());
    }

    let pair = load_pair(source, password.as_deref())?;
    let from = sr25519::Public::from_raw(pair.public().0).to_ss58check();
    let signer_obj = signer::Sr25519Signer::from_pair(pair);

    let client = signer::connect(&endpoint)
        .await
        .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
    let call = subxt::dynamic::tx(
        "Balances",
        "transfer_allow_death",
        vec![Value::from_bytes(dest_bytes), Value::u128(amount_raw)],
    );
    let nonce = signer::current_nonce(&client, &endpoint, &signer_obj.account_id()).await;
    println!("sending {amount_gpn} GPN from {from} → {dest} (nonce {nonce})…");
    signer::submit_signed(&client, &call, &signer_obj, nonce)
        .await
        .map_err(|e| format!("transfer failed: {e}"))?;
    println!("✅ sent {amount_gpn} GPN → {dest}");
    Ok(())
}

fn cmd_sign(args: &[String]) -> Result<(), String> {
    let (pos, password, hex_mode) = extract_flags(args);
    let source = pos
        .first()
        .ok_or("usage: sign <keystore|mnemonic|//URI> <message> [--hex]")?;
    let message = pos.get(1).ok_or("missing <message>")?;
    if let Some(key) = pq_source(source)? {
        let payload: Vec<u8> = if hex_mode {
            let body = message.trim_start_matches("0x").trim_start_matches("0X");
            hex::decode(body).map_err(|e| format!("invalid hex message: {e}"))?
        } else {
            message.as_bytes().to_vec()
        };
        let signature = key.sign(&payload);
        println!(
            "signer   : {} (ML-DSA-65)",
            gpn_agent::pq::ss58(&key.account)
        );
        println!(
            "blake2_256: 0x{}",
            hex::encode(sp_core::hashing::blake2_256(&payload))
        );
        println!("signature: 0x{}", hex::encode(&signature));
        return Ok(());
    }
    let pair = load_pair(source, password.as_deref())?;

    let payload: Vec<u8> = if hex_mode {
        let body = message.trim_start_matches("0x").trim_start_matches("0X");
        hex::decode(body).map_err(|e| format!("invalid hex message: {e}"))?
    } else {
        message.as_bytes().to_vec()
    };

    let signature = pair.sign(&payload);
    let from = sr25519::Public::from_raw(pair.public().0).to_ss58check();
    println!("signer   : {from}");
    println!(
        "blake2_256: 0x{}",
        hex::encode(sp_core::hashing::blake2_256(&payload))
    );
    println!("signature: 0x{}", hex::encode(signature.0));
    Ok(())
}

fn print_usage() {
    eprintln!("gpn_wallet — lightweight, node-free GPN wallet (sr25519 + ML-DSA-65)");
    eprintln!();
    eprintln!("  gpn_wallet keygen  [--out <file>] [--legacy]   # ML-DSA-65 by default; --legacy = sr25519");
    eprintln!("  gpn_wallet address <keystore.json|mnemonic|//URI> [--password <pw>]");
    eprintln!("  gpn_wallet balance                    # local node + local keystore");
    eprintln!(
        "  gpn_wallet balance [<endpoint>] [<ss58|0xhex|keystore.json|//URI>] [--password <pw>]"
    );
    eprintln!("  gpn_wallet send    <endpoint> <keystore.json|mnemonic|//URI> <dest> <amount_gpn> [--password <pw>]");
    eprintln!(
        "  gpn_wallet sign    <keystore.json|mnemonic|//URI> <message> [--hex] [--password <pw>]"
    );
    eprintln!();
    eprintln!("Post-quantum (ML-DSA-65) — needs a runtime built with --features pq-accounts:");
    eprintln!("  gpn_wallet pq-keygen  [--out <file>]");
    eprintln!("  gpn_wallet pq-address <pq-keystore.json>");
    eprintln!("  gpn_wallet pq-sign    <pq-keystore.json> <message> [--hex]");
    eprintln!(
        "  gpn_wallet pq-remark  <pq-keystore.json> <message> [--hex] [--account <ss58|0xhex>] \
         [--endpoint <ws://…>] [--spec-version N] [--tx-version N] [--genesis-hash 0x…] \
         [--nonce N] [--submit]"
    );
    eprintln!("  gpn_wallet pq-authorise <endpoint> <sr25519-keystore|//URI> <pq-keystore.json>");
    eprintln!("  gpn_wallet pq-revoke    <endpoint> <sr25519-keystore|//URI>");
    eprintln!();
    eprintln!("Env: ENDPOINT (default ws://127.0.0.1:9944), GPN_WALLET_PASSWORD");
}

// ── Post-quantum (ML-DSA-65) commands, row 362 ─────────────────────────────

fn load_pq_key(path: &str) -> Result<gpn_agent::pq::PqKey, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read PQ keystore '{path}': {e}"))?;
    gpn_agent::pq::pq_keystore_from_json(&raw)
}

fn cmd_pq_keygen(args: &[String]) -> Result<(), String> {
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => {
                out = args.get(i + 1).cloned();
                i += 2;
            }
            _ => i += 1,
        }
    }
    let key = gpn_agent::pq::PqKey::generate()?;
    println!("🔐 New GPN wallet (ML-DSA-65 post-quantum)");
    println!("  address : {}", gpn_agent::pq::ss58(&key.account));
    println!("  hex     : 0x{}", hex::encode(key.account));
    println!(
        "  scheme  : ML-DSA-65 (id {}), off-curve salt {}",
        gpn_agent::pq::PQ_SCHEME_ML_DSA_65,
        key.salt
    );
    println!("  ⚠  the keystore seed IS the private key — back it up offline, never share it.");
    if let Some(path) = out {
        std::fs::write(&path, gpn_agent::pq::pq_keystore_json(&key))
            .map_err(|e| format!("cannot write keystore '{path}': {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        println!("  keystore: {path} (mode 0600)");
    }
    Ok(())
}

fn cmd_pq_address(args: &[String]) -> Result<(), String> {
    let path = args.first().ok_or("usage: pq-address <pq-keystore.json>")?;
    let key = load_pq_key(path)?;
    println!("{}", gpn_agent::pq::ss58(&key.account));
    println!("  hex: 0x{}", hex::encode(key.account));
    Ok(())
}

fn cmd_pq_sign(args: &[String]) -> Result<(), String> {
    let (pos, _password, hex_mode) = extract_flags(args);
    let path = pos
        .first()
        .ok_or("usage: pq-sign <pq-keystore.json> <message> [--hex]")?;
    let message = pos.get(1).ok_or("missing <message>")?;
    let key = load_pq_key(path)?;
    let payload: Vec<u8> = if hex_mode {
        hex::decode(message.trim_start_matches("0x").trim_start_matches("0X"))
            .map_err(|e| format!("invalid hex message: {e}"))?
    } else {
        message.as_bytes().to_vec()
    };
    let signature = key.sign(&payload);
    println!(
        "signer   : {} (ML-DSA-65)",
        gpn_agent::pq::ss58(&key.account)
    );
    println!(
        "blake2_256: 0x{}",
        hex::encode(sp_core::hashing::blake2_256(&payload))
    );
    println!("signature: 0x{}", hex::encode(&signature));
    Ok(())
}

/// Parse the PQ-remark flag set into (positional, params overrides, endpoint, submit).
struct PqRemarkFlags {
    account: Option<String>,
    endpoint: Option<String>,
    spec_version: Option<u32>,
    tx_version: Option<u32>,
    genesis_hash: Option<String>,
    nonce: Option<u32>,
    submit: bool,
    hex: bool,
}

fn parse_pq_remark_flags(args: &[String]) -> Result<(Vec<String>, PqRemarkFlags), String> {
    fn value_after(args: &[String], i: usize, name: &str) -> Result<String, String> {
        args.get(i + 1)
            .cloned()
            .ok_or_else(|| format!("{name} needs a value"))
    }
    let mut pos = Vec::new();
    let mut f = PqRemarkFlags {
        account: None,
        endpoint: None,
        spec_version: None,
        tx_version: None,
        genesis_hash: None,
        nonce: None,
        submit: false,
        hex: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--account" => {
                f.account = Some(value_after(args, i, "--account")?);
                i += 2;
            }
            "--endpoint" => {
                f.endpoint = Some(value_after(args, i, "--endpoint")?);
                i += 2;
            }
            "--spec-version" => {
                f.spec_version = Some(
                    value_after(args, i, "--spec-version")?
                        .parse()
                        .map_err(|e| format!("bad --spec-version: {e}"))?,
                );
                i += 2;
            }
            "--tx-version" => {
                f.tx_version = Some(
                    value_after(args, i, "--tx-version")?
                        .parse()
                        .map_err(|e| format!("bad --tx-version: {e}"))?,
                );
                i += 2;
            }
            "--genesis-hash" => {
                f.genesis_hash = Some(value_after(args, i, "--genesis-hash")?);
                i += 2;
            }
            "--nonce" => {
                f.nonce = Some(
                    value_after(args, i, "--nonce")?
                        .parse()
                        .map_err(|e| format!("bad --nonce: {e}"))?,
                );
                i += 2;
            }
            "--submit" => {
                f.submit = true;
                i += 1;
            }
            "--hex" => {
                f.hex = true;
                i += 1;
            }
            other => {
                pos.push(other.to_string());
                i += 1;
            }
        }
    }
    Ok((pos, f))
}

async fn cmd_pq_remark(args: &[String]) -> Result<(), String> {
    let (pos, f) = parse_pq_remark_flags(args)?;
    let path = pos
        .first()
        .ok_or("usage: pq-remark <pq-keystore.json> <message> [flags]")?;
    let message = pos.get(1).ok_or("missing <message>")?;
    let key = load_pq_key(path)?;
    let msg_bytes: Vec<u8> = if f.hex {
        hex::decode(message.trim_start_matches("0x").trim_start_matches("0X"))
            .map_err(|e| format!("invalid hex message: {e}"))?
    } else {
        message.as_bytes().to_vec()
    };

    // Signer account: the PQ-derived address, unless a rekeyed account is named.
    let signer = match &f.account {
        Some(a) => Some(parse_dest(a)?),
        None => None,
    };
    let account = signer.unwrap_or(key.account);

    let endpoint = f
        .endpoint
        .clone()
        .or_else(|| std::env::var("ENDPOINT").ok())
        .filter(|e| e.contains("://"));
    let params = if let Some(ep) = &endpoint {
        let mut p = gpn_agent::pq::fetch_params(ep, &account, f.nonce).await?;
        if let Some(v) = f.spec_version {
            p.spec_version = v;
        }
        if let Some(v) = f.tx_version {
            p.tx_version = v;
        }
        if let Some(g) = &f.genesis_hash {
            let bytes = hex::decode(g.trim_start_matches("0x"))
                .map_err(|e| format!("invalid --genesis-hash: {e}"))?;
            if bytes.len() != 32 {
                return Err(format!(
                    "genesis hash must be 32 bytes (got {})",
                    bytes.len()
                ));
            }
            p.genesis_hash.copy_from_slice(&bytes);
        }
        p
    } else {
        let spec_version = f.spec_version.ok_or(
            "offline mode needs --spec-version (or pass --endpoint to read it from the node)",
        )?;
        let tx_version = f.tx_version.ok_or(
            "offline mode needs --tx-version (or pass --endpoint to read it from the node)",
        )?;
        let genesis = f.genesis_hash.as_ref().ok_or(
            "offline mode needs --genesis-hash (or pass --endpoint to read it from the node)",
        )?;
        let bytes = hex::decode(genesis.trim_start_matches("0x"))
            .map_err(|e| format!("invalid --genesis-hash: {e}"))?;
        if bytes.len() != 32 {
            return Err(format!(
                "genesis hash must be 32 bytes (got {})",
                bytes.len()
            ));
        }
        let mut genesis_hash = [0u8; 32];
        genesis_hash.copy_from_slice(&bytes);
        gpn_agent::pq::ExtrinsicParams {
            spec_version,
            tx_version,
            genesis_hash,
            nonce: f.nonce.unwrap_or(0),
        }
    };

    let xt = gpn_agent::pq::pq_remark_extrinsic(&key, signer, &msg_bytes, &params);
    println!(
        "signer   : {} ({})",
        gpn_agent::pq::ss58(&account),
        if signer.is_some() {
            "rekeyed legacy account"
        } else {
            "PQ-derived address"
        }
    );
    println!(
        "params   : spec {} / tx {} / nonce {}",
        params.spec_version, params.tx_version, params.nonce
    );
    println!("extrinsic: 0x{}", hex::encode(&xt));
    if f.submit {
        let ep = endpoint.ok_or("--submit needs --endpoint")?;
        let hash = gpn_agent::pq::submit_extrinsic(&ep, &xt).await?;
        println!("✅ submitted: {hash}");
    }
    Ok(())
}

/// `pq-authorise <endpoint> <sr25519 source> <pq-keystore>` — the owner signs
/// `PqAccounts::authorise_pq_key(sch, salt, pk)` for their own account.
async fn cmd_pq_authorise(args: &[String]) -> Result<(), String> {
    let (pos, password, _hex) = extract_flags(args);
    let endpoint = pos
        .first()
        .cloned()
        .ok_or("usage: pq-authorise <endpoint> <sr25519-keystore|//URI> <pq-keystore.json>")?;
    let source = pos.get(1).ok_or("missing <sr25519-keystore|//URI>")?;
    let pq_path = pos.get(2).ok_or("missing <pq-keystore.json>")?;
    let pair = load_pair(source, password.as_deref())?;
    let key = load_pq_key(pq_path)?;

    let client = signer::connect(&endpoint)
        .await
        .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
    let call = gpn_agent::pq::authorise_pq_key_call(&client, &key).await?;
    let p = gpn_agent::pq::fetch_params(&endpoint, &pair.public().0, None).await?;
    let xt = gpn_agent::pq::sr25519_call_extrinsic(&pair, &call, &p);
    let hash = gpn_agent::pq::submit_extrinsic(&endpoint, &xt).await?;
    println!("✅ authorise_pq_key submitted: {hash}");
    println!(
        "   account {} now accepts ML-DSA-65 key 0x{}",
        sr25519::Public::from_raw(pair.public().0).to_ss58check(),
        hex::encode(&key.pk)
    );
    Ok(())
}

async fn cmd_pq_revoke(args: &[String]) -> Result<(), String> {
    let (pos, password, _hex) = extract_flags(args);
    let endpoint = pos
        .first()
        .cloned()
        .ok_or("usage: pq-revoke <endpoint> <sr25519-keystore|//URI>")?;
    let source = pos.get(1).ok_or("missing <sr25519-keystore|//URI>")?;
    let pair = load_pair(source, password.as_deref())?;
    let client = signer::connect(&endpoint)
        .await
        .map_err(|e| format!("cannot connect to {endpoint}: {e}"))?;
    let call = gpn_agent::pq::revoke_pq_key_call(&client).await?;
    let p = gpn_agent::pq::fetch_params(&endpoint, &pair.public().0, None).await?;
    let xt = gpn_agent::pq::sr25519_call_extrinsic(&pair, &call, &p);
    let hash = gpn_agent::pq::submit_extrinsic(&endpoint, &xt).await?;
    println!("✅ revoke_pq_key submitted: {hash}");
    Ok(())
}

#[tokio::main]
async fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let cmd = argv.get(1).map(|s| s.as_str()).unwrap_or("");
    let rest: &[String] = if argv.len() > 2 { &argv[2..] } else { &[] };
    let result = match cmd {
        "keygen" => cmd_keygen(rest),
        "address" => cmd_address(rest),
        "balance" => cmd_balance(rest).await,
        "send" => cmd_send(rest).await,
        "sign" => cmd_sign(rest),
        "pq-keygen" => cmd_pq_keygen(rest),
        "pq-address" => cmd_pq_address(rest),
        "pq-sign" => cmd_pq_sign(rest),
        "pq-remark" => cmd_pq_remark(rest).await,
        "pq-authorise" => cmd_pq_authorise(rest).await,
        "pq-revoke" => cmd_pq_revoke(rest).await,
        _ => {
            print_usage();
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("❌ {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The canonical Substrate dev mnemonic derives the well-known dev
    /// addresses on sr25519 — proves our keygen/derivation is standard and
    /// interoperable with any Substrate wallet (Polkadot.js / subkey).
    ///
    /// Base phrase alone → `5DfhGyQd…`; phrase + the `//Alice` hard junction →
    /// the canonical Alice account. Both are externally-known vectors.
    #[test]
    fn mnemonic_derives_standard_dev_addresses() {
        let phrase = "bottom drive obey lake curtain smoke basket hold race lonely fit walk";
        let base = sr25519::Pair::from_string(phrase, None).expect("pair");
        assert_eq!(
            base.public().to_ss58check(),
            "5DfhGyQdFobKM8NsWvEeAKk5EQQgYe9AydgJ7rMB6E1EqRzV"
        );
        let alice = sr25519::Pair::from_string(&format!("{phrase}//Alice"), None).expect("pair");
        assert_eq!(
            alice.public().to_ss58check(),
            "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
        );
    }

    #[test]
    fn generated_wallet_roundtrips_through_keystore() {
        let (pair, phrase, _seed) = sr25519::Pair::generate_with_phrase(None);
        let ks = keystore_from_pair(&pair, &phrase);
        // The address in the keystore matches a fresh derivation from the
        // stored mnemonic (import path == create path).
        let reimported = sr25519::Pair::from_string(&ks.mnemonic, None).expect("reimport");
        assert_eq!(reimported.public().to_ss58check(), ks.address);

        let json = keystore_to_json(&ks);
        let parsed = keystore_from_json(&json).expect("parse");
        assert_eq!(parsed, ks);
        assert_eq!(parsed.crypto, "sr25519");
    }

    #[test]
    fn keygen_is_post_quantum_by_default_and_legacy_is_opt_in() {
        let dir = std::env::temp_dir().join(format!("gpn-wallet-keygen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Default: ML-DSA-65, hashed off-curve address, PQ keystore on disk.
        let pq_path = dir.join("wallet.json");
        let pq_addr = generate_wallet(Some(pq_path.to_str().unwrap()), false).unwrap();
        let raw = std::fs::read_to_string(&pq_path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["crypto"], "ml-dsa-65");
        let key = gpn_agent::pq::pq_keystore_from_json(&raw).expect("PQ keystore parses");
        assert_eq!(pq_addr, gpn_agent::pq::ss58(&key.account));
        assert!(!gpn_agent::pq::is_curve_point(&key.account));
        // The same wallet is readable through every source-taking command.
        let from_file = pq_source(pq_path.to_str().unwrap())
            .unwrap()
            .expect("is PQ");
        assert_eq!(from_file.account, key.account);

        // `--legacy`: sr25519 stays available as an explicit choice.
        let legacy_path = dir.join("legacy.json");
        let legacy_addr = generate_wallet(Some(legacy_path.to_str().unwrap()), true).unwrap();
        let lraw = std::fs::read_to_string(&legacy_path).unwrap();
        let lv: serde_json::Value = serde_json::from_str(&lraw).unwrap();
        assert_eq!(lv["crypto"], "sr25519");
        assert!(pq_source(legacy_path.to_str().unwrap()).unwrap().is_none());
        assert_ne!(legacy_addr, pq_addr);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keystore_json_rejects_missing_mnemonic() {
        let err = keystore_from_json(r#"{"address":"5x"}"#).unwrap_err();
        assert!(err.contains("mnemonic"), "got: {err}");
    }

    #[test]
    fn password_protected_source_derives_differently() {
        let phrase = "bottom drive obey lake curtain smoke basket hold race lonely fit walk";
        let plain = sr25519::Pair::from_string(phrase, None).unwrap();
        let locked = sr25519::Pair::from_string(phrase, Some("hunter2")).unwrap();
        assert_ne!(
            plain.public().to_ss58check(),
            locked.public().to_ss58check(),
            "a SURI password must change the derived address"
        );
    }

    #[test]
    fn amount_parsing_bounds() {
        assert_eq!(gpn_to_raw(1.0).unwrap(), 1_000_000_000_000);
        assert_eq!(gpn_to_raw(0.5).unwrap(), 500_000_000_000);
        assert!(gpn_to_raw(0.0).is_err());
        assert!(gpn_to_raw(-5.0).is_err());
        assert!(gpn_to_raw(f64::NAN).is_err());
        assert!(gpn_to_raw(f64::INFINITY).is_err());
        assert_eq!(raw_to_gpn(1_500_000_000_000), 1.5);
    }

    #[test]
    fn dest_parsing_accepts_ss58_and_hex() {
        let ss58 = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";
        let from_ss58 = parse_dest(ss58).unwrap();
        // Well-known //Alice public key.
        assert_eq!(
            hex::encode(from_ss58),
            "d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"
        );
        let from_hex =
            parse_dest("0xd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d")
                .unwrap();
        assert_eq!(from_ss58, from_hex);
        assert!(parse_dest("0xdeadbeef").is_err());
        assert!(parse_dest("not-an-address").is_err());
    }

    #[test]
    fn sign_produces_a_verifiable_sr25519_signature() {
        let phrase = "bottom drive obey lake curtain smoke basket hold race lonely fit walk";
        let pair = sr25519::Pair::from_string(phrase, None).unwrap();
        let payload = b"pay:job=42;amount=1.5";
        let sig = pair.sign(payload);
        assert!(sr25519::Pair::verify(&sig, payload, &pair.public()));
        // Any tamper invalidates it.
        assert!(!sr25519::Pair::verify(
            &sig,
            b"pay:job=42;amount=1.6",
            &pair.public()
        ));
    }

    #[test]
    fn a_bare_balance_defaults_to_the_local_node_and_keystore() {
        let ks = std::path::Path::new("/nonexistent/keystore.json");
        // Missing keystore is an actionable error, not a silent zero.
        let err = balance_targets(&[], None, ks).unwrap_err();
        assert!(err.contains("gpn_node --ensure-wallet"), "{err}");

        let tmp = std::env::temp_dir().join(format!("gpn-wallet-ks-{}", std::process::id()));
        std::fs::write(&tmp, "{}").unwrap();
        let (endpoint, target) = balance_targets(&[], None, &tmp).unwrap();
        assert_eq!(endpoint, DEFAULT_ENDPOINT);
        assert_eq!(target, tmp.display().to_string());
        // ENDPOINT still wins as the endpoint when one is given.
        let (endpoint, _) = balance_targets(&[], Some("ws://10.0.0.5:9944".into()), &tmp).unwrap();
        assert_eq!(endpoint, "ws://10.0.0.5:9944");
        std::fs::remove_file(&tmp).ok();
    }

    #[test]
    fn one_positional_is_an_address_unless_it_is_an_endpoint() {
        let ks = std::path::Path::new("/nonexistent/keystore.json");
        let addr = vec!["5E2MYAnDEhV5C9GMoZ48HG4SwZcjqYwXy93XKZm5Zu1WvYf8".to_string()];
        let (endpoint, target) = balance_targets(&addr, None, ks).unwrap();
        assert_eq!(endpoint, DEFAULT_ENDPOINT);
        assert_eq!(target, addr[0]);

        let ep = vec!["ws://127.0.0.2:9944".to_string()];
        let (endpoint, _) = balance_targets(&ep, None, ks).unwrap();
        assert_eq!(endpoint, "ws://127.0.0.2:9944");

        // The old two-positional form is untouched.
        let two = vec!["ws://127.0.0.3:9944".to_string(), addr[0].clone()];
        let (endpoint, target) = balance_targets(&two, None, ks).unwrap();
        assert_eq!(endpoint, "ws://127.0.0.3:9944");
        assert_eq!(target, addr[0]);
    }

    #[test]
    fn flag_extraction_pulls_password_and_hex() {
        let args: Vec<String> = [
            "addr".to_string(),
            "--password".to_string(),
            "pw".to_string(),
            "--hex".to_string(),
        ]
        .to_vec();
        let (pos, pw, hex) = extract_flags(&args);
        assert_eq!(pos, vec!["addr".to_string()]);
        assert_eq!(pw.as_deref(), Some("pw"));
        assert!(hex);
    }
}
