use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use wallet::Signer;

pub const FLASHBOTS_MAINNET_RELAY: &str = "https://relay.flashbots.net";
pub const FLASHBOTS_SEPOLIA_RELAY: &str = "https://relay-sepolia.flashbots.net";
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Error)]
pub enum FlashbotsError {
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
        let signature = self.signer.sign_message(body)?;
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

#[derive(Debug, Clone)]
pub struct RelayClient {
    http: reqwest::Client,
    endpoints: Vec<String>,
    auth: FlashbotsAuth,
}

impl RelayClient {
    pub fn new(auth: FlashbotsAuth, endpoints: Vec<String>) -> Self {
        Self::with_timeout(auth, endpoints, Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS))
    }

    pub fn with_timeout(
        auth: FlashbotsAuth,
        endpoints: Vec<String>,
        timeout: Duration,
    ) -> Self {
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
            .map_err(|error| FlashbotsError::Http(error.to_string()))?;

        let status = response.status();
        let payload: serde_json::Value = response
            .json()
            .await
            .map_err(|error| FlashbotsError::InvalidResponse(error.to_string()))?;

        if !status.is_success() {
            return Err(FlashbotsError::Http(format!("status {}: {}", status, payload)).into());
        }

        if let Some(error) = payload.get("error") {
            let message = error
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown relay error");
            return Err(FlashbotsError::Relay(message.to_string()).into());
        }

        payload
            .get("result")
            .cloned()
            .ok_or_else(|| FlashbotsError::InvalidResponse("missing result field".to_string()).into())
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
        let endpoint = self
            .endpoints
            .first()
            .ok_or(FlashbotsError::NoEndpoints)?;
        self.send_bundle_to(endpoint, bundle).await
    }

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
        let endpoint = self
            .endpoints
            .first()
            .ok_or(FlashbotsError::NoEndpoints)?;
        let params = serde_json::json!([{
            "txs": bundle.txs,
            "blockNumber": format!("0x{:x}", bundle.block_number),
            "stateBlockNumber": "latest",
        }]);
        let result = self
            .post_signed(endpoint, "eth_callBundle", params)
            .await?;
        parse_simulation(&result)
    }
}

fn parse_bundle_hash(result: &serde_json::Value) -> anyhow::Result<String> {
    result
        .get("bundleHash")
        .and_then(|value| value.as_str())
        .map(|hash| hash.to_string())
        .ok_or_else(|| FlashbotsError::InvalidResponse("missing bundleHash".to_string()).into())
}

pub fn parse_simulation(result: &serde_json::Value) -> anyhow::Result<SimulationResult> {
    let success = result
        .get("success")
        .and_then(|value| value.as_bool())
        .ok_or_else(|| {
            FlashbotsError::InvalidResponse("simulation missing success field".to_string())
        })?;

    let error = result
        .get("error")
        .and_then(|value| value.as_str())
        .map(|message| message.to_string());

    let gas_used = result.get("results").and_then(|results| {
        results
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("gasUsed"))
            .and_then(|gas| gas.as_str())
            .and_then(|gas| u64::from_str_radix(gas.trim_start_matches("0x"), 16).ok())
    });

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

        let first = auth.sign_payload(body).unwrap();
        let second = auth.sign_payload(body).unwrap();

        assert_eq!(first, second);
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
    async fn send_bundle_posts_signed_request_and_parses_hash() {
        let relay = MockServer::start_async().await;
        let bundle_hash = format!("0x{}", "ab".repeat(32));
        let mock = relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .header_exists("X-Flashbots-Signature")
                    .json_body_partial(
                        r#"{"method":"eth_sendBundle","params":[{"blockNumber":"0x64"}]}"#,
                    );
                then.status(200)
                    .json_body(serde_json::json!({ "result": { "bundleHash": bundle_hash } }));
            })
            .await;

        let client = RelayClient::new(
            FlashbotsAuth::new(signer()),
            vec![relay.base_url()],
        );
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);

        let hash = client.send_bundle(&bundle).await.unwrap();

        assert_eq!(hash, format!("0x{}", "ab".repeat(32)));
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn send_bundle_propagates_relay_error() {
        let relay = MockServer::start_async().await;
        relay
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(200).json_body(serde_json::json!({
                    "error": { "code": -32000, "message": "unknown block" }
                }));
            })
            .await;

        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);

        let error = client.send_bundle(&bundle).await.unwrap_err();

        assert!(error.to_string().contains("unknown block"));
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
        let ok = submissions
            .iter()
            .find(|submission| submission.endpoint == healthy.base_url())
            .unwrap();
        assert_eq!(ok.bundle_hash.as_ref().unwrap(), "0xgood");
        let failed = submissions
            .iter()
            .find(|submission| submission.endpoint == failing.base_url())
            .unwrap();
        assert!(failed
            .bundle_hash
            .as_ref()
            .unwrap_err()
            .contains("slow builder"));
    }

    #[tokio::test]
    async fn simulate_bundle_posts_callbundle() {
        let relay = MockServer::start_async().await;
        let mock = relay
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/")
                    .json_body_partial(r#"{"method":"eth_callBundle"}"#);
                then.status(200).json_body(serde_json::json!({
                    "result": {
                        "success": true,
                        "results": [{ "gasUsed": "0x5208" }]
                    }
                }));
            })
            .await;

        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);

        let simulation = client.simulate_bundle(&bundle).await.unwrap();

        assert!(simulation.success);
        assert_eq!(simulation.gas_used, Some(21_000));
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn capture_request() {
        let relay = MockServer::start_async().await;
        let mock = relay
            .mock_async(|when, then| {
                when.method(POST).path("/");
                then.status(200)
                    .json_body(serde_json::json!({ "result": { "bundleHash": "0x1" } }));
            })
            .await;
        let client = RelayClient::new(FlashbotsAuth::new(signer()), vec![relay.base_url()]);
        let signed = wallet::Signer::from_private_key(&[7u8; 32], 11_155_111)
            .unwrap()
            .sign_eip1559(2, 1_000_000_000, 2_000_000_000, 21_000, Some("0x0000000000000000000000000000000000000001"), 0, &[], &[])
            .unwrap();
        let bundle = Bundle::new(vec![signed.raw_tx], 26_229_070);
        client.send_bundle(&bundle).await.unwrap();
        for request in relay.received_requests().iter() {
            eprintln!("HEADERS: {:?}", request.headers);
            eprintln!("BODY: {:?}", request.body);
        }
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn empty_endpoint_list_is_rejected() {
        let client = RelayClient::new(FlashbotsAuth::new(signer()), Vec::new());
        let bundle = Bundle::new(vec!["0xdead".to_string()], 100);

        assert!(client.send_bundle(&bundle).await.is_err());
        assert!(client.simulate_bundle(&bundle).await.is_err());
        assert!(client.send_bundle_all(&bundle).await.is_empty());
    }
}
