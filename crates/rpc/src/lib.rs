use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

use anyhow::Context;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[async_trait]
pub trait BlockProvider: Send + Sync {
    async fn current_block(&self) -> anyhow::Result<u64>;
}

#[async_trait]
pub trait ChainReadProvider: Send + Sync {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String>;
}

#[derive(Debug)]
pub struct MockBlockProvider {
    block: AtomicU64,
}

impl MockBlockProvider {
    pub fn new(start_block: u64) -> Self {
        Self {
            block: AtomicU64::new(start_block),
        }
    }

    pub fn increment(&self) -> u64 {
        self.block.fetch_add(1, Ordering::SeqCst) + 1
    }
}

#[async_trait]
impl BlockProvider for MockBlockProvider {
    async fn current_block(&self) -> anyhow::Result<u64> {
        Ok(self.block.load(Ordering::SeqCst))
    }
}

#[derive(Default, Clone)]
pub struct NoopChainReadProvider;

#[async_trait]
impl ChainReadProvider for NoopChainReadProvider {
    async fn eth_call(&self, _to: &str, _data: &str) -> anyhow::Result<String> {
        anyhow::bail!("chain read provider unavailable")
    }
}

#[derive(Default, Clone)]
pub struct MockChainReadProvider {
    expectations: Arc<Mutex<Vec<MockCallExpectation>>>,
}

#[derive(Clone)]
struct MockCallExpectation {
    to: String,
    data_prefix: String,
    response: String,
}

impl MockChainReadProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn expect_call(
        &self,
        to: impl Into<String>,
        data_prefix: impl Into<String>,
        response: impl Into<String>,
    ) {
        let mut guard = self
            .expectations
            .lock()
            .expect("mock chain expectations poisoned");
        guard.push(MockCallExpectation {
            to: to.into().to_lowercase(),
            data_prefix: data_prefix.into().to_lowercase(),
            response: response.into(),
        });
    }
}

#[async_trait]
impl ChainReadProvider for MockChainReadProvider {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String> {
        let normalized_to = to.to_lowercase();
        let normalized_data = data.to_lowercase();
        let mut guard = self
            .expectations
            .lock()
            .expect("mock chain expectations poisoned");
        if let Some(index) = guard.iter().position(|expectation| {
            expectation.to == normalized_to
                && normalized_data.starts_with(expectation.data_prefix.as_str())
        }) {
            let removed = guard.remove(index);
            return Ok(removed.response);
        }
        anyhow::bail!("unexpected eth_call to={to} data={data}");
    }
}

#[derive(Clone)]
pub struct JsonRpcProvider {
    url: String,
    client: reqwest::Client,
}

#[derive(Debug, Serialize)]
struct JsonRpcRequest<'a> {
    jsonrpc: &'a str,
    id: u64,
    method: &'a str,
    params: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    result: Option<serde_json::Value>,
    error: Option<JsonRpcErrorBody>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcErrorBody {
    code: i64,
    message: String,
}

impl From<JsonRpcProvider> for ChainReadBackend {
    fn from(value: JsonRpcProvider) -> Self {
        Self::JsonRpc(value)
    }
}

impl From<MockChainReadProvider> for ChainReadBackend {
    fn from(value: MockChainReadProvider) -> Self {
        Self::Mock(value)
    }
}

impl JsonRpcProvider {
    pub fn new(url: impl Into<String>) -> anyhow::Result<Self> {
        let url = url.into();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .connect_timeout(std::time::Duration::from_secs(3))
            .build()
            .context("failed to build JSON-RPC HTTP client")?;
        Ok(Self { url, client })
    }
}

#[async_trait]
impl BlockProvider for JsonRpcProvider {
    async fn current_block(&self) -> anyhow::Result<u64> {
        let response = json_rpc_call(self, "eth_blockNumber", serde_json::json!([])).await?;
        let hex = response
            .as_str()
            .context("eth_blockNumber result was not a string")?;
        let trimmed = hex.trim_start_matches("0x");
        u64::from_str_radix(trimmed, 16).context("eth_blockNumber result was not valid hex")
    }
}

#[async_trait]
impl ChainReadProvider for JsonRpcProvider {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String> {
        let params = serde_json::json!([
            { "to": to, "data": data },
            "latest"
        ]);
        let result = json_rpc_call(self, "eth_call", params).await?;
        let hex = result
            .as_str()
            .context("eth_call result was not a string")?
            .to_string();
        Ok(hex)
    }
}

async fn json_rpc_call(
    provider: &JsonRpcProvider,
    method: &str,
    params: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    let body = JsonRpcRequest {
        jsonrpc: "2.0",
        id: 1,
        method,
        params,
    };
    let response = provider
        .client
        .post(&provider.url)
        .json(&body)
        .send()
        .await
        .context("failed to call JSON-RPC endpoint")?
        .error_for_status()
        .context("JSON-RPC endpoint returned HTTP error")?
        .json::<JsonRpcResponse>()
        .await
        .context("failed to decode JSON-RPC response")?;
    if let Some(error) = response.error {
        anyhow::bail!("JSON-RPC error {}: {}", error.code, error.message);
    }
    response.result.context("JSON-RPC response missing result")
}

#[derive(Clone)]
pub enum ChainReadBackend {
    JsonRpc(JsonRpcProvider),
    Mock(MockChainReadProvider),
}

#[async_trait]
impl ChainReadProvider for ChainReadBackend {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String> {
        match self {
            Self::JsonRpc(provider) => provider.eth_call(to, data).await,
            Self::Mock(provider) => provider.eth_call(to, data).await,
        }
    }
}

#[derive(Clone)]
pub struct RpcManager {
    provider: Arc<dyn BlockProvider>,
}

impl RpcManager {
    pub fn new(provider: Arc<dyn BlockProvider>) -> Self {
        Self { provider }
    }

    pub fn mock(start_block: u64) -> Self {
        Self::new(Arc::new(MockBlockProvider::new(start_block)))
    }

    pub async fn current_block(&self) -> anyhow::Result<u64> {
        self.provider.current_block().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_provider_returns_start_block() {
        let provider = MockBlockProvider::new(21_000_000);

        assert_eq!(provider.current_block().await.unwrap(), 21_000_000);
    }

    #[tokio::test]
    async fn mock_provider_can_increment_block() {
        let provider = MockBlockProvider::new(21_000_000);

        assert_eq!(provider.increment(), 21_000_001);
        assert_eq!(provider.current_block().await.unwrap(), 21_000_001);
    }

    #[tokio::test]
    async fn manager_delegates_to_provider() {
        let manager = RpcManager::mock(21_000_000);

        assert_eq!(manager.current_block().await.unwrap(), 21_000_000);
    }

    #[tokio::test]
    async fn mock_chain_returns_expected_call_response() {
        let chain = MockChainReadProvider::new();
        chain.expect_call("0xabc", "0x12345678", "0xdeadbeef".to_string());

        let result = chain.eth_call("0xABC", "0x12345678aaaa").await.unwrap();

        assert_eq!(result, "0xdeadbeef");
    }

    #[tokio::test]
    async fn mock_chain_errors_on_unexpected_call() {
        let chain = MockChainReadProvider::new();

        let error = chain.eth_call("0xabc", "0x12345678").await.unwrap_err();

        assert!(error.to_string().contains("unexpected eth_call"));
    }
}
