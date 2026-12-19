use std::collections::HashMap;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Allowlist entry holding Merkle proof (`bytes32[]`) and optional EIP-712 / server signature.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllowlistEntry {
    pub address: String,
    #[serde(default)]
    pub proof: Vec<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub max_quantity: Option<u64>,
}

/// Allowlist / Merkle proof table indexed by lowercase wallet address.
#[derive(Debug, Clone, Default)]
pub struct AllowlistTable {
    entries: HashMap<String, AllowlistEntry>,
}

impl AllowlistTable {
    /// Parse JSON allowlist in either format:
    /// - Map: `{ "0xabc...": ["0xproof1", "0xproof2"] }`
    /// - Array of objects: `[ { "address": "0xabc...", "proof": [...], "signature": "0x..." } ]`
    pub fn from_json(raw: &str) -> anyhow::Result<Self> {
        let val: serde_json::Value = serde_json::from_str(raw).context("invalid allowlist JSON")?;
        let mut table = Self::default();

        if let Some(arr) = val.as_array() {
            for item in arr {
                let entry: AllowlistEntry = serde_json::from_value(item.clone())
                    .context("invalid allowlist entry object")?;
                validate_proof(&entry.proof)?;
                table
                    .entries
                    .insert(entry.address.to_ascii_lowercase(), entry);
            }
        } else if let Some(map) = val.as_object() {
            for (addr, proof_val) in map {
                let proof: Vec<String> = serde_json::from_value(proof_val.clone())
                    .with_context(|| format!("invalid proof array for {addr}"))?;
                validate_proof(&proof)?;
                table.entries.insert(
                    addr.to_ascii_lowercase(),
                    AllowlistEntry {
                        address: addr.to_ascii_lowercase(),
                        proof,
                        signature: None,
                        max_quantity: None,
                    },
                );
            }
        } else {
            bail!("allowlist JSON must be an object map or array of entries");
        }
        Ok(table)
    }

    /// Parse CSV allowlist (`address,proof1;proof2;...,optional_signature`).
    pub fn from_csv(raw: &str) -> anyhow::Result<Self> {
        let mut table = Self::default();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if idx == 0 && trimmed.to_ascii_lowercase().starts_with("address") {
                continue;
            }
            let parts: Vec<&str> = trimmed.split(',').collect();
            if parts.len() < 2 {
                bail!("CSV line {} missing proof column", idx + 1);
            }
            let addr = parts[0].trim().to_ascii_lowercase();
            let proof: Vec<String> = parts[1]
                .split(';')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            validate_proof(&proof)?;
            let signature = parts
                .get(2)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            table.entries.insert(
                addr.clone(),
                AllowlistEntry {
                    address: addr,
                    proof,
                    signature,
                    max_quantity: None,
                },
            );
        }
        Ok(table)
    }

    pub fn get(&self, address: &str) -> Option<&AllowlistEntry> {
        self.entries.get(&address.to_ascii_lowercase())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn validate_proof(proof: &[String]) -> anyhow::Result<()> {
    for node in proof {
        let clean = node.trim().trim_start_matches("0x");
        if clean.len() != 64 || hex::decode(clean).is_err() {
            bail!("invalid bytes32 Merkle proof node: {node}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_map_and_csv_allowlists() {
        let p1 = format!("0x{}", "aa".repeat(32));
        let p2 = format!("0x{}", "bb".repeat(32));
        let json = serde_json::json!({
            "0xF39Fd6e51aad88F6F4ce6aB8827279cffFb92266": [p1, p2]
        })
        .to_string();

        let table = AllowlistTable::from_json(&json).unwrap();
        let entry = table
            .get("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266")
            .unwrap();
        assert_eq!(entry.proof.len(), 2);

        let csv = format!(
            "address,proof,signature\n0xF39Fd6e51aad88F6F4ce6aB8827279cffFb92266,{p1};{p2},0xdeadbeef\n"
        );
        let csv_table = AllowlistTable::from_csv(&csv).unwrap();
        let csv_entry = csv_table
            .get("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266")
            .unwrap();
        assert_eq!(csv_entry.proof.len(), 2);
        assert_eq!(csv_entry.signature.as_deref(), Some("0xdeadbeef"));
    }

    #[test]
    fn rejects_malformed_merkle_proof_node() {
        let bad = r#"{"0x1111111111111111111111111111111111111111": ["0x1234"]}"#;
        assert!(AllowlistTable::from_json(bad).is_err());
    }
}
