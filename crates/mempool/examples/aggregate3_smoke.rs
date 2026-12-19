use mempool::{Multicall3Batcher, Multicall3Call};
use rpc::JsonRpcProvider;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://ethereum-sepolia-rpc.publicnode.com".to_string());
    let provider = JsonRpcProvider::new(url)?;

    let weth_sepolia = "0x7b79995e5f793A07Bc00c21412e50Ecae098E7f9";
    let results = Multicall3Batcher::new(provider)
        .aggregate3(&[
            Multicall3Call {
                target: weth_sepolia.to_string(),
                allow_failure: true,
                call_data: "0x06fdde03".to_string(),
            },
            Multicall3Call {
                target: weth_sepolia.to_string(),
                allow_failure: true,
                call_data: "0x18160ddd".to_string(),
            },
        ])
        .await?;

    for (index, result) in results.iter().enumerate() {
        println!(
            "call {index}: success={} data={}",
            result.success, result.return_data
        );
    }

    Ok(())
}
