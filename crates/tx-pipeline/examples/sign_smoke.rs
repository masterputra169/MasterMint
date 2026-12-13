use tx_pipeline::CallArg;
use wallet::Signer;

fn main() -> anyhow::Result<()> {
    let nonce = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let signer = Signer::from_private_key(&[7u8; 32], 11_155_111)?;
    let data = tx_pipeline::encode_calldata("mint(uint256)", &[CallArg::Uint(1)])?;
    let signed = signer.sign_eip1559(
        nonce,
        1_000_000_000,
        2_000_000_000,
        180_000,
        Some("0x7b79995e5f793a07bc00c21412e50ecae098e7f9"),
        0,
        &data,
        &[],
    )?;
    println!("address={}", signer.address());
    println!("raw_tx={}", signed.raw_tx);
    Ok(())
}
