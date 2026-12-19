use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use rpc::ChainReadProvider;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// ERC-721 / ERC-20 `Transfer(address,address,uint256)` topic0.
pub const TRANSFER_TOPIC0: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
/// ERC-1155 `TransferSingle(address,address,address,uint256,uint256)` topic0.
pub const TRANSFER_SINGLE_TOPIC0: &str =
    "0xc3d58168c5ae7397731d063d5bbf3d657854427343f4c083240f7aacaa2d0f62";
/// ERC-1155 `TransferBatch(address,address,address,uint256[],uint256[])` topic0.
pub const TRANSFER_BATCH_TOPIC0: &str =
    "0x4a39dc06d4c0dbc64b70af90fd698a233a518aa5d07e595d983b8c0526c8f7fb";
/// Zero address topic (indicates a mint when `from == 0x0`).
pub const ZERO_TOPIC: &str = "0x0000000000000000000000000000000000000000000000000000000000000000";

/// `name()` selector = 0x06fdde03, `symbol()` selector = 0x95d89b41
const NAME_SELECTOR: &str = "0x06fdde03";
const SYMBOL_SELECTOR: &str = "0x95d89b41";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendingMint {
    pub contract: String,
    pub name: Option<String>,
    pub symbol: Option<String>,
    pub standard: String,
    pub total_mints: usize,
    pub unique_minters: usize,
    pub mints_per_block: f64,
    pub hype_score: usize,
    pub first_block: u64,
    pub last_block: u64,
    pub sample_tx_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadarScanReport {
    pub chain_id: u64,
    pub from_block: u64,
    pub to_block: u64,
    pub blocks_scanned: u64,
    pub raw_mint_logs: usize,
    pub trending: Vec<TrendingMint>,
}

#[derive(Debug, Deserialize)]
struct RawLog {
    address: String,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(rename = "blockNumber", default)]
    block_number: Option<String>,
    #[serde(rename = "transactionHash", default)]
    transaction_hash: Option<String>,
}

struct ContractAgg {
    standard: &'static str,
    total_mints: usize,
    minters: HashSet<String>,
    first_block: u64,
    last_block: u64,
    sample_tx_hash: Option<String>,
}

fn parse_hex_u64(s: &str) -> u64 {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).unwrap_or(0)
}

fn topic_to_address(topic: &str) -> Option<String> {
    let clean = topic.trim().trim_start_matches("0x");
    if clean.len() < 40 {
        return None;
    }
    Some(format!("0x{}", &clean[clean.len() - 40..]).to_ascii_lowercase())
}

fn decode_abi_string_short(hex_data: &str) -> Option<String> {
    let clean = hex_data.trim().trim_start_matches("0x");
    let bytes = hex::decode(clean).ok()?;
    if bytes.len() >= 64 && bytes[..24].iter().all(|&b| b == 0) {
        let offset = usize::try_from(u64::from_be_bytes(bytes[24..32].try_into().ok()?)).ok()?;
        if let Some(len_end) = offset.checked_add(32)
            && bytes.len() >= len_end
            && bytes[offset..offset + 24].iter().all(|&b| b == 0)
            && let Ok(len_bytes) = bytes[offset + 24..len_end].try_into()
            && let Ok(len) = usize::try_from(u64::from_be_bytes(len_bytes))
            && let Some(str_end) = len_end.checked_add(len)
            && len > 0
            && len <= 128
            && bytes.len() >= str_end
        {
            let s = String::from_utf8_lossy(&bytes[len_end..str_end])
                .trim()
                .to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    // bytes32 fallback for non-standard contracts
    if bytes.len() == 32 {
        let trimmed: Vec<u8> = bytes.into_iter().take_while(|&b| b != 0).collect();
        let s = String::from_utf8_lossy(&trimmed).trim().to_string();
        if !s.is_empty() && s.is_ascii() {
            return Some(s);
        }
    }
    None
}

async fn rpc_post(
    http: &reqwest::Client,
    rpc_url: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let resp: Value = http
        .post(rpc_url)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("RPC `{method}` request failed"))?
        .error_for_status()
        .with_context(|| format!("RPC `{method}` returned HTTP error"))?
        .json()
        .await
        .context("invalid JSON-RPC response")?;
    if let Some(err) = resp.get("error") {
        bail!("RPC `{method}` error: {err}");
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

/// Scans the latest `lookback_blocks` across a prioritized list of candidate RPC URLs,
/// automatically failing over if an endpoint rejects wildcard `eth_getLogs` or hits rate limits.
pub async fn scan_trending_mints_with_fallback<C: ChainReadProvider + ?Sized>(
    rpc_urls: &[String],
    chain: &C,
    chain_id: u64,
    lookback_blocks: u64,
    top_limit: usize,
) -> anyhow::Result<RadarScanReport> {
    if rpc_urls.is_empty() {
        bail!("no RPC endpoints provided for radar scan on chain {chain_id}");
    }
    let mut errors = Vec::new();
    for url in rpc_urls {
        match scan_trending_mints(url, chain, chain_id, lookback_blocks, top_limit).await {
            Ok(report) => return Ok(report),
            Err(err) => {
                errors.push(format!("{url}: {err}"));
            }
        }
    }
    bail!(
        "all RPC endpoint(s) failed eth_getLogs radar scan on chain {chain_id}: {}",
        errors.join(" | ")
    )
}

/// Scans the latest `lookback_blocks` (capped safely to 50) for ERC-721 & ERC-1155 mint events
/// (`from == 0x0`) and ranks contracts by mint velocity & unique minter count.
pub async fn scan_trending_mints<C: ChainReadProvider + ?Sized>(
    rpc_url: &str,
    chain: &C,
    chain_id: u64,
    lookback_blocks: u64,
    top_limit: usize,
) -> anyhow::Result<RadarScanReport> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default();

    let latest_hex = rpc_post(&http, rpc_url, "eth_blockNumber", json!([]))
        .await?
        .as_str()
        .map(ToString::to_string)
        .ok_or_else(|| anyhow!("missing block number hex from eth_blockNumber"))?;
    let to_block = parse_hex_u64(&latest_hex);
    let span = lookback_blocks.clamp(1, 50);
    let from_block = to_block.saturating_sub(span.saturating_sub(1));
    let from_hex = format!("0x{from_block:x}");
    let to_hex = format!("0x{to_block:x}");

    // 1. Fetch ERC-721 mint logs: Transfer(0x0, to, tokenId) -> 4 topics distinguishes ERC-721 from ERC-20 (3 topics)!
    let erc721_raw = rpc_post(
        &http,
        rpc_url,
        "eth_getLogs",
        json!([{
            "fromBlock": from_hex,
            "toBlock": to_hex,
            "topics": [TRANSFER_TOPIC0, ZERO_TOPIC]
        }]),
    )
    .await
    .map_err(|e| anyhow!("ERC-721 eth_getLogs query failed: {e}"))?;

    // 2. Fetch ERC-1155 TransferSingle & TransferBatch mint logs (`from == 0x0`)
    let erc1155_raw = rpc_post(
        &http,
        rpc_url,
        "eth_getLogs",
        json!([{
            "fromBlock": from_hex,
            "toBlock": to_hex,
            "topics": [[TRANSFER_SINGLE_TOPIC0, TRANSFER_BATCH_TOPIC0], Value::Null, ZERO_TOPIC]
        }]),
    )
    .await
    .map_err(|e| anyhow!("ERC-1155 eth_getLogs query failed: {e}"))?;

    let mut raw_mint_logs = 0usize;
    let mut agg: HashMap<String, ContractAgg> = HashMap::new();

    if let Ok(logs) = serde_json::from_value::<Vec<RawLog>>(erc721_raw) {
        for log in logs {
            // ERC-721 Transfer has 4 indexed topics: [sig, from, to, tokenId].
            // ERC-20 Transfer only has 3 topics -> skip ERC-20 token mints!
            if log.topics.len() != 4 {
                continue;
            }
            raw_mint_logs += 1;
            let contract = log.address.to_ascii_lowercase();
            let minter = topic_to_address(&log.topics[2]).unwrap_or_default();
            let blk = log
                .block_number
                .as_deref()
                .map(parse_hex_u64)
                .unwrap_or(to_block);
            let entry = agg.entry(contract).or_insert_with(|| ContractAgg {
                standard: "ERC-721",
                total_mints: 0,
                minters: HashSet::new(),
                first_block: blk,
                last_block: blk,
                sample_tx_hash: log.transaction_hash.clone(),
            });
            entry.total_mints += 1;
            if !minter.is_empty() {
                entry.minters.insert(minter);
            }
            entry.first_block = entry.first_block.min(blk);
            entry.last_block = entry.last_block.max(blk);
            if entry.sample_tx_hash.is_none() {
                entry.sample_tx_hash = log.transaction_hash;
            }
        }
    }

    if let Ok(logs) = serde_json::from_value::<Vec<RawLog>>(erc1155_raw) {
        for log in logs {
            if log.topics.len() < 4 {
                continue;
            }
            raw_mint_logs += 1;
            let contract = log.address.to_ascii_lowercase();
            let minter = topic_to_address(&log.topics[3]).unwrap_or_default();
            let blk = log
                .block_number
                .as_deref()
                .map(parse_hex_u64)
                .unwrap_or(to_block);
            let entry = agg.entry(contract).or_insert_with(|| ContractAgg {
                standard: "ERC-1155",
                total_mints: 0,
                minters: HashSet::new(),
                first_block: blk,
                last_block: blk,
                sample_tx_hash: log.transaction_hash.clone(),
            });
            entry.total_mints += 1;
            if !minter.is_empty() {
                entry.minters.insert(minter);
            }
            entry.first_block = entry.first_block.min(blk);
            entry.last_block = entry.last_block.max(blk);
            if entry.sample_tx_hash.is_none() {
                entry.sample_tx_hash = log.transaction_hash;
            }
        }
    }

    let blocks_scanned = to_block.saturating_sub(from_block) + 1;
    let mut ranked: Vec<TrendingMint> = agg
        .into_iter()
        .map(|(contract, a)| {
            let unique_minters = a.minters.len();
            let hype_score = unique_minters * 3 + a.total_mints;
            TrendingMint {
                contract,
                name: None,
                symbol: None,
                standard: a.standard.to_string(),
                total_mints: a.total_mints,
                unique_minters,
                mints_per_block: a.total_mints as f64 / blocks_scanned.max(1) as f64,
                hype_score,
                first_block: a.first_block,
                last_block: a.last_block,
                sample_tx_hash: a.sample_tx_hash,
            }
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.hype_score
            .cmp(&a.hype_score)
            .then_with(|| b.total_mints.cmp(&a.total_mints))
    });
    ranked.truncate(top_limit.clamp(1, 30));

    // Enrich top trending contracts with on-chain `name()` and `symbol()`
    for item in ranked.iter_mut().take(10) {
        if let Ok(raw) = chain.eth_call(&item.contract, NAME_SELECTOR).await {
            item.name = decode_abi_string_short(&raw);
        }
        if let Ok(raw) = chain.eth_call(&item.contract, SYMBOL_SELECTOR).await {
            item.symbol = decode_abi_string_short(&raw);
        }
    }

    Ok(RadarScanReport {
        chain_id,
        from_block,
        to_block,
        blocks_scanned,
        raw_mint_logs,
        trending: ranked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;
    use rpc::MockChainReadProvider;

    #[tokio::test]
    async fn radar_detects_trending_erc721_mints_and_ignores_erc20() {
        let server = MockServer::start();
        let hype_nft = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let erc20_tok = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        server.mock(|when, then| {
            when.method(POST).body_contains("eth_blockNumber");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x100"
            }));
        });

        server.mock(|when, then| {
            when.method(POST).body_contains(TRANSFER_TOPIC0);
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": [
                    {
                        "address": hype_nft,
                        "topics": [
                            TRANSFER_TOPIC0,
                            ZERO_TOPIC,
                            "0x0000000000000000000000001111111111111111111111111111111111111111",
                            "0x0000000000000000000000000000000000000000000000000000000000000001"
                        ],
                        "blockNumber": "0xfe",
                        "transactionHash": "0xtx1"
                    },
                    {
                        "address": hype_nft,
                        "topics": [
                            TRANSFER_TOPIC0,
                            ZERO_TOPIC,
                            "0x0000000000000000000000002222222222222222222222222222222222222222",
                            "0x0000000000000000000000000000000000000000000000000000000000000002"
                        ],
                        "blockNumber": "0xff",
                        "transactionHash": "0xtx2"
                    },
                    {
                        "address": erc20_tok,
                        "topics": [
                            TRANSFER_TOPIC0,
                            ZERO_TOPIC,
                            "0x0000000000000000000000003333333333333333333333333333333333333333"
                        ],
                        "blockNumber": "0xff",
                        "transactionHash": "0xtx3"
                    }
                ]
            }));
        });

        server.mock(|when, then| {
            when.method(POST).body_contains(TRANSFER_SINGLE_TOPIC0);
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": []
            }));
        });

        let mock_chain = MockChainReadProvider::default();
        let report = scan_trending_mints(&server.base_url(), &mock_chain, 8453, 5, 10)
            .await
            .unwrap();
        assert_eq!(report.trending.len(), 1);
        assert_eq!(report.trending[0].contract, hype_nft);
        assert_eq!(report.trending[0].total_mints, 2);
        assert_eq!(report.trending[0].unique_minters, 2);
        assert_eq!(report.trending[0].hype_score, 8);
    }

    #[tokio::test]
    async fn radar_tracks_erc1155_transfer_batch_backfills_tx_and_rejects_bad_abi_offsets() {
        assert!(decode_abi_string_short(&format!("0x{}", "ff".repeat(64))).is_none());

        let server = MockServer::start();
        let nft_1155 = "0xcccccccccccccccccccccccccccccccccccccccc";

        server.mock(|when, then| {
            when.method(POST).body_contains("eth_blockNumber");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x200"
            }));
        });
        server.mock(|when, then| {
            when.method(POST).body_contains(TRANSFER_TOPIC0);
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": []
            }));
        });
        server.mock(|when, then| {
            when.method(POST).body_contains(TRANSFER_BATCH_TOPIC0);
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": [
                    {
                        "address": nft_1155,
                        "topics": [
                            TRANSFER_BATCH_TOPIC0,
                            "0x0000000000000000000000001111111111111111111111111111111111111111",
                            ZERO_TOPIC,
                            "0x0000000000000000000000002222222222222222222222222222222222222222"
                        ],
                        "blockNumber": "0x1ff"
                    },
                    {
                        "address": nft_1155,
                        "topics": [
                            TRANSFER_BATCH_TOPIC0,
                            "0x0000000000000000000000001111111111111111111111111111111111111111",
                            ZERO_TOPIC,
                            "0x0000000000000000000000003333333333333333333333333333333333333333"
                        ],
                        "blockNumber": "0x200",
                        "transactionHash": "0xbatch_tx2"
                    }
                ]
            }));
        });

        let mock_chain = MockChainReadProvider::default();
        let report = scan_trending_mints(&server.base_url(), &mock_chain, 8453, 5, 10)
            .await
            .unwrap();
        assert_eq!(report.trending.len(), 1);
        assert_eq!(report.trending[0].standard, "ERC-1155");
        assert_eq!(report.trending[0].total_mints, 2);
        assert_eq!(
            report.trending[0].sample_tx_hash.as_deref(),
            Some("0xbatch_tx2")
        );
    }

    #[tokio::test]
    async fn radar_fallback_tries_next_endpoint_and_surfaces_rpc_error() {
        let bad = MockServer::start();
        bad.mock(|when, then| {
            when.method(POST).body_contains("eth_blockNumber");
            then.status(200)
                .json_body(json!({"jsonrpc":"2.0","id":1,"result":"0x10"}));
        });
        bad.mock(|when, then| {
            when.method(POST).body_contains("eth_getLogs");
            then.status(200).json_body(json!({
                "jsonrpc":"2.0",
                "id":1,
                "error":{"code":-32701,"message":"Please specify an address"}
            }));
        });

        let good = MockServer::start();
        good.mock(|when, then| {
            when.method(POST).body_contains("eth_blockNumber");
            then.status(200)
                .json_body(json!({"jsonrpc":"2.0","id":1,"result":"0x10"}));
        });
        good.mock(|when, then| {
            when.method(POST).body_contains("eth_getLogs");
            then.status(200)
                .json_body(json!({"jsonrpc":"2.0","id":1,"result":[]}));
        });

        let mock_chain = MockChainReadProvider::default();
        let urls = vec![bad.base_url(), good.base_url()];
        let rep = scan_trending_mints_with_fallback(&urls, &mock_chain, 8453, 5, 5)
            .await
            .unwrap();
        assert_eq!(rep.chain_id, 8453);

        let err = scan_trending_mints(&bad.base_url(), &mock_chain, 8453, 5, 5)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("Please specify an address"),
            "unexpected error: {err}"
        );
    }
}
