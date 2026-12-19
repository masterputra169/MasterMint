use std::{env, fs};

use aes::cipher::{KeyIvInit, StreamCipher};
use pbkdf2::pbkdf2_hmac_array;
use sha3::{Digest, Keccak256};
use uuid::Uuid;
use wallet::{Keystore, KeystoreCipherParams, KeystoreCrypto, KeystoreKdfParams, Signer};

fn random_bytes(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        out.extend_from_slice(Uuid::new_v4().as_bytes());
    }
    out.truncate(len);
    out
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 {
        eprintln!("usage: gen_keystore <private_key_hex> <password> <output_path>");
        std::process::exit(1);
    }
    let key_hex = args[1].trim_start_matches("0x");
    let password = &args[2];
    let output = &args[3];

    let key_bytes_vec = hex::decode(key_hex)?;
    let key_bytes: [u8; 32] = key_bytes_vec
        .try_into()
        .map_err(|_| anyhow::anyhow!("private key must be 32 bytes"))?;

    let salt = random_bytes(32);
    let iv = random_bytes(16);
    let salt_arr: [u8; 32] = salt
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("salt must be 32 bytes"))?;
    let c = 262144;

    let derived = pbkdf2_hmac_array::<sha2::Sha256, 32>(password.as_bytes(), &salt_arr, c);
    let (enc_key, mac_key) = derived.split_at(16);

    type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
    let mut cipher = Aes128Ctr::new_from_slices(enc_key, &iv)?;
    let mut ciphertext = key_bytes.to_vec();
    cipher.apply_keystream(&mut ciphertext);

    let mut mac_input = Vec::new();
    mac_input.extend_from_slice(mac_key);
    mac_input.extend_from_slice(&ciphertext);
    let mac = Keccak256::digest(&mac_input);

    let signer = Signer::from_private_key(&key_bytes, 1)?;
    let address = signer.address().to_string();

    let keystore = Keystore {
        version: 3,
        id: Uuid::new_v4().to_string(),
        address,
        crypto: KeystoreCrypto {
            cipher: "aes-128-ctr".to_string(),
            ciphertext: hex::encode(&ciphertext),
            cipherparams: KeystoreCipherParams {
                iv: hex::encode(&iv),
            },
            kdf: "pbkdf2".to_string(),
            kdfparams: KeystoreKdfParams {
                dklen: 32,
                salt: hex::encode(&salt),
                c,
                prf: "hmac-sha256".to_string(),
                n: 0,
                r: 0,
                p: 0,
            },
            mac: hex::encode(mac),
        },
    };

    fs::write(output, serde_json::to_string_pretty(&keystore)?)?;
    println!("keystore written to {output}");
    Ok(())
}
