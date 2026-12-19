use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use engine::{MasterMintEngine, MintExecutionRequest};
use mastermint_core::{ChainRegistry, GasStrategy};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TelegramBotConfig {
    pub bot_token: String,
    pub allowed_chat_id: String,
    pub api_base: String,
    pub poll_timeout_secs: u64,
}

impl TelegramBotConfig {
    pub fn new(bot_token: impl Into<String>, allowed_chat_id: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            allowed_chat_id: allowed_chat_id.into(),
            api_base: "https://api.telegram.org".to_string(),
            poll_timeout_secs: 15,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TgUpdatesResponse {
    ok: bool,
    #[serde(default)]
    result: Vec<TgUpdate>,
}

#[derive(Debug, Deserialize)]
struct TgUpdate {
    update_id: i64,
    message: Option<TgMessage>,
}

#[derive(Debug, Deserialize)]
struct TgMessage {
    chat: TgChat,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TgChat {
    id: i64,
}

fn resolve_chain_arg(arg: Option<&str>) -> u64 {
    let Some(raw) = arg.filter(|s| !s.trim().is_empty()) else {
        return 1;
    };
    if let Ok(id) = raw.trim().parse::<u64>() {
        return id;
    }
    ChainRegistry::resolve(raw).map(|c| c.chain_id).unwrap_or(1)
}

/// Processes a single incoming Telegram slash command against `MasterMintEngine` and returns the reply text.
pub async fn handle_command(engine: &MasterMintEngine, raw_text: &str) -> String {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    let cmd = parts[0]
        .split('@')
        .next()
        .unwrap_or(parts[0])
        .to_ascii_lowercase();

    match cmd.as_str() {
        "/start" | "/help" => concat!(
            "MasterMint Remote Control Bot\n\n",
            "/status — Vault, Safety & Targets overview\n",
            "/gas [chain] — Live EIP-1559 gas quote (e.g. /gas base)\n",
            "/analyze <url_or_0x> [chain] — Detect drop + Security Audit\n",
            "/floor <slug_or_0x> [chain] — Live Floor & Best WETH Offer\n",
            "/radar [chain] [blocks] — Top Trending/Stealth Mints on-chain\n",
            "/targets — List configured Mint Targets\n",
            "/pnl — Portfolio & PnL Ledger summary\n",
            "/mint <target_id> [live] — Run Dry-Run (or live if safety enabled)\n",
            "/kill — EMERGENCY: Disarm all targets & disable live execution"
        )
        .to_string(),

        "/status" => {
            let unlocked = engine.is_vault_unlocked().await;
            let wallets = engine.list_wallets().await.map(|w| w.len()).unwrap_or(0);
            let targets = engine.list_targets().await.unwrap_or_default();
            let armed = targets
                .iter()
                .filter(|t| format!("{:?}", t.status) == "Armed")
                .count();
            let live_enabled = engine
                .load_settings()
                .await
                .map(|s| s.safety.allow_live_execution)
                .unwrap_or(false);
            let pnl_line = match engine.portfolio_pnl().await {
                Ok(p) => format!(
                    "PnL: {} NFTs minted | WinRate {:.1}% | Cost {:.4} ETH",
                    p.total_nfts_minted, p.win_rate_pct, p.total_cost_eth
                ),
                Err(_) => "PnL: unavailable".to_string(),
            };
            format!(
                "MasterMint Status\nVault: {} ({} wallets)\nTargets: {} total ({} armed)\nMode: {}\n{}",
                if unlocked { "UNLOCKED" } else { "LOCKED" },
                wallets,
                targets.len(),
                armed,
                if live_enabled {
                    "LIVE GUARDED"
                } else {
                    "DRY-RUN SAFE"
                },
                pnl_line
            )
        }

        "/gas" => {
            let chain_id = resolve_chain_arg(parts.get(1).copied());
            match engine.quote_gas(chain_id, &GasStrategy::Fast).await {
                Ok(q) => format!(
                    "Gas Quote (chain {chain_id}, Fast)\nBase: {:.2} gwei\nPriority: {:.2} gwei\nMax Fee: {:.2} gwei",
                    q.base_fee_wei as f64 / 1e9,
                    q.priority_fee_gwei,
                    q.max_fee_gwei
                ),
                Err(e) => format!("Gas quote failed: {e}"),
            }
        }

        "/analyze" => {
            let Some(input) = parts.get(1).copied() else {
                return "Usage: /analyze <url_or_0x_contract> [chain]".to_string();
            };
            let chain_id = resolve_chain_arg(parts.get(2).copied());
            match engine.detect(input, chain_id).await {
                Ok(rep) => {
                    let sec = rep
                        .security
                        .as_ref()
                        .map(|s| format!("{} (risk {}/100)", s.verdict, s.risk_score))
                        .unwrap_or_else(|| "N/A".to_string());
                    let target_line = rep
                        .mint_target
                        .as_ref()
                        .map(|t| format!("{}::{} ({})", t.platform, t.function_name, t.selector))
                        .or_else(|| {
                            rep.mint_function
                                .as_ref()
                                .map(|f| format!("{} ({})", f.name, f.selector))
                        })
                        .unwrap_or_else(|| "None".to_string());
                    format!(
                        "Analyze Result\nContract: {}\nTarget: {}\nPrice Wei: {}\nStages: {}\nSecurity: {}",
                        rep.selected_contract.as_deref().unwrap_or("Not found"),
                        target_line,
                        rep.price_wei.as_deref().unwrap_or("Unknown"),
                        rep.stages.len(),
                        sec
                    )
                }
                Err(e) => format!("Analyze error: {e}"),
            }
        }

        "/floor" => {
            let Some(query) = parts.get(1).copied() else {
                return "Usage: /floor <opensea_slug_or_0x> [chain]".to_string();
            };
            let chain_id = resolve_chain_arg(parts.get(2).copied());
            match engine.market_stats(query, chain_id).await {
                Ok(st) => format!(
                    "Market Stats '{}' [{}]\nFloor: {} ETH\nBest Offer: {} WETH\nSpread: {} ETH\nVolume: {} ETH",
                    st.query,
                    st.source,
                    st.floor_price_eth
                        .map(|v| format!("{v:.4}"))
                        .unwrap_or_else(|| "--".to_string()),
                    st.best_offer_weth
                        .map(|v| format!("{v:.4}"))
                        .unwrap_or_else(|| "--".to_string()),
                    st.instant_flip_spread_eth
                        .map(|v| format!("{v:.4}"))
                        .unwrap_or_else(|| "--".to_string()),
                    st.total_volume_eth
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "--".to_string()),
                ),
                Err(e) => format!("Market stats error: {e}"),
            }
        }

        "/radar" => {
            let chain_id = resolve_chain_arg(parts.get(1).copied());
            let blocks = parts
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(5);
            match engine.scan_trending_mints(chain_id, blocks, 5).await {
                Ok(rep) => {
                    if rep.trending.is_empty() {
                        return format!(
                            "Radar chain {chain_id} (blocks {}..={}): no active NFT mint spikes found.",
                            rep.from_block, rep.to_block
                        );
                    }
                    let lines: Vec<String> = rep
                        .trending
                        .iter()
                        .enumerate()
                        .map(|(i, m)| {
                            let label = m
                                .name
                                .as_deref()
                                .unwrap_or(&m.contract[..14.min(m.contract.len())]);
                            format!(
                                "{}. {} [{}] | {} mints ({} minters) | {}",
                                i + 1,
                                label,
                                m.standard,
                                m.total_mints,
                                m.unique_minters,
                                m.contract
                            )
                        })
                        .collect();
                    format!(
                        "Trending Mints Radar (chain {chain_id}, {} blocks, {} logs)\n{}",
                        rep.blocks_scanned,
                        rep.raw_mint_logs,
                        lines.join("\n")
                    )
                }
                Err(e) => format!("Radar scan error: {e}"),
            }
        }

        "/targets" => match engine.list_targets().await {
            Ok(list) if list.is_empty() => "No mint targets configured yet.".to_string(),
            Ok(list) => {
                let lines: Vec<String> = list
                    .iter()
                    .take(10)
                    .map(|t| {
                        format!(
                            "• {} [{:?}] chain={} id={}",
                            t.label, t.status, t.config.chain_id, t.id
                        )
                    })
                    .collect();
                format!("Targets ({}):\n{}", list.len(), lines.join("\n"))
            }
            Err(e) => format!("Failed to list targets: {e}"),
        },

        "/pnl" => match engine.portfolio_pnl().await {
            Ok(p) => format!(
                "Portfolio PnL Ledger\nTotal Txs: {} (Confirmed {}, Failed {}, Dry-Run {})\nWin Rate: {:.1}%\nNFTs Minted: {}\nMint Spend: {:.5} ETH\nGas Spend: {:.5} ETH\nTotal Cost: {:.5} ETH (Avg {:.5} ETH/NFT)",
                p.total_txs,
                p.confirmed_txs,
                p.failed_txs,
                p.dry_run_txs,
                p.win_rate_pct,
                p.total_nfts_minted,
                p.total_mint_spend_eth,
                p.total_gas_spend_eth,
                p.total_cost_eth,
                p.avg_cost_per_nft_eth
            ),
            Err(e) => format!("PnL error: {e}"),
        },

        "/mint" => {
            let Some(id_str) = parts.get(1).copied() else {
                return "Usage: /mint <target_uuid> [live]".to_string();
            };
            let Ok(target_id) = Uuid::parse_str(id_str) else {
                return format!("Invalid target UUID: {id_str}");
            };
            let live = parts.get(2).is_some_and(|s| s.eq_ignore_ascii_case("live"));
            match engine
                .execute_mint(MintExecutionRequest {
                    target_id,
                    wallet_group: None,
                    wallet_addresses: Vec::new(),
                    mev_mode_override: None,
                    max_gas_gwei_override: None,
                    dry_run: !live,
                    skip_simulation: false,
                })
                .await
            {
                Ok(rep) => {
                    let ok = rep.outcomes.iter().filter(|o| o.error.is_none()).count();
                    let fail = rep.outcomes.len().saturating_sub(ok);
                    format!(
                        "Mint Finished (dry_run={}): {} ok, {} failed across {} wallet(s).",
                        rep.dry_run,
                        ok,
                        fail,
                        rep.outcomes.len()
                    )
                }
                Err(e) => format!("Mint failed: {e}"),
            }
        }

        "/kill" => match engine.emergency_kill_switch().await {
            Ok(disarmed) => format!(
                "EMERGENCY KILL SWITCH ACTIVATED\nLive execution DISABLED and {disarmed} armed target(s) disarmed."
            ),
            Err(e) => format!("Kill switch error: {e}"),
        },

        _ => format!("Unknown command `{cmd}`. Send /help for available commands."),
    }
}

async fn send_message(
    http: &reqwest::Client,
    cfg: &TelegramBotConfig,
    chat_id: &str,
    text: &str,
) -> anyhow::Result<()> {
    let url = format!("{}/bot{}/sendMessage", cfg.api_base, cfg.bot_token);
    http.post(&url)
        .json(&json!({
            "chat_id": chat_id,
            "text": text,
            "disable_web_page_preview": true
        }))
        .send()
        .await
        .context("Telegram sendMessage failed")?
        .error_for_status()
        .context("Telegram sendMessage HTTP error")?;
    Ok(())
}

/// Runs the two-way Telegram Bot long-polling loop until `shutdown_rx` signals `true`.
/// Only messages coming from `cfg.allowed_chat_id` are authorized and executed.
pub async fn run_polling_loop(
    engine: Arc<MasterMintEngine>,
    cfg: TelegramBotConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    if cfg.bot_token.trim().is_empty() || cfg.allowed_chat_id.trim().is_empty() {
        bail!("Telegram bot_token and allowed_chat_id must both be configured");
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.poll_timeout_secs + 10))
        .build()
        .unwrap_or_default();

    let mut offset: i64 = 0;
    info!(chat_id = %cfg.allowed_chat_id, "Telegram Remote Control Bot started");
    let _ = send_message(
        &http,
        &cfg,
        &cfg.allowed_chat_id,
        "MasterMint Remote Control Bot is ONLINE. Send /help for commands.",
    )
    .await;

    loop {
        if *shutdown_rx.borrow() {
            info!("Telegram Remote Control Bot stopping");
            break;
        }
        let url = format!("{}/bot{}/getUpdates", cfg.api_base, cfg.bot_token);
        let req = http.get(&url).query(&[
            ("offset", offset.to_string()),
            ("timeout", cfg.poll_timeout_secs.to_string()),
        ]);

        let resp_opt = tokio::select! {
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    info!("Telegram Remote Control Bot stopping");
                    break;
                }
                continue;
            }
            r = req.send() => r,
        };

        let Ok(resp) = resp_opt else {
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        };
        let Ok(parsed) = resp.json::<TgUpdatesResponse>().await else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        if !parsed.ok {
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        }

        for upd in parsed.result {
            offset = upd.update_id + 1;
            let Some(msg) = upd.message else {
                continue;
            };
            let chat_str = msg.chat.id.to_string();
            if chat_str != cfg.allowed_chat_id.trim() {
                warn!(unauthorized_chat = %chat_str, "Ignored Telegram command from unauthorized chat");
                continue;
            }
            if let Some(text) = msg.text {
                let engine_bg = engine.clone();
                let http_bg = http.clone();
                let cfg_bg = cfg.clone();
                tokio::spawn(async move {
                    let reply = handle_command(&engine_bg, &text).await;
                    if !reply.is_empty() {
                        let _ = send_message(&http_bg, &cfg_bg, &chat_str, &reply).await;
                    }
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use storage::Storage;

    #[tokio::test]
    async fn handles_help_status_pnl_and_kill_commands() {
        let store = Storage::open_in_memory().await.unwrap();
        let engine = MasterMintEngine::new(store, PathBuf::from("tg-test-vault.json"));

        let help = handle_command(&engine, "/help").await;
        assert!(help.contains("/radar"));
        assert!(help.contains("/kill"));

        let status = handle_command(&engine, "/status").await;
        assert!(status.contains("MasterMint Status"));

        let pnl = handle_command(&engine, "/pnl").await;
        assert!(pnl.contains("Portfolio PnL Ledger"));

        let kill = handle_command(&engine, "/kill").await;
        assert!(kill.contains("EMERGENCY KILL SWITCH ACTIVATED"));
    }
}
