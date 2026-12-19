use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rpc::ChainReadProvider;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

pub const DEFAULT_IPFS_GATEWAY: &str = "https://ipfs.io/ipfs/";
/// `tokenURI(uint256)` selector = 0xc87b56dd
const TOKEN_URI_SELECTOR: &str = "0xc87b56dd";
/// `uri(uint256)` selector (ERC-1155) = 0x0e89341c
const ERC1155_URI_SELECTOR: &str = "0x0e89341c";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TraitAttr {
    pub trait_type: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenMetadata {
    pub token_id: u64,
    pub uri: String,
    pub name: Option<String>,
    pub image: Option<String>,
    pub attributes: Vec<TraitAttr>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevealSnapshot {
    pub contract: String,
    pub sample_token_id: u64,
    pub token_uri: String,
    pub uri_sha256: String,
    pub metadata_name: Option<String>,
    pub image_url: Option<String>,
    pub trait_count: usize,
    pub looks_revealed: bool,
    pub reveal_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedToken {
    pub rank: usize,
    pub token_id: u64,
    pub name: Option<String>,
    pub statistical_score: f64,
    pub openrarity_ic: f64,
    pub tier: String,
    pub trait_count: usize,
    pub is_owned: bool,
    pub rarest_trait: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RarityReport {
    pub contract: String,
    pub total_indexed: usize,
    pub unique_traits: usize,
    pub top_tokens: Vec<RankedToken>,
    pub owned_tokens: Vec<RankedToken>,
}

impl RarityReport {
    pub fn to_csv(&self) -> String {
        let mut out = String::from(
            "rank,token_id,tier,statistical_score,openrarity_ic,trait_count,owned,rarest_trait\n",
        );
        for t in &self.top_tokens {
            let rarest = t.rarest_trait.as_deref().unwrap_or("").replace(',', ";");
            out.push_str(&format!(
                "{},{},{},{:.4},{:.4},{},{},{}\n",
                t.rank,
                t.token_id,
                t.tier,
                t.statistical_score,
                t.openrarity_ic,
                t.trait_count,
                t.is_owned,
                rarest
            ));
        }
        out
    }
}

/// Resolves `ipfs://`, `ar://`, and ERC-1155 `{id}` templates into fetchable HTTP(S) URLs.
pub fn resolve_metadata_url(raw_uri: &str, token_id: u64, ipfs_gateway: &str) -> String {
    let gw = ipfs_gateway.trim_end_matches('/');
    let substituted = raw_uri.trim().replace("{id}", &format!("{token_id:064x}"));
    if let Some(rest) = substituted.strip_prefix("ipfs://ipfs/") {
        format!("{gw}/{rest}")
    } else if let Some(rest) = substituted.strip_prefix("ipfs://") {
        format!("{gw}/{rest}")
    } else if let Some(rest) = substituted.strip_prefix("ar://") {
        format!("https://arweave.net/{rest}")
    } else {
        substituted
    }
}

/// Decodes a standard ABI-encoded Solidity `string` returned by `tokenURI(uint256)` or `uri(uint256)`.
pub fn decode_abi_string(hex_data: &str) -> Option<String> {
    let clean = hex_data.trim().strip_prefix("0x").unwrap_or(hex_data);
    let bytes = hex::decode(clean).ok()?;
    if bytes.len() < 64 {
        return None;
    }
    if bytes[..24].iter().any(|&b| b != 0) {
        return None;
    }
    let offset = usize::try_from(u64::from_be_bytes(bytes[24..32].try_into().ok()?)).ok()?;
    let len_end = offset.checked_add(32)?;
    if len_end > bytes.len() {
        return None;
    }
    if bytes[offset..offset + 24].iter().any(|&b| b != 0) {
        return None;
    }
    let len = usize::try_from(u64::from_be_bytes(
        bytes[offset + 24..len_end].try_into().ok()?,
    ))
    .ok()?;
    let str_end = len_end.checked_add(len)?;
    if str_end > bytes.len() {
        return None;
    }
    String::from_utf8(bytes[len_end..str_end].to_vec()).ok()
}

/// Reads `tokenURI(token_id)` (or `uri(token_id)` fallback) on chain.
pub async fn fetch_onchain_token_uri<C: ChainReadProvider + ?Sized>(
    chain: &C,
    contract: &str,
    token_id: u64,
) -> anyhow::Result<String> {
    let calldata = format!("{TOKEN_URI_SELECTOR}{token_id:064x}");
    if let Ok(raw) = chain.eth_call(contract, &calldata).await
        && let Some(uri) = decode_abi_string(&raw)
        && !uri.trim().is_empty()
    {
        return Ok(uri);
    }
    let calldata_1155 = format!("{ERC1155_URI_SELECTOR}{token_id:064x}");
    let raw = chain
        .eth_call(contract, &calldata_1155)
        .await
        .context("both tokenURI(uint256) and uri(uint256) failed")?;
    decode_abi_string(&raw).ok_or_else(|| anyhow!("failed to ABI-decode tokenURI string"))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex_pair = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            if let Ok(val) = u8::from_str_radix(hex_pair, 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn parse_inline_json_uri(inline: &str) -> anyhow::Result<Value> {
    serde_json::from_str(inline).or_else(|orig_err| {
        if inline.contains('%')
            && let Some(decoded) = percent_decode_utf8(inline)
            && let Ok(val) = serde_json::from_str(&decoded)
        {
            return Ok(val);
        }
        Err(orig_err).context("invalid inline UTF-8 JSON tokenURI")
    })
}

/// Fetches and parses NFT metadata JSON from HTTP(S), IPFS, Arweave, or on-chain `data:application/json...`.
pub async fn fetch_token_metadata(
    http: &reqwest::Client,
    raw_uri: &str,
    token_id: u64,
    ipfs_gateway: &str,
) -> anyhow::Result<TokenMetadata> {
    let trimmed = raw_uri.trim();
    let json_val: Value = if let Some(b64) = trimmed
        .strip_prefix("data:application/json;base64,")
        .or_else(|| trimmed.strip_prefix("data:application/json;charset=utf-8;base64,"))
    {
        let decoded = BASE64_STANDARD
            .decode(b64.trim())
            .context("invalid base64 data URI")?;
        serde_json::from_slice(&decoded).context("invalid JSON inside base64 tokenURI")?
    } else if let Some(inline) = trimmed
        .strip_prefix("data:application/json;utf8,")
        .or_else(|| trimmed.strip_prefix("data:application/json;charset=utf-8,"))
        .or_else(|| trimmed.strip_prefix("data:application/json,"))
    {
        parse_inline_json_uri(inline)?
    } else {
        let url = resolve_metadata_url(raw_uri, token_id, ipfs_gateway);
        http.get(&url)
            .send()
            .await
            .with_context(|| format!("failed to fetch metadata `{url}`"))?
            .error_for_status()
            .with_context(|| format!("metadata HTTP error for `{url}`"))?
            .json()
            .await
            .with_context(|| format!("invalid JSON metadata at `{url}`"))?
    };

    let name = json_val
        .get("name")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let image = json_val
        .get("image")
        .or_else(|| json_val.get("image_url"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    let mut attributes = Vec::new();
    if let Some(arr) = json_val.get("attributes").and_then(|v| v.as_array()) {
        for item in arr {
            let Some(tt) = item
                .get("trait_type")
                .or_else(|| item.get("type"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let val_str = match item.get("value") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::Bool(b)) => b.to_string(),
                _ => continue,
            };
            attributes.push(TraitAttr {
                trait_type: tt.trim().to_string(),
                value: val_str.trim().to_string(),
            });
        }
    }

    Ok(TokenMetadata {
        token_id,
        uri: raw_uri.to_string(),
        name,
        image,
        attributes,
    })
}

/// Captures a reveal status snapshot for `sample_token_id` on an NFT contract.
pub async fn check_reveal_status<C: ChainReadProvider + ?Sized>(
    chain: &C,
    contract: &str,
    sample_token_id: u64,
    ipfs_gateway: Option<&str>,
    previous_uri_sha256: Option<&str>,
) -> anyhow::Result<RevealSnapshot> {
    let gw = ipfs_gateway
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_IPFS_GATEWAY);
    let uri = fetch_onchain_token_uri(chain, contract, sample_token_id).await?;
    let mut hasher = Sha256::new();
    hasher.update(uri.as_bytes());
    let uri_sha256 = hex::encode(hasher.finalize());

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    let meta = fetch_token_metadata(&http, &uri, sample_token_id, gw)
        .await
        .ok();
    let trait_count = meta.as_ref().map(|m| m.attributes.len()).unwrap_or(0);
    let uri_lc = uri.to_ascii_lowercase();
    let looks_placeholder = uri_lc.contains("unrevealed")
        || uri_lc.contains("prereveal")
        || uri_lc.contains("hidden")
        || uri_lc.contains("placeholder");

    let changed = previous_uri_sha256.is_some_and(|prev| prev != uri_sha256);
    let looks_revealed = changed || (!looks_placeholder && trait_count >= 2);
    let reveal_reason = if changed {
        "REVEALED: tokenURI hash changed from previous snapshot!".to_string()
    } else if looks_placeholder {
        "UNREVEALED: URI matches placeholder/prereveal pattern".to_string()
    } else if trait_count >= 2 {
        format!("REVEALED: {trait_count} distinct traits present in metadata")
    } else {
        format!("PENDING: Only {trait_count} trait(s) detected so far")
    };

    Ok(RevealSnapshot {
        contract: contract.to_string(),
        sample_token_id,
        token_uri: uri,
        uri_sha256,
        metadata_name: meta.as_ref().and_then(|m| m.name.clone()),
        image_url: meta.as_ref().and_then(|m| m.image.clone()),
        trait_count,
        looks_revealed,
        reveal_reason,
    })
}

/// Computes Statistical Rarity + OpenRarity Information Content (Entropy) rankings across `tokens`.
pub fn rank_collection_metadata(
    contract: &str,
    tokens: &[TokenMetadata],
    owned_ids: &[u64],
) -> RarityReport {
    let total = tokens.len();
    if total == 0 {
        return RarityReport {
            contract: contract.to_string(),
            total_indexed: 0,
            unique_traits: 0,
            top_tokens: Vec::new(),
            owned_tokens: Vec::new(),
        };
    }

    let owned_set: HashSet<u64> = owned_ids.iter().copied().collect();
    let mut trait_counts: HashMap<(String, String), usize> = HashMap::new();
    let mut trait_count_dist: HashMap<usize, usize> = HashMap::new();

    // Deduplicate `(trait_type, value)` attributes per token so a token repeating the same
    // attribute cannot push `count > total` (`prob > 1.0`, negative OpenRarity IC).
    let deduped_attrs: Vec<Vec<(String, String)>> = tokens
        .iter()
        .map(|t| {
            let mut seen = HashSet::new();
            let mut unique = Vec::with_capacity(t.attributes.len());
            for attr in &t.attributes {
                let key = (attr.trait_type.clone(), attr.value.clone());
                if seen.insert(key.clone()) {
                    unique.push(key);
                }
            }
            unique
        })
        .collect();

    for unique in &deduped_attrs {
        *trait_count_dist.entry(unique.len()).or_insert(0) += 1;
        for key in unique {
            *trait_counts.entry(key.clone()).or_insert(0) += 1;
        }
    }

    let total_f = total as f64;
    let mut scored: Vec<RankedToken> = tokens
        .iter()
        .zip(deduped_attrs.iter())
        .map(|(t, unique)| {
            let mut stat_score = 0.0f64;
            let mut ic_score = 0.0f64;
            let mut rarest: Option<(f64, String)> = None;

            for (trait_type, value) in unique {
                let c = *trait_counts
                    .get(&(trait_type.clone(), value.clone()))
                    .unwrap_or(&1) as f64;
                let prob = (c / total_f).clamp(1e-9, 1.0);
                stat_score += 1.0 / prob;
                ic_score += -prob.log2();
                let label = format!("{trait_type}: {value} ({:.1}%)", prob * 100.0);
                if rarest.as_ref().is_none_or(|(p, _)| prob < *p) {
                    rarest = Some((prob, label));
                }
            }
            // Include trait-count distribution entropy (OpenRarity standard)
            let tc_prob = (*trait_count_dist.get(&unique.len()).unwrap_or(&1) as f64 / total_f)
                .clamp(1e-9, 1.0);
            ic_score += -tc_prob.log2();

            RankedToken {
                rank: 0,
                token_id: t.token_id,
                name: t.name.clone(),
                statistical_score: stat_score,
                openrarity_ic: ic_score,
                tier: String::new(),
                trait_count: unique.len(),
                is_owned: owned_set.contains(&t.token_id),
                rarest_trait: rarest.map(|(_, s)| s),
            }
        })
        .collect();

    scored.sort_by(|a, b| {
        b.openrarity_ic
            .partial_cmp(&a.openrarity_ic)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.token_id.cmp(&b.token_id))
    });

    for (idx, item) in scored.iter_mut().enumerate() {
        item.rank = idx + 1;
        let pct = (item.rank as f64 / total_f) * 100.0;
        item.tier = if pct <= 1.0 {
            "MYTHIC"
        } else if pct <= 5.0 {
            "LEGENDARY"
        } else if pct <= 15.0 {
            "EPIC"
        } else if pct <= 35.0 {
            "RARE"
        } else {
            "COMMON"
        }
        .to_string();
    }

    let owned_tokens: Vec<RankedToken> = scored.iter().filter(|t| t.is_owned).cloned().collect();
    RarityReport {
        contract: contract.to_string(),
        total_indexed: total,
        unique_traits: trait_counts.len(),
        top_tokens: scored,
        owned_tokens,
    }
}

/// Concurrently fetches `tokenURI` + JSON metadata for `[start_id..=end_id]` and computes rankings.
pub async fn fetch_and_rank_range<C>(
    chain: Arc<C>,
    contract: &str,
    start_id: u64,
    end_id: u64,
    concurrency: usize,
    ipfs_gateway: Option<&str>,
    owned_ids: &[u64],
) -> anyhow::Result<RarityReport>
where
    C: ChainReadProvider + 'static,
{
    if end_id < start_id {
        bail!("end_id ({end_id}) must be >= start_id ({start_id})");
    }
    let count = end_id.saturating_sub(start_id).saturating_add(1);
    if count > 500 {
        bail!("range too large ({count} tokens); scan in chunks of <= 500 tokens");
    }

    let gw = ipfs_gateway
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_IPFS_GATEWAY)
        .to_string();
    let http = Arc::new(
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default(),
    );
    let sem = Arc::new(Semaphore::new(concurrency.clamp(1, 32)));
    let contract_owned = contract.to_string();

    let mut handles = Vec::with_capacity(count as usize);
    for id in start_id..=end_id {
        let sem = sem.clone();
        let chain = chain.clone();
        let http = http.clone();
        let c = contract_owned.clone();
        let gw = gw.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let uri = fetch_onchain_token_uri(chain.as_ref(), &c, id).await.ok()?;
            fetch_token_metadata(&http, &uri, id, &gw).await.ok()
        }));
    }

    let mut metas = Vec::new();
    for h in handles {
        if let Ok(Some(m)) = h.await {
            metas.push(m);
        }
    }
    Ok(rank_collection_metadata(contract, &metas, owned_ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpc::MockChainReadProvider;

    fn abi_encode_string(s: &str) -> String {
        let mut out = Vec::new();
        out.extend_from_slice(&[0u8; 31]);
        out.push(32); // offset = 32
        let len_bytes = (s.len() as u64).to_be_bytes();
        out.extend_from_slice(&[0u8; 24]);
        out.extend_from_slice(&len_bytes);
        out.extend_from_slice(s.as_bytes());
        let pad = (32 - (s.len() % 32)) % 32;
        out.extend(std::iter::repeat_n(0u8, pad));
        format!("0x{}", hex::encode(out))
    }

    #[test]
    fn ranks_rare_traits_first_with_openrarity_and_csv() {
        let make = |id: u64, bg: &str, hat: &str| TokenMetadata {
            token_id: id,
            uri: format!("ipfs://cid/{id}"),
            name: Some(format!("NFT #{id}")),
            image: None,
            attributes: vec![
                TraitAttr {
                    trait_type: "Background".to_string(),
                    value: bg.to_string(),
                },
                TraitAttr {
                    trait_type: "Hat".to_string(),
                    value: hat.to_string(),
                },
            ],
        };
        let tokens = vec![
            make(1, "Blue", "Cap"),
            make(2, "Blue", "Cap"),
            make(3, "Blue", "Cap"),
            make(4, "Gold", "Crown"), // 1-of-1 ultra rare!
        ];
        let report = rank_collection_metadata("0xabc", &tokens, &[4]);
        assert_eq!(report.total_indexed, 4);
        assert_eq!(report.top_tokens[0].token_id, 4);
        assert_eq!(report.top_tokens[0].rank, 1);
        assert!(report.top_tokens[0].is_owned);
        assert_eq!(report.owned_tokens.len(), 1);
        assert!(report.to_csv().contains("1,4,"));
    }

    #[tokio::test]
    async fn reveal_watcher_decodes_onchain_base64_and_detects_reveal() {
        let contract = "0x4444444444444444444444444444444444444444";
        let meta_json = r#"{"name":"Cyber #1","image":"ipfs://QmImg","attributes":[{"trait_type":"Eyes","value":"Laser"},{"trait_type":"Body","value":"Gold"}]}"#;
        let data_uri = format!(
            "data:application/json;base64,{}",
            BASE64_STANDARD.encode(meta_json)
        );
        let mock = MockChainReadProvider::default();
        mock.expect_call(
            contract,
            format!("{TOKEN_URI_SELECTOR}{:064x}", 1u64),
            abi_encode_string(&data_uri),
        );

        let snap = check_reveal_status(&mock, contract, 1, None, None)
            .await
            .unwrap();
        assert!(snap.looks_revealed);
        assert_eq!(snap.trait_count, 2);
        assert_eq!(snap.metadata_name.as_deref(), Some("Cyber #1"));
    }

    #[tokio::test]
    async fn rarity_deduplicates_traits_handles_overflow_and_inline_data_uris() {
        // Duplicate attributes on a single token must not push prob > 1.0 or produce negative IC
        let tokens = vec![
            TokenMetadata {
                token_id: 1,
                uri: "ipfs://1".to_string(),
                name: Some("#1".to_string()),
                image: None,
                attributes: vec![
                    TraitAttr {
                        trait_type: "Bg".to_string(),
                        value: "Red".to_string(),
                    },
                    TraitAttr {
                        trait_type: "Bg".to_string(),
                        value: "Red".to_string(),
                    },
                ],
            },
            TokenMetadata {
                token_id: 2,
                uri: "ipfs://2".to_string(),
                name: Some("#2".to_string()),
                image: None,
                attributes: vec![TraitAttr {
                    trait_type: "Bg".to_string(),
                    value: "Red".to_string(),
                }],
            },
        ];
        let report = rank_collection_metadata("0xabc", &tokens, &[]);
        for t in &report.top_tokens {
            assert!(t.openrarity_ic >= 0.0);
            assert_eq!(t.trait_count, 1);
        }

        // Overflowing ABI offsets return None cleanly
        assert!(decode_abi_string(&format!("0x{}", "ff".repeat(64))).is_none());

        // 0..=u64::MAX must not overflow
        let chain = Arc::new(MockChainReadProvider::default());
        assert!(
            fetch_and_rank_range(chain, "0xabc", 0, u64::MAX, 4, None, &[])
                .await
                .is_err()
        );

        // Plain data:application/json, and charset=utf-8 data URIs
        let http = reqwest::Client::new();
        let plain = fetch_token_metadata(
            &http,
            r#"data:application/json,{"name":"Plain #1","attributes":[{"trait_type":"A","value":"B"}]}"#,
            1,
            DEFAULT_IPFS_GATEWAY,
        )
        .await
        .unwrap();
        assert_eq!(plain.name.as_deref(), Some("Plain #1"));

        let charset = fetch_token_metadata(
            &http,
            r#"data:application/json;charset=utf-8,{"name":"Charset #2","attributes":[]}"#,
            2,
            DEFAULT_IPFS_GATEWAY,
        )
        .await
        .unwrap();
        assert_eq!(charset.name.as_deref(), Some("Charset #2"));
    }
}
