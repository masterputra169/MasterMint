use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;
use tx_pipeline::{encode_calldata, function_selector, CallArg};

fn bench_calldata(c: &mut Criterion) {
    c.bench_function("function_selector_mint", |b| {
        b.iter(|| function_selector(black_box("mint(uint256)")));
    });

    c.bench_function("encode_calldata_mint_uint", |b| {
        b.iter(|| {
            encode_calldata(black_box("mint(uint256)"), black_box(&[CallArg::Uint(1)]))
                .expect("encode failed")
        });
    });

    c.bench_function("encode_calldata_multi_arg", |b| {
        b.iter(|| {
            encode_calldata(
                black_box("configure(address,bool,bytes32)"),
                black_box(&[
                    CallArg::Address("0x7b79995e5f793a07bc00c21412e50ecae098e7f9".to_string()),
                    CallArg::Bool(true),
                    CallArg::Bytes32(format!("0x{}", "ab".repeat(32))),
                ]),
            )
            .expect("encode failed")
        });
    });
}

fn bench_signing(c: &mut Criterion) {
    let signer = wallet::Signer::from_private_key(&[7u8; 32], 11_155_111).expect("signer");
    let data = encode_calldata("mint(uint256)", &[CallArg::Uint(1)]).expect("encode failed");

    c.bench_function("sign_eip1559_mint", |b| {
        b.iter(|| {
            signer
                .sign_eip1559(
                    black_box(7),
                    1_000_000_000,
                    2_000_000_000,
                    180_000,
                    Some("0x7b79995e5f793a07bc00c21412e50ecae098e7f9"),
                    0,
                    black_box(&data),
                    &[],
                )
                .expect("sign failed")
        });
    });
}

criterion_group!(benches, bench_calldata, bench_signing);
criterion_main!(benches);
