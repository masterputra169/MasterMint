# Security Policy

MasterMint manages cryptocurrency signing keys and can broadcast live on-chain transactions. Please read these safeguards before using MasterMint with real funds.

## Built-In Security Safeguards
- **Encrypted Wallet Vault**: Private keys and BIP-39 mnemonics are encrypted at rest using **Argon2id** key derivation and **AES-256-GCM** authenticated encryption (`crates/wallet/src/vault.rs`). Keys are never stored in plaintext.
- **Memory Zeroization**: Decrypted key material and derived secrets are wrapped in `zeroize::Zeroizing` / `secrecy::SecretString` and wiped when locking the vault or closing the app.
- **Optional OS Keyring**: Saving the vault password is **opt-in** and uses the OS credential store (Windows Credential Manager / macOS Keychain / Linux Secret Service) under `io.mastermint.vault`. You can remove it at any time via **Forget Saved**.
- **Dry-Run Safe by Default**: `allow_live_execution` defaults to `false`. Both the GUI and CLI require explicit opt-in (`--live --yes` in CLI) before broadcasting transactions, and pre-flight simulation + spend/gas caps guard every execution.
- **Unsigned Windows Binaries & Verification**: Release binaries are built directly from this repository by GitHub Actions (`.github/workflows/release.yml`). Because open-source builds are not yet Authenticode-signed, Windows SmartScreen may show a warning. Always verify downloads against `SHA256SUMS.txt` attached to each GitHub Release, or compile from source with `cargo build --release`.

## Best Practices
1. Always test new contracts and workflows on a **Testnet** (e.g., Sepolia or Base Sepolia) first.
2. Never use your main cold-storage wallet inside an automated minting bot — generate dedicated **burner/sniper wallets** and sweep assets back to a cold vault.
3. Never paste your vault password or private keys into chat prompts, scripts, or public issues.
4. Use the CLI `mastermint kill` command as an emergency kill switch to disarm all targets and disable live execution immediately.

## Reporting a Vulnerability
If you discover a security issue, please report it privately to the repository maintainer via GitHub Security Advisories instead of opening a public issue.
