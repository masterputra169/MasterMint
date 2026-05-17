# 12 — Data Layer

Hot state in Redis, audit + history in Postgres. Lives in `crates/store`.

## Why Both

- **Redis**: low-latency, in-memory, ephemeral. Perfect for nonce tracking, target hot state, gas oracle cache.
- **Postgres**: durable, queryable, history. Audit log, wallet metadata, target archives, gas decision logs for backtesting.

## Redis

### Connection

```rust
let pool = redis::aio::ConnectionManager::new(client).await?;
```

`ConnectionManager` auto-reconnects. One pool, shared across services.

### Keyspace Layout

All keys prefixed `mintbot:`. Optional environment prefix (`mintbot:dev:`, `mintbot:prod:`).

#### Targets

```
mintbot:target:{id}                  Hash    Full target state (cold-friendly)
mintbot:target:{id}:status           String  Current status enum
mintbot:targets:by_status:{status}   Set     Set of target IDs in given status
mintbot:targets:armed                Set     Quick lookup of all ARMED targets
mintbot:targets:active               Set     Targets needing periodic processing
```

Updated atomically via `MULTI/EXEC` or Lua script when transitioning state.

#### Pre-Signed Transactions

```
mintbot:presigned:{target_id}        List    Serialized PreSignedTx per wallet
mintbot:presigned:{target_id}:meta   Hash    Built-at, gas baseline, stale flag
```

TTL: none (cleared on archive).

#### Inflight TXs

```
mintbot:inflight:{tx_hash}           Hash    target_id, wallet_id, nonce, submitted_at, channels
mintbot:inflight:by_wallet_nonce     Hash    "{wallet_id}:{nonce}" → tx_hash
mintbot:inflight:active              ZSet    score = submitted_at_ms
```

ZSet enables expiry sweep: `ZRANGEBYSCORE active -inf {now-90s}` for tx-dropped detection.

#### Gas Oracle

```
mintbot:gas:current                  Hash    {max_fee, max_priority, base, computed_at}
mintbot:gas:window                   List    Last N block fee snapshots
mintbot:gas:competitor:{contract}    ZSet    score = effective_priority_fee, value = tx_hash
```

#### Wallets

```
mintbot:wallet:{id}                  Hash    Public metadata
mintbot:wallet:{id}:nonce            Hash    next_nonce, confirmed_nonce
mintbot:wallet:{id}:balance          String  Wei (string for big numbers)
mintbot:wallets                      Set     All wallet IDs
```

Private keys NEVER in Redis. Decrypted in-process only.

#### Detection Cache

```
mintbot:detection:abi:{addr}:{chain}    Hash    Resolved ABI         TTL 1h
mintbot:detection:bytecode:{addr}       String  Raw bytecode hex      TTL 24h
mintbot:detection:report:{url_hash}     Hash    Last analysis result  TTL 5m (dev)
```

#### Event Stream

```
mintbot:events                        Stream  Append-only event log
```

Used for replay & frontend rehydration after WS reconnect. Cap at 10k entries (`XTRIM MAXLEN ~ 10000`).

### Sample Lua Script — Atomic Status Transition

```lua
-- KEYS[1] = mintbot:target:{id}:status
-- KEYS[2] = mintbot:targets:by_status:{old_status}
-- KEYS[3] = mintbot:targets:by_status:{new_status}
-- ARGV[1] = id
-- ARGV[2] = expected_old_status
-- ARGV[3] = new_status

local current = redis.call('GET', KEYS[1])
if current ~= ARGV[2] then
  return redis.error_reply('STATUS_MISMATCH:' .. (current or 'nil'))
end
redis.call('SET', KEYS[1], ARGV[3])
redis.call('SREM', KEYS[2], ARGV[1])
redis.call('SADD', KEYS[3], ARGV[1])
return 'OK'
```

## Postgres

### Schema (`migrations/0001_init.sql`)

```sql
CREATE EXTENSION IF NOT EXISTS "uuid-ossp";

CREATE TABLE wallets (
    id              UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    address         BYTEA UNIQUE NOT NULL,
    label           TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'Active',
    max_concurrent_inflight INTEGER NOT NULL DEFAULT 2,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE targets (
    id              UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    label           TEXT NOT NULL,
    source_url      TEXT NOT NULL,
    chain_id        BIGINT NOT NULL,
    contract        BYTEA NOT NULL,
    function_selector BYTEA NOT NULL,
    function_signature TEXT NOT NULL,
    abi_source      TEXT NOT NULL,
    config          JSONB NOT NULL,
    trigger_spec    JSONB NOT NULL,
    gas_policy      JSONB NOT NULL,
    submission_strategy JSONB NOT NULL,
    status          TEXT NOT NULL DEFAULT 'Draft',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at     TIMESTAMPTZ
);

CREATE INDEX idx_targets_status ON targets(status) WHERE archived_at IS NULL;
CREATE INDEX idx_targets_contract ON targets(contract);

CREATE TABLE target_wallets (
    target_id       UUID NOT NULL REFERENCES targets(id),
    wallet_id       UUID NOT NULL REFERENCES wallets(id),
    PRIMARY KEY (target_id, wallet_id)
);

CREATE TABLE transactions (
    id              UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    tx_hash         BYTEA UNIQUE NOT NULL,
    target_id       UUID REFERENCES targets(id),
    wallet_id       UUID NOT NULL REFERENCES wallets(id),
    nonce           BIGINT NOT NULL,
    gas_limit       BIGINT NOT NULL,
    max_fee_per_gas NUMERIC(78,0) NOT NULL,
    max_priority_fee_per_gas NUMERIC(78,0) NOT NULL,
    value_wei       NUMERIC(78,0) NOT NULL,
    submitted_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    submitted_via   TEXT[] NOT NULL,
    confirmed_block BIGINT,
    confirmed_at    TIMESTAMPTZ,
    failure_reason  TEXT,
    revert_data     BYTEA,
    receipt         JSONB
);

CREATE INDEX idx_tx_target ON transactions(target_id);
CREATE INDEX idx_tx_wallet_nonce ON transactions(wallet_id, nonce);
CREATE INDEX idx_tx_submitted ON transactions(submitted_at DESC);

CREATE TABLE gas_decisions (
    id              BIGSERIAL PRIMARY KEY,
    target_id       UUID REFERENCES targets(id),
    block_number    BIGINT NOT NULL,
    base_fee        NUMERIC(78,0) NOT NULL,
    computed_priority NUMERIC(78,0) NOT NULL,
    computed_max_fee NUMERIC(78,0) NOT NULL,
    actual_priority NUMERIC(78,0),
    actual_max_fee  NUMERIC(78,0),
    mode            TEXT NOT NULL,
    decided_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_gas_decisions_target ON gas_decisions(target_id);
CREATE INDEX idx_gas_decisions_block ON gas_decisions(block_number);

CREATE TABLE detection_reports (
    id              BIGSERIAL PRIMARY KEY,
    url             TEXT NOT NULL,
    url_hash        BYTEA NOT NULL,
    report          JSONB NOT NULL,
    confidence      TEXT NOT NULL,
    elapsed_ms      INTEGER NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_detection_url_hash ON detection_reports(url_hash);

CREATE TABLE events (
    id              BIGSERIAL PRIMARY KEY,
    target_id       UUID,
    wallet_id       UUID,
    event_type      TEXT NOT NULL,
    payload         JSONB NOT NULL,
    occurred_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_events_target ON events(target_id, occurred_at DESC);
CREATE INDEX idx_events_type ON events(event_type, occurred_at DESC);

CREATE TABLE settings (
    key             TEXT PRIMARY KEY,
    value           JSONB NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

### Migration Tooling

Use `sqlx-cli`:
```bash
sqlx migrate add -r init
sqlx migrate run --database-url "$DATABASE_URL"
```

Migrations live in `crates/store/migrations/`. Embedded into binary via `sqlx::migrate!()`.

### Rust Models

```rust
#[derive(sqlx::FromRow, Debug, Clone, Serialize, Deserialize)]
pub struct WalletRow {
    pub id: Uuid,
    pub address: Vec<u8>,
    pub label: String,
    pub status: String,
    pub max_concurrent_inflight: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}
```

Convert between `Address` and `Vec<u8>` at the boundary.

### Repository Layer

```rust
#[async_trait::async_trait]
pub trait TargetRepo {
    async fn create(&self, target: &MintTarget) -> Result<()>;
    async fn get(&self, id: Uuid) -> Result<Option<MintTarget>>;
    async fn list_active(&self) -> Result<Vec<MintTarget>>;
    async fn archive(&self, id: Uuid) -> Result<()>;
    async fn update_status(&self, id: Uuid, status: TargetStatus) -> Result<()>;
}

pub struct PgTargetRepo {
    pool: PgPool,
}
```

## Event Sourcing Pattern

Every meaningful state change writes:
1. Update authoritative state (Redis hot, Postgres cold).
2. Append to `events` table.
3. `XADD` to `mintbot:events` Redis stream for live consumers.

Event payload example:
```json
{
  "event_type": "target.confirmed",
  "target_id": "uuid",
  "tx_hash": "0x...",
  "block": 21000000,
  "channel": "flashbots",
  "occurred_at": "2026-..."
}
```

## Periodic Sync (Redis ↔ Postgres)

Background task every 30s:
- Take Redis snapshot of active targets, sync to Postgres `targets` table (idempotent upsert).
- Move closed targets to archive (Redis → Postgres → delete from Redis).
- Compact gas history: keep last 5 minutes hot in Redis, dump older to Postgres.

## Read Model for Frontend

Frontend's `GET /api/v1/targets` reads from Redis (hot). Falls back to Postgres if target ID not in Redis (archived).

## Backups

Postgres:
- WAL archiving to S3-compatible store (B2, Wasabi).
- Daily logical dump (`pg_dump`) retained 30 days.

Redis:
- AOF enabled (`appendonly yes`, `appendfsync everysec`).
- Daily snapshot to disk via cron.

Wallet keystore files:
- Backed up encrypted to multiple offline locations.
- Never to cloud unencrypted.

## Connection Pool Sizing

- Redis: 30 connections (most ops are sub-ms).
- Postgres: 10–20 (write-heavy on event log).

## Migrations On Boot

```rust
sqlx::migrate!("./crates/store/migrations").run(&pool).await?;
```

Refuse to start if migrations fail. Don't auto-rollback on prod.

## Testing

- `testcontainers-rs` to spin up Postgres + Redis for integration tests.
- Unit tests against mocked traits.
- Migration tests: each migration must be reversible (`-r` flag in sqlx-cli) for staging.

## Operational Notes

- Watch Postgres slow query log; index gas_decisions and events by date for retention queries.
- Redis memory: cap at 1GB; eviction policy `noeviction` (we want loud failure if full, not silent data loss).
- Schedule `VACUUM ANALYZE` on `transactions` and `events` weekly.
