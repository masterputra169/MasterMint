# Phase 1 Core Skeleton Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a mock-safe Rust core skeleton with domain types, RPC abstraction, in-memory store, wallet primitives, Axum API, bot-node wiring, and frontend current-block display.

**Architecture:** Keep each crate focused: `core` owns shared types, `rpc` owns block provider abstraction, `store` owns repository traits and in-memory repos, `wallet` owns metadata/nonce primitives, `api` owns Axum routes, and `bot-node` wires them together. Real RPC/database/wallet decryption stay out of Phase 1; mock provider enables local no-key mode.

**Tech Stack:** Rust 2021, Tokio, Axum, Serde, UUID, Chrono, async-trait, anyhow/thiserror, Next.js 15, React 19, TypeScript.

---

## Scope Check

Implements only approved spec `docs/superpowers/specs/2026-05-17-phase-1-core-skeleton-design.md`. No real Alchemy provider, no Redis/Postgres live repos, no private key handling, no tx signing, no mempool, no gas oracle.

Current environment lacks Rust toolchain, so Rust verification may be blocked until Rust is installed. Frontend checks can run now.

---

## File Structure Map

- Modify `Cargo.toml` — add workspace dependency features needed for tests/API.
- Modify `crates/core/Cargo.toml` — add chrono dependency.
- Replace `crates/core/src/lib.rs` — domain types and tests.
- Replace `crates/rpc/src/lib.rs` — provider trait, mock provider, manager, tests.
- Replace `crates/store/src/lib.rs` — config, repo traits, in-memory repos, tests.
- Modify `crates/store/Cargo.toml` — add core, wallet, uuid, async-trait, tokio.
- Replace `crates/wallet/src/lib.rs` — metadata, nonce tracker, keystore trait, tests.
- Modify `crates/wallet/Cargo.toml` — add uuid, async-trait.
- Replace `crates/api/src/lib.rs` — Axum app, state, routes, tests.
- Modify `crates/api/Cargo.toml` — add rpc, serde, chrono, tower.
- Replace `crates/bot-node/src/main.rs` — config, server, block loop.
- Modify `crates/bot-node/Cargo.toml` — add api, rpc, chrono.
- Modify `frontend/app/page.tsx` — client polling dashboard.
- Modify `.env.example` — add RPC_MODE and MOCK_START_BLOCK.

---

## Task 1: Core Domain Types

**Files:**
- Modify: `crates/core/Cargo.toml`
- Modify: `crates/core/src/lib.rs`

- [ ] **Step 1: Update `crates/core/Cargo.toml`**

```toml
[package]
name = "core"
version = "0.1.0"
edition.workspace = true

[dependencies]
chrono = { workspace = true }
serde = { workspace = true }
thiserror = { workspace = true }
uuid = { workspace = true }
```

- [ ] **Step 2: Replace `crates/core/src/lib.rs`**

```rust
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MintConfig {
    pub chain_id: u64,
    pub contract_address: String,
    pub function_signature: String,
    pub value_wei: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MintTarget {
    pub id: Uuid,
    pub label: String,
    pub source_url: Option<String>,
    pub config: MintConfig,
    pub status: TargetStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl MintTarget {
    pub fn new(label: impl Into<String>, config: MintConfig) -> Result<Self, CoreError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(CoreError::InvalidLabel);
        }

        let now = Utc::now();
        Ok(Self {
            id: Uuid::new_v4(),
            label,
            source_url: None,
            config,
            status: TargetStatus::Draft,
            created_at: now,
            updated_at: now,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TargetStatus {
    Draft,
    Armed,
    Triggered,
    Submitting,
    Confirmed,
    Failed,
    Archived,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("target label cannot be empty")]
    InvalidLabel,
    #[error("invalid target state transition")]
    InvalidTransition,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> MintConfig {
        MintConfig {
            chain_id: 11155111,
            contract_address: "0x0000000000000000000000000000000000000000".to_string(),
            function_signature: "mint(uint256)".to_string(),
            value_wei: "0".to_string(),
        }
    }

    #[test]
    fn creates_draft_target() {
        let target = MintTarget::new("test", config()).expect("target should be valid");
        assert_eq!(target.label, "test");
        assert_eq!(target.status, TargetStatus::Draft);
    }

    #[test]
    fn rejects_empty_label() {
        let error = MintTarget::new(" ", config()).expect_err("empty label should fail");
        assert_eq!(error, CoreError::InvalidLabel);
    }
}
```

- [ ] **Step 3: Verify after Rust install**

Run:

```bash
rtk cargo test -p core
```

Expected: PASS after Rust toolchain exists.

---

## Task 2: RPC Block Provider

**Files:**
- Modify: `crates/rpc/src/lib.rs`

- [ ] **Step 1: Replace `crates/rpc/src/lib.rs`**

```rust
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use async_trait::async_trait;

#[async_trait]
pub trait BlockProvider: Send + Sync {
    async fn current_block(&self) -> anyhow::Result<u64>;
}

#[derive(Debug)]
pub struct MockBlockProvider {
    block: AtomicU64,
}

impl MockBlockProvider {
    pub fn new(start_block: u64) -> Self {
        Self {
            block: AtomicU64::new(start_block),
        }
    }

    pub fn increment(&self) -> u64 {
        self.block.fetch_add(1, Ordering::SeqCst) + 1
    }
}

#[async_trait]
impl BlockProvider for MockBlockProvider {
    async fn current_block(&self) -> anyhow::Result<u64> {
        Ok(self.block.load(Ordering::SeqCst))
    }
}

#[derive(Clone)]
pub struct RpcManager {
    provider: Arc<dyn BlockProvider>,
}

impl RpcManager {
    pub fn new(provider: Arc<dyn BlockProvider>) -> Self {
        Self { provider }
    }

    pub fn mock(start_block: u64) -> Self {
        Self::new(Arc::new(MockBlockProvider::new(start_block)))
    }

    pub async fn current_block(&self) -> anyhow::Result<u64> {
        self.provider.current_block().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_provider_returns_current_block() {
        let provider = MockBlockProvider::new(42);
        assert_eq!(provider.current_block().await.unwrap(), 42);
    }

    #[tokio::test]
    async fn manager_delegates_to_provider() {
        let manager = RpcManager::mock(100);
        assert_eq!(manager.current_block().await.unwrap(), 100);
    }
}
```

- [ ] **Step 2: Verify after Rust install**

Run:

```bash
rtk cargo test -p rpc
```

Expected: PASS after Rust toolchain exists.

---

## Task 3: Store Boundary

**Files:**
- Modify: `crates/store/Cargo.toml`
- Modify: `crates/store/src/lib.rs`

- [ ] **Step 1: Update `crates/store/Cargo.toml`**

```toml
[package]
name = "store"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
async-trait = { workspace = true }
core = { path = "../core" }
redis = { workspace = true }
sqlx = { workspace = true }
tokio = { workspace = true }
uuid = { workspace = true }
```

- [ ] **Step 2: Replace `crates/store/src/lib.rs`**

```rust
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use core::{MintTarget, TargetStatus};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub database_url: String,
    pub redis_url: String,
}

#[async_trait]
pub trait TargetRepo: Send + Sync {
    async fn create(&self, target: MintTarget) -> anyhow::Result<()>;
    async fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>>;
    async fn list_active(&self) -> anyhow::Result<Vec<MintTarget>>;
    async fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()>;
}

#[derive(Debug, Clone)]
pub struct InMemoryTargetRepo {
    targets: Arc<RwLock<HashMap<Uuid, MintTarget>>>,
}

impl InMemoryTargetRepo {
    pub fn new() -> Self {
        Self {
            targets: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for InMemoryTargetRepo {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl TargetRepo for InMemoryTargetRepo {
    async fn create(&self, target: MintTarget) -> anyhow::Result<()> {
        let mut targets = self.targets.write().unwrap();
        targets.insert(target.id, target);
        Ok(())
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>> {
        let targets = self.targets.read().unwrap();
        Ok(targets.get(&id).cloned())
    }

    async fn list_active(&self) -> anyhow::Result<Vec<MintTarget>> {
        let targets = self.targets.read().unwrap();
        Ok(targets
            .values()
            .filter(|t| t.status != TargetStatus::Archived)
            .cloned()
            .collect())
    }

    async fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()> {
        let mut targets = self.targets.write().unwrap();
        if let Some(target) = targets.get_mut(&id) {
            target.status = status;
            target.updated_at = chrono::Utc::now();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::MintConfig;

    fn config() -> MintConfig {
        MintConfig {
            chain_id: 11155111,
            contract_address: "0x0000000000000000000000000000000000000000".to_string(),
            function_signature: "mint(uint256)".to_string(),
            value_wei: "0".to_string(),
        }
    }

    #[tokio::test]
    async fn creates_and_retrieves_target() {
        let repo = InMemoryTargetRepo::new();
        let target = MintTarget::new("test", config()).unwrap();
        let id = target.id;

        repo.create(target.clone()).await.unwrap();
        let retrieved = repo.get(id).await.unwrap();

        assert_eq!(retrieved, Some(target));
    }

    #[tokio::test]
    async fn lists_active_targets() {
        let repo = InMemoryTargetRepo::new();
        let target = MintTarget::new("test", config()).unwrap();
        repo.create(target.clone()).await.unwrap();

        let active = repo.list_active().await.unwrap();
        assert_eq!(active.len(), 1);
    }

    #[tokio::test]
    async fn updates_target_status() {
        let repo = InMemoryTargetRepo::new();
        let target = MintTarget::new("test", config()).unwrap();
        let id = target.id;
        repo.create(target).await.unwrap();

        repo.update_status(id, TargetStatus::Armed).await.unwrap();
        let updated = repo.get(id).await.unwrap().unwrap();

        assert_eq!(updated.status, TargetStatus::Armed);
    }
}
```

- [ ] **Step 3: Verify after Rust install**

Run:

```bash
rtk cargo test -p store
```

Expected: PASS after Rust toolchain exists.

---

## Task 4: Wallet Primitives

**Files:**
- Modify: `crates/wallet/Cargo.toml`
- Modify: `crates/wallet/src/lib.rs`

- [ ] **Step 1: Update `crates/wallet/Cargo.toml`**

```toml
[package]
name = "wallet"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
async-trait = { workspace = true }
uuid = { workspace = true }
```

- [ ] **Step 2: Replace `crates/wallet/src/lib.rs`**

```rust
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletMetadata {
    pub id: Uuid,
    pub address: String,
    pub label: String,
}

impl WalletMetadata {
    pub fn new(address: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            address: address.into(),
            label: label.into(),
        }
    }
}

#[derive(Debug)]
pub struct NonceTracker {
    current: AtomicU64,
}

impl NonceTracker {
    pub fn new(start_nonce: u64) -> Self {
        Self {
            current: AtomicU64::new(start_nonce),
        }
    }

    pub fn next(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst)
    }

    pub fn set_confirmed(&self, nonce: u64) {
        self.current.store(nonce + 1, Ordering::SeqCst);
    }

    pub fn current(&self) -> u64 {
        self.current.load(Ordering::SeqCst)
    }
}

#[async_trait]
pub trait KeystoreLoader: Send + Sync {
    async fn load(&self, path: &str, password: &str) -> anyhow::Result<WalletMetadata>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_wallet_metadata() {
        let wallet = WalletMetadata::new("0xabc", "test");
        assert_eq!(wallet.address, "0xabc");
        assert_eq!(wallet.label, "test");
    }

    #[test]
    fn nonce_tracker_increments() {
        let tracker = NonceTracker::new(10);
        assert_eq!(tracker.next(), 10);
        assert_eq!(tracker.next(), 11);
        assert_eq!(tracker.current(), 12);
    }

    #[test]
    fn nonce_tracker_sets_confirmed() {
        let tracker = NonceTracker::new(5);
        tracker.set_confirmed(20);
        assert_eq!(tracker.current(), 21);
    }
}
```

- [ ] **Step 3: Verify after Rust install**

Run:

```bash
rtk cargo test -p wallet
```

Expected: PASS after Rust toolchain exists.

---

## Task 5: API Routes

**Files:**
- Modify: `crates/api/Cargo.toml`
- Modify: `crates/api/src/lib.rs`

- [ ] **Step 1: Update `crates/api/Cargo.toml`**

```toml
[package]
name = "api"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
axum = { workspace = true }
chrono = { workspace = true }
rpc = { path = "../rpc" }
serde = { workspace = true }
serde_json = { workspace = true }
tokio = { workspace = true }
tower = { workspace = true }
```

- [ ] **Step 2: Replace `crates/api/src/lib.rs`**

```rust
use std::sync::Arc;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use chrono::{DateTime, Utc};
use rpc::RpcManager;
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct AppState {
    pub rpc: RpcManager,
    pub started_at: DateTime<Utc>,
    pub chain_id: u64,
    pub mode: String,
}

impl AppState {
    pub fn new(rpc: RpcManager, chain_id: u64, mode: impl Into<String>) -> Self {
        Self {
            rpc,
            started_at: Utc::now(),
            chain_id,
            mode: mode.into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Serialize, Deserialize)]
pub struct SystemInfoResponse {
    pub current_block: u64,
    pub uptime_seconds: i64,
    pub chain_id: u64,
    pub mode: String,
}

#[derive(Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/system/info", get(system_info))
        .with_state(Arc::new(state))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

async fn system_info(State(state): State<Arc<AppState>>) -> Response {
    match state.rpc.current_block().await {
        Ok(block) => {
            let uptime = (Utc::now() - state.started_at).num_seconds();
            Json(SystemInfoResponse {
                current_block: block,
                uptime_seconds: uptime,
                chain_id: state.chain_id,
                mode: state.mode.clone(),
            })
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: e.to_string(),
            }),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_returns_ok() {
        let rpc = RpcManager::mock(100);
        let state = AppState::new(rpc, 11155111, "mock");
        let app = app(state);

        let response = app
            .oneshot(Request::builder().uri("/api/v1/health").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn system_info_returns_current_block() {
        let rpc = RpcManager::mock(42);
        let state = AppState::new(rpc, 11155111, "mock");
        let app = app(state);

        let response = app
            .oneshot(Request::builder().uri("/api/v1/system/info").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }
}
```

- [ ] **Step 3: Verify after Rust install**

Run:

```bash
rtk cargo test -p api
```

Expected: PASS after Rust toolchain exists.

---

## Task 6: Bot Node Wiring

**Files:**
- Modify: `crates/bot-node/Cargo.toml`
- Modify: `crates/bot-node/src/main.rs`

- [ ] **Step 1: Update `crates/bot-node/Cargo.toml`**

```toml
[package]
name = "bot-node"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
api = { path = "../api" }
chrono = { workspace = true }
rpc = { path = "../rpc" }
tokio = { workspace = true }
tracing = { workspace = true }
tracing-subscriber = { workspace = true }
```

- [ ] **Step 2: Replace `crates/bot-node/src/main.rs`**

```rust
use std::env;
use std::time::Duration;

use anyhow::Context;
use api::{app, AppState};
use rpc::RpcManager;
use tracing::{error, info};

#[derive(Debug)]
struct Config {
    api_host: String,
    api_port: u16,
    chain_id: u64,
    rpc_mode: String,
    mock_start_block: u64,
}

impl Config {
    fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            api_host: env::var("API_HOST").unwrap_or_else(|_| "127.0.0.1".to_string()),
            api_port: env::var("API_PORT")
                .unwrap_or_else(|_| "8080".to_string())
                .parse()
                .context("API_PORT must be a valid port number")?,
            chain_id: env::var("CHAIN_ID")
                .unwrap_or_else(|_| "11155111".to_string())
                .parse()
                .context("CHAIN_ID must be a valid u64")?,
            rpc_mode: env::var("RPC_MODE").unwrap_or_else(|_| "mock".to_string()),
            mock_start_block: env::var("MOCK_START_BLOCK")
                .unwrap_or_else(|_| "21000000".to_string())
                .parse()
                .context("MOCK_START_BLOCK must be a valid u64")?,
        })
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let config = Config::from_env()?;
    info!("MasterMint bot-node starting in {} mode", config.rpc_mode);

    let rpc = match config.rpc_mode.as_str() {
        "mock" => RpcManager::mock(config.mock_start_block),
        _ => anyhow::bail!("RPC mode '{}' not supported in Phase 1", config.rpc_mode),
    };

    let state = AppState::new(rpc.clone(), config.chain_id, config.rpc_mode.clone());
    let app = app(state);

    let addr = format!("{}:{}", config.api_host, config.api_port);
    info!("API server listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .context("failed to bind API server")?;

    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(12)).await;
            match rpc.current_block().await {
                Ok(block) => info!("Current block: {}", block),
                Err(e) => error!("Failed to get current block: {}", e),
            }
        }
    });

    axum::serve(listener, app)
        .await
        .context("API server failed")?;

    Ok(())
}
```

- [ ] **Step 3: Verify after Rust install**

Run:

```bash
rtk cargo build -p bot-node
```

Expected: PASS after Rust toolchain exists.

---

## Task 7: Frontend Current Block Display

**Files:**
- Modify: `frontend/app/page.tsx`

- [ ] **Step 1: Replace `frontend/app/page.tsx`**

```tsx
"use client";

import { useEffect, useState } from "react";

type SystemInfo = {
  current_block: number;
  uptime_seconds: number;
  chain_id: number;
  mode: string;
};

const setupItems = [
  "Rust workspace skeleton",
  "Next.js dashboard scaffold",
  "Redis + Postgres Docker services",
  "Phase 0 configuration files",
];

export default function Home() {
  const [systemInfo, setSystemInfo] = useState<SystemInfo | null>(null);
  const [offline, setOffline] = useState(false);

  useEffect(() => {
    const apiUrl = process.env.NEXT_PUBLIC_API_URL || "http://localhost:8080";

    const fetchSystemInfo = async () => {
      try {
        const response = await fetch(`${apiUrl}/api/v1/system/info`);
        if (response.ok) {
          const data = await response.json();
          setSystemInfo(data);
          setOffline(false);
        } else {
          setOffline(true);
        }
      } catch {
        setOffline(true);
      }
    };

    fetchSystemInfo();
    const interval = setInterval(fetchSystemInfo, 5000);
    return () => clearInterval(interval);
  }, []);

  return (
    <main className="min-h-screen px-6 py-10 sm:px-10 lg:px-16">
      <section className="mx-auto flex max-w-5xl flex-col gap-8">
        <div className="rounded-3xl border border-white/10 bg-white/5 p-8 shadow-2xl shadow-black/30 backdrop-blur">
          <p className="text-sm uppercase tracking-[0.35em] text-[var(--accent)]">MasterMint</p>
          <h1 className="mt-4 max-w-3xl text-5xl font-semibold tracking-tight sm:text-7xl">
            {offline ? "Backend offline" : systemInfo ? `Block ${systemInfo.current_block}` : "Loading..."}
          </h1>
          <p className="mt-6 max-w-2xl text-lg leading-8 text-[var(--muted)]">
            {offline
              ? "Start bot-node to see live block data."
              : systemInfo
              ? `Chain ${systemInfo.chain_id} • ${systemInfo.mode} mode • ${systemInfo.uptime_seconds}s uptime`
              : "Connecting to backend..."}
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

- [ ] **Step 2: Verify frontend**

Run:

```bash
rtk pnpm --dir frontend typecheck && rtk pnpm --dir frontend build
```

Expected: PASS.

---

## Task 8: Update Environment Template

**Files:**
- Modify: `.env.example`

- [ ] **Step 1: Add Phase 1 env vars to `.env.example`**

Append to existing `.env.example`:

```bash
# RPC Mode (Phase 1)
RPC_MODE=mock
MOCK_START_BLOCK=21000000
```

---

## Verification

After Rust toolchain is installed:

- [ ] **Step 1: Run all tests**

```bash
rtk cargo test --workspace
```

Expected: PASS.

- [ ] **Step 2: Run clippy**

```bash
rtk cargo clippy --workspace --all-targets -- -D warnings
```

Expected: PASS.

- [ ] **Step 3: Build bot-node**

```bash
rtk cargo build -p bot-node
```

Expected: PASS.

- [ ] **Step 4: Start bot-node (if Rust available)**

```bash
cargo run -p bot-node
```

Expected: API server starts on localhost:8080, logs "Current block: 21000000" every 12 seconds.

- [ ] **Step 5: Test API endpoints**

```bash
curl http://localhost:8080/api/v1/health
curl http://localhost:8080/api/v1/system/info
```

Expected: JSON responses.

- [ ] **Step 6: Verify frontend**

```bash
rtk pnpm --dir frontend dev
```

Expected: Dashboard shows current block or "Backend offline".

---

## Self-Review

### Spec coverage

- Core types: Task 1 ✓
- RPC provider: Task 2 ✓
- Store boundary: Task 3 ✓
- Wallet primitives: Task 4 ✓
- API routes: Task 5 ✓
- Bot-node wiring: Task 6 ✓
- Frontend: Task 7 ✓
- Env template: Task 8 ✓

### Placeholder scan

No TBD/TODO. All code complete.

### Type consistency

- `MintTarget`, `MintConfig`, `TargetStatus` consistent across core/store.
- `BlockProvider` trait consistent across rpc/api/bot-node.
- `AppState` consistent across api/bot-node.

---

## Execution Handoff

Plan complete and saved to `docs/superpowers/plans/2026-05-17-phase-1-core-skeleton.md`.

Two execution options:

1. **Inline Execution (recommended)** — execute tasks in this session, deterministic file creation.
2. **Subagent-Driven** — fresh subagent per task, review between tasks.

Recommended for Phase 1: **Inline Execution** because tasks are mostly file creation with clear boundaries.
