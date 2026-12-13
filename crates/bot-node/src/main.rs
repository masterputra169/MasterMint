use std::{env, net::SocketAddr, sync::Arc};

use anyhow::{bail, Context};
use api::{app, AppState, EventHub, SharedGasOracle};
use chrono::Utc;
use detection::{
    AnyAbiResolver, AnyContractResolver, BlockscoutAbiResolver, BytecodeHeuristicAbiResolver,
    CustomSiteContractResolver, DetectionService, DirectContractResolver, EconomicalAbiResolver,
    EtherscanAbiResolver, MockAbiResolver, MockContractResolver, OpenSeaHtmlContractResolver,
    ReservoirContractResolver, SourcifyAbiResolver,
};
use gas_oracle::{GasMode, GasOracle, RollingGasOracle};
use mempool::{
    DeploymentWatcher, HttpBlockTxSource, HttpPendingTxSource, MempoolMonitor, PatternMatcher,
    PendingTxSource, TxPattern,
};
use orchestrator::Orchestrator;
use rpc::{
    ChainReadBackend, JsonRpcProvider, MockChainReadProvider, MockRawTxBroadcaster,
    RawTxBroadcaster, RpcManager,
};
use store::{
    DetectionCacheBackend, InMemoryDetectionCache, InMemoryTargetRepo, PostgresTargetRepo,
    RedisDetectionCache, TargetRepo,
};
use tokio::sync::RwLock;
use tokio::time::interval;
use tracing::{error, info};
use tx_pipeline::{RpcSubmitter, TxPipeline};
use wallet::KeystoreWallet;

#[derive(Debug)]
#[allow(dead_code)]
struct Config {
    api_host: String,
    api_port: u16,
    chain_id: u64,
    rpc_mode: String,
    mock_start_block: u64,
    etherscan_api_key: Option<String>,
    etherscan_api_base_url: String,
    sourcify_api_base_url: String,
    blockscout_api_base_url: Option<String>,
    reservoir_api_base_url: String,
    reservoir_api_key: Option<String>,
    opensea_base_url: String,
    opensea_api_base_url: String,
    opensea_api_key: Option<String>,
    redis_url: Option<String>,
    database_url: Option<String>,
    rpc_url: Option<String>,
    rpc_ws_url: Option<String>,
    keystore_path: Option<String>,
    keystore_password: Option<String>,
    pending_tx_selectors: Option<String>,
    deployment_monitor: bool,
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
            etherscan_api_key: env::var("ETHERSCAN_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .filter(|v| !v.contains("replace_with")),
            etherscan_api_base_url: env::var("ETHERSCAN_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.etherscan.io/v2/api".to_string()),
            sourcify_api_base_url: env::var("SOURCIFY_API_BASE_URL")
                .unwrap_or_else(|_| "https://sourcify.dev".to_string()),
            blockscout_api_base_url: env::var("BLOCKSCOUT_API_BASE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            reservoir_api_base_url: env::var("RESERVOIR_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.reservoir.tools".to_string()),
            reservoir_api_key: env::var("RESERVOIR_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .filter(|v| !v.contains("replace_with")),
            opensea_base_url: env::var("OPENSEA_BASE_URL")
                .unwrap_or_else(|_| "https://opensea.io".to_string()),
            opensea_api_base_url: env::var("OPENSEA_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.opensea.io".to_string()),
            opensea_api_key: env::var("OPENSEA_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .filter(|v| !v.contains("replace_with")),
            redis_url: env::var("REDIS_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            database_url: env::var("DATABASE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            rpc_url: env::var("RPC_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            rpc_ws_url: env::var("RPC_WS_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            keystore_path: env::var("KEYSTORE_PATH")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            keystore_password: env::var("KEYSTORE_PASSWORD")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            pending_tx_selectors: env::var("PENDING_TX_SELECTORS")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            deployment_monitor: env::var("DEPLOYMENT_MONITOR")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
        })
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telemetry::init(Some("RUST_LOG"));
    info!("MasterMint bot-node starting");

    let config = Config::from_env()?;
    let rpc = match (config.rpc_mode.as_str(), config.rpc_url.as_deref()) {
        ("real-detection", Some(rpc_url)) => {
            RpcManager::new(Arc::new(JsonRpcProvider::new(rpc_url)?))
        }
        ("mock" | "real-detection", _) => RpcManager::mock(config.mock_start_block),
        (mode, _) => bail!("RPC_MODE={mode} is not supported"),
    };

    let chain: ChainReadBackend = match &config.rpc_url {
        Some(rpc_url) => JsonRpcProvider::new(rpc_url)?.into(),
        None => MockChainReadProvider::new().into(),
    };

    let broadcaster: Arc<dyn RawTxBroadcaster> = match &config.rpc_url {
        Some(rpc_url) => Arc::new(JsonRpcProvider::new(rpc_url)?),
        None => Arc::new(MockRawTxBroadcaster::new()),
    };

    let detection_cache = match &config.redis_url {
        Some(redis_url) => {
            DetectionCacheBackend::Redis(Box::new(RedisDetectionCache::new(redis_url).await?))
        }
        None => DetectionCacheBackend::InMemory(InMemoryDetectionCache::default()),
    };

    let target_repo: Arc<dyn TargetRepo + Send + Sync> = match &config.database_url {
        Some(database_url) => {
            let pg = PostgresTargetRepo::new(database_url).await?;
            Arc::new(pg)
        }
        None => Arc::new(InMemoryTargetRepo::new()),
    };

    let detection_service = DetectionService::new_with_chain(
        build_contract_resolver(&config)?,
        build_abi_resolver(&config, &chain)?,
        chain.clone(),
    );

    let mut gas_oracle = RollingGasOracle::new(chain.clone(), GasMode::Auto);
    GasOracle::update_fee_history(&mut gas_oracle).await?;
    let shared_gas: SharedGasOracle = Arc::new(RwLock::new(Box::new(gas_oracle)));

    let (_orchestrator, mut orchestrator_events) = Orchestrator::new(
        target_repo.clone(),
        orchestrator::OrchestratorConfig::default(),
    );

    let events = EventHub::default();
    let orchestrator_hub = events.clone();
    tokio::spawn(async move {
        while let Ok(event) = orchestrator_events.recv().await {
            let payload = serde_json::to_value(&event).unwrap_or(serde_json::Value::Null);
            orchestrator_hub.publish("orchestrator", payload);
        }
    });

    let tx_pipeline = TxPipeline::new(
        rpc.clone(),
        chain.clone(),
        RpcSubmitter::new(broadcaster),
    );

    match (&config.keystore_path, &config.keystore_password) {
        (Some(keystore_path), Some(password)) => {
            let keystore_json = std::fs::read_to_string(keystore_path)
                .with_context(|| format!("failed to read keystore file at {keystore_path}"))?;
            let keystore: wallet::Keystore =
                serde_json::from_str(&keystore_json).context("keystore file is not valid JSON")?;
            let keystore_wallet =
                KeystoreWallet::load_from_keystore(&keystore, password, config.chain_id)?;
            let address = keystore_wallet.signer()?.address().to_string();
            tx_pipeline.load_wallet(keystore_wallet).await;
            info!(%address, "wallet loaded from keystore");
        }
        (None, None) => info!("no keystore configured; wallet operations disabled"),
        _ => bail!("KEYSTORE_PATH and KEYSTORE_PASSWORD must both be set to load a wallet"),
    }

    let state = AppState {
        rpc: rpc.clone(),
        detection: detection_service,
        detection_cache,
        started_at: Utc::now(),
        chain_id: config.chain_id,
        mode: config.rpc_mode.clone(),
        events: events.clone(),
        gas: shared_gas.clone(),
    };

    let addr: SocketAddr = format!("{}:{}", config.api_host, config.api_port)
        .parse()
        .context("API_HOST/API_PORT must form a valid socket address")?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind API server on {addr}"))?;

    info!(%addr, mode = %config.rpc_mode, chain_id = %config.chain_id, "MasterMint API server starting");

    let block_rpc = rpc.clone();
    tokio::spawn(async move {
        block_reporter(block_rpc).await;
    });

    let block_events = events.clone();
    tokio::spawn(async move {
        let monitor = MempoolMonitor::new(rpc);
        let mut ticker = interval(std::time::Duration::from_secs(12));
        loop {
            ticker.tick().await;
            match monitor.poll_once().await {
                Ok(Some(block)) => {
                    block_events.publish(
                        "block",
                        serde_json::json!({
                            "number": block.number,
                            "hash": block.hash,
                            "timestamp": block.timestamp,
                        }),
                    );
                }
                Ok(None) => {}
                Err(error) => error!(%error, "mempool poll failed"),
            }
        }
    });

    let gas_events = events.clone();
    let gas_for_task = shared_gas.clone();
    tokio::spawn(async move {
        let mut ticker = interval(std::time::Duration::from_secs(12));
        loop {
            ticker.tick().await;
            {
                let mut guard = gas_for_task.write().await;
                if let Err(error) = guard.update_fee_history().await {
                    error!(%error, "gas fee history update failed");
                    continue;
                }
            }
            let price = {
                let guard = gas_for_task.read().await;
                guard.current_gas_price().await
            };
            match price {
                Ok(price) => {
                    gas_events.publish(
                        "gas",
                        serde_json::json!({
                            "base_fee": price.base_fee.to_string(),
                            "predicted_base_fee": price.predicted_base_fee.to_string(),
                            "max_fee_per_gas": price.max_fee_per_gas.to_string(),
                            "max_priority_fee_per_gas": price.max_priority_fee_per_gas.to_string(),
                        }),
                    );
                }
                Err(error) => error!(%error, "gas price read failed"),
            }
        }
    });

    if config.deployment_monitor {
        if let Some(rpc_url) = config.rpc_url.clone() {
            match HttpBlockTxSource::new(rpc_url) {
                Ok(source) => {
                    let deployment_events = events.clone();
                    tokio::spawn(async move {
                        let watcher = DeploymentWatcher::new(source);
                        let mut ticker = interval(std::time::Duration::from_secs(12));
                        loop {
                            ticker.tick().await;
                            match watcher.poll_once().await {
                                Ok(deployments) => {
                                    for deployment in deployments {
                                        deployment_events.publish(
                                            "deployment",
                                            serde_json::json!({
                                                "tx_hash": deployment.tx_hash,
                                                "deployer": deployment.deployer,
                                                "block_number": deployment.block_number,
                                            }),
                                        );
                                    }
                                }
                                Err(error) => error!(%error, "deployment poll failed"),
                            }
                        }
                    });
                    info!("deployment monitor enabled");
                }
                Err(error) => error!(%error, "failed to start deployment monitor"),
            }
        } else {
            error!("DEPLOYMENT_MONITOR enabled without RPC_URL; skipping");
        }
    }

    if let (Some(rpc_url), Some(selectors)) =
        (config.rpc_url.clone(), config.pending_tx_selectors.clone())
    {
        let patterns: Vec<TxPattern> = selectors
            .split(',')
            .map(str::trim)
            .filter(|selector| !selector.is_empty())
            .map(|selector| TxPattern {
                selector: Some(selector.to_string()),
                ..Default::default()
            })
            .collect();
        if patterns.is_empty() {
            error!("PENDING_TX_SELECTORS had no usable selectors; skipping pending tx monitor");
        } else {
            match HttpPendingTxSource::new(rpc_url) {
                Ok(source) => {
                    let pending_events = events.clone();
                    tokio::spawn(async move {
                        let matcher = PatternMatcher::new(patterns);
                        let mut ticker = interval(std::time::Duration::from_secs(12));
                        loop {
                            ticker.tick().await;
                            match source.pending_transactions().await {
                                Ok(transactions) => {
                                    for matched in matcher.scan(&transactions) {
                                        pending_events.publish(
                                            "pending_match",
                                            serde_json::json!({
                                                "pattern_index": matched.pattern_index,
                                                "tx_hash": matched.transaction.hash,
                                                "from": matched.transaction.from,
                                                "to": matched.transaction.to,
                                            }),
                                        );
                                    }
                                }
                                Err(error) => error!(%error, "pending tx poll failed"),
                            }
                        }
                    });
                    info!("pending tx monitor enabled");
                }
                Err(error) => error!(%error, "failed to start pending tx monitor"),
            }
        }
    }

    axum::serve(listener, app(state))
        .await
        .context("API server failed")?;

    Ok(())
}

async fn block_reporter(rpc: RpcManager) {
    let mut ticker = interval(std::time::Duration::from_secs(12));
    loop {
        ticker.tick().await;
        match rpc.current_block().await {
            Ok(block) => info!(block, "current block"),
            Err(error) => error!(%error, "failed to read current block"),
        }
    }
}

fn build_contract_resolver(config: &Config) -> anyhow::Result<AnyContractResolver> {
    let reservoir = || -> anyhow::Result<AnyContractResolver> {
        Ok(AnyContractResolver::Reservoir(
            ReservoirContractResolver::new(&config.reservoir_api_base_url)?
                .with_api_key(config.reservoir_api_key.clone()),
        ))
    };
    let opensea = || -> anyhow::Result<AnyContractResolver> {
        Ok(AnyContractResolver::OpenSea(
            OpenSeaHtmlContractResolver::new(&config.opensea_base_url)?
                .with_api_base_url(&config.opensea_api_base_url)?
                .with_api_key(config.opensea_api_key.clone()),
        ))
    };
    let custom_site = || AnyContractResolver::CustomSite(CustomSiteContractResolver::new());

    match env::var("CONTRACT_RESOLVER").unwrap_or_default().as_str() {
        "direct" => Ok(AnyContractResolver::Direct(DirectContractResolver)),
        "reservoir" => reservoir(),
        "opensea" => opensea(),
        "custom" => Ok(custom_site()),
        "hybrid" => Ok(AnyContractResolver::hybrid(
            reservoir()?,
            AnyContractResolver::hybrid(opensea()?, custom_site()),
        )),
        "mock" | "" => Ok(AnyContractResolver::Mock(MockContractResolver)),
        other => bail!("unsupported CONTRACT_RESOLVER={other}"),
    }
}

fn build_abi_resolver(config: &Config, chain: &ChainReadBackend) -> anyhow::Result<AnyAbiResolver> {
    match env::var("ABI_RESOLVER").unwrap_or_default().as_str() {
        "etherscan" => {
            let key = config
                .etherscan_api_key
                .as_ref()
                .context("ABI_RESOLVER=etherscan requires ETHERSCAN_API_KEY")?;
            Ok(AnyAbiResolver::Etherscan(EtherscanAbiResolver::new(
                key,
                &config.etherscan_api_base_url,
            )?))
        }
        "blockscout" => {
            let url = config
                .blockscout_api_base_url
                .as_ref()
                .context("ABI_RESOLVER=blockscout requires BLOCKSCOUT_API_BASE_URL")?;
            Ok(AnyAbiResolver::Blockscout(BlockscoutAbiResolver::new(url)?))
        }
        "sourcify" => Ok(AnyAbiResolver::Sourcify(SourcifyAbiResolver::new(
            &config.sourcify_api_base_url,
        )?)),
        "bytecode" => Ok(AnyAbiResolver::Bytecode(BytecodeHeuristicAbiResolver::new(
            chain.clone(),
        ))),
        "economical" => {
            let sourcify = SourcifyAbiResolver::new(&config.sourcify_api_base_url)?;
            let etherscan = match &config.etherscan_api_key {
                Some(key) => Some(EtherscanAbiResolver::new(key, &config.etherscan_api_base_url)?),
                None => None,
            };
            let blockscout = match &config.blockscout_api_base_url {
                Some(url) => Some(BlockscoutAbiResolver::new(url)?),
                None => None,
            };
            Ok(AnyAbiResolver::Economical(Box::new(
                EconomicalAbiResolver::new(sourcify, etherscan, blockscout)
                    .with_bytecode_fallback(chain.clone()),
            )))
        }
        "mock" | "" => Ok(AnyAbiResolver::Mock(MockAbiResolver)),
        other => bail!("unsupported ABI_RESOLVER={other}"),
    }
}
