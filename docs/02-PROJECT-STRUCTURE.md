# 02 — Project Structure

Monorepo with Cargo workspace for Rust + Next.js for frontend. Use `pnpm` for the JS side.

## Top-Level Layout

```
nft-mint-bot/
├── Cargo.toml                 # Workspace root
├── Cargo.lock
├── rust-toolchain.toml        # Pin Rust version
├── .env.example
├── .gitignore
├── README.md
├── docker-compose.yml         # Redis + Postgres for dev
│
├── crates/                    # Rust workspace members
│   ├── core/                  # Shared types, traits, errors
│   ├── rpc/                   # Multi-provider RPC abstraction
│   ├── detection/             # URL → MintConfig pipeline
│   ├── gas-oracle/            # EIP-1559 strategy
│   ├── mempool/               # Mempool subscription + trigger detection
│   ├── tx-pipeline/           # Signing + multi-channel submission
│   ├── wallet/                # Key management + nonce tracking
│   ├── orchestrator/          # State machine, target lifecycle
│   ├── api/                   # Axum HTTP + WS server
│   ├── store/                 # Redis + Postgres adapters
│   ├── telemetry/             # tracing/OTel setup
│   └── bot-node/              # Main binary, wires everything
│
├── frontend/                  # Next.js 15 app
│   ├── package.json
│   ├── next.config.ts
│   ├── tailwind.config.ts
│   ├── app/                   # App Router
│   │   ├── layout.tsx
│   │   ├── page.tsx           # Dashboard
│   │   ├── targets/
│   │   │   ├── page.tsx       # List
│   │   │   └── [id]/page.tsx  # Detail
│   │   ├── wallets/page.tsx
│   │   └── settings/page.tsx
│   ├── components/
│   │   ├── ui/                # shadcn/ui primitives
│   │   ├── target-card.tsx
│   │   ├── live-feed.tsx
│   │   ├── add-target-dialog.tsx
│   │   └── ...
│   ├── lib/
│   │   ├── api-client.ts
│   │   ├── ws-client.ts
│   │   └── types.ts           # Mirrors Rust types via shared schema
│   └── public/
│
├── shared/                    # Cross-language schema
│   └── schema.json            # Generated from Rust types via schemars
│
├── ops/                       # Deployment + ops
│   ├── erigon/
│   │   ├── docker-compose.yml
│   │   └── config.toml
│   ├── grafana/
│   │   └── dashboards/
│   ├── systemd/
│   │   └── bot-node.service
│   └── scripts/
│       ├── setup-vps.sh
│       └── deploy.sh
│
├── tests/                     # Integration tests (Rust)
│   ├── common/
│   ├── detection_tests.rs
│   ├── gas_strategy_tests.rs
│   └── e2e_holesky.rs         # Real-network test against testnet
│
└── docs/                      # All planning files (this folder)
    ├── 00-README.md
    ├── 01-ARCHITECTURE.md
    └── ...
```

## Cargo Workspace (`Cargo.toml`)

```toml
[workspace]
resolver = "2"
members = [
    "crates/core",
    "crates/rpc",
    "crates/detection",
    "crates/gas-oracle",
    "crates/mempool",
    "crates/tx-pipeline",
    "crates/wallet",
    "crates/orchestrator",
    "crates/api",
    "crates/store",
    "crates/telemetry",
    "crates/bot-node",
]

[workspace.package]
edition = "2021"
rust-version = "1.78"
license = "MIT OR Apache-2.0"
version = "0.1.0"

[workspace.dependencies]
# Async + concurrency
tokio = { version = "1", features = ["full"] }
tokio-stream = "0.1"
tokio-util = "0.7"
futures = "0.3"
async-trait = "0.1"

# Ethereum / EVM
alloy = { version = "0.7", features = ["full", "ws", "ipc", "signer-local", "rpc-types-mev"] }
alloy-primitives = "0.8"
alloy-sol-types = "0.8"

# HTTP + Web
reqwest = { version = "0.12", features = ["json", "gzip", "brotli"] }
axum = { version = "0.7", features = ["ws", "macros"] }
tower = "0.5"
tower-http = { version = "0.6", features = ["cors", "trace"] }

# Serialization
serde = { version = "1", features = ["derive"] }
serde_json = "1"
schemars = "0.8"

# Error handling
thiserror = "2"
anyhow = "1"

# Telemetry
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "json"] }
tracing-opentelemetry = "0.27"
opentelemetry = "0.26"
opentelemetry_sdk = { version = "0.26", features = ["rt-tokio"] }
opentelemetry-otlp = "0.26"

# Storage
redis = { version = "0.27", features = ["tokio-comp", "aio", "connection-manager"] }
sqlx = { version = "0.8", features = ["runtime-tokio", "tls-rustls", "postgres", "uuid", "chrono", "json"] }

# Utilities
uuid = { version = "1", features = ["v4", "serde"] }
chrono = { version = "0.4", features = ["serde"] }
dashmap = "6"
parking_lot = "0.12"
url = "2"

# Detection-specific
scraper = "0.21"             # HTML parsing
headless_chrome = "1"        # Optional dynamic rendering
regex = "1"

# Crypto
secrecy = "0.10"
ring = "0.17"

# Dev
pretty_assertions = "1"
mockito = "1"
proptest = "1"
```

## `rust-toolchain.toml`

```toml
[toolchain]
channel = "1.82.0"
components = ["rustfmt", "clippy"]
profile = "default"
```

## Frontend `package.json` (key deps)

```json
{
  "name": "nft-mint-bot-frontend",
  "version": "0.1.0",
  "private": true,
  "scripts": {
    "dev": "next dev",
    "build": "next build",
    "start": "next start",
    "lint": "next lint",
    "typecheck": "tsc --noEmit"
  },
  "dependencies": {
    "next": "15.1.0",
    "react": "19.0.0",
    "react-dom": "19.0.0",
    "@tanstack/react-query": "^5.59.0",
    "zustand": "^5.0.0",
    "viem": "^2.21.0",
    "lucide-react": "^0.460.0",
    "clsx": "^2.1.0",
    "tailwind-merge": "^2.5.0",
    "@radix-ui/react-dialog": "^1.1.0",
    "@radix-ui/react-tabs": "^1.1.0",
    "@radix-ui/react-toast": "^1.2.0",
    "sonner": "^1.7.0"
  },
  "devDependencies": {
    "typescript": "^5.6.0",
    "@types/node": "^22",
    "@types/react": "^19",
    "@types/react-dom": "^19",
    "tailwindcss": "^4.0.0",
    "@tailwindcss/postcss": "^4.0.0",
    "postcss": "^8",
    "eslint": "^9",
    "eslint-config-next": "15.1.0"
  }
}
```

## Environment Variables (`.env.example`)

```bash
# Bot node
BOT_NODE_BIND=127.0.0.1:8080
BOT_NODE_AUTH_TOKEN=change-me-32-bytes-random

# RPC endpoints
ERIGON_WS_URL=ws://127.0.0.1:8546
ERIGON_HTTP_URL=http://127.0.0.1:8545
ALCHEMY_HTTPS_URL=https://eth-mainnet.g.alchemy.com/v2/KEY
ALCHEMY_WS_URL=wss://eth-mainnet.g.alchemy.com/v2/KEY
QUICKNODE_HTTPS_URL=
QUICKNODE_WS_URL=
FLASHBOTS_RELAY_URL=https://relay.flashbots.net
BLOXROUTE_AUTH=

# External APIs
ETHERSCAN_API_KEY=
RESERVOIR_API_KEY=
OPENSEA_API_KEY=

# Storage
REDIS_URL=redis://127.0.0.1:6379
DATABASE_URL=postgres://botuser:botpass@127.0.0.1:5432/mintbot

# Wallets
WALLET_KEYSTORE_DIR=/var/lib/mintbot/wallets
WALLET_KEYSTORE_PASSWORD=                 # interactive prompt if empty

# Telemetry
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317
RUST_LOG=info,bot_node=debug,tx_pipeline=trace

# Frontend
NEXT_PUBLIC_API_URL=http://127.0.0.1:8080
NEXT_PUBLIC_WS_URL=ws://127.0.0.1:8080/ws
NEXT_PUBLIC_AUTH_TOKEN=change-me-32-bytes-random
```

## `.gitignore` essentials

```
target/
node_modules/
.next/
.env
.env.local
*.log
wallets/
keystore/
data/
*.pem
*.key
```

## Naming Conventions

- **Crates**: `snake_case`, dash in directory name, underscore in `use` paths.
- **Rust types**: `MintConfig`, `WalletId`, `RpcProvider`.
- **Frontend types**: PascalCase for types, kebab-case for files.
- **API routes**: `/api/v1/*`, plural nouns (`/targets`, `/wallets`).
- **WS event types**: `lowercase.dot.notation` (e.g. `target.armed`, `tx.confirmed`).

## Build Commands

```bash
# Rust
cargo build --release -p bot-node
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

# Frontend
cd frontend
pnpm install
pnpm dev
pnpm build

# Both at once (dev)
docker compose up -d redis postgres
cargo run -p bot-node &
cd frontend && pnpm dev
```
