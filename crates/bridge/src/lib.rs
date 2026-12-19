use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const RELAY_API_BASE: &str = "https://api.relay.link";
pub const NATIVE_ZERO_CURRENCY: &str = "0x0000000000000000000000000000000000000000";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeQuoteRequest {
    pub origin_chain_id: u64,
    pub destination_chain_id: u64,
    pub user_address: String,
    pub recipient_address: String,
    pub amount_wei: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeTxStep {
    pub to: String,
    pub data: String,
    pub value_wei: String,
    pub chain_id: u64,
    pub gas_limit: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeQuote {
    pub provider: String,
    pub origin_chain_id: u64,
    pub destination_chain_id: u64,
    pub amount_in_wei: String,
    pub amount_out_wei: Option<String>,
    pub relayer_fee_usd: Option<String>,
    pub gas_fee_usd: Option<String>,
    pub time_estimate_secs: Option<u64>,
    pub request_id: Option<String>,
    pub tx_step: BridgeTxStep,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeExecutionOutcome {
    pub dry_run: bool,
    pub quote: BridgeQuote,
    pub simulated_ok: bool,
    pub tx_hash: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RelayBridgeClient {
    base_url: String,
    http: reqwest::Client,
}

impl Default for RelayBridgeClient {
    fn default() -> Self {
        Self::new(RELAY_API_BASE)
    }
}

impl RelayBridgeClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }

    /// Requests an instant intent-based cross-chain native ETH bridge / gas-refuel quote from Relay Protocol.
    pub async fn quote(&self, req: &BridgeQuoteRequest) -> anyhow::Result<BridgeQuote> {
        if req.origin_chain_id == req.destination_chain_id {
            bail!("origin and destination chains must be different");
        }
        if req.amount_wei == 0 {
            bail!("bridge amount must be > 0 wei");
        }

        let url = format!("{}/quote", self.base_url);
        let payload = json!({
            "user": req.user_address.trim(),
            "recipient": req.recipient_address.trim(),
            "originChainId": req.origin_chain_id,
            "destinationChainId": req.destination_chain_id,
            "originCurrency": NATIVE_ZERO_CURRENCY,
            "destinationCurrency": NATIVE_ZERO_CURRENCY,
            "amount": req.amount_wei.to_string(),
            "tradeType": "EXACT_INPUT",
            "useExternalLiquidity": false
        });

        let resp = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .json(&payload)
            .send()
            .await
            .context("Relay bridge quote HTTP request failed")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("Relay quote rejected ({status}): {text}");
        }
        let body: Value = resp.json().await.context("invalid Relay quote JSON")?;

        let steps = body
            .get("steps")
            .and_then(|v| v.as_array())
            .filter(|arr| !arr.is_empty())
            .ok_or_else(|| anyhow!("Relay quote response missing non-empty `steps` array"))?;
        if steps.len() > 1 {
            bail!(
                "multi-step Relay quotes ({} steps) are not supported by single-tx bridge execution",
                steps.len()
            );
        }
        let step0 = &steps[0];
        if let Some(kind) = step0.get("kind").and_then(|v| v.as_str())
            && !kind.eq_ignore_ascii_case("transaction")
        {
            bail!("unsupported Relay step kind `{kind}`; expected `transaction`");
        }
        let items = step0
            .get("items")
            .and_then(|v| v.as_array())
            .filter(|arr| !arr.is_empty())
            .ok_or_else(|| anyhow!("Relay quote step missing non-empty `items` array"))?;
        if items.len() > 1 {
            bail!(
                "multi-item Relay quote steps ({} items) are not supported by single-tx bridge execution",
                items.len()
            );
        }

        let tx_data = items[0]
            .get("data")
            .ok_or_else(|| anyhow!("Relay quote response missing `/steps/0/items/0/data`"))?;
        let to = tx_data
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Relay tx step missing `to` address"))?
            .to_string();
        let data = tx_data
            .get("data")
            .and_then(|v| v.as_str())
            .unwrap_or("0x")
            .to_string();
        let value_wei = match tx_data.get("value") {
            Some(v) if !v.is_null() => parse_wei_value(v)?,
            _ => req.amount_wei.to_string(),
        };
        let step_chain = match tx_data.get("chainId") {
            Some(v) if !v.is_null() => {
                let parsed = parse_u64_field(v)
                    .ok_or_else(|| anyhow!("invalid `chainId` in Relay tx step: {v}"))?;
                if parsed != req.origin_chain_id {
                    bail!(
                        "Relay quote chainId mismatch: expected origin chain {}, got {}",
                        req.origin_chain_id,
                        parsed
                    );
                }
                parsed
            }
            _ => req.origin_chain_id,
        };
        let gas_limit = tx_data.get("gas").and_then(parse_u64_field);

        let request_id = body
            .pointer("/steps/0/requestId")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let amount_out_wei = body
            .pointer("/details/currencyOut/amount")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let relayer_fee_usd = body
            .pointer("/fees/relayer/amountUsd")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let gas_fee_usd = body
            .pointer("/fees/gas/amountUsd")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let time_estimate_secs = body
            .pointer("/details/timeEstimate")
            .and_then(|v| v.as_u64());

        Ok(BridgeQuote {
            provider: "relay.link".to_string(),
            origin_chain_id: req.origin_chain_id,
            destination_chain_id: req.destination_chain_id,
            amount_in_wei: req.amount_wei.to_string(),
            amount_out_wei,
            relayer_fee_usd,
            gas_fee_usd,
            time_estimate_secs,
            request_id,
            tx_step: BridgeTxStep {
                to,
                data,
                value_wei,
                chain_id: step_chain,
                gas_limit,
            },
        })
    }
}

fn parse_wei_value(v: &Value) -> anyhow::Result<String> {
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            if hex_part.is_empty() {
                bail!("empty hex value in Relay tx step");
            }
            let val = u128::from_str_radix(hex_part, 16)
                .with_context(|| format!("invalid hex wei value `{trimmed}`"))?;
            return Ok(val.to_string());
        }
        let val = trimmed
            .parse::<u128>()
            .with_context(|| format!("invalid decimal wei value `{trimmed}`"))?;
        return Ok(val.to_string());
    }
    if let Some(n) = v.as_u64() {
        return Ok(n.to_string());
    }
    if v.is_number() {
        let raw = v.to_string();
        let val = raw
            .parse::<u128>()
            .with_context(|| format!("invalid numeric wei value `{raw}`"))?;
        return Ok(val.to_string());
    }
    bail!("unsupported wei value format in Relay tx step: {v}")
}

fn parse_u64_field(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            return u64::from_str_radix(hex_part, 16).ok();
        }
        return trimmed.parse::<u64>().ok();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    #[tokio::test]
    async fn parses_relay_cross_chain_bridge_quote() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/quote");
            then.status(200).json_body(json!({
                "steps": [{
                    "id": "deposit",
                    "requestId": "0xreq123",
                    "items": [{
                        "data": {
                            "to": "0xf70da97812cb96acdf810712aa562db8dfa3dbef",
                            "data": "0xabcd",
                            "value": "50000000000000000",
                            "chainId": 42161,
                            "gas": "45000"
                        }
                    }]
                }],
                "fees": {
                    "gas": { "amountUsd": "0.02" },
                    "relayer": { "amountUsd": "0.18" }
                },
                "details": {
                    "timeEstimate": 4,
                    "currencyOut": { "amount": "49850000000000000" }
                }
            }));
        });

        let client = RelayBridgeClient::new(server.base_url());
        let q = client
            .quote(&BridgeQuoteRequest {
                origin_chain_id: 42161,
                destination_chain_id: 8453,
                user_address: "0x1111111111111111111111111111111111111111".to_string(),
                recipient_address: "0x1111111111111111111111111111111111111111".to_string(),
                amount_wei: 50_000_000_000_000_000,
            })
            .await
            .unwrap();
        assert_eq!(q.provider, "relay.link");
        assert_eq!(q.time_estimate_secs, Some(4));
        assert_eq!(q.tx_step.to, "0xf70da97812cb96acdf810712aa562db8dfa3dbef");
        assert_eq!(q.tx_step.gas_limit, Some(45_000));
        assert_eq!(q.amount_out_wei.as_deref(), Some("49850000000000000"));
    }

    #[tokio::test]
    async fn relay_quote_validates_kind_chain_multistep_and_hex_value() {
        let req = BridgeQuoteRequest {
            origin_chain_id: 42161,
            destination_chain_id: 8453,
            user_address: "0x1111111111111111111111111111111111111111".to_string(),
            recipient_address: "0x1111111111111111111111111111111111111111".to_string(),
            amount_wei: 50_000_000_000_000_000,
        };

        // 1. Hex value parsing
        let s1 = MockServer::start();
        s1.mock(|when, then| {
            when.method(POST).path("/quote");
            then.status(200).json_body(json!({
                "steps": [{
                    "kind": "transaction",
                    "items": [{
                        "data": {
                            "to": "0xf70da97812cb96acdf810712aa562db8dfa3dbef",
                            "data": "0x",
                            "value": "0xb1a2bc2ec50000",
                            "chainId": 42161
                        }
                    }]
                }]
            }));
        });
        let q = RelayBridgeClient::new(s1.base_url())
            .quote(&req)
            .await
            .unwrap();
        assert_eq!(q.tx_step.value_wei, "50000000000000000");

        // 2. Rejects non-transaction kind
        let s2 = MockServer::start();
        s2.mock(|when, then| {
            when.method(POST).path("/quote");
            then.status(200).json_body(json!({
                "steps": [{
                    "kind": "signature",
                    "items": [{ "data": { "to": "0x0000000000000000000000000000000000000001", "chainId": 42161 } }]
                }]
            }));
        });
        assert!(
            RelayBridgeClient::new(s2.base_url())
                .quote(&req)
                .await
                .is_err()
        );

        // 3. Rejects chainId mismatch
        let s3 = MockServer::start();
        s3.mock(|when, then| {
            when.method(POST).path("/quote");
            then.status(200).json_body(json!({
                "steps": [{
                    "kind": "transaction",
                    "items": [{ "data": { "to": "0x0000000000000000000000000000000000000001", "chainId": 1 } }]
                }]
            }));
        });
        assert!(
            RelayBridgeClient::new(s3.base_url())
                .quote(&req)
                .await
                .is_err()
        );

        // 4. Rejects multi-step quotes
        let s4 = MockServer::start();
        s4.mock(|when, then| {
            when.method(POST).path("/quote");
            then.status(200).json_body(json!({
                "steps": [
                    { "kind": "transaction", "items": [{ "data": { "to": "0x0000000000000000000000000000000000000001", "chainId": 42161 } }] },
                    { "kind": "transaction", "items": [{ "data": { "to": "0x0000000000000000000000000000000000000002", "chainId": 42161 } }] }
                ]
            }));
        });
        assert!(
            RelayBridgeClient::new(s4.base_url())
                .quote(&req)
                .await
                .is_err()
        );
    }
}
