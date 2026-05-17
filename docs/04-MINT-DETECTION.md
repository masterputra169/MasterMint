# 04 — Mint Detection

The "paste a URL, get a MintConfig" pipeline. The hardest cold-path module.

## Goal

Take any URL the operator pastes and produce a `MintConfig` proposal with a confidence score, plus a list of inferred fields the operator should review. Never auto-execute on `Confidence::Low` without explicit confirmation.

## URL Type Classification

```rust
pub enum UrlKind {
    OpenSeaDrop { slug: String, chain: String },
    OpenSeaCollection { slug: String },
    EtherscanContract { address: Address },
    CustomSite { url: Url },
    DirectContract(Address),       // operator pasted just an address
    Unknown,
}
```

Classify with a simple match on host + path patterns.

```rust
pub fn classify_url(input: &str) -> UrlKind {
    if let Ok(addr) = Address::parse_checksummed(input.trim(), None) {
        return UrlKind::DirectContract(addr);
    }
    let url = Url::parse(input).ok();
    match url.as_ref().map(|u| u.host_str()) {
        Some(Some("opensea.io")) => parse_opensea(url.unwrap()),
        Some(Some("etherscan.io")) => parse_etherscan(url.unwrap()),
        Some(Some(_)) => UrlKind::CustomSite { url: url.unwrap() },
        _ => UrlKind::Unknown,
    }
}
```

## Pipeline Stages

```
URL ──► Classify ──► [type-specific resolver] ──► CandidateContract
                                                        │
                                                        ▼
                                          ABIResolver (Etherscan v2)
                                                        │
                                                        ▼
                                           MintFunctionHeuristic
                                                        │
                                                        ▼
                                          PriceAndSupplyResolver
                                                        │
                                                        ▼
                                           ConfigBuilder ──► MintConfig
```

Each stage is a `Future<Output = Result<StageOutput>>`. Run sequentially with timeouts; fail-fast on hard errors, soft-fail with warnings on missing optional data.

## Stage 1: Resolve Contract Address

### OpenSea Drop
- Hit Reservoir API (`api.reservoir.tools/collections/v7?slug=X`) — gives contract + drop metadata.
- Fallback: OpenSea API (`api.opensea.io/v2/chain/{chain}/contract/{addr}`) if user has API key.
- Drop-specific: their `SeaDrop` contract deployments — known proxy addresses, easy to identify.

### Etherscan Contract
- Address is in URL path; parse it. Pull verified ABI in next stage.

### Custom Site
This is the messy case. Strategy:

1. **Static fetch** with `reqwest`. Set realistic headers (User-Agent: Chrome, Accept-Language).
2. **Search for hex addresses** with regex: `0x[a-fA-F0-9]{40}`. Validate checksum.
3. **Search for known JS patterns**:
   - `useReadContract({ address: "0x..." })` (wagmi)
   - `new ethers.Contract("0x...", ABI, ...)`
   - `contractAddress: "0x..."`
   - JSON config files at `/_next/data/`, `/api/config`, `/contract.json`
4. **Inspect HTML data attributes**: `data-contract`, `data-mint-address`.
5. **If 0 candidates found** → fallback to **headless render** (`headless_chrome`):
   - Load page, wait for network idle.
   - Intercept all outgoing requests.
   - Capture any 0x... addresses appearing in fetch URLs or response bodies.
   - Capture any RPC calls (`eth_call`, `eth_sendTransaction`) — extracts the contract directly.
6. Rank candidates by:
   - Frequency in HTML
   - Proximity to mint-related keywords (`mint`, `claim`, `drop`, `wl`)
   - Whether the address is verified on Etherscan
7. Return top 3 candidates; let operator pick.

### Direct Contract
Trust operator. Skip resolution.

## Stage 2: ABI Resolution

Use **Etherscan v2 API** (multi-chain unified):

```
GET https://api.etherscan.io/v2/api
    ?chainid=1
    &module=contract
    &action=getabi
    &address=0x...
    &apikey=...
```

Cases:

- **Verified** → use ABI directly. `AbiSource::Verified`.
- **Unverified** → run **bytecode-based heuristic**:
  - Fetch bytecode (`eth_getCode`).
  - Extract function selectors via `whatsabi` algorithm (4-byte signature scan).
  - Match selectors against signature DB (`4byte.directory` clone, cached locally).
  - `AbiSource::Heuristic`.
- **Proxy contract** (EIP-1967) → resolve implementation slot, recurse.
- **Diamond / Multi-Facet** → enumerate facets via `DiamondLoupe` interface, merge ABIs.

```rust
pub trait AbiResolver: Send + Sync {
    async fn resolve(&self, addr: Address, chain: u64) -> Result<ResolvedAbi>;
}

pub struct ResolvedAbi {
    pub source: AbiSource,
    pub functions: Vec<FunctionDescriptor>,
    pub is_proxy: bool,
    pub implementation: Option<Address>,
}
```

## Stage 3: Mint Function Heuristic

Score every function in the ABI. Higher score = more likely the mint entrypoint.

```rust
fn score_mint_function(f: &FunctionDescriptor) -> u32 {
    let mut score = 0;
    let name = f.name.to_lowercase();

    // Name match
    score += match name.as_str() {
        "mint" => 100,
        "publicmint" | "mintpublic" => 90,
        "claim" => 70,
        "purchase" | "buy" => 60,
        "drop" | "redeem" => 50,
        n if n.starts_with("mint") => 40,
        n if n.starts_with("claim") => 30,
        _ => 0,
    };

    // Payable bonus (most public mints are payable)
    if f.payable { score += 20; }

    // Argument shape: (uint256) or (uint256, bytes32[])
    if matches!(f.inputs.as_slice(),
        [a] if a.kind == "uint256") {
        score += 30;
    }
    if f.inputs.iter().any(|i| i.kind == "bytes32[]") {
        score += 15; // merkle proof = WL mint
    }

    // External / public visibility
    if matches!(f.visibility, Visibility::External | Visibility::Public) {
        score += 10;
    }

    // Negative signals
    if name.contains("admin") || name.contains("owner") { score = score.saturating_sub(50); }
    if name.contains("test") || name.contains("dev") { score = score.saturating_sub(30); }

    score
}
```

Return top 3 candidates ranked by score. Operator picks (or auto-selects if top score >150 and second is <50).

### SeaDrop Special Case

For OpenSea SeaDrop contracts (`0x00...00` patterns deployed by OS), the mint function is **`mintPublic(address nftContract, address feeRecipient, address minterIfNotPayer, uint256 quantity)`**. Detect via interface hash and route to a dedicated handler.

## Stage 4: Price + Supply Resolution

Try in order:

1. **Read public state** via `eth_call`:
   - Common functions: `mintPrice()`, `price()`, `cost()`, `tokenPrice()`.
   - SeaDrop: `getPublicDrop(address)`.
   - ERC721A common: `_currentIndex()` + `maxSupply()`.
2. **Parse the website HTML/JSON** for displayed price (e.g., `data-price="0.05"`).
3. **Simulate the mint** via `eth_call` with msg.value=0 — read revert message for hints.
4. **Last resort**: ask operator.

Return `MintConfig::price_wei` + warnings.

## Stage 5: Trigger Spec Inference

Detect when minting becomes available.

- **SeaDrop**: read `getPublicDrop()` → `startTime`, `endTime`. → `TriggerSpec::Timestamp`.
- **Custom contracts**:
  - Look for `saleActive`, `mintingEnabled` boolean storage. → `TriggerSpec::SaleStateFlag`.
  - Look for `startTime` / `mintStartTime` uint256. → `TriggerSpec::Timestamp`.
  - Look for `block.number` checks (rare). → `TriggerSpec::BlockNumber`.
- **Unknown**: default to `TriggerSpec::Manual`. Operator hits GO when ready.

## Confidence Scoring

```rust
pub fn compute_confidence(report: &DetectionReport) -> Confidence {
    let mut score = 0;
    if report.contract_source == ContractSource::OpenSea { score += 30; }
    if matches!(report.abi.source, AbiSource::Verified) { score += 30; }
    if report.mint_function.score >= 150 { score += 20; }
    if report.price_wei.is_some() { score += 10; }
    if report.trigger != TriggerSpec::Manual { score += 10; }
    match score {
        0..=49 => Confidence::Low,
        50..=79 => Confidence::Medium,
        _ => Confidence::High,
    }
}
```

## API Surface

```rust
// crates/detection/src/lib.rs
pub struct DetectionService {
    rpc: RpcManager,
    etherscan: EtherscanClient,
    reservoir: ReservoirClient,
    headless_pool: Option<HeadlessChromePool>,
}

impl DetectionService {
    pub async fn analyze(&self, url: &str) -> Result<DetectionReport>;
}

#[derive(Debug, Serialize)]
pub struct DetectionReport {
    pub url_kind: UrlKind,
    pub contracts_found: Vec<CandidateContract>,
    pub selected_contract: Option<Address>,
    pub abi: Option<ResolvedAbi>,
    pub mint_function: Option<FunctionCandidate>,
    pub price_wei: Option<U256>,
    pub max_per_tx: Option<u32>,
    pub trigger: TriggerSpec,
    pub confidence: Confidence,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}
```

## External APIs Used

| API | Purpose | Rate Limit | Notes |
|---|---|---|---|
| Etherscan v2 | Verified ABI, source | 5 rps free | Use `eth_getCode` fallback |
| Reservoir | OpenSea drop metadata | 60 rps free | Best for OpenSea collections |
| OpenSea v2 | Backup metadata | 4 rps free | Needs API key |
| 4byte.directory (mirror) | Selector → signature | local cache | Mirror DB locally |

## Caching

Redis namespace `detection:`:
- `detection:abi:{addr}:{chain}` → resolved ABI, TTL 1h
- `detection:report:{url_hash}` → full report, TTL 5m (dev), 1m (prod)
- `detection:bytecode:{addr}` → raw bytecode, TTL 24h

## Testing

- Fixtures in `crates/detection/tests/fixtures/`:
  - `opensea-drop-azuki.html`
  - `custom-site-zora.html`
  - `custom-site-foundation.html`
  - `etherscan-page.html`
- Mock Etherscan + Reservoir responses with `mockito`.
- Property test: any verified ABI with a `mint` function gets confidence ≥ Medium.

## Known Hard Cases

- **Manifold contracts**: ABI is generic; mint params come from off-chain Merkle data.
  Solution: detect Manifold manager pattern, query their `/api/...` for proof data.
- **Allowlist mints with EIP-712 signatures**: signatures come from project backend at trigger time. Solution: scrape signature endpoint URL, fetch on trigger.
- **Dutch auctions**: price changes per block. Solution: subscribe to price function on every block; submit only when price is acceptable.
- **Captcha-gated sites**: detection fails. Manual config only.
