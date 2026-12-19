use rpc::ChainReadProvider;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::ResolvedAbi;

/// Canonical Manifold LazyPayableClaim mint function signatures.
pub const MANIFOLD_MINT_SIGNATURE: &str = "mint(address,uint256,uint32,bytes32[],address)";
pub const MANIFOLD_MINT_BATCH_SIGNATURE: &str =
    "mintBatch(address,uint256,uint16,uint32[],bytes32[][],address)";

/// `getExtensions()` selector = keccak256("getExtensions()")[..4] = 0x83b7db63
const GET_EXTENSIONS_SELECTOR: &str = "0x83b7db63";
/// `getClaim(address,uint256)` selector = keccak256("getClaim(address,uint256)")[..4] = 0x0f79ab39
const GET_CLAIM_SELECTOR_PREFIX: &str = "0f79ab39";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifoldClaimInfo {
    pub extension_address: String,
    pub creator_contract: String,
    pub instance_id: u64,
    pub cost_wei: String,
    pub merkle_root: String,
    pub requires_merkle_proof: bool,
    pub start_date: u64,
    pub end_date: u64,
    pub mint_signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifoldDetection {
    pub warnings: Vec<String>,
    pub extensions: Vec<String>,
    pub resolved_claim: Option<ManifoldClaimInfo>,
}

pub fn is_manifold_creator(abi: &ResolvedAbi) -> bool {
    has_function(abi, "getExtensions", 0)
        || has_function(abi, "setApproveTransfer", 1)
        || has_function(abi, "registerExtension", 2)
}

pub fn detect_manifold_lazy_claim(abi: &ResolvedAbi) -> Option<ManifoldDetection> {
    if !is_manifold_creator(abi) {
        return None;
    }

    Some(ManifoldDetection {
        warnings: vec![
            "Manifold creator contract detected: resolve lazy claim extension via resolve_manifold_claim() before minting".to_string(),
        ],
        extensions: Vec::new(),
        resolved_claim: None,
    })
}

/// On-chain resolution for Manifold Creator contracts:
/// 1. Calls `getExtensions()` on `creator_address` to discover registered extensions.
/// 2. Probes `getClaim(creator, instance_id)` on each extension (using `instance_id_hint` or scanning 1..=5).
/// 3. Decodes claim cost, Merkle root, start/end timestamps, and returns the exact mint signature.
pub async fn resolve_manifold_claim(
    chain: &dyn ChainReadProvider,
    creator_address: &str,
    instance_id_hint: Option<u64>,
) -> anyhow::Result<ManifoldDetection> {
    let raw_exts = chain
        .eth_call(creator_address, GET_EXTENSIONS_SELECTOR)
        .await?;
    let extensions = decode_address_array(&raw_exts);

    if extensions.is_empty() {
        return Ok(ManifoldDetection {
            warnings: vec![
                "Manifold creator contract returned 0 extensions from getExtensions()".to_string(),
            ],
            extensions,
            resolved_claim: None,
        });
    }

    let candidate_ids: Vec<u64> = match instance_id_hint {
        Some(id) => vec![id],
        None => vec![1, 2, 3, 4, 5],
    };

    for ext in &extensions {
        for &instance_id in &candidate_ids {
            let calldata = encode_get_claim(creator_address, instance_id);
            if let Ok(raw) = chain.eth_call(ext, &calldata).await
                && let Some(claim) = decode_manifold_claim(ext, creator_address, instance_id, &raw)
            {
                let mut warnings = Vec::new();
                if claim.requires_merkle_proof {
                    warnings.push(
                            "Manifold claim has a non-zero Merkle root: supply allowlist Merkle proof before minting".to_string(),
                        );
                }
                return Ok(ManifoldDetection {
                    warnings,
                    extensions,
                    resolved_claim: Some(claim),
                });
            }
        }
    }

    Ok(ManifoldDetection {
        warnings: vec![format!(
            "Found {} Manifold extension(s), but could not auto-resolve active claim instance ID; pass explicit instance_id",
            extensions.len()
        )],
        extensions,
        resolved_claim: None,
    })
}

/// Decode ABI-encoded `address[]` returned by `getExtensions()`.
pub fn decode_address_array(hex_data: &str) -> Vec<String> {
    let clean = hex_data.trim().trim_start_matches("0x");
    let bytes = match hex::decode(clean) {
        Ok(b) if b.len() >= 64 => b,
        _ => return Vec::new(),
    };

    let Some(offset) = word_to_usize_checked(&bytes[0..32]) else {
        return Vec::new();
    };
    let Some(len_end) = offset.checked_add(32) else {
        return Vec::new();
    };
    if len_end > bytes.len() {
        return Vec::new();
    }
    let Some(len) = word_to_usize_checked(&bytes[offset..len_end]) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(len.min(64));
    for i in 0..len.min(64) {
        let Some(item_offset) = i.checked_mul(32) else {
            break;
        };
        let Some(start) = len_end.checked_add(item_offset) else {
            break;
        };
        let Some(end) = start.checked_add(32) else {
            break;
        };
        if end > bytes.len() {
            break;
        }
        let addr = format!("0x{}", hex::encode(&bytes[start + 12..end]));
        out.push(addr);
    }
    out
}

fn encode_get_claim(creator: &str, instance_id: u64) -> String {
    let addr = creator.trim().trim_start_matches("0x").to_ascii_lowercase();
    let padded_addr = format!("{addr:0>64}");
    let padded_id = format!("{instance_id:064x}");
    format!("0x{GET_CLAIM_SELECTOR_PREFIX}{padded_addr}{padded_id}")
}

/// Decode Manifold LazyPayableClaim `Claim` struct, supporting:
/// - ERC-1155 `LazyPayableClaim` (word 6 = merkleRoot, word 7 = location offset, word 8 = tokenId, word 9 = cost)
/// - ERC-721 v1 `LazyPayableClaim` (word 6 = identical bool, word 7 = merkleRoot, word 8 = location offset, word 9 = cost)
/// - ERC-721 v2 `LazyPayableClaim` (word 6 = contractVersion uint8, word 7 = identical bool, word 8 = merkleRoot, word 9 = location offset, word 10 = cost)
fn decode_manifold_claim(
    extension: &str,
    creator: &str,
    instance_id: u64,
    hex_data: &str,
) -> Option<ManifoldClaimInfo> {
    let clean = hex_data.trim().trim_start_matches("0x");
    let bytes = hex::decode(clean).ok()?;
    // Dynamic tuple begins with 32-byte head offset if struct contains `string location`.
    let base: usize = if bytes.len() >= 32 && word_to_usize_checked(&bytes[0..32]) == Some(32) {
        32
    } else {
        0
    };
    if bytes.len() < base.checked_add(10 * 32)? {
        return None;
    }

    let word = |idx: usize| -> Option<&[u8]> {
        let start = base.checked_add(idx.checked_mul(32)?)?;
        let end = start.checked_add(32)?;
        bytes.get(start..end)
    };
    let is_valid_string_offset = |idx: usize| -> bool {
        let Some(w) = word(idx) else {
            return false;
        };
        let Some(off) = word_to_usize_checked(w) else {
            return false;
        };
        off >= 10 * 32
            && off % 32 == 0
            && base
                .checked_add(off)
                .and_then(|o| o.checked_add(32))
                .is_some_and(|e| e <= bytes.len())
    };
    let is_small_uint = |idx: usize, max_val: u64| -> bool {
        word(idx)
            .and_then(word_to_u64_checked)
            .is_some_and(|v| v <= max_val)
    };

    let total_max = word_to_u64(word(1)?);
    let start_date = word_to_u64(word(3)?);
    let end_date = word_to_u64(word(4)?);

    let (merkle_root_bytes, cost) = if bytes.len() >= base.checked_add(11 * 32)?
        && is_valid_string_offset(9)
        && is_small_uint(6, 255)
        && is_small_uint(7, 1)
    {
        // ERC-721 LazyPayableClaim v2 (contractVersion + identical before merkleRoot)
        (word(8)?, word_to_u128(word(10)?))
    } else if is_valid_string_offset(8) && is_small_uint(6, 1) {
        // ERC-721 LazyPayableClaim v1 (identical bool at word 6, merkleRoot at word 7)
        (word(7)?, word_to_u128(word(9)?))
    } else {
        // ERC-1155 LazyPayableClaim (merkleRoot at word 6, cost at word 9)
        (word(6)?, word_to_u128(word(9)?))
    };

    // Reject all-zero uninitialized claim slots.
    if total_max == 0 && start_date == 0 && end_date == 0 && cost == 0 {
        return None;
    }

    let merkle_root = format!("0x{}", hex::encode(merkle_root_bytes));
    let requires_merkle_proof = merkle_root_bytes.iter().any(|&b| b != 0);

    Some(ManifoldClaimInfo {
        extension_address: extension.to_ascii_lowercase(),
        creator_contract: creator.to_ascii_lowercase(),
        instance_id,
        cost_wei: cost.to_string(),
        merkle_root,
        requires_merkle_proof,
        start_date,
        end_date,
        mint_signature: MANIFOLD_MINT_SIGNATURE.to_string(),
    })
}

pub fn manifold_mint_selector() -> String {
    let hash = Keccak256::digest(MANIFOLD_MINT_SIGNATURE.as_bytes());
    format!("0x{}", hex::encode(&hash[..4]))
}

fn word_to_usize_checked(word: &[u8]) -> Option<usize> {
    word_to_u64_checked(word).and_then(|v| usize::try_from(v).ok())
}

fn word_to_u64_checked(word: &[u8]) -> Option<u64> {
    if word.len() != 32 || word[..24].iter().any(|&b| b != 0) {
        return None;
    }
    Some(word_to_u64(word))
}

fn word_to_u64(word: &[u8]) -> u64 {
    let mut arr = [0u8; 8];
    arr.copy_from_slice(&word[24..32]);
    u64::from_be_bytes(arr)
}

fn word_to_u128(word: &[u8]) -> u128 {
    let mut arr = [0u8; 16];
    arr.copy_from_slice(&word[16..32]);
    u128::from_be_bytes(arr)
}

fn has_function(abi: &ResolvedAbi, name: &str, expected_inputs: usize) -> bool {
    abi.functions.iter().any(|function| {
        function.name.eq_ignore_ascii_case(name) && function.inputs.len() == expected_inputs
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpc::MockChainReadProvider;

    #[test]
    fn decode_address_array_parses_extension_list() {
        let mut raw = Vec::new();
        // offset = 32
        raw.extend_from_slice(&[0u8; 31]);
        raw.push(32);
        // len = 1
        raw.extend_from_slice(&[0u8; 31]);
        raw.push(1);
        // address 0x2222...2222
        raw.extend_from_slice(&[0u8; 12]);
        raw.extend_from_slice(&[0x22u8; 20]);

        let addrs = decode_address_array(&format!("0x{}", hex::encode(raw)));
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0], format!("0x{}", "22".repeat(20)));
    }

    #[tokio::test]
    async fn resolve_manifold_claim_decodes_extension_and_claim_details() {
        let creator = format!("0x{}", "11".repeat(20));
        let ext = format!("0x{}", "22".repeat(20));

        // Encode getExtensions() response with 1 extension
        let mut ext_resp = Vec::new();
        ext_resp.extend_from_slice(&[0u8; 31]);
        ext_resp.push(32);
        ext_resp.extend_from_slice(&[0u8; 31]);
        ext_resp.push(1);
        ext_resp.extend_from_slice(&[0u8; 12]);
        ext_resp.extend_from_slice(&[0x22u8; 20]);

        // Encode getClaim(creator, 1) response: 32-byte tuple offset + 10 words
        let mut claim_resp = Vec::new();
        claim_resp.extend_from_slice(&[0u8; 31]);
        claim_resp.push(32); // head offset
        let mut words = vec![[0u8; 32]; 10];
        words[1][31] = 100; // totalMax = 100
        words[3][28..32].copy_from_slice(&1_700_000_000u32.to_be_bytes()); // startDate
        words[4][28..32].copy_from_slice(&1_800_000_000u32.to_be_bytes()); // endDate
        words[6][0] = 0xab; // non-zero merkleRoot
        let cost_wei: u128 = 50_000_000_000_000_000; // 0.05 ETH
        words[9][16..32].copy_from_slice(&cost_wei.to_be_bytes());
        for w in words {
            claim_resp.extend_from_slice(&w);
        }

        let mock = MockChainReadProvider::default();
        mock.expect_call(
            &creator,
            GET_EXTENSIONS_SELECTOR,
            format!("0x{}", hex::encode(ext_resp)),
        );
        let claim_calldata = encode_get_claim(&creator, 1);
        mock.expect_call(
            &ext,
            &claim_calldata,
            format!("0x{}", hex::encode(claim_resp)),
        );

        let detection = resolve_manifold_claim(&mock, &creator, Some(1))
            .await
            .unwrap();
        assert_eq!(detection.extensions, vec![ext.clone()]);
        let claim = detection.resolved_claim.expect("should resolve claim");
        assert_eq!(claim.extension_address, ext);
        assert_eq!(claim.instance_id, 1);
        assert_eq!(claim.cost_wei, cost_wei.to_string());
        assert!(claim.requires_merkle_proof);
        assert_eq!(claim.mint_signature, MANIFOLD_MINT_SIGNATURE);
    }

    #[test]
    fn canonical_manifold_selectors_match_keccak() {
        assert_eq!(
            GET_EXTENSIONS_SELECTOR,
            crate::function_selector("getExtensions", &[])
        );
        assert_eq!(GET_EXTENSIONS_SELECTOR, "0x83b7db63");
        assert_eq!(
            format!("0x{GET_CLAIM_SELECTOR_PREFIX}"),
            crate::function_selector("getClaim", &["address".to_string(), "uint256".to_string()])
        );
        assert_eq!(GET_CLAIM_SELECTOR_PREFIX, "0f79ab39");
    }

    #[test]
    fn decode_manifold_claim_handles_erc721_v1_and_v2_layouts() {
        let creator = format!("0x{}", "11".repeat(20));
        let ext = format!("0x{}", "22".repeat(20));

        // ERC-721 v1: word 6 = identical (1), word 7 = merkleRoot (0x00..00), word 8 = location offset (384), word 9 = cost
        let mut v1 = Vec::new();
        v1.extend_from_slice(&[0u8; 31]);
        v1.push(32); // dynamic tuple head offset
        let mut words_v1 = vec![[0u8; 32]; 13];
        words_v1[1][31] = 50; // totalMax
        words_v1[6][31] = 1; // identical = true (NOT merkleRoot!)
        words_v1[8][30..32].copy_from_slice(&(12u16 * 32).to_be_bytes()); // location offset = 384
        let cost_v1: u128 = 20_000_000_000_000_000;
        words_v1[9][16..32].copy_from_slice(&cost_v1.to_be_bytes());
        for w in words_v1 {
            v1.extend_from_slice(&w);
        }
        let claim_v1 = decode_manifold_claim(&ext, &creator, 1, &format!("0x{}", hex::encode(v1)))
            .expect("v1 claim should decode");
        assert!(!claim_v1.requires_merkle_proof);
        assert_eq!(claim_v1.cost_wei, cost_v1.to_string());

        // ERC-721 v2: word 6 = contractVersion (2), word 7 = identical (1), word 8 = merkleRoot (0xcd..), word 9 = location offset (448), word 10 = cost
        let mut v2 = Vec::new();
        v2.extend_from_slice(&[0u8; 31]);
        v2.push(32);
        let mut words_v2 = vec![[0u8; 32]; 15];
        words_v2[1][31] = 100;
        words_v2[6][31] = 2; // contractVersion
        words_v2[7][31] = 1; // identical
        words_v2[8][0] = 0xcd; // merkleRoot
        words_v2[9][30..32].copy_from_slice(&(14u16 * 32).to_be_bytes()); // location offset = 448
        let cost_v2: u128 = 75_000_000_000_000_000;
        words_v2[10][16..32].copy_from_slice(&cost_v2.to_be_bytes());
        for w in words_v2 {
            v2.extend_from_slice(&w);
        }
        let claim_v2 = decode_manifold_claim(&ext, &creator, 2, &format!("0x{}", hex::encode(v2)))
            .expect("v2 claim should decode");
        assert!(claim_v2.requires_merkle_proof);
        assert!(claim_v2.merkle_root.starts_with("0xcd"));
        assert_eq!(claim_v2.cost_wei, cost_v2.to_string());
    }

    #[test]
    fn decode_address_array_rejects_overflow_offsets() {
        let mut raw = vec![0xffu8; 64];
        assert!(decode_address_array(&format!("0x{}", hex::encode(&raw))).is_empty());
        // Valid offset 32 but huge length with upper bytes set
        raw[..31].fill(0);
        raw[31] = 32;
        assert!(decode_address_array(&format!("0x{}", hex::encode(&raw))).is_empty());
    }
}
