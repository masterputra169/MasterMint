# 05 — Gas Strategy

The Gas Oracle. Decides `maxFeePerGas` and `maxPriorityFeePerGas` per submission. Lives in `crates/gas-oracle`.

## Goal

For an armed mint target, produce an EIP-1559 fee pair that:
1. Is competitive enough to win a gas war.
2. Doesn't overspend by 10x in panic.
3. Updates fast enough to reflect last-block conditions.
4. Respects operator-defined caps (kill-switch).

## Inputs

- `eth_feeHistory` — past base fees and reward percentiles per block.
- `eth_blockNumber` + block events (subscribe).
- Live mempool snapshots (for competitor pressure).
- Operator's `GasPolicy` (mode, percentile, caps).

## Core Model

EIP-1559 effective fee per gas = `min(baseFee + maxPriorityFee, maxFee)`.

To **win** a block:
- Your effective fee ≥ effective fee of the marginal-included tx in that block.
- Builders order by effective priority fee (`min(maxPriorityFee, maxFee - baseFee)`).
- So bidding strategy = beat the priority-fee distribution of currently-included txs targeting the same contract or general competition.

### Approach

Maintain a **rolling window** of the last `N` blocks (default `N=10`). For each block, store:
- `base_fee` (already paid)
- `priority_fee_percentiles[10, 25, 50, 75, 90, 95, 99]` (from `eth_feeHistory`)
- `next_base_fee_estimate` (computed from current base + parent change)

On each new block:
1. Update window (append, drop oldest).
2. Recompute aggregates:
   - `p_target = window.percentile(operator.priority_fee_percentile)` over priority fees.
   - `next_base = predict_base_fee(latest_block)` — use Eq. EIP-1559 (max ±12.5% change).
3. Apply mode multiplier:
   - `Conservative`: `priority = p_target * 1.05`
   - `Aggressive`: `priority = p_target * 1.5`
   - `Auto`: based on competitor pressure (see below)
4. Compute `max_fee = next_base * 2 + priority` (covers next 6 blocks of base fee growth).
5. Cap with operator's `max_fee_gwei` and `max_priority_fee_gwei`. Refuse to submit if cap < computed needed fee (signal to operator).

```rust
pub struct GasParams {
    pub max_fee_per_gas: U256,
    pub max_priority_fee_per_gas: U256,
    pub gas_limit: u64,
    pub base_fee_at_compute: U256,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    pub source_block: u64,
}

pub trait GasOracle: Send + Sync {
    fn current(&self) -> GasParams;
    fn for_policy(&self, policy: &GasPolicy) -> GasParams;
    fn subscribe(&self) -> broadcast::Receiver<GasUpdate>;
}
```

## Auto Mode (competitor-aware)

Auto mode reads mempool pressure for the target contract:

1. Subscribe to pending txs with `to == target_contract`.
2. Group by `effective_priority_fee = min(maxPriority, maxFee - baseFee)`.
3. Take p95 of competing txs in last 5 seconds.
4. Bid p95 + tiebreak (small constant, e.g., +1 gwei) and stop. **Don't escalate**: if the cap is already breached, fall back to a 2nd-place bid via a different wallet (one wallet pays peak, one wallet plays safe).

### Stagger Bidding (multi-wallet)

If operator has K wallets:
- Wallet 1: aggressive bid (p99 of competition + 2 gwei)
- Wallet 2: market bid (p95 + 1)
- Wallet 3: cheap bid (p75)
- Wallets 4..K: spread further

Submit all simultaneously. Best-case: cheap bids win when competition is low. Worst-case: aggressive bids win during gas spike. Cost-optimized for variable pressure.

## EIP-1559 Base Fee Prediction

```rust
// EIP-1559: parent block's base fee adjusts ±12.5% based on gas usage vs target.
// next_base = parent_base * (1 + ((parent_gas_used - parent_gas_target) / parent_gas_target) / 8)
// clamped to ±12.5%.
pub fn predict_next_base_fee(parent: &Block) -> U256 {
    let target = parent.gas_limit / 2;     // EIP-1559 elasticity 2
    let used = parent.gas_used;
    if used == target { return parent.base_fee_per_gas.unwrap(); }
    let parent_base = parent.base_fee_per_gas.unwrap();
    if used > target {
        let delta = parent_base
            * U256::from(used - target)
            / U256::from(target)
            / U256::from(8);
        parent_base + delta
    } else {
        let delta = parent_base
            * U256::from(target - used)
            / U256::from(target)
            / U256::from(8);
        parent_base.saturating_sub(delta)
    }
}
```

## Implementation Sketch

```rust
pub struct GasOracleService {
    rpc: RpcManager,
    window: parking_lot::RwLock<FeeWindow>,
    update_tx: broadcast::Sender<GasUpdate>,
    competitor: parking_lot::RwLock<CompetitorTracker>,
}

impl GasOracleService {
    pub async fn run(self: Arc<Self>) {
        let mut blocks = self.rpc.subscribe_blocks().await.unwrap();
        let mut pending = self.rpc.subscribe_pending().await.unwrap();
        loop {
            tokio::select! {
                Ok(block) = blocks.recv() => self.on_block(block).await,
                Ok(tx) = pending.recv() => self.on_pending(tx).await,
            }
        }
    }

    async fn on_block(&self, block: Block) {
        let history = self.rpc.fee_history(10, block.number, &[10, 25, 50, 75, 90, 95, 99]).await
            .unwrap_or_default();
        self.window.write().update(history, &block);
        let _ = self.update_tx.send(GasUpdate { block: block.number });
    }

    async fn on_pending(&self, tx: PendingTx) {
        self.competitor.write().observe(&tx);
    }
}
```

## Window Implementation

```rust
struct FeeWindow {
    blocks: VecDeque<BlockFee>,
    capacity: usize,
}

struct BlockFee {
    number: u64,
    base_fee: U256,
    gas_used_ratio: f64,
    rewards: [U256; 7], // p10..p99
}

impl FeeWindow {
    fn percentile(&self, idx: usize) -> U256 {
        // average of last N blocks at given percentile slot
        if self.blocks.is_empty() { return U256::ZERO; }
        let sum: U256 = self.blocks.iter().map(|b| b.rewards[idx]).sum();
        sum / U256::from(self.blocks.len())
    }
}
```

## Failure & Edge Cases

- **No fee history** (chain stalled): use static fallback gwei ladder.
- **Operator cap < required**: emit warning, mark target `BLOCKED_BY_CAP`. Don't submit.
- **Base fee dropped 50%+** (rare): conservative mode reduces; aggressive holds previous high (avoid being reorged out).
- **First post-EIP-1559 block** (testnet activation): not relevant on mainnet; covered by `feeHistory` always returning current schema.

## Operator UI Inputs

The frontend exposes:
- Mode dropdown: Conservative | Auto | Aggressive | Custom
- Percentile slider (only for Custom)
- Hard caps (gwei): max fee, max priority fee
- Gas limit: numeric (default = 21k for ETH transfers; override per contract — typical ERC721 mint ~150k–250k)
- Live preview: shows current computed fee, recomputes every block

## Testing

- Unit: feed synthetic `feeHistory` JSON, assert percentile math.
- Property test: `next_base_fee` always within ±12.5% of parent.
- Integration: against Anvil with mock txs at known fee levels.
- Backtest: historical block data, replay decisions, measure inclusion rate.

## Persistent Storage

- Redis: `gas:current` → latest computed for default policy, TTL 30s.
- Redis: `gas:history:{block}` → snapshot per block, TTL 1h.
- Postgres: `gas_decisions` table for post-mortem (target_id, block, computed, actual_paid).
