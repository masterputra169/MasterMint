# 07 — Transaction Pipeline

The hot path. Lives in `crates/tx-pipeline`. Every microsecond here matters.

## Goal

Given an armed `MintTarget`, build → sign → broadcast transactions to all configured channels with minimal latency at trigger time.

## Phases

```
ARM TIME (cold path, ~tens of ms allowed)
  └── Build TX templates per wallet
      ├── Encode calldata (alloy_sol_types)
      ├── Estimate gas (or use override)
      ├── Pre-compute access list (optional)
      └── Pre-sign with current best gas
                │
                ▼
          Cached PreSignedTx
          stored in Redis & in-memory


TRIGGER TIME (hot path, must be <15ms total)
  └── Patch gas in pre-signed tx
      └── Re-sign (secp256k1 sign of new payload)
          └── Spawn N broadcasts in parallel
              ├── Public mempool (k=2 providers)
              ├── Flashbots bundle (multi-builder)
              └── bloXroute (if configured)
```

## Pre-Signed TX Cache

```rust
pub struct PreSignedTx {
    pub wallet_id: Uuid,
    pub nonce: u64,
    pub raw_tx: Bytes,
    pub gas_used: GasParams,
    pub tx_hash: B256,
    pub built_at: chrono::DateTime<chrono::Utc>,
}

pub struct PreSignBatch {
    pub target_id: Uuid,
    pub txs: Vec<PreSignedTx>,
    pub gas_baseline: GasParams,
    pub stale: AtomicBool,
}
```

Built when target → ARMED. Refreshed on:
- New block (if gas drift > 10%)
- Operator gas policy change
- Wallet nonce change (incoming tx detected)

## TX Construction with `alloy`

```rust
use alloy::sol_types::SolCall;
use alloy::primitives::*;

sol! {
    function mint(uint256 quantity) external payable;
    function publicMint(uint256 quantity, bytes32[] calldata proof) external payable;
}

pub fn build_calldata(config: &MintConfig, args: &MintArgs) -> Bytes {
    match &config.args_template {
        ArgsTemplate::QuantityOnly => {
            let call = mintCall { quantity: U256::from(args.quantity) };
            call.abi_encode().into()
        }
        ArgsTemplate::QuantityAndProof { proof } => {
            let call = publicMintCall {
                quantity: U256::from(args.quantity),
                proof: proof.iter().map(|h| FixedBytes::from(*h)).collect(),
            };
            call.abi_encode().into()
        }
        ArgsTemplate::Raw(bytes) => bytes.clone(),
    }
}

pub fn build_tx_request(
    config: &MintConfig,
    args: &MintArgs,
    wallet: &WalletContext,
    gas: &GasParams,
) -> TxEip1559 {
    TxEip1559 {
        chain_id: config.chain_id,
        nonce: wallet.next_nonce,
        gas_limit: gas.gas_limit,
        max_fee_per_gas: gas.max_fee_per_gas.to::<u128>(),
        max_priority_fee_per_gas: gas.max_priority_fee_per_gas.to::<u128>(),
        to: alloy::primitives::TxKind::Call(config.contract),
        value: config.price_wei * U256::from(args.quantity),
        access_list: AccessList::default(),
        input: build_calldata(config, args),
    }
}
```

## Signing

Use a fast secp256k1 implementation. `alloy::signers::local::PrivateKeySigner` is fine; for absolute speed, drop to `k256` directly with no ABI overhead.

```rust
pub fn sign_tx(tx: &TxEip1559, signer: &PrivateKeySigner) -> Result<Bytes> {
    let signed = tx.clone().sign(signer)?;
    let mut out = Vec::with_capacity(200);
    signed.encode_2718(&mut out);
    Ok(Bytes::from(out))
}
```

Benchmark target: <500µs per sign on a modern CPU.

## Hot-Path Submission

```rust
pub struct TxPipeline {
    rpc: RpcManager,
    wallets: WalletManager,
    gas: GasOracleHandle,
    flashbots: FlashbotsClient,
    bloxroute: Option<BloxRouteClient>,
}

impl TxPipeline {
    /// Returns when first broadcast confirms accepted (not block-confirmed).
    /// Block confirmation is observed via mempool monitor.
    pub async fn fire(&self, target: &MintTarget, presigned: &PreSignBatch) -> Vec<FireResult> {
        let mut tasks = JoinSet::new();

        for ptx in &presigned.txs {
            // Patch gas if drift since pre-sign
            let final_tx = if self.gas_drift(&ptx.gas_used) {
                self.repatch_and_sign(target, ptx).await?
            } else {
                ptx.raw_tx.clone()
            };

            // Public mempool — multiple providers, fire-and-forget
            for p in self.rpc.broadcast_providers() {
                let p = p.clone();
                let raw = final_tx.clone();
                tasks.spawn(async move {
                    let r = p.send_raw_tx(&raw).await;
                    FireResult::Public { provider: p.endpoint_id().into(), result: r }
                });
            }

            // Flashbots bundle (single tx but bundle anyway)
            let raw = final_tx.clone();
            let target_block = self.next_block();
            let fb = self.flashbots.clone();
            tasks.spawn(async move {
                let bundle = Bundle {
                    txs: vec![raw],
                    block_number: target_block,
                    ..Default::default()
                };
                let r = fb.submit_bundle(bundle).await;
                FireResult::Flashbots(r)
            });

            // bloXroute
            if let Some(bx) = &self.bloxroute {
                let bx = bx.clone();
                let raw = final_tx.clone();
                tasks.spawn(async move {
                    let r = bx.submit_stealth(raw).await;
                    FireResult::BloxRoute(r)
                });
            }
        }

        // Collect with a tight deadline
        let mut out = Vec::new();
        let deadline = tokio::time::sleep(Duration::from_millis(50));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                Some(r) = tasks.join_next() => out.push(r.unwrap()),
                _ = &mut deadline => break,
            }
        }
        out
    }
}
```

### Critical Speed Practices

- **Pre-allocate** the `Vec<u8>` for raw tx encoding.
- **Avoid** tracing spans inside the inner submission loop (use a single span at function entry; record fields).
- Use **`Arc<Bytes>`** to pass raw tx between tasks (zero-copy).
- Submit to all channels **simultaneously**, do not await one before starting next.
- Run hot-path tasks on a dedicated runtime/thread (see `03-CORE-ENGINE.md`).

## Replacement-By-Fee (RBF) for Stuck TXs

If a tx is in mempool >2 blocks without inclusion:
1. Compute new gas (>=12.5% bump on `maxFeePerGas` AND `maxPriorityFeePerGas` per EIP-1559 rules).
2. Re-sign with same nonce.
3. Broadcast. New tx replaces old.

Implement as a background task per submitting wallet.

## Cancellation

If we abandon a target post-firing (e.g., operator stops, or one wallet succeeded so others should cancel):
- For Flashbots bundles: send `eth_cancelBundle` with `replacement_uuid`.
- For public mempool: send replacement tx (same nonce, gas bump, value=0, to=self) — voids the original.

## Multi-Wallet Coordination

Each wallet has its own nonce stream. Pre-signing builds:
```
wallet_A: nonce=N, gas=aggressive
wallet_B: nonce=M, gas=market
wallet_C: nonce=K, gas=cheap
```

If wallet_A succeeds first, **cancel wallet_B and wallet_C** to save gas.

If wallet_A fails (e.g., revert: "max per wallet exceeded"), still submit B and C — they're independent wallets.

Use a `JoinSet` per target to track sibling tasks; cancel siblings when one wins.

## Confirmation Tracking

Submission is fire-and-forget. **Inclusion** is observed by the mempool monitor (`08-MEMPOOL-MONITOR.md`).

Tx hash registry:
```rust
pub struct InflightRegistry {
    inflight: DashMap<B256, InflightTx>,
}

pub struct InflightTx {
    pub target_id: Uuid,
    pub wallet_id: Uuid,
    pub nonce: u64,
    pub submitted_at: Instant,
    pub channels: Vec<String>,
}
```

When mempool monitor sees one of these hashes in a block: emit `tx.confirmed` event, update target → CONFIRMED, cancel siblings.

If 6 blocks pass without inclusion: emit `tx.dropped`, run RBF or fail.

## Error Classification

```rust
pub enum TxFailure {
    AlreadyKnown,                     // duplicate; ignore
    NonceTooLow,                      // wallet manager out of sync; resync
    NonceTooHigh,                     // gap; queue
    UnderpricedReplacement,            // RBF needs higher bump
    InsufficientFunds,                 // operator alert
    Reverted { reason: Option<String> }, // execution-time fail
    Other(String),
}

pub fn classify(err: &str) -> TxFailure {
    if err.contains("already known") { return TxFailure::AlreadyKnown; }
    if err.contains("nonce too low") { return TxFailure::NonceTooLow; }
    if err.contains("nonce too high") { return TxFailure::NonceTooHigh; }
    if err.contains("replacement transaction underpriced") {
        return TxFailure::UnderpricedReplacement;
    }
    if err.contains("insufficient funds") { return TxFailure::InsufficientFunds; }
    if err.contains("execution reverted") {
        let reason = extract_revert_reason(err);
        return TxFailure::Reverted { reason };
    }
    TxFailure::Other(err.to_string())
}
```

Each class has a different recovery path. Wire into orchestrator state machine.

## Metrics

```
tx_build_duration_us{stage}            // build, sign, encode
tx_submit_duration_us{channel}
tx_inflight_count
tx_outcome_total{outcome}              // confirmed | reverted | dropped | replaced
gas_paid_wei_total{wallet}
```

## Testing

- Bench (criterion):
  - `bench_calldata_encode` — must be <50µs.
  - `bench_sign_tx` — must be <500µs.
  - `bench_full_hot_path` — build → sign → mock submit, target <2ms.
- Integration with Anvil: full lifecycle including RBF.
- Chaos: randomly drop one provider mid-fire; ensure other channels still complete.

## Risk: Stuck Wallet

If a wallet has a stuck tx blocking its nonce stream, the entire wallet is unusable until cleared. Mitigations:
- Detect stuck nonce on every block.
- Automatic RBF kicks in after 2-block timeout.
- "Kill nonce" feature: send a self-transfer with high gas to clear the stuck position.
- Always have ≥3 wallets so one stuck wallet doesn't block the whole operation.

## Out of Scope (v1)

- L1→L2 cross-chain mints.
- Atomic multi-tx bundles (e.g., approve + mint).
- MEV-Share backrun integration (revenue, not survival).
