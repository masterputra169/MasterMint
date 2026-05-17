use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletMetadata {
    pub id: Uuid,
    pub address: String,
    pub label: String,
}

impl WalletMetadata {
    pub fn new(address: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            address: address.into(),
            label: label.into(),
        }
    }
}

#[derive(Debug)]
pub struct NonceTracker {
    current: AtomicU64,
}

impl NonceTracker {
    pub fn new(start_nonce: u64) -> Self {
        Self {
            current: AtomicU64::new(start_nonce),
        }
    }

    pub fn next(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst)
    }

    pub fn set_confirmed(&self, nonce: u64) {
        self.current.store(nonce + 1, Ordering::SeqCst);
    }

    pub fn current(&self) -> u64 {
        self.current.load(Ordering::SeqCst)
    }
}

#[async_trait]
pub trait KeystoreLoader: Send + Sync {
    async fn load(&self, path: &str, password: &str) -> anyhow::Result<WalletMetadata>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_wallet_metadata() {
        let wallet =
            WalletMetadata::new("0x0000000000000000000000000000000000000000", "Dev wallet");

        assert_eq!(wallet.address, "0x0000000000000000000000000000000000000000");
        assert_eq!(wallet.label, "Dev wallet");
    }

    #[test]
    fn nonce_tracker_returns_sequence() {
        let tracker = NonceTracker::new(7);

        assert_eq!(tracker.next(), 7);
        assert_eq!(tracker.next(), 8);
        assert_eq!(tracker.current(), 9);
    }

    #[test]
    fn nonce_tracker_sets_confirmed_nonce() {
        let tracker = NonceTracker::new(7);

        tracker.set_confirmed(10);

        assert_eq!(tracker.current(), 11);
        assert_eq!(tracker.next(), 11);
    }
}
