use rpc::ChainReadProvider;

use crate::{function_selector, FunctionDescriptor, ResolvedAbi, SaleState};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenericSaleDetection {
    pub price_wei: Option<String>,
    pub max_per_tx: Option<u32>,
    pub sale_state: Option<SaleState>,
}

pub async fn detect_generic_sale<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
) -> anyhow::Result<GenericSaleDetection>
where
    C: ChainReadProvider + ?Sized,
{
    let price_wei = first_uint_probe(
        contract,
        abi,
        chain,
        &["mintPrice", "price", "cost", "publicSalePrice"],
    )
    .await?;
    let max_per_tx = first_u32_probe(
        contract,
        abi,
        chain,
        &[
            "maxMintAmountPerTx",
            "MAX_PER_TX",
            "maxPerTx",
            "maxMintPerTx",
        ],
    )
    .await?;
    let max_per_wallet = first_u32_probe(
        contract,
        abi,
        chain,
        &["maxPerWallet", "maxMintPerWallet", "walletLimit"],
    )
    .await?;
    let active = first_bool_probe(
        contract,
        abi,
        chain,
        &[
            "saleIsActive",
            "mintActive",
            "publicSaleActive",
            "isPublicSaleActive",
        ],
    )
    .await?;
    let sale_state = (active.is_some() || max_per_wallet.is_some() || max_per_tx.is_some())
        .then_some(SaleState {
            active,
            start_time: None,
            end_time: None,
            max_per_wallet,
            max_per_tx,
        });

    Ok(GenericSaleDetection {
        price_wei,
        max_per_tx,
        sale_state,
    })
}

async fn first_uint_probe<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
    names: &[&str],
) -> anyhow::Result<Option<String>>
where
    C: ChainReadProvider + ?Sized,
{
    let mut last_error = None;
    for name in names {
        if let Some(selector) = selector_for_zero_arg_function(abi, name) {
            match chain.eth_call(contract, &selector).await {
                Ok(response) => {
                    if let Some(value) = decode_uint_string(&response) {
                        return Ok(Some(value));
                    }
                }
                Err(error) => {
                    last_error = Some(error);
                }
            }
        }
    }
    if let Some(error) = last_error {
        return Err(error);
    }
    Ok(None)
}

async fn first_u32_probe<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
    names: &[&str],
) -> anyhow::Result<Option<u32>>
where
    C: ChainReadProvider + ?Sized,
{
    Ok(first_uint_probe(contract, abi, chain, names)
        .await?
        .and_then(|value| value.parse().ok()))
}

async fn first_bool_probe<C>(
    contract: &str,
    abi: &ResolvedAbi,
    chain: &C,
    names: &[&str],
) -> anyhow::Result<Option<bool>>
where
    C: ChainReadProvider + ?Sized,
{
    Ok(first_uint_probe(contract, abi, chain, names)
        .await?
        .map(|value| value != "0"))
}

fn selector_for_zero_arg_function(abi: &ResolvedAbi, name: &str) -> Option<String> {
    abi.functions
        .iter()
        .find(|function| same_name_zero_arg(function, name))
        .map(|function| {
            if function.selector.starts_with("0x") {
                function.selector.clone()
            } else {
                function_selector(name, &[])
            }
        })
}

fn same_name_zero_arg(function: &FunctionDescriptor, name: &str) -> bool {
    function.inputs.is_empty() && function.name.eq_ignore_ascii_case(name)
}

fn decode_uint_string(hex: &str) -> Option<String> {
    let body = hex.trim().strip_prefix("0x").unwrap_or(hex);
    if body.len() < 64 {
        return None;
    }
    let word = &body[..64];
    if !word.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&word[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes_to_decimal_string(&bytes))
}

fn bytes_to_decimal_string(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = Vec::with_capacity(80);
    digits.push(0);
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
    if digits.iter().all(|d| *d == 0) {
        return "0".to_string();
    }
    digits.iter().rev().map(|d| (b'0' + d) as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_uint_string_preserves_full_uint256_precision() {
        assert_eq!(
            decode_uint_string(
                "0xffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
            )
            .as_deref(),
            Some("115792089237316195423570985008687907853269984665640564039457584007913129639935")
        );
    }
}
