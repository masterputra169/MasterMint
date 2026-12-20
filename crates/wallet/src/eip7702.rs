//! EIP-7702 (Pectra) authorization signing, Type-4 transaction envelopes,
//! and atomic batch call encoding for sponsored multi-wallet minting.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{
    SignedTransaction, Signer, WalletError, WalletResult, encode_access_list, encode_uint,
    rlp_encode_bytes, rlp_encode_list, strip_leading_zeros,
};

/// EIP-7702 authorization signing magic byte (`MAGIC = 0x05`).
pub const EIP7702_MAGIC: u8 = 0x05;

/// EIP-7702 SetCode transaction envelope type (`TX_TYPE = 0x04`).
pub const EIP7702_TX_TYPE: u8 = 0x04;

/// Unsigned EIP-7702 delegation authorization (`(chain_id, address, nonce)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eip7702Authorization {
    pub chain_id: u64,
    pub delegate_address: String,
    pub nonce: u64,
}

/// Signed EIP-7702 delegation authorization tuple ready for a Type-4 `authorization_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAuthorization {
    pub chain_id: u64,
    pub delegate_address: String,
    pub nonce: u64,
    pub y_parity: u8,
    pub r_hex: String,
    pub s_hex: String,
}

/// Single sub-call inside an EIP-7702 sponsored batch execution (`BatchCallAndSponsor.execute`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchCall {
    pub target: String,
    pub value_wei: u128,
    pub data: Vec<u8>,
}

fn parse_address_bytes(addr: &str) -> WalletResult<[u8; 20]> {
    let clean = addr
        .trim()
        .strip_prefix("0x")
        .or_else(|| addr.trim().strip_prefix("0X"))
        .unwrap_or(addr.trim());
    let bytes = hex::decode(clean)
        .map_err(|e| WalletError::SigningFailed(format!("invalid address `{addr}`: {e}")))?;
    if bytes.len() != 20 {
        return Err(WalletError::SigningFailed(format!(
            "address `{addr}` must be 20 bytes, got {}",
            bytes.len()
        )));
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn parse_word32_hex(h: &str) -> WalletResult<[u8; 32]> {
    let clean = h
        .trim()
        .strip_prefix("0x")
        .or_else(|| h.trim().strip_prefix("0X"))
        .unwrap_or(h.trim());
    let bytes = hex::decode(clean)
        .map_err(|e| WalletError::SigningFailed(format!("invalid 32-byte hex `{h}`: {e}")))?;
    if bytes.len() != 32 {
        return Err(WalletError::SigningFailed(format!(
            "expected 32 bytes for `{h}`, got {}",
            bytes.len()
        )));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Computes `keccak256(0x05 || rlp([chain_id, address, nonce]))` per EIP-7702.
pub fn eip7702_authorization_hash(auth: &Eip7702Authorization) -> WalletResult<[u8; 32]> {
    let addr = parse_address_bytes(&auth.delegate_address)?;
    let inner = rlp_encode_list(&[
        encode_uint(auth.chain_id as u128),
        rlp_encode_bytes(&addr),
        encode_uint(auth.nonce as u128),
    ]);
    let mut payload = Vec::with_capacity(1 + inner.len());
    payload.push(EIP7702_MAGIC);
    payload.extend_from_slice(&inner);
    let digest = Keccak256::digest(&payload);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

/// Signs an EIP-7702 authorization so an EOA delegates execution to `delegate_address`
/// while a separate sponsor wallet pays gas for the Type-4 transaction.
pub fn sign_eip7702_authorization(
    signer: &Signer,
    auth: &Eip7702Authorization,
) -> WalletResult<SignedAuthorization> {
    let digest = eip7702_authorization_hash(auth)?;
    let (sig, rec_id) = signer
        .signing_key
        .sign_prehash_recoverable(&digest)
        .map_err(|e| WalletError::SigningFailed(e.to_string()))?;
    let sig_bytes = sig.to_bytes();
    let (r_bytes, s_bytes) = sig_bytes.split_at(32);

    Ok(SignedAuthorization {
        chain_id: auth.chain_id,
        delegate_address: auth.delegate_address.clone(),
        nonce: auth.nonce,
        y_parity: rec_id.to_byte(),
        r_hex: format!("0x{}", hex::encode(r_bytes)),
        s_hex: format!("0x{}", hex::encode(s_bytes)),
    })
}

/// Encodes `execute((address,uint256,bytes)[])` calldata compatible with
/// EIP-7702 batch executor contracts (e.g. `BatchCallAndSponsor.sol`).
pub fn encode_batch_execute_calldata(calls: &[BatchCall]) -> WalletResult<Vec<u8>> {
    // Selector = keccak256("execute((address,uint256,bytes)[])")[0..4]
    let selector = &Keccak256::digest(b"execute((address,uint256,bytes)[])")[..4];
    let mut out = Vec::with_capacity(4 + 64 + calls.len() * 128);
    out.extend_from_slice(selector);

    // Offset to dynamic array = 32
    out.extend_from_slice(&u256_word_u128(32));
    // Array length
    out.extend_from_slice(&u256_word_u128(calls.len() as u128));

    // Pre-encode each dynamic tuple `(address, uint256, bytes)`
    let mut encoded_elems: Vec<Vec<u8>> = Vec::with_capacity(calls.len());
    for call in calls {
        let addr = parse_address_bytes(&call.target)?;
        let mut elem = Vec::with_capacity(128 + call.data.len());
        let mut addr_word = [0u8; 32];
        addr_word[12..].copy_from_slice(&addr);
        elem.extend_from_slice(&addr_word);
        elem.extend_from_slice(&u256_word_u128(call.value_wei));
        // Offset to `bytes data` within tuple = 96
        elem.extend_from_slice(&u256_word_u128(96));
        elem.extend_from_slice(&u256_word_u128(call.data.len() as u128));
        elem.extend_from_slice(&call.data);
        let pad = (32 - (call.data.len() % 32)) % 32;
        elem.extend(std::iter::repeat_n(0u8, pad));
        encoded_elems.push(elem);
    }

    // Head offsets for each element relative to start of array data area
    let mut offset = calls.len() * 32;
    for elem in &encoded_elems {
        out.extend_from_slice(&u256_word_u128(offset as u128));
        offset += elem.len();
    }
    for elem in encoded_elems {
        out.extend_from_slice(&elem);
    }

    Ok(out)
}

fn u256_word_u128(v: u128) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[16..].copy_from_slice(&v.to_be_bytes());
    word
}

fn encode_authorization_list(auths: &[SignedAuthorization]) -> WalletResult<Vec<u8>> {
    let mut items = Vec::with_capacity(auths.len());
    for auth in auths {
        let addr = parse_address_bytes(&auth.delegate_address)?;
        let r = parse_word32_hex(&auth.r_hex)?;
        let s = parse_word32_hex(&auth.s_hex)?;
        items.push(rlp_encode_list(&[
            encode_uint(auth.chain_id as u128),
            rlp_encode_bytes(&addr),
            encode_uint(auth.nonce as u128),
            encode_uint(auth.y_parity as u128),
            rlp_encode_bytes(strip_leading_zeros(&r)),
            rlp_encode_bytes(strip_leading_zeros(&s)),
        ]));
    }
    Ok(rlp_encode_list(&items))
}

#[allow(clippy::too_many_arguments)]
fn rlp_encode_eip7702(
    chain_id: u64,
    nonce: u64,
    max_priority_fee_per_gas: u128,
    max_fee_per_gas: u128,
    gas_limit: u64,
    destination: &[u8; 20],
    value: u128,
    data: &[u8],
    access_list: &[(String, Vec<String>)],
    auth_list: &[SignedAuthorization],
    signature: Option<(u64, &[u8], &[u8])>,
) -> WalletResult<Vec<u8>> {
    let mut items = vec![
        encode_uint(chain_id as u128),
        encode_uint(nonce as u128),
        encode_uint(max_priority_fee_per_gas),
        encode_uint(max_fee_per_gas),
        encode_uint(gas_limit as u128),
        rlp_encode_bytes(destination),
        encode_uint(value),
        rlp_encode_bytes(data),
        encode_access_list(access_list),
        encode_authorization_list(auth_list)?,
    ];
    if let Some((y_parity, r_bytes, s_bytes)) = signature {
        items.push(encode_uint(y_parity as u128));
        items.push(rlp_encode_bytes(strip_leading_zeros(r_bytes)));
        items.push(rlp_encode_bytes(strip_leading_zeros(s_bytes)));
    }
    let inner = rlp_encode_list(&items);
    let mut envelope = Vec::with_capacity(1 + inner.len());
    envelope.push(EIP7702_TX_TYPE);
    envelope.extend_from_slice(&inner);
    Ok(envelope)
}

/// Signs an EIP-7702 Type-4 (`0x04`) SetCode transaction where `sponsor` pays gas
/// on behalf of all EOAs listed in `auth_list`.
#[allow(clippy::too_many_arguments)]
pub fn sign_eip7702_type4_tx(
    sponsor: &Signer,
    nonce: u64,
    max_priority_fee_per_gas: u128,
    max_fee_per_gas: u128,
    gas_limit: u64,
    destination: &str,
    value: u128,
    data: &[u8],
    access_list: &[(String, Vec<String>)],
    auth_list: &[SignedAuthorization],
) -> WalletResult<SignedTransaction> {
    if auth_list.is_empty() {
        return Err(WalletError::SigningFailed(
            "EIP-7702 Type-4 transaction requires at least one authorization".into(),
        ));
    }
    let dest = parse_address_bytes(destination)?;
    let unsigned = rlp_encode_eip7702(
        sponsor.chain_id(),
        nonce,
        max_priority_fee_per_gas,
        max_fee_per_gas,
        gas_limit,
        &dest,
        value,
        data,
        access_list,
        auth_list,
        None,
    )?;
    let digest = Keccak256::digest(&unsigned);
    let (sig, rec_id) = sponsor
        .signing_key
        .sign_prehash_recoverable(&digest)
        .map_err(|e| WalletError::SigningFailed(e.to_string()))?;
    let sig_bytes = sig.to_bytes();
    let (r_bytes, s_bytes) = sig_bytes.split_at(32);

    let signed = rlp_encode_eip7702(
        sponsor.chain_id(),
        nonce,
        max_priority_fee_per_gas,
        max_fee_per_gas,
        gas_limit,
        &dest,
        value,
        data,
        access_list,
        auth_list,
        Some((rec_id.to_byte() as u64, r_bytes, s_bytes)),
    )?;

    Ok(SignedTransaction {
        raw_tx: format!("0x{}", hex::encode(&signed)),
        tx_hash: format!("0x{}", hex::encode(Keccak256::digest(&signed))),
        nonce,
        max_fee_per_gas,
        max_priority_fee_per_gas,
        gas_limit,
        to: Some(destination.to_string()),
        value,
        data: data.to_vec(),
        chain_id: sponsor.chain_id(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_valid_eip7702_authorization_and_type4_envelope() {
        let sponsor = Signer::from_private_key(&[0x11; 32], 1).unwrap();
        let delegator = Signer::from_private_key(&[0x22; 32], 1).unwrap();
        let delegate_addr = "0x3333333333333333333333333333333333333333";

        let auth = Eip7702Authorization {
            chain_id: 1,
            delegate_address: delegate_addr.to_string(),
            nonce: 0,
        };
        let signed_auth = sign_eip7702_authorization(&delegator, &auth).unwrap();
        assert!(signed_auth.y_parity <= 1);
        assert_eq!(signed_auth.r_hex.len(), 66);
        assert_eq!(signed_auth.s_hex.len(), 66);

        let calldata = encode_batch_execute_calldata(&[BatchCall {
            target: "0x4444444444444444444444444444444444444444".to_string(),
            value_wei: 0,
            data: vec![0x16, 0x1a, 0xc2, 0x1f],
        }])
        .unwrap();
        assert!(calldata.len() > 4 + 64);

        let tx = sign_eip7702_type4_tx(
            &sponsor,
            5,
            1_000_000_000,
            20_000_000_000,
            300_000,
            delegator.address(),
            0,
            &calldata,
            &[],
            &[signed_auth],
        )
        .unwrap();
        assert!(tx.raw_tx.starts_with("0x04"));
        assert_eq!(tx.tx_hash.len(), 66);
        assert_eq!(tx.nonce, 5);
    }

    #[test]
    fn type4_tx_rejects_empty_authorization_list() {
        let sponsor = Signer::from_private_key(&[0x11; 32], 1).unwrap();
        let err = sign_eip7702_type4_tx(
            &sponsor,
            0,
            1,
            2,
            21_000,
            "0x3333333333333333333333333333333333333333",
            0,
            &[],
            &[],
            &[],
        );
        assert!(err.is_err());
    }
}
