//! Row 342(b): a third-party CUDA client can share the sealer's card and cost
//! it 90% of its hashrate, and until now nothing in the node said so.
//!
//! Measured 2026-12-02 on box 1: ComfyUI (`python.exe -m main`, 28.86 GB
//! working set) and a ChatGPT on-device model held CUDA contexts on the same
//! RTX 5070 Ti as the PoW sealer; the sealer fell from 22.6 to 0.3 Mhash/s and
//! the only log line about it was a collapse *rate*. Row 340 taught the
//! collapse line to ask the card; this module is the standing half: on every
//! probe the supervisor names a foreign CUDA client **once**, and the
//! dashboard carries the list, so an operator learns who else is on the card
//! without waiting for a rate collapse.
//!
//! Every probe fails silent: no `nvidia-smi`, a driver that cannot be asked, an
//! AMD card — the node says nothing rather than inventing a tenant.

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

/// One process holding a CUDA context on this card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuTenant {
    pub pid: u32,
    /// Process name as `nvidia-smi` reports it (may carry arguments).
    pub name: String,
    /// `None` when the driver reports the figure as unreadable (`[N/A]`).
    pub vram_mb: Option<u64>,
}

/// Parse `nvidia-smi --query-compute-apps=pid,process_name,used_memory
/// --format=csv,noheader`.
///
/// A header line (`pid, process_name, used_memory`) is skipped, as is any row
/// whose pid is not a number: an unparsable row is not a tenant claim.
pub fn parse_compute_apps(raw: &str) -> Vec<GpuTenant> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(3, ',');
        let pid_raw = fields.next().unwrap_or("").trim();
        let name = fields.next().unwrap_or("").trim().to_string();
        let mem_raw = fields.next().unwrap_or("").trim();
        let Ok(pid) = pid_raw.parse::<u32>() else {
            continue;
        };
        let name = if name.is_empty() {
            "unknown".to_string()
        } else {
            name
        };
        out.push(GpuTenant {
            pid,
            name,
            vram_mb: parse_mib(mem_raw),
        });
    }
    out
}

/// Parse `nvidia-smi --query-gpu=memory.total --format=csv,noheader`
/// (`"16376 MiB"`). First readable line wins; `None` when nothing parses.
pub fn parse_total_vram_mb(raw: &str) -> Option<u64> {
    raw.lines().find_map(parse_mib)
}

fn parse_mib(s: &str) -> Option<u64> {
    let s = s.trim();
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// `C:\AI\python.exe` ⇒ `python.exe`. The directory is dropped in the one
/// log line (it is noise); the dashboard keeps the whole path.
fn short_name(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name)
}

/// A foreign process *is* a CUDA client, so any row counts; the VRAM share is
/// reported so a reader can tell "a few MiB of context" from "the card".
#[derive(Debug, Clone)]
pub struct GpuTenantReport {
    pub clients: Vec<GpuTenant>,
    pub total_vram_mb: Option<u64>,
}

impl GpuTenantReport {
    pub fn share_pct(&self, t: &GpuTenant) -> Option<u64> {
        let total = self.total_vram_mb?;
        let used = t.vram_mb?;
        if total == 0 {
            return None;
        }
        Some((used.saturating_mul(100) + total / 2) / total)
    }

    /// True when a foreign client holds more than a fifth of the card.
    pub fn over_twenty_percent(&self) -> bool {
        self.clients
            .iter()
            .filter_map(|t| self.share_pct(t))
            .any(|p| p > 20)
    }

    /// One operator-facing line, e.g.
    /// `46568 python.exe -m main (28686 MiB of 30720 MiB VRAM, 93%)`.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for t in &self.clients {
            let mut s = format!("{} {}", t.pid, short_name(&t.name));
            match (t.vram_mb, self.total_vram_mb, self.share_pct(t)) {
                (Some(used), Some(total), Some(pct)) => {
                    s.push_str(&format!(" ({used} MiB of {total} MiB VRAM, {pct}%)"))
                }
                (Some(used), _, _) => s.push_str(&format!(" ({used} MiB VRAM)")),
                (None, _, _) => s.push_str(" (VRAM unreadable)"),
            }
            parts.push(s);
        }
        parts.join("; ")
    }

    /// Dashboard shape. `measured: false` means the probe could not ask the
    /// driver — never "the card is clear".
    pub fn doc(&self) -> Value {
        let clients: Vec<Value> = self
            .clients
            .iter()
            .map(|t| {
                json!({
                    "pid": t.pid,
                    "name": t.name,
                    "vram_mb": t.vram_mb,
                    "share_pct": self.share_pct(t),
                })
            })
            .collect();
        json!({
            "measured": true,
            "total_vram_mb": self.total_vram_mb,
            "over_twenty_percent": self.over_twenty_percent(),
            "clients": clients,
        })
    }
}

/// Query the card, dropping every pid in `own_pids` (the supervisor and its
/// children — the sealer's context is ours, not a tenant).
///
/// `None` when `nvidia-smi` cannot be asked: the caller must stay silent.
pub fn probe(own_pids: &[u32]) -> Option<GpuTenantReport> {
    let apps = nvidia_smi(&[
        "--query-compute-apps=pid,process_name,used_memory",
        "--format=csv,noheader",
    ])?;
    let total = nvidia_smi(&["--query-gpu=memory.total", "--format=csv,noheader"])
        .as_deref()
        .and_then(parse_total_vram_mb);
    let clients = parse_compute_apps(&apps)
        .into_iter()
        .filter(|t| !own_pids.contains(&t.pid))
        .collect();
    Some(GpuTenantReport {
        clients,
        total_vram_mb: total,
    })
}

fn nvidia_smi(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("nvidia-smi")
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

// ── dashboard cache ──────────────────────────────────────────────────────────

fn cache() -> &'static Mutex<Option<GpuTenantReport>> {
    static CACHE: OnceLock<Mutex<Option<GpuTenantReport>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Latest probe, for the dashboard. Replaces the stored report.
pub fn store_report(report: Option<GpuTenantReport>) {
    *cache().lock().unwrap() = report;
}

/// `{"measured": false}` before the first probe or when the driver cannot be
/// asked — the dashboard never reads silence as "nobody is on the card".
pub fn cached_doc() -> Value {
    match cache().lock().unwrap().as_ref() {
        Some(r) => r.doc(),
        None => json!({"measured": false, "clients": []}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_one_verbatim_compute_apps_is_parsed() {
        let raw = "46568, C:\\Python310\\python.exe -m main, 28686 MiB\n\
                   15448, C:\\Users\\jg\\AppData\\Local\\ChatGPT\\ChatGPT.exe, 1200 MiB";
        let t = parse_compute_apps(raw);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].pid, 46568);
        assert_eq!(t[0].vram_mb, Some(28686));
        assert!(t[0].name.ends_with("python.exe -m main"));
        assert_eq!(t[1].pid, 15448);
        assert_eq!(t[1].vram_mb, Some(1200));
    }

    #[test]
    fn a_header_or_unreadable_row_is_not_a_tenant() {
        let raw = "pid, process_name, used_memory\n\
                   [N/A], [N/A], [N/A]\n\
                   777, C:\\AI\\python.exe, [N/A]\n\
                   778, C:\\AI\\python.exe, [Insufficient Permissions]";
        let t = parse_compute_apps(raw);
        assert_eq!(t.len(), 2, "only numeric pids are clients: {t:?}");
        assert_eq!(t[0].pid, 777);
        assert_eq!(t[0].vram_mb, None);
        assert_eq!(t[1].pid, 778);
        assert_eq!(t[1].vram_mb, None);
    }

    #[test]
    fn the_card_total_parses_and_a_missing_one_degrades_to_mib_only() {
        assert_eq!(parse_total_vram_mb("16376 MiB"), Some(16376));
        assert_eq!(parse_total_vram_mb("N/A"), None);
        let r = GpuTenantReport {
            clients: vec![GpuTenant {
                pid: 1,
                name: "python.exe".into(),
                vram_mb: Some(28686),
            }],
            total_vram_mb: None,
        };
        assert_eq!(r.share_pct(&r.clients[0]), None);
        assert_eq!(r.summary(), "1 python.exe (28686 MiB VRAM)");
        assert!(!r.over_twenty_percent());
    }

    #[test]
    fn box_one_wddm_rows_report_na_but_still_name_the_holders() {
        // Verbatim box 1 output, 2026-12-02 10:02 PT. Windows WDDM hides
        // per-process VRAM, so the share clause can never fire there; the CUDA
        // context clause must, or a shared card is never named on Windows.
        let raw = "15448, C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0\\app\\ChatGPT.exe, [N/A]\n\
                   46568, C:\\Python310\\python.exe, [N/A]\n\
                   23948, C:\\gpn\\data\\update\\versions\\0.3.90\\gpn-node.exe, [N/A]";
        let t = parse_compute_apps(raw);
        assert_eq!(t.len(), 3);
        assert!(t.iter().all(|x| x.vram_mb.is_none()));
        let r = GpuTenantReport {
            clients: t,
            total_vram_mb: parse_total_vram_mb("16303 MiB"),
        };
        assert!(!r.over_twenty_percent(), "no per-process figure to compare");
        assert_eq!(
            r.summary(),
            "15448 ChatGPT.exe (VRAM unreadable); \
             46568 python.exe (VRAM unreadable); \
             23948 gpn-node.exe (VRAM unreadable)"
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore]
    fn live_probe_runs_the_tool_and_drops_our_own_pids() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gputenant-fake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("nvidia-smi");
        std::fs::write(
            &bin,
            "#!/bin/sh\ncase \"$*\" in\n  *compute-apps*) printf '46568, /usr/bin/python3, 28686 MiB\\n7, /usr/bin/gpn-node, 900 MiB\\n' ;;\n  *memory.total*) printf '30720 MiB\\n' ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let old = std::env::var_os("PATH").unwrap_or_default();
        std::env::set_var(
            "PATH",
            format!("{}:{}", dir.display(), old.to_string_lossy()),
        );
        let r = probe(&[7]).expect("a driver that answers is a report");
        std::env::set_var("PATH", old);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            r.clients.len(),
            1,
            "our own pid 7 is dropped: {r:?}",
            r = r.summary()
        );
        assert_eq!(r.clients[0].pid, 46568);
        assert!(r.over_twenty_percent());
        assert_eq!(
            r.summary(),
            "46568 python3 (28686 MiB of 30720 MiB VRAM, 93%)"
        );
    }

    #[test]
    fn a_tenant_holding_the_card_is_named_with_its_share() {
        let r = GpuTenantReport {
            clients: vec![GpuTenant {
                pid: 46568,
                name: "python.exe -m main".into(),
                vram_mb: Some(28686),
            }],
            total_vram_mb: Some(30720),
        };
        assert_eq!(r.share_pct(&r.clients[0]), Some(93));
        assert!(r.over_twenty_percent());
        assert_eq!(
            r.summary(),
            "46568 python.exe -m main (28686 MiB of 30720 MiB VRAM, 93%)"
        );
        let d = r.doc();
        assert_eq!(d["measured"], true);
        assert_eq!(d["over_twenty_percent"], true);
        assert_eq!(d["clients"][0]["pid"], 46568);
    }

    #[test]
    fn a_small_cuda_context_counts_even_below_the_fifth() {
        let r = GpuTenantReport {
            clients: vec![GpuTenant {
                pid: 9,
                name: "ollama.exe".into(),
                vram_mb: Some(512),
            }],
            total_vram_mb: Some(30720),
        };
        assert!(!r.over_twenty_percent());
        assert_eq!(r.summary(), "9 ollama.exe (512 MiB of 30720 MiB VRAM, 2%)");
    }

    #[test]
    fn an_unprobed_dashboard_says_measured_false_not_clear() {
        // A fresh process has no stored report; the doc must not read as "none".
        store_report(None);
        let d = cached_doc();
        assert_eq!(d["measured"], false);
    }
}
