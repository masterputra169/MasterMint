# Contributing to MasterMint

Thank you for your interest in contributing to **MasterMint**! Contributions—whether bug fixes, new chain presets, documentation improvements, or performance optimizations—are welcome.

## Development Setup

1. Install the latest stable **Rust** toolchain (`rustup`, Edition 2024).
2. Clone the repository:
   ```bash
   git clone https://github.com/masterputra169/MasterMint.git
   cd MasterMint
   ```
3. Run checks locally before opening a PR:
   ```bash
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

## Workspace Overview

- `crates/core` — shared types, chain registry, explorer URL helpers, safety limits
- `crates/wallet` — `Argon2id + AES-256-GCM` encrypted vault, HD derivation, EIP-1559 & EIP-7702 signing
- `crates/rpc` — keep-alive RPC pool, hedged reads, WebSocket listeners
- `crates/simulator` — pre-flight `eth_call` / `eth_estimateGas` & local `revm` simulation
- `crates/mev` — Flashbots / Titan / Beaverbuild bundle simulation & fan-out
- `crates/solana-mint` — Candy Machine v3 / MPL Core, Jito bundles, enhanced WS / Yellowstone Geyser payloads
- `crates/btc-ordinals` — Taproot Ordinals, BRC-20 & Runes commit-reveal
- `crates/engine` — unified orchestrator consumed by both GUI and CLI
- `crates/desktop` — native Windows desktop app (`mastermint-app.exe`, `iced 0.14`)
- `crates/cli` — AI-agent-friendly CLI (`mastermint.exe`)

## Pull Request Guidelines

- Keep PRs focused and well-scoped.
- Add or update unit tests for behavioral changes (use mocks—do not require live private keys or funded wallets in tests).
- Never commit `.env` files, API keys, vault files, or private keys.
- Maintain **Dry-Run Safe by default** (`allow_live_execution = false`).
- Make sure `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass in CI.

## Reporting Bugs & Suggesting Features

Use the GitHub Issue templates for bugs and feature requests. For security vulnerabilities, please follow [SECURITY.md](SECURITY.md) instead of opening a public issue.
