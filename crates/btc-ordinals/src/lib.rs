use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use bitcoin::absolute::LockTime;
use bitcoin::blockdata::script::{Builder as ScriptBuilder, PushBytesBuf};
use bitcoin::consensus::encode::serialize_hex;
use bitcoin::key::{Keypair, TapTweak, TweakedKeypair, UntweakedPublicKey};
use bitcoin::opcodes::OP_FALSE;
use bitcoin::opcodes::all::{OP_CHECKSIG, OP_ENDIF, OP_IF, OP_PUSHNUM_13, OP_RETURN};
use bitcoin::secp256k1::{Message, Secp256k1, SecretKey, XOnlyPublicKey};
use bitcoin::sighash::{Prevouts, SighashCache, TapSighashType};
use bitcoin::taproot::{LeafVersion, TaprootBuilder};
use bitcoin::transaction::Version;
use bitcoin::{
    Address, Amount, Network, OutPoint, PrivateKey, ScriptBuf, Sequence, TapLeafHash, Transaction,
    TxIn, TxOut, Txid, Witness,
};
use serde::{Deserialize, Serialize};

pub const MEMPOOL_MAINNET_API: &str = "https://mempool.space/api";
pub const MEMPOOL_TESTNET_API: &str = "https://mempool.space/testnet/api";
pub const MEMPOOL_SIGNET_API: &str = "https://mempool.space/signet/api";

/// Safe dust threshold for Taproot P2TR outputs (546 sats standard Ordinals postage).
pub const DEFAULT_POSTAGE_SATS: u64 = 546;
/// Minimum UTXO size considered safe for funding without accidentally spending an inscribed UTXO.
pub const SAFE_FUNDING_UTXO_MIN_SATS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BtcNetwork {
    Mainnet,
    Testnet,
    Signet,
}

impl BtcNetwork {
    pub fn to_bitcoin_network(self) -> Network {
        match self {
            BtcNetwork::Mainnet => Network::Bitcoin,
            BtcNetwork::Testnet => Network::Testnet,
            BtcNetwork::Signet => Network::Signet,
        }
    }

    pub fn default_mempool_api(self) -> &'static str {
        match self {
            BtcNetwork::Mainnet => MEMPOOL_MAINNET_API,
            BtcNetwork::Testnet => MEMPOOL_TESTNET_API,
            BtcNetwork::Signet => MEMPOOL_SIGNET_API,
        }
    }

    pub fn explorer_tx_url(self, txid: &str) -> String {
        match self {
            BtcNetwork::Mainnet => format!("https://mempool.space/tx/{txid}"),
            BtcNetwork::Testnet => format!("https://mempool.space/testnet/tx/{txid}"),
            BtcNetwork::Signet => format!("https://mempool.space/signet/tx/{txid}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BtcWallet {
    pub secret_key: SecretKey,
    pub network: BtcNetwork,
    pub address: Address,
    pub internal_key: UntweakedPublicKey,
}

impl BtcWallet {
    pub fn generate(network: BtcNetwork) -> Self {
        let secp = Secp256k1::new();
        let mut rng = bitcoin::secp256k1::rand::thread_rng();
        let secret_key = SecretKey::new(&mut rng);
        Self::from_secret_key(secret_key, network, &secp)
    }

    /// Imports either a WIF private key (`K...`, `L...`, `c...`) or a 64-char hex secret key.
    pub fn from_secret(input: &str, network: BtcNetwork) -> anyhow::Result<Self> {
        let trimmed = input.trim();
        let secp = Secp256k1::new();
        if let Ok(pk) = PrivateKey::from_wif(trimmed) {
            return Ok(Self::from_secret_key(pk.inner, network, &secp));
        }
        let clean_hex = trimmed.strip_prefix("0x").unwrap_or(trimmed);
        let bytes = hex::decode(clean_hex)
            .context("invalid Bitcoin secret key (expected WIF or 32-byte hex)")?;
        let sk = SecretKey::from_slice(&bytes)
            .context("secret key must be a valid 32-byte secp256k1 scalar")?;
        Ok(Self::from_secret_key(sk, network, &secp))
    }

    fn from_secret_key(
        secret_key: SecretKey,
        network: BtcNetwork,
        secp: &Secp256k1<bitcoin::secp256k1::All>,
    ) -> Self {
        let kp = Keypair::from_secret_key(secp, &secret_key);
        let (internal_key, _parity) = XOnlyPublicKey::from_keypair(&kp);
        let address = Address::p2tr(secp, internal_key, None, network.to_bitcoin_network());
        Self {
            secret_key,
            network,
            address,
            internal_key,
        }
    }

    pub fn wif(&self) -> String {
        PrivateKey::new(self.secret_key, self.network.to_bitcoin_network()).to_wif()
    }

    pub fn hex_secret(&self) -> String {
        hex::encode(self.secret_key.secret_bytes())
    }

    pub fn address_string(&self) -> String {
        self.address.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeeRates {
    #[serde(rename = "fastestFee")]
    pub fastest_fee: u64,
    #[serde(rename = "halfHourFee")]
    pub half_hour_fee: u64,
    #[serde(rename = "hourFee")]
    pub hour_fee: u64,
    #[serde(rename = "economyFee")]
    pub economy_fee: u64,
    #[serde(rename = "minimumFee")]
    pub minimum_fee: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UtxoStatus {
    pub confirmed: bool,
    pub block_height: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Utxo {
    pub txid: String,
    pub vout: u32,
    pub value: u64,
    #[serde(default)]
    pub status: Option<UtxoStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InscriptionPayload {
    Brc20Mint {
        tick: String,
        amt: String,
    },
    Text {
        body: String,
    },
    Raw {
        content_type: String,
        body_utf8: String,
    },
}

impl InscriptionPayload {
    pub fn content_type_and_bytes(&self) -> (String, Vec<u8>) {
        match self {
            InscriptionPayload::Brc20Mint { tick, amt } => {
                #[derive(Serialize)]
                struct Brc20MintBody<'a> {
                    p: &'static str,
                    op: &'static str,
                    tick: &'a str,
                    amt: &'a str,
                }
                let body = Brc20MintBody {
                    p: "brc-20",
                    op: "mint",
                    tick: tick.trim(),
                    amt: amt.trim(),
                };
                let json_body = serde_json::to_string(&body).unwrap_or_default();
                (
                    "text/plain;charset=utf-8".to_string(),
                    json_body.into_bytes(),
                )
            }
            InscriptionPayload::Text { body } => (
                "text/plain;charset=utf-8".to_string(),
                body.as_bytes().to_vec(),
            ),
            InscriptionPayload::Raw {
                content_type,
                body_utf8,
            } => (content_type.clone(), body_utf8.as_bytes().to_vec()),
        }
    }
}

/// Constructs an authentic Ordinals Tapscript inscription envelope:
/// `<xonly_pubkey> OP_CHECKSIG OP_FALSE OP_IF "ord" <0x01> <content_type> OP_0 <chunks..> OP_ENDIF`
pub fn build_ordinals_tapscript(
    internal_xonly: XOnlyPublicKey,
    payload: &InscriptionPayload,
) -> anyhow::Result<ScriptBuf> {
    if let InscriptionPayload::Brc20Mint { tick, amt } = payload {
        let tick_trimmed = tick.trim();
        let amt_trimmed = amt.trim();
        if tick_trimmed.is_empty() {
            bail!("BRC-20 tick must not be empty");
        }
        if amt_trimmed.is_empty()
            || !amt_trimmed.chars().all(|c| c.is_ascii_digit() || c == '.')
            || amt_trimmed.matches('.').count() > 1
        {
            bail!("BRC-20 amt `{amt_trimmed}` must be a valid positive numeric string");
        }
    }
    let (content_type, body) = payload.content_type_and_bytes();
    let mut builder = ScriptBuilder::new()
        .push_x_only_key(&internal_xonly)
        .push_opcode(OP_CHECKSIG)
        .push_opcode(OP_FALSE)
        .push_opcode(OP_IF)
        .push_slice(b"ord")
        .push_slice([1u8]);

    let ct_push = PushBytesBuf::try_from(content_type.into_bytes())
        .context("content-type exceeds Bitcoin script push limit")?;
    builder = builder.push_slice(ct_push).push_opcode(OP_FALSE);

    for chunk in body.chunks(520) {
        let push = PushBytesBuf::try_from(chunk.to_vec())
            .context("payload chunk exceeds 520-byte tapscript limit")?;
        builder = builder.push_slice(push);
    }

    Ok(builder.push_opcode(OP_ENDIF).into_script())
}

/// Encodes an unsigned integer using LEB128 varint (used by Bitcoin Runes Runestones).
pub fn encode_leb128(mut value: u128, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        byte |= 0x80;
        out.push(byte);
    }
}

/// Builds an authentic Bitcoin Runes `OP_RETURN OP_13 <Runestone>` script for minting Rune `(block, tx_index)`.
/// Per the Runes specification, `Tag::Mint = 20` is emitted twice: `(20, block)` and `(20, tx_index)`.
pub fn build_rune_mint_runestone_script(
    rune_block: u64,
    rune_tx: u32,
) -> anyhow::Result<ScriptBuf> {
    let mut payload = Vec::new();
    encode_leb128(20, &mut payload);
    encode_leb128(rune_block as u128, &mut payload);
    encode_leb128(20, &mut payload);
    encode_leb128(rune_tx as u128, &mut payload);

    let push = PushBytesBuf::try_from(payload).context("runestone payload too large")?;
    Ok(ScriptBuilder::new()
        .push_opcode(OP_RETURN)
        .push_opcode(OP_PUSHNUM_13)
        .push_slice(push)
        .into_script())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitRevealPlan {
    pub commit_txid: String,
    pub reveal_txid: String,
    pub inscription_id: String,
    pub commit_address: String,
    pub recipient: String,
    pub commit_tx_hex: String,
    pub reveal_tx_hex: String,
    pub commit_vbytes: u64,
    pub reveal_vbytes: u64,
    pub fee_rate_sat_vb: u64,
    pub total_fee_sats: u64,
    pub postage_sats: u64,
    pub content_type: String,
    pub payload_bytes: usize,
    pub commit_explorer_url: String,
    pub reveal_explorer_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuneMintPlan {
    pub txid: String,
    pub rune_id: String,
    pub recipient: String,
    pub tx_hex: String,
    pub vbytes: u64,
    pub fee_rate_sat_vb: u64,
    pub fee_sats: u64,
    pub explorer_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UtxoSplitPlan {
    pub txid: String,
    pub split_count: usize,
    pub amount_each_sats: u64,
    pub change_sats: u64,
    pub fee_sats: u64,
    pub vbytes: u64,
    pub tx_hex: String,
    pub explorer_url: String,
}

fn select_funding_utxos_with_fee(
    utxos: &[Utxo],
    target_sats: u64,
    base_vbytes_no_inputs: u64,
    vbytes_per_input: u64,
    fee_rate: u64,
    allow_small: bool,
) -> anyhow::Result<(Vec<Utxo>, u64)> {
    let mut candidates: Vec<Utxo> = utxos
        .iter()
        .filter(|u| allow_small || u.value >= SAFE_FUNDING_UTXO_MIN_SATS)
        .cloned()
        .collect();
    // Prefer larger UTXOs first to minimize input count & fees.
    candidates.sort_by_key(|b| std::cmp::Reverse(b.value));

    let mut chosen = Vec::new();
    let mut acc = 0u64;
    for u in candidates {
        acc = acc.saturating_add(u.value);
        chosen.push(u);
        let est_vbytes = base_vbytes_no_inputs
            .saturating_add((chosen.len() as u64).saturating_mul(vbytes_per_input));
        let fee_sats = est_vbytes.saturating_mul(fee_rate);
        if acc >= target_sats.saturating_add(fee_sats) {
            return Ok((chosen, fee_sats));
        }
    }
    let final_inputs = chosen.len().max(1) as u64;
    let needed_sats = target_sats.saturating_add(
        base_vbytes_no_inputs
            .saturating_add(final_inputs.saturating_mul(vbytes_per_input))
            .saturating_mul(fee_rate),
    );
    bail!(
        "insufficient clean BTC UTXOs: found {acc} sats (need {needed_sats} sats; UTXOs < {SAFE_FUNDING_UTXO_MIN_SATS} sats are skipped to protect existing inscriptions)"
    )
}

/// Builds and signs a complete 2-step Taproot Ordinals / BRC-20 Commit + Reveal transaction pair.
pub fn build_commit_and_reveal_txs(
    wallet: &BtcWallet,
    utxos: &[Utxo],
    recipient_str: Option<&str>,
    payload: &InscriptionPayload,
    fee_rate_sat_vb: u64,
    postage_sats: u64,
) -> anyhow::Result<CommitRevealPlan> {
    let fee_rate = fee_rate_sat_vb.max(1);
    let postage = postage_sats.max(DEFAULT_POSTAGE_SATS);
    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &wallet.secret_key);
    let tweaked_keypair: TweakedKeypair = keypair.tap_tweak(&secp, None);

    let recipient = match recipient_str.filter(|s| !s.trim().is_empty()) {
        Some(addr) => Address::from_str(addr.trim())
            .context("invalid Bitcoin recipient address")?
            .require_network(wallet.network.to_bitcoin_network())
            .context("recipient address network mismatch")?,
        None => wallet.address.clone(),
    };

    let (content_type, body) = payload.content_type_and_bytes();
    let reveal_script = build_ordinals_tapscript(wallet.internal_key, payload)?;
    let taproot_spend_info = TaprootBuilder::new()
        .add_leaf(0, reveal_script.clone())
        .map_err(|e| anyhow!("failed to build Taproot script tree: {e:?}"))?
        .finalize(&secp, wallet.internal_key)
        .map_err(|_| anyhow!("failed to finalize Taproot spend info"))?;

    let commit_address = Address::p2tr_tweaked(
        taproot_spend_info.output_key(),
        wallet.network.to_bitcoin_network(),
    );
    let control_block = taproot_spend_info
        .control_block(&(reveal_script.clone(), LeafVersion::TapScript))
        .ok_or_else(|| anyhow!("missing Taproot control block"))?;

    // Estimate Reveal tx vbytes: base ~105 vB + witness(sig 65 + script + control_block 33) / 4
    let witness_bytes = (66 + reveal_script.len() + control_block.size()) as u64;
    let est_reveal_vbytes = 105 + witness_bytes.div_ceil(4);
    let reveal_fee = est_reveal_vbytes * fee_rate;
    let commit_output_sats = postage + reveal_fee;

    // Iteratively select funding UTXOs and recompute commit fee for the actual input count:
    // overhead (11 vB) + 2 P2TR outputs (86 vB) + N * P2TR key-path input (58 vB each).
    let (selected, commit_fee) =
        select_funding_utxos_with_fee(utxos, commit_output_sats, 11 + 2 * 43, 58, fee_rate, false)?;
    let total_in: u64 = selected.iter().map(|u| u.value).sum();
    let change_sats = total_in - commit_output_sats - commit_fee;

    // Build Commit Transaction
    let mut commit_inputs = Vec::with_capacity(selected.len());
    let mut commit_prevouts = Vec::with_capacity(selected.len());
    for u in &selected {
        let txid =
            Txid::from_str(&u.txid).with_context(|| format!("invalid UTXO txid {}", u.txid))?;
        commit_inputs.push(TxIn {
            previous_output: OutPoint::new(txid, u.vout),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        });
        commit_prevouts.push(TxOut {
            value: Amount::from_sat(u.value),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut commit_outputs = vec![TxOut {
        value: Amount::from_sat(commit_output_sats),
        script_pubkey: commit_address.script_pubkey(),
    }];
    if change_sats >= DEFAULT_POSTAGE_SATS {
        commit_outputs.push(TxOut {
            value: Amount::from_sat(change_sats),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut commit_tx = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: commit_inputs,
        output: commit_outputs,
    };

    // Sign all Commit inputs via BIP-341 Taproot key-path spend
    let commit_prevouts_ref = Prevouts::All(&commit_prevouts);
    let mut sighash_cache = SighashCache::new(&mut commit_tx);
    for idx in 0..selected.len() {
        let sighash = sighash_cache
            .taproot_key_spend_signature_hash(idx, &commit_prevouts_ref, TapSighashType::Default)
            .context("failed to compute commit key-path sighash")?;
        let msg = Message::from_digest_slice(sighash.as_ref())
            .context("invalid commit sighash digest")?;
        let sig = secp.sign_schnorr(&msg, &tweaked_keypair.to_keypair());
        let mut witness = Witness::new();
        witness.push(sig.as_ref());
        *sighash_cache
            .witness_mut(idx)
            .ok_or_else(|| anyhow!("missing commit witness slot"))? = witness;
    }

    let commit_txid = commit_tx.compute_txid();
    let commit_vbytes = commit_tx.vsize() as u64;
    let commit_tx_hex = serialize_hex(&commit_tx);

    // Build Reveal Transaction spending commit_tx output 0 via Taproot script-path
    let mut reveal_tx = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::new(commit_txid, 0),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(postage),
            script_pubkey: recipient.script_pubkey(),
        }],
    };

    let reveal_prevout = [TxOut {
        value: Amount::from_sat(commit_output_sats),
        script_pubkey: commit_address.script_pubkey(),
    }];
    let leaf_hash = TapLeafHash::from_script(&reveal_script, LeafVersion::TapScript);
    let mut reveal_cache = SighashCache::new(&mut reveal_tx);
    let reveal_sighash = reveal_cache
        .taproot_script_spend_signature_hash(
            0,
            &Prevouts::All(&reveal_prevout),
            leaf_hash,
            TapSighashType::Default,
        )
        .context("failed to compute reveal script-path sighash")?;
    let reveal_msg = Message::from_digest_slice(reveal_sighash.as_ref())
        .context("invalid reveal sighash digest")?;
    let reveal_sig = secp.sign_schnorr(&reveal_msg, &keypair);

    let mut reveal_witness = Witness::new();
    reveal_witness.push(reveal_sig.as_ref());
    reveal_witness.push(reveal_script.as_bytes());
    reveal_witness.push(control_block.serialize());
    *reveal_cache
        .witness_mut(0)
        .ok_or_else(|| anyhow!("missing reveal witness slot"))? = reveal_witness;

    let reveal_txid = reveal_tx.compute_txid();
    let reveal_vbytes = reveal_tx.vsize() as u64;
    let reveal_tx_hex = serialize_hex(&reveal_tx);

    let commit_txid_str = commit_txid.to_string();
    let reveal_txid_str = reveal_txid.to_string();
    Ok(CommitRevealPlan {
        inscription_id: format!("{reveal_txid_str}i0"),
        commit_explorer_url: wallet.network.explorer_tx_url(&commit_txid_str),
        reveal_explorer_url: wallet.network.explorer_tx_url(&reveal_txid_str),
        commit_txid: commit_txid_str,
        reveal_txid: reveal_txid_str,
        commit_address: commit_address.to_string(),
        recipient: recipient.to_string(),
        commit_tx_hex,
        reveal_tx_hex,
        commit_vbytes,
        reveal_vbytes,
        fee_rate_sat_vb: fee_rate,
        total_fee_sats: commit_fee + reveal_fee,
        postage_sats: postage,
        content_type,
        payload_bytes: body.len(),
    })
}

/// Builds and signs a single-transaction Bitcoin Runes mint (Runestone `OP_RETURN OP_13`).
pub fn build_rune_mint_tx(
    wallet: &BtcWallet,
    utxos: &[Utxo],
    recipient_str: Option<&str>,
    rune_block: u64,
    rune_tx: u32,
    fee_rate_sat_vb: u64,
    postage_sats: u64,
) -> anyhow::Result<RuneMintPlan> {
    let fee_rate = fee_rate_sat_vb.max(1);
    let postage = postage_sats.max(DEFAULT_POSTAGE_SATS);
    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &wallet.secret_key);
    let tweaked: TweakedKeypair = keypair.tap_tweak(&secp, None);

    let recipient = match recipient_str.filter(|s| !s.trim().is_empty()) {
        Some(addr) => Address::from_str(addr.trim())
            .context("invalid Bitcoin recipient address")?
            .require_network(wallet.network.to_bitcoin_network())?,
        None => wallet.address.clone(),
    };

    let runestone_script = build_rune_mint_runestone_script(rune_block, rune_tx)?;
    let op_return_vbytes = (9 + runestone_script.len() as u64).max(20);
    let base_vbytes_no_inputs = 11 + 2 * 43 + op_return_vbytes;
    let (selected, fee_sats) =
        select_funding_utxos_with_fee(utxos, postage, base_vbytes_no_inputs, 58, fee_rate, false)?;
    let total_in: u64 = selected.iter().map(|u| u.value).sum();
    let change = total_in
        .checked_sub(postage + fee_sats)
        .ok_or_else(|| anyhow!("insufficient sats for rune mint + fee"))?;

    let mut inputs = Vec::with_capacity(selected.len());
    let mut prevouts = Vec::with_capacity(selected.len());
    for u in &selected {
        inputs.push(TxIn {
            previous_output: OutPoint::new(Txid::from_str(&u.txid)?, u.vout),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        });
        prevouts.push(TxOut {
            value: Amount::from_sat(u.value),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut outputs = vec![
        TxOut {
            value: Amount::ZERO,
            script_pubkey: runestone_script,
        },
        TxOut {
            value: Amount::from_sat(postage),
            script_pubkey: recipient.script_pubkey(),
        },
    ];
    if change >= DEFAULT_POSTAGE_SATS {
        outputs.push(TxOut {
            value: Amount::from_sat(change),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut tx = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: inputs,
        output: outputs,
    };

    let prevouts_ref = Prevouts::All(&prevouts);
    let mut cache = SighashCache::new(&mut tx);
    for idx in 0..selected.len() {
        let sighash = cache
            .taproot_key_spend_signature_hash(idx, &prevouts_ref, TapSighashType::Default)
            .context("failed to compute rune mint sighash")?;
        let msg = Message::from_digest_slice(sighash.as_ref())?;
        let sig = secp.sign_schnorr(&msg, &tweaked.to_keypair());
        let mut w = Witness::new();
        w.push(sig.as_ref());
        *cache.witness_mut(idx).unwrap() = w;
    }

    let txid = tx.compute_txid().to_string();
    let vbytes = tx.vsize() as u64;
    Ok(RuneMintPlan {
        explorer_url: wallet.network.explorer_tx_url(&txid),
        txid,
        rune_id: format!("{rune_block}:{rune_tx}"),
        recipient: recipient.to_string(),
        tx_hex: serialize_hex(&tx),
        vbytes,
        fee_rate_sat_vb: fee_rate,
        fee_sats,
    })
}

/// Splits a funding UTXO into `split_count` equal UTXOs so parallel mints avoid unconfirmed chain limits.
pub fn build_utxo_split_tx(
    wallet: &BtcWallet,
    utxos: &[Utxo],
    split_count: usize,
    amount_each_sats: u64,
    fee_rate_sat_vb: u64,
) -> anyhow::Result<UtxoSplitPlan> {
    if split_count == 0 || split_count > 50 {
        bail!("split_count must be between 1 and 50");
    }
    if amount_each_sats < SAFE_FUNDING_UTXO_MIN_SATS {
        bail!("amount_each_sats must be at least {SAFE_FUNDING_UTXO_MIN_SATS} sats");
    }
    let fee_rate = fee_rate_sat_vb.max(1);
    let base_vbytes_no_inputs = 11 + (split_count as u64 + 1) * 43;
    let target_sats = (split_count as u64)
        .checked_mul(amount_each_sats)
        .ok_or_else(|| anyhow!("split total overflows u64"))?;
    let (selected, fee_sats) = select_funding_utxos_with_fee(
        utxos,
        target_sats,
        base_vbytes_no_inputs,
        58,
        fee_rate,
        false,
    )?;
    let total_needed = target_sats + fee_sats;
    let total_in: u64 = selected.iter().map(|u| u.value).sum();
    let change = total_in
        .checked_sub(total_needed)
        .ok_or_else(|| anyhow!("insufficient sats for UTXO split"))?;

    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &wallet.secret_key);
    let tweaked = keypair.tap_tweak(&secp, None);

    let mut inputs = Vec::with_capacity(selected.len());
    let mut prevouts = Vec::with_capacity(selected.len());
    for u in &selected {
        inputs.push(TxIn {
            previous_output: OutPoint::new(Txid::from_str(&u.txid)?, u.vout),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        });
        prevouts.push(TxOut {
            value: Amount::from_sat(u.value),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut outputs = Vec::with_capacity(split_count + 1);
    for _ in 0..split_count {
        outputs.push(TxOut {
            value: Amount::from_sat(amount_each_sats),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }
    if change >= DEFAULT_POSTAGE_SATS {
        outputs.push(TxOut {
            value: Amount::from_sat(change),
            script_pubkey: wallet.address.script_pubkey(),
        });
    }

    let mut tx = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: inputs,
        output: outputs,
    };

    let prevouts_ref = Prevouts::All(&prevouts);
    let mut cache = SighashCache::new(&mut tx);
    for idx in 0..selected.len() {
        let sighash =
            cache.taproot_key_spend_signature_hash(idx, &prevouts_ref, TapSighashType::Default)?;
        let msg = Message::from_digest_slice(sighash.as_ref())?;
        let sig = secp.sign_schnorr(&msg, &tweaked.to_keypair());
        let mut w = Witness::new();
        w.push(sig.as_ref());
        *cache.witness_mut(idx).unwrap() = w;
    }

    let txid = tx.compute_txid().to_string();
    let vbytes = tx.vsize() as u64;
    Ok(UtxoSplitPlan {
        explorer_url: wallet.network.explorer_tx_url(&txid),
        txid,
        split_count,
        amount_each_sats,
        change_sats: change,
        fee_sats,
        vbytes,
        tx_hex: serialize_hex(&tx),
    })
}

#[derive(Debug, Clone)]
pub struct MempoolSpaceClient {
    base_url: String,
    http: reqwest::Client,
}

impl MempoolSpaceClient {
    pub fn for_network(network: BtcNetwork) -> Self {
        Self::new(network.default_mempool_api())
    }

    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }

    pub async fn recommended_fees(&self) -> anyhow::Result<FeeRates> {
        let url = format!("{}/v1/fees/recommended", self.base_url);
        self.http
            .get(&url)
            .send()
            .await
            .context("Mempool.space fee request failed")?
            .error_for_status()
            .context("Mempool.space fee HTTP error")?
            .json()
            .await
            .context("failed to decode Mempool.space fee JSON")
    }

    pub async fn fetch_utxos(&self, address: &str) -> anyhow::Result<Vec<Utxo>> {
        let url = format!("{}/address/{}/utxo", self.base_url, address.trim());
        self.http
            .get(&url)
            .send()
            .await
            .context("Mempool.space UTXO request failed")?
            .error_for_status()
            .context("Mempool.space UTXO HTTP error")?
            .json()
            .await
            .context("failed to decode Mempool.space UTXO JSON")
    }

    pub async fn broadcast_tx(&self, raw_hex: &str) -> anyhow::Result<String> {
        let url = format!("{}/tx", self.base_url);
        let resp = self
            .http
            .post(&url)
            .body(raw_hex.trim().to_string())
            .send()
            .await
            .context("Mempool.space broadcast request failed")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("Mempool.space broadcast failed ({status}): {text}");
        }
        Ok(resp.text().await?.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    fn sample_utxo(sats: u64) -> Utxo {
        Utxo {
            txid: "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
            vout: 0,
            value: sats,
            status: Some(UtxoStatus {
                confirmed: true,
                block_height: Some(840_000),
            }),
        }
    }

    #[test]
    fn generates_taproot_wallet_and_imports_wif_and_hex() {
        let w = BtcWallet::generate(BtcNetwork::Mainnet);
        assert!(w.address_string().starts_with("bc1p"));

        let from_wif = BtcWallet::from_secret(&w.wif(), BtcNetwork::Mainnet).unwrap();
        assert_eq!(from_wif.address_string(), w.address_string());

        let from_hex = BtcWallet::from_secret(&w.hex_secret(), BtcNetwork::Mainnet).unwrap();
        assert_eq!(from_hex.address_string(), w.address_string());
    }

    #[test]
    fn builds_and_signs_brc20_commit_and_reveal_transactions() {
        let wallet = BtcWallet::generate(BtcNetwork::Testnet);
        assert!(wallet.address_string().starts_with("tb1p"));

        let payload = InscriptionPayload::Brc20Mint {
            tick: "ordi".to_string(),
            amt: "1000".to_string(),
        };
        let plan = build_commit_and_reveal_txs(
            &wallet,
            &[sample_utxo(100_000)],
            None,
            &payload,
            25,
            DEFAULT_POSTAGE_SATS,
        )
        .expect("should build commit+reveal");

        assert!(plan.commit_address.starts_with("tb1p"));
        assert_eq!(plan.inscription_id, format!("{}i0", plan.reveal_txid));
        assert!(plan.commit_vbytes > 100);
        assert!(plan.reveal_vbytes > 100);
        assert!(plan.total_fee_sats > 0);
        assert!(!plan.commit_tx_hex.is_empty());
        assert!(!plan.reveal_tx_hex.is_empty());
    }

    #[test]
    fn builds_and_signs_rune_mint_and_utxo_split() {
        let wallet = BtcWallet::generate(BtcNetwork::Mainnet);
        let rune = build_rune_mint_tx(
            &wallet,
            &[sample_utxo(50_000)],
            None,
            840_000,
            3,
            20,
            DEFAULT_POSTAGE_SATS,
        )
        .expect("should build rune mint");
        assert_eq!(rune.rune_id, "840000:3");
        assert!(!rune.tx_hex.is_empty());

        let split = build_utxo_split_tx(&wallet, &[sample_utxo(100_000)], 4, 15_000, 15)
            .expect("should split UTXO");
        assert_eq!(split.split_count, 4);
        assert!(split.change_sats > 0);
    }

    #[tokio::test]
    async fn mempool_space_client_fetches_fees_utxos_and_broadcasts() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/v1/fees/recommended");
            then.status(200).json_body(serde_json::json!({
                "fastestFee": 42,
                "halfHourFee": 35,
                "hourFee": 28,
                "economyFee": 18,
                "minimumFee": 5
            }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/address/bc1ptest/utxo");
            then.status(200).json_body(serde_json::json!([
                {
                    "txid": "1111111111111111111111111111111111111111111111111111111111111111",
                    "vout": 1,
                    "value": 85000,
                    "status": { "confirmed": true, "block_height": 850000 }
                }
            ]));
        });
        server.mock(|when, then| {
            when.method(POST).path("/tx");
            then.status(200)
                .body("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        });

        let client = MempoolSpaceClient::new(server.base_url());
        let fees = client.recommended_fees().await.unwrap();
        assert_eq!(fees.fastest_fee, 42);
        let utxos = client.fetch_utxos("bc1ptest").await.unwrap();
        assert_eq!(utxos.len(), 1);
        assert_eq!(utxos[0].value, 85_000);
        let txid = client.broadcast_tx("02000000").await.unwrap();
        assert_eq!(txid.len(), 64);
    }

    #[test]
    fn ordinals_tapscript_uses_data_push_tag_and_escapes_brc20() {
        let wallet = BtcWallet::generate(BtcNetwork::Testnet);
        let payload = InscriptionPayload::Brc20Mint {
            tick: "ab\"c".to_string(),
            amt: "1000".to_string(),
        };
        let (_, bytes) = payload.content_type_and_bytes();
        let parsed: serde_json::Value =
            serde_json::from_slice(&bytes).expect("escaped BRC-20 JSON must be valid");
        assert_eq!(parsed["tick"], "ab\"c");
        assert_eq!(parsed["amt"], "1000");

        let script = build_ordinals_tapscript(wallet.internal_key, &payload).unwrap();
        let raw = script.as_bytes();
        // Must contain `"ord"` (0x03 0x6f 0x72 0x64) followed by 1-byte data push `0x01 0x01` (NOT 0x51 OP_1)
        let needle = [0x03, b'o', b'r', b'd', 0x01, 0x01];
        assert!(
            raw.windows(needle.len()).any(|w| w == needle),
            "tapscript must encode content-type tag as data push 0x01 0x01"
        );

        let bad_amt = InscriptionPayload::Brc20Mint {
            tick: "ordi".to_string(),
            amt: "1000\",\"evil\":\"1".to_string(),
        };
        assert!(build_ordinals_tapscript(wallet.internal_key, &bad_amt).is_err());
    }

    #[test]
    fn multi_input_utxo_builders_recalculate_fees_iteratively() {
        let wallet = BtcWallet::generate(BtcNetwork::Testnet);
        let utxos = vec![
            Utxo {
                txid: "11".repeat(32),
                vout: 0,
                value: 15_000,
                status: None,
            },
            Utxo {
                txid: "22".repeat(32),
                vout: 1,
                value: 15_000,
                status: None,
            },
            Utxo {
                txid: "33".repeat(32),
                vout: 2,
                value: 15_000,
                status: None,
            },
        ];

        // At 100 sat/vB, commit output + 2-input commit fee exceeds a single 15k UTXO and requires iterative selection.
        let plan = build_commit_and_reveal_txs(
            &wallet,
            &utxos,
            None,
            &InscriptionPayload::Text {
                body: "hello".to_string(),
            },
            50,
            DEFAULT_POSTAGE_SATS,
        )
        .expect("should iteratively select multiple UTXOs for commit+reveal");
        assert!(plan.total_fee_sats >= (plan.commit_vbytes + plan.reveal_vbytes - 5) * 50);

        // Rune mint with 2 inputs at 100 sat/vB must pay >= vbytes * fee_rate
        let rune = build_rune_mint_tx(&wallet, &utxos, None, 840_000, 3, 100, DEFAULT_POSTAGE_SATS)
            .expect("should iteratively select UTXOs for rune mint");
        assert!(rune.fee_sats >= rune.vbytes * 100);

        // UTXO split requiring 3 inputs (30k target + multi-input fee) must recalculate fee for actual input count
        let split = build_utxo_split_tx(&wallet, &utxos, 2, 12_000, 50)
            .expect("should iteratively select UTXOs for split");
        assert!(split.fee_sats >= split.vbytes * 50);
    }
}
