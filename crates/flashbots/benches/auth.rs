use criterion::{criterion_group, criterion_main, Criterion};
use flashbots::{Bundle, FlashbotsAuth};
use std::hint::black_box;
use wallet::Signer;

fn bench_auth(c: &mut Criterion) {
    let signer = Signer::from_private_key(&[7u8; 32], 11_155_111).expect("signer");
    let auth = FlashbotsAuth::new(signer);
    let bundle = Bundle::new(
        vec![format!("0x{}", "02f89283aa36a7".repeat(8))],
        12_000_000,
    );
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_sendBundle",
        "params": [{
            "txs": bundle.txs,
            "blockNumber": format!("0x{:x}", bundle.block_number),
        }],
    })
    .to_string();

    c.bench_function("flashbots_sign_payload", |b| {
        b.iter(|| auth.sign_payload(black_box(&body)).expect("sign"));
    });
}

criterion_group!(benches, bench_auth);
criterion_main!(benches);
