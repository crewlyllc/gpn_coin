//! gpn_stake — create and delegate the node's own SOL, from the operator's own
//! keypair, on devnet first and mainnet only once a wallet exists (row 295).
//!
//! The transaction is built and signed LOCALLY (see `solana_stake::sign_create_and_delegate`).
//! Nothing leaves the machine except what is broadcast: a signed transaction
//! whose staker and withdrawer are the operator's own key.
//!
//! Subcommands:
//!   keygen  [--out PATH]                      write a new 64-byte keypair (0600)
//!   address [--keypair PATH]                  print the keypair's public key
//!   airdrop --sol N [--keypair PATH]          DEVNET ONLY: request SOL
//!   dry-run --amount SOL --validator VOTE     build + sign, print, DO NOT send
//!   execute --amount SOL --validator VOTE     build + sign + send
//!   status  STAKE_ACCOUNT                     activation state from the chain
//!
//! Exit codes: 0 success, 1 usage, 2 refused (validation), 3 the chain rejected
//! the transaction or it did not land.

use gpn_agent::solana_stake as ss;
use gpn_agent::solana_stake::SolanaRpc;
use std::path::PathBuf;

fn expand(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(rest)
    } else {
        PathBuf::from(p)
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix(&format!("{name}=")) {
            return Some(v.to_string());
        }
    }
    None
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn die(code: i32, msg: &str) -> ! {
    eprintln!("gpn_stake: {msg}");
    std::process::exit(code)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().cloned() else {
        die(
            1,
            "usage: gpn_stake keygen|address|airdrop|dry-run|execute|status [options]",
        )
    };
    if cmd == "--help" || cmd == "-h" || cmd == "help" {
        println!(
            "gpn_stake is an operator tool, not a chain binary:\n\
             \n  keygen  [--out ~/.gpn/solana-keypair.json]\n  address [--keypair PATH]\n\
             \n  airdrop --sol N          (devnet only)\n\
             \n  dry-run --amount SOL --validator VOTE_ACCOUNT\n  execute --amount SOL --validator VOTE_ACCOUNT\n\
             \n  refresh [--status-file PATH]   what the supervisor's poller writes\n\
             \n  status  [STAKE_ACCOUNT]\n"
        );
        return;
    }

    let cfg = ss::read_config().unwrap_or_default();
    let keypair_path = arg(&args, "--keypair")
        .map(|p| expand(&p))
        .unwrap_or_else(|| cfg.keypair_path());
    let rpc_url = arg(&args, "--rpc").unwrap_or_else(|| cfg.rpc_url.clone());
    let rpc = ss::HttpSolanaRpc {
        url: rpc_url.clone(),
    };

    match cmd.as_str() {
        "keygen" => {
            let out = arg(&args, "--out")
                .map(|p| expand(&p))
                .unwrap_or_else(|| cfg.keypair_path());
            if out.exists() && !flag(&args, "--force") {
                die(
                    2,
                    &format!("{} already exists (use --force to replace)", out.display()),
                );
            }
            let mut seed = [0u8; 32];
            if let Err(e) = getrandom::getrandom(&mut seed) {
                die(2, &format!("no system randomness: {e}"));
            }
            let pk = ss::pubkey_from_seed(&seed);
            let mut file = seed.to_vec();
            file.extend_from_slice(&pk);
            if let Some(dir) = out.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = write_0600(&out, &serde_json::to_string(&file).unwrap()) {
                die(2, &format!("cannot write {}: {e}", out.display()));
            }
            println!("wrote {} (0600)", out.display());
            println!("address: {}", ss::base58_encode(&pk));
            println!(
                "this file IS the wallet for this stake — back it up; on mainnet it needs real SOL"
            );
        }
        "address" => {
            let pk = std::fs::read_to_string(&keypair_path)
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<u8>>(t.trim()).ok())
                .and_then(|v| {
                    if v.len() == 64 {
                        let mut s = [0u8; 32];
                        s.copy_from_slice(&v[..32]);
                        Some(ss::pubkey_from_seed(&s))
                    } else {
                        None
                    }
                });
            match pk {
                Some(p) => println!("{}", ss::base58_encode(&p)),
                None => die(
                    2,
                    &format!("{} is not a Solana keypair", keypair_path.display()),
                ),
            }
        }
        "airdrop" => {
            if !rpc_url.contains("devnet") {
                die(2, "airdrop is devnet only — this RPC is not devnet");
            }
            let sol = arg(&args, "--sol").unwrap_or_else(|| "1".into());
            let lamports = ss::parse_sol(&sol).unwrap_or_else(|e| die(2, &e));
            let text = std::fs::read_to_string(&keypair_path)
                .unwrap_or_else(|e| die(2, &format!("cannot read keypair: {e}")));
            let arr: Vec<u8> =
                serde_json::from_str(text.trim()).unwrap_or_else(|e| die(2, &format!("{e}")));
            if arr.len() != 64 {
                die(2, "keypair is not 64 bytes");
            }
            let addr = ss::base58_encode(&arr[32..]);
            match rpc.request_airdrop(&addr, lamports) {
                Ok(sig) => println!("airdrop {} lamports → {} signature {sig}", lamports, addr),
                Err(e) => die(3, &e),
            }
        }
        "dry-run" | "execute" => {
            let amount = arg(&args, "--amount").unwrap_or_else(|| {
                ss::format_sol(cfg.amount_lamports.max(ss::MIN_DELEGATION_LAMPORTS))
            });
            let lamports = ss::parse_sol(&amount).unwrap_or_else(|e| die(2, &e));
            let validator = arg(&args, "--validator").unwrap_or_else(|| cfg.validator.clone());
            let cfg_check = ss::StakeConfig {
                enabled: true,
                amount_lamports: lamports,
                validator: validator.clone(),
                rpc_url: rpc_url.clone(),
                ..cfg.clone()
            };
            if let Err(e) = cfg_check.validate() {
                die(2, &e);
            }
            // The chain decides what is delegatable; a local constant cannot know.
            match rpc.min_delegation() {
                Ok(min) if lamports < min => die(
                    2,
                    &format!(
                        "this cluster's minimum delegation is {} SOL (getStakeMinimumDelegation); \
                         {} SOL would be refused with StakeError 12 (InsufficientDelegation)",
                        ss::format_sol(min),
                        ss::format_sol(lamports)
                    ),
                ),
                Ok(_) => {}
                Err(e) => die(
                    3,
                    &format!("cannot read the cluster's minimum delegation: {e}"),
                ),
            }
            let kp_text = std::fs::read_to_string(&keypair_path).unwrap_or_else(|e| {
                die(
                    2,
                    &format!("cannot read keypair {}: {e}", keypair_path.display()),
                )
            });
            let kp: Vec<u8> =
                serde_json::from_str(kp_text.trim()).unwrap_or_else(|e| die(2, &format!("{e}")));
            let stake_seed = match arg(&args, "--stake-seed-hex") {
                Some(h) => {
                    let b = hex::decode(h).unwrap_or_else(|e| die(2, &format!("{e}")));
                    let mut s = [0u8; 32];
                    if b.len() != 32 {
                        die(2, "--stake-seed-hex must be 32 bytes");
                    }
                    s.copy_from_slice(&b);
                    s
                }
                None => ss::new_stake_seed().unwrap_or_else(|e| die(2, &e)),
            };
            let blockhash = rpc.latest_blockhash().unwrap_or_else(|e| die(3, &e));
            let signed =
                ss::sign_create_and_delegate(&kp, &stake_seed, &validator, lamports, &blockhash)
                    .unwrap_or_else(|e| die(2, &e));

            println!("network:        {}", network_label(&cfg_check));
            println!("rpc:            {rpc_url}");
            println!("fee payer:      {}", signed.fee_payer);
            println!("stake account:  {}", signed.stake_pubkey);
            println!("validator:      {validator}");
            println!(
                "delegating:     {} SOL",
                ss::format_sol(signed.amount_lamports)
            );
            println!(
                "stake account rent: {} SOL (on top, refunded on withdraw)",
                ss::format_sol(ss::STAKE_ACCOUNT_RENT_LAMPORTS)
            );
            println!(
                "total leaving the wallet: {} SOL",
                ss::format_sol(signed.total_lamports)
            );
            println!("recent blockhash: {}", signed.recent_blockhash);
            println!("signature:      {}", signed.signature);
            println!(
                "signed transaction: {} bytes ({} sigs)",
                signed.transaction.len(),
                signed.transaction[0]
            );
            println!(
                "base64: {}",
                gpn_agent::image_jobs::base64_encode(&signed.transaction)
            );
            println!(
                "lock: after delegating, the funds are not spendable until the stake is deactivated \
                 AND the epoch boundary passes (1–3 days). Rewards accrue per epoch."
            );

            if cmd == "dry-run" {
                println!("dry-run: NOT sent. Re-run with `execute` to broadcast.");
                return;
            }
            match rpc.send_transaction(&signed.transaction) {
                Ok(sig) => {
                    println!("SENT: {sig}");
                    // Remember the account so the supervisor's staking poller can
                    // report it and the dashboard does not say "waiting" forever.
                    let mut saved = cfg.clone();
                    saved.enabled = true;
                    saved.amount_lamports = lamports;
                    saved.validator = validator.clone();
                    saved.rpc_url = rpc_url.clone();
                    saved.stake_account = Some(signed.stake_pubkey.clone());
                    let cfg_path = ss::config_path();
                    match ss::write_config_at(&cfg_path, &saved) {
                        Ok(()) => println!("saved staking config: {}", cfg_path.display()),
                        Err(e) => println!("WARNING: delegation sent but the config was not saved ({e}) — the dashboard cannot poll it"),
                    }
                    // The chain's own view is the proof: poll until the stake
                    // account exists as a delegation.
                    for _ in 0..20 {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        match rpc.stake_activation(&signed.stake_pubkey) {
                            Ok((phase, act, deact)) => {
                                println!(
                                    "on-chain: {phase:?} (activation epoch {act:?}, deactivation {deact:?})"
                                );
                                let done = !matches!(phase, ss::Phase::Inactive);
                                if done {
                                    return;
                                }
                            }
                            Err(e) => println!("waiting: {e}"),
                        }
                    }
                    die(3, "sent, but the chain never reported the stake account");
                }
                Err(e) => die(3, &format!("the chain rejected it: {e}")),
            }
        }
        "refresh" => {
            // Exactly the supervisor's poller's single poll: read the chain, write
            // the status file the dashboard reads. Useful to force an update after
            // a delegation instead of waiting for the next 120 s tick.
            let cfg_now = ss::read_config().unwrap_or_else(|e| die(2, &e));
            let status_file = arg(&args, "--status-file")
                .map(|p| expand(&p))
                .unwrap_or_else(ss::status_path);
            match ss::refresh_status(&rpc, &cfg_now, &status_file, gpn_agent::update::now_unix()) {
                Ok(Some(st)) => {
                    println!("wrote {} — {}", status_file.display(), st.lock.describe());
                    println!("{}", serde_json::to_string_pretty(&st).unwrap());
                }
                Ok(None) => die(
                    2,
                    "nothing to report: staking is off, or no stake account is delegated yet \
                     (run `execute` first)",
                ),
                Err(e) => die(3, &e),
            }
        }
        "status" => {
            let acct = args.get(1).cloned().or_else(|| cfg.stake_account.clone());
            let Some(acct) = acct else {
                die(
                    1,
                    "usage: gpn_stake status STAKE_ACCOUNT (none delegated yet on this machine)",
                )
            };
            match rpc.stake_activation(&acct) {
                Ok((phase, act, deact)) => {
                    println!(
                        "{}: {phase:?} (activation epoch {act:?}, deactivation {deact:?})",
                        acct
                    );
                    println!("{}", format_lock(phase));
                }
                Err(e) => die(3, &e),
            }
        }
        other => die(1, &format!("unknown subcommand {other}")),
    }
}

/// The network an operator is about to sign for. One source of truth: the same
/// rule `StakeConfig::network()` uses (row 311 — this file used to re-implement
/// it inline and labelled a loopback validator `mainnet`).
fn network_label(cfg: &ss::StakeConfig) -> &'static str {
    cfg.network()
}

fn format_lock(phase: ss::Phase) -> String {
    ss::LockState {
        phase,
        current_epoch: 0,
        activation_epoch: None,
        deactivation_epoch: None,
        withdrawable_epoch: None,
    }
    .describe()
}

fn write_0600(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_for(url: &str) -> ss::StakeConfig {
        ss::StakeConfig {
            rpc_url: url.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn the_cli_labels_a_network_exactly_as_the_stake_config_does() {
        for url in [
            "https://api.mainnet-beta.solana.com",
            "https://api.devnet.solana.com",
            "http://127.0.0.1:8899",
            "http://localhost:8899",
        ] {
            let cfg = cfg_for(url);
            assert_eq!(network_label(&cfg), cfg.network(), "url {url}");
        }
    }

    #[test]
    fn the_binary_has_no_inline_copy_of_the_network_rule() {
        // Normalise line endings before scanning: on a Windows checkout git writes CRLF,
        // so a multi-line literal never matches and this test failed on the Windows runner
        // (run 46206729934) while passing on linux from the same sha. Single-line patterns
        // matched there, which is what identified the cause as line endings, not the rule.
        let src = include_str!("gpn_stake.rs").replace("\r\n", "\n");
        let src = src.as_str();
        // One legitimate `devnet` test remains: the airdrop guard (devnet only).
        // Any second one is a re-implementation of the labelling rule.
        let pat = concat!("contains(", "\"devnet\")");
        let devnet_checks = src.matches(pat).count();
        assert_eq!(
            devnet_checks, 1,
            "the inline devnet/mainnet labelling rule is back in gpn_stake.rs — use StakeConfig::network()"
        );
        assert!(
            src.contains(
                "fn network_label(cfg: &ss::StakeConfig) -> &'static str {\n    cfg.network()\n}"
            ),
            "network_label must delegate to StakeConfig::network()"
        );
        assert!(
            src.contains("println!(\"network:        {}\", network_label("),
            "the network line must be printed from network_label"
        );
    }
}
