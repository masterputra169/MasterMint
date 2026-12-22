mod mcp;

use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use engine::bridge::BridgeQuoteRequest;
use engine::btc_ordinals::{BtcNetwork, BtcWallet, DEFAULT_POSTAGE_SATS, InscriptionPayload};
use engine::seaport::{ListingBuildRequest, OPENSEA_DEFAULT_FEE_BPS};
use engine::solana_mint::{DEFAULT_SOLANA_MAINNET_RPC, SolanaKeypair, SolanaMintRequest};
use engine::{
    BackrunRequest, MasterMintEngine, MintExecutionRequest, NftSweepRequest,
    OPENSEA_CONDUIT_ADDRESS, ScheduledMintOptions,
};
use mastermint_core::{
    CallArg, ChainConfig, ChainFamily, ChainRegistry, GasStrategy, MevMode, MintConfig,
    RpcEndpointProfile, TriggerMode, format_countdown_ms, format_local_datetime, local_tz_label,
    parse_schedule_time_local_ms, parse_wei,
};
use secrecy::SecretString;
use serde::Serialize;
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "mastermint",
    version,
    about = "MasterMint — Full-Rust EVM NFT Minting Bot CLI & AI-Agent MCP Server"
)]
struct Cli {
    /// Emit structured JSON output for scripts and AI agents.
    #[arg(long, global = true)]
    json: bool,

    /// Vault password (or set MASTERMINT_VAULT_PASSWORD).
    #[arg(
        long,
        env = "MASTERMINT_VAULT_PASSWORD",
        global = true,
        hide_env_values = true
    )]
    vault_password: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Detect NFT contract, ABI, mint functions, and price from URL or contract address.
    Detect {
        input: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    /// Inspect or read on-chain contract state.
    Contract {
        #[command(subcommand)]
        action: ContractAction,
    },
    /// Manage encrypted multi-wallet vault, HD derivation, balances, disperse & sweep.
    Wallet {
        #[command(subcommand)]
        action: WalletAction,
    },
    /// Manage multi-chain RPC endpoints and benchmark latencies.
    Rpc {
        #[command(subcommand)]
        action: RpcAction,
    },
    /// Fetch live EIP-1559 gas quotes.
    Gas {
        #[command(subcommand)]
        action: GasAction,
    },
    /// Manage NFT mint targets (create, list, delete, arm, disarm).
    Target {
        #[command(subcommand)]
        action: TargetAction,
    },
    /// Run pre-flight eth_call + gas simulation for a target.
    Simulate {
        #[arg(long)]
        target: Uuid,
        #[arg(long)]
        wallet: Option<String>,
    },
    /// Check per-wallet whitelist/allowlist, balance, and simulation eligibility for a target.
    Eligibility {
        #[arg(long)]
        target: Uuid,
        #[arg(long)]
        wallets: Option<String>,
        /// Optional path to a local allowlist JSON or CSV file.
        #[arg(long)]
        allowlist: Option<String>,
    },
    /// Execute a mint target (defaults to --dry-run unless --live --yes is passed).
    Mint {
        #[arg(long)]
        target: Uuid,
        #[arg(long)]
        wallets: Option<String>,
        #[arg(long, value_enum)]
        mev: Option<CliMevMode>,
        #[arg(long)]
        max_gas_gwei: Option<u64>,
        /// Authorize live on-chain broadcast (requires --yes and enabled safety policy).
        #[arg(long)]
        live: bool,
        /// Confirm live execution non-interactively.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        skip_simulation: bool,
        /// Skip wallets that fail whitelist/balance/simulation eligibility checks.
        #[arg(long)]
        only_eligible: bool,
        /// Optional local allowlist JSON/CSV file used with --only-eligible.
        #[arg(long)]
        allowlist: Option<String>,
    },
    /// Arm and snipe a target automatically when its trigger (or --at clock timer) fires.
    Snipe {
        #[arg(long)]
        target: Uuid,
        /// Schedule mint at a clock time on ANY platform (e.g. "2026-12-23 02:30:00", "02:30:00", "+1m", RFC3339, or unix).
        #[arg(long)]
        at: Option<String>,
        /// Pre-sign lead window in milliseconds before --at fires (default 3000ms).
        #[arg(long, default_value_t = 3000)]
        lead_ms: u64,
        /// Fine-tune firing offset in milliseconds relative to --at (e.g. -150 or +200).
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        offset_ms: i64,
        #[arg(long, default_value_t = 300)]
        max_wait_secs: u64,
        #[arg(long)]
        wallets: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Artemis-style mempool auto-backrun sniper watching for flipSaleState()/unpause()/updatePublicDrop().
    Backrun {
        #[arg(long)]
        target: Uuid,
        #[arg(long)]
        wallets: Option<String>,
        /// Optional deployer/owner address filter.
        #[arg(long)]
        deployer: Option<String>,
        /// Comma-separated custom activation signatures or 0x selectors (defaults to canonical catalog).
        #[arg(long)]
        selectors: Option<String>,
        /// Route via Flashbots Private Bundle on Ethereum Mainnet/Sepolia.
        #[arg(long)]
        bundle: bool,
        #[arg(long)]
        only_eligible: bool,
        #[arg(long)]
        allowlist: Option<String>,
        #[arg(long, default_value_t = 300)]
        max_wait_secs: u64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Solana Candy Machine v3 / Core + Jito Bundle minting tools.
    Solana {
        #[command(subcommand)]
        action: SolanaAction,
    },
    /// Bitcoin Taproot Ordinals, BRC-20 & Runes commit-reveal minter + Mempool.space tools.
    Btc {
        #[command(subcommand)]
        action: BtcAction,
    },
    /// Run Contract Security & Honeypot Guard audit (ABI + bytecode opcodes + live paused check).
    Audit {
        contract: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    /// Post-Mint Auto-Consolidate: sweep ERC-721 / ERC-1155 NFTs from burner wallets to one vault.
    SweepNft {
        #[arg(long)]
        contract: String,
        #[arg(long)]
        to: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        /// `erc721` or `erc1155`
        #[arg(long, default_value = "erc721")]
        standard: String,
        #[arg(long)]
        wallets: Option<String>,
        /// Comma-separated Token IDs (leave empty to auto-discover from confirmed local mint history).
        #[arg(long)]
        token_ids: Option<String>,
        /// Quantity per ERC-1155 token (0 = full balance).
        #[arg(long, default_value_t = 0)]
        amount: u128,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Seaport 1.6 Auto-Listing, Floor Price & Best WETH Offer market tools.
    Market {
        #[command(subcommand)]
        action: MarketAction,
    },
    /// Metadata Reveal Watcher & Statistical / OpenRarity Ranker.
    Rarity {
        #[command(subcommand)]
        action: RarityAction,
    },
    /// NFT Approval & Revoke Manager (scan isApprovedForAll, 1-click Approve Seaport, Revoke all).
    Approvals {
        #[command(subcommand)]
        action: ApprovalAction,
    },
    /// Trending & Stealth Mint Radar: scan latest on-chain blocks for surging ERC-721/1155 mints.
    Radar {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long, default_value_t = 5)]
        blocks: u64,
        #[arg(long, default_value_t = 15)]
        top: usize,
    },
    /// Cross-Chain Relay Auto-Bridge & Gas Refuel (ETH <-> Base <-> Arbitrum <-> BNB).
    Bridge {
        #[command(subcommand)]
        action: BridgeAction,
    },
    /// Portfolio & PnL Ledger (win rate, mint spend, gas spend, NFT count, CSV export).
    Pnl {
        #[arg(long)]
        csv: Option<String>,
    },
    /// Start the two-way Telegram Remote Control Bot daemon (locked to your Chat ID).
    Telegram {
        #[command(subcommand)]
        action: TelegramAction,
    },
    /// Emergency Kill Switch: immediately disarm all targets and disable live execution.
    Kill,
    /// Check transaction receipt/token IDs or cancel pending transactions via RBF.
    Tx {
        #[command(subcommand)]
        action: TxAction,
    },
    /// View or configure AI-agent / CLI safety guardrails (spend caps, gas cap, live toggle).
    Safety {
        #[command(subcommand)]
        action: SafetyAction,
    },
    /// Manage blockchains (list, add, edit, delete, reset defaults).
    Chains {
        #[command(subcommand)]
        action: Option<ChainAction>,
    },
    /// EIP-7702 (Pectra) gas sponsorship & Type-4 atomic batch mint helpers.
    Eip7702 {
        #[command(subcommand)]
        action: Eip7702Action,
    },
    /// Sequential MEV bundle simulation (`mev_simBundle`) & multi-builder fan-out.
    Mev {
        #[command(subcommand)]
        action: MevAction,
    },
    /// Start the Model Context Protocol (MCP) stdio server for AI agents.
    Mcp,
}

#[derive(Subcommand)]
enum Eip7702Action {
    /// Sign an EIP-7702 (MAGIC = 0x05) delegation authorization tuple using a vault wallet.
    SignAuth {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        wallet: String,
        #[arg(long)]
        delegate: String,
        #[arg(long)]
        nonce: Option<u64>,
    },
    /// Build, sign, and optionally broadcast an EIP-7702 Type-4 (0x04) sponsored batch mint tx.
    BuildType4 {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        sponsor: String,
        #[arg(long)]
        delegator: String,
        #[arg(long)]
        delegate: String,
        #[arg(long)]
        target: String,
        #[arg(long, default_value = "0x")]
        calldata: String,
        #[arg(long, default_value = "0")]
        value_wei: String,
        #[arg(long, default_value_t = 300_000)]
        gas_limit: u64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum MevAction {
    /// Simulate a raw signed tx bundle via `mev_simBundle` and optionally fan out to Flashbots + Titan + Beaverbuild.
    SimBundle {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long, value_delimiter = ',')]
        txs: Vec<String>,
        #[arg(long)]
        block: Option<u64>,
        #[arg(long)]
        relay: Option<String>,
        #[arg(long)]
        send: bool,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum SolanaAction {
    /// Generate a new Ed25519 Solana keypair.
    GenerateWallet,
    /// Inspect an on-chain Candy Machine v3 or MPL Core Candy Machine account.
    Inspect {
        #[arg(long)]
        candy_machine: String,
        #[arg(long)]
        rpc: Option<String>,
    },
    /// Mint from a Solana Candy Machine (supports ComputeBudget priority fees + Jito Bundles).
    Mint {
        #[arg(long)]
        candy_machine: String,
        /// Base58 secret key or Solana CLI JSON byte array (or env MASTERMINT_SOLANA_KEYPAIR).
        #[arg(long, env = "MASTERMINT_SOLANA_KEYPAIR")]
        keypair: String,
        #[arg(long)]
        rpc: Option<String>,
        #[arg(long)]
        jito_url: Option<String>,
        #[arg(long)]
        candy_guard: Option<String>,
        #[arg(long)]
        collection_mint: Option<String>,
        #[arg(long)]
        group: Option<String>,
        #[arg(long, default_value_t = 400_000)]
        compute_limit: u32,
        #[arg(long, default_value_t = 50_000)]
        compute_price: u64,
        /// Jito Block Engine tip in lamports (> 0 routes atomically via Jito sendBundle).
        #[arg(long, default_value_t = 0)]
        jito_tip: u64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Generate Yellowstone Geyser gRPC & enhanced WS subscription payloads for a Candy Machine or program.
    StreamInfo {
        #[arg(long, default_value = "wss://api.mainnet-beta.solana.com")]
        ws_url: String,
        #[arg(long)]
        x_token: Option<String>,
        #[arg(long)]
        account: Vec<String>,
        #[arg(long)]
        program: Vec<String>,
    },
}

#[derive(Subcommand)]
enum BtcAction {
    /// Generate a new Bitcoin Taproot (bc1p/tb1p) keypair.
    GenerateWallet {
        #[arg(long, default_value = "mainnet")]
        network: String,
    },
    /// Fetch live recommended sat/vB fee rates from Mempool.space.
    Fees {
        #[arg(long, default_value = "mainnet")]
        network: String,
        #[arg(long)]
        api_url: Option<String>,
    },
    /// List confirmed/unconfirmed UTXOs for a Bitcoin address.
    Utxos {
        #[arg(long)]
        address: String,
        #[arg(long, default_value = "mainnet")]
        network: String,
        #[arg(long)]
        api_url: Option<String>,
    },
    /// Build, sign, and optionally broadcast a Taproot Ordinals / BRC-20 Commit+Reveal inscription.
    Inscribe {
        /// Bitcoin WIF or 64-char hex secret key (or env MASTERMINT_BTC_KEY).
        #[arg(long, env = "MASTERMINT_BTC_KEY")]
        key: String,
        /// `brc20` or `text`
        #[arg(long, default_value = "brc20")]
        mode: String,
        #[arg(long)]
        tick: Option<String>,
        #[arg(long)]
        amt: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        recipient: Option<String>,
        #[arg(long)]
        fee_rate: Option<u64>,
        #[arg(long, default_value_t = DEFAULT_POSTAGE_SATS)]
        postage: u64,
        #[arg(long, default_value = "mainnet")]
        network: String,
        #[arg(long)]
        api_url: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Build, sign, and optionally broadcast a single-tx Bitcoin Runes Runestone mint.
    MintRune {
        #[arg(long, env = "MASTERMINT_BTC_KEY")]
        key: String,
        /// Rune ID in `BLOCK:TX` format (e.g. `840000:3`).
        #[arg(long)]
        rune_id: String,
        #[arg(long)]
        recipient: Option<String>,
        #[arg(long)]
        fee_rate: Option<u64>,
        #[arg(long, default_value_t = DEFAULT_POSTAGE_SATS)]
        postage: u64,
        #[arg(long, default_value = "mainnet")]
        network: String,
        #[arg(long)]
        api_url: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Split a large Bitcoin UTXO into N equal clean UTXOs for parallel minting.
    SplitUtxos {
        #[arg(long, env = "MASTERMINT_BTC_KEY")]
        key: String,
        #[arg(long)]
        count: usize,
        #[arg(long)]
        amount_sats: u64,
        #[arg(long)]
        fee_rate: Option<u64>,
        #[arg(long, default_value = "mainnet")]
        network: String,
        #[arg(long)]
        api_url: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum MarketAction {
    /// Fetch live Floor Price, Best WETH Offer, and Flip Spread from OpenSea / Reservoir.
    Stats {
        /// OpenSea collection slug or 0x contract address.
        query: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    /// Sign (and optionally submit) a Seaport 1.6 EIP-712 NFT listing order.
    List {
        #[arg(long)]
        contract: String,
        #[arg(long)]
        token_id: String,
        #[arg(long)]
        wallet: String,
        /// Listing price in ETH (e.g. `0.25`).
        #[arg(long)]
        price_eth: f64,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        erc1155: bool,
        #[arg(long, default_value_t = 1)]
        quantity: u64,
        #[arg(long, default_value_t = 24)]
        duration_hours: u64,
        #[arg(long, default_value_t = OPENSEA_DEFAULT_FEE_BPS)]
        marketplace_fee_bps: u16,
        #[arg(long, default_value_t = 0)]
        royalty_bps: u16,
        #[arg(long)]
        royalty_recipient: Option<String>,
        #[arg(long)]
        mint_cost_eth: Option<f64>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum RarityAction {
    /// Check if an NFT collection has revealed its metadata (`tokenURI` + trait analysis).
    Reveal {
        #[arg(long)]
        contract: String,
        #[arg(long, default_value_t = 1)]
        token_id: u64,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        ipfs_gateway: Option<String>,
    },
    /// Fetch metadata concurrently for a token ID range and compute Statistical & OpenRarity rankings.
    Rank {
        #[arg(long)]
        contract: String,
        #[arg(long, default_value_t = 1)]
        start: u64,
        #[arg(long, default_value_t = 50)]
        end: u64,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        ipfs_gateway: Option<String>,
        /// Optional path to export the full ranking table as CSV.
        #[arg(long)]
        csv: Option<String>,
    },
}

#[derive(Subcommand)]
enum ApprovalAction {
    /// Scan `isApprovedForAll` across Vault wallets for OpenSea Conduit, Seaport 1.6, Blur, or custom operator.
    Scan {
        #[arg(long)]
        contract: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        wallets: Option<String>,
        #[arg(long)]
        operator: Option<String>,
    },
    /// Approve an operator (default: OpenSea Seaport Conduit) via `setApprovalForAll(op, true)`.
    Approve {
        #[arg(long)]
        contract: String,
        #[arg(long, default_value = OPENSEA_CONDUIT_ADDRESS)]
        operator: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        wallets: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Revoke an operator via `setApprovalForAll(op, false)` across Vault wallets.
    Revoke {
        #[arg(long)]
        contract: String,
        #[arg(long, default_value = OPENSEA_CONDUIT_ADDRESS)]
        operator: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        wallets: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum BridgeAction {
    /// Fetch an instant cross-chain ETH bridge / gas-refuel quote via Relay Protocol.
    Quote {
        #[arg(long)]
        from_chain: String,
        #[arg(long)]
        to_chain: String,
        #[arg(long)]
        wallet: String,
        #[arg(long)]
        recipient: Option<String>,
        #[arg(long)]
        amount_eth: f64,
    },
    /// Execute (or dry-run simulate) a Relay cross-chain ETH bridge from a Vault wallet.
    Execute {
        #[arg(long)]
        from_chain: String,
        #[arg(long)]
        to_chain: String,
        #[arg(long)]
        wallet: String,
        #[arg(long)]
        recipient: Option<String>,
        #[arg(long)]
        amount_eth: f64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum TelegramAction {
    /// Run the two-way Telegram Remote Control Bot (reads saved settings if --token/--chat-id omitted).
    Run {
        #[arg(long, env = "MASTERMINT_TELEGRAM_TOKEN")]
        token: Option<String>,
        #[arg(long, env = "MASTERMINT_TELEGRAM_CHAT_ID")]
        chat_id: Option<String>,
    },
}

#[derive(Subcommand)]
enum ContractAction {
    Read {
        address: String,
        #[arg(long)]
        sig: String,
        #[arg(long, default_value = "[]")]
        args_json: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
}

#[derive(Subcommand)]
enum WalletAction {
    List,
    /// Delete a wallet from the encrypted vault and local database.
    Delete {
        address: String,
    },
    Create {
        #[arg(long, default_value_t = 1)]
        count: u32,
        #[arg(long, default_value = "Wallet")]
        label: String,
        #[arg(long, default_value = "default")]
        group: String,
        #[arg(long)]
        mnemonic: Option<String>,
    },
    ImportKey {
        #[arg(long)]
        private_key: String,
        #[arg(long, default_value = "Imported")]
        label: String,
        #[arg(long, default_value = "default")]
        group: String,
    },
    ImportKeystore {
        #[arg(long)]
        path: String,
        #[arg(long)]
        keystore_password: String,
        #[arg(long, default_value = "Keystore")]
        label: String,
        #[arg(long, default_value = "default")]
        group: String,
    },
    Balance {
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    Disperse {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        from: String,
        #[arg(long, value_delimiter = ',')]
        to: Vec<String>,
        #[arg(long)]
        amount_wei: String,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    Sweep {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long, default_value = "default")]
        group: String,
        #[arg(long)]
        destination: String,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum RpcAction {
    List {
        #[arg(long)]
        chain: Option<String>,
    },
    Add {
        #[arg(long)]
        chain: String,
        #[arg(long)]
        label: String,
        #[arg(long)]
        http_url: String,
        #[arg(long)]
        ws_url: Option<String>,
        #[arg(long, default_value_t = 5)]
        priority: u32,
    },
    Remove {
        id: Uuid,
    },
    Bench {
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    /// Quick-configure Priority-1 HTTP + WSS RPCs across all supported chains using one API key.
    ApplyPreset {
        /// alchemy, infura, drpc, or helius
        #[arg(long)]
        provider: String,
        #[arg(long)]
        api_key: String,
    },
}

#[derive(Subcommand)]
enum GasAction {
    Quote {
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long, value_enum, default_value_t = CliGasMode::Standard)]
        mode: CliGasMode,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum TargetAction {
    List,
    Create {
        #[arg(long)]
        label: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
        #[arg(long)]
        contract: String,
        #[arg(long, default_value = "mint()")]
        sig: String,
        #[arg(long, default_value = "0")]
        value_wei: String,
        #[arg(long, default_value = "[]")]
        args_json: String,
        #[arg(long)]
        wallet_group: Option<String>,
        #[arg(long)]
        trigger_block: Option<u64>,
        #[arg(long)]
        trigger_timestamp: Option<u64>,
        /// Human-readable clock time trigger (e.g. "2026-12-23 02:30:00", "02:30:00", "+1m", RFC3339).
        #[arg(long)]
        trigger_at: Option<String>,
        #[arg(long, value_enum, default_value_t = CliMevMode::Public)]
        mev: CliMevMode,
    },
    Delete {
        id: Uuid,
    },
    Arm {
        id: Uuid,
    },
    Disarm {
        id: Uuid,
    },
}

#[derive(Subcommand)]
enum TxAction {
    Status {
        tx_hash: String,
        #[arg(long, default_value = "ethereum")]
        chain: String,
    },
    Speedup {
        tx_hash: String,
        #[arg(long, default_value_t = 25)]
        bump_pct: u64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
    Cancel {
        tx_hash: String,
        #[arg(long, default_value_t = 25)]
        bump_pct: u64,
        #[arg(long)]
        live: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum SafetyAction {
    Show,
    Configure {
        #[arg(long)]
        max_price_wei: Option<String>,
        #[arg(long)]
        max_total_spend_wei: Option<String>,
        #[arg(long)]
        max_fee_gwei: Option<u64>,
        #[arg(long)]
        require_simulation: Option<bool>,
        #[arg(long)]
        allow_live: Option<bool>,
    },
}

#[derive(Subcommand)]
enum ChainAction {
    List,
    Add {
        #[arg(long)]
        slug: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        chain_id: u64,
        #[arg(long, default_value = "ETH")]
        symbol: String,
        #[arg(long)]
        rpc: String,
        #[arg(long)]
        ws: Option<String>,
        #[arg(long, default_value = "")]
        explorer: String,
        #[arg(long, default_value = "evm")]
        family: String,
        #[arg(long)]
        testnet: bool,
        #[arg(long)]
        flashbots: bool,
    },
    Delete {
        slug: String,
    },
    Reset,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliGasMode {
    Safe,
    Standard,
    Fast,
    Aggressive,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliMevMode {
    Public,
    Flashbots,
    MevShare,
    Bundle,
}

impl From<CliMevMode> for MevMode {
    fn from(v: CliMevMode) -> Self {
        match v {
            CliMevMode::Public => MevMode::Public,
            CliMevMode::Flashbots => MevMode::FlashbotsProtect,
            CliMevMode::MevShare => MevMode::MevShare,
            CliMevMode::Bundle => MevMode::PrivateBundle,
        }
    }
}

async fn resolve_chain_id(engine: &MasterMintEngine, input: &str) -> anyhow::Result<u64> {
    let trimmed = input.trim();
    if let Ok(chains) = engine.list_chains().await
        && let Some(cfg) = chains.iter().find(|c| {
            c.slug.eq_ignore_ascii_case(trimmed)
                || c.name.eq_ignore_ascii_case(trimmed)
                || c.chain_id.to_string() == trimmed
        })
    {
        return Ok(cfg.chain_id);
    }
    if let Some(cfg) = ChainRegistry::resolve(trimmed) {
        return Ok(cfg.chain_id);
    }
    trimmed
        .parse::<u64>()
        .with_context(|| format!("unknown chain '{input}' — run `mastermint chains`"))
}

fn eth_to_wei_strict(val: f64, field: &str) -> anyhow::Result<u128> {
    if !val.is_finite() || val <= 0.0 {
        bail!("invalid {field}: must be a finite number > 0 (got {val})");
    }
    let wei = val * 1e18;
    if !wei.is_finite() || wei > u128::MAX as f64 {
        bail!("invalid {field}: value overflows u128 wei");
    }
    Ok(wei as u128)
}

fn eth_to_wei_non_negative(val: f64, field: &str) -> anyhow::Result<u128> {
    if !val.is_finite() || val < 0.0 {
        bail!("invalid {field}: must be a finite non-negative number (got {val})");
    }
    let wei = val * 1e18;
    if !wei.is_finite() || wei > u128::MAX as f64 {
        bail!("invalid {field}: value overflows u128 wei");
    }
    Ok(wei as u128)
}

fn print_output<T: Serialize>(json_mode: bool, value: &T, human: &str) -> anyhow::Result<()> {
    if json_mode {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        println!("{human}");
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let json_mode = cli.json;

    if let Err(err) = run(cli).await {
        let code = if err.to_string().contains("Safety cap")
            || err.to_string().contains("Safety policy")
            || err.to_string().contains("requires --yes")
        {
            2
        } else {
            1
        };
        if json_mode {
            println!(
                "{}",
                serde_json::json!({ "ok": false, "error": err.to_string(), "exit_code": code })
            );
        } else {
            eprintln!("error: {err}");
        }
        std::process::exit(code);
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    let engine = MasterMintEngine::open_default().await?;
    let vault_pw = cli.vault_password.map(SecretString::from);

    if let Some(ref pw) = vault_pw {
        let _ = engine.unlock_or_create_vault(pw).await?;
    }

    match cli.command {
        Commands::Chains { action } => match action.unwrap_or(ChainAction::List) {
            ChainAction::List => {
                let chains = engine.list_chains().await?;
                let summary = chains
                    .iter()
                    .map(|c| {
                        let net = if c.is_testnet { "testnet" } else { "mainnet" };
                        format!(
                            "{:<18} (id={:<8} | {:<16} | {:<7}) {}",
                            c.slug, c.chain_id, c.family, net, c.name
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                print_output(cli.json, &chains, &summary)?;
            }
            ChainAction::Add {
                slug,
                name,
                chain_id,
                symbol,
                rpc,
                ws,
                explorer,
                family,
                testnet,
                flashbots,
            } => {
                let parsed_family = match family.trim().to_ascii_lowercase().as_str() {
                    "solana" | "sol" => ChainFamily::Solana,
                    "btc" | "bitcoin" | "ordinals" | "bitcoin_ordinals" => {
                        ChainFamily::BitcoinOrdinals
                    }
                    _ => ChainFamily::Evm,
                };
                let cfg = ChainConfig {
                    chain_id,
                    slug: slug.trim().to_ascii_lowercase(),
                    name,
                    family: parsed_family,
                    native_symbol: symbol,
                    default_rpc_url: rpc,
                    default_ws_url: ws,
                    explorer_url: explorer,
                    supports_flashbots: flashbots,
                    is_testnet: testnet,
                };
                engine.upsert_chain(cfg.clone()).await?;
                print_output(
                    cli.json,
                    &cfg,
                    &format!("Saved chain '{}' (id={})", cfg.slug, cfg.chain_id),
                )?;
            }
            ChainAction::Delete { slug } => {
                let removed = engine.delete_chain(&slug).await?;
                print_output(
                    cli.json,
                    &serde_json::json!({ "slug": slug, "deleted": removed }),
                    &format!("Deleted chain '{slug}': {removed}"),
                )?;
            }
            ChainAction::Reset => {
                let chains = engine.reset_chains().await?;
                print_output(
                    cli.json,
                    &chains,
                    &format!("Reset {} default chains", chains.len()),
                )?;
            }
        },
        Commands::Mcp => {
            mcp::run_mcp_stdio(engine).await?;
        }
        Commands::Detect { input, chain } => {
            let chain_id = resolve_chain_id(&engine, &chain).await?;
            let result = engine.detect(&input, chain_id).await?;
            let human = format!(
                "Detected {} candidate(s) for '{}' on chain {chain_id}\nselected={:?} price_wei={:?}\n{:#?}",
                result.contracts_found.len(),
                input,
                result.selected_contract,
                result.price_wei,
                result.contracts_found
            );
            print_output(cli.json, &result, &human)?;
        }
        Commands::Contract { action } => match action {
            ContractAction::Read {
                address,
                sig,
                args_json,
                chain,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let args: Vec<CallArg> = serde_json::from_str(&args_json)
                    .context("invalid --args-json (expected JSON array of CallArg)")?;
                let res = engine
                    .read_contract(chain_id, &address, &sig, &args)
                    .await?;
                print_output(
                    cli.json,
                    &serde_json::json!({ "chain_id": chain_id, "address": address, "result": res }),
                    &format!("Result: {res}"),
                )?;
            }
        },
        Commands::Wallet { action } => match action {
            WalletAction::List => {
                let wallets = engine.list_wallets().await?;
                let human = if wallets.is_empty() {
                    "No wallets found. Use `mastermint wallet create --vault-password <pw>`.".into()
                } else {
                    wallets
                        .iter()
                        .map(|w| format!("{}  [{}]  {}", w.address, w.group_name, w.label))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                print_output(cli.json, &wallets, &human)?;
            }
            WalletAction::Delete { address } => {
                let removed = engine.delete_wallet(&address, vault_pw.as_ref()).await?;
                print_output(
                    cli.json,
                    &serde_json::json!({ "deleted": removed, "address": address }),
                    &if removed {
                        format!("Deleted wallet {address}")
                    } else {
                        format!("Wallet not found: {address}")
                    },
                )?;
            }
            WalletAction::Create {
                count,
                label,
                group,
                mnemonic,
            } => {
                let pw = vault_pw
                    .as_ref()
                    .context("--vault-password (or MASTERMINT_VAULT_PASSWORD) required")?;
                let (phrase, created) = engine
                    .create_hd_wallets(mnemonic, count, &label, &group, Some(pw))
                    .await?;
                let payload = serde_json::json!({ "mnemonic": phrase, "wallets": created });
                let human = format!(
                    "Created {} HD wallet(s) in group '{group}'.\nMnemonic (BACKUP SAFELY): {phrase}",
                    created.len()
                );
                print_output(cli.json, &payload, &human)?;
            }
            WalletAction::ImportKey {
                private_key,
                label,
                group,
            } => {
                let pw = vault_pw
                    .as_ref()
                    .context("--vault-password (or MASTERMINT_VAULT_PASSWORD) required")?;
                let meta = engine
                    .import_private_key(&private_key, &label, &group, Some(pw))
                    .await?;
                print_output(
                    cli.json,
                    &meta,
                    &format!(
                        "Imported {} ({}) into '{}'",
                        meta.address, meta.label, meta.group
                    ),
                )?;
            }
            WalletAction::ImportKeystore {
                path,
                keystore_password,
                label,
                group,
            } => {
                let pw = vault_pw
                    .as_ref()
                    .context("--vault-password (or MASTERMINT_VAULT_PASSWORD) required")?;
                let json = std::fs::read_to_string(&path)
                    .with_context(|| format!("failed to read keystore file '{path}'"))?;
                let meta = engine
                    .import_keystore_v3(&json, &keystore_password, &label, &group, Some(pw))
                    .await?;
                print_output(
                    cli.json,
                    &meta,
                    &format!("Imported V3 keystore {} ({})", meta.address, meta.label),
                )?;
            }
            WalletAction::Balance { chain } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let bals = engine.wallet_balances(chain_id).await?;
                let human = bals
                    .iter()
                    .map(|b| format!("{}  [{}]  {} ETH", b.address, b.group, b.balance_eth))
                    .collect::<Vec<_>>()
                    .join("\n");
                print_output(cli.json, &bals, &human)?;
            }
            WalletAction::Disperse {
                chain,
                from,
                to,
                amount_wei,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live ETH disperse requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let amount = parse_wei(&amount_wei)?;
                let mut recipients = Vec::new();
                let all_wallets = engine.list_wallets().await?;
                for item in &to {
                    let trimmed = item.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let clean = trimmed
                        .strip_prefix("0x")
                        .or_else(|| trimmed.strip_prefix("0X"));
                    let is_addr = clean
                        .is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()));
                    if is_addr {
                        recipients.push(trimmed.to_string());
                    } else {
                        let matched: Vec<String> = all_wallets
                            .iter()
                            .filter(|w| {
                                w.group_name.eq_ignore_ascii_case(trimmed)
                                    && !w.address.eq_ignore_ascii_case(&from)
                            })
                            .map(|w| w.address.clone())
                            .collect();
                        if matched.is_empty() {
                            bail!(
                                "Recipient `{trimmed}` is neither a valid 0x address nor a wallet group with other addresses"
                            );
                        }
                        recipients.extend(matched);
                    }
                }
                if recipients.is_empty() {
                    bail!("No disperse recipients resolved");
                }
                let hashes = engine
                    .disperse_eth(chain_id, &from, &recipients, amount, !live)
                    .await?;
                print_output(cli.json, &hashes, &hashes.join("\n"))?;
            }
            WalletAction::Sweep {
                chain,
                group,
                destination,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live ETH sweep requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let hashes = engine
                    .sweep_eth(chain_id, &group, &destination, !live)
                    .await?;
                print_output(cli.json, &hashes, &hashes.join("\n"))?;
            }
        },
        Commands::Rpc { action } => match action {
            RpcAction::List { chain } => {
                let cid = match chain.as_deref() {
                    Some(c) => Some(resolve_chain_id(&engine, c).await?),
                    None => None,
                };
                let rpcs = engine.storage().list_rpcs(cid).await?;
                let human = rpcs
                    .iter()
                    .map(|r| {
                        format!(
                            "{}  chain={}  prio={}  {}  latency={:?}ms",
                            r.id, r.chain_id, r.priority, r.http_url, r.last_latency_ms
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                print_output(cli.json, &rpcs, &human)?;
            }
            RpcAction::Add {
                chain,
                label,
                http_url,
                ws_url,
                priority,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let profile = RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id,
                    label,
                    http_url,
                    ws_url,
                    priority,
                    enabled: true,
                    last_latency_ms: None,
                };
                engine.add_rpc(profile.clone()).await?;
                print_output(
                    cli.json,
                    &profile,
                    &format!("Added RPC {} for chain {chain_id}", profile.id),
                )?;
            }
            RpcAction::Remove { id } => {
                let deleted = engine.storage().delete_rpc(id).await?;
                print_output(
                    cli.json,
                    &serde_json::json!({ "deleted": deleted }),
                    &format!("Deleted RPC {id}: {deleted}"),
                )?;
            }
            RpcAction::Bench { chain } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let results = engine.benchmark_rpcs(chain_id).await?;
                let human = results
                    .iter()
                    .map(|h| {
                        format!(
                            "{:<22} healthy={}  block={:?}  latency={:?}ms",
                            h.label, h.healthy, h.block_number, h.latency_ms
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                print_output(cli.json, &results, &human)?;
            }
            RpcAction::ApplyPreset { provider, api_key } => {
                let preset = engine::RpcProviderPreset::from_label(&provider);
                let count = engine.apply_rpc_provider_preset(preset, &api_key).await?;
                print_output(
                    cli.json,
                    &serde_json::json!({
                        "provider": preset.label(),
                        "configured_endpoints": count,
                        "priority": 1
                    }),
                    &format!(
                        "Configured {count} {} HTTP + WS RPC endpoint(s) at Priority 1",
                        preset.label()
                    ),
                )?;
            }
        },
        Commands::Gas { action } => match action {
            GasAction::Quote { chain, mode } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let strategy = match mode {
                    CliGasMode::Safe => GasStrategy::Safe,
                    CliGasMode::Standard => GasStrategy::Standard,
                    CliGasMode::Fast => GasStrategy::Fast,
                    CliGasMode::Aggressive => GasStrategy::Aggressive,
                };
                let quote = engine.quote_gas(chain_id, &strategy).await?;
                let human = format!(
                    "Chain {chain_id} ({:?}): max_fee={:.2} gwei, priority={:.2} gwei",
                    strategy, quote.max_fee_gwei, quote.priority_fee_gwei
                );
                print_output(cli.json, &quote, &human)?;
            }
        },
        Commands::Target { action } => match action {
            TargetAction::List => {
                let targets = engine.list_targets().await?;
                let human = if targets.is_empty() {
                    "No mint targets configured.".into()
                } else {
                    targets
                        .iter()
                        .map(|t| {
                            format!(
                                "{}  [{:?}]  chain={}  {}  {}",
                                t.id,
                                t.status,
                                t.config.chain_id,
                                t.label,
                                t.config.contract_address
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                print_output(cli.json, &targets, &human)?;
            }
            TargetAction::Create {
                label,
                chain,
                contract,
                sig,
                value_wei,
                args_json,
                wallet_group,
                trigger_block,
                trigger_timestamp,
                trigger_at,
                mev,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let mut cfg = MintConfig::minimal(chain_id, contract, sig, value_wei);
                cfg.args = serde_json::from_str(&args_json)
                    .context("invalid --args-json (expected JSON array of CallArg)")?;
                cfg.wallet_group = wallet_group;
                cfg.mev_mode = mev.into();
                if let Some(block) = trigger_block {
                    cfg.trigger = TriggerMode::BlockNumber { block };
                } else if let Some(at_raw) = trigger_at {
                    let ms = parse_schedule_time_local_ms(&at_raw)
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    cfg.trigger = TriggerMode::Timestamp {
                        unix_secs: (ms.max(0) / 1_000) as u64,
                    };
                } else if let Some(unix_secs) = trigger_timestamp {
                    cfg.trigger = TriggerMode::Timestamp { unix_secs };
                }
                let target = engine.create_target(label, None, cfg).await?;
                print_output(
                    cli.json,
                    &target,
                    &format!("Created target '{}' (id={})", target.label, target.id),
                )?;
            }
            TargetAction::Delete { id } => {
                let deleted = engine.delete_target(id).await?;
                print_output(
                    cli.json,
                    &serde_json::json!({ "deleted": deleted }),
                    &format!("Deleted target {id}: {deleted}"),
                )?;
            }
            TargetAction::Arm { id } => {
                let target = engine.arm_target(id).await?;
                print_output(
                    cli.json,
                    &target,
                    &format!("Armed target '{}' ({})", target.label, target.id),
                )?;
            }
            TargetAction::Disarm { id } => {
                let target = engine.disarm_target(id).await?;
                print_output(
                    cli.json,
                    &target,
                    &format!("Disarmed target '{}' ({})", target.label, target.id),
                )?;
            }
        },
        Commands::Simulate { target, wallet } => {
            let outcome = engine.simulate_target(target, wallet.as_deref()).await?;
            let human = format!(
                "Simulation ({}): success={} gas_used={} recommended_gas={} revert={:?}",
                outcome.engine_used,
                outcome.success,
                outcome.gas_used,
                outcome.recommended_gas_limit,
                outcome.revert_reason
            );
            print_output(cli.json, &outcome, &human)?;
        }
        Commands::Eligibility {
            target,
            wallets,
            allowlist,
        } => {
            let report = engine
                .check_wallet_eligibility(target, wallets.as_deref(), allowlist.as_deref())
                .await?;
            let lines: Vec<String> = report
                .entries
                .iter()
                .map(|e| {
                    let badge = if e.eligible { "ELIGIBLE" } else { "INELIGIBLE" };
                    format!(
                        "[{badge:<10}] {} ({}) | {} ETH | {}",
                        e.address, e.label, e.balance_eth, e.reason
                    )
                })
                .collect();
            let human = format!(
                "Eligibility for '{}': {}/{} wallet(s) eligible\n{}",
                report.target_label,
                report.eligible_count,
                report.total_wallets,
                lines.join("\n")
            );
            print_output(cli.json, &report, &human)?;
        }
        Commands::Mint {
            target,
            wallets,
            mev,
            max_gas_gwei,
            live,
            yes,
            skip_simulation,
            only_eligible,
            allowlist,
        } => {
            if live && !yes {
                bail!("Live mint execution requires --yes confirmation flag");
            }
            let req = MintExecutionRequest {
                target_id: target,
                wallet_group: wallets,
                wallet_addresses: vec![],
                mev_mode_override: mev.map(Into::into),
                max_gas_gwei_override: max_gas_gwei,
                dry_run: !live,
                skip_simulation,
            };
            let report = if only_eligible {
                engine
                    .execute_mint_eligible_only(req, allowlist.as_deref())
                    .await?
            } else {
                engine.execute_mint(req).await?
            };
            let human = format!(
                "Mint report (dry_run={}): {} wallet(s), gas={:.2} gwei, total_value={} wei",
                report.dry_run,
                report.outcomes.len(),
                report.gas_quote.max_fee_gwei,
                report.total_value_wei
            );
            print_output(cli.json, &report, &human)?;
        }
        Commands::Snipe {
            target,
            at,
            lead_ms,
            offset_ms,
            max_wait_secs,
            wallets,
            live,
            yes,
        } => {
            if live && !yes {
                bail!("Live snipe execution requires --yes confirmation flag");
            }
            let report = if let Some(at_raw) = at {
                let trigger_ms =
                    parse_schedule_time_local_ms(&at_raw).map_err(|e| anyhow::anyhow!("{e}"))?;
                let fire_at_ms = trigger_ms.saturating_add(offset_ms);
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let rem_ms = fire_at_ms - now_ms;
                if !cli.json {
                    eprintln!(
                        "Clock Timer Armed: target={target} at {} ({}) [in {}, lead={}ms, offset={}ms, live={live}]",
                        format_local_datetime((fire_at_ms.max(0) / 1_000) as u64),
                        local_tz_label(),
                        format_countdown_ms(rem_ms),
                        lead_ms,
                        offset_ms
                    );
                }
                engine
                    .schedule_mint_at_time(
                        target,
                        ScheduledMintOptions {
                            trigger_unix_ms: trigger_ms,
                            pre_sign_lead_ms: lead_ms,
                            offset_ms,
                            dry_run: !live,
                            wallet_group: wallets,
                            wallet_addresses: vec![],
                            skip_simulation: false,
                        },
                    )
                    .await?
            } else {
                engine
                    .snipe_target(
                        MintExecutionRequest {
                            target_id: target,
                            wallet_group: wallets,
                            wallet_addresses: vec![],
                            mev_mode_override: None,
                            max_gas_gwei_override: None,
                            dry_run: !live,
                            skip_simulation: false,
                        },
                        Duration::from_secs(max_wait_secs),
                    )
                    .await?
            };
            let human = format!(
                "Snipe completed (dry_run={}): {} wallet outcome(s)",
                report.dry_run,
                report.outcomes.len()
            );
            print_output(cli.json, &report, &human)?;
        }
        Commands::Backrun {
            target,
            wallets,
            deployer,
            selectors,
            bundle,
            only_eligible,
            allowlist,
            max_wait_secs,
            live,
            yes,
        } => {
            if live && !yes {
                bail!("Live Artemis backrun requires --yes confirmation flag");
            }
            let custom_selectors = selectors
                .map(|s| {
                    s.split(',')
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let report = engine
                .backrun_mempool(BackrunRequest {
                    target_id: target,
                    wallet_group: wallets,
                    deployer_filter: deployer,
                    custom_selectors,
                    prefer_private_bundle: bundle,
                    only_eligible,
                    allowlist_path: allowlist,
                    max_wait_secs,
                    poll_interval_ms: 400,
                    dry_run: !live,
                })
                .await?;
            let human = format!(
                "Artemis Backrun fired on `{}` ({}) tx={} -> {} wallet outcome(s)",
                report.action.matched_label,
                report.action.matched_selector,
                report.action.trigger_tx_hash,
                report.mint_report.outcomes.len()
            );
            print_output(cli.json, &report, &human)?;
        }
        Commands::Solana { action } => match action {
            SolanaAction::GenerateWallet => {
                let kp = SolanaKeypair::generate();
                let payload = serde_json::json!({
                    "pubkey": kp.pubkey().to_base58(),
                    "secret_base58": kp.to_base58(),
                });
                let human = format!(
                    "Generated Solana Wallet:\n  Pubkey: {}\n  Secret (Base58): {}",
                    kp.pubkey(),
                    kp.to_base58()
                );
                print_output(cli.json, &payload, &human)?;
            }
            SolanaAction::Inspect { candy_machine, rpc } => {
                let info = engine
                    .solana_inspect_candy_machine(rpc.as_deref(), &candy_machine)
                    .await?;
                let human = format!(
                    "Solana Candy Machine {} [{}]\n  Minted: {}/{} (remaining {})\n  Collection: {}\n  Candy Guard: {:?}",
                    info.address,
                    info.standard,
                    info.items_redeemed,
                    info.items_available,
                    info.remaining,
                    info.collection_mint,
                    info.candy_guard
                );
                print_output(cli.json, &info, &human)?;
            }
            SolanaAction::StreamInfo {
                ws_url,
                x_token,
                account,
                program,
            } => {
                let cfg = engine::solana_mint::GeyserStreamConfig {
                    ws_url,
                    x_token,
                    commitment: engine::solana_mint::GeyserCommitment::Processed,
                    watch_accounts: account,
                    watch_programs: program,
                };
                let payload = serde_json::json!({
                    "ws_subscribe_frames": engine::solana_mint::build_ws_subscribe_frames(&cfg),
                    "yellowstone_grpc_subscribe": engine::solana_mint::build_yellowstone_subscribe_json(&cfg),
                });
                let human = serde_json::to_string_pretty(&payload)?;
                print_output(cli.json, &payload, &human)?;
            }
            SolanaAction::Mint {
                candy_machine,
                keypair,
                rpc,
                jito_url,
                candy_guard,
                collection_mint,
                group,
                compute_limit,
                compute_price,
                jito_tip,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live Solana mint requires --yes confirmation flag");
                }
                let outcome = engine
                    .solana_mint(
                        &keypair,
                        SolanaMintRequest {
                            rpc_url: rpc.unwrap_or_else(|| DEFAULT_SOLANA_MAINNET_RPC.to_string()),
                            jito_url,
                            candy_machine,
                            candy_guard,
                            collection_mint,
                            collection_update_authority: None,
                            group_label: group,
                            compute_unit_limit: compute_limit,
                            compute_unit_price_micro_lamports: compute_price,
                            jito_tip_lamports: jito_tip,
                            dry_run: !live,
                        },
                    )
                    .await?;
                let human = format!(
                    "Solana {} Mint [{}]: sig={} nft={} jito={:?} ok={} err={:?}\n  Explorer: {}",
                    if outcome.dry_run { "DRY-RUN" } else { "LIVE" },
                    outcome.standard,
                    outcome.signature,
                    outcome.nft_mint,
                    outcome.jito_bundle_id,
                    outcome.simulated_ok,
                    outcome.error,
                    outcome.explorer_url
                );
                print_output(cli.json, &outcome, &human)?;
            }
        },
        Commands::Btc { action } => {
            let parse_net = |n: &str| -> anyhow::Result<BtcNetwork> {
                match n.trim().to_ascii_lowercase().as_str() {
                    "mainnet" | "btc" | "bitcoin" => Ok(BtcNetwork::Mainnet),
                    "testnet" | "testnet3" => Ok(BtcNetwork::Testnet),
                    "signet" => Ok(BtcNetwork::Signet),
                    other => {
                        bail!("unknown Bitcoin network `{other}` (use mainnet, testnet, signet)")
                    }
                }
            };
            match action {
                BtcAction::GenerateWallet { network } => {
                    let net = parse_net(&network)?;
                    let w = BtcWallet::generate(net);
                    let payload = serde_json::json!({
                        "network": net,
                        "address": w.address_string(),
                        "wif": w.wif(),
                        "hex": w.hex_secret(),
                    });
                    let human = format!(
                        "Generated Bitcoin Taproot Wallet ({net:?}):\n  Address: {}\n  WIF:     {}",
                        w.address_string(),
                        w.wif()
                    );
                    print_output(cli.json, &payload, &human)?;
                }
                BtcAction::Fees { network, api_url } => {
                    let net = parse_net(&network)?;
                    let fees = engine.btc_recommended_fees(net, api_url.as_deref()).await?;
                    let human = format!(
                        "Bitcoin Fee Rates ({net:?}): fastest={} | 30m={} | 1h={} | economy={} | min={} sat/vB",
                        fees.fastest_fee,
                        fees.half_hour_fee,
                        fees.hour_fee,
                        fees.economy_fee,
                        fees.minimum_fee
                    );
                    print_output(cli.json, &fees, &human)?;
                }
                BtcAction::Utxos {
                    address,
                    network,
                    api_url,
                } => {
                    let net = parse_net(&network)?;
                    let utxos = engine
                        .btc_fetch_utxos(&address, net, api_url.as_deref())
                        .await?;
                    let total: u64 = utxos.iter().map(|u| u.value).sum();
                    let human = format!(
                        "Address {address} ({net:?}): {} UTXO(s), total {} sats ({:.8} BTC)",
                        utxos.len(),
                        total,
                        total as f64 / 1e8
                    );
                    print_output(cli.json, &utxos, &human)?;
                }
                BtcAction::Inscribe {
                    key,
                    mode,
                    tick,
                    amt,
                    text,
                    recipient,
                    fee_rate,
                    postage,
                    network,
                    api_url,
                    live,
                    yes,
                } => {
                    if live && !yes {
                        bail!(
                            "Live Bitcoin inscription broadcast requires --yes confirmation flag"
                        );
                    }
                    let net = parse_net(&network)?;
                    let payload = match mode.trim().to_ascii_lowercase().as_str() {
                        "brc20" | "brc-20" => InscriptionPayload::Brc20Mint {
                            tick: tick
                                .ok_or_else(|| anyhow::anyhow!("--tick required for brc20 mode"))?,
                            amt: amt
                                .ok_or_else(|| anyhow::anyhow!("--amt required for brc20 mode"))?,
                        },
                        "text" => InscriptionPayload::Text {
                            body: text
                                .ok_or_else(|| anyhow::anyhow!("--text required for text mode"))?,
                        },
                        other => {
                            bail!("unsupported inscription mode `{other}` (use brc20 or text)")
                        }
                    };
                    let outcome = engine
                        .btc_inscribe(
                            &key,
                            net,
                            api_url.as_deref(),
                            recipient.as_deref(),
                            payload,
                            fee_rate,
                            postage,
                            !live,
                        )
                        .await?;
                    let human = format!(
                        "BTC {} Inscription {} ({} sat/vB, total fee {} sats)\n  Commit: {}\n  Reveal: {}",
                        if outcome.dry_run { "DRY-RUN" } else { "LIVE" },
                        outcome.plan.inscription_id,
                        outcome.plan.fee_rate_sat_vb,
                        outcome.plan.total_fee_sats,
                        outcome.plan.commit_explorer_url,
                        outcome.plan.reveal_explorer_url
                    );
                    print_output(cli.json, &outcome, &human)?;
                }
                BtcAction::MintRune {
                    key,
                    rune_id,
                    recipient,
                    fee_rate,
                    postage,
                    network,
                    api_url,
                    live,
                    yes,
                } => {
                    if live && !yes {
                        bail!("Live Bitcoin Rune broadcast requires --yes confirmation flag");
                    }
                    let net = parse_net(&network)?;
                    let (b_str, t_str) = rune_id.split_once(':').ok_or_else(|| {
                        anyhow::anyhow!("--rune-id must be in BLOCK:TX format (e.g. 840000:3)")
                    })?;
                    let rune_block: u64 = b_str.trim().parse().context("invalid rune block")?;
                    let rune_tx: u32 = t_str.trim().parse().context("invalid rune tx index")?;
                    let outcome = engine
                        .btc_mint_rune(
                            &key,
                            net,
                            api_url.as_deref(),
                            recipient.as_deref(),
                            rune_block,
                            rune_tx,
                            fee_rate,
                            postage,
                            !live,
                        )
                        .await?;
                    let human = format!(
                        "BTC {} Rune Mint {} txid={} ({} sat/vB, fee {} sats)\n  Explorer: {}",
                        if outcome.dry_run { "DRY-RUN" } else { "LIVE" },
                        outcome.plan.rune_id,
                        outcome.plan.txid,
                        outcome.plan.fee_rate_sat_vb,
                        outcome.plan.fee_sats,
                        outcome.plan.explorer_url
                    );
                    print_output(cli.json, &outcome, &human)?;
                }
                BtcAction::SplitUtxos {
                    key,
                    count,
                    amount_sats,
                    fee_rate,
                    network,
                    api_url,
                    live,
                    yes,
                } => {
                    if live && !yes {
                        bail!("Live Bitcoin UTXO split requires --yes confirmation flag");
                    }
                    let net = parse_net(&network)?;
                    let outcome = engine
                        .btc_split_utxos(
                            &key,
                            net,
                            api_url.as_deref(),
                            count,
                            amount_sats,
                            fee_rate,
                            !live,
                        )
                        .await?;
                    let human = format!(
                        "BTC {} UTXO Split: {} x {} sats (change {} sats, fee {} sats)\n  Explorer: {}",
                        if outcome.dry_run { "DRY-RUN" } else { "LIVE" },
                        outcome.plan.split_count,
                        outcome.plan.amount_each_sats,
                        outcome.plan.change_sats,
                        outcome.plan.fee_sats,
                        outcome.plan.explorer_url
                    );
                    print_output(cli.json, &outcome, &human)?;
                }
            }
        }
        Commands::Audit { contract, chain } => {
            let chain_id = resolve_chain_id(&engine, &chain).await?;
            let sec = engine.audit_contract(chain_id, &contract).await?;
            let findings_txt = if sec.findings.is_empty() {
                "  No risk flags detected.".to_string()
            } else {
                sec.findings
                    .iter()
                    .map(|f| {
                        format!(
                            "  [{:?}] {}: {} — {}",
                            f.severity, f.code, f.title, f.detail
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let human = format!(
                "Security Audit {} (chain={chain_id}): {} (Risk Score {}/100)\n  verified={} proxy={} paused={:?} origin={} blacklist={} transfer_lock={} selfdestruct={}\n{findings_txt}",
                sec.contract,
                sec.verdict,
                sec.risk_score,
                sec.verified_abi,
                sec.is_proxy,
                sec.is_paused,
                sec.has_origin_check,
                sec.has_blacklist_fn,
                sec.has_transfer_lock_fn,
                sec.has_selfdestruct_opcode
            );
            print_output(cli.json, &sec, &human)?;
        }
        Commands::SweepNft {
            contract,
            to,
            chain,
            standard,
            wallets,
            token_ids,
            amount,
            live,
            yes,
        } => {
            if live && !yes {
                bail!("Live NFT sweep requires --yes confirmation flag");
            }
            let chain_id = resolve_chain_id(&engine, &chain).await?;
            let parsed_ids: Vec<u128> = match token_ids {
                Some(raw) if !raw.trim().is_empty() => raw
                    .split(',')
                    .map(|s| {
                        let t = s.trim();
                        if t.is_empty() {
                            bail!("invalid --token-ids: empty entry in '{raw}'");
                        }
                        t.parse::<u128>().with_context(|| {
                            format!("invalid token ID '{t}': expected unsigned integer")
                        })
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?,
                _ => Vec::new(),
            };
            let report = engine
                .sweep_nfts(NftSweepRequest {
                    chain_id,
                    contract_address: contract,
                    standard,
                    destination: to,
                    wallet_group: wallets,
                    token_ids: parsed_ids,
                    erc1155_amount: amount,
                    dry_run: !live,
                })
                .await?;
            let human = format!(
                "NFT Sweep ({}, dry_run={}): found={}, transferred={}, failed={} -> {}",
                report.standard,
                report.dry_run,
                report.total_found,
                report.transferred,
                report.failed,
                report.destination
            );
            print_output(cli.json, &report, &human)?;
        }
        Commands::Market { action } => match action {
            MarketAction::Stats { query, chain } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let stats = engine.market_stats(&query, chain_id).await?;
                let human = format!(
                    "Market Stats '{}' [{} | {}]\n  Floor Price: {:?} ETH\n  Best Offer:  {:?} WETH\n  Spread:      {:?} ETH\n  Volume:      {:?} ETH | Owners: {:?}",
                    stats.query,
                    stats.chain,
                    stats.source,
                    stats.floor_price_eth,
                    stats.best_offer_weth,
                    stats.instant_flip_spread_eth,
                    stats.total_volume_eth,
                    stats.num_owners
                );
                print_output(cli.json, &stats, &human)?;
            }
            MarketAction::List {
                contract,
                token_id,
                wallet,
                price_eth,
                chain,
                erc1155,
                quantity,
                duration_hours,
                marketplace_fee_bps,
                royalty_bps,
                royalty_recipient,
                mint_cost_eth,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live OpenSea Seaport listing requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let price_wei = eth_to_wei_strict(price_eth, "price_eth")?;
                let mint_cost_wei = mint_cost_eth
                    .map(|c| eth_to_wei_non_negative(c, "mint_cost_eth"))
                    .transpose()?;
                let listing = engine
                    .create_seaport_listing(
                        &wallet,
                        ListingBuildRequest {
                            chain_id,
                            collection_contract: contract,
                            token_id,
                            is_erc1155: erc1155,
                            quantity,
                            price_wei,
                            duration_secs: duration_hours.saturating_mul(3600),
                            marketplace_fee_bps,
                            royalty_bps,
                            royalty_recipient,
                            counter: 0,
                            mint_cost_wei,
                        },
                        !live,
                    )
                    .await?;
                let human = format!(
                    "Seaport 1.6 {} Listing (order={})\n  Gross: {:.4} ETH | Net Seller: {:.4} ETH | Profit: {:?} ETH | ROI: {:?}%\n  Submitted Hash: {:?}",
                    if listing.dry_run { "DRY-RUN" } else { "LIVE" },
                    listing.order_hash,
                    listing.profit_estimate.listing_price_eth,
                    listing.profit_estimate.seller_net_eth,
                    listing.profit_estimate.net_profit_eth,
                    listing.profit_estimate.roi_pct,
                    listing.submitted_order_hash
                );
                print_output(cli.json, &listing, &human)?;
            }
        },
        Commands::Rarity { action } => match action {
            RarityAction::Reveal {
                contract,
                token_id,
                chain,
                ipfs_gateway,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let snap = engine
                    .check_reveal_status(
                        chain_id,
                        &contract,
                        token_id,
                        ipfs_gateway.as_deref(),
                        None,
                    )
                    .await?;
                let human = format!(
                    "Reveal Check {} #{}: {}\n  URI: {}\n  Name: {:?} | Traits: {}",
                    snap.contract,
                    snap.sample_token_id,
                    snap.reveal_reason,
                    snap.token_uri,
                    snap.metadata_name,
                    snap.trait_count
                );
                print_output(cli.json, &snap, &human)?;
            }
            RarityAction::Rank {
                contract,
                start,
                end,
                chain,
                ipfs_gateway,
                csv,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let report = engine
                    .rank_collection_rarity(
                        chain_id,
                        &contract,
                        start,
                        end,
                        ipfs_gateway.as_deref(),
                    )
                    .await?;
                if let Some(path) = &csv {
                    std::fs::write(path, report.to_csv())?;
                }
                let top_lines = report
                    .top_tokens
                    .iter()
                    .take(15)
                    .map(|t| {
                        let own = if t.is_owned { " [OWNED]" } else { "" };
                        format!(
                            "  #{:<4} Token #{:<6} [{}] IC={:.2} Stat={:.1} ({}){own}",
                            t.rank,
                            t.token_id,
                            t.tier,
                            t.openrarity_ic,
                            t.statistical_score,
                            t.rarest_trait.as_deref().unwrap_or("-")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let human = format!(
                    "Rarity Ranker {}: indexed {} tokens, {} unique traits, {} owned\n{top_lines}",
                    report.contract,
                    report.total_indexed,
                    report.unique_traits,
                    report.owned_tokens.len()
                );
                print_output(cli.json, &report, &human)?;
            }
        },
        Commands::Approvals { action } => match action {
            ApprovalAction::Scan {
                contract,
                chain,
                wallets,
                operator,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let rep = engine
                    .scan_nft_approvals(
                        chain_id,
                        &contract,
                        wallets.as_deref(),
                        operator.as_deref(),
                    )
                    .await?;
                let lines: Vec<String> = rep
                    .entries
                    .iter()
                    .map(|e| {
                        format!(
                            "  [{}] {} ({}) -> {} ({})",
                            if e.approved { "APPROVED" } else { "REVOKED " },
                            e.wallet,
                            e.wallet_label,
                            e.operator_name,
                            e.operator_address
                        )
                    })
                    .collect();
                let human = format!(
                    "Approval Matrix {} (chain={chain_id}): {}/{} active\n{}",
                    rep.contract_address,
                    rep.active_approvals,
                    rep.total_checked,
                    lines.join("\n")
                );
                print_output(cli.json, &rep, &human)?;
            }
            ApprovalAction::Approve {
                contract,
                operator,
                chain,
                wallets,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live approval broadcast requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let rep = engine
                    .set_nft_approval(
                        chain_id,
                        &contract,
                        &operator,
                        true,
                        wallets.as_deref(),
                        !live,
                    )
                    .await?;
                let human = format!(
                    "Approve {} on {} (dry_run={}): {} ok, {} failed",
                    rep.operator, rep.contract_address, rep.dry_run, rep.succeeded, rep.failed
                );
                print_output(cli.json, &rep, &human)?;
            }
            ApprovalAction::Revoke {
                contract,
                operator,
                chain,
                wallets,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live revoke broadcast requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let rep = engine
                    .set_nft_approval(
                        chain_id,
                        &contract,
                        &operator,
                        false,
                        wallets.as_deref(),
                        !live,
                    )
                    .await?;
                let human = format!(
                    "Revoke {} on {} (dry_run={}): {} ok, {} failed",
                    rep.operator, rep.contract_address, rep.dry_run, rep.succeeded, rep.failed
                );
                print_output(cli.json, &rep, &human)?;
            }
        },
        Commands::Radar { chain, blocks, top } => {
            let chain_id = resolve_chain_id(&engine, &chain).await?;
            let rep = engine.scan_trending_mints(chain_id, blocks, top).await?;
            let lines: Vec<String> = rep
                .trending
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    format!(
                        "  {:>2}. {} [{}] | {} mints ({} unique minters, {:.1}/blk) | {}",
                        i + 1,
                        m.name.as_deref().unwrap_or("Unknown"),
                        m.standard,
                        m.total_mints,
                        m.unique_minters,
                        m.mints_per_block,
                        m.contract
                    )
                })
                .collect();
            let human = format!(
                "Trending Mints Radar (chain={chain_id}, blocks {}..={}, {} raw mint logs):\n{}",
                rep.from_block,
                rep.to_block,
                rep.raw_mint_logs,
                if lines.is_empty() {
                    "  No active mint spikes detected in this window.".to_string()
                } else {
                    lines.join("\n")
                }
            );
            print_output(cli.json, &rep, &human)?;
        }
        Commands::Bridge { action } => match action {
            BridgeAction::Quote {
                from_chain,
                to_chain,
                wallet,
                recipient,
                amount_eth,
            } => {
                let origin_id = resolve_chain_id(&engine, &from_chain).await?;
                let dest_id = resolve_chain_id(&engine, &to_chain).await?;
                let amount_wei = eth_to_wei_strict(amount_eth, "amount_eth")?;
                let recv = recipient.unwrap_or_else(|| wallet.clone());
                let q = engine
                    .bridge_quote(BridgeQuoteRequest {
                        origin_chain_id: origin_id,
                        destination_chain_id: dest_id,
                        user_address: wallet,
                        recipient_address: recv,
                        amount_wei,
                    })
                    .await?;
                let human = format!(
                    "Relay Bridge Quote ({origin_id} -> {dest_id}):\n  In: {} wei | Out: {:?} wei | ETA: {:?}s | Relayer Fee: ${:?} | Gas: ${:?}",
                    q.amount_in_wei,
                    q.amount_out_wei,
                    q.time_estimate_secs,
                    q.relayer_fee_usd,
                    q.gas_fee_usd
                );
                print_output(cli.json, &q, &human)?;
            }
            BridgeAction::Execute {
                from_chain,
                to_chain,
                wallet,
                recipient,
                amount_eth,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live cross-chain bridge requires --yes confirmation flag");
                }
                let origin_id = resolve_chain_id(&engine, &from_chain).await?;
                let dest_id = resolve_chain_id(&engine, &to_chain).await?;
                let amount_wei = eth_to_wei_strict(amount_eth, "amount_eth")?;
                let out = engine
                    .bridge_execute(
                        &wallet,
                        origin_id,
                        dest_id,
                        recipient.as_deref(),
                        amount_wei,
                        !live,
                    )
                    .await?;
                let human = format!(
                    "Relay Bridge {} ({origin_id} -> {dest_id}): sim_ok={} tx={:?} err={:?}",
                    if out.dry_run { "DRY-RUN" } else { "LIVE" },
                    out.simulated_ok,
                    out.tx_hash,
                    out.error
                );
                print_output(cli.json, &out, &human)?;
            }
        },
        Commands::Pnl { csv } => {
            let pnl = engine.portfolio_pnl().await?;
            if let Some(path) = &csv {
                std::fs::write(path, pnl.to_csv())?;
            }
            let human = format!(
                "Portfolio PnL Ledger\n  Txs: {} (Confirmed {}, Failed {}, Dry-Run {})\n  Win Rate: {:.1}% | NFTs Minted: {}\n  Mint Spend: {:.5} ETH | Gas Spend: {:.5} ETH | Total Cost: {:.5} ETH (Avg {:.5} ETH/NFT)",
                pnl.total_txs,
                pnl.confirmed_txs,
                pnl.failed_txs,
                pnl.dry_run_txs,
                pnl.win_rate_pct,
                pnl.total_nfts_minted,
                pnl.total_mint_spend_eth,
                pnl.total_gas_spend_eth,
                pnl.total_cost_eth,
                pnl.avg_cost_per_nft_eth
            );
            print_output(cli.json, &pnl, &human)?;
        }
        Commands::Telegram { action } => match action {
            TelegramAction::Run { token, chat_id } => {
                let settings = engine.load_settings().await?;
                let bot_token = token.or(settings.telegram_bot_token).ok_or_else(|| {
                    anyhow::anyhow!("missing Telegram bot token (--token or save in RPC & Safety)")
                })?;
                let allowed_chat = chat_id.or(settings.telegram_chat_id).ok_or_else(|| {
                    anyhow::anyhow!("missing Telegram chat_id (--chat-id or save in RPC & Safety)")
                })?;
                let cfg = telegram_bot::TelegramBotConfig::new(bot_token, allowed_chat);
                let (_tx, rx) = tokio::sync::watch::channel(false);
                println!(
                    "MasterMint Telegram Remote Control Bot running... (Press Ctrl+C to stop)"
                );
                telegram_bot::run_polling_loop(std::sync::Arc::new(engine), cfg, rx).await?;
            }
        },
        Commands::Kill => {
            let disarmed = engine.emergency_kill_switch().await?;
            print_output(
                cli.json,
                &serde_json::json!({ "live_execution_disabled": true, "targets_disarmed": disarmed }),
                &format!(
                    "EMERGENCY KILL SWITCH: disabled live execution & disarmed {disarmed} target(s)"
                ),
            )?;
        }
        Commands::Eip7702 { action } => match action {
            Eip7702Action::SignAuth {
                chain,
                wallet,
                delegate,
                nonce,
            } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let auth = engine
                    .sign_eip7702_auth_for_wallet(chain_id, &wallet, &delegate, nonce)
                    .await?;
                let human = format!(
                    "Signed EIP-7702 Auth (chain={chain_id}, nonce={}, delegate={}): y_parity={} r={} s={}",
                    auth.nonce, auth.delegate_address, auth.y_parity, auth.r_hex, auth.s_hex
                );
                print_output(cli.json, &auth, &human)?;
            }
            Eip7702Action::BuildType4 {
                chain,
                sponsor,
                delegator,
                delegate,
                target,
                calldata,
                value_wei,
                gas_limit,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live EIP-7702 Type-4 broadcast requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let val = parse_wei(&value_wei)?;
                let report = engine
                    .build_eip7702_type4_mint(
                        chain_id, &sponsor, &delegator, &delegate, &target, &calldata, val,
                        gas_limit, !live,
                    )
                    .await?;
                let human = format!(
                    "EIP-7702 Type-4 ({}) tx_hash={} gas={:.2} gwei broadcast={:?}",
                    if report.dry_run { "DRY-RUN" } else { "LIVE" },
                    report.tx_hash,
                    report.max_fee_gwei,
                    report.broadcast_tx_hash
                );
                print_output(cli.json, &report, &human)?;
            }
        },
        Commands::Mev { action } => match action {
            MevAction::SimBundle {
                chain,
                txs,
                block,
                relay,
                send,
                live,
                yes,
            } => {
                let send_live = send || live;
                if send_live && !yes {
                    bail!("Live MEV bundle send requires --yes confirmation flag");
                }
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let report = engine
                    .simulate_mev_bundle_with_guardrails(
                        chain_id,
                        txs,
                        block,
                        relay.as_deref(),
                        send_live,
                    )
                    .await?;
                let human = format!(
                    "MEV Bundle Sim (chain={chain_id}, block={}): success={} gas_used={:?} error={:?} submissions={}",
                    report.target_block,
                    report.success,
                    report.gas_used,
                    report.error,
                    report.submissions.len()
                );
                print_output(cli.json, &report, &human)?;
            }
        },
        Commands::Tx { action } => match action {
            TxAction::Status { tx_hash, chain } => {
                let chain_id = resolve_chain_id(&engine, &chain).await?;
                let report = engine.tx_status(chain_id, &tx_hash).await?;
                let human = format!(
                    "Tx {}: status={:?} block={:?} gas_used={:?} minted_tokens={:?}",
                    report.tx_hash,
                    report.status,
                    report.block_number,
                    report.gas_used,
                    report.minted_token_ids
                );
                print_output(cli.json, &report, &human)?;
            }
            TxAction::Speedup {
                tx_hash,
                bump_pct,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live tx speedup requires --yes confirmation flag");
                }
                let res = engine.speedup_tx(&tx_hash, bump_pct, !live).await?;
                print_output(cli.json, &serde_json::json!({ "result": res }), &res)?;
            }
            TxAction::Cancel {
                tx_hash,
                bump_pct,
                live,
                yes,
            } => {
                if live && !yes {
                    bail!("Live tx cancel requires --yes confirmation flag");
                }
                let res = engine.cancel_tx(&tx_hash, bump_pct, !live).await?;
                print_output(cli.json, &serde_json::json!({ "result": res }), &res)?;
            }
        },
        Commands::Safety { action } => match action {
            SafetyAction::Show => {
                let settings = engine.load_settings().await?;
                let human = format!("{:#?}", settings.safety);
                print_output(cli.json, &settings.safety, &human)?;
            }
            SafetyAction::Configure {
                max_price_wei,
                max_total_spend_wei,
                max_fee_gwei,
                require_simulation,
                allow_live,
            } => {
                let mut settings = engine.load_settings().await?;
                if let Some(v) = max_price_wei {
                    parse_wei(&v)?;
                    settings.safety.max_price_wei = v;
                }
                if let Some(v) = max_total_spend_wei {
                    parse_wei(&v)?;
                    settings.safety.max_total_spend_wei = v;
                }
                if let Some(v) = max_fee_gwei {
                    settings.safety.max_fee_gwei = v;
                }
                if let Some(v) = require_simulation {
                    settings.safety.require_simulation = v;
                }
                if let Some(v) = allow_live {
                    settings.safety.allow_live_execution = v;
                }
                engine.save_settings(&settings).await?;
                print_output(
                    cli.json,
                    &settings.safety,
                    &format!("Updated safety policy:\n{:#?}", settings.safety),
                )?;
            }
        },
    }

    Ok(())
}
