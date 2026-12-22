use std::sync::Arc;
use std::time::Instant;

use anyhow::anyhow;
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::{BlockProvider, ChainReadProvider, JsonRpcProvider, RawFeeHistory, RawTxBroadcaster};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcEndpointConfig {
    pub label: String,
    pub http_url: String,
    pub ws_url: Option<String>,
    pub priority: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointHealth {
    pub label: String,
    pub http_url: String,
    pub ws_url: Option<String>,
    pub healthy: bool,
    pub block_number: Option<u64>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

/// Multi-RPC HTTP + WebSocket pool with failover, latency benchmarking, and hedged broadcast.
#[derive(Clone, Debug)]
pub struct RpcPool {
    endpoints: Arc<Vec<(RpcEndpointConfig, JsonRpcProvider)>>,
}

impl RpcPool {
    pub fn from_configs(mut configs: Vec<RpcEndpointConfig>) -> anyhow::Result<Self> {
        configs.sort_by_key(|c| c.priority);
        let mut endpoints = Vec::with_capacity(configs.len());
        for cfg in configs {
            let provider = JsonRpcProvider::new(&cfg.http_url)?;
            endpoints.push((cfg, provider));
        }
        if endpoints.is_empty() {
            anyhow::bail!("rpc pool requires at least one endpoint");
        }
        Ok(Self {
            endpoints: Arc::new(endpoints),
        })
    }

    pub fn single(http_url: impl Into<String>, ws_url: Option<String>) -> anyhow::Result<Self> {
        let http = http_url.into();
        Self::from_configs(vec![RpcEndpointConfig {
            label: "primary".to_string(),
            http_url: http,
            ws_url,
            priority: 1,
        }])
    }

    pub fn endpoints(&self) -> Vec<RpcEndpointConfig> {
        self.endpoints.iter().map(|(c, _)| c.clone()).collect()
    }

    pub fn first_ws_url(&self) -> Option<String> {
        self.endpoints.iter().find_map(|(c, _)| c.ws_url.clone())
    }

    /// Execute `eth_getLogs` with hedged failover across endpoints in this pool.
    pub async fn get_logs(
        &self,
        filter: serde_json::Value,
    ) -> anyhow::Result<Vec<serde_json::Value>> {
        self.try_each(|p| {
            let filter = filter.clone();
            async move { p.get_logs(filter).await }
        })
        .await
    }

    /// Pre-warm DNS, TCP, and TLS connections on all RPC endpoints in parallel
    /// so subsequent broadcasts hit already-open sockets with zero handshake overhead.
    pub async fn warm_connections(&self) {
        let mut set = tokio::task::JoinSet::new();
        for (_, provider) in self.endpoints.iter() {
            let p = provider.clone();
            set.spawn(async move {
                let _ = p.chain_id().await;
            });
        }
        while set.join_next().await.is_some() {}
    }

    /// Benchmark all endpoints in parallel by calling `eth_blockNumber`.
    pub async fn benchmark_all(&self) -> Vec<EndpointHealth> {
        let mut handles = Vec::with_capacity(self.endpoints.len());
        for (cfg, provider) in self.endpoints.iter() {
            let cfg = cfg.clone();
            let provider = provider.clone();
            handles.push(tokio::spawn(async move {
                let start = Instant::now();
                match provider.current_block().await {
                    Ok(block) => EndpointHealth {
                        label: cfg.label,
                        http_url: cfg.http_url,
                        ws_url: cfg.ws_url,
                        healthy: true,
                        block_number: Some(block),
                        latency_ms: Some(start.elapsed().as_millis() as u64),
                        error: None,
                    },
                    Err(err) => EndpointHealth {
                        label: cfg.label,
                        http_url: cfg.http_url,
                        ws_url: cfg.ws_url,
                        healthy: false,
                        block_number: None,
                        latency_ms: None,
                        error: Some(err.to_string()),
                    },
                }
            }));
        }

        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Ok(health) = handle.await {
                results.push(health);
            }
        }
        results.sort_by_key(|h| h.latency_ms.unwrap_or(u64::MAX));
        results
    }

    /// Hedged broadcast: send `eth_sendRawTransaction` to all endpoints simultaneously,
    /// returning the first successful tx hash.
    pub async fn broadcast_raw_tx_hedged(&self, raw_tx: &str) -> anyhow::Result<String> {
        let mut set = tokio::task::JoinSet::new();
        for (cfg, provider) in self.endpoints.iter() {
            let raw = raw_tx.to_string();
            let label = cfg.label.clone();
            let provider = provider.clone();
            set.spawn(async move {
                let res = provider.send_raw_transaction(&raw).await;
                (label, res)
            });
        }

        let mut last_err = None;
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok((_, Ok(hash))) => {
                    set.abort_all();
                    return Ok(hash);
                }
                Ok((label, Err(err))) => {
                    last_err = Some(anyhow!("{label}: {err}"));
                }
                Err(join_err) => {
                    last_err = Some(anyhow!("broadcast task panicked: {join_err}"));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("no RPC endpoints available for broadcast")))
    }

    async fn try_each<T, F, Fut>(&self, mut op: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnMut(JsonRpcProvider) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        if self.endpoints.len() == 1 {
            return op(self.endpoints[0].1.clone()).await;
        }
        // Hedged parallel read across all healthy endpoints: return the fastest success
        // immediately and abort slower in-flight requests.
        let mut set = tokio::task::JoinSet::new();
        for (cfg, provider) in self.endpoints.iter() {
            let label = cfg.label.clone();
            let fut = op(provider.clone());
            set.spawn(async move { (label, fut.await) });
        }
        let mut last_err = None;
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok((_, Ok(val))) => {
                    set.abort_all();
                    return Ok(val);
                }
                Ok((label, Err(err))) => {
                    tracing::warn!(endpoint = %label, error = %err, "hedged RPC read failed");
                    last_err = Some(err);
                }
                Err(join_err) => {
                    last_err = Some(anyhow!("RPC read task panicked: {join_err}"));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("all RPC endpoints failed")))
    }
}

#[async_trait]
impl BlockProvider for RpcPool {
    async fn current_block(&self) -> anyhow::Result<u64> {
        self.try_each(|p| async move { p.current_block().await })
            .await
    }
}

#[async_trait]
impl ChainReadProvider for RpcPool {
    async fn eth_call(&self, to: &str, data: &str) -> anyhow::Result<String> {
        let to = to.to_string();
        let data = data.to_string();
        self.try_each(|p| {
            let to = to.clone();
            let data = data.clone();
            async move { p.eth_call(&to, &data).await }
        })
        .await
    }

    async fn code(&self, address: &str) -> anyhow::Result<String> {
        let address = address.to_string();
        self.try_each(|p| {
            let address = address.clone();
            async move { p.code(&address).await }
        })
        .await
    }

    async fn transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let tx_hash = tx_hash.to_string();
        self.try_each(|p| {
            let tx_hash = tx_hash.clone();
            async move { p.transaction_receipt(&tx_hash).await }
        })
        .await
    }

    async fn transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let tx_hash = tx_hash.to_string();
        self.try_each(|p| {
            let tx_hash = tx_hash.clone();
            async move { p.transaction_by_hash(&tx_hash).await }
        })
        .await
    }

    async fn transaction_count(&self, address: &str) -> anyhow::Result<u64> {
        let address = address.to_string();
        self.try_each(|p| {
            let address = address.clone();
            async move { p.transaction_count(&address).await }
        })
        .await
    }

    async fn fee_history(
        &self,
        block_count: u64,
        reward_percentiles: &[f64],
    ) -> anyhow::Result<RawFeeHistory> {
        let pcts = reward_percentiles.to_vec();
        self.try_each(|p| {
            let pcts = pcts.clone();
            async move { p.fee_history(block_count, &pcts).await }
        })
        .await
    }

    async fn get_balance(&self, address: &str) -> anyhow::Result<u128> {
        let address = address.to_string();
        self.try_each(|p| {
            let address = address.clone();
            async move { p.get_balance(&address).await }
        })
        .await
    }

    async fn estimate_gas(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<u64> {
        let from = from.map(|s| s.to_string());
        let to = to.to_string();
        let data = data.to_string();
        self.try_each(|p| {
            let from = from.clone();
            let to = to.clone();
            let data = data.clone();
            async move { p.estimate_gas(from.as_deref(), &to, value_wei, &data).await }
        })
        .await
    }

    async fn eth_call_with_from(
        &self,
        from: Option<&str>,
        to: &str,
        value_wei: u128,
        data: &str,
    ) -> anyhow::Result<String> {
        let from = from.map(|s| s.to_string());
        let to = to.to_string();
        let data = data.to_string();
        self.try_each(|p| {
            let from = from.clone();
            let to = to.clone();
            let data = data.clone();
            async move {
                p.eth_call_with_from(from.as_deref(), &to, value_wei, &data)
                    .await
            }
        })
        .await
    }

    async fn storage_at(&self, address: &str, slot: &str) -> anyhow::Result<String> {
        let address = address.to_string();
        let slot = slot.to_string();
        self.try_each(|p| {
            let address = address.clone();
            let slot = slot.clone();
            async move { p.storage_at(&address, &slot).await }
        })
        .await
    }

    async fn chain_id(&self) -> anyhow::Result<u64> {
        self.try_each(|p| async move { p.chain_id().await }).await
    }
}

#[async_trait]
impl RawTxBroadcaster for RpcPool {
    async fn send_raw_transaction(&self, raw_tx: &str) -> anyhow::Result<String> {
        self.broadcast_raw_tx_hedged(raw_tx).await
    }
}

// ---- WebSocket Streaming (`newHeads` & `newPendingTransactions`) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsBlockHead {
    pub number: u64,
    pub hash: Option<String>,
    pub timestamp: u64,
    pub base_fee_per_gas: Option<u128>,
}

#[derive(Debug, Clone)]
pub enum WsEvent {
    NewHead(WsBlockHead),
    PendingTxHash(String),
    Log(serde_json::Value),
    Disconnected(String),
}

/// Spawn a background WebSocket task subscribing to `newHeads` (and optionally `newPendingTransactions`).
pub fn spawn_ws_stream(
    ws_url: String,
    subscribe_pending: bool,
) -> (broadcast::Receiver<WsEvent>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = broadcast::channel(256);
    let handle = tokio::spawn(async move {
        let conn = match connect_async(&ws_url).await {
            Ok((stream, _)) => stream,
            Err(err) => {
                let _ = tx.send(WsEvent::Disconnected(format!("ws connect failed: {err}")));
                return;
            }
        };

        let (mut write, mut read) = conn.split();

        let sub_heads = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_subscribe",
            "params": ["newHeads"]
        })
        .to_string();
        if let Err(err) = write.send(Message::Text(sub_heads)).await {
            let _ = tx.send(WsEvent::Disconnected(format!(
                "subscribe newHeads failed: {err}"
            )));
            return;
        }

        if subscribe_pending {
            let sub_pending = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "eth_subscribe",
                "params": ["newPendingTransactions"]
            })
            .to_string();
            let _ = write.send(Message::Text(sub_pending)).await;
        }

        let mut heads_sub_id: Option<String> = None;
        let mut pending_sub_id: Option<String> = None;

        while let Some(msg) = read.next().await {
            match msg {
                Ok(Message::Ping(payload)) => {
                    if let Err(err) = write.send(Message::Pong(payload)).await {
                        let _ = tx.send(WsEvent::Disconnected(format!("ws pong failed: {err}")));
                        break;
                    }
                }
                Ok(Message::Text(text)) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                        if let Some(id) = val.get("id").and_then(|v| v.as_u64())
                            && let Some(sub_id) = val.get("result").and_then(|v| v.as_str())
                        {
                            match id {
                                1 => heads_sub_id = Some(sub_id.to_string()),
                                2 => pending_sub_id = Some(sub_id.to_string()),
                                _ => {}
                            }
                            continue;
                        }

                        if val.get("method").and_then(|m| m.as_str()) == Some("eth_subscription")
                            && let Some(params) = val.get("params")
                            && let Some(result) = params.get("result")
                        {
                            let sub_id = params.get("subscription").and_then(|s| s.as_str());
                            let is_pending =
                                pending_sub_id.is_some() && sub_id == pending_sub_id.as_deref();
                            let is_head =
                                heads_sub_id.is_some() && sub_id == heads_sub_id.as_deref();

                            if is_pending {
                                if let Some(tx_hash) = result
                                    .as_str()
                                    .or_else(|| result.get("hash").and_then(|v| v.as_str()))
                                {
                                    let _ = tx.send(WsEvent::PendingTxHash(tx_hash.to_string()));
                                }
                            } else if is_head {
                                if result.is_object() {
                                    let _ = tx.send(WsEvent::NewHead(parse_ws_block_head(result)));
                                }
                            } else if heads_sub_id.is_none() && pending_sub_id.is_none() {
                                if let Some(tx_hash) = result.as_str() {
                                    let _ = tx.send(WsEvent::PendingTxHash(tx_hash.to_string()));
                                } else if result.is_object() && result.get("parentHash").is_some() {
                                    let _ = tx.send(WsEvent::NewHead(parse_ws_block_head(result)));
                                }
                            }
                        }
                    }
                }
                Ok(Message::Close(_)) => {
                    let _ = tx.send(WsEvent::Disconnected("ws closed by peer".into()));
                    break;
                }
                Err(err) => {
                    let _ = tx.send(WsEvent::Disconnected(format!("ws read error: {err}")));
                    break;
                }
                _ => {}
            }
        }
    });
    (rx, handle)
}

fn parse_ws_block_head(result: &serde_json::Value) -> WsBlockHead {
    let number = result
        .get("number")
        .and_then(|v| v.as_str())
        .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0);
    let timestamp = result
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0);
    let base_fee_per_gas = result
        .get("baseFeePerGas")
        .and_then(|v| v.as_str())
        .and_then(|s| u128::from_str_radix(s.trim_start_matches("0x"), 16).ok());
    let hash = result
        .get("hash")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    WsBlockHead {
        number,
        hash,
        timestamp,
        base_fee_per_gas,
    }
}

/// Spawn a background WebSocket task subscribing to `logs` filtered by contract address and topic0.
pub fn spawn_ws_logs_stream(
    ws_url: String,
    contract: String,
    topic0: String,
) -> (broadcast::Receiver<WsEvent>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = broadcast::channel(256);
    let handle = tokio::spawn(async move {
        let conn = match connect_async(&ws_url).await {
            Ok((stream, _)) => stream,
            Err(err) => {
                let _ = tx.send(WsEvent::Disconnected(format!("ws connect failed: {err}")));
                return;
            }
        };

        let (mut write, mut read) = conn.split();

        let filter = if topic0.trim().is_empty() {
            serde_json::json!({ "address": contract })
        } else {
            serde_json::json!({ "address": contract, "topics": [topic0] })
        };
        let sub_logs = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_subscribe",
            "params": ["logs", filter]
        })
        .to_string();

        if let Err(err) = write.send(Message::Text(sub_logs)).await {
            let _ = tx.send(WsEvent::Disconnected(format!(
                "subscribe logs failed: {err}"
            )));
            return;
        }

        let mut logs_sub_id: Option<String> = None;

        while let Some(msg) = read.next().await {
            match msg {
                Ok(Message::Ping(payload)) => {
                    if let Err(err) = write.send(Message::Pong(payload)).await {
                        let _ = tx.send(WsEvent::Disconnected(format!("ws pong failed: {err}")));
                        break;
                    }
                }
                Ok(Message::Text(text)) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                        if val.get("id").and_then(|v| v.as_u64()) == Some(1)
                            && let Some(sub_id) = val.get("result").and_then(|v| v.as_str())
                        {
                            logs_sub_id = Some(sub_id.to_string());
                            continue;
                        }
                        if val.get("method").and_then(|m| m.as_str()) == Some("eth_subscription")
                            && let Some(params) = val.get("params")
                            && let Some(result) = params.get("result")
                        {
                            let sub_id = params.get("subscription").and_then(|s| s.as_str());
                            if logs_sub_id.is_none() || sub_id == logs_sub_id.as_deref() {
                                let _ = tx.send(WsEvent::Log(result.clone()));
                            }
                        }
                    }
                }
                Ok(Message::Close(_)) => {
                    let _ = tx.send(WsEvent::Disconnected("ws closed by peer".into()));
                    break;
                }
                Err(err) => {
                    let _ = tx.send(WsEvent::Disconnected(format!("ws read error: {err}")));
                    break;
                }
                _ => {}
            }
        }
    });
    (rx, handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    #[tokio::test]
    async fn rpc_pool_fails_over_and_benchmarks() {
        let broken = MockServer::start_async().await;
        let healthy = MockServer::start_async().await;

        broken
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(500).body("upstream down");
            })
            .await;

        healthy
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_includes(r#"{"method":"eth_blockNumber"}"#);
                then.status(200)
                    .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0x100" }));
            })
            .await;

        let pool = RpcPool::from_configs(vec![
            RpcEndpointConfig {
                label: "broken".into(),
                http_url: broken.base_url(),
                ws_url: None,
                priority: 1,
            },
            RpcEndpointConfig {
                label: "healthy".into(),
                http_url: healthy.base_url(),
                ws_url: None,
                priority: 2,
            },
        ])
        .unwrap();

        assert_eq!(pool.current_block().await.unwrap(), 256);

        let health = pool.benchmark_all().await;
        assert_eq!(health.len(), 2);
        assert!(health[0].healthy);
        assert_eq!(health[0].label, "healthy");
        assert!(!health[1].healthy);
    }

    #[tokio::test]
    async fn rpc_pool_hedged_broadcast_succeeds_if_any_node_accepts() {
        let bad = MockServer::start_async().await;
        let good = MockServer::start_async().await;

        bad.mock_async(|when, then| {
            when.method(POST).path("/");
            then.status(200).json_body(serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "error": { "code": -32000, "message": "rate limit" }
            }));
        })
        .await;

        good.mock_async(|when, then| {
            when.method(POST)
                .path("/")
                .json_body_includes(r#"{"method":"eth_sendRawTransaction"}"#);
            then.status(200)
                .json_body(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "0xabc123" }));
        })
        .await;

        let pool = RpcPool::from_configs(vec![
            RpcEndpointConfig {
                label: "bad".into(),
                http_url: bad.base_url(),
                ws_url: None,
                priority: 1,
            },
            RpcEndpointConfig {
                label: "good".into(),
                http_url: good.base_url(),
                ws_url: None,
                priority: 2,
            },
        ])
        .unwrap();

        let hash = pool.broadcast_raw_tx_hedged("0x02deadbeef").await.unwrap();
        assert_eq!(hash, "0xabc123");
    }
}
