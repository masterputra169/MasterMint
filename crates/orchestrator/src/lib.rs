use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use mastermint_core::{MintConfig, MintTarget, TargetStatus};
use store::TargetRepo;
use tokio::sync::{broadcast, RwLock};
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TargetEvent {
    Armed { target_id: Uuid },
    Triggered { target_id: Uuid },
    Submitting { target_id: Uuid, tx_hash: String },
    Confirmed { target_id: Uuid, tx_hash: String },
    Failed { target_id: Uuid, reason: String },
    Archived { target_id: Uuid },
}

#[derive(Debug, Clone)]
pub struct OrchestratorConfig {
    pub max_retries: u32,
    pub retry_delay_secs: u64,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            retry_delay_secs: 30,
        }
    }
}

pub struct Orchestrator {
    repo: Arc<dyn TargetRepo + Send + Sync>,
    config: OrchestratorConfig,
    event_tx: broadcast::Sender<TargetEvent>,
    active_transactions: Arc<RwLock<HashMap<Uuid, String>>>,
}

impl Orchestrator {
    pub fn new(repo: Arc<dyn TargetRepo + Send + Sync>, config: OrchestratorConfig) -> (Self, broadcast::Receiver<TargetEvent>) {
        let (event_tx, event_rx) = broadcast::channel(1024);
        (
            Self {
                repo,
                config,
                event_tx,
                active_transactions: Arc::new(RwLock::new(HashMap::new())),
            },
            event_rx,
        )
    }

    pub async fn arm(&self, target_id: Uuid) -> anyhow::Result<()> {
        let target = self.repo.get(target_id)?.ok_or_else(|| {
            anyhow::anyhow!("target not found: {target_id}")
        })?;

        if target.status != TargetStatus::Draft {
            return Err(anyhow::anyhow!(
                "target {target_id} is not in Draft status (current: {:?})",
                target.status
            ));
        }

        self.repo.update_status(target_id, TargetStatus::Armed)?;
        let _ = self.event_tx.send(TargetEvent::Armed { target_id });
        info!(target_id = %target_id, "target armed");
        Ok(())
    }

    pub async fn trigger(&self, target_id: Uuid, _config: MintConfig) -> anyhow::Result<()> {
        let target = self.repo.get(target_id)?.ok_or_else(|| {
            anyhow::anyhow!("target not found: {target_id}")
        })?;

        if target.status != TargetStatus::Armed {
            return Err(anyhow::anyhow!(
                "target {target_id} is not in Armed status (current: {:?})",
                target.status
            ));
        }

        self.repo.update_status(target_id, TargetStatus::Triggered)?;
        let _ = self.event_tx.send(TargetEvent::Triggered { target_id });
        info!(target_id = %target_id, "target triggered");
        Ok(())
    }

    pub async fn submitting(&self, target_id: Uuid, tx_hash: String) -> anyhow::Result<()> {
        self.repo.update_status(target_id, TargetStatus::Submitting)?;
        self.active_transactions.write().await.insert(target_id, tx_hash.clone());
        let _ = self.event_tx.send(TargetEvent::Submitting { target_id, tx_hash: tx_hash.clone() });
        info!(target_id = %target_id, tx_hash, "target submitting");
        Ok(())
    }

    pub async fn confirm(&self, target_id: Uuid, tx_hash: String) -> anyhow::Result<()> {
        self.repo.update_status(target_id, TargetStatus::Confirmed)?;
        self.active_transactions.write().await.remove(&target_id);
        let _ = self.event_tx.send(TargetEvent::Confirmed { target_id, tx_hash: tx_hash.clone() });
        info!(target_id = %target_id, tx_hash, "target confirmed");
        Ok(())
    }

    pub async fn fail(&self, target_id: Uuid, reason: String) -> anyhow::Result<()> {
        let target = self.repo.get(target_id)?;
        let _retries = target.map(|t| t.status);

        self.repo.update_status(target_id, TargetStatus::Failed)?;
        self.active_transactions.write().await.remove(&target_id);
        let _ = self.event_tx.send(TargetEvent::Failed {
            target_id,
            reason: reason.clone(),
        });
        warn!(target_id = %target_id, reason, "target failed");
        Ok(())
    }

    pub async fn archive(&self, target_id: Uuid) -> anyhow::Result<()> {
        self.repo.update_status(target_id, TargetStatus::Archived)?;
        self.active_transactions.write().await.remove(&target_id);
        let _ = self.event_tx.send(TargetEvent::Archived { target_id });
        info!(target_id = %target_id, "target archived");
        Ok(())
    }

    pub async fn subscribe_events(&self) -> broadcast::Receiver<TargetEvent> {
        self.event_tx.subscribe()
    }

    pub async fn is_active(&self, target_id: Uuid) -> bool {
        self.active_transactions.read().await.contains_key(&target_id)
    }

    pub async fn list_targets(&self) -> anyhow::Result<Vec<MintTarget>> {
        self.repo.list()
    }

    pub fn created_at() -> chrono::DateTime<Utc> {
        Utc::now()
    }
}

impl Clone for Orchestrator {
    fn clone(&self) -> Self {
        Self {
            repo: self.repo.clone(),
            config: self.config.clone(),
            event_tx: self.event_tx.clone(),
            active_transactions: self.active_transactions.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::InMemoryTargetRepo;

    fn mint_config() -> MintConfig {
        MintConfig {
            chain_id: 11155111,
            contract_address: "0x0000000000000000000000000000000000000000".to_string(),
            function_signature: "mint()".to_string(),
            value_wei: "0".to_string(),
        }
    }

    #[tokio::test]
    async fn target_lifecycle_draft_to_archived() {
        let repo = Arc::new(InMemoryTargetRepo::new()) as Arc<dyn TargetRepo + Send + Sync>;
        let target = MintTarget::new("Test", mint_config()).unwrap();
        let id = target.id;
        repo.create(target).unwrap();

        let (orchestrator, mut event_rx) = Orchestrator::new(repo.clone(), OrchestratorConfig::default());

        orchestrator.arm(id).await.unwrap();
        assert_eq!(repo.get(id).unwrap().unwrap().status, TargetStatus::Armed);

        orchestrator.trigger(id, mint_config()).await.unwrap();
        assert_eq!(repo.get(id).unwrap().unwrap().status, TargetStatus::Triggered);

        orchestrator.submitting(id, "0xabc".to_string()).await.unwrap();
        assert_eq!(repo.get(id).unwrap().unwrap().status, TargetStatus::Submitting);

        orchestrator.confirm(id, "0xabc".to_string()).await.unwrap();
        assert_eq!(repo.get(id).unwrap().unwrap().status, TargetStatus::Confirmed);

        orchestrator.archive(id).await.unwrap();
        assert_eq!(repo.get(id).unwrap().unwrap().status, TargetStatus::Archived);

        let mut events = Vec::new();
        for _ in 0..10 {
            match event_rx.try_recv() {
                Ok(e) => events.push(e),
                Err(_) => break,
            }
        }
        assert!(!events.is_empty());
    }

    #[tokio::test]
    async fn cannot_arm_non_draft_target() {
        let repo = Arc::new(InMemoryTargetRepo::new()) as Arc<dyn TargetRepo + Send + Sync>;
        let target = MintTarget::new("Test", mint_config()).unwrap();
        let id = target.id;
        repo.create(target).unwrap();

        let (orchestrator, _) = Orchestrator::new(repo.clone(), OrchestratorConfig::default());
        orchestrator.arm(id).await.unwrap();

        let result = orchestrator.arm(id).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn cannot_trigger_non_armed_target() {
        let repo = Arc::new(InMemoryTargetRepo::new()) as Arc<dyn TargetRepo + Send + Sync>;
        let target = MintTarget::new("Test", mint_config()).unwrap();
        let id = target.id;
        repo.create(target).unwrap();

        let (orchestrator, _) = Orchestrator::new(repo.clone(), OrchestratorConfig::default());

        let result = orchestrator.trigger(id, mint_config()).await;
        assert!(result.is_err());
    }
}
