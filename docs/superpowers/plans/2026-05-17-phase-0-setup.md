# Phase 0 Setup Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Create MasterMint foundation: Rust workspace skeleton, Next.js frontend scaffold, Docker dev services, env template, CI, hooks, and project guide.

**Architecture:** Monorepo with Rust backend crates under `crates/` and Next.js frontend under `frontend/`. Phase 0 creates compile-ready boundaries only; no bot logic, no wallet logic, no mainnet connectivity. Redis and Postgres run locally via Docker Compose for later phases.

**Tech Stack:** Rust workspace, Tokio, Axum, Alloy, SQLx, Redis, Next.js 15, React 19, TypeScript, Tailwind, Docker Compose, GitHub Actions, Lefthook.

---

## Scope Check

This plan implements only approved Phase 0 setup from `docs/superpowers/specs/2026-05-17-phase-0-setup-design.md`. Full MasterMint has 12 phases; this plan does not implement detection, mempool monitoring, gas strategy, wallet management, transaction submission, or production deployment.

Current directory `A:\MasterMint` is not a git repository. Commit steps are omitted intentionally. If git is initialized later, commit after each task with conventional commit messages.

Rust toolchain is not installed in this environment. Rust files will be created, but local `cargo build` verification is expected to be blocked until Rust is installed.

---

## File Structure Map

### Root files

- `Cargo.toml` — workspace root and shared dependencies.
- `rust-toolchain.toml` — pins Rust stable toolchain and components.
- `.env.example` — non-secret config template for local development.
- `docker-compose.yml` — Redis + Postgres local services.
- `lefthook.yml` — pre-commit/pre-push commands.
- `CLAUDE.md` — short project guide for future Claude Code sessions.

### Backend crates

- `crates/bot-node/` — executable entrypoint.
- `crates/core/` — shared domain types and errors.
- `crates/rpc/` — RPC provider boundary.
- `crates/store/` — Redis/Postgres storage boundary and migrations folder.
- `crates/wallet/` — wallet boundary.
- `crates/detection/` — URL analysis boundary.
- `crates/gas-oracle/` — gas strategy boundary.
- `crates/mempool/` — mempool monitor boundary.
- `crates/tx-pipeline/` — transaction pipeline boundary.
- `crates/api/` — Axum API boundary.

### Frontend

- `frontend/package.json` — frontend scripts and dependencies.
- `frontend/tsconfig.json` — strict TypeScript config.
- `frontend/next.config.ts` — Next.js config.
- `frontend/postcss.config.mjs` — Tailwind v4 PostCSS config.
- `frontend/app/layout.tsx` — root layout.
- `frontend/app/page.tsx` — placeholder dashboard.
- `frontend/app/globals.css` — minimal styles.
- `frontend/lib/utils.ts` — class name utility.

### CI

- `.github/workflows/ci.yml` — Rust and frontend checks.

---

## Task 1: Root Workspace Files

**Files:**
- Create: `Cargo.toml`
- Create: `rust-toolchain.toml`
- Create: `.env.example`
- Create: `docker-compose.yml`
- Create: `lefthook.yml`
- Create: `CLAUDE.md`

- [ ] **Step 1: Create root `Cargo.toml`**

Create `A:\MasterMint\Cargo.toml`:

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

[workspace.package]
edition = "2021"
license = "MIT"
publish = false

[workspace.dependencies]
anyhow = "1"
async-trait = "0.1"
axum = { version = "0.7", features = ["ws"] }
chrono = { version = "0.4", features = ["serde"] }
redis = { version = "0.27", features = ["tokio-comp", "connection-manager"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
sqlx = { version = "0.8", features = ["postgres", "runtime-tokio", "migrate", "uuid", "chrono"] }
thiserror = "1"
tokio = { version = "1", features = ["full"] }
tower = "0.5"
tower-http = { version = "0.6", features = ["cors", "trace"] }
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["json", "env-filter"] }
uuid = { version = "1", features = ["v4", "serde"] }
```

- [ ] **Step 2: Create `rust-toolchain.toml`**

Create `A:\MasterMint\rust-toolchain.toml`:

```toml
[toolchain]
channel = "stable"
components = ["rustfmt", "clippy"]
profile = "minimal"
```

- [ ] **Step 3: Create `.env.example`**

Create `A:\MasterMint\.env.example`:

```bash
# Database
DATABASE_URL=postgresql://mintbot:dev_password_change_in_prod@localhost:5432/mintbot
REDIS_URL=redis://localhost:6379

# API
API_HOST=127.0.0.1
API_PORT=8080
API_AUTH_TOKEN=replace_with_local_dev_token

# RPC Providers (Sepolia for development)
CHAIN_ID=11155111
ALCHEMY_API_KEY=replace_with_alchemy_key
ETHERSCAN_API_KEY=replace_with_etherscan_key

# Private order flow (later phases)
FLASHBOTS_AUTH_KEY=

# Frontend
NEXT_PUBLIC_API_URL=http://localhost:8080

# Observability
RUST_LOG=info,mastermint=debug
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4317
```

- [ ] **Step 4: Create `docker-compose.yml`**

Create `A:\MasterMint\docker-compose.yml`:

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

- [ ] **Step 5: Create `lefthook.yml`**

Create `A:\MasterMint\lefthook.yml`:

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
    frontend-typecheck:
      root: frontend
      glob: "*.{ts,tsx}"
      run: pnpm typecheck

pre-push:
  commands:
    rust-test:
      run: cargo test --workspace
    frontend-build:
      root: frontend
      run: pnpm build
```

- [ ] **Step 6: Create project `CLAUDE.md`**

Create `A:\MasterMint\CLAUDE.md`:

```markdown
# Project: MasterMint NFT Mint Bot

## Context Files

Read on demand, not all at once:

- `docs/00-README.md` — Overview
- `docs/01-ARCHITECTURE.md` — System design
- `docs/02-PROJECT-STRUCTURE.md` — Folder layout
- `docs/14-ROADMAP.md` — Phase plan
- `docs/15-CLAUDE-CODE-WORKFLOW.md` — Claude Code workflow
- Subsystem specs: `docs/03` through `docs/13`

## Current Phase

Phase 0: Setup foundation.

## Build Commands

- `cargo build --workspace`
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cd frontend && pnpm dev`
- `docker compose up -d`

## Conventions

- Rust 2021 edition.
- `tracing::instrument` on async cross-boundary functions in later phases.
- `thiserror` for typed errors, `anyhow` only at binary/API boundaries.
- No `.unwrap()` in non-test Rust code.
- No `unsafe` blocks.
- No private keys, mnemonics, or API tokens in source files.

## Current Environment Note

Rust toolchain is not installed in this environment yet. Rust verification commands are blocked until `cargo`, `rustc`, and `rustup` are available.
```

- [ ] **Step 7: Verify root files**

Run:

```bash
rtk ls "A:\MasterMint"
```

Expected: root contains `Cargo.toml`, `rust-toolchain.toml`, `.env.example`, `docker-compose.yml`, `lefthook.yml`, `CLAUDE.md`, `docs`, and eventually `crates`, `frontend`, `.github` after later tasks.

---

## Task 2: Rust Crate Skeletons

**Files:**
- Create: `crates/bot-node/Cargo.toml`, `crates/bot-node/src/main.rs`
- Create: `crates/core/Cargo.toml`, `crates/core/src/lib.rs`
- Create: `crates/rpc/Cargo.toml`, `crates/rpc/src/lib.rs`
- Create: `crates/store/Cargo.toml`, `crates/store/src/lib.rs`, `crates/store/migrations/`
- Create: `crates/wallet/Cargo.toml`, `crates/wallet/src/lib.rs`
- Create: `crates/detection/Cargo.toml`, `crates/detection/src/lib.rs`
- Create: `crates/gas-oracle/Cargo.toml`, `crates/gas-oracle/src/lib.rs`
- Create: `crates/mempool/Cargo.toml`, `crates/mempool/src/lib.rs`
- Create: `crates/tx-pipeline/Cargo.toml`, `crates/tx-pipeline/src/lib.rs`
- Create: `crates/api/Cargo.toml`, `crates/api/src/lib.rs`

- [ ] **Step 1: Create all crate directories**

Run:

```bash
mkdir crates crates\bot-node crates\bot-node\src crates\core crates\core\src crates\rpc crates\rpc\src crates\store crates\store\src crates\store\migrations crates\wallet crates\wallet\src crates\detection crates\detection\src crates\gas-oracle crates\gas-oracle\src crates\mempool crates\mempool\src crates\tx-pipeline crates\tx-pipeline\src crates\api crates\api\src
```

- [ ] **Step 2: Create `crates/bot-node/Cargo.toml`**

```toml
[package]
name = "bot-node"
version = "0.1.0"
edition.workspace = true

[dependencies]
tokio = { workspace = true }
tracing = { workspace = true }
tracing-subscriber = { workspace = true }
anyhow = { workspace = true }
```

- [ ] **Step 3: Create `crates/bot-node/src/main.rs`**

```rust
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    info!("MasterMint bot-node starting (Phase 0 placeholder)");
    Ok(())
}
```

- [ ] **Step 4: Create `crates/core/Cargo.toml`**

```toml
[package]
name = "core"
version = "0.1.0"
edition.workspace = true

[dependencies]
serde = { workspace = true }
uuid = { workspace = true }
thiserror = { workspace = true }
```

- [ ] **Step 5: Create `crates/core/src/lib.rs`**

```rust
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintTarget {
    pub id: Uuid,
    pub label: String,
    pub status: TargetStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum TargetStatus {
    Draft,
    Armed,
    Triggered,
    Submitting,
    Confirmed,
    Failed,
    Archived,
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("Invalid target state transition")]
    InvalidTransition,
}
```

- [ ] **Step 6: Create `crates/rpc/Cargo.toml`**

```toml
[package]
name = "rpc"
version = "0.1.0"
edition.workspace = true

[dependencies]
async-trait = { workspace = true }
anyhow = { workspace = true }
```

- [ ] **Step 7: Create `crates/rpc/src/lib.rs`**

```rust
use async_trait::async_trait;

#[async_trait]
pub trait RpcProvider {
    async fn get_block_number(&self) -> anyhow::Result<u64>;
}
```

- [ ] **Step 8: Create `crates/store/Cargo.toml`**

```toml
[package]
name = "store"
version = "0.1.0"
edition.workspace = true

[dependencies]
sqlx = { workspace = true }
redis = { workspace = true }
anyhow = { workspace = true }
```

- [ ] **Step 9: Create `crates/store/src/lib.rs`**

```rust
pub struct RedisPool;
pub struct PgPool;
```

- [ ] **Step 10: Create `crates/wallet/Cargo.toml`**

```toml
[package]
name = "wallet"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
```

- [ ] **Step 11: Create `crates/wallet/src/lib.rs`**

```rust
pub struct WalletManager;
```

- [ ] **Step 12: Create `crates/detection/Cargo.toml`**

```toml
[package]
name = "detection"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
```

- [ ] **Step 13: Create `crates/detection/src/lib.rs`**

```rust
pub struct DetectionEngine;
```

- [ ] **Step 14: Create `crates/gas-oracle/Cargo.toml`**

```toml
[package]
name = "gas-oracle"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
```

- [ ] **Step 15: Create `crates/gas-oracle/src/lib.rs`**

```rust
pub struct GasOracle;
```

- [ ] **Step 16: Create `crates/mempool/Cargo.toml`**

```toml
[package]
name = "mempool"
version = "0.1.0"
edition.workspace = true

[dependencies]
tokio = { workspace = true }
anyhow = { workspace = true }
```

- [ ] **Step 17: Create `crates/mempool/src/lib.rs`**

```rust
pub struct MempoolMonitor;
```

- [ ] **Step 18: Create `crates/tx-pipeline/Cargo.toml`**

```toml
[package]
name = "tx-pipeline"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
```

- [ ] **Step 19: Create `crates/tx-pipeline/src/lib.rs`**

```rust
pub struct TxPipeline;
```

- [ ] **Step 20: Create `crates/api/Cargo.toml`**

```toml
[package]
name = "api"
version = "0.1.0"
edition.workspace = true

[dependencies]
axum = { workspace = true }
tokio = { workspace = true }
anyhow = { workspace = true }
```

- [ ] **Step 21: Create `crates/api/src/lib.rs`**

```rust
use axum::{routing::get, Router};

pub fn app() -> Router {
    Router::new().route("/health", get(health))
}

async fn health() -> &'static str {
    "ok"
}
```

- [ ] **Step 22: Verify crate structure**

Run:

```bash
rtk ls crates
```

Expected: 10 subdirectories (bot-node, core, rpc, store, wallet, detection, gas-oracle, mempool, tx-pipeline, api), each containing Cargo.toml and src/.

---

## Task 3: Frontend Scaffold

**Files:**
- Create: `frontend/package.json`
- Create: `frontend/tsconfig.json`
- Create: `frontend/next.config.ts`
- Create: `frontend/postcss.config.mjs`
- Create: `frontend/app/layout.tsx`
- Create: `frontend/app/page.tsx`
- Create: `frontend/app/globals.css`
- Create: `frontend/lib/utils.ts`

- [ ] **Step 1: Create frontend directories**

Run:

```bash
mkdir frontend frontend\app frontend\lib
```

- [ ] **Step 2: Create `frontend/package.json`**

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
    "@tanstack/react-query": "^5.80.0",
    "clsx": "^2.1.1",
    "next": "^15.3.2",
    "react": "^19.1.0",
    "react-dom": "^19.1.0",
    "tailwind-merge": "^3.3.0",
    "tailwindcss": "^4.1.7",
    "zustand": "^5.0.5"
  },
  "devDependencies": {
    "@tailwindcss/postcss": "^4.1.7",
    "@types/node": "^22.15.18",
    "@types/react": "^19.1.4",
    "@types/react-dom": "^19.1.5",
    "typescript": "^5.8.3"
  }
}
```

- [ ] **Step 3: Create `frontend/tsconfig.json`**

```json
{
  "compilerOptions": {
    "target": "ES2017",
    "lib": ["dom", "dom.iterable", "esnext"],
    "allowJs": false,
    "skipLibCheck": true,
    "strict": true,
    "noEmit": true,
    "esModuleInterop": true,
    "module": "esnext",
    "moduleResolution": "bundler",
    "resolveJsonModule": true,
    "isolatedModules": true,
    "jsx": "preserve",
    "incremental": true,
    "plugins": [
      {
        "name": "next"
      }
    ],
    "paths": {
      "@/*": ["./*"]
    }
  },
  "include": ["next-env.d.ts", "**/*.ts", "**/*.tsx", ".next/types/**/*.ts"],
  "exclude": ["node_modules"]
}
```

- [ ] **Step 4: Create `frontend/next.config.ts`**

```ts
import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  reactStrictMode: true,
};

export default nextConfig;
```

- [ ] **Step 5: Create `frontend/postcss.config.mjs`**

```js
const config = {
  plugins: {
    "@tailwindcss/postcss": {},
  },
};

export default config;
```

- [ ] **Step 6: Create `frontend/app/globals.css`**

```css
@import "tailwindcss";

:root {
  --background: #080b12;
  --foreground: #eef4ff;
  --muted: #7d8aa3;
  --surface: #101624;
  --accent: #72f7c7;
  --danger: #ff6b6b;
}

* {
  box-sizing: border-box;
}

body {
  margin: 0;
  background: radial-gradient(circle at top left, #162033 0, var(--background) 42%);
  color: var(--foreground);
  font-family: Arial, Helvetica, sans-serif;
}

a {
  color: inherit;
  text-decoration: none;
}
```

- [ ] **Step 7: Create `frontend/app/layout.tsx`**

```tsx
import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "MasterMint",
  description: "Operator dashboard for MasterMint NFT mint bot",
};

export default function RootLayout({ children }: Readonly<{ children: React.ReactNode }>) {
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
```

- [ ] **Step 8: Create `frontend/app/page.tsx`**

```tsx
const setupItems = [
  "Rust workspace skeleton",
  "Next.js dashboard scaffold",
  "Redis + Postgres Docker services",
  "Phase 0 configuration files",
];

export default function Home() {
  return (
    <main className="min-h-screen px-6 py-10 sm:px-10 lg:px-16">
      <section className="mx-auto flex max-w-5xl flex-col gap-8">
        <div className="rounded-3xl border border-white/10 bg-white/5 p-8 shadow-2xl shadow-black/30 backdrop-blur">
          <p className="text-sm uppercase tracking-[0.35em] text-[var(--accent)]">MasterMint</p>
          <h1 className="mt-4 max-w-3xl text-5xl font-semibold tracking-tight sm:text-7xl">
            Phase 0 foundation online.
          </h1>
          <p className="mt-6 max-w-2xl text-lg leading-8 text-[var(--muted)]">
            This placeholder confirms the frontend scaffold is ready. Bot logic starts in Phase 1 after Rust toolchain verification.
          </p>
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          {setupItems.map((item) => (
            <div key={item} className="rounded-2xl border border-white/10 bg-[var(--surface)] p-5">
              <p className="text-sm text-[var(--muted)]">Ready</p>
              <p className="mt-2 text-xl font-medium">{item}</p>
            </div>
          ))}
        </div>
      </section>
    </main>
  );
}
```

- [ ] **Step 9: Create `frontend/lib/utils.ts`**

```ts
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}
```

- [ ] **Step 10: Install frontend dependencies**

Run:

```bash
rtk pnpm --dir frontend install
```

Expected: `frontend/pnpm-lock.yaml` created and dependencies installed.

- [ ] **Step 11: Type-check frontend**

Run:

```bash
rtk pnpm --dir frontend typecheck
```

Expected: PASS with no TypeScript errors.

- [ ] **Step 12: Build frontend**

Run:

```bash
rtk pnpm --dir frontend build
```

Expected: PASS and Next.js production build completes.

---

## Task 4: CI Workflow

**Files:**
- Create: `.github/workflows/ci.yml`

- [ ] **Step 1: Create CI directory**

Run:

```bash
mkdir .github .github\workflows
```

- [ ] **Step 2: Create `.github/workflows/ci.yml`**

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
        with:
          components: rustfmt, clippy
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

- [ ] **Step 3: Verify CI file exists**

Run:

```bash
rtk ls ".github\workflows"
```

Expected: `ci.yml` listed.

---

## Task 5: Local Verification

**Files:**
- Verify: all Phase 0 files

- [ ] **Step 1: Verify project tree**

Run:

```bash
rtk ls "A:\MasterMint"
```

Expected: root shows `Cargo.toml`, `rust-toolchain.toml`, `.env.example`, `docker-compose.yml`, `lefthook.yml`, `CLAUDE.md`, `crates`, `frontend`, `.github`, `docs`.

- [ ] **Step 2: Verify Docker services**

Run:

```bash
rtk docker compose up -d
```

Expected: Redis and Postgres containers start.

- [ ] **Step 3: Check Docker service status**

Run:

```bash
rtk docker compose ps
```

Expected: `redis` and `postgres` show healthy or running.

- [ ] **Step 4: Verify frontend typecheck**

Run:

```bash
rtk pnpm --dir frontend typecheck
```

Expected: PASS with no TypeScript errors.

- [ ] **Step 5: Verify frontend build**

Run:

```bash
rtk pnpm --dir frontend build
```

Expected: PASS.

- [ ] **Step 6: Confirm Rust toolchain blocker**

Run:

```bash
rtk cargo build --workspace
```

Expected in current environment: command fails because `cargo` is not installed. This is accepted for Phase 0 and documented in `CLAUDE.md` and the design spec.

- [ ] **Step 7: If Rust becomes available, verify Rust workspace**

Run after installing Rust:

```bash
rtk cargo fmt --all --check && rtk cargo clippy --workspace --all-targets -- -D warnings && rtk cargo test --workspace
```

Expected after Rust install: all commands pass.

---

## Self-Review

### Spec coverage

- Project structure: covered by Task 1, Task 2, Task 3, Task 4.
- Cargo workspace: covered by Task 1 and Task 2.
- Next.js frontend scaffold: covered by Task 3.
- Docker Redis/Postgres: covered by Task 1 and Task 5.
- `.env.example`: covered by Task 1.
- CI/CD: covered by Task 4.
- Lefthook: covered by Task 1.
- `CLAUDE.md`: covered by Task 1.
- Rust toolchain blocker: covered by Scope Check and Task 5.

### Placeholder scan

Intentional placeholder values exist only in `.env.example` and are named `replace_with_*`. No `TBD`, `TODO`, or undefined future work appears in implementation steps.

### Type consistency

Rust crate names match workspace members. Frontend imports match package dependencies. `cn()` uses `clsx` and `tailwind-merge`, both declared in `frontend/package.json`.

---

## Execution Handoff

Plan complete and saved to `docs/superpowers/plans/2026-05-17-phase-0-setup.md`.

Two execution options:

1. **Subagent-Driven (recommended)** — dispatch fresh subagent per task, review between tasks, fast iteration.
2. **Inline Execution** — execute tasks in this session using executing-plans, batch execution with checkpoints.

Recommended for this Phase 0 scaffold: **Inline Execution**, because tasks are mostly deterministic file creation and local verification.
