use flashbots::{Bundle, FlashbotsAuth, RelayClient};
use wallet::Signer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let block = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);

    let signer = Signer::from_private_key(&[7u8; 32], 11_155_111)?;
    let signed = signer.sign_eip1559(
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
        FlashbotsAuth::new(signer),
        vec![
            "https://rpc.beaverbuild.org/".to_string(),
            "https://rpc.titanbuilder.xyz/".to_string(),
        ],
    );
    let bundle = Bundle::new(vec![signed.raw_tx], block);

    let submissions = client.send_bundle_all(&bundle).await;
    for submission in submissions {
        match submission.bundle_hash {
            Ok(hash) => println!("{} -> {hash}", submission.endpoint),
            Err(error) => println!("{} -> error: {error}", submission.endpoint),
        }
    }
    Ok(())
}
