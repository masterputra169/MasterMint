#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod charts;
mod theme;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use detection::DetectionReport;
use engine::bridge::{BridgeQuote, BridgeQuoteRequest};
use engine::btc_ordinals::{
    BtcNetwork, BtcWallet, DEFAULT_POSTAGE_SATS, FeeRates, InscriptionPayload,
};
use engine::radar::RadarScanReport;
use engine::rarity::{RarityReport, RevealSnapshot};
use engine::seaport::{ListingBuildRequest, MarketStats, OPENSEA_DEFAULT_FEE_BPS};
use engine::solana_mint::{
    CandyMachineInfo, DEFAULT_SOLANA_MAINNET_RPC, SolanaKeypair, SolanaMintRequest,
};
use engine::{
    ApprovalMatrixReport, BackrunReport, BackrunRequest, DownloadedUpdate, EligibilityReport,
    GasQuoteReport, MasterMintEngine, MintExecutionReport, MintExecutionRequest, NftPreview,
    NftSweepRequest, OPENSEA_CONDUIT_ADDRESS, OpenSeaDropWalletsReport, PortfolioPnlReport,
    RpcProviderPreset, ScheduledMintOptions, TxStatusReport, UpdateCheckResult,
    WalletBalanceReport, download_and_verify_github_release,
};
use iced::keyboard;
use iced::widget::{
    Canvas, Space, button, column, container, image, pick_list, row, scrollable, svg, text,
    text_input, toggler, tooltip,
};
use iced::{Alignment, Color, Element, Length, Size, Subscription, Task, Theme, window};
use iced_aw::Spinner;
use iced_fonts::lucide;
use iced_toaster::{ToastId, ToastLevel, Toaster, toast, toaster};
use mastermint_core::{
    CallArg, ChainConfig, ChainFamily, ChainRegistry, GasStrategy, MevMode, MintConfig, MintTarget,
    RpcEndpointProfile, TargetStatus, TriggerMode, TxRecord, TxStatus, format_countdown_ms,
    format_eth, format_local_datetime, local_tz_label, parse_schedule_time_local_ms, parse_wei,
};
use rpc::EndpointHealth;
use secrecy::{ExposeSecret, SecretString};
use simulator::humanize_revert_reason;
use storage::{AppSettings, StoredWalletMeta};
use uuid::Uuid;

use crate::charts::{GasHistoryChart, GasSample, latency_bar};
use crate::theme::{
    ACCENT_MINT, ACCENT_MINT_BRIGHT, SEMANTIC_AMBER, SEMANTIC_BLUE, SEMANTIC_RED, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, alert_card_style, card_style, danger_button_style, dot_style,
    elevated_card_style, ghost_button_style, input_style, keycap_style, mastermint_theme,
    mint_toggler_style, nav_button_style, pick_list_style, pick_menu_style, primary_button_style,
    scrollable_style, secondary_button_style, segment_button_style, segmented_shell_style,
    sidebar_style, status_bar_style, status_pill_style, tooltip_style, topbar_style,
};

const DEFAULT_GITHUB_REPO: &str = "masterputra169/MasterMint";
const APP_ICON_RGBA_64: &[u8] = include_bytes!("../assets/icon_64.rgba");
const BRAND_LOGO_SVG: &[u8] = include_bytes!("../assets/logo_mark.svg");
const GUIDE_4STEPS_PNG: &[u8] = include_bytes!("../../../assets/guide-4steps.png");
const GUIDE_SAFETY_PNG: &[u8] = include_bytes!("../../../assets/guide-safety.png");
const GUIDE_TESTNET_PNG: &[u8] = include_bytes!("../../../assets/guide-testnet.png");
const GUIDE_MODES_PNG: &[u8] = include_bytes!("../../../assets/guide-modes.png");

fn guide_image(bytes: &'static [u8]) -> Element<'static, Message> {
    container(
        image(image::Handle::from_bytes(bytes))
            .width(Length::Fill)
            .content_fit(iced::ContentFit::Contain),
    )
    .width(Length::Fill)
    .style(card_style)
    .clip(true)
    .into()
}

fn app_window_icon() -> Option<window::Icon> {
    window::icon::from_rgba(APP_ICON_RGBA_64.to_vec(), 64, 64).ok()
}

fn brand_mark<'a>(size: f32) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(BRAND_LOGO_SVG))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn main() -> iced::Result {
    iced::application(
        MasterMintApp::boot,
        MasterMintApp::update,
        MasterMintApp::view,
    )
    .title("MasterMint — Multi-Chain NFT Minting Suite")
    .theme(MasterMintApp::theme)
    .subscription(MasterMintApp::subscription)
    .font(iced_fonts::LUCIDE_FONT_BYTES)
    .window(window::Settings {
        size: Size::new(1360.0, 860.0),
        min_size: Some(Size::new(1040.0, 680.0)),
        icon: app_window_icon(),
        ..Default::default()
    })
    .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Dashboard,
    Analyzer,
    Tasks,
    MultiChain,
    PostMint,
    Vault,
    Settings,
    Console,
}

impl NavTab {
    const ALL: [NavTab; 8] = [
        NavTab::Dashboard,
        NavTab::Analyzer,
        NavTab::Tasks,
        NavTab::MultiChain,
        NavTab::PostMint,
        NavTab::Vault,
        NavTab::Settings,
        NavTab::Console,
    ];

    fn label(&self) -> &'static str {
        match self {
            NavTab::Dashboard => "Dashboard",
            NavTab::Analyzer => "Analyzer",
            NavTab::Tasks => "Tasks & Sniper",
            NavTab::MultiChain => "Solana & BTC",
            NavTab::PostMint => "Post-Mint & Flip",
            NavTab::Vault => "Wallet Vault",
            NavTab::Settings => "RPC & Safety",
            NavTab::Console => "Console & Txs",
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    EngineReady(Result<Arc<MasterMintEngine>, String>),
    SelectTab(NavTab),
    SelectChain(String),
    SwitchNetworkMode(bool),
    RefreshAll,
    DataLoaded(Result<Box<SnapshotData>, String>),

    // Analyzer
    AnalyzeInputChanged(String),
    RunAnalyze,
    AnalyzeFinished(Result<Box<DetectionReport>, String>),
    LoadDetectionIntoTask,
    SelectStageIntoTask(usize),
    CheckDropWallets,
    DropWalletsLoaded(Result<Box<OpenSeaDropWalletsReport>, String>),

    // Tasks
    TaskLabelChanged(String),
    TaskContractChanged(String),
    TaskSigChanged(String),
    TaskValueChanged(String),
    TaskArgsChanged(String),
    TaskGroupChanged(String),
    ToggleMintWallet(String),
    SelectAllMintWallets,
    ClearMintWallets,
    TaskMevSelected(String),
    TaskTriggerSelected(String),
    TaskTriggerValueChanged(String),
    TaskTriggerPreset(String),
    TaskTimerLeadChanged(String),
    TaskTimerOffsetChanged(String),
    ScheduleTask { id: Uuid, live: bool },
    CancelScheduledTask(Uuid),
    AllowlistPathChanged(String),
    CreateTask,
    TaskCreated(Result<Box<MintTarget>, String>),
    ArmTask(Uuid),
    DisarmTask(Uuid),
    DeleteTask(Uuid),
    SimulateTask(Uuid),
    CheckEligibility(Uuid),
    EligibilityLoaded(Result<Box<EligibilityReport>, String>),
    ExecuteTask { id: Uuid, live: bool },
    ExecuteEligibleOnly { id: Uuid, live: bool },
    SnipeTask { id: Uuid, live: bool },
    MintCompleted(Result<Box<MintExecutionReport>, String>),
    ActionFeedback(Result<String, String>),

    // Vault
    VaultPasswordChanged(String),
    RememberPasswordToggled(bool),
    ForgetSavedPassword,
    AutoUnlockFinished(Result<Option<usize>, String>),
    UnlockVault,
    LockVault,
    HdCountChanged(String),
    HdGroupChanged(String),
    DeriveHdWallets,
    HdWalletsDerived(Result<(String, usize), String>),
    ClearMnemonic,
    ImportKeyHexChanged(String),
    ImportKeyLabelChanged(String),
    ToggleImportKeyVisibility,
    ImportPrivateKey,
    ToggleRevealKey(String),
    PrivateKeyRevealed(String, Result<String, String>),
    RequestDeleteWallet(String),
    CancelDeleteWallet,
    ConfirmDeleteWallet(String),
    CopyToClipboard(String, String),
    DisperseFromChanged(String),
    DisperseGroupChanged(String),
    DisperseAmountChanged(String),
    RunDisperseEth,
    SweepGroupChanged(String),
    SweepDestChanged(String),
    RunSweepEth,
    RefreshBalances,
    BalancesLoaded(Result<Vec<WalletBalanceReport>, String>),

    // RPC & Gas & Safety
    RefreshGas,
    GasLoaded(Result<GasQuoteReport, String>),
    BenchmarkRpcs,
    RpcBenchLoaded(Result<Vec<EndpointHealth>, String>),
    NewRpcLabelChanged(String),
    NewRpcHttpChanged(String),
    NewRpcWsChanged(String),
    AddRpc,
    DeleteRpc(Uuid),
    RpcProviderSelected(String),
    RpcProviderKeyChanged(String),
    RpcProviderToggleShowKey,
    ApplyRpcProvider,
    RemoveRpcProvider,
    SafetyMaxPriceChanged(String),
    SafetyMaxTotalChanged(String),
    SafetyMaxFeeGweiChanged(String),
    SafetyRequireSimToggled(bool),
    SafetyAllowLiveToggled(bool),
    OpenSeaApiKeyChanged(String),
    RequestFreeOpenSeaKey,
    FreeOpenSeaKeyResult(Result<String, String>),
    EtherscanApiKeyChanged(String),
    ReservoirApiKeyChanged(String),
    DiscordWebhookChanged(String),
    TelegramTokenChanged(String),
    TelegramChatIdChanged(String),
    TestWebhooks,
    SaveSettings,

    // Custom Blockchain Registry CRUD
    ChainFilterSelected(String),
    ChainSlugChanged(String),
    ChainNameChanged(String),
    ChainIdChanged(String),
    ChainSymbolChanged(String),
    ChainRpcChanged(String),
    ChainWsChanged(String),
    ChainExplorerChanged(String),
    ChainFamilySelected(String),
    ChainTestnetToggled(bool),
    SaveCustomChain,
    EditChain(String),
    DeleteChain(String),
    ResetChains,

    // Tx management
    CheckTxStatus(u64, String),
    SpeedupTx(String),
    CancelTx(String),
    OpenTxInExplorer(u64, String),
    OpenUrl(String),
    LiveTxSyncLoaded(Option<(Vec<TxRecord>, PortfolioPnlReport)>),
    AutoTxStatusResult(String, Result<TxStatusReport, String>),
    PreviewNft(u64, String, String),
    NftPreviewLoaded(Result<Box<NftPreview>, String>),
    CloseNftPreview,
    ExportTxCsv,
    AutoSweepToggled(bool),
    AutoSweepDestChanged(String),

    // EIP-7702 & MEV Bundle UI
    Eip7702SponsorChanged(String),
    Eip7702DelegatorChanged(String),
    Eip7702DelegateChanged(String),
    Eip7702TargetChanged(String),
    Eip7702CalldataChanged(String),
    RunEip7702Build { live: bool },
    MevBundleTxsChanged(String),
    MevBundleRelayChanged(String),
    RunMevSimBundle { send_live: bool },
    AdvExecFeedback(Result<String, String>),

    // Solana Geyser / Enhanced WS Stream UI
    SolStreamWsChanged(String),
    SolStreamPreview,
    StartSolStream,
    StopSolStream,
    DownloadVerifiedUpdate,
    UpdateDownloadFinished(Result<DownloadedUpdate, String>),

    // Artemis Backrun
    BackrunDeployerChanged(String),
    BackrunSelectorsChanged(String),
    BackrunBundleToggled(bool),
    StartBackrun { id: Uuid, live: bool },
    BackrunCompleted(Result<Box<BackrunReport>, String>),

    // Solana Candy Machine + Jito
    SolRpcChanged(String),
    SolCmChanged(String),
    SolKeypairChanged(String),
    SolGroupChanged(String),
    SolComputePriceChanged(String),
    SolJitoTipChanged(String),
    GenerateSolWallet,
    InspectSolCm,
    SolCmInspected(Result<Box<CandyMachineInfo>, String>),
    ExecuteSolMint { live: bool },
    SolActionFinished(Result<String, String>),

    // Bitcoin Ordinals / BRC-20 / Runes
    BtcNetworkSelected(String),
    BtcKeyChanged(String),
    BtcModeSelected(String),
    BtcTickChanged(String),
    BtcAmtChanged(String),
    BtcRuneIdChanged(String),
    BtcTextChanged(String),
    BtcFeeRateChanged(String),
    BtcSplitCountChanged(String),
    BtcSplitSatsChanged(String),
    GenerateBtcWallet,
    FetchBtcFees,
    BtcFeesLoaded(Result<FeeRates, String>),
    CheckBtcUtxos,
    ExecuteBtcAction { live: bool },
    BtcActionFinished(Result<String, String>),

    // Post-Mint & Flip (NFT Sweep, Seaport Auto-List, Floor/Offer, Reveal & Rarity)
    SweepContractChanged(String),
    SweepStandardSelected(String),
    NftSweepDestChanged(String),
    NftSweepGroupChanged(String),
    SweepTokenIdsChanged(String),
    RunNftSweep { live: bool },
    MarketQueryChanged(String),
    FetchMarketStats,
    MarketStatsLoaded(Result<Box<MarketStats>, String>),
    ListContractChanged(String),
    ListWalletChanged(String),
    ListTokenIdChanged(String),
    ListPriceEthChanged(String),
    ListMintCostChanged(String),
    ListRoyaltyBpsChanged(String),
    RunSeaportList { live: bool },
    RevealContractChanged(String),
    RevealTokenIdChanged(String),
    RunCheckReveal,
    RevealChecked(Result<Box<RevealSnapshot>, String>),
    RarityStartChanged(String),
    RarityEndChanged(String),
    RunRarityRank,
    RarityRanked(Result<Box<RarityReport>, String>),
    PostMintFinished(Result<String, String>),

    // Trending Mint Radar, Relay Auto-Bridge, Approvals Manager, Telegram Remote Bot & Kill Switch
    RadarBlocksChanged(String),
    RunRadarScan,
    RadarScanLoaded(Result<Box<RadarScanReport>, String>),
    LoadRadarContract(String),
    BridgeFromChainSelected(String),
    BridgeToChainSelected(String),
    BridgeWalletChanged(String),
    BridgeAmountChanged(String),
    RunBridgeQuote,
    BridgeQuoteLoaded(Result<Box<BridgeQuote>, String>),
    RunBridgeExecute { live: bool },
    ApprovalContractChanged(String),
    ApprovalOperatorChanged(String),
    RunScanApprovals,
    ApprovalsScanned(Result<Box<ApprovalMatrixReport>, String>),
    RunSetApproval { approved: bool, live: bool },
    ToggleTelegramBot,
    TelegramBotExited(Result<(), String>),
    RunEmergencyKill,

    // Live UI & Notifications
    ToggleSimpleMode(bool),
    ToggleGuide(bool),
    GithubRepoChanged(String),
    CheckGithubUpdate,
    GithubUpdateLoaded(Result<UpdateCheckResult, String>),
    OpenExternalUrl(String),
    SimpleNftInputChanged(String),
    SimpleWalletSelected(String),
    SimpleQuantityChanged(String),
    SimpleStepQuantity(i32),
    SimpleAnalyze,
    SimpleRunMint { live: bool },
    SimpleTargetReady(Result<(Box<MintTarget>, bool), String>),
    SimpleTimerToggled(bool),
    SimpleTimerInputChanged(String),
    SimpleUseStageTime,
    SimpleScheduleMint { live: bool },
    SimpleTimerTargetReady(Result<(Box<MintTarget>, i64, bool), String>),
    DismissToast(ToastId),
    HoverToast(ToastId, bool),
    Tick,
    ClearLogs,
}

#[derive(Debug, Clone)]
struct SnapshotData {
    chains: Vec<ChainConfig>,
    targets: Vec<MintTarget>,
    wallets: Vec<StoredWalletMeta>,
    rpcs: Vec<RpcEndpointProfile>,
    txs: Vec<TxRecord>,
    pnl: PortfolioPnlReport,
    settings: AppSettings,
    vault_unlocked: bool,
}

struct MasterMintApp {
    engine: Option<Arc<MasterMintEngine>>,
    active_tab: NavTab,
    selected_chain_slug: String,
    chains: Vec<ChainConfig>,
    chain_options: Vec<String>,
    status_banner: String,
    logs: Vec<String>,

    // Data
    targets: Vec<MintTarget>,
    wallets: Vec<StoredWalletMeta>,
    balances: Vec<WalletBalanceReport>,
    rpcs: Vec<RpcEndpointProfile>,
    rpc_health: Vec<EndpointHealth>,
    txs: Vec<TxRecord>,
    gas_quote: Option<GasQuoteReport>,
    gas_history: Vec<GasSample>,
    toaster: Toaster<Message>,
    busy_ops: usize,
    tick_counter: u64,
    settings: AppSettings,
    vault_unlocked: bool,

    // Analyzer inputs
    analyze_input: String,
    analyze_output: String,
    last_detection: Option<DetectionReport>,

    // New task form
    task_label: String,
    task_contract: String,
    task_sig: String,
    task_value: String,
    task_args: String,
    task_group: String,
    task_mev_mode: String,
    task_trigger_mode: String,
    task_trigger_value: String,
    task_source_url: String,
    task_timer_lead_ms: String,
    task_timer_offset_ms: String,
    selected_mint_wallets: HashSet<String>,
    allowlist_path_input: String,
    last_eligibility: Option<EligibilityReport>,
    checking_drop_wallets: bool,
    last_drop_wallets: Option<OpenSeaDropWalletsReport>,
    confirm_delete_wallet: Option<String>,
    requesting_free_os_key: bool,
    last_mint_report: Option<MintExecutionReport>,

    // Vault inputs
    vault_password: String,
    hd_count: String,
    hd_group: String,
    last_generated_mnemonic: Option<String>,
    import_key_hex: String,
    import_key_label: String,
    show_import_key: bool,
    revealed_keys: HashMap<String, String>,
    disperse_from: String,
    disperse_group: String,
    disperse_amount_eth: String,
    sweep_group: String,
    sweep_dest: String,

    // RPC & Safety inputs
    new_rpc_label: String,
    new_rpc_http: String,
    new_rpc_ws: String,
    safety_max_price: String,
    safety_max_total: String,
    safety_max_fee_gwei: String,
    opensea_api_key_input: String,
    etherscan_api_key_input: String,
    reservoir_api_key_input: String,
    discord_webhook_input: String,
    telegram_token_input: String,
    telegram_chat_id_input: String,

    // Custom Chain CRUD inputs
    chain_filter: String,
    chain_slug_input: String,
    chain_name_input: String,
    chain_id_input: String,
    chain_symbol_input: String,
    chain_rpc_input: String,
    chain_ws_input: String,
    chain_explorer_input: String,
    chain_family_input: String,
    chain_is_testnet_input: bool,

    // Artemis Mempool Backrun inputs
    backrun_deployer_input: String,
    backrun_selectors_input: String,
    backrun_prefer_bundle: bool,

    // Solana Candy Machine + Jito inputs
    sol_rpc_input: String,
    sol_cm_input: String,
    sol_keypair_input: String,
    sol_group_input: String,
    sol_compute_price_input: String,
    sol_jito_tip_input: String,
    sol_cm_info: Option<CandyMachineInfo>,
    sol_output: String,

    // Bitcoin Ordinals / BRC-20 / Runes inputs
    btc_network_input: String,
    btc_key_input: String,
    btc_mode_input: String,
    btc_tick_input: String,
    btc_amt_input: String,
    btc_rune_id_input: String,
    btc_text_input: String,
    btc_fee_rate_input: String,
    btc_split_count_input: String,
    btc_split_sats_input: String,
    btc_fees: Option<FeeRates>,
    btc_output: String,

    // Post-Mint & Flip inputs
    sweep_contract_input: String,
    sweep_standard_input: String,
    sweep_dest_input: String,
    sweep_group_input: String,
    sweep_token_ids_input: String,
    market_query_input: String,
    last_market_stats: Option<MarketStats>,
    list_contract_input: String,
    list_wallet_input: String,
    list_token_id_input: String,
    list_price_eth_input: String,
    list_mint_cost_input: String,
    list_royalty_bps_input: String,
    reveal_contract_input: String,
    reveal_token_id_input: String,
    last_reveal: Option<RevealSnapshot>,
    rarity_start_input: String,
    rarity_end_input: String,
    last_rarity: Option<RarityReport>,
    post_mint_output: String,

    // Portfolio PnL, Radar, Bridge, Approvals & Telegram Remote Bot
    pnl: Option<PortfolioPnlReport>,
    radar_blocks_input: String,
    last_radar: Option<RadarScanReport>,
    bridge_from_chain: String,
    bridge_to_chain: String,
    bridge_wallet_input: String,
    bridge_amount_input: String,
    last_bridge_quote: Option<BridgeQuote>,
    bridge_output: String,
    approval_contract_input: String,
    approval_operator_input: String,
    last_approvals: Option<ApprovalMatrixReport>,
    tg_bot_shutdown: Option<tokio::sync::watch::Sender<bool>>,
    snipe_aborts: std::collections::HashMap<Uuid, tokio::task::AbortHandle>,
    active_snipes: HashMap<Uuid, (i64, bool)>,

    // Simple / Pro Mode, Beginner Guide & GitHub Updater
    simple_mode: bool,
    show_guide: bool,
    github_repo_input: String,
    update_status: Option<UpdateCheckResult>,
    checking_update: bool,
    simple_nft_input: String,
    simple_selected_wallet: String,
    simple_quantity: String,
    simple_status_msg: String,
    simple_dry_run_ok: Option<bool>,
    simple_last_tx_summary: Option<String>,
    simple_timer_enabled: bool,
    simple_timer_input: String,

    // Real-time tx sync & NFT Preview
    polling_txs: HashSet<String>,
    active_nft_preview: Option<NftPreview>,
    loading_nft_preview: bool,
    nft_preview_error: Option<String>,

    // Network mode filter & OS keyring remember-password
    network_is_testnet: bool,
    remember_vault_password: bool,
    has_saved_keyring_password: bool,

    // 1-click multi-chain RPC provider setup
    rpc_provider_choice: String,
    rpc_provider_key_input: String,
    rpc_provider_keys: std::collections::BTreeMap<String, String>,
    rpc_provider_show_key: bool,

    // Post-mint Auto-Sweep rule
    auto_sweep_enabled: bool,
    auto_sweep_dest_input: String,

    // EIP-7702 & MEV Bundle panel
    eip7702_sponsor_input: String,
    eip7702_delegator_input: String,
    eip7702_delegate_input: String,
    eip7702_target_input: String,
    eip7702_calldata_input: String,
    mev_bundle_txs_input: String,
    mev_bundle_relay_input: String,
    adv_exec_output: String,

    // Solana Geyser / Enhanced WS Stream preview & live runner
    sol_stream_ws_input: String,
    sol_stream_output: String,
    sol_stream_rx: Option<tokio::sync::mpsc::Receiver<engine::solana_mint::GeyserEvent>>,
    sol_stream_abort: Option<tokio::task::AbortHandle>,
    sol_stream_active: bool,
    sol_stream_last_slot: Option<u64>,
    sol_stream_event_count: u64,
    sol_stream_logs: Vec<String>,
    downloading_update: bool,
    downloaded_update: Option<DownloadedUpdate>,
}

impl MasterMintApp {
    fn boot() -> (Self, Task<Message>) {
        let builtin = ChainRegistry::builtin_chains();
        let chain_options: Vec<String> = builtin.iter().map(|c| c.slug.clone()).collect();
        let default_settings = AppSettings::default();
        let app = Self {
            engine: None,
            active_tab: NavTab::Dashboard,
            selected_chain_slug: "ethereum".to_string(),
            chains: builtin,
            chain_options,
            status_banner: "Initializing MasterMint Engine...".to_string(),
            logs: vec![format!("[{}] MasterMint native app starting...", Utc::now().format("%H:%M:%S"))],
            targets: Vec::new(),
            wallets: Vec::new(),
            balances: Vec::new(),
            rpcs: Vec::new(),
            rpc_health: Vec::new(),
            txs: Vec::new(),
            gas_quote: None,
            gas_history: Vec::new(),
            toaster: toaster(),
            busy_ops: 1,
            tick_counter: 0,
            safety_max_price: default_settings.safety.max_price_wei.clone(),
            safety_max_total: default_settings.safety.max_total_spend_wei.clone(),
            safety_max_fee_gwei: default_settings.safety.max_fee_gwei.to_string(),
            settings: default_settings,
            vault_unlocked: false,
            analyze_input: String::new(),
            analyze_output: "Paste an OpenSea/Zora/Manifold/Thirdweb URL or 0x contract address and click Analyze.".to_string(),
            last_detection: None,
            task_label: "My NFT Drop".to_string(),
            task_contract: "0x".to_string(),
            task_sig: "mint(uint256)".to_string(),
            task_value: "0".to_string(),
            task_args: r#"[{"type":"uint","value":"1"}]"#.to_string(),
            task_group: "default".to_string(),
            task_mev_mode: "Public".to_string(),
            task_trigger_mode: "Manual".to_string(),
            task_trigger_value: String::new(),
            task_source_url: String::new(),
            task_timer_lead_ms: "3000".to_string(),
            task_timer_offset_ms: "0".to_string(),
            selected_mint_wallets: HashSet::new(),
            allowlist_path_input: String::new(),
            last_eligibility: None,
            checking_drop_wallets: false,
            last_drop_wallets: None,
            confirm_delete_wallet: None,
            requesting_free_os_key: false,
            last_mint_report: None,
            vault_password: String::new(),
            hd_count: "3".to_string(),
            hd_group: "snipers".to_string(),
            last_generated_mnemonic: None,
            import_key_hex: String::new(),
            import_key_label: "Imported Wallet".to_string(),
            show_import_key: false,
            revealed_keys: HashMap::new(),
            disperse_from: String::new(),
            disperse_group: "snipers".to_string(),
            disperse_amount_eth: "0.01".to_string(),
            sweep_group: "snipers".to_string(),
            sweep_dest: String::new(),
            new_rpc_label: "Custom RPC".to_string(),
            new_rpc_http: "https://".to_string(),
            new_rpc_ws: String::new(),
            opensea_api_key_input: String::new(),
            etherscan_api_key_input: String::new(),
            reservoir_api_key_input: String::new(),
            discord_webhook_input: String::new(),
            telegram_token_input: String::new(),
            telegram_chat_id_input: String::new(),
            chain_filter: "All".to_string(),
            chain_slug_input: String::new(),
            chain_name_input: String::new(),
            chain_id_input: String::new(),
            chain_symbol_input: "ETH".to_string(),
            chain_rpc_input: "https://".to_string(),
            chain_ws_input: String::new(),
            chain_explorer_input: "https://".to_string(),
            chain_family_input: "EVM".to_string(),
            chain_is_testnet_input: false,

            backrun_deployer_input: String::new(),
            backrun_selectors_input: String::new(),
            backrun_prefer_bundle: true,

            sol_rpc_input: DEFAULT_SOLANA_MAINNET_RPC.to_string(),
            sol_cm_input: String::new(),
            sol_keypair_input: String::new(),
            sol_group_input: String::new(),
            sol_compute_price_input: "50000".to_string(),
            sol_jito_tip_input: "1000000".to_string(),
            sol_cm_info: None,
            sol_output: "Enter a Metaplex Candy Machine v3 or MPL Core pubkey and click Inspect CM."
                .to_string(),

            btc_network_input: "mainnet".to_string(),
            btc_key_input: String::new(),
            btc_mode_input: "BRC-20 Mint".to_string(),
            btc_tick_input: "ordi".to_string(),
            btc_amt_input: "1000".to_string(),
            btc_rune_id_input: "840000:3".to_string(),
            btc_text_input: "MasterMint Ordinal Inscription".to_string(),
            btc_fee_rate_input: String::new(),
            btc_split_count_input: "4".to_string(),
            btc_split_sats_input: "20000".to_string(),
            btc_fees: None,
            btc_output: "Fetch live Mempool.space fees, import/generate a Taproot key, and test Dry-Run."
                .to_string(),

            sweep_contract_input: String::new(),
            sweep_standard_input: "erc721".to_string(),
            sweep_dest_input: String::new(),
            sweep_group_input: String::new(),
            sweep_token_ids_input: String::new(),
            market_query_input: String::new(),
            last_market_stats: None,
            list_contract_input: String::new(),
            list_wallet_input: String::new(),
            list_token_id_input: "1".to_string(),
            list_price_eth_input: "0.10".to_string(),
            list_mint_cost_input: String::new(),
            list_royalty_bps_input: "0".to_string(),
            reveal_contract_input: String::new(),
            reveal_token_id_input: "1".to_string(),
            last_reveal: None,
            rarity_start_input: "1".to_string(),
            rarity_end_input: "25".to_string(),
            last_rarity: None,
            post_mint_output: "Consolidate minted NFTs, check Floor/Best Offer, sign Seaport 1.6 listings, or rank collection rarity."
                .to_string(),

            pnl: None,
            radar_blocks_input: "5".to_string(),
            last_radar: None,
            bridge_from_chain: "arbitrum".to_string(),
            bridge_to_chain: "base".to_string(),
            bridge_wallet_input: String::new(),
            bridge_amount_input: "0.02".to_string(),
            last_bridge_quote: None,
            bridge_output: "Quote instant Relay cross-chain ETH gas refuel across ETH, Base, Arbitrum, BNB."
                .to_string(),
            approval_contract_input: String::new(),
            approval_operator_input: OPENSEA_CONDUIT_ADDRESS.to_string(),
            last_approvals: None,
            tg_bot_shutdown: None,
            snipe_aborts: std::collections::HashMap::new(),
            active_snipes: HashMap::new(),

            simple_mode: true,
            show_guide: false,
            github_repo_input: DEFAULT_GITHUB_REPO.to_string(),
            update_status: None,
            checking_update: false,
            simple_nft_input: String::new(),
            simple_selected_wallet: String::new(),
            simple_quantity: "1".to_string(),
            simple_status_msg: "Start with Step 1: unlock your wallet vault.".to_string(),
            simple_dry_run_ok: None,
            simple_last_tx_summary: None,
            simple_timer_enabled: false,
            simple_timer_input: String::new(),

            polling_txs: HashSet::new(),
            active_nft_preview: None,
            loading_nft_preview: false,
            nft_preview_error: None,

            network_is_testnet: false,
            remember_vault_password: false,
            has_saved_keyring_password: false,

            rpc_provider_choice: "Alchemy".to_string(),
            rpc_provider_key_input: String::new(),
            rpc_provider_keys: std::collections::BTreeMap::new(),
            rpc_provider_show_key: false,

            auto_sweep_enabled: false,
            auto_sweep_dest_input: String::new(),

            eip7702_sponsor_input: String::new(),
            eip7702_delegator_input: String::new(),
            eip7702_delegate_input: String::new(),
            eip7702_target_input: String::new(),
            eip7702_calldata_input: "0x".to_string(),
            mev_bundle_txs_input: String::new(),
            mev_bundle_relay_input: String::new(),
            adv_exec_output: "Build EIP-7702 Type-4 sponsored mints or simulate multi-builder MEV bundles (Flashbots + Titan + Beaverbuild) safely before broadcast.".to_string(),

            sol_stream_ws_input: "wss://api.mainnet-beta.solana.com".to_string(),
            sol_stream_output: "Preview Yellowstone Geyser gRPC & enhanced WS subscription payloads (slotSubscribe, accountSubscribe, logsSubscribe).".to_string(),
            sol_stream_rx: None,
            sol_stream_abort: None,
            sol_stream_active: false,
            sol_stream_last_slot: None,
            sol_stream_event_count: 0,
            sol_stream_logs: Vec::new(),
            downloading_update: false,
            downloaded_update: None,
        };

        let init_task = Task::perform(
            async {
                MasterMintEngine::open_default()
                    .await
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            },
            Message::EngineReady,
        );
        (app, init_task)
    }

    fn theme(&self) -> Theme {
        mastermint_theme()
    }

    fn subscription(&self) -> Subscription<Message> {
        let timer = iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick);
        let keys = keyboard::listen().filter_map(|event| match event {
            keyboard::Event::KeyPressed { key, modifiers, .. } if modifiers.command() => {
                match key.as_ref() {
                    keyboard::Key::Character("1") => Some(Message::SelectTab(NavTab::Dashboard)),
                    keyboard::Key::Character("2") => Some(Message::SelectTab(NavTab::Analyzer)),
                    keyboard::Key::Character("3") => Some(Message::SelectTab(NavTab::Tasks)),
                    keyboard::Key::Character("4") => Some(Message::SelectTab(NavTab::MultiChain)),
                    keyboard::Key::Character("5") => Some(Message::SelectTab(NavTab::PostMint)),
                    keyboard::Key::Character("6") => Some(Message::SelectTab(NavTab::Vault)),
                    keyboard::Key::Character("7") => Some(Message::SelectTab(NavTab::Settings)),
                    keyboard::Key::Character("8") => Some(Message::SelectTab(NavTab::Console)),
                    keyboard::Key::Character("r") | keyboard::Key::Character("R") => {
                        Some(Message::RefreshAll)
                    }
                    _ => None,
                }
            }
            _ => None,
        });
        Subscription::batch([timer, keys])
    }

    fn push_toast(&mut self, level: ToastLevel, title: &str, body: impl Into<String>) {
        self.toaster
            .push(toast(body.into()).title(title).level(level).duration(5));
    }

    fn current_chain_id(&self) -> u64 {
        self.chains
            .iter()
            .find(|c| c.slug == self.selected_chain_slug)
            .map(|c| c.chain_id)
            .or_else(|| ChainRegistry::resolve(&self.selected_chain_slug).map(|c| c.chain_id))
            .unwrap_or(1)
    }

    fn current_chain(&self) -> Option<&ChainConfig> {
        self.chains
            .iter()
            .find(|c| c.slug == self.selected_chain_slug)
    }

    fn next_detected_start_time(report: &DetectionReport) -> Option<u64> {
        let now = Utc::now().timestamp().max(0) as u64;
        report
            .stages
            .iter()
            .filter_map(|s| s.start_time)
            .chain(report.sale_state.as_ref().and_then(|s| s.start_time))
            .filter(|&ts| ts > now)
            .min()
    }

    fn build_simple_mint_config(&self) -> Result<(String, MintConfig), String> {
        let report = self.last_detection.as_ref().ok_or_else(|| {
            "No NFT analyzed yet. Paste a link or contract address in Step 2 and click Analyze."
                .to_string()
        })?;
        let chosen_wallet = if !self.simple_selected_wallet.trim().is_empty()
            && self.simple_selected_wallet != "ALL"
        {
            self.wallets
                .iter()
                .find(|w| {
                    w.address
                        .eq_ignore_ascii_case(self.simple_selected_wallet.trim())
                })
                .or_else(|| self.wallets.first())
        } else {
            self.wallets.first()
        };
        let wallet = chosen_wallet.ok_or_else(|| {
            "No wallets in vault. Unlock or create a wallet in Step 1 first.".to_string()
        })?;
        let use_all_wallets = self.simple_selected_wallet == "ALL";
        let qty = self
            .simple_quantity
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|q| *q >= 1 && *q <= 100)
            .ok_or_else(|| "Mint quantity must be a number between 1 and 100.".to_string())?;
        let chain_id = self.current_chain_id();

        let (label, contract, sig, unit_price_wei, args) = if let Some(target) = &report.mint_target
        {
            let unit_wei = target
                .value_wei
                .as_deref()
                .or(report.price_wei.as_deref())
                .unwrap_or("0");
            if target.platform == "OpenSeaSeaDrop" && target.function_name == "mintPublic" {
                let nft_contract = target
                    .arguments
                    .iter()
                    .find(|a| a.name == "nftContract")
                    .and_then(|a| a.value.clone())
                    .or_else(|| report.selected_contract.clone())
                    .ok_or_else(|| "SeaDrop NFT contract not found.".to_string())?;
                let fee_recipient = target
                    .arguments
                    .iter()
                    .find(|a| a.name == "feeRecipient")
                    .and_then(|a| a.value.clone())
                    .unwrap_or_else(|| "0x0000a26b00c1f0df003000390027140000faa719".to_string());
                (
                    format!("Simple · SeaDrop {}", short_addr(&nft_contract)),
                    target.contract.clone(),
                    "mintPublic(address,address,address,uint256)".to_string(),
                    unit_wei.to_string(),
                    vec![
                        CallArg::Address(nft_contract),
                        CallArg::Address(fee_recipient),
                        CallArg::Address(wallet.address.clone()),
                        CallArg::Uint(qty.to_string()),
                    ],
                )
            } else {
                let arg_types: Vec<&str> =
                    target.arguments.iter().map(|a| a.kind.as_str()).collect();
                let mut qty_replaced = false;
                let args: Vec<CallArg> = target
                    .arguments
                    .iter()
                    .map(|a| match a.kind.as_str() {
                        "address" => CallArg::Address(
                            a.value.clone().unwrap_or_else(|| wallet.address.clone()),
                        ),
                        "bool" => CallArg::Bool(false),
                        _ => {
                            let lname = a.name.to_ascii_lowercase();
                            if !qty_replaced
                                && (lname.contains("qty")
                                    || lname.contains("quantity")
                                    || lname.contains("amount")
                                    || lname.contains("count"))
                            {
                                qty_replaced = true;
                                CallArg::Uint(qty.to_string())
                            } else {
                                CallArg::Uint(a.value.clone().unwrap_or_else(|| qty.to_string()))
                            }
                        }
                    })
                    .collect();
                (
                    format!(
                        "Simple · {} {}",
                        target.platform,
                        short_addr(&target.contract)
                    ),
                    target.contract.clone(),
                    format!("{}({})", target.function_name, arg_types.join(",")),
                    unit_wei.to_string(),
                    args,
                )
            }
        } else if let Some(contract) = &report.selected_contract {
            let func = report.mint_function.as_ref().ok_or_else(|| {
                "Contract found, but no automatic mint function matched. Switch to Pro Mode → Analyzer / Tasks.".to_string()
            })?;
            let inputs = report
                .abi
                .as_ref()
                .and_then(|abi| {
                    abi.functions
                        .iter()
                        .find(|f| f.selector == func.selector)
                        .map(|f| f.inputs.clone())
                })
                .unwrap_or_default();
            let args: Vec<CallArg> = inputs
                .iter()
                .map(|ty| match ty.as_str() {
                    "address" => CallArg::Address(wallet.address.clone()),
                    _ => CallArg::Uint(qty.to_string()),
                })
                .collect();
            (
                format!("Simple · {}", short_addr(contract)),
                contract.clone(),
                format!("{}({})", func.name, inputs.join(",")),
                report.price_wei.clone().unwrap_or_else(|| "0".to_string()),
                args,
            )
        } else {
            return Err("No NFT contract detected from that link.".to_string());
        };

        let unit_val = unit_price_wei.trim().parse::<u128>().unwrap_or(0);
        let total_val = unit_val.saturating_mul(u128::from(qty));

        let mut cfg = MintConfig::minimal(chain_id, contract, sig, total_val.to_string());
        cfg.args = args;
        cfg.wallet_addresses = if use_all_wallets {
            self.wallets.iter().map(|w| w.address.clone()).collect()
        } else {
            vec![wallet.address.clone()]
        };
        cfg.mev_mode = MevMode::Public;
        cfg.trigger = TriggerMode::Manual;
        cfg.gas_strategy = GasStrategy::Standard;
        cfg.safety = self.settings.safety.clone();
        Ok((label, cfg))
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        let line = format!("[{}] {}", Utc::now().format("%H:%M:%S"), msg.into());
        self.logs.insert(0, line);
        if self.logs.len() > 200 {
            self.logs.truncate(200);
        }
    }

    fn reload_task(&self) -> Task<Message> {
        let Some(engine) = self.engine.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let chains = engine.list_chains().await.map_err(|e| e.to_string())?;
                let targets = engine.list_targets().await.map_err(|e| e.to_string())?;
                let wallets = engine.list_wallets().await.map_err(|e| e.to_string())?;
                let rpcs = engine
                    .storage()
                    .list_rpcs(None)
                    .await
                    .map_err(|e| e.to_string())?;
                let txs = engine
                    .storage()
                    .list_txs(50)
                    .await
                    .map_err(|e| e.to_string())?;
                let pnl = engine.portfolio_pnl().await.map_err(|e| e.to_string())?;
                let settings = engine.load_settings().await.map_err(|e| e.to_string())?;
                let vault_unlocked = engine.is_vault_unlocked().await;
                Ok(Box::new(SnapshotData {
                    chains,
                    targets,
                    wallets,
                    rpcs,
                    txs,
                    pnl,
                    settings,
                    vault_unlocked,
                }))
            },
            Message::DataLoaded,
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::EngineReady(Ok(engine)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let has_saved = MasterMintEngine::has_saved_vault_password();
                self.has_saved_keyring_password = has_saved;
                self.remember_vault_password = has_saved;
                self.engine = Some(engine.clone());
                self.status_banner = "Engine ready — Embedded SQLite & Multi-Chain EVM".into();
                self.push_log("MasterMint Engine initialized");
                self.push_toast(
                    ToastLevel::Success,
                    "Engine Ready",
                    "Connected to embedded SQLite & multi-chain EVM pool",
                );
                let mut tasks = vec![self.reload_task(), Task::done(Message::RefreshGas)];
                if has_saved {
                    tasks.push(Task::perform(
                        async move {
                            engine
                                .try_auto_unlock_vault_from_keyring()
                                .await
                                .map_err(|e| e.to_string())
                        },
                        Message::AutoUnlockFinished,
                    ));
                }
                Task::batch(tasks)
            }
            Message::EngineReady(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Engine init error: {err}");
                self.push_log(format!("ERROR: {err}"));
                self.push_toast(ToastLevel::Error, "Engine Init Failed", err);
                Task::none()
            }
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                Task::none()
            }
            Message::SelectChain(slug) => {
                if let Some(c) = self.chains.iter().find(|c| c.slug == slug) {
                    self.network_is_testnet = c.is_testnet;
                }
                self.selected_chain_slug = slug;
                self.gas_history.clear();
                self.gas_quote = None;
                self.push_log(format!(
                    "Switched active chain to {} (id={})",
                    self.selected_chain_slug,
                    self.current_chain_id()
                ));
                Task::done(Message::RefreshGas)
            }
            Message::SwitchNetworkMode(want_testnet) => {
                if self.network_is_testnet == want_testnet {
                    return Task::none();
                }
                self.network_is_testnet = want_testnet;
                let paired = paired_chain_slug(&self.selected_chain_slug, want_testnet);
                let next_slug = paired
                    .filter(|s| {
                        self.chains
                            .iter()
                            .any(|c| c.slug == *s && c.is_testnet == want_testnet)
                    })
                    .or_else(|| {
                        self.chains
                            .iter()
                            .find(|c| c.is_testnet == want_testnet)
                            .map(|c| c.slug.clone())
                    });
                if let Some(slug) = next_slug {
                    self.selected_chain_slug = slug;
                }
                self.gas_history.clear();
                self.gas_quote = None;
                let mode_label = if want_testnet { "Testnet" } else { "Mainnet" };
                self.status_banner =
                    format!("Switched to {mode_label} — {}", self.selected_chain_slug);
                self.push_log(format!(
                    "Switched network mode to {mode_label} ({})",
                    self.selected_chain_slug
                ));
                Task::done(Message::RefreshGas)
            }
            Message::RefreshAll => self.reload_task(),
            Message::DataLoaded(Ok(data)) => {
                let data = *data;
                self.chain_options = data.chains.iter().map(|c| c.slug.clone()).collect();
                if !self.chain_options.contains(&self.selected_chain_slug)
                    && let Some(first) = self.chain_options.first()
                {
                    self.selected_chain_slug = first.clone();
                }
                if let Some(c) = data
                    .chains
                    .iter()
                    .find(|c| c.slug == self.selected_chain_slug)
                {
                    self.network_is_testnet = c.is_testnet;
                }
                self.chains = data.chains;
                self.targets = data.targets;
                self.wallets = data.wallets;
                self.rpcs = data.rpcs;
                self.txs = data.txs;
                self.pnl = Some(data.pnl);
                self.safety_max_price = data.settings.safety.max_price_wei.clone();
                self.safety_max_total = data.settings.safety.max_total_spend_wei.clone();
                self.safety_max_fee_gwei = data.settings.safety.max_fee_gwei.to_string();
                self.opensea_api_key_input =
                    data.settings.opensea_api_key.clone().unwrap_or_default();
                self.etherscan_api_key_input =
                    data.settings.etherscan_api_key.clone().unwrap_or_default();
                self.reservoir_api_key_input =
                    data.settings.reservoir_api_key.clone().unwrap_or_default();
                self.discord_webhook_input = data
                    .settings
                    .discord_webhook_url
                    .clone()
                    .unwrap_or_default();
                self.telegram_token_input =
                    data.settings.telegram_bot_token.clone().unwrap_or_default();
                self.telegram_chat_id_input =
                    data.settings.telegram_chat_id.clone().unwrap_or_default();
                self.simple_mode = data.settings.ui_simple_mode;
                self.github_repo_input = data
                    .settings
                    .github_repo
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string());
                self.auto_sweep_enabled = data.settings.auto_sweep_enabled;
                self.auto_sweep_dest_input = data
                    .settings
                    .auto_sweep_destination
                    .clone()
                    .unwrap_or_default();
                let mut pkeys = MasterMintEngine::load_rpc_keys_from_os_keyring();
                // Merge any legacy keys from SQLite settings as fallback.
                for (k, v) in &data.settings.rpc_provider_keys {
                    if !pkeys.contains_key(k) && !v.trim().is_empty() {
                        pkeys.insert(k.clone(), v.clone());
                    }
                }
                // Backfill keys from existing preset RPC URLs for users upgrading from v0.1.1.
                for r in &self.rpcs {
                    if !pkeys.contains_key("alchemy")
                        && r.label.ends_with("(Alchemy)")
                        && let Some(k) = r.http_url.split("/v2/").nth(1)
                        && !k.trim().is_empty()
                    {
                        pkeys.insert("alchemy".to_string(), k.trim().to_string());
                    } else if !pkeys.contains_key("infura")
                        && r.label.ends_with("(Infura)")
                        && let Some(k) = r.http_url.split("/v3/").nth(1)
                        && !k.trim().is_empty()
                    {
                        pkeys.insert("infura".to_string(), k.trim().to_string());
                    } else if !pkeys.contains_key("drpc")
                        && r.label.ends_with("(dRPC)")
                        && let Some(k) = r.http_url.split("dkey=").nth(1)
                        && !k.trim().is_empty()
                    {
                        pkeys.insert(
                            "drpc".to_string(),
                            k.split('&').next().unwrap_or("").trim().to_string(),
                        );
                    } else if !pkeys.contains_key("helius")
                        && r.label.ends_with("(Helius)")
                        && let Some(k) = r.http_url.split("api-key=").nth(1)
                        && !k.trim().is_empty()
                    {
                        pkeys.insert(
                            "helius".to_string(),
                            k.split('&').next().unwrap_or("").trim().to_string(),
                        );
                    }
                }
                self.rpc_provider_keys = pkeys;
                let active_slug = RpcProviderPreset::from_label(&self.rpc_provider_choice).slug();
                self.rpc_provider_key_input = self
                    .rpc_provider_keys
                    .get(active_slug)
                    .cloned()
                    .unwrap_or_default();
                self.settings = data.settings;
                self.vault_unlocked = data.vault_unlocked;
                Task::none()
            }
            Message::DataLoaded(Err(err)) => {
                self.status_banner = format!("Load error: {err}");
                self.push_log(format!("ERROR loading state: {err}"));
                Task::none()
            }

            // Analyzer
            Message::AnalyzeInputChanged(v) => {
                self.analyze_input = v;
                Task::none()
            }
            Message::RunAnalyze => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let input = self.analyze_input.clone();
                let chain_id = self.current_chain_id();
                self.status_banner = format!("Analyzing '{input}' on chain {chain_id}...");
                Task::perform(
                    async move {
                        engine
                            .detect(&input, chain_id)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::AnalyzeFinished,
                )
            }
            Message::AnalyzeFinished(Ok(report)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let report = *report;
                let pretty = serde_json::to_string_pretty(&report)
                    .unwrap_or_else(|e| format!("Failed to format report: {e}"));
                let target_summary = report
                    .mint_target
                    .as_ref()
                    .map(|t| format!("{} :: {}", t.platform, t.function_name))
                    .or_else(|| report.mint_function.as_ref().map(|f| f.name.clone()))
                    .unwrap_or_else(|| "no mint target".to_string());
                self.status_banner = format!(
                    "Analysis complete ({:?} confidence): {target_summary}",
                    report.confidence
                );
                self.push_toast(
                    ToastLevel::Success,
                    "Analysis Complete",
                    format!("{target_summary} ({:?})", report.confidence),
                );
                self.analyze_output = pretty;
                self.simple_dry_run_ok = None;
                if let Some(next_ts) = Self::next_detected_start_time(&report) {
                    self.simple_timer_input = format_local_datetime(next_ts);
                    self.simple_timer_enabled = true;
                }
                self.simple_status_msg = format!(
                    "NFT detected ({target_summary}). Continue to Step 3 for a free simulation."
                );
                self.last_detection = Some(report);
                self.last_drop_wallets = None;
                self.push_log(format!(
                    "Analyzed {} -> {target_summary}",
                    self.analyze_input
                ));
                if self
                    .analyze_input
                    .to_ascii_lowercase()
                    .contains("opensea.io")
                    || self
                        .last_detection
                        .as_ref()
                        .is_some_and(|r| !r.stages.is_empty())
                {
                    Task::done(Message::CheckDropWallets)
                } else {
                    Task::none()
                }
            }
            Message::CheckDropWallets => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let Some(report) = &self.last_detection else {
                    self.status_banner = "Analyze a drop URL or contract first.".to_string();
                    return Task::none();
                };
                let source = if !report.url.trim().is_empty() {
                    report.url.clone()
                } else {
                    self.analyze_input.clone()
                };
                let chain_id = self.current_chain_id();
                let nft_contract = report.selected_contract.clone();
                let seadrop_contract = report
                    .mint_target
                    .as_ref()
                    .filter(|t| t.platform == "OpenSeaSeaDrop")
                    .map(|t| t.contract.clone());
                self.checking_drop_wallets = true;
                Task::perform(
                    async move {
                        engine
                            .check_opensea_drop_wallets(
                                &source,
                                chain_id,
                                nft_contract.as_deref(),
                                seadrop_contract.as_deref(),
                            )
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::DropWalletsLoaded,
                )
            }
            Message::DropWalletsLoaded(Ok(rep)) => {
                self.checking_drop_wallets = false;
                let rep = *rep;
                self.status_banner = format!(
                    "Whitelist check complete: {}/{} wallet(s) eligible for '{}'",
                    rep.eligible_count, rep.total_wallets, rep.slug
                );
                self.push_log(self.status_banner.clone());
                self.last_drop_wallets = Some(rep);
                Task::none()
            }
            Message::DropWalletsLoaded(Err(err)) => {
                self.checking_drop_wallets = false;
                self.status_banner = format!("Whitelist check note: {err}");
                self.push_log(format!("WARN: whitelist check: {err}"));
                Task::none()
            }
            Message::AnalyzeFinished(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.last_detection = None;
                self.analyze_output = format!("Analysis failed: {err}");
                self.status_banner = format!("Analysis error: {err}");
                self.push_toast(ToastLevel::Error, "Analysis Failed", err);
                Task::none()
            }
            Message::LoadDetectionIntoTask => {
                if let Some(report) = &self.last_detection {
                    let default_wallet = self
                        .wallets
                        .first()
                        .map(|w| w.address.clone())
                        .unwrap_or_else(|| {
                            "0x0000000000000000000000000000000000000000".to_string()
                        });

                    if let Some(target) = &report.mint_target {
                        self.task_label = format!("{} Drop", target.platform);
                        self.task_contract = target.contract.clone();
                        self.task_value = target
                            .value_wei
                            .clone()
                            .or_else(|| report.price_wei.clone())
                            .unwrap_or_else(|| "0".to_string());

                        if target.platform == "OpenSeaSeaDrop"
                            && target.function_name == "mintPublic"
                        {
                            let nft_contract = target
                                .arguments
                                .iter()
                                .find(|a| a.name == "nftContract")
                                .and_then(|a| a.value.clone())
                                .or_else(|| report.selected_contract.clone())
                                .unwrap_or_default();
                            let fee_recipient = target
                                .arguments
                                .iter()
                                .find(|a| a.name == "feeRecipient")
                                .and_then(|a| a.value.clone())
                                .unwrap_or_else(|| {
                                    "0x0000a26b00c1f0df003000390027140000faa719".to_string()
                                });
                            self.task_sig =
                                "mintPublic(address,address,address,uint256)".to_string();
                            let args = vec![
                                CallArg::Address(nft_contract),
                                CallArg::Address(fee_recipient),
                                CallArg::Address(default_wallet),
                                CallArg::Uint("1".to_string()),
                            ];
                            self.task_args =
                                serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string());
                        } else {
                            let arg_types: Vec<&str> =
                                target.arguments.iter().map(|a| a.kind.as_str()).collect();
                            self.task_sig =
                                format!("{}({})", target.function_name, arg_types.join(","));
                            let args: Vec<CallArg> = target
                                .arguments
                                .iter()
                                .map(|a| match a.kind.as_str() {
                                    "address" => CallArg::Address(
                                        a.value.clone().unwrap_or_else(|| default_wallet.clone()),
                                    ),
                                    "bool" => CallArg::Bool(false),
                                    _ => CallArg::Uint(
                                        a.value.clone().unwrap_or_else(|| "1".to_string()),
                                    ),
                                })
                                .collect();
                            self.task_args =
                                serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string());
                        }
                    } else if let Some(contract) = &report.selected_contract {
                        self.task_label = "Detected NFT Mint".to_string();
                        self.task_contract = contract.clone();
                        self.task_value =
                            report.price_wei.clone().unwrap_or_else(|| "0".to_string());
                        if let Some(func) = &report.mint_function {
                            let inputs = report
                                .abi
                                .as_ref()
                                .and_then(|abi| {
                                    abi.functions
                                        .iter()
                                        .find(|f| f.selector == func.selector)
                                        .map(|f| f.inputs.clone())
                                })
                                .unwrap_or_default();
                            self.task_sig = format!("{}({})", func.name, inputs.join(","));
                            let args: Vec<CallArg> = inputs
                                .iter()
                                .map(|ty| match ty.as_str() {
                                    "address" => CallArg::Address(default_wallet.clone()),
                                    _ => CallArg::Uint("1".to_string()),
                                })
                                .collect();
                            self.task_args =
                                serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string());
                        }
                    }
                    if let Some(start_ts) = Self::next_detected_start_time(report) {
                        self.task_trigger_mode = "Clock Timer".to_string();
                        self.task_trigger_value = format_local_datetime(start_ts);
                    }
                    self.task_source_url = if !report.url.trim().is_empty() {
                        report.url.clone()
                    } else {
                        self.analyze_input.clone()
                    };
                    self.active_tab = NavTab::Tasks;
                    self.status_banner =
                        "Loaded analyzed drop into Tasks & Sniper — review and click Create Task"
                            .into();
                }
                Task::none()
            }
            Message::SelectStageIntoTask(stage_idx) => {
                if let Some(report) = &self.last_detection
                    && let Some(stage) = report.stages.get(stage_idx)
                {
                    let default_wallet = self
                        .wallets
                        .first()
                        .map(|w| w.address.clone())
                        .unwrap_or_else(|| {
                            "0x0000000000000000000000000000000000000000".to_string()
                        });
                    self.task_label = stage.name.clone();
                    self.task_contract = stage.contract.clone();
                    self.task_value = stage
                        .price_wei
                        .clone()
                        .or_else(|| report.price_wei.clone())
                        .unwrap_or_else(|| "0".to_string());
                    if stage.function_name == "mintPublic" {
                        let nft_contract = report.selected_contract.clone().unwrap_or_default();
                        let fee_recipient = report
                            .mint_target
                            .as_ref()
                            .and_then(|t| {
                                t.arguments
                                    .iter()
                                    .find(|a| a.name == "feeRecipient")
                                    .and_then(|a| a.value.clone())
                            })
                            .unwrap_or_else(|| {
                                "0x0000a26b00c1f0df003000390027140000faa719".to_string()
                            });
                        self.task_sig = "mintPublic(address,address,address,uint256)".to_string();
                        let args = vec![
                            CallArg::Address(nft_contract),
                            CallArg::Address(fee_recipient),
                            CallArg::Address(default_wallet),
                            CallArg::Uint("1".to_string()),
                        ];
                        self.task_args =
                            serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string());
                    } else {
                        self.task_sig = format!("{}(uint256)", stage.function_name);
                        self.task_args = r#"[{"type":"uint","value":"1"}]"#.to_string();
                    }
                    if let Some(start_ts) = stage.start_time
                        && start_ts > Utc::now().timestamp() as u64
                    {
                        self.task_trigger_mode = "Clock Timer".to_string();
                        self.task_trigger_value = format_local_datetime(start_ts);
                    } else {
                        self.task_trigger_mode = "Manual".to_string();
                        self.task_trigger_value.clear();
                    }
                    self.task_source_url = if !report.url.trim().is_empty() {
                        report.url.clone()
                    } else {
                        self.analyze_input.clone()
                    };
                    self.active_tab = NavTab::Tasks;
                    self.status_banner =
                        format!("Loaded phase '{}' into Tasks & Sniper", stage.name);
                    self.push_toast(
                        ToastLevel::Info,
                        "Phase Selected",
                        format!("{} pre-filled in Tasks & Sniper", stage.name),
                    );
                }
                Task::none()
            }

            // Tasks
            Message::TaskLabelChanged(v) => {
                self.task_label = v;
                Task::none()
            }
            Message::TaskContractChanged(v) => {
                self.task_contract = v;
                Task::none()
            }
            Message::TaskSigChanged(v) => {
                self.task_sig = v;
                Task::none()
            }
            Message::TaskValueChanged(v) => {
                self.task_value = v;
                Task::none()
            }
            Message::TaskArgsChanged(v) => {
                self.task_args = v;
                Task::none()
            }
            Message::TaskGroupChanged(v) => {
                self.task_group = v;
                Task::none()
            }
            Message::ToggleMintWallet(address) => {
                let lc = address.to_ascii_lowercase();
                if !self.selected_mint_wallets.remove(&lc) {
                    self.selected_mint_wallets.insert(lc);
                }
                Task::none()
            }
            Message::SelectAllMintWallets => {
                self.selected_mint_wallets = self
                    .wallets
                    .iter()
                    .map(|w| w.address.to_ascii_lowercase())
                    .collect();
                Task::none()
            }
            Message::ClearMintWallets => {
                self.selected_mint_wallets.clear();
                Task::none()
            }
            Message::TaskMevSelected(v) => {
                self.task_mev_mode = v;
                Task::none()
            }
            Message::TaskTriggerSelected(v) => {
                self.task_trigger_mode = v;
                Task::none()
            }
            Message::TaskTriggerValueChanged(v) => {
                self.task_trigger_value = v;
                Task::none()
            }
            Message::TaskTriggerPreset(preset) => {
                self.task_trigger_mode = "Clock Timer".to_string();
                if preset == "stage" {
                    if let Some(ts) = self
                        .last_detection
                        .as_ref()
                        .and_then(Self::next_detected_start_time)
                    {
                        self.task_trigger_value = format_local_datetime(ts);
                    } else {
                        self.status_banner =
                            "No upcoming stage start time detected — type a clock time manually."
                                .to_string();
                    }
                } else {
                    match parse_schedule_time_local_ms(&preset) {
                        Ok(ms) => {
                            self.task_trigger_value =
                                format_local_datetime((ms.max(0) / 1_000) as u64);
                        }
                        Err(e) => {
                            self.status_banner = format!("Invalid timer preset: {e}");
                        }
                    }
                }
                Task::none()
            }
            Message::TaskTimerLeadChanged(v) => {
                self.task_timer_lead_ms = v;
                Task::none()
            }
            Message::TaskTimerOffsetChanged(v) => {
                self.task_timer_offset_ms = v;
                Task::none()
            }
            Message::ScheduleTask { id, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                if live && !self.settings.safety.allow_live_execution {
                    self.status_banner =
                        "Safety policy blocks live scheduled mint — enable 'Allow LIVE' in RPC & Safety."
                            .to_string();
                    self.push_toast(
                        ToastLevel::Warning,
                        "Dry-Run Safe Active",
                        "Enable 'Allow LIVE broadcast' in RPC & Safety before arming a live timer.",
                    );
                    return Task::none();
                }
                let trigger_ms = if let Some(target) = self.targets.iter().find(|t| t.id == id)
                    && let TriggerMode::Timestamp { unix_secs } = target.config.trigger
                {
                    (unix_secs as i64).saturating_mul(1_000)
                } else {
                    match parse_schedule_time_local_ms(&self.task_trigger_value) {
                        Ok(ms) => ms,
                        Err(err) => {
                            self.status_banner = format!("Invalid timer time: {err}");
                            self.push_toast(ToastLevel::Warning, "Invalid Timer", err.to_string());
                            return Task::none();
                        }
                    }
                };
                let lead_ms = self
                    .task_timer_lead_ms
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(3_000);
                let offset_ms = self.task_timer_offset_ms.trim().parse::<i64>().unwrap_or(0);
                let fire_at_ms = trigger_ms.saturating_add(offset_ms);
                if let Some(prev) = self.snipe_aborts.remove(&id) {
                    prev.abort();
                }
                self.active_snipes.insert(id, (fire_at_ms, live));
                self.busy_ops += 1;
                let when_str = format_local_datetime((fire_at_ms.max(0) / 1_000) as u64);
                let mode_str = if live { "LIVE" } else { "DRY-RUN" };
                self.status_banner = format!(
                    "Timer armed ({mode_str}) at {when_str} {} (lead {lead_ms}ms, offset {offset_ms}ms)",
                    local_tz_label()
                );
                self.push_log(self.status_banner.clone());
                self.push_toast(
                    ToastLevel::Info,
                    "Clock Timer Armed",
                    format!(
                        "Will auto-fire at {when_str} {} ({mode_str})",
                        local_tz_label()
                    ),
                );
                let selected_addrs: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        self.selected_mint_wallets
                            .contains(&w.address.to_ascii_lowercase())
                    })
                    .map(|w| w.address.clone())
                    .collect();
                let join = tokio::spawn(async move {
                    engine
                        .schedule_mint_at_time(
                            id,
                            ScheduledMintOptions {
                                trigger_unix_ms: trigger_ms,
                                pre_sign_lead_ms: lead_ms,
                                offset_ms,
                                dry_run: !live,
                                wallet_group: None,
                                wallet_addresses: selected_addrs,
                                skip_simulation: false,
                            },
                        )
                        .await
                        .map(Box::new)
                        .map_err(|e| e.to_string())
                });
                self.snipe_aborts.insert(id, join.abort_handle());
                Task::perform(
                    async move {
                        match join.await {
                            Ok(res) => res,
                            Err(err) if err.is_cancelled() => {
                                Err("Scheduled clock timer cancelled".to_string())
                            }
                            Err(err) => Err(format!("Scheduled mint failed: {err}")),
                        }
                    },
                    Message::MintCompleted,
                )
            }
            Message::CancelScheduledTask(id) => {
                if let Some(handle) = self.snipe_aborts.remove(&id) {
                    handle.abort();
                }
                self.active_snipes.remove(&id);
                self.status_banner = format!("Cancelled scheduled timer for task {id}");
                self.push_log(self.status_banner.clone());
                self.push_toast(
                    ToastLevel::Info,
                    "Timer Cancelled",
                    self.status_banner.clone(),
                );
                Task::none()
            }
            Message::AllowlistPathChanged(v) => {
                self.allowlist_path_input = v;
                Task::none()
            }
            Message::CreateTask => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let label = self.task_label.clone();
                let chain_id = self.current_chain_id();
                let contract = self.task_contract.clone();
                let sig = self.task_sig.clone();
                let value = self.task_value.clone();
                let args_raw = self.task_args.clone();
                let group = self.task_group.clone();
                let explicit_wallets: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        self.selected_mint_wallets
                            .contains(&w.address.to_ascii_lowercase())
                    })
                    .map(|w| w.address.clone())
                    .collect();
                let mev_str = self.task_mev_mode.clone();
                let trig_mode = self.task_trigger_mode.clone();
                let trig_val = self.task_trigger_value.clone();
                let source_url = (!self.task_source_url.trim().is_empty())
                    .then(|| self.task_source_url.trim().to_string());
                Task::perform(
                    async move {
                        let mut cfg = MintConfig::minimal(chain_id, contract, sig, value);
                        let parsed_args: Vec<CallArg> = serde_json::from_str(&args_raw)
                            .map_err(|e| format!("Invalid Args JSON: {e}"))?;
                        cfg.args = parsed_args;
                        if !explicit_wallets.is_empty() {
                            cfg.wallet_addresses = explicit_wallets;
                            cfg.wallet_group = None;
                        } else if !group.trim().is_empty() {
                            cfg.wallet_group = Some(group);
                        }
                        cfg.mev_mode = match mev_str.as_str() {
                            "FlashbotsProtect" => MevMode::FlashbotsProtect,
                            "MevShare" => MevMode::MevShare,
                            "PrivateBundle" => MevMode::PrivateBundle,
                            _ => MevMode::Public,
                        };
                        cfg.trigger = match trig_mode.as_str() {
                            "Block Number" => {
                                let blk = trig_val
                                    .trim()
                                    .parse::<u64>()
                                    .map_err(|_| "Invalid trigger block number".to_string())?;
                                TriggerMode::BlockNumber { block: blk }
                            }
                            "Clock Timer" | "Unix Timestamp" => {
                                let ms = parse_schedule_time_local_ms(&trig_val)
                                    .map_err(|e| format!("Invalid clock timer: {e}"))?;
                                TriggerMode::Timestamp {
                                    unix_secs: (ms.max(0) / 1_000) as u64,
                                }
                            }
                            _ => TriggerMode::Manual,
                        };
                        engine
                            .create_target(label, source_url, cfg)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::TaskCreated,
                )
            }
            Message::TaskCreated(Ok(target)) => {
                self.status_banner = format!("Created task '{}'", target.label);
                self.push_log(format!(
                    "Created mint task {} ({})",
                    target.label, target.id
                ));
                self.reload_task()
            }
            Message::TaskCreated(Err(err)) => {
                self.status_banner = format!("Create task failed: {err}");
                self.push_log(format!("ERROR: {err}"));
                Task::none()
            }
            Message::ArmTask(id) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .arm_target(id)
                            .await
                            .map(|t| format!("Armed task '{}'", t.label))
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::DisarmTask(id) => {
                if let Some(handle) = self.snipe_aborts.remove(&id) {
                    handle.abort();
                }
                self.active_snipes.remove(&id);
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .disarm_target(id)
                            .await
                            .map(|t| format!("Disarmed task '{}'", t.label))
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::DeleteTask(id) => {
                if let Some(handle) = self.snipe_aborts.remove(&id) {
                    handle.abort();
                }
                self.active_snipes.remove(&id);
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .delete_target(id)
                            .await
                            .map(|_| format!("Deleted task {id}"))
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::SimulateTask(id) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                self.status_banner = format!("Simulating task {id}...");
                Task::perform(
                    async move {
                        let out = engine
                            .simulate_target(id, None)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Simulation ({}): success={} gas_used={} rec_gas={} revert={:?}",
                            out.engine_used,
                            out.success,
                            out.gas_used,
                            out.recommended_gas_limit,
                            out.revert_reason
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::SnipeTask { id, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                if let Some(prev) = self.snipe_aborts.remove(&id) {
                    prev.abort();
                }
                if let Some(target) = self.targets.iter().find(|t| t.id == id)
                    && let TriggerMode::Timestamp { unix_secs } = target.config.trigger
                {
                    self.active_snipes
                        .insert(id, ((unix_secs as i64).saturating_mul(1_000), live));
                }
                self.busy_ops += 1;
                self.status_banner = format!(
                    "Sniping task {id} ({}) — waiting for trigger...",
                    if live { "LIVE" } else { "DRY-RUN" }
                );
                self.push_log(format!(
                    "Started scheduled snipe for task {id} (dry_run={})",
                    !live
                ));
                self.push_toast(
                    ToastLevel::Info,
                    "Sniper Armed",
                    format!(
                        "Waiting for trigger on task {id} ({}). Disarm or Kill to cancel.",
                        if live { "LIVE" } else { "DRY-RUN" }
                    ),
                );
                let selected_addrs: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        self.selected_mint_wallets
                            .contains(&w.address.to_ascii_lowercase())
                    })
                    .map(|w| w.address.clone())
                    .collect();
                let join = tokio::spawn(async move {
                    let req = MintExecutionRequest {
                        target_id: id,
                        wallet_group: None,
                        wallet_addresses: selected_addrs,
                        mev_mode_override: None,
                        max_gas_gwei_override: None,
                        dry_run: !live,
                        skip_simulation: false,
                    };
                    engine
                        .snipe_target(req, std::time::Duration::from_secs(3600))
                        .await
                        .map(Box::new)
                        .map_err(|e| e.to_string())
                });
                self.snipe_aborts.insert(id, join.abort_handle());
                Task::perform(
                    async move {
                        match join.await {
                            Ok(res) => res,
                            Err(err) if err.is_cancelled() => {
                                Err("Scheduled snipe cancelled".to_string())
                            }
                            Err(err) => Err(format!("Snipe task failed: {err}")),
                        }
                    },
                    Message::MintCompleted,
                )
            }
            Message::CheckEligibility(id) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let allowlist = (!self.allowlist_path_input.trim().is_empty())
                    .then(|| self.allowlist_path_input.trim().to_string());
                self.status_banner = format!("Checking wallet whitelist & eligibility for {id}...");
                Task::perform(
                    async move {
                        engine
                            .check_wallet_eligibility(id, None, allowlist.as_deref())
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::EligibilityLoaded,
                )
            }
            Message::EligibilityLoaded(Ok(report)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let report = *report;
                let msg = format!(
                    "Eligibility '{}': {}/{} wallet(s) can mint",
                    report.target_label, report.eligible_count, report.total_wallets
                );
                self.status_banner = msg.clone();
                self.push_toast(
                    if report.eligible_count > 0 {
                        ToastLevel::Success
                    } else {
                        ToastLevel::Warning
                    },
                    "Eligibility Check",
                    msg.clone(),
                );
                self.push_log(msg);
                self.last_eligibility = Some(report);
                Task::none()
            }
            Message::EligibilityLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Eligibility error: {err}");
                self.push_toast(ToastLevel::Error, "Eligibility Check Failed", err);
                Task::none()
            }
            Message::ExecuteTask { id, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let selected_addrs: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        self.selected_mint_wallets
                            .contains(&w.address.to_ascii_lowercase())
                    })
                    .map(|w| w.address.clone())
                    .collect();
                self.status_banner = format!(
                    "{} mint task {id}...",
                    if live { "Executing LIVE" } else { "Dry-run" }
                );
                Task::perform(
                    async move {
                        engine
                            .execute_mint(MintExecutionRequest {
                                target_id: id,
                                wallet_group: None,
                                wallet_addresses: selected_addrs,
                                mev_mode_override: None,
                                max_gas_gwei_override: None,
                                dry_run: !live,
                                skip_simulation: false,
                            })
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::MintCompleted,
                )
            }
            Message::ExecuteEligibleOnly { id, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let selected_addrs: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        self.selected_mint_wallets
                            .contains(&w.address.to_ascii_lowercase())
                    })
                    .map(|w| w.address.clone())
                    .collect();
                let allowlist = (!self.allowlist_path_input.trim().is_empty())
                    .then(|| self.allowlist_path_input.trim().to_string());
                self.status_banner = format!(
                    "{} eligible-only mint for {id}...",
                    if live { "Executing LIVE" } else { "Dry-run" }
                );
                Task::perform(
                    async move {
                        engine
                            .execute_mint_eligible_only(
                                MintExecutionRequest {
                                    target_id: id,
                                    wallet_group: None,
                                    wallet_addresses: selected_addrs,
                                    mev_mode_override: None,
                                    max_gas_gwei_override: None,
                                    dry_run: !live,
                                    skip_simulation: false,
                                },
                                allowlist.as_deref(),
                            )
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::MintCompleted,
                )
            }
            Message::MintCompleted(Ok(report)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let report = *report;
                self.active_snipes.remove(&report.target_id);
                self.snipe_aborts.remove(&report.target_id);
                let ok_cnt = report.outcomes.iter().filter(|o| o.error.is_none()).count();
                let fail_cnt = report.outcomes.len().saturating_sub(ok_cnt);
                let mode = if report.dry_run { "Dry-Run" } else { "LIVE" };
                let msg = format!(
                    "{mode} Mint finished: {ok_cnt} OK, {fail_cnt} Failed (gas {:.2} gwei)",
                    report.gas_quote.max_fee_gwei
                );
                self.status_banner = msg.clone();
                self.push_toast(
                    if fail_cnt == 0 {
                        ToastLevel::Success
                    } else if ok_cnt > 0 {
                        ToastLevel::Warning
                    } else {
                        ToastLevel::Error
                    },
                    &format!("{mode} Mint Result"),
                    msg.clone(),
                );
                self.push_log(msg.clone());
                if report.dry_run {
                    if fail_cnt == 0 && ok_cnt > 0 {
                        self.simple_dry_run_ok = Some(true);
                        self.simple_status_msg = format!(
                            "Simulation passed. Ready to mint (estimated gas {:.2} gwei).",
                            report.gas_quote.max_fee_gwei
                        );
                    } else {
                        let first_err = report
                            .outcomes
                            .iter()
                            .find_map(|o| o.error.as_deref())
                            .map(humanize_revert_reason)
                            .unwrap_or_else(|| {
                                "Simulation failed or no wallet is ready.".to_string()
                            });
                        self.simple_dry_run_ok = Some(false);
                        self.simple_status_msg = format!("Simulation failed: {first_err}");
                    }
                } else {
                    let first_hash = report.outcomes.iter().find_map(|o| o.tx_hash.clone());
                    let first_err = report
                        .outcomes
                        .iter()
                        .find_map(|o| o.error.as_deref())
                        .map(humanize_revert_reason);
                    self.simple_last_tx_summary = Some(if fail_cnt == 0 && ok_cnt > 0 {
                        match first_hash {
                            Some(h) => format!("Mint succeeded. Tx: {h}"),
                            None => format!("Mint succeeded ({ok_cnt} transaction(s) sent)."),
                        }
                    } else {
                        format!("Mint failed: {}", first_err.unwrap_or_else(|| msg.clone()))
                    });
                    self.simple_status_msg = self.simple_last_tx_summary.clone().unwrap_or(msg);
                }
                self.last_mint_report = Some(report);
                if !self.simple_mode {
                    self.active_tab = NavTab::Console;
                }
                self.reload_task()
            }
            Message::MintCompleted(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.active_snipes
                    .retain(|id, _| self.snipe_aborts.get(id).is_some_and(|h| !h.is_finished()));
                let human = humanize_revert_reason(&err);
                self.status_banner = format!("Mint failed: {human}");
                self.push_toast(ToastLevel::Error, "Mint Failed", human.clone());
                self.push_log(format!("ERROR: {human}"));
                Task::none()
            }
            Message::ActionFeedback(Ok(msg)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                if msg.contains("(saved to OS Credential Manager)") {
                    self.has_saved_keyring_password = true;
                }
                self.status_banner = msg.clone();
                self.push_toast(ToastLevel::Success, "Success", msg.clone());
                self.push_log(msg);
                self.reload_task()
            }
            Message::ActionFeedback(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Error: {err}");
                self.push_toast(ToastLevel::Error, "Error", err.clone());
                self.push_log(format!("ERROR: {err}"));
                Task::none()
            }

            // Vault
            Message::VaultPasswordChanged(v) => {
                self.vault_password = v;
                Task::none()
            }
            Message::RememberPasswordToggled(v) => {
                self.remember_vault_password = v;
                Task::none()
            }
            Message::ForgetSavedPassword => {
                match MasterMintEngine::clear_saved_vault_password() {
                    Ok(()) => {
                        self.has_saved_keyring_password = false;
                        self.remember_vault_password = false;
                        self.status_banner =
                            "Removed saved vault password from Windows Credential Manager.".into();
                        self.push_toast(
                            ToastLevel::Success,
                            "Credential Cleared",
                            "Saved vault password removed from OS Credential Manager",
                        );
                        self.push_log("Cleared saved vault password from OS Credential Manager");
                    }
                    Err(err) => {
                        self.status_banner = format!("Failed to clear saved password: {err}");
                        self.push_log(format!("ERROR clearing keyring password: {err}"));
                    }
                }
                Task::none()
            }
            Message::AutoUnlockFinished(Ok(Some(n))) => {
                self.vault_unlocked = true;
                self.has_saved_keyring_password = true;
                let msg = format!("Vault auto-unlocked from OS Credential Manager ({n} wallet(s))");
                self.status_banner = msg.clone();
                self.push_log(msg.clone());
                self.push_toast(ToastLevel::Success, "Vault Unlocked", msg);
                self.reload_task()
            }
            Message::AutoUnlockFinished(Ok(None)) => Task::none(),
            Message::AutoUnlockFinished(Err(err)) => {
                self.push_log(format!("WARN auto-unlock skipped: {err}"));
                Task::none()
            }
            Message::UnlockVault => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let raw_pw = self.vault_password.clone();
                let remember = self.remember_vault_password;
                let pw = SecretString::from(raw_pw.clone());
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let n = engine
                            .unlock_or_create_vault(&pw)
                            .await
                            .map_err(|e| e.to_string())?;
                        let saved_note = if remember {
                            match MasterMintEngine::save_vault_password(&raw_pw) {
                                Ok(()) => " (saved to OS Credential Manager)",
                                Err(_) => " (could not save to OS Credential Manager)",
                            }
                        } else {
                            ""
                        };
                        Ok(format!("Vault unlocked ({n} wallet(s)){saved_note}"))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::LockVault => {
                self.revealed_keys.clear();
                self.last_generated_mnemonic = None;
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine.lock_vault().await;
                        Ok("Vault locked and private keys zeroized".to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::HdCountChanged(v) => {
                self.hd_count = v;
                Task::none()
            }
            Message::HdGroupChanged(v) => {
                self.hd_group = v;
                Task::none()
            }
            Message::DeriveHdWallets => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let count = self
                    .hd_count
                    .trim()
                    .parse::<u32>()
                    .unwrap_or(1)
                    .clamp(1, 50);
                let group = self.hd_group.clone();
                let pw = if self.vault_password.is_empty() {
                    None
                } else {
                    Some(SecretString::from(self.vault_password.clone()))
                };
                Task::perform(
                    async move {
                        let (phrase, added) = engine
                            .create_hd_wallets(None, count, "HD Wallet", &group, pw.as_ref())
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((phrase, added.len()))
                    },
                    Message::HdWalletsDerived,
                )
            }
            Message::HdWalletsDerived(Ok((phrase, count))) => {
                self.last_generated_mnemonic = Some(phrase);
                self.status_banner =
                    format!("Derived {count} HD wallet(s) — BACK UP YOUR MNEMONIC PHRASE BELOW!");
                self.push_log(format!("Derived {count} HD wallet(s)"));
                self.reload_task()
            }
            Message::HdWalletsDerived(Err(err)) => {
                self.status_banner = format!("Error: {err}");
                self.push_log(format!("ERROR: {err}"));
                Task::none()
            }
            Message::ClearMnemonic => {
                self.last_generated_mnemonic = None;
                Task::none()
            }
            Message::ImportKeyHexChanged(v) => {
                self.import_key_hex = v;
                Task::none()
            }
            Message::ImportKeyLabelChanged(v) => {
                self.import_key_label = v;
                Task::none()
            }
            Message::ToggleImportKeyVisibility => {
                self.show_import_key = !self.show_import_key;
                Task::none()
            }
            Message::ToggleRevealKey(address) => {
                let key_id = address.to_ascii_lowercase();
                if self.revealed_keys.remove(&key_id).is_some() {
                    return Task::none();
                }
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let addr_for_cb = key_id.clone();
                Task::perform(
                    async move {
                        engine
                            .export_wallet_private_key(&address)
                            .await
                            .map(|secret| secret.expose_secret().to_string())
                            .map_err(|e| e.to_string())
                    },
                    move |res| Message::PrivateKeyRevealed(addr_for_cb, res),
                )
            }
            Message::PrivateKeyRevealed(address_lc, res) => {
                match res {
                    Ok(pk_hex) => {
                        self.revealed_keys.insert(address_lc, pk_hex);
                    }
                    Err(err) => {
                        self.status_banner = format!("Error: {err}");
                        self.push_log(format!("ERROR: {err}"));
                    }
                }
                Task::none()
            }
            Message::RequestDeleteWallet(address) => {
                self.confirm_delete_wallet = Some(address.to_ascii_lowercase());
                Task::none()
            }
            Message::CancelDeleteWallet => {
                self.confirm_delete_wallet = None;
                Task::none()
            }
            Message::ConfirmDeleteWallet(address) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.confirm_delete_wallet = None;
                self.revealed_keys.remove(&address.to_ascii_lowercase());
                self.selected_mint_wallets
                    .remove(&address.to_ascii_lowercase());
                if self.simple_selected_wallet.eq_ignore_ascii_case(&address) {
                    self.simple_selected_wallet.clear();
                }
                let pw = (!self.vault_password.trim().is_empty())
                    .then(|| SecretString::from(self.vault_password.clone()));
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let removed = engine
                            .delete_wallet(&address, pw.as_ref())
                            .await
                            .map_err(|e| e.to_string())?;
                        if removed {
                            Ok(format!("Deleted wallet {address}"))
                        } else {
                            Err(format!("Wallet not found: {address}"))
                        }
                    },
                    Message::ActionFeedback,
                )
            }
            Message::CopyToClipboard(label, value) => {
                self.status_banner = format!("Copied {label} to clipboard");
                self.push_toast(
                    ToastLevel::Info,
                    "Copied",
                    format!("{label} copied to clipboard"),
                );
                iced::clipboard::write(value)
            }
            Message::DisperseFromChanged(v) => {
                self.disperse_from = v;
                Task::none()
            }
            Message::DisperseGroupChanged(v) => {
                self.disperse_group = v;
                Task::none()
            }
            Message::DisperseAmountChanged(v) => {
                self.disperse_amount_eth = v;
                Task::none()
            }
            Message::RunDisperseEth => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let from = self.disperse_from.trim().to_string();
                let group = self.disperse_group.trim().to_string();
                let amt_str = self.disperse_amount_eth.trim().to_string();
                let dry_run = !self.settings.safety.allow_live_execution;
                let recipients: Vec<String> = self
                    .wallets
                    .iter()
                    .filter(|w| {
                        (group.is_empty() || w.group_name.eq_ignore_ascii_case(&group))
                            && !w.address.eq_ignore_ascii_case(&from)
                    })
                    .map(|w| w.address.clone())
                    .collect();
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        if from.is_empty() {
                            return Err("Enter source From Address first".to_string());
                        }
                        if recipients.is_empty() {
                            return Err("No recipient wallets found in target group".to_string());
                        }
                        let wei = parse_wei(&format!("{amt_str} eth"))
                            .map_err(|e| format!("Invalid ETH amount: {e}"))?;
                        let hashes = engine
                            .disperse_eth(chain_id, &from, &recipients, wei, dry_run)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Disperse (dry_run={dry_run}): {} transfer(s) prepared/sent",
                            hashes.len()
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::SweepGroupChanged(v) => {
                self.sweep_group = v;
                Task::none()
            }
            Message::SweepDestChanged(v) => {
                self.sweep_dest = v;
                Task::none()
            }
            Message::RunSweepEth => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let group = self.sweep_group.trim().to_string();
                let dest = self.sweep_dest.trim().to_string();
                let dry_run = !self.settings.safety.allow_live_execution;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        if dest.is_empty() {
                            return Err("Enter sweep destination address first".to_string());
                        }
                        let hashes = engine
                            .sweep_eth(chain_id, &group, &dest, dry_run)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Sweep (dry_run={dry_run}): {} wallet(s) swept to {dest}",
                            hashes.len()
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::ImportPrivateKey => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let key = self.import_key_hex.clone();
                let label = self.import_key_label.clone();
                let group = self.hd_group.clone();
                let pw = if self.vault_password.is_empty() {
                    None
                } else {
                    Some(SecretString::from(self.vault_password.clone()))
                };
                self.import_key_hex.clear();
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let meta = engine
                            .import_private_key(&key, &label, &group, pw.as_ref())
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!("Imported wallet {}", meta.address))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::RefreshBalances => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                Task::perform(
                    async move {
                        engine
                            .wallet_balances(chain_id)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::BalancesLoaded,
                )
            }
            Message::BalancesLoaded(Ok(bals)) => {
                self.balances = bals;
                self.status_banner = "Wallet balances updated".into();
                Task::none()
            }
            Message::BalancesLoaded(Err(err)) => {
                self.status_banner = format!("Balance error: {err}");
                Task::none()
            }

            // Gas & RPC & Safety
            Message::RefreshGas => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                Task::perform(
                    async move {
                        engine
                            .quote_gas(chain_id, &GasStrategy::Standard)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::GasLoaded,
                )
            }
            Message::GasLoaded(Ok(q)) => {
                self.push_log(format!(
                    "Gas quote chain {}: {:.2} gwei (prio {:.2} gwei)",
                    q.chain_id, q.max_fee_gwei, q.priority_fee_gwei
                ));
                let base_gwei = (q.max_fee_gwei - q.priority_fee_gwei).max(0.0);
                self.gas_history.push(GasSample {
                    label: Utc::now().format("%H:%M:%S").to_string(),
                    base_fee_gwei: base_gwei,
                    max_fee_gwei: q.max_fee_gwei,
                });
                if self.gas_history.len() > 30 {
                    self.gas_history.remove(0);
                }
                self.gas_quote = Some(q);
                Task::none()
            }
            Message::GasLoaded(Err(err)) => {
                self.status_banner = format!("Gas quote error: {err}");
                Task::none()
            }
            Message::BenchmarkRpcs => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let chain_id = self.current_chain_id();
                self.status_banner = format!("Benchmarking RPCs for chain {chain_id}...");
                Task::perform(
                    async move {
                        engine
                            .benchmark_rpcs(chain_id)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::RpcBenchLoaded,
                )
            }
            Message::RpcBenchLoaded(Ok(health)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let healthy_cnt = health.iter().filter(|h| h.healthy).count();
                self.rpc_health = health;
                self.status_banner = format!("RPC benchmark complete ({healthy_cnt} healthy)");
                self.push_toast(
                    ToastLevel::Success,
                    "RPC Benchmark",
                    format!("{healthy_cnt} endpoint(s) healthy"),
                );
                self.reload_task()
            }
            Message::RpcBenchLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("RPC bench error: {err}");
                self.push_toast(ToastLevel::Error, "RPC Benchmark Failed", err);
                Task::none()
            }
            Message::NewRpcLabelChanged(v) => {
                self.new_rpc_label = v;
                Task::none()
            }
            Message::RpcProviderSelected(v) => {
                // Save any draft? Only swap strictly to the selected provider's saved key
                // so switching Alchemy -> dRPC NEVER displays Alchemy's API key.
                self.rpc_provider_choice = v;
                let slug = RpcProviderPreset::from_label(&self.rpc_provider_choice).slug();
                self.rpc_provider_key_input = self
                    .rpc_provider_keys
                    .get(slug)
                    .cloned()
                    .unwrap_or_default();
                self.rpc_provider_show_key = false;
                Task::none()
            }
            Message::RpcProviderKeyChanged(v) => {
                self.rpc_provider_key_input = v;
                Task::none()
            }
            Message::RpcProviderToggleShowKey => {
                self.rpc_provider_show_key = !self.rpc_provider_show_key;
                Task::none()
            }
            Message::ApplyRpcProvider => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let provider = RpcProviderPreset::from_label(&self.rpc_provider_choice);
                let api_key = self.rpc_provider_key_input.trim().to_string();
                let mut keyring_note = "";
                if !api_key.is_empty() {
                    self.rpc_provider_keys
                        .insert(provider.slug().to_string(), api_key.clone());
                    if MasterMintEngine::store_rpc_key_in_os_keyring(provider, &api_key).is_ok() {
                        keyring_note = " + OS Keyring";
                    }
                }
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let count = engine
                            .apply_rpc_provider_preset(provider, &api_key)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Configured {count} {} HTTP + WS RPC endpoint(s) at Priority 1 (saved{keyring_note})",
                            provider.label()
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::RemoveRpcProvider => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let provider = RpcProviderPreset::from_label(&self.rpc_provider_choice);
                self.rpc_provider_keys.remove(provider.slug());
                let _ = MasterMintEngine::delete_rpc_key_from_os_keyring(provider);
                self.rpc_provider_key_input.clear();
                self.rpc_provider_show_key = false;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let removed = engine
                            .remove_rpc_provider_preset(provider)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Removed {} saved key and {removed} RPC endpoint(s)",
                            provider.label()
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::DeleteRpc(id) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine.delete_rpc(id).await.map_err(|e| e.to_string())?;
                        Ok("Removed RPC endpoint".to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::NewRpcHttpChanged(v) => {
                self.new_rpc_http = v;
                Task::none()
            }
            Message::NewRpcWsChanged(v) => {
                self.new_rpc_ws = v;
                Task::none()
            }
            Message::AddRpc => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let profile = RpcEndpointProfile {
                    id: Uuid::new_v4(),
                    chain_id: self.current_chain_id(),
                    label: self.new_rpc_label.clone(),
                    http_url: self.new_rpc_http.clone(),
                    ws_url: if self.new_rpc_ws.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_rpc_ws.clone())
                    },
                    priority: 5,
                    enabled: true,
                    last_latency_ms: None,
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine.add_rpc(profile).await.map_err(|e| e.to_string())?;
                        Ok("Added custom RPC endpoint".to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::SafetyMaxPriceChanged(v) => {
                self.safety_max_price = v;
                Task::none()
            }
            Message::SafetyMaxTotalChanged(v) => {
                self.safety_max_total = v;
                Task::none()
            }
            Message::SafetyMaxFeeGweiChanged(v) => {
                self.safety_max_fee_gwei = v;
                Task::none()
            }
            Message::SafetyRequireSimToggled(v) => {
                self.settings.safety.require_simulation = v;
                Task::none()
            }
            Message::SafetyAllowLiveToggled(v) => {
                self.settings.safety.allow_live_execution = v;
                Task::none()
            }
            Message::OpenSeaApiKeyChanged(v) => {
                self.opensea_api_key_input = v;
                Task::none()
            }
            Message::RequestFreeOpenSeaKey => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.requesting_free_os_key = true;
                self.status_banner =
                    "Requesting free-tier OpenSea API key (valid 7 days)...".to_string();
                Task::perform(
                    async move {
                        engine
                            .request_free_opensea_api_key()
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::FreeOpenSeaKeyResult,
                )
            }
            Message::FreeOpenSeaKeyResult(Ok(key)) => {
                self.requesting_free_os_key = false;
                self.opensea_api_key_input = key.clone();
                self.settings.opensea_api_key = Some(key);
                self.status_banner =
                    "Generated & saved free OpenSea API key (valid 7 days)!".to_string();
                self.push_toast(
                    ToastLevel::Success,
                    "OpenSea Key Ready",
                    "Free-tier key saved to settings. Now re-analyze or check wallets!",
                );
                self.push_log(self.status_banner.clone());
                Task::none()
            }
            Message::FreeOpenSeaKeyResult(Err(err)) => {
                self.requesting_free_os_key = false;
                self.status_banner = format!("Failed to get OpenSea free key: {err}");
                self.push_toast(ToastLevel::Error, "OpenSea Key Error", err.clone());
                self.push_log(format!("ERROR: {err}"));
                Task::none()
            }
            Message::EtherscanApiKeyChanged(v) => {
                self.etherscan_api_key_input = v;
                Task::none()
            }
            Message::ReservoirApiKeyChanged(v) => {
                self.reservoir_api_key_input = v;
                Task::none()
            }
            Message::DiscordWebhookChanged(v) => {
                self.discord_webhook_input = v;
                Task::none()
            }
            Message::TelegramTokenChanged(v) => {
                self.telegram_token_input = v;
                Task::none()
            }
            Message::TelegramChatIdChanged(v) => {
                self.telegram_chat_id_input = v;
                Task::none()
            }
            Message::TestWebhooks => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move { engine.test_webhooks().await.map_err(|e| e.to_string()) },
                    Message::ActionFeedback,
                )
            }
            Message::SaveSettings => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let max_price = match parse_wei(&self.safety_max_price) {
                    Ok(v) => v.to_string(),
                    Err(e) => {
                        self.push_toast(
                            ToastLevel::Error,
                            "Invalid Max Price Cap",
                            format!("Cannot save safety settings: {e}"),
                        );
                        return Task::none();
                    }
                };
                let max_total = match parse_wei(&self.safety_max_total) {
                    Ok(v) => v.to_string(),
                    Err(e) => {
                        self.push_toast(
                            ToastLevel::Error,
                            "Invalid Max Total Spend Cap",
                            format!("Cannot save safety settings: {e}"),
                        );
                        return Task::none();
                    }
                };
                let max_fee_gwei = match self.safety_max_fee_gwei.trim().parse::<u64>() {
                    Ok(g) => g,
                    Err(_) => {
                        self.push_toast(
                            ToastLevel::Error,
                            "Invalid Max Gas Cap",
                            "Max Fee (gwei) must be a valid non-negative integer.",
                        );
                        return Task::none();
                    }
                };
                let mut s = self.settings.clone();
                s.safety.max_price_wei = max_price;
                s.safety.max_total_spend_wei = max_total;
                s.safety.max_fee_gwei = max_fee_gwei;
                s.opensea_api_key = (!self.opensea_api_key_input.trim().is_empty())
                    .then(|| self.opensea_api_key_input.trim().to_string());
                s.etherscan_api_key = (!self.etherscan_api_key_input.trim().is_empty())
                    .then(|| self.etherscan_api_key_input.trim().to_string());
                s.reservoir_api_key = (!self.reservoir_api_key_input.trim().is_empty())
                    .then(|| self.reservoir_api_key_input.trim().to_string());
                s.discord_webhook_url = (!self.discord_webhook_input.trim().is_empty())
                    .then(|| self.discord_webhook_input.trim().to_string());
                s.telegram_bot_token = (!self.telegram_token_input.trim().is_empty())
                    .then(|| self.telegram_token_input.trim().to_string());
                s.telegram_chat_id = (!self.telegram_chat_id_input.trim().is_empty())
                    .then(|| self.telegram_chat_id_input.trim().to_string());
                s.ui_simple_mode = self.simple_mode;
                s.github_repo = (!self.github_repo_input.trim().is_empty())
                    .then(|| self.github_repo_input.trim().to_string());
                s.auto_sweep_enabled = self.auto_sweep_enabled;
                s.auto_sweep_destination = (!self.auto_sweep_dest_input.trim().is_empty())
                    .then(|| self.auto_sweep_dest_input.trim().to_string());
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine.save_settings(&s).await.map_err(|e| e.to_string())?;
                        Ok("Saved safety guardrails, API keys & webhooks".to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::ChainFilterSelected(v) => {
                self.chain_filter = v;
                Task::none()
            }
            Message::ChainSlugChanged(v) => {
                self.chain_slug_input = v;
                Task::none()
            }
            Message::ChainNameChanged(v) => {
                self.chain_name_input = v;
                Task::none()
            }
            Message::ChainIdChanged(v) => {
                self.chain_id_input = v;
                Task::none()
            }
            Message::ChainSymbolChanged(v) => {
                self.chain_symbol_input = v;
                Task::none()
            }
            Message::ChainRpcChanged(v) => {
                self.chain_rpc_input = v;
                Task::none()
            }
            Message::ChainWsChanged(v) => {
                self.chain_ws_input = v;
                Task::none()
            }
            Message::ChainExplorerChanged(v) => {
                self.chain_explorer_input = v;
                Task::none()
            }
            Message::ChainFamilySelected(v) => {
                self.chain_family_input = v;
                Task::none()
            }
            Message::ChainTestnetToggled(v) => {
                self.chain_is_testnet_input = v;
                Task::none()
            }
            Message::EditChain(slug) => {
                if let Some(c) = self.chains.iter().find(|c| c.slug == slug) {
                    self.chain_slug_input = c.slug.clone();
                    self.chain_name_input = c.name.clone();
                    self.chain_id_input = c.chain_id.to_string();
                    self.chain_symbol_input = c.native_symbol.clone();
                    self.chain_rpc_input = c.default_rpc_url.clone();
                    self.chain_ws_input = c.default_ws_url.clone().unwrap_or_default();
                    self.chain_explorer_input = c.explorer_url.clone();
                    self.chain_family_input = c.family.to_string();
                    self.chain_is_testnet_input = c.is_testnet;
                    self.status_banner =
                        format!("Editing chain '{}' — click Save Chain to apply", c.slug);
                }
                Task::none()
            }
            Message::SaveCustomChain => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let slug = self.chain_slug_input.trim().to_ascii_lowercase();
                let name = self.chain_name_input.trim().to_string();
                let id_raw = self.chain_id_input.trim().to_string();
                let symbol = if self.chain_symbol_input.trim().is_empty() {
                    "ETH".to_string()
                } else {
                    self.chain_symbol_input.trim().to_string()
                };
                let rpc = self.chain_rpc_input.trim().to_string();
                let ws = (!self.chain_ws_input.trim().is_empty())
                    .then(|| self.chain_ws_input.trim().to_string());
                let explorer = self.chain_explorer_input.trim().to_string();
                let family = match self.chain_family_input.as_str() {
                    "Solana" => ChainFamily::Solana,
                    "Bitcoin Ordinals" => ChainFamily::BitcoinOrdinals,
                    _ => ChainFamily::Evm,
                };
                let is_testnet = self.chain_is_testnet_input;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let chain_id = id_raw
                            .parse::<u64>()
                            .map_err(|_| "Invalid numeric Chain ID".to_string())?;
                        let cfg = ChainConfig {
                            chain_id,
                            slug: slug.clone(),
                            name,
                            family,
                            native_symbol: symbol,
                            default_rpc_url: rpc,
                            default_ws_url: ws,
                            explorer_url: explorer,
                            supports_flashbots: chain_id == 1 || chain_id == 11155111,
                            is_testnet,
                        };
                        engine.upsert_chain(cfg).await.map_err(|e| e.to_string())?;
                        Ok(format!("Saved blockchain '{slug}' (id={chain_id})"))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::DeleteChain(slug) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .delete_chain(&slug)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!("Deleted blockchain '{slug}'"))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::ResetChains => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let chains = engine.reset_chains().await.map_err(|e| e.to_string())?;
                        Ok(format!("Reset {} default blockchains", chains.len()))
                    },
                    Message::ActionFeedback,
                )
            }

            // Tx controls
            Message::CheckTxStatus(chain_id, hash) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let st = engine
                            .tx_status(chain_id, &hash)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Tx {} => {:?} (tokens: {:?})",
                            st.tx_hash, st.status, st.minted_token_ids
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::SpeedupTx(hash) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let live = self.settings.safety.allow_live_execution;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .speedup_tx(&hash, 25, !live)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::CancelTx(hash) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let live = self.settings.safety.allow_live_execution;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .cancel_tx(&hash, 25, !live)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionFeedback,
                )
            }
            Message::OpenTxInExplorer(chain_id, hash) => {
                let configured = self
                    .chains
                    .iter()
                    .find(|c| c.chain_id == chain_id)
                    .map(|c| c.explorer_url.as_str());
                let url = ChainRegistry::explorer_tx_url(chain_id, &hash, configured);
                open_external_url(&url);
                self.status_banner = format!("Opened {url}");
                Task::none()
            }
            Message::OpenUrl(url) => {
                open_external_url(&url);
                self.status_banner = format!("Opened {url}");
                Task::none()
            }
            Message::LiveTxSyncLoaded(Some((txs, pnl))) => {
                let prev_count = self.txs.len();
                self.txs = txs;
                self.pnl = Some(pnl);
                // Keep Simple Mode clean if a newly synced confirmed tx arrived.
                if self.txs.len() > prev_count && prev_count > 0 {
                    let newest = &self.txs[0];
                    self.push_log(format!(
                        "Live sync detected tx {} ({:?}) on {}",
                        short_addr(&newest.tx_hash),
                        newest.status,
                        self.chain_display_name(newest.chain_id)
                    ));
                }
                Task::none()
            }
            Message::LiveTxSyncLoaded(None) => Task::none(),
            Message::AutoSweepToggled(v) => {
                self.auto_sweep_enabled = v;
                Task::none()
            }
            Message::AutoSweepDestChanged(v) => {
                self.auto_sweep_dest_input = v;
                Task::none()
            }
            Message::Eip7702SponsorChanged(v) => {
                self.eip7702_sponsor_input = v;
                Task::none()
            }
            Message::Eip7702DelegatorChanged(v) => {
                self.eip7702_delegator_input = v;
                Task::none()
            }
            Message::Eip7702DelegateChanged(v) => {
                self.eip7702_delegate_input = v;
                Task::none()
            }
            Message::Eip7702TargetChanged(v) => {
                self.eip7702_target_input = v;
                Task::none()
            }
            Message::Eip7702CalldataChanged(v) => {
                self.eip7702_calldata_input = v;
                Task::none()
            }
            Message::MevBundleTxsChanged(v) => {
                self.mev_bundle_txs_input = v;
                Task::none()
            }
            Message::MevBundleRelayChanged(v) => {
                self.mev_bundle_relay_input = v;
                Task::none()
            }
            Message::RunEip7702Build { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let sponsor = self.eip7702_sponsor_input.clone();
                let delegator = self.eip7702_delegator_input.clone();
                let delegate = self.eip7702_delegate_input.clone();
                let target = self.eip7702_target_input.clone();
                let calldata = self.eip7702_calldata_input.clone();
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let r = engine
                            .build_eip7702_type4_mint(
                                chain_id, &sponsor, &delegator, &delegate, &target, &calldata, 0,
                                300_000, !live,
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "EIP-7702 Type-4 ({}) ok · tx_hash={} · gas={:.2} gwei · broadcast={:?}",
                            if r.dry_run { "DRY-RUN" } else { "LIVE" },
                            r.tx_hash,
                            r.max_fee_gwei,
                            r.broadcast_tx_hash
                        ))
                    },
                    Message::AdvExecFeedback,
                )
            }
            Message::RunMevSimBundle { send_live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let txs: Vec<String> = self
                    .mev_bundle_txs_input
                    .split([',', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                let relay = (!self.mev_bundle_relay_input.trim().is_empty())
                    .then(|| self.mev_bundle_relay_input.trim().to_string());
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let r = engine
                            .simulate_mev_bundle_with_guardrails(
                                chain_id,
                                txs,
                                None,
                                relay.as_deref(),
                                send_live,
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "MEV Sim (block {}): success={} · gas_used={:?} · error={:?} · builders={} · sent={}",
                            r.target_block,
                            r.success,
                            r.gas_used,
                            r.error,
                            r.endpoints.len(),
                            r.submissions.len()
                        ))
                    },
                    Message::AdvExecFeedback,
                )
            }
            Message::AdvExecFeedback(Ok(msg)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.adv_exec_output = msg.clone();
                self.status_banner = msg.clone();
                self.push_log(msg.clone());
                self.push_toast(ToastLevel::Success, "Advanced Execution", msg);
                Task::none()
            }
            Message::AdvExecFeedback(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.adv_exec_output = format!("ERROR: {err}");
                self.status_banner = format!("Advanced exec error: {err}");
                self.push_log(format!("ERROR: {err}"));
                self.push_toast(ToastLevel::Error, "Advanced Execution Failed", err);
                Task::none()
            }
            Message::SolStreamWsChanged(v) => {
                self.sol_stream_ws_input = v;
                Task::none()
            }
            Message::SolStreamPreview => {
                let watch_accounts = if self.sol_cm_input.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![self.sol_cm_input.trim().to_string()]
                };
                let cfg = engine::solana_mint::GeyserStreamConfig {
                    ws_url: self.sol_stream_ws_input.trim().to_string(),
                    x_token: None,
                    commitment: engine::solana_mint::GeyserCommitment::Processed,
                    watch_accounts,
                    watch_programs: vec![
                        engine::solana_mint::CANDY_MACHINE_V3_PROGRAM_ID.to_string(),
                    ],
                };
                let ws_frames = engine::solana_mint::build_ws_subscribe_frames(&cfg);
                let grpc_json = engine::solana_mint::build_yellowstone_subscribe_json(&cfg);
                self.sol_stream_output = format!(
                    "WS Frames ({}):\n{}\n\nYellowstone Geyser gRPC Filter:\n{}",
                    ws_frames.len(),
                    serde_json::to_string_pretty(&ws_frames).unwrap_or_default(),
                    serde_json::to_string_pretty(&grpc_json).unwrap_or_default()
                );
                self.status_banner = format!(
                    "Generated {} Solana stream subscription frame(s)",
                    ws_frames.len()
                );
                Task::none()
            }
            Message::StartSolStream => {
                if let Some(handle) = self.sol_stream_abort.take() {
                    handle.abort();
                }
                let watch_accounts = if self.sol_cm_input.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![self.sol_cm_input.trim().to_string()]
                };
                let cfg = engine::solana_mint::GeyserStreamConfig {
                    ws_url: self.sol_stream_ws_input.trim().to_string(),
                    x_token: None,
                    commitment: engine::solana_mint::GeyserCommitment::Processed,
                    watch_accounts,
                    watch_programs: vec![
                        engine::solana_mint::CANDY_MACHINE_V3_PROGRAM_ID.to_string(),
                    ],
                };
                match engine::solana_mint::spawn_solana_stream(cfg) {
                    Ok((rx, handle)) => {
                        self.sol_stream_rx = Some(rx);
                        self.sol_stream_abort = Some(handle.abort_handle());
                        self.sol_stream_active = true;
                        self.sol_stream_event_count = 0;
                        self.sol_stream_last_slot = None;
                        self.sol_stream_logs.clear();
                        self.sol_stream_logs
                            .push(format!("Connected to {}", self.sol_stream_ws_input.trim()));
                        self.status_banner = "Solana live WS stream started".to_string();
                        self.push_toast(
                            ToastLevel::Info,
                            "Solana Stream Active",
                            "Streaming slots & Candy Machine updates",
                        );
                    }
                    Err(e) => {
                        self.sol_stream_active = false;
                        self.status_banner = format!("Solana stream error: {e}");
                        self.push_toast(ToastLevel::Error, "Solana Stream Error", e.to_string());
                    }
                }
                Task::none()
            }
            Message::StopSolStream => {
                if let Some(handle) = self.sol_stream_abort.take() {
                    handle.abort();
                }
                self.sol_stream_rx = None;
                self.sol_stream_active = false;
                self.sol_stream_logs
                    .push("Stream stopped by user".to_string());
                self.status_banner = "Solana live WS stream stopped".to_string();
                Task::none()
            }
            Message::DownloadVerifiedUpdate => {
                let repo = if self.github_repo_input.trim().is_empty() {
                    DEFAULT_GITHUB_REPO.to_string()
                } else {
                    self.github_repo_input.trim().to_string()
                };
                let dest_dir = std::env::var_os("USERPROFILE")
                    .map(|p| std::path::PathBuf::from(p).join("Downloads"))
                    .filter(|p| p.exists())
                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                self.downloading_update = true;
                self.downloaded_update = None;
                self.busy_ops += 1;
                self.status_banner =
                    "Downloading & verifying MasterMint-Setup.exe SHA-256...".into();
                Task::perform(
                    async move {
                        download_and_verify_github_release(
                            env!("CARGO_PKG_VERSION"),
                            &repo,
                            "MasterMint-Setup.exe",
                            &dest_dir,
                        )
                        .await
                        .map_err(|e| e.to_string())
                    },
                    Message::UpdateDownloadFinished,
                )
            }
            Message::UpdateDownloadFinished(Ok(dl)) => {
                self.downloading_update = false;
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let msg = format!(
                    "Verified {} ({:.2} MB) — SHA-256 OK: {}… saved to {}",
                    dl.version,
                    dl.size_bytes as f64 / (1024.0 * 1024.0),
                    &dl.sha256_hex[..12.min(dl.sha256_hex.len())],
                    dl.file_path
                );
                self.status_banner = msg.clone();
                self.push_log(msg.clone());
                self.push_toast(ToastLevel::Success, "Update Verified (SHA-256)", msg);
                self.downloaded_update = Some(dl);
                Task::none()
            }
            Message::UpdateDownloadFinished(Err(err)) => {
                self.downloading_update = false;
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Update download failed: {err}");
                self.push_log(format!("ERROR update download: {err}"));
                self.push_toast(ToastLevel::Error, "Update Verification Failed", err);
                Task::none()
            }
            Message::AutoTxStatusResult(hash, res) => {
                self.polling_txs.remove(&hash);
                match res {
                    Ok(st) if st.status != TxStatus::Pending => {
                        let msg = format!(
                            "Tx {} => {:?} (tokens: {:?})",
                            short_addr(&st.tx_hash),
                            st.status,
                            st.minted_token_ids
                        );
                        self.status_banner = msg.clone();
                        self.push_log(msg.clone());
                        let level = if st.status == TxStatus::Confirmed {
                            ToastLevel::Success
                        } else {
                            ToastLevel::Error
                        };
                        let title = if st.status == TxStatus::Confirmed {
                            "Tx Confirmed"
                        } else {
                            "Tx Failed"
                        };
                        self.push_toast(level, title, msg);
                        if let Some(engine) = self.engine.clone() {
                            let chain_id = st.chain_id;
                            let tx_hash = st.tx_hash.clone();
                            let run_sweep = st.status == TxStatus::Confirmed
                                && self.settings.auto_sweep_enabled;
                            let mut tasks = vec![Task::perform(
                                async move {
                                    let txs = engine.storage().list_txs(50).await.ok()?;
                                    let pnl = engine.portfolio_pnl().await.ok()?;
                                    Some((txs, pnl))
                                },
                                |opt| match opt {
                                    Some(pair) => Message::LiveTxSyncLoaded(Some(pair)),
                                    None => Message::RefreshAll,
                                },
                            )];
                            if run_sweep && let Some(eng2) = self.engine.clone() {
                                tasks.push(Task::perform(
                                    async move {
                                        match eng2
                                            .check_and_auto_sweep_confirmed_tx(chain_id, &tx_hash)
                                            .await
                                        {
                                            Ok(Some(s)) => Ok(s),
                                            Ok(None) => Err(String::new()),
                                            Err(e) => Err(format!("Auto-Sweep error: {e}")),
                                        }
                                    },
                                    |res| match res {
                                        Ok(s) => Message::ActionFeedback(Ok(s)),
                                        Err(e) if !e.is_empty() => Message::ActionFeedback(Err(e)),
                                        Err(_) => Message::RefreshAll,
                                    },
                                ));
                            }
                            return Task::batch(tasks);
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::PreviewNft(chain_id, tx_hash, token_id) => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.loading_nft_preview = true;
                self.nft_preview_error = None;
                self.active_nft_preview = None;
                self.status_banner = format!(
                    "Loading NFT preview for Token #{token_id} on {}...",
                    self.chain_display_name(chain_id)
                );
                Task::perform(
                    async move {
                        engine
                            .preview_minted_nft(chain_id, &tx_hash, &token_id)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::NftPreviewLoaded,
                )
            }
            Message::NftPreviewLoaded(Ok(preview)) => {
                self.loading_nft_preview = false;
                self.nft_preview_error = None;
                let title = preview
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("Token #{}", preview.token_id));
                self.status_banner =
                    format!("Loaded NFT preview: {title} ({})", preview.chain_name);
                self.push_log(format!(
                    "NFT preview loaded: {title} [{} #{}]",
                    preview.nft_contract, preview.token_id
                ));
                self.active_nft_preview = Some(*preview);
                Task::none()
            }
            Message::NftPreviewLoaded(Err(err)) => {
                self.loading_nft_preview = false;
                self.nft_preview_error = Some(err.clone());
                self.status_banner = format!("NFT preview error: {err}");
                self.push_log(format!("ERROR loading NFT preview: {err}"));
                Task::none()
            }
            Message::CloseNftPreview => {
                self.active_nft_preview = None;
                self.nft_preview_error = None;
                self.loading_nft_preview = false;
                Task::none()
            }
            Message::ExportTxCsv => {
                let mut csv = String::from(
                    "created_at,chain_id,chain_name,status,tx_hash,wallet,nonce,gas_used,value_wei,minted_token_ids,error\n",
                );
                for tx in &self.txs {
                    let chain_name = self.chain_display_name(tx.chain_id).replace(',', " ");
                    let tokens = tx.minted_token_ids.join("|");
                    let err = tx
                        .error_message
                        .as_deref()
                        .unwrap_or("")
                        .replace([',', '\n'], " ");
                    let gas_used = tx.gas_used.map(|g| g.to_string()).unwrap_or_default();
                    csv.push_str(&format!(
                        "{},{},{},{:?},{},{},{},{},{},{},{}\n",
                        tx.created_at.to_rfc3339(),
                        tx.chain_id,
                        chain_name,
                        tx.status,
                        tx.tx_hash,
                        tx.wallet_address,
                        tx.nonce,
                        gas_used,
                        tx.value_wei,
                        tokens,
                        err
                    ));
                }
                let out_dir = std::env::var_os("USERPROFILE")
                    .map(|p| std::path::PathBuf::from(p).join("Documents"))
                    .filter(|p| p.exists())
                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                let out_path = out_dir.join(format!(
                    "mastermint-tx-history-{}.csv",
                    Utc::now().format("%Y%m%d-%H%M%S")
                ));
                match std::fs::write(&out_path, csv) {
                    Ok(()) => {
                        let msg = format!(
                            "Exported {} tx(s) to {}",
                            self.txs.len(),
                            out_path.display()
                        );
                        self.status_banner = msg.clone();
                        self.push_log(msg.clone());
                        self.push_toast(ToastLevel::Success, "CSV Exported", msg);
                    }
                    Err(e) => {
                        let msg = format!("CSV export failed: {e}");
                        self.status_banner = msg.clone();
                        self.push_log(format!("ERROR {msg}"));
                        self.push_toast(ToastLevel::Error, "Export Failed", msg);
                    }
                }
                Task::none()
            }
            // Artemis Mempool Backrun
            Message::BackrunDeployerChanged(v) => {
                self.backrun_deployer_input = v;
                Task::none()
            }
            Message::BackrunSelectorsChanged(v) => {
                self.backrun_selectors_input = v;
                Task::none()
            }
            Message::BackrunBundleToggled(v) => {
                self.backrun_prefer_bundle = v;
                Task::none()
            }
            Message::StartBackrun { id, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                let deployer = (!self.backrun_deployer_input.trim().is_empty())
                    .then(|| self.backrun_deployer_input.trim().to_string());
                let custom_selectors: Vec<String> = self
                    .backrun_selectors_input
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let prefer_bundle = self.backrun_prefer_bundle;
                let allowlist = (!self.allowlist_path_input.trim().is_empty())
                    .then(|| self.allowlist_path_input.trim().to_string());
                self.status_banner = format!(
                    "Artemis Backrun armed (live={live}) — watching mempool for flipSaleState()/unpause()..."
                );
                self.push_log(self.status_banner.clone());
                Task::perform(
                    async move {
                        engine
                            .backrun_mempool(BackrunRequest {
                                target_id: id,
                                wallet_group: None,
                                deployer_filter: deployer,
                                custom_selectors,
                                prefer_private_bundle: prefer_bundle,
                                only_eligible: allowlist.is_some(),
                                allowlist_path: allowlist,
                                max_wait_secs: 180,
                                poll_interval_ms: 400,
                                dry_run: !live,
                            })
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::BackrunCompleted,
                )
            }
            Message::BackrunCompleted(Ok(report)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let msg = format!(
                    "Artemis Backrun fired on `{}` ({}) -> {} outcome(s)",
                    report.action.matched_label,
                    report.action.matched_selector,
                    report.mint_report.outcomes.len()
                );
                self.status_banner = msg.clone();
                self.push_log(&msg);
                self.last_mint_report = Some(report.mint_report);
                self.push_toast(ToastLevel::Success, "Artemis Backrun Fired", msg);
                Task::done(Message::RefreshAll)
            }
            Message::BackrunCompleted(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Artemis Backrun stopped: {err}");
                self.push_log(self.status_banner.clone());
                self.push_toast(ToastLevel::Warning, "Artemis Backrun", err);
                Task::none()
            }

            // Solana Candy Machine + Jito
            Message::SolRpcChanged(v) => {
                self.sol_rpc_input = v;
                Task::none()
            }
            Message::SolCmChanged(v) => {
                self.sol_cm_input = v;
                Task::none()
            }
            Message::SolKeypairChanged(v) => {
                self.sol_keypair_input = v;
                Task::none()
            }
            Message::SolGroupChanged(v) => {
                self.sol_group_input = v;
                Task::none()
            }
            Message::SolComputePriceChanged(v) => {
                self.sol_compute_price_input = v;
                Task::none()
            }
            Message::SolJitoTipChanged(v) => {
                self.sol_jito_tip_input = v;
                Task::none()
            }
            Message::GenerateSolWallet => {
                let kp = SolanaKeypair::generate();
                self.sol_keypair_input = kp.to_base58();
                self.sol_output = format!(
                    "Generated Solana Ed25519 Wallet:\nPubkey: {}\n(Secret filled into keypair box — save it offline!)",
                    kp.pubkey()
                );
                self.push_toast(
                    ToastLevel::Info,
                    "Solana Wallet Generated",
                    kp.pubkey().to_base58(),
                );
                Task::none()
            }
            Message::InspectSolCm => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let rpc = self.sol_rpc_input.clone();
                let cm = self.sol_cm_input.trim().to_string();
                if cm.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Candy Machine",
                        "Enter a Solana Candy Machine pubkey first.",
                    );
                    return Task::none();
                }
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .solana_inspect_candy_machine(Some(&rpc), &cm)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::SolCmInspected,
                )
            }
            Message::SolCmInspected(Ok(info)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.sol_output = format!(
                    "Standard: {}\nMinted: {} / {} (Remaining: {})\nCollection: {}\nCandy Guard: {}",
                    info.standard,
                    info.items_redeemed,
                    info.items_available,
                    info.remaining,
                    info.collection_mint,
                    info.candy_guard.as_deref().unwrap_or("None")
                );
                self.sol_cm_info = Some(*info);
                self.push_toast(
                    ToastLevel::Success,
                    "Candy Machine Inspected",
                    "On-chain state loaded.",
                );
                Task::none()
            }
            Message::SolCmInspected(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.sol_output = format!("Inspect failed: {err}");
                self.push_toast(ToastLevel::Error, "Solana Inspect Failed", err);
                Task::none()
            }
            Message::ExecuteSolMint { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let rpc = self.sol_rpc_input.clone();
                let cm = self.sol_cm_input.trim().to_string();
                let kp = self.sol_keypair_input.trim().to_string();
                if cm.is_empty() || kp.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Fields",
                        "Enter both Candy Machine Pubkey and Solana Keypair.",
                    );
                    return Task::none();
                }
                let group = (!self.sol_group_input.trim().is_empty())
                    .then(|| self.sol_group_input.trim().to_string());
                let cu_price = self
                    .sol_compute_price_input
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(50_000);
                let jito_tip = self.sol_jito_tip_input.trim().parse::<u64>().unwrap_or(0);
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let out = engine
                            .solana_mint(
                                &kp,
                                SolanaMintRequest {
                                    rpc_url: rpc,
                                    jito_url: None,
                                    candy_machine: cm,
                                    candy_guard: None,
                                    collection_mint: None,
                                    collection_update_authority: None,
                                    group_label: group,
                                    compute_unit_limit: 400_000,
                                    compute_unit_price_micro_lamports: cu_price,
                                    jito_tip_lamports: jito_tip,
                                    dry_run: !live,
                                },
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Solana {} Mint [{}]\nWallet: {}\nNFT Mint: {}\nRoute: {}\nSignature: {}\nJito Bundle: {}\nSim OK: {} | CU: {:?} | Err: {:?}\nExplorer: {}",
                            if out.dry_run { "DRY-RUN" } else { "LIVE" },
                            out.standard,
                            out.wallet,
                            out.nft_mint,
                            if out.routed_via_jito {
                                "Jito Block Engine"
                            } else {
                                "Direct RPC"
                            },
                            out.signature,
                            out.jito_bundle_id.as_deref().unwrap_or("-"),
                            out.simulated_ok,
                            out.units_consumed,
                            out.error,
                            out.explorer_url
                        ))
                    },
                    Message::SolActionFinished,
                )
            }
            Message::SolActionFinished(Ok(msg)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.sol_output = msg.clone();
                self.push_log(&msg);
                self.push_toast(
                    ToastLevel::Success,
                    "Solana Mint Complete",
                    "Check output panel.",
                );
                Task::none()
            }
            Message::SolActionFinished(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.sol_output = format!("Solana Mint Error: {err}");
                self.push_toast(ToastLevel::Error, "Solana Mint Error", err);
                Task::none()
            }

            // Bitcoin Ordinals / BRC-20 / Runes
            Message::BtcNetworkSelected(v) => {
                self.btc_network_input = v;
                Task::none()
            }
            Message::BtcKeyChanged(v) => {
                self.btc_key_input = v;
                Task::none()
            }
            Message::BtcModeSelected(v) => {
                self.btc_mode_input = v;
                Task::none()
            }
            Message::BtcTickChanged(v) => {
                self.btc_tick_input = v;
                Task::none()
            }
            Message::BtcAmtChanged(v) => {
                self.btc_amt_input = v;
                Task::none()
            }
            Message::BtcRuneIdChanged(v) => {
                self.btc_rune_id_input = v;
                Task::none()
            }
            Message::BtcTextChanged(v) => {
                self.btc_text_input = v;
                Task::none()
            }
            Message::BtcFeeRateChanged(v) => {
                self.btc_fee_rate_input = v;
                Task::none()
            }
            Message::BtcSplitCountChanged(v) => {
                self.btc_split_count_input = v;
                Task::none()
            }
            Message::BtcSplitSatsChanged(v) => {
                self.btc_split_sats_input = v;
                Task::none()
            }
            Message::GenerateBtcWallet => {
                let net = parse_btc_net(&self.btc_network_input);
                let w = BtcWallet::generate(net);
                self.btc_key_input = w.wif();
                self.btc_output = format!(
                    "Generated Bitcoin Taproot Wallet ({net:?}):\nAddress: {}\n(WIF filled into key input — back up offline!)",
                    w.address_string()
                );
                self.push_toast(
                    ToastLevel::Info,
                    "BTC Taproot Wallet Generated",
                    w.address_string(),
                );
                Task::none()
            }
            Message::FetchBtcFees => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let net = parse_btc_net(&self.btc_network_input);
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .btc_recommended_fees(net, None)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::BtcFeesLoaded,
                )
            }
            Message::BtcFeesLoaded(Ok(fees)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.btc_output = format!(
                    "Mempool.space Fees ({}): Fastest {} | 30m {} | 1h {} | Economy {} | Min {} sat/vB",
                    self.btc_network_input,
                    fees.fastest_fee,
                    fees.half_hour_fee,
                    fees.hour_fee,
                    fees.economy_fee,
                    fees.minimum_fee
                );
                self.btc_fees = Some(fees);
                Task::none()
            }
            Message::BtcFeesLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.btc_output = format!("Fee fetch failed: {err}");
                self.push_toast(ToastLevel::Error, "BTC Fee Fetch Failed", err);
                Task::none()
            }
            Message::CheckBtcUtxos => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let net = parse_btc_net(&self.btc_network_input);
                let key = self.btc_key_input.trim().to_string();
                let addr = match BtcWallet::from_secret(&key, net) {
                    Ok(w) => w.address_string(),
                    Err(_) if !key.is_empty() => key,
                    Err(e) => {
                        self.push_toast(ToastLevel::Error, "Invalid BTC Key", e.to_string());
                        return Task::none();
                    }
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let utxos = engine
                            .btc_fetch_utxos(&addr, net, None)
                            .await
                            .map_err(|e| e.to_string())?;
                        let total: u64 = utxos.iter().map(|u| u.value).sum();
                        Ok(format!(
                            "Address {addr}\nUTXOs: {} | Total: {} sats ({:.8} BTC)",
                            utxos.len(),
                            total,
                            total as f64 / 1e8
                        ))
                    },
                    Message::BtcActionFinished,
                )
            }
            Message::ExecuteBtcAction { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let key = self.btc_key_input.trim().to_string();
                if key.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing BTC Key",
                        "Enter a Bitcoin WIF/Hex secret key or click Generate Taproot Wallet.",
                    );
                    return Task::none();
                }
                let net = parse_btc_net(&self.btc_network_input);
                let mode = self.btc_mode_input.clone();
                let tick = self.btc_tick_input.clone();
                let amt = self.btc_amt_input.clone();
                let rune_id = self.btc_rune_id_input.clone();
                let text_body = self.btc_text_input.clone();
                let fee_rate = self.btc_fee_rate_input.trim().parse::<u64>().ok();
                let split_count = self
                    .btc_split_count_input
                    .trim()
                    .parse::<usize>()
                    .unwrap_or(4);
                let split_sats = self
                    .btc_split_sats_input
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(20_000);
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        if mode == "Runes Mint" {
                            let (b_str, t_str) = rune_id.split_once(':').ok_or_else(|| {
                                "Rune ID must be BLOCK:TX (e.g. 840000:3)".to_string()
                            })?;
                            let b: u64 = b_str
                                .trim()
                                .parse()
                                .map_err(|_| "Invalid Rune block".to_string())?;
                            let t: u32 = t_str
                                .trim()
                                .parse()
                                .map_err(|_| "Invalid Rune tx index".to_string())?;
                            let out = engine
                                .btc_mint_rune(
                                    &key,
                                    net,
                                    None,
                                    None,
                                    b,
                                    t,
                                    fee_rate,
                                    DEFAULT_POSTAGE_SATS,
                                    !live,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "BTC {} Rune Mint ({})\nWallet: {}\nTXID: {}\nFee: {} sats ({} sat/vB, {} vB)\nExplorer: {}",
                                if out.dry_run { "DRY-RUN" } else { "LIVE" },
                                out.plan.rune_id,
                                out.wallet_address,
                                out.plan.txid,
                                out.plan.fee_sats,
                                out.plan.fee_rate_sat_vb,
                                out.plan.vbytes,
                                out.plan.explorer_url
                            ))
                        } else if mode == "Split UTXOs" {
                            let out = engine
                                .btc_split_utxos(
                                    &key,
                                    net,
                                    None,
                                    split_count,
                                    split_sats,
                                    fee_rate,
                                    !live,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "BTC {} UTXO Split ({} x {} sats)\nTXID: {}\nChange: {} sats | Fee: {} sats ({} vB)\nExplorer: {}",
                                if out.dry_run { "DRY-RUN" } else { "LIVE" },
                                out.plan.split_count,
                                out.plan.amount_each_sats,
                                out.plan.txid,
                                out.plan.change_sats,
                                out.plan.fee_sats,
                                out.plan.vbytes,
                                out.plan.explorer_url
                            ))
                        } else {
                            let payload = if mode == "BRC-20 Mint" {
                                InscriptionPayload::Brc20Mint { tick, amt }
                            } else {
                                InscriptionPayload::Text { body: text_body }
                            };
                            let out = engine
                                .btc_inscribe(
                                    &key,
                                    net,
                                    None,
                                    None,
                                    payload,
                                    fee_rate,
                                    DEFAULT_POSTAGE_SATS,
                                    !live,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "BTC {} Inscription {}\nWallet: {}\nCommit Addr: {}\nCommit TX: {} ({} vB)\nReveal TX: {} ({} vB)\nTotal Fee: {} sats @ {} sat/vB\nExplorer: {}",
                                if out.dry_run { "DRY-RUN" } else { "LIVE" },
                                out.plan.inscription_id,
                                out.wallet_address,
                                out.plan.commit_address,
                                out.plan.commit_txid,
                                out.plan.commit_vbytes,
                                out.plan.reveal_txid,
                                out.plan.reveal_vbytes,
                                out.plan.total_fee_sats,
                                out.plan.fee_rate_sat_vb,
                                out.plan.reveal_explorer_url
                            ))
                        }
                    },
                    Message::BtcActionFinished,
                )
            }
            Message::BtcActionFinished(Ok(msg)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.btc_output = msg.clone();
                self.push_log(&msg);
                self.push_toast(
                    ToastLevel::Success,
                    "Bitcoin Action Complete",
                    "Check output panel.",
                );
                Task::none()
            }
            Message::BtcActionFinished(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.btc_output = format!("Bitcoin Error: {err}");
                self.push_toast(ToastLevel::Error, "Bitcoin Error", err);
                Task::none()
            }

            // Post-Mint & Flip
            Message::SweepContractChanged(v) => {
                self.sweep_contract_input = v;
                Task::none()
            }
            Message::SweepStandardSelected(v) => {
                self.sweep_standard_input = v;
                Task::none()
            }
            Message::NftSweepDestChanged(v) => {
                self.sweep_dest_input = v;
                Task::none()
            }
            Message::NftSweepGroupChanged(v) => {
                self.sweep_group_input = v;
                Task::none()
            }
            Message::SweepTokenIdsChanged(v) => {
                self.sweep_token_ids_input = v;
                Task::none()
            }
            Message::RunNftSweep { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let contract = self.sweep_contract_input.trim().to_string();
                let dest = self.sweep_dest_input.trim().to_string();
                if contract.is_empty() || dest.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Sweep Fields",
                        "Enter NFT contract address and destination vault address.",
                    );
                    return Task::none();
                }
                let standard = self.sweep_standard_input.clone();
                let group = (!self.sweep_group_input.trim().is_empty())
                    .then(|| self.sweep_group_input.trim().to_string());
                let token_ids: Vec<u128> = if self.sweep_token_ids_input.trim().is_empty() {
                    Vec::new()
                } else {
                    let mut parsed = Vec::new();
                    for raw in self.sweep_token_ids_input.split(',') {
                        let t = raw.trim();
                        if t.is_empty() {
                            self.push_toast(
                                ToastLevel::Error,
                                "Invalid Token IDs",
                                "Token IDs list contains an empty entry. Use comma-separated unsigned integers.",
                            );
                            return Task::none();
                        }
                        match t.parse::<u128>() {
                            Ok(id) => parsed.push(id),
                            Err(_) => {
                                self.push_toast(
                                    ToastLevel::Error,
                                    "Invalid Token ID",
                                    format!("'{t}' is not a valid unsigned integer token ID."),
                                );
                                return Task::none();
                            }
                        }
                    }
                    parsed
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let rep = engine
                            .sweep_nfts(NftSweepRequest {
                                chain_id,
                                contract_address: contract,
                                standard,
                                destination: dest,
                                wallet_group: group,
                                token_ids,
                                erc1155_amount: 0,
                                dry_run: !live,
                            })
                            .await
                            .map_err(|e| e.to_string())?;
                        let details = rep
                            .items
                            .iter()
                            .take(10)
                            .map(|it| {
                                format!(
                                    "  {} #{} (qty {}) -> tx={:?} err={:?}",
                                    it.from_wallet, it.token_id, it.amount, it.tx_hash, it.error
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        Ok(format!(
                            "NFT Sweep ({}, dry_run={}): found {} | transferred {} | failed {}\n{details}",
                            rep.standard, rep.dry_run, rep.total_found, rep.transferred, rep.failed
                        ))
                    },
                    Message::PostMintFinished,
                )
            }
            Message::MarketQueryChanged(v) => {
                self.market_query_input = v;
                Task::none()
            }
            Message::FetchMarketStats => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let query = self.market_query_input.trim().to_string();
                if query.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Collection",
                        "Enter an OpenSea slug or 0x contract address.",
                    );
                    return Task::none();
                }
                let chain_id = self.current_chain_id();
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .market_stats(&query, chain_id)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::MarketStatsLoaded,
                )
            }
            Message::MarketStatsLoaded(Ok(stats)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                if let Some(floor) = stats.floor_price_eth {
                    self.list_price_eth_input = format!("{floor:.4}");
                }
                self.post_mint_output = format!(
                    "Market Stats '{}' [{}]\nFloor: {:?} ETH | Best Offer: {:?} WETH | Flip Spread: {:?} ETH | Vol: {:?} ETH",
                    stats.query,
                    stats.source,
                    stats.floor_price_eth,
                    stats.best_offer_weth,
                    stats.instant_flip_spread_eth,
                    stats.total_volume_eth
                );
                self.last_market_stats = Some(*stats);
                self.push_toast(
                    ToastLevel::Success,
                    "Market Stats Loaded",
                    "Floor & Best Offer updated.",
                );
                Task::none()
            }
            Message::MarketStatsLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!("Market stats error: {err}");
                self.push_toast(ToastLevel::Error, "Market Stats Failed", err);
                Task::none()
            }
            Message::ListContractChanged(v) => {
                self.list_contract_input = v;
                Task::none()
            }
            Message::ListWalletChanged(v) => {
                self.list_wallet_input = v;
                Task::none()
            }
            Message::ListTokenIdChanged(v) => {
                self.list_token_id_input = v;
                Task::none()
            }
            Message::ListPriceEthChanged(v) => {
                self.list_price_eth_input = v;
                Task::none()
            }
            Message::ListMintCostChanged(v) => {
                self.list_mint_cost_input = v;
                Task::none()
            }
            Message::ListRoyaltyBpsChanged(v) => {
                self.list_royalty_bps_input = v;
                Task::none()
            }
            Message::RunSeaportList { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let contract = self.list_contract_input.trim().to_string();
                let wallet = if self.list_wallet_input.trim().is_empty() {
                    self.wallets
                        .first()
                        .map(|w| w.address.clone())
                        .unwrap_or_default()
                } else {
                    self.list_wallet_input.trim().to_string()
                };
                let token_id = self.list_token_id_input.trim().to_string();
                let price_eth: f64 = self.list_price_eth_input.trim().parse().unwrap_or(0.0);
                if contract.is_empty() || wallet.is_empty() || price_eth <= 0.0 {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Invalid Listing Input",
                        "Provide NFT contract, wallet address (unlock Vault), and price > 0 ETH.",
                    );
                    return Task::none();
                }
                let mint_cost_wei = self
                    .list_mint_cost_input
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|c| (c.max(0.0) * 1e18) as u128);
                let royalty_bps: u16 = self.list_royalty_bps_input.trim().parse().unwrap_or(0);
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let listing = engine
                            .create_seaport_listing(
                                &wallet,
                                ListingBuildRequest {
                                    chain_id,
                                    collection_contract: contract,
                                    token_id,
                                    is_erc1155: false,
                                    quantity: 1,
                                    price_wei: (price_eth * 1e18) as u128,
                                    duration_secs: 86_400,
                                    marketplace_fee_bps: OPENSEA_DEFAULT_FEE_BPS,
                                    royalty_bps,
                                    royalty_recipient: None,
                                    counter: 0,
                                    mint_cost_wei,
                                },
                                !live,
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Seaport 1.6 {} Order Signed\nOrder Hash: {}\nGross: {:.4} ETH | Net Seller: {:.4} ETH\nProfit: {:?} ETH | ROI: {:?}%\nSubmitted Hash: {:?}",
                            if listing.dry_run { "DRY-RUN" } else { "LIVE" },
                            listing.order_hash,
                            listing.profit_estimate.listing_price_eth,
                            listing.profit_estimate.seller_net_eth,
                            listing.profit_estimate.net_profit_eth,
                            listing.profit_estimate.roi_pct,
                            listing.submitted_order_hash
                        ))
                    },
                    Message::PostMintFinished,
                )
            }
            Message::RevealContractChanged(v) => {
                self.reveal_contract_input = v;
                Task::none()
            }
            Message::RevealTokenIdChanged(v) => {
                self.reveal_token_id_input = v;
                Task::none()
            }
            Message::RunCheckReveal => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let contract = self.reveal_contract_input.trim().to_string();
                if contract.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Contract",
                        "Enter NFT contract address.",
                    );
                    return Task::none();
                }
                let chain_id = self.current_chain_id();
                let sample_id: u64 = self.reveal_token_id_input.trim().parse().unwrap_or(1);
                let prev_hash = self.last_reveal.as_ref().map(|r| r.uri_sha256.clone());
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .check_reveal_status(
                                chain_id,
                                &contract,
                                sample_id,
                                None,
                                prev_hash.as_deref(),
                            )
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::RevealChecked,
                )
            }
            Message::RevealChecked(Ok(snap)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!(
                    "Reveal Status ({} #{}): {}\nURI: {}\nName: {:?} | Traits: {}",
                    snap.contract,
                    snap.sample_token_id,
                    snap.reveal_reason,
                    snap.token_uri,
                    snap.metadata_name,
                    snap.trait_count
                );
                let revealed = snap.looks_revealed;
                self.last_reveal = Some(*snap);
                self.push_toast(
                    if revealed {
                        ToastLevel::Success
                    } else {
                        ToastLevel::Info
                    },
                    if revealed {
                        "Collection Revealed!"
                    } else {
                        "Reveal Pending"
                    },
                    self.post_mint_output.clone(),
                );
                Task::none()
            }
            Message::RevealChecked(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!("Reveal check failed: {err}");
                self.push_toast(ToastLevel::Error, "Reveal Check Failed", err);
                Task::none()
            }
            Message::RarityStartChanged(v) => {
                self.rarity_start_input = v;
                Task::none()
            }
            Message::RarityEndChanged(v) => {
                self.rarity_end_input = v;
                Task::none()
            }
            Message::RunRarityRank => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let contract = self.reveal_contract_input.trim().to_string();
                if contract.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Contract",
                        "Enter NFT contract address.",
                    );
                    return Task::none();
                }
                let chain_id = self.current_chain_id();
                let start_id: u64 = self.rarity_start_input.trim().parse().unwrap_or(1);
                let end_id: u64 = self.rarity_end_input.trim().parse().unwrap_or(25);
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .rank_collection_rarity(chain_id, &contract, start_id, end_id, None)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::RarityRanked,
                )
            }
            Message::RarityRanked(Ok(report)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!(
                    "Rarity Ranked {}: {} tokens indexed | {} unique traits | {} owned",
                    report.contract,
                    report.total_indexed,
                    report.unique_traits,
                    report.owned_tokens.len()
                );
                self.last_rarity = Some(*report);
                self.push_toast(
                    ToastLevel::Success,
                    "Rarity Ranking Complete",
                    self.post_mint_output.clone(),
                );
                Task::none()
            }
            Message::RarityRanked(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!("Rarity rank failed: {err}");
                self.push_toast(ToastLevel::Error, "Rarity Rank Failed", err);
                Task::none()
            }
            Message::PostMintFinished(Ok(msg)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = msg.clone();
                self.push_log(msg);
                self.push_toast(
                    ToastLevel::Success,
                    "Post-Mint Action Complete",
                    "Check output box.",
                );
                Task::none()
            }
            Message::PostMintFinished(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!("Error: {err}");
                self.push_toast(ToastLevel::Error, "Post-Mint Error", err);
                Task::none()
            }

            // Trending Mint Radar, Relay Bridge, Approvals, Telegram Bot & Kill Switch
            Message::RadarBlocksChanged(v) => {
                self.radar_blocks_input = v;
                Task::none()
            }
            Message::RunRadarScan => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let chain_id = self.current_chain_id();
                let blocks: u64 = self.radar_blocks_input.trim().parse().unwrap_or(5);
                self.busy_ops += 1;
                self.status_banner = format!(
                    "Scanning last {blocks} blocks on chain {chain_id} for trending NFT mints..."
                );
                Task::perform(
                    async move {
                        engine
                            .scan_trending_mints(chain_id, blocks, 12)
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::RadarScanLoaded,
                )
            }
            Message::RadarScanLoaded(Ok(rep)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let msg = format!(
                    "Radar scanned {} blocks ({} raw logs) -> {} trending collection(s)",
                    rep.blocks_scanned,
                    rep.raw_mint_logs,
                    rep.trending.len()
                );
                self.status_banner = msg.clone();
                self.push_log(&msg);
                self.last_radar = Some(*rep);
                self.push_toast(ToastLevel::Success, "Mint Radar Updated", msg);
                Task::none()
            }
            Message::RadarScanLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.status_banner = format!("Radar scan failed: {err}");
                self.push_toast(ToastLevel::Error, "Mint Radar Error", err);
                Task::none()
            }
            Message::LoadRadarContract(addr) => {
                self.analyze_input = addr;
                Task::done(Message::RunAnalyze)
            }
            Message::BridgeFromChainSelected(v) => {
                self.bridge_from_chain = v;
                Task::none()
            }
            Message::BridgeToChainSelected(v) => {
                self.bridge_to_chain = v;
                Task::none()
            }
            Message::BridgeWalletChanged(v) => {
                self.bridge_wallet_input = v;
                Task::none()
            }
            Message::BridgeAmountChanged(v) => {
                self.bridge_amount_input = v;
                Task::none()
            }
            Message::RunBridgeQuote => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let origin_id = self
                    .chains
                    .iter()
                    .find(|c| c.slug == self.bridge_from_chain)
                    .map(|c| c.chain_id)
                    .unwrap_or(42161);
                let dest_id = self
                    .chains
                    .iter()
                    .find(|c| c.slug == self.bridge_to_chain)
                    .map(|c| c.chain_id)
                    .unwrap_or(8453);
                let wallet = if self.bridge_wallet_input.trim().is_empty() {
                    self.wallets
                        .first()
                        .map(|w| w.address.clone())
                        .unwrap_or_default()
                } else {
                    self.bridge_wallet_input.trim().to_string()
                };
                let amount_eth: f64 = self.bridge_amount_input.trim().parse().unwrap_or(0.0);
                if wallet.is_empty() || amount_eth <= 0.0 {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Invalid Bridge Input",
                        "Provide wallet address (or unlock Vault) and ETH amount > 0.",
                    );
                    return Task::none();
                }
                let amount_wei = (amount_eth * 1e18) as u128;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .bridge_quote(BridgeQuoteRequest {
                                origin_chain_id: origin_id,
                                destination_chain_id: dest_id,
                                user_address: wallet.clone(),
                                recipient_address: wallet,
                                amount_wei,
                            })
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::BridgeQuoteLoaded,
                )
            }
            Message::BridgeQuoteLoaded(Ok(q)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.bridge_output = format!(
                    "Relay Quote ({} -> {}): ETA ~{}s | Relayer Fee: ${} | Gas: ${} | Out: {} wei",
                    q.origin_chain_id,
                    q.destination_chain_id,
                    q.time_estimate_secs.unwrap_or(5),
                    q.relayer_fee_usd.as_deref().unwrap_or("-"),
                    q.gas_fee_usd.as_deref().unwrap_or("-"),
                    q.amount_out_wei.as_deref().unwrap_or("-")
                );
                self.last_bridge_quote = Some(*q);
                self.push_toast(
                    ToastLevel::Success,
                    "Relay Quote Ready",
                    self.bridge_output.clone(),
                );
                Task::none()
            }
            Message::BridgeQuoteLoaded(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.bridge_output = format!("Bridge quote error: {err}");
                self.push_toast(ToastLevel::Error, "Bridge Quote Failed", err);
                Task::none()
            }
            Message::RunBridgeExecute { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let origin_id = self
                    .chains
                    .iter()
                    .find(|c| c.slug == self.bridge_from_chain)
                    .map(|c| c.chain_id)
                    .unwrap_or(42161);
                let dest_id = self
                    .chains
                    .iter()
                    .find(|c| c.slug == self.bridge_to_chain)
                    .map(|c| c.chain_id)
                    .unwrap_or(8453);
                let wallet = if self.bridge_wallet_input.trim().is_empty() {
                    self.wallets
                        .first()
                        .map(|w| w.address.clone())
                        .unwrap_or_default()
                } else {
                    self.bridge_wallet_input.trim().to_string()
                };
                let amount_eth: f64 = self.bridge_amount_input.trim().parse().unwrap_or(0.0);
                if wallet.is_empty() || amount_eth <= 0.0 {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Invalid Bridge Input",
                        "Check wallet & amount.",
                    );
                    return Task::none();
                }
                let amount_wei = (amount_eth * 1e18) as u128;
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let out = engine
                            .bridge_execute(&wallet, origin_id, dest_id, None, amount_wei, !live)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Relay Bridge {} ({origin_id} -> {dest_id}): sim_ok={} tx={:?} err={:?}",
                            if out.dry_run { "DRY-RUN" } else { "LIVE" },
                            out.simulated_ok,
                            out.tx_hash,
                            out.error
                        ))
                    },
                    Message::ActionFeedback,
                )
            }
            Message::ApprovalContractChanged(v) => {
                self.approval_contract_input = v;
                Task::none()
            }
            Message::ApprovalOperatorChanged(v) => {
                self.approval_operator_input = v;
                Task::none()
            }
            Message::RunScanApprovals => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let contract = self.approval_contract_input.trim().to_string();
                if contract.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Contract",
                        "Enter NFT contract 0x address.",
                    );
                    return Task::none();
                }
                let chain_id = self.current_chain_id();
                let op = (!self.approval_operator_input.trim().is_empty())
                    .then(|| self.approval_operator_input.trim().to_string());
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        engine
                            .scan_nft_approvals(chain_id, &contract, None, op.as_deref())
                            .await
                            .map(Box::new)
                            .map_err(|e| e.to_string())
                    },
                    Message::ApprovalsScanned,
                )
            }
            Message::ApprovalsScanned(Ok(rep)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!(
                    "Approval Scan {}: {}/{} active approvals found",
                    rep.contract_address, rep.active_approvals, rep.total_checked
                );
                self.last_approvals = Some(*rep);
                self.push_toast(
                    ToastLevel::Success,
                    "Approvals Scanned",
                    self.post_mint_output.clone(),
                );
                Task::none()
            }
            Message::ApprovalsScanned(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.post_mint_output = format!("Approval scan failed: {err}");
                self.push_toast(ToastLevel::Error, "Approval Scan Error", err);
                Task::none()
            }
            Message::RunSetApproval { approved, live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let contract = self.approval_contract_input.trim().to_string();
                let operator = self.approval_operator_input.trim().to_string();
                if contract.is_empty() || operator.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Approval Fields",
                        "Enter NFT contract and operator address.",
                    );
                    return Task::none();
                }
                let chain_id = self.current_chain_id();
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let rep = engine
                            .set_nft_approval(chain_id, &contract, &operator, approved, None, !live)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "NFT {} ({}, dry_run={}): {} ok, {} failed",
                            if rep.approved { "Approve" } else { "Revoke" },
                            rep.operator,
                            rep.dry_run,
                            rep.succeeded,
                            rep.failed
                        ))
                    },
                    Message::PostMintFinished,
                )
            }
            Message::ToggleTelegramBot => {
                if let Some(tx) = self.tg_bot_shutdown.take() {
                    let _ = tx.send(true);
                    self.status_banner = "Telegram Remote Control Bot stopped.".to_string();
                    self.push_log("Telegram Remote Control Bot stopped");
                    self.push_toast(
                        ToastLevel::Info,
                        "Telegram Bot Stopped",
                        "Two-way remote control offline.",
                    );
                    return Task::none();
                }
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                let token = self.telegram_token_input.trim().to_string();
                let chat_id = self.telegram_chat_id_input.trim().to_string();
                if token.is_empty() || chat_id.is_empty() {
                    self.push_toast(
                        ToastLevel::Warning,
                        "Missing Telegram Config",
                        "Fill both Telegram Bot Token and Chat ID first.",
                    );
                    return Task::none();
                }
                let (tx, rx) = tokio::sync::watch::channel(false);
                self.tg_bot_shutdown = Some(tx);
                let cfg = telegram_bot::TelegramBotConfig::new(token, chat_id);
                self.status_banner = "Telegram Two-Way Remote Control Bot is ONLINE!".to_string();
                self.push_log("Started Telegram Remote Control Bot (locked to owner Chat ID)");
                self.push_toast(
                    ToastLevel::Success,
                    "Telegram Remote Bot Online",
                    "Send /help to your bot on Telegram.",
                );
                Task::perform(
                    async move {
                        telegram_bot::run_polling_loop(engine, cfg, rx)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::TelegramBotExited,
                )
            }
            Message::TelegramBotExited(res) => {
                self.tg_bot_shutdown = None;
                match res {
                    Ok(()) => {
                        self.status_banner = "Telegram Remote Control Bot stopped.".to_string();
                        self.push_log("Telegram Remote Control Bot exited cleanly");
                    }
                    Err(err) => {
                        self.status_banner = format!("Telegram Bot error: {err}");
                        self.push_log(format!("ERROR: Telegram Remote Control Bot exited: {err}"));
                        self.push_toast(ToastLevel::Error, "Telegram Bot Stopped", err);
                    }
                }
                Task::none()
            }
            Message::RunEmergencyKill => {
                for (_, handle) in self.snipe_aborts.drain() {
                    handle.abort();
                }
                self.active_snipes.clear();
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.busy_ops += 1;
                Task::perform(
                    async move {
                        let disarmed = engine
                            .emergency_kill_switch()
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "EMERGENCY KILL SWITCH: disabled live mode & disarmed {disarmed} target(s)"
                        ))
                    },
                    Message::ActionFeedback,
                )
            }

            Message::ToggleSimpleMode(simple) => {
                self.simple_mode = simple;
                self.show_guide = false;
                self.settings.ui_simple_mode = simple;
                self.push_log(if simple {
                    "Switched UI to Simple Mode (Beginner 4-Step Wizard)"
                } else {
                    "Switched UI to Pro Mode (Full 8-Tab Suite)"
                });
                if let Some(engine) = self.engine.clone() {
                    let s = self.settings.clone();
                    return Task::perform(
                        async move {
                            let _ = engine.save_settings(&s).await;
                        },
                        |()| Message::Tick,
                    );
                }
                Task::none()
            }
            Message::ToggleGuide(open) => {
                self.show_guide = open;
                Task::none()
            }
            Message::GithubRepoChanged(v) => {
                self.github_repo_input = v;
                Task::none()
            }
            Message::CheckGithubUpdate => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                self.checking_update = true;
                self.busy_ops += 1;
                let repo_override = if self.github_repo_input.trim().is_empty() {
                    Some(DEFAULT_GITHUB_REPO.to_string())
                } else {
                    Some(self.github_repo_input.trim().to_string())
                };
                self.status_banner = "Checking GitHub for the latest release...".to_string();
                Task::perform(
                    async move {
                        engine
                            .check_github_update(repo_override.as_deref())
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::GithubUpdateLoaded,
                )
            }
            Message::GithubUpdateLoaded(Ok(res)) => {
                self.checking_update = false;
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let level = if res.update_available {
                    ToastLevel::Warning
                } else if res.repo.is_none() || res.latest_version.is_none() {
                    ToastLevel::Info
                } else {
                    ToastLevel::Success
                };
                self.status_banner = res.status_message.clone();
                self.push_toast(level, "GitHub Update Check", res.status_message.clone());
                self.push_log(format!("Update check: {}", res.status_message));
                self.update_status = Some(res);
                Task::none()
            }
            Message::GithubUpdateLoaded(Err(err)) => {
                self.checking_update = false;
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let msg = format!("GitHub update check failed: {err}");
                self.status_banner = msg.clone();
                self.push_toast(ToastLevel::Error, "Update Check Failed", err);
                self.push_log(format!("ERROR: {msg}"));
                Task::none()
            }
            Message::OpenExternalUrl(url) => {
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", "", &url])
                    .spawn();
                self.status_banner = format!("Opening {url}");
                Task::none()
            }
            Message::SimpleNftInputChanged(v) => {
                self.simple_nft_input = v.clone();
                self.analyze_input = v;
                self.simple_dry_run_ok = None;
                Task::none()
            }
            Message::SimpleWalletSelected(choice) => {
                if choice.starts_with("All Vault Wallets") {
                    self.simple_selected_wallet = "ALL".to_string();
                } else if let Some(w) = self.wallets.iter().find(|w| {
                    choice.contains(&short_addr(&w.address)) || choice.contains(&w.address)
                }) {
                    self.simple_selected_wallet = w.address.clone();
                }
                self.simple_dry_run_ok = None;
                Task::none()
            }
            Message::SimpleQuantityChanged(v) => {
                self.simple_quantity = v;
                self.simple_dry_run_ok = None;
                Task::none()
            }
            Message::SimpleStepQuantity(delta) => {
                let current = self.simple_quantity.trim().parse::<i32>().unwrap_or(1);
                let next = (current + delta).clamp(1, 100);
                self.simple_quantity = next.to_string();
                self.simple_dry_run_ok = None;
                Task::none()
            }
            Message::SimpleAnalyze => {
                self.analyze_input = self.simple_nft_input.trim().to_string();
                if self.analyze_input.is_empty() {
                    self.simple_status_msg =
                        "Paste an OpenSea, Zora, Manifold, Highlight, or Magic Eden URL, or a 0x contract address first."
                            .to_string();
                    self.push_toast(
                        ToastLevel::Warning,
                        "Empty Link",
                        "Enter an NFT drop link or contract address first.",
                    );
                    return Task::none();
                }
                self.simple_dry_run_ok = None;
                self.simple_last_tx_summary = None;
                self.simple_status_msg =
                    "Analyzing NFT contract and checking security...".to_string();
                Task::done(Message::RunAnalyze)
            }
            Message::SimpleRunMint { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                if !self.vault_unlocked {
                    self.simple_status_msg =
                        "Vault is locked. Enter your password and click Unlock Vault in Step 1."
                            .to_string();
                    self.push_toast(
                        ToastLevel::Warning,
                        "Vault Locked",
                        "Unlock your wallet vault in Step 1 first.",
                    );
                    return Task::none();
                }
                if live && !self.settings.safety.allow_live_execution {
                    self.simple_status_msg =
                        "Live mode is disabled. Enable 'Allow LIVE' in Pro Mode → RPC & Safety before broadcasting."
                            .to_string();
                    self.push_toast(
                        ToastLevel::Warning,
                        "Dry-Run Safe Active",
                        "Enable 'Allow LIVE broadcast' in RPC & Safety before minting live.",
                    );
                    return Task::none();
                }
                let (label, cfg) = match self.build_simple_mint_config() {
                    Ok(v) => v,
                    Err(e) => {
                        self.simple_status_msg = e.clone();
                        self.push_toast(ToastLevel::Warning, "Not Ready to Mint", e);
                        return Task::none();
                    }
                };
                self.busy_ops += 1;
                self.simple_status_msg = if live {
                    "Preparing LIVE on-chain transaction...".to_string()
                } else {
                    "Running free dry-run simulation (no gas spent)...".to_string()
                };
                let source_url = (!self.simple_nft_input.trim().is_empty())
                    .then(|| self.simple_nft_input.trim().to_string());
                Task::perform(
                    async move {
                        let target = engine
                            .create_target(&label, source_url, cfg)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((Box::new(target), live))
                    },
                    Message::SimpleTargetReady,
                )
            }
            Message::SimpleTargetReady(Ok((target, live))) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                let id = target.id;
                self.targets.insert(0, *target);
                Task::done(Message::ExecuteTask { id, live })
            }
            Message::SimpleTargetReady(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.simple_status_msg = format!("Failed to prepare mint task: {err}");
                self.push_toast(ToastLevel::Error, "Mint Setup Failed", err);
                Task::none()
            }
            Message::SimpleTimerToggled(enabled) => {
                self.simple_timer_enabled = enabled;
                if enabled
                    && self.simple_timer_input.trim().is_empty()
                    && let Some(ts) = self
                        .last_detection
                        .as_ref()
                        .and_then(Self::next_detected_start_time)
                {
                    self.simple_timer_input = format_local_datetime(ts);
                }
                Task::none()
            }
            Message::SimpleTimerInputChanged(v) => {
                self.simple_timer_input = v;
                Task::none()
            }
            Message::SimpleUseStageTime => {
                if let Some(ts) = self
                    .last_detection
                    .as_ref()
                    .and_then(Self::next_detected_start_time)
                {
                    self.simple_timer_input = format_local_datetime(ts);
                    self.simple_timer_enabled = true;
                } else {
                    self.simple_status_msg =
                        "No upcoming mint start time detected yet — enter clock time manually (e.g. 02:30:00 or +1m)."
                            .to_string();
                }
                Task::none()
            }
            Message::SimpleScheduleMint { live } => {
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };
                if !self.vault_unlocked {
                    self.simple_status_msg =
                        "Vault is locked. Unlock your wallet in Step 1 first.".to_string();
                    self.push_toast(ToastLevel::Warning, "Vault Locked", "Unlock Step 1 first.");
                    return Task::none();
                }
                if live && !self.settings.safety.allow_live_execution {
                    self.simple_status_msg =
                        "Live mode is disabled. Enable 'Allow LIVE' in Pro Mode → RPC & Safety first."
                            .to_string();
                    self.push_toast(
                        ToastLevel::Warning,
                        "Dry-Run Safe Active",
                        "Enable 'Allow LIVE broadcast' before scheduling a live mint.",
                    );
                    return Task::none();
                }
                let trigger_ms = match parse_schedule_time_local_ms(&self.simple_timer_input) {
                    Ok(ms) => ms,
                    Err(e) => {
                        self.simple_status_msg = format!("Invalid clock timer: {e}");
                        self.push_toast(ToastLevel::Warning, "Invalid Timer", e.to_string());
                        return Task::none();
                    }
                };
                let (label, mut cfg) = match self.build_simple_mint_config() {
                    Ok(v) => v,
                    Err(e) => {
                        self.simple_status_msg = e.clone();
                        self.push_toast(ToastLevel::Warning, "Not Ready to Schedule", e);
                        return Task::none();
                    }
                };
                cfg.trigger = TriggerMode::Timestamp {
                    unix_secs: (trigger_ms.max(0) / 1_000) as u64,
                };
                self.busy_ops += 1;
                self.simple_status_msg = format!(
                    "Scheduling {} mint at {} {}...",
                    if live { "LIVE" } else { "DRY-RUN" },
                    format_local_datetime((trigger_ms.max(0) / 1_000) as u64),
                    local_tz_label()
                );
                let source_url = (!self.simple_nft_input.trim().is_empty())
                    .then(|| self.simple_nft_input.trim().to_string());
                Task::perform(
                    async move {
                        let target = engine
                            .create_target(&label, source_url, cfg)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((Box::new(target), trigger_ms, live))
                    },
                    Message::SimpleTimerTargetReady,
                )
            }
            Message::SimpleTimerTargetReady(Ok((target, trigger_ms, live))) => {
                let Some(engine) = self.engine.clone() else {
                    self.busy_ops = self.busy_ops.saturating_sub(1);
                    return Task::none();
                };
                let id = target.id;
                let when_str = format_local_datetime((trigger_ms.max(0) / 1_000) as u64);
                let mode_str = if live { "LIVE" } else { "DRY-RUN" };
                self.targets.insert(0, *target);
                self.active_snipes.insert(id, (trigger_ms, live));
                self.simple_status_msg = format!(
                    "Clock timer armed ({mode_str}) for {when_str} {} — keep app open until mint fires.",
                    local_tz_label()
                );
                self.push_toast(
                    ToastLevel::Success,
                    "Mint Timer Armed",
                    format!("Auto-fires at {when_str} {} ({mode_str})", local_tz_label()),
                );
                let join = tokio::spawn(async move {
                    engine
                        .schedule_mint_at_time(
                            id,
                            ScheduledMintOptions {
                                trigger_unix_ms: trigger_ms,
                                pre_sign_lead_ms: 3_000,
                                offset_ms: 0,
                                dry_run: !live,
                                wallet_group: None,
                                wallet_addresses: Vec::new(),
                                skip_simulation: false,
                            },
                        )
                        .await
                        .map(Box::new)
                        .map_err(|e| e.to_string())
                });
                self.snipe_aborts.insert(id, join.abort_handle());
                Task::perform(
                    async move {
                        match join.await {
                            Ok(res) => res,
                            Err(err) if err.is_cancelled() => {
                                Err("Scheduled clock timer cancelled".to_string())
                            }
                            Err(err) => Err(format!("Scheduled mint failed: {err}")),
                        }
                    },
                    Message::MintCompleted,
                )
            }
            Message::SimpleTimerTargetReady(Err(err)) => {
                self.busy_ops = self.busy_ops.saturating_sub(1);
                self.simple_status_msg = format!("Failed to schedule timer: {err}");
                self.push_toast(ToastLevel::Error, "Timer Setup Failed", err);
                Task::none()
            }

            Message::DismissToast(id) => {
                self.toaster.dismiss(id);
                Task::none()
            }
            Message::HoverToast(id, hovered) => {
                self.toaster.set_hovered(id, hovered);
                Task::none()
            }
            Message::Tick => {
                self.toaster.dismiss_expired();
                self.tick_counter = self.tick_counter.wrapping_add(1);
                let Some(engine) = self.engine.clone() else {
                    return Task::none();
                };

                let mut tasks: Vec<Task<Message>> = Vec::new();

                // 0. Drain live Solana WS stream events (non-blocking).
                if let Some(rx) = self.sol_stream_rx.as_mut() {
                    let mut drained = 0usize;
                    while drained < 20 {
                        match rx.try_recv() {
                            Ok(ev) => {
                                drained += 1;
                                self.sol_stream_event_count += 1;
                                let line = match ev {
                                    engine::solana_mint::GeyserEvent::SlotUpdate {
                                        slot,
                                        recv_elapsed_us,
                                        ..
                                    } => {
                                        self.sol_stream_last_slot = Some(slot);
                                        format!("[slot #{slot}] +{recv_elapsed_us}us")
                                    }
                                    engine::solana_mint::GeyserEvent::AccountChanged {
                                        slot,
                                        lamports,
                                        recv_elapsed_us,
                                        ..
                                    } => format!(
                                        "[account slot #{slot}] lamports={lamports:?} +{recv_elapsed_us}us"
                                    ),
                                    engine::solana_mint::GeyserEvent::ProgramLog {
                                        slot,
                                        signature,
                                        logs,
                                        ..
                                    } => format!(
                                        "[log slot #{slot}] sig={} ({} lines)",
                                        short_addr(&signature),
                                        logs.len()
                                    ),
                                    engine::solana_mint::GeyserEvent::Disconnected(msg) => {
                                        format!("[warn] {msg}")
                                    }
                                };
                                self.sol_stream_logs.push(line);
                                if self.sol_stream_logs.len() > 24 {
                                    let drop_n = self.sol_stream_logs.len() - 24;
                                    self.sol_stream_logs.drain(0..drop_n);
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }

                // 1. Auto-poll on-chain receipts for every Pending tx (max 6 concurrent).
                for tx in &self.txs {
                    if self.polling_txs.len() >= 6 {
                        break;
                    }
                    if tx.status == TxStatus::Pending && !self.polling_txs.contains(&tx.tx_hash) {
                        self.polling_txs.insert(tx.tx_hash.clone());
                        let eng = engine.clone();
                        let chain_id = tx.chain_id;
                        let hash = tx.tx_hash.clone();
                        let hash_cb = hash.clone();
                        tasks.push(Task::perform(
                            async move {
                                eng.tx_status(chain_id, &hash)
                                    .await
                                    .map_err(|e| e.to_string())
                            },
                            move |res| Message::AutoTxStatusResult(hash_cb.clone(), res),
                        ));
                    }
                }

                // 2. Silently sync tx history + PnL from SQLite every 2s so CLI /
                //    background sniper transactions appear live in the GUI.
                if self.tick_counter.is_multiple_of(2) {
                    let eng = engine.clone();
                    tasks.push(Task::perform(
                        async move {
                            let txs = eng.storage().list_txs(50).await.ok()?;
                            let pnl = eng.portfolio_pnl().await.ok()?;
                            Some((txs, pnl))
                        },
                        Message::LiveTxSyncLoaded,
                    ));
                }

                // 3. Refresh gas oracle every 20s.
                if self.tick_counter.is_multiple_of(20) {
                    tasks.push(Task::done(Message::RefreshGas));
                }

                Task::batch(tasks)
            }
            Message::ClearLogs => {
                self.logs.clear();
                self.push_log("Console log cleared");
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let status_bar = self.view_status_bar();
        let shell: Element<'_, Message> = if self.show_guide {
            let top = self.view_simple_topbar(true);
            column![
                top,
                container(scrollable(self.view_guide()).style(scrollable_style))
                    .padding(24)
                    .width(Length::Fill)
                    .height(Length::Fill),
                status_bar,
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else if self.simple_mode {
            let top = self.view_simple_topbar(false);
            column![
                top,
                container(scrollable(self.view_simple()).style(scrollable_style))
                    .padding(24)
                    .width(Length::Fill)
                    .height(Length::Fill),
                status_bar,
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            let sidebar = self.view_sidebar();
            let top_bar = self.view_top_bar();
            let body = match self.active_tab {
                NavTab::Dashboard => self.view_dashboard(),
                NavTab::Analyzer => self.view_analyzer(),
                NavTab::Tasks => self.view_tasks(),
                NavTab::MultiChain => self.view_multichain(),
                NavTab::PostMint => self.view_post_mint(),
                NavTab::Vault => self.view_vault(),
                NavTab::Settings => self.view_settings(),
                NavTab::Console => self.view_console(),
            };

            let main_pane = column![
                top_bar,
                container(scrollable(body).style(scrollable_style))
                    .padding(24)
                    .width(Length::Fill)
                    .height(Length::Fill),
                status_bar,
            ]
            .width(Length::Fill)
            .height(Length::Fill);

            row![sidebar, main_pane]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };

        self.toaster
            .view(shell, Message::DismissToast, Message::HoverToast)
    }

    fn view_status_bar(&self) -> Element<'_, Message> {
        let dot_color = if self.busy_ops > 0 {
            SEMANTIC_AMBER
        } else if self.status_banner.to_ascii_lowercase().contains("error")
            || self.status_banner.to_ascii_lowercase().contains("gagal")
        {
            SEMANTIC_RED
        } else {
            ACCENT_MINT_BRIGHT
        };

        let short_status = truncate_chars(&self.status_banner, 110);
        let status_label = tooltip(
            container(
                text(short_status)
                    .size(11)
                    .color(TEXT_SECONDARY)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .clip(true)
            .width(Length::Fill),
            container(text(&self.status_banner).size(11).color(TEXT_PRIMARY))
                .padding([6, 10])
                .max_width(520.0)
                .style(tooltip_style),
            tooltip::Position::Top,
        );

        let vault_dot = if self.vault_unlocked {
            ACCENT_MINT_BRIGHT
        } else {
            SEMANTIC_AMBER
        };
        let mode_dot = if self.settings.safety.allow_live_execution {
            SEMANTIC_RED
        } else {
            SEMANTIC_BLUE
        };

        let indicator: Element<'_, Message> = if self.busy_ops > 0 {
            Spinner::new()
                .width(Length::Fixed(12.0))
                .height(Length::Fixed(12.0))
                .into()
        } else {
            container(Space::new())
                .width(Length::Fixed(7.0))
                .height(Length::Fixed(7.0))
                .style(dot_style(dot_color))
                .into()
        };

        let bar = row![
            indicator,
            status_label,
            row![
                container(Space::new())
                    .width(Length::Fixed(6.0))
                    .height(Length::Fixed(6.0))
                    .style(dot_style(vault_dot)),
                text(if self.vault_unlocked {
                    "Vault unlocked"
                } else {
                    "Vault locked"
                })
                .size(11)
                .color(TEXT_MUTED)
                .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text("·").size(11).color(TEXT_MUTED),
            row![
                container(Space::new())
                    .width(Length::Fixed(6.0))
                    .height(Length::Fixed(6.0))
                    .style(dot_style(mode_dot)),
                text(if self.settings.safety.allow_live_execution {
                    "Live guarded"
                } else {
                    "Dry-run safe"
                })
                .size(11)
                .color(TEXT_MUTED)
                .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        container(bar)
            .padding([6, 18])
            .width(Length::Fill)
            .style(status_bar_style)
            .into()
    }

    fn view_mode_controls(&self) -> Element<'_, Message> {
        let simple_btn = button(
            text("Simple")
                .size(12)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding([4, 10])
        .style(segment_button_style(self.simple_mode && !self.show_guide))
        .on_press(Message::ToggleSimpleMode(true));

        let pro_btn = button(
            text("Pro")
                .size(12)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding([4, 10])
        .style(segment_button_style(!self.simple_mode && !self.show_guide))
        .on_press(Message::ToggleSimpleMode(false));

        let guide_btn = button(
            row![
                lucide::file_check().size(13).color(if self.show_guide {
                    ACCENT_MINT_BRIGHT
                } else {
                    TEXT_SECONDARY
                }),
                text("Guide")
                    .size(12)
                    .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .style(nav_button_style(self.show_guide))
        .on_press(Message::ToggleGuide(!self.show_guide));

        let update_label = match &self.update_status {
            Some(u) if u.update_available => {
                format!("Update {}", u.latest_version.as_deref().unwrap_or("new"))
            }
            _ if self.checking_update => "Checking...".to_string(),
            _ => format!("v{}", env!("CARGO_PKG_VERSION")),
        };
        let update_color = match &self.update_status {
            Some(u) if u.update_available => SEMANTIC_AMBER,
            _ => TEXT_SECONDARY,
        };
        let update_btn = tooltip(
            button(
                row![
                    lucide::refresh_cw().size(12).color(update_color),
                    text(update_label)
                        .size(12)
                        .color(update_color)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(ghost_button_style)
            .on_press(Message::CheckGithubUpdate),
            container(
                text("Check latest release on GitHub")
                    .size(11)
                    .color(TEXT_PRIMARY),
            )
            .padding([5, 9])
            .style(tooltip_style),
            tooltip::Position::Bottom,
        );

        row![
            container(row![simple_btn, pro_btn].spacing(2))
                .padding(3)
                .style(segmented_shell_style),
            guide_btn,
            update_btn,
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_simple_topbar(&self, is_guide: bool) -> Element<'_, Message> {
        let brand = row![
            brand_mark(30.0),
            column![
                text("MasterMint")
                    .size(16)
                    .color(TEXT_PRIMARY)
                    .wrapping(iced::widget::text::Wrapping::None),
                text(if is_guide {
                    "Beginner guide & glossary"
                } else {
                    "Simple mode · 4 steps"
                })
                .size(11)
                .color(TEXT_MUTED)
                .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let chain_picker = pick_list(
            self.filtered_chain_options(),
            Some(self.selected_chain_slug.clone()),
            Message::SelectChain,
        )
        .width(Length::Fixed(148.0))
        .padding([5, 10])
        .text_size(12)
        .style(pick_list_style)
        .menu_style(pick_menu_style);

        let mut bar = row![brand, Space::new().width(Length::Fill)]
            .spacing(10)
            .align_y(Alignment::Center);

        if !is_guide {
            bar = bar.push(self.view_network_switcher()).push(chain_picker);
        }

        bar = bar.push(self.view_mode_controls());

        container(bar)
            .padding([10, 20])
            .width(Length::Fill)
            .clip(true)
            .style(topbar_style)
            .into()
    }

    fn view_simple(&self) -> Element<'_, Message> {
        let chain = self.current_chain();
        let chain_name = chain
            .map(|c| c.name.as_str())
            .unwrap_or(self.selected_chain_slug.as_str());
        let symbol = chain.map(|c| c.native_symbol.as_str()).unwrap_or("ETH");
        let is_testnet = chain.map(|c| c.is_testnet).unwrap_or(false);
        let net_badge_color = if is_testnet {
            SEMANTIC_AMBER
        } else {
            ACCENT_MINT_BRIGHT
        };

        let first_wallet = if self.simple_selected_wallet == "ALL" {
            self.wallets.first()
        } else if !self.simple_selected_wallet.trim().is_empty() {
            self.wallets
                .iter()
                .find(|w| w.address.eq_ignore_ascii_case(&self.simple_selected_wallet))
                .or_else(|| self.wallets.first())
        } else {
            self.wallets.first()
        };
        let first_balance = first_wallet.and_then(|w| {
            self.balances
                .iter()
                .find(|b| b.address.eq_ignore_ascii_case(&w.address))
        });

        let gas_str = self
            .gas_quote
            .as_ref()
            .map(|q| format!("{:.2} gwei", q.max_fee_gwei))
            .unwrap_or_else(|| "not checked".to_string());

        let header_strip = container(
            row![
                column![
                    row![
                        text("Guided NFT Mint").size(20).color(TEXT_PRIMARY),
                        container(
                            text(if is_testnet {
                                "SAFE TESTNET"
                            } else {
                                "MAINNET"
                            })
                            .size(10)
                            .color(net_badge_color)
                        )
                        .padding([3, 8])
                        .style(status_pill_style(net_badge_color)),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    text(format!(
                        "Network: {chain_name} ({symbol}) · Gas: {gas_str} · {}",
                        self.simple_status_msg
                    ))
                    .size(12)
                    .color(TEXT_SECONDARY),
                ]
                .spacing(4),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::sliders_horizontal().size(13).color(TEXT_PRIMARY),
                        text("Settings").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .style(secondary_button_style)
                .on_press(Message::ToggleSimpleMode(false)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(18)
        .width(Length::Fill)
        .style(elevated_card_style);

        // STEP 1: Wallet
        let step1_body: Element<'_, Message> = if !self.vault_unlocked {
            column![
                text("Enter your vault password to unlock your wallet (or create a new encrypted vault).")
                    .size(13)
                    .color(TEXT_SECONDARY),
                row![
                    text_input("Vault password...", &self.vault_password)
                        .secure(true)
                        .style(input_style)
                        .padding(10)
                        .on_input(Message::VaultPasswordChanged)
                        .width(Length::Fill),
                    button(
                        row![
                            lucide::lock_open()
                                .size(14)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Unlock Vault").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 16])
                    .style(primary_button_style)
                    .on_press(Message::UnlockVault),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                self.view_remember_password_row(),
            ]
            .spacing(10)
            .into()
        } else if let Some(w) = first_wallet {
            let bal_text = first_balance
                .map(|b| format!("{} {symbol}", b.balance_eth))
                .unwrap_or_else(|| "Click 'Check Balance'".to_string());
            let low_balance = first_balance
                .map(|b| b.balance_eth.trim().parse::<f64>().unwrap_or(0.0) <= 0.0)
                .unwrap_or(false);
            let all_label = format!("All Vault Wallets ({})", self.wallets.len());
            let mut wallet_choices = vec![all_label.clone()];
            for ww in &self.wallets {
                wallet_choices.push(format!("{} ({})", ww.label, short_addr(&ww.address)));
            }
            let selected_label = if self.simple_selected_wallet == "ALL" {
                all_label
            } else {
                format!("{} ({})", w.label, short_addr(&w.address))
            };

            let mut col = column![
                row![
                    lucide::wallet().size(14).color(ACCENT_MINT_BRIGHT),
                    text("Mint Wallet:").size(13).color(TEXT_SECONDARY),
                    pick_list(
                        wallet_choices,
                        Some(selected_label),
                        Message::SimpleWalletSelected,
                    )
                    .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    column![
                        text(if self.simple_selected_wallet == "ALL" {
                            format!(
                                "Active: All {} Wallets (preview: {})",
                                self.wallets.len(),
                                w.label
                            )
                        } else {
                            format!("Active Wallet: {}", w.label)
                        })
                        .size(14)
                        .color(TEXT_PRIMARY),
                        text(&w.address).size(12).color(TEXT_MUTED),
                    ]
                    .spacing(2),
                    Space::new().width(Length::Fill),
                    container(text(bal_text).size(13).color(if low_balance {
                        SEMANTIC_AMBER
                    } else {
                        ACCENT_MINT_BRIGHT
                    }))
                    .padding([5, 10])
                    .style(status_pill_style(if low_balance {
                        SEMANTIC_AMBER
                    } else {
                        ACCENT_MINT
                    })),
                    button(
                        row![
                            lucide::refresh_cw().size(13).color(TEXT_PRIMARY),
                            text("Check Balance").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([7, 12])
                    .style(secondary_button_style)
                    .on_press(Message::RefreshBalances),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(8);

            if low_balance {
                let faucet_url = testnet_faucet_url(self.current_chain_id());
                let mut warn_row = row![
                    lucide::triangle_alert().size(14).color(SEMANTIC_AMBER),
                    text(if faucet_url.is_some() {
                        format!("Balance is 0 {symbol}. Grab free testnet funds to test safely.")
                    } else {
                        format!("Balance is 0 {symbol}. Fund this wallet first or switch to Testnet for free testing.")
                    })
                    .size(12)
                    .color(SEMANTIC_AMBER),
                    Space::new().width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if let Some(url) = faucet_url {
                    warn_row = warn_row.push(
                        button(
                            row![
                                lucide::external_link().size(12).color(TEXT_PRIMARY),
                                text("Get Free Faucet").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 10])
                        .style(secondary_button_style)
                        .on_press(Message::OpenUrl(url.to_string())),
                    );
                }

                col = col.push(
                    container(warn_row)
                        .padding(10)
                        .width(Length::Fill)
                        .style(alert_card_style(SEMANTIC_AMBER)),
                );
            }
            col.into()
        } else {
            column![
                text("Vault is unlocked, but no wallets exist yet. Click below to generate your first wallet.")
                    .size(13)
                    .color(TEXT_SECONDARY),
                button(
                    row![
                        lucide::sparkles()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Create New Wallet").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([10, 16])
                .style(primary_button_style)
                .on_press(Message::DeriveHdWallets),
            ]
            .spacing(10)
            .into()
        };

        let mut step1_card = column![
            step_header(
                "1",
                "Prepare Wallet",
                if self.vault_unlocked && !self.wallets.is_empty() {
                    ("READY", ACCENT_MINT_BRIGHT)
                } else {
                    ("ACTION NEEDED", SEMANTIC_AMBER)
                },
            ),
            step1_body,
        ]
        .spacing(12);

        if let Some(mnemonic) = &self.last_generated_mnemonic {
            step1_card =
                step1_card.push(
                    container(
                        column![
                        text("IMPORTANT — Write down these 12 recovery words offline (shown once):")
                            .size(12)
                            .color(SEMANTIC_AMBER),
                        text(mnemonic).size(13).color(TEXT_PRIMARY),
                        button("I Have Backed Up — Hide")
                            .padding([6, 12])
                            .style(secondary_button_style)
                            .on_press(Message::ClearMnemonic),
                    ]
                        .spacing(6),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(alert_card_style(SEMANTIC_AMBER)),
                );
        }

        // STEP 2: Paste Link / Contract
        let mut step2_col = column![
            step_header(
                "2",
                "Paste NFT Link or Contract",
                if self.last_detection.is_some() {
                    ("DETECTED", ACCENT_MINT_BRIGHT)
                } else {
                    ("WAITING FOR LINK", TEXT_MUTED)
                },
            ),
            text("Paste an OpenSea, Zora, Manifold, Highlight, or Magic Eden URL, or a 0x contract address")
                .size(13)
                .color(TEXT_SECONDARY),
            row![
                text_input(
                    "https://opensea.io/collection/... or 0x...",
                    &self.simple_nft_input
                )
                .style(input_style)
                .padding(10)
                .on_input(Message::SimpleNftInputChanged)
                .width(Length::Fill),
                button(
                    row![
                        lucide::search()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Auto Detect").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([10, 18])
                .style(primary_button_style)
                .on_press(Message::SimpleAnalyze),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(report) = &self.last_detection {
            let platform = report
                .mint_target
                .as_ref()
                .map(|t| t.platform.as_str())
                .unwrap_or("Direct Contract");
            let contract = report
                .selected_contract
                .as_deref()
                .or_else(|| report.mint_target.as_ref().map(|t| t.contract.as_str()))
                .unwrap_or("Not found");
            let price_label = format_price_label(
                report
                    .mint_target
                    .as_ref()
                    .and_then(|t| t.value_wei.as_deref())
                    .or(report.price_wei.as_deref()),
                symbol,
            );
            let (sale_label, sale_color) = match report.sale_state.as_ref().and_then(|s| s.active) {
                Some(true) => ("LIVE / MINTABLE", ACCENT_MINT_BRIGHT),
                Some(false) => ("NOT OPEN / CLOSED", SEMANTIC_AMBER),
                None => ("VERIFY VIA SIMULATION", SEMANTIC_BLUE),
            };
            let (sec_label, sec_color) = match &report.security {
                Some(s) => security_label_and_color(&s.verdict, s.risk_score),
                None => ("UNSCORED", TEXT_MUTED),
            };
            let max_limit = report
                .max_per_tx
                .or_else(|| report.sale_state.as_ref().and_then(|s| s.max_per_wallet))
                .map(|n| format!("{n} NFT"))
                .unwrap_or_else(|| "Unlimited / unspecified".to_string());

            let mut summary_col = column![
                row![
                    container(text(platform).size(11).color(SEMANTIC_BLUE))
                        .padding([3, 8])
                        .style(status_pill_style(SEMANTIC_BLUE)),
                    container(text(sale_label).size(11).color(sale_color))
                        .padding([3, 8])
                        .style(status_pill_style(sale_color)),
                    container(text(sec_label).size(11).color(sec_color))
                        .padding([3, 8])
                        .style(status_pill_style(sec_color)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(format!("Contract: {contract}"))
                    .size(12)
                    .color(TEXT_SECONDARY),
                row![
                    text(format!("Price: {price_label}"))
                        .size(13)
                        .color(TEXT_PRIMARY),
                    text("·").size(13).color(TEXT_MUTED),
                    text(format!("Limit: {max_limit}"))
                        .size(13)
                        .color(TEXT_SECONDARY),
                ]
                .spacing(10),
            ]
            .spacing(8);

            if !report.stages.is_empty() {
                let stage_names: Vec<String> = report
                    .stages
                    .iter()
                    .take(3)
                    .map(|st| format!("{} ({})", st.name, st.status))
                    .collect();
                summary_col = summary_col.push(
                    text(format!("Mint stages: {}", stage_names.join(" · ")))
                        .size(12)
                        .color(TEXT_MUTED),
                );
            }

            if let Some(first_warn) = report.warnings.first() {
                summary_col = summary_col.push(
                    text(format!("Note: {first_warn}"))
                        .size(12)
                        .color(SEMANTIC_AMBER),
                );
            }

            step2_col = step2_col.push(
                container(summary_col)
                    .padding(14)
                    .width(Length::Fill)
                    .style(elevated_card_style),
            );
        }

        // STEP 3: Quantity & Dry-Run
        let sim_badge = match self.simple_dry_run_ok {
            Some(true) => ("SIMULATION PASSED", ACCENT_MINT_BRIGHT),
            Some(false) => ("SIMULATION FAILED", SEMANTIC_RED),
            None => ("RECOMMENDED FIRST", SEMANTIC_BLUE),
        };
        let mut step3_col = column![
            step_header("3", "Choose Quantity & Dry-Run (Free)", sim_badge),
            text("Dry-Run simulates the transaction to confirm it will succeed WITHOUT spending gas or funds.")
                .size(13)
                .color(TEXT_SECONDARY),
            row![
                text("Quantity").size(13).color(TEXT_PRIMARY),
                button("-")
                    .padding([7, 12])
                    .style(secondary_button_style)
                    .on_press(Message::SimpleStepQuantity(-1)),
                text_input("1", &self.simple_quantity)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SimpleQuantityChanged)
                    .width(Length::Fixed(72.0)),
                button("+")
                    .padding([7, 12])
                    .style(secondary_button_style)
                    .on_press(Message::SimpleStepQuantity(1)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::flask_conical().size(14).color(TEXT_PRIMARY),
                        text("Run Simulation (Free)").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([10, 16])
                .style(secondary_button_style)
                .on_press(Message::SimpleRunMint { live: false }),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(ok) = self.simple_dry_run_ok {
            let color = if ok { ACCENT_MINT_BRIGHT } else { SEMANTIC_RED };
            step3_col = step3_col.push(
                container(
                    row![
                        if ok {
                            lucide::shield_check().size(15).color(color)
                        } else {
                            lucide::shield_alert().size(15).color(color)
                        },
                        text(&self.simple_status_msg).size(13).color(color),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .width(Length::Fill)
                .style(alert_card_style(color)),
            );
        }

        // STEP 4: Live Mint
        let live_enabled = self.settings.safety.allow_live_execution;
        let mut step4_col = column![
            step_header(
                "4",
                "Mint NFT",
                if live_enabled {
                    ("LIVE MODE ON", SEMANTIC_RED)
                } else {
                    ("DRY-RUN SAFE", SEMANTIC_BLUE)
                },
            ),
            text(if live_enabled {
                "Live mode is enabled. Make sure Step 3 (Dry-Run Simulation) succeeded before clicking Mint Now."
            } else {
                "Live mode is currently OFF for safety. Enable 'Allow LIVE' in Pro Mode → RPC & Safety when ready."
            })
            .size(13)
            .color(TEXT_SECONDARY),
            row![
                button(
                    row![
                        lucide::zap()
                            .size(14)
                            .color(if live_enabled {
                                Color::from_rgb(0.02, 0.08, 0.06)
                            } else {
                                TEXT_MUTED
                            }),
                        text("Mint Now (Live)").size(14),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([11, 22])
                .style(if live_enabled {
                    primary_button_style
                } else {
                    secondary_button_style
                })
                .on_press(Message::SimpleRunMint { live: true }),
                button(
                    row![
                        lucide::sliders_horizontal().size(13).color(TEXT_PRIMARY),
                        text("Open Pro Mode").size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([11, 16])
                .style(secondary_button_style)
                .on_press(Message::ToggleSimpleMode(false)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        // Optional universal clock-time auto-mint card in Simple Mode Step 4
        let active_simple_timer = self
            .active_snipes
            .iter()
            .next()
            .map(|(id, (fire_ms, is_live))| (*id, *fire_ms, *is_live));
        let now_ms = Utc::now().timestamp_millis();
        let parsed_preview = parse_schedule_time_local_ms(&self.simple_timer_input).ok();
        let countdown_badge: (String, Color) =
            if let Some((_, fire_ms, is_live)) = active_simple_timer {
                let rem = fire_ms - now_ms;
                let label = if is_live { "ARMED LIVE" } else { "ARMED DRY" };
                (
                    format!("{label} · {}", format_countdown_ms(rem)),
                    if is_live {
                        SEMANTIC_RED
                    } else {
                        ACCENT_MINT_BRIGHT
                    },
                )
            } else if let Some(ms) = parsed_preview {
                let rem = ms - now_ms;
                if rem > 0 {
                    (
                        format!("Starts in {}", format_countdown_ms(rem)),
                        SEMANTIC_AMBER,
                    )
                } else {
                    ("Time passed — fires now".to_string(), TEXT_MUTED)
                }
            } else {
                (local_tz_label(), TEXT_MUTED)
            };

        let mut timer_box = column![
            row![
                lucide::timer().size(15).color(ACCENT_MINT_BRIGHT),
                text("Schedule by Clock Time (All Platforms)")
                    .size(13)
                    .color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                container(text(countdown_badge.0).size(11).color(countdown_badge.1))
                    .padding([3, 8])
                    .style(status_pill_style(countdown_badge.1)),
                toggler(self.simple_timer_enabled)
                    .label("Use Timer")
                    .style(mint_toggler_style(false))
                    .on_toggle(Message::SimpleTimerToggled),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.simple_timer_enabled || active_simple_timer.is_some() {
            timer_box = timer_box.push(
                text(format!(
                    "Local timezone: {} — pre-signs 3s early and auto-fires on the exact second for OpenSea, Zora, Manifold, Thirdweb, Highlight, or any contract.",
                    local_tz_label()
                ))
                .size(12)
                .color(TEXT_MUTED),
            );
            timer_box = timer_box.push(
                row![
                    text_input(
                        "2026-12-23 02:30:00 or 02:30:00 or +1m",
                        &self.simple_timer_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SimpleTimerInputChanged)
                    .width(Length::Fill),
                    button(text("Stage Time").size(12))
                        .padding([7, 10])
                        .style(secondary_button_style)
                        .on_press(Message::SimpleUseStageTime),
                    button(text("+1m").size(12))
                        .padding([7, 10])
                        .style(secondary_button_style)
                        .on_press(Message::SimpleTimerInputChanged(format_local_datetime(
                            ((now_ms + 60_000).max(0) / 1_000) as u64
                        ))),
                    button(text("+5m").size(12))
                        .padding([7, 10])
                        .style(secondary_button_style)
                        .on_press(Message::SimpleTimerInputChanged(format_local_datetime(
                            ((now_ms + 300_000).max(0) / 1_000) as u64
                        ))),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            let mut action_row = row![
                button(
                    row![
                        lucide::shield_check().size(13).color(TEXT_PRIMARY),
                        text("Schedule Dry-Run").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(secondary_button_style)
                .on_press(Message::SimpleScheduleMint { live: false }),
                button(
                    row![
                        lucide::timer().size(13).color(if live_enabled {
                            Color::from_rgb(0.02, 0.08, 0.06)
                        } else {
                            TEXT_MUTED
                        }),
                        text("Schedule Live Mint").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(if live_enabled {
                    primary_button_style
                } else {
                    secondary_button_style
                })
                .on_press(Message::SimpleScheduleMint { live: true }),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some((active_id, _, _)) = active_simple_timer {
                action_row = action_row.push(
                    button(
                        row![
                            lucide::pause().size(13).color(SEMANTIC_RED),
                            text("Cancel Timer").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 14])
                    .style(danger_button_style)
                    .on_press(Message::CancelScheduledTask(active_id)),
                );
            }
            timer_box = timer_box.push(action_row);
        }

        step4_col = step4_col.push(
            container(timer_box)
                .padding(14)
                .width(Length::Fill)
                .style(elevated_card_style),
        );

        if let Some(summary) = &self.simple_last_tx_summary {
            let mut result_row = row![
                text(summary).size(13).color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            if let Some(report) = &self.last_mint_report
                && let Some(hash) = report.outcomes.iter().find_map(|o| o.tx_hash.clone())
            {
                result_row = result_row.push(
                    button(
                        row![
                            lucide::external_link().size(12).color(TEXT_PRIMARY),
                            text("Open in Explorer").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(secondary_button_style)
                    .on_press(Message::OpenTxInExplorer(report.chain_id, hash)),
                );
            }

            step4_col = step4_col.push(
                container(result_row)
                    .padding(12)
                    .width(Length::Fill)
                    .style(elevated_card_style),
            );
        }

        let content = column![
            header_strip,
            container(step1_card)
                .padding(20)
                .width(Length::Fill)
                .style(card_style),
            container(step2_col)
                .padding(20)
                .width(Length::Fill)
                .style(card_style),
            container(step3_col)
                .padding(20)
                .width(Length::Fill)
                .style(card_style),
            container(step4_col)
                .padding(20)
                .width(Length::Fill)
                .style(card_style),
        ]
        .spacing(16)
        .max_width(920.0);

        container(content)
            .width(Length::Fill)
            .center_x(Length::Fill)
            .into()
    }

    fn view_guide(&self) -> Element<'_, Message> {
        let header = row![
            column![
                text("MasterMint Guide & Tutorial")
                    .size(22)
                    .color(TEXT_PRIMARY),
                text("Beginner-friendly walkthrough covering safe minting, free testnets, Pro Mode, CLI/MCP, and glossary.")
                    .size(13)
                    .color(TEXT_SECONDARY),
            ]
            .spacing(4),
            Space::new().width(Length::Fill),
            button(
                row![
                    lucide::arrow_right().size(14).color(Color::from_rgb(0.02, 0.08, 0.06)),
                    text("Back to App").size(13),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([9, 16])
            .style(primary_button_style)
            .on_press(Message::ToggleGuide(false)),
        ]
        .align_y(Alignment::Center);

        let quickstart = guide_section(
            "1. Quick Start — 4 Steps (Simple Mode)",
            &[
                "Unlock or create a new wallet in Step 1. Write down the 12-word recovery phrase offline and never share it with anyone.",
                "Paste an OpenSea, Zora, Manifold, Highlight, or Magic Eden link (or 0x contract address) in Step 2 and click Auto Detect.",
                "Check that the security badge reads SAFE and verify the mint price. Set quantity in Step 3 and click Run Simulation (Free) to test without paying gas.",
                "Once the simulation passes, enable Live Mode in Pro Mode → RPC & Safety and click Mint Now (Live) in Step 4.",
            ],
        );

        let testnet = container(
            column![
                text("2. Practice for Free on Testnets")
                    .size(16)
                    .color(TEXT_PRIMARY),
                text("Before using real funds on Mainnet, test on Base Sepolia or Ethereum Sepolia. Testnet ETH is free and has no monetary value.")
                    .size(13)
                    .color(TEXT_SECONDARY),
                row![
                    button(
                        row![
                            lucide::external_link().size(12).color(TEXT_PRIMARY),
                            text("Base Sepolia Faucet (Alchemy)").size(12),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([7, 12])
                    .style(secondary_button_style)
                    .on_press(Message::OpenExternalUrl(
                        "https://www.alchemy.com/faucets/base-sepolia".to_string()
                    )),
                    button(
                        row![
                            lucide::external_link().size(12).color(TEXT_PRIMARY),
                            text("Ethereum Sepolia Faucet (Google)").size(12),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([7, 12])
                    .style(secondary_button_style)
                    .on_press(Message::OpenExternalUrl(
                        "https://cloud.google.com/application/web3/faucet/ethereum/sepolia".to_string()
                    )),
                ]
                .spacing(10),
            ]
            .spacing(10),
        )
        .padding(18)
        .width(Length::Fill)
        .style(card_style);

        let safety = guide_section(
            "3. Security Badges & Dry-Run vs Live",
            &[
                "SAFE (Score 0–24): No suspicious patterns detected. Always verify you are using the official drop link.",
                "CAUTION (Score 25–49): Worth reviewing manually (for example, proxy contract or unverified ABI).",
                "HIGH RISK / CRITICAL (Score 50+): Risky patterns such as tx.origin checks, transfer locks, or selfdestruct opcodes — avoid minting.",
                "Dry-Run: Local/RPC eth_call simulation. 100% free and never broadcasts a transaction.",
                "Live: Broadcasts a real signed transaction using gas and mint payment.",
            ],
        );

        let pro_mode = guide_section(
            "4. When to Switch to Pro Mode",
            &[
                "Multi-Wallet: Mint across multiple wallets at once or disperse/sweep balances.",
                "Sniper & Backrun: Trigger on block numbers, timestamps, or deployer mempool transactions (Artemis).",
                "Solana & BTC: Mint Candy Machine v3 drops (Jito) or Bitcoin Ordinals / BRC-20 / Runes.",
                "Post-Mint & Flip: Auto-list on OpenSea (Seaport 1.6), check floor/rarity, or consolidate NFTs to one wallet.",
                "Telegram Remote Bot: Monitor and control MasterMint remotely from Telegram.",
            ],
        );

        let cli = guide_section(
            "5. CLI & AI Agent (MCP) Quick Reference",
            &[
                "The CLI binary is mastermint.exe (kept lightweight and separate from mastermint-app.exe for automation).",
                "Example gas check: mastermint.exe --json gas quote --chain base-sepolia",
                "CallArg JSON format note: use \"type\":\"uint\" (not \"uint256\"), e.g. [{\"type\":\"uint\",\"value\":\"1\"}].",
                "To connect an AI agent via MCP: run mastermint.exe mcp serve (30 tools exposed over stdio JSON-RPC).",
            ],
        );

        let glossary = guide_section(
            "6. Beginner Glossary",
            &[
                "Gas & Gwei: Network fees required to process a transaction. Higher gwei generally means faster confirmation.",
                "SeaDrop: OpenSea's official smart contract used by most NFT drops.",
                "Allowlist / Merkle Proof: A list of approved wallets allowed to mint before the public stage.",
                "Flashbots / Private RPC: Private transaction routing that protects against front-running and sandwich attacks.",
                "Revert: A transaction rejected by the smart contract (e.g. sold out, inactive stage, or insufficient balance). Dry-Run catches reverts for free.",
            ],
        );

        let content = column![
            header,
            guide_image(GUIDE_4STEPS_PNG),
            quickstart,
            guide_image(GUIDE_TESTNET_PNG),
            testnet,
            guide_image(GUIDE_SAFETY_PNG),
            safety,
            guide_image(GUIDE_MODES_PNG),
            pro_mode,
            cli,
            glossary,
        ]
        .spacing(16)
        .max_width(980.0);

        container(content)
            .width(Length::Fill)
            .center_x(Length::Fill)
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let brand = row![
            brand_mark(32.0),
            column![
                text("MasterMint")
                    .size(17)
                    .color(TEXT_PRIMARY)
                    .wrapping(iced::widget::text::Wrapping::None),
                text("Multi-Chain Mint Suite")
                    .size(11)
                    .color(TEXT_MUTED)
                    .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut nav = column![brand, Space::new().height(16)].spacing(4);

        for (idx, tab) in NavTab::ALL.iter().copied().enumerate() {
            let is_active = self.active_tab == tab;
            let icon_color = if is_active {
                ACCENT_MINT_BRIGHT
            } else {
                TEXT_SECONDARY
            };
            let icon = match tab {
                NavTab::Dashboard => lucide::layout_dashboard().size(16).color(icon_color),
                NavTab::Analyzer => lucide::search().size(16).color(icon_color),
                NavTab::Tasks => lucide::crosshair().size(16).color(icon_color),
                NavTab::MultiChain => lucide::globe().size(16).color(icon_color),
                NavTab::PostMint => lucide::award().size(16).color(icon_color),
                NavTab::Vault => lucide::wallet().size(16).color(icon_color),
                NavTab::Settings => lucide::sliders_horizontal().size(16).color(icon_color),
                NavTab::Console => lucide::terminal().size(16).color(icon_color),
            };
            let shortcut = container(text(format!("^{}", idx + 1)).size(10).color(TEXT_MUTED))
                .padding([2, 5])
                .style(keycap_style);

            let btn = button(
                row![
                    icon,
                    text(tab.label()).size(14),
                    Space::new().width(Length::Fill),
                    shortcut,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([9, 12])
            .style(nav_button_style(is_active))
            .on_press(Message::SelectTab(tab));

            nav = nav.push(btn);
        }

        let vault_color = if self.vault_unlocked {
            ACCENT_MINT_BRIGHT
        } else {
            SEMANTIC_AMBER
        };
        let mode_color = if self.settings.safety.allow_live_execution {
            SEMANTIC_RED
        } else {
            SEMANTIC_BLUE
        };

        let status_card = container(
            column![
                row![
                    if self.vault_unlocked {
                        lucide::lock_open().size(13).color(vault_color)
                    } else {
                        lucide::lock().size(13).color(vault_color)
                    },
                    text(if self.vault_unlocked {
                        "Vault Unlocked"
                    } else {
                        "Vault Locked"
                    })
                    .size(12)
                    .color(vault_color),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    if self.settings.safety.allow_live_execution {
                        lucide::shield_alert().size(13).color(mode_color)
                    } else {
                        lucide::shield_check().size(13).color(mode_color)
                    },
                    text(if self.settings.safety.allow_live_execution {
                        "Live Guarded"
                    } else {
                        "Dry-Run Safe"
                    })
                    .size(12)
                    .color(mode_color),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(elevated_card_style);

        nav = nav
            .push(Space::new().height(Length::Fill))
            .push(status_card);

        container(nav)
            .width(Length::Fixed(232.0))
            .height(Length::Fill)
            .padding(16)
            .style(sidebar_style)
            .into()
    }

    fn filtered_chain_options(&self) -> Vec<String> {
        let filtered: Vec<String> = self
            .chains
            .iter()
            .filter(|c| c.is_testnet == self.network_is_testnet)
            .map(|c| c.slug.clone())
            .collect();
        if filtered.is_empty() {
            self.chain_options.clone()
        } else {
            filtered
        }
    }

    fn view_network_switcher(&self) -> Element<'_, Message> {
        let mainnet_active = !self.network_is_testnet;
        let testnet_active = self.network_is_testnet;
        let mainnet_btn = button(
            text("Mainnet")
                .size(11)
                .color(if mainnet_active {
                    Color::from_rgb(0.02, 0.08, 0.06)
                } else {
                    TEXT_SECONDARY
                })
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding([4, 9])
        .style(segment_button_style(mainnet_active))
        .on_press(Message::SwitchNetworkMode(false));

        let testnet_btn = button(
            text("Testnet")
                .size(11)
                .color(if testnet_active {
                    Color::from_rgb(0.02, 0.08, 0.06)
                } else {
                    TEXT_SECONDARY
                })
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding([4, 9])
        .style(segment_button_style(testnet_active))
        .on_press(Message::SwitchNetworkMode(true));

        container(row![mainnet_btn, testnet_btn].spacing(2))
            .padding(3)
            .style(segmented_shell_style)
            .into()
    }

    fn view_remember_password_row(&self) -> Element<'_, Message> {
        let mut r = row![
            toggler(self.remember_vault_password)
                .label("Remember password (Windows Credential Manager)")
                .size(16)
                .text_size(12)
                .style(mint_toggler_style(false))
                .on_toggle(Message::RememberPasswordToggled),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        if self.has_saved_keyring_password {
            r = r.push(
                container(
                    text("Saved in OS Keyring")
                        .size(10)
                        .color(ACCENT_MINT_BRIGHT),
                )
                .padding([2, 7])
                .style(status_pill_style(ACCENT_MINT_BRIGHT)),
            );
            r = r.push(
                button(text("Forget Saved").size(11))
                    .padding([4, 9])
                    .style(secondary_button_style)
                    .on_press(Message::ForgetSavedPassword),
            );
        }

        r.into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let chain_picker = pick_list(
            self.filtered_chain_options(),
            Some(self.selected_chain_slug.clone()),
            Message::SelectChain,
        )
        .width(Length::Fixed(148.0))
        .padding([5, 10])
        .text_size(12)
        .style(pick_list_style)
        .menu_style(pick_menu_style);

        let gas_str = match &self.gas_quote {
            Some(q) => format!("{:.2} gwei", q.max_fee_gwei),
            None => "-- gwei".to_string(),
        };
        let gas_pill = tooltip(
            button(
                row![
                    lucide::flame().size(12).color(ACCENT_MINT_BRIGHT),
                    text(gas_str)
                        .size(12)
                        .color(TEXT_PRIMARY)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(secondary_button_style)
            .on_press(Message::RefreshGas),
            container(
                text("Click to refresh gas estimate")
                    .size(11)
                    .color(TEXT_PRIMARY),
            )
            .padding([5, 9])
            .style(tooltip_style),
            tooltip::Position::Bottom,
        );

        let refresh_btn = tooltip(
            button(lucide::refresh_cw().size(13).color(TEXT_SECONDARY))
                .padding([6, 8])
                .style(ghost_button_style)
                .on_press(Message::RefreshAll),
            container(text("Refresh all data").size(11).color(TEXT_PRIMARY))
                .padding([5, 9])
                .style(tooltip_style),
            tooltip::Position::Bottom,
        );

        let active_chain_badge = self.current_chain().map(|c| {
            let color = if c.is_testnet {
                SEMANTIC_AMBER
            } else {
                ACCENT_MINT_BRIGHT
            };
            tooltip(
                button(
                    row![
                        container(Space::new())
                            .width(Length::Fixed(6.0))
                            .height(Length::Fixed(6.0))
                            .style(dot_style(color)),
                        text(if c.is_testnet { "Testnet" } else { "Mainnet" })
                            .size(11)
                            .color(color)
                            .wrapping(iced::widget::text::Wrapping::None),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([3, 8])
                .style(ghost_button_style)
                .on_press(Message::SwitchNetworkMode(!c.is_testnet)),
                container(
                    text("Click to toggle Mainnet / Testnet")
                        .size(11)
                        .color(TEXT_PRIMARY),
                )
                .padding([5, 9])
                .style(tooltip_style),
                tooltip::Position::Bottom,
            )
        });

        let mut left = row![
            text(self.active_tab.label())
                .size(16)
                .color(TEXT_PRIMARY)
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        if let Some(badge) = active_chain_badge {
            left = left.push(badge);
        }

        let bar = row![
            left,
            Space::new().width(Length::Fill),
            gas_pill,
            self.view_network_switcher(),
            chain_picker,
            refresh_btn,
            self.view_mode_controls(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(bar)
            .padding([10, 20])
            .width(Length::Fill)
            .clip(true)
            .style(topbar_style)
            .into()
    }

    fn view_dashboard(&self) -> Element<'_, Message> {
        let armed_count = self
            .targets
            .iter()
            .filter(|t| t.status == TargetStatus::Armed)
            .count();
        let active_chain_rpcs = self
            .rpcs
            .iter()
            .filter(|r| r.chain_id == self.current_chain_id() && r.enabled)
            .count();
        let gas_str = self
            .gas_quote
            .as_ref()
            .map(|q| format!("{:.2} gwei", q.max_fee_gwei))
            .unwrap_or_else(|| "--".to_string());

        let cards = row![
            stat_card(
                "Mint Tasks",
                self.targets.len().to_string(),
                format!("{armed_count} armed"),
                ACCENT_MINT_BRIGHT,
            ),
            stat_card(
                "Vault Wallets",
                self.wallets.len().to_string(),
                if self.vault_unlocked {
                    "Unlocked".to_string()
                } else {
                    "Locked".to_string()
                },
                if self.vault_unlocked {
                    ACCENT_MINT_BRIGHT
                } else {
                    SEMANTIC_AMBER
                },
            ),
            stat_card(
                "Active RPCs",
                active_chain_rpcs.to_string(),
                format!("Chain {}", self.current_chain_id()),
                SEMANTIC_BLUE,
            ),
            stat_card(
                "EIP-1559 Max Fee",
                gas_str,
                self.selected_chain_slug.clone(),
                ACCENT_MINT_BRIGHT,
            ),
        ]
        .spacing(16);

        let gas_chart_card = container(
            column![
                row![
                    lucide::activity().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Live EIP-1559 Gas Telemetry")
                        .size(16)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    text(format!("{} samples", self.gas_history.len()))
                        .size(12)
                        .color(TEXT_MUTED),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                Canvas::new(GasHistoryChart {
                    samples: self.gas_history.clone(),
                })
                .width(Length::Fill)
                .height(Length::Fixed(210.0)),
            ]
            .spacing(12),
        )
        .padding(20)
        .width(Length::FillPortion(3))
        .style(card_style);

        let mut rpc_panel_col = column![
            row![
                lucide::server().size(16).color(SEMANTIC_BLUE),
                text("RPC Latency").size(16).color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                button(text("Bench").size(12))
                    .padding([4, 10])
                    .style(secondary_button_style)
                    .on_press(Message::BenchmarkRpcs),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if !self.rpc_health.is_empty() {
            for h in self.rpc_health.iter().take(4) {
                rpc_panel_col = rpc_panel_col.push(latency_bar(
                    h.label.clone(),
                    h.latency_ms,
                    h.healthy,
                    h.block_number,
                ));
            }
        } else {
            let chain_rpcs: Vec<_> = self
                .rpcs
                .iter()
                .filter(|r| r.chain_id == self.current_chain_id())
                .take(4)
                .collect();
            if chain_rpcs.is_empty() {
                rpc_panel_col = rpc_panel_col.push(
                    text("No custom RPCs configured yet — click Bench to probe active endpoints")
                        .size(13)
                        .color(TEXT_MUTED),
                );
            } else {
                for r in chain_rpcs {
                    rpc_panel_col = rpc_panel_col.push(latency_bar(
                        r.label.clone(),
                        r.last_latency_ms,
                        r.enabled,
                        None,
                    ));
                }
            }
        }

        let rpc_panel = container(rpc_panel_col)
            .padding(20)
            .width(Length::FillPortion(2))
            .style(card_style);

        let hero_row = row![gas_chart_card, rpc_panel].spacing(16);

        let mut recent_txs = column![
            row![
                lucide::receipt().size(16).color(TEXT_SECONDARY),
                text("Recent Mint Transactions")
                    .size(16)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.txs.is_empty() {
            recent_txs = recent_txs.push(
                text("No transactions submitted yet — analyze a drop or run a dry-run mint from Tasks & Sniper")
                    .size(13)
                    .color(TEXT_MUTED),
            );
        } else {
            for tx in self.txs.iter().take(6) {
                recent_txs = recent_txs.push(
                    container(
                        row![
                            text(&tx.tx_hash).size(12).color(TEXT_PRIMARY),
                            Space::new().width(Length::Fill),
                            container(
                                text(format!("{:?}", tx.status))
                                    .size(11)
                                    .color(ACCENT_MINT_BRIGHT)
                            )
                            .padding([2, 8])
                            .style(status_pill_style(ACCENT_MINT)),
                            text(format!("chain {}", tx.chain_id))
                                .size(12)
                                .color(TEXT_SECONDARY),
                            text(format!("tokens {:?}", tx.minted_token_ids))
                                .size(12)
                                .color(TEXT_MUTED),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(elevated_card_style),
                );
            }
        }

        let recent_card = container(recent_txs)
            .padding(20)
            .width(Length::Fill)
            .style(card_style);

        let pnl_card = {
            let (nfts, win_rate, mint_eth, gas_eth, total_eth, avg_eth, live_cnt, dry_cnt) =
                match &self.pnl {
                    Some(p) => (
                        p.total_nfts_minted,
                        p.win_rate_pct,
                        p.total_mint_spend_eth,
                        p.total_gas_spend_eth,
                        p.total_cost_eth,
                        p.avg_cost_per_nft_eth,
                        p.confirmed_txs + p.failed_txs,
                        p.dry_run_txs,
                    ),
                    None => (0, 0.0, 0.0, 0.0, 0.0, 0.0, 0, 0),
                };
            container(
                column![
                    row![
                        lucide::award().size(16).color(ACCENT_MINT_BRIGHT),
                        text("Portfolio & PnL Ledger").size(16).color(TEXT_PRIMARY),
                        Space::new().width(Length::Fill),
                        button(
                            row![
                                lucide::shield_alert()
                                    .size(13)
                                    .color(Color::from_rgb(0.98, 0.65, 0.65)),
                                text("EMERGENCY KILL SWITCH").size(12),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        )
                        .padding([7, 12])
                        .style(danger_button_style)
                        .on_press(Message::RunEmergencyKill),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    row![
                        stat_card(
                            "NFTs Minted",
                            nfts.to_string(),
                            format!("{live_cnt} live · {dry_cnt} dry-run"),
                            ACCENT_MINT_BRIGHT,
                        ),
                        stat_card(
                            "Win Rate",
                            format!("{win_rate:.1}%"),
                            "Confirmed / Finalized".to_string(),
                            SEMANTIC_BLUE,
                        ),
                        stat_card(
                            "Total Cost (ETH)",
                            format!("{total_eth:.4}"),
                            format!("Mint {mint_eth:.4} · Gas {gas_eth:.4}"),
                            SEMANTIC_AMBER,
                        ),
                        stat_card(
                            "Avg Cost / NFT",
                            format!("{avg_eth:.4} ETH"),
                            "Including Gas".to_string(),
                            ACCENT_MINT_BRIGHT,
                        ),
                    ]
                    .spacing(14),
                ]
                .spacing(12),
            )
            .padding(18)
            .width(Length::Fill)
            .style(card_style)
        };

        column![cards, pnl_card, hero_row, recent_card]
            .spacing(16)
            .into()
    }

    fn view_analyzer(&self) -> Element<'_, Message> {
        let search_card = container(
            column![
                row![
                    lucide::search().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Detect NFT Drop or Smart Contract")
                        .size(16)
                        .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input(
                        "OpenSea, Zora, Manifold, Highlight, Magic Eden, Thirdweb, Explorer URL, or 0x address",
                        &self.analyze_input
                    )
                    .style(input_style)
                    .padding(10)
                    .on_input(Message::AnalyzeInputChanged)
                    .width(Length::Fill),
                    button(
                        row![
                            lucide::radar()
                                .size(15)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Analyze").size(14),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 18])
                    .style(primary_button_style)
                    .on_press(Message::RunAnalyze),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                text("Supports direct on-chain SeaDrop v1 probing, EIP-1167/1967 proxy resolution, OpenSea API v2, Reservoir, Sourcify, Etherscan v2, and Blockscout")
                    .size(12)
                    .color(TEXT_MUTED),
            ]
            .spacing(10),
        )
        .padding(20)
        .style(card_style);

        let mut radar_col = column![
            row![
                lucide::flame().size(16).color(SEMANTIC_AMBER),
                text("Trending & Stealth Mint Radar (On-Chain Live Block Scanner)")
                    .size(16)
                    .color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                text("Blocks:").size(12).color(TEXT_SECONDARY),
                text_input("5", &self.radar_blocks_input)
                    .style(input_style)
                    .padding(6)
                    .on_input(Message::RadarBlocksChanged)
                    .width(Length::Fixed(64.0)),
                button(
                    row![
                        lucide::radar()
                            .size(13)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Scan Trending Mints").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([7, 14])
                .style(primary_button_style)
                .on_press(Message::RunRadarScan),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if let Some(rad) = &self.last_radar {
            radar_col = radar_col.push(
                text(format!(
                    "Chain {} | Blocks {}..={} | {} raw mint logs | Top {} trending",
                    rad.chain_id,
                    rad.from_block,
                    rad.to_block,
                    rad.raw_mint_logs,
                    rad.trending.len()
                ))
                .size(12)
                .color(TEXT_MUTED),
            );
            for (i, m) in rad.trending.iter().take(8).enumerate() {
                let label = match (&m.name, &m.symbol) {
                    (Some(n), Some(s)) => format!("{n} ({s})"),
                    (Some(n), None) => n.clone(),
                    _ => m.contract.clone(),
                };
                radar_col = radar_col.push(
                    container(
                        row![
                            text(format!("#{}", i + 1)).size(12).color(SEMANTIC_AMBER),
                            container(text(&m.standard).size(10).color(ACCENT_MINT_BRIGHT))
                                .padding([2, 6])
                                .style(status_pill_style(ACCENT_MINT)),
                            column![
                                text(label).size(13).color(TEXT_PRIMARY),
                                text(format!(
                                    "{} · {} mints · {} unique minters ({:.1}/blk)",
                                    m.contract, m.total_mints, m.unique_minters, m.mints_per_block
                                ))
                                .size(11)
                                .color(TEXT_MUTED),
                            ]
                            .spacing(2),
                            Space::new().width(Length::Fill),
                            button(
                                row![
                                    lucide::arrow_right().size(12).color(TEXT_PRIMARY),
                                    text("Analyze").size(12),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(secondary_button_style)
                            .on_press(Message::LoadRadarContract(m.contract.clone())),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding(10)
                    .width(Length::Fill)
                    .style(elevated_card_style),
                );
            }
        }

        let radar_card = container(radar_col)
            .padding(18)
            .width(Length::Fill)
            .style(card_style);

        let mut col = column![search_card, radar_card].spacing(16);

        if let Some(report) = &self.last_detection {
            let platform = report
                .mint_target
                .as_ref()
                .map(|t| format!("{} :: {}", t.platform, t.function_name))
                .or_else(|| {
                    report
                        .mint_function
                        .as_ref()
                        .map(|f| format!("Generic :: {}", f.name))
                })
                .unwrap_or_else(|| "Unidentified".to_string());
            let contract_str = report.selected_contract.as_deref().unwrap_or("none");
            let proxy_str = report
                .abi
                .as_ref()
                .and_then(|a| a.implementation.as_deref())
                .map(|impl_addr| format!("Proxy -> {impl_addr}"))
                .unwrap_or_else(|| "Direct Contract".to_string());
            let price_str = report
                .price_wei
                .as_deref()
                .and_then(|w| w.parse::<u128>().ok())
                .map(|wei| format!("{} ETH ({wei} wei)", mastermint_core::format_eth(wei)))
                .unwrap_or_else(|| "0 ETH / Unknown".to_string());
            let (stage_str, stage_color) = match report.sale_state.as_ref().and_then(|s| s.active) {
                Some(true) => ("LIVE", ACCENT_MINT_BRIGHT),
                Some(false) => ("INACTIVE / UPCOMING", SEMANTIC_AMBER),
                None => ("UNKNOWN STAGE", TEXT_SECONDARY),
            };

            let mut summary = column![
                row![
                    container(text(stage_str).size(11).color(stage_color))
                        .padding([3, 8])
                        .style(status_pill_style(stage_color)),
                    text(platform).size(16).color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            lucide::arrow_right()
                                .size(14)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Load into Tasks & Sniper").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 14])
                    .style(primary_button_style)
                    .on_press(Message::LoadDetectionIntoTask),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text(format!("Contract: {contract_str}"))
                        .size(13)
                        .color(TEXT_SECONDARY),
                    text("·").size(13).color(TEXT_MUTED),
                    text(proxy_str).size(13).color(TEXT_SECONDARY),
                    text("·").size(13).color(TEXT_MUTED),
                    text(format!("Confidence: {:?}", report.confidence))
                        .size(13)
                        .color(ACCENT_MINT_BRIGHT),
                ]
                .spacing(8),
                row![
                    text(format!("Mint Price: {price_str}"))
                        .size(13)
                        .color(TEXT_PRIMARY),
                    text("·").size(13).color(TEXT_MUTED),
                    text(format!(
                        "Max/Wallet: {:?}",
                        report
                            .sale_state
                            .as_ref()
                            .and_then(|s| s.max_per_wallet)
                            .or(report.max_per_tx)
                    ))
                    .size(13)
                    .color(TEXT_SECONDARY),
                ]
                .spacing(8),
            ]
            .spacing(10);

            if !report.warnings.is_empty() {
                summary = summary.push(
                    container(
                        text(report.warnings.join("  |  "))
                            .size(12)
                            .color(SEMANTIC_AMBER),
                    )
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(alert_card_style(SEMANTIC_AMBER)),
                );
            }

            col = col.push(
                container(summary)
                    .padding(20)
                    .width(Length::Fill)
                    .style(card_style),
            );

            if !report.stages.is_empty() {
                let now_ts = Utc::now().timestamp() as u64;
                let mut stages_col = column![
                    row![
                        lucide::timer().size(16).color(ACCENT_MINT_BRIGHT),
                        text(format!(
                            "Detected Mint Phases / Stages ({})",
                            report.stages.len()
                        ))
                        .size(16)
                        .color(TEXT_PRIMARY),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(10);

                for (idx, st) in report.stages.iter().enumerate() {
                    let st_color = match st.status.as_str() {
                        "LIVE" => ACCENT_MINT_BRIGHT,
                        "UPCOMING" | "CONFIGURED" => SEMANTIC_AMBER,
                        "ENDED" => SEMANTIC_RED,
                        _ => TEXT_SECONDARY,
                    };
                    let countdown = match (st.start_time, st.end_time) {
                        (Some(start), _) if now_ts < start => {
                            let rem = start - now_ts;
                            format!(
                                "Starts in {:02}h:{:02}m:{:02}s",
                                rem / 3600,
                                (rem % 3600) / 60,
                                rem % 60
                            )
                        }
                        (_, Some(end)) if now_ts < end && end > 0 => {
                            let rem = end - now_ts;
                            format!(
                                "Ends in {:02}h:{:02}m:{:02}s",
                                rem / 3600,
                                (rem % 3600) / 60,
                                rem % 60
                            )
                        }
                        (_, Some(end)) if end > 0 => "Stage ended".to_string(),
                        _ => {
                            if st.requires_merkle {
                                "Allowlist (Merkle proof required)".to_string()
                            } else if st.requires_signature {
                                "Server-signed stage".to_string()
                            } else {
                                "No fixed window".to_string()
                            }
                        }
                    };
                    let stage_price = st
                        .price_wei
                        .as_deref()
                        .and_then(|w| w.parse::<u128>().ok())
                        .map(|wei| format!("{} ETH", mastermint_core::format_eth(wei)))
                        .unwrap_or_else(|| "Dynamic / TBA".to_string());

                    stages_col = stages_col.push(
                        container(
                            row![
                                column![
                                    row![
                                        container(text(&st.status).size(10).color(st_color))
                                            .padding([2, 6])
                                            .style(status_pill_style(st_color)),
                                        text(&st.name).size(14).color(TEXT_PRIMARY),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                    text(format!(
                                        "Price: {stage_price}  ·  Max/Wallet: {:?}  ·  {countdown}",
                                        st.max_per_wallet
                                    ))
                                    .size(12)
                                    .color(TEXT_SECONDARY),
                                ]
                                .spacing(4),
                                Space::new().width(Length::Fill),
                                button(
                                    row![
                                        lucide::arrow_right()
                                            .size(13)
                                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                                        text("Select Phase").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([7, 12])
                                .style(primary_button_style)
                                .on_press(Message::SelectStageIntoTask(idx)),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .padding(12)
                        .width(Length::Fill)
                        .style(elevated_card_style),
                    );
                }

                col = col.push(
                    container(stages_col)
                        .padding(20)
                        .width(Length::Fill)
                        .style(card_style),
                );
            }

            // Inline multi-wallet whitelist/eligibility card (SIWE + IPFS AllowList + Mint Probe)
            {
                let header_title = if self.checking_drop_wallets {
                    "Vault Wallet Eligibility (Checking SIWE + IPFS + API...)".to_string()
                } else if let Some(dw) = &self.last_drop_wallets {
                    format!(
                        "Vault Wallet Eligibility — Eligible with {}/{} wallet(s)",
                        dw.eligible_count, dw.total_wallets
                    )
                } else {
                    "Vault Wallet Eligibility (Auto-Detect Whitelist)".to_string()
                };
                let mut elig_box = column![
                    row![
                        lucide::user_check().size(16).color(ACCENT_MINT_BRIGHT),
                        text(header_title).size(15).color(TEXT_PRIMARY),
                        Space::new().width(Length::Fill),
                        button(
                            row![
                                lucide::refresh_cw().size(12).color(TEXT_PRIMARY),
                                text(if self.checking_drop_wallets {
                                    "Checking..."
                                } else {
                                    "Check Vault Wallets"
                                })
                                .size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(secondary_button_style)
                        .on_press(Message::CheckDropWallets),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(8);

                if let Some(dw) = &self.last_drop_wallets {
                    for note in &dw.notes {
                        elig_box = elig_box.push(text(note).size(11).color(SEMANTIC_AMBER));
                    }
                    for entry in &dw.entries {
                        let (lbl, clr) = match entry.eligible {
                            Some(true) => ("ELIGIBLE", ACCENT_MINT_BRIGHT),
                            Some(false) => ("NOT ELIGIBLE", SEMANTIC_RED),
                            None => ("UNKNOWN", SEMANTIC_AMBER),
                        };
                        let stage_detail = if !entry.stages.is_empty() {
                            entry
                                .stages
                                .iter()
                                .map(|st| {
                                    let mark = if st.eligible { "OK" } else { "NO" };
                                    match st.mints_remaining {
                                        Some(r) => format!("{}: {mark} ({r})", st.name),
                                        None => format!("{}: {mark}", st.name),
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(" · ")
                        } else {
                            entry.summary.clone()
                        };
                        elig_box = elig_box.push(
                            container(
                                row![
                                    container(text(lbl).size(10).color(clr))
                                        .padding([2, 8])
                                        .style(status_pill_style(clr)),
                                    text(format!(
                                        "{} ({})",
                                        entry.label,
                                        short_addr(&entry.address)
                                    ))
                                    .size(12)
                                    .color(TEXT_PRIMARY),
                                    container(text(&entry.source).size(10).color(SEMANTIC_BLUE))
                                        .padding([2, 6])
                                        .style(status_pill_style(SEMANTIC_BLUE)),
                                    Space::new().width(Length::Fill),
                                    text(stage_detail).size(11).color(clr),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            )
                            .padding([8, 12])
                            .width(Length::Fill)
                            .style(elevated_card_style),
                        );
                    }
                } else if !self.checking_drop_wallets {
                    elig_box = elig_box.push(
                        text("Uses 3 automatic methods: (1) OpenSea SIWE read:eligibility for upcoming Team/GTD/FCFS stages, (2) On-chain SeaDrop AllowListUpdated IPFS fetch, (3) Read-only OpenSea mint probe.")
                            .size(12)
                            .color(TEXT_MUTED),
                    );
                }

                col = col.push(
                    container(elig_box)
                        .padding(18)
                        .width(Length::Fill)
                        .style(card_style),
                );
            }

            if let Some(sec) = &report.security {
                let sec_color = match sec.verdict.as_str() {
                    "SAFE" => ACCENT_MINT_BRIGHT,
                    "CAUTION" => SEMANTIC_AMBER,
                    _ => SEMANTIC_RED,
                };
                let mut sec_col = column![
                    row![
                        if sec.risk_score <= 15 {
                            lucide::shield_check().size(16).color(sec_color)
                        } else {
                            lucide::shield_alert().size(16).color(sec_color)
                        },
                        text("Contract Security & Honeypot Guard")
                            .size(16)
                            .color(TEXT_PRIMARY),
                        Space::new().width(Length::Fill),
                        container(
                            text(format!("{} · Risk {}/100", sec.verdict, sec.risk_score))
                                .size(11)
                                .color(sec_color)
                        )
                        .padding([3, 10])
                        .style(status_pill_style(sec_color)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(format!(
                        "Verified: {}  |  Proxy: {}  |  Paused: {:?}  |  tx.origin: {}  |  Blacklist: {}  |  Transfer Lock: {}  |  SELFDESTRUCT: {}",
                        sec.verified_abi,
                        sec.is_proxy,
                        sec.is_paused,
                        sec.has_origin_check,
                        sec.has_blacklist_fn,
                        sec.has_transfer_lock_fn,
                        sec.has_selfdestruct_opcode
                    ))
                    .size(12)
                    .color(TEXT_SECONDARY),
                ]
                .spacing(8);

                for f in &sec.findings {
                    let f_color = match f.severity {
                        detection::security::SecuritySeverity::Critical
                        | detection::security::SecuritySeverity::High => SEMANTIC_RED,
                        detection::security::SecuritySeverity::Medium => SEMANTIC_AMBER,
                        _ => TEXT_SECONDARY,
                    };
                    sec_col = sec_col.push(
                        container(
                            column![
                                text(format!("[{:?}] {} — {}", f.severity, f.code, f.title))
                                    .size(12)
                                    .color(f_color),
                                text(&f.detail).size(11).color(TEXT_MUTED),
                            ]
                            .spacing(2),
                        )
                        .padding(10)
                        .width(Length::Fill)
                        .style(elevated_card_style),
                    );
                }

                col = col.push(
                    container(sec_col)
                        .padding(18)
                        .width(Length::Fill)
                        .style(card_style),
                );
            }
        }

        col.push(
            container(
                column![
                    text("Raw Detection JSON").size(13).color(TEXT_MUTED),
                    scrollable(text(&self.analyze_output).size(12).color(TEXT_SECONDARY))
                        .style(scrollable_style),
                ]
                .spacing(8),
            )
            .padding(16)
            .width(Length::Fill)
            .height(Length::Fixed(400.0))
            .style(card_style),
        )
        .into()
    }

    fn view_tasks(&self) -> Element<'_, Message> {
        let form = container(
            column![
                row![
                    lucide::plus().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Create Mint Task").size(16).color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input("Task Label", &self.task_label)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TaskLabelChanged),
                    text_input("Contract 0x...", &self.task_contract)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TaskContractChanged),
                ]
                .spacing(10),
                row![
                    text_input("Function Signature (e.g. mint(uint256))", &self.task_sig)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TaskSigChanged),
                    text_input("Value (wei)", &self.task_value)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TaskValueChanged),
                    text_input("Wallet Group", &self.task_group)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TaskGroupChanged),
                ]
                .spacing(10),
                text_input(
                    "Args JSON (e.g. [{\"type\":\"uint\",\"value\":\"1\"}])",
                    &self.task_args
                )
                .style(input_style)
                .padding(9)
                .on_input(Message::TaskArgsChanged),
                {
                    let sel_cnt = self
                        .wallets
                        .iter()
                        .filter(|w| {
                            self.selected_mint_wallets
                                .contains(&w.address.to_ascii_lowercase())
                        })
                        .count();
                    let mut picker_row = row![
                        lucide::wallet().size(13).color(ACCENT_MINT_BRIGHT),
                        text(if sel_cnt == 0 {
                            "Wallets: (use Group)".to_string()
                        } else {
                            format!("Wallets: {sel_cnt}/{} selected", self.wallets.len())
                        })
                        .size(12)
                        .color(if sel_cnt == 0 {
                            TEXT_SECONDARY
                        } else {
                            ACCENT_MINT_BRIGHT
                        }),
                        button(text("All").size(11))
                            .padding([4, 8])
                            .style(secondary_button_style)
                            .on_press(Message::SelectAllMintWallets),
                        button(text("Clear").size(11))
                            .padding([4, 8])
                            .style(secondary_button_style)
                            .on_press(Message::ClearMintWallets),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center);
                    for ww in &self.wallets {
                        let is_sel = self
                            .selected_mint_wallets
                            .contains(&ww.address.to_ascii_lowercase());
                        let chip_lbl = if is_sel {
                            format!("✓ {} ({})", ww.label, short_addr(&ww.address))
                        } else {
                            format!("{} ({})", ww.label, short_addr(&ww.address))
                        };
                        picker_row = picker_row.push(
                            button(text(chip_lbl).size(11))
                                .padding([4, 9])
                                .style(if is_sel {
                                    primary_button_style
                                } else {
                                    secondary_button_style
                                })
                                .on_press(Message::ToggleMintWallet(ww.address.clone())),
                        );
                    }
                    scrollable(picker_row)
                        .direction(scrollable::Direction::Horizontal(
                            scrollable::Scrollbar::new().width(4).scroller_width(4),
                        ))
                        .style(scrollable_style)
                },
                row![
                    pick_list(
                        vec![
                            "Public".to_string(),
                            "FlashbotsProtect".to_string(),
                            "MevShare".to_string(),
                            "PrivateBundle".to_string(),
                        ],
                        Some(self.task_mev_mode.clone()),
                        Message::TaskMevSelected,
                    ),
                    pick_list(
                        vec![
                            "Manual".to_string(),
                            "Block Number".to_string(),
                            "Clock Timer".to_string(),
                        ],
                        Some(self.task_trigger_mode.clone()),
                        Message::TaskTriggerSelected,
                    ),
                    text_input(
                        "2026-12-23 02:30:00 · 02:30:00 · +1m · block/unix",
                        &self.task_trigger_value
                    )
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::TaskTriggerValueChanged)
                    .width(Length::Fill),
                    button(
                        row![
                            lucide::plus()
                                .size(14)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Create Task").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 16])
                    .style(primary_button_style)
                    .on_press(Message::CreateTask),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    lucide::timer().size(14).color(ACCENT_MINT_BRIGHT),
                    text(format!("Timer ({}):", local_tz_label()))
                        .size(12)
                        .color(TEXT_SECONDARY),
                    button(text("+10s").size(11))
                        .padding([5, 9])
                        .style(secondary_button_style)
                        .on_press(Message::TaskTriggerPreset("+10s".to_string())),
                    button(text("+1m").size(11))
                        .padding([5, 9])
                        .style(secondary_button_style)
                        .on_press(Message::TaskTriggerPreset("+1m".to_string())),
                    button(text("+5m").size(11))
                        .padding([5, 9])
                        .style(secondary_button_style)
                        .on_press(Message::TaskTriggerPreset("+5m".to_string())),
                    button(text("Stage Time").size(11))
                        .padding([5, 9])
                        .style(secondary_button_style)
                        .on_press(Message::TaskTriggerPreset("stage".to_string())),
                    text("Lead ms").size(11).color(TEXT_MUTED),
                    text_input("3000", &self.task_timer_lead_ms)
                        .style(input_style)
                        .padding(6)
                        .on_input(Message::TaskTimerLeadChanged)
                        .width(Length::Fixed(68.0)),
                    text("Offset ms").size(11).color(TEXT_MUTED),
                    text_input("0", &self.task_timer_offset_ms)
                        .style(input_style)
                        .padding(6)
                        .on_input(Message::TaskTimerOffsetChanged)
                        .width(Length::Fixed(64.0)),
                    Space::new().width(Length::Fill),
                    text(
                        parse_schedule_time_local_ms(&self.task_trigger_value)
                            .ok()
                            .filter(|_| self.task_trigger_mode == "Clock Timer")
                            .map(|ms| {
                                let rem = ms - Utc::now().timestamp_millis();
                                format!(
                                    "Target {} · in {}",
                                    format_local_datetime((ms.max(0) / 1_000) as u64),
                                    format_countdown_ms(rem)
                                )
                            })
                            .unwrap_or_else(|| "Pre-signs before T-0 (all platforms)".to_string())
                    )
                    .size(11)
                    .color(ACCENT_MINT_BRIGHT),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(20)
        .style(card_style);

        let mut list = column![
            row![
                lucide::crosshair().size(16).color(TEXT_SECONDARY),
                text(format!("Configured Mint Tasks ({})", self.targets.len()))
                    .size(16)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if self.targets.is_empty() {
            list = list.push(
                container(
                    text("No mint tasks configured yet — create one above or load from Analyzer")
                        .size(13)
                        .color(TEXT_MUTED),
                )
                .padding(20)
                .width(Length::Fill)
                .style(card_style),
            );
        } else {
            for t in &self.targets {
                let status_color = match t.status {
                    TargetStatus::Armed => ACCENT_MINT_BRIGHT,
                    TargetStatus::Confirmed => SEMANTIC_BLUE,
                    TargetStatus::Failed => SEMANTIC_RED,
                    _ => TEXT_SECONDARY,
                };
                let arm_btn = if t.status == TargetStatus::Armed {
                    button(
                        row![
                            lucide::pause().size(13).color(TEXT_PRIMARY),
                            text("Disarm").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(secondary_button_style)
                    .on_press(Message::DisarmTask(t.id))
                } else {
                    button(
                        row![
                            lucide::play()
                                .size(13)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Arm").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(primary_button_style)
                    .on_press(Message::ArmTask(t.id))
                };

                let now_ms = Utc::now().timestamp_millis();
                let active_timer = self.active_snipes.get(&t.id).copied();
                let trigger_strip: Element<'_, Message> = {
                    let (badge_text, badge_color) = if let Some((fire_ms, is_live)) = active_timer {
                        let rem = fire_ms - now_ms;
                        let mode = if is_live { "ARMED LIVE" } else { "ARMED DRY" };
                        (
                            format!(
                                "{mode} · {} {} · {}",
                                format_local_datetime((fire_ms.max(0) / 1_000) as u64),
                                local_tz_label(),
                                format_countdown_ms(rem)
                            ),
                            if is_live {
                                SEMANTIC_RED
                            } else {
                                ACCENT_MINT_BRIGHT
                            },
                        )
                    } else if let TriggerMode::Timestamp { unix_secs } = t.config.trigger {
                        let rem = (unix_secs as i64).saturating_mul(1_000) - now_ms;
                        let cd = if rem > 0 {
                            format!("in {}", format_countdown_ms(rem))
                        } else {
                            "DUE NOW".to_string()
                        };
                        (
                            format!(
                                "Scheduled: {} {} ({cd})",
                                format_local_datetime(unix_secs),
                                local_tz_label()
                            ),
                            if rem > 0 {
                                SEMANTIC_AMBER
                            } else {
                                ACCENT_MINT_BRIGHT
                            },
                        )
                    } else if let TriggerMode::BlockNumber { block } = t.config.trigger {
                        (format!("Trigger: Block >= #{block}"), SEMANTIC_BLUE)
                    } else {
                        (
                            "Trigger: Manual (click Timer to schedule by clock)".to_string(),
                            TEXT_MUTED,
                        )
                    };

                    let mut trow = row![
                        lucide::timer().size(13).color(badge_color),
                        text(badge_text).size(12).color(badge_color),
                        Space::new().width(Length::Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);

                    if active_timer.is_some() {
                        trow = trow.push(
                            button(
                                row![
                                    lucide::pause().size(12).color(SEMANTIC_RED),
                                    text("Cancel Timer").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([5, 10])
                            .style(danger_button_style)
                            .on_press(Message::CancelScheduledTask(t.id)),
                        );
                    } else {
                        trow = trow.push(
                            button(
                                row![
                                    lucide::timer().size(12).color(TEXT_PRIMARY),
                                    text("Timer Dry-Run").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([5, 10])
                            .style(secondary_button_style)
                            .on_press(Message::ScheduleTask {
                                id: t.id,
                                live: false,
                            }),
                        );
                        trow = trow.push(
                            button(
                                row![
                                    lucide::timer().size(12).color(
                                        if self.settings.safety.allow_live_execution {
                                            Color::from_rgb(0.02, 0.08, 0.06)
                                        } else {
                                            TEXT_MUTED
                                        }
                                    ),
                                    text("Timer Live").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([5, 10])
                            .style(if self.settings.safety.allow_live_execution {
                                primary_button_style
                            } else {
                                secondary_button_style
                            })
                            .on_press(Message::ScheduleTask {
                                id: t.id,
                                live: true,
                            }),
                        );
                    }
                    trow.into()
                };

                list = list.push(
                    container(
                        column![
                            row![
                                text(&t.label).size(15).color(TEXT_PRIMARY),
                                container(
                                    text(format!("{:?}", t.status)).size(11).color(status_color)
                                )
                                .padding([2, 8])
                                .style(status_pill_style(status_color)),
                                Space::new().width(Length::Fill),
                                text(format!(
                                    "chain {}  ·  {:?}",
                                    t.config.chain_id, t.config.mev_mode
                                ))
                                .size(12)
                                .color(TEXT_MUTED),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                            text(format!(
                                "{}  ::  {}  ({} wei)",
                                t.config.contract_address,
                                t.config.function_signature,
                                t.config.value_wei
                            ))
                            .size(12)
                            .color(TEXT_SECONDARY),
                            trigger_strip,
                            row![
                                button(
                                    row![
                                        lucide::flask_conical().size(13).color(TEXT_PRIMARY),
                                        text("Simulate").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(secondary_button_style)
                                .on_press(Message::SimulateTask(t.id)),
                                button(
                                    row![
                                        lucide::user_check().size(13).color(ACCENT_MINT_BRIGHT),
                                        text("Check Whitelist").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(secondary_button_style)
                                .on_press(Message::CheckEligibility(t.id)),
                                arm_btn,
                                button(
                                    row![
                                        lucide::shield_check().size(13).color(TEXT_PRIMARY),
                                        text("Dry-Run").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(secondary_button_style)
                                .on_press(Message::ExecuteTask {
                                    id: t.id,
                                    live: false
                                }),
                                button(
                                    row![
                                        lucide::check_check()
                                            .size(13)
                                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                                        text("Mint Eligible Only").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(primary_button_style)
                                .on_press(
                                    Message::ExecuteEligibleOnly {
                                        id: t.id,
                                        live: self.settings.safety.allow_live_execution,
                                    }
                                ),
                                button(
                                    row![
                                        lucide::radar().size(13).color(SEMANTIC_AMBER),
                                        text("Artemis Backrun").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(secondary_button_style)
                                .on_press(Message::StartBackrun {
                                    id: t.id,
                                    live: self.settings.safety.allow_live_execution,
                                }),
                                button(
                                    row![
                                        lucide::play().size(13).color(ACCENT_MINT_BRIGHT),
                                        text("Snipe").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(secondary_button_style)
                                .on_press(Message::SnipeTask {
                                    id: t.id,
                                    live: self.settings.safety.allow_live_execution,
                                }),
                                button(
                                    row![
                                        lucide::zap()
                                            .size(13)
                                            .color(Color::from_rgb(0.98, 0.65, 0.65)),
                                        text("Live Mint").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 12])
                                .style(danger_button_style)
                                .on_press(Message::ExecuteTask {
                                    id: t.id,
                                    live: true
                                }),
                                Space::new().width(Length::Fill),
                                button(
                                    row![
                                        lucide::trash().size(13).color(TEXT_SECONDARY),
                                        text("Delete").size(12),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 10])
                                .style(secondary_button_style)
                                .on_press(Message::DeleteTask(t.id)),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        ]
                        .spacing(10),
                    )
                    .padding(16)
                    .width(Length::Fill)
                    .style(card_style),
                );
            }
        }

        let allowlist_bar = container(
            row![
                lucide::file_check().size(15).color(ACCENT_MINT_BRIGHT),
                text("Whitelist / Merkle File (optional):").size(13).color(TEXT_SECONDARY),
                text_input(
                    "Path to allowlist.json or allowlist.csv (leave blank for on-chain + balance check)",
                    &self.allowlist_path_input
                )
                .style(input_style)
                .padding(8)
                .on_input(Message::AllowlistPathChanged)
                .width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(14)
        .style(card_style);

        let artemis_bar = container(
            column![
                row![
                    lucide::radar().size(15).color(SEMANTIC_AMBER),
                    text("Artemis Auto-Backrun Mempool Config (watches flipSaleState / unpause / updatePublicDrop)")
                        .size(13)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    toggler(self.backrun_prefer_bundle)
                        .label("Flashbots Bundle")
                        .style(mint_toggler_style(false))
                        .on_toggle(Message::BackrunBundleToggled),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text_input(
                        "Optional Deployer 0x Address Filter",
                        &self.backrun_deployer_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BackrunDeployerChanged)
                    .width(Length::FillPortion(2)),
                    text_input(
                        "Optional Custom Selectors (e.g. flipSaleState(),0x3f4ba83a — blank = default catalog)",
                        &self.backrun_selectors_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BackrunSelectorsChanged)
                    .width(Length::FillPortion(3)),
                ]
                .spacing(10),
            ]
            .spacing(10),
        )
        .padding(14)
        .style(card_style);

        let mut tasks_page = column![form, allowlist_bar, artemis_bar, list].spacing(16);

        if let Some(elig) = &self.last_eligibility {
            let mut elig_col = column![
                row![
                    lucide::user_check().size(16).color(ACCENT_MINT_BRIGHT),
                    text(format!(
                        "Wallet Eligibility Matrix — {} ({}/{} Eligible)",
                        elig.target_label, elig.eligible_count, elig.total_wallets
                    ))
                    .size(16)
                    .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(8);

            for e in &elig.entries {
                let badge_color = if e.eligible {
                    ACCENT_MINT_BRIGHT
                } else {
                    SEMANTIC_RED
                };
                elig_col = elig_col.push(
                    container(
                        row![
                            container(
                                text(if e.eligible { "ELIGIBLE" } else { "INELIGIBLE" })
                                    .size(10)
                                    .color(badge_color)
                            )
                            .padding([2, 8])
                            .style(status_pill_style(badge_color)),
                            text(&e.address).size(12).color(TEXT_PRIMARY),
                            text(format!("[{}] {} · {} ETH", e.group, e.label, e.balance_eth))
                                .size(12)
                                .color(TEXT_SECONDARY),
                            Space::new().width(Length::Fill),
                            text(&e.reason).size(12).color(badge_color),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(elevated_card_style),
                );
            }

            tasks_page = tasks_page.push(
                container(elig_col)
                    .padding(18)
                    .width(Length::Fill)
                    .style(card_style),
            );
        }

        let adv_card = container(
            column![
                row![
                    lucide::shield_check().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Advanced Execution: EIP-7702 Gas Sponsorship & MEV Bundle Sim")
                        .size(16)
                        .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input("Sponsor Wallet 0x...", &self.eip7702_sponsor_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::Eip7702SponsorChanged)
                        .width(Length::Fill),
                    text_input("Delegator Wallet 0x...", &self.eip7702_delegator_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::Eip7702DelegatorChanged)
                        .width(Length::Fill),
                    text_input("Batch Delegate 0x...", &self.eip7702_delegate_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::Eip7702DelegateChanged)
                        .width(Length::Fill),
                ]
                .spacing(8),
                row![
                    text_input("Target NFT Contract 0x...", &self.eip7702_target_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::Eip7702TargetChanged)
                        .width(Length::Fill),
                    text_input("Calldata (0x...)", &self.eip7702_calldata_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::Eip7702CalldataChanged)
                        .width(Length::Fill),
                    button(text("Dry-Run Type-4").size(12))
                        .padding([8, 12])
                        .style(secondary_button_style)
                        .on_press(Message::RunEip7702Build { live: false }),
                    button(text("Send Live Type-4").size(12))
                        .padding([8, 12])
                        .style(danger_button_style)
                        .on_press(Message::RunEip7702Build { live: true }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input(
                        "Raw signed bundle txs (comma-separated 0x...)",
                        &self.mev_bundle_txs_input,
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::MevBundleTxsChanged)
                    .width(Length::FillPortion(3)),
                    text_input("Relay override (optional)", &self.mev_bundle_relay_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::MevBundleRelayChanged)
                        .width(Length::FillPortion(1)),
                    button(text("Sim mev_simBundle").size(12))
                        .padding([8, 12])
                        .style(secondary_button_style)
                        .on_press(Message::RunMevSimBundle { send_live: false }),
                    button(text("Sim & Fan-Out").size(12))
                        .padding([8, 12])
                        .style(primary_button_style)
                        .on_press(Message::RunMevSimBundle { send_live: true }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                container(text(&self.adv_exec_output).size(12).color(TEXT_SECONDARY))
                    .padding(10)
                    .width(Length::Fill)
                    .style(elevated_card_style),
            ]
            .spacing(10),
        )
        .padding(18)
        .width(Length::Fill)
        .style(card_style);

        tasks_page = tasks_page.push(adv_card);
        tasks_page.into()
    }

    fn view_multichain(&self) -> Element<'_, Message> {
        // ---- Solana Candy Machine v3 / Core + Jito Bundle Card ----
        let sol_header = row![
            lucide::zap().size(18).color(ACCENT_MINT_BRIGHT),
            text("Solana Candy Machine v3 / Core + Jito Block Engine")
                .size(18)
                .color(TEXT_PRIMARY),
            Space::new().width(Length::Fill),
            button(
                row![
                    lucide::sparkles().size(13).color(TEXT_PRIMARY),
                    text("Generate Sol Wallet").size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(secondary_button_style)
            .on_press(Message::GenerateSolWallet),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut sol_col = column![
            sol_header,
            row![
                text_input("Solana RPC URL", &self.sol_rpc_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SolRpcChanged)
                    .width(Length::FillPortion(2)),
                text_input("Candy Machine Pubkey (Base58)", &self.sol_cm_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SolCmChanged)
                    .width(Length::FillPortion(3)),
                button(
                    row![
                        lucide::search()
                            .size(13)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Inspect CM").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(primary_button_style)
                .on_press(Message::InspectSolCm),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text_input(
                    "Solana Keypair (Base58 secret or CLI [byte,...] JSON)",
                    &self.sol_keypair_input
                )
                .secure(true)
                .style(input_style)
                .padding(8)
                .on_input(Message::SolKeypairChanged)
                .width(Length::FillPortion(3)),
                text_input("Guard Group Label (optional)", &self.sol_group_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SolGroupChanged)
                    .width(Length::FillPortion(1)),
            ]
            .spacing(10),
            row![
                text("Compute Price (microLamports):")
                    .size(12)
                    .color(TEXT_SECONDARY),
                text_input("50000", &self.sol_compute_price_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SolComputePriceChanged)
                    .width(Length::Fixed(130.0)),
                text("Jito Tip (lamports, >0 = Jito Bundle):")
                    .size(12)
                    .color(TEXT_SECONDARY),
                text_input("1000000", &self.sol_jito_tip_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SolJitoTipChanged)
                    .width(Length::Fixed(140.0)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::shield_check().size(13).color(TEXT_PRIMARY),
                        text("Simulate Mint (Dry-Run)").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(secondary_button_style)
                .on_press(Message::ExecuteSolMint { live: false }),
                button(
                    row![
                        lucide::zap()
                            .size(13)
                            .color(Color::from_rgb(0.98, 0.65, 0.65)),
                        text("Live Mint (Jito/RPC)").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(danger_button_style)
                .on_press(Message::ExecuteSolMint { live: true }),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(info) = &self.sol_cm_info {
            sol_col = sol_col.push(
                container(
                    row![
                        container(text(&info.standard).size(11).color(ACCENT_MINT_BRIGHT))
                            .padding([3, 8])
                            .style(status_pill_style(ACCENT_MINT)),
                        text(format!(
                            "Minted: {} / {} (Remaining: {}) | Guard: {}",
                            info.items_redeemed,
                            info.items_available,
                            info.remaining,
                            info.candy_guard.as_deref().unwrap_or("None")
                        ))
                        .size(13)
                        .color(TEXT_PRIMARY),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(10)
                .width(Length::Fill)
                .style(elevated_card_style),
            );
        }

        sol_col = sol_col.push(
            container(text(&self.sol_output).size(12).color(TEXT_SECONDARY))
                .padding(12)
                .width(Length::Fill)
                .style(elevated_card_style),
        );

        let stream_status_label = if self.sol_stream_active {
            match self.sol_stream_last_slot {
                Some(s) => format!("LIVE · slot #{s} · {} events", self.sol_stream_event_count),
                None => "LIVE · connecting...".to_string(),
            }
        } else {
            "Stopped".to_string()
        };
        let stream_status_color = if self.sol_stream_active {
            ACCENT_MINT_BRIGHT
        } else {
            TEXT_MUTED
        };

        let stream_log_text = if self.sol_stream_logs.is_empty() {
            self.sol_stream_output.clone()
        } else {
            self.sol_stream_logs.join("\n")
        };

        sol_col = sol_col.push(
            container(
                column![
                    row![
                        lucide::activity().size(14).color(ACCENT_MINT_BRIGHT),
                        text("Yellowstone Geyser gRPC & Live Solana WS Stream")
                            .size(13)
                            .color(TEXT_PRIMARY),
                        container(
                            text(stream_status_label)
                                .size(10)
                                .color(stream_status_color)
                        )
                        .padding([2, 7])
                        .style(status_pill_style(stream_status_color)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    row![
                        text_input(
                            "wss://mainnet.helius-rpc.com/?api-key=...",
                            &self.sol_stream_ws_input
                        )
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::SolStreamWsChanged)
                        .width(Length::Fill),
                        if self.sol_stream_active {
                            button(text("Stop Stream").size(12))
                                .padding([8, 12])
                                .style(danger_button_style)
                                .on_press(Message::StopSolStream)
                        } else {
                            button(text("Start Live Stream").size(12))
                                .padding([8, 12])
                                .style(primary_button_style)
                                .on_press(Message::StartSolStream)
                        },
                        button(text("Filter Payload").size(12))
                            .padding([8, 12])
                            .style(secondary_button_style)
                            .on_press(Message::SolStreamPreview),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(stream_log_text).size(11).color(TEXT_MUTED),
                ]
                .spacing(8),
            )
            .padding(12)
            .width(Length::Fill)
            .style(elevated_card_style),
        );

        let sol_card = container(sol_col)
            .padding(20)
            .width(Length::Fill)
            .style(card_style);

        // ---- Bitcoin Ordinals, BRC-20 & Runes (Taproot Commit-Reveal + Mempool.space) ----
        let btc_networks = vec![
            "mainnet".to_string(),
            "testnet".to_string(),
            "signet".to_string(),
        ];
        let btc_modes = vec![
            "BRC-20 Mint".to_string(),
            "Runes Mint".to_string(),
            "Text Inscription".to_string(),
            "Split UTXOs".to_string(),
        ];

        let btc_header = row![
            lucide::globe().size(18).color(SEMANTIC_AMBER),
            text("Bitcoin Ordinals, BRC-20 & Runes (Taproot + Mempool.space)")
                .size(18)
                .color(TEXT_PRIMARY),
            Space::new().width(Length::Fill),
            pick_list(
                btc_networks,
                Some(self.btc_network_input.clone()),
                Message::BtcNetworkSelected,
            ),
            button(
                row![
                    lucide::flame().size(13).color(SEMANTIC_AMBER),
                    text("Fetch Live Fees").size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(secondary_button_style)
            .on_press(Message::FetchBtcFees),
            button(
                row![
                    lucide::sparkles().size(13).color(TEXT_PRIMARY),
                    text("Generate Taproot Wallet").size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(secondary_button_style)
            .on_press(Message::GenerateBtcWallet),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mode_row: Element<'_, Message> = if self.btc_mode_input == "BRC-20 Mint" {
            row![
                text_input("BRC-20 Tick (e.g. ordi)", &self.btc_tick_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BtcTickChanged)
                    .width(Length::FillPortion(1)),
                text_input("Mint Amount (e.g. 1000)", &self.btc_amt_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BtcAmtChanged)
                    .width(Length::FillPortion(1)),
            ]
            .spacing(10)
            .into()
        } else if self.btc_mode_input == "Runes Mint" {
            text_input("Rune ID (BLOCK:TX, e.g. 840000:3)", &self.btc_rune_id_input)
                .style(input_style)
                .padding(8)
                .on_input(Message::BtcRuneIdChanged)
                .width(Length::Fill)
                .into()
        } else if self.btc_mode_input == "Split UTXOs" {
            row![
                text_input("Split Count (e.g. 4)", &self.btc_split_count_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BtcSplitCountChanged)
                    .width(Length::FillPortion(1)),
                text_input("Sats Per UTXO (min 10000)", &self.btc_split_sats_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BtcSplitSatsChanged)
                    .width(Length::FillPortion(1)),
            ]
            .spacing(10)
            .into()
        } else {
            text_input("Inscription Text / JSON Payload", &self.btc_text_input)
                .style(input_style)
                .padding(8)
                .on_input(Message::BtcTextChanged)
                .width(Length::Fill)
                .into()
        };

        let mut btc_col = column![
            btc_header,
            row![
                text_input(
                    "Bitcoin Taproot Private Key (WIF or 64-char hex)",
                    &self.btc_key_input
                )
                .secure(true)
                .style(input_style)
                .padding(8)
                .on_input(Message::BtcKeyChanged)
                .width(Length::FillPortion(3)),
                button(
                    row![
                        lucide::wallet().size(13).color(ACCENT_MINT_BRIGHT),
                        text("Check UTXOs").size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(secondary_button_style)
                .on_press(Message::CheckBtcUtxos),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                pick_list(
                    btc_modes,
                    Some(self.btc_mode_input.clone()),
                    Message::BtcModeSelected,
                ),
                mode_row,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text("Fee Rate (sat/vB, blank = auto fastest):")
                    .size(12)
                    .color(TEXT_SECONDARY),
                text_input("auto", &self.btc_fee_rate_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BtcFeeRateChanged)
                    .width(Length::Fixed(100.0)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::shield_check().size(13).color(TEXT_PRIMARY),
                        text("Build & Sign (Dry-Run)").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(secondary_button_style)
                .on_press(Message::ExecuteBtcAction { live: false }),
                button(
                    row![
                        lucide::zap()
                            .size(13)
                            .color(Color::from_rgb(0.98, 0.65, 0.65)),
                        text("Broadcast Live BTC").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(danger_button_style)
                .on_press(Message::ExecuteBtcAction { live: true }),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(fees) = &self.btc_fees {
            btc_col = btc_col.push(
                container(
                    row![
                        container(
                            text(format!("Fastest: {} sat/vB", fees.fastest_fee))
                                .size(11)
                                .color(ACCENT_MINT_BRIGHT)
                        )
                        .padding([3, 8])
                        .style(status_pill_style(ACCENT_MINT)),
                        text(format!(
                            "30m: {} | 1h: {} | Economy: {} | Min: {} sat/vB",
                            fees.half_hour_fee, fees.hour_fee, fees.economy_fee, fees.minimum_fee
                        ))
                        .size(12)
                        .color(TEXT_SECONDARY),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(10)
                .width(Length::Fill)
                .style(elevated_card_style),
            );
        }

        btc_col = btc_col.push(
            container(text(&self.btc_output).size(12).color(TEXT_SECONDARY))
                .padding(12)
                .width(Length::Fill)
                .style(elevated_card_style),
        );

        let btc_card = container(btc_col)
            .padding(20)
            .width(Length::Fill)
            .style(card_style);

        column![sol_card, btc_card].spacing(18).into()
    }

    fn view_post_mint(&self) -> Element<'_, Message> {
        let std_opts = vec!["erc721".to_string(), "erc1155".to_string()];

        // 0. NFT Approval & Revoke Manager (setApprovalForAll)
        let mut approval_col = column![
            row![
                lucide::shield_check().size(17).color(ACCENT_MINT_BRIGHT),
                text("NFT Approval & Revoke Manager (Approve Seaport / Revoke Risky Operators)")
                    .size(17)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text_input("NFT Contract 0x Address", &self.approval_contract_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::ApprovalContractChanged)
                    .width(Length::FillPortion(2)),
                text_input(
                    "Operator 0x (default: OpenSea Conduit)",
                    &self.approval_operator_input
                )
                .style(input_style)
                .padding(8)
                .on_input(Message::ApprovalOperatorChanged)
                .width(Length::FillPortion(2)),
                button(
                    row![
                        lucide::search().size(13).color(TEXT_PRIMARY),
                        text("Scan Approvals").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(secondary_button_style)
                .on_press(Message::RunScanApprovals),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                button(
                    row![
                        lucide::check_check()
                            .size(13)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Approve Operator (All Wallets)").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(primary_button_style)
                .on_press(Message::RunSetApproval {
                    approved: true,
                    live: self.settings.safety.allow_live_execution,
                }),
                button(
                    row![
                        lucide::shield_alert()
                            .size(13)
                            .color(Color::from_rgb(0.98, 0.65, 0.65)),
                        text("Revoke Operator (All Wallets)").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(danger_button_style)
                .on_press(Message::RunSetApproval {
                    approved: false,
                    live: self.settings.safety.allow_live_execution,
                }),
                text("Mode follows RPC & Safety Allow-Live toggle (Dry-Run if OFF)")
                    .size(11)
                    .color(TEXT_MUTED),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if let Some(mat) = &self.last_approvals {
            for e in mat.entries.iter().take(12) {
                let col_c = if e.approved {
                    SEMANTIC_AMBER
                } else {
                    ACCENT_MINT_BRIGHT
                };
                approval_col = approval_col.push(
                    container(
                        row![
                            container(
                                text(if e.approved { "APPROVED" } else { "SAFE/NO" })
                                    .size(10)
                                    .color(col_c)
                            )
                            .padding([2, 6])
                            .style(status_pill_style(col_c)),
                            text(format!("{} ({})", e.wallet_label, e.wallet))
                                .size(11)
                                .color(TEXT_PRIMARY),
                            Space::new().width(Length::Fill),
                            text(&e.operator_name).size(11).color(TEXT_SECONDARY),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding(8)
                    .width(Length::Fill)
                    .style(elevated_card_style),
                );
            }
        }

        let approval_card = container(approval_col)
            .padding(18)
            .width(Length::Fill)
            .style(card_style);

        // 1. Post-Mint NFT Auto-Consolidate (Sweep)
        let sweep_card = container(
            column![
                row![
                    lucide::send().size(17).color(ACCENT_MINT_BRIGHT),
                    text("Post-Mint Auto-Consolidate (NFT Sweep ERC-721 / ERC-1155)")
                        .size(17)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    pick_list(
                        std_opts,
                        Some(self.sweep_standard_input.clone()),
                        Message::SweepStandardSelected,
                    ),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text_input("NFT Contract 0x Address", &self.sweep_contract_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::SweepContractChanged)
                        .width(Length::FillPortion(2)),
                    text_input("Destination Main Vault 0x Address", &self.sweep_dest_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::NftSweepDestChanged)
                        .width(Length::FillPortion(2)),
                ]
                .spacing(10),
                row![
                    text_input("Wallet Group (blank = all)", &self.sweep_group_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::NftSweepGroupChanged)
                        .width(Length::FillPortion(1)),
                    text_input(
                        "Token IDs (e.g. 1,2,3 — blank = auto-discover from minted Tx history)",
                        &self.sweep_token_ids_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::SweepTokenIdsChanged)
                    .width(Length::FillPortion(2)),
                    button(
                        row![
                            lucide::shield_check().size(13).color(TEXT_PRIMARY),
                            text("Simulate Sweep").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(secondary_button_style)
                    .on_press(Message::RunNftSweep { live: false }),
                    button(
                        row![
                            lucide::zap()
                                .size(13)
                                .color(Color::from_rgb(0.98, 0.65, 0.65)),
                            text("Live Sweep NFTs").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(danger_button_style)
                    .on_press(Message::RunNftSweep { live: true }),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(card_style);

        // 2. Seaport 1.6 Auto-Listing + Instant Floor / Best Offer
        let mut market_col = column![
            row![
                lucide::flame().size(17).color(SEMANTIC_AMBER),
                text("Seaport 1.6 Auto-Listing & Live Floor / Best Offer")
                    .size(17)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text_input(
                    "OpenSea Collection Slug or 0x Contract for Floor/Offer check",
                    &self.market_query_input
                )
                .style(input_style)
                .padding(8)
                .on_input(Message::MarketQueryChanged)
                .width(Length::Fill),
                button(
                    row![
                        lucide::search()
                            .size(13)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Check Floor & Best Offer").size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(primary_button_style)
                .on_press(Message::FetchMarketStats),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(st) = &self.last_market_stats {
            market_col = market_col.push(
                container(
                    row![
                        container(
                            text(format!(
                                "Floor: {} ETH",
                                st.floor_price_eth
                                    .map(|v| format!("{v:.4}"))
                                    .unwrap_or_else(|| "--".to_string())
                            ))
                            .size(11)
                            .color(ACCENT_MINT_BRIGHT)
                        )
                        .padding([3, 8])
                        .style(status_pill_style(ACCENT_MINT)),
                        container(
                            text(format!(
                                "Best Offer: {} WETH",
                                st.best_offer_weth
                                    .map(|v| format!("{v:.4}"))
                                    .unwrap_or_else(|| "--".to_string())
                            ))
                            .size(11)
                            .color(SEMANTIC_BLUE)
                        )
                        .padding([3, 8])
                        .style(status_pill_style(SEMANTIC_BLUE)),
                        text(format!(
                            "Source: {} | Spread: {} ETH | Vol: {} ETH",
                            st.source,
                            st.instant_flip_spread_eth
                                .map(|v| format!("{v:.4}"))
                                .unwrap_or_else(|| "--".to_string()),
                            st.total_volume_eth
                                .map(|v| format!("{v:.2}"))
                                .unwrap_or_else(|| "--".to_string()),
                        ))
                        .size(12)
                        .color(TEXT_SECONDARY),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(10)
                .width(Length::Fill)
                .style(elevated_card_style),
            );
        }

        market_col = market_col
            .push(
                row![
                    text_input("NFT Contract 0x", &self.list_contract_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ListContractChanged)
                        .width(Length::FillPortion(2)),
                    text_input(
                        "Seller Vault Wallet 0x (blank = first vault wallet)",
                        &self.list_wallet_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::ListWalletChanged)
                    .width(Length::FillPortion(2)),
                    text_input("Token ID", &self.list_token_id_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ListTokenIdChanged)
                        .width(Length::Fixed(100.0)),
                ]
                .spacing(10),
            )
            .push(
                row![
                    text("List Price (ETH):").size(12).color(TEXT_SECONDARY),
                    text_input("0.10", &self.list_price_eth_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ListPriceEthChanged)
                        .width(Length::Fixed(95.0)),
                    text("Mint Cost (ETH):").size(12).color(TEXT_SECONDARY),
                    text_input("optional", &self.list_mint_cost_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ListMintCostChanged)
                        .width(Length::Fixed(95.0)),
                    text("Royalty bps:").size(12).color(TEXT_SECONDARY),
                    text_input("0", &self.list_royalty_bps_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ListRoyaltyBpsChanged)
                        .width(Length::Fixed(70.0)),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            lucide::shield_check().size(13).color(TEXT_PRIMARY),
                            text("Sign Seaport (Dry-Run)").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(secondary_button_style)
                    .on_press(Message::RunSeaportList { live: false }),
                    button(
                        row![
                            lucide::zap()
                                .size(13)
                                .color(Color::from_rgb(0.98, 0.65, 0.65)),
                            text("Submit Live Listing").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(danger_button_style)
                    .on_press(Message::RunSeaportList { live: true }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );

        let market_card = container(market_col)
            .padding(18)
            .width(Length::Fill)
            .style(card_style);

        // 3. Metadata Reveal Watcher & Statistical / OpenRarity Ranker
        let mut rarity_col = column![
            row![
                lucide::sparkles().size(17).color(ACCENT_MINT_BRIGHT),
                text("Metadata Reveal Watcher & Statistical / OpenRarity Ranker")
                    .size(17)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text_input("NFT Contract 0x Address", &self.reveal_contract_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::RevealContractChanged)
                    .width(Length::FillPortion(3)),
                text_input("Sample ID", &self.reveal_token_id_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::RevealTokenIdChanged)
                    .width(Length::Fixed(90.0)),
                button(
                    row![
                        lucide::eye().size(13).color(ACCENT_MINT_BRIGHT),
                        text("Check Reveal").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(secondary_button_style)
                .on_press(Message::RunCheckReveal),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text("Rank Token Range:").size(12).color(TEXT_SECONDARY),
                text_input("1", &self.rarity_start_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::RarityStartChanged)
                    .width(Length::Fixed(80.0)),
                text("to").size(12).color(TEXT_MUTED),
                text_input("25", &self.rarity_end_input)
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::RarityEndChanged)
                    .width(Length::Fixed(80.0)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::award()
                            .size(13)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Rank Collection Rarity").size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(primary_button_style)
                .on_press(Message::RunRarityRank),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        if let Some(snap) = &self.last_reveal {
            let rev_color = if snap.looks_revealed {
                ACCENT_MINT_BRIGHT
            } else {
                SEMANTIC_AMBER
            };
            rarity_col = rarity_col.push(
                container(
                    row![
                        container(
                            text(if snap.looks_revealed {
                                "REVEALED"
                            } else {
                                "UNREVEALED"
                            })
                            .size(10)
                            .color(rev_color)
                        )
                        .padding([2, 8])
                        .style(status_pill_style(rev_color)),
                        text(format!(
                            "{} | Traits: {} | URI: {}",
                            snap.reveal_reason, snap.trait_count, snap.token_uri
                        ))
                        .size(12)
                        .color(TEXT_SECONDARY),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(10)
                .width(Length::Fill)
                .style(elevated_card_style),
            );
        }

        if let Some(rep) = &self.last_rarity {
            for t in rep.top_tokens.iter().take(12) {
                let tier_color = match t.tier.as_str() {
                    "MYTHIC" | "LEGENDARY" => SEMANTIC_AMBER,
                    "EPIC" => ACCENT_MINT_BRIGHT,
                    "RARE" => SEMANTIC_BLUE,
                    _ => TEXT_SECONDARY,
                };
                let mut r = row![
                    text(format!("#{}", t.rank)).size(12).color(TEXT_PRIMARY),
                    text(format!("Token #{}", t.token_id))
                        .size(12)
                        .color(ACCENT_MINT_BRIGHT),
                    container(text(&t.tier).size(10).color(tier_color))
                        .padding([2, 6])
                        .style(status_pill_style(tier_color)),
                    text(format!(
                        "IC {:.2} · Stat {:.1} · {}",
                        t.openrarity_ic,
                        t.statistical_score,
                        t.rarest_trait.as_deref().unwrap_or("-")
                    ))
                    .size(11)
                    .color(TEXT_SECONDARY),
                    Space::new().width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if t.is_owned {
                    r = r.push(
                        container(text("OWNED").size(10).color(ACCENT_MINT_BRIGHT))
                            .padding([2, 6])
                            .style(status_pill_style(ACCENT_MINT)),
                    );
                }

                rarity_col = rarity_col.push(
                    container(r)
                        .padding(8)
                        .width(Length::Fill)
                        .style(elevated_card_style),
                );
            }
        }

        rarity_col = rarity_col.push(
            container(text(&self.post_mint_output).size(12).color(TEXT_SECONDARY))
                .padding(12)
                .width(Length::Fill)
                .style(elevated_card_style),
        );

        let rarity_card = container(rarity_col)
            .padding(18)
            .width(Length::Fill)
            .style(card_style);

        column![approval_card, sweep_card, market_card, rarity_card]
            .spacing(18)
            .into()
    }

    fn view_vault(&self) -> Element<'_, Message> {
        let unlock_bar = container(
            column![
                row![
                    text_input("Vault Master Password", &self.vault_password)
                        .secure(true)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::VaultPasswordChanged)
                        .width(Length::Fill),
                    button(
                        row![
                            lucide::lock_open()
                                .size(14)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Unlock / Create").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(primary_button_style)
                    .on_press(Message::UnlockVault),
                    button(
                        row![
                            lucide::lock().size(14).color(TEXT_PRIMARY),
                            text("Lock").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(secondary_button_style)
                    .on_press(Message::LockVault),
                    button(
                        row![
                            lucide::refresh_cw().size(14).color(TEXT_PRIMARY),
                            text("Balances").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(secondary_button_style)
                    .on_press(Message::RefreshBalances),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                self.view_remember_password_row(),
            ]
            .spacing(10),
        )
        .padding(16)
        .style(card_style);

        let hd_row = container(
            row![
                text_input("Count", &self.hd_count)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::HdCountChanged)
                    .width(Length::Fixed(80.0)),
                text_input("Group", &self.hd_group)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::HdGroupChanged)
                    .width(Length::Fixed(180.0)),
                button(
                    row![
                        lucide::sparkles()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Generate HD Wallets (BIP-39/44)").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 16])
                .style(primary_button_style)
                .on_press(Message::DeriveHdWallets),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(16)
        .style(card_style);

        let import_row = container(
            row![
                text_input("0x Private Key (64 hex chars)", &self.import_key_hex)
                    .secure(!self.show_import_key)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::ImportKeyHexChanged)
                    .width(Length::Fill),
                button(
                    row![
                        if self.show_import_key {
                            lucide::eye_off().size(14).color(TEXT_PRIMARY)
                        } else {
                            lucide::eye().size(14).color(TEXT_PRIMARY)
                        },
                        text(if self.show_import_key { "Hide" } else { "Show" }).size(13),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([9, 12])
                .style(secondary_button_style)
                .on_press(Message::ToggleImportKeyVisibility),
                text_input("Label", &self.import_key_label)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::ImportKeyLabelChanged)
                    .width(Length::Fixed(160.0)),
                button(
                    row![
                        lucide::key_round()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Import Key").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 14])
                .style(primary_button_style)
                .on_press(Message::ImportPrivateKey),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(16)
        .style(card_style);

        let mut wlist = column![
            row![
                lucide::wallet().size(16).color(TEXT_SECONDARY),
                text(format!("Vault Wallets ({})", self.wallets.len()))
                    .size(16)
                    .color(TEXT_PRIMARY),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        for w in &self.wallets {
            let bal_str = self
                .balances
                .iter()
                .find(|b| b.address.eq_ignore_ascii_case(&w.address))
                .map(|b| format!("{} ETH", b.balance_eth))
                .unwrap_or_else(|| "--".to_string());
            let addr_lc = w.address.to_ascii_lowercase();
            let revealed_pk = self.revealed_keys.get(&addr_lc);

            let top_row = row![
                text(&w.address).size(13).color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                container(text(&w.group_name).size(11).color(ACCENT_MINT_BRIGHT))
                    .padding([2, 8])
                    .style(status_pill_style(ACCENT_MINT)),
                text(format!("{}  ·  {}", w.label, bal_str))
                    .size(13)
                    .color(TEXT_SECONDARY),
                button(
                    row![
                        lucide::copy().size(13).color(TEXT_PRIMARY),
                        text("Copy Addr").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(secondary_button_style)
                .on_press(Message::CopyToClipboard(w.label.clone(), w.address.clone())),
                button(
                    row![
                        if revealed_pk.is_some() {
                            lucide::eye_off()
                                .size(13)
                                .color(Color::from_rgb(0.98, 0.65, 0.65))
                        } else {
                            lucide::eye().size(13).color(TEXT_PRIMARY)
                        },
                        text(if revealed_pk.is_some() {
                            "Hide Key"
                        } else {
                            "Preview Key"
                        })
                        .size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(if revealed_pk.is_some() {
                    danger_button_style
                } else {
                    secondary_button_style
                })
                .on_press(Message::ToggleRevealKey(w.address.clone())),
                if self
                    .confirm_delete_wallet
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&w.address))
                {
                    row![
                        button(
                            row![
                                lucide::trash()
                                    .size(12)
                                    .color(Color::from_rgb(0.98, 0.65, 0.65)),
                                text("Confirm").size(12),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 10])
                        .style(danger_button_style)
                        .on_press(Message::ConfirmDeleteWallet(w.address.clone())),
                        button(text("Cancel").size(12))
                            .padding([6, 8])
                            .style(secondary_button_style)
                            .on_press(Message::CancelDeleteWallet),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                } else {
                    row![
                        button(
                            row![
                                lucide::trash().size(13).color(TEXT_SECONDARY),
                                text("Delete").size(12),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 10])
                        .style(secondary_button_style)
                        .on_press(Message::RequestDeleteWallet(w.address.clone())),
                    ]
                },
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            let mut card_col = column![top_row].spacing(10);
            if let Some(pk_hex) = revealed_pk {
                card_col = card_col.push(
                    container(
                        row![
                            lucide::key_round().size(13).color(SEMANTIC_AMBER),
                            text(pk_hex).size(12).color(SEMANTIC_AMBER),
                            Space::new().width(Length::Fill),
                            button(
                                row![
                                    lucide::copy()
                                        .size(12)
                                        .color(Color::from_rgb(0.02, 0.08, 0.06)),
                                    text("Copy Key").size(12),
                                ]
                                .spacing(5)
                                .align_y(Alignment::Center),
                            )
                            .padding([5, 10])
                            .style(primary_button_style)
                            .on_press(Message::CopyToClipboard(
                                format!("{} private key", w.label),
                                pk_hex.clone(),
                            )),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(alert_card_style(SEMANTIC_AMBER)),
                );
            }

            wlist = wlist.push(
                container(card_col)
                    .padding(14)
                    .width(Length::Fill)
                    .style(card_style),
            );
        }

        let mut body = column![unlock_bar, hd_row].spacing(16);

        if let Some(ref phrase) = self.last_generated_mnemonic {
            body = body.push(
                container(
                    column![
                        row![
                            lucide::triangle_alert().size(16).color(SEMANTIC_AMBER),
                            text("Backup Mnemonic — Write Down Offline (Shown Once)")
                                .size(14)
                                .color(SEMANTIC_AMBER),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        text(phrase).size(14).color(TEXT_PRIMARY),
                        row![
                            button(
                                row![
                                    lucide::copy()
                                        .size(13)
                                        .color(Color::from_rgb(0.02, 0.08, 0.06)),
                                    text("Copy Mnemonic").size(12),
                                ]
                                .spacing(5)
                                .align_y(Alignment::Center),
                            )
                            .padding([7, 12])
                            .style(primary_button_style)
                            .on_press(Message::CopyToClipboard(
                                "mnemonic phrase".to_string(),
                                phrase.clone(),
                            )),
                            button("I Have Backed Up — Hide")
                                .padding([7, 12])
                                .style(secondary_button_style)
                                .on_press(Message::ClearMnemonic),
                        ]
                        .spacing(10),
                    ]
                    .spacing(10),
                )
                .padding(16)
                .width(Length::Fill)
                .style(alert_card_style(SEMANTIC_AMBER)),
            );
        }

        let fund_ops_card = container(
            column![
                row![
                    lucide::send().size(16).color(SEMANTIC_BLUE),
                    text("Fund Operations — Disperse & Sweep ETH")
                        .size(16)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    text(if self.settings.safety.allow_live_execution {
                        "Mode: LIVE"
                    } else {
                        "Mode: DRY-RUN SAFE"
                    })
                    .size(12)
                    .color(if self.settings.safety.allow_live_execution {
                        SEMANTIC_RED
                    } else {
                        SEMANTIC_BLUE
                    }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input("From Wallet 0x...", &self.disperse_from)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::DisperseFromChanged)
                        .width(Length::Fill),
                    text_input("Target Group", &self.disperse_group)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::DisperseGroupChanged)
                        .width(Length::Fixed(130.0)),
                    text_input("ETH Each", &self.disperse_amount_eth)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::DisperseAmountChanged)
                        .width(Length::Fixed(100.0)),
                    button(
                        row![
                            lucide::arrow_up_right()
                                .size(13)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Disperse ETH").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(primary_button_style)
                    .on_press(Message::RunDisperseEth),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input("Source Group", &self.sweep_group)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::SweepGroupChanged)
                        .width(Length::Fixed(150.0)),
                    text_input("Destination Vault 0x...", &self.sweep_dest)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::SweepDestChanged)
                        .width(Length::Fill),
                    button(
                        row![
                            lucide::arrow_down_left().size(13).color(TEXT_PRIMARY),
                            text("Sweep ETH").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(secondary_button_style)
                    .on_press(Message::RunSweepEth),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .style(card_style);

        let evm_slugs: Vec<String> = self
            .chains
            .iter()
            .filter(|c| c.family == ChainFamily::Evm)
            .map(|c| c.slug.clone())
            .collect();
        let bridge_card = container(
            column![
                row![
                    lucide::globe().size(16).color(SEMANTIC_BLUE),
                    text("Cross-Chain Relay Auto-Bridge & Gas Refuel (api.relay.link)")
                        .size(16)
                        .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text("From:").size(12).color(TEXT_SECONDARY),
                    pick_list(
                        evm_slugs.clone(),
                        Some(self.bridge_from_chain.clone()),
                        Message::BridgeFromChainSelected,
                    ),
                    text("To:").size(12).color(TEXT_SECONDARY),
                    pick_list(
                        evm_slugs,
                        Some(self.bridge_to_chain.clone()),
                        Message::BridgeToChainSelected,
                    ),
                    text_input(
                        "Vault Wallet 0x (blank = first wallet)",
                        &self.bridge_wallet_input
                    )
                    .style(input_style)
                    .padding(8)
                    .on_input(Message::BridgeWalletChanged)
                    .width(Length::Fill),
                    text_input("ETH", &self.bridge_amount_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::BridgeAmountChanged)
                        .width(Length::Fixed(84.0)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    button(
                        row![
                            lucide::search().size(13).color(TEXT_PRIMARY),
                            text("Get Relay Quote").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(secondary_button_style)
                    .on_press(Message::RunBridgeQuote),
                    button(
                        row![
                            lucide::shield_check().size(13).color(TEXT_PRIMARY),
                            text("Simulate Bridge").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(secondary_button_style)
                    .on_press(Message::RunBridgeExecute { live: false }),
                    button(
                        row![
                            lucide::zap()
                                .size(13)
                                .color(Color::from_rgb(0.98, 0.65, 0.65)),
                            text("Execute Live Bridge").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(danger_button_style)
                    .on_press(Message::RunBridgeExecute { live: true }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                container(text(&self.bridge_output).size(12).color(TEXT_SECONDARY))
                    .padding(10)
                    .width(Length::Fill)
                    .style(elevated_card_style),
            ]
            .spacing(10),
        )
        .padding(16)
        .style(card_style);

        body.push(import_row)
            .push(fund_ops_card)
            .push(bridge_card)
            .push(wlist)
            .into()
    }

    fn view_settings(&self) -> Element<'_, Message> {
        let safety_card = container(
            column![
                row![
                    lucide::shield_check().size(16).color(ACCENT_MINT_BRIGHT),
                    text("AI-Agent & Execution Safety Guardrails")
                        .size(16)
                        .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text("Max Price (wei)")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input("wei", &self.safety_max_price)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::SafetyMaxPriceChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Max Total Spend (wei)")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input("wei", &self.safety_max_total)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::SafetyMaxTotalChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Max Fee (gwei)")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input("gwei", &self.safety_max_fee_gwei)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::SafetyMaxFeeGweiChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                toggler(self.settings.safety.require_simulation)
                    .label("Require pre-flight eth_call simulation before broadcast")
                    .style(mint_toggler_style(false))
                    .on_toggle(Message::SafetyRequireSimToggled),
                toggler(self.settings.safety.allow_live_execution)
                    .label("Allow LIVE on-chain transaction broadcast (off = Dry-Run Safe)")
                    .style(mint_toggler_style(true))
                    .on_toggle(Message::SafetyAllowLiveToggled),
                toggler(self.auto_sweep_enabled)
                    .label("Auto-Sweep minted NFTs to vault when tx confirms")
                    .style(mint_toggler_style(false))
                    .on_toggle(Message::AutoSweepToggled),
                text_input(
                    "Auto-Sweep destination vault 0x... (optional)",
                    &self.auto_sweep_dest_input,
                )
                .style(input_style)
                .padding(8)
                .on_input(Message::AutoSweepDestChanged)
                .width(Length::Fill),
                button(
                    row![
                        lucide::save()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Save Safety & API Settings").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 16])
                .style(primary_button_style)
                .on_press(Message::SaveSettings),
            ]
            .spacing(12),
        )
        .padding(20)
        .style(card_style);

        let api_keys_card = container(
            column![
                row![
                    lucide::key_round().size(16).color(SEMANTIC_BLUE),
                    text("Analyzer API Keys (Optional — OpenSea v2 / Etherscan v2 / Reservoir)")
                        .size(16)
                        .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Direct on-chain SeaDrop, Sourcify, and Blockscout work without keys. Add keys to unlock OpenSea /api/v2/drops/{slug} and Etherscan v2 verified ABIs across 50+ chains.")
                    .size(12)
                    .color(TEXT_MUTED),
                row![
                    text("OpenSea API Key")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "optional (or OPENSEA_API_KEY env)",
                        &self.opensea_api_key_input
                    )
                    .secure(true)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::OpenSeaApiKeyChanged)
                    .width(Length::Fill),
                    button(
                        row![
                            lucide::key_round()
                                .size(12)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text(if self.requesting_free_os_key {
                                "Requesting..."
                            } else {
                                "Get Free Key"
                            })
                            .size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .style(primary_button_style)
                    .on_press(Message::RequestFreeOpenSeaKey),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Etherscan V2 Key")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "optional (or ETHERSCAN_API_KEY env)",
                        &self.etherscan_api_key_input
                    )
                    .secure(true)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::EtherscanApiKeyChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Reservoir API Key")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "optional (or RESERVOIR_API_KEY env)",
                        &self.reservoir_api_key_input
                    )
                    .secure(true)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::ReservoirApiKeyChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                button(
                    row![
                        lucide::save()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Save Safety & API Settings").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 16])
                .style(primary_button_style)
                .on_press(Message::SaveSettings),
            ]
            .spacing(12),
        )
        .padding(20)
        .style(card_style);

        let active_provider = RpcProviderPreset::from_label(&self.rpc_provider_choice);
        let active_provider_saved = self
            .rpc_provider_keys
            .get(active_provider.slug())
            .is_some_and(|k| !k.trim().is_empty());

        let mut provider_pills = row![].spacing(6).align_y(Alignment::Center);
        for &p in RpcProviderPreset::all() {
            let is_selected = p == active_provider;
            let is_saved = self
                .rpc_provider_keys
                .get(p.slug())
                .is_some_and(|k| !k.trim().is_empty());
            let label = if is_saved {
                format!("{} ✓", p.label())
            } else {
                p.label().to_string()
            };
            provider_pills = provider_pills.push(
                button(
                    text(label)
                        .size(11)
                        .color(if is_selected {
                            Color::from_rgb(0.02, 0.08, 0.06)
                        } else if is_saved {
                            ACCENT_MINT_BRIGHT
                        } else {
                            TEXT_SECONDARY
                        })
                        .wrapping(iced::widget::text::Wrapping::None),
                )
                .padding([4, 9])
                .style(segment_button_style(is_selected))
                .on_press(Message::RpcProviderSelected(p.label().to_string())),
            );
        }

        let placeholder = if active_provider_saved {
            format!("{} API key saved", active_provider.label())
        } else {
            format!("Paste {} API key...", active_provider.label())
        };

        let mut provider_input_row = row![
            pick_list(
                vec![
                    "Alchemy".to_string(),
                    "Infura".to_string(),
                    "dRPC".to_string(),
                    "Helius (Solana)".to_string(),
                ],
                Some(self.rpc_provider_choice.clone()),
                Message::RpcProviderSelected,
            )
            .width(Length::Fixed(156.0))
            .padding([8, 10])
            .text_size(12)
            .style(pick_list_style)
            .menu_style(pick_menu_style),
            text_input(&placeholder, &self.rpc_provider_key_input)
                .secure(!self.rpc_provider_show_key)
                .style(input_style)
                .padding(9)
                .on_input(Message::RpcProviderKeyChanged)
                .width(Length::Fill),
            button(if self.rpc_provider_show_key {
                lucide::eye_off().size(13).color(TEXT_PRIMARY)
            } else {
                lucide::eye().size(13).color(TEXT_PRIMARY)
            })
            .padding([9, 10])
            .style(secondary_button_style)
            .on_press(Message::RpcProviderToggleShowKey),
            button(
                row![
                    lucide::zap()
                        .size(13)
                        .color(Color::from_rgb(0.02, 0.08, 0.06)),
                    text(if active_provider_saved {
                        "Update Key"
                    } else {
                        "Apply All Chains"
                    })
                    .size(12),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([9, 14])
            .style(primary_button_style)
            .on_press(Message::ApplyRpcProvider),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if active_provider_saved {
            provider_input_row = provider_input_row.push(
                button(
                    row![
                        lucide::trash()
                            .size(12)
                            .color(Color::from_rgb(0.98, 0.65, 0.65)),
                        text("Remove").size(12),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([9, 12])
                .style(danger_button_style)
                .on_press(Message::RemoveRpcProvider),
            );
        }

        let quick_provider_box = container(
            column![
                row![
                    lucide::zap().size(13).color(ACCENT_MINT_BRIGHT),
                    text("Quick-Configure RPC Provider (1-Click Multi-Chain)")
                        .size(13)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    provider_pills,
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                provider_input_row,
                text("Each provider stores its own API key separately — switching providers only shows that provider's saved key. QuickNode uses per-chain URLs (use manual Add RPC below).")
                    .size(11)
                    .color(TEXT_MUTED),
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fill)
        .style(elevated_card_style);

        let mut rpc_col = column![
            row![
                lucide::server().size(16).color(ACCENT_MINT_BRIGHT),
                text("Multi-Chain RPC Pool").size(16).color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::activity().size(14).color(TEXT_PRIMARY),
                        text("Benchmark Active Chain").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .style(secondary_button_style)
                .on_press(Message::BenchmarkRpcs),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            quick_provider_box,
            row![
                text_input("Label", &self.new_rpc_label)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::NewRpcLabelChanged)
                    .width(Length::Fixed(150.0)),
                text_input("HTTP URL", &self.new_rpc_http)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::NewRpcHttpChanged)
                    .width(Length::Fill),
                text_input("WS URL (optional)", &self.new_rpc_ws)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::NewRpcWsChanged)
                    .width(Length::Fill),
                button(
                    row![
                        lucide::plus()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Add RPC").size(13),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([9, 14])
                .style(primary_button_style)
                .on_press(Message::AddRpc),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        for h in &self.rpc_health {
            rpc_col = rpc_col.push(latency_bar(
                h.label.clone(),
                h.latency_ms,
                h.healthy,
                h.block_number,
            ));
        }
        for r in self
            .rpcs
            .iter()
            .filter(|r| r.chain_id == self.current_chain_id())
        {
            let ws_tag = if r.ws_url.is_some() { " + WS" } else { "" };
            rpc_col = rpc_col.push(
                row![
                    container(text(format!("P{}", r.priority)).size(10).color(
                        if r.priority <= 5 {
                            ACCENT_MINT_BRIGHT
                        } else {
                            TEXT_SECONDARY
                        }
                    ),)
                    .padding([3, 7])
                    .style(status_pill_style(if r.priority <= 5 {
                        ACCENT_MINT_BRIGHT
                    } else {
                        TEXT_SECONDARY
                    })),
                    container(latency_bar(
                        format!("{} ({}){ws_tag}", r.label, mask_rpc_url(&r.http_url)),
                        r.last_latency_ms,
                        r.enabled,
                        None,
                    ))
                    .width(Length::Fill),
                    button(
                        lucide::trash()
                            .size(12)
                            .color(Color::from_rgb(0.98, 0.65, 0.65))
                    )
                    .padding([6, 8])
                    .style(danger_button_style)
                    .on_press(Message::DeleteRpc(r.id)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        let rpc_card = container(rpc_col).padding(20).style(card_style);

        let total_chains = self.chains.len();
        let mainnet_count = self.chains.iter().filter(|c| !c.is_testnet).count();
        let testnet_count = total_chains.saturating_sub(mainnet_count);

        let filter_btn = |label: String, key: &'static str| {
            let active = self.chain_filter == key;
            button(
                text(label)
                    .size(11)
                    .color(if active {
                        Color::from_rgb(0.02, 0.08, 0.06)
                    } else {
                        TEXT_SECONDARY
                    })
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .padding([5, 10])
            .style(segment_button_style(active))
            .on_press(Message::ChainFilterSelected(key.to_string()))
        };

        let filter_shell = container(
            row![
                filter_btn(format!("All ({total_chains})"), "All"),
                filter_btn(format!("Mainnet ({mainnet_count})"), "Mainnet"),
                filter_btn(format!("Testnet ({testnet_count})"), "Testnet"),
            ]
            .spacing(2),
        )
        .padding(3)
        .style(segmented_shell_style);

        let custom_chain_form = container(
            column![
                row![
                    lucide::plus().size(13).color(ACCENT_MINT_BRIGHT),
                    text("Add / Edit Custom Network")
                        .size(13)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    text("Changes apply when you click Save Chain")
                        .size(11)
                        .color(TEXT_MUTED),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    text_input("Slug (e.g. berachain)", &self.chain_slug_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainSlugChanged)
                        .width(Length::Fixed(160.0)),
                    text_input("Display Name", &self.chain_name_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainNameChanged)
                        .width(Length::Fill),
                    text_input("Chain ID", &self.chain_id_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainIdChanged)
                        .width(Length::Fixed(110.0)),
                    text_input("Symbol", &self.chain_symbol_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainSymbolChanged)
                        .width(Length::Fixed(80.0)),
                    pick_list(
                        vec![
                            "EVM".to_string(),
                            "Solana".to_string(),
                            "Bitcoin Ordinals".to_string(),
                        ],
                        Some(self.chain_family_input.clone()),
                        Message::ChainFamilySelected,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text_input("Default RPC URL", &self.chain_rpc_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainRpcChanged)
                        .width(Length::Fill),
                    text_input("WS URL (optional)", &self.chain_ws_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainWsChanged)
                        .width(Length::Fill),
                    text_input("Explorer URL", &self.chain_explorer_input)
                        .style(input_style)
                        .padding(8)
                        .on_input(Message::ChainExplorerChanged)
                        .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    toggler(self.chain_is_testnet_input)
                        .label("Mark this network as Testnet (form above)")
                        .size(16)
                        .text_size(12)
                        .style(mint_toggler_style(false))
                        .on_toggle(Message::ChainTestnetToggled),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            lucide::save()
                                .size(13)
                                .color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text("Save Chain").size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 14])
                    .style(primary_button_style)
                    .on_press(Message::SaveCustomChain),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fill)
        .style(elevated_card_style);

        let mut chains_col = column![
            row![
                lucide::globe().size(16).color(ACCENT_MINT_BRIGHT),
                text(format!("Blockchain Networks ({total_chains})"))
                    .size(16)
                    .color(TEXT_PRIMARY),
                Space::new().width(Length::Fill),
                filter_shell,
                button(
                    row![
                        lucide::rotate_ccw().size(13).color(TEXT_PRIMARY),
                        text("Reset Defaults").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(secondary_button_style)
                .on_press(Message::ResetChains),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            custom_chain_form,
        ]
        .spacing(10);

        for c in self
            .chains
            .iter()
            .filter(|c| match self.chain_filter.as_str() {
                "Mainnet" => !c.is_testnet,
                "Testnet" => c.is_testnet,
                _ => true,
            })
        {
            let net_color = if c.is_testnet {
                SEMANTIC_AMBER
            } else {
                ACCENT_MINT_BRIGHT
            };
            let is_active = c.slug == self.selected_chain_slug;
            let use_control: Element<'_, Message> = if is_active {
                container(text("Active").size(11).color(ACCENT_MINT_BRIGHT))
                    .padding([4, 10])
                    .style(status_pill_style(ACCENT_MINT_BRIGHT))
                    .into()
            } else {
                button(text("Use").size(12))
                    .padding([5, 10])
                    .style(secondary_button_style)
                    .on_press(Message::SelectChain(c.slug.clone()))
                    .into()
            };

            chains_col = chains_col.push(
                container(
                    row![
                        column![
                            row![
                                text(&c.name).size(13).color(TEXT_PRIMARY),
                                container(
                                    text(if c.is_testnet { "Testnet" } else { "Mainnet" })
                                        .size(10)
                                        .color(net_color)
                                )
                                .padding([2, 6])
                                .style(status_pill_style(net_color)),
                                container(text(c.family.to_string()).size(10).color(SEMANTIC_BLUE))
                                    .padding([2, 6])
                                    .style(status_pill_style(SEMANTIC_BLUE)),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            text(format!(
                                "slug={}  ·  id={}  ·  {}  ·  {}",
                                c.slug, c.chain_id, c.native_symbol, c.default_rpc_url
                            ))
                            .size(11)
                            .color(TEXT_MUTED),
                        ]
                        .spacing(3),
                        Space::new().width(Length::Fill),
                        use_control,
                        button(
                            row![
                                lucide::pencil().size(12).color(TEXT_PRIMARY),
                                text("Edit").size(12),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 10])
                        .style(secondary_button_style)
                        .on_press(Message::EditChain(c.slug.clone())),
                        button(
                            row![
                                lucide::trash()
                                    .size(12)
                                    .color(Color::from_rgb(0.98, 0.65, 0.65)),
                                text("Delete").size(12),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 10])
                        .style(danger_button_style)
                        .on_press(Message::DeleteChain(c.slug.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([10, 12])
                .width(Length::Fill)
                .style(elevated_card_style),
            );
        }

        let chains_card = container(chains_col).padding(20).style(card_style);

        let webhooks_card = container(
            column![
                row![
                    lucide::bell().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Mint Result Notifications (Discord Webhook & Telegram Bot)")
                        .size(16)
                        .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            lucide::send().size(13).color(TEXT_PRIMARY),
                            text("Test Webhook").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(secondary_button_style)
                    .on_press(Message::TestWebhooks),
                    button(
                        row![
                            if self.tg_bot_shutdown.is_some() {
                                lucide::pause()
                                    .size(13)
                                    .color(Color::from_rgb(0.98, 0.65, 0.65))
                            } else {
                                lucide::play()
                                    .size(13)
                                    .color(Color::from_rgb(0.02, 0.08, 0.06))
                            },
                            text(if self.tg_bot_shutdown.is_some() {
                                "Stop Telegram Remote Bot"
                            } else {
                                "Start Telegram Remote Bot"
                            })
                            .size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(if self.tg_bot_shutdown.is_some() {
                        danger_button_style
                    } else {
                        primary_button_style
                    })
                    .on_press(Message::ToggleTelegramBot),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text("Discord Webhook")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "https://discord.com/api/webhooks/...",
                        &self.discord_webhook_input
                    )
                    .secure(true)
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::DiscordWebhookChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Telegram Bot Token")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input("123456:ABC-DEF...", &self.telegram_token_input)
                        .secure(true)
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::TelegramTokenChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Telegram Chat ID")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "-1001234567890 or user chat ID",
                        &self.telegram_chat_id_input
                    )
                    .style(input_style)
                    .padding(9)
                    .on_input(Message::TelegramChatIdChanged),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                button(
                    row![
                        lucide::save()
                            .size(14)
                            .color(Color::from_rgb(0.02, 0.08, 0.06)),
                        text("Save Safety, API & Webhook Settings").size(13),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 16])
                .style(primary_button_style)
                .on_press(Message::SaveSettings),
            ]
            .spacing(10),
        )
        .padding(20)
        .style(card_style);

        let update_card = {
            let mut ucol = column![
                row![
                    lucide::refresh_cw().size(16).color(ACCENT_MINT_BRIGHT),
                    text(format!(
                        "Guide, UI Mode & GitHub Updates (Current: v{})",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(16)
                    .color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    button(
                        row![
                            lucide::file_check().size(13).color(TEXT_PRIMARY),
                            text("Open Guide & Tutorial").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 12])
                    .style(secondary_button_style)
                    .on_press(Message::ToggleGuide(true)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Simple Mode is designed for beginners (4-step wizard). Pro Mode unlocks all 8 advanced tabs.")
                    .size(12)
                    .color(TEXT_MUTED),
                toggler(self.simple_mode)
                    .label("Use Simple Mode (Recommended for Beginners)")
                    .style(mint_toggler_style(false))
                    .on_toggle(Message::ToggleSimpleMode),
                row![
                    text("GitHub Repo")
                        .size(13)
                        .color(TEXT_SECONDARY)
                        .width(Length::Fixed(180.0)),
                    text_input(
                        "owner/repo (default: masterputra169/MasterMint)",
                        &self.github_repo_input,
                    )
                        .style(input_style)
                        .padding(9)
                        .on_input(Message::GithubRepoChanged)
                        .width(Length::Fill),
                    button(
                        row![
                            lucide::refresh_cw().size(13).color(Color::from_rgb(0.02, 0.08, 0.06)),
                            text(if self.checking_update {
                                "Checking..."
                            } else {
                                "Check GitHub Updates"
                            })
                            .size(12),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 14])
                    .style(primary_button_style)
                    .on_press(Message::CheckGithubUpdate),
                    button(
                        row![
                            lucide::save().size(13).color(TEXT_PRIMARY),
                            text("Save").size(12),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([9, 12])
                    .style(secondary_button_style)
                    .on_press(Message::SaveSettings),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10);

            if let Some(status) = &self.update_status {
                let badge_color = if status.update_available {
                    SEMANTIC_AMBER
                } else if status.latest_version.is_some() {
                    ACCENT_MINT_BRIGHT
                } else {
                    SEMANTIC_BLUE
                };
                let mut status_row = row![
                    text(&status.status_message).size(12).color(badge_color),
                    Space::new().width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if status.update_available {
                    status_row = status_row.push(
                        button(
                            row![
                                lucide::download()
                                    .size(12)
                                    .color(Color::from_rgb(0.02, 0.08, 0.06)),
                                text(if self.downloading_update {
                                    "Verifying..."
                                } else {
                                    "Download & Verify SHA-256"
                                })
                                .size(11),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 10])
                        .style(primary_button_style)
                        .on_press(Message::DownloadVerifiedUpdate),
                    );
                }

                if let Some(url) = &status.release_url {
                    status_row = status_row.push(
                        button(
                            row![
                                lucide::external_link().size(12).color(TEXT_PRIMARY),
                                text("Open GitHub Releases").size(11),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([5, 10])
                        .style(secondary_button_style)
                        .on_press(Message::OpenExternalUrl(url.clone())),
                    );
                }

                let mut box_col = column![status_row].spacing(6);
                if let Some(dl) = &self.downloaded_update {
                    box_col = box_col.push(
                        text(format!(
                            "Verified download: {}  (SHA-256: {})",
                            dl.file_path, dl.sha256_hex
                        ))
                        .size(11)
                        .color(ACCENT_MINT_BRIGHT),
                    );
                }
                if let Some(notes) = &status.release_notes {
                    box_col = box_col.push(text(notes).size(11).color(TEXT_SECONDARY));
                }

                ucol = ucol.push(
                    container(box_col)
                        .padding(10)
                        .width(Length::Fill)
                        .style(alert_card_style(badge_color)),
                );
            } else {
                ucol = ucol.push(
                    text("Checks the latest published release from GitHub Releases (default: masterputra169/MasterMint).")
                        .size(11)
                        .color(TEXT_MUTED),
                );
            }

            container(ucol).padding(20).style(card_style)
        };

        column![
            update_card,
            chains_card,
            safety_card,
            webhooks_card,
            api_keys_card,
            rpc_card
        ]
        .spacing(16)
        .into()
    }

    fn chain_display_name(&self, chain_id: u64) -> String {
        self.chains
            .iter()
            .find(|c| c.chain_id == chain_id)
            .map(|c| c.name.clone())
            .or_else(|| ChainRegistry::by_id(chain_id).map(|c| c.name))
            .unwrap_or_else(|| format!("Chain {chain_id}"))
    }

    fn view_nft_preview_card(&self) -> Option<Element<'_, Message>> {
        if self.loading_nft_preview {
            return Some(
                container(
                    row![
                        Spinner::new()
                            .width(Length::Fixed(18.0))
                            .height(Length::Fixed(18.0)),
                        text("Fetching on-chain metadata & artwork preview...")
                            .size(13)
                            .color(TEXT_SECONDARY),
                        Space::new().width(Length::Fill),
                        button("Close")
                            .padding([5, 10])
                            .style(secondary_button_style)
                            .on_press(Message::CloseNftPreview),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(18)
                .width(Length::Fill)
                .style(card_style)
                .into(),
            );
        }

        if let Some(err) = &self.nft_preview_error {
            return Some(
                container(
                    row![
                        lucide::circle_alert().size(16).color(SEMANTIC_RED),
                        text(format!("Could not load NFT preview: {err}"))
                            .size(13)
                            .color(SEMANTIC_RED),
                        Space::new().width(Length::Fill),
                        button("Close")
                            .padding([5, 10])
                            .style(secondary_button_style)
                            .on_press(Message::CloseNftPreview),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding(18)
                .width(Length::Fill)
                .style(alert_card_style(SEMANTIC_RED))
                .into(),
            );
        }

        let preview = self.active_nft_preview.as_ref()?;
        let media: Element<'_, Message> = if let Some(bytes) = &preview.image_bytes {
            if preview.is_svg {
                container(
                    svg(svg::Handle::from_memory(bytes.clone()))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(iced::ContentFit::Contain),
                )
                .width(Length::Fixed(210.0))
                .height(Length::Fixed(210.0))
                .padding(6)
                .style(elevated_card_style)
                .clip(true)
                .into()
            } else {
                container(
                    image(image::Handle::from_bytes(bytes.clone()))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(iced::ContentFit::Contain),
                )
                .width(Length::Fixed(210.0))
                .height(Length::Fixed(210.0))
                .padding(6)
                .style(elevated_card_style)
                .clip(true)
                .into()
            }
        } else {
            container(
                column![
                    lucide::image().size(34).color(TEXT_MUTED),
                    text("No image preview").size(12).color(TEXT_MUTED),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .width(Length::Fixed(210.0))
            .height(Length::Fixed(210.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(elevated_card_style)
            .into()
        };

        let title = preview
            .name
            .clone()
            .unwrap_or_else(|| format!("Token #{}", preview.token_id));
        let collection = preview
            .collection_name
            .clone()
            .unwrap_or_else(|| short_addr(&preview.nft_contract));

        let mut meta_col = column![
            row![
                container(
                    text(format!("#{}", preview.token_id))
                        .size(11)
                        .color(ACCENT_MINT_BRIGHT),
                )
                .padding([3, 8])
                .style(status_pill_style(ACCENT_MINT_BRIGHT)),
                container(
                    text(format!("{} · {}", preview.chain_name, preview.chain_id))
                        .size(11)
                        .color(SEMANTIC_BLUE),
                )
                .padding([3, 8])
                .style(status_pill_style(SEMANTIC_BLUE)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::x().size(13).color(TEXT_PRIMARY),
                        text("Close").size(12)
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(secondary_button_style)
                .on_press(Message::CloseNftPreview),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(title).size(20).color(TEXT_PRIMARY),
            text(format!(
                "Collection: {collection}  ·  Contract: {}",
                preview.nft_contract
            ))
            .size(12)
            .color(TEXT_SECONDARY),
        ]
        .spacing(8);

        if let Some(desc) = &preview.description {
            let trimmed = if desc.chars().count() > 260 {
                let s: String = desc.chars().take(260).collect();
                format!("{s}…")
            } else {
                desc.clone()
            };
            meta_col = meta_col.push(text(trimmed).size(12).color(TEXT_MUTED));
        }

        if !preview.attributes.is_empty() {
            let mut attr_row = row![].spacing(6);
            for (k, v) in preview.attributes.iter().take(12) {
                attr_row = attr_row.push(
                    container(
                        column![
                            text(k).size(10).color(TEXT_MUTED),
                            text(v).size(12).color(TEXT_PRIMARY),
                        ]
                        .spacing(2),
                    )
                    .padding([6, 10])
                    .style(elevated_card_style),
                );
            }
            meta_col = meta_col.push(attr_row.wrap());
        }

        let mut action_row = row![
            button(
                row![
                    lucide::external_link()
                        .size(12)
                        .color(Color::from_rgb(0.03, 0.09, 0.07)),
                    text("View NFT on Explorer").size(12),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([7, 12])
            .style(primary_button_style)
            .on_press(Message::OpenUrl(preview.explorer_nft_url.clone())),
            button(
                row![
                    lucide::receipt().size(12).color(TEXT_PRIMARY),
                    text("View Tx").size(12),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([7, 12])
            .style(secondary_button_style)
            .on_press(Message::OpenUrl(preview.explorer_tx_url.clone())),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if let Some(img_url) = &preview.image_url {
            action_row = action_row.push(
                button(
                    row![
                        lucide::image().size(12).color(TEXT_PRIMARY),
                        text("Open Image").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .style(secondary_button_style)
                .on_press(Message::OpenUrl(img_url.clone())),
            );
        }

        meta_col = meta_col.push(action_row);

        Some(
            container(
                row![media, meta_col.width(Length::Fill)]
                    .spacing(18)
                    .align_y(Alignment::Start),
            )
            .padding(18)
            .width(Length::Fill)
            .style(card_style)
            .into(),
        )
    }

    fn view_console(&self) -> Element<'_, Message> {
        let mut page = column![].spacing(16);

        if let Some(preview_card) = self.view_nft_preview_card() {
            page = page.push(preview_card);
        }

        if let Some(report) = &self.last_mint_report {
            let ok_cnt = report.outcomes.iter().filter(|o| o.error.is_none()).count();
            let fail_cnt = report.outcomes.len().saturating_sub(ok_cnt);
            let mode = if report.dry_run { "DRY-RUN" } else { "LIVE" };
            let mut res_col = column![
                row![
                    lucide::award().size(16).color(ACCENT_MINT_BRIGHT),
                    text(format!(
                        "Latest {mode} Mint Result — {ok_cnt} Success, {fail_cnt} Failed (Gas: {:.2} gwei)",
                        report.gas_quote.max_fee_gwei
                    ))
                    .size(16)
                    .color(TEXT_PRIMARY),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(8);

            for o in &report.outcomes {
                let is_ok = o.error.is_none();
                let color = if is_ok {
                    ACCENT_MINT_BRIGHT
                } else {
                    SEMANTIC_RED
                };
                let status_label = if is_ok {
                    if o.dry_run { "DRY-RUN OK" } else { "SUCCESS" }
                } else {
                    "FAILED"
                };
                let detail = if let Some(err) = &o.error {
                    humanize_revert_reason(err)
                } else if let Some(hash) = &o.tx_hash {
                    format!("Tx: {hash}")
                } else {
                    format!("Simulated OK (gas limit {})", o.gas_limit)
                };

                let mut r = row![
                    container(text(status_label).size(10).color(color))
                        .padding([2, 8])
                        .style(status_pill_style(color)),
                    text(&o.wallet).size(12).color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    text(detail).size(12).color(color),
                ]
                .spacing(10)
                .align_y(Alignment::Center);

                if let Some(hash) = &o.tx_hash {
                    r = r.push(
                        button(
                            row![
                                lucide::external_link().size(12).color(TEXT_PRIMARY),
                                text("Explorer").size(11),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 8])
                        .style(secondary_button_style)
                        .on_press(Message::OpenTxInExplorer(report.chain_id, hash.clone())),
                    );
                }

                res_col = res_col.push(
                    container(r)
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(elevated_card_style),
                );
            }

            page = page.push(
                container(res_col)
                    .padding(18)
                    .width(Length::Fill)
                    .style(card_style),
            );
        }

        let pending_count = self
            .txs
            .iter()
            .filter(|t| t.status == TxStatus::Pending)
            .count();
        let sync_label = if pending_count > 0 {
            format!("Live Sync · {pending_count} pending")
        } else {
            "Live Sync".to_string()
        };
        let sync_color = if pending_count > 0 {
            SEMANTIC_AMBER
        } else {
            ACCENT_MINT_BRIGHT
        };

        let mut tx_col = column![
            row![
                lucide::receipt().size(16).color(TEXT_SECONDARY),
                text("Transaction History & RBF Controls")
                    .size(16)
                    .color(TEXT_PRIMARY),
                container(
                    row![
                        container(Space::new().width(6).height(6)).style(dot_style(sync_color)),
                        text(sync_label).size(11).color(sync_color),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([3, 8])
                .style(status_pill_style(sync_color)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        lucide::download().size(12).color(TEXT_PRIMARY),
                        text("Export CSV").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(secondary_button_style)
                .on_press(Message::ExportTxCsv),
                button(
                    row![
                        lucide::refresh_cw().size(12).color(TEXT_PRIMARY),
                        text("Refresh").size(12),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(secondary_button_style)
                .on_press(Message::RefreshAll),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.txs.is_empty() {
            tx_col = tx_col.push(
                container(
                    text("No on-chain transactions recorded yet")
                        .size(13)
                        .color(TEXT_MUTED),
                )
                .padding(16)
                .width(Length::Fill)
                .style(card_style),
            );
        } else {
            for tx in &self.txs {
                let st_str = format!("{:?}", tx.status);
                let st_color = match tx.status {
                    TxStatus::Confirmed => ACCENT_MINT_BRIGHT,
                    TxStatus::Failed => SEMANTIC_RED,
                    _ => SEMANTIC_AMBER,
                };
                let chain_name = self.chain_display_name(tx.chain_id);
                let err_line = tx
                    .error_message
                    .as_deref()
                    .map(|e| format!("  ·  Reason: {}", humanize_revert_reason(e)))
                    .unwrap_or_default();

                let mut actions = row![].spacing(8).align_y(Alignment::Center);

                if tx.status == TxStatus::Confirmed && !tx.minted_token_ids.is_empty() {
                    if tx.minted_token_ids.len() == 1 {
                        let tid = tx.minted_token_ids[0].clone();
                        actions = actions.push(
                            button(
                                row![
                                    lucide::image()
                                        .size(12)
                                        .color(Color::from_rgb(0.03, 0.09, 0.07)),
                                    text("Preview NFT").size(12),
                                ]
                                .spacing(5)
                                .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(primary_button_style)
                            .on_press(Message::PreviewNft(
                                tx.chain_id,
                                tx.tx_hash.clone(),
                                tid,
                            )),
                        );
                    } else {
                        for tid in tx.minted_token_ids.iter().take(4) {
                            actions = actions.push(
                                button(
                                    row![
                                        lucide::image()
                                            .size(11)
                                            .color(Color::from_rgb(0.03, 0.09, 0.07)),
                                        text(format!("#{tid}")).size(11),
                                    ]
                                    .spacing(4)
                                    .align_y(Alignment::Center),
                                )
                                .padding([6, 8])
                                .style(primary_button_style)
                                .on_press(Message::PreviewNft(
                                    tx.chain_id,
                                    tx.tx_hash.clone(),
                                    tid.clone(),
                                )),
                            );
                        }
                    }
                }

                actions = actions.push(
                    button("Explorer")
                        .padding([6, 10])
                        .style(secondary_button_style)
                        .on_press(Message::OpenTxInExplorer(tx.chain_id, tx.tx_hash.clone())),
                );
                actions = actions.push(
                    button("Receipt")
                        .padding([6, 10])
                        .style(secondary_button_style)
                        .on_press(Message::CheckTxStatus(tx.chain_id, tx.tx_hash.clone())),
                );

                // RBF controls only apply to still-pending transactions.
                if tx.status == TxStatus::Pending {
                    actions = actions.push(
                        button("Speedup (RBF)")
                            .padding([6, 10])
                            .style(primary_button_style)
                            .on_press(Message::SpeedupTx(tx.tx_hash.clone())),
                    );
                    actions = actions.push(
                        button("Cancel (RBF)")
                            .padding([6, 10])
                            .style(danger_button_style)
                            .on_press(Message::CancelTx(tx.tx_hash.clone())),
                    );
                }

                tx_col = tx_col.push(
                    container(
                        row![
                            column![
                                row![
                                    container(text(st_str).size(10).color(st_color))
                                        .padding([2, 6])
                                        .style(status_pill_style(st_color)),
                                    text(&tx.tx_hash).size(13).color(TEXT_PRIMARY),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                text(format!(
                                    "{chain_name} ({})  ·  nonce {}  ·  tokens {:?}{err_line}",
                                    tx.chain_id, tx.nonce, tx.minted_token_ids
                                ))
                                .size(12)
                                .color(
                                    if tx.error_message.is_some() {
                                        SEMANTIC_RED
                                    } else {
                                        TEXT_SECONDARY
                                    }
                                ),
                            ]
                            .spacing(4),
                            Space::new().width(Length::Fill),
                            actions,
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(card_style),
                );
            }
        }

        let mut log_col = column![].spacing(4);
        for line in &self.logs {
            let color = if line.contains("ERROR") {
                SEMANTIC_RED
            } else if line.contains("WARN") {
                SEMANTIC_AMBER
            } else {
                TEXT_SECONDARY
            };
            log_col = log_col.push(text(line).size(12).color(color));
        }

        let log_card = container(
            column![
                row![
                    lucide::terminal().size(16).color(ACCENT_MINT_BRIGHT),
                    text("Engine Logs").size(16).color(TEXT_PRIMARY),
                    Space::new().width(Length::Fill),
                    button("Clear Logs")
                        .padding([5, 10])
                        .style(secondary_button_style)
                        .on_press(Message::ClearLogs),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                container(scrollable(log_col).style(scrollable_style))
                    .padding(12)
                    .width(Length::Fill)
                    .height(Length::Fixed(300.0))
                    .style(elevated_card_style),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(card_style);

        page.push(tx_col).push(log_card).into()
    }
}

fn testnet_faucet_url(chain_id: u64) -> Option<&'static str> {
    let url = match chain_id {
        11155111 => "https://www.alchemy.com/faucets/ethereum-sepolia",
        84532 => "https://www.alchemy.com/faucets/base-sepolia",
        421614 => "https://www.alchemy.com/faucets/arbitrum-sepolia",
        11155420 => "https://www.alchemy.com/faucets/optimism-sepolia",
        97 => "https://www.bnbchain.org/en/testnet-faucet",
        17000 => "https://cloud.google.com/application/web3/faucet/ethereum/holesky",
        560048 => "https://cloud.google.com/application/web3/faucet/ethereum/hoodi",
        80002 => "https://faucet.polygon.technology",
        43113 => "https://core.app/tools/testnet-faucet/?subnet=c&token=c",
        59141 => "https://www.alchemy.com/faucets/linea-sepolia",
        534351 => "https://www.alchemy.com/faucets/scroll-sepolia",
        168587773 => "https://faucet.quicknode.com/blast/sepolia",
        999999999 => "https://www.alchemy.com/faucets/zora-sepolia",
        10143 => "https://testnet.monad.xyz",
        46630 => "https://faucet.testnet.chain.robinhood.com",
        502 => "https://faucet.solana.com",
        100001 => "https://coinfaucet.eu/en/btc-testnet/",
        _ => return None,
    };
    Some(url)
}

fn paired_chain_slug(current_slug: &str, want_testnet: bool) -> Option<String> {
    let pair = match (current_slug, want_testnet) {
        ("ethereum", true) => "sepolia",
        ("sepolia", false) | ("holesky", false) | ("hoodi", false) => "ethereum",
        ("base", true) => "base-sepolia",
        ("base-sepolia", false) => "base",
        ("arbitrum", true) => "arbitrum-sepolia",
        ("arbitrum-sepolia", false) => "arbitrum",
        ("bnb", true) => "bnb-testnet",
        ("bnb-testnet", false) => "bnb",
        ("robinhood", true) => "robinhood-testnet",
        ("robinhood-testnet", false) => "robinhood",
        ("monad", true) => "monad-testnet",
        ("monad-testnet", false) => "monad",
        ("solana", true) => "solana-devnet",
        ("solana-devnet", false) => "solana",
        ("bitcoin", true) => "btc-testnet",
        ("btc-testnet", false) => "bitcoin",
        _ => return None,
    };
    Some(pair.to_string())
}

fn mask_rpc_url(url: &str) -> String {
    for marker in ["/v2/", "/v3/", "dkey=", "api-key=", "token="] {
        if let Some(pos) = url.find(marker) {
            let prefix = &url[..pos + marker.len()];
            let rest = &url[pos + marker.len()..];
            let suffix = rest.find('&').map(|i| &rest[i..]).unwrap_or("");
            return format!("{prefix}••••••••{suffix}");
        }
    }
    url.to_string()
}

fn open_external_url(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn parse_btc_net(s: &str) -> BtcNetwork {
    match s.trim().to_ascii_lowercase().as_str() {
        "testnet" => BtcNetwork::Testnet,
        "signet" => BtcNetwork::Signet,
        _ => BtcNetwork::Mainnet,
    }
}

fn short_addr(addr: &str) -> String {
    if addr.len() > 12 {
        format!("{}…{}", &addr[..6], &addr[addr.len() - 4..])
    } else {
        addr.to_string()
    }
}

fn format_price_label(wei_opt: Option<&str>, symbol: &str) -> String {
    match wei_opt.and_then(|s| s.trim().parse::<u128>().ok()) {
        Some(0) => format!("FREE (0 {symbol})"),
        Some(w) => format!("{} {symbol}", format_eth(w)),
        None => "Unknown (verify via simulation)".to_string(),
    }
}

fn security_label_and_color(verdict: &str, score: u8) -> (&'static str, Color) {
    match verdict.to_ascii_uppercase().as_str() {
        "SAFE" => ("SAFE (Low risk)", ACCENT_MINT_BRIGHT),
        "CAUTION" => ("CAUTION", SEMANTIC_AMBER),
        "HIGH_RISK" => ("HIGH RISK", SEMANTIC_RED),
        "CRITICAL" => ("CRITICAL", SEMANTIC_RED),
        _ if score >= 50 => ("HIGH RISK", SEMANTIC_RED),
        _ if score >= 25 => ("CAUTION", SEMANTIC_AMBER),
        _ => ("SAFE", ACCENT_MINT_BRIGHT),
    }
}

fn step_header<'a>(num: &'a str, title: &'a str, badge: (&'a str, Color)) -> Element<'a, Message> {
    row![
        container(text(num).size(13).color(Color::from_rgb(0.02, 0.08, 0.06)))
            .padding([4, 10])
            .style(|_theme| iced::widget::container::Style {
                background: Some(iced::Background::Color(ACCENT_MINT_BRIGHT)),
                border: iced::Border {
                    radius: 999.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        text(title).size(17).color(TEXT_PRIMARY),
        Space::new().width(Length::Fill),
        container(text(badge.0).size(10).color(badge.1))
            .padding([3, 8])
            .style(status_pill_style(badge.1)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn guide_section<'a>(title: &'a str, items: &'a [&'a str]) -> Element<'a, Message> {
    let mut col = column![text(title).size(16).color(TEXT_PRIMARY)].spacing(8);
    for item in items {
        col = col.push(
            row![
                text("•").size(13).color(ACCENT_MINT_BRIGHT),
                text(*item).size(13).color(TEXT_SECONDARY),
            ]
            .spacing(8),
        );
    }
    container(col)
        .padding(18)
        .width(Length::Fill)
        .style(card_style)
        .into()
}

fn stat_card<'a>(
    title: &'a str,
    value: String,
    subtitle: String,
    accent: Color,
) -> Element<'a, Message> {
    container(
        column![
            text(title).size(12).color(TEXT_MUTED),
            text(value).size(26).color(TEXT_PRIMARY),
            text(subtitle).size(12).color(accent),
        ]
        .spacing(4),
    )
    .padding(18)
    .width(Length::Fill)
    .style(card_style)
    .into()
}
