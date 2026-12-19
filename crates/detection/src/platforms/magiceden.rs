use rpc::ChainReadProvider;

use crate::{FunctionDescriptor, ResolvedAbi, function_selector};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchpadTarget {
    pub platform: String,
    pub contract: String,
    pub function_name: String,
    pub selector: String,
    pub payable: bool,
    pub value_wei: Option<String>,
    pub max_per_wallet: Option<u32>,
    pub active: Option<bool>,
    pub requires_merkle: bool,
    pub requires_signature: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchpadDetection {
    pub target: LaunchpadTarget,
    pub warnings: Vec<String>,
}

/// Detects Magic Eden EVM Launchpad (`ERC721CM` / `MagicEdenERC721`) and Scatter.art (`Archetype`) contracts.
pub fn is_magiceden_or_scatter(abi: &ResolvedAbi) -> Option<&'static str> {
    let has = |name: &str| {
        abi.functions
            .iter()
            .any(|f| f.name.eq_ignore_ascii_case(name))
    };
    if has("getNumberStages") || has("getStageInfo") || has("getGlobalWalletLimit") {
        return Some("magiceden");
    }
    if has("inviteMint") || (has("config") && has("mint") && has("invites")) {
        return Some("scatter");
    }
    None
}

fn find_mint_fn<'a>(abi: &'a ResolvedAbi, platform: &str) -> Option<&'a FunctionDescriptor> {
    let names: &[&str] = if platform == "magiceden" {
        &["mint", "mintPublic", "mintAllowlist", "crossmint"]
    } else {
        &["mint", "inviteMint", "publicMint"]
    };
    for name in names {
        if let Some(f) = abi
            .functions
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
        {
            return Some(f);
        }
    }
    None
}

pub async fn detect_magiceden_or_scatter_target<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
) -> anyhow::Result<Option<LaunchpadDetection>>
where
    C: ChainReadProvider,
{
    let Some(platform) = is_magiceden_or_scatter(abi) else {
        return Ok(None);
    };
    let Some(mint_fn) = find_mint_fn(abi, platform) else {
        return Ok(None);
    };

    let requires_merkle = mint_fn.inputs.iter().any(|i| i.contains("bytes32[]"));
    let requires_signature = mint_fn.inputs.iter().any(|i| i == "bytes");
    let mut max_per_wallet: Option<u32> = None;
    let mut warnings = Vec::new();

    if platform == "magiceden" {
        let sel = function_selector("getGlobalWalletLimit", &[]);
        if let Ok(raw) = chain.eth_call(contract, &sel).await
            && let Some(val) = decode_uint_word(&raw)
            && val > 0
        {
            max_per_wallet = Some(val.min(u32::MAX as u128) as u32);
        }
    }

    if requires_merkle {
        warnings.push(format!(
            "{platform} mint function `{}` requires Merkle proof (configure allowlist JSON/CSV)",
            mint_fn.name
        ));
    }

    Ok(Some(LaunchpadDetection {
        target: LaunchpadTarget {
            platform: platform.to_string(),
            contract: contract.to_string(),
            function_name: mint_fn.name.clone(),
            selector: mint_fn.selector.clone(),
            payable: mint_fn.payable,
            value_wei: None,
            max_per_wallet,
            active: None,
            requires_merkle,
            requires_signature,
        },
        warnings,
    }))
}

fn decode_uint_word(hex_data: &str) -> Option<u128> {
    let body = hex_data.trim().strip_prefix("0x").unwrap_or(hex_data);
    if body.len() < 64 {
        return None;
    }
    u128::from_str_radix(&body[32..64], 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpc::MockChainReadProvider;

    #[tokio::test]
    async fn detects_magiceden_cm_contract() {
        let contract = "0x3333333333333333333333333333333333333333";
        let abi = ResolvedAbi {
            source: "test".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "getNumberStages".to_string(),
                    selector: function_selector("getNumberStages", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "view".to_string(),
                },
                FunctionDescriptor {
                    name: "getGlobalWalletLimit".to_string(),
                    selector: function_selector("getGlobalWalletLimit", &[]),
                    inputs: vec![],
                    payable: false,
                    visibility: "view".to_string(),
                },
                FunctionDescriptor {
                    name: "mint".to_string(),
                    selector: function_selector(
                        "mint",
                        &[
                            "uint32".to_string(),
                            "bytes32[]".to_string(),
                            "uint64".to_string(),
                            "bytes".to_string(),
                        ],
                    ),
                    inputs: vec![
                        "uint32".to_string(),
                        "bytes32[]".to_string(),
                        "uint64".to_string(),
                        "bytes".to_string(),
                    ],
                    payable: true,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        };

        let mock = MockChainReadProvider::default();
        mock.expect_call(
            contract,
            function_selector("getGlobalWalletLimit", &[]),
            format!("0x{:064x}", 3u64),
        );

        let det = detect_magiceden_or_scatter_target(contract, &abi, &mock)
            .await
            .unwrap()
            .expect("should detect magic eden");
        assert_eq!(det.target.platform, "magiceden");
        assert_eq!(det.target.max_per_wallet, Some(3));
        assert!(det.target.requires_merkle);
        assert!(det.target.requires_signature);
    }
}
