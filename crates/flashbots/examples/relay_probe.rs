use wallet::Signer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let signer = Signer::from_private_key(&[7u8; 32], 11_155_111)?;
    let url = std::env::var("FLASHBOTS_RELAY_URL")
        .unwrap_or_else(|_| "https://relay-sepolia.flashbots.net".to_string());

    let raw_tx = signer.sign_eip1559(
        2,
        1_000_000_000,
        2_000_000_000,
        21_000,
        Some("0x0000000000000000000000000000000000000001"),
        0,
        &[],
        &[],
    )?;
    let block: u64 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);

    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_callBundle",
        "params": [{
            "txs": [raw_tx.raw_tx],
            "blockNumber": format!("0x{block:x}"),
            "stateBlockNumber": "latest",
        }],
    })
    .to_string();

    let signature = signer.sign_message(&body)?;
    let mut bytes = hex::decode(&signature[2..])?;

    for style in ["v27", "v01"] {
        if style == "v01" {
            bytes[64] -= 27;
        }
        let header = format!("{}:0x{}", signer.address(), hex::encode(&bytes));
        let response = reqwest::Client::new()
            .post(&url)
            .header("Content-Type", "application/json")
            .header("X-Flashbots-Signature", header)
            .body(body.clone())
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        println!("{style}: status={status} body={text}");
    }
    Ok(())
}
