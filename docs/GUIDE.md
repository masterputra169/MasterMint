<p align="center">
  <img src="../assets/mastermint-logo.png" alt="MasterMint Logo" width="88" height="88" />
</p>

<h1 align="center">MasterMint Beginner Guide</h1>

<p align="center">
  Illustrated walkthrough for minting NFTs safely with <strong>MasterMint</strong> — zero prior bot experience required.
</p>

---

## 1. Mint Your First NFT in 4 Safe Steps (Simple Mode)

![Simple Mode 4-Step Workflow](../assets/guide-4steps.png)

1. **Prepare Wallet** — Enter your vault password to unlock (or create a new encrypted vault). Write down your 12-word recovery phrase offline and never share it with anyone.
2. **Paste Drop Link** — Paste an OpenSea, Zora, Manifold, Highlight, or Magic Eden URL (or a `0x...` contract address) and click **Auto Detect**.
3. **Dry-Run Simulate (Free)** — Choose quantity and run a free `eth_call` simulation. This confirms whether the mint will succeed **without spending gas or funds**.
4. **Mint & Verify** — Once the simulation turns green, enable Live Broadcast in **Pro → RPC & Safety**, click **Mint Now (Live)**, and open the transaction directly in the block explorer.

---

## 2. Practice for Free on Testnets First

![Testnet Zero-Risk Practice Flow](../assets/guide-testnet.png)

Before using real funds on Mainnet, test everything on **Base Sepolia** (`84532`) or **Ethereum Sepolia** (`11155111`). Testnet ETH is completely free:

- [Base Sepolia Faucet (Alchemy)](https://www.alchemy.com/faucets/base-sepolia)
- [Ethereum Sepolia Faucet (Google Cloud Web3)](https://cloud.google.com/application/web3/faucet/ethereum/sepolia)

---

## 3. Security Scores & Dry-Run vs Live

![Security Score Scale and Dry-Run vs Live](../assets/guide-safety.png)

- **SAFE (`0–24`):** No suspicious contract patterns detected. Always verify you are using the official drop URL.
- **CAUTION (`25–49`):** Manual review recommended (for example, proxy contracts or unverified ABIs).
- **HIGH RISK / CRITICAL (`50–100`):** Dangerous patterns detected (`tx.origin` checks, transfer locks, `selfdestruct`, etc.). Avoid minting blindly.
- **Dry-Run:** Free simulation (`eth_call` / `revm`), zero gas spent, decodes SeaDrop custom errors automatically.
- **Live:** Signs and broadcasts a real transaction while still enforcing `Max Price`, `Max Total Spend`, and `Max Gas` caps.

---

## 4. Simple Mode, Pro Mode & CLI / AI Agent (MCP)

![Simple Mode, Pro Mode, and CLI/MCP Overview](../assets/guide-modes.png)

Switch between **Simple** and **Pro** mode anytime in the top bar — both share the same safe pure-Rust engine.

### Desktop GUI vs CLI — Which `.exe` Is Which?

| File | Purpose | Where It Lives After Setup |
| :--- | :--- | :--- |
| **`MasterMint-Setup.exe`** | Installer (bundles both GUI + CLI) | Run once to install |
| **`mastermint-app.exe`** | **Desktop GUI** (double-click window) | `%LOCALAPPDATA%\Programs\MasterMint\mastermint-app.exe` |
| **`mastermint.exe`** | **CLI & MCP Server** (terminal only) | `%LOCALAPPDATA%\Programs\MasterMint\mastermint.exe` (added to PATH) |

### Quick CLI & MCP Examples

```powershell
# Quote EIP-1559 gas on Base Sepolia
mastermint.exe --json gas quote --chain base-sepolia

# Analyze a drop URL or contract
mastermint.exe --json detect "https://opensea.io/collection/..." --chain base

# CallArg JSON note: use "type":"uint" (not "uint256")
# [{"type":"uint","value":"1"}]

# Launch MCP Server for AI agents (30 tools over stdio JSON-RPC)
mastermint.exe mcp serve
```

---

## 5. Beginner Glossary

- **Gas & Gwei:** Network fee required to process a transaction. Higher gwei typically confirms faster.
- **SeaDrop:** OpenSea's official smart contract used by most NFT drops.
- **Allowlist / Merkle Proof:** Approved wallet list allowed to mint before the public stage.
- **Flashbots / Private RPC:** Private routing that helps protect transactions from front-running and sandwich attacks.
- **Revert:** Smart contract rejection (e.g., sold out, inactive stage, or insufficient balance). Dry-Run catches reverts for free.
