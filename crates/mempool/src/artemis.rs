use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{BlockHeader, PendingTransaction, PendingTxSource, parse_hex_u128};

/// Canonical NFT drop / sale-activation function signatures monitored for auto-backrun sniping.
pub const DEFAULT_ACTIVATION_SIGNATURES: &[&str] = &[
    "flipSaleState()",
    "setSaleActive(bool)",
    "setPublicSaleActive(bool)",
    "setPublicMintActive(bool)",
    "togglePublicSale()",
    "unpause()",
    "setMintActive(bool)",
    "openSale()",
    "startPublicSale()",
    "updatePublicDrop(address,(uint80,uint48,uint48,uint16,uint16,bool))",
    "setPaused(bool)",
    "setIsActive(bool)",
    "activateSale()",
];

/// Computes the 4-byte `0x`-prefixed Ethereum function selector from a canonical signature.
/// If `sig_or_selector` already looks like a 4-byte hex selector (`0x` + 8 hex chars), returns it normalized.
pub fn selector_from_signature_or_hex(sig_or_selector: &str) -> String {
    let trimmed = sig_or_selector.trim();
    if trimmed.len() == 10
        && trimmed.starts_with("0x")
        && trimmed[2..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return trimmed.to_ascii_lowercase();
    }
    let mut hasher = Keccak256::new();
    hasher.update(trimmed.as_bytes());
    let digest = hasher.finalize();
    format!("0x{}", hex::encode(&digest[..4]))
}

/// Returns `(selector, human_label)` pairs for all built-in NFT sale-activation triggers.
pub fn default_activation_selectors() -> Vec<(String, String)> {
    DEFAULT_ACTIVATION_SIGNATURES
        .iter()
        .map(|sig| (selector_from_signature_or_hex(sig), (*sig).to_string()))
        .collect()
}

/// Modular Artemis-style Collector trait (`paradigmxyz/artemis` architecture).
#[async_trait]
pub trait Collector<E>: Send + Sync {
    async fn collect_events(&self) -> anyhow::Result<Vec<E>>;
}

/// Modular Artemis-style Strategy trait: inspects an event and optionally emits an Action.
pub trait Strategy<E, A>: Send + Sync {
    fn process_event(&self, event: E) -> Option<A>;
}

/// Modular Artemis-style Executor trait: dispatches a concrete Action (e.g. Flashbots bundle or RPC fan-out).
#[async_trait]
pub trait Executor<A>: Send + Sync {
    async fn execute(&self, action: A) -> anyhow::Result<()>;
}

#[derive(Debug, Clone)]
pub enum MempoolEvent {
    PendingTx(PendingTransaction),
    NewBlock(BlockHeader),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackrunAction {
    pub trigger_tx_hash: String,
    pub trigger_from: String,
    pub trigger_to: String,
    pub matched_selector: String,
    pub matched_label: String,
    pub trigger_gas_price_wei: Option<u128>,
    pub recommended_priority_fee_wei: u128,
    pub target_block: Option<u64>,
}

/// Collector backed by any `PendingTxSource` (HTTP `pending` block, WS pending stream, or Mock).
pub struct PendingMempoolCollector<S> {
    source: Arc<S>,
}

impl<S: PendingTxSource> PendingMempoolCollector<S> {
    pub fn new(source: Arc<S>) -> Self {
        Self { source }
    }
}

#[async_trait]
impl<S: PendingTxSource + 'static> Collector<MempoolEvent> for PendingMempoolCollector<S> {
    async fn collect_events(&self) -> anyhow::Result<Vec<MempoolEvent>> {
        let txs = self.source.pending_transactions().await?;
        Ok(txs.into_iter().map(MempoolEvent::PendingTx).collect())
    }
}

/// Strategy that detects deployer/admin sale-activation transactions in the mempool
/// (`flipSaleState()`, `setSaleActive(true)`, `updatePublicDrop(...)`, `unpause()`, etc.)
/// and immediately produces a `BackrunAction` to land our mint in the same block right after it.
#[derive(Debug, Clone)]
pub struct FlipSaleBackrunStrategy {
    pub target_contracts: Vec<String>,
    pub deployer_filter: Option<String>,
    pub selectors: Vec<(String, String)>,
    pub default_priority_fee_wei: u128,
}

impl FlipSaleBackrunStrategy {
    pub fn new(
        target_contracts: Vec<String>,
        deployer_filter: Option<String>,
        custom_selectors: Vec<String>,
        default_priority_fee_wei: u128,
    ) -> Self {
        let selectors = if custom_selectors.is_empty() {
            default_activation_selectors()
        } else {
            custom_selectors
                .into_iter()
                .map(|s| {
                    let sel = selector_from_signature_or_hex(&s);
                    (sel, s)
                })
                .collect()
        };
        Self {
            target_contracts: target_contracts
                .into_iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect(),
            deployer_filter: deployer_filter
                .map(|f| f.trim().to_ascii_lowercase())
                .filter(|f| !f.is_empty()),
            selectors,
            default_priority_fee_wei,
        }
    }
    /// Computes a safe backrun priority fee (wei) that will not frontrun the trigger transaction.
    /// Prefers `trigger_max_priority_fee_wei` when available; otherwise derives the trigger's tip
    /// from `trigger_gas_price_wei - base_fee_wei` (or caps by `trigger_gas_price_wei` if base fee
    /// is unknown), always capped at `default_priority_fee_wei`.
    pub fn recommended_backrun_priority_fee(
        trigger_max_priority_fee_wei: Option<u128>,
        trigger_gas_price_wei: Option<u128>,
        base_fee_wei: Option<u128>,
        default_priority_fee_wei: u128,
    ) -> u128 {
        if let Some(tip) = trigger_max_priority_fee_wei {
            return tip.min(default_priority_fee_wei);
        }
        if let Some(gas_price) = trigger_gas_price_wei {
            let trigger_tip = match base_fee_wei {
                Some(base) => gas_price.saturating_sub(base),
                None => gas_price,
            };
            return trigger_tip.min(default_priority_fee_wei);
        }
        default_priority_fee_wei
    }
}

/// For `set*Active(bool)` / `setPaused(bool)` triggers, verify the 32-byte ABI bool argument
/// actually activates the sale (`true` for `set*Active`, `false` for `setPaused`).
fn matches_bool_activation_arg(matched_label: &str, input_lower: &str) -> bool {
    let label = matched_label.trim().to_ascii_lowercase();
    if !label.ends_with("(bool)") {
        return true;
    }
    let expected = if label.contains("pause") {
        false
    } else if label.contains("active") || label.contains("sale") || label.contains("mint") {
        true
    } else {
        return true;
    };

    // Calldata must contain `0x` + 8-char selector + 64-char ABI-encoded bool word
    if input_lower.len() < 74 {
        return false;
    }
    let word = &input_lower[10..74];
    if !word.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let decoded_bool = word.bytes().any(|b| b != b'0');
    decoded_bool == expected
}

impl Strategy<MempoolEvent, BackrunAction> for FlipSaleBackrunStrategy {
    fn process_event(&self, event: MempoolEvent) -> Option<BackrunAction> {
        let MempoolEvent::PendingTx(tx) = event else {
            return None;
        };
        let to = tx.to.as_deref()?.to_ascii_lowercase();
        if !self.target_contracts.is_empty() && !self.target_contracts.iter().any(|c| c == &to) {
            return None;
        }
        if let Some(expected_from) = &self.deployer_filter
            && !tx.from.eq_ignore_ascii_case(expected_from)
        {
            return None;
        }
        let raw_input = tx.input.as_deref()?;
        if !raw_input.is_ascii() || raw_input.len() < 10 {
            return None;
        }
        let input = raw_input.to_ascii_lowercase();
        let prefix = &input[..10];
        let (matched_sel, matched_label) = self.selectors.iter().find(|(sel, _)| sel == prefix)?;

        if !matches_bool_activation_arg(matched_label, &input) {
            return None;
        }

        let trigger_gas = tx.gas_price.as_deref().and_then(parse_hex_u128);
        // Cap priority fee <= trigger tip and <= default_priority_fee_wei so we backrun
        // rather than frontrun the activation transaction.
        let recommended_priority_fee_wei = Self::recommended_backrun_priority_fee(
            None,
            trigger_gas,
            None,
            self.default_priority_fee_wei,
        );

        Some(BackrunAction {
            trigger_tx_hash: tx.hash,
            trigger_from: tx.from,
            trigger_to: to,
            matched_selector: matched_sel.clone(),
            matched_label: matched_label.clone(),
            trigger_gas_price_wei: trigger_gas,
            recommended_priority_fee_wei,
            target_block: None,
        })
    }
}

/// Runs a bounded `Collector -> Strategy -> Executor` Artemis loop until `stop_after_first_match`
/// fires or `max_polls` / `timeout` elapses.
pub async fn run_artemis_loop<C, S, X>(
    collector: &C,
    strategy: &S,
    executor: &X,
    poll_interval: Duration,
    max_polls: Option<usize>,
    stop_after_first_match: bool,
) -> anyhow::Result<Vec<BackrunAction>>
where
    C: Collector<MempoolEvent>,
    S: Strategy<MempoolEvent, BackrunAction>,
    X: Executor<BackrunAction>,
{
    let mut seen_hashes = HashSet::new();
    let mut executed = Vec::new();
    let mut polls = 0usize;

    loop {
        let events = collector.collect_events().await?;
        for ev in events {
            let hash_opt = match &ev {
                MempoolEvent::PendingTx(tx) => Some(tx.hash.clone()),
                MempoolEvent::NewBlock(_) => None,
            };
            if let Some(ref h) = hash_opt
                && !seen_hashes.insert(h.clone())
            {
                continue;
            }
            if let Some(action) = strategy.process_event(ev) {
                executor.execute(action.clone()).await?;
                executed.push(action);
                if stop_after_first_match {
                    return Ok(executed);
                }
            }
        }

        polls += 1;
        if let Some(limit) = max_polls
            && polls >= limit
        {
            break;
        }
        tokio::time::sleep(poll_interval).await;
    }

    Ok(executed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockPendingTxSource;
    use tokio::sync::Mutex;

    struct RecordingExecutor {
        actions: Mutex<Vec<BackrunAction>>,
    }

    #[async_trait]
    impl Executor<BackrunAction> for RecordingExecutor {
        async fn execute(&self, action: BackrunAction) -> anyhow::Result<()> {
            self.actions.lock().await.push(action);
            Ok(())
        }
    }

    #[test]
    fn computes_canonical_flip_sale_and_unpause_selectors() {
        assert_eq!(
            selector_from_signature_or_hex("flipSaleState()"),
            "0x34918dfd"
        );
        assert_eq!(selector_from_signature_or_hex("unpause()"), "0x3f4ba83a");
        assert_eq!(selector_from_signature_or_hex("0xABCDEF12"), "0xabcdef12");
    }

    #[tokio::test]
    async fn artemis_pipeline_detects_flip_sale_and_dispatches_backrun() {
        let target = "0x1111111111111111111111111111111111111111";
        let deployer = "0x2222222222222222222222222222222222222222";
        let source = Arc::new(MockPendingTxSource::default());
        source.push(PendingTransaction {
            hash: "0xdeadbeef".to_string(),
            from: deployer.to_string(),
            to: Some(target.to_string()),
            value: "0x0".to_string(),
            input: Some("0x34918dfd".to_string()), // flipSaleState()
            gas_price: Some("0x4a817c800".to_string()), // 20 gwei
            nonce: 12,
        });

        let collector = PendingMempoolCollector::new(source);
        let strategy = FlipSaleBackrunStrategy::new(
            vec![target.to_string()],
            Some(deployer.to_string()),
            Vec::new(),
            2_000_000_000,
        );
        let executor = RecordingExecutor {
            actions: Mutex::new(Vec::new()),
        };

        let fired = run_artemis_loop(
            &collector,
            &strategy,
            &executor,
            Duration::from_millis(5),
            Some(3),
            true,
        )
        .await
        .unwrap();

        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].trigger_tx_hash, "0xdeadbeef");
        assert_eq!(fired[0].matched_label, "flipSaleState()");
        assert_eq!(fired[0].trigger_gas_price_wei, Some(20_000_000_000));
        assert_eq!(fired[0].recommended_priority_fee_wei, 2_000_000_000);
        assert_eq!(executor.actions.lock().await.len(), 1);
    }

    #[test]
    fn artemis_filters_bool_args_and_handles_non_ascii_and_fee_math() {
        let target = "0x1111111111111111111111111111111111111111";
        let strategy =
            FlipSaleBackrunStrategy::new(vec![target.to_string()], None, Vec::new(), 2_000_000_000);

        let set_sale_active = selector_from_signature_or_hex("setSaleActive(bool)");
        let set_paused = selector_from_signature_or_hex("setPaused(bool)");
        let bool_false = "0".repeat(64);
        let bool_true = format!("{}1", "0".repeat(63));

        let make_tx = |input: String, gas_price: &str| {
            MempoolEvent::PendingTx(PendingTransaction {
                hash: "0x1".into(),
                from: "0x2222222222222222222222222222222222222222".into(),
                to: Some(target.into()),
                value: "0x0".into(),
                input: Some(input),
                gas_price: Some(gas_price.into()),
                nonce: 1,
            })
        };

        // setSaleActive(false) must NOT fire
        assert!(
            strategy
                .process_event(make_tx(
                    format!("{set_sale_active}{bool_false}"),
                    "0x3b9aca00"
                ))
                .is_none()
        );
        // setSaleActive(true) MUST fire, with priority fee capped <= trigger gas (1 gwei)
        let action = strategy
            .process_event(make_tx(
                format!("{set_sale_active}{bool_true}"),
                "0x3b9aca00",
            ))
            .unwrap();
        assert_eq!(action.recommended_priority_fee_wei, 1_000_000_000);

        // setPaused(true) must NOT fire
        assert!(
            strategy
                .process_event(make_tx(format!("{set_paused}{bool_true}"), "0x4a817c800"))
                .is_none()
        );
        // setPaused(false) MUST fire, with priority fee capped <= default (2 gwei) not trigger 20 gwei
        let unpause = strategy
            .process_event(make_tx(format!("{set_paused}{bool_false}"), "0x4a817c800"))
            .unwrap();
        assert_eq!(unpause.recommended_priority_fee_wei, 2_000_000_000);

        // Non-ASCII UTF-8 input must NOT panic
        assert!(
            strategy
                .process_event(make_tx("0x🔥🔥🔥invalidutf8".into(), "0x3b9aca00"))
                .is_none()
        );

        // Priority fee helper with EIP-1559 fields
        assert_eq!(
            FlipSaleBackrunStrategy::recommended_backrun_priority_fee(
                Some(1_500_000_000),
                Some(25_000_000_000),
                Some(20_000_000_000),
                2_000_000_000
            ),
            1_500_000_000
        );
        assert_eq!(
            FlipSaleBackrunStrategy::recommended_backrun_priority_fee(
                None,
                Some(21_000_000_000),
                Some(20_000_000_000),
                2_000_000_000
            ),
            1_000_000_000
        );
    }
}
