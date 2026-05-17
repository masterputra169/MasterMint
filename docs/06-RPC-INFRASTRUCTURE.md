# 06 — RPC Infrastructure

The RPC layer abstracts where data comes from and where transactions go. Lives in `crates/rpc`.

## Goal

Provide a unified `Provider`-like interface that:
- Concurrently uses multiple RPC backends (local Erigon, Alchemy, QuickNode, Flashbots, bloXroute).
- Subscribes to mempool + new heads with low latency.
- Falls over automatically on per-endpoint errors.
- Submits transactions to multiple channels in parallel.

## Provider Hierarchy

```
RpcManager
├── ReadProviders       (for queries: feeHistory, getCode, eth_call)
│    ├── ErigonLocal    (preferred; lowest latency)
│    ├── AlchemyHttp
│    └── QuickNodeHttp
│
├── SubscribeProviders  (for streams: newHeads, newPendingTransactions)
│    ├── ErigonWs       (preferred)
│    ├── AlchemyWs
│    └── QuickNodeWs
│
├── BroadcastProviders  (for sending raw txs to public mempool)
│    ├── AlchemyHttp
│    ├── QuickNodeHttp
│    ├── ErigonLocal
│    └── PublicRelays (e.g., 1rpc, ankr)
│
└── PrivateProviders    (private order flow)
     ├── FlashbotsRelay
     ├── MevShareRelay
     └── BloxRouteRelay
```

## Self-Hosted Erigon

### Why
- Local mempool subscription beats hosted by 50–100ms.
- Unmetered queries.
- Required for any serious gas war presence.

### Hardware
- 2 TB NVMe minimum (Erigon archive ≈ 2 TB; pruned ≈ 1.5 TB and dropping over time)
- 32 GB RAM (16 GB workable, 32 GB comfortable)
- Modern CPU (Ryzen 7 / EPYC; AMD has better $/perf for this)
- 1 Gbps symmetric

### Recommended Hosts (cost / latency / reliability)
- **Hetzner AX52** (Frankfurt) — best $/perf, ~30ms to Flashbots relay
- **OVH** (Strasbourg / Frankfurt) — comparable
- **Latitude.sh** (Ashburn VA) — closer to many US builders
- **Avoid** typical cloud (AWS/GCP) for cost; OK for testing

### Setup (`ops/erigon/docker-compose.yml`)

```yaml
version: "3.8"
services:
  erigon:
    image: erigontech/erigon:v3.0.0    # pin to latest stable on launch
    container_name: erigon
    restart: unless-stopped
    network_mode: host                  # share host net for low latency
    volumes:
      - /data/erigon:/data
      - ./jwt.hex:/etc/jwt.hex:ro
    command:
      - --datadir=/data
      - --chain=mainnet
      - --http
      - --http.addr=127.0.0.1
      - --http.port=8545
      - --http.api=eth,net,web3,txpool,debug,trace
      - --ws
      - --ws.port=8546
      - --txpool.api.addr=127.0.0.1:9090
      - --authrpc.addr=127.0.0.1
      - --authrpc.port=8551
      - --authrpc.jwtsecret=/etc/jwt.hex
      - --metrics
      - --metrics.addr=127.0.0.1
      - --metrics.port=6060
      - --prune.mode=full              # change to archive if disk allows
      - --maxpeers=200                 # more peers = faster mempool propagation
      - --p2p.allowed-ports=30303,30304

  lighthouse:
    image: sigp/lighthouse:latest
    container_name: lighthouse
    restart: unless-stopped
    network_mode: host
    volumes:
      - /data/lighthouse:/data
      - ./jwt.hex:/etc/jwt.hex:ro
    command:
      - lighthouse
      - bn
      - --network=mainnet
      - --datadir=/data
      - --execution-endpoint=http://127.0.0.1:8551
      - --execution-jwt=/etc/jwt.hex
      - --checkpoint-sync-url=https://mainnet.checkpoint.sigp.io
      - --metrics
      - --metrics-address=127.0.0.1
      - --metrics-port=5054
      - --http
      - --http-address=127.0.0.1
```

### Tuning for Mempool Latency

In `erigon` config:
- Increase `--maxpeers` (default 100, raise to 200–300)
- Pin to specific peers — bootstrap from known low-latency peers (search "ethereum bootnodes 2025" for current list)
- Set `--txpool.commit.every=10ms` (default 500ms) for faster local rebroadcast detection
- Optionally run `--http.api=...,erigon` and use Erigon-specific pending pool methods

## Provider Trait

```rust
// crates/rpc/src/lib.rs
use alloy::providers::Provider;
use alloy::pubsub::PubSubFrontend;
use alloy::transports::http::Http;

#[async_trait::async_trait]
pub trait ReadProvider: Send + Sync {
    async fn block_number(&self) -> Result<u64>;
    async fn get_code(&self, addr: Address) -> Result<Bytes>;
    async fn fee_history(&self, count: u64, block: u64, percentiles: &[f64]) -> Result<FeeHistory>;
    async fn call(&self, tx: TransactionRequest, block: BlockId) -> Result<Bytes>;
    fn endpoint_id(&self) -> &str;
    fn health(&self) -> EndpointHealth;
}

#[async_trait::async_trait]
pub trait SubscribeProvider: Send + Sync {
    async fn subscribe_blocks(&self) -> Result<BlockStream>;
    async fn subscribe_pending(&self) -> Result<PendingStream>;
}

#[async_trait::async_trait]
pub trait BroadcastProvider: Send + Sync {
    async fn send_raw_tx(&self, raw: &[u8]) -> Result<B256>;
    fn endpoint_id(&self) -> &str;
}

#[async_trait::async_trait]
pub trait PrivateProvider: Send + Sync {
    async fn submit_bundle(&self, bundle: Bundle) -> Result<BundleResponse>;
    async fn cancel_bundle(&self, hash: B256) -> Result<()>;
}
```

## Multi-Provider Failover

`RpcManager` keeps an ordered list per role and picks healthy providers.

```rust
pub struct RpcManager {
    read: Vec<Arc<dyn ReadProvider>>,
    subscribe: Vec<Arc<dyn SubscribeProvider>>,
    broadcast: Vec<Arc<dyn BroadcastProvider>>,
    private: Vec<Arc<dyn PrivateProvider>>,
    health: Arc<DashMap<String, EndpointHealth>>,
}

impl RpcManager {
    pub async fn get_code(&self, addr: Address) -> Result<Bytes> {
        for p in self.healthy(&self.read) {
            match p.get_code(addr).await {
                Ok(b) => return Ok(b),
                Err(e) => {
                    self.mark_error(p.endpoint_id(), &e);
                    continue;
                }
            }
        }
        Err(BotError::Rpc { provider: "all".into(), source: anyhow!("all read providers failed") })
    }
}
```

### Circuit Breaker

Per endpoint:
- 5 errors in 30s → mark `Degraded`, lower priority but still try.
- 20 errors in 30s → mark `Down`, skip for 60s.
- Successful call → 1 error decay.

## Flashbots Submission

Flashbots Protect for individual txs, Flashbots bundles for multiple-tx sequences. For pure mints, **bundle** is ideal (one tx, but with target block + privacy).

### Bundle Format

```rust
pub struct Bundle {
    pub txs: Vec<Bytes>,                   // signed raw txs
    pub block_number: u64,                 // target block (next is typical)
    pub min_timestamp: Option<u64>,
    pub max_timestamp: Option<u64>,
    pub reverting_tx_hashes: Vec<B256>,   // allow these to revert without dropping bundle
    pub replacement_uuid: Option<String>,  // for cancellation
    pub builders: Vec<String>,             // ["flashbots", "titan", "rsync", ...]
}

#[async_trait::async_trait]
impl PrivateProvider for FlashbotsClient {
    async fn submit_bundle(&self, b: Bundle) -> Result<BundleResponse> {
        // Build JSON-RPC: eth_sendBundle
        // Sign with Flashbots-specific signing key (different from wallet keys!)
        // POST to relay.flashbots.net
        // Cross-submit to other builders too: titanbuilder.xyz, rsync-builder.xyz, beaverbuild.org
    }
}
```

### Multi-Builder Submission

In 2026, ~5–8 builders matter. Submit the same bundle to each; whoever wins inclusion executes our tx. Cost: minimal (HTTP). Benefit: max coverage.

Recommended builders to include (verify URLs are current at deploy time):
- Flashbots (`relay.flashbots.net`)
- Titan Builder
- rsync-builder
- Beaverbuild
- builder0x69
- BuildAI

Each requires its own X-Flashbots-Signature header signed by your Flashbots auth key (a separate keypair, **not** your funded wallet).

## bloXroute / MEV-Share

- **bloXroute** has BDN (Block Distribution Network) — gives you sub-block-time mempool data and faster propagation. Paid service, worth it for serious operations.
- **MEV-Share**: opt-in privacy/sharing; bundles can include hints (4byte selector) to attract searcher backruns. Useful for mints because builders may prioritize bundles with hints.

## WebSocket Resilience

```rust
pub struct ResilientWs {
    url: String,
    auth: Option<String>,
    backoff: ExponentialBackoff,
}

impl ResilientWs {
    pub async fn run(self, out: broadcast::Sender<WsEvent>) {
        loop {
            match self.connect_and_serve(&out).await {
                Ok(_) => continue,                // remote close, reconnect
                Err(e) => {
                    tracing::warn!(?e, "ws disconnect, backing off");
                    tokio::time::sleep(self.backoff.next()).await;
                }
            }
        }
    }
}
```

- Reconnect on any disconnect.
- Re-issue subscriptions after reconnect.
- Track gap in block numbers; if gap, query missing blocks via HTTP.

## Endpoint Health Metrics

Track per endpoint:
- p50/p99 response latency
- Error rate (rolling 1m)
- WebSocket uptime ratio
- Block lag (latest block we got vs known max from peer)

Export via Prometheus:
```
rpc_request_duration_seconds{provider, method}
rpc_errors_total{provider, kind}
rpc_ws_connected{provider}
rpc_block_lag_blocks{provider}
```

## Configuration

```toml
# crates/rpc/config.toml (or constructed from env)
[[providers.read]]
id = "erigon-local"
url = "http://127.0.0.1:8545"
priority = 0
timeout_ms = 200

[[providers.read]]
id = "alchemy"
url = "https://eth-mainnet.g.alchemy.com/v2/KEY"
priority = 10
timeout_ms = 1500

[[providers.subscribe]]
id = "erigon-ws"
url = "ws://127.0.0.1:8546"
priority = 0

[[providers.subscribe]]
id = "alchemy-ws"
url = "wss://eth-mainnet.g.alchemy.com/v2/KEY"
priority = 10

[[providers.private]]
id = "flashbots"
url = "https://relay.flashbots.net"
auth_signer_key = "${FLASHBOTS_AUTH_KEY}"     # separate from wallet keys

[[providers.private]]
id = "titan"
url = "https://rpc.titanbuilder.xyz"
auth_signer_key = "${FLASHBOTS_AUTH_KEY}"

[[providers.private]]
id = "rsync"
url = "https://rsync-builder.xyz"
auth_signer_key = "${FLASHBOTS_AUTH_KEY}"
```

## Testing

- Unit: mock each provider, assert failover order.
- Integration: spin up Anvil + nginx that randomly 500s; verify circuit breaker behavior.
- Latency benchmark: measure round-trip for `eth_blockNumber` against each provider on cold-start; record baseline.

## Operational Notes

- Pin Erigon and Lighthouse versions; never auto-update.
- Take consistent snapshots of `/data/erigon` weekly to a separate disk.
- Rotate Flashbots auth key annually; relay accepts new keys with no warmup.
- Don't share Flashbots auth key in repo or Docker images; use environment.
