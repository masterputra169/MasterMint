# Phase 2 Detection Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build mock-first URL detection so operator can paste a mint/drop URL and receive a read-only `DetectionReport` plus candidate mint config fields.

**Architecture:** `crates/detection` owns classification, provider traits, mock resolvers, mint-function scoring, and confidence scoring. `crates/api` exposes `POST /api/v1/detection/analyze` by adding detection state. Frontend extends the existing dashboard with a URL form and report panel.

**Tech Stack:** Rust 2021, async-trait, serde, anyhow, Axum, Tokio, Next.js 15, React 19, TypeScript.

---

## File Structure

- Modify: `crates/detection/Cargo.toml` — add async/serde dependencies.
- Replace: `crates/detection/src/lib.rs` — detection models, classifier, traits, mock resolvers, service, tests.
- Modify: `crates/api/Cargo.toml` — add `detection` dependency.
- Modify: `crates/api/src/lib.rs` — extend `AppState`, route `/api/v1/detection/analyze`, API test.
- Modify: `crates/bot-node/Cargo.toml` — add `detection` dependency.
- Modify: `crates/bot-node/src/main.rs` — construct mock detection service and attach to API state.
- Replace: `frontend/app/page.tsx` — keep backend status and add detection form/report display.

## Task 1: Detection crate dependencies

**Files:**
- Modify: `crates/detection/Cargo.toml`

- [ ] **Step 1: Replace dependencies**

```toml
[package]
name = "detection"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
async-trait = { workspace = true }
serde = { workspace = true }
tokio = { workspace = true }
```

- [ ] **Step 2: Verification**

Run when Rust exists:

```bash
rtk cargo test -p detection
```

Expected now in this environment: blocked with `cargo` not found.

## Task 2: Detection domain models and URL classifier

**Files:**
- Replace: `crates/detection/src/lib.rs`

- [ ] **Step 1: Write models and classifier tests first**

Add `#[cfg(test)]` tests covering:

```rust
#[test]
fn classifies_opensea_collection_url() {
    assert_eq!(classify_url("https://opensea.io/collection/example-drop"), UrlKind::OpenSeaCollection { slug: "example-drop".to_string() });
}

#[test]
fn classifies_etherscan_contract_url() {
    assert_eq!(classify_url("https://etherscan.io/address/0x0000000000000000000000000000000000000000"), UrlKind::EtherscanContract { address: "0x0000000000000000000000000000000000000000".to_string() });
}

#[test]
fn classifies_direct_contract_address() {
    assert_eq!(classify_url("0x0000000000000000000000000000000000000000"), UrlKind::DirectContract { address: "0x0000000000000000000000000000000000000000".to_string() });
}
```

- [ ] **Step 2: Implement types and classifier**

Use these public types in `crates/detection/src/lib.rs`:

```rust
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum UrlKind {
    OpenSeaDrop { slug: String, chain: String },
    OpenSeaCollection { slug: String },
    EtherscanContract { address: String },
    CustomSite { url: String },
    DirectContract { address: String },
    Unknown,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct CandidateContract {
    pub address: String,
    pub score: u32,
    pub verified: bool,
    pub source: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FunctionDescriptor {
    pub name: String,
    pub selector: String,
    pub inputs: Vec<String>,
    pub payable: bool,
    pub visibility: String,
}

pub fn classify_url(input: &str) -> UrlKind {
    let value = input.trim();
    if is_contract_address(value) { return UrlKind::DirectContract { address: value.to_string() }; }
    if let Some(path) = value.strip_prefix("https://opensea.io/") {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        if parts.len() >= 2 && parts[0] == "collection" { return UrlKind::OpenSeaCollection { slug: parts[1].to_string() }; }
        if parts.len() >= 3 && parts[0] == "assets" { return UrlKind::OpenSeaDrop { slug: parts[2].to_string(), chain: parts[1].to_string() }; }
    }
    if let Some(path) = value.strip_prefix("https://etherscan.io/address/") {
        let address = path.trim_matches('/');
        if is_contract_address(address) { return UrlKind::EtherscanContract { address: address.to_string() }; }
    }
    if value.starts_with("http://") || value.starts_with("https://") { return UrlKind::CustomSite { url: value.to_string() }; }
    UrlKind::Unknown
}

fn is_contract_address(value: &str) -> bool {
    value.len() == 42 && value.starts_with("0x") && value[2..].chars().all(|c| c.is_ascii_hexdigit())
}
```

- [ ] **Step 3: Run test**

```bash
rtk cargo test -p detection classifies_
```

Expected after Rust install: PASS.

## Task 3: Heuristic, confidence, and service

**Files:**
- Modify: `crates/detection/src/lib.rs`

- [ ] **Step 1: Add remaining public models**

```rust
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ResolvedAbi { pub source: String, pub functions: Vec<FunctionDescriptor>, pub is_proxy: bool, pub implementation: Option<String> }

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FunctionCandidate { pub name: String, pub selector: String, pub score: u32, pub payable: bool }

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Confidence { Low, Medium, High }

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum TriggerSpec { Manual }

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct DetectionRequest { pub url: String, pub chain_id: u64 }

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct DetectionReport {
    pub url: String,
    pub url_kind: UrlKind,
    pub contracts_found: Vec<CandidateContract>,
    pub selected_contract: Option<String>,
    pub abi: Option<ResolvedAbi>,
    pub mint_function: Option<FunctionCandidate>,
    pub price_wei: Option<String>,
    pub max_per_tx: Option<u32>,
    pub trigger: TriggerSpec,
    pub confidence: Confidence,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}
```

- [ ] **Step 2: Add provider traits and mocks**

```rust
#[async_trait::async_trait]
pub trait ContractResolver: Send + Sync + Clone { async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>>; }

#[async_trait::async_trait]
pub trait AbiResolver: Send + Sync + Clone { async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi>; }

#[derive(Debug, Clone, Default)]
pub struct MockContractResolver;

#[derive(Debug, Clone, Default)]
pub struct MockAbiResolver;
```

Mock contract resolver returns `0x0000000000000000000000000000000000000000` for OpenSea/Etherscan/direct/custom and empty vec for unknown. Mock ABI returns functions `mint`, `publicMint`, `ownerMint`.

- [ ] **Step 3: Add scoring functions**

```rust
pub fn score_mint_function(function: &FunctionDescriptor) -> u32 { /* exact scoring from spec: name match, payable +20, uint256 +30, bytes32[] +15, public/external +10, admin/owner -50, test/dev -30 */ }

pub fn rank_mint_functions(abi: &ResolvedAbi) -> Vec<FunctionCandidate> { /* map descriptors to candidates, sort score desc */ }

pub fn compute_confidence(report: &DetectionReport) -> Confidence { /* contract + abi + mint score + price => Low/Medium/High */ }
```

- [ ] **Step 4: Add `DetectionService`**

```rust
#[derive(Debug, Clone)]
pub struct DetectionService<R, A> { contract_resolver: R, abi_resolver: A }

pub type MockDetectionService = DetectionService<MockContractResolver, MockAbiResolver>;

impl MockDetectionService { pub fn mock() -> Self { Self::new(MockContractResolver, MockAbiResolver) } }

impl<R, A> DetectionService<R, A>
where R: ContractResolver, A: AbiResolver {
    pub fn new(contract_resolver: R, abi_resolver: A) -> Self { Self { contract_resolver, abi_resolver } }
    pub async fn analyze(&self, request: DetectionRequest) -> anyhow::Result<DetectionReport> { /* classify, resolve, score, confidence */ }
}
```

- [ ] **Step 5: Add tests**

Tests must verify:
- `mint` payable uint256 beats `ownerMint`
- unknown input returns Low confidence with warning
- OpenSea collection returns High confidence with selected contract

- [ ] **Step 6: Run test**

```bash
rtk cargo test -p detection
```

Expected after Rust install: PASS.

## Task 4: API detection endpoint

**Files:**
- Modify: `crates/api/Cargo.toml`
- Modify: `crates/api/src/lib.rs`

- [ ] **Step 1: Add dependency**

```toml
detection = { path = "../detection" }
```

- [ ] **Step 2: Extend API state and route**

Add imports:

```rust
use axum::{extract::State, http::StatusCode, response::{IntoResponse, Response}, routing::{get, post}, Json, Router};
use detection::{DetectionRequest, MockDetectionService};
```

Change `AppState`:

```rust
pub detection: MockDetectionService,
```

Change router:

```rust
.route("/api/v1/detection/analyze", post(analyze_detection))
```

Add handler:

```rust
async fn analyze_detection(State(state): State<Arc<AppState>>, Json(request): Json<DetectionRequest>) -> Response {
    if request.url.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, Json(ErrorResponse { error: "VALIDATION_FAILED".to_string() })).into_response();
    }
    match state.detection.analyze(request).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, Json(ErrorResponse { error: error.to_string() })).into_response(),
    }
}
```

- [ ] **Step 3: Update tests**

`test_state()` must include:

```rust
detection: MockDetectionService::mock(),
```

Add test posting JSON to `/api/v1/detection/analyze` and assert `StatusCode::OK`.

## Task 5: Bot-node wiring

**Files:**
- Modify: `crates/bot-node/Cargo.toml`
- Modify: `crates/bot-node/src/main.rs`

- [ ] **Step 1: Add dependency**

```toml
detection = { path = "../detection" }
```

- [ ] **Step 2: Add detection to state**

Import:

```rust
use detection::MockDetectionService;
```

Add to `AppState` construction:

```rust
detection: MockDetectionService::mock(),
```

## Task 6: Frontend detection form

**Files:**
- Replace: `frontend/app/page.tsx`

- [ ] **Step 1: Add types**

```ts
type DetectionReport = { url: string; url_kind: Record<string, string>; selected_contract: string | null; mint_function: { name: string; selector: string; score: number; payable: boolean } | null; confidence: "Low" | "Medium" | "High"; warnings: string[]; elapsed_ms: number };
```

- [ ] **Step 2: Add state and submit handler**

Keep existing system polling. Add `detectionUrl`, `detectionReport`, `detectionError`, `detecting`. POST to `${apiUrl}/api/v1/detection/analyze` with `{ url: detectionUrl, chain_id: systemInfo?.chain_id ?? 11155111 }`.

- [ ] **Step 3: Add UI panel**

Below backend status panel, add form and report cards: confidence, selected contract, mint function, warnings. No target create/arm button.

- [ ] **Step 4: Run frontend checks**

```bash
cd "A:\MasterMint\frontend" && pnpm typecheck
cd "A:\MasterMint\frontend" && rtk pnpm build
```

Expected: PASS.

## Task 7: Final verification

- [ ] **Step 1: Rust checks if toolchain exists**

```bash
rtk cargo fmt --all --check
rtk cargo clippy --workspace --all-targets -- -D warnings
rtk cargo test --workspace
```

Expected in current environment: blocked until Rust toolchain installed.

- [ ] **Step 2: Static safety scan**

Run Grep for `unsafe\s*\{` and `\.unwrap\(` in `crates/**/*.rs`. Expected: no unsafe, unwrap only in tests.

- [ ] **Step 3: Completion report**

Report frontend pass/fail, Rust blocked/pass, and exact next command if blocked.
