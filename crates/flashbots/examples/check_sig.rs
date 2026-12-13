use wallet::Signer;

fn main() -> anyhow::Result<()> {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"eth_callBundle","params":[{"txs":["0xdead"],"blockNumber":"0x1","stateBlockNumber":"latest"}]}"#;
    let signer = Signer::from_private_key(&[7u8; 32], 11_155_111)?;
    println!("address={}", signer.address());
    println!("signature={}", signer.sign_message(body)?);
    Ok(())
}
