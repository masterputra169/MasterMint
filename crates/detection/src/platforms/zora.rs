use rpc::ChainReadProvider;

use crate::{ResolvedAbi, function_selector};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoraTarget {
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoraDetection {
    pub target: ZoraTarget,
    pub warnings: Vec<String>,
}

pub fn is_zora_drop(abi: &ResolvedAbi) -> bool {
    (has_function(abi, "purchase", 1) && has_function(abi, "saleDetails", 0))
        || is_zora_creator_1155(abi)
}

pub fn is_zora_creator_1155(abi: &ResolvedAbi) -> bool {
    has_function(abi, "mintWithRewards", 5)
        || (has_function(abi, "mint", 5) && has_function(abi, "mintFee", 0))
}

pub async fn detect_zora_target<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
) -> anyhow::Result<Option<ZoraDetection>>
where
    C: ChainReadProvider + ?Sized,
{
    if !is_zora_drop(abi) {
        return Ok(None);
    }

    if is_zora_creator_1155(abi)
        && !(has_function(abi, "purchase", 1) && has_function(abi, "saleDetails", 0))
    {
        let mint_fee_sel = function_selector("mintFee", &[]);
        let fee_wei = chain
            .eth_call(contract, &mint_fee_sel)
            .await
            .ok()
            .and_then(|hex| {
                let body = hex.trim().strip_prefix("0x").unwrap_or(&hex);
                read_word(body, 0).map(word_to_decimal)
            })
            .or_else(|| Some("777000000000000".to_string())); // canonical 0.000777 ETH Zora protocol reward
        let (fn_name, selector) = if has_function(abi, "mintWithRewards", 5) {
            (
                "mintWithRewards".to_string(),
                function_selector(
                    "mintWithRewards",
                    &[
                        "address".to_string(),
                        "uint256".to_string(),
                        "uint256".to_string(),
                        "bytes".to_string(),
                        "address".to_string(),
                    ],
                ),
            )
        } else {
            (
                "mint".to_string(),
                function_selector(
                    "mint",
                    &[
                        "address".to_string(),
                        "uint256".to_string(),
                        "uint256".to_string(),
                        "address[]".to_string(),
                        "bytes".to_string(),
                    ],
                ),
            )
        };
        return Ok(Some(ZoraDetection {
            target: ZoraTarget {
                platform: "Zora-1155".to_string(),
                contract: contract.to_string(),
                function_name: fn_name,
                selector,
                payable: true,
                value_wei: fee_wei,
                max_per_wallet: None,
                active: Some(true),
                start_time: None,
                end_time: None,
            },
            warnings: vec![
                "Zora Creator 1155 detected: value includes Zora protocol mintFee (default 0.000777 ETH)".to_string(),
            ],
        }));
    }

    let sale_details_selector = function_selector("saleDetails", &[]);
    let response = chain.eth_call(contract, &sale_details_selector).await?;
    let sale = match decode_sale_details(&response) {
        Some(sale) => sale,
        None => return Ok(None),
    };

    let selector = function_selector("purchase", &["uint256".to_string()]);
    let mut warnings = Vec::new();
    if sale.public_sale_price.is_none() {
        warnings.push("Zora sale price unavailable".to_string());
    }
    if sale.public_sale_active == Some(false) {
        warnings.push("Zora public sale is not active".to_string());
    }

    Ok(Some(ZoraDetection {
        target: ZoraTarget {
            platform: "Zora".to_string(),
            contract: contract.to_string(),
            function_name: "purchase".to_string(),
            selector,
            payable: true,
            value_wei: sale.public_sale_price,
            max_per_wallet: sale.max_sale_purchase_per_address,
            active: sale.public_sale_active,
            start_time: sale.public_sale_start,
            end_time: sale.public_sale_end,
        },
        warnings,
    }))
}

fn has_function(abi: &ResolvedAbi, name: &str, expected_inputs: usize) -> bool {
    abi.functions.iter().any(|function| {
        function.name.eq_ignore_ascii_case(name) && function.inputs.len() == expected_inputs
    })
}

#[derive(Debug, Default)]
struct SaleDetails {
    public_sale_active: Option<bool>,
    public_sale_price: Option<String>,
    public_sale_start: Option<u64>,
    public_sale_end: Option<u64>,
    max_sale_purchase_per_address: Option<u32>,
}

fn decode_sale_details(hex: &str) -> Option<SaleDetails> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 * 11 {
        return None;
    }
    let public_sale_active = u128::from_str_radix(read_word(body, 0)?, 16)
        .ok()
        .map(|value| value != 0);
    let public_sale_price = Some(word_to_decimal(read_word(body, 2)?));
    let public_sale_start = u128::from_str_radix(read_word(body, 3)?, 16)
        .ok()
        .and_then(|value| u64::try_from(value).ok());
    let public_sale_end = u128::from_str_radix(read_word(body, 4)?, 16)
        .ok()
        .and_then(|value| u64::try_from(value).ok());
    let max_sale_purchase_per_address = u128::from_str_radix(read_word(body, 8)?, 16)
        .ok()
        .and_then(|value| u32::try_from(value).ok());

    Some(SaleDetails {
        public_sale_active,
        public_sale_price,
        public_sale_start,
        public_sale_end,
        max_sale_purchase_per_address,
    })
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
