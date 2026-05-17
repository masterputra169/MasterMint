# 03 — Core Engine

The Rust backend. Designed as Tokio tasks running in a single binary, communicating via channels and a shared `AppState`.

## `crates/core` — Shared Types

Pure types + traits with no I/O. Re-exported by everything else.

### Key Types

```rust
// crates/core/src/types/mint.rs
use alloy_primitives::{Address, B256, U256};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintTarget {
    pub id: Uuid,
    pub label: String,
    pub source_url: String,
    pub config: MintConfig,
    pub status: TargetStatus,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub trigger: TriggerSpec,
    pub gas_policy: GasPolicy,
    pub wallet_ids: Vec<Uuid>,
    pub max_per_wallet: u32,
    pub strategy: SubmissionStrategy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintConfig {
    pub contract: Address,
    pub function_selector: [u8; 4],
    pub function_signature: String,    // human-readable, e.g. "mint(uint256)"
    pub price_wei: U256,
    pub args_template: ArgsTemplate,   // how to fill function args at exec time
    pub chain_id: u64,
    pub abi_source: AbiSource,         // verified, heuristic, manual
    pub confidence: Confidence,        // High / Medium / Low
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TriggerSpec {
    Immediate,
    SaleStateFlag { storage_slot: B256, expected: B256 },
    BlockNumber(u64),
    Timestamp(i64),
    ContractDeployed { factory: Address, init_code_hash: B256 },
    PendingTxPattern { to: Address, selector: [u8; 4] },
    Manual,                            // wait for operator GO
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TargetStatus {
    Draft,
    Armed,
    Triggered { at: chrono::DateTime<chrono::Utc> },
    Submitting,
    Confirmed { tx_hash: B256, block: u64 },
    Failed { reason: String },
    Cooldown,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GasPolicy {
    pub mode: GasMode,
    pub max_priority_fee_gwei: f64,
    pub max_fee_gwei: f64,
    pub gas_limit: u64,
    pub priority_fee_percentile: u8,   // 50, 75, 90, 95, 99
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GasMode {
    Conservative,
    Aggressive,
    Custom,
    Auto,    // bot picks based on competitor pressure
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmissionStrategy {
    pub channels: Vec<SubmissionChannel>,
    pub stagger_ms: u64,               // delay between channels (0 = parallel)
    pub replacement_policy: ReplacementPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SubmissionChannel {
    PublicMempool { provider_id: String },
    Flashbots { max_blocks: u8 },
    BloxRoute { stealth: bool },
    MevShare,
}
```

### Errors

```rust
// crates/core/src/error.rs
use thiserror::Error;

#[derive(Error, Debug)]
pub enum BotError {
    #[error("rpc error from {provider}: {source}")]
    Rpc { provider: String, source: anyhow::Error },

    #[error("detection failed: {0}")]
    Detection(String),

    #[error("wallet error: {0}")]
    Wallet(String),

    #[error("nonce conflict for wallet {wallet}: expected {expected}, got {actual}")]
    NonceConflict { wallet: Uuid, expected: u64, actual: u64 },

    #[error("config invalid: {0}")]
    Config(String),

    #[error("storage error: {0}")]
    Storage(#[from] sqlx::Error),

    #[error("redis error: {0}")]
    Redis(#[from] redis::RedisError),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, BotError>;
```

## `crates/bot-node` — Main Binary

Wires everything together. Pseudo-`main.rs`:

```rust
#[tokio::main(flavor = "multi_thread", worker_threads = 8)]
async fn main() -> anyhow::Result<()> {
    // 1. Load config
    let cfg = AppConfig::load()?;

    // 2. Initialize telemetry
    telemetry::init(&cfg.telemetry)?;

    // 3. Build storage layer
    let store = store::Store::connect(&cfg.redis_url, &cfg.database_url).await?;
    store.migrate().await?;

    // 4. Build RPC layer
    let rpc = rpc::RpcManager::new(cfg.rpc.clone()).await?;

    // 5. Build wallet manager
    let wallets = wallet::WalletManager::load(&cfg.wallet_keystore_dir, &cfg.wallet_password)?;

    // 6. Build sub-services
    let gas_oracle = gas_oracle::GasOracle::new(rpc.clone()).start().await;
    let mempool = mempool::MempoolMonitor::new(rpc.clone()).start().await;
    let detection = detection::DetectionService::new(rpc.clone(), store.clone());
    let tx_pipeline = tx_pipeline::TxPipeline::new(rpc.clone(), wallets.clone(), gas_oracle.handle());

    // 7. Orchestrator binds them together
    let orchestrator = orchestrator::Orchestrator::new(
        store.clone(),
        rpc.clone(),
        mempool.handle(),
        gas_oracle.handle(),
        tx_pipeline.clone(),
        wallets.clone(),
    ).start().await;

    // 8. API server
    let app_state = api::AppState {
        orchestrator: orchestrator.handle(),
        detection,
        wallets: wallets.clone(),
        store: store.clone(),
    };

    api::serve(cfg.bind_addr, cfg.auth_token.clone(), app_state).await?;
    Ok(())
}
```

## Inter-Module Communication

Two patterns:

### 1. Handle Pattern (preferred for low-frequency commands)

Each long-running service exposes a `Handle` (cheaply cloneable, holds an `mpsc::Sender`).

```rust
pub struct OrchestratorHandle {
    tx: mpsc::Sender<OrchestratorCmd>,
}

impl OrchestratorHandle {
    pub async fn arm_target(&self, target: MintTarget) -> Result<()> {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.tx.send(OrchestratorCmd::Arm { target, resp: resp_tx }).await?;
        resp_rx.await?
    }
}
```

### 2. Broadcast Channel (high-fan-out events)

Mempool events, block events, tx confirmations → `tokio::sync::broadcast::Sender<Event>`.

```rust
pub struct MempoolHandle {
    blocks: broadcast::Receiver<BlockEvent>,
    pending: broadcast::Receiver<PendingTxEvent>,
}
```

Subscribers `.resubscribe()` to get a fresh receiver. Lagged subscribers drop oldest events (acceptable for monitoring; not for hot-path triggers — those use a dedicated path).

## Crate-by-Crate Responsibilities

| Crate | Inputs | Outputs | Files (see) |
|---|---|---|---|
| `core` | — | Types, traits, errors | this file |
| `rpc` | RPC URLs | `Provider` trait impls, multi-provider failover | `06-RPC-INFRASTRUCTURE.md` |
| `detection` | URL string | `MintConfig` proposal | `04-MINT-DETECTION.md` |
| `gas-oracle` | Block events from RPC | Current gas params | `05-GAS-STRATEGY.md` |
| `mempool` | RPC subscriptions | Pending tx + block events | `08-MEMPOOL-MONITOR.md` |
| `tx-pipeline` | `MintTarget` + gas + wallet | Broadcast tx hashes per channel | `07-TRANSACTION-PIPELINE.md` |
| `wallet` | Keystore + nonce state | Signed transactions | `09-WALLET-MANAGEMENT.md` |
| `orchestrator` | Targets + events | State machine transitions | this file (below) |
| `api` | HTTP/WS requests | Domain commands | `10-API-LAYER.md` |
| `store` | Domain objects | Redis + Postgres ops | `12-DATA-LAYER.md` |
| `telemetry` | — | OTel pipeline | `13-DEPLOYMENT.md` |

## Orchestrator State Machine (more detail)

The orchestrator owns target lifecycle. Every event flows through it.

```rust
pub struct Orchestrator {
    store: Store,
    rpc: RpcManager,
    mempool: MempoolHandle,
    gas: GasOracleHandle,
    pipeline: TxPipeline,
    wallets: WalletManager,
    cmd_rx: mpsc::Receiver<OrchestratorCmd>,
    targets: DashMap<Uuid, ArmedTarget>,   // hot in-memory state
}

enum OrchestratorCmd {
    Arm { target: MintTarget, resp: oneshot::Sender<Result<()>> },
    Disarm { id: Uuid, resp: oneshot::Sender<Result<()>> },
    ManualTrigger { id: Uuid },
    UpdateGasPolicy { id: Uuid, policy: GasPolicy },
    Shutdown,
}

impl Orchestrator {
    async fn run(mut self) {
        let mut blocks = self.mempool.subscribe_blocks();
        let mut pending = self.mempool.subscribe_pending();

        loop {
            tokio::select! {
                Some(cmd) = self.cmd_rx.recv() => self.handle_cmd(cmd).await,
                Ok(block) = blocks.recv() => self.on_block(block).await,
                Ok(tx) = pending.recv() => self.on_pending_tx(tx).await,
                else => break,
            }
        }
    }

    async fn on_block(&mut self, block: BlockEvent) {
        // Check sale state for any TriggerSpec::SaleStateFlag targets
        // Check timestamp/block-number triggers
        // Update gas estimates
        // Maybe re-sign pending pre-signed txs with new gas
    }

    async fn on_pending_tx(&mut self, tx: PendingTxEvent) {
        // Match against TriggerSpec::PendingTxPattern
        // Match against TriggerSpec::ContractDeployed (factory pattern)
        // If match: transition to Triggered → SUBMIT immediately
    }
}
```

### Pre-Signing Strategy

When a target moves to `ARMED`, pre-sign N transactions per wallet with current gas guess. Store as `(wallet_id, nonce, signed_bytes, gas_used)` in Redis. On block, re-evaluate and re-sign if gas estimate moved >X%. On trigger, submit immediately without re-signing if drift is acceptable; otherwise patch + re-sign in <2ms.

## Concurrency Model

- Single Tokio runtime, multi-threaded.
- Worker threads = physical cores (8 typical).
- One **dedicated** OS thread for hot-path tx submission (avoids work-stealing latency spikes). Use `tokio::runtime::Builder::new_current_thread().build()` on a `std::thread::spawn`.
- All RPC clients use connection pooling (reqwest default + ws keep-alive).
- Avoid `Mutex` in hot path; prefer `DashMap`, `arc-swap`, or per-task ownership.

## Testing Approach

- **Unit tests**: per-crate, use `mockito` for HTTP mocks and `alloy::providers::mock` for RPC.
- **Integration tests** (`tests/`): full-stack against Anvil (local fork).
- **E2E** (`tests/e2e_holesky.rs`): real network, gated by `--features e2e`. Runs a real mint flow end-to-end.
- **Property tests** (`proptest`): nonce manager, gas oracle math.
- **Benchmark** (`criterion`): hot path TX construction must stay under 1ms p99.

## Logging / Tracing Conventions

- Use `tracing::instrument` on every async fn that crosses a service boundary.
- Always include `target_id`, `wallet_id`, `chain_id` as fields when applicable.
- Use spans named `tx.submit`, `detection.parse`, `gas.recompute` for OTel histograms.
- `RUST_LOG=info,tx_pipeline=trace` for hot-path debugging.

## Dependencies on Other Files

- RPC abstraction → `06-RPC-INFRASTRUCTURE.md`
- Detection pipeline → `04-MINT-DETECTION.md`
- Gas oracle → `05-GAS-STRATEGY.md`
- TX pipeline → `07-TRANSACTION-PIPELINE.md`
- Mempool → `08-MEMPOOL-MONITOR.md`
- Wallet → `09-WALLET-MANAGEMENT.md`
- API → `10-API-LAYER.md`
- Storage → `12-DATA-LAYER.md`
