use std::str::FromStr;

use alloy_dyn_abi::{DynSolType, DynSolValue, JsonAbiExt, Specifier};
use alloy_json_abi::Function;
use alloy_primitives::{Address, Bytes, FixedBytes, I256, U256};
use anyhow::{Context, bail};
use mastermint_core::CallArg;

/// Strictly encode a Solidity function signature + dynamic `CallArg`s using `alloy-dyn-abi`.
/// Supports all static and dynamic ABI types (`uint*`, `int*`, `address`, `bool`, `bytes`,
/// `bytes1..bytes32`, `string`, `bytes32[]` Merkle proofs, `uint256[]`, nested arrays, tuples).
/// Rejects missing, extra, or mismatched arguments (no silent zero-padding).
pub fn encode_dynamic_calldata(
    signature: &str,
    args: &[CallArg],
    raw_override: Option<&str>,
) -> anyhow::Result<Vec<u8>> {
    if let Some(raw) = raw_override.map(str::trim).filter(|s| !s.is_empty()) {
        let clean = raw.trim_start_matches("0x").trim_start_matches("0X");
        return hex::decode(clean).context("invalid raw_calldata hex");
    }

    if args.len() == 1
        && let CallArg::RawCalldata(raw) = &args[0]
    {
        let clean = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
        return hex::decode(clean).context("invalid RawCalldata hex");
    }

    let sig = signature.trim();
    let func = Function::parse(sig)
        .with_context(|| format!("failed to parse Solidity function signature '{sig}'"))?;

    if func.inputs.len() != args.len() {
        bail!(
            "argument count mismatch for '{sig}': expected {} argument(s), got {}",
            func.inputs.len(),
            args.len()
        );
    }

    let mut values = Vec::with_capacity(args.len());
    for (idx, (param, arg)) in func.inputs.iter().zip(args.iter()).enumerate() {
        let sol_type = param.resolve().with_context(|| {
            format!(
                "failed to resolve ABI type for parameter #{idx} ('{}')",
                param.ty
            )
        })?;
        let val = convert_arg(&sol_type, arg)
            .with_context(|| format!("invalid argument #{idx} for type '{sol_type}'"))?;
        values.push(val);
    }

    func.abi_encode_input(&values)
        .with_context(|| format!("ABI encoding failed for '{sig}'"))
}

fn convert_arg(ty: &DynSolType, arg: &CallArg) -> anyhow::Result<DynSolValue> {
    match (ty, arg) {
        (DynSolType::Uint(bits), CallArg::Uint(raw)) => {
            let v = parse_u256(raw)?;
            Ok(DynSolValue::Uint(v, *bits))
        }
        (DynSolType::Int(bits), CallArg::Int(raw)) => {
            let v = I256::from_str(raw.trim()).context("invalid signed integer")?;
            Ok(DynSolValue::Int(v, *bits))
        }
        (DynSolType::Int(bits), CallArg::Uint(raw)) => {
            let v = I256::from_str(raw.trim()).context("invalid integer")?;
            Ok(DynSolValue::Int(v, *bits))
        }
        (DynSolType::Address, CallArg::Address(raw)) => {
            let addr = Address::from_str(raw.trim()).context("invalid EVM address")?;
            Ok(DynSolValue::Address(addr))
        }
        (DynSolType::Bool, CallArg::Bool(b)) => Ok(DynSolValue::Bool(*b)),
        (DynSolType::Bytes, CallArg::Bytes(raw)) => {
            let clean = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
            let bytes = hex::decode(clean).context("invalid hex bytes")?;
            Ok(DynSolValue::Bytes(bytes))
        }
        (DynSolType::FixedBytes(size), CallArg::FixedBytes(raw))
        | (DynSolType::FixedBytes(size), CallArg::Bytes(raw)) => {
            let clean = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
            let bytes = hex::decode(clean).context("invalid hex fixed bytes")?;
            if bytes.len() != *size {
                bail!("expected {} bytes, got {}", size, bytes.len());
            }
            let mut word = [0u8; 32];
            word[..*size].copy_from_slice(&bytes);
            Ok(DynSolValue::FixedBytes(FixedBytes::from(word), *size))
        }
        (DynSolType::String, CallArg::String(s)) => Ok(DynSolValue::String(s.clone())),
        (DynSolType::Array(inner), CallArg::Array(items)) => {
            let converted: anyhow::Result<Vec<_>> =
                items.iter().map(|item| convert_arg(inner, item)).collect();
            Ok(DynSolValue::Array(converted?))
        }
        (DynSolType::FixedArray(inner, expected_len), CallArg::Array(items)) => {
            if items.len() != *expected_len {
                bail!(
                    "fixed array expects {} elements, got {}",
                    expected_len,
                    items.len()
                );
            }
            let converted: anyhow::Result<Vec<_>> =
                items.iter().map(|item| convert_arg(inner, item)).collect();
            Ok(DynSolValue::FixedArray(converted?))
        }
        (DynSolType::Tuple(inner_types), CallArg::Tuple(items)) => {
            if inner_types.len() != items.len() {
                bail!(
                    "tuple expects {} fields, got {}",
                    inner_types.len(),
                    items.len()
                );
            }
            let converted: anyhow::Result<Vec<_>> = inner_types
                .iter()
                .zip(items.iter())
                .map(|(t, v)| convert_arg(t, v))
                .collect();
            Ok(DynSolValue::Tuple(converted?))
        }
        (_, CallArg::RawCalldata(_)) => {
            bail!("RawCalldata cannot be nested inside structured function arguments")
        }
        _ => bail!("type mismatch: expected Solidity '{ty}', got {arg:?}"),
    }
}

fn parse_u256(raw: &str) -> anyhow::Result<U256> {
    let trimmed = raw.trim();
    if let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        U256::from_str_radix(hex_part, 16).context("invalid hex uint")
    } else {
        U256::from_str(trimmed).context("invalid decimal uint")
    }
}

pub fn encode_hex_calldata(
    signature: &str,
    args: &[CallArg],
    raw_override: Option<&str>,
) -> anyhow::Result<String> {
    let bytes = encode_dynamic_calldata(signature, args, raw_override)?;
    Ok(format!("0x{}", hex::encode(bytes)))
}

#[allow(dead_code)]
fn _bytes_sanity(b: Bytes) -> usize {
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_manifold_merkle_proof_dynamic_array() {
        let proof1 = format!("0x{}", "aa".repeat(32));
        let proof2 = format!("0x{}", "bb".repeat(32));
        let encoded = encode_dynamic_calldata(
            "mint(address,uint256,uint32,bytes32[],address)",
            &[
                CallArg::Address("0x1111111111111111111111111111111111111111".into()),
                CallArg::Uint("1".into()),
                CallArg::Uint("0".into()),
                CallArg::Array(vec![
                    CallArg::FixedBytes(proof1),
                    CallArg::FixedBytes(proof2),
                ]),
                CallArg::Address("0x2222222222222222222222222222222222222222".into()),
            ],
            None,
        )
        .unwrap();

        // 4-byte selector + 5 head words + 1 length word + 2 proof words = 4 + 8*32 = 260 bytes
        assert_eq!(encoded.len(), 260);
    }

    #[test]
    fn encodes_signature_bytes_and_tuple() {
        let encoded = encode_dynamic_calldata(
            "claim((address,uint256),bytes)",
            &[
                CallArg::Tuple(vec![
                    CallArg::Address("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into()),
                    CallArg::Uint("3".into()),
                ]),
                CallArg::Bytes("0xdeadbeef".into()),
            ],
            None,
        )
        .unwrap();
        assert!(encoded.len() > 100);
    }

    #[test]
    fn rejects_missing_arguments_instead_of_zero_padding() {
        let err =
            encode_dynamic_calldata("mint(uint256,address)", &[CallArg::Uint("1".into())], None)
                .unwrap_err();
        assert!(err.to_string().contains("argument count mismatch"));
    }

    #[test]
    fn supports_raw_calldata_override() {
        let encoded = encode_dynamic_calldata("mint()", &[], Some("0x1249c58b")).unwrap();
        assert_eq!(hex::encode(encoded), "1249c58b");
    }
}
