//! # Compute Marketplace Pallet
//!
//! Decentralized GPU compute marketplace where providers offer GPU time
//! and requestors submit AI inference/training jobs.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "runtime-benchmarks")]
pub mod benchmarking;
pub mod weights;

use codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use core::fmt::Debug;
use pallet_gpu_attestation::GPUAttestationProvider;
use scale_info::TypeInfo;

pub use pallet::*;
pub use weights::WeightInfo;

/// GPU capability requirements
#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub struct GPURequirements {
    pub min_vram_mb: u32,
    pub min_compute_capability: u16,
    pub min_gpu_count: u8,
    pub min_cuda_cores: u32,
    /// Minimum measured compute throughput (FP32 GFLOPS) the provider must
    /// attest to (see `gpu-attestation::AttestationRecord::compute_gflops`).
    /// 0 = no throughput requirement.
    pub min_gflops: u64,
}

impl Default for GPURequirements {
    fn default() -> Self {
        Self {
            min_vram_mb: 8_000,
            min_compute_capability: 75,
            min_gpu_count: 1,
            min_cuda_cores: 0,
            min_gflops: 0,
        }
    }
}

/// Two-rate (input vs output) billing for a job (item #66).
///
/// Prompt tokens and completion tokens are priced separately — an inference
/// provider's cost is dominated by the generated tokens, so charging one
/// blended rate for `prompt + max_tokens` over-bills (or under-bills) every
/// job. Kept in its own map (`JobBillingV2`) so the legacy `JobBilling` tuple
/// and `ComputeJob`'s storage layout are untouched: jobs created before the
/// upgrade keep their single rate and need no migration.
#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub struct TwoRateBilling {
    /// Price per input (prompt) token, in the token's base unit.
    pub input_price_per_token: u128,
    /// Price per output (completion) token, in the token's base unit.
    pub output_price_per_token: u128,
    /// Cap on billable output tokens (the legacy `max_tokens`).
    pub max_output_tokens: u32,
    /// Output tokens actually produced (`submit_result_v2`).
    pub actual_output_tokens: u32,
    /// Input tokens actually consumed (`submit_result_v2`).
    pub actual_input_tokens: u32,
}

/// A provider's pre-booking of the *next* job id (item #8, pallet-side
/// optimistic claim).
///
/// `expiry` is an absolute block number: the claim is live while
/// `now <= expiry`, and is removed — by the `on_initialize` reaper, or lazily
/// when the create lands — once past it. There is deliberately no renewal call:
/// a provider that still wants the id after expiry simply claims again.
#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub struct OptimisticClaim<AccountId, BlockNumber> {
    pub provider: AccountId,
    pub expiry: BlockNumber,
}

#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub enum JobType {
    LLMInference,
    FineTuning,
    ImageGeneration,
    MLInference,
    Custom,
    VideoGeneration,
}
impl Default for JobType {
    fn default() -> Self {
        Self::LLMInference
    }
}

#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub enum JobTier {
    Premium,
    Spot,
    Reserved,
}
impl Default for JobTier {
    fn default() -> Self {
        Self::Spot
    }
}

#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub enum JobState {
    Pending,
    Accepted,
    Running,
    AwaitingVerification,
    Completed,
    Failed,
    Cancelled,
}
impl Default for JobState {
    fn default() -> Self {
        Self::Pending
    }
}

#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub struct ComputeJob {
    pub id: u64,
    pub gpu_requirements: GPURequirements,
    pub job_type: JobType,
    pub tier: JobTier,
    pub state: JobState,
    pub price: u128,
    pub max_duration: u32,
    pub created_at: u32,
    pub started_at: Option<u32>,
    pub workload_hash: [u8; 32],
    pub result_hash: Option<[u8; 32]>,
}

/// Lifecycle of an off-chain escrow channel (`design-offchain-escrow-channels.md`).
#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub enum ChannelState {
    /// Funds locked on-chain; per-job payments happen off-chain via signed
    /// balance updates. No per-job tx.
    Open,
    /// Settled on-chain; escrow released to the two parties.
    Closed,
}
impl Default for ChannelState {
    fn default() -> Self {
        Self::Open
    }
}

/// A payment channel between a requestor and a provider. The on-chain record
/// only tracks the **latest settled** balances + nonce; the per-job money
/// movement stays off-chain as two signatures. Open/close are the only on-chain
/// txs, so an AI job no longer waits a block for escrow/settlement.
#[derive(
    Clone, Encode, Decode, DecodeWithMemTracking, MaxEncodedLen, PartialEq, Eq, Debug, TypeInfo,
)]
pub struct Channel<AccountId> {
    pub id: u64,
    pub requestor: AccountId,
    pub provider: AccountId,
    /// Latest settled balances (must sum to the channel deposit).
    pub balance_requestor: u128,
    pub balance_provider: u128,
    /// Monotonic settlement counter — a later state MUST carry a strictly
    /// greater `nonce`, so an old (stale) state can never be replayed.
    pub nonce: u64,
    pub opened_at: u32,
    /// Block after which either party may force-close using the counterparty's
    /// signature — the liveness escape hatch when the peer goes dark.
    pub deadline: u32,
    pub state: ChannelState,
}

/// Domain tag for the payload a channel party signs to authorize a settlement.
pub const CHANNEL_SETTLE_DOMAIN: &[u8] = b"gpn/channel-settle-v1";

/// Verifies that `signature` is a valid authorization by `who` over a channel
/// settlement payload. Injected (like `GPUAttestation`/`FeeSink`) so the pallet
/// stays account-type agnostic and unit-testable.
pub trait ChannelSignatureVerifier<AccountId> {
    fn verify(who: &AccountId, payload: &[u8; 32], signature: &[u8; 64]) -> bool;

    /// Row 429: verify a variable-length settlement signature. The default
    /// accepts only the classical fixed-width form; the runtime overrides this
    /// to also verify a SCALE-encoded `GpnSignature` carrying ML-DSA-65 when
    /// the `pq-accounts` feature is compiled in.
    fn verify_ext(who: &AccountId, payload: &[u8; 32], signature: &[u8]) -> bool {
        if signature.len() != 64 {
            return false;
        }
        let mut sig = [0u8; 64];
        sig.copy_from_slice(signature);
        Self::verify(who, payload, &sig)
    }
}

#[frame_support::pallet]
pub mod pallet {
    use super::*;
    use frame_support::dispatch::Pays;
    use frame_support::pallet_prelude::*;
    use frame_support::sp_runtime::traits::{AccountIdConversion, Saturating, Zero};
    use frame_support::traits::{Currency, ExistenceRequirement};
    use frame_system::pallet_prelude::*;
    use pallet_gpn_token::FeeSinkProvider;
    use pallet_gpu_attestation::GpuEntryProvider;
    use sp_runtime::transaction_validity::{
        InvalidTransaction, TransactionSource, TransactionValidity, ValidTransaction,
    };
    use sp_std::vec::Vec;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    #[pallet::config]
    pub trait Config: frame_system::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId>;
        #[pallet::constant]
        type MarketplaceFeeBps: Get<u32>;
        #[pallet::constant]
        type MaxJobsPerProvider: Get<u32>;
        #[pallet::constant]
        type EscrowLockDuration: Get<BlockNumberFor<Self>>;
        #[pallet::constant]
        type MaxActiveJobs: Get<u32>;
        /// Per-requestor cap on concurrent non-terminal jobs. Bounds a single
        /// account from draining the global `MaxActiveJobs` pool (self-inflicted
        /// DoS, incident 2026-10-05) — one requestor can no longer monopolize
        /// every slot. `MaxActiveJobs` stays the network-wide ceiling.
        #[pallet::constant]
        type MaxActiveJobsPerRequestor: Get<u32>;
        #[pallet::constant]
        type MaxJobDuration: Get<BlockNumberFor<Self>>;
        /// Upper bound on how many job ids the `on_initialize` expiry sweep may
        /// examine per block. Keeps the hook weight bounded (O(1) per block)
        /// while still guaranteeing every job id is visited over time (the
        /// cursor wraps around `NextJobId`). 0 disables the sweep.
        #[pallet::constant]
        type MaxExpirySweepPerBlock: Get<u32>;
        /// Dispute window for unilateral payment-channel refunds. An untouched
        /// channel may only be swept back by its requestor *after* the channel
        /// deadline **plus** this many blocks, giving the provider (which holds
        /// any co-signed off-chain state) a guaranteed, race-free window to
        /// `force_close_channel` its latest settled state first. Without it a
        /// requestor could refund at the deadline even after the provider had
        /// delivered off-chain work (red-team finding #30). 0 restores the old
        /// immediate-refund behaviour (not recommended).
        #[pallet::constant]
        type ChannelRefundDelay: Get<BlockNumberFor<Self>>;
        /// Maximum lifetime of an **optimistic claim** (item #8): how many blocks
        /// a provider may pre-book the *next* job id before the create it is
        /// waiting for has to land. Bounds the claim so it can never dangle.
        ///
        /// An optimistic claim lets a provider start GPU work on a `create_job`
        /// it has seen in the pool but which is not yet on chain: it reserves the
        /// next job id, and `create_job` attaches it in the very block the create
        /// lands. That removes one full block of request latency (the provider no
        /// longer waits for create-inclusion and then for a separate accept to be
        /// included). Reverting the feature is `MaxOptimisticClaimTtl = 0`.
        #[pallet::constant]
        type MaxOptimisticClaimTtl: Get<BlockNumberFor<Self>>;
        /// Upper bound on how many claim rows the `on_initialize` reaper may
        /// visit per block (keeps the hook O(1)).
        #[pallet::constant]
        type MaxOptimisticClaimsPerBlock: Get<u32>;
        /// Read-only access to providers' attested GPU compute credentials.
        /// Used to enforce that a provider accepting a job actually meets the
        /// job's `min_gflops` requirement (proof-of-compute gate at match time).
        type GPUAttestation: GPUAttestationProvider<Self::AccountId>;
        /// Where marketplace fees are routed on completion. Wired to the GPN
        /// token pallet (`gpn/tokn`) so collected fees feed `distribute_fees`
        /// (staking/oracle pools + treasury + burn) — self-funding fee economy.
        type FeeSink: pallet_gpn_token::FeeSinkProvider<Self::AccountId>;
        /// Weight information for extrinsics in this pallet (workplan item 9).
        type WeightInfo: WeightInfo;
        /// Off-chain escrow channels (`design-offchain-escrow-channels.md`):
        /// verifies a party's authorization signature over a channel-settlement
        /// state so the chain stays the root of trust for open/close/settle.
        type ChannelAuth: ChannelSignatureVerifier<Self::AccountId>;
        /// PoW-gated onboarding (spec 47): proves work, attests and registers in
        /// one fee-free call. Wired to `pallet-gpu-attestation` in the runtime.
        type GpuEntry: pallet_gpu_attestation::GpuEntryProvider<Self::AccountId>;
    }

    #[pallet::pallet]
    #[pallet::without_storage_info]
    pub struct Pallet<T>(_);

    // Storage
    #[pallet::storage]
    pub type NextJobId<T: Config> = StorageValue<_, u64, ValueQuery>;
    /// Optimistic claims (item #8): job id → provider pre-booking.
    ///
    /// A claim is taken against `NextJobId` (the id the *next* `create_job` will
    /// mint) before that create is included. `create_job` consumes it in the
    /// inclusion block, so the job is born `Accepted` for the waiting provider,
    /// already working, and the second block wait disappears. Every claim carries an `expiry`; a claim
    /// whose create never lands is removed by the `on_initialize` reaper, so it
    /// can never dangle and never blocks an id.
    #[pallet::storage]
    pub type OptimisticClaims<T: Config> = StorageMap<
        _,
        Blake2_128Concat,
        u64,
        OptimisticClaim<T::AccountId, BlockNumberFor<T>>,
        OptionQuery,
    >;
    #[pallet::storage]
    pub type Jobs<T: Config> = StorageMap<_, Blake2_128Concat, u64, ComputeJob, OptionQuery>;
    #[pallet::storage]
    pub type JobRequestor<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, T::AccountId, OptionQuery>;
    #[pallet::storage]
    pub type JobProvider<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, T::AccountId, OptionQuery>;
    #[pallet::storage]
    pub type ProviderJobs<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, Vec<u64>, ValueQuery>;
    #[pallet::storage]
    pub type RequestorJobs<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, Vec<u64>, ValueQuery>;
    #[pallet::storage]
    pub type JobEscrow<T: Config> = StorageMap<_, Blake2_128Concat, u64, BalanceOf<T>, OptionQuery>;

    /// Per-token billing for a job: `(price_per_token, max_tokens, actual_tokens)`.
    /// Kept in its own map (added post-genesis) so `ComputeJob`'s storage layout is
    /// unchanged and no migration is required.
    #[pallet::storage]
    pub type JobBilling<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, (u128, u32, u32), ValueQuery>;

    /// Two-rate billing (item #66) for jobs created via `create_job_v2`.
    /// `OptionQuery`: an absent entry means "use the legacy single rate" —
    /// which is exactly the state of every job created before the upgrade, so
    /// no migration is required.
    #[pallet::storage]
    pub type JobBillingV2<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, TwoRateBilling, OptionQuery>;
    #[pallet::storage]
    pub type RegisteredProviders<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, GPURequirements, OptionQuery>;
    /// Provider-advertised reachable endpoint (e.g. its `/status` heartbeat URL), set on-chain so
    /// access points / the scheduler can DISCOVER providers from the chain instead of a static list.
    /// Capped at 256 bytes by `set_provider_endpoint`.
    #[pallet::storage]
    pub type ProviderEndpoints<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, Vec<u8>, OptionQuery>;
    #[pallet::storage]
    pub type ActiveJobCount<T: Config> = StorageValue<_, u32, ValueQuery>;

    /// Cursor for the on-chain expiry sweep: the next job id `on_initialize`
    /// should examine. Advances by `MaxExpirySweepPerBlock` each block and wraps
    /// at `NextJobId`, so the sweep is bounded per block yet eventually visits
    /// every job id (removing reliance on someone calling `expire_job`).
    #[pallet::storage]
    pub type JobSweepCursor<T: Config> = StorageValue<_, u64, ValueQuery>;

    // ── Off-chain escrow channels (design-offchain-escrow-channels.md) ────────
    #[pallet::storage]
    pub type NextChannelId<T: Config> = StorageValue<_, u64, ValueQuery>;
    #[pallet::storage]
    pub type Channels<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, Channel<T::AccountId>, OptionQuery>;
    #[pallet::storage]
    pub type ChannelEscrow<T: Config> =
        StorageMap<_, Blake2_128Concat, u64, BalanceOf<T>, OptionQuery>;
    /// (requestor, provider) → channel id, to enforce one live channel per pair.
    #[pallet::storage]
    pub type ChannelIndex<T: Config> =
        StorageMap<_, Blake2_128Concat, (T::AccountId, T::AccountId), u64, OptionQuery>;

    // Genesis
    #[pallet::genesis_config]
    #[derive(frame_support::DefaultNoBound)]
    pub struct GenesisConfig<T: Config> {
        #[serde(skip)]
        pub _config: sp_std::marker::PhantomData<T>,
    }
    #[pallet::genesis_build]
    impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
        fn build(&self) {
            <NextJobId<T>>::put(1u64);
            <NextChannelId<T>>::put(1u64);
            <ActiveJobCount<T>>::put(0u32);
        }
    }

    // Events
    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        JobCreated {
            job_id: u64,
            requestor: T::AccountId,
            tier: JobTier,
        },
        JobAccepted {
            job_id: u64,
            provider: T::AccountId,
        },
        JobStarted {
            job_id: u64,
        },
        JobCompleted {
            job_id: u64,
            provider: T::AccountId,
        },
        JobFailed {
            job_id: u64,
            reason: u8,
        },
        JobCancelled {
            job_id: u64,
        },
        /// A non-terminal job passed its `created_at + max_duration` deadline and
        /// was reclaimed permissionlessly; escrow refunded to the requestor.
        JobExpired {
            job_id: u64,
        },
        ProviderRegistered {
            who: T::AccountId,
        },
        ProviderUnregistered {
            who: T::AccountId,
        },
        ProviderEndpointSet {
            who: T::AccountId,
            endpoint: Vec<u8>,
        },
        /// An off-chain escrow channel was opened; `amount` locked on-chain.
        ChannelOpened {
            channel_id: u64,
            requestor: T::AccountId,
            provider: T::AccountId,
            amount: u128,
        },
        /// A channel was settled on-chain (cooperative or forced); `nonce` is the
        /// settlement counter of the state that was accepted.
        ChannelSettled {
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
        },
        /// An untouched channel was refunded to its requestor after the deadline
        /// (`refund_expired_channel`). `amount` is the full locked escrow.
        ChannelRefunded {
            channel_id: u64,
            requestor: T::AccountId,
            amount: u128,
        },
        /// A provider pre-booked the next job id (item #8). Live until `expiry`.
        JobClaimReserved {
            job_id: u64,
            provider: T::AccountId,
            expiry: BlockNumberFor<T>,
        },
        /// The pending create landed and the waiting provider was attached in the
        /// same block, so the job was born `Accepted` — already assigned and
        /// already working (no second block wait).
        JobClaimConsumed {
            job_id: u64,
            provider: T::AccountId,
        },
        /// A claim was consumed but the provider was no longer eligible at
        /// inclusion (unregistered, at capacity, or short of the attested
        /// compute the job demands). The job stays `Pending` for normal
        /// `accept_job` — a claim never blocks or fails a create.
        JobClaimDropped {
            job_id: u64,
            provider: T::AccountId,
        },
        /// A claim expired without its create landing (redeemed by the reaper or
        /// discovered stale at consumption). Freed for other providers.
        JobClaimExpired {
            job_id: u64,
            provider: T::AccountId,
        },
        /// A provider gave its own live claim back early.
        JobClaimReleased {
            job_id: u64,
            provider: T::AccountId,
        },
    }

    // Errors
    #[pallet::error]
    pub enum Error<T> {
        TooManyActiveJobs,
        /// The requestor already holds `MaxActiveJobsPerRequestor` non-terminal
        /// jobs. Cancelling/completing/failing/expiring one frees a slot.
        TooManyRequestorJobs,
        MaxProviderCapacity,
        JobNotFound,
        JobNotPending,
        JobNotAccepted,
        JobNotRunning,
        AlreadyAccepted,
        NotJobProvider,
        NotJobRequestor,
        InsufficientPayment,
        InvalidWorkload,
        JobExpired,
        EscrowMismatch,
        ProviderNotRegistered,
        ProviderAlreadyRegistered,
        /// Provider-declared endpoint exceeds the 256-byte cap.
        EndpointTooLong,
        /// The provider's attested compute throughput (GFLOPS) is below the
        /// job's `min_gflops` requirement — it cannot honestly serve this job.
        ProviderComputeInsufficient,
        /// `expire_job` was called before `created_at + max_duration` elapsed.
        JobNotExpired,
        /// `register_provider_entry` was called without a proof of work. The call
        /// is fee-free, so the proof — not a fee — is what gates entry (spec 49).
        EntryProofRequired,
        /// A channel already exists (open) for this (requestor, provider) pair.
        ChannelAlreadyOpen,
        ChannelNotFound,
        /// The channel is not in the `Open` state.
        ChannelNotOpen,
        /// `balance_requestor + balance_provider` must equal the channel deposit.
        ChannelBalanceMismatch,
        /// A settlement must carry a strictly greater nonce than the last one.
        ChannelNonceTooLow,
        /// The counterparty's authorization signature did not verify.
        InvalidChannelSignature,
        /// `force_close` was attempted before the channel `deadline`.
        ChannelNotExpired,
        /// `refund_expired_channel` was attempted on a channel that already has
        /// co-signed off-chain state (`nonce > 0` / a non-zero provider balance),
        /// so it must go through the signed close/force-close path instead.
        ChannelHasUpdates,
        /// `refund_expired_channel` was attempted inside the post-deadline
        /// dispute window (red-team finding #30): the provider must be given
        /// `ChannelRefundDelay` blocks after the deadline to force-close its
        /// latest co-signed state first.
        ChannelWithinDisputePeriod,
        /// `reserve_optimistic_claim` was called with `ttl == 0` or a ttl above
        /// `MaxOptimisticClaimTtl` — a claim must be bounded, never open-ended.
        ClaimTtlInvalid,
        /// Optimistic claims can only target the **next** job id (the one the next
        /// `create_job` will mint). Anything else is not a pending create.
        ClaimNotNextJob,
        /// That job id is already on chain: use `accept_job`, not a claim.
        ClaimJobExists,
        /// Another provider already holds a live claim on this job id
        /// (double-claim is rejected, not merged or overwritten).
        ClaimAlreadyReserved,
        /// `release_optimistic_claim` was called for an id this account does not
        /// hold a claim on (never claimed, already consumed, or expired).
        ClaimNotHeld,
    }

    // Hooks
    /// Read-only validation for the unsigned entry (spec 50).
    ///
    /// The pool must decide *before* dispatch whether to accept an unsigned
    /// extrinsic; that is the only place a spammer is charged anything (here,
    /// nothing but the CPU cost of one hash verification). Everything the
    /// dispatch would refuse is refused here too, so a rejected entry never
    /// occupies block weight.
    #[pallet::validate_unsigned]
    impl<T: Config> sp_runtime::traits::ValidateUnsigned for Pallet<T> {
        type Call = Call<T>;

        fn validate_unsigned(_source: TransactionSource, call: &Self::Call) -> TransactionValidity {
            match call {
                Call::register_provider_entry_unsigned {
                    account,
                    pow,
                    gpu_info_hash,
                    ..
                } => {
                    if <RegisteredProviders<T>>::contains_key(account) {
                        return InvalidTransaction::Stale.into();
                    }
                    // One hash against the live target + the entry limits. This
                    // is the anti-spam gate: without a valid proof the extrinsic
                    // is not admitted at all.
                    //
                    // Row 243: pass the *reason* through as a `Custom(code)`.
                    // `BadProof` here was rendered by the RPC layer as
                    // "Transaction has a bad signature", which sent two
                    // investigations down a signature path that does not exist
                    // (this call is unsigned). The codes are `EntryReject`'s and
                    // the client maps them back to a sentence.
                    T::GpuEntry::precheck_pow(account, pow, gpu_info_hash)
                        .map_err(|reject| InvalidTransaction::Custom(reject.code()))?;
                    // An unsigned extrinsic MUST provide at least one tag, or
                    // the pool rejects it ("No tags provided", 1019). The tag
                    // also makes a duplicate submission for the same account a
                    // pool-level duplicate instead of a wasted block slot.
                    let tag = (b"gpn-entry", account.clone()).encode();
                    Ok(ValidTransaction {
                        // Priority above ordinary signed traffic: onboarding is
                        // rare, bounded and the node has already spent real work.
                        priority: 1_000,
                        longevity: 64,
                        propagate: true,
                        provides: sp_std::vec![tag],
                        ..Default::default()
                    })
                }
                _ => InvalidTransaction::Call.into(),
            }
        }
    }

    #[pallet::hooks]
    impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
        /// On-chain expiry sweep. Every block, examine up to
        /// `MaxExpirySweepPerBlock` job ids from a wrapping cursor and
        /// auto-expire any non-terminal job past its `created_at + max_duration`
        /// deadline (same state transition as the permissionless `expire_job`:
        /// mark `Failed`, refund escrow, free slots, emit `JobExpired`).
        ///
        /// This removes the marketplace's reliance on an external caller (the
        /// AP janitor) to reclaim orphaned jobs: a requestor that goes away or a
        /// provider that dies can no longer hold a global `ActiveJobCount` slot
        /// (or a per-requestor slot) forever. The work is bounded O(1) per block.
        fn on_initialize(now: BlockNumberFor<T>) -> Weight {
            Self::expiry_sweep(now).saturating_add(Self::claim_reap(now))
        }

        /// One-time capacity cleanup. Before the `complete_job` fix, finished jobs
        /// were never removed from `ProviderJobs`/`RequestorJobs`, so every
        /// completed job permanently consumed a `MaxJobsPerProvider` slot and
        /// eventually wedged busy providers. Prune any terminal
        /// (Completed/Failed/Cancelled) job still sitting in a capacity list.
        /// Idempotent — a re-run finds nothing to prune.
        fn on_runtime_upgrade() -> Weight {
            let mut reads: u64 = 0;
            let mut writes: u64 = 0;

            let provider_rows: Vec<(T::AccountId, Vec<u64>)> = <ProviderJobs<T>>::iter().collect();
            for (who, jobs) in provider_rows {
                reads += 1;
                let mut kept = Vec::with_capacity(jobs.len());
                for id in jobs {
                    reads += 1;
                    let terminal = matches!(
                        <Jobs<T>>::get(id).map(|j| j.state),
                        Some(JobState::Completed)
                            | Some(JobState::Failed)
                            | Some(JobState::Cancelled)
                    );
                    if !terminal {
                        kept.push(id);
                    }
                }
                if kept.len() != <ProviderJobs<T>>::get(&who).len() {
                    writes += 1;
                    <ProviderJobs<T>>::insert(&who, kept);
                }
            }

            let requestor_rows: Vec<(T::AccountId, Vec<u64>)> =
                <RequestorJobs<T>>::iter().collect();
            for (who, jobs) in requestor_rows {
                reads += 1;
                let mut kept = Vec::with_capacity(jobs.len());
                for id in jobs {
                    reads += 1;
                    let terminal = matches!(
                        <Jobs<T>>::get(id).map(|j| j.state),
                        Some(JobState::Completed)
                            | Some(JobState::Failed)
                            | Some(JobState::Cancelled)
                    );
                    if !terminal {
                        kept.push(id);
                    }
                }
                if kept.len() != <RequestorJobs<T>>::get(&who).len() {
                    writes += 1;
                    <RequestorJobs<T>>::insert(&who, kept);
                }
            }

            log::info!("gpn-marketplace: capacity migration pruned terminal jobs from provider/requestor lists");
            T::DbWeight::get().reads_writes(reads, writes)
        }
    }

    // Dispatchable calls
    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// **Fee-free registration (item 231, owner directive 2026-11-21).**
        ///
        /// Registering a provider must never cost money on any path. This call
        /// carried a fee long after the PoW entry calls (19, 20) were made
        /// `Pays::No`, which made "joining costs nothing" false for every
        /// caller that used the plain path. The weight annotation now carries
        /// `Pays::No` for the same reason as `accept_job` (#205): the
        /// transaction pool reads `pays_fee` from `DispatchInfo` *before*
        /// dispatch, so a `DispatchResult`-only fix would still reject a
        /// zero-balance account with "Inability to pay some fees".
        ///
        /// Sybil resistance is unchanged: the PoW entry calls (19/20) remain
        /// the gated paths, and this call still requires a signed origin and
        /// refuses a duplicate registration.
        #[pallet::call_index(0)]
        #[pallet::weight((<T as Config>::WeightInfo::register_provider(), Pays::No))]
        pub fn register_provider(
            origin: OriginFor<T>,
            requirements: GPURequirements,
        ) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            ensure!(
                !<RegisteredProviders<T>>::contains_key(&who),
                Error::<T>::ProviderAlreadyRegistered
            );
            <RegisteredProviders<T>>::insert(&who, requirements);
            Self::deposit_event(Event::<T>::ProviderRegistered { who });
            // Post info says `Pays::No` as well, so dispatch cannot charge what
            // the pool allowed (item 231).
            Ok(Pays::No.into())
        }

        /// **Proof-of-work onboarding (spec 47) — one call, no coins.**
        ///
        /// With `pow = Some(solution)` this is dispatched `Pays::No`: the caller
        /// pays in computation, the attestation is recorded, and the provider is
        /// registered — a fresh zero-balance machine joins in a single
        /// extrinsic. With `pow = None` it is `Pays::Yes` like any other call.
        ///
        /// All free-path bounds (one per account, one per fingerprint, N per
        /// block, live-difficulty PoW) are enforced by `pallet-gpu-attestation`
        /// via `GpuEntry::attest_with_pow`; the registration is written only
        /// after that succeeds.
        ///
        /// **`Pays::No` unconditionally (spec 49).** The transaction pool decides
        /// `pays_fee` from this call's `DispatchInfo` *before* dispatch — and a
        /// conditional `Pays` was evaluated as "pays" there, so every
        /// zero-balance account was rejected with `InvalidTransaction::Payment`
        /// ("Inability to pay some fees") and the free entry could never happen.
        /// Evidence: box 4 + a fresh local account, 2026-11-05; the same call
        /// from an account holding 1 GPN succeeded and was charged 0.
        /// The proof is therefore required *inside* dispatch instead: without it
        /// the call fails with `EntryProofRequired` and nothing is registered.
        #[pallet::call_index(19)]
        #[pallet::weight((
            <T as Config>::WeightInfo::register_provider()
                .saturating_add(T::DbWeight::get().reads_writes(6, 4)),
            Pays::No,
        ))]
        pub fn register_provider_entry(
            origin: OriginFor<T>,
            pow: Option<pallet_gpu_attestation::EntryPow>,
            challenge_response: [u8; 32],
            gpu_info_hash: [u8; 32],
            gpu_count: u8,
            compute_gflops: u64,
            requirements: GPURequirements,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(
                !<RegisteredProviders<T>>::contains_key(&who),
                Error::<T>::ProviderAlreadyRegistered
            );
            // The call is fee-free for everyone (see the weight annotation), so
            // the proof is mandatory here rather than implied by the fee.
            let proof = pow.ok_or(Error::<T>::EntryProofRequired)?;
            T::GpuEntry::attest_with_pow(
                &who,
                &proof,
                challenge_response,
                gpu_info_hash,
                gpu_count,
                compute_gflops,
            )?;
            <RegisteredProviders<T>>::insert(&who, requirements);
            Self::deposit_event(Event::<T>::ProviderRegistered { who });
            Ok(())
        }

        /// **Unsigned proof-of-work entry (spec 50) — no account, no coins.**
        ///
        /// The signed entry could never work from a zero-balance account: the
        /// payment extension rejects a signed transaction whose account does not
        /// exist, before dispatch, with "Inability to pay some fees" — even
        /// though the call itself is `Pays::No` and charged nothing (proved
        /// 2026-11-05: dust balance → success, balance unchanged).
        ///
        /// An unsigned extrinsic carries no account and no signature, so the pool
        /// cannot ask it for a fee. The **proof of work is the authorisation**:
        /// verified in `validate_unsigned` (one hash against the live target,
        /// plus the per-account / per-GPU / per-block limits) and again in
        /// dispatch. The named account is created here at existential deposit
        /// zero, which is what makes "join with nothing" true rather than
        /// aspirational.
        ///
        /// Anyone may submit this for any account: registering somebody else's
        /// machine grants the submitter nothing, so front-running is harmless.
        #[pallet::call_index(20)]
        #[pallet::weight((
            <T as Config>::WeightInfo::register_provider()
                .saturating_add(T::DbWeight::get().reads_writes(8, 6)),
            Pays::No,
        ))]
        pub fn register_provider_entry_unsigned(
            origin: OriginFor<T>,
            account: T::AccountId,
            pow: pallet_gpu_attestation::EntryPow,
            challenge_response: [u8; 32],
            gpu_info_hash: [u8; 32],
            gpu_count: u8,
            compute_gflops: u64,
            requirements: GPURequirements,
        ) -> DispatchResult {
            ensure_none(origin)?;
            ensure!(
                !<RegisteredProviders<T>>::contains_key(&account),
                Error::<T>::ProviderAlreadyRegistered
            );
            // Attestation first: it enforces the PoW, the one-per-account and
            // one-per-GPU rules and the per-block cap. Nothing is written if it
            // refuses.
            T::GpuEntry::attest_with_pow(
                &account,
                &pow,
                challenge_response,
                gpu_info_hash,
                gpu_count,
                compute_gflops,
            )?;
            // The account must exist for storage maps and payouts. With an
            // existential deposit of zero this costs nothing; `inc_providers` is
            // what creates the `System::Account` entry.
            if !frame_system::Pallet::<T>::account_exists(&account) {
                frame_system::Pallet::<T>::inc_providers(&account);
            }
            <RegisteredProviders<T>>::insert(&account, requirements);
            Self::deposit_event(Event::<T>::ProviderRegistered { who: account });
            Ok(())
        }

        #[pallet::call_index(1)]
        #[pallet::weight(<T as Config>::WeightInfo::unregister_provider())]
        pub fn unregister_provider(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(
                <RegisteredProviders<T>>::contains_key(&who),
                Error::<T>::ProviderNotRegistered
            );
            <RegisteredProviders<T>>::remove(&who);
            // Red-team finding #19 (compute-marketplace / ghost provider): the
            // scheduler discovers providers from the chain by reading
            // `ComputeMarketplace::ProviderEndpoints` *only* (item #1), but
            // `unregister_provider` removed only `RegisteredProviders` — so the
            // advertised endpoint survived deregistration and the provider stayed
            // on-chain-discoverable. Access points then kept routing jobs to a
            // wallet that had left the network, where nobody claimed them (the
            // job is only reaped by the janitor/expiry sweep) — a routed-to-a-
            // black-hole / theft-of-service condition. Retract the endpoint with
            // the registration so discovery reflects the provider set.
            <ProviderEndpoints<T>>::remove(&who);
            Self::deposit_event(Event::<T>::ProviderUnregistered { who });
            Ok(())
        }

        /// Advertise (or update) the provider's reachable endpoint on-chain.
        ///
        /// Caller must be a registered provider. The endpoint (e.g. the provider's
        /// `/status` heartbeat URL) is read by access points / the scheduler so they can
        /// DISCOVER providers from the chain rather than a hand-configured list. Capped at
        /// 256 bytes.
        #[pallet::call_index(10)]
        #[pallet::weight(<T as Config>::WeightInfo::register_provider())]
        pub fn set_provider_endpoint(origin: OriginFor<T>, endpoint: Vec<u8>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(
                <RegisteredProviders<T>>::contains_key(&who),
                Error::<T>::ProviderNotRegistered
            );
            ensure!(endpoint.len() <= 256, Error::<T>::EndpointTooLong);
            <ProviderEndpoints<T>>::insert(&who, endpoint.clone());
            Self::deposit_event(Event::<T>::ProviderEndpointSet { who, endpoint });
            Ok(())
        }

        /// Open a `(requestor, provider)` payment channel, locking `amount` in the
        /// marketplace escrow account. The chain only sees this open + the later
        /// close — per-job money movement stays off-chain as signed balance
        /// updates, so an AI job no longer waits a block for escrow/settlement
        /// (`design-offchain-escrow-channels.md`).
        #[pallet::call_index(11)]
        #[pallet::weight(<T as Config>::WeightInfo::create_job())]
        pub fn open_channel(
            origin: OriginFor<T>,
            provider: T::AccountId,
            amount: BalanceOf<T>,
            ttl: BlockNumberFor<T>,
        ) -> DispatchResult {
            let requestor = ensure_signed(origin)?;
            ensure!(
                <RegisteredProviders<T>>::contains_key(&provider),
                Error::<T>::ProviderNotRegistered
            );
            ensure!(requestor != provider, Error::<T>::InvalidWorkload);
            ensure!(amount > Zero::zero(), Error::<T>::InsufficientPayment);
            ensure!(ttl > Zero::zero(), Error::<T>::ChannelNotExpired);
            ensure!(
                !<ChannelIndex<T>>::contains_key((requestor.clone(), provider.clone())),
                Error::<T>::ChannelAlreadyOpen
            );

            // RED-TEAM 2026-10-09 (finding #25, compute-marketplace / state
            // consistency): as with `create_job`, only consume a channel id once
            // the escrow transfer below has actually succeeded (a failed open must
            // not leave a permanent id gap).
            let channel_id = <NextChannelId<T>>::get();

            let now_raw = frame_system::Pallet::<T>::block_number();
            let now: u32 = now_raw.try_into().unwrap_or(0);
            let deadline: u32 = now_raw.saturating_add(ttl).try_into().unwrap_or(u32::MAX);
            let deposit: u128 = amount.try_into().unwrap_or(u128::MAX);

            T::Currency::transfer(
                &requestor,
                &Self::account_id(),
                amount,
                ExistenceRequirement::KeepAlive,
            )?;

            // Escrow taken -> the channel id is now genuinely consumed (finding #25).
            <NextChannelId<T>>::mutate(|id| *id += 1);
            <Channels<T>>::insert(
                channel_id,
                Channel {
                    id: channel_id,
                    requestor: requestor.clone(),
                    provider: provider.clone(),
                    balance_requestor: deposit,
                    balance_provider: 0,
                    nonce: 0,
                    opened_at: now,
                    deadline,
                    state: ChannelState::Open,
                },
            );
            <ChannelEscrow<T>>::insert(channel_id, amount);
            <ChannelIndex<T>>::insert((requestor.clone(), provider.clone()), channel_id);

            Self::deposit_event(Event::<T>::ChannelOpened {
                channel_id,
                requestor,
                provider,
                amount: deposit,
            });
            Ok(())
        }

        /// Cooperative close: settle the channel to the latest off-chain state,
        /// authorized by BOTH parties' signatures. Releases escrow instantly.
        #[pallet::call_index(12)]
        #[pallet::weight(<T as Config>::WeightInfo::complete_job())]
        pub fn close_channel(
            origin: OriginFor<T>,
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
            sig_requestor: [u8; 64],
            sig_provider: [u8; 64],
        ) -> DispatchResult {
            let _who = ensure_signed(origin)?;
            let channel = <Channels<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            ensure!(
                channel.state == ChannelState::Open,
                Error::<T>::ChannelNotOpen
            );

            let payload = Self::channel_settle_payload(
                channel_id,
                balance_requestor,
                balance_provider,
                nonce,
            );
            ensure!(
                T::ChannelAuth::verify(&channel.requestor, &payload, &sig_requestor)
                    && T::ChannelAuth::verify(&channel.provider, &payload, &sig_provider),
                Error::<T>::InvalidChannelSignature
            );

            Self::settle_channel(
                channel_id,
                channel,
                balance_requestor,
                balance_provider,
                nonce,
            )
        }

        /// Force-close after `deadline` when the peer is unresponsive: the caller
        /// supplies the **counterparty's** signature over the final state (the
        /// caller's own authorization is implicit). Nonce monotonicity prevents
        /// replaying a stale (self-favoring) state.
        #[pallet::call_index(13)]
        #[pallet::weight(<T as Config>::WeightInfo::complete_job())]
        pub fn force_close_channel(
            origin: OriginFor<T>,
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
            sig_counterparty: [u8; 64],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let channel = <Channels<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            ensure!(
                channel.state == ChannelState::Open,
                Error::<T>::ChannelNotOpen
            );
            ensure!(
                who == channel.requestor || who == channel.provider,
                Error::<T>::NotJobProvider
            );

            let now: u32 = frame_system::Pallet::<T>::block_number()
                .try_into()
                .unwrap_or(0);
            ensure!(now >= channel.deadline, Error::<T>::ChannelNotExpired);

            let counterparty = if who == channel.requestor {
                channel.provider.clone()
            } else {
                channel.requestor.clone()
            };
            let payload = Self::channel_settle_payload(
                channel_id,
                balance_requestor,
                balance_provider,
                nonce,
            );
            ensure!(
                T::ChannelAuth::verify(&counterparty, &payload, &sig_counterparty),
                Error::<T>::InvalidChannelSignature
            );

            Self::settle_channel(
                channel_id,
                channel,
                balance_requestor,
                balance_provider,
                nonce,
            )
        }

        /// Cooperative close with variable-length signatures (row 429). Same
        /// settlement as `close_channel`, but each signature is either a raw
        /// 64-byte sr25519 signature or a SCALE-encoded `GpnSignature`
        /// (`MlDsa65{sch,slt,pk,sig}`) so a rekeyed account can settle with its
        /// authorised post-quantum key. The classical call stays byte-identical
        /// for clients that have not upgraded.
        #[pallet::call_index(21)]
        #[pallet::weight(<T as Config>::WeightInfo::complete_job())]
        pub fn close_channel_v2(
            origin: OriginFor<T>,
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
            sig_requestor: Vec<u8>,
            sig_provider: Vec<u8>,
        ) -> DispatchResult {
            let _who = ensure_signed(origin)?;
            let channel = <Channels<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            ensure!(
                channel.state == ChannelState::Open,
                Error::<T>::ChannelNotOpen
            );
            let payload = Self::channel_settle_payload(
                channel_id,
                balance_requestor,
                balance_provider,
                nonce,
            );
            ensure!(
                T::ChannelAuth::verify_ext(&channel.requestor, &payload, &sig_requestor)
                    && T::ChannelAuth::verify_ext(&channel.provider, &payload, &sig_provider),
                Error::<T>::InvalidChannelSignature
            );
            Self::settle_channel(
                channel_id,
                channel,
                balance_requestor,
                balance_provider,
                nonce,
            )
        }

        /// Force-close with a variable-length counterparty signature (row 429):
        /// the same liveness escape hatch as `force_close_channel`, accepting
        /// the ML-DSA-65 `GpnSignature` envelope as well as a raw 64-byte
        /// sr25519 signature.
        #[pallet::call_index(22)]
        #[pallet::weight(<T as Config>::WeightInfo::complete_job())]
        pub fn force_close_channel_v2(
            origin: OriginFor<T>,
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
            sig_counterparty: Vec<u8>,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let channel = <Channels<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            ensure!(
                channel.state == ChannelState::Open,
                Error::<T>::ChannelNotOpen
            );
            ensure!(
                who == channel.requestor || who == channel.provider,
                Error::<T>::NotJobProvider
            );

            let now: u32 = frame_system::Pallet::<T>::block_number()
                .try_into()
                .unwrap_or(0);
            ensure!(now >= channel.deadline, Error::<T>::ChannelNotExpired);

            let counterparty = if who == channel.requestor {
                channel.provider.clone()
            } else {
                channel.requestor.clone()
            };
            let payload = Self::channel_settle_payload(
                channel_id,
                balance_requestor,
                balance_provider,
                nonce,
            );
            ensure!(
                T::ChannelAuth::verify_ext(&counterparty, &payload, &sig_counterparty),
                Error::<T>::InvalidChannelSignature
            );

            Self::settle_channel(
                channel_id,
                channel,
                balance_requestor,
                balance_provider,
                nonce,
            )
        }

        /// Unilateral refund of an **untouched** channel after its deadline and
        /// the post-deadline dispute window.
        ///
        /// RED-TEAM 2026-10-0x (compute-marketplace / fund lock): an escrowed
        /// channel could be **permanently locked**. `close_channel` needs BOTH
        /// parties' signatures and `force_close_channel` needs the
        /// *counterparty's* signature. A requestor that opens a channel has, by
        /// construction, NO counterparty signature (`nonce == 0` is the opening
        /// state), so if the provider never co-signs anything (goes away, or
        /// griefs) the deposit is stuck in the marketplace account forever —
        /// there is no expiry/refund path — even though no off-chain value ever
        /// moved.
        ///
        /// RED-TEAM 2026-10-0x (finding #30, compute-marketplace / payment-channel
        /// theft-of-service): the guard used `channel.nonce == 0 &&
        /// channel.balance_provider == 0` to prove the channel was untouched,
        /// but those are the **on-chain** fields, which only change when the
        /// channel is *settled on-chain* — during a channel's life the per-job
        /// money movement is entirely off-chain, so an actively-used channel
        /// still reads `nonce == 0` on-chain. The guard was therefore vacuous: a
        /// requestor could wait out the deadline and reclaim the whole deposit
        /// even though the provider held a co-signed state with
        /// `balance_provider > 0` (i.e. had delivered work) — a free-compute /
        /// theft-of-service path. The safe construction is a **dispute window**:
        /// refund is only allowed `ChannelRefundDelay` blocks *after* the
        /// deadline, so the provider (holding the requestor-co-signed latest
        /// state) always has a race-free opportunity to `force_close_channel`
        /// its claim first. Only the funding requestor may reclaim.
        #[pallet::call_index(14)]
        #[pallet::weight(<T as Config>::WeightInfo::complete_job())]
        pub fn refund_expired_channel(origin: OriginFor<T>, channel_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let channel = <Channels<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            ensure!(
                channel.state == ChannelState::Open,
                Error::<T>::ChannelNotOpen
            );
            // Only the party that funded the channel may reclaim it.
            ensure!(who == channel.requestor, Error::<T>::NotJobRequestor);
            // An untouched channel only: no co-signed off-chain update exists, so
            // the provider is owed nothing and cannot be robbed by this path.
            ensure!(
                channel.nonce == 0 && channel.balance_provider == 0,
                Error::<T>::ChannelHasUpdates
            );
            let now: u32 = frame_system::Pallet::<T>::block_number()
                .try_into()
                .unwrap_or(0);
            ensure!(now >= channel.deadline, Error::<T>::ChannelNotExpired);
            // Finding #30: give the provider a race-free window after the
            // deadline to force-close its (requestor-co-signed) latest state
            // before the requestor may unilaterally reclaim the escrow.
            let delay: u32 = T::ChannelRefundDelay::get().try_into().unwrap_or(0);
            ensure!(
                now >= channel.deadline.saturating_add(delay),
                Error::<T>::ChannelWithinDisputePeriod
            );

            Self::refund_channel(channel_id, channel)
        }

        #[pallet::call_index(2)]
        #[pallet::weight(<T as Config>::WeightInfo::create_job())]
        pub fn create_job(
            origin: OriginFor<T>,
            gpu_requirements: GPURequirements,
            job_type: JobType,
            tier: JobTier,
            price: BalanceOf<T>,
            price_per_token: u128,
            max_tokens: u32,
            max_duration: BlockNumberFor<T>,
            workload_hash: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            // Item #66: legacy single-rate billing on this entry point.
            Self::create_job_body(
                who,
                gpu_requirements,
                job_type,
                tier,
                price,
                max_duration,
                workload_hash,
                None,
                (price_per_token, max_tokens),
            )
        }

        /// Create a job billed with **separate input and output token rates**
        /// (item #66). Behaviourally identical to `create_job` except that the
        /// billing record is `TwoRateBilling`, so settlement charges
        /// `input_rate × prompt_tokens + output_rate × completion_tokens`
        /// instead of one blended rate.
        ///
        /// Additive on purpose: `create_job`'s signature (and therefore every
        /// already-deployed access point / tool) keeps working unchanged, so
        /// enacting this runtime cannot strand an existing client.
        #[pallet::call_index(17)]
        #[pallet::weight(
            <T as Config>::WeightInfo::create_job()
                .saturating_add(<T as frame_system::Config>::DbWeight::get().writes(1))
        )]
        pub fn create_job_v2(
            origin: OriginFor<T>,
            gpu_requirements: GPURequirements,
            job_type: JobType,
            tier: JobTier,
            price: BalanceOf<T>,
            input_price_per_token: u128,
            output_price_per_token: u128,
            max_output_tokens: u32,
            max_duration: BlockNumberFor<T>,
            workload_hash: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            // An output rate with no cap would settle at zero (nothing is
            // billable), silently paying the provider nothing — reject it.
            ensure!(
                output_price_per_token == 0 || max_output_tokens > 0,
                Error::<T>::InvalidWorkload
            );
            let billing = TwoRateBilling {
                input_price_per_token,
                output_price_per_token,
                max_output_tokens,
                actual_output_tokens: 0,
                actual_input_tokens: 0,
            };
            Self::create_job_body(
                who,
                gpu_requirements,
                job_type,
                tier,
                price,
                max_duration,
                workload_hash,
                Some(billing),
                // Legacy map stays empty for a two-rate job.
                (0, 0),
            )
        }

        /// **Accepting a lease is free for the provider (0.3.59, #205).**
        ///
        /// `Pays::No` is on the *weight annotation* because the transaction pool
        /// decides `pays_fee` from the call's `DispatchInfo` **before** dispatch
        /// runs; a `Pays::No` returned only from dispatch is evaluated too late
        /// and a zero-balance provider is rejected with
        /// `InvalidTransaction::Payment` ("Inability to pay some fees"). That is
        /// exactly what stranded job #6551 on box 1. The post info carries
        /// `Pays::No` too, so dispatch cannot charge what the pool allowed.
        ///
        /// The requestor pays for the work through escrow; the acceptor pays its
        /// own PoW/attestation cost once, at registration.
        #[pallet::call_index(3)]
        #[pallet::weight((<T as Config>::WeightInfo::accept_job(), Pays::No))]
        pub fn accept_job(origin: OriginFor<T>, job_id: u64) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let provider = who.clone();
            ensure!(
                <RegisteredProviders<T>>::contains_key(&provider),
                Error::<T>::ProviderNotRegistered
            );
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(job.state == JobState::Pending, Error::<T>::JobNotPending);
            ensure!(
                !<JobProvider<T>>::contains_key(job_id),
                Error::<T>::AlreadyAccepted
            );
            ensure!(
                (<ProviderJobs<T>>::get(&provider).len() as u32) < T::MaxJobsPerProvider::get(),
                Error::<T>::MaxProviderCapacity
            );

            // Proof-of-compute gate: if the job demands a minimum GFLOPS rate,
            // the provider must have *attested* to at least that throughput
            // (cross-pallet read of `gpu-attestation::AttestationRecord`). A
            // provider that hasn't attested (0 GFLOPS) can never meet a nonzero
            // requirement, so un-attested providers are blocked from paid jobs.
            let required_gflops = job.gpu_requirements.min_gflops;
            if required_gflops > 0 {
                let attested = T::GPUAttestation::attested_gflops(&provider);
                ensure!(
                    attested >= required_gflops,
                    Error::<T>::ProviderComputeInsufficient
                );
            }

            job.state = JobState::Accepted;
            <Jobs<T>>::insert(job_id, job);
            <JobProvider<T>>::insert(job_id, provider.clone());

            let mut jobs = <ProviderJobs<T>>::get(&provider);
            jobs.push(job_id);
            <ProviderJobs<T>>::insert(&provider, jobs);
            Self::deposit_event(Event::<T>::JobAccepted { job_id, provider });
            Ok(Pays::No.into())
        }

        /// **Free for the provider (#205, spec 52).**
        ///
        /// #205 made `accept_job` `Pays::No`; a zero-balance provider that
        /// accepts a lease must then be able to *drive it to a result*, or the
        /// transaction pool rejects the very next call and the job strands
        /// exactly as it did in #6551 — one step later. So every state
        /// transition the **provider** owns on a job it already holds is free:
        /// `start_job`, `submit_result`, `submit_result_v2`, `fail_job`
        /// (`FAIL_CANNOT_RUN`). `complete_job` is free because the provider
        /// reconciles its own zombie/abandoned jobs through it. None of these
        /// creates value or moves escrow in the caller's favour: billing is
        /// settled from the *requestor's* escrow, and the access control on
        /// each call (assigned provider / requestor) is unchanged.
        ///
        /// `Pays::No` sits on the **weight annotation** as well, because the
        /// transaction pool derives `pays_fee` from the call's `DispatchInfo`
        /// *before* dispatch runs; returning `Pays::No` only from dispatch is
        /// evaluated too late and the pool rejects the call with
        /// `InvalidTransaction::Payment`.
        #[pallet::call_index(4)]
        #[pallet::weight((<T as Config>::WeightInfo::start_job(), Pays::No))]
        pub fn start_job(origin: OriginFor<T>, job_id: u64) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(job.state == JobState::Accepted, Error::<T>::JobNotAccepted);
            let assigned_provider =
                <JobProvider<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            ensure!(assigned_provider == who, Error::<T>::NotJobProvider);

            job.state = JobState::Running;
            job.started_at = Some(
                frame_system::Pallet::<T>::block_number()
                    .try_into()
                    .unwrap_or(0),
            );
            <Jobs<T>>::insert(job_id, job);
            Self::deposit_event(Event::<T>::JobStarted { job_id });
            Ok(Pays::No.into())
        }

        #[pallet::call_index(5)]
        #[pallet::weight((<T as Config>::WeightInfo::submit_result(), Pays::No))]
        pub fn submit_result(
            origin: OriginFor<T>,
            job_id: u64,
            result_hash: [u8; 32],
            actual_tokens: u32,
        ) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            // `Accepted` is allowed for the *assigned* provider: a job attached
            // from an optimistic claim (item #8) is born Accepted with the
            // provider already working, so requiring a separate `start_job` tx
            // would only add a block of latency. The provider check below is what
            // keeps this safe (a third party still cannot deliver).
            ensure!(
                matches!(job.state, JobState::Accepted | JobState::Running),
                Error::<T>::JobNotRunning
            );
            let assigned_provider =
                <JobProvider<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            ensure!(assigned_provider == who, Error::<T>::NotJobProvider);

            job.state = JobState::AwaitingVerification;
            job.result_hash = Some(result_hash);
            <Jobs<T>>::insert(job_id, job);
            let mut billing = <JobBilling<T>>::get(job_id);
            billing.2 = actual_tokens;
            <JobBilling<T>>::insert(job_id, billing);
            Self::deposit_event(Event::<T>::JobCompleted {
                job_id,
                provider: who,
            });
            Ok(Pays::No.into())
        }

        /// Deliver a result **with the real input/output token split** for a
        /// job created by `create_job_v2` (item #66), so settlement can bill
        /// prompt and completion tokens at their own rates.
        ///
        /// Same auth/state rules as `submit_result`. If the job turns out to be
        /// a legacy single-rate job, the split is collapsed into the legacy
        /// `actual_tokens` counter so the provider is still paid for the work —
        /// a mismatched call can never zero out a payout.
        #[pallet::call_index(18)]
        #[pallet::weight((<T as Config>::WeightInfo::submit_result(), Pays::No))]
        pub fn submit_result_v2(
            origin: OriginFor<T>,
            job_id: u64,
            result_hash: [u8; 32],
            input_tokens: u32,
            output_tokens: u32,
        ) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(
                matches!(job.state, JobState::Accepted | JobState::Running),
                Error::<T>::JobNotRunning
            );
            let assigned_provider =
                <JobProvider<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            ensure!(assigned_provider == who, Error::<T>::NotJobProvider);

            job.state = JobState::AwaitingVerification;
            job.result_hash = Some(result_hash);
            <Jobs<T>>::insert(job_id, job);

            match <JobBillingV2<T>>::get(job_id) {
                Some(mut bill) => {
                    bill.actual_input_tokens = input_tokens;
                    bill.actual_output_tokens = output_tokens;
                    <JobBillingV2<T>>::insert(job_id, bill);
                }
                None => {
                    let mut legacy = <JobBilling<T>>::get(job_id);
                    legacy.2 = input_tokens.saturating_add(output_tokens);
                    <JobBilling<T>>::insert(job_id, legacy);
                }
            }
            Self::deposit_event(Event::<T>::JobCompleted {
                job_id,
                provider: who,
            });
            Ok(Pays::No.into())
        }

        #[pallet::call_index(6)]
        #[pallet::weight((<T as Config>::WeightInfo::complete_job(), Pays::No))]
        pub fn complete_job(origin: OriginFor<T>, job_id: u64) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(
                job.state == JobState::AwaitingVerification || job.state == JobState::Running,
                Error::<T>::JobNotRunning
            );

            let provider = <JobProvider<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            let requestor = <JobRequestor<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            // Access control (red-team finding 2026-10-08): `complete_job` used to be
            // callable by *any* signed account. Because it is allowed from the
            // `Running` state (before a result is submitted), a third party — or the
            // requestor itself — could finalize an in-flight job early: with per-token
            // billing `actual_tokens` is still 0, so `charge == 0`, the whole escrow is
            // refunded to the requestor and the provider is paid nothing for work it is
            // still doing (theft-of-service / griefing). Only the job's own requestor or
            // assigned provider may complete it (mirrors `fail_job`).
            ensure!(
                who == requestor || who == provider,
                Error::<T>::NotJobProvider
            );
            // Red-team finding 2026-10-11 (#11): from `Running` (no result
            // submitted yet) ONLY the assigned provider may complete. The fix for
            // finding #1 removed third parties but *kept the requestor allowed*,
            // leaving the requestor-side half of the same theft-of-service open:
            // the requestor could finalize an in-flight job early — with per-token
            // billing `actual_tokens` is still 0 ⇒ `charge == 0` ⇒ the entire
            // escrow is refunded to the requestor and the provider is paid nothing
            // for work it is still doing. From `AwaitingVerification` (a result
            // exists) the requestor may still complete; the provider may complete
            // from either state (it owns the zombie/abandon reconcile path that
            // drives Running → Completed).
            if job.state == JobState::Running {
                ensure!(who == provider, Error::<T>::NotJobProvider);
            }
            let escrow = <JobEscrow<T>>::take(job_id).ok_or(Error::<T>::EscrowMismatch)?;

            job.state = JobState::Completed;
            <Jobs<T>>::insert(job_id, job);
            <ActiveJobCount<T>>::mutate(|c| *c = c.saturating_sub(1));

            // Free the provider's capacity slot. Previously `complete_job` only set
            // the state, so every finished job kept consuming one of the provider's
            // `MaxJobsPerProvider` slots forever — a slow capacity leak that wedged
            // busy providers. `cancel_job` already did this; mirror it here.
            if let Some(provider) = <JobProvider<T>>::take(job_id) {
                let mut pj = <ProviderJobs<T>>::get(&provider);
                pj.retain(|&id| id != job_id);
                <ProviderJobs<T>>::insert(&provider, pj);
            }
            // Likewise free the requestor's slot (same leak on the requester side).
            if let Some(requestor) = <JobRequestor<T>>::get(job_id) {
                let mut rj = <RequestorJobs<T>>::get(&requestor);
                rj.retain(|&id| id != job_id);
                <RequestorJobs<T>>::insert(&requestor, rj);
            }

            // Settle the escrow: fee → fee sink, unused escrow → requestor,
            // remainder → provider (per-token billing). Shared with the expiry
            // path so a delivered job settles identically however it finalizes.
            Self::settle_escrow(job_id, escrow, &provider, &requestor)?;
            Self::deposit_event(Event::<T>::JobCompleted { job_id, provider });

            Ok(Pays::No.into())
        }

        #[pallet::call_index(7)]
        #[pallet::weight(<T as Config>::WeightInfo::cancel_job())]
        pub fn cancel_job(origin: OriginFor<T>, job_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            let requestor = <JobRequestor<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(who == requestor, Error::<T>::NotJobRequestor);
            ensure!(job.state == JobState::Pending, Error::<T>::JobNotPending);

            <Jobs<T>>::mutate(job_id, |j| {
                if let Some(ref mut j) = j {
                    j.state = JobState::Cancelled;
                }
            });
            <ActiveJobCount<T>>::mutate(|c| *c = c.saturating_sub(1));

            if let Some(escrow) = <JobEscrow<T>>::take(job_id) {
                // Use AllowDeath: the escrow account may be fully emptied by a refund.
                // KeepAlive would block the transfer if the escrow drops below ED.
                T::Currency::transfer(
                    &Self::account_id(),
                    &who,
                    escrow,
                    ExistenceRequirement::AllowDeath,
                )?;
            }

            // Remove from provider job list if accepted
            if let Some(provider) = <JobProvider<T>>::take(job_id) {
                let mut pj = <ProviderJobs<T>>::get(&provider);
                pj.retain(|&id| id != job_id);
                <ProviderJobs<T>>::insert(&provider, pj);
            }

            // Free the requestor's capacity slot too — previously `cancel_job`
            // decremented only `ActiveJobCount`, leaving the cancelled id in
            // `RequestorJobs` forever (a leak that also inflates the
            // per-requestor cap count). Mirror complete/fail/expire.
            let mut rj = <RequestorJobs<T>>::get(&requestor);
            rj.retain(|&id| id != job_id);
            <RequestorJobs<T>>::insert(&requestor, rj);

            Self::deposit_event(Event::<T>::JobCancelled { job_id });
            Ok(())
        }

        /// `fail_job(job_id, reason)` — mark a job **Failed** before completion and
        /// **refund the escrow immediately**. Callable by the assigned provider (to
        /// report an execution failure) or the requestor (to fail a stuck job).
        /// Unlike `cancel_job` this is allowed from any non-terminal state
        /// (Pending/Accepted/Running/AwaitingVerification) and frees the global
        /// `ActiveJobCount` slot plus the provider/requestor capacity slots. Emits
        /// `JobFailed { job_id, reason }` so off-chain callers can surface a
        /// "job failed" message to the client.
        #[pallet::call_index(8)]
        #[pallet::weight((<T as Config>::WeightInfo::fail_job(), Pays::No))]
        pub fn fail_job(
            origin: OriginFor<T>,
            job_id: u64,
            reason: u8,
        ) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let mut job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(
                !matches!(
                    job.state,
                    JobState::Completed | JobState::Cancelled | JobState::Failed
                ),
                Error::<T>::JobNotRunning
            );
            let requestor = <JobRequestor<T>>::get(job_id).ok_or(Error::<T>::NotJobProvider)?;
            let provider = <JobProvider<T>>::get(job_id);
            // Only the owning provider (if any) or the requestor may fail the job.
            ensure!(
                who == requestor || provider.as_ref() == Some(&who),
                Error::<T>::NotJobProvider
            );
            // Red-team finding #12 (2026-10-0x, compute-marketplace /
            // theft-of-service — bypass of findings #1/#11 via the sibling
            // `fail_job`): findings #1/#11 stopped third parties and the
            // requestor from *completing* an in-flight job early, because that
            // refunds the whole escrow while the provider is paid nothing. But
            // `fail_job` is the identical early-refund primitive and was
            // callable by the requestor from ANY non-terminal state — so a
            // requestor could fail a job the provider is `Running` (work in
            // progress) or `AwaitingVerification` (result already delivered)
            // and reclaim the entire escrow with the provider unpaid, simply by
            // choosing `fail_job` over `complete_job`. Once the provider has
            // started or delivered work, only the assigned provider may fail
            // (it owns the abandon/reconcile path; a genuinely stalled provider
            // is still reclaimed permissionlessly by `expire_job` after the
            // deadline). The requestor may still fail from Pending/Accepted,
            // where no work has been done yet.
            if matches!(
                job.state,
                JobState::Running | JobState::AwaitingVerification
            ) {
                ensure!(provider.as_ref() == Some(&who), Error::<T>::NotJobProvider);
            }

            job.state = JobState::Failed;
            <Jobs<T>>::insert(job_id, job);
            <ActiveJobCount<T>>::mutate(|c| *c = c.saturating_sub(1));

            // Refund the full escrow to the requestor (no work delivered).
            if let Some(escrow) = <JobEscrow<T>>::take(job_id) {
                T::Currency::transfer(
                    &Self::account_id(),
                    &requestor,
                    escrow,
                    ExistenceRequirement::AllowDeath,
                )?;
            }
            // Free capacity slots (mirror cancel_job).
            if let Some(provider) = <JobProvider<T>>::take(job_id) {
                let mut pj = <ProviderJobs<T>>::get(&provider);
                pj.retain(|&id| id != job_id);
                <ProviderJobs<T>>::insert(&provider, pj);
            }
            if let Some(requestor) = <JobRequestor<T>>::get(job_id) {
                let mut rj = <RequestorJobs<T>>::get(&requestor);
                rj.retain(|&id| id != job_id);
                <RequestorJobs<T>>::insert(&requestor, rj);
            }

            Self::deposit_event(Event::<T>::JobFailed { job_id, reason });
            Ok(Pays::No.into())
        }

        /// `expire_job(job_id)` — **permissionless** reclaim of a job that has
        /// outlived its deadline. Unlike `cancel_job` (requestor-only) and
        /// `fail_job` (provider-or-requestor), **any signed account** may call
        /// this. It wires up the previously-dead `created_at` + `max_duration`
        /// fields: allowed only once `now > created_at + max_duration`, and for
        /// any non-terminal state (Pending/Accepted/Running/AwaitingVerification),
        /// so a requestor that goes away or a provider that dies can no longer
        /// hold a global `ActiveJobCount` slot forever. Escrow is refunded to the
        /// requestor and `ActiveJobCount` is decremented; emits `JobExpired`.
        #[pallet::call_index(9)]
        #[pallet::weight(<T as Config>::WeightInfo::expire_job())]
        pub fn expire_job(origin: OriginFor<T>, job_id: u64) -> DispatchResult {
            let _who = ensure_signed(origin)?;
            let job = <Jobs<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(
                !matches!(
                    job.state,
                    JobState::Completed | JobState::Cancelled | JobState::Failed
                ),
                Error::<T>::JobNotRunning
            );
            let requestor = <JobRequestor<T>>::get(job_id).ok_or(Error::<T>::JobNotFound)?;

            let now: u32 = frame_system::Pallet::<T>::block_number()
                .try_into()
                .unwrap_or(0);
            let deadline = job.created_at.saturating_add(job.max_duration);
            ensure!(now > deadline, Error::<T>::JobNotExpired);

            Self::apply_expiry(job_id, &requestor);
            Ok(())
        }

        /// `reserve_optimistic_claim(job_id, ttl)` — pre-book the **next** job id
        /// (item #8, pallet-side optimistic claim).
        ///
        /// Why: a create tx can only be acted on after inclusion, and a provider
        /// that waits for inclusion and *then* accepts burns a second block. In
        /// inference terms that second block is 100 % of the added latency (the
        /// model itself answers in ~1 s), and on this chain a block tail is tens
        /// of seconds. A provider that has already seen the create in the pool
        /// can instead reserve `NextJobId`; `create_job` attaches it in the
        /// inclusion block, so the provider's `submit_result` — mined in the next
        /// block — is the only remaining wait.
        ///
        /// Safety properties:
        ///  * **bounded**: `ttl` must be in `1..=MaxOptimisticClaimTtl`; the claim
        ///    carries an absolute `expiry` and the `on_initialize` reaper removes
        ///    it, so a claim can never dangle.
        ///  * **no double claim**: one claim per job id; a second provider gets
        ///    `ClaimAlreadyReserved`. The winner is not displaced by a later,
        ///    cheaper claim.
        ///  * **cannot block a create**: consumption is best-effort. If the
        ///    provider unregistered, filled its capacity, or the job demands more
        ///    attested compute than it has, the claim is dropped and the job stays
        ///    `Pending` — exactly the pre-upgrade behaviour.
        ///  * **cannot outlive a cancelled create**: if the create never lands,
        ///    the claim expires; if it lands and is then cancelled/failed, normal
        ///    `cancel_job`/`fail_job` clears `JobProvider` and the provider list.
        #[pallet::call_index(15)]
        #[pallet::weight(T::DbWeight::get().reads_writes(4, 2))]
        pub fn reserve_optimistic_claim(
            origin: OriginFor<T>,
            job_id: u64,
            ttl: BlockNumberFor<T>,
        ) -> DispatchResult {
            let provider = ensure_signed(origin)?;
            ensure!(
                <RegisteredProviders<T>>::contains_key(&provider),
                Error::<T>::ProviderNotRegistered
            );
            let max_ttl = T::MaxOptimisticClaimTtl::get();
            ensure!(
                !ttl.is_zero() && ttl <= max_ttl,
                Error::<T>::ClaimTtlInvalid
            );
            ensure!(!<Jobs<T>>::contains_key(job_id), Error::<T>::ClaimJobExists);
            ensure!(job_id == <NextJobId<T>>::get(), Error::<T>::ClaimNotNextJob);
            ensure!(
                !<OptimisticClaims<T>>::contains_key(job_id),
                Error::<T>::ClaimAlreadyReserved
            );

            let now = frame_system::Pallet::<T>::block_number();
            let expiry = now.saturating_add(ttl);
            <OptimisticClaims<T>>::insert(
                job_id,
                OptimisticClaim {
                    provider: provider.clone(),
                    expiry,
                },
            );
            Self::deposit_event(Event::<T>::JobClaimReserved {
                job_id,
                provider,
                expiry,
            });
            Ok(())
        }

        /// `release_optimistic_claim(job_id)` — give a live claim back early
        /// (e.g. the provider saw the create revert in the pool and no longer
        /// wants to hold the id). Only the holder may release it.
        #[pallet::call_index(16)]
        #[pallet::weight(T::DbWeight::get().reads_writes(2, 2))]
        pub fn release_optimistic_claim(origin: OriginFor<T>, job_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let claim = <OptimisticClaims<T>>::get(job_id).ok_or(Error::<T>::ClaimNotHeld)?;
            ensure!(claim.provider == who, Error::<T>::ClaimNotHeld);
            <OptimisticClaims<T>>::remove(job_id);
            Self::deposit_event(Event::<T>::JobClaimReleased {
                job_id,
                provider: who,
            });
            Ok(())
        }
    }

    // Public helpers
    impl<T: Config> Pallet<T> {
        /// Shared body of `create_job` (legacy single rate) and
        /// `create_job_v2` (item #66, separate input/output rates).
        #[allow(clippy::too_many_arguments)]
        fn create_job_body(
            who: T::AccountId,
            gpu_requirements: GPURequirements,
            job_type: JobType,
            tier: JobTier,
            price: BalanceOf<T>,
            max_duration: BlockNumberFor<T>,
            workload_hash: [u8; 32],
            two_rate: Option<TwoRateBilling>,
            legacy_rate: (u128, u32),
        ) -> DispatchResult {
            let requestor = who.clone();
            ensure!(
                <ActiveJobCount<T>>::get() < T::MaxActiveJobs::get(),
                Error::<T>::TooManyActiveJobs
            );
            // Per-requestor cap: `RequestorJobs` holds exactly this account's
            // non-terminal jobs (freed on complete/fail/expire/cancel), so its
            // length is the faithful per-requestor active count.
            ensure!(
                (<RequestorJobs<T>>::get(&requestor).len() as u32)
                    < T::MaxActiveJobsPerRequestor::get(),
                Error::<T>::TooManyRequestorJobs
            );
            ensure!(
                !workload_hash.iter().all(|&b| b == 0),
                Error::<T>::InvalidWorkload
            );
            ensure!(
                max_duration <= T::MaxJobDuration::get(),
                Error::<T>::JobExpired
            );
            ensure!(price > Zero::zero(), Error::<T>::InsufficientPayment);

            // RED-TEAM 2026-10-09 (finding #25, compute-marketplace / state
            // consistency): the id counter used to be bumped here, *before* the
            // fallible escrow `transfer` below. FRAME does not roll back storage
            // when a dispatch returns `Err` (the call is not `#[transactional]`),
            // so a create whose escrow transfer fails still permanently consumed
            // a `NextJobId` -> an id gap. The access point seeds its off-chain
            // job-id predictor from `NextJobId`, so a single failed create
            // desyncs it from the chain by one and the *next* real job is labeled
            // with a stale id (the documented on-chain/off-chain mislabel -> orphan
            // class, items (a)/(d)). Read the id now, but only bump the counter
            // once the escrow has actually been taken (below).
            let job_id = <NextJobId<T>>::get();

            let now: u32 = frame_system::Pallet::<T>::block_number()
                .try_into()
                .unwrap_or(0);
            let max_dur: u32 = max_duration.try_into().unwrap_or(100_000);

            let job_tier = tier.clone();
            let job = ComputeJob {
                id: job_id,
                gpu_requirements,
                job_type,
                tier: job_tier,
                state: JobState::Pending,
                price: price.try_into().unwrap_or(0),
                max_duration: max_dur,
                created_at: now,
                started_at: None,
                workload_hash,
                result_hash: None,
            };

            T::Currency::transfer(
                &requestor,
                &Self::account_id(),
                price,
                ExistenceRequirement::KeepAlive,
            )?;

            // Escrow taken -> the job id is now genuinely consumed (finding #25).
            <NextJobId<T>>::mutate(|id| *id += 1);
            <Jobs<T>>::insert(job_id, job);
            // Per-token billing in a SEPARATE map so `ComputeJob`'s on-chain layout
            // is unchanged (no storage migration needed). (rate, cap, used)
            match two_rate {
                // Item #66: two-rate job — record input/output rates in the v2
                // map and leave the legacy map empty so settlement cannot bill
                // twice. `actual_*` counters are filled by `submit_result_v2`.
                Some(bill) => {
                    <JobBillingV2<T>>::insert(job_id, bill);
                }
                None => {
                    let (rate, cap) = legacy_rate;
                    <JobBilling<T>>::insert(job_id, (rate, cap, 0u32));
                }
            }
            <JobRequestor<T>>::insert(job_id, who.clone());
            <JobEscrow<T>>::insert(job_id, price);

            let mut jobs = <RequestorJobs<T>>::get(&requestor);
            jobs.push(job_id);
            <RequestorJobs<T>>::insert(&requestor, jobs);
            <ActiveJobCount<T>>::mutate(|c| *c += 1);

            // Item #8: if a provider optimistically pre-booked this id, attach it
            // NOW — in the create's own inclusion block. The provider started
            // GPU work when it saw the tx in the pool, so the job is born
            // `Accepted` and its result can ride the very next block instead of
            // waiting for a second accept/claim block. Best-effort by design: a
            // stale or ineligible claim must never fail (or delay) the create.
            Self::try_attach_optimistic_claim(job_id);

            Self::deposit_event(Event::<T>::JobCreated {
                job_id,
                requestor: who,
                tier,
            });
            Ok(())
        }

        pub fn account_id() -> T::AccountId {
            frame_support::PalletId(*b"gpn/cmkt").into_account_truncating()
        }

        /// Split a job's escrowed `price` into the marketplace `fee`, the
        /// requestor `refund`, and the `provider`'s payout (per-token billing),
        /// then move the funds out of the marketplace account.
        ///
        /// Shared by `complete_job` (provider delivered and settled) and the
        /// expiry path (`apply_expiry`) when a job expired *after* the provider
        /// had already delivered a result (red-team finding #29 — the requestor
        /// must not get a full refund once work is delivered). `AllowDeath`:
        /// sweeping the last escrow may take the marketplace account below ED (it
        /// holds only per-job escrow and is recreated on the next deposit).
        fn settle_escrow(
            job_id: u64,
            escrow: BalanceOf<T>,
            provider: &T::AccountId,
            requestor: &T::AccountId,
        ) -> DispatchResult {
            // ── Per-token billing ──────────────────────────────────────────
            // Item #66: a `create_job_v2` job carries SEPARATE input and output
            // rates, so the real charge is
            // `input_rate × prompt_tokens + output_rate × completion_tokens`
            // (output tokens capped by `max_output_tokens`, total by the escrow).
            // A legacy job carries the single blended rate
            // `price_per_token × actual_tokens`. No rate at all => flat price.
            let charge: BalanceOf<T> = {
                let cap: u128 = escrow.try_into().unwrap_or(u128::MAX);
                let converted =
                    |raw: u128| -> BalanceOf<T> { raw.min(cap).try_into().unwrap_or(escrow) };
                match <JobBillingV2<T>>::get(job_id) {
                    Some(bill) => {
                        if bill.input_price_per_token > 0 || bill.output_price_per_token > 0 {
                            let out_toks: u128 =
                                bill.actual_output_tokens.min(bill.max_output_tokens) as u128;
                            let raw = bill
                                .input_price_per_token
                                .saturating_mul(bill.actual_input_tokens as u128)
                                .saturating_add(
                                    bill.output_price_per_token.saturating_mul(out_toks),
                                );
                            converted(raw)
                        } else {
                            escrow
                        }
                    }
                    None => {
                        let (price_per_token, max_tokens, actual_tokens) =
                            <JobBilling<T>>::get(job_id);
                        if price_per_token > 0 && max_tokens > 0 {
                            let toks: u128 = (actual_tokens.min(max_tokens)) as u128;
                            converted(price_per_token.saturating_mul(toks))
                        } else {
                            escrow
                        }
                    }
                }
            };
            let ed = T::Currency::minimum_balance();
            let mut refund: BalanceOf<T> = escrow.saturating_sub(charge);
            let fee_bps = T::MarketplaceFeeBps::get();
            let mut fee: BalanceOf<T> = charge * fee_bps.into() / 10_000u32.into();
            let mut provider_payment = charge.saturating_sub(fee);

            // The marketplace pallet account is a pass-through escrow holder and
            // must never be left with a *dangling* balance below ED. If the payout
            // or fee is dust, fold it into the payout (no fee on dust jobs).
            if provider_payment < ed || fee < ed {
                provider_payment = charge;
                fee = Zero::zero();
            }
            // Fold a sub-ED refund into the payout too, so the pallet ends at 0.
            if refund > Zero::zero() && refund < ed {
                provider_payment = provider_payment.saturating_add(refund);
                refund = Zero::zero();
            }

            // Route the marketplace fee into the token pallet account first so the
            // fee economy is self-funding: `distribute_fees` draws from the `gpn/tokn`
            // pallet account.
            if !fee.is_zero() {
                T::Currency::transfer(
                    &Self::account_id(),
                    &T::FeeSink::fee_sink(),
                    fee,
                    ExistenceRequirement::AllowDeath,
                )?;
            }
            // Refund any unused escrow to the requestor (fee already out, so the
            // pallet keeps exactly `provider_payment`).
            if !refund.is_zero() {
                T::Currency::transfer(
                    &Self::account_id(),
                    requestor,
                    refund,
                    ExistenceRequirement::AllowDeath,
                )?;
            }
            // Pay the provider last, sweeping the marketplace account to exactly 0.
            T::Currency::transfer(
                &Self::account_id(),
                provider,
                provider_payment,
                ExistenceRequirement::AllowDeath,
            )?;
            Ok(())
        }

        /// The one shared expiry state transition, used by both the permissionless
        /// `expire_job` extrinsic and the `on_initialize` sweep: mark the job
        /// `Failed`, decrement the global count, refund the full escrow to the
        /// requestor, free the provider/requestor capacity slots, emit
        /// `JobExpired`. The caller must have already verified the job exists,
        /// is non-terminal, and is past its deadline.
        pub(crate) fn apply_expiry(job_id: u64, requestor: &T::AccountId) {
            let Some(mut job) = <Jobs<T>>::get(job_id) else {
                return;
            };
            // Red-team finding #29 (compute-marketplace / theft-of-service — the
            // expiry back-door around the #11/#12 requestor-side fixes): expiry
            // refunds the escrow to the requestor *regardless of state*. If the
            // provider had already DELIVERED a result (`AwaitingVerification`),
            // the requestor could obtain compute for free simply by never calling
            // `complete_job` and letting the deadline pass (anyone — or the
            // `on_initialize` sweep — then expires the job and refunds the whole
            // escrow, with the provider unpaid for delivered work). A job that
            // expired with a delivered result must settle to its provider (the
            // same per-token split as `complete_job`); only an *undelivered* job
            // (Pending/Accepted/Running) refunds the requestor in full.
            let delivered = job.state == JobState::AwaitingVerification;
            let delivering_provider = if delivered {
                <JobProvider<T>>::get(job_id)
            } else {
                None
            };
            job.state = JobState::Failed;
            <Jobs<T>>::insert(job_id, job);
            <ActiveJobCount<T>>::mutate(|c| *c = c.saturating_sub(1));

            // Refund/settle the full escrow.
            if let Some(escrow) = <JobEscrow<T>>::take(job_id) {
                // Best-effort: a pathological transfer failure (e.g. the
                // marketplace account under its ED) must not abort the sweep.
                if let Some(provider) = delivering_provider {
                    // Delivered work (finding #29): pay the provider and refund
                    // only the unused remainder to the requestor.
                    let _ = Self::settle_escrow(job_id, escrow, &provider, requestor);
                } else {
                    let _ = T::Currency::transfer(
                        &Self::account_id(),
                        requestor,
                        escrow,
                        ExistenceRequirement::AllowDeath,
                    );
                }
            }
            // Free capacity slots (mirror fail_job/cancel_job).
            if let Some(provider) = <JobProvider<T>>::take(job_id) {
                let mut pj = <ProviderJobs<T>>::get(&provider);
                pj.retain(|&id| id != job_id);
                <ProviderJobs<T>>::insert(&provider, pj);
            }
            let mut rj = <RequestorJobs<T>>::get(requestor);
            rj.retain(|&id| id != job_id);
            <RequestorJobs<T>>::insert(requestor, rj);

            Self::deposit_event(Event::<T>::JobExpired { job_id });
        }

        /// Examine a single job id and expire it if it is non-terminal and past
        /// its deadline. Returns the weight consumed (bounded).
        fn sweep_one(job_id: u64, now: u32) -> Weight {
            let base = T::DbWeight::get().reads(1);
            let Some(job) = <Jobs<T>>::get(job_id) else {
                return base;
            };
            if matches!(
                job.state,
                JobState::Completed | JobState::Cancelled | JobState::Failed
            ) {
                return base;
            }
            let deadline = job.created_at.saturating_add(job.max_duration);
            if now <= deadline {
                return base;
            }
            let Some(requestor) = <JobRequestor<T>>::get(job_id) else {
                return base.saturating_add(T::DbWeight::get().reads(1));
            };
            Self::apply_expiry(job_id, &requestor);
            // Mirror `WeightInfo::expire_job` (marked-full cost; a hand estimate
            // since a hook cannot be benchmarked by the extrinsic harness).
            base.saturating_add(T::DbWeight::get().reads_writes(5, 4))
        }

        /// Bounded, wrapping expiry sweep run from `on_initialize`. Visits up to
        /// `MaxExpirySweepPerBlock` job ids starting at `JobSweepCursor` and
        /// expires any that are past their deadline. The cursor advances each
        /// block and wraps at `NextJobId`, so every id is eventually examined
        /// regardless of when jobs were created or cancelled. `MaxExpirySweepPerBlock
        /// = 0` disables the sweep entirely.
        /// Remove expired optimistic claims (item #8). Bounded by
        /// `MaxOptimisticClaimsPerBlock`. Claims are only ever taken against
        /// `NextJobId`, so there is at most ONE live claim at any time — the map
        /// cannot grow without bound, and this reaper is what guarantees that a
        /// claim whose create never lands disappears instead of dangling.
        fn claim_reap(now: BlockNumberFor<T>) -> Weight {
            let limit = T::MaxOptimisticClaimsPerBlock::get() as usize;
            if limit == 0 {
                return T::DbWeight::get().reads(1);
            }
            let stale: Vec<(u64, OptimisticClaim<T::AccountId, BlockNumberFor<T>>)> =
                <OptimisticClaims<T>>::iter()
                    .filter(|(_, c)| c.expiry < now)
                    .take(limit)
                    .collect();
            let mut weight = T::DbWeight::get().reads(stale.len() as u64 + 1);
            for (job_id, claim) in stale {
                <OptimisticClaims<T>>::remove(job_id);
                Self::deposit_event(Event::<T>::JobClaimExpired {
                    job_id,
                    provider: claim.provider,
                });
                weight = weight.saturating_add(T::DbWeight::get().writes(1));
            }
            weight
        }

        /// Attach a waiting provider to a freshly-created job. Called only from
        /// `create_job`, after the job row exists. Never returns an error: a claim
        /// must not be able to fail a create.
        pub(crate) fn try_attach_optimistic_claim(job_id: u64) {
            let Some(claim) = <OptimisticClaims<T>>::take(job_id) else {
                return;
            };
            let now = frame_system::Pallet::<T>::block_number();
            // `take` above already released the id — a claim is one-shot either
            // way, so a stale one can never be matched to a later create.
            if claim.expiry < now {
                Self::deposit_event(Event::<T>::JobClaimExpired {
                    job_id,
                    provider: claim.provider,
                });
                return;
            }
            let Some(mut job) = <Jobs<T>>::get(job_id) else {
                return;
            };
            let provider = claim.provider;
            // Re-check eligibility at inclusion time, not at claim time: the
            // provider may have unregistered or filled up in between, and the
            // job's own requirements are only known now.
            let eligible = <RegisteredProviders<T>>::contains_key(&provider)
                && (<ProviderJobs<T>>::get(&provider).len() as u32) < T::MaxJobsPerProvider::get()
                && T::GPUAttestation::attested_gflops(&provider) >= job.gpu_requirements.min_gflops;
            if !eligible {
                Self::deposit_event(Event::<T>::JobClaimDropped { job_id, provider });
                return;
            }
            // Born `Accepted` (not `Running`), with `started_at` already set:
            //  * `submit_result` is allowed from `Accepted` for the assigned
            //    provider, so the result still rides the very next block — no
            //    accept→start round trip;
            //  * `fail_job` by the requestor is still legal from `Accepted`
            //    (red-team finding #12 forbids it only once the job is `Running`
            //    /`AwaitingVerification`), so a dead provider cannot pin the
            //    escrow for a whole `max_duration`.
            job.state = JobState::Accepted;
            job.started_at = Some(
                frame_system::Pallet::<T>::block_number()
                    .try_into()
                    .unwrap_or(0),
            );
            <Jobs<T>>::insert(job_id, job);
            <JobProvider<T>>::insert(job_id, provider.clone());
            let mut jobs = <ProviderJobs<T>>::get(&provider);
            jobs.push(job_id);
            <ProviderJobs<T>>::insert(&provider, jobs);
            Self::deposit_event(Event::<T>::JobClaimConsumed { job_id, provider });
        }

        /// Read-only view for the access point: the live optimistic claim on
        /// `job_id`, if any.
        pub fn optimistic_claim(
            job_id: u64,
        ) -> Option<OptimisticClaim<T::AccountId, BlockNumberFor<T>>> {
            <OptimisticClaims<T>>::get(job_id)
        }

        fn expiry_sweep(now: BlockNumberFor<T>) -> Weight {
            let limit = T::MaxExpirySweepPerBlock::get();
            let next_id = <NextJobId<T>>::get();
            let mut weight = T::DbWeight::get().reads(2);
            if limit == 0 || next_id == 0 {
                return weight;
            }

            let now: u32 = now.try_into().unwrap_or(0);
            let mut id = <JobSweepCursor<T>>::get();
            if id >= next_id {
                id = 0;
            }

            let mut checked: u32 = 0;
            while checked < limit && id < next_id {
                weight = weight.saturating_add(Self::sweep_one(id, now));
                id = id.saturating_add(1);
                checked = checked.saturating_add(1);
            }
            // Wrap back to the start once we've walked past the newest job id.
            if id >= next_id {
                id = 0;
            }
            <JobSweepCursor<T>>::put(id);
            weight.saturating_add(T::DbWeight::get().writes(1))
        }
        pub fn provider_active_jobs(who: &T::AccountId) -> Vec<u64> {
            <ProviderJobs<T>>::get(who)
        }
        pub fn requestor_active_jobs(who: &T::AccountId) -> Vec<u64> {
            <RequestorJobs<T>>::get(who)
        }

        /// Borrow-free payload hashing shared by the open/close paths and (off-chain)
        /// the agent's channel manager. The domain tag keeps these signatures from
        /// being replayable in any other signing context.
        pub fn channel_settle_payload(
            channel_id: u64,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
        ) -> [u8; 32] {
            let mut buf = Vec::new();
            buf.extend_from_slice(CHANNEL_SETTLE_DOMAIN);
            channel_id.encode_to(&mut buf);
            balance_requestor.encode_to(&mut buf);
            balance_provider.encode_to(&mut buf);
            nonce.encode_to(&mut buf);
            sp_io::hashing::blake2_256(&buf)
        }

        /// Shared settlement path for cooperative + forced close. Validates the
        /// nonce floor and balance conservation, releases the escrow, and clears
        /// the live-channel index.
        fn settle_channel(
            channel_id: u64,
            mut channel: Channel<T::AccountId>,
            balance_requestor: u128,
            balance_provider: u128,
            nonce: u64,
        ) -> DispatchResult {
            ensure!(nonce > channel.nonce, Error::<T>::ChannelNonceTooLow);
            let escrow = <ChannelEscrow<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            let deposit: u128 = escrow.try_into().unwrap_or(u128::MAX);
            ensure!(
                balance_requestor.saturating_add(balance_provider) == deposit,
                Error::<T>::ChannelBalanceMismatch
            );

            channel.balance_requestor = balance_requestor;
            channel.balance_provider = balance_provider;
            channel.nonce = nonce;
            channel.state = ChannelState::Closed;
            let requestor = channel.requestor.clone();
            let provider = channel.provider.clone();
            <Channels<T>>::insert(channel_id, channel);
            <ChannelEscrow<T>>::remove(channel_id);
            <ChannelIndex<T>>::remove((requestor.clone(), provider.clone()));

            if balance_requestor > 0 {
                let amt: BalanceOf<T> = balance_requestor.try_into().unwrap_or(escrow);
                T::Currency::transfer(
                    &Self::account_id(),
                    &requestor,
                    amt,
                    ExistenceRequirement::AllowDeath,
                )?;
            }
            if balance_provider > 0 {
                let amt: BalanceOf<T> = balance_provider.try_into().unwrap_or(escrow);
                T::Currency::transfer(
                    &Self::account_id(),
                    &provider,
                    amt,
                    ExistenceRequirement::AllowDeath,
                )?;
            }

            Self::deposit_event(Event::<T>::ChannelSettled {
                channel_id,
                balance_requestor,
                balance_provider,
                nonce,
            });
            Ok(())
        }

        /// Close an `Open` channel and return its full escrow to the requestor.
        /// Used only by `refund_expired_channel`, which has already verified the
        /// channel is untouched (no co-signed state ⇒ nothing owed to the
        /// provider). Mirrors the bookkeeping of `settle_channel`.
        fn refund_channel(channel_id: u64, mut channel: Channel<T::AccountId>) -> DispatchResult {
            let escrow = <ChannelEscrow<T>>::get(channel_id).ok_or(Error::<T>::ChannelNotFound)?;
            let requestor = channel.requestor.clone();
            let provider = channel.provider.clone();
            channel.state = ChannelState::Closed;
            <Channels<T>>::insert(channel_id, channel);
            <ChannelEscrow<T>>::remove(channel_id);
            <ChannelIndex<T>>::remove((requestor.clone(), provider.clone()));

            T::Currency::transfer(
                &Self::account_id(),
                &requestor,
                escrow,
                ExistenceRequirement::AllowDeath,
            )?;

            let amount: u128 = escrow.try_into().unwrap_or(u128::MAX);
            Self::deposit_event(Event::<T>::ChannelRefunded {
                channel_id,
                requestor,
                amount,
            });
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frame_support::{
        assert_noop, construct_runtime, derive_impl, parameter_types,
        traits::{BuildGenesisConfig, ConstU128, ConstU16, ConstU32, ConstU64, Everything, Hooks},
    };
    use sp_core::Pair;
    use sp_core::H256;
    use sp_runtime::{
        traits::{BlakeTwo256, IdentityLookup},
        BuildStorage,
    };

    use crate::pallet as local_market;
    use crate::pallet::{
        ActiveJobCount, ChannelEscrow, ChannelIndex, Channels, JobEscrow, JobProvider,
        JobSweepCursor, Jobs, NextChannelId, NextJobId, ProviderEndpoints, RegisteredProviders,
    };

    type Block = frame_system::mocking::MockBlock<Test>;
    type Balance = u128;

    construct_runtime!(
        pub struct Test {
            System: frame_system,
            Balances: pallet_balances,
            Market: local_market,
        }
    );

    #[derive_impl(frame_system::config_preludes::TestDefaultConfig)]
    impl frame_system::Config for Test {
        type BaseCallFilter = Everything;
        type Block = Block;
        type RuntimeEvent = RuntimeEvent;
        type RuntimeCall = RuntimeCall;
        type RuntimeOrigin = RuntimeOrigin;
        type RuntimeTask = RuntimeTask;
        type AccountId = u64;
        type Lookup = IdentityLookup<Self::AccountId>;
        type Nonce = u32;
        type Hash = H256;
        type Hashing = BlakeTwo256;
        type BlockHashCount = ConstU64<250>;
        type DbWeight = ();
        type Version = ();
        type PalletInfo = PalletInfo;
        type AccountData = pallet_balances::AccountData<Balance>;
        type OnNewAccount = ();
        type OnKilledAccount = ();
        type SystemWeightInfo = ();
        type SS58Prefix = ConstU16<42>;
        type OnSetCode = ();
        type MaxConsumers = ConstU32<16>;
    }

    impl pallet_balances::Config for Test {
        type Balance = Balance;
        type RuntimeEvent = RuntimeEvent;
        type DustRemoval = ();
        type ExistentialDeposit = ConstU128<1>;
        type AccountStore = System;
        type WeightInfo = ();
        type MaxLocks = ConstU32<50>;
        type MaxReserves = ConstU32<50>;
        type ReserveIdentifier = [u8; 8];
        type RuntimeHoldReason = RuntimeHoldReason;
        type RuntimeFreezeReason = RuntimeFreezeReason;
        type FreezeIdentifier = [u8; 8];
        type MaxFreezes = ConstU32<10>;
        type DoneSlashHandler = ();
    }

    parameter_types! {
        pub const TestFeeBps: u32 = 100;          // 1% marketplace fee
        pub const TestMaxJobsPerProvider: u32 = 5;
        pub const TestEscrowLock: u64 = 100;
        pub const TestMaxActiveJobs: u32 = 100;
        pub const TestMaxActiveJobsPerRequestor: u32 = 10;
        pub const TestMaxJobDuration: u64 = 10_000;
        pub const TestMaxExpirySweepPerBlock: u32 = 25;
        pub const TestChannelRefundDelay: u64 = 50;
        pub const TestMaxOptimisticClaimTtl: u64 = 10;
        pub const TestMaxOptimisticClaimsPerBlock: u32 = 20;
    }

    // Test-only mock of the gpu-attestation provider: returns a configurable
    // attested GFLOPS value (mutated per-test via the atomic) so we can exercise
    // the proof-of-compute gate without pulling in the real attestation pallet.
    // Per-thread mock value: cargo's test harness runs each test on its own
    // thread, so a `thread_local` gives deterministic per-test isolation (a
    // global atomic would race across parallel tests).
    thread_local! {
        static MOCK_GFLOPS: std::cell::Cell<u64> = const { std::cell::Cell::new(1_000) };
    }
    pub struct MockAttestation;
    impl GPUAttestationProvider<u64> for MockAttestation {
        fn attested_gflops(_: &u64) -> u64 {
            MOCK_GFLOPS.with(|c| c.get())
        }
        fn attested_tier(_: &u64) -> pallet_gpu_attestation::AttestationTier {
            pallet_gpu_attestation::AttestationTier::Silver
        }
    }

    impl crate::pallet::Config for Test {
        type WeightInfo = ();
        type RuntimeEvent = RuntimeEvent;
        type Currency = Balances;
        type MarketplaceFeeBps = TestFeeBps;
        type MaxJobsPerProvider = TestMaxJobsPerProvider;
        type EscrowLockDuration = TestEscrowLock;
        type MaxActiveJobs = TestMaxActiveJobs;
        type MaxActiveJobsPerRequestor = TestMaxActiveJobsPerRequestor;
        type MaxJobDuration = TestMaxJobDuration;
        type MaxExpirySweepPerBlock = TestMaxExpirySweepPerBlock;
        type ChannelRefundDelay = TestChannelRefundDelay;
        type MaxOptimisticClaimTtl = TestMaxOptimisticClaimTtl;
        type MaxOptimisticClaimsPerBlock = TestMaxOptimisticClaimsPerBlock;
        type GPUAttestation = MockAttestation;
        // Test fee sink: a dedicated account (99) that collects marketplace fees.
        type FeeSink = MockFeeSink;
        type ChannelAuth = MockChannelAuth;
        type GpuEntry = MockGpuEntry;
    }

    // Test-only PoW-entry provider: records the (account, fingerprint) it was
    // asked to attest so the marketplace can prove the combined call delegates
    // the work-proof + identity to the attestation pallet before registering.
    thread_local! {
        static MOCK_ENTRY: std::cell::RefCell<Option<(u64, [u8; 32])>> =
            const { std::cell::RefCell::new(None) };
        /// Row 243: lets a test make the pool-boundary precheck refuse with a
        /// specific reason, so `validate_unsigned`'s mapping is testable.
        static MOCK_PRECHECK_REJECT: std::cell::Cell<Option<pallet_gpu_attestation::EntryReject>> =
            const { std::cell::Cell::new(None) };
    }
    pub struct MockGpuEntry;
    impl pallet_gpu_attestation::GpuEntryProvider<u64> for MockGpuEntry {
        fn attest_with_pow(
            who: &u64,
            _pow: &pallet_gpu_attestation::EntryPow,
            _challenge_response: [u8; 32],
            gpu_info_hash: [u8; 32],
            _gpu_count: u8,
            _compute_gflops: u64,
        ) -> frame_support::dispatch::DispatchResult {
            MOCK_ENTRY.with(|c| *c.borrow_mut() = Some((*who, gpu_info_hash)));
            Ok(())
        }
        fn free_entry_used(_who: &u64) -> bool {
            MOCK_ENTRY.with(|c| c.borrow().is_some())
        }
        fn precheck_pow(
            _who: &u64,
            _pow: &pallet_gpu_attestation::EntryPow,
            _gpu_info_hash: &[u8; 32],
        ) -> Result<(), pallet_gpu_attestation::EntryReject> {
            MOCK_PRECHECK_REJECT.with(|c| match c.get() {
                Some(reject) => Err(reject),
                None => Ok(()),
            })
        }
    }

    // Test-only channel signature verifier backed by REAL sr25519 keys. Each
    // account id gets a deterministic key via `register_channel_key`, so tests
    // exercise the actual signature path (not a rubber-stamp mock).
    thread_local! {
        static CHANNEL_KEYS: std::cell::RefCell<
            std::collections::HashMap<u64, sp_core::sr25519::Pair>,
        > = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    pub struct MockChannelAuth;
    impl crate::ChannelSignatureVerifier<u64> for MockChannelAuth {
        fn verify(who: &u64, payload: &[u8; 32], signature: &[u8; 64]) -> bool {
            CHANNEL_KEYS.with(|m| match m.borrow().get(who) {
                Some(pair) => {
                    let sig = sp_core::sr25519::Signature::from_raw(*signature);
                    <sp_core::sr25519::Pair as sp_core::Pair>::verify(&sig, payload, &pair.public())
                }
                None => false,
            })
        }

        /// Test stand-in for the runtime's `verify_ext`: a `0xEE`-prefixed
        /// 64-byte raw sr25519 signature represents a variable-length envelope
        /// (the runtime decodes a SCALE-encoded `GpnSignature` instead).
        fn verify_ext(who: &u64, payload: &[u8; 32], signature: &[u8]) -> bool {
            if let [0xEE, rest @ ..] = signature {
                if rest.len() == 64 {
                    let mut raw = [0u8; 64];
                    raw.copy_from_slice(rest);
                    return Self::verify(who, payload, &raw);
                }
                return false;
            }
            if signature.len() != 64 {
                return false;
            }
            let mut raw = [0u8; 64];
            raw.copy_from_slice(signature);
            Self::verify(who, payload, &raw)
        }
    }
    /// Register (and return) the deterministic sr25519 key for `id`.
    fn register_channel_key(id: u64) -> sp_core::sr25519::Pair {
        let pair = sp_core::sr25519::Pair::from_seed_slice(&[id as u8; 32]).unwrap();
        CHANNEL_KEYS.with(|m| m.borrow_mut().insert(id, pair.clone()));
        pair
    }
    /// Sign a channel settlement as `id`.
    fn sign_settle(id: u64, channel_id: u64, br: u128, bp: u128, nonce: u64) -> [u8; 64] {
        let pair = register_channel_key(id);
        let payload = MarketPallet::channel_settle_payload(channel_id, br, bp, nonce);
        pair.sign(&payload).to_raw()
    }

    /// Extended-form stand-in: `0xEE` + the raw sr25519 signature.
    fn sign_settle_ext(id: u64, channel_id: u64, br: u128, bp: u128, nonce: u64) -> Vec<u8> {
        let mut out = vec![0xEEu8];
        out.extend_from_slice(&sign_settle(id, channel_id, br, bp, nonce));
        out
    }

    /// Test-only fee sink: routes marketplace fees to account 99 so tests can
    /// assert the fee is forwarded off the marketplace pallet account.
    pub struct MockFeeSink;
    impl pallet_gpn_token::FeeSinkProvider<u64> for MockFeeSink {
        fn fee_sink() -> u64 {
            99
        }
    }

    const ALICE: u64 = 1; // requestor
    const BOB: u64 = 2; // provider
    const CAROL: u64 = 3; // third party

    pub fn new_test_ext() -> sp_io::TestExternalities {
        let mut t = frame_system::GenesisConfig::<Test>::default()
            .build_storage()
            .unwrap();
        pallet_balances::GenesisConfig::<Test> {
            balances: vec![(ALICE, 100_000), (BOB, 100_000), (CAROL, 100_000)],
            dev_accounts: None,
        }
        .assimilate_storage(&mut t)
        .unwrap();
        let mut ext = sp_io::TestExternalities::new(t);
        ext.execute_with(|| {
            let cfg = crate::pallet::GenesisConfig::<Test> {
                _config: Default::default(),
            };
            BuildGenesisConfig::build(&cfg);
            System::set_block_number(1);
        });
        ext
    }

    type MarketPallet = crate::pallet::Pallet<Test>;

    fn default_reqs() -> GPURequirements {
        GPURequirements {
            min_vram_mb: 16_000,
            min_compute_capability: 80,
            min_gpu_count: 1,
            min_cuda_cores: 6_000,
            min_gflops: 1_000,
        }
    }

    fn workload() -> [u8; 32] {
        [9u8; 32]
    }

    fn register_provider(who: u64) {
        MarketPallet::register_provider(RuntimeOrigin::signed(who), default_reqs()).unwrap();
    }

    fn provider_jobs_has(who: u64, job_id: u64) -> bool {
        MarketPallet::provider_active_jobs(&who).contains(&job_id)
    }

    fn create_job(who: u64) -> u64 {
        MarketPallet::create_job(
            RuntimeOrigin::signed(who),
            default_reqs(),
            JobType::LLMInference,
            JobTier::Spot,
            1_000,
            0,
            0,
            100,
            workload(),
        )
        .unwrap();
        NextJobId::<Test>::get() - 1
    }

    #[test]
    fn test_initial_state() {
        new_test_ext().execute_with(|| {
            assert_eq!(NextJobId::<Test>::get(), 1);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    // RED-TEAM 2026-10-09 (finding #25): a `create_job` whose escrow transfer fails
    // must NOT consume a `NextJobId` (a permanent id gap desyncs the access
    // point's off-chain job-id predictor -> mislabeled/orphan jobs).
    #[test]
    fn test_create_job_failed_escrow_does_not_consume_job_id() {
        new_test_ext().execute_with(|| {
            // An account with no balance cannot pay the escrow (KeepAlive).
            let poor = 12_345u64;
            let before = NextJobId::<Test>::get();
            let res = MarketPallet::create_job(
                RuntimeOrigin::signed(poor),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100,
                workload(),
            );
            assert!(res.is_err(), "unfunded create must fail");
            assert_eq!(
                NextJobId::<Test>::get(),
                before,
                "a failed create must not consume a job id"
            );
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    // RED-TEAM 2026-10-09 (finding #25): same guarantee for `open_channel`.
    #[test]
    fn test_open_channel_failed_escrow_does_not_consume_channel_id() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let poor = 12_345u64; // no balance
            let before = NextChannelId::<Test>::get();
            let res = MarketPallet::open_channel(RuntimeOrigin::signed(poor), BOB, 1_000, 100);
            assert!(res.is_err(), "unfunded open_channel must fail");
            assert_eq!(
                NextChannelId::<Test>::get(),
                before,
                "a failed open_channel must not consume a channel id"
            );
        });
    }

    #[test]
    fn test_register_provider() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            assert!(RegisteredProviders::<Test>::contains_key(BOB));
            assert_eq!(
                RegisteredProviders::<Test>::get(BOB).unwrap().min_vram_mb,
                16_000
            );
            // Duplicate registration fails
            let dup = MarketPallet::register_provider(RuntimeOrigin::signed(BOB), default_reqs());
            assert_eq!(dup, Err(Error::<Test>::ProviderAlreadyRegistered.into()));
        });
    }

    // ── Proof-of-work onboarding (spec 47) ─────────────────────────────
    fn sample_pow() -> pallet_gpu_attestation::EntryPow {
        pallet_gpu_attestation::EntryPow {
            nonce: 0,
            mix_hash: [1u8; 32],
            solution_hash: [2u8; 32],
            algorithm_version: 1,
        }
    }

    /// The transaction POOL decides `pays_fee` from the call's DispatchInfo —
    /// before dispatch runs. If that says `Yes`, a zero-balance account is
    /// rejected with "Inability to pay some fees" and the free entry can never
    /// happen, no matter what dispatch would do. Box 4 (2026-11-05) hit exactly
    /// that: a valid proof at 7.1 MH/s, still refused for fees.
    #[test]
    fn entry_call_is_fee_free_in_its_dispatch_info() {
        use frame_support::dispatch::{GetDispatchInfo, Pays};
        use frame_support::pallet_prelude::Weight;

        let free = Call::<Test>::register_provider_entry {
            pow: Some(sample_pow()),
            challenge_response: [3u8; 32],
            gpu_info_hash: [4u8; 32],
            gpu_count: 1,
            compute_gflops: 10_000,
            requirements: default_reqs(),
        };
        assert_eq!(
            free.get_dispatch_info().pays_fee,
            Pays::No,
            "entry-with-proof must be Pays::No in DispatchInfo, or the pool rejects zero-balance accounts"
        );

        // No proof -> still `Pays::No` (the fee is what the pool checks; the
        // proof is enforced at dispatch), otherwise a zero-balance caller can
        // not even reach the error.
        let paid = Call::<Test>::register_provider_entry {
            pow: None,
            challenge_response: [3u8; 32],
            gpu_info_hash: [4u8; 32],
            gpu_count: 1,
            compute_gflops: 10_000,
            requirements: default_reqs(),
        };
        assert_eq!(paid.get_dispatch_info().pays_fee, Pays::No);
        let _ = Weight::zero();
    }

    /// Row 243: a refused entry must reach the client as the **actual** reason,
    /// not as `BadProof` (which the RPC layer renders as "Transaction has a bad
    /// signature" — a signature fault on an unsigned call). Each `EntryReject`
    /// code travels as `InvalidTransaction::Custom(n)`; the client maps the
    /// number back to a sentence.
    #[test]
    fn entry_precheck_refusal_reports_its_real_reason() {
        use pallet_gpu_attestation::EntryReject;
        use sp_runtime::traits::ValidateUnsigned;
        use sp_runtime::transaction_validity::{
            InvalidTransaction, TransactionSource, TransactionValidityError,
        };

        let call = || Call::<Test>::register_provider_entry_unsigned {
            account: BOB,
            pow: sample_pow(),
            challenge_response: [3u8; 32],
            gpu_info_hash: [4u8; 32],
            gpu_count: 1,
            compute_gflops: 10_000,
            requirements: default_reqs(),
        };

        new_test_ext().execute_with(|| {
            // A proof below the target: the code the client needs to re-mine.
            MOCK_PRECHECK_REJECT.with(|c| c.set(Some(EntryReject::ProofInvalid)));
            assert_eq!(
                MarketPallet::validate_unsigned(TransactionSource::External, &call()),
                Err(TransactionValidityError::Invalid(
                    InvalidTransaction::Custom(1)
                )),
                "a proof below target must be Custom(1), never BadProof"
            );

            // The per-block cap: transient, retry on the next block.
            MOCK_PRECHECK_REJECT.with(|c| c.set(Some(EntryReject::LimitReached)));
            assert_eq!(
                MarketPallet::validate_unsigned(TransactionSource::External, &call()),
                Err(TransactionValidityError::Invalid(
                    InvalidTransaction::Custom(5)
                )),
                "an exhausted per-block cap must be Custom(5), never BadProof"
            );

            // And when nothing refuses, the unsigned extrinsic is admitted with
            // a tag (the pool rejects untagged unsigned extrinsics, 1019).
            MOCK_PRECHECK_REJECT.with(|c| c.set(None));
            let ok = MarketPallet::validate_unsigned(TransactionSource::External, &call());
            assert!(
                ok.is_ok(),
                "a passing precheck must still admit the entry: {ok:?}"
            );
        });
    }

    #[test]
    fn test_register_provider_entry_with_pow_is_one_call() {
        new_test_ext().execute_with(|| {
            MOCK_ENTRY.with(|c| *c.borrow_mut() = None);
            MarketPallet::register_provider_entry(
                RuntimeOrigin::signed(BOB),
                Some(sample_pow()),
                [3u8; 32],
                [4u8; 32],
                1,
                10_000,
                default_reqs(),
            )
            .unwrap();
            // Registered in the same call…
            assert!(RegisteredProviders::<Test>::contains_key(BOB));
            // …and the work proof + identity were delegated to attestation.
            assert_eq!(MOCK_ENTRY.with(|c| *c.borrow()), Some((BOB, [4u8; 32])));
        });
    }

    /// Spec 49: the call is fee-free for everyone (so the pool never demands a
    /// balance), which means the proof — not a fee — must gate entry. Without a
    /// proof the call fails and nothing is registered.
    #[test]
    fn test_register_provider_entry_without_pow_is_rejected() {
        new_test_ext().execute_with(|| {
            MOCK_ENTRY.with(|c| *c.borrow_mut() = None);
            let err = MarketPallet::register_provider_entry(
                RuntimeOrigin::signed(BOB),
                None,
                [3u8; 32],
                [4u8; 32],
                1,
                10_000,
                default_reqs(),
            )
            .unwrap_err();
            assert_eq!(err, Error::<Test>::EntryProofRequired.into());
            assert!(!RegisteredProviders::<Test>::contains_key(BOB));
            assert_eq!(MOCK_ENTRY.with(|c| *c.borrow()), None);
        });
    }

    #[test]
    fn test_register_provider_entry_rejects_duplicate_before_working() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MOCK_ENTRY.with(|c| *c.borrow_mut() = None);
            let err = MarketPallet::register_provider_entry(
                RuntimeOrigin::signed(BOB),
                Some(sample_pow()),
                [3u8; 32],
                [4u8; 32],
                1,
                10_000,
                default_reqs(),
            )
            .unwrap_err();
            assert_eq!(err, Error::<Test>::ProviderAlreadyRegistered.into());
            assert_eq!(MOCK_ENTRY.with(|c| *c.borrow()), None);
        });
    }

    #[test]
    fn test_unregister_provider() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::unregister_provider(RuntimeOrigin::signed(BOB)).unwrap();
            assert!(!RegisteredProviders::<Test>::contains_key(BOB));
            // Unregistering non-provider fails
            let miss = MarketPallet::unregister_provider(RuntimeOrigin::signed(ALICE));
            assert_eq!(miss, Err(Error::<Test>::ProviderNotRegistered.into()));
        });
    }

    /// Red-team finding #19: deregistration must also retract the advertised
    /// on-chain endpoint, otherwise the scheduler (which discovers providers
    /// ONLY from `ProviderEndpoints`) keeps routing jobs to a ghost provider.
    #[test]
    fn test_unregister_provider_retracts_on_chain_endpoint() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::set_provider_endpoint(
                RuntimeOrigin::signed(BOB),
                b"http://box:8093/status".to_vec(),
            )
            .unwrap();
            assert!(ProviderEndpoints::<Test>::contains_key(BOB));

            MarketPallet::unregister_provider(RuntimeOrigin::signed(BOB)).unwrap();

            assert!(!RegisteredProviders::<Test>::contains_key(BOB));
            assert!(
                !ProviderEndpoints::<Test>::contains_key(BOB),
                "deregistration must retract the on-chain endpoint"
            );
        });
    }

    #[test]
    fn test_create_job_escrows_funds() {
        new_test_ext().execute_with(|| {
            let before = pallet_balances::Pallet::<Test>::free_balance(ALICE);
            let job_id = create_job(ALICE);
            assert_eq!(job_id, 1);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                before - 1_000
            );
            assert_eq!(JobEscrow::<Test>::get(job_id), Some(1_000));
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Pending);
            assert_eq!(ActiveJobCount::<Test>::get(), 1);
        });
    }

    #[test]
    fn test_create_job_rejects_zero_price() {
        new_test_ext().execute_with(|| {
            let result = MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                0,
                0,
                0,
                100,
                workload(),
            );
            assert_eq!(result, Err(Error::<Test>::InsufficientPayment.into()));
        });
    }

    #[test]
    fn test_create_job_rejects_zero_workload() {
        new_test_ext().execute_with(|| {
            let result = MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100,
                [0u8; 32],
            );
            assert_eq!(result, Err(Error::<Test>::InvalidWorkload.into()));
        });
    }

    #[test]
    fn test_create_job_rejects_excessive_duration() {
        new_test_ext().execute_with(|| {
            let result = MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100_001,
                workload(),
            );
            assert_eq!(result, Err(Error::<Test>::JobExpired.into()));
        });
    }

    #[test]
    fn test_accept_job_full_lifecycle() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);

            // Accept
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Accepted);
            assert_eq!(JobProvider::<Test>::get(job_id), Some(BOB));
            assert_eq!(MarketPallet::provider_active_jobs(&BOB), vec![job_id]);

            // Start
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);

            // Submit result
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [5u8; 32], 0).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().result_hash,
                Some([5u8; 32])
            );

            // Complete & pay (the assigned provider finalizes its own job).
            let provider_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::Completed
            );
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
            // 1% fee taken: 1000 - 10 = 990 to provider
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                provider_before + 990
            );
        });
    }

    #[test]
    fn test_complete_job_rejects_third_party() {
        // Red-team finding 2026-10-08: `complete_job` was callable by ANY signed
        // account. From the `Running` state (no result yet) that let a third party
        // — or the requestor — finalize an in-flight job early: per-token billing
        // `actual_tokens` is still 0, so the whole escrow is refunded to the
        // requestor and the provider is paid nothing. Only the requestor or the
        // assigned provider may complete.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);

            // A third party cannot complete the still-running job…
            let escrow_before =
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id());
            assert_noop!(
                MarketPallet::complete_job(RuntimeOrigin::signed(CAROL), job_id),
                Error::<Test>::NotJobProvider
            );
            // …and the job stays Running with its escrow intact.
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                escrow_before
            );

            // The assigned provider still completes normally.
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [5u8; 32], 1).unwrap();
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::Completed
            );
        });
    }

    #[test]
    fn test_complete_job_rejects_requestor_early_completion() {
        // Red-team finding 2026-10-11 (#11): the fix for finding #1 only removed
        // *third parties* from `complete_job`; the REQUESTOR could still finalize
        // an in-flight `Running` job early. With per-token billing `actual_tokens`
        // is 0 ⇒ `charge == 0` ⇒ the whole escrow is refunded to the requestor and
        // the provider is paid nothing for work it is still doing. From `Running`
        // only the assigned provider may complete.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);

            let escrow_before =
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id());
            // The requestor cannot short-circuit a still-running job…
            assert_noop!(
                MarketPallet::complete_job(RuntimeOrigin::signed(ALICE), job_id),
                Error::<Test>::NotJobProvider
            );
            // …the job stays Running with its escrow intact (no zero-charge refund).
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                escrow_before
            );

            // The requestor MAY complete once a result exists (AwaitingVerification).
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [9u8; 32], 1).unwrap();
            MarketPallet::complete_job(RuntimeOrigin::signed(ALICE), job_id).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::Completed
            );
        });
    }

    #[test]
    fn test_fail_job_rejects_requestor_after_work_started() {
        // Red-team finding #12 (2026-10-0x): the fixes for findings #1/#11 closed
        // the requestor/third-party early-refund hole on `complete_job`, but
        // `fail_job` is the same primitive and was callable by the requestor from
        // ANY non-terminal state ⇒ the requestor could refund the full escrow out
        // from under a provider that was `Running` (working) or
        // `AwaitingVerification` (result delivered), paying it nothing. From those
        // states only the assigned provider may fail.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);

            let escrow_before =
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id());
            // Requestor cannot fail a still-running job (no free refund).
            assert_noop!(
                MarketPallet::fail_job(RuntimeOrigin::signed(ALICE), job_id, 3),
                Error::<Test>::NotJobProvider
            );
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);
            assert!(JobEscrow::<Test>::get(job_id).is_some());
            assert_eq!(ActiveJobCount::<Test>::get(), 1);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                escrow_before
            );

            // Nor once the provider has delivered a result (AwaitingVerification).
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 10).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );
            assert_noop!(
                MarketPallet::fail_job(RuntimeOrigin::signed(ALICE), job_id, 4),
                Error::<Test>::NotJobProvider
            );
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );

            // The assigned provider may still fail (its abandon/reconcile path).
            MarketPallet::fail_job(RuntimeOrigin::signed(BOB), job_id, 9).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Failed);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);

            // And the requestor may still fail a job the provider never started
            // (Pending) — the legitimate "fail a stuck job" path.
            let j2 = create_job(ALICE);
            MarketPallet::fail_job(RuntimeOrigin::signed(ALICE), j2, 2).unwrap();
            assert_eq!(Jobs::<Test>::get(j2).unwrap().state, JobState::Failed);
        });
    }

    #[test]
    fn test_two_rate_billing_charges_input_and_output_separately() {
        // Item #66: input and output tokens are priced independently. A job
        // with input_rate 2 and output_rate 10 consuming 100 prompt + 20
        // completion tokens must charge 200 + 200 = 400 (not one blended
        // rate), pay the provider that minus the 1% fee, and refund the rest of
        // the escrow to the requestor.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::create_job_v2(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                10_000,
                2,
                10,
                1_000,
                100,
                workload(),
            )
            .unwrap();
            let job_id = NextJobId::<Test>::get() - 1;
            // The two-rate record lives in its own map; the legacy map is empty.
            let bill = JobBillingV2::<Test>::get(job_id).expect("v2 billing record");
            assert_eq!(bill.input_price_per_token, 2);
            assert_eq!(bill.output_price_per_token, 10);
            assert_eq!(bill.max_output_tokens, 1_000);
            assert_eq!(JobBilling::<Test>::get(job_id), (0, 0, 0));

            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::submit_result_v2(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 100, 20)
                .unwrap();

            let alice_before = pallet_balances::Pallet::<Test>::free_balance(ALICE);
            let bob_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();

            // charge 400, fee 1% = 4, provider 396, requestor refunded 9_600.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                bob_before + 396
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                alice_before + 9_600
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                0
            );
        });
    }

    #[test]
    fn test_two_rate_billing_clips_output_cap_and_escrow() {
        // The output rate is billed only up to `max_output_tokens`, and the
        // total charge can never exceed the escrowed price (which doubles as
        // the requestor's protection against a runaway provider).
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::create_job_v2(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                1,
                10,
                10, // cap: bill at most 10 output tokens
                100,
                workload(),
            )
            .unwrap();
            let job_id = NextJobId::<Test>::get() - 1;
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            // 50 prompt + 500 output tokens reported; output bills as 10.
            // raw = 1 * 50 + 10 * 10 = 150, well inside the 1_000 escrow.
            MarketPallet::submit_result_v2(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 50, 500)
                .unwrap();
            let bob_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            // charge 150 -> fee 1 (1% floors) -> provider 149.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                bob_before + 149
            );

            // Second job: a huge usage must charge the escrow and no more.
            MarketPallet::create_job_v2(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                100,
                1,
                10,
                100_000,
                100,
                workload(),
            )
            .unwrap();
            let job2 = NextJobId::<Test>::get() - 1;
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job2).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job2).unwrap();
            MarketPallet::submit_result_v2(
                RuntimeOrigin::signed(BOB),
                job2,
                [7u8; 32],
                1_000_000,
                1_000_000,
            )
            .unwrap();
            let bob_before2 = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job2).unwrap();
            // Charge capped at the 100 escrow: fee 1, provider 99.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                bob_before2 + 99
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                0
            );
        });
    }

    #[test]
    fn test_two_rate_submit_on_a_legacy_job_still_pays() {
        // A `submit_result_v2` arriving for a legacy single-rate job must not
        // strand the provider: the split is collapsed into the legacy counter.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                10_000,
                2,
                100,
                100,
                workload(),
            )
            .unwrap();
            let job_id = NextJobId::<Test>::get() - 1;
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::submit_result_v2(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 30, 20)
                .unwrap();
            assert_eq!(JobBilling::<Test>::get(job_id), (2, 100, 50));
            assert!(JobBillingV2::<Test>::get(job_id).is_none());

            let bob_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            // charge = 2 * 50 = 100 -> fee 1 -> provider 99.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                bob_before + 99
            );
        });
    }

    #[test]
    fn test_complete_job_routes_fee_to_fee_sink() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 0).unwrap();

            // Fee sink (MockFeeSink -> 99) starts at 0; marketplace pallet
            // account holds the 1000 escrow.
            let sink_before = pallet_balances::Pallet::<Test>::free_balance(99);
            assert_eq!(sink_before, 0);

            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();

            // 1% fee (10) must be forwarded to the fee sink, NOT left in gpn/cmkt.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(99),
                sink_before + 10
            );
            // The marketplace pallet account keeps nothing after escrow + fee.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                0
            );
        });
    }

    #[test]
    fn test_complete_job_small_escrow_below_ed() {
        // Regression: a job whose fee residue is below the existential deposit
        // (escrow * fee% < ED) used to fail `complete_job` with an opaque Token
        // error because the provider payout used KeepAlive on the marketplace
        // pallet account, which must stay >= ED after the transfer. Here escrow
        // = 50, fee = 1% = 0 (integer), so the residue (0) < ED (1): the payout
        // must use AllowDeath and still succeed, sweeping the account to 0.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                50,
                0,
                0,
                100,
                workload(),
            )
            .unwrap();
            let job_id = NextJobId::<Test>::get() - 1;
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 0).unwrap();

            let provider_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), job_id).unwrap();

            // Provider paid the full escrow (fee rounds to 0); marketplace
            // account fully drained (AllowDeath), not blocked by ED.
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                provider_before + 50
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(MarketPallet::account_id()),
                0
            );
        });
    }

    #[test]
    fn test_accept_job_requires_registered_provider() {
        new_test_ext().execute_with(|| {
            let job_id = create_job(ALICE);
            // Carol is not a registered provider
            let result = MarketPallet::accept_job(RuntimeOrigin::signed(CAROL), job_id);
            assert_eq!(result, Err(Error::<Test>::ProviderNotRegistered.into()));
        });
    }

    /// #205 — accepting a job must cost the provider nothing; the requestor pays.
    ///
    /// Two separate facts, both required, and the first is the one that actually bit
    /// (incident #6551, box 1): the transaction POOL decides `pays_fee` from the call's
    /// `DispatchInfo` **before** dispatch runs (see `entry_call_is_fee_free_in_its_dispatch_info`
    /// above), so a `DispatchResult`-returning `accept_job` says `Pays::Yes` and a
    /// zero-balance provider is rejected with "Inability to pay some fees" without ever
    /// reaching dispatch. Returning `Ok(Pays::No.into())` from dispatch is *not enough* —
    /// the weight annotation must carry `Pays::No`. The second assertion keeps the post
    /// info honest too, so dispatch cannot quietly charge a fee the pool allowed.
    #[test]
    fn accept_job_is_fee_free() {
        use frame_support::dispatch::{GetDispatchInfo, Pays};
        use sp_runtime::traits::Dispatchable;
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);

            assert_eq!(
                Call::<Test>::accept_job { job_id }.get_dispatch_info().pays_fee,
                Pays::No,
                "accept_job must be Pays::No in DispatchInfo, or a zero-balance provider can never claim work"
            );

            // A registered provider whose account holds nothing, exactly as #6551 found it.
            pallet_balances::Pallet::<Test>::force_set_balance(RuntimeOrigin::root(), BOB, 0)
                .unwrap();

            let post = RuntimeCall::from(Call::<Test>::accept_job { job_id })
                .dispatch(RuntimeOrigin::signed(BOB))
                .expect("a zero-balance provider must be able to accept a lease");
            assert_eq!(
                post.pays_fee,
                Pays::No,
                "accepting must not charge the provider a fee"
            );
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Accepted);
            assert_eq!(pallet_balances::Pallet::<Test>::free_balance(BOB), 0);
        });
    }

    /// #231 — registering a provider must cost nothing on **any** path.
    ///
    /// The two PoW entry calls (19, 20) are `Pays::No`; the plain
    /// `register_provider` (call_index 0) was the last paid path to
    /// registration, which made "joining costs nothing" false. Both facts are
    /// asserted, for the same reason as `accept_job_is_fee_free`: the pool reads
    /// `pays_fee` from `DispatchInfo` before dispatch, so only the weight
    /// annotation makes a zero-balance account able to register.
    #[test]
    fn register_provider_is_fee_free() {
        use frame_support::dispatch::{GetDispatchInfo, Pays};
        use sp_runtime::traits::Dispatchable;
        new_test_ext().execute_with(|| {
            assert_eq!(
                Call::<Test>::register_provider {
                    requirements: default_reqs()
                }
                .get_dispatch_info()
                .pays_fee,
                Pays::No,
                "register_provider must be Pays::No in DispatchInfo, or a zero-balance account can never join"
            );

            // An account that exists with nothing in it — the shape that used to be
            // rejected by the pool with "Inability to pay some fees".
            pallet_balances::Pallet::<Test>::force_set_balance(RuntimeOrigin::root(), BOB, 0)
                .unwrap();

            let post = RuntimeCall::from(Call::<Test>::register_provider {
                requirements: default_reqs(),
            })
            .dispatch(RuntimeOrigin::signed(BOB))
            .expect("a zero-balance account must be able to register");
            assert_eq!(
                post.pays_fee,
                Pays::No,
                "registering must not charge a fee — item 231"
            );
            assert!(RegisteredProviders::<Test>::contains_key(BOB));
            assert_eq!(pallet_balances::Pallet::<Test>::free_balance(BOB), 0);
        });
    }

    /// #205, spec 52: the *whole* provider-owned transition chain must be free,
    /// not just `accept_job`. A zero-balance provider that accepts a lease and
    /// is then charged (or pool-rejected) for `start_job`/`submit_result`
    /// strands the job exactly as #6551 did — one call later.
    #[test]
    fn zero_balance_provider_can_drive_a_job_to_a_result() {
        use frame_support::dispatch::{GetDispatchInfo, Pays};
        use sp_runtime::traits::Dispatchable;
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);

            // Every provider-owned transition carries `Pays::No` in its
            // DispatchInfo, or the transaction pool rejects it before dispatch.
            let hash = [7u8; 32];
            for (name, info) in [
                (
                    "start_job",
                    Call::<Test>::start_job { job_id }.get_dispatch_info(),
                ),
                (
                    "submit_result",
                    Call::<Test>::submit_result {
                        job_id,
                        result_hash: hash,
                        actual_tokens: 10,
                    }
                    .get_dispatch_info(),
                ),
                (
                    "submit_result_v2",
                    Call::<Test>::submit_result_v2 {
                        job_id,
                        result_hash: hash,
                        input_tokens: 4,
                        output_tokens: 6,
                    }
                    .get_dispatch_info(),
                ),
                (
                    "complete_job",
                    Call::<Test>::complete_job { job_id }.get_dispatch_info(),
                ),
                (
                    "fail_job",
                    Call::<Test>::fail_job { job_id, reason: 1 }.get_dispatch_info(),
                ),
            ] {
                assert_eq!(
                    info.pays_fee,
                    Pays::No,
                    "{name} must be Pays::No for a zero-balance provider to finish a job"
                );
            }

            // The provider holds nothing at all.
            pallet_balances::Pallet::<Test>::force_set_balance(RuntimeOrigin::root(), BOB, 0)
                .unwrap();

            let post = RuntimeCall::from(Call::<Test>::accept_job { job_id })
                .dispatch(RuntimeOrigin::signed(BOB))
                .expect("zero-balance accept");
            assert_eq!(post.pays_fee, Pays::No);

            let post = RuntimeCall::from(Call::<Test>::start_job { job_id })
                .dispatch(RuntimeOrigin::signed(BOB))
                .expect("zero-balance start_job must not be rejected for payment");
            assert_eq!(post.pays_fee, Pays::No);
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Running);

            let post = RuntimeCall::from(Call::<Test>::submit_result {
                job_id,
                result_hash: hash,
                actual_tokens: 10,
            })
            .dispatch(RuntimeOrigin::signed(BOB))
            .expect("zero-balance submit_result");
            assert_eq!(post.pays_fee, Pays::No);
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );

            // The provider is still at zero: nothing on its own path charged it.
            assert_eq!(pallet_balances::Pallet::<Test>::free_balance(BOB), 0);
        });
    }

    #[test]
    fn test_accept_job_not_pending() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            // Double accept fails
            let dup = MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id);
            assert_eq!(dup, Err(Error::<Test>::JobNotPending.into()));
        });
    }

    #[test]
    fn test_start_job_only_by_assigned_provider() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            register_provider(CAROL);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            // Carol (not assigned) cannot start
            let result = MarketPallet::start_job(RuntimeOrigin::signed(CAROL), job_id);
            assert_eq!(result, Err(Error::<Test>::NotJobProvider.into()));
        });
    }

    #[test]
    fn test_submit_result_requires_running() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            // Not running yet — submit fails
            let result =
                MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [5u8; 32], 0);
            assert_eq!(result, Err(Error::<Test>::JobNotRunning.into()));
        });
    }

    #[test]
    fn test_cancel_job_refunds_escrow() {
        new_test_ext().execute_with(|| {
            let job_id = create_job(ALICE);
            let before = pallet_balances::Pallet::<Test>::free_balance(ALICE);
            MarketPallet::cancel_job(RuntimeOrigin::signed(ALICE), job_id).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::Cancelled
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                before + 1_000
            );
            assert!(JobEscrow::<Test>::get(job_id).is_none());
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    #[test]
    fn test_fail_job_refunds_escrow_and_frees_slot() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(ActiveJobCount::<Test>::get(), 1);
            let before = pallet_balances::Pallet::<Test>::free_balance(ALICE);

            // The assigned provider reports failure → state Failed, full escrow
            // refunded to the requestor, ActiveJobCount freed.
            MarketPallet::fail_job(RuntimeOrigin::signed(BOB), job_id, 7).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Failed);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                before + 1_000
            );
            assert!(JobEscrow::<Test>::get(job_id).is_none());
            assert_eq!(ActiveJobCount::<Test>::get(), 0);

            // A stranger cannot fail a job they don't own/request.
            let j2 = create_job(ALICE);
            assert!(MarketPallet::fail_job(RuntimeOrigin::signed(CAROL), j2, 1).is_err());
            // The requestor can (fail a stuck job).
            MarketPallet::fail_job(RuntimeOrigin::signed(ALICE), j2, 2).unwrap();
            assert_eq!(Jobs::<Test>::get(j2).unwrap().state, JobState::Failed);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    #[test]
    fn test_expire_job_permissionless_refunds_and_frees_slot() {
        new_test_ext().execute_with(|| {
            // Helper create_job uses max_duration = 100, created at block 1,
            // so the deadline is block 101.
            let job_id = create_job(ALICE);
            assert_eq!(ActiveJobCount::<Test>::get(), 1);
            let before = pallet_balances::Pallet::<Test>::free_balance(ALICE);

            // Before the deadline it is NOT expirable, even by a stranger.
            System::set_block_number(50);
            assert_eq!(
                MarketPallet::expire_job(RuntimeOrigin::signed(CAROL), job_id),
                Err(Error::<Test>::JobNotExpired.into())
            );

            // Past the deadline ANY signed account (a third party) may reclaim it,
            // the escrow is refunded and the global slot is freed.
            System::set_block_number(200);
            MarketPallet::expire_job(RuntimeOrigin::signed(CAROL), job_id).unwrap();
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Failed);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                before + 1_000
            );
            assert!(JobEscrow::<Test>::get(job_id).is_none());
            assert_eq!(ActiveJobCount::<Test>::get(), 0);

            // A terminal job cannot be expired again.
            assert!(MarketPallet::expire_job(RuntimeOrigin::signed(CAROL), job_id).is_err());
        });
    }

    #[test]
    fn test_expire_job_after_delivery_pays_provider_not_requestor() {
        // Red-team finding #29: expiry must NOT refund the requestor once the
        // provider has DELIVERED a result (AwaitingVerification) — otherwise the
        // requestor gets free compute by never completing. The delivered job
        // settles to the provider (per-token split), like `complete_job`.
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE);
            // Provider accepts, starts and delivers a result.
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 0).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );

            // ALICE already paid the 1_000 escrow at create time.
            let alice_after_escrow = pallet_balances::Pallet::<Test>::free_balance(ALICE);
            let bob_before = pallet_balances::Pallet::<Test>::free_balance(BOB);
            let sink_before = pallet_balances::Pallet::<Test>::free_balance(99);

            // The requestor never completes; past the deadline a THIRD PARTY
            // (permissionless) expires the job.
            System::set_block_number(200);
            MarketPallet::expire_job(RuntimeOrigin::signed(CAROL), job_id).unwrap();

            // The provider IS paid for delivered work (flat billing = 1_000 escrow,
            // 1% fee => 990 payout + 10 fee), and the requestor is NOT refunded the
            // whole escrow (charge consumed it, so the refund is 0).
            let charge: u128 = 1_000;
            let fee: u128 = charge * 100 / 10_000;
            let payout = charge - fee;
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(BOB),
                bob_before + payout
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(99),
                sink_before + fee
            );
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                alice_after_escrow
            );
            assert!(JobEscrow::<Test>::get(job_id).is_none());
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    #[test]
    fn test_expiry_sweep_expires_past_deadline() {
        new_test_ext().execute_with(|| {
            // Helper create_job uses max_duration = 100, created at block 1 →
            // deadline block 101.
            let job_id = create_job(ALICE);
            assert_eq!(ActiveJobCount::<Test>::get(), 1);
            let before = pallet_balances::Pallet::<Test>::free_balance(ALICE);

            // A block before the deadline leaves the job untouched.
            System::set_block_number(50);
            MarketPallet::on_initialize(50);
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Pending);
            assert_eq!(ActiveJobCount::<Test>::get(), 1);

            // Past the deadline the hook auto-expires it — no external caller
            // needed: state Failed, escrow refunded, slot freed.
            System::set_block_number(200);
            MarketPallet::on_initialize(200);
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Failed);
            assert_eq!(
                pallet_balances::Pallet::<Test>::free_balance(ALICE),
                before + 1_000
            );
            assert!(JobEscrow::<Test>::get(job_id).is_none());
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
            // Terminal → a second sweep is a no-op (idempotent).
            MarketPallet::on_initialize(201);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    #[test]
    fn test_expiry_sweep_is_bounded_and_covers_all_ids() {
        new_test_ext().execute_with(|| {
            // 30 jobs across 3 requestors (each capped at 10), ids 1..=30, all
            // with deadline block 101. Sweep limit is 25 per block.
            for who in [ALICE, BOB, CAROL] {
                for _ in 0..10 {
                    create_job(who);
                }
            }
            assert_eq!(ActiveJobCount::<Test>::get(), 30);
            assert_eq!(NextJobId::<Test>::get(), 31);

            System::set_block_number(200);

            // First sweep visits at most `limit` ids → does not expire all 30.
            MarketPallet::on_initialize(200);
            let after_first = ActiveJobCount::<Test>::get();
            assert!(after_first > 0, "a single block must not sweep everything");
            assert!(
                after_first >= 30 - 25,
                "sweep examined at most the per-block limit"
            );

            // Subsequent sweeps (cursor wrapped) finish the job set.
            MarketPallet::on_initialize(201);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
            for id in 1..=30u64 {
                assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Failed);
            }
        });
    }

    #[test]
    fn test_expiry_sweep_skips_terminal_jobs() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            // Complete one job (terminal) and leave one Pending past deadline.
            let done = create_job(ALICE);
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), done).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), done).unwrap();
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), done, [7u8; 32], 0).unwrap();
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), done).unwrap();
            let stuck = create_job(ALICE);

            System::set_block_number(500);
            MarketPallet::on_initialize(500);
            // The completed job is untouched; the stuck one expires.
            assert_eq!(Jobs::<Test>::get(done).unwrap().state, JobState::Completed);
            assert_eq!(Jobs::<Test>::get(stuck).unwrap().state, JobState::Failed);
            assert_eq!(ActiveJobCount::<Test>::get(), 0);
        });
    }

    #[test]
    fn test_cancel_job_only_by_requestor() {
        new_test_ext().execute_with(|| {
            let job_id = create_job(ALICE);
            let result = MarketPallet::cancel_job(RuntimeOrigin::signed(CAROL), job_id);
            assert_eq!(result, Err(Error::<Test>::NotJobRequestor.into()));
        });
    }

    #[test]
    fn test_max_active_jobs_per_requestor() {
        new_test_ext().execute_with(|| {
            // Test cap = 10 concurrent non-terminal jobs per requestor.
            for _ in 0..10 {
                create_job(ALICE);
            }
            let over = MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100,
                workload(),
            );
            assert_eq!(over, Err(Error::<Test>::TooManyRequestorJobs.into()));
            // A DIFFERENT requestor is unaffected — the cap is per-account, not global.
            create_job(CAROL);
            assert_eq!(ActiveJobCount::<Test>::get(), 11);
        });
    }

    #[test]
    fn test_cancel_frees_requestor_slot() {
        new_test_ext().execute_with(|| {
            // Fill ALICE's cap (10), cancel one, and confirm a create is allowed again.
            let j1 = create_job(ALICE);
            for _ in 0..9 {
                create_job(ALICE);
            }
            assert_eq!(RequestorJobs::<Test>::get(ALICE).len(), 10);
            MarketPallet::cancel_job(RuntimeOrigin::signed(ALICE), j1).unwrap();
            // Cancelled id must leave `RequestorJobs` (leak fix), not linger.
            assert_eq!(RequestorJobs::<Test>::get(ALICE).len(), 9);
            create_job(ALICE);
            assert_eq!(RequestorJobs::<Test>::get(ALICE).len(), 10);
        });
    }

    #[test]
    fn test_complete_frees_requestor_slot() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let j1 = create_job(ALICE);
            for _ in 0..9 {
                create_job(ALICE);
            }
            // Complete one job end-to-end, which must free ALICE's slot.
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), j1).unwrap();
            MarketPallet::start_job(RuntimeOrigin::signed(BOB), j1).unwrap();
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), j1, [7u8; 32], 0).unwrap();
            MarketPallet::complete_job(RuntimeOrigin::signed(BOB), j1).unwrap();
            assert_eq!(RequestorJobs::<Test>::get(ALICE).len(), 9);
            create_job(ALICE);
            assert_eq!(RequestorJobs::<Test>::get(ALICE).len(), 10);
        });
    }

    #[test]
    fn test_max_jobs_per_provider() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            // Create 5 jobs (max = 5)
            for _ in 0..5 {
                create_job(ALICE);
            }
            let job6 = create_job(ALICE);
            for i in 1..6u64 {
                MarketPallet::accept_job(RuntimeOrigin::signed(BOB), i).unwrap();
            }
            let result = MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job6);
            assert_eq!(result, Err(Error::<Test>::MaxProviderCapacity.into()));
        });
    }

    #[test]
    fn test_accept_job_rejects_provider_below_min_gflops() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE); // requires min_gflops = 1000
                                            // Attested throughput only 500 GFLOPS < 1000 required.
            MOCK_GFLOPS.with(|c| c.set(500));
            let result = MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id);
            assert_eq!(
                result,
                Err(Error::<Test>::ProviderComputeInsufficient.into())
            );
            assert!(!JobProvider::<Test>::contains_key(job_id));
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Pending);
        });
    }

    #[test]
    fn test_accept_job_rejects_unattested_provider() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE); // requires min_gflops = 1000
                                            // 0 GFLOPS = never attested; cannot serve a paid job with a compute gate.
            MOCK_GFLOPS.with(|c| c.set(0));
            let result = MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id);
            assert_eq!(
                result,
                Err(Error::<Test>::ProviderComputeInsufficient.into())
            );
        });
    }

    #[test]
    fn test_accept_job_passes_when_attested_gflops_meets_requirement() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let job_id = create_job(ALICE); // requires min_gflops = 1000
            MOCK_GFLOPS.with(|c| c.set(1_000)); // exactly meets it
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(JobProvider::<Test>::get(job_id), Some(BOB));
            assert_eq!(Jobs::<Test>::get(job_id).unwrap().state, JobState::Accepted);
        });
    }

    #[test]
    fn test_accept_job_ignores_gate_when_min_gflops_is_zero() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            // Job with no compute requirement (min_gflops = 0) is accepted even
            // by an un-attested provider (0 GFLOPS).
            let mut reqs = default_reqs();
            reqs.min_gflops = 0;
            MarketPallet::create_job(
                RuntimeOrigin::signed(ALICE),
                reqs,
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100,
                workload(),
            )
            .unwrap();
            let job_id = NextJobId::<Test>::get() - 1;
            MOCK_GFLOPS.with(|c| c.set(0));
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), job_id).unwrap();
            assert_eq!(JobProvider::<Test>::get(job_id), Some(BOB));
        });
    }

    // ── Off-chain escrow channel tests (item #2, build-order step 1) ────────

    fn open_default_channel() -> u64 {
        register_provider(BOB);
        MarketPallet::open_channel(RuntimeOrigin::signed(ALICE), BOB, 5_000, 100).unwrap();
        NextChannelId::<Test>::get() - 1
    }

    #[test]
    fn test_open_channel_locks_funds_and_indexes_pair() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            assert_eq!(ChannelEscrow::<Test>::get(ch), Some(5_000));
            assert_eq!(ChannelIndex::<Test>::get((ALICE, BOB)), Some(ch));
            let channel = Channels::<Test>::get(ch).unwrap();
            assert_eq!(channel.balance_requestor, 5_000);
            assert_eq!(channel.balance_provider, 0);
            assert_eq!(channel.state, ChannelState::Open);
            // Funds actually moved into the marketplace escrow account.
            assert_eq!(Balances::free_balance(MarketPallet::account_id()), 5_000);
        });
    }

    #[test]
    fn test_open_channel_rejects_unregistered_provider() {
        new_test_ext().execute_with(|| {
            let res = MarketPallet::open_channel(RuntimeOrigin::signed(ALICE), CAROL, 5_000, 100);
            assert_eq!(res, Err(Error::<Test>::ProviderNotRegistered.into()));
        });
    }

    #[test]
    fn test_cooperative_close_pays_both_parties() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            // Off-chain agreed final state: provider earned 1_200 out of 5_000.
            let (br, bp, n) = (3_800u128, 1_200u128, 1u64);
            let sr = sign_settle(ALICE, ch, br, bp, n);
            let sp = sign_settle(BOB, ch, br, bp, n);
            let alice_before = Balances::free_balance(ALICE);
            let bob_before = Balances::free_balance(BOB);
            // Anyone can relay a fully-signed cooperative close.
            MarketPallet::close_channel(RuntimeOrigin::signed(CAROL), ch, br, bp, n, sr, sp)
                .unwrap();
            assert_eq!(Balances::free_balance(ALICE), alice_before + br);
            assert_eq!(Balances::free_balance(BOB), bob_before + bp);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
            assert_eq!(ChannelEscrow::<Test>::get(ch), None);
            assert_eq!(ChannelIndex::<Test>::get((ALICE, BOB)), None);
            assert_eq!(Balances::free_balance(MarketPallet::account_id()), 0);
        });
    }

    #[test]
    fn test_close_rejects_forged_signature() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            // Requestor tries to settle ALL funds back to itself; the "provider"
            // signature is forged (signed by CAROL, not BOB).
            let (br, bp, n) = (5_000u128, 0u128, 1u64);
            let sr = sign_settle(ALICE, ch, br, bp, n);
            let forged = sign_settle(CAROL, ch, br, bp, n);
            let res = MarketPallet::close_channel(
                RuntimeOrigin::signed(ALICE),
                ch,
                br,
                bp,
                n,
                sr,
                forged,
            );
            assert_eq!(res, Err(Error::<Test>::InvalidChannelSignature.into()));
            assert_eq!(Channels::<Test>::get(ch).unwrap().state, ChannelState::Open);
        });
    }

    #[test]
    fn test_close_rejects_balance_mismatch() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            // Sum (4_800) != deposit (5_000): escrow couldn't be fully drained.
            let (br, bp, n) = (3_800u128, 1_000u128, 1u64);
            let sr = sign_settle(ALICE, ch, br, bp, n);
            let sp = sign_settle(BOB, ch, br, bp, n);
            let res =
                MarketPallet::close_channel(RuntimeOrigin::signed(ALICE), ch, br, bp, n, sr, sp);
            assert_eq!(res, Err(Error::<Test>::ChannelBalanceMismatch.into()));
        });
    }

    #[test]
    fn test_force_close_blocked_before_deadline() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            let (br, bp, n) = (3_800u128, 1_200u128, 1u64);
            let sp = sign_settle(BOB, ch, br, bp, n);
            let res =
                MarketPallet::force_close_channel(RuntimeOrigin::signed(ALICE), ch, br, bp, n, sp);
            assert_eq!(res, Err(Error::<Test>::ChannelNotExpired.into()));
        });
    }

    #[test]
    fn test_cooperative_close_v2_accepts_extended_signatures() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            let (br, bp, n) = (3_800u128, 1_200u128, 1u64);
            let sr = sign_settle_ext(ALICE, ch, br, bp, n);
            let sp = sign_settle_ext(BOB, ch, br, bp, n);
            let alice_before = Balances::free_balance(ALICE);
            let bob_before = Balances::free_balance(BOB);
            MarketPallet::close_channel_v2(RuntimeOrigin::signed(CAROL), ch, br, bp, n, sr, sp)
                .unwrap();
            assert_eq!(Balances::free_balance(ALICE), alice_before + br);
            assert_eq!(Balances::free_balance(BOB), bob_before + bp);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
        });
    }

    #[test]
    fn test_close_v2_rejects_forged_extended_signature() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            let (br, bp, n) = (5_000u128, 0u128, 1u64);
            let sr = sign_settle_ext(ALICE, ch, br, bp, n);
            let forged = sign_settle_ext(CAROL, ch, br, bp, n);
            let res = MarketPallet::close_channel_v2(
                RuntimeOrigin::signed(ALICE),
                ch,
                br,
                bp,
                n,
                sr,
                forged,
            );
            assert_eq!(res, Err(Error::<Test>::InvalidChannelSignature.into()));
            assert_eq!(Channels::<Test>::get(ch).unwrap().state, ChannelState::Open);
        });
    }

    #[test]
    fn test_force_close_v2_settles_with_extended_counterparty_sig() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            let (br, bp, n) = (3_800u128, 1_200u128, 1u64);
            let sp = sign_settle_ext(BOB, ch, br, bp, n);
            System::set_block_number(101); // opened_at(1) + ttl(100)
            let bob_before = Balances::free_balance(BOB);
            MarketPallet::force_close_channel_v2(RuntimeOrigin::signed(ALICE), ch, br, bp, n, sp)
                .unwrap();
            assert_eq!(Balances::free_balance(BOB), bob_before + bp);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
        });
    }

    #[test]
    fn test_force_close_after_deadline_settles_with_counterparty_sig() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            let (br, bp, n) = (3_800u128, 1_200u128, 1u64);
            let sp = sign_settle(BOB, ch, br, bp, n);
            System::set_block_number(101); // opened_at(1) + ttl(100)
            let bob_before = Balances::free_balance(BOB);
            MarketPallet::force_close_channel(RuntimeOrigin::signed(ALICE), ch, br, bp, n, sp)
                .unwrap();
            assert_eq!(Balances::free_balance(BOB), bob_before + bp);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
        });
    }

    // ── Red-team finding #20: untouched-channel escrow lock ─────────────────

    #[test]
    fn test_refund_expired_channel_returns_full_escrow_to_requestor() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            // The provider never co-signs anything: the requestor holds NO
            // counterparty signature, so neither `close_channel` nor
            // `force_close_channel` can release the escrow. Before the fix this
            // stranded the deposit forever; now the requestor can reclaim it
            // after the deadline.
            let escrow = ChannelEscrow::<Test>::get(ch).unwrap();
            assert_eq!(escrow, 5_000);
            let alice_before = Balances::free_balance(ALICE);

            System::set_block_number(151); // deadline(101) + ChannelRefundDelay(50)
            MarketPallet::refund_expired_channel(RuntimeOrigin::signed(ALICE), ch).unwrap();

            // Full escrow returned, pallet account swept to 0, index cleared.
            assert_eq!(Balances::free_balance(ALICE), alice_before + escrow);
            assert_eq!(ChannelEscrow::<Test>::get(ch), None);
            assert_eq!(ChannelIndex::<Test>::get((ALICE, BOB)), None);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
            assert_eq!(Balances::free_balance(MarketPallet::account_id()), 0);
        });
    }

    #[test]
    fn test_refund_expired_channel_rejected_before_deadline() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            // Still inside the TTL: the provider may yet co-sign, so no refund.
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(ALICE), ch);
            assert_eq!(res, Err(Error::<Test>::ChannelNotExpired.into()));
            assert_eq!(Channels::<Test>::get(ch).unwrap().state, ChannelState::Open);
            assert_eq!(ChannelEscrow::<Test>::get(ch), Some(5_000));
        });
    }

    #[test]
    fn test_refund_expired_channel_blocked_during_dispute_window() {
        new_test_ext().execute_with(|| {
            // RED-TEAM finding #30: the on-chain `nonce`/`balance_provider`
            // fields never reflect off-chain co-signed state, so the "untouched"
            // guard alone cannot protect a provider that delivered work. The
            // post-deadline dispute window forces the requestor to wait, giving
            // the provider a race-free chance to force-close its latest state.
            let ch = open_default_channel();
            let escrow = ChannelEscrow::<Test>::get(ch).unwrap();
            let alice_before = Balances::free_balance(ALICE);

            // Exactly at the deadline the refund must still be refused.
            System::set_block_number(101);
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(ALICE), ch);
            assert_eq!(res, Err(Error::<Test>::ChannelWithinDisputePeriod.into()));

            // One block short of the window also refused; escrow untouched.
            System::set_block_number(150);
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(ALICE), ch);
            assert_eq!(res, Err(Error::<Test>::ChannelWithinDisputePeriod.into()));
            assert_eq!(ChannelEscrow::<Test>::get(ch), Some(escrow));
            assert_eq!(Channels::<Test>::get(ch).unwrap().state, ChannelState::Open);
            assert_eq!(Balances::free_balance(ALICE), alice_before);

            // During the window the provider CAN still force-close its claim
            // with the requestor-co-signed latest state (proving the window is
            // meaningful), which is exactly what the requestor's refund cannot
            // pre-empt any more.
            let (br, bp, n) = (3_000u128, 2_000u128, 1u64);
            let sr = sign_settle(ALICE, ch, br, bp, n);
            let bob_before = Balances::free_balance(BOB);
            MarketPallet::force_close_channel(RuntimeOrigin::signed(BOB), ch, br, bp, n, sr)
                .unwrap();
            assert_eq!(Balances::free_balance(BOB), bob_before + bp);
            assert_eq!(
                Channels::<Test>::get(ch).unwrap().state,
                ChannelState::Closed
            );
            // The requestor's later refund now fails (channel already closed).
            System::set_block_number(151);
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(ALICE), ch);
            assert_eq!(res, Err(Error::<Test>::ChannelNotOpen.into()));
        });
    }

    #[test]
    fn test_refund_expired_channel_rejected_for_non_requestor() {
        new_test_ext().execute_with(|| {
            let ch = open_default_channel();
            System::set_block_number(101);
            // Neither the provider nor a third party may sweep the deposit back;
            // only the funding requestor.
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(BOB), ch);
            assert_eq!(res, Err(Error::<Test>::NotJobRequestor.into()));
            let res = MarketPallet::refund_expired_channel(RuntimeOrigin::signed(CAROL), ch);
            assert_eq!(res, Err(Error::<Test>::NotJobRequestor.into()));
            assert_eq!(ChannelEscrow::<Test>::get(ch), Some(5_000));
        });
    }

    // ---- item #8: pallet-side optimistic claim ------------------------------
    //
    // A provider that has seen a create in the pool reserves `NextJobId`; the
    // create attaches it in the inclusion block. What must hold:
    //   * the job is born `Accepted` with that provider (no second block wait)
    //   * double-claim is rejected (one winner, no displacement)
    //   * a claim is always bounded and can never dangle (ttl cap + reaper)
    //   * a stale/expired claim never attaches and never fails a create
    //   * a claim can never outlive a cancelled/never-landed create
    //   * an ineligible provider at inclusion does not block or fail the create

    fn claim(who: u64, job_id: u64, ttl: u64) -> frame_support::dispatch::DispatchResult {
        MarketPallet::reserve_optimistic_claim(RuntimeOrigin::signed(who), job_id, ttl)
    }

    #[test]
    fn test_optimistic_claim_attaches_provider_in_create_block() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            assert_eq!(
                MarketPallet::optimistic_claim(next).map(|c| c.provider),
                Some(BOB)
            );

            // The create lands. Same block: job exists, is already assigned to
            // BOB (and clocked), and the claim is gone (one-shot).
            let job_id = create_job(ALICE);
            assert_eq!(job_id, next);
            let j = Jobs::<Test>::get(job_id).unwrap();
            assert_eq!(j.state, JobState::Accepted);
            assert_eq!(j.started_at, Some(System::block_number() as u32));
            assert_eq!(JobProvider::<Test>::get(job_id), Some(BOB));
            assert_eq!(MarketPallet::optimistic_claim(job_id), None);
            assert!(provider_jobs_has(BOB, job_id));
            // …and the provider's result can ride the very next block.
            System::set_block_number(System::block_number() + 1);
            MarketPallet::submit_result(RuntimeOrigin::signed(BOB), job_id, [7u8; 32], 10).unwrap();
            assert_eq!(
                Jobs::<Test>::get(job_id).unwrap().state,
                JobState::AwaitingVerification
            );
        });
    }

    #[test]
    fn test_optimistic_claim_double_claim_rejected() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            register_provider(CAROL);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            // Same id, different provider: rejected, and BOB keeps the claim.
            assert_eq!(
                claim(CAROL, next, 5),
                Err(Error::<Test>::ClaimAlreadyReserved.into())
            );
            // Same provider re-claiming is also rejected (a refresh call would
            // make the expiry extendable, defeating the bound).
            assert_eq!(
                claim(BOB, next, 9),
                Err(Error::<Test>::ClaimAlreadyReserved.into())
            );
            let id = create_job(ALICE);
            assert_eq!(JobProvider::<Test>::get(id), Some(BOB));
        });
    }

    #[test]
    fn test_optimistic_claim_ttl_is_bounded() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            // unbounded is not an option: 0 and > MaxOptimisticClaimTtl rejected
            assert_eq!(
                claim(BOB, next, 0),
                Err(Error::<Test>::ClaimTtlInvalid.into())
            );
            assert_eq!(
                claim(BOB, next, TestMaxOptimisticClaimTtl::get() + 1),
                Err(Error::<Test>::ClaimTtlInvalid.into())
            );
            claim(BOB, next, TestMaxOptimisticClaimTtl::get()).unwrap();
            assert_eq!(
                MarketPallet::optimistic_claim(next).unwrap().expiry,
                System::block_number() + TestMaxOptimisticClaimTtl::get()
            );
        });
    }

    #[test]
    fn test_optimistic_claim_only_targets_the_next_id() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            // A future id (no create in flight for it yet) is not claimable…
            assert_eq!(
                claim(BOB, next + 3, 5),
                Err(Error::<Test>::ClaimNotNextJob.into())
            );
            // …and an id that already exists must go through accept_job.
            let id = create_job(ALICE);
            assert_eq!(claim(BOB, id, 5), Err(Error::<Test>::ClaimJobExists.into()));
        });
    }

    #[test]
    fn test_optimistic_claim_requires_a_registered_provider() {
        new_test_ext().execute_with(|| {
            let next = NextJobId::<Test>::get();
            assert_eq!(
                claim(CAROL, next, 5),
                Err(Error::<Test>::ProviderNotRegistered.into())
            );
        });
    }

    #[test]
    fn test_optimistic_claim_expires_and_is_reaped() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 3).unwrap();
            let expiry = MarketPallet::optimistic_claim(next).unwrap().expiry;

            // Still live on the expiry block (inclusive)…
            System::set_block_number(expiry);
            MarketPallet::on_initialize(expiry);
            assert!(MarketPallet::optimistic_claim(next).is_some());

            // …gone the block after, without any create ever landing.
            System::set_block_number(expiry + 1);
            MarketPallet::on_initialize(expiry + 1);
            assert_eq!(MarketPallet::optimistic_claim(next), None);
            // The id is still free for a normal create, which stays Pending.
            let id = create_job(ALICE);
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
            assert_eq!(JobProvider::<Test>::get(id), None);
        });
    }

    /// The reaper is not guaranteed to have run in the same block the create
    /// lands (hooks are ordered, and an authority could reorg). Consumption must
    /// therefore check the expiry ITSELF, and must fail safe: no attach, no
    /// failure of the create, no dangling row.
    #[test]
    fn test_optimistic_claim_expired_before_consumption_never_attaches() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 2).unwrap();
            let expiry = MarketPallet::optimistic_claim(next).unwrap().expiry;
            // Jump past the expiry WITHOUT running the hook.
            System::set_block_number(expiry + 5);
            let id = create_job(ALICE);
            assert_eq!(id, next, "a stale claim must not consume or shift the id");
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
            assert_eq!(JobProvider::<Test>::get(id), None);
            assert_eq!(
                MarketPallet::optimistic_claim(id),
                None,
                "a stale claim must be taken (not left dangling) when seen"
            );
            // The job is still claimable by the normal path.
            MarketPallet::accept_job(RuntimeOrigin::signed(BOB), id).unwrap();
        });
    }

    /// A create that never lands (rejected in the pool, or its escrow fails) must
    /// leave nothing behind: the claim expires on schedule and the job id is
    /// still usable.
    #[test]
    fn test_optimistic_claim_survives_a_failed_create_then_expires() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 2).unwrap();
            // Unfunded requestor ⇒ create fails, id not consumed.
            let poor = 12_345u64;
            let res = MarketPallet::create_job(
                RuntimeOrigin::signed(poor),
                default_reqs(),
                JobType::LLMInference,
                JobTier::Spot,
                1_000,
                0,
                0,
                100,
                workload(),
            );
            assert!(res.is_err());
            assert_eq!(NextJobId::<Test>::get(), next);
            // Claim is still valid for the id that is still pending…
            assert!(MarketPallet::optimistic_claim(next).is_some());
            // …and expires if the retry never comes.
            let expiry = MarketPallet::optimistic_claim(next).unwrap().expiry;
            System::set_block_number(expiry + 1);
            MarketPallet::on_initialize(expiry + 1);
            assert_eq!(MarketPallet::optimistic_claim(next), None);
            let id = create_job(ALICE);
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
        });
    }

    /// If the create lands and is then torn down, the provider must not keep a
    /// phantom job in `ProviderJobs` (that would leak a `MaxJobsPerProvider`
    /// slot — the failure mode the capacity migration exists for).
    #[test]
    fn test_optimistic_claim_job_failure_frees_provider_slot() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            let id = create_job(ALICE);
            assert!(provider_jobs_has(BOB, id));
            // An attached job cannot be cancelled (cancel requires Pending); the
            // requestor's escape hatch is fail_job from Accepted, which must
            // clean up after itself.
            assert_eq!(
                MarketPallet::cancel_job(RuntimeOrigin::signed(ALICE), id),
                Err(Error::<Test>::JobNotPending.into())
            );
            MarketPallet::fail_job(RuntimeOrigin::signed(ALICE), id, 1).unwrap();
            assert!(!provider_jobs_has(BOB, id), "provider slot leaked");
            assert_eq!(JobProvider::<Test>::get(id), None);
        });
    }

    #[test]
    fn test_optimistic_claim_released_early() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            // Only the holder may release.
            assert_eq!(
                MarketPallet::release_optimistic_claim(RuntimeOrigin::signed(CAROL), next),
                Err(Error::<Test>::ClaimNotHeld.into())
            );
            MarketPallet::release_optimistic_claim(RuntimeOrigin::signed(BOB), next).unwrap();
            assert_eq!(MarketPallet::optimistic_claim(next), None);
            // Released ⇒ the create is completely unaffected…
            let id = create_job(ALICE);
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
            // …and a second release has nothing to release.
            assert_eq!(
                MarketPallet::release_optimistic_claim(RuntimeOrigin::signed(BOB), next),
                Err(Error::<Test>::ClaimNotHeld.into())
            );
        });
    }

    #[test]
    fn test_optimistic_claim_dropped_when_provider_unregistered() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            // Provider leaves between claim and inclusion.
            MarketPallet::unregister_provider(RuntimeOrigin::signed(BOB)).unwrap();
            let id = create_job(ALICE);
            assert_eq!(
                Jobs::<Test>::get(id).unwrap().state,
                JobState::Pending,
                "a dropped claim must leave the job Pending, not fail the create"
            );
            assert_eq!(JobProvider::<Test>::get(id), None);
            assert_eq!(MarketPallet::optimistic_claim(id), None);
        });
    }

    #[test]
    fn test_optimistic_claim_dropped_when_compute_requirement_unmet() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            // The provider's attested throughput drops below what the job wants
            // (re-attestation / hardware change) — the claim must not smuggle it
            // past the proof-of-compute gate.
            MOCK_GFLOPS.with(|c| c.set(10));
            let id = create_job(ALICE); // default_reqs() needs 1_000 GFLOPS
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
            assert_eq!(JobProvider::<Test>::get(id), None);
            // And the normal accept path still enforces the same gate.
            assert_eq!(
                MarketPallet::accept_job(RuntimeOrigin::signed(BOB), id),
                Err(Error::<Test>::ProviderComputeInsufficient.into())
            );
        });
    }

    #[test]
    fn test_optimistic_claim_dropped_when_provider_at_capacity() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            // Fill BOB to `MaxJobsPerProvider`.
            for _ in 0..TestMaxJobsPerProvider::get() {
                let id = create_job(ALICE);
                MarketPallet::accept_job(RuntimeOrigin::signed(BOB), id).unwrap();
            }
            let next = NextJobId::<Test>::get();
            claim(BOB, next, 5).unwrap();
            let id = create_job(ALICE);
            assert_eq!(Jobs::<Test>::get(id).unwrap().state, JobState::Pending);
            assert_eq!(JobProvider::<Test>::get(id), None);
        });
    }

    /// Two claims in a row (the legitimate case: claim id N, create N lands, then
    /// claim N+1) must both work — the map must not leak the consumed row.
    #[test]
    fn test_optimistic_claim_can_be_repeated_for_successive_ids() {
        new_test_ext().execute_with(|| {
            register_provider(BOB);
            for _ in 0..3 {
                let next = NextJobId::<Test>::get();
                claim(BOB, next, 5).unwrap();
                let id = create_job(ALICE);
                assert_eq!(id, next);
                assert_eq!(JobProvider::<Test>::get(id), Some(BOB));
                assert_eq!(MarketPallet::optimistic_claim(id), None);
            }
            assert_eq!(crate::pallet::OptimisticClaims::<Test>::iter().count(), 0);
        });
    }
}
