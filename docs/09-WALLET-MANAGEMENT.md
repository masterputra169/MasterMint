# 09 — Wallet Management

Lives in `crates/wallet`. Owns private keys, nonces, balances. Critical security boundary.

## Goals

1. Hold N wallets securely. Sign on demand. Never leak keys.
2. Track nonce per wallet, never let pre-signed txs collide.
3. Provide fast signer access in hot path.
4. Support sequential rotation across wallets for parallel mints.

## Wallet Identity

```rust
pub struct Wallet {
    pub id: Uuid,
    pub label: String,
    pub address: Address,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub status: WalletStatus,
    pub max_concurrent_inflight: u32,    // safety limit
}

pub enum WalletStatus {
    Active,
    Disabled,         // operator-paused
    Quarantined,      // bot detected issues (stuck nonce, low balance)
}
```

## Storage At Rest

Recommended: **encrypted JSON keystore (Web3 Secret Storage v3)**, password-protected.

Layout:
```
$WALLET_KEYSTORE_DIR/
├── meta.json                           # public metadata, no secrets
└── 0x<address>.keystore.json          # encrypted with KDF (scrypt)
```

`meta.json`:
```json
{
  "version": 1,
  "wallets": [
    {
      "id": "uuid",
      "address": "0x...",
      "label": "minter-1",
      "created_at": "...",
      "max_concurrent_inflight": 2
    }
  ]
}
```

Keystore decryption happens at startup; password supplied via:
- Interactive prompt (preferred for personal use)
- `WALLET_KEYSTORE_PASSWORD` env var (for headless)
- OS keyring (`secret-service` / `keychain` / `wincred`)

After decryption, the raw secret is held in `secrecy::SecretBox<[u8; 32]>` — zeroized on drop.

```rust
pub struct WalletKey {
    secret: SecretBox<[u8; 32]>,
    address: Address,
}
```

## Nonce Manager

Each wallet has independent nonce. Track:

```rust
pub struct NonceTracker {
    next: AtomicU64,         // next nonce to use
    confirmed: AtomicU64,    // last confirmed nonce on-chain
    inflight: DashMap<u64, InflightInfo>,  // {nonce -> info}
}

impl NonceTracker {
    pub fn allocate(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst)
    }

    pub async fn resync(&self, wallet: Address, rpc: &RpcManager) -> Result<()> {
        let on_chain = rpc.get_transaction_count(wallet, BlockId::latest()).await?;
        // Reset if on-chain is ahead (rare; tx came from outside the bot)
        let next = self.next.load(Ordering::SeqCst);
        if on_chain > next {
            self.next.store(on_chain, Ordering::SeqCst);
        }
        self.confirmed.store(on_chain.saturating_sub(1), Ordering::SeqCst);
        Ok(())
    }
}
```

### Edge Cases

- **External tx** (operator sent tx from a wallet outside the bot): on-chain nonce > tracker. Call `resync` on every block; bump tracker.
- **Stuck tx** (mempool rejected our high nonce because of gap): detect via `nonce too high` error → resync.
- **Concurrent allocation**: `AtomicU64::fetch_add` is the only safe path; never read-modify-write outside.

## Multi-Wallet Strategy

For an armed target requesting K parallel attempts:
1. Filter wallets: `Active`, balance ≥ required, inflight < `max_concurrent_inflight`.
2. Sort by address (deterministic) → prevents allocation race during pre-sign.
3. Allocate one nonce per chosen wallet.
4. Build pre-signed batch.

```rust
pub fn select_wallets(&self, target: &MintTarget, k: usize) -> Vec<&Wallet> {
    self.wallets.iter()
        .filter(|w| w.status == WalletStatus::Active)
        .filter(|w| self.balance(w.id) >= target.required_eth())
        .filter(|w| self.inflight_count(w.id) < w.max_concurrent_inflight as usize)
        .take(k)
        .collect()
}
```

## Hot-Path Signer Access

Don't decrypt per call. Hold `Arc<PrivateKeySigner>` per wallet in memory after startup.

```rust
pub struct WalletManager {
    wallets: HashMap<Uuid, Arc<RuntimeWallet>>,
}

pub struct RuntimeWallet {
    pub wallet: Wallet,
    pub signer: PrivateKeySigner,        // alloy local signer
    pub nonce: NonceTracker,
}

impl WalletManager {
    pub fn signer(&self, id: Uuid) -> Option<&PrivateKeySigner> {
        self.wallets.get(&id).map(|w| &w.signer)
    }
}
```

`PrivateKeySigner` clones cheaply. Pass references, not owned values.

## Balance Tracking

Cache per-wallet balance, refresh on every block (cheap with multicall):

```rust
pub struct BalanceCache {
    inner: DashMap<Uuid, U256>,
}

impl BalanceCache {
    pub async fn refresh_all(&self, wallets: &[&Wallet], rpc: &RpcManager) -> Result<()> {
        let calls: Vec<_> = wallets.iter()
            .map(|w| Multicall3::balance_call(w.address))
            .collect();
        let results = rpc.multicall(calls).await?;
        for (w, b) in wallets.iter().zip(results) {
            self.inner.insert(w.id, b);
        }
        Ok(())
    }
}
```

## Funding & Reconciliation

Operator funds wallets manually. Bot:
- Detects new deposit (incoming tx in mempool monitor) → updates balance immediately.
- Periodic reconciliation: every 5 minutes, query on-chain balance + nonce, compare to cache. Drift logs warning.

## Security Posture

- **No SaaS key storage.** Always local-only. No "import from MetaMask" via mnemonic over network.
- **No per-call decryption** (key in memory after startup; encrypted at rest).
- **Zeroize** on drop using `secrecy` crate. Don't `Debug`-log secrets.
- **OS-level**: run bot as dedicated user with restricted file perms (`chmod 600` keystore).
- **Hardware wallets** (future): not v1; latency too high for hot path. Use software wallets exclusively.
- **Rotation policy**: rotate wallets every 100 mints or on suspicion of compromise.

## Add / Remove Wallets

API endpoints (see `10-API-LAYER.md`):
- `POST /wallets/import` — accepts encrypted keystore JSON or raw private key (encrypted in transit; localhost-only).
- `POST /wallets/generate` — generate new in-process, return mnemonic for backup.
- `DELETE /wallets/{id}` — quarantine first, then archive (never delete keystore file; rename to `.archived`).

## CLI for Headless Setup

```bash
mintbot-cli wallet import --keystore ./minter1.json --label minter-1
mintbot-cli wallet generate --label minter-2 --save-mnemonic ./mnemonic.txt
mintbot-cli wallet list
mintbot-cli wallet export --id <uuid> --to keystore.json
mintbot-cli wallet rotate --id <uuid>           # generate new, fund old → new, archive old
```

## Inflight Limit

`max_concurrent_inflight` (per wallet) prevents nonce gap explosions. Default = 2: at most 2 unconfirmed txs at a time. Higher = more chances per gas war but higher risk of nonce mess on partial failure.

## Failure Modes

| Failure | Detection | Response |
|---|---|---|
| Wrong password at startup | Decrypt fails | Refuse to start |
| Wallet drained mid-flight | Balance < cost | Cancel inflight, quarantine |
| Stuck nonce | 6+ blocks no inclusion | Auto-RBF; fail → manual unstick |
| External tx detected | On-chain nonce > tracker | Resync, log warning |
| Keystore file corrupted | Parse error | Mark wallet `Quarantined`, alert |

## Metrics

```
wallet_balance_wei{wallet_id}
wallet_nonce_confirmed{wallet_id}
wallet_nonce_inflight_count{wallet_id}
wallet_signs_total{wallet_id}
wallet_inflight_block_age{wallet_id, nonce}
```

## Testing

- Unit: nonce allocator under `proptest` concurrency.
- Integration: keystore import / export / decrypt roundtrip.
- Negative: corrupted keystore, wrong password, full-nonce-state recovery from disk.
