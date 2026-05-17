# 08 — Mempool Monitor

Watches the network and turns events into trigger signals. Lives in `crates/mempool`.

## Responsibilities

1. Subscribe to `newHeads` + `newPendingTransactions` from the local Erigon node (with hosted fallback).
2. Watch armed contract storage slots for state changes (sale flags).
3. Detect contract deployment patterns (factory mints).
4. Match pending txs against patterns of interest.
5. Track inflight tx hashes to detect block inclusion.
6. Broadcast all events on internal channels.

## Subscriptions

```rust
pub struct MempoolMonitor {
    rpc: RpcManager,
    blocks_tx: broadcast::Sender<BlockEvent>,
    pending_tx_tx: broadcast::Sender<PendingTxEvent>,
    storage_watch: Arc<StorageWatcher>,
    inflight: Arc<InflightRegistry>,
}

pub struct BlockEvent {
    pub number: u64,
    pub hash: B256,
    pub timestamp: u64,
    pub gas_used: u64,
    pub gas_limit: u64,
    pub base_fee_per_gas: U256,
    pub txs_count: u32,
    pub our_inclusions: Vec<B256>,    // any of our inflight txs in this block
}

pub struct PendingTxEvent {
    pub hash: B256,
    pub from: Address,
    pub to: Option<Address>,
    pub value: U256,
    pub gas_price: Option<U256>,       // legacy
    pub max_fee_per_gas: Option<U256>,
    pub max_priority_fee_per_gas: Option<U256>,
    pub input: Bytes,                   // calldata; first 4 bytes = selector
    pub nonce: u64,
    pub seen_at: Instant,
}
```

## Block Stream

```rust
async fn run_block_stream(self: Arc<Self>) {
    let mut stream = self.rpc.subscribe_blocks().await.unwrap();
    while let Ok(b) = stream.recv().await {
        // Hydrate full block (body) if needed
        let block = self.rpc.get_block(b.hash).await.ok();

        // Check for our inflight inclusions
        let our_inclusions = if let Some(blk) = &block {
            blk.tx_hashes()
                .filter(|h| self.inflight.contains(h))
                .copied()
                .collect()
        } else { vec![] };

        let _ = self.blocks_tx.send(BlockEvent { /* ... */ });

        // Trigger storage-flag checks for armed targets
        self.storage_watch.poll(b.number).await;
    }
}
```

## Pending TX Stream

Erigon's `newPendingTransactions` can be subscribed in two flavors:
1. **Hash-only** (default) — receive only tx hashes; you must `eth_getTransactionByHash` to get the body.
2. **Full body** (extension supported by Geth/Erigon: `newPendingTransactions, true`).

Use full body when local node supports it; saves a round-trip per pending tx.

```rust
async fn run_pending_stream(self: Arc<Self>) {
    let mut stream = self.rpc.subscribe_pending_full().await.unwrap();
    while let Ok(tx) = stream.recv().await {
        let event = PendingTxEvent::from(tx);

        // Fan out
        let _ = self.pending_tx_tx.send(event.clone());

        // Match patterns of interest (armed targets watching specific selectors)
        self.match_patterns(&event).await;
    }
}
```

## Pattern Matching for Triggers

When orchestrator arms a target with `TriggerSpec::PendingTxPattern { to, selector }`, the mempool monitor stores a watch:

```rust
pub struct PatternWatch {
    pub target_id: Uuid,
    pub to: Address,
    pub selector: [u8; 4],
}

pub struct PatternWatchSet {
    by_to: DashMap<Address, Vec<PatternWatch>>,
}

impl PatternWatchSet {
    pub fn matches(&self, tx: &PendingTxEvent) -> Vec<Uuid> {
        let Some(to) = tx.to else { return vec![]; };
        let Some(selector) = tx.input.0.get(..4) else { return vec![]; };
        let selector: [u8; 4] = selector.try_into().unwrap();
        self.by_to.get(&to)
            .map(|watches| {
                watches.iter()
                    .filter(|w| w.selector == selector)
                    .map(|w| w.target_id)
                    .collect()
            })
            .unwrap_or_default()
    }
}
```

Match → emit `TargetTrigger { target_id, source: PendingTx(hash) }` to orchestrator. Orchestrator transitions to `Triggered` and calls `tx-pipeline.fire()`.

## Storage Slot Watcher

For `TriggerSpec::SaleStateFlag { storage_slot, expected }`:

On every block:
```rust
async fn check_storage(&self, target: &ArmedTarget) -> bool {
    let slot = target.trigger.storage_slot;
    let value = self.rpc.get_storage_at(target.contract, slot, BlockId::latest()).await.ok();
    value == Some(target.trigger.expected)
}
```

Cache the latest storage value per (contract, slot) to detect transitions, not just current value. Trigger fires on the **transition**.

### Optimization for Many Watches

Group by contract: one `eth_call` to a multicall contract per block fetches all watched slots at once. Use [Multicall3](https://www.multicall3.com/) (`0xcA11bde05977b3631167028862bE2a173976CA11` on most chains). Saves K round-trips for K watches.

## Contract Deployment Detection

For `TriggerSpec::ContractDeployed { factory, init_code_hash }`:

A contract is deployed when:
- `tx.to == factory` AND `tx.input` matches deployment pattern, OR
- `tx.to == None` (CREATE) AND `tx.from == factory_owner`.

For CREATE2 (predictable addresses):
- Compute predicted address from `keccak256(0xff || factory || salt || init_code_hash)`.
- Watch for a tx that triggers this CREATE2 (factory call with matching salt).
- Compare predicted address to known target.

For first-block-after-deployment minting:
- Watch the deployment, then auto-arm a downstream target with `TriggerSpec::Immediate`.

## Inflight TX Tracking

`InflightRegistry` is shared with `tx-pipeline`. Mempool monitor:
- Sees inclusion → emit `tx.confirmed`, remove from inflight.
- Sees a tx with same nonce from same wallet but different hash → emit `tx.replaced`.
- 6 blocks since submission, no inclusion → emit `tx.dropped`.

```rust
pub struct InflightRegistry {
    by_hash: DashMap<B256, InflightTx>,
    by_wallet_nonce: DashMap<(Uuid, u64), B256>,
}

impl InflightRegistry {
    pub fn add(&self, tx: InflightTx) {
        self.by_wallet_nonce.insert((tx.wallet_id, tx.nonce), tx.tx_hash);
        self.by_hash.insert(tx.tx_hash, tx);
    }

    pub fn observe_block(&self, block: &Block, out: &broadcast::Sender<TxEvent>) {
        for h in block.tx_hashes() {
            if let Some((_, tx)) = self.by_hash.remove(&h) {
                let _ = out.send(TxEvent::Confirmed { tx, block: block.number });
            }
        }
    }
}
```

## Backpressure & Flow Control

Pending tx volume on Ethereum mainnet during gas wars: 50–500 tx/s. Each subscriber should `try_recv` with broadcast lag tolerance. Slow subscribers drop messages (acceptable for monitoring; not for hot triggers — those use a dedicated MPSC).

```rust
// Hot trigger channel: bounded, dedicated, no lag tolerance
let (trigger_tx, trigger_rx) = mpsc::channel::<TargetTrigger>(64);
```

Mempool monitor pushes high-priority trigger events directly into orchestrator's MPSC, bypassing broadcast.

## Filtering Noise

Default filters applied before broadcast:
- Drop txs with `to=None` unless we're watching deployments (most are unrelated).
- Drop low-value spam (`value=0` AND `input.len()=0`).
- Optionally drop `to == known DEX router` etc., to focus on contract calls.

Make filters configurable; default tight to save CPU.

## Metrics

```
mempool_pending_received_total
mempool_blocks_received_total
mempool_subscription_disconnects_total{provider}
mempool_inflight_size
mempool_pattern_match_total{target_id}
mempool_storage_check_duration_us
```

## Testing

- Mock subscription stream with a vector of pre-made tx events; assert pattern matches.
- Run against Anvil with scripted txs.
- Property test: storage watcher transition detection (only fires on change, not on stable state).

## Operational Tips

- During quiet hours, pending tx rate is ~10/s. Don't spin a thread for every event.
- During hyped mints, rate spikes to >500/s. Test with synthetic load before launch.
- Erigon's `txpool` API has additional methods (`txpool_content`) — useful for cold inspection but too slow for hot path.
