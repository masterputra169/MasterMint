use std::collections::BTreeMap;
use std::path::Path;

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use argon2::{Algorithm, Argon2, Params, Version};
use bip39::{Language, Mnemonic};
use hmac::{Hmac, Mac};
use k256::{NonZeroScalar, PublicKey, Scalar, elliptic_curve::PrimeField};
use rand::RngCore;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use zeroize::{Zeroize, Zeroizing};

use crate::{Keystore, KeystoreWallet, Signer, WalletError, WalletResult};

const VAULT_VERSION: u32 = 1;
const KEYRING_SERVICE: &str = "io.mastermint.vault";
const KEYRING_USER: &str = "master-password";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultEntryMeta {
    pub address: String,
    pub label: String,
    pub group: String,
    pub derivation_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlaintextVaultEntry {
    address: String,
    label: String,
    group: String,
    derivation_path: Option<String>,
    private_key_hex: String,
}

impl Zeroize for PlaintextVaultEntry {
    fn zeroize(&mut self) {
        self.private_key_hex.zeroize();
    }
}

impl Drop for PlaintextVaultEntry {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlaintextVaultPayload {
    entries: Vec<PlaintextVaultEntry>,
}

/// On-disk encrypted vault format (Argon2id + AES-256-GCM).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedVaultFile {
    pub version: u32,
    pub kdf: String,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub ciphertext_hex: String,
}

/// In-memory unlocked multi-wallet vault. Private keys are zeroized on drop.
pub struct Vault {
    entries: BTreeMap<String, UnlockedWallet>,
}

struct UnlockedWallet {
    meta: VaultEntryMeta,
    private_key: Zeroizing<[u8; 32]>,
}

impl Default for Vault {
    fn default() -> Self {
        Self::new()
    }
}

impl Vault {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove a wallet by address from the unlocked vault.
    /// Its private key bytes are automatically zeroized on drop.
    pub fn remove_wallet(&mut self, address: &str) -> Option<VaultEntryMeta> {
        self.entries
            .remove(&address.trim().to_ascii_lowercase())
            .map(|entry| entry.meta)
    }

    /// Add a wallet from a 32-byte private key.
    pub fn add_private_key(
        &mut self,
        private_key: [u8; 32],
        label: impl Into<String>,
        group: impl Into<String>,
        derivation_path: Option<String>,
    ) -> WalletResult<VaultEntryMeta> {
        let key = Zeroizing::new(private_key);
        let signer = Signer::from_private_key(&key, 1)?;
        let address = signer.address().to_ascii_lowercase();
        let meta = VaultEntryMeta {
            address: address.clone(),
            label: label.into(),
            group: group.into(),
            derivation_path,
        };
        self.entries.insert(
            address,
            UnlockedWallet {
                meta: meta.clone(),
                private_key: key,
            },
        );
        Ok(meta)
    }

    /// Import a wallet from a hex-encoded private key (with or without `0x`).
    pub fn import_private_key_hex(
        &mut self,
        hex_key: &str,
        label: impl Into<String>,
        group: impl Into<String>,
    ) -> WalletResult<VaultEntryMeta> {
        let trimmed = hex_key
            .trim()
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        let bytes = Zeroizing::new(
            hex::decode(trimmed)
                .map_err(|e| WalletError::InvalidPrivateKey(format!("invalid hex key: {e}")))?,
        );
        if bytes.len() != 32 {
            return Err(WalletError::InvalidPrivateKey(format!(
                "expected 32-byte private key, got {} bytes",
                bytes.len()
            )));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        self.add_private_key(arr, label, group, None)
    }

    /// Import a wallet from a Web3 Secret Storage V3 keystore JSON (supports both `scrypt` and `pbkdf2`).
    pub fn import_keystore_json(
        &mut self,
        keystore_json: &str,
        keystore_password: &str,
        label: impl Into<String>,
        group: impl Into<String>,
    ) -> WalletResult<VaultEntryMeta> {
        let ks: Keystore = serde_json::from_str(keystore_json)
            .map_err(|e| WalletError::InvalidFormat(format!("invalid keystore json: {e}")))?;
        let loaded = KeystoreWallet::load_from_keystore(&ks, keystore_password, 1)?;
        let signer = loaded.signer()?;
        let mut key_bytes = [0u8; 32];
        key_bytes.copy_from_slice(signer.signing_key.to_bytes().as_slice());
        self.add_private_key(key_bytes, label, group, None)
    }

    /// Generate a fresh random wallet.
    pub fn generate_random(
        &mut self,
        label: impl Into<String>,
        group: impl Into<String>,
    ) -> WalletResult<VaultEntryMeta> {
        let mut key = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        self.add_private_key(key, label, group, None)
    }

    /// Derive and add `count` HD wallets from a BIP-39 mnemonic (`m/44'/60'/0'/0/{start + i}`).
    pub fn import_mnemonic(
        &mut self,
        mnemonic: &str,
        start_index: u32,
        count: u32,
        label_prefix: &str,
        group: &str,
    ) -> WalletResult<Vec<VaultEntryMeta>> {
        let derived = derive_hd_wallets(mnemonic, start_index, count)?;
        let mut added = Vec::with_capacity(derived.len());
        for w in derived {
            let label = format!("{label_prefix} #{}", w.index);
            let meta = self.add_private_key(
                *w.private_key,
                label,
                group,
                Some(w.derivation_path.clone()),
            )?;
            added.push(meta);
        }
        Ok(added)
    }

    pub fn remove(&mut self, address: &str) -> bool {
        self.entries.remove(&address.to_ascii_lowercase()).is_some()
    }

    pub fn list(&self) -> Vec<VaultEntryMeta> {
        self.entries.values().map(|w| w.meta.clone()).collect()
    }

    pub fn list_by_group(&self, group: &str) -> Vec<VaultEntryMeta> {
        self.entries
            .values()
            .filter(|w| w.meta.group.eq_ignore_ascii_case(group))
            .map(|w| w.meta.clone())
            .collect()
    }

    pub fn signer_for(&self, address: &str, chain_id: u64) -> WalletResult<Signer> {
        let entry = self
            .entries
            .get(&address.to_ascii_lowercase())
            .ok_or_else(|| WalletError::DecryptFailed(format!("wallet not found: {address}")))?;
        Signer::from_private_key(&entry.private_key, chain_id)
    }

    /// Export a single wallet's `0x`-prefixed private key hex inside a `Zeroizing` buffer.
    pub fn export_private_key_hex(&self, address: &str) -> WalletResult<Zeroizing<String>> {
        let entry = self
            .entries
            .get(&address.to_ascii_lowercase())
            .ok_or_else(|| WalletError::DecryptFailed(format!("wallet not found: {address}")))?;
        Ok(Zeroizing::new(format!(
            "0x{}",
            hex::encode(&entry.private_key)
        )))
    }

    pub fn signers_for_group(&self, group: &str, chain_id: u64) -> WalletResult<Vec<Signer>> {
        let mut out = Vec::new();
        for w in self
            .entries
            .values()
            .filter(|w| w.meta.group.eq_ignore_ascii_case(group))
        {
            out.push(Signer::from_private_key(&w.private_key, chain_id)?);
        }
        Ok(out)
    }

    pub fn all_signers(&self, chain_id: u64) -> WalletResult<Vec<Signer>> {
        self.entries
            .values()
            .map(|w| Signer::from_private_key(&w.private_key, chain_id))
            .collect()
    }

    /// Encrypt the vault using Argon2id + AES-256-GCM.
    pub fn encrypt(&self, password: &SecretString) -> WalletResult<EncryptedVaultFile> {
        let mut salt = [0u8; 16];
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce_bytes);

        let key = derive_vault_key(password.expose_secret(), &salt)?;
        let cipher = Aes256Gcm::new_from_slice(&*key)
            .map_err(|e| WalletError::DecryptFailed(format!("aes-gcm init failed: {e}")))?;

        let payload = PlaintextVaultPayload {
            entries: self
                .entries
                .values()
                .map(|w| PlaintextVaultEntry {
                    address: w.meta.address.clone(),
                    label: w.meta.label.clone(),
                    group: w.meta.group.clone(),
                    derivation_path: w.meta.derivation_path.clone(),
                    private_key_hex: hex::encode(*w.private_key),
                })
                .collect(),
        };

        let plaintext = Zeroizing::new(
            serde_json::to_vec(&payload)
                .map_err(|e| WalletError::InvalidFormat(format!("serialize vault failed: {e}")))?,
        );
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_slice())
            .map_err(|e| WalletError::DecryptFailed(format!("vault encryption failed: {e}")))?;

        Ok(EncryptedVaultFile {
            version: VAULT_VERSION,
            kdf: "argon2id".to_string(),
            salt_hex: hex::encode(salt),
            nonce_hex: hex::encode(nonce_bytes),
            ciphertext_hex: hex::encode(ciphertext),
        })
    }

    /// Decrypt an encrypted vault file.
    pub fn decrypt(file: &EncryptedVaultFile, password: &SecretString) -> WalletResult<Self> {
        if file.version != VAULT_VERSION {
            return Err(WalletError::InvalidFormat(format!(
                "unsupported vault version: {}",
                file.version
            )));
        }
        let salt = hex::decode(&file.salt_hex)
            .map_err(|e| WalletError::DecryptFailed(format!("invalid salt hex: {e}")))?;
        let nonce_bytes = hex::decode(&file.nonce_hex)
            .map_err(|e| WalletError::DecryptFailed(format!("invalid nonce hex: {e}")))?;
        let ciphertext = hex::decode(&file.ciphertext_hex)
            .map_err(|e| WalletError::DecryptFailed(format!("invalid ciphertext hex: {e}")))?;
        if nonce_bytes.len() != 12 {
            return Err(WalletError::InvalidFormat(
                "invalid AES-GCM nonce length".into(),
            ));
        }

        let key = derive_vault_key(password.expose_secret(), &salt)?;
        let cipher = Aes256Gcm::new_from_slice(&*key)
            .map_err(|e| WalletError::DecryptFailed(format!("aes-gcm init failed: {e}")))?;

        let plaintext = Zeroizing::new(
            cipher
                .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_slice())
                .map_err(|_| {
                    WalletError::DecryptFailed("wrong vault password or corrupted vault".into())
                })?,
        );

        let payload: PlaintextVaultPayload = serde_json::from_slice(&plaintext)
            .map_err(|e| WalletError::InvalidFormat(format!("invalid vault payload: {e}")))?;

        let mut vault = Self::new();
        for entry in payload.entries {
            let mut key_arr = [0u8; 32];
            let raw = Zeroizing::new(
                hex::decode(&entry.private_key_hex)
                    .map_err(|e| WalletError::InvalidPrivateKey(e.to_string()))?,
            );
            if raw.len() != 32 {
                return Err(WalletError::InvalidPrivateKey(
                    "corrupt key length in vault".into(),
                ));
            }
            key_arr.copy_from_slice(&raw);
            vault.add_private_key(
                key_arr,
                entry.label.clone(),
                entry.group.clone(),
                entry.derivation_path.clone(),
            )?;
        }
        Ok(vault)
    }

    pub fn save_to_path(&self, path: &Path, password: &SecretString) -> WalletResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| WalletError::DecryptFailed(format!("create vault dir failed: {e}")))?;
        }
        let encrypted = self.encrypt(password)?;
        let json = serde_json::to_string_pretty(&encrypted)
            .map_err(|e| WalletError::InvalidFormat(e.to_string()))?;
        std::fs::write(path, json)
            .map_err(|e| WalletError::DecryptFailed(format!("write vault failed: {e}")))?;
        Ok(())
    }

    pub fn load_from_path(path: &Path, password: &SecretString) -> WalletResult<Self> {
        let json = std::fs::read_to_string(path)
            .map_err(|e| WalletError::DecryptFailed(format!("read vault failed: {e}")))?;
        let file: EncryptedVaultFile = serde_json::from_str(&json)
            .map_err(|e| WalletError::InvalidFormat(format!("parse vault json: {e}")))?;
        Self::decrypt(&file, password)
    }
}

fn derive_vault_key(password: &str, salt: &[u8]) -> WalletResult<Zeroizing<[u8; 32]>> {
    let params = Params::new(19 * 1024, 2, 1, Some(32))
        .map_err(|e| WalletError::DecryptFailed(format!("argon2 params: {e}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|e| WalletError::DecryptFailed(format!("argon2 failed: {e}")))?;
    Ok(key)
}

/// Optional OS Credential Manager (Windows Credential Manager / macOS Keychain / Linux Secret Service) helper.
pub fn store_vault_password_in_keyring(password: &str) -> WalletResult<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    entry
        .set_password(password)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring save: {e}")))
}

pub fn load_vault_password_from_keyring() -> WalletResult<Option<SecretString>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    match entry.get_password() {
        Ok(pw) => Ok(Some(SecretString::from(pw))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(WalletError::DecryptFailed(format!("keyring read: {e}"))),
    }
}

pub fn delete_vault_password_from_keyring() -> WalletResult<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(WalletError::DecryptFailed(format!("keyring delete: {e}"))),
    }
}

const RPC_KEYRING_SERVICE: &str = "io.mastermint.rpc";

/// Stores an RPC provider API key in the OS Credential Manager under `io.mastermint.rpc`.
pub fn store_rpc_key_in_keyring(provider_slug: &str, api_key: &str) -> WalletResult<()> {
    let user = provider_slug.trim().to_ascii_lowercase();
    let entry = keyring::Entry::new(RPC_KEYRING_SERVICE, &user)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    entry
        .set_password(api_key.trim())
        .map_err(|e| WalletError::DecryptFailed(format!("keyring save: {e}")))
}

/// Loads an RPC provider API key from the OS Credential Manager if present.
pub fn load_rpc_key_from_keyring(provider_slug: &str) -> WalletResult<Option<SecretString>> {
    let user = provider_slug.trim().to_ascii_lowercase();
    let entry = keyring::Entry::new(RPC_KEYRING_SERVICE, &user)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    match entry.get_password() {
        Ok(val) => Ok(Some(SecretString::from(val))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(WalletError::DecryptFailed(format!("keyring read: {e}"))),
    }
}

/// Deletes an RPC provider API key from the OS Credential Manager if present.
pub fn delete_rpc_key_from_keyring(provider_slug: &str) -> WalletResult<()> {
    let user = provider_slug.trim().to_ascii_lowercase();
    let entry = keyring::Entry::new(RPC_KEYRING_SERVICE, &user)
        .map_err(|e| WalletError::DecryptFailed(format!("keyring init: {e}")))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(WalletError::DecryptFailed(format!("keyring delete: {e}"))),
    }
}

// ---- BIP-39 / BIP-44 HD Wallet Derivation (m/44'/60'/0'/0/{index}) ----

pub struct DerivedWallet {
    pub index: u32,
    pub derivation_path: String,
    pub address: String,
    pub private_key: Zeroizing<[u8; 32]>,
}

/// Generate a new random BIP-39 mnemonic phrase (12 or 24 words).
pub fn generate_mnemonic(word_count: usize) -> WalletResult<String> {
    let entropy_bytes = match word_count {
        12 => 16,
        24 => 32,
        _ => {
            return Err(WalletError::InvalidFormat(
                "word_count must be 12 or 24".into(),
            ));
        }
    };
    let mut entropy = Zeroizing::new(vec![0u8; entropy_bytes]);
    rand::thread_rng().fill_bytes(&mut entropy);
    let mnemonic = Mnemonic::from_entropy_in(Language::English, &entropy)
        .map_err(|e| WalletError::InvalidFormat(format!("mnemonic generation failed: {e}")))?;
    Ok(mnemonic.to_string())
}

/// Derive Ethereum BIP-44 wallets (`m/44'/60'/0'/0/{index}`) from a BIP-39 mnemonic.
pub fn derive_hd_wallets(
    mnemonic_phrase: &str,
    start_index: u32,
    count: u32,
) -> WalletResult<Vec<DerivedWallet>> {
    let mnemonic = Mnemonic::parse_in_normalized(Language::English, mnemonic_phrase.trim())
        .map_err(|e| WalletError::InvalidFormat(format!("invalid BIP-39 mnemonic: {e}")))?;
    let seed = Zeroizing::new(mnemonic.to_seed(""));

    // BIP-32 master key: HMAC-SHA512(key="Bitcoin seed", data=seed)
    let (mut key, mut chain_code) = bip32_master(&*seed)?;

    // Standard Ethereum derivation path: m/44'/60'/0'/0
    const HARDENED: u32 = 0x8000_0000;
    for child in [44 | HARDENED, 60 | HARDENED, HARDENED, 0] {
        let (next_key, next_cc) = bip32_ckd_priv(&key, &chain_code, child)?;
        key = next_key;
        chain_code = next_cc;
    }

    let mut out = Vec::with_capacity(count as usize);
    for offset in 0..count {
        let index = start_index.saturating_add(offset);
        let (child_key, _) = bip32_ckd_priv(&key, &chain_code, index)?;
        let signer = Signer::from_private_key(&child_key, 1)?;
        out.push(DerivedWallet {
            index,
            derivation_path: format!("m/44'/60'/0'/0/{index}"),
            address: signer.address().to_string(),
            private_key: child_key,
        });
    }
    Ok(out)
}

type HmacSha512 = Hmac<Sha512>;
type KeyAndChainCode = (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>);

fn bip32_master(seed: &[u8]) -> WalletResult<KeyAndChainCode> {
    let mut mac = <HmacSha512 as Mac>::new_from_slice(b"Bitcoin seed")
        .map_err(|e| WalletError::InvalidPrivateKey(e.to_string()))?;
    mac.update(seed);
    let result = Zeroizing::new(mac.finalize().into_bytes());
    let mut key = Zeroizing::new([0u8; 32]);
    let mut chain_code = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&result[..32]);
    chain_code.copy_from_slice(&result[32..]);
    Ok((key, chain_code))
}

fn bip32_ckd_priv(
    parent_key: &[u8; 32],
    parent_chain_code: &[u8; 32],
    index: u32,
) -> WalletResult<KeyAndChainCode> {
    let mut mac = <HmacSha512 as Mac>::new_from_slice(parent_chain_code)
        .map_err(|e| WalletError::InvalidPrivateKey(e.to_string()))?;

    if index & 0x8000_0000 != 0 {
        mac.update(&[0u8]);
        mac.update(parent_key);
    } else {
        let parent_scalar = NonZeroScalar::from_repr((*parent_key).into())
            .into_option()
            .ok_or_else(|| WalletError::InvalidPrivateKey("invalid parent scalar".into()))?;
        let pubkey = PublicKey::from_secret_scalar(&parent_scalar);
        let compressed = pubkey.to_sec1_bytes();
        mac.update(&compressed);
    }
    mac.update(&index.to_be_bytes());

    let result = Zeroizing::new(mac.finalize().into_bytes());
    let mut il_bytes = [0u8; 32];
    il_bytes.copy_from_slice(&result[..32]);
    let mut next_chain_code = Zeroizing::new([0u8; 32]);
    next_chain_code.copy_from_slice(&result[32..]);

    let il_scalar = Scalar::from_repr(il_bytes.into())
        .into_option()
        .ok_or_else(|| WalletError::InvalidPrivateKey("BIP-32 derived scalar overflow".into()))?;
    let parent_scalar = Scalar::from_repr((*parent_key).into())
        .into_option()
        .ok_or_else(|| WalletError::InvalidPrivateKey("invalid parent scalar".into()))?;
    let child_scalar = il_scalar + parent_scalar;
    if bool::from(child_scalar.is_zero()) {
        return Err(WalletError::InvalidPrivateKey(
            "BIP-32 child key is zero".into(),
        ));
    }

    let mut child_key = Zeroizing::new([0u8; 32]);
    child_key.copy_from_slice(child_scalar.to_bytes().as_slice());
    Ok((child_key, next_chain_code))
}

// ---- Multi-Wallet Fund Operations (Disperse & Sweep planning) ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DisperseRecipient {
    pub address: String,
    pub amount_wei: u128,
}

/// Compute equal ETH disperse transfers from a funding wallet.
pub fn plan_equal_disperse(recipients: &[String], amount_each_wei: u128) -> Vec<DisperseRecipient> {
    recipients
        .iter()
        .map(|addr| DisperseRecipient {
            address: addr.clone(),
            amount_wei: amount_each_wei,
        })
        .collect()
}

/// Compute sweepable ETH amount leaving exact gas reserve (`21_000 * max_fee_per_gas`).
pub fn compute_sweep_amount(balance_wei: u128, max_fee_per_gas_wei: u128) -> Option<u128> {
    let gas_cost = 21_000u128.saturating_mul(max_fee_per_gas_wei);
    if balance_wei > gas_cost {
        Some(balance_wei - gas_cost)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeystoreCipherParams, KeystoreCrypto, KeystoreKdfParams};
    use cipher::{KeyIvInit, StreamCipher};
    use sha3::{Digest, Keccak256};

    #[test]
    fn hd_derivation_matches_foundry_hardhat_standard_vector() {
        let mnemonic = "test test test test test test test test test test test junk";
        let wallets = derive_hd_wallets(mnemonic, 0, 2).unwrap();
        assert_eq!(wallets.len(), 2);
        assert_eq!(
            wallets[0].address,
            "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"
        );
        assert_eq!(
            wallets[1].address,
            "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"
        );
        assert_eq!(wallets[0].derivation_path, "m/44'/60'/0'/0/0");
    }

    #[test]
    fn vault_encrypt_decrypt_roundtrip_and_wrong_password_fails() {
        let mut vault = Vault::new();
        let meta = vault
            .import_private_key_hex(
                "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
                "Main Sniper",
                "snipers",
            )
            .unwrap();
        assert_eq!(meta.address, "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266");

        let pw = SecretString::from("super-secret-passphrase".to_string());
        let encrypted = vault.encrypt(&pw).unwrap();
        let decrypted = Vault::decrypt(&encrypted, &pw).unwrap();
        assert_eq!(decrypted.len(), 1);
        let signer = decrypted.signer_for(&meta.address, 8453).unwrap();
        assert_eq!(signer.address(), meta.address);

        let wrong_pw = SecretString::from("wrong-passphrase".to_string());
        assert!(Vault::decrypt(&encrypted, &wrong_pw).is_err());
    }

    #[test]
    fn scrypt_v3_keystore_decrypts_cleanly() {
        let pk = [0x42u8; 32];
        let password = "scrypt-password";
        let salt = [0x11u8; 32];
        let iv = [0x22u8; 16];

        let mut dk = [0u8; 32];
        let params = scrypt::Params::new(10, 8, 1, 32).unwrap(); // N = 1024 for fast unit test
        scrypt::scrypt(password.as_bytes(), &salt, &params, &mut dk).unwrap();

        let (enc_key, mac_key) = dk.split_at(16);
        type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
        let mut ciphertext = pk.to_vec();
        let mut cipher = Aes128Ctr::new_from_slices(enc_key, &iv).unwrap();
        cipher.apply_keystream(&mut ciphertext);

        let mut mac_input = Vec::new();
        mac_input.extend_from_slice(mac_key);
        mac_input.extend_from_slice(&ciphertext);
        let mac = Keccak256::digest(&mac_input);

        let expected = Signer::from_private_key(&pk, 1).unwrap();
        let ks = Keystore {
            version: 3,
            id: uuid::Uuid::new_v4().to_string(),
            address: expected.address().trim_start_matches("0x").to_string(),
            crypto: KeystoreCrypto {
                cipher: "aes-128-ctr".into(),
                ciphertext: hex::encode(&ciphertext),
                cipherparams: KeystoreCipherParams {
                    iv: hex::encode(iv),
                },
                kdf: "scrypt".into(),
                kdfparams: KeystoreKdfParams {
                    dklen: 32,
                    salt: hex::encode(salt),
                    c: 0,
                    prf: String::new(),
                    n: 1024,
                    r: 8,
                    p: 1,
                },
                mac: hex::encode(mac),
            },
        };

        let loaded = KeystoreWallet::load_from_keystore(&ks, password, 1).unwrap();
        assert_eq!(loaded.signer().unwrap().address(), expected.address());
    }

    #[test]
    fn generate_mnemonic_produces_valid_12_word_phrase() {
        let phrase = generate_mnemonic(12).unwrap();
        assert_eq!(phrase.split_whitespace().count(), 12);
        let derived = derive_hd_wallets(&phrase, 0, 3).unwrap();
        assert_eq!(derived.len(), 3);
    }

    #[test]
    fn compute_sweep_amount_leaves_gas_reserve() {
        assert_eq!(
            compute_sweep_amount(100_000_000_000_000, 1_000_000_000),
            Some(79_000_000_000_000)
        );
        assert_eq!(
            compute_sweep_amount(20_000_000_000_000, 1_000_000_000),
            None
        );
    }

    #[test]
    fn export_private_key_hex_returns_expected_key_and_rejects_unknown() {
        let mut vault = Vault::new();
        let raw_hex = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
        let meta = vault
            .import_private_key_hex(raw_hex, "Anvil #0", "test")
            .unwrap();

        let exported = vault.export_private_key_hex(&meta.address).unwrap();
        assert_eq!(exported.as_str(), raw_hex);
        assert_eq!(exported.len(), 66);

        assert!(
            vault
                .export_private_key_hex("0x0000000000000000000000000000000000000001")
                .is_err()
        );
    }
}
