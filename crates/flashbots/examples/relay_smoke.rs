use flashbots::{Bundle, FlashbotsAuth, RelayClient};
use wallet::Signer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let block = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let relay_url = std::env::var("FLASHBOTS_RELAY_URL")
        .unwrap_or_else(|_| "https://relay-sepolia.flashbots.net".to_string());

    let tx_signer = Signer::from_private_key(&[7u8; 32], 11_155_111)?;
    let signed = tx_signer.sign_eip1559(
        2,
        1_000_000_000,
        2_000_000_000,
        21_000,
        Some("0x0000000000000000000000000000000000000001"),
        0,
        &[],
        &[],
    )?;

    let client = RelayClient::new(
        FlashbotsAuth::new(Signer::from_private_key(&[7u8; 32], 11_155_111)?),
        vec![relay_url.clone()],
    );
    let bundle = Bundle::new(vec![signed.raw_tx], block);

    println!("relay={relay_url} block={block}");
    let simulation = client.simulate_bundle(&bundle).await?;
    println!(
        "simulation success={} error={:?} gas_used={:?}",
        simulation.success, simulation.error, simulation.gas_used
    );
    Ok(())
}
