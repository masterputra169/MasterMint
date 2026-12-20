//! Ultra-low-latency Solana real-time streaming client supporting:
//! - Enhanced WebSocket (`slotSubscribe`, `accountSubscribe`, `logsSubscribe`) for
//!   Helius, Triton, QuickNode, and standard Solana validators (zero `protoc` dependency).
//! - Yellowstone Geyser gRPC subscription payload builder & `x-token` header config
//!   for gRPC/proxy deployments.

use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GeyserCommitment {
    Processed,
    Confirmed,
    Finalized,
}

impl GeyserCommitment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::Confirmed => "confirmed",
            Self::Finalized => "finalized",
        }
    }
}

/// Configuration for Solana real-time slot/account/Candy-Machine state streaming.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeyserStreamConfig {
    /// `wss://...` enhanced WebSocket endpoint (Helius/Triton/QuickNode/public).
    pub ws_url: String,
    /// Optional Yellowstone gRPC `x-token` / API key metadata.
    pub x_token: Option<String>,
    /// Commitment level (`processed` gives lowest latency for mint sniping).
    pub commitment: GeyserCommitment,
    /// Optional Candy Machine / account public keys to monitor for instant state flips.
    pub watch_accounts: Vec<String>,
    /// Optional program IDs to monitor via `logsSubscribe`.
    pub watch_programs: Vec<String>,
}

/// Events emitted by the Solana real-time stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum GeyserEvent {
    SlotUpdate {
        slot: u64,
        parent: u64,
        root: u64,
        recv_elapsed_us: u64,
    },
    AccountChanged {
        slot: u64,
        data_base64: Option<String>,
        lamports: Option<u64>,
        recv_elapsed_us: u64,
    },
    ProgramLog {
        slot: u64,
        signature: String,
        logs: Vec<String>,
        recv_elapsed_us: u64,
    },
    Disconnected(String),
}

/// Builds a Yellowstone Geyser `SubscribeRequest`-compatible JSON payload
/// (matching Triton `yellowstone-grpc` filter schema).
pub fn build_yellowstone_subscribe_json(cfg: &GeyserStreamConfig) -> Value {
    let mut accounts = serde_json::Map::new();
    if !cfg.watch_accounts.is_empty() {
        accounts.insert(
            "candy_machines".to_string(),
            json!({
                "account": cfg.watch_accounts,
                "owner": [],
                "filters": []
            }),
        );
    }

    let mut transactions = serde_json::Map::new();
    if !cfg.watch_programs.is_empty() {
        transactions.insert(
            "program_mints".to_string(),
            json!({
                "vote": false,
                "failed": false,
                "accountInclude": cfg.watch_programs,
                "accountExclude": [],
                "accountRequired": []
            }),
        );
    }

    json!({
        "slots": {
            "fast_slots": { "filterByCommitment": true }
        },
        "accounts": accounts,
        "transactions": transactions,
        "commitment": cfg.commitment.as_str(),
    })
}

/// Builds JSON-RPC WebSocket subscription frames (`slotSubscribe`, `accountSubscribe`, `logsSubscribe`).
pub fn build_ws_subscribe_frames(cfg: &GeyserStreamConfig) -> Vec<Value> {
    let mut frames = Vec::new();
    let mut id = 1u64;

    frames.push(json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "slotSubscribe",
        "params": []
    }));
    id += 1;

    for acct in &cfg.watch_accounts {
        let a = acct.trim();
        if a.is_empty() {
            continue;
        }
        frames.push(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "accountSubscribe",
            "params": [
                a,
                {
                    "encoding": "base64",
                    "commitment": cfg.commitment.as_str()
                }
            ]
        }));
        id += 1;
    }

    for prog in &cfg.watch_programs {
        let p = prog.trim();
        if p.is_empty() {
            continue;
        }
        frames.push(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "logsSubscribe",
            "params": [
                { "mentions": [p] },
                { "commitment": cfg.commitment.as_str() }
            ]
        }));
        id += 1;
    }

    frames
}

/// Parses a Solana WS notification JSON frame into a typed [`GeyserEvent`].
pub fn parse_ws_notification(raw_text: &str, started_at: Instant) -> Option<GeyserEvent> {
    let val: Value = serde_json::from_str(raw_text).ok()?;
    let method = val.get("method")?.as_str()?;
    let params = val.get("params")?;
    let result = params.get("result")?;
    let recv_elapsed_us = started_at.elapsed().as_micros().min(u64::MAX as u128) as u64;

    match method {
        "slotNotification" => Some(GeyserEvent::SlotUpdate {
            slot: result.get("slot")?.as_u64()?,
            parent: result.get("parent").and_then(|v| v.as_u64()).unwrap_or(0),
            root: result.get("root").and_then(|v| v.as_u64()).unwrap_or(0),
            recv_elapsed_us,
        }),
        "accountNotification" => {
            let slot = result
                .get("context")
                .and_then(|c| c.get("slot"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let value = result.get("value")?;
            let lamports = value.get("lamports").and_then(|v| v.as_u64());
            let data_base64 = value
                .get("data")
                .and_then(|d| d.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Some(GeyserEvent::AccountChanged {
                slot,
                data_base64,
                lamports,
                recv_elapsed_us,
            })
        }
        "logsNotification" => {
            let slot = result
                .get("context")
                .and_then(|c| c.get("slot"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let value = result.get("value")?;
            let signature = value
                .get("signature")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let logs = value
                .get("logs")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Some(GeyserEvent::ProgramLog {
                slot,
                signature,
                logs,
                recv_elapsed_us,
            })
        }
        _ => None,
    }
}

/// Spawns a background Solana real-time stream task returning a bounded event receiver
/// and abort handle. Auto-reconnects with brief backoff on socket drops.
pub fn spawn_solana_stream(
    cfg: GeyserStreamConfig,
) -> anyhow::Result<(mpsc::Receiver<GeyserEvent>, JoinHandle<()>)> {
    let url = cfg.ws_url.trim();
    if !url.starts_with("ws://") && !url.starts_with("wss://") {
        bail!("Solana stream URL must start with ws:// or wss:// (got `{url}`)");
    }

    let (tx, rx) = mpsc::channel(256);
    let handle = tokio::spawn(async move {
        let frames = build_ws_subscribe_frames(&cfg);
        let started_at = Instant::now();
        loop {
            let conn = connect_async(cfg.ws_url.as_str())
                .await
                .with_context(|| format!("failed to connect to Solana WS {}", cfg.ws_url));
            let Ok((ws_stream, _)) = conn else {
                let err = conn.unwrap_err().to_string();
                if tx.send(GeyserEvent::Disconnected(err)).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            };

            let (mut write, mut read) = ws_stream.split();
            for frame in &frames {
                if write.send(Message::Text(frame.to_string())).await.is_err() {
                    break;
                }
            }

            while let Some(msg) = read.next().await {
                match msg {
                    Ok(Message::Text(txt)) => {
                        if let Some(ev) = parse_ws_notification(&txt, started_at)
                            && tx.send(ev).await.is_err()
                        {
                            return;
                        }
                    }
                    Ok(Message::Ping(payload)) => {
                        let _ = write.send(Message::Pong(payload)).await;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }

            if tx
                .send(GeyserEvent::Disconnected(
                    "WS stream closed — reconnecting".into(),
                ))
                .await
                .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });

    Ok((rx, handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_yellowstone_and_ws_subscription_payloads() {
        let cfg = GeyserStreamConfig {
            ws_url: "wss://mainnet.helius-rpc.com/?api-key=demo".to_string(),
            x_token: Some("tok123".to_string()),
            commitment: GeyserCommitment::Processed,
            watch_accounts: vec!["CM1111111111111111111111111111111111111111".to_string()],
            watch_programs: vec![crate::CANDY_MACHINE_V3_PROGRAM_ID.to_string()],
        };
        let grpc_json = build_yellowstone_subscribe_json(&cfg);
        assert_eq!(grpc_json["commitment"], "processed");
        assert!(grpc_json["accounts"]["candy_machines"].is_object());
        assert!(grpc_json["transactions"]["program_mints"].is_object());

        let frames = build_ws_subscribe_frames(&cfg);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0]["method"], "slotSubscribe");
        assert_eq!(frames[1]["method"], "accountSubscribe");
        assert_eq!(frames[2]["method"], "logsSubscribe");
    }

    #[test]
    fn parses_slot_and_account_notifications() {
        let started = Instant::now();
        let slot_msg = r#"{"jsonrpc":"2.0","method":"slotNotification","params":{"result":{"parent":99,"root":90,"slot":100},"subscription":1}}"#;
        let ev = parse_ws_notification(slot_msg, started).unwrap();
        assert!(matches!(
            ev,
            GeyserEvent::SlotUpdate {
                slot: 100,
                parent: 99,
                root: 90,
                ..
            }
        ));

        let acct_msg = r#"{"jsonrpc":"2.0","method":"accountNotification","params":{"result":{"context":{"slot":101},"value":{"lamports":5000,"data":["AQID","base64"]}},"subscription":2}}"#;
        let ev2 = parse_ws_notification(acct_msg, started).unwrap();
        assert!(matches!(
            ev2,
            GeyserEvent::AccountChanged {
                slot: 101,
                lamports: Some(5000),
                data_base64: Some(_),
                ..
            }
        ));
    }
}
