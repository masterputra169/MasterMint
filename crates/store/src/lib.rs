use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use chrono::Utc;
use uuid::Uuid;

use core::{MintTarget, TargetStatus};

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

#[cfg(test)]
mod tests {
    use super::*;
    use core::MintConfig;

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
}
