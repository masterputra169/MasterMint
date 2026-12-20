pub mod geyser;
pub use geyser::{
    GeyserCommitment, GeyserEvent, GeyserStreamConfig, build_ws_subscribe_frames,
    build_yellowstone_subscribe_json, parse_ws_notification, spawn_solana_stream,
};

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const DEFAULT_SOLANA_MAINNET_RPC: &str = "https://api.mainnet-beta.solana.com";
pub const DEFAULT_SOLANA_DEVNET_RPC: &str = "https://api.devnet.solana.com";
pub const JITO_MAINNET_BLOCK_ENGINE: &str = "https://mainnet.block-engine.jito.wtf/api/v1/bundles";

pub const SYSTEM_PROGRAM_ID: &str = "11111111111111111111111111111111";
pub const COMPUTE_BUDGET_PROGRAM_ID: &str = "ComputeBudget111111111111111111111111111111";
pub const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const ASSOCIATED_TOKEN_PROGRAM_ID: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const TOKEN_METADATA_PROGRAM_ID: &str = "metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s";
pub const CANDY_MACHINE_V3_PROGRAM_ID: &str = "CndyV3LdqHUfDLmE5naZjVN8rBZz4tqhdefbAnjHG3JR";
pub const CANDY_GUARD_PROGRAM_ID: &str = "Guard1JwRhJkVH6XZhzoYxeBVQe872VH6QggF4BWmS9g";
pub const MPL_CORE_CANDY_MACHINE_PROGRAM_ID: &str = "CMACYFENjoBMHzapRXyo1JZkVS6EtaDDzkjMrmQLvr4J";
pub const MPL_CORE_CANDY_GUARD_PROGRAM_ID: &str = "CMAGAKJ67e9hRZgfC5SFTbZH8MgEmtqazKXjmkaJjWTJ";
pub const MPL_CORE_PROGRAM_ID: &str = "CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d";
pub const MAX_SOLANA_TX_BYTES: usize = 1232;
pub const SYSVAR_INSTRUCTIONS_ID: &str = "Sysvar1nstructions1111111111111111111111111";
pub const SYSVAR_SLOT_HASHES_ID: &str = "SysvarS1otHashes111111111111111111111111111";

pub const JITO_TIP_ACCOUNTS: &[&str] = &[
    "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5",
    "HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe",
    "Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY",
    "ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49",
    "DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh",
    "ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt",
    "DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL",
    "3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT",
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SolanaPubkey(pub [u8; 32]);

impl SolanaPubkey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_base58(&self) -> String {
        bs58::encode(&self.0).into_string()
    }

    /// Authentic Solana Program Derived Address (`findProgramAddress`) derivation.
    /// Searches bumps `255..=0` until SHA-256(seeds || bump || program_id || "ProgramDerivedAddress")
    /// falls off the Ed25519 curve.
    pub fn find_program_address(
        seeds: &[&[u8]],
        program_id: &SolanaPubkey,
    ) -> anyhow::Result<(Self, u8)> {
        for bump in (0u8..=255).rev() {
            let mut hasher = Sha256::new();
            for seed in seeds {
                hasher.update(seed);
            }
            hasher.update([bump]);
            hasher.update(program_id.as_bytes());
            hasher.update(b"ProgramDerivedAddress");
            let hash: [u8; 32] = hasher.finalize().into();
            // A valid PDA must NOT lie on the Ed25519 curve.
            if VerifyingKey::from_bytes(&hash).is_err() {
                return Ok((SolanaPubkey(hash), bump));
            }
        }
        bail!("unable to derive valid off-curve Solana PDA")
    }
}

impl FromStr for SolanaPubkey {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let decoded = bs58::decode(s.trim())
            .into_vec()
            .with_context(|| format!("invalid base58 Solana pubkey `{s}`"))?;
        if decoded.len() != 32 {
            bail!(
                "invalid Solana pubkey length: expected 32 bytes, got {}",
                decoded.len()
            );
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&decoded);
        Ok(Self(arr))
    }
}

impl fmt::Display for SolanaPubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_base58())
    }
}

impl fmt::Debug for SolanaPubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SolanaPubkey({})", self.to_base58())
    }
}

impl Serialize for SolanaPubkey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_base58())
    }
}

impl<'de> Deserialize<'de> for SolanaPubkey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        SolanaPubkey::from_str(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone)]
pub struct SolanaKeypair {
    signing: SigningKey,
}

impl SolanaKeypair {
    pub fn generate() -> Self {
        let mut csprng = OsRng;
        let signing = SigningKey::generate(&mut csprng);
        Self { signing }
    }

    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            signing: SigningKey::from_bytes(&seed),
        }
    }

    /// Parses either a Solana CLI JSON byte array (`[12, 34, ...]`) or Base58 secret (32 or 64 bytes).
    pub fn from_any(input: &str) -> anyhow::Result<Self> {
        let trimmed = input.trim();
        if trimmed.starts_with('[') {
            let bytes: Vec<u8> = serde_json::from_str(trimmed)
                .context("failed to parse Solana JSON keypair byte array")?;
            return Self::from_secret_bytes(&bytes);
        }
        let decoded = bs58::decode(trimmed)
            .into_vec()
            .context("invalid Base58 Solana secret key")?;
        Self::from_secret_bytes(&decoded)
    }

    pub fn from_secret_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        match bytes.len() {
            32 => {
                let mut seed = [0u8; 32];
                seed.copy_from_slice(bytes);
                Ok(Self::from_seed(seed))
            }
            64 => {
                let mut seed = [0u8; 32];
                seed.copy_from_slice(&bytes[..32]);
                Ok(Self::from_seed(seed))
            }
            other => bail!("expected 32-byte or 64-byte Solana keypair, got {other} bytes"),
        }
    }

    pub fn pubkey(&self) -> SolanaPubkey {
        SolanaPubkey(self.signing.verifying_key().to_bytes())
    }

    pub fn to_base58(&self) -> String {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(self.signing.as_bytes());
        full[32..].copy_from_slice(self.signing.verifying_key().as_bytes());
        bs58::encode(full).into_string()
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMeta {
    pub pubkey: SolanaPubkey,
    pub is_signer: bool,
    pub is_writable: bool,
}

impl AccountMeta {
    pub fn new(pubkey: SolanaPubkey, is_signer: bool) -> Self {
        Self {
            pubkey,
            is_signer,
            is_writable: true,
        }
    }

    pub fn new_readonly(pubkey: SolanaPubkey, is_signer: bool) -> Self {
        Self {
            pubkey,
            is_signer,
            is_writable: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub program_id: SolanaPubkey,
    pub accounts: Vec<AccountMeta>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct SignedSolanaTx {
    pub raw_bytes: Vec<u8>,
    pub signature: String,
    pub base64: String,
    pub base58: String,
}

/// Computes an Anchor 8-byte instruction discriminator: `sha256("global:<name>")[..8]`.
pub fn anchor_discriminator(name: &str) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(format!("global:{name}").as_bytes());
    let hash = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&hash[..8]);
    out
}

pub fn encode_compact_u16(mut value: u16, out: &mut Vec<u8>) {
    loop {
        let mut elem = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(elem);
            break;
        }
        elem |= 0x80;
        out.push(elem);
    }
}

/// Builds and signs a wire-format Solana Legacy Transaction.
pub fn build_and_sign_transaction(
    instructions: &[Instruction],
    fee_payer: &SolanaPubkey,
    recent_blockhash: &str,
    signers: &[&SolanaKeypair],
) -> anyhow::Result<SignedSolanaTx> {
    let blockhash_bytes = bs58::decode(recent_blockhash.trim())
        .into_vec()
        .context("invalid base58 recentBlockhash")?;
    if blockhash_bytes.len() != 32 {
        bail!("recentBlockhash must decode to 32 bytes");
    }

    // Merge account privileges across all instructions.
    let mut meta_map: HashMap<SolanaPubkey, (bool, bool)> = HashMap::new();
    meta_map.insert(*fee_payer, (true, true));
    for ix in instructions {
        meta_map.entry(ix.program_id).or_insert((false, false));
        for acc in &ix.accounts {
            let entry = meta_map.entry(acc.pubkey).or_insert((false, false));
            entry.0 |= acc.is_signer;
            entry.1 |= acc.is_writable;
        }
    }

    // Sort accounts per Solana spec:
    // 1. fee_payer first (always writable signer)
    // 2. writable signers
    // 3. readonly signers
    // 4. writable non-signers
    // 5. readonly non-signers
    let mut writable_signers = vec![*fee_payer];
    let mut readonly_signers = Vec::new();
    let mut writable_non_signers = Vec::new();
    let mut readonly_non_signers = Vec::new();

    for (pk, (is_signer, is_writable)) in &meta_map {
        if pk == fee_payer {
            continue;
        }
        match (*is_signer, *is_writable) {
            (true, true) => writable_signers.push(*pk),
            (true, false) => readonly_signers.push(*pk),
            (false, true) => writable_non_signers.push(*pk),
            (false, false) => readonly_non_signers.push(*pk),
        }
    }
    writable_signers[1..].sort();
    readonly_signers.sort();
    writable_non_signers.sort();
    readonly_non_signers.sort();

    let num_required_signatures = u8::try_from(writable_signers.len() + readonly_signers.len())
        .map_err(|_| anyhow!("too many required signers (exceeds 255)"))?;
    let num_readonly_signed_accounts = u8::try_from(readonly_signers.len())
        .map_err(|_| anyhow!("too many readonly signed accounts (exceeds 255)"))?;
    let num_readonly_unsigned_accounts = u8::try_from(readonly_non_signers.len())
        .map_err(|_| anyhow!("too many readonly unsigned accounts (exceeds 255)"))?;

    let mut account_keys = Vec::with_capacity(meta_map.len());
    account_keys.extend_from_slice(&writable_signers);
    account_keys.extend_from_slice(&readonly_signers);
    account_keys.extend_from_slice(&writable_non_signers);
    account_keys.extend_from_slice(&readonly_non_signers);

    if account_keys.len() > u8::MAX as usize {
        bail!(
            "transaction references {} unique accounts (exceeds legacy limit of 255)",
            account_keys.len()
        );
    }

    let index_of = |pk: &SolanaPubkey| -> anyhow::Result<u8> {
        let idx = account_keys
            .iter()
            .position(|k| k == pk)
            .ok_or_else(|| anyhow!("account {pk} missing from compiled key list"))?;
        u8::try_from(idx).map_err(|_| anyhow!("account index {idx} exceeds 255"))
    };

    // Serialize Message
    let mut message = Vec::new();
    message.push(num_required_signatures);
    message.push(num_readonly_signed_accounts);
    message.push(num_readonly_unsigned_accounts);
    encode_compact_u16(account_keys.len() as u16, &mut message);
    for key in &account_keys {
        message.extend_from_slice(key.as_bytes());
    }
    message.extend_from_slice(&blockhash_bytes);

    encode_compact_u16(instructions.len() as u16, &mut message);
    for ix in instructions {
        message.push(index_of(&ix.program_id)?);
        encode_compact_u16(ix.accounts.len() as u16, &mut message);
        for acc in &ix.accounts {
            message.push(index_of(&acc.pubkey)?);
        }
        encode_compact_u16(ix.data.len() as u16, &mut message);
        message.extend_from_slice(&ix.data);
    }

    // Collect signatures in exact account_keys order for all required signers.
    let mut signatures = Vec::with_capacity(num_required_signatures as usize);
    for signer_pk in account_keys.iter().take(num_required_signatures as usize) {
        let kp = signers
            .iter()
            .find(|s| &s.pubkey() == signer_pk)
            .ok_or_else(|| anyhow!("missing signer keypair for required signer {signer_pk}"))?;
        signatures.push(kp.sign(&message));
    }

    let mut raw_bytes = Vec::new();
    encode_compact_u16(signatures.len() as u16, &mut raw_bytes);
    for sig in &signatures {
        raw_bytes.extend_from_slice(sig);
    }
    raw_bytes.extend_from_slice(&message);

    if raw_bytes.len() > MAX_SOLANA_TX_BYTES {
        bail!(
            "serialized Solana transaction size {} bytes exceeds {} byte MTU",
            raw_bytes.len(),
            MAX_SOLANA_TX_BYTES
        );
    }

    let primary_sig = signatures
        .first()
        .map(|s| bs58::encode(s).into_string())
        .unwrap_or_default();

    Ok(SignedSolanaTx {
        base64: BASE64_STANDARD.encode(&raw_bytes),
        base58: bs58::encode(&raw_bytes).into_string(),
        raw_bytes,
        signature: primary_sig,
    })
}

/// `ComputeBudgetProgram::SetComputeUnitLimit(units)`
pub fn compute_budget_set_limit(units: u32) -> anyhow::Result<Instruction> {
    let mut data = Vec::with_capacity(5);
    data.push(2u8);
    data.extend_from_slice(&units.to_le_bytes());
    Ok(Instruction {
        program_id: SolanaPubkey::from_str(COMPUTE_BUDGET_PROGRAM_ID)?,
        accounts: Vec::new(),
        data,
    })
}

/// `ComputeBudgetProgram::SetComputeUnitPrice(micro_lamports)`
pub fn compute_budget_set_price(micro_lamports: u64) -> anyhow::Result<Instruction> {
    let mut data = Vec::with_capacity(9);
    data.push(3u8);
    data.extend_from_slice(&micro_lamports.to_le_bytes());
    Ok(Instruction {
        program_id: SolanaPubkey::from_str(COMPUTE_BUDGET_PROGRAM_ID)?,
        accounts: Vec::new(),
        data,
    })
}

/// `SystemProgram::Transfer { lamports }` — also used to attach Jito Block Engine tips.
pub fn system_transfer(
    from: SolanaPubkey,
    to: SolanaPubkey,
    lamports: u64,
) -> anyhow::Result<Instruction> {
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes()); // Transfer instruction index = 2
    data.extend_from_slice(&lamports.to_le_bytes());
    Ok(Instruction {
        program_id: SolanaPubkey::from_str(SYSTEM_PROGRAM_ID)?,
        accounts: vec![AccountMeta::new(from, true), AccountMeta::new(to, false)],
        data,
    })
}

pub fn associated_token_address(
    owner: &SolanaPubkey,
    mint: &SolanaPubkey,
) -> anyhow::Result<SolanaPubkey> {
    let token_prog = SolanaPubkey::from_str(TOKEN_PROGRAM_ID)?;
    let ata_prog = SolanaPubkey::from_str(ASSOCIATED_TOKEN_PROGRAM_ID)?;
    let (ata, _) = SolanaPubkey::find_program_address(
        &[owner.as_bytes(), token_prog.as_bytes(), mint.as_bytes()],
        &ata_prog,
    )?;
    Ok(ata)
}

pub fn metadata_pda(mint: &SolanaPubkey) -> anyhow::Result<SolanaPubkey> {
    let meta_prog = SolanaPubkey::from_str(TOKEN_METADATA_PROGRAM_ID)?;
    let (pda, _) = SolanaPubkey::find_program_address(
        &[b"metadata", meta_prog.as_bytes(), mint.as_bytes()],
        &meta_prog,
    )?;
    Ok(pda)
}

pub fn master_edition_pda(mint: &SolanaPubkey) -> anyhow::Result<SolanaPubkey> {
    let meta_prog = SolanaPubkey::from_str(TOKEN_METADATA_PROGRAM_ID)?;
    let (pda, _) = SolanaPubkey::find_program_address(
        &[
            b"metadata",
            meta_prog.as_bytes(),
            mint.as_bytes(),
            b"edition",
        ],
        &meta_prog,
    )?;
    Ok(pda)
}

pub fn candy_machine_authority_pda(
    candy_machine: &SolanaPubkey,
    is_core: bool,
) -> anyhow::Result<SolanaPubkey> {
    let program = if is_core {
        SolanaPubkey::from_str(MPL_CORE_CANDY_MACHINE_PROGRAM_ID)?
    } else {
        SolanaPubkey::from_str(CANDY_MACHINE_V3_PROGRAM_ID)?
    };
    let (pda, _) = SolanaPubkey::find_program_address(
        &[b"candy_machine", candy_machine.as_bytes()],
        &program,
    )?;
    Ok(pda)
}

/// Builds a Metaplex Candy Guard `mint_v2` (Candy Machine v3) or `mint_v1` (MPL Core) instruction.
#[allow(clippy::too_many_arguments)]
pub fn build_candy_guard_mint_instruction(
    candy_guard: SolanaPubkey,
    candy_machine: SolanaPubkey,
    collection_mint: SolanaPubkey,
    collection_update_authority: SolanaPubkey,
    payer: SolanaPubkey,
    nft_mint: SolanaPubkey,
    is_core: bool,
    group_label: Option<&str>,
    mint_args: &[u8],
) -> anyhow::Result<Instruction> {
    build_candy_guard_mint_instruction_with_guards(
        candy_guard,
        candy_machine,
        collection_mint,
        collection_update_authority,
        payer,
        nft_mint,
        is_core,
        group_label,
        mint_args,
        &[],
    )
}

/// Builds a Metaplex Candy Guard `mint_v2` (Candy Machine v3) or `mint_v1` (MPL Core) instruction
/// with optional guard `mint_args` and `remaining_accounts`.
#[allow(clippy::too_many_arguments)]
pub fn build_candy_guard_mint_instruction_with_guards(
    candy_guard: SolanaPubkey,
    candy_machine: SolanaPubkey,
    collection_mint: SolanaPubkey,
    collection_update_authority: SolanaPubkey,
    payer: SolanaPubkey,
    nft_mint: SolanaPubkey,
    is_core: bool,
    group_label: Option<&str>,
    mint_args: &[u8],
    remaining_accounts: &[AccountMeta],
) -> anyhow::Result<Instruction> {
    let cm_program = if is_core {
        SolanaPubkey::from_str(MPL_CORE_CANDY_MACHINE_PROGRAM_ID)?
    } else {
        SolanaPubkey::from_str(CANDY_MACHINE_V3_PROGRAM_ID)?
    };
    let guard_program = if is_core {
        SolanaPubkey::from_str(MPL_CORE_CANDY_GUARD_PROGRAM_ID)?
    } else {
        SolanaPubkey::from_str(CANDY_GUARD_PROGRAM_ID)?
    };
    let cm_authority_pda = candy_machine_authority_pda(&candy_machine, is_core)?;
    let system_program = SolanaPubkey::from_str(SYSTEM_PROGRAM_ID)?;
    let sysvar_instructions = SolanaPubkey::from_str(SYSVAR_INSTRUCTIONS_ID)?;
    let sysvar_slot_hashes = SolanaPubkey::from_str(SYSVAR_SLOT_HASHES_ID)?;

    let mut data = Vec::new();
    let disc = if is_core {
        anchor_discriminator("mint_v1")
    } else {
        anchor_discriminator("mint_v2")
    };
    data.extend_from_slice(&disc);
    // Borsh `mint_args: Vec<u8>`
    data.extend_from_slice(&(mint_args.len() as u32).to_le_bytes());
    data.extend_from_slice(mint_args);
    // Borsh `label: Option<String>`
    match group_label.filter(|s| !s.trim().is_empty()) {
        Some(lbl) => {
            data.push(1u8);
            data.extend_from_slice(&(lbl.len() as u32).to_le_bytes());
            data.extend_from_slice(lbl.as_bytes());
        }
        None => data.push(0u8),
    }

    let mut accounts = if is_core {
        let mpl_core = SolanaPubkey::from_str(MPL_CORE_PROGRAM_ID)?;
        vec![
            AccountMeta::new_readonly(candy_guard, false),
            AccountMeta::new_readonly(cm_program, false),
            AccountMeta::new(candy_machine, false),
            AccountMeta::new(cm_authority_pda, false),
            AccountMeta::new(payer, true),
            AccountMeta::new_readonly(payer, true), // minter
            AccountMeta::new(nft_mint, true),       // asset signer
            AccountMeta::new(collection_mint, false),
            AccountMeta::new_readonly(mpl_core, false),
            AccountMeta::new_readonly(system_program, false),
            AccountMeta::new_readonly(sysvar_instructions, false),
            AccountMeta::new_readonly(sysvar_slot_hashes, false),
        ]
    } else {
        let token_program = SolanaPubkey::from_str(TOKEN_PROGRAM_ID)?;
        let ata_program = SolanaPubkey::from_str(ASSOCIATED_TOKEN_PROGRAM_ID)?;
        let token_meta_program = SolanaPubkey::from_str(TOKEN_METADATA_PROGRAM_ID)?;
        let nft_metadata = metadata_pda(&nft_mint)?;
        let nft_master_edition = master_edition_pda(&nft_mint)?;
        let nft_ata = associated_token_address(&payer, &nft_mint)?;
        let collection_metadata = metadata_pda(&collection_mint)?;
        let collection_master_edition = master_edition_pda(&collection_mint)?;

        vec![
            AccountMeta::new_readonly(candy_guard, false),
            AccountMeta::new_readonly(cm_program, false),
            AccountMeta::new(candy_machine, false),
            AccountMeta::new(cm_authority_pda, false),
            AccountMeta::new(payer, true),
            AccountMeta::new_readonly(payer, true), // minter
            AccountMeta::new(nft_mint, true),
            AccountMeta::new_readonly(payer, true), // nftMintAuthority
            AccountMeta::new(nft_metadata, false),
            AccountMeta::new(nft_master_edition, false),
            AccountMeta::new(nft_ata, false),
            // Anchor optional account placeholders (`None` => guard program ID):
            AccountMeta::new_readonly(guard_program, false), // token_record (optional)
            AccountMeta::new_readonly(guard_program, false), // collection_delegate_record (optional)
            AccountMeta::new_readonly(collection_mint, false),
            AccountMeta::new(collection_metadata, false),
            AccountMeta::new_readonly(collection_master_edition, false),
            AccountMeta::new_readonly(collection_update_authority, false),
            AccountMeta::new_readonly(token_meta_program, false),
            AccountMeta::new_readonly(token_program, false),
            AccountMeta::new_readonly(ata_program, false),
            AccountMeta::new_readonly(system_program, false),
            AccountMeta::new_readonly(sysvar_instructions, false),
            AccountMeta::new_readonly(sysvar_slot_hashes, false),
        ]
    };

    accounts.extend_from_slice(remaining_accounts);

    Ok(Instruction {
        program_id: guard_program,
        accounts,
        data,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandyMachineInfo {
    pub address: String,
    pub program_owner: String,
    pub standard: String,
    pub authority: String,
    pub mint_authority: String,
    pub collection_mint: String,
    pub items_redeemed: u64,
    pub items_available: u64,
    pub has_candy_guard: bool,
    pub candy_guard: Option<String>,
    pub remaining: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolanaMintRequest {
    pub rpc_url: String,
    pub jito_url: Option<String>,
    pub candy_machine: String,
    pub candy_guard: Option<String>,
    pub collection_mint: Option<String>,
    pub collection_update_authority: Option<String>,
    pub group_label: Option<String>,
    pub compute_unit_limit: u32,
    pub compute_unit_price_micro_lamports: u64,
    pub jito_tip_lamports: u64,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolanaMintOutcome {
    pub wallet: String,
    pub nft_mint: String,
    pub candy_machine: String,
    pub standard: String,
    pub dry_run: bool,
    pub routed_via_jito: bool,
    pub signature: String,
    pub jito_bundle_id: Option<String>,
    pub simulated_ok: bool,
    pub units_consumed: Option<u64>,
    pub logs: Vec<String>,
    pub error: Option<String>,
    pub explorer_url: String,
}

#[derive(Debug, Clone)]
pub struct SolanaClient {
    rpc_url: String,
    jito_url: String,
    http: reqwest::Client,
}

impl SolanaClient {
    pub fn new(rpc_url: impl Into<String>) -> Self {
        Self::with_jito(rpc_url, JITO_MAINNET_BLOCK_ENGINE)
    }

    pub fn with_jito(rpc_url: impl Into<String>, jito_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            rpc_url: rpc_url.into(),
            jito_url: jito_url.into(),
            http,
        }
    }

    async fn rpc_call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let resp: Value = self
            .http
            .post(&self.rpc_url)
            .json(&payload)
            .send()
            .await
            .with_context(|| format!("Solana RPC `{method}` request failed"))?
            .error_for_status()
            .with_context(|| format!("Solana RPC `{method}` returned HTTP error"))?
            .json()
            .await
            .context("invalid JSON from Solana RPC")?;
        if let Some(err) = resp.get("error") {
            bail!("Solana RPC `{method}` error: {err}");
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn get_balance_lamports(&self, pubkey: &SolanaPubkey) -> anyhow::Result<u64> {
        let res = self
            .rpc_call("getBalance", json!([pubkey.to_base58()]))
            .await?;
        res.get("value")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("missing `value` in getBalance response"))
    }

    pub async fn get_latest_blockhash(&self) -> anyhow::Result<String> {
        let res = self
            .rpc_call("getLatestBlockhash", json!([{"commitment": "processed"}]))
            .await?;
        res.pointer("/value/blockhash")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| anyhow!("missing blockhash in getLatestBlockhash response"))
    }

    /// Inspects an on-chain Metaplex Candy Machine v3 or MPL Core Candy Machine account.
    pub async fn inspect_candy_machine(
        &self,
        candy_machine_addr: &str,
    ) -> anyhow::Result<CandyMachineInfo> {
        let cm_pk = SolanaPubkey::from_str(candy_machine_addr)?;
        let res = self
            .rpc_call(
                "getAccountInfo",
                json!([cm_pk.to_base58(), {"encoding": "base64"}]),
            )
            .await?;
        let value = res.get("value").filter(|v| !v.is_null()).ok_or_else(|| {
            anyhow!("Candy Machine account `{candy_machine_addr}` not found on chain")
        })?;

        let owner = value
            .get("owner")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let data_b64 = value
            .pointer("/data/0")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("missing base64 account data for `{candy_machine_addr}`"))?;
        let raw = BASE64_STANDARD
            .decode(data_b64)
            .context("invalid base64 in getAccountInfo")?;

        decode_candy_machine_account(&cm_pk.to_base58(), &owner, &raw)
    }

    pub async fn simulate_transaction(
        &self,
        tx_base64: &str,
    ) -> anyhow::Result<(bool, Option<u64>, Vec<String>, Option<String>)> {
        let res = self
            .rpc_call(
                "simulateTransaction",
                json!([
                    tx_base64,
                    {
                        "encoding": "base64",
                        "sigVerify": false,
                        "replaceRecentBlockhash": true
                    }
                ]),
            )
            .await?;
        let value = res.get("value").cloned().unwrap_or(Value::Null);
        let err = value
            .get("err")
            .filter(|v| !v.is_null())
            .map(|v| v.to_string());
        let units = value.get("unitsConsumed").and_then(|v| v.as_u64());
        let logs = value
            .get("logs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok((err.is_none(), units, logs, err))
    }

    pub async fn send_transaction(&self, tx_base64: &str) -> anyhow::Result<String> {
        let res = self
            .rpc_call(
                "sendTransaction",
                json!([
                    tx_base64,
                    {
                        "encoding": "base64",
                        "skipPreflight": true,
                        "maxRetries": 3
                    }
                ]),
            )
            .await?;
        res.as_str()
            .map(ToString::to_string)
            .ok_or_else(|| anyhow!("missing signature from sendTransaction"))
    }

    /// Submits one or more base58/base64 transactions atomically to the Jito Block Engine.
    pub async fn send_jito_bundle(&self, base58_txs: &[String]) -> anyhow::Result<String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "sendBundle",
            "params": [base58_txs],
        });
        let resp: Value = self
            .http
            .post(&self.jito_url)
            .json(&payload)
            .send()
            .await
            .context("Jito sendBundle HTTP request failed")?
            .error_for_status()
            .context("Jito Block Engine returned HTTP error")?
            .json()
            .await
            .context("invalid JSON from Jito Block Engine")?;
        if let Some(err) = resp.get("error") {
            bail!("Jito sendBundle error: {err}");
        }
        resp.get("result")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| anyhow!("missing bundle id from Jito sendBundle"))
    }

    /// End-to-end Candy Machine mint (Inspect -> Build ComputeBudget + Candy Guard Mint + Optional Jito Tip -> Simulate or Broadcast).
    pub async fn mint_candy_machine(
        &self,
        payer: &SolanaKeypair,
        req: &SolanaMintRequest,
    ) -> anyhow::Result<SolanaMintOutcome> {
        self.mint_candy_machine_with_guards(payer, req, &[], &[])
            .await
    }

    /// End-to-end Candy Machine mint with optional guard `mint_args` and `remaining_accounts`.
    pub async fn mint_candy_machine_with_guards(
        &self,
        payer: &SolanaKeypair,
        req: &SolanaMintRequest,
        mint_args: &[u8],
        remaining_accounts: &[AccountMeta],
    ) -> anyhow::Result<SolanaMintOutcome> {
        let info = self.inspect_candy_machine(&req.candy_machine).await?;
        let is_core = info.standard == "mpl-core-candy-machine";

        let cm_pk = SolanaPubkey::from_str(&req.candy_machine)?;
        let guard_str = req
            .candy_guard
            .as_deref()
            .or(info.candy_guard.as_deref())
            .unwrap_or(&info.mint_authority);
        let candy_guard = SolanaPubkey::from_str(guard_str)?;
        let collection_mint = SolanaPubkey::from_str(
            req.collection_mint
                .as_deref()
                .unwrap_or(&info.collection_mint),
        )?;
        let collection_authority = SolanaPubkey::from_str(
            req.collection_update_authority
                .as_deref()
                .unwrap_or(&info.authority),
        )?;

        let nft_mint_kp = SolanaKeypair::generate();
        let mut instructions = Vec::new();
        if req.compute_unit_limit > 0 {
            instructions.push(compute_budget_set_limit(req.compute_unit_limit)?);
        }
        if req.compute_unit_price_micro_lamports > 0 {
            instructions.push(compute_budget_set_price(
                req.compute_unit_price_micro_lamports,
            )?);
        }
        instructions.push(build_candy_guard_mint_instruction_with_guards(
            candy_guard,
            cm_pk,
            collection_mint,
            collection_authority,
            payer.pubkey(),
            nft_mint_kp.pubkey(),
            is_core,
            req.group_label.as_deref(),
            mint_args,
            remaining_accounts,
        )?);

        let use_jito = req.jito_tip_lamports > 0;
        if use_jito {
            let tip_idx = (payer.pubkey().0[0] as usize) % JITO_TIP_ACCOUNTS.len();
            let tip_acct = SolanaPubkey::from_str(JITO_TIP_ACCOUNTS[tip_idx])?;
            instructions.push(system_transfer(
                payer.pubkey(),
                tip_acct,
                req.jito_tip_lamports,
            )?);
        }

        let blockhash = self.get_latest_blockhash().await?;
        let signed = build_and_sign_transaction(
            &instructions,
            &payer.pubkey(),
            &blockhash,
            &[payer, &nft_mint_kp],
        )?;

        let explorer_url = format!("https://solscan.io/tx/{}", signed.signature);
        if req.dry_run {
            let (ok, units, logs, err) = self.simulate_transaction(&signed.base64).await?;
            return Ok(SolanaMintOutcome {
                wallet: payer.pubkey().to_base58(),
                nft_mint: nft_mint_kp.pubkey().to_base58(),
                candy_machine: req.candy_machine.clone(),
                standard: info.standard,
                dry_run: true,
                routed_via_jito: use_jito,
                signature: signed.signature,
                jito_bundle_id: None,
                simulated_ok: ok,
                units_consumed: units,
                logs,
                error: err,
                explorer_url,
            });
        }

        if use_jito {
            let bundle_id = self
                .send_jito_bundle(std::slice::from_ref(&signed.base58))
                .await?;
            Ok(SolanaMintOutcome {
                wallet: payer.pubkey().to_base58(),
                nft_mint: nft_mint_kp.pubkey().to_base58(),
                candy_machine: req.candy_machine.clone(),
                standard: info.standard,
                dry_run: false,
                routed_via_jito: true,
                signature: signed.signature,
                jito_bundle_id: Some(bundle_id),
                simulated_ok: true,
                units_consumed: None,
                logs: vec!["Submitted atomically to Jito Block Engine".to_string()],
                error: None,
                explorer_url,
            })
        } else {
            let sig = self.send_transaction(&signed.base64).await?;
            let live_explorer = format!("https://solscan.io/tx/{sig}");
            Ok(SolanaMintOutcome {
                wallet: payer.pubkey().to_base58(),
                nft_mint: nft_mint_kp.pubkey().to_base58(),
                candy_machine: req.candy_machine.clone(),
                standard: info.standard,
                dry_run: false,
                routed_via_jito: false,
                signature: sig,
                jito_bundle_id: None,
                simulated_ok: true,
                units_consumed: None,
                logs: vec!["Submitted directly to Solana RPC".to_string()],
                error: None,
                explorer_url: live_explorer,
            })
        }
    }
}

/// Decodes Candy Machine v3 / MPL Core Candy Machine account binary layout:
/// - `[0..8]`: Anchor discriminator
/// - For Candy Machine v3 (`CndyV3...`):
///   - `[8..16]`: `features: u64`
///   - `[16..48]`: `authority: Pubkey`
///   - `[48..80]`: `mint_authority: Pubkey`
///   - `[80..112]`: `collection_mint: Pubkey`
///   - `[112..120]`: `items_redeemed: u64`
///   - `[120..128]`: `data.items_available: u64`
/// - For MPL Core Candy Machine (`CMACYF...`):
///   - `[8..40]`: `authority: Pubkey`
///   - `[40..72]`: `mint_authority: Pubkey`
///   - `[72..104]`: `collection_mint: Pubkey`
///   - `[104..112]`: `items_redeemed: u64`
///   - `[112..120]`: `data.items_available: u64`
pub fn decode_candy_machine_account(
    address: &str,
    owner: &str,
    raw: &[u8],
) -> anyhow::Result<CandyMachineInfo> {
    let is_core = owner == MPL_CORE_CANDY_MACHINE_PROGRAM_ID;
    let offset = if is_core { 8usize } else { 16usize };
    if raw.len() < offset + 32 * 3 + 16 {
        bail!(
            "account `{address}` data too short ({} bytes) for Candy Machine layout",
            raw.len()
        );
    }

    let read_pk = |start: usize| -> SolanaPubkey {
        let mut buf = [0u8; 32];
        buf.copy_from_slice(&raw[start..start + 32]);
        SolanaPubkey(buf)
    };
    let read_u64 = |start: usize| -> u64 {
        let mut buf = [0u8; 8];
        buf.copy_from_slice(&raw[start..start + 8]);
        u64::from_le_bytes(buf)
    };

    let authority = read_pk(offset);
    let mint_authority = read_pk(offset + 32);
    let collection_mint = read_pk(offset + 64);
    let items_redeemed = read_u64(offset + 96);
    let items_available = read_u64(offset + 104);

    let has_candy_guard = mint_authority != authority;
    let candy_guard = has_candy_guard.then(|| mint_authority.to_base58());
    let remaining = items_available.saturating_sub(items_redeemed);

    let standard = if is_core {
        "mpl-core-candy-machine"
    } else if owner == CANDY_MACHINE_V3_PROGRAM_ID {
        "candy-machine-v3"
    } else {
        "solana-custom-program"
    };

    Ok(CandyMachineInfo {
        address: address.to_string(),
        program_owner: owner.to_string(),
        standard: standard.to_string(),
        authority: authority.to_base58(),
        mint_authority: mint_authority.to_base58(),
        collection_mint: collection_mint.to_base58(),
        items_redeemed,
        items_available,
        has_candy_guard,
        candy_guard,
        remaining,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    #[test]
    fn keypair_roundtrip_base58_and_json_array() {
        let kp = SolanaKeypair::generate();
        let b58 = kp.to_base58();
        let from_b58 = SolanaKeypair::from_any(&b58).unwrap();
        assert_eq!(kp.pubkey(), from_b58.pubkey());

        let decoded = bs58::decode(&b58).into_vec().unwrap();
        let json_arr = serde_json::to_string(&decoded).unwrap();
        let from_json = SolanaKeypair::from_any(&json_arr).unwrap();
        assert_eq!(kp.pubkey(), from_json.pubkey());
    }

    #[test]
    fn pda_derivation_finds_off_curve_address() {
        let cm = SolanaKeypair::generate().pubkey();
        let pda = candy_machine_authority_pda(&cm, false).unwrap();
        assert!(VerifyingKey::from_bytes(pda.as_bytes()).is_err());
    }

    #[test]
    fn wire_transaction_serialization_and_signing() {
        let payer = SolanaKeypair::generate();
        let recipient = SolanaKeypair::generate().pubkey();
        let blockhash = bs58::encode([7u8; 32]).into_string();
        let ixs = vec![
            compute_budget_set_limit(400_000).unwrap(),
            compute_budget_set_price(50_000).unwrap(),
            system_transfer(payer.pubkey(), recipient, 1_000_000).unwrap(),
        ];
        let signed = build_and_sign_transaction(&ixs, &payer.pubkey(), &blockhash, &[&payer])
            .expect("should build & sign");
        assert!(!signed.signature.is_empty());
        assert!(!signed.base64.is_empty());
        assert!(signed.raw_bytes.len() > 100);
    }

    #[tokio::test]
    async fn inspect_and_dry_run_mint_and_jito_bundle_via_mock_rpc() {
        let server = MockServer::start();
        let payer = SolanaKeypair::generate();
        let cm_kp = SolanaKeypair::generate();
        let authority = SolanaKeypair::generate().pubkey();
        let guard = SolanaKeypair::generate().pubkey();
        let collection = SolanaKeypair::generate().pubkey();

        // Construct valid Candy Machine v3 binary account data
        let mut raw = vec![0u8; 160];
        raw[16..48].copy_from_slice(authority.as_bytes());
        raw[48..80].copy_from_slice(guard.as_bytes());
        raw[80..112].copy_from_slice(collection.as_bytes());
        raw[112..120].copy_from_slice(&42u64.to_le_bytes()); // items_redeemed
        raw[120..128].copy_from_slice(&1000u64.to_le_bytes()); // items_available
        let encoded_data = BASE64_STANDARD.encode(&raw);

        server.mock(|when, then| {
            when.method(POST).body_includes("getAccountInfo");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "value": {
                        "owner": CANDY_MACHINE_V3_PROGRAM_ID,
                        "data": [encoded_data, "base64"]
                    }
                }
            }));
        });

        let fake_blockhash = bs58::encode([9u8; 32]).into_string();
        server.mock(|when, then| {
            when.method(POST).body_includes("getLatestBlockhash");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": { "value": { "blockhash": fake_blockhash } }
            }));
        });

        server.mock(|when, then| {
            when.method(POST).body_includes("simulateTransaction");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "value": {
                        "err": null,
                        "unitsConsumed": 185432,
                        "logs": ["Program Guard1JwRhJkVH6XZhzoYxeBVQe872VH6QggF4BWmS9g success"]
                    }
                }
            }));
        });

        server.mock(|when, then| {
            when.method(POST).body_includes("sendBundle");
            then.status(200).json_body(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "jito-bundle-abc123"
            }));
        });

        let client = SolanaClient::with_jito(server.base_url(), server.base_url());
        let info = client
            .inspect_candy_machine(&cm_kp.pubkey().to_base58())
            .await
            .unwrap();
        assert_eq!(info.standard, "candy-machine-v3");
        assert_eq!(info.items_redeemed, 42);
        assert_eq!(info.items_available, 1000);
        assert_eq!(info.remaining, 958);
        assert!(info.has_candy_guard);

        let dry_req = SolanaMintRequest {
            rpc_url: server.base_url(),
            jito_url: Some(server.base_url()),
            candy_machine: cm_kp.pubkey().to_base58(),
            candy_guard: None,
            collection_mint: None,
            collection_update_authority: None,
            group_label: Some("wl".to_string()),
            compute_unit_limit: 400_000,
            compute_unit_price_micro_lamports: 100_000,
            jito_tip_lamports: 1_000_000,
            dry_run: true,
        };
        let dry_out = client.mint_candy_machine(&payer, &dry_req).await.unwrap();
        assert!(dry_out.dry_run);
        assert!(dry_out.simulated_ok);
        assert_eq!(dry_out.units_consumed, Some(185_432));

        let mut live_req = dry_req;
        live_req.dry_run = false;
        let live_out = client.mint_candy_machine(&payer, &live_req).await.unwrap();
        assert!(!live_out.dry_run);
        assert!(live_out.routed_via_jito);
        assert_eq!(
            live_out.jito_bundle_id.as_deref(),
            Some("jito-bundle-abc123")
        );
    }

    #[test]
    fn mpl_core_uses_core_candy_guard_and_mint_v2_includes_optional_placeholders() {
        let guard = SolanaKeypair::generate().pubkey();
        let cm = SolanaKeypair::generate().pubkey();
        let col = SolanaKeypair::generate().pubkey();
        let auth = SolanaKeypair::generate().pubkey();
        let payer = SolanaKeypair::generate().pubkey();
        let mint = SolanaKeypair::generate().pubkey();
        let extra = AccountMeta::new(SolanaKeypair::generate().pubkey(), false);

        // MPL Core must target CMAGAKJ67e9hRZgfC5SFTbZH8MgEmtqazKXjmkaJjWTJ
        let core_ix = build_candy_guard_mint_instruction_with_guards(
            guard,
            cm,
            col,
            auth,
            payer,
            mint,
            true,
            None,
            &[1, 2, 3],
            std::slice::from_ref(&extra),
        )
        .unwrap();
        assert_eq!(
            core_ix.program_id.to_base58(),
            MPL_CORE_CANDY_GUARD_PROGRAM_ID
        );
        assert_eq!(core_ix.accounts.last().unwrap().pubkey, extra.pubkey);

        // Candy Machine v3 mint_v2 must include Anchor optional placeholders at indices 11 & 12
        let v3_ix = build_candy_guard_mint_instruction_with_guards(
            guard,
            cm,
            col,
            auth,
            payer,
            mint,
            false,
            None,
            &[],
            std::slice::from_ref(&extra),
        )
        .unwrap();
        assert_eq!(v3_ix.program_id.to_base58(), CANDY_GUARD_PROGRAM_ID);
        assert_eq!(v3_ix.accounts.len(), 24); // 23 base accounts + 1 remaining account
        assert_eq!(
            v3_ix.accounts[11].pubkey.to_base58(),
            CANDY_GUARD_PROGRAM_ID
        );
        assert_eq!(
            v3_ix.accounts[12].pubkey.to_base58(),
            CANDY_GUARD_PROGRAM_ID
        );
        assert_eq!(v3_ix.accounts[13].pubkey, col);
        assert_eq!(v3_ix.accounts[23].pubkey, extra.pubkey);
    }

    #[test]
    fn build_and_sign_transaction_enforces_mtu_limit() {
        let payer = SolanaKeypair::generate();
        let blockhash = bs58::encode([3u8; 32]).into_string();
        let huge_ix = Instruction {
            program_id: SolanaPubkey::from_str(SYSTEM_PROGRAM_ID).unwrap(),
            accounts: vec![AccountMeta::new(payer.pubkey(), true)],
            data: vec![0xaa; 1300],
        };
        let err = build_and_sign_transaction(&[huge_ix], &payer.pubkey(), &blockhash, &[&payer])
            .unwrap_err();
        assert!(err.to_string().contains("MTU"));
    }
}
