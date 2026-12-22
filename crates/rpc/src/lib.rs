pub mod pool;
pub use pool::{
    EndpointHealth, RpcEndpointConfig, RpcPool, WsBlockHead, WsEvent, spawn_ws_logs_stream,
    spawn_ws_stream,
};

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

use anyhow::Context;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

#[async_trait]
pub trait BlockProvider: Send + Sync {
    async fn current_block(&self) -> anyhow::Result<u64>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawFeeHistory {
    pub oldest_block: u64,
    pub base_fee_per_gas: Vec<u128>,
    pub gas_used_ratio: Vec<f64>,
    pub reward: Vec<Vec<u128>>,
}

impl Default for RawFeeHistory {
    fn default() -> Self {
        Self {
            oldest_block: 0,
            base_fee_per_gas: vec![1_000_000_000],
            gas_used_ratio: vec![0.5],
            reward: vec![vec![2_000_000_000]],
        }
    }
}

#[async_trait]
pub trait ChainReadProvider: Send + Sync {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String>;

    async fn code(&self, address: &str) -> anyhow::Result<String> {
        let _ = address;
        Ok("0x".to_string())
    }

    async fn transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let _ = tx_hash;
        Ok(None)
    }

    async fn transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let _ = tx_hash;
        Ok(None)
    }

    async fn transaction_count(&self, address: &str) -> anyhow::Result<u64> {
        let _ = address;
        Ok(0)
    }

    async fn fee_history(
        &self,
        block_count: u64,
        reward_percentiles: &[f64],
    ) -> anyhow::Result<RawFeeHistory> {
        let _ = (block_count, reward_percentiles);
        anyhow::bail!("fee history unavailable")
    }

    async fn get_balance(&self, address: &str) -> anyhow::Result<u128> {
        let _ = address;
        Ok(0)
    }

    async fn estimate_gas(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<u64> {
        let _ = (from, to, value_wei, data);
        Ok(210_000)
    }

    async fn eth_call_with_from(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<String> {
        let _ = (from, value_wei);
        self.eth_call(to, data).await
    }

    async fn storage_at(&self, address: &str, slot: &str) -> anyhow::Result<String> {
        let _ = (address, slot);
        Ok(format!("0x{}", "0".repeat(64)))
    }

    async fn chain_id(&self) -> anyhow::Result<u64> {
        Ok(1)
    }
}

fn parse_hex_u128(value: &str) -> Option<u128> {
    u128::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}

#[async_trait]
pub trait RawTxBroadcaster: Send + Sync {
    async fn send_raw_transaction(&self, raw_tx: &str) -> anyhow::Result<String>;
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

#[derive(Default, Clone, Debug)]
pub struct MockChainReadProvider {
    expectations: Arc<Mutex<Vec<MockCallExpectation>>>,
    code_expectations: Arc<Mutex<Vec<(String, String)>>>,
    fee_history_expectations: Arc<Mutex<Vec<RawFeeHistory>>>,
    count_expectations: Arc<Mutex<Vec<(String, u64)>>>,
    receipt_expectations: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

#[derive(Clone, Debug)]
pub struct MockCallExpectation {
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

    pub fn expect_code(&self, address: impl Into<String>, code: impl Into<String>) {
        let mut guard = self
            .code_expectations
            .lock()
            .expect("mock chain code expectations poisoned");
        guard.push((address.into().to_lowercase(), code.into()));
    }

    pub fn expect_fee_history(&self, history: RawFeeHistory) {
        let mut guard = self
            .fee_history_expectations
            .lock()
            .expect("mock chain fee history expectations poisoned");
        guard.push(history);
    }

    pub fn expect_transaction_count(&self, address: impl Into<String>, count: u64) {
        let mut guard = self
            .count_expectations
            .lock()
            .expect("mock chain count expectations poisoned");
        guard.push((address.into().to_lowercase(), count));
    }

    pub fn expect_receipt(&self, tx_hash: impl Into<String>, receipt: serde_json::Value) {
        let mut guard = self
            .receipt_expectations
            .lock()
            .expect("mock chain receipt expectations poisoned");
        guard.push((tx_hash.into().to_lowercase(), receipt));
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

    async fn code(&self, address: &str) -> anyhow::Result<String> {
        let normalized = address.to_lowercase();
        let guard = self
            .code_expectations
            .lock()
            .expect("mock chain code expectations poisoned");
        if let Some((_, code)) = guard.iter().find(|(expected, _)| *expected == normalized) {
            return Ok(code.clone());
        }
        Ok("0x".to_string())
    }

    async fn fee_history(
        &self,
        _block_count: u64,
        _reward_percentiles: &[f64],
    ) -> anyhow::Result<RawFeeHistory> {
        let mut guard = self
            .fee_history_expectations
            .lock()
            .expect("mock chain fee history expectations poisoned");
        if guard.is_empty() {
            return Ok(RawFeeHistory::default());
        }
        Ok(guard.remove(0))
    }

    async fn transaction_count(&self, address: &str) -> anyhow::Result<u64> {
        let normalized = address.to_lowercase();
        let guard = self
            .count_expectations
            .lock()
            .expect("mock chain count expectations poisoned");
        Ok(guard
            .iter()
            .rev()
            .find(|(expected, _)| *expected == normalized)
            .map(|(_, count)| *count)
            .unwrap_or(0))
    }

    async fn transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let normalized = tx_hash.to_lowercase();
        let guard = self
            .receipt_expectations
            .lock()
            .expect("mock chain receipt expectations poisoned");
        Ok(guard
            .iter()
            .find(|(expected, _)| *expected == normalized)
            .map(|(_, receipt)| receipt.clone()))
    }
}

#[derive(Clone, Debug)]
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
    #[serde(default)]
    data: Option<serde_json::Value>,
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
            .tcp_nodelay(true)
            .tcp_keepalive(std::time::Duration::from_secs(30))
            .tcp_keepalive_interval(std::time::Duration::from_secs(15))
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(std::time::Duration::from_secs(90))
            .build()
            .context("failed to build JSON-RPC HTTP client")?;
        Ok(Self { url, client })
    }

    /// Execute an `eth_getLogs` query against this RPC endpoint.
    pub async fn get_logs(
        &self,
        filter: serde_json::Value,
    ) -> anyhow::Result<Vec<serde_json::Value>> {
        let result = json_rpc_call(self, "eth_getLogs", serde_json::json!([filter])).await?;
        let arr = result.as_array().cloned().unwrap_or_default();
        Ok(arr)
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

    async fn transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let params = serde_json::json!([tx_hash]);
        let result = json_rpc_call(self, "eth_getTransactionReceipt", params).await?;
        if result.is_null() {
            Ok(None)
        } else {
            Ok(Some(result))
        }
    }

    async fn transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let params = serde_json::json!([tx_hash]);
        let result = json_rpc_call(self, "eth_getTransactionByHash", params).await?;
        if result.is_null() {
            Ok(None)
        } else {
            Ok(Some(result))
        }
    }

    async fn code(&self, address: &str) -> anyhow::Result<String> {
        let params = serde_json::json!([address, "latest"]);
        let result = json_rpc_call(self, "eth_getCode", params).await?;
        let hex = result
            .as_str()
            .context("eth_getCode result was not a string")?
            .to_string();
        Ok(hex)
    }

    async fn fee_history(
        &self,
        block_count: u64,
        reward_percentiles: &[f64],
    ) -> anyhow::Result<RawFeeHistory> {
        let params =
            serde_json::json!([format!("0x{block_count:x}"), "latest", reward_percentiles,]);
        let result = json_rpc_call(self, "eth_feeHistory", params).await?;
        parse_fee_history(&result)
    }

    async fn transaction_count(&self, address: &str) -> anyhow::Result<u64> {
        let params = serde_json::json!([address, "pending"]);
        let result = json_rpc_call(self, "eth_getTransactionCount", params).await?;
        let hex = result
            .as_str()
            .context("eth_getTransactionCount result was not a string")?;
        parse_hex_u128(hex)
            .map(|count| count as u64)
            .context("eth_getTransactionCount returned an invalid count")
    }

    async fn get_balance(&self, address: &str) -> anyhow::Result<u128> {
        let params = serde_json::json!([address, "latest"]);
        let result = json_rpc_call(self, "eth_getBalance", params).await?;
        let hex = result
            .as_str()
            .context("eth_getBalance result was not a string")?;
        parse_hex_u128(hex).context("eth_getBalance returned invalid hex")
    }

    async fn estimate_gas(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<u64> {
        let mut obj = serde_json::Map::new();
        if let Some(sender) = from {
            obj.insert("from".into(), serde_json::json!(sender));
        }
        obj.insert("to".into(), serde_json::json!(to));
        if value_wei > 0 {
            obj.insert(
                "value".into(),
                serde_json::json!(format!("0x{value_wei:x}")),
            );
        }
        if !data.is_empty() && data != "0x" {
            obj.insert("data".into(), serde_json::json!(data));
        }
        let params = serde_json::json!([serde_json::Value::Object(obj)]);
        let result = json_rpc_call(self, "eth_estimateGas", params).await?;
        let hex = result
            .as_str()
            .context("eth_estimateGas result was not a string")?;
        parse_hex_u128(hex)
            .map(|g| g as u64)
            .context("eth_estimateGas returned invalid hex")
    }

    async fn eth_call_with_from(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<String> {
        let mut obj = serde_json::Map::new();
        if let Some(sender) = from {
            obj.insert("from".into(), serde_json::json!(sender));
        }
        obj.insert("to".into(), serde_json::json!(to));
        if value_wei > 0 {
            obj.insert(
                "value".into(),
                serde_json::json!(format!("0x{value_wei:x}")),
            );
        }
        obj.insert("data".into(), serde_json::json!(data));
        let params = serde_json::json!([serde_json::Value::Object(obj), "latest"]);
        let result = json_rpc_call(self, "eth_call", params).await?;
        Ok(result
            .as_str()
            .context("eth_call result was not a string")?
            .to_string())
    }

    async fn storage_at(&self, address: &str, slot: &str) -> anyhow::Result<String> {
        let params = serde_json::json!([address, slot, "latest"]);
        let result = json_rpc_call(self, "eth_getStorageAt", params).await?;
        Ok(result
            .as_str()
            .context("eth_getStorageAt result was not a string")?
            .to_string())
    }

    async fn chain_id(&self) -> anyhow::Result<u64> {
        let result = json_rpc_call(self, "eth_chainId", serde_json::json!([])).await?;
        let hex = result
            .as_str()
            .context("eth_chainId result was not a string")?;
        parse_hex_u128(hex)
            .map(|id| id as u64)
            .context("eth_chainId returned invalid hex")
    }
}

pub fn parse_fee_history(value: &serde_json::Value) -> anyhow::Result<RawFeeHistory> {
    let oldest_block = value
        .get("oldestBlock")
        .and_then(|raw| raw.as_str())
        .and_then(parse_hex_u128)
        .map(|parsed| parsed as u64)
        .unwrap_or(0);
    let base_fee_per_gas: Vec<u128> = value
        .get("baseFeePerGas")
        .and_then(|raw| raw.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str())
                .filter_map(parse_hex_u128)
                .collect()
        })
        .unwrap_or_default();
    let gas_used_ratio = value
        .get("gasUsedRatio")
        .and_then(|raw| raw.as_array())
        .map(|rows| rows.iter().filter_map(|row| row.as_f64()).collect())
        .unwrap_or_default();
    let reward = value
        .get("reward")
        .and_then(|raw| raw.as_array())
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.as_array()
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(|value| value.as_str())
                                .filter_map(parse_hex_u128)
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    if base_fee_per_gas.is_empty() {
        anyhow::bail!("eth_feeHistory response had no baseFeePerGas entries");
    }
    Ok(RawFeeHistory {
        oldest_block,
        base_fee_per_gas,
        gas_used_ratio,
        reward,
    })
}

#[async_trait]
impl RawTxBroadcaster for JsonRpcProvider {
    async fn send_raw_transaction(&self, raw_tx: &str) -> anyhow::Result<String> {
        let params = serde_json::json!([raw_tx]);
        let result = json_rpc_call(self, "eth_sendRawTransaction", params).await?;
        let hash = result
            .as_str()
            .context("eth_sendRawTransaction result was not a string")?
            .to_string();
        Ok(hash)
    }
}

#[derive(Debug, Default, Clone)]
pub struct MockRawTxBroadcaster {
    sent: Arc<Mutex<Vec<String>>>,
}

impl MockRawTxBroadcaster {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent_transactions(&self) -> Vec<String> {
        self.sent
            .lock()
            .expect("mock broadcaster state poisoned")
            .clone()
    }
}

#[async_trait]
impl RawTxBroadcaster for MockRawTxBroadcaster {
    async fn send_raw_transaction(&self, raw_tx: &str) -> anyhow::Result<String> {
        let trimmed = raw_tx.strip_prefix("0x").unwrap_or(raw_tx);
        if trimmed.is_empty()
            || !trimmed.len().is_multiple_of(2)
            || !trimmed.chars().all(|c| c.is_ascii_hexdigit())
        {
            anyhow::bail!("invalid raw transaction payload");
        }
        let digest = Keccak256::digest(trimmed.as_bytes());
        let hash = format!("0x{}", hex::encode(digest));
        self.sent
            .lock()
            .expect("mock broadcaster state poisoned")
            .push(raw_tx.to_string());
        Ok(hash)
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
        if let Some(hex_data) = error
            .data
            .as_ref()
            .and_then(|v| v.as_str())
            .filter(|s| s.starts_with("0x") && s.len() > 2)
        {
            anyhow::bail!(
                "JSON-RPC error {}: {} (data: {})",
                error.code,
                error.message,
                hex_data
            );
        }
        anyhow::bail!("JSON-RPC error {}: {}", error.code, error.message);
    }
    response.result.context("JSON-RPC response missing result")
}

#[derive(Clone, Debug)]
pub enum ChainReadBackend {
    JsonRpc(JsonRpcProvider),
    Pool(crate::pool::RpcPool),
    Mock(MockChainReadProvider),
}

#[async_trait]
impl ChainReadProvider for ChainReadBackend {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String> {
        match self {
            Self::JsonRpc(provider) => provider.eth_call(to, data).await,
            Self::Pool(pool) => pool.eth_call(to, data).await,
            Self::Mock(provider) => provider.eth_call(to, data).await,
        }
    }

    async fn eth_call_with_from(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<String> {
        match self {
            Self::JsonRpc(provider) => provider.eth_call_with_from(from, to, value_wei, data).await,
            Self::Pool(pool) => pool.eth_call_with_from(from, to, value_wei, data).await,
            Self::Mock(provider) => provider.eth_call_with_from(from, to, value_wei, data).await,
        }
    }

    async fn transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        match self {
            Self::JsonRpc(provider) => provider.transaction_receipt(tx_hash).await,
            Self::Pool(pool) => pool.transaction_receipt(tx_hash).await,
            Self::Mock(provider) => provider.transaction_receipt(tx_hash).await,
        }
    }

    async fn transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        match self {
            Self::JsonRpc(provider) => provider.transaction_by_hash(tx_hash).await,
            Self::Pool(pool) => pool.transaction_by_hash(tx_hash).await,
            Self::Mock(provider) => provider.transaction_by_hash(tx_hash).await,
        }
    }

    async fn code(&self, address: &str) -> anyhow::Result<String> {
        match self {
            Self::JsonRpc(provider) => provider.code(address).await,
            Self::Pool(pool) => pool.code(address).await,
            Self::Mock(provider) => provider.code(address).await,
        }
    }

    async fn fee_history(
        &self,
        block_count: u64,
        reward_percentiles: &[f64],
    ) -> anyhow::Result<RawFeeHistory> {
        match self {
            Self::JsonRpc(provider) => provider.fee_history(block_count, reward_percentiles).await,
            Self::Pool(pool) => pool.fee_history(block_count, reward_percentiles).await,
            Self::Mock(provider) => provider.fee_history(block_count, reward_percentiles).await,
        }
    }

    async fn transaction_count(&self, address: &str) -> anyhow::Result<u64> {
        match self {
            Self::JsonRpc(provider) => provider.transaction_count(address).await,
            Self::Pool(pool) => pool.transaction_count(address).await,
            Self::Mock(provider) => provider.transaction_count(address).await,
        }
    }

    async fn estimate_gas(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<u64> {
        match self {
            Self::JsonRpc(provider) => provider.estimate_gas(from, to, value_wei, data).await,
            Self::Pool(pool) => pool.estimate_gas(from, to, value_wei, data).await,
            Self::Mock(provider) => provider.estimate_gas(from, to, value_wei, data).await,
        }
    }

    async fn get_balance(&self, address: &str) -> anyhow::Result<u128> {
        match self {
            Self::JsonRpc(provider) => provider.get_balance(address).await,
            Self::Pool(pool) => pool.get_balance(address).await,
            Self::Mock(provider) => provider.get_balance(address).await,
        }
    }

    async fn storage_at(&self, address: &str, slot: &str) -> anyhow::Result<String> {
        match self {
            Self::JsonRpc(provider) => provider.storage_at(address, slot).await,
            Self::Pool(pool) => pool.storage_at(address, slot).await,
            Self::Mock(provider) => provider.storage_at(address, slot).await,
        }
    }

    async fn chain_id(&self) -> anyhow::Result<u64> {
        match self {
            Self::JsonRpc(provider) => provider.chain_id().await,
            Self::Pool(pool) => pool.chain_id().await,
            Self::Mock(provider) => provider.chain_id().await,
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

    #[tokio::test]
    async fn mock_broadcaster_returns_deterministic_hash() {
        let broadcaster = MockRawTxBroadcaster::new();

        let hash1 = broadcaster.send_raw_transaction("0x1234").await.unwrap();
        let hash2 = broadcaster.send_raw_transaction("0x1234").await.unwrap();

        assert_eq!(hash1, hash2);
        assert!(hash1.starts_with("0x"));
        assert_eq!(hash1.len(), 66);
        assert_eq!(broadcaster.sent_transactions().len(), 2);
    }

    #[tokio::test]
    async fn mock_broadcaster_rejects_invalid_payload() {
        let broadcaster = MockRawTxBroadcaster::new();

        let error = broadcaster
            .send_raw_transaction("0x12g4")
            .await
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("invalid raw transaction payload")
        );
    }

    #[tokio::test]
    async fn mock_chain_returns_fee_history_expectation_then_default() {
        let chain = MockChainReadProvider::new();
        chain.expect_fee_history(RawFeeHistory {
            oldest_block: 100,
            base_fee_per_gas: vec![1_000_000_000, 2_000_000_000],
            gas_used_ratio: vec![0.5, 0.6],
            reward: vec![vec![1_500_000_000]],
        });

        let expected = chain.fee_history(2, &[50.0]).await.unwrap();
        assert_eq!(expected.oldest_block, 100);
        assert_eq!(
            expected.base_fee_per_gas,
            vec![1_000_000_000, 2_000_000_000]
        );

        let fallback = chain.fee_history(2, &[50.0]).await.unwrap();
        assert_eq!(fallback, RawFeeHistory::default());
    }

    #[tokio::test]
    async fn json_rpc_fee_history_parses_response() {
        use httpmock::{Method::POST, MockServer};

        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/");
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "oldestBlock": "0x64",
                    "baseFeePerGas": ["0x3b9aca00", "0x3b9aca01"],
                    "gasUsedRatio": [0.5, 0.75],
                    "reward": [["0x59682f00"]]
                }
            }));
        });
        let provider = JsonRpcProvider::new(server.base_url()).unwrap();

        let history = provider.fee_history(2, &[50.0]).await.unwrap();

        assert_eq!(history.oldest_block, 100);
        assert_eq!(history.base_fee_per_gas, vec![1_000_000_000, 1_000_000_001]);
        assert_eq!(history.gas_used_ratio, vec![0.5, 0.75]);
        assert_eq!(history.reward, vec![vec![1_500_000_000]]);
    }

    #[tokio::test]
    async fn chain_read_backend_delegates_chain_id() {
        use httpmock::{Method::POST, MockServer};

        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_chainId"}"#);
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x2105"
            }));
        });
        let backend = ChainReadBackend::JsonRpc(JsonRpcProvider::new(server.base_url()).unwrap());
        assert_eq!(backend.chain_id().await.unwrap(), 8453);
    }
}
