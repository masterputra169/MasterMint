# Changelog

All notable changes to **MasterMint** are documented in this file.

## [0.2.5] - 2026-12-23

### Added
- **All 3 OpenSea Auto-Whitelist Detection Methods (No Allowlist File Needed)**:
  1. **Headless Auto-SIWE (`read:eligibility`)**: Local EIP-191 signing from Vault (`POST /api/v2/auth/siwe/nonce` → sign → `POST /api/v2/auth/siwe/verify` → `GET /api/v2/drops/{slug}/eligibility`) with RAM-only session caching to inspect **all stages including upcoming `Team` / `GTD` / `FCFS` / `Public`**.
  2. **On-Chain SeaDrop `AllowListUpdated` → IPFS Auto-Fetch**: Queries `eth_getLogs` for `AllowListUpdated(address,bytes32,bytes32,string[],string)`, decodes `allowListURI`, resolves `ipfs://` gateways, and matches vault wallets automatically.
  3. **Read-Only `POST /api/v2/drops/{slug}/mint` Probe**: Seamless fallback when Vault is locked or SIWE is unavailable.
- **1-Click "Get Free Key" Button**: Generates & saves an instant free-tier OpenSea API key (`POST /api/v2/auth/keys`, valid 7 days) directly in **RPC & Safety**.
- **Inline Vault Wallet Eligibility Panel in Analyzer**: Auto-checks all Vault wallets when analyzing an OpenSea drop and shows **`Eligible with X/Y wallet(s)`** + per-stage status and source method (`SIWE` / `IPFS` / `Mint Probe`).
- **Delete Wallet Feature**: Safe 2-step `Delete → Confirm / Cancel` on every Vault wallet card (auto-persists to encrypted Vault file + SQLite, including OS keyring auto-unlock sessions) + CLI `mastermint wallet delete <ADDRESS>`.
- **Select Wallet for Mint**: Dropdown wallet picker (**single wallet** or **All Vault Wallets**) in **Simple Mode Step 1**, plus multi-wallet toggle chips (**All**, **Clear**, per-wallet `✓`) in **Tasks & Sniper** wired into `CreateTask`, `Dry-Run`, `Live Mint`, `Snipe`, and `Timer`.

### Fixed
- Fixed GUI `CreateTask`, `SimpleRunMint`, and `SimpleScheduleMint` always passing `source_url: None`, which previously prevented OpenSea eligibility checks from triggering on GUI-created tasks.
- Fixed `SelectStageIntoTask` overwriting the selected stage's `start_time` with the earliest detected stage.

## [0.2.4] - 2026-12-22

### Added
- **Universal Clock-Time Scheduled Mint Timer (All Platforms)**: Schedule auto-firing mints by human-readable clock time (`2026-12-23 02:30:00`, `02:30:00`, `+1m`, `+10s`, RFC 3339, or Unix timestamp) across **OpenSea SeaDrop, Zora, Manifold, Thirdweb, Highlight, Magic Eden, and generic contracts**.
- **Shared Time Parser & Formatter (`crates/core`)**: Added `parse_schedule_time_ms()`, `parse_schedule_time_local_ms()`, `format_local_datetime()`, `local_tz_label()`, and `format_countdown_ms()` with full unit tests.
- **Pre-Signed Precision Scheduler (`crates/engine`)**: Added `ScheduledMintOptions` and `schedule_mint_at_time()`, upgrading `TriggerMode::Timestamp` to warm RPC sockets 5s early, pre-sign EIP-1559 raw transactions in RAM (`lead_ms`, default `3000ms`), and fire with `1ms` adaptive precision sleep + optional `offset_ms`.
- **CLI Clock-Time Scheduling**: Added `--at`, `--lead-ms`, and `--offset-ms` to `mastermint snipe` and `--trigger-at` to `mastermint target create`.
- **GUI Live Countdowns & Quick Presets (`mastermint-app`)**:
  - **Analyzer**: `Load into Tasks & Sniper` and `Select Phase` now auto-fill `"Clock Timer"` in local timezone whenever an upcoming `start_time` is detected on any platform.
  - **Tasks & Sniper**: Quick presets (`+10s`, `+1m`, `+5m`, `Stage Time`), `Lead ms`, `Offset ms`, live ticking countdown pills on every task card, and `Timer Dry-Run` / `Timer Live` / `Cancel Timer` controls.
  - **Simple Mode Step 4**: Optional **Schedule by Clock Time (All Platforms)** card with auto-filled stage time, live countdown badge, and `Cancel Timer`.

## [0.2.3] - 2026-12-21

### Fixed
- Added **Robinhood Chain Mainnet (`4663`, `robinhood-mainnet.g.alchemy.com`)** and **Robinhood Chain Testnet (`46630`, `robinhood-testnet.g.alchemy.com`)** HTTP + WSS endpoints to the 1-click **Alchemy** multi-chain RPC preset (total 23 chains).

## [0.2.2] - 2026-12-21

### Added
- **Auto-Check OpenSea Drop Eligibility (No Allowlist File Needed)**: Added `parse_opensea_drop_eligibility()` and `fetch_opensea_drop_eligibility()` (`GET /api/v2/drops/{slug}/eligibility` when `OPENSEA_WALLET_TOKEN` is set, plus read-only `POST /api/v2/drops/{slug}/mint` stage probe with `OPENSEA_API_KEY`). Automatically wired into `check_wallet_eligibility_with_options()`.
- **`Multicall3` Batch Balances in Eligibility Checker**: Multi-wallet eligibility checks now batch balance lookups in a single `eth_call`.

## [0.2.1] - 2026-12-21

### Added
- **Full Named OpenSea Drop Stages (`Team`, `GTD`, `FCFS`, `Public`)**: When analyzing an OpenSea drop URL with an OpenSea API Key configured, MasterMint now parses the full `stages[]` schedule from `/api/v2/drops/{slug}` (ISO-8601 & unix timestamps, `FREE` / wei / decimal prices, wallet limits, and exact stage names) instead of collapsing all off-chain allowlists into a single generic `SeaDrop Server-Signed Stage`.
- Clear analyzer warning when an OpenSea collection has server-signed stages and no OpenSea API Key is configured.

### Fixed
- Fixed `infer_chain_id_from_url()` mapping `"monad"` mainnet to testnet (`10143`) — now accurately separates `monad` (`143`) vs `monad-testnet` (`10143`).
- Added missing `robinhood` (`4663`), `robinhood-testnet` (`46630`), and `optimism-sepolia` (`11155420`) mappings to `infer_chain_id_from_url()` and `blockscout_base_url_for_chain()` (plus `arbitrum-sepolia` `421614` & `scroll-sepolia` `534351`).

## [0.2.0] - 2026-12-21

### Added
- **Live Solana Enhanced WS Stream Runner (GUI)**: Start/stop real-time `slotSubscribe`, `accountSubscribe`, and `logsSubscribe` streams directly inside **Solana & BTC**, displaying live slot numbers, event count, and microsecond latency without blocking the UI.
- **In-App Verified Update Downloader (`SHA256SUMS.txt`)**: Clicking **Download & Verify SHA-256** downloads `MasterMint-Setup.exe` from GitHub Releases and refuses to save the file if its SHA-256 checksum fails verification.
- **OS Credential Manager Storage for RPC API Keys**: Saved RPC provider keys (`Alchemy`, `Infura`, `dRPC`, `Helius`) are now persisted encrypted inside the OS keyring (`io.mastermint.rpc`).
- **Multi-Platform CLI Releases**: Added Linux (`x64`) and macOS (`arm64`) `mastermint` CLI archives to GitHub Actions releases.
- **AI Agent & CLI Guide**: Added [`docs/MCP.md`](docs/MCP.md) with structured `--json` automation recipes.
- **Dynamic Public Badges**: Updated `README.md` with live release, download, CI status, and star badges.

### Security
- Masked API keys (`••••••••`) inside displayed RPC pool URLs (`mask_rpc_url`).
- Added MIT `LICENSE`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, and GitHub Issue templates.

## [0.1.2] - 2026-12-21

### Fixed
- **Per-Provider RPC API Key Isolation & Persistence**: Each 1-click RPC provider (`Alchemy`, `Infura`, `dRPC`, `Helius`) now saves and loads its own API key separately in `AppSettings::rpc_provider_keys`. Switching providers (e.g., `Alchemy` → `dRPC`) clears/swaps the input so one provider's key is never shown under another provider.

### Added
- Provider status pills (`✓` when configured), **Show/Hide** eye button, **Update Key**, and **Remove** actions inside **Quick-Configure RPC Provider**.
- Automatic key backfill from existing `v0.1.1` preset RPC URLs on app load.

## [0.1.1] - 2026-12-20

### Added
- **EIP-7702 Gas Sponsorship & Atomic Batch Mint (Type-4 `0x04`)**:
  - `wallet::eip7702` authorization signing (`MAGIC = 0x05`), `execute((address,uint256,bytes)[])` batch calldata encoding, and Type-4 signed envelope support.
  - CLI commands: `mastermint eip7702 sign-auth`, `mastermint eip7702 build-type4`.
  - GUI panel in **Tasks & Sniper → Advanced Execution**.
- **Sequential Bundle Simulation & Multi-Builder MEV**:
  - Shared-state `revm` sequential simulator (`simulate_sequential_local_revm`) catching mid-bundle reverts (e.g., sold-out mid-batch).
  - `mev_simBundle` + `eth_callBundle` fallback and Flashbots + Titan + Beaverbuild multi-builder fan-out (`simulate_and_send_bundle_all`).
  - CLI command: `mastermint mev sim-bundle`.
  - GUI controls in **Tasks & Sniper → Advanced Execution**.
- **Solana Ultra-Low-Latency Streaming (`solana_mint::geyser`)**:
  - Pure-Rust, zero-`protoc` enhanced WebSocket streamer (`slotSubscribe`, `accountSubscribe`, `logsSubscribe`) with auto-reconnect and microsecond timing.
  - Yellowstone Geyser gRPC filter payload builder (`build_yellowstone_subscribe_json`).
  - CLI command: `mastermint solana stream-info`.
  - GUI config/payload generator in **Solana & BTC**.
- **Multi-Chain RPC Upgrade**:
  - Live-verified public failover backups (`dRPC Public`, `PublicNode`, `BlastAPI Public`).
  - 1-click **Quick-Configure RPC Provider** (`Alchemy`, `Infura`, `dRPC`, `Helius`) setting Priority-1 HTTP + WSS endpoints across supported chains.
  - CLI command: `mastermint rpc apply-preset`.
- **Performance & UX**:
  - `Multicall3` batch balance reads (`getEthBalance`) with parallel `JoinSet` fallback.
  - Real-time **Live Sync** transaction polling with automatic `Confirmed` / `Failed` status updates and RBF controls shown only for `Pending` transactions.
  - **NFT Preview** card for confirmed mint transactions (automatic ERC-721/1155 contract resolution via receipt `Transfer` logs, SVG & raster image support, traits, explorer links).
  - Global **`Mainnet | Testnet`** segmented switcher in both Simple and Pro Mode top bars.
  - Redesigned **Blockchain Networks** card with segmented `All | Mainnet | Testnet` filter, dedicated custom network form, and 1-click `Use` button.
  - Optional **Remember Password** via Windows Credential Manager (`io.mastermint.vault`) with auto-unlock and `Forget Saved`.
  - **11 additional default testnets** (BNB Testnet, Holesky, Hoodi, Polygon Amoy, Avalanche Fuji, Linea Sepolia, Scroll Sepolia, Blast Sepolia, Zora Sepolia, Solana Devnet, Bitcoin Testnet).
  - **Official Testnet Faucet** button in Simple Mode Step 1 when balance is zero.
  - **Export CSV** button in **Console & Txs**.
  - **Auto-Sweep** post-mint rule triggered automatically on confirmed transactions (dry-run safe unless live execution is enabled and vault is unlocked).
  - **GitHub Actions CI/CD Release Pipeline** (`.github/workflows/release.yml`) with `SHA256SUMS.txt` checksum generation.

### Fixed
- Chain-accurate block explorer URLs (`Base Sepolia` always opens `sepolia.basescan.org` instead of falling back to `etherscan.io`), plus automatic DB backfill for existing installations.
- CLI `mastermint wallet disperse --to <group>` now properly resolves wallet group names and excludes the sender address.

## [0.1.0] - 2026-12-19
- Initial full-Rust native Windows desktop suite (`mastermint-app.exe`), CLI (`mastermint.exe`), and standalone installer (`MasterMint-Setup.exe`).
- Upgraded to Rust `1.100.1` (Edition 2024), Thin LTO release profile, and HFT pre-signed snipe pipeline.
