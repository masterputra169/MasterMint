use std::sync::atomic::{AtomicU64, Ordering};

use aes::cipher::{KeyIvInit, StreamCipher};
use async_trait::async_trait;
use k256::ecdsa::{SigningKey, VerifyingKey};
use pbkdf2::pbkdf2_hmac_array;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletMetadata {
    pub id: Uuid,
    pub address: String,
    pub label: String,
}

impl WalletMetadata {
    pub fn new(address: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            address: address.into(),
            label: label.into(),
        }
    }
}

#[derive(Debug)]
pub struct NonceTracker {
    current: AtomicU64,
}

impl NonceTracker {
    pub fn new(start_nonce: u64) -> Self {
        Self {
            current: AtomicU64::new(start_nonce),
        }
    }

    pub fn next(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst)
    }

    pub fn set_confirmed(&self, nonce: u64) {
        self.current.store(nonce + 1, Ordering::SeqCst);
    }

    pub fn current(&self) -> u64 {
        self.current.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keystore {
    pub version: u32,
    pub id: String,
    pub address: String,
    pub crypto: KeystoreCrypto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoreCrypto {
    pub cipher: String,
    pub ciphertext: String,
    pub cipherparams: KeystoreCipherParams,
    pub kdf: String,
    pub kdfparams: KeystoreKdfParams,
    pub mac: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoreCipherParams {
    pub iv: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoreKdfParams {
    pub dklen: usize,
    pub salt: String,
    pub c: u32,
    pub prf: String,
}

#[derive(Debug, Error)]
pub enum WalletError {
    #[error("keystore decryption failed: {0}")]
    DecryptFailed(String),
    #[error("invalid keystore format: {0}")]
    InvalidFormat(String),
    #[error("signing failed: {0}")]
    SigningFailed(String),
    #[error("invalid private key: {0}")]
    InvalidPrivateKey(String),
}

pub type WalletResult<T> = Result<T, WalletError>;

#[async_trait]
pub trait KeystoreLoader: Send + Sync {
    async fn load(&self, path: &str, password: &str) -> anyhow::Result<WalletMetadata>;
}

#[derive(Debug, Clone)]
pub struct Signer {
    pub signing_key: SigningKey,
    pub address: String,
    pub chain_id: u64,
}

impl Signer {
    pub fn from_private_key(private_key_bytes: &[u8; 32], chain_id: u64) -> WalletResult<Self> {
        let signing_key = SigningKey::from_slice(private_key_bytes)
            .map_err(|e| WalletError::InvalidPrivateKey(e.to_string()))?;
        let verifying_key = VerifyingKey::from(&signing_key);
        let encoded = verifying_key.to_encoded_point(false);
        let addr_bytes = Keccak256::digest(&encoded.as_bytes()[1..]);
        let address = format!("0x{}", hex::encode(&addr_bytes[12..]));
        Ok(Self {
            signing_key,
            address,
            chain_id,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn chain_id(&self) -> u64 {
        self.chain_id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sign_eip1559(
        &self,
        nonce: u64,
        max_priority_fee_per_gas: u128,
        max_fee_per_gas: u128,
        gas_limit: u64,
        to: Option<&str>,
        value: u128,
        data: &[u8],
        access_list: &[(String, Vec<String>)],
    ) -> WalletResult<SignedTransaction> {
        let chain_id = self.chain_id;
        let to_bytes = match to {
            Some(addr) => {
                let clean = addr.strip_prefix("0x").unwrap_or(addr);
                Some(hex::decode(clean).map_err(|e| WalletError::SigningFailed(e.to_string()))?)
            }
            None => None,
        };

        let rlp = rlp_encode_eip1559(
            chain_id,
            nonce,
            max_priority_fee_per_gas,
            max_fee_per_gas,
            gas_limit,
            to_bytes.as_deref(),
            value,
            data,
            access_list,
            None, // signature not yet known for signing
        );

        let digest = Keccak256::digest(&rlp);
        let (signature, recovery_id) = self
            .signing_key
            .sign_prehash_recoverable(&digest)
            .map_err(|e| WalletError::SigningFailed(e.to_string()))?;

        let sig_bytes = signature.to_bytes();
        let (r_bytes, s_bytes) = sig_bytes.split_at(32);
        let y_parity = recovery_id.to_byte() as u64;

        let signed_rlp = rlp_encode_eip1559(
            chain_id,
            nonce,
            max_priority_fee_per_gas,
            max_fee_per_gas,
            gas_limit,
            to_bytes.as_deref(),
            value,
            data,
            access_list,
            Some((y_parity, r_bytes, s_bytes)),
        );

        let raw_tx = format!("0x{}", hex::encode(&signed_rlp));
        let tx_hash = format!("0x{}", hex::encode(Keccak256::digest(&signed_rlp)));

        Ok(SignedTransaction {
            raw_tx,
            tx_hash,
            nonce,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            gas_limit,
            to: to.map(|s| s.to_string()),
            value,
            data: data.to_vec(),
            chain_id,
        })
    }

    pub fn sign_message(&self, message: &str) -> WalletResult<String> {
        let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
        let mut hasher = Keccak256::new();
        hasher.update(prefix.as_bytes());
        hasher.update(message.as_bytes());
        let digest = hasher.finalize();

        let (signature, recovery_id) = self
            .signing_key
            .sign_prehash_recoverable(&digest)
            .map_err(|e| WalletError::SigningFailed(e.to_string()))?;

        let mut signature_bytes = signature.to_bytes().to_vec();
        signature_bytes.push(recovery_id.to_byte() + 27);
        Ok(format!("0x{}", hex::encode(signature_bytes)))
    }
}

#[derive(Debug, Clone)]
pub struct SignedTransaction {
    pub raw_tx: String,
    pub tx_hash: String,
    pub nonce: u64,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub gas_limit: u64,
    pub to: Option<String>,
    pub value: u128,
    pub data: Vec<u8>,
    pub chain_id: u64,
}

    #[allow(clippy::too_many_arguments)]
    fn rlp_encode_eip1559(
    chain_id: u64,
    nonce: u64,
    max_priority_fee_per_gas: u128,
    max_fee_per_gas: u128,
    gas_limit: u64,
    to: Option<&[u8]>,
    value: u128,
    data: &[u8],
    access_list: &[(String, Vec<String>)],
    signature: Option<(u64, &[u8], &[u8])>,
) -> Vec<u8> {
    let inner = encode_eip1559_inner(
        chain_id, nonce, max_priority_fee_per_gas, max_fee_per_gas, gas_limit,
        to, value, data, access_list, signature,
    );
    // Type 0x02 envelope: 0x02 || RLP(inner)
    let mut envelope = vec![0x02];
    envelope.extend_from_slice(&inner);
    envelope
}

    #[allow(clippy::too_many_arguments, clippy::vec_init_then_push)]
    fn encode_eip1559_inner(
    chain_id: u64,
    nonce: u64,
    max_priority_fee_per_gas: u128,
    max_fee_per_gas: u128,
    gas_limit: u64,
    to: Option<&[u8]>,
    value: u128,
    data: &[u8],
    access_list: &[(String, Vec<String>)],
    signature: Option<(u64, &[u8], &[u8])>,
) -> Vec<u8> {
    let mut items: Vec<Vec<u8>> = Vec::new();
    items.push(encode_uint(chain_id as u128));
    items.push(encode_uint(nonce as u128));
    items.push(encode_uint(max_priority_fee_per_gas));
    items.push(encode_uint(max_fee_per_gas));
    items.push(encode_uint(gas_limit as u128));
    items.push(match to {
        Some(bytes) => rlp_encode_bytes(bytes),
        None => vec![0x80],
    });
    items.push(encode_uint(value));
    items.push(rlp_encode_bytes(data));
    items.push(encode_access_list(access_list));
    if let Some((y_parity, r_bytes, s_bytes)) = signature {
        items.push(rlp_encode_bytes(&[y_parity as u8]));
        items.push(rlp_encode_bytes(r_bytes));
        items.push(rlp_encode_bytes(s_bytes));
    }
    rlp_encode_list(&items)
}

fn encode_uint(n: u128) -> Vec<u8> {
    if n == 0 {
        return vec![0x80];
    }
    let mut bytes = Vec::new();
    let mut val = n;
    while val > 0 {
        bytes.insert(0, (val & 0xff) as u8);
        val >>= 8;
    }
    rlp_encode_bytes(&bytes)
}

fn encode_access_list(access_list: &[(String, Vec<String>)]) -> Vec<u8> {
    let mut items: Vec<Vec<u8>> = Vec::new();
    for (address, storage_keys) in access_list {
        let addr_bytes = hex::decode(address.strip_prefix("0x").unwrap_or(address)).unwrap_or_default();
        let sk_items: Vec<Vec<u8>> = storage_keys
            .iter()
            .filter_map(|sk| hex::decode(sk.strip_prefix("0x").unwrap_or(sk)).ok())
            .collect();
        items.push(encode_access_list_entry(addr_bytes, sk_items));
    }
    rlp_encode_list(&items)
}

fn encode_access_list_entry(address: Vec<u8>, storage_keys: Vec<Vec<u8>>) -> Vec<u8> {
    let mut items: Vec<Vec<u8>> = vec![rlp_encode_bytes(&address)];
    for sk in storage_keys {
        items.push(rlp_encode_bytes(&sk));
    }
    rlp_encode_list(&items)
}

fn rlp_encode_bytes(input: &[u8]) -> Vec<u8> {
    if input.len() == 1 && input[0] < 0x80 {
        return vec![input[0]];
    }
    if input.len() < 56 {
        let mut out = vec![(0x80 + input.len()) as u8];
        out.extend_from_slice(input);
        out
    } else {
        let len_bytes = encode_length(input.len());
        let mut out = vec![(0xb7 + len_bytes.len()) as u8];
        out.extend_from_slice(&len_bytes);
        out.extend_from_slice(input);
        out
    }
}

fn rlp_encode_list(items: &[Vec<u8>]) -> Vec<u8> {
    let total_len: usize = items.iter().map(|i| i.len()).sum();
    let mut out = Vec::new();
    if total_len < 56 {
        out.push((0xc0 + total_len) as u8);
    } else {
        let len_bytes = encode_length(total_len);
        out.push((0xf7 + len_bytes.len()) as u8);
        out.extend_from_slice(&len_bytes);
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

fn encode_length(n: usize) -> Vec<u8> {
    if n < 0x100 {
        vec![n as u8]
    } else if n < 0x10000 {
        vec![(n >> 8) as u8, n as u8]
    } else if n < 0x1000000 {
        vec![(n >> 16) as u8, (n >> 8) as u8, n as u8]
    } else {
        vec![
            (n >> 24) as u8,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        ]
    }
}

fn aes128_ctr_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> WalletResult<Vec<u8>> {
    type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

    if iv.len() != 16 {
        return Err(WalletError::InvalidFormat(format!(
            "expected 16-byte IV, got {} bytes",
            iv.len()
        )));
    }

    let mut cipher = Aes128Ctr::new_from_slices(key, iv)
        .map_err(|e| WalletError::DecryptFailed(format!("invalid key/iv: {e}")))?;
    let mut output = ciphertext.to_vec();
    cipher.apply_keystream(&mut output);
    Ok(output)
}

pub struct KeystoreWallet {
    signer: Option<Signer>,
}

impl KeystoreWallet {
    pub fn new() -> Self {
        Self { signer: None }
    }

    pub fn load_from_keystore(
        keystore: &Keystore,
        password: &str,
        chain_id: u64,
    ) -> WalletResult<Self> {
        if keystore.version != 3 {
            return Err(WalletError::InvalidFormat("unsupported keystore version".into()));
        }
        let crypto = &keystore.crypto;
        if crypto.cipher != "aes-128-ctr" {
            return Err(WalletError::InvalidFormat(format!(
                "unsupported cipher: {}",
                crypto.cipher
            )));
        }
        let salt = hex::decode(&crypto.kdfparams.salt).map_err(|e| WalletError::DecryptFailed(e.to_string()))?;
        let iv = hex::decode(&crypto.cipherparams.iv).map_err(|e| WalletError::DecryptFailed(e.to_string()))?;
        let ciphertext = hex::decode(&crypto.ciphertext).map_err(|e| WalletError::DecryptFailed(e.to_string()))?;
        let expected_mac = hex::decode(&crypto.mac).map_err(|e| WalletError::DecryptFailed(e.to_string()))?;

        let derived_key = match crypto.kdf.as_str() {
            "pbkdf2" => {
                let c = crypto.kdfparams.c;
                pbkdf2_hmac_array::<sha2::Sha256, 32>(password.as_bytes(), &salt, c)
            }
            "scrypt" => {
                return Err(WalletError::DecryptFailed("scrypt not implemented".into()));
            }
            _ => {
                return Err(WalletError::InvalidFormat(format!("unsupported KDF: {}", crypto.kdf)));
            }
        };

        let (enc_key, mac_key) = derived_key.split_at(16);

        let mut mac_input = Vec::with_capacity(16 + ciphertext.len());
        mac_input.extend_from_slice(mac_key);
        mac_input.extend_from_slice(&ciphertext);
        let mac = Keccak256::digest(&mac_input);
        if mac.as_slice() != expected_mac.as_slice() {
            return Err(WalletError::DecryptFailed("MAC mismatch - wrong password".into()));
        }

        let decrypted = aes128_ctr_decrypt(enc_key, &iv, &ciphertext)?;

        if decrypted.len() < 32 {
            return Err(WalletError::DecryptFailed(
                "decrypted payload too short for a private key".into(),
            ));
        }

        let mut private_key_bytes = [0u8; 32];
        private_key_bytes.copy_from_slice(&decrypted[..32]);

        let signer = Signer::from_private_key(&private_key_bytes, chain_id)?;

        Ok(Self { signer: Some(signer) })
    }

    pub fn signer(&self) -> WalletResult<&Signer> {
        self.signer.as_ref().ok_or(WalletError::DecryptFailed("no signer loaded".into()))
    }
}

impl Default for KeystoreWallet {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::ecdsa::{RecoveryId, Signature as K256Signature};

    #[test]
    fn nonce_tracker_returns_sequence() {
        let tracker = NonceTracker::new(7);
        assert_eq!(tracker.next(), 7);
        assert_eq!(tracker.next(), 8);
        assert_eq!(tracker.current(), 9);
    }

    #[test]
    fn sign_eip1559_produces_recoverable_raw_tx() {
        let signer = Signer::from_private_key(&[7u8; 32], 11_155_111).unwrap();
        let to = "0x7b79995e5f793a07bc00c21412e50ecae098e7f9";
        let to_bytes = hex::decode(&to[2..]).unwrap();
        let data = [0xde, 0xad, 0xbe, 0xef];

        let signed = signer
            .sign_eip1559(5, 1_000_000_000, 2_000_000_000, 180_000, Some(to), 1, &data, &[])
            .unwrap();

        let unsigned = rlp_encode_eip1559(
            11_155_111,
            5,
            1_000_000_000,
            2_000_000_000,
            180_000,
            Some(&to_bytes),
            1,
            &data,
            &[],
            None,
        );
        let digest = Keccak256::digest(&unsigned);
        let (signature, recovery_id) =
            signer.signing_key.sign_prehash_recoverable(&digest).unwrap();
        let sig_bytes = signature.to_bytes();
        let (r_bytes, s_bytes) = sig_bytes.split_at(32);

        let expected_inner = encode_eip1559_inner(
            11_155_111,
            5,
            1_000_000_000,
            2_000_000_000,
            180_000,
            Some(&to_bytes),
            1,
            &data,
            &[],
            Some((recovery_id.to_byte() as u64, r_bytes, s_bytes)),
        );
        let mut expected = vec![0x02];
        expected.extend_from_slice(&expected_inner);
        assert_eq!(hex::decode(&signed.raw_tx[2..]).unwrap(), expected);
        assert!(recovery_id.to_byte() <= 1);

        let recovered =
            VerifyingKey::recover_from_prehash(&digest, &signature, recovery_id).unwrap();
        let encoded = recovered.to_encoded_point(false);
        let recovered_address = format!(
            "0x{}",
            hex::encode(&Keccak256::digest(&encoded.as_bytes()[1..])[12..])
        );
        assert_eq!(recovered_address, signer.address());
    }

    #[test]
    fn sign_message_produces_recoverable_personal_sign() {
        let signer = Signer::from_private_key(&[9u8; 32], 1).unwrap();
        let message = "{\"method\":\"eth_callBundle\"}";

        let signature_hex = signer.sign_message(message).unwrap();
        assert_eq!(signature_hex.len(), 132);
        let signature_bytes = hex::decode(&signature_hex[2..]).unwrap();
        let v = signature_bytes[64];
        assert!(v == 27 || v == 28);

        let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
        let mut hasher = Keccak256::new();
        hasher.update(prefix.as_bytes());
        hasher.update(message.as_bytes());
        let digest = hasher.finalize();

        let signature = K256Signature::from_slice(&signature_bytes[..64]).unwrap();
        let recovery_id = RecoveryId::from_byte(v - 27).unwrap();
        let recovered =
            VerifyingKey::recover_from_prehash(&digest, &signature, recovery_id).unwrap();
        let encoded = recovered.to_encoded_point(false);
        let recovered_address = format!(
            "0x{}",
            hex::encode(&Keccak256::digest(&encoded.as_bytes()[1..])[12..])
        );
        assert_eq!(recovered_address, signer.address());
    }

    #[test]
    fn rlp_encodes_spec_vectors() {
        assert_eq!(rlp_encode_bytes(b"dog"), vec![0x83, b'd', b'o', b'g']);
        assert_eq!(rlp_encode_bytes(&[]), vec![0x80]);
        assert_eq!(rlp_encode_bytes(&[0x0f]), vec![0x0f]);

        let spec_long = b"Lorem ipsum dolor sit amet, consectetur adipisicing elit";
        let mut expected_long = vec![0xb8, 0x38];
        expected_long.extend_from_slice(spec_long);
        assert_eq!(rlp_encode_bytes(spec_long), expected_long);

        let cat = rlp_encode_bytes(b"cat");
        let dog = rlp_encode_bytes(b"dog");
        let list = rlp_encode_list(&[cat, dog]);
        let mut expected_list = vec![0xc8, 0x83, b'c', b'a', b't', 0x83, b'd', b'o', b'g'];
        assert_eq!(list, expected_list);
        expected_list.clear();

        assert_eq!(encode_length(0x38), vec![0x38]);
        assert_eq!(encode_length(1024), vec![0x04, 0x00]);
        assert_eq!(encode_length(0x10000), vec![0x01, 0x00, 0x00]);
    }

    #[test]
    fn rlp_encode_uint_zero() {
        assert_eq!(encode_uint(0), vec![0x80]);
        assert_eq!(encode_uint(1), vec![0x01]);
        assert_eq!(encode_uint(256), vec![0x82, 0x01, 0x00]);
    }

    #[test]
    fn keystore_roundtrip_recovers_private_key() {
        let key_bytes = [7u8; 32];
        let password = "test-password";
        let salt = [9u8; 32];
        let iv = [3u8; 16];
        let c = 1024;

        let derived = pbkdf2_hmac_array::<sha2::Sha256, 32>(password.as_bytes(), &salt, c);
        let (enc_key, mac_key) = derived.split_at(16);

        type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
        let mut cipher = Aes128Ctr::new_from_slices(enc_key, &iv).unwrap();
        let mut ciphertext = key_bytes.to_vec();
        cipher.apply_keystream(&mut ciphertext);

        let mut mac_input = Vec::new();
        mac_input.extend_from_slice(mac_key);
        mac_input.extend_from_slice(&ciphertext);
        let mac = Keccak256::digest(&mac_input);

        let keystore = Keystore {
            version: 3,
            id: Uuid::new_v4().to_string(),
            address: "0x0000000000000000000000000000000000000000".to_string(),
            crypto: KeystoreCrypto {
                cipher: "aes-128-ctr".to_string(),
                ciphertext: hex::encode(&ciphertext),
                cipherparams: KeystoreCipherParams {
                    iv: hex::encode(iv),
                },
                kdf: "pbkdf2".to_string(),
                kdfparams: KeystoreKdfParams {
                    dklen: 32,
                    salt: hex::encode(salt),
                    c,
                    prf: "hmac-sha256".to_string(),
                },
                mac: hex::encode(mac),
            },
        };

        let wallet = KeystoreWallet::load_from_keystore(&keystore, password, 11155111).unwrap();
        let signer = wallet.signer().unwrap();
        let expected = Signer::from_private_key(&key_bytes, 11155111).unwrap();
        assert_eq!(signer.address(), expected.address());
        assert_eq!(signer.chain_id(), 11155111);
    }

    #[test]
    fn keystore_mac_mismatch_returns_error() {
        let keystore = Keystore {
            version: 3,
            id: Uuid::new_v4().to_string(),
            address: "0x0000000000000000000000000000000000000000".to_string(),
            crypto: KeystoreCrypto {
                cipher: "aes-128-ctr".to_string(),
                ciphertext: "deadbeef".to_string(),
                cipherparams: KeystoreCipherParams { iv: "00000000000000000000000000000000".to_string() },
                kdf: "pbkdf2".to_string(),
                kdfparams: KeystoreKdfParams {
                    dklen: 32,
                    salt: "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
                    c: 262144,
                    prf: "hmac-sha256".to_string(),
                },
                mac: "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            },
        };
        let result = KeystoreWallet::load_from_keystore(&keystore, "wrong-password", 1);
        assert!(result.is_err());
    }

    #[test]
    fn aes128_ctr_roundtrip_with_known_vector() {
        // NIST SP 800-38A AES-128-CTR F.5.1 vector
        let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
        let iv = hex::decode("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff").unwrap();
        let plaintext = hex::decode(
            "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        )
        .unwrap();
        let expected_ciphertext = hex::decode(
            "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff",
        )
        .unwrap();

        // CTR is symmetric: encrypting ciphertext yields plaintext
        let decrypted = aes128_ctr_decrypt(&key, &iv, &expected_ciphertext).unwrap();
        assert_eq!(decrypted, plaintext);

        let mut encryptor = {
            type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
            Aes128Ctr::new_from_slices(&key, &iv).unwrap()
        };
        let mut ciphertext = plaintext.clone();
        encryptor.apply_keystream(&mut ciphertext);
        assert_eq!(ciphertext, expected_ciphertext);
    }
}
