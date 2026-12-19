pub mod abi_encode;
pub mod receipt;
pub use abi_encode::{encode_dynamic_calldata, encode_hex_calldata};
pub use receipt::parse_minted_token_ids;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use mastermint_core::{MintConfig, MintTarget, TargetStatus};
use mempool::{InflightEntry, InflightRegistry};
use rpc::{ChainReadProvider, RpcManager};
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};
use tokio::sync::RwLock;
use tracing::{info, warn};
use uuid::Uuid;
use wallet::{KeystoreWallet, NonceTracker, Signer};

/// Lightweight target status repository trait for TxPipeline.
pub trait TargetRepo: Send + Sync {
    fn create(&self, target: MintTarget) -> anyhow::Result<MintTarget>;
    fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>>;
    fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()>;
}

#[derive(Default, Clone)]
pub struct InMemoryTargetRepo {
    items: Arc<Mutex<HashMap<Uuid, MintTarget>>>,
}

impl InMemoryTargetRepo {
    pub fn new() -> Self {
        Self::default()
    }
}

impl TargetRepo for InMemoryTargetRepo {
    fn create(&self, target: MintTarget) -> anyhow::Result<MintTarget> {
        self.items.lock().unwrap().insert(target.id, target.clone());
        Ok(target)
    }

    fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>> {
        Ok(self.items.lock().unwrap().get(&id).cloned())
    }

    fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()> {
        if let Some(item) = self.items.lock().unwrap().get_mut(&id) {
            item.status = status;
            item.updated_at = Utc::now();
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresignedTxRecord {
    pub key: String,
    pub target_id: Uuid,
    pub wallet: String,
    pub nonce: u64,
    pub raw_tx: String,
    pub to: String,
    pub value_wei: u128,
    pub data_hex: String,
    pub gas_limit: u64,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub created_at: chrono::DateTime<Utc>,
}

#[async_trait]
pub trait PresignedCache: Send + Sync {
    async fn put_presigned(&self, record: &PresignedTxRecord) -> anyhow::Result<()>;
    async fn list_presigned(&self, target_id: Uuid) -> anyhow::Result<Vec<PresignedTxRecord>>;
    async fn take_presigned(
        &self,
        target_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<PresignedTxRecord>>;
    async fn clear_presigned(&self, target_id: Uuid) -> anyhow::Result<()>;
}

#[derive(Default, Clone)]
pub struct InMemoryPresignedCache {
    items: Arc<Mutex<HashMap<Uuid, Vec<PresignedTxRecord>>>>,
}

impl InMemoryPresignedCache {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl PresignedCache for InMemoryPresignedCache {
    async fn put_presigned(&self, record: &PresignedTxRecord) -> anyhow::Result<()> {
        self.items
            .lock()
            .unwrap()
            .entry(record.target_id)
            .or_default()
            .push(record.clone());
        Ok(())
    }

    async fn list_presigned(&self, target_id: Uuid) -> anyhow::Result<Vec<PresignedTxRecord>> {
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(&target_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn take_presigned(
        &self,
        target_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<PresignedTxRecord>> {
        let mut guard = self.items.lock().unwrap();
        let Some(list) = guard.get_mut(&target_id) else {
            return Ok(None);
        };
        if let Some(pos) = list.iter().position(|r| r.key == key) {
            return Ok(Some(list.remove(pos)));
        }
        Ok(None)
    }

    async fn clear_presigned(&self, target_id: Uuid) -> anyhow::Result<()> {
        self.items.lock().unwrap().remove(&target_id);
        Ok(())
    }
}

const CANCEL_GAS_LIMIT: u64 = 21_000;
const MIN_BUMP_PERCENT: u64 = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallArg {
    Uint(u128),
    Address(String),
    Bool(bool),
    Bytes32(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitRequest {
    pub target_id: Uuid,
    pub mint_config: MintConfig,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub nonce: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmissionResult {
    pub tx_hash: String,
    pub target_id: Uuid,
    pub status: TargetStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmissionKind {
    Mint,
    Rbf,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct SubmissionRecord {
    pub target_id: Uuid,
    pub kind: SubmissionKind,
    pub wallet_address: String,
    pub nonce: u64,
    pub to: String,
    pub value: u128,
    pub data: Vec<u8>,
    pub gas_limit: u64,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub tx_hash: String,
    pub replaces: Option<String>,
    pub replaced_by: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum TxPipelineError {
    #[error("wallet error: {0}")]
    Wallet(#[from] wallet::WalletError),
    #[error("rpc error: {0}")]
    Rpc(String),
    #[error("target not found: {0}")]
    TargetNotFound(Uuid),
    #[error("no wallet loaded")]
    NoWallet,
    #[error("submission record not found: {0}")]
    RecordNotFound(String),
    #[error("invalid value_wei: {0}")]
    InvalidValue(String),
    #[error("invalid calldata: {0}")]
    InvalidCalldata(String),
    #[error("submission failed: {0}")]
    SubmissionFailed(String),
    #[error("safety limit exceeded: {0}")]
    SafetyViolation(String),
}

#[async_trait]
pub trait TxSubmitter: Send + Sync {
    async fn submit_raw_tx(&self, raw_tx: &str) -> anyhow::Result<String>;
}

pub struct TxPipeline<R, T> {
    #[allow(dead_code)]
    rpc: RpcManager,
    chain: R,
    submitter: T,
    signers: Arc<RwLock<HashMap<String, Signer>>>,
    wallet_order: Arc<RwLock<Vec<String>>>,
    nonces: Arc<RwLock<HashMap<String, NonceTracker>>>,
    records: Arc<RwLock<HashMap<String, SubmissionRecord>>>,
    inflight: InflightRegistry,
}

impl<R: ChainReadProvider + Clone, T: TxSubmitter + Clone> TxPipeline<R, T> {
    pub fn new(rpc: RpcManager, chain: R, submitter: T) -> Self {
        Self {
            rpc,
            chain,
            submitter,
            signers: Arc::new(RwLock::new(HashMap::new())),
            wallet_order: Arc::new(RwLock::new(Vec::new())),
            nonces: Arc::new(RwLock::new(HashMap::new())),
            records: Arc::new(RwLock::new(HashMap::new())),
            inflight: InflightRegistry::new(),
        }
    }

    pub async fn load_wallet(&self, wallet: KeystoreWallet) {
        if let Ok(signer) = wallet.signer() {
            self.add_signer(signer.clone()).await;
        }
    }

    pub async fn add_signer(&self, signer: Signer) -> String {
        let address = signer.address().to_lowercase();
        self.signers.write().await.insert(address.clone(), signer);
        let mut order = self.wallet_order.write().await;
        if !order.contains(&address) {
            order.push(address.clone());
        }
        address
    }

    pub async fn wallet_addresses(&self) -> Vec<String> {
        self.wallet_order.read().await.clone()
    }

    pub async fn records(&self) -> Vec<SubmissionRecord> {
        self.records.read().await.values().cloned().collect()
    }

    pub fn inflight(&self) -> &InflightRegistry {
        &self.inflight
    }

    async fn signer_for(&self, address: &str) -> anyhow::Result<Signer> {
        self.signers
            .read()
            .await
            .get(&address.to_lowercase())
            .cloned()
            .ok_or_else(|| TxPipelineError::RecordNotFound(address.to_string()).into())
    }

    async fn first_signer(&self) -> anyhow::Result<Signer> {
        let order = self.wallet_order.read().await;
        let address = order.first().ok_or(TxPipelineError::NoWallet)?;
        self.signer_for(address).await
    }

    pub async fn allocate_nonce(&self, address: &str) -> anyhow::Result<u64> {
        let normalized = address.to_lowercase();
        let chain_nonce = self.chain.transaction_count(address).await?;
        let mut guard = self.nonces.write().await;
        let tracker = guard
            .entry(normalized)
            .or_insert_with(|| NonceTracker::new(chain_nonce));
        tracker.sync_next(chain_nonce);
        Ok(tracker.next())
    }

    async fn rollback_nonce(&self, address: &str, allocated_nonce: u64) {
        let guard = self.nonces.read().await;
        if let Some(tracker) = guard.get(&address.to_lowercase()) {
            tracker.rollback(allocated_nonce);
        }
    }

    pub async fn check_confirmation(&self, tx_hash: &str) -> anyhow::Result<bool> {
        let receipt = self.chain.transaction_receipt(tx_hash).await?;
        Ok(receipt.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_mint<Repo: TargetRepo>(
        &self,
        target_id: Uuid,
        repo: &Repo,
        config: &MintConfig,
        args: &[CallArg],
        gas_limit: u64,
        max_fee_per_gas: u128,
        max_priority_fee_per_gas: u128,
    ) -> anyhow::Result<SubmissionResult> {
        repo.get(target_id)?
            .ok_or(TxPipelineError::TargetNotFound(target_id))?;
        let value = parse_value(&config.value_wei)?;
        validate_safety_limits(config, value, max_fee_per_gas, 1)?;
        let signer = self.first_signer().await?;
        let result = self
            .submit_with_signer(
                repo,
                target_id,
                SubmissionKind::Mint,
                &signer,
                config.contract_address.as_str(),
                value,
                &encode_calldata(&config.function_signature, args)?,
                gas_limit,
                max_fee_per_gas,
                max_priority_fee_per_gas,
                None,
            )
            .await?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_mint_stagger<Repo: TargetRepo>(
        &self,
        target_id: Uuid,
        repo: &Repo,
        config: &MintConfig,
        args: &[CallArg],
        gas_limit: u64,
        base_max_fee_per_gas: u128,
        base_max_priority_fee_per_gas: u128,
        wallet_count: usize,
        fee_step_wei: u128,
    ) -> anyhow::Result<Vec<SubmissionResult>> {
        repo.get(target_id)?
            .ok_or(TxPipelineError::TargetNotFound(target_id))?;
        let addresses = self.wallet_addresses().await;
        if addresses.is_empty() {
            return Err(TxPipelineError::NoWallet.into());
        }
        let data = encode_calldata(&config.function_signature, args)?;
        let value = parse_value(&config.value_wei)?;
        let actual_count = addresses.len().min(wallet_count);
        let highest_max_fee = base_max_fee_per_gas
            .saturating_add(fee_step_wei.saturating_mul(actual_count.saturating_sub(1) as u128));
        validate_safety_limits(config, value, highest_max_fee, actual_count)?;

        let mut results = Vec::new();
        for (index, address) in addresses.iter().take(wallet_count).enumerate() {
            let signer = self.signer_for(address).await?;
            let fee_step = fee_step_wei.saturating_mul(index as u128);
            let result = self
                .submit_with_signer(
                    repo,
                    target_id,
                    SubmissionKind::Mint,
                    &signer,
                    config.contract_address.as_str(),
                    value,
                    &data,
                    gas_limit,
                    base_max_fee_per_gas.saturating_add(fee_step),
                    base_max_priority_fee_per_gas.saturating_add(fee_step),
                    None,
                )
                .await?;
            results.push(result);
        }
        Ok(results)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn presign_mint<Cache: PresignedCache>(
        &self,
        cache: &Cache,
        target_id: Uuid,
        config: &MintConfig,
        args: &[CallArg],
        gas_limit: u64,
        max_fee_per_gas: u128,
        max_priority_fee_per_gas: u128,
    ) -> anyhow::Result<usize> {
        let addresses = self.wallet_addresses().await;
        if addresses.is_empty() {
            return Err(TxPipelineError::NoWallet.into());
        }
        let data = encode_calldata(&config.function_signature, args)?;
        let value = parse_value(&config.value_wei)?;
        validate_safety_limits(config, value, max_fee_per_gas, addresses.len())?;

        let mut count = 0;
        for address in &addresses {
            let signer = self.signer_for(address).await?;
            let nonce = self.allocate_nonce(address).await?;
            let signed = signer.sign_eip1559(
                nonce,
                max_priority_fee_per_gas,
                max_fee_per_gas,
                gas_limit,
                Some(config.contract_address.as_str()),
                value,
                &data,
                &[],
            )?;
            cache
                .put_presigned(&PresignedTxRecord {
                    key: address.clone(),
                    target_id,
                    wallet: address.clone(),
                    nonce,
                    gas_limit,
                    max_fee_per_gas,
                    max_priority_fee_per_gas,
                    raw_tx: signed.raw_tx.clone(),
                    to: config.contract_address.to_lowercase(),
                    value_wei: value,
                    data_hex: format!("0x{}", hex::encode(&data)),
                    created_at: Utc::now(),
                })
                .await?;
            count += 1;
        }
        info!(target_id = %target_id, count, "transactions pre-signed");
        Ok(count)
    }

    pub async fn submit_presigned<Cache: PresignedCache, Repo: TargetRepo>(
        &self,
        cache: &Cache,
        repo: &Repo,
        target_id: Uuid,
    ) -> anyhow::Result<Vec<SubmissionResult>> {
        repo.get(target_id)?
            .ok_or(TxPipelineError::TargetNotFound(target_id))?;
        let records = cache.list_presigned(target_id).await?;

        let mut results = Vec::new();
        for record in records {
            let Some(taken) = cache.take_presigned(target_id, &record.key).await? else {
                continue;
            };
            let tx_hash = self.submitter.submit_raw_tx(&taken.raw_tx).await?;
            let data = hex::decode(taken.data_hex.trim_start_matches("0x"))
                .map_err(|error| TxPipelineError::InvalidCalldata(error.to_string()))?;

            self.record_submission(
                repo,
                target_id,
                SubmissionKind::Mint,
                &taken.wallet,
                taken.nonce,
                &taken.to,
                taken.value_wei,
                &data,
                taken.gas_limit,
                taken.max_fee_per_gas,
                taken.max_priority_fee_per_gas,
                &tx_hash,
                None,
            )
            .await?;

            let mut guard = self.nonces.write().await;
            let tracker = guard
                .entry(taken.wallet.to_lowercase())
                .or_insert_with(|| NonceTracker::new(taken.nonce + 1));
            if tracker.current() <= taken.nonce {
                tracker.set_confirmed(taken.nonce);
            }

            results.push(SubmissionResult {
                tx_hash,
                target_id,
                status: TargetStatus::Submitting,
            });
        }
        Ok(results)
    }

    pub async fn bump_fee<Repo: TargetRepo>(
        &self,
        repo: &Repo,
        tx_hash: &str,
        bump_percent: u64,
    ) -> anyhow::Result<SubmissionResult> {
        let record = self.record_for(tx_hash).await?;
        let bump = bump_percent.max(MIN_BUMP_PERCENT);
        let signer = self.signer_for(&record.wallet_address).await?;
        let result = self
            .submit_resigned(repo, &record, &signer, SubmissionKind::Rbf, bump)
            .await?;
        Ok(result)
    }

    pub async fn cancel_tx<Repo: TargetRepo>(
        &self,
        repo: &Repo,
        tx_hash: &str,
        bump_percent: u64,
    ) -> anyhow::Result<SubmissionResult> {
        let record = self.record_for(tx_hash).await?;
        let bump = bump_percent.max(MIN_BUMP_PERCENT);
        let signer = self.signer_for(&record.wallet_address).await?;
        let max_fee_per_gas = bump_fee_value(record.max_fee_per_gas, bump);
        let max_priority_fee_per_gas = bump_fee_value(record.max_priority_fee_per_gas, bump);
        let nonce = record.nonce;
        let self_address = signer.address().to_lowercase();

        let signed = signer.sign_eip1559(
            nonce,
            max_priority_fee_per_gas,
            max_fee_per_gas,
            CANCEL_GAS_LIMIT,
            Some(&self_address),
            0,
            &[],
            &[],
        )?;
        let tx_hash = self.submitter.submit_raw_tx(&signed.raw_tx).await?;

        self.record_submission(
            repo,
            record.target_id,
            SubmissionKind::Cancel,
            &self_address,
            nonce,
            &self_address,
            0,
            &[],
            CANCEL_GAS_LIMIT,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            &tx_hash,
            Some(record.tx_hash.clone()),
        )
        .await?;

        info!(tx_hash, replaced = %record.tx_hash, "cancellation transaction submitted");
        Ok(SubmissionResult {
            tx_hash,
            target_id: record.target_id,
            status: TargetStatus::Submitting,
        })
    }

    pub async fn refresh_inflight<Repo: TargetRepo>(
        &self,
        repo: &Repo,
    ) -> anyhow::Result<Vec<InflightEntry>> {
        let pending = self.inflight.in_flight();
        let mut updated = Vec::new();
        for entry in pending {
            match self.chain.transaction_receipt(&entry.tx_hash).await {
                Ok(Some(receipt)) => {
                    let success = receipt
                        .get("status")
                        .and_then(|status| status.as_str())
                        .map(|status| status == "0x1")
                        .unwrap_or(true);
                    let updated_entry = if success {
                        repo.update_status(entry.target_id, TargetStatus::Confirmed)?;
                        self.inflight.mark_confirmed(&entry.tx_hash)
                    } else {
                        repo.update_status(entry.target_id, TargetStatus::Failed)?;
                        self.inflight.mark_failed(&entry.tx_hash, "reverted")
                    };
                    if let Some(updated_entry) = updated_entry {
                        updated.push(updated_entry);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(%error, tx_hash = %entry.tx_hash, "receipt check failed");
                }
            }
        }
        Ok(updated)
    }

    async fn record_for(&self, tx_hash: &str) -> anyhow::Result<SubmissionRecord> {
        self.records
            .read()
            .await
            .get(&tx_hash.to_lowercase())
            .cloned()
            .ok_or_else(|| TxPipelineError::RecordNotFound(tx_hash.to_string()).into())
    }

    async fn submit_resigned<Repo: TargetRepo>(
        &self,
        repo: &Repo,
        record: &SubmissionRecord,
        signer: &Signer,
        kind: SubmissionKind,
        bump_percent: u64,
    ) -> anyhow::Result<SubmissionResult> {
        let max_fee_per_gas = bump_fee_value(record.max_fee_per_gas, bump_percent);
        let max_priority_fee_per_gas =
            bump_fee_value(record.max_priority_fee_per_gas, bump_percent);

        let signed = signer.sign_eip1559(
            record.nonce,
            max_priority_fee_per_gas,
            max_fee_per_gas,
            record.gas_limit,
            Some(&record.to),
            record.value,
            &record.data,
            &[],
        )?;
        let tx_hash = self.submitter.submit_raw_tx(&signed.raw_tx).await?;

        self.record_submission(
            repo,
            record.target_id,
            kind,
            &record.wallet_address,
            record.nonce,
            &record.to,
            record.value,
            &record.data,
            record.gas_limit,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            &tx_hash,
            Some(record.tx_hash.clone()),
        )
        .await?;

        info!(tx_hash, replaces = %record.tx_hash, "replacement transaction submitted");
        Ok(SubmissionResult {
            tx_hash,
            target_id: record.target_id,
            status: TargetStatus::Submitting,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn submit_with_signer<Repo: TargetRepo>(
        &self,
        repo: &Repo,
        target_id: Uuid,
        kind: SubmissionKind,
        signer: &Signer,
        to: &str,
        value: u128,
        data: &[u8],
        gas_limit: u64,
        max_fee_per_gas: u128,
        max_priority_fee_per_gas: u128,
        replaces: Option<String>,
    ) -> anyhow::Result<SubmissionResult> {
        let wallet_address = signer.address().to_lowercase();
        let nonce = self.allocate_nonce(&wallet_address).await?;

        let signed = match signer.sign_eip1559(
            nonce,
            max_priority_fee_per_gas,
            max_fee_per_gas,
            gas_limit,
            Some(to),
            value,
            data,
            &[],
        ) {
            Ok(signed) => signed,
            Err(err) => {
                self.rollback_nonce(&wallet_address, nonce).await;
                return Err(err.into());
            }
        };
        let tx_hash = match self.submitter.submit_raw_tx(&signed.raw_tx).await {
            Ok(tx_hash) => tx_hash,
            Err(err) => {
                self.rollback_nonce(&wallet_address, nonce).await;
                return Err(err);
            }
        };

        self.record_submission(
            repo,
            target_id,
            kind,
            &wallet_address,
            nonce,
            to,
            value,
            data,
            gas_limit,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            &tx_hash,
            replaces,
        )
        .await?;

        info!(tx_hash, target_id = %target_id, nonce, "transaction submitted");
        Ok(SubmissionResult {
            tx_hash,
            target_id,
            status: TargetStatus::Submitting,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_submission<Repo: TargetRepo>(
        &self,
        repo: &Repo,
        target_id: Uuid,
        kind: SubmissionKind,
        wallet_address: &str,
        nonce: u64,
        to: &str,
        value: u128,
        data: &[u8],
        gas_limit: u64,
        max_fee_per_gas: u128,
        max_priority_fee_per_gas: u128,
        tx_hash: &str,
        replaces: Option<String>,
    ) -> anyhow::Result<()> {
        let record = SubmissionRecord {
            target_id,
            kind,
            wallet_address: wallet_address.to_string(),
            nonce,
            to: to.to_string(),
            value,
            data: data.to_vec(),
            gas_limit,
            max_fee_per_gas,
            max_priority_fee_per_gas,
            tx_hash: tx_hash.to_lowercase(),
            replaces: replaces.clone(),
            replaced_by: None,
        };

        if let Some(replaced_hash) = &replaces {
            let mut records = self.records.write().await;
            if let Some(previous) = records.get_mut(&replaced_hash.to_lowercase()) {
                previous.replaced_by = Some(tx_hash.to_lowercase());
            }
        }
        self.records
            .write()
            .await
            .insert(tx_hash.to_lowercase(), record);

        if let Some(replaced_hash) = replaces {
            self.inflight.mark_replaced(&replaced_hash, tx_hash);
        }
        self.inflight.register(InflightEntry::new(
            target_id,
            wallet_address,
            tx_hash,
            nonce,
        ));

        repo.update_status(target_id, TargetStatus::Submitting)?;
        if kind == SubmissionKind::Cancel {
            self.inflight.mark_cancelled(tx_hash);
        }
        Ok(())
    }
}

fn validate_safety_limits(
    config: &MintConfig,
    value_wei: u128,
    max_fee_per_gas: u128,
    tx_count: usize,
) -> anyhow::Result<()> {
    let safety = &config.safety;
    if !safety.allow_live_execution {
        return Err(TxPipelineError::SafetyViolation(
            "allow_live_execution is disabled".to_string(),
        )
        .into());
    }
    let max_price_wei = parse_value(&safety.max_price_wei)?;
    if value_wei > max_price_wei {
        return Err(TxPipelineError::SafetyViolation(format!(
            "mint value {value_wei} wei exceeds max_price_wei {max_price_wei} wei"
        ))
        .into());
    }
    let max_fee_cap_wei = (safety.max_fee_gwei as u128).saturating_mul(1_000_000_000);
    if max_fee_per_gas > max_fee_cap_wei {
        return Err(TxPipelineError::SafetyViolation(format!(
            "max_fee_per_gas {max_fee_per_gas} wei exceeds max_fee_gwei cap {} gwei",
            safety.max_fee_gwei
        ))
        .into());
    }
    let max_total_spend_wei = parse_value(&safety.max_total_spend_wei)?;
    let total_spend = value_wei.saturating_mul(tx_count as u128);
    if total_spend > max_total_spend_wei {
        return Err(TxPipelineError::SafetyViolation(format!(
            "total mint spend {total_spend} wei across {tx_count} tx(s) exceeds max_total_spend_wei {max_total_spend_wei} wei"
        ))
        .into());
    }
    Ok(())
}

fn bump_fee_value(current: u128, bump_percent: u64) -> u128 {
    if bump_percent == 0 {
        return current;
    }
    let delta = current
        .saturating_mul(bump_percent as u128)
        .div_ceil(100)
        .max(1);
    current.saturating_add(delta)
}

fn parse_value(value_wei: &str) -> anyhow::Result<u128> {
    value_wei
        .parse::<u128>()
        .map_err(|_| TxPipelineError::InvalidValue(value_wei.to_string()).into())
}

pub fn parse_signature_types(signature: &str) -> anyhow::Result<Vec<String>> {
    let open = signature
        .find('(')
        .ok_or_else(|| TxPipelineError::InvalidCalldata(signature.to_string()))?;
    let close = signature
        .rfind(')')
        .ok_or_else(|| TxPipelineError::InvalidCalldata(signature.to_string()))?;
    if close < open {
        return Err(TxPipelineError::InvalidCalldata(signature.to_string()).into());
    }
    let inner = signature[open + 1..close].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let types: Vec<String> = inner
        .split(',')
        .map(|part| part.trim().to_string())
        .collect();
    if types.iter().any(|part| part.is_empty()) {
        return Err(TxPipelineError::InvalidCalldata(signature.to_string()).into());
    }
    Ok(types)
}

pub fn encode_calldata(signature: &str, args: &[CallArg]) -> anyhow::Result<Vec<u8>> {
    let types = parse_signature_types(signature)?;
    if args.len() != types.len() {
        return Err(TxPipelineError::InvalidCalldata(format!(
            "{signature} expects {} arguments, received {}",
            types.len(),
            args.len()
        ))
        .into());
    }

    let selector = function_selector(signature);
    let mut data = hex::decode(selector.trim_start_matches("0x"))
        .map_err(|error| TxPipelineError::InvalidCalldata(error.to_string()))?;
    for (call_type, arg) in types.iter().zip(args.iter()) {
        let word = encode_arg(call_type, arg)?;
        data.extend_from_slice(&word);
    }
    Ok(data)
}

fn encode_arg(call_type: &str, arg: &CallArg) -> anyhow::Result<[u8; 32]> {
    match (call_type, arg) {
        (call_type, CallArg::Uint(value)) if call_type.starts_with("uint") => Ok(pad_u128(*value)),
        ("address", CallArg::Address(address)) => {
            let trimmed = address.trim_start_matches("0x");
            if trimmed.len() != 40 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(TxPipelineError::InvalidCalldata(address.to_string()).into());
            }
            let mut word = [0u8; 32];
            let bytes = hex::decode(trimmed)
                .map_err(|error| TxPipelineError::InvalidCalldata(error.to_string()))?;
            word[12..].copy_from_slice(&bytes);
            Ok(word)
        }
        ("bool", CallArg::Bool(value)) => Ok(pad_u128(u128::from(*value))),
        ("bytes32", CallArg::Bytes32(value)) => {
            let trimmed = value.trim_start_matches("0x");
            if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(TxPipelineError::InvalidCalldata(value.to_string()).into());
            }
            let bytes = hex::decode(trimmed)
                .map_err(|error| TxPipelineError::InvalidCalldata(error.to_string()))?;
            let mut word = [0u8; 32];
            word.copy_from_slice(&bytes);
            Ok(word)
        }
        (call_type, arg) => Err(TxPipelineError::InvalidCalldata(format!(
            "cannot encode {arg:?} as {call_type}"
        ))
        .into()),
    }
}

fn pad_u128(value: u128) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[16..].copy_from_slice(&value.to_be_bytes());
    word
}

pub fn function_selector(signature: &str) -> String {
    let hash = Keccak256::digest(signature.as_bytes());
    format!("0x{}", hex::encode(&hash[..4]))
}

#[derive(Clone)]
pub struct RpcSubmitter {
    broadcaster: Arc<dyn rpc::RawTxBroadcaster>,
}

impl RpcSubmitter {
    pub fn new(broadcaster: Arc<dyn rpc::RawTxBroadcaster>) -> Self {
        Self { broadcaster }
    }
}

#[async_trait]
impl TxSubmitter for RpcSubmitter {
    async fn submit_raw_tx(&self, raw_tx: &str) -> anyhow::Result<String> {
        self.broadcaster.send_raw_transaction(raw_tx).await
    }
}

#[derive(Clone)]
pub struct MockTxSubmitter {
    sent: Arc<std::sync::Mutex<Vec<String>>>,
    fail_after: Arc<std::sync::Mutex<Option<usize>>>,
}

impl Default for MockTxSubmitter {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTxSubmitter {
    pub fn new() -> Self {
        Self {
            sent: Arc::new(std::sync::Mutex::new(Vec::new())),
            fail_after: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub fn fail_after(&self, count: usize) {
        *self.fail_after.lock().expect("mock submitter poisoned") = Some(count);
    }

    pub fn sent_transactions(&self) -> Vec<String> {
        self.sent.lock().expect("mock submitter poisoned").clone()
    }
}

#[async_trait]
impl TxSubmitter for MockTxSubmitter {
    async fn submit_raw_tx(&self, raw_tx: &str) -> anyhow::Result<String> {
        let mut sent = self.sent.lock().expect("mock submitter poisoned");
        if let Some(limit) = *self.fail_after.lock().expect("mock submitter poisoned")
            && sent.len() >= limit
        {
            anyhow::bail!("mock submitter configured to fail");
        }
        let digest = Keccak256::digest(raw_tx.trim_start_matches("0x").as_bytes());
        let hash = format!("0x{}", hex::encode(digest));
        sent.push(raw_tx.to_string());
        Ok(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mastermint_core::{MintConfig, MintTarget, TargetStatus};
    use rpc::MockChainReadProvider;

    fn mint_config() -> MintConfig {
        MintConfig::minimal(
            11_155_111,
            "0x7b79995e5f793a07bc00c21412e50ecae098e7f9",
            "mint(uint256)",
            "10000000000000000",
        )
    }

    fn signer(seed: u8) -> Signer {
        Signer::from_private_key(&[seed; 32], 11_155_111).unwrap()
    }

    fn setup() -> (
        TxPipeline<MockChainReadProvider, MockTxSubmitter>,
        MockTxSubmitter,
        InMemoryTargetRepo,
        Uuid,
    ) {
        let chain = MockChainReadProvider::new();
        let broadcaster = MockTxSubmitter::new();
        let pipeline = TxPipeline::new(RpcManager::mock(11_155_111), chain, broadcaster.clone());
        let repo = InMemoryTargetRepo::new();
        let target = repo
            .create(MintTarget::new("test drop", mint_config()).unwrap())
            .unwrap();
        (pipeline, broadcaster, repo, target.id)
    }

    #[test]
    fn computes_known_function_selectors() {
        assert_eq!(function_selector("mint()"), "0x1249c58b");
        assert_eq!(function_selector("mint(uint256)"), "0xa0712d68");
    }

    #[test]
    fn encode_calldata_pads_uint_argument() {
        let data = encode_calldata("mint(uint256)", &[CallArg::Uint(1)]).unwrap();
        let expected = format!("a0712d68{:064x}", 1);

        assert_eq!(hex::encode(&data), expected);
    }

    #[test]
    fn encode_calldata_rejects_missing_arguments() {
        let err = encode_calldata("mint(address,uint256)", &[]).unwrap_err();
        assert!(err.to_string().contains("expects 2 arguments, received 0"));
    }

    #[test]
    fn encode_calldata_supports_address_bool_and_bytes32() {
        let address = "0x7b79995e5f793a07bc00c21412e50ecae098e7f9";
        let hash = format!("0x{}", "ab".repeat(32));
        let data = encode_calldata(
            "configure(address,bool,bytes32)",
            &[
                CallArg::Address(address.to_string()),
                CallArg::Bool(true),
                CallArg::Bytes32(hash.clone()),
            ],
        )
        .unwrap();

        assert_eq!(data.len(), 4 + 96);
        assert!(data[4..16].iter().all(|byte| *byte == 0));
        assert_eq!(hex::encode(&data[16..36]), address.trim_start_matches("0x"));
        assert_eq!(data[67], 1);
        assert_eq!(
            &data[68..],
            &hex::decode(hash.trim_start_matches("0x")).unwrap()[..]
        );
    }

    #[test]
    fn encode_calldata_rejects_mismatched_arguments() {
        assert!(encode_calldata("mint(address)", &[CallArg::Uint(1)]).is_err());
        assert!(encode_calldata("mint(uint256)", &[CallArg::Uint(1), CallArg::Uint(2)]).is_err());
        assert!(encode_calldata("mint(uint256", &[CallArg::Uint(1)]).is_err());
        assert!(
            encode_calldata(
                "configure(bytes32)",
                &[CallArg::Bytes32("0x1234".to_string())]
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn submit_mint_records_and_registers_inflight() {
        let (pipeline, broadcaster, repo, target_id) = setup();
        let signer = signer(7);
        let wallet = signer.address().to_lowercase();
        pipeline.add_signer(signer).await;

        let result = pipeline
            .submit_mint(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(2)],
                180_000,
                3_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap();

        assert!(result.tx_hash.starts_with("0x"));
        assert_eq!(result.tx_hash.len(), 66);
        assert_eq!(result.status, TargetStatus::Submitting);
        assert_eq!(broadcaster.sent_transactions().len(), 1);
        assert!(broadcaster.sent_transactions()[0].starts_with("0x02"));

        let records = pipeline.records().await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, SubmissionKind::Mint);
        assert_eq!(records[0].nonce, 0);
        assert_eq!(records[0].wallet_address, wallet);
        assert_eq!(records[0].gas_limit, 180_000);

        assert_eq!(pipeline.inflight().in_flight().len(), 1);
        assert_eq!(
            repo.get(target_id).unwrap().unwrap().status,
            TargetStatus::Submitting
        );
    }

    #[tokio::test]
    async fn submit_mint_without_wallet_fails() {
        let (pipeline, _broadcaster, repo, target_id) = setup();

        let error = pipeline
            .submit_mint(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(1)],
                180_000,
                3_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap_err();

        assert!(error.to_string().contains("no wallet"));
    }

    #[tokio::test]
    async fn allocate_nonce_syncs_with_chain_then_increments_locally() {
        let signer = signer(7);
        let wallet = signer.address().to_lowercase();
        let chain = MockChainReadProvider::new();
        chain.expect_transaction_count(wallet.clone(), 10);
        let pipeline = TxPipeline::new(RpcManager::mock(11_155_111), chain, MockTxSubmitter::new());
        pipeline.add_signer(signer).await;

        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 10);
        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 11);
        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 12);
    }

    #[tokio::test]
    async fn stagger_submits_per_wallet_with_stepped_fees() {
        let (pipeline, broadcaster, repo, target_id) = setup();
        let first = signer(1);
        let second = signer(2);
        let first_wallet = first.address().to_lowercase();
        let second_wallet = second.address().to_lowercase();
        pipeline.add_signer(first).await;
        pipeline.add_signer(second).await;

        let results = pipeline
            .submit_mint_stagger(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(1)],
                180_000,
                2_000_000_000,
                1_000_000_000,
                2,
                500_000_000,
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(broadcaster.sent_transactions().len(), 2);
        assert_ne!(results[0].tx_hash, results[1].tx_hash);

        let records = pipeline.records().await;
        let first_record = records
            .iter()
            .find(|record| record.wallet_address == first_wallet)
            .unwrap();
        let second_record = records
            .iter()
            .find(|record| record.wallet_address == second_wallet)
            .unwrap();
        assert_eq!(first_record.max_fee_per_gas, 2_000_000_000);
        assert_eq!(second_record.max_fee_per_gas, 2_500_000_000);
        assert_eq!(second_record.max_priority_fee_per_gas, 1_500_000_000);
        assert_eq!(pipeline.inflight().in_flight().len(), 2);
    }

    #[tokio::test]
    async fn bump_fee_replaces_previous_transaction() {
        let (pipeline, _broadcaster, repo, target_id) = setup();
        pipeline.add_signer(signer(7)).await;
        let original = pipeline
            .submit_mint(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(1)],
                180_000,
                2_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap();

        let bumped = pipeline
            .bump_fee(&repo, &original.tx_hash, 25)
            .await
            .unwrap();

        assert_ne!(bumped.tx_hash, original.tx_hash);
        let records = pipeline.records().await;
        let new_record = records
            .iter()
            .find(|record| record.tx_hash == bumped.tx_hash)
            .unwrap();
        assert_eq!(new_record.kind, SubmissionKind::Rbf);
        assert_eq!(new_record.max_fee_per_gas, 2_500_000_000);
        assert_eq!(new_record.max_priority_fee_per_gas, 1_250_000_000);
        assert_eq!(
            new_record.replaces.as_deref(),
            Some(original.tx_hash.as_str())
        );

        let old_record = records
            .iter()
            .find(|record| record.tx_hash == original.tx_hash)
            .unwrap();
        assert_eq!(
            old_record.replaced_by.as_deref(),
            Some(bumped.tx_hash.as_str())
        );
        assert_eq!(
            pipeline.inflight().status_of(&original.tx_hash),
            Some(mempool::InflightStatus::Replaced(bumped.tx_hash.clone()))
        );
    }

    #[tokio::test]
    async fn cancel_tx_sends_self_transfer_at_same_nonce() {
        let (pipeline, _broadcaster, repo, target_id) = setup();
        let signer = signer(7);
        let wallet = signer.address().to_lowercase();
        pipeline.add_signer(signer).await;
        let original = pipeline
            .submit_mint(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(1)],
                180_000,
                2_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap();

        let cancelled = pipeline
            .cancel_tx(&repo, &original.tx_hash, 20)
            .await
            .unwrap();

        let records = pipeline.records().await;
        let cancel_record = records
            .iter()
            .find(|record| record.tx_hash == cancelled.tx_hash)
            .unwrap();
        assert_eq!(cancel_record.kind, SubmissionKind::Cancel);
        assert_eq!(cancel_record.to, wallet);
        assert_eq!(cancel_record.value, 0);
        assert_eq!(cancel_record.data.len(), 0);
        assert_eq!(cancel_record.gas_limit, CANCEL_GAS_LIMIT);
        assert_eq!(cancel_record.nonce, 0);
        assert_eq!(cancel_record.max_fee_per_gas, 2_400_000_000);
        assert_eq!(
            pipeline.inflight().status_of(&cancelled.tx_hash),
            Some(mempool::InflightStatus::Cancelled)
        );
    }

    #[tokio::test]
    async fn refresh_inflight_confirms_and_fails_by_receipt() {
        let repo = InMemoryTargetRepo::new();
        let confirmed_target = repo
            .create(MintTarget::new("confirmed drop", mint_config()).unwrap())
            .unwrap();
        let failing_target = repo
            .create(MintTarget::new("failing drop", mint_config()).unwrap())
            .unwrap();
        let confirmed_hash = format!("0x{}", "cc".repeat(32));
        let failing_hash = format!("0x{}", "ff".repeat(32));

        let chain = MockChainReadProvider::new();
        chain.expect_receipt(
            confirmed_hash.clone(),
            serde_json::json!({ "status": "0x1" }),
        );
        chain.expect_receipt(failing_hash.clone(), serde_json::json!({ "status": "0x0" }));
        let pipeline = TxPipeline::new(RpcManager::mock(11_155_111), chain, MockTxSubmitter::new());
        pipeline.inflight().register(InflightEntry::new(
            confirmed_target.id,
            "0xwallet",
            confirmed_hash.clone(),
            0,
        ));
        pipeline.inflight().register(InflightEntry::new(
            failing_target.id,
            "0xwallet",
            failing_hash.clone(),
            1,
        ));

        let updated = pipeline.refresh_inflight(&repo).await.unwrap();

        assert_eq!(updated.len(), 2);
        assert_eq!(
            pipeline.inflight().status_of(&confirmed_hash),
            Some(mempool::InflightStatus::Confirmed)
        );
        assert_eq!(
            pipeline.inflight().status_of(&failing_hash),
            Some(mempool::InflightStatus::Failed("reverted".to_string()))
        );
        assert_eq!(
            repo.get(confirmed_target.id).unwrap().unwrap().status,
            TargetStatus::Confirmed
        );
        assert_eq!(
            repo.get(failing_target.id).unwrap().unwrap().status,
            TargetStatus::Failed
        );
    }

    #[tokio::test]
    async fn refresh_inflight_leaves_pending_entries_alone() {
        let (pipeline, _broadcaster, repo, target_id) = setup();
        pipeline.add_signer(signer(7)).await;
        let pending = pipeline
            .submit_mint(
                target_id,
                &repo,
                &mint_config(),
                &[CallArg::Uint(1)],
                180_000,
                2_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap();

        let updated = pipeline.refresh_inflight(&repo).await.unwrap();

        assert!(updated.is_empty());
        assert_eq!(
            pipeline.inflight().status_of(&pending.tx_hash),
            Some(mempool::InflightStatus::Submitted)
        );
    }

    #[tokio::test]
    async fn presign_and_submit_from_cache() {
        let (pipeline, broadcaster, repo, target_id) = setup();
        pipeline.add_signer(signer(7)).await;
        let cache = InMemoryPresignedCache::new();

        let count = pipeline
            .presign_mint(
                &cache,
                target_id,
                &mint_config(),
                &[CallArg::Uint(3)],
                180_000,
                2_000_000_000,
                1_000_000_000,
            )
            .await
            .unwrap();

        assert_eq!(count, 1);
        let stored = cache.list_presigned(target_id).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert!(stored[0].raw_tx.starts_with("0x02"));

        let results = pipeline
            .submit_presigned(&cache, &repo, target_id)
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(cache.list_presigned(target_id).await.unwrap().is_empty());
        assert_eq!(broadcaster.sent_transactions().len(), 1);
        assert_eq!(
            repo.get(target_id).unwrap().unwrap().status,
            TargetStatus::Submitting
        );
        let records = pipeline.records().await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].nonce, 0);
        assert_eq!(records[0].to, mint_config().contract_address);
        assert!(records[0].data.ends_with(&[3]));
        assert_eq!(pipeline.inflight().in_flight().len(), 1);
    }

    #[tokio::test]
    async fn allocate_nonce_does_not_skip_when_chain_advances() {
        let signer = signer(9);
        let wallet = signer.address().to_lowercase();
        let chain = MockChainReadProvider::new();
        chain.expect_transaction_count(wallet.clone(), 2);
        let pipeline = TxPipeline::new(
            RpcManager::mock(11_155_111),
            chain.clone(),
            MockTxSubmitter::new(),
        );
        pipeline.add_signer(signer).await;

        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 2);
        // Simulate external tx advancing on-chain pending nonce to 5
        chain.expect_transaction_count(wallet.clone(), 5);
        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 5);
        assert_eq!(pipeline.allocate_nonce(&wallet).await.unwrap(), 6);
    }

    #[tokio::test]
    async fn safety_limits_block_live_disabled_overpriced_and_high_fee() {
        let (pipeline, _broadcaster, repo, target_id) = setup();
        pipeline.add_signer(signer(7)).await;

        let mut cfg = mint_config();
        cfg.safety.allow_live_execution = false;
        assert!(
            pipeline
                .submit_mint(
                    target_id,
                    &repo,
                    &cfg,
                    &[CallArg::Uint(1)],
                    180_000,
                    2_000_000_000,
                    1_000_000_000,
                )
                .await
                .is_err()
        );

        let mut cfg_price = mint_config();
        cfg_price.safety.max_price_wei = "1000".to_string();
        assert!(
            pipeline
                .submit_mint(
                    target_id,
                    &repo,
                    &cfg_price,
                    &[CallArg::Uint(1)],
                    180_000,
                    2_000_000_000,
                    1_000_000_000,
                )
                .await
                .is_err()
        );

        let mut cfg_fee = mint_config();
        cfg_fee.safety.max_fee_gwei = 1;
        assert!(
            pipeline
                .submit_mint(
                    target_id,
                    &repo,
                    &cfg_fee,
                    &[CallArg::Uint(1)],
                    180_000,
                    2_000_000_000,
                    1_000_000_000,
                )
                .await
                .is_err()
        );
    }

    #[test]
    fn bump_fee_value_always_bumps_by_at_least_one_wei() {
        assert_eq!(bump_fee_value(5, 12), 6);
        assert_eq!(bump_fee_value(0, 12), 1);
        assert_eq!(bump_fee_value(2_000_000_000, 25), 2_500_000_000);
    }
}
