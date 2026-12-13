use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use detection::DetectionReport;
use sha3::{Digest, Keccak256};
use uuid::Uuid;

use mastermint_core::{MintConfig, MintTarget, TargetStatus};

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub database_url: String,
    pub redis_url: String,
}

pub trait TargetRepo: Send + Sync {
    fn create(&self, target: MintTarget) -> anyhow::Result<MintTarget>;
    fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>>;
    fn list(&self) -> anyhow::Result<Vec<MintTarget>>;
    fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()>;
}

#[async_trait]
pub trait DetectionCache: Send + Sync + Clone {
    async fn get_report(&self, url: &str, chain_id: u64)
        -> anyhow::Result<Option<DetectionReport>>;
    async fn put_report(
        &self,
        url: &str,
        chain_id: u64,
        report: &DetectionReport,
        ttl: Duration,
    ) -> anyhow::Result<()>;
}

#[derive(Clone, Default)]
pub struct NoopDetectionCache;

const IN_MEMORY_DETECTION_CACHE_MAX_ENTRIES: usize = 512;

#[derive(Clone, Default)]
pub struct InMemoryDetectionCache {
    reports: Arc<RwLock<HashMap<String, CachedDetectionReport>>>,
}

#[derive(Clone)]
struct CachedDetectionReport {
    report: DetectionReport,
    expires_at: Instant,
}

#[derive(Clone)]
pub struct RedisDetectionCache {
    manager: redis::aio::ConnectionManager,
}

#[derive(Clone)]
pub enum DetectionCacheBackend {
    InMemory(InMemoryDetectionCache),
    Redis(Box<RedisDetectionCache>),
}

#[derive(Clone)]
pub struct InMemoryTargetRepo {
    targets: Arc<RwLock<HashMap<Uuid, MintTarget>>>,
}

impl InMemoryTargetRepo {
    pub fn new() -> Self {
        Self {
            targets: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for InMemoryTargetRepo {
    fn default() -> Self {
        Self::new()
    }
}

impl TargetRepo for InMemoryTargetRepo {
    fn create(&self, target: MintTarget) -> anyhow::Result<MintTarget> {
        let mut targets = self
            .targets
            .write()
            .map_err(|_| anyhow::anyhow!("target repo lock poisoned"))?;
        targets.insert(target.id, target.clone());
        Ok(target)
    }

    fn get(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>> {
        let targets = self
            .targets
            .read()
            .map_err(|_| anyhow::anyhow!("target repo lock poisoned"))?;
        Ok(targets.get(&id).cloned())
    }

    fn list(&self) -> anyhow::Result<Vec<MintTarget>> {
        let targets = self
            .targets
            .read()
            .map_err(|_| anyhow::anyhow!("target repo lock poisoned"))?;
        Ok(targets.values().cloned().collect())
    }

    fn update_status(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()> {
        let mut targets = self
            .targets
            .write()
            .map_err(|_| anyhow::anyhow!("target repo lock poisoned"))?;
        if let Some(target) = targets.get_mut(&id) {
            target.status = status;
            target.updated_at = Utc::now();
        }
        Ok(())
    }
}

pub fn detection_cache_key(url: &str, chain_id: u64) -> String {
    let mut hasher = Keccak256::new();
    hasher.update(chain_id.to_be_bytes());
    hasher.update(b"::");
    hasher.update(url.as_bytes());
    let digest = hasher.finalize();
    format!("mastermint:detection:{}", hex::encode(&digest[..16]))
}

#[async_trait]
impl DetectionCache for NoopDetectionCache {
    async fn get_report(
        &self,
        _url: &str,
        _chain_id: u64,
    ) -> anyhow::Result<Option<DetectionReport>> {
        Ok(None)
    }

    async fn put_report(
        &self,
        _url: &str,
        _chain_id: u64,
        _report: &DetectionReport,
        _ttl: Duration,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

#[async_trait]
impl DetectionCache for InMemoryDetectionCache {
    async fn get_report(
        &self,
        url: &str,
        chain_id: u64,
    ) -> anyhow::Result<Option<DetectionReport>> {
        let key = detection_cache_key(url, chain_id);
        let now = Instant::now();
        let mut reports = self
            .reports
            .write()
            .map_err(|_| anyhow::anyhow!("detection cache lock poisoned"))?;
        match reports.get(&key) {
            Some(cached) if cached.expires_at > now => Ok(Some(cached.report.clone())),
            Some(_) => {
                reports.remove(&key);
                Ok(None)
            }
            None => Ok(None),
        }
    }

    async fn put_report(
        &self,
        url: &str,
        chain_id: u64,
        report: &DetectionReport,
        ttl: Duration,
    ) -> anyhow::Result<()> {
        let key = detection_cache_key(url, chain_id);
        let mut reports = self
            .reports
            .write()
            .map_err(|_| anyhow::anyhow!("detection cache lock poisoned"))?;
        let now = Instant::now();
        reports.retain(|_, cached| cached.expires_at > now);
        if reports.len() >= IN_MEMORY_DETECTION_CACHE_MAX_ENTRIES {
            if let Some(oldest_key) = reports
                .iter()
                .min_by_key(|(_, cached)| cached.expires_at)
                .map(|(key, _)| key.clone())
            {
                reports.remove(&oldest_key);
            }
        }
        reports.insert(
            key,
            CachedDetectionReport {
                report: report.clone(),
                expires_at: now + ttl,
            },
        );
        Ok(())
    }
}

impl RedisDetectionCache {
    pub async fn new(redis_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let client = redis::Client::open(redis_url.as_ref())
            .map_err(|error| anyhow::anyhow!("invalid Redis URL: {error}"))?;
        let manager = redis::aio::ConnectionManager::new(client)
            .await
            .map_err(|error| anyhow::anyhow!("redis connection manager failed: {error}"))?;
        Ok(Self { manager })
    }
}

#[async_trait]
impl DetectionCache for RedisDetectionCache {
    async fn get_report(
        &self,
        url: &str,
        chain_id: u64,
    ) -> anyhow::Result<Option<DetectionReport>> {
        use redis::AsyncCommands;
        let key = detection_cache_key(url, chain_id);
        let mut conn = self.manager.clone();
        let payload: Option<String> = conn
            .get(&key)
            .await
            .map_err(|error| anyhow::anyhow!("redis GET failed: {error}"))?;
        match payload {
            Some(value) => Ok(Some(serde_json::from_str(&value)?)),
            None => Ok(None),
        }
    }

    async fn put_report(
        &self,
        url: &str,
        chain_id: u64,
        report: &DetectionReport,
        ttl: Duration,
    ) -> anyhow::Result<()> {
        use redis::AsyncCommands;
        let key = detection_cache_key(url, chain_id);
        let payload = serde_json::to_string(report)?;
        let mut conn = self.manager.clone();
        let _: () = conn
            .set_ex(&key, payload, ttl.as_secs().max(1))
            .await
            .map_err(|error| anyhow::anyhow!("redis SETEX failed: {error}"))?;
        Ok(())
    }
}

#[async_trait]
impl DetectionCache for DetectionCacheBackend {
    async fn get_report(
        &self,
        url: &str,
        chain_id: u64,
    ) -> anyhow::Result<Option<DetectionReport>> {
        match self {
            Self::InMemory(cache) => cache.get_report(url, chain_id).await,
            Self::Redis(cache) => cache.get_report(url, chain_id).await,
        }
    }

    async fn put_report(
        &self,
        url: &str,
        chain_id: u64,
        report: &DetectionReport,
        ttl: Duration,
    ) -> anyhow::Result<()> {
        match self {
            Self::InMemory(cache) => cache.put_report(url, chain_id, report, ttl).await,
            Self::Redis(cache) => cache.put_report(url, chain_id, report, ttl).await,
        }
    }
}

#[derive(Clone)]
pub struct PostgresTargetRepo {
    pool: sqlx::Pool<sqlx::Postgres>,
}

#[derive(sqlx::FromRow)]
struct TargetRow {
    id: uuid::Uuid,
    label: String,
    source_url: Option<String>,
    chain_id: i64,
    contract_address: String,
    function_signature: String,
    value_wei: String,
    status: String,
    created_at: chrono::DateTime<Utc>,
    updated_at: chrono::DateTime<Utc>,
}

impl PostgresTargetRepo {
    pub async fn new(database_url: &str) -> anyhow::Result<Self> {
        let pool = sqlx::postgres::PgPool::connect(database_url).await?;
        Ok(Self { pool })
    }
}

#[async_trait]
impl TargetRepo for PostgresTargetRepo {
    fn create(&self, target: MintTarget) -> anyhow::Result<MintTarget> {
        let _ = target;
        Err(anyhow::anyhow!("PostgresTargetRepo::create is async; use create_async"))
    }

    fn get(&self, _id: Uuid) -> anyhow::Result<Option<MintTarget>> {
        Err(anyhow::anyhow!("PostgresTargetRepo::get is async; use get_async"))
    }

    fn list(&self) -> anyhow::Result<Vec<MintTarget>> {
        Err(anyhow::anyhow!("PostgresTargetRepo::list is async; use list_async"))
    }

    fn update_status(&self, _id: Uuid, _status: TargetStatus) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("PostgresTargetRepo::update_status is async; use update_status_async"))
    }
}

impl PostgresTargetRepo {
    pub async fn create_async(&self, target: &MintTarget) -> anyhow::Result<MintTarget> {
        let target = target.clone();
        sqlx::query(
            r#"
            INSERT INTO mint_targets (id, label, source_url, chain_id, contract_address, function_signature, value_wei, status, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            "#,
        )
        .bind(target.id)
        .bind(&target.label)
        .bind(&target.source_url)
        .bind(target.config.chain_id as i64)
        .bind(&target.config.contract_address)
        .bind(&target.config.function_signature)
        .bind(&target.config.value_wei)
        .bind(format!("{:?}", target.status))
        .bind(target.created_at)
        .bind(target.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(target)
    }

    pub async fn get_async(&self, id: Uuid) -> anyhow::Result<Option<MintTarget>> {
        let row = sqlx::query_as::<_, TargetRow>(
            "SELECT * FROM mint_targets WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| row_to_target(&r)))
    }

    pub async fn list_async(&self) -> anyhow::Result<Vec<MintTarget>> {
        let rows = sqlx::query_as::<_, TargetRow>("SELECT * FROM mint_targets ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(row_to_target).collect())
    }

    pub async fn update_status_async(&self, id: Uuid, status: TargetStatus) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE mint_targets SET status = $1, updated_at = $2 WHERE id = $3",
        )
        .bind(format!("{:?}", status))
        .bind(Utc::now())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

fn row_to_target(row: &TargetRow) -> MintTarget {
    let status = match row.status.as_str() {
        "Draft" => TargetStatus::Draft,
        "Armed" => TargetStatus::Armed,
        "Triggered" => TargetStatus::Triggered,
        "Submitting" => TargetStatus::Submitting,
        "Confirmed" => TargetStatus::Confirmed,
        "Failed" => TargetStatus::Failed,
        "Archived" => TargetStatus::Archived,
        _ => TargetStatus::Draft,
    };
    MintTarget {
        id: row.id,
        label: row.label.clone(),
        source_url: row.source_url.clone(),
        config: MintConfig {
            chain_id: row.chain_id as u64,
            contract_address: row.contract_address.clone(),
            function_signature: row.function_signature.clone(),
            value_wei: row.value_wei.clone(),
        },
        status,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PresignedTxRecord {
    pub key: String,
    pub target_id: Uuid,
    pub wallet: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub raw_tx: String,
    pub to: String,
    pub value_wei: u128,
    pub data_hex: String,
    pub created_at: chrono::DateTime<Utc>,
}

#[async_trait]
pub trait PresignedCache: Send + Sync + Clone {
    async fn put_presigned(&self, record: &PresignedTxRecord) -> anyhow::Result<()>;
    async fn take_presigned(
        &self,
        target_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<PresignedTxRecord>>;
    async fn list_presigned(&self, target_id: Uuid) -> anyhow::Result<Vec<PresignedTxRecord>>;
}

#[derive(Clone, Default)]
pub struct InMemoryPresignedCache {
    entries: Arc<RwLock<HashMap<String, PresignedTxRecord>>>,
}

impl InMemoryPresignedCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn storage_key(target_id: Uuid, key: &str) -> String {
        format!("{target_id}:{key}")
    }
}

#[async_trait]
impl PresignedCache for InMemoryPresignedCache {
    async fn put_presigned(&self, record: &PresignedTxRecord) -> anyhow::Result<()> {
        let mut guard = self.entries.write().expect("presigned cache poisoned");
        guard.insert(Self::storage_key(record.target_id, &record.key), record.clone());
        Ok(())
    }

    async fn take_presigned(
        &self,
        target_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<PresignedTxRecord>> {
        let mut guard = self.entries.write().expect("presigned cache poisoned");
        Ok(guard.remove(&Self::storage_key(target_id, key)))
    }

    async fn list_presigned(&self, target_id: Uuid) -> anyhow::Result<Vec<PresignedTxRecord>> {
        let guard = self.entries.read().expect("presigned cache poisoned");
        let prefix = format!("{target_id}:");
        let mut records: Vec<PresignedTxRecord> = guard
            .iter()
            .filter(|(storage_key, _)| storage_key.starts_with(&prefix))
            .map(|(_, record)| record.clone())
            .collect();
        records.sort_by_key(|record| record.created_at);
        Ok(records)
    }
}

#[derive(Clone)]
pub struct RedisPresignedCache {
    manager: redis::aio::ConnectionManager,
}

impl RedisPresignedCache {
    pub async fn new(redis_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let client = redis::Client::open(redis_url.as_ref())
            .map_err(|error| anyhow::anyhow!("invalid Redis URL: {error}"))?;
        let manager = redis::aio::ConnectionManager::new(client)
            .await
            .map_err(|error| anyhow::anyhow!("redis connection manager failed: {error}"))?;
        Ok(Self { manager })
    }

    fn hash_key(target_id: Uuid) -> String {
        format!("presign:{target_id}")
    }
}

#[async_trait]
impl PresignedCache for RedisPresignedCache {
    async fn put_presigned(&self, record: &PresignedTxRecord) -> anyhow::Result<()> {
        use redis::AsyncCommands;
        let payload = serde_json::to_string(record)?;
        let mut conn = self.manager.clone();
        let _: () = conn
            .hset(Self::hash_key(record.target_id), &record.key, payload)
            .await
            .map_err(|error| anyhow::anyhow!("redis HSET failed: {error}"))?;
        Ok(())
    }

    async fn take_presigned(
        &self,
        target_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<PresignedTxRecord>> {
        use redis::AsyncCommands;
        let hash_key = Self::hash_key(target_id);
        let mut conn = self.manager.clone();
        let payload: Option<String> = conn
            .hget(&hash_key, key)
            .await
            .map_err(|error| anyhow::anyhow!("redis HGET failed: {error}"))?;
        match payload {
            Some(value) => {
                let _: () = conn
                    .hdel(&hash_key, key)
                    .await
                    .map_err(|error| anyhow::anyhow!("redis HDEL failed: {error}"))?;
                Ok(Some(serde_json::from_str(&value)?))
            }
            None => Ok(None),
        }
    }

    async fn list_presigned(&self, target_id: Uuid) -> anyhow::Result<Vec<PresignedTxRecord>> {
        use redis::AsyncCommands;
        let mut conn = self.manager.clone();
        let payloads: HashMap<String, String> = conn
            .hgetall(Self::hash_key(target_id))
            .await
            .map_err(|error| anyhow::anyhow!("redis HGETALL failed: {error}"))?;
        let mut records: Vec<PresignedTxRecord> = Vec::with_capacity(payloads.len());
        for value in payloads.into_values() {
            records.push(serde_json::from_str(&value)?);
        }
        records.sort_by_key(|record| record.created_at);
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mastermint_core::MintConfig;

    fn mint_config() -> MintConfig {
        MintConfig {
            chain_id: 11155111,
            contract_address: "0x0000000000000000000000000000000000000000".to_string(),
            function_signature: "mint()".to_string(),
            value_wei: "0".to_string(),
        }
    }

    #[test]
    fn creates_and_retrieves_target() {
        let repo = InMemoryTargetRepo::new();
        let target = MintTarget::new("Test", mint_config()).unwrap();
        let id = target.id;

        repo.create(target.clone()).unwrap();
        let retrieved = repo.get(id).unwrap();

        assert_eq!(retrieved, Some(target));
    }

    #[test]
    fn lists_all_targets() {
        let repo = InMemoryTargetRepo::new();
        let t1 = MintTarget::new("First", mint_config()).unwrap();
        let t2 = MintTarget::new("Second", mint_config()).unwrap();

        repo.create(t1.clone()).unwrap();
        repo.create(t2.clone()).unwrap();

        let list = repo.list().unwrap();
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn updates_target_status() {
        let repo = InMemoryTargetRepo::new();
        let target = MintTarget::new("Test", mint_config()).unwrap();
        let id = target.id;

        repo.create(target).unwrap();
        repo.update_status(id, TargetStatus::Armed).unwrap();

        let updated = repo.get(id).unwrap().unwrap();
        assert_eq!(updated.status, TargetStatus::Armed);
    }

    #[test]
    fn returns_none_for_missing_target() {
        let repo = InMemoryTargetRepo::new();
        let result = repo.get(Uuid::new_v4()).unwrap();

        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn in_memory_detection_cache_round_trips_report() {
        let cache = InMemoryDetectionCache::default();
        let report = DetectionReport {
            url: "https://opensea.io/collection/example-drop".to_string(),
            url_kind: detection::UrlKind::OpenSeaCollection {
                slug: "example-drop".to_string(),
            },
            contracts_found: Vec::new(),
            selected_contract: None,
            abi: None,
            mint_function: None,
            mint_target: None,
            sale_state: None,
            price_wei: None,
            max_per_tx: None,
            trigger: detection::TriggerSpec::Manual,
            confidence: detection::Confidence::Low,
            warnings: Vec::new(),
            elapsed_ms: 5,
        };

        cache
            .put_report(&report.url, 1, &report, Duration::from_secs(600))
            .await
            .unwrap();
        let cached = cache.get_report(&report.url, 1).await.unwrap();

        assert_eq!(cached, Some(report));
    }

    #[test]
    fn detection_cache_key_changes_by_chain() {
        assert_ne!(
            detection_cache_key("https://opensea.io/collection/example-drop", 1),
            detection_cache_key("https://opensea.io/collection/example-drop", 11155111)
        );
    }

    fn presigned_record(target_id: Uuid, key: &str) -> PresignedTxRecord {
        PresignedTxRecord {
            key: key.to_string(),
            target_id,
            wallet: "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".to_string(),
            nonce: 7,
            gas_limit: 180_000,
            max_fee_per_gas: 3_000_000_000,
            max_priority_fee_per_gas: 1_000_000_000,
            raw_tx: "0x02f870018203e8843b9aca0084b2d05e008302bf5294".to_string(),
            to: "0x7b79995e5f793a07bc00c21412e50ecae098e7f9".to_string(),
            value_wei: 10_000_000_000_000_000,
            data_hex: "0xa0712d680000000000000000000000000000000000000000000000000000000000000001"
                .to_string(),
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn in_memory_presigned_cache_round_trips_records() {
        let cache = InMemoryPresignedCache::new();
        let target_id = Uuid::new_v4();
        let record = presigned_record(target_id, "wallet-0");

        cache.put_presigned(&record).await.unwrap();
        let listed = cache.list_presigned(target_id).await.unwrap();
        assert_eq!(listed, vec![record.clone()]);

        let taken = cache.take_presigned(target_id, "wallet-0").await.unwrap();
        assert_eq!(taken, Some(record));

        let taken_again = cache.take_presigned(target_id, "wallet-0").await.unwrap();
        assert_eq!(taken_again, None);
        assert!(cache.list_presigned(target_id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn in_memory_presigned_cache_isolates_targets() {
        let cache = InMemoryPresignedCache::new();
        let target_a = Uuid::new_v4();
        let target_b = Uuid::new_v4();

        cache
            .put_presigned(&presigned_record(target_a, "wallet-0"))
            .await
            .unwrap();
        cache
            .put_presigned(&presigned_record(target_b, "wallet-0"))
            .await
            .unwrap();

        assert_eq!(cache.list_presigned(target_a).await.unwrap().len(), 1);
        assert_eq!(cache.list_presigned(target_b).await.unwrap().len(), 1);
    }
}
