use std::time::Duration;

use anyhow::anyhow;
use engine::bridge::BridgeQuoteRequest;
use engine::btc_ordinals::{BtcNetwork, DEFAULT_POSTAGE_SATS, InscriptionPayload};
use engine::seaport::{ListingBuildRequest, OPENSEA_DEFAULT_FEE_BPS};
use engine::solana_mint::{DEFAULT_SOLANA_MAINNET_RPC, SolanaMintRequest};
use engine::{
    BackrunRequest, MasterMintEngine, MintExecutionRequest, NftSweepRequest,
    OPENSEA_CONDUIT_ADDRESS,
};
use mastermint_core::{CallArg, ChainRegistry, GasStrategy, MevMode, MintConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

/// Run the Model Context Protocol (`stdio` JSON-RPC 2.0) server so AI agents
/// (Claude, Codex, Cursor, Antigravity, etc.) can control MasterMint with guarded execution.
pub async fn run_mcp_stdio(engine: MasterMintEngine) -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_mcp_line(&engine, trimmed).await {
            let mut out = serde_json::to_string(&resp)?;
            out.push('\n');
            stdout.write_all(out.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

pub async fn handle_mcp_line(engine: &MasterMintEngine, raw: &str) -> Option<Value> {
    let req: JsonRpcRequest = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {err}") }
            }));
        }
    };

    // Notifications (no id) do not receive responses in JSON-RPC 2.0
    let id = req.id?;

    let response = match req.method.as_str() {
        "initialize" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "mastermint-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            error: None,
        },
        "ping" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({})),
            error: None,
        },
        "tools/list" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({ "tools": mcp_tool_definitions() })),
            error: None,
        },
        "tools/call" => {
            let name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match dispatch_tool(engine, name, args).await {
                Ok(val) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                        }],
                        "isError": false
                    })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "content": [{
                            "type": "text",
                            "text": format!("Error: {err}")
                        }],
                        "isError": true
                    })),
                    error: None,
                },
            }
        }
        other => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(json!({
                "code": -32601,
                "message": format!("Method not found: {other}")
            })),
        },
    };

    serde_json::to_value(response).ok()
}

pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "detect_nft",
            "description": "Detect NFT contract, ABI, mint functions, and price from an OpenSea/Zora/Manifold/Thirdweb URL or contract address.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "URL or 0x contract address" },
                    "chain": { "type": "string", "description": "Chain slug or ID (default: ethereum)" }
                },
                "required": ["input"]
            }
        }),
        json!({
            "name": "read_contract",
            "description": "Execute a read-only eth_call on an EVM contract.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string" },
                    "address": { "type": "string" },
                    "function_signature": { "type": "string", "description": "e.g. totalSupply() or paused()" },
                    "args": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["address", "function_signature"]
            }
        }),
        json!({
            "name": "list_wallets",
            "description": "List all wallets registered in MasterMint (addresses, labels, groups — never private keys).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "check_balances",
            "description": "Check native ETH/POL/MON balances of all wallets on a chain.",
            "inputSchema": {
                "type": "object",
                "properties": { "chain": { "type": "string" } }
            }
        }),
        json!({
            "name": "get_gas_quote",
            "description": "Fetch live EIP-1559 gas quote (safe, standard, fast, aggressive) for a chain.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string" },
                    "mode": { "type": "string", "enum": ["safe", "standard", "fast", "aggressive"] }
                }
            }
        }),
        json!({
            "name": "list_targets",
            "description": "List all configured NFT mint targets and their status.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "create_target",
            "description": "Create a new NFT mint target in Draft status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "label": { "type": "string" },
                    "chain": { "type": "string" },
                    "contract_address": { "type": "string" },
                    "function_signature": { "type": "string" },
                    "value_wei": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "object" } },
                    "wallet_group": { "type": "string" }
                },
                "required": ["label", "contract_address", "function_signature"]
            }
        }),
        json!({
            "name": "arm_target",
            "description": "Arm a Draft mint target for execution or sniping.",
            "inputSchema": {
                "type": "object",
                "properties": { "target_id": { "type": "string" } },
                "required": ["target_id"]
            }
        }),
        json!({
            "name": "simulate_mint",
            "description": "Run pre-flight eth_call + gas estimation simulation for a mint target without broadcasting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "wallet": { "type": "string" }
                },
                "required": ["target_id"]
            }
        }),
        json!({
            "name": "execute_mint",
            "description": "Execute a mint target. Defaults to dry_run=true. Live broadcast requires dry_run=false AND user-enabled allow_live_execution within ETH/gas spend caps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "wallet_group": { "type": "string" },
                    "mev_mode": { "type": "string", "enum": ["public", "flashbots_protect", "mev_share", "private_bundle"] },
                    "max_gas_gwei": { "type": "integer" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["target_id"]
            }
        }),
        json!({
            "name": "start_snipe",
            "description": "Wait for a target's configured trigger (block, timestamp, state-flip, mempool, or event log) and execute mint. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "wallet_group": { "type": "string" },
                    "max_wait_secs": { "type": "integer", "default": 300 },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["target_id"]
            }
        }),
        json!({
            "name": "tx_status",
            "description": "Check on-chain receipt status and parsed minted NFT Token IDs for a transaction hash.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string" },
                    "tx_hash": { "type": "string" }
                },
                "required": ["tx_hash"]
            }
        }),
        json!({
            "name": "backrun_mempool",
            "description": "Artemis-style mempool auto-backrun sniper watching for flipSaleState()/unpause()/updatePublicDrop() pending txs, then dispatching our mint in the same block.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "wallet_group": { "type": "string" },
                    "deployer_filter": { "type": "string" },
                    "custom_selectors": { "type": "array", "items": { "type": "string" } },
                    "prefer_private_bundle": { "type": "boolean", "default": true },
                    "only_eligible": { "type": "boolean", "default": false },
                    "max_wait_secs": { "type": "integer", "default": 300 },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["target_id"]
            }
        }),
        json!({
            "name": "solana_inspect_candy_machine",
            "description": "Inspect an on-chain Solana Metaplex Candy Machine v3 or MPL Core Candy Machine account (supply, minted count, guard, collection).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candy_machine": { "type": "string" },
                    "rpc_url": { "type": "string" }
                },
                "required": ["candy_machine"]
            }
        }),
        json!({
            "name": "solana_mint_candy_machine",
            "description": "Mint from a Solana Candy Machine with ComputeBudget priority fee and optional Jito Block Engine Bundle tip. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candy_machine": { "type": "string" },
                    "secret_key": { "type": "string", "description": "Base58 secret key or JSON byte array" },
                    "rpc_url": { "type": "string" },
                    "jito_tip_lamports": { "type": "integer", "default": 0 },
                    "compute_unit_price": { "type": "integer", "default": 50000 },
                    "group_label": { "type": "string" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["candy_machine", "secret_key"]
            }
        }),
        json!({
            "name": "btc_recommended_fees",
            "description": "Fetch live Bitcoin recommended sat/vB fee rates from Mempool.space.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "network": { "type": "string", "enum": ["mainnet", "testnet", "signet"], "default": "mainnet" }
                }
            }
        }),
        json!({
            "name": "btc_inscribe_or_mint_rune",
            "description": "Build, sign, and optionally broadcast a Bitcoin Taproot Ordinals/BRC-20 Commit+Reveal inscription or Runes Runestone mint. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "secret_key": { "type": "string", "description": "WIF or 64-char hex key" },
                    "mode": { "type": "string", "enum": ["brc20", "text", "rune"] },
                    "tick": { "type": "string" },
                    "amt": { "type": "string" },
                    "text": { "type": "string" },
                    "rune_id": { "type": "string", "description": "BLOCK:TX format for rune mode" },
                    "fee_rate_sat_vb": { "type": "integer" },
                    "network": { "type": "string", "enum": ["mainnet", "testnet", "signet"], "default": "mainnet" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["secret_key", "mode"]
            }
        }),
        json!({
            "name": "audit_contract",
            "description": "Run Contract Security & Honeypot Guard audit (checks unverified source, blacklist, transfer locks, SELFDESTRUCT, tx.origin, paused status).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "chain": { "type": "string", "default": "ethereum" }
                },
                "required": ["contract"]
            }
        }),
        json!({
            "name": "sweep_nfts",
            "description": "Post-Mint Auto-Consolidate: sweep ERC-721 or ERC-1155 NFTs from burner vault wallets into a single main vault address. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "destination": { "type": "string" },
                    "chain": { "type": "string", "default": "ethereum" },
                    "standard": { "type": "string", "enum": ["erc721", "erc1155"], "default": "erc721" },
                    "wallet_group": { "type": "string" },
                    "token_ids": { "type": "array", "items": { "type": "integer" } },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["contract", "destination"]
            }
        }),
        json!({
            "name": "market_stats",
            "description": "Fetch live NFT collection Floor Price, Best WETH Offer, Flip Spread, and Volume from OpenSea/Reservoir.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Collection slug or 0x contract address" },
                    "chain": { "type": "string", "default": "ethereum" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "create_seaport_listing",
            "description": "Sign (and optionally submit) a Seaport 1.6 EIP-712 NFT listing order with net profit & ROI calculation. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "token_id": { "type": "string" },
                    "wallet": { "type": "string" },
                    "price_eth": { "type": "number" },
                    "chain": { "type": "string", "default": "ethereum" },
                    "is_erc1155": { "type": "boolean", "default": false },
                    "duration_hours": { "type": "integer", "default": 24 },
                    "royalty_bps": { "type": "integer", "default": 0 },
                    "mint_cost_eth": { "type": "number" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["contract", "token_id", "wallet", "price_eth"]
            }
        }),
        json!({
            "name": "check_reveal_status",
            "description": "Check on-chain tokenURI and metadata JSON to detect whether an NFT collection has revealed its traits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "sample_token_id": { "type": "integer", "default": 1 },
                    "chain": { "type": "string", "default": "ethereum" }
                },
                "required": ["contract"]
            }
        }),
        json!({
            "name": "rank_collection_rarity",
            "description": "Fetch NFT metadata concurrently for a token ID range and rank tokens by OpenRarity Information Content and Statistical Rarity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "start_id": { "type": "integer", "default": 1 },
                    "end_id": { "type": "integer", "default": 50 },
                    "chain": { "type": "string", "default": "ethereum" }
                },
                "required": ["contract"]
            }
        }),
        json!({
            "name": "scan_nft_approvals",
            "description": "Scan ERC-721/1155 isApprovedForAll permissions across Vault wallets for OpenSea Conduit, Seaport 1.6, Blur, or a custom operator.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "chain": { "type": "string", "default": "ethereum" },
                    "wallet_group": { "type": "string" },
                    "custom_operator": { "type": "string" }
                },
                "required": ["contract"]
            }
        }),
        json!({
            "name": "set_nft_approval",
            "description": "Approve (setApprovalForAll true) or Revoke (false) an operator (e.g. OpenSea Conduit) across Vault wallets. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "contract": { "type": "string" },
                    "operator": { "type": "string", "default": OPENSEA_CONDUIT_ADDRESS },
                    "approved": { "type": "boolean" },
                    "chain": { "type": "string", "default": "ethereum" },
                    "wallet_group": { "type": "string" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["contract", "approved"]
            }
        }),
        json!({
            "name": "scan_trending_mints",
            "description": "Trending & Stealth Mint Radar: scan latest on-chain blocks for ERC-721/1155 mint velocity and unique minters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "default": "ethereum" },
                    "lookback_blocks": { "type": "integer", "default": 5 },
                    "top_limit": { "type": "integer", "default": 10 }
                }
            }
        }),
        json!({
            "name": "bridge_quote",
            "description": "Get an instant Relay Protocol cross-chain native ETH bridge / gas-refuel quote.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "origin_chain": { "type": "string" },
                    "destination_chain": { "type": "string" },
                    "wallet": { "type": "string" },
                    "recipient": { "type": "string" },
                    "amount_eth": { "type": "number" }
                },
                "required": ["origin_chain", "destination_chain", "wallet", "amount_eth"]
            }
        }),
        json!({
            "name": "bridge_execute",
            "description": "Simulate or broadcast a Relay Protocol cross-chain ETH bridge transaction from a Vault wallet. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "origin_chain": { "type": "string" },
                    "destination_chain": { "type": "string" },
                    "wallet": { "type": "string" },
                    "recipient": { "type": "string" },
                    "amount_eth": { "type": "number" },
                    "dry_run": { "type": "boolean", "default": true }
                },
                "required": ["origin_chain", "destination_chain", "wallet", "amount_eth"]
            }
        }),
        json!({
            "name": "portfolio_pnl",
            "description": "Compute Portfolio & PnL Ledger summary (win rate, NFTs minted, mint spend, gas spend, per-chain breakdown).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "emergency_kill_switch",
            "description": "Immediately disarm all armed targets and disable allow_live_execution.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
    ]
}

async fn resolve_chain_str(engine: &MasterMintEngine, s: &str) -> anyhow::Result<u64> {
    let trimmed = s.trim();
    if let Ok(chains) = engine.list_chains().await
        && let Some(cfg) = chains.iter().find(|c| {
            c.slug.eq_ignore_ascii_case(trimmed)
                || c.name.eq_ignore_ascii_case(trimmed)
                || c.chain_id.to_string() == trimmed
        })
    {
        return Ok(cfg.chain_id);
    }
    if let Some(cfg) = ChainRegistry::resolve(trimmed) {
        return Ok(cfg.chain_id);
    }
    trimmed
        .parse::<u64>()
        .map_err(|_| anyhow!("unknown chain '{s}' — pass a known slug or numeric chain_id"))
}

async fn resolve_chain_arg(engine: &MasterMintEngine, v: &Value) -> anyhow::Result<u64> {
    let Some(raw) = v.get("chain") else {
        return Ok(1);
    };
    if let Some(id) = raw.as_u64() {
        return Ok(id);
    }
    let s = raw
        .as_str()
        .ok_or_else(|| anyhow!("invalid 'chain': expected chain slug or numeric chain_id"))?
        .trim();
    if s.is_empty() {
        return Ok(1);
    }
    resolve_chain_str(engine, s).await
}

fn eth_to_wei_strict(val: f64, field: &str) -> anyhow::Result<u128> {
    if !val.is_finite() || val <= 0.0 {
        return Err(anyhow!(
            "invalid '{field}': must be a finite number > 0 (got {val})"
        ));
    }
    let wei = val * 1e18;
    if !wei.is_finite() || wei > u128::MAX as f64 {
        return Err(anyhow!("invalid '{field}': value overflows u128 wei"));
    }
    Ok(wei as u128)
}

fn eth_to_wei_non_negative(val: f64, field: &str) -> anyhow::Result<u128> {
    if !val.is_finite() || val < 0.0 {
        return Err(anyhow!(
            "invalid '{field}': must be a finite non-negative number (got {val})"
        ));
    }
    let wei = val * 1e18;
    if !wei.is_finite() || wei > u128::MAX as f64 {
        return Err(anyhow!("invalid '{field}': value overflows u128 wei"));
    }
    Ok(wei as u128)
}

async fn dispatch_tool(
    engine: &MasterMintEngine,
    name: &str,
    args: Value,
) -> anyhow::Result<Value> {
    match name {
        "detect_nft" => {
            let input = args
                .get("input")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'input'"))?;
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let res = engine.detect(input, chain_id).await?;
            Ok(serde_json::to_value(res)?)
        }
        "read_contract" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let address = args
                .get("address")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'address'"))?;
            let sig = args
                .get("function_signature")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'function_signature'"))?;
            let call_args: Vec<CallArg> = args
                .get("args")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let raw = engine
                .read_contract(chain_id, address, sig, &call_args)
                .await?;
            Ok(json!({ "chain_id": chain_id, "address": address, "result_hex": raw }))
        }
        "list_wallets" => {
            let wallets = engine.list_wallets().await?;
            Ok(serde_json::to_value(wallets)?)
        }
        "check_balances" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let bals = engine.wallet_balances(chain_id).await?;
            Ok(serde_json::to_value(bals)?)
        }
        "get_gas_quote" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let strategy = match args
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("standard")
            {
                "safe" => GasStrategy::Safe,
                "fast" => GasStrategy::Fast,
                "aggressive" => GasStrategy::Aggressive,
                _ => GasStrategy::Standard,
            };
            let quote = engine.quote_gas(chain_id, &strategy).await?;
            Ok(serde_json::to_value(quote)?)
        }
        "list_targets" => {
            let targets = engine.list_targets().await?;
            Ok(serde_json::to_value(targets)?)
        }
        "create_target" => {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'label'"))?;
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract_address = args
                .get("contract_address")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract_address'"))?;
            let function_signature = args
                .get("function_signature")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'function_signature'"))?;
            let value_wei = args
                .get("value_wei")
                .and_then(|v| v.as_str())
                .unwrap_or("0");
            let mut cfg =
                MintConfig::minimal(chain_id, contract_address, function_signature, value_wei);
            if let Some(a) = args.get("args") {
                cfg.args = serde_json::from_value(a.clone())?;
            }
            if let Some(g) = args.get("wallet_group").and_then(|v| v.as_str()) {
                cfg.wallet_group = Some(g.to_string());
            }
            let target = engine.create_target(label, None, cfg).await?;
            Ok(serde_json::to_value(target)?)
        }
        "arm_target" => {
            let id_str = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'target_id'"))?;
            let id = Uuid::parse_str(id_str)?;
            let target = engine.arm_target(id).await?;
            Ok(serde_json::to_value(target)?)
        }
        "simulate_mint" => {
            let id_str = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'target_id'"))?;
            let id = Uuid::parse_str(id_str)?;
            let wallet = args.get("wallet").and_then(|v| v.as_str());
            let sim = engine.simulate_target(id, wallet).await?;
            Ok(serde_json::to_value(sim)?)
        }
        "execute_mint" => {
            let id_str = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'target_id'"))?;
            let target_id = Uuid::parse_str(id_str)?;
            let dry_run = args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let wallet_group = args
                .get("wallet_group")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let max_gas_gwei_override = args.get("max_gas_gwei").and_then(|v| v.as_u64());
            let mev_mode_override =
                args.get("mev_mode")
                    .and_then(|v| v.as_str())
                    .map(|m| match m {
                        "flashbots_protect" => MevMode::FlashbotsProtect,
                        "mev_share" => MevMode::MevShare,
                        "private_bundle" => MevMode::PrivateBundle,
                        _ => MevMode::Public,
                    });
            let report = engine
                .execute_mint(MintExecutionRequest {
                    target_id,
                    wallet_group,
                    wallet_addresses: vec![],
                    mev_mode_override,
                    max_gas_gwei_override,
                    dry_run,
                    skip_simulation: false,
                })
                .await?;
            Ok(serde_json::to_value(report)?)
        }
        "start_snipe" => {
            let id_str = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'target_id'"))?;
            let target_id = Uuid::parse_str(id_str)?;
            let dry_run = args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let wallet_group = args
                .get("wallet_group")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let max_wait_secs = args
                .get("max_wait_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(300);
            let report = engine
                .snipe_target(
                    MintExecutionRequest {
                        target_id,
                        wallet_group,
                        wallet_addresses: vec![],
                        mev_mode_override: None,
                        max_gas_gwei_override: None,
                        dry_run,
                        skip_simulation: false,
                    },
                    Duration::from_secs(max_wait_secs),
                )
                .await?;
            Ok(serde_json::to_value(report)?)
        }
        "tx_status" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let tx_hash = args
                .get("tx_hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'tx_hash'"))?;
            let report = engine.tx_status(chain_id, tx_hash).await?;
            Ok(serde_json::to_value(report)?)
        }
        "backrun_mempool" => {
            let id_str = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'target_id'"))?;
            let target_id = Uuid::parse_str(id_str)?;
            let custom_selectors = args
                .get("custom_selectors")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let report = engine
                .backrun_mempool(BackrunRequest {
                    target_id,
                    wallet_group: args
                        .get("wallet_group")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    deployer_filter: args
                        .get("deployer_filter")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    custom_selectors,
                    prefer_private_bundle: args
                        .get("prefer_private_bundle")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                    only_eligible: args
                        .get("only_eligible")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    allowlist_path: None,
                    max_wait_secs: args
                        .get("max_wait_secs")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(300),
                    poll_interval_ms: 400,
                    dry_run: args
                        .get("dry_run")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                })
                .await?;
            Ok(serde_json::to_value(report)?)
        }
        "solana_inspect_candy_machine" => {
            let cm = args
                .get("candy_machine")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'candy_machine'"))?;
            let rpc = args.get("rpc_url").and_then(|v| v.as_str());
            let info = engine.solana_inspect_candy_machine(rpc, cm).await?;
            Ok(serde_json::to_value(info)?)
        }
        "solana_mint_candy_machine" => {
            let cm = args
                .get("candy_machine")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'candy_machine'"))?;
            let secret = args
                .get("secret_key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'secret_key'"))?;
            let outcome = engine
                .solana_mint(
                    secret,
                    SolanaMintRequest {
                        rpc_url: args
                            .get("rpc_url")
                            .and_then(|v| v.as_str())
                            .unwrap_or(DEFAULT_SOLANA_MAINNET_RPC)
                            .to_string(),
                        jito_url: None,
                        candy_machine: cm.to_string(),
                        candy_guard: None,
                        collection_mint: None,
                        collection_update_authority: None,
                        group_label: args
                            .get("group_label")
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string),
                        compute_unit_limit: 400_000,
                        compute_unit_price_micro_lamports: args
                            .get("compute_unit_price")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(50_000),
                        jito_tip_lamports: args
                            .get("jito_tip_lamports")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0),
                        dry_run: args
                            .get("dry_run")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true),
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "btc_recommended_fees" => {
            let net = match args
                .get("network")
                .and_then(|v| v.as_str())
                .unwrap_or("mainnet")
            {
                "testnet" => BtcNetwork::Testnet,
                "signet" => BtcNetwork::Signet,
                _ => BtcNetwork::Mainnet,
            };
            let fees = engine.btc_recommended_fees(net, None).await?;
            Ok(serde_json::to_value(fees)?)
        }
        "btc_inscribe_or_mint_rune" => {
            let secret = args
                .get("secret_key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'secret_key'"))?;
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'mode'"))?;
            let net = match args
                .get("network")
                .and_then(|v| v.as_str())
                .unwrap_or("mainnet")
            {
                "testnet" => BtcNetwork::Testnet,
                "signet" => BtcNetwork::Signet,
                _ => BtcNetwork::Mainnet,
            };
            let fee_rate = args.get("fee_rate_sat_vb").and_then(|v| v.as_u64());
            let dry_run = args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if mode == "rune" {
                let rune_id = args
                    .get("rune_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow!("missing 'rune_id' for rune mode"))?;
                let (b, t) = rune_id
                    .split_once(':')
                    .ok_or_else(|| anyhow!("rune_id must be BLOCK:TX"))?;
                let out = engine
                    .btc_mint_rune(
                        secret,
                        net,
                        None,
                        None,
                        b.trim().parse()?,
                        t.trim().parse()?,
                        fee_rate,
                        DEFAULT_POSTAGE_SATS,
                        dry_run,
                    )
                    .await?;
                Ok(serde_json::to_value(out)?)
            } else {
                let payload = if mode == "brc20" {
                    InscriptionPayload::Brc20Mint {
                        tick: args
                            .get("tick")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| anyhow!("missing 'tick'"))?
                            .to_string(),
                        amt: args
                            .get("amt")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| anyhow!("missing 'amt'"))?
                            .to_string(),
                    }
                } else {
                    InscriptionPayload::Text {
                        body: args
                            .get("text")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| anyhow!("missing 'text'"))?
                            .to_string(),
                    }
                };
                let out = engine
                    .btc_inscribe(
                        secret,
                        net,
                        None,
                        None,
                        payload,
                        fee_rate,
                        DEFAULT_POSTAGE_SATS,
                        dry_run,
                    )
                    .await?;
                Ok(serde_json::to_value(out)?)
            }
        }
        "audit_contract" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?;
            let sec = engine.audit_contract(chain_id, contract).await?;
            Ok(serde_json::to_value(sec)?)
        }
        "sweep_nfts" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?
                .to_string();
            let destination = args
                .get("destination")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'destination'"))?
                .to_string();
            let token_ids: Vec<u128> = match args.get("token_ids") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(arr)) => arr
                    .iter()
                    .map(|x| {
                        if let Some(n) = x.as_u64() {
                            Ok(n as u128)
                        } else if let Some(s) = x.as_str() {
                            s.trim().parse::<u128>().map_err(|_| {
                                anyhow!("invalid token_id '{s}': expected unsigned integer")
                            })
                        } else {
                            Err(anyhow!(
                                "invalid token_id '{x}': expected unsigned integer or numeric string"
                            ))
                        }
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?,
                Some(other) => {
                    return Err(anyhow!("invalid 'token_ids': expected array, got {other}"));
                }
            };
            let rep = engine
                .sweep_nfts(NftSweepRequest {
                    chain_id,
                    contract_address: contract,
                    standard: args
                        .get("standard")
                        .and_then(|v| v.as_str())
                        .unwrap_or("erc721")
                        .to_string(),
                    destination,
                    wallet_group: args
                        .get("wallet_group")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    token_ids,
                    erc1155_amount: 0,
                    dry_run: args
                        .get("dry_run")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                })
                .await?;
            Ok(serde_json::to_value(rep)?)
        }
        "market_stats" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'query'"))?;
            let stats = engine.market_stats(query, chain_id).await?;
            Ok(serde_json::to_value(stats)?)
        }
        "create_seaport_listing" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?
                .to_string();
            let token_id = args
                .get("token_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'token_id'"))?
                .to_string();
            let wallet = args
                .get("wallet")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'wallet'"))?;
            let price_eth = args
                .get("price_eth")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| anyhow!("missing 'price_eth'"))?;
            let price_wei = eth_to_wei_strict(price_eth, "price_eth")?;
            let mint_cost_wei = args
                .get("mint_cost_eth")
                .and_then(|v| v.as_f64())
                .map(|c| eth_to_wei_non_negative(c, "mint_cost_eth"))
                .transpose()?;
            let listing = engine
                .create_seaport_listing(
                    wallet,
                    ListingBuildRequest {
                        chain_id,
                        collection_contract: contract,
                        token_id,
                        is_erc1155: args
                            .get("is_erc1155")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        quantity: 1,
                        price_wei,
                        duration_secs: args
                            .get("duration_hours")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(24)
                            .saturating_mul(3600),
                        marketplace_fee_bps: OPENSEA_DEFAULT_FEE_BPS,
                        royalty_bps: args
                            .get("royalty_bps")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u16,
                        royalty_recipient: None,
                        counter: 0,
                        mint_cost_wei,
                    },
                    args.get("dry_run")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                )
                .await?;
            Ok(serde_json::to_value(listing)?)
        }
        "check_reveal_status" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?;
            let sample_id = args
                .get("sample_token_id")
                .and_then(|v| v.as_u64())
                .unwrap_or(1);
            let snap = engine
                .check_reveal_status(chain_id, contract, sample_id, None, None)
                .await?;
            Ok(serde_json::to_value(snap)?)
        }
        "rank_collection_rarity" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?;
            let start = args.get("start_id").and_then(|v| v.as_u64()).unwrap_or(1);
            let end = args.get("end_id").and_then(|v| v.as_u64()).unwrap_or(50);
            let report = engine
                .rank_collection_rarity(chain_id, contract, start, end, None)
                .await?;
            Ok(serde_json::to_value(report)?)
        }
        "scan_nft_approvals" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?;
            let rep = engine
                .scan_nft_approvals(
                    chain_id,
                    contract,
                    args.get("wallet_group").and_then(|v| v.as_str()),
                    args.get("custom_operator").and_then(|v| v.as_str()),
                )
                .await?;
            Ok(serde_json::to_value(rep)?)
        }
        "set_nft_approval" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let contract = args
                .get("contract")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'contract'"))?;
            let approved = args
                .get("approved")
                .and_then(|v| v.as_bool())
                .ok_or_else(|| anyhow!("missing 'approved'"))?;
            let operator = args
                .get("operator")
                .and_then(|v| v.as_str())
                .unwrap_or(OPENSEA_CONDUIT_ADDRESS);
            let rep = engine
                .set_nft_approval(
                    chain_id,
                    contract,
                    operator,
                    approved,
                    args.get("wallet_group").and_then(|v| v.as_str()),
                    args.get("dry_run")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                )
                .await?;
            Ok(serde_json::to_value(rep)?)
        }
        "scan_trending_mints" => {
            let chain_id = resolve_chain_arg(engine, &args).await?;
            let blocks = args
                .get("lookback_blocks")
                .and_then(|v| v.as_u64())
                .unwrap_or(5);
            let top = args.get("top_limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
            let rep = engine.scan_trending_mints(chain_id, blocks, top).await?;
            Ok(serde_json::to_value(rep)?)
        }
        "bridge_quote" => {
            let origin_str = args
                .get("origin_chain")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'origin_chain'"))?;
            let dest_str = args
                .get("destination_chain")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'destination_chain'"))?;
            let origin_id = resolve_chain_str(engine, origin_str).await?;
            let dest_id = resolve_chain_str(engine, dest_str).await?;
            let wallet = args
                .get("wallet")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'wallet'"))?
                .to_string();
            let recipient = args
                .get("recipient")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| wallet.clone());
            let amount_eth = args
                .get("amount_eth")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| anyhow!("missing 'amount_eth'"))?;
            let amount_wei = eth_to_wei_strict(amount_eth, "amount_eth")?;
            let q = engine
                .bridge_quote(BridgeQuoteRequest {
                    origin_chain_id: origin_id,
                    destination_chain_id: dest_id,
                    user_address: wallet,
                    recipient_address: recipient,
                    amount_wei,
                })
                .await?;
            Ok(serde_json::to_value(q)?)
        }
        "bridge_execute" => {
            let origin_str = args
                .get("origin_chain")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'origin_chain'"))?;
            let dest_str = args
                .get("destination_chain")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'destination_chain'"))?;
            let origin_id = resolve_chain_str(engine, origin_str).await?;
            let dest_id = resolve_chain_str(engine, dest_str).await?;
            let wallet = args
                .get("wallet")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing 'wallet'"))?;
            let amount_eth = args
                .get("amount_eth")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| anyhow!("missing 'amount_eth'"))?;
            let amount_wei = eth_to_wei_strict(amount_eth, "amount_eth")?;
            let out = engine
                .bridge_execute(
                    wallet,
                    origin_id,
                    dest_id,
                    args.get("recipient").and_then(|v| v.as_str()),
                    amount_wei,
                    args.get("dry_run")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                )
                .await?;
            Ok(serde_json::to_value(out)?)
        }
        "portfolio_pnl" => {
            let pnl = engine.portfolio_pnl().await?;
            Ok(serde_json::to_value(pnl)?)
        }
        "emergency_kill_switch" => {
            let disarmed = engine.emergency_kill_switch().await?;
            Ok(json!({ "live_execution_disabled": true, "targets_disarmed": disarmed }))
        }
        other => Err(anyhow!("unknown MCP tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use storage::Storage;

    #[tokio::test]
    async fn mcp_initialize_and_tools_list_and_create_target() {
        let store = Storage::open_in_memory().await.unwrap();
        let engine = MasterMintEngine::new(store, PathBuf::from("mcp-test-vault.json"));

        let init = handle_mcp_line(
            &engine,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "mastermint-mcp");

        let list = handle_mcp_line(
            &engine,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        )
        .await
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 10);

        let create = handle_mcp_line(
            &engine,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_target","arguments":{"label":"AI Drop","chain":"base","contract_address":"0x1111111111111111111111111111111111111111","function_signature":"mint(uint256)","value_wei":"0"}}}"#,
        )
        .await
        .unwrap();
        assert_eq!(create["result"]["isError"], false);

        let targets = engine.list_targets().await.unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].label, "AI Drop");
        assert_eq!(targets[0].config.chain_id, 8453);

        // Custom numeric chain_id (e.g. Anvil 31337) is preserved, NOT silently routed to mainnet
        let custom = handle_mcp_line(
            &engine,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"create_target","arguments":{"label":"Anvil Drop","chain":"31337","contract_address":"0x1111111111111111111111111111111111111111","function_signature":"mint()"}}}"#,
        )
        .await
        .unwrap();
        assert_eq!(custom["result"]["isError"], false);
        let targets = engine.list_targets().await.unwrap();
        assert!(targets.iter().any(|t| t.config.chain_id == 31337));

        // Unknown chain slug returns an explicit error instead of silently defaulting to mainnet
        let bad_chain = handle_mcp_line(
            &engine,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"create_target","arguments":{"label":"Bad","chain":"nonexistent-chain","contract_address":"0x1111111111111111111111111111111111111111","function_signature":"mint()"}}}"#,
        )
        .await
        .unwrap();
        assert_eq!(bad_chain["result"]["isError"], true);
        assert!(
            bad_chain["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("unknown chain")
        );
    }
}
