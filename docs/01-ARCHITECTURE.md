# 01 — Architecture

## High-Level Component Diagram

```
┌──────────────────────────────────────────────────────────────────────────┐
│                         Operator Browser (Local)                          │
│                       Next.js 15 Dashboard (port 3000)                    │
└────────────────────────────────┬─────────────────────────────────────────┘
                                 │ WebSocket + REST
                                 ▼
┌──────────────────────────────────────────────────────────────────────────┐
│                    BOT NODE  (single Rust binary, multi-tasked)           │
│                                                                          │
│  ┌────────────────┐   ┌────────────────┐   ┌────────────────────────┐   │
│  │  API Gateway   │   │   Detection    │   │  Wallet Manager        │   │
│  │   (Axum)       │◄──┤   Service      │   │  (multi-key, nonce)    │   │
│  └────────┬───────┘   └────────┬───────┘   └─────────┬──────────────┘   │
│           │                    │                     │                  │
│           ▼                    ▼                     ▼                  │
│  ┌──────────────────────────────────────────────────────────────────┐   │
│  │                   ORCHESTRATOR (state machine)                   │   │
│  │   Targets → Armed → Triggered → Submitting → Confirmed/Failed    │   │
│  └────────┬─────────────────────────────────────────┬───────────────┘   │
│           │                                         │                   │
│           ▼                                         ▼                   │
│  ┌──────────────────┐  ┌──────────────────┐  ┌────────────────────┐    │
│  │ Mempool Monitor  │  │  Gas Oracle      │  │ TX Pipeline        │    │
│  │ (WS subscribe)   │  │ (fee history)    │  │ (sign + dispatch)  │    │
│  └────────┬─────────┘  └────────┬─────────┘  └─────────┬──────────┘    │
│           │                     │                      │               │
│           └─────────────────────┴──────────────────────┘               │
│                                 │                                      │
│                                 ▼                                      │
│  ┌──────────────────────────────────────────────────────────────────┐  │
│  │                       RPC ABSTRACTION LAYER                      │  │
│  │   ┌────────────┐  ┌────────────┐  ┌────────────┐  ┌──────────┐   │  │
│  │   │  Erigon    │  │  Alchemy   │  │ QuickNode  │  │Flashbots │   │  │
│  │   │ (local WS) │  │  (HTTP+WS) │  │  (HTTP+WS) │  │  Relay   │   │  │
│  │   └────────────┘  └────────────┘  └────────────┘  └──────────┘   │  │
│  └──────────────────────────────────────────────────────────────────┘  │
│                                                                        │
│  ┌──────────────────────────────────────────────────────────────────┐  │
│  │  STATE:  Redis (hot)         Postgres (history/audit)            │  │
│  └──────────────────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────────────────┘
```

## Core Principles

### 1. Single Binary, Many Tasks
Everything runs in one Rust process under Tokio. No microservices, no IPC. Latency between modules = function call overhead. The frontend is the only network boundary.

### 2. Hot Path vs Cold Path
- **Hot path** (must be fast): trigger detection → tx signing → broadcast. Pre-allocated, pre-signed where possible, lock-free.
- **Cold path** (can be slow): URL detection, ABI fetching, configuration. HTTP is fine.

### 3. Detection vs Execution Separation
Detection is best-effort and might require user confirmation. Execution is deterministic — it never runs on incomplete config.

### 4. Defense in Depth for Submission
Every armed mint gets submitted via at least 3 channels concurrently (public mempool, Flashbots bundle, bloXroute). First confirmation wins; others get cancelled or replaced.

## Lifecycle States (Orchestrator)

A `MintTarget` moves through:

```
DRAFT          → Detection in progress, user reviewing config
ARMED          → Config locked, waiting for trigger
TRIGGERED      → Trigger detected (sale active, contract deployed, etc.)
SUBMITTING     → Transactions in flight on N channels
CONFIRMED      → At least one tx confirmed in a block
FAILED         → All channels rejected or reverted
COOLDOWN       → Post-execution; cleanup + reporting
ARCHIVED       → Moved to Postgres history
```

State transitions are append-only events written to Redis Streams for replay/debugging.

## Data Flow: Paste URL → Mint

1. Operator pastes URL in dashboard → REST `POST /api/targets`.
2. **Detection Service** runs:
   - Parse URL → identify type (OpenSea, custom, contract address).
   - For OpenSea: query Reservoir or OpenSea API for drop metadata.
   - For custom: fetch HTML, find contract address candidates, optionally headless-render.
   - For raw contract: lookup verified ABI on Etherscan v2 API.
   - Run heuristics on ABI: find mint-like function (signature analysis).
3. Detection produces a `MintConfig` proposal (contract, function selector, params, expected price, supply).
4. Frontend shows confidence score + lets operator confirm / edit.
5. On confirm → status `ARMED`. Pre-signing kicks in: build N transactions (one per wallet), sign with current best-guess gas, store in Redis.
6. **Mempool Monitor** + **Trigger Watcher** observe target conditions.
7. Trigger fires → `TRIGGERED`. **Gas Oracle** updates final gas params (last-second).
8. **TX Pipeline** patches pre-signed txs with final gas, re-signs, submits to all channels.
9. Status `SUBMITTING` until first inclusion or all-channel timeout.
10. Confirmation → `CONFIRMED`. Frontend updates via WebSocket.

## Latency Budget (Hot Path Target)

| Stage | Budget | Notes |
|---|---|---|
| Trigger detection (WS event) | 0–5 ms | Local Erigon WS |
| Gas params recomputation | <1 ms | In-memory rolling window |
| TX patch + re-sign | <2 ms | secp256k1 signing |
| Broadcast (parallel) | <5 ms | Async fire-and-forget per channel |
| Total time to wire | **<15 ms** | Worst-case <30 ms |

Anything over 50ms means we lost. Budget is tight — measure relentlessly with `tracing` spans.

## Failure Modes & Mitigations

| Failure | Mitigation |
|---|---|
| Single RPC dies | Multi-provider failover, circuit breaker per endpoint |
| Nonce gap (tx stuck) | Nonce manager with replacement-by-fee logic |
| Gas estimate too low | Submit with multiple gas tiers across wallets |
| Detection wrong contract | Operator must confirm before ARMED; never auto-execute on low confidence |
| Wallet drained mid-flight | Per-wallet balance check at ARM time; on-the-fly rebalance not supported v1 |
| Mempool poisoning (sandwich) | Always submit to Flashbots in parallel; use private pool for high-value |
| Front-run by builder bot | Nothing fully solves this; mitigate via Flashbots Protect + bloXroute Stealth |

## Security Boundaries

- **Frontend ↔ Backend**: localhost only by default. Auth via shared bearer token in `.env`.
- **Backend ↔ Wallets**: keys decrypted only in memory. Use OS keyring or password-encrypted file at rest.
- **Backend ↔ RPC**: TLS for all remote endpoints. Local Erigon over Unix socket if possible.
- **External code**: never `eval` decoded contract code; bytecode analysis is read-only.

## Out of Scope (v1)

- Multi-operator collaboration.
- Cloud-hosted SaaS deployment.
- Mobile app.
- Cross-chain mints (L2s in roadmap).
- Auto-resell after mint.
