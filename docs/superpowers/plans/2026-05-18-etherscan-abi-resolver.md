# Etherscan ABI Resolver Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add real Etherscan v2 ABI resolution for direct contract and Etherscan contract URLs while keeping OpenSea/collection detection in safe mock/unavailable mode.

**Architecture:** Keep the current generic `DetectionService<R, A>` shape. Add real resolver implementations inside the detection crate: one resolver that trusts direct/Etherscan URL addresses, and one Etherscan v2 ABI resolver that fetches verified ABI JSON, parses function entries, computes selectors, and feeds existing mint ranking. Wire `bot-node` to use the real service only when `ETHERSCAN_API_KEY` is present and not a placeholder; otherwise keep mock mode.

**Tech Stack:** Rust 2021, Axum, Tokio, async-trait, serde/serde_json, reqwest, sha3, httpmock for tests, Etherscan v2 API.

---

## File Structure

- Modify: `Cargo.toml`
  - Add workspace dependencies: `reqwest`, `sha3`, `hex`, `url`, `httpmock`.
- Modify: `crates/detection/Cargo.toml`
  - Add runtime deps: `reqwest`, `serde_json`, `sha3`, `hex`, `url`.
  - Add dev-dep: `httpmock`.
- Modify: `crates/detection/src/lib.rs`
  - Add `DirectContractResolver`.
  - Add `EtherscanAbiResolver` and config.
  - Add Etherscan response/ABI entry parsing helpers.
  - Add selector computation helper.
  - Keep `MockContractResolver` and `MockAbiResolver` unchanged for mock mode and frontend E2E stability.
- Modify: `crates/api/src/lib.rs`
  - Make `AppState` generic over any detection service type instead of hardcoding `MockDetectionService`.
  - Keep tests using `MockDetectionService`.
- Modify: `crates/bot-node/src/main.rs`
  - Read `ETHERSCAN_API_KEY` and optional `ETHERSCAN_API_BASE_URL`.
  - Select real detection service when API key is valid; select mock service otherwise.
  - Build app through a small enum wrapper if generic `AppState` cannot be inferred cleanly.
- Modify: `.env.example`
  - Add `ETHERSCAN_API_BASE_URL=https://api.etherscan.io/v2/api`.
- Test only in existing test modules; no new docs beyond this plan.

---

### Task 1: Add dependencies

**Files:**
- Modify: `Cargo.toml:20-36`
- Modify: `crates/detection/Cargo.toml:5-10`

- [ ] **Step 1: Add workspace dependencies**

Edit `Cargo.toml` workspace dependencies to include:

```toml
hex = "0.4"
httpmock = "0.7"
reqwest = { version = "0.12", features = ["json", "rustls-tls"], default-features = false }
sha3 = "0.10"
url = "2"
```

Keep existing dependencies intact.

- [ ] **Step 2: Add detection crate dependencies**

Edit `crates/detection/Cargo.toml` to become:

```toml
[package]
name = "detection"
version = "0.1.0"
edition.workspace = true

[dependencies]
anyhow = { workspace = true }
async-trait = { workspace = true }
hex = { workspace = true }
reqwest = { workspace = true }
serde = { workspace = true }
serde_json = { workspace = true }
sha3 = { workspace = true }
tokio = { workspace = true }
url = { workspace = true }

[dev-dependencies]
httpmock = { workspace = true }
```

- [ ] **Step 3: Verify dependency resolution**

Run:

```powershell
rtk cargo check -p detection
```

Expected: command exits 0 or only reports compile errors for not-yet-written code if later tasks already started.

---

### Task 2: Add RED tests for direct contract resolution

**Files:**
- Modify: `crates/detection/src/lib.rs:351-437`

- [ ] **Step 1: Add failing tests**

Add these tests inside the existing `#[cfg(test)] mod tests` in `crates/detection/src/lib.rs`:

```rust
#[tokio::test]
async fn direct_contract_resolver_trusts_direct_address() {
    let resolver = DirectContractResolver;
    let contracts = resolver
        .resolve_contracts(&UrlKind::DirectContract {
            address: MOCK_CONTRACT.to_string(),
        })
        .await
        .unwrap();

    assert_eq!(
        contracts,
        vec![CandidateContract {
            address: MOCK_CONTRACT.to_string(),
            score: 100,
            verified: false,
            source: "direct".to_string(),
        }]
    );
}

#[tokio::test]
async fn direct_contract_resolver_marks_etherscan_address_as_verified_candidate() {
    let resolver = DirectContractResolver;
    let contracts = resolver
        .resolve_contracts(&UrlKind::EtherscanContract {
            address: MOCK_CONTRACT.to_string(),
        })
        .await
        .unwrap();

    assert_eq!(
        contracts,
        vec![CandidateContract {
            address: MOCK_CONTRACT.to_string(),
            score: 100,
            verified: true,
            source: "etherscan".to_string(),
        }]
    );
}

#[tokio::test]
async fn direct_contract_resolver_does_not_mock_opensea_collection() {
    let resolver = DirectContractResolver;
    let contracts = resolver
        .resolve_contracts(&UrlKind::OpenSeaCollection {
            slug: "example-drop".to_string(),
        })
        .await
        .unwrap();

    assert!(contracts.is_empty());
}
```

- [ ] **Step 2: Run tests and verify RED**

Run:

```powershell
rtk cargo test -p detection direct_contract_resolver -- --nocapture
```

Expected: FAIL because `DirectContractResolver` is not defined.

---

### Task 3: Implement direct contract resolver

**Files:**
- Modify: `crates/detection/src/lib.rs:95-107`
- Modify: `crates/detection/src/lib.rs:292-309`

- [ ] **Step 1: Add resolver type**

Add near mock resolver structs:

```rust
#[derive(Debug, Clone, Default)]
pub struct DirectContractResolver;
```

- [ ] **Step 2: Implement resolver**

Add after `MockContractResolver` implementation:

```rust
#[async_trait]
impl ContractResolver for DirectContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        match kind {
            UrlKind::DirectContract { address } => Ok(vec![CandidateContract {
                address: address.clone(),
                score: 100,
                verified: false,
                source: "direct".to_string(),
            }]),
            UrlKind::EtherscanContract { address } => Ok(vec![CandidateContract {
                address: address.clone(),
                score: 100,
                verified: true,
                source: "etherscan".to_string(),
            }]),
            _ => Ok(Vec::new()),
        }
    }
}
```

- [ ] **Step 3: Run tests and verify GREEN**

Run:

```powershell
rtk cargo test -p detection direct_contract_resolver -- --nocapture
```

Expected: PASS, 3 tests pass.

---

### Task 4: Add RED tests for function selector computation

**Files:**
- Modify: `crates/detection/src/lib.rs:351-437`

- [ ] **Step 1: Add failing tests**

Add these tests in the same test module:

```rust
#[test]
fn computes_selector_for_mint_uint256() {
    assert_eq!(function_selector("mint", &["uint256".to_string()]), "0xa0712d68");
}

#[test]
fn computes_selector_for_public_mint_uint256() {
    assert_eq!(
        function_selector("publicMint", &["uint256".to_string()]),
        "0xa8f2d9c9"
    );
}
```

- [ ] **Step 2: Run tests and verify RED**

Run:

```powershell
rtk cargo test -p detection computes_selector -- --nocapture
```

Expected: FAIL because `function_selector` is not defined.

---

### Task 5: Implement selector computation

**Files:**
- Modify: `crates/detection/src/lib.rs:345-349`

- [ ] **Step 1: Add imports**

Add near top:

```rust
use sha3::{Digest, Keccak256};
```

- [ ] **Step 2: Add helper**

Add before `is_contract_address`:

```rust
pub fn function_selector(name: &str, inputs: &[String]) -> String {
    let signature = format!("{}({})", name, inputs.join(","));
    let hash = Keccak256::digest(signature.as_bytes());
    format!("0x{}", hex::encode(&hash[..4]))
}
```

- [ ] **Step 3: Run tests and verify GREEN**

Run:

```powershell
rtk cargo test -p detection computes_selector -- --nocapture
```

Expected: PASS, 2 tests pass.

---

### Task 6: Add RED tests for Etherscan ABI parsing

**Files:**
- Modify: `crates/detection/src/lib.rs:351-437`

- [ ] **Step 1: Add failing test for ABI entry parsing**

Add test:

```rust
#[test]
fn parses_etherscan_function_entries_into_descriptors() {
    let abi = r#"
    [
      {
        "type": "function",
        "name": "mint",
        "stateMutability": "payable",
        "inputs": [
          { "name": "quantity", "type": "uint256" }
        ]
      },
      {
        "type": "function",
        "name": "tokenURI",
        "stateMutability": "view",
        "inputs": [
          { "name": "tokenId", "type": "uint256" }
        ]
      },
      {
        "type": "event",
        "name": "Transfer",
        "inputs": []
      }
    ]
    "#;

    let functions = parse_etherscan_abi(abi).unwrap();

    assert_eq!(
        functions,
        vec![
            FunctionDescriptor {
                name: "mint".to_string(),
                selector: "0xa0712d68".to_string(),
                inputs: vec!["uint256".to_string()],
                payable: true,
                visibility: "external".to_string(),
            },
            FunctionDescriptor {
                name: "tokenURI".to_string(),
                selector: "0xc87b56dd".to_string(),
                inputs: vec!["uint256".to_string()],
                payable: false,
                visibility: "external".to_string(),
            },
        ]
    );
}
```

- [ ] **Step 2: Add failing test for invalid ABI**

Add test:

```rust
#[test]
fn parse_etherscan_abi_rejects_invalid_json() {
    let error = parse_etherscan_abi("not json").unwrap_err();

    assert!(error.to_string().contains("failed to parse Etherscan ABI JSON"));
}
```

- [ ] **Step 3: Run tests and verify RED**

Run:

```powershell
rtk cargo test -p detection etherscan_abi -- --nocapture
```

Expected: FAIL because `parse_etherscan_abi` is not defined.

---

### Task 7: Implement Etherscan ABI parsing

**Files:**
- Modify: `crates/detection/src/lib.rs:1-349`

- [ ] **Step 1: Add serde import**

Add near top:

```rust
use anyhow::Context;
use serde::Deserialize;
```

If `anyhow::Context` conflicts with existing imports, keep one import only.

- [ ] **Step 2: Add ABI JSON structs**

Add near existing model structs:

```rust
#[derive(Debug, Deserialize)]
struct EtherscanAbiEntry {
    #[serde(rename = "type")]
    entry_type: String,
    name: Option<String>,
    inputs: Option<Vec<EtherscanAbiInput>>,
    #[serde(rename = "stateMutability")]
    state_mutability: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EtherscanAbiInput {
    #[serde(rename = "type")]
    input_type: String,
}
```

- [ ] **Step 3: Add parse function**

Add before `function_selector`:

```rust
pub fn parse_etherscan_abi(abi_json: &str) -> anyhow::Result<Vec<FunctionDescriptor>> {
    let entries: Vec<EtherscanAbiEntry> = serde_json::from_str(abi_json)
        .context("failed to parse Etherscan ABI JSON")?;

    let functions = entries
        .into_iter()
        .filter(|entry| entry.entry_type == "function")
        .filter_map(|entry| {
            let name = entry.name?;
            let inputs: Vec<String> = entry
                .inputs
                .unwrap_or_default()
                .into_iter()
                .map(|input| input.input_type)
                .collect();
            let payable = entry.state_mutability.as_deref() == Some("payable");
            Some(FunctionDescriptor {
                selector: function_selector(&name, &inputs),
                name,
                inputs,
                payable,
                visibility: "external".to_string(),
            })
        })
        .collect();

    Ok(functions)
}
```

- [ ] **Step 4: Run tests and verify GREEN**

Run:

```powershell
rtk cargo test -p detection etherscan_abi -- --nocapture
```

Expected: PASS, 2 tests pass.

---

### Task 8: Add RED tests for Etherscan v2 HTTP resolver

**Files:**
- Modify: `crates/detection/src/lib.rs:351-437`

- [ ] **Step 1: Add httpmock imports inside test module**

Add inside `#[cfg(test)] mod tests`:

```rust
use httpmock::{Method::GET, MockServer};
```

- [ ] **Step 2: Add success test**

Add test:

```rust
#[tokio::test]
async fn etherscan_abi_resolver_fetches_verified_abi() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/")
            .query_param("chainid", "1")
            .query_param("module", "contract")
            .query_param("action", "getabi")
            .query_param("address", MOCK_CONTRACT)
            .query_param("apikey", "test-key");
        then.status(200).json_body(serde_json::json!({
            "status": "1",
            "message": "OK",
            "result": "[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
        }));
    });
    let resolver = EtherscanAbiResolver::new("test-key", server.base_url()).unwrap();

    let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

    mock.assert();
    assert_eq!(abi.source, "EtherscanVerified");
    assert_eq!(abi.functions.len(), 1);
    assert_eq!(abi.functions[0].name, "mint");
    assert_eq!(abi.functions[0].selector, "0xa0712d68");
    assert!(!abi.is_proxy);
    assert_eq!(abi.implementation, None);
}
```

- [ ] **Step 3: Add API error test**

Add test:

```rust
#[tokio::test]
async fn etherscan_abi_resolver_returns_context_for_unverified_contract() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/");
        then.status(200).json_body(serde_json::json!({
            "status": "0",
            "message": "NOTOK",
            "result": "Contract source code not verified"
        }));
    });
    let resolver = EtherscanAbiResolver::new("test-key", server.base_url()).unwrap();

    let error = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap_err();

    assert!(error.to_string().contains("Etherscan ABI lookup failed"));
    assert!(error.to_string().contains("Contract source code not verified"));
}
```

- [ ] **Step 4: Run tests and verify RED**

Run:

```powershell
rtk cargo test -p detection etherscan_abi_resolver -- --nocapture
```

Expected: FAIL because `EtherscanAbiResolver` is not defined.

---

### Task 9: Implement Etherscan ABI resolver

**Files:**
- Modify: `crates/detection/src/lib.rs:1-349`

- [ ] **Step 1: Add Etherscan response type**

Add near ABI JSON structs:

```rust
#[derive(Debug, Deserialize)]
struct EtherscanAbiResponse {
    status: String,
    message: String,
    result: String,
}
```

- [ ] **Step 2: Add resolver struct**

Add near resolver structs:

```rust
#[derive(Debug, Clone)]
pub struct EtherscanAbiResolver {
    api_key: String,
    base_url: url::Url,
    client: reqwest::Client,
}
```

- [ ] **Step 3: Add constructor**

Add near `MockDetectionService` implementation:

```rust
impl EtherscanAbiResolver {
    pub fn new(api_key: impl Into<String>, base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let api_key = api_key.into();
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid Etherscan base URL")?;
        Ok(Self {
            api_key,
            base_url,
            client: reqwest::Client::new(),
        })
    }
}
```

- [ ] **Step 4: Implement resolver trait**

Add after `MockAbiResolver` implementation:

```rust
#[async_trait]
impl AbiResolver for EtherscanAbiResolver {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        let response = self
            .client
            .get(self.base_url.clone())
            .query(&[
                ("chainid", chain_id.to_string()),
                ("module", "contract".to_string()),
                ("action", "getabi".to_string()),
                ("address", address.to_string()),
                ("apikey", self.api_key.clone()),
            ])
            .send()
            .await
            .context("failed to call Etherscan ABI API")?
            .error_for_status()
            .context("Etherscan ABI API returned HTTP error")?
            .json::<EtherscanAbiResponse>()
            .await
            .context("failed to decode Etherscan ABI API response")?;

        if response.status != "1" {
            anyhow::bail!(
                "Etherscan ABI lookup failed: {}: {}",
                response.message,
                response.result
            );
        }

        Ok(ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: parse_etherscan_abi(&response.result)?,
            is_proxy: false,
            implementation: None,
        })
    }
}
```

- [ ] **Step 5: Run tests and verify GREEN**

Run:

```powershell
rtk cargo test -p detection etherscan_abi_resolver -- --nocapture
```

Expected: PASS, 2 tests pass.

---

### Task 10: Add RED integration-style test for real detection service

**Files:**
- Modify: `crates/detection/src/lib.rs:351-437`

- [ ] **Step 1: Add service test**

Add test:

```rust
#[tokio::test]
async fn real_detection_service_analyzes_direct_contract_with_etherscan_abi() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/");
        then.status(200).json_body(serde_json::json!({
            "status": "1",
            "message": "OK",
            "result": "[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
        }));
    });
    let service = DetectionService::new(
        DirectContractResolver,
        EtherscanAbiResolver::new("test-key", server.base_url()).unwrap(),
    );

    let report = service
        .analyze(DetectionRequest {
            url: MOCK_CONTRACT.to_string(),
            chain_id: 1,
        })
        .await
        .unwrap();

    assert_eq!(report.selected_contract, Some(MOCK_CONTRACT.to_string()));
    assert_eq!(report.abi.as_ref().unwrap().source, "EtherscanVerified");
    assert_eq!(report.mint_function.as_ref().unwrap().name, "mint");
    assert_eq!(report.mint_function.as_ref().unwrap().selector, "0xa0712d68");
    assert_eq!(report.confidence, Confidence::High);
}
```

- [ ] **Step 2: Run test and verify RED if prior tasks incomplete, or GREEN if complete**

Run:

```powershell
rtk cargo test -p detection real_detection_service_analyzes -- --nocapture
```

Expected after Task 9: PASS.

---

### Task 11: Make API state generic over detection service

**Files:**
- Modify: `crates/api/src/lib.rs:10-22`
- Modify: `crates/api/src/lib.rs:42-105`

- [ ] **Step 1: Replace hardcoded detection type**

Change imports from:

```rust
use detection::{DetectionRequest, MockDetectionService};
```

to:

```rust
use detection::{AbiResolver, ContractResolver, DetectionRequest, DetectionService};
```

Change `AppState` to:

```rust
#[derive(Clone)]
pub struct AppState<R, A>
where
    R: ContractResolver,
    A: AbiResolver,
{
    pub rpc: RpcManager,
    pub detection: DetectionService<R, A>,
    pub started_at: DateTime<Utc>,
    pub chain_id: u64,
    pub mode: String,
}
```

- [ ] **Step 2: Make app generic**

Change `app` signature to:

```rust
pub fn app<R, A>(state: AppState<R, A>) -> Router
where
    R: ContractResolver + 'static,
    A: AbiResolver + 'static,
{
```

Keep the function body unchanged.

- [ ] **Step 3: Make handlers generic**

Change handler signatures to:

```rust
async fn system_info<R, A>(State(state): State<Arc<AppState<R, A>>>) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
{
```

and:

```rust
async fn analyze_detection<R, A>(
    State(state): State<Arc<AppState<R, A>>>,
    Json(request): Json<DetectionRequest>,
) -> Response
where
    R: ContractResolver,
    A: AbiResolver,
{
```

- [ ] **Step 4: Update tests imports and state helper**

Inside test module, add:

```rust
use detection::{MockAbiResolver, MockContractResolver};
```

Change helper signature:

```rust
fn test_state() -> AppState<MockContractResolver, MockAbiResolver> {
```

Set detection field with:

```rust
detection: DetectionService::new(MockContractResolver, MockAbiResolver),
```

- [ ] **Step 5: Verify API tests**

Run:

```powershell
rtk cargo test -p api -- --nocapture
```

Expected: PASS.

---

### Task 12: Wire bot-node to real resolver when API key exists

**Files:**
- Modify: `crates/bot-node/src/main.rs:1-84`

- [ ] **Step 1: Add imports**

Change detection import to:

```rust
use detection::{
    DirectContractResolver, EtherscanAbiResolver, MockAbiResolver, MockContractResolver,
    DetectionService,
};
```

- [ ] **Step 2: Extend config**

Add fields to `Config`:

```rust
etherscan_api_key: Option<String>,
etherscan_api_base_url: String,
```

Add to `from_env`:

```rust
etherscan_api_key: env::var("ETHERSCAN_API_KEY")
    .ok()
    .filter(|value| !value.trim().is_empty())
    .filter(|value| !value.contains("replace_with")),
etherscan_api_base_url: env::var("ETHERSCAN_API_BASE_URL")
    .unwrap_or_else(|_| "https://api.etherscan.io/v2/api".to_string()),
```

- [ ] **Step 3: Split server startup by detection mode**

Replace the existing `let state = ...;` through `axum::serve(listener, app(state))...` block with:

```rust
let addr: SocketAddr = format!("{}:{}", config.api_host, config.api_port)
    .parse()
    .context("API_HOST/API_PORT must form a valid socket address")?;
let listener = tokio::net::TcpListener::bind(addr)
    .await
    .with_context(|| format!("failed to bind API server on {addr}"))?;

info!(%addr, "MasterMint API server starting");

if let Some(api_key) = config.etherscan_api_key.clone() {
    let resolver = EtherscanAbiResolver::new(api_key, &config.etherscan_api_base_url)?;
    let state = AppState {
        rpc: rpc.clone(),
        detection: DetectionService::new(DirectContractResolver, resolver),
        started_at: Utc::now(),
        chain_id: config.chain_id,
        mode: format!("{}+etherscan", config.rpc_mode),
    };
    tokio::spawn(block_reporter(rpc));
    axum::serve(listener, app(state))
        .await
        .context("API server failed")?;
} else {
    let state = AppState {
        rpc: rpc.clone(),
        detection: DetectionService::new(MockContractResolver, MockAbiResolver),
        started_at: Utc::now(),
        chain_id: config.chain_id,
        mode: config.rpc_mode.clone(),
    };
    tokio::spawn(block_reporter(rpc));
    axum::serve(listener, app(state))
        .await
        .context("API server failed")?;
}
```

Ensure no duplicate old `addr`, `listener`, `tokio::spawn(block_reporter(rpc));`, or `serve` block remains.

- [ ] **Step 4: Verify bot-node compile**

Run:

```powershell
rtk cargo check -p bot-node
```

Expected: PASS.

---

### Task 13: Update environment example

**Files:**
- Modify: `.env.example`

- [ ] **Step 1: Add base URL placeholder**

Ensure `.env.example` includes:

```env
ETHERSCAN_API_KEY=replace_with_etherscan_key
ETHERSCAN_API_BASE_URL=https://api.etherscan.io/v2/api
```

Keep existing `NEXT_PUBLIC_API_URL=http://localhost:8080`.

- [ ] **Step 2: Verify no real secrets**

Run:

```powershell
rtk grep "ETHERSCAN_API_KEY=" "A:\MasterMint"
```

Expected: only placeholder values, no real key.

---

### Task 14: Workspace verification

**Files:**
- All changed files

- [ ] **Step 1: Format**

Run:

```powershell
rtk cargo fmt --all
```

Expected: exit 0.

- [ ] **Step 2: Clippy**

Run:

```powershell
rtk cargo clippy --workspace --all-targets -- -D warnings
```

Expected: exit 0.

- [ ] **Step 3: Tests**

Run:

```powershell
rtk cargo test --workspace
```

Expected: all Rust tests pass.

- [ ] **Step 4: Frontend typecheck**

Run:

```powershell
rtk pnpm --dir "A:\MasterMint\frontend" typecheck
```

Expected: exit 0.

---

### Task 15: Manual verification with mock and real modes

**Files:**
- No code changes unless verification exposes a bug

- [ ] **Step 1: Verify default mock mode still boots**

Run backend without `ETHERSCAN_API_KEY`:

```powershell
rtk cargo run -p bot-node
```

Expected log includes `MasterMint API server starting`. `GET /api/v1/system/info` returns mode `mock`.

- [ ] **Step 2: Verify real mode uses Etherscan resolver without real network in tests**

Do not put real keys in source. If user supplies an API key through environment, run:

```powershell
$env:ETHERSCAN_API_KEY="<user-provided-key>"; rtk cargo run -p bot-node
```

Then POST a direct contract address:

```powershell
rtk curl -X POST http://localhost:8080/api/v1/detection/analyze -H "Content-Type: application/json" -d '{"url":"0x0000000000000000000000000000000000000000","chain_id":1}'
```

Expected for placeholder zero address: error may be returned from Etherscan as unverified/no contract, but server stays alive and returns structured API response. With a verified ERC721 contract address, response includes `abi.source = "EtherscanVerified"` and a ranked mint candidate when ABI contains mint-like functions.

- [ ] **Step 3: Verify existing frontend E2E still passes in mock mode**

Start backend mock mode and frontend dev server, then run:

```powershell
rtk pnpm --dir "A:\MasterMint\frontend" e2e -- tests/e2e/detection.spec.ts
```

Expected: 1 passed.

---

## Self-Review

**Spec coverage:** Covers Etherscan-first real ABI resolver, direct/Etherscan URL support, no Reservoir implementation, mock fallback when key absent, and tests with mock HTTP server.

**Placeholder scan:** No TBD/TODO/fill-later placeholders. The only placeholder text is `.env.example` secret placeholder and manual command marker `<user-provided-key>` for user-supplied environment value.

**Type consistency:** Uses existing `DetectionService<R, A>`, `ContractResolver`, `AbiResolver`, `ResolvedAbi`, `FunctionDescriptor`, `CandidateContract`, and `DetectionReport` types. New `DirectContractResolver` and `EtherscanAbiResolver` implement existing traits.
