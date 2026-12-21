<p align="center">
  <img src="assets/mastermint-logo.png" alt="MasterMint Logo" width="128" height="128" />
</p>

<h1 align="center">MasterMint</h1>

<p align="center">
  A <strong>100% pure-Rust</strong> native desktop application, CLI, and MCP server for NFT contract analysis, safe dry-run simulation, and multi-chain minting across <strong>EVM, Solana, and Bitcoin Ordinals</strong>.
</p>

<p align="center">
  <a href="https://github.com/masterputra169/MasterMint/releases/latest">
    <img src="https://img.shields.io/github/v/release/masterputra169/MasterMint?color=10B981&label=release" alt="Latest Release" />
  </a>
  <a href="https://github.com/masterputra169/MasterMint/releases">
    <img src="https://img.shields.io/github/downloads/masterputra169/MasterMint/total?color=3B82F6" alt="Total Downloads" />
  </a>
  <a href="https://github.com/masterputra169/MasterMint/actions/workflows/ci.yml">
    <img src="https://github.com/masterputra169/MasterMint/actions/workflows/ci.yml/badge.svg" alt="CI Status" />
  </a>
  <a href="https://github.com/masterputra169/MasterMint/stargazers">
    <img src="https://img.shields.io/github/stars/masterputra169/MasterMint?style=flat&color=F59E0B" alt="GitHub Stars" />
  </a>
  <img src="https://img.shields.io/badge/rust-1.100.1-orange" alt="Rust 1.100.1" />
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT License" />
</p>

<p align="center">
  <a href="docs/GUIDE.md">Beginner Guide</a> ·
  <a href="docs/MCP.md">AI Agent & CLI Guide</a> ·
  <a href="SECURITY.md">Security Policy</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

---

## Features

- **Dual-Mode Native Desktop UI (`iced 0.14` — Obsidian Theme)**
  - **Simple Mode (Beginner-Friendly Default):** Clean 4-step guided wizard — *Unlock Wallet → Paste Drop Link or Contract → Free Dry-Run Simulation → Mint*.
  - **Pro Mode (8-Tab Power Suite):** Dashboard, Analyzer, Tasks & Sniper, Solana & BTC, Post-Mint & Flip, Wallet Vault, RPC & Safety, Console & Transactions.
  - **Built-In Guide & Glossary:** Step-by-step tutorial, free testnet faucet links, safety score guide, CLI/MCP examples, and beginner glossary.
  - **GitHub Update Checker:** Checks the latest release directly via GitHub Releases (`masterputra169/MasterMint`).
- **Pre-Flight Safety & Security Auditing**
  - Real `eth_call` / `revm` simulation with decoded SeaDrop custom error reasons before live broadcast.
  - Automatic contract risk scanner (`0–100` score: `SAFE`, `CAUTION`, `HIGH_RISK`, `CRITICAL`).
  - Configurable `SafetyLimits` (`max_price_wei`, `max_total_spend_wei`, `max_fee_gwei`, `require_simulation`, `allow_live_execution`) plus an **Emergency Kill Switch**.
  - Encrypted multi-wallet vault (**Argon2id + AES-256-GCM**) with BIP-39/44 HD derivation.
- **Multi-Chain & Gas War Tooling**
  - **EVM Chains:** Ethereum, Base, Arbitrum, BNB Chain, Robinhood, Monad, Sepolia / Base Sepolia testnets, plus full custom chain CRUD.
  - **Solana:** Candy Machine v3 minting & Jito bundle tips.
  - **Bitcoin:** Ordinals inscriptions, BRC-20, and Runes.
  - **Drop Detection:** OpenSea SeaDrop v1/v2, Zora, Manifold, Highlight, Magic Eden, Thirdweb, Sourcify, Blockscout, and Etherscan v2.
  - **MEV & Gas Management:** Adaptive EIP-1559 gas oracle, Flashbots/private RPC routing, Artemis mempool backrun sniper, and RBF speedup/cancel.
  - **Post-Mint & Automation:** Seaport 1.6 auto-listing, NFT consolidation/sweep, reveal & rarity ranking, Relay cross-chain gas bridge, Discord webhooks, and two-way Telegram remote control bot.
- **CLI & AI Agent Support (MCP)**
  - `mastermint.exe` provides full JSON-formatted CLI automation and **30 MCP tools** over stdio JSON-RPC (`mastermint mcp serve`).

## Visual Beginner Guide

New to NFT minting? Open the full illustrated walkthrough in **[docs/GUIDE.md](docs/GUIDE.md)** (also built directly into the app's **Guide** tab).

![Simple Mode 4-Step Workflow](assets/guide-4steps.png)

## Quick Start — Which File Should I Download?

Download from [GitHub Releases](https://github.com/masterputra169/MasterMint/releases/latest). The three files have distinct purposes:

| File | Type | How to Use |
| :--- | :--- | :--- |
| **`MasterMint-Setup.exe`** | **Windows Installer** | Recommended. Installs both the GUI app and CLI into `%LOCALAPPDATA%\Programs\MasterMint`, creates Desktop/Start Menu shortcuts, and adds `mastermint` to your User PATH. |
| **`mastermint-app.exe`** | **Desktop GUI App** | Double-click to open the graphical MasterMint window (Simple Mode + Pro Mode). |
| **`mastermint.exe`** | **CLI & MCP Server (Terminal)** | Run from PowerShell / Command Prompt (not a GUI window). Used for scripts, JSON automation, and AI agents (`mastermint.exe mcp serve`). |

> **Where is the CLI after installing with `MasterMint-Setup.exe`?**  
> It is saved at `%LOCALAPPDATA%\Programs\MasterMint\mastermint.exe` and automatically added to your User `PATH`, so you can open a new terminal and run `mastermint --help` from any folder.

## Workspace Architecture

| Crate | Purpose |
| :--- | :--- |
| `crates/desktop` | Native GUI `mastermint-app` (`iced 0.14`, Obsidian design system, embedded icon & SVG logo) |
| `crates/cli` | `mastermint` CLI binary & MCP stdio server |
| `crates/engine` | Core orchestrator, sniper, Artemis backrun, eligibility checks, GitHub updater |
| `crates/detection` | Drop URL parser, ABI resolver, and contract security analyzer |
| `crates/wallet` | Argon2id + AES-256-GCM encrypted vault, BIP-39/44 HD derivation, signer |
| `crates/simulator` | Transaction simulation & revert/custom-error decoder |
| `crates/rpc` | Multi-endpoint RPC pool, failover, latency benchmarking |
| `crates/storage` | Local SQLite storage (`sqlx`) |
| `crates/tx-pipeline`, `mev`, `gas-oracle`, `mempool` | Calldata encoding, EIP-1559 oracle, Flashbots/MEV bundles, RBF |
| `crates/solana-mint`, `btc-ordinals`, `seaport`, `bridge`, `radar`, `rarity`, `telegram-bot` | Multi-chain, post-mint, radar, bridge, and remote bot modules |
| `contracts/` | Supporting Solidity contracts (`BatchMinter.sol`, `Disperse.sol`) |
| `installer/` | Pure-Rust Windows installer source & build script |

## Build from Source

Requirements: **Rust `1.100.1+`** (stable, edition `2024`) and Windows SDK (`rc.exe` for embedding `.ico` resources on Windows).

```powershell
# Format, lint, and test
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude desktop

# Build optimized Release binaries (GUI + CLI)
cargo build --release --bin mastermint-app --bin mastermint

# Package Windows Installer -> dist\MasterMint-Setup.exe
powershell -ExecutionPolicy Bypass -File .\installer\build-installer.ps1
```

## CLI & MCP Examples

```powershell
# Quote EIP-1559 gas on Base Sepolia
mastermint.exe --json gas quote --chain base-sepolia

# Analyze an NFT drop URL or contract address
mastermint.exe --json detect "https://opensea.io/collection/..." --chain base

# Note: CallArg JSON uses "type":"uint" (not "uint256")
# Example: [{"type":"uint","value":"1"}]

# Start the MCP server for AI agents (30 tools over stdio JSON-RPC)
mastermint.exe mcp serve
```

## Security Notes

- Always run a **Dry-Run Simulation** before enabling **Live Broadcast**.
- Never share your 12-word mnemonic phrase or raw private keys.
- Vault data and local SQLite databases are stored locally on your machine and never transmitted.

> **Branch note:** The `legacy-web` branch archives the earlier web version. The `main` branch is exclusively the native Rust application.

## License

Released under the [MIT License](LICENSE).
