# AI Agent & CLI Automation Guide (`mastermint`)

**MasterMint** ships a dedicated headless CLI binary (`mastermint.exe` on Windows, `mastermint` on Linux/macOS) with structured **`--json`** output designed for safe orchestration by AI agents (Antigravity, Claude Code, Cursor, OpenCode, or custom scripts).

## Core Safety Model
- **Dry-Run by Default:** Commands simulate via `eth_call` / `revm` unless you explicitly pass **both** `--live` and `--yes` (and enable `allow_live_execution`).
- **Ephemeral Vault Password:** Set `MASTERMINT_VAULT_PASSWORD` only in the current shell session; never write it into prompts, files, or logs.
- **Emergency Kill Switch:** Run `mastermint kill` anytime to disarm all targets and disable live execution immediately.

## Essential Commands (JSON Mode)

### 1. Detect Contract & Audit Risk
```bash
mastermint --json detect "https://opensea.io/collection/example" --chain base
mastermint --json audit 0xCONTRACT_ADDRESS --chain base-sepolia
```

### 2. Multi-Chain RPC Presets & Benchmarking
```bash
mastermint --json rpc apply-preset --provider alchemy --api-key "$ALCHEMY_KEY"
mastermint --json rpc bench --chain base-sepolia
```

### 3. Wallet Vault, Batch Balances (`Multicall3`) & Group Disperse
```bash
mastermint --json wallet balances --chain base-sepolia
mastermint --json wallet disperse --chain base-sepolia --from 0xMASTER --to snipers --amount-wei 200000000000000 --live --yes
```

### 4. Eligibility, Dry-Run Simulation & Minting
```bash
mastermint --json eligibility --target <TARGET_UUID>
mastermint --json mint --target <TARGET_UUID> --only-eligible
# Live (requires safety policy allow_live_execution=true AND vault password env var):
mastermint --json mint --target <TARGET_UUID> --only-eligible --live --yes
```

### 5. Advanced Execution (EIP-7702, MEV Bundle Sim & Solana Stream)
```bash
# Sign EIP-7702 (MAGIC = 0x05) delegation authorization
mastermint --json eip7702 sign-auth --chain ethereum --wallet 0xDELEGATOR --delegate 0xBATCH_CONTRACT

# Build EIP-7702 Type-4 sponsored mint transaction (dry-run by default)
mastermint --json eip7702 build-type4 --chain ethereum --sponsor 0xSPONSOR --delegator 0xDELEGATOR --delegate 0xBATCH_CONTRACT --target 0xNFT --calldata 0x...

# Simulate bundle sequentially via mev_simBundle (aborts before sending if any tx reverts)
mastermint --json mev sim-bundle --chain ethereum --txs 0xRAW_TX_1,0xRAW_TX_2

# Generate Yellowstone Geyser gRPC & enhanced WS stream payloads for Solana
mastermint --json solana stream-info --ws-url "wss://mainnet.helius-rpc.com/?api-key=$HELIUS_KEY" --account <CANDY_MACHINE_PUBKEY>
```

### 6. Transaction Tracking & Emergency Stop
```bash
mastermint --json tx status 0xTX_HASH --chain base-sepolia
mastermint --json pnl --csv portfolio-pnl.csv
mastermint --json kill
```

## Integrating with AI Agents (Example Instruction Snippet)
Add the snippet below to your agent instructions (`AGENTS.md` / `.cursorrules`):
```markdown
When operating MasterMint:
1. Always invoke `mastermint --json ...` (never omit `--json`).
2. Always run `audit`, `eligibility`, and dry-run `mint` before proposing `--live --yes`.
3. Never read, print, or store `MASTERMINT_VAULT_PASSWORD` or private keys in files or messages.
4. On any unexpected error or stuck state, run `mastermint --json kill`.
```
