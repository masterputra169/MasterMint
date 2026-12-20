use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};
use thiserror::Error;
use wallet::Signer;

pub const FLASHBOTS_MAINNET_RELAY: &str = "https://relay.flashbots.net";
pub const FLASHBOTS_SEPOLIA_RELAY: &str = "https://relay-sepolia.flashbots.net";
pub const FLASHBOTS_PROTECT_MAINNET: &str = "https://rpc.flashbots.net";
pub const FLASHBOTS_PROTECT_SEPOLIA: &str = "https://rpc-sepolia.flashbots.net";
pub const BEAVERBUILD_RELAY: &str = "https://rpc.beaverbuild.org";
pub const TITAN_BUILDER_RELAY: &str = "https://rpc.titanbuilder.xyz";
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 5;

/// Default multi-builder Ethereum mainnet relay list (Flashbots + Titan + Beaverbuild).
pub fn multi_builder_endpoints() -> Vec<String> {
    vec![
        FLASHBOTS_MAINNET_RELAY.to_string(),
        TITAN_BUILDER_RELAY.to_string(),
        BEAVERBUILD_RELAY.to_string(),
    ]
}

#[derive(Debug, Error)]
pub enum MevError {
    #[error("http request failed: {0}")]
    Http(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("relay returned error: {0}")]
    Relay(String),
    #[error("signing failed: {0}")]
    Signing(#[from] wallet::WalletError),
    #[error("no relay endpoints configured")]
    NoEndpoints,
}

#[derive(Debug, Clone)]
pub struct FlashbotsAuth {
    signer: Signer,
}

impl FlashbotsAuth {
    pub fn new(signer: Signer) -> Self {
        Self { signer }
    }

    pub fn signer_address(&self) -> &str {
        self.signer.address()
    }

    pub fn sign_payload(&self, body: &str) -> anyhow::Result<String> {
        let body_hash = format!("0x{}", hex::encode(Keccak256::digest(body.as_bytes())));
        let signature = self.signer.sign_message(&body_hash)?;
        Ok(format!("{}:{}", self.signer.address(), signature))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bundle {
    pub txs: Vec<String>,
    pub block_number: u64,
}

impl Bundle {
    pub fn new(txs: Vec<String>, block_number: u64) -> Self {
        Self { txs, block_number }
    }

    pub fn cancel_with(cancel_tx: String, block_number: u64) -> Self {
        Self {
            txs: vec![cancel_tx],
            block_number,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSubmission {
    pub endpoint: String,
    pub bundle_hash: Result<String, String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SimulationResult {
    pub success: bool,
    pub error: Option<String>,
    pub gas_used: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BundleStats {
    pub is_simulated: bool,
    pub is_high_priority: bool,
    pub raw: serde_json::Value,
}

/// Multi-builder MEV & Private Transaction client supporting:
/// - Flashbots `eth_sendBundle` & `eth_callBundle`
/// - Flashbots Protect `eth_sendPrivateTransaction`
/// - MEV-Share `mev_sendBundle`
/// - Multi-builder parallel fan-out (`send_bundle_all`)
#[derive(Debug, Clone)]
pub struct RelayClient {
    http: reqwest::Client,
    endpoints: Vec<String>,
    auth: FlashbotsAuth,
}

impl RelayClient {
    pub fn new(auth: FlashbotsAuth, endpoints: Vec<String>) -> Self {
        Self::with_timeout(
            auth,
            endpoints,
            Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
        )
    }

    pub fn mainnet_builders(auth: FlashbotsAuth) -> Self {
        Self::new(
            auth,
            vec![
                FLASHBOTS_MAINNET_RELAY.to_string(),
                BEAVERBUILD_RELAY.to_string(),
                TITAN_BUILDER_RELAY.to_string(),
            ],
        )
    }

    pub fn sepolia(auth: FlashbotsAuth) -> Self {
        Self::new(auth, vec![FLASHBOTS_SEPOLIA_RELAY.to_string()])
    }

    pub fn with_timeout(auth: FlashbotsAuth, endpoints: Vec<String>, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_default();
        Self {
            http,
            endpoints,
            auth,
        }
    }

    pub fn endpoints(&self) -> &[String] {
        &self.endpoints
    }

    fn rpc_body(method: &str, params: serde_json::Value) -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        })
        .to_string()
    }

    async fn post_signed(
        &self,
        endpoint: &str,
        method: &str,
        params: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let body = Self::rpc_body(method, params);
        let auth_header = self.auth.sign_payload(&body)?;

        let response = self
            .http
            .post(endpoint)
            .header("Content-Type", "application/json")
            .header("X-Flashbots-Signature", auth_header)
            .body(body)
            .send()
            .await
            .map_err(|error| MevError::Http(error.to_string()))?;

        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| MevError::InvalidResponse(error.to_string()))?;

        if !status.is_success() {
            return Err(MevError::Http(format!("status {status}: {text}")).into());
        }

        let payload: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| MevError::InvalidResponse(error.to_string()))?;

        if let Some(error) = payload.get("error") {
            let message = error
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown relay error");
            return Err(MevError::Relay(message.to_string()).into());
        }

        payload
            .get("result")
            .cloned()
            .ok_or_else(|| MevError::InvalidResponse("missing result field".to_string()).into())
    }

    pub async fn send_bundle_to(&self, endpoint: &str, bundle: &Bundle) -> anyhow::Result<String> {
        let params = serde_json::json!([{
            "txs": bundle.txs,
            "blockNumber": format!("0x{:x}", bundle.block_number),
        }]);
        let result = self.post_signed(endpoint, "eth_sendBundle", params).await?;
        parse_bundle_hash(&result)
    }

    pub async fn send_bundle(&self, bundle: &Bundle) -> anyhow::Result<String> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        self.send_bundle_to(endpoint, bundle).await
    }

    /// Submit a single private transaction via Flashbots Protect (`eth_sendPrivateTransaction`).
    pub async fn send_private_transaction(
        &self,
        raw_tx: &str,
        max_block_number: Option<u64>,
        fast_mode: bool,
    ) -> anyhow::Result<String> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        let mut obj = serde_json::Map::new();
        obj.insert("tx".into(), serde_json::json!(raw_tx));
        if let Some(max_blk) = max_block_number {
            obj.insert(
                "maxBlockNumber".into(),
                serde_json::json!(format!("0x{max_blk:x}")),
            );
        }
        obj.insert(
            "preferences".into(),
            serde_json::json!({ "fast": fast_mode }),
        );
        let result = self
            .post_signed(
                endpoint,
                "eth_sendPrivateTransaction",
                serde_json::json!([serde_json::Value::Object(obj)]),
            )
            .await?;
        result.as_str().map(|s| s.to_string()).ok_or_else(|| {
            MevError::InvalidResponse("missing tx hash in private tx response".into()).into()
        })
    }

    /// Submit a MEV-Share bundle (`mev_sendBundle`) with privacy hints.
    pub async fn send_mev_share_bundle(&self, bundle: &Bundle) -> anyhow::Result<String> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        let body_txs: Vec<serde_json::Value> = bundle
            .txs
            .iter()
            .map(|tx| serde_json::json!({ "tx": tx, "canRevert": false }))
            .collect();
        let params = serde_json::json!([{
            "version": "v0.1",
            "inclusion": {
                "block": format!("0x{:x}", bundle.block_number),
                "maxBlock": format!("0x{:x}", bundle.block_number.saturating_add(5)),
            },
            "body": body_txs,
            "privacy": {
                "hints": ["hash"],
            }
        }]);
        let result = self.post_signed(endpoint, "mev_sendBundle", params).await?;
        parse_bundle_hash(&result)
    }

    /// Fan-out a bundle to all configured builders in parallel.
    pub async fn send_bundle_all(&self, bundle: &Bundle) -> Vec<BundleSubmission> {
        let mut tasks = Vec::new();
        for endpoint in &self.endpoints {
            let endpoint = endpoint.clone();
            let http = self.http.clone();
            let auth = self.auth.clone();
            let params = serde_json::json!([{
                "txs": bundle.txs,
                "blockNumber": format!("0x{:x}", bundle.block_number),
            }]);
            tasks.push(tokio::spawn(async move {
                let client = RelayClient {
                    http,
                    endpoints: Vec::new(),
                    auth,
                };
                let outcome = client
                    .post_signed(&endpoint, "eth_sendBundle", params)
                    .await
                    .and_then(|result| parse_bundle_hash(&result));
                (endpoint, outcome)
            }));
        }

        let mut submissions = Vec::new();
        for task in tasks {
            match task.await {
                Ok((endpoint, Ok(bundle_hash))) => submissions.push(BundleSubmission {
                    endpoint,
                    bundle_hash: Ok(bundle_hash),
                }),
                Ok((endpoint, Err(error))) => submissions.push(BundleSubmission {
                    endpoint,
                    bundle_hash: Err(error.to_string()),
                }),
                Err(join_error) => submissions.push(BundleSubmission {
                    endpoint: "unknown".to_string(),
                    bundle_hash: Err(join_error.to_string()),
                }),
            }
        }
        submissions
    }

    pub async fn simulate_bundle(&self, bundle: &Bundle) -> anyhow::Result<SimulationResult> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        let params = serde_json::json!([{
            "txs": bundle.txs,
            "blockNumber": format!("0x{:x}", bundle.block_number),
            "stateBlockNumber": "latest",
        }]);
        let result = self.post_signed(endpoint, "eth_callBundle", params).await?;
        parse_simulation(&result)
    }

    /// Simulates a bundle using MEV-Share `mev_simBundle` (sequential execution simulation
    /// against `parent_block`, falling back to `eth_callBundle` if unsupported by the relay).
    pub async fn simulate_mev_bundle(
        &self,
        bundle: &Bundle,
        parent_block: Option<&str>,
    ) -> anyhow::Result<SimulationResult> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        let body: Vec<serde_json::Value> = bundle
            .txs
            .iter()
            .map(|tx| serde_json::json!({ "tx": tx, "canRevert": false }))
            .collect();
        let params = serde_json::json!([{
            "version": "v0.1",
            "inclusion": {
                "block": format!("0x{:x}", bundle.block_number),
            },
            "body": body,
            "validity": {},
            "simOptions": {
                "parentBlock": parent_block.unwrap_or("latest"),
            }
        }]);
        match self.post_signed(endpoint, "mev_simBundle", params).await {
            Ok(result) => parse_simulation(&result),
            Err(_) => self.simulate_bundle(bundle).await,
        }
    }

    /// Pre-flight simulates the bundle sequentially first and aborts before broadcasting
    /// if any transaction reverts (preventing wasted slots/fees on sold-out drops).
    pub async fn simulate_and_send_bundle_all(
        &self,
        bundle: &Bundle,
    ) -> anyhow::Result<(SimulationResult, Vec<BundleSubmission>)> {
        let sim = self.simulate_mev_bundle(bundle, None).await?;
        if !sim.success {
            return Ok((sim, Vec::new()));
        }
        let subs = self.send_bundle_all(bundle).await;
        Ok((sim, subs))
    }

    pub async fn get_bundle_stats(
        &self,
        bundle_hash: &str,
        block_number: u64,
    ) -> anyhow::Result<BundleStats> {
        let endpoint = self.endpoints.first().ok_or(MevError::NoEndpoints)?;
        let params = serde_json::json!([{
            "bundleHash": bundle_hash,
            "blockNumber": format!("0x{block_number:x}"),
        }]);
        let result = self
            .post_signed(endpoint, "flashbots_getBundleStatsV2", params)
            .await?;
        Ok(BundleStats {
            is_simulated: result
                .get("isSimulated")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            is_high_priority: result
                .get("isHighPriority")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            raw: result,
        })
    }
}

fn parse_bundle_hash(result: &serde_json::Value) -> anyhow::Result<String> {
    result
        .get("bundleHash")
        .and_then(|value| value.as_str())
        .map(|hash| hash.to_string())
        .ok_or_else(|| MevError::InvalidResponse("missing bundleHash".to_string()).into())
}

fn parse_json_u64(value: &serde_json::Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    if let Some(s) = value.as_str() {
        let trimmed = s.trim();
        if let Some(hex_str) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            return u64::from_str_radix(hex_str, 16).ok();
        }
        return trimmed.parse::<u64>().ok();
    }
    None
}

pub fn parse_simulation(result: &serde_json::Value) -> anyhow::Result<SimulationResult> {
    let explicit_success = result.get("success").and_then(|value| value.as_bool());
    let results_arr = result.get("results").and_then(|v| v.as_array());

    if explicit_success.is_none() && results_arr.is_none() {
        return Err(MevError::InvalidResponse(
            "simulation missing success and results fields".to_string(),
        )
        .into());
    }

    let top_level_error = result
        .get("error")
        .and_then(|value| value.as_str())
        .filter(|s| !s.is_empty())
        .map(|message| message.to_string());

    let mut per_tx_error: Option<String> = None;
    let mut total_gas: u64 = 0;
    let mut saw_gas = false;

    if let Some(items) = results_arr {
        for item in items {
            if let Some(g) = item.get("gasUsed").and_then(parse_json_u64) {
                total_gas = total_gas.saturating_add(g);
                saw_gas = true;
            }
            if per_tx_error.is_none() {
                per_tx_error = item
                    .get("error")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        item.get("revert")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                    })
                    .map(|s| s.to_string());
            }
        }
    }

    let gas_used = if saw_gas {
        Some(total_gas)
    } else {
        result.get("totalGasUsed").and_then(parse_json_u64)
    };

    let error = top_level_error.or(per_tx_error);
    let success = match explicit_success {
        Some(flag) => flag && error.is_none(),
        None => error.is_none(),
    };

    Ok(SimulationResult {
        success,
        error,
        gas_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;
    use wallet::Signer;

    fn signer() -> Signer {
        Signer::from_private_key(&[11u8; 32], 11_155_111).unwrap()
    }

    #[test]
    fn auth_header_contains_address_and_signature() {
        let auth = FlashbotsAuth::new(signer());
        let body = "{\"jsonrpc\":\"2.0\"}";
        let header = auth.sign_payload(body).unwrap();
        let (address, signature) = header.split_once(':').unwrap();
        assert_eq!(address, auth.signer_address());
        assert!(signature.starts_with("0x"));
        assert_eq!(signature.len(), 132);
    }

    #[test]
    fn auth_signature_is_deterministic_for_same_body() {
        let auth = FlashbotsAuth::new(signer());
        let body = "{\"jsonrpc\":\"2.0\",\"method\":\"eth_sendBundle\"}";
        assert_eq!(
            auth.sign_payload(body).unwrap(),
            auth.sign_payload(body).unwrap()
        );
    }

    #[test]
    fn cancels_bundle_with_single_replacement_tx() {
        let bundle = Bundle::cancel_with("0xcancel".to_string(), 100);
        assert_eq!(bundle.txs, vec!["0xcancel".to_string()]);
        assert_eq!(bundle.block_number, 100);
    }

    #[test]
    fn parse_simulation_reads_results() {
        let payload = serde_json::json!({
            "success": false,
            "error": "tx failed",
            "results": [{ "gasUsed": "0x5208", "error": "revert" }],
        });
        let parsed = parse_simulation(&payload).unwrap();
        assert!(!parsed.success);
        assert_eq!(parsed.error.as_deref(), Some("tx failed"));
        assert_eq!(parsed.gas_used, Some(21_000));
        assert!(parse_simulation(&serde_json::json!({})).is_err());
    }

    #[tokio::test]
    async fn send_bundle_and_private_tx_and_mev_share() {
        let relay = MockServer::start_async().await;
        let bundle_hash = format!("0x{}", "ab".repeat(32));
        relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .header_exists("X-Flashbots-Signature")
                    .json_body_includes(r#"{"method":"eth_sendBundle"}"#);
                then.status(200)
                    .json_body(serde_json::json!({ "result": { "bundleHash": bundle_hash } }));
            })
            .await;
        relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_includes(r#"{"method":"eth_sendPrivateTransaction"}"#);
                then.status(200)
                    .json_body(serde_json::json!({ "result": "0xprivatehash" }));
            })
            .await;
        relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_includes(r#"{"method":"mev_sendBundle"}"#);
                then.status(200)
                    .json_body(serde_json::json!({ "result": { "bundleHash": "0xmevshare" } }));
            })
            .await;

        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);

        assert_eq!(
            client.send_bundle(&bundle).await.unwrap(),
            format!("0x{}", "ab".repeat(32))
        );
        assert_eq!(
            client
                .send_private_transaction("0x02dead", Some(110), true)
                .await
                .unwrap(),
            "0xprivatehash"
        );
        assert_eq!(
            client.send_mev_share_bundle(&bundle).await.unwrap(),
            "0xmevshare"
        );
    }

    #[tokio::test]
    async fn send_bundle_all_fans_out_and_reports_each_endpoint() {
        let healthy = MockServer::start_async().await;
        let failing = MockServer::start_async().await;
        healthy
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(200)
                    .json_body(serde_json::json!({ "result": { "bundleHash": "0xgood" } }));
            })
            .await;
        failing
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(200)
                    .json_body(serde_json::json!({ "error": { "message": "slow builder" } }));
            })
            .await;

        let client = RelayClient::new(
            FlashbotsAuth::new(signer()),
            vec![healthy.base_url(), failing.base_url()],
        );
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);
        let submissions = client.send_bundle_all(&bundle).await;
        assert_eq!(submissions.len(), 2);
        assert!(
            submissions
                .iter()
                .any(|s| s.bundle_hash.as_deref() == Ok("0xgood"))
        );
        assert!(submissions.iter().any(|s| s.bundle_hash.is_err()));
    }

    #[test]
    fn auth_header_signs_keccak256_hex_of_body() {
        let s = signer();
        let auth = FlashbotsAuth::new(s.clone());
        let body = "{\"jsonrpc\":\"2.0\",\"method\":\"eth_sendBundle\"}";
        let header = auth.sign_payload(body).unwrap();
        let (address, signature) = header.split_once(':').unwrap();
        assert_eq!(address, auth.signer_address());

        let expected_hash_str = format!("0x{}", hex::encode(Keccak256::digest(body.as_bytes())));
        let expected_sig = s.sign_message(&expected_hash_str).unwrap();
        assert_eq!(signature, expected_sig);
    }

    #[test]
    fn parse_simulation_handles_flashbots_eth_call_bundle_schema() {
        // Real Flashbots response omits top-level "success", uses integer gasUsed, and checks all results
        let ok_payload = serde_json::json!({
            "bundleHash": "0xabc",
            "totalGasUsed": 42000,
            "results": [
                { "gasUsed": 21000, "value": "0x" },
                { "gasUsed": 21000, "value": "0x" }
            ]
        });
        let ok = parse_simulation(&ok_payload).unwrap();
        assert!(ok.success);
        assert_eq!(ok.error, None);
        assert_eq!(ok.gas_used, Some(42_000));

        // Second tx reverts
        let fail_payload = serde_json::json!({
            "results": [
                { "gasUsed": 21000 },
                { "gasUsed": 30000, "error": "execution reverted", "revert": "Sold out" }
            ]
        });
        let fail = parse_simulation(&fail_payload).unwrap();
        assert!(!fail.success);
        assert_eq!(fail.error.as_deref(), Some("execution reverted"));
        assert_eq!(fail.gas_used, Some(51_000));
    }

    #[tokio::test]
    async fn non_json_http_error_reports_http_status() {
        let relay = MockServer::start_async().await;
        relay
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(502).body("<html>Bad Gateway</html>");
            })
            .await;

        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let bundle = Bundle::new(vec!["0xdead".to_string()], u64::MAX);
        let err = client.send_mev_share_bundle(&bundle).await.unwrap_err();
        assert!(err.to_string().contains("502"));
        assert!(err.to_string().contains("Bad Gateway"));
    }

    #[tokio::test]
    async fn empty_endpoint_list_is_rejected() {
        let client = RelayClient::new(FlashbotsAuth::new(signer()), Vec::new());
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);
        assert!(client.send_bundle(&bundle).await.is_err());
        assert!(client.simulate_bundle(&bundle).await.is_err());
        assert!(client.send_bundle_all(&bundle).await.is_empty());
    }

    #[tokio::test]
    async fn simulate_and_send_aborts_on_revert() {
        let relay = MockServer::start_async().await;
        let sim_mock = relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_includes(r#"{"method":"mev_simBundle"}"#);
                then.status(200).json_body(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "success": false,
                        "error": "MintQuantityExceedsMaxSupply",
                        "results": []
                    }
                }));
            })
            .await;
        let send_mock = relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_includes(r#"{"method":"eth_sendBundle"}"#);
                then.status(200).json_body(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "bundleHash": "0xabc" }
                }));
            })
            .await;

        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);
        let (sim, subs) = client.simulate_and_send_bundle_all(&bundle).await.unwrap();
        assert!(!sim.success);
        assert!(subs.is_empty());
        sim_mock.assert_calls_async(1).await;
        send_mock.assert_calls_async(0).await;
        assert_eq!(multi_builder_endpoints().len(), 3);
    }
}
