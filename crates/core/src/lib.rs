use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, NaiveTime, TimeZone, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Dynamic Solidity ABI call argument representation supporting all static and dynamic types.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CallArg {
    /// Unsigned integer (uint8..uint256) represented as decimal or 0x-hex string.
    Uint(String),
    /// Signed integer (int8..int256) represented as decimal string.
    Int(String),
    /// 20-byte EVM address (0x-prefixed hex).
    Address(String),
    /// Boolean value.
    Bool(bool),
    /// Arbitrary dynamic bytes (0x-prefixed hex).
    Bytes(String),
    /// Fixed-size bytes (bytes1..bytes32) as 0x-prefixed hex.
    FixedBytes(String),
    /// UTF-8 string.
    String(String),
    /// Dynamic or fixed-size array (e.g., `bytes32[]` Merkle proofs, `uint256[]` token IDs).
    Array(Vec<CallArg>),
    /// ABI tuple / struct.
    Tuple(Vec<CallArg>),
    /// Pre-encoded raw calldata override (0x-prefixed hex, bypasses function signature encoding).
    RawCalldata(String),
}

/// Trigger condition for automated NFT sniping.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerMode {
    #[default]
    Manual,
    /// Fire when UNIX timestamp (seconds) >= target.
    Timestamp { unix_secs: u64 },
    /// Fire when chain block number >= target.
    BlockNumber { block: u64 },
    /// Fire when an eth_call / Multicall3 read changes to expected state (e.g. `paused()` -> false, `saleActive()` -> true).
    ContractStateFlip {
        contract: String,
        call_signature: String,
        expected_hex: String,
        #[serde(default = "default_poll_ms")]
        poll_interval_ms: u64,
    },
    /// Fire when a matching pending transaction is seen in the mempool (e.g. owner calling `setPublicSaleActive(true)`).
    MempoolPendingTx {
        target_contract: String,
        #[serde(default)]
        from_filter: Option<String>,
        #[serde(default)]
        selector_filter: Option<String>,
    },
    /// Fire when a matching log topic is emitted by a contract.
    EventLog { contract: String, topic0: String },
}

fn default_poll_ms() -> u64 {
    250
}

/// EIP-1559 gas pricing strategy.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum GasStrategy {
    Safe,
    #[default]
    Standard,
    Fast,
    Aggressive,
    Custom {
        max_fee_gwei: u64,
        priority_fee_gwei: u64,
    },
}

/// MEV protection & transaction routing mode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MevMode {
    #[default]
    Public,
    FlashbotsProtect,
    MevShare,
    PrivateBundle,
}

/// Guardrails enforced on both GUI and AI-agent / CLI executions.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct SafetyLimits {
    /// Maximum mint value per transaction in wei (decimal string). Default: 0.1 ETH.
    #[serde(default = "default_max_price_wei")]
    pub max_price_wei: String,
    /// Maximum EIP-1559 maxFeePerGas in gwei. Default: 100 gwei.
    #[serde(default = "default_max_fee_gwei")]
    pub max_fee_gwei: u64,
    /// Maximum total ETH spend across all wallets for a single mint run in wei. Default: 0.25 ETH.
    #[serde(default = "default_max_total_spend_wei")]
    pub max_total_spend_wei: String,
    /// Require pre-flight simulation (`eth_call` / REVM) to succeed before broadcasting.
    #[serde(default = "default_true")]
    pub require_simulation: bool,
    /// Allow live transaction broadcast (false = dry-run only).
    #[serde(default)]
    pub allow_live_execution: bool,
}

fn default_max_price_wei() -> String {
    "100000000000000000".to_string() // 0.1 ETH
}

fn default_max_fee_gwei() -> u64 {
    100
}

fn default_max_total_spend_wei() -> String {
    "250000000000000000".to_string() // 0.25 ETH
}

fn default_true() -> bool {
    true
}

impl Default for SafetyLimits {
    fn default() -> Self {
        Self {
            max_price_wei: default_max_price_wei(),
            max_fee_gwei: default_max_fee_gwei(),
            max_total_spend_wei: default_max_total_spend_wei(),
            require_simulation: true,
            allow_live_execution: false,
        }
    }
}

/// Blockchain execution family.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChainFamily {
    #[default]
    Evm,
    Solana,
    BitcoinOrdinals,
}

impl std::fmt::Display for ChainFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Evm => write!(f, "EVM"),
            Self::Solana => write!(f, "Solana"),
            Self::BitcoinOrdinals => write!(f, "Bitcoin Ordinals"),
        }
    }
}

/// Built-in and custom blockchain configuration.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct ChainConfig {
    pub chain_id: u64,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub family: ChainFamily,
    pub native_symbol: String,
    pub default_rpc_url: String,
    pub default_ws_url: Option<String>,
    pub explorer_url: String,
    pub supports_flashbots: bool,
    pub is_testnet: bool,
}

/// Built-in multi-chain registry (Mainnets + Testnets).
pub struct ChainRegistry;

impl ChainRegistry {
    pub fn builtin_chains() -> Vec<ChainConfig> {
        vec![
            // ---- Mainnets ----
            ChainConfig {
                chain_id: 1,
                slug: "ethereum".to_string(),
                name: "Ethereum Mainnet".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://ethereum-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://ethereum-rpc.publicnode.com".to_string()),
                explorer_url: "https://etherscan.io".to_string(),
                supports_flashbots: true,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 8453,
                slug: "base".to_string(),
                name: "Base".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://base-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://base-rpc.publicnode.com".to_string()),
                explorer_url: "https://basescan.org".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 42161,
                slug: "arbitrum".to_string(),
                name: "Arbitrum One".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://arb1.arbitrum.io/rpc".to_string(),
                default_ws_url: Some("wss://arbitrum-one-rpc.publicnode.com".to_string()),
                explorer_url: "https://arbiscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 56,
                slug: "bnb".to_string(),
                name: "BNB Smart Chain".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "BNB".to_string(),
                default_rpc_url: "https://bsc-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://bsc-rpc.publicnode.com".to_string()),
                explorer_url: "https://bscscan.com".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 4663,
                slug: "robinhood".to_string(),
                name: "Robinhood Chain".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://rpc.mainnet.chain.robinhood.com".to_string(),
                default_ws_url: Some("wss://feed.mainnet.chain.robinhood.com".to_string()),
                explorer_url: "https://robinhoodchain.blockscout.com".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 143,
                slug: "monad".to_string(),
                name: "Monad Mainnet".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "MON".to_string(),
                default_rpc_url: "https://rpc.monad.xyz".to_string(),
                default_ws_url: Some("wss://rpc.monad.xyz".to_string()),
                explorer_url: "https://monadscan.com".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 501,
                slug: "solana".to_string(),
                name: "Solana Mainnet".to_string(),
                family: ChainFamily::Solana,
                native_symbol: "SOL".to_string(),
                default_rpc_url: "https://api.mainnet-beta.solana.com".to_string(),
                default_ws_url: Some("wss://api.mainnet-beta.solana.com".to_string()),
                explorer_url: "https://solscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            ChainConfig {
                chain_id: 0,
                slug: "bitcoin".to_string(),
                name: "Bitcoin (Ordinals)".to_string(),
                family: ChainFamily::BitcoinOrdinals,
                native_symbol: "BTC".to_string(),
                default_rpc_url: "https://mempool.space/api".to_string(),
                default_ws_url: None,
                explorer_url: "https://ordinals.com".to_string(),
                supports_flashbots: false,
                is_testnet: false,
            },
            // ---- Testnets ----
            ChainConfig {
                chain_id: 11155111,
                slug: "sepolia".to_string(),
                name: "Ethereum Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://ethereum-sepolia-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://ethereum-sepolia-rpc.publicnode.com".to_string()),
                explorer_url: "https://sepolia.etherscan.io".to_string(),
                supports_flashbots: true,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 84532,
                slug: "base-sepolia".to_string(),
                name: "Base Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia.base.org".to_string(),
                default_ws_url: Some("wss://base-sepolia-rpc.publicnode.com".to_string()),
                explorer_url: "https://sepolia.basescan.org".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 421614,
                slug: "arbitrum-sepolia".to_string(),
                name: "Arbitrum Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia-rollup.arbitrum.io/rpc".to_string(),
                default_ws_url: Some("wss://arbitrum-sepolia-rpc.publicnode.com".to_string()),
                explorer_url: "https://sepolia.arbiscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 11155420,
                slug: "optimism-sepolia".to_string(),
                name: "Optimism Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia.optimism.io".to_string(),
                default_ws_url: Some("wss://optimism-sepolia-rpc.publicnode.com".to_string()),
                explorer_url: "https://sepolia-optimism.etherscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 10143,
                slug: "monad-testnet".to_string(),
                name: "Monad Testnet".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "MON".to_string(),
                default_rpc_url: "https://testnet-rpc.monad.xyz".to_string(),
                default_ws_url: None,
                explorer_url: "https://testnet.monadexplorer.com".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 46630,
                slug: "robinhood-testnet".to_string(),
                name: "Robinhood Testnet".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://rpc.testnet.chain.robinhood.com".to_string(),
                default_ws_url: Some("wss://feed.testnet.chain.robinhood.com".to_string()),
                explorer_url: "https://explorer.testnet.chain.robinhood.com".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 97,
                slug: "bnb-testnet".to_string(),
                name: "BNB Smart Chain Testnet".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "tBNB".to_string(),
                default_rpc_url: "https://data-seed-prebsc-1-s1.bnbchain.org:8545".to_string(),
                default_ws_url: None,
                explorer_url: "https://testnet.bscscan.com".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 17000,
                slug: "holesky".to_string(),
                name: "Ethereum Holesky".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://ethereum-holesky-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://ethereum-holesky-rpc.publicnode.com".to_string()),
                explorer_url: "https://holesky.etherscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 560048,
                slug: "hoodi".to_string(),
                name: "Ethereum Hoodi".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://ethereum-hoodi-rpc.publicnode.com".to_string(),
                default_ws_url: Some("wss://ethereum-hoodi-rpc.publicnode.com".to_string()),
                explorer_url: "https://hoodi.etherscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 80002,
                slug: "polygon-amoy".to_string(),
                name: "Polygon Amoy".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "POL".to_string(),
                default_rpc_url: "https://rpc-amoy.polygon.technology".to_string(),
                default_ws_url: None,
                explorer_url: "https://amoy.polygonscan.com".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 43113,
                slug: "avalanche-fuji".to_string(),
                name: "Avalanche Fuji".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "AVAX".to_string(),
                default_rpc_url: "https://api.avax-test.network/ext/bc/C/rpc".to_string(),
                default_ws_url: None,
                explorer_url: "https://testnet.snowtrace.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 59141,
                slug: "linea-sepolia".to_string(),
                name: "Linea Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://rpc.sepolia.linea.build".to_string(),
                default_ws_url: None,
                explorer_url: "https://sepolia.lineascan.build".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 534351,
                slug: "scroll-sepolia".to_string(),
                name: "Scroll Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia-rpc.scroll.io".to_string(),
                default_ws_url: None,
                explorer_url: "https://sepolia.scrollscan.com".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 168587773,
                slug: "blast-sepolia".to_string(),
                name: "Blast Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia.blast.io".to_string(),
                default_ws_url: None,
                explorer_url: "https://sepolia.blastscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 999999999,
                slug: "zora-sepolia".to_string(),
                name: "Zora Sepolia".to_string(),
                family: ChainFamily::Evm,
                native_symbol: "ETH".to_string(),
                default_rpc_url: "https://sepolia.rpc.zora.energy".to_string(),
                default_ws_url: None,
                explorer_url: "https://sepolia.explorer.zora.energy".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 502,
                slug: "solana-devnet".to_string(),
                name: "Solana Devnet".to_string(),
                family: ChainFamily::Solana,
                native_symbol: "SOL".to_string(),
                default_rpc_url: "https://api.devnet.solana.com".to_string(),
                default_ws_url: Some("wss://api.devnet.solana.com".to_string()),
                explorer_url: "https://solscan.io".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
            ChainConfig {
                chain_id: 100001,
                slug: "btc-testnet".to_string(),
                name: "Bitcoin Testnet".to_string(),
                family: ChainFamily::BitcoinOrdinals,
                native_symbol: "tBTC".to_string(),
                default_rpc_url: "https://mempool.space/testnet/api".to_string(),
                default_ws_url: None,
                explorer_url: "https://mempool.space/testnet".to_string(),
                supports_flashbots: false,
                is_testnet: true,
            },
        ]
    }

    pub fn by_id(chain_id: u64) -> Option<ChainConfig> {
        Self::builtin_chains()
            .into_iter()
            .find(|c| c.chain_id == chain_id)
    }

    pub fn by_slug(slug: &str) -> Option<ChainConfig> {
        let normalized = slug.trim().to_ascii_lowercase();
        Self::builtin_chains()
            .into_iter()
            .find(|c| c.slug == normalized || c.name.to_ascii_lowercase() == normalized)
    }

    /// Resolve a chain identifier from either numeric chain ID ("8453") or slug ("base", "ethereum").
    pub fn resolve(identifier: &str) -> Option<ChainConfig> {
        if let Ok(id) = identifier.trim().parse::<u64>() {
            return Self::by_id(id);
        }
        match identifier.trim().to_ascii_lowercase().as_str() {
            "eth" | "mainnet" => Self::by_id(1),
            "arb" => Self::by_id(42161),
            "bsc" | "bnb-smart-chain" => Self::by_id(56),
            "rh" => Self::by_id(4663),
            "mon" => Self::by_id(143),
            "sol" => Self::by_id(501),
            "btc" | "ordinals" | "btc-ordinals" => Self::by_id(0),
            "eth-sepolia" | "eth-testnet" => Self::by_id(11155111),
            "arb-sepolia" => Self::by_id(421614),
            "op-sepolia" => Self::by_id(11155420),
            "rh-testnet" => Self::by_id(46630),
            "bsc-testnet" | "tbnb" => Self::by_id(97),
            "eth-holesky" => Self::by_id(17000),
            "eth-hoodi" => Self::by_id(560048),
            "amoy" | "pol-amoy" => Self::by_id(80002),
            "fuji" | "avax-fuji" => Self::by_id(43113),
            "sol-devnet" => Self::by_id(502),
            "bitcoin-testnet" | "tbtc" => Self::by_id(100001),
            other => Self::by_slug(other),
        }
    }

    /// Resolve the canonical block-explorer base URL for a chain ID, never
    /// mistakenly returning Ethereum mainnet `etherscan.io` for a non-mainnet chain.
    pub fn explorer_base_url(chain_id: u64, configured_explorer: Option<&str>) -> String {
        if let Some(cfg) = configured_explorer
            .map(|s| s.trim().trim_end_matches('/'))
            .filter(|s| !s.is_empty())
        {
            let lower = cfg.to_ascii_lowercase();
            let is_wrong_eth_mainnet = chain_id != 1
                && (lower == "https://etherscan.io" || lower == "http://etherscan.io");
            if !is_wrong_eth_mainnet {
                return cfg.to_string();
            }
        }

        if let Some(chain) = Self::by_id(chain_id) {
            let trimmed = chain.explorer_url.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }

        match chain_id {
            10 => "https://optimistic.etherscan.io",
            137 => "https://polygonscan.com",
            43114 => "https://snowtrace.io",
            59144 => "https://lineascan.build",
            534352 => "https://scrollscan.com",
            81457 => "https://blastscan.io",
            7777777 => "https://explorer.zora.energy",
            _ => "https://etherscan.io",
        }
        .to_string()
    }

    /// Build a chain-accurate transaction URL on the corresponding block explorer.
    pub fn explorer_tx_url(
        chain_id: u64,
        tx_hash: &str,
        configured_explorer: Option<&str>,
    ) -> String {
        let base = Self::explorer_base_url(chain_id, configured_explorer);
        let hash = tx_hash.trim();
        if chain_id == 502 {
            // Solana Devnet on Solscan requires cluster query param.
            format!("{base}/tx/{hash}?cluster=devnet")
        } else if chain_id == 0 && base.contains("ordinals.com") {
            format!("https://mempool.space/tx/{hash}")
        } else {
            format!("{base}/tx/{hash}")
        }
    }

    /// Build a chain-accurate NFT token page URL on the corresponding block explorer.
    pub fn explorer_nft_url(
        chain_id: u64,
        contract: &str,
        token_id: &str,
        configured_explorer: Option<&str>,
    ) -> String {
        let base = Self::explorer_base_url(chain_id, configured_explorer);
        let c = contract.trim();
        let id = token_id.trim();
        let lower = base.to_ascii_lowercase();
        if chain_id == 502 {
            format!("{base}/token/{c}?cluster=devnet")
        } else if chain_id == 501 {
            format!("{base}/token/{c}")
        } else if lower.contains("blockscout")
            || lower.contains("explorer.zora")
            || lower.contains("chain.robinhood")
            || lower.contains("monadexplorer")
        {
            format!("{base}/token/{c}/instance/{id}")
        } else {
            format!("{base}/nft/{c}/{id}")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct MintConfig {
    pub chain_id: u64,
    pub contract_address: String,
    pub function_signature: String,
    pub value_wei: String,
    /// Dynamic call arguments matching `function_signature` parameters.
    #[serde(default)]
    pub args: Vec<CallArg>,
    /// Optional raw calldata override (takes precedence over `function_signature` + `args`).
    #[serde(default)]
    pub raw_calldata: Option<String>,
    /// Optional gas limit override (if None, estimated via simulator + buffer).
    #[serde(default)]
    pub gas_limit_override: Option<u64>,
    /// Gas pricing strategy.
    #[serde(default)]
    pub gas_strategy: GasStrategy,
    /// Trigger condition for automated sniping.
    #[serde(default)]
    pub trigger: TriggerMode,
    /// Wallet addresses or group name selected for execution.
    #[serde(default)]
    pub wallet_group: Option<String>,
    /// Explicit wallet addresses (overrides wallet_group if non-empty).
    #[serde(default)]
    pub wallet_addresses: Vec<String>,
    /// MEV routing preference.
    #[serde(default)]
    pub mev_mode: MevMode,
    /// Per-target safety limits.
    #[serde(default)]
    pub safety: SafetyLimits,
    /// Optional Merkle proof (`bytes32[]`) for allowlist mints.
    #[serde(default)]
    pub merkle_proof: Vec<String>,
    /// Optional EIP-712 / server signature hex payload.
    #[serde(default)]
    pub signature_hex: Option<String>,
}

impl MintConfig {
    pub fn minimal(
        chain_id: u64,
        contract_address: impl Into<String>,
        function_signature: impl Into<String>,
        value_wei: impl Into<String>,
    ) -> Self {
        Self {
            chain_id,
            contract_address: contract_address.into(),
            function_signature: function_signature.into(),
            value_wei: value_wei.into(),
            args: Vec::new(),
            raw_calldata: None,
            gas_limit_override: None,
            gas_strategy: GasStrategy::default(),
            trigger: TriggerMode::default(),
            wallet_group: None,
            wallet_addresses: Vec::new(),
            mev_mode: MevMode::default(),
            safety: SafetyLimits {
                allow_live_execution: true,
                ..SafetyLimits::default()
            },
            merkle_proof: Vec::new(),
            signature_hex: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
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

    pub fn transition_to(&mut self, next: TargetStatus) -> Result<(), CoreError> {
        let valid = matches!(
            (self.status, next),
            (
                TargetStatus::Draft,
                TargetStatus::Armed | TargetStatus::Archived
            ) | (
                TargetStatus::Armed,
                TargetStatus::Draft | TargetStatus::Triggered | TargetStatus::Archived
            ) | (
                TargetStatus::Triggered,
                TargetStatus::Submitting | TargetStatus::Failed | TargetStatus::Archived
            ) | (
                TargetStatus::Submitting,
                TargetStatus::Confirmed | TargetStatus::Failed | TargetStatus::Archived
            ) | (
                TargetStatus::Confirmed | TargetStatus::Failed,
                TargetStatus::Draft | TargetStatus::Armed | TargetStatus::Archived
            )
        );
        if !valid {
            return Err(CoreError::InvalidTransition);
        }
        self.status = next;
        self.updated_at = Utc::now();
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub enum TargetStatus {
    Draft,
    Armed,
    Triggered,
    Submitting,
    Confirmed,
    Failed,
    Archived,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TxStatus {
    Pending,
    Confirmed,
    Failed,
    Replaced,
    Cancelled,
}

/// Persisted transaction history record.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct TxRecord {
    pub id: Uuid,
    pub target_id: Option<Uuid>,
    pub chain_id: u64,
    pub wallet_address: String,
    pub tx_hash: String,
    pub nonce: u64,
    pub max_fee_wei: String,
    pub priority_fee_wei: String,
    pub gas_limit: u64,
    pub gas_used: Option<u64>,
    pub value_wei: String,
    pub status: TxStatus,
    pub mev_mode: MevMode,
    pub minted_token_ids: Vec<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Persisted RPC endpoint configuration.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct RpcEndpointProfile {
    pub id: Uuid,
    pub chain_id: u64,
    pub label: String,
    pub http_url: String,
    pub ws_url: Option<String>,
    pub priority: u32,
    pub enabled: bool,
    pub last_latency_ms: Option<u64>,
}

/// Wallet group metadata for multi-wallet operations.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct WalletGroup {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("target label cannot be empty")]
    InvalidLabel,
    #[error("invalid target state transition")]
    InvalidTransition,
    #[error("invalid value: {0}")]
    InvalidValue(String),
}

/// Parse a decimal or 0x-hex string into `u128` wei.
pub fn parse_wei(raw: &str) -> Result<u128, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    if let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u128::from_str_radix(hex_part, 16)
            .map_err(|_| CoreError::InvalidValue(format!("invalid hex wei: {raw}")))
    } else {
        trimmed
            .parse::<u128>()
            .map_err(|_| CoreError::InvalidValue(format!("invalid decimal wei: {raw}")))
    }
}

/// Format wei as a human-readable ETH string with up to 6 decimal places.
pub fn format_eth(wei: u128) -> String {
    let eth_whole = wei / 1_000_000_000_000_000_000;
    let frac = (wei % 1_000_000_000_000_000_000) / 1_000_000_000_000;
    format!("{eth_whole}.{frac:06}")
}

/// Return the machine's current UTC offset in seconds (e.g., `+25200` for UTC+07:00).
pub fn local_utc_offset_secs() -> i32 {
    Local::now().offset().local_minus_utc()
}

/// Return a compact label for the local UTC offset (e.g., `"UTC+07:00"`).
pub fn local_tz_label() -> String {
    let offset = local_utc_offset_secs();
    let sign = if offset >= 0 { '+' } else { '-' };
    let abs = offset.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
}

/// Format a UNIX timestamp (seconds) as `"YYYY-MM-DD HH:MM:SS"` using an explicit UTC offset.
pub fn format_datetime_with_offset(unix_secs: u64, offset_secs: i32) -> String {
    let Some(offset) = FixedOffset::east_opt(offset_secs) else {
        return unix_secs.to_string();
    };
    match Utc.timestamp_opt(unix_secs as i64, 0).single() {
        Some(dt) => dt
            .with_timezone(&offset)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        None => unix_secs.to_string(),
    }
}

/// Format a UNIX timestamp (seconds) as `"YYYY-MM-DD HH:MM:SS"` in the user's local timezone.
pub fn format_local_datetime(unix_secs: u64) -> String {
    format_datetime_with_offset(unix_secs, local_utc_offset_secs())
}

/// Format a remaining duration in milliseconds as `"HH:MM:SS"` or `"Xd HH:MM:SS"`.
pub fn format_countdown_ms(remaining_ms: i64) -> String {
    if remaining_ms <= 0 {
        return "00:00:00".to_string();
    }
    // Round up partial seconds so users don't see `00:00:00` while 400ms still remain.
    let total_secs = (remaining_ms + 999) / 1000;
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{days}d {hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{hours:02}:{mins:02}:{secs:02}")
    }
}

/// Parse a user-supplied mint schedule time into exact UNIX milliseconds.
///
/// Supports:
/// - Relative offsets: `+500ms`, `+10s`, `+5m`, `+2h`
/// - Raw UNIX seconds (`1797967800`) or milliseconds (`1797967800000`)
/// - RFC 3339 / ISO-8601 (`2026-12-23T02:30:00+07:00`, `2026-12-22T19:30:00Z`)
/// - Date-time without offset (`2026-12-23 02:30:00`, `2026-12-23 02:30`, `2026-12-23T02:30:00`)
/// - Clock time only (`02:30:00`, `02:30`) — uses today in `offset_secs`, rolling to tomorrow if already passed.
pub fn parse_schedule_time_ms(raw: &str, now_ms: i64, offset_secs: i32) -> Result<i64, CoreError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(CoreError::InvalidValue(
            "schedule time cannot be empty (use e.g. 2026-12-23 02:30:00, 02:30:00, +1m, or unix)"
                .to_string(),
        ));
    }

    // 1. Relative offset (`+10s`, `+2m`, `+1h`, `+500ms`)
    if let Some(rel) = s.strip_prefix('+') {
        let rel_l = rel.trim().to_ascii_lowercase();
        let (num_str, mult_ms): (&str, i64) = if let Some(n) = rel_l.strip_suffix("ms") {
            (n.trim(), 1)
        } else if let Some(n) = rel_l.strip_suffix('s') {
            (n.trim(), 1_000)
        } else if let Some(n) = rel_l.strip_suffix('m') {
            (n.trim(), 60_000)
        } else if let Some(n) = rel_l.strip_suffix('h') {
            (n.trim(), 3_600_000)
        } else {
            return Err(CoreError::InvalidValue(format!(
                "invalid relative time '{raw}' (use +10s, +5m, +1h, or +500ms)"
            )));
        };
        let qty = num_str.parse::<i64>().map_err(|_| {
            CoreError::InvalidValue(format!("invalid relative duration number in '{raw}'"))
        })?;
        if qty < 0 {
            return Err(CoreError::InvalidValue(format!(
                "relative duration must be non-negative: '{raw}'"
            )));
        }
        return now_ms
            .checked_add(qty.saturating_mul(mult_ms))
            .ok_or_else(|| CoreError::InvalidValue("relative time overflow".to_string()));
    }

    // 2. Raw UNIX timestamp (seconds or milliseconds)
    if s.chars().all(|c| c.is_ascii_digit()) {
        let val = s
            .parse::<i64>()
            .map_err(|_| CoreError::InvalidValue(format!("invalid unix timestamp: '{raw}'")))?;
        return if val >= 100_000_000_000 {
            Ok(val)
        } else {
            Ok(val.saturating_mul(1_000))
        };
    }

    // 3. RFC 3339 / ISO-8601 with explicit timezone offset or `Z`
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp_millis());
    }

    let offset = FixedOffset::east_opt(offset_secs)
        .ok_or_else(|| CoreError::InvalidValue(format!("invalid UTC offset: {offset_secs}")))?;

    // 4. Local date-time without explicit offset
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            return offset
                .from_local_datetime(&naive)
                .single()
                .map(|dt| dt.timestamp_millis())
                .ok_or_else(|| {
                    CoreError::InvalidValue(format!("ambiguous local datetime: '{raw}'"))
                });
        }
    }

    // 5. Time-of-day only (`HH:MM:SS` or `HH:MM`) — today in `offset`, or tomorrow if passed
    for fmt in ["%H:%M:%S%.f", "%H:%M:%S", "%H:%M"] {
        if let Ok(naive_time) = NaiveTime::parse_from_str(s, fmt) {
            let now_dt = Utc
                .timestamp_millis_opt(now_ms)
                .single()
                .ok_or_else(|| CoreError::InvalidValue("invalid current clock".to_string()))?
                .with_timezone(&offset);
            let mut target_date = now_dt.date_naive();
            let mut candidate = target_date.and_time(naive_time);
            if let Some(dt) = offset.from_local_datetime(&candidate).single()
                && dt.timestamp_millis() <= now_ms
            {
                target_date = target_date
                    .succ_opt()
                    .ok_or_else(|| CoreError::InvalidValue("date overflow".to_string()))?;
                candidate = target_date.and_time(naive_time);
            }
            return offset
                .from_local_datetime(&candidate)
                .single()
                .map(|dt| dt.timestamp_millis())
                .ok_or_else(|| CoreError::InvalidValue(format!("invalid local time: '{raw}'")));
        }
    }

    Err(CoreError::InvalidValue(format!(
        "unrecognized time '{raw}' (use YYYY-MM-DD HH:MM:SS, HH:MM:SS, +1m, RFC3339, or unix)"
    )))
}

/// Parse a user-supplied mint schedule time using the current system clock & local timezone.
pub fn parse_schedule_time_local_ms(raw: &str) -> Result<i64, CoreError> {
    parse_schedule_time_ms(raw, Utc::now().timestamp_millis(), local_utc_offset_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mint_config() -> MintConfig {
        MintConfig::minimal(
            11155111,
            "0x0000000000000000000000000000000000000000",
            "mint()",
            "0",
        )
    }

    #[test]
    fn creates_target_in_draft_status() {
        let target = MintTarget::new("Test mint", mint_config()).unwrap();

        assert_eq!(target.label, "Test mint");
        assert_eq!(target.status, TargetStatus::Draft);
        assert_eq!(target.source_url, None);
    }

    #[test]
    fn rejects_empty_label() {
        let result = MintTarget::new(" ", mint_config());

        assert_eq!(result.unwrap_err(), CoreError::InvalidLabel);
    }

    #[test]
    fn serializes_status_as_variant_name() {
        let status = serde_json::to_string(&TargetStatus::Armed).unwrap();

        assert_eq!(status, "\"Armed\"");
    }

    #[test]
    fn resolves_builtin_chains_by_slug_and_id() {
        assert_eq!(ChainRegistry::resolve("eth").unwrap().chain_id, 1);
        assert_eq!(ChainRegistry::resolve("base").unwrap().chain_id, 8453);
        assert_eq!(ChainRegistry::resolve("42161").unwrap().slug, "arbitrum");
        assert_eq!(ChainRegistry::resolve("bnb").unwrap().chain_id, 56);
        assert_eq!(ChainRegistry::resolve("robinhood").unwrap().chain_id, 4663);
        assert_eq!(ChainRegistry::resolve("monad").unwrap().chain_id, 143);
        assert_eq!(
            ChainRegistry::resolve("solana").unwrap().family,
            ChainFamily::Solana
        );
        assert_eq!(
            ChainRegistry::resolve("btc").unwrap().family,
            ChainFamily::BitcoinOrdinals
        );
        assert_eq!(
            ChainRegistry::resolve("sepolia").unwrap().chain_id,
            11155111
        );
        assert_eq!(
            ChainRegistry::resolve("base-sepolia").unwrap().chain_id,
            84532
        );
        assert_eq!(
            ChainRegistry::resolve("arbitrum-sepolia").unwrap().chain_id,
            421614
        );
        assert!(ChainRegistry::resolve("unknown-chain").is_none());
    }

    #[test]
    fn mint_config_deserializes_legacy_minimal_json() {
        let legacy = r#"{
            "chain_id": 1,
            "contract_address": "0x1111111111111111111111111111111111111111",
            "function_signature": "mint(uint256)",
            "value_wei": "10000000000000000"
        }"#;
        let parsed: MintConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.chain_id, 1);
        assert!(parsed.args.is_empty());
        assert_eq!(parsed.mev_mode, MevMode::Public);
        assert!(parsed.safety.require_simulation);
        assert!(!parsed.safety.allow_live_execution);
    }

    #[test]
    fn target_lifecycle_transitions_enforce_state_machine() {
        let mut target = MintTarget::new("NFT Drop", mint_config()).unwrap();
        assert!(target.transition_to(TargetStatus::Triggered).is_err());
        target.transition_to(TargetStatus::Armed).unwrap();
        target.transition_to(TargetStatus::Triggered).unwrap();
        target.transition_to(TargetStatus::Submitting).unwrap();
        target.transition_to(TargetStatus::Confirmed).unwrap();
        target.transition_to(TargetStatus::Archived).unwrap();
        assert!(target.transition_to(TargetStatus::Armed).is_err());
    }

    #[test]
    fn parse_wei_and_format_eth_handle_decimal_and_hex() {
        assert_eq!(parse_wei("1000000000000000000").unwrap(), 10u128.pow(18));
        assert_eq!(parse_wei("0xde0b6b3a7640000").unwrap(), 10u128.pow(18));
        assert_eq!(format_eth(1_500_000_000_000_000_000), "1.500000");
        assert!(parse_wei("not-a-number").is_err());
    }

    #[test]
    fn parses_schedule_times_across_formats() {
        // 2026-12-22 23:00:00 UTC+07:00 = 2026-12-22T16:00:00Z
        let now_ms = DateTime::parse_from_rfc3339("2026-12-22T16:00:00Z")
            .unwrap()
            .timestamp_millis();
        let wib = 7 * 3600;

        // Relative offsets
        assert_eq!(
            parse_schedule_time_ms("+10s", now_ms, wib).unwrap(),
            now_ms + 10_000
        );
        assert_eq!(
            parse_schedule_time_ms("+2m", now_ms, wib).unwrap(),
            now_ms + 120_000
        );
        assert_eq!(
            parse_schedule_time_ms("+500ms", now_ms, wib).unwrap(),
            now_ms + 500
        );

        // Unix seconds & milliseconds
        assert_eq!(
            parse_schedule_time_ms("1797967800", now_ms, wib).unwrap(),
            1_797_967_800_000
        );
        assert_eq!(
            parse_schedule_time_ms("1797967800250", now_ms, wib).unwrap(),
            1_797_967_800_250
        );

        // RFC3339
        assert_eq!(
            parse_schedule_time_ms("2026-12-22T19:30:00Z", now_ms, wib).unwrap(),
            DateTime::parse_from_rfc3339("2026-12-23T02:30:00+07:00")
                .unwrap()
                .timestamp_millis()
        );

        // Local date-time without offset (WIB)
        assert_eq!(
            parse_schedule_time_ms("2026-12-23 02:30:00", now_ms, wib).unwrap(),
            DateTime::parse_from_rfc3339("2026-12-22T19:30:00Z")
                .unwrap()
                .timestamp_millis()
        );

        // Time-of-day rolls to tomorrow when earlier than current local time (23:00 WIB)
        assert_eq!(
            parse_schedule_time_ms("02:30:00", now_ms, wib).unwrap(),
            DateTime::parse_from_rfc3339("2026-12-23T02:30:00+07:00")
                .unwrap()
                .timestamp_millis()
        );
        // Same day when later than 23:00 WIB
        assert_eq!(
            parse_schedule_time_ms("23:30", now_ms, wib).unwrap(),
            DateTime::parse_from_rfc3339("2026-12-22T23:30:00+07:00")
                .unwrap()
                .timestamp_millis()
        );

        // Format helpers
        let ts_secs = DateTime::parse_from_rfc3339("2026-12-22T19:30:00Z")
            .unwrap()
            .timestamp() as u64;
        assert_eq!(
            format_datetime_with_offset(ts_secs, wib),
            "2026-12-23 02:30:00"
        );
        assert_eq!(format_countdown_ms(0), "00:00:00");
        assert_eq!(format_countdown_ms(400), "00:00:01");
        assert_eq!(format_countdown_ms(3_661_000), "01:01:01");
        assert_eq!(format_countdown_ms(90_061_000), "1d 01:01:01");
    }
}
