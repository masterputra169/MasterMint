# Phase 0 — Setup Design

**Date:** 2026-05-17  
**Phase:** 0 (Foundation)  
**Status:** Approved  
**Estimated Effort:** 1-2 days

## Overview

Phase 0 establishes the project foundation for MasterMint NFT mint bot. This phase creates the repository structure, build tooling, development environment, and CI/CD pipeline without implementing any bot logic. The goal is a clean, buildable skeleton that validates the toolchain and sets conventions for all future phases.

## Context

MasterMint is a high-performance Ethereum NFT minting bot targeting sub-50ms hot-path latency. The full system spans 12 phases over 9-12 weeks. Phase 0 is the foundation that all subsequent phases build upon.

**Key architectural decisions from docs:**
- Rust backend (12 crates in Cargo workspace)
- Next.js 15 frontend with React 19
- Redis for hot state, Postgres for audit/history
- Docker Compose for local dev environment
- Strict CI: fmt, clippy, test, typecheck, build

**Current environment constraint:**
- Rust toolchain not yet installed (cargo, rustc, rustup missing)
- Node.js 25.1.0, pnpm 10.28.0, Docker 29.2.1 available
- Rust build verification will be blocked until toolchain installed

## Goals

1. Create complete project structure per `docs/02-PROJECT-STRUCTURE.md`
2. Set up Cargo workspace with 10 placeholder crates
3. Scaffold Next.js frontend with TypeScript strict mode
4. Provide Docker Compose for Redis + Postgres dev environment
5. Create comprehensive `.env.example` with all required variables
6. Configure CI/CD pipeline (GitHub Actions)
7. Set up pre-commit hooks (lefthook)
8. Establish project conventions in `CLAUDE.md`

**Non-goals for Phase 0:**
- No bot logic implementation
- No real API endpoints (only health check placeholder)
- No wallet management or transaction signing
- No mainnet/testnet connectivity
- No private keys or secrets

## Project Structure

```
A:\MasterMint\
├── Cargo.toml                    # Workspace root
├── rust-toolchain.toml           # Pin Rust edition
├── .env.example                  # All env vars documented
├── docker-compose.yml            # Redis + Postgres
├── lefthook.yml                  # Pre-commit hooks
├── CLAUDE.md                     # Project guide for Claude Code
├── .github\
│   └── workflows\
│       └── ci.yml                # CI pipeline
├── crates\
│   ├── bot-node\                 # Binary entrypoint
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── main.rs           # Placeholder: prints "MasterMint starting"
│   ├── core\                     # Shared types/errors
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Basic types: MintTarget, TargetStatus
│   ├── rpc\                      # RPC provider abstraction
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   ├── store\                    # Redis + Postgres
│   │   ├── Cargo.toml
│   │   ├── migrations\           # sqlx migrations
│   │   └── src\
│   │       └── lib.rs            # Connection stubs
│   ├── wallet\                   # Wallet management
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   ├── detection\                # URL → MintConfig
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   ├── gas-oracle\               # Gas strategy
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   ├── mempool\                  # Mempool monitor
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   ├── tx-pipeline\              # Transaction submission
│   │   ├── Cargo.toml
│   │   └── src\
│   │       └── lib.rs            # Trait stubs
│   └── api\                      # REST + WebSocket
│       ├── Cargo.toml
│       └── src\
│           └── lib.rs            # Axum app stub
├── frontend\
│   ├── package.json
│   ├── tsconfig.json
│   ├── next.config.ts
│   ├── tailwind.config.ts
│   ├── app\
│   │   ├── layout.tsx
│   │   └── page.tsx              # Placeholder: "MasterMint Dashboard"
│   ├── components\
│   │   └── ui\                   # shadcn/ui components
│   └── lib\
│       └── utils.ts
└── docs\
    ├── superpowers\
    │   └── specs\
    │       └── 2026-05-17-phase-0-setup-design.md  # This file
    └── [00-15 existing spec files]
```

## Dependencies

### Rust Workspace (`Cargo.toml`)

```toml
[workspace]
members = [
    "crates/bot-node",
    "crates/core",
    "crates/rpc",
    "crates/store",
    "crates/wallet",
    "crates/detection",
    "crates/gas-oracle",
    "crates/mempool",
    "crates/tx-pipeline",
    "crates/api",
]
resolver = "2"

[workspace.dependencies]
# Async runtime
tokio = { version = "1", features = ["full"] }

# Ethereum
alloy = { version = "0.7", features = ["full"] }

# Web framework
axum = { version = "0.7", features = ["ws"] }
tower = "0.5"
tower-http = { version = "0.6", features = ["cors", "trace"] }

# Database
sqlx = { version = "0.8", features = ["postgres", "runtime-tokio", "migrate"] }
redis = { version = "0.27", features = ["tokio-comp", "connection-manager"] }

# Serialization
serde = { version = "1", features = ["derive"] }
serde_json = "1"

# Error handling
anyhow = "1"
thiserror = "1"

# Observability
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["json", "env-filter"] }

# Utilities
uuid = { version = "1", features = ["v4", "serde"] }
chrono = { version = "0.4", features = ["serde"] }
```

### Frontend (`package.json`)

```json
{
  "name": "mastermint-frontend",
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
    "next": "^15.0.0",
    "react": "^19.0.0",
    "react-dom": "^19.0.0",
    "@tanstack/react-query": "^5.0.0",
    "zustand": "^5.0.0",
    "tailwindcss": "^4.0.0"
  },
  "devDependencies": {
    "@types/node": "^22.0.0",
    "@types/react": "^19.0.0",
    "@types/react-dom": "^19.0.0",
    "typescript": "^5.6.0"
  }
}
```

## Docker Environment

`docker-compose.yml`:

```yaml
version: "3.8"

services:
  redis:
    image: redis:7-alpine
    ports:
      - "6379:6379"
    volumes:
      - redis-data:/data
    command: redis-server --appendonly yes
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 5

  postgres:
    image: postgres:16-alpine
    environment:
      POSTGRES_DB: mintbot
      POSTGRES_USER: mintbot
      POSTGRES_PASSWORD: dev_password_change_in_prod
    ports:
      - "5432:5432"
    volumes:
      - postgres-data:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U mintbot"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  redis-data:
  postgres-data:
```

## Configuration

`.env.example`:

```bash
# Database
DATABASE_URL=postgresql://mintbot:dev_password_change_in_prod@localhost:5432/mintbot
REDIS_URL=redis://localhost:6379

# API
API_HOST=127.0.0.1
API_PORT=8080
API_AUTH_TOKEN=your_secret_token_here

# RPC Providers (testnet for dev)
CHAIN_ID=11155111  # Sepolia testnet
ALCHEMY_API_KEY=your_alchemy_key
ETHERSCAN_API_KEY=your_etherscan_key

# Flashbots (optional, for later phases)
FLASHBOTS_AUTH_KEY=

# Frontend
NEXT_PUBLIC_API_URL=http://localhost:8080

# Observability (optional)
RUST_LOG=info,mintbot=debug
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4317
```

## CI/CD Pipeline

`.github/workflows/ci.yml`:

```yaml
name: CI

on:
  push:
    branches: [main, dev]
  pull_request:
    branches: [main, dev]

jobs:
  rust:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      
      - name: Format check
        run: cargo fmt --all --check
      
      - name: Clippy
        run: cargo clippy --workspace --all-targets -- -D warnings
      
      - name: Test
        run: cargo test --workspace

  frontend:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: pnpm/action-setup@v4
        with:
          version: 10
      - uses: actions/setup-node@v4
        with:
          node-version: 25
          cache: pnpm
          cache-dependency-path: frontend/pnpm-lock.yaml
      
      - name: Install dependencies
        working-directory: frontend
        run: pnpm install --frozen-lockfile
      
      - name: Type check
        working-directory: frontend
        run: pnpm typecheck
      
      - name: Build
        working-directory: frontend
        run: pnpm build
```

## Pre-commit Hooks

`lefthook.yml`:

```yaml
pre-commit:
  parallel: true
  commands:
    rust-fmt:
      glob: "*.rs"
      run: cargo fmt --all
    
    rust-clippy:
      glob: "*.rs"
      run: cargo clippy --workspace --all-targets -- -D warnings

pre-push:
  commands:
    rust-test:
      run: cargo test --workspace
```

## Success Criteria

Phase 0 is complete when:

1. ✅ **Project structure exists** — all directories and placeholder files created
2. ✅ **Frontend runs** — `cd frontend && pnpm dev` starts Next.js dev server on port 3000
3. ✅ **Docker environment works** — `docker compose up -d` starts Redis + Postgres with health checks passing
4. ✅ **Configuration documented** — `.env.example` contains all required variables with comments
5. ✅ **CI configured** — `.github/workflows/ci.yml` exists and would run (even if Rust steps blocked locally)
6. ✅ **Pre-commit hooks configured** — `lefthook.yml` exists
7. ✅ **Project guide exists** — `CLAUDE.md` created per `docs/15-CLAUDE-CODE-WORKFLOW.md`
8. ⚠️ **Rust build blocked** — `cargo build --workspace` will fail until Rust toolchain installed (documented in README)

**Verification steps:**
```bash
# Frontend
cd frontend
pnpm install
pnpm dev          # Should start on localhost:3000

# Docker
docker compose up -d
docker compose ps  # Both services healthy

# Rust (will fail without toolchain, expected)
cargo build --workspace  # Document this is blocked
```

## Out of Scope

Phase 0 explicitly does NOT include:
- Any bot logic or mint detection
- Real API endpoints beyond health check
- Wallet keystore loading or transaction signing
- RPC provider connections
- Redis/Postgres schema or data operations
- Frontend components beyond placeholder
- Authentication or authorization
- Observability stack (Grafana, Prometheus, etc.)

## Next Steps

After Phase 0 completion:
1. User installs Rust toolchain: `winget install Rustlang.Rustup` or via rustup.rs
2. Verify Rust build: `cargo build --workspace` succeeds
3. Proceed to Phase 1 (Core Skeleton) per `docs/14-ROADMAP.md`
4. Phase 1 will implement basic types, RPC connection, and "block N" logging

## Notes

- This design follows `docs/02-PROJECT-STRUCTURE.md` exactly
- All placeholder crates compile but do nothing
- Frontend is minimal but follows Next.js 15 App Router conventions
- Docker Compose uses dev-friendly defaults (not production-ready)
- CI pipeline is complete but Rust jobs will fail until toolchain available
- `.env.example` uses Sepolia testnet to avoid mainnet risk during development
