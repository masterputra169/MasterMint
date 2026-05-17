use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MintConfig {
    pub chain_id: u64,
    pub contract_address: String,
    pub function_signature: String,
    pub value_wei: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MintTarget {
    pub id: Uuid,
    pub label: String,
    pub source_url: Option<String>,
    pub config: MintConfig,
    pub status: TargetStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl MintTarget {
    pub fn new(label: impl Into<String>, config: MintConfig) -> Result<Self, CoreError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(CoreError::InvalidLabel);
        }

        let now = Utc::now();
        Ok(Self {
            id: Uuid::new_v4(),
            label,
            source_url: None,
            config,
            status: TargetStatus::Draft,
            created_at: now,
            updated_at: now,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TargetStatus {
    Draft,
    Armed,
    Triggered,
    Submitting,
    Confirmed,
    Failed,
    Archived,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("target label cannot be empty")]
    InvalidLabel,
    #[error("invalid target state transition")]
    InvalidTransition,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mint_config() -> MintConfig {
        MintConfig {
            chain_id: 11155111,
            contract_address: "0x0000000000000000000000000000000000000000".to_string(),
            function_signature: "mint()".to_string(),
            value_wei: "0".to_string(),
        }
    }

    #[test]
    fn creates_target_in_draft_status() {
        let target = MintTarget::new("Test mint", mint_config()).unwrap();

        assert_eq!(target.label, "Test mint");
        assert_eq!(target.status, TargetStatus::Draft);
        assert_eq!(target.source_url, None);
    }

    #[test]
    fn rejects_empty_label() {
        let result = MintTarget::new(" ", mint_config());

        assert_eq!(result.unwrap_err(), CoreError::InvalidLabel);
    }

    #[test]
    fn serializes_status_as_variant_name() {
        let status = serde_json::to_string(&TargetStatus::Armed).unwrap();

        assert_eq!(status, "\"Armed\"");
    }
}
