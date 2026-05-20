use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use detection::DetectionReport;
use sha3::{Digest, Keccak256};
use uuid::Uuid;

use mastermint_core::{MintTarget, TargetStatus};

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
}
