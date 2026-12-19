use rpc::ChainReadProvider;

use crate::{FunctionDescriptor, ResolvedAbi, abi::pad_address_arg, function_selector};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThirdwebTarget {
    pub platform: String,
    pub contract: String,
    pub function_name: String,
    pub selector: String,
    pub payable: bool,
    pub value_wei: Option<String>,
    pub price_per_token_wei: Option<String>,
    pub currency: Option<String>,
    pub max_per_wallet: Option<u32>,
    pub allowlist_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThirdwebDetection {
    pub target: ThirdwebTarget,
    pub warnings: Vec<String>,
}

const NATIVE_TOKEN_PLACEHOLDER: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const ZERO_BYTES32: &str = "0x0000000000000000000000000000000000000000000000000000000000000000";

pub fn is_thirdweb_drop(abi: &ResolvedAbi) -> bool {
    has_function(abi, "claim", 6)
        && has_function(abi, "getActiveClaimConditionId", 0)
        && has_function(abi, "getClaimConditionById", 1)
}

pub async fn detect_thirdweb_target<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
) -> anyhow::Result<Option<ThirdwebDetection>>
where
    C: ChainReadProvider + ?Sized,
{
    if !is_thirdweb_drop(abi) {
        return Ok(None);
    }
    let active_id_selector = function_selector("getActiveClaimConditionId", &[]);
    let active_id_response = chain.eth_call(contract, &active_id_selector).await?;
    let active_id_word = match extract_word(&active_id_response) {
        Some(word) => word,
        None => return Ok(None),
    };
    let condition_selector = function_selector("getClaimConditionById", &["uint256".to_string()]);
    let calldata = format!("{condition_selector}{active_id_word}");
    let condition_response = chain.eth_call(contract, &calldata).await?;
    let condition = match decode_claim_condition(&condition_response) {
        Some(condition) => condition,
        None => return Ok(None),
    };

    let claim_inputs: Vec<String> = vec![
        "address".to_string(),
        "uint256".to_string(),
        "address".to_string(),
        "uint256".to_string(),
        "(bytes32[],uint256,uint256,address)".to_string(),
        "bytes".to_string(),
    ];
    let claim_selector = function_selector("claim", &claim_inputs);

    let payable_native = condition
        .currency
        .as_deref()
        .map(|address| address.eq_ignore_ascii_case(NATIVE_TOKEN_PLACEHOLDER))
        .unwrap_or(false);
    let value_wei = if payable_native {
        condition.price_per_token.clone()
    } else {
        None
    };

    let mut warnings = Vec::new();
    let allowlist_required = condition.merkle_root.as_deref() != Some(ZERO_BYTES32);
    if allowlist_required {
        warnings.push(
            "Thirdweb claim condition requires allowlist proof — public mint not executable"
                .to_string(),
        );
    }
    if !payable_native && condition.currency.is_some() {
        warnings.push(format!(
            "Thirdweb claim uses ERC20 currency {} — native value path disabled",
            condition.currency.as_deref().unwrap_or("unknown")
        ));
    }

    Ok(Some(ThirdwebDetection {
        target: ThirdwebTarget {
            platform: "Thirdweb".to_string(),
            contract: contract.to_string(),
            function_name: "claim".to_string(),
            selector: claim_selector,
            payable: true,
            value_wei,
            price_per_token_wei: condition.price_per_token,
            currency: condition.currency,
            max_per_wallet: condition.quantity_limit_per_wallet,
            allowlist_required,
        },
        warnings,
    }))
}

fn has_function(abi: &ResolvedAbi, name: &str, expected_inputs: usize) -> bool {
    abi.functions.iter().any(|function| {
        function.name.eq_ignore_ascii_case(name) && function.inputs.len() == expected_inputs
    })
}

#[allow(dead_code)]
fn pad_uint256(value: u128) -> String {
    format!("{value:064x}")
}

#[allow(dead_code)]
fn function_descriptor_matches(function: &FunctionDescriptor, name: &str) -> bool {
    function.name.eq_ignore_ascii_case(name)
}

fn extract_word(hex: &str) -> Option<String> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 {
        return None;
    }
    let word = &body[..64];
    if !word.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(word.to_string())
}

fn read_word(body: &str, slot: usize) -> Option<&str> {
    let start = slot * 64;
    let end = start + 64;
    if body.len() < end {
        return None;
    }
    let word = &body[start..end];
    if !word.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(word)
}

#[derive(Debug, Default)]
struct ClaimCondition {
    quantity_limit_per_wallet: Option<u32>,
    merkle_root: Option<String>,
    price_per_token: Option<String>,
    currency: Option<String>,
}

fn decode_claim_condition(hex: &str) -> Option<ClaimCondition> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 * 8 {
        return None;
    }
    // Thirdweb's ClaimCondition struct contains dynamic `string metadata`, so
    // `getClaimConditionById(uint256)` ABI-encodes a leading 32-byte tuple head offset (0x20).
    let base = read_word(body, 0)
        .and_then(|w| {
            if !w[..48].chars().all(|c| c == '0') {
                return None;
            }
            let offset_bytes = usize::from_str_radix(&w[48..64], 16).ok()?;
            let offset_words = offset_bytes / 32;
            if offset_bytes >= 32
                && offset_bytes % 32 == 0
                && offset_words <= 4
                && body.len() >= (offset_words + 7) * 64
            {
                Some(offset_words)
            } else {
                None
            }
        })
        .unwrap_or(0);

    let quantity_limit_word = read_word(body, base + 3)?;
    let merkle_word = read_word(body, base + 4)?;
    let price_word = read_word(body, base + 5)?;
    let currency_word = read_word(body, base + 6)?;

    let quantity_limit_per_wallet = u128::from_str_radix(quantity_limit_word, 16)
        .ok()
        .and_then(|value| u32::try_from(value).ok());
    let merkle_root = Some(format!("0x{merkle_word}"));
    let price_per_token = Some(word_to_decimal(price_word));
    let currency = address_from_word(currency_word);

    Some(ClaimCondition {
        quantity_limit_per_wallet,
        merkle_root,
        price_per_token,
        currency,
    })
}

fn address_from_word(word: &str) -> Option<String> {
    if word.len() < 64 {
        return None;
    }
    Some(format!("0x{}", &word[24..64]))
}

fn word_to_decimal(word: &str) -> String {
    let mut bytes = [0u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&word[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    bytes_to_decimal_string(&bytes)
}

fn bytes_to_decimal_string(bytes: &[u8]) -> String {
    let mut digits = vec![0u8];
    for &byte in bytes {
        let mut carry = byte as u32;
        for digit in digits.iter_mut() {
            let value = (*digit as u32) * 256 + carry;
            *digit = (value % 10) as u8;
            carry = value / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    if digits.iter().all(|digit| *digit == 0) {
        return "0".to_string();
    }
    digits
        .iter()
        .rev()
        .map(|digit| (b'0' + digit) as char)
        .collect()
}

#[allow(dead_code)]
fn pad_address(address: &str) -> String {
    pad_address_arg(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_claim_condition_skips_dynamic_tuple_head_offset() {
        // Real on-chain `getClaimConditionById(uint256)` ABI output:
        // word 0: 0x20 (32-byte dynamic tuple offset)
        // tuple[0]: startTimestamp
        // tuple[1]: maxClaimableSupply
        // tuple[2]: supplyClaimed
        // tuple[3]: quantityLimitPerWallet = 5
        // tuple[4]: merkleRoot = 0x00..00 (public!)
        // tuple[5]: pricePerToken = 10000000000000000 (0.01 ETH)
        // tuple[6]: currency = 0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee (native ETH)
        // tuple[7]: metadata string offset
        let mut buf = String::from("0x");
        buf.push_str(&format!("{:064x}", 32u64)); // word 0: dynamic tuple head offset
        buf.push_str(&format!("{:064x}", 1_700_000_000u64)); // startTimestamp
        buf.push_str(&format!("{:064x}", 1000u64)); // maxClaimableSupply
        buf.push_str(&format!("{:064x}", 12u64)); // supplyClaimed
        buf.push_str(&format!("{:064x}", 5u64)); // quantityLimitPerWallet
        buf.push_str(&"0".repeat(64)); // merkleRoot (zero -> public)
        buf.push_str(&format!("{:064x}", 10_000_000_000_000_000u128)); // pricePerToken
        buf.push_str(&format!(
            "{}{}",
            "0".repeat(24),
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
        )); // currency
        buf.push_str(&format!("{:064x}", 256u64)); // metadata offset

        let cond = decode_claim_condition(&buf).expect("should decode dynamic tuple");
        assert_eq!(cond.quantity_limit_per_wallet, Some(5));
        assert_eq!(cond.merkle_root.as_deref(), Some(ZERO_BYTES32));
        assert_eq!(cond.price_per_token.as_deref(), Some("10000000000000000"));
        assert_eq!(cond.currency.as_deref(), Some(NATIVE_TOKEN_PLACEHOLDER));
    }
}
