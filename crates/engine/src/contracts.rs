//! Rust ABI helpers for the optional Foundry Solidity contracts in `contracts/src/`:
//! - `Disperse.sol`: `disperseEther(address[],uint256[])` & `sweepERC721(address,address,uint256[])`
//! - `BatchMinter.sol`: `batchMint(address,bytes,uint256,uint256,address)`

use mastermint_core::CallArg;
use tx_pipeline::encode_dynamic_calldata;

pub const DISPERSE_ETHER_SIG: &str = "disperseEther(address[],uint256[])";
pub const SWEEP_ERC721_SIG: &str = "sweepERC721(address,address,uint256[])";
pub const BATCH_MINT_SIG: &str = "batchMint(address,bytes,uint256,uint256,address)";

/// Encode `Disperse.disperseEther(address[] recipients, uint256[] values)`.
pub fn encode_disperse_ether(
    recipients: &[String],
    values_wei: &[u128],
) -> anyhow::Result<Vec<u8>> {
    let addr_args: Vec<CallArg> = recipients
        .iter()
        .map(|a| CallArg::Address(a.clone()))
        .collect();
    let val_args: Vec<CallArg> = values_wei
        .iter()
        .map(|v| CallArg::Uint(v.to_string()))
        .collect();
    encode_dynamic_calldata(
        DISPERSE_ETHER_SIG,
        &[CallArg::Array(addr_args), CallArg::Array(val_args)],
        None,
    )
}

/// Encode `Disperse.sweepERC721(address collection, address recipient, uint256[] tokenIds)`.
pub fn encode_sweep_erc721(
    collection: &str,
    recipient: &str,
    token_ids: &[String],
) -> anyhow::Result<Vec<u8>> {
    let ids: Vec<CallArg> = token_ids
        .iter()
        .map(|id| CallArg::Uint(id.clone()))
        .collect();
    encode_dynamic_calldata(
        SWEEP_ERC721_SIG,
        &[
            CallArg::Address(collection.to_string()),
            CallArg::Address(recipient.to_string()),
            CallArg::Array(ids),
        ],
        None,
    )
}

/// Encode `BatchMinter.batchMint(address target, bytes mintCalldata, uint256 count, uint256 valueEach, address recipient)`.
pub fn encode_batch_mint(
    target_contract: &str,
    mint_calldata_hex: &str,
    count: u64,
    value_each_wei: u128,
    recipient: &str,
) -> anyhow::Result<Vec<u8>> {
    encode_dynamic_calldata(
        BATCH_MINT_SIG,
        &[
            CallArg::Address(target_contract.to_string()),
            CallArg::Bytes(mint_calldata_hex.to_string()),
            CallArg::Uint(count.to_string()),
            CallArg::Uint(value_each_wei.to_string()),
            CallArg::Address(recipient.to_string()),
        ],
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_disperse_and_batch_mint_calldata() {
        let disperse = encode_disperse_ether(
            &[
                "0x1111111111111111111111111111111111111111".into(),
                "0x2222222222222222222222222222222222222222".into(),
            ],
            &[10_000_000_000_000_000, 10_000_000_000_000_000],
        )
        .unwrap();
        assert!(disperse.len() > 4 + 64);

        let batch = encode_batch_mint(
            "0x3333333333333333333333333333333333333333",
            "0x1249c58b",
            3,
            10_000_000_000_000_000,
            "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266",
        )
        .unwrap();
        assert!(batch.len() > 4 + 160);
    }
}
