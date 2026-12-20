use std::str::FromStr;

use alloy_primitives::{Address, Bytes, TxKind, U256};
use revm::{
    Context, ExecuteEvm, MainBuilder, MainContext,
    context::TxEnv,
    context_interface::{ContextTr, result::ExecutionResult},
    database::{DatabaseCommit, InMemoryDB},
    state::{AccountInfo, Bytecode},
};
use rpc::ChainReadProvider;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationRequest {
    pub chain_id: u64,
    pub from: String,
    pub to: String,
    pub value_wei: u128,
    pub calldata_hex: String,
    pub gas_limit: Option<u64>,
    pub gas_buffer_pct: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationOutcome {
    pub success: bool,
    pub gas_used: u64,
    pub recommended_gas_limit: u64,
    pub return_data_hex: String,
    pub revert_reason: Option<String>,
    pub engine_used: String,
    pub tx_origin_restricted: bool,
    pub warnings: Vec<String>,
}

/// Pre-flight simulator combining RPC `eth_call`/`eth_estimateGas` with local REVM execution.
pub struct Simulator;

impl Simulator {
    /// Simulates an ERC-721 `safeTransferFrom(owner, receiver, token_id)` via `eth_call`
    /// to verify that a minted NFT is actually transferable (anti-honeypot / soulbound check).
    pub async fn check_erc721_transferability(
        chain: &dyn ChainReadProvider,
        chain_id: u64,
        contract: &str,
        owner: &str,
        receiver: &str,
        token_id: u128,
    ) -> SimulationOutcome {
        let owner_hex = owner.trim().trim_start_matches("0x").to_ascii_lowercase();
        let recv_hex = receiver
            .trim()
            .trim_start_matches("0x")
            .to_ascii_lowercase();
        let calldata_hex = format!("0x42842e0e{owner_hex:0>64}{recv_hex:0>64}{token_id:064x}");
        Self::simulate_via_rpc(
            chain,
            &SimulationRequest {
                chain_id,
                from: owner.to_string(),
                to: contract.to_string(),
                calldata_hex,
                value_wei: 0,
                gas_limit: Some(250_000),
                gas_buffer_pct: 20,
            },
        )
        .await
    }

    /// Run RPC pre-flight simulation (`eth_call` + `eth_estimateGas` in parallel) with gas buffer.
    /// When `req.gas_limit` is already known, skips `eth_estimateGas` completely to save an RPC round-trip.
    pub async fn simulate_via_rpc(
        chain: &dyn ChainReadProvider,
        req: &SimulationRequest,
    ) -> SimulationOutcome {
        let mut warnings = Vec::new();
        let (call_res, est_res) = if req.gas_limit.is_some() {
            (
                chain
                    .eth_call_with_from(Some(&req.from), &req.to, req.value_wei, &req.calldata_hex)
                    .await,
                None,
            )
        } else {
            let (c, e) = tokio::join!(
                chain.eth_call_with_from(
                    Some(&req.from),
                    &req.to,
                    req.value_wei,
                    &req.calldata_hex
                ),
                chain.estimate_gas(Some(&req.from), &req.to, req.value_wei, &req.calldata_hex),
            );
            (c, Some(e))
        };

        match call_res {
            Ok(ret_hex) => {
                let gas_used = match est_res {
                    Some(Ok(g)) => g,
                    Some(Err(err)) => {
                        warnings.push(format!(
                            "eth_estimateGas failed ({err}); using fallback gas limit"
                        ));
                        req.gas_limit.unwrap_or(250_000)
                    }
                    None => req.gas_limit.unwrap_or(250_000),
                };

                let buffered = apply_gas_buffer(gas_used, req.gas_buffer_pct);
                let recommended = req.gas_limit.unwrap_or(buffered).max(21_000);

                SimulationOutcome {
                    success: true,
                    gas_used,
                    recommended_gas_limit: recommended,
                    return_data_hex: ret_hex,
                    revert_reason: None,
                    engine_used: "rpc_eth_call".to_string(),
                    tx_origin_restricted: false,
                    warnings,
                }
            }
            Err(err) => {
                let err_str = err.to_string();
                let decoded = extract_revert_from_rpc_error(&err_str).unwrap_or(err_str);
                SimulationOutcome {
                    success: false,
                    gas_used: 0,
                    recommended_gas_limit: req.gas_limit.unwrap_or(250_000),
                    return_data_hex: "0x".to_string(),
                    revert_reason: Some(decoded),
                    engine_used: "rpc_eth_call".to_string(),
                    tx_origin_restricted: false,
                    warnings,
                }
            }
        }
    }

    /// Run a local REVM simulation against supplied contract bytecode & sender balance.
    /// Also checks whether `tx.origin == msg.sender` is enforced (critical before using `BatchMinter.sol`).
    pub fn simulate_local_revm(
        req: &SimulationRequest,
        contract_bytecode: &[u8],
        sender_balance_wei: u128,
    ) -> anyhow::Result<SimulationOutcome> {
        let caller = parse_address(&req.from)?;
        let target = parse_address(&req.to)?;
        let calldata = decode_hex_bytes(&req.calldata_hex)?;
        let gas_limit = req.gas_limit.unwrap_or(3_000_000);

        let result = run_revm_once(
            req.chain_id,
            caller,
            target,
            req.value_wei,
            calldata.clone(),
            gas_limit,
            contract_bytecode,
            sender_balance_wei,
        )?;

        let mut warnings = Vec::new();
        let tx_origin_restricted = contains_origin_opcode(contract_bytecode);
        if tx_origin_restricted {
            warnings.push(
                "Contract bytecode contains ORIGIN opcode (0x32): may reject smart-contract BatchMinter calls (tx.origin == msg.sender check)".to_string(),
            );
        }

        match result {
            ExecutionResult::Success {
                gas_used, output, ..
            } => {
                let out_bytes = output.data();
                let recommended = apply_gas_buffer(gas_used, req.gas_buffer_pct).max(21_000);
                Ok(SimulationOutcome {
                    success: true,
                    gas_used,
                    recommended_gas_limit: recommended,
                    return_data_hex: format!("0x{}", hex::encode(out_bytes)),
                    revert_reason: None,
                    engine_used: "revm_local".to_string(),
                    tx_origin_restricted,
                    warnings,
                })
            }
            ExecutionResult::Revert { gas_used, output } => {
                let reason = decode_revert_bytes(output.as_ref());
                Ok(SimulationOutcome {
                    success: false,
                    gas_used,
                    recommended_gas_limit: gas_limit,
                    return_data_hex: format!("0x{}", hex::encode(output.as_ref())),
                    revert_reason: Some(reason),
                    engine_used: "revm_local".to_string(),
                    tx_origin_restricted,
                    warnings,
                })
            }
            ExecutionResult::Halt { reason, gas_used } => Ok(SimulationOutcome {
                success: false,
                gas_used,
                recommended_gas_limit: gas_limit,
                return_data_hex: "0x".to_string(),
                revert_reason: Some(format!("EVM halted: {reason:?}")),
                engine_used: "revm_local".to_string(),
                tx_origin_restricted,
                warnings,
            }),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_revm_once(
    chain_id: u64,
    caller: Address,
    target: Address,
    value_wei: u128,
    calldata: Vec<u8>,
    gas_limit: u64,
    contract_bytecode: &[u8],
    sender_balance_wei: u128,
) -> anyhow::Result<ExecutionResult> {
    let mut db = InMemoryDB::default();

    db.insert_account_info(
        caller,
        AccountInfo {
            balance: U256::from(sender_balance_wei),
            nonce: 0,
            ..Default::default()
        },
    );

    let bytecode = Bytecode::new_raw(Bytes::copy_from_slice(contract_bytecode));
    db.insert_account_info(
        target,
        AccountInfo {
            balance: U256::ZERO,
            nonce: 1,
            code_hash: bytecode.hash_slow(),
            code: Some(bytecode),
        },
    );

    let tx = TxEnv::builder()
        .caller(caller)
        .kind(TxKind::Call(target))
        .value(U256::from(value_wei))
        .data(Bytes::from(calldata))
        .gas_limit(gas_limit)
        .gas_price(0)
        .chain_id(Some(chain_id))
        .build()
        .map_err(|e| anyhow::anyhow!("failed to build revm TxEnv: {e:?}"))?;

    let mut evm = Context::mainnet().with_db(db).build_mainnet();
    let res_and_state = evm
        .transact(tx)
        .map_err(|e| anyhow::anyhow!("revm execution error: {e:?}"))?;
    Ok(res_and_state.result)
}

/// Simulates a batch of transactions sequentially against ONE shared in-memory REVM state.
/// Mutations from tx #i (e.g., `totalMinted++`, balances, nonces) persist into tx #(i+1),
/// catching mid-bundle reverts (like "wallet #8 hits sold out") before broadcasting.
pub fn simulate_sequential_local_revm(
    txs: &[SimulationRequest],
    target_contract: &str,
    contract_bytecode: &[u8],
    initial_storage: &[(U256, U256)],
    sender_balance_wei: u128,
) -> anyhow::Result<Vec<SimulationOutcome>> {
    if txs.is_empty() {
        return Ok(Vec::new());
    }
    let target = parse_address(target_contract)?;
    let chain_id = txs[0].chain_id;
    let tx_origin_restricted = contains_origin_opcode(contract_bytecode);

    let mut db = InMemoryDB::default();
    let bytecode = Bytecode::new_raw(Bytes::copy_from_slice(contract_bytecode));
    db.insert_account_info(
        target,
        AccountInfo {
            balance: U256::ZERO,
            nonce: 1,
            code_hash: bytecode.hash_slow(),
            code: Some(bytecode),
        },
    );
    for &(slot, val) in initial_storage {
        db.insert_account_storage(target, slot, val)
            .map_err(|e| anyhow::anyhow!("failed to seed revm storage: {e:?}"))?;
    }

    // Seed distinct callers with initial balance.
    for req in txs {
        let caller = parse_address(&req.from)?;
        if !db.cache.accounts.contains_key(&caller) {
            db.insert_account_info(
                caller,
                AccountInfo {
                    balance: U256::from(sender_balance_wei),
                    nonce: 0,
                    ..Default::default()
                },
            );
        }
    }

    let mut evm = Context::mainnet().with_db(db).build_mainnet();
    let mut outcomes = Vec::with_capacity(txs.len());

    for req in txs {
        let caller = parse_address(&req.from)?;
        let to = parse_address(&req.to)?;
        let calldata = decode_hex_bytes(&req.calldata_hex)?;
        let gas_limit = req.gas_limit.unwrap_or(3_000_000);
        let nonce = evm
            .db_mut()
            .cache
            .accounts
            .get(&caller)
            .map(|a| a.info.nonce)
            .unwrap_or(0);

        let tx = TxEnv::builder()
            .caller(caller)
            .kind(TxKind::Call(to))
            .value(U256::from(req.value_wei))
            .data(Bytes::from(calldata))
            .gas_limit(gas_limit)
            .gas_price(0)
            .nonce(nonce)
            .chain_id(Some(chain_id))
            .build()
            .map_err(|e| anyhow::anyhow!("failed to build revm TxEnv: {e:?}"))?;

        let res_and_state = evm
            .transact(tx)
            .map_err(|e| anyhow::anyhow!("revm sequential error: {e:?}"))?;
        let result = res_and_state.result;

        let mut warnings = Vec::new();
        if tx_origin_restricted {
            warnings.push(
                    "Contract bytecode contains ORIGIN opcode (0x32): may reject smart-contract BatchMinter calls"
                        .to_string(),
                );
        }

        match &result {
            ExecutionResult::Success {
                gas_used, output, ..
            } => {
                // Commit state changes so subsequent txs in the bundle observe them!
                evm.db_mut().commit(res_and_state.state);
                let recommended = apply_gas_buffer(*gas_used, req.gas_buffer_pct).max(21_000);
                outcomes.push(SimulationOutcome {
                    success: true,
                    gas_used: *gas_used,
                    recommended_gas_limit: recommended,
                    return_data_hex: format!("0x{}", hex::encode(output.data())),
                    revert_reason: None,
                    engine_used: "revm_sequential".to_string(),
                    tx_origin_restricted,
                    warnings,
                });
            }
            ExecutionResult::Revert { gas_used, output } => {
                outcomes.push(SimulationOutcome {
                    success: false,
                    gas_used: *gas_used,
                    recommended_gas_limit: apply_gas_buffer(*gas_used, req.gas_buffer_pct)
                        .max(21_000),
                    return_data_hex: format!("0x{}", hex::encode(output)),
                    revert_reason: Some(decode_revert_bytes(output)),
                    engine_used: "revm_sequential".to_string(),
                    tx_origin_restricted,
                    warnings,
                });
            }
            ExecutionResult::Halt { gas_used, reason } => {
                outcomes.push(SimulationOutcome {
                    success: false,
                    gas_used: *gas_used,
                    recommended_gas_limit: apply_gas_buffer(*gas_used, req.gas_buffer_pct)
                        .max(21_000),
                    return_data_hex: "0x".to_string(),
                    revert_reason: Some(format!("Halt: {reason:?}")),
                    engine_used: "revm_sequential".to_string(),
                    tx_origin_restricted,
                    warnings,
                });
            }
        }
    }

    Ok(outcomes)
}

/// Scan EVM bytecode for `ORIGIN` (0x32) opcode while skipping `PUSH1..PUSH32` immediate data.
pub fn contains_origin_opcode(bytecode: &[u8]) -> bool {
    let mut i = 0;
    while i < bytecode.len() {
        let op = bytecode[i];
        if op == 0x32 {
            return true;
        }
        if (0x60..=0x7f).contains(&op) {
            let push_bytes = (op - 0x5f) as usize;
            i += 1 + push_bytes;
        } else {
            i += 1;
        }
    }
    false
}

/// Decode Solidity revert payload (`Error(string)`, `Panic(uint256)`, or custom 4-byte selector).
pub fn decode_revert_bytes(data: &[u8]) -> String {
    if data.is_empty() {
        return "execution reverted (no revert data)".to_string();
    }

    // Error(string) = 0x08c379a0
    if data.len() >= 68
        && data[..4] == [0x08, 0xc3, 0x79, 0xa0]
        && data[36..60].iter().all(|&b| b == 0)
    {
        let mut len_bytes = [0u8; 8];
        len_bytes.copy_from_slice(&data[60..68]);
        if let Ok(str_len) = usize::try_from(u64::from_be_bytes(len_bytes))
            && let Some(end) = 68usize.checked_add(str_len)
            && end <= data.len()
            && let Ok(msg) = std::str::from_utf8(&data[68..end])
        {
            return format!("Error({msg})");
        }
    }

    // Panic(uint256) = 0x4e487b71
    if data.len() >= 36 && data[..4] == [0x4e, 0x48, 0x7b, 0x71] {
        let code = data[35];
        let desc = match code {
            0x01 => "assertion failed",
            0x11 => "arithmetic underflow/overflow",
            0x12 => "division or modulo by zero",
            0x21 => "invalid enum value",
            0x31 => "pop on empty array",
            0x32 => "array index out of bounds",
            0x41 => "out of memory",
            0x51 => "zero-initialized function pointer",
            _ => "unknown panic code",
        };
        return format!("Panic(0x{code:02x}: {desc})");
    }

    if data.len() >= 4 {
        let sel = hex::encode(&data[..4]);
        let known = match sel.as_str() {
            "e12d2314" => {
                if data.len() >= 68 {
                    let req = u64::from_be_bytes(data[28..36].try_into().unwrap_or([0; 8]));
                    let max = u64::from_be_bytes(data[60..68].try_into().unwrap_or([0; 8]));
                    return format!("MintQuantityExceedsMaxSupply(requested={req}, max={max})");
                }
                Some("MintQuantityExceedsMaxSupply")
            }
            "13da22f2" => Some("NotActive"),
            "c98c2d47" => Some("MintQuantityExceedsMaxMintedForWallet"),
            "0d35e921" => Some("IncorrectPayment"),
            "09bde339" => Some("InvalidProof"),
            "f477d26f" => Some("FeeRecipientNotAllowed"),
            "1fe7da08" => Some("PayerNotAllowed"),
            "b98dabea" => Some("MintQuantityExceedsMaxTokenSupplyForStage"),
            _ => None,
        };
        if let Some(name) = known {
            return format!("{name}(0x{sel})");
        }
        return format!(
            "CustomError(selector=0x{sel}, data=0x{})",
            hex::encode(&data[4..])
        );
    }

    format!("Revert(0x{})", hex::encode(data))
}

fn extract_revert_from_rpc_error(err: &str) -> Option<String> {
    let idx = err
        .find("(data: 0x")
        .map(|i| i + 7)
        .or_else(|| err.find("0x08c379a0"))
        .or_else(|| err.find("0x4e487b71"))?;
    let hex_slice = err[idx..]
        .split(|c: char| !c.is_ascii_hexdigit() && c != 'x')
        .next()?;
    if hex_slice.len() < 10 {
        return None;
    }
    let bytes = hex::decode(hex_slice.trim_start_matches("0x")).ok()?;
    Some(decode_revert_bytes(&bytes))
}

pub fn apply_gas_buffer(gas_used: u64, buffer_pct: u32) -> u64 {
    let pct = buffer_pct.min(200) as u128;
    let buffered = (gas_used as u128).saturating_mul(100 + pct) / 100;
    buffered.min(u64::MAX as u128) as u64
}

/// Translate raw EVM/RPC revert strings or custom error names into human-readable mint explanations.
pub fn humanize_revert_reason(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("mintquantityexceedsmaxsupply") || lower.contains("e12d2314") {
        return format!("Sold Out / Max Supply Exceeded — {raw}");
    }
    if lower.contains("insufficient funds") || lower.contains("insufficient balance") {
        return "Insufficient ETH balance for mint price + gas".to_string();
    }
    if lower.contains("maxsupply")
        || lower.contains("sold out")
        || lower.contains("exceeds max supply")
        || lower.contains("exceeds total supply")
    {
        return "Sold Out — collection max supply reached".to_string();
    }
    if lower.contains("invalidproof")
        || lower.contains("merkle")
        || lower.contains("not whitelisted")
        || lower.contains("allowlist")
        || lower.contains("not eligible")
    {
        return "Wallet Not Whitelisted — invalid or missing allowlist proof".to_string();
    }
    if lower.contains("maxminted")
        || lower.contains("max per wallet")
        || lower.contains("wallet limit")
        || lower.contains("already minted")
        || lower.contains("exceedsmaxmintedperwallet")
    {
        return "Wallet Mint Limit Reached — already minted maximum allowed".to_string();
    }
    if lower.contains("notactive")
        || lower.contains("not active")
        || lower.contains("paused")
        || lower.contains("sale not")
        || lower.contains("not started")
        || lower.contains("stage")
    {
        return "Mint Stage Inactive — sale is paused, not started yet, or ended".to_string();
    }
    if lower.contains("incorrectpayment")
        || lower.contains("incorrect value")
        || lower.contains("wrong price")
        || lower.contains("insufficient payment")
    {
        return "Incorrect Mint Payment — msg.value does not match contract mint price".to_string();
    }
    if lower.contains("signature") || lower.contains("signer") {
        return "Invalid Server Signature — requires fresh signed mint payload".to_string();
    }
    if lower.contains("nonce too low") {
        return "Nonce Too Low — transaction already mined or superseded".to_string();
    }
    raw.to_string()
}

fn parse_address(raw: &str) -> anyhow::Result<Address> {
    Address::from_str(raw.trim()).map_err(|e| anyhow::anyhow!("invalid address '{raw}': {e}"))
}

fn decode_hex_bytes(raw: &str) -> anyhow::Result<Vec<u8>> {
    let clean = raw.trim().trim_start_matches("0x");
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    hex::decode(clean).map_err(|e| anyhow::anyhow!("invalid hex calldata: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revm_executes_valid_contract_bytecode_and_returns_value() {
        // PUSH1 0x2a, PUSH1 0x00, MSTORE, PUSH1 0x20, PUSH1 0x00, RETURN
        let bytecode = [0x60, 0x2a, 0x60, 0x00, 0x52, 0x60, 0x20, 0x60, 0x00, 0xf3];
        let req = SimulationRequest {
            chain_id: 1,
            from: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into(),
            to: "0x1111111111111111111111111111111111111111".into(),
            value_wei: 0,
            calldata_hex: "0x".into(),
            gas_limit: Some(100_000),
            gas_buffer_pct: 20,
        };

        let out =
            Simulator::simulate_local_revm(&req, &bytecode, 1_000_000_000_000_000_000).unwrap();
        assert!(out.success);
        assert!(out.gas_used > 21_000);
        assert!(out.return_data_hex.ends_with("2a"));
        assert!(!out.tx_origin_restricted);
    }

    #[test]
    fn revm_catches_revert_and_detects_origin_opcode() {
        // ORIGIN, CALLER, EQ, PUSH1 0x00, PUSH1 0x00, REVERT
        let bytecode = [0x32, 0x33, 0x14, 0x60, 0x00, 0x60, 0x00, 0xfd];
        let req = SimulationRequest {
            chain_id: 1,
            from: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into(),
            to: "0x1111111111111111111111111111111111111111".into(),
            value_wei: 0,
            calldata_hex: "0x".into(),
            gas_limit: Some(100_000),
            gas_buffer_pct: 20,
        };

        let out =
            Simulator::simulate_local_revm(&req, &bytecode, 1_000_000_000_000_000_000).unwrap();
        assert!(!out.success);
        assert!(out.tx_origin_restricted);
        assert!(out.revert_reason.unwrap().contains("reverted"));
    }

    #[test]
    fn decode_revert_bytes_decodes_error_string_and_panic() {
        let mut err_payload = vec![0x08, 0xc3, 0x79, 0xa0];
        let mut offset = [0u8; 32];
        offset[31] = 32;
        err_payload.extend_from_slice(&offset);
        let msg = b"Sale not active";
        let mut len = [0u8; 32];
        len[31] = msg.len() as u8;
        err_payload.extend_from_slice(&len);
        err_payload.extend_from_slice(msg);

        assert_eq!(decode_revert_bytes(&err_payload), "Error(Sale not active)");

        let mut panic_payload = vec![0x4e, 0x48, 0x7b, 0x71];
        let mut code = [0u8; 32];
        code[31] = 0x11;
        panic_payload.extend_from_slice(&code);
        assert!(decode_revert_bytes(&panic_payload).contains("arithmetic underflow/overflow"));
    }

    #[test]
    fn decode_revert_bytes_handles_overflowing_length_without_panic() {
        let mut crafted = vec![0x08, 0xc3, 0x79, 0xa0];
        crafted.extend_from_slice(&[0u8; 32]); // offset
        crafted.extend_from_slice(&[0xff; 32]); // huge string length (upper bytes non-zero & u64::MAX)
        let res = decode_revert_bytes(&crafted);
        assert!(res.starts_with("CustomError("));

        let mut crafted_u64_max = vec![0x08, 0xc3, 0x79, 0xa0];
        crafted_u64_max.extend_from_slice(&[0u8; 32]);
        crafted_u64_max.extend_from_slice(&[0u8; 24]);
        crafted_u64_max.extend_from_slice(&u64::MAX.to_be_bytes());
        let res2 = decode_revert_bytes(&crafted_u64_max);
        assert!(res2.starts_with("CustomError("));
    }

    #[test]
    fn apply_gas_buffer_clamps_to_u64_max() {
        assert_eq!(apply_gas_buffer(u64::MAX, 50), u64::MAX);
        assert_eq!(apply_gas_buffer(100_000, 20), 120_000);
    }

    #[test]
    fn extracts_and_decodes_seadrop_custom_error_from_rpc_data() {
        let rpc_err = "JSON-RPC error 3: execution reverted (data: 0xe12d231400000000000000000000000000000000000000000000000000000000000000040000000000000000000000000000000000000000000000000000000000000003)";
        let extracted = extract_revert_from_rpc_error(rpc_err).expect("should extract data");
        assert_eq!(
            extracted,
            "MintQuantityExceedsMaxSupply(requested=4, max=3)"
        );
        assert!(humanize_revert_reason(&extracted).contains("Sold Out"));
    }

    #[test]
    fn sequential_revm_persists_state_and_catches_second_tx_revert() {
        // Minimal EVM contract:
        // SLOAD(0) -> if non-zero: REVERT(0, 0)
        // else: SSTORE(0, 1); STOP
        // Bytecode: 60 00 54 15 60 0a 57 60 00 60 00 fd 5b 60 01 60 00 55 00
        let code = hex::decode("60005415600c5760006000fd5b600160005500").unwrap();
        let contract = "0x9999999999999999999999999999999999999999";
        let req1 = SimulationRequest {
            chain_id: 1,
            from: "0x1111111111111111111111111111111111111111".to_string(),
            to: contract.to_string(),
            value_wei: 0,
            calldata_hex: "0x".to_string(),
            gas_limit: Some(100_000),
            gas_buffer_pct: 20,
        };
        let req2 = SimulationRequest {
            from: "0x2222222222222222222222222222222222222222".to_string(),
            ..req1.clone()
        };

        let out = simulate_sequential_local_revm(&[req1, req2], contract, &code, &[], 0).unwrap();
        assert_eq!(out.len(), 2);
        assert!(out[0].success, "first tx should succeed");
        assert!(
            !out[1].success,
            "second tx must revert after slot 0 flips to 1"
        );
        assert_eq!(out[0].engine_used, "revm_sequential");
    }
}
