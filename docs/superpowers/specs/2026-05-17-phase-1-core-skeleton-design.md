# Phase 1 — Core Skeleton Design

**Date:** 2026-05-17  
**Phase:** 1 (Core Skeleton)  
**Status:** Approved  
**Estimated Effort:** 3-5 days

## Overview

Phase 1 turns the Phase 0 scaffold into a minimal running bot skeleton. The bot exposes basic REST endpoints, owns typed domain models, can report a current block number through a provider abstraction, and has storage/wallet boundaries ready for later phases.

This phase favors a mock-first hybrid approach: implement real interfaces and config shape now, but provide a mock block provider so local development is not blocked by missing Rust toolchain, Docker engine, RPC credentials, or mainnet access. Real Alchemy HTTP/WS support is designed as a plug-in provider behind the same interface.

## Context

Phase 0 created the monorepo scaffold:
- Rust workspace with 10 crates
- Next.js frontend placeholder
- Docker Compose for Redis + Postgres
- `.env.example`, `CLAUDE.md`, CI, lefthook

Known environment blockers:
- Rust toolchain is not installed (`cargo`, `rustc`, `rustup` missing)
- Docker engine is not running
- RPC provider credentials are not configured

Phase 1 should still produce correct source code and testable boundaries so verification can run immediately after Rust is installed.

## Goals

1. Expand `crates/core` with basic Phase 1 domain types:
   - `MintTarget`
   - `MintConfig`
   - `TargetStatus`
   - typed error enum
2. Implement `crates/rpc` provider abstraction:
   - `BlockProvider` trait
   - `MockBlockProvider`
   - `RpcManager`
3. Implement `crates/store` boundary:
   - connection config structs
   - repository traits for wallets and targets
   - in-memory repository implementations for tests/dev
4. Implement `crates/wallet` boundary:
   - wallet metadata type
   - nonce tracker type
   - placeholder keystore loader interface without decrypting real keys
5. Implement `crates/api` minimal REST API:
   - `GET /api/v1/health`
   - `GET /api/v1/system/info`
6. Implement `crates/bot-node` wiring:
   - load config from env
   - start API server
   - spawn block reporting loop
7. Update frontend to poll `/api/v1/system/info` and show current block when backend is available.

## Non-goals

Phase 1 does not include:
- real mint detection
- transaction building or signing
- mempool subscriptions
- gas oracle logic
- real encrypted keystore decryption
- Flashbots or bloXroute
- production authentication
- database migrations beyond connection boundary

## Architecture

### `crates/core`

`core` owns domain types used by all other crates. It must stay dependency-light: serde, uuid, chrono, thiserror. No network, database, or API framework dependencies.

Types:
- `MintTarget`: id, label, optional source URL, config, status, timestamps
- `MintConfig`: chain id, contract address string, function signature, value wei string
- `TargetStatus`: Draft, Armed, Triggered, Submitting, Confirmed, Failed, Archived
- `CoreError`: validation and state transition errors

The type shapes should be stable enough for API/store layers but intentionally small. Later phases can extend without changing crate boundaries.

### `crates/rpc`

`rpc` exposes a `BlockProvider` trait:

```rust
#[async_trait]
pub trait BlockProvider: Send + Sync {
    async fn current_block(&self) -> anyhow::Result<u64>;
}
```

`MockBlockProvider` returns an atomic block number and can increment on demand. This lets bot-node and API tests work without real RPC.

`RpcManager` wraps `Arc<dyn BlockProvider>` and exposes `current_block()`. Later real Alchemy provider slots into the same trait without changing bot-node or API.

### `crates/store`

`store` defines storage boundaries but avoids hard dependency on a running Docker engine for Phase 1 tests.

Components:
- `StoreConfig`: `database_url`, `redis_url`
- `TargetRepo` trait: create/get/list/update_status
- `WalletRepo` trait: create/get/list
- `InMemoryTargetRepo` and `InMemoryWalletRepo`

Real Postgres/Redis pools can be added later behind the same traits. Phase 1 focuses on interface stability.

### `crates/wallet`

`wallet` implements safe metadata and nonce primitives without touching real private keys.

Components:
- `WalletMetadata`: id, address string, label
- `NonceTracker`: current nonce as atomic u64, `next()` and `set_confirmed()`
- `KeystoreLoader` trait: interface for later encrypted keystore loading

No real key material enters code in Phase 1.

### `crates/api`

`api` builds an Axum router from shared application state.

State:
- `AppState { rpc: RpcManager, started_at: DateTime<Utc> }`

Endpoints:
- `GET /api/v1/health` returns `{ "status": "ok" }`
- `GET /api/v1/system/info` returns current block, uptime seconds, chain id, and mode

Errors should return JSON with a stable shape:

```json
{
  "error": "message"
}
```

### `crates/bot-node`

`bot-node` is the executable. It loads env config and wires:
- mock RPC provider by default
- API router on `API_HOST:API_PORT`
- block logging loop every 12 seconds

Default mode is mock-safe. If `RPC_MODE=mock`, use `MockBlockProvider`. Real RPC mode is not implemented in Phase 1 and should fail fast with clear error.

### Frontend

Frontend adds a small client component to fetch system info from `NEXT_PUBLIC_API_URL`.

Behavior:
- show “backend offline” if fetch fails
- show current block if API responds
- keep Phase 0 visual style

Polling interval: 5 seconds.

## Data Flow

1. `bot-node` creates `RpcManager` with `MockBlockProvider`.
2. `bot-node` creates API `AppState` and starts Axum server.
3. API `/api/v1/system/info` asks `RpcManager.current_block()`.
4. `MockBlockProvider` returns current block value.
5. Bot logging loop also calls `RpcManager.current_block()` every 12 seconds.
6. Frontend polls `/api/v1/system/info` every 5 seconds and displays result.

## Error Handling

- Missing env values fall back to safe defaults where possible.
- Invalid socket bind address returns startup error.
- Real RPC mode returns explicit unsupported error in Phase 1.
- API handler failures return JSON error with HTTP 500.
- No `.unwrap()` in non-test Rust code.

## Testing Strategy

Once Rust toolchain exists:

- Unit tests in `core` for status serialization and target construction.
- Unit tests in `rpc` for mock provider and manager.
- Unit tests in `wallet` for nonce sequencing.
- Unit tests in `store` for in-memory repos.
- API tests using Axum router directly for health and system info.

Frontend:
- Typecheck must pass.
- Build must pass.

## Success Criteria

Phase 1 is complete when:

1. `cargo test --workspace` passes after Rust installation.
2. `cargo clippy --workspace --all-targets -- -D warnings` passes after Rust installation.
3. `bot-node` starts in mock mode and serves REST API.
4. `GET /api/v1/health` returns ok JSON.
5. `GET /api/v1/system/info` returns current block JSON.
6. Frontend build passes and dashboard can display backend offline or current block.
7. No real secrets, wallet keys, or mainnet-only assumptions are added.

## Out of Scope

- Real Alchemy HTTP/WS provider implementation.
- Redis/Postgres live repositories.
- Encrypted keystore decryption.
- Mainnet one-hour block logging proof.
- Production auth.
- WebSocket frontend updates.

These belong to later Phase 1 hardening or Phase 2+.

## Next Steps

After this design:
1. Write implementation plan.
2. Implement Rust modules and tests.
3. Install Rust toolchain if needed.
4. Run frontend verification.
5. If Rust remains unavailable, report Rust verification as blocked with exact command and expected next action.
