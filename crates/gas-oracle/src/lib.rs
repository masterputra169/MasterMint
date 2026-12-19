use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use rpc::{ChainReadProvider, RawFeeHistory};
use tokio::sync::RwLock;
use tracing::debug;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GasMode {
    #[default]
    Conservative,
    Auto,
    Aggressive,
    Custom {
        max_fee_per_gas: u128,
        max_priority_fee_per_gas: u128,
    },
}

impl GasMode {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Conservative => "conservative",
            Self::Auto => "auto",
            Self::Aggressive => "aggressive",
            Self::Custom { .. } => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GasPrice {
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub base_fee: u128,
    pub predicted_base_fee: u128,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeeHistory {
    pub base_fee_per_gas: Vec<u128>,
    pub gas_used_ratio: Vec<f64>,
    pub reward: Vec<Vec<u128>>,
}

impl FeeHistory {
    pub fn from_raw(raw: RawFeeHistory, max_window: usize) -> Self {
        Self {
            base_fee_per_gas: tail(&raw.base_fee_per_gas, max_window),
            gas_used_ratio: tail(&raw.gas_used_ratio, max_window),
            reward: tail(&raw.reward, max_window),
        }
    }
}

fn tail<T: Clone>(values: &[T], max_window: usize) -> Vec<T> {
    let start = values.len().saturating_sub(max_window);
    values[start..].to_vec()
}

pub fn predicted_next_base_fee(history: &FeeHistory) -> u128 {
    let base_fee = history.base_fee_per_gas.last().copied().unwrap_or(0);
    // Standard EIP-1559 `eth_feeHistory` returns `baseFeePerGas` with `blockCount + 1` entries,
    // where the last entry is already the next block's predicted base fee.
    if history.base_fee_per_gas.len() > history.gas_used_ratio.len() {
        return base_fee;
    }
    let gas_used_ratio = history
        .gas_used_ratio
        .last()
        .copied()
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let factor = 0.875 + 0.25 * gas_used_ratio;
    (base_fee as f64 * factor).round() as u128
}

#[async_trait]
pub trait GasOracle: Send + Sync {
    async fn current_gas_price(&self) -> anyhow::Result<GasPrice>;
    async fn update_fee_history(&mut self) -> anyhow::Result<()>;
    async fn preview_gas_price(&self, mode: GasMode) -> anyhow::Result<GasPrice> {
        let _ = mode;
        self.current_gas_price().await
    }
    fn mode(&self) -> GasMode;
    fn set_mode(&mut self, mode: GasMode);
}

pub struct RollingGasOracle<R> {
    chain: R,
    mode: GasMode,
    fee_history: RwLock<FeeHistory>,
    max_window: usize,
    last_update: RwLock<Option<Instant>>,
    min_interval: std::time::Duration,
}

impl<R: ChainReadProvider + Clone> RollingGasOracle<R> {
    pub fn new(chain: R, mode: GasMode) -> Self {
        Self {
            chain,
            mode,
            fee_history: RwLock::new(FeeHistory::default()),
            max_window: 10,
            last_update: RwLock::new(None),
            min_interval: std::time::Duration::from_secs(12),
        }
    }

    pub fn with_window(mut self, window: usize) -> Self {
        self.max_window = window;
        self
    }

    pub fn with_min_interval(mut self, interval: std::time::Duration) -> Self {
        self.min_interval = interval;
        self
    }

    fn percentile(values: &[u128], pct: f64) -> Option<u128> {
        if values.is_empty() {
            return None;
        }
        let mut sorted = values.to_vec();
        sorted.sort_unstable();
        let rank = (pct / 100.0 * (sorted.len() - 1) as f64).round() as usize;
        sorted.get(rank).copied()
    }

    fn rewards_flat(history: &FeeHistory) -> Vec<u128> {
        history.reward.iter().flatten().copied().collect()
    }

    fn compute(history: &FeeHistory, mode: GasMode) -> anyhow::Result<GasPrice> {
        let base_fee = history.base_fee_per_gas.last().copied().unwrap_or(0);
        let predicted_base_fee = predicted_next_base_fee(history);

        match mode {
            GasMode::Conservative => {
                let priority =
                    Self::percentile(&Self::rewards_flat(history), 25.0).unwrap_or(1_000_000_000);
                let max_fee_per_gas =
                    (predicted_base_fee.saturating_mul(125) / 100).saturating_add(priority);
                Ok(GasPrice {
                    max_fee_per_gas,
                    max_priority_fee_per_gas: priority,
                    base_fee,
                    predicted_base_fee,
                })
            }
            GasMode::Auto => {
                let priority =
                    Self::percentile(&Self::rewards_flat(history), 50.0).unwrap_or(2_000_000_000);
                let max_fee_per_gas =
                    (predicted_base_fee.saturating_mul(150) / 100).saturating_add(priority);
                Ok(GasPrice {
                    max_fee_per_gas,
                    max_priority_fee_per_gas: priority,
                    base_fee,
                    predicted_base_fee,
                })
            }
            GasMode::Aggressive => {
                let priority =
                    Self::percentile(&Self::rewards_flat(history), 90.0).unwrap_or(5_000_000_000);
                Ok(GasPrice {
                    max_fee_per_gas: predicted_base_fee
                        .saturating_mul(2)
                        .saturating_add(priority)
                        .saturating_add(2_000_000_000),
                    max_priority_fee_per_gas: priority,
                    base_fee,
                    predicted_base_fee,
                })
            }
            GasMode::Custom {
                max_fee_per_gas,
                max_priority_fee_per_gas,
            } => {
                if max_priority_fee_per_gas > max_fee_per_gas {
                    anyhow::bail!(
                        "custom max_priority_fee_per_gas ({max_priority_fee_per_gas}) exceeds max_fee_per_gas ({max_fee_per_gas})"
                    );
                }
                Ok(GasPrice {
                    max_fee_per_gas,
                    max_priority_fee_per_gas,
                    base_fee,
                    predicted_base_fee,
                })
            }
        }
    }
}

#[async_trait]
impl<R: ChainReadProvider + Clone> GasOracle for RollingGasOracle<R> {
    async fn current_gas_price(&self) -> anyhow::Result<GasPrice> {
        let history = self.fee_history.read().await;
        Self::compute(&history, self.mode)
    }

    async fn preview_gas_price(&self, mode: GasMode) -> anyhow::Result<GasPrice> {
        let history = self.fee_history.read().await;
        Self::compute(&history, mode)
    }

    async fn update_fee_history(&mut self) -> anyhow::Result<()> {
        let now = Instant::now();
        {
            let last = self.last_update.read().await;
            if let Some(last_time) = *last
                && now.duration_since(last_time) < self.min_interval
            {
                return Ok(());
            }
        }

        let raw = self
            .chain
            .fee_history(self.max_window as u64, &[25.0, 50.0, 75.0, 90.0])
            .await?;

        let mut history = self.fee_history.write().await;
        *history = FeeHistory::from_raw(raw, self.max_window);
        debug!(
            base_fee = history.base_fee_per_gas.last(),
            "fee history updated"
        );

        *self.last_update.write().await = Some(now);
        Ok(())
    }

    fn mode(&self) -> GasMode {
        self.mode
    }

    fn set_mode(&mut self, mode: GasMode) {
        self.mode = mode;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompetitorObservation {
    pub wallet: String,
    pub block_number: u64,
    pub priority_fee: u128,
}

#[derive(Debug, Clone)]
pub struct CompetitorTracker {
    window: usize,
    observations: Arc<Mutex<Vec<CompetitorObservation>>>,
}

impl CompetitorTracker {
    pub fn new(window: usize) -> Self {
        Self {
            window,
            observations: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn observe(&self, wallet: impl Into<String>, block_number: u64, priority_fee: u128) {
        let mut guard = self
            .observations
            .lock()
            .expect("competitor tracker poisoned");
        guard.push(CompetitorObservation {
            wallet: wallet.into(),
            block_number,
            priority_fee,
        });
        let excess = guard.len().saturating_sub(self.window.max(1));
        if excess > 0 {
            guard.drain(0..excess);
        }
    }

    pub fn top_priority_fee(&self) -> Option<u128> {
        let guard = self
            .observations
            .lock()
            .expect("competitor tracker poisoned");
        guard
            .iter()
            .map(|observation| observation.priority_fee)
            .max()
    }

    pub fn observations(&self) -> Vec<CompetitorObservation> {
        let guard = self
            .observations
            .lock()
            .expect("competitor tracker poisoned");
        guard.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpc::MockChainReadProvider;

    #[tokio::test]
    async fn conservative_mode_prices_above_base() {
        let chain = MockChainReadProvider::new();
        let mut oracle = RollingGasOracle::new(chain, GasMode::Conservative);
        oracle.update_fee_history().await.unwrap();

        let price = oracle.current_gas_price().await.unwrap();
        assert!(price.max_fee_per_gas > price.base_fee);
        assert!(price.max_priority_fee_per_gas > 0);
    }

    #[tokio::test]
    async fn aggressive_mode_is_most_expensive() {
        let chain = MockChainReadProvider::new();
        let mut oracle = RollingGasOracle::new(chain, GasMode::Aggressive);
        oracle.update_fee_history().await.unwrap();

        let aggressive = oracle.current_gas_price().await.unwrap();

        let mut auto_oracle = RollingGasOracle::new(MockChainReadProvider::new(), GasMode::Auto);
        auto_oracle.update_fee_history().await.unwrap();
        let auto = auto_oracle.current_gas_price().await.unwrap();

        assert!(aggressive.max_fee_per_gas >= auto.max_fee_per_gas);
    }

    #[test]
    fn percentile_returns_correct_value() {
        let values = vec![1u128, 2, 3, 4, 5];
        assert_eq!(
            RollingGasOracle::<MockChainReadProvider>::percentile(&values, 50.0),
            Some(3)
        );
        assert_eq!(
            RollingGasOracle::<MockChainReadProvider>::percentile(&values, 100.0),
            Some(5)
        );
        assert_eq!(
            RollingGasOracle::<MockChainReadProvider>::percentile(&[], 50.0),
            None
        );
    }

    #[test]
    fn custom_mode_uses_configured_values() {
        let oracle = RollingGasOracle::new(
            MockChainReadProvider::new(),
            GasMode::Custom {
                max_fee_per_gas: 100_000_000_000,
                max_priority_fee_per_gas: 5_000_000_000,
            },
        );
        assert!(matches!(oracle.mode, GasMode::Custom { .. }));
    }

    #[test]
    fn gas_mode_names_round_trip() {
        assert_eq!(GasMode::Conservative.name(), "conservative");
        assert_eq!(GasMode::Auto.name(), "auto");
        assert_eq!(GasMode::Aggressive.name(), "aggressive");
        assert_eq!(
            GasMode::Custom {
                max_fee_per_gas: 1,
                max_priority_fee_per_gas: 1
            }
            .name(),
            "custom"
        );
    }

    #[tokio::test]
    async fn oracle_uses_chain_fee_history_values() {
        let chain = MockChainReadProvider::new();
        chain.expect_fee_history(RawFeeHistory {
            oldest_block: 500,
            base_fee_per_gas: vec![3_000_000_000],
            gas_used_ratio: vec![0.5],
            reward: vec![vec![1_000_000_000]],
        });
        let mut oracle = RollingGasOracle::new(chain, GasMode::Auto);
        oracle.update_fee_history().await.unwrap();

        let price = oracle.current_gas_price().await.unwrap();

        assert_eq!(price.base_fee, 3_000_000_000);
        assert_eq!(price.max_priority_fee_per_gas, 1_000_000_000);
        assert_eq!(price.predicted_base_fee, 3_000_000_000);
    }

    #[tokio::test]
    async fn preview_gas_price_differs_per_mode() {
        let chain = MockChainReadProvider::new();
        chain.expect_fee_history(RawFeeHistory {
            oldest_block: 500,
            base_fee_per_gas: vec![10_000_000_000],
            gas_used_ratio: vec![0.8],
            reward: vec![vec![1_000_000_000, 2_000_000_000, 4_000_000_000]],
        });
        let mut oracle = RollingGasOracle::new(chain, GasMode::Auto);
        oracle.update_fee_history().await.unwrap();

        let conservative = oracle
            .preview_gas_price(GasMode::Conservative)
            .await
            .unwrap();
        let aggressive = oracle.preview_gas_price(GasMode::Aggressive).await.unwrap();

        assert!(aggressive.max_fee_per_gas > conservative.max_fee_per_gas);
        assert!(aggressive.max_priority_fee_per_gas > conservative.max_priority_fee_per_gas);
        assert!(conservative.predicted_base_fee > 0);
    }

    #[test]
    fn fee_history_from_raw_trims_to_window() {
        let raw = RawFeeHistory {
            oldest_block: 1,
            base_fee_per_gas: vec![1, 2, 3, 4],
            gas_used_ratio: vec![0.1, 0.2, 0.3],
            reward: vec![vec![1], vec![2]],
        };

        let history = FeeHistory::from_raw(raw, 2);

        assert_eq!(history.base_fee_per_gas, vec![3, 4]);
        assert_eq!(history.gas_used_ratio, vec![0.2, 0.3]);
        assert_eq!(history.reward, vec![vec![1], vec![2]]);
    }

    #[test]
    fn predicted_base_fee_follows_eip1559_formula() {
        let full = FeeHistory {
            base_fee_per_gas: vec![1_000_000_000],
            gas_used_ratio: vec![1.0],
            reward: vec![],
        };
        let empty = FeeHistory {
            base_fee_per_gas: vec![1_000_000_000],
            gas_used_ratio: vec![0.0],
            reward: vec![],
        };
        let half = FeeHistory {
            base_fee_per_gas: vec![1_000_000_000],
            gas_used_ratio: vec![0.5],
            reward: vec![],
        };

        assert_eq!(predicted_next_base_fee(&full), 1_125_000_000);
        assert_eq!(predicted_next_base_fee(&empty), 875_000_000);
        assert_eq!(predicted_next_base_fee(&half), 1_000_000_000);

        // Ratio > 1.0 clamps to 1.0 (max +12.5% per EIP-1559)
        let over_ratio = FeeHistory {
            base_fee_per_gas: vec![1_000_000_000],
            gas_used_ratio: vec![2.5],
            reward: vec![],
        };
        assert_eq!(predicted_next_base_fee(&over_ratio), 1_125_000_000);

        // Standard eth_feeHistory has N+1 base fees: last() is already the next block's base fee
        let standard = FeeHistory {
            base_fee_per_gas: vec![1_000_000_000, 1_125_000_000],
            gas_used_ratio: vec![1.0],
            reward: vec![],
        };
        assert_eq!(predicted_next_base_fee(&standard), 1_125_000_000);
    }

    #[tokio::test]
    async fn mode_ordering_and_custom_fee_validation() {
        let chain = MockChainReadProvider::new();
        chain.expect_fee_history(RawFeeHistory {
            oldest_block: 500,
            base_fee_per_gas: vec![20_000_000_000, 22_000_000_000],
            gas_used_ratio: vec![0.9],
            reward: vec![vec![
                1_000_000_000,
                2_000_000_000,
                3_000_000_000,
                5_000_000_000,
            ]],
        });
        let mut oracle = RollingGasOracle::new(chain, GasMode::Auto);
        oracle.update_fee_history().await.unwrap();

        let conservative = oracle
            .preview_gas_price(GasMode::Conservative)
            .await
            .unwrap();
        let auto = oracle.preview_gas_price(GasMode::Auto).await.unwrap();
        let aggressive = oracle.preview_gas_price(GasMode::Aggressive).await.unwrap();

        assert!(conservative.max_fee_per_gas <= auto.max_fee_per_gas);
        assert!(auto.max_fee_per_gas <= aggressive.max_fee_per_gas);
        assert!(conservative.max_priority_fee_per_gas <= auto.max_priority_fee_per_gas);
        assert!(auto.max_priority_fee_per_gas <= aggressive.max_priority_fee_per_gas);

        let invalid_custom = oracle
            .preview_gas_price(GasMode::Custom {
                max_fee_per_gas: 1_000_000_000,
                max_priority_fee_per_gas: 2_000_000_000,
            })
            .await;
        assert!(invalid_custom.is_err());
    }

    #[test]
    fn competitor_tracker_keeps_window_and_reports_top_fee() {
        let tracker = CompetitorTracker::new(2);

        tracker.observe("0xaaa", 1, 1_000_000_000);
        tracker.observe("0xbbb", 2, 5_000_000_000);
        tracker.observe("0xccc", 3, 2_000_000_000);

        let observations = tracker.observations();
        assert_eq!(observations.len(), 2);
        assert_eq!(observations[0].wallet, "0xbbb");
        assert_eq!(tracker.top_priority_fee(), Some(5_000_000_000));
    }

    #[test]
    fn competitor_tracker_returns_none_when_empty() {
        let tracker = CompetitorTracker::new(4);

        assert_eq!(tracker.top_priority_fee(), None);
        assert!(tracker.observations().is_empty());
    }
}
