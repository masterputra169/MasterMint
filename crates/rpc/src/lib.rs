use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use async_trait::async_trait;

#[async_trait]
pub trait BlockProvider: Send + Sync {
    async fn current_block(&self) -> anyhow::Result<u64>;
}

#[derive(Debug)]
pub struct MockBlockProvider {
    block: AtomicU64,
}

impl MockBlockProvider {
    pub fn new(start_block: u64) -> Self {
        Self {
            block: AtomicU64::new(start_block),
        }
    }

    pub fn increment(&self) -> u64 {
        self.block.fetch_add(1, Ordering::SeqCst) + 1
    }
}

#[async_trait]
impl BlockProvider for MockBlockProvider {
    async fn current_block(&self) -> anyhow::Result<u64> {
        Ok(self.block.load(Ordering::SeqCst))
    }
}

#[derive(Clone)]
pub struct RpcManager {
    provider: Arc<dyn BlockProvider>,
}

impl RpcManager {
    pub fn new(provider: Arc<dyn BlockProvider>) -> Self {
        Self { provider }
    }

    pub fn mock(start_block: u64) -> Self {
        Self::new(Arc::new(MockBlockProvider::new(start_block)))
    }

    pub async fn current_block(&self) -> anyhow::Result<u64> {
        self.provider.current_block().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_provider_returns_start_block() {
        let provider = MockBlockProvider::new(21_000_000);

        assert_eq!(provider.current_block().await.unwrap(), 21_000_000);
    }

    #[tokio::test]
    async fn mock_provider_can_increment_block() {
        let provider = MockBlockProvider::new(21_000_000);

        assert_eq!(provider.increment(), 21_000_001);
        assert_eq!(provider.current_block().await.unwrap(), 21_000_001);
    }

    #[tokio::test]
    async fn manager_delegates_to_provider() {
        let manager = RpcManager::mock(21_000_000);

        assert_eq!(manager.current_block().await.unwrap(), 21_000_000);
    }
}
