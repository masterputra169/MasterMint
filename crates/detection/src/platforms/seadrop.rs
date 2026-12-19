use rpc::ChainReadProvider;

use crate::{FunctionDescriptor, ResolvedAbi, abi::pad_address_arg, function_selector};

const SEADROP_PLATFORM: &str = "OpenSeaSeaDrop";

/// Canonical OpenSea SeaDrop v1.0 contract address across Ethereum, Base, Arbitrum,
/// Optimism, Polygon, Sepolia, Base Sepolia, Abstract, Zora, etc.
/// Reference: `ProjectOpenSea/seadrop` `docs/Deployments.md`.
pub const CANONICAL_SEADROP_V1: &str = "0x00005ea00ac477b1030ce78506496e8c2de24bf5";

/// Canonical OpenSea fee recipient used by SeaDrop drops.
pub const CANONICAL_OPENSEA_FEE_RECIPIENT: &str = "0x0000a26b00c1f0df003000390027140000faa719";

/// SeaDrop v3 Base mainnet QA `SeaDropMinter` address (`docs/Deployments.md`).
pub const SEADROP_V3_BASE_MINTER: &str = "0xdd674d7da6391cf3c26468de035ce4a2af4043ce";

const ZERO_WORD: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Official SeaDrop v1 selector for `getPublicDrop(address)`.
pub fn get_public_drop_selector() -> String {
    function_selector("getPublicDrop", &["address".to_string()])
}

/// Official SeaDrop v1 selector for `getAllowedFeeRecipients(address)`.
pub fn get_allowed_fee_recipients_selector() -> String {
    function_selector("getAllowedFeeRecipients", &["address".to_string()])
}

/// Official SeaDrop v1 selector for `getAllowListMerkleRoot(address)`.
pub fn get_allowlist_merkle_root_selector() -> String {
    function_selector("getAllowListMerkleRoot", &["address".to_string()])
}

/// Official SeaDrop v1 selector for `getSigners(address)`.
pub fn get_signers_selector() -> String {
    function_selector("getSigners", &["address".to_string()])
}

/// Official SeaDrop v1 selector for `mintPublic(address,address,address,uint256)` (`0x161ac21f`).
pub fn mint_public_selector() -> String {
    function_selector(
        "mintPublic",
        &[
            "address".to_string(),
            "address".to_string(),
            "address".to_string(),
            "uint256".to_string(),
        ],
    )
}

/// Official SeaDrop v1 selector for `mintAllowList`.
pub fn mint_allowlist_selector() -> String {
    function_selector(
        "mintAllowList",
        &[
            "address".to_string(),
            "address".to_string(),
            "address".to_string(),
            "uint256".to_string(),
            "(uint256,uint256,uint256,uint256,uint256,uint256,uint256,bool)".to_string(),
            "bytes32[]".to_string(),
        ],
    )
}

/// Official SeaDrop v1 selector for `mintSigned`.
pub fn mint_signed_selector() -> String {
    function_selector(
        "mintSigned",
        &[
            "address".to_string(),
            "address".to_string(),
            "address".to_string(),
            "uint256".to_string(),
            "(uint256,uint256,uint256,uint256,uint256,uint256,uint256,bool)".to_string(),
            "uint256".to_string(),
            "bytes".to_string(),
        ],
    )
}

#[derive(Debug, Clone)]
pub struct SeaDropDetection {
    pub target: SeaDropTarget,
    pub sale: SeaDropSaleState,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SeaDropTarget {
    pub platform: String,
    pub contract: String,
    pub function_name: String,
    pub selector: String,
    pub payable: bool,
    pub value_wei: Option<String>,
    pub max_per_wallet: Option<u32>,
    pub fee_recipient: Option<String>,
    pub allowlist_merkle_root: Option<String>,
    pub signed_mint_signers: Vec<String>,
    pub restrict_fee_recipients: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SeaDropSaleState {
    pub active: Option<bool>,
    pub start_time: Option<u64>,
    pub end_time: Option<u64>,
    pub max_per_wallet: Option<u32>,
}

pub fn is_seadrop_collection(abi: &ResolvedAbi) -> bool {
    has_function(&abi.functions, "mintSeaDrop")
        && (has_function(&abi.functions, "updateAllowedSeaDrop")
            || has_function(&abi.functions, "updatePublicDrop")
            || has_function(&abi.functions, "multiConfigure"))
}

fn has_function(functions: &[FunctionDescriptor], name: &str) -> bool {
    functions.iter().any(|function| function.name == name)
}

/// Directly probes the canonical OpenSea SeaDrop v1 contract on-chain for `collection_address`.
///
/// Works even when the collection contract is an unverified EIP-1167 clone
/// (`ERC721SeaDropCloneable`) or its ABI could not be fetched from Sourcify/Etherscan.
pub async fn detect_seadrop_direct<C>(
    collection_address: &str,
    chain: &C,
) -> anyhow::Result<Option<SeaDropDetection>>
where
    C: ChainReadProvider + ?Sized,
{
    let padded_collection = pad_address_arg(collection_address);
    let seadrop_address = CANONICAL_SEADROP_V1.to_string();

    // 1. Read PublicDrop struct from canonical SeaDrop
    let public_drop_calldata = format!("{}{}", get_public_drop_selector(), padded_collection);
    let public_drop = match chain
        .eth_call(&seadrop_address, &public_drop_calldata)
        .await
    {
        Ok(raw) => decode_public_drop(&raw),
        Err(_) => None,
    };

    // 2. Read allowed fee recipients (address[])
    let fee_rec_calldata = format!(
        "{}{}",
        get_allowed_fee_recipients_selector(),
        padded_collection
    );
    let allowed_fee_recipients = match chain.eth_call(&seadrop_address, &fee_rec_calldata).await {
        Ok(raw) => decode_address_array(&raw),
        Err(_) => Vec::new(),
    };

    // 3. Read allowlist Merkle root (bytes32)
    let merkle_calldata = format!(
        "{}{}",
        get_allowlist_merkle_root_selector(),
        padded_collection
    );
    let allowlist_merkle_root = match chain.eth_call(&seadrop_address, &merkle_calldata).await {
        Ok(raw) => decode_nonzero_bytes32(&raw),
        Err(_) => None,
    };

    // 4. Read server-signed mint signers (address[])
    let signers_calldata = format!("{}{}", get_signers_selector(), padded_collection);
    let signed_mint_signers = match chain.eth_call(&seadrop_address, &signers_calldata).await {
        Ok(raw) => decode_address_array(&raw),
        Err(_) => Vec::new(),
    };

    let has_public_drop = public_drop
        .as_ref()
        .is_some_and(|d| d.end_time > 0 || d.max_per_wallet > 0);
    let is_configured = has_public_drop
        || !allowed_fee_recipients.is_empty()
        || allowlist_merkle_root.is_some()
        || !signed_mint_signers.is_empty();

    if !is_configured {
        return Ok(None);
    }

    let restrict_fee_recipients = public_drop
        .as_ref()
        .map(|d| d.restrict_fee_recipients)
        .unwrap_or(true);

    let fee_recipient = allowed_fee_recipients
        .first()
        .cloned()
        .or_else(|| Some(CANONICAL_OPENSEA_FEE_RECIPIENT.to_string()));

    let mut warnings = Vec::new();
    let now = chrono::Utc::now().timestamp() as u64;

    if let Some(drop) = public_drop.filter(|d| d.end_time > 0 && d.max_per_wallet > 0) {
        let active = drop.start_time <= now && now < drop.end_time;
        if now < drop.start_time {
            warnings.push(format!(
                "SeaDrop public stage is upcoming (starts at unix {})",
                drop.start_time
            ));
        } else if now >= drop.end_time {
            warnings.push(format!(
                "SeaDrop public stage ended at unix {}",
                drop.end_time
            ));
        }
        if let Some(root) = &allowlist_merkle_root {
            warnings.push(format!(
                "SeaDrop allowlist stage also configured (Merkle root {root})"
            ));
        }
        if !signed_mint_signers.is_empty() {
            warnings.push(format!(
                "SeaDrop server-signed mint stage also configured ({} signer(s))",
                signed_mint_signers.len()
            ));
        }

        return Ok(Some(SeaDropDetection {
            target: SeaDropTarget {
                platform: SEADROP_PLATFORM.to_string(),
                contract: seadrop_address,
                function_name: "mintPublic".to_string(),
                selector: mint_public_selector(),
                payable: true,
                value_wei: Some(drop.mint_price.to_string()),
                max_per_wallet: Some(drop.max_per_wallet),
                fee_recipient,
                allowlist_merkle_root,
                signed_mint_signers,
                restrict_fee_recipients,
            },
            sale: SeaDropSaleState {
                active: Some(active),
                start_time: Some(drop.start_time),
                end_time: Some(drop.end_time),
                max_per_wallet: Some(drop.max_per_wallet),
            },
            warnings,
        }));
    }

    if let Some(root) = allowlist_merkle_root.clone() {
        warnings.push(format!(
            "SeaDrop allowlist stage detected (Merkle root {root}); supply MintParams + bytes32[] proof"
        ));
        return Ok(Some(SeaDropDetection {
            target: SeaDropTarget {
                platform: SEADROP_PLATFORM.to_string(),
                contract: seadrop_address,
                function_name: "mintAllowList".to_string(),
                selector: mint_allowlist_selector(),
                payable: true,
                value_wei: None,
                max_per_wallet: None,
                fee_recipient,
                allowlist_merkle_root: Some(root),
                signed_mint_signers,
                restrict_fee_recipients,
            },
            sale: SeaDropSaleState::default(),
            warnings,
        }));
    }

    if !signed_mint_signers.is_empty() {
        warnings.push(format!(
            "SeaDrop server-signed stage detected ({} signer(s)); requires server signature from OpenSea Drops API",
            signed_mint_signers.len()
        ));
        return Ok(Some(SeaDropDetection {
            target: SeaDropTarget {
                platform: SEADROP_PLATFORM.to_string(),
                contract: seadrop_address,
                function_name: "mintSigned".to_string(),
                selector: mint_signed_selector(),
                payable: true,
                value_wei: None,
                max_per_wallet: None,
                fee_recipient,
                allowlist_merkle_root: None,
                signed_mint_signers,
                restrict_fee_recipients,
            },
            sale: SeaDropSaleState::default(),
            warnings,
        }));
    }

    Ok(None)
}

/// ABI-gated wrapper kept for backwards compatibility with existing callers and tests.
pub async fn detect_seadrop_target<C>(
    collection_address: &str,
    abi: &ResolvedAbi,
    chain: &C,
) -> anyhow::Result<Option<SeaDropDetection>>
where
    C: ChainReadProvider + ?Sized,
{
    if !is_seadrop_collection(abi) {
        return Ok(None);
    }
    detect_seadrop_direct(collection_address, chain).await
}

#[derive(Debug, Clone, Copy)]
struct PublicDrop {
    mint_price: u128,
    start_time: u64,
    end_time: u64,
    max_per_wallet: u32,
    #[allow(dead_code)]
    fee_bps: u16,
    restrict_fee_recipients: bool,
}

fn decode_public_drop(hex: &str) -> Option<PublicDrop> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 * 4 {
        return None;
    }
    let words: Vec<&str> = (0..body.len() / 64)
        .map(|index| &body[index * 64..(index + 1) * 64])
        .collect();
    let mint_price = u128_from_word(words.first()?)?;
    let start_time = u64_from_word(words.get(1)?)?;
    let end_time = u64_from_word(words.get(2)?)?;
    let max_per_wallet = u32_from_word(words.get(3)?)?;
    let fee_bps = words
        .get(4)
        .and_then(|w| u32_from_word(w))
        .unwrap_or(0)
        .min(u16::MAX as u32) as u16;
    let restrict_fee_recipients = words
        .get(5)
        .and_then(|w| u64_from_word(w))
        .map(|v| v != 0)
        .unwrap_or(true);
    Some(PublicDrop {
        mint_price,
        start_time,
        end_time,
        max_per_wallet,
        fee_bps,
        restrict_fee_recipients,
    })
}

/// Decode ABI-encoded `address[]` dynamic return (`offset`, `length`, `elem0`, `elem1`, ...).
pub fn decode_address_array(hex: &str) -> Vec<String> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 * 2 {
        return Vec::new();
    }
    let words: Vec<&str> = (0..body.len() / 64)
        .map(|i| &body[i * 64..(i + 1) * 64])
        .collect();
    let offset_bytes = u64_from_word(words[0]).unwrap_or(32) as usize;
    let len_idx = offset_bytes / 32;
    let Some(len_word) = words.get(len_idx) else {
        return Vec::new();
    };
    let count = u64_from_word(len_word).unwrap_or(0) as usize;
    let mut out = Vec::new();
    for i in 0..count.min(32) {
        let Some(word) = words.get(len_idx + 1 + i) else {
            break;
        };
        if *word == ZERO_WORD {
            continue;
        }
        if word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit()) {
            out.push(format!("0x{}", word[24..].to_ascii_lowercase()));
        }
    }
    out
}

fn decode_nonzero_bytes32(hex: &str) -> Option<String> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 {
        return None;
    }
    let word = &body[..64];
    if word == ZERO_WORD || !word.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("0x{}", word.to_ascii_lowercase()))
}

fn u128_from_word(word: &str) -> Option<u128> {
    u128::from_str_radix(word.trim_start_matches('0'), 16)
        .ok()
        .or_else(|| {
            if word.chars().all(|c| c == '0') {
                Some(0)
            } else {
                None
            }
        })
}

fn u64_from_word(word: &str) -> Option<u64> {
    u64::from_str_radix(word.trim_start_matches('0'), 16)
        .ok()
        .or_else(|| {
            if word.chars().all(|c| c == '0') {
                Some(0)
            } else {
                None
            }
        })
}

fn u32_from_word(word: &str) -> Option<u32> {
    u32::from_str_radix(word.trim_start_matches('0'), 16)
        .ok()
        .or_else(|| {
            if word.chars().all(|c| c == '0') {
                Some(0)
            } else {
                None
            }
        })
}
