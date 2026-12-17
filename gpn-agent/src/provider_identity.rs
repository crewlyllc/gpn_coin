//! Row 369 — one machine publishes ONE provider account.
//!
//! Measured 2026-12-04 11:22 PT on openclawassist: `~/.gpn/provider.env` and
//! `~/.gpn/finetune.env` carried different `PROVIDER_SEED` values, so one peer
//! (`12D3KooWAFtUNxc…`) registered two provider accounts — `5ENqSp5Q…` (serving)
//! and `5Fh75o8Nn…` (no channel, ejected). The directory showed 4 providers on
//! 3 machines and the phantom was leaseable-then-cancelled before ejection
//! (job 6606).
//!
//! The fix has two halves. The access point keeps one record per peer id
//! (`retire_duplicate_peer_ids` in `gpn_scheduler`), and every provider child
//! checks itself against the account THIS MACHINE's node signs with, so the
//! second seed is refused loudly at startup instead of quietly becoming a
//! phantom:
//!
//! * the supervisor publishes `<prefix>/node-account.json` at every start,
//! * each provider derives its own ss58 from its signer URI and compares.
//!
//! A missing file (a provider started by hand, or a node that has not written
//! it yet) is NOT an error: the check only refuses on a *proven* difference.

use std::path::{Path, PathBuf};

/// Expand a `~/`-prefixed path against `$HOME`, the same way the supervisor does.
fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        match std::env::var("HOME") {
            Ok(home) => PathBuf::from(home).join(rest),
            Err(_) => PathBuf::from(p),
        }
    } else {
        PathBuf::from(p)
    }
}

/// The base directory the identity file lives in.
///
/// Row 440: the node writes to its own **base path** (`--base-path` /
/// `GPN_BASE_PATH`, row 382), so `GPN_BASE_PATH` wins here exactly as it does
/// in `resolve_effective_base`; `GPN_PREFIX` is the legacy fallback, then
/// `~/.gpn`. Before this a scratch node started with a scratch base path still
/// wrote `<prefix>/node-account.json` and made the real fleet provider refuse
/// to start (CONFIG 78).
fn prefix_dir() -> PathBuf {
    let chosen = std::env::var("GPN_BASE_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("GPN_PREFIX")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "~/.gpn".to_string());
    expand_home(chosen.trim())
}

fn path_in(prefix: &Path) -> PathBuf {
    prefix.join("node-account.json")
}

/// `<base>/node-account.json` — the file a node whose base path is `base`
/// owns (row 440).
pub fn node_account_path_in(base: &Path) -> PathBuf {
    path_in(base)
}

/// `<prefix>/node-account.json` — where the supervisor records the account this
/// machine's node signs with.
pub fn node_account_path() -> PathBuf {
    path_in(&prefix_dir())
}

fn publish_at(account: &str, path: &Path) -> std::io::Result<()> {
    if account.trim().is_empty() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = format!(
        "{{\"account\":\"{}\",\"pid\":{},\"since\":{}}}\n",
        account.trim(),
        std::process::id(),
        now_unix()
    );
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

fn read_at(path: &Path) -> Option<String> {
    let body = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    v.get("account")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

/// Write the account this machine's node signs with. Best-effort: a failure to
/// write is reported by the caller but must never stop the supervisor.
pub fn publish_node_account(account: &str) -> std::io::Result<()> {
    publish_at(account, &node_account_path())
}

/// Publish into an explicit base path — what the supervisor uses so the file
/// can only ever be written inside the node's own tree (row 440).
pub fn publish_node_account_at(account: &str, base: &Path) -> std::io::Result<()> {
    publish_at(account, &node_account_path_in(base))
}

/// The account recorded by the supervisor, if any.
pub fn published_node_account() -> Option<String> {
    read_at(&node_account_path())
}

/// The account recorded for an explicit base path (row 440).
pub fn published_node_account_at(base: &Path) -> Option<String> {
    read_at(&node_account_path_in(base))
}

fn check_signer(signer_uri: &str, node: Option<String>) -> Result<(), String> {
    let Some(node_account) = node else {
        return Ok(());
    };
    let Ok(mine) = crate::firstrun::ss58_of_uri(signer_uri) else {
        // `//Alice` and other dev URIs have no ss58: nothing to compare.
        return Ok(());
    };
    if mine == node_account {
        return Ok(());
    }
    Err(format!(
        "this provider signs with {mine} but the node on this machine signs with {node_account} \
         — one machine must publish ONE provider account (row 369: two seeds made a phantom \
         provider that was leaseable-then-cancelled). Fix: point this provider at the node's \
         seed (remove the PROVIDER_SEED override from this service's env file, or set it to the \
         node's), then restart it. Refusing to start rather than registering a second account \
         under this machine's peer id."
    ))
}

/// Refuse a provider whose signer is not the account this machine's node signs
/// with. `Err` carries the operator-facing message (both accounts, and how to
/// fix it); anything that cannot be compared (no file, a dev URI) is `Ok` — an
/// unproven difference must never block a provider.
pub fn assert_provider_matches_node(signer_uri: &str) -> Result<(), String> {
    check_signer(signer_uri, published_node_account())
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique scratch prefix per test — the suite never touches `~/.gpn`.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gpn-pid-{}-{}-{:?}",
            tag,
            now_unix(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn alice() -> String {
        crate::firstrun::ss58_of_uri("//Alice").unwrap()
    }

    fn bob() -> String {
        crate::firstrun::ss58_of_uri("//Bob").unwrap()
    }

    #[test]
    fn a_matching_signer_is_allowed() {
        let dir = scratch("match");
        let path = path_in(&dir);
        let a = alice();
        publish_at(&a, &path).unwrap();
        assert_eq!(read_at(&path).as_deref(), Some(a.as_str()));
        assert!(check_signer("//Alice", read_at(&path)).is_ok());
        // A URI that cannot be parsed is never a proven difference.
        assert!(
            check_signer("not-a-seed-and-not-an-address", read_at(&path)).is_ok(),
            "an unparseable signer cannot be a proven mismatch"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_different_signer_is_refused_naming_both_accounts() {
        let dir = scratch("mismatch");
        let path = path_in(&dir);
        let (a, b) = (alice(), bob());
        publish_at(&a, &path).unwrap();
        let err = check_signer("//Bob", read_at(&path)).unwrap_err();
        assert!(
            err.contains(&a),
            "message must name the node account: {err}"
        );
        assert!(
            err.contains(&b),
            "message must name the provider's account: {err}"
        );
        assert!(
            err.contains("row 369"),
            "message must cite the defect: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 440: the identity file follows the node's own base path. A scratch
    /// node started with `--base-path`/`GPN_BASE_PATH` must never write the
    /// real node's `<prefix>/node-account.json`.
    #[test]
    fn the_identity_file_follows_the_nodes_base_path() {
        let base = scratch("basepath");
        std::env::set_var("GPN_BASE_PATH", &base);
        let got = prefix_dir();
        std::env::remove_var("GPN_BASE_PATH");
        assert_eq!(got, base, "GPN_BASE_PATH must win over the prefix");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Row 440: two base paths are two distinct identity files, so a scratch
    /// node can never touch the real node's file.
    #[test]
    fn two_base_paths_are_two_distinct_identity_files() {
        let a = scratch("base-a");
        let b = scratch("base-b");
        assert_ne!(node_account_path_in(&a), node_account_path_in(&b));
        publish_node_account_at(&alice(), &a).unwrap();
        publish_node_account_at(&bob(), &b).unwrap();
        assert_eq!(
            published_node_account_at(&a).as_deref(),
            Some(alice().as_str())
        );
        assert_eq!(
            published_node_account_at(&b).as_deref(),
            Some(bob().as_str())
        );
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn no_published_account_never_blocks_a_provider() {
        let dir = scratch("absent");
        let path = path_in(&dir);
        assert!(read_at(&path).is_none());
        assert!(check_signer("//Bob", read_at(&path)).is_ok());
        // An empty account is not a claim.
        publish_at("   ", &path).unwrap();
        assert!(read_at(&path).is_none());
        assert!(check_signer("//Bob", read_at(&path)).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
