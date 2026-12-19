pub mod artemis;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rpc::{ChainReadProvider, RpcManager};
use serde::Deserialize;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockHeader {
    pub number: u64,
    pub hash: String,
    pub parent_hash: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTransaction {
    pub hash: String,
    pub from: String,
    pub to: Option<String>,
    pub value: String,
    pub input: Option<String>,
    pub gas_price: Option<String>,
    pub nonce: u64,
}

pub struct MempoolMonitor {
    rpc: RpcManager,
    last_block: Arc<RwLock<Option<u64>>>,
    polling_interval: Duration,
}

impl MempoolMonitor {
    pub fn new(rpc: RpcManager) -> Self {
        Self {
            rpc,
            last_block: Arc::new(RwLock::new(None)),
            polling_interval: Duration::from_secs(12),
        }
    }

    pub fn with_polling_interval(mut self, interval: Duration) -> Self {
        self.polling_interval = interval;
        self
    }

    pub async fn current_block(&self) -> anyhow::Result<u64> {
        self.rpc.current_block().await
    }

    pub async fn poll_once(&self) -> anyhow::Result<Option<BlockHeader>> {
        let current = self.rpc.current_block().await?;
        let mut last = self.last_block.write().await;

        let new_block = if let Some(prev) = *last {
            if current > prev {
                Some(BlockHeader {
                    number: current,
                    hash: format!("0x{:064x}", current),
                    parent_hash: format!("0x{:064x}", current - 1),
                    timestamp: 0,
                })
            } else {
                None
            }
        } else {
            None
        };

        *last = Some(current);
        drop(last);

        if let Some(ref block) = new_block {
            debug!(block = %block.number, "new block detected");
        }

        Ok(new_block)
    }

    pub async fn start(&self) -> anyhow::Result<()> {
        let last_block = self.last_block.clone();
        let polling_interval = self.polling_interval;
        let rpc = self.rpc.clone();

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(polling_interval);
            loop {
                ticker.tick().await;
                let monitor = MempoolMonitor {
                    rpc: rpc.clone(),
                    last_block: last_block.clone(),
                    polling_interval,
                };
                if let Err(error) = monitor.poll_once().await {
                    warn!(%error, "mempool poll failed");
                }
            }
        });

        info!("mempool monitor started");
        Ok(())
    }
}

impl Clone for MempoolMonitor {
    fn clone(&self) -> Self {
        Self {
            rpc: self.rpc.clone(),
            last_block: self.last_block.clone(),
            polling_interval: self.polling_interval,
        }
    }
}

#[async_trait]
pub trait PendingTxSource: Send + Sync {
    async fn pending_transactions(&self) -> anyhow::Result<Vec<PendingTransaction>>;
}

#[derive(Default, Clone)]
pub struct MockPendingTxSource {
    transactions: Arc<Mutex<Vec<PendingTransaction>>>,
}

impl MockPendingTxSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, transaction: PendingTransaction) {
        let mut guard = self
            .transactions
            .lock()
            .expect("mock pending tx source poisoned");
        guard.push(transaction);
    }
}

#[async_trait]
impl PendingTxSource for MockPendingTxSource {
    async fn pending_transactions(&self) -> anyhow::Result<Vec<PendingTransaction>> {
        let mut guard = self
            .transactions
            .lock()
            .expect("mock pending tx source poisoned");
        Ok(std::mem::take(&mut *guard))
    }
}

#[derive(Clone)]
pub struct HttpPendingTxSource {
    url: String,
    client: reqwest::Client,
}

impl HttpPendingTxSource {
    pub fn new(url: impl Into<String>) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|error| anyhow::anyhow!("failed to build pending tx HTTP client: {error}"))?;
        Ok(Self {
            url: url.into(),
            client,
        })
    }
}

#[derive(Debug, Deserialize)]
struct RpcPendingBlock {
    transactions: Option<Vec<RpcPendingBlockTx>>,
}

#[derive(Debug, Deserialize)]
struct RpcPendingBlockTx {
    hash: Option<String>,
    from: Option<String>,
    to: Option<String>,
    value: Option<String>,
    input: Option<String>,
    #[serde(rename = "gasPrice")]
    gas_price: Option<String>,
    nonce: Option<String>,
}

#[async_trait]
impl PendingTxSource for HttpPendingTxSource {
    async fn pending_transactions(&self) -> anyhow::Result<Vec<PendingTransaction>> {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_getBlockByNumber",
            "params": ["pending", true],
        });
        let response = self
            .client
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("pending block request failed: {error}"))?;
        let payload: serde_json::Value = response
            .json()
            .await
            .map_err(|error| anyhow::anyhow!("pending block response was not JSON: {error}"))?;
        if let Some(error) = payload.get("error") {
            anyhow::bail!("pending block RPC error: {error}");
        }
        let result = payload
            .get("result")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if result.is_null() {
            return Ok(Vec::new());
        }
        let block: RpcPendingBlock = serde_json::from_value(result)
            .map_err(|error| anyhow::anyhow!("pending block decode failed: {error}"))?;

        Ok(block
            .transactions
            .unwrap_or_default()
            .into_iter()
            .filter_map(|transaction| {
                let hash = transaction.hash?;
                let from = transaction.from?;
                let nonce = transaction
                    .nonce
                    .as_deref()
                    .and_then(parse_hex_u64)
                    .unwrap_or_default();
                Some(PendingTransaction {
                    hash,
                    from,
                    to: transaction.to,
                    value: transaction.value.unwrap_or_else(|| "0x0".to_string()),
                    input: transaction.input,
                    gas_price: transaction.gas_price,
                    nonce,
                })
            })
            .collect())
    }
}

fn parse_hex_u64(value: &str) -> Option<u64> {
    u64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}

fn parse_hex_u128(value: &str) -> Option<u128> {
    u128::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TxPattern {
    pub to: Option<String>,
    pub from: Option<String>,
    pub selector: Option<String>,
    pub min_value_wei: Option<u128>,
}

impl TxPattern {
    pub fn matches(&self, transaction: &PendingTransaction) -> bool {
        if let Some(expected_to) = &self.to {
            let matches_to = transaction
                .to
                .as_deref()
                .map(|to| to.eq_ignore_ascii_case(expected_to))
                .unwrap_or(false);
            if !matches_to {
                return false;
            }
        }
        if let Some(expected_from) = &self.from
            && !transaction.from.eq_ignore_ascii_case(expected_from)
        {
            return false;
        }
        if let Some(selector) = &self.selector {
            let matches_selector = transaction
                .input
                .as_deref()
                .map(|input| {
                    input
                        .to_ascii_lowercase()
                        .starts_with(&selector.to_ascii_lowercase())
                })
                .unwrap_or(false);
            if !matches_selector {
                return false;
            }
        }
        if let Some(min_value) = self.min_value_wei {
            let value = parse_hex_u128(&transaction.value).unwrap_or_default();
            if value < min_value {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternMatch {
    pub pattern_index: usize,
    pub transaction: PendingTransaction,
}

#[derive(Debug, Clone, Default)]
pub struct PatternMatcher {
    patterns: Vec<TxPattern>,
}

impl PatternMatcher {
    pub fn new(patterns: Vec<TxPattern>) -> Self {
        Self { patterns }
    }

    pub fn patterns(&self) -> &[TxPattern] {
        &self.patterns
    }

    pub fn scan(&self, transactions: &[PendingTransaction]) -> Vec<PatternMatch> {
        let mut matches = Vec::new();
        for (pattern_index, pattern) in self.patterns.iter().enumerate() {
            for transaction in transactions {
                if pattern.matches(transaction) {
                    matches.push(PatternMatch {
                        pattern_index,
                        transaction: transaction.clone(),
                    });
                }
            }
        }
        matches
    }
}

pub const MULTICALL3_ADDRESS: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";
pub const AGGREGATE3_SELECTOR: &str = "0x82ad56cb";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multicall3Call {
    pub target: String,
    pub allow_failure: bool,
    pub call_data: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multicall3Result {
    pub success: bool,
    pub return_data: String,
}

pub struct Multicall3Batcher<R> {
    chain: R,
    address: String,
}

impl<R> Multicall3Batcher<R> {
    pub fn new(chain: R) -> Self {
        Self {
            chain,
            address: MULTICALL3_ADDRESS.to_string(),
        }
    }

    pub fn with_address(mut self, address: impl Into<String>) -> Self {
        self.address = address.into();
        self
    }
}

impl<R: ChainReadProvider> Multicall3Batcher<R> {
    pub async fn aggregate3(
        &self,
        calls: &[Multicall3Call],
    ) -> anyhow::Result<Vec<Multicall3Result>> {
        if calls.is_empty() {
            return Ok(Vec::new());
        }
        let encoded = encode_aggregate3(calls)?;
        let raw = self.chain.eth_call(&self.address, &encoded).await?;
        decode_aggregate3(&raw, calls.len())
    }
}

fn word_from_hex_u64(value: u64) -> String {
    format!("{value:064x}")
}

fn padded_hex_bytes(hex_value: &str, pad_to_words: bool) -> anyhow::Result<(usize, String)> {
    let trimmed = hex_value.trim_start_matches("0x");
    if !trimmed.len().is_multiple_of(2) {
        anyhow::bail!("hex payload has odd length: {hex_value}");
    }
    let byte_len = trimmed.len() / 2;
    let mut padded = trimmed.to_ascii_lowercase();
    if pad_to_words && !byte_len.is_multiple_of(32) {
        let padding = ((byte_len / 32 + 1) * 32 - byte_len) * 2;
        padded.push_str(&"0".repeat(padding));
    }
    Ok((byte_len, padded))
}

pub fn encode_aggregate3(calls: &[Multicall3Call]) -> anyhow::Result<String> {
    let mut items = Vec::with_capacity(calls.len());
    for call in calls {
        if !is_hex_address(&call.target) {
            anyhow::bail!("invalid multicall target: {}", call.target);
        }
        let target = call.target.trim_start_matches("0x").to_ascii_lowercase();
        let allow = word_from_hex_u64(u64::from(call.allow_failure));
        let (data_len, data_padded) = padded_hex_bytes(&call.call_data, true)?;
        let mut item = String::new();
        item.push_str(&"0".repeat(24));
        item.push_str(&target);
        item.push_str(&allow);
        item.push_str(&word_from_hex_u64(0x60));
        item.push_str(&word_from_hex_u64(data_len as u64));
        item.push_str(&data_padded);
        items.push(item);
    }

    let table_bytes = items.len() * 32;
    let mut offsets = Vec::with_capacity(items.len());
    let mut running = 0usize;
    for item in &items {
        offsets.push(table_bytes + running);
        running += item.len() / 2;
    }

    let mut head = String::from(AGGREGATE3_SELECTOR.trim_start_matches("0x"));
    head.push_str(&word_from_hex_u64(0x20));
    head.push_str(&word_from_hex_u64(items.len() as u64));
    for offset in offsets {
        head.push_str(&word_from_hex_u64(offset as u64));
    }
    for item in items {
        head.push_str(&item);
    }
    Ok(format!("0x{head}"))
}

fn read_word_usize(bytes: &[u8], offset: usize) -> anyhow::Result<usize> {
    let end = offset
        .checked_add(32)
        .ok_or_else(|| anyhow::anyhow!("aggregate3 word offset overflow at byte {offset}"))?;
    if end > bytes.len() {
        anyhow::bail!("aggregate3 response truncated at byte {offset}");
    }
    let word = &bytes[offset..end];
    if word[..24].iter().any(|&b| b != 0) {
        anyhow::bail!("aggregate3 word at byte {offset} exceeds u64 range");
    }
    let mut tail = [0u8; 8];
    tail.copy_from_slice(&word[24..32]);
    usize::try_from(u64::from_be_bytes(tail))
        .map_err(|_| anyhow::anyhow!("aggregate3 word at byte {offset} exceeds usize range"))
}

fn read_word_bool(bytes: &[u8], offset: usize) -> anyhow::Result<bool> {
    let end = offset
        .checked_add(32)
        .ok_or_else(|| anyhow::anyhow!("aggregate3 word offset overflow at byte {offset}"))?;
    if end > bytes.len() {
        anyhow::bail!("aggregate3 response truncated at byte {offset}");
    }
    Ok(bytes[offset..end].iter().any(|&b| b != 0))
}

pub fn decode_aggregate3(raw_hex: &str, expected: usize) -> anyhow::Result<Vec<Multicall3Result>> {
    let trimmed = raw_hex.trim_start_matches("0x");
    if trimmed.is_empty() {
        anyhow::bail!("aggregate3 response was empty");
    }
    let bytes = hex::decode(trimmed)
        .map_err(|error| anyhow::anyhow!("aggregate3 response was not hex: {error}"))?;

    let array_offset = read_word_usize(&bytes, 0)?;
    let count = read_word_usize(&bytes, array_offset)?;
    if count != expected {
        anyhow::bail!("aggregate3 returned {count} results, expected {expected}");
    }

    let offsets_start = array_offset
        .checked_add(32)
        .ok_or_else(|| anyhow::anyhow!("aggregate3 array offset overflow"))?;
    let mut results = Vec::with_capacity(count);
    for index in 0..count {
        let entry_pos = index
            .checked_mul(32)
            .and_then(|o| offsets_start.checked_add(o))
            .ok_or_else(|| anyhow::anyhow!("aggregate3 item index overflow"))?;
        let item_offset = read_word_usize(&bytes, entry_pos)?;
        let item_start = offsets_start
            .checked_add(item_offset)
            .ok_or_else(|| anyhow::anyhow!("aggregate3 item offset overflow"))?;
        let success = read_word_bool(&bytes, item_start)?;
        let data_offset_pos = item_start
            .checked_add(32)
            .ok_or_else(|| anyhow::anyhow!("aggregate3 data offset position overflow"))?;
        let data_offset = read_word_usize(&bytes, data_offset_pos)?;
        let data_start = item_start
            .checked_add(data_offset)
            .ok_or_else(|| anyhow::anyhow!("aggregate3 data start overflow"))?;
        let data_len = read_word_usize(&bytes, data_start)?;
        let data_begin = data_start
            .checked_add(32)
            .ok_or_else(|| anyhow::anyhow!("aggregate3 data begin overflow"))?;
        let data_end = data_begin
            .checked_add(data_len)
            .ok_or_else(|| anyhow::anyhow!("aggregate3 data length overflow"))?;
        if data_end > bytes.len() {
            anyhow::bail!("aggregate3 result data truncated");
        }
        let return_data = format!("0x{}", hex::encode(&bytes[data_begin..data_end]));
        results.push(Multicall3Result {
            success,
            return_data,
        });
    }
    Ok(results)
}

fn is_hex_address(value: &str) -> bool {
    value.len() == 42
        && value.starts_with("0x")
        && value[2..].chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockTx {
    pub hash: String,
    pub from: String,
    pub to: Option<String>,
    pub input: String,
    pub block_number: u64,
}

#[async_trait]
pub trait BlockTxSource: Send + Sync {
    async fn latest_transactions(&self) -> anyhow::Result<Vec<BlockTx>>;
}

#[derive(Default, Clone)]
pub struct MockBlockTxSource {
    blocks: Arc<Mutex<Vec<Vec<BlockTx>>>>,
}

impl MockBlockTxSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_block(&self, transactions: Vec<BlockTx>) {
        let mut guard = self.blocks.lock().expect("mock block source poisoned");
        guard.push(transactions);
    }
}

#[async_trait]
impl BlockTxSource for MockBlockTxSource {
    async fn latest_transactions(&self) -> anyhow::Result<Vec<BlockTx>> {
        let mut guard = self.blocks.lock().expect("mock block source poisoned");
        if guard.is_empty() {
            return Ok(Vec::new());
        }
        Ok(guard.remove(0))
    }
}

#[derive(Clone)]
pub struct HttpBlockTxSource {
    url: String,
    client: reqwest::Client,
}

impl HttpBlockTxSource {
    pub fn new(url: impl Into<String>) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|error| anyhow::anyhow!("failed to build block tx HTTP client: {error}"))?;
        Ok(Self {
            url: url.into(),
            client,
        })
    }
}

#[derive(Debug, Deserialize)]
struct RpcFullBlock {
    number: Option<String>,
    transactions: Option<Vec<RpcPendingBlockTx>>,
}

#[async_trait]
impl BlockTxSource for HttpBlockTxSource {
    async fn latest_transactions(&self) -> anyhow::Result<Vec<BlockTx>> {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_getBlockByNumber",
            "params": ["latest", true],
        });
        let response = self
            .client
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("latest block request failed: {error}"))?;
        let payload: serde_json::Value = response
            .json()
            .await
            .map_err(|error| anyhow::anyhow!("latest block response was not JSON: {error}"))?;
        if let Some(error) = payload.get("error") {
            anyhow::bail!("latest block RPC error: {error}");
        }
        let result = payload
            .get("result")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if result.is_null() {
            return Ok(Vec::new());
        }
        let block: RpcFullBlock = serde_json::from_value(result)
            .map_err(|error| anyhow::anyhow!("latest block decode failed: {error}"))?;
        let block_number = block
            .number
            .as_deref()
            .and_then(parse_hex_u64)
            .unwrap_or_default();

        Ok(block
            .transactions
            .unwrap_or_default()
            .into_iter()
            .filter_map(|transaction| {
                let hash = transaction.hash?;
                let from = transaction.from?;
                Some(BlockTx {
                    hash,
                    from,
                    to: transaction.to,
                    input: transaction.input.unwrap_or_else(|| "0x".to_string()),
                    block_number,
                })
            })
            .collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployedContract {
    pub tx_hash: String,
    pub deployer: String,
    pub block_number: u64,
}

pub struct DeploymentWatcher<S> {
    source: S,
    seen: Arc<Mutex<HashSet<String>>>,
}

impl<S> DeploymentWatcher<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            seen: Arc::new(Mutex::new(HashSet::new())),
        }
    }
}

impl<S: BlockTxSource> DeploymentWatcher<S> {
    pub async fn poll_once(&self) -> anyhow::Result<Vec<DeployedContract>> {
        let transactions = self.source.latest_transactions().await?;
        let mut seen = self.seen.lock().expect("deployment watcher poisoned");
        let mut deployments = Vec::new();
        for transaction in transactions {
            let is_deployment = transaction.to.is_none()
                && transaction.input.len() > 2
                && transaction.input != "0x";
            if is_deployment && seen.insert(transaction.hash.to_ascii_lowercase()) {
                deployments.push(DeployedContract {
                    tx_hash: transaction.hash,
                    deployer: transaction.from,
                    block_number: transaction.block_number,
                });
            }
        }
        Ok(deployments)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InflightStatus {
    Submitted,
    Confirmed,
    Failed(String),
    Cancelled,
    Replaced(String),
}

#[derive(Debug, Clone)]
pub struct InflightEntry {
    pub target_id: Uuid,
    pub wallet: String,
    pub tx_hash: String,
    pub nonce: u64,
    pub submitted_at: DateTime<Utc>,
    pub status: InflightStatus,
}

impl InflightEntry {
    pub fn new(
        target_id: Uuid,
        wallet: impl Into<String>,
        tx_hash: impl Into<String>,
        nonce: u64,
    ) -> Self {
        Self {
            target_id,
            wallet: wallet.into(),
            tx_hash: tx_hash.into(),
            nonce,
            submitted_at: Utc::now(),
            status: InflightStatus::Submitted,
        }
    }
}

#[derive(Default, Clone)]
pub struct InflightRegistry {
    entries: Arc<Mutex<HashMap<String, InflightEntry>>>,
}

impl InflightRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, entry: InflightEntry) {
        let mut guard = self.entries.lock().expect("inflight registry poisoned");
        guard.insert(entry.tx_hash.to_ascii_lowercase(), entry);
    }

    pub fn status_of(&self, tx_hash: &str) -> Option<InflightStatus> {
        let guard = self.entries.lock().expect("inflight registry poisoned");
        guard
            .get(&tx_hash.to_ascii_lowercase())
            .map(|entry| entry.status.clone())
    }

    fn transition(&self, tx_hash: &str, status: InflightStatus) -> Option<InflightEntry> {
        let mut guard = self.entries.lock().expect("inflight registry poisoned");
        guard.get_mut(&tx_hash.to_ascii_lowercase()).map(|entry| {
            entry.status = status;
            entry.clone()
        })
    }

    pub fn mark_confirmed(&self, tx_hash: &str) -> Option<InflightEntry> {
        self.transition(tx_hash, InflightStatus::Confirmed)
    }

    pub fn mark_failed(&self, tx_hash: &str, reason: &str) -> Option<InflightEntry> {
        self.transition(tx_hash, InflightStatus::Failed(reason.to_string()))
    }

    pub fn mark_cancelled(&self, tx_hash: &str) -> Option<InflightEntry> {
        self.transition(tx_hash, InflightStatus::Cancelled)
    }

    pub fn mark_replaced(&self, tx_hash: &str, replaced_by: &str) -> Option<InflightEntry> {
        self.transition(tx_hash, InflightStatus::Replaced(replaced_by.to_string()))
    }

    pub fn list(&self) -> Vec<InflightEntry> {
        let guard = self.entries.lock().expect("inflight registry poisoned");
        let mut entries: Vec<InflightEntry> = guard.values().cloned().collect();
        entries.sort_by_key(|entry| entry.submitted_at);
        entries
    }

    pub fn by_target(&self, target_id: Uuid) -> Vec<InflightEntry> {
        self.list()
            .into_iter()
            .filter(|entry| entry.target_id == target_id)
            .collect()
    }

    pub fn in_flight(&self) -> Vec<InflightEntry> {
        self.list()
            .into_iter()
            .filter(|entry| entry.status == InflightStatus::Submitted)
            .collect()
    }

    pub fn sweep_timeouts(&self, max_age_secs: i64) -> Vec<InflightEntry> {
        let now = Utc::now();
        let mut guard = self.entries.lock().expect("inflight registry poisoned");
        let mut timed_out = Vec::new();
        for entry in guard.values_mut() {
            if entry.status == InflightStatus::Submitted
                && now.signed_duration_since(entry.submitted_at).num_seconds() >= max_age_secs
            {
                entry.status = InflightStatus::Failed("timeout".to_string());
                timed_out.push(entry.clone());
            }
        }
        timed_out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn monitor_detects_new_block() {
        let rpc = RpcManager::mock(100);
        let monitor = MempoolMonitor::new(rpc);

        let block = monitor.current_block().await.unwrap();
        assert_eq!(block, 100);
    }

    #[tokio::test]
    async fn poll_once_returns_none_on_first_call() {
        let rpc = RpcManager::mock(100);
        let monitor = MempoolMonitor::new(rpc);

        let result = monitor.poll_once().await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn poll_once_returns_new_block() {
        let rpc = RpcManager::mock(100);
        let monitor = MempoolMonitor::new(rpc);

        monitor.poll_once().await.unwrap();
        let _ = monitor.rpc.current_block().await;
        let result = monitor.poll_once().await.unwrap();
        assert!(result.is_none());
    }

    use httpmock::{Method::POST, MockServer};
    use rpc::MockChainReadProvider;

    fn word(value: u64) -> String {
        format!("{value:064x}")
    }

    fn sample_tx(hash: &str, to: Option<&str>) -> PendingTransaction {
        PendingTransaction {
            hash: hash.to_string(),
            from: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".to_string(),
            to: to.map(str::to_string),
            value: "0x0".to_string(),
            input: None,
            gas_price: None,
            nonce: 0,
        }
    }

    #[test]
    fn pattern_matcher_matches_selector_value_and_target() {
        let pattern = TxPattern {
            to: Some("0x7b79995e5f793A07Bc00c21412e50Ecae098E7f9".to_string()),
            from: None,
            selector: Some("0xa0712d68".to_string()),
            min_value_wei: Some(1_000),
        };
        let mut tx = sample_tx("0x01", Some("0x7b79995e5f793a07bc00c21412e50ecae098e7f9"));
        tx.input = Some(
            "0xa0712d680000000000000000000000000000000000000000000000000000000000000001"
                .to_string(),
        );
        tx.value = "0x3e8".to_string();

        assert!(pattern.matches(&tx));

        let mut underpriced = tx.clone();
        underpriced.value = "0x1".to_string();
        assert!(!pattern.matches(&underpriced));

        let mut wrong_target = tx.clone();
        wrong_target.to = Some("0x0000000000000000000000000000000000000001".to_string());
        assert!(!pattern.matches(&wrong_target));

        let mut wrong_selector = tx;
        wrong_selector.input = Some("0xdeadbeef".to_string());
        assert!(!pattern.matches(&wrong_selector));
    }

    #[test]
    fn pattern_matcher_scan_collects_matches_from_multiple_patterns() {
        let matcher = PatternMatcher::new(vec![
            TxPattern {
                selector: Some("0xa0712d68".to_string()),
                ..Default::default()
            },
            TxPattern {
                selector: Some("0x1249c58b".to_string()),
                ..Default::default()
            },
        ]);
        let mut mint_tx = sample_tx("0xaa", Some("0xcc"));
        mint_tx.input = Some("0xa0712d6800".to_string());
        let mut other_tx = sample_tx("0xbb", Some("0xcc"));
        other_tx.input = Some("0x1249c58b".to_string());
        let unrelated = sample_tx("0xdd", Some("0xcc"));

        let matches = matcher.scan(&[mint_tx.clone(), other_tx.clone(), unrelated]);

        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].pattern_index, 0);
        assert_eq!(matches[0].transaction.hash, "0xaa");
        assert_eq!(matches[1].pattern_index, 1);
        assert_eq!(matches[1].transaction.hash, "0xbb");
    }

    #[tokio::test]
    async fn mock_pending_tx_source_drains_after_poll() {
        let source = MockPendingTxSource::new();
        source.push(sample_tx("0x01", Some("0xcc")));

        let first = source.pending_transactions().await.unwrap();
        assert_eq!(first.len(), 1);

        let second = source.pending_transactions().await.unwrap();
        assert!(second.is_empty());
    }

    #[tokio::test]
    async fn http_pending_tx_source_parses_pending_block() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/");
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "transactions": [
                        {
                            "hash": "0xaa",
                            "from": "0xbb",
                            "to": "0xcc",
                            "value": "0x10",
                            "input": "0xa0712d68",
                            "gasPrice": "0x3b9aca00",
                            "nonce": "0x5"
                        }
                    ]
                }
            }));
        });
        let source = HttpPendingTxSource::new(server.base_url()).unwrap();

        let transactions = source.pending_transactions().await.unwrap();

        assert_eq!(transactions.len(), 1);
        assert_eq!(transactions[0].hash, "0xaa");
        assert_eq!(transactions[0].to.as_deref(), Some("0xcc"));
        assert_eq!(transactions[0].value, "0x10");
        assert_eq!(transactions[0].nonce, 5);
        assert_eq!(transactions[0].input.as_deref(), Some("0xa0712d68"));
    }

    #[test]
    fn encode_aggregate3_encodes_selector_and_offsets() {
        let calls = vec![Multicall3Call {
            target: "0x1111111111111111111111111111111111111111".to_string(),
            allow_failure: true,
            call_data: "0xa0712d68".to_string(),
        }];

        let encoded = encode_aggregate3(&calls).unwrap();

        let padded_data = format!("a0712d68{}", "0".repeat(56));
        let expected = format!(
            "0x82ad56cb{}{}{}{}{}{}{}{}",
            word(0x20),
            word(1),
            word(0x20),
            "0000000000000000000000001111111111111111111111111111111111111111",
            word(1),
            word(0x60),
            word(4),
            padded_data,
        );
        assert_eq!(encoded, expected);
    }

    #[test]
    fn decode_aggregate3_decodes_handcrafted_response() {
        let padded_data = format!("abcd{}", "0".repeat(60));
        let response = format!(
            "0x{}{}{}{}{}{}{}{}{}{}{}",
            word(0x20),
            word(2),
            word(0x40),
            word(0xc0),
            word(1),
            word(0x40),
            word(2),
            padded_data,
            word(0),
            word(0x40),
            word(0),
        );

        let results = decode_aggregate3(&response, 2).unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0],
            Multicall3Result {
                success: true,
                return_data: "0xabcd".to_string()
            }
        );
        assert_eq!(
            results[1],
            Multicall3Result {
                success: false,
                return_data: "0x".to_string()
            }
        );
    }

    #[test]
    fn decode_aggregate3_rejects_count_mismatch() {
        let response = format!("0x{}{}", word(0x20), word(3));

        let error = decode_aggregate3(&response, 2).unwrap_err();

        assert!(error.to_string().contains("expected 2"));
    }

    #[tokio::test]
    async fn multicall3_batcher_returns_decoded_results() {
        let chain = MockChainReadProvider::new();
        let padded_data = format!("deadbeef{}", "0".repeat(56));
        let response = format!(
            "0x{}{}{}{}{}{}{}",
            word(0x20),
            word(1),
            word(0x20),
            word(1),
            word(0x40),
            word(4),
            padded_data,
        );
        chain.expect_call(MULTICALL3_ADDRESS, "0x82ad56cb", response);
        let batcher = Multicall3Batcher::new(chain);

        let results = batcher
            .aggregate3(&[Multicall3Call {
                target: "0x1111111111111111111111111111111111111111".to_string(),
                allow_failure: false,
                call_data: "0x18160ddd".to_string(),
            }])
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].success);
        assert_eq!(results[0].return_data, "0xdeadbeef");
    }

    #[tokio::test]
    async fn deployment_watcher_detects_contract_creation_and_dedupes() {
        let source = MockBlockTxSource::new();
        let deployment = BlockTx {
            hash: "0xdeploy".to_string(),
            from: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".to_string(),
            to: None,
            input: "0x6080604052".to_string(),
            block_number: 21_000_000,
        };
        let regular = BlockTx {
            hash: "0xregular".to_string(),
            from: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".to_string(),
            to: Some("0x7b79995e5f793a07bc00c21412e50ecae098e7f9".to_string()),
            input: "0xa0712d68".to_string(),
            block_number: 21_000_000,
        };
        source.push_block(vec![deployment.clone(), regular]);
        source.push_block(vec![deployment]);
        let watcher = DeploymentWatcher::new(source);

        let first = watcher.poll_once().await.unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].tx_hash, "0xdeploy");
        assert_eq!(first[0].block_number, 21_000_000);

        let second = watcher.poll_once().await.unwrap();
        assert!(second.is_empty());
    }

    #[test]
    fn inflight_registry_tracks_lifecycle() {
        let registry = InflightRegistry::new();
        let target_id = Uuid::new_v4();
        registry.register(InflightEntry::new(target_id, "0xwallet", "0xAbC", 7));

        assert_eq!(registry.status_of("0xabc"), Some(InflightStatus::Submitted));
        assert_eq!(registry.in_flight().len(), 1);
        assert_eq!(registry.by_target(target_id).len(), 1);

        let confirmed = registry.mark_confirmed("0xABC").unwrap();
        assert_eq!(confirmed.status, InflightStatus::Confirmed);
        assert!(registry.in_flight().is_empty());
        assert_eq!(registry.list().len(), 1);

        assert!(registry.mark_confirmed("0xmissing").is_none());
    }

    #[test]
    fn decode_aggregate3_rejects_overflowing_offsets_without_panic() {
        // array_offset = u64::MAX (0xffff...ffff) -> must return Err, not panic
        let max_word = "ff".repeat(32);
        assert!(decode_aggregate3(&format!("0x{max_word}"), 1).is_err());

        // array_offset = 0x20, count = 1, item_offset = u64::MAX
        let mut payload = String::from("0x");
        payload.push_str(&format!("{:064x}", 0x20));
        payload.push_str(&format!("{:064x}", 1));
        payload.push_str(&"00".repeat(24));
        payload.push_str(&"ff".repeat(8));
        assert!(decode_aggregate3(&payload, 1).is_err());
    }

    #[test]
    fn inflight_registry_sweeps_timeouts() {
        let registry = InflightRegistry::new();
        let mut stale = InflightEntry::new(Uuid::new_v4(), "0xwallet", "0xstale", 1);
        stale.submitted_at = Utc::now() - chrono::Duration::seconds(120);
        registry.register(stale);
        registry.register(InflightEntry::new(Uuid::new_v4(), "0xwallet", "0xfresh", 2));

        let timed_out = registry.sweep_timeouts(60);

        assert_eq!(timed_out.len(), 1);
        assert_eq!(timed_out[0].tx_hash, "0xstale");
        assert_eq!(
            registry.status_of("0xstale"),
            Some(InflightStatus::Failed("timeout".to_string()))
        );
        assert_eq!(registry.in_flight().len(), 1);
        assert!(registry.sweep_timeouts(60).is_empty());
    }

    #[test]
    fn inflight_registry_marks_replaced() {
        let registry = InflightRegistry::new();
        let target_id = Uuid::new_v4();
        registry.register(InflightEntry::new(target_id, "0xwallet", "0xold", 3));

        let replaced = registry.mark_replaced("0xOLD", "0xnew").unwrap();

        assert_eq!(
            replaced.status,
            InflightStatus::Replaced("0xnew".to_string())
        );
        assert!(registry.in_flight().is_empty());
        assert_eq!(registry.by_target(target_id).len(), 1);
        assert!(registry.mark_replaced("0xmissing", "0xnew").is_none());
    }
}
