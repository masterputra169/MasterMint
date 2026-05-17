# 10 — API Layer

The HTTP + WebSocket API the frontend talks to. Lives in `crates/api`.

## Server

Axum on `127.0.0.1:8080` by default. Localhost only — never expose without explicit reverse proxy and additional auth.

## Authentication

Single shared bearer token. Same value in `BOT_NODE_AUTH_TOKEN` (backend) and `NEXT_PUBLIC_AUTH_TOKEN` (frontend env). Header: `Authorization: Bearer <token>`.

```rust
async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let header = req.headers().get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    match header {
        Some(token) if token == state.auth_token => Ok(next.run(req).await),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}
```

## REST Endpoints (v1)

All return `application/json`. Errors as `{ "error": "code", "message": "...", "details": {...} }`.

### Health

```
GET  /api/v1/health                   → { status: "ok", uptime_s, version }
GET  /api/v1/system/info              → { rpcs: [...], wallets_count, redis: ok, postgres: ok }
```

### Targets

```
GET    /api/v1/targets                            → list all
GET    /api/v1/targets/:id                        → detail
POST   /api/v1/targets                            → create from URL → returns DRAFT + report
POST   /api/v1/targets/:id/arm                    → DRAFT → ARMED
POST   /api/v1/targets/:id/disarm                 → ARMED → DRAFT
POST   /api/v1/targets/:id/trigger                → manual trigger (TriggerSpec::Manual)
PATCH  /api/v1/targets/:id                        → update gas policy, wallets, etc.
DELETE /api/v1/targets/:id                        → archive
```

#### `POST /api/v1/targets` — Detection Endpoint

Request:
```json
{
  "url": "https://opensea.io/collection/some-drop",
  "label": "OS Drop X",
  "options": {
    "headless_fallback": true,
    "timeout_ms": 8000
  }
}
```

Response (201):
```json
{
  "target": { /* MintTarget with status=DRAFT */ },
  "detection_report": {
    "url_kind": "OpenSeaDrop",
    "contracts_found": [
      { "address": "0x...", "score": 95, "verified": true }
    ],
    "selected_contract": "0x...",
    "abi": { "source": "Verified", "functions": [...] },
    "mint_function": {
      "name": "mintPublic",
      "selector": "0xefef39a1",
      "score": 180,
      "inputs": [...]
    },
    "price_wei": "50000000000000000",
    "max_per_tx": 5,
    "trigger": { "kind": "Timestamp", "value": 1748073600 },
    "confidence": "High",
    "warnings": [],
    "elapsed_ms": 850
  }
}
```

Confidence < High → frontend shows review/edit UI before allowing arm.

#### `POST /api/v1/targets/:id/arm`

Request:
```json
{
  "wallet_ids": ["uuid1", "uuid2"],
  "max_per_wallet": 1,
  "gas_policy": {
    "mode": "Auto",
    "max_priority_fee_gwei": 50,
    "max_fee_gwei": 200,
    "gas_limit": 250000,
    "priority_fee_percentile": 90
  },
  "submission_strategy": {
    "channels": [
      { "kind": "PublicMempool", "provider_id": "alchemy" },
      { "kind": "PublicMempool", "provider_id": "erigon-local" },
      { "kind": "Flashbots", "max_blocks": 3 },
      { "kind": "BloxRoute", "stealth": true }
    ],
    "stagger_ms": 0,
    "replacement_policy": "AutoRBF"
  }
}
```

Response: 200 OK with armed target.

### Wallets

```
GET    /api/v1/wallets                  → list (no secrets)
POST   /api/v1/wallets/import           → from keystore JSON or private key
POST   /api/v1/wallets/generate         → new wallet, returns mnemonic ONCE
PATCH  /api/v1/wallets/:id              → label, status, max_concurrent_inflight
DELETE /api/v1/wallets/:id              → quarantine + archive
GET    /api/v1/wallets/:id/balance      → live balance
GET    /api/v1/wallets/:id/transactions → recent tx history
```

### Gas

```
GET  /api/v1/gas/current                → current gas params for default policy
GET  /api/v1/gas/preview                → preview for given policy (?mode=Aggressive&percentile=95)
GET  /api/v1/gas/history?blocks=20      → recent fee history
```

### Detection (standalone)

```
POST /api/v1/detection/analyze          → re-run on URL without creating target
GET  /api/v1/detection/abi/:address     → fetch resolved ABI (cached)
```

### Settings

```
GET   /api/v1/settings                  → operator config
PATCH /api/v1/settings                  → update RPC endpoints, etc.
```

## WebSocket: `/ws`

Single endpoint. After auth, server pushes events; client can send commands.

### Connection

```
GET /ws?token=<auth-token>
Upgrade: websocket
```

### Server → Client Events

JSON envelopes:

```json
{
  "v": 1,
  "type": "block.new",
  "ts": 1748073600123,
  "data": { "number": 21000000, "base_fee_gwei": 12.34, "gas_used_ratio": 0.95 }
}
```

Event types:
- `block.new` — every new block (high frequency, frontend should throttle UI)
- `gas.update` — when computed params change
- `mempool.competitor` — pending tx matching armed target's contract (live competition view)
- `target.created`
- `target.armed`
- `target.disarmed`
- `target.triggered` — fires once per target
- `target.submitting` — includes channel breakdown
- `target.tx_broadcast` — per-channel broadcast result
- `target.confirmed` — block inclusion
- `target.failed`
- `wallet.balance` — balance changed
- `wallet.nonce` — nonce changed
- `tx.replaced` — RBF event
- `system.warning` — non-fatal issue (provider down, etc.)
- `system.error` — fatal-ish (auth fail, etc.)

### Client → Server Commands

Optional; most actions go through REST. WS commands are for live debugging:

```json
{ "type": "subscribe", "topics": ["block.new", "target.*"] }
{ "type": "unsubscribe", "topics": ["mempool.competitor"] }
{ "type": "ping" }
```

Default subscription on connect: all topics. Clients can filter to reduce traffic.

### Keepalive

- Server pings every 20s. Client must reply pong.
- Disconnect after 60s of no pong.
- Client reconnects with exponential backoff up to 30s.
- On reconnect, send `GET /api/v1/targets` and other state queries to rehydrate.

## Rate Limits

Internal use → no rate limit on auth'd endpoints. Add only if exposing to network later.

## OpenAPI Schema Generation

Use `utoipa` to derive OpenAPI from handler types. Frontend generates types via `openapi-typescript` to keep in sync.

```rust
#[derive(OpenApi)]
#[openapi(
    paths(
        targets::list, targets::create, targets::arm, /* ... */
    ),
    components(schemas(MintTarget, MintConfig, GasPolicy, /* ... */))
)]
pub struct ApiDoc;
```

CI step:
```bash
cargo run --bin gen-openapi > frontend/openapi.json
cd frontend && pnpm generate:types
```

## Error Format

```json
{
  "error": "DETECTION_FAILED",
  "message": "Could not resolve contract address",
  "details": {
    "url": "https://example.com/mint",
    "stage": "static_html_scan"
  },
  "trace_id": "01JABCDEF..."
}
```

Error codes (extend as needed):
- `UNAUTHORIZED`
- `NOT_FOUND`
- `VALIDATION_FAILED`
- `DETECTION_FAILED`
- `RPC_UNAVAILABLE`
- `WALLET_NOT_FOUND`
- `INSUFFICIENT_BALANCE`
- `TARGET_NOT_ARMED`
- `INTERNAL_ERROR`

## Tracing Correlation

Every request gets a `trace_id` (W3C Traceparent). Returned in error responses and logged. Frontend should display in UI for support / debug.

## CORS

Frontend on `localhost:3000` → backend on `localhost:8080`. Use `tower-http::cors::CorsLayer::permissive()` for dev. Tighten for prod.

## Sample Handler

```rust
async fn arm_target(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<ArmRequest>,
) -> Result<Json<MintTarget>, ApiError> {
    let target = state.orchestrator.arm_target(id, req.into()).await
        .map_err(ApiError::from)?;
    Ok(Json(target))
}
```

## Sample WS Handler

```rust
async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(params): Query<WsAuthParams>,
) -> impl IntoResponse {
    if params.token != state.auth_token {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut tx, mut rx) = socket.split();
    let mut blocks = state.events.subscribe_blocks();
    let mut targets = state.events.subscribe_targets();

    loop {
        tokio::select! {
            Ok(b) = blocks.recv() => send(&mut tx, "block.new", b).await,
            Ok(t) = targets.recv() => send(&mut tx, &t.event_type(), t).await,
            Some(Ok(msg)) = rx.next() => handle_client(msg).await,
            else => break,
        }
    }
}
```

## Versioning

`/api/v1/...` — breaking changes go to v2. WS protocol carries `v: 1` field; clients reject unknown versions.

## Security Notes

- Never log auth token.
- Never include private keys or mnemonic in any response except the one-time `/wallets/generate` response.
- WS auth token in query string is suboptimal; rotate frequently.
- For prod-like deployments, terminate TLS via Caddy / nginx in front.
