use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use chrono::Utc;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha3::{Digest, Keccak256};
use wallet::Signer;

/// Canonical Seaport 1.6 deployment across Ethereum, Base, Arbitrum, Optimism, Polygon, BNB, Sepolia.
pub const SEAPORT_1_6_ADDRESS: &str = "0x0000000000000068f116a894984e2db1123eb395";
/// Canonical OpenSea Conduit Key for Seaport 1.6 listings.
pub const OPENSEA_CONDUIT_KEY: &str =
    "0x0000007b02230091a7ed01230072f7006a004d60a8d4e71d599b8104250f0000";
/// OpenSea signed zone (v2) / zero zone fallback.
pub const ZERO_ADDRESS: &str = "0x0000000000000000000000000000000000000000";
pub const ZERO_BYTES32: &str = "0x0000000000000000000000000000000000000000000000000000000000000000";
pub const OPENSEA_FEE_RECIPIENT: &str = "0x0000a26b00c1f0df003000390027140000faa719";
pub const OPENSEA_DEFAULT_FEE_BPS: u16 = 250; // 2.5%

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum ItemType {
    Native = 0,
    Erc20 = 1,
    Erc721 = 2,
    Erc1155 = 3,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OfferItem {
    pub item_type: u8,
    pub token: String,
    pub identifier_or_criteria: String,
    pub start_amount: String,
    pub end_amount: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConsiderationItem {
    pub item_type: u8,
    pub token: String,
    pub identifier_or_criteria: String,
    pub start_amount: String,
    pub end_amount: String,
    pub recipient: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrderParameters {
    pub offerer: String,
    pub zone: String,
    pub offer: Vec<OfferItem>,
    pub consideration: Vec<ConsiderationItem>,
    pub order_type: u8,
    pub start_time: String,
    pub end_time: String,
    pub zone_hash: String,
    pub salt: String,
    pub conduit_key: String,
    pub total_original_consideration_items: usize,
    pub counter: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedSeaportListing {
    pub chain_id: u64,
    pub protocol_address: String,
    pub order_hash: String,
    pub eip712_digest: String,
    pub signature: String,
    pub parameters: OrderParameters,
    pub profit_estimate: ProfitEstimate,
    pub submitted_order_hash: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfitEstimate {
    pub listing_price_wei: String,
    pub listing_price_eth: f64,
    pub marketplace_fee_wei: String,
    pub royalty_fee_wei: String,
    pub seller_net_wei: String,
    pub seller_net_eth: f64,
    pub mint_cost_wei: Option<String>,
    pub net_profit_eth: Option<f64>,
    pub roi_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListingBuildRequest {
    pub chain_id: u64,
    pub collection_contract: String,
    pub token_id: String,
    pub is_erc1155: bool,
    pub quantity: u64,
    pub price_wei: u128,
    pub duration_secs: u64,
    pub marketplace_fee_bps: u16,
    pub royalty_bps: u16,
    pub royalty_recipient: Option<String>,
    pub counter: u64,
    pub mint_cost_wei: Option<u128>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketStats {
    pub query: String,
    pub chain: String,
    pub source: String,
    pub floor_price_eth: Option<f64>,
    pub best_offer_weth: Option<f64>,
    pub total_volume_eth: Option<f64>,
    pub num_owners: Option<u64>,
    pub listed_count: Option<u64>,
    pub instant_flip_spread_eth: Option<f64>,
}

/// Computes seller net proceeds and optional net profit / ROI against mint cost.
pub fn estimate_listing_profit(
    price_wei: u128,
    marketplace_fee_bps: u16,
    royalty_bps: u16,
    mint_cost_wei: Option<u128>,
) -> ProfitEstimate {
    let mp_fee = price_wei.saturating_mul(marketplace_fee_bps as u128) / 10_000;
    let royalty_fee = price_wei.saturating_mul(royalty_bps as u128) / 10_000;
    let seller_net = price_wei.saturating_sub(mp_fee).saturating_sub(royalty_fee);

    let listing_eth = price_wei as f64 / 1e18;
    let seller_net_eth = seller_net as f64 / 1e18;
    let (net_profit_eth, roi_pct) = match mint_cost_wei {
        Some(cost) => {
            let cost_eth = cost as f64 / 1e18;
            let profit = seller_net_eth - cost_eth;
            let roi = if cost > 0 {
                Some((profit / cost_eth) * 100.0)
            } else {
                None
            };
            (Some(profit), roi)
        }
        None => (None, None),
    };

    ProfitEstimate {
        listing_price_wei: price_wei.to_string(),
        listing_price_eth: listing_eth,
        marketplace_fee_wei: mp_fee.to_string(),
        royalty_fee_wei: royalty_fee.to_string(),
        seller_net_wei: seller_net.to_string(),
        seller_net_eth,
        mint_cost_wei: mint_cost_wei.map(|c| c.to_string()),
        net_profit_eth,
        roi_pct,
    }
}

fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak256::new();
    hasher.update(data);
    hasher.finalize().into()
}

fn encode_address(addr: &str) -> anyhow::Result<[u8; 32]> {
    let clean = addr.trim().trim_start_matches("0x");
    let raw = hex::decode(clean).with_context(|| format!("invalid hex address `{addr}`"))?;
    if raw.len() != 20 {
        bail!("expected 20-byte address, got {} bytes", raw.len());
    }
    let mut out = [0u8; 32];
    out[12..32].copy_from_slice(&raw);
    Ok(out)
}

fn encode_bytes32(hex_str: &str) -> anyhow::Result<[u8; 32]> {
    let clean = hex_str.trim().trim_start_matches("0x");
    let raw = hex::decode(clean).with_context(|| format!("invalid bytes32 `{hex_str}`"))?;
    if raw.len() != 32 {
        bail!("expected 32-byte value, got {} bytes", raw.len());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn encode_u256_dec(val: &str) -> anyhow::Result<[u8; 32]> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        bail!("uint256 value must not be empty");
    }
    if let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex_part.is_empty() {
            bail!("empty hex uint256 `{trimmed}`");
        }
        if hex_part.len() > 64 {
            bail!(
                "hex uint256 `{trimmed}` exceeds 32 bytes ({} hex digits)",
                hex_part.len()
            );
        }
        let padded = format!("{hex_part:0>64}");
        let raw = hex::decode(padded).context("invalid hex uint256")?;
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        return Ok(out);
    }
    // Support arbitrary decimal uint256 up to 2^256-1 via big-endian base-10 accumulation
    let mut out = [0u8; 32];
    for ch in trimmed.chars() {
        let d = ch
            .to_digit(10)
            .ok_or_else(|| anyhow!("invalid decimal uint256 `{trimmed}`"))?;
        let mut carry = d;
        for byte in out.iter_mut().rev() {
            let v = (*byte as u32) * 10 + carry;
            *byte = (v & 0xff) as u8;
            carry = v >> 8;
        }
        if carry != 0 {
            bail!("uint256 overflow for `{trimmed}`");
        }
    }
    Ok(out)
}

fn encode_u64(val: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[24..32].copy_from_slice(&val.to_be_bytes());
    out
}

/// Computes the exact Seaport 1.6 EIP-712 Domain Separator.
pub fn seaport_domain_separator(chain_id: u64, protocol_address: &str) -> anyhow::Result<[u8; 32]> {
    let domain_typehash = keccak256(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let name_hash = keccak256(b"Seaport");
    let version_hash = keccak256(b"1.6");
    let mut buf = Vec::with_capacity(32 * 5);
    buf.extend_from_slice(&domain_typehash);
    buf.extend_from_slice(&name_hash);
    buf.extend_from_slice(&version_hash);
    buf.extend_from_slice(&encode_u64(chain_id));
    buf.extend_from_slice(&encode_address(protocol_address)?);
    Ok(keccak256(&buf))
}

/// Computes the exact Seaport 1.6 EIP-712 `OrderComponents` struct hash (`orderHash`).
pub fn seaport_order_hash(params: &OrderParameters) -> anyhow::Result<[u8; 32]> {
    let offer_item_typehash = keccak256(
        b"OfferItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount)",
    );
    let consideration_item_typehash = keccak256(
        b"ConsiderationItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount,address recipient)",
    );
    let order_typehash = keccak256(
        b"OrderComponents(address offerer,address zone,OfferItem[] offer,ConsiderationItem[] consideration,uint8 orderType,uint256 startTime,uint256 endTime,bytes32 zoneHash,uint256 salt,bytes32 conduitKey,uint256 counter)ConsiderationItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount,address recipient)OfferItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount)",
    );

    let mut offer_hashes = Vec::with_capacity(params.offer.len() * 32);
    for item in &params.offer {
        let mut enc = Vec::with_capacity(32 * 6);
        enc.extend_from_slice(&offer_item_typehash);
        enc.extend_from_slice(&encode_u64(item.item_type as u64));
        enc.extend_from_slice(&encode_address(&item.token)?);
        enc.extend_from_slice(&encode_u256_dec(&item.identifier_or_criteria)?);
        enc.extend_from_slice(&encode_u256_dec(&item.start_amount)?);
        enc.extend_from_slice(&encode_u256_dec(&item.end_amount)?);
        offer_hashes.extend_from_slice(&keccak256(&enc));
    }
    let offer_array_hash = keccak256(&offer_hashes);

    let mut cons_hashes = Vec::with_capacity(params.consideration.len() * 32);
    for item in &params.consideration {
        let mut enc = Vec::with_capacity(32 * 7);
        enc.extend_from_slice(&consideration_item_typehash);
        enc.extend_from_slice(&encode_u64(item.item_type as u64));
        enc.extend_from_slice(&encode_address(&item.token)?);
        enc.extend_from_slice(&encode_u256_dec(&item.identifier_or_criteria)?);
        enc.extend_from_slice(&encode_u256_dec(&item.start_amount)?);
        enc.extend_from_slice(&encode_u256_dec(&item.end_amount)?);
        enc.extend_from_slice(&encode_address(&item.recipient)?);
        cons_hashes.extend_from_slice(&keccak256(&enc));
    }
    let cons_array_hash = keccak256(&cons_hashes);

    let mut order_enc = Vec::with_capacity(32 * 12);
    order_enc.extend_from_slice(&order_typehash);
    order_enc.extend_from_slice(&encode_address(&params.offerer)?);
    order_enc.extend_from_slice(&encode_address(&params.zone)?);
    order_enc.extend_from_slice(&offer_array_hash);
    order_enc.extend_from_slice(&cons_array_hash);
    order_enc.extend_from_slice(&encode_u64(params.order_type as u64));
    order_enc.extend_from_slice(&encode_u256_dec(&params.start_time)?);
    order_enc.extend_from_slice(&encode_u256_dec(&params.end_time)?);
    order_enc.extend_from_slice(&encode_bytes32(&params.zone_hash)?);
    order_enc.extend_from_slice(&encode_u256_dec(&params.salt)?);
    order_enc.extend_from_slice(&encode_bytes32(&params.conduit_key)?);
    order_enc.extend_from_slice(&encode_u256_dec(&params.counter)?);

    Ok(keccak256(&order_enc))
}

/// Builds and cryptographically signs an authentic Seaport 1.6 EIP-712 NFT listing order.
pub fn build_and_sign_listing(
    signer: &Signer,
    req: &ListingBuildRequest,
    dry_run: bool,
) -> anyhow::Result<SignedSeaportListing> {
    let now = Utc::now().timestamp().max(0) as u64;
    let end = now.saturating_add(req.duration_secs.max(300));
    let qty = req.quantity.max(1);
    if !req.is_erc1155 && qty != 1 {
        bail!("ERC-721 Seaport listings require quantity == 1 (got {qty})");
    }

    let royalty_recipient = req
        .royalty_recipient
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effective_royalty_bps = if royalty_recipient.is_some() {
        req.royalty_bps
    } else {
        0
    };
    if (req.marketplace_fee_bps as u32) + (effective_royalty_bps as u32) > 10_000 {
        bail!(
            "total listing fees ({} + {} bps) exceed 10000 bps (100%)",
            req.marketplace_fee_bps,
            effective_royalty_bps
        );
    }

    let profit = estimate_listing_profit(
        req.price_wei,
        req.marketplace_fee_bps,
        effective_royalty_bps,
        req.mint_cost_wei,
    );

    let mut salt_bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut salt_bytes);
    let salt_hex = format!("0x{}", hex::encode(salt_bytes));

    let item_type = if req.is_erc1155 {
        ItemType::Erc1155 as u8
    } else {
        ItemType::Erc721 as u8
    };

    let offer = vec![OfferItem {
        item_type,
        token: req.collection_contract.to_ascii_lowercase(),
        identifier_or_criteria: req.token_id.trim().to_string(),
        start_amount: qty.to_string(),
        end_amount: qty.to_string(),
    }];

    let mut consideration = vec![ConsiderationItem {
        item_type: ItemType::Native as u8,
        token: ZERO_ADDRESS.to_string(),
        identifier_or_criteria: "0".to_string(),
        start_amount: profit.seller_net_wei.clone(),
        end_amount: profit.seller_net_wei.clone(),
        recipient: signer.address().to_ascii_lowercase(),
    }];

    let mp_fee: u128 = profit.marketplace_fee_wei.parse().unwrap_or(0);
    if mp_fee > 0 {
        consideration.push(ConsiderationItem {
            item_type: ItemType::Native as u8,
            token: ZERO_ADDRESS.to_string(),
            identifier_or_criteria: "0".to_string(),
            start_amount: mp_fee.to_string(),
            end_amount: mp_fee.to_string(),
            recipient: OPENSEA_FEE_RECIPIENT.to_string(),
        });
    }

    let royalty_fee: u128 = profit.royalty_fee_wei.parse().unwrap_or(0);
    if royalty_fee > 0
        && let Some(rec) = royalty_recipient
    {
        consideration.push(ConsiderationItem {
            item_type: ItemType::Native as u8,
            token: ZERO_ADDRESS.to_string(),
            identifier_or_criteria: "0".to_string(),
            start_amount: royalty_fee.to_string(),
            end_amount: royalty_fee.to_string(),
            recipient: rec.to_ascii_lowercase(),
        });
    }

    let parameters = OrderParameters {
        offerer: signer.address().to_ascii_lowercase(),
        zone: ZERO_ADDRESS.to_string(),
        offer,
        total_original_consideration_items: consideration.len(),
        consideration,
        order_type: 0, // FULL_OPEN
        start_time: now.to_string(),
        end_time: end.to_string(),
        zone_hash: ZERO_BYTES32.to_string(),
        salt: salt_hex,
        conduit_key: OPENSEA_CONDUIT_KEY.to_string(),
        counter: req.counter.to_string(),
    };

    let domain_sep = seaport_domain_separator(req.chain_id, SEAPORT_1_6_ADDRESS)?;
    let order_hash = seaport_order_hash(&parameters)?;
    let mut eip712_payload = Vec::with_capacity(66);
    eip712_payload.extend_from_slice(b"\x19\x01");
    eip712_payload.extend_from_slice(&domain_sep);
    eip712_payload.extend_from_slice(&order_hash);
    let digest = keccak256(&eip712_payload);

    let signature = signer
        .sign_prehash(&digest)
        .map_err(|e| anyhow!("EIP-712 Seaport signing failed: {e}"))?;

    Ok(SignedSeaportListing {
        chain_id: req.chain_id,
        protocol_address: SEAPORT_1_6_ADDRESS.to_string(),
        order_hash: format!("0x{}", hex::encode(order_hash)),
        eip712_digest: format!("0x{}", hex::encode(digest)),
        signature,
        parameters,
        profit_estimate: profit,
        submitted_order_hash: None,
        dry_run,
    })
}

pub fn reservoir_base_url(chain_id: u64) -> &'static str {
    match chain_id {
        1 => "https://api.reservoir.tools",
        8453 => "https://api-base.reservoir.tools",
        42161 => "https://api-arbitrum.reservoir.tools",
        10 => "https://api-optimism.reservoir.tools",
        137 => "https://api-polygon.reservoir.tools",
        56 => "https://api-bsc.reservoir.tools",
        7777777 => "https://api-zora.reservoir.tools",
        11155111 => "https://api-sepolia.reservoir.tools",
        84532 => "https://api-base-sepolia.reservoir.tools",
        421614 => "https://api-arbitrum-sepolia.reservoir.tools",
        _ => "https://api.reservoir.tools",
    }
}

pub fn opensea_chain_slug(chain_id: u64) -> &'static str {
    match chain_id {
        1 => "ethereum",
        8453 => "base",
        42161 => "arbitrum",
        10 => "optimism",
        137 => "matic",
        56 => "bsc",
        7777777 => "zora",
        11155111 => "sepolia",
        84532 => "base_sepolia",
        421614 => "arbitrum_sepolia",
        _ => "ethereum",
    }
}

#[derive(Debug, Clone)]
pub struct SeaportMarketClient {
    opensea_base: String,
    reservoir_base: String,
    api_key: Option<String>,
    http: reqwest::Client,
}

impl SeaportMarketClient {
    pub fn new(api_key: Option<String>) -> Self {
        Self::with_bases(
            "https://api.opensea.io",
            "https://api.reservoir.tools",
            api_key,
        )
    }

    pub fn with_bases(
        opensea_base: impl Into<String>,
        reservoir_base: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_default();
        Self {
            opensea_base: opensea_base.into().trim_end_matches('/').to_string(),
            reservoir_base: reservoir_base.into().trim_end_matches('/').to_string(),
            api_key,
            http,
        }
    }

    /// Fetches live Floor Price, Best WETH Offer, and 24h/Total Volume for a collection slug or 0x contract.
    pub async fn fetch_market_stats(
        &self,
        slug_or_contract: &str,
        chain_id: u64,
    ) -> anyhow::Result<MarketStats> {
        let query = slug_or_contract.trim();
        let chain_slug = opensea_chain_slug(chain_id);

        // Try OpenSea v2 stats + best offer first for slugs
        if !query.starts_with("0x") {
            let stats_url = format!("{}/api/v2/collections/{query}/stats", self.opensea_base);
            let mut req = self
                .http
                .get(&stats_url)
                .header("accept", "application/json")
                .header("user-agent", "MasterMint/1.0");
            if let Some(key) = &self.api_key {
                req = req.header("x-api-key", key);
            }
            if let Ok(resp) = req.send().await
                && resp.status().is_success()
                && let Ok(val) = resp.json::<Value>().await
            {
                let floor = val.pointer("/total/floor_price").and_then(|v| v.as_f64());
                let vol = val.pointer("/total/volume").and_then(|v| v.as_f64());
                let owners = val.pointer("/total/num_owners").and_then(|v| v.as_u64());

                // Also fetch best collection offer
                let offer_url = format!(
                    "{}/api/v2/offers/collection/{query}/best",
                    self.opensea_base
                );
                let mut oreq = self
                    .http
                    .get(&offer_url)
                    .header("accept", "application/json")
                    .header("user-agent", "MasterMint/1.0");
                if let Some(key) = &self.api_key {
                    oreq = oreq.header("x-api-key", key);
                }
                let best_offer = match oreq.send().await {
                    Ok(or) if or.status().is_success() => {
                        or.json::<Value>().await.ok().and_then(|ov| {
                            let raw_val = ov
                                .pointer("/price/value")
                                .and_then(|v| v.as_str())
                                .and_then(|s| s.parse::<f64>().ok())?;
                            let dec = ov
                                .pointer("/price/decimals")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(18);
                            Some(raw_val / 10f64.powi(dec as i32))
                        })
                    }
                    _ => None,
                };

                let spread = match (floor, best_offer) {
                    (Some(f), Some(b)) => Some(f - b),
                    _ => None,
                };
                return Ok(MarketStats {
                    query: query.to_string(),
                    chain: chain_slug.to_string(),
                    source: "opensea-v2".to_string(),
                    floor_price_eth: floor,
                    best_offer_weth: best_offer,
                    total_volume_eth: vol,
                    num_owners: owners,
                    listed_count: None,
                    instant_flip_spread_eth: spread,
                });
            }
        }

        // Fallback to Reservoir v7 (works natively with 0x contract addresses OR slugs!)
        let param_name = if query.starts_with("0x") {
            "id"
        } else {
            "slug"
        };
        let reservoir_base = if self.reservoir_base == "https://api.reservoir.tools" {
            reservoir_base_url(chain_id)
        } else {
            self.reservoir_base.as_str()
        };
        let res_url = format!("{reservoir_base}/collections/v7?{param_name}={query}");
        let resp: Value = self
            .http
            .get(&res_url)
            .header("accept", "application/json")
            .send()
            .await
            .context("Reservoir market stats request failed")?
            .error_for_status()
            .context("Reservoir market stats HTTP error")?
            .json()
            .await
            .context("invalid Reservoir market stats JSON")?;

        let col = resp
            .pointer("/collections/0")
            .ok_or_else(|| anyhow!("collection `{query}` not found on OpenSea/Reservoir"))?;

        let floor = col
            .pointer("/floorAsk/price/amount/native")
            .and_then(|v| v.as_f64());
        let best_offer = col
            .pointer("/topBid/price/amount/native")
            .and_then(|v| v.as_f64());
        let vol = col.pointer("/volume/allTime").and_then(|v| v.as_f64());
        let owners = col.get("ownerCount").and_then(|v| v.as_u64());
        let listed = col.get("onSaleCount").and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| v.as_u64())
        });
        let spread = match (floor, best_offer) {
            (Some(f), Some(b)) => Some(f - b),
            _ => None,
        };

        Ok(MarketStats {
            query: query.to_string(),
            chain: chain_slug.to_string(),
            source: "reservoir-v7".to_string(),
            floor_price_eth: floor,
            best_offer_weth: best_offer,
            total_volume_eth: vol,
            num_owners: owners,
            listed_count: listed,
            instant_flip_spread_eth: spread,
        })
    }

    /// Submits a signed Seaport 1.6 listing to OpenSea API v2 (`POST /api/v2/orders/{chain}/seaport/listings`).
    pub async fn submit_listing(&self, listing: &SignedSeaportListing) -> anyhow::Result<String> {
        let chain_slug = opensea_chain_slug(listing.chain_id);
        let url = format!(
            "{}/api/v2/orders/{chain_slug}/seaport/listings",
            self.opensea_base
        );
        let body = json!({
            "parameters": listing.parameters,
            "signature": listing.signature,
            "protocol_address": listing.protocol_address,
        });
        let mut req = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.header("x-api-key", key);
        }
        let resp = req
            .send()
            .await
            .context("OpenSea Seaport listing submission failed")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("OpenSea listing rejected ({status}): {txt}");
        }
        let val: Value = resp.json().await.unwrap_or(Value::Null);
        Ok(val
            .pointer("/order/order_hash")
            .or_else(|| val.get("order_hash"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| listing.order_hash.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    fn test_signer() -> Signer {
        let raw = hex::decode("ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80")
            .unwrap();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw);
        Signer::from_private_key(&arr, 1).unwrap()
    }

    #[test]
    fn builds_and_signs_eip712_seaport_1_6_order_with_profit_calc() {
        let signer = test_signer();
        let req = ListingBuildRequest {
            chain_id: 1,
            collection_contract: "0xbc4ca0eda7647a8ab7c2061c2e118a18a936f13d".to_string(),
            token_id: "42".to_string(),
            is_erc1155: false,
            quantity: 1,
            price_wei: 1_000_000_000_000_000_000, // 1.0 ETH
            duration_secs: 86_400,
            marketplace_fee_bps: OPENSEA_DEFAULT_FEE_BPS,
            royalty_bps: 500, // 5%
            royalty_recipient: Some("0x1111111111111111111111111111111111111111".to_string()),
            counter: 0,
            mint_cost_wei: Some(200_000_000_000_000_000), // 0.2 ETH
        };
        let signed = build_and_sign_listing(&signer, &req, true).unwrap();
        assert_eq!(signed.signature.len(), 132); // 0x + 65 bytes
        assert_eq!(signed.parameters.consideration.len(), 3); // seller + OpenSea + royalty
        assert_eq!(signed.profit_estimate.seller_net_wei, "925000000000000000");
        assert!((signed.profit_estimate.net_profit_eth.unwrap() - 0.725).abs() < 1e-6);
    }

    #[tokio::test]
    async fn fetches_market_stats_and_submits_seaport_listing_via_mock() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v2/collections/cool-drop/stats");
            then.status(200).json_body(json!({
                "total": { "floor_price": 0.45, "volume": 120.5, "num_owners": 840 }
            }));
        });
        server.mock(|when, then| {
            when.method(GET)
                .path("/api/v2/offers/collection/cool-drop/best");
            then.status(200).json_body(json!({
                "price": { "value": "410000000000000000", "decimals": 18 }
            }));
        });
        server.mock(|when, then| {
            when.method(POST)
                .path("/api/v2/orders/ethereum/seaport/listings");
            then.status(200).json_body(json!({
                "order": { "order_hash": "0x9999orderhash" }
            }));
        });

        let client = SeaportMarketClient::with_bases(
            server.base_url(),
            server.base_url(),
            Some("test-key".to_string()),
        );
        let stats = client.fetch_market_stats("cool-drop", 1).await.unwrap();
        assert_eq!(stats.floor_price_eth, Some(0.45));
        assert_eq!(stats.best_offer_weth, Some(0.41));

        let signer = test_signer();
        let listing = build_and_sign_listing(
            &signer,
            &ListingBuildRequest {
                chain_id: 1,
                collection_contract: "0xbc4ca0eda7647a8ab7c2061c2e118a18a936f13d".to_string(),
                token_id: "1".to_string(),
                is_erc1155: false,
                quantity: 1,
                price_wei: 450_000_000_000_000_000,
                duration_secs: 3600,
                marketplace_fee_bps: 250,
                royalty_bps: 0,
                royalty_recipient: None,
                counter: 0,
                mint_cost_wei: None,
            },
            false,
        )
        .unwrap();
        let hash = client.submit_listing(&listing).await.unwrap();
        assert_eq!(hash, "0x9999orderhash");
    }

    #[test]
    fn listing_validation_prevents_silent_royalty_discount_and_invalid_inputs() {
        let signer = test_signer();
        let base_req = ListingBuildRequest {
            chain_id: 8453,
            collection_contract: "0xbc4ca0eda7647a8ab7c2061c2e118a18a936f13d".to_string(),
            token_id: "1".to_string(),
            is_erc1155: false,
            quantity: 1,
            price_wei: 1_000_000_000_000_000_000,
            duration_secs: 3600,
            marketplace_fee_bps: 250,
            royalty_bps: 500,
            royalty_recipient: None, // absent recipient must NOT silently discount seller_net_wei!
            counter: 0,
            mint_cost_wei: None,
        };
        let listing = build_and_sign_listing(&signer, &base_req, true).unwrap();
        assert_eq!(listing.profit_estimate.royalty_fee_wei, "0");
        assert_eq!(listing.profit_estimate.seller_net_wei, "975000000000000000");
        assert_eq!(listing.parameters.consideration.len(), 2);

        // Reject ERC-721 quantity > 1
        let mut bad_qty = base_req.clone();
        bad_qty.quantity = 2;
        assert!(build_and_sign_listing(&signer, &bad_qty, true).is_err());

        // Reject marketplace_fee_bps + royalty_bps > 10_000
        let mut bad_fees = base_req.clone();
        bad_fees.marketplace_fee_bps = 6_000;
        bad_fees.royalty_bps = 5_000;
        bad_fees.royalty_recipient = Some("0x1111111111111111111111111111111111111111".to_string());
        assert!(build_and_sign_listing(&signer, &bad_fees, true).is_err());

        // Reject empty and >32-byte hex in encode_u256_dec
        assert!(encode_u256_dec("").is_err());
        assert!(encode_u256_dec("0x").is_err());
        assert!(encode_u256_dec(&format!("0x{}", "a".repeat(65))).is_err());

        // Chain-aware Reservoir URLs
        assert_eq!(reservoir_base_url(1), "https://api.reservoir.tools");
        assert_eq!(reservoir_base_url(8453), "https://api-base.reservoir.tools");
        assert_eq!(
            reservoir_base_url(42161),
            "https://api-arbitrum.reservoir.tools"
        );
    }
}
