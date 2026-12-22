//! GPN Node Agent library.
//!
//! Provides the GPU monitor, OpenCL Ethash miner, mode manager, chain client,
//! profitability calculator, and compute executor used by the agent binary.

pub mod abuse;
pub mod ap_token;
pub mod assign_auth;
pub mod assign_pull;
pub mod attest_idle;
pub mod audio_jobs;
pub mod chain;
pub mod chainspec;
/// Row 386 — the record of channel-settled jobs, so `GET /jobs` can list work
/// that settled off-chain and the canary proof can accept either lane.
pub mod channel_jobs;
pub mod cli;
pub mod compute;
pub mod compute_unit;
pub mod config;
pub mod connect_report;
pub mod dialcheck;
pub mod disk;
pub mod earnings;
pub mod exit_report;
pub mod firstrun;
pub mod gov;
pub mod gpu;
pub mod gpu_yield;
pub mod gputenant;
pub mod gui;
pub mod hub_ap;
pub mod hub_channel;
pub mod idle;
pub mod idle_auto;
pub mod image_channel;
pub mod image_jobs;
pub mod jobkind;
pub mod join;
pub mod llm;
pub mod mining;
pub mod models;
pub mod moderation;
pub mod modes;
pub mod net;
pub mod network_directory;
pub mod network_registry;
pub mod nodestatus;
pub mod ollama;
pub mod onboard;
/// Row 362 — ML-DSA-65 (PQ) wallet keys, hashed off-curve addresses and the
/// PQ-enabled transaction format shared by `gpn_wallet` and the runtime.
pub mod pq;
pub mod pricing;
pub mod profitability;
/// Row 302 — public provenance detection (design §5): payload extraction and the
/// response mapping for `POST /v1/provenance/{image,audio}`.
pub mod provenance;
pub mod provider_health;
pub mod provider_heartbeat;
/// Row 369 — one machine publishes one provider account: the supervisor records
/// the node's account and each provider refuses a different signer.
pub mod provider_identity;
pub mod provider_policy;
pub mod provider_watchdog;
pub mod referral;
pub mod routing;
pub mod secondary;
pub mod seedlist;
/// Self-heal on chain divergence (#157): the check, the ledger and the
/// recovery sequence, shared by the CLI and the supervisors that schedule it.
pub mod selfheal;
pub mod settle_policy;
pub mod solana_stake;
pub mod strict;
pub mod tasks;
#[cfg(test)]
pub mod test_env;
pub mod update;
pub mod utils;

// Re-export the scripted feed for the headless simulator binary.
pub use profitability::scripted::ScriptedFeed;

use std::sync::Arc;
use tokio::sync::RwLock;

/// Operating mode for the GPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// GPU mining (Ethash PoW)
    Mining,
    /// Serving compute jobs
    Compute,
    /// Idle GPU, only staking rewards
    StakeOnly,
}

/// Agent state shared across all components.
#[derive(Clone)]
pub struct AgentState {
    /// Current operating mode
    pub current_mode: Mode,
    /// GPU hardware info
    pub gpu_info: gpu::GPUInfo,
    /// Wallet/account info
    pub account: chain::AccountInfo,
    /// Last profitability analysis
    pub last_profitability: Option<profitability::ProfitAnalysis>,
    /// Whether agent is running
    pub is_running: bool,
}

/// Shared agent state (RwLock-wrapped) used by sub-components.
pub type SharedState = Arc<RwLock<AgentState>>;
