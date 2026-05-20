use anyhow::Context;
use rpc::ChainReadProvider;

use crate::{abi::pad_address_arg, FunctionDescriptor, ResolvedAbi};

const SEADROP_PLATFORM: &str = "OpenSeaSeaDrop";
const UPDATE_ALLOWED_SEADROP_SELECTOR: &str = "0x60c308b6";
const GET_PUBLIC_DROP_SELECTOR: &str = "0x8a695528";
const MINT_PUBLIC_SELECTOR: &str = "0x5b70ea9f";
const ZERO_ADDRESS_PADDED: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone)]
pub struct SeaDropDetection {
    pub target: SeaDropTarget,
    pub sale: SeaDropSaleState,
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
        && has_function(&abi.functions, "updateAllowedSeaDrop")
}

fn has_function(functions: &[FunctionDescriptor], name: &str) -> bool {
    functions.iter().any(|function| function.name == name)
}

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

    let allowed_calldata = UPDATE_ALLOWED_SEADROP_SELECTOR.to_string();
    let allowed_response = chain
        .eth_call(collection_address, &allowed_calldata)
        .await
        .context("failed to read allowed SeaDrop")?;
    let Some(seadrop_address) = first_address_from_hex(&allowed_response) else {
        return Ok(None);
    };

    let public_drop_calldata = format!(
        "{}{}",
        GET_PUBLIC_DROP_SELECTOR,
        pad_address_arg(collection_address)
    );
    let public_drop_response = chain
        .eth_call(&seadrop_address, &public_drop_calldata)
        .await
        .context("failed to read SeaDrop public drop")?;
    let Some(drop) = decode_public_drop(&public_drop_response) else {
        return Ok(None);
    };

    let now = chrono::Utc::now().timestamp() as u64;
    let active = Some(drop.start_time <= now && now < drop.end_time);

    Ok(Some(SeaDropDetection {
        target: SeaDropTarget {
            platform: SEADROP_PLATFORM.to_string(),
            contract: seadrop_address,
            function_name: "mintPublic".to_string(),
            selector: MINT_PUBLIC_SELECTOR.to_string(),
            payable: true,
            value_wei: Some(drop.mint_price.to_string()),
            max_per_wallet: Some(drop.max_per_wallet),
        },
        sale: SeaDropSaleState {
            active,
            start_time: Some(drop.start_time),
            end_time: Some(drop.end_time),
            max_per_wallet: Some(drop.max_per_wallet),
        },
    }))
}

#[derive(Debug, Clone, Copy)]
struct PublicDrop {
    mint_price: u128,
    start_time: u64,
    end_time: u64,
    max_per_wallet: u32,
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
    Some(PublicDrop {
        mint_price,
        start_time,
        end_time,
        max_per_wallet,
    })
}

fn first_address_from_hex(hex: &str) -> Option<String> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.is_empty() {
        return None;
    }
    let words: Vec<&str> = (0..body.len() / 64)
        .map(|index| &body[index * 64..(index + 1) * 64])
        .collect();
    for word in words {
        if word == ZERO_ADDRESS_PADDED {
            continue;
        }
        if word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit()) {
            let address = format!("0x{}", &word[24..]);
            if address.len() == 42 {
                return Some(address.to_lowercase());
            }
        }
    }
    None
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
