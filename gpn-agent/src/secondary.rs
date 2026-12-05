//! Secondary coin mining (row 294) — the operator's *own* second coin, beside GPN.
//!
//! Owner decision 2026-11-27 (option **B**, `docs/design-secondary-mining.md` §7):
//! a second miner runs **concurrently with GPN**, at a conservative default
//! intensity (30 %), and an AI job always wins — both hashers stop for the job
//! and resume after. The operator picks coin / payout address / pool / intensity
//! **per card** from the dashboard; only coins whose DAG fits that card are
//! offered; coin-B rewards never enter GPN's earnings or the airdrop export.
//!
//! ## Shape
//!
//! This module is the *policy* half: the state file, its validation, the VRAM
//! fit rule, the pause rule and the miner argv contract. The supervisor
//! (`gpn_node`) is the *acting* half: it reads the state file, starts/stops one
//! child per enabled card, writes `secondary-status.json`, and logs every
//! transition. Splitting them this way keeps every decision unit-testable
//! without a GPU, a pool or a coin.
//!
//! ## Why a file
//!
//! Same reason as `idle.rs`: supervisor, chain node and providers are separate
//! processes, so the cheapest cross-process channel is a JSON file.
//!
//! - state: `$GPN_SECONDARY_FILE`, else `~/.gpn/secondary.json` (operator-owned)
//! - status: `$GPN_SECONDARY_STATUS_FILE`, else `~/.gpn/secondary-status.json`
//!   (supervisor-owned, read by the dashboard)
//!
//! ## The miner is a child, not new GPU code
//!
//! Per design §7.3 we do **not** write a second Ethash-class miner. The second
//! coin runs as an external miner process under the supervisor, controlled by
//! stop/start. The contract is argv, not a socket:
//!
//! ```text
//! <miner> --coin <ergo|alephium|ravencoin> --pool <url> --address <addr> \
//!         --device <n> --intensity-percent <p> --status-file <path>
//! ```
//!
//! `scripts/second-miner-lolminer.sh` translates that into lolMiner's own flags;
//! any other wrapper works the same way. An absent or non-executable miner is
//! reported as `miner-not-installed` on the dashboard — never silently ignored.

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default share of the card the second miner may take (design §7.2).
/// The intensity a second coin always runs at (owner, 2026-12-03).
///
/// It is not a preference. A second coin is a guest on a card whose real job is
/// GPN: sealing its own blocks and serving AI jobs the moment one arrives. Every
/// extra knob is also a support question ("why did my GPN rewards drop?"), and a
/// number the operator can raise is a number that can starve the host.
///
/// Configs written before this change may still carry any value in
/// [`MIN_INTENSITY`]..=[`MAX_INTENSITY`]; it is **ignored** — the argv carries
/// `DEFAULT_INTENSITY` and the status reports what actually ran.
pub const DEFAULT_INTENSITY: u32 = 30;
/// Below this the miner is not worth the DAG rebuild; above it an AI job has no room.
pub const MIN_INTENSITY: u32 = 5;
pub const MAX_INTENSITY: u32 = 50;

/// Conservative GPN DAG ceiling at the current epoch (1–2 GB today; 2 GB keeps
/// the rule stable across the next few epochs).
pub const GPN_DAG_GB: f64 = 2.0;
/// Room an AI job needs while the second miner's DAG stays resident: the
/// smallest model a job can send plus activations. Under-estimating this is
/// how a job OOMs mid-generation, so it is deliberately generous.
pub const AI_HEADROOM_GB: f64 = 2.0;

// ── coins ────────────────────────────────────────────────────────────────────

/// The curated coin list (design §7.1's short list). A coin not in this enum
/// is not offered anywhere — no hidden defaults, nothing mined that was not
/// chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Coin {
    Ergo,
    Alephium,
    Ravencoin,
}

impl Coin {
    pub fn as_str(self) -> &'static str {
        match self {
            Coin::Ergo => "ergo",
            Coin::Alephium => "alephium",
            Coin::Ravencoin => "ravencoin",
        }
    }

    pub fn parse(s: &str) -> Option<Coin> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ergo" | "erg" => Some(Coin::Ergo),
            "alephium" | "alph" => Some(Coin::Alephium),
            "ravencoin" | "rvn" => Some(Coin::Ravencoin),
            _ => None,
        }
    }

    /// Second DAG size in GB.
    ///
    /// **Measured, not copied from the design table.** §7.1 estimated Ergo's
    /// Autolykos v2 DAG at 2.2 GB; on 2026-11-28, at height 1,926,374, lolMiner
    /// could not allocate it with 5.91 GiB free — 1.98a printed
    /// `GPU 0: error in allocating memory 0 .` with nothing allocated
    /// (`nvidia-smi` memory.used never rose above 1,718 MiB), and 1.88 printed
    /// `Unrecoverable memory error by GPU 0.` An independent `torch.empty` on
    /// the same card allocated 5.5 GiB and failed at 6.3 GiB, so the free VRAM
    /// was real and the DAG needs more than 5.9 GiB.
    ///
    /// The table grows with the epoch, so 6.5 GB is the honest number today and
    /// an 8 GB card can no longer host it.
    ///
    /// Re-measure on a ≥16 GB card before lowering this: the number only goes
    /// up, and understating it is how the dashboard offers a coin that OOMs.
    pub fn dag_gb(self) -> f64 {
        match self {
            Coin::Ergo => 6.5,
            Coin::Alephium => 0.4,
            Coin::Ravencoin => 4.0,
        }
    }

    /// Curated pools. v1 takes no arbitrary URL: a mistyped pool is a silent
    /// revenue leak, and a hostile one is worse.
    ///
    /// Every entry here was verified live on 2026-11-28 (row 294): the hostname
    /// resolves, the TCP port accepts, and the stratum handshake authorises the
    /// payouts of the right coin — not just "it looked right on a web page".
    /// What was removed and why (evidence in docs/releases/0.3.85.md):
    /// * `ergo.2miners.com:6060` — connection refused on all four A records, from
    ///   two networks; `:3333` on that host is another coin and answers
    ///   `Invalid address` to an Ergo payout.
    /// * `alephium.2miners.com:2020` — NXDOMAIN (no A, no AAAA, Google + Cloudflare DNS).
    /// * `de.alephium.herominers.com:1190` — port closed.
    /// * `de.rvn.herominers.com:1180` — NXDOMAIN.
    pub fn pools(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Coin::Ergo => &[
                ("herominers", "de.ergo.herominers.com:1180"),
                ("woolypooly", "pool.woolypooly.com:3100"),
            ],
            // Re-measured 2026-11-30 (row 306): the 2026-11-28 list was not the
            // whole list. The official Alephium pool guide names pools we had
            // never probed, and both of these answer a real Alephium stratum
            // from this host — `mining.subscribe` true, `mining.authorize` true
            // for a mainnet payout address, then `mining.notify` with a job at
            // the current height (`jobId 1174` / `008d0f77`).
            //
            // Order is a measurement, not a preference: this list is what the
            // dashboard offers and the first entry is the one an operator takes
            // by default, so the first entry must be the pool that CREDITS work.
            // Row 323, box 3 (RTX 4060, lolMiner 1.98a, same address):
            //   k1pool  eu.alph.k1pool.com:1220 — 123 min at 732 Mh/s, 10,060
            //           jobs, `share_lines=0` (≈9.6 expected at its fixed
            //           Diff-512 target, p≈7e-5) and k1pool's own API still
            //           reports `workersTotal:0, lastShare:0` for the address.
            //   woolypooly pool.woolypooly.com:3106 — 4 shares found and 4
            //           accepted in 11 min at ~710 Mh/s, vardiff targets
            //           00000000fb512335 → 0000000001c25c26 → 00000000001203af.
            Coin::Alephium => &[
                ("woolypooly", "pool.woolypooly.com:3106"),
                ("k1pool", "eu.alph.k1pool.com:1220"),
            ],
            Coin::Ravencoin => &[("2miners", "rvn.2miners.com:6060")],
        }
    }

    /// Resolve an operator-supplied `pool` to the curated url, accepting either
    /// the url itself or its display name (row 328).
    ///
    /// Measured on box 1, 2026-11-30: `validate_card_with` compared `c.pool`
    /// against the curated **urls** while its refusal listed the display
    /// **names**, so the documented body (`"pool":"herominers"`) was refused by
    /// a message that named `herominers` as acceptable. And with no card
    /// enrolled the name was accepted and written to disk, where the supervisor
    /// hands `c.pool` to the miner verbatim — a stored name never connects.
    /// So both forms are accepted here and the url is what gets stored.
    pub fn normalize_pool(self, s: &str) -> Option<&'static str> {
        let want = s.trim();
        if want.is_empty() {
            return None;
        }
        self.pools()
            .iter()
            .find(|(name, url)| want.eq_ignore_ascii_case(name) || want.eq_ignore_ascii_case(url))
            .map(|(_, url)| *url)
    }

    /// Can a miner in this build actually mine this coin?
    ///
    /// The curated list must only offer coins that can run: an option that can
    /// never produce a share is worse than no option, because the operator
    /// configures it, restarts, and gets silence.
    ///
    /// Alephium is offered again (row 306, 2026-11-30) on a **measurement**, not a
    /// promise: the miner supports it — lolMiner 1.98a's `--list-algos` prints
    /// `ALEPH  Blake3-Alephium` (the earlier "refused" note came from passing
    /// `--algo ALEPHIUM`, a name it does not have) — and two curated pools now
    /// authorise a real payout address and hand out a job at the current height.
    /// The built-in answer stays conservative for any coin whose measurement is
    /// missing or stale; [`coin_availability`] is the live answer either way.
    /// The **built-in** answer, used only when no fresh measurement exists.
    ///
    /// Row 315: this used to be *the* answer, which meant the dashboard could
    /// never notice a pool dying or coming back without someone editing code.
    /// The live answer is now [`coin_availability`], which reads the dated
    /// `docs/pools.json` measurement; this constant is the fallback and its
    /// caller always says so in the reason it returns.
    pub fn available(self) -> bool {
        match self {
            Coin::Ergo | Coin::Alephium | Coin::Ravencoin => true,
        }
    }

    /// Payout-address shape check, run **when typed** (design §7.2: a typo in a
    /// payout address is unrecoverable money).
    ///
    /// v1 checked the alphabet and the length window per coin, which catches a
    /// paste of the wrong coin's address or a truncated one. It could not catch
    /// a single flipped base58 character — and on 2026-11-30 box 1 proved that
    /// this is not a theoretical gap: the configured Ergo address
    /// `9gmrKSEn7J1wcdUeEfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe` (one character off
    /// the real payout address `…UeFf…`) passed every check, was written to
    /// `secondary.json`, and then every pool refused it (`Worker not
    /// authorized` / `authorize refused: [20, 'Invalid address']`) for hours
    /// while the card sat idle. So the checksum is verified here now: Ergo's
    /// blake2b-256 trailer and Ravencoin's double-SHA-256 trailer both name a
    /// mistyped address at the moment it is typed, instead of leaving the pool
    /// to refuse it silently every 60 s.
    pub fn validate_address(self, addr: &str) -> Result<(), String> {
        let a = addr.trim();
        if a.is_empty() {
            return Err("payout address is empty".into());
        }
        const B58: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        if let Some(bad) = a.chars().find(|c| !B58.contains(*c)) {
            return Err(format!(
                "`{bad}` is not a base58 character — this is not a {} address",
                self.as_str()
            ));
        }
        let (lo, hi) = match self {
            // Ergo P2PK ("9…") / P2S ("3…") addresses are 51 base58 characters.
            Coin::Ergo => (51, 51),
            // Alephium addresses are base58 and noticeably shorter than Ergo's.
            Coin::Alephium => (36, 46),
            // Ravencoin P2PKH addresses are 34 characters.
            Coin::Ravencoin => (34, 34),
        };
        if a.len() < lo || a.len() > hi {
            return Err(format!(
                "a {} address is {}{} characters, this one is {} — check the paste",
                self.as_str(),
                lo,
                if lo == hi { "" } else { "–" },
                a.len()
            ));
        }
        self.validate_checksum(a)
    }

    /// The per-coin checksum, which is the only part of an address that can
    /// catch a single mistyped character. A pool is not a validator we can ask
    /// at typing time: it answers `Worker not authorized` for a bad address
    /// exactly as it does for a banned one, and the operator learns nothing.
    fn validate_checksum(self, a: &str) -> Result<(), String> {
        use crate::solana_stake::base58_decode;
        let raw = base58_decode(a)
            .ok_or_else(|| "this is not decodable base58 — check the paste".to_string())?;
        let bad_checksum = || {
            format!(
                "the {} address checksum does not match — one mistyped character produces \
                 exactly this, and every pool would refuse it (`Worker not authorized`). \
                 Re-copy the address from your wallet.",
                self.as_str()
            )
        };
        match self {
            Coin::Ergo => {
                // 1-byte header (0x01 P2PK, 0x02 P2SH, 0x03 P2S) || body || 4-byte
                // blake2b-256(body) trailer.
                if raw.len() < 8 {
                    return Err(format!("this is {} bytes, not an Ergo address", raw.len()));
                }
                let (body, ck) = raw.split_at(raw.len() - 4);
                if !matches!(body[0], 0x01..=0x03) {
                    return Err(format!(
                        "header byte 0x{:02x} is not an Ergo address header (0x01, 0x02 or \
                         0x03) — this is another chain's address",
                        body[0]
                    ));
                }
                let want = sp_core::blake2_256(body);
                if ck != &want[..4] {
                    return Err(bad_checksum());
                }
                Ok(())
            }
            Coin::Ravencoin => {
                // Base58Check: 1-byte version (0x3c mainnet P2PKH) || 20-byte hash
                // || 4-byte double-SHA-256 trailer.
                if raw.len() != 25 {
                    return Err(format!(
                        "this decodes to {} bytes, not a Ravencoin address",
                        raw.len()
                    ));
                }
                if raw[0] != 0x3c {
                    return Err(format!(
                        "version byte 0x{:02x} is not Ravencoin's 0x3c — this is another \
                         chain's address",
                        raw[0]
                    ));
                }
                let (body, ck) = raw.split_at(21);
                use sha2::{Digest, Sha256};
                let want = Sha256::digest(Sha256::digest(body));
                if ck != &want[..4] {
                    return Err(bad_checksum());
                }
                Ok(())
            }
            Coin::Alephium => {
                // Alephium encodes a 33-byte payload (1 type byte + 32-byte hash)
                // with no trailer we can verify from this crate, so the shape is
                // all that is checked: a single-character typo stays undetectable
                // here and is refused by the pool instead (row 306 will revisit
                // when Alephium is offered again).
                if raw.len() != 33 {
                    return Err(format!(
                        "this decodes to {} bytes, not an Alephium address (33 expected)",
                        raw.len()
                    ));
                }
                Ok(())
            }
        }
    }
}

// ── state (operator-owned) ───────────────────────────────────────────────────

/// One card's second-coin choice. Per **card**, not per node (design §7.2), so
/// a two-GPU operator can pick differently on each.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardConfig {
    /// OpenCL device index (matches `compute_device_index` / mining device).
    pub device: u32,
    /// `"ergo"` | `"alephium"` | `"ravencoin"`.
    pub coin: String,
    pub address: String,
    /// A curated pool URL (one of [`Coin::pools`]).
    pub pool: String,
    /// Share of the card the second miner may take, percent.
    #[serde(default = "default_intensity")]
    pub intensity_percent: u32,
}

fn default_intensity() -> u32 {
    DEFAULT_INTENSITY
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SecondaryState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub cards: Vec<CardConfig>,
}

impl SecondaryState {
    /// Validation shared by the dashboard endpoint and the supervisor, so the
    /// API can never accept what the supervisor would refuse to run.
    pub fn validate(&self) -> Result<(), String> {
        // Row 332: `enabled` decides **one** rule only — whether "no card
        // configured" is an error. A card that is present is validated whether
        // or not mining is switched on, because the dashboard documents its
        // refusal as happening "when typed" and the state file it writes must
        // never hold a value the API would reject once enabled.
        if self.cards.is_empty() {
            if self.enabled {
                return Err("concurrent mining is enabled but no card is configured".into());
            }
            return Ok(());
        }
        let mut seen = Vec::new();
        for c in &self.cards {
            validate_card(c)?;
            if seen.contains(&c.device) {
                return Err(format!("device {} is configured twice", c.device));
            }
            seen.push(c.device);
        }
        Ok(())
    }

    /// Rewrite every card's `pool` to the curated **url**, accepting a display
    /// name too (row 328). The supervisor passes `c.pool` straight to the
    /// miner, so the url — never the name — is what may reach disk.
    pub fn normalize_pools(&mut self) {
        for c in &mut self.cards {
            if let Some(coin) = Coin::parse(&c.coin) {
                if let Some(url) = coin.normalize_pool(&c.pool) {
                    c.pool = url.to_string();
                }
            }
        }
    }
}

/// Validate one card's choice against the coin's own rules.
pub fn validate_card(c: &CardConfig) -> Result<(), String> {
    validate_card_with(c, &load_pools_report())
}

/// The same rule against an already-loaded pool measurement, so the dashboard
/// and the supervisor cannot disagree about which coins exist (row 315).
pub fn validate_card_with(c: &CardConfig, report: &PoolsReport) -> Result<(), String> {
    let coin = Coin::parse(&c.coin).ok_or_else(|| {
        format!(
            "`{}` is not a supported coin (ergo, alephium, ravencoin)",
            c.coin
        )
    })?;
    let availability = coin_availability_with(coin, report);
    if !availability.available {
        return Err(format!(
            "`{}` is not offered in this build: {}. The miner supports the coin — the pools do \
             not answer. Choose a coin the measurement shows as reachable.",
            coin.as_str(),
            availability.reason
        ));
    }
    coin.validate_address(&c.address)?;
    if coin.normalize_pool(&c.pool).is_none() {
        // Name the value that is actually stored and handed to the miner (the
        // url), with its display name beside it — the old message listed only
        // the names, i.e. it rejected the value it said was acceptable (row 328).
        return Err(format!(
            "`{}` is not a curated {} pool (choose one of: {})",
            c.pool,
            coin.as_str(),
            coin.pools()
                .iter()
                .map(|(n, u)| format!("{u} ({n})"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // Intensity is no longer validated because it is no longer settable: the
    // argv always carries DEFAULT_INTENSITY (owner, 2026-12-03). A config that
    // still says 45 loads and runs at 30 — the number in the file is history,
    // and the status reports what actually ran.
    Ok(())
}

// ── VRAM fit rule ────────────────────────────────────────────────────────────

/// Share of a card's nominal VRAM that is actually allocatable. Driver,
/// desktop compositor and ECC accounting take the rest — an 8 GB card is not
/// 8.0 GB for a miner, and computing the fit rule on the sticker number is how
/// "it fits" becomes an OOM at the worst moment.
pub const USABLE_VRAM_FRACTION: f64 = 0.95;

/// Can this card hold GPN's DAG, the coin's DAG **and** an AI job's model at
/// the same time? If not, the coin is not offered for that card at all
/// (design §8 acceptance 5).
pub fn coin_fits(total_vram_gb: f64, coin: Coin) -> bool {
    let usable = total_vram_gb * USABLE_VRAM_FRACTION;
    usable >= GPN_DAG_GB + coin.dag_gb() + AI_HEADROOM_GB
}

/// The coins this card may be offered, in catalogue order.
pub fn available_coins(total_vram_gb: f64) -> Vec<Coin> {
    available_coins_with(total_vram_gb, &load_pools_report())
}

/// Same rule against an already-loaded measurement (one file read per call).
pub fn available_coins_with(total_vram_gb: f64, report: &PoolsReport) -> Vec<Coin> {
    CATALOGUE
        .into_iter()
        .filter(|c| coin_fits(total_vram_gb, *c) && coin_availability_with(*c, report).available)
        .collect()
}

// ── pool availability as a measurement (row 315) ─────────────────────────────

/// A measurement older than this is not believed: pools move, and a stale
/// "ok" is the same lie as a hardcoded `true`.
pub const POOLS_REPORT_MAX_AGE_SECS: u64 = 14 * 24 * 60 * 60;

/// The catalogue, in the order the dashboard offers it.
pub const CATALOGUE: [Coin; 3] = [Coin::Ergo, Coin::Alephium, Coin::Ravencoin];

/// The dated measurement compiled into the binary. It is the last resort on a
/// host where no `docs/pools.json` was installed beside the executable — still a
/// real measurement with a real date, so the 14-day rule applies to it too.
const COMPILED_POOLS: &str = include_str!("../../docs/pools.json");

#[derive(Debug, Clone, Deserialize)]
struct PoolsReportFile {
    #[serde(default)]
    checked_at: Option<String>,
    #[serde(default)]
    results: Vec<PoolsReportRow>,
}

#[derive(Debug, Clone, Deserialize)]
struct PoolsReportRow {
    coin: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    ok: bool,
}

/// One pool as the measurement saw it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoolCheck {
    pub name: String,
    pub url: String,
    pub ok: bool,
}

/// Why a coin is (or is not) offered right now, and on what evidence.
#[derive(Debug, Clone, Serialize)]
pub struct CoinAvailability {
    pub coin: Coin,
    pub available: bool,
    /// Empty when available; otherwise the operator-facing reason.
    pub reason: String,
    /// The measurement's own timestamp, verbatim.
    pub measured_at: Option<String>,
    /// Age of the measurement in seconds (None when it carried no timestamp).
    pub age_secs: Option<u64>,
    /// True when the measurement was too old to be believed.
    pub stale: bool,
    /// Which file answered (`GPN_POOLS_JSON`, a path beside the binary, the
    /// compiled-in snapshot, or `built-in` when nothing could be read).
    pub source: String,
    pub pools: Vec<PoolCheck>,
}

/// A loaded (or absent) measurement, shared by every coin in one dashboard call.
#[derive(Debug, Clone)]
pub struct PoolsReport {
    file: Option<PoolsReportFile>,
    source: String,
    age_secs: Option<u64>,
    stale: bool,
}

impl PoolsReport {
    /// Nothing readable: callers must fall back to the built-in list *and say so*.
    fn none(reason: &str) -> PoolsReport {
        PoolsReport {
            file: None,
            source: reason.to_string(),
            age_secs: None,
            stale: false,
        }
    }
}

/// Where a `pools.json` measurement may live, most specific first.
pub fn pools_report_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("GPN_POOLS_JSON") {
        if !p.is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("pools.json"));
            out.push(dir.join("docs").join("pools.json"));
        }
    }
    out.push(PathBuf::from("docs/pools.json"));
    out.push(PathBuf::from("../docs/pools.json"));
    out
}

/// `2026-11-28T23:57:51Z` (or with an offset / fractional seconds) → epoch secs.
fn rfc3339_to_epoch(s: &str) -> Option<u64> {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    // Days since 1970-01-01 (Howard Hinnant's civil-from-days, inverted).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let base = days * 86400 + h * 3600 + mi * 60 + sec;
    if base < 0 {
        return None;
    }
    // `Z` is UTC; a numeric offset is applied so "local time" cannot pass as now.
    let off = match s.get(19..) {
        Some(rest) if rest.starts_with('Z') || rest.starts_with('z') => 0,
        Some(rest) if rest.starts_with('+') || rest.starts_with('-') => {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            let hh: i64 = rest.get(1..3)?.parse().ok()?;
            let mm: i64 = rest.get(4..6)?.parse().ok()?;
            sign * (hh * 3600 + mm * 60)
        }
        _ => 0,
    };
    let t = base - off;
    u64::try_from(t).ok()
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parse a measurement and judge its age. `source` names where the bytes came from.
fn parse_report(text: &str, source: &str, now: u64) -> Option<PoolsReport> {
    let file: PoolsReportFile = serde_json::from_str(text).ok()?;
    let age_secs = file
        .checked_at
        .as_deref()
        .and_then(rfc3339_to_epoch)
        .map(|t| now.saturating_sub(t));
    let stale = match age_secs {
        // A file with no timestamp cannot be dated, so it cannot be trusted.
        None => true,
        Some(a) => a > POOLS_REPORT_MAX_AGE_SECS,
    };
    Some(PoolsReport {
        file: Some(file),
        source: source.to_string(),
        age_secs,
        stale,
    })
}

/// Read the freshest user-supplied measurement, else the compiled-in one.
pub fn load_pools_report() -> PoolsReport {
    let now = now_epoch();
    for path in pools_report_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Some(r) = parse_report(&text, &path.display().to_string(), now) {
                return r;
            }
        }
    }
    parse_report(COMPILED_POOLS, "compiled-in snapshot", now)
        .unwrap_or_else(|| PoolsReport::none("no readable pool measurement"))
}

/// Availability of one coin under one measurement.
pub fn coin_availability_with(coin: Coin, report: &PoolsReport) -> CoinAvailability {
    let pools: Vec<PoolCheck> = report
        .file
        .as_ref()
        .map(|f| {
            f.results
                .iter()
                .filter(|r| r.coin.eq_ignore_ascii_case(coin.as_str()))
                .map(|r| PoolCheck {
                    name: r.name.clone(),
                    url: r.url.clone(),
                    ok: r.ok,
                })
                .collect()
        })
        .unwrap_or_default();
    let measured_at = report.file.as_ref().and_then(|f| f.checked_at.clone());

    let why_not = |detail: String| CoinAvailability {
        coin,
        available: false,
        reason: detail,
        measured_at: measured_at.clone(),
        age_secs: report.age_secs,
        stale: report.stale,
        source: report.source.clone(),
        pools: pools.clone(),
    };

    if report.file.is_none() {
        return if coin.available() {
            CoinAvailability {
                coin,
                available: true,
                reason: format!(
                    "offered from the built-in list — {} (no measurement was readable)",
                    report.source
                ),
                measured_at,
                age_secs: report.age_secs,
                stale: report.stale,
                source: report.source.clone(),
                pools,
            }
        } else {
            why_not(format!(
                "no curated pool for it could be read and the built-in list has none: {}",
                report.source
            ))
        };
    }

    if report.stale {
        // Fall back to the built-in answer, but never silently: the reason says
        // exactly which measurement was too old and how old it was.
        let age = report
            .age_secs
            .map(|a| format!("{:.1} days", a as f64 / 86400.0))
            .unwrap_or_else(|| "no timestamp".into());
        let note = format!(
            "pool measurement {} is stale ({} old, limit {} days) — using the built-in list",
            report.source,
            age,
            POOLS_REPORT_MAX_AGE_SECS / 86400
        );
        return if coin.available() {
            CoinAvailability {
                coin,
                available: true,
                reason: note,
                measured_at,
                age_secs: report.age_secs,
                stale: true,
                source: report.source.clone(),
                pools,
            }
        } else {
            why_not(format!("no curated pool for it answered and {note}"))
        };
    }

    let file = report.file.as_ref().expect("checked above");
    let mut required: Vec<PoolCheck> = Vec::new();
    for row in file
        .results
        .iter()
        .filter(|r| r.coin.eq_ignore_ascii_case(coin.as_str()) && r.required)
    {
        if let Some(p) = pools
            .iter()
            .find(|p| p.url == row.url && p.name == row.name)
        {
            required.push(p.clone());
        }
    }
    if required.is_empty() {
        // No `required` flag in this measurement: any pool answering is enough.
        required = pools.clone();
    }

    if required.iter().any(|p| p.ok) {
        return CoinAvailability {
            coin,
            available: true,
            reason: String::new(),
            measured_at,
            age_secs: report.age_secs,
            stale: false,
            source: report.source.clone(),
            pools,
        };
    }

    let tried = if pools.is_empty() {
        "the measurement lists no pool for it".to_string()
    } else {
        format!(
            "every measured pool failed: {}",
            pools
                .iter()
                .map(|p| format!("{} {}", p.name, p.url))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    why_not(format!(
        "no curated pool for it answered in the measurement of {measured_at}. {tried}",
        measured_at = measured_at.as_deref().unwrap_or("undated measurement")
    ))
}

/// Availability of one coin, reading the measurement from disk.
pub fn coin_availability(coin: Coin) -> CoinAvailability {
    coin_availability_with(coin, &load_pools_report())
}

/// Every catalogue coin that fits this card, offered or not, each with its reason.
pub fn pool_availability(total_vram_gb: f64) -> Vec<CoinAvailability> {
    let report = load_pools_report();
    CATALOGUE
        .into_iter()
        .filter(|c| coin_fits(total_vram_gb, *c))
        .map(|c| coin_availability_with(c, &report))
        .collect()
}

// ── pause rule ───────────────────────────────────────────────────────────────

/// Why the second miner must not be searching nonces right now, if at all.
///
/// The two reasons are exactly the ones the GPN miner itself parks for
/// (`service.rs::park_reason`): an AI job holding the GPU (the yield flag) and
/// an operator idle window. Reading the **same** files is deliberate — one
/// flag, two miners, so they can never disagree about who owns the GPU.
pub fn pause_reason(gpu_yield_present: bool, idle_active: bool) -> Option<&'static str> {
    if idle_active {
        Some("idle")
    } else if gpu_yield_present {
        Some("ai-job")
    } else {
        None
    }
}

/// Path of the AI-job yield flag (same file the node's miner and providers use).
pub fn yield_flag_path() -> PathBuf {
    gpn_agent_yield_path()
}

fn gpn_agent_yield_path() -> PathBuf {
    crate::gpu_yield::yield_flag_path()
}

// ── files ────────────────────────────────────────────────────────────────────

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

pub fn state_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_SECONDARY_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join(".gpn/secondary.json")
}

pub fn status_path() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_SECONDARY_STATUS_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join(".gpn/secondary-status.json")
}

/// Read the operator state. A missing file is "off"; a corrupt one is an
/// error the caller must log (never silently treated as off: an operator whose
/// config stopped parsing must be told, or they are mining the wrong coin).
pub fn read_state_at(path: &Path) -> Result<SecondaryState, String> {
    match std::fs::read_to_string(path) {
        // A file written by an older build may still hold a display name; the
        // supervisor hands `pool` to the miner verbatim, so normalise on the way
        // in as well as on the way out (row 328).
        Ok(s) => serde_json::from_str::<SecondaryState>(&s)
            .map(|mut st| {
                st.normalize_pools();
                st
            })
            .map_err(|e| format!("{} is not valid secondary-mining JSON: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SecondaryState::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

pub fn read_state() -> Result<SecondaryState, String> {
    read_state_at(&state_path())
}

/// One tick of the supervisor loop, in one place so the steps cannot be
/// half-applied: read the operator's choice, apply it to the children, then
/// publish the live status.
///
/// `reconcile` runs on **every** tick, including when the dashboard is off.
/// The stop branch lives inside `reconcile` (a card that is no longer wanted
/// is stopped), so skipping the call while `enabled == false` leaves a running
/// miner hashing behind a status file that says `mining` — measured on box 1
/// 2026-11-29: `POST /api/secondary {"enabled":false,"cards":[]}` answered
/// `ok:true`, the file on disk said `enabled:false`, and lolMiner kept running
/// with `secondary-status.json` still reporting `mining` and a live pid.
/// The unit test for `reconcile` was green the whole time: the guard was in
/// the caller, which is exactly the seam a unit test of `reconcile` cannot see.
pub struct Tick {
    pub state: SecondaryState,
    pub lines: Vec<String>,
}

pub fn tick(
    sup: &mut Supervisor,
    state_path: &Path,
    status_path: &Path,
    pause: Option<&'static str>,
    now: u64,
) -> Result<Tick, String> {
    let state = read_state_at(state_path)?;
    let lines = sup.reconcile(&state, pause, now);
    let _ = write_status_at(status_path, &sup.status(now));
    Ok(Tick { state, lines })
}

/// True when the operator has switched second-coin mining off — the one case
/// the loop announces once, so the log answers "is dual mining on?" without
/// the dashboard.
pub fn is_off(st: &SecondaryState) -> bool {
    !st.enabled && st.cards.is_empty()
}

/// Write the operator state atomically (stage + rename), 0600.
pub fn write_state_at(path: &Path, st: &SecondaryState) -> Result<(), String> {
    // Store urls, never display names (row 328): normalise first, so a caller
    // that passed `"herominers"` cannot leave a name for the miner.
    let mut st = st.clone();
    st.normalize_pools();
    // Intensity is fixed (owner, 2026-12-03). Coerce on write rather than
    // reject: a config carrying 45 from an older release must heal to 30 the
    // next time it is saved, not start failing to save.
    for c in st.cards.iter_mut() {
        c.intensity_percent = DEFAULT_INTENSITY;
    }
    let st = &st;
    st.validate()?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

/// What one card's second miner is doing, as the dashboard shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardStatus {
    pub device: u32,
    pub coin: String,
    /// `mining` · `paused-for-job` · `paused-idle` · `pool-disconnected` ·
    /// `miner-not-installed` · `miner-launch-failed` · `pool-refused` ·
    /// `miner-unsupported-device` · `off`
    pub state: String,
    #[serde(default)]
    pub pid: u32,
    pub intensity_percent: u32,
    /// Unix seconds since this state began.
    pub since: u64,
    /// Last line the miner wrote to its status file (pool's own words).
    #[serde(default)]
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub updated: u64,
    #[serde(default)]
    pub cards: Vec<CardStatus>,
}

pub fn write_status_at(path: &Path, st: &Status) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

pub fn read_status_at(path: &Path) -> Status {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn read_status() -> Status {
    read_status_at(&status_path())
}

// ── miner argv ───────────────────────────────────────────────────────────────

/// Where the second-miner wrapper lives: `$GPN_SECOND_MINER`, else the
/// platform's own wrapper name (`second-miner-lolminer.sh` on unix,
/// `second-miner-lolminer.ps1` on Windows), else the bare name (PATH lookup).
pub fn default_miner() -> PathBuf {
    if let Ok(p) = std::env::var("GPN_SECOND_MINER") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let name = default_miner_name(cfg!(windows));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    resolve_miner(exe_dir.as_deref(), name)
}

/// Find the shipped wrapper. A bare name only works when it is on `PATH`, which
/// it never is on a machine that unzipped a release — so look where the archive
/// actually puts it (`<exe dir>\scripts\<name>`) before falling back to `PATH`.
/// Pure in `exe_dir` so the search order is testable on any host.
pub fn resolve_miner(exe_dir: Option<&Path>, name: &str) -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("scripts").join(name));
        candidates.push(dir.join(name));
    }
    candidates.push(PathBuf::from("scripts").join(name));
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from(name)
}

/// The wrapper's file name per platform. Pure so both names are testable on one
/// host: Windows ships a `.ps1` (row 294, because `suspend` there is a Win32
/// call, not a signal) and unix a `.sh`.
pub fn default_miner_name(windows: bool) -> &'static str {
    if windows {
        "second-miner-lolminer.ps1"
    } else {
        "second-miner-lolminer.sh"
    }
}

/// Prefix that turns a script path into a runnable argv. A `.ps1` is not an
/// executable image on Windows, so it needs an interpreter in front of it.
/// `windows` is a parameter rather than `cfg!` so the Windows rule is tested on
/// the Linux CI leg too.
pub fn interpreter_prefix(miner: &Path, windows: bool) -> Vec<String> {
    let is_ps1 = miner
        .extension()
        .map(|e| e.eq_ignore_ascii_case("ps1"))
        .unwrap_or(false);
    if windows && is_ps1 {
        vec![
            "powershell.exe".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
        ]
    } else {
        Vec::new()
    }
}

/// argv for one card's miner child. The contract lives here and in
/// `scripts/second-miner-lolminer.sh` / `.ps1`; both sides are tested against
/// each other.
pub fn miner_argv(miner: &Path, card: &CardConfig) -> Result<Vec<String>, String> {
    miner_argv_with_status(miner, card, &miner_status_path(card.device))
}

/// Same as [`miner_argv`], but with the card's status file supplied by the
/// caller. The supervisor passes a path inside its **own** status directory so
/// two supervisors in one process (or two nodes on one host) never share a
/// `secondary-<device>.log`: sharing it made a test read another test's pool
/// verdict, and on a host running two nodes it would show one node's refusal on
/// the other node's dashboard.
pub fn miner_argv_with_status(
    miner: &Path,
    card: &CardConfig,
    status_file: &Path,
) -> Result<Vec<String>, String> {
    let coin = Coin::parse(&card.coin)
        .ok_or_else(|| format!("`{}` is not a supported coin", card.coin))?;
    let mut v = interpreter_prefix(miner, cfg!(windows));
    v.push(miner.to_string_lossy().into_owned());
    for a in [
        "--coin",
        coin.as_str(),
        "--pool",
        card.pool.as_str(),
        "--address",
        card.address.trim(),
        "--device",
    ] {
        v.push(a.to_string());
    }
    v.push(card.device.to_string());
    v.push("--intensity-percent".into());
    // Locked at DEFAULT_INTENSITY: `card.intensity_percent` is accepted for
    // backwards compatibility with existing configs but never honoured.
    v.push(DEFAULT_INTENSITY.to_string());
    v.push("--status-file".into());
    v.push(status_file.to_string_lossy().into_owned());
    Ok(v)
}

/// Per-device status file the miner wrapper writes its latest pool line to
/// (so `pool disconnected` is the pool's own words, not our guess).
pub fn miner_status_path(device: u32) -> PathBuf {
    // Beside the status file, so a relocated `~/.gpn` (tests, a second node)
    // moves all three files together.
    status_file_in(&default_status_dir(), device)
}

/// The directory the per-device status files live in by default.
pub fn default_status_dir() -> PathBuf {
    status_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(home)
}

/// A card's status file inside a given directory.
pub fn status_file_in(dir: &Path, device: u32) -> PathBuf {
    dir.join(format!("secondary-{device}.log"))
}

/// Ask a card's wrapper to park: a file beside its status file, created while
/// the supervisor wants the card idle and removed when it may mine again. Both
/// wrappers (`.sh` and `.ps1`) poll it every tick and keep the miner suspended
/// while it exists. This is the Windows half of pause: `NtSuspendProcess` on the
/// wrapper would not stop the lolMiner process the wrapper itself started, and
/// the supervisor cannot enumerate that grandchild portably.
pub fn pause_marker_path(status_file: &Path) -> PathBuf {
    let mut s = status_file.as_os_str().to_os_string();
    s.push(".pause");
    PathBuf::from(s)
}

/// Create the pause marker. Returns the path so a caller can log it.
pub fn set_pause_marker(status_file: &Path) -> Result<PathBuf, String> {
    let p = pause_marker_path(status_file);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&p, b"paused\n").map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    Ok(p)
}

/// Remove the pause marker. Absent is success (idempotent).
pub fn clear_pause_marker(status_file: &Path) -> Result<(), String> {
    let p = pause_marker_path(status_file);
    match std::fs::remove_file(&p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", p.display())),
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── supervisor ───────────────────────────────────────────────────────────────

/// Seconds between a crash and the next spawn attempt for the same card.
pub const RESTART_BACKOFF_SECS: u64 = 10;

/// One card's live child.
#[derive(Debug)]
struct Run {
    child: std::process::Child,
    coin: String,
    intensity_percent: u32,
    /// The pool and payout address the running child was actually given.
    /// Row 365(b): a dashboard edit that changed only these was dropped
    /// because `reconcile` compared coin and intensity alone — the API said
    /// `ok:true`, the file changed, and the card kept hashing the old pool.
    pool: String,
    address: String,
    stopped: bool,
    state: String,
    since: u64,
    started_at: u64,
    /// Set when the miner's own status file says the pool refused/closed us.
    detail: String,
}

/// The acting half of the feature: keeps one child per enabled card, stops
/// them while a GPN AI job (or an idle window) owns the GPU, and reports each
/// card's state for the dashboard.
///
/// `reconcile` is the whole state machine and it is pure with respect to the
/// GPU — it only needs the state file's contents and the pause reason, which
/// makes every transition testable with a fake miner on a normal machine.
#[derive(Debug, Default)]
pub struct Supervisor {
    pub miner: PathBuf,
    /// Where each card's wrapper writes its status file. Per supervisor, not
    /// global: see [`Supervisor::with_status_dir`].
    status_dir: PathBuf,
    runs: std::collections::BTreeMap<u32, Run>,
    /// Last spawn failure per device as `(state, detail)`, so a failure is
    /// reported once per state change and not re-logged every tick. The state
    /// is stored, not re-derived from the text at render time: a launcher the
    /// OS refused is not a missing miner (row 321, box 1 2026-11-30 —
    /// `Access is denied. (os error 5)` from `powershell.exe` was shown as
    /// `miner-not-installed` while `lolMiner.exe` existed).
    pub failed: std::collections::BTreeMap<u32, (String, String)>,
    /// Don't respawn a card before this unix time. A wrapper that exits 3
    /// (miner not installed) or 5 (the pool refused us) will do so again in
    /// a second, and respawning every 5 s hammered the pool ~700 times/hour
    /// on box 1 (2026-11-29) while the dashboard said "mining".
    pub retry_at: std::collections::BTreeMap<u32, u64>,
    /// Why a card is parked for a retry: (state, detail, since). Without this a
    /// card that the pool refused is in neither `runs` nor `failed`, so both
    /// `status()` and the dashboard showed `cards: []` while the wrapper logged
    /// `pool-refused` every 60 s — measured on box 1 2026-11-30 (`secondary-status.json`
    /// read `{"updated":…,"cards":[]}` at 06:29 while `secondary-0.log` said
    /// `pool-refused: Authorization problem on all configured pools 0`).
    pub retry_note: std::collections::BTreeMap<u32, (String, String, u64)>,
    /// Consecutive non-transient exits (3 = miner missing, 5 = pool refusal)
    /// per device, used to escalate the retry window. A flat 60 s retry is not
    /// enough: on box 1 (2026-11-30 06:23–06:45Z) six wrapper restarts in ten
    /// minutes made both Ergo pools answer `Error: Worker not authorized` for
    /// the same address that had authorised a share 2 min earlier, and a single
    /// fresh session at 07:58Z authorised and received a job again — i.e. the
    /// retry rate itself kept the card refused. Windows must grow.
    pub retry_count: std::collections::BTreeMap<u32, u32>,
    /// Cards the miner itself refused as unusable devices, with the exact
    /// config that was refused: `(config, detail, since)`. Row 364 (box 1,
    /// 2026-12-04): on an RTX 5070 Ti lolMiner 1.98a printed `Active: false
    /// (Unsupported device or driver version.)` and exited in ~2 s, so the
    /// card cycled `mining` → `pool-disconnected: miner exited` forever and
    /// the dashboard blamed the pool. A device fault is permanent for that
    /// config, so it is parked here — not retried — until the card's config
    /// changes (which is a new question, and the fix for a user who switched
    /// coin/pool/address to escape it) or the node restarts.
    pub unsupported: std::collections::BTreeMap<u32, (CardConfig, String, u64)>,
    /// Row 365(a): which curated pool a card is currently on, by index into
    /// [`Coin::pools`]. A pool that refuses or keeps dropping the session is
    /// abandoned for the next one instead of being retried forever while the
    /// dashboard says `mining`.
    pool_cursor: std::collections::BTreeMap<u32, usize>,
    /// The operator-supplied pool last seen per device, so a failover walk is
    /// not mistaken for an operator change (the two need opposite handling).
    operator_pool: std::collections::BTreeMap<u32, String>,
    /// Consecutive quick failures on the **current** pool (pool, count, last
    /// unix time), so a pool that connects and then drops the session advances
    /// the walk after the second attempt rather than after the first hiccup.
    pool_failures: std::collections::BTreeMap<u32, (String, u32, u64)>,
    /// How many pools this card has already moved away from since the last
    /// successful run, so a two-pool coin cannot bounce between them forever:
    /// once every pool has refused, back off instead of cycling.
    pool_walk: std::collections::BTreeMap<u32, u32>,
    /// Row 371: how much of the miner's own output (the wrapper's
    /// `<status-file>.miner`) has already been read, per device. A pool that
    /// accepts the session and then drops it leaves lolMiner alive and
    /// retrying every 5 s, so there is no exit to reap.
    miner_read: std::collections::BTreeMap<u32, u64>,
    /// Row 371: whether a card has produced a non-zero hash rate since it was
    /// spawned. Uptime alone must not reset the walk: the measured failure was
    /// a process alive for minutes at `0.00 Mh/s`.
    miner_hashed: std::collections::BTreeMap<u32, bool>,
}

/// Seconds to wait before the next spawn after `attempts` consecutive
/// non-transient exits: 60, 120, 240, 480, 960, then 1800 (30 min) forever.
/// Long enough that a pool cannot read us as a reconnect flood, short enough
/// that a fixed pool is picked up within half an hour without a restart.
pub fn retry_delay(attempts: u32) -> u64 {
    const BASE: u64 = 60;
    const CAP: u64 = 1800;
    let shift = attempts.saturating_sub(1).min(5);
    (BASE << shift).min(CAP)
}

/// A child alive this long counts as working, which resets the refusal backoff.
pub const BACKOFF_RESET_SECS: u64 = 300;

impl Supervisor {
    pub fn new(miner: PathBuf) -> Self {
        Self {
            miner,
            status_dir: default_status_dir(),
            runs: Default::default(),
            failed: Default::default(),
            retry_at: Default::default(),
            retry_note: Default::default(),
            retry_count: Default::default(),
            unsupported: Default::default(),
            pool_cursor: Default::default(),
            operator_pool: Default::default(),
            pool_failures: Default::default(),
            pool_walk: Default::default(),
            miner_read: Default::default(),
            miner_hashed: Default::default(),
        }
    }

    /// The card as it should actually run: the operator's fields with the pool
    /// resolved through the failover cursor.
    ///
    /// An operator edit to `pool` resets the walk to the pool they chose (the
    /// edit is the instruction); anything else keeps the cursor, otherwise a
    /// failover would be undone on the very next tick.
    fn effective_card(&mut self, card: &CardConfig) -> CardConfig {
        let mut c = card.clone();
        let Some(coin) = Coin::parse(&card.coin) else {
            return c;
        };
        let pools = coin.pools();
        if pools.is_empty() {
            return c;
        }
        let op = coin
            .normalize_pool(&card.pool)
            .unwrap_or(card.pool.as_str())
            .to_string();
        let idx = if self.operator_pool.get(&card.device) != Some(&op) {
            let i = pools.iter().position(|(_, u)| *u == op).unwrap_or(0);
            self.operator_pool.insert(card.device, op);
            self.pool_cursor.insert(card.device, i);
            self.pool_failures.remove(&card.device);
            self.pool_walk.remove(&card.device);
            i
        } else {
            let i = self.pool_cursor.get(&card.device).copied().unwrap_or(0) % pools.len();
            self.pool_cursor.insert(card.device, i);
            i
        };
        c.pool = pools[idx].1.to_string();
        c
    }

    /// Advance a card to the next curated pool. Returns the log line, or
    /// `None` when this coin has only one pool (nothing to fail over to).
    fn fail_over(&mut self, card: &CardConfig, why: &str) -> Option<String> {
        let coin = Coin::parse(&card.coin)?;
        let pools = coin.pools();
        if pools.len() < 2 {
            return None;
        }
        let walked = self.pool_walk.get(&card.device).copied().unwrap_or(0);
        if walked as usize >= pools.len() - 1 {
            // Every pool in the list has been tried since the last good run.
            return None;
        }
        let cur = self.pool_cursor.get(&card.device).copied().unwrap_or(0) % pools.len();
        let next = (cur + 1) % pools.len();
        self.pool_cursor.insert(card.device, next);
        self.pool_walk.insert(card.device, walked + 1);
        self.pool_failures.remove(&card.device);
        Some(format!(
            "secondary: device {} ({}) pool {} {} — failing over to {}",
            card.device,
            coin.as_str(),
            pools[cur].1,
            why,
            pools[next].1
        ))
    }

    /// Point this supervisor's per-card status files at `dir`.
    ///
    /// Production keeps the default (`~/.gpn`, beside `secondary-status.json`);
    /// tests and a second node on one host use this so they cannot read each
    /// other's pool verdicts.
    pub fn with_status_dir<P: Into<PathBuf>>(mut self, dir: P) -> Self {
        self.status_dir = dir.into();
        self
    }

    /// This supervisor's status file for a card.
    pub fn card_status(&self, device: u32) -> PathBuf {
        status_file_in(&self.status_dir, device)
    }

    /// Row 371: the miner's own output beside the wrapper's status file. The
    /// Windows wrapper redirects lolMiner's stdout/stderr into
    /// `<status-file>.miner`; this is what says `Lost connection` when the pool
    /// drops every session and the wrapper (which only sees an exit) says
    /// nothing at all.
    fn miner_output_path(&self, device: u32) -> PathBuf {
        let mut s = self.card_status(device).into_os_string();
        s.push(".miner");
        PathBuf::from(s)
    }

    /// Start watching a freshly spawned child's own output from its current end
    /// (row 371). The old text belongs to a previous attempt: reading it would
    /// count one pool's failure against the next pool.
    fn watch_miner_output(&mut self, device: u32) {
        let len = std::fs::metadata(self.miner_output_path(device))
            .map(|m| m.len())
            .unwrap_or(0);
        self.miner_read.insert(device, len);
        self.miner_hashed.insert(device, false);
    }

    /// Read only the bytes the miner appended since the last poll and classify
    /// them. Returns `Some(true)` for a lost stratum session, `Some(false)` for
    /// a non-zero hash rate, `None` when nothing conclusive was written.
    fn poll_miner_verdict(&mut self, device: u32) -> Option<bool> {
        let path = self.miner_output_path(device);
        let len = std::fs::metadata(&path).ok()?.len();
        let seen = *self.miner_read.entry(device).or_insert(len);
        if len < seen {
            // The wrapper truncated the file for a new child.
            self.miner_read.insert(device, len);
            return None;
        }
        if len == seen {
            return None;
        }
        let mut f = std::fs::File::open(&path).ok()?;
        f.seek(SeekFrom::Start(seen)).ok()?;
        // A burst of retry lines must not turn into a megabyte read.
        let want = (len - seen).min(65536) as usize;
        let mut buf = vec![0u8; want];
        let n = f.read(&mut buf).ok()?;
        self.miner_read.insert(device, seen + n as u64);
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        let verdict = miner_output_verdict(&text);
        if verdict == Some(false) {
            self.miner_hashed.insert(device, true);
        }
        verdict
    }

    /// Bring the running children in line with `state`, pausing them when
    /// `pause` is `Some`. Returns the lines to log (empty when nothing changed,
    /// which is most ticks).
    pub fn reconcile(
        &mut self,
        state: &SecondaryState,
        pause: Option<&'static str>,
        now: u64,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let wanted: Vec<&CardConfig> = if state.enabled {
            state.cards.iter().collect()
        } else {
            Vec::new()
        };

        // Stop cards that are no longer wanted.
        let keep: Vec<u32> = wanted.iter().map(|c| c.device).collect();
        let gone: Vec<u32> = self
            .runs
            .keys()
            .copied()
            .filter(|d| !keep.contains(d))
            .collect();
        for d in gone {
            if let Some(mut r) = self.runs.remove(&d) {
                stop_child(&mut r.child);
                out.push(format!(
                    "secondary: device {d} ({}) stopped — disabled",
                    r.coin
                ));
            }
            self.failed.remove(&d);
            self.retry_at.remove(&d);
            self.retry_note.remove(&d);
            self.retry_count.remove(&d);
            self.unsupported.remove(&d);
            self.pool_cursor.remove(&d);
            self.operator_pool.remove(&d);
            self.pool_failures.remove(&d);
            self.pool_walk.remove(&d);
            self.miner_read.remove(&d);
            self.miner_hashed.remove(&d);
        }

        for card in wanted {
            // A pause marker left behind by a previous supervisor (killed or
            // restarted while paused) would park this card forever: the wrapper
            // polls the file and nothing in this process would ever clear it,
            // while status still said "mining". Not paused now ⇒ the marker
            // must not exist. Measured on box 1 2026-11-29: the node was
            // restarted at 13:21:33 and the card sat at `paused (supervisor)`
            // from a 13:21:38 marker for the whole run.
            if pause.is_none() {
                let marker = self.card_status(card.device);
                if pause_marker_path(&marker).exists() {
                    match clear_pause_marker(&marker) {
                        Ok(()) => out.push(format!(
                            "secondary: device {} cleared a stale pause marker (supervisor is not paused)",
                            card.device
                        )),
                        Err(e) => out.push(format!(
                            "secondary: device {} stale pause marker could not be cleared: {e}",
                            card.device
                        )),
                    }
                }
            }

            // The card as it should run now, pool resolved through the
            // failover cursor (row 365).
            let effective = self.effective_card(card);

            // A running child whose coin/intensity/pool/address changed is
            // restarted. Row 365(b): pool and address were not compared, so a
            // dashboard edit to either returned `ok:true`, rewrote the file and
            // left the old pool hashing until someone toggled the card.
            if let Some(r) = self.runs.get(&card.device) {
                if r.coin != effective.coin
                    || r.intensity_percent != effective.intensity_percent
                    || r.pool != effective.pool
                    || r.address != effective.address
                {
                    let d = card.device;
                    let old = self.runs.remove(&d).unwrap();
                    let what = if old.coin != effective.coin
                        || old.intensity_percent != effective.intensity_percent
                    {
                        format!(
                            "{} {}% -> {} {}%",
                            old.coin,
                            old.intensity_percent,
                            effective.coin,
                            effective.intensity_percent
                        )
                    } else if old.pool != effective.pool {
                        format!("pool {} -> {}", old.pool, effective.pool)
                    } else {
                        format!("address {} -> {}", old.address, effective.address)
                    };
                    out.push(format!("secondary: device {d} restarting — {what}"));
                    let mut old = old;
                    stop_child(&mut old.child);
                }
            }

            // Start what is not running — unless the miner already refused
            // this exact card as an unusable device (row 364). A different
            // config is a new question, so it clears the verdict and tries.
            if let Some((refused, detail, since)) = self.unsupported.get(&card.device) {
                if *refused == *card {
                    continue;
                }
                let detail = detail.clone();
                let since = *since;
                self.unsupported.remove(&card.device);
                out.push(format!(
                    "secondary: device {} reconfigured — retrying a card the miner refused ({}): {detail}",
                    card.device, since
                ));
            }
            if !self.runs.contains_key(&card.device) {
                if let Some(at) = self.retry_at.get(&card.device) {
                    if now < *at {
                        continue; // backing off after exit 3 / pool refusal
                    }
                    self.retry_at.remove(&card.device);
                    self.retry_note.remove(&card.device);
                }
                match self.spawn(&effective, now) {
                    Ok(r) => {
                        self.failed.remove(&card.device);
                        self.retry_at.remove(&card.device);
                        self.retry_note.remove(&card.device);
                        self.runs.insert(card.device, r);
                        self.watch_miner_output(card.device);
                        out.push(format!(
                            "secondary: device {} {}, intensity {}%, paused={}",
                            card.device,
                            effective.coin,
                            effective.intensity_percent,
                            pause.is_some()
                        ));
                    }
                    Err(e) => {
                        let entry = (spawn_failure_state(&e), e.clone());
                        let first = self.failed.get(&card.device) != Some(&entry);
                        self.failed.insert(card.device, entry);
                        if first {
                            out.push(format!(
                                "secondary: device {} not running — {e}",
                                card.device
                            ));
                        }
                    }
                }
            }

            // Reap a dead child first: everything below assumes a live one.
            let exited = match self.runs.get_mut(&card.device) {
                Some(r) => match r.child.try_wait() {
                    Ok(Some(st)) => Some(st.code().unwrap_or(-1)),
                    _ => None,
                },
                None => None,
            };
            if let Some(code) = exited {
                let coin = match self.runs.remove(&card.device) {
                    Some(r) => {
                        out.push(format!(
                            "secondary: device {} ({}) exited {} — respawning",
                            card.device, r.coin, code
                        ));
                        r.coin
                    }
                    None => card.coin.clone(),
                };
                // A device the miner itself refused (row 364) is permanent
                // for this config: park it with the miner's own line instead
                // of respawning a card that will never hash. The wrapper exits
                // 7 for it and its status file carries the miner's words.
                if code == 7 {
                    let tail = unsupported_device_line(&self.card_status(card.device));
                    let detail = if tail.is_empty() {
                        format!(
                            "miner exited 7: the device was refused by the miner ({})",
                            self.miner.display()
                        )
                    } else {
                        tail
                    };
                    self.retry_note.remove(&card.device);
                    self.retry_at.remove(&card.device);
                    self.retry_count.remove(&card.device);
                    self.unsupported
                        .insert(card.device, (card.clone(), detail.clone(), now));
                    out.push(format!(
                        "secondary: device {} ({coin}) miner-unsupported-device: {detail}",
                        card.device
                    ));
                    continue;
                }
                // Row 365(a): a pool that refuses us (exit 5) is abandoned for
                // the next curated pool instead of being retried forever while
                // the dashboard reports `mining`. With nowhere to fail over to,
                // the backoff below is unchanged.
                let mut respawn_now = false;
                if code == 5 {
                    if let Some(line) = self.fail_over(&effective, "refused") {
                        out.push(line);
                        respawn_now = true;
                    }
                }
                // A pool that accepts the session and then drops it repeatedly
                // (the measured woolypooly case: TCP ok, every stratum session
                // lost, 0.00 Mh/s) is the same fault without exit 5. Two quick
                // failures on one pool advance the walk; a card that stayed up
                // long enough to work does not count.
                if !respawn_now && code != 3 {
                    let tail = last_status_line(&self.card_status(card.device));
                    let kind = classified_state(&tail, "");
                    if kind == "pool-disconnected" || kind == "pool-refused" {
                        let e = self.pool_failures.entry(card.device).or_insert((
                            effective.pool.clone(),
                            0,
                            now,
                        ));
                        if e.0 == effective.pool && now.saturating_sub(e.2) <= BACKOFF_RESET_SECS {
                            e.1 += 1;
                            e.2 = now;
                        } else {
                            *e = (effective.pool.clone(), 1, now);
                        }
                        if e.1 >= 2 {
                            if let Some(line) =
                                self.fail_over(&effective, "keeps dropping the session")
                            {
                                out.push(line);
                                respawn_now = true;
                            }
                        }
                    }
                }
                // Back off on the two exits that are not transient: 3 = the
                // miner binary is missing, 5 = the pool refused our address.
                // Respawning those every 5 s is a loop, not a recovery.
                if !respawn_now && (code == 3 || code == 5) {
                    let attempts = {
                        let c = self.retry_count.entry(card.device).or_insert(0);
                        *c += 1;
                        *c
                    };
                    let delay = retry_delay(attempts);
                    self.retry_at.insert(card.device, now + delay);
                    // Keep the refusal visible while the card is parked. The
                    // wrapper's own last line is the only thing that says WHY,
                    // and a parked card is no longer in `runs` — so without this
                    // the dashboard showed an empty list instead of the refusal.
                    let tail = last_status_line(&self.card_status(card.device));
                    let state = match classified_state(&tail, "") {
                        s if s == "pool-refused" => s,
                        s if s == "miner-not-installed" => s,
                        _ if code == 3 => "miner-not-installed".to_string(),
                        _ => "pool-refused".to_string(),
                    };
                    let detail = if tail.is_empty() {
                        format!("wrapper exited {code}; retrying in {delay} s")
                    } else {
                        tail
                    };
                    self.retry_note.insert(card.device, (state, detail, now));
                    out.push(format!(
                        "secondary: device {} retry in {delay} s after exit {code} (attempt {attempts})",
                        card.device
                    ));
                    continue;
                }
                // Otherwise restart in the same tick: a miner that died must not
                // leave the dashboard empty for one interval before it comes back.
                match self.spawn(&effective, now) {
                    Ok(r) => {
                        self.failed.remove(&card.device);
                        self.retry_count.remove(&card.device);
                        self.runs.insert(card.device, r);
                        self.watch_miner_output(card.device);
                        out.push(format!(
                            "secondary: device {} ({coin}) restarted",
                            card.device
                        ));
                    }
                    Err(e) => {
                        self.failed
                            .insert(card.device, (spawn_failure_state(&e), e.clone()));
                        out.push(format!(
                            "secondary: device {} not running — {e}",
                            card.device
                        ));
                    }
                }
                continue;
            }

            // Row 371: a pool that accepts the session and then drops every
            // stratum connection leaves the miner alive and retrying — no exit
            // code, so the exit-driven failover above never fired. Measured on
            // box 3 2026-12-04 with the first curated pool blocked: minutes of
            // `Lost connection to stratum server … or server not reachable`
            // while the dashboard said `mining`.
            if pause.is_none() && self.runs.contains_key(&card.device) {
                match self.poll_miner_verdict(card.device) {
                    Some(false) => {
                        // Hashing again: this pool is fine.
                        self.pool_failures.remove(&card.device);
                    }
                    Some(true) => {
                        let e = self.pool_failures.entry(card.device).or_insert((
                            effective.pool.clone(),
                            0,
                            now,
                        ));
                        if e.0 == effective.pool && now.saturating_sub(e.2) <= BACKOFF_RESET_SECS {
                            e.1 += 1;
                            e.2 = now;
                        } else {
                            *e = (effective.pool.clone(), 1, now);
                        }
                        let count = e.1;
                        if count >= 2 {
                            if let Some(line) = self.fail_over(
                                &effective,
                                "keeps dropping the session (0 Mh/s, process alive)",
                            ) {
                                out.push(line);
                                if let Some(mut r) = self.runs.remove(&card.device) {
                                    stop_child(&mut r.child);
                                }
                                self.miner_read.remove(&card.device);
                                self.miner_hashed.remove(&card.device);
                            }
                        }
                    }
                    None => {}
                }
            }

            // Pause / resume / read the miner's own verdict.
            let status_file = self.card_status(card.device);
            if let Some(r) = self.runs.get_mut(&card.device) {
                // A child that stayed up long enough to be working is not in a
                // refusal loop: start its backoff from scratch next time. Without
                // this a card that was refused once would carry the escalation
                // for the life of the node (measured reason: box 1's refusals
                // were rate-limit-shaped, not permanent).
                if now.saturating_sub(r.since) >= BACKOFF_RESET_SECS {
                    self.retry_count.remove(&card.device);
                    // Row 371: a process that has been alive for five minutes
                    // while the pool drops every session is NOT a working card
                    // (measured on box 3 2026-12-04: lolMiner alive, 0.00 Mh/s,
                    // `Lost connection` every 5 s). Only a non-zero hash rate
                    // may reset the failover walk.
                    if *self.miner_hashed.get(&card.device).unwrap_or(&false) {
                        self.pool_failures.remove(&card.device);
                        self.pool_walk.remove(&card.device);
                    }
                }
                let want_stopped = pause.is_some();
                if want_stopped && !r.stopped {
                    let marker = suspend(&mut r.child, &status_file);
                    r.stopped = true;
                    r.state = match pause.unwrap_or("") {
                        "idle" => "paused-idle",
                        _ => "paused-for-job",
                    }
                    .into();
                    r.since = now;
                    out.push(match marker {
                        Some(p) => format!(
                            "secondary: device {} ({}) paused ({}) — asked the wrapper to park ({})",
                            card.device,
                            r.coin,
                            pause.unwrap_or(""),
                            p.display()
                        ),
                        None => format!(
                            "secondary: device {} ({}) paused ({})",
                            card.device,
                            r.coin,
                            pause.unwrap_or("")
                        ),
                    });
                } else if !want_stopped && r.stopped {
                    let _ = resume(&mut r.child, &status_file);
                    r.stopped = false;
                    r.state = "mining".into();
                    r.since = now;
                    out.push(format!(
                        "secondary: device {} ({}) resumed",
                        card.device, r.coin
                    ));
                }
                if !r.stopped {
                    // The pool speaks through the miner's own status file; a
                    // `pool-disconnected` or `miner-not-installed` line there
                    // is the pool's verdict, not our guess.
                    let tail = last_status_line(&status_file);
                    if !tail.is_empty() {
                        let want = classified_state(&tail, &r.state);
                        r.detail = tail.clone();
                        if want != r.state {
                            r.state = want.clone();
                            r.since = now;
                            out.push(format!(
                                "secondary: device {} ({}) -> {}: {}",
                                card.device, r.coin, want, tail
                            ));
                        }
                    }
                }
            }
        }
        out
    }

    fn spawn(&self, card: &CardConfig, now: u64) -> Result<Run, String> {
        if !self.miner.exists() {
            return Err(format!(
                "miner not installed: {} (set GPN_SECOND_MINER or install lolMiner)",
                self.miner.display()
            ));
        }
        // Point the wrapper at THIS supervisor's status file. `miner_argv`
        // uses the default `~/.gpn` path, so with a relocated status dir (a
        // second node on the host, or any test) the wrapper wrote its verdict
        // somewhere `status()` never read — measured here: a fake miner that
        // wrote `Unsupported device` then exited 7 had its detail reported as
        // an empty string.
        let argv = miner_argv_with_status(&self.miner, card, &self.card_status(card.device))?;
        let mut cmd = std::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Own process group: pause must stop the wrapper AND the miner it runs,
        // never the wrapper alone (the miner would keep hashing while the
        // dashboard said "paused").
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // `ETXTBSY` (os error 26) is a fork race, not a bad launcher: if any
        // other thread in this process has a file open for writing at the
        // instant of fork, the child inherits that descriptor and exec of a
        // file the descriptor refers to fails with "Text file busy". Measured
        // 2026-11-30 during this suite (a test reported
        // `cannot start …/refusing-miner.sh: Text file busy (os error 26)` while
        // the file was a 20-byte shell script). Retry briefly, and only for
        // that errno — a missing/permission-denied launcher must stay an
        // immediate `miner-launch-failed`.
        let mut child = None;
        for attempt in 0..300u32 {
            match cmd.spawn() {
                Ok(c) => {
                    child = Some(c);
                    break;
                }
                Err(e) if is_text_file_busy(&e) && attempt < 299 => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => return Err(format!("cannot start {}: {e}", argv[0])),
            }
        }
        let child = child.ok_or_else(|| format!("cannot start {}: busy", argv[0]))?;
        Ok(Run {
            child,
            coin: card.coin.clone(),
            intensity_percent: DEFAULT_INTENSITY,
            pool: card.pool.clone(),
            address: card.address.trim().to_string(),
            stopped: false,
            state: "mining".into(),
            since: now,
            started_at: now,
            detail: String::new(),
        })
    }

    pub fn status(&self, now: u64) -> Status {
        let mut cards: Vec<CardStatus> = self
            .runs
            .iter()
            .map(|(d, r)| CardStatus {
                device: *d,
                coin: r.coin.clone(),
                state: r.state.clone(),
                pid: r.child.id(),
                intensity_percent: r.intensity_percent,
                since: r.since,
                detail: r.detail.clone(),
            })
            .collect();
        for (d, (state, why)) in &self.failed {
            if cards.iter().all(|c| c.device != *d) {
                cards.push(CardStatus {
                    device: *d,
                    coin: String::new(),
                    state: state.clone(),
                    pid: 0,
                    intensity_percent: 0,
                    since: now,
                    detail: why.clone(),
                });
            }
        }
        // A card parked for a retry is still a card the operator enabled: say
        // `pool-refused` (or `miner-not-installed`) instead of dropping it out
        // of the list, which read as "nothing is configured".
        // An unsupported device is still a card the operator enabled, and the
        // miner's own line is the only honest explanation (row 364).
        for (d, (_refused, detail, since)) in &self.unsupported {
            if cards.iter().all(|c| c.device != *d) {
                cards.push(CardStatus {
                    device: *d,
                    coin: String::new(),
                    state: "miner-unsupported-device".into(),
                    pid: 0,
                    intensity_percent: 0,
                    since: *since,
                    detail: detail.clone(),
                });
            }
        }
        for (d, (state, detail, since)) in &self.retry_note {
            if cards.iter().all(|c| c.device != *d) {
                cards.push(CardStatus {
                    device: *d,
                    coin: String::new(),
                    state: state.clone(),
                    pid: 0,
                    intensity_percent: 0,
                    since: *since,
                    detail: detail.clone(),
                });
            }
        }
        cards.sort_by_key(|c| c.device);
        Status {
            updated: now,
            cards,
        }
    }

    /// Stop every child (shutdown).
    pub fn shutdown(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (d, mut r) in std::mem::take(&mut self.runs) {
            stop_child(&mut r.child);
            out.push(format!("secondary: device {d} stopped (shutdown)"));
        }
        out
    }
}

/// Row 371: the miner's own words in the bytes appended since the last poll.
/// `Some(true)` = it lost the stratum session, `Some(false)` = it is hashing,
/// `None` = inconclusive. A buffer that contains both is a reconnection that
/// worked, which is why a non-zero hash rate wins.
///
/// `Average speed (15s): 0.00 Mh/s` alone is NOT a verdict: lolMiner prints it
/// once while warming up on a healthy pool, and treating that as a failure would
/// fail over a working card. Only the pool's explicit disconnect sentence counts.
fn miner_output_verdict(appended: &str) -> Option<bool> {
    let mut lost = false;
    let mut hashing = false;
    for line in appended.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("lost connection") || low.contains("server not reachable") {
            lost = true;
        }
        if let Some(pos) = low.rfind("mh/s") {
            let num = low[..pos]
                .trim_end()
                .rsplit(|c: char| !(c.is_ascii_digit() || c == '.'))
                .next()
                .and_then(|t| t.parse::<f64>().ok());
            if num.map(|n| n > 0.0).unwrap_or(false) {
                hashing = true;
            }
        }
    }
    if hashing {
        Some(false)
    } else if lost {
        Some(true)
    } else {
        None
    }
}

/// The card's state from the wrapper's own last line. Pure, so the four
/// verdicts (missing miner / refused address / dropped pool / back to mining)
/// are testable without a file or a process.
fn classified_state(tail: &str, current: &str) -> String {
    let low = tail.to_ascii_lowercase();
    if low.contains("miner-not-installed") {
        "miner-not-installed".into()
    } else if low.contains("miner-launch-failed") {
        "miner-launch-failed".into()
    } else if low.contains("miner-unsupported-device") || low.contains("unsupported device") {
        "miner-unsupported-device".into()
    } else if low.contains("pool-refused") {
        "pool-refused".into()
    } else if low.contains("pool-disconnected") {
        "pool-disconnected".into()
    } else if current == "pool-disconnected"
        || current == "miner-not-installed"
        || current == "miner-launch-failed"
        || current == "pool-refused"
    {
        "mining".into()
    } else {
        current.to_string()
    }
}

/// The state a spawn failure deserves. A missing miner and a launcher the OS
/// refused are different problems with different fixes: the first says install
/// lolMiner, the second says a security product denied spawning the wrapper
/// (row 321 — box 1, 2026-11-30: `cannot start powershell.exe: Access is
/// denied. (os error 5)` while `lolMiner.exe` and the 64-bit `powershell.exe`
/// both worked from an SSH shell).
fn spawn_failure_state(err: &str) -> String {
    if err.starts_with("miner not installed") {
        "miner-not-installed".into()
    } else {
        "miner-launch-failed".into()
    }
}

/// Row 364: the miner's own line that names the device it refused. The status
/// file's last line is usually the generic `All devices deselected or failed
/// compatiblity check.` sentence, which names no card — the line an operator
/// can act on is the one with the device and `Unsupported device` on it. Scan
/// the tail for that and fall back to the last non-empty line.
fn unsupported_device_line(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let mut last = String::new();
    for l in text.lines().rev().take(40) {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        let low = t.to_ascii_lowercase();
        if low.contains("unsupported device") || low.contains("no devices selected") {
            return t.to_string();
        }
        if last.is_empty() {
            last = t.to_string();
        }
    }
    last
}

fn last_status_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| {
            s.lines()
                .rev()
                // `miner stopped` is the wrapper's own shutdown note, not the
                // pool's (or the device's) verdict — row 364: it used to be the
                // last line after every failure, hiding the reason above it.
                .find(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.ends_with("miner stopped")
                })
                .map(|l| l.trim().to_string())
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn signal_group(child: &mut std::process::Child, sig: i32) {
    // Negative pid = the whole group, which is the wrapper and the miner it
    // started. Never send a bare pid: that leaves the miner hashing.
    let pid = child.id() as i32;
    unsafe {
        libc::kill(-pid, sig);
    }
}

#[cfg(unix)]
fn suspend(child: &mut std::process::Child, _status_file: &Path) -> Option<PathBuf> {
    signal_group(child, libc::SIGSTOP);
    None
}

#[cfg(unix)]
fn resume(child: &mut std::process::Child, _status_file: &Path) -> Option<PathBuf> {
    signal_group(child, libc::SIGCONT);
    None
}

/// Windows: there is no SIGSTOP and no process group to signal, so the wrapper
/// is asked to park itself and the miner it started (see `pause_marker_path`).
/// Returns the marker path in the log line the caller prints.
#[cfg(not(unix))]
fn suspend(_child: &mut std::process::Child, status_file: &Path) -> Option<PathBuf> {
    let marker = status_file.to_path_buf();
    match set_pause_marker(&marker) {
        Ok(p) => Some(p),
        Err(e) => {
            // Say it, do not pretend: a card that could not be paused is still
            // hashing and the dashboard must not claim otherwise.
            eprintln!("secondary: pause failed for {}: {e}", status_file.display());
            None
        }
    }
}

#[cfg(not(unix))]
fn resume(_child: &mut std::process::Child, status_file: &Path) -> Option<PathBuf> {
    let marker = status_file.to_path_buf();
    if let Err(e) = clear_pause_marker(&marker) {
        eprintln!(
            "secondary: resume failed for {}: {e}",
            status_file.display()
        );
    }
    None
}

/// Is this the "Text file busy" exec race (`ETXTBSY`)? Unix only; on Windows
/// no errno maps to it, so the answer is always false.
fn is_text_file_busy(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        // `ETXTBSY`: the fork inherited a write descriptor for the launcher.
        // `EAGAIN`: fork itself momentarily refused (thread/task limit) — both
        // are "try again in a few milliseconds", never "this miner is bad".
        // Measured 2026-11-30 under the parallel test suite: with only ETXTBSY
        // retried, 3 of 20 runs still reported a launch failure on the first
        // tick, because the failing errno that time was EAGAIN.
        matches!(e.raw_os_error(), Some(libc::ETXTBSY) | Some(libc::EAGAIN))
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// Stop a child and its whole tree, then reap it (never leave a zombie or an
/// orphaned miner behind).
fn stop_child(child: &mut std::process::Child) {
    #[cfg(unix)]
    signal_group(child, libc::SIGTERM);
    #[cfg(windows)]
    {
        // `child.kill()` ends the wrapper only; lolMiner is ITS child and would
        // keep hashing until the supervisor's job object closes. Kill the tree.
        let pid = child.id().to_string();
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", pid.as_str(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = child.kill();
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = child.kill();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            _ => break,
        }
    }
    #[cfg(unix)]
    signal_group(child, libc::SIGKILL);
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
    let _ = child.wait();
}

// ── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "gpn-secondary-{tag}-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// Wait until every child this supervisor started has really exited.
    ///
    /// The refusal tests used a fixed `sleep(300ms)` before the `reconcile`
    /// that is supposed to reap the child. That is a race, not a wait: on a
    /// loaded machine (this suite runs ~40 tests in parallel, each spawning
    /// shells) `#!/bin/sh exit 5` has not been reaped after 300 ms, so
    /// `reconcile` sees a live child and reports no refusal at all. Measured
    /// 2026-11-30 05:1x PT: 1 test failed in 3 consecutive full-class runs
    /// (`disabling_stops_every_card`, then
    /// `a_parked_card_still_appears_in_the_status_as_pool_refused`, then
    /// `a_repeat_refusal_escalates_the_retry_window` with
    /// `first refusal: 60 s: ["secondary: device 0 ergo, intensity 30%, paused=false"]`),
    /// while single-threaded runs were green every time. Poll the children
    /// instead, with a deadline so a genuinely stuck child still fails loudly.
    #[cfg(unix)]
    fn wait_until_children_exit(sup: &mut Supervisor, deadline: std::time::Duration) {
        let start = std::time::Instant::now();
        loop {
            let all_reaped = sup
                .runs
                .values_mut()
                .all(|r| matches!(r.child.try_wait(), Ok(Some(_))));
            if all_reaped || start.elapsed() > deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Tick until the card is *parked for a retry*, returning every line the
    /// ticks emitted.
    ///
    /// Ticking until the state is reached rather than asserting on a fixed tick
    /// number is what makes this deterministic: a `#!/bin/sh exit 5` wrapper is
    /// frequently reaped **inside the tick that spawned it**, so the refusal
    /// line can appear on tick 1 or tick 2 depending on how loaded the machine
    /// is. Asserting "the second tick must say retry in 60 s" therefore failed
    /// 3 times in 20 parallel runs of this suite (measured 2026-11-30: the
    /// second tick legitimately found the 60 s window already expired because
    /// the park happened at t=100 and the tick was t=200).
    #[cfg(unix)]
    fn tick_until_parked(sup: &mut Supervisor, st: &SecondaryState, from: u64) -> Vec<String> {
        let mut out = Vec::new();
        let mut t = from;
        while t < from + 60 {
            let before = sup.retry_at.get(&0).copied();
            out.extend(sup.reconcile(st, None, t));
            wait_until_children_exit(sup, std::time::Duration::from_secs(10));
            if sup.retry_at.contains_key(&0) && sup.retry_at.get(&0).copied() != before {
                break;
            }
            t += 1;
        }
        out
    }

    fn ergo_card() -> CardConfig {
        CardConfig {
            device: 0,
            coin: "ergo".into(),
            address: "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe".into(),
            pool: "de.ergo.herominers.com:1180".into(),
            intensity_percent: 30,
        }
    }

    #[test]
    fn a_pool_display_name_resolves_to_its_url() {
        // Row 328: the validator compared urls and named names; both forms now
        // resolve to the url the miner is actually given.
        assert_eq!(
            Coin::Ergo.normalize_pool("herominers"),
            Some("de.ergo.herominers.com:1180")
        );
        assert_eq!(
            Coin::Ergo.normalize_pool(" de.ergo.herominers.com:1180 "),
            Some("de.ergo.herominers.com:1180")
        );
        assert_eq!(
            Coin::Ergo.normalize_pool("woolypooly"),
            Some("pool.woolypooly.com:3100")
        );
        assert_eq!(Coin::Ergo.normalize_pool("pool.woolypooly.com:3106"), None);
        assert_eq!(Coin::Ergo.normalize_pool(""), None);
        assert_eq!(
            Coin::Alephium.normalize_pool("k1pool"),
            Some("eu.alph.k1pool.com:1220")
        );

        // A legacy file holding a name is normalised on read, so the supervisor
        // never hands a name to the miner.
        let mut st = SecondaryState {
            enabled: true,
            cards: vec![CardConfig {
                pool: "herominers".into(),
                ..ergo_card()
            }],
        };
        st.normalize_pools();
        assert_eq!(st.cards[0].pool, "de.ergo.herominers.com:1180");
    }

    #[test]
    fn coin_parsing_is_strict() {
        assert_eq!(Coin::parse("Ergo"), Some(Coin::Ergo));
        assert_eq!(Coin::parse(" rvn "), Some(Coin::Ravencoin));
        assert_eq!(Coin::parse("kawpow"), None);
        assert_eq!(Coin::parse(""), None);
    }

    #[test]
    fn a_cut_off_address_is_refused_and_the_message_names_the_length() {
        let err = Coin::Ergo
            .validate_address("9f4QF8Rn5wLhVvjP3g2Kp8sVnTq7YbWc1xZmAoE5rt")
            .unwrap_err();
        assert!(err.contains("51"), "message must state the length: {err}");
    }

    #[test]
    fn a_single_mistyped_character_is_caught_by_the_checksum() {
        // Measured on box 1, 2026-11-30: this is the address that was written to
        // `~/.gpn/secondary.json`, one character off the real payout address
        // (`…UeFf…` vs `…UeEf…`). It is 51 valid base58 characters, so the old
        // shape check passed it and every pool then refused it for hours.
        let typo = "9gmrKSEn7J1wcdUeEfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe";
        let real = "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe";
        assert_eq!(Coin::Ergo.validate_address(real), Ok(()));
        let err = Coin::Ergo.validate_address(typo).unwrap_err();
        assert!(err.contains("checksum"), "must name the checksum: {err}");
        assert!(
            err.contains("Worker not authorized"),
            "must say what the pool would have answered: {err}"
        );
    }

    #[test]
    fn a_ravencoin_address_with_a_bad_checksum_is_refused() {
        let good = "R9NXAVJezHiBnT3ijTpg3JUZre7PxhJWti";
        assert_eq!(Coin::Ravencoin.validate_address(good), Ok(()));
        // Same length, same version byte, last payload byte changed.
        let bad = "R9NXAVJezHiBnT3ijTpg3JUZre7PxhJWtj";
        let err = Coin::Ravencoin.validate_address(bad).unwrap_err();
        assert!(err.contains("checksum"), "must name the checksum: {err}");
    }

    #[test]
    fn the_wrong_coins_address_is_refused_by_shape() {
        // A 34-char Ravencoin address is not a 51-char Ergo one.
        let rvn = "R9NXAVJezHiBnT3ijTpg3JUZre7PxhJWti";
        assert_eq!(Coin::Ravencoin.validate_address(rvn), Ok(()));
        assert!(Coin::Ergo.validate_address(rvn).is_err());
    }

    #[test]
    fn a_non_base58_character_is_named_in_the_error() {
        let err = Coin::Ergo
            .validate_address("9f4QF8Rn5wLhVvjP3g2Kp8sVnTq7YbWc1xZm0oE5rty")
            .unwrap_err();
        assert!(
            err.contains('0'),
            "the offending char must be visible: {err}"
        );
    }

    #[test]
    fn intensity_is_locked_at_the_default_whatever_the_config_says() {
        // Owner, 2026-12-03: the operator cannot raise or lower it. Old configs
        // may carry any number; the miner must still be launched at 30 % and the
        // status must report 30, so "what the card is doing" cannot disagree with
        // "what the config asked for".
        for configured in [0u32, 5, 30, 45, 50, 100] {
            let mut c = ergo_card();
            c.intensity_percent = configured;
            assert_eq!(validate_card(&c), Ok(()), "config {configured} must load");
            let argv =
                miner_argv_with_status(Path::new("/usr/bin/miner"), &c, Path::new("/tmp/s.json"))
                    .expect("argv");
            let i = argv
                .iter()
                .position(|a| a == "--intensity-percent")
                .expect("flag");
            assert_eq!(
                argv[i + 1],
                "30",
                "config {configured} must still run at 30 %"
            );
        }
    }

    #[test]
    fn status_reports_the_locked_intensity() {
        let mut c = ergo_card();
        c.intensity_percent = 45;
        assert_eq!(DEFAULT_INTENSITY, 30);
        // the status struct is written from DEFAULT_INTENSITY; this asserts the
        // constant cannot drift away from the value the argv passes
        let argv =
            miner_argv_with_status(Path::new("/usr/bin/miner"), &c, Path::new("/tmp/s.json"))
                .expect("argv");
        let i = argv
            .iter()
            .position(|a| a == "--intensity-percent")
            .expect("flag");
        assert_eq!(argv[i + 1], DEFAULT_INTENSITY.to_string());
    }

    #[test]
    fn a_pool_outside_the_curated_list_is_refused() {
        let mut c = ergo_card();
        c.pool = "ergo.example-attacker.com:3333".into();
        let err = validate_card(&c).unwrap_err();
        assert!(err.contains("curated"), "{err}");
        assert!(
            err.contains("herominers") && err.contains("woolypooly"),
            "the choices must be listed: {err}"
        );
    }

    #[test]
    fn the_same_card_cannot_be_configured_twice() {
        let a = ergo_card();
        let mut b = a.clone();
        b.coin = "ravencoin".into();
        b.address = "R9NXAVJezHiBnT3ijTpg3JUZre7PxhJWti".into();
        b.pool = "rvn.2miners.com:6060".into();
        b.device = 0;
        let st = SecondaryState {
            enabled: true,
            cards: vec![a, b],
        };
        assert!(st.validate().unwrap_err().contains("twice"));
    }

    #[test]
    fn alephium_accepts_a_live_curated_pool_and_refuses_a_dead_one() {
        // Row 306: Alephium is offered again because two curated pools were
        // measured alive on 2026-11-30, not because the code stopped checking.
        // Judged against a fixed measurement, never the file on disk.
        let now = 1796023300u64;
        let text = report_json(
            "2026-11-30T06:41:40Z",
            &[
                ("alephium", "k1pool", "eu.alph.k1pool.com:1220", true, true),
                (
                    "alephium",
                    "woolypooly",
                    "pool.woolypooly.com:3106",
                    true,
                    true,
                ),
            ],
        );
        let report = parse_report(&text, "test", now).unwrap();
        let mut c = ergo_card();
        c.coin = "alephium".into();
        c.address = "1B4nx1QZe4jfVmyhc1GVVgYufm6MSD1FA6HqEE9tbAMPP".into();
        c.pool = "eu.alph.k1pool.com:1220".into();
        validate_card_with(&c, &report).expect("a measured-live Alephium pool must be accepted");
        assert!(available_coins_with(24.0, &report).contains(&Coin::Alephium));

        // A pool that is not curated is still refused, and the refusal names
        // the curated list rather than blaming the miner.
        c.pool = "de.alephium.herominers.com:1190".into();
        let err = validate_card_with(&c, &report).unwrap_err();
        assert!(err.contains("not a curated alephium pool"), "{err}");
        assert!(err.contains("k1pool"), "{err}");
    }

    #[test]
    fn every_curated_pool_is_non_empty_and_reachable_by_shape() {
        // Row 294: the list is what the dashboard offers, so an empty coin list
        // here means "we advertise a coin nobody can mine".
        for coin in [Coin::Ergo, Coin::Alephium, Coin::Ravencoin] {
            assert!(
                !coin.pools().is_empty(),
                "{coin:?} is offered with no curated pool"
            );
        }
        assert_eq!(Coin::Ergo.pools().len(), 2);
        assert_eq!(Coin::Alephium.pools().len(), 2);
    }

    #[test]
    fn enabling_with_no_card_configured_is_refused() {
        let st = SecondaryState {
            enabled: true,
            cards: vec![],
        };
        assert!(st.validate().is_err());
        // Off with no card is valid (nothing to run, nothing to validate).
        let off = SecondaryState {
            enabled: false,
            cards: vec![],
        };
        assert_eq!(off.validate(), Ok(()));
    }

    /// Row 332: a card that is present is validated whether or not the feature
    /// is enabled. Measured on box 1 on published 0.3.89: with `enabled:false`,
    /// `POST :8099/api/secondary` answered 200 and wrote an address the same
    /// body was refused (`-` is not a base58 character) for when enabled.
    #[test]
    fn a_present_card_is_validated_even_when_disabled() {
        let bad = SecondaryState {
            enabled: false,
            cards: vec![CardConfig {
                device: 0,
                coin: "ergo".into(),
                address: "9fSgJ7Bm-xUxBQJ454".into(),
                pool: "herominers".into(),
                intensity_percent: 30,
            }],
        };
        let err = bad
            .validate()
            .expect_err("a disabled invalid card is not valid");
        assert!(err.contains("base58"), "{err}");

        // The same rule the enabled body gets, so the two cannot diverge.
        let mut on = bad.clone();
        on.enabled = true;
        assert_eq!(on.validate().unwrap_err(), err);

        // A valid card is accepted whether off or on: saving a choice and
        // switching it on later are two separate clicks on the dashboard.
        let good = SecondaryState {
            enabled: false,
            cards: vec![ergo_card()],
        };
        assert_eq!(good.validate(), Ok(()));
    }

    #[test]
    fn an_8gb_card_is_offered_a_coin_because_ergo_dag_no_longer_fits() {
        // Row 294 criterion 5, measured on the 4060 on 2026-11-28: with the GPN
        // node resident (5.91 GiB free) Autolykos v2 fails to allocate
        // (`error in allocating memory 0` / `Unrecoverable memory error`), while
        // an independent torch allocation of 5.5 GiB succeeds on the same card.
        // So Ergo's DAG is > 5.9 GB and an 8 GB card must not be offered it.
        // Alephium's DAG is small enough: row 306 made it mineable again
        // (k1pool + woolypooly verified 2026-11-30), so the 8 GB card is offered
        // Alephium alone — Ergo stays out.
        let coins = available_coins(8.0);
        assert_eq!(coins, vec![Coin::Alephium], "8 GB: {coins:?}");
    }

    #[test]
    fn a_12gb_card_is_offered_ergo_alephium_and_ravencoin() {
        let coins = available_coins(12.0);
        assert_eq!(coins.len(), 3, "{coins:?}");
        assert!(coins.contains(&Coin::Ergo));
        assert!(coins.contains(&Coin::Alephium));
        assert!(coins.contains(&Coin::Ravencoin));
    }

    #[test]
    fn a_16gb_card_is_offered_ergo_alephium_and_ravencoin() {
        let coins = available_coins(16.0);
        assert_eq!(coins.len(), 3, "{coins:?}");
    }

    #[test]
    fn a_job_pauses_the_second_miner_and_idle_wins_the_reason() {
        assert_eq!(pause_reason(false, false), None);
        assert_eq!(pause_reason(true, false), Some("ai-job"));
        assert_eq!(pause_reason(true, true), Some("idle"));
    }

    #[test]
    fn state_round_trips_and_a_missing_file_is_off() {
        let dir = tmpdir("state");
        let p = dir.join("secondary.json");
        assert_eq!(read_state_at(&p).unwrap(), SecondaryState::default());
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        write_state_at(&p, &st).unwrap();
        assert_eq!(read_state_at(&p).unwrap(), st);
        // An out-of-range intensity is COERCED, not rejected (fixed at 30 now):
        // the file must come back saying 30, so what is stored cannot disagree
        // with what the miner is launched at.
        let stale = SecondaryState {
            enabled: true,
            cards: vec![CardConfig {
                intensity_percent: 99,
                ..ergo_card()
            }],
        };
        write_state_at(&p, &stale).expect("coerced, not refused");
        let back = read_state_at(&p).unwrap();
        assert_eq!(back.cards[0].intensity_percent, DEFAULT_INTENSITY);
        assert_eq!(back.cards[0].coin, st.cards[0].coin);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_state_is_an_error_not_an_off_switch() {
        let dir = tmpdir("corrupt");
        let p = dir.join("secondary.json");
        std::fs::write(&p, "{not json").unwrap();
        let e = read_state_at(&p).unwrap_err();
        assert!(e.contains("not valid"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_miner_argv_carries_every_choice_and_no_shell_string() {
        let argv =
            miner_argv(Path::new("/opt/gpn/second-miner-lolminer.sh"), &ergo_card()).unwrap();
        assert_eq!(argv[0], "/opt/gpn/second-miner-lolminer.sh");
        let joined = argv.join(" ");
        for needle in [
            "--coin ergo",
            "--pool de.ergo.herominers.com:1180",
            "--address 9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLe",
            "--device 0",
            "--intensity-percent 30",
            "--status-file",
        ] {
            assert!(
                joined.contains(needle),
                "argv is missing `{needle}`: {joined}"
            );
        }
    }

    // ── windows half (row 294): the wrapper name, the interpreter, the pause file
    #[test]
    fn the_wrapper_is_a_ps1_on_windows_and_a_sh_elsewhere() {
        assert_eq!(default_miner_name(false), "second-miner-lolminer.sh");
        assert_eq!(default_miner_name(true), "second-miner-lolminer.ps1");
    }

    #[test]
    fn a_ps1_wrapper_is_launched_through_powershell_and_a_sh_is_not() {
        let ps1 = Path::new("C:\\gpn\\bin\\scripts\\second-miner-lolminer.ps1");
        let argv = interpreter_prefix(ps1, true);
        assert_eq!(argv[0], "powershell.exe");
        assert!(argv.iter().any(|a| a == "-File"), "{argv:?}");
        assert!(
            argv.iter().any(|a| a == "Bypass"),
            "must not be blocked by policy: {argv:?}"
        );
        // A .sh is an executable image: no interpreter, and off Windows never one.
        assert!(interpreter_prefix(Path::new("/opt/gpn/x.sh"), true).is_empty());
        assert!(interpreter_prefix(ps1, false).is_empty());
        // Case-insensitive extension: Windows ships .PS1 names too.
        assert_eq!(interpreter_prefix(Path::new("C:\\x\\A.PS1"), true).len(), 6);
    }

    #[test]
    fn the_shipped_wrapper_is_found_beside_the_binary_not_only_on_path() {
        let dir = tmpdir("resolve-miner");
        // A bare name that exists nowhere must fall back to the bare name, and
        // the caller then reports `miner-not-installed` — never a silent no-op.
        assert_eq!(
            resolve_miner(Some(&dir), "second-miner-lolminer.ps1"),
            PathBuf::from("second-miner-lolminer.ps1")
        );
        // The release layout: <exe dir>/scripts/<name>.
        let scripts = dir.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let shipped = scripts.join("second-miner-lolminer.ps1");
        std::fs::write(&shipped, "# wrapper\n").unwrap();
        assert_eq!(
            resolve_miner(Some(&dir), "second-miner-lolminer.ps1"),
            shipped
        );
        // Next to the binary is also accepted (a hand-copied install).
        let beside = dir.join("second-miner-lolminer.sh");
        std::fs::write(&beside, "#!/bin/sh\n").unwrap();
        assert_eq!(
            resolve_miner(Some(&dir), "second-miner-lolminer.sh"),
            beside
        );
    }

    #[test]
    fn the_pause_marker_sits_beside_the_miner_status_file() {
        let status = Path::new("/tmp/gpn/secondary-1.log");
        assert_eq!(
            pause_marker_path(status),
            Path::new("/tmp/gpn/secondary-1.log.pause")
        );
        // And for the real per-device path the supervisor will use.
        let real = miner_status_path(3);
        let marker = pause_marker_path(&real);
        assert_eq!(marker, PathBuf::from(format!("{}.pause", real.display())));
        assert!(marker.to_string_lossy().ends_with("secondary-3.log.pause"));
    }

    #[test]
    fn set_then_clear_the_pause_marker_is_idempotent() {
        let dir = tmpdir("pausemarker");
        let status = dir.join("secondary-0.log");
        let marker = set_pause_marker(&status).unwrap();
        assert!(
            marker.exists(),
            "a pause must leave a file the wrapper polls"
        );
        // Clearing twice is success: a card that is not paused has nothing to undo.
        clear_pause_marker(&status).unwrap();
        assert!(!marker.exists());
        clear_pause_marker(&status).unwrap();
        // And the wrapper contract is the same file name the .sh/.ps1 derive.
        assert_eq!(
            marker.file_name().unwrap().to_string_lossy(),
            "secondary-0.log.pause"
        );
    }

    // ── supervisor (unix: it signals a real process group) ──────────────────
    #[cfg(unix)]
    fn fake_miner(dir: &Path) -> PathBuf {
        let p = dir.join("fake-miner.sh");
        std::fs::write(&p, "#!/bin/sh\nwhile true; do sleep 1; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn the_supervisor_starts_pauses_and_resumes_a_card() {
        let dir = tmpdir("sup-start");
        let miner = fake_miner(&dir);
        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };

        let lines = sup.reconcile(&st, None, 100);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("device 0 ergo") && l.contains("paused=false")),
            "the startup line must state coin + intensity + paused: {lines:?}"
        );
        let s = sup.status(101);
        assert_eq!(s.cards.len(), 1);
        assert_eq!(s.cards[0].state, "mining");
        assert!(s.cards[0].pid > 0);

        // An AI job: the whole group is stopped, and the dashboard says why.
        let lines = sup.reconcile(&st, Some("ai-job"), 110);
        assert!(
            lines.iter().any(|l| l.contains("paused (ai-job)")),
            "{lines:?}"
        );
        assert_eq!(sup.status(111).cards[0].state, "paused-for-job");

        // Idle while paused: the reason is renamed, not re-signalled.
        let lines = sup.reconcile(&st, Some("idle"), 120);
        assert!(lines.is_empty(), "no state change, no log line: {lines:?}");

        // Job over: mining again, and the pid is the same process.
        let pid_before = sup.status(121).cards[0].pid;
        let lines = sup.reconcile(&st, None, 130);
        assert!(lines.iter().any(|l| l.contains("resumed")), "{lines:?}");
        let s = sup.status(131);
        assert_eq!(s.cards[0].state, "mining");
        assert_eq!(s.cards[0].pid, pid_before, "resume must not respawn");

        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_dead_miner_is_reported_and_respawned() {
        let dir = tmpdir("sup-dead");
        let miner = fake_miner(&dir);
        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        sup.reconcile(&st, None, 100);
        let pid = sup.status(100).cards[0].pid;

        // Kill it the way an operator would (task manager / kill).
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        wait_until_children_exit(&mut sup, std::time::Duration::from_secs(10));

        let lines = sup.reconcile(&st, None, 200);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("exited") && l.contains("respawning")),
            "a killed second miner must be visible, not silent: {lines:?}"
        );
        // GPN is untouched by design; the second miner is simply restarted.
        let s = sup.status(201);
        assert!(s.cards[0].pid != pid, "a new process must be running");
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_pause_marker_from_a_previous_supervisor_is_cleared() {
        let dir = tmpdir("sup-stale-pause");
        let miner = fake_miner(&dir);
        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };

        // The marker a killed supervisor left behind: the wrapper polls it and
        // parks the miner, so nothing would ever mine again.
        let status = sup.card_status(0);
        let marker = pause_marker_path(&status);
        set_pause_marker(&status).unwrap();
        assert!(marker.exists());

        let lines = sup.reconcile(&st, None, 100);
        assert!(
            lines.iter().any(|l| l.contains("stale pause marker")),
            "the stale marker must be named, not silently removed: {lines:?}"
        );
        assert!(
            !marker.exists(),
            "an unpaused supervisor must not leave the card parked"
        );

        // While the supervisor itself is paused, a marker the wrapper is
        // honouring is left alone (on Windows `suspend()` is what writes it;
        // on unix the signal does the parking, and the file is inert).
        set_pause_marker(&status).unwrap();
        let _ = sup.reconcile(&st, Some("ai-job"), 110);
        assert!(marker.exists(), "a real pause must not be undone");
        let _ = sup.reconcile(&st, None, 120);
        assert!(!marker.exists(), "resuming must clear it");

        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn an_exit_3_or_5_is_backed_off_not_respawned_in_a_loop() {
        let dir = tmpdir("sup-backoff");
        // A wrapper that refuses this card: exit 5 = the pool refused us.
        let miner = dir.join("refusing-miner.sh");
        std::fs::write(&miner, "#!/bin/sh\nexit 5\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let lines = tick_until_parked(&mut sup, &st, 100);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("retry in 60 s after exit 5")),
            "a refused card must back off, not hammer: {lines:?}"
        );
        // Inside the window: no respawn attempt at all.
        let at = *sup.retry_at.get(&0).expect("the card must be parked");
        let inside = sup.reconcile(&st, None, at - 1);
        assert!(
            inside.is_empty(),
            "nothing to do while backing off: {inside:?}"
        );
        // After it: a fresh attempt is made.
        let lines = sup.reconcile(&st, None, at + 1);
        assert!(!lines.is_empty(), "the window must expire: {lines:?}");
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_repeat_refusal_escalates_the_retry_window() {
        // Box 1, 2026-11-30: six wrapper restarts in ten minutes made both Ergo
        // pools refuse an address that had authorised 2 min earlier; a single
        // fresh session 70 min later authorised and got a job. So a flat 60 s
        // retry is itself the fault — each refusal must wait longer.
        assert_eq!(retry_delay(1), 60);
        assert_eq!(retry_delay(2), 120);
        assert_eq!(retry_delay(3), 240);
        assert_eq!(retry_delay(5), 960);
        assert_eq!(retry_delay(6), 1800);
        assert_eq!(
            retry_delay(500),
            1800,
            "the window is capped, never unbounded"
        );

        let dir = tmpdir("sup-escalate");
        let miner = dir.join("refusing-miner.sh");
        std::fs::write(&miner, "#!/bin/sh\nexit 5\n").unwrap();
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let first = tick_until_parked(&mut sup, &st, 100);
        assert!(
            first
                .iter()
                .any(|l| l.contains("retry in 60 s after exit 5")),
            "first refusal: 60 s: {first:?}"
        );
        // The window expires, the card is tried again and refused again.
        let first_at = *sup
            .retry_at
            .get(&0)
            .expect("parked after the first refusal");
        let second = tick_until_parked(&mut sup, &st, first_at + 1);
        assert!(
            second
                .iter()
                .any(|l| l.contains("retry in 120 s after exit 5 (attempt 2)")),
            "second refusal must wait twice as long: {second:?}"
        );
        // And it really is parked that long: the middle of the 120 s window
        // must stay empty, and its end must start a new attempt.
        let second_at = *sup
            .retry_at
            .get(&0)
            .expect("parked after the second refusal");
        assert!(
            second_at >= first_at + 120,
            "the second window is at least twice the first: {first_at} -> {second_at}"
        );
        let inside = sup.reconcile(&st, None, second_at - 1);
        assert!(inside.is_empty(), "still backing off: {inside:?}");
        let after = sup.reconcile(&st, None, second_at + 1);
        assert!(!after.is_empty(), "the 120 s window must expire: {after:?}");
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Row 364 (box 1, 2026-12-04): on an RTX 50-series card lolMiner 1.98a
    /// printed `Active: false (Unsupported device or driver version.)` and
    /// exited, and the supervisor reported `pool-disconnected: miner exited` —
    /// a card that cannot be used at all looked like a pool outage, respawned
    /// every 5 s forever, and `state` flickered back to `mining` because the
    /// wrapper had just started. A device the miner refuses is not the pool's
    /// fault: it must be reported once, naming the miner's own line, and not
    /// retried until the card is reconfigured.
    #[cfg(unix)]
    #[test]
    fn an_unsupported_device_is_reported_and_not_respawned() {
        let dir = tmpdir("sup-unsupported");
        let miner = dir.join("unsupported-miner.sh");
        std::fs::write(
            &miner,
            r#"#!/bin/sh
status=""
while [ $# -gt 0 ]; do
  case "$1" in
    --status-file) status=$2; shift 2;;
    *) shift 2;;
  esac
done
{
  printf '%s starting alephium via lolMiner.exe\n' "$(date -u +%H:%M:%SZ)"
  printf '%s Device 0: NVIDIA GeForce RTX 5070 Ti (16302 MByte) Active: false (Unsupported device or driver version.)\n' "$(date -u +%H:%M:%SZ)"
  printf '%s All devices deselected or failed compatiblity check. Closing lolMiner\n' "$(date -u +%H:%M:%SZ)"
} >> "$status"
exit 7
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let mut lines = sup.reconcile(&st, None, 100);
        wait_until_children_exit(&mut sup, std::time::Duration::from_secs(10));
        lines.extend(sup.reconcile(&st, None, 101));
        assert!(
            lines.iter().any(|l| l.contains("miner-unsupported-device")),
            "the exit must be named as a device fault, not a pool one: {lines:?}"
        );
        let status = sup.status(102);
        let card = status
            .cards
            .iter()
            .find(|c| c.device == 0)
            .expect("the card must stay visible");
        assert_eq!(card.state, "miner-unsupported-device", "{status:?}");
        assert!(
            card.detail.contains("Unsupported device") && card.detail.contains("5070 Ti"),
            "the detail must carry the miner's own line and the device: {card:?}"
        );
        // Not a respawn loop: later ticks do nothing and start no child.
        for t in 110..120 {
            assert!(
                sup.reconcile(&st, None, t).is_empty(),
                "an unsupported device must not be retried every tick"
            );
        }
        assert!(sup.runs.is_empty(), "no child may be spawned for it");
        // A reconfiguration (a different card config) is a new question.
        let mut changed = ergo_card();
        changed.pool = "eu.ergo.herominers.com:1180".into();
        let again = sup.reconcile(
            &SecondaryState {
                enabled: true,
                cards: vec![changed],
            },
            None,
            120,
        );
        assert!(
            !again.is_empty(),
            "changing the card config must retry it: {again:?}"
        );
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_pool_or_address_change_restarts_the_card_with_the_new_argv() {
        // Row 365(b), measured on box 3 2026-12-04: `POST /api/secondary` that
        // changed only `pool` returned `ok:true`, rewrote `secondary.json`, and
        // the card kept hashing the old pool until someone toggled it.
        let dir = tmpdir("sup-poolchange");
        let argv_log = dir.join("argv.log");
        let miner = dir.join("capture-miner.sh");
        std::fs::write(
            &miner,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nsleep 300\n",
                argv_log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let mut st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        sup.reconcile(&st, None, 100);

        // Change ONLY the pool, as the dashboard does.
        st.cards[0].pool = "pool.woolypooly.com:3100".into();
        let lines = sup.reconcile(&st, None, 110);
        assert!(
            lines.iter().any(|l| l.contains(
                "restarting — pool de.ergo.herominers.com:1180 -> pool.woolypooly.com:3100"
            )),
            "a pool change must be named and must restart the card: {lines:?}"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read_to_string(&argv_log)
            .map(|s| s.lines().count())
            .unwrap_or(0)
            < 2
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let seen = std::fs::read_to_string(&argv_log).unwrap();
        let last = seen.lines().last().unwrap_or("");
        assert!(
            last.contains("--pool pool.woolypooly.com:3100"),
            "the restarted child must carry the new pool: {seen:?}"
        );

        // And an address-only change does the same.
        st.cards[0].address = "9gmrKSEn7J1wcdUeFfjnshKK2vpwTNUAjbaYkMBSrxvpxfaiNLf".into();
        let lines = sup.reconcile(&st, None, 120);
        assert!(
            lines.iter().any(|l| l.contains("restarting — address ")),
            "an address change must restart the card: {lines:?}"
        );
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_refusing_pool_fails_over_to_the_next_curated_pool() {
        // Row 365(a): box 3 measured `pool.woolypooly.com:3106` accepting TCP
        // and then dropping every stratum session (0.00 Mh/s for 4+ min) while
        // `eu.alph.k1pool.com:1220` authorised and mined at 234 Mh/s. The card
        // must walk to the next curated pool on its own, naming both.
        let dir = tmpdir("sup-failover");
        let argv_log = dir.join("argv.log");
        let miner = dir.join("refusing-miner.sh");
        std::fs::write(
            &miner,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nexit 5\n",
                argv_log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![CardConfig {
                device: 0,
                coin: "alephium".into(),
                address: "1BoatSLRHtKNngkdXEeobR76b53LETtpyT".into(),
                pool: "pool.woolypooly.com:3106".into(),
                intensity_percent: 30,
            }],
        };
        let mut lines = Vec::new();
        for t in 100..110 {
            lines.extend(sup.reconcile(&st, None, t));
            wait_until_children_exit(&mut sup, std::time::Duration::from_secs(10));
        }
        assert!(
            lines.iter().any(|l| l.contains(
                "pool pool.woolypooly.com:3106 refused — failing over to eu.alph.k1pool.com:1220"
            )),
            "the refusal must name the old and the new pool: {lines:?}"
        );
        let seen = std::fs::read_to_string(&argv_log).unwrap_or_default();
        assert!(
            seen.lines()
                .any(|l| l.contains("--pool eu.alph.k1pool.com:1220")),
            "the next child must actually be given the next pool: {seen:?}"
        );
        // Both pools have now refused: it parks instead of bouncing forever.
        assert!(
            lines.iter().any(|l| l.contains("retry in")),
            "an exhausted pool list must back off, not cycle: {lines:?}"
        );
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lost_stratum_session_is_a_pool_fault_not_silence() {
        // Row 371: box 3 2026-12-04, first curated pool blocked — the miner's
        // own words, which the wrapper never repeats in its status file.
        assert_eq!(
            miner_output_verdict(
                "\u{1b}[38;2;255;165;000mLost connection to stratum server pool.woolypooly.com:3106 or server not reachable. \n"
            ),
            Some(true)
        );
        // Hashing wins over a single dropped line: the session came back.
        assert_eq!(
            miner_output_verdict(
                "Lost connection to stratum server pool.woolypooly.com:3106 or server not reachable.\nAverage speed (15s): 205.73 Mh/s\n"
            ),
            Some(false)
        );
        // A zero rate on its own is a warm-up line, not a verdict.
        assert_eq!(
            miner_output_verdict("Average speed (15s): 0.00 Mh/s\n"),
            None
        );
        assert_eq!(
            miner_output_verdict("Connected to: eu.alph.k1pool.com:1220\n"),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_miner_alive_at_zero_hash_rate_fails_over() {
        // Row 371's live half, reproduced: the pool drops every session and
        // lolMiner stays alive retrying, so nothing exits and the exit-driven
        // failover above can never fire. The card must still walk to the next
        // curated pool.
        let dir = tmpdir("sup-stalled");
        let argv_log = dir.join("argv.log");
        let miner = dir.join("stalled-miner.sh");
        std::fs::write(
            &miner,
            format!(
                "#!/bin/sh\nall=\"$*\"\nst=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --status-file) st=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\nprintf '%s\\n' \"$all\" >> {}\ni=0\nwhile [ $i -lt 20 ]; do\n  printf 'Lost connection to stratum server or server not reachable.\\nAverage speed (15s): 0.00 Mh/s\\n' >> \"$st.miner\"\n  sleep 0.2\n  i=$((i+1))\ndone\nexec sleep 60\n",
                argv_log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![CardConfig {
                device: 0,
                coin: "alephium".into(),
                address: "1B4nx1QZe4jfVmyhc1GVVgYufm6MSD1FA6HqEE9tbAMPP".into(),
                pool: "pool.woolypooly.com:3106".into(),
                intensity_percent: 30,
            }],
        };
        let mut lines = Vec::new();
        for t in 100..108 {
            lines.extend(sup.reconcile(&st, None, t));
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        assert!(
            lines.iter().any(|l| l.contains(
                "pool pool.woolypooly.com:3106 keeps dropping the session (0 Mh/s, process alive) — failing over to eu.alph.k1pool.com:1220"
            )),
            "a live miner at 0.00 Mh/s must walk to the next pool: {lines:?}"
        );
        let seen = std::fs::read_to_string(&argv_log).unwrap_or_default();
        assert!(
            seen.lines()
                .any(|l| l.contains("--pool eu.alph.k1pool.com:1220")),
            "the next child must actually be given the next pool: {seen:?}"
        );
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_pool_change_is_visible_in_the_wrapper_status_log() {
        // The row's done-when asks for the new argv in `secondary-0.log`. The
        // wrapper is what writes that file, so it must name the pool it uses.
        let sh = std::fs::read_to_string("../scripts/second-miner-lolminer.sh").unwrap();
        assert!(
            sh.contains("pool $POOL"),
            "the unix wrapper must log the pool it was given"
        );
        let ps1 = std::fs::read_to_string("../scripts/second-miner-lolminer.ps1").unwrap();
        assert!(
            ps1.contains("pool {3}"),
            "the Windows wrapper must log the pool it was given"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_parked_card_still_appears_in_the_status_as_pool_refused() {
        // Box 1, 2026-11-30: while the pool refused the address the wrapper was
        // parked for a 60 s retry, so the card was in neither `runs` nor
        // `failed` and `secondary-status.json` read `cards: []` — the dashboard
        // said "nothing configured" for a card that was actively being refused.
        let dir = tmpdir("sup-parked-status");
        let miner = dir.join("refusing-miner.sh");
        std::fs::write(&miner, "#!/bin/sh\nexit 5\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&miner, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let _ = tick_until_parked(&mut sup, &st, 100);
        let at = *sup.retry_at.get(&0).expect("the card must be parked");
        let status = sup.status(at - 1);
        let card = status
            .cards
            .iter()
            .find(|c| c.device == 0)
            .expect("a parked card must not disappear from the status list");
        assert_eq!(card.state, "pool-refused", "{status:?}");

        // Once the retry window expires and the card is unreachable again the
        // note must be replaced, not accumulated.
        let _ = tick_until_parked(&mut sup, &st, at + 1);
        let again = sup.status(
            sup.retry_at
                .get(&0)
                .copied()
                .expect("parked again after the retry"),
        );
        assert_eq!(again.cards.len(), 1, "one note per device: {again:?}");
        let _ = sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pool_refusal_is_its_own_state_not_a_disconnect() {
        // The wrapper writes the pool's own words; the dashboard must say
        // "refused", not "disconnected", and must return to mining only when
        // the wrapper stops saying it.
        let refused = classified_state(
            "pool-refused: Error: Worker not authorized: 9gmr...",
            "mining",
        );
        assert_eq!(refused, "pool-refused");
        assert_eq!(
            classified_state("pool-disconnected: miner exited 134", "mining"),
            "pool-disconnected"
        );
        assert_eq!(
            classified_state("miner-not-installed: lolMiner not found", "mining"),
            "miner-not-installed"
        );
        // A later line that is not a verdict clears the complaint.
        assert_eq!(
            classified_state("starting ergo via lolMiner.exe", "pool-refused"),
            "mining"
        );
        assert_eq!(
            classified_state("starting ergo via lolMiner.exe", "mining"),
            "mining"
        );
    }

    #[cfg(unix)]
    #[test]
    fn disabling_stops_every_card() {
        let dir = tmpdir("sup-off");
        let miner = fake_miner(&dir);
        let mut sup = Supervisor::new(miner).with_status_dir(&dir);
        let mut st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        sup.reconcile(&st, None, 100);
        st.enabled = false;
        let lines = sup.reconcile(&st, None, 110);
        assert!(
            lines.iter().any(|l| l.contains("stopped — disabled")),
            "{lines:?}"
        );
        assert!(sup.status(111).cards.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The loop's own seam, not `reconcile`'s: an operator who switches dual
    /// mining **off** must see the card stop. `reconcile` handled it correctly
    /// and its unit test was green, while the caller in `gpn_node.rs` skipped
    /// the call whenever `enabled == false` — so on box 1 (2026-11-29) the
    /// dashboard answered `ok:true`, the config on disk said `enabled:false`,
    /// and lolMiner kept hashing with `secondary-status.json` still reporting
    /// `mining` and a live pid.
    #[cfg(unix)]
    #[test]
    fn a_tick_applies_an_off_choice_so_a_running_card_stops() {
        let dir = tmpdir("sup-tick-off");
        let miner = fake_miner(&dir);
        let state = dir.join("secondary.json");
        let status = dir.join("secondary-status.json");
        let mut sup = Supervisor::new(miner).with_status_dir(&dir);

        write_state_at(
            &state,
            &SecondaryState {
                enabled: true,
                cards: vec![ergo_card()],
            },
        )
        .unwrap();
        let t = tick(&mut sup, &state, &status, None, 100).unwrap();
        assert!(!is_off(&t.state));
        assert_eq!(sup.status(100).cards.len(), 1, "the card must be running");

        // The operator switches it off in the dashboard.
        write_state_at(
            &state,
            &SecondaryState {
                enabled: false,
                cards: Vec::new(),
            },
        )
        .unwrap();
        let t = tick(&mut sup, &state, &status, None, 110).unwrap();
        assert!(
            t.lines.iter().any(|l| l.contains("stopped — disabled")),
            "{:?}",
            t.lines
        );
        assert!(is_off(&t.state));
        assert!(sup.status(110).cards.is_empty());
        // And the file a browser reads agrees with the process table.
        let on_disk: Status =
            serde_json::from_str(&std::fs::read_to_string(&status).unwrap()).unwrap();
        assert!(
            on_disk.cards.is_empty(),
            "status file still lists a card: {on_disk:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_miner_binary_is_miner_not_installed_and_never_crashes() {
        let dir = tmpdir("sup-nominer");
        let mut sup = Supervisor::new(dir.join("absent-miner")).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let lines = sup.reconcile(&st, None, 100);
        assert!(lines.iter().any(|l| l.contains("not running")), "{lines:?}");
        let s = sup.status(101);
        assert_eq!(s.cards.len(), 1);
        assert_eq!(s.cards[0].state, "miner-not-installed");
        // Second tick: the same failure is not re-logged every 5 s.
        assert!(sup.reconcile(&st, None, 105).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launcher the OS refuses must not be reported as a missing miner.
    /// Row 321: box 1 told the operator to install lolMiner while the real
    /// failure was `powershell.exe` being denied at launch by a security
    /// product. The file exists here, so `spawn` gets past the existence
    /// check and the exec is refused — the state must say so.
    #[cfg(unix)]
    #[test]
    fn an_unexecutable_launcher_is_miner_launch_failed_not_miner_not_installed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("sup-launchfail");
        let wrapper = dir.join("poweshell-not-a-miner");
        std::fs::write(&wrapper, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut sup = Supervisor::new(wrapper).with_status_dir(&dir);
        let st = SecondaryState {
            enabled: true,
            cards: vec![ergo_card()],
        };
        let lines = sup.reconcile(&st, None, 100);
        assert!(lines.iter().any(|l| l.contains("not running")), "{lines:?}");
        let s = sup.status(101);
        assert_eq!(s.cards.len(), 1);
        assert_eq!(
            s.cards[0].state, "miner-launch-failed",
            "a refused launcher must not be blamed on the miner: {s:?}"
        );
        assert!(
            s.cards[0].detail.contains("os error"),
            "the OS error must survive into the detail: {s:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// True when `a` names a file inside the `.gpn` directory. Separator-agnostic:
    /// on Windows `miner_status_path()` renders `.\.gpn\secondary-0.log`, and a
    /// literal `".gpn/"` filter found nothing there (CI red on 59c7bcc4, 2026-11-28).
    fn is_gpn_dir_path(a: &str) -> bool {
        let norm = a.replace('\\', "/");
        let s = norm.strip_prefix("./").unwrap_or(norm.as_str());
        s.starts_with(".gpn/") || s.contains("/.gpn/")
    }

    #[test]
    fn is_gpn_dir_path_matches_both_separators() {
        assert!(is_gpn_dir_path("/home/x/.gpn/secondary-0.log"));
        assert!(is_gpn_dir_path(".\\.gpn\\secondary-0.log"));
        assert!(is_gpn_dir_path("./.gpn/secondary-0.log"));
        assert!(!is_gpn_dir_path("/opt/lolminer"));
        assert!(!is_gpn_dir_path("de.ergo.herominers.com:1180"));
        assert!(!is_gpn_dir_path("/opt/.gpnx/status.log"));
    }

    #[test]
    fn the_miner_is_never_handed_a_gpn_account_file() {
        // Coin-B earnings must stay outside GPN's books. The strongest cheap
        // guarantee is that the miner process is given no GPN key material at
        // all: its argv carries the operator's own coin address and one status
        // file, nothing else.
        let argv = miner_argv(Path::new("/opt/lolminer"), &ergo_card()).unwrap();
        let joined = argv.join(" ");
        assert!(!joined.contains("account_key"), "{joined}");
        assert!(!joined.contains("keystore"), "{joined}");
        assert!(!joined.contains("gpu.lock"), "{joined}");
        let paths: Vec<&String> = argv.iter().filter(|a| is_gpn_dir_path(a)).collect();
        assert_eq!(
            paths.len(),
            1,
            "only the status file may live under ~/.gpn: {argv:?}"
        );
        assert!(
            paths[0].ends_with(".log"),
            "the one ~/.gpn path must be the miner's own log: {argv:?}"
        );
    }

    #[test]
    fn status_round_trips_and_a_missing_file_reads_as_empty() {
        let dir = tmpdir("status");
        let p = dir.join("secondary-status.json");
        assert_eq!(read_status_at(&p), Status::default());
        let st = Status {
            updated: 123,
            cards: vec![CardStatus {
                device: 0,
                coin: "ergo".into(),
                state: "mining".into(),
                pid: 42,
                intensity_percent: 30,
                since: 100,
                detail: "accepted (12 ms)".into(),
            }],
        };
        write_status_at(&p, &st).unwrap();
        assert_eq!(read_status_at(&p), st);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── row 315: availability is a measurement, not a constant ────────────

    fn report_json(checked: &str, rows: &[(&str, &str, &str, bool, bool)]) -> String {
        let results: Vec<String> = rows
            .iter()
            .map(|(coin, name, url, required, ok)| {
                format!(
                    r#"{{"coin":"{coin}","name":"{name}","url":"{url}","required":{required},"ok":{ok}}}"#
                )
            })
            .collect();
        format!(
            r#"{{"checked_at":"{checked}","results":[{}]}}"#,
            results.join(",")
        )
    }

    #[test]
    fn rfc3339_timestamps_map_to_epoch_seconds() {
        assert_eq!(rfc3339_to_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_to_epoch("2026-11-28T23:57:51Z"), Some(1795910271));
        assert_eq!(
            rfc3339_to_epoch("2026-11-28T23:57:51.070Z"),
            Some(1795910271)
        );
        // +02:00 is two hours *earlier* in UTC.
        assert_eq!(
            rfc3339_to_epoch("2026-11-29T01:57:51+02:00"),
            Some(1795910271)
        );
        assert_eq!(rfc3339_to_epoch("not a date"), None);
    }

    #[test]
    fn a_coin_whose_pools_all_fail_disappears_with_the_reason() {
        // The exact row-315 shape: alephium is in the catalogue, every measured
        // pool is dead, so it must not be offered — and the reason must name a
        // pool that failed rather than "unavailable".
        let now = 1795996671u64;
        let text = report_json(
            "2026-11-28T23:57:51Z",
            &[
                (
                    "ergo",
                    "herominers",
                    "de.ergo.herominers.com:1180",
                    true,
                    true,
                ),
                (
                    "alephium",
                    "herominers",
                    "alephium.herominers.com:1190",
                    false,
                    false,
                ),
                (
                    "alephium",
                    "2miners",
                    "alephium.2miners.com:2020",
                    false,
                    false,
                ),
            ],
        );
        let report = parse_report(&text, "test", now).unwrap();
        assert!(!report.stale, "12 h old must be fresh");
        let a = coin_availability_with(Coin::Alephium, &report);
        assert!(!a.available, "{a:?}");
        assert!(
            a.reason.contains("alephium.herominers.com:1190"),
            "{}",
            a.reason
        );
        assert!(a.reason.contains("2miners"), "{}", a.reason);
        let e = coin_availability_with(Coin::Ergo, &report);
        assert!(e.available && e.reason.is_empty(), "{e:?}");
        assert_eq!(e.measured_at.as_deref(), Some("2026-11-28T23:57:51Z"));
    }

    #[test]
    fn a_coin_that_comes_back_is_offered_again_without_a_code_change() {
        // The other half of row 315: an Alephium pool answering re-opens the
        // coin from the measurement alone. Under the old constant this could
        // never happen.
        let now = 1795996671u64;
        let text = report_json(
            "2026-11-28T23:57:51Z",
            &[(
                "alephium",
                "herominers",
                "alephium.herominers.com:1190",
                true,
                true,
            )],
        );
        let report = parse_report(&text, "test", now).unwrap();
        let a = coin_availability_with(Coin::Alephium, &report);
        assert!(a.available, "{a:?}");
        assert!(available_coins_with(24.0, &report).contains(&Coin::Alephium));
    }

    #[test]
    fn a_stale_measurement_falls_back_and_says_so() {
        let now = 1795996671u64;
        let text = report_json(
            "2026-11-01T00:00:00Z",
            &[(
                "ergo",
                "herominers",
                "de.ergo.herominers.com:1180",
                true,
                false,
            )],
        );
        let report = parse_report(&text, "test", now).unwrap();
        assert!(report.stale);
        assert!(report.age_secs.unwrap() > POOLS_REPORT_MAX_AGE_SECS);
        let e = coin_availability_with(Coin::Ergo, &report);
        // Fresh-vs-stale must not silently change the answer: built-in Ergo is
        // offered, and the reason states the measurement was too old to use.
        assert!(e.available, "{e:?}");
        assert!(e.reason.contains("stale"), "{}", e.reason);
        assert!(e.stale);
    }

    #[test]
    fn an_undated_measurement_is_not_believed() {
        let now = 1795996671u64;
        let text = r#"{"results":[{"coin":"ergo","name":"x","url":"y","ok":true}]}"#;
        let report = parse_report(text, "test", now).unwrap();
        assert!(report.stale, "a file with no checked_at cannot be dated");
    }

    #[test]
    fn a_measured_dead_ergo_pool_is_refused_by_validation() {
        // validate_card must use the measurement too, or the supervisor would
        // start a miner the dashboard no longer offers.
        let now = 1795996671u64;
        let text = report_json(
            "2026-11-28T23:57:51Z",
            &[(
                "ergo",
                "herominers",
                "de.ergo.herominers.com:1180",
                true,
                false,
            )],
        );
        let report = parse_report(&text, "test", now).unwrap();
        let av = coin_availability_with(Coin::Ergo, &report);
        assert!(!av.available, "{av:?}");
        assert!(av.reason.contains("no curated pool"), "{}", av.reason);
        // And the supervisor's own gate refuses the configuration: the dashboard
        // hiding a coin while the supervisor still runs it would be a lie.
        let mut card = ergo_card();
        card.pool = "de.ergo.herominers.com:1180".into();
        let err = validate_card_with(&card, &report).unwrap_err();
        assert!(err.contains("not offered"), "{err}");
        assert!(err.contains("herominers"), "{err}");
    }
}
