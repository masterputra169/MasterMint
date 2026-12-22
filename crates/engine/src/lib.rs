pub mod contracts;

pub use bridge;
pub use btc_ordinals;
pub use detection::security;
pub use mempool::artemis;
pub use mev;
pub use radar;
pub use rarity;
pub use seaport;
pub use solana_mint;
pub use wallet::{
    BatchCall, EIP7702_MAGIC, EIP7702_TX_TYPE, Eip7702Authorization, SignedAuthorization,
    eip7702_authorization_hash, encode_batch_execute_calldata, sign_eip7702_authorization,
    sign_eip7702_type4_tx,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, Utc};
use detection::{
    BlockscoutAbiResolver, CustomSiteContractResolver, DetectionReport, DetectionRequest,
    DetectionService, DirectContractResolver, EconomicalAbiResolver, EtherscanAbiResolver,
    HybridContractResolver, OpenSeaHtmlContractResolver, ReservoirContractResolver,
    SourcifyAbiResolver, UrlKind, blockscout_base_url_for_chain, classify_url,
    infer_chain_id_from_url, reservoir_base_url_for_chain,
};
use gas_oracle::{GasMode, GasOracle, RollingGasOracle};
use mastermint_core::{
    CallArg, ChainConfig, ChainFamily, ChainRegistry, GasStrategy, MevMode, MintConfig, MintTarget,
    RpcEndpointProfile, SafetyLimits, TargetStatus, TriggerMode, TxRecord, TxStatus, format_eth,
    parse_wei,
};
use mev::{
    Bundle, FLASHBOTS_MAINNET_RELAY, FLASHBOTS_PROTECT_MAINNET, FLASHBOTS_PROTECT_SEPOLIA,
    FLASHBOTS_SEPOLIA_RELAY, FlashbotsAuth, RelayClient,
};
use rpc::{
    BlockProvider, ChainReadBackend, ChainReadProvider, EndpointHealth, RawTxBroadcaster,
    RpcEndpointConfig, RpcPool, WsEvent, spawn_ws_logs_stream, spawn_ws_stream,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use simulator::{SimulationOutcome, SimulationRequest, Simulator, humanize_revert_reason};
use storage::{AppSettings, Storage, StoredWalletMeta, default_vault_path};
use tokio::sync::{RwLock, broadcast};
use tx_pipeline::{encode_dynamic_calldata, parse_minted_token_ids};
use uuid::Uuid;
use wallet::{Signer, Vault, VaultEntryMeta, compute_sweep_amount, generate_mnemonic};

/// Live events emitted by `MasterMintEngine` for Desktop GUI & CLI/MCP consumers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EngineEvent {
    Log {
        timestamp: DateTime<Utc>,
        level: String,
        message: String,
    },
    BlockHead {
        chain_id: u64,
        block_number: u64,
        base_fee_gwei: Option<f64>,
    },
    TargetUpdated {
        target_id: Uuid,
        status: TargetStatus,
    },
    SimulationFinished {
        target_id: Option<Uuid>,
        wallet: String,
        outcome: SimulationOutcome,
    },
    TxSubmitted {
        tx_hash: String,
        wallet: String,
        chain_id: u64,
        mev_mode: MevMode,
    },
    TxConfirmed {
        tx_hash: String,
        gas_used: Option<u64>,
        minted_token_ids: Vec<String>,
    },
    TxFailed {
        tx_hash: String,
        reason: String,
    },
    SnipeTriggered {
        target_id: Uuid,
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GasQuoteReport {
    pub chain_id: u64,
    pub strategy: GasStrategy,
    pub base_fee_wei: u128,
    pub max_fee_per_gas_wei: u128,
    pub max_priority_fee_per_gas_wei: u128,
    pub max_fee_gwei: f64,
    pub priority_fee_gwei: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletBalanceReport {
    pub address: String,
    pub label: String,
    pub group: String,
    pub chain_id: u64,
    pub balance_wei: String,
    pub balance_eth: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletEligibilityEntry {
    pub address: String,
    pub label: String,
    pub group: String,
    pub balance_eth: String,
    pub balance_sufficient: bool,
    pub allowlist_matched: Option<bool>,
    pub simulation_ok: Option<bool>,
    pub eligible: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenSeaWalletCheckEntry {
    pub address: String,
    pub label: String,
    pub group: String,
    pub eligible: Option<bool>,
    pub source: String,
    pub summary: String,
    pub stages: Vec<detection::OpenSeaStageEligibility>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenSeaDropWalletsReport {
    pub slug: String,
    pub eligible_count: usize,
    pub total_wallets: usize,
    pub notes: Vec<String>,
    pub entries: Vec<OpenSeaWalletCheckEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EligibilityReport {
    pub target_id: Uuid,
    pub target_label: String,
    pub chain_id: u64,
    pub contract_address: String,
    pub value_wei: String,
    pub allowlist_loaded: bool,
    pub total_wallets: usize,
    pub eligible_count: usize,
    pub entries: Vec<WalletEligibilityEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintExecutionRequest {
    pub target_id: Uuid,
    pub wallet_group: Option<String>,
    pub wallet_addresses: Vec<String>,
    pub mev_mode_override: Option<MevMode>,
    pub max_gas_gwei_override: Option<u64>,
    /// Default: true (safe dry-run). Must be explicitly set to false AND permitted by SafetyLimits to broadcast.
    pub dry_run: bool,
    /// Skip pre-flight simulation failure blocking (only when explicitly requested).
    pub skip_simulation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletMintOutcome {
    pub wallet: String,
    pub dry_run: bool,
    pub simulation: Option<SimulationOutcome>,
    pub tx_hash: Option<String>,
    pub nonce: Option<u64>,
    pub gas_limit: u64,
    pub max_fee_gwei: f64,
    pub value_wei: String,
    pub mev_mode: MevMode,
    pub error: Option<String>,
    #[serde(default)]
    pub submit_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintExecutionReport {
    pub target_id: Uuid,
    pub chain_id: u64,
    pub contract_address: String,
    pub calldata_hex: String,
    pub dry_run: bool,
    pub total_value_wei: String,
    pub gas_quote: GasQuoteReport,
    pub outcomes: Vec<WalletMintOutcome>,
    #[serde(default)]
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackrunRequest {
    pub target_id: Uuid,
    pub wallet_group: Option<String>,
    pub deployer_filter: Option<String>,
    pub custom_selectors: Vec<String>,
    pub prefer_private_bundle: bool,
    pub only_eligible: bool,
    pub allowlist_path: Option<String>,
    pub max_wait_secs: u64,
    pub poll_interval_ms: u64,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackrunReport {
    pub action: mempool::artemis::BackrunAction,
    pub mint_report: MintExecutionReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BtcExecutionOutcome {
    pub dry_run: bool,
    pub wallet_address: String,
    pub plan: btc_ordinals::CommitRevealPlan,
    pub broadcast_commit_txid: Option<String>,
    pub broadcast_reveal_txid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BtcRuneOutcome {
    pub dry_run: bool,
    pub wallet_address: String,
    pub plan: btc_ordinals::RuneMintPlan,
    pub broadcast_txid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BtcSplitOutcome {
    pub dry_run: bool,
    pub wallet_address: String,
    pub plan: btc_ordinals::UtxoSplitPlan,
    pub broadcast_txid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NftSweepRequest {
    pub chain_id: u64,
    pub contract_address: String,
    /// `erc721` or `erc1155`
    pub standard: String,
    pub destination: String,
    /// Optional wallet group to scan (empty/None = all vault wallets)
    pub wallet_group: Option<String>,
    /// Explicit Token IDs to sweep; if empty, auto-discovers confirmed minted token IDs from local Tx history.
    pub token_ids: Vec<u128>,
    /// Quantity per ERC-1155 token (ignored for ERC-721; 0 = sweep full balance)
    pub erc1155_amount: u128,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NftSweepItem {
    pub from_wallet: String,
    pub token_id: String,
    pub amount: u128,
    pub tx_hash: Option<String>,
    pub simulated_ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NftSweepReport {
    pub chain_id: u64,
    pub contract_address: String,
    pub destination: String,
    pub standard: String,
    pub dry_run: bool,
    pub total_found: usize,
    pub transferred: usize,
    pub failed: usize,
    pub items: Vec<NftSweepItem>,
}

/// Canonical OpenSea Seaport Conduit (recommended approval target for OpenSea listings).
pub const OPENSEA_CONDUIT_ADDRESS: &str = "0x1e0049783f008a0085193e00003d00cd54003c71";
pub const BLUR_EXECUTION_DELEGATE: &str = "0x00000000000111abe46ff893f3b2fdf1f759a8a8";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalStatusEntry {
    pub wallet: String,
    pub wallet_label: String,
    pub operator_name: String,
    pub operator_address: String,
    pub approved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalMatrixReport {
    pub chain_id: u64,
    pub contract_address: String,
    pub total_checked: usize,
    pub active_approvals: usize,
    pub entries: Vec<ApprovalStatusEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalActionItem {
    pub wallet: String,
    pub operator: String,
    pub approved: bool,
    pub tx_hash: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalActionReport {
    pub chain_id: u64,
    pub contract_address: String,
    pub operator: String,
    pub approved: bool,
    pub dry_run: bool,
    pub succeeded: usize,
    pub failed: usize,
    pub items: Vec<ApprovalActionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainPnlSummary {
    pub chain_id: u64,
    pub tx_count: usize,
    pub confirmed: usize,
    pub failed: usize,
    pub nfts_minted: usize,
    pub mint_spend_eth: f64,
    pub gas_spend_eth: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortfolioPnlReport {
    pub total_txs: usize,
    pub confirmed_txs: usize,
    pub failed_txs: usize,
    pub pending_txs: usize,
    pub dry_run_txs: usize,
    pub win_rate_pct: f64,
    pub total_nfts_minted: usize,
    pub total_mint_spend_eth: f64,
    pub total_gas_spend_eth: f64,
    pub total_cost_eth: f64,
    pub avg_cost_per_nft_eth: f64,
    pub by_chain: Vec<ChainPnlSummary>,
}

impl PortfolioPnlReport {
    pub fn to_csv(&self) -> String {
        let mut out = String::from(
            "chain_id,tx_count,confirmed,failed,nfts_minted,mint_spend_eth,gas_spend_eth\n",
        );
        for c in &self.by_chain {
            out.push_str(&format!(
                "{},{},{},{},{},{:.6},{:.6}\n",
                c.chain_id,
                c.tx_count,
                c.confirmed,
                c.failed,
                c.nfts_minted,
                c.mint_spend_eth,
                c.gas_spend_eth
            ));
        }
        out
    }
}

async fn try_multicall3_eth_balances(
    pool: &RpcPool,
    wallets: &[StoredWalletMeta],
) -> Option<Vec<u128>> {
    let mut calls = Vec::with_capacity(wallets.len());
    for w in wallets {
        let clean = w.address.trim().trim_start_matches("0x");
        if clean.len() != 40 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // Multicall3.getEthBalance(address) selector = 0x4d2301cc
        calls.push(mempool::Multicall3Call {
            target: mempool::MULTICALL3_ADDRESS.to_string(),
            allow_failure: true,
            call_data: format!(
                "0x4d2301cc000000000000000000000000{}",
                clean.to_ascii_lowercase()
            ),
        });
    }

    let batcher = mempool::Multicall3Batcher::new(ChainReadBackend::Pool(pool.clone()));
    let results = batcher.aggregate3(&calls).await.ok()?;
    if results.len() != wallets.len() {
        return None;
    }

    let mut out = Vec::with_capacity(results.len());
    for r in results {
        if !r.success {
            return None;
        }
        let hex_word = r.return_data.trim().trim_start_matches("0x");
        if hex_word.len() < 64 {
            return None;
        }
        // Parse low 128 bits of the uint256 balance word (safe for all practical ETH balances).
        let bal = u128::from_str_radix(&hex_word[32..64], 16).ok()?;
        out.push(bal);
    }
    Some(out)
}

/// Result of signing/building an EIP-7702 Type-4 sponsored batch mint transaction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eip7702Type4Report {
    pub chain_id: u64,
    pub sponsor: String,
    pub delegator: String,
    pub delegate_contract: String,
    pub target_contract: String,
    pub tx_hash: String,
    pub raw_tx_hex: String,
    pub authorization: SignedAuthorization,
    pub max_fee_gwei: f64,
    pub dry_run: bool,
    pub broadcast_tx_hash: Option<String>,
}

/// Result of sequential MEV bundle simulation (`mev_simBundle`) and optional multi-builder send.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MevBundleSimReport {
    pub chain_id: u64,
    pub target_block: u64,
    pub endpoints: Vec<String>,
    pub success: bool,
    pub gas_used: Option<u64>,
    pub error: Option<String>,
    pub submissions: Vec<(String, Result<String, String>)>,
}

/// Supported 1-click multi-chain RPC providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcProviderPreset {
    Alchemy,
    Infura,
    Drpc,
    Helius,
}

impl RpcProviderPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Alchemy => "Alchemy",
            Self::Infura => "Infura",
            Self::Drpc => "dRPC",
            Self::Helius => "Helius (Solana)",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Alchemy => "alchemy",
            Self::Infura => "infura",
            Self::Drpc => "drpc",
            Self::Helius => "helius",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::Alchemy, Self::Infura, Self::Drpc, Self::Helius]
    }

    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_lowercase().as_str() {
            "infura" => Self::Infura,
            "drpc" => Self::Drpc,
            "helius" | "helius (solana)" => Self::Helius,
            _ => Self::Alchemy,
        }
    }
}

/// Builds `priority: 1` HTTP + WebSocket RPC endpoint profiles for every chain
/// supported by the given provider using the user's API key.
pub fn build_provider_rpc_profiles(
    provider: RpcProviderPreset,
    api_key: &str,
) -> anyhow::Result<Vec<RpcEndpointProfile>> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("{} API key cannot be empty", provider.label());
    }

    let mut out = Vec::new();
    match provider {
        RpcProviderPreset::Alchemy => {
            let nets: &[(u64, &str, &str)] = &[
                (1, "Ethereum", "eth-mainnet"),
                (8453, "Base", "base-mainnet"),
                (42161, "Arbitrum", "arb-mainnet"),
                (56, "BNB", "bnb-mainnet"),
                (4663, "Robinhood", "robinhood-mainnet"),
                (143, "Monad", "monad-mainnet"),
                (501, "Solana", "solana-mainnet"),
                (11155111, "Sepolia", "eth-sepolia"),
                (84532, "Base Sepolia", "base-sepolia"),
                (421614, "Arbitrum Sepolia", "arb-sepolia"),
                (11155420, "Optimism Sepolia", "opt-sepolia"),
                (97, "BNB Testnet", "bnb-testnet"),
                (17000, "Holesky", "eth-holesky"),
                (560048, "Hoodi", "eth-hoodi"),
                (80002, "Polygon Amoy", "polygon-amoy"),
                (43113, "Avalanche Fuji", "avax-fuji"),
                (59141, "Linea Sepolia", "linea-sepolia"),
                (534351, "Scroll Sepolia", "scroll-sepolia"),
                (168587773, "Blast Sepolia", "blast-sepolia"),
                (999999999, "Zora Sepolia", "zora-sepolia"),
                (10143, "Monad Testnet", "monad-testnet"),
                (46630, "Robinhood Testnet", "robinhood-testnet"),
                (502, "Solana Devnet", "solana-devnet"),
            ];
            for &(chain_id, name, sub) in nets {
                out.push(RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id,
                    label: format!("{name} (Alchemy)"),
                    http_url: format!("https://{sub}.g.alchemy.com/v2/{key}"),
                    ws_url: Some(format!("wss://{sub}.g.alchemy.com/v2/{key}")),
                    priority: 1,
                    enabled: true,
                    last_latency_ms: None,
                });
            }
        }
        RpcProviderPreset::Infura => {
            let nets: &[(u64, &str, &str)] = &[
                (1, "Ethereum", "mainnet"),
                (8453, "Base", "base-mainnet"),
                (42161, "Arbitrum", "arbitrum-mainnet"),
                (56, "BNB", "bsc-mainnet"),
                (11155111, "Sepolia", "sepolia"),
                (84532, "Base Sepolia", "base-sepolia"),
                (421614, "Arbitrum Sepolia", "arbitrum-sepolia"),
                (11155420, "Optimism Sepolia", "optimism-sepolia"),
                (17000, "Holesky", "holesky"),
                (560048, "Hoodi", "hoodi"),
                (80002, "Polygon Amoy", "polygon-amoy"),
                (43113, "Avalanche Fuji", "avalanche-fuji"),
                (59141, "Linea Sepolia", "linea-sepolia"),
                (168587773, "Blast Sepolia", "blast-sepolia"),
            ];
            for &(chain_id, name, sub) in nets {
                out.push(RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id,
                    label: format!("{name} (Infura)"),
                    http_url: format!("https://{sub}.infura.io/v3/{key}"),
                    ws_url: Some(format!("wss://{sub}.infura.io/ws/v3/{key}")),
                    priority: 1,
                    enabled: true,
                    last_latency_ms: None,
                });
            }
        }
        RpcProviderPreset::Drpc => {
            let nets: &[(u64, &str, &str)] = &[
                (1, "Ethereum", "ethereum"),
                (8453, "Base", "base"),
                (42161, "Arbitrum", "arbitrum"),
                (56, "BNB", "bsc"),
                (501, "Solana", "solana"),
                (11155111, "Sepolia", "sepolia"),
                (84532, "Base Sepolia", "base-sepolia"),
                (421614, "Arbitrum Sepolia", "arbitrum-sepolia"),
                (11155420, "Optimism Sepolia", "optimism-sepolia"),
                (97, "BNB Testnet", "bsc-testnet"),
                (17000, "Holesky", "holesky"),
                (80002, "Polygon Amoy", "polygon-amoy"),
                (43113, "Avalanche Fuji", "avax-fuji"),
                (59141, "Linea Sepolia", "linea-sepolia"),
                (534351, "Scroll Sepolia", "scroll-sepolia"),
                (168587773, "Blast Sepolia", "blast-sepolia"),
                (999999999, "Zora Sepolia", "zora-sepolia"),
                (502, "Solana Devnet", "solana-devnet"),
            ];
            for &(chain_id, name, net) in nets {
                out.push(RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id,
                    label: format!("{name} (dRPC)"),
                    http_url: format!("https://lb.drpc.org/ogrpc?network={net}&dkey={key}"),
                    ws_url: Some(format!("wss://lb.drpc.org/ogws?network={net}&dkey={key}")),
                    priority: 1,
                    enabled: true,
                    last_latency_ms: None,
                });
            }
        }
        RpcProviderPreset::Helius => {
            out.push(RpcEndpointProfile {
                id: Uuid::new_v4(),
                chain_id: 501,
                label: "Solana (Helius)".to_string(),
                http_url: format!("https://mainnet.helius-rpc.com/?api-key={key}"),
                ws_url: Some(format!("wss://mainnet.helius-rpc.com/?api-key={key}")),
                priority: 1,
                enabled: true,
                last_latency_ms: None,
            });
            out.push(RpcEndpointProfile {
                id: Uuid::new_v4(),
                chain_id: 502,
                label: "Solana Devnet (Helius)".to_string(),
                http_url: format!("https://devnet.helius-rpc.com/?api-key={key}"),
                ws_url: Some(format!("wss://devnet.helius-rpc.com/?api-key={key}")),
                priority: 1,
                enabled: true,
                last_latency_ms: None,
            });
        }
    }

    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxStatusReport {
    pub tx_hash: String,
    pub chain_id: u64,
    pub status: TxStatus,
    pub block_number: Option<u64>,
    pub gas_used: Option<u64>,
    pub minted_token_ids: Vec<String>,
}

/// On-chain NFT artwork & metadata preview resolved from a confirmed mint tx receipt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NftPreview {
    pub tx_hash: String,
    pub chain_id: u64,
    pub chain_name: String,
    pub nft_contract: String,
    pub token_id: String,
    pub collection_name: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub image_url: Option<String>,
    pub image_bytes: Option<Vec<u8>>,
    pub is_svg: bool,
    pub attributes: Vec<(String, String)>,
    pub explorer_tx_url: String,
    pub explorer_nft_url: String,
}

const ERC721_TRANSFER_TOPIC_HEX: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
const ERC1155_TRANSFER_SINGLE_TOPIC_HEX: &str =
    "0xc3d58168c5ae7397731d063d5bbf3d657854427343f4c083240f7aacaa2d0f62";

/// Extract the emitting NFT contract address from a tx receipt's ERC-721 `Transfer`
/// or ERC-1155 `TransferSingle` mint log (zero `from` address).
pub fn extract_minted_nft_contract(receipt: &serde_json::Value, token_id: &str) -> Option<String> {
    let logs = receipt.get("logs").and_then(|v| v.as_array())?;
    let want_dec = token_id.trim();
    let mut first_mint_contract: Option<String> = None;

    for log in logs {
        let Some(addr) = log.get("address").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(topics) = log.get("topics").and_then(|v| v.as_array()) else {
            continue;
        };
        let Some(topic0) = topics.first().and_then(|v| v.as_str()) else {
            continue;
        };
        let is_zero = |t: &str| {
            let c = t.trim().trim_start_matches("0x");
            c.len() == 64 && c.bytes().all(|b| b == b'0')
        };

        if topic0.eq_ignore_ascii_case(ERC721_TRANSFER_TOPIC_HEX) && topics.len() == 4 {
            let from = topics[1].as_str().unwrap_or("");
            if is_zero(from) {
                if first_mint_contract.is_none() {
                    first_mint_contract = Some(addr.to_string());
                }
                if let Some(id_hex) = topics[3].as_str()
                    && let Ok(val) =
                        u128::from_str_radix(id_hex.trim().trim_start_matches("0x"), 16)
                    && val.to_string() == want_dec
                {
                    return Some(addr.to_string());
                }
            }
        } else if topic0.eq_ignore_ascii_case(ERC1155_TRANSFER_SINGLE_TOPIC_HEX)
            && topics.len() == 4
        {
            let from = topics[2].as_str().unwrap_or("");
            if is_zero(from) {
                if first_mint_contract.is_none() {
                    first_mint_contract = Some(addr.to_string());
                }
                if let Some(data) = log.get("data").and_then(|d| d.as_str()) {
                    let clean = data.trim().trim_start_matches("0x");
                    if clean.len() >= 64
                        && let Ok(val) = u128::from_str_radix(&clean[..64], 16)
                        && val.to_string() == want_dec
                    {
                        return Some(addr.to_string());
                    }
                }
            }
        }
    }

    first_mint_contract
}

fn encode_token_id_word(token_id: &str) -> anyhow::Result<String> {
    let trimmed = token_id.trim();
    if let Ok(v) = trimmed.parse::<u128>() {
        return Ok(format!("{v:064x}"));
    }
    let clean = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    if !clean.is_empty() && clean.len() <= 64 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(format!("{clean:0>64}"));
    }
    bail!("invalid token ID `{token_id}`")
}

async fn fetch_nft_metadata_json(
    http: &reqwest::Client,
    raw_uri: &str,
    token_id_u64: u64,
) -> anyhow::Result<serde_json::Value> {
    use base64::Engine as _;
    let trimmed = raw_uri.trim();
    if let Some(b64) = trimmed
        .strip_prefix("data:application/json;base64,")
        .or_else(|| trimmed.strip_prefix("data:application/json;charset=utf-8;base64,"))
    {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .context("invalid base64 metadata URI")?;
        return serde_json::from_slice(&decoded).context("invalid JSON in base64 tokenURI");
    }
    if let Some(inline) = trimmed
        .strip_prefix("data:application/json;utf8,")
        .or_else(|| trimmed.strip_prefix("data:application/json;charset=utf-8,"))
        .or_else(|| trimmed.strip_prefix("data:application/json,"))
    {
        return serde_json::from_str(inline).context("invalid inline JSON tokenURI");
    }

    let url = rarity::resolve_metadata_url(raw_uri, token_id_u64, rarity::DEFAULT_IPFS_GATEWAY);
    let resp = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("failed to fetch NFT metadata from {url}"))?
        .error_for_status()
        .with_context(|| format!("NFT metadata HTTP error from {url}"))?;
    resp.json()
        .await
        .with_context(|| format!("invalid NFT metadata JSON at {url}"))
}

/// Decode `data:image/...` URIs (base64 SVG/PNG/JPEG/WebP or raw UTF-8 SVG).
pub fn decode_data_image_uri(uri: &str) -> Option<(Vec<u8>, bool)> {
    use base64::Engine as _;
    let trimmed = uri.trim();
    if !trimmed.starts_with("data:image/") {
        return None;
    }
    let (header, body) = trimmed.split_once(',')?;
    let header_lower = header.to_ascii_lowercase();
    let is_svg = header_lower.contains("svg");
    if header_lower.ends_with(";base64") {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.trim())
            .ok()?;
        Some((bytes, is_svg))
    } else if is_svg {
        Some((body.as_bytes().to_vec(), true))
    } else {
        None
    }
}

async fn fetch_image_bytes_capped(
    http: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Option<(Vec<u8>, bool)> {
    let resp = http.get(url).send().await.ok()?.error_for_status().ok()?;
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    let is_svg = ct.contains("svg")
        || url
            .to_ascii_lowercase()
            .split('?')
            .next()
            .is_some_and(|p| p.ends_with(".svg"))
        || {
            let head = std::str::from_utf8(&bytes[..bytes.len().min(64)])
                .unwrap_or("")
                .trim_start();
            head.starts_with("<svg") || head.starts_with("<?xml")
        };
    Some((bytes.to_vec(), is_svg))
}

type GasCache = Arc<RwLock<HashMap<(u64, String), (Instant, GasQuoteReport)>>>;
type NonceCache = Arc<RwLock<HashMap<(u64, String), (Instant, u64)>>>;
type ChainsCache = Arc<RwLock<Option<(Instant, Vec<ChainConfig>)>>>;

/// A single pre-signed EIP-1559 transaction held hot in memory for zero-overhead trigger firing.
#[derive(Debug, Clone)]
pub struct PresignedTxItem {
    pub wallet: String,
    pub nonce: u64,
    pub raw_tx: String,
    pub gas_limit: u64,
    pub value_wei: u128,
}

/// Complete pre-signed snipe bundle ready to hit the wire in sub-millisecond local dispatch.
#[derive(Debug, Clone)]
pub struct PresignedSnipeBundle {
    pub target_id: Uuid,
    pub chain_id: u64,
    pub contract_address: String,
    pub calldata_hex: String,
    pub gas_quote: GasQuoteReport,
    pub mev_mode: MevMode,
    pub pool: RpcPool,
    pub items: Vec<PresignedTxItem>,
}

/// Options for universal clock-time scheduled minting (works across all NFT platforms).
#[derive(Debug, Clone)]
pub struct ScheduledMintOptions {
    /// Target mint open timestamp in UNIX milliseconds.
    pub trigger_unix_ms: i64,
    /// Lead window (ms) before trigger to warm TLS sockets and pre-sign raw EIP-1559 tx(s) in RAM.
    pub pre_sign_lead_ms: u64,
    /// Fine-tuning offset (ms) relative to `trigger_unix_ms` (e.g. `-150` to fire early, `+200` after).
    pub offset_ms: i64,
    /// Dry-run simulation mode (safe default).
    pub dry_run: bool,
    /// Optional wallet group override.
    pub wallet_group: Option<String>,
    /// Optional explicit wallet addresses override.
    pub wallet_addresses: Vec<String>,
    /// Skip pre-flight simulation when executing fallback path.
    pub skip_simulation: bool,
}

impl ScheduledMintOptions {
    pub fn dry_run_at(trigger_unix_ms: i64) -> Self {
        Self {
            trigger_unix_ms,
            pre_sign_lead_ms: 3_000,
            offset_ms: 0,
            dry_run: true,
            wallet_group: None,
            wallet_addresses: Vec::new(),
            skip_simulation: false,
        }
    }
}

/// Unified core engine powering both the Native Desktop GUI (`mastermint-app`) and CLI/MCP (`mastermint`).
#[derive(Clone)]
pub struct MasterMintEngine {
    storage: Storage,
    vault: Arc<RwLock<Option<Vault>>>,
    vault_path: PathBuf,
    events: broadcast::Sender<EngineEvent>,
    rpc_pool_cache: Arc<RwLock<HashMap<u64, (Instant, RpcPool)>>>,
    gas_cache: GasCache,
    nonce_cache: NonceCache,
    chains_cache: ChainsCache,
    opensea_siwe_cache: Arc<RwLock<HashMap<String, detection::OpenSeaSiweSession>>>,
}

impl std::fmt::Debug for MasterMintEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterMintEngine")
            .field("vault_path", &self.vault_path)
            .finish()
    }
}

impl MasterMintEngine {
    pub async fn open_default() -> anyhow::Result<Self> {
        let storage = Storage::open_default().await?;
        let vault_path = default_vault_path();
        Ok(Self::new(storage, vault_path))
    }

    pub fn new(storage: Storage, vault_path: PathBuf) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            storage,
            vault: Arc::new(RwLock::new(None)),
            vault_path,
            events,
            rpc_pool_cache: Arc::new(RwLock::new(HashMap::new())),
            gas_cache: Arc::new(RwLock::new(HashMap::new())),
            nonce_cache: Arc::new(RwLock::new(HashMap::new())),
            chains_cache: Arc::new(RwLock::new(None)),
            opensea_siwe_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    async fn invalidate_chain_caches(&self, chain_id: Option<u64>) {
        *self.chains_cache.write().await = None;
        match chain_id {
            Some(id) => {
                self.rpc_pool_cache.write().await.remove(&id);
                self.gas_cache
                    .write()
                    .await
                    .retain(|(cid, _), _| *cid != id);
            }
            None => {
                self.rpc_pool_cache.write().await.clear();
                self.gas_cache.write().await.clear();
            }
        }
    }

    async fn get_nonce_fast(
        &self,
        chain_id: u64,
        pool: &RpcPool,
        address: &str,
    ) -> anyhow::Result<u64> {
        let key = (chain_id, address.to_ascii_lowercase());
        {
            let guard = self.nonce_cache.read().await;
            if let Some((ts, cached)) = guard.get(&key)
                && ts.elapsed() < Duration::from_secs(15)
            {
                return Ok(*cached);
            }
        }
        let nonce = pool.transaction_count(address).await?;
        self.nonce_cache
            .write()
            .await
            .insert(key, (Instant::now(), nonce));
        Ok(nonce)
    }

    async fn record_nonce_sent(&self, chain_id: u64, address: &str, sent_nonce: u64) {
        let key = (chain_id, address.to_ascii_lowercase());
        self.nonce_cache
            .write()
            .await
            .insert(key, (Instant::now(), sent_nonce.saturating_add(1)));
    }

    async fn invalidate_nonce(&self, chain_id: u64, address: &str) {
        let key = (chain_id, address.to_ascii_lowercase());
        self.nonce_cache.write().await.remove(&key);
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    pub fn emit_log(&self, level: &str, message: impl Into<String>) {
        let _ = self.events.send(EngineEvent::Log {
            timestamp: Utc::now(),
            level: level.to_string(),
            message: message.into(),
        });
    }

    // ---- Vault & Multi-Wallet Management ----

    pub async fn is_vault_unlocked(&self) -> bool {
        self.vault.read().await.is_some()
    }

    pub fn vault_exists(&self) -> bool {
        self.vault_path.exists()
    }

    pub async fn unlock_or_create_vault(&self, password: &SecretString) -> anyhow::Result<usize> {
        let vault = if self.vault_path.exists() {
            Vault::load_from_path(&self.vault_path, password)?
        } else {
            let v = Vault::new();
            v.save_to_path(&self.vault_path, password)?;
            v
        };
        let count = vault.len();
        for meta in vault.list() {
            let _ = self
                .storage
                .upsert_wallet_meta(&StoredWalletMeta {
                    address: meta.address,
                    label: meta.label,
                    group_name: meta.group,
                    derivation_path: meta.derivation_path,
                    created_at: Utc::now(),
                })
                .await;
        }
        *self.vault.write().await = Some(vault);
        self.emit_log("INFO", format!("Vault unlocked ({count} wallet(s))"));
        Ok(count)
    }

    pub async fn lock_vault(&self) {
        *self.vault.write().await = None;
        self.opensea_siwe_cache.write().await.clear();
        self.emit_log("INFO", "Vault locked and keys zeroized from memory");
    }

    /// Returns true if a vault master password is saved in the OS Credential Manager.
    pub fn has_saved_vault_password() -> bool {
        matches!(wallet::load_vault_password_from_keyring(), Ok(Some(_)))
    }

    /// Saves the vault password in the OS Credential Manager (Windows Credential Manager /
    /// macOS Keychain / Linux Secret Service) for optional auto-unlock on launch.
    pub fn save_vault_password(password: &str) -> anyhow::Result<()> {
        wallet::store_vault_password_in_keyring(password).map_err(Into::into)
    }

    /// Removes any saved vault password from the OS Credential Manager.
    pub fn clear_saved_vault_password() -> anyhow::Result<()> {
        wallet::delete_vault_password_from_keyring().map_err(Into::into)
    }

    /// Attempts to unlock an existing vault using a password stored in the OS Credential Manager.
    /// Returns `Ok(Some(wallet_count))` on success, `Ok(None)` if no password is saved or no vault exists.
    pub async fn try_auto_unlock_vault_from_keyring(&self) -> anyhow::Result<Option<usize>> {
        if !self.vault_path.exists() {
            return Ok(None);
        }
        let Some(pw) = wallet::load_vault_password_from_keyring()? else {
            return Ok(None);
        };
        let count = self.unlock_or_create_vault(&pw).await?;
        Ok(Some(count))
    }

    /// Export a single wallet's `0x`-prefixed private key hex from the currently unlocked vault.
    pub async fn export_wallet_private_key(&self, address: &str) -> anyhow::Result<SecretString> {
        let guard = self.vault.read().await;
        let vault = guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vault is locked; unlock vault first"))?;
        let key_hex = vault.export_private_key_hex(address)?;
        Ok(SecretString::from(key_hex.as_str().to_string()))
    }

    /// Inject an in-memory unlocked vault (primarily for tests and ephemeral CLI sessions).
    pub async fn set_unlocked_vault(&self, vault: Vault) {
        for meta in vault.list() {
            let _ = self
                .storage
                .upsert_wallet_meta(&StoredWalletMeta {
                    address: meta.address,
                    label: meta.label,
                    group_name: meta.group,
                    derivation_path: meta.derivation_path,
                    created_at: Utc::now(),
                })
                .await;
        }
        *self.vault.write().await = Some(vault);
    }

    pub async fn create_hd_wallets(
        &self,
        mnemonic: Option<String>,
        count: u32,
        label_prefix: &str,
        group: &str,
        password: Option<&SecretString>,
    ) -> anyhow::Result<(String, Vec<VaultEntryMeta>)> {
        let phrase = match mnemonic {
            Some(m) if !m.trim().is_empty() => m,
            _ => generate_mnemonic(12)?,
        };
        let mut guard = self.vault.write().await;
        let vault = guard
            .as_mut()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        let added = vault.import_mnemonic(&phrase, 0, count, label_prefix, group)?;
        if let Some(pw) = password {
            vault.save_to_path(&self.vault_path, pw)?;
        }
        for meta in &added {
            self.storage
                .upsert_wallet_meta(&StoredWalletMeta {
                    address: meta.address.clone(),
                    label: meta.label.clone(),
                    group_name: meta.group.clone(),
                    derivation_path: meta.derivation_path.clone(),
                    created_at: Utc::now(),
                })
                .await?;
        }
        self.emit_log(
            "INFO",
            format!("Derived {} HD wallet(s) into group '{group}'", added.len()),
        );
        Ok((phrase, added))
    }

    pub async fn import_private_key(
        &self,
        hex_key: &str,
        label: &str,
        group: &str,
        password: Option<&SecretString>,
    ) -> anyhow::Result<VaultEntryMeta> {
        let mut guard = self.vault.write().await;
        let vault = guard
            .as_mut()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        let meta = vault.import_private_key_hex(hex_key, label, group)?;
        if let Some(pw) = password {
            vault.save_to_path(&self.vault_path, pw)?;
        }
        self.storage
            .upsert_wallet_meta(&StoredWalletMeta {
                address: meta.address.clone(),
                label: meta.label.clone(),
                group_name: meta.group.clone(),
                derivation_path: None,
                created_at: Utc::now(),
            })
            .await?;
        self.emit_log(
            "INFO",
            format!("Imported wallet {} ({label})", meta.address),
        );
        Ok(meta)
    }

    pub async fn import_keystore_v3(
        &self,
        keystore_json: &str,
        keystore_password: &str,
        label: &str,
        group: &str,
        vault_password: Option<&SecretString>,
    ) -> anyhow::Result<VaultEntryMeta> {
        let mut guard = self.vault.write().await;
        let vault = guard
            .as_mut()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        let meta = vault.import_keystore_json(keystore_json, keystore_password, label, group)?;
        if let Some(pw) = vault_password {
            vault.save_to_path(&self.vault_path, pw)?;
        }
        self.storage
            .upsert_wallet_meta(&StoredWalletMeta {
                address: meta.address.clone(),
                label: meta.label.clone(),
                group_name: meta.group.clone(),
                derivation_path: None,
                created_at: Utc::now(),
            })
            .await?;
        Ok(meta)
    }

    pub async fn list_wallets(&self) -> anyhow::Result<Vec<StoredWalletMeta>> {
        Ok(self.storage.list_wallets().await?)
    }

    /// Delete a wallet from the encrypted vault (if unlocked & password provided or auto-saved)
    /// and remove its metadata from SQLite + in-memory SIWE session cache.
    pub async fn delete_wallet(
        &self,
        address: &str,
        password: Option<&SecretString>,
    ) -> anyhow::Result<bool> {
        let addr_norm = address.trim().to_ascii_lowercase();
        let mut removed_from_vault = false;
        {
            let mut guard = self.vault.write().await;
            if let Some(vault) = guard.as_mut()
                && vault.remove_wallet(&addr_norm).is_some()
            {
                removed_from_vault = true;
                if let Some(pw) = password {
                    vault.save_to_path(&self.vault_path, pw)?;
                } else if let Ok(Some(saved_pw)) = wallet::load_vault_password_from_keyring() {
                    vault.save_to_path(&self.vault_path, &saved_pw)?;
                }
            }
        }
        self.opensea_siwe_cache.write().await.remove(&addr_norm);
        let removed_from_db = self.storage.delete_wallet_meta(&addr_norm).await?;
        let removed = removed_from_vault || removed_from_db;
        if removed {
            self.emit_log("INFO", format!("Deleted wallet {addr_norm}"));
        }
        Ok(removed)
    }

    /// Request an instant free-tier OpenSea API key (`POST /api/v2/auth/keys`, valid 7 days)
    /// and save it directly into app settings.
    pub async fn request_free_opensea_api_key(&self) -> anyhow::Result<String> {
        let api_key = detection::request_opensea_free_api_key().await?;
        let mut settings = self.load_settings().await.unwrap_or_default();
        settings.opensea_api_key = Some(api_key.clone());
        self.save_settings(&settings).await?;
        self.emit_log(
            "INFO",
            "Generated and saved free-tier OpenSea API key (valid 7 days)",
        );
        Ok(api_key)
    }

    /// Authenticate a vault wallet with OpenSea via headless SIWE (`POST /auth/siwe/nonce`
    /// -> local EIP-191 sign -> `POST /auth/siwe/verify`), caching the session in RAM only.
    async fn ensure_opensea_siwe_session(
        &self,
        wallet_address: &str,
    ) -> anyhow::Result<detection::OpenSeaSiweSession> {
        let addr_norm = wallet_address.trim().to_ascii_lowercase();
        let now_secs = Utc::now().timestamp().max(0) as u64;
        if let Some(cached) = self
            .opensea_siwe_cache
            .read()
            .await
            .get(&addr_norm)
            .cloned()
            && now_secs.saturating_sub(cached.obtained_at_secs) < 3_600
        {
            return Ok(cached);
        }
        let signer = self.get_signer(&addr_norm, 1).await?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        let nonce = detection::fetch_opensea_siwe_nonce(&client).await?;
        let issued_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let msg = detection::build_opensea_siwe_message(&addr_norm, &nonce, &issued_at);
        let sig = signer.sign_message(&msg)?;
        let session =
            detection::verify_opensea_siwe_signature(&client, &addr_norm, &nonce, &issued_at, &sig)
                .await?;
        self.opensea_siwe_cache
            .write()
            .await
            .insert(addr_norm, session.clone());
        Ok(session)
    }

    /// Check all vault wallets for an analyzed OpenSea drop using all 3 methods:
    /// 1) Auto-SIWE (`GET /api/v2/drops/{slug}/eligibility`) — works for upcoming Team/GTD/FCFS/Public
    /// 2) On-chain SeaDrop `AllowListUpdated` -> `allowListURI` (IPFS/HTTPS)
    /// 3) Read-only `POST /api/v2/drops/{slug}/mint` stage probe
    pub async fn check_opensea_drop_wallets(
        &self,
        slug_or_url: &str,
        chain_id: u64,
        nft_contract: Option<&str>,
        seadrop_contract: Option<&str>,
    ) -> anyhow::Result<OpenSeaDropWalletsReport> {
        let slug = match detection::classify_url(slug_or_url) {
            UrlKind::OpenSeaCollection { slug } | UrlKind::OpenSeaDrop { slug, .. } => slug,
            _ => slug_or_url.trim().to_string(),
        };
        if slug.is_empty() {
            bail!("OpenSea collection slug or URL is empty");
        }
        let wallets = self.list_wallets().await?;
        if wallets.is_empty() {
            bail!("no wallets in vault — unlock/create or import wallets first");
        }
        let settings = self.load_settings().await.unwrap_or_default();
        let api_key = settings
            .opensea_api_key
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("OPENSEA_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let env_wallet_token = std::env::var("OPENSEA_WALLET_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty());

        // Method 2: optional SeaDrop AllowListUpdated -> IPFS auto-fetch (once for all wallets).
        let mut ipfs_allowlist: Option<(String, std::collections::HashSet<String>)> = None;
        if let Some(nft_addr) = nft_contract.filter(|a| a.starts_with("0x") && a.len() == 42)
            && let Ok(pool) = self.rpc_pool(chain_id).await
        {
            let sd_addr = seadrop_contract.unwrap_or("0x00005ea00ac477b1030ce78506496e8c2de24bf5");
            if let Ok(Some((_, uri, addrs))) =
                detection::fetch_seadrop_allowlist_uri_addresses(&pool, sd_addr, nft_addr).await
            {
                ipfs_allowlist = Some((uri, addrs.into_iter().collect()));
            }
        }

        let vault_unlocked = self.is_vault_unlocked().await;
        let mut entries = Vec::with_capacity(wallets.len());
        let mut method_notes = Vec::new();
        if let Some((ref uri, ref set)) = ipfs_allowlist {
            method_notes.push(format!("IPFS AllowList ({} addrs from {uri})", set.len()));
        }

        for w in wallets {
            let mut matched: Option<bool> = None;
            let mut source = "none".to_string();
            let mut summary = String::new();
            let mut stages = Vec::new();

            // Method 1 (preferred): OpenSea SIWE -> /eligibility (all phases incl. upcoming Team/GTD/FCFS)
            if let Some(key) = api_key.as_deref() {
                let (bearer, cookie) = if let Some(tok) = env_wallet_token.as_deref() {
                    (Some(tok.to_string()), None)
                } else if vault_unlocked {
                    match self.ensure_opensea_siwe_session(&w.address).await {
                        Ok(sess) => (sess.bearer_token, sess.cookie_header),
                        Err(err) => {
                            if !method_notes.iter().any(|n| n.starts_with("SIWE note:")) {
                                method_notes.push(format!("SIWE note: {err}"));
                            }
                            (None, None)
                        }
                    }
                } else {
                    (None, None)
                };

                match detection::fetch_opensea_drop_eligibility_with_session(
                    &slug,
                    &w.address,
                    key,
                    bearer.as_deref(),
                    cookie.as_deref(),
                )
                .await
                {
                    Ok(os_elig) => {
                        matched = Some(os_elig.eligible);
                        source = os_elig.source;
                        summary = os_elig.note;
                        stages = os_elig.stages;
                    }
                    Err(err) => {
                        summary = err.to_string();
                    }
                }
            }

            // Method 2 fallback: SeaDrop AllowListUpdated -> IPFS list
            if matched.is_none()
                && let Some((ref uri, ref set)) = ipfs_allowlist
            {
                let in_list = set.contains(&w.address.to_ascii_lowercase());
                matched = Some(in_list);
                source = "seadrop-ipfs-allowlist".to_string();
                summary = if in_list {
                    format!("Matched on-chain IPFS allowlist ({uri})")
                } else {
                    format!("Not found in on-chain IPFS allowlist ({uri})")
                };
            }

            if summary.is_empty() {
                summary = if api_key.is_none() {
                    "Add OpenSea API Key in RPC & Safety (or click Get Free Key)".to_string()
                } else if !vault_unlocked {
                    "Unlock Vault for automatic SIWE check of upcoming stages".to_string()
                } else {
                    "No off-chain or IPFS allowlist data available".to_string()
                };
            }

            entries.push(OpenSeaWalletCheckEntry {
                address: w.address,
                label: w.label,
                group: w.group_name,
                eligible: matched,
                source,
                summary,
                stages,
            });
        }

        let eligible_count = entries.iter().filter(|e| e.eligible == Some(true)).count();
        Ok(OpenSeaDropWalletsReport {
            slug,
            eligible_count,
            total_wallets: entries.len(),
            notes: method_notes,
            entries,
        })
    }

    pub async fn wallet_balances(&self, chain_id: u64) -> anyhow::Result<Vec<WalletBalanceReport>> {
        let wallets = self.storage.list_wallets().await?;
        if wallets.is_empty() {
            return Ok(Vec::new());
        }
        let pool = self.rpc_pool(chain_id).await?;
        let is_evm = self
            .resolve_chain_by_id(chain_id)
            .await
            .map(|c| c.family == ChainFamily::Evm)
            .unwrap_or(true);

        // Fast path: batch all wallet balances in a single Multicall3 `getEthBalance` eth_call.
        if is_evm
            && wallets.len() > 1
            && let Some(balances) = try_multicall3_eth_balances(&pool, &wallets).await
        {
            let reports = wallets
                .into_iter()
                .zip(balances)
                .map(|(w, bal)| WalletBalanceReport {
                    address: w.address,
                    label: w.label,
                    group: w.group_name,
                    chain_id,
                    balance_wei: bal.to_string(),
                    balance_eth: format_eth(bal),
                })
                .collect();
            return Ok(reports);
        }

        // Fallback: fetch concurrently instead of sequentially.
        let mut set = tokio::task::JoinSet::new();
        for (idx, w) in wallets.into_iter().enumerate() {
            let p = pool.clone();
            set.spawn(async move {
                let bal = p.get_balance(&w.address).await.unwrap_or(0);
                (idx, w, bal)
            });
        }
        let mut items = Vec::with_capacity(set.len());
        while let Some(res) = set.join_next().await {
            if let Ok(item) = res {
                items.push(item);
            }
        }
        items.sort_by_key(|(idx, _, _)| *idx);
        let reports = items
            .into_iter()
            .map(|(_, w, bal)| WalletBalanceReport {
                address: w.address,
                label: w.label,
                group: w.group_name,
                chain_id,
                balance_wei: bal.to_string(),
                balance_eth: format_eth(bal),
            })
            .collect();
        Ok(reports)
    }

    /// Disperse ETH from `from_address` to multiple `recipients` (or dry-run plan).
    pub async fn disperse_eth(
        &self,
        chain_id: u64,
        from_address: &str,
        recipients: &[String],
        amount_each_wei: u128,
        dry_run: bool,
    ) -> anyhow::Result<Vec<String>> {
        if recipients.is_empty() {
            bail!("disperse requires at least one recipient");
        }
        let settings = self.storage.load_settings().await?;
        let total_wei = amount_each_wei.saturating_mul(recipients.len() as u128);
        let max_total = parse_wei(&settings.safety.max_total_spend_wei)?;
        if total_wei > max_total {
            bail!(
                "Safety cap exceeded: disperse total ({} ETH) > max_total_spend_wei ({} ETH)",
                format_eth(total_wei),
                format_eth(max_total)
            );
        }
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Safety policy blocks live disperse: enable allow_live_execution in safety settings first"
            );
        }
        let pool = self.rpc_pool(chain_id).await?;
        let quote = self.quote_gas(chain_id, &GasStrategy::Standard).await?;
        if quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }
        let signer = self.get_signer(from_address, chain_id).await?;
        let mut nonce = pool.transaction_count(signer.address()).await?;

        let mut tx_hashes = Vec::with_capacity(recipients.len());
        for recipient in recipients {
            if dry_run {
                tx_hashes.push(format!(
                    "DRY_RUN: {} -> {} ({} ETH, nonce={nonce})",
                    signer.address(),
                    recipient,
                    format_eth(amount_each_wei)
                ));
            } else {
                let signed = signer.sign_eip1559(
                    nonce,
                    quote.max_priority_fee_per_gas_wei,
                    quote.max_fee_per_gas_wei,
                    21_000,
                    Some(recipient),
                    amount_each_wei,
                    &[],
                    &[],
                )?;
                let hash = pool.broadcast_raw_tx_hedged(&signed.raw_tx).await?;
                tx_hashes.push(hash);
            }
            nonce += 1;
        }
        Ok(tx_hashes)
    }

    /// Sweep ETH from all wallets in `source_group` into `destination` leaving exact gas reserve.
    pub async fn sweep_eth(
        &self,
        chain_id: u64,
        source_group: &str,
        destination: &str,
        dry_run: bool,
    ) -> anyhow::Result<Vec<String>> {
        let settings = self.storage.load_settings().await?;
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Safety policy blocks live sweep: enable allow_live_execution in safety settings first"
            );
        }
        let pool = self.rpc_pool(chain_id).await?;
        let quote = self.quote_gas(chain_id, &GasStrategy::Standard).await?;
        if quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }
        let signers = self.get_group_signers(source_group, chain_id).await?;
        let mut results = Vec::new();
        for signer in signers {
            if signer.address().eq_ignore_ascii_case(destination) {
                continue;
            }
            let bal = pool.get_balance(signer.address()).await.unwrap_or(0);
            let Some(sweep_val) = compute_sweep_amount(bal, quote.max_fee_per_gas_wei) else {
                continue;
            };
            if dry_run {
                results.push(format!(
                    "DRY_RUN: sweep {} ETH from {} -> {destination}",
                    format_eth(sweep_val),
                    signer.address()
                ));
            } else {
                let nonce = pool.transaction_count(signer.address()).await?;
                let signed = signer.sign_eip1559(
                    nonce,
                    quote.max_priority_fee_per_gas_wei,
                    quote.max_fee_per_gas_wei,
                    21_000,
                    Some(destination),
                    sweep_val,
                    &[],
                    &[],
                )?;
                let hash = pool.broadcast_raw_tx_hedged(&signed.raw_tx).await?;
                results.push(hash);
            }
        }
        Ok(results)
    }

    // ---- RPC Pool & Gas Oracle ----

    // ---- Blockchain Registry (Custom Add / Edit / Delete) ----

    pub async fn list_chains(&self) -> anyhow::Result<Vec<ChainConfig>> {
        let chains = self.storage.list_chains().await?;
        if chains.is_empty() {
            Ok(ChainRegistry::builtin_chains())
        } else {
            Ok(chains)
        }
    }

    pub async fn upsert_chain(&self, chain: ChainConfig) -> anyhow::Result<()> {
        if chain.slug.trim().is_empty() {
            bail!("chain slug cannot be empty");
        }
        if chain.name.trim().is_empty() {
            bail!("chain name cannot be empty");
        }
        if chain.default_rpc_url.trim().is_empty() {
            bail!("default RPC URL cannot be empty");
        }
        self.storage.upsert_chain(&chain).await?;
        // Ensure an RPC endpoint entry exists for this chain if none is configured yet
        let existing_rpcs = self.storage.list_rpcs(Some(chain.chain_id)).await?;
        if existing_rpcs.is_empty() {
            let _ = self
                .storage
                .upsert_rpc(&RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id: chain.chain_id,
                    label: format!("{} (Default)", chain.name),
                    http_url: chain.default_rpc_url.clone(),
                    ws_url: chain.default_ws_url.clone(),
                    priority: 10,
                    enabled: true,
                    last_latency_ms: None,
                })
                .await;
        }
        self.invalidate_chain_caches(Some(chain.chain_id)).await;
        self.emit_log(
            "INFO",
            format!(
                "Saved chain '{}' ({}, id={}, family={})",
                chain.slug, chain.name, chain.chain_id, chain.family
            ),
        );
        Ok(())
    }

    pub async fn delete_chain(&self, slug: &str) -> anyhow::Result<bool> {
        let deleted = self.storage.delete_chain(slug).await?;
        if deleted {
            self.invalidate_chain_caches(None).await;
            self.emit_log("INFO", format!("Deleted chain '{slug}'"));
        }
        Ok(deleted)
    }

    pub async fn reset_chains(&self) -> anyhow::Result<Vec<ChainConfig>> {
        self.storage.reset_default_chains().await?;
        self.invalidate_chain_caches(None).await;
        self.emit_log("INFO", "Reset blockchain registry to defaults");
        self.list_chains().await
    }

    pub async fn resolve_chain_by_id(&self, chain_id: u64) -> Option<ChainConfig> {
        {
            let guard = self.chains_cache.read().await;
            if let Some((ts, ref cached)) = *guard
                && ts.elapsed() < Duration::from_secs(60)
                && let Some(found) = cached.iter().find(|c| c.chain_id == chain_id)
            {
                return Some(found.clone());
            }
        }
        if let Ok(chains) = self.storage.list_chains().await {
            let found = chains.iter().find(|c| c.chain_id == chain_id).cloned();
            *self.chains_cache.write().await = Some((Instant::now(), chains));
            if found.is_some() {
                return found;
            }
        }
        ChainRegistry::by_id(chain_id)
    }

    pub async fn rpc_pool(&self, chain_id: u64) -> anyhow::Result<RpcPool> {
        // Keep TCP/TLS connections hot by caching each chain's RpcPool for 30s
        // (explicitly invalidated on any chain/RPC edit).
        {
            let guard = self.rpc_pool_cache.read().await;
            if let Some((ts, pool)) = guard.get(&chain_id)
                && ts.elapsed() < Duration::from_secs(30)
            {
                return Ok(pool.clone());
            }
        }
        let saved = self.storage.list_rpcs(Some(chain_id)).await?;
        let enabled: Vec<RpcEndpointConfig> = saved
            .into_iter()
            .filter(|r| r.enabled)
            .map(|r| RpcEndpointConfig {
                label: r.label,
                http_url: r.http_url,
                ws_url: r.ws_url,
                priority: r.priority,
            })
            .collect();
        let pool = if !enabled.is_empty() {
            RpcPool::from_configs(enabled)?
        } else if let Some(chain) = self.resolve_chain_by_id(chain_id).await {
            RpcPool::single(chain.default_rpc_url, chain.default_ws_url)?
        } else {
            bail!("no RPC endpoints configured for chain_id {chain_id}")
        };
        self.rpc_pool_cache
            .write()
            .await
            .insert(chain_id, (Instant::now(), pool.clone()));
        Ok(pool)
    }

    pub async fn benchmark_rpcs(&self, chain_id: u64) -> anyhow::Result<Vec<EndpointHealth>> {
        let pool = self.rpc_pool(chain_id).await?;
        let results = pool.benchmark_all().await;
        // Persist measured latencies back to SQLite
        let saved = self.storage.list_rpcs(Some(chain_id)).await?;
        for mut profile in saved {
            if let Some(h) = results.iter().find(|r| r.http_url == profile.http_url) {
                profile.last_latency_ms = h.latency_ms;
                let _ = self.storage.upsert_rpc(&profile).await;
            }
        }
        Ok(results)
    }

    pub async fn add_rpc(&self, profile: RpcEndpointProfile) -> anyhow::Result<()> {
        let cid = profile.chain_id;
        self.storage.upsert_rpc(&profile).await?;
        self.invalidate_chain_caches(Some(cid)).await;
        Ok(())
    }

    pub async fn delete_rpc(&self, id: Uuid) -> anyhow::Result<bool> {
        let deleted = self.storage.delete_rpc(id).await?;
        if deleted {
            self.invalidate_chain_caches(None).await;
        }
        Ok(deleted)
    }

    /// Configures `priority: 1` HTTP + WebSocket RPC endpoints across all supported
    /// chains for the chosen provider (Alchemy, Infura, dRPC, or Helius).
    /// Re-applying updates existing entries matching the same `(chain_id, label)`.
    pub async fn apply_rpc_provider_preset(
        &self,
        provider: RpcProviderPreset,
        api_key: &str,
    ) -> anyhow::Result<usize> {
        let profiles = build_provider_rpc_profiles(provider, api_key)?;
        let existing = self.storage.list_rpcs(None).await?;
        let mut count = 0usize;
        for mut profile in profiles {
            if let Some(prev) = existing
                .iter()
                .find(|r| r.chain_id == profile.chain_id && r.label == profile.label)
            {
                profile.id = prev.id;
            }
            self.storage.upsert_rpc(&profile).await?;
            count += 1;
        }
        // Persist this provider's API key separately in AppSettings so switching
        // providers in the UI never leaks or overwrites another provider's key.
        let mut settings = self.storage.load_settings().await?;
        settings
            .rpc_provider_keys
            .insert(provider.slug().to_string(), api_key.trim().to_string());
        self.storage.save_settings(&settings).await?;
        self.invalidate_chain_caches(None).await;
        self.emit_log(
            "INFO",
            format!(
                "Configured {count} {} multi-chain RPC endpoint(s) at priority 1",
                provider.label()
            ),
        );
        Ok(count)
    }

    /// Removes the saved API key and all preset RPC rows created for `provider`.
    pub async fn remove_rpc_provider_preset(
        &self,
        provider: RpcProviderPreset,
    ) -> anyhow::Result<usize> {
        let mut settings = self.storage.load_settings().await?;
        settings.rpc_provider_keys.remove(provider.slug());
        self.storage.save_settings(&settings).await?;

        let suffix = match provider {
            RpcProviderPreset::Alchemy => "(Alchemy)",
            RpcProviderPreset::Infura => "(Infura)",
            RpcProviderPreset::Drpc => "(dRPC)",
            RpcProviderPreset::Helius => "(Helius)",
        };
        let existing = self.storage.list_rpcs(None).await?;
        let mut removed = 0usize;
        for r in existing {
            if r.label.ends_with(suffix) && self.storage.delete_rpc(r.id).await? {
                removed += 1;
            }
        }
        self.invalidate_chain_caches(None).await;
        self.emit_log(
            "INFO",
            format!(
                "Removed {} saved key and {removed} RPC endpoint(s)",
                provider.label()
            ),
        );
        Ok(removed)
    }

    /// Saves a provider RPC API key into the OS Credential Manager (`io.mastermint.rpc`).
    pub fn store_rpc_key_in_os_keyring(
        provider: RpcProviderPreset,
        api_key: &str,
    ) -> anyhow::Result<()> {
        wallet::store_rpc_key_in_keyring(provider.slug(), api_key).map_err(Into::into)
    }

    /// Loads all saved RPC provider keys from the OS Credential Manager (`io.mastermint.rpc`).
    pub fn load_rpc_keys_from_os_keyring() -> std::collections::BTreeMap<String, String> {
        use secrecy::ExposeSecret;
        let mut out = std::collections::BTreeMap::new();
        for &p in RpcProviderPreset::all() {
            if let Ok(Some(sec)) = wallet::load_rpc_key_from_keyring(p.slug()) {
                let val = sec.expose_secret().trim().to_string();
                if !val.is_empty() {
                    out.insert(p.slug().to_string(), val);
                }
            }
        }
        out
    }

    /// Deletes a provider RPC API key from the OS Credential Manager (`io.mastermint.rpc`).
    pub fn delete_rpc_key_from_os_keyring(provider: RpcProviderPreset) -> anyhow::Result<()> {
        wallet::delete_rpc_key_from_keyring(provider.slug()).map_err(Into::into)
    }

    pub async fn quote_gas(
        &self,
        chain_id: u64,
        strategy: &GasStrategy,
    ) -> anyhow::Result<GasQuoteReport> {
        if let Some(chain) = self.resolve_chain_by_id(chain_id).await {
            match chain.family {
                ChainFamily::Solana => {
                    return Ok(GasQuoteReport {
                        chain_id,
                        strategy: strategy.clone(),
                        base_fee_wei: 5_000,
                        max_fee_per_gas_wei: 10_000,
                        max_priority_fee_per_gas_wei: 5_000,
                        max_fee_gwei: 0.00001,
                        priority_fee_gwei: 0.000005,
                    });
                }
                ChainFamily::BitcoinOrdinals => {
                    return Ok(GasQuoteReport {
                        chain_id,
                        strategy: strategy.clone(),
                        base_fee_wei: 10,
                        max_fee_per_gas_wei: 15,
                        max_priority_fee_per_gas_wei: 5,
                        max_fee_gwei: 15.0,
                        priority_fee_gwei: 5.0,
                    });
                }
                ChainFamily::Evm => {}
            }
        }

        if let GasStrategy::Custom {
            max_fee_gwei,
            priority_fee_gwei,
        } = strategy
        {
            let max_fee = (*max_fee_gwei as u128) * 1_000_000_000;
            let prio = (*priority_fee_gwei as u128) * 1_000_000_000;
            return Ok(GasQuoteReport {
                chain_id,
                strategy: strategy.clone(),
                base_fee_wei: max_fee.saturating_sub(prio),
                max_fee_per_gas_wei: max_fee,
                max_priority_fee_per_gas_wei: prio,
                max_fee_gwei: *max_fee_gwei as f64,
                priority_fee_gwei: *priority_fee_gwei as f64,
            });
        }

        let cache_key = (chain_id, format!("{strategy:?}"));
        {
            let guard = self.gas_cache.read().await;
            if let Some((ts, cached)) = guard.get(&cache_key)
                && ts.elapsed() < Duration::from_secs(2)
            {
                return Ok(cached.clone());
            }
        }

        let pool = self.rpc_pool(chain_id).await?;
        let mode = match strategy {
            GasStrategy::Safe => GasMode::Conservative,
            GasStrategy::Standard => GasMode::Auto,
            GasStrategy::Fast | GasStrategy::Aggressive => GasMode::Aggressive,
            GasStrategy::Custom { .. } => GasMode::Auto,
        };
        let mut oracle = RollingGasOracle::new(pool, mode);
        // Single eth_feeHistory call (eliminates prior duplicate RPC round-trip).
        let _ = oracle.update_fee_history().await;
        let price = oracle
            .current_gas_price()
            .await
            .unwrap_or(gas_oracle::GasPrice {
                base_fee: 1_000_000_000,
                predicted_base_fee: 1_000_000_000,
                max_fee_per_gas: 2_000_000_000,
                max_priority_fee_per_gas: 1_500_000_000,
            });
        let report = GasQuoteReport {
            chain_id,
            strategy: strategy.clone(),
            base_fee_wei: price.base_fee,
            max_fee_per_gas_wei: price.max_fee_per_gas,
            max_priority_fee_per_gas_wei: price.max_priority_fee_per_gas,
            max_fee_gwei: price.max_fee_per_gas as f64 / 1e9,
            priority_fee_gwei: price.max_priority_fee_per_gas as f64 / 1e9,
        };
        self.gas_cache
            .write()
            .await
            .insert(cache_key, (Instant::now(), report.clone()));
        Ok(report)
    }

    // ---- Detection & Contract Inspection ----

    pub async fn detect(&self, input: &str, chain_id: u64) -> anyhow::Result<DetectionReport> {
        let effective_chain_id = infer_chain_id_from_url(input).unwrap_or(chain_id);
        let pool = self.rpc_pool(effective_chain_id).await?;
        let settings = self.load_settings().await.unwrap_or_default();

        let opensea_key = settings
            .opensea_api_key
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("OPENSEA_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let etherscan_key = settings
            .etherscan_api_key
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("ETHERSCAN_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let reservoir_key = settings
            .reservoir_api_key
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("RESERVOIR_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });

        let opensea_key_for_stages = opensea_key.clone();
        let opensea_resolver = OpenSeaHtmlContractResolver::new("https://opensea.io")?
            .with_api_base_url("https://api.opensea.io")?
            .with_api_key(opensea_key);
        let reservoir_url = reservoir_base_url_for_chain(effective_chain_id)
            .unwrap_or("https://api.reservoir.tools");
        let reservoir_resolver =
            ReservoirContractResolver::new(reservoir_url)?.with_api_key(reservoir_key);

        let contract_resolver = HybridContractResolver::new(
            DirectContractResolver,
            HybridContractResolver::new(
                opensea_resolver,
                HybridContractResolver::new(
                    reservoir_resolver,
                    CustomSiteContractResolver::default(),
                ),
            ),
        );

        let etherscan = etherscan_key
            .and_then(|key| EtherscanAbiResolver::new(key, "https://api.etherscan.io/v2/api").ok());
        let blockscout = blockscout_base_url_for_chain(effective_chain_id)
            .and_then(|url| BlockscoutAbiResolver::new(url).ok());
        let abi_resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new("https://sourcify.dev/server")?,
            etherscan,
            blockscout,
        )
        .with_bytecode_fallback(ChainReadBackend::Pool(pool.clone()));

        let service = DetectionService::new_with_chain(contract_resolver, abi_resolver, pool);
        let mut result = service
            .analyze(DetectionRequest {
                url: input.to_string(),
                chain_id: effective_chain_id,
            })
            .await?;

        // Enrich OpenSea collections with named off-chain drop stages (`Team`, `GTD`, `FCFS`, `Public`)
        // from OpenSea API v2 `/api/v2/drops/{slug}` (on-chain SeaDrop only exposes 1 public + 1 signer slot).
        if let UrlKind::OpenSeaCollection { ref slug } = result.url_kind {
            let seadrop_addr = result
                .mint_target
                .as_ref()
                .map(|t| t.contract.as_str())
                .or(result.selected_contract.as_deref());
            if let Some(ref key) = opensea_key_for_stages {
                match detection::fetch_opensea_drop_stages(slug, Some(key), seadrop_addr).await {
                    Ok(named_stages) if !named_stages.is_empty() => {
                        result.stages = named_stages;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        result.warnings.push(
                            "OpenSea off-chain stages lookup failed; showing on-chain SeaDrop stages only."
                                .to_string(),
                        );
                    }
                }
            } else if result.stages.iter().any(|s| s.requires_signature) {
                result.warnings.push(
                    "Named off-chain allowlist stages (e.g. Team / GTD) live on OpenSea's server — add an OpenSea API Key in RPC & Safety to load all phase names, limits, and schedules."
                        .to_string(),
                );
            }
        }
        self.emit_log(
            "INFO",
            format!(
                "Analyzed '{input}' on chain {effective_chain_id}: {} candidate(s), target={}",
                result.contracts_found.len(),
                result
                    .mint_target
                    .as_ref()
                    .map(|t| format!("{}::{}", t.platform, t.function_name))
                    .unwrap_or_else(|| "none".to_string())
            ),
        );
        Ok(result)
    }

    pub fn classify(&self, input: &str) -> UrlKind {
        classify_url(input)
    }

    pub async fn read_contract(
        &self,
        chain_id: u64,
        contract: &str,
        function_sig: &str,
        args: &[CallArg],
    ) -> anyhow::Result<String> {
        let pool = self.rpc_pool(chain_id).await?;
        let calldata = encode_dynamic_calldata(function_sig, args, None)?;
        let calldata_hex = format!("0x{}", hex::encode(calldata));
        pool.eth_call(contract, &calldata_hex).await
    }

    // ---- Target CRUD & Lifecycle ----

    pub async fn create_target(
        &self,
        label: impl Into<String>,
        source_url: Option<String>,
        config: MintConfig,
    ) -> anyhow::Result<MintTarget> {
        let mut target = MintTarget::new(label, config)?;
        target.source_url = source_url;
        self.storage.create_target(&target).await?;
        self.emit_log(
            "INFO",
            format!("Created target '{}' ({})", target.label, target.id),
        );
        Ok(target)
    }

    pub async fn list_targets(&self) -> anyhow::Result<Vec<MintTarget>> {
        Ok(self.storage.list_targets().await?)
    }

    pub async fn get_target(&self, id: Uuid) -> anyhow::Result<MintTarget> {
        self.storage
            .get_target(id)
            .await?
            .ok_or_else(|| anyhow!("target not found: {id}"))
    }

    pub async fn update_target(&self, target: &MintTarget) -> anyhow::Result<()> {
        self.storage.update_target(target).await?;
        let _ = self.events.send(EngineEvent::TargetUpdated {
            target_id: target.id,
            status: target.status,
        });
        Ok(())
    }

    pub async fn delete_target(&self, id: Uuid) -> anyhow::Result<bool> {
        Ok(self.storage.delete_target(id).await?)
    }

    pub async fn arm_target(&self, id: Uuid) -> anyhow::Result<MintTarget> {
        let mut target = self.get_target(id).await?;
        target.transition_to(TargetStatus::Armed)?;
        self.storage.update_target(&target).await?;
        let _ = self.events.send(EngineEvent::TargetUpdated {
            target_id: id,
            status: TargetStatus::Armed,
        });
        self.emit_log("INFO", format!("Armed target '{}' ({id})", target.label));
        Ok(target)
    }

    pub async fn disarm_target(&self, id: Uuid) -> anyhow::Result<MintTarget> {
        let mut target = self.get_target(id).await?;
        target.transition_to(TargetStatus::Draft)?;
        self.storage.update_target(&target).await?;
        let _ = self.events.send(EngineEvent::TargetUpdated {
            target_id: id,
            status: TargetStatus::Draft,
        });
        self.emit_log("INFO", format!("Disarmed target '{}' ({id})", target.label));
        Ok(target)
    }

    // ---- Pre-Flight Simulation ----

    pub async fn simulate_target(
        &self,
        target_id: Uuid,
        from_wallet: Option<&str>,
    ) -> anyhow::Result<SimulationOutcome> {
        let target = self.get_target(target_id).await?;
        let pool = self.rpc_pool(target.config.chain_id).await?;
        let settings = self.storage.load_settings().await?;

        let calldata = encode_dynamic_calldata(
            &target.config.function_signature,
            &target.config.args,
            target.config.raw_calldata.as_deref(),
        )?;
        let calldata_hex = format!("0x{}", hex::encode(calldata));
        let value_wei = parse_wei(&target.config.value_wei)?;

        let sender = match from_wallet {
            Some(addr) => addr.to_string(),
            None => self
                .resolve_target_wallet_addresses(&target.config, None, &[])
                .await?
                .into_iter()
                .next()
                .unwrap_or_else(|| "0x0000000000000000000000000000000000000001".to_string()),
        };

        let req = SimulationRequest {
            chain_id: target.config.chain_id,
            from: sender.clone(),
            to: target.config.contract_address.clone(),
            value_wei,
            calldata_hex,
            gas_limit: target.config.gas_limit_override,
            gas_buffer_pct: settings.default_gas_buffer_pct,
        };

        let outcome = Simulator::simulate_via_rpc(&pool, &req).await;
        let _ = self.events.send(EngineEvent::SimulationFinished {
            target_id: Some(target_id),
            wallet: sender,
            outcome: outcome.clone(),
        });
        Ok(outcome)
    }

    // ---- Guarded Multi-Wallet Mint Execution ----

    pub async fn execute_mint(
        &self,
        req: MintExecutionRequest,
    ) -> anyhow::Result<MintExecutionReport> {
        let exec_start = Instant::now();
        let (target_res, settings_res) =
            tokio::join!(self.get_target(req.target_id), self.storage.load_settings());
        let target = target_res?;
        let settings = settings_res?;
        let effective_safety = merge_safety(&settings.safety, &target.config.safety)?;

        let value_wei = parse_wei(&target.config.value_wei)?;
        let max_price_wei = parse_wei(&effective_safety.max_price_wei)?;
        if value_wei > max_price_wei {
            bail!(
                "Safety cap exceeded: mint price ({} ETH) > max_price_wei ({} ETH)",
                format_eth(value_wei),
                format_eth(max_price_wei)
            );
        }

        let calldata = encode_dynamic_calldata(
            &target.config.function_signature,
            &target.config.args,
            target.config.raw_calldata.as_deref(),
        )?;
        let calldata_hex = format!("0x{}", hex::encode(&calldata));

        // Fetch gas quote, wallets, and hot RPC pool concurrently in a single parallel phase.
        let (gas_res, wallets_res, pool_res) = tokio::join!(
            self.quote_gas(target.config.chain_id, &target.config.gas_strategy),
            self.resolve_target_wallet_addresses(
                &target.config,
                req.wallet_group.as_deref(),
                &req.wallet_addresses,
            ),
            self.rpc_pool(target.config.chain_id),
        );
        let gas_quote = gas_res?;
        let wallets = wallets_res?;
        let pool = pool_res?;

        let max_allowed_gwei = req
            .max_gas_gwei_override
            .map(|o| o.min(effective_safety.max_fee_gwei))
            .unwrap_or(effective_safety.max_fee_gwei);
        if gas_quote.max_fee_gwei > max_allowed_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                gas_quote.max_fee_gwei,
                max_allowed_gwei
            );
        }
        if wallets.is_empty() {
            bail!("no wallets selected for mint execution (unlock vault or specify wallet group)");
        }

        let total_value_wei = value_wei.saturating_mul(wallets.len() as u128);
        let max_total_wei = parse_wei(&effective_safety.max_total_spend_wei)?;
        if total_value_wei > max_total_wei {
            bail!(
                "Safety cap exceeded: total mint spend ({} ETH across {} wallet(s)) > max_total_spend_wei ({} ETH)",
                format_eth(total_value_wei),
                wallets.len(),
                format_eth(max_total_wei)
            );
        }

        if !req.dry_run && !effective_safety.allow_live_execution {
            bail!(
                "Safety policy blocks live execution: enable allow_live_execution in safety settings first"
            );
        }
        let is_dry_run = req.dry_run;
        let mev_mode = req.mev_mode_override.unwrap_or(target.config.mev_mode);

        // Parallel multi-wallet execution fan-out via JoinSet, isolating per-wallet errors
        // and overlapping simulation + nonce fetch to cut submit latency to a single RTT.
        let mut join_set = tokio::task::JoinSet::new();
        for (idx, wallet_addr) in wallets.into_iter().enumerate() {
            let engine = self.clone();
            let pool = pool.clone();
            let target_id = target.id;
            let chain_id = target.config.chain_id;
            let contract_address = target.config.contract_address.clone();
            let gas_limit_override = target.config.gas_limit_override;
            let calldata = calldata.clone();
            let calldata_hex = calldata_hex.clone();
            let gas_quote = gas_quote.clone();
            let require_sim = effective_safety.require_simulation && !req.skip_simulation;
            let gas_buffer_pct = settings.default_gas_buffer_pct;

            join_set.spawn(async move {
                let w_start = Instant::now();
                let (sim, nonce_res) = if is_dry_run {
                    let s = if require_sim {
                        let sim_req = SimulationRequest {
                            chain_id,
                            from: wallet_addr.clone(),
                            to: contract_address.clone(),
                            value_wei,
                            calldata_hex: calldata_hex.clone(),
                            gas_limit: gas_limit_override,
                            gas_buffer_pct,
                        };
                        Some(Simulator::simulate_via_rpc(&pool, &sim_req).await)
                    } else {
                        None
                    };
                    (s, None)
                } else if require_sim {
                    let sim_req = SimulationRequest {
                        chain_id,
                        from: wallet_addr.clone(),
                        to: contract_address.clone(),
                        value_wei,
                        calldata_hex: calldata_hex.clone(),
                        gas_limit: gas_limit_override,
                        gas_buffer_pct,
                    };
                    let (s, n) = tokio::join!(
                        Simulator::simulate_via_rpc(&pool, &sim_req),
                        engine.get_nonce_fast(chain_id, &pool, &wallet_addr),
                    );
                    (Some(s), Some(n))
                } else {
                    (
                        None,
                        Some(engine.get_nonce_fast(chain_id, &pool, &wallet_addr).await),
                    )
                };

                if let Some(ref outcome) = sim
                    && !outcome.success
                {
                    return (
                        idx,
                        WalletMintOutcome {
                            wallet: wallet_addr,
                            dry_run: is_dry_run,
                            gas_limit: outcome.recommended_gas_limit,
                            max_fee_gwei: gas_quote.max_fee_gwei,
                            value_wei: value_wei.to_string(),
                            mev_mode,
                            tx_hash: None,
                            nonce: None,
                            error: Some(format!(
                                "Blocked by pre-flight simulation: {}",
                                outcome
                                    .revert_reason
                                    .clone()
                                    .unwrap_or_else(|| "reverted".into())
                            )),
                            simulation: sim,
                            submit_ms: Some(w_start.elapsed().as_millis() as u64),
                        },
                    );
                }

                let gas_limit = gas_limit_override
                    .or_else(|| sim.as_ref().map(|s| s.recommended_gas_limit))
                    .unwrap_or(250_000);

                if is_dry_run {
                    return (
                        idx,
                        WalletMintOutcome {
                            wallet: wallet_addr,
                            dry_run: true,
                            simulation: sim,
                            tx_hash: None,
                            nonce: None,
                            gas_limit,
                            max_fee_gwei: gas_quote.max_fee_gwei,
                            value_wei: value_wei.to_string(),
                            mev_mode,
                            error: None,
                            submit_ms: Some(w_start.elapsed().as_millis() as u64),
                        },
                    );
                }

                let signer = match engine.get_signer(&wallet_addr, chain_id).await {
                    Ok(s) => s,
                    Err(err) => {
                        return (
                            idx,
                            WalletMintOutcome {
                                wallet: wallet_addr,
                                dry_run: false,
                                simulation: sim,
                                tx_hash: None,
                                nonce: None,
                                gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: value_wei.to_string(),
                                mev_mode,
                                error: Some(err.to_string()),
                                submit_ms: Some(w_start.elapsed().as_millis() as u64),
                            },
                        );
                    }
                };
                let nonce = match nonce_res.unwrap_or_else(|| Err(anyhow!("nonce fetch missing"))) {
                    Ok(n) => n,
                    Err(err) => {
                        return (
                            idx,
                            WalletMintOutcome {
                                wallet: wallet_addr,
                                dry_run: false,
                                simulation: sim,
                                tx_hash: None,
                                nonce: None,
                                gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: value_wei.to_string(),
                                mev_mode,
                                error: Some(format!("nonce fetch failed: {err}")),
                                submit_ms: Some(w_start.elapsed().as_millis() as u64),
                            },
                        );
                    }
                };
                let signed = match signer.sign_eip1559(
                    nonce,
                    gas_quote.max_priority_fee_per_gas_wei,
                    gas_quote.max_fee_per_gas_wei,
                    gas_limit,
                    Some(&contract_address),
                    value_wei,
                    &calldata,
                    &[],
                ) {
                    Ok(s) => s,
                    Err(err) => {
                        return (
                            idx,
                            WalletMintOutcome {
                                wallet: wallet_addr,
                                dry_run: false,
                                simulation: sim,
                                tx_hash: None,
                                nonce: Some(nonce),
                                gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: value_wei.to_string(),
                                mev_mode,
                                error: Some(format!("tx sign failed: {err}")),
                                submit_ms: Some(w_start.elapsed().as_millis() as u64),
                            },
                        );
                    }
                };

                let tx_hash = match engine
                    .broadcast_with_mev(chain_id, &pool, &signer, &signed.raw_tx, mev_mode)
                    .await
                {
                    Ok(h) => {
                        engine
                            .record_nonce_sent(chain_id, &wallet_addr, nonce)
                            .await;
                        h
                    }
                    Err(err) => {
                        engine.invalidate_nonce(chain_id, &wallet_addr).await;
                        return (
                            idx,
                            WalletMintOutcome {
                                wallet: wallet_addr,
                                dry_run: false,
                                simulation: sim,
                                tx_hash: None,
                                nonce: Some(nonce),
                                gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: value_wei.to_string(),
                                mev_mode,
                                error: Some(format!("broadcast failed: {err}")),
                                submit_ms: Some(w_start.elapsed().as_millis() as u64),
                            },
                        );
                    }
                };
                let submit_ms = w_start.elapsed().as_millis() as u64;

                let now = Utc::now();
                let tx_rec = TxRecord {
                    id: Uuid::new_v4(),
                    target_id: Some(target_id),
                    chain_id,
                    wallet_address: wallet_addr.clone(),
                    tx_hash: tx_hash.clone(),
                    nonce,
                    max_fee_wei: gas_quote.max_fee_per_gas_wei.to_string(),
                    priority_fee_wei: gas_quote.max_priority_fee_per_gas_wei.to_string(),
                    gas_limit,
                    gas_used: None,
                    value_wei: value_wei.to_string(),
                    status: TxStatus::Pending,
                    mev_mode,
                    minted_token_ids: Vec::new(),
                    error_message: None,
                    created_at: now,
                    updated_at: now,
                };
                let _ = engine.storage.insert_tx(&tx_rec).await;
                let _ = engine.events.send(EngineEvent::TxSubmitted {
                    tx_hash: tx_hash.clone(),
                    wallet: wallet_addr.clone(),
                    chain_id,
                    mev_mode,
                });

                (
                    idx,
                    WalletMintOutcome {
                        wallet: wallet_addr,
                        dry_run: false,
                        simulation: sim,
                        tx_hash: Some(tx_hash),
                        nonce: Some(nonce),
                        gas_limit,
                        max_fee_gwei: gas_quote.max_fee_gwei,
                        value_wei: value_wei.to_string(),
                        mev_mode,
                        error: None,
                        submit_ms: Some(submit_ms),
                    },
                )
            });
        }

        let mut indexed_outcomes = Vec::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(pair) = res {
                indexed_outcomes.push(pair);
            }
        }
        indexed_outcomes.sort_by_key(|(idx, _)| *idx);
        let outcomes: Vec<WalletMintOutcome> =
            indexed_outcomes.into_iter().map(|(_, o)| o).collect();

        if !is_dry_run && outcomes.iter().any(|o| o.tx_hash.is_some()) {
            let _ = self
                .storage
                .update_target_status(target.id, TargetStatus::Submitting)
                .await;
        }

        let report = MintExecutionReport {
            target_id: target.id,
            chain_id: target.config.chain_id,
            contract_address: target.config.contract_address.clone(),
            calldata_hex,
            dry_run: is_dry_run,
            total_value_wei: total_value_wei.to_string(),
            gas_quote,
            outcomes,
            elapsed_ms: exec_start.elapsed().as_millis() as u64,
        };

        // Fire-and-forget Discord / Telegram webhook notification if configured
        let engine_bg = self.clone();
        let target_label_bg = target.label.clone();
        let report_bg = report.clone();
        tokio::spawn(async move {
            if let Err(err) = engine_bg
                .send_mint_webhook(&target_label_bg, &report_bg)
                .await
            {
                tracing::warn!("Mint webhook notification failed: {err}");
            }
        });

        Ok(report)
    }

    /// Check per-wallet whitelist/allowlist, ETH balance, and pre-flight `eth_call` eligibility
    /// for a mint target so users know which wallets can mint before spending gas.
    pub async fn check_wallet_eligibility(
        &self,
        target_id: Uuid,
        wallet_group: Option<&str>,
        allowlist_path: Option<&str>,
    ) -> anyhow::Result<EligibilityReport> {
        self.check_wallet_eligibility_with_options(
            target_id,
            wallet_group,
            &[],
            allowlist_path,
            false,
        )
        .await
    }

    /// Check per-wallet eligibility with explicit wallet address filtering and optional simulation skip
    /// (used by backruns where on-chain sale state hasn't flipped on the latest block yet).
    pub async fn check_wallet_eligibility_with_options(
        &self,
        target_id: Uuid,
        wallet_group: Option<&str>,
        wallet_addresses: &[String],
        allowlist_path: Option<&str>,
        skip_simulation: bool,
    ) -> anyhow::Result<EligibilityReport> {
        let target = self.get_target(target_id).await?;
        let pool = self.rpc_pool(target.config.chain_id).await?;
        let value_wei = parse_wei(&target.config.value_wei)?;
        let calldata = encode_dynamic_calldata(
            &target.config.function_signature,
            &target.config.args,
            target.config.raw_calldata.as_deref(),
        )?;
        let calldata_hex = format!("0x{}", hex::encode(&calldata));

        // Optional local Merkle / Allowlist JSON or CSV file
        let allowlist = if let Some(path) = allowlist_path.filter(|p| !p.trim().is_empty()) {
            let raw = std::fs::read_to_string(path.trim())
                .with_context(|| format!("failed to read allowlist file '{path}'"))?;
            let parsed = if path.trim().to_ascii_lowercase().ends_with(".csv") {
                detection::allowlist::AllowlistTable::from_csv(&raw)?
            } else {
                detection::allowlist::AllowlistTable::from_json(&raw)
                    .or_else(|_| detection::allowlist::AllowlistTable::from_csv(&raw))?
            };
            Some(parsed)
        } else {
            None
        };

        let all_wallets = self.list_wallets().await?;
        let effective_addrs: &[String] = if !wallet_addresses.is_empty() {
            wallet_addresses
        } else {
            &target.config.wallet_addresses
        };
        let effective_group = wallet_group
            .filter(|g| !g.trim().is_empty())
            .or(target.config.wallet_group.as_deref());
        let selected_wallets: Vec<StoredWalletMeta> = if !effective_addrs.is_empty() {
            all_wallets
                .into_iter()
                .filter(|w| {
                    effective_addrs
                        .iter()
                        .any(|a| a.trim().eq_ignore_ascii_case(&w.address))
                })
                .collect()
        } else {
            all_wallets
                .into_iter()
                .filter(|w| match effective_group {
                    Some(g) => w.group_name.eq_ignore_ascii_case(g),
                    None => true,
                })
                .collect()
        };

        let gas_price_wei = self
            .quote_gas(target.config.chain_id, &target.config.gas_strategy)
            .await
            .map(|q| q.max_fee_per_gas_wei)
            .unwrap_or(0);
        let default_gas_limit = target.config.gas_limit_override.unwrap_or(150_000);

        // Fast path: batch-fetch all wallet balances in 1 Multicall3 eth_call on EVM chains.
        let is_evm = self
            .resolve_chain_by_id(target.config.chain_id)
            .await
            .map(|c| c.family == ChainFamily::Evm)
            .unwrap_or(true);
        let batched_balances = if is_evm && selected_wallets.len() > 1 {
            try_multicall3_eth_balances(&pool, &selected_wallets).await
        } else {
            None
        };

        // Optional automatic OpenSea Drops off-chain eligibility lookup (no allowlist file needed).
        let opensea_slug =
            target
                .source_url
                .as_deref()
                .and_then(|url| match detection::classify_url(url) {
                    UrlKind::OpenSeaCollection { slug } | UrlKind::OpenSeaDrop { slug, .. } => {
                        Some(slug)
                    }
                    _ => None,
                });
        let settings = self.load_settings().await.unwrap_or_default();
        let opensea_key = settings
            .opensea_api_key
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("OPENSEA_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let opensea_wallet_token = std::env::var("OPENSEA_WALLET_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty());

        // Method 2: optional on-chain SeaDrop AllowListUpdated -> IPFS auto-fetch when no local file given.
        let ipfs_allowlist: Option<(String, std::collections::HashSet<String>)> =
            if allowlist.is_none() && is_evm {
                let sig_low = target.config.function_signature.to_ascii_lowercase();
                let maybe_nft = if sig_low.starts_with("mintpublic")
                    || sig_low.starts_with("mintallowlist")
                    || sig_low.starts_with("mintsigned")
                {
                    target.config.args.first().and_then(|a| match a {
                        CallArg::Address(addr) => Some(addr.as_str()),
                        _ => None,
                    })
                } else {
                    Some(target.config.contract_address.as_str())
                };
                if let Some(nft_addr) = maybe_nft {
                    let sd_addr = if target
                        .config
                        .contract_address
                        .eq_ignore_ascii_case(nft_addr)
                    {
                        "0x00005ea00ac477b1030ce78506496e8c2de24bf5"
                    } else {
                        target.config.contract_address.as_str()
                    };
                    detection::fetch_seadrop_allowlist_uri_addresses(&pool, sd_addr, nft_addr)
                        .await
                        .ok()
                        .flatten()
                        .map(|(_, uri, addrs)| (uri, addrs.into_iter().collect()))
                } else {
                    None
                }
            } else {
                None
            };

        let vault_unlocked = self.is_vault_unlocked().await;
        let mut entries = Vec::with_capacity(selected_wallets.len());
        for (idx, w) in selected_wallets.into_iter().enumerate() {
            let bal_wei = match &batched_balances {
                Some(bals) => bals.get(idx).copied().unwrap_or(0),
                None => pool.get_balance(&w.address).await.unwrap_or(0),
            };
            let balance_eth = format_eth(bal_wei);

            let mut allowlist_matched = allowlist.as_ref().map(|al| al.get(&w.address).is_some());
            let mut opensea_note: Option<String> = None;

            // Method 1 (Auto-SIWE -> /eligibility) & Method 3 (read-only /mint probe)
            if allowlist_matched.is_none()
                && let (Some(slug), Some(api_key)) =
                    (opensea_slug.as_deref(), opensea_key.as_deref())
            {
                let (bearer, cookie) = if let Some(tok) = opensea_wallet_token.as_deref() {
                    (Some(tok.to_string()), None)
                } else if vault_unlocked {
                    match self.ensure_opensea_siwe_session(&w.address).await {
                        Ok(sess) => (sess.bearer_token, sess.cookie_header),
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                };
                match detection::fetch_opensea_drop_eligibility_with_session(
                    slug,
                    &w.address,
                    api_key,
                    bearer.as_deref(),
                    cookie.as_deref(),
                )
                .await
                {
                    Ok(os_elig) => {
                        allowlist_matched = Some(os_elig.eligible);
                        opensea_note = Some(os_elig.note);
                    }
                    Err(err) => {
                        opensea_note = Some(err.to_string());
                    }
                }
            }

            // Method 2 fallback if neither local file nor OpenSea API gave a verdict
            if allowlist_matched.is_none()
                && let Some((ref uri, ref set)) = ipfs_allowlist
            {
                let in_list = set.contains(&w.address.to_ascii_lowercase());
                allowlist_matched = Some(in_list);
                opensea_note = Some(if in_list {
                    format!("Matched on-chain IPFS allowlist ({uri})")
                } else {
                    format!("Not in on-chain IPFS allowlist ({uri})")
                });
            }

            let (simulation_ok, sim_reason, est_gas_limit) = if skip_simulation {
                (None, None, default_gas_limit)
            } else {
                let sim_res = Simulator::simulate_via_rpc(
                    &pool,
                    &SimulationRequest {
                        chain_id: target.config.chain_id,
                        from: w.address.clone(),
                        to: target.config.contract_address.clone(),
                        value_wei,
                        calldata_hex: calldata_hex.clone(),
                        gas_limit: target.config.gas_limit_override,
                        gas_buffer_pct: 20,
                    },
                )
                .await;

                if sim_res.success {
                    (Some(true), None, sim_res.recommended_gas_limit)
                } else {
                    (
                        Some(false),
                        Some(humanize_revert_reason(
                            sim_res.revert_reason.as_deref().unwrap_or("reverted"),
                        )),
                        default_gas_limit,
                    )
                }
            };

            let gas_reserve_wei = if gas_price_wei > 0 {
                gas_price_wei.saturating_mul(est_gas_limit as u128)
            } else {
                // Ensure even free mints reject strictly empty 0-wei wallets when gas price is unavailable.
                1
            };
            let required_wei = value_wei.saturating_add(gas_reserve_wei);
            let balance_sufficient = bal_wei >= required_wei;

            let (eligible, reason) = if allowlist_matched == Some(false) {
                (
                    false,
                    opensea_note
                        .clone()
                        .unwrap_or_else(|| "Not in uploaded whitelist / allowlist".to_string()),
                )
            } else if !balance_sufficient {
                (
                    false,
                    format!(
                        "Insufficient balance for mint + gas ({balance_eth} ETH < {} ETH required)",
                        format_eth(required_wei)
                    ),
                )
            } else if simulation_ok == Some(false) {
                (
                    false,
                    sim_reason.unwrap_or_else(|| "Pre-flight simulation reverted".to_string()),
                )
            } else if allowlist_matched == Some(true) {
                if let Some(note) = opensea_note {
                    (true, note)
                } else if skip_simulation {
                    (
                        true,
                        "Whitelisted + Balance OK (simulation skipped)".to_string(),
                    )
                } else {
                    (true, "Whitelisted + Balance OK + Simulation OK".to_string())
                }
            } else if skip_simulation {
                (true, "Balance OK (simulation skipped)".to_string())
            } else if let Some(note) = opensea_note {
                (true, format!("Balance OK + Simulation OK · {note}"))
            } else {
                (true, "Balance OK + Simulation OK".to_string())
            };

            entries.push(WalletEligibilityEntry {
                address: w.address,
                label: w.label,
                group: w.group_name,
                balance_eth,
                balance_sufficient,
                allowlist_matched,
                simulation_ok,
                eligible,
                reason,
            });
        }

        let eligible_count = entries.iter().filter(|e| e.eligible).count();
        let total_wallets = entries.len();
        self.emit_log(
            "INFO",
            format!(
                "Eligibility check for '{}': {eligible_count}/{total_wallets} wallet(s) eligible",
                target.label
            ),
        );

        Ok(EligibilityReport {
            target_id: target.id,
            target_label: target.label,
            chain_id: target.config.chain_id,
            contract_address: target.config.contract_address,
            value_wei: target.config.value_wei,
            allowlist_loaded: allowlist.is_some(),
            total_wallets,
            eligible_count,
            entries,
        })
    }

    /// Execute mint ONLY for wallets that pass eligibility checks (balance + allowlist + simulation).
    pub async fn execute_mint_eligible_only(
        &self,
        mut req: MintExecutionRequest,
        allowlist_path: Option<&str>,
    ) -> anyhow::Result<MintExecutionReport> {
        let elig = self
            .check_wallet_eligibility_with_options(
                req.target_id,
                req.wallet_group.as_deref(),
                &req.wallet_addresses,
                allowlist_path,
                req.skip_simulation,
            )
            .await?;
        let eligible_addrs: Vec<String> = elig
            .entries
            .into_iter()
            .filter(|e| e.eligible)
            .map(|e| e.address)
            .collect();
        if eligible_addrs.is_empty() {
            bail!(
                "0/{} wallets eligible for '{}' — mint aborted with 0 gas spent",
                elig.total_wallets,
                elig.target_label
            );
        }
        req.wallet_addresses = eligible_addrs;
        // Eligibility check already ran eth_call simulation seconds/ms ago for these exact wallets;
        // skip the redundant second simulation so eligible-only mints broadcast immediately!
        req.skip_simulation = true;
        self.execute_mint(req).await
    }

    /// Send Discord / Telegram webhook notification summarizing a mint execution report.
    pub async fn send_mint_webhook(
        &self,
        target_label: &str,
        report: &MintExecutionReport,
    ) -> anyhow::Result<()> {
        let settings = self.load_settings().await.unwrap_or_default();
        let has_discord = settings
            .discord_webhook_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty());
        let has_tg = settings
            .telegram_bot_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
            && settings
                .telegram_chat_id
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty());
        if !has_discord && !has_tg {
            return Ok(());
        }

        let succeeded = report.outcomes.iter().filter(|o| o.error.is_none()).count();
        let failed = report.outcomes.len().saturating_sub(succeeded);
        let mode = if report.dry_run { "DRY-RUN" } else { "LIVE" };
        let status_label = if failed == 0 {
            "SUCCESS"
        } else if succeeded > 0 {
            "PARTIAL"
        } else {
            "FAILED"
        };
        let detail_lines: Vec<String> = report
            .outcomes
            .iter()
            .take(6)
            .map(|o| {
                let short = if o.wallet.len() > 12 {
                    format!("{}..{}", &o.wallet[..6], &o.wallet[o.wallet.len() - 4..])
                } else {
                    o.wallet.clone()
                };
                if let Some(err) = &o.error {
                    format!("• {short}: FAILED — {}", humanize_revert_reason(err))
                } else if let Some(hash) = &o.tx_hash {
                    format!("• {short}: SENT — {hash}")
                } else {
                    format!("• {short}: OK (dry-run)")
                }
            })
            .collect();
        let summary = format!(
            "[MasterMint {mode}] {target_label} — {status_label}\nChain: {} | Contract: {}\nResult: {succeeded} OK, {failed} Failed | Gas: {:.2} gwei\n{}",
            report.chain_id,
            report.contract_address,
            report.gas_quote.max_fee_gwei,
            detail_lines.join("\n")
        );

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .build()?;

        if let Some(url) = settings
            .discord_webhook_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
        {
            let color: u32 = if report.dry_run {
                0x38BDF8
            } else if failed == 0 {
                0x10B981
            } else {
                0xEF4444
            };
            let payload = serde_json::json!({
                "embeds": [{
                    "title": format!("MasterMint {mode} — {target_label} ({status_label})"),
                    "description": summary,
                    "color": color,
                }]
            });
            match client.post(url.trim()).json(&payload).send().await {
                Ok(resp) if !resp.status().is_success() => {
                    tracing::warn!("Discord webhook returned HTTP {}", resp.status());
                }
                Err(err) => {
                    tracing::warn!("Discord webhook request failed: {err}");
                }
                Ok(_) => {}
            }
        }

        if let (Some(token), Some(chat_id)) = (
            settings
                .telegram_bot_token
                .as_deref()
                .filter(|t| !t.trim().is_empty()),
            settings
                .telegram_chat_id
                .as_deref()
                .filter(|c| !c.trim().is_empty()),
        ) {
            let tg_url = format!("https://api.telegram.org/bot{}/sendMessage", token.trim());
            let payload = serde_json::json!({
                "chat_id": chat_id.trim(),
                "text": summary,
            });
            match client.post(tg_url).json(&payload).send().await {
                Ok(resp) if !resp.status().is_success() => {
                    tracing::warn!("Telegram webhook returned HTTP {}", resp.status());
                }
                Err(err) => {
                    tracing::warn!("Telegram webhook request failed: {err}");
                }
                Ok(_) => {}
            }
        }

        Ok(())
    }

    /// Send a test ping to configured Discord and/or Telegram webhooks.
    pub async fn test_webhooks(&self) -> anyhow::Result<String> {
        let settings = self.load_settings().await.unwrap_or_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .build()?;
        let mut sent = Vec::new();

        if let Some(url) = settings
            .discord_webhook_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
        {
            let payload = serde_json::json!({
                "embeds": [{
                    "title": "MasterMint Webhook Connected",
                    "description": "Discord mint result notifications are active.",
                    "color": 0x10B981
                }]
            });
            client
                .post(url.trim())
                .json(&payload)
                .send()
                .await?
                .error_for_status()?;
            sent.push("Discord");
        }

        if let (Some(token), Some(chat_id)) = (
            settings
                .telegram_bot_token
                .as_deref()
                .filter(|t| !t.trim().is_empty()),
            settings
                .telegram_chat_id
                .as_deref()
                .filter(|c| !c.trim().is_empty()),
        ) {
            let tg_url = format!("https://api.telegram.org/bot{}/sendMessage", token.trim());
            let payload = serde_json::json!({
                "chat_id": chat_id.trim(),
                "text": "MasterMint Webhook Connected — Telegram mint notifications are active."
            });
            client
                .post(tg_url)
                .json(&payload)
                .send()
                .await?
                .error_for_status()?;
            sent.push("Telegram");
        }

        if sent.is_empty() {
            bail!("No Discord webhook URL or Telegram bot token + chat ID configured");
        }
        Ok(format!("Test notification sent to {}", sent.join(" + ")))
    }

    async fn broadcast_with_mev(
        &self,
        chain_id: u64,
        pool: &RpcPool,
        signer: &Signer,
        raw_tx: &str,
        mev_mode: MevMode,
    ) -> anyhow::Result<String> {
        if mev_mode != MevMode::Public && !matches!(chain_id, 1 | 11155111) {
            self.emit_log(
                "WARN",
                format!(
                    "MEV mode {mev_mode:?} is only supported on Ethereum Mainnet (1) and Sepolia (11155111); falling back to public broadcast on chain {chain_id}"
                ),
            );
            return pool.broadcast_raw_tx_hedged(raw_tx).await;
        }
        match mev_mode {
            MevMode::Public => pool.broadcast_raw_tx_hedged(raw_tx).await,
            MevMode::FlashbotsProtect => {
                let endpoint = if chain_id == 11155111 {
                    FLASHBOTS_PROTECT_SEPOLIA
                } else {
                    FLASHBOTS_PROTECT_MAINNET
                };
                let client = RelayClient::new(
                    FlashbotsAuth::new(signer.clone()),
                    vec![endpoint.to_string()],
                );
                client.send_private_transaction(raw_tx, None, true).await
            }
            MevMode::MevShare => {
                let block = pool.current_block().await.unwrap_or(0) + 1;
                let endpoint = if chain_id == 11155111 {
                    FLASHBOTS_SEPOLIA_RELAY
                } else {
                    FLASHBOTS_MAINNET_RELAY
                };
                let client = RelayClient::new(
                    FlashbotsAuth::new(signer.clone()),
                    vec![endpoint.to_string()],
                );
                let bundle = Bundle::new(vec![raw_tx.to_string()], block);
                client.send_mev_share_bundle(&bundle).await
            }
            MevMode::PrivateBundle => {
                let block = pool.current_block().await.unwrap_or(0) + 1;
                let client = if chain_id == 11155111 {
                    RelayClient::sepolia(FlashbotsAuth::new(signer.clone()))
                } else {
                    RelayClient::mainnet_builders(FlashbotsAuth::new(signer.clone()))
                };
                let bundle = Bundle::new(vec![raw_tx.to_string()], block);
                let subs = client.send_bundle_all(&bundle).await;
                subs.into_iter()
                    .find_map(|s| s.bundle_hash.ok())
                    .ok_or_else(|| anyhow!("all MEV builders rejected private bundle"))
            }
        }
    }

    // ---- Automated Sniper Loop ----

    /// Wait for the target's `TriggerMode` condition to fire (up to `max_wait`), then execute the mint.
    /// Pre-encode calldata, warm RPC TLS sockets, fetch gas + nonces in parallel,
    /// and pre-sign every wallet's EIP-1559 transaction in RAM BEFORE a snipe trigger fires.
    pub async fn prepare_presigned_snipe(
        &self,
        req: &MintExecutionRequest,
    ) -> anyhow::Result<PresignedSnipeBundle> {
        let (target_res, settings_res) =
            tokio::join!(self.get_target(req.target_id), self.storage.load_settings());
        let target = target_res?;
        let settings = settings_res?;
        let effective_safety = merge_safety(&settings.safety, &target.config.safety)?;
        if !req.dry_run && !effective_safety.allow_live_execution {
            bail!("Safety policy blocks live execution: enable allow_live_execution first");
        }
        let value_wei = parse_wei(&target.config.value_wei)?;
        let calldata = encode_dynamic_calldata(
            &target.config.function_signature,
            &target.config.args,
            target.config.raw_calldata.as_deref(),
        )?;
        let calldata_hex = format!("0x{}", hex::encode(&calldata));
        let (gas_res, wallets_res, pool_res) = tokio::join!(
            self.quote_gas(target.config.chain_id, &target.config.gas_strategy),
            self.resolve_target_wallet_addresses(
                &target.config,
                req.wallet_group.as_deref(),
                &req.wallet_addresses,
            ),
            self.rpc_pool(target.config.chain_id),
        );
        let gas_quote = gas_res?;
        let wallets = wallets_res?;
        let pool = pool_res?;
        if wallets.is_empty() {
            bail!("no wallets selected for pre-signed snipe");
        }
        let mev_mode = req.mev_mode_override.unwrap_or(target.config.mev_mode);
        let gas_limit = target.config.gas_limit_override.unwrap_or(250_000);
        let chain_id = target.config.chain_id;
        let contract = target.config.contract_address.clone();

        // Warm all RPC TLS sockets concurrently with nonce fetching.
        let mut nonce_set = tokio::task::JoinSet::new();
        for addr in wallets.iter().cloned() {
            let eng = self.clone();
            let p = pool.clone();
            nonce_set.spawn(async move {
                let n = eng.get_nonce_fast(chain_id, &p, &addr).await;
                (addr, n)
            });
        }
        let (_, ()) = tokio::join!(async {}, pool.warm_connections());

        let mut items = Vec::with_capacity(wallets.len());
        while let Some(res) = nonce_set.join_next().await {
            if let Ok((addr, Ok(nonce))) = res
                && let Ok(signer) = self.get_signer(&addr, chain_id).await
                && let Ok(signed) = signer.sign_eip1559(
                    nonce,
                    gas_quote.max_priority_fee_per_gas_wei,
                    gas_quote.max_fee_per_gas_wei,
                    gas_limit,
                    Some(&contract),
                    value_wei,
                    &calldata,
                    &[],
                )
            {
                items.push(PresignedTxItem {
                    wallet: addr,
                    nonce,
                    raw_tx: signed.raw_tx,
                    gas_limit,
                    value_wei,
                });
            }
        }
        if items.is_empty() {
            bail!("failed to pre-sign any wallet transactions (unlock vault first)");
        }
        Ok(PresignedSnipeBundle {
            target_id: target.id,
            chain_id,
            contract_address: contract,
            calldata_hex,
            gas_quote,
            mev_mode,
            pool,
            items,
        })
    }

    /// Fire a pre-signed snipe bundle straight onto the wire via hedged multi-RPC broadcast.
    /// Zero calldata encoding, zero ECDSA signing, zero nonce/gas RPCs on the trigger path!
    pub async fn fire_presigned_snipe(
        &self,
        bundle: PresignedSnipeBundle,
    ) -> anyhow::Result<MintExecutionReport> {
        let start = Instant::now();
        let mut set = tokio::task::JoinSet::new();
        for (idx, item) in bundle.items.into_iter().enumerate() {
            let eng = self.clone();
            let pool = bundle.pool.clone();
            let chain_id = bundle.chain_id;
            let target_id = bundle.target_id;
            let mev_mode = bundle.mev_mode;
            let gas_quote = bundle.gas_quote.clone();
            set.spawn(async move {
                let w_start = Instant::now();
                let res = pool.broadcast_raw_tx_hedged(&item.raw_tx).await;
                let submit_ms = w_start.elapsed().as_millis() as u64;
                match res {
                    Ok(tx_hash) => {
                        eng.record_nonce_sent(chain_id, &item.wallet, item.nonce)
                            .await;
                        let now = Utc::now();
                        let tx_rec = TxRecord {
                            id: Uuid::new_v4(),
                            target_id: Some(target_id),
                            chain_id,
                            wallet_address: item.wallet.clone(),
                            tx_hash: tx_hash.clone(),
                            nonce: item.nonce,
                            max_fee_wei: gas_quote.max_fee_per_gas_wei.to_string(),
                            priority_fee_wei: gas_quote.max_priority_fee_per_gas_wei.to_string(),
                            gas_limit: item.gas_limit,
                            gas_used: None,
                            value_wei: item.value_wei.to_string(),
                            status: TxStatus::Pending,
                            mev_mode,
                            minted_token_ids: Vec::new(),
                            error_message: None,
                            created_at: now,
                            updated_at: now,
                        };
                        let store = eng.storage.clone();
                        let events = eng.events.clone();
                        let tx_h = tx_hash.clone();
                        let w_addr = item.wallet.clone();
                        // Persist asynchronously off the critical submit path.
                        tokio::spawn(async move {
                            let _ = store.insert_tx(&tx_rec).await;
                            let _ = events.send(EngineEvent::TxSubmitted {
                                tx_hash: tx_h,
                                wallet: w_addr,
                                chain_id,
                                mev_mode,
                            });
                        });
                        (
                            idx,
                            WalletMintOutcome {
                                wallet: item.wallet,
                                dry_run: false,
                                simulation: None,
                                tx_hash: Some(tx_hash),
                                nonce: Some(item.nonce),
                                gas_limit: item.gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: item.value_wei.to_string(),
                                mev_mode,
                                error: None,
                                submit_ms: Some(submit_ms),
                            },
                        )
                    }
                    Err(err) => {
                        eng.invalidate_nonce(chain_id, &item.wallet).await;
                        (
                            idx,
                            WalletMintOutcome {
                                wallet: item.wallet,
                                dry_run: false,
                                simulation: None,
                                tx_hash: None,
                                nonce: Some(item.nonce),
                                gas_limit: item.gas_limit,
                                max_fee_gwei: gas_quote.max_fee_gwei,
                                value_wei: item.value_wei.to_string(),
                                mev_mode,
                                error: Some(format!("broadcast failed: {err}")),
                                submit_ms: Some(submit_ms),
                            },
                        )
                    }
                }
            });
        }
        let mut pairs = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Ok(p) = res {
                pairs.push(p);
            }
        }
        pairs.sort_by_key(|(idx, _)| *idx);
        let outcomes: Vec<WalletMintOutcome> = pairs.into_iter().map(|(_, o)| o).collect();
        let total_value_wei: u128 = outcomes
            .iter()
            .filter_map(|o| o.value_wei.parse::<u128>().ok())
            .sum();
        Ok(MintExecutionReport {
            target_id: bundle.target_id,
            chain_id: bundle.chain_id,
            contract_address: bundle.contract_address,
            calldata_hex: bundle.calldata_hex,
            dry_run: false,
            total_value_wei: total_value_wei.to_string(),
            gas_quote: bundle.gas_quote,
            outcomes,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }

    /// Wait until an exact clock time (`trigger_unix_ms + offset_ms`), pre-warming RPC sockets and
    /// optionally pre-signing transactions in RAM `pre_sign_lead_ms` before launch.
    /// Works across ALL platforms (OpenSea SeaDrop, Zora, Manifold, Thirdweb, Highlight, generic).
    async fn wait_and_maybe_presign(
        &self,
        req: &MintExecutionRequest,
        pool: &RpcPool,
        fire_at_ms: i64,
        pre_sign_lead_ms: u64,
        deadline: Option<tokio::time::Instant>,
    ) -> anyhow::Result<Option<PresignedSnipeBundle>> {
        let mut warmed_final = false;
        let mut presigned_attempted = false;
        let mut presigned_bundle: Option<PresignedSnipeBundle> = None;
        let lead_ms = pre_sign_lead_ms.max(250) as i128;

        loop {
            let now_ms = Utc::now().timestamp_millis() as i128;
            let rem_ms = (fire_at_ms as i128) - now_ms;
            if rem_ms <= 0 {
                return Ok(presigned_bundle);
            }
            if let Some(dl) = deadline
                && tokio::time::Instant::now() >= dl
            {
                bail!("snipe timed out waiting for scheduled time {fire_at_ms}ms");
            }
            // Pre-warm TLS sockets 5s before launch so sockets stay hot at t=0.
            if rem_ms <= 5_000.max(lead_ms + 1_000) && !warmed_final {
                warmed_final = true;
                pool.warm_connections().await;
            }
            // Pre-sign raw EIP-1559 tx(s) in RAM before t=0 for live runs.
            if !req.dry_run && rem_ms <= lead_ms && !presigned_attempted {
                presigned_attempted = true;
                match self.prepare_presigned_snipe(req).await {
                    Ok(bundle) => {
                        self.emit_log(
                            "INFO",
                            format!(
                                "Pre-signed {} wallet tx(s) for target {} ({}ms before launch)",
                                bundle.items.len(),
                                req.target_id,
                                rem_ms.max(0)
                            ),
                        );
                        presigned_bundle = Some(bundle);
                    }
                    Err(err) => {
                        self.emit_log(
                            "WARN",
                            format!(
                                "Pre-sign skipped for target {} ({err}); will sign at trigger",
                                req.target_id
                            ),
                        );
                    }
                }
                continue;
            }
            // Adaptive precision sleep: coarse while far away, tightens to 1ms inside final 150ms.
            let sleep_ms = if rem_ms > 30_000 {
                2_000
            } else if rem_ms > 2_000 {
                500
            } else if rem_ms > 150 {
                25
            } else {
                1
            };
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
        }
    }

    /// Schedule a universal clock-time mint for any target/platform.
    /// Enforces safety policy up front so live runs fail fast before waiting.
    pub async fn schedule_mint_at_time(
        &self,
        target_id: Uuid,
        opts: ScheduledMintOptions,
    ) -> anyhow::Result<MintExecutionReport> {
        let (target_res, settings_res) =
            tokio::join!(self.get_target(target_id), self.storage.load_settings());
        let target = target_res?;
        let settings = settings_res?;
        let effective_safety = merge_safety(&settings.safety, &target.config.safety)?;
        if !opts.dry_run && !effective_safety.allow_live_execution {
            bail!("Safety policy blocks live scheduled mint: enable allow_live_execution first");
        }
        let req = MintExecutionRequest {
            target_id,
            wallet_group: opts.wallet_group,
            wallet_addresses: opts.wallet_addresses,
            mev_mode_override: None,
            max_gas_gwei_override: None,
            dry_run: opts.dry_run,
            skip_simulation: opts.skip_simulation,
        };
        let pool = self.rpc_pool(target.config.chain_id).await?;
        let fire_at_ms = opts.trigger_unix_ms.saturating_add(opts.offset_ms);
        let target_secs = (fire_at_ms.max(0) / 1_000) as u64;
        self.emit_log(
            "INFO",
            format!(
                "Scheduled mint '{}' at {} ({}, dry_run={}, lead={}ms, offset={}ms)",
                target.label,
                mastermint_core::format_local_datetime(target_secs),
                mastermint_core::local_tz_label(),
                opts.dry_run,
                opts.pre_sign_lead_ms,
                opts.offset_ms
            ),
        );
        let presigned = self
            .wait_and_maybe_presign(&req, &pool, fire_at_ms, opts.pre_sign_lead_ms, None)
            .await?;
        let reason = format!(
            "clock timer reached {} ({})",
            mastermint_core::format_local_datetime(target_secs),
            mastermint_core::local_tz_label()
        );
        let _ = self.events.send(EngineEvent::SnipeTriggered {
            target_id,
            reason: reason.clone(),
        });
        self.emit_log("INFO", format!("Scheduled mint triggered: {reason}"));
        if let Some(bundle) = presigned {
            self.fire_presigned_snipe(bundle).await
        } else {
            self.execute_mint(req).await
        }
    }

    pub async fn snipe_target(
        &self,
        req: MintExecutionRequest,
        max_wait: Duration,
    ) -> anyhow::Result<MintExecutionReport> {
        let target = self.get_target(req.target_id).await?;
        let pool = self.rpc_pool(target.config.chain_id).await?;
        // Pre-warm TCP/TLS connections immediately while arming sniper.
        pool.warm_connections().await;
        let deadline = tokio::time::Instant::now() + max_wait;
        let mut presigned_ready: Option<PresignedSnipeBundle> = None;

        let trigger_reason = match &target.config.trigger {
            TriggerMode::Manual => "manual trigger".to_string(),
            TriggerMode::Timestamp { unix_secs } => {
                let fire_at_ms = (*unix_secs as i64).saturating_mul(1_000);
                presigned_ready = self
                    .wait_and_maybe_presign(&req, &pool, fire_at_ms, 3_000, Some(deadline))
                    .await?;
                format!("timestamp {unix_secs} reached")
            }
            TriggerMode::BlockNumber { block } => {
                if let Some(ws_url) = pool.first_ws_url() {
                    let (mut rx, handle) = spawn_ws_stream(ws_url, false);
                    loop {
                        let remaining =
                            deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() {
                            handle.abort();
                            bail!("snipe timed out waiting for block {block}");
                        }
                        match tokio::time::timeout(remaining, rx.recv()).await {
                            Ok(Ok(WsEvent::NewHead(head))) if head.number >= *block => {
                                handle.abort();
                                break format!("ws block {} >= target {block}", head.number);
                            }
                            Ok(Ok(WsEvent::Disconnected(_))) | Ok(Err(_)) | Err(_) => {
                                handle.abort();
                                let reason = loop {
                                    let current = pool.current_block().await?;
                                    if current >= *block {
                                        break format!("block {current} >= target {block}");
                                    }
                                    if tokio::time::Instant::now() >= deadline {
                                        bail!(
                                            "snipe timed out waiting for block {block} (at {current})"
                                        );
                                    }
                                    tokio::time::sleep(Duration::from_millis(100)).await;
                                };
                                break reason;
                            }
                            _ => {}
                        }
                    }
                } else {
                    loop {
                        let current = pool.current_block().await?;
                        if current >= *block {
                            break format!("block {current} >= target {block}");
                        }
                        if tokio::time::Instant::now() >= deadline {
                            bail!("snipe timed out waiting for block {block} (at {current})");
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
            TriggerMode::ContractStateFlip {
                contract,
                call_signature,
                expected_hex,
                poll_interval_ms,
            } => {
                let calldata = encode_dynamic_calldata(call_signature, &[], None)?;
                let calldata_hex = format!("0x{}", hex::encode(calldata));
                let expected_norm = expected_hex.trim().to_ascii_lowercase();
                let interval = Duration::from_millis((*poll_interval_ms).max(25));
                loop {
                    let current = pool.eth_call(contract, &calldata_hex).await?;
                    if current.trim().to_ascii_lowercase() == expected_norm {
                        break format!("state flip matched {call_signature} == {expected_hex}");
                    }
                    if tokio::time::Instant::now() >= deadline {
                        bail!("snipe timed out waiting for state flip on {contract}");
                    }
                    tokio::time::sleep(interval).await;
                }
            }
            TriggerMode::MempoolPendingTx {
                target_contract,
                from_filter,
                selector_filter,
            } => {
                if let Some(ws_url) = pool.first_ws_url() {
                    let (mut rx, handle) = spawn_ws_stream(ws_url, true);

                    loop {
                        let remaining =
                            deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() {
                            handle.abort();
                            bail!("snipe timed out waiting for matching mempool pending tx");
                        }
                        match tokio::time::timeout(remaining, rx.recv()).await {
                            Ok(Ok(WsEvent::PendingTxHash(h))) => {
                                if let Ok(Some(tx)) = pool.transaction_by_hash(&h).await
                                    && matches_pending_tx(
                                        &tx,
                                        target_contract,
                                        from_filter.as_deref(),
                                        selector_filter.as_deref(),
                                    )
                                {
                                    handle.abort();
                                    break format!(
                                        "matching mempool pending tx seen for {target_contract}: {h}"
                                    );
                                }
                            }
                            Ok(Ok(WsEvent::NewHead(head))) => {
                                let _ = self.events.send(EngineEvent::BlockHead {
                                    chain_id: target.config.chain_id,
                                    block_number: head.number,
                                    base_fee_gwei: head.base_fee_per_gas.map(|f| f as f64 / 1e9),
                                });
                            }
                            Ok(Ok(WsEvent::Log(_))) => {}
                            Ok(Ok(WsEvent::Disconnected(err))) => {
                                handle.abort();
                                bail!("WS disconnected while sniping: {err}");
                            }
                            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                                continue;
                            }
                            _ => {
                                handle.abort();
                                bail!("snipe WS channel closed");
                            }
                        }
                    }
                } else {
                    bail!("MempoolPendingTx trigger requires a ws:// or wss:// RPC endpoint")
                }
            }
            TriggerMode::EventLog { contract, topic0 } => {
                if let Some(ws_url) = pool.first_ws_url() {
                    let (mut rx, handle) =
                        spawn_ws_logs_stream(ws_url, contract.clone(), topic0.clone());

                    loop {
                        let remaining =
                            deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() {
                            handle.abort();
                            bail!("snipe timed out waiting for event log on {contract}");
                        }
                        match tokio::time::timeout(remaining, rx.recv()).await {
                            Ok(Ok(WsEvent::Log(log))) => {
                                handle.abort();
                                let tx_h = log
                                    .get("transactionHash")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("unknown");
                                break format!(
                                    "event log matched on {contract} (topic0={topic0}, tx={tx_h})"
                                );
                            }
                            Ok(Ok(WsEvent::Disconnected(err))) => {
                                handle.abort();
                                bail!("WS disconnected while waiting for event log: {err}");
                            }
                            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                                continue;
                            }
                            Ok(Ok(_)) => {}
                            _ => {
                                handle.abort();
                                bail!("snipe WS logs channel closed");
                            }
                        }
                    }
                } else {
                    bail!("EventLog trigger requires a ws:// or wss:// RPC endpoint")
                }
            }
        };

        let _ = self.events.send(EngineEvent::SnipeTriggered {
            target_id: req.target_id,
            reason: trigger_reason.clone(),
        });
        self.emit_log("INFO", format!("Snipe triggered: {trigger_reason}"));
        if let Some(bundle) = presigned_ready {
            self.fire_presigned_snipe(bundle).await
        } else {
            self.execute_mint(req).await
        }
    }

    /// Artemis-style (`Collector -> Strategy -> Executor`) mempool auto-backrun engine.
    /// Watches pending transactions targeting the NFT contract for deployer sale-activation calls
    /// (`flipSaleState()`, `setSaleActive(true)`, `updatePublicDrop(...)`, `unpause()`, etc.)
    /// via WebSocket pending stream (or HTTP pending-block polling fallback), then immediately
    /// dispatches our mint right behind the activation tx in the same block.
    pub async fn backrun_mempool(&self, req: BackrunRequest) -> anyhow::Result<BackrunReport> {
        use mempool::artemis::{BackrunAction, FlipSaleBackrunStrategy, MempoolEvent, Strategy};
        use mempool::{HttpPendingTxSource, PendingTransaction, PendingTxSource};

        let target = self.get_target(req.target_id).await?;
        let pool = self.rpc_pool(target.config.chain_id).await?;
        let strategy = FlipSaleBackrunStrategy::new(
            vec![target.config.contract_address.clone()],
            req.deployer_filter.clone(),
            req.custom_selectors.clone(),
            3_000_000_000,
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(req.max_wait_secs.max(1));
        self.emit_log(
            "INFO",
            format!(
                "Artemis Backrun armed on {} ({} activation selector(s), wait={}s, dry_run={})",
                target.config.contract_address,
                strategy.selectors.len(),
                req.max_wait_secs,
                req.dry_run
            ),
        );

        let matched_action: BackrunAction = if let Some(ws_url) = pool.first_ws_url() {
            let (mut rx, handle) = spawn_ws_stream(ws_url, true);
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    handle.abort();
                    bail!("Artemis backrun timed out waiting for activation tx in WS mempool");
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(WsEvent::PendingTxHash(h))) => {
                        if let Ok(Some(tx)) = pool.transaction_by_hash(&h).await {
                            let pending = PendingTransaction {
                                hash: h,
                                from: tx
                                    .get("from")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                                to: tx
                                    .get("to")
                                    .and_then(|v| v.as_str())
                                    .map(ToString::to_string),
                                value: tx
                                    .get("value")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("0x0")
                                    .to_string(),
                                input: tx
                                    .get("input")
                                    .or_else(|| tx.get("data"))
                                    .and_then(|v| v.as_str())
                                    .map(ToString::to_string),
                                gas_price: tx
                                    .get("maxFeePerGas")
                                    .or_else(|| tx.get("gasPrice"))
                                    .and_then(|v| v.as_str())
                                    .map(ToString::to_string),
                                nonce: tx
                                    .get("nonce")
                                    .and_then(|v| v.as_str())
                                    .and_then(|s| {
                                        u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()
                                    })
                                    .unwrap_or(0),
                            };
                            if let Some(mut action) =
                                strategy.process_event(MempoolEvent::PendingTx(pending))
                            {
                                action.target_block =
                                    pool.current_block().await.ok().map(|b| b + 1);
                                handle.abort();
                                break action;
                            }
                        }
                    }
                    Ok(Ok(WsEvent::Disconnected(err))) => {
                        handle.abort();
                        bail!("WS mempool disconnected during Artemis backrun: {err}");
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Ok(_)) => {}
                    _ => {
                        handle.abort();
                        bail!("WS mempool channel closed during Artemis backrun");
                    }
                }
            }
        } else {
            let http_url = pool
                .endpoints()
                .first()
                .map(|ep| ep.http_url.clone())
                .ok_or_else(|| {
                    anyhow!(
                        "no RPC endpoints configured for chain {}",
                        target.config.chain_id
                    )
                })?;
            let source = HttpPendingTxSource::new(&http_url)?;
            let poll_interval = Duration::from_millis(req.poll_interval_ms.max(200));
            let mut seen = std::collections::HashSet::new();
            'poll: loop {
                if tokio::time::Instant::now() >= deadline {
                    bail!(
                        "Artemis backrun timed out waiting for activation tx via HTTP pending poll"
                    );
                }
                if let Ok(txs) = source.pending_transactions().await {
                    for tx in txs {
                        if !seen.insert(tx.hash.clone()) {
                            continue;
                        }
                        if let Some(mut action) =
                            strategy.process_event(MempoolEvent::PendingTx(tx))
                        {
                            action.target_block = pool.current_block().await.ok().map(|b| b + 1);
                            break 'poll action;
                        }
                    }
                }
                tokio::time::sleep(poll_interval).await;
            }
        };

        let reason = format!(
            "Artemis Backrun matched `{}` ({}) in pending tx {}",
            matched_action.matched_label,
            matched_action.matched_selector,
            matched_action.trigger_tx_hash
        );
        let _ = self.events.send(EngineEvent::SnipeTriggered {
            target_id: req.target_id,
            reason: reason.clone(),
        });
        self.emit_log("INFO", reason);

        let mev_override =
            if req.prefer_private_bundle && matches!(target.config.chain_id, 1 | 11155111) {
                Some(MevMode::PrivateBundle)
            } else {
                None
            };

        let mint_req = MintExecutionRequest {
            target_id: req.target_id,
            wallet_group: req.wallet_group,
            wallet_addresses: Vec::new(),
            mev_mode_override: mev_override,
            max_gas_gwei_override: None,
            dry_run: req.dry_run,
            skip_simulation: true, // State isn't flipped on latest block yet; we're backrunning the pending flip tx!
        };

        let mint_report = if req.only_eligible {
            self.execute_mint_eligible_only(mint_req, req.allowlist_path.as_deref())
                .await?
        } else {
            self.execute_mint(mint_req).await?
        };

        Ok(BackrunReport {
            action: matched_action,
            mint_report,
        })
    }

    // ---- Solana Candy Machine v3 / Core + Jito Bundle ----

    pub async fn solana_inspect_candy_machine(
        &self,
        rpc_url: Option<&str>,
        candy_machine: &str,
    ) -> anyhow::Result<solana_mint::CandyMachineInfo> {
        let url = rpc_url
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(solana_mint::DEFAULT_SOLANA_MAINNET_RPC);
        let client = solana_mint::SolanaClient::new(url);
        let info = client.inspect_candy_machine(candy_machine).await?;
        self.emit_log(
            "INFO",
            format!(
                "Solana CM {} [{}]: {}/{} minted (remaining {}, guard={})",
                info.address,
                info.standard,
                info.items_redeemed,
                info.items_available,
                info.remaining,
                info.has_candy_guard
            ),
        );
        Ok(info)
    }

    pub async fn solana_mint(
        &self,
        secret_key: &str,
        req: solana_mint::SolanaMintRequest,
    ) -> anyhow::Result<solana_mint::SolanaMintOutcome> {
        if !req.dry_run {
            let settings = self.storage.load_settings().await?;
            if !settings.safety.allow_live_execution {
                bail!(
                    "Live Solana execution blocked: enable `allow_live_execution` in RPC & Safety first"
                );
            }
        }
        let keypair = solana_mint::SolanaKeypair::from_any(secret_key)?;
        let rpc_url = if req.rpc_url.trim().is_empty() {
            solana_mint::DEFAULT_SOLANA_MAINNET_RPC.to_string()
        } else {
            req.rpc_url.clone()
        };
        let jito_url = req
            .jito_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| solana_mint::JITO_MAINNET_BLOCK_ENGINE.to_string());
        let client = solana_mint::SolanaClient::with_jito(rpc_url, jito_url);
        let outcome = client.mint_candy_machine(&keypair, &req).await?;
        self.emit_log(
            if outcome.error.is_none() {
                "INFO"
            } else {
                "ERROR"
            },
            format!(
                "Solana {} mint {} via {}: sig={} nft={} err={:?}",
                if outcome.dry_run { "DRY-RUN" } else { "LIVE" },
                outcome.candy_machine,
                if outcome.routed_via_jito {
                    "Jito Bundle"
                } else {
                    "RPC"
                },
                outcome.signature,
                outcome.nft_mint,
                outcome.error
            ),
        );
        Ok(outcome)
    }

    // ---- Bitcoin Ordinals, BRC-20 & Runes (Taproot Commit-Reveal + Mempool.space) ----

    pub async fn btc_recommended_fees(
        &self,
        network: btc_ordinals::BtcNetwork,
        custom_api: Option<&str>,
    ) -> anyhow::Result<btc_ordinals::FeeRates> {
        let client = match custom_api.filter(|s| !s.trim().is_empty()) {
            Some(url) => btc_ordinals::MempoolSpaceClient::new(url),
            None => btc_ordinals::MempoolSpaceClient::for_network(network),
        };
        client.recommended_fees().await
    }

    pub async fn btc_fetch_utxos(
        &self,
        address: &str,
        network: btc_ordinals::BtcNetwork,
        custom_api: Option<&str>,
    ) -> anyhow::Result<Vec<btc_ordinals::Utxo>> {
        let client = match custom_api.filter(|s| !s.trim().is_empty()) {
            Some(url) => btc_ordinals::MempoolSpaceClient::new(url),
            None => btc_ordinals::MempoolSpaceClient::for_network(network),
        };
        client.fetch_utxos(address).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn btc_inscribe(
        &self,
        secret_key: &str,
        network: btc_ordinals::BtcNetwork,
        custom_api: Option<&str>,
        recipient: Option<&str>,
        payload: btc_ordinals::InscriptionPayload,
        fee_rate_sat_vb: Option<u64>,
        postage_sats: u64,
        dry_run: bool,
    ) -> anyhow::Result<BtcExecutionOutcome> {
        if !dry_run {
            let settings = self.storage.load_settings().await?;
            if !settings.safety.allow_live_execution {
                bail!(
                    "Live Bitcoin broadcast blocked: enable `allow_live_execution` in RPC & Safety first"
                );
            }
        }
        let wallet = btc_ordinals::BtcWallet::from_secret(secret_key, network)?;
        let client = match custom_api.filter(|s| !s.trim().is_empty()) {
            Some(url) => btc_ordinals::MempoolSpaceClient::new(url),
            None => btc_ordinals::MempoolSpaceClient::for_network(network),
        };
        let fee_rate = match fee_rate_sat_vb {
            Some(r) if r > 0 => r,
            _ => client.recommended_fees().await?.fastest_fee,
        };
        let utxos = client.fetch_utxos(&wallet.address_string()).await?;
        let plan = btc_ordinals::build_commit_and_reveal_txs(
            &wallet,
            &utxos,
            recipient,
            &payload,
            fee_rate,
            postage_sats,
        )?;

        let (broadcast_commit_txid, broadcast_reveal_txid) = if dry_run {
            (None, None)
        } else {
            let c_id = client.broadcast_tx(&plan.commit_tx_hex).await?;
            let r_id = client.broadcast_tx(&plan.reveal_tx_hex).await?;
            (Some(c_id), Some(r_id))
        };

        self.emit_log(
            "INFO",
            format!(
                "BTC Ordinals {} inscription {} ({} sat/vB, total fee {} sats)",
                if dry_run { "DRY-RUN" } else { "LIVE" },
                plan.inscription_id,
                plan.fee_rate_sat_vb,
                plan.total_fee_sats
            ),
        );

        Ok(BtcExecutionOutcome {
            dry_run,
            wallet_address: wallet.address_string(),
            plan,
            broadcast_commit_txid,
            broadcast_reveal_txid,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn btc_mint_rune(
        &self,
        secret_key: &str,
        network: btc_ordinals::BtcNetwork,
        custom_api: Option<&str>,
        recipient: Option<&str>,
        rune_block: u64,
        rune_tx: u32,
        fee_rate_sat_vb: Option<u64>,
        postage_sats: u64,
        dry_run: bool,
    ) -> anyhow::Result<BtcRuneOutcome> {
        if !dry_run {
            let settings = self.storage.load_settings().await?;
            if !settings.safety.allow_live_execution {
                bail!(
                    "Live Bitcoin Rune mint blocked: enable `allow_live_execution` in RPC & Safety first"
                );
            }
        }
        let wallet = btc_ordinals::BtcWallet::from_secret(secret_key, network)?;
        let client = match custom_api.filter(|s| !s.trim().is_empty()) {
            Some(url) => btc_ordinals::MempoolSpaceClient::new(url),
            None => btc_ordinals::MempoolSpaceClient::for_network(network),
        };
        let fee_rate = match fee_rate_sat_vb {
            Some(r) if r > 0 => r,
            _ => client.recommended_fees().await?.fastest_fee,
        };
        let utxos = client.fetch_utxos(&wallet.address_string()).await?;
        let plan = btc_ordinals::build_rune_mint_tx(
            &wallet,
            &utxos,
            recipient,
            rune_block,
            rune_tx,
            fee_rate,
            postage_sats,
        )?;
        let broadcast_txid = if dry_run {
            None
        } else {
            Some(client.broadcast_tx(&plan.tx_hex).await?)
        };
        self.emit_log(
            "INFO",
            format!(
                "BTC Rune {} mint {} txid={} ({} sat/vB, fee {} sats)",
                if dry_run { "DRY-RUN" } else { "LIVE" },
                plan.rune_id,
                plan.txid,
                plan.fee_rate_sat_vb,
                plan.fee_sats
            ),
        );
        Ok(BtcRuneOutcome {
            dry_run,
            wallet_address: wallet.address_string(),
            plan,
            broadcast_txid,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn btc_split_utxos(
        &self,
        secret_key: &str,
        network: btc_ordinals::BtcNetwork,
        custom_api: Option<&str>,
        split_count: usize,
        amount_each_sats: u64,
        fee_rate_sat_vb: Option<u64>,
        dry_run: bool,
    ) -> anyhow::Result<BtcSplitOutcome> {
        if !dry_run {
            let settings = self.storage.load_settings().await?;
            if !settings.safety.allow_live_execution {
                bail!(
                    "Live Bitcoin UTXO split blocked: enable `allow_live_execution` in RPC & Safety first"
                );
            }
        }
        let wallet = btc_ordinals::BtcWallet::from_secret(secret_key, network)?;
        let client = match custom_api.filter(|s| !s.trim().is_empty()) {
            Some(url) => btc_ordinals::MempoolSpaceClient::new(url),
            None => btc_ordinals::MempoolSpaceClient::for_network(network),
        };
        let fee_rate = match fee_rate_sat_vb {
            Some(r) if r > 0 => r,
            _ => client.recommended_fees().await?.fastest_fee,
        };
        let utxos = client.fetch_utxos(&wallet.address_string()).await?;
        let plan = btc_ordinals::build_utxo_split_tx(
            &wallet,
            &utxos,
            split_count,
            amount_each_sats,
            fee_rate,
        )?;
        let broadcast_txid = if dry_run {
            None
        } else {
            Some(client.broadcast_tx(&plan.tx_hex).await?)
        };
        Ok(BtcSplitOutcome {
            dry_run,
            wallet_address: wallet.address_string(),
            plan,
            broadcast_txid,
        })
    }

    // ---- Contract Security / Honeypot Guard ----

    pub async fn audit_contract(
        &self,
        chain_id: u64,
        contract: &str,
    ) -> anyhow::Result<detection::security::ContractSecurityReport> {
        let pool = self.rpc_pool(chain_id).await?;
        let report = self.detect(contract, chain_id).await.ok();
        let abi = report.as_ref().and_then(|r| r.abi.as_ref());
        let sec = detection::security::audit_contract(contract, abi, &pool).await;
        self.emit_log(
            if sec.risk_score >= 41 { "WARN" } else { "INFO" },
            format!(
                "Security Audit {}: {} (score {}/100, {} finding(s))",
                sec.contract,
                sec.verdict,
                sec.risk_score,
                sec.findings.len()
            ),
        );
        Ok(sec)
    }

    pub async fn check_nft_transferability(
        &self,
        chain_id: u64,
        contract: &str,
        owner: &str,
        receiver: &str,
        token_id: u128,
    ) -> anyhow::Result<SimulationOutcome> {
        let pool = self.rpc_pool(chain_id).await?;
        Ok(Simulator::check_erc721_transferability(
            &pool, chain_id, contract, owner, receiver, token_id,
        )
        .await)
    }

    // ---- Post-Mint Auto-Consolidate (NFT Sweep ERC-721 / ERC-1155) ----

    pub async fn sweep_nfts(&self, req: NftSweepRequest) -> anyhow::Result<NftSweepReport> {
        let settings = self.storage.load_settings().await?;
        if !req.dry_run && !settings.safety.allow_live_execution {
            bail!("Live NFT sweep blocked: enable `allow_live_execution` in RPC & Safety first");
        }
        let dest = req.destination.trim().to_ascii_lowercase();
        if !dest.starts_with("0x") || dest.len() != 42 {
            bail!("invalid destination EVM address `{}`", req.destination);
        }
        let contract = req.contract_address.trim().to_ascii_lowercase();
        let is_1155 = req.standard.trim().eq_ignore_ascii_case("erc1155");

        let pool = self.rpc_pool(req.chain_id).await?;
        let quote = self.quote_gas(req.chain_id, &GasStrategy::Standard).await?;
        if quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }

        // Gather candidate signers from vault (group or all)
        let signers: Vec<Signer> =
            match req.wallet_group.as_deref().filter(|g| !g.trim().is_empty()) {
                Some(group) => self.get_group_signers(group, req.chain_id).await?,
                None => {
                    let metas = self.list_wallets().await?;
                    let mut out = Vec::new();
                    for m in metas {
                        if let Ok(s) = self.get_signer(&m.address, req.chain_id).await {
                            out.push(s);
                        }
                    }
                    out
                }
            };
        if signers.is_empty() {
            bail!("no unlocked wallets available in Vault for NFT sweep");
        }

        // Build list of (signer_idx, token_id, amount) to sweep
        let mut plan: Vec<(usize, u128, u128)> = Vec::new();
        let dest_clean = dest.trim_start_matches("0x");

        if req.token_ids.is_empty() {
            // Auto-discover from confirmed local TxRecords matching this contract & chain
            let targets = self.list_targets().await.unwrap_or_default();
            let matching_target_ids: std::collections::HashSet<Uuid> = targets
                .into_iter()
                .filter(|t| {
                    t.config.chain_id == req.chain_id
                        && t.config.contract_address.eq_ignore_ascii_case(&contract)
                })
                .map(|t| t.id)
                .collect();
            if !matching_target_ids.is_empty() {
                let txs = self.storage.list_txs(500).await.unwrap_or_default();
                let mut dedup = std::collections::HashSet::new();
                for tx in txs {
                    if tx.chain_id != req.chain_id {
                        continue;
                    }
                    if tx
                        .target_id
                        .is_none_or(|tid| !matching_target_ids.contains(&tid))
                    {
                        continue;
                    }
                    let Some(s_idx) = signers
                        .iter()
                        .position(|s| s.address().eq_ignore_ascii_case(&tx.wallet_address))
                    else {
                        continue;
                    };
                    if signers[s_idx].address().eq_ignore_ascii_case(&dest) {
                        continue;
                    }
                    let addr_clean = signers[s_idx]
                        .address()
                        .trim_start_matches("0x")
                        .to_ascii_lowercase();
                    for tid_str in &tx.minted_token_ids {
                        if let Ok(tid) = tid_str.trim().parse::<u128>()
                            && dedup.insert((s_idx, tid))
                        {
                            let qty = if !is_1155 {
                                1
                            } else if req.erc1155_amount > 0 {
                                req.erc1155_amount
                            } else {
                                // Query ERC-1155 balanceOf(address,uint256) (0x00fdd58e)
                                let call = format!("0x00fdd58e{addr_clean:0>64}{tid:064x}");
                                match pool.eth_call(&contract, &call).await {
                                    Ok(raw) => {
                                        let body = raw.trim().trim_start_matches("0x");
                                        if body.len() >= 64 {
                                            u128::from_str_radix(&body[32..64], 16).unwrap_or(0)
                                        } else {
                                            0
                                        }
                                    }
                                    Err(_) => 0,
                                }
                            };
                            if qty > 0 {
                                plan.push((s_idx, tid, qty));
                            }
                        }
                    }
                }
            }
        } else if !is_1155 {
            // ERC-721: call ownerOf(uint256) (0x6352211e) for each requested token ID
            for &tid in &req.token_ids {
                let call = format!("0x6352211e{tid:064x}");
                if let Ok(raw) = pool.eth_call(&contract, &call).await {
                    let body = raw.trim().trim_start_matches("0x");
                    if body.len() >= 64 {
                        let owner = format!("0x{}", &body[24..64]).to_ascii_lowercase();
                        if owner != dest
                            && let Some(s_idx) = signers
                                .iter()
                                .position(|s| s.address().eq_ignore_ascii_case(&owner))
                        {
                            plan.push((s_idx, tid, 1));
                        }
                    }
                }
            }
        } else {
            // ERC-1155: call balanceOf(address,uint256) (0x00fdd58e) for each (wallet, token_id)
            for (s_idx, signer) in signers.iter().enumerate() {
                if signer.address().eq_ignore_ascii_case(&dest) {
                    continue;
                }
                let addr_clean = signer
                    .address()
                    .trim_start_matches("0x")
                    .to_ascii_lowercase();
                for &tid in &req.token_ids {
                    let call = format!("0x00fdd58e{addr_clean:0>64}{tid:064x}");
                    if let Ok(raw) = pool.eth_call(&contract, &call).await {
                        let body = raw.trim().trim_start_matches("0x");
                        if body.len() >= 64
                            && let Ok(bal) = u128::from_str_radix(&body[32..64], 16)
                            && bal > 0
                        {
                            let qty = if req.erc1155_amount > 0 {
                                req.erc1155_amount.min(bal)
                            } else {
                                bal
                            };
                            plan.push((s_idx, tid, qty));
                        }
                    }
                }
            }
        }

        let mut items = Vec::with_capacity(plan.len());
        let mut transferred = 0usize;
        let mut failed = 0usize;
        let mut wallet_nonces: std::collections::HashMap<usize, u64> =
            std::collections::HashMap::new();

        for (s_idx, tid, amt) in &plan {
            let signer = &signers[*s_idx];
            let from_addr = signer.address().to_ascii_lowercase();
            let from_clean = from_addr.trim_start_matches("0x");

            // Encode ERC-721 safeTransferFrom(from, to, tokenId) or ERC-1155 safeTransferFrom(from, to, id, amount, "")
            let calldata_hex = if !is_1155 {
                format!("0x42842e0e{from_clean:0>64}{dest_clean:0>64}{tid:064x}")
            } else {
                // bytes offset = 0xa0 (5 words), bytes length = 0
                format!(
                    "0xf242432a{from_clean:0>64}{dest_clean:0>64}{tid:064x}{amt:064x}{:064x}{:064x}",
                    160u64, 0u64
                )
            };

            let sim = Simulator::simulate_via_rpc(
                &pool,
                &SimulationRequest {
                    chain_id: req.chain_id,
                    from: from_addr.clone(),
                    to: contract.clone(),
                    calldata_hex: calldata_hex.clone(),
                    value_wei: 0,
                    gas_limit: Some(180_000),
                    gas_buffer_pct: 20,
                },
            )
            .await;

            if !sim.success {
                failed += 1;
                items.push(NftSweepItem {
                    from_wallet: from_addr,
                    token_id: tid.to_string(),
                    amount: *amt,
                    tx_hash: None,
                    simulated_ok: false,
                    error: sim
                        .revert_reason
                        .map(|r| humanize_revert_reason(&r))
                        .or_else(|| Some("Transfer simulation reverted".to_string())),
                });
                continue;
            }

            if req.dry_run {
                transferred += 1;
                items.push(NftSweepItem {
                    from_wallet: from_addr,
                    token_id: tid.to_string(),
                    amount: *amt,
                    tx_hash: Some(format!("DRY_RUN:sweep-token-{tid}")),
                    simulated_ok: true,
                    error: None,
                });
                continue;
            }

            let nonce = match wallet_nonces.get(s_idx).copied() {
                Some(n) => n,
                None => match pool.transaction_count(&from_addr).await {
                    Ok(n) => n,
                    Err(err) => {
                        failed += 1;
                        items.push(NftSweepItem {
                            from_wallet: from_addr,
                            token_id: tid.to_string(),
                            amount: *amt,
                            tx_hash: None,
                            simulated_ok: true,
                            error: Some(format!("failed to fetch nonce: {err}")),
                        });
                        continue;
                    }
                },
            };

            let calldata_bytes = hex::decode(calldata_hex.trim_start_matches("0x"))?;
            let gas_limit = sim.recommended_gas_limit.max(95_000);
            match signer.sign_eip1559(
                nonce,
                quote.max_priority_fee_per_gas_wei,
                quote.max_fee_per_gas_wei,
                gas_limit,
                Some(&contract),
                0,
                &calldata_bytes,
                &[],
            ) {
                Ok(signed) => match pool.broadcast_raw_tx_hedged(&signed.raw_tx).await {
                    Ok(hash) => {
                        wallet_nonces.insert(*s_idx, nonce + 1);
                        transferred += 1;
                        items.push(NftSweepItem {
                            from_wallet: from_addr,
                            token_id: tid.to_string(),
                            amount: *amt,
                            tx_hash: Some(hash),
                            simulated_ok: true,
                            error: None,
                        });
                    }
                    Err(err) => {
                        failed += 1;
                        items.push(NftSweepItem {
                            from_wallet: from_addr,
                            token_id: tid.to_string(),
                            amount: *amt,
                            tx_hash: None,
                            simulated_ok: true,
                            error: Some(err.to_string()),
                        });
                    }
                },
                Err(err) => {
                    failed += 1;
                    items.push(NftSweepItem {
                        from_wallet: from_addr,
                        token_id: tid.to_string(),
                        amount: *amt,
                        tx_hash: None,
                        simulated_ok: true,
                        error: Some(err.to_string()),
                    });
                }
            }
        }

        self.emit_log(
            "INFO",
            format!(
                "NFT Sweep ({}, dry_run={}): found {} token(s), transferred {}, failed {} -> {}",
                req.standard,
                req.dry_run,
                plan.len(),
                transferred,
                failed,
                dest
            ),
        );

        Ok(NftSweepReport {
            chain_id: req.chain_id,
            contract_address: contract,
            destination: dest,
            standard: req.standard,
            dry_run: req.dry_run,
            total_found: plan.len(),
            transferred,
            failed,
            items,
        })
    }

    // ---- Seaport 1.6 Auto-Listing & Instant Floor / Best Offer ----

    pub async fn market_stats(
        &self,
        slug_or_contract: &str,
        chain_id: u64,
    ) -> anyhow::Result<seaport::MarketStats> {
        let settings = self.storage.load_settings().await?;
        let client = seaport::SeaportMarketClient::new(settings.opensea_api_key);
        let stats = client
            .fetch_market_stats(slug_or_contract, chain_id)
            .await?;
        self.emit_log(
            "INFO",
            format!(
                "Market Stats {} [{}]: floor={:?} ETH | best_offer={:?} WETH",
                stats.query, stats.source, stats.floor_price_eth, stats.best_offer_weth
            ),
        );
        Ok(stats)
    }

    pub async fn create_seaport_listing(
        &self,
        wallet_address: &str,
        req: seaport::ListingBuildRequest,
        dry_run: bool,
    ) -> anyhow::Result<seaport::SignedSeaportListing> {
        let settings = self.storage.load_settings().await?;
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Live Seaport listing blocked: enable `allow_live_execution` in RPC & Safety first"
            );
        }
        let signer = self.get_signer(wallet_address, req.chain_id).await?;
        let mut listing = seaport::build_and_sign_listing(&signer, &req, dry_run)?;
        if !dry_run {
            let client = seaport::SeaportMarketClient::new(settings.opensea_api_key);
            let order_hash = client.submit_listing(&listing).await?;
            listing.submitted_order_hash = Some(order_hash);
        }
        self.emit_log(
            "INFO",
            format!(
                "Seaport 1.6 {} Listing token #{} @ {:.4} ETH (net {:.4} ETH, order={})",
                if dry_run { "DRY-RUN" } else { "LIVE" },
                req.token_id,
                listing.profit_estimate.listing_price_eth,
                listing.profit_estimate.seller_net_eth,
                listing.order_hash
            ),
        );
        Ok(listing)
    }

    // ---- Metadata Reveal Watcher & Statistical / OpenRarity Ranker ----

    pub async fn check_reveal_status(
        &self,
        chain_id: u64,
        contract: &str,
        sample_token_id: u64,
        ipfs_gateway: Option<&str>,
        previous_uri_sha256: Option<&str>,
    ) -> anyhow::Result<rarity::RevealSnapshot> {
        let pool = self.rpc_pool(chain_id).await?;
        let snap = rarity::check_reveal_status(
            &pool,
            contract,
            sample_token_id,
            ipfs_gateway,
            previous_uri_sha256,
        )
        .await?;
        self.emit_log(
            "INFO",
            format!(
                "Reveal Watch {} #{}: {} (traits={})",
                snap.contract, snap.sample_token_id, snap.reveal_reason, snap.trait_count
            ),
        );
        Ok(snap)
    }

    pub async fn rank_collection_rarity(
        &self,
        chain_id: u64,
        contract: &str,
        start_id: u64,
        end_id: u64,
        ipfs_gateway: Option<&str>,
    ) -> anyhow::Result<rarity::RarityReport> {
        let pool = Arc::new(self.rpc_pool(chain_id).await?);
        // Cross-reference owned minted token IDs from local Tx history
        let targets = self.list_targets().await.unwrap_or_default();
        let target_ids: std::collections::HashSet<Uuid> = targets
            .into_iter()
            .filter(|t| {
                t.config.chain_id == chain_id
                    && t.config.contract_address.eq_ignore_ascii_case(contract)
            })
            .map(|t| t.id)
            .collect();
        let mut owned_ids = Vec::new();
        if !target_ids.is_empty()
            && let Ok(txs) = self.storage.list_txs(500).await
        {
            for tx in txs {
                if tx.chain_id == chain_id
                    && tx.target_id.is_some_and(|id| target_ids.contains(&id))
                {
                    for s in &tx.minted_token_ids {
                        if let Ok(id) = s.trim().parse::<u64>() {
                            owned_ids.push(id);
                        }
                    }
                }
            }
        }
        let report = rarity::fetch_and_rank_range(
            pool,
            contract,
            start_id,
            end_id,
            12,
            ipfs_gateway,
            &owned_ids,
        )
        .await?;
        self.emit_log(
            "INFO",
            format!(
                "Rarity Ranker {}: indexed {} tokens, {} unique traits, {} owned",
                report.contract,
                report.total_indexed,
                report.unique_traits,
                report.owned_tokens.len()
            ),
        );
        Ok(report)
    }

    // ---- NFT Approval & Revoke Manager (ERC-721 / ERC-1155 setApprovalForAll) ----

    pub async fn scan_nft_approvals(
        &self,
        chain_id: u64,
        contract: &str,
        wallet_group: Option<&str>,
        custom_operator: Option<&str>,
    ) -> anyhow::Result<ApprovalMatrixReport> {
        let pool = self.rpc_pool(chain_id).await?;
        let mut wallets = self.list_wallets().await?;
        if let Some(group) = wallet_group.filter(|g| !g.trim().is_empty()) {
            wallets.retain(|w| w.group_name.eq_ignore_ascii_case(group));
        }
        let mut operators: Vec<(String, String)> = vec![
            (
                "OpenSea Seaport Conduit".to_string(),
                OPENSEA_CONDUIT_ADDRESS.to_string(),
            ),
            (
                "Seaport 1.6 Direct".to_string(),
                seaport::SEAPORT_1_6_ADDRESS.to_string(),
            ),
            (
                "Blur Delegate".to_string(),
                BLUR_EXECUTION_DELEGATE.to_string(),
            ),
        ];
        if let Some(op) = custom_operator.filter(|s| !s.trim().is_empty()) {
            operators.push((
                "Custom Operator".to_string(),
                op.trim().to_ascii_lowercase(),
            ));
        }

        let mut entries = Vec::with_capacity(wallets.len() * operators.len());
        let mut active_approvals = 0usize;
        for w in &wallets {
            let owner_clean = w
                .address
                .trim()
                .trim_start_matches("0x")
                .to_ascii_lowercase();
            for (op_name, op_addr) in &operators {
                let op_clean = op_addr.trim().trim_start_matches("0x").to_ascii_lowercase();
                // isApprovedForAll(address,address) selector = 0xe985e9c5
                let calldata = format!("0xe985e9c5{owner_clean:0>64}{op_clean:0>64}");
                let approved = pool
                    .eth_call(contract, &calldata)
                    .await
                    .ok()
                    .and_then(|raw| {
                        let body = raw.trim().trim_start_matches("0x");
                        (body.len() >= 64)
                            .then(|| u8::from_str_radix(&body[62..64], 16).unwrap_or(0) != 0)
                    })
                    .unwrap_or(false);
                if approved {
                    active_approvals += 1;
                }
                entries.push(ApprovalStatusEntry {
                    wallet: w.address.clone(),
                    wallet_label: w.label.clone(),
                    operator_name: op_name.clone(),
                    operator_address: op_addr.clone(),
                    approved,
                });
            }
        }

        Ok(ApprovalMatrixReport {
            chain_id,
            contract_address: contract.trim().to_ascii_lowercase(),
            total_checked: entries.len(),
            active_approvals,
            entries,
        })
    }

    pub async fn set_nft_approval(
        &self,
        chain_id: u64,
        contract: &str,
        operator: &str,
        approved: bool,
        wallet_group: Option<&str>,
        dry_run: bool,
    ) -> anyhow::Result<ApprovalActionReport> {
        let settings = self.storage.load_settings().await?;
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Live approval/revoke blocked: enable `allow_live_execution` in RPC & Safety first"
            );
        }
        let op_addr = match operator.trim().to_ascii_lowercase().as_str() {
            "opensea" | "seaport" | "conduit" => OPENSEA_CONDUIT_ADDRESS.to_string(),
            "seaport16" => seaport::SEAPORT_1_6_ADDRESS.to_string(),
            "blur" => BLUR_EXECUTION_DELEGATE.to_string(),
            other => other.to_string(),
        };
        if !op_addr.starts_with("0x") || op_addr.len() != 42 {
            bail!("invalid operator address `{operator}`");
        }
        let contract_lc = contract.trim().to_ascii_lowercase();
        let pool = self.rpc_pool(chain_id).await?;
        let quote = self.quote_gas(chain_id, &GasStrategy::Standard).await?;
        if quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }

        let signers: Vec<Signer> = match wallet_group.filter(|g| !g.trim().is_empty()) {
            Some(group) => self.get_group_signers(group, chain_id).await?,
            None => {
                let metas = self.list_wallets().await?;
                let mut out = Vec::new();
                for m in metas {
                    if let Ok(s) = self.get_signer(&m.address, chain_id).await {
                        out.push(s);
                    }
                }
                out
            }
        };
        if signers.is_empty() {
            bail!("no unlocked wallets available in Vault");
        }

        // setApprovalForAll(address,bool) selector = 0xa22cb465
        let op_clean = op_addr.trim_start_matches("0x");
        let flag_word = if approved { 1u64 } else { 0u64 };
        let calldata_hex = format!("0xa22cb465{op_clean:0>64}{flag_word:064x}");
        let calldata_bytes = hex::decode(calldata_hex.trim_start_matches("0x"))?;

        let mut items = Vec::with_capacity(signers.len());
        let mut succeeded = 0usize;
        let mut failed = 0usize;

        for signer in signers {
            let from = signer.address().to_ascii_lowercase();
            let sim = Simulator::simulate_via_rpc(
                &pool,
                &SimulationRequest {
                    chain_id,
                    from: from.clone(),
                    to: contract_lc.clone(),
                    calldata_hex: calldata_hex.clone(),
                    value_wei: 0,
                    gas_limit: Some(100_000),
                    gas_buffer_pct: 20,
                },
            )
            .await;

            if !sim.success {
                failed += 1;
                items.push(ApprovalActionItem {
                    wallet: from,
                    operator: op_addr.clone(),
                    approved,
                    tx_hash: None,
                    error: sim
                        .revert_reason
                        .map(|r| humanize_revert_reason(&r))
                        .or_else(|| Some("setApprovalForAll simulation reverted".to_string())),
                });
                continue;
            }

            if dry_run {
                succeeded += 1;
                items.push(ApprovalActionItem {
                    wallet: from,
                    operator: op_addr.clone(),
                    approved,
                    tx_hash: Some(format!(
                        "DRY_RUN:{}:{}",
                        if approved { "approve" } else { "revoke" },
                        op_addr
                    )),
                    error: None,
                });
                continue;
            }

            let nonce = match pool.transaction_count(&from).await {
                Ok(n) => n,
                Err(e) => {
                    failed += 1;
                    items.push(ApprovalActionItem {
                        wallet: from,
                        operator: op_addr.clone(),
                        approved,
                        tx_hash: None,
                        error: Some(format!("failed to fetch nonce: {e}")),
                    });
                    continue;
                }
            };
            let gas_limit = sim.recommended_gas_limit.max(65_000);
            match signer.sign_eip1559(
                nonce,
                quote.max_priority_fee_per_gas_wei,
                quote.max_fee_per_gas_wei,
                gas_limit,
                Some(&contract_lc),
                0,
                &calldata_bytes,
                &[],
            ) {
                Ok(signed) => match pool.broadcast_raw_tx_hedged(&signed.raw_tx).await {
                    Ok(hash) => {
                        succeeded += 1;
                        items.push(ApprovalActionItem {
                            wallet: from,
                            operator: op_addr.clone(),
                            approved,
                            tx_hash: Some(hash),
                            error: None,
                        });
                    }
                    Err(e) => {
                        failed += 1;
                        items.push(ApprovalActionItem {
                            wallet: from,
                            operator: op_addr.clone(),
                            approved,
                            tx_hash: None,
                            error: Some(e.to_string()),
                        });
                    }
                },
                Err(e) => {
                    failed += 1;
                    items.push(ApprovalActionItem {
                        wallet: from,
                        operator: op_addr.clone(),
                        approved,
                        tx_hash: None,
                        error: Some(e.to_string()),
                    });
                }
            }
        }

        self.emit_log(
            "INFO",
            format!(
                "NFT {} ({}, dry_run={}): {} ok, {} failed on {}",
                if approved { "Approve" } else { "Revoke" },
                op_addr,
                dry_run,
                succeeded,
                failed,
                contract_lc
            ),
        );

        Ok(ApprovalActionReport {
            chain_id,
            contract_address: contract_lc,
            operator: op_addr,
            approved,
            dry_run,
            succeeded,
            failed,
            items,
        })
    }

    // ---- Trending & Stealth Mint Radar (On-Chain Block Scanner) ----

    pub async fn scan_trending_mints(
        &self,
        chain_id: u64,
        lookback_blocks: u64,
        top_limit: usize,
    ) -> anyhow::Result<radar::RadarScanReport> {
        let pool = self.rpc_pool(chain_id).await?;
        let mut urls: Vec<String> = pool
            .endpoints()
            .iter()
            .map(|ep| ep.http_url.clone())
            .collect();
        let fallbacks: &[&str] = match chain_id {
            1 => &["https://ethereum-rpc.publicnode.com"],
            8453 => &[
                "https://base-rpc.publicnode.com",
                "https://mainnet.base.org",
            ],
            42161 => &["https://arbitrum-one-rpc.publicnode.com"],
            56 => &["https://bsc-rpc.publicnode.com", "https://bsc.drpc.org"],
            84532 => &["https://sepolia.base.org"],
            11155111 => &[
                "https://1rpc.io/sepolia",
                "https://ethereum-sepolia-rpc.publicnode.com",
            ],
            _ => &[],
        };
        for fb in fallbacks {
            if !urls.iter().any(|u| u.eq_ignore_ascii_case(fb)) {
                urls.push((*fb).to_string());
            }
        }
        let report = radar::scan_trending_mints_with_fallback(
            &urls,
            &pool,
            chain_id,
            lookback_blocks,
            top_limit,
        )
        .await?;
        self.emit_log(
            "INFO",
            format!(
                "Mint Radar chain={chain_id} blocks {}..={}: {} raw mint logs -> {} trending collection(s)",
                report.from_block,
                report.to_block,
                report.raw_mint_logs,
                report.trending.len()
            ),
        );
        Ok(report)
    }

    // ---- Relay Cross-Chain Auto-Bridge & Gas Refuel ----

    pub async fn bridge_quote(
        &self,
        req: bridge::BridgeQuoteRequest,
    ) -> anyhow::Result<bridge::BridgeQuote> {
        let client = bridge::RelayBridgeClient::default();
        client.quote(&req).await
    }

    pub async fn bridge_execute(
        &self,
        from_wallet: &str,
        origin_chain_id: u64,
        destination_chain_id: u64,
        recipient: Option<&str>,
        amount_wei: u128,
        dry_run: bool,
    ) -> anyhow::Result<bridge::BridgeExecutionOutcome> {
        let settings = self.storage.load_settings().await?;
        let max_total = parse_wei(&settings.safety.max_total_spend_wei)?;
        if amount_wei > max_total {
            bail!(
                "Safety cap exceeded: bridge amount ({} ETH) > max_total_spend_wei ({} ETH)",
                format_eth(amount_wei),
                format_eth(max_total)
            );
        }
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Live cross-chain bridge blocked: enable `allow_live_execution` in RPC & Safety first"
            );
        }

        let user = from_wallet.trim().to_ascii_lowercase();
        let recv = recipient
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| user.clone());

        let quote = self
            .bridge_quote(bridge::BridgeQuoteRequest {
                origin_chain_id,
                destination_chain_id,
                user_address: user.clone(),
                recipient_address: recv,
                amount_wei,
            })
            .await?;

        let pool = self.rpc_pool(origin_chain_id).await?;
        let step_value = parse_wei(&quote.tx_step.value_wei)?;
        if step_value > max_total {
            bail!(
                "Safety cap exceeded: bridge quote tx value ({} ETH) > max_total_spend_wei ({} ETH)",
                format_eth(step_value),
                format_eth(max_total)
            );
        }
        let sim = Simulator::simulate_via_rpc(
            &pool,
            &SimulationRequest {
                chain_id: origin_chain_id,
                from: user.clone(),
                to: quote.tx_step.to.clone(),
                calldata_hex: quote.tx_step.data.clone(),
                value_wei: step_value,
                gas_limit: quote.tx_step.gas_limit.or(Some(150_000)),
                gas_buffer_pct: 20,
            },
        )
        .await;

        if !sim.success {
            return Ok(bridge::BridgeExecutionOutcome {
                dry_run,
                quote,
                simulated_ok: false,
                tx_hash: None,
                error: sim
                    .revert_reason
                    .map(|r| humanize_revert_reason(&r))
                    .or_else(|| Some("Bridge transaction simulation failed".to_string())),
            });
        }

        if dry_run {
            return Ok(bridge::BridgeExecutionOutcome {
                dry_run: true,
                quote,
                simulated_ok: true,
                tx_hash: Some("DRY_RUN:relay-bridge-ok".to_string()),
                error: None,
            });
        }

        let gas_quote = self
            .quote_gas(origin_chain_id, &GasStrategy::Standard)
            .await?;
        if gas_quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: quoted gas ({:.2} gwei) > max_fee_gwei ({} gwei)",
                gas_quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }

        let signer = self.get_signer(&user, origin_chain_id).await?;
        let nonce = pool.transaction_count(&user).await?;
        let data_bytes = hex::decode(quote.tx_step.data.trim_start_matches("0x"))?;
        let gas_limit = sim
            .recommended_gas_limit
            .max(quote.tx_step.gas_limit.unwrap_or(60_000));
        let signed = signer.sign_eip1559(
            nonce,
            gas_quote.max_priority_fee_per_gas_wei,
            gas_quote.max_fee_per_gas_wei,
            gas_limit,
            Some(&quote.tx_step.to),
            step_value,
            &data_bytes,
            &[],
        )?;
        let tx_hash = pool.broadcast_raw_tx_hedged(&signed.raw_tx).await?;
        self.emit_log(
            "INFO",
            format!(
                "Relay Bridge LIVE {} -> {}: {} ETH (tx={})",
                origin_chain_id,
                destination_chain_id,
                format_eth(amount_wei),
                tx_hash
            ),
        );
        Ok(bridge::BridgeExecutionOutcome {
            dry_run: false,
            quote,
            simulated_ok: true,
            tx_hash: Some(tx_hash),
            error: None,
        })
    }

    // ---- Portfolio & PnL Ledger ----

    pub async fn portfolio_pnl(&self) -> anyhow::Result<PortfolioPnlReport> {
        let txs = self.storage.list_txs(1_000).await?;
        let mut confirmed_txs = 0usize;
        let mut failed_txs = 0usize;
        let mut pending_txs = 0usize;
        let mut dry_run_txs = 0usize;
        let mut total_nfts_minted = 0usize;
        let mut total_mint_wei: u128 = 0;
        let mut total_gas_wei: u128 = 0;
        let mut per_chain: std::collections::BTreeMap<
            u64,
            (usize, usize, usize, usize, u128, u128),
        > = std::collections::BTreeMap::new();

        for tx in &txs {
            let is_dry = tx.tx_hash.starts_with("DRY_RUN");
            if is_dry {
                dry_run_txs += 1;
                continue;
            }
            let val_wei = parse_wei(&tx.value_wei).unwrap_or(0);
            let fee_wei = parse_wei(&tx.max_fee_wei).unwrap_or(0);
            let gas_wei = fee_wei.saturating_mul(tx.gas_used.unwrap_or(tx.gas_limit) as u128);
            let entry = per_chain.entry(tx.chain_id).or_insert((0, 0, 0, 0, 0, 0));
            entry.0 += 1;

            match tx.status {
                TxStatus::Confirmed => {
                    confirmed_txs += 1;
                    let nfts = tx.minted_token_ids.len().max(1);
                    total_nfts_minted += nfts;
                    total_mint_wei = total_mint_wei.saturating_add(val_wei);
                    total_gas_wei = total_gas_wei.saturating_add(gas_wei);
                    entry.1 += 1;
                    entry.3 += nfts;
                    entry.4 = entry.4.saturating_add(val_wei);
                    entry.5 = entry.5.saturating_add(gas_wei);
                }
                TxStatus::Failed => {
                    failed_txs += 1;
                    total_gas_wei = total_gas_wei.saturating_add(gas_wei);
                    entry.2 += 1;
                    entry.5 = entry.5.saturating_add(gas_wei);
                }
                TxStatus::Pending => {
                    pending_txs += 1;
                }
                TxStatus::Replaced | TxStatus::Cancelled => {}
            }
        }

        let live_finalized = confirmed_txs + failed_txs;
        let win_rate_pct = if live_finalized > 0 {
            (confirmed_txs as f64 / live_finalized as f64) * 100.0
        } else {
            0.0
        };
        let total_mint_spend_eth = total_mint_wei as f64 / 1e18;
        let total_gas_spend_eth = total_gas_wei as f64 / 1e18;
        let total_cost_eth = total_mint_spend_eth + total_gas_spend_eth;
        let avg_cost_per_nft_eth = if total_nfts_minted > 0 {
            total_cost_eth / total_nfts_minted as f64
        } else {
            0.0
        };

        let by_chain = per_chain
            .into_iter()
            .map(
                |(chain_id, (tx_count, confirmed, failed, nfts_minted, m_wei, g_wei))| {
                    ChainPnlSummary {
                        chain_id,
                        tx_count,
                        confirmed,
                        failed,
                        nfts_minted,
                        mint_spend_eth: m_wei as f64 / 1e18,
                        gas_spend_eth: g_wei as f64 / 1e18,
                    }
                },
            )
            .collect();

        Ok(PortfolioPnlReport {
            total_txs: txs.len(),
            confirmed_txs,
            failed_txs,
            pending_txs,
            dry_run_txs,
            win_rate_pct,
            total_nfts_minted,
            total_mint_spend_eth,
            total_gas_spend_eth,
            total_cost_eth,
            avg_cost_per_nft_eth,
            by_chain,
        })
    }

    /// Emergency Kill Switch: disarms all armed targets and disables `allow_live_execution`.
    pub async fn emergency_kill_switch(&self) -> anyhow::Result<usize> {
        let mut settings = self.storage.load_settings().await?;
        settings.safety.allow_live_execution = false;
        self.storage.save_settings(&settings).await?;

        let targets = self.list_targets().await?;
        let mut disarmed = 0usize;
        for t in targets {
            if t.status == TargetStatus::Armed && self.disarm_target(t.id).await.is_ok() {
                disarmed += 1;
            }
        }
        self.emit_log(
            "WARN",
            format!(
                "EMERGENCY KILL SWITCH: disabled live execution & disarmed {disarmed} target(s)"
            ),
        );
        Ok(disarmed)
    }

    // ---- Tx Receipt, Token ID Parser & RBF Speedup / Cancel ----

    pub async fn tx_status(&self, chain_id: u64, tx_hash: &str) -> anyhow::Result<TxStatusReport> {
        let pool = self.rpc_pool(chain_id).await?;
        let receipt_opt = pool.transaction_receipt(tx_hash).await?;
        let Some(receipt) = receipt_opt else {
            return Ok(TxStatusReport {
                tx_hash: tx_hash.to_string(),
                chain_id,
                status: TxStatus::Pending,
                block_number: None,
                gas_used: None,
                minted_token_ids: Vec::new(),
            });
        };

        let ok = receipt
            .get("status")
            .and_then(|v| v.as_str())
            .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
            .map(|v| v == 1)
            .unwrap_or(true);
        let status = if ok {
            TxStatus::Confirmed
        } else {
            TxStatus::Failed
        };
        let block_number = receipt
            .get("blockNumber")
            .and_then(|v| v.as_str())
            .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok());
        let gas_used = receipt
            .get("gasUsed")
            .and_then(|v| v.as_str())
            .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok());
        let minted_token_ids = parse_minted_token_ids(&receipt, None);

        let _ = self
            .storage
            .update_tx_status(
                tx_hash,
                status,
                gas_used,
                &minted_token_ids,
                if ok { None } else { Some("reverted on-chain") },
            )
            .await;

        if ok {
            let _ = self.events.send(EngineEvent::TxConfirmed {
                tx_hash: tx_hash.to_string(),
                gas_used,
                minted_token_ids: minted_token_ids.clone(),
            });
        } else {
            let _ = self.events.send(EngineEvent::TxFailed {
                tx_hash: tx_hash.to_string(),
                reason: "reverted on-chain".to_string(),
            });
        }

        Ok(TxStatusReport {
            tx_hash: tx_hash.to_string(),
            chain_id,
            status,
            block_number,
            gas_used,
            minted_token_ids,
        })
    }

    /// Automatic post-mint rule: when a tx is `Confirmed` with minted NFTs and
    /// `settings.auto_sweep_enabled` is turned on with a valid destination vault,
    /// extracts the real NFT contract and triggers an NFT sweep (dry-run safe unless
    /// `allow_live_execution` is enabled AND vault is unlocked).
    pub async fn check_and_auto_sweep_confirmed_tx(
        &self,
        chain_id: u64,
        tx_hash: &str,
    ) -> anyhow::Result<Option<String>> {
        let settings = self.storage.load_settings().await?;
        if !settings.auto_sweep_enabled {
            return Ok(None);
        }
        let Some(dest) = settings
            .auto_sweep_destination
            .as_deref()
            .map(str::trim)
            .filter(|d| d.starts_with("0x") && d.len() == 42)
        else {
            return Ok(None);
        };
        let Some(tx_rec) = self.storage.get_tx_by_hash(tx_hash).await? else {
            return Ok(None);
        };
        if tx_rec.status != TxStatus::Confirmed
            || tx_rec.minted_token_ids.is_empty()
            || tx_rec.wallet_address.eq_ignore_ascii_case(dest)
        {
            return Ok(None);
        }

        let pool = self.rpc_pool(chain_id).await?;
        let Some(receipt) = pool.transaction_receipt(tx_hash).await? else {
            return Ok(None);
        };
        let Some(nft_contract) = extract_minted_nft_contract(&receipt, &tx_rec.minted_token_ids[0])
        else {
            return Ok(None);
        };
        let token_ids: Vec<u128> = tx_rec
            .minted_token_ids
            .iter()
            .filter_map(|id| id.trim().parse::<u128>().ok())
            .collect();
        if token_ids.is_empty() {
            return Ok(None);
        }

        let live_allowed = settings.safety.allow_live_execution && self.is_vault_unlocked().await;
        let req = NftSweepRequest {
            chain_id,
            contract_address: nft_contract.clone(),
            standard: "erc721".to_string(),
            destination: dest.to_string(),
            wallet_group: None,
            token_ids: token_ids.clone(),
            erc1155_amount: 1,
            dry_run: !live_allowed,
        };
        let report = self.sweep_nfts(req).await?;
        let mode = if live_allowed { "LIVE" } else { "DRY-RUN" };
        let summary = format!(
            "Auto-Sweep ({mode}): {} item(s) of {nft_contract} {:?} -> {dest}",
            report.items.len(),
            token_ids
        );
        self.emit_log("INFO", summary.clone());
        Ok(Some(summary))
    }

    /// Signs an EIP-7702 (`MAGIC = 0x05`) authorization tuple using an unlocked vault wallet.
    pub async fn sign_eip7702_auth_for_wallet(
        &self,
        chain_id: u64,
        wallet_address: &str,
        delegate_address: &str,
        nonce_override: Option<u64>,
    ) -> anyhow::Result<SignedAuthorization> {
        let nonce = match nonce_override {
            Some(n) => n,
            None => {
                let pool = self.rpc_pool(chain_id).await?;
                pool.transaction_count(wallet_address).await?
            }
        };
        let guard = self.vault.read().await;
        let vault = guard
            .as_ref()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        let signer = vault.signer_for(wallet_address, chain_id)?;
        let auth = Eip7702Authorization {
            chain_id,
            delegate_address: delegate_address.trim().to_string(),
            nonce,
        };
        Ok(sign_eip7702_authorization(&signer, &auth)?)
    }

    /// Builds, signs, and optionally broadcasts an EIP-7702 Type-4 (`0x04`) sponsored
    /// batch mint transaction where `sponsor_addr` pays gas for `delegator_addr`.
    #[allow(clippy::too_many_arguments)]
    pub async fn build_eip7702_type4_mint(
        &self,
        chain_id: u64,
        sponsor_addr: &str,
        delegator_addr: &str,
        delegate_addr: &str,
        target_addr: &str,
        calldata_hex: &str,
        value_wei: u128,
        gas_limit: u64,
        dry_run: bool,
    ) -> anyhow::Result<Eip7702Type4Report> {
        let settings = self.storage.load_settings().await?;
        if !dry_run && !settings.safety.allow_live_execution {
            bail!(
                "Safety policy blocks live EIP-7702 broadcast: enable allow_live_execution first"
            );
        }

        let pool = self.rpc_pool(chain_id).await?;
        let (sponsor_nonce, delegator_nonce, gas_quote) = tokio::try_join!(
            pool.transaction_count(sponsor_addr),
            pool.transaction_count(delegator_addr),
            self.quote_gas(chain_id, &GasStrategy::Standard),
        )?;

        if gas_quote.max_fee_gwei > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: gas {:.2} gwei > max_fee_gwei ({})",
                gas_quote.max_fee_gwei,
                settings.safety.max_fee_gwei
            );
        }

        let clean_data = calldata_hex
            .trim()
            .strip_prefix("0x")
            .or_else(|| calldata_hex.trim().strip_prefix("0X"))
            .unwrap_or(calldata_hex.trim());
        let inner_data = if clean_data.is_empty() {
            Vec::new()
        } else {
            hex::decode(clean_data).context("invalid calldata hex")?
        };
        let batch_data = encode_batch_execute_calldata(&[BatchCall {
            target: target_addr.trim().to_string(),
            value_wei,
            data: inner_data,
        }])?;

        let (signed_auth, signed_tx) = {
            let guard = self.vault.read().await;
            let vault = guard
                .as_ref()
                .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
            let sponsor_signer = vault.signer_for(sponsor_addr, chain_id)?;
            let delegator_signer = vault.signer_for(delegator_addr, chain_id)?;
            let auth = sign_eip7702_authorization(
                &delegator_signer,
                &Eip7702Authorization {
                    chain_id,
                    delegate_address: delegate_addr.trim().to_string(),
                    nonce: delegator_nonce,
                },
            )?;
            let tx = sign_eip7702_type4_tx(
                &sponsor_signer,
                sponsor_nonce,
                gas_quote.max_priority_fee_per_gas_wei,
                gas_quote.max_fee_per_gas_wei,
                gas_limit,
                delegator_addr.trim(),
                value_wei,
                &batch_data,
                &[],
                std::slice::from_ref(&auth),
            )?;
            (auth, tx)
        };

        let broadcast_hash = if dry_run {
            None
        } else {
            Some(pool.send_raw_transaction(&signed_tx.raw_tx).await?)
        };

        Ok(Eip7702Type4Report {
            chain_id,
            sponsor: sponsor_addr.trim().to_string(),
            delegator: delegator_addr.trim().to_string(),
            delegate_contract: delegate_addr.trim().to_string(),
            target_contract: target_addr.trim().to_string(),
            tx_hash: signed_tx.tx_hash,
            raw_tx_hex: signed_tx.raw_tx,
            authorization: signed_auth,
            max_fee_gwei: gas_quote.max_fee_gwei,
            dry_run,
            broadcast_tx_hash: broadcast_hash,
        })
    }

    /// Simulates a raw transaction bundle via `mev_simBundle` (fallback `eth_callBundle`)
    /// and optionally fans it out to Flashbots + Titan + Beaverbuild if simulation passes.
    pub async fn simulate_mev_bundle_with_guardrails(
        &self,
        chain_id: u64,
        raw_txs: Vec<String>,
        target_block: Option<u64>,
        relay_override: Option<&str>,
        send_live: bool,
    ) -> anyhow::Result<MevBundleSimReport> {
        if raw_txs.is_empty() {
            bail!("provide at least one 0x-prefixed raw signed transaction");
        }
        let settings = self.storage.load_settings().await?;
        if send_live && !settings.safety.allow_live_execution {
            bail!("Safety policy blocks live bundle send: enable allow_live_execution first");
        }

        let block_num = match target_block {
            Some(b) => b,
            None => self.rpc_pool(chain_id).await?.current_block().await? + 1,
        };

        let endpoints = if let Some(url) = relay_override.filter(|s| !s.trim().is_empty()) {
            vec![url.trim().to_string()]
        } else if chain_id == 11155111 {
            vec![FLASHBOTS_SEPOLIA_RELAY.to_string()]
        } else {
            mev::multi_builder_endpoints()
        };

        // Ephemeral auth signer for Flashbots X-Flashbots-Signature reputation header.
        let mut auth_key = [0u8; 32];
        auth_key[31] = 0x42;
        let auth_signer = wallet::Signer::from_private_key(&auth_key, chain_id)?;
        let client = RelayClient::new(FlashbotsAuth::new(auth_signer), endpoints.clone());
        let bundle = Bundle::new(raw_txs, block_num);

        let (sim_res, submissions) = if send_live {
            let (sim, subs) = client.simulate_and_send_bundle_all(&bundle).await?;
            let mapped = subs
                .into_iter()
                .map(|s| (s.endpoint, s.bundle_hash))
                .collect();
            (sim, mapped)
        } else {
            (client.simulate_mev_bundle(&bundle, None).await?, Vec::new())
        };

        Ok(MevBundleSimReport {
            chain_id,
            target_block: block_num,
            endpoints,
            success: sim_res.success,
            gas_used: sim_res.gas_used,
            error: sim_res.error,
            submissions,
        })
    }

    /// Loads on-chain NFT metadata and artwork preview for a confirmed mint transaction.
    /// Automatically resolves the real ERC-721 / ERC-1155 contract from the receipt's
    /// `Transfer` / `TransferSingle` logs (so SeaDrop and router mints resolve properly).
    pub async fn preview_minted_nft(
        &self,
        chain_id: u64,
        tx_hash: &str,
        token_id: &str,
    ) -> anyhow::Result<NftPreview> {
        let pool = self.rpc_pool(chain_id).await?;
        let receipt = pool
            .transaction_receipt(tx_hash)
            .await?
            .ok_or_else(|| anyhow!("transaction receipt not found yet for {tx_hash}"))?;

        let nft_contract = extract_minted_nft_contract(&receipt, token_id)
            .or_else(|| {
                receipt
                    .get("to")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .ok_or_else(|| anyhow!("could not determine NFT contract from tx receipt logs"))?;

        let chain_cfg = self.resolve_chain_by_id(chain_id).await;
        let chain_name = chain_cfg
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("Chain {chain_id}"));
        let configured_explorer = chain_cfg.as_ref().map(|c| c.explorer_url.as_str());
        let explorer_tx_url =
            ChainRegistry::explorer_tx_url(chain_id, tx_hash, configured_explorer);
        let explorer_nft_url =
            ChainRegistry::explorer_nft_url(chain_id, &nft_contract, token_id, configured_explorer);

        let token_word = encode_token_id_word(token_id)?;
        let token_uri_call = format!("0xc87b56dd{token_word}");
        let erc1155_uri_call = format!("0x0e89341c{token_word}");

        let (uri_721_res, name_res) = tokio::join!(
            pool.eth_call(&nft_contract, &token_uri_call),
            pool.eth_call(&nft_contract, "0x06fdde03"),
        );

        let collection_name = name_res
            .ok()
            .and_then(|raw| rarity::decode_abi_string(&raw))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut token_uri = uri_721_res
            .ok()
            .and_then(|raw| rarity::decode_abi_string(&raw))
            .filter(|s| !s.trim().is_empty());

        if token_uri.is_none()
            && let Ok(raw_1155) = pool.eth_call(&nft_contract, &erc1155_uri_call).await
        {
            token_uri = rarity::decode_abi_string(&raw_1155).filter(|s| !s.trim().is_empty());
        }

        let Some(raw_uri) = token_uri else {
            return Ok(NftPreview {
                tx_hash: tx_hash.to_string(),
                chain_id,
                chain_name,
                nft_contract,
                token_id: token_id.to_string(),
                collection_name,
                name: Some(format!("Token #{token_id}")),
                description: Some(
                    "Contract did not return a tokenURI / uri value yet (may be unrevealed or non-standard metadata)."
                        .to_string(),
                ),
                image_url: None,
                image_bytes: None,
                is_svg: false,
                attributes: Vec::new(),
                explorer_tx_url,
                explorer_nft_url,
            });
        };

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();

        let token_id_u64 = token_id.trim().parse::<u64>().unwrap_or(0);
        let meta_json = fetch_nft_metadata_json(&http, &raw_uri, token_id_u64).await?;

        let name = meta_json
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let description = meta_json
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let raw_image = meta_json
            .get("image")
            .or_else(|| meta_json.get("image_url"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut attributes = Vec::new();
        if let Some(arr) = meta_json.get("attributes").and_then(|v| v.as_array()) {
            for item in arr {
                let Some(tt) = item
                    .get("trait_type")
                    .or_else(|| item.get("type"))
                    .and_then(|v| v.as_str())
                else {
                    continue;
                };
                let val_str = match item.get("value") {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    Some(serde_json::Value::Bool(b)) => b.to_string(),
                    _ => continue,
                };
                attributes.push((tt.trim().to_string(), val_str.trim().to_string()));
            }
        }

        let (resolved_image_url, image_bytes, is_svg) = match raw_image {
            Some(img) => {
                if let Some((bytes, svg)) = decode_data_image_uri(&img) {
                    (None, Some(bytes), svg)
                } else {
                    let url = rarity::resolve_metadata_url(
                        &img,
                        token_id_u64,
                        rarity::DEFAULT_IPFS_GATEWAY,
                    );
                    let fetched = fetch_image_bytes_capped(&http, &url, 5 * 1024 * 1024).await;
                    match fetched {
                        Some((bytes, svg)) => (Some(url), Some(bytes), svg),
                        None => (Some(url), None, false),
                    }
                }
            }
            None => (None, None, false),
        };

        Ok(NftPreview {
            tx_hash: tx_hash.to_string(),
            chain_id,
            chain_name,
            nft_contract,
            token_id: token_id.to_string(),
            collection_name,
            name,
            description,
            image_url: resolved_image_url,
            image_bytes,
            is_svg,
            attributes,
            explorer_tx_url,
            explorer_nft_url,
        })
    }

    pub async fn cancel_tx(
        &self,
        tx_hash: &str,
        bump_pct: u64,
        dry_run: bool,
    ) -> anyhow::Result<String> {
        let settings = self.storage.load_settings().await?;
        let rec = self
            .storage
            .get_tx_by_hash(tx_hash)
            .await?
            .ok_or_else(|| anyhow!("tx record not found in local history: {tx_hash}"))?;
        if rec.status == TxStatus::Confirmed {
            bail!("cannot cancel already-confirmed tx: {tx_hash}");
        }
        let bump = bump_pct.max(15);
        let mult = 100u128.saturating_add(bump as u128);
        let new_max = parse_wei(&rec.max_fee_wei)?
            .checked_mul(mult)
            .ok_or_else(|| anyhow!("fee bump overflow for max_fee_wei"))?
            / 100;
        let new_prio = parse_wei(&rec.priority_fee_wei)?
            .checked_mul(mult)
            .ok_or_else(|| anyhow!("fee bump overflow for priority_fee_wei"))?
            / 100;

        if new_max as f64 / 1e9 > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: bumped cancel fee ({:.2} gwei) > max_fee_gwei ({} gwei)",
                new_max as f64 / 1e9,
                settings.safety.max_fee_gwei
            );
        }

        if dry_run {
            return Ok(format!(
                "DRY_RUN: cancel nonce {} for {} at {:.2} gwei",
                rec.nonce,
                rec.wallet_address,
                new_max as f64 / 1e9
            ));
        }
        if !settings.safety.allow_live_execution {
            bail!(
                "Safety policy blocks live cancel: enable allow_live_execution in safety settings first"
            );
        }

        let signer = self.get_signer(&rec.wallet_address, rec.chain_id).await?;
        let signed = signer.sign_eip1559(
            rec.nonce,
            new_prio,
            new_max,
            21_000,
            Some(&rec.wallet_address),
            0,
            &[],
            &[],
        )?;
        let pool = self.rpc_pool(rec.chain_id).await?;
        let cancel_hash = pool.broadcast_raw_tx_hedged(&signed.raw_tx).await?;
        self.storage
            .update_tx_status(
                tx_hash,
                TxStatus::Cancelled,
                None,
                &[],
                Some("cancelled via RBF"),
            )
            .await?;
        Ok(cancel_hash)
    }

    /// Replace-by-Fee (RBF) speedup for a pending transaction using the same nonce and higher gas.
    pub async fn speedup_tx(
        &self,
        tx_hash: &str,
        bump_pct: u64,
        dry_run: bool,
    ) -> anyhow::Result<String> {
        let settings = self.storage.load_settings().await?;
        let rec = self
            .storage
            .get_tx_by_hash(tx_hash)
            .await?
            .ok_or_else(|| anyhow!("tx record not found in local history: {tx_hash}"))?;
        if rec.status == TxStatus::Confirmed {
            bail!("cannot speedup already-confirmed tx: {tx_hash}");
        }
        let bump = bump_pct.max(15);
        let mult = 100u128.saturating_add(bump as u128);
        let new_max = parse_wei(&rec.max_fee_wei)?
            .checked_mul(mult)
            .ok_or_else(|| anyhow!("fee bump overflow for max_fee_wei"))?
            / 100;
        let new_prio = parse_wei(&rec.priority_fee_wei)?
            .checked_mul(mult)
            .ok_or_else(|| anyhow!("fee bump overflow for priority_fee_wei"))?
            / 100;

        if new_max as f64 / 1e9 > settings.safety.max_fee_gwei as f64 {
            bail!(
                "Safety cap exceeded: bumped speedup fee ({:.2} gwei) > max_fee_gwei ({} gwei)",
                new_max as f64 / 1e9,
                settings.safety.max_fee_gwei
            );
        }

        let pool = self.rpc_pool(rec.chain_id).await?;
        let (to_addr, calldata) = if let Some(tid) = rec.target_id {
            let target = self.get_target(tid).await?;
            let data = encode_dynamic_calldata(
                &target.config.function_signature,
                &target.config.args,
                target.config.raw_calldata.as_deref(),
            )?;
            (target.config.contract_address, data)
        } else if let Some(onchain) = pool.transaction_by_hash(tx_hash).await? {
            let to = onchain
                .get("to")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("cannot speedup contract creation tx without 'to'"))?
                .to_string();
            let input_hex = onchain
                .get("input")
                .and_then(|v| v.as_str())
                .unwrap_or("0x");
            let data = hex::decode(input_hex.trim_start_matches("0x"))
                .context("invalid on-chain tx input hex")?;
            (to, data)
        } else {
            bail!("unable to resolve target contract/calldata for tx {tx_hash}");
        };

        if dry_run {
            return Ok(format!(
                "DRY_RUN: speedup nonce {} for {} -> {} at {:.2} gwei",
                rec.nonce,
                rec.wallet_address,
                to_addr,
                new_max as f64 / 1e9
            ));
        }
        if !settings.safety.allow_live_execution {
            bail!(
                "Safety policy blocks live speedup: enable allow_live_execution in safety settings first"
            );
        }

        let signer = self.get_signer(&rec.wallet_address, rec.chain_id).await?;
        let value_wei = parse_wei(&rec.value_wei)?;
        let signed = signer.sign_eip1559(
            rec.nonce,
            new_prio,
            new_max,
            rec.gas_limit,
            Some(&to_addr),
            value_wei,
            &calldata,
            &[],
        )?;
        let new_hash = self
            .broadcast_with_mev(rec.chain_id, &pool, &signer, &signed.raw_tx, rec.mev_mode)
            .await?;

        self.storage
            .update_tx_status(
                tx_hash,
                TxStatus::Replaced,
                None,
                &[],
                Some(&format!("replaced by {new_hash}")),
            )
            .await?;

        let now = Utc::now();
        let replacement = TxRecord {
            id: Uuid::new_v4(),
            target_id: rec.target_id,
            chain_id: rec.chain_id,
            wallet_address: rec.wallet_address.clone(),
            tx_hash: new_hash.clone(),
            nonce: rec.nonce,
            max_fee_wei: new_max.to_string(),
            priority_fee_wei: new_prio.to_string(),
            gas_limit: rec.gas_limit,
            gas_used: None,
            value_wei: rec.value_wei,
            status: TxStatus::Pending,
            mev_mode: rec.mev_mode,
            minted_token_ids: Vec::new(),
            error_message: None,
            created_at: now,
            updated_at: now,
        };
        let _ = self.storage.insert_tx(&replacement).await;
        let _ = self.events.send(EngineEvent::TxSubmitted {
            tx_hash: new_hash.clone(),
            wallet: rec.wallet_address,
            chain_id: rec.chain_id,
            mev_mode: rec.mev_mode,
        });
        Ok(new_hash)
    }

    pub async fn load_settings(&self) -> anyhow::Result<AppSettings> {
        Ok(self.storage.load_settings().await?)
    }

    pub async fn save_settings(&self, settings: &AppSettings) -> anyhow::Result<()> {
        Ok(self.storage.save_settings(settings).await?)
    }

    /// Checks the latest published GitHub Release for `repo_override` or `settings.github_repo`.
    pub async fn check_github_update(
        &self,
        repo_override: Option<&str>,
    ) -> anyhow::Result<UpdateCheckResult> {
        let current = env!("CARGO_PKG_VERSION").to_string();
        let configured = match repo_override {
            Some(r) if !r.trim().is_empty() => Some(r.trim().to_string()),
            _ => self.load_settings().await?.github_repo,
        };
        check_github_release(&current, configured.as_deref()).await
    }

    // ---- Internal Helpers ----

    async fn get_signer(&self, address: &str, chain_id: u64) -> anyhow::Result<Signer> {
        let guard = self.vault.read().await;
        let vault = guard
            .as_ref()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        vault
            .signer_for(address, chain_id)
            .with_context(|| format!("wallet {address} not found in vault"))
    }

    async fn get_group_signers(&self, group: &str, chain_id: u64) -> anyhow::Result<Vec<Signer>> {
        let guard = self.vault.read().await;
        let vault = guard
            .as_ref()
            .ok_or_else(|| anyhow!("vault is locked — unlock vault first"))?;
        Ok(vault.signers_for_group(group, chain_id)?)
    }

    async fn resolve_target_wallet_addresses(
        &self,
        config: &MintConfig,
        group_override: Option<&str>,
        explicit_override: &[String],
    ) -> anyhow::Result<Vec<String>> {
        if !explicit_override.is_empty() {
            return Ok(explicit_override.to_vec());
        }
        if let Some(group) = group_override {
            let wallets = self.storage.list_wallets().await?;
            return Ok(wallets
                .into_iter()
                .filter(|w| w.group_name.eq_ignore_ascii_case(group))
                .map(|w| w.address)
                .collect());
        }
        if !config.wallet_addresses.is_empty() {
            return Ok(config.wallet_addresses.clone());
        }
        let wallets = self.storage.list_wallets().await?;
        if let Some(group) = config.wallet_group.as_deref() {
            Ok(wallets
                .into_iter()
                .filter(|w| w.group_name.eq_ignore_ascii_case(group))
                .map(|w| w.address)
                .collect())
        } else {
            Ok(wallets.into_iter().map(|w| w.address).collect())
        }
    }
}

/// Returns `true` when an `eth_getTransactionByHash` JSON object matches the mempool snipe filters.
pub fn matches_pending_tx(
    tx: &serde_json::Value,
    target_contract: &str,
    from_filter: Option<&str>,
    selector_filter: Option<&str>,
) -> bool {
    let to_matches = tx
        .get("to")
        .and_then(|v| v.as_str())
        .map(|to| to.eq_ignore_ascii_case(target_contract.trim()))
        .unwrap_or(false);
    if !to_matches {
        return false;
    }

    if let Some(expected_from) = from_filter.map(str::trim).filter(|s| !s.is_empty()) {
        let from_ok = tx
            .get("from")
            .and_then(|v| v.as_str())
            .map(|f| f.eq_ignore_ascii_case(expected_from))
            .unwrap_or(false);
        if !from_ok {
            return false;
        }
    }

    if let Some(expected_sel) = selector_filter.map(str::trim).filter(|s| !s.is_empty()) {
        let norm_sel = expected_sel.trim_start_matches("0x").to_ascii_lowercase();
        let input = tx
            .get("input")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim_start_matches("0x")
            .to_ascii_lowercase();
        if !input.starts_with(&norm_sel) {
            return false;
        }
    }

    true
}

fn merge_safety(global: &SafetyLimits, per_target: &SafetyLimits) -> anyhow::Result<SafetyLimits> {
    let def = SafetyLimits::default();
    let g_price =
        parse_wei(&global.max_price_wei).context("invalid global safety max_price_wei")?;
    let t_price =
        parse_wei(&per_target.max_price_wei).context("invalid target safety max_price_wei")?;
    let g_total = parse_wei(&global.max_total_spend_wei)
        .context("invalid global safety max_total_spend_wei")?;
    let t_total = parse_wei(&per_target.max_total_spend_wei)
        .context("invalid target safety max_total_spend_wei")?;

    let eff_price = if per_target.max_price_wei == def.max_price_wei {
        g_price
    } else {
        g_price.min(t_price)
    };
    let eff_fee = if per_target.max_fee_gwei == def.max_fee_gwei {
        global.max_fee_gwei
    } else {
        global.max_fee_gwei.min(per_target.max_fee_gwei)
    };
    let eff_total = if per_target.max_total_spend_wei == def.max_total_spend_wei {
        g_total
    } else {
        g_total.min(t_total)
    };
    let eff_sim = if per_target.require_simulation == def.require_simulation {
        global.require_simulation
    } else {
        global.require_simulation || per_target.require_simulation
    };

    Ok(SafetyLimits {
        max_price_wei: eff_price.to_string(),
        max_fee_gwei: eff_fee,
        max_total_spend_wei: eff_total.to_string(),
        require_simulation: eff_sim,
        allow_live_execution: global.allow_live_execution && per_target.allow_live_execution,
    })
}

/// Result of checking the latest GitHub Release for MasterMint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub repo: Option<String>,
    pub status_message: String,
}

/// Normalizes `owner/repo` or a `https://github.com/owner/repo` URL into `owner/repo`.
pub fn normalize_github_repo(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/').trim_end_matches(".git");
    if trimmed.is_empty() {
        return None;
    }
    let path = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("github.com/"))
        .unwrap_or(trimmed);
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 2 {
        Some(format!("{}/{}", parts[0], parts[1]))
    } else {
        None
    }
}

fn parse_semver_triplet(ver: &str) -> Option<(u64, u64, u64)> {
    let cleaned = ver.trim().trim_start_matches('v').trim_start_matches('V');
    let core = cleaned.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let major = it.next()?.parse::<u64>().ok()?;
    let minor = it.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = it.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `latest` is strictly newer than `current` (semver major.minor.patch).
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver_triplet(current), parse_semver_triplet(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// Queries GitHub Releases API for the latest release of `repo` (`owner/repo`).
pub async fn check_github_release(
    current_version: &str,
    repo: Option<&str>,
) -> anyhow::Result<UpdateCheckResult> {
    let Some(raw) = repo.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            release_notes: None,
            repo: None,
            status_message:
                "GitHub repository is not configured. Set owner/repo in Settings (RPC & Safety)."
                    .to_string(),
        });
    };

    let Some(normalized) = normalize_github_repo(raw) else {
        return Ok(UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            release_notes: None,
            repo: Some(raw.to_string()),
            status_message: format!(
                "Invalid GitHub repository format: '{raw}'. Use owner/repo (example: masterputra169/MasterMint)."
            ),
        });
    };

    let api_url = format!("https://api.github.com/repos/{normalized}/releases/latest");
    let releases_page = format!("https://github.com/{normalized}/releases");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("MasterMint/{current_version}"))
        .build()?;

    let resp = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("failed to contact GitHub API for {normalized}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: None,
            update_available: false,
            release_url: Some(releases_page),
            release_notes: None,
            repo: Some(normalized.clone()),
            status_message: format!(
                "No GitHub Release published yet for {normalized} (or repository is private)."
            ),
        });
    }

    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "GitHub API returned HTTP {code}: {}",
            body.chars().take(160).collect::<String>()
        ));
    }

    let json: serde_json::Value = resp.json().await?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or(Some(releases_page));
    let notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .map(|s| s.chars().take(600).collect::<String>())
        .filter(|s| !s.trim().is_empty());

    let newer = is_newer_version(current_version, &tag);
    let msg = if tag.is_empty() {
        format!("Release found for {normalized}, but version tag is empty.")
    } else if newer {
        format!("Update available: {tag} (current: v{current_version}).")
    } else {
        format!("Up to date (v{current_version}, latest GitHub release: {tag}).")
    };

    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: (!tag.is_empty()).then_some(tag),
        update_available: newer,
        release_url: html_url,
        release_notes: notes,
        repo: Some(normalized),
        status_message: msg,
    })
}

/// Verified release download result returned by [`download_and_verify_github_release`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadedUpdate {
    pub version: String,
    pub file_path: String,
    pub sha256_hex: String,
    pub verified: bool,
    pub size_bytes: usize,
}

/// Looks up the expected lowercase SHA-256 hex digest for `asset_name` inside `SHA256SUMS.txt`.
pub fn parse_sha256sums(sums_text: &str, asset_name: &str) -> Option<String> {
    let want = asset_name.trim().to_ascii_lowercase();
    for line in sums_text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*').to_ascii_lowercase();
        if (name == want || name.ends_with(&format!("/{want}")))
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Returns `true` iff the SHA-256 digest of `bytes` matches `expected_hex` (case-insensitive).
pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> bool {
    use sha2::{Digest, Sha256};
    let actual = hex::encode(Sha256::digest(bytes));
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

/// Downloads the specified asset (e.g. `MasterMint-Setup.exe`) and `SHA256SUMS.txt` from the
/// latest GitHub Release, verifies the exact SHA-256 hash, and writes the verified binary to `dest_dir`.
pub async fn download_and_verify_github_release(
    current_version: &str,
    repo: &str,
    asset_name: &str,
    dest_dir: &std::path::Path,
) -> anyhow::Result<DownloadedUpdate> {
    let normalized =
        normalize_github_repo(repo).ok_or_else(|| anyhow!("invalid GitHub repository `{repo}`"))?;
    let api_url = format!("https://api.github.com/repos/{normalized}/releases/latest");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(format!("MasterMint/{current_version}"))
        .build()?;

    let release: serde_json::Value = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("failed to fetch latest release metadata for {normalized}"))?
        .error_for_status()
        .context("GitHub release API returned error")?
        .json()
        .await?;

    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("latest")
        .to_string();
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("release {tag} contains no downloadable assets"))?;

    let asset_url = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(asset_name))
        })
        .and_then(|a| a.get("browser_download_url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("asset `{asset_name}` not found in release {tag}"))?;

    let sums_url = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("SHA256SUMS.txt"))
        })
        .and_then(|a| a.get("browser_download_url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| {
            anyhow!("SHA256SUMS.txt missing from release {tag} — refusing unverified download")
        })?;

    let sums_text = client
        .get(sums_url)
        .send()
        .await
        .context("failed to download SHA256SUMS.txt")?
        .error_for_status()
        .context("SHA256SUMS.txt HTTP error")?
        .text()
        .await?;

    let expected_hash = parse_sha256sums(&sums_text, asset_name)
        .ok_or_else(|| anyhow!("no SHA-256 entry for `{asset_name}` inside SHA256SUMS.txt"))?;

    let bytes = client
        .get(asset_url)
        .send()
        .await
        .with_context(|| format!("failed to download `{asset_name}`"))?
        .error_for_status()
        .with_context(|| format!("HTTP error downloading `{asset_name}`"))?
        .bytes()
        .await?;

    if !verify_sha256_hex(&bytes, &expected_hash) {
        bail!("SHA-256 verification FAILED for `{asset_name}` — downloaded file rejected!");
    }

    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("failed to create download dir {}", dest_dir.display()))?;
    let out_path = dest_dir.join(asset_name);
    std::fs::write(&out_path, &bytes)
        .with_context(|| format!("failed to write {}", out_path.display()))?;

    Ok(DownloadedUpdate {
        version: tag,
        file_path: out_path.display().to_string(),
        sha256_hex: expected_hash,
        verified: true,
        size_bytes: bytes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    async fn setup_engine_with_mock_rpc(mock_url: String) -> MasterMintEngine {
        let storage = Storage::open_in_memory().await.unwrap();
        storage
            .upsert_rpc(&RpcEndpointProfile {
                id: Uuid::new_v4(),
                chain_id: 11155111,
                label: "Mock Sepolia".into(),
                http_url: mock_url,
                ws_url: None,
                priority: 1,
                enabled: true,
                last_latency_ms: None,
            })
            .await
            .unwrap();
        let engine = MasterMintEngine::new(storage, PathBuf::from("test-vault.json"));
        let mut vault = Vault::new();
        vault
            .import_private_key_hex(
                "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
                "Sniper 1",
                "snipers",
            )
            .unwrap();
        engine.set_unlocked_vault(vault).await;
        engine
    }

    #[tokio::test]
    async fn dry_run_and_spend_cap_guardrails_protect_execution() {
        let rpc = MockServer::start_async().await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_feeHistory"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "oldestBlock": "0x1",
                    "baseFeePerGas": ["0x3b9aca00", "0x3b9aca00"],
                    "gasUsedRatio": [0.5],
                    "reward": [["0x3b9aca00", "0x3b9aca00", "0x3b9aca00"]]
                }
            }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_call"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x" }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_estimateGas"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x249f0" }));
        })
        .await;

        let engine = setup_engine_with_mock_rpc(rpc.base_url()).await;

        // 1. Price exceeding safety cap is rejected
        let mut overpriced = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "500000000000000000", // 0.5 ETH > 0.1 ETH default cap
        );
        overpriced.args = vec![CallArg::Uint("1".into())];
        let over_target = engine
            .create_target("Overpriced", None, overpriced)
            .await
            .unwrap();
        let err = engine
            .execute_mint(MintExecutionRequest {
                target_id: over_target.id,
                wallet_group: Some("snipers".into()),
                wallet_addresses: vec![],
                mev_mode_override: None,
                max_gas_gwei_override: None,
                dry_run: true,
                skip_simulation: false,
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Safety cap exceeded"));

        // 2. Valid dry-run succeeds with simulated gas and zero broadcast
        let mut valid_cfg = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "10000000000000000", // 0.01 ETH
        );
        valid_cfg.args = vec![CallArg::Uint("1".into())];
        let valid_target = engine
            .create_target("Valid Mint", None, valid_cfg)
            .await
            .unwrap();

        let report = engine
            .execute_mint(MintExecutionRequest {
                target_id: valid_target.id,
                wallet_group: Some("snipers".into()),
                wallet_addresses: vec![],
                mev_mode_override: None,
                max_gas_gwei_override: None,
                dry_run: true,
                skip_simulation: false,
            })
            .await
            .unwrap();
        assert!(report.dry_run);
        assert_eq!(report.outcomes.len(), 1);
        assert!(report.outcomes[0].tx_hash.is_none());
        assert!(report.outcomes[0].simulation.as_ref().unwrap().success);
        assert_eq!(report.outcomes[0].gas_limit, 180_000); // 150_000 * 1.20
    }

    #[tokio::test]
    async fn live_mint_and_receipt_token_id_parsing_end_to_end() {
        let rpc = MockServer::start_async().await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_feeHistory"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "oldestBlock": "0x1",
                    "baseFeePerGas": ["0x3b9aca00", "0x3b9aca00"],
                    "gasUsedRatio": [0.5],
                    "reward": [["0x3b9aca00", "0x3b9aca00", "0x3b9aca00"]]
                }
            }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_call"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x" }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_estimateGas"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x186a0" }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_getTransactionCount"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x3" }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_sendRawTransaction"}"#);
            then.status(200).json_body(
                serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0xmintedhash" }),
            );
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_getTransactionReceipt"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "status": "0x1",
                    "blockNumber": "0x10",
                    "gasUsed": "0x15f90",
                    "logs": [{
                        "topics": [
                            "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef",
                            "0x0000000000000000000000000000000000000000000000000000000000000000",
                            "0x000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                            "0x0000000000000000000000000000000000000000000000000000000000000063"
                        ],
                        "data": "0x"
                    }]
                }
            }));
        })
        .await;

        let engine = setup_engine_with_mock_rpc(rpc.base_url()).await;
        let mut settings = engine.load_settings().await.unwrap();
        settings.safety.allow_live_execution = true;
        engine.save_settings(&settings).await.unwrap();

        let mut cfg = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "10000000000000000",
        );
        cfg.args = vec![CallArg::Uint("1".into())];
        let target = engine.create_target("Live Drop", None, cfg).await.unwrap();
        engine.arm_target(target.id).await.unwrap();

        let report = engine
            .execute_mint(MintExecutionRequest {
                target_id: target.id,
                wallet_group: Some("snipers".into()),
                wallet_addresses: vec![],
                mev_mode_override: None,
                max_gas_gwei_override: None,
                dry_run: false,
                skip_simulation: false,
            })
            .await
            .unwrap();

        assert!(!report.dry_run);
        assert_eq!(report.outcomes[0].tx_hash.as_deref(), Some("0xmintedhash"));
        assert_eq!(report.outcomes[0].nonce, Some(3));

        // Speedup (RBF) flow while tx is still Pending
        let speedup_dry = engine.speedup_tx("0xmintedhash", 25, true).await.unwrap();
        assert!(speedup_dry.contains("DRY_RUN: speedup nonce 3"));
        let speedup_hash = engine.speedup_tx("0xmintedhash", 25, false).await.unwrap();
        assert_eq!(speedup_hash, "0xmintedhash");

        let status = engine.tx_status(11155111, "0xmintedhash").await.unwrap();
        assert_eq!(status.status, TxStatus::Confirmed);
        assert_eq!(status.minted_token_ids, vec!["99".to_string()]);

        // Already-confirmed txs cannot be sped up or cancelled
        assert!(engine.speedup_tx("0xmintedhash", 25, true).await.is_err());
        assert!(engine.cancel_tx("0xmintedhash", 25, true).await.is_err());
    }

    #[tokio::test]
    async fn live_mint_and_disperse_blocked_when_allow_live_disabled() {
        let rpc = MockServer::start_async().await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_feeHistory"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "oldestBlock": "0x1",
                    "baseFeePerGas": ["0x3b9aca00", "0x3b9aca00"],
                    "gasUsedRatio": [0.5],
                    "reward": [["0x3b9aca00", "0x3b9aca00", "0x3b9aca00"]]
                }
            }));
        })
        .await;

        let engine = setup_engine_with_mock_rpc(rpc.base_url()).await;
        // Default settings have allow_live_execution = false
        let mut cfg = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "10000000000000000",
        );
        cfg.args = vec![CallArg::Uint("1".into())];
        let target = engine.create_target("Guarded", None, cfg).await.unwrap();

        let err = engine
            .execute_mint(MintExecutionRequest {
                target_id: target.id,
                wallet_group: Some("snipers".into()),
                wallet_addresses: vec![],
                mev_mode_override: None,
                max_gas_gwei_override: None,
                dry_run: false,
                skip_simulation: false,
            })
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("Safety policy blocks live execution")
        );

        let disp_err = engine
            .disperse_eth(
                11155111,
                "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266",
                &["0x70997970c51812dc3a010c7d01b50e0d17dc79c8".into()],
                1_000_000_000_000_000,
                false,
            )
            .await
            .unwrap_err();
        assert!(
            disp_err
                .to_string()
                .contains("Safety policy blocks live disperse")
        );
    }

    #[tokio::test]
    async fn parallel_multi_wallet_isolates_per_wallet_errors() {
        let rpc = MockServer::start_async().await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_feeHistory"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "oldestBlock": "0x1",
                    "baseFeePerGas": ["0x3b9aca00", "0x3b9aca00"],
                    "gasUsedRatio": [0.5],
                    "reward": [["0x3b9aca00", "0x3b9aca00", "0x3b9aca00"]]
                }
            }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_getTransactionCount"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x1" }));
        })
        .await;
        rpc.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_sendRawTransaction"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0xok1" }));
        })
        .await;

        let engine = setup_engine_with_mock_rpc(rpc.base_url()).await;
        let mut settings = engine.load_settings().await.unwrap();
        settings.safety.allow_live_execution = true;
        settings.safety.require_simulation = false;
        engine.save_settings(&settings).await.unwrap();

        let mut cfg = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "0",
        );
        cfg.args = vec![CallArg::Uint("1".into())];
        cfg.safety.require_simulation = false;
        let target = engine.create_target("Multi", None, cfg).await.unwrap();

        // Wallet 1 is in vault, Wallet 2 is NOT in vault
        let report = engine
            .execute_mint(MintExecutionRequest {
                target_id: target.id,
                wallet_group: None,
                wallet_addresses: vec![
                    "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into(),
                    "0x000000000000000000000000000000000000dead".into(),
                ],
                mev_mode_override: None,
                max_gas_gwei_override: None,
                dry_run: false,
                skip_simulation: true,
            })
            .await
            .unwrap();

        assert_eq!(report.outcomes.len(), 2);
        assert_eq!(report.outcomes[0].tx_hash.as_deref(), Some("0xok1"));
        assert!(report.outcomes[0].error.is_none());
        assert!(report.outcomes[1].tx_hash.is_none());
        assert!(report.outcomes[1].error.is_some());
    }

    #[test]
    fn matches_pending_tx_enforces_contract_from_and_selector() {
        let tx = serde_json::json!({
            "to": "0x1111111111111111111111111111111111111111",
            "from": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "input": "0xa0712d680000000000000000000000000000000000000000000000000000000000000001"
        });
        assert!(matches_pending_tx(
            &tx,
            "0x1111111111111111111111111111111111111111",
            Some("0xAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
            Some("0xa0712d68")
        ));
        // Wrong contract
        assert!(!matches_pending_tx(
            &tx,
            "0x2222222222222222222222222222222222222222",
            None,
            None
        ));
        // Wrong sender
        assert!(!matches_pending_tx(
            &tx,
            "0x1111111111111111111111111111111111111111",
            Some("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            None
        ));
        // Wrong selector
        assert!(!matches_pending_tx(
            &tx,
            "0x1111111111111111111111111111111111111111",
            None,
            Some("0xdeadbeef")
        ));
    }

    #[test]
    fn github_repo_normalization_and_semver_compare() {
        assert_eq!(
            normalize_github_repo("https://github.com/alice/MasterMint.git/").as_deref(),
            Some("alice/MasterMint")
        );
        assert_eq!(
            normalize_github_repo("alice/MasterMint").as_deref(),
            Some("alice/MasterMint")
        );
        assert_eq!(normalize_github_repo("just-a-name"), None);
        assert_eq!(normalize_github_repo(""), None);

        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "not-a-version"));
    }

    #[tokio::test]
    async fn check_github_release_handles_unconfigured_repo() {
        let res = check_github_release("0.1.0", None).await.unwrap();
        assert!(!res.update_available);
        assert!(res.repo.is_none());
        assert!(res.status_message.contains("not configured"));
    }

    #[tokio::test]
    async fn presigned_snipe_prepares_and_fires_ultra_fast() {
        let server = MockServer::start_async().await;
        server.mock(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_chainId"}"#);
            then.status(200)
                .json_body(serde_json::json!({"jsonrpc":"2.0","id":1,"result":"0xaa36a7"}));
        });
        server.mock(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_feeHistory"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc":"2.0","id":1,"result":{
                    "baseFeePerGas":["0x3b9aca00","0x3b9aca00"],
                    "gasUsedRatio":[0.5],
                    "reward":[["0x3b9aca00","0x3b9aca00","0x3b9aca00"]]
                }
            }));
        });
        server.mock(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_getTransactionCount"}"#);
            then.status(200)
                .json_body(serde_json::json!({"jsonrpc":"2.0","id":1,"result":"0x7"}));
        });
        server.mock(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_sendRawTransaction"}"#);
            then.status(200)
                .json_body(serde_json::json!({"jsonrpc":"2.0","id":1,"result":"0xdeadbeef"}));
        });

        let engine = setup_engine_with_mock_rpc(server.url("/")).await;
        let pw = SecretString::from("test-pw".to_string());
        engine.unlock_or_create_vault(&pw).await.unwrap();
        let meta = engine
            .import_private_key(
                "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
                "SnipeWallet",
                "snipers",
                Some(&pw),
            )
            .await
            .unwrap();

        let mut cfg = MintConfig::minimal(
            11155111,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "0",
        );
        cfg.args = vec![CallArg::Uint("1".into())];
        cfg.wallet_addresses = vec![meta.address.clone()];
        cfg.gas_limit_override = Some(120_000);
        cfg.safety.allow_live_execution = true;
        let mut settings = engine.load_settings().await.unwrap();
        settings.safety.allow_live_execution = true;
        engine.save_settings(&settings).await.unwrap();

        let target = engine.create_target("Presign", None, cfg).await.unwrap();
        let req = MintExecutionRequest {
            target_id: target.id,
            wallet_group: None,
            wallet_addresses: vec![meta.address],
            mev_mode_override: None,
            max_gas_gwei_override: None,
            dry_run: false,
            skip_simulation: true,
        };
        let bundle = engine.prepare_presigned_snipe(&req).await.unwrap();
        assert_eq!(bundle.items.len(), 1);
        assert_eq!(bundle.items[0].nonce, 7);

        let report = engine.fire_presigned_snipe(bundle).await.unwrap();
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(report.outcomes[0].tx_hash.as_deref(), Some("0xdeadbeef"));
        assert!(
            report.elapsed_ms < 250,
            "expected ultra-fast mock dispatch, got {}ms",
            report.elapsed_ms
        );
    }

    #[test]
    fn extract_nft_contract_from_seadrop_receipt_and_explorer_urls() {
        let receipt = serde_json::json!({
            "to": "0x00005ea00ac477b1030ce78506496e8c2de24bf5",
            "logs": [
                {
                    "address": "0x2182a3f75c9a3839368070f481c7d41d460041cb",
                    "topics": [
                        "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef",
                        "0x0000000000000000000000000000000000000000000000000000000000000000",
                        "0x000000000000000000000000ff1cdce8d03d2b7292e53d137d68f108365dd2b3",
                        "0x0000000000000000000000000000000000000000000000000000000000000003"
                    ],
                    "data": "0x"
                }
            ]
        });
        assert_eq!(
            extract_minted_nft_contract(&receipt, "3").as_deref(),
            Some("0x2182a3f75c9a3839368070f481c7d41d460041cb")
        );

        // Even if configured explorer wrongly points at Ethereum mainnet etherscan.io,
        // Base Sepolia (84532) must resolve to sepolia.basescan.org.
        assert_eq!(
            ChainRegistry::explorer_tx_url(84532, "0xabc", Some("https://etherscan.io")),
            "https://sepolia.basescan.org/tx/0xabc"
        );
        assert_eq!(
            ChainRegistry::explorer_nft_url(84532, "0x2182", "3", None),
            "https://sepolia.basescan.org/nft/0x2182/3"
        );
        assert_eq!(
            ChainRegistry::explorer_tx_url(502, "sig123", None),
            "https://solscan.io/tx/sig123?cluster=devnet"
        );
        assert_eq!(
            ChainRegistry::explorer_tx_url(97, "0xdef", None),
            "https://testnet.bscscan.com/tx/0xdef"
        );

        // Verify base64 SVG data URI decoding.
        use base64::Engine as _;
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>"#;
        let uri = format!(
            "data:image/svg+xml;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(svg)
        );
        let (decoded, is_svg) = decode_data_image_uri(&uri).unwrap();
        assert!(is_svg);
        assert_eq!(std::str::from_utf8(&decoded).unwrap(), svg);
    }

    #[test]
    fn provider_presets_generate_valid_multi_chain_urls() {
        let alchemy = build_provider_rpc_profiles(RpcProviderPreset::Alchemy, "demo_key").unwrap();
        assert!(alchemy.len() >= 15);
        assert!(alchemy.iter().all(|p| p.priority == 1));
        assert!(alchemy.iter().any(|p| p.chain_id == 84532
            && p.http_url == "https://base-sepolia.g.alchemy.com/v2/demo_key"
            && p.ws_url.as_deref() == Some("wss://base-sepolia.g.alchemy.com/v2/demo_key")));
        assert!(alchemy.iter().any(|p| p.chain_id == 4663
            && p.http_url == "https://robinhood-mainnet.g.alchemy.com/v2/demo_key"
            && p.ws_url.as_deref() == Some("wss://robinhood-mainnet.g.alchemy.com/v2/demo_key")));
        assert!(alchemy.iter().any(|p| p.chain_id == 46630
            && p.http_url == "https://robinhood-testnet.g.alchemy.com/v2/demo_key"
            && p.ws_url.as_deref() == Some("wss://robinhood-testnet.g.alchemy.com/v2/demo_key")));

        let helius = build_provider_rpc_profiles(RpcProviderPreset::Helius, "hkey").unwrap();
        assert_eq!(helius.len(), 2);
        assert!(
            helius
                .iter()
                .any(|p| p.chain_id == 501 && p.http_url.contains("helius-rpc.com"))
        );
        assert!(build_provider_rpc_profiles(RpcProviderPreset::Infura, "   ").is_err());
    }

    #[tokio::test]
    async fn multicall3_batch_balance_uses_single_eth_call() {
        use httpmock::prelude::*;

        let server = MockServer::start();
        let w1 = "0x1111111111111111111111111111111111111111";
        let w2 = "0x2222222222222222222222222222222222222222";
        let pool = RpcPool::single(server.url("/rpc"), None).unwrap();

        // Construct ABI-encoded Result[] return for aggregate3 with 2 balances: 1 wei and 255 wei.
        let mut word = String::from("0x");
        word.push_str(&format!("{:064x}", 32)); // array offset
        word.push_str(&format!("{:064x}", 2)); // array length
        word.push_str(&format!("{:064x}", 64)); // elem[0] offset
        word.push_str(&format!("{:064x}", 224)); // elem[1] offset
        // elem[0]: (success=true, bytes_offset=64, bytes_len=32, value=1)
        word.push_str(&format!("{:064x}", 1));
        word.push_str(&format!("{:064x}", 64));
        word.push_str(&format!("{:064x}", 32));
        word.push_str(&format!("{:064x}", 1));
        // elem[1]: (success=true, bytes_offset=64, bytes_len=32, value=255)
        word.push_str(&format!("{:064x}", 1));
        word.push_str(&format!("{:064x}", 64));
        word.push_str(&format!("{:064x}", 32));
        word.push_str(&format!("{:064x}", 255));

        let m = server.mock(|when, then| {
            when.method(POST)
                .path("/rpc")
                .json_body_includes(r#"{"method":"eth_call"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": word
            }));
        });

        let wallets = vec![
            StoredWalletMeta {
                address: w1.to_string(),
                label: "W1".to_string(),
                group_name: "g".to_string(),
                derivation_path: None,
                created_at: Utc::now(),
            },
            StoredWalletMeta {
                address: w2.to_string(),
                label: "W2".to_string(),
                group_name: "g".to_string(),
                derivation_path: None,
                created_at: Utc::now(),
            },
        ];

        let balances = try_multicall3_eth_balances(&pool, &wallets).await.unwrap();
        assert_eq!(balances, vec![1u128, 255u128]);
        m.assert_calls(1);
    }

    #[tokio::test]
    async fn rpc_provider_keys_persist_and_isolate_per_provider() {
        let storage = Storage::open_in_memory().await.unwrap();
        let engine = MasterMintEngine::new(storage, PathBuf::from("test-vault-unused.json"));

        let n_alchemy = engine
            .apply_rpc_provider_preset(RpcProviderPreset::Alchemy, "alc_secret_1")
            .await
            .unwrap();
        assert!(n_alchemy >= 15);

        let settings = engine.load_settings().await.unwrap();
        assert_eq!(
            settings
                .rpc_provider_keys
                .get("alchemy")
                .map(String::as_str),
            Some("alc_secret_1")
        );
        assert!(!settings.rpc_provider_keys.contains_key("drpc"));

        let n_drpc = engine
            .apply_rpc_provider_preset(RpcProviderPreset::Drpc, "drpc_secret_2")
            .await
            .unwrap();
        assert!(n_drpc >= 10);

        let settings2 = engine.load_settings().await.unwrap();
        assert_eq!(
            settings2
                .rpc_provider_keys
                .get("alchemy")
                .map(String::as_str),
            Some("alc_secret_1")
        );
        assert_eq!(
            settings2.rpc_provider_keys.get("drpc").map(String::as_str),
            Some("drpc_secret_2")
        );

        let removed = engine
            .remove_rpc_provider_preset(RpcProviderPreset::Drpc)
            .await
            .unwrap();
        assert_eq!(removed, n_drpc);

        let settings3 = engine.load_settings().await.unwrap();
        assert!(!settings3.rpc_provider_keys.contains_key("drpc"));
        assert_eq!(
            settings3
                .rpc_provider_keys
                .get("alchemy")
                .map(String::as_str),
            Some("alc_secret_1")
        );
    }

    #[test]
    fn sha256sums_parser_and_verifier_catch_tampering() {
        let payload = b"MasterMint verified installer payload";
        let sums = "\u{feff}e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  other.exe\n\
                    aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  MasterMint-Setup.exe\n";
        assert_eq!(
            parse_sha256sums(sums, "MasterMint-Setup.exe").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(parse_sha256sums(sums, "missing.exe").is_none());

        use sha2::{Digest, Sha256};
        let good = hex::encode(Sha256::digest(payload));
        assert!(verify_sha256_hex(payload, &good));
        assert!(!verify_sha256_hex(b"tampered!", &good));
    }
}
