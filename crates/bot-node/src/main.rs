use std::{env, net::SocketAddr, time::Duration};

use anyhow::{bail, Context};
use api::{app, AppState};
use chrono::Utc;
use detection::{
    BlockscoutAbiResolver, DetectionService, DirectContractResolver, EconomicalAbiResolver,
    EtherscanAbiResolver, HybridContractResolver, MockAbiResolver, MockContractResolver,
    OpenSeaHtmlContractResolver, ReservoirContractResolver, SourcifyAbiResolver,
};
use rpc::{ChainReadBackend, JsonRpcProvider, MockChainReadProvider, RpcManager};
use store::{DetectionCacheBackend, InMemoryDetectionCache, RedisDetectionCache};
use tokio::time::interval;
use tracing::{error, info};

#[derive(Debug)]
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
    redis_url: Option<String>,
    rpc_url: Option<String>,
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
                .filter(|value| !value.trim().is_empty())
                .filter(|value| !value.contains("replace_with")),
            etherscan_api_base_url: env::var("ETHERSCAN_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.etherscan.io/v2/api".to_string()),
            sourcify_api_base_url: env::var("SOURCIFY_API_BASE_URL")
                .unwrap_or_else(|_| "https://sourcify.dev".to_string()),
            blockscout_api_base_url: env::var("BLOCKSCOUT_API_BASE_URL")
                .ok()
                .filter(|value| !value.trim().is_empty()),
            reservoir_api_base_url: env::var("RESERVOIR_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.reservoir.tools".to_string()),
            reservoir_api_key: env::var("RESERVOIR_API_KEY")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .filter(|value| !value.contains("replace_with")),
            redis_url: env::var("REDIS_URL")
                .ok()
                .filter(|value| !value.trim().is_empty()),
            rpc_url: env::var("RPC_URL")
                .ok()
                .filter(|value| !value.trim().is_empty()),
        })
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let config = Config::from_env()?;
    let rpc = match config.rpc_mode.as_str() {
        "mock" | "real-detection" => RpcManager::mock(config.mock_start_block),
        mode => bail!("RPC_MODE={mode} is not supported in Phase 1"),
    };

    let addr: SocketAddr = format!("{}:{}", config.api_host, config.api_port)
        .parse()
        .context("API_HOST/API_PORT must form a valid socket address")?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind API server on {addr}"))?;

    info!(%addr, "MasterMint API server starting");

    let detection_cache = match &config.redis_url {
        Some(redis_url) => {
            DetectionCacheBackend::Redis(Box::new(RedisDetectionCache::new(redis_url).await?))
        }
        None => DetectionCacheBackend::InMemory(InMemoryDetectionCache::default()),
    };

    if config.rpc_mode == "real-detection" {
        let resolver = EconomicalAbiResolver::new(
            SourcifyAbiResolver::new(&config.sourcify_api_base_url)?,
            config
                .etherscan_api_key
                .clone()
                .map(|api_key| EtherscanAbiResolver::new(api_key, &config.etherscan_api_base_url))
                .transpose()?,
            config
                .blockscout_api_base_url
                .clone()
                .map(BlockscoutAbiResolver::new)
                .transpose()?,
        );
        let reservoir_or_opensea = HybridContractResolver::new(
            ReservoirContractResolver::new(&config.reservoir_api_base_url)?
                .with_api_key(config.reservoir_api_key.clone()),
            OpenSeaHtmlContractResolver::new("https://opensea.io")?,
        );
        let contracts = HybridContractResolver::new(DirectContractResolver, reservoir_or_opensea);
        let chain: ChainReadBackend = match &config.rpc_url {
            Some(rpc_url) => JsonRpcProvider::new(rpc_url)?.into(),
            None => MockChainReadProvider::new().into(),
        };
        let state = AppState {
            rpc: rpc.clone(),
            detection: DetectionService::new_with_chain(contracts, resolver, chain),
            detection_cache: detection_cache.clone(),
            started_at: Utc::now(),
            chain_id: config.chain_id,
            mode: "real-detection".to_string(),
        };
        tokio::spawn(block_reporter(rpc));
        axum::serve(listener, app(state))
            .await
            .context("API server failed")?;
    } else {
        let state = AppState {
            rpc: rpc.clone(),
            detection: DetectionService::new(MockContractResolver, MockAbiResolver),
            detection_cache: detection_cache.clone(),
            started_at: Utc::now(),
            chain_id: config.chain_id,
            mode: config.rpc_mode.clone(),
        };
        tokio::spawn(block_reporter(rpc));
        axum::serve(listener, app(state))
            .await
            .context("API server failed")?;
    }

    Ok(())
}

async fn block_reporter(rpc: RpcManager) {
    let mut ticker = interval(Duration::from_secs(12));
    loop {
        ticker.tick().await;
        match rpc.current_block().await {
            Ok(block) => info!(block, "current block"),
            Err(error) => error!(%error, "failed to read current block"),
        }
    }
}
