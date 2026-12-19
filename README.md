<p align="center">
  <img src="assets/mastermint-logo.png" alt="MasterMint Logo" width="128" height="128" />
</p>

<h1 align="center">MasterMint</h1>

<p align="center">
  Aplikasi desktop native <strong>100% pure Rust</strong> untuk analisis kontrak, simulasi aman (<em>Dry-Run</em>), dan minting NFT multi-chain (<strong>EVM · Solana · Bitcoin Ordinals</strong>) — lengkap dengan <strong>CLI</strong> dan <strong>MCP Server</strong> untuk AI Agent.
</p>

---

## Fitur Utama

- **Dual Mode UI (Desktop App — `iced 0.14`)**
  - **Mode Simpel (Default untuk Pemula):** Wizard 4 langkah berbahasa Indonesia — *Siapkan Dompet → Tempel Link/Alamat NFT → Tes Simulasi Gratis (Dry-Run) → Mint Sekarang*.
  - **Mode Pro (8 Tab Lengkap):** Dashboard, Analyzer, Tasks & Sniper, Solana & BTC, Post-Mint & Flip, Wallet Vault, RPC & Safety, Console & Txs.
  - **Panduan & Tutorial Terintegrasi:** Panduan pemula, link faucet testnet gratis, arti label keamanan kontrak, contoh CLI/MCP, dan glosarium.
  - **Cek Update GitHub:** Terhubung langsung ke GitHub Releases (`masterputra169/MasterMint`).
- **Keamanan & Pre-flight Simulation**
  - Simulasi transaksi (`eth_call` / `revm`) + decoding custom error SeaDrop sebelum broadcast live.
  - Audit otomatis kontrak (skor risiko `0–100`: `SAFE`, `CAUTION`, `HIGH_RISK`, `CRITICAL`).
  - Guardrail `SafetyLimits` (`max_price_wei`, `max_total_spend_wei`, `max_fee_gwei`, `require_simulation`, `allow_live_execution`) + Emergency Kill Switch.
  - Vault multi-wallet terenkripsi (**Argon2id + AES-256-GCM**) dengan HD BIP-39/44.
- **Multi-Chain & Post-Mint**
  - **EVM:** Ethereum, Base, Arbitrum, BNB Chain, Robinhood, Monad, Sepolia/Base Sepolia testnet, + Custom Chain CRUD.
  - **Solana:** Candy Machine & Jito bundle.
  - **Bitcoin:** Ordinals, BRC-20, & Runes.
  - **Analyzer & Deteksi Drop:** OpenSea SeaDrop v1/v2, Zora, Manifold, Highlight, Magic Eden, Thirdweb, Sourcify, Blockscout, Etherscan v2.
  - **Post-Mint & Otomasi:** Seaport 1.6 auto-list, NFT sweep/consolidate, Reveal & Rarity tracker, Relay cross-chain bridge, Telegram Remote Bot & Discord webhook.
- **CLI & AI Agent (MCP)**
  - `mastermint.exe` menyediakan kontrol penuh lewat terminal JSON dan **30 MCP tools** via stdio JSON-RPC (`mastermint mcp serve`).

## Arsitektur Workspace

| Crate | Fungsi |
| :--- | :--- |
| `crates/desktop` | GUI native `mastermint-app` (`iced 0.14`, Obsidian theme, logo & Windows icon) |
| `crates/cli` | Binary `mastermint` CLI + MCP server |
| `crates/engine` | Orkestrator inti, sniper, Artemis backrun, eligibility, GitHub updater |
| `crates/detection` | Parser URL drop, ABI resolver, dan scanner keamanan kontrak |
| `crates/wallet` | Vault Argon2id + AES-256-GCM, HD derivation, signer |
| `crates/simulator` | Simulasi transaksi & decoding revert reason |
| `crates/rpc` | Multi-endpoint RPC pool, failover, latency benchmarking |
| `crates/storage` | Penyimpanan lokal SQLite (`sqlx`) |
| `crates/tx-pipeline`, `mev`, `gas-oracle`, `mempool` | Calldata encoding, EIP-1559 gas oracle, Flashbots/MEV bundle, RBF |
| `crates/solana-mint`, `btc-ordinals`, `seaport`, `bridge`, `radar`, `rarity`, `telegram-bot` | Modul ekosistem multi-chain & post-mint |
| `contracts/` | Smart contract pendukung (`BatchMinter.sol`) |
| `installer/` | Script & sumber installer Windows 100% pure Rust |

## Cara Build dari Source

Prasyarat: **Rust stable** (edition 2024) dan Windows SDK (`rc.exe` untuk embedding ikon Windows `.ico`).

```powershell
# Jalankan pengecekan & unit test
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude desktop

# Build Release (GUI + CLI)
cargo build --release --bin mastermint-app --bin mastermint

# Package Windows Installer (menghasilkan dist\MasterMint-Setup.exe)
powershell -ExecutionPolicy Bypass -File .\installer\build-installer.ps1
```

## Contoh Pemakaian CLI & MCP

```powershell
# Cek gas di Base Sepolia
mastermint.exe --json gas quote --chain base-sepolia

# Jalankan analisis kontrak/link NFT
mastermint.exe --json detect "https://opensea.io/collection/..." --chain base

# Catatan format argumen CallArg JSON: gunakan "type":"uint" (bukan "uint256")
# [{"type":"uint","value":"1"}]

# Jalankan MCP server untuk AI Agent
mastermint.exe mcp serve
```

> **Catatan:** Branch `legacy-web` menyimpan arsip versi web sebelumnya. Branch `main` berfokus penuh pada aplikasi native Rust.
