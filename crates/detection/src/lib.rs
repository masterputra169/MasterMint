use std::time::{Duration, Instant};

pub mod abi;
pub mod allowlist;
pub mod platforms;
pub mod security;

use anyhow::Context;
use async_trait::async_trait;
use rpc::{ChainReadBackend, ChainReadProvider, NoopChainReadProvider};
use serde::Deserialize;
use sha3::{Digest, Keccak256};

const MOCK_CONTRACT: &str = "0x0000000000000000000000000000000000000000";
const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .build()
        .expect("reqwest client builder")
}

const OPENSEA_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum UrlKind {
    OpenSeaDrop {
        slug: String,
        chain: String,
    },
    OpenSeaCollection {
        slug: String,
    },
    LaunchpadDrop {
        platform: String,
        chain: String,
        contract: String,
        token_id: Option<String>,
    },
    EtherscanContract {
        address: String,
    },
    CustomSite {
        url: String,
    },
    DirectContract {
        address: String,
    },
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ResolvedAbi {
    pub source: String,
    pub functions: Vec<FunctionDescriptor>,
    pub is_proxy: bool,
    pub implementation: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FunctionCandidate {
    pub name: String,
    pub selector: String,
    pub score: u32,
    pub payable: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Confidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum TriggerSpec {
    Manual,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct DetectionRequest {
    pub url: String,
    pub chain_id: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct MintArgument {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct MintTargetCandidate {
    pub platform: String,
    pub contract: String,
    pub function_name: String,
    pub selector: String,
    pub payable: bool,
    pub value_wei: Option<String>,
    pub arguments: Vec<MintArgument>,
    pub confidence: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct SaleState {
    pub active: Option<bool>,
    pub start_time: Option<u64>,
    pub end_time: Option<u64>,
    pub max_per_wallet: Option<u32>,
    pub max_per_tx: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct MintStage {
    pub name: String,
    pub stage_kind: String,
    pub status: String,
    pub function_name: String,
    pub selector: String,
    pub contract: String,
    pub price_wei: Option<String>,
    pub start_time: Option<u64>,
    pub end_time: Option<u64>,
    pub max_per_wallet: Option<u32>,
    pub requires_merkle: bool,
    pub requires_signature: bool,
    pub merkle_root: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct DetectionReport {
    pub url: String,
    pub url_kind: UrlKind,
    pub contracts_found: Vec<CandidateContract>,
    pub selected_contract: Option<String>,
    pub abi: Option<ResolvedAbi>,
    pub mint_function: Option<FunctionCandidate>,
    pub mint_target: Option<MintTargetCandidate>,
    #[serde(default)]
    pub stages: Vec<MintStage>,
    #[serde(default)]
    pub security: Option<security::ContractSecurityReport>,
    pub sale_state: Option<SaleState>,
    pub price_wei: Option<String>,
    pub max_per_tx: Option<u32>,
    pub trigger: TriggerSpec,
    pub confidence: Confidence,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}

#[async_trait]
pub trait ContractResolver: Send + Sync + Clone {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>>;
}

#[async_trait]
pub trait AbiResolver: Send + Sync + Clone {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi>;
}

#[async_trait::async_trait]
pub trait DetectionServiceTrait: Send + Sync {
    async fn analyze(&self, request: DetectionRequest) -> anyhow::Result<DetectionReport>;
}

#[async_trait::async_trait]
impl<R, A, C> DetectionServiceTrait for DetectionService<R, A, C>
where
    R: ContractResolver + 'static,
    A: AbiResolver + 'static,
    C: rpc::ChainReadProvider + 'static,
{
    async fn analyze(&self, request: DetectionRequest) -> anyhow::Result<DetectionReport> {
        DetectionService::analyze(self, request).await
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockContractResolver;

#[derive(Debug, Clone, Default)]
pub struct MockAbiResolver;

#[derive(Debug, Clone, Default)]
pub struct DirectContractResolver;

#[derive(Debug, Clone)]
pub struct ReservoirContractResolver {
    base_url: url::Url,
    api_key: Option<String>,
    client: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct OpenSeaHtmlContractResolver {
    base_url: url::Url,
    api_base_url: url::Url,
    api_key: Option<String>,
    client: reqwest::Client,
}

#[derive(Debug, Clone, Default)]
pub struct CustomSiteContractResolver {
    client: reqwest::Client,
}

impl CustomSiteContractResolver {
    pub fn new() -> Self {
        Self {
            client: http_client(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BytecodeHeuristicAbiResolver {
    chain: ChainReadBackend,
}

impl BytecodeHeuristicAbiResolver {
    pub fn new(chain: ChainReadBackend) -> Self {
        Self { chain }
    }
}

#[derive(Debug, Clone)]
pub struct HybridContractResolver<P, F> {
    primary: P,
    fallback: F,
}

#[derive(Debug, Deserialize)]
struct OpenSeaCollectionResponse {
    #[serde(default)]
    contracts: Vec<OpenSeaCollectionContract>,
}

#[derive(Debug, Deserialize)]
struct OpenSeaCollectionContract {
    address: String,
}

#[derive(Debug, Deserialize)]
struct ReservoirCollectionsResponse {
    collections: Vec<ReservoirCollection>,
}

#[derive(Debug, Deserialize)]
struct ReservoirCollection {
    #[serde(rename = "primaryContract")]
    primary_contract: Option<String>,
    id: Option<String>,
}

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
    #[serde(default)]
    components: Option<Vec<EtherscanAbiInput>>,
}

#[derive(Debug, Deserialize)]
struct EtherscanAbiResponse {
    status: String,
    message: String,
    result: String,
}

#[derive(Debug, Deserialize)]
struct SourcifyMetadataResponse {
    abi: Vec<EtherscanAbiEntry>,
}

#[derive(Debug, Clone)]
pub struct SourcifyAbiResolver {
    base_url: url::Url,
    client: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct EtherscanAbiResolver {
    api_key: String,
    base_url: url::Url,
    client: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct BlockscoutAbiResolver {
    base_url: url::Url,
    client: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct EconomicalAbiResolver {
    sourcify: SourcifyAbiResolver,
    etherscan: Option<EtherscanAbiResolver>,
    blockscout: Option<BlockscoutAbiResolver>,
    bytecode: Option<BytecodeHeuristicAbiResolver>,
}

#[derive(Debug, Clone)]
pub struct DetectionService<R, A, C = NoopChainReadProvider> {
    contract_resolver: R,
    abi_resolver: A,
    chain: C,
}

pub type MockDetectionService = DetectionService<MockContractResolver, MockAbiResolver>;

pub fn classify_url(input: &str) -> UrlKind {
    let value = input.trim();
    if is_contract_address(value) {
        return UrlKind::DirectContract {
            address: value.to_string(),
        };
    }

    let stripped = value
        .split(['?', '#'])
        .next()
        .unwrap_or(value)
        .trim_end_matches('/');

    let opensea_path = stripped
        .strip_prefix("https://opensea.io/")
        .or_else(|| stripped.strip_prefix("https://www.opensea.io/"))
        .or_else(|| stripped.strip_prefix("http://opensea.io/"))
        .or_else(|| stripped.strip_prefix("http://www.opensea.io/"));

    if let Some(path) = opensea_path {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        if parts.len() >= 2 && (parts[0] == "collection" || parts[0] == "drops") {
            return UrlKind::OpenSeaCollection {
                slug: parts[1].to_string(),
            };
        }
        if parts.len() >= 3 && (parts[0] == "assets" || parts[0] == "item") {
            return UrlKind::OpenSeaDrop {
                slug: parts[2].to_string(),
                chain: parts[1].to_string(),
            };
        }
    }

    if let Ok(parsed) = url::Url::parse(stripped)
        && let Some(host) = parsed.host_str()
    {
        let host_lc = host.to_ascii_lowercase();
        let segs: Vec<&str> = parsed.path().trim_matches('/').split('/').collect();

        // Zora URLs: https://zora.co/collect/<chain>:<0x...>[/<tokenId>]
        if (host_lc == "zora.co" || host_lc == "www.zora.co")
            && segs.len() >= 2
            && segs[0] == "collect"
            && let Some((chain_part, addr_part)) = segs[1].split_once(':')
            && is_contract_address(addr_part)
        {
            return UrlKind::LaunchpadDrop {
                platform: "zora".to_string(),
                chain: chain_part.to_ascii_lowercase(),
                contract: addr_part.to_ascii_lowercase(),
                token_id: segs
                    .get(2)
                    .filter(|s| !s.is_empty())
                    .map(|s| (*s).to_string()),
            };
        }

        // Highlight URLs: https://highlight.xyz/mint/<chain>:<0x...> or /mint/<0x...>
        if (host_lc == "highlight.xyz" || host_lc == "www.highlight.xyz")
            && segs.len() >= 2
            && segs[0] == "mint"
        {
            if let Some((chain_part, addr_part)) = segs[1].split_once(':')
                && is_contract_address(addr_part)
            {
                return UrlKind::LaunchpadDrop {
                    platform: "highlight".to_string(),
                    chain: chain_part.to_ascii_lowercase(),
                    contract: addr_part.to_ascii_lowercase(),
                    token_id: segs
                        .get(2)
                        .filter(|s| !s.is_empty())
                        .map(|s| (*s).to_string()),
                };
            }
            if is_contract_address(segs[1]) {
                return UrlKind::LaunchpadDrop {
                    platform: "highlight".to_string(),
                    chain: "ethereum".to_string(),
                    contract: segs[1].to_ascii_lowercase(),
                    token_id: segs
                        .get(2)
                        .filter(|s| !s.is_empty())
                        .map(|s| (*s).to_string()),
                };
            }
        }

        // Magic Eden EVM Mint Terminal: https://magiceden.io/mint-terminal/<chain>/<0x...>
        if (host_lc == "magiceden.io" || host_lc == "www.magiceden.io")
            && segs.len() >= 3
            && (segs[0] == "mint-terminal" || segs[0] == "launchpad")
            && is_contract_address(segs[2])
        {
            return UrlKind::LaunchpadDrop {
                platform: "magiceden".to_string(),
                chain: segs[1].to_ascii_lowercase(),
                contract: segs[2].to_ascii_lowercase(),
                token_id: None,
            };
        }

        // Thirdweb explorer URLs: https://thirdweb.com/<chain>/<0x...>
        if (host_lc == "thirdweb.com" || host_lc == "www.thirdweb.com")
            && segs.len() >= 2
            && is_contract_address(segs[1])
        {
            return UrlKind::LaunchpadDrop {
                platform: "thirdweb".to_string(),
                chain: segs[0].to_ascii_lowercase(),
                contract: segs[1].to_ascii_lowercase(),
                token_id: None,
            };
        }

        let is_explorer = matches!(
            host_lc.as_str(),
            "etherscan.io"
                | "www.etherscan.io"
                | "sepolia.etherscan.io"
                | "basescan.org"
                | "www.basescan.org"
                | "sepolia.basescan.org"
                | "arbiscan.io"
                | "www.arbiscan.io"
                | "sepolia.arbiscan.io"
                | "bscscan.com"
                | "www.bscscan.com"
                | "optimistic.etherscan.io"
                | "polygonscan.com"
                | "www.polygonscan.com"
                | "abscan.org"
                | "www.abscan.org"
        ) || host_lc.ends_with(".blockscout.com");
        if is_explorer
            && segs.len() >= 2
            && (segs[0] == "address" || segs[0] == "token")
            && is_contract_address(segs[1])
        {
            return UrlKind::EtherscanContract {
                address: segs[1].to_string(),
            };
        }
    }

    if value.starts_with("http://") || value.starts_with("https://") {
        return UrlKind::CustomSite {
            url: value.to_string(),
        };
    }

    UrlKind::Unknown
}

/// Infer the EVM chain ID from an OpenSea or block explorer URL when explicit.
pub fn infer_chain_id_from_url(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    match classify_url(trimmed) {
        UrlKind::OpenSeaDrop { chain, .. } | UrlKind::LaunchpadDrop { chain, .. } => {
            return match chain.to_ascii_lowercase().as_str() {
                "ethereum" | "eth" | "mainnet" => Some(1),
                "base" => Some(8453),
                "arbitrum" | "arb" | "arbitrum_one" | "arbitrum-one" => Some(42161),
                "bnb" | "bsc" | "binance" => Some(56),
                "optimism" | "op" | "oeth" => Some(10),
                "zora" => Some(7777777),
                "matic" | "polygon" => Some(137),
                "abstract" => Some(2741),
                "sepolia" | "eth-sepolia" => Some(11155111),
                "base_sepolia" | "base-sepolia" | "bsep" => Some(84532),
                "arbitrum_sepolia" | "arbitrum-sepolia" | "arb-sepolia" => Some(421614),
                "optimism_sepolia" | "optimism-sepolia" | "op-sepolia" => Some(11155420),
                "monad" | "monad-mainnet" | "monad_mainnet" => Some(143),
                "monad_testnet" | "monad-testnet" => Some(10143),
                "robinhood" | "robinhood-mainnet" | "rh" => Some(4663),
                "robinhood_testnet" | "robinhood-testnet" | "rh-testnet" => Some(46630),
                _ => None,
            };
        }
        _ => {}
    }

    let parsed = url::Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    match host.as_str() {
        "etherscan.io" | "www.etherscan.io" | "eth.blockscout.com" => Some(1),
        "basescan.org" | "www.basescan.org" | "base.blockscout.com" => Some(8453),
        "arbiscan.io" | "www.arbiscan.io" | "arbitrum.blockscout.com" => Some(42161),
        "bscscan.com" | "www.bscscan.com" => Some(56),
        "optimistic.etherscan.io" | "optimism.blockscout.com" => Some(10),
        "polygonscan.com" | "www.polygonscan.com" | "polygon.blockscout.com" => Some(137),
        "abscan.org" | "www.abscan.org" => Some(2741),
        "monadscan.com" | "www.monadscan.com" => Some(143),
        "testnet.monadexplorer.com" => Some(10143),
        "robinhoodchain.blockscout.com" => Some(4663),
        "explorer.testnet.chain.robinhood.com" => Some(46630),
        "sepolia.etherscan.io" | "eth-sepolia.blockscout.com" => Some(11155111),
        "sepolia.basescan.org" | "base-sepolia.blockscout.com" => Some(84532),
        "sepolia.arbiscan.io" | "arbitrum-sepolia.blockscout.com" => Some(421614),
        "sepolia-optimism.etherscan.io" | "optimism-sepolia.blockscout.com" => Some(11155420),
        "sepolia.scrollscan.com" | "scroll-sepolia.blockscout.com" => Some(534351),
        _ => None,
    }
}

/// Chain-specific Reservoir collections API v7 base URL.
pub fn reservoir_base_url_for_chain(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 => Some("https://api.reservoir.tools"),
        8453 => Some("https://api-base.reservoir.tools"),
        42161 => Some("https://api-arbitrum.reservoir.tools"),
        10 => Some("https://api-optimism.reservoir.tools"),
        137 => Some("https://api-polygon.reservoir.tools"),
        2741 => Some("https://api-abstract.reservoir.tools"),
        11155111 => Some("https://api-sepolia.reservoir.tools"),
        84532 => Some("https://api-base-sepolia.reservoir.tools"),
        _ => None,
    }
}

/// Chain-specific Blockscout ABI API base URL.
pub fn blockscout_base_url_for_chain(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 => Some("https://eth.blockscout.com/api"),
        8453 => Some("https://base.blockscout.com/api"),
        42161 => Some("https://arbitrum.blockscout.com/api"),
        10 => Some("https://optimism.blockscout.com/api"),
        137 => Some("https://polygon.blockscout.com/api"),
        4663 => Some("https://robinhoodchain.blockscout.com/api"),
        46630 => Some("https://explorer.testnet.chain.robinhood.com/api"),
        11155111 => Some("https://eth-sepolia.blockscout.com/api"),
        84532 => Some("https://base-sepolia.blockscout.com/api"),
        421614 => Some("https://arbitrum-sepolia.blockscout.com/api"),
        11155420 => Some("https://optimism-sepolia.blockscout.com/api"),
        534351 => Some("https://scroll-sepolia.blockscout.com/api"),
        _ => None,
    }
}

fn parse_opensea_timestamp(val: &serde_json::Value) -> Option<u64> {
    if let Some(n) = val.as_u64() {
        return Some(n);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Ok(n) = trimmed.parse::<u64>() {
            return Some(n);
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.timestamp().max(0) as u64);
        }
    }
    None
}

fn parse_opensea_price_wei(stage: &serde_json::Value) -> Option<String> {
    let raw = stage
        .get("price_wei")
        .or_else(|| stage.get("mint_price"))
        .or_else(|| stage.get("price").and_then(|p| p.get("value")))
        .or_else(|| stage.get("price"))?;
    if let Some(n) = raw.as_u64() {
        return Some(n.to_string());
    }
    if let Some(s) = raw.as_str() {
        let t = s.trim();
        if t.is_empty() {
            return None;
        }
        if t.eq_ignore_ascii_case("free") {
            return Some("0".to_string());
        }
        if t.bytes().all(|b| b.is_ascii_digit()) {
            return Some(t.to_string());
        }
        if let Ok(eth) = t.parse::<f64>()
            && eth >= 0.0
        {
            return Some(((eth * 1e18).round() as u128).to_string());
        }
    }
    None
}

/// Parses named off-chain drop stages (e.g. `Team`, `GTD`, `FCFS`, `Public`) from an
/// OpenSea API v2 `/api/v2/drops/{slug}` JSON payload into [`MintStage`] entries.
pub fn parse_opensea_drop_stages(
    json: &serde_json::Value,
    fallback_contract: Option<&str>,
) -> Vec<MintStage> {
    let Some(arr) = json
        .get("stages")
        .or_else(|| json.get("drop").and_then(|d| d.get("stages")))
        .or_else(|| {
            json.get("collection")
                .and_then(|c| c.get("drop"))
                .and_then(|d| d.get("stages"))
        })
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };

    let now_ts = chrono::Utc::now().timestamp().max(0) as u64;
    let contract = fallback_contract.unwrap_or("").to_string();
    let mut out = Vec::with_capacity(arr.len());

    for item in arr {
        let raw_name = item
            .get("label")
            .or_else(|| item.get("name"))
            .or_else(|| item.get("stage_name"))
            .or_else(|| item.get("stage_type"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Stage");

        let raw_kind = item
            .get("stage_type")
            .or_else(|| item.get("type"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();

        let is_public = raw_kind.contains("public") || raw_name.eq_ignore_ascii_case("public");
        let is_merkle = raw_kind.contains("merkle");
        let requires_signature = !is_public
            && (!is_merkle
                || item
                    .get("requires_signature")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false));
        let stage_kind = if is_public {
            "public"
        } else if is_merkle {
            "allowlist"
        } else {
            "signed"
        };

        let start_time = item
            .get("start_time")
            .or_else(|| item.get("start"))
            .and_then(parse_opensea_timestamp);
        let end_time = item
            .get("end_time")
            .or_else(|| item.get("end"))
            .and_then(parse_opensea_timestamp);

        let status = match (start_time, end_time) {
            (Some(st), Some(et)) if now_ts >= st && now_ts < et => "ACTIVE",
            (Some(st), _) if now_ts < st => "UPCOMING",
            (_, Some(et)) if now_ts >= et => "ENDED",
            (Some(_), None) => "UPCOMING",
            _ => "CONFIGURED",
        };

        let max_per_wallet = item
            .get("max_total_mintable_by_wallet")
            .or_else(|| item.get("max_per_wallet"))
            .or_else(|| item.get("limit_per_wallet"))
            .or_else(|| item.get("wallet_limit"))
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok());

        let (function_name, selector) = if is_public {
            ("mintPublic", platforms::seadrop::mint_public_selector())
        } else if is_merkle {
            (
                "mintAllowList",
                platforms::seadrop::mint_allowlist_selector(),
            )
        } else {
            ("mintSigned", platforms::seadrop::mint_signed_selector())
        };

        out.push(MintStage {
            name: raw_name.to_string(),
            stage_kind: stage_kind.to_string(),
            status: status.to_string(),
            function_name: function_name.to_string(),
            selector,
            contract: contract.clone(),
            price_wei: parse_opensea_price_wei(item),
            start_time,
            end_time,
            max_per_wallet,
            requires_merkle: is_merkle,
            requires_signature,
            merkle_root: item
                .get("merkle_root")
                .and_then(|v| v.as_str())
                .map(ToString::to_string),
        });
    }

    out
}

/// Fetches named off-chain drop stages from OpenSea API v2 `/api/v2/drops/{slug}`.
pub async fn fetch_opensea_drop_stages(
    slug: &str,
    api_key: Option<&str>,
    fallback_contract: Option<&str>,
) -> anyhow::Result<Vec<MintStage>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let url = format!("https://api.opensea.io/api/v2/drops/{}", slug.trim());
    let mut req = client
        .get(&url)
        .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header("x-api-key", key);
    }
    let json: serde_json::Value = req
        .send()
        .await
        .context("failed to call OpenSea drops API for stages")?
        .error_for_status()
        .context("OpenSea drops API returned HTTP error for stages")?
        .json()
        .await?;
    Ok(parse_opensea_drop_stages(&json, fallback_contract))
}

/// Per-stage eligibility item returned by OpenSea API v2 `/api/v2/drops/{slug}/eligibility`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct OpenSeaStageEligibility {
    pub name: String,
    pub stage_type: String,
    pub eligible: bool,
    pub mints_remaining: Option<u64>,
}

/// Result of checking a wallet against OpenSea Drops off-chain eligibility.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct OpenSeaWalletEligibility {
    pub eligible: bool,
    pub stages: Vec<OpenSeaStageEligibility>,
    pub source: String,
    pub note: String,
}

/// Parses OpenSea API v2 `/api/v2/drops/{slug}/eligibility` JSON into typed stage results.
pub fn parse_opensea_drop_eligibility(json: &serde_json::Value) -> OpenSeaWalletEligibility {
    let stage_arr = json
        .get("stages")
        .or_else(|| json.get("drop").and_then(|d| d.get("stages")))
        .and_then(|v| v.as_array());

    let mut stages = Vec::new();
    let mut any_eligible = false;

    if let Some(arr) = stage_arr {
        for item in arr {
            let name = item
                .get("label")
                .or_else(|| item.get("name"))
                .or_else(|| item.get("stage_type"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Stage")
                .to_string();
            let stage_type = item
                .get("stage_type")
                .or_else(|| item.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_ascii_lowercase();
            let eligible = item
                .get("eligible")
                .or_else(|| item.get("is_eligible"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mints_remaining = item
                .get("mints_remaining")
                .or_else(|| item.get("remaining"))
                .and_then(|v| v.as_u64());
            if eligible {
                any_eligible = true;
            }
            stages.push(OpenSeaStageEligibility {
                name,
                stage_type,
                eligible,
                mints_remaining,
            });
        }
    }

    let summary_parts: Vec<String> = stages
        .iter()
        .filter(|s| s.eligible)
        .map(|s| match s.mints_remaining {
            Some(r) => format!("{} ({r} left)", s.name),
            None => s.name.clone(),
        })
        .collect();
    let note = if summary_parts.is_empty() {
        "OpenSea API: not eligible for any listed stage".to_string()
    } else {
        format!("OpenSea API eligible: {}", summary_parts.join(", "))
    };

    OpenSeaWalletEligibility {
        eligible: any_eligible,
        stages,
        source: "opensea-eligibility-api".to_string(),
        note,
    }
}

/// Exact EIP-4361 statement required by OpenSea `/api/v2/auth/siwe/verify`.
pub const OPENSEA_SIWE_STATEMENT: &str = "Click to sign in and accept the Platform Terms of Service (https://opensea.io/tos) and Privacy Policy (https://opensea.io/privacy).";

/// Authenticated OpenSea SIWE session returned by `/api/v2/auth/siwe/verify`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenSeaSiweSession {
    pub wallet_address: String,
    pub bearer_token: Option<String>,
    pub cookie_header: Option<String>,
    pub obtained_at_secs: u64,
}

/// Request an instant free-tier OpenSea API key (valid 7 days, no signup required).
/// Endpoint: `POST https://api.opensea.io/api/v2/auth/keys`.
pub async fn request_opensea_free_api_key() -> anyhow::Result<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let resp = client
        .post("https://api.opensea.io/api/v2/auth/keys")
        .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .context("failed to request free OpenSea API key")?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!("OpenSea free key endpoint returned HTTP {status}: {body}");
    }
    let json: serde_json::Value =
        serde_json::from_str(&body).context("invalid JSON from OpenSea /auth/keys")?;
    json.get("api_key")
        .or_else(|| json.get("key"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("OpenSea /auth/keys response missing api_key field"))
}

/// Format an EVM 20-byte address with EIP-55 mixed-case checksum.
pub fn to_eip55_checksum(address: &str) -> String {
    let clean = address
        .trim()
        .strip_prefix("0x")
        .or_else(|| address.trim().strip_prefix("0X"))
        .unwrap_or(address.trim())
        .to_ascii_lowercase();
    if clean.len() != 40 || !clean.chars().all(|c| c.is_ascii_hexdigit()) {
        return address.trim().to_string();
    }
    let hash = Keccak256::digest(clean.as_bytes());
    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (i, ch) in clean.chars().enumerate() {
        let nibble = if i % 2 == 0 {
            hash[i / 2] >> 4
        } else {
            hash[i / 2] & 0x0f
        };
        if ch.is_ascii_alphabetic() && nibble >= 8 {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Build the exact EIP-4361 SIWE message text expected by OpenSea `/api/v2/auth/siwe/verify`.
/// Note: OpenSea rejects messages that include optional EIP-4361 fields or omit `Ethereum`.
pub fn build_opensea_siwe_message(address: &str, nonce: &str, issued_at_rfc3339: &str) -> String {
    let checksum = to_eip55_checksum(address);
    format!(
        "opensea.io wants you to sign in with your Ethereum account:\n{checksum}\n\n{OPENSEA_SIWE_STATEMENT}\n\nURI: https://opensea.io\nVersion: 1\nChain ID: 1\nNonce: {nonce}\nIssued At: {issued_at_rfc3339}"
    )
}

fn extract_set_cookie_pairs(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let mut pairs = Vec::new();
    for val in headers.get_all(reqwest::header::SET_COOKIE) {
        if let Ok(raw) = val.to_str()
            && let Some(first_part) = raw.split(';').next()
        {
            let trimmed = first_part.trim();
            if trimmed.contains('=') {
                pairs.push(trimmed.to_string());
            }
        }
    }
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

/// Step 1 of OpenSea headless SIWE: fetch a single-use nonce (`POST /api/v2/auth/siwe/nonce`).
pub async fn fetch_opensea_siwe_nonce(client: &reqwest::Client) -> anyhow::Result<String> {
    let resp = client
        .post("https://api.opensea.io/api/v2/auth/siwe/nonce")
        .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&serde_json::json!({ "accountType": "Ethereum" }))
        .send()
        .await
        .context("failed to call OpenSea SIWE nonce endpoint")?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!("OpenSea SIWE nonce returned HTTP {status}");
    }
    let json: serde_json::Value =
        serde_json::from_str(&body).context("invalid JSON from OpenSea SIWE nonce")?;
    json.get("nonce")
        .or_else(|| json.get("data").and_then(|d| d.get("nonce")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("OpenSea SIWE nonce response missing nonce field"))
}

/// Step 3 of OpenSea headless SIWE: verify signed message (`POST /api/v2/auth/siwe/verify`)
/// and return any Bearer JWT and/or session cookies granted for this wallet.
pub async fn verify_opensea_siwe_signature(
    client: &reqwest::Client,
    address: &str,
    nonce: &str,
    issued_at_rfc3339: &str,
    signature_hex: &str,
) -> anyhow::Result<OpenSeaSiweSession> {
    let checksum = to_eip55_checksum(address);
    let payload = serde_json::json!({
        "message": {
            "domain": "opensea.io",
            "address": checksum,
            "statement": OPENSEA_SIWE_STATEMENT,
            "uri": "https://opensea.io",
            "version": "1",
            "chainId": "1",
            "nonce": nonce,
            "issuedAt": issued_at_rfc3339,
            "accountType": "Ethereum"
        },
        "signature": signature_hex,
        "chainArch": "EVM"
    });
    let resp = client
        .post("https://api.opensea.io/api/v2/auth/siwe/verify")
        .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&payload)
        .send()
        .await
        .context("failed to call OpenSea SIWE verify endpoint")?;
    let status = resp.status();
    let cookie_header = extract_set_cookie_pairs(resp.headers());
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let short = body.chars().take(180).collect::<String>();
        anyhow::bail!("OpenSea SIWE verify returned HTTP {status}: {short}");
    }
    let json: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let bearer_token = json
        .get("access_token")
        .or_else(|| json.get("accessToken"))
        .or_else(|| json.get("token"))
        .or_else(|| json.get("jwt"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if bearer_token.is_none() && cookie_header.is_none() {
        anyhow::bail!("OpenSea SIWE verify succeeded but returned neither token nor cookie");
    }
    Ok(OpenSeaSiweSession {
        wallet_address: address.to_ascii_lowercase(),
        bearer_token,
        cookie_header,
        obtained_at_secs: chrono::Utc::now().timestamp().max(0) as u64,
    })
}

/// Checks a single wallet's off-chain OpenSea Drops eligibility (no allowlist file needed).
/// - Uses `GET /api/v2/drops/{slug}/eligibility` when a wallet-scoped `Bearer` token or SIWE cookie is supplied.
/// - Otherwise probes `POST /api/v2/drops/{slug}/mint` read-only (does NOT sign or broadcast)
///   to see if the backend grants a live stage payload for `minter`.
pub async fn fetch_opensea_drop_eligibility(
    slug: &str,
    minter: &str,
    api_key: &str,
    wallet_bearer_token: Option<&str>,
) -> anyhow::Result<OpenSeaWalletEligibility> {
    fetch_opensea_drop_eligibility_with_session(slug, minter, api_key, wallet_bearer_token, None)
        .await
}

/// Same as [`fetch_opensea_drop_eligibility`], plus optional SIWE `Cookie` header support.
pub async fn fetch_opensea_drop_eligibility_with_session(
    slug: &str,
    minter: &str,
    api_key: &str,
    wallet_bearer_token: Option<&str>,
    cookie_header: Option<&str>,
) -> anyhow::Result<OpenSeaWalletEligibility> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let trimmed_slug = slug.trim();
    let key = api_key.trim();

    let bearer = wallet_bearer_token.map(str::trim).filter(|t| !t.is_empty());
    let cookie = cookie_header.map(str::trim).filter(|c| !c.is_empty());

    if bearer.is_some() || cookie.is_some() {
        let url = format!("https://api.opensea.io/api/v2/drops/{trimmed_slug}/eligibility");
        let mut req = client
            .get(&url)
            .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/json")
            .header("x-api-key", key);
        if let Some(tok) = bearer {
            req = req.bearer_auth(tok);
        }
        if let Some(ck) = cookie {
            req = req.header(reqwest::header::COOKIE, ck);
        }
        let resp = req
            .send()
            .await
            .context("failed to call OpenSea drops eligibility API")?;
        if resp.status().is_success() {
            let json: serde_json::Value = resp.json().await?;
            return Ok(parse_opensea_drop_eligibility(&json));
        }
        let status = resp.status();
        anyhow::bail!("OpenSea eligibility endpoint returned HTTP {status}");
    }

    // Read-only probe via POST /api/v2/drops/{slug}/mint (returns unsigned tx metadata only; never signs/sends).
    let mint_url = format!("https://api.opensea.io/api/v2/drops/{trimmed_slug}/mint");
    let resp = client
        .post(&mint_url)
        .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
        .header("x-api-key", key)
        .json(&serde_json::json!({
            "minter": minter.trim(),
            "quantity": 1
        }))
        .send()
        .await
        .context("failed to probe OpenSea drops mint eligibility")?;

    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if status.is_success() {
        let val: serde_json::Value = serde_json::from_str(&body_text).unwrap_or_default();
        let stage_type = val
            .get("stage_type")
            .or_else(|| val.get("stage").and_then(|s| s.get("stage_type")))
            .and_then(|v| v.as_str())
            .unwrap_or("active")
            .to_string();
        let stage_name = val
            .get("stage_name")
            .or_else(|| val.get("label"))
            .or_else(|| val.get("stage").and_then(|s| s.get("label")))
            .and_then(|v| v.as_str())
            .unwrap_or(&stage_type)
            .to_string();
        return Ok(OpenSeaWalletEligibility {
            eligible: true,
            stages: vec![OpenSeaStageEligibility {
                name: stage_name.clone(),
                stage_type,
                eligible: true,
                mints_remaining: None,
            }],
            source: "opensea-mint-probe".to_string(),
            note: format!("OpenSea API eligible for live stage: {stage_name}"),
        });
    }

    // Distinguish auth errors from genuine not-eligible / inactive responses.
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        anyhow::bail!(
            "OpenSea off-chain eligibility requires a wallet-scoped Bearer token (read:eligibility) or valid API key (HTTP {status})"
        );
    }
    let short_err = body_text.chars().take(180).collect::<String>();
    Ok(OpenSeaWalletEligibility {
        eligible: false,
        stages: Vec::new(),
        source: "opensea-mint-probe".to_string(),
        note: format!("OpenSea API (HTTP {status}): {short_err}"),
    })
}

/// Keccak256 topic0 for SeaDrop's `AllowListUpdated(address,bytes32,bytes32,string[],string)`.
pub fn seadrop_allowlist_updated_topic0() -> String {
    let sig = "AllowListUpdated(address,bytes32,bytes32,string[],string)";
    format!("0x{}", hex::encode(Keccak256::digest(sig.as_bytes())))
}

/// Decode `(newMerkleRoot, allowListURI)` from a SeaDrop `AllowListUpdated` event log.
pub fn decode_allowlist_updated_log(log: &serde_json::Value) -> Option<(String, String)> {
    let topics = log.get("topics")?.as_array()?;
    let new_root = topics.get(3)?.as_str()?.to_ascii_lowercase();
    let data_hex = log
        .get("data")?
        .as_str()?
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    let bytes = hex::decode(data_hex).ok()?;
    // ABI layout of non-indexed params: `(string[] publicKeyURI, string allowListURI)`
    // word 0 = offset to publicKeyURI, word 1 = offset to allowListURI
    if bytes.len() < 64 {
        return None;
    }
    let uri_offset = usize::try_from(u64::from_be_bytes(bytes[56..64].try_into().ok()?)).ok()?;
    if bytes.len() < uri_offset.saturating_add(32) {
        return None;
    }
    let uri_len = usize::try_from(u64::from_be_bytes(
        bytes[uri_offset + 24..uri_offset + 32].try_into().ok()?,
    ))
    .ok()?;
    let start = uri_offset + 32;
    let end = start.saturating_add(uri_len);
    if bytes.len() < end || uri_len == 0 {
        return None;
    }
    let uri = std::str::from_utf8(&bytes[start..end])
        .ok()?
        .trim()
        .to_string();
    (!uri.is_empty()).then_some((new_root, uri))
}

/// Convert `ipfs://...` or `https://...` allowlist URIs into ordered candidate HTTP URLs.
pub fn resolve_ipfs_urls(uri: &str) -> Vec<String> {
    let trimmed = uri.trim();
    if let Some(cid) = trimmed.strip_prefix("ipfs://") {
        let path = cid.trim_start_matches("ipfs/").trim_start_matches('/');
        vec![
            format!("https://ipfs.io/ipfs/{path}"),
            format!("https://cloudflare-ipfs.com/ipfs/{path}"),
            format!("https://gateway.pinata.cloud/ipfs/{path}"),
        ]
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        vec![trimmed.to_string()]
    } else {
        Vec::new()
    }
}

/// Extract lowercase `0x...` wallet addresses from arbitrary JSON/CSV/newline allowlist payloads.
pub fn parse_allowlist_addresses_flexible(raw: &str) -> Vec<String> {
    let mut found = std::collections::HashSet::new();
    let trimmed = raw.trim();

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        fn collect(v: &serde_json::Value, out: &mut std::collections::HashSet<String>) {
            match v {
                serde_json::Value::String(s) => {
                    let cand = s.trim();
                    if is_contract_address(cand) {
                        out.insert(cand.to_ascii_lowercase());
                    }
                }
                serde_json::Value::Array(arr) => {
                    for item in arr {
                        collect(item, out);
                    }
                }
                serde_json::Value::Object(map) => {
                    for (k, inner) in map {
                        if is_contract_address(k.trim()) {
                            out.insert(k.trim().to_ascii_lowercase());
                        }
                        if matches!(
                            k.to_ascii_lowercase().as_str(),
                            "address" | "wallet" | "minter" | "allowlist" | "addresses" | "items"
                        ) || matches!(
                            inner,
                            serde_json::Value::Array(_) | serde_json::Value::Object(_)
                        ) {
                            collect(inner, out);
                        }
                    }
                }
                _ => {}
            }
        }
        collect(&val, &mut found);
    }

    if found.is_empty() {
        for token in trimmed.split(|c: char| !c.is_ascii_hexdigit() && c != 'x' && c != 'X') {
            if is_contract_address(token) {
                found.insert(token.to_ascii_lowercase());
            }
        }
    }

    let mut sorted: Vec<String> = found.into_iter().collect();
    sorted.sort();
    sorted
}

/// Method 2: Auto-fetch SeaDrop `AllowListUpdated` event logs for `nft_contract` and download
/// any public `allowListURI` (IPFS/HTTPS) without requiring the user to import a file.
pub async fn fetch_seadrop_allowlist_uri_addresses(
    pool: &rpc::RpcPool,
    seadrop_contract: &str,
    nft_contract: &str,
) -> anyhow::Result<Option<(String, String, Vec<String>)>> {
    let nft_clean = nft_contract
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase();
    if nft_clean.len() != 40 {
        return Ok(None);
    }
    let nft_topic = format!("0x{nft_clean:0>64}");
    let topic0 = seadrop_allowlist_updated_topic0();
    let latest = rpc::BlockProvider::current_block(pool).await.unwrap_or(0);
    // Query a bounded lookback window first so free/rate-limited RPCs respond reliably.
    let from_block = latest.saturating_sub(200_000);
    let filter = serde_json::json!({
        "address": seadrop_contract.trim(),
        "fromBlock": format!("0x{from_block:x}"),
        "toBlock": "latest",
        "topics": [topic0, nft_topic]
    });
    let logs = match pool.get_logs(filter).await {
        Ok(l) => l,
        Err(_) => return Ok(None),
    };
    let Some((merkle_root, uri)) = logs.iter().rev().find_map(decode_allowlist_updated_log) else {
        return Ok(None);
    };
    let urls = resolve_ipfs_urls(&uri);
    if urls.is_empty() {
        return Ok(None);
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    for url in urls {
        if let Ok(resp) = client
            .get(&url)
            .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
            .send()
            .await
            && resp.status().is_success()
            && let Ok(body) = resp.text().await
        {
            let addrs = parse_allowlist_addresses_flexible(&body);
            if !addrs.is_empty() {
                return Ok(Some((merkle_root, uri, addrs)));
            }
        }
    }
    Ok(None)
}

const EIP1967_IMPL_SLOT: &str =
    "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc";
const EIP1967_BEACON_SLOT: &str =
    "0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50";
const BEACON_IMPLEMENTATION_SELECTOR: &str = "0x5c60da1b";

/// Extract EIP-1167 minimal proxy clone target address from runtime bytecode.
pub fn extract_eip1167_implementation(bytecode_hex: &str) -> Option<String> {
    let body = bytecode_hex
        .trim()
        .strip_prefix("0x")
        .unwrap_or(bytecode_hex)
        .to_ascii_lowercase();
    let prefix = "363d3d373d3d3d363d73";
    let suffix = "5af43d82803e903d91602b57fd5bf3";
    let idx = body.find(prefix)?;
    let addr_start = idx + prefix.len();
    let addr_end = addr_start + 40;
    if body.len() < addr_end + suffix.len() {
        return None;
    }
    if &body[addr_end..addr_end + suffix.len()] != suffix {
        return None;
    }
    let addr = format!("0x{}", &body[addr_start..addr_end]);
    is_contract_address(&addr).then_some(addr)
}

fn non_zero_address_from_storage_word(word_hex: &str) -> Option<String> {
    let body = word_hex
        .trim()
        .strip_prefix("0x")
        .unwrap_or(word_hex)
        .to_ascii_lowercase();
    if body.len() < 40 {
        return None;
    }
    let tail = &body[body.len() - 40..];
    if tail.chars().all(|c| c == '0') || !tail.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("0x{tail}"))
}

/// Resolve proxy implementation address for EIP-1167 clones, EIP-1967 proxies, and EIP-1967 beacons.
pub async fn resolve_proxy_implementation<C>(address: &str, chain: &C) -> Option<String>
where
    C: ChainReadProvider + ?Sized,
{
    if let Ok(code) = chain.code(address).await
        && let Some(impl_addr) = extract_eip1167_implementation(&code)
    {
        return Some(impl_addr);
    }

    if let Ok(slot_val) = chain.storage_at(address, EIP1967_IMPL_SLOT).await
        && let Some(impl_addr) = non_zero_address_from_storage_word(&slot_val)
    {
        return Some(impl_addr);
    }

    if let Ok(beacon_val) = chain.storage_at(address, EIP1967_BEACON_SLOT).await
        && let Some(beacon_addr) = non_zero_address_from_storage_word(&beacon_val)
        && let Ok(impl_word) = chain
            .eth_call(&beacon_addr, BEACON_IMPLEMENTATION_SELECTOR)
            .await
        && let Some(impl_addr) = non_zero_address_from_storage_word(&impl_word)
    {
        return Some(impl_addr);
    }

    None
}

pub fn score_mint_function(function: &FunctionDescriptor) -> u32 {
    let name = function.name.to_lowercase();
    if name == "mintseadrop" {
        return 0;
    }
    let base: u32 = match name.as_str() {
        "mint" => 100,
        "publicmint" | "mintpublic" => 90,
        "claim" => 70,
        "purchase" | "buy" => 60,
        "drop" | "redeem" => 50,
        value if value.starts_with("mint") => 40,
        value if value.starts_with("claim") => 30,
        _ => return 0,
    };
    let mut score = base;

    if function.payable {
        score += 20;
    }
    if function.inputs.as_slice() == ["uint256"] {
        score += 30;
    }
    if function.inputs.iter().any(|input| input == "bytes32[]") {
        score += 15;
    }
    if matches!(function.visibility.as_str(), "external" | "public") {
        score += 10;
    }
    if name.contains("admin") || name.contains("owner") {
        score = score.saturating_sub(50);
    }
    if name.contains("test") || name.contains("dev") {
        score = score.saturating_sub(30);
    }

    score
}

pub fn rank_mint_functions(abi: &ResolvedAbi) -> Vec<FunctionCandidate> {
    let mut candidates: Vec<FunctionCandidate> = abi
        .functions
        .iter()
        .filter_map(|function| {
            let score = score_mint_function(function);
            (score > 0).then(|| FunctionCandidate {
                name: function.name.clone(),
                selector: function.selector.clone(),
                score,
                payable: function.payable,
            })
        })
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.score));
    candidates
}

pub fn compute_confidence(report: &DetectionReport) -> Confidence {
    let mut score = 0;
    if !report.contracts_found.is_empty() {
        score += 30;
    }
    if report.abi.is_some() {
        score += 30;
    }
    if report
        .mint_function
        .as_ref()
        .is_some_and(|function| function.score >= 150)
        || report.mint_target.is_some()
    {
        score += 20;
    }
    if report.price_wei.is_some() {
        score += 10;
    }

    match score {
        0..=49 => Confidence::Low,
        50..=79 => Confidence::Medium,
        _ => Confidence::High,
    }
}

impl MockDetectionService {
    pub fn mock() -> Self {
        Self::new(MockContractResolver, MockAbiResolver)
    }
}

impl SourcifyAbiResolver {
    pub fn new(base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid Sourcify base URL")?;
        Ok(Self {
            base_url,
            client: http_client(),
        })
    }
}

impl EtherscanAbiResolver {
    pub fn new(api_key: impl Into<String>, base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let api_key = api_key.into();
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid Etherscan base URL")?;
        Ok(Self {
            api_key,
            base_url,
            client: http_client(),
        })
    }
}

impl BlockscoutAbiResolver {
    pub fn new(base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid Blockscout base URL")?;
        Ok(Self {
            base_url,
            client: http_client(),
        })
    }
}

impl ReservoirContractResolver {
    pub fn new(base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid Reservoir base URL")?;
        Ok(Self {
            base_url,
            api_key: None,
            client: http_client(),
        })
    }

    pub fn with_api_key(mut self, api_key: Option<String>) -> Self {
        self.api_key = api_key.filter(|value| !value.trim().is_empty());
        self
    }
}

impl OpenSeaHtmlContractResolver {
    pub fn new(base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let base_url = url::Url::parse(base_url.as_ref()).context("invalid OpenSea base URL")?;
        Ok(Self {
            api_base_url: base_url.clone(),
            base_url,
            api_key: None,
            client: http_client(),
        })
    }

    pub fn with_api_base_url(mut self, api_base_url: impl AsRef<str>) -> anyhow::Result<Self> {
        self.api_base_url =
            url::Url::parse(api_base_url.as_ref()).context("invalid OpenSea API base URL")?;
        Ok(self)
    }

    pub fn with_api_key(mut self, api_key: Option<String>) -> Self {
        self.api_key = api_key.filter(|value| !value.trim().is_empty());
        self
    }

    async fn resolve_contracts_via_drops_api(
        &self,
        slug: &str,
    ) -> anyhow::Result<Vec<CandidateContract>> {
        let mut request = self
            .client
            .get(self.api_base_url.join(&format!("/api/v2/drops/{slug}"))?)
            .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT);
        if let Some(api_key) = &self.api_key {
            request = request.header("x-api-key", api_key);
        }
        let response: serde_json::Value = request
            .send()
            .await
            .context("failed to call OpenSea drops API")?
            .error_for_status()
            .context("OpenSea drops API returned HTTP error")?
            .json()
            .await
            .context("failed to decode OpenSea drops response")?;

        let mut addrs = Vec::new();
        for candidate in [
            response.get("contract_address").and_then(|v| v.as_str()),
            response
                .get("contract")
                .and_then(|c| c.get("address"))
                .and_then(|v| v.as_str()),
            response
                .get("drop")
                .and_then(|d| d.get("contract_address"))
                .and_then(|v| v.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            if is_contract_address(candidate) {
                let lc = candidate.to_ascii_lowercase();
                if !addrs.contains(&lc) {
                    addrs.push(lc);
                }
            }
        }
        if let Some(contracts) = response
            .get("collection")
            .and_then(|c| c.get("contracts"))
            .and_then(|v| v.as_array())
        {
            for item in contracts {
                if let Some(addr) = item.get("address").and_then(|v| v.as_str())
                    && is_contract_address(addr)
                {
                    let lc = addr.to_ascii_lowercase();
                    if !addrs.contains(&lc) {
                        addrs.push(lc);
                    }
                }
            }
        }

        Ok(addrs
            .into_iter()
            .map(|address| CandidateContract {
                address,
                score: 95,
                verified: true,
                source: "opensea-drops-api".to_string(),
            })
            .collect())
    }

    async fn resolve_contracts_via_api(
        &self,
        slug: &str,
    ) -> anyhow::Result<Vec<CandidateContract>> {
        let mut request = self
            .client
            .get(
                self.api_base_url
                    .join(&format!("/api/v2/collections/{slug}"))?,
            )
            .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT);
        if let Some(api_key) = &self.api_key {
            request = request.header("x-api-key", api_key);
        }
        let response = request
            .send()
            .await
            .context("failed to call OpenSea collections API")?
            .error_for_status()
            .context("OpenSea collections API returned HTTP error")?
            .json::<OpenSeaCollectionResponse>()
            .await
            .context("failed to decode OpenSea collections response")?;

        Ok(response
            .contracts
            .into_iter()
            .filter_map(|contract| {
                is_contract_address(&contract.address).then(|| CandidateContract {
                    address: contract.address.to_ascii_lowercase(),
                    score: 90,
                    verified: true,
                    source: "opensea-api".to_string(),
                })
            })
            .collect())
    }
}

impl<P, F> HybridContractResolver<P, F> {
    pub fn new(primary: P, fallback: F) -> Self {
        Self { primary, fallback }
    }
}

impl EconomicalAbiResolver {
    pub fn new(
        sourcify: SourcifyAbiResolver,
        etherscan: Option<EtherscanAbiResolver>,
        blockscout: Option<BlockscoutAbiResolver>,
    ) -> Self {
        Self {
            sourcify,
            etherscan,
            blockscout,
            bytecode: None,
        }
    }

    pub fn with_bytecode_fallback(mut self, chain: ChainReadBackend) -> Self {
        self.bytecode = Some(BytecodeHeuristicAbiResolver::new(chain));
        self
    }
}

impl<R, A> DetectionService<R, A, NoopChainReadProvider>
where
    R: ContractResolver,
    A: AbiResolver,
{
    pub fn new(contract_resolver: R, abi_resolver: A) -> Self {
        Self::new_with_chain(contract_resolver, abi_resolver, NoopChainReadProvider)
    }
}

impl<R, A, C> DetectionService<R, A, C>
where
    R: ContractResolver,
    A: AbiResolver,
    C: ChainReadProvider,
{
    pub fn new_with_chain(contract_resolver: R, abi_resolver: A, chain: C) -> Self {
        Self {
            contract_resolver,
            abi_resolver,
            chain,
        }
    }

    pub async fn analyze(&self, request: DetectionRequest) -> anyhow::Result<DetectionReport> {
        let started_at = Instant::now();
        let url_kind = classify_url(&request.url);
        let mut warnings = Vec::new();
        let contracts_found = match self.contract_resolver.resolve_contracts(&url_kind).await {
            Ok(contracts) => contracts,
            Err(error) => {
                tracing::warn!(error = %error, "contract resolver failed");
                warnings.push("contract resolver unavailable".to_string());
                Vec::new()
            }
        };
        let selected_contract = contracts_found
            .first()
            .map(|contract| contract.address.clone());
        let proxy_impl = match selected_contract.as_deref() {
            Some(address) => resolve_proxy_implementation(address, &self.chain).await,
            None => None,
        };
        let abi = match selected_contract.as_deref() {
            Some(address) => {
                let mut resolved = match self
                    .abi_resolver
                    .resolve_abi(address, request.chain_id)
                    .await
                {
                    Ok(value) => Some(value),
                    Err(error) => {
                        tracing::warn!(error = %error, "abi resolver failed for contract");
                        None
                    }
                };
                if let Some(impl_addr) = &proxy_impl {
                    let needs_impl_abi = resolved
                        .as_ref()
                        .map(|a| {
                            rank_mint_functions(a).is_empty()
                                && !platforms::seadrop::is_seadrop_collection(a)
                        })
                        .unwrap_or(true);
                    if needs_impl_abi
                        && let Ok(mut impl_abi) = self
                            .abi_resolver
                            .resolve_abi(impl_addr, request.chain_id)
                            .await
                    {
                        impl_abi.is_proxy = true;
                        impl_abi.implementation = Some(impl_addr.clone());
                        resolved = Some(impl_abi);
                    } else if let Some(existing) = resolved.as_mut() {
                        existing.is_proxy = true;
                        existing.implementation = Some(impl_addr.clone());
                    }
                }
                if resolved.is_none() {
                    warnings.push("ABI provider unavailable".to_string());
                }
                resolved
            }
            None => None,
        };
        let mint_function = abi
            .as_ref()
            .and_then(|resolved| rank_mint_functions(resolved).into_iter().next());
        let mut mint_target: Option<MintTargetCandidate> = None;
        let mut stages: Vec<MintStage> = Vec::new();
        let mut sale_state: Option<SaleState> = None;
        let mut price_wei: Option<String> = None;
        let mut max_per_tx: Option<u32> = None;

        // Direct on-chain SeaDrop probe — works even for unverified EIP-1167 clones or when ABI failed!
        if let Some(address) = selected_contract.as_deref() {
            let abi_is_seadrop = abi
                .as_ref()
                .is_some_and(platforms::seadrop::is_seadrop_collection);
            match platforms::seadrop::detect_seadrop_direct(address, &self.chain).await {
                Ok(Some(detection)) => {
                    price_wei = detection.target.value_wei.clone();
                    max_per_tx = detection.target.max_per_wallet;
                    warnings.extend(detection.warnings);
                    sale_state = Some(SaleState {
                        active: detection.sale.active,
                        start_time: detection.sale.start_time,
                        end_time: detection.sale.end_time,
                        max_per_wallet: detection.sale.max_per_wallet,
                        max_per_tx: None,
                    });
                    let now_ts = chrono::Utc::now().timestamp() as u64;
                    if let (Some(st), Some(et)) =
                        (detection.sale.start_time, detection.sale.end_time)
                        && et > 0
                    {
                        let status = if st <= now_ts && now_ts < et {
                            "LIVE"
                        } else if now_ts < st {
                            "UPCOMING"
                        } else {
                            "ENDED"
                        };
                        stages.push(MintStage {
                            name: "SeaDrop Public Stage".to_string(),
                            stage_kind: "public".to_string(),
                            status: status.to_string(),
                            function_name: "mintPublic".to_string(),
                            selector: platforms::seadrop::mint_public_selector(),
                            contract: detection.target.contract.clone(),
                            price_wei: detection.target.value_wei.clone(),
                            start_time: Some(st),
                            end_time: Some(et),
                            max_per_wallet: detection.sale.max_per_wallet,
                            requires_merkle: false,
                            requires_signature: false,
                            merkle_root: None,
                        });
                    }
                    if let Some(root) = &detection.target.allowlist_merkle_root {
                        stages.push(MintStage {
                            name: "SeaDrop Allowlist (GTD / Merkle)".to_string(),
                            stage_kind: "allowlist".to_string(),
                            status: "CONFIGURED".to_string(),
                            function_name: "mintAllowList".to_string(),
                            selector: platforms::seadrop::mint_allowlist_selector(),
                            contract: detection.target.contract.clone(),
                            price_wei: None,
                            start_time: None,
                            end_time: None,
                            max_per_wallet: None,
                            requires_merkle: true,
                            requires_signature: false,
                            merkle_root: Some(root.clone()),
                        });
                    }
                    if !detection.target.signed_mint_signers.is_empty() {
                        stages.push(MintStage {
                            name: "SeaDrop Server-Signed Stage".to_string(),
                            stage_kind: "signed".to_string(),
                            status: "CONFIGURED".to_string(),
                            function_name: "mintSigned".to_string(),
                            selector: platforms::seadrop::mint_signed_selector(),
                            contract: detection.target.contract.clone(),
                            price_wei: None,
                            start_time: None,
                            end_time: None,
                            max_per_wallet: None,
                            requires_merkle: false,
                            requires_signature: true,
                            merkle_root: None,
                        });
                    }
                    let fee_rec_value = detection.target.fee_recipient.clone();
                    let arguments = if detection.target.function_name == "mintPublic" {
                        vec![
                            MintArgument {
                                name: "nftContract".to_string(),
                                kind: "address".to_string(),
                                source: "constant".to_string(),
                                value: Some(address.to_string()),
                            },
                            MintArgument {
                                name: "feeRecipient".to_string(),
                                kind: "address".to_string(),
                                source: if fee_rec_value.is_some() {
                                    "onchain".to_string()
                                } else {
                                    "runtime".to_string()
                                },
                                value: fee_rec_value,
                            },
                            MintArgument {
                                name: "minterIfNotPayer".to_string(),
                                kind: "address".to_string(),
                                source: "runtime".to_string(),
                                value: None,
                            },
                            MintArgument {
                                name: "quantity".to_string(),
                                kind: "uint256".to_string(),
                                source: "user".to_string(),
                                value: Some("1".to_string()),
                            },
                        ]
                    } else {
                        vec![
                            MintArgument {
                                name: "nftContract".to_string(),
                                kind: "address".to_string(),
                                source: "constant".to_string(),
                                value: Some(address.to_string()),
                            },
                            MintArgument {
                                name: "feeRecipient".to_string(),
                                kind: "address".to_string(),
                                source: "onchain".to_string(),
                                value: fee_rec_value,
                            },
                        ]
                    };
                    mint_target = Some(MintTargetCandidate {
                        platform: detection.target.platform,
                        contract: detection.target.contract,
                        function_name: detection.target.function_name,
                        selector: detection.target.selector,
                        payable: detection.target.payable,
                        value_wei: detection.target.value_wei,
                        arguments,
                        confidence: if detection.sale.active == Some(true) {
                            95
                        } else {
                            80
                        },
                    });
                }
                Ok(None) => {
                    if abi_is_seadrop {
                        warnings.push(
                            "OpenSea SeaDrop collection: SeaDrop public drop unavailable on chain"
                                .to_string(),
                        );
                    }
                }
                Err(error) => {
                    if abi_is_seadrop {
                        tracing::warn!(error = %error, "seadrop adapter failed");
                        warnings.push("SeaDrop adapter failed".to_string());
                    }
                }
            }
        }

        if let (Some(address), Some(resolved_abi)) = (selected_contract.as_deref(), abi.as_ref()) {
            if mint_target.is_none() && platforms::thirdweb::is_thirdweb_drop(resolved_abi) {
                match platforms::thirdweb::detect_thirdweb_target(
                    address,
                    resolved_abi,
                    &self.chain,
                )
                .await
                {
                    Ok(Some(detection)) => {
                        price_wei = detection.target.value_wei.clone();
                        sale_state = Some(SaleState {
                            active: None,
                            start_time: None,
                            end_time: None,
                            max_per_wallet: detection.target.max_per_wallet,
                            max_per_tx: None,
                        });
                        warnings.extend(detection.warnings);
                        mint_target = Some(MintTargetCandidate {
                            platform: detection.target.platform,
                            contract: detection.target.contract,
                            function_name: detection.target.function_name,
                            selector: detection.target.selector,
                            payable: detection.target.payable,
                            value_wei: detection.target.value_wei,
                            arguments: vec![
                                MintArgument {
                                    name: "receiver".to_string(),
                                    kind: "address".to_string(),
                                    source: "runtime".to_string(),
                                    value: None,
                                },
                                MintArgument {
                                    name: "quantity".to_string(),
                                    kind: "uint256".to_string(),
                                    source: "user".to_string(),
                                    value: None,
                                },
                                MintArgument {
                                    name: "currency".to_string(),
                                    kind: "address".to_string(),
                                    source: "claimCondition".to_string(),
                                    value: detection.target.currency,
                                },
                                MintArgument {
                                    name: "pricePerToken".to_string(),
                                    kind: "uint256".to_string(),
                                    source: "claimCondition".to_string(),
                                    value: detection.target.price_per_token_wei,
                                },
                                MintArgument {
                                    name: "allowlistProof".to_string(),
                                    kind: "tuple".to_string(),
                                    source: if detection.target.allowlist_required {
                                        "allowlist"
                                    } else {
                                        "empty"
                                    }
                                    .to_string(),
                                    value: None,
                                },
                                MintArgument {
                                    name: "data".to_string(),
                                    kind: "bytes".to_string(),
                                    source: "empty".to_string(),
                                    value: Some("0x".to_string()),
                                },
                            ],
                            confidence: if detection.target.allowlist_required {
                                55
                            } else {
                                80
                            },
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(error = %error, "thirdweb adapter failed");
                        warnings.push("Thirdweb adapter failed".to_string());
                    }
                }
            }

            if mint_target.is_none() && platforms::zora::is_zora_drop(resolved_abi) {
                match platforms::zora::detect_zora_target(address, resolved_abi, &self.chain).await
                {
                    Ok(Some(detection)) => {
                        price_wei = detection.target.value_wei.clone();
                        sale_state = Some(SaleState {
                            active: detection.target.active,
                            start_time: detection.target.start_time,
                            end_time: detection.target.end_time,
                            max_per_wallet: detection.target.max_per_wallet,
                            max_per_tx: None,
                        });
                        warnings.extend(detection.warnings);
                        let zora_arguments = if detection.target.platform == "Zora-1155" {
                            if detection.target.function_name == "mintWithRewards" {
                                vec![
                                    MintArgument {
                                        name: "minter".to_string(),
                                        kind: "address".to_string(),
                                        source: "config".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "tokenId".to_string(),
                                        kind: "uint256".to_string(),
                                        source: "config".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "quantity".to_string(),
                                        kind: "uint256".to_string(),
                                        source: "user".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "minterArguments".to_string(),
                                        kind: "bytes".to_string(),
                                        source: "wallet".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "mintReferral".to_string(),
                                        kind: "address".to_string(),
                                        source: "constant".to_string(),
                                        value: Some(
                                            "0x0000000000000000000000000000000000000000"
                                                .to_string(),
                                        ),
                                    },
                                ]
                            } else {
                                vec![
                                    MintArgument {
                                        name: "minter".to_string(),
                                        kind: "address".to_string(),
                                        source: "config".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "tokenId".to_string(),
                                        kind: "uint256".to_string(),
                                        source: "config".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "quantity".to_string(),
                                        kind: "uint256".to_string(),
                                        source: "user".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "rewardsRecipients".to_string(),
                                        kind: "address[]".to_string(),
                                        source: "constant".to_string(),
                                        value: Some("[]".to_string()),
                                    },
                                    MintArgument {
                                        name: "minterArguments".to_string(),
                                        kind: "bytes".to_string(),
                                        source: "wallet".to_string(),
                                        value: None,
                                    },
                                ]
                            }
                        } else {
                            vec![MintArgument {
                                name: "quantity".to_string(),
                                kind: "uint256".to_string(),
                                source: "user".to_string(),
                                value: None,
                            }]
                        };
                        mint_target = Some(MintTargetCandidate {
                            platform: detection.target.platform,
                            contract: detection.target.contract,
                            function_name: detection.target.function_name,
                            selector: detection.target.selector,
                            payable: detection.target.payable,
                            value_wei: detection.target.value_wei,
                            arguments: zora_arguments,
                            confidence: if detection.target.active == Some(false) {
                                55
                            } else {
                                80
                            },
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(error = %error, "zora adapter failed");
                        warnings.push("Zora adapter failed".to_string());
                    }
                }
            }

            match platforms::generic::detect_generic_sale(address, resolved_abi, &self.chain).await
            {
                Ok(generic) => {
                    if price_wei.is_none() {
                        price_wei = generic.price_wei;
                    }
                    if max_per_tx.is_none() {
                        max_per_tx = generic.max_per_tx;
                    }
                    if let Some(probed_sale) = generic.sale_state {
                        sale_state = Some(match sale_state.take() {
                            Some(existing) => SaleState {
                                active: existing.active.or(probed_sale.active),
                                start_time: existing.start_time.or(probed_sale.start_time),
                                end_time: existing.end_time.or(probed_sale.end_time),
                                max_per_wallet: existing
                                    .max_per_wallet
                                    .or(probed_sale.max_per_wallet),
                                max_per_tx: existing.max_per_tx.or(probed_sale.max_per_tx),
                            },
                            None => probed_sale,
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "generic sale probe failed");
                }
            }

            if mint_target.is_none()
                && platforms::highlight::is_highlight_contract(address, resolved_abi)
            {
                let vector_hint = match &url_kind {
                    UrlKind::LaunchpadDrop {
                        token_id: Some(tid),
                        ..
                    } => tid.parse::<u64>().ok(),
                    _ => None,
                };
                match platforms::highlight::detect_highlight_target(
                    address,
                    resolved_abi,
                    &self.chain,
                    vector_hint,
                )
                .await
                {
                    Ok(Some(det)) => {
                        price_wei = det.target.value_wei.clone();
                        max_per_tx = det.target.max_per_wallet;
                        sale_state = Some(SaleState {
                            active: det.target.active,
                            start_time: det.target.start_time,
                            end_time: det.target.end_time,
                            max_per_wallet: det.target.max_per_wallet,
                            max_per_tx: det.target.max_per_wallet,
                        });
                        warnings.extend(det.warnings);
                        let highlight_args = build_target_arguments_from_abi(
                            resolved_abi,
                            &det.target.function_name,
                            &det.target.selector,
                            det.target.vector_id,
                            true,
                        );
                        mint_target = Some(MintTargetCandidate {
                            platform: det.target.platform,
                            contract: det.target.contract,
                            function_name: det.target.function_name,
                            selector: det.target.selector,
                            payable: det.target.payable,
                            value_wei: det.target.value_wei,
                            arguments: highlight_args,
                            confidence: 90,
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(error = %error, "highlight adapter failed");
                    }
                }
            }

            if mint_target.is_none()
                && platforms::magiceden::is_magiceden_or_scatter(resolved_abi).is_some()
            {
                match platforms::magiceden::detect_magiceden_or_scatter_target(
                    address,
                    resolved_abi,
                    &self.chain,
                )
                .await
                {
                    Ok(Some(det)) => {
                        if max_per_tx.is_none() {
                            max_per_tx = det.target.max_per_wallet;
                        }
                        warnings.extend(det.warnings);
                        let launchpad_args = build_target_arguments_from_abi(
                            resolved_abi,
                            &det.target.function_name,
                            &det.target.selector,
                            None,
                            false,
                        );
                        mint_target = Some(MintTargetCandidate {
                            platform: det.target.platform,
                            contract: det.target.contract,
                            function_name: det.target.function_name,
                            selector: det.target.selector,
                            payable: det.target.payable,
                            value_wei: det.target.value_wei,
                            arguments: launchpad_args,
                            confidence: 88,
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(error = %error, "magiceden/scatter adapter failed");
                    }
                }
            }

            if mint_target.is_none() && platforms::manifold::is_manifold_creator(resolved_abi) {
                match platforms::manifold::resolve_manifold_claim(&self.chain, address, None).await
                {
                    Ok(det) => {
                        warnings.extend(det.warnings);
                        if let Some(claim) = det.resolved_claim {
                            let now = chrono::Utc::now().timestamp().max(0) as u64;
                            let active = (claim.start_date == 0 || now >= claim.start_date)
                                && (claim.end_date == 0 || now <= claim.end_date);
                            price_wei = Some(claim.cost_wei.clone());
                            sale_state = Some(SaleState {
                                active: Some(active),
                                start_time: (claim.start_date > 0).then_some(claim.start_date),
                                end_time: (claim.end_date > 0).then_some(claim.end_date),
                                max_per_wallet: None,
                                max_per_tx: None,
                            });
                            let selector = function_selector(
                                "mint",
                                &[
                                    "address".to_string(),
                                    "uint256".to_string(),
                                    "uint32".to_string(),
                                    "bytes32[]".to_string(),
                                    "address".to_string(),
                                ],
                            );
                            stages.push(MintStage {
                                name: format!(
                                    "Manifold Claim #{} ({})",
                                    claim.instance_id,
                                    if claim.requires_merkle_proof {
                                        "Allowlist"
                                    } else {
                                        "Public"
                                    }
                                ),
                                stage_kind: if claim.requires_merkle_proof {
                                    "allowlist".to_string()
                                } else {
                                    "public".to_string()
                                },
                                status: if active {
                                    "LIVE".to_string()
                                } else {
                                    "UPCOMING".to_string()
                                },
                                function_name: "mint".to_string(),
                                selector: selector.clone(),
                                contract: claim.extension_address.clone(),
                                price_wei: Some(claim.cost_wei.clone()),
                                start_time: (claim.start_date > 0).then_some(claim.start_date),
                                end_time: (claim.end_date > 0).then_some(claim.end_date),
                                max_per_wallet: None,
                                requires_merkle: claim.requires_merkle_proof,
                                requires_signature: false,
                                merkle_root: claim
                                    .requires_merkle_proof
                                    .then_some(claim.merkle_root.clone()),
                            });
                            mint_target = Some(MintTargetCandidate {
                                platform: "manifold".to_string(),
                                contract: claim.extension_address,
                                function_name: "mint".to_string(),
                                selector,
                                payable: true,
                                value_wei: Some(claim.cost_wei),
                                arguments: vec![
                                    MintArgument {
                                        name: "creatorContractAddress".to_string(),
                                        kind: "address".to_string(),
                                        source: "fixed".to_string(),
                                        value: Some(claim.creator_contract),
                                    },
                                    MintArgument {
                                        name: "instanceId".to_string(),
                                        kind: "uint256".to_string(),
                                        source: "fixed".to_string(),
                                        value: Some(claim.instance_id.to_string()),
                                    },
                                    MintArgument {
                                        name: "mintIndex".to_string(),
                                        kind: "uint32".to_string(),
                                        source: "allowlist".to_string(),
                                        value: Some("0".to_string()),
                                    },
                                    MintArgument {
                                        name: "merkleProof".to_string(),
                                        kind: "bytes32[]".to_string(),
                                        source: "allowlist".to_string(),
                                        value: None,
                                    },
                                    MintArgument {
                                        name: "mintFor".to_string(),
                                        kind: "address".to_string(),
                                        source: "wallet".to_string(),
                                        value: None,
                                    },
                                ],
                                confidence: 92,
                            });
                        }
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "manifold claim resolver failed");
                        if let Some(fallback) =
                            platforms::manifold::detect_manifold_lazy_claim(resolved_abi)
                        {
                            warnings.extend(fallback.warnings);
                        }
                    }
                }
            }
        }
        if matches!(url_kind, UrlKind::Unknown) {
            warnings.push("input could not be classified".to_string());
        }
        if selected_contract.is_none() {
            warnings.push("no contract candidates found".to_string());
        }
        if mint_function.is_none() && mint_target.is_none() {
            warnings.push("no mint function candidate found".to_string());
            if abi
                .as_ref()
                .is_some_and(|abi| abi.functions.iter().any(|f| f.name == "mintSeaDrop"))
            {
                warnings.push(
                    "OpenSea SeaDrop collection: user mint goes through SeaDrop contract, not this collection"
                        .to_string(),
                );
            }
        }

        if stages.is_empty() {
            if let Some(target) = &mint_target {
                let status = match sale_state.as_ref().and_then(|s| s.active) {
                    Some(true) => "LIVE",
                    Some(false) => "INACTIVE",
                    None => "DETECTED",
                };
                stages.push(MintStage {
                    name: format!("{} ({})", target.platform, target.function_name),
                    stage_kind: "public".to_string(),
                    status: status.to_string(),
                    function_name: target.function_name.clone(),
                    selector: target.selector.clone(),
                    contract: target.contract.clone(),
                    price_wei: target.value_wei.clone().or_else(|| price_wei.clone()),
                    start_time: sale_state.as_ref().and_then(|s| s.start_time),
                    end_time: sale_state.as_ref().and_then(|s| s.end_time),
                    max_per_wallet: sale_state
                        .as_ref()
                        .and_then(|s| s.max_per_wallet)
                        .or(max_per_tx),
                    requires_merkle: target.arguments.iter().any(|a| a.kind == "bytes32[]"),
                    requires_signature: target.arguments.iter().any(|a| a.kind == "bytes"),
                    merkle_root: None,
                });
            } else if let (Some(addr), Some(func)) =
                (selected_contract.as_deref(), mint_function.as_ref())
            {
                let status = match sale_state.as_ref().and_then(|s| s.active) {
                    Some(true) => "LIVE",
                    Some(false) => "INACTIVE",
                    None => "DETECTED",
                };
                stages.push(MintStage {
                    name: format!("Contract Mint ({})", func.name),
                    stage_kind: "public".to_string(),
                    status: status.to_string(),
                    function_name: func.name.clone(),
                    selector: func.selector.clone(),
                    contract: addr.to_string(),
                    price_wei: price_wei.clone(),
                    start_time: sale_state.as_ref().and_then(|s| s.start_time),
                    end_time: sale_state.as_ref().and_then(|s| s.end_time),
                    max_per_wallet: sale_state
                        .as_ref()
                        .and_then(|s| s.max_per_wallet)
                        .or(max_per_tx),
                    requires_merkle: false,
                    requires_signature: false,
                    merkle_root: None,
                });
            }
        }

        let security = match selected_contract.as_deref() {
            Some(address) => {
                let sec = security::audit_contract(address, abi.as_ref(), &self.chain).await;
                if sec.risk_score >= 41 {
                    warnings.push(format!(
                        "SECURITY {}: Risk score {}/100 ({} finding(s))",
                        sec.verdict,
                        sec.risk_score,
                        sec.findings.len()
                    ));
                }
                Some(sec)
            }
            None => None,
        };

        let mut report = DetectionReport {
            url: request.url,
            url_kind,
            contracts_found,
            selected_contract,
            abi,
            mint_function,
            mint_target,
            stages,
            security,
            sale_state,
            price_wei,
            max_per_tx,
            trigger: TriggerSpec::Manual,
            confidence: Confidence::Low,
            warnings,
            elapsed_ms: started_at.elapsed().as_millis() as u64,
        };
        report.confidence = compute_confidence(&report);
        Ok(report)
    }
}

#[async_trait]
impl ContractResolver for MockContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        let score = match kind {
            UrlKind::LaunchpadDrop { .. } => 98,
            UrlKind::OpenSeaDrop { .. } => 95,
            UrlKind::OpenSeaCollection { .. } => 90,
            UrlKind::EtherscanContract { .. } | UrlKind::DirectContract { .. } => 100,
            UrlKind::CustomSite { .. } => 60,
            UrlKind::Unknown => return Ok(Vec::new()),
        };
        Ok(vec![CandidateContract {
            address: MOCK_CONTRACT.to_string(),
            score,
            verified: true,
            source: "mock".to_string(),
        }])
    }
}

#[async_trait]
impl ContractResolver for DirectContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        match kind {
            UrlKind::LaunchpadDrop {
                platform, contract, ..
            } => Ok(vec![CandidateContract {
                address: contract.clone(),
                score: 98,
                verified: true,
                source: format!("{platform}-url"),
            }]),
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
            UrlKind::OpenSeaDrop { slug, .. } if is_contract_address(slug) => {
                Ok(vec![CandidateContract {
                    address: slug.to_ascii_lowercase(),
                    score: 100,
                    verified: true,
                    source: "opensea-url-contract".to_string(),
                }])
            }
            _ => Ok(Vec::new()),
        }
    }
}

#[async_trait]
impl ContractResolver for ReservoirContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        let slug = match kind {
            UrlKind::OpenSeaCollection { slug } => slug,
            UrlKind::OpenSeaDrop { slug, .. } => slug,
            _ => return Ok(Vec::new()),
        };

        let mut request = self
            .client
            .get(self.base_url.join("/collections/v7")?)
            .query(&[("slug", slug.as_str())]);
        if let Some(api_key) = &self.api_key {
            request = request.header("x-api-key", api_key);
        }

        let response = request
            .send()
            .await
            .context("failed to call Reservoir collections API")?
            .error_for_status()
            .context("Reservoir collections API returned HTTP error")?
            .json::<ReservoirCollectionsResponse>()
            .await
            .context("failed to decode Reservoir collections response")?;

        Ok(response
            .collections
            .into_iter()
            .filter_map(|collection| {
                collection
                    .primary_contract
                    .or(collection.id)
                    .filter(|address| is_contract_address(address))
            })
            .map(|address| CandidateContract {
                address,
                score: 95,
                verified: true,
                source: "reservoir".to_string(),
            })
            .collect())
    }
}

#[async_trait]
impl ContractResolver for OpenSeaHtmlContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        let slug = match kind {
            UrlKind::OpenSeaCollection { slug } => slug,
            UrlKind::OpenSeaDrop { slug, .. } => {
                if is_contract_address(slug) {
                    return Ok(vec![CandidateContract {
                        address: slug.to_ascii_lowercase(),
                        score: 100,
                        verified: true,
                        source: "opensea-url-contract".to_string(),
                    }]);
                }
                slug
            }
            _ => return Ok(Vec::new()),
        };

        if let Ok(contracts) = self.resolve_contracts_via_drops_api(slug).await
            && !contracts.is_empty()
        {
            return Ok(contracts);
        }

        if let Ok(contracts) = self.resolve_contracts_via_api(slug).await
            && !contracts.is_empty()
        {
            return Ok(contracts);
        }

        let mut last_err = None;
        for page_path in [
            format!("/collection/{slug}/drop"),
            format!("/collection/{slug}/overview"),
        ] {
            let mut request = self
                .client
                .get(self.base_url.join(&page_path)?)
                .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT);
            if let Some(api_key) = &self.api_key {
                request = request.header("x-api-key", api_key);
            }
            match request.send().await.and_then(|r| r.error_for_status()) {
                Ok(resp) => {
                    if let Ok(html) = resp.text().await
                        && let Some(address) = extract_opensea_collection_contract(&html)
                    {
                        return Ok(vec![CandidateContract {
                            address,
                            score: 80,
                            verified: false,
                            source: "opensea-html".to_string(),
                        }]);
                    }
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        if let Some(err) = last_err {
            return Err(err).context("OpenSea collection page lookup failed");
        }
        Ok(Vec::new())
    }
}

#[async_trait]
impl ContractResolver for CustomSiteContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        let url = match kind {
            UrlKind::CustomSite { url } => url,
            _ => return Ok(Vec::new()),
        };
        let response = self
            .client
            .get(url)
            .header(reqwest::header::USER_AGENT, OPENSEA_USER_AGENT)
            .send()
            .await
            .context("failed to fetch custom site page")?
            .error_for_status()
            .context("custom site page returned HTTP error")?
            .text()
            .await
            .context("failed to read custom site page")?;

        Ok(extract_custom_site_candidates(&response))
    }
}

#[async_trait]
impl<P, F> ContractResolver for HybridContractResolver<P, F>
where
    P: ContractResolver,
    F: ContractResolver,
{
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        match self.primary.resolve_contracts(kind).await {
            Ok(primary) if !primary.is_empty() => Ok(primary),
            Ok(_) | Err(_) => self.fallback.resolve_contracts(kind).await,
        }
    }
}

#[async_trait]
impl AbiResolver for MockAbiResolver {
    async fn resolve_abi(&self, _address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        Ok(ResolvedAbi {
            source: "Mock".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "mint".to_string(),
                    selector: "0x1249c58b".to_string(),
                    inputs: vec!["uint256".to_string()],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "publicMint".to_string(),
                    selector: "0x9a5d77a6".to_string(),
                    inputs: vec!["uint256".to_string(), "bytes32[]".to_string()],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "ownerMint".to_string(),
                    selector: "0x1f7fdffa".to_string(),
                    inputs: vec!["uint256".to_string()],
                    payable: false,
                    visibility: "public".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        })
    }
}

#[async_trait]
impl AbiResolver for SourcifyAbiResolver {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        let response = self
            .client
            .get(
                self.base_url
                    .join(&format!("/server/v2/contract/{chain_id}/{address}"))?,
            )
            .query(&[("fields", "abi")])
            .send()
            .await
            .context("failed to call Sourcify metadata API")?
            .error_for_status()
            .context("Sourcify metadata API returned HTTP error")?
            .json::<SourcifyMetadataResponse>()
            .await
            .context("failed to decode Sourcify metadata response")?;

        Ok(ResolvedAbi {
            source: "SourcifyVerified".to_string(),
            functions: abi_entries_to_functions(response.abi),
            is_proxy: false,
            implementation: None,
        })
    }
}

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

#[async_trait]
impl AbiResolver for BlockscoutAbiResolver {
    async fn resolve_abi(&self, address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        let response = self
            .client
            .get(self.base_url.clone())
            .query(&[
                ("module", "contract".to_string()),
                ("action", "getabi".to_string()),
                ("address", address.to_string()),
            ])
            .send()
            .await
            .context("failed to call Blockscout ABI API")?
            .error_for_status()
            .context("Blockscout ABI API returned HTTP error")?
            .json::<EtherscanAbiResponse>()
            .await
            .context("failed to decode Blockscout ABI API response")?;

        if response.status != "1" {
            anyhow::bail!(
                "Blockscout ABI lookup failed: {}: {}",
                response.message,
                response.result
            );
        }

        Ok(ResolvedAbi {
            source: "BlockscoutVerified".to_string(),
            functions: parse_etherscan_abi(&response.result)?,
            is_proxy: false,
            implementation: None,
        })
    }
}

const MINT_SIGNATURE_CANDIDATES: &[(&str, &[&str])] = &[
    ("mint", &[]),
    ("mint", &["uint256"]),
    ("mint", &["address", "uint256"]),
    ("mint", &["uint256", "uint256"]),
    ("mint", &["address", "uint256", "uint256", "bytes"]),
    ("publicMint", &[]),
    ("publicMint", &["uint256"]),
    ("publicMint", &["uint256", "bytes32[]"]),
    ("mintPublic", &["uint256"]),
    ("mintPublic", &["address", "address", "address", "uint256"]),
    ("mintSeaDrop", &["address", "uint256"]),
    ("mintTo", &["address", "uint256"]),
    ("safeMint", &["address"]),
    ("safeMint", &["address", "uint256"]),
    ("mintFor", &["address"]),
    ("mintBatch", &["address", "uint256[]", "uint256[]", "bytes"]),
    (
        "mintWithRewards",
        &["address", "uint256", "uint256", "bytes", "address"],
    ),
    ("purchase", &["uint256"]),
    ("buy", &["uint256"]),
    ("claim", &["uint256"]),
    ("claimTo", &["address", "uint256"]),
];

#[async_trait]
impl AbiResolver for BytecodeHeuristicAbiResolver {
    async fn resolve_abi(&self, address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        let code = self
            .chain
            .code(address)
            .await
            .context("failed to fetch contract bytecode")?;
        let code = code.to_ascii_lowercase();
        if code.len() <= 2 {
            anyhow::bail!("contract {address} has no bytecode");
        }

        let functions: Vec<FunctionDescriptor> = MINT_SIGNATURE_CANDIDATES
            .iter()
            .filter_map(|(name, inputs)| {
                let inputs: Vec<String> = inputs.iter().map(|input| input.to_string()).collect();
                let selector = function_selector(name, &inputs);
                let needle = selector.trim_start_matches("0x");
                code.contains(needle).then(|| FunctionDescriptor {
                    name: name.to_string(),
                    selector,
                    inputs,
                    payable: true,
                    visibility: "external".to_string(),
                })
            })
            .collect();

        if functions.is_empty() {
            anyhow::bail!("bytecode heuristic found no mint-like selectors for {address}");
        }

        Ok(ResolvedAbi {
            source: "BytecodeHeuristic".to_string(),
            functions,
            is_proxy: false,
            implementation: None,
        })
    }
}

#[async_trait]
impl AbiResolver for EconomicalAbiResolver {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        let mut last_error = match self.sourcify.resolve_abi(address, chain_id).await {
            Ok(abi) => return Ok(abi),
            Err(error) => error,
        };

        if let Some(etherscan) = &self.etherscan {
            match etherscan.resolve_abi(address, chain_id).await {
                Ok(abi) => return Ok(abi),
                Err(error) => last_error = error,
            }
        }

        if let Some(blockscout) = &self.blockscout {
            match blockscout.resolve_abi(address, chain_id).await {
                Ok(abi) => return Ok(abi),
                Err(error) => last_error = error,
            }
        }

        if let Some(bytecode) = &self.bytecode {
            match bytecode.resolve_abi(address, chain_id).await {
                Ok(abi) => return Ok(abi),
                Err(error) => last_error = error,
            }
        }

        Err(last_error).context("all economical ABI providers failed")
    }
}

pub fn parse_etherscan_abi(abi_json: &str) -> anyhow::Result<Vec<FunctionDescriptor>> {
    let entries: Vec<EtherscanAbiEntry> =
        serde_json::from_str(abi_json).context("failed to parse Etherscan ABI JSON")?;

    Ok(abi_entries_to_functions(entries))
}

fn build_target_arguments_from_abi(
    abi: &ResolvedAbi,
    function_name: &str,
    selector: &str,
    vector_id: Option<u64>,
    is_highlight: bool,
) -> Vec<MintArgument> {
    let matched_fn = abi
        .functions
        .iter()
        .find(|f| f.selector.eq_ignore_ascii_case(selector))
        .or_else(|| {
            abi.functions
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case(function_name))
        });

    let inputs: Vec<String> = match matched_fn {
        Some(f) => f.inputs.clone(),
        None if is_highlight && function_name.eq_ignore_ascii_case("vectorMint721") => vec![
            "uint256".to_string(),
            "uint48".to_string(),
            "address".to_string(),
        ],
        None => return Vec::new(),
    };

    inputs
        .into_iter()
        .enumerate()
        .map(|(idx, kind)| {
            if is_highlight && idx == 0 && kind.starts_with("uint") {
                return MintArgument {
                    name: "vectorId".to_string(),
                    kind,
                    source: "config".to_string(),
                    value: vector_id.map(|id| id.to_string()),
                };
            }
            if kind == "address" {
                MintArgument {
                    name: "recipient".to_string(),
                    kind,
                    source: "wallet".to_string(),
                    value: None,
                }
            } else if kind == "bytes32[]" {
                MintArgument {
                    name: "merkleProof".to_string(),
                    kind,
                    source: "allowlist".to_string(),
                    value: None,
                }
            } else if kind == "bytes" {
                MintArgument {
                    name: "signature".to_string(),
                    kind,
                    source: "signature".to_string(),
                    value: None,
                }
            } else if kind.starts_with("uint") {
                let name = if (is_highlight && idx == 1) || (!is_highlight && idx == 0) {
                    "quantity".to_string()
                } else {
                    format!("arg{idx}")
                };
                MintArgument {
                    name,
                    kind,
                    source: "user".to_string(),
                    value: None,
                }
            } else {
                MintArgument {
                    name: format!("arg{idx}"),
                    kind,
                    source: "user".to_string(),
                    value: None,
                }
            }
        })
        .collect()
}

fn canonical_abi_type(input: &EtherscanAbiInput) -> String {
    if let Some(suffix) = input.input_type.strip_prefix("tuple")
        && let Some(components) = &input.components
    {
        let inner: Vec<String> = components.iter().map(canonical_abi_type).collect();
        return format!("({}){suffix}", inner.join(","));
    }
    input.input_type.clone()
}

fn abi_entries_to_functions(entries: Vec<EtherscanAbiEntry>) -> Vec<FunctionDescriptor> {
    entries
        .into_iter()
        .filter(|entry| entry.entry_type == "function")
        .filter_map(|entry| {
            let name = entry.name?;
            let inputs: Vec<String> = entry
                .inputs
                .unwrap_or_default()
                .into_iter()
                .map(|input| canonical_abi_type(&input))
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
        .collect()
}

pub fn function_selector(name: &str, inputs: &[String]) -> String {
    let signature = format!("{}({})", name, inputs.join(","));
    let hash = Keccak256::digest(signature.as_bytes());
    format!("0x{}", hex::encode(&hash[..4]))
}

fn is_contract_address(value: &str) -> bool {
    value.len() == 42
        && value.starts_with("0x")
        && value[2..].chars().all(|c| c.is_ascii_hexdigit())
}

const OPENSEA_SHARED_ADDRESSES: &[&str] = &[
    "0x00005ea00ac477b1030ce78506496e8c2de24bf5", // SeaDrop v1
    "0x0000a26b00c1f0df003000390027140000faa719", // OpenSea Fee Recipient
    "0x0000000000000068f116a894984e2db1123eb395", // Seaport 1.6
    "0x00000000000000adc04c56bf30ac9d3c0aaf14dc", // Seaport 1.5
];

fn is_non_sentinel_collection(addr: &str) -> bool {
    let lc = addr.to_ascii_lowercase();
    is_contract_address(&lc)
        && !SENTINEL_ADDRESSES.contains(&lc.as_str())
        && !OPENSEA_SHARED_ADDRESSES.contains(&lc.as_str())
}

pub fn extract_opensea_collection_contract(html: &str) -> Option<String> {
    let needle = "\"__typename\":\"Chain\"";
    let mut search_from = 0usize;
    while let Some(found) = html[search_from..].find(needle) {
        let abs = search_from + found;
        let window_end = (abs + 800).min(html.len());
        let window = &html[abs..window_end];
        if let Some(addr_idx) = window.find("\"address\":\"0x") {
            let start = abs + addr_idx + "\"address\":\"".len();
            let end = (start + 42).min(html.len());
            let candidate = &html[start..end];
            if is_non_sentinel_collection(candidate) {
                return Some(candidate.to_ascii_lowercase());
            }
        }
        search_from = abs + needle.len();
    }

    for pattern in [
        "\"contractAddress\":\"0x",
        "\"contract_address\":\"0x",
        "\"nftContract\":\"0x",
        "\"primaryContract\":\"0x",
        "\\\"contractAddress\\\":\\\"0x",
        "\\\"nftContract\\\":\\\"0x",
    ] {
        let mut pos = 0usize;
        while let Some(found) = html[pos..].find(pattern) {
            let start = pos + found + pattern.len() - 2; // include "0x"
            let end = (start + 42).min(html.len());
            let candidate = &html[start..end];
            if is_non_sentinel_collection(candidate) {
                return Some(candidate.to_ascii_lowercase());
            }
            pos = start + 2;
        }
    }

    for path_prefix in ["/assets/", "/item/"] {
        let mut pos = 0usize;
        while let Some(found) = html[pos..].find(path_prefix) {
            let after = pos + found + path_prefix.len();
            let window_end = (after + 80).min(html.len());
            let window = &html[after..window_end];
            if let Some(ox_idx) = window.find("/0x") {
                let start = after + ox_idx + 1;
                let end = (start + 42).min(html.len());
                let candidate = &html[start..end];
                if is_non_sentinel_collection(candidate) {
                    return Some(candidate.to_ascii_lowercase());
                }
            }
            pos = after;
        }
    }

    None
}

const SENTINEL_ADDRESSES: &[&str] = &[
    "0x0000000000000000000000000000000000000000",
    "0x000000000000000000000000000000000000dead",
    "0x0000000000000000000000000000000000000001",
    "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
    "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
    "0xdac17f958d2ee523a2206206994597c13d831ec7",
    "0x6b175474e89094c44da98b954eedeac495271d0f",
];

pub fn extract_custom_site_candidates(html: &str) -> Vec<CandidateContract> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut occurrences: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut index = 0usize;
    while index + 42 <= bytes.len() {
        if bytes[index] == b'0'
            && bytes[index + 1] == b'x'
            && bytes[index + 2..index + 42]
                .iter()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            let candidate = &lower[index..index + 42];
            if !SENTINEL_ADDRESSES.contains(&candidate) {
                *occurrences.entry(candidate.to_string()).or_insert(0) += 1;
            }
            index += 42;
        } else {
            index += 1;
        }
    }

    let mut candidates: Vec<CandidateContract> = occurrences
        .into_iter()
        .map(|(address, count)| {
            let mut keyword_hits = 0u32;
            let mut json_field_hits = 0u32;
            let mut search_from = 0usize;
            while let Some(found) = lower[search_from..].find(&address) {
                let abs = search_from + found;
                let window_start = abs.saturating_sub(120);
                let window_end = (abs + 42 + 120).min(lower.len());
                let window = &lower[window_start..window_end];
                if ["mint", "drop", "sale", "contract"]
                    .iter()
                    .any(|keyword| window.contains(keyword))
                {
                    keyword_hits += 1;
                }
                let prefix_start = abs.saturating_sub(30);
                let prefix = &lower[prefix_start..abs];
                if prefix.contains("\"contractaddress\":\"")
                    || prefix.contains("\"address\":\"")
                    || prefix.contains("contract_address\":\"")
                {
                    json_field_hits += 1;
                }
                search_from = abs + address.len();
                if search_from >= lower.len() {
                    break;
                }
            }
            let score = 40u32
                + 15 * keyword_hits.min(2)
                + 30 * json_field_hits.min(1)
                + 4 * (count.min(5) as u32);
            CandidateContract {
                address,
                score: score.min(95),
                verified: false,
                source: "custom-html".to_string(),
            }
        })
        .collect();

    candidates.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.address.cmp(&right.address))
    });
    candidates.truncate(8);
    candidates
}

#[derive(Debug, Clone)]
pub enum AnyContractResolver {
    Mock(MockContractResolver),
    Direct(DirectContractResolver),
    Reservoir(ReservoirContractResolver),
    OpenSea(OpenSeaHtmlContractResolver),
    CustomSite(CustomSiteContractResolver),
    Hybrid(Box<HybridContractResolver<AnyContractResolver, AnyContractResolver>>),
}

impl AnyContractResolver {
    pub fn hybrid(primary: Self, fallback: Self) -> Self {
        Self::Hybrid(Box::new(HybridContractResolver::new(primary, fallback)))
    }
}

#[async_trait]
impl ContractResolver for AnyContractResolver {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>> {
        match self {
            Self::Mock(resolver) => resolver.resolve_contracts(kind).await,
            Self::Direct(resolver) => resolver.resolve_contracts(kind).await,
            Self::Reservoir(resolver) => resolver.resolve_contracts(kind).await,
            Self::OpenSea(resolver) => resolver.resolve_contracts(kind).await,
            Self::CustomSite(resolver) => resolver.resolve_contracts(kind).await,
            Self::Hybrid(resolver) => resolver.resolve_contracts(kind).await,
        }
    }
}

#[derive(Debug, Clone)]
pub enum AnyAbiResolver {
    Mock(MockAbiResolver),
    Sourcify(SourcifyAbiResolver),
    Etherscan(EtherscanAbiResolver),
    Blockscout(BlockscoutAbiResolver),
    Economical(Box<EconomicalAbiResolver>),
    Bytecode(BytecodeHeuristicAbiResolver),
}

#[async_trait]
impl AbiResolver for AnyAbiResolver {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi> {
        match self {
            Self::Mock(resolver) => resolver.resolve_abi(address, chain_id).await,
            Self::Sourcify(resolver) => resolver.resolve_abi(address, chain_id).await,
            Self::Etherscan(resolver) => resolver.resolve_abi(address, chain_id).await,
            Self::Blockscout(resolver) => resolver.resolve_abi(address, chain_id).await,
            Self::Economical(resolver) => resolver.resolve_abi(address, chain_id).await,
            Self::Bytecode(resolver) => resolver.resolve_abi(address, chain_id).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::{Method::GET, MockServer};

    #[test]
    fn classifies_opensea_collection_url() {
        assert_eq!(
            classify_url("https://opensea.io/collection/example-drop"),
            UrlKind::OpenSeaCollection {
                slug: "example-drop".to_string()
            }
        );
    }

    #[test]
    fn classifies_etherscan_contract_url() {
        assert_eq!(
            classify_url("https://etherscan.io/address/0x0000000000000000000000000000000000000000"),
            UrlKind::EtherscanContract {
                address: MOCK_CONTRACT.to_string()
            }
        );
    }

    #[test]
    fn classifies_direct_contract_address() {
        assert_eq!(
            classify_url(MOCK_CONTRACT),
            UrlKind::DirectContract {
                address: MOCK_CONTRACT.to_string()
            }
        );
    }

    #[test]
    fn mint_payable_uint256_beats_owner_mint() {
        let mint = FunctionDescriptor {
            name: "mint".to_string(),
            selector: "0x1249c58b".to_string(),
            inputs: vec!["uint256".to_string()],
            payable: true,
            visibility: "external".to_string(),
        };
        let owner = FunctionDescriptor {
            name: "ownerMint".to_string(),
            selector: "0x1f7fdffa".to_string(),
            inputs: vec!["uint256".to_string()],
            payable: false,
            visibility: "public".to_string(),
        };

        assert!(score_mint_function(&mint) > score_mint_function(&owner));
    }

    #[test]
    fn seadrop_collection_hook_is_not_scored_as_user_mint() {
        let mint = FunctionDescriptor {
            name: "mintSeaDrop".to_string(),
            selector: "0x64869dad".to_string(),
            inputs: vec!["address".to_string(), "uint256".to_string()],
            payable: false,
            visibility: "external".to_string(),
        };

        assert_eq!(score_mint_function(&mint), 0);
    }

    #[test]
    fn rank_mint_functions_excludes_zero_score_candidates() {
        let abi = ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![FunctionDescriptor {
                name: "mintSeaDrop".to_string(),
                selector: "0x64869dad".to_string(),
                inputs: vec!["address".to_string(), "uint256".to_string()],
                payable: false,
                visibility: "external".to_string(),
            }],
            is_proxy: false,
            implementation: None,
        };

        assert!(rank_mint_functions(&abi).is_empty());
    }

    #[test]
    fn unrelated_uint256_function_scores_zero() {
        let burn = FunctionDescriptor {
            name: "burn".to_string(),
            selector: "0x42966c68".to_string(),
            inputs: vec!["uint256".to_string()],
            payable: false,
            visibility: "external".to_string(),
        };

        assert_eq!(score_mint_function(&burn), 0);
    }

    #[tokio::test]
    async fn analyze_emits_seadrop_warning_when_only_seadrop_hook_present() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200).json_body(serde_json::json!({
                "status": "1",
                "message": "OK",
                "result": "[{\"type\":\"function\",\"name\":\"mintSeaDrop\",\"stateMutability\":\"nonpayable\",\"inputs\":[{\"type\":\"address\"},{\"type\":\"uint256\"}]}]"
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

        assert!(report.mint_function.is_none());
        assert!(report.warnings.iter().any(|w| w.contains("SeaDrop")));
    }

    #[test]
    fn computes_selector_for_mint_uint256() {
        assert_eq!(
            function_selector("mint", &["uint256".to_string()]),
            "0xa0712d68"
        );
    }

    #[test]
    fn computes_selector_for_public_mint_uint256() {
        assert_eq!(
            function_selector("publicMint", &["uint256".to_string()]),
            "0x2db11544"
        );
    }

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

    #[test]
    fn parse_etherscan_abi_rejects_invalid_json() {
        let error = parse_etherscan_abi("not json").unwrap_err();

        assert!(
            error
                .to_string()
                .contains("failed to parse Etherscan ABI JSON")
        );
    }

    #[tokio::test]
    async fn sourcify_abi_resolver_fetches_metadata_abi() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET)
                .path(format!("/server/v2/contract/1/{MOCK_CONTRACT}"));
            then.status(200).json_body(serde_json::json!({
                "abi": [
                    {"type":"function","name":"mint","stateMutability":"payable","inputs":[{"type":"uint256"}]}
                ]
            }));
        });
        let resolver = SourcifyAbiResolver::new(server.base_url()).unwrap();

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

        mock.assert();
        assert_eq!(abi.source, "SourcifyVerified");
        assert_eq!(abi.functions[0].selector, "0xa0712d68");
    }

    #[tokio::test]
    async fn blockscout_abi_resolver_fetches_getabi_result() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET)
                .path("/")
                .query_param("module", "contract")
                .query_param("action", "getabi")
                .query_param("address", MOCK_CONTRACT);
            then.status(200).json_body(serde_json::json!({
                "status": "1",
                "message": "OK",
                "result": "[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
            }));
        });
        let resolver = BlockscoutAbiResolver::new(server.base_url()).unwrap();

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

        mock.assert();
        assert_eq!(abi.source, "BlockscoutVerified");
        assert_eq!(abi.functions[0].selector, "0xa0712d68");
    }

    #[tokio::test]
    async fn economical_abi_resolver_uses_sourcify_before_etherscan() {
        let sourcify = MockServer::start();
        let sourcify_mock = sourcify.mock(|when, then| {
            when.method(GET)
                .path(format!("/server/v2/contract/1/{MOCK_CONTRACT}"));
            then.status(200).json_body(serde_json::json!({
                "abi": [
                    {"type":"function","name":"mint","stateMutability":"payable","inputs":[{"type":"uint256"}]}
                ]
            }));
        });
        let etherscan = MockServer::start();
        let etherscan_mock = etherscan.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200).json_body(serde_json::json!({
                "status": "1",
                "message": "OK",
                "result": "[]"
            }));
        });
        let resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new(sourcify.base_url()).unwrap(),
            Some(EtherscanAbiResolver::new("test-key", etherscan.base_url()).unwrap()),
            None,
        );

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

        sourcify_mock.assert();
        etherscan_mock.assert_calls(0);
        assert_eq!(abi.source, "SourcifyVerified");
    }

    #[tokio::test]
    async fn economical_abi_resolver_falls_back_to_etherscan() {
        let sourcify = MockServer::start();
        sourcify.mock(|when, then| {
            when.method(GET)
                .path(format!("/server/v2/contract/1/{MOCK_CONTRACT}"));
            then.status(404);
        });
        let etherscan = MockServer::start();
        etherscan.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200).json_body(serde_json::json!({
                "status": "1",
                "message": "OK",
                "result": "[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
            }));
        });
        let resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new(sourcify.base_url()).unwrap(),
            Some(EtherscanAbiResolver::new("test-key", etherscan.base_url()).unwrap()),
            None,
        );

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

        assert_eq!(abi.source, "EtherscanVerified");
    }

    #[tokio::test]
    async fn economical_abi_resolver_falls_back_to_blockscout() {
        let sourcify = MockServer::start();
        sourcify.mock(|when, then| {
            when.method(GET)
                .path(format!("/server/v2/contract/1/{MOCK_CONTRACT}"));
            then.status(404);
        });
        let blockscout = MockServer::start();
        blockscout.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200).json_body(serde_json::json!({
                "status": "1",
                "message": "OK",
                "result": "[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
            }));
        });
        let resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new(sourcify.base_url()).unwrap(),
            None,
            Some(BlockscoutAbiResolver::new(blockscout.base_url()).unwrap()),
        );

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 1).await.unwrap();

        assert_eq!(abi.source, "BlockscoutVerified");
    }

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
        assert!(
            error
                .to_string()
                .contains("Contract source code not verified")
        );
    }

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
        assert_eq!(
            report.mint_function.as_ref().unwrap().selector,
            "0xa0712d68"
        );
        assert_eq!(report.confidence, Confidence::High);
    }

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

    #[tokio::test]
    async fn reservoir_contract_resolver_fetches_collection_contract() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET)
                .path("/collections/v7")
                .query_param("slug", "example-drop");
            then.status(200).json_body(serde_json::json!({
                "collections": [
                    {
                        "id": "0x0000000000000000000000000000000000000000",
                        "primaryContract": "0x0000000000000000000000000000000000000000"
                    }
                ]
            }));
        });
        let resolver = ReservoirContractResolver::new(server.base_url()).unwrap();

        let contracts = resolver
            .resolve_contracts(&UrlKind::OpenSeaCollection {
                slug: "example-drop".to_string(),
            })
            .await
            .unwrap();

        mock.assert();
        assert_eq!(
            contracts,
            vec![CandidateContract {
                address: MOCK_CONTRACT.to_string(),
                score: 95,
                verified: true,
                source: "reservoir".to_string(),
            }]
        );
    }

    #[tokio::test]
    async fn opensea_html_contract_resolver_extracts_collection_contract() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET).path("/collection/the-333-archives/overview");
            then.status(200).body(r#"
                {"chain":{"identifier":"ethereum","__typename":"Chain","name":"Ethereum","arch":"EVM"},"address":"0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9","owner":{"__typename":"Profile","address":"0x95a6fb3087b3469ed777120052e0ac3f262c81c1"},"topOffer":{"pricePerItem":{"token":{"contractAddress":"0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"}}}}
            "#);
        });
        let resolver = OpenSeaHtmlContractResolver::new(server.base_url()).unwrap();

        let contracts = resolver
            .resolve_contracts(&UrlKind::OpenSeaCollection {
                slug: "the-333-archives".to_string(),
            })
            .await
            .unwrap();

        mock.assert();
        assert_eq!(
            contracts,
            vec![CandidateContract {
                address: "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9".to_string(),
                score: 80,
                verified: false,
                source: "opensea-html".to_string(),
            }]
        );
    }

    #[tokio::test]
    async fn opensea_contract_resolver_prefers_collections_api() {
        let server = MockServer::start();
        let api_mock = server.mock(|when, then| {
            when.method(GET).path("/api/v2/collections/example-drop");
            then.status(200).json_body(serde_json::json!({
                "collection": "example-drop",
                "contracts": [
                    {"address": "0xBD3531DA5CF5857E7CFAA92426877B022E612CF8", "chain": "ethereum"}
                ]
            }));
        });
        let resolver = OpenSeaHtmlContractResolver::new(server.base_url())
            .unwrap()
            .with_api_base_url(server.base_url())
            .unwrap();

        let contracts = resolver
            .resolve_contracts(&UrlKind::OpenSeaCollection {
                slug: "example-drop".to_string(),
            })
            .await
            .unwrap();

        api_mock.assert();
        assert_eq!(
            contracts,
            vec![CandidateContract {
                address: "0xbd3531da5cf5857e7cfaa92426877b022e612cf8".to_string(),
                score: 90,
                verified: true,
                source: "opensea-api".to_string(),
            }]
        );
    }

    #[tokio::test]
    async fn hybrid_contract_resolver_uses_direct_before_reservoir() {
        let server = MockServer::start();
        let reservoir = server.mock(|when, then| {
            when.method(GET).path("/collections/v7");
            then.status(200)
                .json_body(serde_json::json!({ "collections": [] }));
        });
        let resolver = HybridContractResolver::new(
            DirectContractResolver,
            ReservoirContractResolver::new(server.base_url()).unwrap(),
        );

        let contracts = resolver
            .resolve_contracts(&UrlKind::DirectContract {
                address: MOCK_CONTRACT.to_string(),
            })
            .await
            .unwrap();

        reservoir.assert_calls(0);
        assert_eq!(contracts[0].source, "direct");
    }

    #[tokio::test]
    async fn hybrid_contract_resolver_falls_back_when_primary_errors() {
        let reservoir = MockServer::start();
        reservoir.mock(|when, then| {
            when.method(GET).path("/collections/v7");
            then.status(500);
        });
        let opensea = MockServer::start();
        opensea.mock(|when, then| {
            when.method(GET).path("/collection/the-333-archives/overview");
            then.status(200).body(r#"
                {"chain":{"identifier":"ethereum","__typename":"Chain","name":"Ethereum","arch":"EVM"},"address":"0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9"}
            "#);
        });
        let resolver = HybridContractResolver::new(
            ReservoirContractResolver::new(reservoir.base_url()).unwrap(),
            OpenSeaHtmlContractResolver::new(opensea.base_url()).unwrap(),
        );

        let contracts = resolver
            .resolve_contracts(&UrlKind::OpenSeaCollection {
                slug: "the-333-archives".to_string(),
            })
            .await
            .unwrap();

        assert_eq!(
            contracts[0].address,
            "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9"
        );
        assert_eq!(contracts[0].source, "opensea-html");
    }

    #[tokio::test]
    async fn unknown_input_returns_low_confidence_with_warning() {
        let service = MockDetectionService::mock();
        let report = service
            .analyze(DetectionRequest {
                url: "not a url".to_string(),
                chain_id: 1,
            })
            .await
            .unwrap();

        assert_eq!(report.confidence, Confidence::Low);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("classified"))
        );
    }

    #[tokio::test]
    async fn opensea_collection_returns_high_confidence_with_selected_contract() {
        let service = MockDetectionService::mock();
        let report = service
            .analyze(DetectionRequest {
                url: "https://opensea.io/collection/example-drop".to_string(),
                chain_id: 1,
            })
            .await
            .unwrap();

        assert_eq!(report.confidence, Confidence::High);
        assert_eq!(report.selected_contract, Some(MOCK_CONTRACT.to_string()));
    }

    fn seadrop_collection_abi() -> ResolvedAbi {
        ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "mintSeaDrop".to_string(),
                    selector: "0x64869dad".to_string(),
                    inputs: vec!["address".to_string(), "uint256".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "updateAllowedSeaDrop".to_string(),
                    selector: "0x60c308b6".to_string(),
                    inputs: vec!["address[]".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "updatePublicDrop".to_string(),
                    selector: "0x62acf0e5".to_string(),
                    inputs: vec!["address".to_string(), "tuple".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        }
    }

    fn encoded_public_drop(price_wei: u128, max_per_wallet: u32, fee_bps: u16) -> String {
        let mut buf = String::from("0x");
        buf.push_str(&format!("{:064x}", price_wei));
        buf.push_str(&format!("{:064x}", 1_700_000_000u64));
        buf.push_str(&format!("{:064x}", 2_000_000_000u64));
        buf.push_str(&format!("{:064x}", max_per_wallet));
        buf.push_str(&format!("{:064x}", fee_bps));
        buf.push_str(&format!("{:064x}", 1u8));
        buf
    }

    #[tokio::test]
    async fn seadrop_adapter_detects_public_drop_target() {
        use rpc::MockChainReadProvider;

        let collection = "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9";
        let seadrop = crate::platforms::seadrop::CANONICAL_SEADROP_V1;
        let fee_recipient = crate::platforms::seadrop::CANONICAL_OPENSEA_FEE_RECIPIENT;
        let padded_col = crate::abi::pad_address_arg(collection);
        let chain = MockChainReadProvider::new();
        chain.expect_call(
            seadrop,
            format!(
                "{}{}",
                crate::platforms::seadrop::get_public_drop_selector(),
                padded_col
            ),
            encoded_public_drop(1_000_000_000_000_000, 5, 500),
        );
        // ABI-encoded address[] with 1 element: offset=0x20, len=1, elem0=fee_recipient
        let encoded_fee_recs = format!(
            "0x{:064x}{:064x}{}",
            32u64,
            1u64,
            crate::abi::pad_address_arg(fee_recipient)
        );
        chain.expect_call(
            seadrop,
            format!(
                "{}{}",
                crate::platforms::seadrop::get_allowed_fee_recipients_selector(),
                padded_col
            ),
            encoded_fee_recs,
        );

        let detection = crate::platforms::seadrop::detect_seadrop_target(
            collection,
            &seadrop_collection_abi(),
            &chain,
        )
        .await
        .unwrap()
        .expect("seadrop target");

        assert_eq!(detection.target.platform, "OpenSeaSeaDrop");
        assert_eq!(detection.target.contract.to_lowercase(), seadrop);
        assert_eq!(detection.target.function_name, "mintPublic");
        assert_eq!(detection.target.selector, "0x161ac21f");
        assert!(detection.target.payable);
        assert_eq!(
            detection.target.value_wei.as_deref(),
            Some("1000000000000000")
        );
        assert_eq!(
            detection.target.fee_recipient.as_deref(),
            Some(fee_recipient)
        );
        assert_eq!(detection.sale.max_per_wallet, Some(5));
        assert_eq!(detection.sale.start_time, Some(1_700_000_000));
        assert_eq!(detection.sale.end_time, Some(2_000_000_000));
        assert_eq!(detection.sale.active, Some(true));
    }

    #[tokio::test]
    async fn seadrop_adapter_returns_none_when_no_drop_configured_onchain() {
        use rpc::MockChainReadProvider;

        let collection = "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9";
        let chain = MockChainReadProvider::new();

        let detection = crate::platforms::seadrop::detect_seadrop_target(
            collection,
            &seadrop_collection_abi(),
            &chain,
        )
        .await
        .unwrap();

        assert!(detection.is_none());
    }

    #[tokio::test]
    async fn seadrop_direct_probe_detects_unverified_clone_and_allowlist() {
        use rpc::MockChainReadProvider;

        let collection = "0x1111111111111111111111111111111111111111";
        let seadrop = crate::platforms::seadrop::CANONICAL_SEADROP_V1;
        let padded_col = crate::abi::pad_address_arg(collection);
        let root = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let chain = MockChainReadProvider::new();
        chain.expect_call(
            seadrop,
            format!(
                "{}{}",
                crate::platforms::seadrop::get_allowlist_merkle_root_selector(),
                padded_col
            ),
            root.to_string(),
        );

        let detection = crate::platforms::seadrop::detect_seadrop_direct(collection, &chain)
            .await
            .unwrap()
            .expect("allowlist seadrop detected without ABI");

        assert_eq!(detection.target.function_name, "mintAllowList");
        assert_eq!(
            detection.target.allowlist_merkle_root.as_deref(),
            Some(root)
        );
    }

    #[test]
    fn classify_url_supports_opensea_os2_drops_and_multichain_explorers() {
        assert_eq!(
            classify_url("https://www.opensea.io/collection/cool-drop/drop?tab=drops"),
            UrlKind::OpenSeaCollection {
                slug: "cool-drop".to_string()
            }
        );
        assert_eq!(
            classify_url("https://opensea.io/drops/my-live-drop"),
            UrlKind::OpenSeaCollection {
                slug: "my-live-drop".to_string()
            }
        );
        assert_eq!(
            classify_url(
                "https://opensea.io/item/base/0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9/1"
            ),
            UrlKind::OpenSeaDrop {
                slug: "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9".to_string(),
                chain: "base".to_string()
            }
        );
        assert_eq!(
            infer_chain_id_from_url(
                "https://opensea.io/item/base/0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9/1"
            ),
            Some(8453)
        );
        assert_eq!(
            classify_url(
                "https://basescan.org/address/0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9#code"
            ),
            UrlKind::EtherscanContract {
                address: "0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9".to_string()
            }
        );
        assert_eq!(
            infer_chain_id_from_url(
                "https://basescan.org/address/0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9"
            ),
            Some(8453)
        );
    }

    #[test]
    fn eip1167_minimal_proxy_extracts_implementation_address() {
        let impl_hex = "5eb82c9b5ced4c98982633976941d2cc23f4f9b9";
        let clone_bytecode =
            format!("0x363d3d373d3d3d363d73{impl_hex}5af43d82803e903d91602b57fd5bf3");
        assert_eq!(
            extract_eip1167_implementation(&clone_bytecode).as_deref(),
            Some("0x5eb82c9b5ced4c98982633976941d2cc23f4f9b9")
        );
    }

    #[tokio::test]
    async fn seadrop_adapter_returns_none_for_non_seadrop_abi() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        let abi = ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![FunctionDescriptor {
                name: "mint".to_string(),
                selector: "0xa0712d68".to_string(),
                inputs: vec!["uint256".to_string()],
                payable: true,
                visibility: "external".to_string(),
            }],
            is_proxy: false,
            implementation: None,
        };

        let detection = crate::platforms::seadrop::detect_seadrop_target(
            "0x0000000000000000000000000000000000000000",
            &abi,
            &chain,
        )
        .await
        .unwrap();

        assert!(detection.is_none());
    }

    fn generic_mint_abi() -> ResolvedAbi {
        ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "mint".to_string(),
                    selector: "0xa0712d68".to_string(),
                    inputs: vec!["uint256".to_string()],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "mintPrice".to_string(),
                    selector: function_selector("mintPrice", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "maxMintAmountPerTx".to_string(),
                    selector: function_selector("maxMintAmountPerTx", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "saleIsActive".to_string(),
                    selector: function_selector("saleIsActive", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        }
    }

    fn encoded_uint(value: u128) -> String {
        format!("0x{value:064x}")
    }

    fn encoded_bool(value: bool) -> String {
        encoded_uint(u128::from(value))
    }

    #[tokio::test]
    async fn generic_sale_probe_reads_price_max_and_active() {
        use rpc::MockChainReadProvider;

        let contract = "0x0000000000000000000000000000000000000000";
        let chain = MockChainReadProvider::new();
        chain.expect_call(
            contract,
            function_selector("mintPrice", &[]),
            encoded_uint(42),
        );
        chain.expect_call(
            contract,
            function_selector("maxMintAmountPerTx", &[]),
            encoded_uint(3),
        );
        chain.expect_call(
            contract,
            function_selector("saleIsActive", &[]),
            encoded_bool(true),
        );

        let detection =
            crate::platforms::generic::detect_generic_sale(contract, &generic_mint_abi(), &chain)
                .await
                .unwrap();

        assert_eq!(detection.price_wei.as_deref(), Some("42"));
        assert_eq!(detection.max_per_tx, Some(3));
        assert_eq!(
            detection.sale_state.as_ref().and_then(|sale| sale.active),
            Some(true)
        );
    }

    #[derive(Clone)]
    struct GenericAbiResolver;

    #[async_trait]
    impl AbiResolver for GenericAbiResolver {
        async fn resolve_abi(&self, _address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
            Ok(generic_mint_abi())
        }
    }

    #[tokio::test]
    async fn analyze_populates_generic_sale_fields() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("mintPrice", &[]),
            encoded_uint(42),
        );
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("maxMintAmountPerTx", &[]),
            encoded_uint(3),
        );
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("saleIsActive", &[]),
            encoded_bool(true),
        );
        let service =
            DetectionService::new_with_chain(MockContractResolver, GenericAbiResolver, chain);

        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 11155111,
            })
            .await
            .unwrap();

        assert_eq!(report.price_wei.as_deref(), Some("42"));
        assert_eq!(report.max_per_tx, Some(3));
        assert_eq!(
            report.sale_state.as_ref().and_then(|sale| sale.active),
            Some(true)
        );
    }

    fn thirdweb_drop_abi() -> ResolvedAbi {
        ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "claim".to_string(),
                    selector: function_selector(
                        "claim",
                        &[
                            "address".to_string(),
                            "uint256".to_string(),
                            "address".to_string(),
                            "uint256".to_string(),
                            "(bytes32[],uint256,uint256,address)".to_string(),
                            "bytes".to_string(),
                        ],
                    ),
                    inputs: vec![
                        "address".to_string(),
                        "uint256".to_string(),
                        "address".to_string(),
                        "uint256".to_string(),
                        "tuple".to_string(),
                        "bytes".to_string(),
                    ],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "getActiveClaimConditionId".to_string(),
                    selector: function_selector("getActiveClaimConditionId", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "getClaimConditionById".to_string(),
                    selector: function_selector("getClaimConditionById", &["uint256".to_string()]),
                    inputs: vec!["uint256".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        }
    }

    #[derive(Clone)]
    struct ThirdwebAbiResolver;

    #[async_trait]
    impl AbiResolver for ThirdwebAbiResolver {
        async fn resolve_abi(&self, _address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
            Ok(thirdweb_drop_abi())
        }
    }

    fn encoded_thirdweb_claim_condition(price_wei: u128, max_per_wallet: u32) -> String {
        let mut buf = "0x".to_string();
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str(&format!("{:064x}", 1000));
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str(&format!("{:064x}", max_per_wallet));
        buf.push_str("0000000000000000000000000000000000000000000000000000000000000000");
        buf.push_str(&format!("{:064x}", price_wei));
        buf.push_str("000000000000000000000000eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee");
        buf.push_str(&format!("{:064x}", 64 * 8));
        buf.push_str(&format!("{:064x}", 0));
        buf
    }

    #[tokio::test]
    async fn analyze_populates_thirdweb_claim_target() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("getActiveClaimConditionId", &[]),
            encoded_uint(7),
        );
        chain.expect_call(
            MOCK_CONTRACT,
            format!(
                "{}{:064x}",
                function_selector("getClaimConditionById", &["uint256".to_string()]),
                7
            ),
            encoded_thirdweb_claim_condition(42, 3),
        );
        let service =
            DetectionService::new_with_chain(MockContractResolver, ThirdwebAbiResolver, chain);

        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 11155111,
            })
            .await
            .unwrap();

        let target = report.mint_target.as_ref().expect("thirdweb mint target");
        assert_eq!(target.platform, "Thirdweb");
        assert_eq!(target.function_name, "claim");
        assert_eq!(target.value_wei.as_deref(), Some("42"));
        assert_eq!(
            report
                .sale_state
                .as_ref()
                .and_then(|sale| sale.max_per_wallet),
            Some(3)
        );
    }

    fn manifold_creator_abi() -> ResolvedAbi {
        ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "getExtensions".to_string(),
                    selector: function_selector("getExtensions", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "registerExtension".to_string(),
                    selector: function_selector(
                        "registerExtension",
                        &["address".to_string(), "string".to_string()],
                    ),
                    inputs: vec!["address".to_string(), "string".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        }
    }

    #[derive(Clone)]
    struct ManifoldAbiResolver;

    #[async_trait]
    impl AbiResolver for ManifoldAbiResolver {
        async fn resolve_abi(&self, _address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
            Ok(manifold_creator_abi())
        }
    }

    #[tokio::test]
    async fn analyze_warns_for_manifold_creator_without_instance() {
        let service = DetectionService::new(MockContractResolver, ManifoldAbiResolver);

        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 11155111,
            })
            .await
            .unwrap();

        assert!(report.mint_target.is_none());
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Manifold")),
            "expected Manifold warning, got: {:?}",
            report.warnings,
        );
    }

    fn zora_drop_abi() -> ResolvedAbi {
        ResolvedAbi {
            source: "EtherscanVerified".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "purchase".to_string(),
                    selector: function_selector("purchase", &["uint256".to_string()]),
                    inputs: vec!["uint256".to_string()],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "saleDetails".to_string(),
                    selector: function_selector("saleDetails", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        }
    }

    #[derive(Clone)]
    struct ZoraAbiResolver;

    #[async_trait]
    impl AbiResolver for ZoraAbiResolver {
        async fn resolve_abi(&self, _address: &str, _chain_id: u64) -> anyhow::Result<ResolvedAbi> {
            Ok(zora_drop_abi())
        }
    }

    fn encoded_zora_sale_details(price_wei: u128, max_per_wallet: u32, active: bool) -> String {
        let mut buf = "0x".to_string();
        buf.push_str(&format!("{:064x}", u128::from(active)));
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str(&format!("{:064x}", price_wei));
        buf.push_str(&format!("{:064x}", 100));
        buf.push_str(&format!("{:064x}", 200));
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str("0000000000000000000000000000000000000000000000000000000000000000");
        buf.push_str(&format!("{:064x}", max_per_wallet));
        buf.push_str(&format!("{:064x}", 0));
        buf.push_str(&format!("{:064x}", 1000));
        buf
    }

    #[tokio::test]
    async fn analyze_populates_zora_purchase_target() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("saleDetails", &[]),
            encoded_zora_sale_details(42, 3, true),
        );
        let service =
            DetectionService::new_with_chain(MockContractResolver, ZoraAbiResolver, chain);

        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 11155111,
            })
            .await
            .unwrap();

        let target = report.mint_target.as_ref().expect("zora mint target");
        assert_eq!(target.platform, "Zora");
        assert_eq!(target.function_name, "purchase");
        assert_eq!(target.value_wei.as_deref(), Some("42"));
        assert_eq!(
            report.sale_state.as_ref().and_then(|sale| sale.active),
            Some(true)
        );
        assert_eq!(
            report
                .sale_state
                .as_ref()
                .and_then(|sale| sale.max_per_wallet),
            Some(3)
        );
        assert_eq!(
            report.sale_state.as_ref().and_then(|sale| sale.start_time),
            Some(100)
        );
        assert_eq!(
            report.sale_state.as_ref().and_then(|sale| sale.end_time),
            Some(200)
        );
    }

    #[tokio::test]
    async fn analyze_warns_when_zora_public_sale_inactive() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("saleDetails", &[]),
            encoded_zora_sale_details(42, 3, false),
        );
        let service =
            DetectionService::new_with_chain(MockContractResolver, ZoraAbiResolver, chain);

        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 11155111,
            })
            .await
            .unwrap();

        let target = report.mint_target.as_ref().expect("zora mint target");
        assert_eq!(target.confidence, 55);
        assert_eq!(
            report.sale_state.as_ref().and_then(|sale| sale.active),
            Some(false)
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Zora public sale is not active"))
        );
    }

    #[test]
    fn custom_site_extraction_ranks_context_candidate_higher() {
        let html = r#"
            <html><body>
            <script>const marketplace = "0x1111111111111111111111111111111111111111";</script>
            <div>Mint the drop by sending ETH to contract
                0x2222222222222222222222222222222222222222</div>
            <script>{"contractAddress":"0x3333333333333333333333333333333333333333"}</script>
            <span>0x0000000000000000000000000000000000000000</span>
            <span>0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2</span>
            </body></html>
        "#;

        let candidates = extract_custom_site_candidates(html);

        assert!(
            !candidates
                .iter()
                .any(|candidate| candidate.address == "0x0000000000000000000000000000000000000000")
        );
        assert!(
            !candidates
                .iter()
                .any(|candidate| candidate.address == "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2")
        );
        assert_eq!(candidates.len(), 3);
        assert_eq!(
            candidates[0].address,
            "0x3333333333333333333333333333333333333333"
        );
        assert!(candidates[0].score >= candidates[1].score);
        assert!(candidates[1].score >= candidates[2].score);
        assert!(
            candidates
                .iter()
                .all(|candidate| candidate.source == "custom-html")
        );
    }

    #[tokio::test]
    async fn custom_site_resolver_fetches_page_and_extracts_candidates() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(GET).path("/mint");
            then.status(200).body(
                r#"<html><body><div>Public mint contract
                   0x4444444444444444444444444444444444444444</div></body></html>"#,
            );
        });
        let resolver = CustomSiteContractResolver::new();

        let contracts = resolver
            .resolve_contracts(&UrlKind::CustomSite {
                url: format!("{}/mint", server.base_url()),
            })
            .await
            .unwrap();

        mock.assert();
        assert_eq!(contracts.len(), 1);
        assert_eq!(
            contracts[0].address,
            "0x4444444444444444444444444444444444444444"
        );
        assert_eq!(contracts[0].source, "custom-html");
    }

    #[tokio::test]
    async fn bytecode_heuristic_resolver_finds_mint_selector() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        chain.expect_code(
            MOCK_CONTRACT,
            "0x608060405263a0712d68600155600b600c600039600b6000f3",
        );
        let resolver = BytecodeHeuristicAbiResolver::new(chain.into());

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 11155111).await.unwrap();

        assert_eq!(abi.source, "BytecodeHeuristic");
        assert!(
            abi.functions
                .iter()
                .any(|function| function.selector == "0xa0712d68"
                    && function.name == "mint"
                    && function.inputs == vec!["uint256".to_string()])
        );
    }

    #[tokio::test]
    async fn bytecode_heuristic_resolver_errors_without_bytecode() {
        use rpc::MockChainReadProvider;

        let chain = MockChainReadProvider::new();
        let resolver = BytecodeHeuristicAbiResolver::new(chain.into());

        let error = resolver
            .resolve_abi(MOCK_CONTRACT, 11155111)
            .await
            .expect_err("no bytecode should fail");

        assert!(error.to_string().contains("no bytecode"));
    }

    #[tokio::test]
    async fn economical_abi_resolver_falls_back_to_bytecode_heuristic() {
        use rpc::MockChainReadProvider;

        let sourcify = MockServer::start();
        sourcify.mock(|when, then| {
            when.method(GET)
                .path(format!("/server/v2/contract/11155111/{MOCK_CONTRACT}"));
            then.status(404);
        });
        let chain = MockChainReadProvider::new();
        chain.expect_code(
            MOCK_CONTRACT,
            "0x608060405263a0712d68600155600b600c600039600b6000f3",
        );
        let resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new(sourcify.base_url()).unwrap(),
            None,
            None,
        )
        .with_bytecode_fallback(chain.into());

        let abi = resolver.resolve_abi(MOCK_CONTRACT, 11155111).await.unwrap();

        assert_eq!(abi.source, "BytecodeHeuristic");
    }

    #[test]
    fn parse_etherscan_abi_expands_recursive_tuple_components() {
        let abi_json = r#"[
            {
                "type": "function",
                "name": "claim",
                "stateMutability": "payable",
                "inputs": [
                    { "name": "_receiver", "type": "address" },
                    { "name": "_quantity", "type": "uint256" },
                    { "name": "_currency", "type": "address" },
                    { "name": "_pricePerToken", "type": "uint256" },
                    {
                        "name": "_allowlistProof",
                        "type": "tuple",
                        "components": [
                            { "name": "proof", "type": "bytes32[]" },
                            { "name": "quantityLimitPerWallet", "type": "uint256" },
                            { "name": "pricePerToken", "type": "uint256" },
                            { "name": "currency", "type": "address" }
                        ]
                    },
                    { "name": "_data", "type": "bytes" }
                ]
            },
            {
                "type": "function",
                "name": "batchAction",
                "stateMutability": "nonpayable",
                "inputs": [
                    {
                        "name": "items",
                        "type": "tuple[]",
                        "components": [
                            { "name": "id", "type": "uint256" },
                            {
                                "name": "nested",
                                "type": "tuple",
                                "components": [
                                    { "name": "to", "type": "address" },
                                    { "name": "flag", "type": "bool" }
                                ]
                            }
                        ]
                    }
                ]
            }
        ]"#;

        let funcs = parse_etherscan_abi(abi_json).expect("should parse tuple ABI");
        assert_eq!(funcs.len(), 2);

        let claim = &funcs[0];
        assert_eq!(
            claim.inputs,
            vec![
                "address",
                "uint256",
                "address",
                "uint256",
                "(bytes32[],uint256,uint256,address)",
                "bytes"
            ]
        );
        let expected_claim_sel = function_selector("claim", &claim.inputs);
        assert_eq!(claim.selector, expected_claim_sel);
        assert_eq!(claim.selector, "0x84bb1e42");

        let batch = &funcs[1];
        assert_eq!(batch.inputs, vec!["(uint256,(address,bool))[]"]);
    }

    #[tokio::test]
    async fn analyze_zora_1155_emits_five_arguments() {
        use rpc::MockChainReadProvider;

        #[derive(Clone)]
        struct Zora1155AbiResolver;
        #[async_trait]
        impl AbiResolver for Zora1155AbiResolver {
            async fn resolve_abi(
                &self,
                _address: &str,
                _chain_id: u64,
            ) -> anyhow::Result<ResolvedAbi> {
                let inputs = vec![
                    "address".to_string(),
                    "uint256".to_string(),
                    "uint256".to_string(),
                    "bytes".to_string(),
                    "address".to_string(),
                ];
                Ok(ResolvedAbi {
                    source: "etherscan".to_string(),
                    functions: vec![FunctionDescriptor {
                        name: "mintWithRewards".to_string(),
                        selector: function_selector("mintWithRewards", &inputs),
                        inputs,
                        payable: true,
                        visibility: "external".to_string(),
                    }],
                    is_proxy: false,
                    implementation: None,
                })
            }
        }

        let chain = MockChainReadProvider::new();
        chain.expect_call(
            MOCK_CONTRACT,
            function_selector("mintFee", &[]),
            format!("0x{:064x}", 777_000_000_000_000u64),
        );
        let service =
            DetectionService::new_with_chain(MockContractResolver, Zora1155AbiResolver, chain);
        let report = service
            .analyze(DetectionRequest {
                url: MOCK_CONTRACT.to_string(),
                chain_id: 8453,
            })
            .await
            .unwrap();
        let target = report.mint_target.expect("zora-1155 target");
        assert_eq!(target.platform, "Zora-1155");
        assert_eq!(target.function_name, "mintWithRewards");
        assert_eq!(target.arguments.len(), 5);
    }

    #[test]
    fn infers_monad_and_robinhood_chain_ids_correctly() {
        assert_eq!(
            infer_chain_id_from_url(
                "https://opensea.io/item/monad/0x1111111111111111111111111111111111111111/1"
            ),
            Some(143)
        );
        assert_eq!(
            infer_chain_id_from_url(
                "https://opensea.io/item/monad-testnet/0x1111111111111111111111111111111111111111/1"
            ),
            Some(10143)
        );
        assert_eq!(
            infer_chain_id_from_url(
                "https://opensea.io/item/robinhood/0x1111111111111111111111111111111111111111/1"
            ),
            Some(4663)
        );
        assert_eq!(
            infer_chain_id_from_url(
                "https://robinhoodchain.blockscout.com/address/0x1111111111111111111111111111111111111111"
            ),
            Some(4663)
        );
        assert_eq!(
            blockscout_base_url_for_chain(4663),
            Some("https://robinhoodchain.blockscout.com/api")
        );
        assert_eq!(
            blockscout_base_url_for_chain(421614),
            Some("https://arbitrum-sepolia.blockscout.com/api")
        );
    }

    #[test]
    fn parses_named_opensea_drop_stages_including_team_gtd_public() {
        let payload = serde_json::json!({
            "stages": [
                {
                    "label": "Team",
                    "stage_type": "allowlist",
                    "start_time": "2026-12-22T18:00:00Z",
                    "price": { "value": "0" },
                    "max_total_mintable_by_wallet": 266
                },
                {
                    "label": "GTD",
                    "stage_type": "allowlist",
                    "start_time": "2026-12-22T18:30:00Z",
                    "price": "free",
                    "max_total_mintable_by_wallet": 1
                },
                {
                    "label": "Public",
                    "stage_type": "public",
                    "start_time": "2026-12-22T19:30:00Z",
                    "end_time": "2026-12-22T20:30:00Z",
                    "price": { "value": "2000000000000000" },
                    "max_total_mintable_by_wallet": 3
                }
            ]
        });

        let stages =
            parse_opensea_drop_stages(&payload, Some("0x00005ea00ac477b1030ce78506496e8c2de24bf5"));
        assert_eq!(stages.len(), 3);
        assert_eq!(stages[0].name, "Team");
        assert_eq!(stages[0].price_wei.as_deref(), Some("0"));
        assert_eq!(stages[0].max_per_wallet, Some(266));
        assert!(stages[0].requires_signature);

        assert_eq!(stages[1].name, "GTD");
        assert_eq!(stages[1].price_wei.as_deref(), Some("0"));
        assert_eq!(stages[1].max_per_wallet, Some(1));

        assert_eq!(stages[2].name, "Public");
        assert_eq!(stages[2].function_name, "mintPublic");
        assert_eq!(stages[2].price_wei.as_deref(), Some("2000000000000000"));
        assert_eq!(stages[2].max_per_wallet, Some(3));
        assert!(!stages[2].requires_signature);
        assert!(stages[2].start_time.is_some() && stages[2].end_time.is_some());
    }

    #[test]
    fn parses_opensea_drop_eligibility_per_stage() {
        let json = serde_json::json!({
            "stages": [
                {
                    "label": "Team",
                    "stage_type": "allowlist",
                    "eligible": false,
                    "mints_remaining": 0
                },
                {
                    "label": "GTD",
                    "stage_type": "allowlist",
                    "eligible": true,
                    "mints_remaining": 1
                },
                {
                    "label": "Public",
                    "stage_type": "public",
                    "eligible": true,
                    "mints_remaining": 3
                }
            ]
        });

        let res = parse_opensea_drop_eligibility(&json);
        assert!(res.eligible);
        assert_eq!(res.stages.len(), 3);
        assert!(!res.stages[0].eligible);
        assert!(res.stages[1].eligible);
        assert_eq!(res.stages[1].mints_remaining, Some(1));
        assert!(res.note.contains("GTD (1 left)"));
        assert!(res.note.contains("Public (3 left)"));
    }

    #[test]
    fn builds_valid_eip55_and_opensea_siwe_message() {
        let checksum = to_eip55_checksum("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed");
        assert_eq!(checksum, "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
        let msg = build_opensea_siwe_message(
            "0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed",
            "abc123nonce",
            "2026-12-22T17:00:00.000Z",
        );
        assert!(msg.starts_with("opensea.io wants you to sign in with your Ethereum account:\n"));
        assert!(msg.contains("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"));
        assert!(msg.contains("Nonce: abc123nonce"));
        assert!(msg.contains("Issued At: 2026-12-22T17:00:00.000Z"));
        assert!(!msg.contains("Expiration Time:"));
    }

    #[test]
    fn decodes_seadrop_allowlist_updated_log_and_ipfs_addresses() {
        // ABI encode (string[] publicKeyURI = [], string allowListURI = "ipfs://QmTestList")
        let uri = b"ipfs://QmTestList";
        let mut data = vec![0u8; 160];
        data[31] = 0x40; // offset to publicKeyURI
        data[63] = 0x60; // offset to allowListURI
        // offset 0x40 (64): publicKeyURI len = 0
        // offset 0x60 (96): allowListURI len = 17
        data[96 + 31] = uri.len() as u8;
        data[128..128 + uri.len()].copy_from_slice(uri);

        let log = serde_json::json!({
            "topics": [
                seadrop_allowlist_updated_topic0(),
                "0x0000000000000000000000002b1b4a4588c7e4d1dbc11b8e122c49938d368103",
                "0x0000000000000000000000000000000000000000000000000000000000000000",
                "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ],
            "data": format!("0x{}", hex::encode(&data))
        });

        let (root, parsed_uri) = decode_allowlist_updated_log(&log).unwrap();
        assert_eq!(
            root,
            "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(parsed_uri, "ipfs://QmTestList");

        let urls = resolve_ipfs_urls(&parsed_uri);
        assert_eq!(urls[0], "https://ipfs.io/ipfs/QmTestList");

        let json_list = r#"[{"address":"0x1111111111111111111111111111111111111111"},{"address":"0x2222222222222222222222222222222222222222"}]"#;
        let addrs = parse_allowlist_addresses_flexible(json_list);
        assert_eq!(addrs.len(), 2);
        assert_eq!(addrs[0], "0x1111111111111111111111111111111111111111");
    }
}
