use rpc::ChainReadProvider;
use serde::{Deserialize, Serialize};

use crate::{ResolvedAbi, function_selector};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "UPPERCASE")]
pub enum SecuritySeverity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecurityFinding {
    pub severity: SecuritySeverity,
    pub code: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractSecurityReport {
    pub contract: String,
    /// 0 = cleanest, 100 = extreme honeypot/drainer risk
    pub risk_score: u8,
    /// `SAFE`, `CAUTION`, `HIGH_RISK`, or `CRITICAL`
    pub verdict: String,
    pub verified_abi: bool,
    pub is_proxy: bool,
    pub has_bytecode: bool,
    pub is_paused: Option<bool>,
    pub has_origin_check: bool,
    pub has_blacklist_fn: bool,
    pub has_transfer_lock_fn: bool,
    pub has_selfdestruct_opcode: bool,
    pub has_operator_filter: bool,
    pub findings: Vec<SecurityFinding>,
}

/// Scans EVM bytecode opcodes safely (skipping PUSH1..PUSH32 immediate bytes).
#[derive(Debug, Default, Clone, Copy)]
pub struct BytecodeOpcodeScan {
    pub has_origin: bool,
    pub has_selfdestruct: bool,
    pub has_delegatecall: bool,
    pub bytecode_len: usize,
}

/// Strips trailing Solidity/Vyper CBOR metadata trailer (2-byte big-endian length suffix
/// preceded by a CBOR map containing known compiler/IPFS/Swarm markers) so metadata hash bytes
/// are not misidentified as executable opcodes (e.g. 0xff SELFDESTRUCT).
fn strip_cbor_metadata(bytes: &[u8]) -> &[u8] {
    if bytes.len() < 4 {
        return bytes;
    }
    let meta_len = u16::from_be_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]]) as usize;
    if meta_len < 2 || meta_len + 2 > bytes.len() {
        return bytes;
    }
    let meta_start = bytes.len() - 2 - meta_len;
    let meta = &bytes[meta_start..bytes.len() - 2];
    let is_cbor_map = (0xa1..=0xbf).contains(&meta[0]);
    let has_known_marker = meta
        .windows(4)
        .any(|w| w == b"ipfs" || w == b"solc" || w == b"bzzr");
    if is_cbor_map && has_known_marker {
        &bytes[..meta_start]
    } else {
        bytes
    }
}

pub fn scan_bytecode_opcodes(bytecode_hex: &str) -> BytecodeOpcodeScan {
    let clean = bytecode_hex
        .trim()
        .strip_prefix("0x")
        .unwrap_or(bytecode_hex);
    let Ok(bytes) = hex::decode(clean) else {
        return BytecodeOpcodeScan::default();
    };
    let mut scan = BytecodeOpcodeScan {
        bytecode_len: bytes.len(),
        ..Default::default()
    };
    let code = strip_cbor_metadata(&bytes);
    let mut i = 0usize;
    while i < code.len() {
        let op = code[i];
        if (0x60..=0x7f).contains(&op) {
            let push_len = (op - 0x5f) as usize;
            i += 1 + push_len;
            continue;
        }
        match op {
            0x32 => scan.has_origin = true,
            0xf4 => scan.has_delegatecall = true,
            0xff => scan.has_selfdestruct = true,
            _ => {}
        }
        i += 1;
    }
    scan
}

/// Runs a comprehensive static + on-chain security & honeypot audit on an NFT contract.
pub async fn audit_contract<C>(
    contract: &str,
    abi: Option<&ResolvedAbi>,
    chain: &C,
) -> ContractSecurityReport
where
    C: ChainReadProvider + ?Sized,
{
    let mut findings = Vec::new();
    let mut risk: u32 = 0;

    let (bytecode_hex, rpc_code_error) = match chain.code(contract).await {
        Ok(hex) => (hex, None),
        Err(err) => (String::new(), Some(err.to_string())),
    };
    let opcode_scan = scan_bytecode_opcodes(&bytecode_hex);
    let has_bytecode = opcode_scan.bytecode_len > 0;

    if let Some(err_msg) = rpc_code_error {
        risk += 15;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Low,
            code: "RPC_CODE_ERROR".to_string(),
            title: "Contract Bytecode Lookup Failed".to_string(),
            detail: format!(
                "Transient RPC error while fetching eth_getCode ({err_msg}); bytecode safety checks were skipped."
            ),
        });
    } else if !has_bytecode {
        risk += 60;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Critical,
            code: "NO_BYTECODE".to_string(),
            title: "No Contract Bytecode Deployed".to_string(),
            detail: "Address is an EOA or empty address; sending ETH here will NOT mint an NFT."
                .to_string(),
        });
    }

    let verified_abi = abi.is_some_and(|a| !a.source.to_ascii_lowercase().contains("bytecode"));
    let is_proxy = abi.is_some_and(|a| a.is_proxy);

    if !verified_abi && has_bytecode {
        risk += 20;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Medium,
            code: "UNVERIFIED_SOURCE".to_string(),
            title: "Unverified Contract Source".to_string(),
            detail: "Contract source is not verified on Sourcify/Etherscan/Blockscout; inspect carefully before sending ETH."
                .to_string(),
        });
    }

    if is_proxy {
        risk += 10;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Low,
            code: "UPGRADEABLE_PROXY".to_string(),
            title: "Upgradeable / Minimal Proxy Detected".to_string(),
            detail: "Contract delegates execution to an implementation address; verify proxy admin privileges."
                .to_string(),
        });
    }

    if opcode_scan.has_selfdestruct {
        risk += 40;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Critical,
            code: "SELFDESTRUCT_OPCODE".to_string(),
            title: "SELFDESTRUCT Opcode Present".to_string(),
            detail: "Bytecode contains SELFDESTRUCT (0xff); owner could destroy contract logic or drain balance."
                .to_string(),
        });
    }

    if opcode_scan.has_origin {
        risk += 5;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Info,
            code: "TX_ORIGIN_GUARD".to_string(),
            title: "EOA-Only Guard (tx.origin)".to_string(),
            detail: "Contract uses ORIGIN (0x32). Smart-contract BatchMinter calls may revert; use direct multi-wallet EOA minting."
                .to_string(),
        });
    }

    let mut has_blacklist_fn = false;
    let mut has_transfer_lock_fn = false;
    let mut has_operator_filter = false;
    let mut has_suspicious_approval = false;

    if let Some(resolved) = abi {
        for f in &resolved.functions {
            let name = f.name.to_ascii_lowercase();
            if name.contains("blacklist")
                || name.contains("blocklist")
                || name.contains("blockaddress")
                || name.contains("freeze")
            {
                has_blacklist_fn = true;
            }
            if name.contains("transferenabled")
                || name.contains("transferspaused")
                || name.contains("locktransfer")
                || name.contains("soulbound")
                || name.contains("cantransfer")
                || name.contains("toggletransfer")
                || name == "setlocked"
            {
                has_transfer_lock_fn = true;
            }
            if name.contains("operatorfilter") || name.contains("transfervalidator") {
                has_operator_filter = true;
            }
            if name == "securityupdate"
                || name == "claimreward" && f.payable
                || name == "multicalldrain"
            {
                has_suspicious_approval = true;
            }
        }
    }

    if has_blacklist_fn {
        risk += 25;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::High,
            code: "BLACKLIST_CAPABILITY".to_string(),
            title: "Address Blacklist / Freeze Function Detected".to_string(),
            detail: "Contract ABI exposes blacklist/freeze functions that could block your wallet from transferring or selling minted NFTs."
                .to_string(),
        });
    }

    if has_transfer_lock_fn {
        risk += 30;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::High,
            code: "TRANSFER_LOCK_HONEYPOT".to_string(),
            title: "Transfer Lock / Soulbound Trap Indicator".to_string(),
            detail: "Contract exposes transfer-locking controls (possible honeypot or non-transferable soulbound token)."
                .to_string(),
        });
    }

    if has_suspicious_approval {
        risk += 45;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Critical,
            code: "DRAINER_PATTERN".to_string(),
            title: "Known Drainer / Phishing Function Pattern".to_string(),
            detail: "ABI contains high-risk drainer signature (`securityUpdate` / `claimReward` payable trap). DO NOT MINT."
                .to_string(),
        });
    }

    if has_operator_filter {
        risk += 5;
        findings.push(SecurityFinding {
            severity: SecuritySeverity::Info,
            code: "OPERATOR_FILTER".to_string(),
            title: "Marketplace Operator Filter / ERC721C Active".to_string(),
            detail: "Contract enforces marketplace royalty/operator filtering; verify target marketplace (OpenSea/Blur) is permitted."
                .to_string(),
        });
    }

    // Live on-chain `paused()` probe
    let mut is_paused = None;
    if has_bytecode {
        let paused_sel = function_selector("paused", &[]);
        if let Ok(resp) = chain.eth_call(contract, &paused_sel).await
            && let Some(val) = decode_bool_word(&resp)
        {
            is_paused = Some(val);
            if val {
                risk += 10;
                findings.push(SecurityFinding {
                    severity: SecuritySeverity::Low,
                    code: "CONTRACT_PAUSED".to_string(),
                    title: "Contract Currently Paused".to_string(),
                    detail: "`paused()` returned true on chain. Use Artemis Backrun or State-Flip Sniper to wait for `unpause()`."
                        .to_string(),
                });
            }
        }
    }

    let risk_score = risk.min(100) as u8;
    let verdict = match risk_score {
        0..=15 => "SAFE",
        16..=40 => "CAUTION",
        41..=69 => "HIGH_RISK",
        _ => "CRITICAL",
    }
    .to_string();

    ContractSecurityReport {
        contract: contract.to_string(),
        risk_score,
        verdict,
        verified_abi,
        is_proxy,
        has_bytecode,
        is_paused,
        has_origin_check: opcode_scan.has_origin,
        has_blacklist_fn,
        has_transfer_lock_fn,
        has_selfdestruct_opcode: opcode_scan.has_selfdestruct,
        has_operator_filter,
        findings,
    }
}

fn decode_bool_word(hex_data: &str) -> Option<bool> {
    let body = hex_data.trim().strip_prefix("0x").unwrap_or(hex_data);
    if body.len() < 64 || !body[..64].chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let last_byte = u8::from_str_radix(&body[62..64], 16).ok()?;
    let prefix_zero = body[..62].chars().all(|c| c == '0');
    prefix_zero.then_some(last_byte != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FunctionDescriptor;
    use rpc::MockChainReadProvider;

    #[test]
    fn bytecode_scanner_ignores_push_data_and_catches_real_opcodes() {
        // PUSH1 0xff (data, NOT selfdestruct) + ORIGIN (0x32) + STOP (0x00)
        let safe_push = scan_bytecode_opcodes("0x60ff3200");
        assert!(safe_push.has_origin);
        assert!(!safe_push.has_selfdestruct);

        // Actual SELFDESTRUCT (0xff)
        let danger = scan_bytecode_opcodes("0x6000ff");
        assert!(danger.has_selfdestruct);
    }

    #[tokio::test]
    async fn audit_flags_honeypot_transfer_lock_and_selfdestruct() {
        let contract = "0x9999999999999999999999999999999999999999";
        let mock = MockChainReadProvider::default();
        mock.expect_code(contract, "0x6000ff"); // has SELFDESTRUCT
        mock.expect_call(
            contract,
            function_selector("paused", &[]),
            format!("0x{:064x}", 1u64),
        );

        let abi = ResolvedAbi {
            source: "etherscan".to_string(),
            functions: vec![
                FunctionDescriptor {
                    name: "setTransfersPaused".to_string(),
                    selector: "0x12345678".to_string(),
                    inputs: vec!["bool".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
                FunctionDescriptor {
                    name: "addToBlacklist".to_string(),
                    selector: "0x87654321".to_string(),
                    inputs: vec!["address".to_string()],
                    payable: false,
                    visibility: "external".to_string(),
                },
            ],
            is_proxy: false,
            implementation: None,
        };

        let report = audit_contract(contract, Some(&abi), &mock).await;
        assert_eq!(report.verdict, "CRITICAL");
        assert!(report.risk_score >= 70);
        assert!(report.has_selfdestruct_opcode);
        assert!(report.has_blacklist_fn);
        assert!(report.has_transfer_lock_fn);
        assert_eq!(report.is_paused, Some(true));
    }

    #[test]
    fn bytecode_scanner_strips_trailing_cbor_metadata_with_ff_bytes() {
        // Runtime code: PUSH1 0x00 STOP (0x600000)
        // Followed by Solidity CBOR metadata map (0xa2) containing "ipfs" and 0xff hash bytes,
        // plus 2-byte big-endian length trailer.
        let mut raw = vec![0x60, 0x00, 0x00];
        let mut meta = vec![0xa2, 0x64];
        meta.extend_from_slice(b"ipfs");
        meta.extend_from_slice(&[0x58, 0x04, 0xff, 0xff, 0x32, 0xff]); // hash bytes with 0xff & 0x32
        meta.push(0x64);
        meta.extend_from_slice(b"solc");
        let meta_len = meta.len() as u16;
        raw.extend_from_slice(&meta);
        raw.extend_from_slice(&meta_len.to_be_bytes());

        let scan = scan_bytecode_opcodes(&format!("0x{}", hex::encode(&raw)));
        assert_eq!(scan.bytecode_len, raw.len());
        assert!(!scan.has_selfdestruct);
        assert!(!scan.has_origin);
    }

    #[tokio::test]
    async fn audit_marks_bytecode_heuristic_unverified_and_distinguishes_rpc_errors() {
        let contract = "0x8888888888888888888888888888888888888888";
        let mock = MockChainReadProvider::default();
        mock.expect_code(contract, "0x600000");

        let abi = ResolvedAbi {
            source: "BytecodeHeuristic".to_string(),
            functions: vec![],
            is_proxy: false,
            implementation: None,
        };
        let report = audit_contract(contract, Some(&abi), &mock).await;
        assert!(!report.verified_abi);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == "UNVERIFIED_SOURCE")
        );

        // Transient RPC error on `code()` must emit RPC_CODE_ERROR rather than CRITICAL NO_BYTECODE
        struct FailingCodeChain;
        #[async_trait::async_trait]
        impl ChainReadProvider for FailingCodeChain {
            async fn eth_call(&self, _to: &str, _data: &str) -> anyhow::Result<String> {
                Err(anyhow::anyhow!("rpc timeout"))
            }
            async fn code(&self, _address: &str) -> anyhow::Result<String> {
                Err(anyhow::anyhow!("rpc timeout"))
            }
        }
        let err_report = audit_contract(
            "0x7777777777777777777777777777777777777777",
            Some(&abi),
            &FailingCodeChain,
        )
        .await;
        assert!(
            err_report
                .findings
                .iter()
                .any(|f| f.code == "RPC_CODE_ERROR")
        );
        assert!(!err_report.findings.iter().any(|f| f.code == "NO_BYTECODE"));
    }
}
