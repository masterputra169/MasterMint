use rpc::ChainReadProvider;

use crate::{FunctionDescriptor, ResolvedAbi, function_selector};

/// Known Highlight.xyz MintManager contracts across Ethereum, Base, Arbitrum, Zora, Optimism.
pub const HIGHLIGHT_MINT_MANAGERS: &[&str] = &[
    "0x8087039152c472fa74f47398628ff002994056ea",
    "0x75525092964b5f81462479e682a557234c403017",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightTarget {
    pub platform: String,
    pub contract: String,
    pub function_name: String,
    pub selector: String,
    pub payable: bool,
    pub value_wei: Option<String>,
    pub max_per_wallet: Option<u32>,
    pub active: Option<bool>,
    pub start_time: Option<u64>,
    pub end_time: Option<u64>,
    pub requires_merkle: bool,
    pub vector_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightDetection {
    pub target: HighlightTarget,
    pub warnings: Vec<String>,
}

pub fn is_highlight_contract(address: &str, abi: &ResolvedAbi) -> bool {
    let addr_lc = address.trim().to_ascii_lowercase();
    if HIGHLIGHT_MINT_MANAGERS.iter().any(|m| *m == addr_lc) {
        return true;
    }
    abi.functions.iter().any(|f| {
        let name = f.name.to_ascii_lowercase();
        name == "vectormint721"
            || name == "vectormint1155"
            || name == "mintvector"
            || name == "getabridgedvector"
            || name == "mintwithrewards" && has_fn(abi, "getAbridgedVector")
    })
}

fn has_fn(abi: &ResolvedAbi, name: &str) -> bool {
    abi.functions
        .iter()
        .any(|f| f.name.eq_ignore_ascii_case(name))
}

fn find_highlight_mint_fn(abi: &ResolvedAbi) -> Option<&FunctionDescriptor> {
    const PRIORITY: &[&str] = &[
        "vectorMint721",
        "vectorMint1155",
        "mintVector",
        "mint",
        "mintOneToOneRecipient",
    ];
    for candidate in PRIORITY {
        if let Some(f) = abi
            .functions
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(candidate))
        {
            return Some(f);
        }
    }
    None
}

/// Probe `getAbridgedVector(uint256)` on a Highlight MintManager/collection contract.
pub async fn detect_highlight_target<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
    vector_id_hint: Option<u64>,
) -> anyhow::Result<Option<HighlightDetection>>
where
    C: ChainReadProvider,
{
    if !is_highlight_contract(contract, abi) {
        return Ok(None);
    }

    let mint_fn = find_highlight_mint_fn(abi);
    let (function_name, selector, payable, requires_merkle) = match mint_fn {
        Some(f) => (
            f.name.clone(),
            f.selector.clone(),
            f.payable,
            f.inputs.iter().any(|i| i.contains("bytes32[]")),
        ),
        None => (
            "vectorMint721".to_string(),
            function_selector(
                "vectorMint721",
                &[
                    "uint256".to_string(),
                    "uint48".to_string(),
                    "address".to_string(),
                ],
            ),
            true,
            false,
        ),
    };

    let mut warnings = Vec::new();
    let mut price_wei: Option<String> = None;
    let mut start_time: Option<u64> = None;
    let mut end_time: Option<u64> = None;
    let mut max_per_wallet: Option<u32> = None;
    let mut active: Option<bool> = None;
    let mut resolved_vector_id = vector_id_hint;

    if has_fn(abi, "getAbridgedVector") {
        let probe_ids: Vec<u64> = match vector_id_hint {
            Some(id) => vec![id],
            None => vec![1, 0, 2],
        };
        let get_vec_sel = function_selector("getAbridgedVector", &["uint256".to_string()]);
        for vid in probe_ids {
            let calldata = format!("{get_vec_sel}{vid:064x}");
            if let Ok(raw) = chain.eth_call(contract, &calldata).await
                && let Some(decoded) = decode_abridged_vector(&raw)
            {
                price_wei = Some(decoded.price_per_token_wei);
                start_time = decoded.start_timestamp;
                end_time = decoded.end_timestamp;
                max_per_wallet = decoded.max_per_user;
                active = Some(decoded.active);
                resolved_vector_id = Some(vid);
                break;
            }
        }
    }

    if active == Some(false) {
        warnings.push("Highlight mint vector is currently inactive or paused".to_string());
    }

    Ok(Some(HighlightDetection {
        target: HighlightTarget {
            platform: "highlight".to_string(),
            contract: contract.to_string(),
            function_name,
            selector,
            payable,
            value_wei: price_wei,
            max_per_wallet,
            active,
            start_time,
            end_time,
            requires_merkle,
            vector_id: resolved_vector_id,
        },
        warnings,
    }))
}

struct AbridgedVector {
    price_per_token_wei: String,
    start_timestamp: Option<u64>,
    end_timestamp: Option<u64>,
    max_per_user: Option<u32>,
    active: bool,
}

/// Decodes Highlight `AbridgedVector` ABI tuple:
/// slot 0: contractAddress
/// slot 1: startTimestamp (uint48)
/// slot 2: endTimestamp (uint48)
/// slot 3: currentSupply
/// slot 4: maxTotalClaimableViaVector
/// slot 5: maxUserClaimableViaVector (uint48)
/// slot 6: pricePerToken (uint192)
/// slot 7: paused (bool) / flags
fn decode_abridged_vector(hex_data: &str) -> Option<AbridgedVector> {
    let body = hex_data.trim().strip_prefix("0x").unwrap_or(hex_data);
    if body.len() < 64 * 8 {
        return None;
    }
    let word = |idx: usize| -> Option<&str> { body.get(idx * 64..(idx + 1) * 64) };
    let contract_word = word(0)?;
    if contract_word.chars().all(|c| c == '0') {
        return None;
    }

    let start_ts = u64::from_str_radix(&word(1)?[48..64], 16).ok()?;
    let end_ts = u64::from_str_radix(&word(2)?[48..64], 16).ok()?;
    let max_user = u64::from_str_radix(&word(5)?[48..64], 16).ok()?;
    let price_u128 = u128::from_str_radix(&word(6)?[32..64], 16).ok()?;
    let paused = u64::from_str_radix(&word(7)?[48..64], 16).unwrap_or(0) != 0;

    let now = chrono::Utc::now().timestamp().max(0) as u64;
    let in_window = (start_ts == 0 || now >= start_ts) && (end_ts == 0 || now <= end_ts);

    Some(AbridgedVector {
        price_per_token_wei: price_u128.to_string(),
        start_timestamp: (start_ts > 0).then_some(start_ts),
        end_timestamp: (end_ts > 0).then_some(end_ts),
        max_per_user: (max_user > 0).then_some(max_user.min(u32::MAX as u64) as u32),
        active: !paused && in_window,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpc::MockChainReadProvider;

    #[tokio::test]
    async fn detects_highlight_vector_and_price() {
        let contract = "0x8087039152c472fa74f47398628ff002994056ea";
        let abi = ResolvedAbi {
            source: "test".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "vectorMint721".to_string(),
                    selector: function_selector(
                        "vectorMint721",
                        &[
                            "uint256".to_string(),
                            "uint48".to_string(),
                            "address".to_string(),
                        ],
                    ),
                    inputs: vec![
                        "uint256".to_string(),
                        "uint48".to_string(),
                        "address".to_string(),
                    ],
                    payable: true,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "getAbridgedVector".to_string(),
                    selector: function_selector("getAbridgedVector", &["uint256".to_string()]),
                    inputs: vec!["uint256".to_string()],
                    payable: false,
                    visibility: "view".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        };

        let mut words = vec![[0u8; 32]; 8];
        words[0][31] = 0xaa; // non-zero collection address
        words[1][24..32].copy_from_slice(&1_700_000_000u64.to_be_bytes());
        words[2][24..32].copy_from_slice(&4_000_000_000u64.to_be_bytes());
        words[5][24..32].copy_from_slice(&5u64.to_be_bytes()); // max 5 per wallet
        let price: u128 = 10_000_000_000_000_000; // 0.01 ETH
        words[6][16..32].copy_from_slice(&price.to_be_bytes());
        // words[7] = 0 (not paused)
        let mut raw = Vec::new();
        for w in words {
            raw.extend_from_slice(&w);
        }

        let mock = MockChainReadProvider::default();
        let calldata = format!(
            "{}{:064x}",
            function_selector("getAbridgedVector", &["uint256".to_string()]),
            1
        );
        mock.expect_call(contract, &calldata, format!("0x{}", hex::encode(raw)));

        let det = detect_highlight_target(contract, &abi, &mock, Some(1))
            .await
            .unwrap()
            .expect("should detect highlight");
        assert_eq!(det.target.platform, "highlight");
        assert_eq!(det.target.function_name, "vectorMint721");
        assert_eq!(det.target.value_wei.as_deref(), Some("10000000000000000"));
        assert_eq!(det.target.max_per_wallet, Some(5));
        assert_eq!(det.target.active, Some(true));
    }
}
